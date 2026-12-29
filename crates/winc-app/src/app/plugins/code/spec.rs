//! 代码插件主进程的声明：权限检查、启动所需的信息、页面和触发目标。

use std::path::PathBuf;

use winc_config::Json;
use winc_config::plugin::{
    ButtonIcon, CompletionSpec, FormattingSpec, KeybindingTarget, MainProcess, Permission,
    Platform, Plugin, glob_matches, permits_direct,
};

use winc_editor::Document;

use super::*;
use crate::app::plugins::file_pages::names_ignore_case;

/// 启动主进程所需的信息，变化时进程重新启动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct CodeLaunch {
    /// 插件所在的目录，也是进程的工作目录。
    pub(in crate::app) folder: PathBuf,
    /// 命令行拆分后的各词，其中的 `${plugin:dir}` 尚未代入。
    pub(in crate::app) words: Vec<String>,
    /// 安装指纹，同版本覆盖更新时触发进程重启。
    pub(in crate::app) stamp: u64,
}

/// 插件声明的一个页面。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct CodePage {
    /// 插件内的页面标识。
    pub(in crate::app) id: String,
    /// 按当前界面语言解析的标题。
    pub(in crate::app) title: String,
    /// 由这个页面打开的文件的文件名模式，为空时页面不打开文件。
    pub(in crate::app) opens: Vec<String>,
    /// 源文档预览的匹配条件。
    pub(in crate::app) preview: Option<winc_config::plugin::Preview>,
    /// 是否显示在侧栏中。
    pub(in crate::app) sidebar: bool,
    /// 是否作为收缩栏显示在文件视图底部。
    pub(in crate::app) section: bool,
    /// 是否显示在编辑区右边的面板中。
    pub(in crate::app) panel: bool,
    /// 是否作为标签显示在终端所在的停靠栏中。
    pub(in crate::app) dock: bool,
    /// 侧栏视图切换中的图标，没有或无法读取时为 `None`。
    pub(in crate::app::plugins) icon: Option<PageIcon>,
}

/// 侧栏页面在视图切换中的图标。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app::plugins) enum PageIcon {
    /// Winc 内置的线条图标。
    Line(crate::icons::Icon),
    /// 插件目录中的 SVG 图标。
    Svg(crate::app::plugins::interface::Icon),
}

/// 本窗口中可以使用的代码插件。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct CodePlugin {
    /// 插件的显示名称。
    pub(in crate::app) name: Arc<str>,
    /// 当前已批准的权限，供后台请求核对。
    pub(in crate::app::plugins) grants: Arc<[Permission]>,
    /// 主进程的启动信息。
    pub(in crate::app) launch: CodeLaunch,
    /// 插件声明的页面。
    pub(in crate::app) pages: Vec<CodePage>,
    /// 非机密设置的当前值，键为设置标识。
    pub(in crate::app) settings: Json,
    /// 清单声明的机密设置的标识。
    pub(super) secrets: Vec<String>,
    /// 主进程跟踪的文本文档的语言标识，`*` 表示所有语言。主进程格式化的语言不在其中，也被跟踪。
    pub(in crate::app) documents: Vec<String>,
    /// 限定所跟踪文档的文件名模式，为空时不限。`documents` 为空时只按文件名跟踪。
    pub(super) patterns: Vec<String>,
    /// 主进程参与补全列表的声明。
    pub(in crate::app) completion: Option<CompletionSpec>,
    /// 主进程格式化文档的声明。
    pub(in crate::app::plugins) formatting: Option<FormattingSpec>,
    /// Winc 新建工作树后是否启动主进程来通知它。
    pub(super) worktrees: bool,
    /// 同一插件在其他窗口发来消息时是否启动主进程来接收。
    pub(super) messages: bool,
}

impl CodePlugin {
    /// 主进程是否声明了跟踪的文档。
    pub(super) fn follows_any(&self) -> bool {
        !self.documents.is_empty() || !self.patterns.is_empty() || self.formatting.is_some()
    }

    /// 主进程是否跟踪语言为 `language`、路径为 `path` 的文本文档。声明了文件名模式时，没有路径的
    /// 文档不符合。
    pub(in crate::app) fn follows(&self, language: &str, path: Option<&Path>) -> bool {
        if self.formats(language) {
            return true;
        }
        let spoken = match self.documents.as_slice() {
            [] => !self.patterns.is_empty(),
            listed => listed.iter().any(|each| each == "*" || each == language),
        };
        spoken && (self.patterns.is_empty() || path.is_some_and(|path| self.names(path)))
    }

    /// 主进程是否跟踪文本文档 `doc`。
    pub(super) fn follows_document(&self, doc: &Document) -> bool {
        self.follows(doc.highlighter.language().id, doc.path.as_deref())
    }

    /// 路径 `path` 的文件名是否符合声明的某个模式。
    fn names(&self, path: &Path) -> bool {
        let Some(name) = winc_editor::file_name(path) else {
            return false;
        };
        let ignore_case = names_ignore_case(path);
        (self.patterns.iter()).any(|pattern| glob_matches(pattern, &name, ignore_case))
    }

    /// 返回主进程对语言为 `language` 的文本文档参与补全的声明，进程须同时跟踪这些文档。
    pub(in crate::app) fn completes(&self, language: &str) -> Option<&CompletionSpec> {
        (self.completion.as_ref()).filter(|spec| {
            spec.languages
                .iter()
                .any(|each| each == "*" || each == language)
        })
    }

    /// 主进程是否格式化语言为 `language` 的文本文档。这些文档总由进程跟踪。
    pub(super) fn formats(&self, language: &str) -> bool {
        (self.formatting.as_ref()).is_some_and(|spec| {
            spec.languages
                .iter()
                .any(|each| each == "*" || each == language)
        })
    }
}

/// 主进程不能使用的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Blocked {
    /// 用户批准的权限没有覆盖启动的程序。
    Permission,
    /// 主进程不支持本机的系统。
    Platform,
}

/// 按用户批准的权限 `grants` 检查插件 `plugin` 的主进程 `main`，可以使用时返回启动信息。
///
/// `saved` 是保存的设置值。进程总在本机运行，不随项目所在的主机改变。`main` 声明的各个系统都要
/// 被权限覆盖，与命令相同。
pub(in crate::app) fn resolve(
    installed: &InstalledPlugin,
    plugin: &Plugin,
    main: &MainProcess,
    (grants, saved): (&[Permission], Option<&BTreeMap<String, Json>>),
    name: &Arc<str>,
) -> Result<CodePlugin, Blocked> {
    if !main.platforms.contains(Platform::LOCAL) {
        return Err(Blocked::Platform);
    }
    let words = winc_config::split_tool_command(&main.command, None).unwrap_or_default();
    let covered = main.platforms.iter().all(|platform| {
        let command = main
            .commands
            .iter()
            .find(|(p, _)| *p == platform)
            .map_or(&main.command, |(_, line)| line);
        let line = winc_config::split_tool_command(command, None).unwrap_or_default();
        line.split_first().is_some_and(|(program, args)| {
            permits_direct(grants, program, args, platform == Platform::Windows)
        })
    });
    if !covered || !grants.contains(&main.activation_permission(&plugin.pages)) {
        return Err(Blocked::Permission);
    }
    let settings = (plugin.settings.iter())
        .filter(|setting| !setting.is_secret())
        .map(|setting| (setting.key.clone(), setting.value(saved).clone()));
    Ok(CodePlugin {
        name: Arc::clone(name),
        grants: grants.into(),
        launch: CodeLaunch {
            folder: installed.folder.clone(),
            words,
            stamp: installed.install_stamp,
        },
        pages: (plugin.pages.iter().enumerate())
            .map(|(row, page)| CodePage {
                id: page.id.clone(),
                title: page.title.clone(),
                opens: page.opens.clone(),
                preview: page.preview.clone(),
                sidebar: page.sidebar,
                section: page.section,
                panel: page.panel,
                dock: page.dock,
                icon: page_icon(installed, row, page.icon.as_ref()),
            })
            .collect(),
        settings: Json::object(settings),
        secrets: (plugin.settings.iter())
            .filter(|setting| setting.is_secret())
            .map(|setting| setting.key.clone())
            .collect(),
        documents: main.documents.clone(),
        patterns: main.document_patterns.clone(),
        completion: main.completion.clone(),
        formatting: main.formatting.clone(),
        worktrees: main.worktrees,
        messages: main.messages,
    })
}

/// 清单中第 `row` 个页面的图标 `icon`：内置图标直接使用，SVG 图标取读取插件时读入的结果。
fn page_icon(
    installed: &InstalledPlugin,
    row: usize,
    icon: Option<&ButtonIcon>,
) -> Option<PageIcon> {
    match icon? {
        ButtonIcon::Builtin(name) => interface::builtin_icon(name).map(PageIcon::Line),
        ButtonIcon::File(_) => (installed.assets.page_icons.get(row).cloned())
            .flatten()
            .map(PageIcon::Svg),
    }
}

/// 清单中指向代码插件的页面或主进程动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum CodeTarget {
    /// 打开插件的页面。
    Page {
        /// 插件标识。
        plugin: String,
        /// 插件内的页面标识。
        page: String,
    },
    /// 把动作交给主进程。
    Main {
        /// 插件标识。
        plugin: String,
        /// 动作标识。
        action: String,
    },
}

impl CodeTarget {
    /// 返回清单目标 `target` 指向的页面或动作，目标不是这两种时为 `None`。
    pub(in crate::app) fn of(target: &KeybindingTarget) -> Option<Self> {
        let split = |id: &str, prefix: &str| {
            let (plugin, local) = id.strip_prefix(prefix)?.rsplit_once('.')?;
            Some((plugin.to_owned(), local.to_owned()))
        };
        match target {
            KeybindingTarget::Page(id) => {
                let (plugin, page) = split(id, "page:")?;
                Some(Self::Page { plugin, page })
            }
            KeybindingTarget::Main(id) => {
                let (plugin, action) = split(id, "main:")?;
                Some(Self::Main { plugin, action })
            }
            _ => None,
        }
    }

    /// 目标所属插件的标识。
    pub(in crate::app) fn plugin(&self) -> &str {
        match self {
            Self::Page { plugin, .. } | Self::Main { plugin, .. } => plugin,
        }
    }
}

impl Contributions {
    /// 目标 `target` 指向的主进程已可使用，页面已声明。
    pub(in crate::app) fn code_usable(&self, target: &CodeTarget) -> bool {
        let Some(code) = self.code.get(target.plugin()) else {
            return false;
        };
        match target {
            CodeTarget::Page { page, .. } => code.pages.iter().any(|each| each.id == *page),
            CodeTarget::Main { .. } => true,
        }
    }

    /// 返回插件 `plugin`（安装列表中的序号）的第 `row` 个键绑定在 `code_keys` 中的序号。
    pub(in crate::app) fn code_key(&self, plugin: usize, row: usize) -> Option<usize> {
        (self.code_keys.iter()).position(|&(at, binding, _)| (at, binding) == (plugin, row))
    }

    /// 返回目标 `target` 的名称：页面的标题或动作的标识，目标不可用时为空。
    pub(in crate::app) fn code_title<'a>(&'a self, target: &'a CodeTarget) -> &'a str {
        let Some(code) = self.code.get(target.plugin()) else {
            return "";
        };
        match target {
            CodeTarget::Page { page, .. } => (code.pages.iter())
                .find(|each| each.id == *page)
                .map_or("", |each| each.title.as_str()),
            CodeTarget::Main { action, .. } => action,
        }
    }

    /// 依次返回各插件声明的页面：插件标识、插件和页面。
    pub(in crate::app) fn code_pages(
        &self,
    ) -> impl Iterator<Item = (&str, &CodePlugin, &CodePage)> {
        (self.code.iter())
            .flat_map(|(id, code)| (code.pages.iter()).map(move |page| (id.as_str(), code, page)))
    }
}
