//! 命令行要求的三路合并（`winc -m 当前 对方 共同祖先 结果`，例如 `git mergetool`）：在后台用
//! `git merge-file` 合并三个版本，写入结果文件的文档，之后和工作区中的冲突一样逐段解决。
//!
//! 这样的文档不依赖仓库：冲突的识别不受 Git 模块开关的影响，三栏合并的两侧读取命令行给出的
//! 文件，全部解决后「完成合并」保存并关闭标签，`--wait` 随之结束。

use winc_editor::display_name;

use super::*;

/// 命令行要求的一份三路合并。
pub(crate) struct External {
    /// 结果文件的文档。
    pub doc: DocumentId,
    /// 当前一侧和对方的文件，三栏合并的两侧读取它们。
    pub sides: [PathBuf; 2],
}

/// 后台合并的结果。
pub(super) struct Merged {
    /// 结果文件的文档。
    doc: DocumentId,
    /// 合并出的内容；失败时为原因。
    text: Result<Vec<u8>, String>,
}

impl App {
    /// 开始命令行要求的三路合并 `merges`：结果文件已作为目标打开（见 [`crate::cli::Merge`]），
    /// 在后台合并三个版本后写入它的文档。结果文件没有打开时跳过。
    pub(crate) fn start_merges(&mut self, merges: &[crate::cli::Merge]) {
        for merge in merges {
            let path = self.editor.document_path(&merge.result);
            let found = (self.editor.documents.iter()).find(|d| d.path.as_deref() == Some(&path));
            let Some(doc) = found.map(|d| d.id) else {
                continue;
            };
            let sides = [merge.ours.clone(), merge.theirs.clone()];
            self.git.merge.external.retain(|e| e.doc != doc);
            self.git.merge.external.push(External { doc, sides });
            let files = [merge.ours.clone(), merge.base.clone(), merge.theirs.clone()];
            // 在当前一侧的文件所在的目录中运行：结果文件所在的目录可能还不存在。
            let dir = (merge.ours.parent()).map_or_else(PathBuf::new, Path::to_path_buf);
            let sender = self.git.merge.merged.get_or_insert_with(channel).0.clone();
            self.spawn_git(UserEvent::GitMergeSides, move |tool| {
                let cancel = winc_editor::format::Cancel::default();
                let [ours, base, theirs] = files.each_ref().map(PathBuf::as_path);
                // 标记中写文件名：命令行给出的多是临时文件，名字里带有版本（`a_LOCAL_123.rs`）。
                let labels = [ours, base, theirs].map(display_name);
                let labels = labels.each_ref().map(|label| label.as_ref());
                let text = tool
                    .map_err(|e| crate::app::git::unusable(&e))
                    .and_then(|git| git.merge_file(&dir, [ours, base, theirs], labels, &cancel));
                let _ = sender.send(Merged { doc, text });
            });
        }
    }

    /// 文档 `doc` 是否为命令行要求的三路合并的结果，是时返回它。
    pub(crate) fn external_merge(&self, doc: DocumentId) -> Option<&External> {
        self.git.merge.external.iter().find(|e| e.doc == doc)
    }

    /// 接收后台合并的结果，写入结果文件的文档；文档还在读取时读好再写。
    pub(super) fn take_merged(&mut self) {
        let merged: Vec<Merged> = (self.git.merge.merged.as_ref())
            .map(|(_, results)| results.try_iter().collect())
            .unwrap_or_default();
        for Merged { doc, text } in merged {
            let write = move |app: &mut App| app.write_merged(doc, text);
            match self.editor.document(doc).filter(|d| d.is_pending()) {
                Some(_) => self.disk.loads.then.push((doc, Box::new(write))),
                None => write(self),
            }
        }
    }

    /// 把合并出的 `text` 写入文档 `doc`，作为一步可撤销的编辑；标签已关闭时什么也不做。
    ///
    /// 换行统一为文档的换行；结果文件还不存在时沿用合并出的换行。开头的 BOM 不写入正文，由文档
    /// 的编码记录。
    fn write_merged(&mut self, doc: DocumentId, text: Result<Vec<u8>, String>) {
        let Some(index) = self.editor.index_of(doc) else {
            return;
        };
        let document = &mut self.editor.documents[index];
        let name = document.name().into_owned();
        let text = text.and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| t!("git-merge-not-utf8", name = name))
        });
        let text = text.map(|text| {
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            if document.disk_mtime().is_none() && text.contains("\r\n") {
                document.line_ending = winc_core::LineEnding::CrLf;
            }
            let unified = text.replace("\r\n", "\n");
            match document.line_ending.as_str() {
                "\n" => unified,
                ending => unified.replace('\n', ending),
            }
        });
        let lines = document.text().line_count();
        let written = text
            .and_then(|text| super::replace_lines(document, 0..lines, text).map_err(str::to_owned));
        match written {
            Ok(()) => self.relayout(),
            Err(reason) => self.notify(NoticeKind::Error, reason),
        }
        self.request_redraw();
    }

    /// 在后台读取三路合并 `doc` 两侧的文件，读好后打开三栏合并（见 [`App::poll_merge_sides`]）。
    pub(super) fn load_external_sides(&mut self, doc: DocumentId, path: PathBuf) {
        let Some(external) = self.external_merge(doc) else {
            return;
        };
        let files = external.sides.clone();
        let sender = self.git.merge.loaded.get_or_insert_with(channel).0.clone();
        self.spawn_blocking_then(UserEvent::GitMergeSides, move || {
            let read = |file: &PathBuf| winc_backend::fs::read(file).map_err(|e| e.to_string());
            let sides = read(&files[0]).and_then(|ours| Ok([Some(ours), Some(read(&files[1])?)]));
            let _ = sender.send(SidesLoaded {
                doc,
                path,
                sides,
                blame: [None, None],
            });
        });
    }

    /// 完成三路合并 `doc`：保存结果并关闭标签。
    pub(super) fn complete_external_merge(&mut self, doc: DocumentId) {
        let Some(index) = self.editor.index_of(doc) else {
            return;
        };
        if self.editor.documents[index].is_dirty() && !self.write_document(doc, None, true) {
            return;
        }
        self.git.merge.external.retain(|e| e.doc != doc);
        self.close_tab(index);
    }
}
