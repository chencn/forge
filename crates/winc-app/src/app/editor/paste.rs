//! 粘贴文件、文本和图片，以及在文件树中复制文件；剪贴板中的内容依次取文件、文本、图片。
//! 同时有文本和图片时取文本：从文档、表格中复制的内容常常同时带着一张图片。
//!
//! 编辑区：粘贴到 Markdown 文档时文件写成链接、图片写成 `![…](…)`，剪贴板中的图片先存到
//! 文档所在的目录；其他文档中文件写成路径。文件树：文件复制到选中的目录，文本和图片粘贴为
//! 新文件，先在文件树中给出建议的名字，按 `↩` 确认。

use winc_editor::paste::{self, CopyError, Snippet};
use winc_editor::{Document, Workspace, display_name};
use winc_i18n::t;

use super::*;
use crate::app::workspace::copying::copy_outcome;
use crate::winc::RemoteCopy;

/// 粘贴开始时的文档和选区。文件操作结束后只在原来的编辑位置插入链接。
struct PasteTarget {
    id: DocumentId,
    path: Option<PathBuf>,
    revision: u64,
    selection: Selection,
    extra: Vec<Selection>,
}

impl PasteTarget {
    fn new(doc: &Document) -> Self {
        Self {
            id: doc.id,
            path: doc.path.clone(),
            revision: doc.revision,
            selection: doc.selection,
            extra: doc.extra_selections().to_vec(),
        }
    }

    /// `doc` 是否仍是同一个文档，内容和选区都没有变。
    fn matches(&self, doc: &Document) -> bool {
        self.id == doc.id
            && self.path == doc.path
            && self.revision == doc.revision
            && self.selection == doc.selection
            && self.extra == doc.extra_selections()
    }
}

impl App {
    /// 返回剪贴板中的文件（从系统文件管理器或文件树中复制的）；没有时为空。
    ///
    /// 文件树里复制的远端文件不在系统剪贴板的文件列表中（见 [`Self::copy_entries`]）：剪贴板里
    /// 还是复制时写入的那段文字时取这些文件，先于系统剪贴板；文字已被替换时不再取，读系统
    /// 剪贴板。顺序不能反过来：复制远端文件时系统剪贴板里可能正好留着更早复制的本机文件。
    pub(in crate::app) fn clipboard_files(&mut self) -> Vec<PathBuf> {
        let copied = self.link.shared.remote_copy.borrow().clone();
        if let Some(copied) = copied {
            if self
                .clipboard
                .text()
                .is_some_and(|text| copied.holds(&text))
            {
                return copied.paths;
            }
            *self.link.shared.remote_copy.borrow_mut() = None;
        }
        self.clipboard.files()
    }

    /// 忘掉文件树里复制的远端文件：剪贴板里的文字是 Winc 刚写入的别的内容（即使碰巧与复制时
    /// 写入的路径相同，例如「复制路径」），不再当作那些文件。
    pub(in crate::app) fn forget_remote_copy(&mut self) {
        *self.link.shared.remote_copy.borrow_mut() = None;
    }

    /// 返回剪贴板中的图片，编码为 PNG；没有时返回 `None`。
    fn clipboard_png(&mut self) -> Option<Vec<u8>> {
        self.clipboard.png()
    }

    /// 剪贴板中是否有图片。
    fn clipboard_has_image(&mut self) -> bool {
        self.clipboard.has_image()
    }

    /// 剪贴板中是否有能粘贴到文件树中的内容（文件、文本或图片）。
    ///
    /// 文件树里复制的远端文件在剪贴板中是文字，按文字计。
    pub(in crate::app) fn can_paste_into_tree(&mut self) -> bool {
        self.clipboard_text().is_some_and(|text| !text.is_empty())
            || !self.clipboard.files().is_empty()
            || self.clipboard_has_image()
    }

    /// 把文件或目录 `path` 放到剪贴板中，可以粘贴到系统文件管理器、文件树或 Markdown 文档中。
    pub(in crate::app) fn copy_entry(&mut self, path: &Path) {
        self.copy_entries(&[path.to_path_buf()]);
    }

    /// 同 [`Self::copy_entry`]，一次放入 `paths` 里的各项（文件树里多选时）。
    ///
    /// 本机的文件放进系统剪贴板的文件列表。其中有远端的文件时，系统剪贴板放不下（见
    /// [`Clipboard::set_files`](super::clipboard::Clipboard::set_files)）：改为写入它们在远端主机上
    /// 的路径，文件本身记在各窗口共用的 [`RemoteCopy`] 中（见 [`Self::clipboard_files`]），粘贴到终
    /// 端时得到路径。写不进剪贴板时说明原因；返回是否放进了剪贴板。
    pub(in crate::app) fn copy_entries(&mut self, paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        let (written, copy) = if paths.iter().any(|path| winc_backend::is_remote(path)) {
            let lines: Vec<_> = paths.iter().map(|p| winc_backend::host_text(p)).collect();
            let text = lines.join("\n");
            let written = self.clipboard.set_text(text.clone(), false);
            let copy = RemoteCopy {
                paths: paths.to_vec(),
                text,
            };
            (written, Some(copy))
        } else {
            (self.clipboard.set_files(paths), None)
        };
        if !written {
            self.notify(NoticeKind::Error, t!("editor-paste-clipboard-unavailable"));
            return false;
        }
        // 写入成功后才替换：写不进时剪贴板里还是上一次的内容，上一次的剪切和远端文件仍然有效。
        *self.link.shared.remote_copy.borrow_mut() = copy;
        self.link.shared.cut_files.borrow_mut().clear();
        self.flash(match paths {
            [path] => t!("editor-paste-copied-item", name = display_name(path)),
            many => t!("editor-paste-copied-items", count = many.len()),
        });
        true
    }

    /// 剪切文件树里的 `paths`：和复制一样放到剪贴板中，再记下这些路径；之后粘贴到文件树时把
    /// 它们移过去，而不是复制（粘贴到系统文件管理器、编辑区时仍是复制和插入）。没能放进剪贴板
    /// 时不记下。
    pub(in crate::app) fn cut_entries(&mut self, paths: &[PathBuf]) {
        if !self.copy_entries(paths) {
            return;
        }
        *self.link.shared.cut_files.borrow_mut() = paths.to_vec();
        self.flash(match paths {
            [path] => t!("editor-paste-cut-item", name = display_name(path)),
            many => t!("editor-paste-cut-items", count = many.len()),
        });
    }

    /// 粘贴到编辑区：依次尝试剪贴板中的文件、文本和图片。
    pub(super) fn paste_into_editor(&mut self) {
        let files = self.clipboard_files();
        if !files.is_empty() {
            self.paste_files(files);
        } else if let Some(text) = self.clipboard_text() {
            // 网址和表格单元格的改写（`markdown_paste`）优先于可编辑的预览中 HTML 的转换。
            let markdown = match self.markdown_paste(&text) {
                Some(markdown) => Some(markdown),
                None => self.markdown_html_paste(&text),
            };
            match markdown {
                Some(markdown) => {
                    self.vim_record_paste(false);
                    self.run(Command::Insert(markdown));
                }
                None => self.paste_text(text),
            }
        } else if let Some(png) = self.clipboard_png() {
            self.paste_image(png);
        }
    }

    /// 当前文档能否粘贴：不显示文本或只读时返回 `false`，只读时提示原因。
    ///
    /// 粘贴文件和图片前先检查，避免文档改不了却已在磁盘上复制了文件。
    fn can_paste_into_document(&mut self) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        if !doc.edits_text() {
            return false;
        }
        if let Some(reason) = doc.edit_blocked(&Command::Paste(String::new())) {
            self.flash(reason);
            return false;
        }
        true
    }

    /// 当前文档是否为 Markdown；是时返回其所在的目录（文档尚未保存时为 `None`）。
    fn markdown_dir(&self) -> Option<Option<PathBuf>> {
        let doc = self.editor.active()?;
        (doc.highlighter.language().id == "markdown").then(|| {
            doc.path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
    }

    /// 把文件 `files` 粘贴到当前文档中。
    ///
    /// Markdown 文档中写成链接（图片写成 `![…](…)`），项目之外的图片先复制到图片目录；其他文档
    /// 中写成文件的绝对路径，每行一个。
    fn paste_files(&mut self, files: Vec<PathBuf>) {
        if !self.can_paste_into_document() {
            return;
        }
        let dir = match self.markdown_dir() {
            Some(Some(dir)) => dir,
            Some(None) => {
                self.insert_snippet(paste::markdown_links(None, None, &files));
                return;
            }
            None => {
                // 远端的文件写成那台主机上的路径，不写虚拟路径。
                let paths: Vec<_> = files.iter().map(|p| winc_backend::host_text(p)).collect();
                self.run(Command::Paste(paths.join("\n")));
                return;
            }
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let target = PasteTarget::new(doc);
        let needs_image_folder = files.iter().any(|f| paste::is_markdown_image(f));
        let (root, folder) = if needs_image_folder {
            let Some(resolved) = self.markdown_image_target(&path) else {
                return;
            };
            resolved
        } else {
            (
                self.editor.folder_of(&path).map(Path::to_path_buf),
                dir.clone(),
            )
        };
        // 复制和计算相对链接都会解析真实路径：源、目标、项目目录中任一路径在远端都在后台处理。
        let at = work_place(&folder, [&dir].into_iter().chain(&root).chain(&files));
        self.file_work(
            &at,
            move || {
                let (targets, error) =
                    match paste::bring_images(&dir, &folder, root.as_deref(), &files) {
                        Ok(targets) => (targets, None),
                        Err(CopyError { path, error, done }) => (done, Some((path, error))),
                    };
                let mut copied: Vec<PathBuf> = targets
                    .iter()
                    .filter(|p| !files.contains(p))
                    .cloned()
                    .collect();
                if !copied.is_empty() && folder != dir {
                    copied.push(folder);
                }
                let snippet = match error {
                    Some(error) => Err(error),
                    None => Ok(paste::markdown_links(Some(&dir), root.as_deref(), &targets)),
                };
                (snippet, copied)
            },
            move |app, (snippet, copied)| {
                match snippet {
                    Ok(snippet) => app.finish_markdown_paste(&target, snippet),
                    Err((path, error)) => app.notify(
                        NoticeKind::Error,
                        t!(
                            "editor-paste-copy-failed",
                            name = display_name(&path),
                            error = error.to_string()
                        ),
                    ),
                }
                // 失败之前已复制的图片保留在磁盘上，同样刷新显示。
                app.files_created(copied);
            },
        );
    }

    /// 把剪贴板中的图片 `png` 存入图片目录，在当前文档中插入 `![主名](…)` 并选中替代文字。
    ///
    /// 其他文档、尚未保存的 Markdown 文档中不能粘贴图片，提示原因。
    pub(in crate::app) fn paste_image(&mut self, png: Vec<u8>) {
        let dir = match self.markdown_dir() {
            Some(Some(dir)) => dir,
            Some(None) => {
                self.flash(t!("editor-paste-image-save-first"));
                return;
            }
            None => {
                self.flash(t!("editor-paste-image-markdown-only"));
                return;
            }
        };
        if !self.can_paste_into_document() {
            return;
        }

        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let target = PasteTarget::new(doc);
        let Some((root, folder)) = self.markdown_image_target(&path) else {
            return;
        };
        let setting = self.config.markdown_image_name.as_deref();
        let name = paste::image_name(&path, setting, local_stamp);
        let at = work_place(&folder, [&dir].into_iter().chain(&root));
        // 远端的目录写成「主机:路径」，出错时看得出写到了哪里。
        let shown = winc_editor::display_path(&folder, None);
        self.file_work(
            &at,
            move || {
                let path = paste::save_image(&folder, &name, &png)?;
                let snippet =
                    paste::markdown_links(Some(&dir), root.as_deref(), std::slice::from_ref(&path));
                let mut created = vec![path];
                created.extend((folder != dir).then_some(folder));
                Ok::<_, std::io::Error>((snippet, created))
            },
            move |app, outcome| match outcome {
                Ok((snippet, created)) => {
                    app.finish_markdown_paste(&target, snippet);
                    app.files_created(created);
                }
                Err(e) => app.notify(
                    NoticeKind::Error,
                    t!(
                        "editor-paste-image-save-failed",
                        folder = shown,
                        error = e.to_string()
                    ),
                ),
            },
        );
    }

    /// 解析 Markdown 文档 `path` 所属的工作区文件夹及粘贴图片保存目录；
    /// 配置中使用了 `${ProjectRoot}` 但文档不在任何打开的工作区目录内时提示错误并返回 `None`。
    fn markdown_image_target(&mut self, path: &Path) -> Option<(Option<PathBuf>, PathBuf)> {
        let root = self.editor.folder_of(path).map(Path::to_path_buf);
        let setting = self.config.markdown_image_folder.as_deref();
        match paste::image_folder(path, root.as_deref(), setting) {
            Some(folder) => Some((root, folder)),
            None => {
                self.notify(NoticeKind::Error, t!("editor-paste-image-no-project-root"));
                None
            }
        }
    }

    /// 文件写好后插入链接 `snippet`。远端的文件在后台读写，其间文档或选区变了时不插入（旧的
    /// 粘贴会替换掉新的选区），只提示文件已保存；文档变得不能编辑时由
    /// [`Self::can_paste_into_document`] 提示原因。
    fn finish_markdown_paste(&mut self, target: &PasteTarget, snippet: Snippet) {
        if !self.editor.active().is_some_and(|doc| target.matches(doc)) {
            self.notify(NoticeKind::Warning, t!("editor-paste-link-skipped"));
        } else if self.can_paste_into_document() {
            self.insert_snippet(snippet);
        }
    }

    /// 在光标处插入 `snippet`，并选中其中的占位文字（有时）。
    pub(in crate::app) fn insert_snippet(&mut self, snippet: Snippet) {
        let length = snippet.text.chars().count();
        self.run(Command::Paste(snippet.text));
        if let (Some(range), Some(doc)) = (snippet.placeholder, self.editor.active()) {
            let start = doc.selection.head.saturating_sub(length);
            self.select(start + range.start, start + range.end);
        }
    }

    /// 磁盘上新建或恢复了文件 `paths`：更新文件树和快速打开的文件表。
    pub(in crate::app) fn files_created(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.iter().any(|path| winc_backend::is_remote(path)) {
            self.rescan_tree_paths(&paths);
        } else if let Some(ws) = self.editor.workspace.as_mut() {
            ws.refresh_paths(&paths);
        }
        self.picker_touched(paths);
        self.relayout();
    }

    /// 粘贴到文件树中选中的目录（选中文件时为其所在的目录，没有选中时为根目录）。
    ///
    /// 剪贴板中的文件复制过去，复制在后台进行，复制大目录时界面不会停住，完成后选中最后粘贴
    /// 的一项；是在文件树里剪切的（见 [`Self::cut_entries`]）时移过去，已在该目录中的不动。
    /// 文本、图片粘贴为新文件：在该目录中打开名字输入行，填好建议的名字（文本按内容猜扩展名，
    /// 图片为 `image.png`）并选中扩展名之前的部分，按 ↩ 新建并打开。
    pub(in crate::app) fn paste_into_tree(&mut self) {
        let Some(dir) = self.editor.workspace.as_ref().map(Workspace::target_dir) else {
            return;
        };

        let mut files = self.clipboard_files();
        let cut = self.link.shared.cut_files.borrow().clone();
        // 本机的文件写入系统剪贴板时解开了符号链接，与文件树中的写法可能不同。
        let resolved = || -> Vec<PathBuf> {
            cut.iter()
                .filter_map(|path| winc_config::files::canonicalize(path).ok())
                .collect()
        };
        // 剪贴板里还是剪切的那些文件：移过去，只移一次。不同主机之间不能移动（只能在同一个连接
        // 上改名），改为复制，原处的保留。
        if !files.is_empty() && (files == cut || files == resolved()) {
            files = cut;
            self.link.shared.cut_files.borrow_mut().clear();
            let host = |path: &Path| winc_backend::locate(path).map(|at| at.target);
            if files.iter().all(|file| host(file) == host(&dir)) {
                let moving: Vec<PathBuf> = files
                    .into_iter()
                    .filter(|p| p.parent() != Some(dir.as_path()))
                    .collect();
                self.move_entries(&moving, &dir);
                return;
            }
            self.notify(NoticeKind::Info, t!("editor-paste-cut-copied-across-hosts"));
        }
        if !files.is_empty() {
            let remote = winc_backend::is_remote(&dir)
                || files.iter().any(|path| winc_backend::is_remote(path));
            let copy = move |copying: &winc_editor::Copying| {
                let copied = paste::copy_into(&files, &dir, copying);
                copy_outcome(copied, copying, |path, error| {
                    t!(
                        "editor-paste-failed",
                        name = display_name(path),
                        error = error.to_string()
                    )
                })
            };
            let done = |(done, failure), copying| UserEvent::Pasted(done, failure, copying);
            if let Some((done, failure)) = self.spawn_copy(remote, false, copy, done) {
                self.pasted_into_tree(done, failure);
            }
            return;
        }

        if let Some(text) = self.clipboard_text().filter(|text| !text.is_empty()) {
            let name = paste::text_file_name(&dir, &text);
            self.start_pasted_entry(name, text.into_bytes());
        } else if let Some(png) = self.clipboard_png() {
            let name = paste::image_file_name(&dir);
            self.start_pasted_entry(name, png);
        } else {
            self.flash(t!("editor-paste-clipboard-empty"));
        }
    }

    /// 粘贴到文件树完成：刷新文件树，选中最后粘贴的一项 `pasted`；失败时提示原因 `failure`
    /// （失败之前粘贴好的项保留，同样显示出来）。
    pub(in crate::app) fn pasted_into_tree(
        &mut self,
        pasted: Vec<PathBuf>,
        failure: Option<String>,
    ) {
        if let Some(message) = failure {
            self.notify(NoticeKind::Error, message);
        }
        if self.editor.workspace.is_none() {
            return;
        }
        let last = pasted.last().cloned();
        self.rescan_tree(move |app| {
            let Some(ws) = app.editor.workspace.as_mut() else {
                return;
            };
            if let Some(last) = &last {
                ws.reveal(last);
            }
            if let Some(index) = ws.selected {
                app.scroll_tree_to(index, false);
            }
            app.relayout();
            app.request_redraw();
        });
        self.picker_touched(pasted);
        self.relayout();
        self.request_redraw();
    }
}

/// 返回文件操作在哪里执行：`paths` 中有远端路径时取它，在后台处理；否则取 `folder`（见
/// [`App::file_work`]）。
fn work_place<'a>(folder: &'a Path, mut paths: impl Iterator<Item = &'a PathBuf>) -> PathBuf {
    let remote = paths.find(|path| winc_backend::is_remote(path));
    remote.map_or(folder, PathBuf::as_path).to_path_buf()
}

/// 返回当前本地时间，格式为 `20261119-153012`，用于图片名中的 `${date}`。
fn local_stamp() -> String {
    let (y, mo, d, h, mi, sec) = crate::system::local_time();
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{sec:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 后台写完文件时选区已经变了：不插入链接，选区保持原样，提示未插入。
    #[test]
    fn pending_markdown_paste_does_not_use_a_changed_selection() {
        let mut editor = Editor::default();
        editor.new_untitled();
        let mut app = App::for_test(editor, Config::default());
        app.run(Command::Insert("keep this text".into()));
        let target = PasteTarget::new(app.editor.active().unwrap());
        app.select(0, 4);
        app.finish_markdown_paste(
            &target,
            Snippet {
                text: "![image](image.png)".into(),
                placeholder: None,
            },
        );
        let doc = app.editor.active().unwrap();
        assert_eq!(
            doc.text_range(0, usize::MAX).as_deref(),
            Some("keep this text")
        );
        assert_eq!((doc.selection.from(), doc.selection.to()), (0, 4));
        assert_eq!(app.notices.text(), Some(t!("editor-paste-link-skipped")));
    }
}
