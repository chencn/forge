//! 设置的语言服务器页：按语言列出所用的服务器，在后台检查命令能否运行，以及选择、填写和加减语言
//! 与同时运行的服务器。
//!
//! 每个服务器一行，同一语言的主服务器在前。各行沿用格式化页的 [`FormatRow`] 与绘制。检查与
//! 启动服务器使用同一次解析（[`Shell::check_lsp`](winc_editor::shell::Shell::check_lsp)），
//! 页面显示的服务器即为启动时使用的服务器。

use std::collections::HashSet;
use std::path::Path;

use winc_config::{Json, LspCommand, LspServer};
use winc_core::Lines;
use winc_editor::shell::{LspCheck, VersionCheck};
use winc_lsp::{SERVERS, Server, settings_section};
use winc_syntax::Language;

use crate::app::Focus;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuLabel, add_language_menu};
use crate::app::plugins::Bins;
use crate::app::settings::FormatRow;
use crate::layout::{Setting, SettingsPage};

use super::*;

/// 插件服务器运行所在的目录、当时识别出的系统和插件指定的存放程序的目录。
type PluginHost = (PathBuf, Option<winc_config::plugin::Platform>, Bins);

/// 服务器检查按语言、配置的命令和插件运行的位置区分。
type CheckKey = (&'static str, Option<String>, Option<PluginHost>);

/// 检查结果必然相同的命令归为一类：未配置命令时按语言的内置候选（名称依次排列），配置了命令时
/// 按候选与命令本身；候选不同时配置的同一命令也可能对应不同的内置服务器。
type Same = (Vec<&'static str>, Option<String>, Option<PluginHost>);

/// 返回 `key` 所属的一类，见 [`Same`]。
fn same_check(key: &CheckKey) -> Same {
    let servers = winc_lsp::servers_for(key.0)
        .map(|server| server.name)
        .collect();
    (servers, key.1.clone(), key.2.clone())
}

/// 后台送回的一条检查结果：发出检查时的轮次（见 [`ServerChecks::round`]）、命令和结果。
#[derive(Debug)]
pub struct Checked(u64, CheckKey, ServerResult);

#[derive(Debug, Clone)]
struct ServerResult {
    check: LspCheck,
    install: Option<Box<Install>>,
}

/// 语言服务器页各行的检查结果：在后台线程上得出，界面线程只读取，尚未得出的显示为正在查找。
///
/// 打开设置时清空；显示该页或搜索设置时开始检查，设置打开期间只补查新出现的命令。
#[derive(Debug, Default)]
pub(crate) struct ServerChecks {
    /// 当前的轮次：每次清空时加 1，此前发出的检查送回的结果作废。
    round: u64,
    /// 本次打开设置后是否已开始检查。
    started: bool,
    /// 已得出的结果。
    done: HashMap<CheckKey, ServerResult>,
    /// 已交给后台、尚未送回的命令。
    pending: HashSet<CheckKey>,
}

impl ServerChecks {
    /// 返回语言 `id` 使用命令 `configured` 时的检查结果；尚未得出时返回 `None`。
    fn get(
        &self,
        id: &'static str,
        configured: Option<&String>,
        plugin: Option<PluginHost>,
    ) -> Option<&LspCheck> {
        self.done
            .get(&(id, configured.cloned(), plugin))
            .map(|result| &result.check)
    }
}

impl App {
    /// 打开设置时调用：丢弃上次的检查结果，只列出配置了命令的语言，检查在显示该页时开始。
    pub(in crate::app) fn reset_lsp_settings(&mut self) {
        let checks = &mut self.lsp.checks;
        checks.round += 1;
        checks.started = false;
        checks.done.clear();
        checks.pending.clear();
        self.refresh_lsp_rows();
    }

    /// 界面语言改变后重新生成各行。找不到程序或查询版本失败的结果带有按旧语言写出的原因，
    /// 丢弃后重新检查；其余结果不含界面文字，保留。
    pub(in crate::app) fn relocalize_lsp_rows(&mut self) {
        let checks = &mut self.lsp.checks;
        checks.round += 1;
        checks.pending.clear();
        checks.done.retain(|_, ServerResult { check, .. }| {
            check.program.is_ok() && !matches!(check.version, VersionCheck::Failed(_))
        });
        self.refresh_lsp_rows();
    }

    /// 每帧绘制前调用：显示语言服务器页或搜索设置时，开始本次打开设置后的检查。
    pub(in crate::app) fn track_lsp_settings(&mut self) {
        let shown = self.settings.selected.page() == SettingsPage::LanguageServices
            || self.settings_searching();
        if self.settings.open && self.lsp_enabled() && shown && !self.lsp.checks.started {
            self.lsp.checks.started = true;
            self.refresh_lsp_rows();
        }
    }

    /// 重新计算语言服务器页的列表和各行；检查已开始时把缺少的命令交给后台。
    ///
    /// 列出配置了命令的语言、内置服务器已找到的语言，以及已经列出的语言（含在设置中加入的），
    /// 按语言表的顺序排列。每种语言按配置的命令各占一行，未配置时一行；在设置中添加、尚未选定的
    /// 服务器另占末尾一行。不访问磁盘。
    pub(in crate::app) fn refresh_lsp_rows(&mut self) {
        let checks = &self.lsp.checks;
        let old = std::mem::take(&mut self.settings.listed.lsp);
        let mut languages: Vec<&'static str> = (self.editor.languages().iter())
            .filter(|l| {
                self.effective_lsp_commands(l.id).is_some()
                    || checks
                        .get(l.id, None, None)
                        .is_some_and(|c| c.program.is_ok())
                    || old.iter().any(|&(id, _)| id == l.id)
            })
            .map(|l| l.id)
            .collect();
        languages.dedup();
        let mut rows = Vec::new();
        for id in languages {
            // 关闭了服务器的语言（空列表）仍占一行，注明已关闭。
            let count = self.effective_lsp_commands(id).map_or(1, Vec::len);
            rows.extend((0..count.max(1)).map(|slot| (id, slot)));
            // 添加的服务器在选定之前保留为末尾的一行。
            if old.contains(&(id, count)) && count > 0 && self.lsp_primary_known(id) {
                rows.push((id, count));
            }
        }
        self.settings.listed.lsp = rows;

        let rows: Vec<_> = (self.settings.listed.lsp.iter())
            .map(|&(id, slot)| (Setting::LspCommand(id, slot), self.lsp_row(id, slot)))
            .collect();
        let tools = &mut self.settings.tool_rows;
        tools.retain(|(setting, _)| !matches!(setting, Setting::LspCommand(..)));
        tools.extend(rows);
        if self.lsp.checks.started && self.lsp_enabled() {
            self.check_lsp_servers();
        }
    }

    fn lsp_check_host(&self, id: &str, slot: usize) -> Option<PluginHost> {
        let folder = self.plugin_folder();
        (slot == 0 && self.plugin_lsp_at(id, folder)).then(|| {
            (
                folder.unwrap_or(Path::new(".")).to_path_buf(),
                crate::app::plugins::program_platform(folder),
                self.plugin_lsp_bins_at(id, folder),
            )
        })
    }

    /// 把缺少的检查交给后台：有内置服务器的各语言不配置命令时的选择，以及列出的各行配置的命令。
    ///
    /// 检查要在 `PATH` 中查找并运行程序，不在界面线程上进行。结果逐条送回
    /// （[`App::lsp_checked`]），某个服务器查询版本较慢时不推迟其他行。
    fn check_lsp_servers(&mut self) {
        let builtin = (self.editor.languages().iter())
            .filter(|l| winc_lsp::auto_servers(l.id).next().is_some())
            .map(|l| (l.id, None, None));
        let listed: Vec<_> = self
            .settings
            .listed
            .lsp
            .iter()
            .map(|&(id, slot)| {
                (
                    id,
                    self.lsp_configured(id, slot).cloned(),
                    self.lsp_check_host(id, slot),
                )
            })
            .collect();
        let checks = &mut self.lsp.checks;
        let wanted: Vec<CheckKey> = builtin
            .chain(listed)
            .filter(|key| !checks.done.contains_key(key) && checks.pending.insert(key.clone()))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let round = checks.round;
        // 与格式化页一样按所依据的目录所在的主机检查：远端和发行版中的服务器在那里查找。
        let dir = self.lsp_settings_dir();
        let formatter = self.format.formatter.clone();
        // 共用同一组内置服务器的语言（例如 C 与 C++）解析结果相同，只检查一次：查询版本要启动进程。
        let mut known: HashMap<Same, ServerResult> = HashMap::new();
        let mut check = move |key: CheckKey| {
            let same = same_check(&key);
            let result = known
                .entry(same)
                .or_insert_with(|| {
                    let shell = formatter.shell();
                    let check = match (&key.1, &key.2) {
                        (Some(command), Some((folder, _, bins))) => LspCheck {
                            program: shell
                                .lsp_plugin_program(key.0, folder, command, bins.as_deref())
                                .map(|(program, ..)| program)
                                .map_err(|error| error.to_string()),
                            server: winc_lsp::server_with_command(key.0, command),
                            version: VersionCheck::Skipped,
                            missing: false,
                        },
                        _ => shell.check_lsp(key.0, &dir, key.1.as_deref()),
                    };
                    let install = if check.missing && key.2.is_none() {
                        Install::find(&formatter, &dir, key.0, key.1.as_deref())
                    } else {
                        None
                    };
                    ServerResult { check, install }
                })
                .clone();
            Background::Checked(Checked(round, key, result))
        };
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn_blocking(move || {
                for key in wanted {
                    let event = UserEvent::LspTask(Box::new(check(key)));
                    if proxy.send_event(event).is_err() {
                        return;
                    }
                }
            }),
            // 测试中没有事件循环：在当前线程上检查。
            None => {
                for key in wanted {
                    self.lsp_task(check(key));
                }
            }
        }
    }

    /// 接收一条检查结果并重新计算各行；属于已作废的轮次的结果丢弃。
    pub(super) fn lsp_checked(&mut self, Checked(round, key, check): Checked) {
        let checks = &mut self.lsp.checks;
        if round != checks.round {
            return;
        }
        checks.pending.remove(&key);
        checks.done.insert(key, check);
        if self.settings.open {
            self.refresh_lsp_rows();
            self.settings.cache = None;
            self.request_redraw();
        }
    }

    /// 未配置命令时，依次取找到的服务器、推荐安装的服务器或首个自动候选。
    fn lsp_default_server(&self, id: &'static str) -> Option<&'static Server> {
        let result = self.lsp.checks.done.get(&(id, None, None));
        result
            .and_then(|r| r.check.server)
            .or_else(|| Some(result?.install.as_ref()?.recipe.server))
            .or_else(|| winc_lsp::auto_servers(id).next())
    }

    /// 语言 `id` 的主服务器是否已确定：配置了命令，或内置服务器已找到。只有此时可以添加同时
    /// 运行的服务器。
    fn lsp_primary_known(&self, id: &'static str) -> bool {
        self.effective_lsp_commands(id).is_some()
            || (self.lsp.checks.get(id, None, None)).is_some_and(|check| check.program.is_ok())
    }

    /// 返回语言 `id` 第 `slot` 个服务器生效的命令（用户配置或插件提供），没有或为空时返回 `None`。
    fn lsp_configured(&self, id: &str, slot: usize) -> Option<&String> {
        self.effective_lsp_commands(id)?
            .get(slot)
            .map(|entry| &entry.line)
            .filter(|command| !command.is_empty())
    }

    /// 返回语言 `id` 第 `slot` 个服务器使用的内置服务器：配置的命令为某个内置服务器时为该
    /// 服务器，其他命令为 `None`；主服务器未配置时见 [`App::lsp_default_server`]。
    fn lsp_server_of(&self, id: &'static str, slot: usize) -> Option<&'static Server> {
        match self.lsp_configured(id, slot) {
            Some(command) => winc_lsp::server_with_command(id, command),
            None if slot == 0 && !self.lsp_off(id) => self.lsp_default_server(id),
            None => None,
        }
    }

    fn lsp_row_install(&self, id: &'static str, slot: usize) -> Option<&Install> {
        if !self.lsp_enabled() || self.lsp_off(id) {
            return None;
        }
        let command = self.lsp_configured(id, slot);
        if slot > 0 && command.is_none() {
            return None;
        }
        let key = (id, command.cloned(), self.lsp_check_host(id, slot));
        self.lsp.checks.done.get(&key)?.install.as_deref()
    }

    pub(super) fn lsp_settings_dir(&self) -> PathBuf {
        self.settings
            .lsp_context
            .as_ref()
            .map_or_else(|| self.format_dir(), |(_, dir)| dir.clone())
    }

    pub(in crate::app) fn settings_install_lsp(&mut self, id: &'static str, slot: usize) {
        let Some(install) = self.lsp_row_install(id, slot).cloned() else {
            return;
        };
        if !install.on_host(&self.lsp_settings_dir()) {
            self.reset_lsp_settings();
            return;
        }
        self.install_from_settings(install);
    }

    /// 计算语言 `id` 第 `slot` 个服务器一行上显示的内容：按钮上是所用的服务器，名称下方是程序
    /// 与版本，或配置的命令。
    fn lsp_row(&self, id: &'static str, slot: usize) -> FormatRow {
        if self.lsp_off(id) {
            return FormatRow {
                tool: t!("settings-lsp-off").to_owned(),
                unset: true,
                detail: t!("settings-lsp-off-detail").to_owned(),
                auto: None,
                project: None,
                warning: None,
                install: Vec::new(),
                removal: None,
            };
        }
        let configured = self.lsp_configured(id, slot);
        let server = self.lsp_server_of(id, slot);
        let tool = match (configured, server) {
            (_, Some(server)) => server.name,
            (Some(_), None) => t!("format-tool-custom"),
            (None, None) => t!("format-tool-unset"),
        };
        let unset = configured.is_none() && server.is_none();
        let custom = configured.filter(|_| server.is_none());
        let (detail, warning) =
            match self
                .lsp
                .checks
                .get(id, configured, self.lsp_check_host(id, slot))
            {
                _ if unset && slot > 0 => (t!("settings-lsp-extra-unset").to_owned(), None),
                _ if unset => (t!("settings-lsp-no-server").to_owned(), None),
                None => (t!("lsp-searching").to_owned(), None),
                Some(check) => check_detail(custom, check),
            };
        let detail = self
            .contributions()
            .and_then(|contributions| contributions.lsp_tool(id, self.plugin_folder()))
            .filter(|_| slot == 0 && self.lsp_commands_for(id).is_none())
            .map_or(detail, |(_, name)| {
                t!("settings-tool-from-plugin", name = name)
            });
        let mut install = Vec::new();
        let detail = match self.lsp_row_install(id, slot) {
            Some(offer) if offer.recipe.available() => {
                install.push(offer.recipe.server.name.to_owned());
                configured
                    .cloned()
                    .unwrap_or_else(|| offer.recipe.server.command_line())
            }
            Some(offer) => offer.recipe.instructions(),
            None => detail,
        };
        FormatRow {
            tool: tool.to_owned(),
            unset,
            detail,
            auto: None,
            project: None,
            warning,
            install,
            removal: Some(self.lsp_removal(id, slot)),
        }
    }

    /// 返回语言 `id` 第 `slot` 个服务器菜单的最后一项：唯一的服务器为「停用」，其余为「移除」。
    fn lsp_removal(&self, id: &'static str, slot: usize) -> MenuCommand {
        let alone = self.lsp_commands_for(id).is_none_or(|list| list.len() <= 1);
        match slot == 0 && alone && self.lsp_primary_known(id) {
            true => MenuCommand::ToolDisable,
            false => MenuCommand::ToolRemove,
        }
    }

    /// 返回语言 `id` 第 `slot` 个服务器的菜单：内置服务器、「自定义命令…」。主服务器配置了命令或
    /// 已关闭时有「恢复默认」，已确定且未关闭时有「添加服务器…」。打开的目录所在主机写了这种语言
    /// 的命令时有「使用全局设置」。可以移除时最后一项是「移除」。
    pub(in crate::app) fn lsp_server_menu(&self, id: &'static str, slot: usize) -> Vec<MenuEntry> {
        let servers = (SERVERS.iter().enumerate())
            .filter(|(_, server)| server.languages.contains(&id))
            .map(|(i, _)| MenuEntry::Item(MenuCommand::LspServerChoice(i), true));
        let configured = configured(self.lsp_commands_for(id), slot).is_some();
        let setting = Setting::LspCommand(id, slot);
        let removal = (self.settings.tool_row(setting)).and_then(|r| r.removal);
        let (primary, off) = (slot == 0, self.lsp_off(id));
        // 两组之间用分隔线隔开：可选的内置服务器；自定义命令及恢复、添加、移除这一行的操作。
        let editable = self.store.config_path.is_some() && self.lsp_server_name(id, slot).is_some();
        let actions: Vec<_> = [
            Some(MenuCommand::ToolCustom),
            editable.then_some(MenuCommand::LspServerSettings),
            (primary && (configured || off)).then_some(MenuCommand::LspDefault),
            (primary && !off && self.lsp_primary_known(id)).then_some(MenuCommand::LspAddServer),
            self.host_overrides(true, id)
                .then_some(MenuCommand::HostUseGlobal),
            removal,
        ]
        .into_iter()
        .flatten()
        .map(|command| MenuEntry::Item(command, true))
        .collect();
        let mut menu: Vec<MenuEntry> = servers.collect();
        if !menu.is_empty() {
            menu.push(MenuEntry::Separator);
        }
        menu.extend(actions);
        menu
    }

    /// 返回语言服务器页「添加语言…」的菜单：尚未列出的语言，有内置服务器的排在前面。
    pub(in crate::app) fn lsp_language_menu(&self) -> Vec<MenuEntry> {
        let listed: Vec<&'static str> = self.settings.listed.lsp.iter().map(|r| r.0).collect();
        add_language_menu(self.editor.languages(), &listed, |id| {
            winc_lsp::servers_for(id).next().is_some()
        })
    }

    /// 是否给语言 `id` 第 `slot` 个服务器的菜单中的 `command` 打勾：所用的内置服务器，或自定义
    /// 命令。
    pub(in crate::app) fn lsp_menu_checked(
        &self,
        id: &'static str,
        slot: usize,
        command: MenuCommand,
    ) -> bool {
        let server = self.lsp_server_of(id, slot);
        match command {
            MenuCommand::LspServerChoice(i) => server.is_some() && SERVERS.get(i) == server,
            MenuCommand::ToolCustom => {
                server.is_none() && configured(self.lsp_commands_for(id), slot).is_some()
            }
            _ => false,
        }
    }

    /// 返回服务器菜单中内置服务器 `i` 的文字：在格式化页所依据的位置上确认未安装的在名字后注明，
    /// 带默认参数的，下方是选用后写入的命令。
    pub(in crate::app) fn lsp_server_label(&self, i: usize) -> MenuLabel {
        let Some(server) = SERVERS.get(i) else {
            return MenuLabel::plain("");
        };
        let title = match self.program_installed(server.name) {
            Some(false) => t!("menu-tool-not-installed", name = server.name),
            _ => server.name.to_owned(),
        };
        MenuLabel {
            title,
            subtitle: (!server.args.is_empty()).then(|| server.command_line()),
            tooltip: None,
        }
    }

    /// 处理语言 `id` 第 `slot` 个服务器的菜单中选中的 `command`。
    ///
    /// 主服务器选中不配置时就会使用的服务器即删除配置，此后按内置顺序选取；选中其他内置服务器时
    /// 写入它的命令。「自定义命令…」进入输入框，「恢复默认」删除主服务器的配置，「添加服务器…」
    /// 在末尾加一行并弹出它的菜单，「移除」去掉这一行（主服务器见
    /// [`App::settings_remove_lsp_primary`]）。
    pub(in crate::app) fn settings_choose_lsp(
        &mut self,
        id: &'static str,
        slot: usize,
        command: MenuCommand,
    ) {
        let setting = Setting::LspCommand(id, slot);
        self.settings.selected = setting;
        match command {
            MenuCommand::LspServerChoice(i) => {
                let Some(server) = SERVERS.get(i) else {
                    return;
                };
                self.settings_commit_lsp(id, slot, Some(server.command_line()));
            }
            MenuCommand::ToolCustom => self.settings_start_editing(setting),
            MenuCommand::LspDefault => {
                let default = self.lsp_default_server(id).map(Server::command_line);
                self.settings_commit_lsp(id, slot, default);
            }
            MenuCommand::LspAddServer => self.settings_add_lsp_server(id),
            MenuCommand::LspServerSettings => self.settings_edit_lsp_server(id, slot),
            MenuCommand::HostUseGlobal => self.settings_use_global_lsp(id),
            MenuCommand::ToolRemove if slot > 0 => self.settings_remove_lsp_server(id, slot),
            MenuCommand::ToolRemove | MenuCommand::ToolDisable if self.lsp_primary_known(id) => {
                self.settings_remove_lsp_primary(id);
            }
            MenuCommand::ToolRemove => self.settings_remove_lsp_language(id),
            _ => {}
        }
    }

    /// 返回语言 `id` 第 `slot` 个服务器在 `lsp.servers` 中的名字：找到的程序的名字，还没找到时为
    /// 所用内置服务器的名字；都没有时返回 `None`。
    fn lsp_server_name(&self, id: &'static str, slot: usize) -> Option<String> {
        if self.lsp_off(id) {
            return None;
        }
        let configured = configured(self.lsp_commands_for(id), slot);
        let check = self
            .lsp
            .checks
            .get(id, configured, self.lsp_check_host(id, slot));
        let program = check.and_then(|check| check.program.as_ref().ok());
        (program.map(|program| super::configured::server_name(program))).or_else(|| {
            self.lsp_server_of(id, slot)
                .map(|server| server.name.to_owned())
        })
    }

    /// 在配置文件中编辑语言 `id` 第 `slot` 个服务器的设置，再打开配置文件。
    ///
    /// 已有这一项时选中这个服务器的名字。还没有时先写入只含 `settings` 的一项：内置服务器有
    /// 设置节（[`Server::section`]）时写成 `{"settings": {"<设置节>": {}}}`，否则写成
    /// `{"settings": {}}`，光标放在最内层的 `{}` 之间，可以直接填写服务器的选项。
    fn settings_edit_lsp_server(&mut self, id: &'static str, slot: usize) {
        let Some(name) = self.lsp_server_name(id, slot) else {
            return;
        };
        if self.is_settings_window() {
            self.request_lsp_from_settings(crate::winc::LspSettingsAction::Edit(name));
        } else {
            self.open_lsp_server_settings(name);
        }
    }

    pub(crate) fn open_lsp_server_settings(&mut self, name: String) {
        let Some(path) = self.store.config_path.clone() else {
            return;
        };
        self.close_settings();
        let section = settings_section(&name);
        let created = !self.store.saved_config.lsp_servers.contains_key(&name);
        if created {
            let empty = || Json::Object(Default::default());
            let settings = match section {
                Some(section) => Json::object([(section, empty())]),
                None => empty(),
            };
            let server = LspServer {
                settings: Some(settings),
                ..Default::default()
            };
            let mut next = self.store.saved_config.clone();
            next.lsp_servers.insert(name.clone(), server);
            let result = next.save_to(&path, &self.store.saved_config);
            let Some(saved) = self.report_config_write(result) else {
                return;
            };
            self.apply_saved_config(saved);
        }
        self.open_path_then(&path, move |app| {
            let Some(doc) = app.editor.active() else {
                return;
            };
            let text = doc.text().substring(0, doc.text().end_pos());
            let mut keys = Vec::new();
            if created {
                keys.push("settings");
                keys.extend(section);
            }
            if let Some(span) = winc_config::server_settings_span(&text, &name, &keys) {
                let start = text[..span.start].chars().count();
                let len = text[span].chars().count();
                let (line, col) = doc.text().pos_to_line_col(start);
                app.go_to(line, col, len);
            }
        });
    }

    pub(super) fn request_lsp_from_settings(&self, action: crate::winc::LspSettingsAction) {
        if let Some(settings) = self.link.key {
            let editor = self.settings.lsp_context.as_ref().map(|(key, _)| *key);
            self.link
                .shared
                .request(crate::winc::Request::LspFromSettings(
                    settings, editor, action,
                ));
        }
    }

    /// 提交语言 `id` 第 `slot` 个服务器的命令并写回配置；`command` 为 `None`（清空）时主服务器按
    /// 内置顺序选取，其余服务器移除。
    ///
    /// 只有一个服务器、且为不配置时就会使用的内置服务器时删除配置。命令无法解析（例如以相对路径
    /// 指定程序）时留在输入框中并说明原因，配置不变；找不到程序时同样保存，提醒显示在名称下方。
    /// 程序的路径按格式化页所依据的目录（[`App::format_dir`]）所在的主机的写法判断。
    pub(in crate::app) fn settings_commit_lsp(
        &mut self,
        id: &'static str,
        slot: usize,
        command: Option<String>,
    ) {
        let setting = Setting::LspCommand(id, slot);
        let dir = self.lsp_settings_dir();
        let valid = |command: &str| winc_editor::shell::validate_lsp_command(command, &dir);
        if let Some(Err(error)) = command.as_deref().map(valid) {
            self.settings.error = Some((setting, error));
            self.request_redraw();
            return;
        }
        self.settings.editing = None;
        self.settings.editing_original = None;
        self.settings.error = None;
        self.set_focus(Focus::Settings);
        let default = self.lsp_default_server(id).map(Server::command_line);
        let mut list = match self.lsp_commands_for(id) {
            Some(list) => list.clone(),
            None => default.iter().cloned().map(LspCommand::from).collect(),
        };
        match command {
            Some(command) if slot < list.len() => {
                list[slot] = LspCommand::edited(
                    self.lsp_commands_for(id)
                        .and_then(|entries| entries.get(slot)),
                    command,
                )
            }
            Some(command) => list.push(LspCommand::edited(None, command)),
            // 清空主服务器时改回内置的选择；没有内置服务器时由下一个服务器接替。同时运行的
            // 服务器保留。
            None if slot == 0 => match &default {
                Some(default) if !list.is_empty() => list[0] = default.clone().into(),
                _ if !list.is_empty() => {
                    list.remove(0);
                }
                _ => {}
            },
            None if slot < list.len() => {
                list.remove(slot);
            }
            None => {}
        }
        let mut kept: Vec<LspCommand> = Vec::new();
        for command in list {
            if !kept.contains(&command) {
                kept.push(command);
            }
        }
        let fallback = self.lsp_fallback(id, default);
        let written = (!kept.is_empty() && Some(&kept) != fallback.as_ref()).then_some(kept);
        self.write_lsp_commands(id, written);
        self.refresh_lsp_rows();
        self.request_redraw();
    }

    /// 处理「添加语言…」菜单中选中的 `language`：加一行，并弹出这一行的服务器菜单；没有内置
    /// 服务器的语言只能填写命令，直接进入输入框。
    pub(in crate::app) fn settings_add_lsp_language(&mut self, language: &'static Language) {
        if !self
            .settings
            .listed
            .lsp
            .iter()
            .any(|&(id, _)| id == language.id)
        {
            self.settings.listed.lsp.push((language.id, 0));
            self.refresh_lsp_rows();
        }
        let setting = Setting::LspCommand(language.id, 0);
        self.settings.selected = setting;
        self.settings_scroll_into_view();
        if winc_lsp::servers_for(language.id).next().is_some() {
            self.settings_open_menu(setting);
        } else {
            self.settings_start_editing(setting);
        }
        self.request_redraw();
    }

    /// 为语言 `id` 添加一个同时运行的服务器：在末尾加一行并弹出它的菜单。
    fn settings_add_lsp_server(&mut self, id: &'static str) {
        let slot = self.lsp_commands_for(id).map_or(1, Vec::len);
        if !self.settings.listed.lsp.contains(&(id, slot)) {
            self.settings.listed.lsp.push((id, slot));
            self.refresh_lsp_rows();
        }
        let setting = Setting::LspCommand(id, slot);
        self.settings.selected = setting;
        self.settings_scroll_into_view();
        self.settings_open_menu(setting);
        self.request_redraw();
    }

    /// 去掉语言 `id` 第 `slot` 个（非主）服务器的一行；已写入配置的同时从配置中删除。选中项移到
    /// 同一语言的上一行。
    fn settings_remove_lsp_server(&mut self, id: &'static str, slot: usize) {
        self.settings_forget_row(Setting::LspCommand(id, slot));
        self.settings.listed.lsp.retain(|&row| row != (id, slot));
        self.settings.selected = Setting::LspCommand(id, slot - 1);
        self.settings_commit_lsp(id, slot, None);
    }

    /// 移除语言 `id` 的主服务器：有同时运行的服务器时由下一个接替，没有时这种语言不再启动服务器
    /// （配置为空列表），这一行注明已关闭，在它的菜单中选择服务器或「恢复默认」即可恢复。
    fn settings_remove_lsp_primary(&mut self, id: &'static str) {
        let default = self.lsp_default_server(id).map(Server::command_line);
        let list = match self.lsp_commands_for(id) {
            Some(list) => list.clone(),
            None => default.iter().cloned().map(LspCommand::from).collect(),
        };
        let rest: Vec<LspCommand> = list.into_iter().skip(1).collect();
        self.settings_forget_row(Setting::LspCommand(id, 0));
        if !rest.is_empty() {
            // 后面的各行前移一行，原来的最后一行不再列出。
            let last = rest.len();
            self.settings_forget_row(Setting::LspCommand(id, last));
            self.settings.listed.lsp.retain(|&row| row != (id, last));
        }
        // 剩下的与不写配置时所用的服务器相同时不写配置，与选择该服务器相同。
        let fallback = self.lsp_fallback(id, default);
        self.write_lsp_commands(id, (Some(&rest) != fallback.as_ref()).then_some(rest));
        self.settings.selected = Setting::LspCommand(id, 0);
        self.set_focus(Focus::Settings);
        self.refresh_lsp_rows();
        // 已打开的这种语言的文件随即与不再使用的服务器解除关联。
        self.lsp_documents_changed();
        self.request_redraw();
    }

    /// 把语言 `id` 从列表中移除（服务器菜单中的「移除」）。只有未配置命令、内置服务器也未找到
    /// 的语言可以移除。
    ///
    /// 选中项移到原位置上的下一行（已是最后一行时为上一行），没有语言了就选中「添加语言…」。
    fn settings_remove_lsp_language(&mut self, id: &'static str) {
        let listed = &mut self.settings.listed.lsp;
        let Some(index) = listed.iter().position(|&(l, _)| l == id) else {
            return;
        };
        listed.retain(|&(l, _)| l != id);
        self.settings.selected = (listed.get(index).or(listed.last()))
            .map_or(Setting::AddLspLanguage, |&(next, slot)| {
                Setting::LspCommand(next, slot)
            });
        self.settings_forget_row(Setting::LspCommand(id, 0));
        self.set_focus(Focus::Settings);
        self.refresh_lsp_rows();
        let max = self.settings_layout().max_scroll();
        self.settings.scroll = self.settings.scroll.min(max);
        self.request_redraw();
    }

    /// 返回不写语言 `id` 的服务器命令时所用的命令：打开的目录在远端主机上时为全局的设置，否则
    /// （或全局没有写时）为内置的服务器 `default`。没有时返回 `None`。
    fn lsp_fallback(&self, id: &str, default: Option<String>) -> Option<Vec<LspCommand>> {
        let global = self.workspace_host().and(self.config.lsp_commands.get(id));
        global
            .cloned()
            .or_else(|| default.map(|default| vec![default.into()]))
    }

    /// 把语言 `id` 的服务器命令写成 `commands`，`None` 表示去掉这一项，改变时写回配置。
    ///
    /// 打开的目录在远端主机上时写入这台主机的 `lspCommands`，去掉后改用全局的设置，否则写入
    /// 全局的 `lsp.commands`。
    fn write_lsp_commands(&mut self, id: &str, commands: Option<Vec<LspCommand>>) {
        if let Some(host) = self.workspace_host() {
            self.update_host_at(host.as_str(), |host| {
                match commands {
                    Some(commands) => host.lsp_commands.insert(id.to_owned(), commands),
                    None => host.lsp_commands.remove(id),
                };
            });
            return;
        }
        let global = &mut self.config.lsp_commands;
        let changed = match commands {
            Some(commands) => global.insert(id.to_owned(), commands.clone()) != Some(commands),
            None => global.remove(id).is_some(),
        };
        if changed {
            self.save_config();
        }
    }

    /// 去掉打开的目录所在主机为语言 `id` 写的服务器命令（服务器菜单中的「使用全局设置」），这种
    /// 语言改用全局的设置。原来多出的各行不再列出。
    fn settings_use_global_lsp(&mut self, id: &'static str) {
        let count = self.lsp_commands_for(id).map_or(1, Vec::len);
        self.write_lsp_commands(id, None);
        let kept = self.lsp_commands_for(id).map_or(1, Vec::len).max(1);
        for slot in kept..count.max(1) {
            self.settings_forget_row(Setting::LspCommand(id, slot));
        }
        (self.settings.listed.lsp).retain(|&(row, slot)| row != id || slot < kept);
        self.settings.selected = Setting::LspCommand(id, 0);
        self.set_focus(Focus::Settings);
        self.refresh_lsp_rows();
        self.lsp_documents_changed();
        self.request_redraw();
    }

    /// 结束一行上的编辑和错误提示，用于移除这一行之前。
    fn settings_forget_row(&mut self, setting: Setting) {
        if matches!(&self.settings.editing, Some((s, _)) if *s == setting) {
            self.settings_cancel_field();
        }
        if matches!(&self.settings.error, Some((s, _)) if *s == setting) {
            self.settings.error = None;
        }
    }
}

/// 返回一种语言的服务器命令 `commands` 中第 `slot` 个，未配置时为 `None`。
fn configured(commands: Option<&Vec<LspCommand>>, slot: usize) -> Option<&String> {
    commands?.get(slot).map(|entry| &entry.line)
}

/// 返回检查结果 `check` 在名称下方的说明和提醒。
///
/// 说明为自定义命令 `custom` 本身，或找到的程序及其版本；查询版本失败时附错误输出的第一行，
/// 提醒为「无法运行」。找不到程序时没有说明，提醒为原因。
fn check_detail(custom: Option<&String>, check: &LspCheck) -> (String, Option<String>) {
    let program = match &check.program {
        Ok(program) => program,
        Err(reason) => return (custom.cloned().unwrap_or_default(), Some(reason.clone())),
    };
    let shown = custom
        .cloned()
        .unwrap_or_else(|| winc_editor::display_path(program, None));
    let joined = |detail: &str| t!("lsp-server-detail", path = shown.as_str(), detail = detail);
    match &check.version {
        VersionCheck::Skipped | VersionCheck::Passed(None) => (shown, None),
        VersionCheck::Passed(Some(version)) => (joined(version), None),
        VersionCheck::Failed(reason) => (joined(reason), Some(t!("lsp-cannot-run").to_owned())),
    }
}
