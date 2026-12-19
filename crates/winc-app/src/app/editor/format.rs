//! 格式化和修复文档（`⇧⌥F`、右键菜单、保存时）：在后台运行外部工具，结果返回时作为一次修改应用。

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};

use ropey::Rope;
use winc_core::{Change, Indent, LineEnding};
use winc_editor::LargeText;
use winc_editor::format::{
    Cancel, FormatError, FormatRange, Formatted, Formatter, Job, LargeJob, Plan, Program, Survey,
    Task,
};
use winc_i18n::t;

use super::*;

use crate::app::plugins::Bins;
use crate::app::plugins::requires::{Need, Needs, tool_missing};
use crate::app::scroll::set_scroll_line;

/// 手动格式化、修复的最长等待时间。
///
/// 工具在后台运行，期间可以继续输入（输入后结果作废），因此上限放宽：新装的工具首次运行较慢
/// （系统需要先完成检查，node 需要先生成编译缓存），实测可能超过 10 秒。
const TIMEOUT: Duration = Duration::from_secs(30);
/// 保存前修复、格式化各自的最长等待时间。
///
/// 取自调参：按下 `⌘S` 后等待过久会拖延保存。
const SAVE_TIMEOUT: Duration = Duration::from_secs(3);
/// 任务运行超过该时长才在状态栏显示「正在格式化…」或「正在修复…」。
///
/// 取自调参：避免工具很快完成时，状态栏内容短暂出现又消失。
const SHOW_PROGRESS: Duration = Duration::from_millis(500);

/// 后台格式化返回的内容：小文件为增量修改，大文件为流式生成的新 [`LargeText`]。
enum FormatOutput {
    Rope(Formatted),
    Large(Option<(Box<LargeText>, u64, String)>),
}

/// 后台线程送回的结果：文档及其格式化结果。
type Outcome = (DocumentId, Result<FormatOutput, FormatError>);

/// 返回设置 `config` 中 `task`（格式化或修复）的各语言命令，键为语言 ID。
pub(in crate::app) fn task_commands(config: &Config, task: Task) -> &BTreeMap<String, String> {
    match task {
        Task::Format => &config.format_commands,
        Task::Fix => &config.fix_commands,
    }
}

/// 返回设置 `config` 中在主机 `host`（`None` 为本机）上运行时 `language` 的 `task` 命令。格式化
/// 命令中主机的设置（`remote.hosts`）优先于全局的设置，修复命令只有全局的设置。
pub(in crate::app) fn host_command<'a>(
    config: &'a Config,
    task: Task,
    language: &str,
    host: Option<&str>,
) -> Option<&'a String> {
    match task {
        Task::Format => config.format_command(language, host),
        Task::Fix => config.fix_commands.get(language),
    }
}

/// 返回设置 `config` 中 `task`（格式化或修复）的各语言命令的可变引用。
pub(in crate::app) fn task_commands_mut(
    config: &mut Config,
    task: Task,
) -> &mut BTreeMap<String, String> {
    match task {
        Task::Format => &mut config.format_commands,
        Task::Fix => &mut config.fix_commands,
    }
}

/// 返回设置 `config` 中保存时执行 `task` 的开关（「保存时格式化」或「保存时修复问题」）；
/// 没有写时为 `None`。
fn save_switch(config: &Config, task: Task) -> Option<bool> {
    match task {
        Task::Format => config.format_on_save,
        Task::Fix => config.fix_on_save,
    }
}

/// 格式化的状态：正在后台运行的任务，以及后台线程送回结果的通道。
pub struct FormatState {
    /// 查找并运行外部格式化工具的格式化器。
    pub formatter: Formatter,
    /// 关闭标签或退出时选择了「保存」，正在为其中一个文件格式化：保存完成后继续处理其余文件。
    pub then_close: Option<SavePrompt>,
    running: Vec<Running>,
    /// 正在后台选择工具的文档，以及完成后是否继续保存。
    ///
    /// 选择工具要逐级检查项目中的文件（远端的文件要读取那台主机上的文件），不能在界面线程上进行。
    planning: Vec<(DocumentId, bool)>,
    /// 后台查好的工具送回的通道。
    planned: (Sender<Planned>, Receiver<Planned>),
    /// 保存前完成修复和格式化的文件，保存后在状态栏显示的提示（例如「使用 ruff 修复了 2 行」）。
    notes: Vec<(DocumentId, String)>,
    /// 后台线程送回结果的通道的发送端。
    sender: Sender<Outcome>,
    /// 后台线程送回结果的通道的接收端。
    receiver: Receiver<Outcome>,
}

/// 送去格式化时的文档快照，用于校验结果返回时文档是否已被修改。
enum RunningSource {
    Rope(Rope),
    Large {
        revision: u64,
        line_ending: LineEnding,
        use_indent: Option<bool>,
        /// 为 `true` 时表示纯文档转换（换行符、缩进、去行尾空白），无改动时不提示「文档已符合格式」。
        transform: bool,
    },
}

/// 一个正在后台格式化（修复）的文档。
struct Running {
    /// 正在处理的文档。
    id: DocumentId,
    /// 任务种类：格式化或修复。
    task: Task,
    /// 送去格式化时的内容快照。
    ///
    /// 结果返回时文档内容已变化则不应用结果。
    source: RunningSource,
    /// 完成后是否继续保存（`⌘S` 时启用了「保存时格式化」或「保存时修复问题」）。
    save: bool,
    /// 是否只格式化选中的部分。
    partial: bool,
    /// 开始运行的时刻，用来决定何时在状态栏显示进度（[`SHOW_PROGRESS`]）。
    started: Instant,
    /// 状态栏是否已经显示「正在格式化…」。
    shown: bool,
    /// 取消令牌，用于停止工具进程或流式任务。
    cancel: Cancel,
}

impl FormatState {
    /// 创建格式化状态，`formatter` 为使用的格式化器。
    pub fn new(formatter: Formatter) -> Self {
        let (sender, receiver) = mpsc::channel();
        FormatState {
            formatter,
            then_close: None,
            running: Vec::new(),
            planning: Vec::new(),
            planned: mpsc::channel(),
            notes: Vec::new(),
            sender,
            receiver,
        }
    }
}

/// 提交前修复或格式化一个文件所用工具的设置（见 [`App::commit_tool`]）。
pub(in crate::app) struct CommitTool {
    /// 要做的事：修复或格式化。
    task: Task,
    /// 文件的语言。
    language: &'static winc_syntax::Language,
    /// 设置中写的命令：项目设置优先于用户设置。
    configured: Option<String>,
    plugin: bool,
    /// 插件指定的存放程序的目录。
    bins: Bins,
    /// 提供工具的插件需要的程序。
    needs: Option<Needs>,
    /// 项目设置中写的命令。
    project: Option<String>,
}

impl CommitTool {
    /// 选择提交前修复或格式化文件 `path` 的工具；没有可用的工具、或需要先征得用户同意时返回
    /// `None`，该文件不做这一步。
    ///
    /// 尚未允许运行的项目工具或项目命令跳过，提交途中不弹出询问；用户此前的选择取自 `state`。
    /// 提供工具的插件需要的程序用 `formatter` 查找，找不到时同样跳过。`root` 是打开的目录。
    /// 逐级检查项目中的文件，应在后台线程调用。
    pub(in crate::app) fn plan(
        &self,
        survey: &mut Survey,
        formatter: &Formatter,
        path: &Path,
        root: Option<&Path>,
        state: &winc_config::State,
    ) -> Option<(Plan, Duration)> {
        let bins = self.bins.as_deref();
        let needs = self.needs.as_deref().unwrap_or_default();
        if tool_missing(formatter, (path, root), needs, bins).is_some() {
            return None;
        }
        let configured = self.configured.as_deref();
        let mut plan = match configured {
            Some(command) if self.plugin => {
                survey.plan_plugin(self.task, self.language, path, root, command, bins)
            }
            _ => survey.plan(self.task, self.language, path, root, configured),
        }
        .ok()?;
        if let Some(approval) = approval(&plan, root, self.project.as_deref()) {
            match approval.choice(state) {
                Some(true) => {}
                Some(false) if approval.searchable => plan.use_system(),
                _ => return None,
            }
        }
        Some((plan, TIMEOUT))
    }
}

/// 送往外部格式化工具的文档内容：小文件为 `Rope`，大文件为 `LargeText` 及其版本号。
enum LaunchSource {
    Rope(Rope),
    Large { text: Box<LargeText>, revision: u64 },
}

/// 一次格式化在选好工具之后要用到的内容。
struct Launch {
    task: Task,
    id: DocumentId,
    /// 完成后是否继续保存。
    save: bool,
    /// 只处理的区段；`None` 是整个文档。
    range: Option<FormatRange>,
    /// 送去格式化的内容。
    source: LaunchSource,
    line_ending: winc_core::LineEnding,
    /// 文件是否在远端主机上。
    remote: bool,
    root: Option<PathBuf>,
    /// 项目设置中为这种语言写的命令。
    project: Option<String>,
    /// 插件提供的工具：语言、命令和插件指定的存放程序的目录。
    plugin: Option<(&'static str, String, Bins)>,
    /// 插件需要而找不到的程序，这时不选择工具，也不运行。
    missing: Option<Need>,
}

/// 后台为一次格式化选好的工具，或选不出的原因。
type Planned = (Launch, Result<Plan, FormatError>);

/// 运行前需要用户确认的对象：项目设置（`.winc/config.json`）中写的命令，或项目自带的程序
/// （`node_modules/.bin/prettier`）。
///
/// 打开陌生的仓库时，直接运行其中的程序不安全。
struct Approval {
    /// 用户的选择按此目录记录：项目自带程序所在的目录，或项目的 `.winc` 目录。
    folder: PathBuf,
    /// 询问的是项目设置中的命令时，命令的原文；用户的同意只对这条命令有效。
    command: Option<String>,
    /// 提示框中对象的描述，例如「项目中的「prettier」」「项目设置中的修复命令」。
    what: String,
    /// 提示框主句下方的说明小字。
    detail: String,
    /// 用户不同意时是否可以改用系统中安装的同名程序。
    ///
    /// 命令中以相对路径指定的程序和项目设置中的命令不可以改用。
    searchable: bool,
    /// 是否询问项目设置开启的保存时修复或格式化（而非某个程序）。
    ///
    /// 此时按钮为「允许」「不允许」；选择「不允许」同样记录，之后保存时不再询问，也不执行。
    on_save: bool,
}

impl Approval {
    /// 返回用户上次的选择：运行（`true`）、改用系统中安装的程序或不允许（`false`）；没有记录时
    /// 返回 `None`。
    ///
    /// 项目设置中的命令按原文核对：项目设置改写命令后没有记录，需要重新询问。
    fn choice(&self, state: &winc_config::State) -> Option<bool> {
        match &self.command {
            Some(command) => state
                .command_approved(&self.folder, command)
                .then_some(true),
            None => state.tool_choice(&self.folder),
        }
    }
}

/// 提示框上对项目自带工具的回答。
///
/// `run` 为 `Some(true)` 表示运行该工具，`Some(false)` 表示改用系统中安装的同名程序，
/// `None` 表示取消。
#[derive(Debug, Clone)]
pub struct ToolAnswer {
    /// 发起询问的文档。
    pub id: DocumentId,
    /// 任务种类：格式化或修复。
    pub task: Task,
    /// 完成后是否继续保存。
    pub save: bool,
    /// 仅处理的区段（格式化选中部分时）。
    pub range: Option<FormatRange>,
    /// 记录用户选择的目录（见 `Approval::folder`）。
    pub folder: PathBuf,
    /// 询问的是项目设置中的命令时，命令的原文（见 `Approval::command`）。
    pub command: Option<String>,
    /// 用户的回答。
    pub run: Option<bool>,
}

impl App {
    /// 格式化当前文档（`⇧⌥F`、右键菜单中的「格式化文档」）。
    pub(in crate::app) fn format_active(&mut self) {
        self.format_current(false);
    }

    /// 格式化选中部分（右键菜单、命令面板）。
    pub(in crate::app) fn format_selection(&mut self) {
        self.format_current(true);
    }

    /// 用 lint 工具修复当前文档中能自动修复的问题（右键菜单中的「修复问题」）。
    pub(in crate::app) fn fix_active(&mut self) {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return;
        };
        if let Err(e) = self.start(Task::Fix, id, false, None) {
            self.task_failed(Task::Fix, id, &e);
        }
    }

    /// 格式化当前文档；`selection` 为 `true` 时只处理选中部分。
    fn format_current(&mut self, selection: bool) {
        if self.lsp_format(selection) {
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let id = doc.id;
        let range = if selection {
            let Some(rope) = doc.text().rope() else {
                let error = FormatError::Unavailable(t!("format-file-too-large").to_owned());
                self.task_failed(Task::Format, id, &error);
                return;
            };
            Some(FormatRange::new(
                rope,
                doc.selection.from(),
                doc.selection.to(),
            ))
        } else {
            None
        };
        if let Err(e) = self.start(Task::Format, id, false, range) {
            self.task_failed(Task::Format, id, &e);
        }
    }

    /// 返回提交前对磁盘上的文件 `path` 执行 `task`（修复或格式化）所用工具的设置；该文件不做
    /// 这一步时返回 `None`。
    ///
    /// 工具的选法与手动修复和格式化相同。保存时不修复、
    /// 不格式化的语言、远端的文件都跳过。不访问磁盘，工具由 [`CommitTool::plan`] 在后台选择。
    pub(in crate::app) fn commit_tool(
        &self,
        path: &Path,
        project: Option<&Config>,
        task: Task,
    ) -> Option<CommitTool> {
        if winc_backend::is_remote(path) {
            return None;
        }
        let name = path.file_name()?.to_string_lossy();
        let language = self.editor.detect_language(&name);
        let excluded =
            |config: &Config| (config.format_on_save_exclude.iter()).any(|l| l == language.id);
        if excluded(&self.config) || project.is_some_and(excluded) {
            return None;
        }
        let (configured, project, plugin) =
            self.format_command_at(task, language.id, project, Some(path));
        let (configured, project) = (configured.cloned(), project.cloned());
        let bins = plugin.and_then(|_| self.plugin_bins_at(task, language.id, Some(path)));
        let needs = plugin.and_then(|_| self.plugin_tool_needs_at(task, language.id, Some(path)));
        Some(CommitTool {
            task,
            language,
            configured,
            project,
            plugin: plugin.is_some(),
            bins,
            needs,
        })
    }

    /// 返回用户设置中 `language` 的 `task` 命令。格式化命令按打开的目录所在的主机选用，主机的
    /// 设置（`remote.hosts`）优先于全局的设置。修复命令只有全局的设置。
    pub(in crate::app) fn user_command(&self, task: Task, language: &str) -> Option<String> {
        let host = self.workspace_host();
        let host = host.as_ref().map(winc_backend::Target::as_str);
        host_command(&self.config, task, language, host).cloned()
    }

    /// 是否需要在保存（`⌘S`）前先修复或格式化文档 `id`。
    pub(in crate::app) fn prepares_on_save(&mut self, id: DocumentId) -> bool {
        let project = self.project_format();
        self.on_save_with(project.as_ref(), Task::Fix, id)
            || self.on_save_with(project.as_ref(), Task::Format, id)
    }

    /// 是否需要在保存（`⌘S`）前对文档 `id` 先执行 `task`（见 [`App::on_save_with`]）。
    fn on_save(&mut self, task: Task, id: DocumentId) -> bool {
        let project = self.project_format();
        self.on_save_with(project.as_ref(), task, id)
    }

    /// 是否需要在保存（`⌘S`）前对文档 `id` 先执行 `task`；`project` 是项目设置。
    ///
    /// 条件是：开启了对应的开关，且该语言没有被排除（被排除的语言修复和格式化都不做）。
    /// 项目设置（`.winc/config.json`）优先于用户设置，项目中排除的语言同样不做。两者都没有
    /// 设置「保存时格式化」时，取文档语言的编辑器默认值，再取实际运行的插件格式化命令条目中的
    /// `formatOnSave`。用户或项目为该语言设置了格式化命令时，插件条目不生效。
    fn on_save_with(&self, project: Option<&Config>, task: Task, id: DocumentId) -> bool {
        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let language = doc.highlighter.language().id;
        let switch = |config: &Config| save_switch(config, task);
        let plugin = || {
            let path = doc.path.as_deref();
            self.format_command_at(task, language, project, path).2?;
            self.plugin_format_on_save_at(language, path)
        };
        let fallback = match task {
            Task::Format => doc.editor_defaults().format_on_save.or_else(plugin),
            Task::Fix => None,
        };
        let on = (project.and_then(switch).or(switch(&self.config))).or(fallback);
        let excluded =
            |config: &Config| config.format_on_save_exclude.iter().any(|l| l == language);
        on == Some(true) && !excluded(&self.config) && !project.is_some_and(excluded)
    }

    /// 保存时的 `task` 由项目设置 `project` 开启、而用户未开启时，返回记录用户选择所用的键；
    /// 否则返回 `None`。
    ///
    /// 打开陌生的仓库后按 `⌘S` 不能自动运行用户不知情的工具：工具会加载项目中的配置，
    /// ESLint、Prettier 的配置本身是可执行的 JS。
    fn project_on_save(&self, project: Option<&Config>, task: Task) -> Option<PathBuf> {
        let on = save_switch(project?, task) == Some(true);
        (on && save_switch(&self.config, task) != Some(true)).then(|| {
            let key = match task {
                Task::Format => "formatOnSave",
                Task::Fix => "fixOnSave",
            };
            self.editor
                .root()
                .unwrap_or(Path::new(""))
                .join(".winc")
                .join(key)
        })
    }

    /// 返回生效的命令，以及它是否来自项目或插件。
    pub(in crate::app) fn format_command<'a>(
        &'a self,
        task: Task,
        language: &str,
        project: Option<&'a Config>,
    ) -> (Option<&'a String>, Option<&'a String>, Option<&'a String>) {
        self.format_command_at(task, language, project, self.plugin_folder())
    }

    fn format_command_at<'a>(
        &'a self,
        task: Task,
        language: &str,
        project: Option<&'a Config>,
        path: Option<&Path>,
    ) -> (Option<&'a String>, Option<&'a String>, Option<&'a String>) {
        let project = project.and_then(|config| task_commands(config, task).get(language));
        let host = self.workspace_host();
        let host = host.as_ref().map(winc_backend::Target::as_str);
        let explicit = project.or_else(|| host_command(&self.config, task, language, host));
        let plugin = if explicit.is_none() {
            self.plugin_tool_at(task, language, path)
                .map(|(command, _)| command)
        } else {
            None
        };
        (explicit.or(plugin), project, plugin)
    }

    /// 返回已打开目录中的格式化设置（`.winc/config.json` 的 `format` 一节）。
    ///
    /// 本机目录直接读取配置，远端目录使用最近一次后台读取的结果。
    pub(in crate::app) fn project_format(&mut self) -> Option<Config> {
        let root = self.editor.root()?;
        if winc_backend::is_remote(root) {
            return self.remote_project(root).cloned();
        }
        let root = root.to_path_buf();
        self.local_project(&root)
    }

    /// 执行保存时的修复和格式化，之后保存。
    ///
    /// 先修复（修复后可能需要重新排版），再格式化；全部完成或无法执行后再保存。
    pub(in crate::app) fn format_then_save(&mut self, id: DocumentId) {
        if self.on_save(Task::Fix, id) {
            if let Err(e) = self.start(Task::Fix, id, true, None) {
                self.save_step_done(Task::Fix, id, note_for(Task::Fix, e));
            }
        } else {
            self.save_step_done(Task::Fix, id, None);
        }
    }

    /// 处理保存前某一步的结束（完成或未能执行），`note` 为保存后要显示的提示。
    ///
    /// 修复后继续格式化，最后执行保存。
    fn save_step_done(&mut self, task: Task, id: DocumentId, note: Option<String>) {
        if let Some(note) = note {
            self.format.notes.push((id, note));
        }
        if task == Task::Fix && self.on_save(Task::Format, id) {
            match self.start(Task::Format, id, true, None) {
                Ok(()) => return,
                Err(e) => {
                    if let Some(note) = note_for(Task::Format, e) {
                        self.format.notes.push((id, note));
                    }
                }
            }
        }
        self.save_with_notes(id);
    }

    /// 在后台对大 JSON 文档执行流式美化（`compact == false`）或压缩（`compact == true`）。
    pub(in crate::app) fn format_large_json(&mut self, id: DocumentId, compact: bool) {
        if let Err(e) = self.start_large_json(id, false, compact) {
            self.task_failed(Task::Format, id, &e);
        }
    }

    /// 在后台对大文档执行流式换行符转换。
    pub(in crate::app) fn convert_large_line_ending(&mut self, id: DocumentId, eol: LineEnding) {
        self.run_large_transform(id, eol, None, move |large, cancel| {
            large.convert_line_endings(eol, &cancel)
        });
    }

    /// 在后台对大文档执行流式缩进转换（空格 ↔ 制表符）。
    pub(in crate::app) fn convert_large_indentation(
        &mut self,
        id: DocumentId,
        to_tabs: bool,
        tab_width: usize,
    ) {
        let Some(eol) = self.editor.document(id).map(|d| d.line_ending) else {
            return;
        };
        self.run_large_transform(id, eol, Some(to_tabs), move |large, cancel| {
            large.convert_indentation(to_tabs, tab_width, &cancel)
        });
    }

    /// 在后台对大文档执行流式删除行尾空白。
    pub(in crate::app) fn trim_large_trailing_whitespace(&mut self, id: DocumentId) {
        let Some(eol) = self.editor.document(id).map(|d| d.line_ending) else {
            return;
        };
        self.run_large_transform(id, eol, None, move |large, cancel| {
            large.trim_trailing_whitespace(&cancel)
        });
    }

    fn run_large_transform(
        &mut self,
        id: DocumentId,
        eol: LineEnding,
        use_indent: Option<bool>,
        work: impl FnOnce(LargeText, Cancel) -> Result<Option<LargeText>, FormatError> + Send + 'static,
    ) {
        let wrapped = move |large: LargeText, cancel: Cancel| {
            work(large, cancel).map(|out| {
                out.map(|text| {
                    let lines = text.line_count() as u64;
                    (text, lines, String::new())
                })
            })
        };
        if let Err(e) = self.start_large_transform(id, false, eol, use_indent, true, wrapped) {
            self.task_failed(Task::Format, id, &e);
        }
    }

    fn start_large_json(
        &mut self,
        id: DocumentId,
        save: bool,
        compact: bool,
    ) -> Result<(), FormatError> {
        let Some(doc) = self.editor.document(id) else {
            return Err(FormatError::Cancelled);
        };
        let line_ending = doc.line_ending;
        let indent = match doc.indent() {
            Indent::Tabs => "\t".to_owned(),
            Indent::Spaces(n) => " ".repeat(n),
        };
        let tool = t!("format-json-builtin").to_owned();
        self.start_large_transform(id, save, line_ending, None, false, move |large, cancel| {
            large
                .format_json_with(&indent, line_ending.as_str(), compact, &cancel)
                .map(|out| out.map(|(text, lines)| (text, lines, tool)))
        })
    }

    fn start_large_transform(
        &mut self,
        id: DocumentId,
        save: bool,
        line_ending: LineEnding,
        use_indent: Option<bool>,
        transform: bool,
        work: impl FnOnce(LargeText, Cancel) -> Result<Option<(LargeText, u64, String)>, FormatError>
        + Send
        + 'static,
    ) -> Result<(), FormatError> {
        if let Some(running) = self.format.running.iter_mut().find(|r| r.id == id) {
            running.save |= save;
            return Ok(());
        }
        if let Some(planning) = self.format.planning.iter_mut().find(|p| p.0 == id) {
            planning.1 |= save;
            return Ok(());
        }
        let Some(doc) = self.editor.document(id) else {
            return Err(FormatError::Cancelled);
        };
        let large = doc
            .large_format_source()
            .map_err(FormatError::Unavailable)?;
        let revision = doc.revision;
        let cancel = Cancel::default();
        self.format.running.push(Running {
            id,
            task: Task::Format,
            source: RunningSource::Large {
                revision,
                line_ending,
                use_indent,
                transform,
            },
            save,
            partial: false,
            started: Instant::now(),
            shown: false,
            cancel: cancel.clone(),
        });
        let sender = self.format.sender.clone();
        let proxy = self.link.proxy.clone();
        winc_editor::background::spawn_blocking(move || {
            let result = work(large, cancel).map(|out| {
                FormatOutput::Large(out.map(|(text, lines, tool)| (Box::new(text), lines, tool)))
            });
            if sender.send((id, result)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::Formatted);
            }
        });
        Ok(())
    }

    /// 开始格式化（或修复）文档 `id`。
    ///
    /// `save` 为 `true` 时完成后继续保存，给出 `range` 时只处理该区段；
    /// 返回 `Ok` 表示后续步骤已交给后台任务。
    ///
    /// # Errors
    ///
    /// 未能开始时返回 [`FormatError`]：文档不可格式化、用户不允许保存时执行，或无法弹出询问。
    /// 选择工具时的问题（没有可用的工具、命令引用的程序不存在等）由 [`App::poll_formatting`] 处理。
    fn start(
        &mut self,
        task: Task,
        id: DocumentId,
        save: bool,
        range: Option<FormatRange>,
    ) -> Result<(), FormatError> {
        if let Some(running) = self.format.running.iter_mut().find(|r| r.id == id) {
            running.save |= save;
            return Ok(());
        }
        if let Some(planning) = self.format.planning.iter_mut().find(|p| p.0 == id) {
            planning.1 |= save;
            return Ok(());
        }

        let project = self.project_format();
        if save && let Some(folder) = self.project_on_save(project.as_ref(), task) {
            match self.state.tool_choice(&folder) {
                Some(true) => {}
                // 不允许：本次保存仍正常进行，但不修复、不格式化，也不提示。
                Some(false) => return Err(FormatError::Cancelled),
                None => {
                    let approval = Approval {
                        folder,
                        command: None,
                        what: t!("format-approval-on-save-what", task = task.key()),
                        detail: t!("format-approval-on-save-detail", task = task.key()),
                        searchable: false,
                        on_save: true,
                    };
                    return self.ask_approval(task, id, save, None, approval);
                }
            }
        }

        let Some(doc) = self.editor.document(id) else {
            return Err(FormatError::Cancelled);
        };
        let language = doc.highlighter.language();
        let builtin_json = language.id == "json" && is_strict_json_path(doc.path.as_deref());
        if task == Task::Format && range.is_none() && doc.is_large() {
            if builtin_json {
                return self.start_large_json(id, save, false);
            }
            // 保存时自动格式化跳过大文件外部工具，避免外部进程在几十 MB 文件上拖慢 `⌘S` 保存。
            if save {
                return Err(FormatError::Unavailable(
                    t!("format-file-too-large").to_owned(),
                ));
            }
        }
        let source = if task == Task::Format && range.is_none() && doc.is_large() {
            let large = doc
                .large_format_source()
                .map_err(FormatError::Unavailable)?;
            LaunchSource::Large {
                text: Box::new(large),
                revision: doc.revision,
            }
        } else {
            LaunchSource::Rope(doc.format_source().map_err(FormatError::Unavailable)?)
        };
        let line_ending = doc.line_ending;
        let root = self.editor.root().map(Path::to_path_buf);
        let (configured, project, plugin) = self.format_command_at(
            task,
            language.id,
            project.as_ref(),
            doc.path.as_deref().or(root.as_deref()),
        );
        let place = doc.path.as_deref().or(root.as_deref());
        let bins = plugin.and_then(|_| self.plugin_bins_at(task, language.id, place));
        let needs = plugin.and_then(|_| self.plugin_tool_needs_at(task, language.id, place));
        let plugin = plugin.map(|command| (language.id, command.clone(), bins));
        let configured = configured.cloned();
        let project = project.cloned();
        let path = match doc.path.clone() {
            Some(path) => path,
            None if language.id == "text" => {
                return Err(FormatError::Unavailable(
                    t!("format-unsaved-no-language").to_owned(),
                ));
            }
            // 工具需要读取磁盘上的文件，未保存过的文件在磁盘上不存在。
            None if configured
                .as_deref()
                .is_some_and(Plan::reads_file_from_disk) =>
            {
                let (language, task) = (language.name, task.key());
                let message = t!(
                    "format-unsaved-reads-disk",
                    language = language,
                    task = task
                );
                return Err(FormatError::Unavailable(message));
            }
            None => unsaved_path(language, root.as_deref()),
        };
        let launch = Launch {
            task,
            id,
            save,
            range,
            source,
            line_ending,
            remote: winc_backend::is_remote(&path),
            root,
            project,
            plugin,
            missing: None,
        };
        // 选择工具要逐级检查项目中的文件，在后台进行，选好后由 [`App::poll_formatting`] 继续处理。
        self.format.planning.push((id, save));
        let sender = self.format.planned.0.clone();
        let formatter = self.format.formatter.clone();
        self.spawn_blocking_then(UserEvent::FormatPlanned, move || {
            let mut launch = launch;
            let bins = launch.plugin.as_ref().and_then(|plugin| plugin.2.clone());
            let root = launch.root.as_deref();
            launch.missing = (needs.as_deref())
                .and_then(|needs| tool_missing(&formatter, (&path, root), needs, bins.as_deref()));
            let plan = match &launch.plugin {
                _ if launch.missing.is_some() => Err(FormatError::Cancelled),
                Some((_, command, bins)) => {
                    Plan::for_plugin(task, language, &path, root, command, bins.as_deref())
                }
                None => Plan::for_task(task, language, &path, root, configured.as_deref()),
            }
            .and_then(|plan| fit(plan, &launch, &formatter));
            let _ = sender.send((launch, plan));
        });
        Ok(())
    }

    /// 用后台选好、经过 [`fit`] 检查的工具 `plan` 开始格式化，必要时先询问用户能否运行。
    ///
    /// # Errors
    ///
    /// 用户不允许运行项目自带的工具或项目设置中的命令，或无法弹出询问时返回 [`FormatError`]。
    fn launch(&mut self, launch: Launch, mut plan: Plan) -> Result<(), FormatError> {
        if let Some((language, command, _)) = &launch.plugin
            && (launch.root.as_deref() != self.editor.root()
                || self
                    .plugin_tool_at(
                        launch.task,
                        language,
                        self.editor
                            .document(launch.id)
                            .and_then(|doc| doc.path.as_deref())
                            .or(launch.root.as_deref()),
                    )
                    .is_none_or(|(active, _)| active != command))
        {
            return Err(FormatError::Cancelled);
        }
        let Launch {
            task,
            id,
            save,
            range,
            source,
            line_ending,
            root,
            project,
            ..
        } = launch;
        if let Some(approval) = approval(&plan, root.as_deref(), project.as_deref()) {
            match approval.choice(&self.state) {
                Some(true) => {}
                Some(false) if approval.searchable => plan.use_system(),
                Some(false) => {
                    let what = approval.what;
                    return Err(FormatError::Failed(t!(
                        "format-approval-declined",
                        what = what
                    )));
                }
                None => return self.ask_approval(task, id, save, range, approval),
            }
        }

        let cancel = Cancel::default();
        let (formatter, sender) = (self.format.formatter.clone(), self.format.sender.clone());
        let proxy = self.link.proxy.clone();
        let timeout = if save { SAVE_TIMEOUT } else { TIMEOUT };
        match source {
            LaunchSource::Rope(sent) => {
                self.format.running.push(Running {
                    id,
                    task,
                    source: RunningSource::Rope(sent.clone()),
                    save,
                    partial: plan.is_restricted(),
                    started: Instant::now(),
                    shown: false,
                    cancel: cancel.clone(),
                });
                let job = Job {
                    plan,
                    text: sent,
                    line_ending,
                    timeout,
                };
                // 格式化工具最长运行 `TIMEOUT`（30 秒），在单独的线程上等待，不占用共用的线程池。
                winc_editor::background::spawn_blocking(move || {
                    let result = formatter.run(job, &cancel).map(FormatOutput::Rope);
                    if sender.send((id, result)).is_ok()
                        && let Some(proxy) = proxy
                    {
                        let _ = proxy.send_event(UserEvent::Formatted);
                    }
                });
            }
            LaunchSource::Large { text, revision } => {
                self.format.running.push(Running {
                    id,
                    task,
                    source: RunningSource::Large {
                        revision,
                        line_ending,
                        use_indent: None,
                        transform: false,
                    },
                    save,
                    partial: false,
                    started: Instant::now(),
                    shown: false,
                    cancel: cancel.clone(),
                });
                let job = LargeJob {
                    plan,
                    text: *text,
                    line_ending,
                    timeout,
                };
                winc_editor::background::spawn_blocking(move || {
                    let result = formatter.run_large(job, &cancel).map(|out| {
                        FormatOutput::Large(
                            out.map(|out| (Box::new(out.text), out.lines, out.tool)),
                        )
                    });
                    if sender.send((id, result)).is_ok()
                        && let Some(proxy) = proxy
                    {
                        let _ = proxy.send_event(UserEvent::Formatted);
                    }
                });
            }
        }
        Ok(())
    }

    /// 在项目设置中的命令或项目自带的程序首次运行前弹出提示框，询问是否允许运行。
    ///
    /// # Errors
    ///
    /// 没有窗口（测试中）、非 macOS 平台，或窗口上已有其他提示框、面板而无法弹出时，
    /// 返回 [`FormatError::Failed`]，本次不格式化。
    fn ask_approval(
        &mut self,
        task: Task,
        id: DocumentId,
        save: bool,
        range: Option<FormatRange>,
        approval: Approval,
    ) -> Result<(), FormatError> {
        if self.window.handle.is_some() {
            use crate::app::AlertButton;

            let message = if approval.on_save {
                t!(
                    "format-approval-allow-question",
                    what = approval.what.as_str()
                )
            } else {
                t!(
                    "format-approval-run-question",
                    what = approval.what.as_str()
                )
            };
            let mut buttons = vec![AlertButton::new(if approval.on_save {
                t!("format-approval-allow")
            } else {
                t!("format-approval-run")
            })];
            if approval.searchable {
                buttons.push(AlertButton::new(t!("format-approval-use-system")));
            }
            buttons.push(AlertButton::cancel(if approval.on_save {
                t!("format-approval-deny")
            } else {
                t!("common-cancel")
            }));
            // 保存时的询问没有「取消」：「不允许」同样是需要记录的回答。
            let cancel = if approval.on_save {
                usize::MAX
            } else {
                buttons.len() - 1
            };
            let detail = &approval.detail;
            let folder = approval.folder.clone();
            let command = approval.command.clone();
            let asked = self.present_alert(&message, detail, buttons, None, move |i, _| {
                let answer = ToolAnswer {
                    id,
                    task,
                    save,
                    range: range.clone(),
                    folder: folder.clone(),
                    command: command.clone(),
                    run: (i != cancel).then_some(i == 0),
                };
                Some(UserEvent::ToolChoice(Box::new(answer)))
            });
            // 窗口上已有其他提示框或面板时无法弹出，视为本次不格式化。
            if asked {
                return Ok(());
            }
        }

        let what = approval.what;
        Err(FormatError::Failed(t!(
            "format-approval-needed",
            what = what
        )))
    }

    /// 处理用户在提示框中对是否运行项目自带程序的回答 `answer`：记录该选择并继续格式化。
    ///
    /// 取消时仅本次不格式化，保存仍然进行。
    pub(in crate::app) fn answer_tool_choice(&mut self, answer: ToolAnswer) {
        let ToolAnswer { id, task, save, .. } = answer;
        let Some(run) = answer.run else {
            if save {
                self.save_step_done(task, id, None);
            }
            return;
        };

        self.update_state(move |state| match &answer.command {
            // 项目设置中的命令只有「运行」和「取消」两个回答，到这里的都是同意。
            Some(command) => state.approve_command(&answer.folder, command),
            None => state.set_tool_choice(&answer.folder, run),
        });
        if let Err(e) = self.start(task, id, save, answer.range) {
            if save {
                self.save_step_done(task, id, note_for(task, e));
            } else {
                self.task_failed(task, id, &e);
            }
        }
    }

    /// 接收后台线程送回的格式化结果。
    pub(in crate::app) fn poll_formatting(&mut self) {
        // 后台选好了工具：随后询问、运行；期间又要求保存的一并保存。
        while let Ok((mut launch, plan)) = self.format.planned.1.try_recv() {
            let (task, id) = (launch.task, launch.id);
            // 选择工具期间标签已关闭（见 [`App::cancel_format`]）：丢弃结果，不运行工具。
            let Some(at) = self.format.planning.iter().position(|p| p.0 == id) else {
                continue;
            };
            launch.save |= self.format.planning.swap_remove(at).1;
            let save = launch.save;
            // 保存时自动执行的工具对每个程序只提示一次，不在每次保存时重复提示。
            match launch.missing.take() {
                Some(need) if save => self.notify_missing_program_once(&need),
                Some(need) => self.notify_missing_program(&need),
                None => {}
            }
            if let Err(e) = plan.and_then(|plan| self.launch(launch, plan)) {
                if save {
                    self.save_step_done(task, id, note_for(task, e));
                } else {
                    self.task_failed(task, id, &e);
                }
            }
        }
        while let Ok((id, result)) = self.format.receiver.try_recv() {
            self.formatting_done(id, result);
        }
    }

    /// 处理文档 `id` 的格式化（修复）结果 `result`：应用修改并在状态栏提示。
    ///
    /// 作为保存流程一部分的任务，处理后继续保存流程。
    fn formatting_done(&mut self, id: DocumentId, result: Result<FormatOutput, FormatError>) {
        // 标签已关闭或任务已取消时，任务不在 `running` 中，丢弃结果。
        let Some(index) = self.format.running.iter().position(|r| r.id == id) else {
            return;
        };
        let running = self.format.running.remove(index);
        let task = running.task;

        let output = match result {
            Ok(output) => output,
            Err(e) if running.save => return self.save_step_done(task, id, note_for(task, e)),
            Err(e) => return self.task_failed(task, id, &e),
        };
        let (applied, lines, tool) = match (running.source, output) {
            (RunningSource::Rope(sent), FormatOutput::Rope(formatted)) => {
                let applied = self.apply_formatted(id, &sent, formatted.changes);
                (applied, formatted.lines, formatted.tool)
            }
            (
                RunningSource::Large {
                    revision,
                    line_ending,
                    use_indent,
                    transform,
                },
                FormatOutput::Large(outcome),
            ) => match outcome {
                Some((large, lines, tool)) => {
                    let applied =
                        self.apply_formatted_large(id, revision, *large, line_ending, use_indent);
                    if transform {
                        if running.save {
                            self.save_step_done(task, id, None);
                        }
                        return;
                    }
                    (applied, usize::try_from(lines).unwrap_or(usize::MAX), tool)
                }
                None => {
                    let tab_width = self.editor.tab_width;
                    if let Some(doc) = self.editor.document_mut(id)
                        && doc.revision == revision
                    {
                        doc.line_ending = line_ending;
                        if let Some(to_tabs) = use_indent {
                            doc.use_indent(to_tabs, tab_width);
                        }
                    }
                    self.relayout();
                    self.request_redraw();
                    if transform {
                        if running.save {
                            self.save_step_done(task, id, None);
                        }
                        return;
                    }
                    (true, 0, t!("format-json-builtin").to_owned())
                }
            },
            _ => return,
        };
        let (key, count) = (task.key(), lines);

        if running.save {
            let note = (applied && lines > 0).then(|| {
                t!(
                    "format-save-note",
                    tool = tool.as_str(),
                    task = key,
                    count = count
                )
            });
            return self.save_step_done(task, id, note);
        }

        let (clean, clean_part) = match task {
            Task::Format => (t!("format-clean"), t!("format-clean-selection")),
            Task::Fix => (t!("format-fix-clean"), t!("format-fix-clean")),
        };
        let clean_named = |name: String| match task {
            Task::Format => t!("format-clean-named", name = name),
            Task::Fix => t!("format-fix-clean-named", name = name),
        };
        let tool = tool.as_str();
        self.flash(match (applied, lines, self.background_name(id)) {
            (false, _, None) => t!("format-modified-during", task = key),
            (false, _, Some(name)) => t!("format-modified-during-named", name = name, task = key),
            (true, 0, None) if running.partial => clean_part.to_owned(),
            (true, 0, None) => clean.to_owned(),
            (true, 0, Some(name)) => clean_named(name),
            (true, _, None) if running.partial => {
                t!(
                    "format-applied-selection",
                    tool = tool,
                    task = key,
                    count = count
                )
            }
            (true, _, None) => t!("format-applied", tool = tool, task = key, count = count),
            (true, _, Some(name)) => {
                t!(
                    "format-applied-named",
                    tool = tool,
                    task = key,
                    name = name,
                    count = count
                )
            }
        });
    }

    /// 用户已切换到其他标签时返回文档 `id` 的名称，使提示能指明对应的文件；
    /// 文档仍为当前标签时返回 `None`。
    fn background_name(&self, id: DocumentId) -> Option<String> {
        if self.editor.active().map(|d| d.id) == Some(id) {
            return None;
        }
        self.editor.document(id).map(|d| d.name().into_owned())
    }

    /// 提示任务失败的原因；已取消的任务不提示。
    ///
    /// 工具出错时附带「查看输出」按钮，工具未安装时附带安装方法的按钮，
    /// 未指定工具时附带打开设置的按钮。
    fn task_failed(&mut self, task: Task, id: DocumentId, error: &FormatError) {
        if *error == FormatError::Cancelled {
            return;
        }
        let (task_key, reason) = (task.key(), error.to_string());
        let message = match self.background_name(id) {
            Some(name) => t!(
                "format-failed-named",
                task = task_key,
                name = name,
                error = reason
            ),
            None => t!("format-failed", task = task_key, error = reason),
        };
        match error {
            FormatError::Tool { output, .. } => {
                self.notify_with(
                    NoticeKind::Error,
                    message,
                    NoticeAction::ShowOutput(output.clone()),
                );
            }
            _ if !error.tools_to_install().is_empty() => {
                let dir = self
                    .editor
                    .document(id)
                    .and_then(|d| d.path.as_deref()?.parent().map(Path::to_path_buf))
                    .unwrap_or_default();
                let tools = error.tools_to_install().to_vec();
                self.notify_with(
                    NoticeKind::Error,
                    message,
                    NoticeAction::Install { tools, dir },
                );
            }
            FormatError::Unset(_) => {
                self.notify_with(NoticeKind::Error, message, NoticeAction::FormatSettings)
            }
            _ => self.notify(NoticeKind::Error, message),
        }
    }

    /// 在只读标签中显示 `tools` 的安装方法：只有一个工具时即该工具，有多个时安装其中任意一个即可。
    ///
    /// `dir` 为文件所在的目录，项目内可安装的方式排在前面。
    pub(in crate::app) fn show_install_guide(&mut self, tools: &[String], dir: &Path) {
        let tools: Vec<&str> = tools.iter().map(String::as_str).collect();
        let formatter = &self.format.formatter;
        let has = |program: &str| formatter.has(program) == Some(true);
        let Some(text) = winc_editor::format::install_guide(&tools, dir, has) else {
            return;
        };
        // 独立设置窗口把文字交给编辑窗口显示。
        self.show_output_tab(t!("format-install-title"), &text);
        self.request_redraw();
    }

    /// 保存文档 `id`，之后在状态栏提示修复、格式化的结果。
    ///
    /// 保存失败时只提示保存的错误。关闭标签或退出的流程正在等待本次保存时，保存成功后继续关闭，
    /// 保存失败则放弃整个关闭流程（处理方式同直接保存失败）。
    fn save_with_notes(&mut self, id: DocumentId) {
        // 等待的是哪个文档由提示记着：另一个文档的保存不能取走它。
        let awaited = |prompt: &mut SavePrompt| prompt.dirty.first() == Some(&id);
        let closing = self.format.then_close.take_if(awaited);
        let (notes, others) = std::mem::take(&mut self.format.notes)
            .into_iter()
            .partition::<Vec<_>, _>(|(d, _)| *d == id);
        self.format.notes = others;
        let Some(name) = self.editor.document(id).map(|d| d.name().into_owned()) else {
            self.plugin_command_save_done(id, false);
            return;
        };
        if !self.save_document(id, None) {
            self.plugin_command_save_done(id, false);
            return;
        }
        if !notes.is_empty() {
            let notes: Vec<String> = notes.into_iter().map(|(_, note)| note).collect();
            let notes = notes.join(t!("format-note-separator"));
            self.flash(t!("format-saved-with-notes", name = name, notes = notes));
        }
        self.plugin_command_save_done(id, true);
        if let Some(prompt) = closing {
            self.save_then_close(prompt);
        }
    }

    /// 是否已把格式化结果 `changes`（相对于送去格式化时的内容 `sent`）应用到文档 `id`。
    ///
    /// 滚动位置保持稳定：光标原先在屏幕上时，仍留在屏幕上的同一显示行；不在屏幕上时，
    /// 原先最上方的行仍在最上方。
    pub(in crate::app) fn apply_formatted(
        &mut self,
        id: DocumentId,
        sent: &Rope,
        changes: Vec<Change>,
    ) -> bool {
        let visible = self.visible_lines() as f64;
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };

        // 位置都按显示行计算，已折叠的行不计入。
        let scroll = doc.scroll_line;
        let caret_row = doc.row_at(doc.selection.head) as f64;
        let on_screen = caret_row >= scroll.floor() && caret_row < scroll + visible;
        let top = doc.text().line_start(doc.line_of_row(scroll as usize));
        let Some(top) = doc.apply_formatted(sent, changes, top) else {
            return false;
        };

        let scroll = if on_screen {
            doc.row_at(doc.selection.head) as f64 - (caret_row - scroll)
        } else {
            doc.row_at(top) as f64 + scroll.fract()
        };
        set_scroll_line(
            doc,
            scroll.clamp(0.0, (doc.row_count() as f64 - 2.0).max(0.0)),
        );

        if self.editor.active().map(|d| d.id) == Some(id) {
            self.relayout();
            self.clamp_scroll();
            self.reset_blink();
        }
        self.request_redraw();
        true
    }

    /// 用流式格式化生成的新 [`LargeText`] 替换大文档 `id` 的内容并回到顶部。
    fn apply_formatted_large(
        &mut self,
        id: DocumentId,
        expected_revision: u64,
        formatted: LargeText,
        line_ending: LineEnding,
        use_indent: Option<bool>,
    ) -> bool {
        let tab_width = self.editor.tab_width;
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if !doc.apply_formatted_large(expected_revision, formatted, line_ending) {
            return false;
        }
        if let Some(to_tabs) = use_indent {
            doc.use_indent(to_tabs, tab_width);
        }
        set_scroll_line(doc, 0.0);
        if self.editor.active().map(|d| d.id) == Some(id) {
            self.relayout();
            self.clamp_scroll();
            self.reset_blink();
        }
        self.request_redraw();
        true
    }

    /// 标签关闭时停止该标签的格式化并丢弃结果；正在后台选择工具的，选好后也不运行。
    pub(in crate::app) fn cancel_format(&mut self, id: DocumentId) {
        self.plugin_command_save_done(id, false);
        if let Some(index) = self.format.running.iter().position(|r| r.id == id) {
            self.format.running.remove(index).cancel.cancel();
        }
        self.format.planning.retain(|(d, _)| *d != id);
        self.format.notes.retain(|(d, _)| *d != id);
        // 等着这个文档保存的关闭流程一并放弃，否则之后的关闭请求都会被当作仍在进行。
        (self.format.then_close).take_if(|prompt| prompt.dirty.first() == Some(&id));
    }

    /// 退出前停止所有格式化，避免工具进程残留。
    pub(in crate::app) fn cancel_all_formatting(&mut self) {
        for running in self.format.running.drain(..) {
            running.cancel.cancel();
        }
        self.format.planning.clear();
        self.format.notes.clear();
    }

    /// 文档 `id` 是否正在格式化（修复），包括正在后台选择工具。
    pub(in crate::app) fn is_formatting(&self, id: DocumentId) -> bool {
        self.format.running.iter().any(|r| r.id == id)
            || self.format.planning.iter().any(|(d, _)| *d == id)
    }

    /// 返回状态栏应显示进度的任务种类（「正在格式化…」或「正在修复…」）；
    /// 没有需要显示的任务时返回 `None`。
    pub(crate) fn format_in_progress(&self) -> Option<Task> {
        self.format.running.iter().find(|r| r.shown).map(|r| r.task)
    }

    /// 对运行超过 [`SHOW_PROGRESS`] 仍未结束的任务重绘一次，使状态栏显示「正在格式化…」。
    ///
    /// 返回下一次需要唤醒的时刻；没有待显示的任务时返回 `None`。
    pub(in crate::app) fn format_progress_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut show = false;
        for running in self.format.running.iter_mut().filter(|r| !r.shown) {
            let at = running.started + SHOW_PROGRESS;
            if now >= at {
                running.shown = true;
                show = true;
            } else {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        if show {
            self.request_redraw();
        }
        next
    }
}

/// 路径是否适合交由内置严格 RFC 8259 流式 JSON 格式化器处理。
///
/// `.jsonc`/`.json5` 允许注释与尾逗号，`.jsonl`/`.ndjson` 为按行分隔的多条 JSON，均交由外部工具处理。
fn is_strict_json_path(path: Option<&Path>) -> bool {
    let ext = path
        .and_then(Path::extension)
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    !matches!(ext.as_deref(), Some("jsonc" | "json5" | "jsonl" | "ndjson"))
}

/// 返回未保存过、语言为 `language` 的文件交给格式化工具时使用的路径。
///
/// 路径形如打开的目录（没有时为临时目录）中的 `untitled.json`。工具只把该路径用作提示
/// （`--stdin-filepath`），并在其所在目录查找配置，不会读取该文件。
fn unsaved_path(language: &winc_syntax::Language, root: Option<&Path>) -> PathBuf {
    let name = (language.file_name("untitled")).unwrap_or_else(|| "untitled".to_owned());
    root.map_or_else(std::env::temp_dir, Path::to_path_buf)
        .join(name)
}

/// 返回本次格式化需要先向用户询问的内容；无需询问时返回 `None`。
///
/// 项目设置中的命令每条只询问一次，该命令用到的项目自带程序不再另外询问。
fn approval(plan: &Plan, root: Option<&Path>, project: Option<&str>) -> Option<Approval> {
    if let (Some(command), Some(root)) = (project, root) {
        return Some(Approval {
            folder: root.join(".winc"),
            command: Some(command.to_owned()),
            what: t!("format-approval-project-command", task = plan.task().key()),
            detail: t!("format-approval-project-command-detail", command = command),
            searchable: false,
            on_save: false,
        });
    }
    let Program::Project {
        path,
        folder,
        searchable,
    } = &plan.program
    else {
        return None;
    };
    let shown = path.strip_prefix(folder).unwrap_or(path);
    Some(Approval {
        folder: folder.clone(),
        command: None,
        what: t!(
            "format-approval-project-tool",
            tool = plan.tool().into_owned()
        ),
        detail: t!(
            "format-approval-project-tool-detail",
            path = shown.display().to_string()
        ),
        searchable: *searchable,
        on_save: false,
    })
}

/// 检查为 `launch` 选好的工具 `plan` 能否使用，返回限定了区段的计划。
///
/// 需要检查文件是否存在，应在后台线程调用。
///
/// # Errors
///
/// 工具不支持只处理所选内容，或命令中以相对路径写的程序不存在时返回 [`FormatError`]。
fn fit(mut plan: Plan, launch: &Launch, formatter: &Formatter) -> Result<Plan, FormatError> {
    if let Some(range) = &launch.range {
        plan.restrict(range)?;
    }
    // 命令中的相对路径指向不存在的程序时直接报错，无需询问能否运行。
    // 远端程序在运行前查找，此处无需额外向远端发送请求。
    if matches!(plan.program, Program::Project { .. })
        && !launch.remote
        && formatter.path_installed(&plan) == Some(false)
    {
        return Err(FormatError::Missing {
            message: t!("format-tool-not-found", tool = plan.tool().into_owned()),
            tools: Vec::new(),
        });
    }
    Ok(plan)
}

/// 返回保存前的修复或格式化没有开始、或失败时，保存后应显示的提示。
///
/// 无法执行（认不出语言、项目没有配置、没装工具）和已取消的情况不提示，返回 `None`。
fn note_for(task: Task, error: FormatError) -> Option<String> {
    match error {
        FormatError::Unavailable(_)
        | FormatError::Unset(_)
        | FormatError::NoTool { .. }
        | FormatError::Cancelled => None,
        error => Some(t!(
            "format-save-step-failed",
            task = task.key(),
            error = error.to_string()
        )),
    }
}

// 仅 Unix 上的测试使用：这些测试用 sh 脚本代替格式化工具，Git 相关的测试也只在 Unix 上运行。
#[cfg(all(test, unix))]
mod tests;
