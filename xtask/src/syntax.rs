//! `cargo xtask syntax`：从语言定义生成文件类型与编辑元数据。

use std::path::{Path, PathBuf};

use winc_syntax::definition::{self, Def, RoleDef};

/// 语言定义所在的目录。
pub fn languages_dir() -> PathBuf {
    crate::root().join("crates/winc-syntax/languages")
}

/// 读取全部内置语言元数据，按 id 排序。
fn load(dir: &Path) -> Result<Vec<Def>, String> {
    let mut defs = read_dir(dir)?
        .iter()
        .map(|path| definition::parse(path))
        .collect::<Result<Vec<_>, _>>()?;
    defs.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(defs)
}

/// 列出目录中的 `.syntax` 文件，按名字排序。
fn read_dir(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "syntax"))
        .collect();
    files.sort();
    Ok(files)
}

/// 每个分片文件包含的语言数，使生成的文件不超过行数上限。
const PART_SIZE: usize = 32;

/// 生成的文件头。
const HEADER: &str = "//! 由 `cargo xtask syntax` 根据 `languages/` 中的定义生成，不要手动修改。\n";

/// 生成 `generated.rs` 与 `generated/part*.rs`：前者是按 `order.txt` 排列的语言列表，
/// 后者按 id 分片存放每种语言的元数据。
fn generated(defs: &[Def], order: &[String]) -> Result<(String, Vec<String>), String> {
    let mut items = Vec::with_capacity(defs.len());
    let constant = |id: &str| id.to_ascii_uppercase().replace('-', "_");
    let strs = |v: &[String]| {
        let items: Vec<String> = v.iter().map(|x| format!("{x:?}")).collect();
        format!("&[{}]", items.join(", "))
    };
    let chars = |v: &str| {
        let items: Vec<String> = v.chars().map(|c| format!("{c:?}")).collect();
        format!("&[{}]", items.join(", "))
    };
    for d in defs {
        let grammar = match d.limn.as_deref() {
            Some("embedded") => "None".to_owned(),
            Some(grammar) => format!("Some(limn::lang::{grammar})"),
            None => return Err(format!("{}:1: missing limn grammar", d.file.display())),
        };
        let e = &d.editing;
        let flag = |f: &str| e.flags.iter().any(|x| x == f).to_string();
        let blocks: Vec<String> = (d.block_comments.iter())
            .map(|(a, b)| format!("({a:?}, {b:?})"))
            .collect();
        let fields = [
            ("id", format!("{:?}", d.id)),
            ("name", format!("{:?}", d.name)),
            ("extensions", strs(&d.extensions)),
            ("file_names", strs(&d.files)),
            ("name_prefixes", strs(&d.prefixes)),
            ("interpreters", strs(&d.interpreters)),
            ("limn", grammar),
            (
                "capitalized_types",
                (d.limn.is_some() && d.roles.iter().any(RoleDef::is_capitalized_type)).to_string(),
            ),
            ("ignore_case", d.ignore_case.to_string()),
            ("line_comments", strs(&d.line_comments)),
            ("block_comments", format!("&[{}]", blocks.join(", "))),
            ("nested_comments", d.nested_comments.to_string()),
            ("single_quote_string", flag("single-quotes")),
            ("backtick_string", flag("backticks")),
            ("triple_quotes", flag("triple-quotes")),
            ("string_prefixes", strs(&e.string_prefixes)),
            ("long_brackets", format!("{:?}", e.long_bracket_comments)),
            ("cjk_pairs", flag("cjk-pairs")),
            ("names_in_strings", flag("names-in-strings")),
            ("surround", chars(&e.surround)),
            ("name_chars", chars(&e.name_chars)),
            ("name_sigils", chars(&e.name_sigils)),
            ("name_suffixes", chars(&e.name_suffixes)),
            (
                "indent_after",
                chars(e.indent_after.as_deref().unwrap_or("")),
            ),
            ("tag_indent", e.tag_indent.to_string()),
            (
                "indent_unit",
                format!("{:?}", e.indent_unit.as_deref().unwrap_or("    ")),
            ),
            ("first_line", d.first_line.is_some().to_string()),
        ];
        let mut s = format!(
            "\n/// `{}` 的元数据。\npub(in crate::lang) static {}: Language = Language {{\n",
            d.id,
            constant(&d.id)
        );
        // 与默认值相同的字段不写出。
        let defaults = ["&[]", "false", "None", "\"    \""];
        for (field, value) in fields {
            if !defaults.contains(&value.as_str()) {
                s.push_str(&format!("    {field}: {value},\n"));
            }
        }
        s.push_str("    ..crate::lang::DEFAULT\n};\n");
        items.push(s);
    }
    let parts: Vec<String> = items
        .chunks(PART_SIZE)
        .map(|chunk| format!("{HEADER}\nuse crate::lang::Language;\n{}", chunk.concat()))
        .collect();
    let mut s = String::from(HEADER);
    s.push('\n');
    for i in 1..=parts.len() {
        s.push_str(&format!("mod part{i};\n"));
    }
    for i in 1..=parts.len() {
        s.push_str(&format!("pub(super) use part{i}::*;\n"));
    }
    s.push_str("\nuse super::Language;\n");
    // 先按 `order.txt` 排列，未列出的语言按 id 排在之后。
    let mut ids: Vec<&str> = Vec::new();
    for id in order {
        if !defs.iter().any(|d| d.id == *id) {
            return Err(format!("order.txt: unknown language `{id}`"));
        }
        ids.push(id);
    }
    ids.extend(
        defs.iter()
            .map(|d| d.id.as_str())
            .filter(|id| !order.iter().any(|o| o == id)),
    );
    let all: Vec<String> = ids.iter().map(|id| format!("&{}", constant(id))).collect();
    s.push_str("\n/// 全部语言（不含纯文本），顺序决定识别时的先后与列表中的顺序。\n");
    s.push_str(&format!(
        "pub(super) static LANGUAGES: &[&Language] = &[{}];\n",
        all.join(", ")
    ));
    Ok((s, parts))
}

/// 读取 `order.txt`：每行一个语言 id，`#` 开始注释。
fn order(dir: &Path) -> Result<Vec<String>, String> {
    let path = dir.join("order.txt");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// 用 rustfmt 排版生成的代码，使其与 `cargo fmt` 的结果一致；rustfmt 不可用时原样返回。
fn rustfmt(code: String) -> String {
    use std::io::Write;
    let child = std::process::Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        return code;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(code.as_bytes());
    }
    match child.wait_with_output() {
        Ok(out) if out.status.success() => String::from_utf8(out.stdout).unwrap_or(code),
        _ => code,
    }
}

/// 执行 `cargo xtask syntax [--check] [--bless]`。
pub fn run(args: &[String]) -> Result<bool, String> {
    let dir = languages_dir();
    let defs = load(&dir)?;
    let (root, parts) = generated(&defs, &order(&dir)?)?;
    let src = dir.parent().unwrap_or(&dir).join("src/lang");
    let part_dir = src.join("generated");
    let mut files = vec![(src.join("generated.rs"), rustfmt(root))];
    for (i, part) in parts.into_iter().enumerate() {
        files.push((part_dir.join(format!("part{}.rs", i + 1)), rustfmt(part)));
    }
    // 分片减少后残留的旧分片。
    let stale: Vec<PathBuf> = std::fs::read_dir(&part_dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| !files.iter().any(|(path, _)| path == p))
                .collect()
        })
        .unwrap_or_default();
    if args.iter().any(|a| a == "--check") {
        let current = files
            .iter()
            .all(|(path, code)| std::fs::read_to_string(path).is_ok_and(|text| text == *code));
        if !current || !stale.is_empty() {
            return Err("生成的元数据不是最新的，请运行 `cargo xtask syntax`".to_owned());
        }
        return Ok(true);
    }
    std::fs::create_dir_all(&part_dir).map_err(|e| e.to_string())?;
    for path in &stale {
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for (path, code) in &files {
        std::fs::write(path, code).map_err(|e| e.to_string())?;
        println!("{}", path.display());
    }
    if args.iter().any(|a| a == "--bless") {
        let status = std::process::Command::new(env!("CARGO"))
            .args(["test", "-p", "winc-syntax", "--lib", "tests::snapshots"])
            .env("WINC_SYNTAX_BLESS", "1")
            .status()
            .map_err(|e| e.to_string())?;
        return Ok(status.success());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn generated_language_metadata_is_current() {
        assert_eq!(super::run(&["--check".to_owned()]), Ok(true));
    }
}
