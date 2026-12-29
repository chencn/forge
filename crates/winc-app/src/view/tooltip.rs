//! 悬停提示：停留满 `TOOLTIP_DELAY` 后淡入，按目标放在按钮下方、旁边或从鼠标处开始。

mod blame;

use std::borrow::Cow;

use super::popover::{EDGE, PAD_X, RULE_GAP, edge_above, edge_below, pad_y, rule_y, text_box};
use super::popup_menu::SEPARATOR_INSET;
use super::*;
use crate::app::animation::TipIcon;
use crate::app::git::blame::BlameCardHit;
use crate::app::lsp::hover::{HoverLine, TipKey, TipLayout, TipRow};
use crate::app::lsp::tip::{TextMap, TipCard, TipHit, TipSection, TipSource, TipSpan};
use crate::app::{COMMIT_ROW, CommitTarget, HistoryTarget, ResultRow};

/// 绘制按钮的悬停提示。
///
/// 鼠标在按钮上停留满 `TOOLTIP_DELAY`（500 毫秒）才显示，避免鼠标扫过时闪现。提示位于按钮
/// 下方并水平居中；下方放不下时（状态栏上的按钮）改在上方；概览标尺上的提示位于标尺左侧。
pub(super) fn draw_tooltip(app: &mut App, frame: &mut Frame<'_>) {
    // 菜单打开时不绘制悬停提示，避免盖在菜单后方或与菜单重叠。
    if app.popup().is_some() || app.overlays.has_native_menu() {
        return;
    }
    // 停留时间不足时不拼接提示文字，也不查找命中框。
    let delay = app.tooltip_delay();
    let rested = app
        .overlays
        .tooltip
        .since
        .is_some_and(|since| since.elapsed() >= delay);
    let mut language = None;
    if !matches!(app.pointer.hover, Hover::LspDiagnostic(_)) || app.command_popup_active() {
        app.lsp_note_pointer_card(None);
    }
    if let Some(signature) = app.lsp_signature_card()
        && let Some(anchor) = language_anchor(app, signature.at)
    {
        let shown = (signature.lines, signature.parameter);
        language = Some(draw_language_tip(
            app,
            frame,
            anchor,
            shown,
            TipCard::Signature,
        ));
    } else if let Some((at, pixels)) = app.hover_image() {
        app.lsp_note_pointer_card(None);
        if let Some(pixels) = pixels
            && let Some(anchor) = language_anchor(app, at)
        {
            let hit = draw_hover_image(app, frame, anchor, pixels);
            app.hits.lsp_card = Some(hit.zone);
            app.hits.lsp_tips.push(hit);
        }
        return;
    } else if let Hover::LspDiagnostic(index) = app.pointer.hover
        && rested
        && !app.command_popup_active()
    {
        // 诊断的下划线或问题圆点：与跳转到诊断时相同的诊断卡片，不遮挡诊断所在的一行；
        // 名字的说明合并在同一张卡片中。
        editor::hint::draw_pointer_card(app, frame, index);
        return;
    } else if let Some((at, lines)) = app.lsp_hover_card()
        && let Some(anchor) = language_anchor(app, at)
    {
        language = Some(draw_language_tip(
            app,
            frame,
            anchor,
            (lines, None),
            TipCard::Hover,
        ));
    }
    if let Some(drawn) = language {
        app.hits.lsp_card = drawn.map(|(rect, _)| rect);
        if let Some((_, hit)) = drawn {
            finish_tip(app, frame, hit, ScrollArea::LspTip);
        }
        return;
    }
    // 鼠标刚离开的提示在原处淡出。
    if let Some((button, label, place, clock, icon)) = &app.overlays.tooltip.leaving {
        let tip = (*button, label.as_str(), *place);
        draw_tip(app, frame, tip, icon.as_ref(), clock.fade_out());
    }
    if !rested {
        return;
    }

    // 提交历史中的提交：画详情卡片，不画一行提示。
    if let Hover::Commit(CommitTarget::History(HistoryTarget::Commit(i))) = app.pointer.hover {
        git::commit::draw_history_card(app, frame, i, app.tooltip_opacity());
        return;
    }
    let tip = workspace::panel::tooltip(app)
        .or_else(|| workspace::search_dialog::tooltip(app, frame))
        .or_else(|| git_tip(app))
        .or_else(|| button_tip(app))
        .or_else(|| app.page_tip().map(|(rect, tip)| (rect, tip.to_string())))
        .or_else(|| link_tip(app))
        .or_else(|| log_tip(app))
        .or_else(|| app.hits.name_tip.clone())
        .or_else(|| tree_tip(app));
    let Some((button, label)) = tip else {
        return;
    };
    use crate::app::animation::TipPlace;
    use crate::app::git::log::LogTarget;
    let place = match app.pointer.hover {
        Hover::RulerChange(_) | Hover::MarkdownInsert(..) => TipPlace::Beside,
        // 列表的一行：提示从开始悬停时鼠标的位置开始。
        Hover::Log(
            LogTarget::Row(_)
            | LogTarget::RefBadge(..)
            | LogTarget::RefsMore(_)
            | LogTarget::BranchRow(_)
            | LogTarget::File(_),
        )
        | Hover::TreeRow(_)
        | Hover::Result(_)
        | Hover::Commit(CommitTarget::File(_) | CommitTarget::Dir(_) | CommitTarget::Sticky(..)) => {
            TipPlace::Pointer
        }
        Hover::PluginPage(index) if app.page_tree_row(index, app.mouse()).is_some() => {
            TipPlace::Pointer
        }
        _ => TipPlace::Below,
    };
    let blame = match app.pointer.hover {
        Hover::InlineBlame(line) => Some(line),
        _ => None,
    };
    // 追溯卡片与标注左对齐：指针从标注向下（上）移就能进入卡片。
    let (button, place) = match (blame, place) {
        (Some(_), _) => (button, TipPlace::Pointer),
        (None, TipPlace::Pointer) => (
            Rect::new(app.overlays.tooltip.pointer_x, button.y, 0.0, button.h),
            place,
        ),
        (None, _) => (button, place),
    };
    let preview = blame.map(|line| app.inline_blame_preview(line));
    let icon = match app.pointer.hover {
        Hover::PluginNote(key) => app.plugin_note_tip_icon(key),
        _ => None,
    };
    let (card, open) = frame.with_opacity(app.tooltip_opacity(), |frame| {
        draw_tip_card(app, frame, button, &label, place, (icon.as_ref(), preview))
    });
    if let (Some(line), Some(open)) = (blame, open) {
        let (top, bottom) = match card.y >= button.bottom() {
            true => (button.bottom(), card.y),
            false => (card.bottom(), button.y),
        };
        let left = card.x.min(button.x);
        let right = card.right().max(button.right());
        app.hits.blame_card = Some(BlameCardHit {
            line,
            card,
            bridge: Rect::new(left, top, right - left, (bottom - top).max(0.0)),
            open,
        });
    }
    *app.overlays.tooltip.last.borrow_mut() = Some((button, label, place, icon));
}

/// 用提示框显示长名称时，把本帧本应展开全名的行改记为提示，不再展开。
///
/// 合并显示的目录和拖动文件时的文件树照常展开：展开后才点得到、放得进其中各级。
pub(super) fn keep_long_names_in_place(app: &mut App, frame: &mut Frame<'_>) {
    if !app.long_names_in_tooltip() {
        return;
    }
    let mut tip = None;
    if let Some(index) = app.overflow_candidate()
        && app.tree_dragging().is_none()
        && let Some(ws) = &app.editor.workspace
        && let Some(entry) = ws.rows().get(index)
        && entry.chain().is_empty()
    {
        let row = workspace::sidebar::overflow_row(app, index);
        if workspace::sidebar::tree_name_cut(app, frame, entry, row) {
            let mut text = (app.relative_path(&entry.path)).unwrap_or_else(|| entry.name.clone());
            if let Some(details) = app.tree_details_of(index) {
                text = format!("{text}\n{details}");
            }
            tip = Some((row, text));
        }
        app.panels.tree.overflow = None;
    }
    if let Some(overflow) = app.panels.global.overflow.take()
        && let Some(&ResultRow::File(f)) = app.panels.global.rows().get(overflow.index)
        && let Some(file) = app.panels.global.engine.results.get(f)
    {
        let row = app.result_row_rect(overflow.index);
        tip = Some((row, file.relative.clone()));
    }
    if let Some(overflow) = app.git.commit.overflow.take()
        && let Some(path) = app.commit_row_path(overflow.row)
    {
        let list = app.commit_parts().list;
        let row = Rect::new(list.x + 8.0, overflow.y, list.w - 16.0, COMMIT_ROW);
        tip = Some((row, path));
    }
    app.hits.name_tip = tip;
}

/// 返回鼠标所在的文件树中文件的详情（设置 `tree.showDetails` 打开时）：对着这一行，文字是大小和
/// 修改时间。
fn tree_tip(app: &App) -> Option<(Rect, String)> {
    let Hover::TreeRow(index) = app.pointer.hover else {
        return None;
    };
    Some((app.hits.tree_hovered?, app.tree_details_of(index)?))
}

/// 返回鼠标所在按钮（查找条、文件树、侧栏、预览切换、格式工具栏等）的提示：对着的范围和文字；
/// 鼠标不在这些按钮上时为 `None`。
fn button_tip(app: &App) -> Option<(Rect, String)> {
    Some(match app.pointer.hover {
        Hover::Search(winc_layout::SearchButton::Dock) => (
            app.layout.search_parts().dock,
            workspace::search_dialog::dock_name(app).to_owned(),
        ),
        Hover::Search(button) => (app.layout.search_parts().rect(button), button.label()),
        Hover::TreeTool(tool) => match app.hits.tree_tools.iter().find(|(_, t)| *t == tool) {
            Some(&(button, _)) => {
                let action = match tool {
                    winc_layout::TreeTool::NewFile => Some(Action::NewFileInCurrentFolder),
                    winc_layout::TreeTool::CollapseAll => Some(Action::CollapseAllFolders),
                    _ => None,
                };
                (button, winc_layout::with_key(tool.label(), action))
            }
            None => return None,
        },
        Hover::TreeMore => (
            app.hits.tree_more?,
            t!("workspace-tip-more-actions").to_owned(),
        ),
        Hover::SidebarButton => (
            app.layout.sidebar_button,
            winc_layout::with_key(t!("cmd-toggle-sidebar"), Some(Action::ToggleSidebar)),
        ),
        Hover::GifToggle => (
            app.hits.gif_toggle,
            if app.gif_playing()? {
                t!("preview-gif-pause")
            } else {
                t!("preview-gif-play")
            }
            .to_owned(),
        ),
        Hover::Commit(crate::app::CommitTarget::Generate) => (
            app.commit_parts().generate?,
            match app.git.commit.generating.running() {
                true => t!("git-generate-stop"),
                false => t!("git-generate"),
            }
            .to_owned(),
        ),
        Hover::HttpRun(line) => match app.hits.http_runs.iter().find(|(_, l)| *l == line) {
            Some(&(button, _)) => (
                button,
                winc_layout::with_key(
                    match app.http_sending(line) {
                        true => t!("editor-http-cancel"),
                        false => t!("cmd-send-http-request"),
                    },
                    Some(Action::SendHttpRequest),
                ),
            ),
            None => return None,
        },
        Hover::Preview(mode) => {
            use winc_editor::PreviewMode::*;
            let [source, split, preview] = winc_layout::preview_segments(app.layout.preview);
            // 「预览」对应 ⇧⌘V（在源代码与预览之间切换）。
            match mode {
                Source => (source, t!("preview-mode-source").to_owned()),
                Split => (split, t!("preview-mode-split").to_owned()),
                Preview => (
                    preview,
                    winc_layout::with_key(t!("preview-mode-preview"), Some(Action::TogglePreview)),
                ),
            }
        }
        // 格式工具栏的按钮：名字和快捷键。
        Hover::SelectionTool(tool) => {
            let &(rect, _) = app.hits.selection_tools.iter().find(|(_, t)| *t == tool)?;
            (
                rect,
                winc_layout::with_key(tool.label(), Some(tool.action())),
            )
        }
        // Markdown 预览拖动把手上下方的插入块按钮：提示在上方或下方插入块。
        Hover::MarkdownInsert(element, side) => {
            let rect = app.preview.markdown.insert_rect(app, element, side)?;
            let label = match side {
                crate::app::preview::markdown::drag::InsertSide::Above => {
                    t!("preview-markdown-insert-above")
                }
                crate::app::preview::markdown::drag::InsertSide::Below => {
                    t!("preview-markdown-insert-below")
                }
            };
            (rect, label.to_owned())
        }
        _ => return None,
    })
}

/// 返回鼠标所在的链接（Markdown 预览、终端）的提示；鼠标不在链接上时为 `None`。
fn link_tip(app: &App) -> Option<(Rect, String)> {
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    Some(match app.pointer.hover {
        Hover::TerminalLink(..) => {
            let (anchor, target) = app.terminal_link_tip()?;
            let hint = t!("preview-markdown-link-hint", key = key);
            (anchor, format!("{target}\n{hint}"))
        }
        // 代码块右上角的「自动换行」切换按钮。
        Hover::MarkdownLink(i) | Hover::MarkdownLinkText(i)
            if app.hits.markdown_links.get(i).is_some_and(|(_, url, ..)| {
                url == crate::app::preview::markdown::laid::CODE_WRAP
            }) =>
        {
            let (rect, ..) = app.hits.markdown_links.get(i)?;
            let label = if app.state.markdown_code_nowrap {
                t!("preview-markdown-code-wrap-on")
            } else {
                t!("preview-markdown-code-wrap-off")
            };
            (*rect, label.to_owned())
        }
        // Markdown 预览中的链接：有 title 时提示 title，否则提示地址，脚注的编号提示脚注的内容；
        // 可编辑的预览中另起一行说明怎样打开。
        Hover::MarkdownLink(i) | Hover::MarkdownLinkText(i) if !app.markdown_link_is_control(i) => {
            let (rect, url, _, title) = app.hits.markdown_links.get(i)?;
            let note = (url.strip_prefix("#fn-"))
                .and_then(|n| app.preview.markdown.parsed.as_ref()?.footnote_text(n));
            let text = match note {
                Some(note) => note,
                None if url.starts_with("#fnref-") => return None,
                None => title
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .map_or_else(|| url.clone(), str::to_owned),
            };
            // 无法打开的链接另起一行显示原因。
            let text = match app.preview.markdown.links.get(url) {
                Some(broken) => format!("{text}\n{}", broken.reason()),
                None => text,
            };
            match app.pointer.hover {
                Hover::MarkdownLinkText(_) => {
                    let hint = t!("preview-markdown-link-hint", key = key);
                    (*rect, format!("{text}\n{hint}"))
                }
                _ => (*rect, text),
            }
        }
        Hover::MarkdownImage(i) => {
            let (rect, title) = app.hits.markdown_image_titles.get(i)?;
            (*rect, title.to_string())
        }
        _ => return None,
    })
}

/// 返回鼠标所在的日志条目（头像、提交图的线段、截短的分支名、文件和提交说明）的提示；鼠标不在
/// 这些位置上时为 `None`。
fn log_tip(app: &App) -> Option<(Rect, String)> {
    use crate::app::git::log::{LogPill, LogTarget};
    if let Hover::Log(target @ LogTarget::Filter(pill)) = app.pointer.hover {
        let rect = app.hits.log.iter().find(|(_, t)| *t == target)?.0;
        let view = app.log_view()?;
        let values: &[String] = match pill {
            LogPill::Branch => &view.query.branches,
            LogPill::Author => &view.query.authors,
            LogPill::Path => &view.query.paths,
            _ => &[],
        };
        let text = if (2..=5).contains(&values.len()) {
            values
                .iter()
                .map(|s| pill.label(s))
                .collect::<Vec<_>>()
                .join("\n")
        } else if pill == LogPill::Repo && (2..=5).contains(&view.repositories.len()) {
            view.repositories
                .iter()
                .map(|r| app.log_repository_name(r))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            git::log::pill_value(app, view, pill)
        };
        return Some((rect, text));
    }
    Some(match app.pointer.hover {
        // 日志列表中的作者头像：提示作者名和邮箱。
        Hover::Log(crate::app::git::log::LogTarget::Avatar(i)) => {
            let hit = app
                .hits
                .log
                .iter()
                .find(|(_, t)| *t == crate::app::git::log::LogTarget::Avatar(i));
            let commit = app.log_view().and_then(|v| v.commits.get(i));
            match (hit, commit) {
                (Some(&(rect, _)), Some(c)) => (rect, format!("{} <{}>", c.author, c.email)),
                _ => return None,
            }
        }
        // 日志列表中名称被截短的单个引用徽章：提示完整名称。
        Hover::Log(target @ crate::app::git::log::LogTarget::RefBadge(i, idx)) => {
            if !app.git.log.truncated_badges.contains(&(i, idx)) {
                return None;
            }
            let hit = app.hits.log.iter().find(|(_, t)| *t == target)?;
            let commit = app.log_view()?.commits.get(i)?;
            let (r, remote) = *commit.labels().get(idx)?;
            (hit.0, r.label(remote))
        }
        // 日志列表中收起的「+N」引用：弹窗未打开时提示全部名称。
        Hover::Log(target @ crate::app::git::log::LogTarget::RefsMore(i)) => {
            let hit = app.hits.log.iter().find(|(_, t)| *t == target)?;
            let commit = app.log_view()?.commits.get(i)?;
            if app
                .git
                .log
                .refs_popover
                .as_ref()
                .is_some_and(|p| p.key.matches(commit))
            {
                return None;
            }
            let names: Vec<String> = (commit.labels().into_iter())
                .map(|(r, remote)| r.label(remote))
                .collect();
            (hit.0, names.join("\n"))
        }
        // 分支面板中分支行左侧的收藏星标按钮。
        Hover::Log(target @ crate::app::git::log::LogTarget::StarBranch(i)) => {
            let hit = app.hits.log.iter().find(|(_, t)| *t == target)?;
            let branch = app.git.branches.get(app.log_branch_index(i)?)?;
            let tip = if app.is_favorite_branch(branch) {
                t!("git-branch-unfavorite")
            } else {
                t!("git-branch-favorite")
            };
            (hit.0, tip.to_owned())
        }
        // 提交图中线段的目标：点击后跳转到的提交。
        Hover::Log(crate::app::git::log::LogTarget::Line(row, line)) => {
            let target = crate::app::git::log::LogTarget::Line(row, line);
            if !app.hits.log.iter().any(|(_, t)| *t == target) {
                return None;
            }
            // 线段的命中框很小，提示放在鼠标下方，不按命中框居中。
            let (mx, my) = app.mouse();
            let rect = Rect::new(mx, my + 6.0, 0.0, 0.0);
            let commit = app
                .log_line_target(row, line)
                .and_then(|j| app.log_view().and_then(|v| v.commits.get(j)));
            let label = match commit {
                Some(c) => t!(
                    "workspace-tip-log-go-to",
                    commit = crate::app::git::log::short(&c.oid),
                    subject = c.subject.as_str()
                ),
                None => t!("workspace-tip-log-target-not-loaded").to_owned(),
            };
            (rect, label)
        }
        // 日志分支面板中截短了的分支、标签和目录名：提示全名。
        Hover::Log(crate::app::git::log::LogTarget::BranchRow(i))
            if app.git.log.long_branches.contains(&i) =>
        {
            use crate::app::git::log::{BranchRow, LogTarget};
            let hit = app
                .hits
                .log
                .iter()
                .find(|(_, t)| *t == LogTarget::BranchRow(i));
            let rows = app.log_branch_rows();
            let name = match rows.get(i) {
                Some(BranchRow::Branch { index, .. }) => {
                    app.git.branches.get(*index).map(|b| b.name.clone())
                }
                Some(BranchRow::Tag(index)) => app.git.tags.get(*index).cloned(),
                Some(BranchRow::Folder { path, .. }) => Some(path.clone()),
                _ => None,
            };
            match (hit, name) {
                (Some(&(rect, _)), Some(name)) => (rect, name),
                _ => return None,
            }
        }
        // 日志详情中目录被截短或文件被改名的条目：显示完整路径。
        Hover::Log(crate::app::git::log::LogTarget::File(i))
            if app.git.log.long_files.contains(&i) =>
        {
            let hit = app
                .hits
                .log
                .iter()
                .find(|(_, t)| *t == crate::app::git::log::LogTarget::File(i));
            match (hit, app.log_file_tip(i)) {
                (Some(&(rect, _)), Some(tip)) => (rect, tip),
                _ => return None,
            }
        }
        Hover::Log(target @ crate::app::git::log::LogTarget::CompareSwap) => {
            let hit = app.hits.log.iter().find(|(_, t)| *t == target)?;
            (hit.0, t!("git-compare-swap").to_owned())
        }
        // 日志详情里改动的文件一行右端的「全部折叠」「全部展开」。
        Hover::Log(target @ crate::app::git::log::LogTarget::FilesFoldAll) => {
            let hit = app.hits.log.iter().find(|(_, t)| *t == target)?;
            (hit.0, fold_all_tip(&app.log_file_layout()))
        }
        // 日志列表中延伸到右端仍放不下的提交说明：提示整句。
        Hover::Log(crate::app::git::log::LogTarget::Row(i)) => {
            let hit = app
                .hits
                .log
                .iter()
                .find(|(_, t)| *t == crate::app::git::log::LogTarget::Row(i));
            let commit = app.log_view().and_then(|v| v.commits.get(i));
            match (hit, commit) {
                (Some(&(rect, _)), Some(c)) => {
                    let label = match &c.repository {
                        Some(root) => format!("{}\n{}", c.subject, root.display()),
                        None if app.git.log.clipped == Some(i) => c.subject.clone(),
                        None => return None,
                    };
                    (rect, label)
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// 返回 Git 面板标题行的按钮、日志标签栏右端的「移至面板」、提交历史标题行按钮的提示：对着的
/// 范围和文字；鼠标不在这些位置上时为 `None`。
fn git_tip(app: &App) -> Option<(Rect, String)> {
    use crate::app::git::panel::PanelHit;
    let commit_hit = |target| {
        app.hits
            .commit
            .iter()
            .find(|(_, t)| *t == target)
            .map(|h| h.0)
    };
    match app.pointer.hover {
        Hover::GitPanel(hit) => {
            let rect = match hit {
                // 「移至面板」有两处：标签栏右端和编辑区模式日志标题栏，优先用命中的那处。
                PanelHit::ToPanel => app
                    .hits
                    .git_panel
                    .iter()
                    .find(|(_, h)| *h == hit)
                    .map_or(app.layout.terminal_return, |(rect, _)| *rect),
                _ => app.hits.git_panel.iter().find(|(_, h)| *h == hit)?.0,
            };
            let label = match hit {
                PanelHit::ToEditor => t!("git-panel-move-to-editor").to_owned(),
                PanelHit::ToPanel => t!("git-panel-move-to-panel").to_owned(),
                PanelHit::Hide => {
                    winc_layout::with_key(t!("git-panel-hide"), Some(Action::GitShowLog))
                }
                _ => return None,
            };
            Some((rect, label))
        }
        Hover::Commit(target @ CommitTarget::History(HistoryTarget::Log)) => {
            let tip = t!("menu-log-show-in-log");
            let label = winc_layout::with_key(tip, Some(Action::GitShowLog));
            Some((commit_hit(target)?, label))
        }
        Hover::Log(
            target @ (crate::app::git::log::LogTarget::Refresh
            | crate::app::git::log::LogTarget::Fetch
            | crate::app::git::log::LogTarget::CompareWorktree
            | crate::app::git::log::LogTarget::CherryPick
            | crate::app::git::log::LogTarget::LocateHead
            | crate::app::git::log::LogTarget::BranchesToggle
            | crate::app::git::log::LogTarget::DetailsToggle
            | crate::app::git::log::LogTarget::Columns
            | crate::app::git::log::LogTarget::BranchesExpandAll
            | crate::app::git::log::LogTarget::BranchesCollapseAll),
        ) => {
            use crate::app::git::log::LogTarget;
            let rect = app.hits.log.iter().find(|(_, t)| *t == target)?.0;
            let label = match target {
                LogTarget::Refresh => t!("git-log-refresh"),
                LogTarget::Fetch => t!("menu-git-fetch"),
                LogTarget::CompareWorktree => t!("menu-log-compare-worktree"),
                LogTarget::CherryPick => t!("menu-log-cherry-pick"),
                LogTarget::LocateHead => t!("git-log-locate-head"),
                LogTarget::BranchesToggle => {
                    if app.state.log_branches.unwrap_or(true) {
                        t!("git-log-hide-branches")
                    } else {
                        t!("git-log-show-branches")
                    }
                }
                LogTarget::DetailsToggle => {
                    if app.state.log_details.unwrap_or(true) {
                        t!("git-log-hide-details")
                    } else {
                        t!("git-log-show-details")
                    }
                }
                LogTarget::Columns => t!("git-log-view-options"),
                LogTarget::BranchesExpandAll => t!("git-log-expand-branches"),
                LogTarget::BranchesCollapseAll => t!("git-log-collapse-branches"),
                _ => return None,
            };
            let action = match target {
                LogTarget::Refresh => Some(Action::GitRefreshLog),
                _ => None,
            };
            Some((rect, winc_layout::with_key(label, action)))
        }
        _ => None,
    }
}

/// 画一条提示：对着 `button`，文字 `label`，位置见 [`crate::app::animation::TipPlace`]。整条
/// 按 `opacity` 变淡，用于淡入淡出。
fn draw_tip(
    app: &App,
    frame: &mut Frame<'_>,
    tip: (Rect, &str, crate::app::animation::TipPlace),
    icon: Option<&TipIcon>,
    opacity: f32,
) {
    let (button, label, place) = tip;
    frame.with_opacity(opacity, |frame| {
        draw_tip_card(app, frame, button, label, place, (icon, None));
    });
}

/// 立即在 `anchor` 下方（放不下时在上方）绘制悬停提示卡片，不等待悬停延迟。
pub(super) fn draw_instant_tip(app: &App, frame: &mut Frame<'_>, anchor: Rect, label: &str) {
    draw_tip_card(
        app,
        frame,
        anchor,
        label,
        crate::app::animation::TipPlace::Below,
        (None, None),
    );
}

/// 绘制一张常规悬停提示，给出 `icon` 时画在第一行文字之前。
fn draw_tip_card(
    app: &App,
    frame: &mut Frame<'_>,
    button: Rect,
    label: &str,
    place: crate::app::animation::TipPlace,
    (icon, blame): (
        Option<&TipIcon>,
        Option<Option<winc_editor::git::BlamePreview<'_>>>,
    ),
) -> (Rect, Option<Rect>) {
    let p = &*app.palette;
    // 提示分「名称   快捷键」两栏，快捷键以淡色显示在右侧，两栏间距至少 16 逻辑像素。含 `\n` 时
    // 第一段为正文，其余各段为淡色说明（如标签的文件名和所在目录）。
    let (name, key) = match label.split_once(winc_layout::TIP_KEY) {
        Some((name, key)) => (name, Some(key)),
        None => (label, None),
    };
    // 外部文字中的 Tab 按空格显示。
    let name = match name.contains('\t') {
        true => Cow::Owned(name.replace('\t', "    ")),
        false => Cow::Borrowed(name),
    };
    let name = name.as_ref();
    let size = app.fonts.ui_small;
    let key_w = key.map_or(0.0, |k| 16.0 + frame.measure(Font::ui(size), k));
    // 提示宽度不超过 `TOOLTIP_MAX_WIDTH`，也不超出窗口（左右各留 4 逻辑像素边距）；
    // 文字区再减去左右各 10 逻辑像素的内边距。
    let max_width = TOOLTIP_MAX_WIDTH.min(app.layout.window.w - 8.0);
    let icon_w = if icon.is_some() { TIP_ICON } else { 0.0 };
    let room = max_width - 20.0 - icon_w;
    let lines = tip_lines(name, room, key_w, |piece| {
        frame.measure(Font::ui(size), piece)
    });
    let name_w = lines
        .iter()
        .map(|(line, _)| frame.measure(Font::ui(size), line))
        .fold(0.0, f32::max);
    // 行尾追溯卡片在提交信息下面还有改动预览和「查看提交」。
    let section = blame.map(|preview| blame::Section::new(app, frame, preview, room));
    let (extra_w, extra_h) = section.as_ref().map_or((0.0, 0.0), |s| (s.width, s.height));
    let width = ((icon_w + name_w + key_w).max(extra_w) + 20.0).min(max_width);
    // 单行高 26 逻辑像素，每多一行增加 18。
    let height = 8.0 + TIP_LINE * lines.len() as f32 + extra_h;
    let rect = tip_rect(
        app,
        button,
        place,
        (false, app.layout.window),
        width,
        height,
    );
    draw_card(frame, p, rect, RADIUS_ROW, p.popup_bg);
    for (i, &(line, body)) in lines.iter().enumerate() {
        let row = tip_row(rect, i);
        let color = if body { p.text } else { p.text_dim };
        ui_text_small(frame, app, rect.x + 10.0 + icon_w, row, line, color, rect);
    }
    if let Some((symbol, color)) = icon {
        let row = tip_row(rect, 0);
        let center = (rect.x + 10.0 + 7.0, row.y + row.h / 2.0);
        app.draw_page_tab_symbol(frame, symbol, center, *color, rect);
    }
    let open = section.map(|s| s.draw(app, frame, rect, tip_row(rect, lines.len()).y));
    if let Some(key) = key {
        let w = frame.measure(Font::ui(size), key);
        ui_text_small(
            frame,
            app,
            rect.right() - 10.0 - w,
            tip_row(rect, 0),
            key,
            p.text_dim,
            rect,
        );
    }
    (rect, open)
}

/// 悬停提示的行高（逻辑像素，18）。
///
/// 容纳小号界面字体和等宽说明文字，同时让多行说明保持紧凑。
pub(in crate::view) const TIP_LINE: f32 = 18.0;

/// 悬停提示中图标左边缘到文字左边缘的距离（逻辑像素）。
const TIP_ICON: f32 = 20.0;

/// 返回一张提示卡中指定行的文字区域。
fn tip_row(card: Rect, line: usize) -> Rect {
    Rect::new(
        card.x,
        card.y + 4.0 + TIP_LINE * line as f32,
        card.w,
        TIP_LINE,
    )
}

/// 按目标和可用区域定位悬停或签名卡片。
///
/// `above` 为真时优先放在目标上方。卡片在 `bounds` 内的一侧放不下时改放另一侧，两侧都放不下时
/// 放在空间较大的一侧。水平方向只限制在窗口内。
fn tip_rect(
    app: &App,
    button: Rect,
    place: crate::app::animation::TipPlace,
    (above, bounds): (bool, Rect),
    width: f32,
    height: f32,
) -> Rect {
    use crate::app::animation::TipPlace;

    if place == TipPlace::Beside {
        // 默认放在目标左侧、垂直居中，不遮挡鼠标和右侧正文；左侧放不下时改到右侧。
        let left = button.x - 8.0 - width;
        let x = if left >= 4.0 {
            left
        } else {
            let right = (app.layout.window.right() - width - 4.0).max(4.0);
            (button.right() + 8.0).min(right)
        };
        let top = (app.layout.window.bottom() - height - 4.0).max(4.0);
        let y = (button.y + button.h / 2.0 - height / 2.0).clamp(4.0, top);
        Rect::new(x, y, width, height)
    } else {
        let (up, down) = (button.y - 6.0 - height, button.bottom() + 6.0);
        let fits_up = up >= bounds.y;
        let fits_down = down + height <= bounds.bottom();
        let y = match (above, fits_up, fits_down) {
            (true, true, _) | (false, true, false) => up,
            (_, _, true) => down,
            _ if button.y - bounds.y > bounds.bottom() - button.bottom() => up,
            _ => down,
        };
        // 对着一行时文字从鼠标处开始，对着按钮时居中。
        let x = match place {
            TipPlace::Pointer => button.x - 10.0,
            _ => button.x + (button.w - width) / 2.0,
        };
        let right = (app.layout.window.right() - width - 4.0).max(4.0);
        Rect::new(x.clamp(4.0, right), y, width, height)
    }
}

/// 返回编辑区内语言提示所附的字符区域。
pub(in crate::view) fn language_anchor(app: &App, at: usize) -> Option<Rect> {
    let (x, y) = app.anchor_point(at)?;
    if !app.layout.text.contains(x, y + app.fonts.line_height / 2.0) {
        return None;
    }
    let width = app
        .anchor_point(at + 1)
        .filter(|&(right, top)| top == y && right > x)
        .map_or(app.metrics.cell, |(right, _)| right - x);
    Some(Rect::new(x, y, width, app.fonts.line_height))
}

/// 围栏语言是否为 Typst 代码模式（`typc`），其内容没有前导 `#`，需按代码模式分析。
fn is_typst_code(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("typc")
}

/// 根据代码块围栏语言或当前文档语言解析词法高亮规则。
fn resolve_code_language(
    lang: Option<&str>,
    fallback: Option<&'static winc_syntax::Language>,
) -> Option<&'static winc_syntax::Language> {
    if let Some(name) = lang.filter(|name| !name.is_empty()) {
        if let Some(found) = winc_syntax::find(name) {
            return Some(found);
        }
        let by_ext = winc_syntax::detect(&format!("x.{name}"));
        if by_ext.has_highlighting() {
            return Some(by_ext);
        }
    }
    fallback.filter(|lang| lang.has_highlighting())
}

/// 按词法标记使用等宽字体绘制一段代码，返回绘制结束时的横坐标。
fn draw_code_tokens(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (mut x, y): (f32, f32),
    (text, tokens, offset): (&str, &[winc_syntax::Token], usize),
    clip: Rect,
) -> f32 {
    let p = &*app.palette;
    if tokens.is_empty() {
        return frame.text(Font::mono(size), (x, y), text, p.text, clip);
    }
    let italic_comments = app.italic_comments();
    let mut token = tokens.partition_point(|item| item.end <= offset);
    let mut run_start = 0;
    let mut run_kind: Option<winc_syntax::TokenKind> = None;
    for (col, (byte, _)) in text.char_indices().enumerate() {
        let at = offset + col;
        while tokens.get(token).is_some_and(|item| item.end <= at) {
            token += 1;
        }
        let kind = tokens
            .get(token)
            .filter(|item| item.start <= at)
            .map_or(winc_syntax::TokenKind::Text, |item| item.kind);
        if let Some(current) = run_kind
            && current != kind
        {
            x = frame.text(
                editor::token_font(current, size, italic_comments),
                (x, y),
                &text[run_start..byte],
                p.token(current),
                clip,
            );
            run_start = byte;
        }
        run_kind = Some(kind);
    }
    if let Some(kind) = run_kind {
        x = frame.text(
            editor::token_font(kind, size, italic_comments),
            (x, y),
            &text[run_start..],
            p.token(kind),
            clip,
        );
    }
    x
}

/// 沿用悬停提示的折行规则，代码块使用等宽字体与词法着色，分隔线绘制为细横线；间距见 `popover`。
///
/// 卡片限制在编辑区的文字区域内，不遮挡标签栏；高度不超过文字区域的一半，超出的内容在卡片内
/// 滚动。返回卡片及其命中范围，没有可绘制的内容时为 `None`。折行、着色和测量的结果缓存在
/// [`TipLayout`] 中，说明内容与排版条件不变时只绘制，滚动只改变绘制的起点。
fn draw_language_tip(
    app: &App,
    frame: &mut Frame<'_>,
    anchor: Rect,
    (lines, emphasis): (&[HoverLine], Option<std::ops::Range<usize>>),
    card: TipCard,
) -> Option<(Rect, TipHit)> {
    let signature = card == TipCard::Signature;
    let above = signature || hover_above(app);
    let area = app.layout.text;
    let max_width = TOOLTIP_MAX_WIDTH.min(app.layout.window.w - 8.0);
    let pad_y = pad_y(TIP_LINE);
    // 高度不超过文字区域的一半，锚点在任何一行时都至少有一侧放得下。
    let max_h = (area.h / 2.0 - 2.0 * pad_y).max(TIP_LINE);
    let cache = app.lsp_tip_layout();
    let layout = tip_layout(
        app,
        cache,
        frame,
        lines,
        max_width,
        (signature, emphasis.is_some()),
    );
    if layout.rows.is_empty() {
        return None;
    }
    let view_h = layout.height.min(max_h);
    let width = (layout.width + 2.0 * PAD_X).min(max_width).ceil();
    let size = (width, 2.0 * pad_y + view_h);
    let rect = match signature.then_some(app.hits.suggest_card).flatten() {
        Some(suggest) => signature_rect(app, anchor, suggest, size),
        None => language_rect(app, anchor, above, size),
    };
    let view = Rect::new(rect.x, rect.y + pad_y, rect.w, view_h);
    let hit = TipHit {
        card,
        stamp: layout.stamp,
        zone: Rect::new(rect.x, rect.y - EDGE, rect.w, rect.h + 2.0 * EDGE),
        view,
        content: layout.height,
        sections: [
            Some(TipSection {
                source: TipSource::Tip,
                x: rect.x + PAD_X,
                y: 0.0,
            }),
            None,
        ],
    };
    let scroll = app.lsp_tip_scroll(card, hit.stamp).min(hit.max_scroll());
    let p = &*app.palette;
    draw_card(frame, p, rect, RADIUS_POPUP, p.popup_bg);
    let select = tip_span(app, &hit, 0);
    let text = (&*layout, emphasis, signature);
    draw_tip_rows(
        app,
        frame,
        text,
        (rect.x + PAD_X, view.y - scroll),
        (rect, select),
    );
    Some((rect, hit))
}

/// 记录本帧绘制的卡片 `hit`，并在内容超出卡片时绘制区域 `area` 的滚动条。
pub(in crate::view) fn finish_tip(
    app: &mut App,
    frame: &mut Frame<'_>,
    hit: TipHit,
    area: ScrollArea,
) {
    let scroll = app
        .lsp_tip_scroll(hit.card, hit.stamp)
        .min(hit.max_scroll());
    draw_scrollbar(app, frame, area, hit.stamp, hit.view, scroll, hit.content);
    app.hits.lsp_tips.push(hit);
}

/// 返回卡片 `hit` 中第 `section` 部分所选的范围：起止的（段落，字节偏移）。
pub(in crate::view) fn tip_span(app: &App, hit: &TipHit, section: usize) -> Option<TipSpan> {
    let (from, to) = app.lsp_tip_selection(hit.card, hit.stamp)?;
    let at = |pos: crate::app::lsp::tip::TipPos| match pos.section.cmp(&section) {
        std::cmp::Ordering::Less => (0, 0),
        std::cmp::Ordering::Equal => (pos.para, pos.byte),
        std::cmp::Ordering::Greater => (usize::MAX, 0),
    };
    let (a, b) = (at(from), at(to));
    (a < b).then_some((a, b))
}

/// 在 `clip` 内以选区颜色绘制 `map` 中所选的范围 `span`（起止的段落与字节偏移）；`origin` 为
/// 文字起点与第一行的上沿（窗口坐标）。
pub(in crate::view) fn draw_tip_selection(
    frame: &mut Frame<'_>,
    p: &Palette,
    map: &TextMap,
    (x, top): (f32, f32),
    (clip, (from, to)): (Rect, TipSpan),
) {
    let start = map
        .rows
        .partition_point(|row| top + row.top + row.height <= clip.y);
    for row in &map.rows[start..] {
        let y = top + row.top;
        if y >= clip.bottom() {
            break;
        }
        let a = (row.para, row.bytes.start).max(from);
        let b = (row.para, row.bytes.end).min(to);
        if a >= b {
            continue;
        }
        let (x0, x1) = (map.x_of(row, a.1), map.x_of(row, b.1));
        let band = Rect::new(x + x0, y, x1 - x0, row.height);
        frame.rect_clipped(band, 0.0, p.selection, clip);
    }
}

/// 在所指行旁绘制图片，窗口较小时按比例缩小。
fn draw_hover_image(
    app: &App,
    frame: &mut Frame<'_>,
    anchor: Rect,
    pixels: &winc_preview::image::Pixels,
) -> TipHit {
    let (w, h) = (pixels.width as f32, pixels.height as f32);
    let pad = super::popover::FOOTER_PAD;
    let width = (app.layout.window.w - 8.0 - 2.0 * pad).clamp(1.0, 320.0);
    let height = (app.layout.text.h / 2.0 - 2.0 * pad).clamp(1.0, 240.0);
    let ratio = (width / w).min(height / h).min(1.0 / frame.scale());
    let size = (w * ratio + 2.0 * pad, h * ratio + 2.0 * pad);
    let rect = language_rect(app, anchor, hover_above(app), size);
    let view = Rect::new(rect.x + pad, rect.y + pad, w * ratio, h * ratio);
    draw_card(
        frame,
        &app.palette,
        rect,
        RADIUS_POPUP,
        app.palette.popup_bg,
    );
    frame.pixels_scaled(view, pixels.width, pixels.height, &pixels.rgba, rect);
    TipHit {
        card: TipCard::Hover,
        stamp: 0,
        zone: Rect::new(rect.x, rect.y - EDGE, rect.w, rect.h + 2.0 * EDGE),
        view,
        content: view.h,
        sections: [None, None],
    }
}

/// 悬停卡片是否优先放在所在行的上方（`editor.hoverAbove`，默认为否）。
pub(in crate::view) fn hover_above(app: &App) -> bool {
    app.config.hover_above == Some(true)
}

/// 返回附在字符区域 `anchor`（一行高）旁、宽高为 `size` 的说明卡片。
///
/// 卡片的细边框外沿落在该行的上边界或下边界，不切过相邻一行字形的中部；文字与该字符左对齐。
/// `above` 为真时优先放在上方；一侧放不下时改放另一侧，两侧都放不下时放在空间较大的一侧。
/// 水平方向只限制在窗口内。
pub(in crate::view) fn language_rect(
    app: &App,
    anchor: Rect,
    above: bool,
    (w, h): (f32, f32),
) -> Rect {
    let bounds = app.layout.text;
    let (up, down) = (edge_above(anchor.y) - h, edge_below(anchor.bottom()));
    let fits_up = up - EDGE >= bounds.y;
    let fits_down = down + h + EDGE <= bounds.bottom();
    let y = match (above, fits_up, fits_down) {
        (true, true, _) | (false, true, false) => up,
        (_, _, true) => down,
        _ if anchor.y - bounds.y > bounds.bottom() - anchor.bottom() => up,
        _ => down,
    };
    Rect::new(language_x(app, anchor, w), y.round(), w, h)
}

/// 补全列表 `suggest` 同时打开时计算签名帮助卡片的位置，避开补全列表所在一侧，避免两张卡片重叠。
fn signature_rect(app: &App, anchor: Rect, suggest: Rect, (w, h): (f32, f32)) -> Rect {
    let bounds = app.layout.text;
    let y = if suggest.y >= anchor.y {
        let up = edge_above(anchor.y) - h;
        if up - EDGE >= bounds.y {
            up
        } else {
            let below_suggest = edge_below(suggest.bottom());
            if below_suggest + h + EDGE <= bounds.bottom() {
                below_suggest
            } else {
                up.max(bounds.y + EDGE)
            }
        }
    } else {
        let down = edge_below(anchor.bottom());
        let above_suggest = edge_above(suggest.y) - h;
        if down + h + EDGE <= bounds.bottom() {
            down
        } else if above_suggest - EDGE >= bounds.y {
            above_suggest
        } else {
            down.min(bounds.bottom() - h - EDGE)
        }
    };
    Rect::new(language_x(app, anchor, w), y.round(), w, h)
}

fn language_x(app: &App, anchor: Rect, w: f32) -> f32 {
    let right = (app.layout.window.right() - w - 4.0).max(4.0);
    (anchor.x - PAD_X).clamp(4.0, right).round()
}

/// 返回说明中一行使用的字体：代码行为等宽字体，其余为界面字体；`size` 为字号（逻辑像素）。
pub(in crate::view) fn tip_font(row: Option<&TipRow>, size: f32) -> Font {
    match row {
        Some(TipRow::Code { .. }) => Font::mono(size),
        _ => Font::ui(size),
    }
}

/// 返回按卡片的最大宽度 `width`（逻辑像素，文字左右各留 [`PAD_X`]）排版的说明。
/// `signature` 为是否为签名帮助，`emphasis` 为是否强调活动参数。
///
/// 说明内容与排版条件不变时复用 `cache` 中的结果。
pub(in crate::view) fn tip_layout<'a>(
    app: &App,
    cache: &'a std::cell::RefCell<TipLayout>,
    frame: &mut Frame<'_>,
    lines: &[HoverLine],
    width: f32,
    (signature, emphasis): (bool, bool),
) -> std::cell::RefMut<'a, TipLayout> {
    let fallback = app.editor.active().map(|doc| doc.highlighter.language());
    let (ui, mono) = (app.metrics.ui, app.metrics.mono);
    let key = TipKey {
        size: app.fonts.ui_small,
        width,
        fonts: [ui.ascent, ui.cell, mono.ascent, mono.cell],
        signature,
        emphasis,
        fallback: fallback.map(|language| language.id),
    };
    let mut layout = cache.borrow_mut();
    if !layout.matches(lines, &key) {
        layout_language_tip(frame, &mut layout, lines, key, fallback);
    }
    layout
}

/// 从 (`x`, `top`) 起绘制排版好的说明行，只绘制与 `clip` 相交的行。`emphasis` 为签名帮助首行中
/// 活动参数的字节范围，`signature` 为是否为签名帮助，`select` 为所选的范围（起止的段落与
/// 字节偏移），以选区颜色绘制在文字下方。链接以强调色绘制。
pub(in crate::view) fn draw_tip_rows(
    app: &App,
    frame: &mut Frame<'_>,
    (layout, emphasis, signature): (&TipLayout, Option<std::ops::Range<usize>>, bool),
    (x, top): (f32, f32),
    (clip, select): (Rect, Option<TipSpan>),
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    if let Some(span) = select {
        draw_tip_selection(frame, p, &layout.map, (x, top), (clip, span));
    }
    for i in layout.visible(clip.y - top, clip.bottom() - top) {
        let (item, row_top) = (&layout.rows[i], top + layout.tops[i]);
        let row = Rect::new(clip.x, row_top, clip.w, TIP_LINE);
        let y = ui_baseline(app, row, size);
        match item {
            // 分隔线位于上下两行字形框之间的正中，左右缩进与菜单的分隔线相同。
            TipRow::Rule => {
                let before = Rect::new(clip.x, row_top - TIP_LINE, clip.w, TIP_LINE);
                let after = Rect::new(clip.x, row_top + RULE_GAP, clip.w, TIP_LINE);
                let prev = i.checked_sub(1).and_then(|i| layout.rows.get(i));
                let above = text_box(app, frame, before, tip_font(prev, size)).1;
                let next = tip_font(layout.rows.get(i + 1), size);
                let below = text_box(app, frame, after, next).0;
                let y = rule_y(above, below, frame.scale());
                let width = (clip.w - 2.0 * SEPARATOR_INSET).max(0.0);
                let line = Rect::new(clip.x + SEPARATOR_INSET, y, width, 1.0);
                frame.rect_clipped(line, 0.0, p.separator, clip);
            }
            TipRow::Code {
                line,
                bytes,
                offset,
            } => {
                let text = &layout.lines[*line].text[bytes.clone()];
                if i == 0
                    && let Some(range) = emphasis.clone()
                    && let (Some(before), Some(active), Some(after)) = (
                        text.get(..range.start),
                        text.get(range.clone()),
                        text.get(range.end..),
                    )
                {
                    let font = Font::mono(size);
                    let start = frame.text(font, (x, y), before, p.text, clip);
                    let end = frame.text(font, (start, y), active, p.accent, clip);
                    frame.text(font, (end, y), after, p.text, clip);
                } else {
                    let tokens = &layout.tokens[*line];
                    draw_code_tokens(frame, app, size, (x, y), (text, tokens, *offset), clip);
                }
            }
            TipRow::Text { line, bytes } => {
                let color = if i == 0 || !signature {
                    p.text
                } else {
                    p.text_dim
                };
                let text = &layout.lines[*line].text;
                let font = Font::ui(size);
                let (mut cx, mut at) = (x, bytes.start);
                for link in layout.map.links_in(*line, bytes) {
                    let (start, end) = (link.start.max(at), link.end.min(bytes.end));
                    cx = frame.text(font, (cx, y), &text[at..start], color, clip);
                    cx = frame.text(font, (cx, y), &text[start..end], p.accent, clip);
                    at = end;
                }
                frame.text(font, (cx, y), &text[at..bytes.end], color, clip);
            }
        }
    }
}

/// 按 `key` 中的宽度折行并为代码块着色，结果写入 `layout`。全部内容都排入，不受卡片高度限制；
/// 同时记下每个字符边界的位置，供选择和点击链接使用。
fn layout_language_tip(
    frame: &mut Frame<'_>,
    layout: &mut TipLayout,
    lines: &[HoverLine],
    key: TipKey,
    fallback: Option<&'static winc_syntax::Language>,
) {
    use crate::app::lsp::hover::HoverKind;
    use std::hash::{Hash, Hasher};

    let TipKey {
        size,
        width: max_width,
        signature,
        emphasis,
        ..
    } = key;
    let room = (max_width - 2.0 * PAD_X).max(1.0);
    if layout.lines != lines {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        lines.hash(&mut hasher);
        layout.stamp = hasher.finish();
        layout.lines.clear();
        layout.lines.extend_from_slice(lines);
    }
    layout.key = Some(key);
    layout.rows.clear();
    layout.tops.clear();
    layout.map.clear();
    layout.tokens.clear();
    layout.tokens.resize_with(lines.len(), Vec::new);
    let (rows, tokens, map) = (&mut layout.rows, &mut layout.tokens, &mut layout.map);
    let tops = &mut layout.tops;
    let (mut width, mut height) = (0.0_f32, 0.0_f32);

    let mut chars = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let para = map.push_para((!line.is_rule()).then_some(line.text.as_str()), &line.links);
        let (font, code) = match &line.kind {
            HoverKind::Rule => {
                rows.push(TipRow::Rule);
                tops.push(height);
                height += RULE_GAP;
                continue;
            }
            HoverKind::Text => (Font::ui(size), false),
            HoverKind::Code { lang, first } => {
                let typst_code = lang.as_deref().is_some_and(is_typst_code);
                let language = resolve_code_language(lang.as_deref(), fallback);
                if (*first || index == 0) && (typst_code || language.is_some()) {
                    let block = lines[index..]
                        .iter()
                        .take(1)
                        .chain(lines[index + 1..].iter().take_while(|line| {
                            matches!(line.kind, HoverKind::Code { first: false, .. })
                        }))
                        .map(|line| line.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let rows = if typst_code {
                        winc_syntax::highlight_typst_code(&block)
                    } else {
                        language.map_or_else(Vec::new, |language| {
                            winc_syntax::highlight_block(language, &block)
                        })
                    };
                    for (row, spans) in tokens[index..].iter_mut().zip(rows) {
                        *row = spans;
                    }
                }
                if signature && rows.is_empty() && emphasis {
                    tokens[index].clear();
                }
                (Font::mono(size), true)
            }
        };
        // 签名帮助的首行不折行，活动参数的字节范围以整行为准。
        let wrap = if code && signature && rows.is_empty() {
            vec![line.text.as_str()]
        } else {
            winc_layout::wrap_text(&line.text, room, |text| frame.measure(font, text))
        };
        for text in wrap {
            width = width.max(frame.measure(font, text));
            let start = text.as_ptr() as usize - line.text.as_ptr() as usize;
            let bytes = start..start + text.len();
            chars.clear();
            chars.extend(text.chars());
            let advances = frame.advances(font, &chars);
            map.push_row(para, bytes.clone(), (height, TIP_LINE), &advances);
            rows.push(if code {
                let offset = line.text[..start].chars().count();
                TipRow::Code {
                    line: index,
                    bytes,
                    offset,
                }
            } else {
                TipRow::Text { line: index, bytes }
            });
            tops.push(height);
            height += TIP_LINE;
        }
    }
    while matches!(rows.last(), Some(TipRow::Rule)) {
        rows.pop();
        tops.pop();
        height -= RULE_GAP;
    }
    (layout.width, layout.height) = (width, height);
}

/// 把提示正文 `name` 按宽度 `room`（逻辑像素）折行，返回各行及其是否属于正文段。
///
/// `name` 以 `\n` 分段，第一段为正文，其余为说明；正文折出的各行都属于正文段。快捷键只占
/// 第一行，因此第一段的宽度再减去 `key_w`。`measure` 返回一段文字的宽度（逻辑像素）。
pub(super) fn tip_lines(
    name: &str,
    room: f32,
    key_w: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<(&str, bool)> {
    let mut lines = Vec::new();
    for (i, part) in name.split('\n').enumerate() {
        let width = (room - if i == 0 { key_w } else { 0.0 }).max(1.0);
        let wrapped = winc_layout::wrap_text(part, width, &mut measure);
        lines.extend(wrapped.into_iter().map(|line| (line, i == 0)));
    }
    lines
}

/// 文件列表标题行上「全部折叠」「全部展开」的提示，与按钮当前的作用一致（见
/// [`crate::app::git::log::dirs_open`]）。
pub(in crate::view) fn fold_all_tip(rows: &[crate::app::git::log::LogFileRow]) -> String {
    match crate::app::git::log::dirs_open(rows) {
        Some(true) => t!("menu-commit-collapse-all").to_owned(),
        _ => t!("menu-commit-expand-all").to_owned(),
    }
}
