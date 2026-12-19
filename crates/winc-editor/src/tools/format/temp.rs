//! 临时文件：给只能就地改写文件、不会从标准输入读取的工具（Fantomas）使用。
//!
//! 编辑器里的内容写进文件所在目录里的一个临时文件，工具改写它，结果从该文件读回。临时文件与
//! 原文件同目录、同扩展名，工具据此找到项目的配置、识别语言；原文件不被触碰，未保存的修改
//! 也能格式化。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：远端主机和发行版内的文件不使用临时文件"
)]

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// 已创建的临时文件，丢弃时删除；运行成功、失败、超时和取消都不留下文件。
pub(super) struct TempFile {
    path: PathBuf,
}

impl TempFile {
    /// 在 `file` 所在的目录里创建一个与它同扩展名的临时文件，写入 `text`。
    pub fn create(file: &Path, text: &str) -> io::Result<TempFile> {
        Self::create_with(file, |f| f.write_all(text.as_bytes()))
    }

    /// 在 `file` 所在的目录里创建一个与它同扩展名的临时文件，并通过 `write` 写入内容。
    pub fn create_with(
        file: &Path,
        write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    ) -> io::Result<TempFile> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = file.parent().unwrap_or(Path::new("."));
        let extension = file
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        loop {
            let name = format!(
                ".winc-format-{}-{}{extension}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = dir.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut created) => {
                    let temp = TempFile { path };
                    write(&mut created)?;
                    return Ok(temp);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// 临时文件的路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读出工具改写后的内容。
    pub fn read(&self) -> io::Result<Vec<u8>> {
        fs::read(&self.path)
    }

    /// 打开临时文件以流式读取。
    pub fn open(&self) -> io::Result<fs::File> {
        fs::File::open(&self.path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
