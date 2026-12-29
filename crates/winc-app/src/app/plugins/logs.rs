//! 各插件后台命令的输出记录：每次运行的开始时间、运行途中读到的标准输出与标准错误、结束
//! 时间与结束方式。每个插件的记录有字节数上限，超出时删去最早的内容。超长的一行只保留开头。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use winc_editor::shell::BackgroundExit;

use super::running::installed_id;
use super::*;

/// 每个插件保留的记录字节数上限（256 KiB）。
pub(crate) const LOG_LIMIT: usize = 256 << 10;

/// 记录中一行保留的字节数上限（16 KiB），超出的部分换成省略号。
pub(crate) const LINE_LIMIT: usize = 16 << 10;

/// 截断的一行末尾的省略号。
const CUT_MARK: &[u8] = "…".as_bytes();

/// 一个插件的记录。
#[derive(Debug, Default)]
struct PluginLog {
    /// 按写入的先后排列的各行。每次运行以开始一行起头，与之前的内容之间空一行。
    text: String,
    /// 是否因超出上限删去过最早的内容。
    trimmed: bool,
    /// 记录过几次运行，包括已删去的。
    runs: usize,
    /// 最近一次写入的运行编号，尚未写入时为 0。
    last: u64,
}

/// 本窗口中各插件后台命令的输出记录和打开着的记录标签，按插件标识区分。
#[derive(Debug, Default)]
pub(crate) struct PluginLogs {
    logs: BTreeMap<String, PluginLog>,
    /// 各插件的记录标签的文档标识。标签关闭后仍留着，更新时找不到就不做事。
    tabs: BTreeMap<String, DocumentId>,
}

/// 一次后台运行途中读到、尚未写入记录的输出：读取的线程存入，界面线程取走。
#[derive(Debug, Clone, Default)]
pub(crate) struct LiveOutput(Arc<Live>);

#[derive(Debug, Default)]
struct Live {
    pending: Mutex<Pending>,
    /// 这次运行用到的机密值，取走的输出中出现时遮盖。
    mask: Vec<String>,
}

#[derive(Debug, Default)]
struct Pending {
    /// 标准输出和标准错误各自尚未读完的一行，不超过 [`LINE_LIMIT`] 字节。
    partial: [Vec<u8>; 2],
    /// 标准输出和标准错误当前的一行是否已截断写出，为真时读到换行前的内容都丢弃。
    cut: [bool; 2],
    /// 已读完、等待写入记录的各行，按读完的先后排列，不超过 [`LOG_LIMIT`] 字节。
    lines: Vec<u8>,
    /// 是否因超出上限删去过最早的待写入的行。
    dropped: bool,
    /// 是否已请求界面线程取走而尚未取走。
    woken: bool,
}

impl Live {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LiveOutput {
    /// 创建空的运行途中输出，取走时遮盖机密值 `mask`。
    pub(in crate::app) fn new(mask: Vec<String>) -> Self {
        Self(Arc::new(Live {
            pending: Mutex::default(),
            mask,
        }))
    }

    /// 存入从第 `pipe` 路（0 为标准输出，1 为标准错误）读到的 `data`，读完的行移入待写入的
    /// 各行。一行超过 [`LINE_LIMIT`] 字节时只保留开头、末尾加省略号，随即移入待写入的各行，
    /// 这一行其余的内容丢弃。待写入的各行超过 [`LOG_LIMIT`] 字节时删去最早的整行：记录本身
    /// 也只留这么多。有了待写入的行且尚未请求界面线程取走时返回真。
    pub(in crate::app) fn push(&self, pipe: usize, data: &[u8]) -> bool {
        let mut pending = self.0.lock();
        let Pending {
            partial,
            cut,
            lines,
            dropped,
            woken,
        } = &mut *pending;
        let (partial, cut) = (&mut partial[pipe], &mut cut[pipe]);
        let mut rest = data;
        while !rest.is_empty() {
            let newline = rest.iter().position(|&byte| byte == b'\n');
            let piece = &rest[..newline.unwrap_or(rest.len())];
            rest = &rest[newline.map_or(rest.len(), |at| at + 1)..];
            if *cut {
                *cut = newline.is_none();
                continue;
            }
            let room = LINE_LIMIT - partial.len();
            if piece.len() > room {
                partial.extend_from_slice(&piece[..room]);
                partial.truncate(complete_end(partial));
                partial.extend_from_slice(CUT_MARK);
                *cut = newline.is_none();
            } else {
                partial.extend_from_slice(piece);
                if newline.is_none() {
                    break;
                }
            }
            lines.append(partial);
            lines.push(b'\n');
        }
        if let Some(excess) = lines.len().checked_sub(LOG_LIMIT + 1) {
            let newline = lines[excess..].iter().position(|&byte| byte == b'\n');
            lines.drain(..newline.map_or(lines.len(), |at| excess + at + 1));
            *dropped = true;
        }
        let wake = !lines.is_empty() && !*woken;
        *woken |= wake;
        wake
    }

    /// 取走待写入的各行，`all` 为真时连同两路尚未读完的行一起取走。返回的文本末尾不带换行，
    /// 不是 UTF-8 的行按 Windows 的代码页解码，机密值换成圆点。第二项为这些行之前是否有因超出
    /// 上限删去的行。没有可取走的行时为 `None`。
    pub(in crate::app) fn take(&self, all: bool) -> Option<(String, bool)> {
        let mut pending = self.0.lock();
        pending.woken = false;
        let dropped = std::mem::take(&mut pending.dropped);
        let mut bytes = std::mem::take(&mut pending.lines);
        if all {
            pending.cut = [false; 2];
            for partial in &mut pending.partial {
                if !partial.is_empty() {
                    bytes.append(partial);
                    bytes.push(b'\n');
                }
            }
        }
        drop(pending);
        if bytes.is_empty() {
            return None;
        }
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let mut text = String::from_utf8(bytes).unwrap_or_else(|e| {
            winc_backend::local::decode_console_output(e.as_bytes()).into_owned()
        });
        super::secrets::mask(&mut text, &self.0.mask, false);
        Some((text, dropped))
    }
}

/// 追加记录后打开着的记录标签的更新方式。
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum LogChange {
    /// 新的记录接在末尾。
    Appended(String),
    /// 删去了最早的内容，整个记录需要重新显示。
    Replaced,
}

/// 返回字节串 `bytes` 去掉末尾不完整的 UTF-8 字符后的长度。
pub(super) fn complete_end(bytes: &[u8]) -> usize {
    let len = bytes.len();
    let lead = (len.saturating_sub(4)..len)
        .rev()
        .find(|&at| bytes[at] & 0xC0 != 0x80);
    let Some(lead) = lead else {
        return len;
    };
    let need = match bytes[lead] {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    };
    if lead + need > len { lead } else { len }
}

impl PluginLog {
    /// 在末尾接上 `more`，超出 [`LOG_LIMIT`] 时从开头删去整行，返回打开着的记录标签的更新
    /// 方式。超出的部分之后没有换行时只删到字符边界，保留最后一行的末尾。
    fn push(&mut self, more: String) -> LogChange {
        self.text.push_str(&more);
        let excess = self.text.len().saturating_sub(LOG_LIMIT);
        if excess == 0 {
            return LogChange::Appended(more);
        }
        let newline = self.text.as_bytes()[excess..]
            .iter()
            .position(|&byte| byte == b'\n');
        let cut = match newline {
            Some(at) => excess + at + 1,
            None => (excess..self.text.len())
                .find(|&at| self.text.is_char_boundary(at))
                .unwrap_or(self.text.len()),
        };
        self.text.drain(..cut);
        self.trimmed = true;
        LogChange::Replaced
    }
}

impl PluginLogs {
    /// 记下插件 `plugin` 的运行 `run` 开始，在记录末尾写入开始一行 `line`，与之前的内容之间
    /// 空一行。
    pub(in crate::app) fn start(&mut self, plugin: &str, run: u64, line: &str) -> LogChange {
        let log = self.logs.entry(plugin.to_owned()).or_default();
        log.runs += 1;
        log.last = run;
        let mut more = String::new();
        if !log.text.is_empty() {
            more.push_str("\n\n");
        }
        more.push_str(line);
        log.push(more)
    }

    /// 在插件 `plugin` 的记录末尾写入运行 `run` 的各行 `text`。最近一次写入的是另一次运行时，
    /// 先空一行写入接续一行 `resumed()`，标明之后的内容属于这次运行。
    pub(in crate::app) fn write(
        &mut self,
        plugin: &str,
        run: u64,
        text: &str,
        resumed: impl FnOnce() -> String,
    ) -> LogChange {
        let log = self.logs.entry(plugin.to_owned()).or_default();
        let mut more = String::new();
        if log.last != run {
            log.last = run;
            if !log.text.is_empty() {
                more.push_str("\n\n");
            }
            more.push_str(&resumed());
        }
        if !log.text.is_empty() || !more.is_empty() {
            more.push('\n');
        }
        more.push_str(text);
        log.push(more)
    }

    /// 记下插件 `plugin` 的记录在写入之前就删去过最早的内容，此前未曾删去时返回真。
    fn mark_trimmed(&mut self, plugin: &str) -> bool {
        let log = self.logs.get_mut(plugin);
        log.is_some_and(|log| !std::mem::replace(&mut log.trimmed, true))
    }

    /// 返回插件 `plugin` 记录过几次运行。
    pub(in crate::app) fn runs(&self, plugin: &str) -> usize {
        self.logs.get(plugin).map_or(0, |log| log.runs)
    }

    /// 不再更新已不在插件列表中的插件的记录标签，`installed` 判断插件是否仍在列表中。
    pub(in crate::app) fn forget_tabs(&mut self, installed: impl Fn(&str) -> bool) {
        self.tabs.retain(|plugin, _| installed(plugin));
    }

    /// 返回插件 `plugin` 的全部记录，删去过最早的内容时开头说明这一点。没有记录时为 `None`。
    pub(in crate::app) fn text(&self, plugin: &str) -> Option<String> {
        let log = self.logs.get(plugin).filter(|log| !log.text.is_empty())?;
        Some(match log.trimmed {
            true => format!("{}\n\n{}", t!("plugin-log-trimmed"), log.text),
            false => log.text.clone(),
        })
    }
}

/// 返回时间 `time` 的本地日期和时间，写作 `2026-12-08 09:30:05`。
fn date_time(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (y, mo, d, h, mi, s) = crate::system::local_time_at(secs);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// 返回结束方式 `exit` 的说明。
pub(in crate::app) fn exit_text(exit: &BackgroundExit) -> String {
    match exit {
        BackgroundExit::Code(code) => t!("plugin-log-exit-code", code = *code),
        BackgroundExit::Signal(signal) => t!("plugin-log-signal", signal = *signal),
        BackgroundExit::Cancelled => t!("plugin-log-stopped").to_owned(),
        BackgroundExit::Failed(reason) => t!("plugin-log-failed", reason = reason.as_str()),
    }
}

/// 返回带当前时间的一行：`[2026-12-08 09:30:05] text`。
pub(in crate::app) fn stamped(text: &str) -> String {
    format!("[{}] {text}", date_time(SystemTime::now()))
}

/// 返回一次运行的结束一行：当前时间和结束方式 `exit`。
pub(in crate::app) fn end_line(exit: &BackgroundExit) -> String {
    format!("[{}] {}", date_time(SystemTime::now()), exit_text(exit))
}

impl App {
    /// 返回插件 `plugin` 的显示名称，插件已不在列表中时为其标识。
    pub(crate) fn plugin_display_name(&self, plugin: &str) -> String {
        self.plugin_name_ref(plugin).to_owned()
    }

    /// 借用已安装插件的名称或对应标识。
    pub(crate) fn plugin_name_ref<'a>(&'a self, plugin: &'a str) -> &'a str {
        let catalog = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref());
        let found = catalog.and_then(|catalog| {
            (catalog.plugins.iter()).find(|installed| installed_id(installed) == Some(plugin))
        });
        found.map_or(plugin, |installed| installed.name())
    }

    /// 插件列表更新后，不再更新已不在列表中的插件的记录标签。
    pub(in crate::app) fn forget_plugin_log_tabs(&mut self) {
        let catalog = (self.plugins.as_ref()).and_then(|plugins| plugins.catalog.as_ref());
        let installed: Vec<&str> = catalog
            .map(|catalog| catalog.plugins.iter().filter_map(installed_id).collect())
            .unwrap_or_default();
        (self.plugin_runtime.command_runs.logs).forget_tabs(|plugin| installed.contains(&plugin));
    }

    /// 记下插件 `plugin` 的运行 `run`（命令标题为 `title`）开始，在输出记录中写入开始时间和
    /// 标题一行，记录标签开着时随即更新。
    pub(in crate::app) fn start_plugin_log(&mut self, plugin: &str, run: u64, title: &str) {
        if plugin.is_empty() {
            return;
        }
        let line = format!("[{}] {title}", date_time(SystemTime::now()));
        let change = self
            .plugin_runtime
            .command_runs
            .logs
            .start(plugin, run, &line);
        self.show_plugin_log_change(plugin, change);
    }

    /// 在插件 `plugin` 的输出记录中写入运行 `run`（命令标题为 `title`）的各行 `text`，记录
    /// 标签开着时随即更新。`dropped` 为这些行之前是否有读取途中删去的行。
    pub(in crate::app) fn write_plugin_log(
        &mut self,
        plugin: &str,
        run: u64,
        title: &str,
        (text, dropped): (&str, bool),
    ) {
        if plugin.is_empty() {
            return;
        }
        let resumed = || {
            let line = t!("plugin-log-resumed", title = title);
            format!("[{}] {line}", date_time(SystemTime::now()))
        };
        let logs = &mut self.plugin_runtime.command_runs.logs;
        let mut change = logs.write(plugin, run, text, resumed);
        // 开头的说明是第一次出现，整个记录需要重新显示。
        if dropped && logs.mark_trimmed(plugin) {
            change = LogChange::Replaced;
        }
        self.show_plugin_log_change(plugin, change);
    }

    /// 把各次后台运行途中已读完的输出行写入所属插件的输出记录。
    pub(in crate::app) fn drain_plugin_output(&mut self) {
        let taken: Vec<_> = (self.plugin_runtime.command_runs.running.commands())
            .filter_map(|running| {
                let text = running.live.take(false)?;
                Some((
                    (running.plugin.clone(), running.run, running.title.clone()),
                    text,
                ))
            })
            .collect();
        for ((plugin, run, title), text) in taken {
            self.write_plugin_log(&plugin, run, &title, (&text.0, text.1));
        }
    }

    /// 按记录的变化 `change` 更新打开着的插件 `plugin` 的记录标签。
    fn show_plugin_log_change(&mut self, plugin: &str, change: LogChange) {
        let Some(&tab) = self.plugin_runtime.command_runs.logs.tabs.get(plugin) else {
            return;
        };
        let title = t!("plugin-log-title", name = self.plugin_display_name(plugin));
        let refreshed = match change {
            LogChange::Appended(more) => {
                (self.editor).refresh_output_at(tab, &title, Some(&more), "")
            }
            LogChange::Replaced => {
                let text = self
                    .plugin_runtime
                    .command_runs
                    .logs
                    .text(plugin)
                    .unwrap_or_default();
                self.editor.refresh_output_at(tab, &title, None, &text)
            }
        };
        if refreshed {
            self.relayout();
            self.request_redraw();
        }
    }

    /// 在只读标签中打开插件 `plugin` 的输出记录，没有记录时说明尚未运行。
    pub(in crate::app) fn show_plugin_log(&mut self, plugin: &str) {
        let text = (self.plugin_runtime.command_runs.logs.text(plugin))
            .unwrap_or_else(|| t!("plugin-log-empty").to_owned());
        self.show_plugin_log_text(plugin, &text);
    }

    /// 在插件 `plugin` 的输出记录标签中显示 `text`，已有该标签时复用。
    pub(in crate::app) fn show_plugin_log_text(&mut self, plugin: &str, text: &str) {
        let title = t!("plugin-log-title", name = self.plugin_display_name(plugin));
        let logs = &mut self.plugin_runtime.command_runs.logs;
        let tab = self
            .editor
            .show_output_at(logs.tabs.get(plugin).copied(), &title, text);
        logs.tabs.insert(plugin.to_owned(), tab);
        // 失败通知的「查看输出」打开的正是这份记录，从别处打开后同样收起这些通知。
        self.dismiss_notices_with(&NoticeAction::PluginLog(plugin.to_owned()));
        self.set_focus(Focus::Editor);
        self.close_settings();
        self.relayout();
        self.request_redraw();
    }

    /// 插件设置页「输出记录」一行的「查看」：打开第 `index` 个插件的输出记录。独立设置窗口把
    /// 本窗口记录的正文交给编辑窗口显示。
    pub(in crate::app) fn show_plugin_page_log(&mut self, index: usize) {
        if self.settings.listed.plugin_logged(index) == 0 {
            return;
        }
        let Some(plugin) = self.plugin_id_at(index) else {
            return;
        };
        if self.is_settings_window() {
            let text = (self.plugin_runtime.command_runs.logs.text(&plugin))
                .unwrap_or_else(|| t!("plugin-log-empty").to_owned());
            self.hand_to_editor(crate::winc::EditorRequest::PluginLog(plugin, text));
        } else {
            self.show_plugin_log(&plugin);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 记录超过上限时只从开头删去整行，保留最新的运行和总次数。
    #[test]
    fn the_log_drops_whole_lines_from_the_front_past_the_limit() {
        let mut logs = PluginLogs::default();
        let line = "x".repeat(99);
        let body = format!("{line}\n").repeat(100);
        let changes: Vec<LogChange> = (1..=40)
            .map(|run| {
                logs.start("p", run, &format!("[run {run}]"));
                logs.write("p", run, &body, String::new)
            })
            .collect();
        assert!(matches!(changes[0], LogChange::Appended(_)));
        assert_eq!(changes[39], LogChange::Replaced);
        let text = &logs.logs["p"].text;
        assert!(text.len() <= LOG_LIMIT);
        assert!(text.len() > LOG_LIMIT - line.len() - 1);
        let first = text.lines().next().unwrap();
        assert!(first.is_empty() || *first == line || first.starts_with("[run "));
        assert!(text.ends_with(&format!("[run 40]\n{body}")));
        assert_eq!(logs.runs("p"), 40);
        let shown = logs.text("p").unwrap();
        assert!(shown.starts_with(t!("plugin-log-trimmed")));
    }

    /// 删到的位置落在多字节字符中间时不出错，仍从开头删去整行。
    #[test]
    fn the_log_trims_multibyte_text_at_whole_lines() {
        let mut logs = PluginLogs::default();
        let line = "中文输出".repeat(8);
        let body = format!("{line}\n").repeat(1000);
        for run in 1..=8 {
            logs.start("p", run, &format!("[运行 {run}]"));
            logs.write("p", run, &body, String::new);
        }
        let text = &logs.logs["p"].text;
        assert!(text.len() <= LOG_LIMIT);
        let first = text.lines().next().unwrap();
        assert!(first.is_empty() || first == line || first.starts_with("[运行 "));
        assert!(text.ends_with(&format!("[运行 8]\n{body}")));
    }

    /// 界面线程来不及取走时，待写入的各行只留最新的一段，取走时说明删去过内容。
    #[test]
    fn pending_lines_keep_only_the_latest_within_the_limit() {
        let live = LiveOutput::new(Vec::new());
        let chunk = format!("{}\n", "x".repeat(99)).repeat(1000);
        for _ in 0..4 {
            live.push(0, chunk.as_bytes());
            assert!(live.0.lock().lines.len() <= LOG_LIMIT);
        }
        live.push(1, b"last\n");
        let (text, dropped) = live.take(false).unwrap();
        assert!(dropped && text.len() > LOG_LIMIT - 101);
        assert!(text.starts_with(&"x".repeat(99)) && text.ends_with("\nlast"));
        live.push(0, b"next\n");
        assert_eq!(live.take(false), Some(("next".to_owned(), false)));
    }

    /// 没有换行的一行只保留开头，读取途中不会积攒，写入记录后也不会删去之前的运行。
    #[test]
    fn a_long_line_is_cut_and_keeps_earlier_runs() {
        let mut logs = PluginLogs::default();
        logs.start("p", 1, "[run 1]");
        logs.write("p", 1, "earlier", String::new);
        logs.start("p", 2, "[run 2]");
        let live = LiveOutput::new(Vec::new());
        let chunk = "中".repeat(1000);
        for _ in 0..140 {
            live.push(0, chunk.as_bytes());
            assert!(live.0.lock().partial[0].len() <= LINE_LIMIT);
        }
        live.push(0, b"\nnext\n");
        let (text, _) = live.take(false).unwrap();
        let (long, next) = text.split_once('\n').unwrap();
        assert!(long.len() <= LINE_LIMIT + CUT_MARK.len());
        assert!(long.ends_with('…') && !long.contains('\u{FFFD}'));
        assert_eq!(next, "next");
        logs.write("p", 2, &text, String::new);
        let kept = &logs.logs["p"].text;
        assert!(kept.starts_with("[run 1]\nearlier\n\n[run 2]\n"));
    }
}
