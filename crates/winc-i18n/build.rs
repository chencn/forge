//! 构建期把每种语言的 `.ftl` 文件合并压缩，并从英文语言包提取消息标识表供编译时去重。

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// 各领域的文件名（不含扩展名），每种语言的目录下都有这一组文件。
const FILES: &[&str] = &[
    "common",
    "commands",
    "editor",
    "workspace",
    "git",
    "terminal",
    "preview",
    "settings",
    "config",
    "format",
    "menu",
    "lsp",
    "debug",
];

fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR missing"));

    let mut files_rs = String::from(
        "/// 各领域的文件名（不含扩展名），每种语言的目录下都有这一组文件。\nconst FILES: &[&str] = &[\n",
    );
    for file in FILES {
        let _ = writeln!(files_rs, "    \"{file}\",");
    }
    files_rs.push_str("];\n");
    fs::write(out.join("files.rs"), files_rs).expect("write files.rs");

    let mut ids = String::new();
    for locale in ["en-US", "zh-CN", "zh-Hant"] {
        let mut joined = String::new();
        for (index, file) in FILES.iter().enumerate() {
            let path = format!("locales/{locale}/{file}.ftl");
            println!("cargo:rerun-if-changed={path}");
            let text = fs::read_to_string(Path::new(&path))
                .unwrap_or_else(|e| panic!("failed to read {path}: {e}"));
            assert!(
                !text.contains('\0'),
                "{path} must not contain NUL bytes (used as file separator)"
            );
            if locale == "en-US" {
                collect_ids(&text, &mut ids);
            }
            if index > 0 {
                joined.push('\0');
            }
            joined.push_str(&text);
        }
        let compressed = miniz_oxide::deflate::compress_to_vec(joined.as_bytes(), 9);
        fs::write(out.join(format!("{locale}.ftl.deflate")), compressed)
            .unwrap_or_else(|e| panic!("write {locale}.ftl.deflate: {e}"));
    }

    fs::write(out.join("en-US.ids"), ids).expect("write en-US.ids");
}

/// 提取 Fluent 源文中顶层消息的标识，每条占一行。
fn collect_ids(text: &str, out: &mut String) {
    for line in text.lines() {
        let bytes = line.as_bytes();
        if bytes.first().is_some_and(u8::is_ascii_alphabetic) {
            let end = bytes
                .iter()
                .position(|&b| matches!(b, b' ' | b'\t' | b'=' | b'\r' | b'\n'))
                .unwrap_or(bytes.len());
            out.push_str(&line[..end]);
            out.push('\n');
        }
    }
}
