//! shell 集成脚本的内容，以及在远端主机上使用它们的约定。
//!
//! 本机的 shell 由辅助进程在启动前写好脚本并注入。远端主机上的 shell 经 `ssh` 启动：脚本由
//! 本机的 winc 经已有的连接写到那台主机上服务程序安装目录下的 `shell`（默认为 [`REMOTE_DIR`]），
//! 终端里的 `ssh` 运行 [`remote_command`] 给出的命令，由其中的启动脚本按用户的登录 shell 注入。

use std::borrow::Cow;

/// zsh 的启动脚本：`.zshenv` 把 `ZDOTDIR` 恢复成用户原来的值，`winc.zsh` 安装钩子。
pub const ZSH: &[(&str, &str)] = &[
    ("zsh/.zshenv", include_str!("../shell/zshenv.zsh")),
    ("zsh/winc.zsh", include_str!("../shell/winc.zsh")),
];
/// bash 的启动脚本，由 `--rcfile` 读入。
pub const BASH: &[(&str, &str)] = &[("bash/winc.bash", include_str!("../shell/winc.bash"))];
/// fish 的启动脚本，放在 `vendor_conf.d` 里由 fish 自动读入。
pub const FISH: &[(&str, &str)] = &[(
    "fish/fish/vendor_conf.d/winc.fish",
    include_str!("../shell/winc.fish"),
)];
/// Python 环境的加载脚本：在用户配置读完后调整环境，并提供 `deactivate`。
pub const PYTHON: &[(&str, &str)] = &[
    ("python.sh", include_str!("../shell/python.sh")),
    ("python.fish", include_str!("../shell/python.fish")),
];
/// 按用户的登录 shell 设置环境变量和参数、启动它并注入上面各脚本的脚本；第一个参数是脚本所在
/// 的目录。用于 WSL 发行版和远端主机。
pub const LAUNCH: &[(&str, &str)] = &[("wsl.sh", include_str!("../shell/wsl.sh"))];
/// Bash 和 Zsh 共用的远端打开命令。
const REMOTE_OPEN: &[(&str, &str)] = &[("winc-open.sh", include_str!("../shell/winc-open.sh"))];

/// 远端主机上默认放集成脚本的目录，相对于用户的主目录：服务程序安装目录下的 `shell`。
pub const REMOTE_DIR: &str = ".forge-server/shell";

/// 把 shell 集成脚本写到远端：第一个参数是服务程序的安装目录，其后是成对的相对路径和内容。
/// 默认目录和相对目录按登录时的主目录解释。成功后返回脚本目录的绝对路径，供切换到项目目录后
/// 启动 shell 使用。每次写到独立的临时文件再改名，多个客户端可以同时连接。
pub const REMOTE_INSTALL: &str = concat!(
    r#"umask 077; case $1 in "") d=$HOME/.forge-server ;; "~/"*) d=$HOME/${1#"~/"} ;; "#,
    r#"/*|[A-Za-z]:/*) d=$1 ;; *) d=$HOME/$1 ;; esac; d=$d/shell; shift; "#,
    r#"while [ $# -gt 1 ]; do f=$d/$1; tmp=$f.new.$$; "#,
    r#"mkdir -p "${f%/*}" && (set -C; printf %s "$2" > "$tmp") || exit 1; "#,
    r#"mv -f "$tmp" "$f" || { rm -f "$tmp"; exit 1; }; shift 2; done; printf %s "$d""#,
);

/// [`remote_command`] 中代表随机数的记号：辅助进程启动终端之前把它换成为这个终端生成的
/// 随机数，脚本报告命令行时附带它。
pub const REMOTE_NONCE: &str = "@WINC_NONCE@";

/// `sh -c` 的参数依次为脚本目录、提示符开关、Python 环境（开关或环境的目录）、指定的
/// shell、远端打开开关和随机数。随机数必须放在最后，以免辅助进程误替换目录或程序名中的相同记号。
const REMOTE_START: &str = concat!(
    r#"[ -n "$4" ] && export SHELL=$4; d=$1; "#,
    r#"[ -r "$d/wsl.sh" ] && "#,
    r#"{ [ "$2" = 0 ] && export WINC_PROMPT=0; "#,
    r#"case $3 in 0) export WINC_PYTHON=0 ;; 1) ;; "#,
    r#""~"*) export WINC_PYTHON_ENV="$HOME${3#"~"}" ;; *) export WINC_PYTHON_ENV="$3" ;; esac; "#,
    r#"WINC_NONCE=$6 WINC_REMOTE_OPEN=$5 exec sh "$d/wsl.sh" "$d"; }; "#,
    r#"exec "${SHELL:-/bin/sh}" -l"#,
);

/// 返回脚本 `content` 写出去的内容：换行符统一为 LF，已是 LF 时不复制。
///
/// `include_str!` 内嵌的是检出时的字节，Windows 上 `core.autocrlf=true` 时检出为 CRLF，而读
/// 这些脚本的 shell（WSL、远端主机上的 `sh`、dash）把回车当作词的一部分，`case … in` 会解析
/// 失败。仓库的 `.gitattributes` 已让这些脚本总以 LF 检出，这里兜住规则之前的检出。
pub fn unix_lines(content: &str) -> Cow<'_, str> {
    match content.contains('\r') {
        true => Cow::Owned(content.replace("\r\n", "\n")),
        false => Cow::Borrowed(content),
    }
}

/// 返回远端主机上各个集成脚本的相对路径和内容（换行符为 LF，见 [`unix_lines`]），写到那台
/// 主机上服务程序安装目录下的 `shell`（默认为 [`REMOTE_DIR`]）之下。
pub fn remote() -> impl Iterator<Item = (&'static str, Cow<'static, str>)> {
    [ZSH, BASH, FISH, PYTHON, LAUNCH, REMOTE_OPEN]
        .into_iter()
        .flatten()
        .map(|&(name, content)| (name, unix_lines(content)))
}

/// 返回在远端启动带集成的登录 shell 的命令，接在 `cd '目录' &&` 之后交给 `ssh`；`prompt` 为
/// 假时不换提示符，`python` 为 `0` 时不加载 Python 环境、为 `1` 时加载启动目录中的，其他值是
/// 要加载的环境在那台主机上的目录（`~/` 开头的从主目录算起），`shell` 是要启动的 shell 在那台主机上
/// 的路径（`None` 是用户的登录 shell），`remote_open` 控制是否提供远端打开命令，`dir` 是
/// [`REMOTE_INSTALL`] 返回的脚本目录。[`REMOTE_NONCE`] 由辅助进程替换。
pub fn remote_command(
    prompt: bool,
    python: &str,
    shell: Option<&str>,
    remote_open: bool,
    dir: &str,
) -> String {
    let prompt = u8::from(prompt);
    let python = single_quoted(python);
    let shell = single_quoted(shell.unwrap_or_default());
    let remote_open = u8::from(remote_open);
    let dir = single_quoted(dir);
    format!(
        "exec sh -c '{REMOTE_START}' winc {dir} {prompt} {python} {shell} {remote_open} {REMOTE_NONCE}"
    )
}

/// 判断启动命令是否含有 [`remote_command`] 生成的集成脚本和末尾待替换的随机数。
pub fn is_remote_command(command: &[u8]) -> bool {
    command.ends_with(REMOTE_NONCE.as_bytes())
        && command
            .windows(REMOTE_START.len())
            .any(|part| part == REMOTE_START.as_bytes())
}

/// 把 `text` 包在单引号里，其中的单引号写成 `'\''`：各种登录 shell 都按字面处理。
pub fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_command_survives_any_login_shell() {
        // 整个脚本包在单引号里：其中不能有单引号；`!` 在 tcsh 的单引号里仍然引出历史。
        assert!(!REMOTE_START.contains(['\'', '!', '\n']));
        let command = remote_command(false, "1", None, true, "/srv/shell");
        assert!(command.ends_with("' winc '/srv/shell' 0 '1' '' 1 @WINC_NONCE@"));
        let chosen = remote_command(true, "0", Some("/it's/fish"), false, "/it's/@WINC_NONCE@");
        assert!(
            chosen
                .ends_with(r"' winc '/it'\''s/@WINC_NONCE@' 1 '0' '/it'\''s/fish' 0 @WINC_NONCE@")
        );
        let names: Vec<_> = remote().map(|(name, _)| name).collect();
        assert!(names.contains(&"wsl.sh") && names.contains(&"zsh/.zshenv"));
        assert!(names.contains(&"winc-open.sh"));
        assert_eq!(names.len(), 8);
    }

    /// 集成脚本写到服务程序安装目录下的 `shell`：目录留空时是 `~/.forge-server`，`~/` 开头的
    /// 和其他相对目录从主目录算起，绝对路径原样使用。
    #[cfg(unix)]
    #[test]
    fn scripts_are_installed_under_the_server_directory() {
        let home = std::env::temp_dir().join(format!("winc-scripts-{}", std::process::id()));
        let absolute = home.join("opt/it's here");
        std::fs::create_dir_all(&home).unwrap();
        let cases = [
            ("", home.join(REMOTE_DIR)),
            ("relative", home.join("relative/shell")),
            (
                "~/.local/share/winc-server",
                home.join(".local/share/winc-server/shell"),
            ),
            (absolute.to_str().unwrap(), absolute.join("shell")),
        ];
        for (root, folder) in cases {
            let output = std::process::Command::new("sh")
                .args(["-c", REMOTE_INSTALL, "winc", root, "zsh/.zshenv", "content"])
                .env("HOME", &home)
                .output()
                .unwrap();
            assert!(output.status.success(), "{root}");
            assert_eq!(output.stdout, folder.as_os_str().as_encoded_bytes());
            let written = std::fs::read_to_string(folder.join("zsh/.zshenv"));
            assert_eq!(written.as_deref().ok(), Some("content"), "{root}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
