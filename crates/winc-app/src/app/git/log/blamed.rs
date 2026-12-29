//! 从逐行追溯打开一个提交对文件的改动，内容与从日志打开时相同。

use super::*;
use crate::app::git::blame::BlamedLine;
use winc_editor::git::BlameFile;

impl App {
    /// 在后台读取逐行追溯中 `blamed` 一行所属提交对该文件的差异，打开后显示这一行。
    ///
    /// 文件按提交时的路径查找，对照第一个父提交，根提交对照空文件。
    pub(in crate::app::git) fn open_blamed_diff(&mut self, blamed: BlamedLine) {
        self.diff.land = None;
        self.git.log.diff_request += 1;
        let request = self.git.log.diff_request;
        let sender = self.git.log.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let BlamedLine {
                root,
                commit,
                file,
                line,
            } = blamed;
            let path = BlameFile::path_in(&root, &file.path);
            let name = winc_editor::display_name(&path);
            let mut source = LogDiffSource {
                root,
                old: None,
                worktree: false,
                merge: false,
                blamed: true,
                version: short(&commit.oid).to_owned(),
                subject: commit.summary,
                detail: format!(
                    "{} · {}",
                    commit.author,
                    local_text(commit.time, commit.offset)
                ),
                new: commit.oid,
                files: Vec::new(),
                spans: Vec::new(),
            };
            let title = format!("{name} · {}", source.version);
            let mut at = 0;
            let view = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let parent = |n: usize| {
                    let revision = format!("{}^{n}", source.new);
                    git.resolve_revision(&source.root, &revision, &cancel).ok()
                };
                let old = parent(1);
                let merge = parent(2).is_some() && parent(3).is_none();
                source.files =
                    git.commit_files(&source.root, old.as_deref(), &source.new, &cancel)?;
                source.old = old;
                source.merge = merge;
                at = (source.files.iter().position(|f| f.path == path)).ok_or_else(|| {
                    t!(
                        "git-compare-branch-missing",
                        name = &*name,
                        branch = source.version.as_str()
                    )
                })?;
                prepare_log_file(&git, &source, at, indent_heuristic)
            });
            let _ = sender.send(Loaded::Diff {
                request,
                source: Arc::new(source),
                file: at,
                line: Some(line.saturating_sub(1) as usize),
                title,
                view,
            });
        });
    }

    /// 从日志或逐行追溯打开的差异 `source` 是否仍可显示：从日志打开的要求那个仓库的日志开着，
    /// 从逐行追溯打开的只要求仓库仍在当前目录中。
    pub(super) fn log_diff_open(&self, source: &LogDiffSource) -> bool {
        if source.blamed {
            return self.git.root.as_ref() == Some(&source.root)
                || self.git.repositories.contains(&source.root);
        }
        self.log_open_in(&source.root)
    }
}
