//! 筛选作用于多个文件树条目的插件命令。

use winc_editor::{EntryKind, Workspace};

use super::*;

const TARGET_LIMIT: usize = 1000;

pub(super) struct TreeTargets {
    paths: Vec<PathBuf>,
    locations: Vec<MenuLocation>,
}

impl TreeTargets {
    pub(super) fn read(workspace: &Workspace) -> Option<Self> {
        let (paths, locations): (Vec<_>, Vec<_>) = workspace
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, _)| workspace.is_selected(*index))
            .take(TARGET_LIMIT + 1)
            .map(|(_, row)| {
                let location = match row.kind {
                    EntryKind::Dir => MenuLocation::Folder,
                    EntryKind::File => MenuLocation::File,
                };
                (row.path.clone(), location)
            })
            .unzip();
        (2..=TARGET_LIMIT)
            .contains(&paths.len())
            .then_some(Self { paths, locations })
    }

    fn command_target(&self) -> PluginTarget<'_> {
        PluginTarget::Multiple(&self.paths)
    }

    fn inputs<'a>(&'a self, app: &'a App, platform: Option<Platform>) -> Vec<MatchInput<'a>> {
        self.paths
            .iter()
            .zip(&self.locations)
            .map(|(path, location)| {
                let target = if *location == MenuLocation::Folder {
                    PluginTarget::Folder(path)
                } else {
                    PluginTarget::File(path)
                };
                app.interface_input(target, platform)
            })
            .collect()
    }
}

impl App {
    pub(super) fn multiple_plugin_menu_workspace(&self, menu: &MenuTarget) -> Option<&Workspace> {
        if !matches!(menu, MenuTarget::Tree(Some(_))) {
            return None;
        }
        self.editor
            .workspace
            .as_ref()
            .filter(|ws| ws.multi_selected())
    }

    pub(super) fn add_multiple_plugin_menu(
        &self,
        all: &Contributions,
        targets: &TreeTargets,
        items: &mut Vec<MenuEntry>,
    ) {
        let at = targets.command_target();
        let inputs = targets.inputs(self, self.plugin_command_context_at(at).platform());
        for &menu in &all.interface.menu_locations[targets.locations[0] as usize] {
            if self
                .multiple_plugin_menu_command(all, menu, targets, &inputs)
                .is_some()
            {
                items.push(MenuEntry::Item(MenuCommand::PluginContribution(menu), true));
            }
        }
    }

    pub(super) fn run_multiple_plugin_menu(&mut self, menu: usize, targets: &TreeTargets) {
        let at = targets.command_target();
        let command = self.contributions().and_then(|all| {
            let inputs = targets.inputs(self, self.plugin_command_context_at(at).platform());
            self.multiple_plugin_menu_command(all, menu, targets, &inputs)
        });
        if let Some(index) = command {
            self.run_plugin_command_with(index, at, self.alt_held());
        }
    }

    fn multiple_plugin_menu_command(
        &self,
        all: &Contributions,
        menu: usize,
        targets: &TreeTargets,
        inputs: &[MatchInput<'_>],
    ) -> Option<usize> {
        let entry = all.interface.menus.get(menu)?;
        let Target::Command(command) = entry.target else {
            return None;
        };
        let index = self.interface_command(command, targets.command_target())?;
        let command = &all.commands[index];
        if !command.needs_targets || command.needs_file || command.needs_name || command.needs_line
        {
            return None;
        }
        inputs
            .iter()
            .zip(&targets.locations)
            .all(|(input, location)| {
                all.interface.menu_locations[*location as usize]
                    .binary_search(&menu)
                    .is_ok()
                    && entry.when.matches(input)
            })
            .then_some(index)
    }
}
