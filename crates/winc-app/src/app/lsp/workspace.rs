//! 工作区文本修改的校验、后台读取和事务应用。

use std::collections::HashSet;
use std::path::Path;

use winc_core::{EditKind, LineEnding, Selection, Transaction};
use winc_lsp::{PositionEncoding, ServerCommand, TextEdit, WorkspaceEdit};

use super::*;

/// 一组编辑完成后要执行的操作。
pub(super) enum AfterEdit {
    /// 重命名修改本身就是全部操作，附带编辑所依据的各文档版本。
    Rename(Vec<(DocumentId, u64)>),
    /// 修改完成后可执行一个服务器命令，附带查询操作时的文档版本。
    Action(Option<ServerCommand>, actions::Revisions),
    /// 将成功或失败发回服务器，附带中心分配的编辑请求编号。
    Reply(u64),
}

/// 一份编辑前已打开的文档及其版本和改动。
struct OpenEdit {
    /// 文档标识。
    id: DocumentId,
    /// 准备工作开始时的编辑版本。
    revision: u64,
    /// 根据准备时的快照换算的修改。
    changes: Vec<winc_core::Change>,
}

/// 在后台读取后才可以准备的文档。
struct Unopened {
    /// 预留给后台读取的文档标识。
    id: DocumentId,
    /// 规范化的文件路径。
    path: PathBuf,
    /// 尚未换算的文本修改。
    edits: Vec<TextEdit>,
}

/// 一次验证通过的工作区编辑。
struct Prepared {
    /// 已打开的文档及其编辑。
    open: Vec<OpenEdit>,
    /// 尚未打开且已在后台读取的文档。
    loaded: Vec<LoadedEdit>,
}

/// 在后台读好的文档及在其快照上验证过的修改。
struct LoadedEdit {
    /// 预留给标签的文档标识。
    id: DocumentId,
    /// 文档路径。
    path: PathBuf,
    /// 已加载的内容和编码。
    opened: winc_editor::Opened,
    /// 待应用的修改。
    changes: Vec<winc_core::Change>,
}

/// 后台读取的结果及处理后要执行的操作。
pub(crate) struct WorkspaceResult {
    /// 原服务器的运行标识。
    wake: u64,
    /// 完成后要执行的操作。
    after: AfterEdit,
    /// 文档和事务。任何一处无法准备时舍弃整组编辑。
    edit: Option<Prepared>,
}

impl std::fmt::Debug for WorkspaceResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceResult")
            .field("wake", &self.wake)
            .field("prepared", &self.edit.is_some())
            .finish_non_exhaustive()
    }
}

impl App {
    /// 校验文档版本，已有内容直接使用，尚未打开的文件交给后台读取。
    pub(super) fn apply_lsp_workspace(&mut self, wake: u64, edit: WorkspaceEdit, after: AfterEdit) {
        let prepared = self.prepare_workspace(wake, edit, &after);
        let Some((encoding, open, unopened)) = prepared else {
            self.finish_lsp_workspace(WorkspaceResult {
                wake,
                after,
                edit: None,
            });
            return;
        };
        if unopened.is_empty() {
            self.finish_lsp_workspace(WorkspaceResult {
                wake,
                after,
                edit: Some(Prepared {
                    open,
                    loaded: Vec::new(),
                }),
            });
            return;
        }
        let work = move || {
            let loaded = unopened
                .into_iter()
                .map(|item| {
                    let opened = Document::read_any(&item.path);
                    let rope = opened.editable_rope()?;
                    let line_ending = LineEnding::detect(rope);
                    let changes = edits::changes(rope, encoding, line_ending, item.edits)?;
                    Some(LoadedEdit {
                        id: item.id,
                        path: item.path,
                        opened,
                        changes,
                    })
                })
                .collect::<Option<Vec<_>>>();
            WorkspaceResult {
                wake,
                after,
                edit: loaded.map(|loaded| Prepared { open, loaded }),
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ =
                    proxy.send_event(UserEvent::LspTask(Box::new(Background::Workspace(work()))));
            });
        } else {
            self.finish_lsp_workspace(work());
        }
    }

    /// 检查所有目标，并把编辑分成已打开和尚未打开的两组。
    ///
    /// 任一目标已在另一个窗口中打开时舍弃整组编辑，无论该文档是否与服务器关联。
    fn prepare_workspace(
        &mut self,
        wake: u64,
        edit: WorkspaceEdit,
        after: &AfterEdit,
    ) -> Option<(PositionEncoding, Vec<OpenEdit>, Vec<Unopened>)> {
        let confine_root = matches!(after, AfterEdit::Reply(_));
        let revisions = match after {
            AfterEdit::Rename(synced) => Some(synced.as_slice()),
            AfterEdit::Action(_, queried) => Some(queried.as_ref()),
            AfterEdit::Reply(_) => None,
        };
        if edit.resource_operations || self.editor.all_locked() {
            return None;
        }
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let (key, server) = hub.find(wake)?;
        let encoding = server.caps.as_ref()?.encoding;
        let session = self.lsp.sessions.get(key);
        let mut open = Vec::new();
        let mut unopened = Vec::new();
        let mut seen = HashSet::new();
        let owner = self.lsp_owner();
        let elsewhere = |uri: &str| hub.owner(key, uri).is_some_and(|(o, _)| o != owner);
        for item in edit.documents {
            let given = winc_editor::shell::lsp_path(&key.root, &item.uri)?;
            let path = self.editor.document_path(&given);
            let allowed = if winc_backend::is_remote(&key.root) {
                winc_backend::locate(&path).map(|at| at.target)
                    == winc_backend::locate(&key.root).map(|at| at.target)
                    && (!confine_root
                        || (winc_backend::fs::path_inside(&given, &key.root)
                            && winc_backend::fs::path_inside(&path, &key.root)))
                    && !winc_backend::fs::touches_git(&path)
            } else {
                let real_root = winc_config::files::canonicalize(&key.root)
                    .unwrap_or_else(|_| key.root.clone());
                let inside = (winc_backend::fs::path_inside(&given, &key.root)
                    || winc_backend::fs::path_inside(&given, &real_root))
                    && (winc_backend::fs::path_inside(&path, &real_root)
                        || winc_backend::fs::path_inside(&path, &key.root));
                (!confine_root || inside) && !winc_backend::fs::touches_git(&path)
            };
            if !allowed {
                return None;
            }
            // 另一个窗口中打开的文件可能有未保存的修改，在本窗口中修改会产生两份不同的副本。
            if elsewhere(&item.uri)
                || self.open_in_other_window(&path)
                || self.open_in_other_window(&given)
            {
                return None;
            }
            if !seen.insert(path.clone()) {
                return None;
            }
            if let Some(doc) = self
                .editor
                .documents
                .iter()
                .find(|doc| doc.path.as_ref() == Some(&path))
            {
                // 处于临时编辑中（就地重命名）的文档在结束时撤回全部修改，不接受其他编辑。
                if doc.readonly_reason().is_some() || doc.in_provisional() {
                    return None;
                }
                let sent = session.and_then(|session| session.documents.get(&doc.id));
                // 服务器没有收到文档的当前内容时，编辑依据的是旧文本，不带版本的编辑同样拒绝。
                let stale = match sent {
                    Some(sent) => sent.version_stale(item.version) || sent.has_unsent_edits(doc),
                    None => item.version.is_some() || doc.is_dirty(),
                };
                // 等待应答期间的修改已经发给服务器，不带版本的编辑按发出请求时的版本核对。
                let edited = match revisions {
                    Some(synced) if item.version.is_none() => {
                        (synced.iter().find(|(id, _)| *id == doc.id))
                            .map_or(doc.is_dirty(), |&(_, revision)| revision != doc.revision)
                    }
                    _ => false,
                };
                if stale || edited {
                    return None;
                }
                open.push(OpenEdit {
                    id: doc.id,
                    revision: doc.revision,
                    changes: edits::changes(
                        doc.text().rope()?,
                        encoding,
                        doc.line_ending,
                        item.edits,
                    )?,
                });
            } else {
                if item.version.is_some() {
                    return None;
                }
                unopened.push((path, item.edits));
            }
        }
        let unopened = unopened
            .into_iter()
            .map(|(path, edits)| Unopened {
                id: self.editor.allocate_id(),
                path,
                edits,
            })
            .collect();
        Some((encoding, open, unopened))
    }

    /// 确认从发起读取到现在目标未变，再按文档提交事务。
    pub(super) fn finish_lsp_workspace(&mut self, result: WorkspaceResult) {
        let WorkspaceResult { wake, after, edit } = result;
        let hub = self.lsp_hub();
        let Some(key) = hub.borrow().find(wake).map(|(key, _)| key.clone()) else {
            return;
        };
        let applied = edit.is_some_and(|edit| self.commit_workspace(edit));
        if let AfterEdit::Reply(ticket) = after {
            let outcome = if applied {
                Ok(())
            } else {
                Err(t!("lsp-edit-failed").to_owned())
            };
            hub.borrow_mut().reply_edit(&key, ticket, outcome);
        } else if !applied {
            self.hint_at_name(t!("lsp-edit-failed"));
        } else if let AfterEdit::Action(Some(command), _) = after {
            self.execute_lsp_action(wake, command);
        }
    }

    /// 所有已打开文档仍保持原版本时，每个文档只提交一个撤销单元。
    fn commit_workspace(&mut self, edit: Prepared) -> bool {
        if self.editor.all_locked()
            || !edit.open.iter().all(|job| {
                self.editor.document(job.id).is_some_and(|doc| {
                    doc.revision == job.revision
                        && doc.readonly_reason().is_none()
                        && !doc.in_provisional()
                })
            })
            || edit.loaded.iter().any(|new| {
                self.open_in_other_window(&new.path)
                    || (self.editor.documents.iter())
                        .any(|doc| doc.path.as_ref() == Some(&new.path))
            })
        {
            return false;
        }
        let active = self.editor.active().map(|doc| doc.id);
        for job in edit.open {
            if let Some(doc) = self.editor.document_mut(job.id) {
                apply(doc, job.changes);
            }
        }
        for job in edit.loaded {
            let mut doc = Document::from_opened(job.id, job.path, job.opened);
            apply(&mut doc, job.changes);
            self.editor.insert_document(doc);
        }
        if let Some(index) = active.and_then(|id| self.editor.index_of(id)) {
            self.editor.active = Some(index);
        }
        self.lsp_documents_changed();
        self.relayout();
        self.request_redraw();
        true
    }
}

impl App {
    /// 是否有其他窗口打开了 `path`。
    fn open_in_other_window(&self, path: &Path) -> bool {
        self.link.shared.opened_elsewhere(path, self.link.key)
    }
}

/// 应用以字符为单位的修改，让选区随原文本移动。
pub(super) fn apply(doc: &mut Document, changes: Vec<winc_core::Change>) {
    if !changes.is_empty() {
        let before = doc.selection;
        let mapped = winc_core::diff::map_positions(&changes, &[before.anchor, before.head]);
        let after = Selection::new(mapped[0], mapped[1]);
        doc.apply(Transaction::new(changes, before, after, EditKind::Other));
    }
}
