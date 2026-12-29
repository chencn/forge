//! 插件页面的绘制：节点按布局分块，只绘制与可视范围相交的块中的行。标签中的页面画在编辑区，
//! 侧栏页面画在侧栏标题行以下。
//!
//! 标签中的页面在进程退出后的说明页和重新启动按钮由编辑区的占位页绘制。

mod canvas;
mod code_cell;
mod controls;
mod document;
mod item_tree;
mod media;
mod rich;
mod tabs;
mod typeset;

use crate::plugin_page::FieldPaint;

use crate::app::plugins::page_images::ImageId;
use crate::app::plugins::pages::MediaSource;
use std::collections::HashMap;
use std::sync::Arc;
use winc_typeset::ImageSlot;

use winc_editor::DocumentId;
use winc_typeset::{LaidBlock, Memo};

use super::*;
use crate::app::Focus;
use crate::app::plugins::page_input::{HitKind, PageDrop, PageHit};
use crate::app::plugins::pages::{IconPixels, LinkTarget, PageField, PageState, Reveal, Tone};
use crate::plugin_page::{
    BUTTON_H, CODE_PAD_X, CODE_PAD_Y, CodeLines, LIST_GAP, LIST_MARKER_GAP, Labels, LayoutKey,
    ListItem, PROGRESS_H, PageBars, PageLayout, PageMeasure, PageRow, RowKind, TypesetJob,
    code_line, code_size, heading_line, heading_size, page_column, page_pad, text_line,
};

/// 多行输入框显示的最少和最多行数，文字折行后的行数在这个范围内时框随之长高。
const FIELD_LINES: (usize, usize) = (4, 12);
/// 多行输入框中文字到框上下边缘的距离（逻辑像素）。
const FIELD_PAD: f32 = 2.0;
/// 容器内的控件的焦点环可以超出容器绘制范围的距离（逻辑像素）。
const FOCUS_BLEED: f32 = 4.0;

/// 绘制第 `index` 个标签中的插件页面：进程启动中时提示正在启动，有内容时绘制内容。
///
/// 进程已退出的页面不在这里绘制，调用方改用占位页。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>, index: usize) {
    let area = app.layout.editor;
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let doc = app.editor.documents[index].id;
    frame.surface(area, app.palette.editor_bg);
    match app.plugin_page(doc).map(|page| &page.state) {
        Some(PageState::Starting) => draw_starting(app, frame, doc, area),
        Some(PageState::Ready(_)) => draw_ready(app, frame, doc, area),
        _ => {}
    }
}

/// 在侧栏中绘制正在显示的插件页面：进程启动中时提示正在启动，有内容时绘制内容，进程已退出时
/// 绘制原因和重新启动按钮。
pub(in crate::view) fn draw_sidebar(app: &mut App, frame: &mut Frame<'_>) {
    let area = app.sidebar_page_area();
    let Some(doc) = app.shown_sidebar_page() else {
        return;
    };
    draw_panel(app, frame, doc, area);
}

/// 绘制编辑区右边的面板：卡片底色，以及正在显示的插件页面。
pub(in crate::view) fn draw_plugin_panel(app: &mut App, frame: &mut Frame<'_>) {
    let card = app.layout.plugin_panel;
    if card.w <= 0.0 || card.h <= 0.0 {
        return;
    }
    frame.surface(card, app.palette.editor_bg);
    let area = app.panel_page_area();
    if let Some(doc) = app.shown_panel_page() {
        draw_panel(app, frame, doc, area);
    }
}

/// 预览、侧栏和面板共用页面布局和进程状态。
pub(in crate::view) fn draw_panel(
    app: &mut App,
    frame: &mut Frame<'_>,
    doc: DocumentId,
    area: Rect,
) {
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let shown = match app.plugin_page(doc).map(|page| &page.state) {
        Some(PageState::Starting) => Err(None),
        Some(PageState::Failed(message)) => Err(Some(message.clone())),
        Some(PageState::Ready(_)) => Ok(()),
        None => return,
    };
    match shown {
        Ok(()) => draw_ready(app, frame, doc, area),
        Err(None) => draw_starting(app, frame, doc, area),
        Err(Some(message)) => draw_failed(app, frame, doc, message, area),
    }
}

/// 同一失败说明在不同宽度的窗格间复用，原文或显示参数改变时重新截短。
pub(super) fn failure_label(
    app: &mut App,
    frame: &mut Frame<'_>,
    doc: DocumentId,
    message: Arc<str>,
    width: f32,
) -> Arc<str> {
    let size = app.fonts.ui;
    let key = [width, size, frame.scale()];
    let Some(page) = app.plugin_page_mut(doc) else {
        return message;
    };
    let cache = page.view.failure.get_or_insert_with(Default::default);
    if !Arc::ptr_eq(&cache.message, &message) {
        cache.message = message.clone();
        cache.labels.clear();
    }
    if let Some((_, label)) = cache.labels.iter().find(|(k, _)| *k == key) {
        return label.clone();
    }
    let label = match ellipsize(frame, &message, size, width) {
        Cow::Borrowed(_) => message,
        Cow::Owned(s) => Arc::from(s),
    };
    if cache.labels.len() == 8 {
        cache.labels.remove(0);
    }
    cache.labels.push((key, label.clone()));
    label
}

/// 在 `area` 中绘制进程已退出的侧栏页面 `doc`：淡色的原因 `message` 和重新启动按钮。
fn draw_failed(
    app: &mut App,
    frame: &mut Frame<'_>,
    doc: DocumentId,
    message: Arc<str>,
    area: Rect,
) {
    let panel = app.plugin_page(doc).is_some_and(|p| p.panel);
    let (left, width) = page_column(area, false, panel);
    let (pad_top, _) = app.plugin_page(doc).map_or((0.0, 0.0), page_pad);
    let message = failure_label(app, frame, doc, message, width);
    let row = Rect::new(left, area.y + pad_top, width, 20.0);
    ui_text(
        frame,
        app,
        left,
        row,
        &message,
        app.palette.text_muted,
        area,
    );
    let label = t!("editor-page-restart");
    let w = (frame.measure(Font::ui(app.fonts.ui), label) + 2.0 * DIALOG_BUTTON_PAD).min(width);
    let rect = Rect::new(left, row.bottom() + 8.0, w, BUTTON_H);
    let hovered = app.pointer.hover == Hover::PluginPage(app.hits.plugin_page.len());
    draw_action_button(app, frame, rect, label, ButtonRole::Normal, true, hovered);
    static RESTART: std::sync::LazyLock<Arc<str>> = std::sync::LazyLock::new(|| Arc::from(""));
    push_hit(
        app,
        (rect, area),
        doc,
        Arc::clone(&RESTART),
        HitKind::Button,
    );
}

/// 在页面中央绘制启动说明，按窗格宽度复用截短结果。
fn draw_starting(app: &mut App, frame: &mut Frame<'_>, doc: DocumentId, area: Rect) {
    let Some(page) = app.plugin_page(doc) else {
        return;
    };
    let locale = winc_i18n::locale().index();
    let name = app.plugin_name_ref(&page.plugin);
    let message = if let Some((lang, old, label)) = &page.view.starting
        && *lang == locale
        && name == old
    {
        label.clone()
    } else {
        let label: Arc<str> = t!("editor-page-starting", name = name).into();
        let entry = (locale, name.to_owned(), label.clone());
        if let Some(page) = app.plugin_page_mut(doc) {
            page.view.starting = Some(entry);
        }
        label
    };
    let message = failure_label(app, frame, doc, message, (area.w - 48.).max(0.));
    let w = frame.measure(Font::ui(app.fonts.ui), &message);
    let row = Rect::new(
        area.x,
        (area.y + (area.h - 20.0) / 2.0).round(),
        area.w,
        20.0,
    );
    let x = (area.x + (area.w - w) / 2.0).round();
    ui_text(frame, app, x, row, &message, app.palette.text_muted, area);
}

/// 记下本帧页面 `doc` 上一个命中范围 `rect`（裁剪到 `area`）。
fn push_hit(
    app: &mut App,
    (rect, area): (Rect, Rect),
    doc: DocumentId,
    id: Arc<str>,
    kind: HitKind,
) {
    let hit = PageHit {
        stamp: app.page_hit_stamp(doc),
        doc,
        id,
        url: None,
        kind,
        tip: None,
    };
    app.hits.plugin_page.push((rect.intersect(area), hit));
}

/// 记下本帧页面 `doc` 上接收放下的文件的节点 `id` 的可见范围 `rect`（裁剪到 `area`）。
fn push_drop(app: &mut App, (rect, area): (Rect, Rect), doc: DocumentId, id: Arc<str>) {
    let stamp = app.page_hit_stamp(doc);
    let rect = rect.intersect(area);
    if rect.w > 0.0 && rect.h > 0.0 {
        let drop = PageDrop {
            doc,
            stamp,
            id,
            rect,
        };
        app.hits.page_drops.push(drop);
    }
}

/// 指针是否停在页面可点击容器的可见范围 `rect` 内。容器内的控件命中时也算在容器上。
fn region_hovered(app: &App, rect: Rect) -> bool {
    let (x, y) = app.mouse_position();
    matches!(app.pointer.hover, Hover::PluginPage(_)) && rect.contains(x, y)
}

/// 排版时量取文字和多行输入框：输入框已从页面中取出，折好的行留给绘制使用。
struct Measurer<'a, 'f> {
    app: &'a App,
    doc: DocumentId,
    images: HashMap<ImageId, MediaSource>,
    frame: &'a mut Frame<'f>,
    inputs: &'a mut [crate::app::plugins::pages::Slot],
    /// 键盘输入所在的输入框。
    typing: Option<&'a str>,
    reveal: Option<Arc<str>>,
    resident: &'a mut Vec<Arc<str>>,
    room: &'a mut usize,
    background: bool,
    /// 页面的底色。
    base: Color,
    /// 各输入框的绘制缓存。
    wraps: &'a mut HashMap<String, FieldPaint>,
}

impl PageMeasure for Measurer<'_, '_> {
    fn text(&mut self, font: Font, text: &str) -> f32 {
        self.frame.measure(font, text)
    }

    fn field(&mut self, id: &str, width: f32) -> f32 {
        let room = (width - 2.0 * DIALOG_FIELD_INSET).max(1.0);
        let Some(cache) = self.wraps.get_mut(id) else {
            return 0.0;
        };
        let Some(input) = self.inputs.get_mut(cache.index) else {
            return 0.0;
        };
        let focused = self.typing == Some(id);
        if (focused || self.reveal.as_deref() == Some(id))
            && cache.reserve(input, &self.app.ime.field_preedit, self.room)
        {
            if self.resident.iter().all(|v| &**v != id) {
                self.resident.push(Arc::from(id));
            }
            let height = cache.with_view(input, self.background, |cache, input| {
                cache.measure(self.app, self.frame, room, input, focused, Some(true))
            });
            *self.room = self.room.saturating_sub(cache.bytes());
            return height;
        }
        cache.measure(self.app, self.frame, room, input, false, None)
    }

    fn asset(&self, name: &str) -> Option<u64> {
        self.app.page_asset(self.doc, name).map(|blob| blob.hash)
    }

    fn image(&mut self, source: &MediaSource) -> (Option<(f32, f32)>, bool) {
        let Some(path) = self.app.page_image_id(self.doc, source) else {
            return (None, false);
        };
        let slot = self.app.page_image_size_slot(self.doc, path);
        self.images.insert(path, source.clone());
        match slot {
            Some(ImageSlot::Ready {
                width,
                height,
                density,
                ..
            }) => {
                let d = (*density).max(1) as f32;
                (
                    Some(((*width as f32 / d).max(1.0), (*height as f32 / d).max(1.0))),
                    false,
                )
            }
            Some(ImageSlot::Failed) => (None, true),
            _ => (None, false),
        }
    }

    fn take_images(&mut self) -> HashMap<ImageId, MediaSource> {
        std::mem::take(&mut self.images)
    }

    fn typeset(&mut self, job: &TypesetJob<'_>, memo: &mut Memo) -> Vec<LaidBlock> {
        typeset::lay(self, job, memo)
    }
}

/// 绘制各行时共用的状态。
struct RowPaint {
    doc: DocumentId,
    stamp: (u64, u64, u64, u32),
    controls: crate::app::plugins::pages::controls::Controls,
    labels: Labels,
    readouts: HashMap<Arc<str>, (crate::app::plugins::pages::controls::Thumbs, String)>,
    /// 正文列的左边。
    left: f32,
    /// 绘制范围。
    area: Rect,
    /// 焦点环的绘制范围：容器的绘制范围在内容未被滚走的几侧向外扩出 [`FOCUS_BLEED`]，
    /// 使贴着容器边缘的控件的焦点环完整。
    ring: Rect,
    /// 焦点所在节点的焦点键。
    focus: Option<String>,
    /// 是否绘制焦点环，见 [`App::page_shows_focus`]。
    keyboard: bool,
    /// 键盘输入所在的输入框。
    typing: Option<String>,
    /// 输入框与绘制缓存。
    inputs: Vec<crate::app::plugins::pages::Slot>,
    wraps: HashMap<String, FieldPaint>,
    resident: Vec<Arc<str>>,
    room: usize,
    /// 绘制到焦点所在的输入框前，其他行不能使用这部分空间。
    editing_room: usize,
    background: bool,
    /// 页面的底色。
    base: Color,
    /// 当前是否正绘制在卡片容器内：其中的多行输入框直接融入卡片，不再重复画内层边框。
    in_card: bool,
    /// 页面是否停靠在侧栏、面板等处。这样的页面中，占满正文列的树形列表铺到页面两侧。
    docked: bool,
    bars: PageBars,
    selecting: bool,
    mark: Option<std::ops::Range<usize>>,
    save_offsets: bool,
    /// 比正文列宽的表格的横向滚动位置。
    hscroll: HashMap<(u64, u16), f32>,
    /// 排好的内容中看得见的项，每个排好的内容借用一次。
    shown: Vec<u32>,
    /// 本帧延迟到最顶层绘制的悬浮弹层（容器行、锚点纵坐标、所属块的图片映射）。
    floats: Vec<(PageRow, f32, HashMap<ImageId, MediaSource>)>,
    /// 当前是否正在绘制悬浮弹层内容。
    drawing_float: bool,
}

/// 同一布局的字号固定，截短后保留结果，避免滚动时重复分割字素。
fn clipped<'a>(
    labels: &'a mut Labels,
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    width: f32,
) -> &'a str {
    clipped_with(labels, frame, text, (size, width), false)
}

/// 与 [`clipped`] 相同，`end` 为真时从末尾截短，否则从中间截短。同一种截法的字号须相同。
fn clipped_with<'a>(
    labels: &'a mut Labels,
    frame: &mut Frame<'_>,
    text: &'a str,
    (size, width): (f32, f32),
    end: bool,
) -> &'a str {
    if text.is_empty() || frame.measure(Font::ui(size), text) <= width {
        return text;
    }
    let at_width = labels.entry((width.to_bits(), end)).or_default();
    if !at_width.contains_key(text) {
        let short = match end {
            true => truncate_end(frame, text, size, width),
            false => ellipsize(frame, text, size, width),
        };
        at_width.insert(text.to_owned(), short.into_owned());
    }
    &at_width[text]
}

impl RowPaint {
    fn highlight(
        &self,
        frame: &mut Frame<'_>,
        (font, text, start): (Font, &str, usize),
        band: Rect,
        clip: Rect,
        color: Color,
    ) {
        let Some(range) = &self.mark else { return };
        if text.is_empty() && range.contains(&start) {
            let blank = Rect::new(band.x, band.y, font.size * 0.5, band.h);
            frame.rect(blank.intersect(clip), color);
            return;
        }
        let a = range.start.saturating_sub(start);
        let b = range.end.saturating_sub(start).min(text.len());
        if a >= b {
            return;
        }
        let dir = cpui_render::Direction::of(text);
        let left = frame.caret_x(font, text, dir, a);
        let right = frame.caret_x(font, text, dir, b);
        let rect = Rect::new(
            band.x + left.min(right),
            band.y,
            (right - left).abs(),
            band.h,
        );
        frame.rect(rect.intersect(clip), color);
    }

    /// 显示焦点环的节点的焦点键，不绘制焦点环时为 `None`。
    fn ring_key(&self) -> Option<&str> {
        self.focus.as_deref().filter(|_| self.keyboard)
    }

    /// 焦点键为 `key` 的节点是否显示焦点。
    fn focused(&self, key: &str) -> bool {
        self.ring_key() == Some(key)
    }

    /// 表格 `key` 的横向滚动位置，限制在 `0..=max` 内。
    fn scrolled(&self, key: (u64, u16), max: f32) -> f32 {
        self.hscroll
            .get(&key)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max)
    }
}

/// 在 `area` 中绘制插件发来的内容，内容比 `area` 高时按页面的滚动位置绘制。
fn draw_ready(app: &mut App, frame: &mut Frame<'_>, doc: DocumentId, area: Rect) {
    let size = app.fonts.ui;
    let font = [size, app.metrics.ui.cap_height];
    let typing = app.focus == Focus::PageField && app.keyboard_page() == Some(doc);
    let focused = app.focus == app.page_home_focus(doc);
    let (pane, background) = app.page_layout_target(doc);
    let primary = background.is_none()
        || !app
            .editor
            .panes
            .others
            .iter()
            .any(|p| p.active == Some(doc));
    let mut cached = app.preview.pages.take(doc, background);
    let priority = typing
        || app
            .plugin_page(doc)
            .is_some_and(|page| page.view.reveal.is_some());
    let (mut room, reserve) = app.preview.pages.field_room(cached.as_mut(), priority);
    let Some(page) = app.plugin_page_mut(doc) else {
        return;
    };
    let PageState::Ready(tree) = &page.state else {
        return;
    };
    let (tree, sidebar) = (Arc::clone(tree), page.sidebar || page.section);
    let docked = page.docked();
    let (left, width) = page_column(area, tree.wide, page.panel);
    let (pad_top, pad_bottom) = page_pad(page);
    let mut bars = cached
        .as_mut()
        .map(|old| std::mem::take(&mut old.bars))
        .unwrap_or_default();
    let selecting = page
        .view
        .selection
        .as_ref()
        .is_some_and(|s| !s.range().is_empty());
    let mut view = std::mem::take(&mut page.view);
    if !page.controls.patches.is_empty() || !view.picks.is_empty() {
        view.sync_picks(&page.controls.patches);
    }
    let fold_animating = view.sync_folds(&tree);
    let previous_scroll = page.scroll;
    let mut focus = focused.then(|| page.focus.take()).flatten();
    let mut typing = typing.then(|| page.focus.take()).flatten();
    let mut inputs = std::mem::take(&mut page.inputs);
    bars.begin(app);
    let hscroll = std::mem::take(&mut view.hscroll);
    let mut wraps = cached
        .as_mut()
        .map(|old| std::mem::take(&mut old.wraps))
        .unwrap_or_default();
    if cached
        .as_ref()
        .is_none_or(|old| old.key.revision != tree.revision)
    {
        for (index, input) in inputs.iter().enumerate() {
            wraps.entry(input.id.clone()).or_default().index = index;
        }
        wraps.retain(|id, cache| inputs.get(cache.index).is_some_and(|input| input.id == *id));
    }
    let mut resident = cached
        .as_mut()
        .map(|l| std::mem::take(&mut l.resident))
        .unwrap_or_default();
    let base = match sidebar {
        true => app.palette.sidebar_bg,
        false => app.palette.editor_bg,
    };
    let key = LayoutKey {
        revision: tree.revision,
        view: view.revision,
        width,
        font,
        theme: winc_typeset::memo_key(|hasher| {
            use std::hash::Hash;
            (
                typeset::theme_key(&app.palette, base),
                frame.scale().to_bits(),
                app.metrics.cell.to_bits(),
            )
                .hash(hasher);
        }),
        images: app.page_assets_revision(doc),
        height: (tree.roots.iter())
            .any(|node| {
                matches!(
                    node.kind,
                    crate::app::plugins::pages::NodeKind::Box { grow: true, .. }
                )
            })
            .then(|| (area.h - pad_top - pad_bottom).max(0.0)),
    };
    // 图片的内容只随节点、图片库和配色变化，切回被缓存的标签且位置记录已被释放时也重新登记。
    let needs_places =
        !app.has_page_image_places(doc) && tree.roots.iter().any(|node| node.has_images());
    if needs_places
        || cached.as_ref().is_none_or(|old| {
            (old.key.revision, old.key.images, old.key.theme)
                != (key.revision, key.images, key.theme)
        })
    {
        app.track_page_images(doc, &tree);
    }
    let mut measure = Measurer {
        doc,
        images: HashMap::new(),
        app,
        frame,
        inputs: &mut inputs,
        typing: typing.as_deref(),
        reveal: view.reveal.as_deref().map(Arc::from),
        resident: &mut resident,
        room: &mut room,
        background: background.is_some(),
        base,
        wraps: &mut wraps,
    };
    // 多行输入框的高度随文字变化，按排版时的宽度核对。代码框沿用未失效的折行。
    if let Some(old) = &mut cached {
        old.refresh_assets(key.images, &measure);
    }
    let mut unchanged = true;
    let mut previous = None;
    if let Some(old) = &mut cached
        && old.key == key
    {
        previous = old.typing.take();
        if old.edit != view.edit.0 && old.edit + 1 != view.edit.0 {
            unchanged = false;
        }
        if old.edit != view.edit.0
            || previous.as_deref() != typing.as_deref()
            || view.reveal.is_some()
        {
            let edited = (old.edit != view.edit.0)
                .then_some(view.edit.1.as_deref())
                .flatten();
            for id in [
                previous.as_deref(),
                edited,
                typing.as_deref(),
                view.reveal.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if let Some((_, room, _, _, _, h)) = measure.wraps.get(id).and_then(|c| c.measured)
                {
                    unchanged &= measure.field(id, room + 2.0 * DIALOG_FIELD_INSET) == h;
                }
            }
        }
    }
    let mut rebuilt = false;
    let mut layout = match cached {
        Some(layout) if !layout.pending && layout.key == key && (unchanged || layout.too_large) => {
            layout
        }
        old => {
            rebuilt = true;
            if primary
                && let Some(old) = &old
                && (old.key.revision != key.revision
                    || old.key.images != key.images
                    || old.key == key)
                && !app.page_scrolling(&view)
            {
                old.remember(
                    &mut view,
                    previous_scroll,
                    typing.as_deref().or(focus.as_deref()),
                );
            }
            let mut layout = PageLayout::new(doc, (&tree, &view), key, old, &mut measure);
            if inputs.is_empty() {
                app.preview.pages.share_geometry(&mut layout);
            }
            layout
        }
    };
    if layout.pending || fold_animating {
        app.request_redraw();
    }
    layout.pane = pane;
    layout.background = background;
    layout.edit = view.edit.0;
    if background.is_none()
        && let Some(Reveal::Field(id, _)) = &view.reveal
        && (layout.placed(&tree, id) || !layout.pending)
        && !wraps.get(id).is_some_and(FieldPaint::wrapping)
    {
        let placed = layout.placed(&tree, id);
        let Some(page) = app.plugin_page_mut(doc) else {
            return;
        };
        page.view = view;
        page.inputs = inputs;
        if let Some(saved) = focus.take().or(typing.take()) {
            page.focus = Some(saved);
        }
        if placed {
            app.apply_page_focus(doc);
        } else {
            page.view.reveal = None;
        }
        let editing = app.focus == Focus::PageField && app.keyboard_page() == Some(doc);
        let Some(page) = app.plugin_page_mut(doc) else {
            return;
        };
        inputs = std::mem::take(&mut page.inputs);
        view = std::mem::take(&mut page.view);
        if editing {
            typing = page.focus.take();
        } else if focused {
            focus = page.focus.take();
        }
    }
    layout.typing = if previous.as_deref() == typing.as_deref() {
        previous
    } else {
        typing.as_deref().map(Arc::from)
    };
    app.page_image_layout(&layout, rebuilt);
    layout.max_scroll = (layout.display_height() + pad_top + pad_bottom - area.h).max(0.0);
    if key.height.is_some() && layout.max_scroll < 0.01 {
        layout.max_scroll = 0.0;
    }
    layout.viewport = (area.h, pad_top);
    if rebuilt && !view.anchors.is_empty() && app.page_scrolling(&view) {
        view.anchors.clear();
    }
    let mut controls = Default::default();
    let scroll = match app.plugin_page_mut(doc) {
        Some(page) => {
            page.view = view;
            if primary {
                if rebuilt && !layout.pending && !page.view.anchors.is_empty() {
                    layout.restore(page);
                }
                let mut followed = None;
                if let Some(id) = typing.as_deref()
                    && let Some(cache) = wraps.get_mut(id)
                    && let Some(input) = inputs.get(cache.index)
                    && input.field.is_multiline()
                    && layout.placed(&tree, id)
                {
                    let field = &input.field;
                    let stamp = (input.revision, field.caret(), field.caret_upstream());
                    if field.caret() <= cache.lines.as_ref().map_or(0, |lines| lines.wrap.end)
                        && cache.follow.replace(stamp) != Some(stamp)
                    {
                        followed = Some(id);
                    }
                }
                let target = match &page.view.reveal {
                    Some(Reveal::Node(id))
                        if (!layout.pending || layout.placed(&tree, id))
                            && !wraps.get(id).is_some_and(FieldPaint::wrapping) =>
                    {
                        page.view.reveal.take()
                    }
                    _ => None,
                };
                if let Some(id) = target.as_deref().or(followed) {
                    let caret = wraps
                        .get(id)
                        .and_then(|cache| cache.reveal_caret(inputs.get_mut(cache.index)?));
                    page.view.anchors.clear();
                    layout.reveal(page, id, caret, (area.h, pad_top, pad_bottom));
                }
            }
            controls = std::mem::take(&mut page.controls);
            let scroll = page.scroll.clamp(0.0, layout.max_scroll);
            if primary && !layout.pending {
                page.scroll = scroll;
            }
            scroll
        }
        None => 0.0,
    };
    if primary && !layout.pending {
        app.page_scroll_state(doc, layout.max_scroll - scroll <= area.h, &mut bars);
    }
    let thumb = bars.show(app, None, area, area, scroll, layout.max_scroll);
    // 滚动位置取整到物理像素，触控板的小数位移不使文字逐帧模糊。
    let scroll = (scroll * frame.scale()).round() / frame.scale();
    let top = area.y + pad_top - scroll;
    layout.placement = (left, area.y + pad_top, frame.scale());
    let editing_room = typing.as_ref().map_or(0, |_| room.min(reserve));
    let mut paint = RowPaint {
        selecting,
        mark: None,
        doc,
        stamp: app.page_hit_stamp(doc),
        bars,
        save_offsets: primary && !layout.pending,
        controls,
        labels: std::mem::take(&mut layout.labels),
        readouts: std::mem::take(&mut layout.readouts),
        left,
        area,
        ring: area,
        focus,
        keyboard: background.is_none() && app.page_shows_focus(doc),
        typing,
        inputs,
        wraps,
        resident,
        room: room - editing_room,
        editing_room,
        background: background.is_some(),
        base,
        in_card: false,
        docked,
        hscroll,
        shown: std::mem::take(&mut layout.shown),
        floats: Vec::new(),
        drawing_float: false,
    };
    if layout.too_large {
        ui_text(
            frame,
            app,
            area.x + 8.,
            area,
            t!("plugin-layout-limit"),
            app.palette.error,
            area,
        );
    }
    let blocks = layout.display_blocks();
    let first = blocks.partition_point(|block| top + block.y + block.laid.h <= area.y);
    for block in &blocks[first..] {
        let y = top + block.y;
        if y >= area.bottom() {
            break;
        }
        block.laid.visible(area.y - y, area.bottom() - y, |row| {
            draw_row(app, frame, &mut paint, row, y + row.y, &block.laid.images);
        });
    }
    if let Some((thumb, look)) = thumb {
        draw_thumb(frame, &app.palette, thumb, look);
    }
    let floats = std::mem::take(&mut paint.floats);
    if !floats.is_empty() {
        paint.drawing_float = true;
        for (mut float_row, anchor_y, float_images) in floats {
            let max_h = (area.h - 12.0).max(1.0);
            let avail_h = (anchor_y - area.y - 12.0).clamp(1.0, max_h);
            let pop_h = float_row.h.min(avail_h);
            let pop_y = (anchor_y - pop_h - 6.0).max(area.y + 6.0);
            float_row.h = pop_h;
            let pop_rect = Rect::new(paint.left + float_row.x, pop_y, float_row.w, pop_h);
            let hit_start = app.hits.plugin_page.len();
            draw_card(
                frame,
                &app.palette,
                pop_rect,
                RADIUS_POPUP,
                app.palette.popup_bg,
            );
            let saved_base = paint.base;
            let saved_area = paint.area;
            let saved_ring = paint.ring;
            paint.base = app.palette.popup_bg;
            paint.area = area;
            paint.ring = area;
            draw_row(app, frame, &mut paint, &float_row, pop_y, &float_images);
            paint.base = saved_base;
            paint.area = saved_area;
            paint.ring = saved_ring;
            let hit_end = app.hits.plugin_page.len();
            app.hits
                .page_popovers
                .push((pop_rect.intersect(area), hit_start..hit_end));
        }
        paint.drawing_float = false;
    }
    paint.bars.finish();
    layout.bars = paint.bars;
    layout.resident = paint.resident;
    if let Some(page) = app.plugin_page_mut(doc) {
        page.controls = paint.controls;
        page.inputs = paint.inputs;
        page.view.hscroll = paint.hscroll;
        if let Some(focus) = paint.focus.or(paint.typing) {
            page.focus = Some(focus);
        }
    }
    layout.labels = paint.labels;
    layout.readouts = paint.readouts;
    layout.wraps = paint.wraps;
    layout.shown = paint.shown;
    if rebuilt && !layout.pending && background.is_none() {
        typeset::prune(app, doc, &layout);
    }
    app.preview.pages.put(layout);
}

/// 在 `place` 返回的中心坐标处按 16×16 逻辑像素居中绘制着色后的插件图标。图标正在后台绘制时只调用
/// `place`，图标的位置留空。无法绘制时不调用 `place` 并返回 `false`。
pub(super) fn draw_coloured_icon(
    app: &App,
    frame: &mut Frame<'_>,
    icon: &crate::app::plugins::pages::ButtonImage,
    ink: Color,
    clip: Rect,
    place: impl FnOnce(&mut Frame<'_>) -> (f32, f32),
) -> bool {
    let edge = (16.0 * frame.scale()).round().max(1.0) as u32;
    let pixels = icon.coloured(app, edge, ink);
    if matches!(pixels, IconPixels::Failed) {
        return false;
    }
    let (cx, cy) = place(frame);
    let IconPixels::Ready(pixels) = pixels else {
        return true;
    };
    let scale = 16.0 / pixels.width.max(pixels.height).max(1) as f32;
    let (w, h) = (pixels.width as f32 * scale, pixels.height as f32 * scale);
    let dest = Rect::new(cx - w / 2.0, cy - h / 2.0, w, h);
    frame.pixels_scaled(dest, pixels.width, pixels.height, &pixels.rgba, clip);
    true
}

/// 绘制上沿在 `y` 处的一行 `row`。
fn draw_row(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    row: &PageRow,
    y: f32,
    images: &HashMap<ImageId, MediaSource>,
) {
    let (size, area, doc) = (app.fonts.ui, paint.area, paint.doc);
    let (x, color) = (paint.left + row.x, app.palette.text);
    let rect = Rect::new(x, y, row.w, row.h);
    // 横排的容器中各行并排，文字裁剪到自己的宽度，两侧留出字形伸出的余量。
    let clip = Rect::new(x - 2.0, area.y, row.w + 4.0, area.h).intersect(area);
    if paint.selecting {
        paint.mark = app.plugin_page(doc).and_then(|page| row.selected(page));
    }
    match &row.kind {
        RowKind::DocumentView(id, spec) => document::draw(app, frame, paint, id, spec, rect),
        RowKind::Canvas(id, spec) => canvas::draw(app, frame, paint, id, spec, rect),
        RowKind::Activation(id) => {
            if paint.focused(id) {
                let ring = rect.inset(-2.0, -2.0);
                super::dialog::focus_outline(
                    frame,
                    ring,
                    RADIUS_ROW + 2.0,
                    app.palette.accent,
                    paint.ring,
                );
            }
        }
        RowKind::Container {
            end,
            card,
            surface,
            rail,
            float_above,
            reveal,
            key,
            pad,
            backdrop,
            content,
            click,
            drop,
            selected,
            hover_reveal,
            full,
            ..
        } => {
            if *float_above && !paint.drawing_float {
                paint.floats.push((row.clone(), y, images.clone()));
                return;
            }
            if *hover_reveal {
                let shown = region_hovered(app, rect.intersect(area))
                    || paint
                        .ring_key()
                        .is_some_and(|key| container_has_focus(&content.rows, key));
                if !shown {
                    push_hit(app, (rect, area), doc, empty_id(), HitKind::Inert);
                    return;
                }
            }
            let base = paint.base;
            let outer_card = paint.in_card;
            if *float_above {
                // 悬浮弹层的卡片阴影和底色已在外层通过 draw_card 绘制。
            } else if let Some(selected) = card {
                let p = &app.palette;
                paint.base = base.mix(p.text, if p.dark { 0.05 } else { 0.035 });
                let typing_inside = paint
                    .typing
                    .as_deref()
                    .filter(|key| {
                        paint
                            .wraps
                            .get(*key)
                            .and_then(|c| paint.inputs.get(c.index))
                            .is_some_and(|input| input.field.is_multiline())
                    })
                    .is_some_and(|key| card_has_typing(&content.rows, key));
                let border = if *selected || typing_inside {
                    p.accent
                } else {
                    p.popup_border
                };
                frame.rect_clipped(rect, 8.0, paint.base, area);
                frame.stroke_rounded(
                    rect.inset(0.5, 0.5),
                    7.5,
                    cpui_render::StrokeStyle::new(1.0),
                    border,
                    area,
                );
                paint.in_card = true;
            } else if *surface {
                let p = &app.palette;
                paint.base = base.mix(p.text, if p.dark { 0.05 } else { 0.038 });
                frame.rect_clipped(rect, 8.0, paint.base, area);
            } else if *rail {
                let line = Rect::new(rect.x + 16.0, rect.y + 2.0, 1.0, (rect.h - 4.0).max(0.0));
                frame.rect(line.intersect(area), app.palette.separator);
            }
            let radius = if card.is_some() || *surface {
                8.0
            } else {
                RADIUS_ROW
            };
            if *selected {
                frame.rect_clipped(rect, radius, app.palette.selected, area);
                paint.base = super::workspace::panel::over(paint.base, app.palette.selected);
            }
            if click.is_some() && region_hovered(app, rect.intersect(area)) {
                frame.rect_clipped(rect, radius, app.palette.hover, area);
                paint.base = super::workspace::panel::over(paint.base, app.palette.hover);
            }
            if let Some((source, (w, h))) = backdrop {
                let picture = Rect::new(
                    rect.x + (rect.w - w) / 2.0,
                    rect.y + (rect.h - h) / 2.0,
                    *w,
                    *h,
                );
                media::pixels(
                    app,
                    frame,
                    (doc, source),
                    picture,
                    rect.intersect(area),
                    true,
                );
            }
            let mut track = rect.inset(0.0, *pad);
            // 树形列表铺到页面两侧，所在容器的裁剪范围和滚动条随之放宽。
            if *full && paint.docked {
                (track.x, track.w) = (area.x, area.w);
            }
            let max = (content.h - track.h).max(0.0);
            let offset = key
                .as_ref()
                .and_then(|key| {
                    let offsets = &mut app.plugin_page_mut(doc)?.view.offsets;
                    let saved = offsets.get_mut(key)?;
                    let offset = saved.clamp(0.0, max);
                    if paint.save_offsets {
                        if *end && offset == max {
                            offsets.remove(key);
                        } else {
                            *saved = offset;
                        }
                    }
                    Some(offset)
                })
                .unwrap_or(if *end { max } else { 0.0 });
            let top = track.y - (offset * frame.scale()).round() / frame.scale();
            let clip = track.intersect(area);
            let animating = *reveal < 1.0;
            // 内容在起点或终点时，该侧之外没有被滚走的行，可以让焦点环向外多画一圈。
            let (above, below) = (offset <= 0.0, offset >= max);
            let bleed = |on: bool| if on { FOCUS_BLEED } else { 0.0 };
            let ring = if animating {
                rect.intersect(area)
            } else {
                Rect::new(
                    clip.x - FOCUS_BLEED,
                    clip.y - bleed(above),
                    clip.w + 2.0 * FOCUS_BLEED,
                    clip.h + bleed(above) + bleed(below),
                )
                .intersect(paint.ring)
            };
            let outer = std::mem::replace(&mut paint.ring, ring);
            paint.area = clip;
            let draw_children = |app: &mut App, frame: &mut Frame<'_>, paint: &mut RowPaint| {
                content.visible(clip.y - top, clip.bottom() - top, |child| {
                    draw_row(app, frame, paint, child, top + child.y, images);
                });
                if let Some(key) = key
                    && let Some((thumb, look)) =
                        paint
                            .bars
                            .show(app, Some((key, *end)), track, clip, offset, max)
                {
                    draw_thumb(frame, &app.palette, thumb, look);
                }
            };
            frame.within(ring, |frame| {
                if animating {
                    let opacity = (0.35 + 0.65 * *reveal).clamp(0.0, 1.0);
                    frame.with_opacity(opacity, |frame| draw_children(app, frame, paint));
                } else {
                    draw_children(app, frame, paint);
                }
            });
            paint.area = area;
            paint.ring = outer;
            paint.base = base;
            paint.in_card = outer_card;
            if let Some(id) = click {
                push_hit(app, (rect, area), doc, Arc::clone(id), HitKind::Region);
            } else if *hover_reveal {
                push_hit(app, (rect, area), doc, empty_id(), HitKind::Inert);
            }
            if let Some(id) = drop {
                push_drop(app, (rect, area), doc, Arc::clone(id));
            }
        }
        RowKind::Heading(lines) => {
            let font = Font::ui(heading_size(size)).bold();
            draw_lines(
                frame,
                (lines.iter().map(|(_, text)| text), font, heading_line(size)),
                (x, y),
                color,
                clip,
            );
        }
        RowKind::Text(lines) | RowKind::Muted(lines) => {
            let (font, line) = (Font::ui(size), text_line(size));
            let ink = if matches!(row.kind, RowKind::Muted(_)) {
                app.palette.text_muted
            } else {
                color
            };
            let first = ((clip.y - y) / line).floor().max(0.0) as usize;
            for (i, (start, text)) in lines.iter().enumerate().skip(first) {
                let band = Rect::new(x, y + i as f32 * line, clip.w, line);
                if band.y >= clip.bottom() {
                    break;
                }
                paint.highlight(
                    frame,
                    (font, text, start),
                    band,
                    clip,
                    app.palette.selection,
                );
                if !text.is_empty() {
                    frame.text(font, (x, ui_baseline(app, band, size)), text, ink, clip);
                }
            }
        }
        RowKind::Rich(lines) => rich::draw_rich(app, frame, paint, lines, rect),
        RowKind::Typeset(laid) => typeset::draw(app, frame, paint, row, (laid, y), images),
        RowKind::Media(image, scale) => {
            media::draw(app, frame, paint, image, rect, *scale);
        }
        RowKind::Anim(key, anim, width, scale) => {
            media::animation(app, frame, paint, (key, anim), rect, (*width, *scale))
        }
        RowKind::Code(runs, action) => {
            draw_code(app, frame, paint, runs, action.as_ref(), rect, clip)
        }
        RowKind::Link { lines, key, target } => {
            let accent = app.palette.accent;
            let font = Font::ui(size);
            draw_lines(
                frame,
                (lines.iter().map(|(_, text)| text), font, text_line(size)),
                (x, y),
                accent,
                clip,
            );
            if paint.focused(key) {
                let ring = rect.inset(-2.0, -2.0);
                super::dialog::focus_outline(frame, ring, RADIUS_ROW + 2.0, accent, paint.ring);
            }
            push_link(app, (rect, area), doc, target);
        }
        RowKind::List { items, indent } => {
            draw_list(app, frame, (items, *indent), (x, y), clip);
        }
        RowKind::Progress {
            permille,
            caption,
            tone,
            spinner,
            bleed,
        } => {
            if *spinner {
                static SPIN_EPOCH: std::sync::OnceLock<std::time::Instant> =
                    std::sync::OnceLock::new();
                let turn = SPIN_EPOCH
                    .get_or_init(std::time::Instant::now)
                    .elapsed()
                    .as_secs_f32()
                    / 0.78;
                let ink = tone.map_or(app.palette.text_muted, |tone| tone_color(app, tone));
                icons::spinner(frame, center(rect), 5.2, turn, ink, clip);
                app.request_redraw();
                return;
            }
            let font = Font::ui(size);
            draw_lines(
                frame,
                (caption.iter().map(|(_, text)| text), font, text_line(size)),
                (x, y),
                color,
                clip,
            );
            let thin = permille.is_none() && caption.iter().next().is_none();
            let p = &app.palette;
            let fill = tone.map_or(p.accent, |tone| tone_color(app, tone));
            let (left, span_w) = if thin && *bleed && !paint.in_card {
                (area.x, area.w)
            } else {
                (x, row.w)
            };
            let (track, bar_rect, radius) = if thin {
                let top = y.round();
                let rule = Rect::new(left, top, span_w, 1.0);
                frame.rect(rule.intersect(area), p.separator);
                let band = Rect::new(left, top, span_w, 2.0);
                (band, band, 1.0)
            } else {
                let track = Rect::new(x, y + row.h - PROGRESS_H, row.w, PROGRESS_H);
                let radius = PROGRESS_H / 2.0;
                frame.rect_clipped(track, radius, p.switch_off, area);
                (track, track, radius)
            };
            match permille {
                Some(permille) => {
                    let filled = (track.w * f32::from(*permille) / 1000.0).round();
                    if filled > 0.0 {
                        let bar = Rect::new(track.x, track.y, filled, track.h);
                        frame.rect_clipped(bar, radius, fill, area);
                    }
                }
                None => {
                    draw_indeterminate_bar(app, frame, bar_rect, radius, fill, area);
                }
            }
        }
        RowKind::Button {
            id,
            text,
            primary,
            subtle,
            chip,
            dismiss,
            disabled,
            tip,
            icon,
            compact,
        } => {
            let rect = Rect::new(x, y, row.w, row.h);
            let at = app.hits.plugin_page.len();
            let hovered = !disabled && app.pointer.hover == Hover::PluginPage(at);
            let button_clip = rect.intersect(area);
            if *chip {
                let p = &app.palette;
                let fill = if hovered {
                    p.hover
                } else {
                    p.text.alpha(if p.dark { 0.06 } else { 0.045 })
                };
                frame.rect_clipped(rect, RADIUS_ROW, fill, area);
                frame.stroke_rounded(
                    rect.inset(0.5, 0.5),
                    RADIUS_ROW - 0.5,
                    cpui_render::StrokeStyle::new(1.0),
                    p.separator,
                    area,
                );
                let ink = if *disabled {
                    p.text_dim
                } else if hovered {
                    p.text
                } else {
                    p.text_muted
                };
                let small = (size - 1.0).max(10.0);
                let mut text_x = rect.x + 8.0;
                if let Some(icon) = icon
                    && draw_coloured_icon(app, frame, icon, ink, button_clip, |_| {
                        (rect.x + 13.0, rect.y + rect.h / 2.0)
                    })
                {
                    text_x = rect.x + 24.0;
                }
                let pad_r = if *dismiss { 20.0 } else { 8.0 };
                let room = (rect.right() - pad_r - text_x).max(0.0);
                let label = clipped(&mut paint.labels, frame, text, small, room);
                frame.text(
                    Font::ui(small),
                    (text_x, ui_baseline(app, rect, small)),
                    label,
                    if *disabled { p.text_dim } else { p.text },
                    button_clip,
                );
                if *dismiss {
                    let close_ink = if hovered { p.text } else { p.text_dim };
                    icons::close(
                        frame,
                        (rect.right() - 10.0, rect.y + rect.h / 2.0),
                        7.0,
                        close_ink,
                        button_clip,
                    );
                }
            } else {
                let role = match primary {
                    true => ButtonRole::Primary,
                    false => ButtonRole::Normal,
                };
                let ghost = *subtle && !primary;
                let (fill, ink) = if ghost {
                    if *disabled {
                        (None, app.palette.text_dim)
                    } else if hovered {
                        (Some(app.palette.hover), app.palette.text)
                    } else {
                        (None, app.palette.text_muted)
                    }
                } else {
                    let (fill, ink) = action_colours(&app.palette, role, !disabled, hovered);
                    (Some(fill), ink)
                };
                let pad = if ghost { 8.0 } else { DIALOG_BUTTON_PAD };
                let drawn = icon.as_ref().is_some_and(|icon| {
                    draw_coloured_icon(app, frame, icon, ink, button_clip, |frame| {
                        if let Some(fill) = fill {
                            frame.rect_clipped(rect, RADIUS_ROW, fill, area);
                        }
                        let (cx, cy) = center(rect);
                        let mut left = cx - 8.0;
                        if !compact {
                            let room = (rect.w - 2.0 * pad - 22.0).max(0.0);
                            let label = clipped(&mut paint.labels, frame, text, size, room);
                            left =
                                (cx - (frame.measure(Font::ui(size), label) + 22.0) / 2.0).round();
                            ui_text(frame, app, left + 22.0, rect, label, ink, button_clip);
                        }
                        (left + 8.0, cy)
                    })
                });
                if !drawn {
                    let room = (rect.w - 2.0 * pad).max(0.0);
                    let label = clipped(&mut paint.labels, frame, text, size, room);
                    if ghost {
                        if let Some(fill) = fill {
                            frame.rect_clipped(rect, RADIUS_ROW, fill, area);
                        }
                        let text_w = frame.measure(Font::ui(size), label);
                        let text_x = (rect.x + (rect.w - text_w) / 2.0).round();
                        ui_text(frame, app, text_x, rect, label, ink, button_clip);
                    } else {
                        draw_action_button(app, frame, rect, label, role, !disabled, hovered);
                    }
                }
            }
            if paint.focused(id) {
                let ring = rect.inset(-2.0, -2.0);
                let accent = app.palette.accent;
                let ring_area = paint.ring;
                super::dialog::focus_outline(frame, ring, RADIUS_ROW + 2.0, accent, ring_area);
            }
            let hit = PageHit {
                stamp: app.page_hit_stamp(doc),
                doc,
                id: Arc::clone(id),
                url: None,
                kind: if *disabled {
                    HitKind::Inert
                } else {
                    HitKind::Button
                },
                tip: tip.clone(),
            };
            app.hits.plugin_page.push((rect.intersect(area), hit));
        }
        RowKind::Control { .. } => controls::draw(app, frame, paint, &row.kind, rect),
        RowKind::Input {
            id,
            placeholder,
            caption,
            label,
            images,
        } => {
            let rect = controls::label(app, frame, paint, caption, *label, rect);
            if *images && !caption.disabled {
                push_drop(app, (rect, area), doc, Arc::clone(id));
            }
            let focused = !caption.disabled && paint.typing.as_deref() == Some(&**id);
            if let Some(cache) = paint.wraps.get_mut(&**id)
                && let Some(input) = paint.inputs.get_mut(cache.index)
            {
                let seamless = input.field.is_multiline() && paint.in_card;
                if !focused
                    && input.field.is_multiline()
                    && rect.inset(0.0, FIELD_PAD).intersect(area).h <= 0.0
                {
                    if !seamless {
                        frame.within(area, |frame| {
                            field_box(app, frame, rect, app.palette.editor_bg, false, false)
                        });
                    }
                    return;
                }
                let preedit = if focused {
                    app.ime.field_preedit.as_str()
                } else {
                    ""
                };
                if focused {
                    paint.room += std::mem::take(&mut paint.editing_room);
                }
                if !cache.reserve(input, preedit, &mut paint.room) {
                    let label = if caption.disabled {
                        t!("plugin-page-field-deferred")
                    } else {
                        t!("plugin-page-field-show")
                    };
                    frame.within(area, |frame| {
                        if !seamless {
                            field_box(app, frame, rect, app.palette.editor_bg, false, false);
                        }
                        let inset = if seamless { 6.0 } else { DIALOG_FIELD_INSET };
                        let text = rect.inset(inset, 0.0);
                        ui_text(frame, app, text.x, text, label, app.palette.text_dim, text);
                    });
                    let pane = paint.background.then_some(app.editor.panes.focused);
                    controls::hit(app, paint, caption, id, rect, HitKind::Field(pane), None);
                    return;
                }
                if !cache.used && cache.geometry.is_none() && !paint.resident.contains(id) {
                    paint.resident.push(id.clone());
                }
                cache.with_view(input, paint.background, |cache, input| {
                    if input.field.is_multiline() {
                        cache.measure(
                            app,
                            frame,
                            (rect.w - 2.0 * DIALOG_FIELD_INSET).max(1.0),
                            input,
                            focused,
                            Some(focused),
                        );
                    }
                    cache.used = true;
                    draw_input(
                        app,
                        frame,
                        (input, cache),
                        placeholder,
                        (rect, area, paint.ring),
                        focused,
                        seamless,
                    );
                });
                paint.room = paint.room.saturating_sub(cache.bytes());
            }
            let pane = paint.background.then_some(app.editor.panes.focused);
            controls::hit(app, paint, caption, id, rect, HitKind::Field(pane), None);
            controls::dim(frame, paint, rect, caption.disabled);
        }
        RowKind::Separator { bleed } => {
            let (left, span_w) = if *bleed && !paint.in_card {
                (area.x, area.w)
            } else {
                (x, row.w)
            };
            let line = Rect::new(left, y.round(), span_w, 1.0).intersect(area);
            frame.rect(line, app.palette.separator);
        }
        RowKind::Tree(id, rows) => item_tree::draw(app, frame, paint, (id, rows), rect),
        RowKind::TabStrip {
            key,
            titles,
            open,
            bleed,
            loading,
            closable,
        } => {
            tabs::draw_strip(
                app,
                frame,
                paint,
                (key, titles, *open, *bleed, *loading, *closable),
                rect,
            );
        }
        RowKind::AccordionHead {
            key,
            index,
            subtle,
            title,
            mark,
            open,
            cursor,
        } => tabs::draw_head(
            app,
            frame,
            paint,
            (key, (*index, *mark), title, *open, *cursor, *subtle),
            rect,
        ),
    }
}

/// 绘制平滑往返滑动的不确定加载条，并持续请求下一帧重绘。
pub(super) fn draw_indeterminate_bar(
    app: &mut App,
    frame: &mut Frame<'_>,
    bar_rect: Rect,
    radius: f32,
    fill: Color,
    area: Rect,
) {
    let clip = bar_rect.intersect(area);
    if clip.w <= 0.0 || clip.h <= 0.0 {
        return;
    }
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = (EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32()
        % 1.2)
        / 1.2;
    let eased = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
    let span = (bar_rect.w * 0.28).clamp(32.0, 180.0).min(bar_rect.w);
    let start = bar_rect.x - span + (bar_rect.w + span) * eased;
    let bar = Rect::new(start, bar_rect.y, span, bar_rect.h);
    frame.rect_clipped(bar, radius, fill, clip);
    app.request_redraw();
}

fn empty_id() -> Arc<str> {
    static EMPTY: std::sync::OnceLock<Arc<str>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Arc::default).clone()
}

/// 记下本帧链接 `target` 的命中范围 `rect`（裁剪到 `area`）。
fn push_link(app: &mut App, (rect, area): (Rect, Rect), doc: DocumentId, target: &LinkTarget) {
    let (id, url) = match target {
        LinkTarget::Click(id) => (id.clone(), None),
        LinkTarget::Url(url) => (empty_id(), Some(url.clone())),
    };
    let hit = PageHit {
        stamp: app.page_hit_stamp(doc),
        doc,
        id,
        url,
        kind: HitKind::Link,
        tip: None,
    };
    app.hits.plugin_page.push((rect.intersect(area), hit));
}

/// 色调 `tone` 所用的颜色。
pub(super) fn tone_color(app: &App, tone: Tone) -> Color {
    tone.color(&app.palette)
}

/// 容器内是否包含当前键盘聚焦的控件（用于悬停显现容器支持键盘导航）。
fn container_has_focus(rows: &[PageRow], key: &str) -> bool {
    rows.iter().any(|row| {
        row.holds(key)
            || match &row.kind {
                RowKind::Container { content, .. } => container_has_focus(&content.rows, key),
                _ => false,
            }
    })
}

/// 卡片容器内是否直接包含当前正在输入的输入框（不跨越内层卡片）。
fn card_has_typing(rows: &[PageRow], key: &str) -> bool {
    rows.iter().any(|row| match &row.kind {
        RowKind::Input { id, caption, .. } => !caption.disabled && **id == *key,
        RowKind::Container {
            card: None,
            content,
            ..
        } => card_has_typing(&content.rows, key),
        _ => false,
    })
}

/// 绘制输入框并更新输入法光标位置。
fn draw_input(
    app: &mut App,
    frame: &mut Frame<'_>,
    (input, cache): (&mut PageField, &mut FieldPaint),
    placeholder: &str,
    (rect, area, ring): (Rect, Rect, Rect),
    focused: bool,
    seamless: bool,
) {
    if !seamless {
        frame.within(ring, |frame| {
            field_box(app, frame, rect, app.palette.editor_bg, focused, false)
        });
    }
    let caret = frame.within(area, |frame| {
        if !input.field.is_multiline() {
            let text = rect.inset(DIALOG_FIELD_INSET, 0.0);
            return draw_form_field(app, frame, text, &mut input.field, placeholder, focused);
        }
        let inset = if seamless { 6.0 } else { DIALOG_FIELD_INSET };
        let text = rect.inset(inset, FIELD_PAD);
        cache.draw(app, frame, text, input, placeholder, focused)
    });
    if focused {
        app.ime.cursor = caret;
    }
}

/// 在 `rect` 内绘制代码块：圆角底色和各行着色的等宽文字，裁剪到 `area`。
fn draw_code(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &RowPaint,
    runs: &CodeLines,
    action: Option<&crate::app::plugins::pages::CodeAction>,
    rect: Rect,
    area: Rect,
) {
    let p = &app.palette;
    // 底色与细边框和卡片体系保持一致。
    let fill = p.text.alpha(if p.dark { 0.05 } else { 0.04 });
    frame.rect_clipped(rect, 6.0, fill, area);
    frame.stroke_rounded(
        rect.inset(0.5, 0.5),
        5.5,
        cpui_render::StrokeStyle::new(1.0),
        p.separator,
        area,
    );
    let size = app.fonts.ui;
    let (font, line) = (Font::mono(code_size(size)), code_line(size));
    let m = frame.metrics(font);
    let (x, top) = (rect.x + CODE_PAD_X, rect.y + CODE_PAD_Y);
    let text_clip = if action.is_some() {
        Rect::new(rect.x, rect.y, (rect.w - 34.0).max(0.0), rect.h).intersect(area)
    } else {
        area
    };
    let skipped = ((text_clip.y - top) / line).floor().max(0.0) as usize;
    for (i, runs) in runs.iter().enumerate().skip(skipped) {
        let row = Rect::new(x, top + i as f32 * line, rect.w, line);
        if row.y >= text_clip.bottom() {
            break;
        }
        let baseline = super::baseline_in(row, m.ascent, m.descent);
        for run in runs {
            let band = Rect::new(x + run.x, row.y, row.w, line);
            paint.highlight(
                frame,
                (font, &run.text, run.start),
                band,
                text_clip,
                p.selection,
            );
            let at = (x + run.x, baseline);
            frame.text(font, at, &run.text, p.token(run.kind), text_clip);
        }
    }
    if let Some(action) = action {
        let btn_size = 24.0;
        let btn_x = rect.right() - btn_size - 6.0;
        let btn_y = if runs.len() <= 1 {
            rect.y + ((rect.h - btn_size) / 2.0).round()
        } else {
            rect.y + 6.0
        };
        let btn = Rect::new(btn_x, btn_y, btn_size, btn_size);
        let at = app.hits.plugin_page.len();
        let hovered = app.pointer.hover == Hover::PluginPage(at);
        let ink = if hovered {
            app.palette.text
        } else {
            app.palette.text_muted
        };
        let btn_clip = btn.intersect(area);
        if hovered {
            frame.rect_clipped(btn, RADIUS_ROW, app.palette.hover, area);
        }
        draw_coloured_icon(app, frame, &action.icon, ink, btn_clip, |_| center(btn));
        app.hits.plugin_page.push((
            btn_clip,
            PageHit {
                stamp: paint.stamp,
                doc: paint.doc,
                id: Arc::clone(&action.id),
                url: None,
                kind: HitKind::Button,
                tip: action.tooltip.clone(),
            },
        ));
    }
}

/// 从 (`left`, `y`) 起绘制列表 `items`，记号一列宽 `indent`，只绘制与 `area` 相交的项。
fn draw_list(
    app: &App,
    frame: &mut Frame<'_>,
    (items, indent): (&[ListItem], f32),
    (left, y): (f32, f32),
    area: Rect,
) {
    let (size, p) = (app.fonts.ui, &app.palette);
    let (font, line) = (Font::ui(size), text_line(size));
    let mut top = y;
    for item in items {
        let h = item.lines.iter().len() as f32 * line;
        if top >= area.bottom() {
            break;
        }
        if top + h > area.y {
            let marker = std::iter::once(item.marker.as_str());
            let at = left + indent - LIST_MARKER_GAP - frame.measure(font, &item.marker);
            draw_lines(frame, (marker, font, line), (at, top), p.text_muted, area);
            let body = (item.lines.iter().map(|(_, text)| text), font, line);
            draw_lines(frame, body, (left + indent, top), p.text, area);
        }
        top += h + LIST_GAP;
    }
}

/// 从 (`left`, `y`) 起逐行绘制 `lines`，每行高 `line` 逻辑像素，只绘制与 `area` 相交的行。
fn draw_lines<'a>(
    frame: &mut Frame<'_>,
    (lines, font, line): (impl Iterator<Item = &'a str>, Font, f32),
    (left, y): (f32, f32),
    color: Color,
    area: Rect,
) {
    let m = frame.metrics(font);
    let skipped = ((area.y - y) / line).floor().max(0.0) as usize;
    for (i, text) in lines.enumerate().skip(skipped) {
        let row = Rect::new(left, y + i as f32 * line, area.w, line);
        if row.y >= area.bottom() {
            break;
        }
        if !text.is_empty() {
            let baseline = super::baseline_in(row, m.ascent, m.descent);
            frame.text(font, (left, baseline), text, color, area);
        }
    }
}
