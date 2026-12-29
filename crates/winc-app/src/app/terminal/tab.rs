//! 一个终端标签在主程序这边的状态：可见的一屏、看回滚时缓存的历史行、选区、查找的匹配。
//!
//! 行用绝对行号（[`Point::line`]）指：回滚缓冲里的行就是它在辅助进程里的行号，屏幕上第 `r` 行是
//! `history.1 + r`；屏幕滚出一行时那一行进回滚缓冲、行号不变，选区和查找不会因新输出错位。重排、
//! 清屏以后行号全部重来（帧的 `full`），选区和缓存一起清掉；网格上的行按「显示行」数，折起的命令块
//! 只占一行（[`ViewRow`]），`scroll` 是往上翻的显示行数。

use std::collections::BTreeMap;
use std::time::Instant;

use winc_i18n::t;
use winc_pty::protocol::{
    Attrs, Block, Cursor, Frame, Line, Modes, ProgramStatus, Size, StatusState,
};
use winc_pty::width::cells;

/// 看回滚时在可见范围上下各多缓存几屏的历史行（屏）：向上滚动时先有一段已缓存的
/// 行，不必每行都等辅助进程回答。
const CACHE_SCREENS: usize = 2;

/// 网格上的一个位置：绝对行号和第几格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Point {
    /// 绝对行号：辅助进程给这一行编的号，从会话开始算起。
    pub line: u64,
    /// 这一行里的第几格（显示格，从 0 起）。
    pub col: usize,
}

/// 选区按什么单位扩大：单击拖动按字，双击按词，三击按行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    /// 按字。
    Char,
    /// 按词（路径里的 `/`、`:` 也算词的一部分）。
    Word,
    /// 按整行。
    Line,
}

/// 选区。
///
/// `anchor` 是按下的地方，`head` 跟着鼠标走；画和复制时按 [`Unit`] 扩到整词、整行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    /// 按下的位置。
    pub anchor: Point,
    /// 跟着鼠标走的那一端。
    pub head: Point,
    /// 扩大的单位。
    pub unit: Unit,
}

/// 网格上的一行显示什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewRow {
    /// 这个绝对行号的那一行。
    Line(u64),
    /// 第几个块（[`TermTab::blocks`] 里的下标）折起来的输出，藏了几行。
    Fold(usize, u64),
}

impl ViewRow {
    /// 这一行对应的绝对行号；折起的一段取它的第一行。
    pub fn line(self, tab: &TermTab) -> u64 {
        match self {
            ViewRow::Line(line) => line,
            // 折起的那一段可能开头已经滚出了回滚缓冲：取还在的第一行。
            ViewRow::Fold(block, _) => tab.blocks[block]
                .output
                .unwrap_or_default()
                .max(tab.history.0),
        }
    }
}

/// 沿软换行向上、向下各查看的显示行数上限：1024 行在 80 列时约 8 万个字符，超过常见的单条
/// 命令和路径；限制它避免在很长的单行输出上逐行回溯，选择范围每帧都会计算。
const WRAP_ROWS: u64 = 1024;

/// 一段折起来的行：`start..end`（绝对行号），属于第 `block` 个块。
#[derive(Debug, Clone, Copy)]
struct Fold {
    /// 折起的第一行（绝对行号）。
    start: u64,
    /// 折起部分之后的第一行（绝对行号，不含在折起的范围里）。
    end: u64,
    /// 块在 [`TermTab::blocks`] 里的下标。
    block: usize,
}

/// 显示行的排法：[`TermTab::layout`]。
struct Layout {
    /// 折起的各段，按位置排好。
    folds: Vec<Fold>,
    /// 回滚缓冲第一行的行号（第 0 个显示行）。
    first: u64,
    /// 一共有几个显示行。
    len: u64,
    /// 看最新输出时网格最后一行的下一个显示行：一般是 `len`，见 [`TermTab::preview_end`]。
    end: u64,
}

impl Layout {
    /// 网格第一行是第几个显示行。
    fn top(&self, tab: &TermTab) -> u64 {
        self.end
            .saturating_sub(tab.grid_rows() as u64 + tab.scroll as u64)
    }

    fn display_of(&self, line: u64) -> u64 {
        let line = line.max(self.first);
        let mut d = line - self.first;
        for fold in &self.folds {
            if fold.start >= line {
                break;
            }
            if line < fold.end {
                d -= line - fold.start;
                break;
            }
            d -= fold.end - fold.start - 1;
        }
        d
    }

    fn row_at(&self, d: u64) -> Option<ViewRow> {
        if d >= self.len {
            return None;
        }
        let mut line = self.first + d;
        for fold in &self.folds {
            if fold.start == line {
                return Some(ViewRow::Fold(fold.block, fold.end - fold.start));
            }
            if fold.start > line {
                break;
            }
            line += fold.end - fold.start - 1;
        }
        Some(ViewRow::Line(line))
    }
}

/// 终端不能再用的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TabEnd {
    /// shell 退出了：退出码。
    Exited(i32),
    /// 伪终端断开了，其中的进程可能还在运行。
    Disconnected,
}

/// 一个终端标签。
pub(crate) struct TermTab {
    /// 标签编号，辅助进程用它区分各标签；面板内唯一。
    pub id: u16,
    /// 标签的进程内单调实例号，避免编号回收或重启后误操作新标签。
    pub(in crate::app) instance: u64,
    /// 屏幕上的行。
    pub rows: Vec<Line>,
    /// 光标在屏幕上的位置。
    pub cursor: Cursor,
    /// 程序当前开着的终端模式。
    pub modes: Modes,
    /// Kitty 键盘协议的标志位。
    pub keyboard: u8,
    /// 用户起的名字（双击标签重命名），没起时为空。
    pub name: String,
    /// 程序设的标题（OSC 0、2）。
    pub title: String,
    /// 前台进程的名字。
    pub process: String,
    /// 这个终端不能再用了：为什么；还能用时为 `None`。
    pub ended: Option<TabEnd>,
    /// 从菜单选的 shell 的启动命令；`None` 是默认 shell。
    pub shell: Option<String>,
    /// 是否向其中输入过内容。
    pub typed: bool,
    /// 保存最近输出的文件名（见 `App::terminal_outputs_dir`）；不保存时为 `None`。
    pub output: Option<String>,
    /// 启动此终端时连接的 SSH 主机；本机、WSL 和任务终端为 `None`。
    pub(crate) remote_target: Option<winc_backend::Target>,
    /// 标签上是否显示主机：终端的主机不是打开的目录所在的主机。
    host_shown: bool,
    /// 要显示主机时、没有用户起的名字的标签上的名字，含主机。其余情况为空。
    remote_label: String,
    /// 标签运行的配置；普通的 shell 标签为 `None`。
    pub run: Option<crate::app::terminal::run::RunEntry>,
    /// 程序退出后重新运行配置。
    pub rerun: bool,
    /// 程序是用户停止的，不是自己退出的。
    pub stopped: bool,
    /// 最近一次告诉辅助进程的尺寸。
    pub size: Size,
    /// 收到了一帧还没给额度。
    pub credit_due: bool,
    /// 回滚缓冲里的行号范围（帧里报的）。
    pub history: (u64, u64),
    /// 最近一次清屏时回滚缓冲末尾的行号（帧里报的）：此前的行改尺寸时不拉回屏幕。
    pub cleared: u64,
    /// 往上翻了几行；0 表示看着最新的输出。
    pub scroll: usize,
    /// 在 `scroll` 之外继续往上翻的不足一行的部分（行，`0.0..1.0`），滚轮和触控板按像素滚动时使用。
    pub scroll_frac: f32,
    /// 全屏程序要了鼠标、备用屏改发方向键时，攒下的不到一行的滚动量（行）。
    pub scroll_rest: f32,
    /// 面板放不下一整行的零头（行，`0.0..1.0`），见 [`TermTab::viewport`]。
    pub slack: f32,
    /// 缓存的历史行，按行号。
    cache: BTreeMap<u64, Line>,
    /// 已经向辅助进程要了、还没回来的范围，避免每帧重复要。
    pub requested: Option<(u64, u64)>,
    /// 当前的选区；没有选区时为 `None`。
    pub selection: Option<Selection>,
    /// 等历史行取回后复制选区时，复制完是否清除选区（见 `App::terminal_copy`）。
    pub clear_after_copy: bool,
    /// 命令块，按位置从上到下（辅助进程发来的，见 [`Block`]）。
    pub blocks: Vec<Block>,
    /// 按还没到的那一帧的行号算的块（`Blocks` 的 `early`）：那一帧到了换上。
    pub early_blocks: Option<Vec<Block>>,
    /// 折起输出的块的编号。
    pub folded: Vec<u32>,
    /// 不在看这个标签时有命令结束了，标签上亮一个点：最后结束的那条失败了没有。
    pub unseen: Option<bool>,
    /// 程序报告的状态（OSC 7501），见 [`TermTab::mark`]。
    pub status: Option<ProgramStatus>,
    /// 程序报告完成或出错以后用户已经看过这个标签：不再为它亮点。
    pub status_seen: bool,
    /// 面板上放得下几行（0 表示和屏幕一样）。
    ///
    /// 新的尺寸告诉了辅助进程、重排好的屏幕还没回来时，
    /// 屏幕还是原来的行数，按辅助进程重排的规则先排出来（见 [`TermTab::view_top`]），回来以后
    /// 不跳。
    pub shown: usize,
    /// 发出了新的尺寸（`size`），还在等那个尺寸的一帧：什么时候发的。
    ///
    /// 同时只发一个，拖着改大小时
    /// 不会积压一串重排。
    pub resizing: Option<Instant>,
    /// 按面板算出的最新尺寸和它最近一次变化的时刻，发出后仍保留：据此判断大小是否还在变化
    /// （见 `App::sync_terminal`）。
    pub settling: Option<(Size, Instant)>,
    /// 正拖着分隔条：网格上面一屏的历史行也先取来，拖高时露出来的行已经在了，不会先出现空白。
    pub ahead: bool,
    /// 吸顶的命令那一行最近一次取到的内容（块的编号，行）。
    ///
    /// 改宽度重排以后缓存丢了、重新取回来
    /// 之前先画它，不会先变成一行灰字再变回来。
    kept: Option<(u32, Line)>,
    /// ⌘↑ ⌘↓ 刚跳到的命令（块的编号）。
    ///
    /// 敲字以后清掉。
    pub jump: Option<u32>,
    /// 超链接编号对应的地址（OSC 8）。
    links: Vec<String>,
    /// shell 最近报的当前目录（OSC 7），重新启动时从这里开始；没报过时为空。
    pub cwd: Vec<u8>,
    /// 光标刚换到一个空行的行首（回车、⌃C 以后）：什么时候。
    ///
    /// 提示符还没画出来，这时候不画光标，
    /// 避免它先在行首出现、再跳到提示符后面；行上有了字或者等过了 [`SETTLE`] 才画。
    pub settle: Option<Instant>,
    /// 这个标签拆分出的其余终端；没有拆分时为 `None`。
    pub split: Option<Box<TermSplit>>,
    /// 不在前台时保存的回滚缓冲滚动条状态（拆分时每个终端一份）。
    pub scrollbars: crate::app::Scrollbars,
    /// 终端内联图片（Kitty 图形协议）的缓存与放置列表。
    pub(crate) images: crate::app::terminal::images::TermImages,
}

/// 一个终端标签拆分出的其余终端。
pub(crate) struct TermSplit {
    /// 其余终端，按排列顺序（从左到右或从上到下），前台的终端不在其中。
    pub others: Vec<TermTab>,
    /// 前台的终端在排列中的位置。
    pub at: usize,
    /// 按终端编号保存的拆分方向和份额。
    pub(super) layout: super::split_layout::PaneLayout,
}

/// 光标换到空行行首以后最多藏多久（250 ms，取自调参；见 [`TermTab::settle`]）。
///
/// 慢的提示符（要查 `git` 状态的）超过它就先在行首画出来。
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(250);

/// 标签上状态点的种类，按要紧的程度从高到低。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TabMark {
    /// 程序在等用户处理（批准、回答、登录）。
    Blocked,
    /// 命令失败、程序出错或终端断开。
    Failed,
    /// 命令或程序完成了，用户还没看。
    Finished,
    /// 有程序在运行。
    Busy,
}

impl TermTab {
    /// 标签里的各个终端：前台的在前，其后是拆分出的其余终端。
    pub(crate) fn panes(&self) -> impl Iterator<Item = &TermTab> {
        let others = self.split.as_ref().map_or(&[][..], |s| &s.others[..]);
        std::iter::once(self).chain(others)
    }

    /// 标签里的各个终端，按排列顺序。
    pub(crate) fn split_order(&self) -> Vec<&TermTab> {
        let mut all: Vec<&TermTab> = self.split.iter().flat_map(|s| &s.others).collect();
        all.insert(self.pane_at().min(all.len()), self);
        all
    }

    /// shell 在该标签中的排列位置，即 `split_order` 中的下标。
    pub(in crate::app) fn pane_index(&self, id: u16) -> Option<usize> {
        if self.id == id {
            return Some(self.pane_at());
        }
        let split = self.split.as_ref()?;
        let at = split.others.iter().position(|tab| tab.id == id)?;
        Some(at + usize::from(at >= split.at))
    }

    /// 标签拆分成的终端个数。
    pub(crate) fn pane_count(&self) -> usize {
        self.split.as_ref().map_or(1, |s| s.others.len() + 1)
    }

    /// 前台的终端在排列中的位置。
    pub(crate) fn pane_at(&self) -> usize {
        self.split.as_ref().map_or(0, |s| s.at)
    }

    /// 创建一个空的标签：屏幕为 `size` 行，没有内容，也没有命令块。
    pub fn new(id: u16, size: Size) -> TermTab {
        TermTab {
            id,
            instance: 0,
            rows: vec![Line::default(); usize::from(size.rows)],
            cursor: Cursor {
                visible: true,
                ..Cursor::default()
            },
            modes: Modes::default(),
            keyboard: 0,
            name: String::new(),
            title: String::new(),
            process: String::new(),
            ended: None,
            shell: None,
            typed: false,
            output: None,
            remote_target: None,
            host_shown: false,
            remote_label: String::new(),
            run: None,
            rerun: false,
            stopped: false,
            size,
            credit_due: false,
            history: (0, 0),
            cleared: 0,
            scroll: 0,
            scroll_frac: 0.0,
            scroll_rest: 0.0,
            slack: 0.0,
            cache: BTreeMap::new(),
            requested: None,
            selection: None,
            clear_after_copy: false,
            blocks: Vec::new(),
            early_blocks: None,
            folded: Vec::new(),
            unseen: None,
            status: None,
            status_seen: false,
            shown: 0,
            resizing: None,
            settling: None,
            ahead: false,
            kept: None,
            jump: None,
            links: Vec::new(),
            cwd: Vec::new(),
            settle: None,
            split: None,
            scrollbars: Default::default(),
            images: Default::default(),
        }
    }

    /// 应用一帧。
    ///
    /// 向上翻阅时保留视口位置。高度变化时按当前首行定位，宽度变化重排行号时按比例换算。
    pub fn apply(&mut self, frame: Frame) {
        let rows = usize::from(frame.rows);
        let same_screen = frame.modes.has(Modes::ALT_SCREEN) == self.modes.has(Modes::ALT_SCREEN);
        let scrolled = self.scroll > 0 || self.scroll_frac > 0.0;
        let height_changing = self.rows.len() != rows || self.grid_rows() != self.rows.len();
        let anchor =
            (scrolled && same_screen && !frame.full && height_changing).then(|| self.top());
        if frame.full || self.rows.len() != rows {
            self.rows = vec![Line::default(); rows];
        }
        if frame.full {
            self.cache.clear();
            self.requested = None;
            self.selection = None;
            // 重排后行号重新编排，重排前的位置无法逐行对应：按回滚缓冲行数的比例换算往上翻的
            // 行数，看着的内容大致不动；回滚缓冲被清空时回到底部。
            let old = self.history.1.saturating_sub(self.history.0).max(1);
            let new = frame.history.1.saturating_sub(frame.history.0);
            self.scroll = if same_screen {
                (self.scroll as u128 * u128::from(new) / u128::from(old)) as usize
            } else {
                0
            };
            self.scroll_frac = 0.0;
        } else if !same_screen {
            // 换了一屏：往上翻的位置、选区都是另一屏的，回到底部。
            self.selection = None;
            self.scroll = 0;
            self.scroll_frac = 0.0;
            self.scroll_rest = 0.0;
        } else if scrolled && anchor.is_none() {
            let grown = frame.history.1.saturating_sub(self.history.1);
            self.scroll += grown as usize;
        }
        self.rows.rotate_left(usize::from(frame.scroll).min(rows));
        for (row, line) in frame.lines {
            if let Some(slot) = self.rows.get_mut(usize::from(row)) {
                *slot = line;
            }
        }
        let moved = (frame.cursor.row, frame.cursor.col) != (self.cursor.row, self.cursor.col);
        self.cursor = frame.cursor;
        // 全屏程序（例如在空行上移动光标）是有意把光标留在该位置，不隐藏。
        let blank = self.cursor.col == 0
            && !frame.modes.has(Modes::ALT_SCREEN)
            && self
                .rows
                .get(usize::from(self.cursor.row))
                .is_none_or(|line| line.text.trim().is_empty());
        self.settle = match self.settle {
            _ if !blank || frame.full => None,
            Some(at) => Some(at),
            None => moved.then(Instant::now),
        };
        self.modes = frame.modes;
        self.keyboard = frame.keyboard;
        self.history = frame.history;
        self.cleared = frame.cleared;
        if let Some(line) = anchor {
            self.scroll = self
                .max_scroll()
                .saturating_sub(self.display_of(line) as usize);
        }
        self.clamp_scroll();
        self.prune();
        self.images.prune_history(self.history.0);
        if !frame.full {
            self.keep_sticky(false);
        }
    }

    /// 记下吸顶的命令那一行（见 `kept`）。
    ///
    /// `again` 为假时同一个块记过了就不再记（每一帧都会走
    /// 这里，命令行本身很少变）。
    fn keep_sticky(&mut self, again: bool) {
        let Some(block) = self.sticky().map(|i| &self.blocks[i]) else {
            return;
        };
        if !again && self.kept.as_ref().is_some_and(|(id, _)| *id == block.id) {
            return;
        }
        if let Some(line) = self.line(block.command) {
            self.kept = Some((block.id, line.clone()));
        }
    }

    /// 吸顶的块（`blocks` 里第几个）的命令那一行：缓存里有的，没有时最近一次取到的。
    ///
    /// # Panics
    ///
    /// `index` 超出 `blocks` 的范围时 panic。
    pub fn sticky_line(&self, index: usize) -> Option<&Line> {
        let block = &self.blocks[index];
        self.line(block.command).or_else(|| {
            self.kept
                .as_ref()
                .filter(|(id, _)| *id == block.id)
                .map(|(_, line)| line)
        })
    }

    /// 超链接编号对应的地址（OSC 8）。
    ///
    /// 辅助进程从 1 起按顺序编号，用列表存。
    pub fn set_link(&mut self, id: u16, uri: String) {
        let index = usize::from(id).saturating_sub(1);
        if self.links.len() <= index {
            self.links.resize(index + 1, String::new());
        }
        self.links[index] = uri;
    }

    /// 超链接编号 `id` 对应的地址（OSC 8）；该编号没有地址时返回 `None`。
    pub fn link(&self, id: u16) -> Option<&String> {
        let uri = self.links.get(usize::from(id).checked_sub(1)?)?;
        (!uri.is_empty()).then_some(uri)
    }

    /// 标签上的状态点：程序在等用户处理、出错或失败、完成了还没看、正在运行；都没有时为
    /// `None`。
    pub fn mark(&self) -> Option<TabMark> {
        let status = self.status.as_ref().map(|s| s.state);
        let unread = !self.status_seen;
        match (status, self.unseen) {
            (Some(StatusState::Blocked), _) => Some(TabMark::Blocked),
            (Some(StatusState::Error), _) if unread => Some(TabMark::Failed),
            (_, Some(true)) => Some(TabMark::Failed),
            (Some(StatusState::Done), _) if unread => Some(TabMark::Finished),
            (_, Some(false)) => Some(TabMark::Finished),
            (Some(StatusState::Working), _) => Some(TabMark::Busy),
            _ => self.busy().map(|_| TabMark::Busy),
        }
    }

    /// 程序报告的状态写成一句话：程序名（没有时是标签名）和说明；说明依次取 `msg`、`title`，
    /// 都没有时按等用户处理的原因或出错写，报告了进度时后面加上百分比。没有说明也没有进度时
    /// 为 `None`。
    pub fn status_text(&self) -> Option<String> {
        use winc_pty::protocol::StatusKind;
        let status = self.status.as_ref()?;
        let detail = (status.msg.as_deref()).or(status.title.as_deref()).or(
            match (status.state, status.kind) {
                (StatusState::Blocked, Some(StatusKind::Permission)) => {
                    Some(t!("terminal-status-permission"))
                }
                (StatusState::Blocked, Some(StatusKind::Question)) => {
                    Some(t!("terminal-status-question"))
                }
                (StatusState::Blocked, Some(StatusKind::Auth)) => Some(t!("terminal-status-auth")),
                (StatusState::Blocked, None) => Some(t!("terminal-status-blocked")),
                (StatusState::Error, _) => Some(t!("terminal-status-error")),
                _ => None,
            },
        );
        let progress = status.progress.map(|p| format!("{p}%"));
        let detail = match (detail, progress) {
            (Some(detail), Some(progress)) => format!("{detail} · {progress}"),
            (detail, progress) => detail.map(str::to_owned).or(progress)?,
        };
        let app = status.app.as_deref().unwrap_or(self.label());
        Some(t!(
            "terminal-notification",
            title = app,
            body = detail.as_str()
        ))
    }

    /// 标签上的状态点：拆分时取各个终端里最要紧的一个（见 [`Self::mark`]）。
    pub fn group_mark(&self) -> Option<TabMark> {
        let others = self.split.iter().flat_map(|s| &s.others);
        std::iter::once(self)
            .chain(others)
            .filter_map(Self::mark)
            .min()
    }

    /// 标签的悬停提示：拆分时取各个终端里最要紧的程序状态（见 [`Self::status_text`]）。
    pub fn group_status_text(&self) -> Option<String> {
        let others = self.split.iter().flat_map(|s| &s.others);
        std::iter::once(self)
            .chain(others)
            .filter(|tab| tab.status_text().is_some())
            .min_by_key(|tab| tab.mark())
            .and_then(Self::status_text)
    }

    /// 用户看到了这个标签：命令结束的点、程序报告的完成和出错都不再亮。
    pub fn mark_seen(&mut self) {
        self.unseen = None;
        self.status_seen = true;
    }

    /// 是否处于普通主屏 shell 状态（未退出、非任务终端、未开启 Kitty 键盘协议或备用屏/鼠标捕获）。
    pub(super) fn is_plain_shell(&self) -> bool {
        self.ended.is_none()
            && self.run.is_none()
            && self.keyboard == 0
            && ![
                Modes::ALT_SCREEN,
                Modes::MOUSE_PRESS,
                Modes::MOUSE_DRAG,
                Modes::MOUSE_MOTION,
            ]
            .into_iter()
            .any(|mode| self.modes.has(mode))
    }

    /// 里面有程序在运行时返回它的名字（关标签前要确认）：shell 报了正在运行的命令，或者前台进程
    /// 不是 shell 本身。
    pub fn busy(&self) -> Option<&str> {
        const SHELLS: &[&str] = &[
            "zsh", "bash", "fish", "sh", "dash", "ksh", "tcsh", "csh", "nu",
        ];
        // 伪终端断开时程序可能还在运行，关掉标签会结束它们，仍然要确认。
        if matches!(self.ended, Some(TabEnd::Exited(_))) {
            return None;
        }
        if let Some(run) = &self.run {
            return Some(&run.config.name);
        }
        if let Some(block) = self.blocks.last().filter(|b| b.running()) {
            let text = block.text.trim();
            return Some(if text.is_empty() { &self.process } else { text });
        }
        if self.remote_target.is_some() {
            // 远端 SSH 会话的本机前台进程总是 `ssh`，停在远端提示符时不视为有程序运行；
            // 仅在 shell 集成上报了运行中的命令块或任务终端时才需要确认。
            return None;
        }
        let process = self.process.trim_start_matches('-');
        (!process.is_empty() && !SHELLS.contains(&process)).then_some(process)
    }

    /// 标签上显示的名字：用户起的名字、程序设的标题、前台进程名，都没有时是「终端」。远端主机
    /// 上的终端在名字之后带着主机。
    pub fn label(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else if !self.remote_label.is_empty() {
            &self.remote_label
        } else if !self.title.is_empty() {
            &self.title
        } else if !self.process.is_empty() {
            &self.process
        } else {
            winc_i18n::t!("terminal-tab-default-name")
        }
    }

    /// 设程序的标题（OSC 0、2）。
    pub fn set_title(&mut self, title: String) {
        self.title = title;
        self.refresh_remote_label();
    }

    /// 记下这个终端连接的 SSH 主机。
    #[cfg(test)]
    pub(crate) fn set_remote_target(&mut self, target: Option<winc_backend::Target>) {
        self.remote_target = target;
        self.refresh_remote_label();
    }

    /// 设标签上是否显示主机。
    pub(crate) fn set_host_shown(&mut self, shown: bool) {
        self.host_shown = shown;
        self.refresh_remote_label();
    }

    /// 按标题和主机重新生成 [`TermTab::label`] 用的远端标签。本机的前台进程总是 `ssh`，不当作
    /// 名字，标题里已有主机名时不再重复。界面语言变化时也要重新生成。
    pub(crate) fn refresh_remote_label(&mut self) {
        self.remote_label = match &self.remote_target {
            Some(target) if self.host_shown => {
                let name = match self.title.is_empty() {
                    true => winc_i18n::t!("terminal-tab-default-name"),
                    false => &self.title,
                };
                match name.contains(&*target.host()) {
                    true => name.to_owned(),
                    false => winc_i18n::t!(
                        "terminal-tab-remote",
                        name = name,
                        host = target.display_name()
                    ),
                }
            }
            _ => String::new(),
        };
    }

    /// 网格上显示几行。
    pub fn grid_rows(&self) -> usize {
        if self.shown == 0 {
            self.rows.len()
        } else {
            self.shown
        }
    }

    /// 更新网格尺寸。向上翻阅时保留当前首行，跟随输出时按新的可用行数从末尾排列。
    pub fn set_view_size(&mut self, rows: usize, slack: f32) {
        let anchor = (self.grid_rows() != rows && (self.scroll > 0 || self.scroll_frac > 0.0))
            .then(|| self.view_top());
        self.shown = rows;
        self.slack = slack;
        if let Some(top) = anchor {
            self.scroll = self.max_scroll().saturating_sub(top as usize);
            self.clamp_scroll();
        }
    }

    /// 网格第一行的行号（折起的一段取它的第一行）。
    pub fn top(&self) -> u64 {
        self.row_at(self.view_top())
            .map_or(self.history.1, |row| row.line(self))
    }

    /// 绝对行号指的那一行：屏幕上的，或者缓存了的历史行；没缓存时 `None`。
    pub fn line(&self, line: u64) -> Option<&Line> {
        if line >= self.history.1 {
            self.rows.get((line - self.history.1) as usize)
        } else {
            self.cache.get(&line)
        }
    }

    /// 最大能往上翻几个显示行。
    ///
    /// 备用屏上不能翻：辅助进程报的回滚缓冲是主屏的，翻上去会把之前
    /// 的 shell 输出接在全屏程序的画面上面。
    pub fn max_scroll(&self) -> usize {
        if self.modes.has(Modes::ALT_SCREEN) {
            return 0;
        }
        self.layout().end.saturating_sub(self.grid_rows() as u64) as usize
    }

    /// 把往上翻的显示行数限制在有效范围内。
    pub fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        self.scroll = self.scroll.min(max);
        if self.scroll == max {
            self.scroll_frac = 0.0;
        }
    }

    /// 连续的滚动位置：（距最新输出的行数，最大值）。
    ///
    /// 最大值扣除零头：第 0 个显示行上沿到达标签栏下沿时不能再往上翻，此时与贴着标签栏排列的位置
    /// 重合，翻到顶和离开顶部时内容不跳。
    pub fn scroll_position(&self) -> (f64, f64) {
        let max = self.max_scroll();
        let limit = (max as f64 - f64::from(self.slack)).max(0.0);
        let position = if self.scroll >= max {
            limit
        } else {
            self.scroll as f64 + f64::from(self.scroll_frac)
        };
        (position, limit)
    }

    /// 翻到距最新输出 `position` 行的位置（超出范围时夹到两端）。
    pub fn set_scroll_position(&mut self, position: f64) {
        let max = self.max_scroll();
        let (_, limit) = self.scroll_position();
        let position = position.clamp(0.0, limit);
        if position >= limit {
            self.scroll = max;
            self.scroll_frac = 0.0;
        } else {
            self.scroll = position.floor() as usize;
            self.scroll_frac = (position - position.floor()) as f32;
        }
    }

    /// 视口最上面露出的显示行和它被裁掉的比例（行，`0.0..1.0`）。
    ///
    /// 网格上面还有内容时，零头和 `scroll_frac` 都使内容相对标签栏下沿往下移动；所有绘制和命中都
    /// 由此换算，滚动和拖动分隔条时每一行的位置都连续。第 0 个显示行在最上面时贴着标签栏；备用屏
    /// 同样贴着标签栏，零头留在下面。
    pub fn viewport(&self) -> (u64, f32) {
        let top = self.view_top();
        if top == 0 || self.modes.has(Modes::ALT_SCREEN) {
            return (top, 0.0);
        }
        let shift = self.scroll_frac + self.slack;
        if shift <= 0.0 {
            return (top, 0.0);
        }
        let above = shift.ceil();
        match top.checked_sub(above as u64) {
            Some(first) => (first, above - shift),
            None => (0, 0.0),
        }
    }

    /// 存下辅助进程送来的历史行。
    pub fn store_history(&mut self, start: u64, lines: Vec<Line>) {
        for (i, line) in lines.into_iter().enumerate() {
            self.cache.insert(start + i as u64, line);
        }
        self.requested = None;
        self.prune();
        self.keep_sticky(true);
    }

    /// 要用到的历史行（只算回滚缓冲里的，屏幕上的原本就有）：网格上的，上下再各加 `screens`
    /// 屏；吸顶的命令行。
    ///
    /// 按行号排好的几段（起，止）。
    fn wanted(&self, screens: u64) -> Vec<(u64, u64)> {
        let rows = self.grid_rows() as u64;
        let layout = self.layout();
        let top = layout.top(self);
        let margin = rows * screens;
        // 按像素滚动时网格上面最多露出两行（零头和不足一行的滚动量），下面多露出一行。
        let from = top.saturating_sub(margin.max(2));
        let to = (top + rows + margin.max(1)).min(layout.len);
        let mut ranges: Vec<(u64, u64)> = Vec::new();
        let mut add = |line: u64| {
            if line < self.history.0 || line >= self.history.1 {
                return;
            }
            match ranges.last_mut() {
                Some(last) if last.1 == line => last.1 += 1,
                _ => ranges.push((line, line + 1)),
            }
        };
        for d in from..to {
            if let Some(ViewRow::Line(line)) = layout.row_at(d) {
                add(line);
            }
        }
        // 吸顶的命令行在网格上面：按位置插进去（各段是按行号排好的）。
        if let Some(block) = self.sticky() {
            let line = self.blocks[block].command;
            if (self.history.0..self.history.1).contains(&line)
                && !ranges.iter().any(|r| (r.0..r.1).contains(&line))
            {
                let at = ranges.partition_point(|r| r.0 < line);
                ranges.insert(at, (line, line + 1));
            }
        }
        ranges
    }

    /// 要用的历史行里还缺的第一段：（起，止），没缺时 `None`。
    pub fn missing(&self) -> Option<(u64, u64)> {
        // 看着最新的输出时只要网格上的（折起了一段时网格上会有回滚缓冲里的行），不先往上取；
        // 拖着分隔条时先取一屏。
        let screens = if self.scroll > 0 || self.scroll_frac > 0.0 {
            CACHE_SCREENS as u64
        } else {
            u64::from(self.ahead)
        };
        self.wanted(screens).into_iter().find_map(|(start, end)| {
            let first = (start..end).find(|l| !self.cache.contains_key(l))?;
            let last = (first..end)
                .take_while(|l| !self.cache.contains_key(l))
                .last()?;
            Some((first, last + 1))
        })
    }

    /// 移除离可见范围太远的缓存，只留可见范围上下各几屏；选区用到的行不移除（复制要用）。
    fn prune(&mut self) {
        if self.cache.is_empty() {
            return;
        }
        let mut keep = self.wanted(CACHE_SCREENS as u64 + 1);
        if let Some(s) = self.selection {
            let (from, to) = (
                s.anchor.line.min(s.head.line),
                s.anchor.line.max(s.head.line),
            );
            keep.push((from, to.saturating_add(1)));
        }
        keep.sort_unstable();
        // 只查看保留范围之间的空隙：每一帧都会运行到这里，选区很大时不逐行检查保留下来的行。
        let mut stale = Vec::new();
        let mut from = 0;
        for (start, end) in keep {
            if start > from {
                stale.extend(self.cache.range(from..start).map(|(&line, _)| line));
            }
            from = from.max(end);
        }
        stale.extend(self.cache.range(from..).map(|(&line, _)| line));
        for line in stale {
            self.cache.remove(&line);
        }
    }

    /// 当前折起来的各段，按位置排好。
    fn folds(&self) -> Vec<Fold> {
        if self.folded.is_empty() || self.modes.has(Modes::ALT_SCREEN) {
            return Vec::new();
        }
        let last = self.history.1 + self.rows.len() as u64;
        self.blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| self.folded.contains(&b.id))
            .filter_map(|(i, b)| {
                let start = b.output?.max(self.history.0);
                let end = b.end?.min(last);
                (end > start).then_some(Fold {
                    start,
                    end,
                    block: i,
                })
            })
            .collect()
    }

    /// 显示行的排法（折起的各段和总行数），一次算好，逐行查时不必每行重算。
    fn layout(&self) -> Layout {
        let folds = self.folds();
        let lines = self.history.1 + self.rows.len() as u64 - self.history.0;
        let hidden: u64 = folds.iter().map(|f| f.end - f.start - 1).sum();
        let mut layout = Layout {
            folds,
            first: self.history.0,
            len: lines - hidden,
            end: 0,
        };
        layout.end = self.preview_end(&layout);
        layout
    }

    /// 面板行数和屏幕不同时，按辅助进程重排的规则预排。主屏从最后一行内容向上排列，保留可见光标
    /// 和内容中的光标所在行，清屏前的行不拉回。备用屏从上沿排列。
    ///
    /// 重排好的屏幕回来时每一行都在原来的地方。
    fn preview_end(&self, layout: &Layout) -> u64 {
        let grid = self.grid_rows() as u64;
        if grid == self.rows.len() as u64 || self.rows.is_empty() {
            return layout.len;
        }
        let screen = layout.display_of(self.history.1);
        if self.modes.has(Modes::ALT_SCREEN) {
            return screen + grid;
        }
        let last_content = self
            .rows
            .iter()
            .rposition(|line| !line.text.is_empty() || line.wrapped);
        let cursor = usize::from(self.cursor.row);
        // 隐藏的光标停在内容下方时，按最后一行内容定位视口。
        let cursor = last_content
            .filter(|_| !self.cursor.visible)
            .map_or(cursor, |last| cursor.min(last));
        let used = last_content
            .map_or(0, |i| i + 1)
            .max(cursor + 1)
            .min(self.rows.len());
        let last = layout.display_of(self.history.1 + used as u64 - 1) + 1;
        let cursor = layout.display_of(self.history.1 + cursor as u64);
        // 清屏前的行不拉回屏幕：网格第一行不早于清屏的分界，变高的部分在下方留空。
        let floor = self.cleared.clamp(self.history.0, self.history.1);
        last.max(layout.display_of(floor) + grid).min(cursor + grid)
    }

    /// 一共有几个显示行。
    pub fn display_len(&self) -> u64 {
        self.layout().len
    }

    /// 第 `line` 行是第几个显示行（在折起的一段里时是那一段的那一行）。
    pub fn display_of(&self, line: u64) -> u64 {
        self.layout().display_of(line)
    }

    /// 第 `d` 个显示行显示什么；超出时 `None`。
    pub fn row_at(&self, d: u64) -> Option<ViewRow> {
        self.layout().row_at(d)
    }

    /// 网格第一行是第几个显示行。
    ///
    /// 显示行比网格还少时（刚开的终端折了一段）从第一行画起。
    pub fn view_top(&self) -> u64 {
        self.layout().top(self)
    }

    /// 从第 `first` 个显示行起的 `count` 行；下面没有内容的行不在里面。
    pub fn rows_from(&self, first: u64, count: u64) -> Vec<ViewRow> {
        let layout = self.layout();
        (first..first + count)
            .map_while(|d| layout.row_at(d))
            .collect()
    }

    /// 翻到让第 `line` 行出现在网格的第 `at` 行（`at` 超出网格时夹到最后一行）。
    pub fn scroll_to(&mut self, line: u64, at: u64) {
        self.scroll_frac = 0.0;
        let rows = self.grid_rows() as u64;
        let target = self
            .display_of(line)
            .saturating_sub(at.min(rows.saturating_sub(1)));
        let bottom = self.layout().end.saturating_sub(rows);
        self.scroll = bottom.saturating_sub(target) as usize;
        self.clamp_scroll();
    }

    /// 第 `line` 行看不见时翻过去：在折起的输出里时先展开，放在网格靠上三分之一的地方。
    pub fn reveal(&mut self, line: u64) {
        let hidden: Vec<u32> = self
            .folds()
            .iter()
            .filter(|f| (f.start..f.end).contains(&line))
            .map(|f| self.blocks[f.block].id)
            .collect();
        for id in hidden {
            self.set_folded(id, false);
        }
        let rows = self.grid_rows() as u64;
        let top = self.view_top();
        // 吸顶的命令行盖着网格第一行，那一行看不见。
        let first = top + u64::from(self.sticky().is_some());
        let d = self.display_of(line);
        if d < first || d >= top + rows {
            self.scroll_to(line, rows / 3);
        }
    }

    /// 折起或展开一个块的输出。
    ///
    /// 看最新输出时还看着最新的；翻上去时网格第一行不动。网格第一行在
    /// 要折起的输出里时改为从这个块的第一行排：折起的那一行落在第一行会被吸顶的命令行遮住。
    pub fn set_folded(&mut self, id: u32, folded: bool) {
        let anchor = (self.scroll > 0).then(|| {
            let top = self.top();
            match self.blocks.iter().find(|b| b.id == id) {
                Some(b) if folded && top > b.prompt && top < self.block_end(b) => b.prompt,
                _ => top,
            }
        });
        let at = self.folded.iter().position(|&f| f == id);
        let changed = match (folded, at) {
            (true, None) => {
                self.folded.push(id);
                true
            }
            (false, Some(at)) => {
                self.folded.swap_remove(at);
                true
            }
            _ => false,
        };
        if !changed {
            return;
        }
        if let Some(anchor) = anchor {
            self.scroll_to(anchor, 0);
        }
        self.clamp_scroll();
    }

    /// 第 `line` 行在哪个块里。
    ///
    /// 备用屏（全屏程序的屏幕）上一律不在：块的行号是主屏的，备用屏
    /// 的行占着同样的行号，否则旁边会画出之前那些命令的色带和结果。
    pub fn block_at(&self, line: u64) -> Option<usize> {
        if self.modes.has(Modes::ALT_SCREEN) {
            return None;
        }
        let i = self
            .blocks
            .partition_point(|b| b.prompt <= line)
            .checked_sub(1)?;
        (line < self.block_end(&self.blocks[i])).then_some(i)
    }

    /// 块在网格上到哪一行为止（不含）：结束了的到它的结束行，还在运行的到屏幕上有内容的地方
    /// （[`TermTab::content_end`]），色带不顺着下面的空行一直画到面板底。
    ///
    /// 块的消息比屏幕先到时
    /// 也不画到还没显示出来的行上。
    pub fn block_end(&self, block: &Block) -> u64 {
        let content = self.content_end();
        block.end.map_or(content, |end| end.min(content))
    }

    /// 屏幕上有内容的地方到哪一行为止（不含）：最后一行有字的，以及光标不在行首时光标所在的行。
    pub fn content_end(&self) -> u64 {
        let text = (self.rows.iter())
            .rposition(|r| !r.trimmed().is_empty())
            .map_or(0, |r| r + 1);
        let cursor = match self.cursor.col {
            0 => 0,
            _ => usize::from(self.cursor.row) + 1,
        };
        self.history.1 + text.max(cursor) as u64
    }

    /// 要吸顶的块：上沿已经越过视口上沿的最后一条运行过的命令。
    ///
    /// 下一条命令的提示符到达视口上沿后不再吸顶，此时提示符和命令行仍然可见；命令行越过上沿后
    /// 吸顶换成它，位置连续。空回车不算下一条命令。
    pub fn sticky(&self) -> Option<usize> {
        self.sticky_at().map(|(block, _)| block)
    }

    /// 吸顶行被下一条命令的提示符顶上去的比例（行，`0.0..1.0`）。
    pub fn sticky_push(&self) -> f32 {
        self.sticky_at().map_or(0.0, |(_, push)| push)
    }

    fn sticky_at(&self) -> Option<(usize, f32)> {
        if self.modes.has(Modes::ALT_SCREEN) {
            return None;
        }
        let (first, cut) = self.viewport();
        let layout = self.layout();
        let limit = first + u64::from(cut > 0.0);
        let count = self
            .blocks
            .partition_point(|b| layout.display_of(b.command) < limit);
        let i = self.blocks[..count]
            .iter()
            .rposition(|b| b.output.is_some())?;
        let next = self.blocks[i + 1..]
            .iter()
            .find(|b| b.output.is_some() || b.end.is_none())
            .map(|b| layout.display_of(b.prompt));
        match next {
            Some(prompt) if prompt <= first => None,
            Some(prompt) if prompt == first + 1 => Some((i, cut)),
            _ => Some((i, 0.0)),
        }
    }

    /// 新的命令块。
    ///
    /// 辅助进程重排、清回滚以后块的行号会变，折叠按编号记，不受影响；没了的块不再
    /// 记着折叠。
    pub fn set_blocks(&mut self, blocks: Vec<Block>) {
        let anchor = (self.scroll > 0).then(|| self.top());
        let frac = self.scroll_frac;
        self.folded.retain(|id| blocks.iter().any(|b| b.id == *id));
        self.blocks = blocks;
        if let Some(anchor) = anchor {
            self.scroll_to(anchor, 0);
            self.scroll_frac = frac;
        }
        self.clamp_scroll();
    }

    /// 选区按单位扩好的（起点，终点），终点那一格不含；空选区返回 `None`。
    pub fn selection_range(&self) -> Option<(Point, Point)> {
        let s = self.selection?;
        let (from, to) = if s.anchor <= s.head {
            (s.anchor, s.head)
        } else {
            (s.head, s.anchor)
        };
        let range = match s.unit {
            Unit::Char => (from, to),
            Unit::Word => {
                let start = self.word_at(from).map_or_else(
                    || Point {
                        col: self
                            .char_span(from.line, from.col)
                            .map_or(from.col, |(s, _)| s),
                        ..from
                    },
                    |(start, _)| start,
                );
                let end = self.word_at(to).map_or_else(
                    || Point {
                        col: self
                            .char_span(to.line, to.col)
                            .map_or_else(|| to.col.saturating_add(1), |(_, e)| e),
                        ..to
                    },
                    |(_, end)| end,
                );
                (start, end)
            }
            // 按逻辑行选：折成几个显示行的一条命令整条选中。
            Unit::Line => (
                Point {
                    line: self.logical_rows(from.line).0,
                    col: 0,
                },
                Point {
                    line: self.logical_rows(to.line).1,
                    col: usize::MAX,
                },
            ),
        };
        (range.0 < range.1).then_some(range)
    }

    /// 第 `line` 行上选中的格子范围（画选区用）。
    pub fn selected_cols(&self, line: u64) -> Option<(usize, usize)> {
        let (from, to) = self.selection_range()?;
        if line < from.line || line > to.line {
            return None;
        }
        let start = if line == from.line { from.col } else { 0 };
        let end = if line == to.line { to.col } else { usize::MAX };
        (start < end).then_some((start, end))
    }

    /// 鼠标所在位置 `at`（以格为单位，带小数）对应的整字边界。
    ///
    /// 落在字符的左半边取起点、右半边取终点：窄字符在半格处切换，宽字符在两格
    /// 之间切换，不会停在宽字符中间；行还没取回来或超出内容末尾时按单格四舍五入。
    pub(super) fn char_boundary(&self, line: u64, at: f32) -> usize {
        if at <= 0.0 {
            return 0;
        }
        match self.char_span(line, at.floor() as usize) {
            Some((start, end)) if at < (start + end) as f32 * 0.5 => start,
            Some((_, end)) => end,
            None => at.round() as usize,
        }
    }

    /// 第 `line` 行第 `col` 格所在字符的格范围（起点，终点），终点不含。
    ///
    /// 行还没取回来或 `col` 超出内容末尾时返回 `None`。
    fn char_span(&self, line: u64, col: usize) -> Option<(usize, usize)> {
        let row = self.line(line)?;
        let cells = cell_chars(&row.text);
        let &(start, width, _) = cells.iter().find(|&&(start, w, _)| col < start + w)?;
        Some((start, start + width))
    }

    /// 选中的文字：软换行的行接起来不加换行，其余行去掉行尾空格、用换行分开。
    ///
    /// 没有选区时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// 选区里有还没缓存的历史行时返回 `Err`，带上要先取回的范围；已经滚出回滚缓冲的行不算缺
    /// （取不回来了）。
    pub fn selected_text(&self) -> Result<Option<String>, (u64, u64)> {
        self.text_of_selection(false)
    }

    /// 同 [`TermTab::selected_text`]，但缺的行直接跳过：取过一次还缺（辅助进程那边已经不再保留）
    /// 时用，不会一直要下去。
    pub fn selected_text_lossy(&self) -> Option<String> {
        self.text_of_selection(true).ok().flatten()
    }

    fn text_of_selection(&self, lossy: bool) -> Result<Option<String>, (u64, u64)> {
        let Some((mut from, to)) = self.selection_range() else {
            return Ok(None);
        };
        if to.line < self.history.0 {
            return Ok(None);
        }
        if from.line < self.history.0 {
            from = Point {
                line: self.history.0,
                col: 0,
            };
        }
        if !lossy {
            let mut missing = (from.line..=to.line).filter(|&l| self.line(l).is_none());
            if let Some(first) = missing.next() {
                let last = missing.next_back().unwrap_or(first);
                return Err((first, last + 1));
            }
        }
        let mut text = String::new();
        for l in from.line..=to.line {
            let Some(line) = self.line(l) else { continue };
            let start = if l == from.line { from.col } else { 0 };
            let end = if l == to.line { to.col } else { usize::MAX };
            let part = cells_text(line, start, end);
            if line.wrapped && l != to.line {
                // 宽字符放不下最后一格而折到下一行时，行末留下的占位空格不属于文字。
                let filler = line
                    .runs
                    .last()
                    .is_some_and(|r| r.style.attrs.has(Attrs::FILLER));
                let part = match filler {
                    true => part.strip_suffix(' ').unwrap_or(&part),
                    false => &part,
                };
                text.push_str(part);
            } else {
                text.push_str(part.trim_end_matches(' '));
                if l != to.line {
                    text.push('\n');
                }
            }
        }
        Ok(Some(text))
    }

    /// 选中全部：回滚缓冲加屏幕上有字的部分。
    pub fn select_all(&mut self) {
        let last = (0..self.rows.len())
            .rev()
            .find(|&r| !self.rows[r].trimmed().is_empty())
            .unwrap_or(0);
        self.selection = Some(Selection {
            anchor: Point {
                line: self.history.0,
                col: 0,
            },
            head: Point {
                line: self.history.1 + last as u64,
                col: usize::MAX,
            },
            unit: Unit::Char,
        });
    }

    /// 选中第 `index` 个块的整段输出，折起的先展开。
    ///
    /// 还没运行、没有输出时返回假。
    pub fn select_output(&mut self, index: usize) -> bool {
        let Some(b) = self.blocks.get(index) else {
            return false;
        };
        let (Some(output), id) = (b.output, b.id) else {
            return false;
        };
        // 还在运行的到屏幕上有内容的地方，不连着下面的空行一起选。
        let end = self.block_end(b);
        if end <= output {
            return false;
        }
        self.set_folded(id, false);
        self.selection = Some(Selection {
            anchor: Point {
                line: output,
                col: 0,
            },
            head: Point {
                line: end - 1,
                col: usize::MAX,
            },
            unit: Unit::Char,
        });
        true
    }

    /// 双击选词：`point` 所在的那个「词」的范围。
    ///
    /// 路径、`文件:行` 里的 `/ . - _ ~ :` 也算词的
    /// 一部分，一次就能选中整条路径。点在空白上时返回 `None`。
    pub fn word_at(&self, point: Point) -> Option<(Point, Point)> {
        let line = self.line(point.line)?;
        let cells = cell_chars(&line.text);
        let at = cells.iter().position(|&(col, w, _)| point.col < col + w)?;
        if !is_word(cells[at].2) {
            return None;
        }
        let mut start = at;
        while start > 0 && is_word(cells[start - 1].2) {
            start -= 1;
        }
        let mut end = at;
        while end + 1 < cells.len() && is_word(cells[end + 1].2) {
            end += 1;
        }
        let mut from = Point {
            line: point.line,
            col: cells[start].0,
        };
        let (col, w, _) = cells[end];
        let mut to = Point {
            line: point.line,
            col: col + w,
        };
        // 词折到了相邻的行：沿软换行向上、向下延伸，折行的路径和长参数一次选中。
        let mut reached = start == 0;
        while reached && from.line > self.history.0 && point.line - from.line < WRAP_ROWS {
            let Some(above) = self.line(from.line - 1).filter(|line| line.wrapped) else {
                break;
            };
            let cells = cell_chars(&above.text);
            let word = cells
                .iter()
                .rev()
                .take_while(|cell| is_word(cell.2))
                .count();
            if word == 0 {
                break;
            }
            from = Point {
                line: from.line - 1,
                col: cells[cells.len() - word].0,
            };
            reached = word == cells.len();
        }
        let mut row = line;
        let mut reached = end + 1 == cells.len();
        while reached && row.wrapped && to.line - point.line < WRAP_ROWS {
            let Some(below) = self.line(to.line + 1) else {
                break;
            };
            let cells = cell_chars(&below.text);
            let word = cells.iter().take_while(|cell| is_word(cell.2)).count();
            if word == 0 {
                break;
            }
            let (col, w, _) = cells[word - 1];
            to = Point {
                line: to.line + 1,
                col: col + w,
            };
            reached = word == cells.len();
            row = below;
        }
        Some((from, to))
    }

    /// 第 `line` 行所在逻辑行的首行和末行：软换行连在一起的各显示行。
    ///
    /// 尚未取回的历史行截断逻辑行。
    pub fn logical_rows(&self, line: u64) -> (u64, u64) {
        let wraps = |l: u64| self.line(l).is_some_and(|row| row.wrapped);
        let mut first = line;
        while first > self.history.0 && line - first < WRAP_ROWS && wraps(first - 1) {
            first -= 1;
        }
        let mut last = line;
        while last - line < WRAP_ROWS && wraps(last) && self.line(last + 1).is_some() {
            last += 1;
        }
        (first, last)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            c,
            '/' | '.' | '-' | '_' | '~' | ':' | '@' | '%' | '+' | '=' | '#'
        )
}

/// 一行里每个字：（起始格，占几格，字）。
///
/// 组合字符并到前一个字里不单列。
pub(super) fn cell_chars(text: &str) -> Vec<(usize, usize, char)> {
    let mut out = Vec::with_capacity(text.len());
    let mut col = 0;
    for (c, w) in cells(text) {
        if w == 0 {
            continue;
        }
        out.push((col, w, c));
        col += w;
    }
    out
}

/// 一行里从第 `start` 格到第 `end` 格（不含）的文字，组合字符跟着它的字。
pub(crate) fn cells_text(line: &Line, start: usize, end: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    let mut inside = false;
    for (c, w) in cells(&line.text) {
        if w == 0 {
            if inside {
                out.push(c);
            }
            continue;
        }
        // 宽字符占两格：选区盖到其中一格就算选上（从它的后半格开始选时也要复制它）。
        inside = col + w > start && col < end;
        if inside {
            out.push(c);
        }
        col += w;
    }
    out
}

/// 返回一行参与查找的文字：软换行时去掉行末的占位空格（宽字符无法放入最后一格时产生）。
pub(crate) fn logical_text(line: &Line) -> &str {
    let filler =
        line.wrapped && (line.runs.last()).is_some_and(|run| run.style.attrs.has(Attrs::FILLER));
    if filler {
        line.text.strip_suffix(' ').unwrap_or(&line.text)
    } else {
        &line.text
    }
}

/// 返回字节偏移 `byte` 在文字 `text` 中对应的格。
pub(crate) fn col_at(text: &str, byte: usize) -> usize {
    let mut seen = 0;
    let mut col = 0;
    for (c, width) in cells(text) {
        if seen >= byte {
            break;
        }
        seen += c.len_utf8();
        col += width;
    }
    col
}

#[cfg(test)]
mod tests;
