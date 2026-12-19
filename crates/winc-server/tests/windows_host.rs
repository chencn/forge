//! 端到端：经 `ssh` 连接一台 Windows 主机，按客户端的步骤部署服务进程，再经连接读写文件。
//!
//! 需要一台可以免输入登录的 Windows 主机，默认不运行：设置 `WINC_TEST_SSH_TARGET` 后以
//! `--ignored` 运行。CI 在 Windows 上开启本机的 OpenSSH 服务端，以 cmd、PowerShell 和 Git Bash
//! 为登录 shell 各运行一次。

#![cfg(windows)]

use std::cell::RefCell;
use std::time::{SystemTime, UNIX_EPOCH};

use winc_backend::remote::{self, Abort, ConnectError, Connection, Deploy, Program, Stage};
use winc_backend::{Target, fs, virtual_path};

/// 测试中的 `ssh` 不向用户提问；连接不上或中途无应答时由 `ssh` 自己结束，测试不会停住。
const BATCH: remote::Ssh = remote::Ssh {
    batch: true,
    keep_alive: true,
    connect_timeout: true,
    share: false,
};

/// 按客户端的步骤连接：先经登录 shell 探测；是 cmd 或 PowerShell 时改用 PowerShell 的引导命令
/// 再连接一次。返回连接和登录之后经过的阶段。
fn deploy(target: &Target, deploy: &Deploy) -> (Connection, Vec<Stage>) {
    let stages = RefCell::new(Vec::new());
    let report = |stage| stages.borrow_mut().push(stage);
    let command = deploy.ssh_command(target, BATCH).unwrap();
    let connection = match Connection::deploy_reporting(command, deploy, &Abort::default(), &report)
    {
        Ok(connection) => connection,
        Err(ConnectError::Windows(shell)) => {
            let command = deploy.windows_ssh_command(target, BATCH).unwrap();
            Connection::deploy_windows(command, deploy, shell, &Abort::default(), &report)
                .unwrap_or_else(|error| panic!("{error}"))
        }
        Err(error) => panic!("{error}"),
    };
    (connection, stages.into_inner())
}

#[test]
#[ignore = "需要一台可以免输入登录的 Windows 主机"]
fn the_server_is_deployed_and_carries_binary_content() {
    let target = Target::new(&std::env::var("WINC_TEST_SSH_TARGET").unwrap()).unwrap();
    // 每次运行用新的摘要，保证第一次连接上传程序。
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let deployment = Deploy {
        dir: "~/.winc-server-test".to_owned(),
        programs: vec![Program::with_content(
            format!("Windows-{}", std::env::consts::ARCH),
            format!("{nanos:x}"),
            std::fs::read(env!("CARGO_BIN_EXE_winc-server")).unwrap(),
        )],
    };

    // 第一次连接上传程序，再次连接直接启动。
    for expected in [
        &[Stage::Fetching, Stage::Uploading, Stage::Starting][..],
        &[Stage::Starting],
    ] {
        let (connection, stages) = deploy(&target, &deployment);
        assert_eq!(stages, expected);
        remote::register(target.clone(), connection);
        assert!(remote::host(&target).is_some_and(remote::Host::is_windows));

        assert!(fs::is_dir(virtual_path(&target, b"/C:/Users/Public")));
        // 每个字节值都经连接往返：标准输入输出上的任何转换都会使内容不一致。
        let dir = virtual_path(&target, b"/C:/Users/Public/winc over ssh");
        let file = dir.join("bytes.bin");
        let bytes: Vec<u8> = (0..256 << 10).map(|i: u32| i as u8).collect();
        fs::create_dir_all(&dir).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert!(fs::read(&file).unwrap() == bytes);
        fs::remove_all(&dir).unwrap();
        remote::disconnect(&target);
    }
}
