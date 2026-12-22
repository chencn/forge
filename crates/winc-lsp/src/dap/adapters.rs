//! 内置的调试适配器：名称、查找的命令、适用的语言和启动程序时的默认参数。

/// 一个内置的调试适配器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    /// 调试配置中 `type` 的值。
    pub name: &'static str,
    /// 依次尝试的命令，取第一个能找到程序的。
    pub commands: &'static [&'static str],
    /// 适用的语言的标识。
    pub languages: &'static [&'static str],
    /// 经适配器监听的端口交换消息，否则经标准输入输出。
    pub port: bool,
    /// 启动程序时默认参数的 JSON 原文，为对象。调试配置中的同名参数优先。
    pub defaults: &'static str,
    /// 启动和附加时都有的参数的 JSON 原文，为对象。
    pub common: &'static str,
    /// 没有调试配置时调试当前文件的 `program` 参数，`None` 表示不能直接调试文件：编译型的语言
    /// 需要先说明程序在哪里。
    pub runs_file: Option<&'static str>,
    /// 环境变量写成 `名=值` 的数组，否则写成对象。
    pub env_list: bool,
    /// 安装适配器的命令，不能用一条命令安装时为空。
    pub install: &'static str,
    /// Windows 上安装适配器的 PowerShell 命令，不能用一条命令安装时为空。
    pub install_windows: &'static str,
}

/// 全部内置的适配器。
pub const ADAPTERS: &[Adapter] = &[
    Adapter {
        name: "python",
        commands: &["python3 -m debugpy.adapter", "python -m debugpy.adapter"],
        languages: &["python"],
        port: false,
        defaults: r#"{"console":"integratedTerminal"}"#,
        common: "{}",
        runs_file: Some("${file}"),
        env_list: false,
        install: "python3 -m pip install debugpy",
        install_windows: "python -m pip install debugpy",
    },
    Adapter {
        name: "go",
        commands: &["dlv dap --listen=127.0.0.1:0"],
        languages: &["go"],
        port: true,
        defaults: r#"{"mode":"debug","outputMode":"remote"}"#,
        common: "{}",
        runs_file: Some("${fileDirname}"),
        env_list: false,
        install: "go install github.com/go-delve/delve/cmd/dlv@latest",
        install_windows: "go install github.com/go-delve/delve/cmd/dlv@latest",
    },
    Adapter {
        name: "node",
        commands: &[
            "js-debug-adapter 0 127.0.0.1",
            "js-debug 0 127.0.0.1",
            "node ~/.local/share/js-debug/src/dapDebugServer.js 0 127.0.0.1",
        ],
        languages: &["javascript", "typescript"],
        port: true,
        defaults: r#"{"console":"integratedTerminal"}"#,
        common: r#"{"type":"pwa-node","__workspaceFolder":"${workspaceFolder}","skipFiles":["<node_internals>/**"]}"#,
        runs_file: Some("${file}"),
        env_list: false,
        install: "mkdir -p ~/.local/share && curl -L https://github.com/microsoft/vscode-js-debug/releases/download/v1.151.0/js-debug-dap-v1.151.0.tar.gz | tar xz -C ~/.local/share",
        install_windows: "$d = Join-Path $HOME .local/share; New-Item -ItemType Directory -Force $d | Out-Null; $f = Join-Path $env:TEMP js-debug.tar.gz; curl.exe -fL https://github.com/microsoft/vscode-js-debug/releases/download/v1.151.0/js-debug-dap-v1.151.0.tar.gz -o $f; tar -xzf $f -C $d; Remove-Item $f -ErrorAction SilentlyContinue",
    },
    Adapter {
        name: "lldb",
        commands: &["lldb-dap", "lldb-vscode", "xcrun lldb-dap"],
        languages: &["c", "cpp", "rust"],
        port: false,
        defaults: "{}",
        common: "{}",
        runs_file: None,
        env_list: true,
        install: "",
        install_windows: "",
    },
];
