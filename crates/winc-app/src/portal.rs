//! 选择文件、目录的面板（macOS 以外的 Unix 平台）：通过 XDG 桌面门户（xdg-desktop-portal）的
//! `org.freedesktop.portal.FileChooser` 接口，由桌面环境显示面板，沙盒中的应用也可使用。
//!
//! 调用是异步的：`OpenFile`、`SaveFile` 立即返回请求对象，用户选完以后该对象发出 `Response`
//! 信号。后台线程等待该信号，把结果交给回调。请求对象的路径按门户文档事先算出（连接的唯一名
//! 加 `handle_token`），先订阅信号再发起调用，因此不会错过回应。
//!
//! 选目录的选项 `directory` 是接口的第 3 版才有的（xdg-desktop-portal 1.7 起）：更早的门户
//! 不认这个选项，照常弹出只能选文件的面板，因此选目录前先看接口的版本。读取版本时门户回答没有
//! 这个接口（没有安装文件选择后端）同样视为不可用。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// 面板的类型：打开或另存为。
pub enum Choose<'a> {
    /// 打开：`directory` 为真时只能选目录，否则只能选文件（门户不能同时选两种）；初始目录为
    /// `dir`，`None` 时由门户决定。
    Open {
        directory: bool,
        dir: Option<&'a Path>,
        /// 筛选：名称为 `.0`，扩展名（不含点）为 `.1`；为 `None` 时不筛选。
        types: Option<(&'a str, &'a [&'a str])>,
    },
    /// 另存为：默认文件名 `name`，初始目录为 `dir`，可选扩展名筛选。
    Save {
        name: &'a str,
        dir: Option<&'a Path>,
        /// 筛选：名称为 `.0`，扩展名（不含点）为 `.1`，为 `None` 时不筛选。
        types: Option<(&'a str, &'a [&'a str])>,
    },
}

/// 把目录 `dir` 写成门户要求的以 NUL 结尾的字节串。
fn folder_bytes(dir: &Path) -> Vec<u8> {
    let mut bytes = dir.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// 桌面门户文件对话框的活动守卫。
///
/// 存在期间既阻止同一窗口重复弹出门户面板，也在 Wayland 下保持导出的 `zxdg_exported_v2`
/// 对象存活；对话框结束后释放即可撤销导出。
pub struct ParentWindow {
    _wayland: Option<crate::wayland::ExportedToplevel>,
}

impl ParentWindow {
    /// 为 `window` 准备门户规范格式的 `parent_window` 标识及配套守卫（不可用时标识为空串）。
    pub fn prepare(window: Option<&Window>) -> (String, Self) {
        let Some(window) = window else {
            return (String::new(), Self { _wayland: None });
        };
        if let Some(exported) = crate::wayland::export_toplevel(window) {
            let handle = format!("wayland:{}", exported.handle());
            return (
                handle,
                Self {
                    _wayland: Some(exported),
                },
            );
        }
        let handle = window
            .window_handle()
            .ok()
            .and_then(|raw| match raw.as_raw() {
                RawWindowHandle::Xlib(h) if h.window != 0 => Some(format!("x11:{:x}", h.window)),
                RawWindowHandle::Xcb(h) => Some(format!("x11:{:x}", h.window.get())),
                _ => None,
            })
            .unwrap_or_default();
        (handle, Self { _wayland: None })
    }
}

/// 在后台显示门户的面板，用户选完后以结果调用 `done`。
///
/// `parent_window` 为门户规范格式的父窗口标识（见 [`ParentWindow`]），空串表示不依附窗口。
/// 结果为：选中时 `Ok(Some(路径))`；取消时 `Ok(None)`；门户不可用（没有会话总线、没有安装
/// xdg-desktop-portal 或其文件选择后端，或者要选目录而门户不支持）时 `Err(None)`；其他错误为
/// `Err(Some(原因))`。
pub fn choose(
    choose: Choose<'_>,
    title: &str,
    parent_window: String,
    done: impl FnOnce(Result<Option<PathBuf>, Option<String>>) + Send + 'static,
) {
    let request = Request::from(choose, title, parent_window);
    std::thread::spawn(move || done(request.run().map(|paths| paths.into_iter().next())));
}

/// 同 [`choose`]，`multiple` 为真时可以选多个文件，结果是全部选中的路径，取消时为空。
pub fn choose_many(
    choose: Choose<'_>,
    multiple: bool,
    title: &str,
    parent_window: String,
    done: impl FnOnce(Result<Vec<PathBuf>, Option<String>>) + Send + 'static,
) {
    let mut request = Request::from(choose, title, parent_window);
    request.multiple = multiple;
    std::thread::spawn(move || done(request.run()));
}

/// 能选目录的文件选择接口的最低版本（见模块说明）。
const DIRECTORY_VERSION: u32 = 3;

/// 门户对一次请求的回答。
enum Answer {
    /// 用户选完：选中的路径，取消时为空。
    Chosen(Vec<PathBuf>),
    /// 门户不支持这次请求（要选目录而接口的版本太低，或没有文件选择接口），没有弹出面板。
    Unsupported,
}

/// `error` 是否表示门户不存在：总线上没有该服务、对象、接口或方法，或者服务没能启动
/// （`NameHasNoOwner`）。
fn missing(error: &zbus::Error) -> bool {
    use zbus::fdo::Error as Fdo;
    match error {
        zbus::Error::MethodError(name, ..) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.UnknownObject"
                | "org.freedesktop.DBus.Error.UnknownInterface"
                | "org.freedesktop.DBus.Error.UnknownMethod"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
        ),
        zbus::Error::FDO(error) => matches!(
            **error,
            Fdo::ServiceUnknown(_)
                | Fdo::UnknownObject(_)
                | Fdo::UnknownInterface(_)
                | Fdo::UnknownMethod(_)
                | Fdo::NameHasNoOwner(_)
        ),
        _ => false,
    }
}

/// 读取文件选择接口的版本（`Properties.Get`）失败的 `error` 是否表示门户没有这个接口。
///
/// 门户在运行而没有文件选择接口（没有安装对应桌面的后端）时回答 `InvalidArgs`（`No such
/// interface`）。zbus 把已知的错误名转成 [`zbus::fdo::Error`]，转不成时保留为
/// [`zbus::Error::MethodError`]，两种写法都要识别。其他调用的 `InvalidArgs` 是参数有误，
/// 不在此列。
fn no_chooser(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::MethodError(name, ..) => {
            name.as_str() == "org.freedesktop.DBus.Error.InvalidArgs"
        }
        zbus::Error::FDO(error) => matches!(**error, zbus::fdo::Error::InvalidArgs(_)),
        _ => false,
    }
}

/// 一次面板请求的参数。
struct Request {
    method: &'static str,
    title: String,
    parent_window: String,
    directory: bool,
    name: Option<String>,
    /// 是否可以选多个文件。
    multiple: bool,
    dir: Option<Vec<u8>>,
    /// 门户的 `filters` 选项：名称和各通配符，类型 `0` 表示通配符。
    filter: Option<(String, Vec<(u32, String)>)>,
}

impl Request {
    fn from(choose: Choose<'_>, title: &str, parent_window: String) -> Request {
        match choose {
            Choose::Open {
                directory,
                dir,
                types,
            } => Request {
                method: "OpenFile",
                title: title.to_owned(),
                parent_window,
                directory,
                name: None,
                multiple: false,
                dir: dir.map(folder_bytes),
                filter: types.map(|(name, types)| {
                    let globs = types.iter().map(|t| (0, format!("*.{t}"))).collect();
                    (name.to_owned(), globs)
                }),
            },
            Choose::Save { name, dir, types } => Request {
                method: "SaveFile",
                title: title.to_owned(),
                parent_window,
                directory: false,
                name: Some(name.to_owned()),
                multiple: false,
                dir: dir.map(folder_bytes),
                filter: types.map(|(name, types)| {
                    let globs = types.iter().map(|t| (0, format!("*.{t}"))).collect();
                    (name.to_owned(), globs)
                }),
            },
        }
    }

    /// 连接会话总线，发起调用，等待用户选择；错误的含义同 [`choose`]。
    fn run(self) -> Result<Vec<PathBuf>, Option<String>> {
        // 连不上会话总线：没有桌面会话，也就没有门户。
        let connection = Connection::session().map_err(|_| None)?;
        match self.ask(&connection) {
            Ok(Answer::Chosen(path)) => Ok(path),
            Ok(Answer::Unsupported) => Err(None),
            Err(e) => Err((!missing(&e)).then(|| e.to_string())),
        }
    }

    /// 发起调用，等待用户选择。
    fn ask(&self, connection: &Connection) -> zbus::Result<Answer> {
        // 本进程内的请求编号：和进程号一起拼进 `handle_token`，同一进程的每次请求都不重复。
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let token = format!(
            "winc{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let sender = connection
            .unique_name()
            .map(|n| n.trim_start_matches(':').replace('.', "_"))
            .unwrap_or_default();
        let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
        let request = Proxy::new(
            connection,
            "org.freedesktop.portal.Desktop",
            path.as_str(),
            "org.freedesktop.portal.Request",
        )?;
        let mut responses = request.receive_signal("Response")?;

        let chooser = Proxy::new(
            connection,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.FileChooser",
        )?;
        // 每次请求都先读版本：没有文件选择接口时选文件和选目录都不弹出面板，版本只限制选目录。
        match chooser.get_property::<u32>("version") {
            Ok(version) if self.directory && version < DIRECTORY_VERSION => {
                return Ok(Answer::Unsupported);
            }
            Ok(_) => {}
            Err(e) if no_chooser(&e) => return Ok(Answer::Unsupported),
            Err(e) => return Err(e),
        }
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("handle_token", Value::from(token.as_str()));
        options.insert("modal", Value::from(true));
        if self.directory {
            options.insert("directory", Value::from(true));
        }
        if self.multiple {
            options.insert("multiple", Value::from(true));
        }
        if let Some(name) = &self.name {
            options.insert("current_name", Value::from(name.as_str()));
        }
        if let Some(dir) = &self.dir {
            options.insert("current_folder", Value::from(dir.as_slice()));
        }
        if let Some(filter) = &self.filter {
            options.insert("filters", Value::new(vec![filter.clone()]));
        }
        // 第一个参数是父窗口的标识；不可用时传空串，面板不依附窗口但仍可显示。
        let _: OwnedObjectPath = chooser.call(
            self.method,
            &(self.parent_window.as_str(), self.title.as_str(), options),
        )?;

        let Some(message) = responses.next() else {
            return Ok(Answer::Chosen(Vec::new()));
        };
        let (response, results): (u32, HashMap<String, OwnedValue>) =
            message.body().deserialize()?;
        // 0 表示用户确认，1 表示用户取消，2 表示因其他原因结束。
        if response != 0 {
            return Ok(Answer::Chosen(Vec::new()));
        }
        let uris = results
            .get("uris")
            .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        Ok(Answer::Chosen(
            uris.iter().filter_map(|uri| file_path(uri)).collect(),
        ))
    }
}

/// `file://` 网址对应的本地路径（百分号编码解码）；不是 `file://` 网址时返回 `None`。
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // 网址可以带主机名（`file://host/path`），本机路径从第一个 `/` 开始。
    let rest = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(rest.len());
    let mut iter = rest.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hex = [iter.next()?, iter.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}
