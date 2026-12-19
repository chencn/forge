//! 格式化和修复：把文档通过标准输入交给外部工具，用工具的标准输出替换文档内容。
//!
//! 可用的工具见 [`tools::PRESETS`]。[`Plan`] 决定运行哪条命令（设置里写的命令优先，否则按
//! 项目里的迹象自动选择），[`Formatter`] 在后台线程里运行该命令，[`Job`] 携带一次运行所需的
//! 全部输入。工具不支持时返回 [`FormatError`]，不会修改文档。

pub(super) mod command;
mod discover;
mod fragment;
mod install;
pub mod json;
mod place;
mod required;
mod temp;
mod tools;

pub use crate::tools::shell::Cancel;
pub use discover::{Listed, Places};
pub use install::{
    LspInstall, LspInstallStatus, guide as install_guide, knows as knows_how_to_install,
};
pub use place::ToolPlace;
pub use required::ProgramDirs;
pub use tools::{Auto, PRESETS, Preset, Survey, presets, presets_for};
pub(crate) use tools::{find_in_bins, find_in_project};

/// 把可以任选其一的工具名写成一句话中的并列项：最后两个之间写「或」，其余用顿号（英文逗号）。
pub fn tool_list(names: &[&str]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => {
            let rest = rest.join(t!("format-tool-list-comma"));
            format!("{rest}{}{last}", t!("format-tool-list-separator"))
        }
        _ => names.concat(),
    }
}

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ropey::Rope;
use winc_config::Json;
use winc_core::diff;
use winc_core::{Change, EditKind, LineEnding, Selection, Transaction, indent};
use winc_i18n::t;
use winc_syntax::Language;

use crate::document::content::Content;
use crate::document::large::LargeText;
use crate::tools::shell::process::{self, MAX_OUTPUT, RunError};
use crate::tools::shell::{Shell, is_executable};
use crate::{Document, display_name};
use fragment::Fragment;
use tools::Detected;

/// `ESLint` 的这个参数使它输出 JSON 报告而不是修好的全文。
const ESLINT_DRY_RUN: &str = "--fix-dry-run";

/// 外部工具执行的任务。
///
/// 两种任务的输出都会替换文档内容，区别在于工具是否会改动程序的行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Task {
    /// 只改排版，不改变程序行为。
    Format,
    /// 用 lint 工具修复可自动修复的问题（例如删除未使用的 import），可能改变代码行为。
    Fix,
}

impl Task {
    /// 返回任务的名称（「格式化」或「修复」），用于提示信息。
    pub fn verb(self) -> &'static str {
        match self {
            Task::Format => t!("format-task-format"),
            Task::Fix => t!("format-task-fix"),
        }
    }

    /// 返回任务在文案中的选择键（`format` 或 `fix`），供提示信息按任务选择措辞。
    pub fn key(self) -> &'static str {
        match self {
            Task::Format => "format",
            Task::Fix => "fix",
        }
    }
}

/// 格式化（修复）未能完成的原因，显示在「无法格式化：」之后。
///
/// 保存时自动格式化的场景只显示其中一部分原因，具体见各变体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// 无法执行：认不出语言，或工具不支持格式化所选内容。
    ///
    /// 保存时遇到这种情况不提示。
    Unavailable(String),
    /// 没有指定命令，自动选择时又选不出工具：项目里看不出用什么，或这种语言没有自动使用的
    /// 预设。
    ///
    /// 在设置中指定命令后即可使用；保存时遇到这种情况同样不提示。
    Unset(String),
    /// 找不到要运行的程序。
    Missing {
        /// 提示信息。
        message: String,
        /// 知道安装方法的工具（预设中的那些）。
        tools: Vec<String>,
    },
    /// 项目里看不出用什么工具，候选工具又都没有安装。
    NoTool {
        /// 提示信息。
        message: String,
        /// 候选工具。
        tools: Vec<String>,
    },
    /// 运行了，但没有得到可用的结果。
    Failed(String),
    /// 工具出错退出，或没有输出但标准错误里有内容。
    Tool {
        /// 提示信息。
        message: String,
        /// 完整记录（命令、退出码和标准错误），供「查看输出」显示。
        output: String,
    },
    /// 已取消（标签被关闭或程序退出）。
    Cancelled,
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FormatError::Unavailable(message)
            | FormatError::Unset(message)
            | FormatError::Missing { message, .. }
            | FormatError::NoTool { message, .. }
            | FormatError::Failed(message)
            | FormatError::Tool { message, .. } => f.write_str(message),
            FormatError::Cancelled => f.write_str(t!("format-cancelled")),
        }
    }
}

impl FormatError {
    /// 返回未安装、且知道安装方法的工具。
    pub fn tools_to_install(&self) -> &[String] {
        match self {
            FormatError::Missing { tools, .. } | FormatError::NoTool { tools, .. } => tools,
            _ => &[],
        }
    }

    /// 构造找不到程序 `name` 的错误。
    fn missing(message: String, name: &str) -> FormatError {
        let tools = install::knows(name)
            .then(|| name.to_owned())
            .into_iter()
            .collect();
        FormatError::Missing { message, tools }
    }
}

/// 要运行的程序。
///
/// 按程序所在的位置区分，决定是否需要在运行前询问用户、能否退回 `PATH` 查找。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// 在 `PATH` 中查找；macOS 上找不到 clang-format、swift-format 时再通过 xcrun 查找。
    Search(String),
    /// 项目自带的程序，运行前需要用户确认。
    ///
    /// 命令里写的相对路径不能退回 `PATH` 查找，此时 `searchable` 为 `false`。
    Project {
        /// 程序路径。
        path: PathBuf,
        /// 程序所在目录，用户的选择按该目录记录。
        folder: PathBuf,
        /// 不运行项目内的程序时，能否退回 `PATH` 查找同名程序。
        searchable: bool,
    },
    /// 命令里写的绝对路径。
    Path(PathBuf),
}

/// 格式化一个文件要运行的命令计划。
///
/// 确定计划要逐级检查项目中的文件，与运行一样在后台线程上进行。
#[derive(Debug, Clone)]
pub struct Plan {
    /// Windows 插件工具按完整文件名查找。
    exact_program: bool,
    /// 拆分后的命令参数，占位符尚未替换；第一个是程序。
    args: Vec<String>,
    /// 只格式化这一区段；为 `None` 时处理整个文件。
    range: Option<FormatRange>,
    /// 要运行的程序。
    pub program: Program,
    /// 自动选择时命中的预设名和依据（例如 `.prettierrc`）；用户自定义命令时为 `None`。
    pub auto: Option<(&'static str, Option<String>)>,
    /// 被格式化的文件路径，占位符据此展开。
    file: PathBuf,
    /// 项目里看不出用什么工具时依次尝试的预设。
    ///
    /// 运行前（[`Formatter::resolve`]）确定为第一个
    /// 已安装的；在那之前命令取自第一个预设。
    guesses: Vec<&'static Preset>,
    /// 语言显示名，用于提示信息。
    language: &'static str,
    /// 这次要做的是格式化还是修复。
    task: Task,
    /// 只格式化一部分时，是否只把所选内容交给命令（见 [`Fragment`]）。
    fragment: bool,
}

impl Plan {
    /// 为格式化 `file` 创建计划：使用 `configured`（设置里写的命令），没有写则自动选择工具。
    ///
    /// `root` 是打开的目录，命令中的相对路径从该目录起算。
    /// 逐级检查项目中的文件，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// 无法识别语言、项目里看不出该用哪个工具、命令为空或解析失败时返回 [`FormatError`]。
    pub fn new(
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        configured: Option<&str>,
    ) -> Result<Plan, FormatError> {
        Plan::for_task(Task::Format, language, file, root, configured)
    }

    /// 与 [`Plan::new`] 相同，但执行 `task`（格式化或修复）。
    ///
    /// # Errors
    ///
    /// 与 [`Plan::new`] 相同。
    pub fn for_task(
        task: Task,
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        configured: Option<&str>,
    ) -> Result<Plan, FormatError> {
        Survey::default().plan(task, language, file, root, configured)
    }

    /// 为插件指定的命令创建计划。
    ///
    /// `bins` 是插件指定的存放程序的目录，为 `None` 时查看默认的目录。
    ///
    /// # Errors
    ///
    /// 命令无法解析或不适用于文档时返回错误。
    pub fn for_plugin(
        task: Task,
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        command: &str,
        bins: Option<&[String]>,
    ) -> Result<Plan, FormatError> {
        Survey::default().plan_plugin(task, language, file, root, command, bins)
    }

    /// 用 `command` 创建格式化 `file` 的计划。
    ///
    /// 命令中的程序只写了名字时，给出 `survey` 则通过 [`tools::find_in_project_mode`] 先在项目中
    /// 查找，否则在 `PATH` 中查找。
    ///
    /// # Errors
    ///
    /// 命令为空或无法拆分时返回 [`FormatError::Failed`]。
    fn with_command(
        command: &str,
        auto: Option<(&'static str, Option<String>)>,
        file: &Path,
        root: Option<&Path>,
        survey: Option<&mut Survey>,
        origin: Origin<'_>,
    ) -> Result<Plan, FormatError> {
        let (plugin, bins) = match origin {
            Origin::Settings => (false, None),
            Origin::Plugin(bins) => (true, bins),
        };
        let dir = file.parent().unwrap_or(Path::new("/"));
        let home = command_home(command, file);
        let mut args = command::split(command, home.as_deref()).map_err(FormatError::Failed)?;
        let Some(name) = args.first_mut().filter(|name| !name.is_empty()) else {
            return Err(FormatError::Failed(t!("format-command-empty").to_owned()));
        };
        let place = ToolPlace::of(file);
        let exact_program = plugin && place.windows_programs();
        if exact_program {
            *name = winc_config::plugin::windows_program(name).into_owned();
        }
        let program = if name.contains(['/', '\\']) {
            place.command_path(name, root.unwrap_or(dir), exact_program)
        } else {
            None
        };
        let program = program.unwrap_or_else(|| {
            match survey.and_then(|survey| {
                tools::find_in_project_mode(survey, name, dir, exact_program, bins)
            }) {
                Some((path, folder)) => Program::Project {
                    path,
                    folder,
                    searchable: true,
                },
                None => Program::Search(name.clone()),
            }
        });

        Ok(Plan {
            exact_program,
            args,
            range: None,
            program,
            auto,
            file: file.to_path_buf(),
            guesses: Vec::new(),
            language: "",
            task: Task::Format,
            fragment: false,
        })
    }

    /// 是否按 Windows 插件规则查找程序。
    pub fn exact_program(&self) -> bool {
        self.exact_program
    }

    /// 是否要等到运行前才能确定工具：项目里看不出用什么工具，需要看装了哪个
    /// （见 [`Formatter::resolve`]）。
    pub fn is_guess(&self) -> bool {
        !self.guesses.is_empty()
    }

    /// 返回自动选择需要按 `PATH` 查找的候选程序。
    pub fn guess_programs(&self) -> impl Iterator<Item = &str> {
        self.guesses.iter().map(|preset| preset.program())
    }

    /// 按顺序选出第一个已安装的预设，返回确定后的计划。
    ///
    /// `installed` 回答一个程序是否已安装，不知道时返回 `None`，此时也无法确定，本函数返回 `None`。
    /// 都没安装时返回 [`FormatError::NoTool`]。
    fn settle(
        &self,
        installed: impl Fn(&str) -> Option<bool>,
    ) -> Option<Result<Plan, FormatError>> {
        if self.guesses.is_empty() {
            return Some(Ok(self.clone()));
        }
        for &preset in &self.guesses {
            if installed(preset.program())? {
                // 预设的命令都是预先写好的，一定能拆分。使用系统中安装的程序，不去项目里找
                // （项目自带的程序运行前必须先询问用户）。
                let auto = Some((preset.name, None));
                let mut plan = Plan::with_command(
                    preset.command,
                    auto,
                    &self.file,
                    None,
                    None,
                    Origin::Settings,
                )
                .ok()?;
                plan.language = self.language;
                plan.task = self.task;
                if let Some(range) = &self.range
                    && let Err(e) = plan.restrict(range)
                {
                    return Some(Err(e));
                }
                return Some(Ok(plan));
            }
        }
        let names: Vec<&str> = self.guesses.iter().map(|p| p.name).collect();
        let (language, names) = (self.language, tool_list(&names));
        Some(Err(FormatError::NoTool {
            message: t!(
                "format-no-formatter-installed",
                language = language,
                names = names
            ),
            tools: self
                .guesses
                .iter()
                .map(|p| p.program().to_owned())
                .collect(),
        }))
    }

    /// 返回这次计划要做的任务。
    pub fn task(&self) -> Task {
        self.task
    }

    /// 返回程序的名字（例如 `prettier`），用于提示信息。
    pub fn tool(&self) -> Cow<'_, str> {
        match &self.program {
            Program::Search(name) => Cow::Borrowed(name),
            Program::Project { path, .. } | Program::Path(path) => display_name(path),
        }
    }

    /// 限定只格式化 `range` 这一区段；不支持时返回原因，命令保持不变。
    ///
    /// 工具有区段参数（见 `tools::range_args`）时由它自己处理，设置里写的命令没有时只把所选
    /// 内容交给它。需要运行前才能确定工具的计划留到那时再检查。
    ///
    /// # Errors
    ///
    /// 自动选择的工具没有区段参数、命令处理整个文件（读磁盘上的文件或用临时文件），或命令的
    /// 输出不是修好的全文时返回
    /// [`FormatError::Unavailable`]。
    pub fn restrict(&mut self, range: &FormatRange) -> Result<(), FormatError> {
        if !self.is_guess()
            && let Err(unsupported) = self.range_args()
        {
            if (self.auto.is_some() && self.language != "Markdown")
                || self.args.iter().any(|a| a == ESLINT_DRY_RUN)
            {
                return Err(unsupported);
            }
            if passes_file(&self.args) || uses_temp_file(&self.args) {
                let tool = self.tool();
                let message = t!("format-range-reads-file", tool = tool.as_ref());
                return Err(FormatError::Unavailable(message));
            }
            self.fragment = true;
        }
        self.range = Some(range.clone());
        Ok(())
    }

    /// 是否只格式化一部分。
    pub fn is_restricted(&self) -> bool {
        self.range.is_some()
    }

    /// 返回只格式化一部分时加在命令末尾的参数；工具不支持时返回原因。
    fn range_args(&self) -> Result<&'static [&'static str], FormatError> {
        let tool = self.tool();
        // Prettier 的 `--range-start`/`--range-end` 不支持 Markdown（返回原文不变），
        // 交由调用方按片段切出所选内容格式化。
        if tool == "prettier" && self.language == "Markdown" {
            return Err(FormatError::Unavailable(t!(
                "format-no-range",
                tool = tool.as_ref()
            )));
        }
        tools::range_args(&tool, &self.args)
            .ok_or_else(|| FormatError::Unavailable(t!("format-no-range", tool = tool.as_ref())))
    }

    /// 不用项目自带的程序，改到 `PATH` 里找同名的程序。
    pub fn use_system(&mut self) {
        if let Program::Project {
            searchable: true, ..
        } = self.program
        {
            // 命令至少有一个参数，见 [`Plan::with_command`]。
            self.program = Program::Search(self.args[0].clone());
        }
    }

    /// 是否 `command` 把 `{file}` 当成要处理的文件交给了工具（`gofmt {file}`），而不是某个
    /// 选项的值（`--stdin-filepath {file}`）。
    ///
    /// 是则工具会读取磁盘上的文件，而不是编辑器里的内容。
    pub fn reads_file_from_disk(command: &str) -> bool {
        passes_file(&command::split(command, None).unwrap_or_default())
    }
}

impl Survey {
    /// 与 [`Plan::for_task`] 相同，但查询过的项目文件记在本实例中，之后的选择不重复询问。
    ///
    /// 为多种语言或多个文件选择工具时使用同一个实例。逐级检查项目中的文件，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// 与 [`Plan::new`] 相同。
    pub fn plan(
        &mut self,
        task: Task,
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        configured: Option<&str>,
    ) -> Result<Plan, FormatError> {
        self.plan_mode(task, language, file, root, configured, Origin::Settings)
    }

    /// 选择插件指定的工具，共用本次项目文件查询。
    ///
    /// `bins` 是插件指定的存放程序的目录，为 `None` 时查看默认的目录。
    ///
    /// # Errors
    ///
    /// 命令无法解析或不适用于文档时返回错误。
    pub fn plan_plugin(
        &mut self,
        task: Task,
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        command: &str,
        bins: Option<&[String]>,
    ) -> Result<Plan, FormatError> {
        let origin = Origin::Plugin(bins);
        self.plan_mode(task, language, file, root, Some(command), origin)
    }

    fn plan_mode(
        &mut self,
        task: Task,
        language: &Language,
        file: &Path,
        root: Option<&Path>,
        configured: Option<&str>,
        origin: Origin<'_>,
    ) -> Result<Plan, FormatError> {
        if language.id == "text" {
            return Err(FormatError::Unavailable(
                t!("format-unknown-language").to_owned(),
            ));
        }
        let dir = file.parent().unwrap_or(Path::new("/"));
        let (command, auto, guesses) = match configured {
            // 设置中停用了这种语言的工具：与无法执行一样，保存时不提示。
            Some(winc_config::NO_TOOL) => {
                let (language, task) = (language.name, task.key());
                let message = t!("format-tool-turned-off", language = language, task = task);
                return Err(FormatError::Unavailable(message));
            }
            Some(command) => (command, None, Vec::new()),
            None => match tools::detect(self, task, language.id, dir) {
                Detected::Preset(preset, reason) => {
                    (preset.command, Some((preset.name, reason)), Vec::new())
                }
                Detected::Installed(presets) => {
                    // `detect` 只在候选列表非空时返回 `Installed`。
                    (presets[0].command, Some((presets[0].name, None)), presets)
                }
                Detected::NoSign(presets) => {
                    let names: Vec<&str> = presets.iter().map(|p| p.name).collect();
                    let names = tool_list(&names);
                    let language = language.name;
                    let message = t!(
                        "format-no-fixer-configured",
                        language = language,
                        names = names
                    );
                    return Err(FormatError::Unset(message));
                }
                Detected::NoPreset => {
                    let (language, task) = (language.name, task.key());
                    let message = t!("format-no-auto-tool", language = language, task = task);
                    return Err(FormatError::Unset(message));
                }
            },
        };
        // 运行前才确定工具时，使用系统中安装的程序，不在项目中查找（见 `Plan::settle`）。
        let survey = guesses.is_empty().then_some(self);
        let mut plan = Plan::with_command(command, auto, file, root, survey, origin)?;
        plan.language = language.name;
        plan.task = task;
        plan.guesses = guesses;
        Ok(plan)
    }
}

/// 命令的来源。
#[derive(Debug, Clone, Copy)]
enum Origin<'a> {
    /// 用户设置或预设。
    Settings,
    /// 插件，附带插件指定的存放程序的目录。
    Plugin(Option<&'a [String]>),
}

/// 返回展开命令 `command` 中开头的 `~/` 所用的主目录：文件 `file` 在远端主机上时是那台主机上
/// 用户的主目录（那台主机上的写法），否则是本机的 `HOME`。
///
/// 远端的主目录只在命令中有 `~` 时查询，第一次要等远端应答。不允许等待的线程上、Windows 主机
/// 上或问不出来时返回 `None`，`~` 原样保留。
fn command_home(command: &str, file: &Path) -> Option<PathBuf> {
    if !winc_backend::is_remote(file) {
        return std::env::var_os("HOME").map(PathBuf::from);
    }
    if !command.contains('~') || !winc_backend::remote::may_block() {
        return None;
    }
    let home = winc_backend::locate(&crate::remote_env::home_dir(file)?)?;
    String::from_utf8(home.path).ok().map(PathBuf::from)
}

/// 拆分后的命令 `args` 是否把 `{file}` 当成要处理的文件，见 [`Plan::reads_file_from_disk`]。
fn passes_file(args: &[String]) -> bool {
    args.windows(2)
        .any(|pair| pair[1] == command::FILE && !pair[0].starts_with('-'))
}

/// 拆分后的命令 `args` 是否用了 `{temp-file}`：工具改写临时文件，结果从中读回。
fn uses_temp_file(args: &[String]) -> bool {
    args.iter().any(|arg| arg.contains(command::TEMP_FILE))
}

/// 只格式化文件的一部分时送进工具的区段。
///
/// 各个工具对范围的表示方式不同，因此预先全部算好。`{start-line}`、`{end-line}` 是第一行和最后一行
/// （行号从 1 起，含最后一行）；`{end-column}` 是最后一行最后一个字符之后的列（列号从 1 起，Ruff
/// 的结束位置不含该列）；`{start-offset}`、`{end-offset}` 是区段在送给工具的内容（换行符统一为
/// LF）中的位置，按 UTF-16 码元数计（Prettier 按 JavaScript 字符串下标计），不含结束位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatRange {
    /// 第一行的行号（从 1 起）。
    start_line: usize,
    /// 最后一行的行号（从 1 起，含该行）。
    end_line: usize,
    /// 最后一行的结束列号（从 1 起）。
    end_column: usize,
    /// 区段起点的偏移（UTF-16 码元，从 0 起）。
    start_offset: usize,
    /// 区段终点的偏移（UTF-16 码元，从 0 起，不含该位置）。
    end_offset: usize,
}

impl FormatRange {
    /// 创建覆盖文本中 `from..to`（字符偏移）的区段；选区止于下一行行首时，那一行不计入。
    ///
    /// # Panics
    ///
    /// `from` 超出 `text` 的字符数时 panic。
    pub fn new(text: &Rope, from: usize, to: usize) -> FormatRange {
        let to = to.min(text.len_chars()).max(from);
        let start = text.char_to_line(from);
        let mut end = text.char_to_line(to);
        if to > from && end > start && to == text.line_to_char(end) {
            end -= 1;
        }
        let last = text.line(end);
        let last_len = last.chars().filter(|c| !matches!(c, '\n' | '\r')).count();
        // 送给工具的内容统一为 LF，因此每个 `\r\n` 少算一个字符。
        let utf16 = |pos: usize| {
            let before = text.slice(..pos);
            let crlf = before
                .chars()
                .zip(before.chars().skip(1))
                .filter(|&(a, b)| a == '\r' && b == '\n')
                .count();
            before.chars().map(char::len_utf16).sum::<usize>() - crlf
        };
        FormatRange {
            start_line: start + 1,
            end_line: end + 1,
            end_column: last_len + 1,
            start_offset: utf16(from),
            end_offset: utf16(to),
        }
    }

    fn expand(&self, arg: &str) -> String {
        arg.replace("{start-line}", &self.start_line.to_string())
            .replace("{end-line}", &self.end_line.to_string())
            .replace("{end-column}", &self.end_column.to_string())
            .replace("{start-offset}", &self.start_offset.to_string())
            .replace("{end-offset}", &self.end_offset.to_string())
    }
}

/// 一次格式化任务：要运行的命令，以及文档当时的内容。
#[derive(Debug, Clone)]
pub struct Job {
    /// 要运行的命令计划。
    pub plan: Plan,
    /// 送去格式化的文本。
    pub text: Rope,
    /// 文档的换行风格，工具输出的换行符统一转换为它。
    pub line_ending: LineEnding,
    /// 允许工具运行的最长时间，超时后连同子进程一起终止。
    pub timeout: Duration,
}

/// 一次大文件流式格式化任务：原文流式喂给外部工具，输出流式落盘并重新建索引。
pub struct LargeJob {
    /// 要运行的命令计划。
    pub plan: Plan,
    /// 送去格式化的大文件副本。
    pub text: LargeText,
    /// 文档的换行风格，工具输出的换行符统一转换为它。
    pub line_ending: LineEnding,
    /// 允许工具运行的最长时间，超时后连同子进程一起终止。
    pub timeout: Duration,
}

/// 大文件流式格式化的结果。
pub struct LargeFormatted {
    /// 格式化并重建索引后的新 [`LargeText`]（保留原文件版本信息供保存前冲突检查）。
    pub text: LargeText,
    /// 格式化后的总行数。
    pub lines: u64,
    /// 使用的工具名。
    pub tool: String,
}

/// 格式化的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Formatted {
    /// 逐行的修改，按位置从后往前排列，可直接放进一个 `Transaction`；为空表示文档原本就已格式化。
    pub changes: Vec<Change>,
    /// 改动的行数（行），用于提示信息。
    pub lines: usize,
    /// 使用的工具名（例如 `ruff`），用于提示信息；项目里看不出用什么工具时，运行前才能确定。
    pub tool: String,
}

/// 运行格式化工具所用的环境（用户 shell 的 [`Shell`]，加上 macOS 上 xcrun 的查询结果），
/// 各线程共用同一个实例；克隆得到的是同一个实例。
#[derive(Debug, Clone)]
pub struct Formatter(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    /// 用户 shell 的环境：在 `PATH` 里找工具、运行工具都用它。
    shell: Shell,
    /// 已通过 xcrun 查询过的程序及其结果，每个程序只查询一次。
    xcrun: Mutex<Vec<(String, Option<PathBuf>)>>,
    /// 本轮在 WSL 发行版和远端主机上查找程序的结果，见 [`place`]。
    places: Mutex<place::Probes>,
}

impl Default for Formatter {
    fn default() -> Self {
        Formatter::with(Shell::default())
    }
}

impl Formatter {
    /// 使用给定的环境变量创建，不运行登录 shell（测试用）。
    pub fn with_vars(vars: Vec<(OsString, OsString)>) -> Self {
        Formatter::with(Shell::with_vars(vars))
    }

    fn with(shell: Shell) -> Self {
        Formatter(Arc::new(Shared {
            shell,
            xcrun: Mutex::new(Vec::new()),
            places: Mutex::default(),
        }))
    }

    /// 运行外部程序所用的环境。
    ///
    /// 格式化以外的外部程序（如 git）也用它，与格式化共用同一次登录 shell 的查询。
    pub fn shell(&self) -> &Shell {
        &self.0.shell
    }

    /// 是否已取到环境：已取到时在 `PATH` 里找程序无需再等待。
    pub fn is_ready(&self) -> bool {
        self.0.shell.is_ready()
    }

    /// 在后台获取环境并更新 `PATH` 的清单，完成后调用 `done`。
    ///
    /// 环境已取到时重新列出清单，反映期间安装或卸载的工具。同时通过 xcrun 查询需要查询才能
    /// 确定是否安装的工具，使设置页能显示 C 和 Swift 所用的工具。
    pub fn prepare(&self, done: impl FnOnce() + Send + 'static) {
        let formatter = self.clone();
        crate::background::spawn(move || {
            // 第一次取到环境时已列出清单，不必再列一次。
            if formatter.is_ready() {
                formatter.0.shell.list();
            } else {
                formatter.0.shell.resolve();
            }
            for name in ["clang-format", "swift-format"] {
                if tools::needs_xcrun(name) && formatter.in_path(name).is_none() {
                    formatter.xcrun(name);
                }
            }
            done();
        });
    }

    /// 按本机的 `PATH` 清单和已记录的 xcrun 结果判断，不知道时返回 `None`。
    pub fn has(&self, name: &str) -> Option<bool> {
        if self.0.shell.peek(name)?.is_some() {
            return Some(true);
        }
        if !tools::needs_xcrun(name) {
            return Some(false);
        }
        self.xcrun_asked(name).map(|found| found.is_some())
    }

    /// 为看不出用哪个工具的项目确定第一个已安装的工具，其他计划原样返回，需在后台线程调用。
    ///
    /// # Errors
    ///
    /// 无法确认候选工具是否安装或候选工具均未安装时返回错误。
    pub fn resolve(&self, plan: &Plan) -> Result<Plan, FormatError> {
        if !plan.is_guess() {
            return Ok(plan.clone());
        }
        let place = ToolPlace::of(&plan.file);
        let settled = if place == ToolPlace::Local {
            plan.settle(|name| self.find_for(&place, name).map(|path| path.is_some()))
        } else {
            // 一次查完全部候选：发行版和远端主机上每次查找都要启动进程或等应答。
            let names: Vec<String> = plan.guess_programs().map(str::to_owned).collect();
            let found = self.find_all(&place, &names);
            plan.settle(|name| {
                let i = names.iter().position(|known| known == name)?;
                Some(found.as_ref()?[i].is_some())
            })
        };
        settled.ok_or_else(unknown_tool_status)?
    }

    /// 按计划所在位置已有的查询结果确定工具，无法确定时返回 `None`。
    pub fn peek(&self, plan: &Plan) -> Option<Result<Plan, FormatError>> {
        let place = ToolPlace::of(&plan.file);
        plan.settle(|name| self.has_at(&place, name))
    }

    /// 检查按完整文件名查找的插件程序，需在后台线程调用。
    pub fn exact_installed(&self, plan: &Plan) -> Option<bool> {
        self.locate_for(plan).map(|path| path.is_some())
    }

    /// 检查计划中以路径指定的程序是否可用，需在后台线程调用。
    pub fn path_installed(&self, plan: &Plan) -> Option<bool> {
        let (Program::Project { path, .. } | Program::Path(path)) = &plan.program else {
            return None;
        };
        ToolPlace::of(&plan.file)
            .locate_path(&plan.file, path)
            .map(|path| path.is_some())
    }

    /// 在格式化文件的系统中查找程序，返回该系统上的路径。无法查询时返回 `None`。
    fn locate_for(&self, plan: &Plan) -> Option<Option<PathBuf>> {
        let place = ToolPlace::of(&plan.file);
        match &plan.program {
            Program::Project { path, .. } | Program::Path(path) => {
                place.locate_path(&plan.file, path)
            }
            Program::Search(name) if plan.exact_program => match place {
                ToolPlace::Local => Some(self.0.shell.find_exact(name)),
                ToolPlace::Remote(target) => crate::remote_env::find_programs_mode(
                    &target,
                    std::slice::from_ref(name),
                    true,
                )?
                .pop(),
                ToolPlace::Wsl(_) => self.find_for(&place, name),
            },
            Program::Search(name) => self.find_for(&place, name),
        }
    }

    /// 在 `PATH` 里找程序 `name`，不通过 xcrun 查找；逐个目录检查，应在后台线程调用。
    fn in_path(&self, name: &str) -> Option<PathBuf> {
        self.0.shell.find(name)
    }

    /// 返回之前通过 xcrun 查询得到的结果；没有查询过时返回 `None`。
    fn xcrun_asked(&self, name: &str) -> Option<Option<PathBuf>> {
        let asked = self.0.xcrun.lock().unwrap_or_else(PoisonError::into_inner);
        asked
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, path)| path.clone())
    }

    fn xcrun(&self, name: &str) -> Option<PathBuf> {
        if let Some(path) = self.xcrun_asked(name) {
            return path;
        }
        let path = tools::find_with_xcrun(name);
        let mut asked = self.0.xcrun.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push((name.to_owned(), path.clone()));
        path
    }

    /// 定位计划要运行的程序；找不到时返回带预设提示的 [`FormatError`]。
    fn locate_program(&self, plan: &Plan, tool: &str) -> Result<PathBuf, FormatError> {
        self.locate_for(plan)
            .ok_or_else(unknown_tool_status)?
            .ok_or_else(|| {
                let message = match &plan.auto {
                    Some((preset, Some(reason))) => {
                        let (preset, reason) = (*preset, reason.as_str());
                        t!(
                            "format-preset-tool-not-found",
                            preset = preset,
                            reason = reason,
                            tool = tool
                        )
                    }
                    _ => t!("format-tool-not-found", tool = tool),
                };
                match &plan.program {
                    Program::Search(name) => FormatError::missing(message, name),
                    _ => FormatError::missing(message, ""),
                }
            })
    }

    /// 展开命令参数并构造本机/WSL/远端可执行命令。
    fn build_command(
        &self,
        plan: &Plan,
        program: &Path,
        file: &Path,
        temp: Option<&Path>,
        range_args: &[String],
        place: Option<&crate::wsl::Location>,
    ) -> (std::process::Command, Vec<OsString>) {
        let remote = winc_backend::is_remote(&plan.file);
        let dir = plan.file.parent().unwrap_or(Path::new("/"));
        let edition = plan
            .args
            .iter()
            .any(|arg| arg.contains(command::RUST_EDITION))
            .then(|| tools::rust_edition(dir))
            .flatten();
        let args: Vec<_> = plan.args[1..]
            .iter()
            .chain(range_args)
            .map(|arg| command::expand(arg, file, temp, edition.as_deref()))
            .collect();
        let cwd = dir
            .ancestors()
            .find(|d| winc_backend::fs::is_dir(d))
            .unwrap_or(Path::new("/"));

        let mut command = match place.zip(crate::wsl::locate_here(cwd)) {
            Some((place, cwd)) => {
                let mut command = self.0.shell.command(Path::new("wsl.exe"));
                let path = crate::wsl::login_path(&place.distro);
                crate::wsl::enter_login(&mut command, &place.distro, &cwd.path, path.as_deref());
                command.env("WSLENV", crate::wsl::FORMAT_ENV).arg(program);
                command
            }
            None if remote => {
                let mut command = std::process::Command::new(program);
                command.current_dir(cwd);
                command.envs(crate::remote_env::tool_env(cwd, true));
                command
            }
            None => {
                let mut command = self.0.shell.command(program);
                command.current_dir(cwd);
                command
            }
        };
        command
            .args(&args)
            .env("WINC_FILE", file)
            .stderr(Stdio::piped());
        (command, args)
    }

    /// 运行格式化工具，检查并整理输出，算出逐行的修改。
    ///
    /// 会阻塞到工具结束、超时或被取消，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// 找不到程序、工具出错退出、超时、取消，或输出无法使用时返回 [`FormatError`]。
    pub fn run(&self, job: Job, cancel: &Cancel) -> Result<Formatted, FormatError> {
        let plan = &self.resolve(&job.plan)?;
        let tool = plan.tool().into_owned();
        let range_args = match &plan.range {
            Some(range) if !plan.fragment => {
                plan.range_args()?.iter().map(|a| range.expand(a)).collect()
            }
            _ => Vec::new(),
        };
        let program = self.locate_program(plan, &tool)?;

        // 发行版内的工具只接受发行版内的路径，远端主机上的工具只接受那台主机上的路径。
        let remote = winc_backend::is_remote(&plan.file);
        let place = crate::wsl::locate_here(&plan.file);
        let file = match &place {
            Some(place) => PathBuf::from(&place.path),
            None if remote => PathBuf::from(winc_backend::native_lossy(&plan.file).into_owned()),
            None => plan.file.clone(),
        };
        // 工具收到的内容统一为 LF，使只用 CR 换行的旧文件不会被当作一整行；输出再转换回文件
        // 原有的换行符。`old` 留着和输出比较；送去格式化的输入直接移交给写标准输入的线程。
        let old = job.text.to_string();
        let unified = unify_newlines(&old, "\n");
        let range = plan.range.as_ref().filter(|_| plan.fragment);
        let fragment = range.map(|range| Fragment::cut(&unified, range));
        // 只交出所选内容时留着全文，输出放回原处时要用。
        let (input, whole) = match &fragment {
            Some(fragment) => (fragment.sent.clone(), Some(unified)),
            None => (unified.into_owned(), None),
        };

        // 用临时文件的命令把内容交给文件而不是标准输入，结果也从文件读回；只有本机的文件能这样
        // 处理。
        let temp = if uses_temp_file(&plan.args) {
            if remote || place.is_some() {
                let message = t!("format-temp-file-local-only", tool = tool.as_str());
                return Err(FormatError::Failed(message));
            }
            let created = temp::TempFile::create(&plan.file, &input);
            Some(created.map_err(|e| temp_file_failed(&e))?)
        } else {
            None
        };
        // 读磁盘文件的命令可能直接改写那个文件，并只在标准输出里打印提示。运行前记下文件内容，
        // 运行后比较。
        let on_disk = (passes_file(&plan.args) && !remote && place.is_none())
            .then(|| winc_backend::fs::read(&plan.file).ok())
            .flatten();
        let (mut command, args) = self.build_command(
            plan,
            &program,
            &file,
            temp.as_ref().map(temp::TempFile::path),
            &range_args,
            place.as_ref(),
        );

        let input = if temp.is_some() {
            Vec::new()
        } else {
            input.into_bytes()
        };
        let output = process::run(&mut command, input, job.timeout, cancel)
            .map_err(|e| map_run_error(e, &tool, job.timeout))?;

        if on_disk.is_some_and(|before| winc_backend::fs::read(&plan.file).ok() != Some(before)) {
            return Err(FormatError::Failed(t!(
                "format-tool-edited-file",
                tool = tool.as_str()
            )));
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let name = display_name(&plan.file);
        let transcript = || build_transcript(&tool, &args, &name, output.status, &stderr);
        // ESLint 不直接输出修复后的内容，见 `eslint_output`。仍有无法自动修复的问题时退出码是 1，
        // 不算失败。按参数 `--fix-dry-run` 识别，而不是按程序名：项目里的路径是
        // `node_modules/.bin/eslint`，Windows 上是 `eslint.cmd`，用户也可能在外面套一层 `npx`。
        let eslint = plan.args.iter().any(|a| a == ESLINT_DRY_RUN);
        let finished = output.status.success() || (eslint && output.status.code() == Some(1));
        if !finished {
            return Err(tool_failed(
                &tool,
                &name,
                output.status,
                &stderr,
                transcript(),
            ));
        }
        // 用临时文件的命令在标准输出里只打印处理情况，结果在临时文件里。
        let stdout = match &temp {
            Some(temp) => temp.read().map_err(|e| temp_file_failed(&e))?,
            None => output.stdout,
        };
        if stdout.is_empty() && !old.is_empty() {
            let message = t!("format-no-output", tool = tool.as_str());
            return Err(if stderr.trim().is_empty() {
                FormatError::Failed(message)
            } else {
                FormatError::Tool {
                    message,
                    output: transcript(),
                }
            });
        }
        let Ok(formatted) = String::from_utf8(stdout) else {
            let message = t!("format-output-not-utf8", tool = tool.as_str());
            return Err(FormatError::Failed(message));
        };

        let formatted = if eslint {
            eslint_output(&formatted, &unify_newlines(&old, "\n"), &tool)?
        } else {
            formatted
        };
        let formatted = formatted.strip_prefix('\u{feff}').unwrap_or(&formatted);
        let joined =
            (fragment.zip(whole)).map(|(fragment, whole)| fragment.join(&whole, formatted));
        let formatted = joined.as_deref().unwrap_or(formatted);
        let new = unify_newlines(formatted, job.line_ending.as_str());
        let changes = diff::line_changes(&old, &new);
        let lines = changes
            .iter()
            .map(|c| line_count(&c.removed).max(line_count(&c.inserted)))
            .sum();
        Ok(Formatted {
            changes,
            lines,
            tool,
        })
    }

    /// 以流式 I/O 运行外部格式化工具处理大文件（> 16 MiB），不把全文载入内存，也不受 64 MiB
    /// `MAX_OUTPUT` 缓冲上限约束。
    ///
    /// 原文通过 [`LargeText::write_to`] 边读边写进子进程标准输入（或同目录临时文件），子进程
    /// 标准输出边校验 UTF-8、去 BOM、统一换行符，边落盘到缓存目录匿名临时文件，结束后并行
    /// 建索引为新的 [`LargeText`]。
    ///
    /// # Errors
    ///
    /// 远端大文件、ESLint 报告模式、找不到程序、工具出错/超时/取消或输出不是合法 UTF-8 时
    /// 返回 [`FormatError`]。
    pub fn run_large(
        &self,
        job: LargeJob,
        cancel: &Cancel,
    ) -> Result<Option<LargeFormatted>, FormatError> {
        use std::io::{Read, Write};

        let plan = &self.resolve(&job.plan)?;
        let tool = plan.tool().into_owned();
        if plan.args.iter().any(|a| a == ESLINT_DRY_RUN) {
            return Err(FormatError::Unavailable(
                t!("format-file-too-large").to_owned(),
            ));
        }
        let remote = winc_backend::is_remote(&plan.file);
        if remote {
            return Err(FormatError::Unavailable(
                t!("format-file-too-large").to_owned(),
            ));
        }

        let program = self.locate_program(plan, &tool)?;

        let place = crate::wsl::locate_here(&plan.file);
        let file = match &place {
            Some(place) => PathBuf::from(&place.path),
            None => plan.file.clone(),
        };
        let temp = if uses_temp_file(&plan.args) {
            if place.is_some() {
                let message = t!("format-temp-file-local-only", tool = tool.as_str());
                return Err(FormatError::Failed(message));
            }
            let created = temp::TempFile::create_with(&plan.file, |f| {
                let mut writer = std::io::BufWriter::with_capacity(128 << 10, f);
                job.text.write_to(&mut writer)?;
                writer.flush()
            });
            Some(created.map_err(|e| temp_file_failed(&e))?)
        } else {
            None
        };

        let (mut command, args) = self.build_command(
            plan,
            &program,
            &file,
            temp.as_ref().map(temp::TempFile::path),
            &[],
            place.as_ref(),
        );

        let stdin_writer: Option<process::StdinWriter> = if temp.is_some() {
            None
        } else {
            let input_text = job
                .text
                .try_clone()
                .map_err(|e| FormatError::Failed(e.to_string()))?;
            Some(Box::new(move |stdin| {
                let mut writer = std::io::BufWriter::with_capacity(128 << 10, stdin);
                let _ = input_text.write_to(&mut writer);
                let _ = writer.flush();
            }))
        };

        let max_output = job.text.total_bytes().saturating_mul(4).max(256 << 20);
        let scratch =
            LargeText::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let norm = Arc::new(Mutex::new(Some(NormalizeWriter::new(
            scratch,
            job.line_ending,
            max_output,
        ))));
        let sink_norm = Arc::clone(&norm);
        let use_temp = temp.is_some();
        let stdout_sink: process::StdoutSink = if use_temp {
            Box::new(|_| Ok(()))
        } else {
            Box::new(move |chunk| {
                let mut guard = sink_norm.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(writer) = guard.as_mut() {
                    writer.push(chunk)?;
                }
                Ok(())
            })
        };

        let (status, stderr_bytes) =
            process::run_streaming(&mut command, stdin_writer, stdout_sink, job.timeout, cancel)
                .map_err(|e| match e {
                    RunError::TooLarge => FormatError::Failed(t!(
                        "format-output-too-large",
                        tool = tool.as_str(),
                        size = max_output >> 20
                    )),
                    other => map_run_error(other, &tool, job.timeout),
                })?;

        let stderr = String::from_utf8_lossy(&stderr_bytes);
        let name = display_name(&plan.file);
        let transcript = || build_transcript(&tool, &args, &name, status, &stderr);

        if !status.success() {
            return Err(tool_failed(&tool, &name, status, &stderr, transcript()));
        }

        let mut writer = norm
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| FormatError::Failed(t!("format-no-output", tool = tool.as_str())))?;

        if let Some(temp) = &temp {
            let mut reader = temp.open().map_err(|e| temp_file_failed(&e))?;
            let mut buf = vec![0u8; 128 << 10];
            loop {
                let n = reader.read(&mut buf).map_err(|e| temp_file_failed(&e))?;
                if n == 0 {
                    break;
                }
                writer.push(&buf[..n]).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::FileTooLarge {
                        FormatError::Failed(t!(
                            "format-output-too-large",
                            tool = tool.as_str(),
                            size = max_output >> 20
                        ))
                    } else {
                        FormatError::Failed(e.to_string())
                    }
                })?;
            }
        }

        let (out, bytes, lines, not_utf8) = writer
            .finish()
            .map_err(|e| FormatError::Failed(e.to_string()))?;

        if not_utf8 {
            return Err(FormatError::Failed(t!(
                "format-output-not-utf8",
                tool = tool.as_str()
            )));
        }
        if bytes == 0 {
            let message = t!("format-no-output", tool = tool.as_str());
            return Err(if stderr.trim().is_empty() {
                FormatError::Failed(message)
            } else {
                FormatError::Tool {
                    message,
                    output: transcript(),
                }
            });
        }
        if job.text.original_changed() {
            return Err(FormatError::Failed(
                t!("editor-original-changed").to_owned(),
            ));
        }

        let mut out = out;
        if bytes == job.text.total_bytes() {
            out.flush()
                .map_err(|e| FormatError::Failed(e.to_string()))?;
            let mut file = out
                .into_inner()
                .map_err(|e| FormatError::Failed(e.into_error().to_string()))?;
            if job
                .text
                .equals_file(&mut file)
                .map_err(|e| FormatError::Failed(e.to_string()))?
            {
                return Ok(None);
            }
            out = std::io::BufWriter::with_capacity(128 << 10, file);
        }

        let formatted = job
            .text
            .finish_formatted(out)
            .map_err(|e| FormatError::Failed(e.to_string()))?;
        Ok(Some(LargeFormatted {
            text: formatted,
            lines,
            tool,
        }))
    }
}

/// 把底层进程运行错误转换为面向用户的 [`FormatError`]。
fn map_run_error(err: RunError, tool: &str, timeout: Duration) -> FormatError {
    match err {
        RunError::Spawn(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let message = t!("format-tool-not-found", tool = tool);
            FormatError::missing(message, tool)
        }
        RunError::Spawn(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            FormatError::Failed(t!("format-no-permission", tool = tool))
        }
        RunError::Spawn(e) => {
            let error = e.to_string();
            FormatError::Failed(t!("format-spawn-failed", tool = tool, error = error))
        }
        RunError::Timeout => {
            let count = timeout.as_secs_f32().round() as u64;
            FormatError::Failed(t!("format-timeout", tool = tool, count = count))
        }
        RunError::TooLarge => {
            let size = MAX_OUTPUT >> 20;
            FormatError::Failed(t!("format-output-too-large", tool = tool, size = size))
        }
        RunError::Cancelled => FormatError::Cancelled,
    }
}

/// 构造外部工具非零退出时的 [`FormatError::Tool`] 并输出标准错误到日志。
fn tool_failed(
    tool: &str,
    name: &str,
    status: std::process::ExitStatus,
    stderr: &str,
    output: String,
) -> FormatError {
    for line in stderr.lines() {
        eprintln!("winc: {tool}: {line}");
    }
    let message = summary(stderr, tool, name).unwrap_or_else(|| match status.code() {
        Some(code) => t!("format-tool-error", tool = tool, code = code),
        None => t!("format-tool-exited", tool = tool),
    });
    FormatError::Tool { message, output }
}

/// 拼装外部工具的完整错误记录，供「查看输出」面板展示。
fn build_transcript(
    tool: &str,
    args: &[OsString],
    name: &str,
    status: std::process::ExitStatus,
    stderr: &str,
) -> String {
    let status = match status.code() {
        Some(code) => t!("format-exit-code", code = code),
        None => t!("format-killed-by-signal").to_owned(),
    };
    let command = std::iter::once(Cow::Borrowed(tool))
        .chain(args.iter().map(|a| a.to_string_lossy()))
        .map(|a| {
            if a.contains(' ') {
                format!("'{a}'").into()
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let note = t!("format-transcript-note", status = status);
    format!("$ {command} < {name}\n{note}\n\n{stderr}")
}

/// 流式规范化外部工具输出：跳过开头可选 UTF-8 BOM、跨块校验 UTF-8、统一换行符并统计行数。
struct NormalizeWriter<W: std::io::Write> {
    out: W,
    target: &'static [u8],
    max_bytes: u64,
    bom_pos: u8,
    utf8_tail: [u8; 4],
    utf8_tail_len: usize,
    pending_cr: bool,
    not_utf8: bool,
    bytes: u64,
    lines: u64,
}

impl<W: std::io::Write> NormalizeWriter<W> {
    fn new(out: W, ending: LineEnding, max_bytes: u64) -> Self {
        Self {
            out,
            target: ending.as_str().as_bytes(),
            max_bytes,
            bom_pos: 0,
            utf8_tail: [0; 4],
            utf8_tail_len: 0,
            pending_cr: false,
            not_utf8: false,
            bytes: 0,
            lines: 0,
        }
    }

    fn push(&mut self, mut chunk: &[u8]) -> std::io::Result<()> {
        if self.not_utf8 || chunk.is_empty() {
            return Ok(());
        }
        if self.bom_pos < 3 {
            const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
            while !chunk.is_empty() && (self.bom_pos as usize) < 3 {
                if chunk[0] == BOM[self.bom_pos as usize] {
                    self.bom_pos += 1;
                    chunk = &chunk[1..];
                } else {
                    let prefix = &BOM[..self.bom_pos as usize];
                    self.bom_pos = 3;
                    if !prefix.is_empty() {
                        self.push_utf8(prefix)?;
                    }
                    break;
                }
            }
            if chunk.is_empty() {
                return Ok(());
            }
        }
        self.push_utf8(chunk)
    }

    fn push_utf8(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        let mut slice = chunk;
        if self.utf8_tail_len > 0 {
            let mut combined = [0u8; 8];
            combined[..self.utf8_tail_len].copy_from_slice(&self.utf8_tail[..self.utf8_tail_len]);
            let take = slice.len().min(4);
            combined[self.utf8_tail_len..self.utf8_tail_len + take].copy_from_slice(&slice[..take]);
            let total = self.utf8_tail_len + take;
            let complete = crate::document::large::complete_prefix(&combined[..total]);
            if complete == 0 {
                if total >= 4 {
                    self.not_utf8 = true;
                    return Ok(());
                }
                self.utf8_tail[..total].copy_from_slice(&combined[..total]);
                self.utf8_tail_len = total;
                return Ok(());
            }
            if std::str::from_utf8(&combined[..complete]).is_err() {
                self.not_utf8 = true;
                return Ok(());
            }
            self.write_normalized(&combined[..complete])?;
            let consumed_from_slice = complete.saturating_sub(self.utf8_tail_len);
            self.utf8_tail_len = 0;
            slice = &slice[consumed_from_slice..];
        }

        let complete = crate::document::large::complete_prefix(slice);
        let head = &slice[..complete];
        let tail = &slice[complete..];
        if !head.is_empty() {
            if std::str::from_utf8(head).is_err() {
                self.not_utf8 = true;
                return Ok(());
            }
            self.write_normalized(head)?;
        }
        if !tail.is_empty() {
            if tail.len() >= 4 {
                self.not_utf8 = true;
                return Ok(());
            }
            self.utf8_tail[..tail.len()].copy_from_slice(tail);
            self.utf8_tail_len = tail.len();
        }
        Ok(())
    }

    fn write_normalized(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if self.pending_cr {
                self.pending_cr = false;
                if b == b'\n' {
                    self.emit_newline()?;
                    start = i + 1;
                    continue;
                }
                self.emit_newline()?;
            }
            if b == b'\r' {
                if i > start {
                    self.emit_raw(&bytes[start..i])?;
                }
                self.pending_cr = true;
                start = i + 1;
            } else if b == b'\n' {
                if i > start {
                    self.emit_raw(&bytes[start..i])?;
                }
                self.emit_newline()?;
                start = i + 1;
            }
        }
        if start < bytes.len() {
            self.emit_raw(&bytes[start..])?;
        }
        Ok(())
    }

    fn emit_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let next = self.bytes.saturating_add(bytes.len() as u64);
        if next > self.max_bytes {
            return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
        }
        self.out.write_all(bytes)?;
        self.bytes = next;
        Ok(())
    }

    fn emit_newline(&mut self) -> std::io::Result<()> {
        let next = self.bytes.saturating_add(self.target.len() as u64);
        if next > self.max_bytes {
            return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
        }
        self.out.write_all(self.target)?;
        self.bytes = next;
        self.lines += 1;
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<(W, u64, u64, bool)> {
        if self.bom_pos > 0 && self.bom_pos < 3 {
            self.not_utf8 = true;
        }
        if self.utf8_tail_len > 0 {
            self.not_utf8 = true;
        }
        if !self.not_utf8 && self.pending_cr {
            self.emit_newline()?;
        }
        if self.bytes > 0 {
            self.lines = self.lines.max(1);
        }
        Ok((self.out, self.bytes, self.lines, self.not_utf8))
    }
}

/// 创建或读取临时文件失败的错误。
fn temp_file_failed(error: &std::io::Error) -> FormatError {
    let error = error.to_string();
    FormatError::Failed(t!("format-temp-file-failed", error = error))
}

/// 无法确认工具是否安装时的错误：查询失败不等于没有安装。
fn unknown_tool_status() -> FormatError {
    FormatError::Failed(t!("format-tool-status-unknown").to_owned())
}

/// 解析 `ESLint` 的 `--fix-dry-run --format json` 输出：修复过的内容在 `output` 字段里，
/// 没有该字段表示没有可修复的问题；无法解析的文件（语法错误）在 `messages` 中标记为 `fatal`。
///
/// # Errors
///
/// 输出不是预期的 JSON，或文件有语法错误（`fatal`）时返回 [`FormatError::Failed`]。
fn eslint_output(json: &str, input: &str, tool: &str) -> Result<String, FormatError> {
    let parsed = Json::parse(json);
    let result = parsed
        .as_ref()
        .and_then(|json| json.as_array()?.first()?.as_object())
        .ok_or_else(|| FormatError::Failed(t!("format-eslint-unreadable", tool = tool)))?;
    if let Some(output) = result.get("output").and_then(Json::as_str) {
        return Ok(output.to_owned());
    }
    let fatal = result
        .get("messages")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Json::as_object)
        .find(|m| m.get("fatal").and_then(Json::as_bool) == Some(true));
    if let Some(fatal) = fatal {
        let number = |key| fatal.get(key).and_then(Json::as_number).unwrap_or(0.0);
        let message = fatal
            .get("message")
            .and_then(Json::as_str)
            .unwrap_or(t!("format-eslint-parse-error"));
        let (line, column) = (number("line"), number("column"));
        let message = t!(
            "format-eslint-fatal",
            message = message,
            line = line,
            column = column
        );
        return Err(FormatError::Failed(message));
    }
    Ok(input.to_owned())
}

/// 把 `\r\n`、`\r`、`\n` 都换成 `ending`。
fn unify_newlines<'a>(text: &'a str, ending: &str) -> Cow<'a, str> {
    if !text.contains('\r') && ending == "\n" {
        return Cow::Borrowed(text);
    }
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    Cow::Owned(if ending == "\n" {
        unified
    } else {
        unified.replace('\n', ending)
    })
}

fn line_count(text: &str) -> usize {
    text.lines().count()
}

/// 返回工具出错时提示给用户的一句话，取自标准错误中第一行有内容的。
///
/// 去掉颜色控制符和 `error:` 这类前缀，把 `<standard input>` 换成文件名；这一行没写位置、
/// 而后几行里有位置时（`rustfmt` 写在第二行），把位置补在末尾。标准错误为空时返回 `None`。
fn summary(stderr: &str, tool: &str, file_name: &str) -> Option<String> {
    // 只需要前几行：标准错误最多可达 `MAX_OUTPUT`（64 MiB），不整个复制。
    let lines: Vec<String> = stderr
        .lines()
        .map(strip_ansi)
        .filter(|l| !l.trim().is_empty())
        .take(5)
        .collect();
    let first = lines.first()?.trim();

    let mut message = first;
    loop {
        let lower = message.to_ascii_lowercase();
        let prefix = [
            format!("{}:", tool.to_ascii_lowercase()),
            "error:".to_owned(),
            "[error]".to_owned(),
        ]
        .into_iter()
        .find(|p| lower.starts_with(p.as_str()));
        match prefix {
            Some(p) => message = message[p.len()..].trim_start(),
            None => break,
        }
    }
    let mut message = message
        .replace("<standard input>", file_name)
        .replace("<stdin>", file_name);

    if position(first).is_none()
        && let Some((line, column)) = lines[1..].iter().take(4).find_map(|l| position(l))
    {
        message.push_str(&t!("format-error-position", line = line, column = column));
    }
    Some(message)
}

/// 返回一行中形如 `<stdin>:12:5` 的位置（行，列）；没有时返回 `None`。
fn position(line: &str) -> Option<(usize, usize)> {
    ["<stdin>:", "<standard input>:", "stdin:"]
        .iter()
        .find_map(|marker| {
            let rest = &line[line.find(marker)? + marker.len()..];
            let mut parts = rest.split(':');
            let line = parts.next()?.trim().parse().ok()?;
            let column = parts
                .next()?
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()?;
            Some((line, column))
        })
}

/// 去掉 ANSI 颜色控制符（`ESC [ … 字母`）。
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

impl Document {
    /// 返回要交给格式化工具的内容。
    ///
    /// # Errors
    ///
    /// 文档只读（含预览、二进制、无法解码）或属于大文件时返回原因。
    pub fn format_source(&self) -> Result<Rope, String> {
        if let Some(reason) = self.readonly_reason() {
            return Err(reason.to_owned());
        }
        match &self.text {
            Content::Rope(rope) => Ok(rope.clone()),
            Content::Large(_) => Err(t!("format-file-too-large").to_owned()),
        }
    }

    /// 当前大文件是否允许仅因「超长行」只读而被内置流式格式化器改写。
    fn large_format_allowed(&self) -> bool {
        self.is_overlong_large_only() || self.readonly_reason().is_none()
    }

    /// 是否支持流式格式化当前大文档（含仅因超长行只读打开的单行大文件）。
    pub fn can_format_large(&self) -> bool {
        matches!(&self.text, Content::Large(large) if large.is_utf8())
            && self.large_format_allowed()
    }

    /// 返回要交给内置流式格式化器的大文件内容（深拷贝文件句柄和片段表）。
    ///
    /// 允许仅因「存在超长行」而只读打开的 UTF-8 大文件（如单行压缩 JSON）直接格式化，格式化
    /// 换行后自动恢复可编辑；其他只读原因（用户锁定、二进制、非 UTF-8 等）仍拒绝。
    ///
    /// # Errors
    ///
    /// 文档不可格式化、不是 UTF-8 大文件或复制文件句柄失败时返回原因。
    pub fn large_format_source(&self) -> Result<LargeText, String> {
        if !self.large_format_allowed()
            && let Some(reason) = self.readonly_reason()
        {
            return Err(reason.to_owned());
        }
        match &self.text {
            Content::Large(large) if large.is_utf8() => {
                large.try_clone().map_err(|e| e.to_string())
            }
            Content::Large(_) => Err(t!("editor-readonly-not-utf8").to_owned()),
            Content::Rope(_) => Err(t!("format-file-too-large").to_owned()),
        }
    }

    /// 用流式格式化产生的新 [`LargeText`] 替换当前大文件内容，并标记为未保存。
    ///
    /// 文档版本号与发起格式化时的 `expected_revision` 不一致、或期间被锁定为只读时不做改动，
    /// 返回 `false`。替换后按新内容重算只读状态（超长行拆开后自动恢复可编辑）。
    pub fn apply_formatted_large(
        &mut self,
        expected_revision: u64,
        formatted: LargeText,
        line_ending: LineEnding,
    ) -> bool {
        if self.revision != expected_revision || self.is_user_locked() {
            return false;
        }
        let readonly = formatted.has_overlong_lines() || !formatted.is_utf8();
        self.replace_text(Content::Large(Box::new(formatted)), line_ending);
        self.readonly = readonly;
        self.history.clear();
        self.forget_replaced();
        self.history.mark_unsaved();
        self.selection = Selection::point(0);
        self.goal_cell = None;
        self.after_change(0);
        true
    }

    /// 用格式化的结果替换内容：算一次修改，⌘Z 一次还原；选区跟随原来的文字移动，并重新检测缩进。
    ///
    /// `top` 是窗口第一行的行首位置（字符偏移），与选区一起换算，返回换算后的位置。
    ///
    /// 内容与送去格式化时不一样（期间又被修改，或从磁盘重新加载过）时不做任何改动，返回 `None`。
    /// 不能用撤销记录的版本号判断：重新加载会清空撤销记录，版本号可能回到原来的值。
    pub fn apply_formatted(
        &mut self,
        sent: &Rope,
        changes: Vec<Change>,
        top: usize,
    ) -> Option<usize> {
        if self.text.rope() != Some(sent) || self.readonly_reason().is_some() {
            return None;
        }
        if changes.is_empty() {
            return Some(top);
        }

        let before = self.selection;
        // `map_positions` 按输入的数量返回位置，因此这里正好取到三个。
        let mapped = diff::map_positions(&changes, &[before.anchor, before.head, top]);
        let after = Selection::new(mapped[0], mapped[1]);
        self.apply(Transaction::new(changes, before, after, EditKind::Other));
        self.goal_cell = None;
        self.detected_indent = indent::detect(&self.text);
        Some(mapped[2])
    }
}

#[cfg(test)]
pub(crate) mod tests;
