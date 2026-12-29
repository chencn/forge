//! Git for Windows 和 MSYS2 中的 shell：从启动命令识别，并在 Windows 路径和它们使用的路径之间换算。

use std::path::Path;

/// 只进入交互式 shell 的参数，带其他参数时不是普通的终端 shell。
const PLAIN_ARGS: [&[u8]; 5] = [b"--login", b"-l", b"-i", b"-li", b"-il"];

/// 一个 Git for Windows 或 MSYS2 的安装。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msys {
    /// 安装目录，即 shell 中的 `/`，以 `\` 分隔，末尾没有分隔符。
    root: String,
    /// shell 中的 `/tmp` 对应的目录，`None` 表示安装目录下的 `tmp`。
    temp: Option<String>,
}

impl Msys {
    /// 返回程序 `program` 所属的安装，不属于任何安装时返回 `None`。
    ///
    /// 程序在 `usr\bin` 或 `bin` 中，安装中有 MSYS 的运行库。WSL 的 `bash.exe` 和 Cygwin 没有该
    /// 运行库，它们的路径写法不同。
    pub fn locate(program: &[u8]) -> Option<Self> {
        let program = String::from_utf8_lossy(program).replace('/', r"\");
        let (dir, _) = program.rsplit_once('\\')?;
        let lower = dir.to_ascii_lowercase();
        let root = [r"\usr\bin", r"\bin"]
            .iter()
            .find_map(|end| lower.strip_suffix(end))?;
        let root = &dir[..root.len()];
        if !Path::new(&format!(r"{root}\usr\bin\msys-2.0.dll")).is_file() {
            return None;
        }
        // Git for Windows 把 `/tmp` 挂载到用户的临时目录。
        let mounts = std::fs::read_to_string(format!(r"{root}\etc\fstab")).unwrap_or_default();
        let user_temp = mounts.lines().any(|line| {
            let mut fields = line.split_whitespace().skip(1);
            fields.next() == Some("/tmp") && fields.next() == Some("usertemp")
        });
        let temp = std::env::temp_dir().to_string_lossy().into_owned();
        Some(Self {
            root: root.to_owned(),
            temp: user_temp.then(|| temp.trim_end_matches('\\').to_owned()),
        })
    }

    /// 返回 shell 中的绝对路径 `path` 对应的 Windows 路径，相对路径和网络路径只换分隔符。
    pub fn windows_path(&self, path: &[u8]) -> Vec<u8> {
        let below = |rest: &[u8]| rest.is_empty() || rest[0] == b'/';
        let mut out = match path {
            [b'/', drive, rest @ ..] if drive.is_ascii_alphabetic() && below(rest) => {
                let rest = if rest.is_empty() { b"/" } else { rest };
                [&[drive.to_ascii_uppercase(), b':'], rest].concat()
            }
            [b'/', b'/', ..] => path.to_vec(),
            [b'/', ..] => match (&self.temp, path.strip_prefix(b"/tmp")) {
                (Some(temp), Some(rest)) if below(rest) => [temp.as_bytes(), rest].concat(),
                _ => [self.root.as_bytes(), path].concat(),
            },
            _ => path.to_vec(),
        };
        for byte in &mut out {
            if *byte == b'/' {
                *byte = b'\\';
            }
        }
        out
    }
}

/// 返回以盘符开头的 Windows 路径 `path` 在 shell 中的写法（`C:\a` 为 `/c/a`）。
///
/// 其他路径返回 `None`。
pub fn posix_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let (drive, rest) = path.split_once(":/")?;
    let single = drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic();
    single.then(|| format!("/{}/{rest}", drive.to_ascii_lowercase()))
}

/// 返回启动命令中 shell 的名字，以及它的参数从 `args` 的第几项开始。
///
/// `env.exe 变量=值 … 程序` 中的程序同样识别。只识别 zsh、bash、fish，并且只带进入交互式 shell 的
/// 参数，其他命令返回 `None`。
pub fn shell(program: &[u8], args: &[Vec<u8>]) -> Option<(&'static [u8], usize)> {
    let name = |program: &[u8]| {
        let program = program.to_ascii_lowercase();
        let name = program.rsplit(|&b| matches!(b, b'/' | b'\\')).next();
        let name = name.unwrap_or_default();
        name.strip_suffix(b".exe").unwrap_or(name).to_vec()
    };
    let (shell, at) = if name(program) == b"env" {
        let at = args.iter().position(|arg| !arg.contains(&b'='))?;
        (name(&args[at]), at + 1)
    } else {
        (name(program), 0)
    };
    let known: [&'static [u8]; 3] = [b"zsh", b"bash", b"fish"];
    let shell = known.into_iter().find(|known| *known == shell)?;
    let plain = args[at..].iter().all(|a| PLAIN_ARGS.contains(&&a[..]));
    plain.then_some((shell, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 重启标签和终端里的相对路径都以换算出的目录为准，换错会指向另一个目录。
    #[test]
    fn a_reported_directory_becomes_the_windows_path() {
        let mut msys = Msys {
            root: r"D:\Git".into(),
            temp: Some(r"C:\Temp".into()),
        };
        let path = |msys: &Msys, path: &str| {
            String::from_utf8(msys.windows_path(path.as_bytes())).unwrap()
        };
        assert_eq!(path(&msys, "/c/Users/me/a b"), r"C:\Users\me\a b");
        assert_eq!(path(&msys, "/c"), r"C:\");
        assert_eq!(path(&msys, "/home/me"), r"D:\Git\home\me");
        assert_eq!(path(&msys, "/tmp/x"), r"C:\Temp\x");
        assert_eq!(path(&msys, "/tmpfile"), r"D:\Git\tmpfile");
        assert_eq!(path(&msys, "//host/share"), r"\\host\share");
        msys.temp = None;
        assert_eq!(path(&msys, "/tmp/x"), r"D:\Git\tmp\x");
    }
}
