//! 项目的运行配置（`.winc/run.json`）：在终端面板的标签栏上选择、运行、重新运行和停止，输出显示在
//! 终端标签中。
//!
//! 每个配置最多对应一个标签：再次运行时新标签替换旧标签。程序退出后标签保留，便于查看输出；运行
//! 配置的标签不随现场恢复。没有配置文件时列出从项目文件识别出的命令，不写文件。配置和项目文件都来自
//! 仓库，内容不可信；Forge 直接启动、不再弹确认框，只由用户的操作触发运行。
//!
//! 打开的目录和各个附加的目录各有自己的配置，依次列出；配置的工作目录相对于所属的目录。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use cpui_render::Rect;
use winc_config::{
    ConfigProblem, RunConfig, RunPlanError, affects_detected_configs, create_run_configs,
    detected_run_configs, load_run_configs, resolve_run_plan, run_configs_path,
};
use winc_editor::DocumentId;
use winc_i18n::t;
use winc_pty::protocol::ToHelper;

use super::groups::TermGroup;
use super::helper::{Integration, Launch, default_shell_applies, environment, launch, os_bytes};
use super::{HeaderHit, TermTab};
use crate::app::NoticeKind;
use crate::app::debug::DebugEntry;
use crate::app::input::context_menu::menu_below;
use crate::app::input::context_menu::{MenuButton, MenuTarget};
use crate::app::plugins::native_debugger;
use crate::app::{App, Focus, UserEvent};

mod plugin;

pub(super) use code_plugin::EnvWait;
pub(in crate::app) use code_plugin::PluginTerminal;
#[cfg(all(test, unix))]
pub(in crate::app) use plugin::run_background;
pub(in crate::app) use plugin::{Halt, PluginCommandContext, background_process};

/// 传给辅助进程的环境变量，每项是（键，值）。
type Env = Vec<(Vec<u8>, Vec<u8>)>;

/// 终端面板标签栏上运行配置的三个按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunButton {
    /// 配置名和下拉箭头。
    Menu,
    /// 运行；运行中是重新运行。
    Start,
    /// 停止。
    Stop,
}

/// 一个运行配置和它所属的目录。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunEntry {
    /// 配置所属的目录（打开的目录或附加的目录）：相对的工作目录相对于它，用户同意运行的记录
    /// 也按它区分。
    pub folder: PathBuf,
    pub config: RunConfig,
    /// 配置是从项目文件识别出来的，不是写在配置文件里的。
    pub detected: bool,
    /// 安装任务所安装的语言服务器，与同名项目命令区分。
    pub install: Option<std::sync::Arc<winc_config::plugin::Server>>,
    /// 插件命令的完整标识，项目配置没有该标识。
    pub plugin: Option<Box<crate::app::plugins::PluginCommand>>,
    /// 由调试模块启动，与同名的项目配置区分。
    pub debug: bool,
    /// 由代码插件经 `winc/openTerminal` 打开，不是任何运行配置，也不能再次运行。
    pub code: bool,
}

impl RunEntry {
    /// Java 配置优先使用主类源文件的类型图标（`markers` 里的 `.java`）。
    ///
    /// 运行配置只保存命令行，这里从命令里的主类（Maven `-Dexec.mainClass=`、Gradle
    /// `<fqcn>.main()`）或直接运行的 `.java` 路径反推源码文件。
    pub(crate) fn java_source_file(&self) -> Option<PathBuf> {
        if self.icon_kind() != RunIconKind::Java {
            return None;
        }
        thread_local! {
            static CACHE: std::cell::RefCell<std::collections::HashMap<(PathBuf, String), Option<PathBuf>>> =
                std::cell::RefCell::new(std::collections::HashMap::new());
        }
        let line = std::iter::once(self.config.command.as_str())
            .chain(self.config.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let key = (self.folder.clone(), line.clone());
        if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
            return hit;
        }
        let found = resolve_java_source(&self.folder, &line);
        CACHE.with(|c| {
            let mut map = c.borrow_mut();
            if map.len() > 512 {
                map.clear();
            }
            map.insert(key, found.clone());
        });
        found
    }
}

/// 把命令行拆成词（去掉成对的引号；不支持转义，Windows 路径原样保留）。
fn command_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch.is_whitespace() {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// 根据命令行定位 Java 主类源文件。
fn resolve_java_source(folder: &Path, command: &str) -> Option<PathBuf> {
    let words = command_words(command);
    // 1) 直接运行源文件：`java "src/main/java/com/x/Run.java"`
    for word in &words {
        if word.to_ascii_lowercase().ends_with(".java") {
            let raw = PathBuf::from(word);
            let candidate = if raw.is_absolute() {
                raw
            } else {
                folder.join(raw)
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // 2) Maven `-Dexec.mainClass=com.x.Main`
    let mut fqcn: Option<String> = None;
    for word in &words {
        let lower = word.to_ascii_lowercase();
        if let Some(pos) = lower.find("-dexec.mainclass=") {
            let value = word[pos + "-Dexec.mainClass=".len()..]
                .trim_matches(|c| c == '"' || c == '\'')
                .trim();
            if !value.is_empty() {
                fqcn = Some(value.to_string());
                break;
            }
        }
    }
    // 3) Gradle 注入脚本：`"com.x.Main.main()"`
    if fqcn.is_none() {
        for word in &words {
            let value = word.trim_matches(|c| c == '"' || c == '\'');
            if let Some(rest) = value.strip_suffix(".main()") {
                if !rest.is_empty() && !rest.contains('/') && !rest.contains('\\') {
                    fqcn = Some(rest.to_string());
                    break;
                }
            }
        }
    }
    let fqcn = fqcn?;
    let relative = PathBuf::from(fqcn.replace('.', "/")).with_extension("java");
    let mut candidates = vec![
        folder.join("src/main/java").join(&relative),
        folder.join("src").join(&relative),
    ];
    // Maven / Gradle 多模块：命令的工作目录通常是根目录，主类源文件在某个子模块里。
    let mut frontier = vec![(folder.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = frontier.pop() {
        if depth >= 2 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "target" | "build" | "node_modules" | ".git" | ".idea" | "out"
            ) {
                continue;
            }
            candidates.push(path.join("src/main/java").join(&relative));
            if depth == 0 {
                candidates.push(path.join("src").join(&relative));
            }
            frontier.push((path, depth + 1));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// 运行配置下拉、顶栏选择器和运行会话页签上的类型图标，共 24 种类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunIconKind {
    Spring,
    Npm,
    Java,
    Maven,
    Gradle,
    Go,
    Wails,
    Rust,
    Python,
    DotNet,
    Clojure,
    Cpp,
    Dart,
    Deno,
    Elixir,
    Haskell,
    Julia,
    Lua,
    Php,
    Ruby,
    Scala,
    Swift,
    Zig,
    Shell,
}

impl RunEntry {
    /// 按命令判断这条配置的运行类型。
    ///
    /// `.winc/run.json` 的配置没有 `kind` 字段，识别出的配置也以命令落盘；这里从命令和参数
    /// 一起推断：用户把目标拆进 `args`（如 `command` 是 `mvn`、`args` 是 `spring-boot:run`，
    /// 或 `command` 是 `cmd`、`args` 里才是真正的命令）时，只看 `command` 会把 Spring 配置
    /// 误判成命令行。名字末尾方括号里的目标（识别时生成的 `模块 [spring-boot:run]` 形式）
    /// 只在命令本身看不出类型时兜底，不覆盖命令里明确写出的其他工具。
    pub(crate) fn icon_kind(&self) -> RunIconKind {
        // 命令与参数拆成词一起看；参数里也可能是一整串带空格的命令（`cmd /c "mvn ..."`）。
        let mut words: Vec<String> = command_words(&self.config.command);
        for arg in &self.config.args {
            words.extend(command_words(arg));
        }
        let words: Vec<String> = words
            .iter()
            .flat_map(|word| word.split([';', '&', '|']))
            .map(|word| {
                word.trim_matches(|c| c == '"' || c == '\'' || c == ',')
                    .to_ascii_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect();
        // 先看能唯一确定类型的子命令/目标。
        if words.iter().any(|word| is_spring_goal(word)) {
            return RunIconKind::Spring;
        }
        if words.iter().any(|word| {
            word == "exec:java"
                || word.ends_with(":exec:java")
                || word.starts_with("--init-script")
                || word.contains(".main()")
        }) {
            return RunIconKind::Java;
        }
        // 第一个有意义的词是工具名：跳过环境变量赋值和 `set`/`call`/`env` 这类前缀。
        let mut iter = words.iter().peekable();
        while let Some(word) = iter.peek() {
            let assignment = word.split_once('=').is_some_and(|(key, _)| {
                !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
            if assignment || matches!(word.as_str(), "set" | "call" | "env" | "export") {
                iter.next();
            } else {
                break;
            }
        }
        let first = iter.next().map(|word| tool_name(word));
        let kind = match first.as_deref().and_then(tool_kind) {
            Some(kind) if kind != RunIconKind::Shell => Some(kind),
            // shell 包装（`cmd /c mvn ...`、`bash -c "npm run dev"`）：往后找第一个
            // 认得出的工具，找不到才算命令行。普通命令不这样扫，避免 `echo npm` 误判。
            Some(RunIconKind::Shell) => iter
                .filter(|word| !word.starts_with('-') && !matches!(word.as_str(), "/c" | "/k"))
                .find_map(|word| tool_kind(&tool_name(word)))
                .filter(|kind| *kind != RunIconKind::Shell),
            _ => None,
        };
        if let Some(kind) = kind {
            // 命令是 Maven/Gradle 却没写目标、名字里带着 Spring 目标时按 Spring 算：
            // 识别生成的配置被用户改过命令后，名字往往还是生成时的那条。
            if matches!(kind, RunIconKind::Maven | RunIconKind::Gradle)
                && name_spring_goal(&self.config.name)
            {
                return RunIconKind::Spring;
            }
            return kind;
        }
        // 复合命令（如 `uv run python`、`bin/rails server`）再看命令全文的词。
        let has = |needle: &str| words.iter().any(|word| tool_name(word) == needle);
        if has("python") || has("python3") || has("pytest") {
            RunIconKind::Python
        } else if has("rails") {
            RunIconKind::Ruby
        } else if has("cargo") {
            RunIconKind::Rust
        } else if has("flutter") || has("dart") {
            RunIconKind::Dart
        } else if name_spring_goal(&self.config.name) {
            RunIconKind::Spring
        } else {
            RunIconKind::Shell
        }
    }

    /// 展开配置后使用的工作目录。
    pub(in crate::app) fn working_directory(&self) -> PathBuf {
        if self.plugin.is_none()
            && let Some(dir) = remote::working_directory(&self.config, &self.folder)
        {
            return dir;
        }
        run_working_directory(&self.config, &self.folder)
    }

    /// 是否是同一个配置：所属目录、工作目录和名字都相同（内容可能已经改了）。
    ///
    /// 工作目录要算进去：一个工程里常有多个子目录各带一份同名脚本（`frontend-desktop` 和
    /// `frontend-mobile` 都有 `dev`、`build`），只按名字认人会把两条当成同一条——选中底色、
    /// 运行态和标签对应会一起串掉。
    fn same(&self, folder: &Path, name: &str, cwd: Option<&str>) -> bool {
        self.install.is_none()
            && self.plugin.is_none()
            && !self.debug
            && !self.code
            && self.folder == folder
            && self.config.name == name
            && self.config.cwd.as_deref() == cwd
    }

    /// 是否与 `entry` 是同一个项目配置，或同一个由调试模块启动的命令。
    fn matches(&self, entry: &Self) -> bool {
        if self.code || entry.code || entry.install.is_some() || entry.plugin.is_some() {
            return false;
        }
        if self.debug && entry.debug {
            return self.folder == entry.folder && self.config.name == entry.config.name;
        }
        !entry.debug
            && self.same(
                &entry.folder,
                &entry.config.name,
                entry.config.cwd.as_deref(),
            )
    }
}

/// 一个词是不是 Spring 的运行目标：Maven 的 `spring-boot:run`、全限定插件目标
/// `org.springframework.boot:spring-boot-maven-plugin:<版本>:run`，或 Gradle 的
/// `bootRun`（含 `:模块:bootRun` 的任务路径）。按冒号分段比对，`rebootrun`、
/// `bootrunner` 这类普通词不会误伤。
fn is_spring_goal(word: &str) -> bool {
    word == "spring-boot:run"
        || word.ends_with(":spring-boot:run")
        || (word.contains("spring-boot-maven-plugin") && word.ends_with(":run"))
        || word.rsplit(':').next() == Some("bootrun")
}

/// 名字末尾方括号里是不是 Spring 目标（识别生成的 `模块 [spring-boot:run]` 形式）。
fn name_spring_goal(name: &str) -> bool {
    let name = name.trim_end();
    let Some(open) = name.rfind('[') else {
        return false;
    };
    if !name.ends_with(']') {
        return false;
    }
    is_spring_goal(&name[open + 1..name.len() - 1].trim().to_ascii_lowercase())
}

/// 从一个词里取出工具名：去掉路径和 Windows 的可执行后缀。
fn tool_name(word: &str) -> String {
    word.rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat")
        .to_string()
}

/// 工具名对应的运行类型；不认识返回 `None`。
fn tool_kind(name: &str) -> Option<RunIconKind> {
    Some(match name {
        "npm" | "pnpm" | "yarn" | "bun" => RunIconKind::Npm,
        "mvn" | "mvnw" => RunIconKind::Maven,
        "gradle" | "gradlew" => RunIconKind::Gradle,
        "java" | "javac" => RunIconKind::Java,
        "cargo" => RunIconKind::Rust,
        "go" => RunIconKind::Go,
        "wails" => RunIconKind::Wails,
        "python" | "python3" | "py" | "pytest" | "fastapi" | "streamlit" | "flask" | "uv"
        | "poetry" | "pipenv" => RunIconKind::Python,
        "dotnet" => RunIconKind::DotNet,
        "lein" | "clojure" | "clj" => RunIconKind::Clojure,
        "cmake" | "make" | "ctest" | "gcc" | "g++" | "clang" | "cl" | "ninja" | "msbuild" => {
            RunIconKind::Cpp
        }
        "flutter" | "dart" => RunIconKind::Dart,
        "deno" => RunIconKind::Deno,
        "mix" | "elixir" | "iex" => RunIconKind::Elixir,
        "stack" | "cabal" | "ghc" | "runhaskell" => RunIconKind::Haskell,
        "julia" => RunIconKind::Julia,
        "love" | "lua" | "luajit" => RunIconKind::Lua,
        "php" | "composer" => RunIconKind::Php,
        "ruby" | "bundle" | "bundler" | "rails" | "rackup" => RunIconKind::Ruby,
        "sbt" | "scala" | "scalac" => RunIconKind::Scala,
        "swift" | "swiftc" => RunIconKind::Swift,
        "zig" => RunIconKind::Zig,
        "bash" | "sh" | "zsh" | "fish" | "pwsh" | "powershell" | "cmd" | "wsl" => {
            RunIconKind::Shell
        }
        _ => return None,
    })
}

impl RunIconKind {
    /// 这种类型在运行配置下拉里的分组标题。
    #[allow(dead_code, reason = "运行配置下拉分组标题保留，当前菜单走通用条目构造")]
    pub(in crate::app) fn label(self) -> String {
        match self {
            RunIconKind::Spring => t!("run-kind-spring").to_string(),
            RunIconKind::Npm => t!("run-kind-npm").to_string(),
            RunIconKind::Java => t!("run-kind-java").to_string(),
            RunIconKind::Maven => t!("run-kind-maven").to_string(),
            RunIconKind::Gradle => t!("run-kind-gradle").to_string(),
            RunIconKind::Go => t!("run-kind-go").to_string(),
            RunIconKind::Wails => t!("run-kind-wails").to_string(),
            RunIconKind::Rust => t!("run-kind-rust").to_string(),
            RunIconKind::Python => t!("run-kind-python").to_string(),
            RunIconKind::DotNet => t!("run-kind-dotnet").to_string(),
            RunIconKind::Clojure => t!("run-kind-clojure").to_string(),
            RunIconKind::Cpp => t!("run-kind-cpp").to_string(),
            RunIconKind::Dart => t!("run-kind-dart").to_string(),
            RunIconKind::Deno => t!("run-kind-deno").to_string(),
            RunIconKind::Elixir => t!("run-kind-elixir").to_string(),
            RunIconKind::Haskell => t!("run-kind-haskell").to_string(),
            RunIconKind::Julia => t!("run-kind-julia").to_string(),
            RunIconKind::Lua => t!("run-kind-lua").to_string(),
            RunIconKind::Php => t!("run-kind-php").to_string(),
            RunIconKind::Ruby => t!("run-kind-ruby").to_string(),
            RunIconKind::Scala => t!("run-kind-scala").to_string(),
            RunIconKind::Swift => t!("run-kind-swift").to_string(),
            RunIconKind::Zig => t!("run-kind-zig").to_string(),
            RunIconKind::Shell => t!("run-kind-shell").to_string(),
        }
    }

    /// 分组与行图标的次序；命令行垫底。
    #[allow(dead_code, reason = "运行配置下拉分组次序保留，当前菜单走通用条目构造")]
    pub(in crate::app) const ORDER: [RunIconKind; 24] = [
        RunIconKind::Spring,
        RunIconKind::Npm,
        RunIconKind::Java,
        RunIconKind::Maven,
        RunIconKind::Gradle,
        RunIconKind::Go,
        RunIconKind::Wails,
        RunIconKind::Rust,
        RunIconKind::Python,
        RunIconKind::DotNet,
        RunIconKind::Clojure,
        RunIconKind::Cpp,
        RunIconKind::Dart,
        RunIconKind::Deno,
        RunIconKind::Elixir,
        RunIconKind::Haskell,
        RunIconKind::Julia,
        RunIconKind::Lua,
        RunIconKind::Php,
        RunIconKind::Ruby,
        RunIconKind::Scala,
        RunIconKind::Swift,
        RunIconKind::Zig,
        RunIconKind::Shell,
    ];
}

/// 正在执行的复合任务计划：阶段之间按顺序等待，同阶段内的任务并行启动。
struct CompoundRun {
    folder: PathBuf,
    name: String,
    pending_stages: VecDeque<Vec<RunEntry>>,
    active: Vec<RunEntry>,
    failed: bool,
}

impl CompoundRun {
    fn is_for(&self, entry: &RunEntry) -> bool {
        self.folder == entry.folder && self.name == entry.config.name
    }
}

/// 返回运行 `entry` 及其所有展开阶段需要核验或记录的许可键与审批原文。
fn plan_approvals(entry: &RunEntry, stages: &[Vec<RunEntry>]) -> Vec<(PathBuf, String)> {
    let mut approvals = vec![(
        trust_key(&entry.folder, &entry.config),
        entry.config.approval(),
    )];
    for sub in stages.iter().flatten() {
        approvals.push((trust_key(&sub.folder, &sub.config), sub.config.approval()));
    }
    approvals
}

/// 窗口中各目录的运行配置。
pub(crate) struct RunConfigs {
    /// 各目录的配置，打开的目录的在前，附加的目录的按添加的顺序在后。
    pub list: Vec<RunEntry>,
    /// 用户选中的配置所属的目录、名字和工作目录（工作目录相对所属目录；`None` 是所属目录本身）；
    /// 为 `None` 或已不存在时使用第一个。
    pub selected: Option<(PathBuf, String, Option<String>)>,
    /// 底部的「运行」工具窗口是否处于打开状态（活动栏运行按钮的选中状态）。
    pub pane_open: bool,
    /// 上次显示「运行」时的位置是编辑区页签：收起后从活动栏再打开时
    /// 回到页签，而不是底部面板。默认在底部。
    pub last_tabbed: bool,
    /// 上一次同步运行配置时的活动终端标签 ID，只在切换到不同标签时跟随同步。
    synced_tab: Option<u16>,
    /// 当前正在推进的复合任务（若有）。
    compound: Option<CompoundRun>,
    /// 向后台发出过几次读取；只采用最后一次的结果。
    loads: u64,
    /// 后台读好的配置的通道：发送端交给工作线程，接收端由界面线程轮询。
    results: (mpsc::Sender<Loaded>, mpsc::Receiver<Loaded>),
    /// 等配置读好后在界面线程上继续做的事（运行、打开菜单）。
    after: Vec<AfterLoad>,
}

impl Default for RunConfigs {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            selected: None,
            pane_open: false,
            last_tabbed: false,
            synced_tab: None,
            compound: None,
            loads: 0,
            results: mpsc::channel(),
            after: Vec::new(),
        }
    }
}

/// 运行配置读好后在界面线程上继续做的事。
type AfterLoad = Box<dyn FnOnce(&mut App)>;

/// 后台读好的运行配置。
struct Loaded {
    /// 第几次读取，和读的是哪些目录的。
    load: u64,
    folders: Vec<PathBuf>,
    list: Vec<RunEntry>,
    debug: Vec<DebugEntry>,
    /// 遇到的问题，每项是一条完整的提示。
    problems: Vec<ConfigProblem>,
    /// 读取之前新建了哪个目录的配置文件，以及结果（是否新建）：见 [`App::edit_run_configs`]。
    created: Option<(PathBuf, std::io::Result<bool>)>,
}

impl RunConfigs {
    /// 当前选中的配置。
    pub fn current(&self) -> Option<&RunEntry> {
        let chosen = self.selected.as_ref().and_then(|(folder, name, cwd)| {
            self.list
                .iter()
                .find(|e| e.same(folder, name, cwd.as_deref()))
        });
        chosen.or_else(|| self.list.first())
    }

    /// 返回配置 `entry` 显示的名字：设了工作目录的配置把工作目录
    /// 缀在前面（`frontend-mobile: dev`），跑在工程根上的照旧只有名字。配置来自不止一个目录时
    /// 再在最前面加上目录名，以「 · 」隔开（与菜单副标题中的分隔相同）。
    pub fn label(&self, entry: &RunEntry) -> String {
        let name = entry.config.name.as_str();
        let base = match entry
            .config
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.is_empty() && *cwd != ".")
        {
            Some(cwd) => format!("{cwd}: {name}"),
            None => name.to_owned(),
        };
        if self.list.iter().all(|e| e.folder == entry.folder) {
            return base;
        }
        format!("{} · {base}", winc_editor::display_name(&entry.folder))
    }
}

/// 读取目录 `folders` 中的运行配置，返回各目录的配置和遇到的问题；`folders` 的第一个是打开的
/// 目录。
fn load_folders(folders: &[PathBuf]) -> (Vec<RunEntry>, Vec<DebugEntry>, Vec<ConfigProblem>) {
    let mut entries = Vec::new();
    let mut debug_entries = Vec::new();
    let mut messages = Vec::new();
    for folder in folders {
        let (mut list, debug_list, problems) = load_run_configs(folder);
        debug_entries.extend(debug_list.into_iter().map(|config| DebugEntry {
            folder: folder.clone(),
            config,
            file: false,
            target: None,
        }));
        // 配置文件优先；没有文件时列出识别到的命令。文件存在但为空时尊重用户的选择。
        let detected = !winc_backend::fs::exists(run_configs_path(folder));
        if detected {
            list = detected_run_configs(folder);
        }
        entries.extend(list.into_iter().map(|config| RunEntry {
            folder: folder.clone(),
            config,
            detected,
            install: None,
            plugin: None,
            debug: false,
            code: false,
        }));
        messages.extend(problems);
    }
    messages.sort_by(|a, b| a.path.cmp(&b.path));
    (entries, debug_entries, messages)
}

/// 等辅助进程准备好、知道面板尺寸以后要启动的配置。
pub(super) struct RunStart {
    pub(super) entry: RunEntry,
    pub(super) launch: Launch,
    pub(super) env: Env,
    /// 写在输出之前的命令行。
    pub(super) banner: Vec<u8>,
    /// 标签上显示的名字（见 [`RunConfigs::label`]）。
    pub(super) label: String,
    /// 启动后替换的旧标签（编号）。
    pub(super) replaces: Option<u16>,
    /// 事先为标签保留的编号，没有时启动时再分配。
    pub(super) reserved: Option<u16>,
    /// 事先为标签保留的单调实例号，没有时启动时再分配。
    pub(super) instance: Option<u64>,
    /// 新标签放在后面，不切换面板正在看的标签。
    pub(super) quiet: bool,
}

impl RunStart {
    /// 是否是保留句柄为 `handle` 的插件终端。
    pub(super) fn matches_handle(&self, (tab, instance): (u16, u64)) -> bool {
        self.reserved == Some(tab) && self.instance == Some(instance)
    }
}

/// 运行命令行用的 shell 属于哪一类：决定启动参数和引号规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellKind {
    Posix,
    /// fish：单引号内的 `\` 和 `'` 前要加 `\`。
    Fish,
    /// Nushell：单引号内不能转义，参数写在双引号内。
    Nu,
    PowerShell,
    Cmd,
    /// `wsl.exe`：命令在发行版内由用户的 shell 执行。
    Wsl,
}

/// 按程序名判断 shell 的类别，不认识的按 POSIX shell 处理。
fn shell_kind(program: &[u8]) -> ShellKind {
    let program = String::from_utf8_lossy(program).to_ascii_lowercase();
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.strip_suffix(".exe").unwrap_or(name) {
        "pwsh" | "powershell" => ShellKind::PowerShell,
        "cmd" => ShellKind::Cmd,
        "wsl" => ShellKind::Wsl,
        "fish" => ShellKind::Fish,
        "nu" => ShellKind::Nu,
        _ => ShellKind::Posix,
    }
}

/// 给参数加上 `kind` 对应的 shell 的引号，使它按原样传给程序。
///
/// PowerShell 中的参数一律写成单引号字符串：未加引号的 `,` 构成数组，`@` 开头是展开，`--%`
/// 之后不再解析。旧版本会改变的参数另有写法，见 [`powershell_native`]。以 `=` 开头的参数也加引号，
/// zsh 会把未加引号的 `=name` 换成程序的路径。
fn quote(arg: &str, kind: ShellKind) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c);
    if kind != ShellKind::PowerShell
        && !arg.is_empty()
        && !arg.starts_with('=')
        && arg.chars().all(plain)
    {
        return arg.to_owned();
    }
    match kind {
        ShellKind::Posix | ShellKind::Wsl => format!("'{}'", arg.replace('\'', r"'\''")),
        ShellKind::Fish => format!("'{}'", fish_single(arg)),
        ShellKind::Nu => format!("\"{}\"", nu_double(arg)),
        ShellKind::PowerShell
            if arg.is_empty()
                || arg.contains('"')
                || arg.ends_with('\\') && arg.contains(char::is_whitespace) =>
        {
            powershell_native(arg)
        }
        ShellKind::PowerShell => format!("'{}'", powershell_single(arg)),
        ShellKind::Cmd => format!("\"{}\"", msvcrt_quoted(arg)),
    }
}

/// 返回命令行的双引号内表示 `text` 的写法。程序按 Microsoft C 运行库的规则拆分命令行：`"` 前的
/// 一串 `\` 要加倍才表示自身，包括结尾的右引号之前的那一串。`"` 本身写成 `""`。
fn msvcrt_quoted(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    let mut backslashes = 0;
    for c in text.chars() {
        match c {
            '\\' => {
                backslashes += 1;
                continue;
            }
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
                quoted.push_str("\"\"");
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(c);
            }
        }
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted
}

/// 返回 PowerShell 中把参数 `arg` 原样传给程序的写法，用于旧版本会改变的参数。
///
/// PowerShell 7.3 起按原样传递参数，`$PSNativeCommandArgumentPassing` 为真。更早的版本丢弃空参数，
/// 不转义 `"` 和含空白的参数结尾的 `\`，参数要先写成程序拆分命令行时的写法。由运行命令行的
/// PowerShell 选择写法。Windows 上 7.3 起的版本对 `.cmd`、`.bat` 等文件和 `cmd` 等少数程序仍丢弃
/// 空参数，不转义 `"`，这里不处理。
fn powershell_native(arg: &str) -> String {
    let plain = powershell_single(arg);
    let escaped = powershell_single(&msvcrt_quoted(arg));
    format!("$(if($PSNativeCommandArgumentPassing){{'{plain}'}}else{{'\"{escaped}\"'}})")
}

/// 返回 PowerShell 单引号内表示 `text` 的写法：PowerShell 把 `'` 与 U+2018 至 U+201B 都当作
/// 单引号，各自重复一次。
pub(super) fn powershell_single(text: &str) -> String {
    let mut literal = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            literal.push(c);
        }
        literal.push(c);
    }
    literal
}

/// 返回 fish 单引号内表示 `text` 的写法：`\` 和 `'` 前加 `\`。
fn fish_single(text: &str) -> String {
    text.replace('\\', r"\\").replace('\'', r"\'")
}

/// 返回 Nushell 双引号内表示 `text` 的写法：`\` 和 `"` 前加 `\`。
fn nu_double(text: &str) -> String {
    text.replace('\\', r"\\").replace('"', r#"\""#)
}

/// 拼出交给 shell 的命令行：命令加上加了引号的参数。
///
/// cmd 把未加引号的程序名中的 `/` 当作选项的开头，以 `./` 或 `../` 开头的程序名改用 `\`。
fn command_line(config: &RunConfig, kind: ShellKind) -> String {
    let mut line = config.command.clone();
    if kind == ShellKind::Cmd && (line.starts_with("./") || line.starts_with("../")) {
        let end = line.find(char::is_whitespace).unwrap_or(line.len());
        line.replace_range(..end, &line[..end].replace('/', "\\"));
    }
    let script = kind == ShellKind::PowerShell && names_powershell_script(&config.command);
    for arg in &config.args {
        line.push(' ');
        match script {
            true => line.push_str(&format!("'{}'", powershell_single(arg))),
            false => line.push_str(&quote(arg, kind)),
        }
    }
    line
}

/// 命令 `command` 运行的是否是 `.ps1` 脚本。脚本在 PowerShell 内执行，参数不经命令行拆分，各版本都
/// 按原样收到。
fn names_powershell_script(command: &str) -> bool {
    let command = command.trim_start_matches(|c: char| c == '&' || c.is_whitespace());
    let program = match command.chars().next() {
        Some(quote @ ('\'' | '"')) => command[1..].split(quote).next(),
        _ => command.split_whitespace().next(),
    };
    program.is_some_and(|program| program.to_ascii_lowercase().ends_with(".ps1"))
}

/// 返回启动方式 `launch` 使用的 shell 的类别。
fn launch_kind(launch: &Launch, windows: bool) -> ShellKind {
    match &launch.program {
        Some(program) => shell_kind(program),
        None if windows => ShellKind::PowerShell,
        None => ShellKind::Posix,
    }
}

/// 返回写在输出之前的一行：淡色的命令行，工作目录不是打开的目录时写在后面。
///
/// 这一行带 shell 集成的命令边界标记（OSC 133 `A`、`B`，行尾 `C`），与终端里输入的命令一样
/// 成为一个命令块：滚动时命令行吸顶，程序退出后由辅助进程写入结束标记和退出码。配置来自项目
/// 仓库，控制字符换成空格，不能借此改写终端的内容。
fn banner(config: &RunConfig, kind: ShellKind) -> Vec<u8> {
    let mut line = format!("▶ {}", command_line(config, kind));
    if let Some(cwd) = config.cwd.as_deref().filter(|cwd| *cwd != ".") {
        line.push_str(&format!("  ({cwd})"));
    }
    let line: String = (line.chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("\x1b]133;A\x07\x1b]133;B\x07\x1b[2m{line}\x1b[0m\r\n\x1b]133;C\x07").into_bytes()
}

/// 返回运行 `config` 的启动方式和完整的环境变量。`terminal` 为假时 POSIX shell 以 `-c` 运行，
/// 不读取登录脚本，环境由调用方给出。`plugin` 在运行插件命令时给出取机密值的环境变量名：它们
/// 经 `WSLENV` 传入发行版，在远程主机上由标准输入给出，见 [`plugin::secret_input`]。
fn run_launch_mode(
    config: &RunConfig,
    root: &Path,
    shell: Option<&str>,
    windows: bool,
    mut env: Env,
    terminal: bool,
    plugin: Option<&[&str]>,
) -> (Launch, Env) {
    // 项目的运行配置在远端主机上由那里的登录 shell 执行。
    if plugin.is_none()
        && terminal
        && let Some(launch) = remote::remote_run(config, root)
    {
        return (launch, env);
    }
    let dir = run_working_directory(config, root);
    if let Some(at) = winc_backend::locate(&dir) {
        return (
            plugin::remote_run_launch(
                &at,
                config,
                terminal,
                plugin.is_some(),
                plugin.unwrap_or_default(),
            ),
            env,
        );
    }
    let secrets = plugin.unwrap_or_default();
    let plugin = plugin.is_some();
    let dir = os_bytes(dir.as_os_str());
    // 默认 shell 是本机的命令：目录在 WSL 发行版中时命令在发行版内运行。
    let shell = shell.filter(|_| default_shell_applies(&dir, windows));
    let mut launch = launch(shell, dir, windows, Integration::Off);
    let kind = launch_kind(&launch, windows);
    let line = command_line(config, kind);
    let args: Vec<String> = match kind {
        ShellKind::Posix | ShellKind::Fish | ShellKind::Nu if terminal => {
            vec!["-i".into(), "-c".into(), line]
        }
        ShellKind::Posix | ShellKind::Fish | ShellKind::Nu => vec!["-c".into(), line],
        ShellKind::PowerShell if plugin && windows => vec![
            "-NoLogo".into(),
            "-EncodedCommand".into(),
            winc_backend::remote::encode_powershell(&line),
        ],
        ShellKind::PowerShell => vec!["-NoLogo".into(), "-Command".into(), line],
        ShellKind::Cmd if plugin && windows => vec![
            "/D".into(),
            "/V:OFF".into(),
            "/S".into(),
            "/C".into(),
            format!("\"{line}\""),
        ],
        ShellKind::Cmd if windows => vec!["/S".into(), "/C".into(), format!("\"{line}\"")],
        ShellKind::Cmd => vec!["/C".into(), line],
        ShellKind::Wsl => {
            let script = if terminal {
                r#"command=$1; shift; exec env -- "$@" "${SHELL:-/bin/sh}" -lic "$command""#
            } else {
                r#"command=$1; shift; exec env -- "$@" "${SHELL:-/bin/sh}" -lc "$command""#
            };
            // 插件的命令行按 POSIX shell 的规则写出，交给 `/bin/sh` 执行，登录 shell 只解释固定的
            // 一行，提供登录环境。
            let (command, line) = if plugin {
                let line = match terminal {
                    true => line,
                    false => plugin::watched_line(&line),
                };
                let line = format!("{}={line}", plugin::RUN_LINE);
                (plugin::LOGIN_RUN.to_owned(), Some(line))
            } else {
                (line, None)
            };
            ["--exec", "sh", "-c", script, "sh"]
                .into_iter()
                .map(str::to_owned)
                .chain([command])
                .chain(
                    (config.env.iter())
                        .filter(|(key, _)| !secrets.contains(&key.as_str()))
                        .map(|(key, value)| format!("{key}={value}")),
                )
                .chain(line)
                .collect()
        }
    };
    launch.args.extend(args.into_iter().map(String::into_bytes));
    // cmd 不识别 `\"`，命令行原样传递，不按参数的规则加引号。
    if windows && kind == ShellKind::Cmd {
        let index = launch.args.len() - 1;
        launch
            .args
            .insert(index, winc_pty::protocol::RAW_CMD_TAIL.to_vec());
    }
    // cmd 默认先在当前目录中查找程序，插件命令的工作目录可能是项目或插件目录，只按 `PATH` 查找。
    if plugin && windows && kind == ShellKind::Cmd {
        let key = b"NoDefaultCurrentDirectoryInExePath";
        env.retain(|(old, _)| !old.eq_ignore_ascii_case(key));
        env.push((key.to_vec(), b"1".to_vec()));
    }
    let forwarded = |key: &str| kind != ShellKind::Wsl || secrets.contains(&key);
    for (key, value) in config.env.iter().filter(|(key, _)| forwarded(key)) {
        env.retain(|(old, _)| {
            if windows {
                !old.eq_ignore_ascii_case(key.as_bytes())
            } else {
                old != key.as_bytes()
            }
        });
        env.push((key.clone().into_bytes(), value.clone().into_bytes()));
    }
    if kind == ShellKind::Wsl && !secrets.is_empty() {
        share_with_wsl(&mut env, secrets);
    }
    (launch, env)
}

/// 在 `WSLENV` 中列出 `names`，使 `wsl.exe` 把这些变量传入发行版。`env` 中没有 `WSLENV` 时沿用
/// 本进程的值。
fn share_with_wsl(env: &mut Env, names: &[&str]) {
    let at = (env.iter()).position(|(key, _)| key.eq_ignore_ascii_case(b"WSLENV"));
    let mut list = match at {
        Some(at) => env.remove(at).1,
        None => std::env::var("WSLENV").unwrap_or_default().into_bytes(),
    };
    for name in names {
        if !list.is_empty() {
            list.push(b':');
        }
        list.extend_from_slice(name.as_bytes());
        // `u`：只在从 Windows 进入发行版时传递。
        list.extend_from_slice(b"/u");
    }
    env.push((b"WSLENV".to_vec(), list));
}

fn run_working_directory(config: &RunConfig, root: &Path) -> PathBuf {
    config
        .cwd
        .as_ref()
        .map_or_else(|| root.to_path_buf(), |cwd| root.join(cwd))
}

/// 记录用户同意运行 `config` 时使用的键：同一个文件中的各配置分别记录。
///
/// 名字接在配置文件的路径后面，不用 `Path::join`：名字写成绝对路径时它会取代整个路径，键就
/// 成了别的目录的。设了工作目录的再缀上工作目录——同一个文件里不同子目录常有同名脚本，
/// 只按名字记的话同意过其中一条会把另一条的记录顶掉。
fn trust_key(root: &Path, config: &RunConfig) -> PathBuf {
    let mut key = run_configs_path(root).into_os_string();
    key.push(std::path::MAIN_SEPARATOR_STR);
    key.push(&config.name);
    if let Some(cwd) = config
        .cwd
        .as_deref()
        .filter(|cwd| !cwd.is_empty() && *cwd != ".")
    {
        key.push(std::path::MAIN_SEPARATOR_STR);
        key.push(cwd);
    }
    PathBuf::from(key)
}

impl App {
    /// 在后台重新读取各目录的运行配置；终端模块关着或没有打开目录时清空。
    pub(in crate::app) fn reload_run_configs(&mut self) {
        self.reload_run_configs_then(|_| {});
    }

    /// 同 [`App::reload_run_configs`]，配置读好换上后在界面线程上调用 `after`；期间换了目录时
    /// 不调用。
    pub(in crate::app) fn reload_run_configs_then(
        &mut self,
        after: impl FnOnce(&mut App) + 'static,
    ) {
        self.load_run_configs_then(None, after);
    }

    /// 同 [`App::reload_run_configs_then`]，给出 `create` 时先在后台为这个目录新建配置文件
    /// （[`create_run_configs`]）再读取。目录可能在远端主机上，读写都不在界面线程上进行。
    fn load_run_configs_then(
        &mut self,
        create: Option<PathBuf>,
        after: impl FnOnce(&mut App) + 'static,
    ) {
        self.run.loads += 1;
        self.run.after.push(Box::new(after));
        let load = self.run.loads;
        let folders = self.run_folders();
        if folders.is_empty() && create.is_none() {
            self.debug.entries.clear();
            self.run_configs_loaded(Vec::new(), Vec::new());
            return;
        }
        let sender = self.run.results.0.clone();
        self.spawn_then(UserEvent::RunConfigsLoaded, move || {
            let created = create.map(|folder| {
                let result = create_run_configs(&folder, native_debugger());
                (folder, result)
            });
            let (list, debug, problems) = load_folders(&folders);
            let _ = sender.send(Loaded {
                load,
                folders,
                list,
                debug,
                problems,
                created,
            });
        });
    }

    /// 返回读取运行配置的目录：打开的目录在前，其后是附加的目录；终端模块关着时为空。
    pub(in crate::app) fn run_folders(&self) -> Vec<PathBuf> {
        let workspace = self.editor.workspace.as_ref();
        let folders = workspace.filter(|_| self.terminal_enabled()).into_iter();
        folders
            .flat_map(|ws| ws.folders().map(Path::to_path_buf))
            .collect()
    }

    /// 收取后台读好的运行配置：只采用最后一次读取的，期间换了目录的丢弃。新建配置文件的结果
    /// 总是处理（[`App::run_configs_created`]）。
    pub(in crate::app) fn poll_run_configs(&mut self) {
        while let Ok(loaded) = self.run.results.1.try_recv() {
            if let Some((folder, result)) = loaded.created {
                self.run_configs_created(folder, result);
            }
            if loaded.load != self.run.loads {
                continue;
            }
            if self.run_folders() == loaded.folders {
                self.debug.entries = loaded.debug;
                self.run_configs_loaded(loaded.list, loaded.problems);
            } else {
                self.run.after.clear();
            }
        }
    }

    /// 换上读好的运行配置，报告其中新出现的问题，再做等着它的事。
    fn run_configs_loaded(&mut self, list: Vec<RunEntry>, problems: Vec<ConfigProblem>) {
        let changed = self.run.list != list;
        self.run.list = list;
        self.update_config_notice(&problems, |p| p.path.ends_with(".winc/run.json"));
        if changed {
            self.relayout();
            self.request_redraw();
        }
        for after in std::mem::take(&mut self.run.after) {
            after(self);
        }
    }

    /// 打开另一个目录时换上它的运行配置和现场中选中的配置（`run` 是名字，`folder` 是所属的附加
    /// 目录，`cwd` 是配置的工作目录，见 [`App::session_run`]）；读好之前没有配置。
    pub(in crate::app) fn switch_run_configs(
        &mut self,
        run: Option<String>,
        folder: Option<PathBuf>,
        cwd: Option<String>,
    ) {
        let root = self.editor.root().map(Path::to_path_buf);
        self.run.selected = run
            .zip(folder.or(root))
            .map(|(name, folder)| (folder, name, cwd));
        self.run.synced_tab = None;
        self.run.compound = None;
        self.run.list.clear();
        self.debug.entries.clear();
        self.run.list.clear();
        self.run.after.clear();
        self.reload_run_configs();
        self.reload_maven();
    }

    /// 窗口建好时读取运行配置和上次选中的配置：启动时恢复的目录不经过 `open_folder_now`。
    pub(in crate::app) fn load_run_configs_for_window(&mut self) {
        let session = self.current_session();
        let run = session.map(|s| (s.run.clone(), s.run_folder.clone(), s.run_cwd.clone()));
        let (run, folder, cwd) = run.unwrap_or_default();
        self.switch_run_configs(run, folder, cwd);
    }

    /// 返回现场中记下的选中的配置：名字、工作目录，和不在打开的目录中时所属的目录（在打开的目录
    /// 中时只记名字，与只有一个目录时相同）。
    pub(in crate::app) fn session_run(&self) -> (Option<String>, Option<PathBuf>, Option<String>) {
        let Some((folder, name, cwd)) = self.run.selected.clone() else {
            return (None, None, None);
        };
        let root = self.editor.root();
        (
            Some(name),
            (root != Some(folder.as_path())).then_some(folder),
            cwd,
        )
    }

    /// 一批文件变化里有某个目录的运行配置文件时重新读取。
    pub(in crate::app) fn run_configs_changed(&mut self, rescan: bool, paths: &[PathBuf]) {
        let Some(workspace) = &self.editor.workspace else {
            return;
        };
        let affected = |path: &PathBuf| {
            (workspace.folders()).any(|folder| {
                *path == run_configs_path(folder) || affects_detected_configs(folder, path)
            })
        };
        if rescan || paths.iter().any(affected) {
            self.reload_run_configs();
        }
        self.maven_files_changed(rescan, paths);
    }

    /// 配置 `entry` 的程序还在运行时返回（终端在第几栏，终端的编号），终端可以是拆分出的。
    fn running_config(&self, entry: &RunEntry) -> Option<(usize, u16)> {
        if self.terminal.crashed {
            return None;
        }
        let running = |tab: &TermTab| {
            tab.ended.is_none() && tab.run.as_ref().is_some_and(|r| r.matches(entry))
        };
        (0..self.terminal.group_count()).find_map(|at| {
            let mut panes = self.terminal.group_tabs(at).iter().flat_map(TermTab::panes);
            Some((at, panes.find(|tab| running(tab))?.id))
        })
    }

    /// 当前选中的配置是否正在运行。
    pub(crate) fn run_config_running(&self) -> bool {
        (self.run.current()).is_some_and(|entry| {
            self.running_config(entry).is_some()
                || self.run.compound.as_ref().is_some_and(|compound| {
                    compound.is_for(entry)
                        && compound
                            .active
                            .iter()
                            .any(|sub| self.running_config(sub).is_some())
                })
        })
    }

    /// 运行配置下拉行尾那颗按钮：`stop` 时停掉第 `index` 条正在跑的会话，否则选中并启动它。
    ///
    /// 运行会顺手把下拉收起（输出在底部的运行窗口里），停止则留在原地，
    /// 那条配置的按钮随即变回运行。
    pub(in crate::app) fn run_row_action(&mut self, index: usize, stop: bool) {
        if stop {
            self.stop_run_config(index);
            return;
        }
        self.dismiss_popup();
        self.launch_run_config(index);
    }

    /// 选中并运行第 `index` 条配置。
    pub(in crate::app) fn launch_run_config(&mut self, index: usize) {
        let Some(entry) = self.run.list.get(index).cloned() else {
            return;
        };
        self.run.selected = Some((
            entry.folder.clone(),
            entry.config.name.clone(),
            entry.config.cwd.clone(),
        ));
        self.remember_session();
        self.run_entry(entry);
    }

    /// 停止第 `index` 条配置正在跑的那台进程，标签保留。
    pub(in crate::app) fn stop_run_config(&mut self, index: usize) {
        let Some(entry) = self.run.list.get(index).cloned() else {
            return;
        };
        if let Some((at, tab)) = self.running_config(&entry) {
            self.stop_run_tab(at, tab);
        }
    }

    /// 运行当前选中的配置，已在运行时结束后重新运行；还没有配置时打开配置文件。
    pub(in crate::app) fn run_current_config(&mut self) {
        self.reload_run_configs_then(Self::run_loaded_config);
    }

    /// 展开 `entry` 对应的执行计划（按阶段排列）：普通配置返回单阶段，复合配置展开其依赖图。
    fn resolve_entry_stages(&self, entry: &RunEntry) -> Result<Vec<Vec<RunEntry>>, RunPlanError> {
        if entry.config.depends_on.is_empty() {
            return Ok(vec![vec![entry.clone()]]);
        }
        let folder_configs: Vec<RunConfig> = self
            .run
            .list
            .iter()
            .filter(|item| item.folder == entry.folder)
            .map(|item| item.config.clone())
            .collect();
        let stages = resolve_run_plan(&folder_configs, &entry.config.name)?;
        Ok(stages
            .into_iter()
            .map(|stage| {
                stage
                    .into_iter()
                    .map(|cfg| RunEntry {
                        folder: entry.folder.clone(),
                        config: cfg.clone(),
                        detected: entry.detected,
                        install: None,
                        plugin: None,
                        debug: false,
                        code: false,
                    })
                    .collect()
            })
            .collect())
    }

    /// 运行刚读好的配置里当前选中的一个。
    fn run_loaded_config(&mut self) {
        let Some(entry) = self.run.current().cloned() else {
            self.edit_run_configs();
            return;
        };
        self.run_entry(entry);
    }

    /// 运行配置 `entry`：直接启动，不再弹确认框；复合配置按依赖阶段依次启动。
    fn run_entry(&mut self, entry: RunEntry) {
        let stages = match self.resolve_entry_stages(&entry) {
            Ok(stages) => stages,
            Err(RunPlanError::Missing(name)) => {
                self.notify(
                    NoticeKind::Error,
                    t!("config-run-unknown-dependency", name = name),
                );
                return;
            }
            Err(RunPlanError::Cycle(cycle)) => {
                self.notify(
                    NoticeKind::Error,
                    t!("config-run-dependency-cycle", cycle = cycle.join(" -> ")),
                );
                return;
            }
        };
        self.start_resolved_run(entry, stages);
    }

    /// 确认框上同意按 `stages` 运行 `entry`：记下来，内容不变时不再询问。
    pub(crate) fn approved_run(&mut self, entry: RunEntry, stages: Vec<Vec<RunEntry>>) {
        let approvals = plan_approvals(&entry, &stages);
        self.update_state(move |state| {
            for (key, approval) in approvals {
                state.approve_command_only(&key, &approval);
            }
        });
        self.start_resolved_run(entry, stages);
    }

    /// 按已解析的阶段列表启动运行；单任务直接走 `start_run`，多阶段由 `CompoundRun` 接力推进。
    fn start_resolved_run(&mut self, entry: RunEntry, stages: Vec<Vec<RunEntry>>) {
        let mut pending: VecDeque<Vec<RunEntry>> = stages.into();
        let Some(first) = pending.pop_front() else {
            return;
        };
        if entry.config.depends_on.is_empty() && pending.is_empty() && first.len() == 1 {
            if let Some(single) = first.into_iter().next() {
                self.start_run(single);
            }
            return;
        }
        self.run.compound = Some(CompoundRun {
            folder: entry.folder,
            name: entry.config.name,
            pending_stages: pending,
            active: first.clone(),
            failed: false,
        });
        for sub in first {
            self.start_run_as(sub, true);
        }
    }

    /// 某个终端标签退出后推进当前复合任务：同阶段全部以 0 退出后启动下一阶段，失败或被停止则中止。
    pub(super) fn advance_compound_run(&mut self, id: u16, code: i32) {
        let Some((run, stopped)) = self
            .terminal
            .by_id(id)
            .and_then(|tab| tab.run.clone().map(|run| (run, tab.stopped)))
        else {
            return;
        };
        self.finish_compound_step(&run, code != 0 || stopped);
    }

    /// 复合任务的当前阶段中 `run` 已结束，`failed` 为真时不再启动后面的阶段。
    fn finish_compound_step(&mut self, run: &RunEntry, failed: bool) {
        let next_stage = {
            let Some(compound) = self.run.compound.as_mut() else {
                return;
            };
            let Some(pos) = compound.active.iter().position(|item| item.matches(run)) else {
                return;
            };
            compound.active.remove(pos);
            if failed {
                compound.failed = true;
                compound.pending_stages.clear();
            }
            if !compound.active.is_empty() {
                None
            } else if !compound.failed {
                if let Some(next) = compound.pending_stages.pop_front() {
                    compound.active = next.clone();
                    Some(next)
                } else {
                    self.run.compound = None;
                    None
                }
            } else {
                self.run.compound = None;
                None
            }
        };
        if let Some(stage) = next_stage {
            for sub in stage {
                self.start_run_as(sub, false);
            }
        }
    }

    /// 按用户的操作启动 `entry`，见 [`App::start_run_as`]。
    pub(in crate::app) fn start_run(&mut self, entry: RunEntry) {
        // 复合任务等待的终端已经关闭时，单独启动的同一配置退出后不推进该任务。
        if self.running_config(&entry).is_none() {
            self.finish_compound_step(&entry, true);
        }
        self.start_run_as(entry, true);
    }

    /// 启动 `entry`：还在运行时先停止，退出后再启动；已退出的标签被新标签替换。`asked` 为假时
    /// 不是用户刚刚要求的（停止之后重新启动、复合任务的下一阶段），不切换编辑区的标签。
    pub(super) fn start_run_as(&mut self, entry: RunEntry, asked: bool) {
        if entry.install.is_some() && (!self.lsp_enabled() || !self.terminal_enabled()) {
            return;
        }
        if let Some(command) = &entry.plugin
            && !self.plugin_run_available(command, &entry.folder)
        {
            return;
        }
        // 辅助进程退出了：先恢复其他标签，运行配置的旧标签随之消失。
        if self.terminal.crashed {
            self.restart_terminal_tab();
        }
        // 这个配置的标签在别的栏里：改用那一栏，在原来的标签里重新运行。
        let folder = &entry.folder;
        let has = |tab: &TermTab| {
            tab.run.as_ref().is_some_and(|run| {
                if entry.install.is_some() {
                    run.install == entry.install && run.folder == *folder
                } else if let Some(plugin) = &entry.plugin {
                    run.plugin.as_ref().is_some_and(|old| old.id == plugin.id)
                        && run.folder == *folder
                        && run.config.command == entry.config.command
                        && run.config.args == entry.config.args
                        && run.config.cwd == entry.config.cwd
                } else {
                    run.matches(&entry)
                }
            })
        };
        // 还在运行的优先于已退出的。
        let find = |running: bool| {
            (0..self.terminal.group_count()).find_map(|at| {
                (self.terminal.group_tabs(at).iter().flat_map(TermTab::panes))
                    .find(|pane| has(pane) && pane.ended.is_none() == running)
                    .map(|pane| (at, pane.id, running))
            })
        };
        let old = find(true).or_else(|| find(false));
        if let Some((at, ..)) = old
            && (asked || self.terminal.editor_at(at).is_none())
        {
            self.focus_terminal_group(at);
        }
        if let Some((_, id, true)) = old {
            if let Some(index) = self.terminal.index_of(id) {
                self.activate_terminal_tab(index);
            }
            if entry.install.is_some() {
                self.reveal_run_panel(Some(id), asked);
                return;
            }
            let t = &mut self.terminal;
            if let Some(tab) = t.by_id(id) {
                tab.rerun = true;
                // 退出后按这一次的配置启动：配置文件在运行期间可能已修改。
                tab.run = Some(entry);
            }
            if let Some(client) = &t.client {
                client.send(&ToHelper::Stop { tab: id });
            }
            self.drop_other_tab_state();
            self.reveal_run_panel(Some(id), asked);
            return;
        }
        // 运行配置不经过交互式 shell 的集成脚本，不涉及 Python 环境的加载。
        let prompt = self.config.terminal_prompt != Some(false);
        let base = winc_backend::local::environment();
        let env = environment(base, prompt, &super::python::TermPython::Found, false);
        // 安装时使用默认 shell，避免本机命令被转到配置的 WSL 发行版。
        let shell = self
            .config
            .terminal_shell
            .as_deref()
            .filter(|_| entry.install.is_none());
        let config = &entry.config;
        let plugin_shell = entry
            .plugin
            .as_ref()
            .and_then(|_| plugin::plugin_local_shell(&entry.folder, shell));
        let shell = plugin_shell.as_deref().or(shell);
        let secrets = (entry.plugin.as_deref()).map(crate::app::plugins::secrets::secret_env);
        let (launch, env) = run_launch_mode(
            config,
            &entry.folder,
            shell,
            cfg!(windows),
            env,
            true,
            secrets.as_deref(),
        );
        let mut display;
        let shown = match &entry.plugin {
            Some(plugin)
                if crate::app::plugins::program_platform(Some(&entry.folder))
                    == Some(winc_config::plugin::Platform::Windows) =>
            {
                display = config.clone();
                display.command.clone_from(&plugin.command.run.command);
                &display
            }
            _ => config,
        };
        // 项目的运行配置在远端主机上由那里的登录 shell 执行，插件命令的写法见 `plugin`。
        let kind = match &entry.plugin {
            Some(_) => None,
            None => remote::host_kind(&entry.folder),
        };
        let banner = banner(shown, kind.unwrap_or(launch_kind(&launch, cfg!(windows))));
        let label = self.run.label(&entry);
        let replaces = old.map(|(_, id, _)| id);
        self.terminal.run_queue.push(RunStart {
            entry,
            launch,
            env,
            banner,
            label,
            replaces,
            reserved: None,
            instance: None,
            quiet: false,
        });
        self.reveal_run_panel(replaces, asked);
    }

    /// 显示运行工具窗口并启动辅助进程。运行窗口只有一个：已有运行页签就切到它；
    /// 上次位于页签栏就恢复成页签；旧终端 `old` 在别的面板/编辑区标签里时显示它所在处
    /// （`switch` 为假时不切换编辑区标签）；否则打开底部运行面板。
    /// 焦点留在原处，不打断正在进行的编辑（运行页签的切换除外，见 Forge 运行窗口唯一性）。
    fn reveal_run_panel(&mut self, old: Option<u16>, switch: bool) {
        // 运行已经在编辑区页签里：把那个页签切到前台，不再打开底部面板。
        if let Some(document) = self.run_pane_tab_document() {
            self.run.pane_open = false;
            self.run.last_tabbed = true;
            if switch {
                self.focus_editor_terminal_document(document);
            }
            self.start_terminal();
            self.relayout();
            self.remember_session();
            self.request_redraw();
            return;
        }
        // 上次把运行窗口最大化在标签栏：再次运行仍回到标签栏，不在底栏另开一份。
        if self.run.last_tabbed {
            self.move_run_pane_to_tab();
            self.start_terminal();
            return;
        }
        let at = (old.and_then(|id| self.terminal.group_of(id)))
            .unwrap_or_else(|| self.ensure_terminal_panel_group());
        match self.terminal.editor_at(at) {
            Some(document) if switch && !self.terminal.group_shown(at) => {
                let focus = self.focus;
                self.focus_editor_terminal_document(document);
                self.set_focus(focus);
            }
            Some(_) => {}
            None => {
                let dock = self.terminal.group_dock(at);
                if dock == super::Dock::Primary {
                    self.run.pane_open = true;
                    self.run.last_tabbed = false;
                    self.ensure_terminal_panel_group();
                }
                self.reveal_terminal_dock(dock);
                self.set_dock_open(dock, true);
                self.hide_aux_tab(dock);
            }
        }
        if self.terminal.height <= 0.0 {
            self.terminal.height = super::DEFAULT_HEIGHT;
        }
        self.start_terminal();
        self.terminal_activated();
        self.relayout();
        self.request_redraw();
    }

    /// 停止编号为 `id` 的运行标签（在第 `at` 栏，可以是拆分出的），标签和输出保留。
    fn stop_run_tab(&mut self, at: usize, id: u16) {
        self.with_terminal_group(at, |app| {
            let t = &mut app.terminal;
            if let Some(tab) = t.by_id(id) {
                tab.rerun = false;
                tab.stopped = true;
            }
            if let Some(client) = &t.client {
                client.send(&ToHelper::Stop { tab: id });
            }
        });
    }

    /// 停止配置 `entry` 正在跑的标签（调试模块的构建或被调试程序），标签保留。
    fn stop_config(&mut self, entry: &RunEntry) {
        if let Some(compound) = self.run.compound.take() {
            if compound.is_for(entry) {
                for sub in &compound.active {
                    self.stop_single_config(sub);
                }
                return;
            }
            self.run.compound = Some(compound);
        }
        self.stop_single_config(entry);
    }

    /// 停止单个运行配置对应的终端标签。
    fn stop_single_config(&mut self, entry: &RunEntry) {
        let Some((at, id)) = self.running_config(entry) else {
            return;
        };
        self.with_terminal_group(at, |app| {
            let t = &mut app.terminal;
            if let Some(tab) = t.by_id(id) {
                tab.rerun = false;
                tab.stopped = true;
            }
            if let Some(client) = &t.client {
                client.send(&ToHelper::Stop { tab: id });
            }
        });
    }

    /// 停止当前选中的配置，标签保留。
    pub(in crate::app) fn stop_current_config(&mut self) {
        let Some(entry) = self.run.current().cloned() else {
            return;
        };
        self.stop_config(&entry);
    }

    /// 顶栏停止按钮：在任意会话（包括 Maven 临时会话）运行时都出现；
    /// 选中的配置在跑就停它，否则停第一条仍在跑的运行标签。
    pub(in crate::app) fn stop_toolbar_run(&mut self) {
        if self.run_config_running() {
            self.stop_current_config();
            return;
        }
        if self.terminal.crashed {
            return;
        }
        let hit = (0..self.terminal.group_count()).find_map(|at| {
            let id = self
                .terminal
                .group_tabs(at)
                .iter()
                .find(|tab| tab.ended.is_none() && tab.run.is_some())?
                .id;
            Some((at, id))
        });
        if let Some((at, id)) = hit {
            self.stop_run_tab(at, id);
        }
    }

    /// 按下运行配置的按钮。
    pub(crate) fn press_run_button(&mut self, button: RunButton) {
        match button {
            RunButton::Menu => {
                // 终端面板标题栏上的运行选择器：菜单贴在这一栏下方，而不是顶栏的选择器下方。
                let hit = HeaderHit::Run(RunButton::Menu);
                let anchor = self
                    .hits
                    .terminal
                    .iter()
                    .find(|(_, h)| *h == hit)
                    .map(|(rect, _)| *rect)
                    .or_else(|| {
                        self.hits
                            .toolbar
                            .iter()
                            .find(|(_, button)| *button == crate::app::ToolbarButton::RunConfig)
                            .map(|(rect, _)| *rect)
                    });
                if let Some(anchor) = anchor {
                    self.open_run_configs_menu(anchor);
                }
            }
            RunButton::Start => self.run_current_config(),
            RunButton::Stop => self.stop_toolbar_run(),
        }
    }

    /// 顶栏运行选择器的下拉：必须贴在顶栏点击的这颗控件下方。不能复用
    /// [`Self::press_run_button`]，那里会优先找到下方终端标题栏的同名控件。
    pub(in crate::app) fn open_toolbar_run_configs_menu(&mut self) {
        let anchor = self
            .hits
            .toolbar
            .iter()
            .find(|(_, button)| *button == crate::app::ToolbarButton::RunConfig)
            .map(|(rect, _)| *rect);
        if let Some(anchor) = anchor {
            self.open_run_configs_menu(anchor);
        }
    }

    /// 读好配置后，在 `anchor` 下方弹出运行配置菜单。
    fn open_run_configs_menu(&mut self, anchor: Rect) {
        self.reload_run_configs_then(move |app| {
            let at = menu_below(anchor);
            app.open_button_menu(MenuButton::RunConfigs, MenuTarget::RunConfigs, at);
        });
    }

    /// 是否有运行配置的进程还在跑（活动栏运行按钮的绿点）。
    pub(crate) fn any_run_running(&self) -> bool {
        !self.terminal.crashed
            && self
                .terminal
                .all_tabs()
                .any(|tab| tab.run.is_some() && tab.ended.is_none())
    }

    /// 底部停靠的运行工具窗口是否正在显示（面板展开且处于运行模式）。
    pub(crate) fn run_pane_shown(&self) -> bool {
        self.run.pane_open
            && self.terminal.primary.open
            && self.terminal.dock_visible(super::Dock::Primary)
            && self.terminal.group_dock(self.terminal.group_at) == super::Dock::Primary
            && self.terminal.editor_at(self.terminal.group_at).is_none()
    }

    /// 界面上现有的运行工具窗口页签。
    pub(crate) fn run_pane_tab_document(&self) -> Option<DocumentId> {
        self.editor
            .documents
            .iter()
            .find(|doc| doc.run_pane)
            .map(|doc| doc.id)
    }

    /// 运行工具窗口页签对应的终端栏；页签不在编辑器标签里时返回 `None`。
    pub(crate) fn run_pane_tab_group(&self) -> Option<usize> {
        let document = self.run_pane_tab_document()?;
        self.editor_terminal_group(document)
    }

    /// 当前正在用的终端栏是否就是运行工具窗口页签。
    pub(crate) fn run_pane_tab_active_here(&self) -> bool {
        self.terminal
            .editor_document()
            .and_then(|id| self.editor.document(id))
            .is_some_and(|doc| doc.run_pane)
    }

    /// 运行工具窗口里现在没有运行输出可显示（还没跑过配置时显示空状态提示）。
    pub(crate) fn run_pane_empty(&self) -> bool {
        self.run_pane_shown()
            && !self.terminal.dock_groups(super::Dock::Primary).any(|at| {
                self.terminal.editor_at(at).is_none()
                    && self
                        .terminal
                        .group_tabs(at)
                        .iter()
                        .any(|tab| tab.run.is_some())
            })
    }

    /// 第 `at` 栏是否按工具窗口区分标签：底部默认面板里，运行窗口只显示运行会话，
    /// 终端窗口只显示普通 shell；其他面板和编辑器终端保持原样。
    pub(crate) fn window_filtered_group(&self, at: usize) -> bool {
        self.terminal.editor_at(at).is_none()
            && self.terminal.group_dock(at) == super::Dock::Primary
    }

    /// 第 `at` 栏的第 `index` 个标签是否在当前工具窗口里显示。
    pub(crate) fn tab_visible_in_window(&self, at: usize, index: usize) -> bool {
        let Some(tab) = self.terminal.group_tabs(at).get(index) else {
            return false;
        };
        if !self.window_filtered_group(at) {
            return true;
        }
        tab.run.is_some() == self.run.pane_open
    }

    /// 把各栏正在看的标签调整到当前工具窗口的种类：运行窗口尽量看运行会话，终端窗口尽量看
    /// 普通 shell；没有同类标签时保留原下标，由空状态或新建终端处理。
    pub(in crate::app) fn fix_window_active_tabs(&mut self) {
        let run_mode = self.run.pane_open;
        let current = self.terminal.group_at;
        let groups: Vec<usize> = self.terminal.dock_groups(super::Dock::Primary).collect();
        for at in groups {
            if !self.window_filtered_group(at) {
                continue;
            }
            let active = if at == current {
                self.terminal.active
            } else {
                self.terminal.groups.get(at).map_or(0, |group| group.active)
            };
            let candidate = {
                let tabs = self.terminal.group_tabs(at);
                if tabs
                    .get(active)
                    .is_some_and(|tab| tab.run.is_some() == run_mode)
                {
                    continue;
                }
                tabs.iter()
                    .enumerate()
                    .filter(|(_, tab)| tab.run.is_some() == run_mode)
                    .min_by_key(|(index, _)| index.abs_diff(active))
                    .map(|(index, _)| index)
            };
            if let Some(index) = candidate {
                if at == current {
                    self.terminal.active = index;
                } else if let Some(group) = self.terminal.groups.get_mut(at) {
                    group.active = index;
                }
            }
        }
    }

    /// 关闭当前项目里的全部运行会话（运行窗口「更多」-「清空全部」）。
    pub(in crate::app) fn close_all_run_sessions(&mut self) {
        let ids: Vec<u16> = self
            .terminal
            .tabs
            .iter()
            .filter(|tab| tab.run.is_some())
            .flat_map(|tab| tab.panes().map(|pane| pane.id).collect::<Vec<_>>())
            .collect();
        for id in ids {
            self.confirmed_terminal_close(id, true);
        }
        self.fix_window_active_tabs();
        self.request_redraw();
    }

    /// 切回终端工具窗口时选中一个普通 shell 标签；没有时返回 `false`，由调用方新建。
    pub(in crate::app) fn activate_terminal_window_tab(&mut self) -> bool {
        self.run.pane_open = false;
        let current = self.terminal.group_at;
        let groups: Vec<usize> = self.terminal.dock_groups(super::Dock::Primary).collect();
        let mut found = None;
        for at in groups
            .iter()
            .copied()
            .filter(|&at| at == current)
            .chain(groups.iter().copied().filter(|&at| at != current))
        {
            let index = self
                .terminal
                .group_tabs(at)
                .iter()
                .enumerate()
                .find(|(_, tab)| tab.run.is_none())
                .map(|(index, _)| index);
            if let Some(index) = index {
                found = Some((at, index));
                break;
            }
        }
        let Some((at, index)) = found else {
            return false;
        };
        if at != self.terminal.group_at {
            self.focus_terminal_group(at);
        } else {
            self.focus_terminal_dock(super::Dock::Primary);
        }
        if index < self.terminal.tabs.len() {
            self.terminal.active = index;
            self.terminal.tabs[index].mark_seen();
        }
        self.note_active_terminal_tab();
        self.terminal_activated();
        true
    }

    /// 活动栏的运行按钮：底部已显示时再点一次收起；在编辑区
    /// 页签里时跳到该页签；上次从页签收起时恢复成页签；收着时拉到底部。收起只隐藏界面，
    /// 不结束任何运行进程。
    pub(in crate::app) fn toggle_run_pane(&mut self) {
        // 运行工具窗口已经作为编辑区页签打开：切到那个页签。
        if let Some(document) = self.run_pane_tab_document() {
            self.run.pane_open = false;
            self.run.last_tabbed = true;
            self.focus_editor_terminal_document(document);
            self.start_terminal();
            self.relayout();
            self.remember_session();
            self.request_redraw();
            return;
        }
        // 上次从页签收起：再点活动栏按钮回到页签。
        if self.run.last_tabbed && !self.run_pane_shown() {
            self.move_run_pane_to_tab();
            self.start_terminal();
            return;
        }
        // 已经在底栏显示：再点一次收起底部面板。
        // 只隐藏面板，运行会话和进程都留在后台；再次点击活动栏按钮会重新展开。
        if self.run_pane_shown() {
            self.collapse_terminal_dock();
            self.remember_session();
            return;
        }
        self.run.pane_open = true;
        self.run.last_tabbed = false;
        // 优先切到最近的一条运行输出；没有时打开底部面板显示「选一个配置，点运行」。
        // 普通 shell 标签仍保留，但运行窗口打开期间不显示它，也不在这里新建 shell。
        let tab = self
            .terminal
            .dock_groups(super::Dock::Primary)
            .filter(|&at| self.terminal.editor_at(at).is_none())
            .flat_map(|at| {
                self.terminal
                    .group_tabs(at)
                    .iter()
                    .enumerate()
                    .filter(|(_, tab)| tab.run.is_some())
                    .map(move |(index, _)| (at, index))
            })
            .next_back();
        let group = self.ensure_terminal_panel_group();
        self.blur_terminal_tab();
        self.rotate_terminal_group(group);
        self.reveal_terminal_dock(super::Dock::Primary);
        self.set_terminal_open(true);
        if self.terminal.height <= 0.0 {
            self.terminal.height = super::DEFAULT_HEIGHT;
        }
        self.hide_aux_tab(super::Dock::Primary);
        self.start_terminal();
        if let Some((at, index)) = tab {
            if at != self.terminal.group_at {
                self.focus_terminal_group(at);
            } else {
                self.focus_terminal_dock(super::Dock::Primary);
            }
            if index < self.terminal.tabs.len() {
                self.terminal.active = index;
            }
            self.note_active_terminal_tab();
            self.terminal_activated();
        }
        self.fix_window_active_tabs();
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 选中第 `index` 个配置。
    pub(in crate::app) fn select_run_config(&mut self, index: usize) {
        if let Some(entry) = self.run.list.get(index) {
            self.run.selected = Some((
                entry.folder.clone(),
                entry.config.name.clone(),
                entry.config.cwd.clone(),
            ));
            self.remember_session();
            self.request_redraw();
        }
    }

    /// 记录当前活动终端标签 ID 而不改写已选配置（用于新建标签直接落焦时）。
    pub(super) fn note_active_terminal_tab(&mut self) {
        self.run.synced_tab = self
            .terminal
            .tabs
            .get(self.terminal.active)
            .map(|tab| tab.id);
    }

    /// 切换到其他终端标签时，若该标签对应一个仍存在的项目运行配置，则自动选中它。
    ///
    /// 仅在活动标签变化时同步：在同一标签下通过下拉框手动改选配置后，重新聚焦终端面板不会
    /// 覆盖选择；切到普通终端、安装/插件任务或已删除/改名的配置时保持原选择。
    pub(super) fn sync_run_config_with_active_tab(&mut self) {
        let active = self.terminal.tabs.get(self.terminal.active);
        let id = active.map(|tab| tab.id);
        if self.run.synced_tab == id {
            return;
        }
        self.run.synced_tab = id;
        let Some(run) = active.and_then(|tab| tab.run.as_ref()) else {
            return;
        };
        let cwd = run.config.cwd.as_deref();
        if run.install.is_some()
            || run.plugin.is_some()
            || run.debug
            || run.code
            || !self
                .run
                .list
                .iter()
                .any(|entry| entry.same(&run.folder, &run.config.name, cwd))
        {
            return;
        }
        let target = (
            run.folder.clone(),
            run.config.name.clone(),
            run.config.cwd.clone(),
        );
        if self.run.selected.as_ref() != Some(&target) {
            self.run.selected = Some(target);
            self.remember_session();
        }
    }

    /// 打开当前配置所属目录（没有配置时是打开的目录）的运行配置文件，不存在时先用示例新建：这是
    /// 唯一往项目里写文件的地方，由用户的操作触发。文件在后台新建（目录可能在远端主机上），建好
    /// 后打开（[`App::run_configs_created`]）。
    pub(in crate::app) fn edit_run_configs(&mut self) {
        let current = self.run.current().map(|entry| entry.folder.clone());
        if let Some(folder) = current.or_else(|| self.editor.root().map(Path::to_path_buf)) {
            self.edit_run_configs_in(folder);
        }
    }

    /// 同 [`App::edit_run_configs`]，打开目录 `folder` 的配置文件。
    pub(in crate::app) fn edit_run_configs_in(&mut self, folder: PathBuf) {
        self.load_run_configs_then(Some(folder), |_| {});
    }

    /// 后台为目录 `folder` 新建配置文件的结果 `result`（是否新建）：打开文件，新建的文件中的配置
    /// 在读好后记为已同意，失败时提示。
    fn run_configs_created(&mut self, folder: PathBuf, result: std::io::Result<bool>) {
        match result {
            Ok(created) => {
                self.open_path(&run_configs_path(&folder));
                // 刚生成的命令来自 Forge，文件也已打开在用户面前。
                if created {
                    let trust = move |app: &mut App| app.trust_run_configs(&folder);
                    self.run.after.push(Box::new(trust));
                }
            }
            Err(error) => {
                self.notify(
                    NoticeKind::Error,
                    t!("terminal-run-create-failed", error = error.to_string()),
                );
            }
        }
    }

    /// 保存了文档 `id`：是某个目录的运行配置文件时重新读取，并视为用户已经看过其中的命令，运行时
    /// 不再询问。
    pub(in crate::app) fn run_file_saved(&mut self, id: winc_editor::DocumentId) {
        let doc = self.editor.document(id).and_then(|doc| doc.path.as_ref());
        let folder = (self.run_folders().into_iter())
            .find(|folder| doc.is_some_and(|doc| *doc == run_configs_path(folder)));
        if let Some(folder) = folder {
            self.reload_run_configs_then(move |app| app.trust_run_configs(&folder));
        }
    }

    /// 记下目录 `folder` 的配置文件中所有配置的内容，运行时不再询问。
    fn trust_run_configs(&mut self, folder: &Path) {
        let trusted: Vec<(PathBuf, String)> = (self.run.list.iter())
            .filter(|entry| entry.folder == folder)
            .map(|entry| (trust_key(folder, &entry.config), entry.config.approval()))
            .collect();
        self.update_state(move |state| {
            for (key, approval) in &trusted {
                state.approve_command_only(key, approval);
            }
        });
    }

    /// 配置 `entry` 的程序是否正在运行。
    pub(in crate::app) fn config_running(&self, entry: &RunEntry) -> bool {
        self.running_config(entry).is_some()
    }

    pub(in crate::app) fn discard_lsp_installs(&mut self) {
        self.terminal
            .run_queue
            .retain(|start| start.entry.install.is_none());
    }

    /// 编号是 `id` 的运行配置标签的程序退出了：不在眼前时用标签上的小点提醒，失败时再提示一声。
    pub(super) fn run_tab_exited(&mut self, id: u16, code: i32, signal: Option<u8>) {
        self.debug_build_exited(id, code);
        let instance = self.terminal.by_id(id).map(|tab| tab.instance);
        self.code_terminal_exited(id, instance, Some(code), signal);
        if self.code_owns_terminal(id, instance) {
            return;
        }
        let ran = (code == 0)
            .then(|| self.terminal.by_id(id).filter(|tab| !tab.stopped))
            .flatten()
            .and_then(|tab| tab.run.as_ref())
            .and_then(|run| Some((run.plugin.as_deref()?.id.clone(), run.folder.clone())));
        if let Some((command, folder)) = ran {
            self.plugin_command_installed(&command, Some(folder));
        }
        let lsp = self.lsp_enabled();
        let t = &mut self.terminal;
        let seen = t.group_shown(t.group_at) && t.index_of(id) == Some(t.active);
        let Some(tab) = t.by_id(id).filter(|tab| !tab.stopped) else {
            return;
        };
        let Some(run) = &tab.run else { return };
        if !seen {
            tab.unseen = Some(code != 0);
        }
        if let Some(server) = run.install.clone() {
            if !lsp {
                return;
            }
            if code == 0 {
                let dir = run.folder.clone();
                self.recheck_lsp_install(server, dir);
                return;
            }
        } else if seen {
            return;
        }
        let name = tab.name.clone();
        if code != 0 {
            self.notify(
                NoticeKind::Error,
                t!("terminal-run-failed", name = name.as_str(), code = code),
            );
        }
    }

    /// 底部停靠的运行工具窗口是否正在显示；命中「作为页签显示」时由这里转到页签。
    pub(crate) fn run_window_docked(&self) -> bool {
        self.run_pane_shown()
    }

    /// 把运行工具窗口移进编辑区成为「运行」页签。
    ///
    /// 移动的是整个运行工具窗口（全部运行会话），普通终端会话仍留在底部面板里；底部面板随之
    /// 收起，页签里显示与底部相同的运行标题栏、会话标签、动作条和输出。
    pub(in crate::app) fn move_run_pane_to_tab(&mut self) {
        if let Some(document) = self.run_pane_tab_document() {
            self.run.pane_open = false;
            self.focus_editor_terminal_document(document);
            self.relayout();
            self.remember_session();
            self.request_redraw();
            return;
        }
        self.finish_terminal_rename(true);
        let mut run_tabs: Vec<TermTab> = Vec::new();
        let mut chosen_active: Option<u16> = None;
        let mut fallback_active: Option<u16> = None;
        for at in 0..self.terminal.group_count() {
            if self.terminal.editor_at(at).is_some() {
                continue;
            }
            let was_current = at == self.terminal.group_at;
            let (removed, active_id) = self.with_terminal_group(at, |app| {
                if app.terminal.tabs.iter().all(|tab| tab.run.is_none()) {
                    return (Vec::new(), None);
                }
                app.blur_terminal_tab();
                let t = &mut app.terminal;
                let active = t.active;
                let active_id = t
                    .tabs
                    .get(active)
                    .filter(|tab| tab.run.is_some())
                    .map(|tab| tab.id);
                let mut kept = Vec::with_capacity(t.tabs.len());
                let mut removed = Vec::new();
                let mut kept_active = None;
                let mut last_kept_before = None;
                for (i, tab) in std::mem::take(&mut t.tabs).into_iter().enumerate() {
                    if tab.run.is_some() {
                        removed.push(tab);
                    } else {
                        let index = kept.len();
                        if i == active {
                            kept_active = Some(index);
                        }
                        if i < active {
                            last_kept_before = Some(index);
                        }
                        kept.push(tab);
                    }
                }
                t.tabs = kept;
                t.active = kept_active
                    .or(last_kept_before)
                    .unwrap_or(0)
                    .min(t.tabs.len().saturating_sub(1));
                (removed, active_id)
            });
            if let Some(id) = active_id {
                if was_current {
                    chosen_active = Some(id);
                } else if fallback_active.is_none() {
                    fallback_active = Some(id);
                }
            }
            run_tabs.extend(removed);
        }
        // 运行窗口不再停在底部：收起底部面板，普通终端标签留在后台。
        self.run.pane_open = false;
        if self.terminal.primary.open {
            self.set_terminal_open(false);
        }
        self.tidy_terminal_groups();
        self.fix_window_active_tabs();
        let active = chosen_active
            .or(fallback_active)
            .and_then(|id| run_tabs.iter().position(|tab| tab.id == id))
            .unwrap_or(run_tabs.len().saturating_sub(1));
        self.make_room_for_editor();
        let index = self.editor.new_run_pane(&t!("run-pane-title"));
        let document = self.editor.documents[index].id;
        if self.terminal.groups.is_empty() {
            self.terminal.groups.push(TermGroup::empty(1.0));
        }
        self.terminal.groups.push(TermGroup {
            tabs: run_tabs,
            active,
            editor: Some(document),
            shown: true,
            ..TermGroup::empty(1.0)
        });
        self.run.last_tabbed = true;
        self.activate_editor_terminal();
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 把运行工具窗口页签里的全部运行会话移出该栏；保留会话对象本身。调用前要把栏的
    /// `editor` 清掉（或随后交给 [`Self::detach_terminal_editor_document`]）。
    fn release_run_pane_group(&mut self, document: DocumentId) -> Vec<TermTab> {
        let Some(from) = self.editor_terminal_group(document) else {
            return Vec::new();
        };
        let tabs = self.with_terminal_group(from, |app| {
            app.blur_terminal_tab();
            std::mem::take(&mut app.terminal.tabs)
        });
        self.terminal.groups[from].editor = None;
        self.terminal.groups[from].shown = false;
        tabs
    }

    /// 把运行工具窗口收起时保留的运行会话放进底部面板后台（运行窗口保持隐藏）。
    fn park_hidden_run_tabs(&mut self, tabs: Vec<TermTab>) {
        self.run.pane_open = false;
        if tabs.is_empty() {
            return;
        }
        let group = self.ensure_terminal_panel_group();
        self.blur_terminal_tab();
        for tab in tabs {
            self.terminal.place_tab(group, tab, None);
        }
        self.fix_window_active_tabs();
    }

    /// 把运行工具窗口从编辑区页签放回底部面板。
    pub(in crate::app) fn dock_run_pane_from_tab(&mut self) {
        let Some(document) = self.run_pane_tab_document() else {
            return;
        };
        self.finish_terminal_rename(true);
        let active_id = self.with_terminal_group(
            self.editor_terminal_group(document)
                .unwrap_or(self.terminal.group_at),
            |app| app.terminal.tabs.get(app.terminal.active).map(|tab| tab.id),
        );
        let tabs = self.release_run_pane_group(document);
        self.detach_terminal_editor_document(document);
        self.tidy_terminal_groups();
        self.run.pane_open = true;
        self.run.last_tabbed = false;
        let target = self.ensure_terminal_panel_group();
        self.blur_terminal_tab();
        for tab in tabs {
            self.terminal.place_tab(target, tab, None);
        }
        self.rotate_terminal_group(target);
        self.fix_window_active_tabs();
        if let Some(id) = active_id {
            if let Some(index) = self.terminal.tabs.iter().position(|tab| tab.id == id) {
                self.terminal.active = index;
            }
        }
        self.reveal_terminal_dock(super::Dock::Primary);
        self.set_terminal_open(true);
        if self.terminal.height <= 0.0 {
            self.terminal.height = super::DEFAULT_HEIGHT;
        }
        self.hide_aux_tab(super::Dock::Primary);
        self.start_terminal();
        self.focus_terminal_dock(super::Dock::Primary);
        self.note_active_terminal_tab();
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 运行页签标题栏的「收起」：隐藏运行工具窗口页签，会话留在后台继续运行。
    /// `last_tabbed` 保持为真，之后点活动栏的运行按钮会回到页签。
    pub(in crate::app) fn hide_run_pane_tab(&mut self) {
        let Some(document) = self.run_pane_tab_document() else {
            return;
        };
        let tabs = self.release_run_pane_group(document);
        self.detach_terminal_editor_document(document);
        self.park_hidden_run_tabs(tabs);
        self.tidy_terminal_groups();
        if self.focus == Focus::Terminal {
            self.set_focus(Focus::Editor);
        }
        self.terminal_activated();
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 关闭已被新终端换下的旧终端 `replaced`。
    pub(super) fn retire_run_tabs(&mut self, replaced: Vec<u16>) {
        for old in replaced {
            if let Some(client) = &self.terminal.client {
                client.send(&ToHelper::Close { tab: old });
            }
            self.forget_terminal_tab(old);
        }
    }
}

#[cfg(test)]
impl super::TerminalPanel {
    /// 测试用：返回等待启动的运行配置列表。
    pub(crate) fn queued_run_configs(&self) -> Vec<&winc_config::RunConfig> {
        self.run_queue
            .iter()
            .map(|start| &start.entry.config)
            .collect()
    }
}

mod code_plugin;
mod debug;
mod remote;
mod script;

#[cfg(test)]
mod tests;
