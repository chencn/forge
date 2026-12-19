//! 顶栏项目切换器（仿 Forge 的 `ProjectPicker`）。
//!
//! 一个 Winc 窗口里可以同时开着多个项目会话（各自独立的 `App`，页签 / Git / 终端 / LSP 互不相通）；
//! 切换器只换前台会话，旧会话留在同一个窗口的后台继续运行。点「已打开」里的项目切到它，点
//! 「最近项目」在当前窗口里打开为新的项目会话（已经开着时直接切过去），行尾的 × 关闭项目会话
//! 或把它从最近列表里移除。外观（芯片头像、弹层、行样式）对齐 Forge。

use winc_i18n::t;

use super::*;
use crate::app::ToolbarButton;
use crate::app::workspace::files::Pick;

impl App {
    /// 处理顶栏左侧项目芯片的点击：弹出 Forge 风格的项目切换器。
    ///
    /// 没有打开项目、也没有最近记录时直接弹目录选择框（与 Forge 一致）。
    pub(in crate::app) fn open_project_picker_from_toolbar(&mut self) {
        let hit = self
            .hits
            .toolbar
            .iter()
            .find(|(_, button)| *button == ToolbarButton::Project)
            .map_or(self.hits.project, |(rect, _)| *rect);
        if self.editor.root().is_none()
            && self.state.recent.is_empty()
            && self.link.shared.open_projects().is_empty()
        {
            self.pick(Pick::ProjectFolder);
            return;
        }
        let rows = self.project_picker_rows();
        let mut popup = PopupMenu::new(rows, (hit.x, hit.bottom()), false);
        // Forge `Popover`：minWidth 220、maxWidth 320；这里按内容最小 240、最高 480 并允许滚动。
        popup.min_width = 240.0;
        popup.max_height = Some(480.0);
        popup.popover = true;
        popup.project_picker = true;
        popup.line = Some((hit.y, hit.bottom()));
        self.overlays.menu_button = Some(MenuButton::Project);
        self.overlays.context_menu = Some(ContextMenu {
            target: MenuTarget::Project,
            entries: Vec::new(),
            recent: Vec::new(),
            branches: Vec::new(),
            stashes: Vec::new(),
            popup: Some(popup),
        });
        self.set_hover(Hover::None);
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 已打开项目或当前窗口的最近列表变化时，重画开着的项目切换器（保持滚动位置，只换行）。
    pub(crate) fn refresh_project_picker(&mut self) {
        let picker_open = self
            .overlays
            .context_menu
            .as_ref()
            .and_then(|menu| menu.popup.as_ref())
            .is_some_and(|popup| popup.project_picker);
        if !picker_open {
            return;
        }
        let rows = self.project_picker_rows();
        if let Some(popup) = self
            .overlays
            .context_menu
            .as_mut()
            .and_then(|menu| menu.popup.as_mut())
        {
            popup.replace_rows(rows);
        }
        self.request_redraw();
    }

    /// 项目切换器的各行：已打开项目（头像 / 名字 / 运行绿点 / 未保存蓝点 / 关闭）、最近项目
    /// （头像 / 名字 / 移除，过滤掉已在任一窗口打开的）、底部「添加文件夹」「关闭项目」
    /// 「更多项目操作」。
    fn project_picker_rows(&self) -> Vec<PopupRow> {
        let open = self.link.shared.open_projects();
        let current_key = self.link.key;
        let current_root = self.editor.root().map(Path::to_path_buf);
        let mut rows = Vec::new();
        if !open.is_empty() {
            rows.push(PopupRow::Section(
                t!("project-picker-open-count", count = open.len()).to_string(),
            ));
            for project in &open {
                rows.push(PopupRow::Project(ProjectRow {
                    key: project.key,
                    name: winc_editor::display_name(&project.root).into_owned(),
                    root: project.root.clone(),
                    running: project.running,
                    dirty: project.dirty,
                    current: Some(project.key) == current_key,
                }));
            }
            rows.push(PopupRow::Separator);
        }
        rows.push(PopupRow::Section(t!("project-picker-recent").to_string()));
        let recent: Vec<PathBuf> = self
            .state
            .recent
            .iter()
            .filter(|path| {
                !open
                    .iter()
                    .any(|project| winc_editor::same_folder(&project.root, path))
            })
            .cloned()
            .collect();
        if recent.is_empty() {
            rows.push(PopupRow::ProjectNote(
                t!("project-picker-none").to_string(),
            ));
        } else {
            for path in recent {
                let name = self.recent_title(&path);
                rows.push(PopupRow::RecentProject(RecentProjectRow { name, path }));
            }
        }
        rows.push(PopupRow::Separator);
        rows.push(PopupRow::ProjectAction(ProjectActionRow {
            label: t!("project-picker-add-folder").to_string(),
            action: ProjectAction::AddFolder,
        }));
        if let Some(root) = &current_root {
            let name = winc_editor::display_name(root);
            rows.push(PopupRow::ProjectAction(ProjectActionRow {
                label: t!("project-picker-close-named", name = name).to_string(),
                action: ProjectAction::CloseProject,
            }));
        }
        rows.push(PopupRow::ProjectAction(ProjectActionRow {
            label: t!("project-picker-more").to_string(),
            action: ProjectAction::More,
        }));
        rows
    }
}