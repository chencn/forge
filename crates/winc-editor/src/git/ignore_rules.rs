//! 把忽略规则写入仓库的 `.gitignore` 或本机的 `info/exclude`。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use winc_backend::fs::{self, SaveOptions};
use winc_i18n::t;

use super::pathspec::relative_all;
use super::{Cancel, Git, STATUS_TIMEOUT, git_common_dir};

/// 写入忽略规则的文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IgnoreFile {
    /// 仓库根目录的 `.gitignore`：随仓库提交，对所有克隆生效。
    Gitignore,
    /// 仓库共用 `git` 目录中的 `info/exclude`：不提交，只在本机生效；附属工作树共用同一份。
    Exclude,
}

impl IgnoreFile {
    /// 返回仓库 `root` 中该文件的路径；`Exclude` 找不到仓库的 `git` 目录时返回 `None`。
    ///
    /// 读取 `.git` 文件以定位附属工作树共用的目录，应在后台线程调用。
    pub fn path(self, root: &Path) -> Option<PathBuf> {
        match self {
            IgnoreFile::Gitignore => Some(root.join(".gitignore")),
            IgnoreFile::Exclude => {
                let common = git_common_dir(root).filter(|dir| fs::is_dir(dir))?;
                Some(common.join("info").join("exclude"))
            }
        }
    }
}

/// 把一行忽略规则 `rule` 加入仓库 `root` 的忽略文件 `file`；已有相同的一行时不写入。
///
/// 原有内容逐字节保留，新行沿用文件中的换行方式；文件不存在时新建。`rule` 必须是非空的单行。
/// 内容经临时文件替换原文件，写入失败时原文件不变。读写磁盘，应在后台线程调用。
///
/// # Errors
///
/// 找不到仓库的 `git` 目录，或读写文件失败时返回原因。
pub fn add_ignore_rule(root: &Path, file: IgnoreFile, rule: &str) -> Result<(), String> {
    debug_assert!(!rule.is_empty() && !rule.contains(['\r', '\n']), "{rule:?}");
    let Some(path) = file.path(root) else {
        return Err(t!("git-not-a-repository").to_owned());
    };
    let content = match fs::read(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    let Some(content) = with_rule(content, rule.as_bytes()) else {
        return Ok(());
    };
    fs::save(&path, &SaveOptions::default(), |out| {
        out.write_all(&content)
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// 返回在 `content` 末尾加上一行 `rule` 后的内容；已有相同的一行时返回 `None`。
///
/// 文件中有 CRLF 时新行以 CRLF 结尾，否则以 LF 结尾；最后一行没有换行符时先补上。
fn with_rule(mut content: Vec<u8>, rule: &[u8]) -> Option<Vec<u8>> {
    let mut lines = content.split(|&b| b == b'\n');
    if lines.any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule) {
        return None;
    }
    let newline: &[u8] = if content.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if !content.is_empty() && !content.ends_with(b"\n") {
        content.extend_from_slice(newline);
    }
    content.extend_from_slice(rule);
    content.extend_from_slice(newline);
    Some(content)
}

impl Git {
    /// 仓库 `root` 中的目录 `dir`（绝对路径）下是否有已跟踪的文件，应在后台线程调用。
    ///
    /// 列出索引中位于 `dir` 下的文件（`git ls-files`），路径按字面匹配。整个目录写入忽略规则
    /// 之前检查：忽略规则对已跟踪的文件不起作用，却会隐藏该目录中以后新增的文件。
    ///
    /// # Errors
    ///
    /// `git` 运行失败或超时时返回原因。
    pub fn tracks_files_in(&self, root: &Path, dir: &Path) -> Result<bool, String> {
        let mut command = self.command(root);
        command.args(["ls-files", "-z", "--"]);
        command.args(relative_all(root, &[dir.to_path_buf()]));
        let stdout = self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
        Ok(!stdout.is_empty())
    }
}

#[cfg(test)]
mod tests;
