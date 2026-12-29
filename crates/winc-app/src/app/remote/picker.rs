//! 连接远端主机的选择面板：先选主机，连接后浏览其上的目录并打开。
//!
//! 两个阶段都显示在快速打开的卡片里（`Picker::remote`）：
//!
//! - **主机**：最近打开过的远端目录、已连接的主机、`ssh` 配置中的主机；输入可以筛选，也可以
//!   直接写 `用户@主机` 或 `主机:目录`。选中最近的目录直接打开，选中主机则连接后进入下一阶段；
//!   `⇥` 在连接对话框中修改选中主机的地址和端口。最近的目录、只来自最近目录的主机可以用行尾
//!   的「✕」移除；配置中的主机在最后一行「编辑 SSH 配置文件」打开的文件里修改。
//! - **目录**：列出当前目录的子目录和项目文件，第一行是「打开此目录」。输入框显示当前目录的
//!   路径，其后的文字用来筛选；输入 `/` 进入匹配的目录，也可以改写路径，或写绝对路径、`~/…`、
//!   `../`。删去路径末尾的 `/` 即回到上级并按原目录名筛选。`⇥` 进入选中的目录，输入为空时 `⌫`
//!   回到上级，`↩` 执行选中的一行，按住 `⌘`（其他系统是 `Ctrl`）的 `↩` 直接打开选中的目录。
//!
//! 目录内容在后台读取并按目录缓存，选中的子目录提前读取，进入时通常不必等待。
//!
//! 目录阶段也用来选本机的目录（[`App::browse_local_folders`]）：系统的选择面板不能选目录时
//! （没有桌面门户，或门户太旧），「打开目录」等在这里选，选定后交回原来的流程。「打开文件」和
//! 「打开项目」同样改在这里选：另外列出文件，目录只能进入。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use winc_backend::{Target, remote};
use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::{After, parse_destination};
use crate::app::animation::Card;
use crate::app::workspace::files::{Pick, PickField};
use crate::app::workspace::project::opens_on_host;
use crate::app::{App, Focus, UserEvent};
use crate::field::TextField;

/// 一个目录最多列出的文件数（个），其余的输入名字筛选后列出。
const MAX_FILE_ROWS: usize = 5_000;

/// 面板的内容。
pub(crate) struct RemoteList {
    pub(crate) stage: Stage,
    /// 当前显示的各行，由 [`App::remote_picker_refresh`] 按输入重新生成。
    pub(crate) rows: Vec<Row>,
    /// 读过的目录，按主机（本机为 `None`）和路径。
    listings: HashMap<(Option<Target>, String), Listing>,
    /// 读过的运行中容器，按所属主机（本机为 `None`）。
    containers: HashMap<Option<Target>, ContainerListing>,
    /// 选定目录以后做什么。
    purpose: Purpose,
}

/// 选定目录以后做什么。
#[derive(Debug, Clone)]
enum Purpose {
    /// 打开远端的目录或项目文件。
    Open,
    /// 把远端的目录加入项目（见 [`App::browse_remote_to_add`]）。
    Add,
    /// 选本机或远端的目录或文件，交给面板种类 `Pick` 原来的流程（见 [`App::browse_local_folders`]
    /// 与 [`App::browse_remote_to_pick`]）。
    Pick(Pick),
    /// 选主机，在其上新建终端：只有主机阶段（见 [`App::open_terminal_host_picker`]）。
    Terminal,
}

/// 选定目录的说法，决定第一行的文字和按键提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Open,
    Add,
    Select,
}

impl Purpose {
    fn verb(&self) -> Verb {
        match self {
            Purpose::Open | Purpose::Terminal => Verb::Open,
            Purpose::Add => Verb::Add,
            Purpose::Pick(Pick::AddFolder) => Verb::Add,
            Purpose::Pick(
                Pick::WorktreeFolder | Pick::Download(_) | Pick::PluginInputFolder { .. },
            ) => Verb::Select,
            Purpose::Pick(_) => Verb::Open,
        }
    }

    /// 是否选文件：目录只能进入，不能选定。
    fn picks_file(&self) -> bool {
        matches!(self, Purpose::Pick(kind) if kind.opens_file())
    }
}

/// 面板所处的阶段。
pub(crate) enum Stage {
    /// 选择主机或最近的远端目录。
    Hosts,
    /// 选择运行中的 Docker 容器：`host` 为 `None` 表示本机，为 `Some` 表示远端 `ssh` 主机。
    Containers { host: Option<Target> },
    /// 浏览主机 `target`（本机为 `None`）上的目录 `dir`（绝对路径，根目录以外不以 `/` 结尾）；
    /// `home` 是主目录。
    Browse {
        target: Option<Target>,
        home: String,
        dir: String,
    },
}

/// 一个主机上容器列表的读取状态。
enum ContainerListing {
    Loading,
    Ready(Vec<winc_backend::remote::Container>),
    Failed(String),
}

/// 一个目录的读取状态。
enum Listing {
    Loading,
    Ready(Entries),
    Failed(String),
}

/// 一个目录中可以选择的项。
struct Entries {
    /// 子目录名，已排序。
    folders: Vec<String>,
    /// 文件名，已排序：本机的全部文件，远端只有可以在远端打开的项目文件（见 [`opens_on_host`]）。
    files: Vec<String>,
}

/// 面板中的一行。
pub(crate) struct Row {
    /// 主要的文字。
    pub(crate) title: String,
    /// 其后淡色的说明。
    pub(crate) detail: String,
    pub(crate) icon: RowIcon,
    /// 行尾是否有「✕」：从最近的记录中移除这一行。
    pub(crate) removable: bool,
    /// 这一行选中时在右端提示的按键；没有特别的按键时为 `None`。
    pub(crate) hint: Option<&'static str>,
    action: RowAction,
}

/// 把目录 `dir` 写成便于阅读的样子：主目录 `home` 以内的部分以 `~` 开头；`home` 为空时原样
/// 返回。
fn shorten(dir: &str, home: &str) -> String {
    if home.is_empty() {
        return dir.to_owned();
    }
    match dir.strip_prefix(home) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') && home != "/" => format!("~{rest}"),
        _ => dir.to_owned(),
    }
}

/// 行首的图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowIcon {
    Host,
    Folder,
    /// 文件，按文件名绘制图标。
    File,
    /// 打开着的目录：「打开此目录」一行。
    Open,
    /// 「编辑 SSH 配置文件」一行。
    Config,
}

/// 选中一行后执行的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RowAction {
    /// 打开最近列表中的远端目录。
    Recent(PathBuf),
    /// 打开连接对话框，填写新主机。
    NewHost,
    /// 列出运行中的 Docker 容器（`None` 为本机，`Some` 为远端 `ssh` 主机）。
    Containers(Option<Target>),
    /// 在编辑器中打开用户的 `ssh` 配置文件。
    Config,
    /// 连接主机，再浏览其上的目录。
    Host(Target),
    /// 连接主机并直接打开输入中给出的目录。
    Destination(Target, String),
    /// 选定正在浏览的目录（打开、加入项目或交回原来的流程，见 [`Purpose`]）。
    Here,
    /// 进入名为该值的子目录。
    Enter(String),
    /// 打开名为该值的文件。
    File(String),
    /// 回到上级目录。
    Up,
    /// 改用系统面板选本机的目录打开。
    Local,
}

/// 后台读好的目录：主机（本机为 `None`）、路径，以及其中可以选择的项或失败的原因。
type Listed = (Option<Target>, String, Result<Entries, String>);

/// 后台读好的容器列表：所属主机（本机为 `None`），以及容器列表或失败的原因。
type ListedContainers = (Option<Target>, std::io::Result<Vec<remote::Container>>);

/// 后台读取目录与容器列表的结果，由 [`App::poll_remote_listings`] 取走。
#[derive(Default)]
pub(crate) struct Listings {
    folders: Arc<Mutex<Vec<Listed>>>,
    containers: Arc<Mutex<Vec<ListedContainers>>>,
}

/// 返回目录 `dir` 中名为 `name` 的子目录的路径。
fn child(dir: &str, name: &str) -> String {
    match dir {
        "/" => format!("/{name}"),
        _ => format!("{dir}/{name}"),
    }
}

/// 在输入框中显示目录 `dir` 及其后的筛选文字，主目录 `home` 之下写成 `~/…`（见 [`shorten`]）。
/// 光标停在末尾，继续键入即可筛选。
fn show_folder_input(input: &mut TextField, (home, dir): (&str, &str), filter: &str) {
    input.set_text(&child(&shorten(dir, home), filter));
    input.move_to_edge(true, false);
}

/// 把输入开头的 `~`（单独一个或 `~/…`）换成主目录 `home`；其余输入原样返回。
fn expand_home(typed: &str, home: &str) -> String {
    match typed.strip_prefix('~') {
        Some("") if !home.is_empty() => home.to_owned(),
        Some(rest) if !home.is_empty() && rest.starts_with('/') => {
            format!("{}{rest}", home.trim_end_matches('/'))
        }
        _ => typed.to_owned(),
    }
}

/// 把 Windows 主机上的输入 `typed` 换成以 `/` 分隔的写法：绝对路径（`D:\work`、`D:/work`）换成
/// `/D:/work`，保留末尾的分隔符，其他输入中的 `\` 换成 `/`。
fn windows_input(typed: &str) -> String {
    let path = winc_backend::host_path::from_windows_text(typed);
    match path.and_then(|path| String::from_utf8(path).ok()) {
        Some(path) if typed.ends_with(['/', '\\']) => path + "/",
        Some(path) => path,
        // 以 `\` 开头的是还没有输完的网络共享，换成 `/` 会立即进入根目录。
        None if typed.starts_with('\\') => typed.to_owned(),
        None => typed.replace('\\', "/"),
    }
}

/// 返回目录 `dir` 的上级目录；根目录的上级是它自己。
fn parent(dir: &str) -> String {
    match dir.rsplit_once('/') {
        Some(("", _)) | None => "/".to_owned(),
        Some((up, _)) => up.to_owned(),
    }
}

/// 从目录 `dir` 出发按 `path` 走到的目录：`/` 开头是绝对路径，`~` 开头相对于主目录 `home`，
/// 其余相对于 `dir`；`.` 忽略，`..` 回到上级。
fn walk(dir: &str, home: &str, path: &str) -> String {
    let (mut at, rest) = if path.starts_with('/') {
        ("/".to_owned(), path)
    } else if let Some(rest) = path.strip_prefix('~') {
        (home.to_owned(), rest)
    } else {
        (dir.to_owned(), path)
    };
    for segment in rest.split('/') {
        match segment {
            "" | "." => {}
            ".." => at = parent(&at),
            name => at = child(&at, name),
        }
    }
    at
}

/// 按输入 `typed` 筛选子目录 `names`：不区分大小写，以它开头的排在包含它的前面，各自保持原来
/// 的顺序。以 `.` 开头的目录只在输入也以 `.` 开头时列出。
fn matching<'a>(names: &'a [String], typed: &str) -> Vec<&'a str> {
    let needle = typed.to_lowercase();
    let hidden = typed.starts_with('.');
    let visible = names.iter().filter(|name| hidden || !name.starts_with('.'));
    let (mut leading, mut containing) = (Vec::new(), Vec::new());
    for name in visible {
        let lower = name.to_lowercase();
        if lower.starts_with(&needle) {
            leading.push(name.as_str());
        } else if lower.contains(&needle) {
            containing.push(name.as_str());
        }
    }
    leading.extend(containing);
    leading
}

/// 读取主机 `target`（本机为 `None`）上目录 `dir` 中的子目录和文件（见 [`Entries`]），各自按
/// 文件树的顺序排列（在后台线程上调用）。
///
/// 指向目录或文件的符号链接也列出。名字不是有效 UTF-8 的项无法在输入框中表示，不列出。
fn entries(target: Option<&Target>, dir: &str) -> Result<Entries, String> {
    let path = located(target, dir);
    let listed = winc_backend::fs::read_dir(&path).map_err(|e| e.to_string())?;
    let listed: Vec<_> = listed.flatten().collect();
    // 各个符号链接指向的内容一次查完：远端的目录只需一次往返。
    let links: Vec<PathBuf> = (listed.iter())
        .filter(|entry| entry.kind.is_symlink())
        .map(|entry| entry.path())
        .collect();
    let mut targets = winc_backend::fs::metadata_many(&links).into_iter();
    let mut found = Entries {
        folders: Vec::new(),
        files: Vec::new(),
    };
    for entry in listed {
        let kind = match entry.kind.is_symlink() {
            true => targets.next().and_then(Result::ok).map(|meta| meta.kind),
            false => Some(entry.kind),
        };
        let names = match kind {
            Some(kind) if kind.is_dir() => &mut found.folders,
            Some(kind) if kind.is_file() => &mut found.files,
            _ => continue,
        };
        // 远端的名字在虚拟路径中可能经过转义，取远端主机上的原名。
        let name = match target {
            Some(_) => winc_backend::locate(&entry.path())
                .and_then(|at| String::from_utf8(at.name().to_vec()).ok()),
            None => entry.name.into_string().ok(),
        };
        if let Some(name) = name {
            names.push(name);
        }
    }
    for names in [&mut found.folders, &mut found.files] {
        names.sort_by(|a, b| winc_editor::natural_cmp(a, b));
    }
    Ok(found)
}

/// 主机 `target`（本机为 `None`）上的目录 `dir` 在本程序中的路径。
fn located(target: Option<&Target>, dir: &str) -> PathBuf {
    target.map_or_else(
        || PathBuf::from(dir),
        |target| winc_backend::virtual_path(target, dir.as_bytes()),
    )
}

impl App {
    /// 打开面板的主机阶段（命令「连接到 SSH 主机」、项目名菜单、开始页）。
    pub(in crate::app) fn open_remote_picker(&mut self) {
        super::refresh_hosts();
        self.show_remote_picker(Stage::Hosts, Purpose::Open);
    }

    /// 打开选主机的面板（命令「在 SSH 主机上新建终端」）：选定的主机连接后在其主目录新建终端。
    pub(in crate::app) fn open_terminal_host_picker(&mut self) {
        super::refresh_hosts();
        self.show_remote_picker(Stage::Hosts, Purpose::Terminal);
    }

    /// 打开面板的目录阶段（连接主机之后）：浏览 `target` 上的目录；`home` 是主目录。
    ///
    /// 从本次运行中最后浏览的目录开始，没有时从最近列表中这台主机上最近打开的目录开始，都
    /// 没有时从主目录开始（见 [`App::browse_host`]）。
    pub(in crate::app) fn open_remote_browser(&mut self, target: Target, home: String) {
        let recent = self.state.recent.iter().find_map(|folder| {
            let at = winc_backend::locate(folder).filter(|at| at.target == target)?;
            let path = String::from_utf8_lossy(&at.path).into_owned();
            // 最近列表中也有项目文件：从它所在的目录开始。
            Some(match opens_on_host(folder) {
                true => parent(&path),
                false => path,
            })
        });
        let dir = recent.unwrap_or_else(|| home.clone());
        self.browse_host(target, home, dir, Purpose::Open);
    }

    /// 打开着主机 `target` 上的目录时选文件或项目打开：从 `dir` 开始浏览，选定后交给 `kind` 的流程。
    pub(in crate::app) fn browse_remote_to_pick(
        &mut self,
        target: Target,
        dir: String,
        kind: Pick,
    ) {
        let home = self
            .remote
            .visited
            .get(&target)
            .map(|(known, _)| known.clone())
            .unwrap_or_default();
        let dir = if dir.is_empty() { "/".to_owned() } else { dir };
        self.show_remote_picker(
            Stage::Browse {
                target: Some(target),
                home,
                dir,
            },
            Purpose::Pick(kind),
        );
    }

    /// 打开着主机 `target` 上的目录时选别的目录打开：从 `dir`（通常是打开着的目录的上级）开始
    /// 浏览，本次运行中浏览过这台主机时从最后浏览的目录开始。
    pub(in crate::app) fn browse_remote_to_open(&mut self, target: Target, dir: String) {
        self.browse_host(target, String::new(), dir, Purpose::Open);
    }

    /// 打开面板的目录阶段：浏览 `target` 上的目录，从 `dir` 开始；`home` 是主目录。
    pub(in crate::app) fn browse_remote_folder(
        &mut self,
        target: Target,
        home: String,
        dir: String,
    ) {
        let target = Some(target);
        self.show_remote_picker(Stage::Browse { target, home, dir }, Purpose::Open);
    }

    /// 从主机 `target` 上的目录 `dir` 开始浏览，选中的目录加入项目；本次运行中浏览过这台主机
    /// 时从最后浏览的目录开始。
    pub(in crate::app) fn browse_remote_to_add(&mut self, target: Target, dir: String) {
        self.browse_host(target, String::new(), dir, Purpose::Add);
    }

    /// 浏览主机 `target` 上的目录：本次运行中浏览过这台主机时从最后浏览的目录开始，否则从
    /// `dir` 开始。`home` 是主目录，未知（为空）时用浏览时记下的。
    fn browse_host(&mut self, target: Target, home: String, dir: String, purpose: Purpose) {
        let (home, dir) = match self.remote.visited.get(&target) {
            Some((known, last)) => (
                if home.is_empty() { known.clone() } else { home },
                last.clone(),
            ),
            None => (home, dir),
        };
        let target = Some(target);
        self.show_remote_picker(Stage::Browse { target, home, dir }, purpose);
    }

    /// 从主机 `target` 上的目录 `dir` 开始浏览，选中的目录填入插件输入字段 `field`。
    pub(in crate::app) fn browse_remote_for_plugin_input(
        &mut self,
        target: Target,
        dir: String,
        field: usize,
    ) {
        let dir = if dir.is_empty() { "/".to_owned() } else { dir };
        let pick = Pick::PluginInputFolder {
            field: PickField::Input(field),
            dir: None,
        };
        self.show_remote_picker(
            Stage::Browse {
                target: Some(target),
                home: String::new(),
                dir,
            },
            Purpose::Pick(pick),
        );
    }

    /// 在面板中选本机的目录或文件，选定后交给面板种类 `kind` 原来的流程（`App::on_picked`），
    /// 代替不可用的系统面板。从 `kind` 指定的目录开始，没有指定时从主目录开始。
    ///
    /// 对话框（新建工作树、克隆）是模态的，会挡住面板：选目录期间先收起，面板关闭时放回，
    /// 选定的目录随后填入（见 `App::close_picker`）。
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    pub(in crate::app) fn browse_local_folders(&mut self, kind: Pick) {
        let home = (std::env::var_os("HOME")).and_then(|home| home.into_string().ok());
        let home = home.unwrap_or_default();
        let start = match &kind {
            Pick::FolderOf(dir) => dir.to_str().unwrap_or(&home),
            Pick::PluginInputFolder { dir: Some(dir), .. } => dir.to_str().unwrap_or(&home),
            _ => &home,
        };
        // 与目录阶段的写法一致：根目录以外不以 `/` 结尾。
        let dir = walk("/", &home, start);
        let target = None;
        if let Some(dialog) = self.overlays.form_dialog.take() {
            self.overlays.parked_dialog = Some(dialog);
        }
        if let Some(dialog) = self.overlays.plugin_input.take() {
            self.overlays.parked_plugin_input = Some(dialog);
        }
        self.show_remote_picker(Stage::Browse { target, home, dir }, Purpose::Pick(kind));
    }

    fn show_remote_picker(&mut self, stage: Stage, purpose: Purpose) {
        self.finish_name_input();
        self.overlays.picker.log_choices = None;
        self.overlays.picker.tab_windows = None;
        // 面板开着换阶段（从目录回到主机）：按换页过渡。
        if self.overlays.picker.open && self.overlays.picker.remote().is_some() {
            self.turn_card(Card::Picker);
        }
        // 已读过的目录留着：从目录阶段回到主机阶段再进来时不必重读。
        let listings =
            (self.overlays.picker.take_remote()).map_or_else(HashMap::new, |list| list.listings);
        let input = &mut self.overlays.picker.input;
        match &stage {
            Stage::Hosts | Stage::Containers { .. } => input.set_text(""),
            Stage::Browse { home, dir, .. } => show_folder_input(input, (home, dir), ""),
        }
        self.overlays.picker.mode = crate::app::workspace::picker::PickerMode::Remote(RemoteList {
            stage,
            rows: Vec::new(),
            listings,
            containers: HashMap::new(),
            purpose,
        });
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|doc| doc.id);
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 按当前的输入重新生成各行。
    pub(in crate::app) fn remote_picker_refresh(&mut self) {
        let typed = self.overlays.picker.input.text().to_owned();
        let crate::app::workspace::picker::PickerMode::Remote(list) =
            &mut self.overlays.picker.mode
        else {
            return;
        };
        let purpose = list.purpose.clone();
        let rows = match &mut list.stage {
            Stage::Hosts => self.host_rows(&typed, matches!(purpose, Purpose::Terminal)),
            Stage::Containers { host } => {
                let host = host.clone();
                self.fetch_container_listing(host.as_ref());
                self.container_rows(host.as_ref(), &typed)
            }
            Stage::Browse { target, home, dir } => {
                // 只解析目录前缀之后新输入的路径；替换整个输入框时则从头解析。最后一个 `/` 之前
                // 是要进入的目录，之后的用来筛选。
                let expanded = expand_home(&typed, home);
                let query = expanded
                    .strip_prefix(dir.trim_end_matches('/'))
                    .and_then(|tail| tail.strip_prefix('/'))
                    .unwrap_or(&expanded);
                let windows = (target.as_ref())
                    .and_then(remote::host)
                    .filter(|host| host.is_windows())
                    .map(|_| windows_input(query));
                let query = windows.as_deref().unwrap_or(query);
                let filter = if let Some((path, filter)) = query.rsplit_once('/') {
                    *dir = walk(dir, home, if path.is_empty() { "/" } else { path });
                    if typed != child(&shorten(dir, home), filter) {
                        let input = &mut self.overlays.picker.input;
                        show_folder_input(input, (home, dir), filter);
                    }
                    filter
                } else {
                    query
                };
                let (target, home, dir) = (target.clone(), home.clone(), dir.clone());
                if let Some(target) = &target {
                    self.remember_visited(target, &home, &dir);
                }
                self.fetch_remote_listing(target.as_ref(), &dir);
                self.folder_rows(target.as_ref(), (&home, &dir), filter, &purpose)
            }
        };
        self.overlays.picker.hits = (0..rows.len()).collect();
        if let Some(list) = self.overlays.picker.remote_mut() {
            list.rows = rows;
        }
        self.prefetch_remote_listing();
    }

    /// 主机阶段的各行：输入中明确写出的目标、最近的远端目录、已连接和已配置的主机。
    ///
    /// `terminal` 为真时是为新建终端选主机：不列出最近的目录，输入中的目录部分忽略。
    fn host_rows(&self, typed: &str, terminal: bool) -> Vec<Row> {
        let needle = typed.trim().to_lowercase();
        let fits = |text: &str| needle.is_empty() || text.to_lowercase().contains(&needle);
        let mut rows = Vec::new();
        let mut listed: Vec<String> = Vec::new();
        // 没有输入时前两行是填写新主机和连接运行中容器的入口；输入匹配容器关键字时也显示容器入口。
        if needle.is_empty() {
            rows.push(Row {
                title: t!("workspace-picker-remote-new").to_owned(),
                detail: String::new(),
                icon: RowIcon::Host,
                removable: false,
                hint: None,
                action: RowAction::NewHost,
            });
        }
        let containers_title = t!("workspace-picker-remote-containers");
        if needle.is_empty() || fits(containers_title) || fits("docker") {
            rows.push(Row {
                title: containers_title.to_owned(),
                detail: String::new(),
                icon: RowIcon::Host,
                removable: false,
                hint: None,
                action: RowAction::Containers(None),
            });
        }

        for folder in &self.state.recent {
            let Some(location) = winc_backend::locate(folder) else {
                continue;
            };
            let full = winc_backend::display(folder).unwrap_or_default();
            if fits(&full) && !terminal {
                rows.push(Row {
                    title: winc_editor::display_name(folder).into_owned(),
                    detail: full,
                    icon: RowIcon::Folder,
                    removable: true,
                    hint: None,
                    action: RowAction::Recent(folder.clone()),
                });
            }
            let host = location.target.as_str();
            if !listed.iter().any(|known| known == host) {
                listed.push(host.to_owned());
            }
        }
        // 只来自最近目录的主机可以移除；已连接的、配置里的不由这里的记录决定。
        let mut kept: Vec<String> = Vec::new();
        // 已连接的主机排在最前（不必等待连接），其后是最近用过的，再后是只出现在配置里的。
        let connected = winc_backend::remote::connected();
        for (at, target) in connected.iter().enumerate() {
            listed.retain(|known| known != target.as_str());
            listed.insert(at, target.as_str().to_owned());
            kept.push(target.as_str().to_owned());
        }
        // WSL 的发行版在配置里的主机之前。
        let distros = crate::system::wsl_distributions().iter();
        let distros = distros.filter_map(|distro| Some(Target::wsl(distro)?.as_str().to_owned()));
        for host in distros.chain(super::hosts().iter().map(|host| host.to_string())) {
            if !listed.contains(&host) {
                listed.push(host.clone());
            }
            kept.push(host);
        }
        for host in &listed {
            let Some(target) = Target::new(host) else {
                continue;
            };
            let distro = target.distro();
            let title = distro.map_or_else(
                || host.clone(),
                |distro| t!("workspace-remote-wsl-connected", distro = distro),
            );
            if !fits(host) && !fits(&title) {
                continue;
            }
            // 只标出已连接的主机；选中一行后可用的按键写在行尾，不在每一行重复说明。
            let detail = if winc_backend::remote::is_connected(&target) {
                t!("workspace-picker-remote-connected")
            } else {
                ""
            };
            rows.push(Row {
                title,
                detail: detail.to_owned(),
                icon: RowIcon::Host,
                removable: !kept.contains(host),
                hint: (target.is_ssh()).then(|| t!("workspace-picker-remote-hint-edit")),
                action: RowAction::Host(target),
            });
        }

        // 输入本身就是一个目标（`用户@主机`、`主机:目录`），且不是已列出的主机：可以直接连接。
        // 写了 `@` 或 `:` 的是明确的目标，排在最前；否则排在筛选结果之后。
        let known = |host: &str| listed.iter().any(|known| known == host);
        if let Some((target, folder)) = parse_destination(typed)
            && (!folder.is_empty() || !known(target.as_str()))
        {
            let explicit = typed.contains(['@', ':']);
            let host = if terminal {
                target.as_str()
            } else {
                typed.trim()
            };
            let title = t!("workspace-picker-remote-connect", host = host);
            let (hint, action) = match folder {
                folder if folder.is_empty() || terminal => (
                    Some(t!("workspace-picker-remote-hint-edit")),
                    RowAction::Host(target),
                ),
                folder => (None, RowAction::Destination(target, folder.to_owned())),
            };
            let row = Row {
                title,
                detail: String::new(),
                icon: RowIcon::Host,
                removable: false,
                hint,
                action,
            };
            if explicit {
                rows.insert(0, row);
            } else {
                rows.push(row);
            }
        }
        // 没有输入时最后一行通向配置文件：别名、密钥、跳板机都在那里设置。
        if needle.is_empty() {
            rows.push(Row {
                title: t!("workspace-picker-remote-config").to_owned(),
                detail: "~/.ssh/config".to_owned(),
                icon: RowIcon::Config,
                removable: false,
                hint: None,
                action: RowAction::Config,
            });
        }
        rows
    }

    /// 容器阶段的各行：列出本机或远端主机上运行中的 Docker 容器；在本机容器列表底部列出已连接
    /// 与配置中的 `ssh` 主机，便于直接查看远端宿主机上的容器。
    fn container_rows(&self, host: Option<&Target>, typed: &str) -> Vec<Row> {
        let needle = typed.trim().to_lowercase();
        let fits = |text: &str| needle.is_empty() || text.to_lowercase().contains(&needle);
        let mut rows = Vec::new();
        let key = host.cloned();
        if let Some(ContainerListing::Ready(containers)) = self
            .overlays
            .picker
            .remote()
            .and_then(|list| list.containers.get(&key))
        {
            for container in containers {
                if !fits(&container.name) && !fits(&container.image) {
                    continue;
                }
                let Some(target) = Target::docker(&container.name, host) else {
                    continue;
                };
                let detail = match (container.image.is_empty(), container.status.is_empty()) {
                    (false, false) => format!("{} · {}", container.image, container.status),
                    (false, true) => container.image.clone(),
                    (true, _) => container.status.clone(),
                };
                rows.push(Row {
                    title: container.name.clone(),
                    detail,
                    icon: RowIcon::Host,
                    removable: false,
                    hint: None,
                    action: RowAction::Host(target),
                });
            }
        }
        // 在本机容器列表中，列出已连接与 ~/.ssh/config 中的 SSH 主机，允许继续查看远端容器。
        if host.is_none() {
            let mut ssh_hosts: Vec<Target> = winc_backend::remote::connected()
                .into_iter()
                .filter(Target::is_ssh)
                .collect();
            for name in super::hosts() {
                if let Some(target) = Target::new(name).filter(Target::is_ssh)
                    && !ssh_hosts.contains(&target)
                {
                    ssh_hosts.push(target);
                }
            }
            for target in ssh_hosts {
                let title = t!(
                    "workspace-picker-remote-containers-on",
                    host = target.as_str()
                );
                if !fits(&title) && !fits(target.as_str()) {
                    continue;
                }
                rows.push(Row {
                    title,
                    detail: String::new(),
                    icon: RowIcon::Host,
                    removable: false,
                    hint: None,
                    action: RowAction::Containers(Some(target)),
                });
            }
        }
        rows
    }

    /// 记下在主机 `target` 上浏览到了目录 `dir`；主目录 `home` 为空时保留已知的。
    fn remember_visited(&mut self, target: &Target, home: &str, dir: &str) {
        let place = self.remote.visited.entry(target.clone()).or_default();
        if !home.is_empty() {
            place.0 = home.to_owned();
        }
        place.1 = dir.to_owned();
    }

    /// 目录阶段的各行：没有输入时是「打开此目录」、上级目录、各个子目录和项目文件，有输入时是
    /// 匹配的子目录和项目文件。目录尚未读好或读取失败时只有前两行，原因见
    /// [`App::remote_picker_message`]。
    ///
    /// 第一行按 `purpose` 写作「打开此目录」「添加此目录」或「选择此目录」，选目录时只有打开
    /// 远端目录才列出项目文件。打开远端目录且没有输入时，最后一行是「打开本机目录…」。
    ///
    /// 选本机的文件时没有第一行，打开文件时列出全部文件，打开项目时只列出项目文件。
    fn folder_rows(
        &self,
        target: Option<&Target>,
        (home, dir): (&str, &str),
        typed: &str,
        purpose: &Purpose,
    ) -> Vec<Row> {
        let verb = purpose.verb();
        let (here, here_hint, enter_hint) = match verb {
            Verb::Open => (
                t!("workspace-picker-remote-open-here"),
                t!("workspace-picker-remote-hint-open"),
                t!("workspace-picker-remote-hint-enter"),
            ),
            Verb::Add => (
                t!("workspace-picker-remote-add-here"),
                t!("workspace-picker-remote-hint-add"),
                t!("workspace-picker-remote-hint-enter-add"),
            ),
            Verb::Select => (
                t!("workspace-picker-remote-select-here"),
                t!("workspace-picker-remote-hint-select"),
                t!("workspace-picker-remote-hint-enter-select"),
            ),
        };
        let row = |title: &str, icon, hint, action| Row {
            title: title.to_owned(),
            detail: String::new(),
            icon,
            removable: false,
            hint,
            action,
        };
        let picks_file = purpose.picks_file();
        let mut rows = Vec::new();
        if typed.is_empty() {
            // 输入框里就是这个目录，不再重复写出。
            if !picks_file {
                rows.push(row(here, RowIcon::Open, Some(here_hint), RowAction::Here));
            }
            if dir != "/" {
                rows.push(Row {
                    detail: shorten(&parent(dir), home),
                    ..row("..", RowIcon::Folder, None, RowAction::Up)
                });
            }
        }
        let key = (target.cloned(), dir.to_owned());
        let listing = (self.overlays.picker.remote()).and_then(|list| list.listings.get(&key));
        let opening = matches!(purpose, Purpose::Open);
        if let Some(Listing::Ready(entries)) = listing {
            let folders = matching(&entries.folders, typed).into_iter();
            let enter = |name: &str| {
                let action = RowAction::Enter(name.into());
                let hint = (!picks_file).then_some(enter_hint);
                row(name, RowIcon::Folder, hint, action)
            };
            rows.extend(folders.map(enter));
            if opening || picks_file {
                let files =
                    (matching(&entries.files, typed).into_iter()).filter(|name| match purpose {
                        Purpose::Open => opens_on_host(Path::new(name)),
                        Purpose::Pick(Pick::OpenProject) => {
                            winc_config::project_kind(Path::new(name)).is_some()
                        }
                        _ => true,
                    });
                for name in files.take(MAX_FILE_ROWS) {
                    // 写出完整名字的文件排在最前：输入或粘贴路径后按 `↩` 打开的就是它。
                    let exact = picks_file && name == typed;
                    let at = if exact { 0 } else { rows.len() };
                    let action = RowAction::File(name.into());
                    rows.insert(at, row(name, RowIcon::File, Some(here_hint), action));
                }
            }
        }
        // 打开远端目录或文件时最后一行改从本机选：远端的窗口同样可以打开本机的目录或文件。
        if (opening || picks_file) && target.is_some() && typed.is_empty() {
            let title = t!("workspace-picker-remote-local");
            let icon = if picks_file {
                RowIcon::File
            } else {
                RowIcon::Folder
            };
            rows.push(row(title, icon, None, RowAction::Local));
        }
        rows
    }

    /// 列表下方（或代替列表）显示的说明：正在读取、读取失败，或没有匹配的项。
    pub(crate) fn remote_picker_message(&self) -> Option<String> {
        let list = self.overlays.picker.remote()?;
        let typed = self.overlays.picker.input.text();
        match &list.stage {
            Stage::Hosts if list.rows.is_empty() && typed.trim().is_empty() => {
                Some(t!("workspace-picker-remote-no-hosts").to_owned())
            }
            Stage::Hosts if list.rows.is_empty() => {
                Some(t!("workspace-picker-remote-invalid-host").to_owned())
            }
            Stage::Hosts => None,
            Stage::Containers { host } => match list.containers.get(host) {
                None | Some(ContainerListing::Loading) => {
                    Some(t!("workspace-picker-remote-loading").to_owned())
                }
                Some(ContainerListing::Failed(error)) => {
                    Some(t!("workspace-picker-remote-failed", error = error.as_str()))
                }
                // 容器排在 SSH 主机之前，第一行不是容器时说明没有容器。
                Some(ContainerListing::Ready(containers)) => {
                    let first = list.rows.first().map(|row| &row.action);
                    (!matches!(first, Some(RowAction::Host(_)))).then(|| {
                        if containers.is_empty() || typed.trim().is_empty() {
                            t!("workspace-picker-remote-no-containers")
                        } else {
                            t!("workspace-picker-remote-no-matching-containers")
                        }
                        .to_owned()
                    })
                }
            },
            Stage::Browse { target, dir, .. } => {
                match list.listings.get(&(target.clone(), dir.clone())) {
                    None | Some(Listing::Loading) => {
                        Some(t!("workspace-picker-remote-loading").to_owned())
                    }
                    Some(Listing::Failed(error)) => {
                        Some(t!("workspace-picker-remote-failed", error = error.as_str()))
                    }
                    Some(Listing::Ready(_)) => list.rows.is_empty().then(|| {
                        if list.purpose.picks_file() {
                            t!("workspace-picker-no-matching-folders")
                        } else {
                            t!("workspace-picker-remote-no-folders")
                        }
                        .to_owned()
                    }),
                }
            }
        }
    }

    /// 正在浏览的远端主机；主机阶段、浏览本机和面板未打开时为 `None`。显示在输入框的右端。
    pub(crate) fn remote_picker_host(&self) -> Option<&str> {
        match &self.overlays.picker.remote()?.stage {
            Stage::Browse { target, .. } => target.as_ref().map(Target::as_str),
            Stage::Containers { host } => host.as_ref().map(Target::as_str),
            Stage::Hosts => None,
        }
    }

    /// 面板是否处于浏览目录的阶段（远端主机或本机）。
    pub(crate) fn remote_picker_browsing(&self) -> bool {
        (self.overlays.picker.remote().as_ref())
            .is_some_and(|list| matches!(list.stage, Stage::Browse { .. }))
    }

    /// 面板是否处于容器选择阶段。
    pub(crate) fn remote_picker_containers(&self) -> bool {
        (self.overlays.picker.remote())
            .is_some_and(|list| matches!(list.stage, Stage::Containers { .. }))
    }

    /// 面板是否在为新建终端选主机。
    pub(crate) fn remote_picker_for_terminal(&self) -> bool {
        (self.overlays.picker.remote())
            .is_some_and(|list| matches!(list.purpose, Purpose::Terminal))
    }

    /// 执行选中的一行。按住 `⌘`（其他系统是 `Ctrl`）时直接打开选中的目录，不进入。
    pub(in crate::app) fn remote_picker_accept(&mut self) {
        let Some(list) = self.overlays.picker.remote() else {
            return;
        };
        let row = (self.overlays.picker.hits.get(self.overlays.picker.selected))
            .and_then(|&i| list.rows.get(i));
        let Some(action) = row.map(|row| row.action.clone()) else {
            return;
        };
        let directly = if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        };
        let browsing = match &list.stage {
            Stage::Browse { target, dir, .. } => Some((target.clone(), dir.clone())),
            Stage::Hosts | Stage::Containers { .. } => None,
        };
        let purpose = list.purpose.clone();
        match (action, browsing) {
            (RowAction::Recent(folder), _) => {
                self.close_picker();
                self.reopen_remote(&folder);
            }
            (RowAction::NewHost, _) => {
                self.set_dialog_after();
                self.close_picker();
                self.open_connect_dialog("", "", false);
            }
            (RowAction::Containers(host), _) => {
                self.show_remote_picker(Stage::Containers { host }, purpose);
            }
            (RowAction::Config, _) => {
                self.close_picker();
                self.open_ssh_config();
            }
            // 连接在对话框中进行：进度、需要的输入和失败的原因都在那里，成功后回到面板选目录。
            (RowAction::Host(target), _) => self.connect_from_picker(&target, true),
            (RowAction::Destination(target, folder), _) => {
                self.close_picker();
                self.remote_open(target, folder, After::Open);
            }
            (RowAction::Here, Some((target, dir))) => self.choose_folder(target, dir, purpose),
            (RowAction::Enter(name), Some((target, dir))) if directly && !purpose.picks_file() => {
                self.choose_folder(target, child(&dir, &name), purpose);
            }
            (RowAction::Enter(name), Some((_, dir))) => self.remote_picker_go(child(&dir, &name)),
            (RowAction::File(name), Some((target, dir))) => {
                self.choose_folder(target, child(&dir, &name), purpose);
            }
            (RowAction::Up, Some((_, dir))) => self.remote_picker_go(parent(&dir)),
            (RowAction::Local, _) => {
                let local = match purpose {
                    Purpose::Pick(kind) => kind,
                    _ => Pick::OpenFolder,
                };
                self.close_picker();
                self.pick(local);
            }
            (RowAction::Here | RowAction::Enter(_) | RowAction::File(_) | RowAction::Up, None) => {}
        }
    }

    /// 关闭面板，按 `purpose` 处理选定的主机 `target`（本机为 `None`）上的路径 `path`：打开、
    /// 加入项目，或交回原来的流程。
    fn choose_folder(&mut self, target: Option<Target>, path: String, purpose: Purpose) {
        self.close_picker();
        match (purpose, target) {
            (Purpose::Open, Some(target)) => self.remote_open(target, path, After::Open),
            (Purpose::Add, Some(target)) => {
                self.add_folder(&winc_backend::virtual_path(&target, path.as_bytes()));
            }
            (Purpose::Pick(kind), target) => {
                self.on_picked(kind, Some(located(target.as_ref(), &path)));
            }
            // 打开和添加只用于远端主机。
            (Purpose::Open | Purpose::Add | Purpose::Terminal, None)
            | (Purpose::Terminal, Some(_)) => {}
        }
    }

    /// 面板选定主机之后的连接成功后做什么：为新建终端选的主机是新建终端，否则是浏览目录。
    fn set_dialog_after(&mut self) {
        let terminal = (self.overlays.picker.remote())
            .is_some_and(|list| matches!(list.purpose, Purpose::Terminal));
        self.remote.dialog_after = if terminal {
            After::Terminal
        } else {
            After::Browse
        };
    }

    /// 关闭面板，在连接对话框中填上 `target`；`start` 为真时立即开始连接，否则留给用户修改。
    /// 容器和 WSL 目标直接发起连接，不经过 SSH 主机/端口输入框。
    fn connect_from_picker(&mut self, target: &Target, start: bool) {
        self.set_dialog_after();
        self.close_picker();
        if !target.is_ssh() {
            let after = self.remote.dialog_after;
            self.remote_open(target.clone(), String::new(), after);
            return;
        }
        let port = target
            .port()
            .map(|port| port.to_string())
            .unwrap_or_default();
        self.open_connect_dialog(&target.host(), &port, start);
    }

    /// 点击第 `row` 行行尾的「✕」：从最近的记录中移除这个目录；移除主机时移除其上的所有
    /// 目录。选中的位置保持不变。
    pub(in crate::app) fn forget_remote_row(&mut self, row: usize) {
        let list = self.overlays.picker.remote();
        let item = (self.overlays.picker.hits.get(row))
            .and_then(|&i| list?.rows.get(i))
            .filter(|item| item.removable);
        let folders: Vec<PathBuf> = match item.map(|item| &item.action) {
            Some(RowAction::Recent(folder)) => vec![folder.clone()],
            Some(RowAction::Host(target)) => (self.state.recent.iter())
                .filter(|folder| {
                    winc_backend::locate(folder).is_some_and(|at| at.target == *target)
                })
                .cloned()
                .collect(),
            _ => return,
        };
        // 移除主机时连同为它指定的密钥文件。
        let host = match item.map(|item| &item.action) {
            Some(RowAction::Host(target)) => Some(target.clone()),
            _ => None,
        };
        let selected = self.overlays.picker.selected;
        let removed = host.clone();
        self.update_state(move |state| {
            folders.iter().for_each(|folder| state.forget(folder));
            if let Some(host) = &removed {
                state.set_remote_key(host.as_str(), "");
            }
        });
        if let Some(host) = &host {
            winc_backend::remote::set_identity(host, None);
        }
        self.picker_refresh();
        self.overlays.picker.selected =
            selected.min(self.overlays.picker.hits.len().saturating_sub(1));
        self.relayout();
        self.request_redraw();
    }

    /// 进入目录并在输入框中显示其路径。
    fn remote_picker_go(&mut self, to: String) {
        if let crate::app::workspace::picker::PickerMode::Remote(list) =
            &mut self.overlays.picker.mode
            && let Stage::Browse { home, dir, .. } = &mut list.stage
        {
            show_folder_input(&mut self.overlays.picker.input, (home, &to), "");
            *dir = to;
        }
        self.picker_refresh();
        self.relayout();
        self.request_redraw();
    }

    /// 浏览远端目录或容器列表时按 `Esc`：回到上一阶段，返回真；主机阶段和浏览本机时返回假，
    /// 由调用方关闭面板。
    pub(in crate::app) fn remote_picker_back(&mut self) -> bool {
        let Some(list) = self.overlays.picker.remote() else {
            return false;
        };
        let purpose = list.purpose.clone();
        match &list.stage {
            Stage::Browse {
                target: Some(_), ..
            } => {
                super::refresh_hosts();
                self.show_remote_picker(Stage::Hosts, purpose);
                true
            }
            Stage::Containers { host: Some(_) } => {
                self.show_remote_picker(Stage::Containers { host: None }, purpose);
                true
            }
            Stage::Containers { host: None } => {
                super::refresh_hosts();
                self.show_remote_picker(Stage::Hosts, purpose);
                true
            }
            Stage::Hosts | Stage::Browse { target: None, .. } => false,
        }
    }

    /// 处理面板特有的按键，返回是否已处理。主机阶段 `⇥` 在连接对话框中修改选中的主机；目录
    /// 阶段 `⇥` 进入选中的目录，输入为空时 `⌫` 回到上级。
    pub(in crate::app) fn remote_picker_key(&mut self, key: &Key) -> bool {
        let Some(list) = self.overlays.picker.remote() else {
            return false;
        };
        let row = (self.overlays.picker.hits.get(self.overlays.picker.selected))
            .and_then(|&i| list.rows.get(i));
        match &list.stage {
            Stage::Hosts => {
                let edited = match (key, row.map(|row| &row.action)) {
                    (Key::Named(NamedKey::Tab), Some(RowAction::Host(target)))
                        if target.is_ssh() =>
                    {
                        target.clone()
                    }
                    _ => return false,
                };
                self.connect_from_picker(&edited, false);
                true
            }
            Stage::Containers { .. } => {
                if matches!(key, Key::Named(NamedKey::Backspace))
                    && self.overlays.picker.input.text().is_empty()
                {
                    self.remote_picker_back()
                } else {
                    false
                }
            }
            Stage::Browse { dir, .. } => {
                let dir = dir.clone();
                match key {
                    Key::Named(NamedKey::Tab) => {
                        match row.map(|row| &row.action) {
                            Some(RowAction::Enter(name)) => {
                                self.remote_picker_go(child(&dir, name))
                            }
                            Some(RowAction::Up) => self.remote_picker_go(parent(&dir)),
                            _ => {}
                        }
                        true
                    }
                    Key::Named(NamedKey::Backspace)
                        if self.overlays.picker.input.text().is_empty() =>
                    {
                        if dir != "/" {
                            self.remote_picker_go(parent(&dir));
                        }
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    /// 在后台读取本机或远端主机 `host` 上运行中的 Docker 容器；已读过或正在读取时不重复。
    fn fetch_container_listing(&mut self, host: Option<&Target>) {
        let Some(list) = self.overlays.picker.remote_mut() else {
            return;
        };
        let key = host.cloned();
        if list.containers.contains_key(&key) {
            return;
        }
        list.containers
            .insert(key.clone(), ContainerListing::Loading);
        if let Some(host) = &key {
            winc_backend::remote::set_identity(host, self.state.remote_key(host.as_str()));
        }
        let results = Arc::clone(&self.remote.listed.containers);
        let shell = self.format.formatter.shell().clone();
        self.spawn_blocking_then(UserEvent::RemoteListed, move || {
            shell.resolve();
            let options = match &key {
                Some(ssh_host) => remote::Ssh {
                    batch: true,
                    ..remote::Ssh::filling(ssh_host)
                },
                None => remote::Ssh::default(),
            };
            let listed = remote::list_containers(key.as_ref(), options);
            let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
            results.push((key, listed));
        });
    }

    /// 在后台读取 `target`（本机为 `None`）上的目录 `dir`；已读过或正在读取时不重复。
    fn fetch_remote_listing(&mut self, target: Option<&Target>, dir: &str) {
        let Some(list) = self.overlays.picker.remote_mut() else {
            return;
        };
        let key = (target.cloned(), dir.to_owned());
        if list.listings.contains_key(&key) {
            return;
        }
        list.listings.insert(key, Listing::Loading);
        let results = Arc::clone(&self.remote.listed.folders);
        let (target, dir) = (target.cloned(), dir.to_owned());
        self.spawn_blocking_then(UserEvent::RemoteListed, move || {
            let listed = entries(target.as_ref(), &dir);
            let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
            results.push((target, dir, listed));
        });
    }

    /// 提前读取选中的那个子目录：进入时通常已经读好。
    pub(in crate::app) fn prefetch_remote_listing(&mut self) {
        let Some(list) = self.overlays.picker.remote() else {
            return;
        };
        let Stage::Browse { target, dir, .. } = &list.stage else {
            return;
        };
        let row = (self.overlays.picker.hits.get(self.overlays.picker.selected))
            .and_then(|&i| list.rows.get(i));
        let next = match row.map(|row| &row.action) {
            Some(RowAction::Enter(name)) => child(dir, name),
            Some(RowAction::Up) => parent(dir),
            _ => return,
        };
        let target = target.clone();
        self.fetch_remote_listing(target.as_ref(), &next);
    }

    /// 收下后台读好的目录与容器列表；当前阶段正显示该内容时重新生成各行，选中的行保持不变。
    pub(in crate::app) fn poll_remote_listings(&mut self) {
        let listed: Vec<Listed> = {
            let mut results = self
                .remote
                .listed
                .folders
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *results)
        };
        let containers: Vec<ListedContainers> = {
            let mut results = self
                .remote
                .listed
                .containers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *results)
        };
        let Some(list) = self.overlays.picker.remote_mut() else {
            return;
        };
        let mut shown = false;
        for (target, dir, entries) in listed {
            if let Stage::Browse {
                target: at,
                dir: here,
                ..
            } = &list.stage
            {
                shown |= *at == target && *here == dir;
            }
            let listing = match entries {
                Ok(entries) => Listing::Ready(entries),
                Err(error) => Listing::Failed(error),
            };
            list.listings.insert((target, dir), listing);
        }
        for (host, found) in containers {
            if let Stage::Containers { host: at } = &list.stage {
                shown |= *at == host;
            }
            let listing = match found {
                Ok(found) => ContainerListing::Ready(found),
                Err(e) if host.is_none() && e.kind() == std::io::ErrorKind::NotFound => {
                    ContainerListing::Failed(t!("workspace-picker-remote-no-docker").to_owned())
                }
                Err(error) => ContainerListing::Failed(error.to_string()),
            };
            list.containers.insert(host, listing);
        }
        if shown {
            self.picker_refresh();
            self.relayout();
            self.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 目录阶段的输入框显示当前目录（主目录之下写成 `~/…`）：其后的文字用来筛选，进入、回到
    /// 上级、改写路径时随之更新。
    #[test]
    fn browse_input_keeps_the_folder_while_filtering_and_navigating() {
        let mut app = App::for_test(Default::default(), Default::default());
        let target = Target::new("picker-test").unwrap();
        app.show_remote_picker(Stage::Hosts, Purpose::Open);
        let list = app.overlays.picker.remote_mut().unwrap();
        for (dir, names) in [
            ("/", vec!["home"]),
            ("/home", vec!["me"]),
            ("/home/me", vec!["src"]),
            ("/home/me/src", vec![]),
        ] {
            list.listings.insert(
                (Some(target.clone()), dir.into()),
                Listing::Ready(Entries {
                    folders: names.into_iter().map(String::from).collect(),
                    files: Vec::new(),
                }),
            );
        }
        app.open_remote_browser(target, "/home/me".into());
        assert_eq!(app.overlays.picker.input.text(), "~/");
        app.edit_field(|field| field.insert("sr"));
        assert_eq!(app.overlays.picker.input.text(), "~/sr");
        let rows = &app.overlays.picker.remote().unwrap().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "src");
        assert!(app.remote_picker_message().is_none());

        let backspace = Key::Named(NamedKey::Backspace);
        assert!(!app.remote_picker_key(&backspace));
        app.remote_picker_accept();
        assert_eq!(app.overlays.picker.input.text(), "~/src/");
        // `⌫` 像普通输入框一样删字：删去末尾的 `/` 回到上级，按原目录名筛选。
        assert!(!app.remote_picker_key(&backspace));
        app.edit_field(|field| field.delete(crate::field::Unit::Char, false));
        assert_eq!(app.overlays.picker.input.text(), "~/src");
        let list = app.overlays.picker.remote().unwrap();
        assert!(matches!(&list.stage, Stage::Browse { dir, .. } if dir == "/home/me"));
        assert_eq!(list.rows.len(), 1);
        assert_eq!(list.rows[0].title, "src");

        // 整段改写成另一个路径：按新路径进入并筛选。
        app.edit_field(|field| {
            field.select_all();
            field.insert("/home/m")
        });
        assert_eq!(app.overlays.picker.input.text(), "/home/m");
        assert!(app.remote_picker_key(&Key::Named(NamedKey::Tab)));
        assert_eq!(app.overlays.picker.input.text(), "~/");
        // 删去 `~/` 的 `/`：主目录之上同样回到上级，按主目录的名字筛选。
        app.edit_field(|field| field.delete(crate::field::Unit::Char, false));
        assert_eq!(app.overlays.picker.input.text(), "/home/me");
        app.edit_field(|field| field.insert("/"));
        assert_eq!(app.overlays.picker.input.text(), "~/");
        app.edit_field(|field| field.insert("../../"));
        assert_eq!(app.overlays.picker.input.text(), "/");
        // 输入为空时 `⌫` 回到上级，根目录没有上级。
        app.overlays.picker.input.set_text("");
        assert!(app.remote_picker_key(&backspace));
        assert_eq!(app.overlays.picker.input.text(), "");
    }

    #[test]
    fn folders_are_filtered_by_what_is_typed() {
        let names: Vec<String> = ["build", "Docs", ".git", "old-docs", "src"]
            .map(String::from)
            .into();
        assert_eq!(matching(&names, ""), ["build", "Docs", "old-docs", "src"]);
        // 以输入开头的在前，包含它的在后；不区分大小写。
        assert_eq!(matching(&names, "do"), ["Docs", "old-docs"]);
        assert_eq!(matching(&names, "D"), ["Docs", "build", "old-docs"]);
        // 以 `.` 开头的目录在输入 `.` 之后才列出。
        assert_eq!(matching(&names, "."), [".git"]);
        assert!(matching(&names, "zzz").is_empty());
    }

    #[test]
    fn container_stage_filters_containers_and_navigates_back() {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.show_remote_picker(Stage::Hosts, Purpose::Open);
        assert!(
            app.overlays
                .picker
                .remote()
                .unwrap()
                .rows
                .iter()
                .any(|row| row.action == RowAction::Containers(None))
        );

        // 进入本机容器阶段并注入已读取的容器列表。
        app.show_remote_picker(Stage::Containers { host: None }, Purpose::Open);
        let ready = vec![
            winc_backend::remote::Container {
                id: "aaa111".to_owned(),
                name: "rust-dev".to_owned(),
                image: "rust:1.85".to_owned(),
                status: "Up 2 hours".to_owned(),
            },
            winc_backend::remote::Container {
                id: "bbb222".to_owned(),
                name: "pg-db".to_owned(),
                image: "postgres:16".to_owned(),
                status: "Up 1 day".to_owned(),
            },
        ];
        app.overlays
            .picker
            .remote_mut()
            .unwrap()
            .containers
            .insert(None, ContainerListing::Ready(ready));
        app.overlays.picker.input.set_text("postgres");
        app.remote_picker_refresh();
        let rows = &app.overlays.picker.remote().unwrap().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "pg-db");
        assert_eq!(
            rows[0].action,
            RowAction::Host(Target::docker("pg-db", None).unwrap())
        );

        // Esc 从本机容器返回主机阶段。
        assert!(app.remote_picker_back());
        assert!(matches!(
            app.overlays.picker.remote().unwrap().stage,
            Stage::Hosts
        ));
    }

    /// 存在 SSH 主机入口时，缺少 docker、空容器列表（含筛选主机）仍显示消息，并由 `picker_parts`
    /// 预留独立底行。
    #[test]
    fn container_picker_reserves_message_row_alongside_ssh_hosts() {
        let mut app = App::for_test(
            Default::default(),
            winc_config::Config {
                remote_enabled: Some(true),
                ..Default::default()
            },
        );
        app.show_remote_picker(Stage::Containers { host: None }, Purpose::Open);

        // 模拟存在 SSH 主机行且本机 docker 命令不存在（NotFound）。
        let ssh_host = Target::new("devbox").unwrap();
        let ssh_row = || Row {
            title: t!("workspace-picker-remote-containers-on", host = "devbox"),
            detail: String::new(),
            icon: RowIcon::Host,
            removable: false,
            hint: None,
            action: RowAction::Containers(Some(ssh_host.clone())),
        };
        {
            let mut results = app
                .remote
                .listed
                .containers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            results.push((
                None,
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "no docker",
                )),
            ));
        }
        app.poll_remote_listings();
        app.overlays.picker.remote_mut().unwrap().rows = vec![ssh_row()];
        app.overlays.picker.hits = vec![0];
        assert_eq!(
            app.remote_picker_message(),
            Some(t!(
                "workspace-picker-remote-failed",
                error = t!("workspace-picker-remote-no-docker")
            ))
        );

        let card = cpui_render::Rect::new(0.0, 0.0, 560.0, 120.0);
        let base = winc_layout::PickerParts::new(card);
        let with_msg = crate::app::workspace::picker::picker_parts(&app, card);
        assert_eq!(with_msg.list.h, base.list.h - crate::app::PICKER_ROW);

        // 本机无运行中容器时，即使输入筛选 SSH 主机，仍应提示「无运行中的容器」。
        app.overlays
            .picker
            .remote_mut()
            .unwrap()
            .containers
            .insert(None, ContainerListing::Ready(Vec::new()));
        app.overlays.picker.input.set_text("devbox");
        assert_eq!(
            app.remote_picker_message(),
            Some(t!("workspace-picker-remote-no-containers").to_owned())
        );

        // 存在容器但均不匹配当前筛选时，提示「无匹配的容器」。
        app.overlays.picker.remote_mut().unwrap().containers.insert(
            None,
            ContainerListing::Ready(vec![remote::Container {
                id: "aaa111".to_owned(),
                name: "web".to_owned(),
                image: "nginx".to_owned(),
                status: "Up".to_owned(),
            }]),
        );
        assert_eq!(
            app.remote_picker_message(),
            Some(t!("workspace-picker-remote-no-matching-containers").to_owned())
        );
    }
}
