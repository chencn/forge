//! 语言服务器条目中命令以外的声明，以及由各插件的条目组成的服务器表。

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use crate::Json;

use super::issue::{
    Expected, Issue, Reason, optional_bool, optional_choice, optional_text, quoted, required,
    strings, text_field, unknown_keys,
};
use super::keys::{
    COMPANION_FIELDS, NPM_PACKAGE_FIELDS, PEER_FIELDS, ROOT_MARKER_FIELDS, ROOT_PICKS,
    SERVER_FEATURES, SERVER_FIELDS, SERVER_INSTALL_FIELDS, SERVER_LOADS_FIELDS,
};
use super::scope::{Scope, ToolKind};
use super::{
    Platforms, Tool, debugger, permissions, references, relative_path, valid_file_name, written,
};

/// `settings` 与 `initializationOptions` 中代表项目的 Python 解释器的值。
pub const PROJECT_PYTHON: &str = "${project:python}";

/// `companion` 的 `initializationOptions` 中代表本服务器的 npm 包目录的值。
pub const SERVER_PACKAGE: &str = "${server:package}";

/// 一种语言服务器。
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    /// 程序名，不含目录与 Windows 的可执行扩展名，同时用作服务器的名称。
    pub name: String,
    /// 启动服务器的命令行。
    pub line: String,
    /// 传给程序的参数。
    pub args: Vec<String>,
    /// 服务器进程的环境变量。
    pub env: Vec<(String, String)>,
    /// 使用此服务器的语言标识。
    pub languages: Vec<String>,
    /// 服务器可运行的系统。
    pub platforms: Platforms,
    /// 未配置命令时是否参与自动选择。为 `false` 时只在用户选用后运行。
    pub auto: bool,
    /// 是否来自官方插件。
    pub official: bool,
    /// 只打印版本后退出的参数，用于确认程序能够运行。
    pub version: Option<Vec<String>>,
    /// 服务器自身选项在设置中的键。
    pub section: Option<String>,
    /// 按优先顺序排列的项目标记，第一组找到标记的决定根目录。
    pub root_markers: Vec<RootMarkers>,
    /// 安装方式，按推荐顺序排列。
    pub install: Vec<ServerInstall>,
    /// 初始化选项的默认值。
    pub initialization_options: Option<Json>,
    /// 设置的默认值。
    pub settings: Option<Json>,
    /// 服务器是否支持在源文件与头文件之间切换的请求。
    pub switches_header: bool,
    /// 服务器自己提供其功能的格式化与检查工具。
    pub tools: Vec<String>,
    /// 服务器所在的 npm 包。
    pub package: Option<NpmPackage>,
    /// 与此服务器配合的另一个服务器。
    pub companion: Option<Box<Companion>>,
}

/// 一组项目标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootMarkers {
    /// 标记项目根目录的文件或目录名。
    pub files: Vec<String>,
    /// 多级目录都有标记时的选取方式。
    pub pick: RootPick,
}

/// 从带标记的各级目录中选取根目录的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootPick {
    /// 离文件最近的一级。
    Nearest,
    /// 最外层的一级。
    Outermost,
    /// 最近的没有排除该包的 Cargo 工作区，没有时为最近的一级。
    CargoWorkspace,
}

/// 语言服务器的一种安装方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInstall {
    /// 运行安装命令所需的程序。
    pub via: String,
    /// 在终端中运行的安装命令。
    pub command: String,
}

/// 服务器程序所在的 npm 包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmPackage {
    /// 包名。
    pub name: String,
    /// 服务器启动时从项目或自身的安装位置加载的文件，找不到时不能使用服务器。
    pub loads: Option<Loads>,
    /// 能作为服务器运行的包中没有的文件，相对于包目录。只使用确认属于这种包的程序。
    pub without: Option<String>,
}

/// 服务器从另一个 npm 包中加载的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loads {
    /// 包名。
    pub package: String,
    /// 相对于包目录的路径。
    pub file: String,
    /// 找不到文件而没有可用的服务器时的说明。
    pub message: String,
    /// 项目中没有该文件时代替安装操作的说明，其中的 `${command}` 为安装命令。
    pub install_message: String,
}

/// 与服务器配合的另一个服务器：两者使用相同的根目录，前者以 `tsserver/request` 通知发出的请求
/// 由后者处理。
#[derive(Debug, Clone, PartialEq)]
pub struct Companion {
    /// 配合的服务器的语言。
    pub language: String,
    /// 配合的服务器的程序名。
    pub server: String,
    /// 使配合的服务器支持此服务器的初始化选项。
    pub initialization_options: Json,
    /// 项目依赖此 npm 包时，该语言的文档也使用带有这些选项的服务器。
    pub dependency: Option<String>,
    /// 对项目中 npm 包的版本要求。
    pub peer: Option<Peer>,
    /// 找不到配合的服务器时的说明。
    pub missing: String,
    /// 配合的服务器不能使用，自动选中了其他服务器时的说明。
    pub unusable: String,
    /// 找不到此服务器的 npm 包时的说明。
    pub package_missing: String,
}

/// 对项目中一个 npm 包的最低版本要求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// 包名。最低版本先取此服务器的包在 `peerDependencies` 中写的版本。
    pub package: String,
    /// `peerDependencies` 中没有写时的最低版本。
    pub minimum: (u32, u32),
    /// `minimum` 适用的此服务器的包的最低版本。
    pub since: (u32, u32),
    /// 配合的服务器的初始化选项中的路径，以点号分隔。用户写了该选项时不检查版本。
    pub unless: Option<String>,
    /// 版本过低时的说明，其中的 `${required}` 与 `${found}` 为最低版本和找到的版本。
    pub message: String,
}

impl Server {
    /// 以命令行 `line` 代替声明的命令行，设置的值代入命令后使用。
    #[must_use]
    pub fn with_line(&self, line: String) -> Self {
        let (name, args) = program(&line);
        Self {
            name,
            args,
            line,
            ..self.clone()
        }
    }

    /// 返回经 rustup 安装的服务器所在的工具链组件。
    pub fn rustup_component(&self) -> Option<&str> {
        (self.install.iter())
            .find_map(|install| install.command.strip_prefix("rustup component add "))
    }

    /// 除界面文字外是否与 `other` 相同。
    fn same_service(&self, other: &Self) -> bool {
        let plain = |server: &Self| {
            let mut server = server.clone();
            server.texts().for_each(String::clear);
            server
        };
        self == other || plain(self) == plain(other)
    }

    /// 清单中可以引用翻译表的文字。
    pub(super) fn texts(&mut self) -> impl Iterator<Item = &mut String> {
        let loads = (self.package.iter_mut())
            .flat_map(|package| &mut package.loads)
            .flat_map(|loads| [&mut loads.message, &mut loads.install_message]);
        let companion = self.companion.iter_mut().flat_map(|companion| {
            [
                &mut companion.missing,
                &mut companion.unusable,
                &mut companion.package_missing,
            ]
            .into_iter()
            .chain(companion.peer.iter_mut().map(|peer| &mut peer.message))
        });
        loads.chain(companion)
    }
}

/// 从命令行中取出程序名与参数，无法拆分时以整行为程序名。
fn program(line: &str) -> (String, Vec<String>) {
    let mut words = crate::split_tool_command(line, None).unwrap_or_default();
    if words.is_empty() {
        return (line.to_owned(), Vec::new());
    }
    let args = words.split_off(1);
    (server_name(Path::new(&words[0])), args)
}

/// 返回程序 `program` 对应的服务器名称：文件名去掉 Windows 的可执行扩展名，例如 `clangd.exe`
/// 为 `clangd`。
pub fn server_name(program: &Path) -> String {
    let name = program.file_name().unwrap_or(program.as_os_str());
    let name = name.to_string_lossy();
    // Windows 远端返回的路径在本机也可能以反斜杠分隔。
    let name = name.rsplit('\\').next().unwrap_or(&name);
    let stem = name.rsplit_once('.').and_then(|(stem, extension)| {
        ["exe", "cmd", "bat"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
            .then_some(stem)
    });
    stem.unwrap_or(name).to_owned()
}

/// 把 `value` 中整个等于变量 `variable` 的字符串换成 `with` 的结果。没有值时去掉所在的成员，
/// 以及因此变空的对象，全部去掉时返回 `None`。`with` 只在出现变量时调用。
pub fn fill(
    value: &Json,
    variable: &str,
    with: &mut impl FnMut() -> Option<String>,
) -> Option<Json> {
    match value {
        Json::String(text) if text == variable => with().map(Json::String),
        Json::Array(items) => Some(Json::Array(
            (items.iter())
                .filter_map(|item| fill(item, variable, with))
                .collect(),
        )),
        Json::Object(fields) => {
            let filled: std::collections::BTreeMap<_, _> = (fields.iter())
                .filter_map(|(key, value)| Some((key.clone(), fill(value, variable, with)?)))
                .collect();
            (!filled.is_empty() || fields.is_empty()).then_some(Json::Object(filled))
        }
        other => Some(other.clone()),
    }
}

/// 由各插件的条目组成的服务器表，官方插件的条目排在最后。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Servers(Vec<Arc<Server>>);

impl Servers {
    /// 由按优先顺序排列的条目建立服务器表。
    pub fn new(servers: Vec<Arc<Server>>) -> Self {
        Self(servers)
    }

    /// 由官方插件 `plugins` 的条目建立服务器表。
    pub fn official<'a>(plugins: impl IntoIterator<Item = &'a super::Plugin>) -> Self {
        let mut servers: Vec<Arc<Server>> = Vec::new();
        for tool in plugins.into_iter().flat_map(|p| &p.language_servers) {
            let Some(mut server) = tool.server.clone() else {
                continue;
            };
            Arc::make_mut(&mut server).official = true;
            if !servers.contains(&server) {
                servers.push(server);
            }
        }
        Self(servers)
    }

    /// 是否没有服务器。
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 按优先顺序返回全部服务器。
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Server>> {
        self.0.iter()
    }

    /// 按优先顺序返回支持 `language` 的服务器，包括不参与自动选择的。
    pub fn for_language(&self, language: &str) -> impl Iterator<Item = &Arc<Server>> {
        self.iter()
            .filter(move |server| server.languages.iter().any(|own| own == language))
    }

    /// 按优先顺序返回没有配置命令，也没有其他插件提供服务器时可选用的 `language` 的服务器。
    pub fn automatic(&self, language: &str) -> impl Iterator<Item = &Arc<Server>> {
        self.for_language(language)
            .filter(|server| server.auto && server.official)
    }

    /// 返回 `language` 的服务器中命令行与 `configured` 相同的一个，没有时返回 `None`，即自定义
    /// 命令。
    pub fn with_command(&self, language: &str, configured: &str) -> Option<&Arc<Server>> {
        self.for_language(language)
            .find(|server| server.line == configured.trim())
    }

    /// 按优先顺序返回名为 `name` 的服务器。
    pub fn named(&self, name: &str) -> impl Iterator<Item = &Arc<Server>> {
        self.iter().filter(move |server| server.name == name)
    }

    /// 返回各服务器（按名称）的设置节，同名的取第一个。
    pub fn sections(&self) -> std::collections::BTreeMap<String, String> {
        let sections = (self.0.iter().rev())
            .filter_map(|server| Some((server.name.clone(), server.section.clone()?)));
        sections.collect()
    }

    /// 返回服务器与 `other` 中的不同的各语言，只有界面文字不同时不算。与变化的服务器配合的
    /// 服务器的语言也包括在内。
    pub fn changed_languages<'a>(&'a self, other: &'a Self) -> BTreeSet<&'a str> {
        let all = || self.iter().chain(other.iter());
        let ids: BTreeSet<&str> = all()
            .flat_map(|s| &s.languages)
            .map(String::as_str)
            .collect();
        let mut changed: BTreeSet<&str> = (ids.into_iter())
            .filter(|id| {
                let (mut own, mut new) = (self.for_language(id), other.for_language(id));
                loop {
                    match (own.next(), new.next()) {
                        (None, None) => return false,
                        (Some(own), Some(new)) if own.same_service(new) => {}
                        _ => return true,
                    }
                }
            })
            .collect();
        let companions: BTreeSet<&str> = all()
            .filter(|server| {
                server
                    .languages
                    .iter()
                    .any(|id| changed.contains(id.as_str()))
            })
            .filter_map(|server| Some(server.companion.as_ref()?.server.as_str()))
            .collect();
        let partners = all().filter(|server| companions.contains(server.name.as_str()));
        changed.extend(partners.flat_map(|s| &s.languages).map(String::as_str));
        // 反向传播：被配合的服务器（如 TypeScript）发生变化时，声明依赖它的服务器（如 Vue）也要刷新。
        let changed_names: BTreeSet<&str> = all()
            .filter(|server| {
                server
                    .languages
                    .iter()
                    .any(|id| changed.contains(id.as_str()))
            })
            .map(|server| server.name.as_str())
            .collect();
        let dependents: Vec<&str> = all()
            .filter(|server| {
                server.companion.as_ref().is_some_and(|companion| {
                    changed.contains(companion.language.as_str())
                        || changed_names.contains(companion.server.as_str())
                })
            })
            .flat_map(|s| &s.languages)
            .map(String::as_str)
            .collect();
        changed.extend(dependents);
        changed
    }

    /// 返回 `language` 的项目标记：第一个给出标记的服务器的。
    pub fn root_markers(&self, language: &str) -> &[RootMarkers] {
        self.for_language(language)
            .map(|server| server.root_markers.as_slice())
            .find(|markers| !markers.is_empty())
            .unwrap_or_default()
    }
}

/// 解析一项语言服务器条目，每种语言得到一个工具，共用同一份声明。
pub(super) fn parse(
    item: &Json,
    scope: &Scope<'_>,
    notes: &mut Vec<Issue>,
) -> Result<Vec<Tool>, Issue> {
    let tool = super::tool(item, scope, ToolKind::Server, SERVER_FIELDS, notes)?;
    let languages = debugger::languages(item)?;
    let (name, args) = program(&tool.command);
    let version = match item.get("versionArgs") {
        Some(_) => Some(strings(item, "versionArgs")?),
        None => None,
    };
    let features = names(item, "features")?;
    for (index, feature) in features.iter().enumerate() {
        if !SERVER_FEATURES.contains(&feature.as_str()) {
            let reason = Reason::NotOneOf(quoted(feature), SERVER_FEATURES);
            return Err(Issue::from(reason).index(index).at("features"));
        }
    }
    let server = Arc::new(Server {
        name,
        line: tool.command.clone(),
        args,
        env: tool.env.clone(),
        platforms: tool.platforms,
        auto: optional_bool(item, "auto")?.unwrap_or(true),
        official: false,
        version,
        section: optional_text(item, "settingsSection")?,
        root_markers: list(item, "rootMarkers", notes, |item, notes| {
            root_markers(item, notes)
        })?,
        install: list(item, "install", notes, |item, notes| {
            install(item, scope, tool.platforms, notes)
        })?,
        initialization_options: options(item, "initializationOptions", PROJECT_PYTHON)?,
        settings: options(item, "settings", PROJECT_PYTHON)?,
        switches_header: features.iter().any(|name| name == "switchSourceHeader"),
        tools: names(item, "tools")?,
        package: object(item, "npmPackage", |item| npm_package(item, notes))?,
        companion: object(item, "companion", |item| companion(item, notes))?.map(Box::new),
        languages: languages.clone(),
    });
    if server.companion.is_some() && server.package.is_none() {
        return Err(Issue::from(Reason::Requires("npmPackage"))
            .at("companion")
            .on_key());
    }
    Ok(languages
        .into_iter()
        .map(|language| Tool {
            language,
            server: Some(Arc::clone(&server)),
            ..tool.clone()
        })
        .collect())
}

/// 读取可选的一组互不相同的非空文字。
fn names(item: &Json, key: &'static str) -> Result<Vec<String>, Issue> {
    let blank = |_| Reason::Type(Expected::Text);
    debugger::list(item, key, blank, |name| !name.trim().is_empty())
}

/// 读取可选的对象数组，逐项以 `parse` 解析，错误和未知键提示都带上元素下标和字段名。
fn list<T>(
    item: &Json,
    key: &'static str,
    notes: &mut Vec<Issue>,
    mut parse: impl FnMut(&Json, &mut Vec<Issue>) -> Result<T, Issue>,
) -> Result<Vec<T>, Issue> {
    let Some(value) = item.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Array)).at(key))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let mut item_notes = Vec::new();
        let parsed = match item.as_object() {
            Some(_) => parse(item, &mut item_notes),
            None => Err(Reason::Type(Expected::Object).into()),
        };
        notes.extend(item_notes.into_iter().map(|note| note.index(index).at(key)));
        out.push(parsed.map_err(|issue| issue.index(index).at(key))?);
    }
    Ok(out)
}

/// 读取可选的对象字段，以 `parse` 解析。
fn object<T>(
    item: &Json,
    key: &'static str,
    parse: impl FnOnce(&Json) -> Result<T, Issue>,
) -> Result<Option<T>, Issue> {
    let Some(value) = item.get(key) else {
        return Ok(None);
    };
    if value.as_object().is_none() {
        return Err(Issue::from(Reason::Type(Expected::Object)).at(key));
    }
    parse(value).map(Some).map_err(|issue| issue.at(key))
}

/// 读取可选的选项对象，其中的字符串只能以整个值引用变量 `variable`。
fn options(item: &Json, key: &'static str, variable: &str) -> Result<Option<Json>, Issue> {
    fn check(value: &Json, variable: &str) -> Result<(), Issue> {
        match value {
            Json::String(text) if text != variable => {
                match references(text).find_map(|(_, reference)| reference) {
                    Some(reference) => {
                        let name = written(reference);
                        Err(Issue::from(Reason::UnknownVariable(name.clone())).marking(&name))
                    }
                    None => Ok(()),
                }
            }
            Json::Array(items) => (items.iter().enumerate()).try_for_each(|(index, item)| {
                check(item, variable).map_err(|issue| issue.index(index))
            }),
            Json::Object(fields) => (fields.iter())
                .try_for_each(|(key, value)| check(value, variable).map_err(|i| i.at(key))),
            _ => Ok(()),
        }
    }
    object(item, key, |value| {
        check(value, variable).map(|()| value.clone())
    })
}

fn root_markers(item: &Json, notes: &mut Vec<Issue>) -> Result<RootMarkers, Issue> {
    notes.extend(unknown_keys(item, ROOT_MARKER_FIELDS));
    required(item, "files")?;
    let files = debugger::list(item, "files", Reason::BadFileName, valid_file_name)?;
    let pick = match optional_choice(item, "pick", ROOT_PICKS)? {
        Some("nearest") => RootPick::Nearest,
        Some("cargoWorkspace") => RootPick::CargoWorkspace,
        _ => RootPick::Outermost,
    };
    Ok(RootMarkers { files, pick })
}

fn install(
    item: &Json,
    scope: &Scope<'_>,
    platforms: Platforms,
    notes: &mut Vec<Issue>,
) -> Result<ServerInstall, Issue> {
    notes.extend(unknown_keys(item, SERVER_INSTALL_FIELDS));
    let via = text_field(item, "via")?;
    if !permissions::valid_name(&via) {
        return Err(Issue::from(Reason::BadProgram(via)).at("via"));
    }
    let command = text_field(item, "command")?;
    scope
        .permitted(&command, true, platforms)
        .map_err(|issue| issue.at("command"))?;
    Ok(ServerInstall { via, command })
}

/// 读取包名或包内路径。
fn path_field(item: &Json, key: &'static str) -> Result<String, Issue> {
    let path = text_field(item, key)?;
    match relative_path(&path) {
        Some(_) => Ok(path),
        None => Err(Issue::from(Reason::BadPath(path)).at(key)),
    }
}

fn npm_package(item: &Json, notes: &mut Vec<Issue>) -> Result<NpmPackage, Issue> {
    notes.extend(nested_keys(item, NPM_PACKAGE_FIELDS, "npmPackage"));
    let loads = object(item, "loads", |item| {
        notes.extend(nested_keys(item, SERVER_LOADS_FIELDS, "npmPackage.loads"));
        Ok(Loads {
            package: path_field(item, "package")?,
            file: path_field(item, "file")?,
            message: text_field(item, "message")?,
            install_message: text_field(item, "installMessage")?,
        })
    })?;
    let without = match item.get("without") {
        Some(_) => Some(path_field(item, "without")?),
        None => None,
    };
    Ok(NpmPackage {
        name: path_field(item, "name")?,
        loads,
        without,
    })
}

fn companion(item: &Json, notes: &mut Vec<Issue>) -> Result<Companion, Issue> {
    notes.extend(nested_keys(item, COMPANION_FIELDS, "companion"));
    let peer = object(item, "peer", |item| {
        notes.extend(nested_keys(item, PEER_FIELDS, "companion.peer"));
        Ok(Peer {
            package: path_field(item, "package")?,
            minimum: version(item, "minimum")?,
            since: version(item, "since")?,
            unless: optional_text(item, "unless")?,
            message: text_field(item, "message")?,
        })
    })?;
    let options = options(item, "initializationOptions", SERVER_PACKAGE)?;
    Ok(Companion {
        language: super::language_field(item, "language")?,
        server: text_field(item, "server")?,
        initialization_options: options.ok_or(Reason::Missing("initializationOptions"))?,
        dependency: optional_text(item, "dependency")?,
        peer,
        missing: text_field(item, "missing")?,
        unusable: text_field(item, "unusable")?,
        package_missing: text_field(item, "packageMissing")?,
    })
}

/// 读取版本号，返回主版本与次版本。
fn version(item: &Json, key: &'static str) -> Result<(u32, u32), Issue> {
    let text = text_field(item, key)?;
    let mut parts = text.split('.');
    let mut part = || parts.next()?.parse().ok();
    (part().zip(part()))
        .filter(|_| super::valid_version(&text))
        .ok_or_else(|| Issue::from(Reason::BadVersion(text)).at(key))
}

/// 返回字段 `path` 中对象 `item` 的未知键，位置写作以点号连接的字段名。
fn nested_keys(item: &Json, allowed: &'static [&'static str], path: &str) -> Vec<Issue> {
    unknown_keys(item, allowed)
        .into_iter()
        .map(|issue| path.rsplit('.').fold(issue, |issue, key| issue.at(key)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::Plugin;

    #[test]
    fn changed_languages_propagates_companion_changes_in_both_directions() {
        let vue = Plugin::parse(
            r#"{"id":"winc.vue","name":"Vue","version":"1.0.0","winc":">=0.2.0",
                "permissions":[{"kind":"process","command":"vue-language-server"}],
                "contributes":{"languageServers":[{
                    "language":"vue","command":"vue-language-server","args":["--stdio"],
                    "npmPackage":{"name":"@vue/language-server"},
                    "companion":{
                        "language":"typescript","server":"typescript-language-server",
                        "initializationOptions":{"plugins":[{"location":"${server:package}"}]},
                        "missing":"m","unusable":"u","packageMissing":"p"
                    }
                }]}}"#,
            "0.4.0",
        )
        .unwrap();
        let ts = Plugin::parse(
            r#"{"id":"winc.js","name":"JS","version":"1.0.0","winc":">=0.2.0",
                "permissions":[{"kind":"process","command":"typescript-language-server"}],
                "contributes":{"languageServers":[{
                    "language":"typescript","command":"typescript-language-server","args":["--stdio"]
                }]}}"#,
            "0.4.0",
        )
        .unwrap();
        let vue_server = vue.language_servers[0].server.clone().unwrap();
        let ts_server = ts.language_servers[0].server.clone().unwrap();
        let vue_only = Servers::new(vec![Arc::clone(&vue_server)]);
        let both = Servers::new(vec![vue_server, ts_server]);
        // 反向传播：安装或禁用 TypeScript 服务器时，依赖它的 Vue 也须重新检查与刷新。
        let changed = vue_only.changed_languages(&both);
        assert!(changed.contains("typescript"));
        assert!(changed.contains("vue"));
    }
}
