//! 设置浮层的状态和操作，改动立刻生效并写回配置文件。
//!
//! [`SettingsState`] 保存选中的分类、页内滚动位置和正在编辑的控件；改动先更新运行时状态，
//! 再写回 [`winc_config::Config`]。关闭浮层时先离开输入框。

pub(crate) mod about;
mod adopt;
pub(in crate::app) mod ai_key;
mod card;
mod choices;
pub(in crate::app) mod diagnostics;
mod fields;
mod fonts;
mod formatters;
mod headers;
mod host;
mod import_theme;
mod lists;
mod plugin_keys;
pub(super) mod shortcuts;
mod stepper;
mod switches;
mod transfer;
mod user_themes;
mod values;

pub(crate) use lists::{exclude_text, rulers_text};
use stepper::step;
pub(in crate::app) use transfer::{EXPORTED_SETTINGS, SETTINGS_EXTENSIONS};
pub(crate) use values::ProxyMode;

use winc_editor::format::{
    Auto, FormatError, PRESETS, Plan, Program, Task, knows_how_to_install, presets,
};
use winc_i18n::t;
use winc_syntax::Language;

use super::editor::format::{host_command, task_commands, task_commands_mut};
use super::input::context_menu::{MenuTarget, menu_below, tool_setting as tool_setting_of};
use super::*;
use crate::credentials::AppSecret;
use winc_keymap::{Os, Stroke};
use winc_layout::{KeyRows, KeysLayout, Listed, SettingsText, SettingsView, theme_tile};

/// 设置浮层的状态。
#[derive(Debug, Default)]
pub struct SettingsState {
    /// 独立设置窗口所依据的编辑窗口和目录，用于按实际主机检查和安装语言服务器。
    pub(crate) lsp_context: Option<(crate::winc::WindowKey, PathBuf)>,
    /// 上次打开导入菜单时找到的 VS Code 配色主题。
    pub(crate) theme_sources: Vec<winc_theme::vscode::Source>,
    /// 保存前只在外观页绘制这套配色。
    pub(crate) theme_preview: Option<Box<winc_theme::vscode::Import>>,
    /// 预览时允许替换的同名用户主题。
    replace_theme: Option<PathBuf>,
    /// 关闭设置或选择另一来源后丢弃前一次读取。
    theme_read: Option<std::sync::mpsc::Receiver<import_theme::ReadResult>>,
    /// 浮层是否打开。
    ///
    /// 打开时覆盖整个窗口，键盘和鼠标都先交给浮层。
    pub open: bool,
    /// 是否在用自定义的提交信息提示词；打开浮层时读取一次，绘制时不读磁盘。
    pub(crate) custom_commit_prompt: bool,
    /// 本次打开了只对新终端生效的设置、且已有终端：关闭浮层时提示。
    pub(crate) new_terminal_hint: bool,
    /// 当前选中的设置项，由键盘上下键或鼠标点击选中；右侧显示的是该设置项所在的那一页。
    pub selected: Setting,
    /// 是否用键盘移动过选中项。
    ///
    /// 只有此时才给选中的那一行铺底色，使用鼠标时不显示。
    pub keyboard: bool,
    /// 选中的插件多选设置中键盘焦点所在选项的下标。
    pub(crate) check: usize,
    /// `check` 所属的一行。选中项经鼠标、搜索、通知或重新载入换到别的行时与选中项不同，
    /// `check` 随之作废。
    pub(crate) check_row: Option<Setting>,
    /// 正在编辑字体名或格式化命令时，对应的设置项和输入框的当前内容。
    pub editing: Option<(Setting, TextField)>,
    /// 开始编辑前的字体设置；按 `Esc` 或关闭浮层时退回该值。
    pub editing_original: Option<String>,
    /// 字体名无法识别等错误：出错的设置项和原因，原因用错误色写在该行输入框的左侧。
    ///
    /// 离开输入框后，输入退回原值，原因仍留在该行，换页、再次编辑或关闭浮层时清除。
    pub error: Option<(Setting, String)>,
    /// 分类列表的纵向滚动位置（逻辑像素）。
    pub nav_scroll: f32,
    /// 当前页内容的纵向滚动位置（逻辑像素），换页时回到顶部。
    pub scroll: f32,
    /// 插件分栏右侧详情区的纵向滚动位置与最大滚动量（逻辑像素）。
    pub(crate) plugin_detail_scroll: f32,
    pub(crate) plugin_detail_max_scroll: f32,
    /// 插件分栏切换时的整栏柔和淡入时钟（切插件或顶部分段标签时使用）。
    pub(crate) plugin_detail_fade: Option<super::animation::Clock>,
    /// 插件右侧详情区仅正文区域的柔和淡入时钟（切子标签或文档加载完成时使用，不重刷顶部标题栏）。
    pub(crate) plugin_body_fade: Option<super::animation::Clock>,
    /// 插件页顶部分段标签切换时的滑块过渡。
    pub(crate) plugin_tab_slide: Option<(winc_layout::PluginTab, super::animation::Clock)>,
    /// 插件页右侧详情子标签切换时的滑块过渡。
    pub(crate) plugin_subtab_slide: Option<(winc_layout::SettingsPart, super::animation::Clock)>,
    /// 插件说明和仓库说明按各自的固定来源缓存。
    pub(in crate::app) community_readme_cache:
        std::collections::HashMap<plugins::MarketDoc, CommunityInlineReadme>,
    /// 已安装插件右侧详情的本地 `OVERVIEW.md` / `README.md` 解析缓存（上限 16 条）。
    pub(crate) local_readme_cache:
        std::collections::HashMap<PathBuf, Option<Arc<winc_preview::markdown::Markdown>>>,
    /// 当前右侧详情区展示的 Markdown 单槽位预排版缓存（切插件或关设置时释放）。
    pub(crate) plugin_md_layout: Option<crate::view::CachedMdLayout>,
    /// 当前插件详情页对应的安装目录。
    pub(super) plugin_page: Option<PathBuf>,
    /// 进入搜索结果或插件详情页之前，已安装插件列表的滚动位置。
    pub(super) plugin_list_scroll: Option<f32>,
    /// 鼠标悬停的部件。
    pub hover: Option<SettingsPart>,
    /// 「系统集成」一组的状态（Windows），打开设置和切换开关时从注册表读出。
    pub(crate) integration: crate::shell_integration::Integration,
    /// 取值与默认不同的设置项：名称后面有「恢复默认」。打开设置和配置变化时重新算。
    pub changed: Vec<Setting>,
    /// 随状态列出的行。
    ///
    /// 格式化页的语言在打开设置后、后台第一次算出工具选择时按语言表的顺序排列，此后只会增加，
    /// 不会减少，已列出的语言也不换位置；Vim 的冲突键随 Vim 模式和键位表的变化重新算。
    pub listed: Listed,
    /// 格式化页每一行（格式化工具、修复工具）与语言服务器页每种语言一行上显示的内容。
    pub tool_rows: Vec<(Setting, FormatRow)>,
    /// 格式化页各行所用的工具选择，在后台计算。
    pub tool_plans: formatters::ToolPlans,
    /// 正在后台查询工具所在的系统中装了哪些工具，查完后重新计算各行。
    pub probing: bool,
    /// 分类栏顶部的搜索框：按设置项的名称和说明搜索，不为空白时正文换成搜索结果。
    pub search: TextField,
    /// 插件页的筛选框。
    pub(crate) plugin_query: TextField,
    /// 本窗口已经发出的社区插件请求数。
    pub(in crate::app) community_request: u64,
    /// 搜索开始前选中的设置项，以及搜索时自动选中的第一条结果：清空搜索框时仍选中后者（没有另选
    /// 结果）则回到前者。进入结果或换页后为 `None`。
    pub before_search: Option<(Setting, Setting)>,
    /// 「关于」页顶部的产品图标：渲染时的边长（物理像素）和 RGBA 像素；关闭浮层时释放。
    ///
    /// 渲染失败时像素为空，不再重试，图标不显示。
    pub logo: Option<(u32, Vec<u8>)>,
    /// 这次显示「关于」页是否已经播放过图标的动画；离开该页或重新打开设置后再播放一次。
    pub logo_played: bool,
    /// 快捷键页的搜索框：按命令名或按键搜索。
    pub keys_query: TextField,
    /// 是否正在录制按键：按下的键写入搜索框，不执行。
    pub recording: bool,
    /// 搜索框中的内容是否为录制的按键（按键搜索，而不是按名称搜索）。
    pub keys_recorded: bool,
    /// 「快捷键」页中正在修改的一行。
    pub(crate) key_edit: Option<shortcuts::KeyEdit>,
    /// 「快捷键」页中一行展开、收起的过渡：同时收起的另一行和时钟；展开的是 `key_edit` 的一行。
    pub key_slide: Option<(Option<winc_keymap::RowId>, super::animation::Clock)>,
    /// 从插件设置页跳到「快捷键」页时标出的一行，修改搜索、点击或修改快捷键后取消。
    pub key_spot: Option<winc_keymap::RowId>,
    /// 「导入…」菜单列出的来源，打开菜单时查找。
    pub(crate) import_sources: Vec<winc_keymap::import::Source>,
    /// 浮层正在出现（`true`）或消失（`false`）的动画：出现时遮罩淡入，卡片整张淡入、从 95%
    /// 放大到原大；消失时整张淡出、略微缩小。
    ///
    /// 消失期间 `open` 已经是 `false`，键盘和鼠标已经交回主界面，此时仍需绘制最后一帧。
    pub motion: Option<(bool, super::animation::Clock)>,
    /// 「颜色模式」换了以后，凸起的那一段从原来那一段（`ThemeChoice`）滑过去。
    pub mode_slide: Option<(ThemeChoice, super::animation::Clock)>,
    /// 刚切换的开关（`Setting`）：圆钮滑到另一侧，底色渐变到新状态的颜色。
    pub switch_slide: Option<(Setting, super::animation::Clock)>,
    /// 出现、消失动画用的快照，动画开头画一次存下来，动画结束就释放。
    pub cache: Option<DialogCache>,
    /// 设置页滚动或拖动期间保存的窗口画面（含遮罩），用于代替逐帧重绘浮层下方的界面。
    pub scroll_base: Option<cpui_render::Capture>,
    /// 最近一次滚动或拖动的时刻；两者都未进行时为 `None`。
    pub scrolled_at: Option<Instant>,
    /// 卡片相对窗口中央的偏移（逻辑像素），拖动标题行时改变；窗口存在期间保留，再次打开时
    /// 卡片仍在原处。
    pub offset: (f32, f32),
}

/// 市场右侧详情中内联 Markdown 文档的加载与解析状态。
#[derive(Debug, Clone)]
pub(crate) enum CommunityInlineReadme {
    Loading,
    Ready(Arc<winc_preview::markdown::Markdown>),
    Failed,
}

/// 设置浮层出现、消失的动画用的两张快照：动画开头画一次，途中每帧直接拿来用。
#[derive(Debug)]
pub struct DialogCache {
    /// 浮层底下的整个窗口（主界面，不含浮层）。
    pub base: cpui_render::Capture,
    /// 画好的卡片：原大、不透明，不含阴影。
    pub card: cpui_render::Capture,
}

/// 格式化页中一种语言的一行（格式化工具或修复工具），或语言服务器页中一种语言的一行：右侧显示
/// 工具，名称下方显示来源和提醒。
#[derive(Debug, Clone, PartialEq)]
pub struct FormatRow {
    /// 按钮上显示的文字：工具名（例如「Ruff」）；自己写的命令为「自定义」；
    /// 没有可用工具时为「未设置」。
    pub tool: String,
    /// 是否没有可用的工具（按钮上写「未设置」）：此时按钮文字画成淡色。
    pub unset: bool,
    /// 名称下方那一行：工具的确定方式（例如「自动 · 根据 pyproject.toml」），
    /// 指定了命令时为命令本身。
    pub detail: String,
    /// 自动选择会选中的工具（例如「Ruff（pyproject.toml）」），显示在菜单中「自动」之下；
    /// 选不出来时为 `None`。
    pub auto: Option<String>,
    /// 项目设置（`.winc/config.json`）中写的命令。
    ///
    /// 当前使用项目命令时为该命令，其余情况为 `None`。
    pub project: Option<String>,
    /// 「未安装」等提醒，接在 `detail` 之后。
    pub warning: Option<String>,
    /// 没装但知道安装方法的工具，菜单中有「安装方法…」。
    pub install: Vec<String>,
    /// 菜单最后一项：会用上工具或服务器的一行为「停用」，其余可去掉的行为「移除」。只有格式化
    /// 工具和语言服务器的行有这一项。
    pub removal: Option<crate::app::input::context_menu::MenuCommand>,
}

impl SettingsState {
    /// 返回 `task`（格式化或修复）那一组列出的语言。
    fn listed_of(&mut self, task: Task) -> &mut Vec<&'static str> {
        match task {
            Task::Format => &mut self.listed.format,
            Task::Fix => &mut self.listed.fix,
        }
    }

    /// 返回设置项 `setting`（`FormatCommand`、`FixCommand` 或 `LspCommand`）那一行上显示的内容。
    pub fn tool_row(&self, setting: Setting) -> Option<&FormatRow> {
        self.tool_rows
            .iter()
            .find(|(s, _)| *s == setting)
            .map(|(_, r)| r)
    }
}

/// 返回工具设置项对应的（任务种类，语言 ID）；不是工具设置项时返回 `None`。
fn tool_setting(setting: Setting) -> Option<(Task, &'static str)> {
    match setting {
        Setting::FormatCommand(id) => Some((Task::Format, id)),
        Setting::FixCommand(id) => Some((Task::Fix, id)),
        _ => None,
    }
}

/// 界面缩放的档位（百分比）：设置菜单中列出，快捷键依次经过。
///
/// 100% 附近每档 10%，便于微调；更大的倍数每档 25%，较少几次即可放大到上限。
pub(crate) const ZOOM_STEPS: [u16; 9] = [70, 80, 90, 100, 110, 125, 150, 175, 200];

impl App {
    /// 插件设置页当前是否有滑块或淡入过渡在进行。
    pub(in crate::app) fn plugin_settings_animating(&self) -> bool {
        self.settings.plugin_detail_fade.is_some()
            || self.settings.plugin_body_fade.is_some()
            || self.settings.plugin_tab_slide.is_some()
            || self.settings.plugin_subtab_slide.is_some()
    }

    /// 表单或插件设置页当前是否有旋转加载器或骨架脉冲。
    pub(in crate::app) fn plugin_settings_spinning(&self) -> bool {
        if self
            .overlays
            .form_dialog
            .as_ref()
            .is_some_and(|d| d.running.is_some())
        {
            return true;
        }
        let in_plugins = (self.settings.open || self.is_settings_window())
            && self.settings.selected.page() == SettingsPage::Plugins
            && self.settings.listed.plugin_page.is_none();
        if !in_plugins || self.settings.listed.plugin_tab != winc_layout::PluginTab::Marketplace {
            return false;
        }
        if self.community_loading() || self.downloading_registry_plugin().is_some() {
            return true;
        }
        matches!(
            self.market_readme(self.settings.listed.selected_community),
            Some(CommunityInlineReadme::Loading)
        )
    }

    /// 独立设置不绘制编辑器的通知栈，失败时用窗口内提示框说明原因。
    pub(crate) fn show_settings_error(&mut self, message: &str) {
        use crate::app::lifecycle::alert::AlertButton;
        self.show_in_app_alert(
            message,
            "",
            vec![AlertButton::cancel(t!("common-close"))],
            None,
            false,
            |_, _| None,
        );
    }

    /// 在独立设置窗口中把 `request` 交给最近活跃的主编辑窗口，设置窗口保持打开。
    pub(in crate::app) fn hand_to_editor(&self, request: crate::winc::EditorRequest) {
        self.link
            .shared
            .request(crate::winc::Request::InEditor(request));
    }

    /// 执行独立设置窗口交来的 `request`，本窗口是接收它的主编辑窗口。
    pub(crate) fn run_editor_request(&mut self, request: crate::winc::EditorRequest) {
        use crate::winc::EditorRequest as Request;
        match request {
            Request::OpenFile(path) => self.open_path(&path),
            Request::OpenProjectConfig => self.open_project_config(),
            Request::PluginDoc(folder, kind) => self.open_plugin_doc(&folder, kind),
            Request::Output(title, text) => self.show_output_tab(&title, &text),
            Request::PluginLog(plugin, text) => self.show_plugin_log_text(&plugin, &text),
            Request::ShowPluginLog(plugin, fallback) => {
                if let Some(text) = self.plugin_runtime.command_runs.logs.text(&plugin) {
                    self.show_plugin_log_text(&plugin, &text);
                } else if let Some(text) = fallback {
                    self.show_plugin_log_text(&plugin, &text);
                } else {
                    self.show_plugin_log(&plugin);
                }
            }
            Request::ReleaseNotes => self.open_release_notes(crate::release_notes::Scope::All),
            Request::CommunityReadme(doc) => self.open_community_readme_of(doc),
            Request::Changelog(title, text) => self.show_changelog_tab(&title, text),
            Request::RunPluginCommand(id) => self.run_plugin_command_by_id(&id),
        }
    }

    /// 从设置里打开一个可编辑文件：独立设置窗口路由到最近活跃的主编辑窗口，浮层模式关闭设置并在当前窗口打开。
    pub(in crate::app) fn open_from_settings(&mut self, path: PathBuf) {
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::OpenFile(path));
        } else {
            self.close_settings();
            self.open_path(&path);
        }
    }

    /// 打开全局配置文件（`config.json`）；文件尚未创建时先写入当前配置。
    pub(in crate::app) fn open_global_config(&mut self) {
        let Some(path) = self.store.config_path.clone() else {
            return;
        };
        if !winc_backend::fs::exists(&path) {
            self.save_config();
        }
        self.open_from_settings(path);
    }

    /// 打开或新建当前项目的 `.winc/config.json`（多根目录时取主目录）。
    ///
    /// 独立设置窗口将请求交由最近活跃的主编辑窗口处理；远端项目在后台线程准备文件，避免阻塞
    /// 界面线程。
    pub(in crate::app) fn open_project_config(&mut self) {
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::OpenProjectConfig);
            return;
        }
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            self.flash(t!("settings-open-project-config-no-folder"));
            return;
        };
        self.close_settings();
        let path = winc_config::project_config_path(&root);
        if winc_backend::is_remote(&path) {
            if let Some(at) = winc_backend::locate(&path)
                && !winc_backend::remote::is_connected(&at.target)
            {
                self.notify(
                    NoticeKind::Error,
                    t!("workspace-remote-lost", host = at.target.display_name()),
                );
                return;
            }
            if let Some(proxy) = self.link.proxy.clone() {
                let _ = std::thread::Builder::new()
                    .name("winc-project-config".into())
                    .spawn(move || {
                        let result = prepare_project_config(&path).map_err(|e| e.to_string());
                        let _ = proxy
                            .send_event(crate::app::UserEvent::ProjectConfigReady(path, result));
                    });
                return;
            }
        }
        let result = prepare_project_config(&path).map_err(|e| e.to_string());
        self.project_config_ready(path, result);
    }

    /// 项目配置文件准备完成后在编辑器中打开；新建的 `{}` 文件把光标放在两个括号之间。
    pub(in crate::app) fn project_config_ready(
        &mut self,
        path: PathBuf,
        result: Result<bool, String>,
    ) {
        match result {
            Ok(created) => {
                self.open_path_then(&path, move |app| {
                    if created {
                        app.jump_to(0, 1, 0);
                    }
                });
            }
            Err(error) => {
                self.notify(
                    NoticeKind::Error,
                    t!("settings-open-project-config-failed", error = error),
                );
            }
        }
    }

    /// 同步设置页依赖运行态的动态列表（如已信任 Git 仓库），并使设置布局缓存失效。
    pub(in crate::app) fn sync_settings_listed(&mut self) {
        self.settings.listed.git_trusted_repos = self
            .state
            .trusted_repos()
            .iter()
            .map(|(path, _)| {
                (
                    winc_editor::display_name(path).into_owned(),
                    path.display().to_string(),
                )
            })
            .collect();
        self.settings.cache = None;
    }

    /// 打开设置；窗口模式下请求打开或聚焦全局单例的独立「设置」窗口，无头测试下在当前窗口内打开浮层。
    pub(crate) fn open_settings(&mut self) {
        self.open_settings_target(crate::winc::SettingsTarget::Default);
    }

    /// 打开设置并定位到 `target`；窗口模式下路由到全局单例独立设置窗口，无头测试下在当前窗口打开。
    pub(crate) fn open_settings_target(&mut self, target: crate::winc::SettingsTarget) {
        if !self.is_settings_window() && self.window.handle.is_some() {
            self.link
                .shared
                .request(crate::winc::Request::OpenSettings(target));
            return;
        }
        self.open_settings_local(target);
    }

    pub(crate) fn set_lsp_settings_context(
        &mut self,
        context: Option<(crate::winc::WindowKey, PathBuf)>,
    ) {
        if self.settings.lsp_context != context {
            self.settings_cancel_field();
            self.settings.lsp_context = context;
            self.settings.cache = None;
            self.settings.error = None;
            self.refresh_host_rows();
            if self.settings.open {
                self.format.formatter.forget_tools();
                self.settings.listed.format.clear();
                self.settings.listed.fix.clear();
                self.settings.tool_plans.restart(self.format_dir());
                self.refresh_format_rows(true);
            }
            self.reset_lsp_settings();
        }
    }

    /// 在本窗口内打开设置（若已打开则直接定位）并切换到 `target` 指定的分类页、设置项或插件页。
    pub(crate) fn open_settings_local(&mut self, target: crate::winc::SettingsTarget) {
        let fresh = !self.settings.open;
        self.open_settings_now();
        match target {
            crate::winc::SettingsTarget::Default if fresh => {
                self.restore_settings_view();
            }
            crate::winc::SettingsTarget::Default => {}
            crate::winc::SettingsTarget::Page(page) => {
                self.settings_show_page(page);
            }
            crate::winc::SettingsTarget::Setting(setting) => {
                self.settings_show_page(setting.page());
                self.settings.selected = setting;
                self.settings.keyboard = true;
                self.settings_scroll_into_view();
            }
            crate::winc::SettingsTarget::Plugin(index) => {
                self.open_plugin_settings_local(index);
            }
            crate::winc::SettingsTarget::Marketplace(query) => {
                self.settings_show_page(SettingsPage::Plugins);
                self.search_community_plugins(&query);
            }
            crate::winc::SettingsTarget::Shortcut(row) => {
                self.settings_show_page(SettingsPage::Keys);
                self.set_recording(false);
                self.settings.keys_query.set_text("");
                self.settings.keys_recorded = false;
                self.settings.scroll = 0.0;
                self.start_key_edit(row, true);
            }
        }
        self.request_redraw();
    }

    /// 在当前窗口中初始化并打开设置。
    fn open_settings_now(&mut self) {
        if self.settings.open {
            return;
        }

        // 先关闭其他浮层和菜单：设置浮层位于最上层，不与它们同时显示。
        if self.overlays.picker.open {
            self.close_picker();
        }
        self.close_form_dialog();
        self.finish_name_input();

        self.settings.open = true;
        self.sync_settings_listed();
        self.settings.custom_commit_prompt = !matches!(self.read_commit_prompt(), Ok(None));
        self.settings.motion = if self.is_settings_window() {
            None
        } else {
            self.clock(super::animation::DIALOG_IN)
                .map(|clock| (true, clock))
        };
        self.settings.cache = None;
        self.settings.nav_scroll = 0.0;
        self.settings.scroll = 0.0;
        self.settings.plugin_page = None;
        self.settings.plugin_list_scroll = None;
        self.settings.selected = Setting::default();
        self.settings.logo_played = false;
        self.settings.search.set_text("");
        self.settings.plugin_query.set_text("");
        self.settings.keys_query.set_text("");
        self.settings.keys_recorded = false;
        self.settings.before_search = None;
        self.settings.error = self.broken_font(self.settings.selected.page());
        self.settings.keyboard = false;
        self.settings.hover = None;
        self.settings.listed = Listed::default();
        if self.plugins.is_some() {
            self.refresh_plugin_details();
        }
        if self.plugins_enabled() {
            self.refresh_community_view();
        }
        self.refresh_debug_rows();
        self.refresh_vim_key_rows();
        self.refresh_ai_header_rows();
        self.refresh_host_rows();
        // 每次打开设置重新检查项目中的文件和工具的安装情况，新增的配置、新安装的工具随之列出。
        self.format.formatter.forget_tools();
        self.settings.tool_plans.restart(self.format_dir());
        self.refresh_format_rows(true);
        self.reset_lsp_settings();
        self.settings.integration = crate::shell_integration::read();
        self.refresh_changed_settings();
        // 列出字体要读取字体文件，先在后台读好，打开字体菜单时不必等待；「默认 Shell」菜单中的
        // shell 同样在后台检测。
        std::thread::spawn(cpui_render::installed_fonts);
        self.detect_terminal_shells();
        // 能否找到工具取决于用户 shell 中的 `PATH`，因此在后台获取该环境，取到之后再补上提醒。
        if let Some(proxy) = self.link.proxy.clone() {
            self.format.formatter.prepare(move || {
                let _ = proxy.send_event(UserEvent::FormatterReady);
            });
        }
        self.set_focus(Focus::Settings);
        self.set_hover(Hover::None);
        self.request_redraw();
    }

    /// 关闭设置浮层。
    ///
    /// 正在编辑的字体名按 `Esc` 处理：没有按回车确认就不生效。
    pub(crate) fn close_settings(&mut self) {
        if !self.settings.open {
            return;
        }

        self.remember_settings_view();
        self.settings_cancel_field();
        self.cancel_key_edit();
        if self.settings_dragging() {
            self.pointer.drag = Drag::None;
        }
        self.settings.plugin_md_layout = None;
        if self.is_settings_window() {
            self.set_recording(false);
            self.ime.field_preedit.clear();
            self.remember_window();
            self.hide_window();
            return;
        }
        self.settings.open = false;
        if std::mem::take(&mut self.settings.new_terminal_hint) {
            let message = t!("terminal-git-editor-new-only");
            self.notify_with(NoticeKind::Info, message, NoticeAction::NewTerminal);
        }
        self.pointer.settings_plugin_pressed = None;
        self.settings.theme_preview = None;
        self.settings.replace_theme = None;
        self.settings.theme_sources.clear();
        self.settings.theme_read = None;
        self.settings.listed.theme_import = None;
        if matches!(
            self.settings.selected,
            Setting::ThemePreview
                | Setting::SaveTheme
                | Setting::ReplaceTheme
                | Setting::CancelTheme
        ) {
            self.settings.selected = Setting::ImportTheme;
        }
        self.settings.motion = self
            .clock(super::animation::DIALOG_OUT)
            .map(|clock| (false, clock));
        self.settings.cache = None;
        self.settings.scroll_base = None;
        self.settings.scrolled_at = None;
        self.settings.mode_slide = None;
        self.settings.switch_slide = None;
        self.settings.error = None;
        self.settings.hover = None;
        self.settings.logo = None;
        self.ime.field_preedit.clear();

        self.set_recording(false);
        if matches!(
            self.focus,
            Focus::Settings
                | Focus::Setting
                | Focus::KeySearch
                | Focus::SettingsSearch
                | Focus::PluginSearch
        ) {
            self.set_focus(Focus::Editor);
        }

        self.request_redraw();
    }

    /// 返回当前设置界面应当记住的分类页与滚动位置：不记录搜索词、插件详情页或快捷键搜索等临时状态。
    pub(crate) fn settings_view_snapshot(&self) -> winc_config::SettingsView {
        let nav_scroll = self.settings.nav_scroll.max(0.0);
        if self.settings_searching() {
            let page = self
                .settings
                .before_search
                .map_or(SettingsPage::General, |(before, _)| before.page());
            return winc_config::SettingsView {
                page: page.key().to_owned(),
                scroll: 0.0,
                nav_scroll,
            };
        }
        if self.settings.plugin_page.is_some() {
            return winc_config::SettingsView {
                page: SettingsPage::Plugins.key().to_owned(),
                scroll: self.settings.plugin_list_scroll.unwrap_or(0.0).max(0.0),
                nav_scroll,
            };
        }
        let page = self.settings.selected.page();
        let keys_filtering =
            page == SettingsPage::Keys && !self.settings.keys_query.text().trim().is_empty();
        let scroll = if keys_filtering {
            0.0
        } else {
            self.settings.scroll.max(0.0)
        };
        winc_config::SettingsView {
            page: page.key().to_owned(),
            scroll,
            nav_scroll,
        }
    }

    /// 记住当前设置的分类页与滚动位置并写入状态文件。
    fn remember_settings_view(&mut self) {
        let view = self.settings_view_snapshot();
        self.update_state(move |state| {
            state.settings_view = Some(view);
        });
    }

    /// 普通打开设置时恢复上次关闭前停留的分类页与滚动位置；若该分类因模块关闭已不可见则保持通用页。
    fn restore_settings_view(&mut self) {
        let Some(view) = self.state.settings_view.clone() else {
            return;
        };
        let Some(page) = SettingsPage::from_key(&view.page) else {
            return;
        };
        if !SettingsPage::listed(self.settings_modules()).any(|listed| listed == page) {
            return;
        }
        self.settings_show_page(page);
        self.settings.nav_scroll = view.nav_scroll.max(0.0);
        self.settings.scroll = view.scroll.max(0.0);
        self.settings_nav_into_view();
    }

    /// 返回设置浮层中窗口坐标 (`x`, `y`) 处的部件。
    ///
    /// 先判断上一帧绘制出的「安装方法…」和「恢复默认」，再判断布局中的部件。滚动到标题之下而
    /// 不可见的链接不可点击。
    pub(super) fn settings_part_at(&self, x: f32, y: f32) -> Option<SettingsPart> {
        let layout = self.settings_layout();
        if layout.page == SettingsPage::Keys
            && !layout.searching
            && let Some(part) = self.keys_part_at(&layout, x, y)
        {
            return Some(part);
        }
        if self.plugins_enabled() && layout.body.contains(x, y) {
            if let Some(split) = &layout.plugin_split
                && split.selected.is_some()
                && split.detail.contains(x, y)
                && !split.detail_body().contains(x, y)
            {
                return winc_layout::hit(&split.detail_actions, x, y);
            }
            let part = self.plugin_settings_part_at(&layout, x, y);
            if part.is_some()
                || layout
                    .plugin_split
                    .as_ref()
                    .is_some_and(|split| split.tab_bar.contains(x, y))
            {
                return part;
            }
        }
        let link = self
            .hits
            .install_links
            .iter()
            .find(|(_, r)| r.contains(x, y) && layout.body.contains(x, y));
        if let Some(&(setting, _)) = link {
            return Some(SettingsPart::Install(setting));
        }
        let reset = (self.hits.reset_links.iter())
            .find(|(_, r)| r.contains(x, y) && layout.body.contains(x, y));
        if let Some(&(setting, _)) = reset
            && layout.row(setting).is_some()
            && !(layout.searching && matches!(setting, Setting::PluginValue(..)))
        {
            return Some(SettingsPart::Reset(setting));
        }
        match layout.part_at(x, y, &self.appearance.themes)? {
            // 版本号和链接只有文字那一块可点，与悬停底色一致。
            part @ (SettingsPart::Copy(setting) | SettingsPart::Link(setting)) => {
                let area = self.settings_value_area(&layout, setting)?;
                area.contains(x, y).then_some(part)
            }
            SettingsPart::WincSite => {
                let area = self.settings_tagline_area(&layout)?;
                area.contains(x, y).then_some(SettingsPart::WincSite)
            }
            // 不支持应用内更新时不显示「检查更新」按钮，社区列表加载中禁用刷新按钮。
            SettingsPart::Action(Setting::Updates) if !self.updates_supported() => None,
            SettingsPart::Action(Setting::CommunityRefresh) if self.community_loading() => None,
            SettingsPart::Switch(Setting::Plugin(index) | Setting::PluginHeader(index))
                if !self.plugin_has_switch(index) =>
            {
                None
            }
            SettingsPart::Field(
                setting @ (Setting::PluginValue(..) | Setting::GithubToken | Setting::AiApiKey),
            )
            | SettingsPart::Action(setting @ Setting::PluginValue(..))
            | SettingsPart::Switch(setting @ Setting::PluginValue(..))
            | SettingsPart::Browse(setting @ Setting::PluginValue(..))
                if !self.setting_editable(setting) =>
            {
                None
            }
            SettingsPart::Action(
                Setting::PluginsEmpty | Setting::CommunityStatus | Setting::PluginDetails(_),
            ) => None,
            part => Some(part),
        }
    }

    /// 返回「关于」页中版本号或链接 `setting` 实际占的区域（悬停底色和点击范围）；不在布局
    /// `layout` 中时返回 `None`。
    pub(in crate::app) fn settings_value_area(
        &self,
        layout: &SettingsLayout,
        setting: Setting,
    ) -> Option<Rect> {
        let row = layout.row(setting)?;
        let measure = |text: &str| {
            (self.frame.renderer.as_ref()).map_or(0.0, |r| {
                r.font_system().measure(Font::ui(self.fonts.ui), text)
            })
        };
        Some(if setting == Setting::Version {
            let text_w = measure(&winc_layout::version_line());
            winc_layout::ProductParts::new(row.row).version_area(text_w)
        } else {
            let text = winc_layout::about_value(setting).unwrap_or_default();
            let content = measure(&text) + winc_layout::LINK_ICON_W;
            winc_layout::value_area(row.control, content)
        })
    }

    /// 返回「关于」页「基于 Winc」链接实际占的区域（悬停底色和点击范围）；不在布局中时返回
    /// `None`。
    pub(in crate::app) fn settings_tagline_area(&self, layout: &SettingsLayout) -> Option<Rect> {
        let row = layout.row(Setting::Version)?;
        let measure = |text: &str| {
            (self.frame.renderer.as_ref()).map_or(0.0, |r| {
                r.font_system().measure(Font::ui(self.fonts.ui_small), text)
            })
        };
        let content = measure(crate::layout::tagline()) + crate::layout::LINK_ICON_W;
        Some(crate::layout::ProductParts::new(row.row).tagline_area(content))
    }

    /// 返回设置浮层当前帧的几何布局，绘制、悬停和点击共用同一份。
    ///
    /// 说明和按钮标签用渲染器量宽度；绘制期间渲染器不在 `App` 中，绘制时改用
    /// [`Self::settings_layout_with`]，以同一份字形缓存量出相同的结果。
    pub(crate) fn settings_layout(&self) -> SettingsLayout {
        let renderer = self.frame.renderer.as_ref();
        self.settings_layout_with(&mut |text, kind| {
            let font = self.settings_font(kind);
            renderer.map_or(0.0, |r| r.font_system().measure(font, text))
        })
    }

    /// 设置浮层中 `kind` 这类文字所用的字体。
    pub(crate) fn settings_font(&self, kind: SettingsText) -> Font {
        Font::ui(match kind {
            SettingsText::Description => self.fonts.ui_small,
            SettingsText::Label => self.fonts.ui,
        })
    }

    /// 同 [`Self::settings_layout`]，文字的宽度由 `measure` 给出。
    pub(crate) fn settings_layout_with(
        &self,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> SettingsLayout {
        let view = SettingsView {
            page: self.settings.selected.page(),
            query: self.settings.search.text(),
            listed: &self.settings.listed,
            terminal: self
                .motion
                .module_fx
                .terminal
                .share(self.terminal_enabled()),
            git: self.motion.module_fx.git.share(self.git_enabled()),
            remote: self.motion.module_fx.remote.share(self.remote_enabled()),
            plugins: self.plugins_enabled(),
            lsp: self.settings_modules().lsp,
            debug: self.settings_modules().debug,
            editing: self.settings.editing.as_ref().map(|(s, _)| *s),
            nav_scroll: self.settings.nav_scroll,
            scroll: self.settings.scroll,
            detail_scroll: self.settings.plugin_detail_scroll,
            offset: self.settings.offset,
            standalone: self.is_settings_window(),
            controls: self.layout.controls,
            nav_top: if !self.is_settings_window() || self.window.fullscreen {
                0.0
            } else if self.layout.controls_left.w > 0.0 {
                winc_theme::SETTINGS_HEADER
            } else if cfg!(target_os = "macos") {
                winc_theme::SETTINGS_STANDALONE_HEADER
            } else {
                0.0
            },
        };
        SettingsLayout::compute(
            self.layout.window,
            self.window.controls && !self.window.fullscreen && self.window.buttons.close_on_left(),
            &view,
            &self.appearance.themes,
            measure,
        )
    }

    /// 是否在显示搜索结果：分类栏顶部的搜索框不为空白。
    pub(crate) fn settings_searching(&self) -> bool {
        !self.settings.search.text().trim().is_empty()
    }

    /// 各可选模块是否开启，决定设置中列出哪些页。
    pub(crate) fn settings_modules(&self) -> winc_layout::Modules {
        winc_layout::Modules {
            git: self.git_enabled(),
            terminal: self.terminal_enabled(),
            remote: self.remote_enabled(),
            plugins: self.plugins_enabled(),
            lsp: self
                .contributions()
                .is_some_and(|active| active.has_servers()),
            debug: !self.settings.listed.debug_adapters.is_empty(),
        }
    }

    /// 返回键盘上下移动经过的设置项：搜索时为搜索结果，否则为各页的全部设置项。
    fn settings_items(&self) -> Vec<Setting> {
        let (listed, modules) = (&self.settings.listed, self.settings_modules());
        if self.settings_searching() {
            Setting::found(self.settings.search.text(), listed, modules)
        } else if let Some(plugin) = listed.plugin_page {
            self.plugin_page_items(plugin)
        } else {
            Setting::all(listed, modules)
                .into_iter()
                .flat_map(|setting| {
                    let actions = match setting {
                        Setting::Plugin(index) => Some(Setting::PluginActions(index)),
                        _ => None,
                    };
                    (setting == Setting::InstallPlugin)
                        .then_some(Setting::PluginSearch)
                        .into_iter()
                        .chain(std::iter::once(setting))
                        .chain(actions)
                })
                .filter(|setting| {
                    !matches!(setting, Setting::PluginsEmpty | Setting::CommunityStatus)
                })
                .collect()
        }
    }

    pub(super) fn plugin_search_changed(&mut self) {
        self.settings.listed.plugin_filter =
            self.settings.plugin_query.text().trim().to_lowercase();
        self.plugin_list_filtered(Setting::PluginSearch);
    }

    /// 插件列表只显示分类为 `category` 的插件，`None` 时显示全部分类。
    pub(super) fn set_plugin_category(&mut self, category: Option<winc_config::plugin::Category>) {
        self.settings.listed.plugin_category = category;
        self.plugin_list_filtered(Setting::PluginCategory);
    }

    /// 搜索词或分类变化后重新筛选插件列表，回到顶部并选中 `selected`。
    fn plugin_list_filtered(&mut self, selected: Setting) {
        let listed = &mut self.settings.listed;
        listed.sort_installed();
        listed.refresh_plugin_filter();
        if listed.plugin_tab == winc_layout::PluginTab::Marketplace {
            self.ensure_market_detail();
        }
        self.settings.selected = selected;
        self.settings.scroll = 0.0;
        self.settings.hover = None;
        self.settings.cache = None;
        self.settings.scroll_base = None;
        self.request_redraw();
    }

    /// 把焦点移到分类栏顶部的搜索框，全选其中的文字。
    pub(super) fn focus_settings_search(&mut self) {
        self.settings_leave_field();
        self.set_recording(false);
        self.settings.search.select_all();
        self.set_focus(Focus::SettingsSearch);
        self.reset_blink();
        self.request_redraw();
    }

    /// 搜索框的内容变化后：结果从顶部显示，选中第一条结果；清空后回到搜索之前选中的项。
    pub(in crate::app) fn settings_search_changed(&mut self) {
        if self.settings_searching()
            && self.settings.selected.page() == SettingsPage::Plugins
            && self.settings.plugin_page.is_none()
        {
            self.settings
                .plugin_list_scroll
                .get_or_insert(self.settings.scroll);
        }
        self.settings.scroll = 0.0;
        self.settings.keyboard = false;
        if self.settings_searching() {
            if let Some(&first) = self.settings_items().first() {
                let before = (self.settings.before_search).map_or(self.settings.selected, |b| b.0);
                self.settings.selected = first;
                self.settings.before_search = Some((before, first));
            }
            self.look_up_found_secrets();
        } else if let Some((before, first)) = self.settings.before_search.take()
            && self.settings.selected == first
        {
            self.settings.selected = before;
            self.settle_settings_selection();
        }
        if !self.settings_searching() {
            if let Some(index) = self.settings.listed.plugin_page {
                if self.settings.selected.page() != SettingsPage::Plugins {
                    self.settings.selected = Setting::PluginHeader(index);
                }
            } else {
                let saved = self.settings.plugin_list_scroll.take();
                if self.settings.selected.page() == SettingsPage::Plugins {
                    self.settings.scroll = saved.unwrap_or(0.0);
                }
            }
        }
        self.request_redraw();
    }

    /// 搜索结果中有系统凭据存储中的密钥时，查找它们是否已保存：结果不属于当前页时，打开页面时
    /// 的查找没有覆盖到。
    fn look_up_found_secrets(&mut self) {
        let items = self.settings_items();
        for secret in AppSecret::ALL {
            if items.contains(&secret.setting()) {
                self.look_up_app_secret(secret);
            }
        }
    }

    /// 从搜索框进入结果列表：键盘焦点回到浮层，选中第一条结果；没有结果时不处理。搜索框为空时
    /// 回到当前页。
    pub(super) fn settings_enter_results(&mut self) {
        if !self.settings_searching() {
            if self.settings.plugin_page.is_some() {
                self.set_focus(Focus::Settings);
                self.request_redraw();
            } else {
                self.settings_show_page(self.settings.selected.page());
            }
            self.settings.keyboard = true;
            return;
        }
        let Some(&first) = self.settings_items().first() else {
            return;
        };
        self.settings.before_search = None;
        self.settings.selected = first;
        self.settings.keyboard = true;
        self.set_focus(Focus::Settings);
        self.settings_scroll_into_view();
        self.request_redraw();
    }

    /// 切换到 `page`，并选中该页的第一项。
    ///
    /// 正在编辑时先离开输入框（见 [`App::settings_leave_field`]）。进入快捷键页时，光标直接
    /// 位于搜索框中。
    pub(super) fn settings_show_page(&mut self, page: SettingsPage) {
        // 未列出的页（模块关闭后正在淡出的那一项）不切换过去。
        if !SettingsPage::listed(self.settings_modules()).any(|listed| listed == page) {
            return;
        }
        self.settings_leave_field();
        self.close_plugin_settings();
        self.settings.plugin_list_scroll = None;
        self.settings.before_search = None;
        self.settings.key_spot = None;
        // 换页即离开搜索结果；选中的结果在该页时仍选中它。
        if self.settings_searching() {
            self.settings.search.set_text("");
            self.settings.scroll = 0.0;
        }
        if self.settings.selected.page() != page {
            self.settings.selected = page.first(&self.settings.listed);
            self.settings.scroll = 0.0;
            self.settings.error = self.broken_font(page);
        }
        self.set_recording(false);
        let focus = if page == SettingsPage::Keys {
            Focus::KeySearch
        } else {
            Focus::Settings
        };
        self.set_focus(focus);
        self.settings_nav_into_view();
        self.reset_blink();
        self.request_redraw();
        if page == SettingsPage::Plugins {
            self.settings.listed.sort_installed();
            self.settings.listed.refresh_plugin_filter();
            self.community_page_opened();
            self.plugin_updates_page_opened();
            self.look_up_app_secret(AppSecret::GithubToken);
        }
        if page == SettingsPage::LanguageServices {
            self.look_up_listed_plugin_secrets();
        }
        if page == SettingsPage::Git && self.settings.listed.ai_commit_enabled {
            self.look_up_app_secret(AppSecret::AiApiKey);
        }
    }

    /// 返回快捷键页当前帧的几何布局，内容按搜索框中的文字筛选。
    pub(crate) fn keys_layout(&self) -> KeysLayout {
        let open = self.settings.key_edit.as_ref().map(|edit| edit.row);
        let (closing, t) = match self.settings.key_slide {
            Some((closing, clock)) => (closing, clock.progress()),
            None => (None, 1.0),
        };
        self.keys_layout_with(KeyRows { open, closing, t })
    }

    /// 返回快捷键页各行高度按 `rows` 计算时的几何布局。
    pub(crate) fn keys_layout_with(&self, rows: KeyRows) -> KeysLayout {
        let query = self.settings.keys_query.text();
        let recorded = self.settings.keys_recorded;
        let keep =
            |row: &winc_keymap::Row| winc_keymap::row_matches(row, query, Os::CURRENT, recorded);
        let settings = self.settings_layout();
        let scroll = self.settings.scroll;
        let source = (winc_keymap::current_rows(), self.plugin_key_rows().page);
        let layout = KeysLayout::compute(&settings, source.clone(), keep, rows, scroll);
        // 收起一行后列表变短，滚动量超出范围时内容贴住底部。
        let max = layout.max_scroll();
        if scroll <= max {
            return layout;
        }
        KeysLayout::compute(&settings, source, keep, rows, max)
    }

    /// 录制按键时处理一次按键 `stroke`：写入搜索框。
    ///
    /// 最多记录两个按键（两步组合键），第三个按键重新开始记录。
    pub(super) fn record_stroke(&mut self, stroke: Stroke) {
        let label = stroke.label(Os::CURRENT);
        let field = &mut self.settings.keys_query;
        let text = if self.settings.keys_recorded && field.text().split(' ').count() == 1 {
            format!("{} {label}", field.text())
        } else {
            label
        };
        field.set_text(&text);
        field.set_caret(text.len(), false);
        self.settings.keys_recorded = true;
        self.settings.scroll = 0.0;
        self.request_redraw();
    }

    /// 开始（`on` 为 `true`）或停止录制按键。
    ///
    /// macOS 上菜单栏中带快捷键的菜单项（「设置…」的 ⌘,、「退出」的 ⌘Q 等）先于窗口收到按键；
    /// 录制期间暂停这些快捷键，按键仍然送到窗口、写进搜索框。
    pub(in crate::app) fn set_recording(&mut self, on: bool) {
        if self.settings.recording == on {
            return;
        }
        self.settings.recording = on;
        // 没有窗口（测试中）时没有菜单栏，也不在主线程上。
        #[cfg(target_os = "macos")]
        if self.window.handle.is_some() {
            crate::macos::suspend_menu_shortcuts(on);
        }
    }

    /// 开始或停止录制按键；开始时清空搜索框。
    pub(super) fn toggle_recording(&mut self) {
        self.set_recording(!self.settings.recording);
        if self.settings.recording {
            self.settings.keys_query.set_text("");
            self.settings.keys_recorded = false;
            self.settings.scroll = 0.0;
        }
        self.set_focus(Focus::KeySearch);
        self.reset_blink();
        self.request_redraw();
    }

    /// 上下移动选中项，`down` 为 `true` 时向下；到达首尾后停止。
    ///
    /// 正在编辑时先离开输入框（见 [`App::settings_leave_field`]）。
    pub(super) fn settings_move(&mut self, down: bool) {
        self.settings_leave_field();
        if self.settings_move_check(down) {
            return;
        }

        let all = self.settings_items();
        if all.is_empty() {
            return;
        }
        let next = match all
            .iter()
            .position(|&setting| setting == self.settings.selected)
        {
            Some(position) if down => (position + 1).min(all.len() - 1),
            Some(position) => position.saturating_sub(1),
            None if self.settings.selected.page() == SettingsPage::Plugins => all
                .iter()
                .position(|setting| setting.page() == SettingsPage::Plugins)
                .unwrap_or(0),
            None => usize::from(down && all.len() > 1),
        };

        self.settings.keyboard = true;
        // 搜索结果在同一列中，跨页移动不回到顶部。
        if all[next].page() != self.settings.selected.page() && !self.settings_searching() {
            self.settings.scroll = 0.0;
            self.settings.error = self.broken_font(all[next].page());
        }
        self.settings.selected = all[next];
        self.settings_enter_checks(down);
        self.set_recording(false);
        self.set_focus(match all[next] {
            Setting::KeySearch => Focus::KeySearch,
            Setting::PluginSearch => Focus::PluginSearch,
            _ => Focus::Settings,
        });
        if !self.settings_searching() && all[next].page() == SettingsPage::Plugins {
            self.community_page_opened();
        }
        self.settings_nav_into_view();
        self.settings_scroll_into_view();
        self.request_redraw();
    }

    /// 打开设置，切到 `setting` 所在的页，选中并滚动到这一项；选中的一行铺上底色，便于找到。
    pub(in crate::app) fn show_setting(&mut self, setting: Setting) {
        self.open_settings_target(crate::winc::SettingsTarget::Setting(setting));
    }

    /// 滚动设置页，使选中的设置项进入可见范围。
    pub(in crate::app) fn settings_scroll_into_view(&mut self) {
        let layout = self.settings_layout();
        let selected = self.settings.selected;
        if selected == Setting::PluginBreadcrumb {
            self.settings.scroll = 0.0;
            return;
        }
        // 标题行中的搜索框和「添加插件」不随正文滚动。
        if matches!(selected, Setting::PluginSearch | Setting::InstallPlugin) {
            return;
        }
        let row_setting = match selected {
            Setting::PluginActions(index) if self.settings.listed.plugin_page.is_some() => {
                Setting::PluginHeader(index)
            }
            Setting::PluginActions(index) => Setting::Plugin(index),
            Setting::PluginReset(plugin, index, kind) => {
                Setting::PluginValue(plugin, index, kind, SettingsPage::Plugins)
            }
            _ => selected,
        };
        let Some(row) = layout.row(row_setting) else {
            return;
        };
        let rect = if row.setting.control() == SettingControl::ThemeList {
            let dark = row.setting == Setting::DarkTheme;
            theme_tile(row.control, self.theme_slot(dark))
        } else {
            row.row
        };

        // 行的位置已减去滚动量，先换算回内容坐标再比较；上方多露出 `SETTINGS_GROUP_GAP`，
        // 使分组的上沿可见。
        let top = rect.y - layout.body.y + self.settings.scroll - SETTINGS_GROUP_GAP;
        let bottom = rect.bottom() - layout.body.y + self.settings.scroll;

        let scroll = scroll_to_show(self.settings.scroll, top, bottom, layout.body.h);
        self.settings.scroll = scroll.clamp(0.0, layout.max_scroll());
    }

    /// 把当前页在分类列表中的一项滚到可见范围内：从其他地方切换过来的页（如打开快捷键页）、
    /// 用键盘移到的下一页在列表下方时，也能看到它被选中。
    pub(crate) fn settings_nav_into_view(&mut self) {
        let layout = self.settings_layout();
        if layout.nav_body.h <= 0.0 {
            return;
        }
        let page = self.settings.selected.page();
        let Some(&(_, row)) = layout.pages.iter().find(|(p, _)| *p == page) else {
            return;
        };
        // 行的位置已减去滚动量，先换算回内容坐标再比较。
        let list = layout.nav_body;
        let top = row.y - list.y + layout.nav_scroll;
        let bottom = row.bottom() - list.y + layout.nav_scroll;
        let scroll = scroll_to_show(layout.nav_scroll, top, bottom, list.h);
        self.settings.nav_scroll = scroll.clamp(0.0, layout.nav_max_scroll);
    }

    /// 按滚轮增量 `dy`（逻辑像素）滚动分类列表，滚动位置限制在有效范围内；列表移动后鼠标下方
    /// 的分类随之改变。
    pub(in crate::app) fn settings_nav_scroll_by(&mut self, dy: f32) {
        let layout = self.settings_layout();
        self.settings.nav_scroll = (layout.nav_scroll - dy).clamp(0.0, layout.nav_max_scroll);
        let (x, y) = self.pointer.mouse;
        self.settings.hover = self.settings_part_at(x, y);
        self.request_redraw();
    }

    /// 按滚轮增量 `dy`（逻辑像素）滚动当前页，滚动位置限制在有效范围内。
    pub(in crate::app) fn settings_scroll_by(&mut self, dy: f32) {
        if self.settings.selected.page() == SettingsPage::Plugins && !self.settings_searching() {
            let layout = self.settings_layout();
            let (mx, my) = self.pointer.mouse;
            if let Some(split) = &layout.plugin_split
                && split.list.w > 0.0
                && split.detail.contains(mx, my)
            {
                let max = self.settings.plugin_detail_max_scroll;
                self.settings.plugin_detail_scroll =
                    (self.settings.plugin_detail_scroll.min(max) - dy).clamp(0.0, max);
                self.settings.scrolled_at = Some(Instant::now());
                self.request_redraw();
                return;
            }
        }
        let (_, max) = self.settings_scroll_area();
        // 列表收短后（如快捷键页收起一行）滚动量可能超出范围，从有效范围内的位置起算。
        self.settings.scroll = (self.settings.scroll.min(max) - dy).clamp(0.0, max);
        self.settings.scrolled_at = Some(Instant::now());
        if self.settings.selected.page() == SettingsPage::Plugins {
            let (x, y) = self.pointer.mouse;
            self.update_settings_pointer(x, y);
        }
        self.request_redraw();
    }

    /// 当前设置页的滚动区域和最大滚动量。快捷键与插件分栏页按列表计算。
    pub(in crate::app) fn settings_scroll_area(&self) -> (Rect, f32) {
        if self.settings.selected.page() == SettingsPage::Keys {
            let keys = self.keys_layout();
            (keys.list, keys.max_scroll())
        } else {
            let layout = self.settings_layout();
            let area = layout
                .plugin_split
                .as_ref()
                .filter(|s| s.list.w > 0.0)
                .map_or(layout.body, |s| s.list);
            (area, layout.max_scroll())
        }
    }

    /// 处理 `←` `→`（`forward` 为 `true` 时为 `→`）：数值减一或加一，主题在缩略图之间移动一张。
    pub(super) fn settings_step(&mut self, forward: bool) {
        let setting = self.settings.selected;
        self.settings.keyboard = true;
        if self.settings_searching() && setting.page() == SettingsPage::Plugins {
            return;
        }

        match setting.control() {
            SettingControl::Stepper => self.settings_adjust(setting, forward),
            SettingControl::ThemeList => {
                let dark = setting == Setting::DarkTheme;
                let next = step_index(
                    self.theme_slot(dark),
                    self.appearance.themes.list(dark).len(),
                    forward,
                );
                self.set_named_theme(dark, next);
                self.settings_scroll_into_view();
            }
            SettingControl::Themes => {
                let current = THEME_CHOICES
                    .iter()
                    .position(|(c, _)| *c == self.appearance.theme_choice)
                    .unwrap_or(0);
                let next = step_index(current, THEME_CHOICES.len(), forward);
                self.set_theme_choice(THEME_CHOICES[next].0);
            }
            SettingControl::Switch => self.settings_set_switch(setting, forward),
            SettingControl::Font if forward => self.settings_open_menu(setting),
            SettingControl::Font
            | SettingControl::Command
            | SettingControl::Action
            | SettingControl::Choice
            | SettingControl::Search
            | SettingControl::Product
            | SettingControl::Preview
            | SettingControl::Link
            | SettingControl::Button
            | SettingControl::Checks => {}
        }
    }

    /// 处理 `↩` 或空格：输入框进入编辑，开关切换，格式化命令、「添加语言…」「排除的语言」弹出菜单，
    /// 字重进入编辑，其他数值项和主题项向前一步（等同 `→`），版本号复制到剪贴板，链接在浏览器中
    /// 打开，搜索项把焦点移到搜索框。
    pub(super) fn settings_activate(&mut self) {
        self.settings.keyboard = true;
        let setting = self.settings.selected;
        if self.settings_searching() && self.open_plugin_search_hit(setting) {
            return;
        }
        if !self.setting_editable(setting) {
            return;
        }
        match setting {
            Setting::Plugin(index) => return self.open_plugin_settings(index),
            Setting::PluginActions(index) => return self.open_plugin_menu(index),
            Setting::PluginSearch => {
                self.set_focus(Focus::PluginSearch);
                self.reset_blink();
                self.request_redraw();
                return;
            }

            Setting::PluginBreadcrumb => {
                self.close_plugin_settings();
                return;
            }
            Setting::PluginReset(plugin, index, kind) => {
                let row = Setting::PluginValue(plugin, index, kind, SettingsPage::Plugins);
                return self.settings_reset(row);
            }
            Setting::PluginKey(..) => return self.open_plugin_key(setting),
            Setting::PluginRequired(..) => return self.settings_open_link(setting),
            Setting::PluginHeader(index) if !self.plugin_has_switch(index) => return,
            _ => {}
        }
        match setting.control() {
            SettingControl::Font => self.settings_start_editing(setting),
            _ if setting.is_font_weight() => self.settings_start_editing(setting),
            SettingControl::Switch => self.settings_toggle(setting),
            SettingControl::Command
            | SettingControl::Action
            | SettingControl::Choice
            | SettingControl::Button => self.settings_open_menu(setting),
            SettingControl::Product => self.settings_copy_value(setting),
            SettingControl::Preview => {}
            SettingControl::Link => self.settings_open_link(setting),
            SettingControl::Stepper | SettingControl::Themes | SettingControl::ThemeList => {
                self.settings_step(true)
            }
            SettingControl::Search => self.set_focus(Focus::KeySearch),
            SettingControl::Checks => self.toggle_plugin_check(setting, self.plugin_check_focus()),
        }
    }

    /// 把配置中修改过的项写回配置文件，再改用文件中的配置，使程序运行期间手动修改的项生效。
    ///
    /// 写入失败时提示原因，不影响继续使用，下次写回时再写入这些项。服务器命令与磁盘上的修改冲突
    /// 时放弃对命令的修改，改用文件中的命令，主机的命令冲突时改用文件中的整个主机表，其他项不受
    /// 影响。原文件无法解析或含有注释时，先把原文件另存为一个副本再写入（写出的文件不保留注释），
    /// 并提示副本的位置。版本号（`config_rev`）加一，应用层据此把新配置发给其他窗口。
    pub(super) fn save_config(&mut self) {
        self.store.config_rev += 1;
        // `:set` 的改动只在本次运行中生效：写入时换回配置文件中的值。
        self.vim_swap_options();
        self.write_config();
        self.vim_swap_options();
        self.refresh_language_defaults();
        crate::app::remote::hosts::install(&self.config);
        if self.settings.open {
            self.refresh_changed_settings();
        }
    }

    pub(super) fn apply_saved_config(&mut self, config: Config) {
        self.store.saved_config = config.clone();
        // `:set` 的改动不写进配置文件：比较时换回配置文件中的值，读入之后照样保留。
        self.vim_swap_options();
        if config != self.config {
            self.store.config_rev += 1;
            // Vim 模式随之关闭时 `:set` 的改动不再保留。
            if config.vim_enabled != Some(true) {
                self.vim_sync_kept(Default::default());
            }
            self.adopt_config(config);
        }
        self.vim_swap_options();
    }

    /// 把配置写入配置文件。
    fn write_config(&mut self) {
        let Some(path) = &self.store.config_path else {
            return;
        };

        let result = self.config.save_to(path, &self.store.saved_config);
        if let Err(e) = &result
            && let Some(conflict) = winc_config::CommandConflict::of(e)
        {
            let mut config = self.config.clone();
            conflict.discard(&mut config, &mut self.store.saved_config);
            self.adopt_config(config);
        }
        if let Some(config) = self.report_config_write(result) {
            self.store.saved_config = config.clone();
            if config != self.config {
                self.adopt_config(config);
            }
        }
    }

    /// 显示写入结果；只把已经落盘的配置交给调用方使用。
    pub(super) fn report_config_write(
        &mut self,
        result: std::io::Result<winc_config::Saved>,
    ) -> Option<Config> {
        match result {
            Ok(saved) => {
                if let Some(backup) = saved.backup {
                    let path = backup.path.display().to_string();
                    self.notify(
                        NoticeKind::Warning,
                        if backup.comments {
                            t!("settings-config-comments-backed-up", path = path)
                        } else {
                            t!("settings-config-backed-up", path = path)
                        },
                    );
                }
                Some(saved.config)
            }
            Err(e) => {
                let message = t!("settings-config-write-failed", error = e.to_string());
                if self.is_settings_window() {
                    self.show_settings_error(&message);
                } else {
                    self.notify(NoticeKind::Error, message);
                }
                None
            }
        }
    }
}

/// 配置与状态文件的写回：文件的路径、配置文件当前的内容和配置的版本号。
pub(crate) struct Store {
    /// 用户配置和当前工作区各配置文件最近一次读到的问题。
    pub(in crate::app) problems: Vec<winc_config::ConfigProblem>,
    /// 本窗口可用的语言的 id，包括插件提供的。插件尚未加载时为 `None`。
    pub(in crate::app) languages: Option<Vec<&'static str>>,
    /// 配置文件当前的内容，即上次读入或写出时的配置。
    ///
    /// 写回时只写入 `config` 中与本字段不同的项，
    /// 因此运行期间在配置文件中手动修改的其他项保持不变。
    pub(crate) saved_config: Config,
    /// 配置写回的文件；`None` 时只修改内存中的配置（测试使用，避免改动用户的配置）。
    pub config_path: Option<PathBuf>,
    /// 状态写回的文件；`None` 时只记录在内存中（测试和性能测量使用，避免改动用户的历史）。
    pub state_path: Option<PathBuf>,
    /// 向后台提交过几次状态文件的读写；只采用最后一次送回的状态。
    pub(crate) state_requests: u64,
    /// 配置的版本号：本窗口每写入一次配置文件加 1，应用层据此把新配置发给其他窗口。
    pub(crate) config_rev: u64,
}

/// 确保项目配置文件 `path`（`<项目>/.winc/config.json`）存在：仅在文件明确不存在时创建父目录
/// 并写入 `{}\n`，避免在临时读取错误时误覆写已有配置。返回是否为本次新建。
fn prepare_project_config(path: &Path) -> std::io::Result<bool> {
    match winc_backend::fs::metadata(path) {
        Ok(_) => return Ok(false),
        Err(error) if !winc_backend::fs::is_absent(&error) => return Err(error),
        Err(_) => {}
    }
    if let Some(parent) = path.parent() {
        winc_backend::fs::create_dir_all(parent)?;
    }
    winc_backend::fs::write(path, "{}\n")?;
    Ok(true)
}

/// 在长度 `len` 的选项列表中从 `current` 向左或向右移一格，到两端后停止，不绕回。
fn step_index(current: usize, len: usize, forward: bool) -> usize {
    if forward {
        (current + 1).min(len.saturating_sub(1))
    } else {
        current.saturating_sub(1)
    }
}
