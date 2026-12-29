//! 执行插件设置页菜单中的命令。

use super::*;
use crate::app::plugins::code::CodeProcessAction;
use winc_layout::{MarketDetailTab, PluginDoc};

impl App {
    pub(super) fn run_install_plugin_command(&mut self, command: MenuCommand) {
        match command {
            MenuCommand::PickPluginFolder => self.pick(Pick::PluginFolder),
            MenuCommand::PickPluginArchive => self.pick(Pick::PluginArchive),
            MenuCommand::InstallPluginGit => self.open_plugin_git_dialog(),
            MenuCommand::PickDevelopmentPluginFolder => self.pick(Pick::DevelopmentPluginFolder),
            MenuCommand::NewPlugin => self.open_new_plugin_dialog(false),
            MenuCommand::NewCodePlugin => self.open_new_plugin_dialog(true),
            MenuCommand::OpenPluginsFolder => self.open_plugins_folder(),
            _ => {}
        }
    }

    pub(super) fn run_plugin_menu_command(&mut self, command: MenuCommand, path: PathBuf) {
        match command {
            MenuCommand::OpenPluginFolder => self.open_plugin_folder(path),
            MenuCommand::UpdatePluginFromGit => self.update_plugin_from_git(&path),
            MenuCommand::ViewPluginOverview => self.open_plugin_doc(&path, PluginDoc::Overview),
            MenuCommand::ViewPluginReadme => self.open_plugin_doc(&path, PluginDoc::Readme),
            MenuCommand::ViewPluginChangelog => self.open_plugin_doc(&path, PluginDoc::Changelog),
            MenuCommand::RestartPluginProcess | MenuCommand::ShowPluginProcessLog => {
                let Some(plugin) = self.code_plugin_at(&path) else {
                    return;
                };
                let action = if command == MenuCommand::RestartPluginProcess {
                    CodeProcessAction::Restart
                } else {
                    CodeProcessAction::ShowLog
                };
                self.run_code_process_action(&plugin, action);
            }
            MenuCommand::RemovePlugin => self.ask_remove_plugin(&path),
            MenuCommand::ReportPlugin => self.open_report_plugin_dialog(&path),
            MenuCommand::PluginGrant(index, grant) => {
                self.change_plugin_permission(&path, index, grant)
            }
            _ => {}
        }
    }

    pub(super) fn run_community_plugin_command(&mut self, command: MenuCommand, index: usize) {
        match command {
            MenuCommand::InstallCommunityPlugin => self.install_community_plugin(index),
            MenuCommand::OpenCommunityPluginUrl => self.open_community_plugin_url(index),
            MenuCommand::ViewCommunityReadme => {
                self.open_market_doc(index, MarketDetailTab::Readme)
            }
            MenuCommand::ViewCommunityOverview => {
                self.open_market_doc(index, MarketDetailTab::Contents)
            }
            MenuCommand::ReportCommunityPlugin => self.open_report_community_plugin_dialog(index),
            _ => {}
        }
    }

    pub(super) fn run_plugin_target(&mut self, target: MenuTarget, command: MenuCommand) {
        match target {
            MenuTarget::InstallPlugin => self.run_install_plugin_command(command),
            MenuTarget::PluginCategory => {
                if let MenuCommand::PluginCategory(category) = command {
                    self.set_plugin_category(category);
                }
            }
            MenuTarget::Plugin(path) => self.run_plugin_menu_command(command, path),
            MenuTarget::CommunityPlugin(index) => self.run_community_plugin_command(command, index),
            MenuTarget::PluginChoice(row) => self.run_plugin_choice_command(command, row),
            MenuTarget::PluginInputChoice(field) => match command {
                MenuCommand::PluginChoice(index) => self.choose_plugin_input_option(field, index),
                MenuCommand::PluginPick(index) => self.run_discover_pick(index),
                _ => {}
            },
            _ => {}
        }
    }

    pub(in super::super) fn plugin_choice_menu_entries(
        &self,
        target: &MenuTarget,
    ) -> Vec<MenuEntry> {
        if let Some(entries) = self.discover_menu_entries(target) {
            return entries;
        }
        if *target == MenuTarget::PluginCategory {
            let categories = self.settings.listed.plugin_categories();
            return std::iter::once(None)
                .chain(categories.into_iter().map(Some))
                .map(|category| MenuEntry::Item(MenuCommand::PluginCategory(category), true))
                .collect();
        }
        let count = match target {
            MenuTarget::PluginChoice(row) => self
                .plugin_setting(*row)
                .map_or(0, |(_, setting)| setting.options.len()),
            MenuTarget::PluginInputChoice(field) => self
                .overlays
                .plugin_input
                .as_ref()
                .and_then(|dialog| dialog.fields.get(*field))
                .map_or(0, |field| field.spec.options.len()),
            MenuTarget::Snippet(_) => return self.snippet_menu_entries(),
            MenuTarget::PluginOverflow => return self.plugin_overflow_menu_entries(),
            _ => 0,
        };
        (0..count)
            .map(|index| MenuEntry::Item(MenuCommand::PluginChoice(index), true))
            .collect()
    }

    fn run_plugin_choice_command(&mut self, command: MenuCommand, row: Setting) {
        match command {
            MenuCommand::PluginChoice(index) => self.choose_plugin_value(row, index),
            MenuCommand::PluginPick(index) => self.run_discover_pick(index),
            _ => {}
        }
    }
}
