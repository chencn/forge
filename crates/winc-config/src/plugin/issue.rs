//! 清单问题的原因与位置。
//!
//! 解析条目时，无效的原因记为 [`Issue`]，其中的路径相对于条目。汇总时加上条目在清单中的位置，
//! 生成带有条目序号与名称的说明文字 [`Found`]，供插件页面显示，并供清单检查定位到键或值。

use std::collections::BTreeMap;

use winc_i18n::t;

use crate::Json;

mod fields;
pub(crate) use fields::*;

/// 清单路径中的一步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// 对象的键。
    Key(String),
    /// 数组的序号，从 0 开始。
    Index(usize),
}

/// 问题在清单中的位置。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Spot {
    /// 从清单顶层起的路径。
    pub steps: Vec<Step>,
    /// 是否指向路径最后一个键本身，而不是它的值。
    pub key: bool,
    /// 值为字符串时要标出的其中一段文字。
    pub needle: Option<String>,
    /// 直接给出的字节偏移，用于无法按路径定位的问题。
    pub offset: Option<usize>,
}

/// 清单中的一个问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// 说明文字。
    pub message: String,
    /// 所在位置。
    pub spot: Spot,
    /// 是否为错误：条目或清单因此无效。否则是被忽略的内容。
    pub error: bool,
}

impl Found {
    /// 清单顶层的问题，路径从清单顶层起。
    pub fn top(issue: Issue) -> Self {
        Self {
            message: issue.text(),
            spot: issue.spot(Vec::new()),
            error: true,
        }
    }

    /// 位于清单文字中字节偏移 `offset` 处的问题。
    pub fn at_offset(reason: Reason, offset: usize) -> Self {
        Self {
            message: Issue::from(reason).text(),
            spot: Spot {
                offset: Some(offset),
                ..Spot::default()
            },
            error: true,
        }
    }
}

/// 可被其他条目按名称引用的条目种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Declared {
    /// 设置，按 `key` 引用。
    Setting,
    /// 运行时输入，按 `key` 引用。
    Input,
    /// 命令，按 `id` 引用。
    Command,
    /// 对话框，按 `id` 引用。
    Dialog,
    /// 页面，按 `id` 引用。
    Page,
    /// 快速打开面板的来源，按 `id` 引用。
    Picker,
}

impl Declared {
    /// 返回 `contributes` 中字段 `field` 的条目种类及其名称所在的键。
    fn of(field: &str) -> Option<(Self, &'static str)> {
        match field {
            "settings" => Some((Self::Setting, "key")),
            "inputs" => Some((Self::Input, "key")),
            "commands" => Some((Self::Command, "id")),
            "dialogs" => Some((Self::Dialog, "id")),
            "pages" => Some((Self::Page, "id")),
            "pickerProviders" => Some((Self::Picker, "id")),
            _ => None,
        }
    }
}

/// 解析清单时收集的问题。
#[derive(Debug, Default)]
pub(crate) struct Report {
    /// 按发现顺序排列的问题。
    pub found: Vec<Found>,
    /// 已读取的可引用条目：值为 `None` 时有效，否则是因无效而去掉的条目，写作 `<用法>[<序号>]`。
    names: BTreeMap<(Declared, String), Option<String>>,
}

impl Report {
    /// 记下路径从清单顶层起的问题。
    pub fn top(&mut self, issue: Issue, error: bool) {
        let issue = self.resolve(issue);
        self.found.push(Found {
            error,
            ..Found::top(issue)
        });
    }

    /// 记下 `contributes.<field>` 第 `index` 项（从 0 开始）已读取。`kept` 为假时该项因无效而
    /// 去掉，此前已有同名的有效条目时不改变记录。
    pub fn declare(&mut self, field: &str, index: usize, item: &Json, kept: bool) {
        let Some((kind, key)) = Declared::of(field) else {
            return;
        };
        let Some(name) = item.get(key).and_then(Json::as_str) else {
            return;
        };
        let name = (kind, name.to_owned());
        if kept {
            self.names.insert(name, None);
        } else {
            (self.names.entry(name)).or_insert_with(|| Some(format!("{field}[{}]", index + 1)));
        }
    }

    /// 记下 `contributes.<field>` 第 `index` 项读取后又被去掉。
    pub fn withdraw(&mut self, field: &str, index: usize, item: &Json) {
        if let Some((kind, key)) = Declared::of(field)
            && let Some(name) = item.get(key).and_then(Json::as_str)
        {
            let entry = format!("{field}[{}]", index + 1);
            self.names.insert((kind, name.to_owned()), Some(entry));
        }
    }

    /// 名为 `name` 的 `kind` 条目因无效而去掉，且没有同名的有效条目时，返回该条目的位置。
    pub fn invalid(&self, kind: Declared, name: &str) -> Option<&str> {
        self.names.get(&(kind, name.to_owned()))?.as_deref()
    }

    /// 返回因无效而去掉的条目名称及其位置，用于在解析之后检查引用。
    pub fn invalid_names(&self) -> Vec<(Declared, String, String)> {
        (self.names.iter())
            .filter_map(|((kind, name), entry)| Some((*kind, name.clone(), entry.clone()?)))
            .collect()
    }

    /// 引用的设置、输入或对话框行指向因无效而去掉的条目时，把原因换成指向该条目的说明，
    /// 而不是说没有声明。
    fn resolve(&self, mut issue: Issue) -> Issue {
        let invalid = |kinds: &[Declared], name: &String| {
            let entry = kinds.iter().find_map(|kind| self.invalid(*kind, name))?;
            Some((name.clone(), entry.to_owned()))
        };
        let replaced = match &issue.reason {
            Reason::UnknownSetting(name) | Reason::DefaultSetting(name) => {
                invalid(&[Declared::Setting], name).map(|(n, at)| Reason::InvalidSetting(n, at))
            }
            Reason::UnknownInput(name) => {
                invalid(&[Declared::Input], name).map(|(n, at)| Reason::InvalidInput(n, at))
            }
            Reason::UnknownRow(name) => invalid(&[Declared::Setting, Declared::Input], name)
                .map(|(n, at)| Reason::InvalidRow(n, at)),
            _ => None,
        };
        if let Some(reason) = replaced {
            issue.reason = reason;
        }
        issue
    }

    /// 记下 `contributes.<field>` 第 `index` 项（从 0 开始）的问题，说明文字带有条目的序号与名称。
    pub fn entry(&mut self, field: &str, index: usize, item: &Json, issue: Issue, error: bool) {
        let base = vec![Step::Key("contributes".to_owned())];
        self.entry_in(base, field, index, item, issue, error);
    }

    /// 记下清单顶层数组 `field` 第 `index` 项（从 0 开始）的问题，说明文字与
    /// [`Report::entry`] 相同。
    pub fn top_entry(&mut self, field: &str, index: usize, item: &Json, issue: Issue, error: bool) {
        self.entry_in(Vec::new(), field, index, item, issue, error);
    }

    /// 记下 `base` 之下 `<field>` 第 `index` 项的问题。
    fn entry_in(
        &mut self,
        mut base: Vec<Step>,
        field: &str,
        index: usize,
        item: &Json,
        issue: Issue,
        error: bool,
    ) {
        let issue = self.resolve(issue);
        let reason = issue.text();
        let position = index + 1;
        let message = match entry_name(field, item) {
            Some(name) => t!(
                "config-plugin-entry-named",
                field = field,
                index = position,
                name = name,
                reason = reason
            ),
            None => t!(
                "config-plugin-entry",
                field = field,
                index = position,
                reason = reason
            ),
        };
        base.extend([Step::Key(field.to_owned()), Step::Index(index)]);
        self.found.push(Found {
            message,
            spot: issue.spot(base),
            error,
        });
    }

    /// 记下位于 `steps`（从清单顶层起）的问题。位于某个贡献条目或顶层 `requires` 的一项之内时
    /// 按条目报告。
    pub fn path(&mut self, root: &Json, steps: Vec<Step>, key: bool, reason: Reason, error: bool) {
        if let [
            Step::Key(top),
            Step::Key(field),
            Step::Index(index),
            rest @ ..,
        ] = steps.as_slice()
            && top == "contributes"
            && let Some(item) = root
                .get("contributes")
                .and_then(|value| value.get(field))
                .and_then(Json::as_array)
                .and_then(|items| items.get(*index))
        {
            let issue = Issue {
                reason,
                at: rest.to_vec(),
                key,
                needle: None,
            };
            let (field, index) = (field.clone(), *index);
            self.entry(&field, index, item, issue, error);
            return;
        }
        if let [Step::Key(field), Step::Index(index), rest @ ..] = steps.as_slice()
            && field == "requires"
            && let Some(item) = root
                .get(field)
                .and_then(Json::as_array)
                .and_then(|items| items.get(*index))
        {
            let issue = Issue {
                reason,
                at: rest.to_vec(),
                key,
                needle: None,
            };
            self.top_entry("requires", *index, item, issue, error);
            return;
        }
        let issue = Issue {
            reason,
            at: steps,
            key,
            needle: None,
        };
        self.top(issue, error);
    }
}

/// 返回条目用于说明文字的名称：标识、键、语言、路径或执行目标。没有时返回 `None`。
fn entry_name(field: &str, item: &Json) -> Option<String> {
    let object = item.as_object()?;
    let key = match field {
        "commands" | "dialogs" | "pages" => "id",
        "languages" if object.contains_key("id") => "id",
        "languageServers" if object.contains_key("languages") => "command",
        "languages" | "languageServers" | "formatters" | "fixers" => "language",
        "debuggers" => "type",
        "settings" | "inputs" | "keybindings" => "key",
        "snippets" => "path",
        "requires" => "program",
        "menus" | "buttons" => "command",
        _ => return None,
    };
    let name = object.get(key)?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// 字段应有的值类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expected {
    /// 非空字符串。
    Text,
    /// 字符串，可以为空。
    String,
    /// 布尔值。
    Bool,
    /// 有限的数字。
    Number,
    /// 数组。
    Array,
    /// 字符串数组。
    Strings,
    /// 字符串或字符串数组。
    StringOrStrings,
    /// 对象。
    Object,
    /// 字符串或对象。
    StringOrObject,
    /// `true`、`false` 或条件对象。
    BoolOrObject,
    /// 两个非空字符串组成的数组。
    Pair,
    /// 单个字符。
    Char,
    /// 单个值或一组值，值为布尔值、有限的数字或字符串。
    Scalars,
}

/// 条目或字段无效的原因。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Reason {
    /// 缺少必需的字段，值为字段名。
    Missing(&'static str),
    /// 缺少必需的字段，同时给出可用的取值。
    MissingOneOf(&'static str, &'static [&'static str]),
    /// 值的类型不对。
    Type(Expected),
    /// 值不在可用的取值之中。
    NotOneOf(String, &'static [&'static str]),
    /// 未知的键，可能给出拼写相近的键。
    UnknownKey(Option<&'static str>, &'static [&'static str]),
    /// 键在同一对象中出现多次。
    DuplicateKey,
    /// 命令或对话框的标识无效。
    BadId(String),
    /// 命令或对话框的标识含有点号。
    DottedId(String),
    /// 语言标识无效。
    BadLanguage(String),
    /// 设置或输入的键无效。
    BadKey(String),
    /// 环境变量名无效。
    BadEnvName(String),
    /// 插件内的相对路径无效。
    BadPath(String),
    /// `localBin` 的一项不是可用的相对路径。
    BadLocalBin(String),
    /// `interpreter` 的 `paths` 中的一项不是可用的相对路径。
    BadInterpreterPath(String),
    /// 扩展名无效。
    BadExtension(String),
    /// 文件名无效。
    BadFileName(String),
    /// 主机模式无效。
    BadHost(String),
    /// 预编译程序的下载地址不是不含空白与控制字符的 `https://` 地址。
    BadBinaryUrl(String),
    /// 预编译程序的校验值不是 64 位小写十六进制。
    BadSha256(String),
    /// `projectFiles` 中的路径无效，同时给出段数上限。
    BadProjectFile(String, usize),
    /// 列表中有重复的值。
    Duplicate(String),
    /// 数组或对象不能为空。
    Empty,
    /// 整数超出范围。
    Range(usize, usize),
    /// 数组的项数超过上限。
    TooMany(usize),
    /// 系统不在顶层 `platforms` 之中。
    UndeclaredPlatform(String),
    /// 字段只能用于后台运行的命令。
    OnlyBackground,
    /// 字段不适用于所写的类型。
    NotForType(String),
    /// 字段需要另一个字段同时出现。
    Requires(&'static str),
    /// 字段不能与另一个字段同时出现。
    Exclusive(&'static str),
    /// 条目须恰好写出其中一个字段。
    NeedsOne(&'static [&'static str]),
    /// 条目须至少写出其中一个字段。
    NeedsAny(&'static [&'static str]),
    /// `min` 大于 `max`。
    MinAboveMax,
    /// 正则表达式无效。
    BadRegex(String),
    /// 文字超过字节数上限。
    TooLong(usize),
    /// 文字超过字符数上限。
    TooManyChars(usize),
    /// 值不是可选项之一。
    NotAnOption(String, Vec<String>),
    /// 数值超出范围，值为数值与范围。
    OutOfRange(String, String),
    /// 数值不是整数。
    NotInteger(String),
    /// 文字不匹配 `pattern`。
    PatternMismatch(String),
    /// 路径设置不是绝对路径或以 `~/` 开头的路径。
    NotGlobalPath(String),
    /// 路径的扩展名不在 `extensions` 之中。
    ExtensionMismatch(String),
    /// 字段不能用于机密设置或机密输入。
    NotForSecret,
    /// 文字中不能引用运行时输入。
    InputReference,
    /// 文字中不能引用所写的多目标变量。
    FilesReference(&'static str),
    /// 只能作为整个参数引用的设置或输入出现在其他位置，值为引用的写法。
    WholeArgument(String),
    /// 交给 shell 的命令行同时含有变量和不允许的文字，值为这段文字。
    ShellText(String),
    /// 按原文传递的参数中引用了变量，值为引用的写法。
    FlagVariable(String),
    /// 工作目录不是相对路径，也不以目录变量开头。
    BadCwd(String),
    /// 引用了未声明的设置。
    UnknownSetting(String),
    /// 引用了未声明的输入。
    UnknownInput(String),
    /// 引用了未知的变量。
    UnknownVariable(String),
    /// 工具命令中使用了插件命令的变量。
    ToolVariable(String),
    /// 语言服务器命令中使用了占位符之外的变量。
    ServerVariable(String),
    /// 机密值只能在 `env` 中引用。
    SecretReference,
    /// 条件读取了机密设置。
    SecretCondition(String),
    /// 条件读取了取值为数组的多选设置或输入。
    FlagsCondition(String),
    /// `discover` 的文件模式不是相对于项目或以 `~/` 开头的路径。
    DiscoverPattern(String),
    /// `discover` 的 `path` 模式不是一个程序名。
    DiscoverName(String),
    /// 列出候选值的命令引用了菜单打开时无法取得的值。
    DiscoverVariable(String),
    /// `discover` 的 `auto` 不是程序名、绝对路径或以 `~/` 开头的路径。
    DiscoverAuto(String),
    /// `gitHosts` 引用的不是字符串设置。
    HostSetting(String),
    /// 权限不覆盖所启动的程序。
    Uncovered(String),
    /// 命令行不是单个程序调用，只有 `process` 权限能覆盖。
    UncoveredLine,
    /// 调试适配器只能由 `process` 权限覆盖。
    UncoveredDebugger,
    /// 交给 shell 的命令启动的程序只有限定参数的权限，它只覆盖 `"shell": false` 的命令。
    InvocationOnlyDirect(String),
    /// 直接启动的程序只有限定参数的权限，参数开头与它要求的不同，另附要求的参数。
    InvocationArgs(String, Vec<String>),
    /// 不经 shell 启动的命令在程序名后写了参数。
    DirectArguments(String),
    /// 权限引用了 `${plugin:dir}` 之外的变量。
    PermissionVariable(String),
    /// `${file:nearest:<name>}` 中的名称不是单个文件或目录名。
    BadNearest(String),
    /// `${plugin:dir}` 写在 `command`、`args` 与 `cwd` 之外的字段中。
    PluginDirField,
    /// 没有 `process` 权限的命令设置了改变程序查找或加载的环境变量。
    LookupEnv(String),
    /// 环境变量名以 Winc 保留的 `WINC_` 开头。
    ReservedEnv(String),
    /// 引用的问题模式名称未定义，另附可用的名称。
    UnknownPattern(String, String),
    /// 引用的命名问题模式本身有问题。
    BrokenPattern(String),
    /// 命名问题模式引用了另一个命名问题模式。
    NestedPattern(String),
    /// 整段为 `%<key>%` 的文字引用的键在语言文件中没有译文。
    MissingLocaleKey(String),
    /// 字段指向的插件内文件不存在。
    MissingFile(String),
    /// 引用的设置因无效而去掉：名称与该设置条目的位置。
    InvalidSetting(String, String),
    /// 引用的输入因无效而去掉：名称与该输入条目的位置。
    InvalidInput(String, String),
    /// 对话框行的键对应的设置或输入因无效而去掉：键与该条目的位置。
    InvalidRow(String, String),
    /// 运行的本插件命令因无效而去掉：目标与该命令条目的位置。
    InvalidCommand(String, String),
    /// 打开的本插件对话框因无效而去掉：目标与该对话框条目的位置。
    InvalidDialog(String, String),
    /// 打开的本插件页面因无效而去掉：目标与该页面条目的位置。
    InvalidPage(String, String),
    /// `winc:` 之后不是内置图标的名称。
    UnknownIcon(String),
    /// 菜单项的图标不是内置图标。
    MenuIcon,
    /// 按系统取值的对象中有系统名称之外的键。
    BadPlatformKey(String),
    /// 按系统取值的对象缺少某个系统的值，也没有 `default`。
    NoPlatformValue(&'static str),
    /// 按系统取值的键不会用于条目运行的任何系统。
    UnusedPlatformValue,
    /// `runOnSave` 不能与所写的字段值一起使用。
    SaveConflict(&'static str, String),
    /// `runOnSave` 不能用于引用输入或选区的命令。
    SaveInteractive,
    /// 写了 `confirm` 的命令忽略 `runOnSave`。
    ConfirmIgnoresSave,
    /// 设置或输入的键已被前面的设置或输入使用。
    KeyTaken(String),
    /// 对话框标识已被前面的对话框使用。
    DialogTaken(String),
    /// 页面标识已被前面的页面使用。
    PageTaken(String),
    /// 来源标识已被前面的来源使用。
    PickerTaken(String),
    /// 来源的前缀已被前面的来源使用。
    TriggerTaken(String),
    /// 来源的前缀无效。
    BadTrigger(String),
    /// 变量不能用于这里，`picker:` 变量只用于来源的命令。
    PickerVariable(String),
    /// 目标不是本插件的来源。
    UnknownPicker(String),
    /// 目标是本插件中因无效而去掉的来源，附条目的位置。
    InvalidPicker(String, String),
    /// 页面和 `main:` 目标需要有效的顶层 `main`。
    NoMain,
    /// `main` 的命令引用了 `${plugin:dir}` 之外的变量。
    MainVariable(String),
    /// 目标不是本插件的页面。
    UnknownPage(String),
    /// 目标不是本插件的主进程动作。
    UnknownMain(String),
    /// 条目数超过上限，值为上限。
    Limit(usize),
    /// 扩展名含有大写字母。
    UpperExtension(String),
    /// 片段菜单项只能出现在编辑区与选区菜单。
    SnippetLocation(String),
    /// 图标不是 SVG 文件。
    NotSvg,
    /// 新语言的标识是内置语言。
    BuiltInLanguage(String),
    /// `extends` 指定的语言不是内置语言。
    NotBuiltInLanguage(String),
    /// 执行目标的写法无效。
    BadTarget(String),
    /// 快捷键的步骤只能使用编辑器命令或片段。
    StepTarget(String),
    /// 目标既不是内置命令，也不是本插件的命令。
    UnknownCommand(String),
    /// `install` 不是本插件的命令。
    UnknownInstall(String),
    /// 目标不是本插件的对话框。
    UnknownDialog(String),
    /// 不含点号的目标既是内置命令的名称，也是本插件的命令，运行的是本插件的命令。
    ShadowsBuiltin(String),
    /// 对话框中的按钮只能运行命令。
    DialogTarget(String),
    /// 对话框没有字段，也没有命令按钮。
    EmptyDialog,
    /// 对话框行的键既不是设置也不是输入。
    UnknownRow(String),
    /// 字段只能用于对话框行的条件。
    RowOnly,
    /// 对话框行的条件引用了对话框中没有的设置或输入。
    UnshownValue(String),
    /// 底部有多个应用按钮。
    ApplyTwice,
    /// `optionLabels` 的项数与 `options` 不同。
    OptionLabels(usize),
    /// 缩进单位含有空格与制表符以外的字符。
    Indent,
    /// 文字为空或含有换行。
    LineBreak,
    /// 数组不是严格递增。
    NotIncreasing,
    /// 问题模式的捕获组无效。
    Group,
    /// 绝对路径变量不在路径开头。
    AbsoluteInside(String),
    /// 输入的默认值引用了未声明或类型不符的设置。
    DefaultSetting(String),
    /// 候选路径的数量不符。
    CandidateCount(usize),
    /// 候选路径无效。
    CandidatePath(String, usize),
    /// 版本号无效。
    BadVersion(String),
    /// 版本范围无效。
    BadRange(String),
    /// 插件标识无效。
    BadPluginId(String),
    /// 权限条目无效。
    BadPermission(String),
    /// 权限中的程序名带有参数。
    ProgramArguments(String),
    /// 需要的程序不是不带路径和参数的程序名。
    BadProgram(String),
    /// 需要的程序中的引用不是整个值，或不是对设置的引用。
    ProgramReference(String),
    /// 需要的程序引用的设置不是文件设置，也不是选项都是程序的选择设置。
    ProgramSetting(String),
    /// `fallback` 只用于引用设置的需要的程序。
    FallbackNeedsSetting,
    /// 地址不是带主机名的 `https://` 地址。
    BadUrl(String),
    /// 同一列表中前面的项已要求同一程序。
    RepeatedProgram(String),
    /// 清单顶层不是对象。
    RootNotObject,
    /// 清单不是有效的 JSONC。
    Syntax(String, usize, usize),
}

/// 条目或字段无效的原因及其相对于条目的位置。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Issue {
    /// 原因。
    pub reason: Reason,
    /// 相对于条目的路径。
    pub at: Vec<Step>,
    /// 是否指向路径最后一个键本身。
    pub key: bool,
    /// 值为字符串时要标出的其中一段文字。
    pub needle: Option<String>,
}

impl From<Reason> for Issue {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            at: Vec::new(),
            key: false,
            needle: None,
        }
    }
}

impl Issue {
    /// 在路径前加上键 `key`。
    #[must_use]
    pub fn at(mut self, key: &str) -> Self {
        self.at.insert(0, Step::Key(key.to_owned()));
        self
    }

    /// 在路径前加上数组序号 `index`（从 0 开始）。
    #[must_use]
    pub fn index(mut self, index: usize) -> Self {
        self.at.insert(0, Step::Index(index));
        self
    }

    /// 指向路径最后一个键本身。
    #[must_use]
    pub fn on_key(mut self) -> Self {
        self.key = true;
        self
    }

    /// 标出字符串值中的一段文字。
    #[must_use]
    pub fn marking(mut self, needle: &str) -> Self {
        self.needle = Some(needle.to_owned());
        self
    }

    /// 返回以 `base` 为前缀的位置。
    fn spot(self, mut base: Vec<Step>) -> Spot {
        base.extend(self.at);
        Spot {
            steps: base,
            key: self.key,
            needle: self.needle,
            offset: None,
        }
    }

    /// 返回原因的说明文字，字段名写作相对于条目的路径。
    pub fn text(&self) -> String {
        let key = display(&self.at);
        self.reason.text(&key)
    }
}

/// 把路径写成 `a.b[2].c`，序号从 1 开始。
pub(crate) fn display(steps: &[Step]) -> String {
    let mut out = String::new();
    for step in steps {
        match step {
            Step::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(key);
            }
            Step::Index(index) => out.push_str(&format!("[{}]", index + 1)),
        }
    }
    out
}

/// 把文字写成带引号的 JSON 字符串。
pub(crate) fn quoted(text: &str) -> String {
    Json::String(text.to_owned()).compact()
}

/// 把一组取值写成带引号的列表，最后两项以「或」连接。
fn list<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let values: Vec<String> = values.into_iter().map(quoted).collect();
    match values.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => {
            let head = head.join(t!("config-plugin-list-separator"));
            t!("config-plugin-list-or", head = head, last = last.as_str())
        }
    }
}

fn expected(kind: Expected) -> &'static str {
    match kind {
        Expected::Text => t!("config-plugin-expect-text"),
        Expected::String => t!("config-plugin-expect-string"),
        Expected::Bool => t!("config-plugin-expect-bool"),
        Expected::Number => t!("config-plugin-expect-number"),
        Expected::Array => t!("config-plugin-expect-array"),
        Expected::Strings => t!("config-plugin-expect-strings"),
        Expected::StringOrStrings => t!("config-plugin-expect-string-or-strings"),
        Expected::Object => t!("config-plugin-expect-object"),
        Expected::StringOrObject => t!("config-plugin-expect-string-or-object"),
        Expected::BoolOrObject => t!("config-plugin-expect-bool-or-object"),
        Expected::Pair => t!("config-plugin-expect-pair"),
        Expected::Char => t!("config-plugin-expect-char"),
        Expected::Scalars => t!("config-plugin-expect-scalars"),
    }
}

impl Reason {
    /// 返回说明文字，`path` 是问题所在字段相对于条目的路径，为空时指条目本身。
    fn text(&self, path: &str) -> String {
        let named = |path: &str| {
            if path.is_empty() {
                t!("config-plugin-the-entry").to_owned()
            } else {
                t!("config-plugin-key", key = path)
            }
        };
        let joined = |name: &str| {
            if path.is_empty() {
                named(name)
            } else {
                named(&format!("{path}.{name}"))
            }
        };
        let key = named(path);
        let key = key.as_str();
        match self {
            Self::Missing(name) => t!("config-plugin-missing", key = joined(name)),
            Self::MissingOneOf(name, values) => t!(
                "config-plugin-missing-choice",
                key = joined(name),
                values = list(values.iter().copied())
            ),
            Self::Type(kind) => t!("config-plugin-type", key = key, expected = expected(*kind)),
            Self::NotOneOf(value, values) => t!(
                "config-plugin-not-one-of",
                key = key,
                value = value.as_str(),
                values = list(values.iter().copied())
            ),
            Self::UnknownKey(Some(suggestion), _) => t!(
                "config-plugin-unknown-key-suggest",
                key = key,
                suggestion = *suggestion
            ),
            Self::UnknownKey(None, allowed) => t!(
                "config-plugin-unknown-key",
                key = key,
                values = list(allowed.iter().copied())
            ),
            Self::DuplicateKey => t!("config-plugin-duplicate-key", key = key),
            Self::BadId(value) => t!("config-plugin-bad-id", key = key, value = quoted(value)),
            Self::DottedId(value) => {
                t!("config-plugin-dotted-id", key = key, value = quoted(value))
            }
            Self::BadLanguage(value) => {
                t!(
                    "config-plugin-bad-language",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadKey(value) => t!("config-plugin-bad-key", key = key, value = quoted(value)),
            Self::BadEnvName(value) => t!("config-plugin-bad-env-name", value = quoted(value)),
            Self::BadPath(value) => t!("config-plugin-bad-path", key = key, value = quoted(value)),
            Self::BadLocalBin(value) => {
                t!(
                    "config-plugin-bad-local-bin",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadInterpreterPath(value) => {
                let value = quoted(value);
                t!(
                    "config-plugin-bad-interpreter-path",
                    key = key,
                    value = value
                )
            }
            Self::BadExtension(value) => {
                t!(
                    "config-plugin-bad-extension",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadFileName(value) => {
                t!(
                    "config-plugin-bad-file-name",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadHost(value) => t!("config-plugin-bad-host", key = key, value = quoted(value)),
            Self::BadBinaryUrl(value) => t!(
                "config-plugin-bad-binary-url",
                key = key,
                value = quoted(value)
            ),
            Self::BadSha256(value) => {
                t!("config-plugin-bad-sha256", key = key, value = quoted(value))
            }
            Self::BadProjectFile(value, limit) => t!(
                "config-plugin-bad-project-file",
                key = key,
                value = quoted(value),
                limit = *limit
            ),
            Self::Duplicate(value) => {
                t!("config-plugin-duplicate", key = key, value = value.as_str())
            }
            Self::Empty => t!("config-plugin-empty", key = key),
            Self::Range(min, max) => t!("config-plugin-range", key = key, min = *min, max = *max),
            Self::TooMany(limit) => t!("config-plugin-too-many", key = key, limit = *limit),
            Self::UndeclaredPlatform(value) => t!(
                "config-plugin-undeclared-platform",
                key = key,
                value = quoted(value)
            ),
            Self::OnlyBackground => t!("config-plugin-only-background", key = key),
            Self::NotForType(kind) => {
                t!(
                    "config-plugin-not-for-type",
                    key = key,
                    value = quoted(kind)
                )
            }
            Self::Requires(other) => t!("config-plugin-requires", key = key, other = *other),
            Self::Exclusive(other) => t!("config-plugin-exclusive", key = key, other = *other),
            Self::NeedsOne(values) => t!(
                "config-plugin-needs-one",
                key = key,
                values = list(values.iter().copied())
            ),
            Self::NeedsAny(values) => t!(
                "config-plugin-needs-any",
                key = key,
                values = list(values.iter().copied())
            ),
            Self::MinAboveMax => t!("config-plugin-min-above-max", key = key),
            Self::BadRegex(error) => {
                t!("config-plugin-bad-regex", key = key, error = error.as_str())
            }
            Self::TooLong(limit) => t!("config-plugin-too-long", key = key, limit = *limit),
            Self::TooManyChars(limit) => {
                t!("config-plugin-too-many-chars", key = key, limit = *limit)
            }
            Self::NotAnOption(value, options) => t!(
                "config-plugin-not-an-option",
                key = key,
                value = value.as_str(),
                values = list(options.iter().map(String::as_str))
            ),
            Self::OutOfRange(value, range) => t!(
                "config-plugin-out-of-range",
                key = key,
                value = value.as_str(),
                range = range.as_str()
            ),
            Self::NotInteger(value) => {
                t!(
                    "config-plugin-not-integer",
                    key = key,
                    value = value.as_str()
                )
            }
            Self::PatternMismatch(value) => {
                t!(
                    "config-plugin-pattern-mismatch",
                    key = key,
                    value = value.as_str()
                )
            }
            Self::NotGlobalPath(value) => {
                t!(
                    "config-plugin-not-global-path",
                    key = key,
                    value = value.as_str()
                )
            }
            Self::ExtensionMismatch(value) => t!(
                "config-plugin-extension-mismatch",
                key = key,
                value = value.as_str()
            ),
            Self::NotForSecret => t!("config-plugin-not-for-secret", key = key),
            Self::InputReference => t!("config-plugin-input-reference", key = key),
            Self::FilesReference(name) => {
                t!("config-plugin-files-reference", key = key, value = *name)
            }
            Self::WholeArgument(name) => {
                t!(
                    "config-plugin-whole-argument",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::ShellText(text) => {
                t!("config-plugin-shell-text", key = key, value = text.as_str())
            }
            Self::FlagVariable(name) => {
                t!(
                    "config-plugin-flag-variable",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::BadCwd(value) => t!("config-plugin-bad-cwd", key = key, value = quoted(value)),
            Self::UnknownSetting(name) => {
                t!(
                    "config-plugin-unknown-setting",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::UnknownInput(name) => {
                t!(
                    "config-plugin-unknown-input",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::UnknownVariable(name) => {
                t!(
                    "config-plugin-unknown-variable",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::ToolVariable(name) => {
                t!(
                    "config-plugin-tool-variable",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::ServerVariable(name) => {
                t!(
                    "config-plugin-server-variable",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::SecretReference => t!("config-plugin-secret-reference", key = key),
            Self::SecretCondition(name) => {
                t!(
                    "config-plugin-secret-condition",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::DiscoverPattern(value) => t!(
                "config-plugin-discover-pattern",
                key = key,
                value = quoted(value)
            ),
            Self::DiscoverName(value) => t!(
                "config-plugin-discover-name",
                key = key,
                value = quoted(value)
            ),
            Self::DiscoverVariable(name) => t!(
                "config-plugin-discover-variable",
                key = key,
                value = name.as_str()
            ),
            Self::DiscoverAuto(value) => t!(
                "config-plugin-discover-auto",
                key = key,
                value = quoted(value)
            ),
            Self::FlagsCondition(name) => {
                t!(
                    "config-plugin-flags-condition",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::HostSetting(name) => {
                t!(
                    "config-plugin-host-setting",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::Uncovered(program) => {
                let value = quoted(program);
                if super::permissions::valid_name(program) {
                    t!("config-plugin-uncovered", key = key, value = value)
                } else if program.contains("${setting:") {
                    t!("config-plugin-uncovered-setting", key = key, value = value)
                } else {
                    t!("config-plugin-uncovered-path", key = key, value = value)
                }
            }
            Self::UncoveredLine => t!("config-plugin-uncovered-line", key = key),
            Self::UncoveredDebugger => t!("config-plugin-uncovered-debugger", key = key),
            Self::InvocationOnlyDirect(program) => t!(
                "config-plugin-invocation-shell",
                key = key,
                value = quoted(program)
            ),
            Self::InvocationArgs(program, start) => {
                let start: Vec<String> = start.iter().map(|arg| quoted(arg)).collect();
                t!(
                    "config-plugin-invocation-args",
                    key = key,
                    value = quoted(program),
                    args = start.join(", ")
                )
            }
            Self::BadPlatformKey(_) => t!("config-plugin-bad-platform-key", key = key),
            Self::NoPlatformValue(platform) => t!(
                "config-plugin-no-platform-value",
                key = key,
                value = quoted(platform)
            ),
            Self::UnusedPlatformValue => t!("config-plugin-unused-platform-value", key = key),
            Self::UnknownIcon(name) => t!(
                "config-plugin-unknown-icon",
                key = key,
                value = quoted(&format!("winc:{name}")),
                names = super::icons::BUILTIN_ICONS.join(", ")
            ),
            Self::MenuIcon => t!("config-plugin-menu-icon", key = key),
            Self::UnknownPattern(name, available) => t!(
                "config-plugin-unknown-pattern",
                key = key,
                value = quoted(name),
                names = available.as_str()
            ),
            Self::BrokenPattern(name) => t!(
                "config-plugin-broken-pattern",
                key = key,
                value = quoted(name),
                field = format!("problemPatterns.{name}")
            ),
            Self::MissingFile(path) => t!(
                "config-plugin-missing-file",
                key = key,
                value = quoted(path)
            ),
            Self::MissingLocaleKey(name) => t!(
                "config-plugin-locale-missing-at",
                key = key,
                value = quoted(name)
            ),
            Self::InvalidSetting(name, entry) => t!(
                "config-plugin-invalid-setting",
                key = key,
                value = quoted(name),
                field = entry.as_str()
            ),
            Self::InvalidInput(name, entry) => t!(
                "config-plugin-invalid-input",
                key = key,
                value = quoted(name),
                field = entry.as_str()
            ),
            Self::InvalidRow(name, entry) => t!(
                "config-plugin-invalid-row",
                key = key,
                value = quoted(name),
                field = entry.as_str()
            ),
            Self::InvalidCommand(target, entry) => t!(
                "config-plugin-invalid-command",
                key = key,
                value = quoted(target),
                field = entry.as_str()
            ),
            Self::InvalidDialog(target, entry) => t!(
                "config-plugin-invalid-dialog",
                key = key,
                value = quoted(target),
                field = entry.as_str()
            ),
            Self::InvalidPage(target, entry) => t!(
                "config-plugin-invalid-page",
                key = key,
                value = quoted(target),
                field = entry.as_str()
            ),
            Self::NestedPattern(name) => t!(
                "config-plugin-nested-pattern",
                key = key,
                value = quoted(name)
            ),
            Self::BadNearest(value) => t!(
                "config-plugin-bad-nearest",
                key = key,
                value = quoted(value)
            ),
            Self::PluginDirField => t!("config-plugin-plugin-dir-field", key = key),
            Self::LookupEnv(name) => {
                t!("config-plugin-lookup-env", key = key, value = quoted(name))
            }
            Self::ReservedEnv(name) => {
                t!(
                    "config-plugin-reserved-env",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::PermissionVariable(value) => t!(
                "config-plugin-permission-variable",
                key = key,
                value = value.as_str()
            ),
            Self::DirectArguments(value) => t!(
                "config-plugin-direct-arguments",
                key = key,
                value = quoted(value)
            ),
            Self::SaveConflict(other, value) => t!(
                "config-plugin-save-conflict",
                key = key,
                other = *other,
                value = value.as_str()
            ),
            Self::SaveInteractive => t!("config-plugin-save-interactive", key = key),
            Self::ConfirmIgnoresSave => t!("config-plugin-confirm-run-on-save", key = key),
            Self::KeyTaken(value) => {
                t!("config-plugin-key-taken", key = key, value = quoted(value))
            }
            Self::DialogTaken(value) => {
                t!(
                    "config-plugin-dialog-taken",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::PageTaken(value) => {
                t!("config-plugin-page-taken", key = key, value = quoted(value))
            }
            Self::PickerTaken(value) => t!(
                "config-plugin-picker-taken",
                key = key,
                value = quoted(value)
            ),
            Self::TriggerTaken(value) => t!(
                "config-plugin-trigger-taken",
                key = key,
                value = quoted(value)
            ),
            Self::BadTrigger(value) => t!(
                "config-plugin-bad-trigger",
                key = key,
                value = quoted(value),
                limit = super::MAX_TRIGGER_CHARS
            ),
            Self::PickerVariable(name) => t!(
                "config-plugin-picker-variable",
                key = key,
                value = name.as_str()
            ),
            Self::UnknownPicker(value) => t!(
                "config-plugin-unknown-picker",
                key = key,
                value = quoted(value)
            ),
            Self::InvalidPicker(target, entry) => t!(
                "config-plugin-invalid-picker",
                key = key,
                value = quoted(target),
                field = entry.as_str()
            ),
            Self::NoMain => t!("config-plugin-no-main").to_owned(),
            Self::MainVariable(value) => {
                t!(
                    "config-plugin-main-variable",
                    key = key,
                    value = value.as_str()
                )
            }
            Self::UnknownPage(value) => {
                t!(
                    "config-plugin-unknown-page",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::UnknownMain(value) => {
                t!(
                    "config-plugin-unknown-main",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::Limit(limit) => t!("config-plugin-limit", limit = *limit),
            Self::UpperExtension(value) => {
                t!(
                    "config-plugin-upper-extension",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::SnippetLocation(value) => {
                t!(
                    "config-plugin-snippet-location",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::NotSvg => t!("config-plugin-not-svg", key = key),
            Self::BuiltInLanguage(value) => {
                t!(
                    "config-plugin-built-in-language",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::NotBuiltInLanguage(value) => {
                t!(
                    "config-plugin-not-built-in-language",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadTarget(value) => {
                t!("config-plugin-bad-target", key = key, value = quoted(value))
            }
            Self::StepTarget(value) => {
                t!(
                    "config-plugin-step-target",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::UnknownCommand(value) => {
                t!(
                    "config-plugin-unknown-command",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::UnknownInstall(value) => {
                t!(
                    "config-plugin-unknown-install",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::UnknownDialog(value) => {
                t!(
                    "config-plugin-unknown-dialog",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::ShadowsBuiltin(value) => {
                t!(
                    "config-plugin-shadows-builtin",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::DialogTarget(value) => {
                t!(
                    "config-plugin-dialog-target",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::EmptyDialog => t!("config-plugin-empty-dialog").to_owned(),
            Self::UnknownRow(value) => {
                t!(
                    "config-plugin-unknown-row",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::UnshownValue(value) => {
                t!(
                    "config-plugin-unshown-value",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::RowOnly => t!("config-plugin-row-only", key = key),
            Self::ApplyTwice => t!("config-plugin-apply-twice", key = key),
            Self::OptionLabels(count) => {
                t!("config-plugin-option-labels", key = key, count = *count)
            }
            Self::Indent => t!("config-plugin-indent", key = key),
            Self::LineBreak => t!("config-plugin-line-break", key = key),
            Self::NotIncreasing => t!("config-plugin-not-increasing", key = key),
            Self::Group => t!("config-plugin-group", key = key),
            Self::AbsoluteInside(name) => {
                t!(
                    "config-plugin-absolute-inside",
                    key = key,
                    value = name.as_str()
                )
            }
            Self::DefaultSetting(name) => {
                t!(
                    "config-plugin-default-setting",
                    key = key,
                    value = quoted(name)
                )
            }
            Self::CandidateCount(limit) => {
                t!("config-plugin-candidate-count", key = key, limit = *limit)
            }
            Self::CandidatePath(value, limit) => t!(
                "config-plugin-candidate-path",
                key = key,
                value = value.as_str(),
                limit = *limit
            ),
            Self::BadVersion(value) => {
                t!(
                    "config-plugin-bad-version",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadRange(value) => {
                t!("config-plugin-bad-range", key = key, value = quoted(value))
            }
            Self::BadPluginId(value) => {
                t!(
                    "config-plugin-bad-plugin-id",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::BadProgram(value) => {
                t!(
                    "config-plugin-bad-program",
                    key = key,
                    value = quoted(value)
                )
            }
            Self::ProgramReference(value) => t!(
                "config-plugin-program-reference",
                key = key,
                value = quoted(value)
            ),
            Self::ProgramSetting(name) => t!(
                "config-plugin-program-setting",
                key = key,
                value = quoted(name)
            ),
            Self::FallbackNeedsSetting => t!("config-plugin-fallback-needs-setting", key = key),
            Self::BadUrl(value) => t!("config-plugin-bad-url", key = key, value = quoted(value)),
            Self::RepeatedProgram(value) => t!(
                "config-plugin-repeated-program",
                key = key,
                value = quoted(value)
            ),
            Self::BadPermission(value) => {
                t!(
                    "config-plugin-bad-permission",
                    key = key,
                    value = value.as_str()
                )
            }
            Self::ProgramArguments(value) => {
                let example = value.split_whitespace().next().unwrap_or_default();
                t!(
                    "config-plugin-program-arguments",
                    key = key,
                    value = quoted(value),
                    example = quoted(example)
                )
            }
            Self::RootNotObject => t!("config-plugin-root-not-object").to_owned(),
            Self::Syntax(reason, line, column) => t!(
                "config-plugin-syntax",
                reason = reason.as_str(),
                line = *line,
                column = *column
            ),
        }
    }
}

/// 返回 `allowed` 中与 `key` 拼写相近的键：只差大小写，或编辑距离不超过 2。
pub(crate) fn suggestion(
    key: &str,
    allowed: impl IntoIterator<Item = &'static str>,
) -> Option<&'static str> {
    let lower = key.to_ascii_lowercase();
    allowed
        .into_iter()
        .filter(|name| lower.len().abs_diff(name.len()) <= 2 || !key.is_ascii())
        .map(|name| (distance(&lower, &name.to_ascii_lowercase()), name))
        .filter(|(distance, name)| *distance <= 2.min(name.len() / 2))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// 两段文字按字符计的编辑距离。
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, left) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, right) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(left != *right))
                .min(row[j] + 1)
                .min(current + 1);
            previous = current;
        }
    }
    row[b.len()]
}

/// 返回对象中不在 `allowed` 之中的键，每个键一项。不是对象时不返回任何内容。
pub(crate) fn unknown_keys(item: &Json, allowed: &'static [&'static str]) -> Vec<Issue> {
    let Some(object) = item.as_object() else {
        return Vec::new();
    };
    object
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(|key| {
            Issue::from(Reason::UnknownKey(
                suggestion(key, allowed.iter().copied()),
                allowed,
            ))
            .at(key)
            .on_key()
        })
        .collect()
}
