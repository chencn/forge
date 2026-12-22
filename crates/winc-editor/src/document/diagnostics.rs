//! 文档的诊断：语言服务器发布的诊断和运行命令得到的诊断分开保存、分别替换，查询时按位置合并。
//!
//! 运行命令得到的诊断不属于语言服务器的状态：没有接入服务器的文档同样保存和显示，解除或重置
//! 服务器时保留。插件报告的诊断与它们存放在同一个索引中，来源标识带有 `PLUGIN` 位。

mod index;

use std::cell::OnceCell;
use std::ops::Range;

use ropey::Rope;
use winc_lsp::{Diagnostic, PositionEncoding, Severity};

use super::Document;
pub(crate) use index::RangeIndex;

/// 各来源的诊断及其当前字符范围。
pub(crate) type Diagnostics = RangeIndex<Diagnostic>;

/// 插件报告的诊断在运行命令诊断的索引中的来源标识为插件给出的标识加上这一位，与各次运行的标识
/// 分开。
const PLUGIN: u64 = 1 << 63;

/// 来源标识是否属于插件报告的诊断。
fn from_plugin(source: u64) -> bool {
    source & PLUGIN != 0
}

/// 是否为错误或警告。未标明级别的诊断按警告处理。
fn is_problem(severity: Option<Severity>) -> bool {
    matches!(severity, Some(Severity::Error | Severity::Warning) | None)
}

/// 错误和警告起点所在的行（从 0 起），每组升序且不重复。
///
/// 同一行既有错误又有警告时只计入错误。未标明级别的诊断按警告计入，信息和提示级诊断不计入。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProblemLines {
    /// 有错误的行。
    pub errors: Vec<usize>,
    /// 有警告、没有错误的行。
    pub warnings: Vec<usize>,
}

impl ProblemLines {
    /// 由按起点排序的诊断及其字符范围统计各行最严重的级别。
    pub(super) fn collect<'a>(
        text: &Rope,
        items: impl Iterator<Item = (Range<usize>, &'a Diagnostic)>,
    ) -> Self {
        let mut lines = Self::default();
        let mut current: Option<(usize, bool)> = None;
        for (range, item) in items {
            let error = match item.severity {
                Some(Severity::Error) => true,
                Some(Severity::Warning) | None => false,
                Some(Severity::Information | Severity::Hint) => continue,
            };
            let line = text.char_to_line(range.start.min(text.len_chars()));
            current = match current {
                Some((at, worst)) if at == line => Some((at, worst || error)),
                Some(done) => {
                    lines.push(done);
                    Some((line, error))
                }
                None => Some((line, error)),
            };
        }
        if let Some(done) = current {
            lines.push(done);
        }
        lines
    }

    /// 将一行按是否有错误加入对应的分组。
    fn push(&mut self, (line, error): (usize, bool)) {
        if error {
            self.errors.push(line);
        } else {
            self.warnings.push(line);
        }
    }
}

/// 运行命令得到的诊断和插件报告的诊断。文档没有这类诊断时不分配。
pub(crate) struct RunDiagnostics {
    /// 各次运行和各插件来源的诊断，按来源的标识整体替换。
    index: Diagnostics,
    /// 错误和警告起点所在的行，首次查询时计算；诊断、服务器的诊断或行的划分改变时清空。
    problems: OnceCell<ProblemLines>,
}

impl RunDiagnostics {
    /// 按修改前的文本移除被改动各行上运行命令的诊断（命令输出描述的已不是现在的文字），插件报告
    /// 的诊断由插件重新报告，与其余诊断一样随修改移动。
    pub(crate) fn edit(
        &mut self,
        text: Option<&Rope>,
        start: usize,
        removed: usize,
        inserted: &str,
    ) {
        if removed == 0 && inserted.is_empty() {
            return;
        }
        let end = start + removed;
        let edited = text.and_then(|text| edited_lines(text, start, end, inserted));
        let dropped = edited.is_some_and(|span| {
            (self.index).remove_starting_in(span, |source| !from_plugin(source))
        });
        if dropped || lines_changed(text, start, end, inserted) {
            self.problems.take();
        }
        self.index.edit(start, end, inserted);
    }
}

/// 返回把 `start..end` 替换为 `inserted` 时内容改变的各行在修改前的字符范围。只增删整行时前后各行
/// 的内容不变，没有行被改变时返回 `None`。
fn edited_lines(text: &Rope, start: usize, end: usize, inserted: &str) -> Option<Range<usize>> {
    let len = text.len_chars();
    let (start, end) = (start.min(len), end.min(len));
    // 在行尾换行另起新行，本行内容不变。
    let line_end = || {
        text.get_char(start)
            .is_none_or(|c| matches!(c, '\n' | '\r'))
    };
    if start == end && inserted.starts_with(['\n', '\r']) && line_end() {
        return None;
    }
    let line_start = |at: usize| text.line_to_char(text.char_to_line(at));
    let from = line_start(start);
    let whole_lines = start == from
        && end == line_start(end)
        && (inserted.is_empty() || inserted.ends_with('\n'));
    let to = if whole_lines {
        end
    } else {
        text.line_to_char((text.char_to_line(end) + 1).min(text.len_lines()))
    };
    (from < to).then_some(from..to)
}

/// 按修改前的文本 `text` 判断把 `start..end` 替换为 `inserted` 是否可能改变诊断起点所在的行。
///
/// 诊断起点只在行内移动时，所在的行不变。CR 与 LF 相邻时合并为一个换行，因此修改紧接 CR 之后的
/// 位置同样可能改变行的划分。
pub(super) fn lines_changed(text: Option<&Rope>, start: usize, end: usize, inserted: &str) -> bool {
    inserted.contains(['\n', '\r'])
        || text.is_none_or(|text| {
            let line = |at: usize| text.char_to_line(at.min(text.len_chars()));
            line(start) != line(end)
                || start.checked_sub(1).and_then(|at| text.get_char(at)) == Some('\r')
        })
}

/// 返回行范围 `lines`（从 0 起，末端不含）的起止字符偏移，以及范围是否到达文档末尾。范围为空或
/// 起点超出文档时返回 `None`。
pub(super) fn char_span(text: &Rope, lines: &Range<usize>) -> Option<(usize, usize, bool)> {
    if lines.start >= text.len_lines() || lines.start >= lines.end {
        return None;
    }
    let start = text.line_to_char(lines.start);
    let end = text.line_to_char(lines.end.min(text.len_lines()));
    Some((start, end, lines.end >= text.len_lines()))
}

/// 按起点合并两组已按起点排序的诊断，起点相同时 `first` 中的在前。
fn merge<'a>(
    first: impl Iterator<Item = (Range<usize>, &'a Diagnostic)>,
    second: impl Iterator<Item = (Range<usize>, &'a Diagnostic)>,
) -> impl Iterator<Item = (Range<usize>, &'a Diagnostic)> {
    let (mut first, mut second) = (first.peekable(), second.peekable());
    std::iter::from_fn(move || match (first.peek(), second.peek()) {
        (Some(a), Some(b)) if b.0.start < a.0.start => second.next(),
        (Some(_), _) => first.next(),
        (None, _) => second.next(),
    })
}

impl Document {
    /// 返回与行范围 `lines`（从 0 起，末端不含）相交的全部诊断及其当前字符范围：语言服务器发布的、
    /// 运行命令得到的和插件报告的，按字符起点排序，起点相同时服务器的在前。
    ///
    /// 同一参数下各项的先后在两次编辑之间不变，可按序号指认其中一条。
    pub fn diagnostics(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, &Diagnostic)> {
        merge(
            self.lsp_diagnostics(lines.clone()),
            self.run_diagnostics(lines),
        )
    }

    /// 是否有任何诊断。为假时 [`Document::diagnostics`] 不返回任何诊断。
    pub fn has_diagnostics(&self) -> bool {
        self.run.is_some() || (self.lsp.as_ref()).is_some_and(|lsp| lsp.has_diagnostics())
    }

    /// 依次返回服务器诊断和运行命令诊断（含插件报告的）中错误和警告起点所在的行，供概览标尺绘制。
    /// 两组分别统计和缓存。服务器已报告的行只在插件报告了问题时出现在后一组中。
    pub fn problem_lines(&self) -> impl Iterator<Item = &ProblemLines> {
        let run = (self.run.as_ref().zip(self.text.rope())).map(|(run, text)| {
            (run.problems)
                .get_or_init(|| ProblemLines::collect(text, self.run_diagnostics(0..usize::MAX)))
        });
        self.lsp_problem_lines().into_iter().chain(run)
    }

    /// 返回行范围 `lines`（从 0 起，末端不含）中错误和警告起点所在的行，供行内诊断铺色。起点在
    /// 范围之前的跨行诊断不计入。
    pub fn problems_starting(&self, lines: Range<usize>) -> ProblemLines {
        let Some(text) = self.text.rope().filter(|_| self.has_diagnostics()) else {
            return ProblemLines::default();
        };
        let first = text.line_to_char(lines.start.min(text.len_lines()));
        let items = self.diagnostics(lines);
        ProblemLines::collect(text, items.filter(|(range, _)| range.start >= first))
    }

    /// 返回与行范围相交的运行命令诊断和插件报告的诊断，按字符起点排序。行范围从 0 起，末端不含。
    /// 语言服务器已在同一行报告错误或警告时不列出运行命令的诊断，避免同一问题显示两次。插件报告
    /// 的诊断照常列出。
    fn run_diagnostics(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, &Diagnostic)> {
        let found = self
            .run_sources(lines)
            .filter(|(range, _, source)| from_plugin(*source) || !self.server_reports(range.start));
        found.map(|(range, item, _)| (range, item))
    }

    /// 返回与行范围相交的插件报告的诊断，按字符起点排序。行范围从 0 起，末端不含。
    pub fn plugin_diagnostics(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, &Diagnostic)> {
        let found = self.run_sources(lines);
        let found = found.filter(|(.., source)| from_plugin(*source));
        found.map(|(range, item, _)| (range, item))
    }

    /// 返回与行范围相交的运行命令诊断和插件报告的诊断及其来源，按字符起点排序。
    fn run_sources(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (Range<usize>, &Diagnostic, u64)> {
        let visible =
            (self.run.as_ref().and(self.text.rope())).and_then(|text| char_span(text, &lines));
        self.run.iter().flat_map(move |run| {
            (visible.into_iter())
                .flat_map(move |(start, end, eof)| run.index.intersect_sources(start, end, eof))
        })
    }

    /// 服务器的诊断变化后，运行命令诊断的行需要重新统计：其中哪些让位随之改变。
    pub(super) fn recount_run_problems(&mut self) {
        if let Some(run) = &mut self.run {
            run.problems.take();
        }
    }

    /// 语言服务器是否在字符位置 `at` 所在的行报告了错误或警告。
    fn server_reports(&self, at: usize) -> bool {
        let Some(text) = self.text.rope().filter(|_| self.lsp.is_some()) else {
            return false;
        };
        let line = text.char_to_line(at.min(text.len_chars()));
        self.lsp_diagnostics(line..line + 1).any(|(range, item)| {
            is_problem(item.severity) && text.char_to_line(range.start) == line
        })
    }

    /// 以 `items` 替换运行 `key` 得到的诊断，其他运行的诊断保留。文档没有文本时返回 `false`。
    ///
    /// `items` 的范围按行和列给出（从 0 起，列按 Unicode 标量计），列超出行尾时取行尾，行超出
    /// 文本时取文末。此后诊断随编辑移动，与服务器的诊断相同。`items` 为空且没有其他运行的诊断时
    /// 释放存储。
    pub fn set_run_diagnostics(&mut self, key: u64, items: Vec<Diagnostic>) -> bool {
        let Some(text) = self.text.rope() else {
            return false;
        };
        let items: Vec<_> = (items.into_iter())
            .filter_map(|item| Some((PositionEncoding::Utf32.char_range(text, item.range)?, item)))
            .collect();
        if items.is_empty() {
            self.clear_run_diagnostics(key);
            return true;
        }
        let run = self.run.get_or_insert_with(|| {
            Box::new(RunDiagnostics {
                index: Diagnostics::default(),
                problems: OnceCell::new(),
            })
        });
        run.index.replace(key, items);
        run.problems.take();
        true
    }

    /// 清除运行 `key` 得到的诊断。没有其他运行的诊断时释放存储。
    pub fn clear_run_diagnostics(&mut self, key: u64) {
        let Some(run) = &mut self.run else { return };
        if run.index.replace(key, Vec::new()) {
            run.problems.take();
        }
        if run.index.is_empty() {
            self.run = None;
        }
    }

    /// 以 `items` 替换插件来源 `source` 报告的诊断，其他来源的诊断保留。位置的规则同
    /// [`Document::set_run_diagnostics`]。尚未读取的文档不接收诊断。
    pub fn set_plugin_diagnostics(&mut self, source: u64, items: &[Diagnostic]) {
        if !self.is_pending() {
            self.set_run_diagnostics(source | PLUGIN, items.to_vec());
        }
    }

    /// 清除全部插件报告的诊断，例如文档换了路径时。没有其他诊断时释放存储。
    pub(super) fn clear_plugin_diagnostics(&mut self) {
        let Some(run) = &mut self.run else { return };
        if run.index.remove_starting_in(0..usize::MAX, from_plugin) {
            run.problems.take();
        }
        if run.index.is_empty() {
            self.run = None;
        }
    }

    /// 文本整体换新后，运行命令的诊断按原文的位置记录，不再对应，全部丢弃。插件报告的诊断按其
    /// 报告的行和列在新文本中重新定位。
    pub(super) fn reset_run_text(&mut self) {
        let Some(run) = self.run.take() else { return };
        let Some(text) = self.text.rope() else { return };
        let kept = (run.index.intersect_sources(0, usize::MAX, true))
            .filter(|(.., source)| from_plugin(*source))
            .filter_map(|(_, item, source)| {
                let range = PositionEncoding::Utf32.char_range(text, item.range)?;
                Some((range, item.clone(), source))
            });
        let index = Diagnostics::new(kept);
        if !index.is_empty() {
            let problems = OnceCell::new();
            self.run = Some(Box::new(RunDiagnostics { index, problems }));
        }
    }
}
