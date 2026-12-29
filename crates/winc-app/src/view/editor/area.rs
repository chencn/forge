//! 文本区：当前行、选区、各行的内容（见 `line`、`gutter`）、行内诊断（见 `inline_diagnostics`）
//! 和合并冲突的标题。
//!
//! 折叠或展开动画进行中按展开后的位置与高度绘制。

mod gutter;
mod inline_diagnostics;
mod line;
mod notes;
mod place;

pub(in crate::view) use gutter::{blame_ages, draw_blame_cell};
pub(in crate::view) use line::draw_inline_blame_tail;
pub(super) use line::{collect_bracket_colors, supports_bracket_colorization};

use cpui_render::Color;
use winc_config::BracketGuides;
use winc_core::diff::LineHunk;
use winc_core::text::Columns;
use winc_core::wrap::Breaks;
use winc_editor::Document;
use winc_editor::git::Blame;
use winc_editor::git::merge::Conflict;
use winc_syntax::Token;

use super::*;
use crate::app::FoldMotion;
use crate::app::animation::CaretTarget;
use crate::app::git::merge::MergeTarget;

/// 绘制当前文档的文本区，`index` 是它在 `documents` 中的位置。
///
/// # Panics
///
/// `index` 超出 `documents` 的范围时 panic。
pub(super) fn draw_text_area(app: &mut App, frame: &mut Frame<'_>, index: usize) {
    let layout = app.layout;
    let pad = app.text_pad();
    let line_numbers = app.line_numbers_shown();

    // 折叠或展开动画进行中，按展开后的位置与高度绘制：临时替换为该状态的折叠与滚动位置，
    // 绘制后恢复。
    let mut motion = app
        .motion
        .fold_motion
        .take()
        .filter(|m| m.applies_to(&app.editor.documents[index]));
    if let Some(m) = &mut motion {
        let doc = &mut app.editor.documents[index];
        doc.swap_folds(&mut m.open);
        crate::app::scroll::swap_scroll_line(doc, &mut m.scroll);
    }
    let motion_ref = motion.as_ref();
    let hidden = motion_ref.map_or(0.0, |m| m.hidden(app.fonts.line_height));

    // `scroll_line` 以显示行计；折叠隐藏的行不显示，因此屏幕上显示的是文件中若干段连续的行。
    let lh = app.fonts.line_height;
    let doc = &mut app.editor.documents[index];
    let scroll = drawn_scroll_line(doc.scroll_line, lh);
    let first_row = scroll.floor().max(0.0) as usize;
    let rows = (layout.text.h / lh).ceil() as usize + 1;
    let count = doc.text().line_count();
    let mut segments = doc.folds().segments(first_row, rows, count);
    if let Some(m) = motion_ref {
        // 动画中已收起的整行不绘制：先取块内露出的行，再取块之后移入视口的行。
        let hidden = hidden / lh;
        let skip = hidden as usize;
        let shown = rows.min(m.rows.end.saturating_sub(first_row + skip));
        let after = m.rows.end.max(first_row + skip);
        let end = first_row + rows + hidden.ceil() as usize;
        segments = doc.folds().segments(first_row, shown, count);
        if after < end {
            segments.extend(doc.folds().segments(after, end - after, count));
        }
    }
    // 颜色色块改变所在行的宽度：有变化时按新的断行重新确定可见的行，新进入视口的行再扫描一次。折叠
    // 动画中的折叠状态是临时换入的，不在其上重新断行，动画结束后再扫描。
    let swatches = app.config.color_decorators != Some(false);
    let passes = if motion_ref.is_none() { 2 } else { 0 };
    for _ in 0..passes {
        if !doc.update_swatches(&segments, swatches) {
            break;
        }
        segments = (doc.folds()).segments(first_row, rows, doc.text().line_count());
    }
    // CSV 按列对齐时需要每一列的起始位置。
    let tab_width = doc.tab_width(app.editor.tab_width);
    let columns = doc.columns(tab_width);
    let origin_x = layout.text.x + pad - doc.scroll_x;
    let span = (origin_x, layout.text.right(), app.metrics.cell);
    let read_cap = line_read_cap(
        doc,
        columns.is_some(),
        &segments,
        span,
        (layout.text.x, tab_width),
    );
    // 括号对解析在开启彩虹括号（非纯文本/Markdown/CSV）或括号对引导线时构建，每帧最多分析
    // `BRACKET_BUDGET` 行；大文件及超过 `BRACKET_MAX_BYTES` 的文件不构建全文括号树。
    let vertical_guides = app.config.bracket_pair_guides.unwrap_or_default();
    let colorize_brackets = app.config.bracket_pair_colorization != Some(false)
        && line::supports_bracket_colorization(doc);
    let need_brackets = colorize_brackets || vertical_guides != BracketGuides::Off;
    let within_bracket_limit = doc
        .text()
        .rope()
        .is_some_and(|r| r.len_bytes() <= BRACKET_MAX_BYTES);
    if !need_brackets || !within_bracket_limit {
        doc.clear_brackets();
    } else {
        app.caches.highlight_pending |= doc.update_brackets(tab_width, BRACKET_BUDGET);
    }
    let mut visible_tokens = Vec::new();
    for range in &segments {
        let last = range.end.saturating_sub(1);
        app.caches.highlight_pending |= !doc.prepare_highlight(last);
        for line in range.clone() {
            let mut tokens = Vec::new();
            doc.highlight_tokens(line, &mut tokens);
            visible_tokens.push(tokens);
        }
    }
    // 鼠标在行号栏上时，所有可折叠的行都绘制箭头（已折叠的行始终绘制）；隐藏行号时不画箭头。
    let foldable: Vec<usize> = if line_numbers && app.pointer.hover == Hover::Gutter {
        let tab_width = doc.tab_width(app.editor.tab_width);
        doc.block_starts(segments.iter().flat_map(|r| r.clone()), tab_width)
    } else {
        Vec::new()
    };
    let brace = matching_brace(app, index);
    let occurrences = screen_occurrences(app, index, &segments);

    // 文件中的合并冲突标记行。
    let conflicts = app.conflicts(index);
    let mut merge_hits = Vec::new();

    // 与 `HEAD` 或已保存的版本比较得到的改动绘制在行号右侧；改动卡片打开的一处在文字区铺一层
    // 底色。
    app.update_line_changes(index);
    let id = app.editor.documents[index].id;

    // 逐行追溯绘制在行号栏左侧额外的一栏中。
    app.update_blame(id);
    let blame_w = app.blame_width();
    let blame = (blame_w > 0.0).then(|| app.blame_of(id)).flatten();
    // 提交时间的范围：最旧的提交色条最淡，最新的最深。
    let ages = blame.as_deref().map(gutter::blame_ages);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // 当前行追溯：光标所在行的末尾写一行说明。
    let line_blame = app.inline_blame(now);
    let blame_hover = match app.pointer.hover {
        Hover::Blame(line) => blame.as_ref().and_then(|b| b.lines.get(line).copied()),
        _ => None,
    };

    let mut scratch = Scratch::new();

    {
        let app = &*app;
        // 三栏合并中改动由连接带表示，不再标出与 `HEAD` 的差别。
        // 插件给出行标记的文档绘制插件的标记。
        let plugin_hunks = app.visible_line_hunks(&app.editor.documents[index], &segments);
        let hunks = if app.merge_panes_placed() {
            &[][..]
        } else if let Some(hunks) = plugin_hunks.as_deref() {
            hunks
        } else {
            app.git.changes.hunks(id)
        };
        let doc = &app.editor.documents[index];
        let text = doc.text();
        let tab_width = doc.tab_width(app.editor.tab_width);
        let lh = app.fonts.line_height;
        // 查找对象是分栏右侧的预览时，匹配位置属于预览文字，不在左侧标注；其他窗格中的文档
        // 不属于查找结果，不标注，也不计入窗口应覆盖的范围（见 `Search::matches_in`）。
        let show_matches = (layout.search.h > 0.0 || app.vim_highlights())
            && !app.markdown_focused()
            && app.bars.search.document() == Some(doc.id);

        // 组字只改变这一帧的显示。提交时仍由编辑命令替换原选区，取消时无需恢复文档。
        let replacing = app.preedit_selection(doc);
        let selection = replacing.map_or(doc.selection, |sel| Selection::point(sel.from()));
        // Vim 的可视模式下光标画在选区的光标一端所含的字符上。
        let vim_caret = app.vim_caret();
        let caret = vim_caret.map_or(selection.head, |(pos, _)| pos);
        let (caret_line, caret_col) = text.pos_to_line_col(caret);
        let text_drop = app.text_drop().map(|pos| text.pos_to_line_col(pos));
        // 多光标：主选区以外、位于可见范围内的选区和光标（行，列）。光标可能有上万个，
        // 只取可见的部分。
        let shown_range = {
            let first = segments.first().map_or(0, |r| r.start);
            let end = segments.last().map_or(0, |r| r.end);
            let to = if end < text.line_count() {
                text.line_start(end)
            } else {
                text.end_pos()
            };
            text.line_start(first.min(text.line_count() - 1))..=to
        };
        let extra: Vec<Selection> =
            visible_selections(doc.extra_selections(), &shown_range).to_vec();
        let extra_carets: Vec<(usize, usize)> = extra
            .iter()
            .filter(|s| shown_range.contains(&s.head))
            .map(|s| text.pos_to_line_col(s.head))
            .collect();

        let indent_unit = match doc.indent() {
            Indent::Tabs => tab_width,
            Indent::Spaces(n) => n,
        };
        let visible = segments.first().map_or(0, |r| r.start)..segments.last().map_or(0, |r| r.end);
        // 包含各个光标的最内层括号对（含同一行内的括号对）都是激活对。
        let mut active_pairs: Vec<u32> = Vec::new();
        // 光标在多行括号对内时由该括号对的引导线标出所在的代码块，缩进参考线不再加深。
        let mut block_marked = false;
        if let Some(brackets) = doc.brackets() {
            let carets =
                std::iter::once((caret_line, caret_col)).chain(extra_carets.iter().copied());
            for (line, col) in carets {
                if let Some(open) = brackets.innermost_pair_at(line, col)
                    && !active_pairs.contains(&open)
                {
                    active_pairs.push(open);
                    block_marked |= brackets.guide(open).is_some_and(|guide| !guide.single_line);
                }
            }
        }
        let renamed = (!show_matches).then(|| app.lsp_rename_marks(doc)).flatten();
        let screen = Screen {
            app,
            doc,
            segments: &segments,
            visible: visible.clone(),
            first_row,
            offset: (scroll - first_row as f64) as f32 * lh,
            motion: motion_ref,
            hidden,
            turning: motion_ref.map(|m| (doc.line_of_row(m.rows.start - 1), m.reveal())),
            text_rect: layout.text,
            gutter: layout.gutter,
            editor: layout.editor,
            origin_x,
            read_cap,
            cell: app.metrics.cell,
            lh,
            tab_width,
            // 缩进参考线使用该文件自身的缩进宽度，与按 Tab 键插入的缩进一致。
            indent_unit,
            active_guide: (!block_marked)
                .then(|| line::active_guide(text, caret_line, &visible, tab_width, indent_unit))
                .flatten(),
            columns: columns.as_deref(),
            focused: app.focus == Focus::Editor,
            show_matches,
            // 光标所在的词在屏幕上其他位置的出现。查找条打开时只标注查找结果，重命名时只标注
            // 服务器给出的出现，避免两种底色混杂。文件中只有该词本身时不标注。
            renamed,
            occurrences: occurrences.filter(|_| !show_matches && renamed.is_none()),
            brace,
            active_pairs: &active_pairs,
            foldable: &foldable,
            selection,
            replacing,
            extra: &extra,
            caret_line,
            caret_col,
            text_drop,
            relative: app.vim_relative(),
            yanked: app.vim_yanked(id),
            vim_caret: vim_caret.map(|(_, shape)| shape),
            styled_caret: app.styled_caret(),
            extra_carets: &extra_carets,
            hunks,
            open: app
                .git
                .changes
                .popup
                .filter(|popup| popup.doc == id)
                .map(|popup| popup.hunk),
            blame: blame.as_deref(),
            blame_w,
            ages,
            blame_hover,
            line_blame,
            problems: app.latex_problem_lines(id),
            breakpoints: app.debug_enabled(),
            http_requests: app.http_request_lines(doc),
            http_mark: app.http_mark(id),
            notes: app.plugin_notes(doc),
            lsp_action: app
                .lsp_action_line()
                .filter(|(doc, _)| *doc == id)
                .map(|(_, line)| line),
        };

        screen.draw_conflict_tints(frame, &conflicts);
        screen.draw_merge_tints(frame);
        screen.draw_open_hunk(frame);
        screen.draw_diagnostic_tints(frame);
        screen.draw_current_lines(frame);
        screen.draw_stopped_line(frame);
        screen.draw_selections(frame);
        screen.draw_rulers(frame);

        // 动画中变化的行：位置不变，只显示动画已展开的部分；起始行的箭头随进度旋转。
        let curtain = motion_ref.map(|m| {
            let top = screen.top_of(m.rows.start) as f32;
            let h = m.rows.len() as f32 * lh - hidden;
            Rect::new(layout.editor.x, top, layout.editor.w, h.max(0.0))
        });
        // 专注模式：光标所在段落以外的行画得淡一些。
        let at = selection.head;
        let focus = (app.focus == Focus::Editor)
            .then(|| text.rope())
            .flatten()
            .and_then(|rope| {
                if app.markdown_focus() {
                    Some(crate::app::preview::markdown::paragraph_lines(rope, at))
                } else {
                    app.latex_focus()
                        .then(|| crate::app::preview::latex::paragraph_lines(rope, at))
                }
            });
        let mut visible_tokens = visible_tokens.iter();
        for range in &segments {
            text.visit_lines(range.start, read_cap, |line, line_start, content| {
                if line >= range.end {
                    return ControlFlow::Break(());
                }
                let tokens = visible_tokens.next().map_or(&[][..], Vec::as_slice);
                let mut draw = |frame: &mut Frame<'_>| {
                    screen.draw_line(frame, &mut scratch, line, line_start, content, tokens)
                };
                let opacity = match focus {
                    Some((first, last)) if line < first || line > last => FOCUS_DIM,
                    _ => 1.0,
                };
                frame.with_opacity(opacity, |frame| {
                    match curtain.filter(|_| screen.in_curtain(line)) {
                        Some(curtain) => frame.within(curtain, draw),
                        None => draw(frame),
                    }
                });
                ControlFlow::Continue(())
            });
        }

        screen.draw_conflict_markers(frame, &conflicts, &mut merge_hits);
    }
    let partial = app.frame.incremental.partial;
    if !partial {
        app.hits.merge = merge_hits;
        app.hits.lsp_diagnostics.extend(scratch.lsp_hits);
        app.hits.inlays.extend(scratch.inlay_hits);
        if scratch.lsp_actions.is_some() {
            app.hits.lsp_actions = scratch.lsp_actions;
        }
    }

    // 主光标的移动动画在行都画完之后绘制：滑动途中经过其他行时不会被后面绘制的行遮住。
    // 前台以外的窗格没有光标，动画状态属于前台的文档。
    if !app.panes.drawing_background {
        match scratch.caret {
            CaretDraw::Sliding(target) => {
                let rect = app.advance_caret(target);
                caret_bar(app, frame, rect.x, rect.y, layout.text);
            }
            CaretDraw::Static => app.caret_hidden(),
            // 光标这一帧不在屏幕上，视口正随跳转滚向它：保留动画状态，滚到目标时从原来的位置
            // 滑过去。用滚轮滚出视野的光标不保留，回来时直接出现。
            CaretDraw::Offscreen
                if partial || (app.focus == Focus::Editor && app.caret_scrolls()) => {}
            CaretDraw::Offscreen => app.caret_hidden(),
        }
    }

    if !partial {
        app.hits.folded = scratch.folded_hits;
        app.hits.long_lines = scratch.long_hits;
        app.hits.inline_blame = scratch.inline_blame_hit;
        app.hits.http_runs = scratch.http_hits;
        for (rect, _) in &mut scratch.note_hits {
            *rect = rect.intersect(layout.editor);
        }
        app.hits.plugin_notes = scratch.note_hits;
    }
    draw_sticky(app, frame, index);
    if !partial || frame.damaged(layout.minimap) {
        minimap::draw_minimap(app, frame, index);
    }
    // 滚动条绘制在固定行的上层，使滚动条从上到下是完整的一条。
    draw_editor_scrollbar(app, frame, index);

    if let Some(mut m) = motion {
        let doc = &mut app.editor.documents[index];
        doc.swap_folds(&mut m.open);
        crate::app::scroll::swap_scroll_line(doc, &mut m.scroll);
        app.motion.fold_motion = Some(m);
    }

    if scratch.ime_cursor.is_some() {
        app.ime.cursor = scratch.ime_cursor;
    }
}

/// 一帧里绘制文本区时各行共用的数据。
struct Screen<'a> {
    app: &'a App,
    doc: &'a Document,
    /// 屏幕上显示的各段连续的行（文件中的行号）；`visible` 是从第一段开头到最后一段末尾的范围。
    segments: &'a [Range<usize>],
    visible: Range<usize>,
    /// 第一个显示行，以及该行顶边超出文本区上沿的距离（逻辑像素）。
    first_row: usize,
    offset: f32,
    /// 折叠或展开动画、变化的行尚未显示的高度，以及起始行的箭头（行，展开的比例）。
    motion: Option<&'a FoldMotion>,
    hidden: f32,
    turning: Option<(usize, f32)>,
    text_rect: Rect,
    gutter: Rect,
    editor: Rect,
    /// 每行第 0 个单元格的 x 坐标（已减去横向滚动）。
    origin_x: f32,
    /// 逐行读取的字节上限（字节），见 `line_read_cap`。
    read_cap: usize,
    /// 一个单元格的宽度（逻辑像素）。
    cell: f32,
    lh: f32,
    /// 制表符展开的宽度（单元格）。
    tab_width: usize,
    /// 缩进参考线的间隔（单元格）。
    indent_unit: usize,
    /// 光标所在代码块的参考线（所在的格与覆盖的行范围），加深绘制；见 `line::active_guide`。
    active_guide: Option<(usize, Range<usize>)>,
    /// CSV 按列对齐时各列的位置。
    columns: Option<&'a Columns>,
    /// 是否绘制光标；仅编辑区有焦点时为真。
    focused: bool,
    /// 是否标注查找结果。
    show_matches: bool,
    /// 就地重命名时该符号在文档中的各处出现；未在重命名时为 `None`。
    renamed: Option<&'a crate::app::lsp::RenameMarks>,
    occurrences: Option<Occurrences>,
    /// 光标旁的括号和与之配对的括号（字符偏移）。
    brace: Option<(usize, usize)>,
    /// 包含各个光标的最内层括号对（开括号在解析结果中的下标），用激活色绘制。
    active_pairs: &'a [u32],
    /// 绘制折叠箭头的行（鼠标在行号栏上时）。
    foldable: &'a [usize],
    /// 主选区，以及位于可见范围内的其余选区和光标（行，列）。
    selection: Selection,
    replacing: Option<Selection>,
    extra: &'a [Selection],
    caret_line: usize,
    caret_col: usize,
    /// 拖动选中的文字时将放下的位置（行，列）；没有在拖动时为 `None`。
    text_drop: Option<(usize, usize)>,
    /// 行号栏是否显示相对行号。
    relative: bool,
    /// Vim 模式下刚被复制、仍在高亮的范围。
    yanked: Option<Selection>,
    /// Vim 模式下光标的形状；使用竖线光标时为 `None`。
    vim_caret: Option<crate::app::vim::CaretShape>,
    /// `editor.cursorStyle` 设定的光标形状，见 [`App::styled_caret`]；竖线为 `None`。
    styled_caret: Option<crate::app::vim::CaretShape>,
    extra_carets: &'a [(usize, usize)],
    /// 与 `HEAD` 比较得到的改动，以及改动卡片打开的一处。
    hunks: &'a [LineHunk],
    open: Option<usize>,
    /// 逐行追溯、追溯栏的宽度、最旧和最新的提交时间，以及鼠标所指的提交（`commits` 中的位置）。
    blame: Option<&'a Blame>,
    blame_w: f32,
    ages: Option<(i64, i64)>,
    blame_hover: Option<u32>,
    /// 当前行追溯：光标所在的行和要写在行尾的说明。
    line_blame: Option<(usize, String)>,
    /// LaTeX 编译出错的行（从 0 起，从小到大）。
    problems: Vec<usize>,
    /// 显示断点：调试模块已启用。
    breakpoints: bool,
    /// `.http` 文件中请求行的行号（从 0 起，从小到大）；不是 `.http` 文件时为 `None`。
    http_requests: Option<std::rc::Rc<[usize]>>,
    /// 正在发送或刚结束的请求：（请求行的行号，按钮的样子）。
    http_mark: Option<(usize, crate::app::editor::http::RunMark)>,
    /// 插件在行尾和行号栏显示的标注。
    notes: crate::app::plugins::code::ShownNotes<'a>,
    /// 本文档显示快速修复灯泡的行（从 0 起）；每帧查询一次，供各行共用。
    lsp_action: Option<usize>,
}

/// 行尾可点击的区域及其所在的行。
type LineHits = Vec<(Rect, usize)>;
/// 插件标注的位置。
type NoteHits = Vec<(Rect, crate::app::plugins::code::NoteKey)>;

/// 一行上的一条括号对竖线。
struct VerticalGuide {
    /// 所在的显示列（从 0 起）。
    cells: u32,
    /// 颜色。
    color: Color,
}

/// 一行上的一条括号对横线：从竖线所在的列连到括号。
struct HorizontalGuide {
    /// 横向的起止坐标（逻辑像素）。
    x0: f32,
    x1: f32,
    /// 顶边（逻辑像素）。
    y: f32,
    /// 颜色。
    color: Color,
}

/// 逐行绘制时复用的缓冲区，以及从各行收集的结果。
struct Scratch {
    chars: Vec<char>,
    composing: Vec<char>,
    /// 按列对齐时各字符的单元格位置和所属的列。
    cells: Vec<usize>,
    fields: Vec<usize>,
    tokens: Vec<Token>,
    /// 逐行复用的语义标记合并缓冲区。
    merged_tokens: Vec<Token>,
    number: String,
    /// 上一个非空行的缩进（单元格）；空行按该缩进绘制缩进参考线。
    guide_indent: usize,
    /// 本行的括号对竖线。
    vertical_guides: Vec<VerticalGuide>,
    /// 本行的括号对横线。
    horizontal_guides: Vec<HorizontalGuide>,
    /// 折叠行之后的小块及其所在的行，点击小块后展开。
    folded_hits: LineHits,
    /// 截断说明中「显示整行」的位置及其所在的行。
    long_hits: LineHits,
    /// 行尾当前行追溯标注的位置及其所在的行。
    inline_blame_hit: Option<(Rect, usize)>,
    /// `.http` 文件行号栏中发送请求的按钮及其所在的请求行。
    http_hits: LineHits,
    /// 有提示或可以点击的插件标注。
    note_hits: NoteHits,
    /// 这一帧所绘制的诊断及其提示。
    lsp_hits: Vec<crate::app::hits::DiagnosticHit>,
    /// 本帧绘制的内联提示各部分的命中范围。
    inlay_hits: Vec<crate::app::hits::InlayHit>,
    /// 逐行复用：本行需淡化的列（相对 `Row::chars`），升序且互不重叠。
    faded: Vec<Range<usize>>,
    /// 逐行复用：本行彩虹括号的列（相对 `Row::chars`）与颜色，按列升序。
    bracket_colors: Vec<(usize, Color)>,
    /// 当前文档可用的快速修复按钮。
    lsp_actions: Option<Rect>,
    /// 主光标的位置；输入法候选框跟随该位置。
    ime_cursor: Option<Rect>,
    /// 主光标这一帧的绘制方式。
    caret: CaretDraw,
}

/// 主光标这一帧的绘制方式。
#[derive(Debug, Clone, Copy, Default)]
enum CaretDraw {
    /// 光标这一帧没有画出来：它不在屏幕上，或者编辑区没有焦点。
    #[default]
    Offscreen,
    /// 光标画在目标处，不播放动画。
    Static,
    /// 光标播放移动动画，按记录的目标位置推进。
    Sliding(CaretTarget),
}

impl Scratch {
    fn new() -> Self {
        Self {
            chars: Vec::with_capacity(256),
            composing: Vec::new(),
            cells: Vec::new(),
            fields: Vec::new(),
            tokens: Vec::with_capacity(32),
            merged_tokens: Vec::new(),
            number: String::new(),
            guide_indent: 0,
            vertical_guides: Vec::new(),
            horizontal_guides: Vec::new(),
            folded_hits: Vec::new(),
            long_hits: Vec::new(),
            inline_blame_hit: None,
            http_hits: Vec::new(),
            note_hits: Vec::new(),
            lsp_hits: Vec::new(),
            inlay_hits: Vec::new(),
            faded: Vec::new(),
            bracket_colors: Vec::new(),
            lsp_actions: None,
            ime_cursor: None,
            caret: CaretDraw::default(),
        }
    }
}

/// 正在绘制的一行。
///
/// 按整行断开的长行只取屏幕上可见的若干段（行内窗口，见 `Document::line_window`）：此时
/// `line_start`、`chars`、`breaks`、`y` 等均以窗口开头为准，`origin`、`first_part` 给出窗口在
/// 整行中的位置。不换行时显示整行的超长行只取可见的列（`Document::long_line_span`），`base`
/// 给出这些字符之前的显示列数。其他行的窗口即整行。
struct Row<'r> {
    line: usize,
    /// 整行行首的字符偏移。
    origin: usize,
    /// `chars` 起止处的字符偏移（末尾为截断后的位置）。
    line_start: usize,
    line_end: usize,
    /// `chars` 的第一段在整行中的段号（从 0 起），以及 `chars` 是否到行尾为止。
    first_part: usize,
    ends: bool,
    /// 只有一段时第 0 个单元格的 x 坐标，以及 `chars` 的第一个字符所在的单元格。
    ///
    /// 只取可见列的超长行以 `chars` 之前最近的制表位为第 0 格：制表符的宽度不变，坐标也不必由
    /// 数千万像素之外的行首算起（`f32` 在该量级上只能精确到几个像素）。其他行即行首和 0。
    x0: f32,
    base: usize,
    /// `chars` 第一段的顶边和基线。
    y: f32,
    baseline: f32,
    /// 行号、书签、折叠箭头在行号栏中的顶边和基线（见 `Screen::draw_line`）。
    gutter_y: f32,
    gutter_baseline: f32,
    /// 整行的开头部分，用于计算缩进。
    head: RopeSlice<'r>,
    /// 绘制的字符（过长的行只取开头部分），以及是否已截断。
    chars: &'r [char],
    truncated: bool,
    /// 与编辑区相交的段（左闭右开）。
    parts: Range<usize>,
    /// 自动换行时的分段。
    breaks: Breaks,
    /// 按列对齐时各字符的单元格位置、所属的列和分隔符。
    aligned: Option<(&'r [usize], &'r [usize], char)>,
    /// 各字符之前内联提示的虚拟宽度；按窗口读取的长行和截断的行没有提示。
    gaps: text::Gaps<'r>,
    /// 组字前同列的内联提示宽度，以及已计入 `gaps` 的组字排版。
    preedit: Option<(usize, PreeditLayout)>,
    /// 本行是否已折叠。
    collapsed: bool,
    /// 各段首次查询时建立位置表，单段行无需分配段索引。
    prefix: std::cell::OnceCell<text::RowX>,
    following: Vec<std::cell::OnceCell<text::RowX>>,
}

impl Row<'_> {
    /// 可见各段覆盖的列（行内字符序号，左闭右开）；只有一段时为整行。
    ///
    /// 按整行断开的长行可达数 MB，标记和空白只在这些列内计算。
    fn shown_cols(&self) -> Range<usize> {
        let len = self.chars.len();
        let rows = self.breaks.rows();
        if rows == 1 {
            return 0..len;
        }
        let end = match self.parts.end {
            end if end < rows => self.breaks.start_of(end),
            _ => len,
        };
        let start = self.breaks.start_of(self.parts.start.min(rows - 1));
        start.min(len)..end.min(len)
    }
}

impl Screen<'_> {
    /// 行 `line` 是否显示（没有被折叠隐藏）。
    fn shown(&self, line: usize) -> bool {
        self.segments.iter().any(|r| r.contains(&line))
    }

    /// 显示行 `row` 的顶边，不计动画中收起的高度。
    ///
    /// 按 `f64` 计算：显示行号可超过 2²⁴，`f32` 无法逐一表示。
    fn top_of(&self, row: usize) -> f64 {
        let rows = row as f64 - self.first_row as f64;
        f64::from(self.text_rect.y) + rows * f64::from(self.lh) - f64::from(self.offset)
    }

    /// 行 `line` 第一段的顶边。
    ///
    /// 长行的第一段可在屏幕之外数亿像素处，加上段的偏移之后才能转为 `f32`（见 [`Self::part_y`]）。
    fn line_y(&self, line: usize) -> f64 {
        let row = self.doc.row_of(line);
        let shift = match self.motion {
            Some(m) if row >= m.rows.end => self.hidden,
            _ => 0.0,
        };
        self.top_of(row) - f64::from(shift)
    }

    /// [`Self::line_y`] 转为 `f32`，用于第一段在屏幕附近的行。
    fn row_y(&self, line: usize) -> f32 {
        self.line_y(line) as f32
    }

    /// 行 `line` 第 `part` 段的顶边。
    fn part_y(&self, line: usize, part: usize) -> f32 {
        (self.line_y(line) + part as f64 * f64::from(self.lh)) as f32
    }

    /// 行 `line` 是否属于动画中变化的行。
    fn in_curtain(&self, line: usize) -> bool {
        self.motion
            .is_some_and(|m| m.rows.contains(&self.doc.row_of(line)))
    }

    /// 为三栏合并的结果一栏中连接带对应的各段铺底色，从行号栏延伸到右边缘，与连接带连续。
    ///
    /// 展开着的冲突由 [`Screen::draw_conflict_tints`] 按当前、对方分别上色。
    fn draw_merge_tints(&self, frame: &mut Frame<'_>) {
        let Some(panes) = self.app.git.merge.panes.as_ref() else {
            return;
        };
        let Some((_, aligned)) = panes.aligned.as_ref() else {
            return;
        };
        if !self.app.merge_panes_placed() {
            return;
        }
        let p = &*self.app.palette;
        let editor = self.app.layout.editor;
        let clip = Rect::new(editor.x, self.text_rect.y, editor.w, self.text_rect.h);
        // 冲突和审阅出来的冲突解决在两侧各有一段，底色半透明，只按第一侧绘制，避免叠加后
        // 颜色加深。
        let tab_width = self.doc.tab_width(self.app.editor.tab_width);
        let wrapping = self.doc.is_wrapping();
        let axis = self.app.metrics.text_x(self.origin_x);
        let mut chars = Vec::new();
        for (side, align) in aligned.iter().enumerate() {
            for (seg_idx, segment) in align.segments().iter().enumerate() {
                let shade = match segment.conflict {
                    Some(_) if !self.doc.folds().is_collapsed(segment.file.start) => continue,
                    Some(_) => git::merge::conflict_shade(p),
                    None if segment.resolved => git::merge::conflict_shade(p),
                    None => git::merge::merged_shade(p, segment),
                };
                let draw_line = side == 0 || (segment.conflict.is_none() && !segment.resolved);
                if draw_line {
                    let (color, edge) = (shade.line, shade.edge);
                    if segment.file.is_empty() {
                        let line = segment.file.start;
                        if self.visible.contains(&line) && self.shown(line) {
                            let mark = Rect::new(editor.x, self.row_y(line) - 1.0, editor.w, 2.0);
                            frame.rect_clipped(mark, 0.0, edge, clip);
                        }
                        continue;
                    }
                    let start = segment.file.start.max(self.visible.start);
                    for line in start..segment.file.end.min(self.visible.end) {
                        if self.shown(line) {
                            let h = self.doc.rows_of(line) as f32 * self.lh;
                            let band = Rect::new(editor.x, self.row_y(line), editor.w, h);
                            frame.rect_clipped(band, 0.0, color, clip);
                        }
                    }
                }
                // 中间结果栏与左/右任一侧存在词级差异时绘制深色词级高亮。
                if !wrapping
                    && !segment.file.is_empty()
                    && let Some(marks) = panes.inline[side].get(seg_idx).and_then(Option::as_ref)
                {
                    let start = segment.file.start.max(self.visible.start);
                    for line in start..segment.file.end.min(self.visible.end) {
                        if !self.shown(line) {
                            continue;
                        }
                        let Some(line_marks) = marks.new.get(line - segment.file.start) else {
                            continue;
                        };
                        if line_marks.is_empty() {
                            continue;
                        }
                        chars.clear();
                        let start_pos = self.doc.text().line_start(line);
                        let len = self.doc.text().line_len(line);
                        if let Some(slice) = self.doc.text_range(start_pos, start_pos + len) {
                            chars.extend(slice.chars());
                        }
                        let y = self.row_y(line);
                        for mark in line_marks {
                            if let Some(span) = winc_editor::diff_view::mark_span(&chars, mark) {
                                let x0 = axis.x(self.doc.col_to_x(line, span.start, tab_width));
                                let x1 = axis.x(self.doc.col_to_x(line, span.end, tab_width));
                                let rect =
                                    Rect::new(x0, y + 2.0, (x1 - x0).max(2.0), self.lh - 4.0);
                                frame.rect_clipped(rect, 3.0, shade.word, self.text_rect);
                            }
                        }
                    }
                }
            }
        }
    }

    /// 为合并冲突的当前、对方、共同祖先各铺一种底色；标记行在文字绘制后绘制为标题。
    fn draw_conflict_tints(&self, frame: &mut Frame<'_>, conflicts: &[Conflict]) {
        let p = &*self.app.palette;
        let text_rect = self.text_rect;
        for conflict in conflicts {
            let lines = conflict.lines();
            for line in lines.start.max(self.visible.start)..lines.end.min(self.visible.end) {
                if let Some(color) =
                    git::merge::tint(p, conflict, line).filter(|_| self.shown(line))
                {
                    let h = self.doc.rows_of(line) as f32 * self.lh;
                    let band = Rect::new(text_rect.x, self.row_y(line), text_rect.w, h);
                    frame.rect_clipped(band, 0.0, color, text_rect);
                }
            }
        }
    }

    /// 标出改动卡片打开的一处：当前内容铺一层比卡片中原内容更浅的改动底色，使大段改动仍不遮挡
    /// 文字，便于与卡片对照；删除处绘制一道线。
    fn draw_open_hunk(&self, frame: &mut Frame<'_>) {
        let Some(h) = self.open.and_then(|i| self.hunks.get(i)) else {
            return;
        };
        let (text, text_rect) = (self.doc.text(), self.text_rect);
        let shade = diff::hunk_shade(&self.app.palette, h);
        if h.new.is_empty() {
            let line = h.new.start.min(text.line_count() - 1);
            if self.shown(line) {
                let y = if h.new.start > line {
                    self.part_y(line, self.doc.rows_of(line))
                } else {
                    self.row_y(line)
                };
                let mark = Rect::new(text_rect.x, y - 1.0, text_rect.w, 2.0);
                frame.rect_clipped(mark, 0.0, shade.edge, text_rect);
            }
        } else {
            for line in h.new.start.max(self.visible.start)..h.new.end.min(self.visible.end) {
                if self.shown(line) {
                    let h = self.doc.rows_of(line) as f32 * self.lh;
                    let band = Rect::new(text_rect.x, self.row_y(line), text_rect.w, h);
                    frame.rect_clipped(band, 0.0, shade.line.alpha(0.6), text_rect);
                }
            }
        }
    }

    /// 绘制长行参考线（`editor.rulers`，没有设置时取语言的编辑器默认值）：第 N 列之后的竖线，
    /// 位于文字的下层，颜色同光标所在代码块的缩进参考线。
    fn draw_rulers(&self, frame: &mut Frame<'_>) {
        let color = self.app.palette.indent_guide_active;
        for &column in crate::app::rulers(&self.app.config, self.doc) {
            let x = (self.origin_x + column as f32 * self.cell).round();
            let line = Rect::new(x, self.text_rect.y, 1.0, self.text_rect.h);
            frame.rect_clipped(line, 0.0, color, self.text_rect);
        }
    }

    /// 为每个光标所在的显示段（自动换行时的一个显示行）绘制当前行底色，同一段只绘制一次。
    ///
    /// 带选区的光标不绘制：整行底色叠在选区下方时，无法分辨选中的范围。其余光标已按位置排序，
    /// 落在同一段的光标相邻，只需与前一个比较；主光标所在的段已经绘制过。
    fn draw_current_lines(&self, frame: &mut Frame<'_>) {
        let primary = (
            self.caret_line,
            self.doc.part_of(self.caret_line, self.caret_col),
        );
        let drawn = self.selection.is_empty().then_some(primary);
        if let Some(row) = drawn {
            self.draw_current_line(frame, row);
        }
        let mut previous = drawn;
        let text = self.doc.text();
        // 断行结果按行计算一次：同一行上的多个光标在 `extra` 中相邻，屏幕外的行不计算。
        // 有行内索引的长行不计算整行断点，按光标所在的窗口换算段号。
        let mut breaks = None;
        for s in self.extra.iter().filter(|s| s.is_empty()) {
            let (line, col) = text.pos_to_line_col(s.head);
            if !self.visible.contains(&line) {
                continue;
            }
            if breaks.as_ref().is_none_or(|&(l, _)| l != line) {
                let whole = (!self.doc.is_long_line(line)).then(|| self.doc.line_breaks(line));
                breaks = Some((line, whole));
            }
            let part = match &breaks {
                Some((_, Some(line_breaks))) => line_breaks.row_of(col),
                _ => self.doc.part_of(line, col),
            };
            let row = (line, part);
            if Some(row) != drawn && Some(row) != previous {
                self.draw_current_line(frame, row);
            }
            previous = Some(row);
        }
    }

    /// 为行 `line` 的第 `part` 段铺当前行底色。
    fn draw_current_line(&self, frame: &mut Frame<'_>, (line, part): (usize, usize)) {
        if !self.shown(line) {
            return;
        }
        let editor = self.editor;
        let y = self.part_y(line, part);
        let row = Rect::new(editor.x + 6.0, y, editor.w - 12.0, self.lh);
        frame.rect_clipped(row, RADIUS_ROW, self.app.palette.current_line, editor);
    }

    /// 程序停在本文件中时给停下的行铺底色。
    fn draw_stopped_line(&self, frame: &mut Frame<'_>) {
        let path = self.doc.path.as_deref();
        let Some(line) = path.and_then(|path| self.app.debug_line(path)) else {
            return;
        };
        if !self.shown(line) {
            return;
        }
        let editor = self.editor;
        let height = self.lh * self.doc.rows_of(line) as f32;
        let row = Rect::new(editor.x + 6.0, self.row_y(line), editor.w - 12.0, height);
        let color = self.app.palette.warning;
        frame.rect_clipped(row, RADIUS_ROW, color.alpha(color.a * 0.2), editor);
    }

    /// 绘制主选区和其余选区。
    fn draw_selections(&self, frame: &mut Frame<'_>) {
        let row_y = |line: usize| self.row_y(line);
        let line_y = |line: usize| self.line_y(line);
        // 当前查找匹配已经用独立的高亮底色和描边标出；主选区恰好等于该匹配时不重复画选区，
        // 避免蓝色选区底色与暖色高亮叠加发脏，以及选区上下边缘从圆角高亮后方露出。
        let primary = (!self.show_matches
            || !self.extra.is_empty()
            || self.app.bars.search.current_match()
                != Some((self.selection.from(), self.selection.to())))
        .then_some(&self.selection);
        // 按住修饰键时鼠标下的链接：下划线。
        let link = (self.app.pointer.link.as_ref())
            .filter(|link| {
                link.diff_side.is_none()
                    && (link.doc, link.revision) == (self.doc.id, self.doc.revision)
            })
            .map(|link| {
                (
                    Selection::new(link.from, link.to),
                    Some(self.app.palette.text),
                )
            });
        let mut held = None;
        let mut draw = |marked: (Selection, Option<Color>), held: &mut Option<WrappedLine>| {
            if marked.0.is_empty() {
                return;
            }
            let (app, segments, columns, origin_x) =
                (self.app, self.segments, self.columns, self.origin_x);
            if self.doc.is_wrapping() {
                draw_wrapped_selection(app, frame, marked, segments, origin_x, &line_y, held);
            } else {
                draw_selection(app, frame, marked, segments, columns, origin_x, &row_y);
            }
        };
        if let Some(&selection) = primary {
            draw((selection, None), &mut held);
        }
        let mut rest = self.extra;
        while let Some(first) = rest.first() {
            // 起止都在同一行内的一串选区。跨行的选区单独绘制。
            let line = self.doc.text().line_of(first.from());
            let end = self.doc.text().line_end(line);
            let count = rest.partition_point(|s| s.to() <= end).max(1);
            let (mut run, after) = rest.split_at(count);
            rest = after;
            if count >= SELECTION_RUN {
                let shown = self.shown_positions(line, &mut held);
                run = &run[run.partition_point(|s| s.to() <= shown.start)..];
                run = &run[..run.partition_point(|s| s.from() < shown.end)];
            }
            for &selection in run {
                draw((selection, None), &mut held);
            }
        }
        for marked in (self.yanked.map(|s| (s, None)).into_iter()).chain(link) {
            draw(marked, &mut held);
        }
    }

    /// 返回第 `line` 行在屏幕上的位置范围（左闭右开），两端各多取一个字符或一段。
    ///
    /// 该行内整个在范围之外的选区不可见。
    fn shown_positions(&self, line: usize, held: &mut Option<WrappedLine>) -> Range<usize> {
        if self.doc.is_wrapping() {
            return WrappedLine::hold(held, self.app, line, self.line_y(line))
                .map_or(0..usize::MAX, WrappedLine::shown);
        }
        let axis = self.app.metrics.text_x(self.origin_x);
        let col_at = |x: f32| self.doc.col_under(line, axis.units(x), self.tab_width);
        let start = self.doc.text().line_start(line);
        let first = col_at(self.text_rect.x).saturating_sub(1);
        start + first..start + col_at(self.text_rect.right()) + 2
    }

    /// 把合并冲突的标记行绘制为标题，点击区域记录到 `hits`。
    fn draw_conflict_markers(
        &self,
        frame: &mut Frame<'_>,
        conflicts: &[Conflict],
        hits: &mut Vec<(Rect, MergeTarget)>,
    ) {
        let text_rect = self.text_rect;
        for (i, conflict) in conflicts.iter().enumerate() {
            let markers = [Some(conflict.start), conflict.base, Some(conflict.middle)];
            for line in markers.into_iter().flatten().chain([conflict.end]) {
                if self.visible.contains(&line) && self.shown(line) {
                    let band = Rect::new(text_rect.x, self.row_y(line), text_rect.w, self.lh);
                    git::merge::draw_marker(
                        self.app,
                        frame,
                        i,
                        conflicts.len(),
                        conflict,
                        line,
                        band,
                        hits,
                    );
                }
            }
        }
    }
}

/// 同一行上的选区达到该个数时，先略去屏幕之外的再逐个绘制。
const SELECTION_RUN: usize = 8;

/// 返回 `all`（按位置排序、互不重叠的选区）中与位置范围 `shown` 相交的部分。
///
/// 以二分查找确定两端，避免每帧逐个比较：光标可能有上万个，可见的只有数十个。
pub(super) fn visible_selections<'a>(
    all: &'a [Selection],
    shown: &std::ops::RangeInclusive<usize>,
) -> &'a [Selection] {
    let first = all.partition_point(|s| s.to() < *shown.start());
    let last = first + all[first..].partition_point(|s| s.from() <= *shown.end());
    &all[first..last]
}
