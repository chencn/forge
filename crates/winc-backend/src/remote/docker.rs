//! Docker 容器连接与发现：列出本机或远端 `ssh` 主机上运行中的容器，并通过 `docker exec`
//! 在容器内启动 `winc-server` 引导脚本。

use std::ffi::OsString;
use std::io;
use std::process::{Command, Stdio};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use super::{Exec, Ssh, hide_console, quote, ssh};
use crate::Target;

/// 经已建立的 `winc-server` 连接列出远端容器的最长等待时间。
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// 环境变量列表，元素为（名字，值）。
type Vars = Arc<Vec<(OsString, OsString)>>;

/// 用户登录 shell 的环境，见 [`set_docker_environment`]。
static ENVIRONMENT: RwLock<Option<Vars>> = RwLock::new(None);

/// 记下用户登录 shell 的环境，此后启动的本机 `docker` 使用它。
///
/// 从图形界面启动的应用只有系统给出的 `PATH`，其中没有 Docker 命令行程序所在的目录。
pub fn set_docker_environment(vars: Vars) {
    *ENVIRONMENT.write().unwrap_or_else(PoisonError::into_inner) = Some(vars);
}

/// 一个正在运行的 Docker 容器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// 容器短 ID。
    pub id: String,
    /// 容器名。
    pub name: String,
    /// 使用的镜像名。
    pub image: String,
    /// 运行状态描述（例如 `Up 2 hours`）。
    pub status: String,
}

/// 列出正在运行的 Docker 容器：`host` 为 `None` 时查本机，为 `Some` 时查远端主机（若已有活跃
/// `winc-server` 连接则直接复用，否则经 `ssh` 执行）。
///
/// 会启动外部进程或等待远端应答，不能在界面线程上调用。
///
/// # Errors
///
/// 无法启动 `docker` / `ssh`，或命令以非零状态退出时返回错误说明。
pub fn list_containers(host: Option<&Target>, options: Ssh) -> io::Result<Vec<Container>> {
    const FORMAT: &str = "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}";
    if let Some(host) = host
        && super::is_connected(host)
    {
        let root = crate::virtual_path(host, b"/");
        let exec = Exec::new("docker").arg("ps").arg("--format").arg(FORMAT);
        let deadline = Instant::now() + LIST_TIMEOUT;
        let output = super::exec(&root, &exec, &|| Instant::now() >= deadline)?;
        if output.code != Some(0) {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(io::Error::other(if stderr.is_empty() {
                format!("docker ps exited with {:?}", output.code)
            } else {
                stderr
            }));
        }
        return Ok(parse_ps_output(&String::from_utf8_lossy(&output.stdout)));
    }
    let mut command = match host {
        Some(host) => {
            let mut cmd = ssh(host, options);
            cmd.args(["docker", "ps", "--format"]).arg(quote(FORMAT));
            cmd
        }
        None => {
            let mut cmd = docker_program();
            cmd.args(["ps", "--format", FORMAT]);
            cmd
        }
    };
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(io::Error::other(if stderr.is_empty() {
            format!("docker ps exited with {}", output.status)
        } else {
            stderr
        }));
    }
    Ok(parse_ps_output(&String::from_utf8_lossy(&output.stdout)))
}

/// 返回通过 `docker exec -i` 在容器 `container` 内运行引导命令 `words`（`sh -s -- …`）的命令。
pub(super) fn deploy_command(
    container: &str,
    host: Option<&Target>,
    options: Ssh,
    words: &[String],
) -> Command {
    match host {
        Some(host) => {
            let (program, values) = words.split_at(3);
            let mut command = ssh(host, options);
            command
                .args(["docker", "exec", "-i"])
                .arg(quote(container))
                .args(program)
                .args(values.iter().map(|word| quote(word)));
            command
        }
        None => {
            let mut command = docker_program();
            command.args(["exec", "-i", container]).args(words);
            command
        }
    }
}

/// 使用登录 shell 的环境启动本机 `docker`，Windows 上不弹出控制台窗口。
fn docker_program() -> Command {
    let mut command = Command::new("docker");
    let vars = ENVIRONMENT.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(vars) = &*vars {
        command.env_clear().envs(vars.iter().map(|(k, v)| (k, v)));
    }
    hide_console(&mut command);
    command
}

/// 解析 `docker ps --format "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}"` 的输出。
fn parse_ps_output(stdout: &str) -> Vec<Container> {
    stdout
        .lines()
        .filter_map(|line| {
            let line = line.trim_end_matches('\r');
            let mut parts = line.splitn(4, '\t');
            let id = parts.next()?.trim();
            let name = parts.next()?.trim();
            let image = parts.next().unwrap_or_default().trim();
            let status = parts.next().unwrap_or_default().trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            Some(Container {
                id: id.to_owned(),
                name: name.to_owned(),
                image: image.to_owned(),
                status: status.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_ps_tsv_output() {
        let out = "abc123def456\tmy-dev\trust:1.85\tUp 2 hours\r\n\n7890fedcba12\tdb\tpostgres:16\tUp 5 minutes\n";
        let containers = parse_ps_output(out);
        assert_eq!(containers.len(), 2);
        assert_eq!(
            containers[0],
            Container {
                id: "abc123def456".to_owned(),
                name: "my-dev".to_owned(),
                image: "rust:1.85".to_owned(),
                status: "Up 2 hours".to_owned(),
            }
        );
        assert_eq!(containers[1].name, "db");
    }

    #[test]
    fn deploy_command_targets_local_and_remote_docker_containers() {
        let words: Vec<String> = ["sh", "-s", "--", "", "Linux-x86_64", "abcd", "123"]
            .map(str::to_owned)
            .into();
        let local = deploy_command("my-dev", None, Ssh::default(), &words);
        assert_eq!(local.get_program(), "docker");
        let args: Vec<_> = local
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "exec",
                "-i",
                "my-dev",
                "sh",
                "-s",
                "--",
                "",
                "Linux-x86_64",
                "abcd",
                "123"
            ]
        );

        let host = Target::new("alice@devbox:2222").unwrap();
        let remote = deploy_command("my-dev", Some(&host), Ssh::default(), &words);
        assert_eq!(remote.get_program(), "ssh");
        let args: Vec<_> = remote
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|w| w == ["-p", "2222"]));
        let tail = &args[args.iter().position(|a| a == "--").unwrap() + 1..];
        assert_eq!(
            tail,
            [
                "docker",
                "exec",
                "-i",
                "'my-dev'",
                "sh",
                "-s",
                "--",
                "''",
                "'Linux-x86_64'",
                "'abcd'",
                "'123'",
            ]
        );
    }
}
