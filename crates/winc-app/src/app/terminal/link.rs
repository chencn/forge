//! 终端里的链接：认鼠标所在那一行里的 OSC 8 超链接、网址和存在的文件
//! （`路径:行:列`，也认不带行号的路径）。停住时提示指向哪里；按住 ⌘ 时画下划线，⌘ 单击打开：
//! 网址交给系统，文件在编辑区打开到那一行那一列，⌘⇧ 单击在文件树里定位。
//!
//! 只看鼠标所在的一行（网址连同折行的相邻行），不扫整屏和回滚缓冲。相对路径按那一行所在的
//! 命令运行时的目录解析（命令块记着 OSC 7 报的目录），没有块时用 shell 最近报的目录，再没有
//! 用打开的目录。

use std::path::{Path, PathBuf};

use super::App;
use super::helper::{bytes_path, reported_path};
use super::locate::{location_across, position, url_across};
use super::tab::{TermTab, cells_text, col_at, logical_text};
use crate::app::NoticeKind;
use crate::app::plugins::problems::char_column;
use crate::system;
use cpui_render::Rect;
use winc_editor::goto::{self, TargetPos};
use winc_pty::protocol::Line;

/// 链接指向哪里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// 网址，交给系统打开。
    Url(String),
    /// 文件或目录；行号、列号从 1 起。
    File {
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
    },
    /// 插件问题匹配器认出的文件位置。行号从 1 起，列号是行内从 1 起的 UTF-8 字节数。
    Problem {
        path: PathBuf,
        line: usize,
        col: Option<usize>,
    },
}

/// 鼠标下的链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TermLink {
    /// 链接所在的标签。
    pub tab: u16,
    /// 链接所在的绝对行号。
    pub line: u64,
    /// 链接在这一行里从第几格开始。
    pub start: usize,
    /// 链接的结束格（不含）。
    pub end: usize,
    /// 链接指向哪里。
    pub target: Target,
}

/// `file://主机/路径` 里的路径和位置：路径末尾的 `:行[:列]`，或片段中的行号锚点（`#L42`、
/// `#L42C5`、`#42`）；查询（`?…`）不属于路径。
///
/// 先分出位置再解码百分号编码，文件名中编码过的 `%23`、`%3A` 不会被当作位置。编译器输出的
/// `(行,列)` 不会出现在地址里，不认。
fn file_url(url: &str) -> Option<(PathBuf, Option<TargetPos>)> {
    let rest = url.strip_prefix("file://")?;
    let rest = &rest[rest.find('/')?..];
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let path = rest.split_once('?').map_or(rest, |(path, _)| path);
    let (path, pos) = match goto::split_position(path) {
        (head, Some(pos)) if path[head.len()..].starts_with(':') => (head, Some(pos)),
        _ => (path, None),
    };
    let pos = pos.or_else(|| goto::parse_anchor(fragment));
    Some((PathBuf::from(percent_decode(path)), pos))
}

/// `file://` 地址中的路径与位置指向的文件。
///
/// 地址中的 Windows 盘符路径写作 `/C:/…`。打开的目录在远端主机上时，这正是那台主机上路径的
/// 写法，交给 [`reported_path`] 换算；否则在 Windows 上是本机路径，去掉开头的斜杠，不再当作
/// WSL 发行版中的路径。
fn file_url_target(
    root: Option<&Path>,
    (path, pos): (PathBuf, Option<TargetPos>),
) -> Option<Target> {
    let remote = root.is_some_and(|root| winc_backend::locate(root).is_some());
    let path = match path.to_str() {
        Some(text) if cfg!(windows) && !remote && drive_path(text) => PathBuf::from(&text[1..]),
        _ => reported_path(root, path)?,
    };
    let (line, col) = line_col(pos);
    Some(Target::File { path, line, col })
}

/// 位置的行号和列号（从 1 起）；终端里认出的位置都是正数行号，不带范围的终点。
fn line_col(pos: Option<TargetPos>) -> (Option<usize>, Option<usize>) {
    pos.map_or((None, None), |pos| (Some(pos.line as usize), pos.col))
}

/// `text` 是否为 `/C:/…` 形式的盘符路径。
fn drive_path(text: &str) -> bool {
    matches!(text.as_bytes(), [b'/', drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 向前、向后各查看的折行数上限：128 行在 80 列时约 1 万个字符，超过常见网址的长度上限；
/// 限制它避免在很长的单行输出上逐行回溯。
const WRAP_ROWS: usize = 128;

/// 第 `line` 行所在的逻辑行：折行连在一起的各显示行，以及第 `line` 行在其中的下标。
///
/// 回滚缓冲中尚未取回的行截断逻辑行。
fn logical_rows(tab: &TermTab, line: u64) -> (Vec<&Line>, usize) {
    let wraps = |l: u64| tab.line(l).is_some_and(|row| row.wrapped);
    let mut first = line;
    while first > tab.history.0 && line - first < WRAP_ROWS as u64 && wraps(first - 1) {
        first -= 1;
    }
    let mut rows = Vec::new();
    let mut at = first;
    while let Some(row) = tab.line(at) {
        rows.push(row);
        if !row.wrapped || at >= line + WRAP_ROWS as u64 {
            break;
        }
        at += 1;
    }
    (rows, (line - first) as usize)
}

/// 第 `col` 格上的 OSC 8 超链接：编号相同的相邻样式段合成一段，止于这一行最后一个字。
///
/// 文件链接的地址里没有位置时，取显示文字末尾的位置（`src/main.rs:42:5`，冒号前须是这个文件的
/// 名字，`notes:3` 这样本身带冒号的文件名不算），没有再取链接后面紧跟的、不属于其他链接的
/// `:行[:列]` 或 `(行[,列])`（ripgrep 等把行号写在链接之后）；后者算作链接的一部分。
///
/// 不在 OSC 8 链接上时返回 `None`，由调用方按显示的文字识别；其他协议的链接同样如此，显示的
/// 文字可以与实际地址不同。文件链接的路径不能在编辑器中打开时返回 `Some(None)`。
fn osc8_at(
    tab: &TermTab,
    text: &Line,
    col: usize,
    root: Option<&Path>,
) -> Option<Option<(usize, usize, Target)>> {
    let width: usize = winc_pty::width::cells(&text.text).map(|(_, w)| w).sum();
    let mut groups = text
        .runs
        .chunk_by(|a, b| a.style.link == b.style.link)
        .peekable();
    while let Some(group) = groups.next() {
        let start = usize::from(group[0].start);
        if col < start {
            return None;
        }
        let next = groups
            .peek()
            .map(|g| (usize::from(g[0].start), g[0].style.link));
        let end = next.map_or(width, |(at, _)| at).min(width);
        let id = group[0].style.link;
        let Some(uri) = (id != 0).then(|| tab.link(id)).flatten() else {
            continue;
        };
        let Some(file) = file_url(uri) else {
            if col < end && system::openable_url(uri) {
                return Some(Some((start, end, Target::Url(uri.clone()))));
            }
            continue;
        };
        // 链接后面紧跟的位置：只读到下一个链接之前。
        let limit = match next {
            Some((_, 0)) => (groups.clone().nth(1)).map_or(width, |g| usize::from(g[0].start)),
            _ => end,
        };
        let after: Vec<char> = cells_text(text, end, limit.min(width)).chars().collect();
        let trailing = position(&after, 0);
        let stop = end + trailing.map_or(0, |(.., stop)| stop);
        if col >= stop {
            continue;
        }
        let Some(mut target) = file_url_target(root, file) else {
            return Some(None);
        };
        if let Target::File { path, line, col } = &mut target
            && line.is_none()
        {
            let label = cells_text(text, start, end);
            (*line, *col) = match goto::split_position(&label) {
                (name, Some(pos)) if Path::new(name.trim()).file_name() == path.file_name() => {
                    line_col(Some(pos))
                }
                _ => trailing.map_or((None, None), |(line, col, _)| (Some(line), col)),
            };
        }
        return Some(Some((start, stop, target)));
    }
    None
}

/// 终端输出里的路径 `text` 开头的 `~` 换成用户的主目录（提示符里常这样写）；远端的主目录这里
/// 不知道，不换。
fn expand_home(root: Option<&Path>, text: &str) -> Option<PathBuf> {
    let rest = text.strip_prefix('~')?;
    if !(rest.is_empty() || rest.starts_with(['/', '\\']))
        || root.is_some_and(winc_backend::is_remote)
    {
        return None;
    }
    let home = crate::app::workspace::picker::home_dir()?;
    Some(home.join(rest.trim_start_matches(['/', '\\'])))
}

/// 第 `line` 行第 `col` 格上的链接。
///
/// 不带分隔符和点的词（`src`、`Makefile`）只在 `held`（按住了打开链接的修饰键）时认：不按键时
/// 鼠标停在任何一个词上都去查它是否存在，且提示会不停地冒出来。
fn link_at(
    tab: &TermTab,
    line: u64,
    col: usize,
    root: Option<&Path>,
    held: bool,
    exists: &dyn Fn(&Path, bool) -> bool,
) -> Option<(usize, usize, Target)> {
    let text = tab.line(line)?;
    if let Some(link) = plugin_problem_at(tab, logical_text(text), col) {
        return Some(link);
    }
    if let Some(link) = osc8_at(tab, text, col, root) {
        return link;
    }
    // 网址按折行连在一起的逻辑行识别：超过面板宽度的网址取完整的地址。
    let (rows, at) = logical_rows(tab, line);
    if let Some((start, end, url)) = url_across(&rows, at, col) {
        let target = match file_url(&url) {
            Some(path) => file_url_target(root, path)?,
            None => Target::Url(url),
        };
        return Some((start, end, target));
    }
    let found = location_across(&rows, at, col, true)?;
    let plain = !found.path.contains(['/', '\\', '.']);
    if plain && !held {
        return None;
    }
    let path = match expand_home(root, &found.path) {
        Some(home) => home,
        None => reported_path(root, PathBuf::from(&found.path))?,
    };
    let path = if path.is_absolute() {
        path
    } else {
        let block = tab.block_at(line).map(|i| &tab.blocks[i]);
        // 命令块的目录是 shell 报告的原值；标签的目录已经换算过。
        let cwd = match block.map(|b| &b.cwd).filter(|c| !c.is_empty()) {
            Some(cwd) => reported_path(root, bytes_path(cwd)),
            None => Some(&tab.cwd).filter(|c| !c.is_empty()).map(|cwd| {
                let cwd = bytes_path(cwd);
                match root {
                    Some(root) => super::helper::terminal_path(root, cwd),
                    None => cwd,
                }
            }),
        }
        .or_else(|| root.map(Path::to_path_buf))?;
        winc_backend::join(&cwd, path.to_str()?)
    };
    exists(
        &path,
        found.line.is_some() || found.path.contains(['/', '\\']) || held && !plain,
    )
    .then_some((
        found.start,
        found.end,
        Target::File {
            path,
            line: found.line,
            col: found.col,
        },
    ))
}

fn plugin_problem_at(tab: &TermTab, text: &str, col: usize) -> Option<(usize, usize, Target)> {
    use crate::app::plugins::{problems::resolve_path, program_platform};

    let run = tab.run.as_ref()?;
    let patterns = &run.plugin.as_ref()?.command.problem_patterns;
    let problem = patterns.iter().find_map(|pattern| pattern.captures(text))?;
    let end = col_at(text, text.len());
    if col >= end {
        return None;
    }
    let cwd = run.working_directory();
    let path = resolve_path(&cwd, program_platform(Some(&cwd)), problem.file)?;
    Some((
        0,
        end,
        Target::Problem {
            path,
            line: problem.line,
            col: problem.column,
        },
    ))
}

impl App {
    /// 鼠标动了或者修饰键变了：鼠标在网格上时认鼠标下的链接；按住 ⌘（别的系统上是 Ctrl）时
    /// 它成为可以点开的链接。
    pub(in crate::app) fn update_terminal_link(&mut self) {
        let held = if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        };
        let (x, y) = self.pointer.mouse;
        let view = self.terminal_view();
        // 吸顶的命令行、折起的那一行底下的字看不见，不认链接。
        let pointed = if view.contains(x, y) && self.terminal_shows_line(y) {
            self.terminal_point(x, y, false).and_then(|point| {
                let tab = self.terminal.tab()?;
                let root = self.terminal_root(tab.id);
                let root = root.as_deref();
                let exists = |path: &Path, explicit| self.terminal_target(root, path, explicit);
                let (start, end, target) =
                    link_at(tab, point.line, point.col, root, held, &exists)?;
                Some(TermLink {
                    tab: tab.id,
                    line: point.line,
                    start,
                    end,
                    target,
                })
            })
        } else {
            None
        };
        let link = pointed.clone().filter(|_| held);
        if pointed != self.terminal.pointed {
            self.terminal.pointed = pointed;
            self.request_redraw();
        }
        if link != self.terminal.link {
            self.terminal.link = link;
            self.update_cursor_icon();
            self.request_redraw();
        }
    }

    /// 返回悬停提示指向的链接：它在窗口中的范围和指向哪里。
    ///
    /// 只在鼠标仍停在链接上时返回：内容滚动之后不再提示原来的链接。
    pub(crate) fn terminal_link_tip(&self) -> Option<(Rect, String)> {
        let link = self.terminal.pointed.as_ref()?;
        let (x, y) = self.pointer.mouse;
        let point = self.terminal_point(x, y, false)?;
        let on = point.line == link.line && (link.start..link.end).contains(&point.col);
        if !on || self.terminal.tab()?.id != link.tab {
            return None;
        }
        let (cell, height) = (self.metrics.terminal_cell, self.fonts.terminal_line_height);
        let (_, origin) = self.terminal_origin();
        let top = origin + ((y - origin) / height).floor() * height;
        let left = self.terminal_grid().x + link.start as f32 * cell;
        let anchor = Rect::new(left, top, (link.end - link.start) as f32 * cell, height);
        let (path, line, col) = match &link.target {
            Target::Url(url) => return Some((anchor, url.clone())),
            Target::File { path, line, col } => (path, *line, *col),
            Target::Problem { path, line, col } => (path, Some(*line), *col),
        };
        let relative = self.relative_path(path);
        let mut text = relative.unwrap_or_else(|| path.display().to_string());
        if let Some(line) = line {
            text += &format!(":{line}");
            if let Some(col) = col {
                text += &format!(":{col}");
            }
        }
        Some((anchor, text))
    }

    /// ⌘ 单击：打开鼠标下的链接（`reveal` 为真时文件在文件树里定位）。
    ///
    /// 有链接时返回真。
    pub(in crate::app) fn open_terminal_link(&mut self, reveal: bool) -> bool {
        self.update_terminal_link();
        let Some(link) = self.terminal.link.take() else {
            return false;
        };
        match link.target {
            Target::Url(url) => {
                // 远端终端里指向回环地址的网址：先把端口转发到本机，转发完再打开。
                let remote = self.terminal_remote_target(link.tab);
                if !remote.is_some_and(|target| self.open_remote_url(target, &url))
                    && let Err(e) = system::open_url(&url)
                {
                    self.notify(
                        NoticeKind::Error,
                        winc_i18n::t!("terminal-link-open-failed", error = e.to_string()),
                    );
                }
            }
            Target::File { path, .. } | Target::Problem { path, .. } if reveal => {
                let doc_path = self.editor.document_path(&path);
                if self.path_in_workspace(&doc_path) {
                    self.show_files();
                    self.reveal_path(&doc_path);
                }
            }
            Target::File {
                path,
                line: Some(line),
                col,
            } => {
                self.open_text_path(&path);
                self.jump_to(line - 1, col.unwrap_or(1) - 1, 0);
            }
            Target::File {
                path, line: None, ..
            } => {
                self.open_terminal_path(path);
            }
            Target::Problem { path, line, col } => {
                self.open_path_then(&path, move |app| {
                    let byte = col.unwrap_or(1) - 1;
                    let col = (app.editor.active())
                        .map_or(byte, |doc| char_column(doc.text(), line - 1, byte));
                    app.go_to(line - 1, col, 0);
                });
            }
        }
        self.request_redraw();
        true
    }

    /// 打开终端链接指向的无行号路径：本机和已知类型的远端路径直接分发；未知类型的远端路径在
    /// 后台线程检查是否为目录，避免阻塞界面线程。
    fn open_terminal_path(&mut self, path: PathBuf) {
        if !winc_backend::is_remote(&path) {
            let is_dir = self.is_folder(&path);
            self.open_terminal_resolved(path, is_dir);
            return;
        }
        if let Some(is_dir) = self.known_folder(&path) {
            self.open_terminal_resolved(path, is_dir);
            return;
        }
        let Some(proxy) = self.link.proxy.clone() else {
            self.open_terminal_resolved(path, false);
            return;
        };
        let _ = std::thread::Builder::new()
            .name("winc-terminal-link".into())
            .spawn(move || {
                let is_dir = winc_backend::fs::is_dir(&path);
                let _ = proxy.send_event(crate::app::UserEvent::TerminalLinkResolved(path, is_dir));
            });
    }

    /// 终端链接的远端类型检查完成后的分发：目录在工作区内定位、在工作区外打开文件夹；文件照常
    /// 在编辑区打开。
    pub(in crate::app) fn open_terminal_resolved(&mut self, path: PathBuf, is_dir: bool) {
        if is_dir {
            self.open_terminal_folder(&path);
        } else {
            self.open_path(&path);
        }
    }

    /// `path` 是否落在当前打开的工作区任一根目录下。
    fn path_in_workspace(&self, path: &Path) -> bool {
        self.editor
            .workspace
            .as_ref()
            .is_some_and(|ws| ws.folder_of(path).is_some())
    }

    /// 在当前工作区内定位目录 `path`，不在工作区内（或未打开工作区）时作为文件夹打开。
    fn open_terminal_folder(&mut self, path: &Path) {
        let doc_path = self.editor.document_path(path);
        if self.path_in_workspace(&doc_path) {
            self.show_files();
            self.reveal_path(&doc_path);
        } else {
            self.open_folder(path);
        }
    }
}

#[cfg(test)]
mod tests;
