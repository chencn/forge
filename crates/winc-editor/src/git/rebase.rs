//! 交互式变基：读取要变基的提交，按用户的安排生成 `git rebase -i` 的待办列表并执行。
//!
//! 待办列表通过 `GIT_SEQUENCE_EDITOR` 写入。改写的提交信息写在待办的 `exec` 行里，不依赖临时文件，
//! 变基因冲突暂停后继续时仍然有效；待办文件在 `git rebase` 返回后删除。

use super::*;

/// 对一个提交的处理方式，对应 `git rebase -i` 待办列表的命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RebaseAction {
    /// 保留提交。
    Pick,
    /// 保留提交并改写信息。
    Reword,
    /// 应用提交后暂停，供用户修改。
    Edit,
    /// 并入上一个提交，合并两者的信息。
    Squash,
    /// 并入上一个提交，丢弃此提交的信息。
    Fixup,
    /// 丢弃提交。
    Drop,
}

/// 要变基的一个提交。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseCommit {
    /// 完整的提交号。
    pub oid: String,
    /// 信息的第一行。
    pub subject: String,
    /// 完整的信息。
    pub message: String,
}

/// 一次交互式变基的范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebasePlan {
    /// 变基的基点；从根提交开始时为 `None`。
    pub base: Option<String>,
    /// 范围内的提交，最早的在前。
    pub commits: Vec<RebaseCommit>,
    /// 范围内已存在于远程分支的提交数；改写这些提交后需要强制推送。
    pub pushed: usize,
}

/// 待办列表中的一步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseStep {
    /// 完整的提交号。
    pub oid: String,
    /// 处理方式。
    pub action: RebaseAction,
    /// [`RebaseAction::Reword`] 的新信息。
    pub message: Option<String>,
}

/// 把 `message` 写成 `exec` 行的 shell 参数：由 `printf '%b'` 还原。
///
/// 待办列表按行解析，信息中的换行符必须转义；单引号内只有单引号本身需要处理。
fn shell_message(message: &str) -> String {
    let escaped = message
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\'', "'\\''");
    format!("'{escaped}'")
}

/// 改写信息的 `exec` 行中信息前后的部分。
const REWORD: (&str, &str) = (
    " printf '%b' ",
    " | git commit --amend --allow-empty --cleanup=whitespace --file=-",
);

/// 去掉待办列表 `todo` 开头改写信息的 `exec` 行，第一行不是这样的行时返回 `None`。
///
/// 它改写的是前一行 `pick` 的提交。待办列表中 `exec` 可以缩写为 `x`。
fn without_reword(todo: &[u8]) -> Option<&[u8]> {
    let end = todo.iter().position(|&b| b == b'\n');
    let (line, rest) = end.map_or((todo, &[][..]), |end| (&todo[..end], &todo[end + 1..]));
    let command = (line.strip_prefix(b"exec")).or_else(|| line.strip_prefix(b"x"))?;
    (command.starts_with(REWORD.0.as_bytes()) && command.ends_with(REWORD.1.as_bytes()))
        .then_some(rest)
}

/// 返回 `steps` 对应的待办列表，`root` 表示从根提交开始。
///
/// 改写用 `pick` 加 `exec` 实现：`reword` 需要打开编辑器，而 `exec` 把新信息写在列表里。
/// `branches` 是随变基移动的分支（所指的提交号，引用名），写在所指的提交和并入它的提交之后。
pub fn rebase_todo(steps: &[RebaseStep], branches: &[(String, String)], root: bool) -> String {
    let mut todo = String::new();
    let mut refs: Vec<&str> = Vec::new();
    // 从根提交开始时，应用第一个提交之前的 `HEAD` 是临时的空提交，分支不移到那里。
    let mut applied = !root;
    let write_refs = |todo: &mut String, refs: &mut Vec<&str>, applied: bool| {
        for name in refs.drain(..).filter(|_| applied) {
            todo.push_str(&format!("update-ref {name}\n"));
        }
    };
    for step in steps {
        let command = match step.action {
            RebaseAction::Pick | RebaseAction::Reword => "pick",
            RebaseAction::Edit => "edit",
            RebaseAction::Squash => "squash",
            RebaseAction::Fixup => "fixup",
            RebaseAction::Drop => "drop",
        };
        if matches!(command, "pick" | "edit") {
            write_refs(&mut todo, &mut refs, applied);
            applied = true;
        }
        todo.push_str(&format!("{command} {}\n", step.oid));
        if let (RebaseAction::Reword, Some(message)) = (step.action, &step.message) {
            let (before, after) = REWORD;
            let message = shell_message(message);
            todo.push_str(&format!("exec{before}{message}{after}\n"));
        }
        let here = branches.iter().filter(|(oid, _)| *oid == step.oid);
        refs.extend(here.map(|(_, name)| name.as_str()));
    }
    write_refs(&mut todo, &mut refs, applied);
    todo
}

/// 解析 `git log --format=%H%x1f%P%x1f%B%x1e` 的输出，返回提交和其中是否有合并提交。
fn parse_commits(text: &str) -> (Vec<RebaseCommit>, bool) {
    let mut merges = false;
    let commits = text
        .split('\x1e')
        .filter_map(|record| {
            let mut fields = record.trim_start().splitn(3, '\x1f');
            let (oid, parents, message) = (fields.next()?, fields.next()?, fields.next()?);
            merges |= parents.split_whitespace().count() > 1;
            let message = message.trim_end().to_owned();
            Some(RebaseCommit {
                oid: oid.to_owned(),
                subject: message.lines().next().unwrap_or_default().to_owned(),
                message,
            })
        })
        .collect();
    (commits, merges)
}

impl Git {
    /// 返回从提交 `oid`（包含）到 `HEAD` 的交互式变基范围。
    ///
    /// # Errors
    ///
    /// `oid` 不在当前分支上、范围内有合并提交或 `git` 运行失败时返回原因。
    pub fn rebase_plan(&self, root: &Path, oid: &str) -> Result<RebasePlan, String> {
        self.require_trust(root)?;
        self.on_branch(root, oid)?;
        let cancel = Cancel::default();
        // 根提交没有父提交，范围取整条历史；读不到提交时返回原因，不当作根提交处理。
        let base = self.parents(root, oid, &cancel)?.into_iter().next();
        let range = base
            .as_ref()
            .map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));

        let mut command = self.command(root);
        command.args(["log", "--reverse", "--format=%H%x1f%P%x1f%B%x1e", &range]);
        let stdout = self.run(&mut command, LOG_TIMEOUT, &cancel)?;
        let (commits, merges) = parse_commits(&String::from_utf8_lossy(&stdout));
        if merges {
            return Err(winc_i18n::t!("git-rebase-has-merges").to_owned());
        }

        let mut command = self.command(root);
        command.args(["rev-list", "--count", &range, "--not", "--remotes"]);
        let local = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        let local: usize = String::from_utf8_lossy(&local).trim().parse().unwrap_or(0);
        Ok(RebasePlan {
            base,
            pushed: commits.len().saturating_sub(local),
            commits,
        })
    }

    /// 检查提交 `oid` 在当前分支上（是 `HEAD` 或它的祖先）。
    ///
    /// # Errors
    ///
    /// 不在当前分支上或 `git` 运行失败时返回原因。
    pub fn on_branch(&self, root: &Path, oid: &str) -> Result<(), String> {
        let mut command = self.command(root);
        let args = [
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            oid,
            "HEAD",
        ];
        command.args(args);
        match self.run(&mut command, STATUS_TIMEOUT, &Cancel::default()) {
            Ok(_) => Ok(()),
            Err(_) => Err(winc_i18n::t!("git-rebase-not-on-branch").to_owned()),
        }
    }

    /// 返回改写提交 `oid` 的信息用的范围：`oid` 是 `HEAD` 时只有它自己（以修改上一次提交完成，
    /// 合并提交也可以），否则同 [`Git::rebase_plan`]。
    ///
    /// # Errors
    ///
    /// 同 [`Git::rebase_plan`]。
    pub fn reword_plan(&self, root: &Path, oid: &str) -> Result<RebasePlan, String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
        let head = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        if String::from_utf8_lossy(&head).trim() != oid {
            return self.rebase_plan(root, oid);
        }
        let mut command = self.command(root);
        command.args(["log", "-1", "--format=%H%x1f%P%x1f%B%x1e", oid]);
        let stdout = self.run(&mut command, LOG_TIMEOUT, &cancel)?;
        let (commits, _) = parse_commits(&String::from_utf8_lossy(&stdout));
        let mut command = self.command(root);
        command.args([
            "rev-list",
            "--count",
            "--max-count=1",
            oid,
            "--not",
            "--remotes",
        ]);
        let local = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        let local: usize = String::from_utf8_lossy(&local).trim().parse().unwrap_or(0);
        Ok(RebasePlan {
            base: None,
            pushed: commits.len().saturating_sub(local),
            commits,
        })
    }

    /// 把 `HEAD` 指向的提交 `oid` 的信息改成 `message`，暂存区里的更改不并入。
    ///
    /// # Errors
    ///
    /// 仓库未获信任、`HEAD` 已不是 `oid`、`git` 报错（钩子拒绝等）时返回原因。
    pub fn reword_head(&self, root: &Path, oid: &str, message: &str) -> Result<(), String> {
        self.require_trust(root)?;
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
        let head = self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
        if String::from_utf8_lossy(&head).trim() != oid {
            return Err(winc_i18n::t!("git-rebase-moved").to_owned());
        }
        let mut command = self.command(root);
        command.args(["commit", "--amend", "--only", "--allow-empty"]);
        command.args(["--cleanup=whitespace", "--file=-"]);
        self.run_commit(root, &mut command, message)
    }

    /// 按 `steps` 执行交互式变基，返回变基是否暂停（冲突以外的原因，如 [`RebaseAction::Edit`]）。
    ///
    /// `base` 为 `None` 时从根提交开始。未提交的更改由 `--autostash` 暂存并在结束后恢复。开启
    /// `rebase.updateRefs` 时，指向范围内提交的本地分支随之移动（见 [`rebase_todo`]）。
    ///
    /// # Errors
    ///
    /// 仓库未获信任、`base` 到 `HEAD` 的提交与 `steps` 不符（读取范围后分支有了变化）、出现冲突
    /// 或 `git` 运行失败时返回原因；出现冲突时变基停在冲突处。
    pub fn interactive_rebase(
        &self,
        root: &Path,
        base: Option<&str>,
        steps: &[RebaseStep],
    ) -> Result<bool, String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        // 待办列表里没有的提交会被丢弃：范围读出以后又有了提交时不变基。
        let mut command = self.command(root);
        let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
        command.args(["rev-list", &range]);
        let listed = self.run(&mut command, LOG_TIMEOUT, &cancel)?;
        let mut current: Vec<&str> = std::str::from_utf8(&listed)
            .unwrap_or_default()
            .lines()
            .collect();
        let mut planned: Vec<&str> = steps.iter().map(|step| step.oid.as_str()).collect();
        current.sort_unstable();
        planned.sort_unstable();
        if current != planned {
            return Err(winc_i18n::t!("git-rebase-moved").to_owned());
        }
        // `--git-path` 给出 `git` 看到的路径：写入时换算到本机，写进 shell 命令时原样使用。
        let path_of = |name: &str| -> Result<String, String> {
            let mut command = self.command(root);
            command.args(["rev-parse", "--git-path", name]);
            let out = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
            Ok(String::from_utf8_lossy(&out).trim().to_owned())
        };
        let todo_path = path_of("winc-rebase-todo")?;
        let local = crate::host::resolve(root, &todo_path);
        let branches = self.stacked_branches(root, &cancel)?;
        let todo = rebase_todo(steps, &branches, base.is_none());
        winc_backend::fs::write(&local, todo).map_err(|e| e.to_string())?;
        let editor = format!("cat '{}' >", todo_path.replace('\'', "'\\''"));
        let mut args = vec![
            "rebase",
            "--interactive",
            "--autostash",
            "--no-autosquash",
            "--no-rebase-merges",
        ];
        args.push(base.unwrap_or("--root"));
        let result = self.run_prepared(root, &args, Vec::new(), OPERATION_TIMEOUT, |command| {
            command.env("GIT_SEQUENCE_EDITOR", &editor);
        });
        let _ = winc_backend::fs::remove_file(&local);
        result?;
        self.rebase_stopped(root)
    }

    /// 返回开启 `rebase.updateRefs` 时随变基移动的本地分支：所指的提交号和引用名。
    ///
    /// 不含指向其他分支的符号引用，也不含在任一工作树中检出、正在变基或二分查找的分支。没有
    /// 开启或 `git` 早于 2.38（待办列表没有 `update-ref`）时为空。
    fn stacked_branches(
        &self,
        root: &Path,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>, String> {
        if !self.turned_on(root, "rebase.updateRefs", cancel)
            || self.version(root, cancel) < Some((2, 38))
        {
            return Ok(Vec::new());
        }
        let mut command = self.command(root);
        let format = "--format=%(objectname)%00%(refname)%00%(symref)%(worktreepath)";
        command.args(["for-each-ref", format, "refs/heads"]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        // 不是 UTF-8 的分支名无法写进待办列表，这些分支不移动。
        let mut branches: Vec<(String, String)> = (stdout.split(|byte| *byte == b'\n'))
            .filter_map(|line| {
                let mut fields = std::str::from_utf8(line).ok()?.splitn(3, '\0');
                let (oid, name) = (fields.next()?, fields.next()?);
                (fields.next()?.is_empty()).then(|| (oid.to_owned(), name.to_owned()))
            })
            .collect();
        // 变基期间工作树的 `HEAD` 不在分支上，正在变基和等着移动的分支记在它的变基状态里。
        let common = git_common_dir(root).unwrap_or_default();
        let linked = winc_backend::fs::read_dir(common.join("worktrees"));
        let linked = linked.into_iter().flatten().flatten().map(|dir| dir.path());
        for dir in linked.chain([common]) {
            for state in [
                "rebase-merge/head-name",
                "rebase-merge/update-refs",
                "rebase-apply/head-name",
            ] {
                if let Ok(names) = winc_backend::fs::read_to_string(dir.join(state)) {
                    branches.retain(|(_, branch)| names.lines().all(|name| name != branch));
                }
            }
            // 二分查找期间 `HEAD` 同样不在分支上，开始时的分支记为短名。
            if let Ok(start) = winc_backend::fs::read_to_string(dir.join("BISECT_START")) {
                branches.retain(|(_, branch)| {
                    branch.strip_prefix("refs/heads/") != Some(start.trim_end())
                });
            }
        }
        Ok(branches)
    }

    /// 仓库 `root` 是否把配置 `key` 设为真，没有设置、读取失败时为假。
    pub(super) fn turned_on(&self, root: &Path, key: &str, cancel: &Cancel) -> bool {
        let mut command = self.command(root);
        command.args(["config", "--type=bool", "--get", key]);
        self.run(&mut command, SHOW_TIMEOUT, cancel)
            .is_ok_and(|value| value.trim_ascii() == b"true")
    }

    /// 把目标提交 `oid` 之后的 `fixup!`、`squash!` 提交并入各自的目标（`git rebase
    /// --autosquash`），返回变基是否暂停；`base` 是 `oid` 的父提交，为 `None` 时从根提交开始。
    ///
    /// 待办列表和压缩后的说明都按 `git` 生成的使用，不打开编辑器。未提交的更改由 `--autostash`
    /// 暂存并在结束后恢复。
    ///
    /// # Errors
    ///
    /// 仓库未获信任、`oid` 已不在当前分支上（读取范围后分支被改写）、出现冲突或 `git` 运行失败时
    /// 返回原因；出现冲突时变基停在冲突处。
    pub fn autosquash(&self, root: &Path, oid: &str, base: Option<&str>) -> Result<bool, String> {
        self.require_trust(root)?;
        self.on_branch(root, oid)?;
        let args = [
            "rebase",
            "--interactive",
            "--autosquash",
            "--autostash",
            "--no-rebase-merges",
            base.unwrap_or("--root"),
        ];
        self.run_prepared(root, &args, Vec::new(), OPERATION_TIMEOUT, |command| {
            command
                .env("GIT_SEQUENCE_EDITOR", ":")
                .env("GIT_EDITOR", ":");
        })?;
        self.rebase_stopped(root)
    }

    /// 跳过变基停着的提交之前，从待办列表中去掉改写该提交信息的一步，否则会改写它的前一个提交。
    pub(super) fn drop_reword(&self, root: &Path) -> Result<(), String> {
        let Some(dir) = git_dir(root) else {
            return Ok(());
        };
        let path = dir.join("rebase-merge/git-rebase-todo");
        let todo = match winc_backend::fs::read(&path) {
            Ok(todo) => todo,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        match without_reword(&todo) {
            Some(rest) => winc_backend::fs::write(&path, rest).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// 变基是否停着（冲突以外的原因，如 [`RebaseAction::Edit`]）。
    fn rebase_stopped(&self, root: &Path) -> Result<bool, String> {
        let mut command = self.command(root);
        command.args(["rev-parse", "--git-path", "rebase-merge"]);
        let out = self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
        let state = String::from_utf8_lossy(&out).trim().to_owned();
        Ok(winc_backend::fs::exists(crate::host::resolve(root, &state)))
    }
}

#[cfg(test)]
mod tests;
