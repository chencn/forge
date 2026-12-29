//! 文件内查找与替换：纯文本或正则，可选区分大小写、全字匹配。
//!
//! 单行与跨行搜索均按时间片推进。保存按位置排序的匹配窗口，同时累计总数并记录检查点，供跳转时
//! 按时间片重新填充窗口。

use winc_search::Replacement;
pub(crate) use winc_search::{Matcher, Options, Pattern, count_chars, joined};

use std::cell::Cell;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winc_core::{Change, EditKind, Lines, Selection, Transaction};
use winc_i18n::t;
use winc_search::{JoinedCursor, MatchCursor};

use crate::document::{Document, DocumentId};
use crate::editing::command::normalize_newlines;

/// 匹配窗口最多保存的范围数（处），也用于限制多选。
pub const MAX_MATCHES: usize = 10_000;
/// 全部替换最多替换的处数（处）。
///
/// 取自调参：在 Apple 芯片的 release 构建上，替换 100 万处在界面线程上约 0.7 秒，撤销约
/// 0.2 秒，进程内存峰值约 180 MB；停顿和内存随处数成比例增长。
const MAX_REPLACE_ALL: usize = 1_000_000;
/// 相邻检查点之间的匹配数，使窗口能覆盖两个检查点之间的匹配。
const CHECKPOINT_INTERVAL: usize = MAX_MATCHES / 2;
/// 续查时单次查找的时间上限（毫秒）。
///
/// 取自调参：限制一次调用阻塞界面的时间。
pub const SLICE: Duration = Duration::from_millis(8);
/// 查询、选项或内容变化后第一次查找的时间上限（毫秒）。
///
/// 这一次夹在按键与出帧之间：加上绘制不超过 120 Hz 下半个刷新间隔（约 4 ms），没查完的部分
/// 在之后的帧里按 [`SLICE`] 继续。
pub const FIRST_SLICE: Duration = Duration::from_millis(3);
/// 检查一次时钟之间处理的行数（行）。
///
/// 避免每行都读取时钟。
const CLOCK_INTERVAL: usize = 256;
/// 检查一次时钟之间处理的字节数（字节，256 KiB），与 `CLOCK_INTERVAL` 先到者为准。
///
/// 只按行数计时，大文件中每行几 MB 时 256 行就是数百 MB，一次调用会阻塞界面数秒。取自调参。
const CLOCK_BYTES: usize = 256 << 10;

/// 不依赖文档的查找：使用与 [`Search`] 相同的查找条件，忽略空匹配。
#[derive(Debug)]
pub struct TextSearch(Matcher);

impl TextSearch {
    /// 编译查询，各条件含义同 [`Search`] 的同名字段。
    ///
    /// # Errors
    ///
    /// 正则表达式有误时返回错误说明。
    pub fn new(
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        regex: bool,
    ) -> Result<Self, String> {
        let options = Options {
            case_sensitive,
            whole_word,
            regex,
        };
        Matcher::new(query, options).map(TextSearch)
    }

    /// `text` 里是否有匹配；空匹配同样不计。
    pub fn is_match(&self, text: &str) -> bool {
        self.0
            .find_all(text, |_, _| ControlFlow::Break(()))
            .is_break()
    }

    /// 依次访问匹配的字节范围，达到调用方的上限时停止。
    pub fn visit(&self, text: &str, visitor: impl FnMut(usize, usize) -> ControlFlow<()>) {
        let _ = self.0.find_all(text, visitor);
    }

    /// 返回 `text` 里所有不重叠匹配的字节范围，从前到后。
    pub fn find_all(&self, text: &str) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let _ = self.0.find_all(text, |start, end| {
            found.push((start, end));
            std::ops::ControlFlow::Continue(())
        });
        found
    }
}

/// 一个文档上的查找状态，包括条件、匹配结果和替换串。
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// 查找的内容；为空时没有匹配。
    pub query: String,
    /// 替换成的文字。
    ///
    /// 正则模式下，`$1`、`${name}` 和 `\1` 至 `\9` 引用分组，`\0` 引用整个匹配。
    /// 反斜杠引用只读取一位数字，分组不存在时保留原文。`\\` 表示单个反斜杠。
    /// `\n` 换成文档的换行符，`\t` 换成制表符。纯文本模式按字面替换。两种模式下文字中的换行符
    /// 都按文档的换行符写入。
    pub replacement: String,
    /// 是否区分大小写。
    pub case_sensitive: bool,
    /// 是否要求全字匹配：匹配的两端不能紧挨着字母、数字或下划线。
    pub whole_word: bool,
    /// 是否按正则匹配。
    pub regex: bool,
    /// 当前匹配在全部匹配中的下标（从 0 起）。
    pub current: Option<usize>,
    /// 当前选中的范围，移动窗口后仍可从该范围继续导航。
    current_range: (usize, usize),
    /// 窗口第一处匹配在全部匹配中的下标（从 0 起）。
    base: usize,
    /// 匹配的位置范围（`char` 偏移，左闭右开），按位置排序、互不重叠。
    matches: Vec<(usize, usize)>,
    /// 清空或截短匹配窗口时递增，区分长度相同的不同结果。
    window_revision: u64,
    /// 上次取出之后经 [`Self::matches_in`] 查询过的位置范围的并集，即绘制过的范围。
    queried: Cell<Option<(usize, usize)>>,
    /// 已找到的匹配总数。
    total: usize,
    /// 正向回绕等待窗口起点时，用第一处匹配完成原请求。
    wrap_forward: Option<usize>,
    /// 前 `MAX_MATCHES` 处匹配所在的行号，升序且不重复。
    lines: Vec<usize>,
    /// 结果所属的文档及其版本；与本次相同时不重新搜索。
    key: Option<Key>,
    /// 编译 `matcher` 时的查询和选项；与当前条件相同时不必重新编译。
    compiled: Option<(String, Options)>,
    /// 按 `compiled` 的条件编译好的匹配器。
    ///
    /// 查询为空或无法编译时为 `None`。
    matcher: Option<Matcher>,
    /// 与查找条共用状态的 Vim 高亮忽略空匹配。
    skip_empty_matches: bool,
    /// 查询无法编译或不被支持时的错误说明。
    error: Option<String>,
    /// 搜索未完成时的断点，下次 `update` 从这里继续；已完成时为 `None`。
    resume: Option<Resume>,
    /// 含换行符的纯文本查询暂停时尚未比较完的候选。
    candidates: Vec<pieces::Candidate>,
    /// 查询、选项或内容变化后还没有查过，下一次只用 [`FIRST_SLICE`]。
    fresh: bool,
    /// 上一帧之后已经查过一次。
    scanned: bool,
    /// 本帧只处理变化，不续查（见 [`Self::begin_frame`]）。
    holding: bool,
    /// 断点用于重新填充窗口，此时不修改总数和匹配行。
    refilling: bool,
    /// 每隔 `CHECKPOINT_INTERVAL` 处匹配的断点，下标由间距确定。
    checkpoints: Vec<Checkpoint>,
    /// 跨行搜索超过窗口上限时保留的连接文本：重新填充窗口时从检查点继续，不再重新连接。
    joined_text: Option<Arc<JoinedText>>,
    /// 跨行填充窗口时的字符偏移换算断点。
    joined_cursor: JoinedCursor,
    /// 已搜索的行里，最早一处因正则回溯过多而放弃查找的行号；没有时为 `None`。
    gave_up: Option<usize>,
}

/// 搜索结果所属的文档、版本，以及差异快照的一侧与该侧文字的版本。
///
/// 查询和选项另记在 `Search::compiled` 中，比较时不必复制查询。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    doc: DocumentId,
    revision: u64,
    /// 在差异标签的哪一侧快照中搜索（`LEFT` 或 `RIGHT`）及该侧文字的版本，搜索文档自身的文本时
    /// 为 `None`。差异的右侧随工作区文件改变，标签的版本却不变，因此另记该侧的版本。
    snapshot: Option<(usize, u64)>,
}

/// 搜索断点：从第 `line` 行的 `byte` 处继续查找。
#[derive(Debug, Clone, Copy, Default)]
struct Resume {
    /// 继续查找的行号（从 0 起）；跨行查找时为 `byte` 所在的行。
    line: usize,
    /// 已搜索范围的下界（字符偏移），与 `byte` 指向同一位置。
    pos: usize,
    /// 行内（跨行查找时为连接文本中）继续查找的匹配器状态。
    cursor: MatchCursor,
    /// `pos` 对应的字节偏移：单行查找时相对行首，跨行查找时相对连接文本的开头。
    byte: usize,
}

/// 可以恢复精确匹配状态的检查点，位于某一处匹配之前。
#[derive(Debug, Clone, Copy)]
struct Checkpoint {
    /// 从该处匹配起重新查找的断点。
    resume: Resume,
    /// 跨行查找时匹配所在行的行首在连接文本中的字节偏移；单行查找时为 0。
    line_byte: usize,
}

/// 跨行查找所用的连接文本（见 [`joined`]）。
#[derive(Debug)]
struct JoinedText {
    /// 各行以 `\n` 连接的整篇文字。
    text: String,
    /// 各行行首在文档中的位置（字符偏移）。
    starts: Vec<usize>,
}

impl Search {
    /// 返回结果所属的文档标识；还没搜过时为 `None`。
    pub fn document(&self) -> Option<DocumentId> {
        self.key.as_ref().map(|k| k.doc)
    }

    /// 返回当前结果所属的差异快照一侧；结果不属于 `doc` 的当前版本，或不是快照的结果时
    /// 返回 `None`。
    pub fn snapshot_side(&self, doc: &Document) -> Option<usize> {
        let key = self
            .key
            .filter(|k| k.doc == doc.id && k.revision == doc.revision)?;
        key.snapshot.map(|(side, _)| side)
    }

    /// 返回已保存的匹配范围（`char` 偏移），按起点排序、互不重叠。
    pub fn matches(&self) -> &[(usize, usize)] {
        &self.matches
    }

    /// 返回匹配窗口的版本和长度，追加结果只改变长度，切换当前匹配不改变两者。
    pub fn matches_revision(&self) -> (u64, usize) {
        (self.window_revision, self.matches.len())
    }

    /// 准备多选所需的首个窗口，返回当前是否已经可以读取其范围。
    pub fn prepare_first_window(&mut self) -> bool {
        if self.refilling && self.base == 0 {
            return false;
        }
        if self.base != 0 {
            self.refill(0);
            return false;
        }
        self.is_counted() || self.matches.len() == MAX_MATCHES
    }

    /// 返回有匹配的行号（从 0 起），升序且不重复。
    pub fn lines(&self) -> &[usize] {
        &self.lines
    }

    /// 返回与位置范围 `from` 到 `to`（字符偏移，左闭右开）有交集的匹配。
    ///
    /// 位于范围两端的空匹配也计入。
    pub fn matches_in(&self, from: usize, to: usize) -> &[(usize, usize)] {
        let queried = self.queried.get();
        self.queried.set(Some(
            queried.map_or((from, to), |(a, b)| (a.min(from), b.max(to))),
        ));
        let start = self
            .matches
            .partition_point(|&(begin, end)| end < from || (end == from && begin != end));
        let end = start
            + self.matches[start..]
                .partition_point(|&(begin, end)| begin < to || (begin == to && begin == end));
        &self.matches[start..end]
    }

    /// 返回当前匹配的位置范围；没有当前匹配时返回 `None`。
    pub fn current_match(&self) -> Option<(usize, usize)> {
        self.current.map(|_| self.current_range)
    }

    /// 返回目前找到的匹配总数。
    pub fn total_matches(&self) -> usize {
        self.total
    }

    /// 匹配总数是否超过保存上限。
    pub fn exceeds_match_limit(&self) -> bool {
        self.total > MAX_MATCHES
    }

    /// 是否有行因正则回溯过多而放弃查找，此时结果可能不全：计数是下限，不能全部替换。
    pub fn gave_up(&self) -> bool {
        self.gave_up.is_some()
    }

    /// 是否已完成计数，窗口填充不改变计数状态。
    pub fn is_counted(&self) -> bool {
        self.resume.is_none() || self.refilling
    }

    /// 是否没有待推进的计数或窗口填充。
    pub fn is_complete(&self) -> bool {
        self.resume.is_none()
    }

    /// 返回已搜索范围的行数上界：行号（从 0 起）小于该值的行都已搜索过。
    ///
    /// 前 `MAX_MATCHES` 处匹配已经找到时，以上限处匹配的末行为界。
    /// 否则以搜索断点为界，搜索完成时为 `usize::MAX`。
    pub fn searched_lines(&self) -> usize {
        if self.total >= MAX_MATCHES {
            return self.lines.last().map_or(0, |&line| line + 1);
        }
        self.resume.map_or(usize::MAX, |resume| resume.line)
    }

    /// 是否由 `doc` 的当前内容搜索得到：文档标识与 `revision` 都相同，且不是差异快照的结果。
    ///
    /// 文档内容修改后、下一次 `update` 之前为 `false`。
    pub fn is_for(&self, doc: &Document) -> bool {
        self.key
            .as_ref()
            .is_some_and(|k| k.doc == doc.id && k.revision == doc.revision && k.snapshot.is_none())
    }

    /// 返回查询的错误说明（正则语法错误，或大文件上的跨行查找）；没有错误时返回 `None`。
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn options(&self) -> Options {
        Options {
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
        }
    }

    /// 设置是否保留空匹配。默认保留，供查找条使用。
    pub fn set_include_empty_matches(&mut self, include: bool) {
        if self.skip_empty_matches == include {
            self.skip_empty_matches = !include;
            self.compiled = None;
        }
    }

    /// 查询或选项变化时重新编译匹配器、作废已有结果，下次 [`Self::update`] 从头搜索。
    ///
    /// 条件未变化时直接返回。替换只需要匹配器、不需要搜索结果，因此只调用这一步。
    fn ensure_matcher(&mut self) {
        let options = self.options();
        if self
            .compiled
            .as_ref()
            .is_some_and(|(query, compiled)| *query == self.query && *compiled == options)
        {
            return;
        }

        self.matcher = None;
        self.error = None;
        if !self.query.is_empty() {
            match Matcher::new(&self.query, options) {
                Ok(matcher) if !self.skip_empty_matches => {
                    self.matcher = Some(matcher.with_empty_matches());
                }
                Ok(matcher) => self.matcher = Some(matcher),
                Err(error) => self.error = Some(error),
            }
        }
        self.compiled = Some((self.query.clone(), options));
        self.fresh = true;
        self.restart();
    }

    /// 文档改动后能否保留改动之上的结果：跨行匹配可能从上方伸进改动的行，不能保留。
    fn resume_kept(&self) -> bool {
        self.matcher.as_ref().is_some_and(|m| !m.is_multiline())
    }

    /// 前 `kept` 行没变：保留这些行里的匹配，下次 [`Self::update`] 从第 `kept` 行（或上次尚未
    /// 搜到的更早位置）继续搜索。
    ///
    /// `kept` 为 0 时同 [`Self::restart`]。
    fn restart_from(&mut self, kept: usize, doc: &Document) {
        if self.base != 0 || self.refilling {
            self.restart();
            return;
        }
        let limit = if self.total >= MAX_MATCHES {
            self.lines.last().copied().unwrap_or(0)
        } else {
            self.searched_lines()
        };
        let line = kept.min(limit);
        let text = doc.text();
        if line == 0 || line >= text.line_count() {
            self.restart();
            return;
        }
        let pos = text.line_start(line);
        let matches = self.matches.partition_point(|&(start, _)| start < pos);
        if self.total >= MAX_MATCHES && kept > limit {
            let check = self.checkpoints.partition_point(|c| c.resume.line < kept);
            if let Some(i) = check
                .checked_sub(1)
                .filter(|i| i * CHECKPOINT_INTERVAL >= MAX_MATCHES)
            {
                let resume = self.checkpoints[i].resume;
                self.checkpoints.truncate(i);
                self.total = i * CHECKPOINT_INTERVAL;
                self.gave_up = self.gave_up.filter(|&line| line < resume.line);
                self.current = None;
                self.wrap_forward = None;
                self.resume = Some(resume);
                return;
            }
        }
        self.window_revision = self.window_revision.wrapping_add(1);
        self.matches.truncate(matches);
        let lines = self.lines.partition_point(|&l| l < line);
        self.lines.truncate(lines);
        self.checkpoints
            .truncate(matches.div_ceil(CHECKPOINT_INTERVAL));
        self.gave_up = self.gave_up.filter(|&l| l < line);
        self.current = None;
        self.wrap_forward = None;
        self.total = matches;
        self.resume = Some(Resume {
            line,
            pos,
            ..Resume::default()
        });
    }

    /// 清空结果，下次 [`Self::update`] 从第 0 行开始搜索。
    fn restart(&mut self) {
        self.window_revision = self.window_revision.wrapping_add(1);
        self.matches.clear();
        self.total = 0;
        self.base = 0;
        self.wrap_forward = None;
        self.refilling = false;
        self.checkpoints.clear();
        self.joined_text = None;
        self.joined_cursor = JoinedCursor::default();
        self.lines.clear();
        self.gave_up = None;
        self.current = None;
        self.candidates.clear();
        self.resume = self.matcher.is_some().then(Resume::default);
    }

    /// 开始绘制一帧前的查找，须与 [`Self::end_frame`] 成对调用。
    ///
    /// 上一帧之后已经查过（按键时的查找）时，本帧的 `update` 只处理内容和条件的变化，不续查：
    /// 一次按键到出帧只占一个时间片。
    pub fn begin_frame(&mut self) {
        self.holding = std::mem::take(&mut self.scanned);
    }

    /// 结束绘制一帧前的查找。
    pub fn end_frame(&mut self) {
        self.holding = false;
        self.scanned = false;
    }

    /// 按当前条件更新匹配结果；变化后的第一次最多耗时 [`FIRST_SLICE`]，续查最多 [`SLICE`]。
    ///
    /// 查询或选项变化时从头搜索。文档改动只丢弃改动所在行起的结果，从那一行继续搜索（见
    /// [`Document::unchanged_lines_since`]）。上次未搜完时从断点继续一个时间片。跨行查找（查询
    /// 含换行符，或正则含 `\n` 等）在文档改动后从头搜索。
    pub fn update(&mut self, doc: &Document) {
        // 仅文档内容变化时，已编译的匹配器仍然有效，不必重新编译。
        self.ensure_matcher();
        let key = Key {
            doc: doc.id,
            revision: doc.revision,
            snapshot: None,
        };
        if self.key != Some(key) {
            let kept = match self.key {
                Some(old) if old.doc == doc.id && old.snapshot.is_none() && self.resume_kept() => {
                    doc.unchanged_lines_since(old.revision)
                }
                _ => 0,
            };
            self.key = Some(key);
            self.fresh = true;
            self.restart_from(kept, doc);
        }
        self.scan(doc.text(), !doc.text().is_large());
    }

    /// 在差异标签 `doc` 第 `side` 侧的快照文本 `text` 中推进查找，`version` 是该侧文字的版本，
    /// 耗时上限同 [`Self::update`]。
    ///
    /// 结果按（标签，版本，侧，文字的版本）区分，任一项变化时从头搜索。
    pub fn update_snapshot(
        &mut self,
        doc: &Document,
        side: usize,
        version: u64,
        text: &ropey::Rope,
    ) {
        self.ensure_matcher();
        let key = Key {
            doc: doc.id,
            revision: doc.revision,
            snapshot: Some((side, version)),
        };
        if self.key != Some(key) {
            self.key = Some(key);
            self.fresh = true;
            self.restart();
        }
        self.scan(text, true);
    }

    /// 从上次的断点起继续搜索。含换行符的纯文本查询逐行比较，其余跨行查找需要取得整篇文本。
    fn scan(&mut self, text: &impl Lines, multiline: bool) {
        if self.holding && !self.fresh {
            return;
        }
        let slice = if std::mem::take(&mut self.fresh) {
            FIRST_SLICE
        } else {
            SLICE
        };
        let (Some(from), Some(_)) = (self.resume.take(), &self.matcher) else {
            return;
        };
        self.scanned = true;
        self.scan_from(text, from, slice, multiline);
    }

    /// 从断点 `from` 起查找，最多耗时 `slice`。`multiline` 为是否可以取得整篇文本用于跨行查找。
    fn scan_from(&mut self, text: &impl Lines, from: Resume, slice: Duration, multiline: bool) {
        let Some(matcher) = &self.matcher else {
            return;
        };
        if matcher.pieces().is_some() {
            self.scan_pieces(text, from, slice);
        } else if matcher.is_multiline() {
            if multiline {
                self.error = None;
                self.scan_joined(text, from, slice);
            } else {
                self.error = Some(t!("editor-find-large-multiline").to_owned());
            }
        } else {
            self.scan_lines(text, from, slice);
        }
        if self.resume.is_none() {
            self.refilling = false;
        }
    }

    /// 单行计数与填充共用匹配断点，长行也可以在匹配之间暂停。
    fn scan_lines(&mut self, text: &impl Lines, from: Resume, slice: Duration) {
        let matcher = self.matcher.as_ref().unwrap();
        let started = Instant::now();
        let (mut count, mut bytes) = (0, 0);
        let paused = Cell::new(None);
        let refilling = self.refilling;
        text.visit_lines_filtered(
            from.line,
            usize::MAX,
            |index, start, whole| {
                if started.elapsed() >= slice {
                    paused.set(Some(Resume {
                        line: index,
                        pos: start,
                        ..Resume::default()
                    }));
                    return ControlFlow::Break(());
                }
                // 整块预筛与磁盘扫描规则一致：含独立 `\r` 时按逐行处理，其余整块无候选直接跳过。
                if (index == from.line && from.byte > 0)
                    || !matcher.has_block()
                    || Matcher::has_lone_cr(whole.as_bytes())
                {
                    return ControlFlow::Continue(false);
                }
                ControlFlow::Continue(matcher.block_find(whole, 0).is_none())
            },
            |index, start, line| {
                count += 1;
                if count % CLOCK_INTERVAL == 0 || bytes >= CLOCK_BYTES {
                    bytes = 0;
                    if started.elapsed() >= slice {
                        paused.set(Some(Resume {
                            line: index,
                            pos: start,
                            ..Resume::default()
                        }));
                        return ControlFlow::Break(());
                    }
                }
                let mut cursor = if index == from.line {
                    from.cursor
                } else {
                    MatchCursor::default()
                };
                let (mut byte, mut pos) = if index == from.line {
                    (from.byte, from.pos)
                } else {
                    (0, start)
                };
                let mut line_budget = SliceBudget::new(started, slice, byte);
                let mut paused_in_line = false;
                let flow = matcher.find_all_from(line, &mut cursor, |s, e, before| {
                    let save = refilling || self.total < MAX_MATCHES;
                    let checkpoint = !refilling && self.total.is_multiple_of(CHECKPOINT_INTERVAL);
                    if save || checkpoint {
                        let begin = pos + count_chars(&line.as_bytes()[byte..s]);
                        if checkpoint {
                            self.checkpoints.push(Checkpoint {
                                resume: Resume {
                                    line: index,
                                    pos: begin,
                                    cursor: before,
                                    byte: s,
                                },
                                line_byte: 0,
                            });
                        }
                        if save {
                            (byte, pos) = (e, begin + count_chars(&line.as_bytes()[s..e]));
                            self.matches.push((begin, pos));
                            if !refilling && self.lines.last() != Some(&index) {
                                self.lines.push(index);
                            }
                        } else {
                            (byte, pos) = (s, begin);
                        }
                    }
                    if refilling {
                        if self.matches.len() == MAX_MATCHES
                            || self.base + self.matches.len() == self.total
                        {
                            return ControlFlow::Break(());
                        }
                    } else {
                        self.total += 1;
                    }
                    if line_budget.expired(e) {
                        paused_in_line = true;
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                });
                if paused_in_line {
                    paused.set(Some(Resume {
                        line: index,
                        pos,
                        cursor,
                        byte,
                    }));
                }
                if matcher.take_gave_up() && !refilling {
                    self.gave_up.get_or_insert(index);
                }
                bytes += line.len();
                flow
            },
        );
        self.resume = paused.get();
    }

    /// 在连接文本中按时间片计数，重新填充窗口时从检查点继续。暂停期间保留连接文本，下一片
    /// 从断点继续，不重新连接。
    fn scan_joined(&mut self, text: &impl Lines, from: Resume, slice: Duration) {
        let matcher = self.matcher.as_ref().unwrap();
        let joined = self.joined_text.take().unwrap_or_else(|| {
            let (text, starts) = joined(text);
            Arc::new(JoinedText { text, starts })
        });
        let mut budget = SliceBudget::new(Instant::now(), slice, from.byte);
        let mut cursor = from.cursor;
        let mut paused_at = None;
        let _ = matcher.find_all_from(&joined.text, &mut cursor, |s, e, before| {
            let save = self.refilling || self.total < MAX_MATCHES;
            if !self.refilling && self.total.is_multiple_of(CHECKPOINT_INTERVAL) {
                let (line, line_byte, pos) =
                    self.joined_cursor.position(&joined.text, &joined.starts, s);
                self.checkpoints.push(Checkpoint {
                    resume: Resume {
                        line,
                        pos,
                        cursor: before,
                        byte: s,
                    },
                    line_byte,
                });
            }
            if save {
                let m = self
                    .joined_cursor
                    .match_at(&joined.text, &joined.starts, s, e);
                self.matches.push(m.range);
                if !self.refilling {
                    for line in m.line..=m.last {
                        if self.lines.last().is_none_or(|&l| l < line) {
                            self.lines.push(line);
                        }
                    }
                }
            }
            if self.refilling {
                if self.matches.len() == MAX_MATCHES || self.base + self.matches.len() == self.total
                {
                    return ControlFlow::Break(());
                }
            } else {
                self.total += 1;
            }
            if budget.expired(e) {
                paused_at = Some(e);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        self.resume = paused_at.map(|byte| {
            let (line, _, pos) = self
                .joined_cursor
                .position(&joined.text, &joined.starts, byte);
            Resume {
                line,
                pos,
                cursor,
                byte,
            }
        });
        if matcher.take_gave_up() && !self.refilling {
            self.gave_up = Some(0);
        }
        if self.resume.is_some() || self.exceeds_match_limit() {
            self.joined_text = Some(joined);
        }
    }

    /// 取出并清空上次取出之后查询过的位置范围（见 [`Self::matches_in`]）。
    ///
    /// 绘制只为看得见的文字查询匹配，因此每帧取出一次即得到上一帧可见的范围。
    pub fn take_queried_range(&self) -> Option<(usize, usize)> {
        self.queried.take()
    }

    /// 在计数结束后，让窗口覆盖可见的字符范围。
    pub fn follow_visible_range(&mut self, from: usize, to: usize) {
        if !self.is_complete() || !self.exceeds_match_limit() {
            return;
        }
        let (Some(&(first, _)), Some(&(last, _))) = (self.matches.first(), self.matches.last())
        else {
            return;
        };
        let at_end = self.base + self.matches.len() == self.total;
        if (self.base == 0 || first <= from) && (at_end || to <= last) {
            return;
        }
        let checkpoint = self
            .checkpoints
            .partition_point(|c| c.resume.pos <= from)
            .saturating_sub(1);
        if checkpoint * CHECKPOINT_INTERVAL != self.base {
            self.wrap_forward = None;
            self.refill(checkpoint);
        }
    }

    /// 从指定检查点重新填充窗口，下次更新时继续搜索。
    fn refill(&mut self, checkpoint: usize) {
        let Checkpoint { resume, line_byte } = self.checkpoints[checkpoint];
        self.base = checkpoint * CHECKPOINT_INTERVAL;
        self.window_revision = self.window_revision.wrapping_add(1);
        self.matches.clear();
        self.refilling = true;
        self.candidates.clear();
        self.resume = Some(resume);
        if let Some(joined) = &self.joined_text {
            self.joined_cursor = JoinedCursor::at(
                resume.byte,
                resume.line,
                line_byte,
                resume.pos - joined.starts[resume.line],
            );
        }
    }

    /// 返回沿指定方向从选区继续查找的起点。正向查找从当前空匹配处前进一个字符。
    pub fn navigation_start(&self, selection: Selection, backwards: bool) -> usize {
        if backwards {
            return selection.from();
        }
        let to = selection.to();
        to + usize::from(selection.is_empty() && self.current_match() == Some((to, to)))
    }

    /// 返回起点不早于 `pos` 的第一个匹配，并设为当前匹配；`backwards` 时返回起点早于 `pos` 的
    /// 最后一个匹配。
    ///
    /// 到达一端后绕回另一端；没有任何匹配时返回 `None`。搜索尚未完成时只返回确定是「下一个」的
    /// 匹配，不会提前绕回另一端。
    pub fn next_from(&mut self, pos: usize, backwards: bool) -> Option<(usize, usize)> {
        if self.refilling {
            return None;
        }
        let i = self.matches.partition_point(|&(start, _)| start < pos);
        let first = self.matches.first()?.0;
        let last = self.matches.last()?.0;
        let at_end = self.is_counted() && self.base + self.matches.len() == self.total;
        let wrapped = self.wrap_forward.take() == Some(pos) && !backwards;
        let found = if wrapped {
            Some(0)
        } else if backwards {
            let scanned = self.resume.is_none_or(|r| r.pos >= pos);
            if scanned
                && (pos <= last
                    || at_end
                    || (!self.is_counted() && self.total == self.matches.len()))
            {
                i.checked_sub(1)
            } else {
                None
            }
        } else if i < self.matches.len() && (pos >= first || self.base == 0) {
            Some(i)
        } else {
            None
        };

        let index = if let Some(index) = found {
            index
        } else if !self.is_counted() {
            return None;
        } else if backwards
            && at_end
            && pos <= self.checkpoints.first().map_or(first, |c| c.resume.pos)
        {
            self.matches.len() - 1
        } else if !backwards && at_end && self.base == 0 {
            0
        } else {
            let checkpoint = if backwards && pos <= self.checkpoints[0].resume.pos {
                self.checkpoints.len() - 1
            } else if !backwards && at_end && pos > last {
                self.wrap_forward = Some(pos);
                0
            } else {
                self.checkpoints
                    .partition_point(|c| {
                        if backwards {
                            c.resume.pos < pos
                        } else {
                            c.resume.pos <= pos
                        }
                    })
                    .saturating_sub(1)
            };
            self.refill(checkpoint);
            return None;
        };

        self.current = Some(self.base + index);
        self.current_range = self.matches[index];
        Some(self.current_range)
    }

    /// 返回 `ranges`（按位置排序、互不重叠）中仍是匹配的位置及各自的替换文字，正则模式下已
    /// 展开分组引用和转义。
    ///
    /// 在对应的行上重新匹配，不依赖已记录的 `matches`，因此超过 [`MAX_MATCHES`] 而尚未搜到的
    /// 位置也能判断，搜索之后文档被修改也不会替换到错误位置。
    fn edits_for(
        &self,
        doc: &Document,
        ranges: &[(usize, usize)],
    ) -> Vec<((usize, usize), String)> {
        let Some(matcher) = &self.matcher else {
            return Vec::new();
        };
        let line_ending = doc.line_ending.as_str();
        let regex = matcher.template_regex();
        let template = regex.map(|regex| Replacement::new(&self.replacement, line_ending, regex));
        // 替换文字中的换行符按文档的换行符写入。
        let plain = normalize_newlines(&self.replacement, line_ending);
        let text = doc.text();
        if let Some(pieces) = matcher.pieces() {
            return Self::piece_edits(pieces, text, ranges, &plain);
        }
        let mut edits = Vec::new();

        // 待替换范围和实际匹配都按位置排列，核对完最后一个范围后即可停止查找。
        let mut record = |content: &str, wanted: &mut &[(usize, usize)], range, bytes| {
            while let Some((&target, next)) = wanted.split_first() {
                if target > range {
                    return ControlFlow::Continue(());
                }
                *wanted = next;
                if target != range {
                    continue;
                }
                let inserted = match (regex, &template) {
                    (Some(regex), Some(template)) => {
                        let Some(replaced) = regex.expand_at(content, bytes, template) else {
                            continue;
                        };
                        // 连接文本中的换行都是 `\n`，分组引用的跨行文字同样换成文档的换行符。
                        with_line_ending(replaced, line_ending)
                    }
                    _ => plain.to_string(),
                };
                edits.push((range, inserted));
            }
            ControlFlow::Break(())
        };
        let mut rest = ranges;
        // 跨行查找在整篇文本上重新匹配。大文件不支持正则的跨行查找，返回空结果。
        if matcher.is_multiline() {
            if text.rope().is_some() && !rest.is_empty() {
                let (joined, starts) = joined(text);
                matcher.scan_joined(&joined, &starts, |m| {
                    record(&joined, &mut rest, m.range, m.bytes)
                });
            }
            return edits;
        }

        while let Some(&(first, _)) = rest.first() {
            let line = text.line_of(first);
            let line_start = text.line_start(line);
            let line_end = line_start + text.line_len(line);
            let count = rest
                .iter()
                .take_while(|r| r.0 <= line_end.max(first))
                .count();
            let (mut here, next) = rest.split_at(count);
            rest = next;

            let content = text.line_content(line);
            let content = std::borrow::Cow::<str>::from(content.slice());
            let bytes = content.as_bytes();
            let (mut byte, mut pos) = (0, line_start);
            let _ = matcher.find_all(&content, |s, e| {
                let start = pos + count_chars(&bytes[byte..s]);
                (byte, pos) = (e, start + count_chars(&bytes[s..e]));
                record(&content, &mut here, (start, pos), (s, e))
            });
        }

        edits
    }

    /// 替换与选区完全重合的匹配，返回是否发生了替换；替换后光标位于新文字之后。
    /// 选区不与任何匹配完全重合时不替换并返回 `Ok(false)`，调用方可以转而选中下一个匹配。
    ///
    /// # Errors
    ///
    /// 文档只读时返回只读原因；被替换的文字超过复制上限而无法取出时返回错误说明。
    pub fn replace_current(&mut self, doc: &mut Document) -> Result<bool, &'static str> {
        if let Some(reason) = doc.readonly_reason() {
            return Err(reason);
        }

        self.ensure_matcher();
        let range = (doc.selection.from(), doc.selection.to());
        let edits = self.edits_for(doc, &[range]);
        let Some((_, inserted)) = edits.first() else {
            return Ok(false);
        };

        let caret = range.0 + inserted.chars().count();
        let transaction = replace_transaction(doc, edits, Selection::point(caret))?;
        doc.apply(transaction);
        Ok(true)
    }

    /// 替换 `ranges`（按位置排序、互不重叠）中仍与匹配完全一致的位置，作为一次可撤销的修改；
    /// 已不是匹配的位置会被跳过。
    ///
    /// 返回替换的处数。
    ///
    /// # Errors
    ///
    /// 文档只读时返回只读原因；被替换的文字超过复制上限而无法取出时返回错误说明。
    pub fn replace_ranges(
        &mut self,
        doc: &mut Document,
        ranges: &[(usize, usize)],
    ) -> Result<usize, &'static str> {
        if let Some(reason) = doc.readonly_reason() {
            return Err(reason);
        }

        self.ensure_matcher();
        let edits = self.edits_for(doc, ranges);
        let Some(&((first, _), _)) = edits.first() else {
            return Ok(0);
        };

        let count = edits.len();
        let transaction = replace_transaction(doc, edits, Selection::point(first))?;
        doc.apply(transaction);
        Ok(count)
    }

    /// 替换全部匹配，作为一次可撤销的修改。
    ///
    /// 返回替换的处数。
    ///
    /// # Errors
    ///
    /// 文档只读、搜索尚未完成、匹配过多（大文件超过 [`MAX_MATCHES`] 处，其他文件超过全部替换的
    /// 上限），或被替换的文字超过复制上限而无法取出时，返回错误说明。
    pub fn replace_all(&mut self, doc: &mut Document) -> Result<usize, &'static str> {
        if let Some(reason) = doc.readonly_reason() {
            return Err(reason);
        }

        self.update(doc);

        if !self.is_counted() {
            return Err(t!("editor-replace-all-pending"));
        }

        // 放弃查找的行里可能还有匹配，只替换找到的会留下一部分没换。
        if self.gave_up() {
            return Err(t!("editor-replace-all-gave-up"));
        }

        // 匹配超过窗口时需要重新查找整个文件。大文件的耗时随文件大小增长，而查找本身是分时间片的。
        let ranges = if !self.exceeds_match_limit() {
            self.matches.clone()
        } else if doc.is_large() {
            return Err(t!("editor-large-whole-file"));
        } else if self.total > MAX_REPLACE_ALL {
            return Err(t!("editor-replace-all-too-many"));
        } else {
            self.all_matches(doc.text())
        };
        self.replace_ranges(doc, &ranges)
    }

    /// 返回全部匹配的位置范围，按位置排序。须在计数完成后调用。
    ///
    /// 在副本上从各检查点依次重新填充窗口，每个窗口一次查完，不按时间片暂停，当前的窗口和
    /// 续查状态不受影响。
    fn all_matches(&self, text: &impl Lines) -> Vec<(usize, usize)> {
        let mut found = Vec::with_capacity(self.total);
        let mut window = self.clone();
        let step = MAX_MATCHES / CHECKPOINT_INTERVAL;
        for checkpoint in (0..self.checkpoints.len()).step_by(step) {
            window.refill(checkpoint);
            while let Some(from) = window.resume.take() {
                window.scan_from(text, from, Duration::MAX, true);
            }
            found.extend_from_slice(&window.matches);
        }
        found
    }
}

/// 在长行或连接文本中按匹配数和字节数检查时间片。
struct SliceBudget {
    /// 本次时间片开始的时刻。
    started: Instant,
    /// 本次时间片的长度。
    slice: Duration,
    /// 上次检查时间以来经过的匹配数。
    matches: usize,
    /// 上次检查时间时的字节偏移。
    byte: usize,
}

impl SliceBudget {
    fn new(started: Instant, slice: Duration, byte: usize) -> Self {
        Self {
            started,
            slice,
            matches: 0,
            byte,
        }
    }

    fn expired(&mut self, byte: usize) -> bool {
        self.matches += 1;
        if self.matches < CLOCK_INTERVAL && byte - self.byte < CLOCK_BYTES {
            return false;
        }
        self.matches = 0;
        self.byte = byte;
        self.started.elapsed() >= self.slice
    }
}

/// 把 `text` 中的换行符换成文档的换行符 `line_ending`，无需改动时原样返回，不另行分配。
fn with_line_ending(text: String, line_ending: &str) -> String {
    match normalize_newlines(&text, line_ending) {
        std::borrow::Cow::Borrowed(_) => text,
        std::borrow::Cow::Owned(normalized) => normalized,
    }
}

/// 构造替换 `edits`（按位置排序、互不重叠）的事务；变更从后往前排列，使前面的位置不受影响。
fn replace_transaction(
    doc: &Document,
    edits: Vec<((usize, usize), String)>,
    after: Selection,
) -> Result<Transaction, &'static str> {
    let changes = edits
        .into_iter()
        .rev()
        .map(|((start, end), inserted)| {
            Some(Change {
                start,
                removed: doc.text_range(start, end)?,
                inserted,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(t!("editor-replace-too-long"))?;

    Ok(Transaction::new(
        changes,
        doc.selection,
        after,
        EditKind::Other,
    ))
}

mod pieces;
#[cfg(test)]
mod tests;
