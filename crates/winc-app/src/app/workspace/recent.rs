//! 最近打开的项目（`⌃R`）：在快速打开的卡片里先列出最近列表中的目录，再列出最近打开的
//! 文件，按名字或上级目录筛选。
//!
//! 目录回车在此窗口打开（窗口里开着别的目录时按 `editor.openFolderInNewWindow` 决定），文件在
//! 此窗口的标签中打开；按住 `⌥` 在新窗口打开，与开始页、项目名菜单中 `⌥` 的含义相同。开始页和
//! 此面板中的同名目录按 [`parents`] 区分。

use std::collections::BTreeMap;

use super::*;
use crate::app::input::palette::{matched, needle, rate};
use crate::system::missing_recent;

/// 返回最近目录 `folder` 在列表中显示的两部分：目录名，以及淡色显示的上级目录（用户主目录
/// 缩写为 `~`）。
pub(crate) fn folder_label(folder: &Path) -> (String, String) {
    let name = winc_editor::display_name(folder).into_owned();
    let parent = match folder.parent() {
        Some(parent) if recent_host(folder).is_some() && recent_host(parent).is_none() => {
            winc_editor::display_path(folder, None)
        }
        Some(parent) => winc_editor::display_path(parent, None),
        None => String::new(),
    };
    (name, parent)
}

/// 返回虚拟路径中保存的主机名称。
pub(crate) fn recent_host(path: &Path) -> Option<String> {
    winc_backend::locate(path).map(|location| location.target.as_str().to_owned())
}

/// 最近目录在列表中淡色显示的上级目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parent {
    /// 上级目录的显示写法（用户主目录缩写为 `~`，远端目录写成 `目标:/路径`）。
    pub(crate) text: String,
    /// 最近列表中另有同名目录时，[`Self::text`] 中区分各同名目录所需的末尾一段的起点（字节
    /// 下标，见 [`distinct_start`]）；没有同名目录时为 `None`。
    pub(crate) keep: Option<usize>,
}

/// 返回 `folders` 各目录在列表中显示的上级目录，顺序与 `folders` 相同。
pub(crate) fn parents(folders: &[PathBuf]) -> Vec<Parent> {
    recent_parents(folders, |path| winc_editor::display_name(path).into_owned())
}

/// 返回最近列表中各行的副标题，区分显示名称相同的条目。
fn recent_parents(folders: &[PathBuf], title: impl Fn(&Path) -> String) -> Vec<Parent> {
    let names: Vec<_> = folders.iter().map(|path| title(path)).collect();
    let mut texts: Vec<_> = folders.iter().map(|path| folder_label(path).1).collect();
    for i in 0..folders.len() {
        if (0..folders.len()).any(|j| i != j && names[i] == names[j] && texts[i] == texts[j]) {
            let parent = texts[i].clone();
            for j in 0..folders.len() {
                if names[i] == names[j] && texts[j] == parent {
                    texts[j] = winc_editor::display_path(&folders[j], None);
                }
            }
        }
    }
    (0..folders.len())
        .map(|i| {
            let others: Vec<&str> = (0..folders.len())
                .filter(|&j| j != i && names[j] == names[i])
                .map(|j| texts[j].as_str())
                .collect();
            let keep = if recent_host(&folders[i]).is_some() {
                Some(0)
            } else {
                (!others.is_empty()).then(|| distinct_start(&texts[i], &others))
            };
            Parent {
                text: texts[i].clone(),
                keep,
            }
        })
        .collect()
}

/// 返回上级目录 `parent` 末尾能与 `others`（其他同名目录的上级目录）区分开的一段的起点（字节
/// 下标）。
///
/// 从最后一级目录起，不足以区分时逐级向前添加，直到与每一个都不同，如 `a/src` 与 `b/src`
/// 只需保留 `a/src`；无法区分时为 0，即整个路径。
pub(crate) fn distinct_start(parent: &str, others: &[&str]) -> usize {
    fn starts(p: &str) -> Vec<usize> {
        std::iter::once(0)
            .chain(p.match_indices(['/', '\\']).map(|(i, _)| i + 1))
            .collect()
    }
    fn tail<'a>(p: &'a str, starts: &[usize], k: usize) -> Option<&'a str> {
        starts.len().checked_sub(k).map(|j| &p[starts[j]..])
    }
    let mine = starts(parent);
    let theirs: Vec<Vec<usize>> = others.iter().map(|other| starts(other)).collect();
    (1..=mine.len())
        .find(|&k| {
            let own = tail(parent, &mine, k);
            (others.iter().zip(&theirs)).all(|(other, starts)| tail(other, starts, k) != own)
        })
        .map_or(0, |k| mine[mine.len() - k])
}

/// 返回非空查询 `needle` 与目录的匹配等级，越小越靠前；不匹配时为 `None`。
///
/// 目录名命中的排在上级目录命中的前面；命中位置相同时，连续出现的排在分散出现的前面（见
/// [`rate`]）。
fn folder_rank(needle: &[char], name: &str, parent: &str) -> Option<u8> {
    let tier = |score: u32| u8::from(score >= 1000);
    rate(needle, name)
        .map(tier)
        .or_else(|| rate(needle, parent).map(|score| 2 + tier(score)))
}

/// 「打开最近的项目」面板里的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recent<'a> {
    /// 最近的目录。
    Folder(&'a Path),
    /// 最近打开的文件。
    File(&'a Path),
}

/// 对最近列表的一次修改，在做出的窗口执行后转给其他窗口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecentChange {
    /// 清空最近目录、最近文件和最近用过的命令。
    Clear,
    /// 移除一个目录。
    Folder(PathBuf),
    /// 移除一个文件。
    File(PathBuf),
    /// 已不存在的最近目录和文件，各自带有检查之前的打开时间。
    Missing {
        folders: BTreeMap<PathBuf, Option<u64>>,
        files: BTreeMap<PathBuf, Option<u64>>,
    },
    /// 把目录（`.0`）的别名改为 `.1`，空白时清除。
    Alias(PathBuf, String),
    /// 置顶（`.1` 为真）或取消置顶目录（`.0`）。
    Pin(PathBuf, bool),
}

impl RecentChange {
    fn apply(&self, state: &mut State) {
        match self {
            Self::Clear => state.clear_recent(),
            Self::Folder(path) => state.remove_recent_folder(path),
            Self::File(path) => state.forget_file(path),
            Self::Missing { folders, files } => state.remove_missing_recents(folders, files),
            Self::Alias(path, name) => state.set_recent_alias(path, name),
            Self::Pin(path, pinned) => state.set_recent_pinned(path, *pinned),
        }
    }
}

/// 返回现在的 Unix 时间（微秒），作为最近列表的打开时间。
pub(super) fn recent_time() -> u64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    since.as_micros() as u64
}

impl App {
    /// 启动时在后台检查一次最近列表。和手动移除一样，合并写入并同步到其他窗口。
    pub(crate) fn check_recent_paths(&mut self) {
        let entries = |paths: &[PathBuf], folder: bool| {
            paths
                .iter()
                .filter(|path| !folder || !self.state.recent_pinned(path))
                .map(|path| (path.clone(), self.state.recent_opened(path, folder)))
                .collect::<BTreeMap<_, _>>()
        };
        let mut folders = entries(&self.state.recent, true);
        let mut files = entries(&self.state.recent_files, false);
        if folders.is_empty() && files.is_empty() {
            return;
        }
        let check = move || {
            folders.retain(|path, _| missing_recent(path));
            files.retain(|path, _| missing_recent(path));
            (!folders.is_empty() || !files.is_empty())
                .then_some(RecentChange::Missing { folders, files })
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                if let Some(change) = check() {
                    let _ = proxy.send_event(UserEvent::RecentChecked(change));
                }
            });
        } else if let Some(change) = check() {
            self.change_recent(change);
        }
    }

    /// 询问是否清空最近列表和最近用过的命令，都为空时不做任何事。
    pub(in crate::app) fn ask_clear_recent(&mut self) {
        if self.state.recent.is_empty()
            && self.state.recent_files.is_empty()
            && self.state.recent_commands().is_empty()
        {
            return;
        }
        self.show_confirm(
            winc_i18n::t!("workspace-recent-clear-title"),
            winc_i18n::t!("workspace-recent-clear-detail"),
            winc_i18n::t!("workspace-recent-clear"),
            |confirmed| confirmed.then_some(UserEvent::ClearRecent),
        );
    }

    /// 清空最近列表和最近用过的命令（已确认）。
    pub(in crate::app) fn clear_recent(&mut self) {
        self.change_recent(RecentChange::Clear);
    }

    /// 从最近列表中移除 `path`：`folder` 为 `true` 时是目录，否则是文件。
    pub(in crate::app) fn remove_recent(&mut self, path: PathBuf, folder: bool) {
        let change = if folder {
            RecentChange::Folder(path)
        } else {
            RecentChange::File(path)
        };
        self.change_recent(change);
    }

    /// 置顶（`pinned` 为真）或取消置顶最近目录 `path`。
    pub(in crate::app) fn pin_recent(&mut self, path: PathBuf, pinned: bool) {
        self.change_recent(RecentChange::Pin(path, pinned));
    }

    /// 执行对最近列表的修改 `change` 并写入状态文件，再转给其他窗口（见
    /// [`Self::receive_recent_change`]）。
    pub(in crate::app) fn change_recent(&mut self, change: RecentChange) {
        self.drop_pending_recent(&change);
        let local = change.clone();
        self.update_state(move |state| local.apply(state));
        self.refresh_recent_view();
        let request = crate::winc::Request::Recent(self.link.key, change);
        self.link.shared.request(request);
    }

    /// 另一个窗口修改了最近列表：在内存中做同样的修改，立即更新画面，再读回状态文件。
    pub(crate) fn receive_recent_change(&mut self, change: &RecentChange) {
        self.drop_pending_recent(change);
        change.apply(&mut self.state);
        self.refresh_recent_view();
        self.reload_state();
    }

    /// 丢掉待写入的、被 `change` 清除或移除的文件，使它们不会随下次记录现场回到列表中。
    fn drop_pending_recent(&mut self, change: &RecentChange) {
        let pending = &mut self.history.pending_recent;
        match change {
            RecentChange::Clear => pending.clear(),
            RecentChange::File(file) => pending.retain(|(path, _)| path != file),
            RecentChange::Folder(_)
            | RecentChange::Missing { .. }
            | RecentChange::Alias(..)
            | RecentChange::Pin(..) => {}
        }
    }

    /// 最近列表发生变化后，使上一帧的点击区域失效并刷新选择面板。
    pub(super) fn refresh_recent_view(&mut self) {
        self.sync_recent_group_name();
        self.update_window_title();
        self.set_hover(Hover::None);
        self.hits.start.clear();
        self.hits.picker_parts.clear();
        if self.overlays.picker.open && self.overlays.picker.folders() {
            self.picker_refresh();
            self.relayout();
        }
        self.request_redraw();
    }

    /// 返回最近目录的副标题。
    pub(crate) fn recent_folder_parents(&self) -> Vec<Parent> {
        recent_parents(&self.state.recent, |path| self.recent_title(path))
    }

    /// 设置中是否记录最近打开的文件（`editor.recordRecentFiles`），默认为是。
    pub(in crate::app) fn records_recent_files(&self) -> bool {
        self.config.record_recent_files != Some(false)
    }

    /// 记下第 `index` 个标签的文件此刻打开，稍后随现场一并写入最近文件（见
    /// [`Self::take_recent_files`]），切换标签不必每次写状态文件。预览标签、比较、终端、
    /// 通过 LSP 跳转到项目外或由调试器打开的标签，以及设置中停用了记录最近打开的文件时都不记。
    pub(in crate::app) fn queue_recent_file(&mut self, index: usize) {
        let doc = &self.editor.documents[index];
        let skipped = self.preview_index() == Some(index)
            || doc.diff.is_some()
            || doc.terminal
            || self.lsp.has_navigation_origin(doc.id)
            || self.debug.has_opened(doc.id);
        if skipped || !self.records_recent_files() {
            return;
        }
        let Some(path) = &doc.path else {
            return;
        };
        // 与 VS Code 一致：已打开目录（含附加目录）内浏览的文件只留在当前窗口的快速打开历史
        // （`self.history.files`），不写入全局最近文件列表，避免挤占欢迎页上的最近目录。
        let in_workspace = self
            .editor
            .root()
            .is_some_and(|root| path.starts_with(root))
            || self
                .extra_folders()
                .iter()
                .any(|extra| path.starts_with(extra));
        if in_workspace {
            return;
        }
        let pending = &mut self.history.pending_recent;
        pending.retain(|(file, _)| file != path);
        pending.push((path.clone(), recent_time()));
        if pending.len() > winc_config::MAX_RECENT_FILES {
            pending.remove(0);
        }
    }

    /// 取出待写入最近文件的记录，去掉已不存在的文件和不记入的目录中的文件（见
    /// [`Self::recent_file_exclusions`]）。
    ///
    /// 设置中停用了记录最近打开的文件时，停用之前记下、尚未写入的一并丢弃。
    pub(super) fn take_recent_files(&mut self) -> Vec<(PathBuf, u64)> {
        let mut files = std::mem::take(&mut self.history.pending_recent);
        if files.is_empty() || !self.records_recent_files() {
            files.clear();
            return files;
        }
        let excluded = self.recent_file_exclusions();
        files.retain(|(path, _)| {
            winc_backend::locate(path).is_some() || {
                !excluded.iter().any(|root| path.starts_with(root))
                    && winc_backend::fs::is_file(path)
            }
        });
        files
    }

    /// 不记入最近列表的本机目录：临时目录，以及配置、状态、缓存和备份所在的目录。
    fn recent_file_exclusions(&self) -> Vec<PathBuf> {
        static TEMP: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
        let temp = || {
            let temp = std::env::temp_dir();
            let real = winc_config::files::canonicalize(&temp).ok();
            let mut roots = vec![temp];
            roots.extend(real);
            #[cfg(unix)]
            roots.extend([PathBuf::from("/tmp"), PathBuf::from("/var/tmp")]);
            #[cfg(target_os = "macos")]
            roots.extend([
                PathBuf::from("/private/tmp"),
                PathBuf::from("/private/var/tmp"),
            ]);
            roots
        };
        let mut roots = TEMP.get_or_init(temp).clone();
        let config = (self.store.config_path.clone()).or_else(winc_config::config_path);
        let state = (self.store.state_path.clone()).or_else(winc_config::state_path);
        let dirs = [config, state].into_iter().flatten();
        roots.extend(dirs.filter_map(|path| path.parent().map(Path::to_path_buf)));
        roots.extend(winc_config::files::cache_dir());
        roots.extend(self.backup.root.iter().cloned());
        roots
    }

    /// 面板中第 `index` 项（`Picker::hits` 的元素）：最近目录之后继续是最近文件。
    pub(crate) fn recent_entry(&self, index: usize) -> Option<Recent<'_>> {
        let folders = &self.state.recent;
        match index.checked_sub(folders.len()) {
            None => folders.get(index).map(|f| Recent::Folder(f)),
            Some(i) => self.state.recent_files.get(i).map(|f| Recent::File(f)),
        }
    }

    /// 面板中第 `index` 项显示的名字和上级目录：目录的名字是它的组名（见
    /// [`App::recent_title`]），文件是文件名。
    fn recent_entry_label(&self, index: usize) -> Option<(String, String)> {
        match self.recent_entry(index)? {
            Recent::Folder(folder) => Some((self.recent_title(folder), folder_label(folder).1)),
            Recent::File(file) => Some(folder_label(file)),
        }
    }

    /// 命令「打开最近的项目」（`⌃R`）：在面板中列出最近列表中的目录（当前目录除外）和文件。
    ///
    /// 第一条是上一次打开的目录，按 `⌃R` 再按回车即可切回；列表已经打开时，再按一次选中下一条。
    /// 没有打开目录时同样可用。
    pub(in crate::app) fn open_recent_folders(&mut self) {
        if self.overlays.picker.open && self.overlays.picker.folders() {
            self.picker_move(true);
            return;
        }
        self.finish_name_input();
        self.overlays.picker.mode = crate::app::workspace::picker::PickerMode::Folders;
        self.overlays.picker.log_choices = None;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        self.overlays.picker.input.set_text("");
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 「打开最近的文件」：在面板中列出本窗口在当前目录中最近打开过的文件，最近的在前。
    ///
    /// 记录来自本窗口的 [`History::files`](crate::app::workspace::History::files)，被忽略、但在
    /// 本窗口中打开过的文件同样列出；当前目录之外的文件不列出，它们在「打开最近的项目」中。
    /// 列表已经打开时再执行一次选中下一条，同「打开最近的项目」。
    pub(in crate::app) fn open_recent_files(&mut self) {
        if self.overlays.picker.open && self.overlays.picker.recent_files() {
            self.picker_move(true);
            return;
        }
        self.open_file_picker(true);
    }

    /// 按查询筛选最近的目录和文件，按 [`folder_rank`] 排列，同一等级内目录在前、保持最近列表的
    /// 顺序；没有查询时按最近列表的顺序全部列出。
    pub(in crate::app) fn folder_picker_refresh(&mut self) {
        let needle = needle(self.overlays.picker.input.text());
        let current = self.session_path();
        let count = self.state.recent.len() + self.state.recent_files.len();
        let mut ranked: Vec<(u8, usize)> = (0..count)
            .filter(
                |&i| !matches!(self.recent_entry(i), Some(Recent::Folder(f)) if Some(f) == current),
            )
            .filter_map(|i| {
                if needle.is_empty() {
                    return Some((0, i));
                }
                // 按显示的名字（目录的组名）查找，目录也可以按它本身的名字查找。
                let (title, parent) = self.recent_entry_label(i)?;
                let own = match self.recent_entry(i)? {
                    Recent::Folder(folder) => folder_label(folder).0,
                    Recent::File(_) => title.clone(),
                };
                folder_rank(&needle, &title, &parent)
                    .into_iter()
                    .chain(folder_rank(&needle, &own, &parent))
                    .min()
                    .map(|rank| (rank, i))
            })
            .collect();
        ranked.sort_unstable();
        self.overlays.picker.hits = ranked.into_iter().map(|(_, i)| i).collect();
    }

    /// 返回第 `row` 行（`Picker::hits` 中的下标）的名字、上级目录中命中查询的字符下标，绘制时
    /// 标出这些字符。与 [`folder_rank`] 一致：名字命中时只标名字。
    pub(crate) fn folder_matched(&self, row: usize) -> (Vec<usize>, Vec<usize>) {
        let needle = needle(self.overlays.picker.input.text());
        let label = (self.overlays.picker.hits.get(row)).and_then(|&i| self.recent_entry_label(i));
        let Some((name, parent)) = label.filter(|_| !needle.is_empty()) else {
            return (Vec::new(), Vec::new());
        };
        let in_name = matched(&needle, &name);
        if in_name.is_empty() {
            (Vec::new(), matched(&needle, &parent))
        } else {
            (in_name, Vec::new())
        }
    }

    /// 打开选中的目录或文件：按住 `⌥` 时在新窗口打开；否则目录与在开始页上点击相同，文件在
    /// 此窗口打开。已不存在时从最近列表中移除并提示。
    pub(in crate::app) fn folder_picker_accept(&mut self) {
        let Some(&index) = self.overlays.picker.hits.get(self.overlays.picker.selected) else {
            return;
        };
        let new_window = self.new_window_held();
        self.close_picker();
        if let Some(Recent::File(file)) = self.recent_entry(index) {
            let file = file.to_path_buf();
            return self.open_recent_file(&file, new_window);
        }
        if new_window {
            self.open_recent_in_new_window(index);
        } else {
            self.run_start_action(StartAction::Recent(index));
        }
    }

    /// 打开最近的文件 `file`：`new_window` 时在新窗口打开；已不存在时从最近列表中移除并提示。
    pub(in crate::app) fn open_recent_file(&mut self, file: &Path, new_window: bool) {
        if !self.may_exist(file) {
            let gone = file.to_path_buf();
            self.remove_recent(gone, false);
            let path = winc_editor::display_path(file, None);
            self.notify(
                NoticeKind::Warning,
                winc_i18n::t!("workspace-recent-missing", path = path),
            );
            return;
        }
        if new_window {
            self.link
                .shared
                .request(crate::winc::Request::NewWindowFile(file.to_path_buf()));
        } else {
            self.open_path(file);
            self.note_opened_file(file);
        }
    }

    /// 点击第 `row` 行行尾的「✕」：把该目录或文件从最近列表中移除。面板保持打开，选中项留在原来
    /// 的位置。
    pub(in crate::app) fn forget_picker_folder(&mut self, row: usize) {
        let entry = (self.overlays.picker.hits.get(row)).and_then(|&i| self.recent_entry(i));
        let Some(entry) = entry.map(|e| match e {
            Recent::Folder(f) => (true, f.to_path_buf()),
            Recent::File(f) => (false, f.to_path_buf()),
        }) else {
            return;
        };
        let selected = self.overlays.picker.selected;
        self.remove_recent(entry.1, entry.0);
        self.overlays.picker.selected =
            selected.min(self.overlays.picker.hits.len().saturating_sub(1));
        self.relayout();
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debugger_opened_external_file_is_not_queued_as_recent_file() {
        let dir = std::env::temp_dir().join(format!("forge-debug-recent-{}", std::process::id()));
        let stdlib = dir.join("stdlib.py");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&stdlib, "x = 1\n").unwrap();

        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.open_debug_path_then(&stdlib, |_| {});
        assert!(app.history.pending_recent.is_empty());

        let index = app.editor.active.unwrap();
        app.queue_recent_file(index);
        assert!(app.history.pending_recent.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
