//! 各台远端主机的设置（`remote.hosts` 中的一项），以及按主机取得生效命令的方法。

use std::collections::BTreeMap;

use super::Config;

/// 一台远端主机的设置，键是连接时输入的主机写法（见 `winc_backend::Target::as_str`）。
///
/// 每一项都是可选的，没写的项沿用全局设置或默认值。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteHost {
    /// 这台主机上各语言的服务器命令，按语言代替 [`Config::lsp_commands`] 中的同一项，写法相同。
    pub lsp_commands: BTreeMap<String, Vec<crate::LspCommand>>,
    /// 这台主机上各语言的格式化命令，按语言代替 [`Config::format_commands`] 中的同一项，写法
    /// 相同。
    pub format_commands: BTreeMap<String, String>,
    /// 这台主机上终端默认使用的 shell 程序，没写时使用用户的登录 shell。
    pub shell: Option<String>,
    /// 在这台主机上启动的每个进程（语言服务器、格式化工具、`git`、终端）加上的环境变量。
    ///
    /// 只有 `PATH` 的值中的 `$PATH` 换成那台主机上登录 shell 的 `PATH`，其余的值按字面使用。
    pub env: BTreeMap<String, String>,
    /// 服务程序和 shell 集成脚本（其下的 `shell`）的安装目录，开头的 `~/` 指那台主机上用户的
    /// 主目录，没写时为 `~/.forge-server`。
    pub server_dir: Option<String>,
    /// 是否递归监视工作区目录并为快速打开建立文件索引，未设置时启用。
    pub watch: Option<bool>,
    /// 连上这台主机后转发到本机的端口，按写的先后排列。
    pub forward_ports: Vec<ForwardPort>,
}

/// 连上一台主机后要转发到本机的一个端口（`forwardPorts` 中的一项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardPort {
    /// 远端一侧的主机：回环地址，或远端主机能连到的其他主机，没写时为 `localhost`。
    pub host: String,
    /// 远端一侧的端口。
    pub port: u16,
    /// 本机的端口，没写时与远端相同，被占用时另选一个。
    pub local: Option<u16>,
}

impl ForwardPort {
    /// 认出远端一侧的写法：端口（`5432`），或主机和端口（`db.internal:5432`，IPv6 地址写在
    /// 方括号中，如 `[::1]:5432`）。主机不能含空白、`/` 或 `@`，端口在 1 到 65535 之间，其他
    /// 写法返回 `None`。本机的端口为 `None`。
    pub fn parse(text: &str) -> Option<ForwardPort> {
        let text = text.trim();
        let (host, port) = match text.strip_prefix('[') {
            Some(rest) => rest.split_once("]:")?,
            None => match text.rsplit_once(':') {
                // 不带方括号的 IPv6 地址分不出端口。
                Some((host, _)) if host.contains(':') => return None,
                Some(pair) => pair,
                None => ("localhost", text),
            },
        };
        let valid = !host.is_empty()
            && !host.contains(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | '/' | '@'));
        let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
        let port = port.parse().ok().filter(|&port| port > 0)?;
        (valid && digits).then(|| ForwardPort {
            host: host.to_owned(),
            port,
            local: None,
        })
    }

    /// 远端一侧的写法，[`ForwardPort::parse`] 能认出：主机是 `localhost` 时只写端口。
    pub fn remote(&self) -> String {
        match self.host.as_str() {
            "localhost" => self.port.to_string(),
            host if host.contains(':') => format!("[{host}]:{}", self.port),
            host => format!("{host}:{}", self.port),
        }
    }
}

impl RemoteHost {
    /// 环境变量名 `name` 是否可用：不能为空，也不能含 `=` 或空字符。
    pub fn env_name_valid(name: &str) -> bool {
        !name.is_empty() && !name.contains(['=', '\0'])
    }
}

impl Config {
    /// 返回主机 `host`（连接时输入的写法，首尾空白不计）的设置，没有为它写设置时返回 `None`。
    pub fn host(&self, host: &str) -> Option<&RemoteHost> {
        self.remote_hosts.get(host.trim())
    }

    /// 返回在主机 `host` 上运行时 `language` 的服务器命令：主机的设置写了这种语言时用它，否则用
    /// 全局的设置。`host` 为 `None` 表示本机。都没写时返回 `None`，自动选择服务器。
    pub fn lsp_command(
        &self,
        language: &str,
        host: Option<&str>,
    ) -> Option<&Vec<crate::LspCommand>> {
        let own = host.and_then(|host| self.host(host)?.lsp_commands.get(language));
        own.or_else(|| self.lsp_commands.get(language))
    }

    /// 返回在主机 `host` 上运行时 `language` 的格式化命令，选法同 [`Config::lsp_command`]。值为
    /// [`super::NO_TOOL`] 时表示不格式化。
    pub fn format_command(&self, language: &str, host: Option<&str>) -> Option<&String> {
        let own = host.and_then(|host| self.host(host)?.format_commands.get(language));
        own.or_else(|| self.format_commands.get(language))
    }
}
