//! 对文件和目录的操作：复制路径与引用、在目录中查找、改名、删除。菜单、快捷键和文件树共用。

use winc_core::text::Lines;
use winc_editor::diff_view::{DiffView, LEFT, RIGHT};
use winc_i18n::t;

use super::*;

/// 返回文档 `doc` 的路径，以及选区的第一行和最后一行。文档没有路径时返回 `None`。
fn document_reference(doc: &winc_editor::Document) -> Option<(PathBuf, (usize, usize))> {
    let s = doc.selection;
    Some((
        doc.path.clone()?,
        selected_lines(doc.text(), (s.anchor, s.head)),
    ))
}

/// 返回选区 `(a, b)` 的第一行和最后一行，选区停在下一行行首时不算那一行。
fn selected_lines(text: &impl Lines, (a, b): (usize, usize)) -> (usize, usize) {
    let (start, end) = (a.min(b), a.max(b));
    let (first, last) = (text.line_of(start), text.line_of(end));
    if last > first && text.line_start(last) == end {
        (first, last - 1)
    } else {
        (first, last)
    }
}

impl App {
    /// Git 模块开着、`path` 在某个已知仓库里（见 [`App::repo_of`]），不一定是当前仓库。
    pub(super) fn in_repo(&self, path: &Path) -> bool {
        self.repo_of(path).is_some()
    }

    /// 返回 `path` 相对于它所在的目录（打开的目录或附加的目录）的路径；不在这些目录内或就是
    /// 目录本身时返回 `None`。
    pub(crate) fn relative_path(&self, path: &Path) -> Option<String> {
        let folder = self.editor.workspace.as_ref()?.folder_of(path)?;
        let relative = winc_backend::relative_lossy(path, folder)?;
        (!relative.is_empty()).then_some(relative)
    }

    /// 把 `path` 复制到剪贴板；`relative` 为 `true` 时复制相对于已打开目录的路径。
    pub(in crate::app) fn copy_path(&mut self, path: &Path, relative: bool) {
        self.copy_paths(&[path.to_path_buf()], relative);
    }

    /// 复制 `paths` 里的各个路径，一行一个；`relative` 为 `true` 时用相对于已打开目录的
    /// 路径。
    ///
    /// 相对路径时不在已打开目录里的跳过，一个都不剩时不复制。
    pub(in crate::app) fn copy_paths(&mut self, paths: &[PathBuf], relative: bool) {
        let separator = self.path_separator_of(if relative {
            Setting::CopyRelativePathSeparator
        } else {
            Setting::CopyPathSeparator
        });
        let lines: Vec<String> = if relative {
            paths.iter().filter_map(|p| self.relative_path(p)).collect()
        } else {
            paths.iter().map(|p| winc_backend::host_text(p)).collect()
        };
        let lines = lines.iter().map(|line| separator.apply(line)).collect();
        let notice = if relative {
            t!("menu-copied-relative-path")
        } else {
            t!("menu-copied-path")
        };
        self.copy_path_lines(lines, notice);
    }

    /// 复制 `paths` 里各项的文件名或目录名，一行一个。没有名字的项（如根目录）跳过，一个都不剩
    /// 时不复制。
    pub(in crate::app) fn copy_file_names(&mut self, paths: &[PathBuf]) {
        let names = paths.iter().filter_map(|path| winc_editor::file_name(path));
        let lines = names.map(std::borrow::Cow::into_owned).collect();
        self.copy_path_lines(lines, t!("menu-copied-file-name"));
    }

    /// 把 `lines` 按行复制到剪贴板并显示提示 `notice`，`lines` 为空时不复制。
    fn copy_path_lines(&mut self, lines: Vec<String>, notice: &str) {
        if lines.is_empty() {
            return;
        }

        if self.try_copy_text(lines.join("\n")) {
            self.flash(notice);
        }
    }

    /// 复制代码引用：路径加行号，如 `src/app.rs:12`；选了几行时是 `src/app.rs:12-18`，选区停在
    /// 下一行行首时不算那一行。
    ///
    /// `absolute` 为 `true`（`⌘L`）时用完整路径，否则用相对于已打开目录的路径，文件不在目录里时
    /// 仍用完整路径。
    pub(in crate::app) fn copy_reference(&mut self, absolute: bool) {
        if (self.in_combined_current(|app| app.copy_reference(absolute))).is_some() {
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let target = match doc.diff.as_deref() {
            Some(view) => self.diff_reference(view),
            None => document_reference(doc),
        };
        let Some((path, (first, last))) = target else {
            self.flash(t!("menu-copy-reference-unsaved"));
            return;
        };
        let path = (!absolute)
            .then(|| self.relative_path(&path))
            .flatten()
            .unwrap_or_else(|| winc_backend::host_text(&path));
        let reference = if last > first {
            format!("{path}:{}-{}", first + 1, last + 1)
        } else {
            format!("{path}:{}", first + 1)
        };
        let notice = t!("menu-copied-reference", reference = reference.as_str());
        if self.try_copy_text(reference) {
            self.flash(notice);
        }
    }

    /// 返回差异 `view` 中的选区对应的文件，以及第一行和最后一行。
    ///
    /// 左侧是 Git 中的旧版本时，行号换算为右侧对应的行，与引用的文件一致。尚未放置光标时取右侧
    /// 第一行。
    fn diff_reference(&self, view: &DiffView) -> Option<(PathBuf, (usize, usize))> {
        if let Some(source) = self.diff_editing_doc(view) {
            return document_reference(source);
        }
        let (side, range) = (view.read_selection).map_or((RIGHT, (0, 0)), |s| (s.side, s.range));
        let lines = selected_lines(&view.side(side).text, range);
        if let Some(path) = view.editable_path(side) {
            return Some((path.to_path_buf(), lines));
        }
        let path = view.file_path()?.to_path_buf();
        Some(if side == LEFT {
            (path, (view.new_line_of(lines.0), view.new_line_of(lines.1)))
        } else {
            (path, lines)
        })
    }

    /// 让全局搜索只搜索 `path` 所在的目录（`path` 是文件时取该文件所在的目录）。
    ///
    /// 把「包含」填成 `./相对路径`，应用并展开过滤条件。规则按 glob 解析：路径中的特殊字符写成
    /// 字符组，Windows 上的 `\` 换成 `/`。
    pub(in crate::app) fn find_in_folder(&mut self, path: &Path) {
        let dir = self.folder_of(path);
        if self.search_style() == winc_config::SearchStyle::Dialog {
            self.open_search_dialog_in_dir(dir);
            return;
        }
        let include = self
            .relative_path(&dir)
            .map(|relative| {
                let mut pattern = String::from("./");
                for c in relative.chars() {
                    match c {
                        '\\' if cfg!(windows) => pattern.push('/'),
                        '*' | '?' | '[' | ']' | '{' | '}' | ',' | '\\' => {
                            pattern.extend(['[', c, ']']);
                        }
                        _ => pattern.push(c),
                    }
                }
                pattern
            })
            .unwrap_or_default();

        if include != self.panels.global.include.text() {
            self.panels.global.include.set_text(&include);
        }
        self.panels.global.mask_off &= include.is_empty();
        self.panels.global.details_open |= !include.is_empty();
        self.open_global_search(false);

        if !self.panels.global.query.text().is_empty() {
            self.global_changed(true);
        }
    }

    /// 在文件树中就地改名：那一行变成输入框，填入原来的名字，并选中扩展名之前的部分；`↩` 确认，
    /// `Esc` 放弃。
    pub(in crate::app) fn start_rename(&mut self, path: &Path) {
        self.bars.goto_input = None;
        let Some(ws) = &mut self.editor.workspace else {
            return;
        };
        // 目录自己的一行不能改名。
        if ws.is_folder_row(path) {
            return;
        }
        let Some(index) = ws.row_of(path) else {
            return;
        };
        let entry = &ws.rows()[index];
        let name = winc_editor::segment_name(path).into_owned();
        let (kind, expanded) = (entry.kind, entry.expanded);
        ws.select_segment(index, Some(path));

        let mut field = TextField::default();
        field.set_text(&name);
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 && kind == EntryKind::File => dot,
            _ => name.len(),
        };
        field.set_caret(0, false);
        field.set_caret(stem, true);

        self.panels.name_input = Some(NameInput {
            dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
            kind,
            field,
            error: None,
            rename: Some((path.to_path_buf(), expanded)),
            contents: None,
            save: None,
        });
        self.set_focus(Focus::Prompt);
        self.ime.field_preedit.clear();
        self.scroll_tree_to(index, false);
        self.relayout();
        self.request_redraw();
    }

    /// 提交改名 `entry`：文件树同步更新，已打开文档换成新路径（内容和修改状态不变）。
    ///
    /// 失败时输入行保留，并显示原因。
    pub(in crate::app) fn submit_rename(&mut self, entry: NameInput) {
        let Some((path, _)) = entry.rename.clone() else {
            return;
        };
        let input = entry.field.text().to_owned();
        // 先等待后台保存完成：保存的最后一步把临时文件改名为原路径，
        // 在此之前改名会使旧路径上重新出现该文件。远端的保存与改名在同一个线程上按顺序执行，
        // 不需要在界面线程上等待。
        if !winc_backend::is_remote(&path) {
            self.wait_for_saves();
        }

        let Some(root) = self.folder_root(&path) else {
            return;
        };
        let (from, name) = (path.clone(), input);
        let rename = move || winc_editor::rename_at(&root, &from, &name);
        self.file_work(&path.clone(), rename, move |app, renamed| {
            app.entry_renamed(entry, &path, renamed);
        });
    }

    /// 改名完成：成功时更新文件树和已打开文档的路径，失败时恢复输入行并显示原因。
    pub(in crate::app) fn entry_renamed(
        &mut self,
        mut entry: NameInput,
        path: &Path,
        renamed: std::io::Result<winc_backend::fs::Destination>,
    ) {
        match renamed {
            Ok(target) => {
                self.renamed_on_disk(path, &target);
                if self.name_input_resumable() {
                    self.set_focus(Focus::Tree);
                }
                if let Some(index) = self.editor.workspace.as_ref().and_then(|w| w.selected) {
                    self.scroll_tree_to(index, false);
                }
            }
            // 焦点已移到别处：放弃这次输入，只提示原因。
            Err(e) if !self.name_input_resumable() => self.flash(e.to_string()),
            Err(e) => {
                entry.error = Some(e.to_string());
                self.panels.name_input = Some(entry);
                self.set_focus(Focus::Prompt);
            }
        }

        self.relayout();
        self.request_redraw();
    }

    /// 磁盘上的 `path` 已改名为 `target`：文件树和已打开的文档换成新路径。
    pub(in crate::app) fn renamed_on_disk(
        &mut self,
        path: &Path,
        destination: &winc_backend::fs::Destination,
    ) {
        let target = destination.path.as_path();
        if target != path
            && let Some(ws) = &mut self.editor.workspace
        {
            ws.relocated(path, target);
        }
        self.paths_moved(path, destination);
    }

    /// 删除前先确认（[`App::show_confirm`]），确认后移到废纸篓。
    pub(in crate::app) fn ask_delete(&mut self, path: &Path) {
        self.ask_delete_all(vec![path.to_path_buf()], false);
    }

    /// 一次删除 `paths` 里的各项（文件树里多选时）；`permanent` 时不经废纸篓，确认时说明无法恢复。
    ///
    /// 打开的目录、附加的目录本身和它们以外的路径不删；一项都不剩时什么也不做。
    pub(in crate::app) fn ask_delete_all(&mut self, mut paths: Vec<PathBuf>, permanent: bool) {
        let Some(workspace) = &self.editor.workspace else {
            return;
        };
        paths.retain(|path| (workspace.folder_of(path)).is_some_and(|folder| folder != path));
        if paths.is_empty() {
            return;
        }

        // 远端主机上和 WSL 发行版中的文件同样不经过废纸篓。
        let no_trash = |path: &PathBuf| crate::system::has_no_trash(path, cfg!(windows));
        let permanent = permanent || paths.iter().all(no_trash);
        // 只有一部分不经过废纸篓时，也按无法恢复询问。
        let unrecoverable = permanent || paths.iter().any(no_trash);
        if self.window.handle.is_some() {
            let (message, detail, button) = self.delete_prompt(&paths, unrecoverable);
            self.show_confirm(&message, &detail, &button, move |ok| {
                ok.then(|| UserEvent::Delete(paths.clone(), permanent))
            });
            return;
        }

        // 没有窗口（测试中）时直接删除。
        self.delete_entries(&paths, permanent);
    }

    /// 返回删除 `paths` 前确认框的问题、说明和按钮；`permanent` 时说明无法恢复。
    pub(in crate::app) fn delete_prompt(
        &self,
        paths: &[PathBuf],
        permanent: bool,
    ) -> (String, String, String) {
        let message = match paths {
            [path] => {
                let name = winc_editor::display_name(path);
                // 类别取自文件树：远端的路径不能在界面线程上查询。
                let folder = self.is_folder(path);
                match (folder, permanent) {
                    (true, false) => t!("common-trash-confirm-folder", name = name),
                    (false, false) => t!("common-trash-confirm-item", name = name),
                    (true, true) => t!("common-delete-confirm-folder", name = name),
                    (false, true) => t!("common-delete-confirm-item", name = name),
                }
            }
            many if permanent => t!("common-delete-confirm-items", count = many.len()),
            many => t!("common-trash-confirm-items", count = many.len()),
        };
        let (detail, button) = if permanent {
            (
                t!("common-delete-confirm-detail"),
                t!("common-delete-button"),
            )
        } else {
            (t!("common-trash-confirm-detail"), t!("common-trash-move"))
        };
        (message, detail.to_string(), button.to_string())
    }

    /// 把 `paths` 里的各项删除：`permanent` 时直接删除，否则移到废纸篓（远端的路径总是直接
    /// 删除）。
    ///
    /// 删除在后台线程上执行。其中文件对应的标签：没有修改的关闭，有修改的保留，内容仍在，保存时
    /// 会重新创建文件。某一项删除失败时提示原因，其余各项仍然删除。
    pub(in crate::app) fn delete_entries(&mut self, paths: &[PathBuf], permanent: bool) {
        // 先等待后台保存完成，否则已删除的文件会被保存重新写出。远端的保存与删除按顺序执行。
        if !paths.iter().any(|path| winc_backend::is_remote(path)) {
            self.wait_for_saves();
        }
        if paths.is_empty() {
            return;
        }
        let changes = Some(paths.to_vec());
        let (trash, mut paths) = (self.trash, paths.to_vec());
        let delete = move || {
            // 先排队的删除已经删掉的路径不再删除，也不算失败。
            paths.retain(|path| !crate::system::is_gone(path));
            if !permanent {
                return crate::system::trash_many(paths, trash).into_iter().unzip();
            }
            crate::system::remove_many(paths).into_iter().unzip()
        };
        self.file_work_in_background(changes, delete, move |app, (paths, results)| {
            app.entries_deleted(paths, results, permanent);
        });
    }

    /// 提示删除失败的各项 `failed`：只有一项时提示 `one` 以名称和原因给出的说明，多项时合为
    /// 一条，举出第一项。
    pub(in crate::app) fn notify_delete_failed(
        &mut self,
        failed: &[(PathBuf, std::io::Error)],
        one: impl FnOnce(String, String) -> String,
    ) {
        let Some((path, e)) = failed.first() else {
            return;
        };
        let (name, error) = (winc_editor::display_name(path).into_owned(), e.to_string());
        let message = match failed.len() {
            1 => one(name, error),
            count => t!(
                "common-trash-delete-failed-many",
                count = count,
                name = name,
                error = error
            ),
        };
        self.notify(NoticeKind::Error, message);
    }

    /// 删除完成：关闭对应的标签，更新文件树并提示；`results` 是 `paths` 中各项的结果，
    /// `permanent` 表示没有经过废纸篓。
    fn entries_deleted(
        &mut self,
        paths: Vec<PathBuf>,
        results: Vec<std::io::Result<()>>,
        permanent: bool,
    ) {
        let (mut deleted, mut failed) = (Vec::new(), Vec::new());
        for (path, result) in paths.into_iter().zip(results) {
            match result {
                Ok(()) => deleted.push(path),
                Err(e) => failed.push((path, e)),
            }
        }
        self.notify_delete_failed(&failed, |name, error| {
            t!("common-trash-delete-failed", name = name, error = error)
        });
        if deleted.is_empty() {
            return;
        }

        let in_deleted = |d: &winc_editor::Document| {
            d.path
                .as_ref()
                .is_some_and(|p| deleted.iter().any(|q| p.starts_with(q)))
        };
        let ids: Vec<DocumentId> = self
            .editor
            .documents
            .iter()
            .filter(|d| !d.is_dirty() && in_deleted(d))
            .map(|d| d.id)
            .collect();
        self.close_documents(&ids);
        self.close_deleted_pages(&deleted);
        // 有未保存修改的已打开文件未随删除关闭：立刻标记磁盘已删除，标签栏显示删除线。
        for doc in &mut self.editor.documents {
            if in_deleted(doc) {
                doc.set_deleted_on_disk(true);
            }
        }

        // 选中原位置上的下一行，便于继续用 `⌘⌫` 连续删除。
        if let Some(ws) = &self.editor.workspace {
            let gone: std::collections::HashSet<&PathBuf> = deleted.iter().collect();
            let was = ws
                .rows()
                .iter()
                .position(|e| gone.contains(&e.path) || e.chain().iter().any(|p| gone.contains(p)));
            self.rescan_tree(move |app| {
                if let Some(ws) = &mut app.editor.workspace {
                    let count = ws.rows().len();
                    ws.select(was.filter(|_| count > 0).map(|i| i.min(count - 1)));
                }
                app.panels.tree.motion = None;
                app.clamp_tree_scroll();
                app.request_redraw();
            });
        }

        let permanent = permanent
            || deleted
                .iter()
                .any(|p| crate::system::has_no_trash(p, cfg!(windows)));
        let message = match deleted.as_slice() {
            [path] if permanent => t!(
                "common-deleted-item",
                name = winc_editor::display_name(path)
            ),
            [path] => {
                let name = winc_editor::display_name(path);
                t!("common-trash-moved-item", name = name)
            }
            many if permanent => t!("common-deleted-items", count = many.len()),
            many => t!("common-trash-moved-items", count = many.len()),
        };
        self.forget_recent(&deleted);
        self.result_paths_changed(&deleted, true);
        self.picker_touched(deleted);
        self.flash(message);
        self.relayout();
        self.request_redraw();
    }

    /// 返回文件树里选中的各项（去掉上级目录也选中了的，见 `Workspace::selection_roots`）；没有
    /// 打开目录或没有选中时为空。
    pub(in crate::app) fn tree_targets(&self) -> Vec<PathBuf> {
        self.editor
            .workspace
            .as_ref()
            .map(|ws| ws.selection_roots())
            .unwrap_or_default()
    }

    /// 返回快捷键作用的目标路径：焦点在文件树时为选中的条目，否则为当前文档的文件。
    ///
    /// 没有目标时返回 `None`。
    pub(in crate::app) fn shortcut_target(&self) -> Option<PathBuf> {
        if self.focus == Focus::Results {
            return self
                .panels
                .global
                .selected
                .as_ref()
                .map(|(path, _)| path.clone());
        }
        if self.focus == Focus::Tree {
            return self
                .editor
                .workspace
                .as_ref()?
                .current_path()
                .map(Path::to_path_buf);
        }
        self.editor.active().and_then(|d| d.path.clone())
    }
}
