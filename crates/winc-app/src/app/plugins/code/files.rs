//! 文件变化的通知 `winc/filesChanged`，插件用 `winc/watchFiles` 按文件名模式开启。
//!
//! 变化来自窗口对打开的目录和附加目录的监视，插件不增加新的监视。没有开启通知的进程时只多
//! 一次遍历。

use std::path::Path;

use winc_editor::PathFilter;

use super::messages::{self, Reason, Request};
use super::place::place;
use super::*;

const METHOD: &str = "winc/watchFiles";
/// `patterns` 中模式的个数上限。
pub(super) const MAX_PATTERNS: usize = 64;
/// 单个模式的字节数上限。
pub(super) const MAX_PATTERN: usize = 256;
/// 一条 `winc/filesChanged` 最多列出的位置数，更多时只告知需要重新扫描。
pub(super) const MAX_FILES: usize = 1000;

/// 读取 `winc/watchFiles` 的参数：`patterns` 为 `null` 时停止通知。
pub(super) fn watch_files(params: &Json) -> Result<Request, Reason> {
    let bad = || Reason::BadParams {
        method: METHOD,
        field: "patterns",
    };
    let patterns = match params.get("patterns") {
        Some(Json::Null) => None,
        Some(Json::Array(list)) if (1..=MAX_PATTERNS).contains(&list.len()) => Some(
            (list.iter())
                .map(|pattern| {
                    (pattern.as_str())
                        .filter(|text| !text.trim().is_empty() && text.len() <= MAX_PATTERN)
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(bad)?,
        ),
        _ => return Err(bad()),
    };
    Ok(Request::WatchFiles(patterns))
}

impl App {
    /// 按 `patterns` 开始或停止告知插件 `plugin` 文件变化。须有读取文件的权限。
    pub(super) fn code_watch_files(
        &mut self,
        plugin: &str,
        patterns: Option<Vec<String>>,
    ) -> Result<Json, (i32, String)> {
        let filter = match patterns {
            None => None,
            Some(patterns) => {
                self.code_file_root(plugin)?;
                // 模式与相对于所在目录的路径比较，各目录共用一份编译结果。
                let filter = PathFilter::including(Path::new(""), &patterns);
                Some(filter.map_err(|error| (messages::INVALID_PARAMS, error.to_string()))?)
            }
        };
        let process = (self.plugins.as_mut())
            .and_then(|p| p.code.running.get_mut(plugin))
            .ok_or_else(host::lost)?;
        process.watching = filter;
        Ok(Json::Object(BTreeMap::new()))
    }

    /// 把打开的目录和附加目录中变化的 `paths` 告知开启了通知的进程，`rescan` 为真时 `paths`
    /// 不完整。`origin` 是另外监视的目录：附加目录，或文件树中展开的链接。工作区权限只包括打开的
    /// 目录，不包括链接指向的目录。
    pub(in crate::app) fn code_files_changed(
        &mut self,
        rescan: bool,
        paths: &[PathBuf],
        origin: Option<&Path>,
    ) {
        let watching: Vec<String> = match &self.plugins {
            Some(plugins) => (plugins.code.running.iter())
                .filter(|(_, process)| process.watching.is_some() && process.running())
                .map(|(name, _)| name.clone())
                .collect(),
            None => return,
        };
        if watching.is_empty() || !rescan && paths.is_empty() {
            return;
        }
        let extra = self.extra_folders();
        let root = self.editor.root().map(Path::to_path_buf);
        for plugin in watching {
            let Ok(scope) = self.code_file_root(&plugin) else {
                continue;
            };
            if scope.is_some() && origin.is_some_and(|dir| Some(dir) != root.as_deref()) {
                continue;
            }
            let extra = extra.as_slice();
            let extra = if scope.is_some() { &[] } else { extra };
            let folders: Vec<&Path> = (root.iter().chain(extra)).map(PathBuf::as_path).collect();
            let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(&plugin));
            let Some(process) = process else {
                continue;
            };
            let Some(filter) = process.watching.clone() else {
                continue;
            };
            let mut files = Vec::new();
            if !rescan {
                files.extend(
                    (paths.iter())
                        .filter(|path| {
                            (folders.iter())
                                .filter_map(|folder| path.strip_prefix(folder).ok())
                                .any(|inner| filter.includes(inner))
                        })
                        .take(MAX_FILES + 1),
                );
                if files.is_empty() {
                    continue;
                }
            }
            let rescan = rescan || files.len() > MAX_FILES;
            if rescan {
                files.clear();
            }
            let files = files.into_iter().map(|path| place(Some(path))).collect();
            let params = Json::object([
                ("files", Json::Array(files)),
                ("rescan", Json::Bool(rescan)),
            ]);
            process.send(
                messages::notification("winc/filesChanged", params),
                Instant::now(),
            );
        }
    }
}
