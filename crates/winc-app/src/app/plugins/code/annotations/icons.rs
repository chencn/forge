//! 标注引用的图标：Winc 内置的图标，或插件目录中的 SVG 图标。
//!
//! SVG 图标在后台读取一次，由同一插件的各次标注共用，读取完之前不绘制。

use std::sync::OnceLock;

use winc_config::plugin::{ButtonIcon, relative_path};

use super::*;
use crate::app::plugins::interface::Icon;

/// 一次标注最多引用的插件自带图标数。
pub(in crate::app::plugins::code) const MAX_FILES: usize = 64;
/// 一个插件最多缓存的图标数，超出时去掉不再使用的图标。
const MAX_CACHED: usize = 256;
/// 全部插件同时处于后台读取中的图标总数上限，避免高频通知打满后台队列。
const MAX_PENDING: usize = MAX_CACHED * 2;

/// 一个插件自带图标的读取结果，尚未读取完时为空，无法读取时为 `None`。
pub(super) type IconCell = Arc<OnceLock<Option<Icon>>>;

/// 标注中的一个图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteIcon {
    /// Winc 内置的图标。
    Builtin(crate::icons::Icon),
    /// 插件自带的图标，值为在该次标注中的序号。
    File(u8),
}

/// 读取一次标注时遇到的插件自带图标的相对路径，不重复。
#[derive(Debug, Default)]
pub(super) struct IconPaths(Vec<Box<str>>);

impl IconPaths {
    /// 读取 `winc:` 加内置图标的名称，或插件目录中 `.svg` 文件的相对路径。
    pub(super) fn read(&mut self, value: &Json) -> Option<NoteIcon> {
        let text = value.as_str()?;
        if let Some(name) = text.strip_prefix("winc:") {
            return builtin_icon(name).map(NoteIcon::Builtin);
        }
        if let Some(at) = self.0.iter().position(|path| **path == *text) {
            return u8::try_from(at).ok().map(NoteIcon::File);
        }
        let path = relative_path(text)?;
        let svg = (path.extension()).is_some_and(|kind| kind.eq_ignore_ascii_case("svg"));
        if !svg || self.0.len() == MAX_FILES {
            return None;
        }
        self.0.push(Box::from(text));
        u8::try_from(self.0.len() - 1).ok().map(NoteIcon::File)
    }

    pub(super) fn into_paths(self) -> Vec<Box<str>> {
        self.0
    }
}

/// 一个插件已读取或正在读取的图标。
#[derive(Debug)]
struct Loaded {
    /// 读取时的启动信息，插件换了目录或更新后重新读取。
    launch: CodeLaunch,
    cells: BTreeMap<Box<str>, IconCell>,
}

/// 各插件的标注引用的自带图标。
#[derive(Debug, Default)]
pub(in crate::app::plugins::code) struct IconFiles {
    plugins: BTreeMap<String, Loaded>,
    /// 正在读取的图标，读取失败时写入插件的输出记录。
    pending: Vec<(String, Box<str>, IconCell)>,
}

impl IconFiles {
    /// 释放插件 `plugin` 缓存的图标和待记录的失败项（插件停止或停用时调用）。
    pub(in crate::app::plugins::code) fn forget(&mut self, plugin: &str) {
        self.plugins.remove(plugin);
        self.pending.retain(|(owner, _, _)| owner != plugin);
    }

    /// 返回插件 `plugin` 的各图标 `paths` 的读取结果，其中没有读取过的在后台读取，读取完后重绘
    /// 窗口 `window`。
    pub(super) fn cells(
        &mut self,
        plugin: &str,
        launch: Option<&CodeLaunch>,
        paths: &[Box<str>],
        window: Option<&Arc<winit::window::Window>>,
    ) -> Vec<IconCell> {
        let Some(launch) = launch.filter(|_| !paths.is_empty()) else {
            return Vec::new();
        };
        let loaded = (self.plugins.entry(plugin.to_owned())).or_insert_with(|| Loaded {
            launch: launch.clone(),
            cells: BTreeMap::new(),
        });
        if loaded.launch != *launch {
            loaded.launch = launch.clone();
            loaded.cells.clear();
        }
        if loaded.cells.len() + paths.len() > MAX_CACHED {
            loaded.cells.retain(|_, cell| Arc::strong_count(cell) > 1);
        }
        let mut fresh = Vec::new();
        let cells = (paths.iter())
            .map(|path| {
                if let Some(cell) = loaded.cells.get(path) {
                    return Arc::clone(cell);
                }
                // 已达插件缓存上限或全局后台队列上限时不再新增读取任务，返回已结算的空槽。
                if loaded.cells.len() >= MAX_CACHED
                    || self.pending.len() + fresh.len() >= MAX_PENDING
                {
                    let skipped = IconCell::default();
                    let _ = skipped.set(None);
                    return skipped;
                }
                let cell = IconCell::default();
                fresh.push((path.clone(), Arc::clone(&cell)));
                loaded.cells.insert(path.clone(), Arc::clone(&cell));
                cell
            })
            .collect();
        if !fresh.is_empty() {
            let waiting = fresh.iter().map(|(path, cell)| {
                let cell = Arc::clone(cell);
                (plugin.to_owned(), path.clone(), cell)
            });
            self.pending.extend(waiting);
            let folder = launch.folder.clone();
            let window = window.map(Arc::downgrade);
            winc_editor::background::spawn(move || {
                for (path, cell) in fresh {
                    let file = ButtonIcon::File(PathBuf::from(&*path));
                    let _ = cell.set(Icon::of(&folder, &file));
                }
                if let Some(window) = window.and_then(|window| window.upgrade()) {
                    window.request_redraw();
                }
            });
        }
        cells
    }
}

impl Provider {
    /// 可以绘制的图标 `icon`，自带的图标尚未读取完或无法读取时为 `None`。
    pub(super) fn icon(&self, icon: NoteIcon) -> Option<PageIcon> {
        match icon {
            NoteIcon::Builtin(icon) => Some(PageIcon::Line(icon)),
            NoteIcon::File(at) => {
                let cell = self.icons.get(usize::from(at))?;
                cell.get()?.clone().map(PageIcon::Svg)
            }
        }
    }

    /// 图标 `icon` 是否可以绘制，见 [`Provider::icon`]。
    pub(super) fn has_icon(&self, icon: NoteIcon) -> bool {
        match icon {
            NoteIcon::Builtin(_) => true,
            NoteIcon::File(at) => (self.icons.get(usize::from(at)))
                .is_some_and(|cell| cell.get().is_some_and(Option::is_some)),
        }
    }
}

impl App {
    /// 把无法读取的标注图标写入所属插件的输出记录。没有正在读取的图标时立即返回。
    pub(in crate::app::plugins::code) fn code_note_icons_tick(&mut self) {
        let pending = match self.plugins.as_mut() {
            Some(plugins) => &mut plugins.code.note_icons.pending,
            None => return,
        };
        if pending.is_empty() {
            return;
        }
        let mut failed = Vec::new();
        pending.retain(|(plugin, path, cell)| match cell.get() {
            None => true,
            Some(icon) => {
                if icon.is_none() {
                    failed.push((plugin.clone(), path.clone()));
                }
                false
            }
        });
        for (plugin, path) in failed {
            self.code_log(
                &plugin,
                &t!("plugin-log-code-decoration-icon", path = &*path),
            );
        }
    }
}
