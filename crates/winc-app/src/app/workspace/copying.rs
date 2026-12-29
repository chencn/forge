//! 文件树里在后台进行的复制（拖入、粘贴、从远端下载）：超过一定时间还没有结束时在右上角显示
//! 进度，可以取消。

use std::sync::Arc;
use std::time::{Duration, Instant};

use winc_editor::Copying;
use winc_editor::paste::{CopyError, DownloadOutcome};
use winc_i18n::t;
use winc_preview::image::size_label;

use super::*;

/// 复制开始后多久还没有结束才显示进度（800 ms）：很快结束的复制不显示提示。
///
/// 取值与常见编辑器在资源管理器中复制、上传文件时显示进度之前的等待一致。
const PROGRESS_DELAY: Duration = Duration::from_millis(800);

/// 进度上的数字每隔多久更新一次（1 秒）：更新更频繁时数字跳动，难以读出。
///
/// 取值与常见编辑器上传文件时进度文字的更新间隔一致。
const PROGRESS_REFRESH: Duration = Duration::from_secs(1);

/// 文件树里正在后台进行的各次复制。
#[derive(Default)]
pub struct Copies {
    /// 尚未结束的各次复制，按开始的先后；以及是否是从远端下载。
    running: Vec<(Arc<Copying>, bool)>,
    /// 下一次显示或更新进度的时刻；没有复制在进行时为 `None`。
    due: Option<Instant>,
    /// 拖入文件树后尚未开始复制的各项，按目标目录分组。
    dropped: Vec<(PathBuf, Vec<PathBuf>)>,
}

/// 复制 `copying` 的进度说明：正在复制的一项的名字和已复制的大小，单个文件时还有总大小；
/// `download` 时说下载。
fn progress_label(copying: &Copying, download: bool) -> String {
    let (name, total) = copying.item();
    let done = size_label(copying.copied());
    match (total, download) {
        (Some(total), false) => t!(
            "workspace-tree-copying-file",
            name = name,
            done = done,
            total = size_label(total)
        ),
        (Some(total), true) => t!(
            "workspace-download-file",
            name = name,
            done = done,
            total = size_label(total)
        ),
        (None, false) => t!("workspace-tree-copying-folder", name = name, done = done),
        (None, true) => t!("workspace-download-folder", name = name, done = done),
    }
}

/// 把一次复制的结果 `result` 分成复制好的各项和失败的原因（由 `failed` 写出）；`copying` 被取消时
/// 不算失败，取消之前复制好的各项仍然列出。
pub(in crate::app) fn copy_outcome(
    result: Result<Vec<PathBuf>, CopyError>,
    copying: &Copying,
    failed: impl FnOnce(&Path, &std::io::Error) -> String,
) -> (Vec<PathBuf>, Option<String>) {
    match result {
        Ok(done) => (done, None),
        Err(CopyError { done, .. }) if copying.is_cancelled() => (done, None),
        Err(CopyError { path, error, done }) => (done, Some(failed(&path, &error))),
    }
}

impl App {
    /// 在后台执行一次复制 `work`，完成后把它的结果经 `done` 包成事件送回界面线程；`remote` 表示
    /// 有一侧在远端主机上，`download` 表示是从远端下载（进度和取消时这样说）。没有事件循环
    /// （测试中）时就地执行，返回结果。
    ///
    /// 内容经网络传输时可能很久，不占用共用的线程池。
    pub(in crate::app) fn spawn_copy<R: Send + 'static>(
        &mut self,
        remote: bool,
        download: bool,
        work: impl FnOnce(&Copying) -> R + Send + 'static,
        done: impl FnOnce(R, Arc<Copying>) -> UserEvent + Send + 'static,
    ) -> Option<R> {
        let copying = Arc::new(Copying::default());
        let Some(proxy) = self.link.proxy.clone() else {
            return Some(winc_backend::remote::allow_blocking(|| work(&copying)));
        };
        (self.panels.tree.copies.running).push((Arc::clone(&copying), download));
        if self.panels.tree.copies.due.is_none() {
            self.panels.tree.copies.due = Some(Instant::now() + PROGRESS_DELAY);
        }
        let task = move || {
            let result = work(&copying);
            let _ = proxy.send_event(done(result, copying));
        };
        if remote {
            winc_editor::background::spawn_blocking(task);
        } else {
            winc_editor::background::spawn(task);
        }
        None
    }

    /// 记下拖进目录 `dir` 的 `path`，同一次放下的各项在 [`Self::copy_tick`] 时依次复制：各自
    /// 同时复制时，重名的项会选中同一个空闲的名字，后写的覆盖先写的。
    pub(in crate::app) fn queue_dropped_copy(&mut self, path: PathBuf, dir: PathBuf) {
        let dropped = &mut self.panels.tree.copies.dropped;
        match dropped.iter_mut().find(|(to, _)| *to == dir) {
            Some((_, paths)) => paths.push(path),
            None => dropped.push((dir, vec![path])),
        }
    }

    /// 复制 `copying` 结束：不再显示它的进度，返回它是否是被取消的。
    pub(in crate::app) fn copy_finished(&mut self, copying: &Arc<Copying>) -> bool {
        let copies = &mut self.panels.tree.copies;
        let download = (copies.running.iter()).any(|(other, d)| Arc::ptr_eq(other, copying) && *d);
        copies
            .running
            .retain(|(other, _)| !Arc::ptr_eq(other, copying));
        if copies.running.iter().all(|(other, _)| other.is_cancelled()) {
            copies.due = None;
            self.dismiss_notice(NoticeKey::Copy);
        }
        if copying.is_cancelled() {
            self.flash(match download {
                true => t!("workspace-download-canceled"),
                false => t!("workspace-tree-copy-canceled"),
            });
        }
        copying.is_cancelled()
    }

    /// 把远端的各项 `paths` 下载到本机的目录 `dir`（文件树的「下载…」），在后台进行。
    ///
    /// 目录连同其中的内容一起下载；重名时不覆盖，副本改名（见 `winc_editor::paste::copy_into`）。
    pub(in crate::app) fn download(&mut self, paths: Vec<PathBuf>, dir: PathBuf) {
        let copy =
            move |copying: &Copying| winc_editor::paste::download_into(&paths, &dir, copying);
        let done = |outcome, copying| UserEvent::Downloaded(outcome, copying);
        if let Some(outcome) = self.spawn_copy(true, true, copy, done) {
            self.downloaded(outcome, false);
        }
    }

    /// 下载结束后提示结果：出错时提示出错位置和原因，否则提示已下载的内容，并提供在文件管理器中
    /// 显示的按钮；有跳过的子项时一并列出，以警告级别提示。`canceled` 为真时不提示。
    pub(in crate::app) fn downloaded(&mut self, outcome: DownloadOutcome, canceled: bool) {
        self.request_redraw();
        if canceled {
            return;
        }
        let DownloadOutcome {
            done,
            skipped,
            failed,
        } = outcome;
        let list = (!skipped.is_empty()).then(|| skipped_list(&skipped));
        if let Some((name, error)) = failed {
            let error = error.to_string();
            let failed = t!("workspace-download-failed", name = name, error = error);
            let message = match list {
                Some(paths) => t!(
                    "workspace-download-failed-skipped",
                    failed = failed,
                    paths = paths
                ),
                None => failed,
            };
            self.notify(NoticeKind::Error, message);
            return;
        }
        let Some(last) = done.last().cloned() else {
            return;
        };
        let downloaded = match done.as_slice() {
            [one] => t!(
                "workspace-download-done-one",
                name = winc_editor::display_name(one)
            ),
            many => t!("workspace-download-done-many", count = many.len()),
        };
        let (kind, message) = match list {
            Some(paths) => {
                let count = skipped.len();
                let message = t!(
                    "workspace-download-skipped",
                    downloaded = downloaded,
                    count = count,
                    paths = paths
                );
                (NoticeKind::Warning, message)
            }
            None => (NoticeKind::Done, downloaded),
        };
        self.notify_with(kind, message, NoticeAction::Reveal(last));
    }

    /// 取消正在进行的各次复制：各自正在复制的一项停止，已复制完的各项保留。
    pub(in crate::app) fn cancel_copies(&mut self) {
        for (copying, _) in &self.panels.tree.copies.running {
            copying.cancel();
        }
        self.panels.tree.copies.due = None;
    }

    /// 到时刻时显示或更新复制的进度，返回下一次的时刻；没有复制在进行时返回 `None`。
    ///
    /// 显示最早开始的一次。拖入文件树的各项在此开始复制。
    pub(in crate::app) fn copy_tick(&mut self, now: Instant) -> Option<Instant> {
        for (dir, paths) in std::mem::take(&mut self.panels.tree.copies.dropped) {
            self.copy_entries_into(paths, dir);
        }
        let due = self.panels.tree.copies.due?;
        if now < due {
            return Some(due);
        }
        let running =
            (self.panels.tree.copies.running.iter()).find(|(copying, _)| !copying.is_cancelled());
        if let Some(message) = running.map(|(copying, download)| progress_label(copying, *download))
        {
            self.pin_notice(NoticeKey::Copy, message, NoticeAction::CancelCopy);
        }
        let next = now + PROGRESS_REFRESH;
        self.panels.tree.copies.due = Some(next);
        Some(next)
    }
}

/// 提示中最多列出的跳过项数；提示框宽度有限，超出部分只给出数目。
const SKIPPED_SHOWN: usize = 3;

/// 生成提示中的跳过项列表，超过 [`SKIPPED_SHOWN`] 项时只列出前几项。
fn skipped_list(skipped: &[winc_editor::paste::Skipped]) -> String {
    let shown = skipped.iter().take(SKIPPED_SHOWN).map(|item| {
        t!(
            "workspace-download-skipped-item",
            name = item.name.clone(),
            reason = item.reason.clone()
        )
    });
    let paths = shown.collect::<Vec<_>>().join(t!("common-list-separator"));
    match skipped
        .len()
        .checked_sub(SKIPPED_SHOWN)
        .filter(|rest| *rest > 0)
    {
        Some(rest) => t!(
            "workspace-download-skipped-more",
            paths = paths,
            rest = rest
        ),
        None => paths,
    }
}

#[cfg(test)]
mod tests {}
