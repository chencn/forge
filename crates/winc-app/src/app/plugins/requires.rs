//! 插件需要的程序（`requires`）：在用户运行命令、将要使用插件的格式化、修复和语言服务器，以及
//! 打开插件页时查找，找不到时提示。查找只确认程序或文件存在，不运行程序。
//!
//! 命令在它运行的主机上查找（本机、WSL 发行版或远端主机），结果送回后按原来的目标和输入继续
//! 运行。用户发起的运行每次都提示，保存时自动运行的命令和工具在本次会话中对每个程序和项目只
//! 提示一次。

use std::collections::BTreeSet;

use winc_config::plugin::{Platform, Requirement, Wanted};
use winc_editor::format::{Formatter, ProgramDirs, ToolPlace};

use super::*;

mod install;
pub(in crate::app) mod page;

/// 一项需要的程序，引用的设置已按当前值代入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Need {
    /// 查找的对象，提示和插件页显示它的名称。
    pub(crate) wanted: Wanted,
    /// 清单中的说明，已翻译。
    pub(crate) message: Option<String>,
    /// 安装或帮助页面的 `https://` 地址。
    pub(crate) url: Option<String>,
    /// 引用设置的项所引用的设置，程序名写在清单中时为 `None`。
    pub(crate) setting: Option<FromSetting>,
    /// 安装该程序的命令的完整标识，清单没有写 `install` 时为 `None`。
    pub(crate) install: Option<String>,
}

/// 需要的程序所引用的设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FromSetting {
    /// 声明设置的插件的标识。
    pub(crate) plugin: String,
    /// 设置的键。
    pub(crate) key: String,
    /// 设置的标题。
    pub(crate) title: String,
    /// 设置是否有值。没有值时查找的是 `fallback`。
    pub(crate) set: bool,
}

/// 一组需要的程序。
pub(in crate::app) type Needs = Arc<[Need]>;

/// 一项需要的程序及其引用的设置，查找前按运行主机的系统换成 [`Need`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Required {
    requirement: Requirement,
    /// `program` 引用的设置的当前值，`program` 是程序名时为空文字。
    value: String,
    /// `program` 引用的设置，`program` 是程序名时为 `None`。
    setting: Option<FromSetting>,
    /// 安装该程序的命令的完整标识。
    install: Option<String>,
}

/// 插件和命令需要的程序，见 [`Required`]。
pub(in crate::app) type Requires = Arc<[Required]>;

/// 记下需要的程序 `requires` 引用的插件 `owner` 的设置及其在 `values` 中的当前值。
pub(in crate::app) fn required(
    requires: &[Requirement],
    owner: &Plugin,
    values: &BTreeMap<String, String>,
) -> Requires {
    (requires.iter())
        .map(|requirement| {
            let value = (requirement.setting.as_deref())
                .and_then(|key| values.get(key).cloned())
                .unwrap_or_default();
            let setting = requirement.setting.as_deref().map(|key| FromSetting {
                plugin: owner.id.clone(),
                key: key.to_owned(),
                title: (owner.settings.iter().find(|setting| setting.key == key))
                    .map_or_else(|| key.to_owned(), |setting| setting.title.clone()),
                set: !value.trim().is_empty(),
            });
            let install = (requirement.install.as_deref()).map(|id| format!("{}.{id}", owner.id));
            Required {
                requirement: requirement.clone(),
                value,
                setting,
                install,
            }
        })
        .collect()
}

/// 把需要的程序换成在系统 `platform` 的主机上查找的对象。引用的设置为空、在该系统上又没有
/// 可查找的程序的项无需查找，不在结果中。
pub(in crate::app) fn needs(requires: &[Required], platform: Option<Platform>) -> Needs {
    let found = requires.iter().filter_map(|required| {
        let Required {
            requirement,
            value,
            setting,
            install,
        } = required;
        Some(Need {
            wanted: requirement.wanted(|_| Some(value), platform)?,
            message: requirement.message.clone(),
            url: requirement.url.clone(),
            setting: setting.clone(),
            install: install.clone(),
        })
    });
    found.collect()
}

/// 在 `place` 上查找 `needs`，返回第一个确认找不到的项。无法查询的项不阻止运行。`dir` 是该位置
/// 上开始查找项目目录 `dirs` 的目录，相对路径相对于项目目录 `root`，见 [`Formatter::find_wanted`]。
/// 要访问文件或等待远端应答，在后台线程调用。
pub(in crate::app) fn first_missing(
    formatter: &Formatter,
    (place, dir, root): (&ToolPlace, &Path, Option<&Path>),
    needs: &[Need],
    dirs: ProgramDirs<'_>,
) -> Option<Need> {
    let wanted: Vec<Wanted> = needs.iter().map(|need| need.wanted.clone()).collect();
    let found = formatter.find_wanted(place, (dir, root), &wanted, dirs);
    let missing = needs
        .iter()
        .zip(found)
        .find(|(_, found)| *found == Some(false));
    missing.map(|(need, _)| need.clone())
}

/// 找不到需要的程序 `need` 时提示的消息，写出查找的程序名或路径。
pub(crate) fn missing_text(need: &Need) -> String {
    t!(
        "settings-plugin-required-missing",
        program = need.wanted.name()
    )
}

/// 返回找不到需要的程序 `need` 时提示条上的按钮：程序取自有值的插件设置时打开这个设置，否则
/// `install` 命令存在（`installable`）时运行它，没有时有地址就在浏览器中打开安装页面。
fn missing_action(need: &Need, installable: bool) -> Option<NoticeAction> {
    match need.setting.as_ref().filter(|setting| setting.set) {
        Some(setting) => {
            let found = (setting.plugin.clone(), setting.key.clone());
            Some(NoticeAction::ShowPluginSetting(Box::new(found)))
        }
        None => match need.install.clone().filter(|_| installable) {
            Some(command) => Some(NoticeAction::InstallRequired {
                command,
                url: need.url.clone(),
            }),
            None => need.url.clone().map(NoticeAction::OpenUrl),
        },
    }
}

/// 在文件 `path` 所在的主机上查找格式化或修复工具的插件需要的程序，返回第一个找不到的项。与查找
/// 工具本身相同，先查工具的 `localBin` 列出的目录，没有列出时查项目中的默认目录，再查 `PATH`。
/// 相对路径相对于打开的目录 `root`。
pub(in crate::app) fn tool_missing(
    formatter: &Formatter,
    (path, root): (&Path, Option<&Path>),
    needs: &[Need],
    bins: Option<&[String]>,
) -> Option<Need> {
    let dir = path.parent().unwrap_or(path);
    let dirs = bins.map_or(ProgramDirs::Default, ProgramDirs::Listed);
    first_missing(formatter, (&ToolPlace::of(dir), dir, root), needs, dirs)
}

/// 在语言服务器的目录 `dir` 所在的主机上查找插件需要的程序，返回第一个找不到的项。与查找服务器
/// 本身相同，先查 `localBin` 列出的目录，再查 `PATH`。
pub(in crate::app) fn server_missing(
    formatter: &Formatter,
    dir: &Path,
    needs: &[Need],
    bins: Option<&[String]>,
) -> Option<Need> {
    let dirs = bins.map_or(ProgramDirs::None, ProgramDirs::Listed);
    first_missing(formatter, (&ToolPlace::of(dir), dir, None), needs, dirs)
}

/// 运行命令前查找需要的程序时等待结果的命令，结果送回后按原来的方式继续。
enum Resume {
    /// 用户运行的命令：继续询问输入、确认、保存并运行。
    Run {
        target: OwnedPluginTarget,
        force_dialog: bool,
        overrides: BTreeMap<String, ResolvedInput>,
    },
    /// 保存文档后自动运行的命令。
    Save(DocumentId),
}

/// 等待查找结果的插件命令。
struct Pending {
    command: PluginCommand,
    root: Option<PathBuf>,
    resume: Resume,
    request: u64,
}

impl Pending {
    /// 是否为命令 `command`（完整标识）在按钮按下时会取消的等待：用户运行的命令，或保存当前
    /// 文档 `active` 后自动运行的命令。保存其他文档后自动运行的命令不算。
    fn of_button(&self, command: &str, active: Option<DocumentId>) -> bool {
        self.command.id == command
            && match self.resume {
                Resume::Run { .. } => true,
                Resume::Save(id) => Some(id) == active,
            }
    }
}

/// 后台查找的结果。
#[derive(Debug)]
pub(crate) enum RequiresFound {
    /// 命令需要的程序：请求编号，以及第一个找不到的程序。
    Command(u64, Option<Need>),
    /// 插件页列出的程序：请求编号，以及各项是否找到。
    Page(u64, Vec<Option<bool>>),
    /// 带 `discover` 的选项菜单查找到的一部分。
    Discover(super::discover::DiscoverFound),
    /// 安装命令（完整标识）成功结束后重新查找的结果：该命令安装的各个程序及其是否找到。
    Installed(String, Vec<(Need, Option<bool>)>),
    /// 快速打开面板的来源列出的候选项。
    Picker(super::pickers::PickerFound),
    /// 其他窗口的安装命令结束后，本窗口已刷新查找程序所用的 `PATH`。
    Refreshed,
}

/// 一个窗口中查找需要的程序的状态。
#[derive(Default)]
pub(in crate::app) struct RequireRuns {
    /// 等待查找结果的命令。
    pending: Vec<Pending>,
    /// 已发出的请求数，用作下一个请求的编号。
    requests: u64,
    /// 已找到全部需要的程序、正在继续运行的命令的完整标识。
    passed: Option<String>,
    /// 本次会话中已提示过的程序和项目，自动运行时不再提示。
    notified: BTreeSet<(String, Option<PathBuf>)>,
    /// 插件页的查找。
    page: page::PageLookup,
    /// 为 `Some` 时命令的查找结果存在这里，由测试在需要时送回。
    #[cfg(test)]
    pub(in crate::app) held: Option<Vec<RequiresFound>>,
}

impl RequireRuns {
    /// 命令 `command`（完整标识）是否有按钮按下时会取消的等待（见 [`Pending::of_button`]），
    /// 当前文档为 `active`。
    pub(super) fn waiting(&self, command: &str, active: Option<DocumentId>) -> bool {
        self.pending
            .iter()
            .any(|item| item.of_button(command, active))
    }

    /// 取消命令 `command`（完整标识）在按钮按下时会取消的等待，这些命令不再运行，当前文档为
    /// `active`。返回是否有这样的等待。
    pub(super) fn cancel(&mut self, command: &str, active: Option<DocumentId>) -> bool {
        let before = self.pending.len();
        self.pending.retain(|item| !item.of_button(command, active));
        self.pending.len() < before
    }

    /// 取消全部等待查找结果的命令，这些命令不再运行。
    pub(super) fn cancel_all(&mut self) {
        self.pending.clear();
    }
}

impl App {
    /// 运行 `command` 前查找它需要的程序。
    ///
    /// 不需要程序或刚找到全部程序时返回 `Ok`。否则在后台开始查找并返回 `Err(true)`，找到后按
    /// `target`、`force_dialog` 和 `overrides` 继续运行，有程序找不到时提示，命令不运行。目标为
    /// 当前文档时固定为开始查找时的当前标签，结果送回时这个标签已关闭则提示，命令不运行。
    pub(in crate::app) fn plugin_requires(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        force_dialog: bool,
        overrides: &BTreeMap<String, ResolvedInput>,
    ) -> Result<(), bool> {
        let runs = &mut self.plugin_runtime.command_runs.requires;
        if runs.passed.take_if(|id| *id == command.id).is_some() {
            return Ok(());
        }
        // 查找期间用户可能切换标签，命令仍作用于开始查找时的当前文档。
        let target = match (target, self.editor.active()) {
            (PluginTarget::Active, Some(doc)) => PluginTarget::Tab(doc.id),
            _ => target,
        };
        let resume = Resume::Run {
            target: OwnedPluginTarget::from_target(target),
            force_dialog,
            overrides: overrides.clone(),
        };
        self.look_up_command_needs(command, target, resume)
    }

    /// 保存文档 `id` 后自动运行 `command` 前查找它需要的程序，含义同 [`App::plugin_requires`]。
    pub(in crate::app) fn plugin_save_requires(
        &mut self,
        command: &PluginCommand,
        id: DocumentId,
    ) -> Result<(), bool> {
        self.look_up_command_needs(command, PluginTarget::Tab(id), Resume::Save(id))
    }

    fn look_up_command_needs(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        resume: Resume,
    ) -> Result<(), bool> {
        let needs = needs(
            &command.required,
            self.plugin_command_context_at(target).platform(),
        );
        if needs.is_empty() {
            return Ok(());
        }
        let Some((place, dir)) = self.plugin_command_host(command, target) else {
            return Ok(());
        };
        let root = (self.plugin_command_context_at(target).root()).map(Path::to_path_buf);
        let runs = &mut self.plugin_runtime.command_runs.requires;
        runs.requests += 1;
        let request = runs.requests;
        runs.pending.push(Pending {
            command: command.clone(),
            root: self.editor.root().map(Path::to_path_buf),
            resume,
            request,
        });
        let formatter = self.format.formatter.clone();
        let bins = command.bins.clone();
        let work = move || {
            let dirs = bins
                .as_deref()
                .map_or(ProgramDirs::None, ProgramDirs::Listed);
            let missing = first_missing(&formatter, (&place, &dir, root.as_deref()), &needs, dirs);
            RequiresFound::Command(request, missing)
        };
        match self.link.proxy.clone() {
            Some(proxy) => {
                winc_editor::background::spawn_blocking(move || {
                    let _ = proxy.send_event(UserEvent::PluginRequires(Box::new(work())));
                });
                Err(true)
            }
            #[cfg(test)]
            None if self.plugin_runtime.command_runs.requires.held.is_some() => {
                let held = self.plugin_runtime.command_runs.requires.held.as_mut();
                held.into_iter().for_each(|held| held.push(work()));
                Err(true)
            }
            None => Err(self.receive_plugin_requires(work())),
        }
    }

    /// 处理后台查找的结果，返回命令是否已继续运行或已提示。
    pub(in crate::app) fn receive_plugin_requires(&mut self, done: RequiresFound) -> bool {
        let (request, missing) = match done {
            RequiresFound::Command(request, missing) => (request, missing),
            RequiresFound::Page(request, found) => {
                self.plugin_page_requires_found(request, found);
                return false;
            }
            RequiresFound::Discover(found) => {
                self.receive_discovered(found);
                return false;
            }
            RequiresFound::Installed(command, found) => {
                self.plugin_install_checked(&command, found);
                return false;
            }
            RequiresFound::Picker(found) => {
                self.receive_picker_items(found);
                return false;
            }
            RequiresFound::Refreshed => {
                self.look_up_plugin_requires(true);
                self.clear_missing_code_programs();
                return false;
            }
        };
        let runs = &mut self.plugin_runtime.command_runs.requires;
        let Some(at) = runs.pending.iter().position(|item| item.request == request) else {
            return false;
        };
        let Pending {
            command,
            root,
            resume,
            ..
        } = runs.pending.remove(at);
        let commands = self.plugin_commands();
        let Some(index) = commands.iter().position(|item| *item == command) else {
            return false;
        };
        if root.as_deref() != self.editor.root() {
            return false;
        }
        let started = match (missing, resume) {
            (Some(need), Resume::Run { .. }) => {
                self.notify_blocked_command(&need, &command);
                true
            }
            (Some(need), Resume::Save(_)) => {
                let key = (need.wanted.name().to_owned(), root);
                if self
                    .plugin_runtime
                    .command_runs
                    .requires
                    .notified
                    .insert(key)
                {
                    self.notify_blocked_command(&need, &command);
                }
                true
            }
            (
                None,
                Resume::Run {
                    target,
                    force_dialog,
                    overrides,
                },
            ) => {
                let at = target.as_target();
                if let Some(id) = at.tab()
                    && self.editor.document(id).is_none()
                {
                    let title = command.command.run.name.as_str();
                    let message = t!("settings-plugin-command-document-closed", title = title);
                    self.notify(NoticeKind::Warning, message.to_owned());
                    self.request_redraw();
                    return true;
                }
                self.plugin_runtime.command_runs.requires.passed = Some(command.id.clone());
                let started =
                    self.run_plugin_command_with_overrides(index, at, force_dialog, &overrides);
                self.plugin_runtime.command_runs.requires.passed = None;
                started
            }
            // 查找结束后开始的运行同样记为由保存该文档触发。
            (None, Resume::Save(id)) => match self.editor.document(id) {
                Some(doc) => self.starting_for_save(doc.path.clone(), |app| {
                    let target = PluginTarget::Tab(id);
                    app.execute_plugin_command_now(&command, target, &BTreeMap::new(), true)
                }),
                None => false,
            },
        };
        self.request_redraw();
        started
    }

    /// 提示找不到需要的程序 `need`：消息写出查找的程序或路径，清单中的说明显示在下方，按钮见
    /// [`missing_action`]。
    pub(crate) fn notify_missing_program(&mut self, need: &Need) {
        let message = missing_text(need);
        let action = missing_action(need, self.install_exists(need.install.as_deref()));
        self.notify_optional(NoticeKind::Warning, message, need.message.clone(), action);
    }

    /// 提示命令 `command` 因找不到需要的程序 `need` 而没有运行：消息写出插件、命令和程序，其余
    /// 同 [`App::notify_missing_program`]。
    fn notify_blocked_command(&mut self, need: &Need, command: &PluginCommand) {
        let message = t!(
            "settings-plugin-required-blocked",
            title = command.command.run.name.as_str(),
            plugin = &*command.source,
            program = need.wanted.name()
        );
        let action = missing_action(need, self.install_exists(need.install.as_deref()));
        self.notify_optional(NoticeKind::Warning, message, need.message.clone(), action);
    }

    /// 安装命令 `id`（完整标识）是否是当前存在、支持运行主机系统的插件命令。独立设置窗口把命令
    /// 交给编辑窗口运行，不知道那里的主机，只看命令是否存在。
    pub(in crate::app) fn install_exists(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| {
            let platform = program_platform(self.plugin_folder());
            self.plugin_commands().iter().any(|command| {
                command.id == id
                    && (self.is_settings_window() || matches_platform(command.platforms, platform))
            })
        })
    }

    /// 打开标识为 `plugin` 的插件的设置页，滚动到键为 `key` 的设置并选中它。设置已不存在时只
    /// 打开插件页，插件已不存在时不做任何事。
    pub(in crate::app) fn show_plugin_setting(&mut self, plugin: &str, key: &str) {
        let catalog = (self.plugins.as_ref()).and_then(|plugins| plugins.catalog.as_ref());
        let found = catalog.and_then(|catalog| {
            (catalog.plugins.iter().enumerate()).find_map(|(index, installed)| {
                let manifest = installed.manifest.as_ref().ok()?;
                (manifest.id == plugin && !installed.overridden).then_some((index, manifest))
            })
        });
        let Some((index, manifest)) = found else {
            return;
        };
        let setting = (manifest.settings.iter().enumerate())
            .find(|(_, setting)| setting.key == key)
            .map(|(row, setting)| {
                Setting::PluginValue(index, row, setting.kind, SettingsPage::Plugins)
            });
        self.open_plugin_search_hit(setting.unwrap_or(Setting::Plugin(index)));
    }

    /// 同 [`App::notify_missing_program`]，但本次会话中每个程序和项目只提示一次：用于自动运行的
    /// 工具和命令，不在每次保存时重复提示。
    pub(crate) fn notify_missing_program_once(&mut self, need: &Need) {
        let key = (
            need.wanted.name().to_owned(),
            self.editor.root().map(Path::to_path_buf),
        );
        if self
            .plugin_runtime
            .command_runs
            .requires
            .notified
            .insert(key)
        {
            self.notify_missing_program(need);
        }
    }
}
