//! 创建仓库（初始化、克隆）和管理远程仓库。

use super::*;

/// 克隆的时长上限（秒）：大型仓库经普通网络下载可能需要数十分钟，超时只用于结束失去响应的进程。
const CLONE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// 读取插件仓库远端 `HEAD` 的时长上限（20 秒）：只交换引用列表，超时视为网络或服务失去响应。
const PLUGIN_HEAD_TIMEOUT: Duration = Duration::from_secs(20);

/// 读取插件仓库远端目录树的时长上限（60 秒）：只下载一个提交及其目录树，不下载文件内容。
const PLUGIN_TREES_TIMEOUT: Duration = Duration::from_secs(60);

/// 插件仓库一个提交的提交号，以及各插件目录的仓库相对路径与树对象号。
pub type PluginTrees = (String, Vec<(String, String)>);

/// 删除标签的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagTarget {
    /// 本地仓库。
    Local,
    /// 默认的远程仓库（[`Git::default_remote`]）。
    Remote,
}

/// 配置的一个远程仓库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// 名称。
    pub name: String,
    /// 获取地址。
    pub url: String,
}

/// 返回克隆 `url` 时默认的目录名：地址最后一段去掉 `.git`；无法得到合法目录名时返回 `None`。
///
/// 支持 `scheme://host/a/b.git`、`git@host:a/b.git` 和本地路径。
pub fn repository_dir_name(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches(['/', '\\']);
    let last = url.rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    valid_dir_name(name).then(|| name.to_owned())
}

/// 名称 `name` 能否用作新目录的名称：本机上恰好是一个普通的路径组成部分，不含路径分隔符，
/// 不以 `-` 开头（`git` 会把它当作选项）。
///
/// Windows 上另外排除文件名中不允许的字符（`<>:"|?*` 和控制字符）以及末尾的点和空格：
/// `C:foo` 是驱动器 `C:` 上的相对路径，拼接到其他目录后会指向该目录之外。
pub fn valid_dir_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    let single = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(part)), None) if part == name
    );
    let reserved = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*');
    let windows = cfg!(windows) && (name.contains(reserved) || name.ends_with(['.', ' ']));
    single && !windows && !name.contains(['/', '\\']) && !name.starts_with('-')
}

/// 克隆各阶段在总进度中所占的百分点，依次为接收对象、解析差异、检出文件（取自调参：接收对象
/// 即下载，占克隆的大部分时间）；更多的阶段计入最后一项。
const PHASE_SHARES: [u32; 3] = [80, 15, 5];

/// 克隆的总进度，由 `git clone --progress` 写到标准错误的内容算出。
///
/// 本机的各阶段（接收对象、解析差异、检出文件，文字随用户的语言）以回车改写同一行，行中带
/// 百分比；按阶段出现的先后和 `PHASE_SHARES` 合成总进度，只增不减。远端主机上的阶段
/// （`remote:` 开头，计数、压缩）不计入。
#[derive(Debug, Default)]
pub struct CloneProgress {
    /// 尚未结束的一段：回车、换行之前读到的字节，可能截在多字节字符的中间。
    partial: Vec<u8>,
    /// 已出现的阶段的名称（百分比之前的文字），按出现的先后。
    phases: Vec<String>,
    /// 总进度（0 到 100）；本机的阶段还没开始时为 `None`。
    percent: Option<u8>,
}

impl CloneProgress {
    /// 读入输出 `bytes`；总进度有变化时返回 `true`。
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        let before = self.percent;
        for &byte in bytes {
            if byte != b'\r' && byte != b'\n' {
                if self.partial.len() < 4096 {
                    self.partial.push(byte);
                }
                continue;
            }
            let part = String::from_utf8_lossy(&self.partial).into_owned();
            self.partial.clear();
            if let Some((phase, percent)) = phase_percent(&part) {
                self.advance(phase, percent);
            }
        }
        self.percent != before
    }

    /// 阶段 `phase` 进行到 `percent`：换算为总进度，不小于此前的总进度。
    fn advance(&mut self, phase: &str, percent: u32) {
        let index = match self.phases.iter().position(|p| p == phase) {
            Some(index) => index,
            None => {
                self.phases.push(phase.to_owned());
                self.phases.len() - 1
            }
        }
        .min(PHASE_SHARES.len() - 1);
        let done: u32 = PHASE_SHARES[..index].iter().sum();
        let total = done + PHASE_SHARES[index] * percent.min(100) / 100;
        let total = u8::try_from(total.min(100)).unwrap_or(100);
        self.percent = Some(self.percent.map_or(total, |p| p.max(total)));
    }

    /// 返回总进度（0 到 100）；本机的阶段还没开始时为 `None`。
    pub fn percent(&self) -> Option<u8> {
        self.percent
    }
}

/// 从进度的一段中取出阶段名称和百分比，如「Receiving objects:  45% (6012/13360)」得到
/// （「Receiving objects:」, 45）；远端主机上的阶段和不带百分比的内容返回 `None`。
fn phase_percent(part: &str) -> Option<(&str, u32)> {
    let part = part.trim();
    if part.starts_with("remote:") {
        return None;
    }
    let sign = part.find('%')?;
    let digits = part[..sign].trim_end_matches(|c: char| c.is_ascii_digit());
    let percent = part[digits.len()..sign].parse().ok()?;
    Some((digits.trim_end(), percent))
}

/// 同时保留全部远程名和有获取地址的条目。只配了推送地址的远程仍可用于发布。
fn parse_remotes(text: &str) -> (Vec<String>, Vec<Remote>) {
    let mut names = Vec::new();
    let mut remotes = Vec::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        if names.last().is_none_or(|last| last != name) {
            names.push(name.to_owned());
        }
        if let Some(url) = rest.strip_suffix(" (fetch)") {
            remotes.push(Remote {
                name: name.to_owned(),
                url: url.to_owned(),
            });
        }
    }
    (names, remotes)
}

/// 返回克隆插件仓库使用的命令行参数。
///
/// 只允许 `https` 协议，浅克隆默认分支，不拉取标签与子模块。
fn plugin_clone_args<'a>(url: &'a str, dir: &'a str) -> Vec<&'a str> {
    plugin_clone_args_with(url, dir, false)
}

fn plugin_clone_args_with<'a>(url: &'a str, dir: &'a str, allow_file: bool) -> Vec<&'a str> {
    let mut args = vec![
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "-c",
        "submodule.recurse=false",
    ];
    if allow_file {
        args.extend(["-c", "protocol.file.allow=always"]);
    }
    args.extend([
        "clone",
        "--progress",
        "--depth=1",
        "--single-branch",
        "--no-tags",
        "--no-recurse-submodules",
        "--",
        url,
        dir,
    ]);
    args
}

/// 返回只读取插件仓库目录树使用的命令行参数：浅克隆为裸仓库，不下载文件内容，协议限制与
/// [`plugin_clone_args`] 相同。
fn plugin_tree_args<'a>(url: &'a str, dir: &'a str, allow_file: bool) -> Vec<&'a str> {
    let mut args = plugin_clone_args_with(url, dir, allow_file);
    let end = args
        .iter()
        .position(|arg| *arg == "--")
        .unwrap_or(args.len());
    args.splice(end..end, ["--bare", "--filter=blob:none"]);
    args
}

/// 从 `git ls-tree -z` 的输出中取出各子目录的名称与树对象号。
fn parse_trees(stdout: &[u8]) -> Vec<(String, String)> {
    stdout
        .split(|&byte| byte == 0)
        .filter_map(|record| {
            let (info, name) = std::str::from_utf8(record).ok()?.split_once('\t')?;
            let mut fields = info.split(' ');
            let (kind, object) = (fields.nth(1)?, fields.next()?);
            (kind == "tree" && is_commit_hash(object)).then(|| (name.to_owned(), object.to_owned()))
        })
        .collect()
}

/// 返回读取插件仓库远端 `HEAD` 使用的命令行参数，协议限制与 [`plugin_clone_args`] 相同。
fn plugin_head_args(url: &str) -> [&str; 8] {
    [
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "ls-remote",
        "--",
        url,
        "HEAD",
    ]
}

/// 从 `git ls-remote <url> HEAD` 的输出中取出 `HEAD` 的完整提交号。
fn parse_remote_head(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (commit, name) = line.split_once('\t')?;
        (name.trim() == "HEAD" && matches!(commit.len(), 40 | 64) && is_commit_hash(commit))
            .then(|| commit.to_owned())
    })
}

/// 使 Git Credential Manager 需要登录时直接失败，不弹出登录窗口。已保存的凭据照常使用。
///
/// 发行版中的 `git` 可以把 Windows 的程序用作凭据助手，它只收到 `WSLENV` 中列出的变量。
pub(super) fn no_sign_in_window(command: &mut Command) {
    const NAME: &str = "GCM_INTERACTIVE";
    command.env(NAME, "never");
    let mut vars = command.get_envs();
    let list = vars.find_map(|(name, list)| list?.to_str().filter(|_| name == "WSLENV"));
    if let Some(list) = list {
        let list = match list {
            "" => NAME.to_owned(),
            _ => format!("{list}:{NAME}"),
        };
        command.env("WSLENV", list);
    }
}

impl Git {
    /// 在目录 `dir` 中初始化仓库，返回 `git` 的结论。
    ///
    /// 目录还不是仓库，没有需要信任的配置，因此不做信任检查。
    ///
    /// # Errors
    ///
    /// `git` 运行失败时返回原因。
    pub fn init(&self, dir: &Path) -> Result<String, String> {
        self.run_operation(dir, &["init"], OPERATION_TIMEOUT)
    }

    /// 在刚初始化的目录 `dir` 里生成一份 `.gitignore`；已经有这个文件时不动它。
    ///
    /// 内容按目录里的项目文件定（见 `starter_ignore`）。返回是否写了文件。
    pub fn write_starter_ignore(&self, dir: &Path) -> bool {
        let file = dir.join(".gitignore");
        let paths: Vec<_> = (std::iter::once(".gitignore").chain(IGNORE_MARKERS))
            .map(|name| dir.join(name))
            .collect();
        let found = winc_backend::fs::metadata_many(&paths);
        if found.first().is_some_and(Result::is_ok) {
            return false;
        }
        let present = (IGNORE_MARKERS.into_iter().zip(found.iter().skip(1)))
            .filter(|(_, metadata)| metadata.is_ok())
            .map(|(name, _)| name);
        let text = starter_ignore(&present.collect::<Vec<_>>());
        winc_backend::fs::create_new(&file, text.as_bytes()).is_ok()
    }

    /// 把 `url` 克隆到目录 `parent` 下的 `dir`（相对路径），返回 `git` 的结论。
    ///
    /// 新仓库的配置由 `git clone` 生成，不含远端内容，因此不做信任检查；`ext` 协议能运行任意命令，
    /// 不允许使用。总进度（0 到 100，见 [`CloneProgress`]）每有变化即交给 `progress`，在读取输出
    /// 的线程上调用；在远端主机上运行时没有进度。由 `cancel` 取消时终止 `git` 并删除已写入的
    /// 内容：目标目录原本不存在时整个删除，原本为空时清空，原本有内容时不动。
    ///
    /// # Errors
    ///
    /// 地址不可用、认证失败、目标目录不为空、已取消时返回原因。
    pub fn clone_repository(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        cancel: &Cancel,
        progress: impl Fn(u8) + Send + Sync + 'static,
    ) -> Result<String, String> {
        let args = [
            "-c",
            "protocol.ext.allow=never",
            // 克隆大仓库时顺带生成 commit-graph，后续 `git log --date-order` 与 `--contains` 提速数十倍。
            "-c",
            "fetch.writeCommitGraph=true",
            "clone",
            "--progress",
            "--",
            url,
            dir,
        ];
        self.run_clone(parent, dir, &args, cancel, |_| {}, progress)
    }

    /// 浅克隆本机插件仓库到 `parent` 下的 `dir`，返回克隆得到的 `HEAD` 完整提交号。
    ///
    /// 只在本机执行，只允许 `https` 协议，禁用终端交互提示与 LFS 过滤，不拉取标签与子模块。
    /// 由 `cancel` 取消时终止 `git` 并清理目标目录。
    ///
    /// # Errors
    ///
    /// 本机没有可用 `git`、协议不被允许、克隆失败、已取消或无法读取 `HEAD` 时返回原因。
    pub fn clone_plugin(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        cancel: &Cancel,
        progress: impl Fn(u8) + Send + Sync + 'static,
    ) -> Result<String, String> {
        self.clone_plugin_inner(parent, url, dir, false, cancel, progress)
    }

    /// 与 [`Git::clone_plugin`] 相同，但在测试中额外允许 `file` 协议。
    ///
    /// # Errors
    ///
    /// 与 [`Git::clone_plugin`] 相同。
    #[cfg(any(test, feature = "test-support"))]
    pub fn clone_plugin_allowing_file(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        cancel: &Cancel,
        progress: impl Fn(u8) + Send + Sync + 'static,
    ) -> Result<String, String> {
        self.clone_plugin_inner(parent, url, dir, true, cancel, progress)
    }

    fn clone_plugin_inner(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        allow_file: bool,
        cancel: &Cancel,
        progress: impl Fn(u8) + Send + Sync + 'static,
    ) -> Result<String, String> {
        if !self.local || !locate::runs_here(parent) {
            return Err(Unavailable::NotInstalled.to_string());
        }
        let args = if allow_file {
            plugin_clone_args_with(url, dir, true)
        } else {
            plugin_clone_args(url, dir)
        };
        let git = self.clone().for_plugin();
        git.run_clone(
            parent,
            dir,
            &args,
            cancel,
            |command| {
                command
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env("GIT_LFS_SKIP_SMUDGE", "1");
            },
            progress,
        )?;
        let target = parent.join(dir);
        match git.head_commit(&target, cancel) {
            Ok(commit) => Ok(commit),
            Err(error) => {
                let _ = winc_backend::fs::remove_all(&target);
                Err(error)
            }
        }
    }

    /// 读取插件仓库 `url` 远端默认分支（`HEAD`）的完整提交号，不克隆仓库。
    ///
    /// 以本机目录 `dir` 为工作目录运行，协议限制、凭据和终端提示的处理与
    /// [`Git::clone_plugin`] 相同，最长运行 20 秒。由 `cancel` 取消时终止 `git`。
    ///
    /// # Errors
    ///
    /// 本机没有可用 `git`、协议不被允许、连接或认证失败、超时、已取消或输出中没有 `HEAD`
    /// 时返回原因。
    pub fn plugin_remote_head(
        &self,
        dir: &Path,
        url: &str,
        cancel: &Cancel,
    ) -> Result<String, String> {
        if !self.local || !locate::runs_here(dir) {
            return Err(Unavailable::NotInstalled.to_string());
        }
        let git = self.clone().for_plugin();
        let mut command = git.command_with(dir, true);
        crate::proxy::apply(&mut command);
        no_sign_in_window(&mut command);
        command.args(plugin_head_args(url));
        let stdout = git.run(&mut command, PLUGIN_HEAD_TIMEOUT, cancel)?;
        parse_remote_head(&String::from_utf8_lossy(&stdout))
            .ok_or_else(|| winc_i18n::t!("git-remote-head-missing").to_owned())
    }

    /// 读取克隆的插件仓库 `repo` 中 `HEAD` 根目录及 `plugins/` 下各子目录的仓库相对路径
    /// 与树对象号，不递归读取插件内部的目录。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或已取消时返回原因。
    pub fn plugin_trees(
        &self,
        repo: &Path,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>, String> {
        let mut command = self.command(repo);
        command.args(["ls-tree", "-z", "HEAD", "--", ".", "plugins/"]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(parse_trees(&stdout))
    }

    /// 读取插件仓库 `url` 远端默认分支的提交号与插件目录的树对象号，路径范围同
    /// [`Git::plugin_trees`]。
    ///
    /// 在本机目录 `parent` 下把仓库浅克隆为裸仓库 `dir`，只下载提交和目录树，不下载文件内容，
    /// 最长运行 60 秒。协议限制、凭据和终端提示的处理与 [`Git::clone_plugin`] 相同，由 `cancel`
    /// 取消时终止 `git`。`dir` 由调用者删除。
    ///
    /// # Errors
    ///
    /// 本机没有可用 `git`、协议不被允许、连接或认证失败、超时、已取消或无法读取 `HEAD` 时
    /// 返回原因。
    pub fn plugin_remote_trees(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        cancel: &Cancel,
    ) -> Result<PluginTrees, String> {
        self.plugin_remote_trees_inner(parent, url, dir, false, cancel)
    }

    /// 与 [`Git::plugin_remote_trees`] 相同，但在测试中额外允许 `file` 协议。
    ///
    /// # Errors
    ///
    /// 与 [`Git::plugin_remote_trees`] 相同。
    #[cfg(any(test, feature = "test-support"))]
    pub fn plugin_remote_trees_allowing_file(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        cancel: &Cancel,
    ) -> Result<PluginTrees, String> {
        self.plugin_remote_trees_inner(parent, url, dir, true, cancel)
    }

    fn plugin_remote_trees_inner(
        &self,
        parent: &Path,
        url: &str,
        dir: &str,
        allow_file: bool,
        cancel: &Cancel,
    ) -> Result<PluginTrees, String> {
        if !self.local || !locate::runs_here(parent) {
            return Err(Unavailable::NotInstalled.to_string());
        }
        let git = self.clone().for_plugin();
        let args = plugin_tree_args(url, dir, allow_file);
        let control = Control {
            cancel: cancel.clone(),
            watch: None,
        };
        git.run_controlled(
            parent,
            &args,
            Vec::new(),
            PLUGIN_TREES_TIMEOUT,
            no_sign_in_window,
            control,
        )?;
        let repo = parent.join(dir);
        let commit = git.head_commit(&repo, cancel)?;
        Ok((commit, git.plugin_trees(&repo, cancel)?))
    }

    fn head_commit(&self, root: &Path, cancel: &Cancel) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        let commit = String::from_utf8_lossy(&stdout).trim().to_owned();
        if is_commit_hash(&commit) {
            Ok(commit)
        } else {
            Err(winc_i18n::t!("git-status-unreadable").to_owned())
        }
    }

    fn run_clone(
        &self,
        parent: &Path,
        dir: &str,
        args: &[&str],
        cancel: &Cancel,
        prepare: impl FnOnce(&mut Command),
        progress: impl Fn(u8) + Send + Sync + 'static,
    ) -> Result<String, String> {
        let target = parent.join(dir);
        let before =
            winc_backend::fs::read_dir(&target).map(|mut entries| entries.next().is_none());
        let absent = !winc_backend::fs::exists(&target);
        let state = Mutex::new(CloneProgress::default());
        let watch: process::Watch = Arc::new(move |bytes: &[u8]| {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.feed(bytes)
                && let Some(percent) = state.percent()
            {
                progress(percent);
            }
        });
        let control = Control {
            cancel: cancel.clone(),
            watch: Some(watch),
        };
        let result = self.run_controlled(parent, args, Vec::new(), CLONE_TIMEOUT, prepare, control);
        if result.is_err() && cancel.is_cancelled() && (absent || before.is_ok_and(|empty| empty)) {
            let _ = winc_backend::fs::remove_all(&target);
            if !absent {
                let _ = winc_backend::fs::create_dir(&target);
            }
        }
        result
    }

    /// 返回仓库 `root` 配置的远程仓库。
    ///
    /// # Errors
    ///
    /// `git` 运行失败或超时时返回原因。
    pub(super) fn remote_list(
        &self,
        root: &Path,
        cancel: &Cancel,
    ) -> Result<(Vec<String>, Vec<Remote>), String> {
        let mut command = self.command(root);
        command.args(["remote", "--verbose"]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(parse_remotes(&String::from_utf8_lossy(&stdout)))
    }

    /// 把标签 `name` 推送到默认的远程仓库，返回 `git` 的结论。
    ///
    /// 远程名来自仓库配置，可能以 `-` 开头，因此放在 `--end-of-options` 之后，不能被解析成选项。
    ///
    /// # Errors
    ///
    /// 没有配置远程仓库或 `git` 运行失败时返回原因。
    pub fn push_tag(&self, root: &Path, name: &str) -> Result<String, String> {
        let remote = self.default_remote(root)?;
        let spec = format!("refs/tags/{name}");
        self.operate(root, &["push", "--end-of-options", &remote, &spec])
    }

    /// 从默认的远程仓库删除标签 `name`，返回 `git` 的结论；远程名的处理同 [`Git::push_tag`]。
    ///
    /// # Errors
    ///
    /// 没有配置远程仓库或 `git` 运行失败时返回原因。
    pub fn delete_remote_tag(&self, root: &Path, name: &str) -> Result<String, String> {
        let remote = self.default_remote(root)?;
        let spec = format!("refs/tags/{name}");
        let args = ["push", "--delete", "--end-of-options", &remote, &spec];
        self.operate(root, &args)
    }

    /// 从远程仓库 `remote` 删除分支 `branch`（`git push --delete`）。
    ///
    /// `branch` 可以是短名（`feat`）或完整引用（`refs/heads/feat`）；短名会写成
    /// `refs/heads/…`，避免与同名标签歧义。远程上已经没有该分支时（报错含
    /// `remote ref does not exist`），改为 `git remote prune` 清掉本地过期的远程跟踪引用，
    /// 并返回 prune 的结论。
    ///
    /// # Errors
    ///
    /// `remote` 或 `branch` 以 `-` 开头、推送删除失败（且不是「远程引用已不存在」）或 prune
    /// 失败时返回 `git` 给出的原因。
    pub fn delete_remote_branch(
        &self,
        root: &Path,
        remote: &str,
        branch: &str,
    ) -> Result<String, String> {
        if remote.starts_with('-') || branch.starts_with('-') {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        let spec = if branch.starts_with("refs/") {
            branch.to_owned()
        } else {
            format!("refs/heads/{branch}")
        };
        let args = [
            "push",
            "--delete",
            "--end-of-options",
            remote,
            spec.as_str(),
        ];
        if let Err(refused) = self.require_trust(root) {
            output::record(root, &args, None, refused.as_bytes());
            return Err(refused);
        }
        // 要按报错认出「远程引用已不存在」，报错不能被翻译成用户的语言。
        let english = |command: &mut Command| {
            command.env("LC_ALL", "C");
        };
        match self.run_prepared(root, &args, Vec::new(), OPERATION_TIMEOUT, english) {
            Ok(summary) => Ok(summary),
            Err(e) if e.contains("remote ref does not exist") => {
                self.operate(root, &["remote", "prune", "--end-of-options", remote])
            }
            Err(e) => Err(e),
        }
    }

    /// 返回推送和删除标签使用的远程仓库：优先 `origin`，否则第一个。
    ///
    /// # Errors
    ///
    /// 没有配置远程仓库或 `git` 运行失败时返回原因。
    pub fn default_remote(&self, root: &Path) -> Result<String, String> {
        let remotes = self.remotes(root, &Cancel::default())?;
        let origin = remotes.iter().find(|r| *r == "origin").or(remotes.first());
        origin
            .cloned()
            .ok_or_else(|| winc_i18n::t!("git-no-remote").to_owned())
    }
}

mod blobs;
#[cfg(test)]
mod tests;

/// 用来判断项目类型的文件，见 `starter_ignore`。
const IGNORE_MARKERS: [&str; 7] = [
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "requirements.txt",
    "go.mod",
    "pom.xml",
    "build.gradle",
];

/// 返回新仓库的 `.gitignore` 的内容：系统生成的杂项文件，加上 `markers`（目录里存在的项目
/// 文件）对应的构建产物和依赖目录。
///
/// 只列各类项目里公认不入库的目录，不替用户决定其余的文件。
pub fn starter_ignore(markers: &[&str]) -> String {
    let has = |name: &str| markers.contains(&name);
    let mut lines = vec![".DS_Store", "Thumbs.db"];
    if has("Cargo.toml") {
        lines.push("/target/");
    }
    if has("package.json") {
        lines.push("node_modules/");
    }
    if has("pyproject.toml") || has("requirements.txt") {
        lines.extend(["__pycache__/", "*.pyc", ".venv/"]);
    }
    if has("pom.xml") {
        lines.push("target/");
    }
    if has("build.gradle") {
        lines.extend([".gradle/", "build/"]);
    }
    lines.dedup();
    let mut text = lines.join("\n");
    text.push('\n');
    text
}
