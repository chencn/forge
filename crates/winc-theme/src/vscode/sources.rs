//! 读取 VS Code 的扩展登记表和扩展清单；只有选定配色后才打开主题文件。

use super::*;

/// 已安装的 VS Code 主题来源。
#[derive(Debug, Clone)]
pub struct Source {
    /// 主题名称。
    pub name: String,
    /// 提供该主题的扩展标识。
    pub extension: String,
    /// 主题文件路径。
    pub path: PathBuf,
    /// 是否为深色主题。
    pub dark: bool,
}

/// 返回可导入的主题以及个别扩展的读取错误。一个清单损坏时其余扩展仍可选择。
#[allow(clippy::disallowed_methods, reason = "只检查本机 VS Code 的扩展登记表")]
pub fn installed(root: &Path) -> (Vec<Source>, Vec<String>) {
    let index = root.join("extensions.json");
    let mut themes = Vec::new();
    let mut errors = Vec::new();
    let mut scan = || -> Result<(), String> {
        match index.try_exists() {
            Ok(false) => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", index.display())),
            Ok(true) => {}
        }
        let list = json(&index, &mut { BYTE_LIMIT })?;
        let entries = list
            .as_array()
            .ok_or_else(|| format!("{}: {}", index.display(), t!("theme-import-invalid-file")))?;
        for entry in entries {
            let location = entry.get("location");
            let rel = entry.get("relativeLocation").and_then(Json::as_str);
            let folder = match rel {
                Some(rel) => root.join(rel),
                None if location
                    .and_then(|l| l.get("scheme"))
                    .and_then(Json::as_str)
                    == Some("file") =>
                {
                    let Some(path) = location.and_then(|l| l.get("path")).and_then(Json::as_str)
                    else {
                        continue;
                    };
                    #[cfg(windows)]
                    let path = if path.as_bytes().get(2) == Some(&b':') {
                        path.trim_start_matches('/')
                    } else {
                        path
                    };
                    PathBuf::from(path)
                }
                None => continue,
            };
            let manifest = folder.join("package.json");
            let pkg = match json(&manifest, &mut { BYTE_LIMIT }) {
                Ok(pkg) => pkg,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            let Some(variants) = pkg
                .get("contributes")
                .and_then(|c| c.get("themes"))
                .and_then(Json::as_array)
            else {
                continue;
            };
            let id = entry
                .get("identifier")
                .and_then(|i| i.get("id"))
                .and_then(Json::as_str)
                .unwrap_or("VS Code");
            for variant in variants {
                let get = |key| variant.get(key).and_then(Json::as_str);
                let (Some(name), Some(file)) = (get("label").or_else(|| get("id")), get("path"))
                else {
                    errors.push(format!("{}: contributes.themes", manifest.display()));
                    continue;
                };
                let path = match relative(&manifest, file) {
                    Ok(p) => p,
                    Err(error) => {
                        errors.push(error);
                        continue;
                    }
                };
                themes.push(Source {
                    name: name.to_owned(),
                    extension: id.to_owned(),
                    path,
                    dark: !matches!(get("uiTheme"), Some("vs" | "hc-light")),
                });
            }
        }
        Ok(())
    };
    if let Err(error) = scan() {
        errors.push(error);
    }
    themes.sort_by(|a, b| (&a.extension, &a.name).cmp(&(&b.extension, &b.name)));
    (themes, errors)
}

/// 旧版扩展可在 JSON 的 `tokenColors` 中引用 `TextMate` 的 XML 配色表。
pub(super) fn textmate(path: &Path, budget: &mut usize) -> Result<Vec<Json>, String> {
    use roxmltree::{Document, Node, ParsingOptions};
    fn field<'a>(node: Node<'a, 'a>, key: &str) -> Option<Node<'a, 'a>> {
        node.children()
            .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
            .next_siblings()
            .skip(1)
            .find(Node::is_element)
    }
    let text = read(path, budget)?;
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(&text, options)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let items = doc
        .root_element()
        .children()
        .find(Node::is_element)
        .and_then(|node| field(node, "settings"))
        .filter(|n| n.has_tag_name("array"))
        .ok_or_else(|| format!("{}: {}", path.display(), t!("theme-import-invalid-file")))?;
    Ok(items
        .children()
        .filter(|n| n.has_tag_name("dict"))
        .filter_map(|item| {
            let settings = field(item, "settings")?;
            let mut rule = BTreeMap::new();
            if let Some(scope) = field(item, "scope").and_then(|n| n.text()) {
                rule.insert("scope".to_owned(), Json::String(scope.to_owned()));
            }
            rule.insert(
                "settings".to_owned(),
                Json::object(["foreground", "fontStyle"].into_iter().filter_map(|key| {
                    Some((key, Json::String(field(settings, key)?.text()?.to_owned())))
                })),
            );
            Some(Json::Object(rule))
        })
        .collect())
}
