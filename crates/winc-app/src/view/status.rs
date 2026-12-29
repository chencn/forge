//! 状态栏绘制。
//!
//! 左侧是当前文档的路径和临时消息；右侧依次是光标位置、行尾、编码、缩进和语言。行尾、编码、
//! 缩进可点击，点击后弹出菜单修改；语言可点击，点击后列出所有语言。

use winc_core::Lines;
use winc_i18n::t;

use super::*;
use crate::app::{StatusEntry, StatusItem, StatusKey, StatusMotion, indent_label};
use crate::icons::Direction;

mod crumbs;

/// 路径中相邻两段文字之间的距离（逻辑像素），箭头绘制在正中。
const CRUMB_GAP: f32 = 22.0;

/// 状态栏右侧相邻两项之间的距离（逻辑像素）。
const STATUS_GAP: f32 = 15.0;
/// 状态栏右端相邻两个图标的墨迹之间的距离（逻辑像素）；图标按墨迹宽度排开，宽窄不同的图标
/// 间隙一致。取自调参：略宽于图标本身，各图标清楚分开，与文字项之间的 `STATUS_GAP` 相近。
const ICON_GAP: f32 = 16.0;
/// 状态栏右侧按钮区左界距栏左边的最小距离（逻辑像素）：窄窗口下按钮排不下就不再排。
pub(super) const MIN_RIGHT_X: f32 = 6.0;
/// 状态栏右侧相邻两个按钮底色（pill）之间的统一间距（逻辑像素），与文字项 `STATUS_GAP - 2 * CRUMB_PAD` 一致。
const ITEM_GAP: f32 = STATUS_GAP - 2.0 * CRUMB_PAD;
/// 状态栏图标墨迹的宽度（逻辑像素），按 2 倍缩放渲染实测：锁。
const LOCK_INK: f32 = 12.0;
/// 状态栏图标墨迹的宽度（逻辑像素），按 2 倍缩放渲染实测：终端和远端主机共用的圆角框。
const BOX_INK: f32 = 16.0;
/// 提示种类图标的墨迹宽度（逻辑像素），与图标的绘制大小 11×11 相同。
const MARK_INK: f32 = 11.0;

/// 路径中一段的底色在文字两侧各超出的宽度（逻辑像素）。
///
/// 箭头半宽约 2.4 逻辑像素（`6.5 / 4 + 1.5 / 2`：箭头尺寸 6.5 的四分之一加半个笔宽），因此
/// 底色与相邻箭头之间还留有约 3.6 逻辑像素的间隙（`CRUMB_GAP / 2 - CRUMB_PAD - 2.4`）。
const CRUMB_PAD: f32 = 5.0;

/// 状态栏左侧一段文字截短后仍然显示的最小宽度（逻辑像素）。
///
/// 取自调参：小号界面字体下约为「…」加三四个汉字的宽度，更窄时文字无法辨认。
const MIN_TEXT: f32 = 60.0;

/// 文档组的项，按从左到右的顺序。
const DOCUMENT: &[StatusKey] = &[
    StatusKey::Words,
    StatusKey::Position,
    StatusKey::LineEnding,
    StatusKey::Encoding,
    StatusKey::Indent,
    StatusKey::Language,
    StatusKey::Lsp,
];

/// 图片预览组的项，按从左到右的顺序。
const PICTURE: &[StatusKey] = &[
    StatusKey::PictureMissing,
    StatusKey::PictureSize,
    StatusKey::PictureFile,
    StatusKey::PictureFormat,
];

/// PDF 预览组的项。
const PDF: &[StatusKey] = &[StatusKey::PdfPage];

/// 更新按钮中图标所占的宽度（逻辑像素）：直径 11 的图标，加上与文字之间的间距。
const UPDATE_ICON: f32 = 16.0;

/// 更新失败时按钮的底色：出错色的不透明度，悬停时为第二个值。
///
/// 取 0.18：与搜索面板中将被替换的文字的底色相同，红字在上面清楚可读。
const UPDATE_ERROR_TINT: (f32, f32) = (0.18, 0.27);

/// 分支图标的线条超出内容左边的最大距离（逻辑像素，取自调参），裁剪时为其留出余量。
const ICON_OVERHANG: f32 = 2.0;

/// 状态项文字中代表错误图标的字符（Unicode 私用区）：绘制时换成图标，其后是条数。
const ERROR_MARK: char = '\u{E000}';
/// 状态项文字中代表警告图标的字符，见 [`ERROR_MARK`]。
const WARNING_MARK: char = '\u{E001}';
/// 一个图标记号所占的宽度（逻辑像素）：与前文的间距 8、图标 11、图标与条数的间距 3。
const MARK_ADVANCE: f32 = 22.0;

/// 返回状态栏一组文字项按稳定数字宽度计的预留宽度（含项间距），用于窄窗口下优先保留内置状态。
fn group_reserve(
    frame: &mut Frame<'_>,
    size: f32,
    entries: &[(StatusKey, String, Option<StatusItem>)],
) -> f32 {
    if entries.is_empty() {
        return 0.0;
    }
    let widest = widest_digit(frame, size);
    entries
        .iter()
        .map(|(key, text, item)| entry_width(frame, size, widest, *key, text, *item).1 + STATUS_GAP)
        .sum()
}

fn widest_digit(frame: &mut Frame<'_>, size: f32) -> char {
    ('0'..='9')
        .map(|digit| {
            (
                frame.measure(Font::ui(size), digit.encode_utf8(&mut [0; 4])),
                digit,
            )
        })
        .fold((0.0, '0'), |a, b| if b.0 > a.0 { b } else { a })
        .1
}

fn entry_width(
    frame: &mut Frame<'_>,
    size: f32,
    widest: char,
    key: StatusKey,
    text: &str,
    item: Option<StatusItem>,
) -> (f32, f32) {
    let extra = match item {
        Some(StatusItem::Update) => UPDATE_ICON,
        _ => 0.0,
    };
    // 下载的百分比按「100%」计宽：从个位数涨到 100 时按钮不变宽。
    let stable: String = if key == StatusKey::Update && text.ends_with('%') {
        format!("{widest}{widest}{widest}%")
    } else {
        text.chars()
            .map(|c| if c.is_ascii_digit() { widest } else { c })
            .collect()
    };
    (
        measure_marked(frame, size, text) + extra,
        measure_marked(frame, size, &stable) + extra,
    )
}

/// 从 `right` 起向左绘制状态栏右侧的一组项，并把可点击项的命中区域追加到 `hits`。
///
/// `group` 列出该组可能出现的全部项，`entries` 是本帧要显示的项，宽度与不透明度由 `motion`
/// 计算。`opacity` 为整组内容的不透明度，小于 1 时各项随之淡化且不可点击。返回时 `right` 位于
/// 最左一项左侧一个 `STATUS_GAP` 处。
#[allow(clippy::too_many_arguments)]
fn draw_group(
    frame: &mut Frame<'_>,
    app: &App,
    motion: &mut StatusMotion,
    animate: bool,
    group: &[StatusKey],
    entries: Vec<(StatusKey, String, Option<StatusItem>)>,
    opacity: f32,
    bar: Rect,
    right: &mut f32,
    hits: &mut Vec<(Rect, StatusItem)>,
) {
    let size = app.fonts.ui_small;
    // 占用宽度按最宽的数字计算每一位数字：光标移动时位数不变，宽度也不变。
    let widest = widest_digit(frame, size);
    let entries = entries
        .into_iter()
        .map(|(key, text, item)| {
            let (content, width) = entry_width(frame, size, widest, key, &text, item);
            StatusEntry {
                key,
                content,
                width,
                text,
                item,
            }
        })
        .collect();

    let p = &*app.palette;
    for row in motion.sync(group, entries, animate).into_iter().rev() {
        let w = row.width;
        *right -= w;
        let pill = Rect::new(
            *right - CRUMB_PAD,
            bar.y + 4.0,
            w + 2.0 * CRUMB_PAD,
            bar.h - 8.0,
        );
        // 更新按钮一直铺着底色，出现、消失时随宽度伸缩、随文字淡入淡出；图标在左端。
        if row.key == StatusKey::Update
            && let Some(button) = update_button(app)
        {
            let hovered =
                row.item.is_some() && app.pointer.hover == Hover::Status(StatusItem::Update);
            let (fill, ink) = button.colors(p, hovered);
            let alpha = row.alpha.max(row.previous.as_ref().map_or(0.0, |f| f.2)) * opacity;
            frame.rect_clipped(pill, RADIUS_ROW, fill.alpha(fill.a * alpha), bar);
            let clip = bar.intersect(pill);
            let center = (*right + UPDATE_ICON / 2.0 - 2.5, bar.y + bar.h / 2.0);
            button.draw_icon(frame, center, ink.alpha(ink.a * row.alpha * opacity), clip);
            if let Some(item) = row.item.filter(|_| opacity >= 1.0) {
                hits.push((pill, item));
            }
        } else if let Some(item) = row.item.filter(|_| opacity >= 1.0) {
            // 可点击项与路径各段的样式相同：悬停时铺按钮底色，菜单打开时显示为按下状态。
            draw_button(
                frame,
                p,
                pill,
                bar,
                app.pointer.hover == Hover::Status(item),
                app.overlays.menu_button == Some(MenuButton::Status(item))
                    || (item == StatusItem::Branch
                        && app.branch_picker_from(crate::app::GitAnchor::Status)),
            );
            hits.push((pill, item));
        }
        // 内容靠右对齐（更新按钮除外，见下）。宽度过渡途中内容可能宽于占用宽度，超出部分不绘制，
        // 以免与左侧的项重叠。裁剪范围向左多留 `ICON_OVERHANG`：分支图标的线条略超出内容的左边，
        // 不留时会被裁去。
        let clip = bar.intersect(Rect::new(
            *right - ICON_OVERHANG,
            bar.y,
            w + ICON_OVERHANG,
            bar.h,
        ));
        // 更新按钮的文字紧跟在左端的图标后面，百分比按「100%」留出的空位在右边。
        let start = |content: f32| {
            if row.key == StatusKey::Update {
                *right
            } else {
                *right + w - content
            }
        };
        if let Some((text, content, alpha)) = &row.previous {
            let x = start(*content);
            draw_content(frame, app, x, bar, clip, text, row.key, alpha * opacity);
        }
        let (text, content) = &row.text;
        let x = start(*content);
        draw_content(frame, app, x, bar, clip, text, row.key, row.alpha * opacity);
        *right -= STATUS_GAP * row.share;
    }
}

/// 在 `x` 处绘制 `key` 一项的内容，不透明度为 `alpha`，超出 `clip` 的部分不绘制。
///
/// 工作树和分支的左侧是图标，右侧是下拉箭头。更新按钮的图标由 `draw_group` 画在按钮左端，
/// 这里只画文字，颜色随按钮的状态变化。
#[allow(clippy::too_many_arguments)]
fn draw_content(
    frame: &mut Frame<'_>,
    app: &App,
    x: f32,
    bar: Rect,
    clip: Rect,
    text: &str,
    key: StatusKey,
    alpha: f32,
) {
    if alpha <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let fade = |c: Color| c.alpha(c.a * alpha);
    let hovered = app.pointer.hover == Hover::Status(StatusItem::Update);
    let ink = match update_button(app).filter(|_| key == StatusKey::Update) {
        Some(button) => button.colors(p, hovered).1,
        None => p.text_muted,
    };
    let icon = match key {
        StatusKey::Update => UPDATE_ICON,
        _ => 0.0,
    };
    let mut x = x + icon;
    // 文字中的图标记号换成错误、警告图标，颜色与行号栏的问题圆点相同。
    let mut rest = text;
    while let Some(at) = rest.find([ERROR_MARK, WARNING_MARK]) {
        x = ui_text_small(frame, app, x, bar, &rest[..at], fade(ink), clip);
        let center = (
            x + 8.0 + MARK_INK / 2.0,
            icon_center_y(app, bar, app.fonts.ui_small),
        );
        if rest[at..].starts_with(ERROR_MARK) {
            icons::error(frame, center, fade(p.error), clip);
        } else {
            icons::warning(frame, center, fade(p.warning), clip);
        }
        x += MARK_ADVANCE;
        rest = &rest[at + ERROR_MARK.len_utf8()..];
    }
    ui_text_small(frame, app, x, bar, rest, fade(ink), clip);
}

/// 返回状态项文字 `text` 按小号界面字体绘制的宽度（逻辑像素），图标记号按 [`MARK_ADVANCE`] 计。
fn measure_marked(frame: &mut Frame<'_>, size: f32, text: &str) -> f32 {
    let is_mark = |c| c == ERROR_MARK || c == WARNING_MARK;
    let marks = text.chars().filter(|&c| is_mark(c)).count();
    let words: f32 = (text.split(is_mark))
        .map(|part| frame.measure(Font::ui(size), part))
        .sum();
    words + MARK_ADVANCE * marks as f32
}

/// 返回字数项的文字：没有选中文字时只写总字数，否则同时写选中的字数。
fn words_label(total: usize, selected: usize) -> String {
    match selected {
        0 => t!("workspace-status-words", count = total),
        n => t!(
            "workspace-status-words-selected",
            selected = n,
            count = total
        ),
    }
}

/// 返回语言服务器状态项的文字：状态文案，就绪时其后是错误、警告的图标记号和条数，没有的一项
/// 省略。
fn lsp_label(mut label: String, counts: Option<(usize, usize)>) -> String {
    use std::fmt::Write as _;
    let (errors, warnings) = counts.unwrap_or_default();
    for (mark, count) in [(ERROR_MARK, errors), (WARNING_MARK, warnings)] {
        if count > 0 {
            let _ = write!(label, "{mark}{count}");
        }
    }
    label
}

/// 状态栏上的更新按钮：按钮上显示点击会做什么，版本号、进度的细节和失败的原因在悬停提示里。
struct UpdateButton {
    /// 按钮左端的图标。
    icon: UpdateIcon,
    /// 按钮上的文字。
    label: String,
}

/// 更新按钮的图标，表示更新进行到哪一步。
#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateIcon {
    /// 找到了新版本，点击下载安装（只提醒的安装点击打开下载页）。
    Download,
    /// 正在下载，已下载的百分比。
    Progress(u8),
    /// 已经装好（Windows 上为已下载），点击重新启动。
    Restart,
    /// 下载或安装失败，点击重试。
    Retry,
}

impl UpdateButton {
    /// 返回按钮的底色和文字、图标的颜色；`hovered` 为鼠标是否在按钮上。
    ///
    /// 平时铺淡强调色，不和代码抢注意力；只有「重新启动」铺满强调色：更新要等这一步才完成。
    /// 「更新」悬停时也铺满，表示可以点；失败时铺淡的出错色（[`UPDATE_ERROR_TINT`]）。
    fn colors(&self, p: &Palette, hovered: bool) -> (Color, Color) {
        match self.icon {
            UpdateIcon::Restart => (p.accent_fill, p.text_on_accent),
            UpdateIcon::Download if hovered => (p.accent_fill, p.text_on_accent),
            UpdateIcon::Retry => {
                let (rest, hover) = UPDATE_ERROR_TINT;
                (p.error.alpha(if hovered { hover } else { rest }), p.error)
            }
            UpdateIcon::Download | UpdateIcon::Progress(_) => (p.selected, p.accent),
        }
    }

    /// 以 `center` 为中心、用 `color` 绘制按钮的图标。
    fn draw_icon(&self, frame: &mut Frame<'_>, center: (f32, f32), color: Color, clip: Rect) {
        match self.icon {
            UpdateIcon::Download => icons::download(frame, center, color, clip),
            UpdateIcon::Progress(percent) => {
                let track = color.alpha(color.a * 0.3);
                let fraction = f32::from(percent) / 100.0;
                icons::progress_ring(frame, center, fraction, color, track, clip);
            }
            UpdateIcon::Restart => icons::refresh(frame, center, color, clip),
            UpdateIcon::Retry => icons::warning(frame, center, color, clip),
        }
    }
}

/// 返回状态栏上的更新按钮；后台检查没有找到新版本时为 `None`。
///
/// 只提醒的安装（macOS 应用包等）按钮一直是「更新」，点击打开下载页。
fn update_button(app: &App) -> Option<UpdateButton> {
    use crate::winc::UpdateState;
    app.link.shared.update.borrow().as_ref()?;
    let (icon, label) = match &*app.link.shared.update_state.borrow() {
        UpdateState::Downloading(_, percent) => {
            (UpdateIcon::Progress(*percent), format!("{percent}%"))
        }
        UpdateState::Ready(_) => (
            UpdateIcon::Restart,
            t!("workspace-status-update-restart").to_owned(),
        ),
        UpdateState::InstallFailed(_) => (
            UpdateIcon::Retry,
            t!("workspace-status-update-retry").to_owned(),
        ),
        _ => (
            UpdateIcon::Download,
            t!("workspace-status-update").to_owned(),
        ),
    };
    Some(UpdateButton { icon, label })
}

/// 返回更新按钮的悬停提示：与「关于」页的更新状态相同，写明版本号、进度或失败的原因。
///
/// 找到新版本后再次检查失败时，按钮仍是「更新」，提示仍写找到的版本。
pub(in crate::view) fn update_tooltip(app: &App) -> Option<String> {
    use crate::winc::UpdateState;
    let version = app.link.shared.update.borrow().clone()?;
    let tip = match &*app.link.shared.update_state.borrow() {
        UpdateState::Downloading(..) | UpdateState::Ready(_) | UpdateState::InstallFailed(_) => {
            return Some(super::settings::update_status(app).0);
        }
        _ => t!("settings-updates-found", version = version.as_str()),
    };
    Some(tip)
}

/// 绘制状态栏，并更新路径段和右侧可点击项的命中区域（`StatusState::crumb_hits`、
/// `StatusState::hits`）。
pub(super) fn draw_status(app: &mut App, frame: &mut Frame<'_>) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let bar = app.layout.status;
    frame.surface(bar, p.frame_bg);
    // Vim 模式的命令行与查找占用整行。
    if app.vim_prompt_open() {
        draw_command_line(app, frame);
        return;
    }
    // 隐藏时只剩窗口底边的边距，没有可以点击的项。
    if !app.status_bar_shown() {
        return;
    }
    // 绘制各组时同时读取 `app`，因此过渡状态先移出，绘制结束后恢复。
    let animate = app.animate_status();
    let mut motion = std::mem::take(&mut app.status.motion);

    let doc = app.editor.active();
    // 无法显示文本的文件没有光标、编码等信息；仍在读取中的文件这些信息也尚不可用。
    // 「未提交的更改」标签下面是一个空文档，没有光标、编码和语言可说。
    let combined = app.combined_active();
    let shown = doc.filter(|d| d.shows_text() && !d.is_pending() && !combined);
    let mut right = bar.right() - 14.0;
    let mut status_hits = std::mem::take(&mut app.hits.status);
    status_hits.clear();

    let small = app.fonts.ui_small;
    let markdown_preview = doc.filter(|doc| {
        doc.preview_mode() == winc_editor::PreviewMode::Preview
            && doc.preview_kind() == Some(winc_editor::PreviewKind::Markdown)
            && doc.can_lock()
            && !combined
    });
    let lock_doc = shown.filter(|doc| doc.can_lock()).or(markdown_preview);
    let mut update_items = Vec::new();
    if let Some(button) = update_button(app) {
        update_items.push((StatusKey::Update, button.label, Some(StatusItem::Update)));
    }
    // 分支（工作树、分支名和领先落后计数）只在顶栏显示，状态栏不再绘制；顶栏的分支按钮见
    // `view::toolbar`。

    // 图片、SVG 预览：依次显示图片大小（像素）、文件大小、格式，以及 SVG 中未能绘制的特性。
    // 切换源代码与预览的按钮在标签栏右端（`Layout::preview`）。
    let mut picture_items = Vec::new();
    if let Some(picture) = doc.and_then(|d| d.picture()) {
        if !picture.missing().is_empty() {
            let features = picture.missing().join(t!("workspace-list-separator"));
            let text = t!("workspace-status-not-shown", features = features);
            picture_items.push((StatusKey::PictureMissing, text, None));
        }
        let size = format!("{} × {}", picture.width, picture.height);
        picture_items.push((StatusKey::PictureSize, size, None));
        let file = winc_preview::image::size_label(picture.file_size);
        picture_items.push((StatusKey::PictureFile, file, None));
        picture_items.push((StatusKey::PictureFormat, picture.format.to_owned(), None));
    }
    let mut pdf_items = Vec::new();
    if let Some((page, total)) = app.preview.pdf.page {
        let text = t!("preview-pdf-page", page = page + 1, total = total);
        pdf_items.push((StatusKey::PdfPage, text, None));
    }
    let mut doc_items = Vec::new();
    if let Some(doc) = shown {
        let (line, col) = doc.text().pos_to_line_col(doc.selection.head);
        let selected = doc.selection.to() - doc.selection.from();
        let language = doc.highlighter.language();
        let extra = doc.extra_selections();
        let position = if extra.is_empty() {
            let position = format!("{}:{}", line + 1, col + 1);
            // 选区跨过多行时同时显示行数。
            match (selected, doc.text().lines_spanned(doc.selection.range())) {
                (0, _) => position,
                (n, 1) => t!(
                    "workspace-status-position-selected",
                    position = position,
                    count = n
                ),
                (n, lines) => t!(
                    "workspace-status-position-lines",
                    position = position,
                    lines = lines,
                    count = n
                ),
            }
        } else {
            // 多光标：显示选区个数和一共选中的字符数。
            let count = extra.len() + 1;
            match selected + doc.extra_selected_chars() {
                0 => t!("workspace-status-selections", count = count),
                n => t!(
                    "workspace-status-selections-chars",
                    count = count,
                    chars = n
                ),
            }
        };
        let indent = indent_label(doc.indent(), doc.tab_width(app.editor.tab_width));
        // 仅供查看的标签（格式化输出）没有可修改的缩进、行尾和编码。
        let clickable = |item| doc.title.is_none().then_some(item);
        doc_items = vec![
            (StatusKey::Position, position, Some(StatusItem::Position)),
            (
                StatusKey::LineEnding,
                doc.line_ending.label().to_owned(),
                clickable(StatusItem::LineEnding),
            ),
            (
                StatusKey::Encoding,
                winc_editor::encoding::label(doc.encoding).to_owned(),
                clickable(StatusItem::Encoding),
            ),
            (StatusKey::Indent, indent, clickable(StatusItem::Indent)),
            (
                StatusKey::Language,
                language.name.to_owned(),
                clickable(StatusItem::Language),
            ),
        ];
    } else if let Some(view) = doc.and_then(|d| d.hex.as_deref()) {
        // 十六进制视图：光标所在的偏移和选中的字节数；编码一项可以切回文本。
        let range = view.selection();
        let offset = format!("0x{:X}", view.head);
        let position = match range.end - range.start {
            0 | 1 => t!("hex-status-offset", offset = offset),
            n => t!("hex-status-selected", offset = offset, count = n),
        };
        let hex = t!("editor-encoding-hex").to_owned();
        doc_items = vec![
            (StatusKey::Position, position, Some(StatusItem::Position)),
            (StatusKey::Encoding, hex, Some(StatusItem::Encoding)),
        ];
    }
    // 字数在源码和 Markdown 预览中都显示，合并差异标签没有。
    if !combined && let Some((total, selected)) = app.word_count() {
        doc_items.insert(0, (StatusKey::Words, words_label(total, selected), None));
    }
    if let Some(label) = app.lsp_status() {
        let label = lsp_label(label, app.lsp_counts());
        doc_items.push((StatusKey::Lsp, label, Some(StatusItem::Lsp)));
    }
    let flags: Vec<(&'static str, bool)> = shown
        .map(|doc| {
            [
                (doc.readonly, t!("workspace-status-readonly"), true),
                (doc.is_large(), t!("workspace-status-large-file"), false),
            ]
            .into_iter()
            .filter(|(on, ..)| *on)
            .map(|(_, text, locked)| (text, locked))
            .collect()
        })
        .unwrap_or_default();

    // 窄窗口下先收起插件项，为 Winc 自身的状态项保留空间。
    let mut builtin_reserve = CRUMB_PAD;
    if let Some((label, ..)) = super::terminal::debug_status_badge(app) {
        builtin_reserve +=
            frame.measure(Font::ui(small), &label) + super::terminal::STATUS_CHROME + 6.0;
    }
    if lock_doc.is_some() {
        builtin_reserve += LOCK_INK + ICON_GAP;
    }
    if app.maven.visible() {
        builtin_reserve += BOX_INK + ICON_GAP;
    }
    builtin_reserve += group_reserve(frame, small, &update_items);
    builtin_reserve += group_reserve(frame, small, &picture_items);
    builtin_reserve += group_reserve(frame, small, &pdf_items);
    builtin_reserve += group_reserve(frame, small, &doc_items);
    for (text, locked) in &flags {
        let icon_w = if *locked { 13.0 } else { 0.0 };
        builtin_reserve += frame.measure(Font::ui(small), text) + icon_w + 16.0 + ITEM_GAP;
    }
    let plugin_min_x = bar.x + MIN_RIGHT_X + builtin_reserve;

    // 右端内置按钮统一按 `STATUS` 表绘制（设置、终端、另一终端、Git 面板、问题、远程、
    // 提示）；Maven 是 Forge 的，排在其左，插件面板开关和插件按钮再往左。
    let button_hits = super::bar_buttons::draw_status_builtins(app, frame, bar, &mut right);
    draw_maven_button(app, frame, bar, &mut right, &mut status_hits);
    draw_plugin_panel_toggles(app, frame, bar, &mut right, plugin_min_x, &mut status_hits);
    let mut plugin_hits = std::mem::take(&mut app.hits.plugin_status);
    let changed = super::bar_buttons::draw_status_buttons(
        app,
        frame,
        bar,
        &mut right,
        STATUS_GAP,
        plugin_min_x,
        &mut plugin_hits,
    );
    // 代码插件的文字项默认紧挨着插件按钮，左对齐的排在右侧一组的开头（见下方）。
    super::bar_buttons::draw_status_texts(
        app,
        frame,
        bar,
        &mut right,
        ITEM_GAP,
        plugin_min_x,
        false,
        &mut status_hits,
    );
    draw_debug_status(app, frame, bar, &mut right, &mut status_hits);

    // 只读开关位于远程/插件按钮左侧；文档因自身的状态而只读时不显示。
    // 只看 Markdown 预览时没有文本，同一个开关也显示（包括开启「全部只读」时，便于关闭）。
    if let Some(doc) = lock_doc
        && let Some((pill, center)) =
            icon_slot_min(bar, &mut right, LOCK_INK, 1.0, bar.x + MIN_RIGHT_X)
    {
        let item = StatusItem::ReadOnly;
        let locked = doc.readonly_reason().is_some();
        let hovered = app.pointer.hover == Hover::Status(item);
        let pressed = app.overlays.menu_button == Some(MenuButton::Status(item));
        draw_button(frame, p, pill, bar, hovered || locked, pressed);
        let color = if locked || hovered {
            p.text
        } else {
            p.text_muted
        };
        icons::status_lock(frame, center, !locked, color, bar);
        status_hits.push((pill.intersect(bar), item));
    }

    // 后台检查更新找到了新版本：在终端开关左边放一个更新按钮（见 [`update_button`]）。
    draw_group(
        frame,
        app,
        &mut motion,
        animate,
        &[StatusKey::Update],
        update_items,
        1.0,
        bar,
        &mut right,
        &mut status_hits,
    );

    // 图片、SVG 预览：依次显示图片大小（像素）、文件大小、格式，以及 SVG 中未能绘制的特性。
    // 切换源代码与预览的按钮在标签栏右端（`Layout::preview`）。
    draw_group(
        frame,
        app,
        &mut motion,
        animate,
        PICTURE,
        picture_items,
        1.0,
        bar,
        &mut right,
        &mut status_hits,
    );

    // PDF 预览：视口中线所在的页和总页数。
    draw_group(
        frame,
        app,
        &mut motion,
        animate,
        PDF,
        pdf_items,
        1.0,
        bar,
        &mut right,
        &mut status_hits,
    );

    draw_group(
        frame,
        app,
        &mut motion,
        animate,
        DOCUMENT,
        doc_items,
        1.0,
        bar,
        &mut right,
        &mut status_hits,
    );

    if !flags.is_empty() {
        // 只读和大文件是需要留意的状态，用带底色的小胶囊排在右侧一组的最左边。
        for (text, locked) in flags {
            let icon_w = if locked { 13.0 } else { 0.0 };
            let w = frame.measure(Font::ui(app.fonts.ui_small), text) + icon_w + 16.0;
            let chip = Rect::new(right + 8.0 - w, bar.y + 4.0, w, bar.h - 8.0);
            frame.rounded(chip, chip.h / 2.0, p.selected_inactive);

            if locked {
                let cy = icon_center_y(app, chip, app.fonts.ui_small);
                icons::lock(frame, (chip.x + 13.0, cy), p.text_muted, bar);
            }

            let x = chip.x + 8.0 + icon_w;
            ui_text_small(frame, app, x, chip, text, p.text_muted, bar);
            right = chip.x - 10.0;
        }
    }
    let mut pill_right = right + CRUMB_PAD;
    super::bar_buttons::draw_status_texts(
        app,
        frame,
        bar,
        &mut pill_right,
        ITEM_GAP,
        bar.x + MIN_RIGHT_X,
        true,
        &mut status_hits,
    );
    right = pill_right - CRUMB_PAD;

    let left = Rect::new(bar.x, bar.y, (right - 16.0 - bar.x).max(0.0), bar.h);
    let mut x = bar.x + 14.0;
    let mut hits = std::mem::take(&mut app.hits.crumbs);
    hits.clear();

    // 远程连接（SSH / WSL / Docker）时在状态栏最左侧以胶囊完整展示主机名/IP，
    // 优先保证完整辨认，点击可管理端口转发或切换主机。
    let size = app.fonts.ui_small;
    if let Some((label, troubled)) = app.remote_status_badge() {
        let icon_w = 16.0;
        let pad_x = 8.0;
        let pill_x = bar.x + ISLAND_MARGIN;
        let max_pill_w = (left.right() - pill_x).max(0.0);
        let max_text_w = (max_pill_w - pad_x * 2.0 - icon_w).max(0.0);
        if max_text_w > 0.0 {
            let shown = ellipsize(frame, &label, size, max_text_w);
            let text_w = frame.measure(Font::ui(size), &shown);
            let pill_w = (pad_x * 2.0 + icon_w + text_w).min(max_pill_w);
            let pill = Rect::new(pill_x, bar.y + 4.0, pill_w, bar.h - 8.0);
            let item = StatusItem::Remote;
            let hovered = app.pointer.hover == Hover::Status(item);
            let pressed = app.overlays.menu_button == Some(MenuButton::Status(item));
            let ink = if troubled { p.warning } else { p.text };
            if troubled {
                let fill = p.warning.alpha(if pressed {
                    0.28
                } else if hovered {
                    0.22
                } else {
                    0.16
                });
                frame.rect_clipped(pill, RADIUS_ROW, fill, left);
            } else {
                frame.rect_clipped(pill, RADIUS_ROW, p.selected_inactive, left);
                if hovered || pressed {
                    frame.rect_clipped(pill, RADIUS_ROW, p.hover, left);
                }
            }
            let cy = icon_center_y(app, pill, size);
            icons::remote_small(frame, (pill.x + pad_x + 5.5, cy), ink, left);
            ui_text_small(frame, app, pill.x + pad_x + icon_w, pill, &shown, ink, left);
            status_hits.push((pill.intersect(left), item));
            x = pill.right() + 12.0;
        }
    }

    // 消息和 Vim 模式的状态先占位，消息最多占左侧的一半；路径和键路径排在余下的宽度内。
    let half = ((left.right() - x).max(0.0)) / 2.0;
    let vim = app.vim_status();
    let message = app.status_text().map(std::borrow::Cow::into_owned);
    let message = message.as_deref();
    let mut reserved = 0.0;
    if let Some(vim) = &vim {
        reserved += frame.measure(Font::ui(size), vim) + 16.0;
    }
    if let Some(message) = message {
        reserved += frame.measure(Font::ui(size), message).min(half);
    }

    if doc.is_some() {
        let crumbs = app.crumbs();
        let budget = (left.right() - x - 24.0 - reserved).max(0.0);
        // 工作区以外的文件只有一段完整路径，最多占左侧的一半。
        let max = if crumbs.len() == 1 {
            budget.min(half)
        } else {
            budget
        };
        let names: Vec<&str> = crumbs.iter().map(|crumb| crumb.name.as_str()).collect();
        let path = crumbs.first().is_some_and(|crumb| crumb.path.is_some());
        let shown = crumbs::fit(frame, &names, path, size, max);
        let used = crumbs::width(frame, &shown, size);

        for (at, part) in shown.iter().enumerate() {
            let (i, name) = (part.index, &part.name);
            let crumb = i.map(|i| &crumbs[i]);
            if at > 0 {
                let arrow = (
                    x + CRUMB_GAP / 2.0,
                    icon_center_y(app, bar, app.fonts.ui_small),
                );
                icons::chevron(frame, arrow, 6.5, Direction::Right, p.text_dim, left);
                x += CRUMB_GAP;
            }

            // 有路径的段可点击：悬停时铺按钮底色，其目录菜单打开时显示为按下状态。
            if let Some(i) = i.filter(|_| crumb.is_some_and(|crumb| crumb.path.is_some())) {
                let w = frame.measure(Font::ui(app.fonts.ui_small), name);
                let pill = Rect::new(x - CRUMB_PAD, bar.y + 4.0, w + 2.0 * CRUMB_PAD, bar.h - 8.0);
                let hovered = app.pointer.hover == Hover::Crumb(i);
                draw_button(
                    frame,
                    p,
                    pill,
                    left,
                    hovered,
                    app.overlays.menu_button == Some(MenuButton::Crumb(i)),
                );
                if pill.x < left.right() {
                    let visible = pill.w.min(left.right() - pill.x);
                    hits.push((Rect::new(pill.x, pill.y, visible, pill.h), i));
                }
            }

            let color = if i.is_some_and(|i| i + 1 == crumbs.len()) {
                p.text
            } else {
                p.text_muted
            };
            x = ui_text_small(frame, app, x, bar, name, color, left);
        }

        // 配置文件中光标所在的键路径：接在文件名之后，颜色较淡，放不下时从中间截短，余下的
        // 宽度不超过 `MIN_TEXT` 时不显示。
        let room = budget - used - CRUMB_GAP;
        if let Some(path) = app.key_path().filter(|_| room > MIN_TEXT) {
            let arrow = (
                x + CRUMB_GAP / 2.0,
                icon_center_y(app, bar, app.fonts.ui_small),
            );
            icons::chevron(frame, arrow, 6.5, Direction::Right, p.text_dim, left);
            x += CRUMB_GAP;
            let path = ellipsize(frame, &path, app.fonts.ui_small, room);
            x = ui_text_small(frame, app, x, bar, &path, p.text_muted, left);
        }

        x += 24.0;
    }

    // Vim 模式的状态（模式、未完成的按键）排在消息之前。
    if let Some(vim) = vim {
        x = ui_text_small(frame, app, x, bar, &vim, p.text, left) + 16.0;
    }

    // 消息放不下时从中间截短，悬停时提示全文；可用宽度不超过 `MIN_TEXT` 时不显示。
    let room = left.right() - x;
    app.hits.status_message = None;
    if let Some(message) = message
        && room > MIN_TEXT
    {
        let shown = ellipsize(frame, message, app.fonts.ui_small, room);
        let end = ui_text_small(frame, app, x, bar, &shown, p.status_message, left);
        if shown != message {
            app.hits.status_message = Some(Rect::new(x, bar.y, end - x, bar.h));
        }
    }

    app.status.motion = motion;
    app.hits.crumbs = hits;
    app.hits.status = status_hits;
    app.hits.status_buttons = button_hits;
    // 状态栏的插件按钮在绘制时才排好，排布变化时插件设置页「按钮与命令」一组随之更新。
    app.hits.plugin_status = plugin_hits;
    if changed {
        app.refresh_plugin_shown();
    }
}

/// 在状态栏所在的一行绘制 Vim 模式的命令行或查找：开头是 `:`、`/` 或 `?`，其后是输入框。
fn draw_command_line(app: &mut App, frame: &mut Frame<'_>) {
    let Some(mut field) = app.bars.goto_input.take() else {
        return;
    };
    let p = &*app.palette;
    let bar = app.layout.status;
    let title = match app.bars.prompt_kind {
        crate::app::PromptKind::VimSearch { forward: true } => "/",
        crate::app::PromptKind::VimSearch { forward: false } => "?",
        _ => ":",
    };
    let start = super::ui_text(frame, app, bar.x + 14.0, bar, title, p.text, bar) + 2.0;
    let area = Rect::new(start, bar.y, (bar.right() - 14.0 - start).max(0.0), bar.h);
    let focused = app.focus == crate::app::Focus::Prompt;
    let caret = super::fields::draw_bar_field(app, frame, area, &mut field, "", focused);
    app.bars.goto_input = Some(field);
    if caret.is_some() {
        app.ime.cursor = caret;
    }
    // 状态栏的各项没有绘制，不可点击。
    app.hits.crumbs = Vec::new();
    app.hits.status = Vec::new();
    app.hits.status_buttons.clear();
}

/// 在 `right` 左边排一个墨迹宽 `ink` 的图标按钮，`right` 左移该宽度与 [`ICON_GAP`]（乘以
/// `share`：开关模块时左边各项跟着滑动）；返回按钮底色的范围和图标的中心。
pub(super) fn icon_slot(bar: Rect, right: &mut f32, ink: f32, share: f32) -> (Rect, (f32, f32)) {
    let cx = *right - ink / 2.0;
    *right -= (ink + ICON_GAP) * share;
    let w = icons::SIDEBAR_WIDTH + 2.0 * CRUMB_PAD;
    let pill = Rect::new(cx - w / 2.0, bar.y + 4.0, w, bar.h - 8.0);
    (pill, (cx, bar.y + bar.h / 2.0))
}

/// 「最近提示」右边的 Maven 入口：工作区是 Maven 工程（或扫描失败）时才显示，
/// 点击展开/收起右侧 Maven 工具窗口。
fn draw_maven_button(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
    hits: &mut Vec<(Rect, StatusItem)>,
) {
    if !app.maven.visible() {
        return;
    }
    let p = &*app.palette;
    let item = StatusItem::Maven;
    // 与右边的终端、Git 按钮同一个墨迹宽度：图标按墨迹宽度排开，间隙才一致。
    let (pill, center) = icon_slot(bar, right, BOX_INK, 1.0);
    let hovered = app.pointer.hover == Hover::Status(item);
    // 和「最近提示」等底栏图标同一套写法：只有悬停底色，没有常驻的激活底色/激活色。
    draw_button(frame, p, pill, bar, hovered, false);
    let color = if hovered { p.text } else { p.text_muted };
    // brand 字形是实心的，比同一行的描边图标压秤：墨迹按 11 画（铃铛也是 11、终端那圈框是
    // 16），并且按墨迹居中，和铃铛、终端、齿轮落在同一条中线上。
    icons::forge::maven_ink(frame, center, 11.0, color, bar);
    hits.push((pill, item));
}

/// 同 [`icon_slot`]，但放不下（底色左界越过 `min_x`）时不排、也不移动 `right`，返回 `None`。
fn icon_slot_min(
    bar: Rect,
    right: &mut f32,
    ink: f32,
    share: f32,
    min_x: f32,
) -> Option<(Rect, (f32, f32))> {
    let cx = *right - ink / 2.0;
    let w = icons::SIDEBAR_WIDTH + 2.0 * CRUMB_PAD;
    let pill = Rect::new(cx - w / 2.0, bar.y + 4.0, w, bar.h - 8.0);
    if pill.x < min_x {
        return None;
    }
    *right -= (ink + ICON_GAP) * share;
    Some((pill, (cx, bar.y + bar.h / 2.0)))
}

/// 调试会话进行中或正在构建时，在状态栏绘制紧凑的状态胶囊；点击重新呼出调试面板。
fn draw_debug_status(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
    hits: &mut Vec<(Rect, StatusItem)>,
) {
    let Some((label, dot, tint, text_color)) = super::terminal::debug_status_badge(app) else {
        return;
    };
    let p = &*app.palette;
    let font = Font::ui(app.fonts.ui_small);
    let text_w = frame.measure(font, &label);
    let pill_w = text_w + super::terminal::STATUS_CHROME;
    let pill_h = 18.0;
    if *right - pill_w < bar.x + 120.0 {
        return;
    }
    let pill = Rect::new(
        *right - pill_w,
        bar.y + (bar.h - pill_h) / 2.0,
        pill_w,
        pill_h,
    );
    *right = pill.x - 6.0;
    let item = StatusItem::Debug;
    let hovered = app.pointer.hover == Hover::Status(item);
    let bg = if hovered { p.hover } else { tint };
    frame.rect_clipped(pill, pill_h / 2.0, bg, bar);
    let (pad, size) = (super::terminal::STATUS_PAD, super::terminal::STATUS_DOT);
    let dot_r = Rect::new(pill.x + pad, pill.y + (pill.h - size) / 2.0, size, size);
    frame.rect_clipped(dot_r, size / 2.0, dot, bar);
    let color = if hovered && text_color == p.text_muted {
        p.text
    } else {
        text_color
    };
    let x = dot_r.right() + super::terminal::STATUS_GAP;
    ui_text_small(frame, app, x, pill, &label, color, bar);
    hits.push((pill.intersect(bar), item));
}

/// 绘制状态栏上插件面板页面的开关：每个面板页面一个，从左到右按插件和页面的顺序排列。图标是
/// 页面自己的图标，页面显示在面板中时亮，否则灰。`right` 是左边剩下的右沿，画完后左移，位置
/// 记入 `hits`。
fn draw_plugin_panel_toggles(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
    min_x: f32,
    hits: &mut Vec<(Rect, StatusItem)>,
) {
    let p = &*app.palette;
    for at in (0..app.plugin_panel_page_count()).rev() {
        let Some((pill, center)) = icon_slot_min(bar, right, BOX_INK, 1.0, min_x) else {
            break;
        };
        let item = StatusItem::PluginPanel(at);
        let hovered = app.pointer.hover == Hover::Status(item);
        draw_button(frame, p, pill, bar, hovered, false);
        let lit = app.plugin_panel_page_shown(at) || hovered;
        let color = if lit { p.text } else { p.text_muted };
        app.draw_panel_page_icon(frame, at, center, color, bar);
        hits.push((pill.intersect(bar), item));
    }
}
