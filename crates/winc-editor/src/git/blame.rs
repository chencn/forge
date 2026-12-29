//! 逐行追溯及其历史差异，以提交时的文件名和行号定位。

use super::*;

/// 逐行追溯的来源：仓库 `root` 里的文件 `path`，以及版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameSource {
    /// 仓库的根目录。
    pub root: PathBuf,
    /// 文件的路径（在该版本中的路径，改名前后可能不同）。
    pub path: PathBuf,
    /// 追溯的版本。
    pub version: BlameVersion,
}

/// 提交直接交给 Git，工作区文字则要还原成文件字节供 Git 逐行比较。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlameVersion {
    /// 指定的提交号。
    Commit(String),
    /// 工作区内容（含未保存的修改）的编码。
    Worktree(crate::Encoding),
}

impl BlameSource {
    /// 追溯指定提交中的文件，路径取该提交中的写法。
    pub fn commit(root: &Path, path: &Path, rev: &str) -> Self {
        Self {
            root: root.to_owned(),
            path: path.to_owned(),
            version: BlameVersion::Commit(rev.to_owned()),
        }
    }

    /// 追溯工作区文件，保留快照对应的编码。
    pub fn worktree(root: &Path, path: &Path, encoding: crate::Encoding) -> Self {
        Self {
            root: root.to_owned(),
            path: path.to_owned(),
            version: BlameVersion::Worktree(encoding),
        }
    }

    /// 按指定提交或工作区快照追溯。只有工作区内容需要按文件编码转回字节。
    ///
    /// # Errors
    ///
    /// 文本无法编码或 Git 运行失败时返回原因。
    pub fn blame(
        &self,
        git: &Git,
        text: &ropey::Rope,
        origin: Option<&crate::encoding::EscapeOrigin>,
        cancel: &Cancel,
    ) -> Result<Blame, String> {
        let encoding = match &self.version {
            BlameVersion::Commit(rev) => {
                return git.blame_revision(&self.root, &self.path, rev, cancel);
            }
            BlameVersion::Worktree(encoding) => *encoding,
        };
        let text = text.to_string();
        let bytes = match encoding {
            crate::Encoding::Utf8 => text.into_bytes(),
            _ => crate::encoding::encode_with(&text, encoding, origin)
                .map_err(|c| crate::document::disk::unencodable(c, encoding).to_string())?,
        };
        git.blame(&self.root, &self.path, bytes, cancel)
    }
}

/// 逐行追溯（`git blame`）的结果：每一行最后一次由哪次提交改动。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blame {
    /// 出现过的提交，按第一次出现的顺序。
    pub commits: Vec<BlameCommit>,
    /// 每一行（从 0 起）是 `commits` 里的第几个。
    pub lines: Vec<u32>,
    /// 每行在历史文件中的位置，与 lines 对齐。
    pub origins: Vec<BlameOrigin>,
    /// 追溯涉及的历史文件，供 origins 索引。
    pub files: Vec<BlameFile>,
}

impl Blame {
    /// 返回该行在提交内的文件及行号（从 1 起）。
    pub fn origin(&self, line: usize) -> Option<(&BlameFile, u32)> {
        let at = self.origins.get(line)?;
        if at.line == 0 {
            return None;
        }
        Some((self.files.get(at.file as usize)?, at.line))
    }
}

/// 一行在提交内的位置，line 为 0 表示没有可用的历史位置。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlameOrigin {
    /// 历史文件在 `Blame::files` 中的索引。
    pub file: u32,
    /// 提交时的行号（从 1 起）。
    pub line: u32,
}

/// 逐行追溯使用的历史文件，路径均相对于仓库根目录。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlameFile {
    /// 该行最后修改时的路径。
    pub path: PathBuf,
    /// Git 找到的前一个版本及其路径。
    pub previous: Option<(String, PathBuf)>,
}

impl BlameFile {
    /// 返回仓库 `root` 中的历史路径 `relative` 对应的绝对路径。
    ///
    /// Windows 上远端的名字要转义后才能成为虚拟路径的分段（见 [`winc_backend::join`]）。
    pub fn path_in(root: &Path, relative: &Path) -> PathBuf {
        if cfg!(windows) && winc_backend::is_remote(root) {
            let relative = relative.to_string_lossy().replace('\\', "/");
            return winc_backend::join(root, &relative);
        }
        root.join(relative)
    }
}

/// 逐行追溯里的一次提交。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlameCommit {
    /// 完整的提交号；尚未提交的行全是 0。
    pub oid: String,
    /// 作者的名字。
    pub author: String,
    /// 作者写下这次提交的时间（Unix 秒）。
    pub time: i64,
    /// 作者所在时区与 UTC 的差（秒），东八区是 28800。
    pub offset: i64,
    /// 说明的第一行。
    pub summary: String,
    /// 这些行还没有提交（在当前工作区里改过、尚未提交的行）。
    pub uncommitted: bool,
}

/// 单份悬停差异缓存的字节上限。
const MAX_PATCH: usize = 512 * 1024;
/// 一次最多显示的差异行数。
const PREVIEW_LINES: usize = 8;

/// 一个历史文件的统一差异。
pub struct BlamePatch(String);

/// 有行数限制的差异块预览。
pub struct BlamePreview<'a> {
    /// 带统一差异标记的行。
    pub lines: Vec<&'a str>,
    /// 块内还有未显示的行。
    pub truncated: bool,
    /// 块内包含被替换的旧行。
    pub modified: bool,
}

impl BlamePatch {
    /// 返回包含提交时第 line 行（从 1 起）的差异块，只保留该行附近的内容。
    pub fn preview(&self, line: u32) -> Option<BlamePreview<'_>> {
        let mut patch = self.0.split('\n').peekable();
        while let Some(header) = patch.next() {
            let Some(range) = header
                .strip_prefix("@@ ")
                .and_then(|h| h.split_whitespace().nth(1))
            else {
                continue;
            };
            let Some(range) = range.strip_prefix('+') else {
                continue;
            };
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            let (Ok(start), Ok(count)) = (start.parse::<u32>(), count.parse::<u32>()) else {
                continue;
            };
            if !(start..start.saturating_add(count)).contains(&line) {
                continue;
            }
            let mut before = std::collections::VecDeque::with_capacity(PREVIEW_LINES);
            let mut after = Vec::with_capacity(PREVIEW_LINES);
            let (mut new_line, mut total, mut modified, mut found) = (start, 0, false, false);
            for raw in patch.by_ref() {
                let text = raw.strip_suffix('\r').unwrap_or(raw);
                match text.as_bytes().first() {
                    Some(b'\\') => continue,
                    Some(b' ' | b'+' | b'-') => {}
                    _ => break,
                }
                let removed = text.starts_with('-');
                modified |= removed;
                total += 1;
                if !found && !removed && new_line == line {
                    found = true;
                }
                if found {
                    if after.len() < PREVIEW_LINES {
                        after.push(text);
                    }
                } else {
                    if before.len() == PREVIEW_LINES - 1 {
                        before.pop_front();
                    }
                    before.push_back(text);
                }
                new_line += u32::from(!removed);
            }
            if !found {
                return None;
            }
            let keep_after = after
                .len()
                .min(PREVIEW_LINES - before.len().min(PREVIEW_LINES / 2));
            let keep_before = before.len().min(PREVIEW_LINES - keep_after);
            let lines = before
                .into_iter()
                .rev()
                .take(keep_before)
                .collect::<Vec<_>>();
            let lines = lines
                .into_iter()
                .rev()
                .chain(after.into_iter().take(keep_after))
                .collect();
            return Some(BlamePreview {
                lines,
                truncated: total > PREVIEW_LINES,
                modified,
            });
        }
        None
    }
}

impl Git {
    /// 读取逐行追溯指向的历史文件差异。比较改名前后的两个文件版本，根提交直接读取提交差异。
    ///
    /// # Errors
    ///
    /// Git 无法读取该版本、超时或被取消时返回说明。
    pub fn blame_patch(
        &self,
        root: &Path,
        oid: &str,
        file: &BlameFile,
        cancel: &Cancel,
    ) -> Result<Option<BlamePatch>, String> {
        let mut command = self.command(root);
        let path = slash_path(root, &BlameFile::path_in(root, &file.path))?;
        let options = [
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--word-diff=none",
            "--no-relative",
            "--ignore-submodules=all",
            "--unified=2",
            "--inter-hunk-context=0",
            "--output-indicator-new=+",
            "--output-indicator-old=-",
            "--output-indicator-context= ",
        ];
        if let Some((parent, from)) = &file.previous {
            let from = slash_path(root, &BlameFile::path_in(root, from))?;
            command
                .args(["diff"])
                .args(options)
                .arg("--end-of-options")
                .arg(joined_arg(&[OsStr::new(parent), OsStr::new(":"), &from]))
                .arg(joined_arg(&[OsStr::new(oid), OsStr::new(":"), &path]))
                .arg("--");
        } else {
            command
                .args([
                    "--literal-pathspecs",
                    "show",
                    "--format=",
                    "--root",
                    "--first-parent",
                    "-m",
                ])
                .args(options)
                .args(["--end-of-options", oid, "--"])
                .arg(path);
        }
        let bytes = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        Ok((bytes.len() <= MAX_PATCH)
            .then(|| BlamePatch(String::from_utf8_lossy(&bytes).into_owned())))
    }
}
