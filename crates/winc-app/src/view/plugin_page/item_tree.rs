//! 树形列表的绘制。行的样式与文件树共用（见 [`TreeRow`]），只绘制可见的行。

use super::*;
use crate::app::plugins::code::FileMark;
use crate::app::plugins::pages::{ItemIcon, TreeItem};
use crate::plugin_page::TreeRows;
use crate::view::workspace::sidebar::row::{
    RowIcon, RowMark, TreeRow, label_overflows, tree_label_x, tree_row_pill,
};
use crate::view::workspace::sidebar::{NAME_FADE, git_color};

/// 行的底色比行的两侧各内缩的宽度（逻辑像素），见 [`tree_row_pill`]。
const PILL_INSET: f32 = 8.0;
/// 右端的标记离行右边的距离（逻辑像素），与文件树的 Git 状态相同。
const END_INSET: f32 = 16.0;
/// 没有标记时文字离行右边的距离（逻辑像素），见 [`label_overflows`]。
const TEXT_INSET: f32 = 12.0;
/// 名称与右端的标记、标记与计数之间的间距（逻辑像素）。
const END_GAP: f32 = 6.0;
/// 名称与说明之间的间距（逻辑像素），与变更列表中文件名和目录的间距相同。
const DETAIL_GAP: f32 = 8.0;
/// 缩进再深也留给名称的宽度（逻辑像素），缩进到此为止不再增加。
const NAME_MIN: f32 = 48.0;
/// 剩下的宽度小于这个值（逻辑像素）时不再截短说明，直接略去。
const DETAIL_MIN: f32 = 24.0;

/// 在 `slot` 中绘制标识为 `id` 的列表的各行 `rows`。
pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    (id, rows): (&Arc<str>, &TreeRows),
    slot: Rect,
) {
    let area = paint.area;
    // 停靠页面中铺到页面两侧，其余的使底色与所在列等宽。
    let flush = rows.full && paint.docked;
    let (x, w) = match flush {
        true => (area.x, area.w),
        false => (slot.x - PILL_INSET, slot.w + 2.0 * PILL_INSET),
    };
    let first = ((area.y - slot.y) / TREE_ROW).floor().max(0.0) as usize;
    // 选中行的底色与用鼠标还是键盘操作无关，焦点环只在使用键盘时绘制。
    let focused = paint.focus.as_deref() == Some(&**id) && app.keyboard_page() == Some(paint.doc);
    let mut ringed = paint.focused(id);
    if let Some(state) = app
        .plugin_page_mut(paint.doc)
        .and_then(|page| page.view.trees.get_mut(id))
    {
        ringed &= state.selected().is_none();
        if !paint.background {
            state.view_h = area.h;
        }
    }
    let clip = match flush {
        true => area,
        false => area.intersect(Rect::new(slot.x, area.y, slot.w, area.h)),
    };
    let own = Rect::new(x, slot.y, w, TREE_ROW);
    let deepest = ((w - (tree_label_x(own, 0, 0.0) - x) - NAME_MIN - END_INSET) / TREE_INDENT)
        .max(0.0) as usize;

    for (row, item) in rows.iter_from(first) {
        let y = slot.y + row as f32 * TREE_ROW;
        if y >= area.bottom() {
            break;
        }
        let place = TreeRow {
            rect: Rect::new(x, y, w, TREE_ROW),
            clip,
            depth: usize::from(item.depth).min(deepest),
            shift: 0.0,
        };
        let state = (app.plugin_page(paint.doc)).and_then(|page| page.view.trees.get(id));
        let look = Look {
            selected: state.is_some_and(|state| state.marks(item)),
            focused,
            flush,
            hovered: app.pointer.hover == Hover::PluginPage(app.hits.plugin_page.len()),
            // 还没有选中的行时，焦点环标出按方向键将要选中的第一行。
            ringed: ringed && row == 0,
            open: state.is_some_and(|state| state.is_open(item)),
        };
        let cut = draw_item(app, frame, paint, rows, (item, place), look);

        let hit = PageHit {
            stamp: paint.stamp,
            doc: paint.doc,
            id: Arc::clone(id),
            url: None,
            kind: HitKind::TreeRow(app.hits.page_items.len()),
            tip: item.tip.clone(),
        };
        let bounds = match flush {
            true => place.rect,
            false => Rect::new(slot.x, y, slot.w, TREE_ROW),
        };
        app.hits.page_items.push((Arc::clone(&item.id), cut));
        app.hits.plugin_page.push((bounds.intersect(area), hit));
    }
}

/// 一行的显示状态。
#[derive(Debug, Clone, Copy)]
struct Look {
    /// 是否选中。
    selected: bool,
    /// 键盘焦点是否在列表上。
    focused: bool,
    /// 行是否铺到页面边缘，放不下的名称因此一直画到边缘。
    flush: bool,
    /// 指针是否在这一行上。
    hovered: bool,
    /// 是否画焦点环。
    ringed: bool,
    /// 是否展开。
    open: bool,
}

/// 在 `place` 处绘制一项，返回名称或说明是否没有完整显示。
///
/// 放不下时先截短说明，再让名称在末尾淡出。右端的标记和计数始终完整。
fn draw_item(
    app: &App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    rows: &TreeRows,
    (item, place): (&TreeItem, TreeRow),
    look: Look,
) -> bool {
    let p = &*app.palette;
    let (rect, area) = (place.rect, place.clip);
    let (size, small) = (app.fonts.ui, app.fonts.ui_small);

    // 从右往左排：标记、计数，名称和说明停在它们之前。
    let mut end = rect.right() - END_INSET;
    let change = match item.mark {
        Some(FileMark::Change(change)) => Some(change),
        Some(FileMark::Ignored) | None => None,
    };
    let mark = change.map(|change| {
        let mark = RowMark::new(app, frame, change, item.expandable);
        end -= mark.width;
        (mark, end)
    });
    let count = item.count.map(|count| {
        let text = count.to_string();
        if mark.is_some() {
            end -= END_GAP;
        }
        end -= frame.measure(Font::ui(small), &text);
        (text, end)
    });
    let marked = mark.is_some() || count.is_some();

    // 没有图标时名称从图标的位置起。
    let label_x = match item.icon {
        Some(_) => tree_label_x(rect, place.depth, place.shift),
        None => place.icon_at(app).0,
    };
    let label_end = label_x + frame.measure(Font::ui(size), &item.text);
    let overflows = look.flush && label_overflows(rect, label_end);
    let limit = match marked {
        true => end - END_GAP,
        false => rect.right() - TEXT_INSET,
    };
    let cut = label_end > limit;
    let right = if overflows && !marked {
        rect.right()
    } else {
        limit
    };

    let fill = row_color(p, look.selected, look.focused, look.hovered);
    let (pill, radii) = tree_row_pill(rect, overflows);
    if let Some(color) = fill {
        frame.rect_clipped(pill, radii, color, area);
    }
    if look.ringed {
        super::super::dialog::focus_outline(frame, pill, RADIUS_ROW, p.accent, paint.ring);
    }

    let arrow = item.expandable.then_some(f32::from(u8::from(look.open)));
    let icon = match &item.icon {
        Some(ItemIcon::File(name)) => Some(RowIcon::File(name)),
        Some(ItemIcon::Folder) => Some(RowIcon::Folder(look.open)),
        Some(ItemIcon::Image(_)) | None => None,
    };
    place.draw_lead(app, frame, arrow, icon);
    if let Some(ItemIcon::Image(at)) = item.icon
        && let Some(icon) = rows.tree.icons.get(usize::from(at))
    {
        let (x, cy) = place.icon_at(app);
        let center = (x + icons::FOLDER_WIDTH / 2.0, cy);
        draw_coloured_icon(app, frame, icon, p.text_muted, area, |_| center);
    }

    let color = match item.mark {
        Some(FileMark::Change(change)) => git_color(p, change),
        Some(FileMark::Ignored) => p.text_dim,
        None => p.text,
    };
    let clip = Rect::new(area.x, area.y, (right - area.x).max(0.0), area.h).intersect(area);
    ui_text(frame, app, label_x, rect, &item.text, color, clip);
    if cut {
        place.fade_end(app, frame, (right, NAME_FADE), (paint.base, fill));
    }

    let mut shortened = cut;
    if !item.detail.is_empty() {
        let x = label_end + DETAIL_GAP;
        let room = limit - x;
        let fits = frame.measure(Font::ui(small), &item.detail) <= room;
        shortened |= !fits;
        if fits || room >= DETAIL_MIN {
            let shown = clipped_with(&mut paint.labels, frame, &item.detail, (small, room), true);
            ui_text_small(frame, app, x, rect, shown, p.text_dim, clip);
        }
    }

    if let Some((text, x)) = &count {
        ui_text_small(frame, app, *x, rect, text, p.text_dim, area);
    }
    if let Some((mark, x)) = &mark {
        mark.draw(app, frame, *x, &place);
    }
    shortened
}
