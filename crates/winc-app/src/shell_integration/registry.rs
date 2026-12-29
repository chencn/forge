//! 右键菜单和文件类型在注册表中的登记：写哪些项、怎样判断开着，不依赖具体的注册表。

use std::path::Path;

use winc_i18n::Locale;

/// 安装程序登记的、Forge 能打开的文件类型（扩展名，写法同 `installer.nsi` 的
/// `ForEachFileType`，测试核对两处一致）。
pub(super) const FILE_TYPES: &[&str] = &[
    "ADA",
    "ADB",
    "ADOC",
    "ADS",
    "ASCIIDOC",
    "ASD",
    "ASH",
    "ASL",
    "ASM",
    "ASTRO",
    "ATOM",
    "AWK",
    "AXAML",
    "BAS",
    "BASH",
    "BAZEL",
    "BB",
    "BIB",
    "BZL",
    "C",
    "CADDYFILE",
    "CC",
    "CFG",
    "CJ",
    "CJS",
    "CL",
    "CLJ",
    "CLJC",
    "CLJS",
    "CLS",
    "CMAKE",
    "CODE-WORKSPACE",
    "COMP",
    "CONF",
    "CPP",
    "CPPM",
    "CS",
    "CSPROJ",
    "CSS",
    "CSV",
    "CSX",
    "CTS",
    "CU",
    "CUE",
    "CUH",
    "CXX",
    "D",
    "DART",
    "DESKTOP",
    "DI",
    "DIFF",
    "DOCKERFILE",
    "DPK",
    "DPR",
    "DTS",
    "DTSI",
    "DTX",
    "EDN",
    "EL",
    "ELM",
    "ENV",
    "EPUB",
    "ERL",
    "ESCRIPT",
    "ETS",
    "EX",
    "EXS",
    "F",
    "F03",
    "F08",
    "F18",
    "F77",
    "F90",
    "F95",
    "FISH",
    "FOR",
    "FRAG",
    "FS",
    "FSI",
    "FSPROJ",
    "FSX",
    "FX",
    "FXH",
    "G4",
    "GAWK",
    "GD",
    "GEMSPEC",
    "GEOJSON",
    "GEOM",
    "GLEAM",
    "GLSL",
    "GO",
    "GODOT",
    "GQL",
    "GRADLE",
    "GRAPHQL",
    "GRAPHQLS",
    "GROOVY",
    "H",
    "HAML",
    "HANDLEBARS",
    "HBS",
    "HCL",
    "HH",
    "HLSL",
    "HLSLI",
    "HPP",
    "HRL",
    "HS",
    "HSC",
    "HTM",
    "HTML",
    "HTTP",
    "HXX",
    "INF",
    "INI",
    "INL",
    "INO",
    "IPP",
    "IPR",
    "IXX",
    "J2",
    "JAI",
    "JAVA",
    "JBUILDER",
    "JINJA",
    "JINJA2",
    "JL",
    "JQ",
    "JS",
    "JSON",
    "JSON5",
    "JSONC",
    "JSONL",
    "JSX",
    "JUST",
    "KDL",
    "KML",
    "KSH",
    "KT",
    "KTS",
    "LEAN",
    "LESS",
    "LIQUID",
    "LISP",
    "LL",
    "LOG",
    "LPR",
    "LSP",
    "LTX",
    "LUA",
    "LUAU",
    "M",
    "MAK",
    "MARKDOWN",
    "MBT",
    "MBTI",
    "MD",
    "MDOWN",
    "MDX",
    "MERMAID",
    "MJS",
    "MK",
    "MKD",
    "MKDN",
    "ML",
    "MLI",
    "MLL",
    "MLY",
    "MM",
    "MMD",
    "MTS",
    "MUSTACHE",
    "NASM",
    "NDJSON",
    "NGINX",
    "NIM",
    "NIMBLE",
    "NIMS",
    "NIX",
    "NJK",
    "NOMAD",
    "NU",
    "NUNJUCKS",
    "NUSPEC",
    "ODIN",
    "PAS",
    "PATCH",
    "PDF",
    "PHP",
    "PHP3",
    "PHP4",
    "PHP5",
    "PHP8",
    "PHPS",
    "PHTML",
    "PL",
    "PLG",
    "PLIST",
    "PM",
    "POD",
    "PODSPEC",
    "PP",
    "PRISMA",
    "PROLOG",
    "PROPERTIES",
    "PROPS",
    "PROTO",
    "PS1",
    "PSD1",
    "PSGI",
    "PSM1",
    "PXD",
    "PY",
    "PYI",
    "PYX",
    "QML",
    "QMLTYPES",
    "R",
    "RAKE",
    "RB",
    "RBI",
    "REST",
    "RESX",
    "RKT",
    "ROCKSPEC",
    "RPROFILE",
    "RQ",
    "RS",
    "RSS",
    "RST",
    "S",
    "SASS",
    "SBT",
    "SC",
    "SCALA",
    "SCM",
    "SCSS",
    "SERVICE",
    "SH",
    "SLD",
    "SOL",
    "SPARQL",
    "SQL",
    "SS",
    "STAR",
    "STORYBOARD",
    "STY",
    "SUBLIME-PROJECT",
    "SV",
    "SVELTE",
    "SVG",
    "SVH",
    "SWIFT",
    "T",
    "TAB",
    "TARGETS",
    "TCL",
    "TESC",
    "TESE",
    "TEX",
    "TEXTILE",
    "TF",
    "TFTEST",
    "TFVARS",
    "THRIFT",
    "TK",
    "TOML",
    "TPP",
    "TRES",
    "TS",
    "TSCN",
    "TSV",
    "TSX",
    "TXT",
    "TYP",
    "V",
    "VALA",
    "VAPI",
    "VB",
    "VBPROJ",
    "VCXPROJ",
    "VERT",
    "VH",
    "VHD",
    "VHDL",
    "VIM",
    "VUE",
    "WAST",
    "WAT",
    "WEBMANIFEST",
    "WGSL",
    "FORGE-PROJECT",
    "WSDL",
    "WXML",
    "WXS",
    "WXSS",
    "XAML",
    "XCSCHEME",
    "XHTML",
    "XIB",
    "XML",
    "XSD",
    "XSL",
    "XSLT",
    "YAML",
    "YML",
    "ZIG",
    "ZON",
    "ZSH",
];

/// 右键菜单所在的各类：所有文件、文件夹、文件夹里的空白处。
pub(super) const MENU_CLASSES: [&str; 3] = ["*", "Directory", r"Directory\Background"];

/// 安装程序记下用户选择的注册表项，静默升级时沿用。
pub(super) const CHOICES: &str = r"Software\Forge";

/// 返回类 `class` 下右键菜单的注册表项。
pub(super) fn menu_key(class: &str) -> String {
    format!(r"Software\Classes\{class}\shell\forge")
}

/// 返回类型 `kind` 的候选程序列表所在的注册表项，以及 Forge 在其中的名字。
pub(super) fn listing(kind: &str) -> (String, String) {
    let key = format!(r"Software\Classes\.{kind}\OpenWithProgids");
    (key, format!("forge.{kind}"))
}

/// 读写注册表的接口：`machine` 为真时读全机之下的项，其余都在当前用户之下。
pub(super) trait Registry {
    /// 是否有注册表项 `key`。
    fn has_key(&self, machine: bool, key: &str) -> bool;
    /// 当前用户之下的 `key` 是否有名为 `name` 的值。
    fn has_value(&self, key: &str, name: &str) -> bool;
    /// 把 `key` 下名为 `name` 的值写成字符串 `data`，项不存在时创建；`name` 为空表示默认值。
    fn set_text(&mut self, key: &str, name: &str, data: &str);
    /// 把 `key` 下名为 `name` 的值写成整数 `data`，项不存在时不创建。
    fn set_number(&mut self, key: &str, name: &str, data: u32);
    /// 删除 `key` 下名为 `name` 的值。
    fn delete_value(&mut self, key: &str, name: &str);
    /// 删除 `key` 和它的全部子项。
    fn delete_tree(&mut self, key: &str);
    /// `key` 没有值也没有子项时删除它。
    fn delete_if_empty(&mut self, key: &str);
}

/// 右键菜单上显示的文字和要运行的程序。
pub(super) struct Menu<'a> {
    /// 程序的路径。
    pub exe: &'a Path,
    /// 文件上的那一项的文字。
    pub file: &'a str,
    /// 文件夹上的那一项的文字。
    pub folder: &'a str,
}

/// 返回右键菜单上文件和文件夹两项的文字，同安装程序的 `OpenFileVerb`、`OpenFolderVerb`：
/// 简体中文、繁体中文各有译文，其他语言用英文，安装程序也按系统的语言选。
pub(super) fn menu_labels(locale: Locale) -> (&'static str, &'static str) {
    match locale {
        Locale::ZhCn => ("通过 Forge 打开", "在 Forge 中打开"),
        Locale::ZhHant => ("透過 Forge 開啟", "在 Forge 中開啟"),
        Locale::EnUs => ("Open with Forge", "Open in Forge"),
    }
}

/// 右键菜单是否显示：当前用户或全机之下登记了它，并且没有被遮住。
pub(super) fn menu_on(registry: &impl Registry) -> bool {
    let key = menu_key(MENU_CLASSES[0]);
    let command = format!(r"{key}\command");
    let added = registry.has_key(false, &command) || registry.has_key(true, &command);
    added && !registry.has_value(&key, "LegacyDisable")
}

/// 打开或关闭右键菜单，`record` 为真时记下这一选择（安装程序静默升级时沿用）。
///
/// 全机之下已经登记时不重复登记，关闭时只遮住它。
pub(super) fn set_menu(registry: &mut impl Registry, menu: Option<&Menu<'_>>, record: bool) {
    let machine = registry.has_key(true, &format!(r"{}\command", menu_key(MENU_CLASSES[0])));
    for class in MENU_CLASSES {
        let key = menu_key(class);
        match menu {
            Some(_) if machine => registry.delete_value(&key, "LegacyDisable"),
            Some(menu) => {
                let (label, target) = match class {
                    "*" => (menu.file, "%1"),
                    _ => (menu.folder, "%V"),
                };
                let exe = menu.exe.display();
                registry.delete_value(&key, "LegacyDisable");
                registry.set_text(&key, "", label);
                registry.set_text(&key, "Icon", &format!("{exe},0"));
                let command = format!(r#""{exe}" "{target}""#);
                registry.set_text(&format!(r"{key}\command"), "", &command);
            }
            None if machine => registry.set_text(&key, "LegacyDisable", ""),
            None => registry.delete_tree(&key),
        }
    }
    if record {
        registry.set_number(CHOICES, "ContextMenu", u32::from(menu.is_some()));
    }
}

/// Forge 是否列在各文件类型的候选程序中。
pub(super) fn types_on(registry: &impl Registry) -> bool {
    FILE_TYPES.iter().any(|kind| {
        let (key, name) = listing(kind);
        registry.has_value(&key, &name)
    })
}

/// 把 Forge 列入各文件类型的候选程序，或从中去掉，并记下这一选择。
pub(super) fn set_types(registry: &mut impl Registry, on: bool) {
    for kind in FILE_TYPES {
        let (key, name) = listing(kind);
        if on {
            registry.set_text(&key, &name, "");
        } else {
            registry.delete_value(&key, &name);
            registry.delete_if_empty(&key);
            registry.delete_if_empty(&format!(r"Software\Classes\.{kind}"));
        }
    }
    registry.set_number(CHOICES, "FileTypes", u32::from(on));
}

/// 「默认应用」页读取的能力描述所在的注册表项。
pub(super) const CAPABILITIES: &str = r"Software\Forge\Capabilities";

/// 各应用登记能力描述位置的注册表项，值名是 Windows 设置中的应用名。
const REGISTERED_APPLICATIONS: &str = r"Software\RegisteredApplications";

/// 没有对应类型的 `ProgID` 时，各文件类型共用的 `ProgID`。
const SHARED_CLASS: &str = "forge.file";

/// 返回「默认应用」页中 Forge 的说明文字，其他语言用英文。
pub(super) fn capability_description(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "更轻、更快、更舒适的桌面编辑器",
        Locale::ZhHant => "更輕、更快、更舒適的桌面編輯器",
        Locale::EnUs => "A lighter, faster, more comfortable desktop editor",
    }
}

/// 在当前用户之下把 Forge 登记为 Windows 的「默认应用」页中可选的应用，不改变任何默认程序。
///
/// 每个文件类型指向 `forge.<类型>`（安装程序在当前用户或全机之下登记了它的打开命令时），否则
/// 指向共用的 `forge.file`，后者以 `exe` 为打开命令和图标，重复登记时更新路径。
pub(super) fn register_default_apps(registry: &mut impl Registry, exe: &Path, description: &str) {
    let associations = format!(r"{CAPABILITIES}\FileAssociations");
    registry.set_text(CAPABILITIES, "ApplicationName", "Forge");
    registry.set_text(CAPABILITIES, "ApplicationDescription", description);
    let mut shared = false;
    for kind in FILE_TYPES {
        let class = format!("forge.{kind}");
        let command = format!(r"Software\Classes\{class}\shell\open\command");
        let own = registry.has_key(false, &command) || registry.has_key(true, &command);
        shared |= !own;
        let class = if own { class.as_str() } else { SHARED_CLASS };
        registry.set_text(&associations, &format!(".{}", kind.to_lowercase()), class);
    }
    if shared {
        let key = format!(r"Software\Classes\{SHARED_CLASS}");
        let exe = exe.display();
        registry.set_text(&key, "", "Forge File");
        registry.set_text(&format!(r"{key}\DefaultIcon"), "", &format!("{exe},0"));
        let command = format!(r#""{exe}" "%1""#);
        registry.set_text(&format!(r"{key}\shell\open\command"), "", &command);
    }
    registry.set_text(REGISTERED_APPLICATIONS, "Forge", CAPABILITIES);
}
