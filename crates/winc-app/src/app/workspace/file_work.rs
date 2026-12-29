//! 改动文件的操作（新建、改名、移动、删除）在哪个线程上执行。
//!
//! 本机的文件除删除以外在没有尚未完成的操作时就地执行，结果立即处理。远端主机上的文件要等待
//! 网络，界面线程不发出远端的请求（见 [`winc_backend::remote::forbid_blocking`]），删除的耗时随
//! 目录的规模增长：这些操作访问磁盘的部分交给后台线程，完成后回到界面线程更新文件树。后台的操作
//! 与远端文档的保存在同一个线程上按提交的顺序执行，其间发起的本机操作也排在它们之后。操作尚未完成
//! 时，受它影响的文档的后台保存推迟到它完成之后，因为文档的路径要等操作的结果回到界面线程才更新，
//! 期间从磁盘上删除的文档不再自动保存。

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use winc_editor::DocumentId;

use crate::app::{App, UserEvent};

/// 后台执行的结果，类型由发起时的两个闭包约定。
type Outcome = Box<dyn Any + Send>;

/// 一个操作的编号和它的结果。
type Done = (u64, Outcome);

/// 结果回到界面线程后的处理。
type Then = Box<dyn FnOnce(&mut App, Outcome)>;

/// 尚未完成的操作：它改动的路径（为 `None` 时可能是本机的任何路径），以及完成后的处理。
type Pending = (Option<Vec<PathBuf>>, Then);

/// 正在后台执行的文件操作。
pub(in crate::app) struct FileWork {
    /// 下一个操作的编号。
    next: u64,
    /// 尚未完成的操作，按编号取用。
    pending: HashMap<u64, Pending>,
    /// 操作完成之前被推迟的后台保存：文档、保存后是否不提示，以及是否原样写出。
    pub(in crate::app) deferred: Vec<(DocumentId, bool, bool)>,
    results: (mpsc::Sender<Done>, mpsc::Receiver<Done>),
}

impl Default for FileWork {
    fn default() -> Self {
        Self {
            next: 0,
            pending: HashMap::new(),
            deferred: Vec::new(),
            results: mpsc::channel(),
        }
    }
}

impl App {
    /// 执行访问磁盘的 `work`，再在界面线程上以其结果调用 `then`。
    ///
    /// `at` 是操作涉及的路径：在本机且没有尚未完成的操作时就地执行，`then` 在返回之前调用。在
    /// 远端主机上或前面的操作尚未完成时同 [`App::file_work_in_background`]。
    pub(in crate::app) fn file_work<T: Send + 'static>(
        &mut self,
        at: &Path,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + 'static,
    ) {
        if !winc_backend::is_remote(at) && !self.file_work_pending() {
            let outcome = work();
            then(self, outcome);
            return;
        }
        let changes = winc_backend::is_remote(at).then(|| vec![at.to_path_buf()]);
        self.file_work_in_background(changes, work, then);
    }

    /// 在后台线程上按提交的顺序执行 `work`，`then` 稍后由 [`App::poll_file_work`] 以其结果调用。
    /// `changes` 是 `work` 改动的路径，为 `None` 时可能是本机的任何路径。
    pub(in crate::app) fn file_work_in_background<T: Send + 'static>(
        &mut self,
        changes: Option<Vec<PathBuf>>,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + 'static,
    ) {
        let id = self.disk.file_work.next;
        self.disk.file_work.next += 1;
        let then: Then = Box::new(move |app, outcome| {
            // 结果的类型就是 `work` 的返回类型，两者在同一次调用中给出。
            if let Ok(outcome) = outcome.downcast::<T>() {
                then(app, *outcome);
            }
        });
        self.disk.file_work.pending.insert(id, (changes, then));
        let sender = self.disk.file_work.results.0.clone();
        self.spawn_ordered_then(UserEvent::FileWorked, move || {
            let outcome: Outcome = Box::new(work());
            let _ = sender.send((id, outcome));
        });
    }

    /// 处理后台完成的文件操作。
    pub(in crate::app) fn poll_file_work(&mut self) {
        while let Ok((id, outcome)) = self.disk.file_work.results.1.try_recv() {
            if let Some((_, then)) = self.disk.file_work.pending.remove(&id) {
                then(self, outcome);
            }
        }
        if self.disk.file_work.pending.is_empty() {
            for (id, quiet, as_is) in std::mem::take(&mut self.disk.file_work.deferred) {
                // 自动保存不写回期间已从磁盘上删除的文档。
                let deleted = (self.editor.document(id)).is_some_and(|d| d.deleted_on_disk());
                if !(quiet && deleted) {
                    self.write_document_as(id, None, quiet, true, as_is);
                }
            }
        }
    }

    /// 是否有尚未完成的后台文件操作。
    pub(in crate::app) fn file_work_pending(&self) -> bool {
        !self.disk.file_work.pending.is_empty()
    }

    /// 尚未完成的后台文件操作是否可能影响文档的路径 `path`。远端的文档总是受影响。
    pub(in crate::app) fn file_work_affects(&self, path: &Path) -> bool {
        let remote = winc_backend::is_remote(path);
        (self.disk.file_work.pending.values()).any(|(changes, _)| {
            remote
                || (changes.as_ref())
                    .is_none_or(|changed| changed.iter().any(|at| path.starts_with(at)))
        })
    }
}

#[cfg(test)]
mod tests;
