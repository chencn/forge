//! 需要的程序的 `install` 命令：从提示和插件页运行它，成功结束后重新查找它安装的程序。

use super::super::hidden::need_text;
use super::*;
use winc_layout::Setting;

impl App {
    /// 运行安装命令 `id`（完整标识），与从命令面板运行相同：权限、批准、输入和确认照常进行。
    /// 独立设置窗口交给编辑窗口，设置浮层先关闭，使终端和对话框可见。
    pub(in crate::app) fn run_install_command(&mut self, id: &str) {
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::RunPluginCommand(id.to_owned()));
            return;
        }
        self.close_settings();
        self.run_plugin_command_by_id(id);
    }

    /// 运行命令 `id`（完整标识），当前不能运行时提示原因，命令已不存在时什么也不做。
    pub(in crate::app) fn run_plugin_command_by_id(&mut self, id: &str) {
        let first = (self.contributions())
            .and_then(|all| all.command_ids.get(id)?.first())
            .copied();
        match first.and_then(|index| self.interface_command_or_need(index, PluginTarget::Active)) {
            Some(Ok(index)) => {
                self.run_plugin_command(index);
            }
            Some(Err((index, need))) => {
                let command = &self.plugin_commands()[index];
                let title = command.command.run.name.as_str();
                let message = t!("settings-plugin-command-gone", title = title);
                let reason = need_text(need, command, self.editor.languages());
                self.notify_optional(NoticeKind::Warning, message, Some(reason), None);
            }
            None => {}
        }
    }

    /// 点击了插件页「需要的程序」一行 `setting` 的「安装」。
    pub(in crate::app) fn run_required_install(&mut self, setting: Setting) {
        self.settings.selected = setting;
        let row = self.settings.listed.plugin_required_row(setting);
        if let Some(id) = row.and_then(|row| row.install.clone()) {
            self.run_install_command(&id);
        }
    }

    /// 插件页和需要的程序所在的目录：打开的项目，没有时是用户的主目录。
    pub(in crate::app) fn requires_dir(&self) -> Option<PathBuf> {
        (self.editor.root().map(Path::to_path_buf)).or_else(std::env::home_dir)
    }

    /// 安装命令 `command`（完整标识）成功结束后，在后台刷新 `folder` 所在主机上查找程序用的
    /// `PATH`，再重新查找以它为 `install` 的程序。`folder` 为 `None` 时用 [`App::requires_dir`]。
    pub(in crate::app) fn plugin_command_installed(
        &mut self,
        command: &str,
        folder: Option<PathBuf>,
    ) {
        let found = self
            .plugin_commands()
            .iter()
            .find(|item| item.id == command);
        let Some((plugin, local)) =
            found.map(|item| (item.plugin_id.clone(), item.command.id.clone()))
        else {
            return;
        };
        let named = |list: &[Requirement]| {
            list.iter()
                .any(|requirement| requirement.install.as_deref() == Some(local.as_str()))
        };
        let installed = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref());
        let index = installed.and_then(|catalog| {
            catalog.plugins.iter().position(|installed| {
                let Ok(manifest) = installed.manifest.as_ref() else {
                    return false;
                };
                !installed.overridden
                    && manifest.id == plugin
                    && (named(&manifest.requires)
                        || (manifest.commands.iter().chain(manifest.picker_commands()))
                            .any(|item| named(&item.requires)))
            })
        });
        let Some((needs, bins)) = index.and_then(|index| self.plugin_page_needs(index)) else {
            return;
        };
        let needs: Vec<Need> = (needs.iter())
            .filter(|need| need.install.as_deref() == Some(command))
            .cloned()
            .collect();
        if needs.is_empty() {
            return;
        }
        let Some(dir) = folder.or_else(|| self.requires_dir()) else {
            return;
        };
        self.link
            .shared
            .request(crate::winc::Request::ProgramsInstalled(
                self.link.key,
                dir.clone(),
            ));
        let root = self.editor.root().map(Path::to_path_buf);
        let formatter = self.format.formatter.clone();
        let command = command.to_owned();
        let work = move || {
            let place = ToolPlace::of(&dir);
            formatter.refresh_programs(&place);
            let wanted: Vec<Wanted> = needs.iter().map(|need| need.wanted.clone()).collect();
            let dirs = bins
                .as_deref()
                .map_or(ProgramDirs::None, ProgramDirs::Listed);
            let found = formatter.find_wanted(&place, (&dir, root.as_deref()), &wanted, dirs);
            RequiresFound::Installed(command, needs.into_iter().zip(found).collect())
        };
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginRequires(Box::new(work())));
            }),
            None => {
                self.receive_plugin_requires(work());
            }
        }
    }

    /// 其他窗口的安装命令在 `folder` 所在的主机上运行结束：在后台刷新那台主机上查找程序所用的
    /// `PATH`，再重新查找插件页的程序。
    pub(crate) fn receive_programs_installed(&mut self, folder: &Path) {
        let formatter = self.format.formatter.clone();
        let dir = folder.to_path_buf();
        let work = move || {
            formatter.refresh_programs(&ToolPlace::of(&dir));
            RequiresFound::Refreshed
        };
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginRequires(Box::new(work())));
            }),
            None => {
                self.receive_plugin_requires(work());
            }
        }
    }

    /// 处理安装命令 `command` 之后重新查找的结果：更新插件页，收起提示条上它的「安装」，
    /// 找到的程序说明已可用，仍找不到的程序提醒检查 `PATH`。
    pub(in crate::app) fn plugin_install_checked(
        &mut self,
        command: &str,
        found: Vec<(Need, Option<bool>)>,
    ) {
        self.look_up_plugin_requires(true);
        self.clear_missing_code_programs();
        for (need, found) in found {
            let action = NoticeAction::InstallRequired {
                command: command.to_owned(),
                url: need.url.clone(),
            };
            self.dismiss_notices_with(&action);
            let program = need.wanted.name();
            match found {
                Some(true) => {
                    self.flash(t!("settings-plugin-required-installed", program = program));
                }
                Some(false) => {
                    let message = t!("settings-plugin-required-still-missing", program = program);
                    self.notify(NoticeKind::Warning, message);
                }
                None => {}
            }
        }
    }
}
