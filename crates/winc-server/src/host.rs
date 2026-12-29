//! 服务进程以自身运行的几条查询命令：在没有 `sh` 的主机（Windows）上代替本机原本交给远端
//! shell 的脚本，以及查询主机上监听的端口；结果写到标准输出，路径按协议中的写法（见
//! `winc_backend::host_path`）。
//!
//! 各条命令的输出和退出码与对应的脚本相同，本机按同样的方式读取。

use std::ffi::OsString;
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use winc_backend::host_path;

/// 一条命令的实现：读入其余的参数，结果写到第二个参数，返回退出码。
type Command = fn(Vec<OsString>, &mut dyn Write) -> io::Result<u8>;

/// 各条命令：参数和实现。
const COMMANDS: [(&str, Command); 7] = [
    ("resolve", resolve),
    ("which", which),
    ("which-exact", which_exact),
    ("env", env),
    ("exists", exists),
    ("paste-dir", paste_dir),
    ("listening", listening),
];

/// 返回名为 `name` 的命令；不是这里的命令时返回 `None`。
pub fn find(name: &OsString) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|(known, _)| name == known)
        .map(|&(_, command)| command)
}

/// 运行 `command`，参数为 `args`，结果写到标准输出。
pub fn run(command: Command, args: Vec<OsString>) -> ExitCode {
    let mut out = io::stdout().lock();
    match command(args, &mut out).and_then(|code| out.flush().map(|()| code)) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("winc-server: {error}");
            ExitCode::FAILURE
        }
    }
}

/// [`resolve`] 在目录不存在时的退出码。
const MISSING: u8 = 3;
/// [`resolve`] 在给出的路径是文件时的退出码。
const FILE: u8 = 4;

/// 取得目录在主机上的真实路径：参数是用户输入的目录或项目文件。
///
/// 相对路径和以 `~/`（或 `~\`）开头的路径相对于主目录，空的输入表示主目录；以 `/` 开头的按协议
/// 中的写法理解。是目录时输出它的真实路径；是文件时输出所在目录的真实路径加文件名，退出码为
/// [`FILE`]。不存在时依次输出主目录、该目录的绝对路径和仍然存在的最近一级上级目录（进不去时为
/// 主目录），各占一行，退出码为 [`MISSING`]。
fn resolve(args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    resolve_from(&home()?, args, out)
}

/// 同 [`resolve`]，主目录为 `home`。
fn resolve_from(home: &Path, args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    let home = home.to_path_buf();
    let text = args
        .first()
        .map(|arg| arg.to_string_lossy().into_owned())
        .unwrap_or_default();
    let wanted = match text.as_str() {
        "" | "~" => home.clone(),
        text if text.starts_with('/') => host_path::native(text.as_bytes())?,
        text => match text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
            Some(rest) => home.join(rest),
            None => home.join(text),
        },
    };
    let line = |out: &mut dyn Write, path: &Path| -> io::Result<()> {
        out.write_all(&host_path::wire(path))?;
        out.write_all(b"\n")
    };
    if wanted.is_file() {
        let name = wanted.file_name().map(host_path::bytes).unwrap_or_default();
        let dir = wanted
            .parent()
            .map_or_else(|| home.clone(), Path::to_path_buf);
        let mut path = host_path::wire(&real(&dir));
        path.push(b'/');
        path.extend_from_slice(&name);
        out.write_all(&path)?;
        out.write_all(b"\n")?;
        return Ok(FILE);
    }
    if wanted.is_dir() {
        line(out, &real(&wanted))?;
        return Ok(0);
    }
    let nearest = wanted
        .ancestors()
        .find(|dir| dir.is_dir())
        .map_or_else(|| home.clone(), real);
    line(out, &home)?;
    line(out, &wanted)?;
    line(out, &nearest)?;
    Ok(MISSING)
}

/// 在 `PATH` 中查找参数给出的程序，输出找到的路径；找不到时退出码为 1。Windows 上按 `PATHEXT`
/// 补全扩展名。
fn which(args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    which_with_extensions(args, out, false)
}

/// 仅按给出的完整程序名查找。
fn which_exact(args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    which_with_extensions(args, out, true)
}

fn which_with_extensions(args: Vec<OsString>, out: &mut dyn Write, exact: bool) -> io::Result<u8> {
    let Some(name) = args.first() else {
        return Ok(1);
    };
    let dirs = std::env::var_os("PATH").unwrap_or_default();
    #[cfg(windows)]
    let extensions: Vec<String> = {
        let known = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        // 名称没有扩展名时不找同名的文件：它是 `sh` 脚本一类，不能直接启动。
        let plain = exact || Path::new(name).extension().is_some();
        (plain.then(String::new).into_iter())
            .chain(
                known
                    .split(';')
                    .filter(|e| !e.is_empty())
                    .map(str::to_owned),
            )
            .collect()
    };
    #[cfg(unix)]
    let extensions = [String::new()];
    for dir in std::env::split_paths(&dirs) {
        if exact && !dir.is_absolute() {
            continue;
        }
        let extensions = if exact { &extensions[..1] } else { &extensions };
        for extension in extensions {
            let mut candidate = dir.join(name).into_os_string();
            candidate.push(extension);
            let candidate = PathBuf::from(candidate);
            if candidate.is_file() {
                out.write_all(&host_path::wire(&candidate))?;
                out.write_all(b"\n")?;
                return Ok(0);
            }
        }
    }
    Ok(1)
}

/// 输出服务进程的环境变量，每行 `名字=值`。
fn env(_: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    for (key, value) in std::env::vars_os() {
        out.write_all(&host_path::bytes(&key))?;
        out.write_all(b"=")?;
        out.write_all(&host_path::bytes(&value))?;
        out.write_all(b"\n")?;
    }
    Ok(0)
}

/// 输出参数中存在的那些路径（主机上的写法），每行一个，顺序同参数。
fn exists(args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    for path in args.iter().filter(|path| Path::new(path).exists()) {
        out.write_all(&host_path::bytes(path))?;
        out.write_all(b"\n")?;
    }
    Ok(0)
}

/// 连接一个地址等待的最长时间（3 秒）：Windows 上连接没有程序监听的回环端口要等约 2 秒才
/// 失败，其他系统上立即失败。
const CONNECT: Duration = Duration::from_secs(3);

/// [`listening`] 在各地址上都没有程序监听时的退出码。
const NOT_LISTENING: u8 = 3;

/// 第一个参数是端口，其余是回环地址（`127.0.0.1`、`::1`）：同时连接各地址，输出排在最前的、有
/// 程序在该端口上监听的地址；都没有时什么也不输出，退出码为 [`NOT_LISTENING`]。
fn listening(args: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "expected a port and addresses");
    let (port, addresses) = args.split_first().ok_or_else(invalid)?;
    let port: u16 = port
        .to_str()
        .and_then(|p| p.parse().ok())
        .ok_or_else(invalid)?;
    let ips = (addresses.iter())
        .map(|address| address.to_str().and_then(|a| a.parse::<IpAddr>().ok()))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    // 同时连接：没有程序监听时每个地址都要等满（Windows 上约 2 秒），不逐个累加。排在前面的
    // 地址连上了就不再等后面的；本进程随即退出，还在连接的线程随之结束。
    let (sender, results) = std::sync::mpsc::channel();
    for (at, &ip) in ips.iter().enumerate() {
        let sender = sender.clone();
        let address = SocketAddr::new(ip, port);
        std::thread::spawn(move || {
            let _ = sender.send((at, TcpStream::connect_timeout(&address, CONNECT).is_ok()));
        });
    }
    drop(sender);
    let mut reached = vec![None; ips.len()];
    while let Ok((at, ok)) = results.recv() {
        reached[at] = Some(ok);
        match reached.iter().position(|r| *r != Some(false)) {
            Some(first) if reached[first] == Some(true) => {
                out.write_all(&host_path::bytes(&addresses[first]))?;
                return Ok(0);
            }
            Some(_) => {}
            None => break,
        }
    }
    Ok(NOT_LISTENING)
}

/// 准备粘贴到终端的文件的存放目录，输出它的路径。
///
/// Windows 上是 `%LOCALAPPDATA%\app.forge.desktop\paste`，其他系统上是 `$XDG_CACHE_HOME/app.forge.desktop/paste`（没有设置时
/// 为 `~/.cache/app.forge.desktop/paste`）。顺便删掉 7 天前传上来的文件，目录不会越积越大。
fn paste_dir(_: Vec<OsString>, out: &mut dyn Write) -> io::Result<u8> {
    const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(unix)]
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let base = match base {
        Some(base) => base,
        None => home()?.join(".cache"),
    };
    let dir = base.join("app.forge.desktop").join("paste");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let now = SystemTime::now();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let old = entry.metadata().ok().and_then(|meta| meta.modified().ok());
        if old.is_some_and(|at| now.duration_since(at).is_ok_and(|age| age > KEEP)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    out.write_all(&host_path::wire(&dir))?;
    Ok(0)
}

/// 返回用户的主目录。
fn home() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(unix)]
    let home = std::env::var_os("HOME");
    home.filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))
}

/// 返回 `path` 不经过符号链接的真实路径；取不到时原样返回。Windows 上去掉 `\\?\` 前缀。
fn real(path: &Path) -> PathBuf {
    #[allow(
        clippy::disallowed_methods,
        reason = "服务进程访问所在主机本身的文件，前缀随后去掉"
    )]
    let real = std::fs::canonicalize(path);
    real.ok()
        .and_then(|real| host_path::native(&host_path::wire(&real)).ok())
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 `home` 下解析 `text`，返回输出的各行和退出码。
    fn resolved(home: &Path, text: &str) -> (Vec<String>, u8) {
        let mut out = Vec::new();
        let code = resolve_from(home, vec![text.into()], &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        (text.lines().map(str::to_owned).collect(), code)
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "测试只访问本机的临时目录")]
    fn resolve_reports_a_folder_a_file_or_the_nearest_folder() {
        let root = std::env::temp_dir().join(format!("winc-server-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(root.join("project/app.forge-project"), "{}").unwrap();
        // 与 `resolve` 相同地取真实路径：Windows 上去掉 `\\?\` 前缀，其中的 `/` 才是分隔符。
        let home = real(&root);
        let wire = |path: &Path| String::from_utf8(host_path::wire(path)).unwrap();

        assert_eq!(resolved(&home, ""), (vec![wire(&home)], 0));
        assert_eq!(
            resolved(&home, "~/project"),
            (vec![wire(&home.join("project"))], 0)
        );
        assert_eq!(
            resolved(&home, "project/app.forge-project"),
            (
                vec![format!("{}/app.forge-project", wire(&home.join("project")))],
                FILE
            )
        );
        let missing = home.join("project/gone/deeper");
        assert_eq!(
            resolved(&home, "project/gone/deeper"),
            (
                vec![wire(&home), wire(&missing), wire(&home.join("project"))],
                MISSING
            )
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn listening_names_the_first_address_with_a_listener() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let mut out = Vec::new();
        let args = vec![port.clone().into(), "::1".into(), "127.0.0.1".into()];
        // `::1` 上没有监听（没有 IPv6 时连接直接失败）。
        assert_eq!(listening(args, &mut out).unwrap(), 0);
        assert_eq!(out, b"127.0.0.1");
        drop(listener);
        let mut out = Vec::new();
        let args = vec![port.into(), "127.0.0.1".into()];
        assert_eq!(listening(args, &mut out).unwrap(), NOT_LISTENING);
        assert!(out.is_empty());
    }
}
