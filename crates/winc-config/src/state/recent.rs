//! 最近列表的打开时间、移除和别名，以及命令面板中最近用过的条目。

use super::{BTreeMap, Json, MAX_RECENT_FILES, Path, PathBuf, State};

/// 最近列表的附加状态。
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct RecentDetails {
    /// 最近目录的打开时间（Unix 时间，微秒）；旧版本写入的记录没有。
    folder_times: BTreeMap<PathBuf, u64>,
    /// 最近文件的打开时间，同上。
    file_times: BTreeMap<PathBuf, u64>,
    /// 目录、项目文件和远端目录的别名；目录组的名字记在现场中。
    aliases: BTreeMap<PathBuf, String>,
    /// 置顶的目录；它们在 [`State::recent`] 中排在最前面。
    pinned: Vec<PathBuf>,
    /// 命令面板中最近用过的条目的标识，最近的在前，不重复。
    commands: Vec<String>,
}

/// 记录的命令面板条目数上限（个）。
///
/// 多于面板列出的条数：当前不可用的条目不列出但仍占用名额，被更新的条目挤出上限后才移除。
const MAX_RECENT_COMMANDS: usize = 50;

/// 别名最多保留的字符数（个）：足够写下一个项目名，又不会把列表行撑得过长。
const ALIAS_LENGTH: usize = 128;

impl State {
    /// 从最近列表中移除目录 `folder`；现场、上次的目录和别名都保留，以后打开时仍可恢复。
    pub fn remove_recent_folder(&mut self, folder: &Path) {
        self.recent.retain(|path| path != folder);
        self.prune_recent_details();
        self.assign_badges();
    }

    /// 移除启动时查出已不存在的目录和文件。打开时间与检查前不同的条目已重新打开，予以保留。
    /// 置顶的目录和各目录的现场不受影响。
    pub fn remove_missing_recents(
        &mut self,
        folders: &BTreeMap<PathBuf, Option<u64>>,
        files: &BTreeMap<PathBuf, Option<u64>>,
    ) {
        let details = &self.recent_details;
        self.recent.retain(|path| {
            details.pinned.contains(path)
                || folders.get(path) != Some(&details.folder_times.get(path).copied())
        });
        self.recent_files
            .retain(|path| files.get(path) != Some(&details.file_times.get(path).copied()));
        self.prune_recent_details();
        self.assign_badges();
    }

    /// 清空最近目录、最近文件和最近用过的命令。现场、上次的目录和别名都保留。
    pub fn clear_recent(&mut self) {
        self.recent.clear();
        self.recent_files.clear();
        self.recent_details.commands.clear();
        self.prune_recent_details();
        self.assign_badges();
    }

    /// 返回命令面板中最近用过的条目的标识，最近的在前，其中可能有当前不存在的条目。
    pub fn recent_commands(&self) -> &[String] {
        &self.recent_details.commands
    }

    /// 把命令面板中标识为 `id` 的条目记为最近用过的一条，超过上限时丢掉最旧的。
    pub fn remember_command(&mut self, id: &str) {
        let commands = &mut self.recent_details.commands;
        commands.retain(|known| known != id);
        commands.insert(0, id.to_owned());
        commands.truncate(MAX_RECENT_COMMANDS);
    }

    /// 返回最近目录（`folder` 为 `true` 时）或最近文件 `path` 的打开时间；旧记录没有时间。
    pub fn recent_opened(&self, path: &Path, folder: bool) -> Option<u64> {
        let times = if folder {
            &self.recent_details.folder_times
        } else {
            &self.recent_details.file_times
        };
        times.get(path).copied()
    }

    /// 最近目录 `folder` 是否置顶。
    pub fn recent_pinned(&self, folder: &Path) -> bool {
        self.recent_details.pinned.iter().any(|p| p == folder)
    }

    /// 置顶（`pinned` 为真）或取消置顶最近目录 `folder`；不在最近列表中的不改动。
    ///
    /// 置顶的目录排在列表最前面，后置顶的在前；取消后排到置顶的目录之后。
    pub fn set_recent_pinned(&mut self, folder: &Path, pinned: bool) {
        let Some(at) = self.recent.iter().position(|p| p == folder) else {
            return;
        };
        let pins = &mut self.recent_details.pinned;
        pins.retain(|p| p != folder);
        if pinned {
            pins.push(folder.to_path_buf());
        }
        let entry = self.recent.remove(at);
        self.recent.insert(self.pinned_count(), entry);
    }

    /// 最近列表开头置顶的目录数。
    pub(super) fn pinned_count(&self) -> usize {
        let pins = &self.recent_details.pinned;
        self.recent.iter().filter(|p| pins.contains(p)).count()
    }

    /// 记录在 `time` 打开了目录 `folder`，见 [`State::remember`]。
    pub fn remember_recent_folder(&mut self, folder: &Path, time: u64) {
        self.remember(folder);
        (self.recent_details.folder_times).insert(folder.to_path_buf(), time);
    }

    /// 记录在 `time` 打开了文件 `file`：按打开时间排入列表，超出 [`MAX_RECENT_FILES`] 的从
    /// 末尾移除。
    ///
    /// 窗口内打开的文件稍后才写入，各窗口的记录可能晚于更新的记录到达，因此按时间排而不是
    /// 放到最前面；列表中已有更晚的记录时不变。
    pub fn remember_file(&mut self, file: &Path, time: u64) {
        let times = &mut self.recent_details.file_times;
        if times.get(file).is_some_and(|&known| known > time) {
            return;
        }
        times.insert(file.to_path_buf(), time);
        self.recent_files.retain(|path| path != file);
        let at = (self.recent_files.iter())
            .position(|path| times.get(path).is_none_or(|&known| known <= time))
            .unwrap_or(self.recent_files.len());
        self.recent_files.insert(at, file.to_path_buf());
        self.recent_files.truncate(MAX_RECENT_FILES);
        self.prune_recent_details();
    }

    /// 依次记录 `files` 中各文件（路径、打开时间）的打开，见 [`State::remember_file`]。
    pub fn remember_files(&mut self, files: &[(PathBuf, u64)]) {
        for (file, time) in files {
            self.remember_file(file, *time);
        }
    }

    /// 返回目录 `folder` 的别名；目录组返回现场中的组名。
    pub fn recent_alias(&self, folder: &Path) -> Option<&str> {
        if let Some(alias) = self.recent_details.aliases.get(folder) {
            return Some(alias);
        }
        let session = self.session_for(folder)?;
        let group = session.project.is_none() && !session.folders.is_empty();
        session.name.as_deref().filter(|_| group)
    }

    /// 把目录 `folder` 的别名设为 `name`，空白时清除；目录组的名字记在现场中，旧版本也能读到。
    ///
    /// 只给最近列表中或有现场的目录起名，打开过的目录都有现场。
    pub fn set_recent_alias(&mut self, folder: &Path, name: &str) {
        let name: String = name.trim().chars().take(ALIAS_LENGTH).collect();
        let name = (!name.is_empty()).then_some(name);
        let session = self.sessions.iter_mut().find(|s| s.folder == folder);
        if let Some(session) = session
            && session.project.is_none()
            && !session.folders.is_empty()
        {
            session.name = name;
            self.recent_details.aliases.remove(folder);
        } else if let Some(name) = name {
            if self.recent.iter().any(|path| path == folder) || self.session_for(folder).is_some() {
                (self.recent_details.aliases).insert(folder.to_path_buf(), name);
            }
        } else {
            self.recent_details.aliases.remove(folder);
        }
    }

    /// 最近列表显示的内容（顺序、打开时间、名称、目录组的目录数）与 `previous` 相比是否变化。
    pub fn recent_display_changed(&self, previous: &Self) -> bool {
        let group = |state: &Self, path: &Path| {
            let session = state.session_for(path);
            session.map(|s| (s.folders.len(), s.name.clone()))
        };
        let (details, old) = (&self.recent_details, &previous.recent_details);
        self.recent != previous.recent
            || self.recent_files != previous.recent_files
            || details.folder_times != old.folder_times
            || details.file_times != old.file_times
            || details.aliases != old.aliases
            || details.pinned != old.pinned
            || (self.recent.iter()).any(|path| group(self, path) != group(previous, path))
    }

    /// 丢掉已不在列表中的打开时间，以及既不在列表中、也没有现场的目录的别名。
    pub(super) fn prune_recent_details(&mut self) {
        let details = &mut self.recent_details;
        (details.folder_times).retain(|path, _| self.recent.contains(path));
        (details.file_times).retain(|path, _| self.recent_files.contains(path));
        details.pinned.retain(|path| self.recent.contains(path));
        details.aliases.retain(|path, _| {
            self.recent.contains(path) || self.sessions.iter().any(|s| s.folder == *path)
        });
    }

    /// 目录从 `from` 移到了 `to`：打开时间和别名随之移过去，`to` 已有的保留。
    pub(super) fn rename_recent_details(&mut self, from: &Path, to: &Path) {
        let details = &mut self.recent_details;
        if let Some(name) = details.aliases.remove(from) {
            details.aliases.entry(to.to_path_buf()).or_insert(name);
        }
        if details.pinned.contains(&from.to_path_buf()) {
            details.pinned.retain(|p| p != from);
            if !details.pinned.iter().any(|p| p == to) {
                details.pinned.push(to.to_path_buf());
            }
        }
        if let Some(time) = details.folder_times.remove(from) {
            details.folder_times.entry(to.to_path_buf()).or_insert(time);
        }
    }

    /// 从状态文件的顶层对象 `root` 读出附加状态；需在读出最近列表和现场之后调用。
    pub(super) fn read_recent_details(&mut self, root: &BTreeMap<String, Json>) {
        let times = |key| -> BTreeMap<PathBuf, u64> {
            let entries = root
                .get(key)
                .and_then(Json::as_object)
                .into_iter()
                .flatten();
            let time =
                |(path, value): (&String, &Json)| Some((PathBuf::from(path), read_time(value)?));
            entries.filter_map(time).collect()
        };
        self.recent_details.folder_times = times("recentFolderOpened");
        self.recent_details.file_times = times("recentFileOpened");
        let aliases = root.get("recentAliases").and_then(Json::as_object);
        for (path, name) in aliases.into_iter().flatten() {
            if let Some(name) = name.as_str() {
                self.set_recent_alias(Path::new(path), name);
            }
        }
        let pinned = root.get("recentPinned").and_then(Json::as_array);
        self.recent_details.pinned = (pinned.into_iter().flatten())
            .filter_map(Json::as_str)
            .map(PathBuf::from)
            .collect();
        let commands = root.get("recentCommands").and_then(Json::as_array);
        for id in commands.into_iter().flatten().filter_map(Json::as_str) {
            let known = &mut self.recent_details.commands;
            if known.len() < MAX_RECENT_COMMANDS && !known.iter().any(|each| each == id) {
                known.push(id.to_owned());
            }
        }
        self.prune_recent_details();
        // 手工修改过的文件里置顶的目录可能没排在前面：理顺，保持各自原有的先后。
        let pins = &self.recent_details.pinned;
        self.recent.sort_by_key(|path| !pins.contains(path));
    }

    /// 把附加状态加入状态文件的字段 `fields`，为空的不加。
    pub(super) fn write_recent_details(&self, fields: &mut Vec<(&'static str, Json)>) {
        let key = |path: &PathBuf| path.to_string_lossy().into_owned();
        let times = |entries: &BTreeMap<PathBuf, u64>| {
            let time = |(path, time): (&PathBuf, &u64)| (key(path), Json::Number(*time as f64));
            Json::object(entries.iter().map(time))
        };
        let details = &self.recent_details;
        if !details.folder_times.is_empty() {
            fields.push(("recentFolderOpened", times(&details.folder_times)));
        }
        if !details.file_times.is_empty() {
            fields.push(("recentFileOpened", times(&details.file_times)));
        }
        if !details.pinned.is_empty() {
            let pinned = details
                .pinned
                .iter()
                .map(|p| Json::String(key(p)))
                .collect();
            fields.push(("recentPinned", Json::Array(pinned)));
        }
        if !details.commands.is_empty() {
            let commands = details.commands.iter().cloned().map(Json::String);
            fields.push(("recentCommands", Json::Array(commands.collect())));
        }
        if !details.aliases.is_empty() {
            let name = |(path, name): (&PathBuf, &String)| (key(path), Json::String(name.clone()));
            fields.push((
                "recentAliases",
                Json::object(details.aliases.iter().map(name)),
            ));
        }
    }
}

/// 读出一个打开时间：JSON 数字能精确表示的正整数（小于 2⁵³）。
fn read_time(value: &Json) -> Option<u64> {
    let time = value.as_number()?;
    (time > 0.0 && time < (1u64 << 53) as f64 && time.fract() == 0.0).then_some(time as u64)
}
