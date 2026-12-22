//! 插件设置页「需要的程序」一组：打开插件页和插件的设置改变时，在后台查找插件和各命令需要的
//! 程序，先列出「正在查找」，结果送回后更新，不阻塞绘制。

use winc_config::plugin;

use super::super::contributions::plugin_bins;
use super::*;
use crate::layout::{RequiredListed, RequiredParts, RequiredRow, RequiredStatus, SettingRow};

/// 插件页查找需要的程序的状态。
#[derive(Default)]
pub(in crate::app) struct PageLookup {
    /// 最近一次查找的请求编号，较早的结果送回时丢弃。
    request: u64,
    /// 最近一次查找的插件序号、查找所在的目录和需要的程序，都相同时不重新查找。
    asked: Option<(usize, Option<PathBuf>, Needs)>,
}

impl App {
    /// 列出插件页所示插件需要的程序并在后台查找。`force` 为假时，插件、目录和需要的程序都与
    /// 上次相同则保留已有的结果。
    ///
    /// 程序在项目所在的主机上查找（没有项目时在本机），先查插件各工具 `localBin` 列出的目录，
    /// 再查 `PATH`。
    pub(in crate::app) fn look_up_plugin_requires(&mut self, force: bool) {
        let page = self.active_plugin_detail_index();
        let listed = page.and_then(|index| Some((index, self.plugin_page_needs(index)?)));
        let Some((index, (needs, bins))) = listed else {
            self.settings.listed.plugin_required = None;
            self.plugin_runtime.command_runs.requires.page.asked = None;
            return;
        };
        let dir = self.requires_dir();
        let asked = Some((index, dir.clone(), Arc::clone(&needs)));
        let runs = &mut self.plugin_runtime.command_runs.requires;
        if !force && runs.page.asked == asked {
            return;
        }
        runs.page.asked = asked;
        runs.requests += 1;
        runs.page.request = runs.requests;
        let request = runs.requests;
        let status = match dir {
            Some(_) => RequiredStatus::Checking,
            None => RequiredStatus::Unknown,
        };
        let rows = (needs.iter())
            .map(|need| RequiredRow {
                name: need.wanted.name().to_owned(),
                setting: need.setting.as_ref().map(|setting| match setting.set {
                    true => t!(
                        "settings-plugin-required-set",
                        setting = setting.title.as_str()
                    ),
                    false => t!(
                        "settings-plugin-required-fallback",
                        setting = setting.title.as_str(),
                        program = need.wanted.name()
                    ),
                }),
                message: need.message.clone(),
                url: need.url.clone(),
                install: need
                    .install
                    .clone()
                    .filter(|id| self.install_exists(Some(id))),
                status,
            })
            .collect();
        let listed = RequiredListed {
            plugin: index,
            rows,
        };
        self.settings.listed.plugin_required = (!needs.is_empty()).then_some(listed);
        self.settings.cache = None;
        self.request_redraw();
        let Some(dir) = dir.filter(|_| !needs.is_empty()) else {
            return;
        };
        let formatter = self.format.formatter.clone();
        let work = move || {
            let place = ToolPlace::of(&dir);
            let wanted: Vec<Wanted> = needs.iter().map(|need| need.wanted.clone()).collect();
            let dirs = bins
                .as_deref()
                .map_or(ProgramDirs::None, ProgramDirs::Listed);
            RequiresFound::Page(
                request,
                formatter.find_wanted(&place, (&dir, None), &wanted, dirs),
            )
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

    /// 返回插件 `index` 和它的各命令需要的程序（同一程序只列一次，设置引用按当前值代入），以及
    /// 先于 `PATH` 查找的目录。
    pub(super) fn plugin_page_needs(&self, index: usize) -> Option<(Needs, Bins)> {
        let installed = self.plugin_at(index)?;
        let manifest = installed.manifest.as_ref().ok()?;
        let mut list = manifest.requires.clone();
        for requirement in manifest
            .commands
            .iter()
            .flat_map(|command| &command.requires)
        {
            if !list.iter().any(|item| item.program == requirement.program) {
                list.push(requirement.clone());
            }
        }
        let saved = (installed.owns_values())
            .then(|| self.config.plugins_settings.get(&manifest.id))
            .flatten();
        let values: BTreeMap<_, _> = (manifest.settings.iter())
            .map(|setting| {
                (
                    setting.key.clone(),
                    plugin::setting_text(setting.value(saved)),
                )
            })
            .collect();
        let platform = program_platform(self.editor.root());
        let mut unique: Vec<Need> = Vec::new();
        for need in needs(&required(&list, manifest, &values), platform).iter() {
            if !unique.iter().any(|item| item.wanted == need.wanted) {
                unique.push(need.clone());
            }
        }
        Some((unique.into(), plugin_bins(manifest)))
    }

    /// 更新插件页的查找结果，`found` 与列出的行一一对应。
    pub(in crate::app) fn plugin_page_requires_found(
        &mut self,
        request: u64,
        found: Vec<Option<bool>>,
    ) {
        if request != self.plugin_runtime.command_runs.requires.page.request {
            return;
        }
        let Some(listed) = self.settings.listed.plugin_required.as_mut() else {
            return;
        };
        for (row, found) in listed.rows.iter_mut().zip(found) {
            row.status = match found {
                Some(true) => RequiredStatus::Found,
                Some(false) => RequiredStatus::Missing,
                None => RequiredStatus::Unknown,
            };
        }
        self.settings.cache = None;
        self.request_redraw();
    }

    /// 返回插件页「需要的程序」一行 `row` 中 (`x`, `y`) 处的「安装方法…」链接或「安装」。
    pub(in crate::app) fn plugin_required_link_at(
        &self,
        row: &SettingRow,
        x: f32,
        y: f32,
    ) -> Option<SettingsPart> {
        let item = self.settings.listed.plugin_required_row(row.setting)?;
        let renderer = self.frame.renderer.as_ref();
        let font = cpui_render::Font::ui(self.fonts.ui_small);
        let measure = |text: &str| renderer.map_or(0.0, |r| r.font_system().measure(font, text));
        let parts = RequiredParts::new(row.row, item, measure);
        if parts.link.is_some_and(|link| link.contains(x, y)) {
            return Some(SettingsPart::Link(row.setting));
        }
        (parts.install.is_some_and(|install| install.contains(x, y)))
            .then_some(SettingsPart::RequiredInstall(row.setting))
    }

    /// 返回插件页「需要的程序」一行 `setting` 显示的安装页面地址。
    pub(in crate::app) fn plugin_required_url(&self, setting: Setting) -> Option<String> {
        let row = self.settings.listed.plugin_required_row(setting)?;
        row.link().map(str::to_owned)
    }
}
