//! 插件在状态栏上显示的文字项：`winc/setStatus` 设置，点击时发出 `winc/statusClicked`。
//!
//! 文字项保存在进程的记录中，进程停止时随之清空。没有代码插件进程时状态栏不多做任何事。

use super::messages::{Inbound, Reason, plain, valid_id};
use super::*;
use crate::app::StatusItem;

/// 状态项标识的字符数上限。
pub(super) const MAX_ID: usize = 64;
/// 一个插件最多显示的文字项数，更多的被拒绝并写入输出记录。
pub(super) const MAX_ITEMS: usize = 4;
/// 文字项最多显示的字符数，更长的截短并以省略号结尾。
pub(super) const MAX_TEXT: usize = 48;
/// 悬停提示最多保留的字符数。
pub(super) const MAX_TOOLTIP: usize = 500;

/// `winc/setStatus` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusUpdate {
    /// 插件内的文字项标识。
    id: String,
    /// 新的文字项，`None` 表示移去这一项。
    item: Option<Shown>,
}

/// 文字项显示的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    /// 截短后的文字。
    text: String,
    /// 悬停提示，空串表示没有。
    tooltip: String,
    /// 是否排在状态栏右侧一组的开头，否则排在插件按钮旁边。
    left: bool,
}

/// 状态栏上的一个文字项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusEntry {
    /// 窗口内唯一的序号，状态栏的命中区域据此找到这一项。
    serial: u64,
    /// 插件内的文字项标识。
    id: String,
    /// 显示的内容。
    shown: Shown,
}

/// 把 `text` 截短到 [`MAX_TEXT`] 个字符，截去的部分以省略号代替。
fn clamp(text: &str) -> String {
    if text.chars().nth(MAX_TEXT).is_none() {
        return text.to_owned();
    }
    let mut kept: String = text.chars().take(MAX_TEXT - 1).collect();
    kept.push('…');
    kept
}

/// 读取 `winc/setStatus` 的参数：`text` 为 `null` 时移去这一项，否则须为非空的文字。
pub(super) fn set_status(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setStatus",
        field,
    };
    let id = (params.get("id").and_then(Json::as_str))
        .filter(|id| valid_id(id) && id.chars().nth(MAX_ID).is_none())
        .ok_or_else(|| bad("id"))?;
    let text = match params.get("text") {
        Some(Json::Null) => None,
        Some(Json::String(text)) => match plain(text.trim_start(), MAX_TEXT + 1, false).trim() {
            "" => return Err(bad("text")),
            text => Some(clamp(text)),
        },
        _ => return Err(bad("text")),
    };
    let tooltip = match params.get("tooltip") {
        None | Some(Json::Null) => String::new(),
        Some(Json::String(tooltip)) => plain(tooltip, MAX_TOOLTIP, true).trim().to_owned(),
        Some(_) => return Err(bad("tooltip")),
    };
    let left = match params.get("align").map(|align| align.as_str()) {
        None | Some(Some("right")) => false,
        Some(Some("left")) => true,
        Some(_) => return Err(bad("align")),
    };
    let item = text.map(|text| Shown {
        text,
        tooltip,
        left,
    });
    Ok(Inbound::SetStatus(StatusUpdate {
        id: id.to_owned(),
        item,
    }))
}

impl App {
    /// 按 `update` 设置或移去插件 `plugin` 的一个状态栏文字项。已有 [`MAX_ITEMS`] 项时新的一项
    /// 被拒绝并写入输出记录。
    pub(super) fn code_set_status(&mut self, plugin: &str, update: StatusUpdate) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let code = &mut plugins.code;
        let Some(process) = code.running.get_mut(plugin) else {
            return;
        };
        let at = process
            .status
            .iter()
            .position(|entry| entry.id == update.id);
        match (at, update.item) {
            (None, None) => return,
            (Some(at), None) => {
                process.status.remove(at);
            }
            (Some(at), Some(shown)) if process.status[at].shown == shown => return,
            (Some(at), Some(shown)) => process.status[at].shown = shown,
            (None, Some(_)) if process.status.len() >= MAX_ITEMS => {
                let text = t!("plugin-log-code-status-full", count = MAX_ITEMS);
                return self.code_log(plugin, &text);
            }
            (None, Some(shown)) => {
                code.status_serial += 1;
                process.status.push(StatusEntry {
                    serial: code.status_serial,
                    id: update.id,
                    shown,
                });
            }
        }
        self.request_redraw();
    }

    /// 状态栏上代码插件的文字项，按插件标识和设置的先后排列，元素为序号与文字。`left` 为真时
    /// 只取排在右侧一组开头的项，否则只取排在插件按钮旁边的项。
    pub(crate) fn code_status_items(
        &self,
        left: bool,
    ) -> impl DoubleEndedIterator<Item = (u64, &str)> {
        self.plugins
            .iter()
            .flat_map(|plugins| plugins.code.running.values())
            .flat_map(|process| &process.status)
            .filter(move |entry| entry.shown.left == left)
            .map(|entry| (entry.serial, entry.shown.text.as_str()))
    }

    /// 序号为 `serial` 的文字项所属的插件和它的项。
    fn code_status_entry(&self, serial: u64) -> Option<(&str, &StatusEntry)> {
        let plugins = self.plugins.as_ref()?;
        plugins.code.running.iter().find_map(|(plugin, process)| {
            let entry = process.status.iter().find(|entry| entry.serial == serial)?;
            Some((plugin.as_str(), entry))
        })
    }

    /// 序号为 `serial` 的文字项的悬停提示，始终注明所属插件名称。
    pub(crate) fn code_status_tooltip(&self, serial: u64) -> Option<(Rect, String)> {
        let item = StatusItem::Plugin(serial);
        let rect = self.hits.status.iter().find(|(_, at)| *at == item)?.0;
        let (plugin, entry) = self.code_status_entry(serial)?;
        let name = self.plugin_display_name(plugin);
        let tooltip = &entry.shown.tooltip;
        let text = if tooltip.is_empty() {
            name
        } else {
            format!("{name}: {tooltip}")
        };
        Some((rect, text))
    }

    /// 点击了序号为 `serial` 的文字项：记下用户的操作并发出 `winc/statusClicked`。
    pub(in crate::app) fn code_status_clicked(&mut self, serial: u64) {
        let Some((plugin, entry)) = self.code_status_entry(serial) else {
            return;
        };
        let (plugin, id) = (plugin.to_owned(), entry.id.clone());
        self.code_interacted(&plugin);
        self.code_send(
            &plugin,
            "winc/statusClicked",
            process::params([("id", &id)]),
        );
    }

    /// 文字项和侧栏提示点的总数变化时（例如进程停止后被清空）重绘。
    pub(super) fn code_status_tick(&mut self) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let code = &mut plugins.code;
        let count = code
            .running
            .values()
            .map(|process| process.status.len() + process.badges.len())
            .sum();
        if count != code.status_count {
            code.status_count = count;
            self.request_redraw();
        }
    }
}
