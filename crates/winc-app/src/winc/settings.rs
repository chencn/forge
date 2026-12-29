//! 独立设置窗口与编辑窗口之间的交接。

use super::{Recipient, SettingsTarget, Winc, WindowKey};
use std::path::PathBuf;
use std::sync::Arc;
use winc_config::State;
use winc_editor::Editor;
use winit::application::ApplicationHandler;
use winit::event_loop::ActiveEventLoop;

use crate::app::{
    App, font_set,
    lsp::{Install, Installed},
};
use crate::bench::Bench;

/// 从独立设置交给编辑窗口的语言服务器操作。
#[derive(Debug, Clone, PartialEq)]
pub enum LspSettingsAction {
    /// 选中用户配置中的服务器选项。
    Edit(String),
    /// 在已核对的主机上安装，可按用户确认开启终端。
    Install(Box<Install>, bool),
}

/// 从独立设置窗口交给最近活跃的主编辑窗口执行的操作。
///
/// 设置窗口自己没有编辑区，在其中打开的标签不会显示，所以这些操作改在编辑窗口中执行，
/// 设置窗口保持打开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorRequest {
    /// 打开可编辑的文件。
    OpenFile(PathBuf),
    /// 打开或新建当前主编辑窗口所在项目的 `.winc/config.json`。
    OpenProjectConfig,
    /// 在只读标签中打开插件目录中的说明文件或更新日志。
    PluginDoc(PathBuf, winc_layout::PluginDoc),
    /// 打开只读的输出标签：标题、正文。
    Output(String, String),
    /// 打开插件的输出记录标签：插件标识、设置窗口中记录的正文。
    PluginLog(String, String),
    /// 从设置窗口打开插件输出记录：优先使用编辑窗口自身日志，没有时回退到设置窗口日志。
    ShowPluginLog(String, Option<String>),
    /// 打开全部版本的更新日志标签。
    ReleaseNotes,
    /// 打开市场中的插件或仓库说明，保留所选版本及语言。
    CommunityReadme(crate::app::plugins::MarketDoc),
    /// 在阅读标签中显示已读入内存的更新日志：标题、正文。
    Changelog(String, Arc<str>),
    /// 运行插件命令：命令的完整标识。
    RunPluginCommand(String),
}

impl Winc {
    /// 把 `request` 交给最近活跃的可见编辑窗口，没有可用窗口时新建（或恢复隐藏窗口）。
    pub(super) fn in_editor(&mut self, event_loop: &ActiveEventLoop, request: EditorRequest) {
        if let Some(key) = self.editor_window_for_settings(event_loop) {
            self.run_in_editor(key, request);
        }
    }

    /// 在编辑窗口 `key` 中执行 `request`，随后把该窗口切到前台。
    pub(crate) fn run_in_editor(&mut self, key: WindowKey, request: EditorRequest) {
        if let Some(app) = self.by_key(key) {
            app.run_editor_request(request);
            self.focus_from_active(key);
        }
    }

    /// 由当前窗口请求把窗口 `key` 切到前台（见 [`crate::app::App::request_focus`]）。
    fn focus_from_active(&mut self, key: WindowKey) {
        let source = self.active_key().unwrap_or(key);
        if let Some(app) = self.by_key(source) {
            app.request_focus(key);
        }
    }

    /// 安装使用同主机的编辑窗口；编辑用户配置时优先使用打开设置的窗口。
    pub(crate) fn lsp_from_settings(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        settings: WindowKey,
        editor: Option<WindowKey>,
        action: LspSettingsAction,
    ) {
        if !self
            .by_key(settings)
            .is_some_and(|app| app.is_settings_window() && !app.window.hidden)
        {
            return;
        }
        let preferred = editor;
        let editor = editor.filter(|&key| {
            self.by_key(key)
                .is_some_and(|app| !app.is_settings_window() && !app.window.hidden)
        });
        let fallback = |winc: &mut Self| match event_loop {
            Some(event_loop) => winc.editor_window_for_settings(event_loop),
            None => winc.recent_editor_key(true),
        };
        let target = match &action {
            LspSettingsAction::Edit(_) => editor.or_else(|| fallback(self)),
            LspSettingsAction::Install(install, _) => {
                let editor = if preferred.is_none() {
                    fallback(self)
                } else {
                    editor
                };
                editor.filter(|&key| {
                    self.by_key(key)
                        .is_some_and(|app| app.lsp_enabled() && install.on_host(&app.format_dir()))
                })
            }
        };
        let Some(target) = target else {
            if let Some(app) = self.by_key(settings) {
                app.show_settings_error(match action {
                    LspSettingsAction::Edit(_) => winc_i18n::t!("settings-editor-unavailable"),
                    LspSettingsAction::Install(..) => {
                        winc_i18n::t!("lsp-install-window-unavailable")
                    }
                });
            }
            return;
        };
        if let Some(app) = self.by_key(settings) {
            app.close_settings();
        }
        if let Some(app) = self.by_key(target) {
            match action {
                LspSettingsAction::Edit(name) => app.open_lsp_server_settings(name),
                LspSettingsAction::Install(install, enable) => app.install_lsp(*install, enable),
            }
            app.raise();
            self.activate(target);
        }
    }

    /// 成功安装影响同一主机上的探测，与发起安装的窗口是否仍打开无关。
    pub(crate) fn lsp_install_checked(&mut self, owner: Recipient, result: &Installed) {
        if result.ready() {
            let recovered = result.recover(&mut self.shared.lsp.borrow_mut());
            for slot in &mut self.windows {
                slot.app.refresh_lsp_after_install(result, &recovered);
            }
        } else if let Some(app) = self.recipient(owner) {
            app.refresh_lsp_after_install(result, &[]);
        }
    }

    /// 路由到最近的可见编辑窗口；没有可用窗口时新建（或恢复隐藏窗口）。
    pub(super) fn editor_window_for_settings(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Option<WindowKey> {
        self.recent_editor_key(true)
            .or_else(|| self.new_window(event_loop, None, None, true))
    }

    /// 打开或聚焦全局单例的独立「设置」窗口；临时打开模式无法新建窗口时回退到当前窗口内浮层。
    pub(super) fn open_settings_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        target: SettingsTarget,
    ) -> Option<WindowKey> {
        let editor = self
            .active_editor_key()
            .or_else(|| self.recent_editor_key(true));
        let context = editor.and_then(|key| {
            self.windows
                .iter()
                .find(|slot| slot.key == key)
                .map(|slot| (key, slot.app.format_dir()))
        });
        if let Some(key) = self
            .windows
            .iter()
            .find(|slot| slot.app.is_settings_window() && !slot.app.window.hidden)
            .map(|slot| slot.key)
        {
            if let Some(app) = self.by_key(key) {
                app.set_lsp_settings_context(context);
                app.open_settings_local(target);
            }
            self.focus_from_active(key);
            return Some(key);
        }
        let Some(template) = self.template.clone() else {
            let key = self.active_key()?;
            if let Some(app) = self.by_key(key) {
                app.open_settings_local(target);
            }
            return Some(key);
        };
        let from = editor.or_else(|| self.active_key());
        let (config, fonts, parent_bounds) = from
            .and_then(|key| {
                let slot = self.windows.iter().find(|s| s.key == key)?;
                Some((
                    slot.app.config.clone(),
                    Some(slot.app.fonts()),
                    slot.app.window_bounds(),
                ))
            })
            .unwrap_or_default();
        let fonts = match fonts.map_or_else(|| crate::app::new_font_system(&font_set(&config)), Ok)
        {
            Ok(fonts) => fonts,
            Err(e) => {
                eprintln!("winc: 无法初始化设置窗口渲染：{e}");
                return None;
            }
        };
        let (key, proxy) = self.reserve();
        let mut app = App::new(
            Editor::default(),
            proxy,
            Bench::off(),
            config,
            fonts,
            template.themes,
        );
        app.window.settings_only = true;
        app.opening.parent_bounds = parent_bounds;
        app.set_lsp_settings_context(context);
        app.store.config_path = template.config_path;
        winc_config::state_writer::flush();
        app.state = (template.state_path.as_deref())
            .map(State::load_from)
            .unwrap_or_default();
        app.git.commit.set_flat(!app.git_commit_tree_on());
        app.store.state_path = template.state_path;
        app.backup.root = template.backup_root;
        self.add(key, app);
        self.activate(key);
        let app = self.by_key(key)?;
        app.open_settings_local(target);
        app.resumed(event_loop);
        app.settings_nav_into_view();
        app.raise();
        self.refresh_shared();
        Some(key)
    }
}
