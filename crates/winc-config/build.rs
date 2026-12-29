//! 去掉插件清单结构说明的缩进和换行并 deflate 压缩，供程序按需解压使用。

use std::path::PathBuf;

fn main() {
    const FILE: &str = "plugin.schema.json";
    println!("cargo:rerun-if-changed={FILE}");
    let schema = std::fs::read_to_string(FILE).unwrap();
    // JSON 字符串内的换行必须转义，逐行去掉两端的空白不会改动字符串。
    let compact: String = schema.lines().map(str::trim_ascii).collect();
    let compressed = miniz_oxide::deflate::compress_to_vec(compact.as_bytes(), 9);
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("plugin.schema.json.deflate"), compressed).unwrap();
}
