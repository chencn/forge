//! 设置浮层（⌘,）的绘制：遮住整个窗口的模态卡片，左侧是分类栏，右侧是当前页。
//!
//! 分类、滚动位置和控件状态来自 `app::settings`；本模块按 [`SettingsLayout`] 给出的
//! 几何绘制，并记录当前页中各控件的可点击区域。

mod keys;
mod plugins;

pub(crate) use plugins::CachedMdLayout;

use std::borrow::Cow;

use cpui_render::{Color, Font, Frame, Rect, Stroke};

use super::*;
use crate::app::DialogCache;
use crate::app::Focus;
use crate::icons::Direction;
use crate::layout::{
    ActionButton, ICON_MARGIN, PLUGIN_SETTING_INDENT, ProductParts, Setting, SettingControl,
    SettingRow, SettingsLayout, SettingsPage, SettingsPart, StepperParts, THEME_CHOICES,
    icon_thumb, icon_tile, settings_thumb, theme_segment, theme_thumb, theme_tile,
};
use winc_config::ThemeChoice;
use winc_i18n::t;

/// 返回设置浮层的布局：绘制期间渲染器不在 `App` 中，文字改用 `frame` 量宽度。
fn layout(app: &App, frame: &mut Frame<'_>) -> SettingsLayout {
    app.settings_layout_with(&mut |text, kind| frame.measure(app.settings_font(kind), text))
}

/// 绘制设置浮层：遮罩、卡片、分类栏、标题和当前页的内容。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    let layout = layout(app, frame);
    if app.settings.motion.is_some() {
        // 动画开头：底下的窗口已绘制完成，保存为快照；再绘制一张原大、不透明的卡片并保存，
        // 之后恢复底下的窗口。后续每帧直接用这两张快照（`draw_cached`），不必每帧重绘整个窗口
        // 和整张卡片（在 2× 缩放的屏幕上每帧需要二三十毫秒，动画只有几帧，会明显掉帧）。
        let base = frame.capture(frame.bounds());
        draw_dialog(app, frame, &layout);
        let card = frame.capture(layout.card);
        app.settings.cache = Some(DialogCache { base, card });
        draw_motion(app, frame, &layout);
        return;
    }

    // 遮罩颜色很淡，只略微压暗下层内容，卡片自身靠阴影浮起。遮罩铺满整个窗口（与动画途中相同），
    // 卡片移到哪里，下方都已压暗。
    let p = &*app.palette;
    frame.rect(app.layout.window, p.scrim_strong);
    // 开始滚动或拖动时保存已绘制的窗口和遮罩，期间不再重绘（`draw_scrolling`）。
    if app.settings.scrolled_at.is_some() && app.settings.scroll_base.is_none() {
        app.settings.scroll_base = Some(frame.capture(frame.bounds()));
    }
    super::draw_card_frame(frame, p, layout.card, RADIUS_CARD);
    draw_dialog(app, frame, &layout);
}

/// 绘制设置页滚动或拖动期间的一帧：恢复保存的窗口画面（含遮罩），只重绘卡片，返回 `true`。
///
/// 没有快照，或窗口尺寸、缩放比例已变化时返回 `false`，由调用方完整绘制并重新保存快照。
pub(crate) fn draw_scrolling(app: &mut App, frame: &mut Frame<'_>) -> bool {
    if !app.settings_reuses_base(frame.bounds(), frame.scale()) {
        return false;
    }
    let Some(base) = app.settings.scroll_base.take() else {
        return false;
    };
    // `tint` 全透明时 `restore_tinted` 原样恢复快照。
    frame.restore(&base, app.palette.scrim_strong.alpha(0.0));
    app.settings.scroll_base = Some(base);
    let layout = layout(app, frame);
    super::draw_card_frame(frame, &app.palette, layout.card, RADIUS_CARD);
    draw_dialog(app, frame, &layout);
    true
}

/// 设置浮层出现、消失的动画途中：有开头存下的快照时，直接拿来绘制这一帧，返回 `true`；没有
/// 快照或窗口尺寸、缩放倍数变化时返回 `false`，仍然绘制（绘制时重新保存快照）。
pub(crate) fn draw_cached(app: &mut App, frame: &mut Frame<'_>) -> bool {
    if app.settings.motion.is_none() {
        return false;
    }
    let layout = layout(app, frame);
    let scale = frame.scale();
    let fresh =
        app.settings.cache.as_ref().is_some_and(|c| {
            c.base.covers(frame.bounds(), scale) && c.card.covers(layout.card, scale)
        });
    if !fresh {
        return false;
    }
    draw_motion(app, frame, &layout);
    true
}

/// 绘制动画途中的一帧：恢复底下的窗口、压上淡入淡出的遮罩（一次绘制完成）；卡片当作一个图层叠
/// 上去，与 `⌘P` 面板、输入条用同一套方式（`super::blend_card`、`dialog_curve`）。
fn draw_motion(app: &App, frame: &mut Frame<'_>, layout: &SettingsLayout) {
    let p = &*app.palette;
    let curve = match app.settings.motion {
        Some((opening, clock)) => crate::app::animation::dialog_curve(opening, clock),
        None => (1.0, 1.0),
    };
    let Some(cache) = &app.settings.cache else {
        return;
    };
    // 卡片半透明时，透过卡片看到的下层也该压暗：遮罩铺满整个窗口。
    frame.with_opacity(curve.0, |frame| frame.restore(&cache.base, p.scrim_strong));
    super::blend_card(frame, p, (layout.card, &cache.card), RADIUS_CARD, curve);
}

/// 绘制独立设置窗口：铺满整个窗口，左侧分类栏与右侧内容区以细分隔线相接，不画遮罩与卡片阴影。
pub(super) fn draw_standalone(app: &mut App, frame: &mut Frame<'_>) {
    let layout = layout(app, frame);
    let p = &*app.palette;
    frame.rect(layout.card, p.editor_bg);
    frame.rect(layout.nav, p.group_bg);
    frame.rect(
        Rect::new(layout.nav.right() - 1.0, layout.card.y, 1.0, layout.card.h),
        p.separator,
    );
    draw_dialog_contents(app, frame, &layout);
}

/// 绘制设置卡片：两栏、标题和当前页的内容。
fn draw_dialog(app: &mut App, frame: &mut Frame<'_>, layout: &SettingsLayout) {
    let p = &*app.palette;

    // 分为两栏：左侧用分组的底色，右侧用编辑区底色，中间不绘制分隔线。阴影和细边另行绘制。
    frame.rounded(layout.card, RADIUS_CARD, p.editor_bg);
    let r = RADIUS_CARD;
    frame.rect_clipped(layout.nav, [r, 0.0, 0.0, r], p.group_bg, layout.card);
    draw_dialog_contents(app, frame, layout);
}

/// 绘制设置两栏内的搜索框、分类导航、标题栏与正文内容（卡片模式与独立窗口共用）。
fn draw_dialog_contents(app: &mut App, frame: &mut Frame<'_>, layout: &SettingsLayout) {
    let search_caret = draw_search(app, frame, layout);
    frame.within(layout.nav_body, |frame| draw_nav(app, frame, layout));
    // 分类放不下时，列表右侧的滚动条与正文的相同：滚动时或鼠标移到右边缘时显示。
    let thumb = settings_thumb(layout.nav_body, layout.nav_scroll, layout.nav_max_scroll);
    let area = thumb.map(|_| layout.nav_body);
    let look = app.scrollbar_look(ScrollArea::SettingsNav, 0, layout.nav_scroll, area);
    if let Some(thumb) = thumb {
        let color = look.color(app.palette.scrollbar, app.palette.scrollbar_active);
        frame.rounded(thumb, 2.0, color);
    }
    draw_header(app, frame, layout);
    let tools_caret = (layout.row(Setting::InstallPlugin).copied())
        .and_then(|row| plugins::draw_toolbar(app, frame, &row, layout.header));

    // 滚动内容被限制在标题下方的区域内：滚到上方的行不会压在标题上，滚到下方的行不会绘制到
    // 卡片之外。「快捷键」页的搜索框在标题行中，由该页自行裁剪。
    let caret = if layout.page == SettingsPage::Keys && !layout.searching {
        keys::draw(app, frame, layout.body)
    } else if let Some(split) = &layout.plugin_split {
        if split.list.w > 0.0 || split.detail.w > 0.0 {
            plugins::draw_split_body(app, frame, layout, split)
        } else {
            plugins::draw_tab_bar(app, frame, layout, split);
            frame.within(split.content, |frame| draw_body(app, frame, layout))
        }
    } else {
        frame.within(layout.body, |frame| draw_body(app, frame, layout))
    };
    let caret = caret.or(search_caret).or(tools_caret);
    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

fn draw_search(app: &mut App, frame: &mut Frame<'_>, layout: &SettingsLayout) -> Option<Rect> {
    let focused = app.focus == Focus::SettingsSearch;
    let area = draw_search_box(app, frame, layout.search, app.palette.group_bg, focused);
    let mut field = std::mem::take(&mut app.settings.search);
    let placeholder = t!("settings-search-placeholder");
    let caret = crate::view::draw_bar_field(app, frame, area, &mut field, placeholder, focused);
    app.settings.search = field;
    caret
}

/// 绘制搜索框的边框和图标，返回输入文字的区域。
fn draw_search_box(
    app: &App,
    frame: &mut Frame<'_>,
    search: Rect,
    base: Color,
    focused: bool,
) -> Rect {
    let p = &*app.palette;
    field_box(app, frame, search, base, focused, false);
    let cy = search.y + search.h / 2.0;
    icons::magnifier(frame, (search.x + 14.0, cy), p.text_dim, search);
    let x = search.x + 26.0;
    Rect::new(x, search.y, (search.right() - 8.0 - x).max(0.0), search.h)
}

/// 绘制分类栏：每项一个图标加名称，行样式与文件树的行相同：当前页铺选中底色，悬停的项铺淡底色。
fn draw_nav(app: &App, frame: &mut Frame<'_>, layout: &SettingsLayout) {
    for &(page, row) in &layout.pages {
        // 「语言服务器」「Git」「终端」「调试」「远程」五项随各自的模块淡入淡出（`App::track_modules`），
        // 高度在布局中按显示比例收放；图标和文字仍按整行的高度居中，不随高度挤压。
        let opacity = match page {
            SettingsPage::Terminal => app
                .motion
                .module_fx
                .terminal
                .opacity(app.terminal_enabled()),
            SettingsPage::Git => app.motion.module_fx.git.opacity(app.git_enabled()),
            SettingsPage::Remote => app.motion.module_fx.remote.opacity(app.remote_enabled()),
            SettingsPage::LanguageServices => app.motion.module_fx.lsp.opacity(app.lsp_enabled()),
            SettingsPage::Debug => app.motion.module_fx.debug.opacity(app.debug_enabled()),
            _ => 1.0,
        };
        let full = Rect::new(row.x, row.y, row.w, SETTINGS_NAV_ROW);
        frame.with_opacity(opacity, |frame| {
            draw_nav_row(app, frame, layout, page, row, full);
        });
    }
}

/// 绘制分类栏中的一项：`row` 是该项当前占的区域（底色），`full` 是整行高度的区域（图标、文字）。
fn draw_nav_row(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    page: SettingsPage,
    row: Rect,
    full: Rect,
) {
    let p = &*app.palette;
    // 搜索时正文是各页的结果，不标出当前页。
    let current = page == layout.page && !layout.searching;
    let hovered = app.settings.hover == Some(SettingsPart::Page(page));
    // 当前页铺一层不带色相的底色，悬停的项铺淡底色。
    if current {
        frame.rect_clipped(row, RADIUS_TAB, p.selected_inactive, layout.nav);
    } else if hovered {
        frame.rect_clipped(row, RADIUS_TAB, p.hover, layout.nav);
    }

    let icon = (full.x + 16.0, full.y + full.h / 2.0);
    match page {
        SettingsPage::General => icons::sliders(frame, icon, p.text, layout.nav),
        SettingsPage::Appearance => icons::appearance(frame, icon, p.text, layout.nav),
        SettingsPage::Editor => icons::code(frame, icon, p.text, layout.nav),
        SettingsPage::Files => icons::files(frame, icon, 1.0, p.text, layout.nav),
        SettingsPage::Markdown => icons::markdown(frame, icon, p.text, layout.nav),
        SettingsPage::Format => icons::format(frame, icon, p.text, layout.nav),
        SettingsPage::LanguageServices => icons::language_server(frame, icon, p.text, layout.nav),
        SettingsPage::Plugins => icons::package(frame, icon, p.text, layout.nav),
        SettingsPage::Git => icons::git(frame, icon, 1.0, p.text, layout.nav),
        SettingsPage::Terminal => icons::console(frame, icon, p.text, layout.nav),
        SettingsPage::Debug => icons::bug_scaled(frame, icon, 1.0, p.text, layout.nav),
        SettingsPage::Remote => icons::remote(frame, icon, p.text, layout.nav),
        SettingsPage::Ai => icons::sparkle(frame, icon, p.text, layout.nav),
        SettingsPage::Modules => icons::modules(frame, icon, p.text, layout.nav),
        SettingsPage::Keys => icons::keyboard(frame, icon, p.text, layout.nav),
        SettingsPage::About => icons::about(frame, icon, p.text, layout.nav),
    }
    let color = p.text;
    ui_text(
        frame,
        app,
        full.x + 32.0,
        full,
        page.title(),
        color,
        layout.nav,
    );
}

/// 绘制标题「设置 › 外观」和右上角的关闭按钮；标题各段之间用箭头隔开，与状态栏中的路径样式相同。
///
/// 标题下方不画分隔线：内容滚到标题下面时直接被裁去。
fn draw_header(app: &App, frame: &mut Frame<'_>, layout: &SettingsLayout) {
    let p = &*app.palette;
    let header = layout.header;
    let x = ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        t!("settings-title"),
        p.text_muted,
        header,
    );
    let arrow = (x + 10.0, header.y + header.h / 2.0);
    icons::chevron(frame, arrow, 6.5, Direction::Right, p.text_dim, header);
    let page = if layout.searching {
        t!("settings-search-results")
    } else {
        layout.page.title()
    };
    if let Some(back) = layout.plugin_back {
        plugins::draw_breadcrumb(app, frame, layout, back);
    } else {
        ui_text(frame, app, x + 20.0, header, page, p.text, header);
    }

    let close = layout.close;
    if close.w > 0.0 {
        let hovered = app.settings.hover == Some(SettingsPart::Close);
        draw_button(frame, p, close, layout.card, hovered, false);
        icons::close(frame, center(close), 7.0, p.text_muted, close);
    }
    if app.is_settings_window() && app.settings.scroll > 0.5 {
        let (x, y) = (header.x, header.bottom() - 1.0);
        frame.rect(Rect::new(x, y, layout.card.right() - x, 1.0), p.separator);
    }
}

/// 绘制标题下方的各组设置：组上方是小标题，每组一块圆角底色，行与行之间一条细线。
///
/// 返回输入框内光标的矩形（供输入法候选框定位）。
fn draw_body(app: &mut App, frame: &mut Frame<'_>, layout: &SettingsLayout) -> Option<Rect> {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let body = layout.body;

    // 没有匹配的设置项：在正文顶部说明，与组内名称左对齐。
    if layout.searching && layout.rows.is_empty() {
        let x = body.x + SETTINGS_PAD + SETTINGS_INSET;
        let line = Rect::new(x, body.y, body.w, SETTINGS_ROW);
        let text = t!("settings-search-empty");
        ui_text(frame, app, x, line, text, p.text_muted, body);
        return None;
    }

    for (rect, title) in &layout.headings {
        ui_text_small(
            frame,
            app,
            rect.x,
            *rect,
            title,
            p.text_dim,
            rect.intersect(body),
        );
    }
    for &group in &layout.groups {
        frame.rect_clipped(group, RADIUS_CARD, p.group_bg, body);
    }
    for &line in &layout.separators {
        frame.rect_clipped(line, 0.0, p.separator, body);
    }

    let mut caret = None;
    for row in &layout.rows {
        if row.row.bottom() < body.y || row.row.y > body.bottom() {
            continue;
        }
        let row_caret = if !layout.searching && !app.setting_editable(row.setting) {
            frame.with_opacity(0.65, |frame| draw_row(app, frame, row, body, false))
        } else {
            draw_row(app, frame, row, body, layout.searching)
        };
        caret = caret.or(row_caret);
    }

    // 「关于」页最下方的版权与许可声明：小号淡色，居中；放不下时在末尾截短。
    if let Some(line) = layout.footer {
        let size = app.fonts.ui_small;
        let text = crate::layout::legal_line();
        let text = ellipsize(frame, &text, size, line.w);
        let w = frame.measure(Font::ui(size), &text);
        let x = (line.x + (line.w - w) / 2.0).round();
        ui_text_small(frame, app, x, line, &text, p.text_dim, body);
    }

    // 窗口太矮、内容放不下时，右侧有一条细滚动条，滚动时或鼠标移到右边缘时显示。
    let page = app.settings.selected.page() as u64;
    let thumb = settings_thumb(body, app.settings.scroll, layout.max_scroll());
    let look = app.scrollbar_look(
        ScrollArea::Settings,
        page,
        app.settings.scroll,
        thumb.map(|_| body),
    );
    if let Some(thumb) = thumb {
        let color = look.color(p.scrollbar, p.scrollbar_active);
        frame.rounded(thumb, 2.0, color);
    }

    caret
}

/// 绘制一行设置：名称在左，控件靠右；较高的行在名称下方还有一行说明。
///
/// 用键盘移动时，选中的行铺一层圆角底色。分组下方的文字按钮（「添加语言…」）前有一个加号，
/// 使用强调色，悬停时铺淡底色。返回正在编辑的输入框的光标矩形。
fn draw_row(
    app: &mut App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    clip: Rect,
    searching: bool,
) -> Option<Rect> {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let selected = app.settings.keyboard
        && app.settings.selected == row.setting
        && matches!(app.focus, Focus::Settings | Focus::Setting);
    let editing = matches!(&app.settings.editing, Some((s, _)) if *s == row.setting);
    // 「添加请求头…」输入时与其他输入框的行相同：左侧名称，右侧输入框。
    let action = row.setting.control() == SettingControl::Action && !editing;
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    let search_hovered =
        searching && app.settings.hover == Some(SettingsPart::PluginSearchHit(row.setting));
    if action && (hovered || selected || search_hovered) {
        let color = if selected {
            p.selected_inactive
        } else {
            p.hover
        };
        frame.rect_clipped(row.row, RADIUS_ROW, color, clip);
    } else if selected || search_hovered || (hovered && matches!(row.setting, Setting::Plugin(_))) {
        // 内缩 4 逻辑像素，使圆角在组的底色上清晰可见。
        frame.rect_clipped(
            row.row.inset(4.0, 4.0),
            RADIUS_ROW,
            if selected {
                p.selected_inactive
            } else {
                p.hover
            },
            clip,
        );
    }
    if action {
        draw_action(app, frame, row, clip.intersect(row.row));
        return None;
    }

    if plugins::draw_plugin_row(app, frame, row, clip) {
        return None;
    }
    let plugin_value = app.settings.listed.plugin_value(row.setting);
    let label = match row.setting {
        Setting::FormatCommand(id) | Setting::FixCommand(id) | Setting::LspCommand(id, _) => app
            .editor
            .find_language(id)
            .map_or(id, |language| language.name),
        Setting::GitTrustedRepo(i) => app
            .settings
            .listed
            .git_trusted_repos
            .get(i)
            .map_or("", |(name, _)| name.as_str()),
        _ => plugin_value.map_or_else(|| row.setting.label(), |value| value.title.as_str()),
    };
    let indent = if searching && plugin_value.is_some() {
        PLUGIN_SETTING_INDENT
    } else {
        0.0
    };
    let x = row.row.x + SETTINGS_INSET + indent;
    let room = (crate::layout::description_room(row.row, row.control) - indent).max(0.0);
    let plugin_reset =
        !searching && plugin_value.is_some() && app.settings.changed.contains(&row.setting);
    let reset_room = if plugin_reset {
        frame.measure(Font::ui(app.fonts.ui_small), app.reset_label(row.setting)) + 14.0
    } else {
        0.0
    };
    let label = if plugin_value.is_some() {
        ellipsize(frame, label, app.fonts.ui, (room - reset_room).max(0.0))
    } else {
        Cow::Borrowed(label)
    };
    let show_reset = plugin_value.is_none() || plugin_reset;
    // 字体名无法识别时，用红色小字写在输入框左侧。
    let error = match &app.settings.error {
        Some((setting, error)) if *setting == row.setting => Some(error.clone()),
        _ => None,
    };
    let tall = row.row.h >= SETTINGS_ROW_TALL;
    match row.setting.control() {
        // 主题的缩略图排满整行，名称是上面的组标题。
        SettingControl::ThemeList
        | SettingControl::AppIcons
        | SettingControl::Product
        | SettingControl::Preview => {}
        _ if tall => {
            let (top, bottom) = two_lines(row.row);
            let end = ui_text(frame, app, x, top, &label, p.text, clip);
            if show_reset {
                draw_reset(app, frame, row.setting, (end, top), clip);
            }
            let bottom = Rect::new(x, bottom.y, room, bottom.h);
            match row.setting {
                // 编辑时用确认提示或错误原因代替设置说明。
                Setting::FormatCommand(_)
                | Setting::FixCommand(_)
                | Setting::LspCommand(..)
                | Setting::Proxy
                    if editing || (row.setting == Setting::Proxy && error.is_some()) =>
                {
                    let (hint, color) = match &error {
                        Some(error) => (error.as_str(), p.error),
                        None => (t!("settings-command-edit-hint"), p.text_muted),
                    };
                    let hint = ellipsize(frame, hint, app.fonts.ui_small, room);
                    ui_text_small(frame, app, x, bottom, &hint, color, clip);
                }
                Setting::FormatCommand(_) | Setting::FixCommand(_) | Setting::LspCommand(..) => {
                    draw_tool_detail(app, frame, row.setting, bottom)
                }
                // Git 模块开着但用不了：说明换成原因。
                Setting::GitModule
                    if app.git_enabled()
                        && let Some(problem) = &app.git.problem =>
                {
                    let cy = bottom.y + bottom.h / 2.0;
                    icons::warning(frame, (x + 6.0, cy), p.warning, clip);
                    let text = ellipsize(frame, problem, app.fonts.ui_small, room - 18.0);
                    ui_text_small(frame, app, x + 18.0, bottom, &text, p.warning, clip);
                }
                // 更新：说明换成当前的状态，找到新版本时用强调色。
                Setting::Updates => {
                    let (text, color) = update_status(app);
                    let text = ellipsize(frame, &text, app.fonts.ui_small, room);
                    ui_text_small(frame, app, x, bottom, &text, color, clip);
                }
                // 说明按布局时的宽度折行，最后一行仍放不下时在末尾截短。
                setting => {
                    let text = app.settings.listed.plugin_value(setting).map_or_else(
                        || app.settings.listed.description(setting).unwrap_or_default(),
                        |value| Cow::Borrowed(&value.description),
                    );
                    let size = app.fonts.ui_small;
                    let mut measure = |s: &str| frame.measure(Font::ui(size), s);
                    let lines =
                        crate::layout::description_lines(setting, &text, room, &mut measure);
                    let last = lines.len().saturating_sub(1);
                    for (i, line) in lines.into_iter().enumerate() {
                        let line = if i == last {
                            truncate_end(frame, line, size, room)
                        } else {
                            Cow::Borrowed(line)
                        };
                        let at =
                            Rect::new(x, bottom.y + i as f32 * SETTINGS_DESC_LINE, room, bottom.h);
                        ui_text_small(frame, app, x, at, &line, p.text_muted, clip);
                    }
                }
            }
        }
        _ => {
            let end = ui_text(frame, app, x, row.row, &label, p.text, clip);
            if let Setting::GitTrustedRepo(_) = row.setting
                && let Some(path) = app.settings.listed.description(row.setting)
            {
                let path_x = end + 10.0;
                let path_room = (row.control.x - 12.0 - path_x).max(0.0);
                if path_room >= frame.measure(Font::ui(app.fonts.ui_small), "…") {
                    let shown = ellipsize(frame, &path, app.fonts.ui_small, path_room);
                    ui_text_small(frame, app, path_x, row.row, &shown, p.text_muted, clip);
                }
            }
            if show_reset {
                draw_reset(app, frame, row.setting, (end, row.row), clip);
            }
            if let Some(error) = error {
                let right = row.control.x - 12.0;
                let room = (right - end - 16.0 - reset_room).max(0.0);
                let font = Font::ui(app.fonts.ui_small);
                if room >= frame.measure(font, "…") {
                    let error = ellipsize(frame, &error, app.fonts.ui_small, room);
                    let at = right - frame.measure(font, &error);
                    ui_text_small(frame, app, at, row.row, &error, p.error, clip);
                }
            }
        }
    }

    match row.setting.control() {
        SettingControl::Font => draw_field(app, frame, row, clip),
        // 程序路径、接口地址等填写的文本没有可选的菜单，始终绘制为输入框。
        SettingControl::Command if editing || row.setting.is_text_field() => {
            draw_field(app, frame, row, clip)
        }
        SettingControl::Command => {
            let (text, dim) = match app.settings.tool_row(row.setting) {
                Some(r) => (r.tool.clone(), r.unset),
                None if row.setting == Setting::Proxy => (app.proxy_text(), false),
                None if row.setting == Setting::TerminalShell => match app.configured_shell() {
                    Some(shell) => (shell.name, false),
                    None => (t!("settings-terminal-shell-default").to_owned(), false),
                },
                None if row.setting == Setting::HostShell => (app.host_shell_text(), false),
                None => (t!("format-tool-auto").to_owned(), false),
            };
            let hovered = app.settings.hover == Some(SettingsPart::Field(row.setting));
            super::controls::popup_value(app, frame, row.control, &text, dim, hovered, clip);
            None
        }
        SettingControl::Choice => {
            let (text, dim) = app.choice_text(row.setting);
            super::controls::popup_value(app, frame, row.control, &text, dim, hovered, clip);
            None
        }
        SettingControl::Switch => {
            draw_switch(app, frame, row, clip);
            None
        }
        SettingControl::Action if editing => draw_field(app, frame, row, clip),
        SettingControl::Action | SettingControl::Search | SettingControl::Checks => None,
        SettingControl::Link => {
            draw_link(app, frame, row, clip);
            None
        }
        SettingControl::Preview => {
            if let Some(theme) = &app.settings.theme_preview {
                draw_import_preview(app, frame, row.row, clip, theme);
            }
            None
        }
        SettingControl::Product => {
            draw_product(app, frame, row, clip);
            None
        }
        SettingControl::Button if row.setting == Setting::KeyMatches => {
            let count = crate::keymap::count_matches(app.settings.search.text());
            let label = t!("settings-key-matches-show", count = count);
            let role = ButtonRole::Normal;
            draw_action_button(app, frame, row.control, &label, role, true, hovered);
            None
        }
        SettingControl::Button
            if matches!(
                row.setting,
                Setting::OpenConfig
                    | Setting::DefaultApps
                    | Setting::ExportSettings
                    | Setting::ImportSettings
                    | Setting::GitTrustedRepo(_)
                    | Setting::GitClearTrustedRepos
            ) =>
        {
            let label = match row.setting {
                Setting::OpenConfig => t!("settings-open-config-button"),
                Setting::DefaultApps => t!("settings-default-apps-button"),
                Setting::ExportSettings => t!("settings-export-button"),
                Setting::ImportSettings => t!("settings-import-button"),
                Setting::GitTrustedRepo(_) => t!("settings-git-trust-revoke"),
                Setting::GitClearTrustedRepos => t!("settings-git-trust-clear-button"),
                _ => "",
            };
            draw_action_button(
                app,
                frame,
                row.control,
                label,
                ButtonRole::Normal,
                true,
                hovered,
            );
            None
        }
        SettingControl::Button => {
            // 不支持应用内更新时说明行已写明原因，不显示按钮；正在检查、下载时按钮变淡。找到
            // 新版本以后按钮接着更新（见 `App::update_action`）。
            use crate::app::UpdateAction;
            let action = app.update_action();
            if action != UpdateAction::None {
                let enabled = !matches!(action, UpdateAction::Busy | UpdateAction::Downloading);
                let label = action.label();
                let role = ButtonRole::Normal;
                draw_action_button(app, frame, row.control, label, role, enabled, hovered);
            }
            None
        }
        SettingControl::Stepper => {
            draw_stepper(app, frame, row, clip);
            None
        }
        SettingControl::Themes => {
            draw_mode(app, frame, row, clip);
            None
        }
        SettingControl::ThemeList => {
            draw_theme_grid(app, frame, row, clip);
            None
        }
        SettingControl::AppIcons => {
            draw_icon_grid(app, frame, row, clip);
            None
        }
    }
}

/// 绘制组下方的文字按钮，放不下的标签从末尾截断。
fn draw_action(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let button = ActionButton::new(row.setting, &app.settings.listed);
    let rect = row.row;
    let size = app.fonts.ui;
    let color = if row.setting == Setting::CancelTheme {
        if app.settings.hover == Some(SettingsPart::Action(row.setting)) {
            app.palette.text
        } else {
            app.palette.text_muted
        }
    } else {
        app.palette.accent
    };
    if button.plus {
        let center = (rect.x + SETTINGS_INSET, icon_center_y(app, rect, size));
        icons::plus(frame, center, ActionButton::PLUS, color, clip);
    }

    let x = rect.x + button.text_inset();
    let room = rect.right() - SETTINGS_INSET - x;
    let label = truncate_end(frame, button.label, size, room);
    let x = if row.setting.heading_action() {
        rect.right() - SETTINGS_INSET - frame.measure(Font::ui(size), &label)
    } else {
        x
    };
    ui_text(frame, app, x, rect, &label, color, clip);
}

/// 使用导入后实际采用的配色绘制代码、行号和选区。预览不修改窗口或编辑器的主题。
fn draw_import_preview(
    app: &App,
    frame: &mut Frame<'_>,
    row: Rect,
    clip: Rect,
    theme: &crate::theme::vscode::Import,
) {
    let p = &theme.palette;
    let area = row.inset(SETTINGS_INSET, 4.0);
    let title = Rect::new(area.x, area.y, area.w, 20.0);
    ui_text(
        frame,
        app,
        area.x,
        title,
        &theme.name,
        app.palette.text,
        clip,
    );
    let code = Rect::new(area.x, title.bottom() + 2.0, area.w, 48.0);
    frame.rect_clipped(code, RADIUS_ROW, p.editor_bg, clip);
    let mut line = Rect::new(code.x + 8.0, code.y + 4.0, code.w - 16.0, 20.0);
    let font = Font::ui(app.fonts.ui_small);
    for (i, parts) in [
        &[("// sample", p.syntax_comment)][..],
        &[
            ("function ", p.syntax_keyword),
            ("greet", p.syntax_function),
            ("() { ", p.syntax_text),
            ("return ", p.syntax_keyword),
            ("\"hi\"", p.syntax_string),
            ("; }", p.syntax_text),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        ui_text_small(
            frame,
            app,
            line.x,
            line,
            if i == 0 { "1" } else { "2" },
            if i == 0 {
                p.gutter_text
            } else {
                p.gutter_text_current
            },
            clip,
        );
        let mut x = line.x + 24.0;
        for &(word, color) in parts {
            if word == "\"hi\"" {
                let selection = Rect::new(x, line.y, frame.measure(font, word), line.h);
                frame.rect_clipped(selection, 0.0, p.selection, clip);
            }
            x = ui_text_small(frame, app, x, line, word, color, clip);
        }
        line.y += line.h;
    }
    if theme.skipped > 0 {
        let note = t!("theme-import-skipped", count = theme.skipped);
        let at = Rect::new(area.x, code.bottom() + 2.0, area.w, 20.0);
        let note = ellipsize(frame, &note, app.fonts.ui_small, area.w);
        ui_text_small(frame, app, area.x, at, &note, app.palette.text_muted, clip);
    }
}

/// 改过的设置项在名称后面用淡色写「恢复默认」，并记录位置用于悬停和点击。`end`
/// 是名称的末尾，`line` 是名称所在的一行。鼠标悬停时文字换成强调色。
fn draw_reset(
    app: &mut App,
    frame: &mut Frame<'_>,
    setting: Setting,
    (end, line): (f32, Rect),
    clip: Rect,
) {
    if !app.settings.changed.contains(&setting) {
        return;
    }
    let p = &*app.palette;
    let hovered = app.settings.hover == Some(SettingsPart::Reset(setting));
    let focused = matches!(setting, Setting::PluginValue(plugin, index, kind)
        if app.settings.keyboard && app.focus == Focus::Settings
            && app.settings.selected == Setting::PluginReset(plugin, index, kind));
    let color = if hovered || focused {
        p.accent
    } else {
        p.text_dim
    };
    let x = end + 10.0;
    let label = app.reset_label(setting);
    let last = if matches!(setting, Setting::PluginValue(..)) {
        ui_text_small(frame, app, x, line, label, color, clip)
    } else {
        ui_text(frame, app, x, line, label, color, clip)
    };
    let hit = Rect::new(x - 4.0, line.y, last - x + 8.0, line.h);
    if focused {
        outline(frame, p.accent, hit.inset(0.0, 3.0), RADIUS_ROW, clip);
    }
    app.hits.reset_links.push((setting, hit));
}

/// 绘制「关于」页的链接：右对齐的显示名后跟外链箭头。
///
/// 悬停时只在内容处铺悬停底色（[`crate::layout::value_area`]），点击范围与之相同。
fn draw_link(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let text = crate::layout::about_value(row.setting).unwrap_or_default();
    let text_w = frame.measure(Font::ui(app.fonts.ui), &text);
    let icon_w = crate::layout::LINK_ICON_W;
    let area = crate::layout::value_area(row.control, text_w + icon_w);
    if app.settings.hover == Some(SettingsPart::Link(row.setting)) {
        frame.rect_clipped(area, RADIUS_ROW, p.hover, clip);
    }
    let right = area.right() - SETTINGS_GLYPH_PAD;
    let center = (right - 4.5, area.y + area.h / 2.0);
    icons::external(frame, center, p.text_dim, clip);
    ui_text(
        frame,
        app,
        right - icon_w - text_w,
        area,
        &text,
        p.text_muted,
        clip,
    );
}

/// 绘制「关于」页顶部的产品信息：应用图标、名称、产品说明和版本号，水平居中（[`ProductParts`]）。
///
/// 图标按当前缩放从应用图标的 SVG 渲染，与屏幕像素一一对应；该页刚显示时逐层出现
/// （[`App::track_about_logo`]）。版本号点击复制，悬停时只在文字处
/// 铺悬停底色。
fn draw_product(app: &mut App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let parts = ProductParts::new(row.row);
    let size = (SETTINGS_LOGO * frame.scale()).round() as u32;
    let logo = parts.logo;
    // 逐层出现期间每帧渲染一张；完整之后用留存的应用图标。
    let built;
    let pixels: &[u8] = match app.about_logo_build() {
        Some(build) if build < 1.0 => {
            built = crate::app::setup::logo_frame(app.app_icon(), size, build);
            &built
        }
        _ => app.product_logo(size),
    };
    frame.pixels((logo.x, logo.y), size, size, pixels, clip);

    // 名称比界面文字大 7 点，随界面字号一同缩放。
    let name_size = app.fonts.ui + 7.0;
    let name = crate::layout::PRODUCT_NAME;
    let w = frame.measure(Font::ui(name_size), name);
    let x = (parts.name.x + (parts.name.w - w) / 2.0).round();
    label(frame, app, name_size, (x, parts.name), name, p.text, clip);

    let tagline = crate::layout::tagline();
    let tagline_w = frame.measure(Font::ui(app.fonts.ui_small), tagline);
    let icon_w = crate::layout::LINK_ICON_W;
    let area = parts.tagline_area(tagline_w + icon_w);
    if app.settings.hover == Some(SettingsPart::WincSite) {
        frame.rect_clipped(area, RADIUS_ROW, p.hover, clip);
    }
    let right = area.right() - 10.0;
    let center = (right - 4.5, area.y + area.h / 2.0);
    icons::external(frame, center, p.text_dim, clip);
    ui_text_small(
        frame,
        app,
        right - icon_w - tagline_w,
        area,
        tagline,
        p.text_muted,
        clip,
    );

    let text = crate::layout::version_line();
    let w = frame.measure(Font::ui(app.fonts.ui), &text);
    let area = parts.version_area(w);
    if app.settings.hover == Some(SettingsPart::Copy(row.setting)) {
        frame.rect_clipped(area, RADIUS_ROW, p.hover, clip);
    }
    let x = (area.x + (area.w - w) / 2.0).round();
    ui_text(frame, app, x, area, &text, p.text_muted, clip);
}

/// 找到新版本 `version` 时的说明：不由应用自己更新的安装写明从哪里取得。
fn found_text(version: &str) -> String {
    #[cfg(not(target_os = "macos"))]
    {
        use crate::updates::Delivery;
        match crate::updates::delivery() {
            Some(Delivery::Download) => {
                return t!("settings-updates-found-download", version = version);
            }
            Some(Delivery::Pacman) => {
                return t!("settings-updates-found-pacman", version = version);
            }
            Some(Delivery::Scoop) => {
                return t!("settings-updates-found-scoop", version = version);
            }
            _ => {}
        }
    }
    t!("settings-updates-found", version = version)
}

/// 「关于」页「更新」一行下方的状态文字和颜色；也是状态栏更新按钮的悬停提示（见
/// `status::update_tooltip`）。
pub(in crate::view) fn update_status(app: &App) -> (String, Color) {
    use crate::winc::UpdateState;
    let p = &*app.palette;
    match &*app.link.shared.update_state.borrow() {
        UpdateState::Off => (t!("settings-updates-off").to_owned(), p.text_muted),
        UpdateState::Idle => (t!("settings-updates-idle").to_owned(), p.text_muted),
        UpdateState::Checking => (t!("settings-updates-checking").to_owned(), p.text_muted),
        UpdateState::Latest => (t!("settings-updates-latest").to_owned(), p.text_muted),
        UpdateState::Found(version) => (found_text(version), p.accent),
        UpdateState::Failed(None) => (t!("settings-updates-failed").to_owned(), p.text_muted),
        UpdateState::Failed(Some(failure)) => (
            t!(
                "settings-updates-failed-because",
                reason = failure.message()
            ),
            p.text_muted,
        ),
        UpdateState::Downloading(version, percent) => (
            t!(
                "settings-updates-downloading",
                version = version.as_str(),
                percent = *percent
            ),
            p.text_muted,
        ),
        UpdateState::Ready(version) => (
            t!("settings-updates-ready", version = version.as_str()),
            p.accent,
        ),
        UpdateState::InstallFailed(error) => (
            t!("settings-updates-install-failed", error = error.as_str()),
            p.error,
        ),
    }
}

/// 返回两行高的设置行中，名称所在的行和下方说明所在的行。
fn two_lines(row: Rect) -> (Rect, Rect) {
    let top = Rect::new(row.x, row.y + 5.0, row.w, 26.0);
    let bottom = Rect::new(row.x, top.bottom() - 2.0, row.w, 20.0);
    (top, bottom)
}

/// 绘制一种语言名称下方的说明行：工具是如何确定的（指定了命令时为命令本身），其后是警告，
/// 可安装的工具再跟一个「安装方法…」链接。
///
/// 空间不足时先截短前面的说明文本，警告本身放不下时在末尾截短。说明为空时警告从行首开始。
fn draw_tool_detail(app: &mut App, frame: &mut Frame<'_>, setting: Setting, line: Rect) {
    let p = &*app.palette;
    let Some(row) = app.settings.tool_row(setting) else {
        return;
    };
    let size = app.fonts.ui_small;
    let link = match setting {
        Setting::LspCommand(..) if !app.terminal_enabled() => t!("lsp-install-with-terminal"),
        Setting::LspCommand(..) => t!("lsp-install"),
        _ => t!("format-install-link"),
    };
    // 说明、警告、链接之间的间距（逻辑像素）。
    const GAP: f32 = 10.0;

    let link_w = if row.install.is_empty() {
        0.0
    } else {
        GAP + frame.measure(Font::ui(size), link)
    };
    let gap = if row.detail.is_empty() { 0.0 } else { GAP };
    let warning = (row.warning.as_ref())
        .map(|w| ellipsize(frame, w, size, (line.w - gap - 16.0 - link_w).max(0.0)));
    let warning_w = warning
        .as_ref()
        .map_or(0.0, |w| gap + 16.0 + frame.measure(Font::ui(size), w));
    let room = (line.w - warning_w - link_w).max(0.0);
    let detail = ellipsize(frame, &row.detail, size, room);
    let mut x = ui_text_small(frame, app, line.x, line, &detail, p.text_muted, line);

    if let Some(warning) = &warning {
        x += gap;
        let icon = (x + 6.0, icon_center_y(app, line, size) - 0.5);
        icons::warning(frame, icon, p.warning, line);
        x = ui_text_small(frame, app, x + 16.0, line, warning, p.warning, line);
    }
    if !row.install.is_empty() {
        x += GAP;
        let end = ui_text_small(frame, app, x, line, link, p.accent, line);
        let hit = Rect::new(x - 2.0, line.y, end - x + 4.0, line.h);
        if app.settings.hover == Some(SettingsPart::Install(setting)) {
            let underline = Rect::new(x, (line.bottom() - 4.0).round(), end - x, 1.0);
            frame.rect_clipped(underline, 0.0, p.accent, line);
        }
        app.hits.install_links.push((setting, hit));
    }
}

/// 绘制字体名和正在输入的格式化命令：平时是右对齐的一段文本（未设置时显示「系统默认」），
/// 悬停时铺输入框底色，点击后变成输入框，外圈为强调色（字体名无效时为错误色）。
///
/// 正在编辑时返回光标矩形，否则返回 `None`。
fn draw_field(app: &mut App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) -> Option<Rect> {
    let p = &*app.palette;
    let rect = row.control;
    let editing = matches!(&app.settings.editing, Some((s, _)) if *s == row.setting);
    let hovered = app.settings.hover == Some(SettingsPart::Field(row.setting));
    let font = row.setting.control() == SettingControl::Font;
    let browse = row.setting.is_plugin_path();
    let on_menu = (font && app.settings.hover == Some(SettingsPart::FontMenu(row.setting)))
        || (browse && app.settings.hover == Some(SettingsPart::Browse(row.setting)));
    let hovered = hovered || on_menu;
    let plugin_placeholder = app
        .plugin_value_placeholder(row.setting)
        .unwrap_or_default()
        .to_owned();
    let latex_auto = app.latex_tool_label();
    let (configured, placeholder) = match row.setting {
        Setting::PluginValue(..) | Setting::GithubToken => (
            app.plugin_value_text(row.setting)
                .filter(|text| !text.is_empty())
                .map(|text| text.replace('\n', " ⏎ ")),
            plugin_placeholder.as_str(),
        ),
        Setting::UiFont => (app.config.ui_font.clone(), t!("settings-font-default")),
        Setting::TerminalFont => (
            app.config.terminal_font.clone(),
            t!("settings-terminal-font-default"),
        ),
        Setting::MarkdownFont => (
            app.config.markdown_font.clone(),
            t!("settings-markdown-font-default"),
        ),
        Setting::FormatCommand(_) | Setting::FixCommand(_) => {
            (None, t!("settings-command-placeholder"))
        }
        Setting::LspCommand(..) => (None, t!("settings-lsp-command-placeholder")),
        Setting::TerminalShell | Setting::HostShell => {
            (None, t!("settings-terminal-shell-placeholder"))
        }
        Setting::RemoteServerDir => (app.host_value(row.setting), "~/.forge-server"),
        Setting::RemoteEnv(_) => (app.host_value(row.setting), ""),
        Setting::AddRemoteEnv => (None, t!("settings-host-env-placeholder")),
        Setting::HostServerDir => (
            app.host_value(row.setting),
            app.config
                .remote_server_dir
                .as_deref()
                .unwrap_or("~/.forge-server"),
        ),
        Setting::HostEnv(_) => (app.host_value(row.setting), ""),
        Setting::AddHostEnv => (None, t!("settings-host-env-placeholder")),
        Setting::Proxy => (None, t!("settings-proxy-placeholder")),
        Setting::AiHeader(name) => (app.config.ai_headers.get(name).cloned(), ""),
        Setting::AddAiHeader => (None, t!("settings-ai-header-placeholder")),
        Setting::GitPath => (app.config.git_path.clone(), t!("settings-git-path-auto")),
        Setting::LatexPath => (app.config.latex_path.clone(), latex_auto.as_str()),
        Setting::DebugAdapter(name) => (
            app.config.debug_adapters.get(name).cloned(),
            (winc_lsp::dap::ADAPTERS.iter())
                .find(|adapter| adapter.name == name)
                .map_or("", |adapter| adapter.commands[0]),
        ),
        Setting::TerminalStartFolder => (
            app.config.terminal_start_folder.clone(),
            t!("settings-terminal-start-folder-default"),
        ),
        Setting::MarkdownImageFolder => (
            app.config.markdown_image_folder.clone(),
            t!("settings-markdown-image-folder-default"),
        ),
        Setting::MarkdownImageName => (
            app.config.markdown_image_name.clone(),
            t!("settings-markdown-image-name-default"),
        ),
        Setting::EditorRulers => (
            crate::app::rulers_text(&app.config.editor_rulers),
            t!("settings-editor-rulers-none"),
        ),
        Setting::WordSeparators => (
            app.config.word_separators.clone(),
            winc_core::movement::DEFAULT_WORD_SEPARATORS,
        ),
        Setting::FilesExclude => (
            crate::app::exclude_text(&app.config.files_exclude),
            t!("settings-files-exclude-none"),
        ),
        Setting::AiBaseUrl => (
            app.config.ai_base_url.clone(),
            t!("settings-ai-base-url-default"),
        ),
        Setting::AiModel => (app.config.ai_model.clone(), t!("settings-ai-model-unset")),
        Setting::AiReasoningEffort => (
            app.config.ai_reasoning_effort.clone(),
            t!("settings-ai-effort-unset"),
        ),
        // 密钥不显示明文，只显示末尾几位，用于区分不同的密钥。
        Setting::AiApiKey => (
            app.config.ai_api_key.as_deref().map(masked),
            t!("settings-ai-api-key-unset"),
        ),
        _ => (app.config.editor_font.clone(), t!("settings-font-default")),
    };
    // 字体和路径输入框的文字不进入右端的按钮。
    let area = if font || browse {
        let button = crate::layout::font_menu_button(rect);
        Rect::new(
            rect.x + 10.0,
            rect.y,
            (button.x - rect.x - 10.0).max(0.0),
            rect.h,
        )
    } else {
        rect.inset(10.0, 0.0)
    };
    let draw_arrows = |app: &App, frame: &mut Frame<'_>| {
        if font {
            let arrows = (
                rect.right() - SETTINGS_GLYPH_PAD - 3.0,
                rect.y + rect.h / 2.0,
            );
            icons::up_down(frame, arrows, app.palette.text_dim, clip);
        }
        if browse {
            let button = crate::layout::font_menu_button(rect);
            let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
            icons::more(frame, center, app.palette.text_dim, clip);
        }
    };

    if editing {
        let ring = if matches!(&app.settings.error, Some((s, _)) if *s == row.setting) {
            p.error
        } else {
            p.accent
        };
        frame.rect_clipped(rect.inset(-1.5, -1.5), RADIUS_ROW + 1.5, ring, clip);
        frame.rect_clipped(rect, RADIUS_ROW, p.editor_bg, clip);

        let focused = app.focus == Focus::Setting;
        let (setting, mut field) = app.settings.editing.take().expect("刚刚判断过在编辑");
        let caret = if field.is_multiline() {
            let wrap = super::fields::wrap_area_field(app, frame, area.w, &mut field, focused);
            super::fields::draw_area_field(app, frame, area, &mut field, wrap, placeholder, focused)
        } else {
            draw_bar_field(app, frame, area, &mut field, placeholder, focused)
        };
        app.settings.editing = Some((setting, field));
        if on_menu {
            let button = crate::layout::font_menu_button(rect);
            frame.rect_clipped(button, RADIUS_ROW, p.hover, clip);
        }
        draw_arrows(app, frame);
        return caret;
    }

    if hovered {
        frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
    }

    // 未设置时显示的「系统默认」「跟随编辑器」是菜单中的一项，与其他取值同色。
    let text = configured.map_or(Cow::Borrowed(placeholder), Cow::Owned);
    let color = p.text_muted;
    let size = app.fonts.ui;
    // 字体列表只写第一个字体，其后的后备字体以淡色的「+N」计数；字体名放不下时截去末尾，文件
    // 路径从中间截短以保留文件名。
    let list = if font {
        winc_config::font_list(Some(&text))
    } else {
        Vec::new()
    };
    let (main, more) = match list.split_first() {
        Some((first, rest)) if !rest.is_empty() => (*first, format!(" +{}", rest.len())),
        Some((first, _)) => (*first, String::new()),
        None => (text.as_ref(), String::new()),
    };
    let more_w = frame.measure(Font::ui(size), &more);
    let room = (area.w - more_w).max(0.0);
    let path = main.contains(['/', '\\']);
    let main = if font && !path {
        truncate_end(frame, main, size, room)
    } else {
        ellipsize(frame, main, size, room)
    };
    let w = frame.measure(Font::ui(size), &main) + more_w;
    // 没有下拉按钮时文字的右缘与组内分隔线的右端对齐。
    let (right, area) = if font {
        (area.right(), area)
    } else {
        (rect.right() - SETTINGS_GLYPH_PAD, rect)
    };
    let x = right - w;
    let end = ui_text(frame, app, x, area, &main, color, area);
    if !more.is_empty() {
        ui_text(frame, app, end, area, &more, p.text_dim, area);
    }
    draw_arrows(app, frame);
    None
}

/// 绘制开关：圆角底色，开启时为强调色、圆钮在右侧，关闭时为灰色、圆钮在左侧。
///
/// 刚切换时圆钮滑到另一侧，强调色随之淡入或淡出。
fn draw_switch(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let track = row.control;
    let on = if app.switch_on(row.setting) { 1.0 } else { 0.0 };
    // 开启程度：0 为关闭，1 为开启，切换途中从原状态过渡到新状态。
    let t = match app.settings.switch_slide {
        Some((setting, clock)) if setting == row.setting => clock.between(1.0 - on, on),
        _ => on,
    };
    super::controls::switch(frame, p, track, t, clip);
}

/// 绘制数值步进控件：「− 13 ＋」。
///
/// 按钮平时没有底色，悬停时才有；到达可调范围的上下限时，对应一侧的按钮变淡。
fn draw_stepper(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let parts = StepperParts::new(row.control);
    let (value, at_min, at_max) = app.setting_value(row.setting);

    for (button, part, enabled) in [
        (parts.minus, SettingsPart::Decrease(row.setting), !at_min),
        (parts.plus, SettingsPart::Increase(row.setting), !at_max),
    ] {
        let hovered = enabled && app.settings.hover == Some(part);
        draw_button(frame, p, button, clip, hovered, false);

        let color = if enabled {
            p.text_muted
        } else {
            p.text_dim.alpha(p.text_dim.a * 0.5)
        };
        let c = center(button);
        match part {
            SettingsPart::Decrease(_) => icons::minus(frame, c, 8.0, color, clip),
            _ => icons::plus(frame, c, 8.0, color, clip),
        }
    }

    let w = frame.measure(Font::ui(app.fonts.ui), &value);
    let x = (parts.value.x + (parts.value.w - w) / 2.0).round();
    caps_label(
        frame,
        app,
        app.fonts.ui,
        (x, parts.value),
        &value,
        p.text,
        clip,
    );
}

/// 绘制「模式」：跟随系统、浅色、深色三段的分段控件，样式与顶栏的视图切换相同——一条底槽，
/// 选中的那一段凸起，悬停的那一段铺浅色。
fn draw_mode(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let track = row.control;
    // 凸起的那一段：换了模式时从原来那一段滑过来（宽度也跟着变），先绘制，字压在上面。
    let index = |choice: ThemeChoice| THEME_CHOICES.iter().position(|c| c.0 == choice);
    let slot = index(app.appearance.theme_choice)
        .map(|i| theme_segment(track, i))
        .map(|to| match app.settings.mode_slide {
            Some((from, clock)) => match index(from).map(|i| theme_segment(track, i)) {
                Some(from) => Rect::new(
                    clock.between(from.x, to.x),
                    to.y,
                    clock.between(from.w, to.w),
                    to.h,
                ),
                None => to,
            },
            None => to,
        });
    super::controls::segment_track(frame, p, track, p.group_bg, slot, clip);
    for (i, &(choice, label)) in THEME_CHOICES.iter().enumerate() {
        let label = label();
        let segment = theme_segment(track, i);
        let selected = app.appearance.theme_choice == choice;
        let hovered = app.settings.hover == Some(SettingsPart::Theme(choice));
        if hovered && !selected {
            frame.rect_clipped(segment, RADIUS_ROW, p.hover, clip);
        }
        let color = if selected || hovered {
            p.text
        } else {
            p.text_muted
        };
        let w = frame.measure(Font::ui(app.fonts.ui_small), label);
        let x = (segment.x + (segment.w - w) / 2.0).round();
        ui_text_small(frame, app, x, segment, label, color, clip);
    }
}

/// 绘制浅色或深色主题的格子：每个主题一张小窗口缩略图（用它自己的配色绘制），下方是名称。
///
/// 选定的格子外圈是 2 像素的强调色，和缩略图之间隔一圈组底色；悬停的外圈是一道淡边。
/// 在缩略图 `body`（圆角 `radius`）外画选中或悬停外圈：外扩 `outer` 像素，内侧隔 1 像素组底色。
#[allow(clippy::too_many_arguments)]
fn draw_tile_ring(
    frame: &mut Frame<'_>,
    p: &Palette,
    body: Rect,
    radius: f32,
    outer: f32,
    selected: bool,
    hovered: bool,
    clip: Rect,
) {
    let ring = if selected {
        Some(p.accent)
    } else if hovered {
        Some(p.text_dim)
    } else {
        None
    };
    if let Some(ring) = ring {
        frame.rect_clipped(body.inset(-outer, -outer), radius + outer, ring, clip);
        frame.rect_clipped(body.inset(-1.0, -1.0), radius + 1.0, p.group_bg, clip);
    }
}

/// 在格子 `tile` 的缩略图 `thumb` 下方水平居中绘制截断后的名称。
fn draw_tile_label(
    app: &App,
    frame: &mut Frame<'_>,
    tile: Rect,
    thumb: Rect,
    text: &str,
    selected: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let name = Rect::new(tile.x, thumb.bottom() + 4.0, tile.w, tile.h - thumb.h - 4.0);
    let color = if selected { p.text } else { p.text_muted };
    let label = truncate_end(frame, text, app.fonts.ui_small, name.w);
    let w = frame.measure(Font::ui(app.fonts.ui_small), &label);
    let x = (name.x + (name.w - w) / 2.0).round();
    ui_text_small(frame, app, x, name, &label, color, name.intersect(clip));
}

fn draw_theme_grid(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let dark = row.setting == Setting::DarkTheme;
    let chosen = app.theme_slot(dark);
    for (i, theme) in app.appearance.themes.list(dark).iter().enumerate() {
        let tile = theme_tile(row.control, i);
        if tile.inset(-2.5, -2.5).intersect(clip).h <= 0.0 {
            continue;
        }
        let thumb = theme_thumb(tile);
        let selected = chosen == i;
        let hovered = app.settings.hover == Some(SettingsPart::NamedTheme(dark, i));
        draw_tile_ring(frame, p, thumb, THUMB_RADIUS, 2.5, selected, hovered, clip);
        mini_window(frame, &theme.palette, thumb, clip);
        // 缩略图自带一圈很淡的边，和组底色相近的缩略图（深色放在深色上）也有清楚的轮廓。
        outline(frame, p.popup_border, thumb, THUMB_RADIUS, clip);
        draw_tile_label(app, frame, tile, thumb, theme.name(), selected, clip);
    }
}

/// 绘制应用图标的各个款式：每个款式一个图标，下方是名称。
///
/// 图标按当前缩放从款式的 SVG 渲染，与屏幕像素一一对应，留存到关闭设置。选定的款式外圈是
/// 2 像素的强调色，和图标之间隔一圈组底色；悬停的外圈是一道淡边。
fn draw_icon_grid(app: &mut App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let palette = std::sync::Arc::clone(&app.palette);
    let chosen = app.app_icon();
    for (i, icon) in winc_config::AppIcon::ALL.into_iter().enumerate() {
        let tile = icon_tile(row.control, i);
        if tile.inset(-3.0, -3.0).intersect(clip).h <= 0.0 {
            continue;
        }
        let thumb = icon_thumb(tile);
        let size = (thumb.w * frame.scale()).round() as u32;
        let selected = chosen == icon;
        let hovered = app.settings.hover == Some(SettingsPart::AppIcon(icon));
        // 图标四周有透明边，圆环贴着可见的底板画。
        let margin = thumb.w * ICON_MARGIN;
        let body = thumb.inset(margin, margin);
        let radius = body.w * 222.0 / 920.0;
        draw_tile_ring(frame, &palette, body, radius, 3.0, selected, hovered, clip);
        frame.pixels(
            (thumb.x, thumb.y),
            size,
            size,
            app.icon_thumb(i, size),
            clip,
        );
        draw_tile_label(
            app,
            frame,
            tile,
            thumb,
            crate::layout::app_icon_label(icon),
            selected,
            clip,
        );
    }
}

/// 主题缩略图的圆角半径（逻辑像素）。
const THUMB_RADIUS: f32 = 6.0;

/// 绘制一个示意用的小窗口，用来预览一套配色：按主窗口的布局等比缩小，窗框底色上左边一张
/// 侧栏卡片、右边一张编辑区卡片；侧栏是几行文件名（一行选中），编辑区顶上一个当前标签，
/// 下面几行行号和带语法颜色的代码，其中一行是当前行、一行是新增的（铺差异的底色）。
fn mini_window(frame: &mut Frame<'_>, p: &Palette, rect: Rect, clip: Rect) {
    // 一行文字的粗细和行距按缩略图的高度定：缩略图按 66 逻辑像素高设计，`unit` 是一个设计单位
    // 的高度。
    let unit = rect.h / 66.0;
    let bar = (2.0 * unit).max(1.5);
    let pitch = 6.5 * unit;
    let pad = (4.0 * unit).round();
    let radius = 3.0 * unit;
    let line = |frame: &mut Frame<'_>, x: f32, y: f32, w: f32, color: Color| {
        frame.rect_clipped(Rect::new(x, y, w, bar), bar / 2.0, color, clip);
    };

    frame.rect_clipped(rect, THUMB_RADIUS, p.frame_bg, clip);
    let top = (8.0 * unit).round();
    let inner = Rect::new(
        rect.x + pad,
        rect.y + top,
        rect.w - pad * 2.0,
        rect.h - top - pad,
    );
    let side_w = (inner.w * 0.3).round();
    let side = Rect::new(inner.x, inner.y, side_w, inner.h);
    let editor = Rect::new(
        side.right() + pad,
        inner.y,
        inner.right() - side.right() - pad,
        inner.h,
    );
    frame.rect_clipped(side, radius, p.sidebar_bg, clip);
    frame.rect_clipped(editor, radius, p.editor_bg, clip);

    // 窗框顶上左边三个小圆点（窗口按钮的位置），用最淡的字色。
    for i in 0..3 {
        let d = 2.5 * unit;
        let dot = Rect::new(
            rect.x + pad + 1.0 + i as f32 * 4.5 * unit,
            rect.y + 3.0 * unit,
            d,
            d,
        );
        frame.rect_clipped(dot, d / 2.0, p.text_dim.alpha(0.6), clip);
    }

    // 文件树：第三行是选中的行，一行是改动的文件（Git 的修改色）。
    let rows: [(f32, Color); 6] = [
        (0.55, p.text_muted),
        (0.7, p.text_muted),
        (0.6, p.text),
        (0.75, p.git_modified),
        (0.5, p.text_muted),
        (0.65, p.git_added),
    ];
    for (i, (w, color)) in rows.into_iter().enumerate() {
        let y = side.y + 5.0 * unit + i as f32 * pitch;
        if i == 2 {
            let back = Rect::new(side.x + 2.0, y - 2.0 * unit, side.w - 4.0, bar + 4.0 * unit);
            frame.rect_clipped(back, 1.5 * unit, p.selected, clip);
        }
        let indent = if i == 0 { 0.0 } else { 3.0 * unit };
        line(
            frame,
            side.x + 4.0 * unit + indent,
            y,
            (side.w - 10.0 * unit) * w,
            color,
        );
    }

    // 标签栏：一个当前标签（主题的底色和细边）。
    let tab = Rect::new(
        editor.x + 3.0 * unit,
        editor.y + 3.0 * unit,
        (editor.w * 0.34).round(),
        7.0 * unit,
    );
    frame.rect_clipped(tab, 2.0 * unit, p.tab_edge, clip);
    frame.rect_clipped(tab.inset(0.5, 0.5), 2.0 * unit, p.tab_fill, clip);
    line(
        frame,
        tab.x + 3.0 * unit,
        tab.y + (tab.h - bar) / 2.0,
        tab.w - 6.0 * unit,
        p.text,
    );

    // 代码：行号一列，右边是几行有语法颜色的代码。第三行是当前行，第五行是新增的行。
    let gutter = editor.x + 4.0 * unit;
    let x0 = editor.x + 12.0 * unit;
    let room = editor.right() - 4.0 * unit - x0;
    let code: [(f32, &[(Color, f32)]); 6] = [
        (0.0, &[(p.syntax_comment, 0.55)]),
        (
            0.0,
            &[
                (p.syntax_keyword, 0.14),
                (p.syntax_function, 0.28),
                (p.syntax_text, 0.08),
            ],
        ),
        (
            0.1,
            &[
                (p.syntax_keyword, 0.1),
                (p.syntax_text, 0.12),
                (p.syntax_string, 0.32),
            ],
        ),
        (0.1, &[(p.syntax_property, 0.16), (p.syntax_builtin, 0.2)]),
        (0.1, &[(p.syntax_function, 0.2), (p.syntax_number, 0.08)]),
        (0.0, &[(p.syntax_text, 0.06)]),
    ];
    for (i, (indent, parts)) in code.into_iter().enumerate() {
        let y = tab.bottom() + 5.0 * unit + i as f32 * pitch;
        let band = Rect::new(editor.x, y - 2.0 * unit, editor.w, bar + 4.0 * unit);
        let number = if i == 2 {
            frame.rect_clipped(band, 0.0, p.current_line, clip);
            p.gutter_text_current
        } else if i == 4 {
            frame.rect_clipped(band, 0.0, p.diff_added.line, clip);
            let mark = Rect::new(gutter + 4.0 * unit, band.y, 1.0 * unit, band.h);
            frame.rect_clipped(mark, 0.0, p.diff_added.mark, clip);
            p.gutter_text
        } else {
            p.gutter_text
        };
        line(frame, gutter, y, 3.0 * unit, number);
        let mut x = x0 + indent * room;
        for &(color, w) in parts {
            let w = (w * room).round();
            line(frame, x, y, w, color);
            x += w + 2.0 * unit;
        }
    }
}

/// 绘制圆角矩形外沿 1 逻辑像素的细边。
///
/// 矩形内部已经绘制了内容，不能先铺边色再铺底色，因此用四条直线和四段圆弧描边。
fn outline(frame: &mut Frame<'_>, color: Color, rect: Rect, radius: f32, clip: Rect) {
    let inner = rect.inset(0.5, 0.5);
    let shapes = Stroke::rounded_rect(Rect::new(inner.x, inner.y, inner.w, inner.h), radius - 0.5);
    frame.stroke(&shapes, 1.0, color, clip);
}

/// 返回密钥 `key` 的显示文本：8 个圆点加末尾 4 个字符；不超过 8 个字符时只显示圆点。
fn masked(key: &str) -> String {
    let count = key.chars().count();
    let shown = if count > 8 { 4 } else { 0 };
    let tail: String = key.chars().skip(count - shown).collect();
    format!("{}{tail}", "•".repeat(8))
}
