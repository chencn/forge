//! 一次读取多个文件版本在仓库中保存的内容：一个提交改动的全部文件，各自在父提交和该提交中的
//! 版本。
//!
//! 每个版本各启动一次 `git cat-file` 时，进程启动的开销远大于读取本身，在启动进程开销大的
//! 系统上（Windows、WSL 发行版中的仓库）尤其明显：一个改了几十个文件的提交要启动上百个进程。
//! 这里先用一个 `git cat-file --batch-check` 查出全部版本的大小，再用 `git cat-file --batch`
//! 分批读取内容，每批只启动一个进程。
//!
//! 读到的是仓库中保存的内容，不套用检出时的转换（换行、LFS 等过滤器），同 `git show`：
//! `--batch` 与 `--filters` 同用时，各版本说明行中的大小是转换前的，与其后转换过的内容对不上，
//! 无法按大小切分。两个版本都取自仓库时，两侧同样不转换，比较的结果不受影响；与工作区比较时
//! 仍用套用转换的 [`Git::content_at`]。

use super::*;

/// 一批读取的内容合计的上限（16 MiB，取自调参）：远小于一个进程输出的上限（64 MiB）；一批之内
/// 的版本全部读完才交回，上限越大，第一批到达得越晚。
const BATCH_BYTES: u64 = 16 << 20;

/// 批量读取到的一个文件版本（见 [`Git::contents_at`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VersionContent {
    /// 该版本里没有该文件。
    #[default]
    Absent,
    /// 大小（字节）超过限制，没有读取。
    TooLarge(u64),
    /// 仓库中保存的内容。
    Bytes(Vec<u8>),
}

/// 子模块在父仓库的 `HEAD`、暂存区和工作区中的提交号；对应版本中没有该子模块时为 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmoduleCommits {
    /// 父仓库 `HEAD` 记录的 gitlink 提交号。
    pub head: Option<String>,
    /// 父仓库暂存区记录的 gitlink 提交号。
    pub index: Option<String>,
    /// 子模块工作区当前检出的提交号；子模块未初始化、目录不存在或还没有提交时为 `None`。
    pub worktree: Option<String>,
}

/// 解析 `ls-tree -z` 或 `ls-files --stage -z` 的一条记录中的 gitlink 阶段与提交号。
///
/// 两种记录的字段顺序不同（`160000 commit <oid>\t路径` 与 `160000 <oid> <stage>\t路径`），
/// 只有模式为 `160000` 且对象号合法的记录才返回。
fn gitlink_record(record: &[u8]) -> Option<(Option<&[u8]>, String)> {
    let meta = record.split(|b| *b == b'\t').next()?;
    let mut fields = meta.split(|b| *b == b' ');
    if fields.next()? != b"160000" {
        return None;
    }
    let second = fields.next()?;
    let third = fields.next()?;
    let (oid, stage) = if second == b"commit" {
        (third, None)
    } else {
        (second, Some(third))
    };
    let oid = std::str::from_utf8(oid).ok()?;
    is_commit_hash(oid).then(|| (stage, oid.to_owned()))
}

impl Git {
    /// 读取子模块 `path` 在父仓库 `HEAD`、暂存区和工作区中的提交号（见 [`SubmoduleCommits`]）。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn submodule_commits(
        &self,
        root: &Path,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<SubmoduleCommits, String> {
        let relative = slash_path(root, path)?;
        let head = if self.born(root, cancel) {
            let args = ["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--"];
            self.gitlink(root, &args, &relative, cancel)?
        } else {
            None
        };
        let args = ["--literal-pathspecs", "ls-files", "--stage", "-z", "--"];
        let index = self.gitlink(root, &args, &relative, cancel)?;
        let worktree = self.submodule_head(path, cancel)?;
        Ok(SubmoduleCommits {
            head,
            index,
            worktree,
        })
    }

    /// 返回子模块 `path` 在版本 `rev` 中记录的提交号，该版本中没有这个子模块时为 `None`。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn submodule_at(
        &self,
        root: &Path,
        rev: &str,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<String>, String> {
        let args = ["--literal-pathspecs", "ls-tree", "-z", rev, "--"];
        self.gitlink(root, &args, &slash_path(root, path)?, cancel)
    }

    /// 列出树或暂存区中 `relative` 的 gitlink 提交号；不是子模块或不存在时为 `None`。
    fn gitlink(
        &self,
        root: &Path,
        args: &[&str],
        relative: &OsStr,
        cancel: &Cancel,
    ) -> Result<Option<String>, String> {
        let mut command = self.command(root);
        command.args(args).arg(relative);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        let mut fallback = None;
        for record in stdout
            .split(|b| *b == 0)
            .filter(|record| !record.is_empty())
        {
            if let Some((stage, oid)) = gitlink_record(record) {
                // 冲突时 `ls-files --stage` 依次输出阶段 1/2/3，优先取正常条目（0）或我方（2）。
                if matches!(stage, None | Some(b"0") | Some(b"2")) {
                    return Ok(Some(oid));
                }
                fallback.get_or_insert(oid);
            }
        }
        Ok(fallback)
    }

    /// 子模块工作区当前检出的提交号；没有子模块仓库（未初始化、空目录或目录不存在）或还没有
    /// 提交时为 `None`。
    fn submodule_head(&self, path: &Path, cancel: &Cancel) -> Result<Option<String>, String> {
        if git_dir(path).is_none() {
            return Ok(None);
        }
        let mut command = self.command(path);
        command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
        let output = process::run(&mut command, Vec::new(), SHOW_TIMEOUT, cancel)
            .map_err(|e| describe(&e))?;
        if !output.status.success() {
            return Ok(None);
        }
        let oid = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((!oid.is_empty()).then_some(oid))
    }

    /// 一次读取多个文件版本在仓库中保存的内容：`wanted` 的每一项是（版本，文件），结果按相同的
    /// 顺序；不套用检出时的转换（见模块说明）。
    ///
    /// 大于 `limit` 字节的版本不读取，记为 [`VersionContent::TooLarge`]。版本本身不存在时同样记为
    /// [`VersionContent::Absent`]，调用方传入的应是已知存在的版本。路径含换行符的文件无法按行
    /// 交给 `git`，逐个读取。读取时间与启动的进程数和内容的总量成正比，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// `git` 运行失败（对象损坏……）、超时或被取消时返回原因。
    pub fn contents_at(
        &self,
        root: &Path,
        wanted: &[(&str, &Path)],
        limit: u64,
        cancel: &Cancel,
    ) -> Result<Vec<VersionContent>, String> {
        let mut found: Vec<Option<VersionContent>> = vec![None; wanted.len()];
        let mut lines: Vec<(usize, Vec<u8>)> = Vec::new();
        for (i, &(rev, path)) in wanted.iter().enumerate() {
            let relative = slash_path(root, path)?;
            let spec = spec_bytes(&joined_arg(&[OsStr::new(rev), OsStr::new(":"), &relative]));
            if spec.contains(&b'\n') || spec.contains(&b'\r') {
                found[i] = Some(self.stored_content(root, spec, limit, cancel)?);
            } else {
                lines.push((i, spec));
            }
        }
        if lines.is_empty() {
            return Ok(found.into_iter().map(Option::unwrap_or_default).collect());
        }

        let input = |items: &[&(usize, Vec<u8>)]| {
            let mut bytes = Vec::new();
            for (_, spec) in items {
                bytes.extend_from_slice(spec);
                bytes.push(b'\n');
            }
            bytes
        };
        let all: Vec<&(usize, Vec<u8>)> = lines.iter().collect();
        let checked = self.cat_file(root, &["--batch-check"], input(&all), SHOW_TIMEOUT, cancel)?;
        let sizes = parse_batch_check(&checked, lines.len())?;

        // 按大小分批：每批读取的内容合计不超过 `BATCH_BYTES`，至少一个。
        let mut batches: Vec<Vec<&(usize, Vec<u8>)>> = Vec::new();
        let mut total = 0;
        for (line, size) in lines.iter().zip(sizes) {
            match size {
                None => found[line.0] = Some(VersionContent::Absent),
                Some(size) if size > limit => found[line.0] = Some(VersionContent::TooLarge(size)),
                Some(size) => {
                    if batches.is_empty() || total + size > BATCH_BYTES {
                        batches.push(Vec::new());
                        total = 0;
                    }
                    total += size;
                    if let Some(batch) = batches.last_mut() {
                        batch.push(line);
                    }
                }
            }
        }
        for batch in batches {
            let out = self.cat_file(root, &["--batch"], input(&batch), SHOW_TIMEOUT, cancel)?;
            for (line, content) in batch.iter().zip(parse_batch(&out, batch.len())?) {
                found[line.0] = Some(content);
            }
        }
        Ok(found.into_iter().map(Option::unwrap_or_default).collect())
    }

    /// 读取版本 `spec`（`版本:路径`，路径含换行符）在仓库中保存的内容：按参数逐个读取，规则同
    /// [`Git::contents_at`]。
    fn stored_content(
        &self,
        root: &Path,
        spec: Vec<u8>,
        limit: u64,
        cancel: &Cancel,
    ) -> Result<VersionContent, String> {
        #[cfg(unix)]
        let spec: OsString = std::os::unix::ffi::OsStringExt::from_vec(spec);
        #[cfg(not(unix))]
        let spec = OsString::from(String::from_utf8_lossy(&spec).into_owned());
        let run = |args: &[&str]| {
            let mut command = self.command(root);
            command
                .arg("cat-file")
                .args(args)
                .arg("--end-of-options")
                .arg(&spec);
            command.env("LC_ALL", "C").stderr(Stdio::piped());
            match process::run(&mut command, Vec::new(), SHOW_TIMEOUT, cancel) {
                Ok(output) if output.status.success() => Ok(Some(output.stdout)),
                // 以 128 退出：该版本里没有该文件。
                Ok(output) if output.status.code() == Some(128) => Ok(None),
                Ok(output) => Err(failure(&output.stderr)),
                Err(e) => Err(describe(&e)),
            }
        };
        let Some(size) = run(&["-s"])? else {
            return Ok(VersionContent::Absent);
        };
        let size: u64 = (String::from_utf8_lossy(&size).trim().parse())
            .map_err(|_| winc_i18n::t!("git-run-failed").to_owned())?;
        if size > limit {
            return Ok(VersionContent::TooLarge(size));
        }
        Ok(run(&["blob"])?.map_or(VersionContent::Absent, VersionContent::Bytes))
    }

    /// 运行 `git cat-file args`，标准输入为 `input`，返回标准输出。
    fn cat_file(
        &self,
        root: &Path,
        args: &[&str],
        input: Vec<u8>,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Vec<u8>, String> {
        let mut command = self.command(root);
        command
            .arg("cat-file")
            .args(args)
            // `missing` 等结果按英文识别，报错不能被翻译成用户的语言。
            .env("LC_ALL", "C")
            .stderr(Stdio::piped());
        match process::run(&mut command, input, timeout, cancel) {
            Ok(output) if output.status.success() => Ok(output.stdout),
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }
}

/// 把交给 `git` 的版本名 `spec` 转为字节；Windows 上不是有效 UTF-8 的部分按有损转换（同
/// `nul_separated`）。
fn spec_bytes(spec: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(spec).to_vec();
    #[cfg(not(unix))]
    spec.to_string_lossy().as_bytes().to_vec()
}

/// 解析 `git cat-file --batch-check` 对 `count` 个版本的输出：每行一个版本，依次为
/// 「对象 类型 大小」，或者以 ` missing`、` ambiguous` 结尾。返回各版本的大小；没有该文件、
/// 不是文件内容（目录、子模块）时为 `None`。
pub(super) fn parse_batch_check(output: &[u8], count: usize) -> Result<Vec<Option<u64>>, String> {
    let text = String::from_utf8_lossy(output);
    let sizes: Vec<Option<u64>> = (text.lines())
        .take(count)
        .map(|line| {
            let mut fields = line.rsplitn(3, ' ');
            let (size, kind) = (fields.next()?, fields.next()?);
            (kind == "blob").then(|| size.parse().ok()).flatten()
        })
        .collect();
    if sizes.len() == count {
        Ok(sizes)
    } else {
        Err(winc_i18n::t!("git-run-failed").to_owned())
    }
}

/// 解析 `git cat-file --batch` 对 `count` 个版本的输出：每个版本依次是一行「对象 类型 大小」、
/// 该大小的内容和一个换行符；没有该文件时只有一行，以 ` missing`、` ambiguous` 结尾。
pub(super) fn parse_batch(output: &[u8], count: usize) -> Result<Vec<VersionContent>, String> {
    let broken = || winc_i18n::t!("git-run-failed").to_owned();
    let mut rest = output;
    let mut contents = Vec::with_capacity(count);
    for _ in 0..count {
        let end = memchr::memchr(b'\n', rest).ok_or_else(broken)?;
        let header = String::from_utf8_lossy(&rest[..end]);
        rest = &rest[end + 1..];
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            contents.push(VersionContent::Absent);
            continue;
        }
        let size: usize = (header.rsplit(' ').next())
            .and_then(|size| size.parse().ok())
            .ok_or_else(broken)?;
        let body = rest.get(..size).ok_or_else(broken)?;
        contents.push(VersionContent::Bytes(body.to_vec()));
        rest = rest.get(size + 1..).ok_or_else(broken)?;
    }
    Ok(contents)
}
