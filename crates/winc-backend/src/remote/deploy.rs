//! 部署：在一条连接上确认远端主机有与本机一致的服务进程，没有时上传，然后启动它。
//!
//! 连接的子进程先在远端运行一段引导脚本：报告主机的系统和架构，在上传目录中查找对应的服务
//! 进程，缺少时从标准输入接收并保存，最后以服务进程替换自身。此后同一对标准输入输出上就是
//! 请求和应答，不需要第二次登录。
//!
//! 交给远端登录 shell 的命令行只有几个普通的词，脚本本身经标准输入交给 `sh -s`：远端的登录
//! shell 可能是 csh、fish，在 Windows 主机上是 cmd 或 PowerShell，它们对引号、`<`、`|`、`&` 的
//! 解释各不相同。命令行开头的 `echo` 同时用来认出 Windows 主机（见 [`PROBE`]）。
//!
//! 登录 shell 是 cmd 或 PowerShell 的 Windows 主机上没有 `sh`：认出之后改用另一条命令再登录
//! 一次（见 [`Deploy::windows_ssh_command`]），由 PowerShell 运行同样步骤的脚本。在 Windows 主机
//! 上用 Git Bash 等登录时运行原来的脚本，系统名归为 `Windows-<架构>`。
//!
//! 服务进程保存在 `<上传目录>/<内容摘要>/winc-server`（Windows 主机上加 `.exe`）：不同版本、不同
//! 架构的程序摘要不同，互不覆盖。每次连接只保留用上的这一个版本，其余的随即删除（macOS 和
//! Windows 主机上仍在运行的除外）。上传中断（例如连接被结束）留下的临时文件也在连接时删除。
//!
//! 登录阶段没有时限（可能在等待用户输入密码）；远端要求上传之后，长时间没有进展就结束连接并
//! 报告超时（见 [`UPLOAD_STALL`]）。

use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::{Connection, Host, Shell, Ssh, quote, ssh};
use crate::Target;

/// 引导脚本，经标准输入交给远端的 `sh -s` 运行。参数依次是上传目录，以及每个服务进程的系统、
/// 摘要和字节数。
///
/// 脚本写成一行：`sh` 读完一整行才开始执行，此后才上传程序，上传的内容不会被 `sh` 当作脚本
/// 读走。输出的每一行以 `winc:` 开头，与登录脚本的输出区分；先报告主机的系统。上传的内容先写入
/// 临时文件 `winc-server.<进程号>`，字节数相符后才改名；已有程序的字节数与本机的不符时重新
/// 上传。上传时只让用户自己访问文件，之后恢复原来的 `umask`，服务进程启动的终端和命令沿用它。
/// 主目录不可用时上传到 `/tmp` 中名字固定的目录，任何用户都可能先建好它：不属于用户自己或是
/// 符号链接时不使用，直接失败。
/// 启动前清理上传目录中名字是小写十六进制摘要的子目录，其余内容不动：删除其中进程号已不
/// 存在的临时文件（正在进行的上传不受影响）；其他版本的子目录中只有服务进程时删除它，再删除变空
/// 的子目录。只删文件和空目录，不递归。macOS 上保留正在运行的其他版本，服务进程要用自己的程序
/// 文件再次启动自身，那里没有 Linux 的 `/proc` 可以代替已删除的文件。
const SCRIPT: &str = concat!(
    "dir=$1; shift; sys=$(uname -s)-$(uname -m); digest=; x=; ",
    "case $sys in MINGW*|MSYS*|CYGWIN*) sys=Windows-$(uname -m); x=.exe ;; esac; ",
    "echo \"winc:host $sys\"; ",
    "while [ $# -ge 3 ]; do ",
    "if [ \"$1\" = \"$sys\" ]; then digest=$2; size=$3; fi; shift 3; ",
    "done; ",
    "if [ -z \"$digest\" ]; then echo \"winc:unsupported $sys\"; exit 0; fi; ",
    "case $dir in ",
    "\"\") if [ -n \"$HOME\" ] && [ \"$HOME\" != \"/\" ] && [ -w \"$HOME\" ]; then dir=$HOME/.forge-server; else dir=/tmp/.forge-server-$(id -u); ",
    "mkdir -m 700 \"$dir\" 2>/dev/null; ",
    "if [ -L \"$dir\" ] || [ ! -d \"$dir\" ] || [ ! -O \"$dir\" ] || ! chmod 700 \"$dir\"; then ",
    "echo \"$dir is not a directory of the current user\" >&2; echo \"winc:failed\"; exit 1; fi; fi ;; ",
    "\"~/\"*) dir=$HOME/${dir#\"~/\"} ;; ",
    "esac; ",
    "bin=$dir/$digest/winc-server$x; ",
    "if [ ! -x \"$bin\" ] || [ $(wc -c < \"$bin\") -ne \"$size\" ]; then ",
    "echo \"winc:need $sys\"; mask=$(umask); umask 077; ",
    "mkdir -p \"$dir/$digest\" && tmp=$bin.$$ && head -c \"$size\" > \"$tmp\" && ",
    "[ $(wc -c < \"$tmp\") -eq \"$size\" ] && chmod 700 \"$tmp\" && mv -f \"$tmp\" \"$bin\" || ",
    "{ rm -f \"$tmp\"; echo \"winc:failed\"; exit 1; }; ",
    "umask \"$mask\"; fi; ",
    "for old in \"$dir\"/*; do name=${old##*/}; ",
    "rest=$(printf %s \"$name\" | tr -d 0-9a-f); ",
    "[ -n \"$name\" ] && [ -z \"$rest\" ] || continue; ",
    "for tmp in \"$old/winc-server$x\".*; do pid=${tmp##*.}; ",
    "case $pid in \"\"|*[!0-9]*) continue ;; esac; ",
    "kill -0 \"$pid\" || rm -f \"$tmp\"; ",
    "done; ",
    "[ \"$name\" = \"$digest\" ] && continue; ",
    "case $sys in Darwin-*) ps -Axwwo comm= | grep -qxF \"$old/winc-server\" && continue ;; esac; ",
    "[ \"$(ls -A \"$old\")\" = winc-server$x ] && rm -f \"$old/winc-server$x\"; ",
    "rmdir \"$old\"; ",
    "done 2>/dev/null; ",
    "echo \"winc:ready\"; exec \"$bin\"",
);

/// 脚本输出行的前缀。
const MARKER: &[u8] = b"winc:";

/// 命令行开头输出的一行，在各种 shell 中样子不同，据此在启动 `sh` 之前认出 Windows 主机：
/// POSIX 的 shell（含 csh、fish）原样输出一行 `winc:os=%OS% winc:ps`；cmd 展开 `%OS%`，输出
/// `winc:os=Windows_NT …`（`;` 不是 cmd 的分隔符，整行都是 `echo` 的内容，不会运行 `sh`）；
/// PowerShell 把两个参数各输出一行，第二行是 `winc:ps`。
const PROBE: [&str; 3] = ["echo", "winc:os=%OS%", "winc:ps;"];

/// 等到脚本的一行输出之前，至多跳过的字节数（64 KiB）。
///
/// 登录脚本可能先输出若干行问候语；超过这个数量仍没有脚本的输出，判定对端没有运行脚本，
/// 不再继续读取。
const PREAMBLE_MAX: usize = 64 << 10;

/// 保留的错误输出的字节数（4 KiB）：`ssh` 和脚本的错误是若干行文字，只保留末尾的部分。
const MESSAGE_MAX: usize = 4 << 10;

/// 子进程结束后等待其错误输出读完的最长时间。
///
/// 错误输出通常随子进程结束而关闭；`ssh` 留在后台的共用连接进程可能继续持有它，不能无限等待。
const MESSAGE_WAIT: Duration = Duration::from_millis(500);

/// 远端要求上传之后，允许连接没有进展的最长时间（60 秒）。
///
/// 进展是 `ssh` 接收了一段程序的内容（见 [`SEND_CHUNK`]）；读到脚本的下一行时上传阶段结束。
/// 程序只有 2 到 3 MB，正常时内容持续送出，传完后远端保存并报告启动只需几秒；Windows 上安全
/// 软件检查新程序可能再用去十几秒。超过这个时间判定上传卡住：结束连接并报告超时，不让用户一直
/// 等待。
const UPLOAD_STALL: Duration = Duration::from_secs(60);

/// 上传时每次写入的最大字节数（64 KiB，常见的管道缓冲区大小）：一次写入整个程序会阻塞到全部
/// 送出，期间看不到进展。
const SEND_CHUNK: usize = 64 << 10;

/// 取出服务进程内容的函数：远端缺少这一版本、要求上传时才调用；失败时返回给用户看的原因。
pub type Fetch = Arc<dyn Fn() -> Result<Vec<u8>, String> + Send + Sync>;

/// 一个系统上的服务进程。
///
/// 连接时只用到系统、摘要和字节数；内容在远端要求上传时才取出（见 [`Program::fetch`]），远端
/// 已有这一版本时不读取。
#[derive(Clone)]
pub struct Program {
    /// 系统和架构，写法是远端 `uname -s` 与 `uname -m` 的输出以 `-` 相连，例如 `Linux-x86_64`。
    pub system: String,
    /// 内容的摘要，小写十六进制；用作远端的目录名。
    pub digest: String,
    /// 程序的字节数。
    pub size: u64,
    /// 取出程序的内容；取出的字节数须为 [`Program::size`]。
    pub fetch: Fetch,
}

impl Program {
    /// 内容已经在内存中的程序。
    pub fn with_content(system: String, digest: String, content: Vec<u8>) -> Self {
        let size = content.len() as u64;
        let content = Arc::new(content);
        Self {
            system,
            digest,
            size,
            fetch: Arc::new(move || Ok(content.to_vec())),
        }
    }
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program")
            .field("system", &self.system)
            .field("digest", &self.digest)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// 部署所需的全部内容。
#[derive(Clone, Debug, Default)]
pub struct Deploy {
    /// 远端的上传目录；空表示 `~/.forge-server`，以 `~/` 开头的相对于远端的主目录。
    pub dir: String,
    /// 各个系统上的服务进程。
    pub programs: Vec<Program>,
}

impl Deploy {
    /// 返回运行引导脚本的命令（`sh -s -- …`），每个元素是一个参数；脚本经标准输入送达（见
    /// [`Connection::deploy`]）。
    ///
    /// # Errors
    ///
    /// 上传目录含反斜杠或控制字符、系统名含空白，或摘要不是小写十六进制时返回
    /// [`io::ErrorKind::InvalidInput`]：这些内容会成为远端命令的参数和目录名。
    pub fn command(&self) -> io::Result<Vec<String>> {
        let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, what.to_owned());
        if self.dir.chars().any(|c| c == '\\' || c.is_control()) {
            return Err(invalid("server directory has unsupported characters"));
        }
        let mut words = vec!["sh".to_owned(), "-s".to_owned(), "--".to_owned()];
        words.push(self.dir.clone());
        for program in &self.programs {
            let system = &program.system;
            if system.is_empty() || !system.chars().all(|c| c.is_ascii_graphic() && c != '\\') {
                return Err(invalid("system name has unsupported characters"));
            }
            let digest = &program.digest;
            if digest.is_empty()
                || !digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(invalid("digest is not lowercase hexadecimal"));
            }
            words.extend([system.clone(), digest.clone(), program.size.to_string()]);
        }
        Ok(words)
    }

    /// 返回经 `ssh` 连接 `target` 并运行引导命令的命令。
    ///
    /// `ssh` 的参数与 [`ssh_command`](super::ssh_command) 相同。远端登录 shell 收到的命令行
    /// 先报告远端的系统（Windows 主机在此就能认出），接着是引导命令：命令名和选项都是普通的词，
    /// 不加引号（PowerShell 不把带引号的词当作命令运行）；其余参数各自加上单引号。
    ///
    /// # Errors
    ///
    /// 同 [`Deploy::command`]。
    pub fn ssh_command(&self, target: &Target, options: Ssh) -> io::Result<Command> {
        let words = self.command()?;
        if let Some((container, host)) = target.container() {
            return Ok(super::docker::deploy_command(
                container,
                host.as_ref(),
                options,
                &words,
            ));
        }
        if let Some(distro) = target.distro() {
            return Ok(super::wsl::deploy_command(distro, &words));
        }
        let (program, values) = words.split_at(3);
        let mut command = ssh(target, options);
        command.args(PROBE).args(program);
        command.args(values.iter().map(|word| quote(word)));
        Ok(command)
    }
}

impl Deploy {
    /// 返回在登录 shell 为 cmd 或 PowerShell 的 Windows 主机上运行引导脚本的命令：经 `ssh` 连接
    /// `target`，由 PowerShell 运行与引导脚本同样步骤的脚本，参数与 [`Deploy::ssh_command`] 相同。
    ///
    /// 脚本编码在 `-EncodedCommand` 中，命令行只有普通的词，cmd 和 PowerShell 都按原样传给
    /// `powershell`。标准输入留给上传的程序和此后的请求：`-InputFormat None` 使 PowerShell 不把
    /// 重定向的标准输入当作管道的输入读走，否则它与脚本、服务进程争读同一份输入，上传的内容收不
    /// 全，请求也会丢失。
    ///
    /// # Errors
    ///
    /// 同 [`Deploy::command`]。
    pub fn windows_ssh_command(&self, target: &Target, options: Ssh) -> io::Result<Command> {
        // 与引导脚本相同的检查。
        self.command()?;
        let script = self.windows_script();
        let mut command = ssh(target, options);
        command
            .args(["powershell", "-NoLogo", "-NoProfile", "-NonInteractive"])
            .args([
                "-InputFormat",
                "None",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
            ])
            .arg(encode_powershell(&script));
        Ok(command)
    }

    /// 返回填好上传目录和各个 Windows 服务进程的 [`WINDOWS_SCRIPT`]。
    fn windows_script(&self) -> String {
        let quoted = |text: &str| format!("'{}'", text.replace('\'', "''"));
        let dir = match self.dir.as_str() {
            "" => "(Join-Path $HOME '.forge-server')".to_owned(),
            dir => match dir.strip_prefix("~/") {
                Some(rest) => format!("(Join-Path $HOME {})", quoted(rest)),
                None => quoted(dir),
            },
        };
        let programs: Vec<String> = (self.programs.iter())
            .filter(|program| program.system.starts_with("Windows-"))
            .map(|program| {
                let (system, digest) = (quoted(&program.system), quoted(&program.digest));
                format!("{system}=@({digest},{})", program.size)
            })
            .collect();
        WINDOWS_SCRIPT
            .replace("@DIR@", &dir)
            .replace("@PROGRAMS@", &programs.join(";"))
    }
}

/// Windows 主机上的引导脚本，由 PowerShell 运行，步骤与 [`SCRIPT`] 相同：报告系统，缺少服务
/// 进程时从标准输入接收，清理上传目录（规则相同），最后启动服务进程并等它退出。
///
/// `@DIR@` 是上传目录的表达式，`@PROGRAMS@` 是系统名到摘要和字节数的表。输出直接写到标准输出的
/// 字节流：经 PowerShell 的输出会被转换编码、加上 CRLF。服务进程不经 PowerShell 的管道启动，
/// 继承标准输入输出，请求和应答的字节原样传递。
///
/// 上传的程序经标准输入的原始句柄读取：OpenSSH 的服务端以重叠方式创建标准输入的管道，
/// `[Console]::OpenStandardInput()` 按同步方式读取这种管道时等不到内容。句柄先按异步方式打开，
/// 不是重叠方式创建的（例如其他实现的服务端）时改按同步方式。
const WINDOWS_SCRIPT: &str = r#"$ErrorActionPreference='Stop'
$out=[Console]::OpenStandardOutput()
function Say($t){$b=[Text.Encoding]::UTF8.GetBytes("winc:$t`n");$out.Write($b,0,$b.Length);$out.Flush()}
$a=switch($env:PROCESSOR_ARCHITECTURE){'AMD64'{'x86_64'}'ARM64'{'aarch64'}default{$env:PROCESSOR_ARCHITECTURE}}
$sys="Windows-$a"
Say "host $sys"
$p=@{@PROGRAMS@}[$sys]
if(-not $p){Say "unsupported $sys";exit 0}
$d=@DIR@
$bin=Join-Path (Join-Path $d $p[0]) 'winc-server.exe'
if(-not(Test-Path -LiteralPath $bin) -or (Get-Item -LiteralPath $bin).Length -ne $p[1]){
Say "need $sys"
$tmp="$bin.$PID"
try{
New-Item -ItemType Directory -Force -Path (Split-Path $bin)|Out-Null
Add-Type -Namespace Winc -Name Std -MemberDefinition '[DllImport("kernel32.dll")]public static extern IntPtr GetStdHandle(int n);'
$h=New-Object Microsoft.Win32.SafeHandles.SafeFileHandle -ArgumentList ([Winc.Std]::GetStdHandle(-10)),$false
try{$in=New-Object IO.FileStream -ArgumentList $h,([IO.FileAccess]::Read),65536,$true}catch{$in=New-Object IO.FileStream -ArgumentList $h,([IO.FileAccess]::Read),65536,$false}
$f=[IO.File]::Create($tmp);$buf=New-Object byte[] 65536;$left=[long]$p[1]
while($left -gt 0){$n=$in.Read($buf,0,[int][Math]::Min($buf.Length,$left));if($n -le 0){break};$f.Write($buf,0,$n);$left-=$n}
$f.Close()
if($left -ne 0){throw 'short'}
Move-Item -Force -LiteralPath $tmp -Destination $bin
}catch{if($f){$f.Dispose()};Remove-Item -Force -LiteralPath $tmp -ErrorAction SilentlyContinue;Say 'failed';exit 1}
}
$live=@(Get-Process).Id
Get-ChildItem -LiteralPath $d -Directory -ErrorAction SilentlyContinue|Where-Object{$_.Name -cmatch '^[0-9a-f]+$'}|ForEach-Object{
Get-ChildItem -LiteralPath $_.FullName -File -Force -ErrorAction SilentlyContinue|Where-Object{$_.Name -cmatch '^winc-server\.exe\.(\d+)$' -and $live -notcontains $Matches[1]}|Remove-Item -Force -ErrorAction SilentlyContinue
if($_.Name -ne $p[0]){$i=@(Get-ChildItem -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue);if($i.Count -eq 1 -and $i[0].Name -eq 'winc-server.exe'){Remove-Item -Force -LiteralPath $i[0].FullName -ErrorAction SilentlyContinue};try{[IO.Directory]::Delete($_.FullName)}catch{}}
}
Say 'ready'
$s=New-Object Diagnostics.ProcessStartInfo $bin
$s.UseShellExecute=$false
$r=[Diagnostics.Process]::Start($s)
$r.WaitForExit()
exit $r.ExitCode
"#;

/// 返回 PowerShell 接受的 UTF-16LE 命令编码。
pub fn encode_powershell(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64(&bytes)
}

/// 返回 `bytes` 的 Base64 编码（标准字母表，补齐 `=`），PowerShell 的 `-EncodedCommand` 用。
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, &b)| acc | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[(group >> (18 - 6 * i) & 0x3f) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// 建立连接失败的原因。
#[derive(Debug)]
pub enum ConnectError {
    /// 远端主机的系统或架构没有对应的服务进程；内容是远端报告的系统名。
    Unsupported(String),
    /// 远端是登录 shell 为 cmd 或 PowerShell 的 Windows 主机：改用
    /// [`Deploy::windows_ssh_command`] 的命令，经 [`Connection::deploy_windows`] 再连接一次。
    Windows(Shell),
    /// 子进程没有启动服务进程就结束了，例如登录失败或无法写入上传目录；内容是它的错误输出，
    /// 可能为空。
    Failed(String),
    /// 没能取出要上传的服务进程（例如下载失败）；内容是给用户看的原因，取出的内容不对时为空。
    Fetch(String),
    /// 远端要求上传之后，连接 60 秒没有进展：上传卡住，连接已结束。
    TimedOut,
    /// 无法启动子进程，或启动服务进程后交换协议版本失败。
    Io(io::Error),
    /// 调用方中止了连接（见 [`Abort`]）。
    Aborted,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(system) => write!(f, "unsupported remote system: {system}"),
            Self::Windows(_) => f.write_str("the remote host runs Windows"),
            Self::Fetch(reason) => write!(f, "cannot get the server program: {reason}"),
            Self::Failed(message) if message.is_empty() => f.write_str("connection failed"),
            Self::Failed(message) => f.write_str(message),
            Self::TimedOut => f.write_str("installing the server program timed out"),
            Self::Io(error) => error.fmt(f),
            Self::Aborted => f.write_str("connection aborted"),
        }
    }
}

impl std::error::Error for ConnectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Unsupported(_)
            | Self::Windows(_)
            | Self::Failed(_)
            | Self::Fetch(_)
            | Self::TimedOut
            | Self::Aborted => None,
        }
    }
}

impl From<io::Error> for ConnectError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// 中止正在进行的连接：结束承载它的子进程，[`Connection::deploy`] 随即返回
/// [`ConnectError::Aborted`]。可以在连接开始之前、进行当中或结束之后调用，可以调用多次。
///
/// 连接建立之后仍然有效：调用方在连接上还有收尾的请求（例如取得目录的路径）时，中止使连接
/// 断开，这些请求随即失败。调用方用完之后丢弃它，连接此后不再受它影响。
#[derive(Clone, Default)]
pub struct Abort(Arc<Mutex<Aborting>>);

impl std::fmt::Debug for Abort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Abort").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Aborting {
    aborted: bool,
    /// 引导阶段的子进程；服务进程启动后交给连接。
    child: Option<Child>,
    /// 服务进程启动之后的连接。
    link: Option<Arc<super::Link>>,
}

impl Abort {
    /// 中止连接：引导阶段结束子进程，之后断开连接。
    pub fn abort(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.aborted = true;
        if let Some(mut child) = state.child.take() {
            abandon(&mut child);
        }
        if let Some(link) = state.link.take() {
            link.kill();
        }
    }

    /// 是否已中止。
    pub fn is_aborted(&self) -> bool {
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).aborted
    }

    /// 交出子进程；已被中止（子进程已结束）时返回 `None`。
    fn take(&self) -> Option<Child> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.child.take().filter(|_| !state.aborted)
    }

    /// 结束引导阶段的子进程，但不算作中止：子进程留待 [`Abort::take`] 交出，读写随即失败，由
    /// 调用方说明原因。
    fn kill(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = state.child.as_mut() {
            abandon(child);
        }
    }

    /// 结束并回收子进程。
    fn end(&self) {
        let child = (self.0.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .child
            .take();
        if let Some(mut child) = child {
            abandon(&mut child);
        }
    }
}

impl Connection {
    /// 启动 `command` 作为连接，由它运行 `deploy` 的引导命令（见 [`Deploy::ssh_command`]）：
    /// 把引导脚本写进它的标准输入，按需上传服务进程，并与启动后的服务进程交换协议版本。
    ///
    /// `command` 的标准输入输出接到本进程；标准错误只用于在失败时说明原因。登录阶段没有时限
    /// （可能在等待用户输入），调用方用 `abort` 中止；远端要求上传之后，连接 60 秒没有进展时
    /// 返回 [`ConnectError::TimedOut`]。
    ///
    /// # Errors
    ///
    /// 见 [`ConnectError`]。失败时子进程已经结束。
    pub fn deploy(command: Command, deploy: &Deploy, abort: &Abort) -> Result<Self, ConnectError> {
        Self::deploy_reporting(command, deploy, abort, &|_| {})
    }

    /// 同 [`Connection::deploy`]，并在进入登录之后的各个阶段时调用 `report`（在调用本函数的
    /// 线程上）。
    ///
    /// # Errors
    ///
    /// 见 [`ConnectError`]。失败时子进程已经结束。
    pub fn deploy_reporting(
        command: Command,
        deploy: &Deploy,
        abort: &Abort,
        report: &dyn Fn(Stage),
    ) -> Result<Self, ConnectError> {
        Self::start(command, deploy, abort, report, None)
    }

    /// 同 [`Connection::deploy_reporting`]，`command` 是 [`Deploy::windows_ssh_command`] 给出的
    /// 命令：远端已知是登录 shell 为 `shell` 的 Windows 主机，引导脚本在命令行中，不经标准输入。
    ///
    /// # Errors
    ///
    /// 见 [`ConnectError`]。失败时子进程已经结束。
    pub fn deploy_windows(
        command: Command,
        deploy: &Deploy,
        shell: Shell,
        abort: &Abort,
        report: &dyn Fn(Stage),
    ) -> Result<Self, ConnectError> {
        Self::start(command, deploy, abort, report, Some(shell))
    }

    /// 启动 `command` 并完成引导；`windows` 为 `Some` 时远端是登录 shell 为该种类的 Windows 主机。
    fn start(
        mut command: Command,
        deploy: &Deploy,
        abort: &Abort,
        report: &dyn Fn(Stage),
        windows: Option<Shell>,
    ) -> Result<Self, ConnectError> {
        // 自成一个进程组：中止时连同它启动的进程一起结束（见 `abandon`）。
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let wsl = command.get_program() == "wsl.exe";
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let streams = (child.stdout.take(), child.stdin.take(), child.stderr.take());
        {
            let mut state = abort.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.aborted {
                abandon(&mut child);
                return Err(ConnectError::Aborted);
            }
            state.child = Some(child);
        }
        let (Some(input), Some(mut output), Some(errors)) = streams else {
            abort.end();
            return Err(io::Error::other("connection has no standard streams").into());
        };
        let errors = Messages::collect(errors);
        let mut input = BufReader::new(input);

        let watch = Watch::new(abort);
        let report = |stage: Stage| {
            // 取出程序（可能要下载）不算上传卡住：看守从开始上传时才计时。
            match stage {
                Stage::Fetching => {}
                Stage::Uploading => watch.arm(),
                Stage::Starting => watch.disarm(),
            }
            report(stage);
        };
        let mut sending = Beating {
            inner: &mut output,
            watch: &watch,
        };
        let mut kept = Kept {
            inner: &mut input,
            tail: Vec::new(),
        };
        let step = match windows {
            None => bootstrap(&mut kept, &mut sending, deploy, &report),
            Some(shell) => read_line(&mut kept).and_then(|line| {
                let step = follow(line, &mut kept, &mut sending, deploy, &report)?;
                // 脚本报告的是 Windows 的系统名；登录 shell 由调用方给出。
                Ok(match step {
                    Step::Ready(_, arch) => Step::Ready(Host::Windows(shell), arch),
                    other => other,
                })
            }),
        };
        let printed = kept.tail;
        let Some(child) = abort.take() else {
            return Err(ConnectError::Aborted);
        };
        let mut child = child;
        let (host, arch) = match step {
            Ok(Step::Ready(host, arch)) => (host, arch),
            Ok(Step::Unsupported(system)) => {
                abandon(&mut child);
                return Err(ConnectError::Unsupported(system));
            }
            Ok(Step::Windows(shell)) => {
                abandon(&mut child);
                return Err(ConnectError::Windows(shell));
            }
            Ok(Step::FetchFailed(reason)) => {
                abandon(&mut child);
                return Err(ConnectError::Fetch(reason));
            }
            // 读写失败也是因为子进程结束了：上传卡住时由看守结束，否则原因在它的错误输出中。
            Ok(Step::Ended) | Err(_) => {
                drop(output);
                abandon(&mut child);
                if watch.fired() {
                    return Err(ConnectError::TimedOut);
                }
                let mut reason = errors.wait();
                // `wsl.exe` 把自身的错误写到标准输出，错误输出中只有警告。
                if wsl {
                    reason = format!("{}\n{reason}", unmarked(&printed));
                }
                return Err(ConnectError::Failed(reason.trim().to_owned()));
            }
        };
        // 引导阶段已读入缓冲区的内容属于服务进程的应答，连同缓冲区一起交出。
        let mut connection = Self::attach(input, output, Some(child));
        connection.host = host;
        connection.arch = arch;
        {
            let mut state = abort.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.aborted {
                return Err(ConnectError::Aborted);
            }
            state.link = Some(Arc::clone(&connection.link));
        }
        match connection.hello() {
            Ok(()) => Ok(connection),
            Err(_) if abort.is_aborted() => Err(ConnectError::Aborted),
            // 看守恰在报告启动的同时结束了子进程。
            Err(_) if watch.fired() => Err(ConnectError::TimedOut),
            // 服务进程没能启动（例如目录不允许执行）：原因在错误输出中，握手的错误只是结果。
            Err(error) => Err(match errors.wait() {
                reason if reason.is_empty() => ConnectError::Io(error),
                reason => ConnectError::Failed(reason),
            }),
        }
    }
}

/// 连接在登录之后经过的阶段；此前是建立网络连接和登录，由 `ssh` 进行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// 远端没有这一版本的服务进程，正在取出要上传的程序（本机没有时下载）。
    Fetching,
    /// 远端没有这一版本的服务进程，正在上传。
    Uploading,
    /// 服务进程即将启动，随后交换协议版本。
    Starting,
}

/// 引导阶段的结果。
enum Step {
    /// 服务进程即将启动。内容是主机的系统和登录 shell，以及处理器架构（见 [`arch_name`]）。
    Ready(Host, Option<&'static str>),
    /// 远端的系统没有对应的服务进程。
    Unsupported(String),
    /// 登录 shell 是 cmd 或 PowerShell 的 Windows 主机：要改用 [`Deploy::windows_ssh_command`]。
    Windows(Shell),
    /// 没能取出要上传的服务进程；内容是给用户看的原因，字节数不符时为空。
    FetchFailed(String),
    /// 脚本报告失败，或没有输出就结束了。
    Ended,
}

/// 把引导脚本交给远端的 `sh`，读取输出，在脚本要求时上传与远端系统对应的服务进程。
///
/// 先认出 [`PROBE`] 的输出：是 cmd 或 PowerShell 时不再等待，那里没有运行脚本的 `sh`。
fn bootstrap(
    input: &mut impl BufRead,
    output: &mut impl Write,
    deploy: &Deploy,
    report: &dyn Fn(Stage),
) -> io::Result<Step> {
    // 远端没有读取（例如登录失败）时写入失败，原因由错误输出说明。
    let _ = output
        .write_all(SCRIPT.as_bytes())
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.flush());
    let mut line = read_line(input)?;
    if let Some(probe) = line.as_deref().and_then(|line| line.strip_prefix("os=")) {
        if probe.starts_with("Windows_NT") {
            return Ok(Step::Windows(Shell::Cmd));
        }
        line = read_line(input)?;
    }
    if line.as_deref() == Some("ps") {
        return Ok(Step::Windows(Shell::PowerShell));
    }
    follow(line, input, output, deploy, report)
}

/// 从脚本输出的 `line` 起读到结束：记下主机的系统，在脚本要求时上传服务进程，直到它报告即将
/// 启动、系统不受支持或失败。
fn follow(
    mut line: Option<String>,
    input: &mut impl BufRead,
    output: &mut impl Write,
    deploy: &Deploy,
    report: &dyn Fn(Stage),
) -> io::Result<Step> {
    let (mut host, mut arch) = (Host::Unix, None);
    loop {
        let Some(text) = line.as_deref() else {
            return Ok(Step::Ended);
        };
        if let Some(system) = text.strip_prefix("host ") {
            let (name, machine) = system.split_once('-').unzip();
            host = match name {
                Some("Darwin") => Host::Macos,
                Some("Linux") => Host::Linux,
                Some("Windows") => Host::Windows(Shell::Posix),
                _ => Host::Unix,
            };
            arch = machine.and_then(arch_name);
        } else if let Some(system) = text.strip_prefix("need ") {
            // 脚本只会要求它在参数中找到的系统。
            let Some(program) = deploy.programs.iter().find(|p| p.system == system) else {
                return Ok(Step::Ended);
            };
            report(Stage::Fetching);
            let content = match (program.fetch)() {
                Ok(content) if content.len() as u64 == program.size => content,
                Ok(_) => return Ok(Step::FetchFailed(String::new())),
                Err(reason) => return Ok(Step::FetchFailed(reason)),
            };
            report(Stage::Uploading);
            // 脚本中途失败时不再读取，写入随之失败；原因由接下来的一行或错误输出说明。
            let _ = output.write_all(&content).and_then(|()| output.flush());
        } else if text == "ready" {
            report(Stage::Starting);
            return Ok(Step::Ready(host, arch));
        } else if let Some(system) = text.strip_prefix("unsupported ") {
            return Ok(Step::Unsupported(system.to_owned()));
        } else {
            return Ok(Step::Ended);
        }
        line = read_line(input)?;
    }
}

/// 把 `uname -m` 或 Windows 脚本报告的架构名换成 `std::env::consts::ARCH` 的写法，只认
/// `x86_64` 与 `aarch64` 两种。
fn arch_name(machine: &str) -> Option<&'static str> {
    match machine {
        "x86_64" | "amd64" => Some("x86_64"),
        "aarch64" | "arm64" => Some("aarch64"),
        _ => None,
    }
}

/// 读到脚本输出的下一行，返回去掉前缀后的内容；输出结束，或跳过的内容超过 [`PREAMBLE_MAX`]
/// 时返回 `None`。
fn read_line(input: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut budget = PREAMBLE_MAX;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = input
            .by_ref()
            .take(budget as u64)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(None);
        }
        budget -= read;
        if let Some(text) = line.strip_prefix(MARKER) {
            return Ok(Some(String::from_utf8_lossy(text).trim_end().to_owned()));
        }
    }
}

/// 引导阶段读取的标准输出，留下读过的末尾 [`MESSAGE_MAX`] 字节，用于说明失败的原因。
struct Kept<'a, R> {
    inner: &'a mut R,
    tail: Vec<u8>,
}

impl<R: BufRead> Read for Kept<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.fill_buf()?.read(buf)?;
        self.consume(read);
        Ok(read)
    }
}

impl<R: BufRead> BufRead for Kept<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        // 缓冲区中还有内容时 `fill_buf` 只返回它，不再读取。
        if amount > 0
            && let Ok(buffer) = self.inner.fill_buf()
        {
            self.tail.extend_from_slice(&buffer[..amount]);
            // 按偶数个字节截去，UTF-16 的内容不会错位。
            let excess = self.tail.len().saturating_sub(MESSAGE_MAX);
            self.tail.drain(..excess.next_multiple_of(2));
        }
        self.inner.consume(amount);
    }
}

/// 返回 `output` 中不属于引导脚本的各行。不支持 `WSL_UTF8` 的 `wsl.exe` 以 UTF-16 输出，含有
/// NUL 时按 UTF-16LE 解码。
fn unmarked(output: &[u8]) -> String {
    let keep_lines = |text: &str, out: &mut String| {
        for line in text.split_inclusive('\n') {
            if !line.as_bytes().starts_with(MARKER) {
                out.push_str(line);
            }
        }
    };
    let Some(nul) = output.iter().position(|&byte| byte == 0) else {
        let mut out = String::new();
        keep_lines(&String::from_utf8_lossy(output), &mut out);
        return out;
    };
    // `wsl.exe` 的 UTF-16LE 输出位于末尾且双字节对齐：任何 UTF-16LE 字符（含 `'\n'` 与「上」等低字节为
    // `0x0A` 的字符）的低字节之后都剩奇数个字节，因此前段 UTF-8 各行的切分点必定使剩余字节数为偶数。
    let split = (1..=nul)
        .rev()
        .find(|&at| {
            output[at - 1] == b'\n'
                && (output.len() - at).is_multiple_of(2)
                && std::str::from_utf8(&output[..at]).is_ok()
        })
        .unwrap_or(0);
    let mut out = String::new();
    if let Ok(prefix) = std::str::from_utf8(&output[..split]) {
        keep_lines(prefix, &mut out);
    }
    let rest = &output[split..];
    // `Kept` 只从头部截断；整段已被截成奇数个字节的 UTF-16LE 时，去掉头部残余的半个码元。
    let aligned = &rest[rest.len() % 2..];
    let units: Vec<u16> = aligned
        .as_chunks()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .collect();
    keep_lines(&String::from_utf16_lossy(&units), &mut out);
    out
}

/// 结束并回收没有成为连接的子进程，连同它启动的进程。
///
/// 子进程自成一个进程组（见 [`Connection::deploy`]）：只结束它本身时，它启动的进程（例如代理
/// 命令）可能继续持有输出的管道，读取的一方就等不到结束。
fn abandon(child: &mut Child) {
    #[cfg(unix)]
    kill_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

/// 强制结束以 `child` 为组长的进程组。
// 本函数只有对 `libc::kill` 的一次调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[cfg(unix)]
#[allow(unsafe_code)]
pub(super) fn kill_group(child: &Child) {
    if let Ok(group) = i32::try_from(child.id()) {
        // SAFETY: `child` 尚未被回收，其进程号不会被其他进程占用；它是自己进程组的组长，负的
        // 进程号表示该进程组。`kill` 只发送信号，不访问内存，失败时返回 -1。
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
}

/// 上传阶段的看守：[`Watch::arm`] 之后，[`UPLOAD_STALL`] 之内既没有 [`Watch::beat`] 也没有
/// [`Watch::disarm`] 时结束引导阶段的子进程，读写随之失败，[`Watch::fired`] 此后为真。看守的
/// 线程在停止看守或看守被丢弃时退出。
struct Watch {
    abort: Abort,
    beats: Mutex<Option<mpsc::Sender<()>>>,
    fired: Arc<AtomicBool>,
}

impl Watch {
    fn new(abort: &Abort) -> Self {
        Self {
            abort: abort.clone(),
            beats: Mutex::new(None),
            fired: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 开始看守；已在看守时只记下一次进展。
    fn arm(&self) {
        let mut beats = self.beats.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(beat) = beats.as_ref() {
            let _ = beat.send(());
            return;
        }
        let (beat, beaten) = mpsc::channel();
        let (abort, fired) = (self.abort.clone(), Arc::clone(&self.fired));
        thread::spawn(move || {
            loop {
                match beaten.recv_timeout(UPLOAD_STALL) {
                    Ok(()) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        fired.store(true, Ordering::SeqCst);
                        abort.kill();
                        return;
                    }
                }
            }
        });
        *beats = Some(beat);
    }

    /// 记下一次进展；不在看守时什么也不做。
    fn beat(&self) {
        let beats = self.beats.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(beat) = beats.as_ref() {
            let _ = beat.send(());
        }
    }

    /// 停止看守。
    fn disarm(&self) {
        (self.beats.lock().unwrap_or_else(PoisonError::into_inner)).take();
    }

    /// 是否因为没有进展而结束了子进程。
    fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

/// 把内容写入 `inner`，每次至多 [`SEND_CHUNK`] 字节，每写入一段就向看守记下一次进展。
struct Beating<'a, W> {
    inner: W,
    watch: &'a Watch,
}

impl<W: Write> Write for Beating<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(&buf[..buf.len().min(SEND_CHUNK)])?;
        self.watch.beat();
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// 子进程的错误输出：由一个线程持续读取，只保留末尾的 [`MESSAGE_MAX`] 字节。
///
/// 连接建立后线程继续读取并丢弃，避免子进程因管道写满而停住；子进程结束时线程退出。
struct Messages {
    text: Arc<Mutex<Vec<u8>>>,
    reader: thread::JoinHandle<()>,
}

impl Messages {
    fn collect(mut errors: impl Read + Send + 'static) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let reader = {
            let text = Arc::clone(&text);
            thread::spawn(move || {
                let mut chunk = [0; 1024];
                while let Ok(read @ 1..) = errors.read(&mut chunk) {
                    let mut text = text.lock().unwrap_or_else(PoisonError::into_inner);
                    text.extend_from_slice(&chunk[..read]);
                    let excess = text.len().saturating_sub(MESSAGE_MAX);
                    text.drain(..excess);
                }
            })
        };
        Self { text, reader }
    }

    /// 等错误输出读完（最长 [`MESSAGE_WAIT`]），返回其中的文字。
    fn wait(self) -> String {
        let deadline = Instant::now() + MESSAGE_WAIT;
        while !self.reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&text).trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deploy(dir: &str, digest: &str) -> Deploy {
        Deploy {
            dir: dir.to_owned(),
            programs: vec![Program::with_content(
                "Linux-x86_64".to_owned(),
                digest.to_owned(),
                vec![0; 7],
            )],
        }
    }

    #[test]
    fn the_command_line_is_plain_words_and_the_script_goes_through_standard_input() {
        // 脚本写成一行：`sh` 读完整行才执行，之后上传的程序不会被当作脚本读走。
        assert!(!SCRIPT.contains('\n'));

        let words = deploy("~/it's here", "0af3").command().unwrap();
        assert_eq!(
            words,
            ["sh", "-s", "--", "~/it's here", "Linux-x86_64", "0af3", "7"]
        );

        let target = Target::new("alice@devbox").unwrap();
        let command = deploy("~/it's here", "0af3").ssh_command(&target, Ssh::default());
        let command = command.unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args[..5],
            ["-T", "-o", "RemoteCommand=none", "alice@devbox", "--"]
        );
        // 登录 shell 收到的前几个词不加引号，其中没有 cmd、PowerShell 或 POSIX shell 会另作
        // 解释的字符（`;` 只在 POSIX shell 和 PowerShell 中分隔命令）。
        assert_eq!(
            args[5..11],
            ["echo", "winc:os=%OS%", "winc:ps;", "sh", "-s", "--"]
        );
        let special = ['\'', '"', '<', '>', '|', '&', '$', '`', '\\', '(', ')', '^'];
        assert!(args[5..11].iter().all(|word| !word.contains(special)));
        assert_eq!(args[11], r"'~/it'\''s here'");
    }

    #[test]
    fn a_windows_host_is_recognised_before_waiting_for_the_script() {
        let deploy = deploy("", "0af3");
        let run = |output: &[u8]| {
            let mut sent = Vec::new();
            let step = bootstrap(&mut &*output, &mut sent, &deploy, &|_| {}).unwrap();
            (step, sent)
        };
        // cmd：`%OS%` 被展开，整行（连同后面的 `sh …`）都是 `echo` 的输出。
        let (step, _) = run(b"winc:os=Windows_NT winc:ps; sh -s -- '' 'Linux-x86_64'\r\n");
        assert!(matches!(step, Step::Windows(Shell::Cmd)));
        // PowerShell：两个参数各一行。
        let (step, _) = run(b"winc:os=%OS%\r\nwinc:ps\r\n");
        assert!(matches!(step, Step::Windows(Shell::PowerShell)));
        // POSIX shell：原样输出一行，接着是脚本的输出；脚本先经标准输入送出。
        let (step, sent) = run(b"winc:os=%OS% winc:ps\nwinc:host Linux-x86_64\nwinc:ready\n");
        assert!(matches!(step, Step::Ready(Host::Linux, Some("x86_64"))));
        assert_eq!(sent, [SCRIPT.as_bytes(), b"\n"].concat());
        let (step, _) = run(b"winc:os=%OS% winc:ps\nwinc:host Darwin-arm64\nwinc:ready\n");
        assert!(matches!(step, Step::Ready(Host::Macos, Some("aarch64"))));
        // Git Bash 等：脚本把系统名归为 Windows，登录 shell 是 POSIX shell。
        let (step, _) = run(b"winc:os=%OS% winc:ps\nwinc:host Windows-x86_64\nwinc:ready\n");
        assert!(matches!(
            step,
            Step::Ready(Host::Windows(Shell::Posix), Some("x86_64"))
        ));
    }

    #[test]
    fn the_windows_script_carries_only_the_windows_programs() {
        let mut deploy = deploy("~/it's here", "0af3");
        deploy.programs.push(Program::with_content(
            "Windows-x86_64".to_owned(),
            "b1".to_owned(),
            vec![0; 9],
        ));
        let script = deploy.windows_script();
        assert!(
            script.contains("$p=@{'Windows-x86_64'=@('b1',9)}[$sys]"),
            "{script}"
        );
        assert!(
            script.contains("$d=(Join-Path $HOME 'it''s here')"),
            "{script}"
        );
        assert!(!script.contains("Linux"));

        let target = Target::new("alice@winbox").unwrap();
        let command = deploy.windows_ssh_command(&target, Ssh::default()).unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        let encoded = args.last().unwrap();
        assert_eq!(args[args.len() - 2], "-EncodedCommand");
        // PowerShell 不读重定向的标准输入，留给上传的程序和服务进程。
        assert!(args.windows(2).any(|pair| pair == ["-InputFormat", "None"]));
        // 命令行中只有普通的词：Base64 的字母表在 cmd 和 PowerShell 中都没有特殊含义。
        assert!(
            encoded
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        );
    }

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn values_that_would_change_the_remote_command_are_rejected() {
        for dir in ["a\\b", "a\nb"] {
            let error = deploy(dir, "0af3").command().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{dir:?}");
        }
        for digest in ["", "../x", "0AF3", "0af3 x"] {
            let error = deploy("", digest).command().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{digest:?}");
        }
        let mut odd = deploy("", "0af3");
        odd.programs[0].system = "Linux x86".to_owned();
        assert!(odd.command().is_err());
    }

    #[test]
    fn output_before_the_script_is_skipped_up_to_a_limit() {
        let mut input: &[u8] = b"Welcome!\nwinc is here\nwinc:ready\nrest";
        assert_eq!(read_line(&mut input).unwrap().as_deref(), Some("ready"));
        assert_eq!(input, b"rest");

        let mut noise = vec![b'x'; PREAMBLE_MAX];
        noise.extend_from_slice(b"\nwinc:ready\n");
        assert_eq!(read_line(&mut noise.as_slice()).unwrap(), None);
        assert_eq!(read_line(&mut b"".as_slice()).unwrap(), None);
    }

    #[test]
    fn the_program_is_sent_only_when_the_script_asks_for_it() {
        let deploy = deploy("", "0af3");
        // 送出的内容中去掉开头的引导脚本，只看上传的程序。
        let run = |script: &[u8]| {
            let mut sent = Vec::new();
            let step = bootstrap(&mut &*script, &mut sent, &deploy, &|_| {}).unwrap();
            (step, sent.split_off(SCRIPT.len() + 1))
        };
        assert!(matches!(run(b"winc:ready\n"), (Step::Ready(..), sent) if sent.is_empty()));
        assert!(matches!(
            run(b"winc:need Linux-x86_64\nwinc:ready\n"),
            (Step::Ready(..), sent) if sent == [0; 7]
        ));
        assert!(matches!(
            run(b"winc:need Linux-x86_64\nwinc:failed\n"),
            (Step::Ended, _)
        ));
        assert!(matches!(
            run(b"winc:unsupported SunOS-sun4v\n"),
            (Step::Unsupported(system), sent) if system == "SunOS-sun4v" && sent.is_empty()
        ));
        assert!(matches!(run(b"winc:need Plan9-mips\n"), (Step::Ended, sent) if sent.is_empty()));
        assert!(matches!(run(b"motd only\n"), (Step::Ended, _)));
    }

    #[test]
    fn the_stages_after_login_are_reported_in_order() {
        let deploy = deploy("", "0af3");
        let stages = |script: &[u8]| {
            let seen = std::cell::RefCell::new(Vec::new());
            let report = |stage| seen.borrow_mut().push(stage);
            bootstrap(&mut &*script, &mut Vec::new(), &deploy, &report).unwrap();
            seen.into_inner()
        };
        assert_eq!(stages(b"winc:ready\n"), [Stage::Starting]);
        assert_eq!(
            stages(b"winc:need Linux-x86_64\nwinc:ready\n"),
            [Stage::Fetching, Stage::Uploading, Stage::Starting]
        );
        assert_eq!(
            stages(b"winc:need Linux-x86_64\nwinc:failed\n"),
            [Stage::Fetching, Stage::Uploading]
        );
        assert!(stages(b"winc:unsupported SunOS-sun4v\n").is_empty());
    }

    /// 取不出要上传的程序（下载失败）时不上传，报告原因。
    #[test]
    fn a_program_that_cannot_be_fetched_is_not_uploaded() {
        let mut deploy = deploy("", "0af3");
        deploy.programs[0].fetch = Arc::new(|| Err("offline".to_owned()));
        let script: &[u8] = b"winc:need Linux-x86_64\n";
        let step = bootstrap(&mut &*script, &mut Vec::new(), &deploy, &|_| {}).unwrap();
        assert!(matches!(step, Step::FetchFailed(reason) if reason == "offline"));
    }

    #[test]
    fn unmarked_decodes_mixed_utf8_and_utf16le_without_misalignment() {
        let encode = |text: &str| {
            text.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let utf16 = encode("中上\nerror\r\n");
        let mut mixed = Vec::new();
        mixed.extend_from_slice(b"hi\n");
        mixed.extend_from_slice(b"winc:host Linux-x86_64\n");
        mixed.extend_from_slice(&utf16);
        assert_eq!(unmarked(&mixed), "hi\n中上\nerror\r\n");

        let pure = encode("中上\r\n");
        assert_eq!(unmarked(&pure), "中上\r\n");

        let truncated = encode("一中上\r\nworld");
        assert_eq!(unmarked(&truncated[1..]), "中上\r\nworld");
    }
}
