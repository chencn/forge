//! 插件按钮与命令不显示的原因。决定显示与否的各处判断直接给出这些原因，插件设置页据此说明
//! 每个按钮和命令为何不显示。

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use winc_config::Json;
use winc_config::plugin::{Platform, Platforms, When};

use super::*;
use winc_keymap::Action;

/// 显示条件 `when` 中不成立的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Clause {
    /// `settings`：插件设置的当前值不在条件之中。
    Settings,
    /// `remote`：项目是否在远端与条件不符。
    Remote,
    /// `platforms`：运行命令的主机的系统不在条件之中。
    Platforms,
    /// `languages`：目标文档的语言不在条件之中。
    Languages,
    /// `extensions`：目标文件的扩展名不在条件之中。
    Extensions,
    /// `fileNames`：目标文件名不在条件之中。
    FileNames,
    /// `projectFiles`：项目中没有条件列出的路径。
    ProjectFiles,
    /// `gitHosts`：项目所在仓库的远程主机不匹配条件。
    GitHosts,
}

/// 命令在当前目标处不能运行的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Need {
    /// 命令引用 Git 变量，当前不在提供这些值的 Git 菜单中。
    Git,
    /// 命令引用目标文件，当前没有目标文件。
    File,
    /// 命令引用选中的多个文件，当前没有这样的目标。
    Targets,
    /// 命令读取或替换选中的文本，当前没有选中文本。
    Selection,
    /// 命令读取或写入文本文档，当前没有文本文档。
    Document,
    /// 命令读取围栏代码块，目标不是 Markdown 文档。
    Markdown,
    /// 命令引用光标或选区的行号或列号，当前没有打开的文件。
    Line,
    /// 命令引用项目目录，当前没有打开项目。
    Root,
    /// 命令引用运行主机的系统，系统尚未识别。
    HostOs,
    /// 命令引用运行主机的处理器架构，架构尚未识别。
    HostArch,
    /// 命令引用插件目录，只能在本机运行，当前项目在其他主机上。
    Local,
    /// 命令不支持运行主机的系统。
    Platform,
    /// 命令的显示条件中有一项不成立。
    When(Clause),
}

/// 按钮或命令显示的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Shown {
    /// 按钮显示在栏上。
    Bar,
    /// 按钮收在工具栏的「更多」菜单中。
    More,
    /// 命令可以在命令面板中运行。
    Palette,
}

/// 插件未开启的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Blocked {
    /// 同一标识的开发插件覆盖了本插件。
    Overridden,
    /// 另一个已安装的插件使用相同的标识。
    Duplicate,
    /// 清单无法读取。
    Manifest,
    /// 市场已封禁此提交。
    Revoked,
    /// 插件要求的 Winc 版本与当前版本不符。
    Incompatible,
    /// 插件尚未批准，或新版本申请的权限尚未批准。
    NotApproved,
    /// 项目的插件开关尚未读取。
    ProjectLoading,
    /// 插件全局开启，在当前项目中关闭。
    ProjectOff,
    /// 插件全局关闭，项目请求开启而用户没有允许。
    ProjectPending,
    /// 插件没有开启。
    Off,
}

/// 插件按钮或命令当前不显示的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Hidden {
    /// 命令运行的程序不在插件的权限内。
    Permission,
    /// 同一标识的前一个命令已占用全部适用系统。
    Repeated,
    /// 按钮的目标不存在。
    Target,
    /// 按钮的目标不支持运行主机的系统，参数为目标适用的系统。
    Platform(Platforms),
    /// 插件在这一栏的按钮超过上限。
    Limit,
    /// 当前标签不是可以显示插件按钮的文档。
    NoDocument,
    /// 显示条件中有一项不成立。
    When(Clause),
    /// 按钮运行的命令不能运行，参数为命令的序号和原因。
    Command(usize, Need),
    /// 按钮运行的内置命令当前不可用。
    Action(Action),
    /// 当前不能插入代码片段。
    Snippet,
    /// 这一栏已显示满更靠前的插件按钮。
    Full,
    /// 栏上没有足够的空间。
    NoRoom,
    /// 另一个窗格显示在前台。
    OtherPane,
    /// 状态栏已隐藏。
    StatusBarOff,
    /// 侧栏没有显示文件视图。
    SidebarOff,
}

/// 返回插件未开启的原因，插件已开启时为 `None`。
pub(super) fn blocked(
    plugin: &InstalledPlugin,
    state: &State,
    global: &BTreeMap<String, bool>,
    project: Option<&ProjectPlugins>,
) -> Option<Blocked> {
    if plugin.overridden {
        return Some(Blocked::Overridden);
    }
    let Ok(manifest) = &plugin.manifest else {
        return Some(Blocked::Manifest);
    };
    if plugin.duplicate.is_some() {
        return Some(Blocked::Duplicate);
    }
    if !plugin.development
        && (state
            .plugin_source(&manifest.id)
            .and_then(winc_config::PluginSource::registry_status)
            == Some(&winc_config::RegistryStatus::Blocked)
            || super::risks::is_blocked(&manifest.id, state.plugin_source(&manifest.id)))
    {
        return Some(Blocked::Revoked);
    }
    if !manifest.compatible {
        return Some(Blocked::Incompatible);
    }
    let global_set = global.contains_key(&manifest.id);
    let global = global.get(&manifest.id).copied().unwrap_or(false);
    let requested = project.and_then(|project| {
        let active = project.active.get(&manifest.id)?;
        Some((&project.root, *active))
    });
    // 没有任何一处要求开启的插件只是未开启，是否批准过与它不显示无关。
    let loading = project.is_some_and(|project| !project.loaded);
    if !global && !loading && !matches!(requested, Some((_, true))) {
        return Some(Blocked::Off);
    }
    // 官方插件自动安装时的批准只用于其工具，不能直接放行项目的启用请求。
    let tools_only_approval = official::provides(plugin, state) && !global_set;
    let key = plugin.approval_key(&manifest.id);
    if tools_only_approval
        || state
            .plugin_grants(key, &manifest.version, &manifest.permissions)
            .is_none()
    {
        return Some(Blocked::NotApproved);
    }
    if loading {
        return Some(Blocked::ProjectLoading);
    }
    match requested {
        Some((root, true)) => {
            let key = project_switch_key(root, &manifest.id);
            let allowed = global
                || state.command_approved(
                    &key,
                    &project_allowed(
                        &plugin.folder,
                        plugin.development,
                        &manifest.version,
                        &manifest.permissions,
                    ),
                );
            (!allowed).then_some(Blocked::ProjectPending)
        }
        Some((_, false)) if global => Some(Blocked::ProjectOff),
        None if global => None,
        _ => Some(Blocked::Off),
    }
}

/// 项目启用决定与已批准的插件实例一致；旧的无身份 `on` 需重新确认。
pub(super) fn project_allowed(
    folder: &Path,
    development: bool,
    version: &str,
    permissions: &[Permission],
) -> String {
    let scope = Json::Array(vec![
        Json::Bool(development),
        Json::String(version.to_owned()),
        Json::Array(permissions.iter().map(Permission::to_json).collect()),
    ]);
    let mut hash = Sha256::new();
    hash.update(folder.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(scope.compact());
    format!("on:{:x}", hash.finalize())
}

/// 返回记录用户是否允许项目 `root` 开启插件 `id` 的键。项目设置来自目录中的文件，开启用户已
/// 关闭的插件须经用户同意。
pub(super) fn project_switch_key(root: &Path, id: &str) -> PathBuf {
    root.join(".winc").join("plugins").join(id)
}

/// 返回系统集合 `platforms` 中各系统的名称，用列表分隔符连接。
pub(super) fn platform_names(platforms: Platforms) -> String {
    let names: Vec<_> = platforms.iter().map(Platform::name).collect();
    names.join(t!("settings-list-separator"))
}

/// 返回条件 `when` 中不成立的一项 `clause` 的说明，列出条件要求的取值。语言写出 `languages`
/// 中的名称，不在其中的写出标识。
fn clause_text(clause: Clause, when: &When, languages: &[&winc_syntax::Language]) -> String {
    let list = |values: &Option<Vec<String>>, prefix: &str| {
        let values: Vec<String> = (values.iter().flatten())
            .map(|value| format!("{prefix}{value}"))
            .collect();
        values.join(t!("settings-list-separator"))
    };
    match clause {
        Clause::Settings => {
            let keys: Vec<&str> = when
                .settings
                .iter()
                .flatten()
                .map(|(key, _)| key.as_str())
                .collect();
            let keys = keys.join(t!("settings-list-separator"));
            t!("settings-plugin-hidden-settings", keys = keys)
        }
        Clause::Remote if when.remote == Some(true) => {
            t!("settings-plugin-hidden-remote").to_owned()
        }
        Clause::Remote => t!("settings-plugin-hidden-local").to_owned(),
        Clause::Platforms => {
            let platforms = platform_names(when.platforms.unwrap_or_default());
            t!("settings-plugin-hidden-platforms", platforms = platforms)
        }
        Clause::Languages => {
            let names: Vec<&str> = (when.languages.iter().flatten())
                .map(|id| {
                    let language = languages.iter().find(|language| language.id == *id);
                    language.map_or(id.as_str(), |language| language.name)
                })
                .collect();
            let values = names.join(t!("settings-list-separator"));
            t!("settings-plugin-hidden-languages", values = values)
        }
        Clause::Extensions => {
            t!(
                "settings-plugin-hidden-extensions",
                values = list(&when.extensions, ".")
            )
        }
        Clause::FileNames => t!(
            "settings-plugin-hidden-file-names",
            values = list(&when.file_names, "")
        ),
        Clause::ProjectFiles => {
            t!(
                "settings-plugin-hidden-project-files",
                values = list(&when.project_files, "")
            )
        }
        Clause::GitHosts => t!(
            "settings-plugin-hidden-git-hosts",
            values = list(&when.git_hosts, "")
        ),
    }
}

/// 返回命令不能运行的原因 `need` 的说明。`command` 为该命令，`languages` 为可用的语言。
pub(super) fn need_text(
    need: Need,
    command: &PluginCommand,
    languages: &[&winc_syntax::Language],
) -> String {
    match need {
        Need::Git => t!("settings-plugin-hidden-git").to_owned(),
        Need::File => t!("settings-plugin-hidden-file").to_owned(),
        Need::Targets => t!("settings-plugin-hidden-targets").to_owned(),
        Need::Selection => t!("settings-plugin-hidden-selection").to_owned(),
        Need::Document => t!("settings-plugin-hidden-document").to_owned(),
        Need::Markdown => t!("settings-plugin-hidden-markdown").to_owned(),
        Need::Line => t!("settings-plugin-hidden-line").to_owned(),
        Need::Root => t!("settings-plugin-hidden-root").to_owned(),
        Need::HostOs => t!("settings-plugin-hidden-host-os").to_owned(),
        Need::HostArch => t!("settings-plugin-hidden-host-arch").to_owned(),
        Need::Local => t!("settings-plugin-hidden-local-plugin").to_owned(),
        Need::Platform => {
            let platforms = platform_names(command.platforms);
            t!("settings-plugin-hidden-platform", platforms = platforms)
        }
        Need::When(clause) => clause_text(clause, &command.command.when, languages),
    }
}

/// 返回插件未开启的原因 `blocked` 的说明。
pub(super) fn blocked_text(blocked: Blocked) -> &'static str {
    match blocked {
        Blocked::Overridden => t!("settings-plugin-hidden-overridden"),
        Blocked::Duplicate => t!("settings-plugin-hidden-duplicate"),
        Blocked::Manifest => t!("settings-plugin-hidden-manifest"),
        Blocked::Incompatible => t!("settings-plugin-hidden-incompatible"),
        Blocked::Revoked => t!("settings-plugin-blocked"),
        Blocked::NotApproved => t!("settings-plugin-hidden-not-approved"),
        Blocked::ProjectLoading => t!("settings-plugin-hidden-project-loading"),
        Blocked::ProjectOff => t!("settings-plugin-hidden-project-off"),
        Blocked::ProjectPending => t!("settings-plugin-hidden-project-pending"),
        Blocked::Off => t!("settings-plugin-hidden-off"),
    }
}

impl App {
    /// 返回不显示的原因 `hidden` 的说明。`when` 为按钮或命令自身的显示条件。
    pub(super) fn hidden_text(&self, hidden: Hidden, when: &When) -> String {
        match hidden {
            Hidden::Permission => t!("settings-plugin-hidden-permission").to_owned(),
            Hidden::Repeated => t!("settings-plugin-hidden-repeated").to_owned(),
            Hidden::Target => t!("settings-plugin-hidden-target").to_owned(),
            Hidden::Platform(platforms) => {
                let platforms = platform_names(platforms);
                t!("settings-plugin-hidden-platform", platforms = platforms)
            }
            Hidden::Limit => t!(
                "settings-plugin-hidden-limit",
                limit = interface::BAR_BUTTONS
            ),
            Hidden::NoDocument => t!("settings-plugin-hidden-no-document").to_owned(),
            Hidden::When(clause) => clause_text(clause, when, self.editor.languages()),
            Hidden::Command(index, need) => (self.contributions())
                .and_then(|all| all.commands.get(index))
                .map_or_else(String::new, |command| {
                    need_text(need, command, self.editor.languages())
                }),
            Hidden::Action(action) => t!("settings-plugin-hidden-action", title = action.title()),
            Hidden::Snippet => t!("settings-plugin-hidden-snippet").to_owned(),
            Hidden::Full => t!(
                "settings-plugin-hidden-full",
                limit = interface::BAR_BUTTONS
            ),
            Hidden::NoRoom => t!("settings-plugin-hidden-no-room").to_owned(),
            Hidden::OtherPane => t!("settings-plugin-hidden-other-pane").to_owned(),
            Hidden::StatusBarOff => t!("settings-plugin-hidden-status-bar").to_owned(),
            Hidden::SidebarOff => t!("settings-plugin-hidden-sidebar").to_owned(),
        }
    }
}
