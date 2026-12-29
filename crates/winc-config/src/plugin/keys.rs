//! 清单中各类对象接受的键与各枚举字段接受的取值。
//!
//! 解析代码按这些表判断键与取值是否有效，结构说明文件 `plugin.schema.json` 与之保持一致。

/// 清单顶层的键。`$schema` 只供编辑器查找结构说明，解析时不读取。
pub const ROOT_FIELDS: &[&str] = &[
    "$schema",
    "manifestVersion",
    "type",
    "license",
    "id",
    "name",
    "version",
    "winc",
    "description",
    "categories",
    "permissions",
    "platforms",
    "requires",
    "problemPatterns",
    "main",
    "contributes",
];

/// `categories` 中的分类名称，顺序与 [`Category::ALL`](super::Category::ALL) 相同。
pub const CATEGORY_NAMES: &[&str] = &[
    "languages",
    "localizations",
    "themes",
    "snippets",
    "formatters",
    "debuggers",
    "source-control",
    "viewers",
    "databases",
    "ai",
    "tools",
];

/// 需要的程序对象（`requires` 的一项）的键，出现其他键时该项无效。
pub const REQUIREMENT_FIELDS: &[&str] = &["program", "fallback", "message", "url", "install"];

/// 进程和文件权限对象可用的字段。
pub const PERMISSION_FIELDS: &[&str] = &["kind", "command", "args", "scope"];

/// 权限的种类及其简写。
pub const PERMISSION_KINDS: &[&str] = &[
    "process",
    "file",
    "edit",
    "keys",
    "commands",
    "projects",
    "terminals",
];

/// 文件权限的访问范围。
pub const FILE_SCOPES: &[&str] = &["workspace", "all"];

/// `contributes` 的键，出现其他键时报告问题。
pub const CONTRIBUTION_FIELDS: &[&str] = &[
    "themes",
    "localizations",
    "languages",
    "fileIcons",
    "grammarFragments",
    "settings",
    "inputs",
    "languageServers",
    "debuggers",
    "formatters",
    "fixers",
    "snippets",
    "keybindings",
    "commands",
    "menus",
    "buttons",
    "dialogs",
    "pages",
    "pickerProviders",
];

/// 界面语言包条目的键。
pub const LOCALIZATION_FIELDS: &[&str] = &["id", "name", "path"];

/// 为已有语言增加文件类型的语言条目的键。
pub const LANGUAGE_FILE_FIELDS: &[&str] =
    &["language", "extensions", "fileNames", "editor", "folding"];

/// 文件图标条目的键。
pub const FILE_ICON_FIELDS: &[&str] = &["icon", "extensions", "fileNames"];

/// 声明新语言的语言条目的键。
pub const LANGUAGE_DEFINITION_FIELDS: &[&str] = &[
    "id",
    "name",
    "extensions",
    "fileNames",
    "editor",
    "folding",
    "grammar",
    "extends",
    "lineComments",
    "blockComments",
    "nestedComments",
    "indentUnit",
    "indentAfter",
    "singleQuotes",
    "backticks",
    "tripleQuotes",
    "surround",
    "nameChars",
];

/// 语言条目中 `editor` 对象的键，出现其他键时条目无效。
pub const EDITOR_FIELDS: &[&str] = &[
    "tabWidth",
    "insertSpaces",
    "wordWrap",
    "rulers",
    "formatOnSave",
];

/// 语言条目中 `folding` 对象的键。
pub const FOLDING_FIELDS: &[&str] = &["imports"];

/// 调试适配器条目的键。
pub const DEBUGGER_FIELDS: &[&str] = &[
    "type",
    "language",
    "languages",
    "command",
    "commands",
    "args",
    "env",
    "port",
    "arguments",
    "commonArguments",
    "envFormat",
    "program",
    "interpreter",
    "rootMarkers",
    "importPathVariable",
    "nativePrograms",
    "install",
    "platforms",
    "localBin",
    "when",
];

/// 调试适配器条目中 `interpreter` 对象的键。
pub const INTERPRETER_FIELDS: &[&str] = &["language", "paths", "args", "installArgs"];

/// 调试适配器条目中 `envFormat` 的取值。
pub const ENV_FORMATS: &[&str] = &["object", "list"];

/// 语言服务器与修复命令条目的键。
pub const TOOL_FIELDS: &[&str] = &["language", "command", "platforms", "localBin", "when"];

/// 格式化命令条目的键。
pub const FORMATTER_FIELDS: &[&str] = &[
    "language",
    "command",
    "platforms",
    "localBin",
    "formatOnSave",
    "when",
];

/// 片段文件条目的键。
pub const SNIPPET_FILE_FIELDS: &[&str] = &["language", "path"];

/// 片段文件条目的 `language` 中表示所有语言的取值。
pub const SNIPPET_ANY_LANGUAGE: &[&str] = &["*"];

/// 快捷键条目的键。
pub const KEYBINDING_FIELDS: &[&str] = &[
    "command",
    "snippet",
    "steps",
    "language",
    "key",
    "platforms",
    "when",
];

/// 快捷键中单个步骤可用的键。
pub const STEP_FIELDS: &[&str] = &["command", "snippet"];

/// 命令条目的键。
pub const COMMAND_FIELDS: &[&str] = &[
    "id",
    "title",
    "command",
    "args",
    "cwd",
    "env",
    "shell",
    "in",
    "stdin",
    "output",
    "save",
    "problemPattern",
    "runOnSave",
    "when",
    "platforms",
    "confirm",
    "requires",
];

/// 命令 `in` 的取值。
pub const COMMAND_LOCATIONS: &[&str] = &["terminal", "background"];

/// 命令 `stdin` 的取值。
pub const COMMAND_STDIN: &[&str] = &[
    "none",
    "selection",
    "document",
    "selectionJson",
    "codeBlockJson",
];

/// 命令 `save` 的取值。
pub const COMMAND_SAVE: &[&str] = &["none", "file", "all"];

/// 命令 `output` 写成对象时的键，出现其他键时命令无效。
pub const OUTPUT_FIELDS: &[&str] = &["to", "path", "language", "title"];

/// 命令输出的去向。
pub const OUTPUT_TARGETS: &[&str] = &[
    "notify",
    "replaceSelection",
    "replaceSelectionAndKeep",
    "insert",
    "replaceDocument",
    "newDocument",
    "clipboard",
    "open",
    "openFolder",
    "popup",
];

/// 问题模式对象的键，出现其他键时模式无效。
pub const PROBLEM_PATTERN_FIELDS: &[&str] = &[
    "regexp",
    "file",
    "line",
    "column",
    "endLine",
    "endColumn",
    "severity",
    "message",
    "code",
];

/// 菜单、按钮、命令与快捷键的条件对象的键，出现其他键时条件无效。
pub const WHEN_FIELDS: &[&str] = &[
    "languages",
    "extensions",
    "fileNames",
    "projectFiles",
    "gitHosts",
    "settings",
    "remote",
    "platforms",
];

/// 对话框行的条件对象的键，比 [`WHEN_FIELDS`] 多出 `values`。
pub const ROW_WHEN_FIELDS: &[&str] = &[
    "languages",
    "extensions",
    "fileNames",
    "projectFiles",
    "gitHosts",
    "settings",
    "values",
    "remote",
    "platforms",
];

/// 菜单项条目的键。
pub const MENU_FIELDS: &[&str] = &["command", "where", "title", "icon", "position", "when"];

/// 菜单项 `position` 的取值。
pub const MENU_POSITIONS: &[&str] = &["start", "end"];

/// 菜单项 `where` 的取值。
pub const MENU_LOCATIONS: &[&str] = &[
    "file",
    "folder",
    "tab",
    "editor",
    "selection",
    "project",
    "commit",
    "change",
    "branch",
    "tag",
    "stash",
    "repository",
];

/// 按钮条目的键。
pub const BUTTON_FIELDS: &[&str] = &["command", "where", "title", "icon", "when"];

/// 按钮 `where` 的取值。
pub const BUTTON_LOCATIONS: &[&str] = &["tabBar", "statusBar", "toolbar", "sidebar"];

/// 设置条目的键。
pub const SETTING_FIELDS: &[&str] = &[
    "key",
    "title",
    "description",
    "type",
    "default",
    "placeholder",
    "multiline",
    "extensions",
    "options",
    "optionLabels",
    "min",
    "max",
    "integer",
    "pattern",
    "patternMessage",
    "flag",
    "offFlag",
    "discover",
    "page",
    "when",
];

/// 设置的 `page` 可取的值。
pub const SETTING_PAGES: &[&str] = &["languageServers"];

/// 选项的 `discover` 对象的键，出现其他键时条目无效。
pub const DISCOVER_FIELDS: &[&str] = &["files", "path", "command", "browse", "auto"];

/// `discover` 中 `command` 对象的键，出现其他键时条目无效。
pub const DISCOVER_COMMAND_FIELDS: &[&str] =
    &["command", "args", "cwd", "env", "shell", "platforms"];

/// 快速打开面板来源条目的键。
pub const PICKER_FIELDS: &[&str] = &["id", "title", "trigger", "mode", "command", "accept"];

/// 来源条目 `mode` 的取值。
pub const PICKER_MODES: &[&str] = &["load", "query"];

/// 来源条目中 `accept` 对象的键。
pub const PICKER_ACCEPT_FIELDS: &[&str] = &[
    "command",
    "args",
    "cwd",
    "env",
    "shell",
    "in",
    "stdin",
    "output",
    "save",
    "problemPattern",
    "platforms",
    "confirm",
    "requires",
];

/// `discover` 中 `browse` 的取值。
pub const DISCOVER_BROWSE: &[&str] = &["file", "folder"];

/// 设置 `type` 的取值。
pub const SETTING_TYPES: &[&str] = &[
    "string", "boolean", "number", "choice", "flags", "file", "folder", "secret",
];

/// 各类型输入条目都接受的键。
pub const INPUT_COMMON_FIELDS: &[&str] = &[
    "key",
    "title",
    "description",
    "type",
    "default",
    "required",
    "remember",
];

/// 输入条目的全部键，其中一部分只适用于部分类型。
pub const INPUT_FIELDS: &[&str] = &[
    "key",
    "title",
    "description",
    "type",
    "default",
    "required",
    "remember",
    "placeholder",
    "pattern",
    "patternMessage",
    "min",
    "max",
    "integer",
    "options",
    "optionLabels",
    "extensions",
    "flag",
    "offFlag",
    "discover",
];

/// 输入 `type` 的取值。
pub const INPUT_TYPES: &[&str] = &[
    "text", "number", "boolean", "choice", "flags", "file", "folder", "saveFile", "secret",
];

/// 输入 `type` 的取值及该类型在 [`INPUT_COMMON_FIELDS`] 之外接受的键。
///
/// 输入条目出现所属类型不接受的键时无效。
pub const INPUT_TYPE_FIELDS: &[(&str, &[&str])] = &[
    ("text", &["placeholder", "pattern", "patternMessage"]),
    ("number", &["min", "max", "integer"]),
    ("boolean", &["flag", "offFlag"]),
    ("choice", &["options", "optionLabels", "discover"]),
    ("flags", &["options", "optionLabels"]),
    ("file", &["extensions"]),
    ("folder", &[]),
    ("saveFile", &["extensions"]),
    ("secret", &["placeholder", "pattern", "patternMessage"]),
];

/// 对话框条目的键，出现其他键时对话框无效。
pub const DIALOG_FIELDS: &[&str] = &[
    "id",
    "title",
    "description",
    "fields",
    "footer",
    "platforms",
];

/// 对话框中显示设置或输入的行对象的键。
pub const DIALOG_KEY_ROW_FIELDS: &[&str] = &["key", "when"];

/// 对话框中命令按钮行的键。
pub const DIALOG_BUTTON_ROW_FIELDS: &[&str] = &["title", "description", "label", "command", "when"];

/// 对话框底部 `footer` 对象的键。
pub const DIALOG_FOOTER_FIELDS: &[&str] = &["left", "right"];

/// 对话框底部按钮的键。
pub const DIALOG_FOOTER_BUTTON_FIELDS: &[&str] = &["title", "command", "action"];

/// 对话框底部按钮 `action` 的取值。
pub const DIALOG_FOOTER_ACTIONS: &[&str] = &["apply"];

/// 代码插件主进程 `main` 对象的键。
pub const MAIN_FIELDS: &[&str] = &[
    "command",
    "files",
    "platforms",
    "documents",
    "documentPatterns",
    "binaries",
    "completion",
    "formatting",
    "worktrees",
    "messages",
];

/// `main.completion` 可用的键。
pub const COMPLETION_FIELDS: &[&str] = &["languages", "triggerCharacters", "transform"];

/// `main.formatting` 可用的键。
pub const FORMATTING_FIELDS: &[&str] = &["languages"];

/// `main.binaries` 中表示系统与架构的键。
pub const BINARY_TARGETS: &[&str] = &[
    "macos-arm64",
    "macos-x64",
    "linux-arm64",
    "linux-x64",
    "windows-arm64",
    "windows-x64",
];

/// `main.binaries` 单个条目的键。
pub const BINARY_FIELDS: &[&str] = &["url", "sha256", "size"];

/// 页面条目的键。
pub const PAGE_FIELDS: &[&str] = &["id", "title", "opens", "where", "icon", "preview"];

/// 页面 `where` 的取值。
pub const PAGE_PLACES: &[&str] = &["tab", "sidebar", "section", "panel", "dock", "preview"];

/// `platforms` 中的系统名称。
pub const PLATFORM_NAMES: &[&str] = &["macos", "linux", "windows"];

/// 按系统取值的对象可用的键。
pub const PLATFORM_VALUE_KEYS: &[&str] = &["macos", "linux", "windows", "default"];

/// 返回输入类型 `kind` 是否接受键 `field`。类型未知时返回 `false`。
pub(super) fn input_accepts(kind: &str, field: &str) -> bool {
    INPUT_COMMON_FIELDS.contains(&field)
        || INPUT_TYPE_FIELDS
            .iter()
            .any(|(name, fields)| *name == kind && fields.contains(&field))
}

/// 语言服务器条目接受的字段。
pub const SERVER_FIELDS: &[&str] = &[
    "language",
    "languages",
    "command",
    "args",
    "env",
    "platforms",
    "localBin",
    "when",
    "auto",
    "versionArgs",
    "settingsSection",
    "initializationOptions",
    "settings",
    "rootMarkers",
    "install",
    "features",
    "tools",
    "npmPackage",
    "companion",
];

/// 语言服务器 `features` 的取值。
pub const SERVER_FEATURES: &[&str] = &["switchSourceHeader"];

/// 语言服务器 `rootMarkers` 一项接受的字段。
pub const ROOT_MARKER_FIELDS: &[&str] = &["files", "pick"];

/// 语言服务器 `rootMarkers` 中 `pick` 的取值。
pub const ROOT_PICKS: &[&str] = &["nearest", "outermost", "cargoWorkspace"];

/// 语言服务器 `install` 一项接受的字段。
pub const SERVER_INSTALL_FIELDS: &[&str] = &["via", "command"];

/// 语言服务器 `npmPackage` 接受的字段。
pub const NPM_PACKAGE_FIELDS: &[&str] = &["name", "loads", "without"];

/// 语言服务器 `npmPackage.loads` 接受的字段。
pub const SERVER_LOADS_FIELDS: &[&str] = &["package", "file", "message", "installMessage"];

/// 语言服务器 `companion` 接受的字段。
pub const COMPANION_FIELDS: &[&str] = &[
    "language",
    "server",
    "initializationOptions",
    "dependency",
    "peer",
    "missing",
    "unusable",
    "packageMissing",
];

/// 语言服务器 `companion.peer` 接受的字段。
pub const PEER_FIELDS: &[&str] = &["package", "minimum", "since", "unless", "message"];
