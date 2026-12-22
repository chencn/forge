//! 暂存、提交和回滚。
//!
//! [`Git::unstage`]、[`Git::stage_content`] 改写暂存区，[`Git::commit`] 提交暂存区的内容，
//! [`Git::rollback`] 把文件恢复为 `HEAD` 中的版本，[`Git::discard_unstaged`] 把工作区恢复为暂存区
//! 中的版本。路径过多时各命令分批运行（[`path_batches`]）。

use super::*;

/// 提交信息模板的大小上限（字节）。取自调参：远大于常见的模板，限制的是读入提交信息框的内容。
const TEMPLATE_LIMIT: u64 = 64 * 1024;

impl Git {
    /// 把已跟踪的 `paths` 在工作区中恢复为暂存区中的版本（`git restore --worktree`）。
    ///
    /// # Errors
    ///
    /// `git` 报错时返回它的说明。
    pub fn discard_unstaged(&self, root: &Path, paths: &[PathBuf]) -> Result<(), String> {
        self.restore_worktree(root, None, paths)
    }

    /// 把 `paths` 恢复为版本 `rev` 中的内容到工作区（`git restore --source=<rev> --worktree --`），
    /// 不修改暂存区，以便用户检查改动后再决定是否提交。
    ///
    /// # Errors
    ///
    /// `git` 报错时返回它的说明。
    pub fn restore_from(&self, root: &Path, rev: &str, paths: &[PathBuf]) -> Result<(), String> {
        self.restore_worktree(root, Some(rev), paths)
    }

    fn restore_worktree(
        &self,
        root: &Path,
        source: Option<&str>,
        paths: &[PathBuf],
    ) -> Result<(), String> {
        self.require_trust(root)?;
        let source = source.map(|rev| format!("--source={rev}"));
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command.arg("restore");
            if let Some(source) = &source {
                command.arg(source);
            }
            command.args(["--worktree", "--"]).args(batch);
            self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
        }
        Ok(())
    }

    /// 回滚已跟踪的 `paths`：暂存区和工作区都恢复成 `HEAD` 里的内容（`git restore`）。
    ///
    /// `added` 是 `HEAD` 里没有、新加入版本管理的文件，只从暂存区移除，工作区里的文件由调用方处理。
    ///
    /// # Errors
    ///
    /// `git` 报错时返回它的说明。
    pub fn rollback(
        &self,
        root: &Path,
        paths: &[PathBuf],
        added: &[PathBuf],
    ) -> Result<(), String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        if !added.is_empty() {
            for batch in path_batches(root, added) {
                let mut command = self.command(root);
                command
                    .args(["rm", "--cached", "--quiet", "--"])
                    .args(batch);
                self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
            }
        }
        if !paths.is_empty() {
            for batch in path_batches(root, paths) {
                let mut command = self.command(root);
                let restore = ["restore", "--source=HEAD", "--staged", "--worktree", "--"];
                command.args(restore).args(batch);
                self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
            }
        }
        Ok(())
    }

    /// 提交暂存区的内容，返回新提交号的前 7 位；`amend` 的含义见 [`CommitOptions`]。
    ///
    /// # Errors
    ///
    /// 同 [`Git::commit_with`]。
    pub fn commit(&self, root: &Path, message: &str, amend: bool) -> Result<String, String> {
        let options = CommitOptions {
            amend,
            ..CommitOptions::default()
        };
        self.commit_with(root, message, options)
    }

    /// 按 `options` 提交暂存区的内容，返回新提交号的前 7 位。
    ///
    /// # Errors
    ///
    /// `git` 报错（hooks 拒绝、没有可提交的内容、身份没配置……）时返回它的说明。
    pub fn commit_with(
        &self,
        root: &Path,
        message: &str,
        options: CommitOptions,
    ) -> Result<String, String> {
        let CommitOptions {
            amend,
            sign_off,
            no_verify,
        } = options;
        self.require_trust(root)?;
        let mut command = self.command(root);
        // `whitespace` 只去掉首尾空行和行尾空白；`strip` 还会删掉 `#` 开头的行，
        // 「#42 修复登录」这样的信息会被整段删除。
        command.args(["commit", "--file=-", "--cleanup=whitespace"]);
        if amend {
            command.arg("--amend");
        }
        if sign_off {
            command.arg("--signoff");
        }
        if no_verify {
            command.arg("--no-verify");
        }
        self.run_commit(root, &mut command, message)?;
        self.short_head(root)
    }

    /// 把 `paths` 移出暂存区：暂存区中恢复成 `HEAD` 里的内容，工作区里的文件不变。
    ///
    /// 还没有提交过时从暂存区移除这些文件。
    ///
    /// # Errors
    ///
    /// 仓库不受信任、`git` 报错时返回说明。
    pub fn unstage(&self, root: &Path, paths: &[PathBuf]) -> Result<(), String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        let born = self.born(root, &cancel);
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            if born {
                command.args(["reset", "--quiet", "--"]);
            } else {
                // `--force`：暂存的内容与工作区不同（只暂存了一部分）时 `git rm` 默认拒绝。
                let args = ["rm", "--cached", "--force", "--quiet", "-r"];
                command.args(args).args(["--ignore-unmatch", "--"]);
            }
            command.args(batch);
            self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        }
        Ok(())
    }

    /// 返回这次提交会新增的行（不含开头的 `+`）：`staged` 时是暂存区相对 `HEAD` 新增的，否则是
    /// `paths` 在工作区里相对 `HEAD` 新增的。未跟踪的文件不在其中，由调用方自己读。
    ///
    /// # Errors
    ///
    /// `git` 报错时返回说明。
    pub fn added_lines(
        &self,
        root: &Path,
        staged: bool,
        paths: &[PathBuf],
    ) -> Result<Vec<String>, String> {
        let cancel = Cancel::default();
        let mut added = Vec::new();
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command.args(["diff", "--no-color", "--no-ext-diff", "--unified=0"]);
            // 不运行仓库配置的 `diff.*.textconv`，也不进入子模块（其配置不在信任检查的范围内）。
            command.args(["--no-textconv", "--ignore-submodules=dirty"]);
            command.arg(if staged { "--cached" } else { "HEAD" });
            command.arg("--").args(batch);
            let stdout = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
            added.extend(added_in_diff(&String::from_utf8_lossy(&stdout)).map(str::to_owned));
        }
        Ok(added)
    }

    /// 仓库是否已经有提交（`HEAD` 指向一个提交）。
    pub(super) fn born(&self, root: &Path, cancel: &Cancel) -> bool {
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
        self.run(&mut command, SHOW_TIMEOUT, cancel).is_ok()
    }

    /// 读最近 `commits` 个提交：其他作者（`名字 <邮箱>`，按 `.mailmap` 归并，最近的在前，不重复，
    /// 不含仓库配置的当前用户）和当前用户自己写的提交信息（最近的在前，不重复，最多 `own` 条）。
    ///
    /// # Errors
    ///
    /// `git` 报错时返回说明。
    pub fn recent_history(
        &self,
        root: &Path,
        status: &Status,
        commits: usize,
        own: usize,
        cancel: &Cancel,
    ) -> Result<RecentHistory, String> {
        use std::collections::HashSet;

        let me = &status.user_email;
        let mut history = RecentHistory {
            me: me.clone(),
            ..RecentHistory::default()
        };
        let Some(oid) = &status.oid else {
            return Ok(history);
        };

        // 只扫描最近 `commits` 条非合并提交的哈希与作者（不拉取可能长达数 MB 的 `%B`），
        // 避免在百万提交大仓库里因 `--author` 找不到匹配而向历史深处扫描全库。
        let mut command = self.command(root);
        let count = format!("--max-count={commits}");
        // 锚定读取状态时的提交，避免切换分支时把新分支历史写入旧提交的缓存。
        command.args([
            "log",
            "--no-merges",
            "--format=%H%x00%aN <%aE>",
            &count,
            "--end-of-options",
            oid,
            "--",
        ]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        let me_suffix = (!me.is_empty()).then(|| format!("<{me}>"));
        let mut seen_authors: HashSet<String> = HashSet::new();
        let mut own_oids: Vec<String> = Vec::new();
        let max_own_oids = own.saturating_mul(2);
        for line in String::from_utf8_lossy(&stdout).lines() {
            let Some((oid, author)) = line.split_once('\0') else {
                continue;
            };
            if author.is_empty() {
                continue;
            }
            if me_suffix
                .as_deref()
                .is_some_and(|suffix| author.to_lowercase().ends_with(suffix))
            {
                if own_oids.len() < max_own_oids && is_commit_hash(oid) {
                    own_oids.push(oid.to_owned());
                }
                continue;
            }
            if seen_authors.insert(author.to_owned()) {
                history.authors.push(author.to_owned());
            }
        }

        // 只为命中的本人提交单独取 `%B`；在大仓库中没有本人提交时跳过第二次进程调用。
        if !own_oids.is_empty() && own > 0 {
            let mut command = self.command(root);
            command.args(["show", "-s", "--format=%B%x1e", "--end-of-options"]);
            command.args(&own_oids);
            if let Ok(stdout) = self.run(&mut command, STATUS_TIMEOUT, cancel) {
                let mut seen_own: HashSet<String> = HashSet::new();
                for record in String::from_utf8_lossy(&stdout).split('\x1e') {
                    let message = record.trim_start_matches('\n').trim_end();
                    if !message.is_empty() && seen_own.insert(message.to_owned()) {
                        history.own.push(message.to_owned());
                        if history.own.len() >= own {
                            break;
                        }
                    }
                }
            }
        }
        Ok(history)
    }

    /// 返回配置项 `commit.template` 所指文件的内容，即提交信息模板。没有配置、读不到文件或文件
    /// 只有空白时为 `None`。
    ///
    /// 取值规则同 `git commit`：仓库的配置优先于全局配置，`~/` 展开为仓库所在主机上用户的主目录，
    /// 相对路径相对于仓库的根目录。文件在仓库所在的主机上读取。
    pub fn commit_template(&self, root: &Path, cancel: &Cancel) -> Option<String> {
        let mut command = self.command(root);
        command.args(["config", "--path", "--get", "commit.template"]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel).ok()?;
        let text = String::from_utf8_lossy(&stdout);
        let path = text.trim_end_matches(['\n', '\r']);
        if path.is_empty() {
            return None;
        }
        // 路径由仓库配置指定：只读大小有限的普通文件。
        let path = crate::host::resolve(root, path);
        let found = winc_backend::fs::metadata(&path).ok()?;
        if !found.is_file() || found.len > TEMPLATE_LIMIT {
            return None;
        }
        let template = winc_backend::fs::read_to_string(path).ok()?;
        (!template.trim().is_empty()).then_some(template)
    }

    /// 是否工作区里的文件 `path` 与暂存区中的内容相同；`git` 运行失败时按不同处理。
    pub fn matches_index(&self, root: &Path, path: &Path) -> bool {
        let mut command = self.command(root);
        command.args(["diff", "--name-only", "--no-ext-diff"]);
        command.arg("--ignore-submodules=dirty").arg("--").arg(path);
        self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())
            .is_ok_and(|names| names.trim_ascii().is_empty())
    }

    /// 把 `content` 登记为文件 `path` 在暂存区中的内容，工作区里的文件不变。
    ///
    /// `content` 是工作区里的形式，写入时套用该路径的过滤器（换行符的转换等）；文件的模式取自
    /// 工作区里的文件。
    ///
    /// # Errors
    ///
    /// 仓库不受信任、`git` 报错时返回说明。
    pub fn stage_content(&self, root: &Path, path: &Path, content: Vec<u8>) -> Result<(), String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        let relative = slash_path(root, path)?;
        let mut command = self.command(root);
        command
            .args(["hash-object", "-w", "--stdin"])
            .arg(joined_arg(&[OsStr::new("--path="), &relative]))
            .stderr(Stdio::piped());
        let oid = match process::run(&mut command, content, STATUS_TIMEOUT, &cancel) {
            Ok(output) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).trim().to_owned()
            }
            Ok(output) => return Err(failure(&output.stderr)),
            Err(e) => return Err(describe(&e)),
        };
        let mode = self.file_mode(root, path, &relative, &cancel)?;
        let mut command = self.command(root);
        command
            .args(["update-index", "--add", "--cacheinfo"])
            .arg(joined_arg(&[
                OsStr::new(&format!("{mode},{oid},")),
                &relative,
            ]));
        self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        Ok(())
    }

    /// 运行 `git commit`，提交信息由标准输入传入。远端的仓库没有提交者身份时按需借用本机的
    /// （见 [`Git::borrow_identity`]）。
    pub(super) fn run_commit(
        &self,
        root: &Path,
        command: &mut Command,
        message: &str,
    ) -> Result<(), String> {
        command
            .stderr(Stdio::piped())
            .envs(self.borrowed_identity(root));
        // 钩子可能运行很久：命令一开始就记下，钩子的输出随到随记。
        let live = output::begin(root, &["commit"]);
        let watch: process::Watch = {
            let live = std::sync::Arc::clone(&live);
            std::sync::Arc::new(move |bytes: &[u8]| output::feed(&live, bytes))
        };
        let (input, cancel) = (message.as_bytes().to_vec(), Cancel::default());
        match process::run_watched(command, input, COMMIT_TIMEOUT, &cancel, Some(watch)) {
            Ok(output) => {
                // hooks 的输出可能在标准输出里。
                let mut text = output.stderr;
                text.extend_from_slice(&output.stdout);
                output::finish(&live, output.status.code(), &text);
                if output.status.success() {
                    Ok(())
                } else {
                    Err(failure(&text))
                }
            }
            Err(e) => {
                let reason = describe(&e);
                output::finish(&live, None, reason.as_bytes());
                Err(reason)
            }
        }
    }

    /// 返回 `HEAD` 的提交号（前 7 位）。
    fn short_head(&self, root: &Path) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["rev-parse", "--short", "HEAD"]);
        let oid = self.run(&mut command, SHOW_TIMEOUT, &Cancel::default())?;
        Ok(String::from_utf8_lossy(&oid).trim().to_owned())
    }

    /// 返回 `HEAD` 指向的提交；还没有提交过、`git` 运行失败时为 `None`。
    pub fn last_commit(&self, root: &Path) -> Option<LastCommit> {
        let mut command = self.command(root);
        command.args([
            "log",
            "-1",
            "--date=format-local:%Y-%m-%d %H:%M",
            "--format=%H%x00%ct%x00%ad%x00%B",
        ]);
        let stdout = self
            .run(&mut command, SHOW_TIMEOUT, &Cancel::default())
            .ok()?;
        let text = String::from_utf8_lossy(&stdout);
        let mut fields = text.splitn(4, '\0');
        let oid = fields.next()?.trim().to_owned();
        let time = fields.next()?.trim().parse().ok()?;
        let local = fields.next()?.to_owned();
        let message = fields.next()?.trim_end().to_owned();
        let subject = message.lines().next().unwrap_or_default().to_owned();
        (!oid.is_empty()).then_some(LastCommit {
            oid,
            subject,
            message,
            time,
            local,
        })
    }

    /// 撤销 `HEAD` 指向的提交 `oid`：分支退回上一个提交，这次提交的改动留在暂存区，工作区不动
    /// （同 `git reset --soft HEAD~1`）；`oid` 是第一个提交时删掉分支的引用，改动同样留在暂存区。
    ///
    /// 只在分支仍指向 `oid` 时改动（`update-ref` 带旧值），之后又提交过、换了分支时不撤销。
    ///
    /// # Errors
    ///
    /// 仓库不受信任、`HEAD` 已经不是 `oid`、读不到 `oid` 或它的父提交（浅克隆的边界）、`git`
    /// 报错时返回说明。
    pub fn undo_commit(&self, root: &Path, oid: &str) -> Result<(), String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        let parents = self.parents(root, oid, &cancel)?;
        let mut command = self.command(root);
        command.args(["update-ref", "-m", "reset: undo commit"]);
        match parents.first() {
            Some(parent) => command.args(["HEAD", parent, oid]),
            None => command.args(["-d", "HEAD", oid]),
        };
        self.run(&mut command, SHOW_TIMEOUT, &cancel)?;
        Ok(())
    }

    /// 返回提交 `oid` 记录的父提交，第一个父提交在前；根提交返回空表。
    ///
    /// 读取提交对象本身，不解析 `oid^`：浅克隆边界上的提交记录着父提交而仓库中没有它，解析
    /// 失败时与根提交无法区分，据此改动引用会丢掉分支。
    ///
    /// # Errors
    ///
    /// `oid` 不是提交、`git` 运行失败时返回原因。
    pub(super) fn parents(
        &self,
        root: &Path,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<Vec<String>, String> {
        let mut command = self.command(root);
        command.args(["cat-file", "commit", "--end-of-options", oid]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        Ok(commit_parents(&String::from_utf8_lossy(&stdout)))
    }

    /// 返回上一次提交的完整提交信息；还没有提交过、`git` 运行失败时为空字符串。
    pub fn last_message(&self, root: &Path) -> String {
        let mut command = self.command(root);
        command.args(["log", "-1", "--format=%B"]);
        match self.run(&mut command, SHOW_TIMEOUT, &Cancel::default()) {
            Ok(stdout) => String::from_utf8_lossy(&stdout).trim_end().to_owned(),
            Err(_) => String::new(),
        }
    }
}

/// 最近的提交里读出的作者和自己写的提交信息，见 [`Git::recent_history`]。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentHistory {
    /// 其他作者，`名字 <邮箱>`，最近的在前。
    pub authors: Vec<String>,
    /// 当前用户写的提交信息，最近的在前。
    pub own: Vec<String>,
    /// 仓库配置的当前用户的邮箱（`user.email`，小写）；没有配置时为空。
    pub me: String,
}

/// 返回提交对象的原文 `commit`（`git cat-file commit` 的输出）中记录的父提交，按记录的顺序。
///
/// 父提交写在开头的各行 `parent <提交号>` 中，到第一个空行（提交信息之前）为止。
pub(super) fn commit_parents(commit: &str) -> Vec<String> {
    commit
        .lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("parent "))
        .map(|oid| oid.trim().to_owned())
        .collect()
}

/// 返回 `git diff` 输出 `diff` 中新增的行（不含开头的 `+`）。
///
/// 只读第一个 `@@` 之后的行：文件头里的 `+++ b/…` 不是新增的内容，而内容以 `++` 开头的新增行
/// 在差异里同样以 `+++` 开头，不能按前缀区分。
pub(super) fn added_in_diff(diff: &str) -> impl Iterator<Item = &str> {
    let mut in_hunk = false;
    diff.lines().filter_map(move |line| {
        if line.starts_with("diff ") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        } else if in_hunk {
            return line.strip_prefix('+');
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_from_restores_single_file_to_worktree_without_staging() {
        let Ok(git) = Git::find(&crate::shell::Shell::default()) else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("winc-restore-from-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.as_path();
        let run = |args: &[&str]| {
            let out = std::process::Command::new(&git.program)
                .current_dir(root)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {:?}", out.stderr);
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        run(&["init"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "v1\n").unwrap();
        std::fs::write(root.join("b.txt"), "keep\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "first"]);
        let first = run(&["rev-parse", "HEAD"]);

        std::fs::write(root.join("a.txt"), "v2\n").unwrap();
        std::fs::write(root.join("b.txt"), "updated\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "second"]);

        git.restore_from(root, &first, &[root.join("a.txt")])
            .unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "v1\n");
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "updated\n"
        );
        // 仅恢复到工作区，不自动暂存。
        assert!(run(&["diff", "--cached", "--name-only"]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
