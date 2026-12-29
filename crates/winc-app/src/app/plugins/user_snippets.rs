//! 用户和项目的代码片段文件：读取、随文件变化重新读取，以及编辑和自定义片段的命令。
//!
//! 用户片段位于配置目录下的 `snippets`，项目片段位于项目的 `.winc/snippets`。文件以语言标识命名，
//! `all.json` 适用于所有语言。插件的安装、更新和移除不涉及这两个目录，合并规则见
//! [`SnippetIndex::apply_user`](super::snippets::SnippetIndex::apply_user)。

use std::ffi::OsString;

use winc_backend::fs::Stamp;
use winc_config::plugin::{SnippetEdit, SnippetOverride, SnippetSpec};
use winc_core::Selection;

use super::snippets::{
    ALL_LANGUAGES, OverrideFile, OverrideLayer, SnippetEntry, SnippetOrigin, build_entry,
    invalid_fields, problem,
};
use super::*;
use crate::app::input::context_menu::{ContextMenu, MenuCommand, MenuEntry};
use crate::app::preview::markdown::suggest::Hit;

/// 每个片段文件读取的字节数上限。
const MAX_FILE_BYTES: usize = 1 << 20;

/// 每处位置读取的片段文件数的上限，多出的文件按名称排序后舍去。
const MAX_FILES: usize = 256;

/// 一处位置中各片段文件的名称、大小和修改时间，用于判断文件是否改变。
type Stamps = Vec<(OsString, u64, Option<Stamp>)>;

/// 片段文件所在的位置，取值为 [`UserSnippets`] 中各数组的下标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SnippetPlace {
    /// 配置目录下的 `snippets`。
    User = 0,
    /// 项目的 `.winc/snippets`。
    Project = 1,
}

/// 窗口中已读取的用户和项目片段。
#[derive(Debug, Default)]
pub(super) struct UserSnippets {
    /// 用户片段和项目片段，按优先级从低到高排列。
    pub(super) layers: [OverrideLayer; 2],
    /// 各位置的目录，目录不存在时同样记录。
    folders: [Option<PathBuf>; 2],
    /// 各位置上次读取时文件的签名。
    stamps: [Option<Stamps>; 2],
    /// 各位置发出读取的次数，只采用最后一次读取的结果。
    issued: [u64; 2],
}

/// 后台读取一处位置的片段文件所得的结果。
#[derive(Debug)]
pub struct SnippetFiles {
    place: SnippetPlace,
    folder: PathBuf,
    issued: u64,
    announce: bool,
    /// 读出的文件、遇到的问题和文件的签名，文件与上次读取时相同时为 `None`。
    read: Option<(OverrideLayer, Vec<String>, Stamps)>,
}

/// 读取 `folder` 中的片段文件，签名与 `known` 相同时返回 `None`。
///
/// 项目目录来自仓库，`.winc`、`snippets` 和片段文件是符号链接时都不读取。用户目录允许符号链接。
/// 只读取普通文件，每个文件至多 [`MAX_FILE_BYTES`] 字节。
fn read_folder(
    folder: &Path,
    place: SnippetPlace,
    known: Option<&Stamps>,
) -> Option<(OverrideLayer, Vec<String>, Stamps)> {
    let strict = place == SnippetPlace::Project;
    let mut problems = Vec::new();
    let listed = if strict {
        [folder.parent(), Some(folder)]
            .into_iter()
            .flatten()
            .all(|dir| fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.is_dir()))
    } else {
        fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir())
    };
    let mut names: Vec<OsString> = match fs::read_dir(folder).ok().filter(|_| listed) {
        Some(entries) => entries
            .filter_map(Result::ok)
            .filter(|entry| entry.kind.is_file() || (!strict && entry.kind.is_symlink()))
            .map(|entry| entry.name)
            .filter(|name| {
                name.to_str()
                    .and_then(|name| name.strip_suffix(".json"))
                    .is_some_and(|stem| !stem.is_empty())
            })
            .collect(),
        None => Vec::new(),
    };
    names.sort();
    if names.len() > MAX_FILES {
        let folder = folder.display().to_string();
        problems.push(t!(
            "snippet-file-too-many",
            folder = folder,
            limit = MAX_FILES
        ));
        names.truncate(MAX_FILES);
    }
    let paths: Vec<PathBuf> = names.iter().map(|name| folder.join(name)).collect();
    let found = fs::metadata_many(&paths);
    let stamps: Stamps = (names.iter().zip(&found))
        .map(|(name, metadata)| {
            let metadata = metadata.as_ref().ok();
            let len = metadata.map_or(0, |metadata| metadata.len);
            (
                name.clone(),
                len,
                metadata.and_then(|metadata| metadata.modified),
            )
        })
        .collect();
    if known == Some(&stamps) {
        return None;
    }
    let mut layer = OverrideLayer::new();
    for ((path, name), metadata) in paths.iter().zip(&names).zip(found) {
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if !metadata.is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        match read_text(path) {
            Ok(text) => {
                let file = parse_file(path, &text, place, &mut problems);
                layer.insert(stem.to_owned(), file);
            }
            Err(error) => problems.push(problem(path, 1, &error)),
        }
    }
    Some((layer, problems, stamps))
}

/// 读取片段文件的文字，超过 [`MAX_FILE_BYTES`] 或不是 UTF-8 时返回问题。
fn read_text(path: &Path) -> Result<String, String> {
    let (data, _) =
        fs::read_range(path, 0, (MAX_FILE_BYTES + 1) as u32).map_err(|error| error.to_string())?;
    if data.len() > MAX_FILE_BYTES {
        return Err(t!("settings-plugin-snippet-size", limit = MAX_FILE_BYTES));
    }
    String::from_utf8(data).map_err(|error| error.to_string())
}

/// 解析一个用户片段文件，无效的条目记入 `problems`，其余条目照常使用。
fn parse_file(
    path: &Path,
    text: &str,
    place: SnippetPlace,
    problems: &mut Vec<String>,
) -> OverrideFile {
    let items = match winc_config::plugin::parse_snippet_overrides(text) {
        Ok(items) => items,
        Err(line) => {
            problems.push(problem(path, line, t!("settings-plugin-snippet-json")));
            return OverrideFile::new();
        }
    };
    let origin = match place {
        SnippetPlace::User => SnippetOrigin::User,
        SnippetPlace::Project => SnippetOrigin::Project,
    };
    let source: Arc<str> = Arc::from("");
    let mut file = OverrideFile::new();
    for item in items {
        match item {
            SnippetOverride::Define(spec) => {
                let name = spec.name.clone();
                if let Some(entry) = build_entry(path, spec, &source, origin, problems) {
                    file.insert(name, Some(entry));
                }
            }
            SnippetOverride::Hide(name) => {
                file.insert(name, None);
            }
            SnippetOverride::Invalid(name) => problems.push(invalid_fields(path, &name)),
        }
    }
    file
}

/// 文件不存在时以 `{}` 新建，返回是否新建了文件。
fn create_snippet_file(path: &Path) -> io::Result<bool> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::create_new(path, b"{}\n") {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// 返回 `text` 中字节偏移 `at` 所在的行号和列号，列按字符计。
fn line_col(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let start = before.rfind('\n').map_or(0, |index| index + 1);
    (
        before.matches('\n').count(),
        before[start..].chars().count(),
    )
}

impl App {
    /// 返回 `place` 的片段目录：用户片段在配置文件所在目录下，项目片段在打开的目录下。
    fn snippet_folder(&self, place: SnippetPlace) -> Option<PathBuf> {
        if !self.plugins_enabled() {
            return None;
        }
        match place {
            SnippetPlace::User => Some(
                self.store
                    .config_path
                    .as_deref()?
                    .parent()?
                    .join("snippets"),
            ),
            SnippetPlace::Project => Some(self.editor.root()?.join(".winc").join("snippets")),
        }
    }

    /// 片段目录改变时（插件模块开启、打开的目录改变）丢弃原来的片段并读取新目录。
    pub(super) fn sync_snippet_folders(&mut self) {
        for place in [SnippetPlace::User, SnippetPlace::Project] {
            let folder = self.snippet_folder(place);
            let Some(plugins) = &mut self.plugins else {
                return;
            };
            let state = &mut plugins.user_snippets;
            let index = place as usize;
            if state.folders[index] == folder {
                continue;
            }
            state.folders[index] = folder;
            state.stamps[index] = None;
            state.issued[index] += 1;
            if !state.layers[index].is_empty() {
                state.layers[index].clear();
                self.snippet_layers_changed();
            }
            self.read_snippet_folder(place, false);
        }
    }

    /// 在后台读取 `place` 的片段文件，`announce` 为真时以提示显示其中的问题。
    fn read_snippet_folder(&mut self, place: SnippetPlace, announce: bool) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let state = &mut plugins.user_snippets;
        let index = place as usize;
        let Some(folder) = state.folders[index].clone() else {
            return;
        };
        state.issued[index] += 1;
        let issued = state.issued[index];
        let known = state.stamps[index].clone();
        let job = move || SnippetFiles {
            place,
            read: read_folder(&folder, place, known.as_ref()),
            folder,
            issued,
            announce,
        };
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::SnippetFiles(Box::new(job())));
            }),
            None => self.snippet_files_loaded(job()),
        }
    }

    /// 采用后台读出的片段文件，问题输出到标准错误，保存时读取的以提示显示第一条。文件名既不是
    /// 本窗口的语言标识也不是 `all` 的文件记为问题。
    pub(in crate::app) fn snippet_files_loaded(&mut self, files: SnippetFiles) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let state = &mut plugins.user_snippets;
        let index = files.place as usize;
        if state.issued[index] != files.issued
            || state.folders[index].as_deref() != Some(&files.folder)
        {
            return;
        }
        let Some((layer, mut problems, stamps)) = files.read else {
            return;
        };
        let languages = &plugins.active.files;
        for stem in layer.keys() {
            if stem != ALL_LANGUAGES && languages.by_id(stem).is_none() {
                let file = files
                    .folder
                    .join(format!("{stem}.json"))
                    .display()
                    .to_string();
                let language = stem.as_str();
                problems.push(t!(
                    "snippet-file-language",
                    file = file,
                    language = language
                ));
            }
        }
        state.stamps[index] = Some(stamps);
        state.layers[index] = layer;
        if files.announce
            && let Some(first) = problems.first()
        {
            let more = problems.len() - 1;
            self.notify(
                NoticeKind::Warning,
                t!(
                    "settings-config-problems",
                    problem = first.as_str(),
                    more = more
                ),
            );
        } else {
            for problem in &problems {
                eprintln!("winc: {problem}");
            }
        }
        self.snippet_layers_changed();
    }

    /// 按已读取的片段文件重建合并后的片段列表，有变化时更新补全列表和片段选择器。
    fn snippet_layers_changed(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let active = &mut plugins.active;
        let files = &active.files;
        let layers = &plugins.user_snippets.layers;
        if !active.snippets.reapply_user(layers, |id| files.by_id(id)) {
            return;
        }
        self.dismiss_lsp_completion();
        if self.overlays.picker.open && self.overlays.picker.snippets() {
            self.picker_refresh();
        }
        self.request_redraw();
    }

    /// 打开的目录中有文件变化：涉及项目片段目录时重新读取。
    pub(in crate::app) fn snippet_paths_changed(&mut self, rescan: bool, paths: &[PathBuf]) {
        let Some(plugins) = &self.plugins else {
            return;
        };
        let Some(folder) = &plugins.user_snippets.folders[SnippetPlace::Project as usize] else {
            return;
        };
        if rescan
            || paths
                .iter()
                .any(|path| path.starts_with(folder) || folder.starts_with(path))
        {
            self.read_snippet_folder(SnippetPlace::Project, false);
        }
    }

    /// 窗口重新获得焦点时检查用户片段，文件没有变化时不重新解析。
    pub(in crate::app) fn check_user_snippets(&mut self) {
        self.read_snippet_folder(SnippetPlace::User, false);
    }

    /// 保存了文档 `id` 之后：它是用户或项目的片段文件时重新读取，并以提示显示其中的问题。
    pub(in crate::app) fn snippet_file_saved(&mut self, id: DocumentId) {
        let Some(plugins) = &self.plugins else {
            return;
        };
        let path = self.editor.document(id).and_then(|doc| doc.path.as_deref());
        let Some(parent) = path
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .and_then(Path::parent)
        else {
            return;
        };
        let same = |folder: &Path| {
            folder == parent
                || winc_config::files::canonicalize(folder)
                    .ok()
                    .is_some_and(|folder| {
                        winc_config::files::canonicalize(parent)
                            .is_ok_and(|parent| parent == folder)
                    })
        };
        let places: Vec<_> = [SnippetPlace::User, SnippetPlace::Project]
            .into_iter()
            .filter(|&place| {
                plugins.user_snippets.folders[place as usize]
                    .as_deref()
                    .is_some_and(same)
            })
            .collect();
        for place in places {
            self.read_snippet_folder(place, true);
        }
    }

    /// 片段文件对应的语言：当前文档的语言，没有文档时为所有语言。
    fn snippet_language(&self) -> &'static str {
        self.editor
            .active()
            .map_or(ALL_LANGUAGES, |doc| doc.highlighter.language().id)
    }

    /// 返回 `place` 中语言 `language` 的片段文件，文件不存在时以 `{}` 新建。无法新建时提示并
    /// 返回 `None`。
    fn prepare_snippet_file(
        &mut self,
        place: SnippetPlace,
        language: &str,
    ) -> Option<(PathBuf, bool)> {
        let path = self.snippet_folder(place)?.join(format!("{language}.json"));
        match create_snippet_file(&path) {
            Ok(created) => Some((path, created)),
            Err(error) => {
                let error = error.to_string();
                self.notify(NoticeKind::Error, t!("snippet-file-failed", error = error));
                None
            }
        }
    }

    /// 「编辑代码片段」和「编辑项目代码片段」：打开 `place` 中当前语言的片段文件。新建的文件只有
    /// `{}`，光标放在两个括号之间。
    pub(in crate::app) fn edit_snippet_file(&mut self, place: SnippetPlace) {
        let language = self.snippet_language();
        if let Some((path, created)) = self.prepare_snippet_file(place, language) {
            self.open_path_then(&path, move |app| {
                if created {
                    app.jump_to(0, 1, 0);
                }
            });
        }
    }

    /// 片段菜单中的项：复制到用户片段，打开了目录时另有复制到项目片段。
    pub(in crate::app) fn snippet_menu_entries(&self) -> Vec<MenuEntry> {
        let mut entries = vec![MenuEntry::Item(MenuCommand::CustomizeSnippet(false), true)];
        if self.editor.root().is_some() {
            entries.push(MenuEntry::Item(MenuCommand::CustomizeSnippet(true), true));
        }
        entries
    }

    /// 返回右键点中的代码片段：片段选择器的一行，或补全列表中的一个片段候选。
    pub(in crate::app) fn snippet_context_target(&self, x: f32, y: f32) -> Option<MenuTarget> {
        let picker = &self.overlays.picker;
        let entry = if picker.open {
            if !picker.snippets() {
                return None;
            }
            let parts = crate::app::workspace::picker::picker_parts(self, self.layout.picker);
            if !parts.list.contains(x, y) {
                return None;
            }
            let row = parts.row_at(y, winc_layout::drawn_scroll(picker.scroll))?;
            Arc::clone(self.snippet_picker_entry(*picker.hits.get(row)?)?)
        } else {
            self.hits.suggest_card.filter(|card| card.contains(x, y))?;
            let row = winc_layout::hit(&self.hits.suggest, x, y)?;
            let suggest = &self.preview.markdown.suggest;
            let Some(Hit::LanguageServer(row)) = suggest.hits.get(row) else {
                return None;
            };
            self.completion_snippet(row.index)?
        };
        Some(MenuTarget::Snippet(entry))
    }

    /// 执行插件模块负责的菜单项：插件贡献的菜单命令、片段的自定义和文件的打开方式。
    pub(in crate::app) fn run_plugin_menu_item(&mut self, menu: ContextMenu, command: MenuCommand) {
        let lists = (menu.branches, menu.stashes, menu.tags);
        match (command, menu.target) {
            (MenuCommand::PluginContribution(index), menu) => {
                self.run_plugin_menu(menu, index, (&lists.0, &lists.1, &lists.2))
            }
            (MenuCommand::PluginButton(slot), _) => self.run_plugin_overflow_entry(slot),
            (MenuCommand::OpenWith(index), target) => {
                if let Some(p) = menu.providers {
                    self.choose_provider(&target, index, &p)
                }
            }
            (MenuCommand::CustomizeSnippet(project), MenuTarget::Snippet(entry)) => {
                let place = if project {
                    SnippetPlace::Project
                } else {
                    SnippetPlace::User
                };
                self.customize_snippet(&entry, place);
            }
            _ => {}
        }
    }

    /// 「自定义此片段」：把片段的定义写入 `place` 中当前语言的片段文件，适用于所有语言的片段写入
    /// `all.json`，打开该文件并把光标放在这一项上。文件中已有同名的项时不改动文件。
    fn customize_snippet(&mut self, entry: &SnippetEntry, place: SnippetPlace) {
        if self.overlays.picker.open {
            self.close_picker();
        }
        self.dismiss_lsp_completion();
        let everywhere = (self.plugins.as_ref()).is_some_and(|plugins| {
            let layers = &plugins.user_snippets.layers;
            plugins.active.snippets.for_all_languages(entry, layers)
        });
        let language = match everywhere {
            true => ALL_LANGUAGES,
            false => self.snippet_language(),
        };
        let Some((path, _)) = self.prepare_snippet_file(place, language) else {
            return;
        };
        let spec = entry.spec();
        self.open_path_then(&path, move |app| app.add_snippet_entry(&spec));
    }

    /// 在当前文档中加入片段 `spec`，并移到这一项。文档原本没有未保存的修改时随即保存。
    fn add_snippet_entry(&mut self, spec: &SnippetSpec) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(text) = doc.text().rope().map(ToString::to_string) else {
            return;
        };
        let (id, clean, path) = (doc.id, !doc.is_dirty(), doc.path.clone());
        let (text, key) = match winc_config::plugin::add_snippet(&text, spec) {
            Ok(SnippetEdit::Exists(key)) => (text, key),
            Ok(SnippetEdit::Insert {
                at,
                replaced,
                text: inserted,
                key,
            }) => {
                let start = text[..at].chars().count();
                let end = start + text[at..at + replaced].chars().count();
                let mut after = text;
                after.replace_range(at..at + replaced, &inserted);
                let caret = Selection::point(after[..key].chars().count());
                let Some(doc) = self.editor.active_mut() else {
                    return;
                };
                if !doc.replace_text_range(start..end, inserted, caret) {
                    return;
                }
                if clean {
                    self.save_tab(id, true);
                }
                (after, key)
            }
            Err(line) => {
                let path = path.unwrap_or_default();
                let detail = t!("settings-plugin-snippet-json");
                self.notify(NoticeKind::Warning, problem(&path, line, detail));
                return;
            }
        };
        let (line, col) = line_col(&text, key);
        self.jump_to(line, col, 0);
    }
}
