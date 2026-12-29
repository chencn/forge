//! 浮在编辑区上的条和卡片：查找条、跳转条、快速打开卡片和右上角的提示条。
//!
//! 各元素的几何由 `winc_layout` 计算；本模块按当前状态绘制，并把可点击的按钮记入
//! `App` 上对应的 `*_hits` 表，点击处理在 `app` 各模块中。

use winc_core::Lines;
use winc_editor::goto::TargetPos;
use winc_i18n::t;

use super::*;
use crate::app::{
    ConflictAction, Focus, Notice, NoticeAction, NoticeHit, NoticeKind, PICKER_ICON_X, PICKER_ROW,
    PICKER_TEXT_X, PickerPart, Recent,
};
use winc_layout::PickerParts;

mod notice;
mod plugin_rows;

use notice::draw_notice;

/// 绘制跳转条（⌃G）：样式与查找条相同，浮在编辑区顶部居中，右端显示总行数。
pub(super) fn draw_goto(app: &mut App, frame: &mut Frame<'_>) {
    let Some(mut field) = app.bars.goto_input.take() else {
        return;
    };

    let caret = {
        let app = &*app;
        let p = &*app.palette;
        let bar = app.prompt_bar();
        draw_card(frame, p, bar, RADIUS_BAR, p.popup_bg);

        // 跳转到行、储藏说明，或者输入新标签的名字。
        let (title, placeholder, hint) = match &app.bars.prompt_kind {
            crate::app::PromptKind::GoTo => {
                let total = app.editor.active().map_or(0, |d| d.text().line_count());
                (
                    t!("workspace-goto-title"),
                    t!("workspace-goto-placeholder"),
                    t!("workspace-goto-total", count = total),
                )
            }
            crate::app::PromptKind::GoToOffset => {
                let view = app.editor.active().and_then(|d| d.hex.as_deref());
                let size = winc_editor::size_text(view.map_or(0, |v| v.size()));
                (
                    t!("hex-goto-title"),
                    t!("hex-goto-placeholder"),
                    t!("hex-goto-total", size = size),
                )
            }
            crate::app::PromptKind::Stash | crate::app::PromptKind::StashFiles { .. } => (
                t!("workspace-stash-title"),
                t!("workspace-stash-placeholder"),
                t!("workspace-stash-hint").to_owned(),
            ),
            crate::app::PromptKind::RenameBranch { .. } => (
                t!("workspace-rename-branch-title"),
                t!("workspace-rename-branch-placeholder"),
                t!("workspace-rename-branch-hint").to_owned(),
            ),
            crate::app::PromptKind::NewChangelist { .. } => (
                t!("git-changelist-new-title"),
                t!("git-changelist-new-placeholder"),
                t!("git-changelist-new-hint").to_owned(),
            ),
            crate::app::PromptKind::RenameChangelist { .. } => (
                t!("git-changelist-rename-title"),
                t!("git-changelist-rename-placeholder"),
                t!("git-changelist-rename-hint").to_owned(),
            ),
            // Vim 模式的命令行与查找画在状态栏所在的一行，不经此处。
            crate::app::PromptKind::VimSearch { .. } | crate::app::PromptKind::VimCommand => {
                ("", "", String::new())
            }
        };
        // 右侧的说明最多占一半宽度，保证输入框留有空间。
        let (size, max) = (app.fonts.ui_small, bar.w / 2.0);
        let hint = super::ellipsize(frame, &hint, size, max).into_owned();
        let hint_x = bar.right() - 14.0 - frame.measure(Font::ui(app.fonts.ui_small), &hint);
        ui_text_small(frame, app, hint_x, bar, &hint, p.text_dim, bar);

        let start = ui_text(frame, app, bar.x + 14.0, bar, title, p.text_muted, bar) + 10.0;
        let area = Rect::new(start, bar.y, (hint_x - 10.0 - start).max(0.0), bar.h);
        let focused = app.focus == Focus::Prompt;
        draw_bar_field(app, frame, area, &mut field, placeholder, focused)
    };

    app.bars.goto_input = Some(field);

    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

/// 绘制面板中第 `i` 条结果所在行 `row` 的底色：选中的那一行铺选中色，鼠标悬停的那一行铺
/// 悬停色。
fn draw_pick_row(app: &App, frame: &mut Frame<'_>, row: Rect, i: usize, clip: Rect) {
    let p = &*app.palette;
    let hovered = app.pointer.hover == Hover::PickerRow(i)
        || matches!(
            app.pointer.hover,
            Hover::PickerPart(crate::app::PickerPart::ConfigureShortcut(hit))
                if app.overlays.picker.hits.get(i) == Some(&hit)
        );
    let color = if i == app.overlays.picker.selected {
        p.selected_inactive
    } else if hovered {
        p.hover
    } else {
        return;
    };
    frame.rect_clipped(row.inset(6.0, 1.0), RADIUS_ROW, color, clip);
}

/// 绘制快速打开卡片（⌘P）：上方是输入框，下方是结果列表。
///
/// 文件列表中每条是「文件名 + 淡色的所在目录」，输入框右端显示文件总数。输入框以 `>` 开头时是命令
/// 面板（⇧⌘P），每条是「命令 + 淡色的英文名」，右侧是快捷键；以 `@` 开头时列出当前文档的符号，
/// 按层级缩进名字（有查询时按匹配度重排、改为平铺并附上淡色的上级符号）。列出最近的目录（⌃R）时，
/// 每条是「目录名 + 淡色的上级目录」。
///
/// 文件索引尚未建好时，列表区显示「正在索引文件…」。结果超出列表时右端有滚动条。
pub(super) fn draw_picker(app: &mut App, frame: &mut Frame<'_>) {
    draw_picker_card(app, frame);
    if let Some((list, scroll, content)) = app.picker_list_extent() {
        draw_scrollbar(app, frame, ScrollArea::Picker, 0, list, scroll, content);
    }
}

/// 绘制选择面板的卡片和结果列表，见 [`draw_picker`]。
fn draw_picker_card(app: &mut App, frame: &mut Frame<'_>) {
    if app.picker_is_git() {
        super::git::picker::draw(app, frame);
        return;
    }
    let rect = app.layout.picker;
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }

    if app.overlays.picker.places().is_some() {
        if let Some(caret) = super::editor::places::draw_live(app, frame, rect) {
            app.ime.cursor = Some(caret);
        }
        return;
    }

    let parts = crate::app::workspace::picker::picker_parts(app, rect);
    let (bar, list) = (parts.bar, parts.list);

    let hint_x = {
        let app_mut = &mut *app;
        let p = &*app_mut.palette;

        draw_card(frame, p, rect, RADIUS_BAR, p.popup_bg);

        // 输入框一行：左侧是放大镜，中间是输入区，右侧显示条目总数。放大镜与下方各行的文件
        // 图标处于同一条竖直轴线上。
        let x = bar.x + PICKER_ICON_X + icons::FILE_WIDTH / 2.0;
        let cy = bar.y + bar.h / 2.0;
        icons::magnifier(frame, (x, cy), p.text_dim, bar);

        let total = if app_mut.overlays.picker.folders() {
            t!("workspace-picker-folders-new-window").to_owned()
        } else if app_mut.overlays.picker.recent_files() {
            t!(
                "workspace-picker-recent-files",
                count = app_mut.overlays.picker.hits.len()
            )
        } else if app_mut.overlays.picker.remote().is_some() {
            // 目录阶段在右端显示正在浏览的主机。
            app_mut.remote_picker_host().unwrap_or_default().to_owned()
        } else if app_mut.overlays.picker.vim_list().is_some()
            || app_mut.overlays.picker.tab_windows.is_some()
        {
            String::new()
        } else if let Some(list) = &app_mut.overlays.picker.source {
            plugin_rows::source_hint(app_mut, frame, list, bar)
        } else if let Some(pick) = app_mut.overlays.picker.plugin() {
            // 插件的标题和名称最多占输入框一行的 40%，其余留给筛选的文字。
            let size = app_mut.fonts.ui_small;
            ellipsize(frame, &pick.hint, size, bar.w * 0.4).into_owned()
        } else if app_mut.overlays.picker.snippets() {
            let count = app_mut.overlays.picker.hits.len();
            t!("workspace-picker-snippets", count = count)
        } else if app_mut.overlays.picker.languages() {
            let count = app_mut.editor.languages().len();
            t!("workspace-picker-languages", count = count)
        } else if app_mut.overlays.picker.wsl_distros() {
            let count = crate::system::wsl_distributions().len();
            t!("workspace-picker-wsl", count = count)
        } else if let Some(list) = app_mut.overlays.picker.python() {
            let count = list.found.len();
            t!("terminal-python-count", count = count)
        } else if app_mut.overlays.picker.notices() {
            let count = app_mut.notices.history().len();
            t!("workspace-picker-notices", count = count)
        } else if app_mut.picker_lists_commands() {
            t!(
                "workspace-picker-commands",
                count = app_mut.overlays.picker.hits.len()
            )
        } else if app_mut.picker_lists_symbols() || app_mut.picker_lists_workspace_symbols() {
            t!(
                "workspace-picker-symbols",
                count = app_mut.overlays.picker.hits.len()
            )
        } else if picker_goes_to_line(app_mut) {
            let total = app_mut.editor.active().map_or(0, |d| d.text().line_count());
            t!("workspace-goto-total", count = total)
        } else if app_mut.editor.root().is_none() {
            // 没有打开目录：只能输入完整路径，没有文件数可写。
            String::new()
        } else {
            // 有查询时写成「命中数 / 总数」，否则只显示总数，无法看出筛选后的数量。
            let index = &app_mut.overlays.picker.index;
            let total = index.quick_open_len();
            let files = match index.matches() {
                Some(n) => t!("workspace-picker-files-matched", matched = n, total = total),
                None => t!("workspace-picker-files", count = total),
            };
            if index.truncated() {
                t!("workspace-picker-files-incomplete", files = files)
            } else {
                files
            }
        };
        // 窄窗口下右侧说明让出输入框和放大镜的空间，避免挤压输入文字或盖住图标。
        let max_hint = (bar.w - PICKER_TEXT_X - 14.0 - 12.0 - 80.0).max(0.0);
        if max_hint == 0.0 || total.is_empty() {
            bar.right() - 14.0
        } else {
            let total = ellipsize(frame, &total, app_mut.fonts.ui_small, max_hint);
            let hint_w = frame.measure(Font::ui(app_mut.fonts.ui_small), &total);
            let hint_x = bar.right() - 14.0 - hint_w;
            ui_text_small(frame, app_mut, hint_x, bar, &total, p.text_dim, bar);
            hint_x
        }
    };

    // 输入文本与下方各行的名称从同一个 x 位置开始，右端不伸到输入框右端的文字下面。
    let text_x = bar.x + PICKER_TEXT_X;
    let text_w = (hint_x - 12.0 - text_x).min(bar.w - PICKER_TEXT_X - 100.0);
    let text_area = Rect::new(text_x, bar.y, text_w.max(0.0), bar.h);

    let plugin_placeholder = (app.overlays.picker.plugin()).map(|p| p.placeholder.clone());
    let placeholder = if let Some(text) = &plugin_placeholder {
        text.as_str()
    } else if app.overlays.picker.source.is_some() {
        t!("plugin-pick-placeholder")
    } else if app.overlays.picker.folders() {
        t!("workspace-picker-folders-placeholder")
    } else if app.overlays.picker.recent_files() {
        t!("workspace-picker-recent-files-placeholder")
    } else if app.overlays.picker.snippets() {
        t!("workspace-picker-snippets-placeholder")
    } else if app.overlays.picker.languages() {
        t!("workspace-picker-languages-placeholder")
    } else if app.overlays.picker.wsl_distros() {
        t!("workspace-picker-wsl-placeholder")
    } else if app.overlays.picker.tab_windows.is_some() {
        t!("cmd-move-to-other-window")
    } else if app.overlays.picker.python().is_some() {
        t!("terminal-python-placeholder")
    } else if app.overlays.picker.notices() {
        t!("workspace-picker-notices-placeholder")
    } else if app.overlays.picker.remote().is_some() {
        if app.remote_picker_containers() {
            t!("workspace-picker-remote-containers-placeholder")
        } else if app.remote_picker_browsing() {
            t!("workspace-picker-remote-folders-placeholder")
        } else if app.remote_picker_for_terminal() {
            t!("workspace-picker-remote-terminal-placeholder")
        } else {
            t!("workspace-picker-remote-hosts-placeholder")
        }
    } else if let Some(list) = app.overlays.picker.vim_list() {
        match list.kind {
            winc_vim::Listing::Registers => t!("workspace-picker-vim-registers"),
            winc_vim::Listing::Marks => t!("workspace-picker-vim-marks"),
            winc_vim::Listing::Buffers => t!("workspace-picker-vim-buffers"),
        }
    } else {
        t!("workspace-picker-placeholder")
    };
    let caret = {
        let app_mut = &mut *app;
        let focused = app_mut.focus == Focus::Picker;
        let mut field = std::mem::take(&mut app_mut.overlays.picker.input);
        let caret = draw_bar_field(app_mut, frame, text_area, &mut field, placeholder, focused);
        app_mut.overlays.picker.input = field;
        caret
    };

    if caret.is_some() {
        app.ime.cursor = caret;
    }

    if rect.h <= BAR_HEIGHT {
        return;
    }

    let p = &*app.palette;
    frame.rect_clipped(
        Rect::new(bar.x + 1.0, bar.bottom(), bar.w - 2.0, 1.0),
        0.0,
        p.border,
        rect,
    );

    if app.overlays.picker.folders() {
        app.hits.picker_parts = draw_folder_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.remote().is_some() {
        app.hits.picker_parts = draw_remote_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.vim_list().is_some() || app.overlays.picker.tab_windows.is_some() {
        draw_name_rows(app, frame, &parts);
        return;
    }
    if let Some(list) = &app.overlays.picker.source {
        return plugin_rows::draw_source_rows(app, frame, &parts, list);
    }
    if app.overlays.picker.plugin().is_some() {
        plugin_rows::draw_plugin_pick_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.languages() {
        draw_language_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.wsl_distros() {
        draw_wsl_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.python().is_some() {
        draw_python_rows(app, frame, &parts);
        return;
    }
    if app.overlays.picker.notices() {
        draw_notice_rows(app, frame, &parts);
        return;
    }
    if app.picker_lists_commands() || app.overlays.picker.snippets() {
        app.hits.picker_parts = draw_palette_rows(app, frame, &parts);
        return;
    }
    if app.picker_lists_symbols() {
        draw_symbol_rows(app, frame, &parts);
        return;
    }
    if app.picker_lists_workspace_symbols() {
        draw_workspace_symbol_rows(app, frame, &parts);
        return;
    }
    let draw_empty = |frame: &mut Frame<'_>, message: &str| {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let x = list.x + PICKER_TEXT_X;
        let room = (list.right() - PICKER_TEXT_X - x).max(0.0);
        let message = truncate_end(frame, message, app.fonts.ui, room);
        ui_text(frame, app, x, row, &message, p.text_dim, list);
    };
    // 没有打开目录、也没有写出存在的文件：说明可以输入完整路径或命令。
    if app.editor.root().is_none() && app.overlays.picker.hits.is_empty() {
        draw_empty(frame, t!("workspace-picker-no-folder"));
        return;
    }
    if app.picker_indexing() {
        draw_empty(frame, t!("workspace-picker-indexing"));
        return;
    }

    if app.overlays.picker.hits.is_empty() {
        let message = match app.overlays.picker.goto {
            _ if !picker_goes_to_line(app) => None,
            Some(goto) => Some(goto_message(goto)),
            None => Some(t!("workspace-picker-goto-hint").to_owned()),
        };
        let message = match message {
            Some(message) => message,
            _ if app.overlays.picker.recent_files() => {
                match app.overlays.picker.input.text().trim() {
                    "" => t!("workspace-picker-no-recent-files").to_owned(),
                    _ => t!("workspace-picker-no-matching-recent-files").to_owned(),
                }
            }
            _ if app.overlays.picker.index.failed() => t!("workspace-picker-unlisted").to_owned(),
            _ if !app.workspace_watch_enabled() => t!("workspace-picker-watch-disabled").to_owned(),
            _ if app.index_deferred() => t!("workspace-picker-no-folder").to_owned(),
            _ if app.overlays.picker.index.quick_open_len() == 0 => {
                t!("workspace-picker-folder-empty").to_owned()
            }
            _ => t!("workspace-picker-no-matching-files").to_owned(),
        };
        draw_empty(frame, &message);
        return;
    }

    let scroll = drawn_scroll(app.overlays.picker.scroll);

    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let index = app.overlays.picker.hits[i];
        let row = parts.row(i, scroll);
        // 滚动时列表上下两端的行只露出一部分，绘制时裁剪到列表区域内。
        let clip = row.intersect(list);

        let Some(file) = app.overlays.picker.index.file(index) else {
            continue;
        };

        draw_pick_row(app, frame, row, i, clip);

        let (dir, name) = match file.path.rsplit_once('/') {
            Some((dir, name)) => (dir, name),
            None => ("", file.path),
        };

        let cy = icon_center_y(app, row, app.fonts.ui);
        draw_file_icon(frame, app, (row.x + PICKER_ICON_X, cy), name, clip);

        // 查询命中的字用强调色标出，文件名和目录名分别标注。
        let matched = app.picker_matched(i);
        let dir_len = file.path.chars().count() - name.chars().count();
        let in_name: Vec<usize> = matched
            .iter()
            .filter_map(|&c| c.checked_sub(dir_len))
            .collect();
        let at = (row.x + PICKER_TEXT_X, row);
        let x = marked_label(frame, app, app.fonts.ui, at, name, &in_name, p.text, clip);

        // 在「最近打开」分组的第一行右侧显示「最近打开」标注。
        let mut right = row.right() - 12.0;
        if i == 0 && app.overlays.picker.recent > 0 {
            let label = t!("workspace-picker-recently-opened");
            right -= frame.measure(Font::ui(app.fonts.ui_small), label);
            ui_text_small(frame, app, right, row, label, p.text_dim, clip);
            right -= 12.0;
        }

        if !dir.is_empty() {
            let room = (right - x - 8.0).max(0.0);
            if room > 20.0 {
                let shown = ellipsize(frame, dir, app.fonts.ui_small, room);
                // 从中间截短了的目录下标对不上，不标。
                let in_dir: Vec<usize> = if shown.len() == dir.len() {
                    matched.iter().copied().filter(|&c| c < dir_len).collect()
                } else {
                    Vec::new()
                };
                let at = (x + 8.0, row);
                let size = app.fonts.ui_small;
                marked_label(frame, app, size, at, &shown, &in_dir, p.text_dim, clip);
            }
        }
    }
}

/// 绘制连接远端主机的选择面板：图标、名字，其后是淡色的说明；各行之后（没有行时在第一行的
/// 位置）是正在读取、读取失败或没有匹配项的说明。
///
/// 返回各行行尾「✕」的矩形。
fn draw_remote_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
) -> Vec<(Rect, PickerPart)> {
    use crate::app::remote::picker::RowIcon;

    let p = &*app.palette;
    let list = parts.list;
    let mut hits = Vec::new();
    let Some(rows) = app.overlays.picker.remote().map(|shown| &shown.rows) else {
        return hits;
    };
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    let count = app.overlays.picker.hits.len();
    for i in parts.visible(scroll, count) {
        let Some(item) = rows.get(app.overlays.picker.hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        let forget = PickerPart::ForgetRemote(i);
        let selected = i == app.overlays.picker.selected;
        draw_pick_row(app, frame, row, i, clip);
        if !selected && app.pointer.hover == Hover::PickerPart(forget) {
            frame.rect_clipped(row.inset(6.0, 1.0), RADIUS_ROW, p.hover, clip);
        }
        let cy = icon_center_y(app, row, app.fonts.ui);
        // 各种图标的中心与文件图标的中心对齐。
        let middle = row.x + PICKER_ICON_X + icons::FILE_WIDTH / 2.0;
        match item.icon {
            RowIcon::Host => icons::server(frame, (middle, cy), p.text_muted, clip),
            RowIcon::Config => icons::gear(frame, (middle, cy), p.text_muted, clip),
            RowIcon::File => {
                draw_file_icon(frame, app, (row.x + PICKER_ICON_X, cy), &item.title, clip);
            }
            RowIcon::Folder | RowIcon::Open => {
                let x = middle - icons::FOLDER_WIDTH / 2.0;
                let open = item.icon == RowIcon::Open;
                icons::folder(frame, (x, cy - 6.0), open, p.folder, clip);
            }
        }
        let x = ui_text(
            frame,
            app,
            row.x + PICKER_TEXT_X,
            row,
            &item.title,
            p.text,
            clip,
        );
        // 可以移除的行在行尾有「✕」，只在选中或悬停时显示，位置同最近目录面板中的一样。
        let mut right = row.right() - 14.0;
        if item.removable {
            let close = Rect::new(
                row.right() - 8.0 - BUTTON_SMALL,
                row.y + 2.0,
                BUTTON_SMALL,
                row.h - 4.0,
            );
            let hovered = matches!(app.pointer.hover,
                Hover::PickerRow(r) | Hover::PickerPart(PickerPart::ForgetRemote(r)) if r == i);
            if selected || hovered {
                let over = app.pointer.hover == Hover::PickerPart(forget);
                draw_button(frame, p, close, clip, over, false);
                icons::close(frame, center(close), 6.5, p.text_muted, clip);
                hits.push((close, forget));
            }
            right = close.x - 8.0;
        }
        // 选中的一行在右端提示可用的按键，说明文字让出相应的位置。
        if let Some(hint) = item.hint.filter(|_| selected) {
            right -= frame.measure(Font::ui(app.fonts.ui_small), hint);
            ui_text_small(frame, app, right, row, hint, p.text_dim, clip);
            right -= 12.0;
        }
        let room = (right - x - 12.0).max(0.0);
        if room > 20.0 && !item.detail.is_empty() {
            let text = ellipsize(frame, &item.detail, app.fonts.ui_small, room);
            ui_text_small(frame, app, x + 12.0, row, &text, p.text_dim, clip);
        }
    }
    if let Some(message) = app.remote_picker_message() {
        let row = Rect::new(list.x, list.bottom(), list.w, PICKER_ROW);
        let x = list.x + PICKER_TEXT_X;
        let room = (row.right() - 14.0 - x).max(0.0);
        if room > 0.0 {
            let line = if message.contains(['\r', '\n']) {
                Cow::Owned(message.split_whitespace().collect::<Vec<_>>().join(" "))
            } else {
                Cow::Borrowed(message.as_str())
            };
            let text = truncate_end(frame, &line, app.fonts.ui, room);
            ui_text(frame, app, x, row, &text, p.text_dim, row);
        }
    }
    hits
}

/// 绘制窗口名称或 Vim 列表，后者在名称后显示淡色的内容预览。
fn draw_name_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let p = &*app.palette;
    let list = parts.list;
    let picker = &app.overlays.picker;
    let item = |index: usize| {
        if let Some(windows) = &picker.tab_windows {
            let (_, label) = windows.rows.get(index)?;
            return Some((label.as_str(), ""));
        }
        let row = picker.vim_list()?.rows.get(index)?;
        Some((row.label.as_str(), row.text.as_str()))
    };
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let message = t!("workspace-picker-vim-empty");
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some((label, detail)) = item(picker.hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        let x = ui_text(frame, app, row.x + PICKER_TEXT_X, row, label, p.text, clip);
        let room = (row.right() - 14.0 - x - 12.0).max(0.0);
        if room > 20.0 && !detail.is_empty() {
            let text = ellipsize(frame, detail, app.fonts.ui_small, room);
            ui_text_small(frame, app, x + 12.0, row, &text, p.text_dim, clip);
        }
    }
}

/// 绘制命令面板的结果列表：命令名，其后是淡色的英文名，右侧是快捷键；最近执行过的命令
/// 分组的第一行标注「最近使用」。
fn draw_palette_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
) -> Vec<(Rect, crate::app::PickerPart)> {
    let p = &*app.palette;
    let snippets = app.overlays.picker.snippets();
    let list = parts.list;
    let mut hit_parts = Vec::new();
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            if snippets {
                t!("workspace-picker-no-matching-snippets")
            } else {
                t!("workspace-picker-no-matching-commands")
            },
            p.text_dim,
            list,
        );
        return hit_parts;
    }

    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let index = app.overlays.picker.hits[i];
        let (action, title, subtitle, source) = if snippets {
            let Some(snippet) = app.snippet_picker_entry(index) else {
                continue;
            };
            (
                None,
                std::borrow::Cow::Borrowed(snippet.name.as_str()),
                snippet.picker_detail.as_str(),
                Some(snippet.source()),
            )
        } else if let Some(&action) = crate::app::palette().get(index) {
            (
                Some(action),
                std::borrow::Cow::Borrowed(action.title()),
                action.english(),
                None,
            )
        } else if let Some((title, subtitle)) = app.palette_plugin_row(index) {
            (None, title, subtitle, None)
        } else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);

        let mut right = row.right() - 14.0;
        if !snippets && app.palette_shortcut_row(index).is_some() {
            let part = crate::app::PickerPart::ConfigureShortcut(index);
            let btn = Rect::new(
                row.right() - 10.0 - 22.0,
                row.y + (row.h - 22.0) / 2.0,
                22.0,
                22.0,
            );
            let on = app.pointer.hover == Hover::PickerPart(part);
            let active =
                on || i == app.overlays.picker.selected || app.pointer.hover == Hover::PickerRow(i);
            let hit = btn.intersect(clip);
            if hit.w > 0.0 && hit.h > 0.0 {
                hit_parts.push((hit, part));
            }
            if active {
                draw_button(frame, p, btn, clip, on, false);
                let color = if on { p.text } else { p.text_muted };
                icons::keyboard(frame, center(btn), color, clip);
            }
            right = btn.x - 8.0;
        }
        let small_row = baseline_aligned_small(app, row);
        if let Some(label) = source {
            let label = ellipsize(frame, label, app.fonts.ui_small, row.w * 0.25);
            right -= frame.measure(Font::ui(app.fonts.ui_small), &label);
            ui_text_small(frame, app, right, small_row, &label, p.text_dim, clip);
            right -= 16.0;
        }
        if let Some(shortcut) = action.and_then(winc_keymap::shortcut) {
            right -= frame.measure(Font::ui(app.fonts.ui_small), &shortcut);
            ui_text_small(frame, app, right, small_row, &shortcut, p.text_dim, clip);
            right -= 16.0;
        }
        if !snippets && i == 0 && app.overlays.picker.recent > 0 {
            let label = t!("workspace-picker-recently-used");
            right -= frame.measure(Font::ui(app.fonts.ui_small), label);
            ui_text_small(frame, app, right, small_row, label, p.text_dim, clip);
            right -= 16.0;
        }

        // 查询命中的字用强调色标出来：中文名、英文名谁命中标谁。
        let marked = app.palette_matched(&title);
        let at = (row.x + PICKER_TEXT_X, row);
        let x = marked_label(frame, app, app.fonts.ui, at, &title, &marked, p.text, clip);
        let room = (right - x - 8.0).max(0.0);
        if room > 20.0 {
            let english = ellipsize(frame, subtitle, app.fonts.ui_small, room);
            let marked = if english.len() == subtitle.len() {
                app.palette_matched(&english)
            } else {
                Vec::new()
            };
            let (at, size) = ((x + 8.0, small_row), app.fonts.ui_small);
            marked_label(frame, app, size, at, &english, &marked, p.text_dim, clip);
        }
    }
    hit_parts
}

/// 把同行并排的小字号文本与主字号（`app.fonts.ui`）对齐到同一基线，避免副标题与快捷键相对主标题偏高。
fn baseline_aligned_small(app: &App, row: Rect) -> Rect {
    let dy = ui_baseline(app, row, app.fonts.ui) - ui_baseline(app, row, app.fonts.ui_small);
    Rect::new(row.x, row.y + dy, row.w, row.h)
}

/// 绘制语言列表：每行开头是这种语言的文件的图标，名字中命中查询的字标出，右侧淡色写出
/// 扩展名；当前文档的语言在最右边打勾。
fn draw_language_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    use crate::app::LanguageRow;
    let p = &*app.palette;
    let list = parts.list;
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let message = t!("workspace-picker-no-matching-languages");
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let current = app.editor.active().map(|d| d.highlighter.language().id);
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    let languages = app.editor.languages();
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some(language) = LanguageRow::of(app.overlays.picker.hits[i], languages.len()) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        let listed = language.language(languages);
        let cy = icon_center_y(app, row, app.fonts.ui);
        if let Some(listed) = listed {
            let (glyph, color) = p.language_icon(listed);
            icons::file(frame, (row.x + PICKER_ICON_X, cy - 7.5), glyph, color, clip);
        }
        let mut right = row.right() - 14.0;
        if listed.is_some_and(|l| Some(l.id) == current) {
            right -= 9.0;
            icons::check(frame, (right + 4.5, cy), 9.0, p.accent, clip);
            right -= 12.0;
        }
        let extensions = language.extensions(languages);
        if !extensions.is_empty() {
            right -= frame.measure(Font::ui(app.fonts.ui_small), &extensions);
            ui_text_small(frame, app, right, row, &extensions, p.text_dim, clip);
            right -= 16.0;
        }
        let title = language.title(languages);
        let marked = app.language_matched(i);
        let at = (row.x + PICKER_TEXT_X, row);
        let clip = Rect::new(clip.x, clip.y, (right - clip.x).max(0.0), clip.h);
        marked_label(frame, app, app.fonts.ui, at, title, &marked, p.text, clip);
    }
}

/// 绘制项目图标选择对话框：顶部实时徽章预览 + 10 色色板 + 8×6 内置图标网格 + 底部操作栏。
pub(super) fn draw_project_icon_dialog(app: &App, frame: &mut Frame<'_>) {
    use cpui_render::StrokeStyle;

    use crate::app::workspace::project_icon::{BUILTIN_PROJECT_ICONS, ProjectIconLayout};

    let Some(dialog) = app.overlays.project_icon_dialog else {
        return;
    };
    let p = &*app.palette;
    let window = app.layout.window;
    let layout = ProjectIconLayout::compute(window);
    let panel = layout.panel;
    let (mx, my) = app.mouse_position();

    // 半透明遮罩 + 不透明居中卡片（与 Winc 其余模态对话框一致）。
    frame.rect(window, p.scrim);
    draw_card(frame, p, panel, RADIUS_CARD, p.popup_bg);

    // 标题栏 + 关闭按钮。
    let title_rect = Rect::new(
        panel.x + 14.0,
        layout.close.y,
        panel.w - 50.0,
        layout.close.h,
    );
    ui_text(
        frame,
        app,
        title_rect.x,
        title_rect,
        t!("workspace-project-icon-title"),
        p.text,
        panel,
    );
    if layout.close.contains(mx, my) {
        frame.rounded(layout.close, 5.0, p.hover);
    }
    icons::draw(
        frame,
        icons::Icon::Close,
        (
            layout.close.x + layout.close.w / 2.0,
            layout.close.y + layout.close.h / 2.0,
        ),
        11.0,
        1.4,
        p.text_dim,
        panel,
    );

    // 顶部实时徽章预览 + 色板圆点（与网格右边缘齐平）。
    let (bg, fg) = p.badges[dialog.color % winc_config::BADGE_COLORS];
    let selected_icon = BUILTIN_PROJECT_ICONS
        .get(dialog.icon)
        .copied()
        .unwrap_or(icons::Icon::Rocket);
    frame.rounded(layout.preview, 8.0, bg);
    icons::draw(
        frame,
        selected_icon,
        (
            layout.preview.x + layout.preview.w / 2.0,
            layout.preview.y + layout.preview.h / 2.0,
        ),
        18.0,
        1.6,
        fg,
        panel,
    );
    for (i, &rect) in layout.colors.iter().enumerate() {
        let swatch_bg = p.badges[i].0;
        let radius = rect.w / 2.0;
        if i == dialog.color {
            let outer = Rect::new(rect.x - 2.5, rect.y - 2.5, rect.w + 5.0, rect.h + 5.0);
            frame.stroke_rounded(
                outer,
                outer.w / 2.0,
                StrokeStyle::new(1.6),
                swatch_bg,
                panel,
            );
        } else if rect.contains(mx, my) {
            let outer = Rect::new(rect.x - 2.0, rect.y - 2.0, rect.w + 4.0, rect.h + 4.0);
            frame.stroke_rounded(outer, outer.w / 2.0, StrokeStyle::new(1.1), p.border, panel);
        }
        frame.rounded(rect, radius, swatch_bg);
    }

    // 8×6 紧凑内置图标网格（柔和圆角分组底板，仅悬停与选中态高亮）。
    frame.rounded(layout.grid_box, 8.0, p.group_bg);
    for (i, &rect) in layout.icons.iter().enumerate() {
        let Some(&icon) = BUILTIN_PROJECT_ICONS.get(i) else {
            continue;
        };
        let selected = i == dialog.icon;
        let hovered = rect.contains(mx, my);
        if selected {
            frame.rounded(rect, 6.0, bg.alpha(0.16));
            frame.stroke_rounded(rect, 6.0, StrokeStyle::new(1.4), bg, panel);
        } else if hovered {
            frame.rounded(rect, 6.0, p.hover);
        }
        let color = if selected {
            bg
        } else if hovered {
            p.text
        } else {
            p.text_muted
        };
        icons::draw(
            frame,
            icon,
            (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
            15.0,
            1.4,
            color,
            panel,
        );
    }

    // 底部按钮栏：「选择图片…」 + 「取消」/「保存」。
    let choose_bg = if layout.choose_file.contains(mx, my) {
        p.hover
    } else {
        p.group_bg
    };
    frame.rounded(layout.choose_file, 6.0, choose_bg);
    let choose_label = t!("workspace-project-icon-choose-file");
    let choose_tw = frame.measure(Font::ui(app.fonts.ui_small), choose_label);
    let choose_start = layout.choose_file.x + (layout.choose_file.w - (16.0 + choose_tw)) / 2.0;
    icons::draw(
        frame,
        icons::Icon::Image,
        (
            choose_start + 5.5,
            layout.choose_file.y + layout.choose_file.h / 2.0,
        ),
        12.0,
        1.3,
        p.text_muted,
        panel,
    );
    ui_text_small(
        frame,
        app,
        choose_start + 16.0,
        layout.choose_file,
        choose_label,
        p.text,
        panel,
    );

    let mut draw_text_button = |rect: Rect, label: &str, bg: Color, fg: Color| {
        frame.rounded(rect, 6.0, bg);
        let tw = frame.measure(Font::ui(app.fonts.ui_small), label);
        ui_text_small(
            frame,
            app,
            rect.x + (rect.w - tw) / 2.0,
            rect,
            label,
            fg,
            panel,
        );
    };
    let cancel_bg = if layout.cancel.contains(mx, my) {
        p.hover
    } else {
        p.group_bg
    };
    draw_text_button(layout.cancel, t!("common-cancel"), cancel_bg, p.text);

    let apply_bg = if layout.apply.contains(mx, my) {
        p.accent_fill.alpha(0.9)
    } else {
        p.accent_fill
    };
    draw_text_button(layout.apply, t!("common-save"), apply_bg, p.text_on_accent);
}

/// 绘制 WSL 发行版列表：每行开头是目录图标，名字中命中查询的字标出。
fn draw_wsl_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let p = &*app.palette;
    let list = parts.list;
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let message = t!("workspace-picker-no-matching-wsl");
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    let distros = crate::system::wsl_distributions();
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some(name) = distros.get(app.overlays.picker.hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        let cy = icon_center_y(app, row, app.fonts.ui);
        let x = row.x + PICKER_ICON_X + (icons::FILE_WIDTH - icons::FOLDER_WIDTH) / 2.0;
        icons::folder(frame, (x, cy - 6.0), false, p.folder, clip);
        let marked = app.wsl_matched(i);
        let at = (row.x + PICKER_TEXT_X, row);
        let clip = Rect::new(
            clip.x,
            clip.y,
            (row.right() - 14.0 - clip.x).max(0.0),
            clip.h,
        );
        marked_label(frame, app, app.fonts.ui, at, name, &marked, p.text, clip);
    }
}

/// 绘制 Python 解释器：每行开头是 Python 的图标（「自动选择」没有），名字中命中查询的字标出，
/// 右侧淡色写出路径，当前的选择后面打勾。路径过长时从中间截短，最多占行宽的一半。
fn draw_python_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    use crate::app::terminal::python::picker::PythonRow;
    let p = &*app.palette;
    let list = parts.list;
    let Some(python) = app.overlays.picker.python() else {
        return;
    };
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let message = t!("terminal-python-none");
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let chosen = app.chosen_python();
    let language = winc_syntax::languages().iter().find(|l| l.id == "python");
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some(item) = python.row(app.overlays.picker.hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        let cy = icon_center_y(app, row, app.fonts.ui);
        let current = match item {
            PythonRow::Auto => chosen.is_none(),
            PythonRow::Interpreter(found) => chosen.as_ref() == Some(&found.python),
        };
        if let (PythonRow::Interpreter(_), Some(language)) = (item, language) {
            let (glyph, color) = p.language_icon(language);
            icons::file(frame, (row.x + PICKER_ICON_X, cy - 7.5), glyph, color, clip);
        }
        let mut right = row.right() - 14.0;
        if current {
            right -= 9.0;
            icons::check(frame, (right + 4.5, cy), 9.0, p.accent, clip);
            right -= 12.0;
        }
        let detail = python.detail(item);
        let size = app.fonts.ui_small;
        let detail = crate::view::ellipsize(frame, &detail, size, row.w / 2.0);
        right -= frame.measure(Font::ui(size), &detail);
        ui_text_small(frame, app, right, row, &detail, p.text_dim, clip);
        right -= 16.0;
        let title = python.title(item);
        let marked = app.python_matched(i);
        let at = (row.x + PICKER_TEXT_X, row);
        let clip = Rect::new(clip.x, clip.y, (right - clip.x).max(0.0), clip.h);
        marked_label(frame, app, app.fonts.ui, at, &title, &marked, p.text, clip);
    }
}

/// 绘制最近的提示：每行开头是提示种类的图标，消息中命中查询的字标出，右侧淡色写出显示的时间。
fn draw_notice_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let p = &*app.palette;
    let list = parts.list;
    if app.overlays.picker.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let message = match app.notices.history().is_empty() {
            true => t!("workspace-picker-no-notices"),
            false => t!("workspace-picker-no-matching-notices"),
        };
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let now = std::time::Instant::now();
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some(logged) = app.notice_history_row(i) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        let icon = (
            row.x + PICKER_ICON_X + icons::FILE_WIDTH / 2.0,
            icon_center_y(app, row, app.fonts.ui),
        );
        draw_kind_icon(app, frame, logged.kind, icon, clip);
        let ago = logged.ago(now);
        let right = row.right() - 14.0 - frame.measure(Font::ui(app.fonts.ui_small), &ago);
        ui_text_small(frame, app, right, row, &ago, p.text_dim, clip);
        let room = (right - 16.0 - row.x - PICKER_TEXT_X).max(0.0);
        let text = ellipsize(frame, &logged.text, app.fonts.ui, room);
        let marked = match text.len() == logged.text.len() {
            true => app.notice_history_matched(i),
            false => Vec::new(),
        };
        let at = (row.x + PICKER_TEXT_X, row);
        marked_label(frame, app, app.fonts.ui, at, &text, &marked, p.text, clip);
    }
}

/// 在 `center` 处绘制提示种类 `kind` 的图标：信息、完成、警告、出错各用其颜色。
pub(super) fn draw_kind_icon(
    app: &App,
    frame: &mut Frame<'_>,
    kind: NoticeKind,
    center: (f32, f32),
    clip: Rect,
) {
    let p = &*app.palette;
    match kind {
        NoticeKind::Info => icons::info(frame, center, p.accent, clip),
        NoticeKind::Done => icons::done(frame, center, p.git_added, clip),
        NoticeKind::Warning => icons::warning(frame, center, p.warning, clip),
        NoticeKind::Error => icons::error(frame, center, p.error, clip),
    }
}

/// 绘制当前文档的符号列表：与大纲相同的种类图标，名称，其后是淡色的上级符号（所属的类型或
/// 标题），右侧是淡色的符号种类。查询为空时图标和名称一起按层级缩进，不写上级符号。
fn draw_symbol_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let p = &*app.palette;
    let list = parts.list;
    let empty = match &app.overlays.picker.symbols {
        None => Some(t!("workspace-no-open-file")),
        Some(s) if s.too_large => Some(t!("workspace-picker-symbols-too-large")),
        Some(s) if s.items.is_empty() => Some(t!("workspace-picker-no-symbols")),
        Some(_) if app.overlays.picker.hits.is_empty() => {
            Some(t!("workspace-picker-no-matching-symbols"))
        }
        Some(_) => None,
    };
    if let Some(message) = empty {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        ui_text(
            frame,
            app,
            list.x + PICKER_TEXT_X,
            row,
            message,
            p.text_dim,
            list,
        );
        return;
    }
    let Some(symbols) = app.overlays.picker.symbols.as_ref() else {
        return;
    };

    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let Some(symbol) = symbols.items.get(app.overlays.picker.hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);

        // 查询为空时列表按文件顺序排列，是完整的符号树，图标和名字一起按层级缩进；有查询时按
        // 匹配度重排，缩进会浮空，改由行尾的上级符号表示归属。
        let indent = if symbols.indented {
            symbol_indent(symbol.depth, row.w)
        } else {
            0.0
        };
        // 第一层的图标与其他列表的文件图标、输入框的放大镜在同一条竖直轴线上。
        let cy = icon_center_y(app, row, app.fonts.ui);
        let (glyph, color) = workspace::outline::symbol_look(p, symbol.kind);
        let icon_x = row.x + PICKER_ICON_X + indent;
        icons::symbol(frame, (icon_x, cy - 7.5), glyph, color, clip);

        let label = symbol.kind.label();
        let right = row.right() - 14.0 - frame.measure(Font::ui(app.fonts.ui_small), label);
        ui_text_small(frame, app, right, row, label, p.text_dim, clip);

        let name_x = row.x + PICKER_TEXT_X + indent;
        let room = (right - name_x - 16.0).max(0.0);
        let name = ellipsize(frame, &symbol.name, app.fonts.ui, room);
        let x = ui_text(frame, app, name_x, row, &name, p.text, clip);
        let room = (right - x - 8.0 - 16.0).max(0.0);
        if !symbols.indented
            && let Some(container) = &symbol.container
            && room > 20.0
        {
            let container = ellipsize(frame, container, app.fonts.ui_small, room);
            ui_text_small(frame, app, x + 8.0, row, &container, p.text_dim, clip);
        }
    }
}

/// 绘制工作区符号列表：与大纲相同的种类图标，名称，其后是淡色的所属容器，右侧是淡色的文件
/// 路径（相对工作区）。没有服务器提供工作区符号时只写一行说明。
fn draw_workspace_symbol_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let p = &*app.palette;
    let list = parts.list;
    let hits = &app.overlays.picker.hits;
    if app.workspace_symbols_unavailable() || hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        if app.workspace_symbols_unavailable() {
            let message = t!("workspace-picker-no-workspace-symbols");
            ui_text(
                frame,
                app,
                list.x + PICKER_TEXT_X,
                row,
                message,
                p.text_dim,
                list,
            );
        }
        return;
    }
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, hits.len()) {
        let Some(item) = app.workspace_symbol_row(hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);

        let cy = icon_center_y(app, row, app.fonts.ui);
        let (glyph, color) = workspace::outline::symbol_look(p, item.kind);
        icons::symbol(frame, (row.x + PICKER_ICON_X, cy - 7.5), glyph, color, clip);

        // 路径最多占行宽的一半，名称和容器使用其余的位置。
        let path_room = (row.w / 2.0 - 14.0).max(0.0);
        let path = ellipsize(frame, &item.path, app.fonts.ui_small, path_room);
        let right = row.right() - 14.0 - frame.measure(Font::ui(app.fonts.ui_small), &path);
        ui_text_small(frame, app, right, row, &path, p.text_dim, clip);

        let name_x = row.x + PICKER_TEXT_X;
        let room = (right - name_x - 16.0).max(0.0);
        let name = ellipsize(frame, item.name, app.fonts.ui, room);
        let x = ui_text(frame, app, name_x, row, &name, p.text, clip);
        let room = (right - x - 8.0 - 16.0).max(0.0);
        if let Some(container) = item.container
            && room > 20.0
        {
            let container = ellipsize(frame, container, app.fonts.ui_small, room);
            ui_text_small(frame, app, x + 8.0, row, &container, p.text_dim, clip);
        }
    }
}

/// 符号行的缩进（逻辑像素）：每深一层缩进 `TREE_INDENT`，与侧栏大纲相同；最多占到行宽的三分之一，
/// 使名字和右侧的种类名仍有位置。
fn symbol_indent(depth: usize, width: f32) -> f32 {
    (depth as f32 * TREE_INDENT).min(width / 3.0)
}

/// 绘制最近打开的目录和文件：图标、名字，其后是淡色的上级目录；选中或悬停的那一行右端有
/// 「✕」，点击后从最近列表中移除这一项。返回画出的「✕」，点击和悬停按它们判断。
fn draw_folder_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
) -> Vec<(Rect, PickerPart)> {
    let p = &*app.palette;
    let list = parts.list;
    if app.overlays.picker.hits.is_empty() {
        let root = app.session_path();
        let other = app.state.recent.iter().any(|f| Some(f.as_path()) != root);
        let message = if other || !app.state.recent_files.is_empty() {
            t!("workspace-picker-no-matching-folders")
        } else {
            t!("workspace-picker-no-recent-folders")
        };
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let x = list.x + PICKER_TEXT_X;
        ui_text(frame, app, x, row, message, p.text_dim, list);
        return Vec::new();
    }

    let mut hits = Vec::new();
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    let parents = app.recent_folder_parents();
    let file_parents = crate::app::parents(&app.state.recent_files);
    for i in parts.visible(scroll, app.overlays.picker.hits.len()) {
        let index = app.overlays.picker.hits[i];
        let entry = app.recent_entry(index);
        let parent = match entry {
            Some(Recent::Folder(_)) => parents.get(index),
            _ => file_parents.get(index - app.state.recent.len()),
        };
        let (Some(entry), Some(parent)) = (entry, parent) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        let forget = PickerPart::ForgetFolder(i);
        let selected = i == app.overlays.picker.selected;
        let hovered = matches!(app.pointer.hover,
            Hover::PickerRow(r) | Hover::PickerPart(PickerPart::ForgetFolder(r)) if r == i);
        draw_pick_row(app, frame, row, i, clip);
        if !selected && app.pointer.hover == Hover::PickerPart(forget) {
            frame.rect_clipped(row.inset(6.0, 1.0), RADIUS_ROW, p.hover, clip);
        }

        // 目录图标与文件列表的文件图标、输入框的放大镜在同一条竖直轴线上。
        let cy = icon_center_y(app, row, app.fonts.ui);
        let x = row.x + PICKER_ICON_X + (icons::FILE_WIDTH - icons::FOLDER_WIDTH) / 2.0;
        let name = match entry {
            Recent::Folder(folder) => {
                if crate::app::recent_host(folder).is_some() {
                    icons::server(
                        frame,
                        (x + icons::FOLDER_WIDTH / 2.0, cy),
                        p.text_muted,
                        clip,
                    );
                } else if app.recent_group(folder).is_some() {
                    icons::folders(frame, (x, cy - 6.0), p.folder, clip);
                } else {
                    icons::folder(frame, (x, cy - 6.0), false, p.folder, clip);
                }
                app.recent_title(folder)
            }
            Recent::File(file) => {
                let name = winc_editor::display_name(file).into_owned();
                draw_file_icon(frame, app, (row.x + PICKER_ICON_X, cy), &name, clip);
                name
            }
        };

        // 「✕」只在选中或悬停时显示，但位置始终预留，名称和上级目录不会因它出现而移动。
        let close = Rect::new(
            row.right() - 8.0 - BUTTON_SMALL,
            row.y + 2.0,
            BUTTON_SMALL,
            row.h - 4.0,
        );
        if selected || hovered {
            let over = app.pointer.hover == Hover::PickerPart(forget);
            draw_button(frame, p, close, clip, over, false);
            icons::close(frame, center(close), 6.5, p.text_muted, clip);
            hits.push((close, forget));
        }

        // 查询命中的字用强调色标出；截短了的文字下标对不上，不标。上级目录放不下时截短，同名
        // 目录保留区分彼此的部分（见 `fit_parent`）。
        let (in_name, in_parent) = app.folder_matched(i);
        let tag = match entry {
            Recent::Folder(folder) => app.recent_tag(folder),
            Recent::File(_) => None,
        };
        let tag_w = tag.map_or(0.0, |tag| 6.0 + frame.measure(Font::ui(app.fonts.ui), tag));
        let width = close.x - 8.0 - (row.x + PICKER_TEXT_X);
        let parent_w = recent_parent_space(frame, parent, app.fonts.ui_small, width);
        let room = (width - tag_w - parent_w).max(0.0);
        let shown = ellipsize(frame, &name, app.fonts.ui, room);
        let marks = if shown.len() == name.len() {
            in_name
        } else {
            Vec::new()
        };
        let at = (row.x + PICKER_TEXT_X, row);
        let mut x = marked_label(frame, app, app.fonts.ui, at, &shown, &marks, p.text, clip);
        if let Some(tag) = tag {
            x = ui_text(frame, app, x + 6.0, row, tag, p.text_muted, clip);
        }
        let room = close.x - 8.0 - (x + 8.0);
        if !parent.text.is_empty() && room > 20.0 {
            let shown = fit_parent(frame, parent, app.fonts.ui_small, room);
            let marks = if shown == parent.text {
                in_parent
            } else {
                Vec::new()
            };
            let (at, size) = ((x + 8.0, row), app.fonts.ui_small);
            marked_label(frame, app, size, at, &shown, &marks, p.text_dim, clip);
        }
    }
    hits
}

/// 提示条与所在区域（[`App::overlay_area`]）右上角之间的距离（逻辑像素），上边和右边相同。
const NOTICE_MARGIN: f32 = 8.0;
/// 提示条、冲突卡片左侧图标的中心离卡片左边的距离（逻辑像素）。
const NOTICE_ICON_X: f32 = 16.0;
/// 提示条、冲突卡片中文字离卡片左边的距离（逻辑像素）。
pub(crate) const NOTICE_TEXT_X: f32 = 30.0;
/// 提示条出现时滑动的距离（逻辑像素）：从角上往下滑出来。
const NOTICE_SLIDE: f32 = 6.0;

/// 提示条的高度（逻辑像素）。
const NOTICE_H: f32 = 36.0;

/// 绘制右上角的提示栈：较新的提示在上，排在冲突卡片、合并冲突卡片下方；返回正在显示的各条
/// 提示的位置。
///
/// 提示出现时从上方滑入并淡入；收起时原地淡出，所占的高度随之收拢，下方的提示上移。
pub(super) fn draw_notice_stack(app: &App, frame: &mut Frame<'_>) -> Vec<NoticeHit> {
    let disk = app.hits.conflict_card.as_ref().map(|(card, _)| *card);
    let mut top = match app.hits.merge_card.or(disk) {
        Some(card) => card.bottom(),
        None => app.overlay_top(),
    } + NOTICE_MARGIN;
    let mut hits = Vec::new();
    for notice in app.notices.cards() {
        let (opacity, dy, share) = match (notice.leaving, notice.entering) {
            (Some(clock), _) => {
                let t = clock.linear();
                (1.0 - t * t, 0.0, 1.0 - clock.progress())
            }
            (None, Some(clock)) => {
                let t = clock.linear();
                let away = (1.0 - t).powi(3);
                (1.0 - (1.0 - t).powi(2), -NOTICE_SLIDE * away, 1.0)
            }
            (None, None) => (1.0, 0.0, 1.0),
        };
        let hit = frame.with_opacity(opacity, |frame| draw_notice(app, frame, notice, top + dy));
        top += (hit.card.h + NOTICE_MARGIN) * share;
        if notice.live() {
            hits.push(hit);
        }
    }
    hits
}

/// 绘制当前文档的冲突卡片：靠在右上角，左边是提醒图标和一句「已被其他程序修改」的说明，
/// 右边依次是「比较」「使用磁盘版本」「保留当前修改」。
///
/// 返回卡片和各按钮的矩形；当前文档没有冲突时不绘制，返回 `None`。卡片一直显示到用户选择
/// 为止，不会自动消失。名字太长时从中间截短。
pub(super) fn draw_conflict(
    app: &App,
    frame: &mut Frame<'_>,
) -> Option<(Rect, Vec<(Rect, ConflictAction)>)> {
    let name = app.active_conflict()?;
    let p = &*app.palette;
    let area = app.overlay_area();
    let font = app.fonts.ui;

    let labels: Vec<f32> = ConflictAction::ALL
        .iter()
        .map(|a| frame.measure(Font::ui(font), a.label()) + 16.0)
        .collect();
    let buttons_w: f32 = labels.iter().sum::<f32>() + BUTTON_GAP * (labels.len() - 1) as f32;
    let fixed = frame.measure(
        Font::ui(font),
        &t!("workspace-conflict-modified", name = ""),
    );
    // 文字与按钮之间留 16，按钮右边留 8。
    let room =
        (area.w - 2.0 * NOTICE_MARGIN - 20.0 - NOTICE_TEXT_X - 16.0 - buttons_w - 8.0 - fixed)
            .max(24.0);
    let name = ellipsize(frame, &name, font, room).into_owned();
    let message = t!("workspace-conflict-modified", name = name);
    let text_w = frame.measure(Font::ui(font), &message);
    let width = NOTICE_TEXT_X + text_w + 16.0 + buttons_w + 8.0;
    let top = app.overlay_top() + NOTICE_MARGIN;
    let card = Rect::new(area.right() - NOTICE_MARGIN - width, top, width, 36.0);

    draw_card(frame, p, card, RADIUS_BAR, p.popup_bg);
    let icon = (
        card.x + NOTICE_ICON_X,
        text_icon_center_y(app, card, font, &message),
    );
    icons::warning(frame, icon, p.warning, card);
    ui_text(
        frame,
        app,
        card.x + NOTICE_TEXT_X,
        card,
        &message,
        p.text,
        card,
    );

    let mut x = card.right() - 8.0 - buttons_w;
    let y = card.y + (card.h - BUTTON_SMALL) / 2.0;
    let mut buttons = Vec::new();
    for (&action, w) in ConflictAction::ALL.iter().zip(labels) {
        let button = Rect::new(x, y, w, BUTTON_SMALL);
        let hovered = app.pointer.hover == Hover::ConflictButton(action);
        draw_button(frame, p, button, card, hovered, false);
        ui_text(
            frame,
            app,
            button.x + 8.0,
            button,
            action.label(),
            p.accent,
            card,
        );
        buttons.push((button, action));
        x += w + BUTTON_GAP;
    }
    Some((card, buttons))
}

/// 快速打开是否只写了位置（`:行`）：在当前文件中跳转，不列出文件。
fn picker_goes_to_line(app: &App) -> bool {
    app.picker_in_text_mode()
        && app
            .overlays
            .picker
            .input
            .text()
            .trim_start()
            .starts_with(':')
}

/// 快速打开中只写位置时的说明：转到哪一处，或选中哪一段。
fn goto_message(goto: TargetPos) -> String {
    // 行号、列号按文字传入：作为数字时会按界面语言加上千位分隔符。
    let place = |line: i64, col: Option<usize>| {
        let line = line.to_string();
        match col {
            Some(col) => {
                let column = col.to_string();
                t!(
                    "workspace-picker-place-line-column",
                    line = line,
                    column = column
                )
            }
            None => t!("workspace-picker-place-line", line = line),
        }
    };
    let line = goto.line.unsigned_abs().to_string();
    match (goto.end, goto.col) {
        (Some((end, col)), _) => {
            let (start, end) = (place(goto.line, goto.col), place(end as i64, col));
            t!("workspace-picker-goto-range", start = start, end = end)
        }
        _ if goto.line < 0 => t!("workspace-picker-goto-last-line", line = line),
        (None, Some(col)) => {
            let column = col.to_string();
            t!(
                "workspace-picker-goto-line-column",
                line = line,
                column = column
            )
        }
        (None, None) => t!("workspace-picker-goto-line", line = line),
    }
    .to_owned()
}
