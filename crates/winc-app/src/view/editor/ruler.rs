//! 滚动条上的标注，以及选中文字在文件中和屏幕上的其他出现。

use super::*;
use winc_layout::hscrollbar_thumb;

/// 绘制编辑区的滚动条，同时是概览标尺。
///
/// 左侧一列（[`GIT_LANE`]）标出与 `HEAD` 比较得到的改动，右侧一列（[`MARK_LANE`]）标出错误和
/// 警告、查找结果、选中文字或重命名符号的其他出现，以及书签；半透明的滑块绘制在标记之上，
/// 可滚动时还标出光标所在的行。
///
/// # Panics
///
/// `index` 超出 `documents` 的范围时 panic。
pub(super) fn draw_editor_scrollbar(app: &mut App, frame: &mut Frame<'_>, index: usize) {
    let searched = app.bars.search.document() == Some(app.editor.documents[index].id);
    let show_matches = (app.layout.search.h > 0.0 || app.vim_highlights()) && searched;
    // 重命名时标注服务器给出的各处出现，不标注选中文字的其他出现。
    let renamed = app.lsp_rename_marks(&app.editor.documents[index]);
    let occurrences = match renamed {
        _ if show_matches => None,
        Some(marks) => Some(Arc::clone(&marks.lines)),
        None => occurrence_lines(app, index),
    };

    let palette = std::sync::Arc::clone(&app.palette);

    let (p, layout) = (&*palette, app.layout);
    let doc = &app.editor.documents[index];
    let scroll = (doc.scroll_line * f64::from(app.fonts.line_height)) as f32;
    let owner = doc.id.0;
    let total = doc.row_count();
    let content = editor_content_height(total, layout.editor.h, app.fonts.line_height);
    let track = layout.editor;
    let ruler = Ruler::new(track, total);

    // Git 改动：标记高度与改动所占的行数成比例，鼠标所指的一处向左加宽 1 逻辑像素。
    // 三栏合并中改动由连接带表示，不再标出与 `HEAD` 的差别。
    let hunks = if app.merge_panes_placed() {
        Default::default()
    } else {
        app.git.changes.hunks(doc.id)
    };
    for (i, h) in hunks.iter().enumerate() {
        let color = crate::view::diff::hunk_shade(p, h).mark;
        let lane = if app.pointer.hover == Hover::RulerChange(i) {
            (GIT_LANE.0 + 1.0, GIT_LANE.1 + 1.0)
        } else {
            GIT_LANE
        };
        ruler.mark(frame, lane, ruler_rows(doc, h), color);
    }

    // 诊断绘制在查找结果和书签之下：查找是当前的操作，书签由用户设置。错误绘制在警告之上。
    // 服务器和运行命令的诊断分组统计：先画各组的警告，再画各组的错误。
    let step = ruler.rows_per_pixel();
    for problems in doc.problem_lines() {
        ruler.runs(
            frame,
            MARK_LANE,
            sampled_rows(doc, &problems.warnings, step),
            p.warning,
        );
    }
    for problems in doc.problem_lines() {
        ruler.runs(
            frame,
            MARK_LANE,
            sampled_rows(doc, &problems.errors, step),
            p.error,
        );
    }

    // 查找结果的数量可能很大，同一像素内的中间标记不换算。
    let mut marks = |lines: &[usize], color: Color| {
        ruler.runs(frame, MARK_LANE, sampled_rows(doc, lines, step), color);
    };
    if show_matches {
        marks(app.bars.search.lines(), p.search_ruler);
    } else if let Some(lines) = occurrences {
        marks(&lines, p.ruler_occurrence);
    }
    marks(doc.bookmark_lines(), p.accent);

    // 滑块半透明，绘制在标记之上：标记密集时仍可辨认滑块的位置。
    let caret = doc.row_of(doc.text().line_of(doc.selection.head));
    let look = draw_scrollbar(
        app,
        frame,
        ScrollArea::Editor,
        owner,
        track,
        scroll,
        content,
    );

    // 光标所在行的标记只是滑块位置的参照，随滑块一起隐藏；其余标记一直显示。
    if look.opacity > 0.0 {
        let color = p.ruler_caret.alpha(p.ruler_caret.a * look.opacity);
        ruler.line(frame, caret, color);
    }

    let max_x = app.text_max_scroll_x();
    let track = app.text_hscroll_track();
    app.text_content_w = if max_x > 0.0 { track.w + max_x } else { 0.0 };
    let scroll_x = app.editor.documents[index].scroll_x;
    let thumb = hscrollbar_thumb(track, scroll_x, app.text_content_w);
    let look = app.scrollbar_look(
        ScrollArea::EditorHorizontal,
        owner,
        scroll_x,
        thumb.map(|_| track),
    );
    if let Some(thumb) = thumb {
        draw_thumb(frame, p, thumb, look);
    }
}

/// 返回 `lines`（升序的行号）所在的显示行，跨度不足 `step` 的一组只保留首尾两行。
///
/// `step` 为标尺上 1 逻辑像素对应的显示行数，组内标记必然相连，保留两端即可确定合并后的范围。
pub(in crate::view) fn sampled_rows<'a>(
    doc: &'a winc_editor::Document,
    lines: &'a [usize],
    step: usize,
) -> impl Iterator<Item = usize> + 'a {
    let mut i = 0;
    std::iter::from_fn(move || {
        let &line = lines.get(i)?;
        let row = doc.row_of(line);
        let mut next = doc.line_of_row(row + step.max(1));
        if next <= line {
            next = doc.folds().visible_from(line + 1);
        }
        i += lines[i + 1..].partition_point(|&l| l < next).max(1);
        Some(row)
    })
}

/// 滚动条标注的缓存：键为（文档、版本号、查找的词、是否整词），值为该词出现的行号（从 0 起）；
/// 没有可标注的结果时为 `None`。
pub(crate) type RulerCache = (
    (winc_editor::DocumentId, u64, Vec<char>, bool),
    Option<Arc<[usize]>>,
);

/// 返回选中的文本在整个文件中出现的行号（从 0 起）；没有选区、只出现一次时返回 `None`。
///
/// 只依据选区，不依据光标所在的词：按光标所在的词标记时，整列标记随光标移动频繁变化，
/// 光标停在 `self`、`return` 等常见词上时整列布满标记。
///
/// 结果按窗格缓存，键为（文档、版本号、查找内容），选区不变时滚动不重新计算。每次修改都需要
/// 重新搜索整个文件，因此文件超过 [`RULER_SCAN_MAX`] 时不查找。
fn occurrence_lines(app: &mut App, index: usize) -> Option<Arc<[usize]>> {
    let doc = &app.editor.documents[index];
    if doc
        .text()
        .rope()
        .is_none_or(|rope| rope.len_bytes() > RULER_SCAN_MAX)
    {
        return None;
    }
    if doc.selection.is_empty() {
        return None;
    }
    let occurrences = Occurrences::of(doc)?;
    let key = (
        doc.id,
        doc.revision,
        occurrences.needle.clone(),
        occurrences.whole_word,
    );
    let pane = app.editor.panes.focused;
    if let Some((cached, lines)) = app.caches.ruler_cache.get(&pane)
        && *cached == key
    {
        return lines.clone();
    }

    let mut lines = Vec::new();
    let mut count = 0;
    let mut chars = Vec::new();
    let needle: String = occurrences.needle.iter().collect();
    doc.text()
        .visit_lines(0, MAX_LINE_BYTES, |line, _, content| {
            // 不含查找内容的行无需解码为字符。
            if !content.contains(&needle) {
                return ControlFlow::Continue(());
            }
            chars.clear();
            chars.extend(content.chars().take(MAX_LINE_CHARS));
            let found = occurrences.find(&chars).count();
            if found > 0 {
                count += found;
                lines.push(line);
            }
            ControlFlow::Continue(())
        });
    let lines: Option<Arc<[usize]>> = (count >= 2).then(|| lines.into());
    app.caches.ruler_cache.insert(pane, (key, lines.clone()));
    lines
}

/// 光标所在的词是否在文件中不止出现一次的缓存：键为（文档、版本号、词）。
pub(crate) type WordCache = ((winc_editor::DocumentId, u64, Vec<char>), bool);

/// 返回标签 `index` 中要在屏幕上标注的出现。`segments` 是屏幕上的行。
///
/// 屏幕上只有光标所在的词本身时查找整个文件，别处也出现就标注，标注因此不随滚动出现或消失。
/// 结果按窗格缓存，文件超过 [`RULER_SCAN_MAX`] 时只查找屏幕上的行。
pub(super) fn screen_occurrences(
    app: &mut App,
    index: usize,
    segments: &[Range<usize>],
) -> Option<Occurrences> {
    let doc = &app.editor.documents[index];
    let text = doc.text();
    let occurrences = Occurrences::of(doc)?;
    // 绘制时跳过选区本身，选区滚出屏幕后仍需标出屏幕上唯一的另一处。
    if occurrences.skip.is_some() || occurrences.count(text, segments) >= 2 {
        return Some(occurrences);
    }
    if text.rope()?.len_bytes() > RULER_SCAN_MAX {
        return None;
    }
    let pane = app.editor.panes.focused;
    let key = (doc.id, doc.revision, occurrences.needle.clone());
    let repeated = match app.caches.word_cache.get(&pane) {
        Some((cached, repeated)) if *cached == key => *repeated,
        _ => {
            let all = 0..text.line_count();
            let repeated = occurrences.count(text, std::slice::from_ref(&all)) >= 2;
            app.caches.word_cache.insert(pane, (key, repeated));
            repeated
        }
    };
    repeated.then_some(occurrences)
}

/// 光标所在的词（或选中的一小段文字）在屏幕上其他出现位置的查找条件；这些位置铺一层淡底色，
/// 便于辨认同一标识符的使用位置。
///
/// 没有选区时取光标两侧的标识符，按整词查找（`id` 不会命中 `width`）；有选区时（不跨行、
/// 不超过 `OCCURRENCE_MAX`、不全是空白）查找完全相同的文字，选区本身不再标注。纯数字不标注，
/// 避免大量 `0`、`1` 的标记造成干扰。
pub(in crate::view) struct Occurrences {
    /// 要查找的字符序列。
    needle: Vec<char>,
    /// 是否按整词匹配（匹配处前后不能紧邻词内字符）。
    whole_word: bool,
    /// 选区本身的范围（字符偏移，起止）；该处已有选区底色，不再标注。
    pub(in crate::view) skip: Option<(usize, usize)>,
}

/// 查找其他出现时选中文字或光标所在词的最大长度（字符）。
///
/// 超过该长度时不再查找，限定每个可见行逐处比较的开销。
const OCCURRENCE_MAX: usize = 200;

/// 在滚动条上标注选中文字的其他出现时的文件大小上限（字节，512 KiB）。
///
/// 每次修改都需要搜索整个文件（release 构建下 1 MB 约 5 ms，512 KiB 约 2.5 ms，远小于输入时
/// 一帧的预算）。超过上限时只在屏幕上标注，不在滚动条上标注。
const RULER_SCAN_MAX: usize = 512 << 10;

impl Occurrences {
    /// 按当前选区或光标位置确定要标注的内容；无需标注时返回 `None`。
    pub(in crate::view) fn of(doc: &winc_editor::Document) -> Option<Occurrences> {
        let text = doc.text();
        let selection = doc.selection;

        if !selection.is_empty() {
            let (from, to) = (selection.from(), selection.to());
            if to - from > OCCURRENCE_MAX || text.line_of(from) != text.line_of(to) {
                return None;
            }
            return Self::from_selected_text(&text.substring(from, to), from, to);
        }

        // 只读取光标两侧的标识符，不读取整行（行可能很长）：该逻辑每帧执行。
        let head = selection.head.min(text.end_pos());
        let line = text.line_of(head);
        let line_start = text.line_start(line);
        let limit = OCCURRENCE_MAX + 1;
        let (window, col) = if text.rope().is_some() {
            let content = text.line_content(line);
            let col = (head - line_start).min(content.slice().len_chars());
            (content, col)
        } else {
            // 大文件不能调用 `line_content`（单行可达数 MB），只取光标前后至多 `limit` 个字符。
            let line_end = if line + 1 < text.line_count() {
                text.line_start(line + 1).saturating_sub(1)
            } else {
                text.end_pos()
            };
            let from = head.saturating_sub(limit).max(line_start);
            let to = head.saturating_add(limit).min(line_end);
            let content = winc_core::Line::Owned(text.substring(from, to));
            let col = head.saturating_sub(from).min(content.slice().len_chars());
            (content, col)
        };
        let slice = window.slice();
        // 与选中文字相同，最多取 `OCCURRENCE_MAX` 个字符：光标位于数 MB 长、无分隔的字符串中时，
        // 每个可见行都需要逐处比较；计数超过上限即停止，不遍历整串。
        let word = |c: &char| is_word_char(*c) || is_attached(*c);
        let before = (slice.chars_at(col).reversed())
            .take(limit)
            .take_while(word)
            .count();
        let after = slice.chars_at(col).take(limit).take_while(word).count();
        if before + after > OCCURRENCE_MAX {
            return None;
        }
        let needle: Vec<char> = slice.slice(col - before..col + after).chars().collect();

        if needle.is_empty() || needle.iter().all(char::is_ascii_digit) {
            return None;
        }
        Some(Occurrences {
            needle,
            whole_word: true,
            skip: None,
        })
    }

    /// 按只读文本 `text` 中单行非空选区 `from..to` 确定要标注的其他出现；跨行、过短或纯空白时返回 `None`。
    pub(in crate::view) fn from_rope_selection(
        text: &ropey::Rope,
        from: usize,
        to: usize,
    ) -> Option<Occurrences> {
        let len = text.len_chars();
        let (from, to) = (from.min(len), to.min(len));
        if from >= to
            || to - from > OCCURRENCE_MAX
            || text.char_to_line(from) != text.char_to_line(to)
        {
            return None;
        }
        Self::from_selected_text(&text.slice(from..to).to_string(), from, to)
    }

    fn from_selected_text(selected: &str, from: usize, to: usize) -> Option<Occurrences> {
        let needle: Vec<char> = selected.chars().collect();
        // 单个字符的出现过于普遍，标注不提供有效信息。
        if needle.len() < 2 || needle.iter().all(|c| c.is_whitespace()) {
            return None;
        }
        Some(Occurrences {
            needle,
            whole_word: false,
            skip: Some((from, to)),
        })
    }

    /// 返回 `chars`（一行）中每一处出现的列范围（字符偏移，从 0 起，左闭右开）。
    pub(in crate::view) fn find<'a>(
        &'a self,
        chars: &'a [char],
    ) -> impl Iterator<Item = (usize, usize)> + 'a {
        line_occurrences(chars, &self.needle, self.whole_word)
    }

    /// 返回 `segments` 所指的行范围内的出现次数。计数到 2 即停止，因此结果最大为 2。
    fn count(&self, text: &impl Lines, segments: &[Range<usize>]) -> usize {
        let mut count = 0;
        let mut chars = Vec::new();
        let needle: String = self.needle.iter().collect();
        for range in segments {
            text.visit_lines(range.start, MAX_LINE_BYTES, |line, _, content| {
                if line >= range.end {
                    return ControlFlow::Break(());
                }
                // 不含查找内容的行无需解码为字符。
                if !content.contains(&needle) {
                    return ControlFlow::Continue(());
                }
                chars.clear();
                chars.extend(content.chars().take(MAX_LINE_CHARS));
                count += self.find(&chars).take(2).count();
                if count >= 2 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
        }
        count
    }
}
