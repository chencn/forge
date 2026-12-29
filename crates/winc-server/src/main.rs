//! 运行在远端主机上的服务进程。
//!
//! 由本机的 winc 经 `ssh` 启动，从标准输入读取请求，把应答写到标准输出（见
//! `winc_backend::remote::serve`）；不监听端口，不写任何文件，标准输入结束时退出。主机可以是
//! Unix 或 Windows，路径的写法见 `winc_backend::host_path`。以 `watch <目录>` 为参数时监视该
//! 目录，把变化写到标准输出（见 `winc_watch`）。环境中有 `WINC_ASKPASS_SOCKET` 时作为 `git` 或
//! `ssh` 的 askpass 程序运行，把提示交给启动那条命令的服务进程，答复写到标准输出。以 `search`
//! 等为参数时在本机搜索或列出文件（见 `winc_search::host`），以 `resolve` 等为参数时查询主机
//! （见 [`host`]）。在 Unix 上以 `terminal` 为参数时运行一个终端（见
//! `winc_backend::remote::open_terminal`）。

mod host;

use std::process::ExitCode;

use winc_backend::host_path;

fn main() -> ExitCode {
    if std::env::var_os(winc_backend::remote::ASKPASS_SOCKET).is_some() {
        return answer();
    }
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if let Some(&(_, run)) = (winc_search::host::COMMANDS.iter())
        .find(|(name, _)| command.as_deref() == Some(name.as_ref()))
    {
        return from_stdin(run);
    }
    if let Some(run) = command.as_ref().and_then(host::find) {
        return host::run(run, args.collect());
    }
    #[cfg(unix)]
    if command.as_ref().is_some_and(|arg| arg == "terminal") {
        return ExitCode::from(winc_backend::remote::serve_terminal());
    }
    if command.is_some_and(|arg| arg == "watch") {
        let first = args.next();
        let (shallow, root) = match first.as_deref() {
            Some(flag) if flag == "--shallow" => (true, args.next()),
            _ => (false, first),
        };
        // 目录按协议中的写法给出。
        let root = root.map(|root| host_path::native(&host_path::bytes(&root)));
        let Some(Ok(root)) = root else {
            return ExitCode::FAILURE;
        };
        let result = if shallow {
            winc_watch::run_shallow(&root)
        } else {
            winc_watch::run(&root)
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("winc-server: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // 输出由多个线程共用，不能持有标准输出的锁；每一帧写完都会刷新。
    let input = std::io::BufReader::new(std::io::stdin().lock());
    let output = std::io::BufWriter::new(std::io::stdout());
    match winc_backend::remote::serve(input, output) {
        Ok(()) => ExitCode::SUCCESS,
        // 不合协议的请求或输入输出错误：没有可以应答的对象，直接结束。
        Err(_) => ExitCode::FAILURE,
    }
}

/// 作为 askpass 程序：提示是第一个参数，答复写到标准输出并以换行结束；用户没有答复、或无法
/// 联系服务进程时以失败状态退出，`git` 和 `ssh` 按用户取消处理。
fn answer() -> ExitCode {
    use std::io::Write;

    let prompt = std::env::args_os().nth(1).unwrap_or_default();
    let Ok(Some(mut reply)) = winc_backend::remote::answer_from_server(&host_path::bytes(&prompt))
    else {
        return ExitCode::FAILURE;
    };
    reply.push(b'\n');
    match std::io::stdout().write_all(&reply) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// 读入标准输入中的条件交给 `run`，结果写到标准输出。
fn from_stdin(run: winc_search::host::Command) -> ExitCode {
    use std::io::Read;

    let mut request = Vec::new();
    let done = std::io::stdin()
        .read_to_end(&mut request)
        .and_then(|_| run(&request, &mut std::io::stdout()));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("winc-server: {error}");
            ExitCode::FAILURE
        }
    }
}
