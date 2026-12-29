//! 暂存、提交和回滚。
//!
//! [`Git::unstage`]、[`Git::stage_content`] 改写暂存区，[`Git::commit`] 提交暂存区的内容，
//! [`Git::rollback`] 把文件恢复为 `HEAD` 中的版本，[`Git::discard_unstaged`] 把工作区恢复为暂存区
//! 中的版本，[`Git::update_submodules`] 把子模块工作区更新为暂存区记录的提交。路径过多时各命令
//! 分批运行（[`path_batches`]）。

use super::*;

/// 提交信息模板的大小上限（字节）。取自调参：远大于常见的模板，限制的是读入提交信息框的内容。
const TEMPLATE_LIMIT: u64 = 64 * 1024;

impl Git {
    /// 把已跟踪的 `paths` 在工作区中恢复为暂存区中的版本（`git restore --worktree`）。
    ///
    /// # Errors
    ///
    /// 某个文件占用了 `paths` 中路径的上级目录位置、且自身不在 `paths` 中时，以及 `git` 报错时返回
    /// 原因。
    pub fn discard_unstaged(&self, root: &Path, paths: &[PathBuf]) -> Result<(), String> {
        keep_files_in_the_way(root, paths)?;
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
        if paths.is_empty() {
            return Ok(());
        }
        let source = source.map(|rev| format!("--source={rev}"));
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command.arg("restore");
            if let Some(source) = &source {
                command.arg(source);
            }
            command.args(["--worktree", "--"]).args(batch);
            self.run(&mut command, OPERATION_TIMEOUT, &Cancel::default())?;
        }
        Ok(())
    }

    /// 回滚已跟踪的 `paths`：暂存区和工作区都恢复成 `HEAD` 里的内容（`git restore`）。
    ///
    /// `added` 是 `HEAD` 里没有、新加入版本管理的文件，只从暂存区移除，工作区里的文件由调用方处理。
    ///
    /// # Errors
    ///
    /// 某个文件占用了 `paths` 中路径的上级目录位置、且自身不在 `paths` 中时返回原因，此时不做任何
    /// 更改；`git` 报错时返回它的说明。
    pub fn rollback(
        &self,
        root: &Path,
        paths: &[PathBuf],
        added: &[PathBuf],
    ) -> Result<(), String> {
        self.require_trust(root)?;
        keep_files_in_the_way(root, paths)?;
        let cancel = Cancel::default();
        if !added.is_empty() {
            let sparse = self.sparse(root).then_some("--sparse");
            for batch in path_batches(root, added) {
                let mut command = self.command(root);
                command
                    .args(["rm", "--cached", "--quiet"])
                    .args(sparse)
                    .arg("--")
                    .args(batch);
                self.run(&mut command, OPERATION_TIMEOUT, &cancel)?;
            }
        }
        if !paths.is_empty() {
            for batch in path_batches(root, paths) {
                let mut command = self.command(root);
                let restore = ["restore", "--source=HEAD", "--staged", "--worktree", "--"];
                command.args(restore).args(batch);
                self.run(&mut command, OPERATION_TIMEOUT, &cancel)?;
            }
        }
        Ok(())
    }

    /// 将冲突文件 `paths` 整份采用 `side` 一侧的版本，并更新暂存区标记为已解决。
    ///
    /// - 目标一侧存在该文件时：检出该侧内容并暂存（`git checkout --ours/--theirs` + `git add`）。
    /// - 目标一侧为子模块（`160000`）时：将暂存区更新为该侧记录的提交并检出子模块工作区。
    /// - 目标一侧已删除或不存在该文件（如 `DU` 选当前、`UD` 选传入、`DD`）时：运行 `git rm -f`
    ///   删除工作区副本并解除未合并状态。
    /// - 已不在未合并索引阶段中的路径跳过，避免误改其他文件。
    ///
    /// # Errors
    ///
    /// 仓库不受信任或 `git` 报错时返回说明。
    pub fn resolve_conflicts(
        &self,
        root: &Path,
        paths: &[PathBuf],
        side: ConflictSide,
    ) -> Result<String, String> {
        self.require_trust(root)?;
        if paths.is_empty() {
            return Ok(String::new());
        }
        let target_stage = match side {
            ConflictSide::Ours => b"2",
            ConflictSide::Theirs => b"3",
        };
        let flag = match side {
            ConflictSide::Ours => "--ours",
            ConflictSide::Theirs => "--theirs",
        };
        let cancel = Cancel::default();
        let to_path = parse::path_in(root);
        let mut unmerged = HashSet::new();
        let mut present = HashSet::new();
        let mut submodules: HashMap<PathBuf, String> = HashMap::new();
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command
                .args(["ls-files", "--unmerged", "-z", "--"])
                .args(batch);
            let out = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
            for record in out.split(|&b| b == 0).filter(|r| !r.is_empty()) {
                let Some(tab) = record.iter().position(|&b| b == b'\t') else {
                    continue;
                };
                let mut parts = record[..tab].split(|&b| b == b' ');
                let (Some(mode), Some(oid), Some(stage)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                let abs = to_path(&record[tab + 1..]);
                unmerged.insert(abs.clone());
                if stage == target_stage {
                    if mode == b"160000" {
                        submodules.insert(abs, String::from_utf8_lossy(oid).into_owned());
                    } else {
                        present.insert(abs);
                    }
                }
            }
        }
        let mut checkout = Vec::new();
        let mut sub_updates = Vec::new();
        let mut remove = Vec::new();
        let mut seen = HashSet::new();
        for path in paths {
            if !unmerged.contains(path) || !seen.insert(path) {
                continue;
            }
            if present.contains(path) {
                checkout.push(path.clone());
            } else if submodules.contains_key(path) {
                sub_updates.push(path.clone());
            } else {
                remove.push(path.clone());
            }
        }
        if !checkout.is_empty() {
            for batch in path_batches(root, &checkout) {
                let mut args: Vec<OsString> = ["checkout", flag, "--"].map(OsString::from).into();
                args.extend(batch);
                self.operate(root, &args)?;
            }
            self.stage(root, &checkout)?;
        }
        if !sub_updates.is_empty() {
            for path in &sub_updates {
                if let Some(oid) = submodules.get(path) {
                    let rel = slash_path(root, path)?;
                    let info = joined_arg(&[
                        OsStr::new("160000,"),
                        OsStr::new(oid),
                        OsStr::new(","),
                        rel.as_os_str(),
                    ]);
                    let args: [OsString; 3] = ["update-index".into(), "--cacheinfo".into(), info];
                    self.operate(root, &args)?;
                }
            }
            self.update_submodules(root, &sub_updates)?;
        }
        if !remove.is_empty() {
            let sparse = self.sparse(root).then_some("--sparse");
            for batch in path_batches(root, &remove) {
                let mut args: Vec<OsString> = ["rm", "-f", "--quiet", "--ignore-unmatch"]
                    .map(OsString::from)
                    .into();
                if let Some(sparse) = sparse {
                    args.push(OsString::from(sparse));
                }
                args.push(OsString::from("--"));
                args.extend(batch);
                self.operate(root, &args)?;
            }
        }
        Ok(String::new())
    }

    /// 仓库 `root` 是否为稀疏检出，且 `git add`、`git rm` 要加 `--sparse` 才处理检出范围之外的文件
    /// （`git` 2.34 起）。没有稀疏检出的规则文件时不运行 `git`。
    pub(super) fn sparse(&self, root: &Path) -> bool {
        let cancel = Cancel::default();
        git_dir(root).is_some_and(|dir| winc_backend::fs::exists(dir.join("info/sparse-checkout")))
            && self.require_trust(root).is_ok()
            && self.turned_on(root, "core.sparseCheckout", &cancel)
            && self.version(root, &cancel) >= Some((2, 34))
    }

    /// 在稀疏检出的仓库中暂存 `paths`，含检出范围之外的文件，其余同 [`Git::stage`]。
    ///
    /// `git add --sparse` 找不到范围之外已删除的文件，磁盘上没有的文件由 `git update-index` 移出
    /// 暂存区。因稀疏检出而不在磁盘上的文件没有被删除（`git ls-files --deleted` 不列出），保持
    /// 暂存区中的内容。
    pub(super) fn stage_sparse(&self, root: &Path, paths: &[PathBuf]) -> Result<String, String> {
        let (mut gone, mut present) = (Vec::new(), Vec::new());
        let found = winc_backend::fs::symlink_metadata_many(paths);
        for (path, metadata) in paths.iter().cloned().zip(found) {
            if metadata.is_err_and(|e| winc_backend::fs::is_absent(&e)) {
                gone.push(path);
            } else {
                present.push(path);
            }
        }
        let mut said = String::new();
        if !gone.is_empty() {
            for batch in path_batches(root, &gone) {
                let mut command = self.command(root);
                command
                    .args(["ls-files", "--deleted", "-z", "--"])
                    .args(batch);
                let deleted = self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
                if !deleted.is_empty() {
                    let args = ["update-index", "--force-remove", "-z", "--stdin"];
                    said = self.operate_fed(root, &args, deleted)?;
                }
            }
        }
        if !present.is_empty() {
            for batch in path_batches(root, &present) {
                let mut args: Vec<OsString> = ["add", "--all", "--sparse", "--"]
                    .map(OsString::from)
                    .into();
                args.extend(batch);
                said = self.operate(root, &args)?;
            }
        }
        Ok(said)
    }

    /// 把已删除的文件 `paths` 移出暂存区。原来的路径上已是目录时，其中的文件不随之暂存。磁盘上又有
    /// 该文件时同 [`Git::stage`]。
    ///
    /// # Errors
    ///
    /// 路径不在仓库内，或同 [`Git::stage`]。
    pub fn stage_deletions(&self, root: &Path, paths: &[PathBuf]) -> Result<(), String> {
        let (mut gone, mut present) = (Vec::new(), Vec::new());
        let found = winc_backend::fs::symlink_metadata_many(paths);
        for (path, metadata) in paths.iter().zip(found) {
            let absent = match metadata {
                Ok(metadata) => metadata.is_dir(),
                Err(e) => winc_backend::fs::is_absent(&e),
            };
            if absent {
                gone.push(slash_path(root, path)?);
            } else {
                present.push(path.clone());
            }
        }
        if !present.is_empty() {
            self.stage(root, &present)?;
        }
        if !gone.is_empty() {
            let args = ["update-index", "--force-remove", "-z", "--stdin"];
            self.operate_fed(root, &args, nul_separated(&gone))?;
        }
        Ok(())
    }

    /// 把子模块 `paths` 的工作区更新为父仓库暂存区记录的 gitlink 提交
    /// （`git submodule update --checkout -- <路径>`）。
    ///
    /// 只改动子模块的工作区，不修改父仓库的暂存区；固定使用检出方式，不受
    /// `submodule.<name>.update` 配置影响。子模块中有会被覆盖的本地修改时 `git` 失败。
    ///
    /// # Errors
    ///
    /// 仓库不受信任、`git` 报错时返回它的说明。
    pub fn update_submodules(&self, root: &Path, paths: &[PathBuf]) -> Result<(), String> {
        self.require_trust(root)?;
        if paths.is_empty() {
            return Ok(());
        }
        let cancel = Cancel::default();
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            command
                .args(["submodule", "update", "--checkout", "--"])
                .args(batch);
            self.run(&mut command, OPERATION_TIMEOUT, &cancel)?;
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
        if paths.is_empty() {
            return Ok(());
        }
        let cancel = Cancel::default();
        let born = self.born(root, &cancel);
        let sparse = (!born && self.sparse(root)).then_some("--sparse");
        for batch in path_batches(root, paths) {
            let mut command = self.command(root);
            if born {
                command.args(["reset", "--quiet", "--"]);
            } else {
                // `--force`：暂存的内容与工作区不同（只暂存了一部分）时 `git rm` 默认拒绝。
                let args = ["rm", "--cached", "--force", "--quiet", "-r"];
                command
                    .args(args)
                    .args(sparse)
                    .args(["--ignore-unmatch", "--"]);
            }
            command.args(batch);
            self.run(&mut command, OPERATION_TIMEOUT, &cancel)?;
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
        let Ok(relative) = slash_path(root, path) else {
            return false;
        };
        let mut command = self.command(root);
        command.args(["--literal-pathspecs", "diff", "--quiet", "--no-ext-diff"]);
        command
            .arg("--ignore-submodules=dirty")
            .arg("--")
            .arg(relative);
        self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())
            .is_ok()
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
        self.stage_contents(root, [(path, content)])
    }

    /// 依次登记各个文件的内容（见 [`Git::stage_content`]），仓库的设置只读一次。
    ///
    /// # Errors
    ///
    /// 同 [`Git::stage_content`]。遇到失败即停止，已登记的保留。
    pub fn stage_contents<'a>(
        &self,
        root: &Path,
        files: impl IntoIterator<Item = (&'a Path, Vec<u8>)>,
    ) -> Result<(), String> {
        self.require_trust(root)?;
        let tracked = std::cell::OnceCell::new();
        (files.into_iter())
            .try_for_each(|(path, content)| self.stage_one(root, path, content, &tracked))
    }

    fn stage_one(
        &self,
        root: &Path,
        path: &Path,
        content: Vec<u8>,
        tracked: &std::cell::OnceCell<bool>,
    ) -> Result<(), String> {
        let cancel = Cancel::default();
        let relative = slash_path(root, path)?;
        let mut command = self.hash_object(root, &relative, &content, &cancel);
        command.stderr(Stdio::piped());
        let oid = match process::run(&mut command, content, STATUS_TIMEOUT, &cancel) {
            Ok(output) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).trim().to_owned()
            }
            Ok(output) => return Err(failure(&output.stderr)),
            Err(e) => return Err(describe(&e)),
        };
        let mode = self.file_mode(root, path, &relative, tracked, &cancel)?;
        let mut command = self.command(root);
        command
            .args(["update-index", "--add", "--cacheinfo"])
            .arg(joined_arg(&[
                OsStr::new(&format!("{mode},{oid},")),
                &relative,
            ]));
        self.run(&mut command, OPERATION_TIMEOUT, &cancel)?;
        Ok(())
    }

    /// 返回登记 `content` 的 `git hash-object` 命令，套用路径 `relative` 的过滤器。
    ///
    /// 暂存区中的文件已含 CRLF 时，`git add` 不做自动的换行符转换。`hash-object` 不查看暂存区，
    /// 总是转换成 LF，整个文件的每一行都会变化，因此这时关闭自动转换。属性写明要转换的
    /// （`text`、`eol`）照常转换，与 `git add` 相同。
    fn hash_object(
        &self,
        root: &Path,
        relative: &OsStr,
        content: &[u8],
        cancel: &Cancel,
    ) -> Command {
        let kept = memchr::memmem::find(content, b"\r\n")
            .and_then(|_| self.stored_crlf(root, relative, cancel));
        let mut command = self.command(root);
        match kept.as_deref() {
            Some("") => _ = command.args(["-c", "core.autocrlf=false"]),
            // 属性优先于 `core.autocrlf`，只能不用过滤器。
            Some(text)
                if text.starts_with("text=auto") && !self.has_filter(root, relative, cancel) =>
            {
                command.args(["hash-object", "-w", "--stdin", "--no-filters"]);
                return command;
            }
            _ => {}
        }
        command
            .args(["hash-object", "-w", "--stdin"])
            .arg(joined_arg(&[OsStr::new("--path="), relative]));
        command
    }

    /// 文件 `relative` 在暂存区中的内容含 CRLF 时返回它的换行符属性（例如 `text=auto`，没有时为
    /// 空），不含或不在暂存区中时返回 `None`。
    fn stored_crlf(&self, root: &Path, relative: &OsStr, cancel: &Cancel) -> Option<String> {
        let mut command = self.command(root);
        command
            .args(["--literal-pathspecs", "ls-files", "--eol", "--"])
            .arg(relative);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel).ok()?;
        // 每行为 `i/<暂存区> w/<工作区> attr/<属性><制表符><路径>`，各列以空格补齐。
        let line = String::from_utf8_lossy(&stdout);
        let (columns, _) = line.split_once('\t')?;
        let (index, attributes) = columns.split_once("attr/")?;
        (index.starts_with("i/crlf") || index.starts_with("i/mixed"))
            .then(|| attributes.trim().to_owned())
    }

    /// 文件 `relative` 是否有换行符以外的转换：过滤器、`$Id$` 展开或工作区编码。读取失败时为真。
    fn has_filter(&self, root: &Path, relative: &OsStr, cancel: &Cancel) -> bool {
        let mut command = self.command(root);
        command
            .args(["check-attr", "-z", "filter", "ident"])
            .args(["working-tree-encoding", "--"])
            .arg(relative);
        // 每个属性依次输出路径、属性名和值，各以 NUL 结尾。
        self.run(&mut command, SHOW_TIMEOUT, cancel)
            .map_or(true, |stdout| {
                (stdout.split(|b| *b == 0).skip(2).step_by(3))
                    .any(|value| !matches!(value, b"unspecified" | b"unset"))
            })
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

/// 确认仓库 `root` 中恢复 `paths` 不会删除清单以外的文件：某个上级目录位置上是文件或符号链接时，
/// `git restore` 直接删除它，包括被忽略的文件。按磁盘内容判断，不依赖 `git status` 的列表。
///
/// 逐项访问磁盘，应在后台线程调用。
fn keep_files_in_the_way(root: &Path, paths: &[PathBuf]) -> Result<(), String> {
    let restored: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let parents: HashSet<&Path> = (paths.iter())
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|at| *at != root && at.starts_with(root) && !restored.contains(at))
        .collect();
    let parents: Vec<&Path> = parents.into_iter().collect();
    let found = winc_backend::fs::symlink_metadata_many(&parents);
    let blocking = (parents.iter().zip(found))
        .filter(|(_, info)| info.as_ref().is_ok_and(|info| !info.is_dir()))
        .map(|(at, _)| *at)
        .min();
    match blocking {
        Some(at) => Err(winc_i18n::t!(
            "git-restore-occupied",
            name = crate::display_name(at)
        )),
        None => Ok(()),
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
