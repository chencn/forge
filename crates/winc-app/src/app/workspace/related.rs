//! 转到相关文件：切换到当前文件所在目录中主名相同的文件。
//!
//! 主名是文件名中第一个 `.` 之前的部分，开头的 `.` 不计。同目录中主名相同的文件（含当前文件）
//! 按文件名排序，打开当前文件的下一个，到末尾后回到第一个。目录在后台读取，远端主机上的目录
//! 同样适用。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use winc_editor::file_name;
use winc_editor::panes::PaneId;
use winc_i18n::t;

use super::*;

/// 最新一次跳转的来源和后台结果。重新发起跳转时丢弃上一请求的接收端。
pub(in crate::app) struct RelatedSearch {
    pub(in crate::app) pane: PaneId,
    pub(in crate::app) doc: DocumentId,
    pub(in crate::app) path: PathBuf,
    pub(in crate::app) result: Receiver<Option<PathBuf>>,
}

/// 返回 `name` 的主名：第一个 `.` 之前的部分，开头的 `.` 不计。
fn base_name(name: &str) -> &str {
    let start = usize::from(name.starts_with('.'));
    name[start..]
        .find('.')
        .map_or(name, |at| &name[..start + at])
}

/// 返回 `current` 所在目录中，按文件名排序的相关文件里排在 `current` 之后的一个；到末尾
/// 后回到第一个。没有其他相关文件时返回 `None`。
fn next_related(current: &Path) -> Option<PathBuf> {
    let name = file_name(current)?;
    let base = base_name(&name);
    let mut related: Vec<(String, PathBuf)> = winc_backend::fs::read_dir(current.parent()?)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = file_name(&path)?.into_owned();
            let file = base_name(&name) == base
                && !entry.kind.is_dir()
                && !(entry.kind.is_symlink() && winc_backend::fs::is_dir(&path));
            file.then_some((name, path))
        })
        .collect();
    related.sort();
    let at = related.iter().position(|(_, path)| path == current)?;
    let (_, next) = &related[(at + 1) % related.len()];
    (next != current).then(|| next.clone())
}

impl App {
    /// 当前活动文档是否有文件路径。
    pub(in crate::app) fn go_to_related_file_available(&self) -> bool {
        self.editor.active().is_some_and(|doc| doc.path.is_some())
    }

    /// 在后台找出当前文件的下一个相关文件，找到后打开，没有时给出提示。
    pub(in crate::app) fn go_to_related_file(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let (sender, result) = mpsc::channel();
        self.disk.related = Some(RelatedSearch {
            pane: self.editor.panes.focused,
            doc: doc.id,
            path: path.clone(),
            result,
        });
        let remote = winc_backend::is_remote(&path);
        let job = move || {
            let _ = sender.send(next_related(&path));
        };
        // 远端的目录要等待网络，不占线程池中的线程。
        if remote {
            self.spawn_blocking_then(UserEvent::RelatedFound, job);
        } else {
            self.spawn_then(UserEvent::RelatedFound, job);
        }
    }

    /// 来源仍是当前窗格的活动文件时，打开相关文件，没有时提示。
    pub(in crate::app) fn poll_related_file(&mut self) {
        let Some(pending) = self.disk.related.as_ref() else {
            return;
        };
        let target = match pending.result.try_recv() {
            Ok(target) => target,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.disk.related = None;
                return;
            }
        };
        let current = self.editor.panes.focused == pending.pane
            && self.editor.active().is_some_and(|doc| {
                doc.id == pending.doc && doc.path.as_ref() == Some(&pending.path)
            });
        self.disk.related = None;
        if !current {
            return;
        }
        match target {
            Some(target) => self.open_path(&target),
            None => self.flash(t!("editor-related-file-not-found")),
        }
    }
}
