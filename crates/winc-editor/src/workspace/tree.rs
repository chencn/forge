//! 工作区文件树 [`Workspace`]：按需读取目录并缓存，展开和折叠不再访问磁盘。
//!
//! 同时提供目录读取（[`list_dir`]）、自然排序（[`natural_cmp`]），以及新建、改名、移动、
//! 复制文件和目录的操作。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use winc_config::TreeSortOrder;
use winc_i18n::t;

use super::copying::{self, Copying};

/// 文件树里一项的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// 目录，可以展开。
    Dir,
    /// 文件，不能展开。
    File,
}

/// 文件树里可见的一行。
///
/// 行不另存路径和名字，而是指向目录缓存里那一项：通过 [`Deref`](std::ops::Deref) 到
/// [`DirEntry`]，`entry.path`、`entry.name`、`entry.kind` 读的就是缓存中的值。这样每次重新拍平
/// 只复制一个引用计数，不再为每个可见行分配路径和名字；克隆一行（文件树收起动画保存子行时）
/// 同样只增加引用计数。缓存中的目录被重新读取后，旧行仍然持有旧的列表，内容保持拍平时的样子。
#[derive(Clone)]
pub struct Entry {
    /// 这一行所在目录的缓存列表。
    siblings: Rc<[DirEntry]>,
    /// 这一行在 `siblings` 中的下标。
    index: usize,
    /// 缩进层级，根目录的直接子项为 0。
    pub depth: usize,
    /// 目录是否已展开；文件行总是 `false`。
    pub expanded: bool,
    /// 所在目录对应行的下标；根目录的直接子项为 `None`。
    pub parent: Option<usize>,
    /// 这一行之后第一个不在它下面的可见行的下标：`index + 1..end` 是它展开后的全部子孙。
    pub end: usize,
    /// 合并显示在这一行的连续目录，从最上一级到这一行本身；没有合并时为 `None`。
    ///
    /// 这一行的路径、名字和展开状态都是最下一级目录的。
    chain: Option<Rc<[PathBuf]>>,
}

impl Entry {
    /// 合并显示在这一行的连续目录，从最上一级到这一行本身；没有合并时为空。
    pub fn chain(&self) -> &[PathBuf] {
        self.chain.as_deref().unwrap_or_default()
    }

    /// 这一行显示的名字：合并的目录按 `/` 连接，没有合并时就是名字本身。
    pub fn label(&self) -> Cow<'_, str> {
        match self.chain() {
            [] => Cow::Borrowed(&self.name),
            chain => {
                let names: Vec<_> = chain.iter().map(|path| segment_name(path)).collect();
                Cow::Owned(names.join("/"))
            }
        }
    }
}

/// 返回路径最后一段的显示名；远端的名字按远端的写法（见 [`crate::file_name`]），没有最后一段时
/// 为空。
pub fn segment_name(path: &Path) -> Cow<'_, str> {
    crate::file_name(path).unwrap_or_default()
}

impl std::ops::Deref for Entry {
    type Target = DirEntry;

    fn deref(&self) -> &DirEntry {
        &self.siblings[self.index]
    }
}

impl std::fmt::Debug for Entry {
    /// 只输出这一行本身，不输出整个目录列表。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("path", &self.path)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("depth", &self.depth)
            .field("expanded", &self.expanded)
            .finish()
    }
}

/// 目录里的一项，由 [`list_dir`] 读出。
#[derive(Debug, Clone)]
pub struct DirEntry {
    /// 绝对路径。
    pub path: PathBuf,
    /// 文件名（不含路径）。
    pub name: String,
    /// 这一项的类别：目录或文件。
    pub kind: EntryKind,
    /// 是否为符号链接；类别按它指向的对象给出。
    pub symlink: bool,
    /// 修改时间；读取时不要求详情（见 [`Listing::details`]）或文件系统无法提供时为 `None`。
    pub modified: Option<winc_backend::fs::Stamp>,
    /// 文件的大小（字节）；目录、读取时不要求详情或读不到时为 `None`。
    pub size: Option<u64>,
}

/// 读目录的方式：排序方式，以及是否读出各项的修改时间和大小。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listing {
    /// 排序方式。
    pub order: TreeSortOrder,
    /// 是否读出各项的修改时间和大小：文件树显示其中一项时为真。
    pub details: bool,
}

impl Listing {
    /// 是否查询各项的元数据：显示详情或按修改时间排序时要用。
    pub fn metadata(self) -> bool {
        self.details || self.order == TreeSortOrder::Modified
    }

    /// 在界面线程上先列出时用的方式：只按名称排列、不查询元数据，元数据由后台补齐。
    fn quick(self) -> Self {
        match self.metadata() {
            true => Self::default(),
            false => self,
        }
    }
}

/// 一个打开的工作区：目录树、展开状态和目录缓存。
///
/// 目录内容按需读取并缓存在 `children` 里，展开和折叠只重新拍平可见行，不再访问磁盘。
pub struct Workspace {
    /// 根目录：打开时给的绝对路径，消去了 `.` 和 `..`，经过符号链接时保留链接（见
    /// [`FolderLinks`]）。
    pub root: PathBuf,
    /// 显示名，标题栏和状态栏使用：根目录的名字，或用户起的名字（见 [`Workspace::set_alias`]）。
    pub name: String,
    /// 根目录的名字，没有起名时的显示名。
    own_name: String,
    /// 用户给这组目录起的名字。
    alias: Option<String>,
    /// 这组目录所属的项目文件；见 [`Workspace::set_project`]。
    project: Option<PathBuf>,
    /// 项目文件或会话列出而无法打开的文件夹，以及它们的序号，见 [`Workspace::listed_folders`]。
    unavailable: Vec<(usize, PathBuf)>,
    /// 附加的文件夹（写法同 [`Self::root`]），按添加的顺序；见 [`Workspace::add_folder`]。
    extra: Vec<PathBuf>,
    /// 写法与真实路径不同的文件夹。
    links: FolderLinks,
    /// 选中行在 [`Self::rows`] 中的下标（从 0 起）。
    ///
    /// 多选时是当前行：键盘从这里移动，新建项的位置由它决定；它本身可能不在选区里（⌘ 单击取消
    /// 选中的那一行）。
    ///
    /// 只读；改选中用 [`Self::select`] 等方法，它们同时维护多选。
    pub selected: Option<usize>,
    /// 多选时选中的各项（绝对路径）；为空时只有 [`Self::selected`] 那一行算选中。
    marked: HashSet<PathBuf>,
    /// 按 ⇧ 扩展选区的起点（绝对路径）。
    anchor: Option<PathBuf>,
    /// 选中行合并显示的目录中选中的那一级；选中最下一级或选中行没有合并时为 `None`。
    segment: Option<PathBuf>,
    /// 是否把连续的单子目录合并显示为一行。
    compact: bool,
    /// 读目录的方式：排序方式和是否读出详情。
    listing: Listing,
    /// 已展开的目录（绝对路径）。
    expanded: HashSet<PathBuf>,
    /// 读过的目录内容，已排序。
    children: HashMap<PathBuf, Rc<[DirEntry]>>,
    /// 需要显示、但当前线程不能等待读取的目录（见 [`Workspace::take_missing`]）。
    missing: Missing,
    /// 按展开状态拍平后的可见行。
    rows: Vec<Entry>,
    /// 按名字过滤文件树的文字（已转为小写）；为空时不过滤。见 [`Workspace::set_filter`]。
    filter: String,
    /// 过滤时为展示匹配项临时展开的目录，不计入 `expanded`；不过滤时为空。
    revealed: HashSet<PathBuf>,
    /// 当前筛选词下手动指定的目录展开状态，不改动普通文件树的展开状态。
    filter_folds: HashMap<PathBuf, bool>,
}

/// 尚未读取的目录：拍平时遇到的记入 `wanted`，交给后台读取后移入 `requested`，读好后移除。
#[derive(Default)]
struct Missing {
    wanted: Vec<PathBuf>,
    requested: HashSet<PathBuf>,
    /// 展开时未能读取的目录：读好后继续展开它下面连续的单子目录（见 `expand_chain`）。
    chains: HashSet<PathBuf>,
    /// 要选中、但所在目录尚未读好的路径（见 [`Workspace::reveal`]）。
    reveal: Option<PathBuf>,
    /// 目录都交给后台读，调用的线程上不读（见 [`Workspace::open_later`]）。
    deferring: bool,
    /// 打开的目录本身还没有读出结果。
    opening: bool,
    /// 后台没能读出打开的目录本身，还没有告诉调用方（见 [`Workspace::take_open_failure`]）。
    unreadable: bool,
}

impl Missing {
    /// 记下要交给后台读取的目录 `dir`；已记下或已交出的不重复。
    fn want(&mut self, dir: PathBuf) {
        if !self.requested.contains(&dir) && !self.wanted.contains(&dir) {
            self.wanted.push(dir);
        }
    }
}

/// 递归展开最多展开的目录数（个，取自调参）：再多的行也无法浏览，读取也会明显阻塞界面。
pub const EXPAND_DIRS: usize = 1000;

/// 递归展开最多查看的目录项数（个，取自调参）：放着大量文件的目录不拖慢界面。
const EXPAND_ENTRIES: usize = 50_000;

impl Workspace {
    /// 打开目录作为工作区，只读取顶层，返回就绪的文件树。
    ///
    /// # Errors
    ///
    /// 目录不存在、没有读权限，或读取顶层目录失败时返回对应的 `std::io::Error`。
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::open_with(root, false)
    }

    /// 同 [`Workspace::open`]，但此后都不在调用的线程上读目录：要显示而没有读过的目录先是空的，
    /// 记为待读（[`Workspace::take_missing`]），由调用方交给后台读好后换入。
    ///
    /// 界面线程上用它打开目录：目录可能在很慢的磁盘或网络盘上。读不出打开的目录本身时由
    /// [`Workspace::take_open_failure`] 报告。
    ///
    /// # Errors
    ///
    /// 目录不存在时返回对应的 `std::io::Error`。
    pub fn open_later(root: &Path) -> io::Result<Self> {
        Self::open_with(root, true)
    }

    /// 后台是否没能读出打开的目录本身（没有权限等）；只报告一次。
    pub fn take_open_failure(&mut self) -> bool {
        std::mem::take(&mut self.missing.unreadable)
    }

    fn open_with(root: &Path, later: bool) -> io::Result<Self> {
        let (root, real) = folder_path(root)?;
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        // 远端主机（含 SSH、WSL、Docker）上的目录在名称后标出所在的位置：标题栏和状态栏上
        // 可以看出不是本机的目录。
        let name = match winc_backend::locate(&root) {
            None => name,
            Some(at) if at.path == b"/" => format!("/ [{}]", at.target.badge()),
            Some(at) => format!("{name} [{}]", at.target.badge()),
        };

        let mut workspace = Workspace {
            root: root.clone(),
            own_name: name.clone(),
            name,
            alias: None,
            project: None,
            unavailable: Vec::new(),
            extra: Vec::new(),
            links: FolderLinks(Vec::from_iter(real.map(|real| (real, root.clone())))),
            selected: None,
            marked: HashSet::new(),
            anchor: None,
            segment: None,
            compact: true,
            listing: Listing::default(),
            expanded: HashSet::from([root]),
            children: HashMap::new(),
            missing: Missing {
                deferring: later,
                opening: later,
                ..Missing::default()
            },
            rows: Vec::new(),
            filter: String::new(),
            revealed: HashSet::new(),
            filter_folds: HashMap::new(),
        };
        workspace.rebuild();
        Ok(workspace)
    }

    /// 返回文件树当前可见的行（按显示顺序）。
    pub fn rows(&self) -> &[Entry] {
        &self.rows
    }

    /// 按名字过滤文件树：只留下名字中含有 `text`（不区分大小写）的行和它们的上级目录；`text`
    /// 为空时不过滤。
    ///
    /// 在已展开的部分和 [`Self::reveal_matches`] 展开的目录中查找；展开、收起目录后照常按同一
    /// 文字过滤。
    pub fn set_filter(&mut self, text: &str) {
        let text = text.to_lowercase();
        if self.filter != text {
            self.filter_folds.clear();
            if text.is_empty() {
                self.revealed.clear();
            }
            self.filter = text;
            self.rebuild();
        }
    }

    /// 过滤时临时展开各匹配项 `files` 的上级目录，使收起部分中的匹配可见；展开状态不记入现场。
    pub fn reveal_matches(&mut self, files: &[PathBuf]) {
        let mut revealed = HashSet::new();
        for file in files {
            let Some(folder) = self.folder_of(file) else {
                continue;
            };
            let above = file.ancestors().skip(1);
            for dir in above.take_while(|dir| dir.starts_with(folder)) {
                if !revealed.insert(dir.to_path_buf()) {
                    break;
                }
            }
        }
        if !self.filter.is_empty() && revealed != self.revealed {
            self.revealed = revealed;
            self.rebuild();
        }
    }

    /// 返回过滤文件树的文字（已转为小写）；没有过滤时为空。
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// 设置是否把连续的单子目录合并显示为一行。
    pub fn set_compact(&mut self, compact: bool) {
        if self.compact != compact {
            self.compact = compact;
            self.rebuild();
        }
    }

    /// 返回文件树当前的排序方式。
    pub fn sort_order(&self) -> TreeSortOrder {
        self.listing.order
    }

    /// 返回读目录的方式。
    pub fn listing(&self) -> Listing {
        self.listing
    }

    /// 设置文件树的排序方式；已有缓存时立即按缓存重排。
    ///
    /// 需要补齐缓存中没有的修改时间时返回 `true`（见 [`Self::set_details`]）。
    pub fn set_sort_order(&mut self, order: TreeSortOrder) -> bool {
        if self.listing.order == order {
            return false;
        }
        let had = self.listing.metadata();
        self.listing.order = order;
        if self.children.is_empty() {
            return false;
        }
        for entries in self.children.values_mut() {
            let mut sorted = entries.to_vec();
            sort_entries(&mut sorted, order);
            *entries = sorted.into();
        }
        self.rebuild();
        !had && self.listing.metadata()
    }

    /// 设置是否读出各项的修改时间和大小（文件树显示其中一项时）。
    ///
    /// 开始读出且已有缓存目录时返回 `true`，由调用方在后台重读这些目录补齐详情，不在界面线程上
    /// 逐项查询元数据。不再读出时缓存中已有的详情保留。
    pub fn set_details(&mut self, details: bool) -> bool {
        let had = self.listing.metadata();
        self.listing.details = details;
        !had && self.listing.metadata() && !self.children.is_empty()
    }

    /// 显示路径 `path` 的行的下标（合并显示时也算）；不在可见行里（没展开到那里、不在工作区里）
    /// 时返回 `None`。
    ///
    /// 按路径的各级逐层往下找，每层跳过不是 `path` 上级的兄弟连同其子孙（`Entry::end`），耗时与
    /// 层数和每层的项数有关，与整棵树的行数无关：拖动时每帧都要找放置目标所在的行。
    pub fn row_of(&self, path: &Path) -> Option<usize> {
        let (mut i, mut end) = (0, self.rows.len());
        while i < end {
            let entry = &self.rows[i];
            if entry.path == path || entry.chain().iter().any(|p| p == path) {
                return Some(i);
            }
            if entry.expanded && path.starts_with(&entry.path) {
                (i, end) = (i + 1, entry.end);
            } else {
                i = entry.end.max(i + 1);
            }
        }
        None
    }

    /// 切换第 `index` 行的展开状态；文件行和越界下标不做任何事。
    ///
    /// 展开还没有读过的目录时就在调用的线程上读；界面线程上先用
    /// [`Workspace::fetch_to_expand`] 把读交给后台。
    pub fn toggle(&mut self, index: usize) {
        let Some(entry) = self.rows.get(index) else {
            return;
        };

        if entry.kind != EntryKind::Dir {
            return;
        }

        let path = entry.path.clone();

        if !self.filter.is_empty() {
            self.filter_folds.insert(path, !entry.expanded);
        } else if !self.expanded.remove(&path) {
            self.expand_chain(path);
        }

        self.rebuild();
    }

    /// 展开第 `index` 行的目录和它下面的各级目录；文件行和越界下标不做任何事。
    ///
    /// 遵守忽略规则，不进入符号链接，也不展开文件树中不显示的名字；这一行本身被忽略时只展开
    /// 一层。返回是否因目录太多只展开了一部分（见 [`EXPAND_DIRS`]）。
    ///
    /// 就在调用的线程上读；界面线程上用 [`Workspace::fetch_to_expand`] 把读交给后台。
    pub fn expand_recursively(&mut self, index: usize) -> bool {
        self.expand_within(index, EXPAND_DIRS, EXPAND_ENTRIES)
    }

    /// 同 [`Self::expand_recursively`]，上限是目录数 `dirs` 和目录项数 `entries`。
    fn expand_within(&mut self, index: usize, dirs: usize, entries: usize) -> bool {
        let Some(fetch) = self.fetch_within(index, Some((dirs, entries))) else {
            return false;
        };
        let Some(expansion) = self.adopt(fetch.run()) else {
            return false;
        };
        self.expand_dirs(index, expansion.dirs);
        expansion.limited
    }

    /// 收起第 `index` 行的目录和它下面的各级目录，不访问磁盘；文件行和越界下标不做任何事。
    pub fn collapse_recursively(&mut self, index: usize) {
        let Some(entry) = self.rows.get(index).filter(|e| e.kind == EntryKind::Dir) else {
            return;
        };
        if self.filter.is_empty() {
            self.expanded.retain(|p| !p.starts_with(&entry.path));
        } else {
            self.collapse_filtered(index..entry.end);
        }
        self.rebuild();
    }

    /// 仅收起过滤结果中的目录，保留过滤前的展开状态。
    fn collapse_filtered(&mut self, range: std::ops::Range<usize>) {
        self.filter_folds.extend(
            self.rows[range]
                .iter()
                .filter(|row| row.expanded)
                .map(|row| (row.path.clone(), false)),
        );
    }

    /// 展开目录 `path`；合并显示时，连同它下面连续的单子目录一起展开，一次就能看到最下一级的内容。
    fn expand_chain(&mut self, mut path: PathBuf) {
        while self.compact {
            let children =
                cached_children(&mut self.children, &mut self.missing, &path, self.listing);
            if !self.children.contains_key(&path) {
                self.missing.chains.insert(path.clone());
            }
            let Some(only) = sole_folder(&children) else {
                break;
            };
            let next = only.path.clone();
            self.expanded.insert(path);
            path = next;
        }
        self.expanded.insert(path);
    }

    /// 展开 `path` 的所有上级目录并选中它，使其在树中可见；`path` 不在工作区内时不做任何事。
    pub fn reveal(&mut self, path: &Path) {
        let Some(folder) = self.folder_of(path).map(Path::to_path_buf) else {
            return;
        };
        let Ok(relative) = path.strip_prefix(&folder) else {
            return;
        };
        // 文件夹自己的一行收起着时先展开。
        self.filter_folds
            .retain(|dir, open| *open || !path.starts_with(dir));
        self.expanded.insert(folder.clone());
        let mut current = folder;

        // 远端的目录由后台读取：各级上级目录的路径已经知道，一起要，不必等上一级读好才发现
        // 下一级。
        let remote = winc_backend::is_remote(&self.root) || self.missing.deferring;
        for component in relative.parent().into_iter().flat_map(Path::components) {
            current.push(component);
            self.expanded.insert(current.clone());
            if remote && !self.children.contains_key(&current) {
                self.missing.want(current.clone());
            }
        }

        self.rebuild();
        match self.row_of(path) {
            Some(index) => self.select_segment(index, Some(path)),
            None => {
                self.select(None);
                // 它所在的目录还在等待后台读取：读好后再选中。
                if !self.missing.wanted.is_empty() || !self.missing.requested.is_empty() {
                    self.missing.reveal = Some(path.to_path_buf());
                }
            }
        }
    }

    /// 是否有要选中的路径还在等所在的目录读好（见 [`Workspace::reveal`]）。
    pub fn awaits_reveal(&self) -> bool {
        self.missing.reveal.is_some()
    }

    /// 重新读取全部已缓存的目录，已不是目录的展开项被移除。
    ///
    /// 选中的行尽量保持不变。
    ///
    /// 就在调用的线程上读；界面线程上用 [`Workspace::scan`] 把读交给后台。
    pub fn refresh(&mut self) {
        let listing = self.scan(None).run();
        self.apply_scan(listing);
    }

    /// 通知 `paths` 在磁盘上发生了变化（被其他程序新建、删除或改名），返回文件树是否随之变化。
    ///
    /// 只重新读取已缓存且受影响的目录，见 [`Workspace::scan`]、[`Workspace::apply_scan`]。
    pub fn refresh_paths(&mut self, paths: &[PathBuf]) -> bool {
        let listing = self.scan(Some(paths)).run();
        self.apply_scan(listing)
    }

    /// 折叠全部目录；单目录工作区保留根目录展开，多目录工作区连同顶层目录一并折叠。
    pub fn collapse_all(&mut self) {
        if !self.filter.is_empty() {
            self.collapse_filtered(0..self.rows.len());
        } else if self.extra.is_empty() {
            let root = &self.root;
            self.expanded.retain(|p| p == root);
        } else {
            self.expanded.clear();
        }
        self.rebuild();
    }

    /// 返回选中的行；没有选中或下标越界时返回 `None`。
    ///
    /// 多选时是当前行。
    pub fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|i| self.rows.get(i))
    }

    /// 只选中第 `index` 行（`None` 为都不选中），清掉多选；这一行也是之后按 ⇧ 扩展选区的起点。
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|&i| i < self.rows.len());
        self.marked.clear();
        self.segment = None;
        self.anchor = self.selected_entry().map(|e| e.path.clone());
    }

    /// 只选中第 `index` 行，以及这一行合并显示的目录中的 `path`；`path` 为 `None` 或不在其中时
    /// 选中这一行本身。
    pub fn select_segment(&mut self, index: usize, path: Option<&Path>) {
        self.select(Some(index));
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let inner = path.filter(|&p| p != entry.path && entry.chain().iter().any(|c| c == p));
        self.segment = inner.map(Path::to_path_buf);
    }

    /// 选中行合并显示的目录中选中的那一级；选中最下一级或选中行没有合并时为 `None`。
    pub fn segment(&self) -> Option<&Path> {
        self.segment.as_deref()
    }

    /// 当前行实际指向的路径：合并显示时是选中的那一级目录；没有选中时为 `None`。
    pub fn current_path(&self) -> Option<&Path> {
        self.segment
            .as_deref()
            .or_else(|| self.selected_entry().map(|e| e.path.as_path()))
    }

    /// 把第 `index` 行加入或移出选区（⌘ 单击）；这一行成为当前行和扩展选区的起点。
    ///
    /// 选区因此变空时改为不选中。
    pub fn toggle_selected(&mut self, index: usize) {
        let Some(path) = self.rows.get(index).map(|e| e.path.clone()) else {
            return;
        };
        self.segment = None;
        if self.marked.is_empty()
            && let Some(current) = self.selected_entry()
        {
            self.marked.insert(current.path.clone());
        }
        if !self.marked.remove(&path) {
            self.marked.insert(path.clone());
        }
        if self.marked.is_empty() {
            self.select(None);
            return;
        }
        self.selected = Some(index);
        self.anchor = Some(path);
    }

    /// 选中从扩展选区的起点到第 `index` 行之间的各行（⇧ 单击、⇧↑↓），代替原来的选区；
    /// 第 `index` 行成为当前行，起点不变。
    ///
    /// 没有起点时从当前行起，也没有当前行时只选这一行。
    pub fn select_range(&mut self, index: usize) {
        if index >= self.rows.len() {
            return;
        }
        self.segment = None;
        let from = self
            .anchor
            .as_ref()
            .and_then(|a| self.rows.iter().position(|e| e.path == *a))
            .or(self.selected)
            .unwrap_or(index);
        let (lo, hi) = (from.min(index), from.max(index));
        self.marked = self.rows[lo..=hi].iter().map(|e| e.path.clone()).collect();
        self.anchor = Some(self.rows[from].path.clone());
        self.selected = Some(index);
    }

    /// 选中所有可见的行；当前行不变（没有时为第一行）。
    pub fn select_all(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        self.segment = None;
        self.marked = self.rows.iter().map(|e| e.path.clone()).collect();
        self.selected = self.selected.or(Some(0));
    }

    /// 选中 `paths` 里看得见的各项（一次移动了几项以后）；第一项成为当前行。
    ///
    /// 都看不见时不改选中。
    pub fn select_paths(&mut self, paths: &[PathBuf]) {
        let Some(first) = paths
            .iter()
            .find_map(|p| self.rows.iter().position(|e| e.path == *p))
        else {
            return;
        };
        self.select(Some(first));
        if paths.len() > 1 {
            let visible: HashSet<&Path> = self.rows.iter().map(|e| e.path.as_path()).collect();
            self.marked = paths
                .iter()
                .filter(|p| visible.contains(p.as_path()))
                .cloned()
                .collect();
        }
    }

    /// 第 `index` 行是否选中。
    pub fn is_selected(&self, index: usize) -> bool {
        if self.marked.is_empty() {
            return self.selected == Some(index);
        }
        self.rows
            .get(index)
            .is_some_and(|e| self.marked.contains(&e.path))
    }

    /// 是否选中了不止一项。
    pub fn multi_selected(&self) -> bool {
        self.marked.len() > 1
    }

    /// 返回选中的各项的路径，按显示顺序；没有选中时为空。
    pub fn selection(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            return self
                .current_path()
                .map(Path::to_path_buf)
                .into_iter()
                .collect();
        }
        self.rows
            .iter()
            .filter(|e| self.marked.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    /// 同 [`Self::selection`]，但去掉上级目录也选中了的项：删除、移动、复制时只需处理上级目录。
    pub fn selection_roots(&self) -> Vec<PathBuf> {
        let all = self.selection();
        // 按路径的各段排序后，目录下的项紧跟在目录之后：一遍就能认出上级目录也选中了的项，
        // 不必两两比较（全选上万项时是平方级）。
        let mut sorted: Vec<&PathBuf> = all.iter().collect();
        sorted.sort_unstable();
        let mut roots = std::collections::HashSet::new();
        let mut last: Option<&PathBuf> = None;
        for path in sorted {
            if last.is_some_and(|root| path.starts_with(root)) {
                continue;
            }
            roots.insert(path);
            last = Some(path);
        }
        all.iter().filter(|p| roots.contains(p)).cloned().collect()
    }

    /// 返回新建文件或目录的默认位置：选中目录时为该目录，选中文件时为其所在目录，
    /// 没有选中时为根目录。
    pub fn target_dir(&self) -> PathBuf {
        if let Some(segment) = &self.segment {
            return segment.clone();
        }
        match self.selected_entry() {
            Some(e) if e.kind == EntryKind::Dir => e.path.clone(),
            Some(e) => e
                .path
                .parent()
                .map_or_else(|| self.root.clone(), Path::to_path_buf),
            None => self.root.clone(),
        }
    }

    /// 在 `dir` 中新建文件或目录（`name` 可以含 `/`，一次创建多级目录），刷新文件树并选中新建项。
    ///
    /// 返回新路径；目标已存在时返回错误，不覆盖。
    ///
    /// # Errors
    ///
    /// 名称无效或越出工作区时返回 `InvalidInput`，已存在时返回 `AlreadyExists`，创建失败时
    /// 返回对应的 `std::io::Error`。
    pub fn create(&mut self, dir: &Path, name: &str, kind: EntryKind) -> io::Result<PathBuf> {
        self.create_entry(dir, name, kind, &[])
    }

    /// 在 `dir` 中新建内容为 `contents` 的文件，其余与 [`Workspace::create`] 相同（粘贴文本、
    /// 图片为新文件时使用）。
    ///
    /// # Errors
    ///
    /// 与 [`Workspace::create`] 相同；写入失败时删除写了一半的文件。
    pub fn create_file(&mut self, dir: &Path, name: &str, contents: &[u8]) -> io::Result<PathBuf> {
        self.create_entry(dir, name, EntryKind::File, contents)
    }

    /// 新建文件（内容为 `contents`）或目录，见 [`Workspace::create`]。
    fn create_entry(
        &mut self,
        dir: &Path,
        name: &str,
        kind: EntryKind,
        contents: &[u8],
    ) -> io::Result<PathBuf> {
        let path = create_at(self.folder_or_root(dir), dir, name, kind, contents)?;
        self.created(&path);
        Ok(path)
    }

    /// 在磁盘上新建了 `path` 之后更新文件树：重新读取，展开到它所在的位置并选中它。
    pub fn created(&mut self, path: &Path) {
        self.refresh();
        self.reveal(path);
    }

    /// 把 `path` 改名为同一目录下的 `name`，返回新路径。
    ///
    /// 已展开的子目录改名后仍然展开，改完选中新的一行；只改大小写同样可行，不区分大小写的文件系统上
    /// 新名字「已经存在」的正是它自己。
    ///
    /// # Errors
    ///
    /// 名称无效时返回 `InvalidInput`，目标已被其他项占用时返回 `AlreadyExists`。
    pub fn rename(&mut self, path: &Path, name: &str) -> io::Result<PathBuf> {
        self.refuse_folder(path)?;
        let target = rename_at(self.folder_or_root(path), path, name)?.path;
        if target != path {
            self.relocated(path, &target);
        }
        Ok(target)
    }

    /// 把 `path` 移动到目录 `dir` 中，名字不变，返回新路径；`path` 可以在工作区外。
    ///
    /// 已展开的子目录移动后仍然展开，树会展开到新位置并选中它；`path` 已在该目录中时不做任何事。
    ///
    /// # Errors
    ///
    /// 移动工作区根目录、`dir` 不在工作区内、移入自身内部时返回 `InvalidInput`，目标已存在时返回
    /// `AlreadyExists`。
    pub fn move_into(&mut self, path: &Path, dir: &Path) -> io::Result<PathBuf> {
        self.refuse_folder(path)?;
        let target = move_at(self.folder_or_root(dir), path, dir)?.path;
        if target != path {
            self.relocated(path, &target);
        }
        Ok(target)
    }

    /// 把文件或目录 `source` 复制进工作区里的目录 `dir`（见 [`copy_entry`]），刷新文件树，展开到
    /// 副本所在位置并选中它，返回副本的路径。
    ///
    /// # Errors
    ///
    /// 同 [`copy_entry`]。
    pub fn copy_into(&mut self, source: &Path, dir: &Path) -> io::Result<PathBuf> {
        let target = copy_entry(self.folder_or_root(dir), source, dir, &Copying::default())?;
        self.created(&target);
        Ok(target)
    }

    /// 在 `from` 已于磁盘上移动到 `to` 之后更新文件树：展开状态随之迁移，重新读取树，
    /// 展开到新位置并选中它。
    pub fn relocated(&mut self, from: &Path, to: &Path) {
        self.relocated_all(&[(from.to_path_buf(), to.to_path_buf())]);
    }

    /// 同 [`Workspace::relocated`]，一次处理移到同一目录的多项 `(原路径, 新路径)`，只重新读取
    /// 一次树，选中最后一项。
    pub fn relocated_all(&mut self, pairs: &[(PathBuf, PathBuf)]) {
        let Some((_, last)) = pairs.last() else {
            return;
        };
        for (from, to) in pairs {
            let moved: Vec<PathBuf> = (self.expanded.iter())
                .filter(|p| p.starts_with(from))
                .cloned()
                .collect();
            for old in moved {
                self.expanded.remove(&old);
                if let Ok(rest) = old.strip_prefix(from) {
                    self.expanded.insert(to.join(rest));
                }
            }
        }

        self.refresh();
        self.reveal(last);
    }

    /// 按展开状态重新拍平可见行。
    ///
    /// 选中项保持不变；选中项被折叠隐藏时，改为选中最近的可见上级目录。
    /// 多选中不再可见的项移出选区。
    fn rebuild(&mut self) {
        let selected = self.current_path().map(Path::to_path_buf);
        let mut rows = Vec::with_capacity(self.rows.len());
        // 有附加的文件夹时最上一层是各个文件夹，否则直接是根目录的内容。
        let top = match self.folder_rows() {
            Some(folders) => (folders, false),
            None => {
                let children = cached_children(
                    &mut self.children,
                    &mut self.missing,
                    &self.root,
                    self.listing,
                );
                (children, self.compact)
            }
        };
        // 索引已确认这些目录下有匹配项，收起时可以跳过整棵子树。
        // 仅在已展开部分找到的匹配项仍由 filtered 判断，避免遗漏未被索引的路径。
        let expanded = |path: &Path| {
            if self.revealed.contains(path) {
                self.filter_folds.get(path) != Some(&false)
            } else {
                self.expanded.contains(path) || self.filter_folds.contains_key(path)
            }
        };
        flatten(
            &mut self.children,
            &mut self.missing,
            &expanded,
            self.listing,
            (self.compact, top.1),
            top.0,
            None,
            &mut rows,
        );
        self.rows = match self.filter.as_str() {
            "" => rows,
            text => filtered(rows, text, &self.filter_folds),
        };
        self.selected = selected.as_ref().and_then(|path| {
            self.rows.iter().rposition(|e| {
                path.starts_with(&e.path) || e.chain().iter().any(|member| member == path)
            })
        });
        // 选中的目录仍合并在这一行时继续选中它；已有自己的一行或已不存在时选中这一行。
        self.segment = self.selected_entry().and_then(|entry| {
            let path = selected.as_ref()?;
            (*path != entry.path && entry.chain().contains(path)).then(|| path.clone())
        });
        // 折叠或删除后看不见的项不再算选中。
        if !self.marked.is_empty() {
            let visible: HashSet<&Path> = self.rows.iter().map(|e| e.path.as_path()).collect();
            self.marked.retain(|p| visible.contains(p.as_path()));
        }
    }
}

/// 返回 `rows` 中名字含有 `text`（小写）的行和它们的上级目录，各行的 `parent`、`end` 改为过滤后
/// 的下标。
fn filtered(rows: Vec<Entry>, text: &str, folds: &HashMap<PathBuf, bool>) -> Vec<Entry> {
    let mut kept = vec![false; rows.len()];
    for (i, row) in rows.iter().enumerate() {
        // 拍平时跳过了已知有匹配项的子树，保留收起的目录及其上级目录。
        let folded =
            row.kind == EntryKind::Dir && !row.expanded && folds.get(&row.path) == Some(&false);
        if !folded && !row.label().to_lowercase().contains(text) {
            continue;
        }
        let mut at = Some(i);
        while let Some(index) = at.filter(|&index| !kept[index]) {
            kept[index] = true;
            at = rows[index].parent;
        }
    }
    let mut moved = vec![0; rows.len()];
    let mut out: Vec<Entry> = Vec::new();
    let mut hidden_until = 0;
    for (i, mut row) in rows.into_iter().enumerate() {
        if i < hidden_until || !kept[i] {
            continue;
        }
        // 先按匹配项保留上级目录，再跳过收起目录的子行，目录本身仍可再次展开。
        if row.expanded && folds.get(&row.path) == Some(&false) {
            hidden_until = row.end;
            row.expanded = false;
        }
        moved[i] = out.len();
        // 上级目录总在前面且一并保留，已有新的下标。
        row.parent = row.parent.map(|parent| moved[parent]);
        row.end = out.len() + 1;
        out.push(row);
    }
    for i in (0..out.len()).rev() {
        if let Some(parent) = out[i].parent {
            out[parent].end = out[parent].end.max(out[i].end);
        }
    }
    out
}

/// 返回目录 `dir` 的内容；未缓存时先读取并写入 `cache`，无法读取的目录按空目录处理。
///
/// 当前线程不能等待读取时（界面线程上的远端目录），或工作区的目录都交给后台读时
/// （[`Workspace::open_later`]）不写入缓存，把目录记入 `missing`，这次按空目录处理，读好后由
/// [`Workspace::apply_scan`] 换入。要用元数据（详情、按修改时间排序）时先按名称列出，元数据同样
/// 由后台补齐。
fn cached_children(
    cache: &mut HashMap<PathBuf, Rc<[DirEntry]>>,
    missing: &mut Missing,
    dir: &Path,
    listing: Listing,
) -> Rc<[DirEntry]> {
    if let Some(children) = cache.get(dir) {
        return Rc::clone(children);
    }
    if missing.deferring {
        missing.want(dir.to_path_buf());
        return Rc::from([]);
    }
    // 要用元数据时这里只按名称列出，不逐项查询元数据；后台带元数据重读后由
    // [`Workspace::apply_scan`] 换入。
    let listed = list_dir_with(dir, listing.quick());
    let children: Rc<[DirEntry]> = match listed {
        Ok(children) => {
            if listing.metadata() && !children.is_empty() {
                missing.want(dir.to_path_buf());
            }
            children.into()
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            missing.want(dir.to_path_buf());
            return Rc::from([]);
        }
        Err(_) => Rc::from([]),
    };
    cache.insert(dir.to_path_buf(), Rc::clone(&children));
    children
}

/// 返回可以和所在目录合并显示的子目录：目录的内容 `children` 只有一项，且是目录。
///
/// 指向目录的符号链接不合并，避免链接成环时无限展开。
fn sole_folder(children: &[DirEntry]) -> Option<&DirEntry> {
    match children {
        [only] if only.kind == EntryKind::Dir && !only.symlink => Some(only),
        _ => None,
    }
}

/// 把同一目录中的各项 `children` 和其中已展开的部分按显示顺序追加到 `rows`；未缓存的目录先读取
/// 并写入 `cache`。
///
/// `compact` 的第一项为真时，已展开的目录中唯一的一项也是目录时与它合并为一行；第二项是这一层
/// 是否合并（各个文件夹自己的行不与其内容合并）。收起的目录不读取内容，因此不会访问磁盘去
/// 判断能否合并。
#[allow(clippy::too_many_arguments)]
fn flatten(
    cache: &mut HashMap<PathBuf, Rc<[DirEntry]>>,
    missing: &mut Missing,
    expanded: &impl Fn(&Path) -> bool,
    listing: Listing,
    (compact, merge): (bool, bool),
    children: Rc<[DirEntry]>,
    parent: Option<usize>,
    rows: &mut Vec<Entry>,
) {
    let depth = parent.map_or(0, |p| rows[p].depth + 1);

    for index in 0..children.len() {
        let (mut siblings, mut at) = (Rc::clone(&children), index);
        let mut chain = vec![];
        while merge && siblings[at].kind == EntryKind::Dir && expanded(&siblings[at].path) {
            let inner = cached_children(cache, missing, &siblings[at].path, listing);
            if sole_folder(&inner).is_none() {
                break;
            }
            chain.push(siblings[at].path.clone());
            (siblings, at) = (inner, 0);
        }
        let tail = siblings[at].path.clone();
        let kind = siblings[at].kind;
        let chain = (!chain.is_empty()).then(|| {
            chain.push(tail.clone());
            Rc::from(chain)
        });
        let open = kind == EntryKind::Dir && expanded(&tail);
        let row = rows.len();
        rows.push(Entry {
            siblings,
            index: at,
            depth,
            expanded: open,
            parent,
            end: row + 1,
            chain,
        });

        if open {
            let inner = cached_children(cache, missing, &tail, listing);
            let compact = (compact, compact);
            flatten(
                cache,
                missing,
                expanded,
                listing,
                compact,
                inner,
                Some(row),
                rows,
            );
            rows[row].end = rows.len();
        }
    }
}

/// 在工作区 `root` 里的目录 `dir` 中新建文件（内容为 `contents`）或目录 `name`，返回其路径；规则见
/// [`Workspace::create`]。
///
/// 只访问磁盘、不改文件树，可以在后台线程上调用；完成后把路径交给 [`Workspace::created`]。
///
/// # Errors
///
/// 同 [`Workspace::create`]。
pub fn create_at(
    root: &Path,
    dir: &Path,
    name: &str,
    kind: EntryKind,
    contents: &[u8],
) -> io::Result<PathBuf> {
    let name = name.trim().trim_matches('/');
    let invalid = name.is_empty()
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");

    if invalid || !dir.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            t!("workspace-tree-invalid-name"),
        ));
    }

    // 名字是用户输入的：经 `join` 换成路径，远端的名字按需转义。
    let path = winc_backend::join(dir, name);
    if below(dir, &path).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            t!("workspace-tree-invalid-name"),
        ));
    }

    if winc_backend::fs::exists(&path) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            t!("workspace-tree-name-taken"),
        ));
    }

    match kind {
        EntryKind::Dir => winc_backend::fs::create_dir_all(&path)?,
        EntryKind::File => {
            if let Some(parent) = path.parent() {
                winc_backend::fs::create_dir_all(parent)?;
            }
            winc_backend::fs::create_new(&path, contents).map_err(|error| match error.kind() {
                io::ErrorKind::InvalidInput => {
                    io::Error::new(error.kind(), t!("workspace-tree-invalid-name"))
                }
                _ => error,
            })?;
        }
    }
    Ok(path)
}

/// `path` 位于目录 `base` 之下时返回它比 `base` 多出的层数（至少 1 层），否则返回 `None`。
///
/// 多出的各段必须都是普通的名字。名字来自用户输入，各系统认的分隔符不同：Windows 上名字里的
/// `\`、`..\` 和盘符在 `join` 之后会指到 `base` 之外，按 `/` 检查名字发现不了。
fn below(base: &Path, path: &Path) -> Option<usize> {
    let rest = path.strip_prefix(base).ok()?;
    if let Some(at) = winc_backend::locate(path)
        && at.path.contains(&b'\\')
        && winc_backend::remote::host(&at.target)
            .is_some_and(winc_backend::remote::Host::is_windows)
    {
        return None;
    }
    let mut depth = 0;
    for part in rest.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return None;
        }
        depth += 1;
    }
    (depth > 0).then_some(depth)
}

/// 把工作区 `root` 中的 `path` 改名为同一目录下的 `name`，返回新路径；规则见
/// [`Workspace::rename`]。名字没有变化时不访问磁盘，返回原路径。
///
/// 只访问磁盘、不改文件树，可以在后台线程上调用；完成后把两个路径交给
/// [`Workspace::relocated`]。
///
/// # Errors
///
/// 同 [`Workspace::rename`]。
pub fn rename_at(
    root: &Path,
    path: &Path,
    name: &str,
) -> io::Result<winc_backend::fs::Destination> {
    use winc_backend::fs::Destination;
    let name = name.trim();
    let invalid = name.is_empty() || name == "." || name == ".." || name.contains('/');

    if invalid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            t!("workspace-tree-invalid-name"),
        ));
    }
    if path == root || !path.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            t!("workspace-tree-cannot-rename"),
        ));
    }

    let parent = path.parent().unwrap_or(root);
    let target = winc_backend::join(parent, name);
    // 改名不换目录：新路径必须是同一目录下的一项。
    if below(parent, &target) != Some(1) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            t!("workspace-tree-invalid-name"),
        ));
    }
    if target == path {
        return Ok(Destination::unchanged(target));
    }

    let case_only = occupied(&target) && same_entry(path, &target);
    if occupied(&target) && !case_only {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            t!("workspace-tree-name-taken"),
        ));
    }

    let resolve = crate::document::lsp::followed_under(path);
    if case_only {
        rename_case(path, target, resolve)
    } else {
        Destination::rename(path, target, resolve)
    }
}

/// 把 `path` 移动到工作区 `root` 里的目录 `dir` 中，名字不变，返回新路径；规则见
/// [`Workspace::move_into`]。已在该目录中时不访问磁盘，返回原路径。
///
/// 只访问磁盘、不改文件树，可以在后台线程上调用；完成后把两个路径交给
/// [`Workspace::relocated`]。
///
/// # Errors
///
/// 同 [`Workspace::move_into`]。
pub fn move_at(root: &Path, path: &Path, dir: &Path) -> io::Result<winc_backend::fs::Destination> {
    let invalid = |reason| Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
    if path == root || !dir.starts_with(root) {
        return invalid(t!("workspace-tree-cannot-move"));
    }
    if dir.starts_with(path) {
        return invalid(t!("workspace-tree-move-into-itself"));
    }
    let Some(name) = path.file_name() else {
        return invalid(t!("workspace-tree-cannot-move"));
    };

    let target = dir.join(name);
    if target == path {
        return Ok(winc_backend::fs::Destination::unchanged(target));
    }
    if occupied(&target) {
        let dir_name = dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy();
        let message = t!("workspace-tree-name-taken-in", folder = dir_name);
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, message));
    }

    let resolve = crate::document::lsp::followed_under(path);
    winc_backend::fs::Destination::rename(path, target, resolve).map_err(|error| {
        if error.kind() == io::ErrorKind::CrossesDevices {
            return io::Error::new(error.kind(), t!("workspace-tree-move-across-disks"));
        }
        error
    })
}

/// 只改大小写的改名：先改成同一目录下的临时名字，再改成 `target`。
///
/// 不区分大小写的文件系统上，有的环境（部分网络位置、Wine）把只改大小写的改名当作改成自己，
/// 名字不变也不报错。临时名字换不成 `target` 时改回原来的名字。改成临时名字后 `target` 仍在，说明它
/// 是另一项（区分大小写的目录中的另一个文件，或同一文件的另一个硬链接），按名字已被占用处理。
fn rename_case(
    path: &Path,
    target: PathBuf,
    resolve: bool,
) -> io::Result<winc_backend::fs::Destination> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.{}.rename", std::process::id()));
    winc_backend::fs::rename(path, &temp)?;
    let renamed = if occupied(&target) {
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            t!("workspace-tree-name-taken"),
        ))
    } else {
        winc_backend::fs::Destination::rename(&temp, target, resolve)
    };
    if renamed.is_err() {
        let _ = winc_backend::fs::rename(&temp, path);
    }
    renamed
}

/// 是否 `path` 上已有任何条目。
///
/// 失效的符号链接也算：`fs::rename` 会覆盖它。
fn occupied(path: &Path) -> bool {
    winc_backend::fs::symlink_metadata(path).is_ok()
}

/// 把工作区 `root` 外（或内）的文件或目录 `source` 复制进 `root` 里的目录 `dir`，返回副本的路径。
///
/// 目录连同其中的内容一起复制，符号链接复制为链接本身；`dir` 中已有同名项时不覆盖，副本改名为
/// 「名字 2.扩展名」「名字 3.扩展名」等。进度记入 `copying`，经它可以取消。只访问磁盘、不改
/// 文件树，可以在后台线程上调用。
///
/// # Errors
///
/// `dir` 不在工作区内或复制进 `source` 内时返回 `InvalidInput`，被取消时返回 `Interrupted`
/// （已复制出的部分随之删除），其余返回 `std::io::Error`。
pub fn copy_entry(
    root: &Path,
    source: &Path,
    dir: &Path,
    copying: &Copying,
) -> io::Result<PathBuf> {
    let invalid = |reason| Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
    if !dir.starts_with(root) {
        return invalid(t!("workspace-tree-target-outside"));
    }
    if dir.starts_with(source) {
        return invalid(t!("workspace-tree-copy-into-itself"));
    }
    let Some(name) = source.file_name() else {
        return invalid(t!("workspace-tree-cannot-copy"));
    };
    let name = winc_backend::carry_name(name, source, dir);
    let target = free_name(dir, Path::new(&name));
    let links: copying::Links = |from, to| winc_backend::fs::copy_symlink(from, to);
    copying::copy_item(source, &target, links, copying)?;
    Ok(target)
}

/// 返回目录 `dir` 中名为 `name` 的一项的路径；已被占用时依次改为「名字 2.扩展名」「名字 3.扩展
/// 名」……，直到找到未被占用的名字。
///
/// 以 `.` 开头、没有扩展名的名字（`.env`）整个当作名字。
pub(super) fn free_name(dir: &Path, name: &Path) -> PathBuf {
    let first = dir.join(name);
    if !occupied(&first) {
        return first;
    }
    let stem = name
        .file_stem()
        .unwrap_or(name.as_os_str())
        .to_string_lossy();
    let ext = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()));
    (2..)
        .map(|n| dir.join(format!("{stem} {n}{}", ext.as_deref().unwrap_or(""))))
        .find(|p| !occupied(p))
        .expect("总能找到没被占用的名字")
}

/// 是否两个路径指向磁盘上的同一项：不区分大小写的文件系统上，`a` 和 `A` 就是同一项。
///
/// 区分大小写的文件系统上它们是两个文件，把其中一个改成另一个的名字会覆盖对方。没有
/// 设备号和文件号可比时只比较名字，只有大小写不同就返回 `true`，由 [`rename_case`] 再确认。
fn same_entry(a: &Path, b: &Path) -> bool {
    let metadata = winc_backend::fs::symlink_metadata;
    let (Ok(x), Ok(y)) = (metadata(a), metadata(b)) else {
        return false;
    };
    if let (Some(x), Some(y)) = (x.unix, y.unix) {
        return (x.dev, x.ino) == (y.dev, y.ino);
    }
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    a.parent() == b.parent() && lower(a) == lower(b)
}

/// 按 `order` 对同一目录中的各项排序：目录始终在前。
///
/// - [`TreeSortOrder::Name`]：同类按名称自然排序（[`natural_cmp`]）。
/// - [`TreeSortOrder::Modified`]：同类按修改时间倒序（最近修改的在前），缺少修改时间的排在后面，
///   时间相同时按名称自然排序。
/// - [`TreeSortOrder::Type`]：目录按名称自然排序，文件按扩展名（不区分大小写）分组，没有扩展名的
///   一组排在最前，同组按名称自然排序。
pub fn sort_entries(entries: &mut [DirEntry], order: TreeSortOrder) {
    entries.sort_by(|a, b| {
        (a.kind != EntryKind::Dir)
            .cmp(&(b.kind != EntryKind::Dir))
            .then_with(|| match order {
                TreeSortOrder::Name => natural_cmp(&a.name, &b.name),
                TreeSortOrder::Modified => b
                    .modified
                    .cmp(&a.modified)
                    .then_with(|| natural_cmp(&a.name, &b.name)),
                TreeSortOrder::Type if a.kind == EntryKind::Dir => natural_cmp(&a.name, &b.name),
                TreeSortOrder::Type => extension_cmp(extension(&a.name), extension(&b.name))
                    .then_with(|| natural_cmp(&a.name, &b.name)),
            })
    });
}

/// 返回文件名 `name` 的扩展名：最后一个 `.` 之后的部分。没有 `.`，或以 `.` 开头且没有其他
/// `.` 的名字（如 `.gitignore`）没有扩展名，返回空串。
fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

/// 比较两个扩展名：按自然顺序（空扩展名排在最前），只有大小写不同时视为相同，由文件名决定顺序。
fn extension_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    if a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
    {
        std::cmp::Ordering::Equal
    } else {
        natural_cmp(a, b)
    }
}

/// 读取目录的直接子项：跳过排除的条目（[`winc_search::rules_for`]），目录在前，同类按名字
/// 自然排序（见
/// [`natural_cmp`]）。
///
/// # Errors
///
/// 目录不存在或没有读权限时返回对应的 `std::io::Error`。
pub fn list_dir(dir: &Path) -> io::Result<Vec<DirEntry>> {
    list_dir_with(dir, Listing::default())
}

/// 按 `listing` 读取目录的直接子项：跳过排除的条目，目录始终在前。
///
/// 符号链接指向的是否为目录，以及要用元数据时（[`Listing::metadata`]）各项的修改时间和文件的
/// 大小一次批量查询，远端的目录只需一次往返。读不到元数据的项仍保留，按修改时间排序时排在有
/// 修改时间的同类项之后。
///
/// # Errors
///
/// 目录不存在或没有读权限时返回对应的 `std::io::Error`。
pub fn list_dir_with(dir: &Path, listing: Listing) -> io::Result<Vec<DirEntry>> {
    let (_, rules) = winc_search::rules_for(dir);
    let mut children: Vec<DirEntry> = winc_backend::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            // 远端的名字在虚拟路径中经过转义（见 `winc_backend::join`）：显示、排序和排除规则都按
            // 远端的写法。
            let name = (crate::file_name(&path)).map_or_else(
                || entry.name.to_string_lossy().into_owned(),
                Cow::into_owned,
            );
            let kind = match entry.kind.is_dir() {
                true => EntryKind::Dir,
                false => EntryKind::File,
            };
            // 符号链接指向的是否为目录在下面查询，之后再按规则排除。
            let symlink = entry.kind.is_symlink();
            if !symlink && rules.excludes_child(dir, &name, kind == EntryKind::Dir) {
                return None;
            }
            Some(DirEntry {
                path,
                name,
                kind,
                symlink,
                modified: None,
                size: None,
            })
        })
        .collect();

    // 不要元数据时只查询符号链接。
    let queried = |entry: &DirEntry| entry.symlink || listing.metadata();
    let paths: Vec<&Path> = (children.iter())
        .filter(|entry| queried(entry))
        .map(|entry| entry.path.as_path())
        .collect();
    let mut metadata = winc_backend::fs::metadata_many(&paths).into_iter();
    children.retain_mut(|entry| {
        if !queried(entry) {
            return true;
        }
        let meta = metadata.next().and_then(Result::ok);
        if entry.symlink {
            let is_dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
            if rules.excludes_child(dir, &entry.name, is_dir) {
                return false;
            }
            if is_dir {
                entry.kind = EntryKind::Dir;
            }
        }
        if let Some(meta) = meta.filter(|_| listing.metadata()) {
            entry.modified = meta.modified;
            entry.size = (entry.kind == EntryKind::File).then_some(meta.len);
        }
        true
    });

    sort_entries(&mut children, listing.order);
    Ok(children)
}

mod folders;
pub use folders::FolderLinks;
use folders::folder_path;
pub(crate) use folders::{folder_prefixes, labelled_path};
pub use winc_search::natural_cmp;
pub(crate) use winc_search::{is_listed_file, walker};
mod fetch;
pub use fetch::{DirFetch, DirFetched, Expansion};
mod scan;
pub use scan::{DirListing, DirScan};

#[cfg(test)]
mod tests;
