//! 构建脚本：把应用图标和版本信息嵌入 Windows 的 `forge.exe`，文件管理器、右键「打开方式」、
//! 文件关联和任务栏都从这里读取图标与应用名称。

#[path = "build_icon.rs"]
mod build_icon;

use std::env::var;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 图标组的资源编号，运行时按此编号加载窗口图标（见 `App::resumed`）。
const ICON_GROUP: u16 = 1;
/// 应用图标的路径，相对于本 crate 的目录。
const ICO: &str = "../winc-app/assets/winc.ico";
/// 产品版本号文件的路径，相对于本 crate 的目录。
const VERSION: &str = "../../VERSION";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_icon.rs");
    println!("cargo:rerun-if-changed={ICO}");
    println!("cargo:rerun-if-changed={VERSION}");

    if var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(var("OUT_DIR").expect("Cargo 总是设置 OUT_DIR"));
    match var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => {
            let ico = std::fs::read(ICO).expect("读取应用图标");
            let version = std::fs::read_to_string(VERSION).expect("读取产品版本号");
            let res = build_icon::app_resources(&ico, ICON_GROUP, version.trim())
                .expect("生成 Windows 资源");
            let path = out.join("winc.res");
            std::fs::write(&path, res).expect("写入资源文件");
            println!("cargo:rustc-link-arg-bin=forge={}", path.display());
        }
        Ok("gnu") => embed_gnu(&out),
        _ => {}
    }
}

/// GNU 工具链的链接器不认 MSVC 的资源文件：用 `windres` 把同一个图标编成 COFF 资源对象再链接。
fn embed_gnu(out: &Path) {
    let ico = std::fs::canonicalize(ICO).expect("找不到应用图标");
    // 资源脚本里反斜杠是转义符，路径统一改成正斜杠。
    let path = ico.to_string_lossy().replace('\\', "/");
    let rc = out.join("winc.rc");
    let obj = out.join("winc_icon.o");
    std::fs::write(&rc, format!("{ICON_GROUP} ICON \"{path}\"\n")).expect("写入资源脚本");

    let run = |program: &str| {
        Command::new(program)
            .args(["-O", "coff", "-i"])
            .arg(&rc)
            .arg("-o")
            .arg(&obj)
            .status()
    };
    let windres = var("WINDRES")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "windres".to_owned());
    let status = run(&windres)
        .or_else(|_| run("x86_64-w64-mingw32-windres"))
        .unwrap_or_else(|_| {
            panic!("找不到 windres，无法把图标嵌入 forge.exe（可用环境变量 WINDRES 指定路径）")
        });
    assert!(status.success(), "windres 编译图标资源失败：{status}");
    println!("cargo:rustc-link-arg-bin=forge={}", obj.display());
}
