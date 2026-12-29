//! 窗口内绘制的菜单：没有系统菜单可用时（macOS 以外的平台，以及没有窗口的测试中），
//! 右键菜单和按钮菜单在窗口里画出来，由应用自己处理悬停、点击和按键。
//!
//! 菜单项从 [`MenuEntry`] 生成，编号与系统菜单相同，选中后按编号找回命令，交给
//! [`App::run_menu_command`]；状态栏路径的目录菜单例外，各行是文件和目录
//! （[`PopupRow::Entry`]），目录停留时才读内容。只有命令的菜单可以键入文字筛选（见
//! [`PopupMenu::query`]），语言、编码这类长列表不必逐行移动。

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use winit::event::{KeyEvent, MouseButton};
use winit::keyboard::{Key, NamedKey};

use winc_i18n::t;

use super::*;
use crate::app::status::breadcrumb::{FolderEntry, folder_entries};

/// 顶部横排图标网格每行的列数。
pub(crate) const GRID_COLS: usize = 6;

/// 共 `count` 格的网格中，在第 `cell` 格按 ↓ 到达的格：正下方有格时为那一格，正下方没有但还有
/// 下一行时为最后一格。已在最后一行时为 `None`，由调用方离开网格。
pub(crate) fn grid_below(cell: usize, count: usize) -> Option<usize> {
    if cell + GRID_COLS < count {
        Some(cell + GRID_COLS)
    } else if cell / GRID_COLS < (count - 1) / GRID_COLS {
        Some(count - 1)
    } else {
        None
    }
}

/// 从网格下方按 ↑ 回到共 `count` 格的网格时停的格：最后一行的第 `column` 列，这一行没有该列时
/// 为最后一格。
pub(crate) fn grid_from_below(column: usize, count: usize) -> usize {
    ((count - 1) / GRID_COLS * GRID_COLS + column).min(count - 1)
}

/// 图标网格中的一个按钮。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PopupCell {
    /// 标题（悬停时作为提示文字显示）。
    pub label: MenuLabel,
    /// 图标。
    pub icon: Option<MenuIcon>,
    /// 是否匹配当前块的激活状态。
    pub checked: bool,
    /// 编号（同系统菜单的 tag）。
    pub tag: isize,
}

/// 菜单中的一行。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PopupRow {
    /// 分隔线。
    Separator,
    /// 分组标题，不能选中。
    Header(String),
    /// 一条命令：文字、左边的图标、快捷键的显示文字、是否可用、是否打勾、是否为可以打勾的选项
    /// 或开关、是否危险样式、编号（同系统菜单的 tag）、文字是否为字体名（见 [`FontSamples`]）。
    Item {
        label: MenuLabel,
        icon: Option<MenuIcon>,
        key: String,
        enabled: bool,
        checked: bool,
        checkable: bool,
        danger: bool,
        tag: isize,
        font: bool,
    },
    /// 顶部横排图标网格。
    Grid(Vec<PopupCell>),
    /// 子菜单：标题、图标、是否打勾、子项。
    Submenu {
        label: MenuLabel,
        icon: Option<MenuIcon>,
        checked: bool,
        rows: Vec<PopupRow>,
    },
    /// 目录菜单中的一个文件或目录，含名字、路径、是否目录、是否打勾。
    ///
    /// 打勾表示当前文件及其各级上层目录。目录停留时展开内容，文件选中时打开。
    Entry {
        name: String,
        path: PathBuf,
        dir: bool,
        checked: bool,
    },
    /// 筛选时第一行写出键入的文字，前面是搜索图标；不能选中。
    Query(String),
    /// 分组标题：运行配置下拉里那行大写小标签，不能悬停也不能选中。
    Section(String),
    /// 运行配置下拉里的一条配置：类型图标、名字、跑着时的小绿点，行尾是悬停或选中时
    /// 出现的运行/停止按钮。`tag` 是「选中这条配置」对应的命令号，`index` 是它在运行配置列表
    /// 里的下标（行尾按钮直接按它启动、停止）。
    #[allow(
        dead_code,
        reason = "运行配置下拉行保留绘制与筛选，当前菜单走通用条目构造"
    )]
    Run(RunRow),
    /// 顶栏项目切换器「已打开」分组里的一项：项目头像、名字、运行/未保存圆点，行悬停时右侧出现
    /// 关闭按钮。
    Project(ProjectRow),
    /// 顶栏项目切换器「最近项目」分组里的一项：项目头像、名字，行悬停时右侧出现移除按钮。
    RecentProject(RecentProjectRow),
    /// 顶栏项目切换器底部的一条操作：添加文件夹、关闭项目、更多项目操作。
    ProjectAction(ProjectActionRow),
    /// 顶栏项目切换器里的说明文字（例如最近列表为空时的「暂无打开记录」），不能选中。
    ProjectNote(String),
}

/// 顶栏项目切换器里一个已打开项目（对应一个应用窗口）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRow {
    /// 对应窗口的编号。
    pub key: crate::winc::WindowKey,
    /// 显示名（目录名）。
    pub name: String,
    /// 项目根路径（同时用于头像渐变配色）。
    pub root: PathBuf,
    /// 该项目有存活的终端标签或正在运行的任务。
    pub running: bool,
    /// 该项目有未保存的文档。
    pub dirty: bool,
    /// 是否为当前窗口打开的项目。
    pub current: bool,
}

/// 顶栏项目切换器「最近项目」里的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecentProjectRow {
    /// 显示名。
    pub name: String,
    /// 最近打开的目录或项目文件。
    pub path: PathBuf,
}

/// 顶栏项目切换器底部的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProjectAction {
    /// 选择目录并在新窗口（或已有窗口）中打开。
    AddFolder,
    /// 关闭当前窗口的项目（回到开始页）。
    CloseProject,
    /// 更多项目操作：打开项目菜单（附加目录、项目文件、重命名组等）。
    More,
}

/// 顶栏项目切换器底部的一条操作行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectActionRow {
    /// 显示文字。
    pub label: String,
    /// 执行的操作。
    pub action: ProjectAction,
}

/// 点中项目切换器里行尾关闭/移除按钮时的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PopupClose {
    /// 关闭某个已打开项目（其窗口编号）。
    Project(crate::winc::WindowKey),
    /// 从最近列表移除某个目录或项目文件。
    Recent(PathBuf),
}

/// [`PopupRow::Run`] 的内容。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunRow {
    /// 配置名（显示名）。
    pub label: String,
    /// 配置的命令行；筛选时也按它匹配。
    pub command: String,
    /// 类型图标与它的颜色分组。
    pub kind: crate::app::terminal::run::RunIconKind,
    /// Java 配置对应的主类源文件：有则画 Java 类型图标。
    pub java_file: Option<std::path::PathBuf>,
    /// 这条配置现在有没有进程在跑。
    pub running: bool,
    /// 这条是否为当前选中的配置，选中时铺底色、不打勾。
    pub selected: bool,
    /// 可以选中与运行；本机缺工具的条目只列出。
    pub enabled: bool,
    /// 「选中这条配置」的命令号。
    pub tag: isize,
    /// 这条配置在运行配置列表里的下标。
    pub index: usize,
}

impl PopupRow {
    /// 是否可以悬停和选中；分隔线、分组标题和不可用的命令返回 `false`。
    pub(crate) fn selectable(&self) -> bool {
        match self {
            PopupRow::Separator
            | PopupRow::Header(_)
            | PopupRow::Query(_)
            | PopupRow::Section(_)
            | PopupRow::ProjectNote(_) => false,
            PopupRow::Item { enabled, .. } | PopupRow::Run(RunRow { enabled, .. }) => *enabled,
            PopupRow::Grid(cells) => !cells.is_empty(),
            PopupRow::Submenu { .. }
            | PopupRow::Entry { .. }
            | PopupRow::Project(_)
            | PopupRow::RecentProject(_)
            | PopupRow::ProjectAction(_) => true,
        }
    }

    /// 是否在停留时展开子菜单：子菜单行和目录行返回 `true`。
    fn expands(&self) -> bool {
        matches!(
            self,
            PopupRow::Submenu { .. } | PopupRow::Entry { dir: true, .. }
        )
    }
}

/// 打开着的一级菜单：最外层的菜单，或者展开的子菜单。
#[derive(Debug, Clone, Default)]
pub(crate) struct PopupLevel {
    /// 各行。
    pub rows: Vec<PopupRow>,
    /// 子菜单展开自哪一行（上一级菜单里的下标）；最外层为 `None`。
    pub parent: Option<usize>,
    /// 鼠标或键盘停在的那一行。
    pub hover: Option<usize>,
    /// 停在 [`PopupRow::Grid`] 行时，具体悬停或选中的格下标。
    pub hover_cell: Option<usize>,
    /// 按 ↓ 离开网格时所在的列，按 ↑ 回到网格时回到这一列。
    pub grid_column: usize,
    /// 内容比菜单高时向下滚动的距离（逻辑像素）。
    pub scroll: f32,
    /// 绘制时记下的外框；还没有绘制过时为空。
    pub rect: Rect,
    /// 绘制时记下的列表可见区（已扣掉筛选框与底部动作条）；用于键盘滚动把行完整露出来。
    pub view: Rect,
    /// 绘制时记下的各行位置（已减去滚动距离），与 `rows` 一一对应。
    pub row_rects: Vec<Rect>,
    /// 绘制时记下的网格各格位置：`(行下标, 格下标, 矩形)`。
    pub cell_rects: Vec<(usize, usize, Rect)>,
    /// 绘制时记下的运行配置行行尾按钮：`(行下标, 是否为停止, 矩形)`。
    pub action_rects: Vec<(usize, bool, Rect)>,
    /// 绘制时记下的运行配置行行尾那颗 `⋯`：`(行下标, 矩形)`。
    pub menu_rects: Vec<(usize, Rect)>,
    /// 绘制时记下的底部动作条按钮：`(动作号, 矩形)`。
    pub footer_rects: Vec<(u8, Rect)>,
    /// 绘制时记下的项目切换器行尾关闭/移除按钮：`(行下标, 矩形)`。只在行悬停时记下。
    pub close_rects: Vec<(usize, Rect)>,
    /// 内容的总高度（逻辑像素），绘制时记下，滚动时限制范围。
    pub content: f32,
    /// 目录菜单：尚未读好的远端目录，以及是否已在后台读取；读好后换上各行。
    pub loading: Option<(PathBuf, bool)>,
    /// 顶部固定筛选框占用的高度（逻辑像素）；绘制时记下，行位置和滚动可见区从它下面算。
    pub header: f32,
}

impl PopupLevel {
    /// 换上各行 `rows`，清除按原来的各行记下的位置，下一次绘制时重新记下。
    fn set_rows(&mut self, rows: Vec<PopupRow>) {
        self.rows = rows;
        self.row_rects.clear();
        self.cell_rects.clear();
    }
}

/// 窗口内绘制的菜单。
#[derive(Debug, Clone)]
pub(crate) struct PopupMenu {
    /// 打开着的各级菜单，第 0 级是弹出的菜单。
    pub levels: Vec<PopupLevel>,
    /// 弹出的位置：菜单的左上角；`right_aligned` 时是右上角。
    pub at: (f32, f32),
    /// 菜单向左展开（拆分按钮、标签列表的菜单）。
    pub right_aligned: bool,
    /// 第一级菜单的最小宽度（逻辑像素）；没有要求时为 0。
    pub min_width: f32,
    /// 第一级菜单项文字的起点横坐标（逻辑像素）：设置时菜单按文字的缩进左移，文字对准此处，
    /// `at` 只决定纵向的位置；见 [`App::align_popup`]。
    pub text_x: Option<f32>,
    /// 菜单所附的一行的上下边界（逻辑像素）：设置时菜单的细边框外沿落在该行的下边界，下方放不下
    /// 时落在上边界，不遮挡该行，也不切过相邻一行字形的中部；两边都放不下时放在空间较大的一边，
    /// 菜单限在这一边的高度内滚动。见 [`App::align_popup`]；状态栏的菜单附在整个状态栏上。
    pub line: Option<(f32, f32)>,
    /// 菜单外框下沿的纵坐标（逻辑像素）：设置时菜单放在这条线上方，上方放不下时按 `at` 和
    /// `line` 的规则放置。
    pub above: Option<f32>,
    /// 目录菜单：当前文件的路径，展开目录时据此给它的各级上层目录打勾；其他菜单为 `None`。
    pub current: Option<PathBuf>,
    /// 键入的筛选文字；没有筛选时为空。
    ///
    /// 只在第一级各行全是命令（没有子菜单、目录项）时筛选：按名称不区分大小写地匹配，名称以
    /// 键入的文字开头的排在前面，其余保持原来的顺序。
    pub query: String,
    /// 顶部常驻一个筛选输入框（用于运行配置下拉），而不是等键入后才显示当前筛选行。
    pub search_box: bool,
    /// 第一级菜单的最大高度（逻辑像素）：超过时在菜单里滚动。没有要求时为 `None`。
    pub max_height: Option<f32>,
    /// 运行配置下拉底部的动作条：`(动作号, 文字)`，横排一行、常驻不滚动。
    /// 动作号 0 是「编辑程序配置」，1 是「重新识别」。
    pub run_footer: Vec<(u8, String)>,
    /// 弹层使用 6+1 的内边距和行左右留白：顶栏项目切换器使用；行矩形已扣掉卡片内边距。
    pub popover: bool,
    /// 是否为顶栏项目切换器（不自绘菜单项，也不启用键入筛选；打开期间随已打开项目变化刷新）。
    pub project_picker: bool,
    /// 字体菜单中已读出的字体名。
    pub fonts: FontSamples,
    /// 开始筛选前第一级的全部行；没有筛选时为 `None`。
    all: Option<Vec<PopupRow>>,
    /// 鼠标按下时命中的可执行项 `(按键, 层级, 行下标, 网格格下标)`，松开时仍在同一项才执行。
    pressed: Option<(MouseButton, usize, usize, Option<usize>)>,
}

impl PopupMenu {
    /// 由第一级菜单的各行 `rows` 创建。
    ///
    /// `at` 是弹出位置，`right_aligned` 时是菜单的右上角。
    pub(crate) fn new(rows: Vec<PopupRow>, at: (f32, f32), right_aligned: bool) -> PopupMenu {
        PopupMenu {
            levels: vec![PopupLevel {
                rows,
                ..PopupLevel::default()
            }],
            at,
            right_aligned,
            min_width: 0.0,
            text_x: None,
            line: None,
            above: None,
            current: None,
            query: String::new(),
            search_box: false,
            max_height: None,
            run_footer: Vec::new(),
            popover: false,
            project_picker: false,
            fonts: FontSamples::default(),
            all: None,
            pressed: None,
        }
    }

    /// 换上第一级菜单的各行：收起子菜单，正在筛选时按新的各行重新筛选。
    ///
    /// 停留的一行按名称找到新的位置（名称相同的几行再比较小字），不再列出时取消停留，正在筛选时
    /// 改为停在第一个能选的行上。指针 `(x, y)` 就在停留的一行上时位置不变，与点击的一行一致。
    pub(crate) fn replace_rows(&mut self, rows: Vec<PopupRow>, (x, y): (f32, f32)) {
        fn label(row: &PopupRow) -> Option<&MenuLabel> {
            match row {
                PopupRow::Item { label, .. } => Some(label),
                _ => None,
            }
        }
        self.pressed = None;
        let hover = self.levels[0].hover;
        let kept = hover
            .filter(|_| self.hit(x, y) != Some((0, hover)))
            .and_then(|row| label(self.levels[0].rows.get(row)?))
            .cloned();
        let find = |rows: &[PopupRow]| {
            let kept = kept.as_ref()?;
            let named = |row: &PopupRow| {
                row.selectable() && label(row).is_some_and(|l| l.title == kept.title)
            };
            let same = |row: &PopupRow| label(row).is_some_and(|l| l.subtitle == kept.subtitle);
            (rows.iter().position(|row| named(row) && same(row)))
                .or_else(|| rows.iter().position(named))
        };
        self.levels.truncate(1);
        let level = &mut self.levels[0];
        if self.query.is_empty() {
            level.hover = match kept {
                Some(_) => find(&rows),
                None => hover.filter(|&row| rows.get(row).is_some_and(PopupRow::selectable)),
            };
            level.set_rows(rows);
        } else {
            self.all = Some(rows);
            let query = std::mem::take(&mut self.query);
            self.set_query(query);
            let level = &mut self.levels[0];
            level.hover = find(&level.rows).or(level.hover);
        }
    }

    /// 第 `level` 级菜单筛选前的全部行；没有筛选时即该级的各行。
    ///
    /// 菜单的版式（是否留出打勾的一列）按全部行决定，筛选时各行不左右移动。
    pub(crate) fn unfiltered(&self, level: usize) -> &[PopupRow] {
        match (level, &self.all) {
            (0, Some(all)) => all,
            _ => self.levels.get(level).map_or(&[], |level| &level.rows),
        }
    }

    /// 是否可以键入文字筛选：不是目录菜单、不是项目切换器，只展开着第一级，且其中没有子菜单或图标网格。
    fn filterable(&self) -> bool {
        let rows = self.all.as_ref().unwrap_or(&self.levels[0].rows);
        !self.project_picker
            && self.current.is_none()
            && self.levels.len() == 1
            && !(rows.iter()).any(|r| {
                matches!(
                    r,
                    PopupRow::Submenu { .. } | PopupRow::Entry { .. } | PopupRow::Grid(_)
                )
            })
    }

    /// 把筛选文字换成 `query`，按它重新列出第一级的各行，停在第一个能选的行上。
    ///
    /// 第一次筛选时把菜单固定在当前的位置和宽度：列出的行变少时菜单不移动、不变窄。
    fn set_query(&mut self, query: String) {
        self.pressed = None;
        if self.all.is_none() {
            let rect = self.levels[0].rect;
            if rect.w > 0.0 {
                (self.at, self.min_width) = ((rect.x, rect.y), rect.w);
                self.right_aligned = false;
                (self.text_x, self.line) = (None, None);
            }
            self.all = Some(self.levels[0].rows.clone());
        }
        let all = self.all.as_deref().unwrap_or_default();
        let include_query = !self.search_box;
        let rows = if query.is_empty() {
            let rows = all.to_vec();
            self.all = None;
            rows
        } else {
            filtered(all, &query, include_query)
        };
        self.query = query;
        let level = &mut self.levels[0];
        level.set_rows(rows);
        level.scroll = 0.0;
        level.hover = level.rows.iter().position(PopupRow::selectable);
    }
}

/// `all` 中名称含有 `query`（不区分大小写）的命令，前面加一行写出键入的文字；名称以 `query`
/// 开头的排在前面。没有匹配时在键入的文字下面写一行不可选的说明。
fn filtered(all: &[PopupRow], typed: &str, include_query: bool) -> Vec<PopupRow> {
    let query = typed.to_lowercase();
    let mut rows = Vec::new();
    let mut matched = false;
    if include_query {
        rows.push(PopupRow::Query(typed.to_owned()));
    }
    // 分组标题只在它下面还有匹配的配置时留下；配置下拉底部那两条命令始终留着。
    let mut section: Option<&PopupRow> = None;
    for row in all {
        match row {
            PopupRow::Section(_) => section = Some(row),
            PopupRow::Run(run)
                if run.label.to_lowercase().contains(&query)
                    || run.command.to_lowercase().contains(&query) =>
            {
                if let Some(section) = section.take() {
                    rows.push(section.clone());
                }
                rows.push(row.clone());
                matched = true;
            }
            PopupRow::Run(_) => {}
            PopupRow::Item { label, .. } => {
                let title = label.title.to_lowercase();
                if title.contains(&query) {
                    if let Some(section) = section.take() {
                        rows.push(section.clone());
                    }
                    rows.push(row.clone());
                    matched = true;
                }
            }
            _ => {}
        }
    }
    if !matched {
        rows.push(PopupRow::Item {
            label: MenuLabel::plain(t!("menu-filter-no-match")),
            icon: None,
            key: String::new(),
            enabled: false,
            checked: false,
            checkable: false,
            danger: false,
            tag: 0,
            font: false,
        });
    }
    rows
}

impl PopupMenu {
    /// 返回点 `(x, y)` 落在第几级菜单的第几行，行号是该级 `rows` 的下标。
    ///
    /// 落在菜单的空白处（上下边距）时行号为 `None`；不在任何一级菜单上时返回 `None`。
    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<(usize, Option<usize>)> {
        // 后展开的子菜单压在上面，先查。
        self.levels.iter().enumerate().rev().find_map(|(l, level)| {
            if !level.rect.contains(x, y) {
                return None;
            }
            let row = level.row_rects.iter().position(|r| {
                r.contains(x, y) && r.y >= level.rect.y && r.bottom() <= level.rect.bottom() + 0.5
            });
            Some((l, row))
        })
    }

    /// 返回点 `(x, y)` 落在第 `level` 级菜单第 `row` 行（网格行）的第几格。
    pub(crate) fn hit_cell(&self, level: usize, row: usize, x: f32, y: f32) -> Option<usize> {
        let level = self.levels.get(level)?;
        level
            .cell_rects
            .iter()
            .find(|(r, _, rect)| {
                *r == row
                    && rect.contains(x, y)
                    && rect.y >= level.rect.y
                    && rect.bottom() <= level.rect.bottom() + 0.5
            })
            .map(|(_, c, _)| *c)
    }

    /// 返回点 `(x, y)` 落在运行配置行行尾按钮上的位置：`(运行配置下标, 是否停止)`。
    ///
    /// 行尾按钮只在悬停或选中的那一行上出现，点它启动或停止那条配置，不选中这一行。
    pub(crate) fn hit_run_action(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        self.levels.iter().rev().find_map(|level| {
            level.action_rects.iter().find_map(|(row, stop, rect)| {
                (rect.contains(x, y)
                    && rect.y >= level.rect.y
                    && rect.bottom() <= level.rect.bottom() + 0.5)
                    .then(|| match level.rows.get(*row) {
                        Some(PopupRow::Run(run)) => Some((run.index, *stop)),
                        _ => None,
                    })?
            })
        })
    }

    /// 返回点 `(x, y)` 落在运行配置行行尾那颗 `⋯` 上时的行下标。
    ///
    /// Forge 那颗 `⋯` 展开的是这一行的动作菜单；Winc 只有「编辑程序配置」一个动作，
    /// 点它直接打开配置编辑器。
    pub(crate) fn hit_more(&self, x: f32, y: f32) -> Option<usize> {
        self.levels.iter().rev().find_map(|level| {
            level.menu_rects.iter().find_map(|(row, rect)| {
                (rect.contains(x, y)
                    && rect.y >= level.rect.y
                    && rect.bottom() <= level.rect.bottom() + 0.5)
                    .then_some(*row)
            })
        })
    }

    /// 返回点 `(x, y)` 落在底部动作条第几颗按钮上（动作号，见 [`PopupMenu::run_footer`]）。
    pub(crate) fn hit_footer(&self, x: f32, y: f32) -> Option<u8> {
        self.levels.iter().rev().find_map(|level| {
            level
                .footer_rects
                .iter()
                .find(|(_, rect)| rect.contains(x, y))
                .map(|(action, _)| *action)
        })
    }

    /// 返回点 `(x, y)` 落在项目切换器某行行尾的关闭/移除按钮上时的目标。
    pub(crate) fn hit_project_close(&self, x: f32, y: f32) -> Option<PopupClose> {
        self.levels.iter().rev().find_map(|level| {
            level.close_rects.iter().find_map(|(row, rect)| {
                (rect.contains(x, y)
                    && rect.y >= level.rect.y
                    && rect.bottom() <= level.rect.bottom() + 0.5)
                    .then(|| match level.rows.get(*row)? {
                        PopupRow::Project(project) => Some(PopupClose::Project(project.key)),
                        PopupRow::RecentProject(recent) => {
                            Some(PopupClose::Recent(recent.path.clone()))
                        }
                        _ => None,
                    })
                    .flatten()
            })
        })
    }

    /// 返回 `(level, row)` 在 `(x, y)` 处命中的可执行项 `(网格格下标, 动作)`；子菜单、分隔线或禁用项返回 `None`。
    fn hit_action(
        &self,
        level: usize,
        row: usize,
        x: f32,
        y: f32,
    ) -> Option<(Option<usize>, Outcome)> {
        match self.levels.get(level)?.rows.get(row)? {
            PopupRow::Item {
                enabled: true, tag, ..
            } => Some((None, Outcome::Choose(*tag))),
            PopupRow::Grid(cells) => {
                let ci = self.hit_cell(level, row, x, y)?;
                Some((Some(ci), Outcome::Choose(cells.get(ci)?.tag)))
            }
            PopupRow::Entry {
                path, dir: false, ..
            } => Some((None, Outcome::Open(path.clone()))),
            PopupRow::Run(run) if run.enabled => Some((None, Outcome::Choose(run.tag))),
            PopupRow::Project(project) => Some((None, Outcome::FocusProject(project.key))),
            PopupRow::RecentProject(recent) => {
                Some((None, Outcome::OpenRecentProject(recent.path.clone())))
            }
            PopupRow::ProjectAction(action) => Some((None, Outcome::ProjectAction(action.action))),
            _ => None,
        }
    }

    /// 停在第 `level` 级的第 `row` 行：更深的子菜单收起；这一行是子菜单时展开它。
    fn hover(&mut self, level: usize, row: Option<usize>) {
        self.levels.truncate(level + 1);
        let current = &mut self.levels[level];
        current.hover = row.filter(|&r| current.rows[r].selectable());
        current.hover_cell = None;
        let Some(r) = current.hover else {
            return;
        };
        let level = match &current.rows[r] {
            PopupRow::Submenu { rows, .. } => PopupLevel {
                rows: rows.clone(),
                ..PopupLevel::default()
            },
            PopupRow::Entry {
                path, dir: true, ..
            } => folder_level(path),
            _ => return,
        };
        self.levels.push(PopupLevel {
            parent: Some(r),
            ..level
        });
    }

    /// 在最深一级菜单中把停着的行移到上一个或下一个能选的行，越过两端时绕回。
    fn step(&mut self, down: bool) {
        let level = self.levels.len() - 1;
        let current = &self.levels[level];
        let n = current.rows.len();
        if n == 0 {
            return;
        }
        let start = current.hover;
        let mut i = start.unwrap_or(if down { n - 1 } else { 0 });
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if current.rows[i].selectable() {
                break;
            }
        }
        if current.rows[i].selectable() {
            let cell = match &current.rows[i] {
                PopupRow::Grid(cells) if !cells.is_empty() => {
                    if down {
                        Some(0)
                    } else {
                        Some(grid_from_below(current.grid_column, cells.len()))
                    }
                }
                _ => None,
            };
            self.levels[level].hover = Some(i);
            self.levels[level].hover_cell = cell;
            self.reveal(level, i);
        }
    }

    /// 滚动第 `level` 级菜单，使第 `row` 行完整露出来。
    fn reveal(&mut self, level: usize, row: usize) {
        let level = &mut self.levels[level];
        let (Some(rect), true) = (level.row_rects.get(row), level.rect.h > 0.0) else {
            return;
        };
        // 列表可见区由绘制时记下（运行配置下拉带底部动作条，可见底边在动作条上方）。
        let (top, bottom) = if level.view.h > 0.0 {
            (level.view.y, level.view.bottom())
        } else {
            (
                level.rect.y + POPUP_PAD + level.header,
                level.rect.bottom() - POPUP_PAD,
            )
        };
        if rect.y < top {
            level.scroll -= top - rect.y;
        } else if rect.bottom() > bottom {
            level.scroll += rect.bottom() - bottom;
        }
        level.scroll = level.scroll.max(0.0);
    }
}

/// 菜单上下的内边距（逻辑像素）：菜单外框与第一行、最后一行之间各留出的空隙。
pub(crate) const POPUP_PAD: f32 = 5.0;
/// 左边打勾那一列的宽度（逻辑像素）：勾选标记宽 9、中心距列首 13，其余是与菜单外框的空隙。
pub(crate) const CHECK_COLUMN: f32 = 24.0;
/// 有图标的菜单中图标那一列的宽度（逻辑像素）：最宽的图标位 16，加上到文字的间距。
pub(crate) const ICON_COLUMN: f32 = 22.0;

/// 返回目录菜单中目录 `dir` 的一级菜单：先只有一行「正在读取…」，由
/// [`App::load_folder_levels`] 在后台读取。
pub(crate) fn folder_level(dir: &Path) -> PopupLevel {
    let note = FolderEntry::Note(t!("workspace-picker-remote-loading").to_owned());
    PopupLevel {
        rows: entry_rows(vec![note]),
        loading: Some((dir.to_path_buf(), false)),
        ..PopupLevel::default()
    }
}

/// 把目录菜单的菜单项 `entries` 换成窗口内菜单的各行。
fn entry_rows(entries: Vec<FolderEntry>) -> Vec<PopupRow> {
    use winc_editor::EntryKind;
    entries
        .into_iter()
        .map(|entry| match entry {
            FolderEntry::Item {
                name,
                path,
                kind,
                checked,
            } => PopupRow::Entry {
                name,
                path,
                dir: kind == EntryKind::Dir,
                checked,
            },
            FolderEntry::Separator => PopupRow::Separator,
            FolderEntry::Note(note) => PopupRow::Item {
                label: MenuLabel::plain(&note),
                icon: None,
                key: String::new(),
                enabled: false,
                checked: false,
                checkable: false,
                danger: false,
                tag: 0,
                font: false,
            },
        })
        .collect()
}

impl App {
    /// 在后台读取目录菜单中尚未读取的目录，读好后发送 [`UserEvent::FolderListed`]。
    pub(in crate::app) fn load_folder_levels(&mut self) {
        let Some(popup) = self.popup_mut() else {
            return;
        };
        let Some(current) = popup.current.clone() else {
            return;
        };
        let waiting = popup.levels.iter_mut().filter_map(|level| {
            let (dir, asked) = level.loading.as_mut().filter(|(_, asked)| !asked)?;
            *asked = true;
            Some(dir.clone())
        });
        for dir in waiting.collect::<Vec<_>>() {
            let (listed, current) = (Arc::clone(&self.status.folders), current.clone());
            self.spawn_blocking_then(UserEvent::FolderListed, move || {
                let entries = folder_entries(&dir, &current);
                let mut listed = listed.lock().unwrap_or_else(PoisonError::into_inner);
                listed.push((dir, entries));
            });
        }
    }

    /// 收下后台读好的目录，换上还在等它的那一级菜单的各行。
    pub(in crate::app) fn poll_folder_levels(&mut self) {
        let listed = std::mem::take(
            &mut *(self.status.folders.lock()).unwrap_or_else(PoisonError::into_inner),
        );
        #[cfg(target_os = "macos")]
        let listed = self.show_crumb_menu(listed);
        let Some(popup) = self.popup_mut() else {
            return;
        };
        for (dir, entries) in listed {
            let waiting = |level: &&mut PopupLevel| {
                level.loading.as_ref().is_some_and(|(path, _)| *path == dir)
            };
            if let Some(level) = popup.levels.iter_mut().find(waiting) {
                level.set_rows(entry_rows(entries));
                level.loading = None;
            }
        }
        self.request_redraw();
    }

    /// 把菜单项 `entries` 变成窗口内菜单的各行；`numbered` 是已经编到的号。
    ///
    /// 编号方式与 [`MenuEntry::command_at`] 相同，因此选中后按编号就能找回命令。
    pub(in crate::app) fn popup_rows(
        &mut self,
        entries: &[MenuEntry],
        context: Context,
        numbered: &mut isize,
    ) -> Vec<PopupRow> {
        let mut rows = Vec::new();
        for entry in entries {
            match entry {
                MenuEntry::Item(command, enabled) => {
                    *numbered += 1;
                    let key = command
                        .shortcut(context)
                        .map(|s| s.label(winc_keymap::Os::CURRENT))
                        .unwrap_or_default();
                    let check = self.menu_check(*command);
                    let danger = matches!(command, MenuCommand::MarkdownBlock(BlockOp::Delete));
                    rows.push(PopupRow::Item {
                        label: self.menu_label(*command),
                        icon: self.menu_icon_kind(*command),
                        key,
                        enabled: *enabled,
                        checked: check == Some(true),
                        checkable: check.is_some(),
                        danger,
                        tag: *numbered,
                        font: matches!(
                            command,
                            MenuCommand::Font(_) | MenuCommand::FallbackFont(_)
                        ),
                    });
                }
                MenuEntry::Grid(commands) => {
                    let cells = commands
                        .iter()
                        .map(|&command| {
                            *numbered += 1;
                            PopupCell {
                                label: self.menu_label(command),
                                icon: self.menu_icon_kind(command),
                                checked: self.menu_check(command) == Some(true),
                                tag: *numbered,
                            }
                        })
                        .collect();
                    rows.push(PopupRow::Grid(cells));
                }
                // 按住 `⌥` 才出现的备选项不显示，只占一个编号。
                MenuEntry::Alternate(..) => *numbered += 1,
                MenuEntry::Submenu(title, items) => {
                    let children = self.popup_rows(items, context, numbered);
                    rows.push(PopupRow::Submenu {
                        label: self.submenu_label(title, items),
                        icon: self.submenu_icon(items),
                        checked: false,
                        rows: children,
                    });
                }
                MenuEntry::Header(title) => {
                    rows.push(PopupRow::Header(title.clone()));
                }
                MenuEntry::Separator => {
                    // 开头、结尾和连着的分隔线不画。
                    if rows.last().is_some_and(|r| *r != PopupRow::Separator) {
                        rows.push(PopupRow::Separator);
                    }
                }
            }
        }
        if rows.last() == Some(&PopupRow::Separator) {
            rows.pop();
        }
        rows
    }

    /// 窗口内的菜单。
    pub(crate) fn popup(&self) -> Option<&PopupMenu> {
        self.overlays.context_menu.as_ref()?.popup.as_ref()
    }

    fn popup_mut(&mut self) -> Option<&mut PopupMenu> {
        self.overlays.context_menu.as_mut()?.popup.as_mut()
    }

    /// 让窗口内菜单的菜单项文字从横坐标 `text_x`（逻辑像素）开始；`line` 为菜单所附的一行的上下
    /// 边界（见 [`PopupMenu::line`]）。没有打开窗口内的菜单时不做什么。
    ///
    /// 系统菜单的文字缩进固定，弹出位置按 `MENU_TITLE_INSET` 换算；窗口内的菜单只在含有选项或
    /// 开关时留出打勾的一列，文字的缩进随菜单不同，在绘制时换算。
    pub(in crate::app) fn align_popup(&mut self, text_x: f32, line: Option<(f32, f32)>) {
        if let Some(popup) = self.popup_mut() {
            (popup.text_x, popup.line) = (Some(text_x), line);
        }
    }

    /// 关掉窗口内的菜单，不执行任何命令。
    ///
    /// 菜单打开期间指针一律为箭头：关掉后按鼠标下方的部件重新选择，鼠标不动仍然恢复。
    pub(in crate::app) fn dismiss_popup(&mut self) {
        if self.popup().is_some() {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
            self.refresh_pointer_hover();
            self.update_cursor_icon();
            self.request_redraw();
        }
    }

    /// 选中编号为 `tag` 的命令：关掉菜单，执行它。
    ///
    /// 菜单由 [`App::run_menu_command`] 取走，命令接着弹出的菜单（如「查看问题」）留着。
    fn choose_popup(&mut self, tag: isize) {
        let command = self
            .overlays
            .context_menu
            .as_ref()
            .and_then(|menu| MenuEntry::command_at(&menu.entries, tag));
        match command {
            Some(command) => self.run_menu_command(command),
            None => {
                self.overlays.context_menu = None;
                self.overlays.menu_button = None;
            }
        }
        // 同 `dismiss_popup`：按鼠标下方的部件恢复悬停和指针。
        self.refresh_pointer_hover();
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 鼠标移到 `(x, y)`；窗口内的菜单打开时返回 `true`，此时只有菜单响应悬停。
    pub(in crate::app) fn popup_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let Some(popup) = self.popup_mut() else {
            return false;
        };
        if let Some((level, row)) = popup.hit(x, y) {
            if let Some(r) = row
                && matches!(popup.levels[level].rows[r], PopupRow::Grid(_))
            {
                let cell = popup.hit_cell(level, r, x, y);
                popup.levels.truncate(level + 1);
                let current = &mut popup.levels[level];
                current.hover = cell.map(|_| r);
                current.hover_cell = cell;
            } else {
                let same = popup.levels.len() > level + 1
                    && popup.levels[level + 1].parent == row
                    && row.is_some();
                // 停在已经展开的子菜单的那一行上：子菜单不动。
                if !same {
                    popup.hover(level, row);
                }
            }
        } else if let Some(last) = popup.levels.last_mut() {
            // 移出菜单：最深一级的停留取消，已经展开的子菜单留着。
            last.hover = None;
            last.hover_cell = None;
        }
        self.load_folder_levels();
        self.request_redraw();
        true
    }

    /// 按下鼠标按键 `button`；这次按下由菜单处理时返回 `true`。
    ///
    /// 左键、右键按在可用的命令上先记下，留到松开且指针仍在同一项时再执行（见
    /// [`Self::popup_mouse_up`]）；按在子菜单上立即展开。中键和侧键在菜单上不起作用。
    /// 右键点在菜单外面时先关掉菜单，再把事件交给下面，在新的位置弹出那里的菜单。其他键点在
    /// 菜单外面关掉菜单，这次按下不再交给下面。
    pub(in crate::app) fn popup_mouse_down(&mut self, button: MouseButton) -> bool {
        let (x, y) = self.pointer.mouse;
        // 项目切换器行尾的关闭/移除按钮：直接关闭那个项目窗口，或从最近列表移除那一项。
        if button == MouseButton::Left
            && let Some(close) = self.popup().and_then(|popup| popup.hit_project_close(x, y))
        {
            match close {
                PopupClose::Project(key) => {
                    self.dismiss_popup();
                    // 关闭这个项目会话（当前项目关掉后会切到同一窗口里另一个打开着的项目）。
                    self.link
                        .shared
                        .request(crate::winc::Request::CloseProject(key));
                }
                PopupClose::Recent(path) => {
                    // 移除一项最近记录后弹层留着，按新的最近列表重画。
                    self.remove_recent(path, true);
                    self.refresh_project_picker();
                }
            }
            return true;
        }
        // 运行配置行行尾那颗按钮：直接启动或停止那条配置，不选中这一行。
        if button == MouseButton::Left
            && let Some(action) = self.popup().and_then(|popup| popup.hit_run_action(x, y))
        {
            self.run_row_action(action.0, action.1);
            return true;
        }
        // 运行配置行行尾那颗 `⋯`：Forge 在这里展开该行的动作菜单，Winc 只有「编辑程序配置」，
        // 点它直接打开配置编辑器。
        if button == MouseButton::Left
            && self
                .popup()
                .and_then(|popup| popup.hit_more(x, y))
                .is_some()
        {
            self.run_menu_command(MenuCommand::RunEdit);
            return true;
        }
        // 底部动作条：编辑程序配置、重新识别。和菜单项一样走 `run_menu_command`。
        if button == MouseButton::Left
            && let Some(action) = self.popup().and_then(|popup| popup.hit_footer(x, y))
        {
            let command = match action {
                0 => MenuCommand::RunEdit,
                _ => MenuCommand::RunRescan,
            };
            self.run_menu_command(command);
            return true;
        }
        let Some(popup) = self.popup_mut() else {
            return false;
        };
        popup.pressed = None;
        let hit = popup.hit(x, y);
        if button == MouseButton::Right && hit.is_none() {
            self.dismiss_popup();
            return false;
        }
        if hit.is_some() && !matches!(button, MouseButton::Left | MouseButton::Right) {
            return true;
        }
        let outcome = match hit {
            Some((level, Some(row))) => {
                if let Some((cell, _)) = popup.hit_action(level, row, x, y) {
                    popup.pressed = Some((button, level, row, cell));
                } else if popup.levels[level].rows[row].expands() {
                    popup.hover(level, Some(row));
                }
                Outcome::Redraw
            }
            Some((_, None)) => Outcome::Redraw,
            None => Outcome::Dismiss,
        };
        self.popup_outcome(outcome);
        true
    }

    /// 松开鼠标按键 `button`：按下时命中的菜单项在指针仍位于同一项上时执行。
    pub(in crate::app) fn popup_mouse_up(&mut self, button: MouseButton) -> bool {
        let (x, y) = self.pointer.mouse;
        let Some(popup) = self.popup_mut() else {
            return false;
        };
        let Some((pressed_button, p_level, p_row, p_cell)) = popup.pressed.take() else {
            return false;
        };
        if pressed_button != button {
            return true;
        }
        let outcome = if popup.hit(x, y) == Some((p_level, Some(p_row)))
            && let Some((cell, action)) = popup.hit_action(p_level, p_row, x, y)
            && cell == p_cell
        {
            action
        } else {
            Outcome::Redraw
        };
        self.popup_outcome(outcome);
        true
    }

    /// 执行菜单上一次操作的结果。
    fn popup_outcome(&mut self, outcome: Outcome) {
        self.load_folder_levels();
        match outcome {
            Outcome::Redraw => self.request_redraw(),
            Outcome::Choose(tag) => self.choose_popup(tag),
            Outcome::Open(path) => {
                self.dismiss_popup();
                self.open_path(&path);
            }
            Outcome::FocusProject(key) => {
                self.dismiss_popup();
                if Some(key) != self.link.key {
                    self.link
                        .shared
                        .request(crate::winc::Request::Focus(key, None));
                }
            }
            Outcome::OpenRecentProject(path) => {
                self.dismiss_popup();
                // 在当前窗口里打开为项目会话（已开着时切换过去），不再新开系统窗口。
                self.link
                    .shared
                    .request(crate::winc::Request::OpenProject(path));
            }
            Outcome::ProjectAction(action) => {
                self.dismiss_popup();
                match action {
                    ProjectAction::AddFolder => {
                        self.pick(crate::app::workspace::files::Pick::ProjectFolder);
                    }
                    ProjectAction::CloseProject => {
                        if let Some(key) = self.link.key {
                            self.link
                                .shared
                                .request(crate::winc::Request::CloseProject(key));
                        }
                    }
                    ProjectAction::More => self.open_winc_project_menu_from_toolbar(),
                }
            }
            Outcome::Dismiss => self.dismiss_popup(),
        }
    }

    /// 滚轮：窗口内的菜单打开时返回 `true`，滚动鼠标下的那一级菜单。
    pub(in crate::app) fn popup_wheel(&mut self, dy: f32) -> bool {
        let (x, y) = self.pointer.mouse;
        let Some(popup) = self.popup_mut() else {
            return false;
        };
        if let Some((level, _)) = popup.hit(x, y) {
            let level = &mut popup.levels[level];
            let max = (level.content - level.rect.h).max(0.0);
            level.scroll = (level.scroll - dy).clamp(0.0, max);
            self.request_redraw();
        }
        true
    }

    /// 按键：窗口内的菜单打开时返回 `true`，菜单之外的快捷键都不处理。
    ///
    /// `↑` `↓` 移动，`→` 展开子菜单，`←` 收起，`↩` 或空格选中，`Esc` 先收起子菜单、
    /// 再关掉菜单。只有命令的菜单中键入文字筛选（见 [`PopupMenu::query`]）：筛选时空格是文字，
    /// `⌫` 删去最后一个字，`Esc` 先清空筛选。
    pub(in crate::app) fn popup_key(&mut self, event: &KeyEvent) -> bool {
        self.popup_logical_key(&event.logical_key)
    }

    /// 同 [`App::popup_key`]，给的是按键的逻辑键。
    pub(in crate::app) fn popup_logical_key(&mut self, key: &Key) -> bool {
        let mods = self.pointer.modifiers;
        let shortcut = mods.control_key() || mods.super_key();
        let Some(popup) = self.popup_mut() else {
            return false;
        };
        let typed = match key {
            Key::Character(text) if !shortcut && popup.filterable() => {
                Some(format!("{}{text}", popup.query))
            }
            Key::Named(NamedKey::Space) if !popup.query.is_empty() => {
                Some(format!("{} ", popup.query))
            }
            Key::Named(NamedKey::Backspace) if !popup.query.is_empty() => {
                let mut query = popup.query.clone();
                query.pop();
                Some(query)
            }
            Key::Named(NamedKey::Escape) if !popup.query.is_empty() => Some(String::new()),
            _ => None,
        };
        if let Some(query) = typed.filter(|q| !q.chars().any(char::is_control)) {
            popup.set_query(query);
            self.request_redraw();
            return true;
        }
        let level = popup.levels.len() - 1;
        let hovered = popup.levels[level].hover;
        let hover_cell = popup.levels[level].hover_cell;
        let grid_len = hovered.and_then(|r| match &popup.levels[level].rows[r] {
            PopupRow::Grid(cells) if !cells.is_empty() => Some(cells.len()),
            _ => None,
        });
        if let (Some(r), Some(count)) = (hovered, grid_len) {
            let ci = hover_cell.unwrap_or(0).min(count - 1);
            let outcome = match key {
                Key::Named(NamedKey::ArrowRight) => {
                    popup.levels[level].hover_cell = Some((ci + 1) % count);
                    Outcome::Redraw
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    if level > 0 && ci == 0 {
                        popup.levels.pop();
                    } else {
                        popup.levels[level].hover_cell = Some((ci + count - 1) % count);
                    }
                    Outcome::Redraw
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if let Some(below) = grid_below(ci, count) {
                        popup.levels[level].hover_cell = Some(below);
                    } else {
                        popup.levels[level].grid_column = ci % GRID_COLS;
                        popup.step(true);
                    }
                    Outcome::Redraw
                }
                Key::Named(NamedKey::ArrowUp) => {
                    if ci >= GRID_COLS {
                        popup.levels[level].hover_cell = Some(ci - GRID_COLS);
                    } else {
                        popup.step(false);
                    }
                    Outcome::Redraw
                }
                Key::Named(NamedKey::Enter | NamedKey::Space) => {
                    if let PopupRow::Grid(cells) = &popup.levels[level].rows[r] {
                        Outcome::Choose(cells[ci].tag)
                    } else {
                        Outcome::Redraw
                    }
                }
                Key::Named(NamedKey::Escape) if level > 0 => {
                    popup.levels.pop();
                    Outcome::Redraw
                }
                Key::Named(NamedKey::Escape) => Outcome::Dismiss,
                _ => Outcome::Redraw,
            };
            self.popup_outcome(outcome);
            return true;
        }
        let row = hovered.map(|r| &popup.levels[level].rows[r]);
        let outcome = match key {
            Key::Named(NamedKey::ArrowDown) => {
                popup.step(true);
                Outcome::Redraw
            }
            Key::Named(NamedKey::ArrowUp) => {
                popup.step(false);
                Outcome::Redraw
            }
            Key::Named(NamedKey::ArrowRight | NamedKey::Enter | NamedKey::Space)
                if row.is_some_and(PopupRow::expands) =>
            {
                popup.hover(level, hovered);
                popup.step(true);
                Outcome::Redraw
            }
            Key::Named(NamedKey::Enter | NamedKey::Space) => match row {
                Some(PopupRow::Item {
                    enabled: true, tag, ..
                }) => Outcome::Choose(*tag),
                Some(PopupRow::Entry {
                    path, dir: false, ..
                }) => Outcome::Open(path.clone()),
                Some(PopupRow::Project(project)) => Outcome::FocusProject(project.key),
                Some(PopupRow::RecentProject(recent)) => {
                    Outcome::OpenRecentProject(recent.path.clone())
                }
                Some(PopupRow::ProjectAction(action)) => Outcome::ProjectAction(action.action),
                _ => Outcome::Redraw,
            },
            Key::Named(NamedKey::ArrowLeft | NamedKey::Escape) if level > 0 => {
                popup.levels.pop();
                Outcome::Redraw
            }
            Key::Named(NamedKey::Escape) => Outcome::Dismiss,
            _ => Outcome::Redraw,
        };
        self.popup_outcome(outcome);
        true
    }
}

/// 菜单上一次操作的结果。
///
/// 执行命令前要先关掉菜单，因此把结果先记下，关掉菜单之后再做。
enum Outcome {
    /// 只需重画。
    Redraw,
    /// 选中了此编号的命令。
    Choose(isize),
    /// 目录菜单中选中了该文件。
    Open(PathBuf),
    /// 项目切换器里选中了某个已打开项目：把对应的窗口切到前台。
    FocusProject(crate::winc::WindowKey),
    /// 项目切换器里选中了一个最近项目：在新窗口（或已有窗口）中打开。
    OpenRecentProject(PathBuf),
    /// 项目切换器底部的一条操作。
    ProjectAction(ProjectAction),
    /// 关掉菜单。
    Dismiss,
}
