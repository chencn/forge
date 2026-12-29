//! 语言服务器在远端主机上运行时，在那台主机上监视它登记的目录、查询文件是否存在。

use std::io;
use std::path::{Path, PathBuf};

use winc_backend::Target;
use winc_lsp::{RemoteChange, RemoteFiles, RemoteReport, RemoteWatch};

use crate::tools::remote_env;
use crate::workspace::watch::{Helper, Report, watch_remote};

/// 远端主机 `target` 上的文件。
#[derive(Debug)]
pub(super) struct HostFiles {
    target: Target,
}

impl HostFiles {
    /// 创建访问主机 `target` 上文件的接口，此时不发出请求。
    pub(super) fn new(target: Target) -> Self {
        Self { target }
    }

    /// 返回那台主机上的路径 `path` 对应的虚拟路径。
    fn local(&self, path: &Path) -> PathBuf {
        winc_backend::virtual_path(&self.target, path.as_os_str().as_encoded_bytes())
    }
}

impl RemoteFiles for HostFiles {
    fn windows(&self) -> bool {
        remote_env::on_windows(&self.target)
    }

    fn watch(
        &self,
        dir: &Path,
        recursive: bool,
        mut report: RemoteReport,
    ) -> io::Result<Box<dyn RemoteWatch>> {
        let record = move |item| {
            report(match item {
                Report::Started => RemoteChange::Started,
                Report::Path { path, arrived } => RemoteChange::Path { path, arrived },
                Report::Rescan | Report::Limit => RemoteChange::Lost,
            });
        };
        let helper = watch_remote(
            &self.local(dir),
            !recursive,
            true,
            |path| path.into(),
            record,
        )?;
        Ok(Box::new(helper))
    }

    fn exist(&self, paths: &[&Path]) -> Vec<bool> {
        let paths: Vec<PathBuf> = paths.iter().map(|path| self.local(path)).collect();
        (winc_backend::fs::symlink_metadata_many(&paths).iter())
            .map(|found| !matches!(found, Err(error) if winc_backend::fs::is_absent(error)))
            .collect()
    }
}

impl RemoteWatch for Helper {
    fn live(&self) -> bool {
        self.watching()
    }
}
