//! 安装包声明的文件类型的测试：两种 Windows 安装包的列表和各类型的图标一致，常用类型都在，
//! 双击即运行的类型不注册。

use std::path::{Path, PathBuf};

fn release_file(name: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let path: PathBuf = root.join("release").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `installer.nsi` 的宏 `name` 里列出的各项：（扩展名，文档图标的名称），顺序与文件中相同。
fn nsis_entries(name: &str) -> Vec<(String, String)> {
    let script = release_file("windows/installer.nsi");
    let (_, rest) = script.split_once(&format!("!macro {name} Action")).unwrap();
    let (body, _) = rest.split_once("!macroend").unwrap();
    body.lines()
        .filter_map(|line| line.trim().strip_prefix("!insertmacro ${Action} "))
        .map(|entry| {
            let (kind, icon) = entry.split_once(' ').expect("每一项写成「扩展名 图标」");
            (kind.to_owned(), icon.to_owned())
        })
        .collect()
}

/// `installer.nsi` 的 `ForEachFileType` 里列出的扩展名。
pub(crate) fn nsis_types() -> Vec<String> {
    let entries = nsis_entries("ForEachFileType");
    entries.into_iter().map(|(kind, _)| kind).collect()
}

/// `installer.nsi` 的 `ForEachRetiredFileType` 里列出的扩展名。
fn nsis_retired_types() -> Vec<String> {
    let entries = nsis_entries("ForEachRetiredFileType");
    entries.into_iter().map(|(kind, _)| kind).collect()
}

#[test]
fn types_windows_runs_on_double_click_are_never_registered() {
    // 回归：注册了 BAT、CMD 后，Windows 双击这类文件时改为询问用哪个程序打开，脚本不再运行。
    // 这些类型的默认操作是运行：列进「打开方式」会使双击时改为询问。
    let runnable = [
        "BAT", "CMD", "COM", "CPL", "EXE", "HTA", "LNK", "MSC", "MSI", "PIF", "PYW", "REG", "SCR",
        "VBE", "VBS", "WSF", "WSH",
    ];
    let types = nsis_types();
    for kind in runnable {
        assert!(!types.iter().any(|t| t == kind), "不能注册 {kind}");
    }
    // 较早版本注册过的类型在安装和卸载时清除，并且不再出现在注册的列表中。
    let retired = nsis_retired_types();
    for kind in ["BAT", "CMD"] {
        assert!(retired.iter().any(|t| t == kind), "清除列表缺少 {kind}");
    }
    assert!(retired.iter().all(|t| !types.contains(t)));
}
