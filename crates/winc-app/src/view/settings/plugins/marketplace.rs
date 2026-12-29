//! 插件市场与已安装插件的左右分栏视图（顶部分段标签 + 左列表 + 右详情）。

use cpui_render::{Font, Frame, Rect};
use winc_i18n::t;

use super::super::{center, draw_button, draw_switch, label, outline};
use crate::app::{App, Focus, MenuButton};
use crate::icons;
use crate::view::{
    ButtonRole, ScrollArea, draw_action_button, ellipsize, text_icon_center_y, truncate_end,
    ui_text, ui_text_small,
};
use winc_layout::{
    CommunityAction, CommunityView, DETAIL_PAD_X, DETAIL_PAD_Y, InstalledDetailTab,
    MarketDetailTab, PluginSplit, PluginTab, Setting, SettingRow, SettingsLayout, SettingsPart,
    plugin_category_label, settings_thumb,
};
use winc_theme::*;

/// 绘制顶部原生分段控件（市场 / 已安装 / 设置，与「外观 › 模式」一致）及右侧快捷操作按钮。
pub(crate) fn draw_tab_bar(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    split: &PluginSplit,
) {
    let p = &*app.palette;
    let bar = split.tab_bar;
    frame.rect(
        Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0),
        p.separator,
    );

    let slot_of = |tab: PluginTab| {
        split
            .tabs
            .iter()
            .find(|&&(candidate, _)| candidate == tab)
            .map(|&(_, rect)| rect)
    };
    let slot = slot_of(split.tab).map(|to| match app.settings.plugin_tab_slide {
        Some((from, clock)) => slot_of(from).map_or(to, |from| slide_rect(from, to, clock)),
        None => to,
    });
    crate::view::controls::segment_track(frame, p, split.tab_track, p.editor_bg, slot, bar);

    for &(tab, rect) in &split.tabs {
        let active = split.tab == tab;
        let hovered = app.settings.hover == Some(SettingsPart::PluginTab(tab));
        if hovered && !active {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, bar);
        }
        let color = if active || hovered {
            p.text
        } else {
            p.text_muted
        };
        let text = tab.label(app.settings.listed.plugins);
        let w = frame.measure(Font::ui(app.fonts.ui_small), &text);
        let x = (rect.x + (rect.w - w) / 2.0).round();
        ui_text_small(frame, app, x, rect, &text, color, bar);
    }

    if let Some(row) = layout.row(Setting::CommunityRefresh) {
        super::draw_community_refresh(app, frame, row, bar);
    }
    if let Some(row) = layout.row(Setting::PluginCategory) {
        draw_category_button(app, frame, row, bar);
    }
    if let Some(row) = layout.row(Setting::PluginUpdateAll) {
        let enabled = !app.plugin_update_all_running();
        let hovered = enabled && app.settings.hover == Some(SettingsPart::Action(row.setting));
        let fill = p.accent.alpha(if hovered { 0.22 } else { 0.14 });
        frame.rect_clipped(row.control, RADIUS_ROW, fill, bar);
        let text = t!("settings-plugin-update-all");
        let tw = frame.measure(Font::ui(app.fonts.ui), text);
        let tx = (center(row.control).0 - tw / 2.0).round();
        ui_text(
            frame,
            app,
            tx,
            row.control,
            text,
            p.accent,
            bar.intersect(row.control),
        );
    }
}

/// 绘制分类筛选按钮：文字是正在筛选的分类，右边是向下的箭头。按分类筛选时文字用强调色。
fn draw_category_button(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let rect = row.control;
    let chosen = app.settings.listed.plugin_category;
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    let open = app.overlays.menu_button == Some(MenuButton::PluginCategory);
    let fill = if hovered || open {
        p.selected_inactive
    } else {
        p.hover
    };
    frame.rect_clipped(rect, RADIUS_ROW, fill, clip);
    if app.settings.keyboard && app.settings.selected == row.setting && app.focus == Focus::Settings
    {
        outline(frame, p.accent, rect, RADIUS_ROW, clip);
    }
    let color = if chosen.is_some() { p.accent } else { p.text };
    let label = plugin_category_label(chosen);
    let text = ellipsize(frame, label, app.fonts.ui_small, (rect.w - 34.0).max(0.0));
    let end = ui_text_small(
        frame,
        app,
        rect.x + 10.0,
        rect,
        &text,
        color,
        clip.intersect(rect),
    );
    icons::chevron(
        frame,
        (end + 9.0, center(rect).1),
        6.5,
        icons::Direction::Down,
        p.text_muted,
        clip.intersect(rect),
    );
}

/// 把作者声明的分类连成一行文字，没有时为空。
fn category_text(categories: &[winc_config::plugin::Category]) -> String {
    let labels: Vec<_> = categories.iter().map(|category| category.label()).collect();
    labels.join(", ")
}

/// 绘制「市场」或「已安装」的完整分栏正文（左列表 + 右详情，或未加载/加载中/错误居中态），
/// 返回右侧内联设置输入框的 IME 光标矩形（若有）。
pub(crate) fn draw_split_body(
    app: &mut App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    split: &PluginSplit,
) -> Option<Rect> {
    draw_tab_bar(app, frame, layout, split);
    if split.list.w <= 0.0 {
        frame.within(split.detail, |frame| {
            draw_plugin_empty(app, frame, layout, split.detail);
        });
        return None;
    }

    let p = &*app.palette;
    frame.rect(
        Rect::new(split.list.right(), split.content.y, 1.0, split.content.h),
        p.separator,
    );

    frame.within(split.list, |frame| match split.tab {
        PluginTab::Marketplace => draw_community_list(app, frame, layout, split),
        PluginTab::Installed => draw_installed_list(app, frame, layout, split),
        PluginTab::Settings => {}
    });

    // 左侧列表滚动条。
    let thumb = settings_thumb(split.list, app.settings.scroll, layout.max_scroll());
    let look = app.scrollbar_look(
        ScrollArea::Settings,
        app.settings.selected.page() as u64,
        app.settings.scroll,
        thumb.map(|_| split.list),
    );
    if let Some(thumb) = thumb
        && look.opacity > 0.0
    {
        let color = look.color(app.palette.scrollbar, app.palette.scrollbar_active);
        frame.rounded(thumb, 2.0, color);
    }

    let fade = app
        .settings
        .plugin_detail_fade
        .as_ref()
        .map_or(1.0, crate::app::animation::Clock::progress);
    let mut caret = None;
    frame.within(split.detail, |frame| {
        frame.with_opacity(fade, |frame| match split.tab {
            PluginTab::Marketplace => draw_community_detail(app, frame, split),
            PluginTab::Installed => caret = draw_installed_detail(app, frame, split),
            PluginTab::Settings => {}
        });
    });
    caret
}

/// 官方插件保留认证图标，详情有足够空间显示完整名称时再补充文字。
fn draw_market_title(
    app: &App,
    frame: &mut Frame<'_>,
    item: &winc_layout::CommunityPluginRow,
    line: Rect,
    detail: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let size = if detail {
        app.fonts.ui + 5.0
    } else {
        app.fonts.ui
    };
    let gap = if detail { 8.0 } else { 5.0 };
    let badge = t!("settings-plugin-official-badge");
    let icon_w = 12.0;
    let badge_w = if detail && item.official {
        icon_w + 4.0 + frame.measure(Font::ui(app.fonts.ui_small), badge)
    } else {
        icon_w
    };
    let show_label = detail
        && item.official
        && frame.measure(Font::ui(size), &item.title) + gap + badge_w <= line.w;
    let badge_w = if show_label { badge_w } else { icon_w };
    let official = item.official && line.w >= badge_w + gap + size;
    let reserve = if official { gap + badge_w } else { 0.0 };
    let title = truncate_end(frame, &item.title, size, (line.w - reserve).max(0.0));
    let clip = clip.intersect(line);
    let end = label(frame, app, size, (line.x, line), &title, p.text, clip);
    if official {
        let x = (end + gap).round();
        let cy = text_icon_center_y(app, line, size, &title);
        icons::done(frame, (x + icon_w / 2.0, cy), p.accent, clip);
        if show_label {
            ui_text_small(frame, app, x + icon_w + 4.0, line, badge, p.accent, clip);
        }
    }
}

fn draw_list_row_bg(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    selected: bool,
    hovered: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    if selected {
        frame.rect_clipped(rect, RADIUS_ROW, p.selected_inactive, clip);
    } else if hovered {
        frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
    }
}

fn draw_community_list(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    split: &PluginSplit,
) {
    let CommunityView::Loaded(items) = &app.settings.listed.community else {
        return;
    };
    let p = &*app.palette;
    let clip = split.list;

    for row in &layout.rows {
        let Setting::CommunityPlugin(index) = row.setting else {
            continue;
        };
        if row.row.bottom() < clip.y || row.row.y > clip.bottom() {
            continue;
        }
        let Some(item) = items.get(index) else {
            continue;
        };
        let selected = split.selected == Some(index);
        let hovered = app.settings.hover == Some(SettingsPart::CommunitySelect(index));
        draw_list_row_bg(app, frame, row.row, selected, hovered, clip);

        let left = row.row.x + 12.0;
        let right = row.row.right() - 10.0;
        let inner_w = (right - left).max(0.0);
        let line1 = Rect::new(left, row.row.y + 8.0, inner_w, 18.0);
        let version = ellipsize(frame, &item.version, app.fonts.ui_small, inner_w * 0.38);
        let version_x = right - frame.measure(Font::ui(app.fonts.ui_small), &version);
        ui_text_small(frame, app, version_x, line1, &version, p.text_dim, clip);
        let title_line = Rect {
            w: (version_x - 8.0 - left).max(0.0),
            ..line1
        };
        draw_market_title(app, frame, item, title_line, false, clip);

        // 第 2 行：单行简介（末尾省略，符合自然语言阅读习惯）。
        let line2 = Rect::new(left, row.row.y + 27.0, inner_w, 16.0);
        if !item.description.is_empty() {
            let desc = truncate_end(frame, &item.description, app.fonts.ui_small, inner_w);
            ui_text_small(frame, app, left, line2, &desc, p.text_muted, clip);
        }

        // 第 3 行：来源仓库，右侧状态（已安装 / 更新）。
        let line3 = Rect::new(left, row.row.y + 44.0, inner_w, 14.0);
        let status = match item.action {
            CommunityAction::Downloading | CommunityAction::Update(_) => {
                Some((item.action.label(), p.accent))
            }
            CommunityAction::Open(_) => Some((t!("settings-plugin-installed"), p.text_dim)),
            CommunityAction::Replace => Some((t!("settings-plugin-source-conflict"), p.text_muted)),
            CommunityAction::Install => None,
        };
        let status_w = if let Some((text, color)) = status {
            let text = truncate_end(frame, text, app.fonts.ui_small, inner_w);
            let w = frame.measure(Font::ui(app.fonts.ui_small), &text);
            ui_text_small(frame, app, right - w, line3, &text, color, line3);
            w + 8.0
        } else {
            0.0
        };
        if !item.full_name.is_empty() {
            let author = ellipsize(
                frame,
                &item.full_name,
                app.fonts.ui_small,
                (inner_w - status_w).max(0.0),
            );
            ui_text_small(frame, app, left, line3, &author, p.text_dim, clip);
        }
    }
}

fn draw_community_detail(app: &mut App, frame: &mut Frame<'_>, split: &PluginSplit) {
    let Some(selected) = split.selected else {
        app.settings.plugin_detail_max_scroll = 0.0;
        return;
    };
    let Some(item) = (match &app.settings.listed.community {
        CommunityView::Loaded(items) => items.get(selected).cloned(),
        _ => None,
    }) else {
        app.settings.plugin_detail_max_scroll = 0.0;
        return;
    };
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let detail = split.detail;
    let x = detail.x + DETAIL_PAD_X;
    let room = (detail.w - DETAIL_PAD_X * 2.0).max(0.0);

    let title_line = split.title_line;
    draw_market_title(app, frame, &item, title_line, true, detail);

    // 元信息行：可点击的 owner/repo ↗ 链接 · 版本 · 2026-11-20 · 分类。
    let meta_line = Rect::new(x, title_line.bottom() + 4.0, room, 18.0);
    let url = SettingsPart::CommunityUrl(selected);
    if let Some(repo) = split.action_rect(url) {
        let hovered = app.settings.hover == Some(url);
        let color = if hovered { p.accent } else { p.text_muted };
        let font = Font::ui(app.fonts.ui_small);
        let repo_label = format!("{} ↗", item.full_name);
        let text = ellipsize(frame, &repo_label, app.fonts.ui_small, repo.w);
        let end = ui_text_small(frame, app, x, repo, &text, color, repo);
        if hovered {
            frame.rect_clipped(
                Rect::new(x, repo.bottom() - 2.0, end - x, 1.0),
                0.0,
                p.accent.alpha(0.65),
                repo,
            );
        }
        let sep = "  ·  ";
        let mx = ui_text_small(
            frame,
            app,
            repo.right(),
            meta_line,
            sep,
            p.text_dim,
            meta_line,
        );
        let version = ellipsize(
            frame,
            &item.version,
            app.fonts.ui_small,
            (meta_line.right() - mx).max(0.0),
        );
        let mx = ui_text_small(frame, app, mx, meta_line, &version, p.text_muted, meta_line);
        let mut mx = mx;
        for extra in [item.pushed_at.clone(), category_text(&item.categories)] {
            let extra = format!("{sep}{extra}");
            if extra != sep && frame.measure(font, &extra) <= meta_line.right() - mx {
                mx = ui_text_small(frame, app, mx, meta_line, &extra, p.text_dim, meta_line);
            }
        }
    }

    // 操作栏（只保留主操作与 ⋯，去除与正文重复的文档按钮）。
    for &(rect, part) in &split.detail_actions {
        let hovered = app.settings.hover == Some(part);
        match part {
            SettingsPart::Action(Setting::CommunityPlugin(_)) => {
                let downloading = item.action == CommunityAction::Downloading;
                let busy = app.downloading_registry_plugin().is_some();
                if downloading && hovered {
                    draw_action_button(
                        app,
                        frame,
                        rect,
                        t!("common-cancel"),
                        ButtonRole::Normal,
                        true,
                        true,
                    );
                } else if downloading {
                    crate::view::draw_busy_pill(app, frame, rect, item.action.label());
                } else {
                    let role = match item.action {
                        CommunityAction::Open(_) | CommunityAction::Replace => ButtonRole::Normal,
                        CommunityAction::Install
                        | CommunityAction::Downloading
                        | CommunityAction::Update(_) => ButtonRole::Primary,
                    };
                    draw_action_button(
                        app,
                        frame,
                        rect,
                        item.action.label(),
                        role,
                        !busy,
                        hovered && !busy,
                    );
                }
            }
            SettingsPart::CommunityMenu(_) => {
                draw_button(frame, p, rect, detail, hovered, false);
                icons::more(
                    frame,
                    center(rect),
                    if hovered { p.text } else { p.text_muted },
                    detail,
                );
            }
            _ => {}
        }
    }

    // 原生分段子标签：「详情」 | 「仓库说明」。
    let active_sub = app.settings.listed.market_detail_tab;
    draw_sub_tabs(app, frame, split, detail, |part| match part {
        SettingsPart::MarketDetailTab(kind) => Some((
            active_sub == kind,
            match kind {
                MarketDetailTab::Readme => t!("settings-plugin-detail-readme"),
                MarketDetailTab::Contents => t!("settings-plugin-detail-contents"),
            },
        )),
        _ => None,
    });

    let scroll_area = split.detail_body();
    frame.rect(Rect::new(x, scroll_area.y - 1.0, room, 1.0), p.separator);
    let scroll = app.settings.plugin_detail_scroll;
    let start_y = scroll_area.y + 14.0 - scroll;
    let doc_state = app.market_readme(selected).cloned();
    let body_fade = app
        .settings
        .plugin_body_fade
        .as_ref()
        .map_or(1.0, crate::app::animation::Clock::progress);
    let mut y = start_y;
    frame.within(scroll_area, |frame| {
        frame.with_opacity(body_fade, |frame| {
            match &doc_state {
                Some(crate::app::CommunityInlineReadme::Ready(doc)) => {
                    y = super::markdown::draw_markdown_cached(
                        app,
                        frame,
                        x,
                        y,
                        room,
                        doc,
                        scroll_area,
                    );
                }
                state => {
                    let loading = matches!(state, Some(crate::app::CommunityInlineReadme::Loading));
                    if active_sub == MarketDetailTab::Readme
                        && !item.description.is_empty()
                        && room > 20.0
                    {
                        for line in winc_layout::wrap_text(&item.description, room, |text| {
                            frame.measure(Font::ui(app.fonts.ui), text)
                        }) {
                            ui_text(
                                frame,
                                app,
                                x,
                                Rect::new(x, y, room, 20.0),
                                line,
                                p.text,
                                scroll_area,
                            );
                            y += 20.0;
                        }
                        if loading {
                            y += 14.0;
                        }
                    }
                    if loading {
                        y = draw_readme_skeleton(app, frame, x, y, room, scroll_area);
                    } else if active_sub == MarketDetailTab::Contents {
                        let empty = t!("settings-plugin-community-overview-none");
                        ui_text_small(
                            frame,
                            app,
                            x,
                            Rect::new(x, y, room, 20.0),
                            empty,
                            p.text_muted,
                            scroll_area,
                        );
                        y += 24.0;
                    }
                }
            }
            y += DETAIL_PAD_Y;
        });
    });

    let content_h = (y - start_y) + 14.0;
    draw_detail_scrollbar(app, frame, scroll_area, scroll, content_h);
}

fn draw_installed_list(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    split: &PluginSplit,
) {
    let p = &*app.palette;
    let clip = split.list;

    for row in &layout.rows {
        let Setting::Plugin(index) = row.setting else {
            continue;
        };
        if row.row.bottom() < clip.y || row.row.y > clip.bottom() {
            continue;
        }
        let Some((name, warning)) = app.plugin_row(index) else {
            continue;
        };
        let selected = split.selected == Some(index);
        let hovered = app.settings.hover == Some(SettingsPart::PluginSelect(index));
        draw_list_row_bg(app, frame, row.row, selected, hovered, clip);

        let left = row.row.x + 12.0;
        let has_switch = app.plugin_has_switch(index);
        let title_right = if has_switch {
            row.control.x - 8.0
        } else {
            row.row.right() - 10.0
        };
        let line1 = Rect::new(left, row.row.y + 9.0, (title_right - left).max(0.0), 18.0);
        let title = ellipsize(frame, name, app.fonts.ui, line1.w);
        ui_text(frame, app, left, line1, &title, p.text, clip);

        if has_switch {
            draw_switch(app, frame, row, clip);
        }

        let detail = app
            .settings
            .listed
            .plugin_details
            .get(index)
            .map_or("", String::as_str);
        let line2 = Rect::new(
            left,
            row.row.y + 30.0,
            (row.row.right() - 10.0 - left).max(0.0),
            16.0,
        );
        // 详情中已有完整 ID，列表优先保留状态和版本。
        let summary = if frame.measure(Font::ui(app.fonts.ui_small), detail) > line2.w
            && let Some((summary, id)) = detail.rsplit_once(" · ")
            && app
                .settings
                .listed
                .plugin_details_page
                .get(index)
                .and_then(|info| info.id.as_deref())
                == Some(id)
        {
            summary
        } else {
            detail
        };
        let sub = truncate_end(frame, summary, app.fonts.ui_small, line2.w);
        let color = if warning {
            p.warning
        } else if sub.contains('→') {
            p.accent
        } else {
            p.text_muted
        };
        ui_text_small(frame, app, left, line2, &sub, color, clip);
    }
}

fn draw_installed_detail(
    app: &mut App,
    frame: &mut Frame<'_>,
    split: &PluginSplit,
) -> Option<Rect> {
    let Some(selected) = split.selected else {
        app.settings.plugin_detail_max_scroll = 0.0;
        return None;
    };
    let Some((name, warning)) = app.plugin_row(selected).map(|(n, w)| (n.to_owned(), w)) else {
        app.settings.plugin_detail_max_scroll = 0.0;
        return None;
    };
    let Some(info) = app
        .settings
        .listed
        .plugin_details_page
        .get(selected)
        .cloned()
    else {
        app.settings.plugin_detail_max_scroll = 0.0;
        return None;
    };
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let detail = split.detail;
    let x = detail.x + DETAIL_PAD_X;
    let room = (detail.w - DETAIL_PAD_X * 2.0).max(0.0);

    // 标题。
    let title_line = split.title_line;
    let title_size = app.fonts.ui + 5.0;
    let title = ellipsize(frame, &name, title_size, title_line.w);
    label(
        frame,
        app,
        title_size,
        (x, title_line),
        &title,
        p.text,
        title_line,
    );

    // 状态 · 版本 · ID · 分类。
    let meta_line = Rect::new(x, title_line.bottom() + 4.0, room, 18.0);
    let mut mx = x;
    let categories = category_text(&info.categories);
    for (i, text) in [
        Some(info.status.as_str()),
        info.version.as_deref(),
        info.id.as_deref(),
        Some(categories.as_str()).filter(|text| !text.is_empty()),
    ]
    .into_iter()
    .flatten()
    .enumerate()
    {
        if i > 0 {
            let sep = "  ·  ";
            if mx + frame.measure(Font::ui(app.fonts.ui_small), sep) + app.fonts.ui_small
                > meta_line.right()
            {
                break;
            }
            mx = ui_text_small(frame, app, mx, meta_line, sep, p.text_dim, meta_line);
        }
        let color = if i == 0 {
            if warning {
                p.warning
            } else if info.on {
                p.git_added
            } else {
                p.text_muted
            }
        } else {
            p.text_muted
        };
        let chunk = ellipsize(frame, text, app.fonts.ui_small, (x + room - mx).max(0.0));
        mx = ui_text_small(frame, app, mx, meta_line, &chunk, color, meta_line);
    }

    // 更新与更多操作。
    for &(rect, part) in &split.detail_actions {
        let hovered = app.settings.hover == Some(part);
        match part {
            SettingsPart::PluginUpdate(_) => {
                draw_action_button(
                    app,
                    frame,
                    rect,
                    t!("settings-plugin-update"),
                    ButtonRole::Primary,
                    true,
                    hovered,
                );
            }
            SettingsPart::PluginMenu(index) => {
                super::draw_plugin_menu(app, frame, index, rect, detail)
            }
            _ => {}
        }
    }

    // 原生分段子标签：「概览」 | 「设置」 | 「快捷键」 | 「运行记录」。
    draw_sub_tabs(app, frame, split, detail, |part| match part {
        SettingsPart::InstalledDetailTab(kind) => Some((split.installed_tab == kind, kind.label())),
        _ => None,
    });

    let scroll_area = split.detail_body();
    frame.rect(Rect::new(x, scroll_area.y - 1.0, room, 1.0), p.separator);
    let scroll = app.settings.plugin_detail_scroll;

    let body_fade = app
        .settings
        .plugin_body_fade
        .as_ref()
        .map_or(1.0, crate::app::animation::Clock::progress);

    // 非「概览」子标签：直接在右侧详情区绘制原生设置/快捷键/运行记录分组。
    if split.installed_tab != InstalledDetailTab::Overview {
        let mut caret = None;
        frame.within(scroll_area, |frame| {
            frame.with_opacity(body_fade, |frame| {
                for (rect, heading) in &split.detail_headings {
                    ui_text_small(
                        frame,
                        app,
                        rect.x,
                        *rect,
                        heading,
                        p.text_dim,
                        rect.intersect(scroll_area),
                    );
                }
                for &group in &split.detail_groups {
                    frame.rect_clipped(group, RADIUS_CARD, p.group_bg, scroll_area);
                }
                for &line in &split.detail_separators {
                    frame.rect_clipped(line, 0.0, p.separator, scroll_area);
                }
                for row in &split.detail_rows {
                    if row.row.bottom() < scroll_area.y || row.row.y > scroll_area.bottom() {
                        continue;
                    }
                    let row_caret = if !app.setting_editable(row.setting) {
                        frame.with_opacity(0.65, |frame| {
                            super::super::draw_row(app, frame, row, scroll_area, false)
                        })
                    } else {
                        super::super::draw_row(app, frame, row, scroll_area, false)
                    };
                    caret = caret.or(row_caret);
                }
            });
        });
        draw_detail_scrollbar(app, frame, scroll_area, scroll, split.detail_content_h);
        return caret;
    }

    // 「概览」子标签：简介、问题、提供内容与本地 Markdown 文档。
    let start_y = scroll_area.y + 14.0 - scroll;
    let detail_text = app
        .settings
        .listed
        .plugin_detail_text
        .get(selected)
        .cloned();
    let provides = app.settings.listed.plugin_provides.get(selected).cloned();
    let local_md = app.local_plugin_readme(selected).cloned();

    let mut y = start_y;
    frame.within(scroll_area, |frame| {
        frame.with_opacity(body_fade, |frame| {
            if let Some(text) = detail_text.as_deref().filter(|s| !s.is_empty()) {
                // 拆分主描述与附加元信息（来源、机密设置等），避免整段用 `·` 拼接成一坨文字。
                for (i, segment) in text.split(" · ").enumerate() {
                    if i == 0 && !segment.contains(": ") {
                        for line in winc_layout::wrap_text(segment, room, |s| {
                            frame.measure(Font::ui(app.fonts.ui), s)
                        }) {
                            let at = Rect::new(x, y, room, 20.0);
                            ui_text(frame, app, x, at, line, p.text, scroll_area);
                            y += 20.0;
                        }
                        y += 6.0;
                    } else {
                        for line in winc_layout::wrap_text(segment, room, |s| {
                            frame.measure(Font::ui(app.fonts.ui_small), s)
                        }) {
                            let at = Rect::new(x, y, room, SETTINGS_DESC_LINE);
                            ui_text_small(frame, app, x, at, line, p.text_muted, scroll_area);
                            y += SETTINGS_DESC_LINE;
                        }
                        y += 3.0;
                    }
                }
                y += 6.0;
            }

            for problem in &info.problems {
                let lines = winc_layout::wrap_text(problem, (room - 18.0).max(0.0), |s| {
                    frame.measure(Font::ui(app.fonts.ui_small), s)
                });
                icons::warning(
                    frame,
                    (x + 6.0, y + SETTINGS_DESC_LINE / 2.0),
                    p.warning,
                    scroll_area,
                );
                for line in lines {
                    let at = Rect::new(x + 18.0, y, (room - 18.0).max(0.0), SETTINGS_DESC_LINE);
                    ui_text_small(frame, app, x + 18.0, at, line, p.warning, scroll_area);
                    y += SETTINGS_DESC_LINE;
                }
                y += 4.0;
            }

            if let Some(list) = provides.as_deref().filter(|list| !list.is_empty()) {
                y += 6.0;
                ui_text_small(
                    frame,
                    app,
                    x,
                    Rect::new(x, y, room, SETTINGS_TITLE),
                    t!("settings-plugin-provides"),
                    p.text_dim,
                    scroll_area,
                );
                y += SETTINGS_TITLE;
                for line in list {
                    let at = Rect::new(x, y, room, 18.0);
                    let kind = ellipsize(frame, &line.label, app.fonts.ui_small, 96.0);
                    ui_text_small(frame, app, x, at, &kind, p.text_muted, scroll_area);
                    let summary = line.items.join("、");
                    let val =
                        ellipsize(frame, &summary, app.fonts.ui_small, (room - 104.0).max(0.0));
                    ui_text_small(frame, app, x + 104.0, at, &val, p.text, scroll_area);
                    y += 20.0;
                }
                y += 8.0;
            }

            if let Some(doc) = local_md.as_ref() {
                y += 4.0;
                frame.rect_clipped(Rect::new(x, y, room, 1.0), 0.0, p.separator, scroll_area);
                y += 14.0;
                y = super::markdown::draw_markdown_cached(app, frame, x, y, room, doc, scroll_area);
            }
            y += DETAIL_PAD_Y;
        });
    });

    let content_h = (y - start_y) + 16.0;
    draw_detail_scrollbar(app, frame, scroll_area, scroll, content_h);
    None
}

fn draw_plugin_empty(app: &App, frame: &mut Frame<'_>, layout: &SettingsLayout, area: Rect) {
    let p = &*app.palette;
    let cx = area.x + area.w / 2.0;

    if let Some(row) = layout
        .row(Setting::CommunityLoad)
        .or_else(|| layout.row(Setting::PluginStarter))
    {
        let (prompt, button) = if row.setting == Setting::PluginStarter {
            (
                app.plugin_catalog_problem()
                    .unwrap_or_else(|| Setting::PluginsEmpty.label()),
                t!("settings-plugin-tab-marketplace"),
            )
        } else {
            (t!("settings-plugin-community-prompt"), row.setting.label())
        };
        let prompt = ellipsize(frame, prompt, app.fonts.ui, row.row.w);
        let pw = frame.measure(Font::ui(app.fonts.ui), &prompt);
        ui_text(
            frame,
            app,
            (cx - pw / 2.0).round(),
            Rect::new(area.x, row.row.y, area.w, 20.0),
            &prompt,
            p.text_muted,
            area,
        );
        let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
        draw_action_button(
            app,
            frame,
            row.control,
            button,
            ButtonRole::Primary,
            true,
            hovered,
        );
    } else if let Some(row) = layout
        .row(Setting::CommunityStatus)
        .or_else(|| layout.row(Setting::PluginsEmpty))
    {
        let loading = row.setting == Setting::CommunityStatus
            && matches!(app.settings.listed.community, CommunityView::Loading);
        let text = if loading {
            t!("settings-plugin-community-loading")
        } else if app.settings.listed.plugins_filtered() {
            t!("settings-plugin-no-matches")
        } else {
            t!("settings-plugin-community-empty")
        };
        let tw = frame.measure(Font::ui(app.fonts.ui), text);
        if loading {
            let total_w = 20.0 + tw;
            let sx = (cx - total_w / 2.0).round();
            icons::refresh_turned(
                frame,
                (sx + 7.0, row.row.y + row.row.h / 2.0),
                icons::spin_turn(),
                p.text_muted,
                area,
            );
            ui_text(frame, app, sx + 20.0, row.row, text, p.text_muted, area);
        } else {
            ui_text(
                frame,
                app,
                (cx - tw / 2.0).round(),
                row.row,
                text,
                p.text_muted,
                area,
            );
        }
    } else if let Some(row) = layout.row(Setting::CommunityRetry) {
        let heading = t!("settings-plugin-error");
        let hw = frame.measure(Font::ui(app.fonts.ui), heading);
        let hx = (cx - (hw + 18.0) / 2.0).round();
        let top = Rect::new(area.x, row.row.y, area.w, 20.0);
        icons::warning(frame, (hx + 6.0, top.y + top.h / 2.0), p.warning, area);
        ui_text(frame, app, hx + 18.0, top, heading, p.warning, area);

        let message = match &app.settings.listed.community {
            CommunityView::Error(message) => message.as_str(),
            _ => "",
        };
        let mw = frame.measure(Font::ui(app.fonts.ui_small), message);
        let msg = ellipsize(frame, message, app.fonts.ui_small, (area.w - 48.0).max(0.0));
        let mx = (cx - mw.min((area.w - 48.0).max(0.0)) / 2.0).round();
        ui_text_small(
            frame,
            app,
            mx,
            Rect::new(area.x, row.control.y - 26.0, area.w, 18.0),
            &msg,
            p.text_muted,
            area,
        );

        let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
        draw_action_button(
            app,
            frame,
            row.control,
            t!("settings-plugin-community-retry"),
            ButtonRole::Normal,
            true,
            hovered,
        );
    }
}

/// 绘制右侧详情区的原生分段子标签（与顶部 `segment_track` 样式完全一致）。
fn draw_sub_tabs(
    app: &App,
    frame: &mut Frame<'_>,
    split: &PluginSplit,
    clip: Rect,
    describe: impl Fn(SettingsPart) -> Option<(bool, &'static str)>,
) {
    if split.sub_tab_track.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let to_slot = split
        .detail_actions
        .iter()
        .find_map(|&(rect, part)| describe(part).and_then(|(active, _)| active.then_some(rect)));
    let active_slot = to_slot.map(|to| match app.settings.plugin_subtab_slide {
        Some((from_part, clock)) => split
            .action_rect(from_part)
            .map_or(to, |from| slide_rect(from, to, clock)),
        None => to,
    });
    crate::view::controls::segment_track(
        frame,
        p,
        split.sub_tab_track,
        p.editor_bg,
        active_slot,
        clip,
    );
    for &(rect, part) in &split.detail_actions {
        let Some((active, text)) = describe(part) else {
            continue;
        };
        let hovered = app.settings.hover == Some(part);
        if hovered && !active {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
        }
        let color = if active || hovered {
            p.text
        } else {
            p.text_muted
        };
        let text = truncate_end(frame, text, app.fonts.ui_small, (rect.w - 4.0).max(0.0));
        let tw = frame.measure(Font::ui(app.fonts.ui_small), &text);
        let tx = (rect.x + (rect.w - tw) / 2.0).round();
        ui_text_small(frame, app, tx, rect, &text, color, rect.intersect(clip));
    }
}

/// 按过渡时钟在两个分段滑块矩形之间插值水平位置与宽度。
fn slide_rect(from: Rect, to: Rect, clock: crate::app::animation::Clock) -> Rect {
    Rect::new(
        clock.between(from.x, to.x),
        to.y,
        clock.between(from.w, to.w),
        to.h,
    )
}

/// 更新右侧详情区的最大滚动量、夹紧越界滚动位置并绘制统一风格的细滚动条。
fn draw_detail_scrollbar(
    app: &mut App,
    frame: &mut Frame<'_>,
    scroll_area: Rect,
    scroll: f32,
    content_h: f32,
) {
    let max_scroll = (content_h - scroll_area.h).max(0.0);
    app.settings.plugin_detail_max_scroll = max_scroll;
    if app.settings.plugin_detail_scroll > max_scroll {
        app.settings.plugin_detail_scroll = max_scroll;
    }
    let thumb = settings_thumb(scroll_area, scroll.min(max_scroll), max_scroll);
    let look = app.scrollbar_look(ScrollArea::Settings, 99, scroll, thumb.map(|_| scroll_area));
    if let Some(thumb) = thumb
        && look.opacity > 0.0
    {
        let p = &*app.palette;
        frame.rounded(thumb, 2.0, look.color(p.scrollbar, p.scrollbar_active));
    }
}

/// 绘制柔和呼吸脉冲的 README 骨架占位条，避免加载期间页面生硬跳变。
fn draw_readme_skeleton(
    app: &App,
    frame: &mut Frame<'_>,
    x: f32,
    mut y: f32,
    room: f32,
    clip: Rect,
) -> f32 {
    let p = &*app.palette;
    let phase = (icons::spin_turn() * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let bar_color = p.text.alpha(0.05 + 0.05 * phase);
    let bars: [(f32, f32, f32); 5] = [
        (0.36, 16.0, 12.0),
        (0.92, 11.0, 8.0),
        (0.84, 11.0, 8.0),
        (0.62, 11.0, 14.0),
        (1.00, 46.0, 10.0),
    ];
    for (ratio, h, gap) in bars {
        let rect = Rect::new(x, y, (room * ratio).round().max(0.0), h);
        frame.rect_clipped(rect, RADIUS_ROW, bar_color, clip);
        y += h + gap;
    }
    y
}
