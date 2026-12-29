//! 从只含目录树的插件仓库中按对象号读取文件：列出对象号、一次下载全部新对象、限量读出内容。

use super::*;

/// 一次读取允许下载的时长上限（20 秒），与读取远端 `HEAD` 相同。
const BLOBS_TIMEOUT: Duration = PLUGIN_HEAD_TIMEOUT;

/// `git cat-file --batch` 每个对象的头部行（对象号、类型与大小）至多占用的字节数。
const BATCH_HEADER: usize = 128;

/// 返回从只含目录树的插件仓库下载对象使用的命令行参数，协议限制与 [`plugin_clone_args`] 相同。
///
/// 对象号由标准输入给出。不协商已有对象，不写 `FETCH_HEAD`，不拉取标签与子模块。
fn plugin_fetch_args(allow_file: bool) -> Vec<&'static str> {
    let mut args = vec![
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "-c",
        "submodule.recurse=false",
        "-c",
        "fetch.negotiationAlgorithm=noop",
    ];
    if allow_file {
        args.extend(["-c", "protocol.file.allow=always"]);
    }
    args.extend([
        "fetch",
        "--no-tags",
        "--no-write-fetch-head",
        "--recurse-submodules=no",
        "--filter=blob:none",
        "--stdin",
        "origin",
    ]);
    args
}

/// 从 `git ls-tree -z` 的输出中取出文件的路径与对象号。
fn parse_blobs(stdout: &[u8]) -> Vec<(String, String)> {
    stdout
        .split(|&byte| byte == 0)
        .filter_map(|record| {
            let record = std::str::from_utf8(record).ok()?;
            let (info, path) = record.split_once('\t')?;
            let mut parts = info.split(' ');
            let (_, kind, oid) = (parts.next()?, parts.next()?, parts.next()?);
            (kind == "blob" && is_commit_hash(oid)).then(|| (path.to_owned(), oid.to_owned()))
        })
        .collect()
}

/// 从 `git cat-file --batch-check` 的输出中取出存在的对象号与大小。
fn parse_sizes(stdout: &[u8]) -> Vec<(String, usize)> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split(' ');
            let (oid, kind, size) = (parts.next()?, parts.next()?, parts.next()?);
            (kind == "blob").then(|| Some((oid.to_owned(), size.parse().ok()?)))?
        })
        .collect()
}

/// 从 `git cat-file --batch` 的输出中按顺序取出各对象号与内容。
fn parse_contents(mut stdout: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    while let Some(end) = stdout.iter().position(|&byte| byte == b'\n') {
        let header = String::from_utf8_lossy(&stdout[..end]).into_owned();
        let mut parts = header.split(' ');
        let (Some(oid), Some("blob"), Some(size)) = (parts.next(), parts.next(), parts.next())
        else {
            break;
        };
        let Some(content) =
            (size.parse::<usize>().ok()).and_then(|size| stdout.get(end + 1..end + 1 + size))
        else {
            break;
        };
        out.push((oid.to_owned(), content.to_vec()));
        stdout = stdout.get(end + 2 + content.len()..).unwrap_or_default();
    }
    out
}

impl Git {
    /// 读取裸仓库 `repo` 中 `HEAD` 的文件 `paths`（相对仓库根目录）的对象号，返回存在的文件的
    /// 路径与对象号。只读取目录树，不下载文件内容。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或已取消时返回原因。
    pub fn plugin_blobs(
        &self,
        repo: &Path,
        paths: &[String],
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>, String> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut command = self.command(repo);
        command.args(["ls-tree", "-z", "HEAD", "--"]).args(paths);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(parse_blobs(&stdout))
    }

    /// 从远端一次下载 [`Git::plugin_remote_trees`] 克隆的裸仓库 `repo` 中的对象 `blobs`，返回
    /// 不超过 `limit` 字节的对象的对象号与内容。超过的对象只下载，不读入内存。
    ///
    /// 协议限制、凭据和终端提示的处理与 [`Git::clone_plugin`] 相同，下载最长运行 20 秒。由
    /// `cancel` 取消时终止 `git`。
    ///
    /// # Errors
    ///
    /// 本机没有可用 `git`、无法下载、超时或已取消时返回原因。
    pub fn plugin_remote_blobs(
        &self,
        repo: &Path,
        blobs: &[String],
        limit: usize,
        cancel: &Cancel,
    ) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.plugin_remote_blobs_inner(repo, blobs, limit, false, cancel)
    }

    pub(super) fn plugin_remote_blobs_inner(
        &self,
        repo: &Path,
        blobs: &[String],
        limit: usize,
        allow_file: bool,
        cancel: &Cancel,
    ) -> Result<Vec<(String, Vec<u8>)>, String> {
        if !self.local || !locate::runs_here(repo) {
            return Err(Unavailable::NotInstalled.to_string());
        }
        if blobs.is_empty() {
            return Ok(Vec::new());
        }
        let git = self.clone().for_plugin();
        let input = |oids: &[&String]| {
            let mut text = oids
                .iter()
                .map(|oid| oid.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            text.push('\n');
            text.into_bytes()
        };
        let all: Vec<&String> = blobs.iter().collect();
        let mut command = git.command_with(repo, true);
        crate::proxy::apply(&mut command);
        no_sign_in_window(&mut command);
        command.args(plugin_fetch_args(allow_file));
        git.run_input(&mut command, input(&all), usize::MAX, cancel)?;

        // 已下载的对象在本地读取，仍缺少的对象不再从远端补取。
        let local = |command: &mut Command| {
            command.env("GIT_NO_LAZY_FETCH", "1");
        };
        let mut command = git.command(repo);
        local(&mut command);
        command.args(["cat-file", "--batch-check"]);
        let sizes = parse_sizes(&git.run_input(&mut command, input(&all), usize::MAX, cancel)?);
        let small: Vec<&String> = (sizes.iter())
            .filter(|(_, size)| *size <= limit)
            .map(|(oid, _)| oid)
            .collect();
        if small.is_empty() {
            return Ok(Vec::new());
        }
        let total = (sizes.iter())
            .filter(|(_, size)| *size <= limit)
            .map(|(_, size)| size + BATCH_HEADER)
            .sum();
        let mut command = git.command(repo);
        local(&mut command);
        command.args(["cat-file", "--batch"]);
        Ok(parse_contents(&git.run_input(
            &mut command,
            input(&small),
            total,
            cancel,
        )?))
    }

    /// 运行 `command`，标准输入为 `input`，标准输出最多收集 `stdout_limit` 字节，最长运行
    /// 20 秒。
    fn run_input(
        &self,
        command: &mut Command,
        input: Vec<u8>,
        stdout_limit: usize,
        cancel: &Cancel,
    ) -> Result<Vec<u8>, String> {
        command.stderr(Stdio::piped());
        let limit = stdout_limit.min(process::MAX_OUTPUT);
        match process::run_limited(command, input, BLOBS_TIMEOUT, cancel, limit) {
            Ok(output) if output.status.success() => Ok(output.stdout),
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }
}
