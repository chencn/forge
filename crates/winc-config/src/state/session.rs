//! 现场在状态文件中的写法和读法。

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::aux_layout::{aux_json, read_aux};
use super::chosen::{chosen_json, read_chosen};
use super::file_pages::{page_tabs_json, read_page_tabs};
use super::places::read_views;
use super::repositories::read_repositories;
use super::sections::{read_sections, sections_json};
use super::terminal::read_terminal_groups;
use super::{
    Json, Session, Tab, TerminalSession, panes_json, read_panes, repositories_json,
    terminal_groups_json, window_frame, window_json,
};

/// 返回现场 `session` 在状态文件中的写法。
pub(super) fn session_json(session: &Session) -> Json {
    let path = |p: &PathBuf| Json::String(p.to_string_lossy().into_owned());
    let tab = |tab: &Tab| match tab {
        Tab::File(file) => crate::files::tab_path_json(file),
        Tab::Untitled(name) => Json::object(vec![("untitled", Json::String(name.clone()))]),
    };
    let mut items = vec![("files", Json::Array(session.tabs.iter().map(tab).collect()))];
    if !session.folder.as_os_str().is_empty() {
        items.insert(0, ("folder", path(&session.folder)));
    }
    if let Some(active) = session.active {
        items.push(("active", Json::Number(active as f64)));
    }
    for (key, files) in [
        ("bookmarks", &session.bookmarks),
        ("breakpoints", &session.breakpoints),
    ] {
        if !files.is_empty() {
            let files = files.iter().map(|(file, lines)| {
                let lines = lines.iter().map(|&l| Json::Number(l as f64)).collect();
                (file.to_string_lossy().into_owned(), Json::Array(lines))
            });
            items.push((key, Json::Object(files.collect())));
        }
    }
    if !session.folds.is_empty() {
        let files = session.folds.iter().map(|(file, blocks)| {
            let pair = |&(start, end): &(usize, usize)| {
                Json::Array(vec![Json::Number(start as f64), Json::Number(end as f64)])
            };
            let blocks = blocks.iter().map(pair).collect();
            (file.to_string_lossy().into_owned(), Json::Array(blocks))
        });
        items.push(("folds", Json::Object(files.collect())));
    }
    if !session.outline.is_empty() {
        let files = session.outline.iter().map(|(file, symbols)| {
            let symbols = symbols.iter().cloned().map(Json::String).collect();
            (file.to_string_lossy().into_owned(), Json::Array(symbols))
        });
        items.push(("outline", Json::Object(files.collect())));
    }
    if let Some(t) = &session.terminal {
        let mut fields = vec![
            ("tabs", Json::Array(t.tabs.iter().map(path).collect())),
            ("active", Json::Number(t.active as f64)),
            ("open", Json::Bool(t.open)),
        ];
        // 没有最大化时不写。
        if t.maximized {
            fields.push(("maximized", Json::Bool(true)));
        }
        if t.other_open {
            fields.push(("otherOpen", Json::Bool(true)));
        }
        if t.other_maximized {
            fields.push(("otherMaximized", Json::Bool(true)));
        }
        if let Some(right) = t.right {
            fields.push(("right", Json::Bool(right)));
        }
        // 都没起名字时不写。
        if t.names.iter().any(|n| !n.is_empty()) {
            let names = t.names.iter().map(|n| Json::String(n.clone()));
            fields.push(("names", Json::Array(names.collect())));
        }
        // 都是默认 shell 时不写。
        if t.shells.iter().any(|s| !s.is_empty()) {
            let shells = t.shells.iter().map(|s| Json::String(s.clone()));
            fields.push(("shells", Json::Array(shells.collect())));
        }
        // 都没保存输出时不写。
        if t.outputs.iter().any(|o| !o.is_empty()) {
            let outputs = t.outputs.iter().map(|o| Json::String(o.clone()));
            fields.push(("outputs", Json::Array(outputs.collect())));
        }
        if let Some(groups) = terminal_groups_json(&t.groups) {
            fields.push(("groups", groups));
        }
        items.push(("terminal", Json::object(fields)));
    }
    if let Some(run) = &session.run {
        items.push(("run", Json::String(run.clone())));
    }
    if let Some(folder) = &session.run_folder {
        items.push(("runFolder", path(folder)));
    }
    if let Some(cwd) = &session.run_cwd {
        items.push(("runCwd", Json::String(cwd.clone())));
    }
    if let Some(python) = &session.python {
        items.push(("python", path(python)));
    }
    if !session.folders.is_empty() {
        let folders = session.folders.iter().map(&path);
        items.push(("folders", Json::Array(folders.collect())));
    }
    if session.readonly_all {
        items.push(("readOnlyAll", Json::Bool(true)));
    }
    if !session.readonly.is_empty() {
        let files = session.readonly.iter().map(&path);
        items.push(("readOnly", Json::Array(files.collect())));
    }
    if !session.pinned.is_empty() {
        let files = session.pinned.iter().map(&path);
        items.push(("pinned", Json::Array(files.collect())));
    }
    if !session.recent_files.is_empty() {
        let files = session.recent_files.iter().map(&path);
        items.push(("recentFiles", Json::Array(files.collect())));
    }
    items.extend(chosen_json(&session.languages).map(|json| ("languages", json)));
    items.extend(chosen_json(&session.encodings).map(|json| ("encodings", json)));
    items.extend(page_tabs_json(&session.page_tabs).map(|json| ("pageTabs", json)));
    if !session.lsp_origins.is_empty() {
        let map: BTreeMap<String, Json> = session
            .lsp_origins
            .iter()
            .map(|(file, root)| (file.to_string_lossy().into_owned(), path(root)))
            .collect();
        items.push(("lspOrigins", Json::Object(map)));
    }
    if let Some(name) = &session.name {
        items.push(("name", Json::String(name.clone())));
    }
    if let Some(project) = &session.project {
        items.push(("project", path(project)));
    }
    // 展开是默认状态，不写。
    if session.sidebar_hidden {
        items.push(("sidebarHidden", Json::Bool(true)));
    }
    if session.outline_open {
        items.push(("outlineOpen", Json::Bool(true)));
    }
    if !session.sections.is_empty() {
        items.push(("sections", sections_json(&session.sections)));
    }
    if session.open_editors {
        items.push(("openEditors", Json::Bool(true)));
    }
    if let Some(frame) = &session.window {
        items.push(("window", window_json(frame)));
    }
    if let Some(panes) = &session.panes {
        items.push(("panes", panes_json(panes)));
    }
    if let Some(repositories) = repositories_json(&session.repositories) {
        items.push(("repositories", repositories));
    }
    if let Some(aux) = &session.aux {
        items.push(("aux", aux_json(aux)));
    }
    Json::object(items)
}

/// 读出状态文件中的一个现场；`folder` 是它所属的目录，没有打开目录的窗口的现场为空路径。
///
/// 早先各目录的现场里记的阅读位置放进 `earlier`，由调用方并入 `places`。
pub(super) fn read_session(
    value: &Json,
    folder: PathBuf,
    earlier: &mut Vec<(PathBuf, (usize, f32))>,
) -> Option<Session> {
    let s = value.as_object()?;
    let tabs: Vec<Tab> = s
        .get("files")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(read_tab)
        .collect();
    let active = s
        .get("active")
        .and_then(Json::as_number)
        .filter(|n| *n >= 0.0 && n.fract() == 0.0)
        .map(|n| n as usize)
        .filter(|&i| i < tabs.len());
    let folds = s
        .get("folds")
        .and_then(Json::as_object)
        .map(|files| {
            let line = |n: &Json| {
                let n = n.as_number().filter(|n| *n >= 0.0 && n.fract() == 0.0)?;
                Some(n as usize)
            };
            let block = |pair: &Json| match pair.as_array()? {
                [start, end] => Some((line(start)?, line(end)?)),
                _ => None,
            };
            files
                .iter()
                .filter(|(path, _)| !path.is_empty())
                .map(|(path, blocks)| {
                    let blocks = blocks.as_array().unwrap_or_default();
                    let blocks = blocks.iter().filter_map(block);
                    (PathBuf::from(path), blocks.filter(|(s, e)| s < e).collect())
                })
                .filter(|(_, blocks): &(PathBuf, Vec<(usize, usize)>)| !blocks.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let outline = s
        .get("outline")
        .and_then(Json::as_object)
        .map(|files| {
            files
                .iter()
                .filter(|(path, _)| !path.is_empty())
                .map(|(path, symbols)| {
                    let symbols = symbols
                        .as_array()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(Json::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    (PathBuf::from(path), symbols)
                })
                .filter(|(_, symbols): &(PathBuf, Vec<String>)| !symbols.is_empty())
                .collect()
        })
        .unwrap_or_default();
    // 早先各目录的现场里记的阅读位置：并入 `places`。
    for key in ["pdfPlaces", "bookPlaces"] {
        earlier.extend(read_views(s.get(key)));
    }
    let terminal = s.get("terminal").and_then(Json::as_object).and_then(|t| {
        let number = |key| {
            t.get(key)
                .and_then(Json::as_number)
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        let tabs: Vec<PathBuf> = t
            .get("tabs")?
            .as_array()?
            .iter()
            .filter_map(Json::as_str)
            .map(PathBuf::from)
            .collect();
        let shells = t.get("shells").and_then(Json::as_array).map(|shells| {
            let shells = shells.iter().map(|s| s.as_str().unwrap_or_default());
            shells.map(str::to_owned).collect()
        });
        let names = t.get("names").and_then(Json::as_array).map(|names| {
            let names = names.iter().map(|n| n.as_str().unwrap_or_default());
            names.map(str::to_owned).collect()
        });
        // 只认由字母、数字和 `-` 组成的文件名：状态文件被改过时也不会指到目录外的文件。
        let outputs = t.get("outputs").and_then(Json::as_array).map(|outputs| {
            let plain = |o: &&str| o.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            let outputs = outputs
                .iter()
                .map(|o| o.as_str().filter(plain).unwrap_or_default());
            outputs.map(str::to_owned).collect()
        });
        let groups = read_terminal_groups(t, tabs.len());
        (!tabs.is_empty()).then(|| TerminalSession {
            active: number("active").map_or(0, |n| (n as usize).min(tabs.len() - 1)),
            tabs,
            names: names.unwrap_or_default(),
            shells: shells.unwrap_or_default(),
            outputs: outputs.unwrap_or_default(),
            open: t.get("open").and_then(Json::as_bool).unwrap_or(false),
            maximized: t.get("maximized").and_then(Json::as_bool).unwrap_or(false),
            other_open: t.get("otherOpen").and_then(Json::as_bool).unwrap_or(false),
            other_maximized: t
                .get("otherMaximized")
                .and_then(Json::as_bool)
                .unwrap_or(false),
            right: t.get("right").and_then(Json::as_bool),
            groups,
        })
    });
    let folders = (s
        .get("folders")
        .and_then(Json::as_array)
        .into_iter()
        .flatten())
    .filter_map(Json::as_str)
    .map(PathBuf::from)
    .collect();
    let readonly = (s
        .get("readOnly")
        .and_then(Json::as_array)
        .into_iter()
        .flatten())
    .filter_map(Json::as_str)
    .map(PathBuf::from)
    .collect();
    let pinned = (s
        .get("pinned")
        .and_then(Json::as_array)
        .into_iter()
        .flatten())
    .filter_map(Json::as_str)
    .map(PathBuf::from)
    .collect();
    let mut recent_files = Vec::new();
    for path in (s
        .get("recentFiles")
        .and_then(Json::as_array)
        .into_iter()
        .flatten())
    .filter_map(Json::as_str)
    .filter(|p| !p.is_empty())
    .map(PathBuf::from)
    {
        if !recent_files.contains(&path) && recent_files.len() < super::MAX_RECENT_FILES {
            recent_files.push(path);
        }
    }
    Some(Session {
        folder,
        active,
        bookmarks: marked_lines(s, "bookmarks"),
        breakpoints: marked_lines(s, "breakpoints"),
        outline,
        folds,
        terminal,
        run: s.get("run").and_then(Json::as_str).map(str::to_owned),
        run_folder: s.get("runFolder").and_then(Json::as_str).map(PathBuf::from),
        run_cwd: s.get("runCwd").and_then(Json::as_str).map(str::to_owned),
        python: s.get("python").and_then(Json::as_str).map(PathBuf::from),
        folders,
        readonly,
        pinned,
        languages: read_chosen(s, "languages"),
        encodings: read_chosen(s, "encodings"),
        readonly_all: s.get("readOnlyAll").and_then(Json::as_bool) == Some(true),
        name: s.get("name").and_then(Json::as_str).map(str::to_owned),
        project: s.get("project").and_then(Json::as_str).map(PathBuf::from),
        sidebar_hidden: (s.get("sidebarHidden").and_then(Json::as_bool)).unwrap_or(false),
        outline_open: (s.get("outlineOpen").and_then(Json::as_bool)).unwrap_or(false),
        sections: read_sections(s.get("sections")),
        open_editors: (s.get("openEditors").and_then(Json::as_bool)).unwrap_or(false),
        window: (s.get("window").and_then(Json::as_object)).and_then(window_frame),
        panes: s.get("panes").and_then(read_panes),
        repositories: read_repositories(s),
        aux: read_aux(s),
        page_tabs: read_page_tabs(s, tabs.len()),
        tabs,
        lsp_origins: read_chosen(s, "lspOrigins")
            .into_iter()
            .map(|(file, root)| (file, PathBuf::from(root)))
            .collect(),
        recent_files,
    })
}

/// 读出现场中的一个标签，已保存的文件记录路径，未保存过的新文件写成
/// `{"untitled": 备份文件名}`。
fn read_tab(value: &Json) -> Option<Tab> {
    if let Some(path) = crate::files::read_tab_path(value) {
        return Some(Tab::File(path));
    }
    let name = value.as_object()?.get("untitled")?.as_str()?;
    (!name.is_empty()).then(|| Tab::Untitled(name.to_owned()))
}

/// 读取现场 `s` 中名为 `key` 的各文件标记的行（行号从 0 起），略过没有行的文件。
fn marked_lines(s: &BTreeMap<String, Json>, key: &str) -> Vec<(PathBuf, Vec<usize>)> {
    (s.get(key).and_then(Json::as_object).into_iter().flatten())
        .filter(|(path, _)| !path.is_empty())
        .map(|(path, lines)| {
            let lines = (lines.as_array().unwrap_or_default().iter())
                .filter_map(Json::as_number)
                .filter(|n| *n >= 0.0 && n.fract() == 0.0)
                .map(|n| n as usize)
                .collect();
            (PathBuf::from(path), lines)
        })
        .filter(|(_, lines): &(PathBuf, Vec<usize>)| !lines.is_empty())
        .collect()
}
