//! 按目录补全链接地址：已输入的地址含 `/` 时，列出最后一个 `/` 之前所指目录中的各项（目录在前，
//! 隐藏规则与文件树相同），按其后已输入的文字筛选；选中目录时写入目录名和 `/`，继续列出其中的各项。
//!
//! 相对地址从文档所在的目录起算，`/` 开头的为绝对路径，与预览打开链接时的解析相同。目录在后台经
//! `winc_backend` 读取，远端主机上的目录同样适用；本次补全中读过的目录不再重复读取。

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use winc_editor::{DirEntry, EntryKind};

use super::Hit;
use crate::app::preview::markdown::percent_decode;
use crate::app::{App, UserEvent};

/// 一个目录最多列出的项数（个）：列表可以滚动，项数再多也难以逐项浏览，且每帧需量出各行的宽度。
const FOLDER_ROWS: usize = 200;

/// 后台读好的目录及其各项，等界面线程取走（[`App::poll_link_folders`]）。
pub(super) type Listed = Arc<Mutex<Vec<(PathBuf, Vec<DirEntry>)>>>;

/// 把已输入的地址 `query` 分为目录部分（到最后一个 `/` 为止）和其后的文字；不含 `/` 或是网址时
/// 返回 `None`。
pub(super) fn split(query: &str) -> Option<(&str, &str)> {
    if query.contains("://") {
        return None;
    }
    let at = query.rfind('/')?;
    Some((&query[..=at], &query[at + 1..]))
}

/// 返回地址的目录部分 `typed`（以 `/` 结尾，可含 `%XX`）所指的目录：相对地址从文档 `doc` 所在的
/// 目录起算，`.`、`..` 按字面处理。未保存的文档只能解析绝对地址；指向网络主机的地址不解析。
fn typed_folder(doc: Option<&Path>, typed: &str) -> Option<PathBuf> {
    let typed = percent_decode(typed);
    if winc_backend::names_host(&typed) {
        return None;
    }
    let dir = doc.and_then(Path::parent);
    if let Some(dir) = dir.filter(|dir| winc_backend::is_remote(dir)) {
        return winc_backend::resolve(dir, &typed);
    }
    let path = Path::new(&typed);
    let joined = match path.is_absolute() {
        true => path.to_path_buf(),
        false => dir?.join(path),
    };
    let mut folder = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => _ = folder.pop(),
            part => folder.push(part),
        }
    }
    Some(folder)
}

impl App {
    /// 返回目录部分为 `typed`、其后已输入 `prefix` 的地址可补全的各项：名字以 `prefix` 开头（不区分
    /// 大小写）的目录和文件，不含当前文档；`image` 为真时只列出目录和图片。
    ///
    /// 目录尚未读过时返回 `Err(目录)`，由调用方交给后台读取（[`App::read_link_folder`]）；正在读取
    /// 或地址无法解析时返回空列表。只读取内存中的结果，可在界面线程调用。
    pub(super) fn entry_hits(
        &self,
        typed: &str,
        prefix: &str,
        image: bool,
    ) -> Result<Vec<Hit>, PathBuf> {
        let own = self.editor.active().and_then(|d| d.path.as_deref());
        let Some(dir) = typed_folder(own, typed) else {
            return Ok(Vec::new());
        };
        let entries = match &self.preview.markdown.suggest.folder {
            Some((read, entries)) if *read == dir => entries,
            _ => return Err(dir),
        };
        let Some(entries) = entries else {
            return Ok(Vec::new());
        };
        let prefix = percent_decode(prefix).to_lowercase();
        let shown = |entry: &&DirEntry| match entry.kind {
            EntryKind::Dir => true,
            EntryKind::File => {
                Some(entry.path.as_path()) != own
                    && (!image || winc_preview::image::is_image(&entry.path))
            }
        };
        Ok((entries.iter())
            .filter(|entry| entry.name.to_lowercase().starts_with(&prefix))
            .filter(shown)
            .take(FOLDER_ROWS)
            .map(|entry| {
                let folder = entry.kind == EntryKind::Dir;
                Hit::Entry(entry.name.clone(), entry.path.clone(), folder)
            })
            .collect())
    }

    /// 在后台读取目录 `dir` 的各项（读取失败时按空目录处理），读好后发送
    /// [`UserEvent::LinkFolderListed`]。
    pub(super) fn read_link_folder(&mut self, dir: PathBuf) {
        let suggest = &mut self.preview.markdown.suggest;
        suggest.folder = Some((dir.clone(), None));
        let listed = Arc::clone(&suggest.listed);
        let remote = winc_backend::is_remote(&dir);
        let job = move || {
            let entries = winc_editor::list_dir(&dir).unwrap_or_default();
            let mut listed = listed.lock().unwrap_or_else(PoisonError::into_inner);
            listed.push((dir, entries));
        };
        // 远端的目录要等待网络，不占线程池中的线程。
        match remote {
            true => self.spawn_blocking_then(UserEvent::LinkFolderListed, job),
            false => self.spawn_then(UserEvent::LinkFolderListed, job),
        }
    }

    /// 收下后台读好的目录：正是补全在等的目录时换上其中的各项，按已输入的地址重新筛选。
    pub(in crate::app) fn poll_link_folders(&mut self) {
        let suggest = &mut self.preview.markdown.suggest;
        let listed = std::mem::take(
            &mut *suggest
                .listed
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for (dir, entries) in listed {
            if let Some((wanted, slot @ None)) = &mut suggest.folder
                && *wanted == dir
            {
                *slot = Some(entries);
                suggest.basis = None;
            }
        }
        self.request_redraw();
    }
}
