//! 告知插件最近的项目和各窗口开着的项目：请求 `winc/getProjects` 与变化时的通知
//! `winc/projectsChanged`。
//!
//! 要求获准的 `projects` 权限。获准的插件还可以用 `winc/openFolder` 打开列表中的项目。

use std::path::Path;

use super::events::live;
use super::messages::{self, Reason, Request};
use super::place::{FileRef, file_fields};
use super::*;
use crate::winc::WindowKey;

/// 两次比较项目列表之间的最短间隔（250 毫秒）：每次比较要取全部项目的名称。
const GAP: Duration = Duration::from_millis(250);

/// 列表中的一个项目。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Project {
    /// 目录或项目文件，与最近列表中的写法相同。
    path: PathBuf,
    name: String,
    pinned: bool,
    /// 打开的时间（Unix 时间，毫秒），没有记录时为 `None`。
    opened: Option<u64>,
    /// 开着它的窗口。
    window: Option<WindowKey>,
}

/// 一个进程的 `winc/projectsChanged` 通知。
#[derive(Debug)]
pub(super) struct Watch {
    /// 最近告知的列表。
    sent: Vec<Project>,
    /// 最近一次比较的时刻。
    at: Instant,
}

/// 读取 `winc/getProjects` 的参数，返回是否开启通知，省略时不改变。
pub(super) fn get_projects(params: &Json) -> Result<Request, Reason> {
    Ok(Request::Projects(messages::optional_bool(
        params,
        "winc/getProjects",
        "watch",
    )?))
}

/// 窗口 `key` 在协议中的编号，没有编号时为 `null`。
pub(super) fn window_number(key: Option<WindowKey>) -> Json {
    key.map_or(Json::Null, |key| Json::Number(f64::from(key.number())))
}

/// `{projects}`，不能写成 JSON 文字的路径略去。
fn list(projects: &[Project]) -> Json {
    let items = projects.iter().filter_map(|project| {
        let (path, remote) = file_fields(Some(&project.path));
        if path == Json::Null && remote == Json::Null {
            return None;
        }
        let opened = project.opened;
        Some(Json::object([
            ("path", path),
            ("remote", remote),
            ("name", Json::String(project.name.clone())),
            ("pinned", Json::Bool(project.pinned)),
            (
                "openedAt",
                opened.map_or(Json::Null, |at| Json::Number(at as f64)),
            ),
            ("window", window_number(project.window)),
        ]))
    });
    Json::object([("projects", Json::Array(items.collect()))])
}

impl App {
    /// 最近列表中的项目，之后是各窗口开着而不在最近列表中的项目。
    fn code_projects(&self) -> Vec<Project> {
        let open = self.link.shared.open_project_windows();
        let recent = &self.state.recent;
        let others = (open.iter().map(|(_, path)| path)).filter(|path| !recent.contains(path));
        (recent.iter().chain(others))
            .map(|path| Project {
                path: path.clone(),
                name: self.recent_title(path),
                pinned: self.state.recent_pinned(path),
                opened: self.state.recent_opened(path, true).map(|at| at / 1000),
                window: (open.iter())
                    .find(|(_, open)| open == path)
                    .map(|(key, _)| *key),
            })
            .collect()
    }

    /// 返回项目列表，`watch` 有值时同时开启或停止变化的通知。
    pub(super) fn code_get_projects(
        &mut self,
        plugin: &str,
        watch: Option<bool>,
    ) -> Result<Json, (i32, String)> {
        if !self.code_has_permission(plugin, &Permission::Projects) {
            return Err(host::denied());
        }
        let projects = self.code_projects();
        let answer = list(&projects);
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some((process, watch)) = process.zip(watch) {
            process.projects = watch.then(|| Watch {
                sent: projects,
                at: Instant::now(),
            });
        }
        Ok(answer)
    }

    /// 列表变化时向开启了通知的进程发出 `winc/projectsChanged`，返回下一次需要比较的时刻。
    pub(super) fn code_projects_tick(&mut self, now: Instant) -> Option<Instant> {
        let watches = (self.plugins.as_ref()?.code.running.values())
            .filter(|process| live(process))
            .filter_map(|process| process.projects.as_ref());
        let next = watches.map(|watch| watch.at + GAP).min()?;
        if now < next {
            return Some(next);
        }
        let projects = self.code_projects();
        let mut body = None;
        for process in self.plugins.as_mut()?.code.running.values_mut() {
            if !live(process) {
                continue;
            }
            let Some(watch) = &mut process.projects else {
                continue;
            };
            watch.at = now;
            if watch.sent == projects {
                continue;
            }
            watch.sent.clone_from(&projects);
            let body = body.get_or_insert_with(|| {
                messages::notification("winc/projectsChanged", list(&projects))
            });
            process.send(body.clone(), now);
        }
        None
    }

    /// 插件 `plugin` 获准读取的项目列表中位置为 `folder` 的项目，不在列表中或未获准时为 `None`。
    pub(super) fn code_listed_project(&self, plugin: &str, folder: &FileRef) -> Option<PathBuf> {
        if !self.code_has_permission(plugin, &Permission::Projects) {
            return None;
        }
        let open = self.link.shared.open_project_windows();
        let open = open.iter().map(|(_, path)| path);
        (self.state.recent.iter().chain(open))
            .find(|path| at(path, folder))
            .cloned()
    }
}

/// `path` 的位置是否为 `folder`。
fn at(path: &Path, folder: &FileRef) -> bool {
    match (file_fields(Some(path)), folder) {
        ((Json::String(path), _), FileRef::Local(wanted)) => path == *wanted,
        ((_, remote), FileRef::Remote { host, path }) => {
            let field = |name| remote.get(name).and_then(Json::as_str);
            field("host") == Some(host) && field("path") == Some(path)
        }
        _ => false,
    }
}
