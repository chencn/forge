//! 保存当前文档：`⌘S` 和「保存但不格式化」。

use winc_editor::editorconfig::FileConfig;

use super::*;

impl App {
    /// 保存当前文档（`⌘S`）。
    ///
    /// 未命名的文档和仍在读取的标准输入标签弹出「另存为」面板；开启了「保存时格式化」时先格式化
    /// 再保存。
    pub(in crate::app) fn save_active(&mut self) {
        self.save_active_with(false);
    }

    /// 「保存但不格式化」：同 [`Self::save_active`]，这一次不做保存时的修复、格式化和整理（删除
    /// 行尾空白、统一换行符等），设置不变；未命名的文档同「另存为」。
    pub(in crate::app) fn save_active_as_is(&mut self) {
        self.save_active_with(true);
    }

    fn save_active_with(&mut self, as_is: bool) {
        if let Some(id) = self.editor.active().map(|doc| doc.id) {
            self.save_tab(id, as_is);
        }
    }

    /// 保存指定文档并保持活动标签，`as_is` 的含义见 [`Self::save_active_as_is`]。
    pub(in crate::app) fn save_tab(&mut self, id: DocumentId, as_is: bool) {
        let Some(doc) = self.editor.document(id) else {
            return;
        };

        if self.editable_page(id) {
            self.save_page(id, None, None);
        } else if self.reading_stdin(id) {
            self.pick(Pick::SaveAs(id));
        } else if doc.title.is_some() {
            // 格式化工具的输出标签只用于查看，不可保存。
            if let Some(reason) = doc.unwritable_reason() {
                self.flash(reason);
            }
        } else if doc.path.is_none() {
            self.pick(Pick::SaveAs(id));
        } else if !self.confirm_overwrite(id, as_is) {
            self.save_with(id, as_is);
        }
    }

    /// 保存有路径的文档 `id`：`as_is` 为真时原样写出，否则同 [`Self::save_by_id`]。
    pub(in crate::app) fn save_with(&mut self, id: DocumentId, as_is: bool) {
        match as_is {
            true => {
                self.write_document_as(id, None, false, true, true);
            }
            false => self.save_by_id(id),
        }
    }

    /// 保存有路径的文档 `id`：开启了「保存时格式化」时先格式化再保存。
    ///
    /// 不检查磁盘冲突，调用方已确认可以覆盖。
    pub(in crate::app) fn save_by_id(&mut self, id: DocumentId) {
        if self.prepares_on_save(id) {
            self.format_then_save(id);
        } else {
            self.write_document_with(id, None, false, true);
        }
    }

    /// 返回是否保存成功：保存标签 `id`（给出 `to` 时另存为到该路径），并在状态栏提示结果。
    ///
    /// 另存为会产生新文件，文件树和 `⌘P` 的文件表随之更新。
    pub(in crate::app) fn save_document(&mut self, id: DocumentId, to: Option<PathBuf>) -> bool {
        self.write_document(id, to, false)
    }

    /// 返回是否保存成功；行为与 [`App::save_document`] 相同，但 `quiet` 为 `true` 时保存成功
    /// 不提示。
    pub(in crate::app) fn write_document(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
    ) -> bool {
        self.write_document_with(id, to, quiet, false)
    }

    /// 返回是否保存成功；行为与 [`App::write_document`] 相同，但 `background` 为 `true` 时在后台
    /// 写出（见 `background_save.rs`），返回值表示是否已经开始写，保存结果在完成后再提示。
    ///
    /// 只有 `⌘S` 和自动保存使用后台写出：其他保存随后要关闭、提交，必须等写完。
    pub(in crate::app) fn write_document_with(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
        background: bool,
    ) -> bool {
        self.write_document_as(id, to, quiet, background, false)
    }

    /// 同 [`Self::write_document_with`]；`as_is` 为真时不做保存前的整理（见
    /// `Document::tidy_for_save`），原样写出。
    pub(in crate::app) fn write_document_as(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
        background: bool,
        as_is: bool,
    ) -> bool {
        // 就地重命名尚未结束：文本中是临时修改，结束时撤回或由服务器的编辑替换。
        if self.editor.document(id).is_some_and(|d| d.in_provisional()) {
            if !quiet {
                self.flash(t!("lsp-renaming"));
            }
            return false;
        }
        // 后台还在存上一次：需要在后台再存的，等这次存完再存一次；需要马上存的，先等这次保存完成，
        // 两次写入不会先后颠倒。
        if self.saving(id) {
            // 排队再存的一次按普通保存整理：原样写出的不排队，等这次存完马上写。
            if background && to.is_none() && !as_is {
                // 其中有一次不是自动保存时，不按自动保存处理。
                *self.disk.saves.again.entry(id).or_insert(quiet) &= quiet;
                return true;
            }
            self.wait_for_save(id);
        }
        // 另存为到已在其他标签中打开的文件时，两个标签对应同一个文件，但内容各自独立，
        // 先保存哪一个都会覆盖另一个的内容。因此对方有未保存的修改时不保存；对方没有修改时
        // 关闭对方的标签，内容以本次保存的为准。
        let destination = to.as_deref();
        let to = destination.map(|path| self.editor.document_path(path));
        let saved_as = to.is_some();
        let other = to.as_ref().and_then(|path| {
            self.editor
                .documents
                .iter()
                .find(|d| d.id != id && d.path.as_ref() == Some(path))
                .map(|d| (d.id, d.is_dirty()))
        });
        if let Some((_, true)) = other {
            let name = to
                .as_deref()
                .map(winc_editor::display_name)
                .unwrap_or_default();
            self.notify(
                NoticeKind::Error,
                t!("workspace-save-as-dirty-elsewhere", name = name),
            );
            return false;
        }

        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let target = to.as_deref().or(doc.path.as_deref());
        // 改名、移动或删除的结果尚未返回时文档仍对应原来的路径，立即写入会重新创建已经移走的文件。
        // 上一次保存因远端没有响应而未写完时，也不再提交一次。
        if !saved_as
            && (self.saving(id)
                || !background && target.is_some_and(|path| self.file_work_affects(path)))
        {
            self.notify(NoticeKind::Warning, t!("plugin-page-files-busy"));
            return false;
        }
        let user_config = target.is_some_and(|path| self.is_user_config(path));
        if user_config && !self.check_user_config_encoding(doc.encoding) {
            return false;
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        // 所有保存都经过这里：磁盘上的文件已被其他程序修改、用户还没选择保留哪一边时不写，
        // 切到该标签，由冲突卡片决定。关闭时选「保存」、保存时格式化期间才发现冲突，都在这里拦下。
        if !saved_as && doc.check_overwrite() {
            let name = doc.name().into_owned();
            if let Some(index) = self.editor.index_of(id) {
                self.activate_tab(index);
            }
            self.notify(
                NoticeKind::Error,
                t!("workspace-save-conflict", name = name),
            );
            return false;
        }
        // 自动保存不改动已推迟的保存，后者写出时取最新的内容。
        let deferred = &self.disk.file_work.deferred;
        if quiet && background && !saved_as && deferred.iter().any(|(known, ..)| *known == id) {
            return true;
        }
        // 项目配置（`.winc/config.json`）写了的以它为准，其次是用户设置；原样写出时不整理。
        let defaults = (!as_is).then(|| {
            let project = self.project_format();
            let pick = |get: fn(&winc_config::Config) -> Option<bool>| {
                project.as_ref().and_then(get).or(get(&self.config)) == Some(true)
            };
            winc_editor::editorconfig::SaveDefaults {
                trim_trailing_whitespace: pick(|c| c.files_trim_trailing_whitespace),
                insert_final_newline: pick(|c| c.files_insert_final_newline),
            }
        });
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if let Some(defaults) = defaults {
            doc.tidy_for_save(to.as_deref(), quiet, defaults);
        }
        // 远端主机上的文档总是由后台线程写出：界面线程不发出远端的请求。必须等写完的保存在此
        // 等待后台完成。
        let remote = doc.path.as_deref().is_some_and(winc_backend::is_remote);
        // 影响这个文档的改名、移动或删除尚未完成：文档的路径可能即将改变，文件可能正被删除，后台
        // 保存推迟到它完成之后。
        let affected = (self.editor.document(id))
            .and_then(|doc| doc.path.as_deref())
            .is_some_and(|path| self.file_work_affects(path));
        if background && to.is_none() && affected {
            let deferred = &mut self.disk.file_work.deferred;
            match deferred.iter_mut().find(|(known, ..)| *known == id) {
                Some(entry) => (entry.1, entry.2) = (entry.1 && quiet, as_is),
                None => deferred.push((id, quiet, as_is)),
            }
            return true;
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if (background || remote) && to.is_none() {
            match doc.begin_save() {
                Ok(Some(mut job)) => {
                    if user_config {
                        job.require_private_permissions();
                    }
                    if background && quiet {
                        job.keep_deleted();
                    }
                    self.save_in_background(id, job, quiet);
                    if background {
                        return true;
                    }
                    self.wait_for_save(id);
                    return (self.editor.document(id)).is_some_and(|doc| !doc.is_dirty());
                }
                Ok(None) => {}
                Err(e) => {
                    let name = doc.name().into_owned();
                    self.notify(
                        NoticeKind::Error,
                        t!("workspace-save-failed", name = name, error = e.to_string()),
                    );
                    return false;
                }
            }
        }
        let old_path = saved_as.then(|| doc.path.clone()).flatten();
        let result = if user_config {
            doc.save_private(to)
        } else {
            match to {
                Some(path) => doc.save_as(path),
                None => doc.save(),
            }
        };
        let name = match (&result, destination) {
            (Err(_), Some(path)) => winc_editor::display_name(path).into_owned(),
            _ => doc.name().into_owned(),
        };

        match result {
            Ok(()) => {
                if !quiet {
                    self.flash(t!("workspace-saved", name = name));
                }
                if let Some(old) = old_path.as_deref()
                    && self.editor.document(id).and_then(|d| d.path.as_deref()) != Some(old)
                {
                    self.clear_session_breakpoints(old);
                }
                self.document_written(id, saved_as, other.map(|(id, _)| id));
                true
            }
            // 另存为的新位置不以管理员身份重试：那是用户刚选的地方，可以换一个。
            Err(e) if saved_as => {
                self.notify(
                    NoticeKind::Error,
                    t!("workspace-save-failed", name = name, error = e.to_string()),
                );
                false
            }
            Err(e) => {
                self.save_failed(id, &name, &e);
                false
            }
        }
    }

    /// 把未命名的文档 `id` 保存为远端主机上的文件 `path`，在后台写出，返回是否已经开始写。
    ///
    /// `found` 是在后台取得的该文件的信息，文件不存在时为 `None`，`config` 是同时读取的
    /// `.editorconfig` 设置。写入失败时文档仍对应该文件，内容仍未保存，可以再次保存。
    pub(in crate::app) fn save_to_remote(
        &mut self,
        id: DocumentId,
        path: PathBuf,
        found: Option<&winc_backend::fs::Metadata>,
        config: FileConfig,
    ) -> bool {
        // 同一个文件已在其他标签中打开时，规则与另存为相同。
        let other = (self.editor.documents.iter())
            .find(|doc| doc.id != id && doc.path.as_ref() == Some(&path))
            .map(|doc| (doc.id, doc.is_dirty()));
        match other {
            Some((_, true)) => {
                let name = winc_editor::display_name(&path);
                let message = t!("workspace-save-as-dirty-elsewhere", name = name);
                self.notify(NoticeKind::Error, message);
                return false;
            }
            Some((other, false)) => self.close_documents(&[other]),
            None => {}
        }
        let Some(doc) = self.editor.document_mut(id).filter(|d| d.path.is_none()) else {
            return false;
        };
        doc.assign_path(path, found, config);
        if found.is_none() {
            self.disk.saves.creating.insert(id);
        }
        self.watch_document_dirs();
        self.write_document_with(id, None, false, true)
    }

    /// 同步保存和插件事务写入成功后，统一通知文档订阅者和工作区。
    pub(in crate::app) fn document_written(
        &mut self,
        id: DocumentId,
        saved_as: bool,
        other: Option<DocumentId>,
    ) {
        let Some(revision) = self.editor.document(id).map(|d| d.revision) else {
            return;
        };
        self.blame_saved(id);
        self.git_document_saved(id);
        self.latex_saved(id);
        let lost_origin = saved_as && self.forget_saved_lsp_origin(id);
        self.lsp_saved(id);
        self.code_document_saved(id, revision, None);
        self.run_file_saved(id);
        self.send_breakpoints(id);
        self.exclude_file_saved(id);
        if let Some(snapshot) = self.config_snapshot(id) {
            self.config_checked(id, snapshot.check(), true)
        }
        self.snippet_file_saved(id);
        self.theme_file_saved(id);
        self.search_dialog_file_saved(id);
        if saved_as {
            if let Some(other) = other {
                self.close_documents(&[other]);
            }
            if lost_origin {
                self.lsp_opened(id);
            }
            let path = self.editor.document(id).and_then(|d| d.path.clone());
            if let (Some(ws), Some(path)) = (&mut self.editor.workspace, &path) {
                ws.refresh_paths(std::slice::from_ref(path));
            }
            self.picker_touched(path.into_iter().collect());
            self.watch_document_dirs();
        } else if let Some(path) = self.editor.document(id).and_then(|d| d.path.clone())
            && self
                .editor
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.listing().metadata())
        {
            self.rescan_tree_paths(std::slice::from_ref(&path));
        }
        self.run_plugins_after_save(id);
    }
}
