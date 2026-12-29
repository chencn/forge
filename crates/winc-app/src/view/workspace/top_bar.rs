//! 顶栏绘制：标签栏和新建标签按钮，由应用绘制标题栏时两端还有窗口按钮。

use super::sidebar::git_color;
use super::*;
use crate::app::TabHit;
use crate::app::plugins::page_input::is_page;
use crate::app::plugins::sidebar_pages::PageTabIcon;

impl App {
    /// 以 `center` 为中心绘制插件页面的标签图标。
    pub(crate) fn draw_page_tab_icon(
        &self,
        frame: &mut Frame<'_>,
        doc: &winc_editor::Document,
        center: (f32, f32),
        color: Color,
        clip: Rect,
    ) {
        match self.page_tab_icon(doc) {
            PageTabIcon::Symbol(symbol) => {
                self.draw_page_tab_symbol(frame, &symbol, center, color, clip);
            }
            PageTabIcon::File(name) => {
                let pos = (center.0 - icons::FILE_WIDTH / 2.0, center.1);
                draw_file_icon(frame, self, pos, name, clip);
            }
        }
    }
}

/// 绘制顶栏：底色与编辑区相同，与下方的代码区之间不绘制分隔线。
///
/// 标签为胶囊形状，一直排到顶栏右端；右端不放按钮。
pub(in crate::view) fn draw_top_bar(app: &mut App, frame: &mut Frame<'_>) {
    draw_tabs(app, frame);
}

/// 绘制顶栏两端的窗口按钮（最小化、最大化或还原、关闭），由应用绘制标题栏时才有。
///
/// 按钮在哪一端、按什么顺序由桌面的设置决定（见 `crate::gnome`），默认都在右端。和顶栏上其他
/// 按钮一样，悬停时铺浅色；关闭按钮悬停时铺错误色、图标换成白色，提示点击会关掉窗口。终端面板在
/// 右边时按钮落在它的标签栏上。
pub(in crate::view) fn draw_window_controls(app: &App, frame: &mut Frame<'_>) {
    use crate::app::WindowControl;
    if app.layout.controls.w <= 0.0 && app.layout.controls_left.w <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let window = app.layout.window;
    for (button, control) in app.window_control_rects() {
        let hovered = app.pointer.hover == Hover::WindowControl(control);
        let close = control == WindowControl::Close;
        let main = button.h >= crate::theme::TOOLBAR_H - 0.5;
        let color = if main {
            // Forge 标题栏的窗口按钮：占满格子、无圆角；关闭按钮悬停时为红底白叉。
            if close && hovered {
                frame.rect_clipped(button, 0.0, Color::hex(0xC94F4F), window);
                p.text_on_accent
            } else if hovered {
                frame.rect_clipped(button, 0.0, p.hover, window);
                p.text
            } else {
                p.text_muted
            }
        } else if close && hovered {
            frame.rect_clipped(button, RADIUS_ROW, p.error, window);
            p.text_on_accent
        } else {
            draw_button(frame, p, button, window, hovered, false);
            if hovered { p.text } else { p.text_muted }
        };
        let at = center(button);
        match control {
            WindowControl::Minimize => icons::minimize(frame, at, 10.0, color, button),
            WindowControl::Maximize => {
                let restore = app.window_maximized();
                icons::maximize(frame, at, 10.0, restore, color, button);
            }
            WindowControl::Close => icons::close(frame, at, 9.0, color, button),
        }
    }
}

/// 标签的宽度和上面显示的文本：文件名；同名文件的标签在名称后加上级目录名以区分。
///
/// 文本放不下时按标签宽度截短。
struct TabLabel {
    /// 标签的宽度（逻辑像素）。
    width: f32,
    /// 截短后的文件名。
    name: String,
    /// 截短后的上级目录名；仅在存在同名标签、且标签里放得下时有值。
    folder: Option<String>,
    /// 名称是否被截短。
    elided: bool,
}

/// 标签文本右侧到标签右沿的宽度（逻辑像素）：文本后的间隔 6、关闭按钮 16、右内边距 6。
pub(in crate::view) const TAB_TAIL: f32 = 6.0 + 16.0 + 6.0;

/// 标签中除文本以外的部分的宽度（逻辑像素）：左内边距 10、文件图标、间隔 7，以及 [`TAB_TAIL`]。
const TAB_CHROME: f32 = 10.0 + icons::FILE_WIDTH + 7.0 + TAB_TAIL;

/// 文件名与上级目录名之间的间距（逻辑像素）。
const TAB_FOLDER_GAP: f32 = 6.0;

/// 上级目录名最多占文本区宽度的比例，文件名优先显示。
const TAB_FOLDER_SHARE: f32 = 0.4;

/// 上级目录名截短后的最小宽度（逻辑像素）；文件名之后剩下的不够该宽度时不显示目录名。
const TAB_FOLDER_MIN: f32 = 24.0;

/// 标签栏两端内容被裁掉时，渐隐区域的宽度（逻辑像素）。
pub(in crate::view) const TAB_FADE: f32 = 24.0;

/// 相邻标签之间竖线的高度（逻辑像素），为标签高度的一半，在标签内垂直居中。
const TAB_DIVIDER: f32 = 14.0;

/// 返回标签宽度，以及是否可直接显示完整的文件名和目录名。
fn tab_label_width(
    name: f32,
    folder: Option<f32>,
    widest: f32,
    locked: Option<f32>,
) -> (f32, bool) {
    if let Some(width) = locked {
        return (width, false);
    }

    // 用双精度求和后再向上取整，避免总宽度先舍入到比实际所需更小的整数。
    let mut width = f64::from(TAB_CHROME) + f64::from(name);
    if let Some(folder) = folder {
        width += f64::from(TAB_FOLDER_GAP) + f64::from(folder);
    }
    let width = width.ceil();
    let fits = width <= f64::from(widest);
    (
        width.clamp(f64::from(TAB_WIDTH_MIN), f64::from(widest)) as f32,
        fits,
    )
}

/// 返回各标签页的显示名称；多个无有效内容的未命名标签依次编号为 `untitled-1`、`untitled-2`。
fn tab_display_names(docs: &[winc_editor::Document]) -> Vec<std::borrow::Cow<'_, str>> {
    let mut names: Vec<_> = docs.iter().map(|d| d.name()).collect();
    let plain: Vec<usize> = docs
        .iter()
        .enumerate()
        .filter(|(i, doc)| {
            doc.title.is_none()
                && doc.path.is_none()
                && doc.untitled_name.is_none()
                && names[*i] == "untitled"
        })
        .map(|(i, _)| i)
        .collect();
    if plain.len() > 1 {
        for (seq, i) in plain.into_iter().enumerate() {
            names[i] = std::borrow::Cow::Owned(format!("untitled-{}", seq + 1));
        }
    }
    names
}

/// 计算每个标签的宽度和显示文本，顺序与文档列表一致。
///
/// 宽度贴合文本，不窄于 [`TAB_WIDTH_MIN`]，取整到整像素。开着「完整显示文件名」
/// （`editor.fullTabNames`，默认）时不设上限，只在一个标签比标签栏放得下的还宽时截短；关着时
/// 最宽 [`TAB_WIDTH_MAX`]，文本更长时截短。用鼠标关闭标签后，移到关掉的位置上的标签暂用锁定的
/// 宽度（见 `TabBar::width_lock`）。
fn tab_labels(app: &App, frame: &mut Frame<'_>) -> Vec<TabLabel> {
    let widest = tab_width_limit(app);
    let docs = app.editor.tabs();
    // 只有同名的标签需要标注上级目录：先数出各名字的标签数，名字唯一的标签不再与其余全部标签
    // 逐一比较（每帧都要计算，标签多时是标签数的平方）。
    let names = tab_display_names(docs);
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for name in &names {
        *counts.entry(name.as_ref()).or_default() += 1;
    }

    docs.iter()
        .enumerate()
        .map(|(index, doc)| {
            let name: &str = &names[index];
            let folder = (counts[name] > 1)
                .then(|| app.tab_hint(index))
                .flatten()
                .map(|folder| {
                    let width = frame.measure(Font::ui(app.fonts.ui_small), &folder);
                    (folder, width)
                });

            let mut name_width = frame.measure(Font::ui(app.fonts.ui), name);
            if let Some((_, field)) = app.tabs.rename.as_ref().filter(|(id, _)| *id == doc.id) {
                let edit_w = frame.measure(Font::ui(app.fonts.ui), field.text()) + 16.0;
                name_width = name_width.max(edit_w).max(96.0);
            }
            let locked = app
                .tabs
                .width_lock
                .filter(|&(locked, _)| locked == index)
                .map(|(_, width)| width);
            let (width, fits) =
                tab_label_width(name_width, folder.as_ref().map(|&(_, w)| w), widest, locked);
            if fits {
                return TabLabel {
                    width,
                    name: name.to_owned(),
                    folder: folder.map(|(folder, _)| folder),
                    elided: false,
                };
            }
            let room = width - TAB_CHROME;

            let Some((folder, full)) = folder else {
                let shown = ellipsize(frame, name, app.fonts.ui, room).into_owned();
                return TabLabel {
                    width,
                    elided: shown != name,
                    name: shown,
                    folder: None,
                };
            };

            // 目录名最多占文本区的 `TAB_FOLDER_SHARE`，剩下的给文件名；文件名截短后若有余量，
            // 目录名用满余量。
            let folder_w = full.min(room * TAB_FOLDER_SHARE);
            let shown =
                ellipsize(frame, name, app.fonts.ui, room - TAB_FOLDER_GAP - folder_w).into_owned();
            let left = room - TAB_FOLDER_GAP - frame.measure(Font::ui(app.fonts.ui), &shown);
            // 放得下完整目录名时直接显示（`src`、`api` 等短名比 `TAB_FOLDER_MIN` 还窄）；
            // 须截短时至少保留 `TAB_FOLDER_MIN`。
            let folder = (left >= full.min(TAB_FOLDER_MIN))
                .then(|| ellipsize(frame, &folder, app.fonts.ui_small, left).into_owned());
            TabLabel {
                width,
                elided: shown != name,
                name: shown,
                folder,
            }
        })
        .collect()
}

/// 标签放不下时，新建按钮和最右端「⌄」之间的间距（逻辑像素）。
const TAB_LIST_GAP: f32 = 2.0;

/// 标签栏左端「后退」「前进」按钮之间的间距，以及前进按钮到第一个标签的距离（逻辑像素）。
const TAB_NAV_GAP: f32 = 2.0;
const TAB_NAV_TAIL: f32 = 6.0;
/// 「后退」「前进」按钮组在标签栏左端占用的宽度（逻辑像素）。
const TAB_NAV_WIDTH: f32 = 2.0 * BUTTON + TAB_NAV_GAP + TAB_NAV_TAIL;

/// 标签栏是否显示左端的「后退」「前进」按钮：未在设置中关闭且宽度足够不挤压标签与新建按钮。
fn shows_tab_nav(app: &App) -> bool {
    app.config.tab_bar_navigation != Some(false)
        && app.layout.tabs.w >= TAB_NAV_WIDTH + TAB_WIDTH_MIN + BUTTON
}

/// 一个标签最宽多少（逻辑像素）。
///
/// 显示完整文件名时是标签栏在标签放不下时露出标签的宽度（右端让出新建按钮和「⌄」）：一个标签
/// 总能整个看见，文件名比这还长才截短；标签栏比 [`TAB_WIDTH_MAX`] 还窄时按它。不显示完整文件名
/// 时就是 [`TAB_WIDTH_MAX`]。
fn tab_width_limit(app: &App) -> f32 {
    if app.config.full_tab_names == Some(false) {
        return TAB_WIDTH_MAX;
    }
    let nav = if shows_tab_nav(app) {
        TAB_NAV_WIDTH
    } else {
        0.0
    };
    let view = app.layout.tabs.w - nav - TAB_INSET - 2.0 * BUTTON - TAB_LIST_GAP - 6.0;
    view.floor().max(TAB_WIDTH_MAX)
}

/// 绘制标签栏：当前标签是实心胶囊，相邻两个未选中标签之间绘制一条竖线；有未保存修改的标签
/// 显示圆点，悬停时变成关闭按钮。有 Git 状态的文件名用该状态的颜色。
///
/// 放不下时可以横向滚动，被裁掉的一端渐隐，新建按钮和列出全部标签的「⌄」固定在右端。
/// 同时更新 `app.tabs` 中的几何信息和各标签的命中区域。
fn draw_tabs(app: &mut App, frame: &mut Frame<'_>) {
    let full = app.layout.tabs;
    // 终端面板铺满编辑区一栏时标签栏没有宽度：不留下导航、新建按钮和「⌄」的位置，否则它们
    // 落在面板的标签栏上，接走面板的点击。
    if full.w <= 0.0 {
        let tabs = &mut app.tabs;
        (tabs.nav, tabs.view, tabs.new_tab, tabs.list) =
            (None, Rect::default(), Rect::default(), None);
        return;
    }
    let top = full.y + (full.h - TAB_HEIGHT) / 2.0;
    let button_y = full.y + (full.h - BUTTON) / 2.0;
    let nav = shows_tab_nav(app).then(|| {
        let back = Rect::new(full.x, button_y, BUTTON, BUTTON);
        let forward = Rect::new(back.right() + TAB_NAV_GAP, button_y, BUTTON, BUTTON);
        [back, forward]
    });
    let area = if nav.is_some() {
        Rect::new(
            full.x + TAB_NAV_WIDTH,
            full.y,
            full.w - TAB_NAV_WIDTH,
            full.h,
        )
    } else {
        full
    };

    app.note_opened_tabs();
    let p = &*app.palette;
    let mut labels = tab_labels(app, frame);
    // 刚打开的标签按长出来的程度算宽度：右边的标签、新建按钮跟着逐步让开
    // （`App::note_opened_tabs`）。
    let grow: Vec<f32> = app
        .editor
        .tabs()
        .iter()
        .map(|d| app.tab_grow(d.id))
        .collect();
    for (label, &g) in labels.iter_mut().zip(&grow) {
        if g < 1.0 {
            label.width *= g;
        }
    }
    // 第 `i` 个标签的左边缘相对第一个标签的偏移；最后一项是全部标签排开的总宽度。
    let offsets: Vec<f32> = std::iter::once(0.0)
        .chain(labels.iter().scan(0.0, |x, l| {
            *x += l.width + TAB_GAP;
            Some(*x)
        }))
        .collect();
    let content = offsets[labels.len()];
    let overflow = content + BUTTON > area.w;
    // 放不下时最右端显示「⌄」，点击后列出全部标签，使滚出可见范围的标签也能直接切换；
    // 新建按钮位于其左侧。
    let list = overflow.then(|| Rect::new(area.right() - BUTTON, button_y, BUTTON, BUTTON));
    let view = match list {
        Some(list) => Rect::new(
            area.x,
            area.y,
            (list.x - TAB_LIST_GAP - BUTTON - 6.0 - area.x).max(0.0),
            area.h,
        ),
        None => area,
    };
    // 新建按钮跟着最后一个标签走：关掉一个标签、右边的还在滑回来时，它和最后一个标签一起滑，
    // 不先跳到终点压在还没滑到的标签上；关掉的是最后一个时，跟着它收窄的右边往回走。
    let trailing = {
        let last = app
            .editor
            .tabs()
            .last()
            .map_or(0.0, |d| app.tab_slide(d.id));
        let ghosts = app.tabs.closing.iter().map(|g| {
            let shrink = g.width * (1.0 - g.clock.progress());
            g.left + shrink + TAB_GAP - content
        });
        ghosts.fold(last, f32::max).max(0.0)
    };
    let pane_tab = app
        .editor
        .active()
        .is_some_and(|doc| doc.terminal || doc.log.is_some());
    let new_tab = if pane_tab {
        // 工具窗口作为页签显示时，内部标题栏已有新建/操作按钮，标签栏不再多加一层。
        Rect::default()
    } else if overflow {
        Rect::new(view.right() + 6.0, button_y, BUTTON, BUTTON)
    } else {
        Rect::new(area.x + content + trailing, button_y, BUTTON, BUTTON)
    };

    let tabs = &mut app.tabs;
    tabs.nav = nav;
    tabs.view = view;
    tabs.new_tab = new_tab;
    tabs.list = list;
    tabs.content = content;

    // 当前标签或可见宽度改变后（右端按钮展开、收起，窗口缩放），将该标签滚动到可见范围内，
    // 并在两侧留出渐隐区域的宽度。刚打开的标签在展开期间逐帧跟随其右边缘，展开完成后才记为
    // 已滚入，否则只有展开之初的窄条位于可见范围内。
    if let Some(active) = app.editor.active {
        let id = app.editor.documents[active].id;

        if tabs.revealed != Some((id, view.w)) {
            let start = offsets[active];
            let end = start + labels[active].width;
            let margin = if overflow { TAB_FADE } else { 0.0 };

            if start - margin < tabs.scroll {
                tabs.scroll = start - margin;
            } else if end + margin > tabs.scroll + view.w {
                tabs.scroll = end + margin - view.w;
            }

            if grow[active] >= 1.0 {
                tabs.revealed = Some((id, view.w));
            }
        }
    }

    tabs.scroll = tabs.scroll.clamp(0.0, tabs.max_scroll());
    tabs.widths.clear();
    tabs.widths.extend(labels.iter().map(|l| l.width));
    // 绘制时滚动位置取整到物理像素：触控板滚动产生小数位移，文字按不同的亚像素位置光栅化时
    // 会逐帧变化，表现为闪烁和模糊。
    let scroll = (tabs.scroll * frame.scale()).round() / frame.scale();
    let dragged = app.dragged_tab();
    // 每帧重新生成命中区域，并复用上一帧的 `hits` 内存。
    let mut hits = std::mem::take(&mut app.hits.tabs);
    hits.clear();
    let mut x = view.x - scroll;
    let mut lifted = None;
    // 当前、悬停和拖动中的标签有自己的底色，两侧不绘制竖线；拖动中的标签离开了原位，原位两侧的
    // 竖线也不绘制。
    let hovered = match app.pointer.hover {
        Hover::Tab(index, _) => Some(index),
        _ => None,
    };
    let plain = |index: usize| {
        Some(index) != app.editor.active
            && Some(index) != hovered
            && dragged.is_none_or(|(id, _)| id != app.editor.documents[index].id)
    };

    // 刚关闭的标签先绘制：内容在原宽度内淡出，宽度在淡出结束后才收起，收起途中不显示内容。
    for ghost in &app.tabs.closing {
        let opacity = ghost.fade.fade_out();
        if opacity <= 0.0 {
            continue;
        }
        let tab = Rect::new(view.x - scroll + ghost.left, top, ghost.width, TAB_HEIGHT);
        let clip = tab.intersect(view);
        frame.with_opacity(opacity, |frame| {
            if ghost.active {
                let full = Rect::new(tab.x, tab.y, ghost.width, tab.h);
                draw_tab_fill(frame, p, full, true, false, clip);
            }
            let icon = (tab.x + 10.0, icon_center_y(app, tab, app.fonts.ui));
            let text_x = if ghost.log {
                let c = (icon.0 + icons::FILE_WIDTH / 2.0, icon.1);
                icons::git(frame, c, 1.0, p.accent, clip);
                icon.0 + icons::FILE_WIDTH + 7.0
            } else if ghost.run_pane {
                // 运行页签图标：lucide `Play` 13
                icons::forge::play_outline(
                    frame,
                    (icon.0 + icons::FILE_WIDTH / 2.0, icon.1),
                    13.0,
                    crate::view::forge_tertiary(p),
                    clip,
                );
                icon.0 + icons::FILE_WIDTH + 7.0
            } else if ghost.terminal {
                icons::terminal(
                    frame,
                    (icon.0 + icons::FILE_WIDTH / 2.0, icon.1),
                    p.text_muted,
                    clip,
                );
                icon.0 + icons::FILE_WIDTH + 7.0
            } else if let Some(symbol) = &ghost.page {
                let c = (icon.0 + icons::FILE_WIDTH / 2.0, icon.1);
                app.draw_page_tab_symbol(frame, symbol, c, p.text_muted, clip);
                icon.0 + icons::FILE_WIDTH + 7.0
            } else {
                draw_file_icon(frame, app, icon, &ghost.icon, clip) + 7.0
            };
            let color = if ghost.active { p.text } else { p.text_muted };
            ui_text(frame, app, text_x, tab, &ghost.name, color, clip);
        });
    }

    let mut rename = app.tabs.rename.take();
    let mut rename_rect = None;
    let mut rename_caret = None;
    for (index, (doc, label)) in app.editor.tabs().iter().zip(&labels).enumerate() {
        let slot = x;
        x += label.width + TAB_GAP;

        // 被拖动的标签跟随鼠标，最后绘制，压在其他标签之上；其他标签刚让位时仍在滑动动画中。
        let left = match dragged {
            Some((id, left)) if id == doc.id => {
                lifted = Some((index, view.x - scroll + left));
                continue;
            }
            _ => slot + app.tab_slide(doc.id),
        };
        let tab = Rect::new(left, top, label.width, TAB_HEIGHT);
        if tab.right() < view.x || tab.x > view.right() {
            continue;
        }

        // 竖线跟随右侧标签绘制在其左边的间距正中，让位动画中随标签一起滑动。
        if index > 0 && plain(index) && plain(index - 1) {
            let line = Rect::new(
                left - TAB_GAP / 2.0 - 0.5,
                top + (TAB_HEIGHT - TAB_DIVIDER) / 2.0,
                1.0,
                TAB_DIVIDER,
            );
            frame.rect_clipped(line, 0.0, p.tab_divider, view);
        }

        // 展开途中按最终宽度排列图标、名字和关闭按钮，裁剪到当前宽度；内容在宽度展开大部分后才
        // 淡入（`reveal`），不显示被裁去大半的名字。
        let g = grow[index];
        if g < 1.0 {
            let clip = Rect::new(tab.x, view.y, tab.w, view.h).intersect(view);
            let full = Rect::new(tab.x, tab.y, tab.w / g.max(0.01), tab.h);
            frame.with_opacity(reveal(g), |frame| {
                let mut hit = draw_tab(
                    app,
                    frame,
                    index,
                    full,
                    label,
                    clip,
                    (&mut rename, &mut rename_rect, &mut rename_caret),
                );
                hit.tab = tab;
                hits.push(hit);
            });
            continue;
        }
        hits.push(draw_tab(
            app,
            frame,
            index,
            tab,
            label,
            view,
            (&mut rename, &mut rename_rect, &mut rename_caret),
        ));
    }

    if let Some((index, left)) = lifted {
        let tab = Rect::new(left, top, labels[index].width, TAB_HEIGHT);
        hits.push(draw_tab(
            app,
            frame,
            index,
            tab,
            &labels[index],
            view,
            (&mut rename, &mut rename_rect, &mut rename_caret),
        ));
    }
    app.tabs.rename = rename;
    app.tabs.rename_rect = rename_rect;
    if rename_caret.is_some() {
        app.ime.cursor = rename_caret;
    }

    let fade_h = Rect::new(view.x, top, TAB_FADE, TAB_HEIGHT);

    // 渐隐的强度随离两端的距离在 `TAB_FADE` 内线性变化，滚到两端附近时不突然出现或消失。
    let left = (scroll / TAB_FADE).min(1.0);
    if left > 0.0 {
        frame.with_opacity(left, |frame| fade(app, frame, fade_h, p.editor_bg, true));
    }

    let rest = ((app.tabs.max_scroll() - scroll) / TAB_FADE).min(1.0);
    if rest > 0.0 {
        let right = Rect::new(view.right() - TAB_FADE, top, TAB_FADE, TAB_HEIGHT);
        frame.with_opacity(rest, |frame| fade(app, frame, right, p.editor_bg, false));
    }

    if let Some([back, forward]) = nav {
        for (is_forward, button) in [(false, back), (true, forward)] {
            let enabled = app.can_navigate_history(is_forward);
            let hovered = enabled && app.pointer.hover == Hover::TabNav(is_forward);
            draw_button(frame, p, button, full, hovered, false);
            let color = if !enabled {
                p.text_muted.alpha(0.35)
            } else if hovered {
                p.text
            } else {
                p.text_muted
            };
            icons::nav_arrow(frame, center(button), is_forward, color, full);
        }
    }

    if new_tab.w > 0.0 {
        draw_button(
            frame,
            p,
            new_tab,
            area,
            app.pointer.hover == Hover::NewTab,
            app.overlays.menu_button == Some(MenuButton::NewTab),
        );
        icons::plus(frame, center(new_tab), 9.0, p.text_muted, area);
    }
    if let Some(list) = list {
        // 菜单打开时按钮显示为按下状态。
        let open = app.overlays.menu_button == Some(MenuButton::TabList);
        let hovered = app.pointer.hover == Hover::TabList;
        draw_button(frame, p, list, area, hovered, open);
        let color = if hovered || open {
            p.text
        } else {
            p.text_muted
        };
        icons::chevron(
            frame,
            center(list),
            8.0,
            icons::Direction::Down,
            color,
            area,
        );
    }
    app.hits.tabs = hits;
    crate::view::bar_buttons::draw_toolbar(app, frame);
    draw_preview_button(app, frame);
    crate::view::bar_buttons::draw_placed_buttons(
        app,
        frame,
        winc_config::plugin::ButtonLocation::TabBar,
        app.layout.top_bar,
    );
    draw_terminal_return(app, frame);
}

/// 当前标签是终端或日志时，绘制标签栏右端的「移至面板」按钮（`Layout::terminal_return`）。
fn draw_terminal_return(app: &App, frame: &mut Frame<'_>) {
    let button = app.layout.terminal_return;
    if button.w <= 0.0 || button.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    if app.editor.active().is_some_and(|doc| doc.log.is_some()) {
        let hit = crate::app::git::panel::PanelHit::ToPanel;
        let hover = app.pointer.hover == Hover::GitPanel(hit);
        draw_button(frame, p, button, app.layout.top_bar, hover, false);
        let color = if hover { p.text } else { p.text_muted };
        icons::panel(frame, center(button), false, color, app.layout.top_bar);
        return;
    }
    if !app.editor.active().is_some_and(|doc| doc.terminal) {
        return;
    }
    let hover = app.pointer.hover == Hover::TerminalHeader(crate::app::terminal::HeaderHit::Panel);
    draw_button(frame, p, button, app.layout.top_bar, hover, false);
    icons::panel(
        frame,
        center(button),
        app.terminal_right(),
        p.text_muted,
        app.layout.top_bar,
    );
}

/// 绘制标签栏右端的「源代码 / 分栏 / 预览」三段切换，当前模式的按钮显示按下底色和正文色图标。
///
/// 在可预览与不可预览的文件之间切换时（`App::track_modules`），按钮按比例收窄或展开
/// （`Layout::preview`），图标随之淡入淡出并缩放，只绘制在按钮内；收窄途中按下状态沿用
/// 最后一帧的模式，且不响应点击。
fn draw_preview_button(app: &mut App, frame: &mut Frame<'_>) {
    use winc_editor::PreviewMode::*;
    let mut group = app.layout.preview;
    let present = app.can_show_preview();
    if present {
        app.motion.module_fx.preview_mode = app.display_mode();
    }
    let Some(current) = app.motion.module_fx.preview_mode.filter(|_| group.w > 0.0) else {
        return;
    };
    let p = &*app.palette;
    let share = app.motion.module_fx.preview.share(present);
    let opacity = app.motion.module_fx.preview.opacity(present);
    let width = app.provider_width().min(group.w);
    group.w -= width;
    if width > 0. {
        let button = Rect::new(group.right(), group.y, width, group.h);
        icons::up_down(frame, center(button), p.text_muted, button);
    }
    let segments = crate::layout::preview_segments(group);
    // 分栏按钮的图标随分栏的方向画成左右或上下两半。
    let rows = app.split_position().vertical();
    let hover = app.pointer.hover;
    // 按下底色与图标一同淡入淡出，宽度变化途中不显示随按钮移动的底色。
    frame.with_opacity(opacity, |frame| {
        for (mode, button) in [Source, Split, Preview].into_iter().zip(segments) {
            let hovered = present && hover == Hover::Preview(mode);
            let on = current == mode;
            draw_button(frame, p, button, app.layout.top_bar, hovered, on);
            let color = if on || hovered { p.text } else { p.text_muted };
            let k = 0.6 + 0.4 * share;
            let clip = button.intersect(app.layout.top_bar);
            match mode {
                Source => icons::code_scaled(frame, center(button), k, color, clip),
                Split => icons::split_scaled(frame, center(button), k, rows, color, clip),
                Preview => icons::eye(frame, center(button), k, color, clip),
            }
        }
    });
}

/// 绘制第 `index` 个标签（占据 `tab` 矩形，裁剪到 `view`），返回其命中区域。
fn draw_tab(
    app: &App,
    frame: &mut Frame<'_>,
    index: usize,
    tab: Rect,
    label: &TabLabel,
    view: Rect,
    (rename, rename_rect, rename_caret): (
        &mut Option<(winc_editor::DocumentId, TextField)>,
        &mut Option<Rect>,
        &mut Option<Rect>,
    ),
) -> TabHit {
    let p = &*app.palette;
    let doc = &app.editor.documents[index];
    let active = app.editor.active == Some(index);
    let hovered = matches!(app.pointer.hover, Hover::Tab(i, _) if i == index);
    // 多选里不是当前的标签：底色是当前标签的一半深，文字用当前标签的颜色。
    let marked = !active && app.marked_tabs().contains(&doc.id);
    // 不在前台的窗格的当前标签：底色同样一半深，文字淡一些，看得出哪个窗格在前台。
    let behind = active && app.panes.drawing_background;

    // 当前的是一块带细边的底（颜色由主题定：带一点强调色，其余是凸起的一块灰），悬停只铺浅色。
    if marked || behind {
        frame.rect_clipped(tab, RADIUS_TAB, p.tab_fill.alpha(p.tab_fill.a * 0.5), view);
    } else {
        draw_tab_fill(frame, p, tab, active, hovered, view);
    }

    // 图标按 `tab_icon_name` 取；日志标签绘制 Git 的图标。
    let icon = (tab.x + 10.0, icon_center_y(app, tab, app.fonts.ui));
    let cx = if doc.log.is_some() {
        let c = (icon.0 + icons::FILE_WIDTH / 2.0, icon.1);
        // 实色的强调色，与文件标签的彩色图标同样醒目。
        icons::git(frame, c, 1.0, p.accent, view);
        icon.0 + icons::FILE_WIDTH + 7.0
    } else if doc.run_pane {
        // 运行页签图标：lucide `Play` 13，颜色同普通条目图标
        icons::forge::play_outline(
            frame,
            (icon.0 + icons::FILE_WIDTH / 2.0, icon.1),
            13.0,
            crate::view::forge_tertiary(p),
            view,
        );
        icon.0 + icons::FILE_WIDTH + 7.0
    } else if doc.terminal {
        icons::terminal(
            frame,
            (icon.0 + icons::FILE_WIDTH / 2.0, icon.1),
            p.text_muted,
            view,
        );
        icon.0 + icons::FILE_WIDTH + 7.0
    } else if is_page(doc) {
        let c = (icon.0 + icons::FILE_WIDTH / 2.0, icon.1);
        app.draw_page_tab_icon(frame, doc, c, p.text_muted, view);
        icon.0 + icons::FILE_WIDTH + 7.0
    } else {
        draw_file_icon(frame, app, icon, &tab_icon_name(doc), view) + 7.0
    };
    let plain = if (active && !behind) || marked {
        p.text
    } else {
        p.text_muted
    };
    let show_close = app.tab_close_button_visible();
    let close = tab_close(tab);
    if let Some((_, field)) = rename.as_mut().filter(|(id, _)| *id == doc.id) {
        let field_rect = Rect::new(cx, tab.y + 2.0, (close.x - 4.0 - cx).max(0.0), tab.h - 4.0);
        *rename_rect = Some(field_rect.intersect(view));
        let focused = app.focus == crate::app::Focus::TabRename;
        *rename_caret = frame.within(view, |frame| {
            draw_bar_field(app, frame, field_rect, field, "", focused)
        });
    } else {
        let start_x = cx;
        let color = file_name_color(app, doc, plain);
        // 预览标签（见 `App::preview_index`）的名称倾斜，与普通标签区分。
        let cx = if app.preview_index() == Some(index) {
            ui_text_italic(frame, app, cx, tab, &label.name, color, view)
        } else {
            ui_text(frame, app, cx, tab, &label.name, color, view)
        };
        if doc.is_deleted_on_disk() && cx > start_x {
            let strike = Rect::new(start_x, tab.y + tab.h / 2.0, cx - start_x, 1.0);
            frame.rect_clipped(strike, 0.0, color, view);
        }

        if let Some(folder) = &label.folder {
            ui_text_small(
                frame,
                app,
                cx + TAB_FOLDER_GAP,
                tab,
                folder,
                p.text_dim,
                view,
            );
        }
    }
    if doc.is_dirty() && (!hovered || (!show_close && !doc.is_pinned())) {
        let dot = Rect::new(close.x + 5.0, close.y + 5.0, 6.0, 6.0);
        frame.rect_clipped(dot, 3.0, p.modified_dot, view);
    } else if doc.is_pinned() {
        // 固定的标签在关闭按钮的位置显示图钉，点击取消固定。
        let on = app.pointer.hover == Hover::Tab(index, true);
        if on {
            frame.rect_clipped(close, close.h / 2.0, p.hover, view);
        }
        let color = if on { p.text_muted } else { p.text_dim };
        icons::pin(frame, center(close), color, view);
    } else if show_close && (hovered || active) {
        draw_tab_close(
            frame,
            p,
            close,
            app.pointer.hover == Hover::Tab(index, true),
            view,
        );
    }

    TabHit {
        index,
        tab,
        close,
        elided: label.elided,
    }
}

/// 标签和标签页切换列表中文件名的颜色：文件有 Git 状态时用该状态的颜色（与文件树相同），否则
/// 用 `plain`。被 Git 忽略的文件不变淡；终端、日志和差异标签没有文件，用 `plain`。
pub(in crate::view) fn file_name_color(
    app: &App,
    doc: &winc_editor::Document,
    plain: Color,
) -> Color {
    let change = doc.path.as_deref().and_then(|path| app.file_change(path));
    change.map_or(plain, |change| git_color(&app.palette, change))
}

/// 标签的底（编辑区和终端面板的标签共用），都不带边：当前的是一块实底，颜色由主题定，带一点
/// 强调色；悬停只铺浅色。
///
/// 选中与悬停的区分依靠实底与浅色，而非两种相近的灰色。
pub(in crate::view) fn draw_tab_fill(
    frame: &mut Frame<'_>,
    p: &Palette,
    tab: Rect,
    active: bool,
    hovered: bool,
    clip: Rect,
) {
    if active {
        frame.rect_clipped(tab, RADIUS_TAB, p.tab_fill, clip);
    } else if hovered {
        frame.rect_clipped(tab, RADIUS_TAB, p.hover, clip);
    }
}

/// 标签的关闭按钮：固定在标签右端，所有标签的关闭按钮位置一致。
pub(in crate::view) fn tab_close(tab: Rect) -> Rect {
    let y = tab.y + (tab.h - 16.0) / 2.0;
    Rect::new(tab.right() - 6.0 - 16.0, y, 16.0, 16.0)
}

/// 绘制关闭按钮；`on` 为真（鼠标在按钮上）时垫一个圆底。
///
/// 按钮的圆形直径为 16 逻辑像素，比其他按钮小，与标签的胶囊形状协调。
pub(in crate::view) fn draw_tab_close(
    frame: &mut Frame<'_>,
    p: &Palette,
    close: Rect,
    on: bool,
    clip: Rect,
) {
    if on {
        frame.rect_clipped(close, close.h / 2.0, p.hover, clip);
    }
    let color = if on { p.text_muted } else { p.text_dim };
    // Forge 编辑器标签关闭按钮是 lucide `X` size 13（24 网格 2 号笔宽）。
    icons::forge::x(frame, center(close), 13.0, color, clip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_editor::{Command, Document, DocumentId};

    #[test]
    fn untitled_tabs_extract_first_valid_line_and_number_empty_tabs() {
        let mut d_content = Document::empty(DocumentId(1));
        d_content.execute(
            Command::Insert("\n---\n   hello   world  \nsecond".into()),
            10,
            4,
        );
        assert_eq!(d_content.name(), "hello world");

        let mut d_long = Document::empty(DocumentId(2));
        d_long.execute(
            Command::Insert("abcdefghijklmnopqrstuvwxyz123456".into()),
            10,
            4,
        );
        assert_eq!(d_long.name(), "abcdefghijklmnopqrstuvw…");

        let mut d_symbols = Document::empty(DocumentId(3));
        d_symbols.execute(Command::Insert("   --- *** ===\n".into()), 10, 4);
        assert_eq!(d_symbols.name(), "untitled");

        // 单个空未命名标签仍显示 `untitled`；多个空未命名标签依次编号区分。
        let one = [Document::empty(DocumentId(4))];
        assert_eq!(tab_display_names(&one), ["untitled"]);
        let many = [Document::empty(DocumentId(5)), d_content, d_symbols];
        assert_eq!(
            tab_display_names(&many),
            ["untitled-1", "hello world", "untitled-2"]
        );
    }
}
