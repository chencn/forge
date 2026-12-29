//! 工作区文件里的合并冲突：认出 `git` 合并、变基、拣选冲突时写入的 `<<<<<<<`、`|||||||`
//! （`merge.conflictStyle=diff3` 时才有）、`=======`、`>>>>>>>` 标记。
//!
//! 按用户选的当前、对方、两者都要算出替换整段（连同标记行）的文本；替换是文档里的普通修改。
//! 命令行给出三个文件时（`winc -m`），由 [`Git::merge_file`] 先合并出带冲突标记的结果。

use std::ops::Range;
use std::path::Path;

use ropey::{Rope, RopeSlice};
use winc_core::diff::{LineHunk, line_hunks_with};

use super::*;

/// 冲突两侧名字最多保留的长度（`char` 数）。
///
/// 名字一般是分支名或提交号，长度有限；截断过长的名字，避免把整行复制进内存。
const LABEL_LIMIT: usize = 192;

/// 按文件开头这么多字节中有没有 NUL 判断是否为二进制，与 `git` 相同。
const BINARY_PREFIX: u32 = 8000;

impl Git {
    /// 以 `base` 为共同祖先合并 `ours` 和 `theirs`（`git merge-file`），返回合并结果。
    ///
    /// 冲突处写入带共同祖先的标记（`--diff3`），三段的名字依次为 `labels`。不需要仓库，在 `dir`
    /// 中运行；耗时与文件大小成正比，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时、被取消，或无法合并（例如二进制文件）时返回原因。
    pub fn merge_file(
        &self,
        dir: &Path,
        [ours, base, theirs]: [&Path; 3],
        labels: [&str; 3],
        cancel: &Cancel,
    ) -> Result<Vec<u8>, String> {
        let mut command = self.command(dir);
        command.args(["merge-file", "-p", "--diff3"]);
        for label in labels {
            command.arg("-L").arg(label);
        }
        command.arg("--").args([ours, base, theirs]);
        command.stderr(Stdio::piped());
        // 退出码是冲突的段数（超过 127 时为 127），出错时为负数。
        match process::run(&mut command, Vec::new(), SHOW_TIMEOUT, cancel) {
            Ok(output) if output.status.code().is_some_and(|c| (0..128).contains(&c)) => {
                Ok(output.stdout)
            }
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }
}

impl Git {
    /// 把两侧都有版本、而 `git` 没有写入冲突标记的文件加入 [`Status::unmarked`]：二进制文件、
    /// `merge` 属性关闭了内容合并的文件、符号链接和子模块。
    ///
    /// `AUTO_MERGE` 是 `git` 自动合并的结果，其中的文件带有写入的标记。没有这个引用时（旧版本的
    /// `git`）把二进制文件和无法读取的文件算作没有标记。标记长于 7 个字符时（两侧把同一个文件改成
    /// 不同名字，或设置了 `conflict-marker-size`）[`file_has_conflicts`] 不识别，标记仍在的文件也
    /// 加入。工作区里不存在的文件没有可丢失的版本，不加入。
    pub(super) fn find_unmarked(&self, root: &Path, status: &mut Status, cancel: &Cancel) {
        let known: HashSet<&PathBuf> = (status.unresolved.iter()).chain(&status.unmarked).collect();
        let paths: Vec<PathBuf> = (status.entries.iter())
            .filter(|e| e.conflicted() && !known.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let marked = self.with_markers(root, &["AUTO_MERGE"], &paths, cancel);
        let left = self.with_markers(root, &[], &paths, cancel);
        let left = left.unwrap_or_default();
        status.unmarked.extend(paths.into_iter().filter(|path| {
            let unmarked = match &marked {
                Some(marked) => !marked.contains(path),
                None => winc_backend::fs::read_range(path, 0, BINARY_PREFIX)
                    .map_or(true, |(start, _)| start.contains(&0)),
            };
            (unmarked || left.contains(path))
                && !winc_backend::fs::symlink_metadata(path)
                    .is_err_and(|e| winc_backend::fs::is_absent(&e))
        }));
    }

    /// 返回 `paths` 中含冲突标记开头的文件，在 `tree` 所列的树中查找，为空时在工作区中查找。`git`
    /// 报错时返回 `None`。
    fn with_markers(
        &self,
        root: &Path,
        tree: &[&str],
        paths: &[PathBuf],
        cancel: &Cancel,
    ) -> Option<HashSet<PathBuf>> {
        let mut found = HashSet::new();
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command.args(["grep", "--no-color", "-l", "-z", "-F", "-e", "<<<<<<<"]);
            command.args(tree).arg("--").args(batch);
            command.stderr(Stdio::piped());
            // 没有找到时以 1 退出，出错时大于 1。
            match process::run(&mut command, Vec::new(), STATUS_TIMEOUT, cancel) {
                Ok(output) if matches!(output.status.code(), Some(0 | 1)) => {
                    found.extend(parse_grep_names(&output.stdout, root));
                }
                _ => return None,
            }
        }
        Some(found)
    }
}

impl Status {
    /// 仍有冲突、而 `git` 没有写入冲突标记的文件：只有一侧修改或保留的文件、二进制文件等，以及
    /// 标记仍在但不能识别的文件。
    ///
    /// 工作区里通常只有其中一侧的版本，暂存它们即采用现有的内容，另一侧的更改随之丢弃。
    pub fn unmarked_conflicts(&self) -> impl Iterator<Item = &Entry> {
        (self.entries.iter()).filter(|e| e.conflicted() && self.unmarked.contains(&e.path))
    }
}

/// 文件里的一段冲突，行号从 0 起。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// `<<<<<<<` 那一行。
    pub start: usize,
    /// `|||||||` 那一行（共同祖先的版本从下一行开始）；没有时为 `None`。
    pub base: Option<usize>,
    /// `=======` 那一行。
    pub middle: usize,
    /// `>>>>>>>` 那一行。
    pub end: usize,
    /// 当前这一侧的名字（`<<<<<<< HEAD` 里的 `HEAD`）。
    pub ours_label: String,
    /// 对方的名字（`>>>>>>> feature` 里的 `feature`）。
    pub theirs_label: String,
}

impl Conflict {
    /// 整段，连同四条（或三条）标记行。
    pub fn lines(&self) -> Range<usize> {
        self.start..self.end + 1
    }

    /// 当前这一侧的行。
    pub fn ours(&self) -> Range<usize> {
        self.start + 1..self.base.unwrap_or(self.middle)
    }

    /// 对方的行。
    pub fn theirs(&self) -> Range<usize> {
        self.middle + 1..self.end
    }

    /// `line` 是不是这一段的标记行。
    pub fn is_marker(&self, line: usize) -> bool {
        line == self.start || line == self.middle || line == self.end || Some(line) == self.base
    }
}

/// 解决一段冲突时选哪边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    /// 只要当前这一侧。
    Ours,
    /// 只要对方这一侧。
    Theirs,
    /// 两者都要，当前的在前。
    Both,
}

impl Pick {
    /// 按钮上的文字。
    pub fn label(self) -> &'static str {
        match self {
            Pick::Ours => winc_i18n::t!("git-conflict-accept-current"),
            Pick::Theirs => winc_i18n::t!("git-conflict-accept-incoming"),
            Pick::Both => winc_i18n::t!("git-conflict-accept-both"),
        }
    }
}

/// 从仓库 `root` 的文件 `paths` 中挑出仍有成对冲突标记的，顺序不变（见 [`file_has_conflicts`]）。
///
/// 远端的各个文件同时读取，在后台线程上调用。
pub fn unresolved_files(root: &Path, paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let limit = match winc_backend::is_remote(root) {
        true => crate::background::REMOTE_TOGETHER,
        false => 1,
    };
    let found = crate::background::together(paths.len(), limit, |i| file_has_conflicts(&paths[i]));
    (paths.into_iter().zip(found))
        .filter_map(|(path, found)| found.then_some(path))
        .collect()
}

/// 文件 `path` 中是否仍有成对的冲突标记；无法读取（已删除、是目录）时视为没有。
///
/// 先按块读取查找 `<<<<<<<`，找到时才读成 rope 逐段确认，合法的 UTF-8 不保留整个文件的
/// 字节副本。
pub fn file_has_conflicts(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut opened) = winc_backend::fs::open(path, 0) else {
        return false;
    };
    let Ok(mut file) = opened.reader() else {
        return false;
    };
    let finder = memchr::memmem::Finder::new(OPEN);
    // 远端的每次读取是一次往返，块取一次往返的上限。
    let size = match winc_backend::is_remote(path) {
        true => winc_backend::fs::MAX_READ as usize,
        false => 64 << 10,
    };
    let mut block = vec![0; size];
    // 块开头留着上一块末尾的 `OPEN.len() - 1` 个字节，跨块的标记也能找到。
    let mut kept = 0;
    let found = loop {
        let n = match file.read(&mut block[kept..]) {
            Ok(0) => break false,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        let filled = kept + n;
        if finder.find(&block[..filled]).is_some() {
            break true;
        }
        kept = filled.min(OPEN.len() - 1);
        block.copy_within(filled - kept..filled, 0);
    };
    drop(file);
    if !found {
        return false;
    }
    // 重新取读取器，从文件开头再读一遍。
    let Ok(file) = opened.reader() else {
        return false;
    };
    drop(block);
    let text = match Rope::from_reader(std::io::BufReader::with_capacity(size, file)) {
        Ok(text) => text,
        Err(_) => {
            let Ok(bytes) = winc_backend::fs::read(path) else {
                return false;
            };
            Rope::from_str(&String::from_utf8_lossy(&bytes))
        }
    };
    !find_conflicts(&text).is_empty()
}

/// 返回 `text` 中按位置排列的各段冲突；标记不成对（例如只有 `<<<<<<<`）的不计入。
///
/// 每次修改都要调用：先在 rope 的各块上找 `<<<<<<<`，没有就没有冲突。有标记时同样用 memmem
/// 找出四种标记的位置，只确认落在行首的行；逐行检查每行要查一次 rope 的树，标记行却只占极少数。
pub fn find_conflicts(text: &Rope) -> Vec<Conflict> {
    let mut found = Vec::new();
    let Some(first) = first_open_marker(text) else {
        return found;
    };
    let first_line = text.byte_to_line(first);
    // 正在读的一段：`<<<<<<<` 的行号和名字，读到的 `|||||||`、`=======`。
    let mut open: Option<(usize, String, Option<usize>, Option<usize>)> = None;
    for i in marker_lines(text, first) {
        if i < first_line {
            continue;
        }
        // 只有真的标记行才复制名字。
        match marker(text.line(i)) {
            Some(('<', label)) => open = Some((i, label_text(label), None, None)),
            Some(('|', _)) => {
                if let Some((_, _, base @ None, None)) = open.as_mut() {
                    *base = Some(i);
                }
            }
            Some(('=', _)) => {
                if let Some((_, _, _, middle @ None)) = open.as_mut() {
                    *middle = Some(i);
                }
            }
            Some(('>', label)) => {
                if let Some((start, ours, base, Some(middle))) = open.take() {
                    found.push(Conflict {
                        start,
                        base,
                        middle,
                        end: i,
                        ours_label: ours,
                        theirs_label: label_text(label),
                    });
                }
            }
            _ => {}
        }
    }
    found
}

/// 冲突开头的标记。
const OPEN: &[u8] = b"<<<<<<<";

/// 返回字节偏移 `from` 起、行首是七个同样的标记符号（`<`、`|`、`=`、`>`）的行号，升序、
/// 不重复。
///
/// 在 rope 的各块上用 memmem 找四种标记，跨块的标记靠上一块末尾留下的几个字节接上；标记行
/// 后面的内容是否合乎格式由 [`marker`] 判断。
fn marker_lines(text: &Rope, from: usize) -> Vec<usize> {
    const KEEP: usize = OPEN.len() - 1;
    let finders = [b"<<<<<<<", b"|||||||", b"=======", b">>>>>>>"].map(memchr::memmem::Finder::new);
    let mut lines = Vec::new();
    let mut check = |at: usize| {
        let line = text.byte_to_line(at);
        if text.line_to_byte(line) == at {
            lines.push(line);
        }
    };
    let (chunks, start, _, _) = text.chunks_at_byte(from);
    let mut start = start;
    // `window` 是上一块末尾的 `KEEP` 个字节接上这一块：其中的标记要么跨块，要么就在这一块里。
    let (mut tail, mut window): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    for chunk in chunks {
        let bytes = chunk.as_bytes();
        window.clear();
        window.extend_from_slice(&tail);
        window.extend_from_slice(bytes);
        let base = start - tail.len();
        for finder in &finders {
            for i in finder.find_iter(&window) {
                check(base + i);
            }
        }
        start += bytes.len();
        tail.extend_from_slice(bytes);
        let excess = tail.len().saturating_sub(KEEP);
        tail.drain(..excess);
    }
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// 返回 `text` 里第一个 `<<<<<<<` 的字节偏移（不管在不在行首）；没有时返回 `None`。
///
/// 标记跨块时，靠上一块末尾留下的 `OPEN.len() - 1` 个字节接上。
fn first_open_marker(text: &Rope) -> Option<usize> {
    const KEEP: usize = OPEN.len() - 1;
    let finder = memchr::memmem::Finder::new(OPEN);
    // `window` 是此前读过的最后 `KEEP` 个字节加上这一块的开头 `KEEP` 个字节，跨块的标记在这里找。
    let (mut tail, mut window) = (Vec::with_capacity(KEEP), Vec::with_capacity(2 * KEEP));
    let mut start = 0;
    for chunk in text.chunks() {
        let bytes = chunk.as_bytes();
        window.clear();
        window.extend_from_slice(&tail);
        window.extend_from_slice(&bytes[..bytes.len().min(KEEP)]);
        if let Some(i) = finder.find(&window) {
            return Some(start - tail.len() + i);
        }
        if let Some(i) = finder.find(bytes) {
            return Some(start + i);
        }
        start += bytes.len();
        // 留下到目前为止最后 `KEEP` 个字节（这一块短于 `KEEP` 时还带着上一块的）。
        tail.extend_from_slice(bytes);
        let excess = tail.len().saturating_sub(KEEP);
        tail.drain(..excess);
    }
    None
}

/// `line` 是标记行时返回（符号，后面的名字，不含换行符）。
///
/// 标记是行首七个同样的符号（`<`、`|`、`=`、`>`），后面要么没有内容，要么是一个空格加名字；
/// `=======` 后面不能有内容。名字末尾的换行符不计入。
fn marker(line: RopeSlice<'_>) -> Option<(char, RopeSlice<'_>)> {
    let first = line.get_char(0)?;
    if !matches!(first, '<' | '|' | '=' | '>')
        || line.len_chars() < 7
        || !line.chars().take(7).all(|c| c == first)
    {
        return None;
    }
    let mut end = line.len_chars();
    while end > 7 && matches!(line.char(end - 1), '\n' | '\r') {
        end -= 1;
    }
    let rest = line.slice(7..end);
    match rest.get_char(0) {
        None => Some((first, rest)),
        Some(' ') if first != '=' => Some((first, rest.slice(1..))),
        _ => None,
    }
}

/// 标记行上的名字：去掉首尾空白，最多 [`LABEL_LIMIT`] 个字符。
fn label_text(label: RopeSlice<'_>) -> String {
    let label: String = label.chars().take(LABEL_LIMIT).collect();
    label.trim().to_owned()
}

/// 按 `pick` 解决 `conflict` 时换上去的文本，各行保留原来的换行符。
pub fn resolution(text: &Rope, conflict: &Conflict, pick: Pick) -> String {
    let take = |range: Range<usize>, out: &mut String| {
        for line in range {
            out.extend(text.line(line).chunks());
        }
    };
    let mut out = String::new();
    match pick {
        Pick::Ours => take(conflict.ours(), &mut out),
        Pick::Theirs => take(conflict.theirs(), &mut out),
        Pick::Both => {
            take(conflict.ours(), &mut out);
            // 当前那一段的最后一行没有换行符（位于文件末尾）时补一个，避免两段连成一行。
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            take(conflict.theirs(), &mut out);
        }
    }
    out
}

/// 文件和一侧版本之间对应的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignSegment {
    /// 文件中的行区间；这一侧有、文件中没有时是插入位置上的空区间。
    pub file: Range<usize>,
    /// 这一侧的行区间；文件中有、这一侧没有时是插入位置上的空区间。
    pub side: Range<usize>,
    /// 第几段冲突；`git` 已自动合并的改动为 `None`。
    pub conflict: Option<usize>,
    /// 是否落在两侧都改过的区间里，即手工解决的冲突。
    ///
    /// 只在 [`SideAlign::between`] 算出的对应关系里有意义：由 [`SideAlign::mark_resolved`] 在
    /// 两侧的改动重叠或紧接时置上；审阅历史合并时据此标出「冲突是怎么解决的」。
    pub resolved: bool,
}

/// 一段冲突在 [`SideAlign`] 中的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
struct AlignedConflict {
    /// 在文件中的行区间，连同标记行。
    lines: Range<usize>,
    /// 在解决后的文本中的开头行号。
    start: usize,
    /// 在解决后的文本中的行数。
    length: usize,
}

/// 冲突文件和其中一侧的完整版本（暂存阶段 `:2:`、`:3:`）之间的行对应关系。
///
/// 把各段冲突按这一侧解决得到「解决后的文本」，再与这一侧的版本逐行比较；两者不同的行是 `git`
/// 从另一侧自动合入的改动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideAlign {
    conflicts: Vec<AlignedConflict>,
    /// 解决后的文本相对这一侧的改动：`old` 是解决后的文本的行，`new` 是这一侧的行。
    hunks: Vec<LineHunk>,
    /// 各段冲突在这一侧的行区间，下标同传入的冲突。
    pub blocks: Vec<Range<usize>>,
    /// 要连接的各段，创建时算好：绘制每帧都要用。
    segments: Vec<AlignSegment>,
}

impl SideAlign {
    /// 计算文件 `text`（其中的冲突为 `conflicts`）与 `pick` 这一侧的版本 `side` 的对应关系。
    pub fn new(
        text: &Rope,
        conflicts: &[Conflict],
        side: &str,
        pick: Pick,
        indent_heuristic: bool,
    ) -> SideAlign {
        let mut resolved = String::new();
        let mut aligned = Vec::with_capacity(conflicts.len());
        let (mut at, mut count) = (0, 0);
        let copy = |range: Range<usize>, out: &mut String| {
            for line in range {
                out.extend(text.line(line).chunks());
            }
        };
        for conflict in conflicts {
            copy(at..conflict.start, &mut resolved);
            count += conflict.start - at;
            let length = match pick {
                Pick::Ours => conflict.ours().len(),
                Pick::Theirs => conflict.theirs().len(),
                Pick::Both => conflict.ours().len() + conflict.theirs().len(),
            };
            resolved.push_str(&resolution(text, conflict, pick));
            aligned.push(AlignedConflict {
                lines: conflict.lines(),
                start: count,
                length,
            });
            count += length;
            at = conflict.end + 1;
        }
        copy(at..text.len_lines(), &mut resolved);
        // 第一行有冲突时 BOM 留在冲突的内容里，两侧的文字不含 BOM，比较时忽略。
        let resolved = resolved.strip_prefix('\u{feff}').unwrap_or(&resolved);
        let mut align = SideAlign {
            conflicts: aligned,
            hunks: line_hunks_with(resolved, side, indent_heuristic),
            blocks: Vec::new(),
            segments: Vec::new(),
        };
        align.blocks = (align.conflicts.iter())
            .map(|c| {
                let begin = align.resolved_to_side(c.start);
                begin..align.resolved_to_side(c.start + c.length).max(begin)
            })
            .collect();
        align.segments = align.build_segments();
        align
    }

    /// 计算合并结果 `result` 与它的一个父提交版本 `side` 之间的对应关系。
    ///
    /// 与 [`SideAlign::new`] 的区别是没有冲突标记可依据：两侧按逐行差异对齐，段就是各段改动。
    /// 审阅历史合并时用：中间是提交里的结果，这一侧是两个父提交之一。冲突（或自动合并）归哪一侧
    /// 不再是已知条件，交错的两侧改动由 [`SideAlign::mark_resolved`] 在两侧的对应关系上标出。
    pub fn between(result: &Rope, side: &str, indent_heuristic: bool) -> SideAlign {
        let hunks = line_hunks_with(&result.to_string(), side, indent_heuristic);
        let segments = (hunks.iter())
            .map(|hunk| AlignSegment {
                file: hunk.old.clone(),
                side: hunk.new.clone(),
                conflict: None,
                resolved: false,
            })
            .collect();
        SideAlign {
            conflicts: Vec::new(),
            hunks,
            blocks: Vec::new(),
            segments,
        }
    }

    /// 把与 `other` 在结果里落在同一处（重叠或紧接）的段标为 [`AlignSegment::resolved`]。
    ///
    /// 两侧都与结果不同、又落在结果中同一段的行，只可能出现在两侧都改过这一段的时候：手工解决
    /// 的冲突。重叠或紧接都要算：「保留两者」这类解决让结果里一行来自这一侧、下一行来自另一
    /// 侧，两侧的段正好首尾相接。纯插入（结果中没有行）按插入点比较，使两侧在同一位置各插一段
    /// 也能认出重叠。
    pub fn mark_resolved(&mut self, other: &SideAlign) {
        for segment in &mut self.segments {
            if segment.resolved {
                continue;
            }
            segment.resolved =
                (other.segments.iter()).any(|other| spans_join(&segment.file, &other.file));
        }
    }

    /// 返回这一侧中对应文件第 `line` 行的行号；冲突内的行对应冲突在这一侧的开头。
    pub fn side_line(&self, line: usize) -> usize {
        let mut resolved = line;
        for (conflict, block) in self.conflicts.iter().zip(&self.blocks) {
            if line < conflict.lines.start {
                break;
            }
            if line < conflict.lines.end {
                return block.start;
            }
            resolved = conflict.start + conflict.length + (line - conflict.lines.end);
        }
        self.resolved_to_side(resolved)
    }

    /// 返回这一侧中对应解决后的文本第 `line` 行的行号。
    fn resolved_to_side(&self, line: usize) -> usize {
        let mut shift = 0isize;
        for hunk in &self.hunks {
            if line < hunk.old.start {
                break;
            }
            if line < hunk.old.end {
                return hunk.new.start + (line - hunk.old.start).min(hunk.new.len());
            }
            shift = hunk.new.end as isize - hunk.old.end as isize;
        }
        line.saturating_add_signed(shift)
    }

    /// 返回这一侧与文件之间要连接的各段，按位置排列：各段冲突和 `git` 已自动合并的改动。
    pub fn segments(&self) -> &[AlignSegment] {
        &self.segments
    }

    /// 计算 [`SideAlign::segments`] 的结果。
    fn build_segments(&self) -> Vec<AlignSegment> {
        let mut segments: Vec<AlignSegment> = (self.conflicts.iter().zip(&self.blocks).enumerate())
            .map(|(i, (conflict, block))| AlignSegment {
                file: conflict.lines.clone(),
                side: block.clone(),
                conflict: Some(i),
                resolved: false,
            })
            .collect();
        for hunk in &self.hunks {
            // 冲突本身已经单独列出，其中的差别不再算作自动合并的改动。
            let overlaps = (self.conflicts.iter())
                .any(|c| hunk.old.start < c.start + c.length && c.start < hunk.old.end);
            if overlaps {
                continue;
            }
            segments.push(AlignSegment {
                file: self.resolved_to_file(hunk.old.start)..self.resolved_to_file(hunk.old.end),
                side: hunk.new.clone(),
                conflict: None,
                resolved: false,
            });
        }
        segments.sort_by_key(|segment| segment.file.start);
        segments
    }

    /// 返回文件中对应解决后的文本第 `line` 行的行号。
    fn resolved_to_file(&self, line: usize) -> usize {
        let mut shift = 0;
        for conflict in &self.conflicts {
            if line < conflict.start + conflict.length {
                break;
            }
            shift = conflict.lines.end - (conflict.start + conflict.length);
        }
        line + shift
    }
}

/// 两段行区间是否在结果中落在同一处：重叠，或首尾紧接。
///
/// 空区间（只在结果中插入、或只在这一侧插入）按它所在的那一行比较：一个 1 行宽的区间，
/// 这样两侧在同一位置各插一段也能认出重叠。
fn spans_join(a: &Range<usize>, b: &Range<usize>) -> bool {
    let span = |range: &Range<usize>| {
        if range.is_empty() {
            range.start..range.start + 1
        } else {
            range.clone()
        }
    };
    let (a, b) = (span(a), span(b));
    a.start <= b.end && b.start <= a.end
}

#[cfg(test)]
mod tests;
