//! 快速打开面板的插件来源：输入来源的前缀，或经 `picker:` 目标、命令面板打开来源后，在后台运行
//! 插件的命令列出候选项，选中一项后运行来源的 `accept` 命令。
//!
//! `load` 来源只运行一次列出命令，由 Winc 按输入筛选。`query` 来源在输入停顿后重新运行，列出的
//! 就是命令给出的各项。`accept` 命令与插件命令存放在一起，标识为 `picker:<插件标识>.<来源标识>`。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use winc_config::plugin::{self, Platforms};

use super::contributions::{CommandFrom, uncovered, used_inputs};
use super::hidden::need_text;
use super::requires::RequiresFound;
use super::*;
use crate::app::input::palette::{matched, needle, rate};
use crate::app::terminal::run::{Halt, background_process};
use crate::app::workspace::picker::PickerMode;

/// 列出命令最长的运行时间（10 秒）。
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// `query` 来源在输入停顿多久后重新运行列出命令（150 ms）。
const QUERY_DELAY: Duration = Duration::from_millis(150);

/// 一次最多列出的候选项数，其余忽略。
const MAX_ITEMS: usize = 5000;

/// 候选项的值最多的字符数，更长的行忽略。
const MAX_VALUE_CHARS: usize = 4096;

/// 候选项的文字与说明最多保留的字符数。
const MAX_TEXT_CHARS: usize = 300;

/// 已开始的列出命令数，用作下一次运行的轮次。
static ROUNDS: AtomicU64 = AtomicU64::new(0);

/// 已开启插件的一个快速打开来源。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct PickerSource {
    /// 所属插件标识。
    pub(in crate::app) plugin_id: String,
    /// 完整标识，带 `picker:` 前缀。
    pub(in crate::app) id: String,
    /// 来源的标题。
    pub(in crate::app) title: String,
    /// 插件的显示名称。
    source: Arc<str>,
    /// 输入框中的前缀，没有声明或已被其他插件使用时为 `None`。
    trigger: Option<String>,
    /// 是否在输入变化后重新运行列出命令。
    query: bool,
    /// 列出命令，各项适用于不同的系统。
    list: Vec<PluginCommand>,
    /// 列出与执行命令共同适用的系统。
    platforms: Platforms,
}

impl PickerSource {
    /// 列出与执行命令共同适用的系统。
    pub(in crate::app) fn platforms(&self) -> Platforms {
        self.platforms
    }

    /// 在命令面板中的标题。
    pub(in crate::app) fn palette_title(&self) -> String {
        t!(
            "settings-plugin-source-palette",
            name = self.source.as_ref(),
            title = self.title.as_str()
        )
    }
}

impl PluginCommand {
    /// 是否为快速打开来源的命令，它不在命令面板中列出。
    pub(in crate::app) fn is_picker(&self) -> bool {
        self.id.starts_with("picker:")
    }
}

impl Contributions {
    /// 返回完整标识为 `id` 的快速打开来源的序号。
    pub(super) fn picker_index(&self, id: &str) -> Option<usize> {
        self.pickers.iter().position(|source| source.id == id)
    }
}

/// 把插件 `from` 的快速打开来源加入 `out`。权限没有覆盖列出命令或 `accept` 命令的来源不加入，
/// 已被其他插件使用的前缀去掉，两者都记入 `problems`。
pub(super) fn add(
    out: &mut Contributions,
    from: &CommandFrom<'_>,
    config: &Config,
    problems: &mut Vec<String>,
) {
    let plugin = from.plugin;
    for picker in &plugin.pickers {
        let id = format!("picker:{}.{}", plugin.id, picker.id);
        let mut entries = |commands: &[plugin::Command]| -> Vec<PluginCommand> {
            (commands.iter())
                .filter(|command| {
                    let covered = from.covers(command);
                    if !covered {
                        problems.push(uncovered("pickerProviders", &command.run.command));
                    }
                    covered
                })
                .map(|command| {
                    let inputs = used_inputs(plugin, command);
                    from.command(command, id.clone(), command.platforms, inputs, None, config)
                })
                .collect()
        };
        let (list, accept) = (entries(&picker.commands), entries(&picker.accept));
        let union = |items: &[PluginCommand]| {
            items
                .iter()
                .fold(Platforms::default(), |all, c| all.union(c.platforms))
        };
        let platforms = union(&list).intersect(union(&accept));
        if list.is_empty() || accept.is_empty() || platforms.is_empty() {
            continue;
        }
        let mut trigger = picker.trigger.clone();
        if let Some(text) = &trigger
            && let Some(earlier) = (out.pickers.iter()).find(|s| s.trigger.as_ref() == Some(text))
        {
            problems.push(t!(
                "settings-plugin-trigger-taken",
                title = picker.title.as_str(),
                trigger = text.trim_end(),
                plugin = earlier.source.as_ref()
            ));
            trigger = None;
        }
        let first = out.commands.len();
        let indices = (first..first + accept.len()).collect();
        out.command_ids.insert(id.clone(), indices);
        out.commands.extend(accept);
        out.pickers.push(PickerSource {
            plugin_id: plugin.id.clone(),
            id,
            title: picker.title.clone(),
            source: Arc::clone(from.source),
            trigger,
            query: picker.query,
            list,
            platforms,
        });
    }
}

/// 候选项列表的状态。
#[derive(Debug, PartialEq)]
pub(crate) enum SourceState {
    /// 正在等待列出命令的结果。
    Loading,
    /// 已列出。
    Listed,
    /// 无法列出，附说明。
    Stopped(String),
}

/// 一个候选项。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SourceItem {
    value: String,
    /// 显示的文字，命令没有给出时为值。
    pub(crate) label: String,
    /// 文字之后的说明。
    pub(crate) detail: String,
}

/// 面板中正在列出的来源。丢弃时终止列出命令。
pub(crate) struct SourceList {
    /// 来源的完整标识。
    id: String,
    /// 来源的标题。
    pub(crate) title: String,
    /// 插件的显示名称。
    pub(crate) plugin: Arc<str>,
    /// 是否在输入变化后重新运行列出命令。
    query: bool,
    /// 来源前缀之后的输入。
    typed: String,
    /// 最近一次运行的轮次，较早的结果送回时丢弃。
    round: u64,
    cancel: Cancel,
    /// 重新运行列出命令的时刻。
    due: Option<Instant>,
    pub(crate) state: SourceState,
    pub(crate) items: Vec<SourceItem>,
}

impl SourceList {
    /// 返回输入在 `text` 中命中的字符下标。
    pub(crate) fn matched(&self, text: &str) -> Vec<usize> {
        matched(&needle(&self.typed), text)
    }

    /// 返回按输入筛选后各项的序号，匹配度高的在前。`query` 来源保持命令给出的顺序。
    fn hits(&self) -> Vec<usize> {
        let needle = needle(&self.typed);
        if self.query || needle.is_empty() {
            return (0..self.items.len()).collect();
        }
        let mut ranked: Vec<(u32, usize)> = (self.items.iter().enumerate())
            .filter_map(|(index, item)| {
                let texts = [&item.label, &item.detail];
                let score = texts.into_iter().filter_map(|text| rate(&needle, text));
                Some((score.min()?, index))
            })
            .collect();
        ranked.sort_unstable();
        ranked.into_iter().map(|(_, index)| index).collect()
    }
}

impl Drop for SourceList {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// 列出命令的结果：运行的轮次，以及各项或失败的说明。
#[derive(Debug)]
pub(crate) struct PickerFound {
    round: u64,
    items: Result<Vec<SourceItem>, String>,
}

/// 读取列出命令的输出，每行一项：`值<Tab>文字<Tab>说明`，后两部分可以省略。去掉没有值、值过长或
/// 含有控制字符的行，并对展示文案剥离控制字符与双向文本覆盖符，最多 [`MAX_ITEMS`] 项。
fn parse_items(output: &[u8]) -> Vec<SourceItem> {
    let text = |part: Option<&str>| -> String {
        super::code::messages::plain(part.unwrap_or_default().trim(), MAX_TEXT_CHARS, false)
    };
    let output = winc_backend::local::decode_console_output(output);
    (output.lines())
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let value = parts.next()?.trim();
            if value.is_empty()
                || value.chars().count() > MAX_VALUE_CHARS
                || value.chars().any(char::is_control)
            {
                return None;
            }
            let (label, detail) = (text(parts.next()), text(parts.next()));
            let label = match label.is_empty() {
                true => text(Some(value)),
                false => label,
            };
            let value = value.to_owned();
            Some(SourceItem {
                value,
                label,
                detail,
            })
        })
        .take(MAX_ITEMS)
        .collect()
}

impl App {
    /// 返回面板应列出的来源的序号，以及输入框中前缀之后的文字开始的位置。经目标打开的来源不受
    /// 输入影响，否则取与输入开头相符的最长前缀。
    pub(in crate::app) fn picker_finds_source(&self) -> Option<(usize, usize)> {
        let all = self.contributions()?;
        let picker = &self.overlays.picker;
        if let PickerMode::Source(id) = &picker.mode {
            return Some((all.picker_index(id)?, 0));
        }
        if all.pickers.is_empty() || !self.picker_in_text_mode() {
            return None;
        }
        let text = picker.input.text();
        let platform = self.plugin_command_context().platform();
        (all.pickers.iter().enumerate())
            .filter_map(|(index, source)| {
                let trigger = source.trigger.as_deref()?;
                (text.starts_with(trigger) && matches_platform(source.platforms(), platform))
                    .then_some((index, trigger.len()))
            })
            .max_by_key(|&(_, len)| len)
    }

    /// 打开第 `index` 个来源，它已经这样打开时关闭面板。
    pub(in crate::app) fn open_picker_source(&mut self, index: usize) -> bool {
        let Some(source) = self.contributions().and_then(|all| all.pickers.get(index)) else {
            return false;
        };
        let id = source.id.clone();
        let picker = &self.overlays.picker;
        if picker.open && matches!(&picker.mode, PickerMode::Source(open) if *open == id) {
            self.close_picker();
        } else {
            self.open_name_list(|picker| picker.mode = PickerMode::Source(id));
        }
        true
    }

    /// 按输入刷新来源的列表：刚切换到来源时立即运行列出命令，`query` 来源的输入变化后终止上一次
    /// 运行并安排下一次。
    pub(in crate::app) fn picker_source_refresh(&mut self, (index, start): (usize, usize)) {
        self.end_goto_preview(false);
        let Some(source) = self.contributions().and_then(|all| all.pickers.get(index)) else {
            return;
        };
        let picker = &self.overlays.picker;
        let typed = picker.input.text()[start..].to_owned();
        if picker
            .source
            .as_ref()
            .is_none_or(|list| list.id != source.id)
        {
            let list = SourceList {
                id: source.id.clone(),
                title: source.title.clone(),
                plugin: Arc::clone(&source.source),
                query: source.query,
                typed,
                round: 0,
                cancel: Cancel::default(),
                due: None,
                state: SourceState::Loading,
                items: Vec::new(),
            };
            self.overlays.picker.source = Some(list);
            self.list_picker_items();
        } else if let Some(list) = &mut self.overlays.picker.source
            && list.typed != typed
        {
            list.typed = typed;
            if list.query {
                list.cancel.cancel();
                list.round = 0;
                list.state = SourceState::Loading;
                list.due = Some(Instant::now() + QUERY_DELAY);
            }
        }
        self.show_picker_items();
    }

    /// 按输入筛选已有的候选项。
    fn show_picker_items(&mut self) {
        let picker = &mut self.overlays.picker;
        picker.hits = (picker.source.as_ref()).map_or_else(Vec::new, SourceList::hits);
    }

    /// 输入停顿满 [`QUERY_DELAY`] 后重新运行列出命令，返回还要等到的时刻。
    pub(in crate::app) fn picker_source_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.overlays.picker.source.as_ref()?.due?;
        if now < due {
            return Some(due);
        }
        self.list_picker_items();
        self.request_redraw();
        None
    }

    /// 在后台运行列出命令，不能运行时列表中显示原因。
    fn list_picker_items(&mut self) {
        let Err(reason) = self.start_picker_list() else {
            return;
        };
        if let Some(list) = &mut self.overlays.picker.source {
            list.due = None;
            list.items.clear();
            list.state = SourceState::Stopped(reason);
        }
        self.show_picker_items();
    }

    fn start_picker_list(&mut self) -> Result<(), String> {
        let gone = || t!("settings-plugin-hidden-target").to_owned();
        let picker = &self.overlays.picker;
        let list = picker.source.as_ref().ok_or_else(gone)?;
        let source = (self.contributions())
            .and_then(|all| all.pickers.get(all.picker_index(&list.id)?))
            .ok_or_else(gone)?;
        let picked = PickedItem {
            query: list.typed.clone(),
            doc: picker.doc,
            ..PickedItem::default()
        };
        let target = PluginTarget::Picked(&picked);
        let context = self.plugin_command_context_at(target);
        // 支持运行主机系统的一条命令，由它给出不能运行的原因。
        let command = (source.list.iter())
            .find(|command| matches_platform(command.platforms, context.platform()))
            .or(source.list.first())
            .ok_or_else(gone)?;
        if let Some(need) = context.unavailable(command) {
            return Err(need_text(need, command, self.editor.languages()));
        }
        let command = command.clone();
        let (run, background) = self
            .prepare_plugin_run(&command, target, &BTreeMap::new(), false)
            .map_err(|halt| match halt {
                Halt::Failed(message) => message,
                Halt::Stopped(_) => gone(),
            })?;
        let program = background.and_then(|background| background.program);
        let tools = self.format.formatter.shell().clone();
        let round = ROUNDS.fetch_add(1, Ordering::Relaxed) + 1;
        let cancel = Cancel::default();
        if let Some(list) = &mut self.overlays.picker.source {
            list.cancel.cancel();
            list.cancel = cancel.clone();
            list.round = round;
            list.due = None;
            list.state = SourceState::Loading;
        }
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let (mut process, feed) = background_process(&tools, &run, program, Vec::new());
                let output =
                    winc_editor::shell::capture_items(&mut process, feed, LIST_TIMEOUT, &cancel);
                let items = output.map(|output| parse_items(&output));
                let found = RequiresFound::Picker(PickerFound { round, items });
                let _ = proxy.send_event(UserEvent::PluginRequires(Box::new(found)));
            });
        }
        Ok(())
    }

    /// 处理列出命令的结果，来源已关闭或已重新运行时丢弃。
    pub(super) fn receive_picker_items(&mut self, found: PickerFound) {
        let picker = &mut self.overlays.picker;
        let Some(list) = (picker.source.as_mut()).filter(|list| list.round == found.round) else {
            return;
        };
        (list.state, list.items) = match found.items {
            Ok(items) => (SourceState::Listed, items),
            Err(reason) => {
                let reason = t!("plugin-source-failed", error = reason);
                (SourceState::Stopped(reason), Vec::new())
            }
        };
        picker.selected = 0;
        picker.scroll = 0.0;
        self.show_picker_items();
        self.relayout();
        self.request_redraw();
    }

    /// 测试用：以 `output` 作为最近一次列出命令的输出。
    #[cfg(test)]
    pub(in crate::app) fn picker_fake_output(&mut self, output: &str) {
        if let Some(round) = self.overlays.picker.source.as_ref().map(|list| list.round) {
            let items = Ok(parse_items(output.as_bytes()));
            self.receive_picker_items(PickerFound { round, items });
        }
    }

    /// 选中了一个候选项：关闭面板并运行来源的 `accept` 命令。结果还没有列出时不做什么，避免对
    /// 上一次输入的结果运行。
    pub(in crate::app) fn picker_source_accept(&mut self) {
        let picker = &self.overlays.picker;
        let Some(list) = (picker.source.as_ref()).filter(|l| l.state == SourceState::Listed) else {
            return;
        };
        let hit = picker.hits.get(picker.selected);
        let Some(item) = hit.and_then(|&index| list.items.get(index)).cloned() else {
            return;
        };
        let picked = PickedItem {
            query: list.typed.clone(),
            value: item.value,
            label: item.label,
            detail: item.detail,
            doc: picker.doc,
        };
        let (id, title) = (list.id.clone(), list.title.clone());
        let force = self.alt_held();
        self.close_picker();
        let target = PluginTarget::Picked(&picked);
        let index = (self.contributions())
            .and_then(|all| all.command_ids.get(&id)?.first())
            .copied();
        match index.and_then(|index| self.interface_command_or_need(index, target)) {
            Some(Ok(index)) => {
                self.run_plugin_command_with(index, target, force);
            }
            Some(Err((index, need))) => {
                let command = &self.plugin_commands()[index];
                let reason = need_text(need, command, self.editor.languages());
                let message = t!("plugin-source-blocked", title = title, reason = reason);
                self.notify(NoticeKind::Warning, message);
            }
            None => {}
        }
        self.request_redraw();
    }
}
