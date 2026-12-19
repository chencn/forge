//! Maven 右侧工具窗口：状态、扫描调度、点击动作，以及与运行配置/终端会话的衔接。
//!
//! 功能对齐 Forge 的 `MavenTool` + `MavenPane`：工具栏（运行/停止、执行自定义目标、
//! 折叠全部、跳过测试）、Profiles 勾选与新增、反应堆/模块树、Source Roots、生命周期
//! phase、直接依赖、双击打开 POM。入口图标位于底部状态栏「最近提示」右侧。

mod scan;

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use winc_config::RunConfig;

use crate::app::terminal::run::RunEntry;
use crate::app::terminal::TermTab;
use cpui_render::Rect;

use crate::app::input::context_menu::MenuTarget;
use crate::app::{App, Focus};
use crate::field::TextField;

pub use scan::{MavenModule, MavenProject, scan};

/// 右侧工具窗口默认宽度（Forge `rightSidebarWidth` 初始 320）。
pub const MAVEN_DEFAULT_WIDTH: f32 = 320.0;
/// 右侧工具窗口最小宽度（Forge `Math.max(180, ...)`）。
pub const MAVEN_MIN_WIDTH: f32 = 180.0;

/// 生命周期 phase 列表（与 Forge `PHASES` 一致）。
pub const PHASES: [&str; 9] = [
    "clean", "validate", "compile", "test", "package", "verify", "install", "site", "deploy",
];

/// 工具窗口里可点击的目标。存字符串而不是下标，滚动、刷新时不会点错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MavenTarget {
    /// 标题栏刷新按钮。
    Refresh,
    /// 标题栏「更多」菜单。
    Options,
    /// 标题栏最大化/还原。
    Maximize,
    /// 标题栏收起面板。
    Close,
    /// 工具栏运行/停止按钮。
    PlayStop,
    /// 工具栏「执行目标」按钮：展开/收起自定义 goal 输入。
    GoalToggle,
    /// 自定义 goal 输入框。
    GoalInput,
    /// 自定义 goal 的「运行」按钮。
    GoalRun,
    /// 工具栏折叠全部。
    CollapseAll,
    /// 跳过测试复选框。
    SkipTests,
    /// Profiles 分组开关。
    ToggleBranch(String),
    /// profile 复选框。
    ToggleProfile(String),
    /// 添加 profile 输入框。
    ProfileInput,
    /// 添加 profile 的加号按钮。
    ProfileAdd,
    /// 模块行：None 表示反应堆根（与 Forge 的 `null` 一致）。
    ModuleRow(Option<String>),
    /// 生命周期 phase 行。
    PhaseRow(Option<String>, String),
}

/// Maven 工具窗口状态。
pub struct MavenState {
    pub open: bool,
    /// 扫描结果；没有 pom 或还没扫描时为 `None`。
    pub project: Option<MavenProject>,
    pub error: Option<String>,
    /// 上一次扫描的工作区根目录。
    pub folder: Option<PathBuf>,
    pub expanded: HashSet<String>,
    /// 当前选中的模块（相对工作区的路径）；`None` 是反应堆根。
    pub selected_module: Option<String>,
    pub selected_phase: String,
    pub skip_tests: bool,
    pub profiles: BTreeSet<String>,
    pub extra_profiles: Vec<String>,
    pub goal_open: bool,
    pub goal_field: TextField,
    pub profile_field: TextField,
    /// 「更多」按钮的位置，菜单从它下沿弹出。
    pub tools_button: Rect,
    /// 标题栏最大化（Forge has-expanded-right-panel）：工具窗占满编辑列。
    pub maximized: bool,
    /// 右侧工具窗口宽度（逻辑像素），Forge `rightSidebarWidth`，默认 320；拖左侧分隔条调整。
    pub width: f32,
    /// 这个面板启动过的 Maven 运行配置名：只停止这些会话，不碰用户的普通运行。
    pub launched: Vec<String>,
    pub scroll: f32,
    pub max_scroll: f32,
    pub notice: Option<String>,
}

impl Default for MavenState {
    fn default() -> Self {
        MavenState {
            open: false,
            project: None,
            error: None,
            folder: None,
            expanded: HashSet::new(),
            selected_module: None,
            selected_phase: "compile".to_string(),
            skip_tests: false,
            profiles: BTreeSet::new(),
            extra_profiles: Vec::new(),
            goal_open: false,
            goal_field: TextField::default(),
            profile_field: TextField::default(),
            tools_button: Rect::default(),
            maximized: false,
            width: MAVEN_DEFAULT_WIDTH,
            launched: Vec::new(),
            scroll: 0.0,
            max_scroll: 0.0,
            notice: None,
        }
    }
}

impl MavenState {
    /// 状态栏是否显示 Maven 入口（与 Forge `mavenIconVisible` 一致）。
    pub fn visible(&self) -> bool {
        self.project.is_some() || self.error.is_some()
    }

    /// 某个展开分支是否打开。
    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded.contains(id)
    }

    /// profile 清单：pom 里声明的 + 用户新增的。
    pub fn profile_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .project
            .as_ref()
            .map(|p| p.profiles.iter().map(|item| item.id.clone()).collect())
            .unwrap_or_default();
        for extra in &self.extra_profiles {
            if !ids.contains(extra) {
                ids.push(extra.clone());
            }
        }
        ids
    }

    }

/// 在模块树里按相对工作区路径找模块。
pub fn find_module<'a>(modules: &'a [MavenModule], path: &str) -> Option<&'a MavenModule> {
    for module in modules {
        if module.relative_path == path {
            return Some(module);
        }
        if let Some(found) = find_module(&module.modules, path) {
            return Some(found);
        }
    }
    None
}

impl App {
    /// 打开且探测到 Maven 工程时，在窗口右侧留出 Maven 工具窗口，编辑区相应让出宽度。
    /// 在 Git 面板和终端面板之前调用，终端右侧停靠时可以再让出它自己的宽度；底部面板
    /// 打开时再按露出的高度收口（见 `place_terminal_dock`），与左侧栏一致。
    pub(in crate::app) fn place_maven(&mut self) {
        self.layout.maven = cpui_render::Rect::default();
        self.layout.maven_divider = cpui_render::Rect::default();
        if !self.maven.open || !self.maven.visible() {
            return;
        }
        // 最大化的底部面板铺满整个宽度、盖在侧栏上面：右侧面板这时也一并让开。
        if self.git.panel.full && self.git_panel_shown() {
            return;
        }
        let gap = crate::theme::ISLAND_GAP;
        let l = &mut self.layout;
        // 保持编辑区的最小宽度，窗口变窄时工具窗口随之收窄，而不是整块消失。
        let most = (l.editor.w - gap - 280.0).max(MAVEN_MIN_WIDTH);
        let width = self.maven.width.clamp(MAVEN_MIN_WIDTH, most);
        // Forge `has-expanded-right-panel`：工具窗占满整个编辑列（标签栏一起让出），
        // 左侧栏、顶部工具条和下方停靠的终端保持原位。
        if self.maven.maximized {
            let x = l.top_bar.x;
            let y = l.top_bar.y;
            let w = l.top_bar.w;
            let h = (l.editor.bottom() - y).max(0.0);
            l.maven = cpui_render::Rect::new(x, y, w, h);
            for rect in [
                &mut l.top_bar,
                &mut l.tabs,
                &mut l.editor,
                &mut l.gutter,
                &mut l.text,
                &mut l.minimap,
                &mut l.split,
                &mut l.search,
                &mut l.preview,
                &mut l.browser,
                &mut l.run_file,
                &mut l.terminal_return,
                &mut l.plugin_toolbar,
            ] {
                rect.w = 0.0;
            }
            return;
        }
        let shrink = width + gap;
        // 编辑区至少留 280 逻辑像素，窄窗口不把中间挤没。
        if l.editor.w < shrink + 280.0 {
            return;
        }
        l.top_bar.w = (l.top_bar.w - shrink).max(0.0);
        l.tabs.w = (l.tabs.w - shrink).max(0.0);
        l.editor.w = (l.editor.w - shrink).max(0.0);
        l.text.w = (l.text.w - shrink).max(0.0);
        let y = l.top_bar.y;
        let h = (l.editor.bottom() - y).max(0.0);
        let edge = l.editor.right();
        l.maven = cpui_render::Rect::new(edge + gap, y, width, h);
        // 分隔条与左侧栏分隔条相同：宽 6，居中在间距中线。
        l.maven_divider = cpui_render::Rect::new(edge + gap / 2.0 - 3.0, y, 6.0, h);
    }

    /// 右侧工具窗口拖拽时的宽度范围（逻辑像素）：宽高都按 Forge 约束，并保证编辑区
    /// 仍留出最小宽度，拖动不会把工具窗口挤消失。
    pub(in crate::app) fn maven_width_bounds(&self) -> (f32, f32) {
        let gap = crate::theme::ISLAND_GAP;
        let l = &self.layout;
        let base = l.editor.w + l.maven.w + gap;
        let least = MAVEN_MIN_WIDTH;
        let most = (l.window.w - 560.0)
            .min(base - gap - 280.0)
            .max(least);
        (least, most)
    }

    /// 工作区切换/目录变化/刷新按钮：重新扫描 Maven 工程。
    ///
    /// Forge 在工程打开后延迟到空闲再扫；这里扫描是纯读 pom 且规模有上限，直接在切换到
    /// 工作区时完成，状态栏图标和面板立即就绪。
    pub(in crate::app) fn reload_maven(&mut self) {
        let root = self.editor.root().map(Path::to_path_buf);
        let previous = self.maven.folder.clone();
        let same = previous.as_ref() == root.as_ref();
        self.maven.folder = root.clone();
        self.maven.project = None;
        self.maven.error = None;
        self.maven.notice = None;
        if !same {
            self.maven.open = false;
            self.maven.maximized = false;
            self.maven.launched.clear();
            self.maven.scroll = 0.0;
            self.maven.max_scroll = 0.0;
        }
        let Some(root) = root else {
            if self.layout.maven.h > 0.0 {
                self.relayout();
            }
            self.request_redraw();
            return;
        };
        match scan(&root) {
            Ok(Some(project)) => {
                let mut expanded = HashSet::new();
                expanded.insert("project".to_string());
                if !project.profiles.is_empty() {
                    expanded.insert("profiles".to_string());
                }
                self.maven.profiles = project
                    .profiles
                    .iter()
                    .filter(|profile| profile.active_by_default)
                    .map(|profile| profile.id.clone())
                    .collect();
                self.maven.extra_profiles.clear();
                self.maven.expanded = expanded;
                self.maven.selected_module = None;
                self.maven.selected_phase = "compile".to_string();
                self.maven.project = Some(project);
            }
            Ok(None) => {
                self.maven.open = false;
                self.maven.maximized = false;
            }
            Err(error) => {
                self.maven.error = Some(error);
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 文件变化是否涉及 pom / mvnw：涉及就重扫。
    pub(in crate::app) fn maven_files_changed(&mut self, rescan: bool, paths: &[PathBuf]) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let affected = rescan || paths.iter().any(|path| is_maven_file(&root, path));
        if affected {
            self.reload_maven();
        }
    }

    /// 状态栏 Maven 按钮：展开/收起工具窗口。
    pub(in crate::app) fn toggle_maven_open(&mut self) {
        if !self.maven.visible() {
            return;
        }
        self.maven.open = !self.maven.open;
        if !self.maven.open {
            self.maven.maximized = false;
        }
        if !self.maven.open && matches!(self.focus, Focus::MavenGoal | Focus::MavenProfile) {
            self.set_focus(Focus::Editor);
        }
        self.relayout();
        self.request_redraw();
    }

    /// 标题栏「收起面板」与菜单里的同名命令：关闭工具窗口。
    pub(in crate::app) fn close_maven_panel(&mut self) {
        if !self.maven.open {
            return;
        }
        self.maven.open = false;
        self.maven.maximized = false;
        if matches!(self.focus, Focus::MavenGoal | Focus::MavenProfile) {
            self.set_focus(Focus::Editor);
        }
        self.relayout();
        self.request_redraw();
    }

    /// 标题栏最大/还原：与 Forge 展开右侧工具窗一致，编辑区整列让给工具窗。
    pub(in crate::app) fn toggle_maven_maximized(&mut self) {
        if !self.maven.open || !self.maven.visible() {
            return;
        }
        self.maven.maximized = !self.maven.maximized;
        self.relayout();
        self.request_redraw();
    }

    /// 标题栏「更多」按钮：从按钮下沿弹出菜单。
    fn open_maven_tools_menu(&mut self) {
        let rect = self.maven.tools_button;
        self.open_context_menu(MenuTarget::MavenTools, (rect.x, rect.bottom() + 4.0));
    }

    /// 处理 Maven 面板里的点击；`double` 为连击数。
    pub(in crate::app) fn maven_click(&mut self, target: MavenTarget, double: bool) {
        // 点到输入框以外的控件时输入框失焦，与浏览器里点击按钮/行会让 input blur 一致。
        if !matches!(target, MavenTarget::GoalInput | MavenTarget::ProfileInput)
            && matches!(self.focus, Focus::MavenGoal | Focus::MavenProfile)
        {
            self.set_focus(Focus::Editor);
        }
        match target {
            MavenTarget::Refresh => self.reload_maven(),
            MavenTarget::Options => self.open_maven_tools_menu(),
            MavenTarget::Maximize => self.toggle_maven_maximized(),
            MavenTarget::Close => self.close_maven_panel(),
            MavenTarget::PlayStop => {
                if self.maven_running() {
                    self.stop_maven_runs();
                } else {
                    self.run_maven_phase(self.maven.selected_phase.clone(), self.maven.selected_module.clone());
                }
            }
            MavenTarget::GoalToggle => {
                if self.maven.project.is_none() || self.maven_running() {
                    return;
                }
                self.maven.goal_open = !self.maven.goal_open;
                self.maven.notice = None;
                if self.maven.goal_open {
                    self.maven.goal_field.set_text("");
                    self.set_focus(Focus::MavenGoal);
                    self.reset_blink();
                }
                self.relayout();
                self.request_redraw();
            }
            MavenTarget::GoalInput => {
                if self.maven.project.is_some() {
                    self.set_focus(Focus::MavenGoal);
                    self.reset_blink();
                    self.request_redraw();
                }
            }
            MavenTarget::GoalRun => self.run_maven_custom(),
            MavenTarget::ProfileInput => {
                if self.maven.project.is_some() {
                    self.set_focus(Focus::MavenProfile);
                    self.reset_blink();
                    self.request_redraw();
                }
            }
            MavenTarget::ProfileAdd => self.add_maven_profile(),
            MavenTarget::ToggleProfile(id) => {
                if !self.maven.profiles.remove(&id) {
                    self.maven.profiles.insert(id);
                }
                self.request_redraw();
            }
            MavenTarget::SkipTests => {
                if self.maven.project.is_some() {
                    self.maven.skip_tests = !self.maven.skip_tests;
                    self.request_redraw();
                }
            }
            MavenTarget::CollapseAll => {
                self.maven.expanded.clear();
                self.maven.scroll = 0.0;
                self.request_redraw();
            }
            MavenTarget::ToggleBranch(id) => {
                if !self.maven.expanded.remove(&id) {
                    self.maven.expanded.insert(id);
                }
                self.request_redraw();
            }
            MavenTarget::ModuleRow(module) => {
                if double {
                    self.open_maven_pom(module);
                } else {
                    self.maven.selected_module = module;
                    self.request_redraw();
                }
            }
            MavenTarget::PhaseRow(module, phase) => {
                if double {
                    self.run_maven_phase(phase, module);
                } else {
                    self.maven.selected_module = module;
                    self.maven.selected_phase = phase;
                    self.request_redraw();
                }
            }
        }
    }

    /// 在 profile 输入框上按回车或加号时新增 profile（去重后直接勾选）。
    pub(in crate::app) fn add_maven_profile(&mut self) {
        let id = self.maven.profile_field.text().trim().to_string();
        if id.is_empty() || self.maven.profile_ids().contains(&id) {
            return;
        }
        self.maven.extra_profiles.push(id.clone());
        self.maven.profiles.insert(id);
        self.maven.profile_field.set_text("");
        self.reset_blink();
        self.relayout();
        self.request_redraw();
    }

    /// 执行自定义 goal（空格分隔，只接受常见 Maven 目标字符）。
    pub(in crate::app) fn run_maven_custom(&mut self) {
        let goals: Vec<String> = self
            .maven
            .goal_field
            .text()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if goals.is_empty() || self.maven_running() {
            return;
        }
        // 与 Forge `runCustom` 一致：提交后表单先收起，目标不合法时用顶部提示条报错。
        self.maven.goal_open = false;
        if goals.iter().any(|goal| !valid_goal(goal)) {
            self.maven.notice = Some("MAVEN_INVALID_GOAL".to_string());
            self.set_focus(Focus::Editor);
            self.relayout();
            self.request_redraw();
            return;
        }
        let Some(project) = self.maven.project.as_ref() else {
            return;
        };
        let module = self
            .maven
            .selected_module
            .clone()
            .and_then(|path| find_module(&project.modules, &path));
        let target = module
            .map(|m| m.artifact_id.clone())
            .unwrap_or_else(|| project.artifact_id.clone());
        let title = format!("{} · {}", goals.join(" "), target);
        self.maven.notice = None;
        self.set_focus(Focus::Editor);
        self.relayout();
        self.launch_maven(goals, self.maven.selected_module.clone(), title);
    }

    /// 运行某模块的某个生命周期 phase。
    pub(in crate::app) fn run_maven_phase(&mut self, phase: String, module: Option<String>) {
        if self.maven_running() {
            return;
        }
        let Some(project) = self.maven.project.as_ref() else {
            return;
        };
        let target = module
            .as_deref()
            .and_then(|path| find_module(&project.modules, path))
            .map(|m| m.artifact_id.clone())
            .unwrap_or_else(|| project.artifact_id.clone());
        self.maven.selected_module = module.clone();
        self.maven.selected_phase = phase.clone();
        self.maven.notice = None;
        let title = format!("{phase} · {target}");
        self.launch_maven(vec![phase], module, title);
    }

    /// 组装运行配置并通过现有运行系统启动（顶栏同步、运行窗口打开）。
    fn launch_maven(&mut self, goals: Vec<String>, module: Option<String>, title: String) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let Some(project) = self.maven.project.as_ref() else {
            return;
        };
        let mut args = Vec::new();
        if let Some(module) = module.as_deref() {
            let relative = module_relative_to_reactor(project, module);
            if !relative.is_empty() && relative != "." {
                args.push("-pl".to_string());
                args.push(relative);
                args.push("-am".to_string());
            }
        }
        if !self.maven.profiles.is_empty() {
            args.push(format!(
                "-P{}",
                self.maven.profiles.iter().cloned().collect::<Vec<_>>().join(",")
            ));
        }
        if self.maven.skip_tests {
            args.push("-DskipTests".to_string());
        }
        args.extend(goals);
        let config = RunConfig {
            name: title.clone(),
            command: project.invoke.clone(),
            args,
            cwd: (project.relative_path != ".").then(|| project.relative_path.clone()),
            env: Vec::new(),
        };
        if !self.maven.launched.contains(&title) {
            self.maven.launched.push(title);
        }
        let entry = RunEntry {
            folder: root,
            config,
            detected: true,
            install: None,
            plugin: None,
        };
        self.start_run(entry);
    }

    /// 视图判断鼠标是否在某个 Maven 按钮/行上（用于悬停底色）。
    pub(crate) fn maven_hover(&self, rect: cpui_render::Rect) -> bool {
        rect.contains(self.pointer.mouse.0, self.pointer.mouse.1)
    }

    /// 这个面板启动的运行会话里是否还有程序在跑。
    pub(crate) fn maven_running(&self) -> bool {
        let Some(root) = self.editor.root() else {
            return false;
        };
        let is_maven = |tab: &TermTab| {
            tab.ended.is_none()
                && tab.run.as_ref().is_some_and(|run| {
                    run.folder == root && self.maven.launched.contains(&run.config.name)
                })
        };
        (0..self.terminal.group_count()).any(|at| self.terminal.group_tabs(at).iter().any(is_maven))
    }

    /// 停止所有从这个面板启动且仍在运行的 Maven 会话。
    pub(in crate::app) fn stop_maven_runs(&mut self) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let launched = self.maven.launched.clone();
        let mut indices = Vec::new();
        for at in 0..self.terminal.group_count() {
            let matches: Vec<usize> = self
                .terminal
                .group_tabs(at)
                .iter()
                .enumerate()
                .filter(|(_, tab)| {
                    tab.ended.is_none()
                        && tab.run.as_ref().is_some_and(|run| {
                            run.folder == root && launched.contains(&run.config.name)
                        })
                })
                .map(|(index, _)| index)
                .collect();
            for index in matches {
                indices.push((at, index));
            }
        }
        for (at, index) in indices {
            self.maven_stop_tab(at, index);
        }
        self.request_redraw();
    }

    /// 双击模块打开 POM。
    fn open_maven_pom(&mut self, module: Option<String>) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let Some(project) = self.maven.project.as_ref() else {
            return;
        };
        let rel = if let Some(module) = module.as_deref() {
            find_module(&project.modules, module)
                .map(|m| m.relative_path.clone())
                .unwrap_or_else(|| module.to_string())
        } else {
            project.relative_path.clone()
        };
        let dir = if rel == "." { root } else { root.join(rel) };
        let path = dir.join("pom.xml");
        self.open_path(&path);
    }

    /// 滚轮滚动 Maven 树。
    pub(in crate::app) fn maven_wheel(&mut self, delta: f32) {
        let next = (self.maven.scroll + delta).clamp(0.0, self.maven.max_scroll.max(0.0));
        if (next - self.maven.scroll).abs() > 0.01 {
            self.maven.scroll = next;
            self.request_redraw();
        }
    }

    /// Maven 输入框的按键：回车提交、Esc 收起，其余交给通用输入框按键。
    pub(in crate::app) fn on_key_maven_field(&mut self, event: &winit::event::KeyEvent, profile: bool, base: &str, cmd: bool) {
        use winit::keyboard::{Key, NamedKey};
        if matches!(event.logical_key, Key::Named(NamedKey::Enter)) {
            if profile {
                self.add_maven_profile();
                self.set_focus(Focus::Editor);
            } else {
                self.run_maven_custom();
            }
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
            if profile {
                self.maven.profile_field.set_text("");
            } else {
                self.maven.goal_open = false;
                self.maven.goal_field.set_text("");
            }
            self.set_focus(Focus::Editor);
            self.relayout();
            return;
        }
        self.on_key_field(event, base, cmd);
    }
}

fn valid_goal(goal: &str) -> bool {
    !goal.is_empty()
        && goal
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:@/+".contains(c))
}

fn module_relative_to_reactor(project: &MavenProject, module: &str) -> String {
    let reactor = project.relative_path.trim_end_matches('/');
    if reactor == "." || reactor.is_empty() {
        return module.trim_end_matches('/').to_string();
    }
    module
        .strip_prefix(reactor)
        .unwrap_or(module)
        .trim_start_matches('/')
        .to_string()
}

fn is_maven_file(root: &Path, path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !matches!(name, "pom.xml" | "mvnw" | "mvnw.cmd") {
        return false;
    }
    // 只关心工作区内的 pom，系统临时目录或其它工程的 pom 不触发重扫。
    path.starts_with(root)
}