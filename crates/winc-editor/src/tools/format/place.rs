//! 格式化工具运行的位置（本机、WSL 发行版或远端主机），以及在那里查找工具的结果。
//!
//! 设置页不等待查询：WSL 发行版和远端主机上的工具在后台按位置成批查找
//! （[`Formatter::probe_tools`]），设置页按已有的结果显示（[`Formatter::has_at`]），每次打开
//! 设置重新查找。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{MutexGuard, PoisonError};

use winc_backend::fs::Metadata;
use winc_backend::{Target, host_path};

use super::{Formatter, Program, is_executable};

/// 格式化工具运行的位置：格式化的文件所在的系统。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum ToolPlace {
    /// 本机。
    #[default]
    Local,
    /// WSL 发行版，参数为发行版名称。
    Wsl(String),
    /// 经 SSH 连接的远端主机。
    Remote(Target),
}

impl ToolPlace {
    /// 返回格式化 `file` 时工具运行的位置；只看路径，不访问磁盘。
    pub fn of(file: &Path) -> Self {
        if let Some(at) = winc_backend::locate(file) {
            return Self::Remote(at.target);
        }
        match crate::wsl::locate_here(file) {
            Some(at) => Self::Wsl(at.distro),
            None => Self::Local,
        }
    }

    /// 是否与 `other` 是同一位置：发行版名称不区分大小写。
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Wsl(a), Self::Wsl(b)) => a.eq_ignore_ascii_case(b),
            _ => self == other,
        }
    }

    /// 是否为 Windows 远端主机：命令中的路径按 Windows 写法解释。
    fn windows(&self) -> bool {
        matches!(self, Self::Remote(target) if crate::remote_env::on_windows(target))
    }

    /// 项目中的程序名和目录是否使用 Windows 规则。
    pub(super) fn windows_programs(&self) -> bool {
        self.windows() || matches!(self, Self::Local) && cfg!(windows)
    }

    /// 把命令中写成路径的程序 `name` 解释为要运行的程序：该位置上的绝对路径原样使用，相对路径
    /// 相对于 `base`；`name` 不是路径时返回 `None`，在 `PATH` 中查找。
    pub(super) fn command_path(&self, name: &str, base: &Path, exact: bool) -> Option<Program> {
        let windows = exact || self.windows();
        let absolute = match self {
            Self::Local => (windows || name.contains('/')) && Path::new(name).is_absolute(),
            Self::Wsl(_) => {
                name.starts_with('/') || crate::wsl::locate_here(Path::new(name)).is_some()
            }
            Self::Remote(_) => {
                name.starts_with('/') || windows && host_path::from_windows_text(name).is_some()
            }
        };
        if absolute {
            return Some(Program::Path(PathBuf::from(name)));
        }
        if !name.contains('/') && !(windows && name.contains('\\')) {
            return None;
        }
        let path = match self {
            Self::Remote(_) if windows => winc_backend::join(base, &name.replace('\\', "/")),
            Self::Remote(_) => winc_backend::join(base, name),
            _ => base.join(name),
        };
        Some(Program::Project {
            path,
            folder: base.to_path_buf(),
            searchable: false,
        })
    }

    /// 检查格式化 `file` 时要运行的程序 `path` 是否存在并可以运行，返回它在该位置上的路径。
    ///
    /// 外层 `None` 表示无法检查，内层 `None` 表示不存在、不能运行或不在该位置上。本机以外的
    /// 位置要访问文件，在后台线程上调用。
    pub(super) fn locate_path(&self, file: &Path, path: &Path) -> Option<Option<PathBuf>> {
        if *self == Self::Local {
            return Some(is_executable(path).then(|| path.to_path_buf()));
        }
        self.check_path(file, path, Metadata::is_executable)
    }

    /// 检查该位置上的路径 `path` 是否存在且是文件，`file` 是该位置上的任一路径。外层 `None`
    /// 表示无法检查。要访问文件，在后台线程上调用。
    pub(super) fn has_file(&self, file: &Path, path: &Path) -> Option<bool> {
        let found = self.check_path(file, path, Metadata::is_file)?;
        Some(found.is_some())
    }

    /// 按 `accept` 检查该位置上的路径 `path`，返回它在该位置上的写法，含义同
    /// [`ToolPlace::locate_path`]。
    fn check_path(
        &self,
        file: &Path,
        path: &Path,
        accept: impl Fn(&Metadata) -> bool,
    ) -> Option<Option<PathBuf>> {
        let (access, native) = match self {
            Self::Local => (path.to_path_buf(), path.to_path_buf()),
            Self::Wsl(distro) => {
                let at = crate::wsl::locate_here(file)?;
                if let Some(tool) = crate::wsl::locate_here(path) {
                    if !tool.distro.eq_ignore_ascii_case(distro) {
                        return Some(None);
                    }
                    (path.to_path_buf(), PathBuf::from(tool.path))
                } else {
                    let text = path.to_str()?;
                    if !text.starts_with('/') {
                        return Some(None);
                    }
                    (at.windows_path(text), path.to_path_buf())
                }
            }
            Self::Remote(target) => {
                let windows = winc_backend::remote::host(target)?.is_windows();
                let wire = if let Some(at) = winc_backend::locate(path) {
                    if at.target != *target {
                        return Some(None);
                    }
                    at.path
                } else if windows {
                    host_path::from_windows_text(path.to_str()?)
                        .unwrap_or_else(|| host_path::bytes(path.as_os_str()))
                } else {
                    host_path::bytes(path.as_os_str())
                };
                let native = if windows {
                    PathBuf::from(host_path::windows_text(&wire)?)
                } else {
                    PathBuf::from(host_path::os_string(&wire).ok()?)
                };
                (winc_backend::virtual_path(target, &wire), native)
            }
        };
        match winc_backend::fs::metadata(access) {
            Ok(m) => Some(accept(&m).then_some(native)),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Some(None)
            }
            Err(_) => None,
        }
    }
}

/// 一个程序的查找结果：外层 `None` 表示还没有结果（正在查找或无法查询），内层 `None` 表示已
/// 确认找不到。
type Found = Option<Option<PathBuf>>;

/// 本轮在 WSL 发行版和远端主机上查找程序的结果；打开一次设置为一轮。
#[derive(Debug, Default)]
pub(super) struct Probes {
    /// 轮次：每次丢弃结果时加 1，此前发出的查询送回的结果作废。
    round: u64,
    /// 各程序的查找结果：位置、程序名、结果。
    entries: Vec<(ToolPlace, String, Found)>,
}

impl Probes {
    /// 返回在 `place` 查找程序 `name` 的记录的下标；没有记录时返回 `None`。
    fn index(&self, place: &ToolPlace, name: &str) -> Option<usize> {
        (self.entries.iter()).position(|(p, n, _)| n == name && p.same(place))
    }

    /// 记下在 `place` 查找程序 `name` 的结果 `found`，替换已有的记录。
    fn remember(&mut self, place: &ToolPlace, name: &str, found: Found) {
        match self.index(place, name) {
            Some(i) => self.entries[i].2 = found,
            None => self.entries.push((place.clone(), name.to_owned(), found)),
        }
    }
}

impl Formatter {
    /// 返回本轮的查找结果。
    fn probes(&self) -> MutexGuard<'_, Probes> {
        self.0.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 返回在 `place` 运行的程序 `name` 是否已安装；不知道时返回 `None`。
    ///
    /// 本机见 [`Formatter::has`]；其他位置取后台查到的结果，不启动进程，也不等待。
    pub fn has_at(&self, place: &ToolPlace, name: &str) -> Option<bool> {
        if *place == ToolPlace::Local {
            return self.has(name);
        }
        let probes = self.probes();
        let i = probes.index(place, name)?;
        probes.entries[i].2.as_ref().map(Option::is_some)
    }

    /// 丢弃查到的结果，开始新的一轮：之后重新查找，新安装的工具得以发现。
    pub fn forget_tools(&self) {
        let mut probes = self.probes();
        probes.round += 1;
        probes.entries.clear();
    }

    /// 丢弃查到的结果（见 [`Formatter::forget_tools`]），并让 `place` 重新取得查找程序所用的
    /// `PATH`：本机重新运行登录 shell，WSL 发行版和远端主机忘记记下的登录 `PATH`。用于安装
    /// 程序之后。
    ///
    /// 本机要运行登录 shell，其他位置在下一次查找时才查询，应在后台线程调用。Windows 远端主机
    /// 上服务进程的 `PATH` 取自进程环境，不会改变。
    pub fn refresh_programs(&self, place: &ToolPlace) {
        self.forget_tools();
        match place {
            ToolPlace::Local => self.0.shell.refresh(),
            ToolPlace::Wsl(distro) => crate::wsl::forget_login_path(distro),
            ToolPlace::Remote(target) => crate::remote_env::forget_login_path(target),
        }
    }

    /// 在后台查找 `place` 上本轮还没有查过的程序 `names`，一个位置一批只启动一次查询，查完后
    /// 调用 `done`。
    ///
    /// 本机不需要查询（见 [`Formatter::has`]）。没有要查的程序时不启动查询，返回 `false`。
    pub fn probe_tools<'a>(
        &self,
        place: &ToolPlace,
        names: impl Iterator<Item = &'a str>,
        done: impl FnOnce() + Send + 'static,
    ) -> bool {
        if *place == ToolPlace::Local {
            return false;
        }
        let mut probes = self.probes();
        let mut pending = Vec::new();
        for name in names {
            if probes.index(place, name).is_none() {
                probes.remember(place, name, None);
                pending.push(name.to_owned());
            }
        }
        if pending.is_empty() {
            return false;
        }
        let round = probes.round;
        drop(probes);

        let formatter = self.clone();
        let place = place.clone();
        crate::background::spawn_blocking(move || {
            if formatter.probes().round == round {
                formatter.find_all(&place, &pending);
            }
            done();
        });
        true
    }

    /// 在 `place` 依次查找程序 `names`，返回各自在那里的路径；无法查询时返回 `None`。需在
    /// 后台线程调用，本机以外的结果记入本轮的结果。
    pub(super) fn find_all(
        &self,
        place: &ToolPlace,
        names: &[String],
    ) -> Option<Vec<Option<PathBuf>>> {
        let round = self.probes().round;
        let found = self.search(place, names)?;
        let mut probes = self.probes();
        if *place != ToolPlace::Local && probes.round == round {
            for (name, path) in names.iter().zip(&found) {
                probes.remember(place, name, Some(path.clone()));
            }
        }
        Some(found)
    }

    /// 在 `place` 查找程序 `name`，见 [`Formatter::find_all`]。
    pub(super) fn find_for(&self, place: &ToolPlace, name: &str) -> Found {
        self.find_all(place, &[name.to_owned()])?.pop()
    }

    /// 在 `place` 依次查找程序 `names`，返回各自的路径：本机在 `PATH` 中找，必要时通过 xcrun；
    /// WSL 发行版和远端主机各启动一次查询。无法查询时返回 `None`。需在后台线程调用。
    pub(super) fn search(
        &self,
        place: &ToolPlace,
        names: &[String],
    ) -> Option<Vec<Option<PathBuf>>> {
        match place {
            ToolPlace::Local => {
                let found = |name: &String| self.in_path(name).or_else(|| self.xcrun(name));
                Some(names.iter().map(found).collect())
            }
            ToolPlace::Wsl(distro) => {
                let path = crate::wsl::login_path(distro);
                crate::wsl::find_programs(distro, path.as_deref(), names)
            }
            ToolPlace::Remote(target) => crate::remote_env::find_programs(target, names),
        }
    }
}
