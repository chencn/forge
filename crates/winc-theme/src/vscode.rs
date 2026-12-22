//! 从本机 VS Code 配色文件读取基本颜色，交给现有主题格式生成预览和可独立使用的文件。

mod colors;
mod sources;
pub use sources::{Source, installed};

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use winc_config::Json;
use winc_i18n::t;

use super::list::BuiltIn;
use super::{Color, Palette, SYNTAX_COUNT, Tokens, custom, luminance, mix};

/// 导入自 VS Code 配色文件的结果。
#[derive(Debug)]
pub struct Import {
    /// 主题显示名称。
    pub name: String,
    /// 生成的调色板。
    pub palette: Palette,
    /// 无法转换而跳过的规则数。
    pub skipped: usize,
    tokens: Tokens,
    base: &'static str,
}

impl Import {
    /// 生成可独立保存的 Winc 主题文件内容。
    pub fn file(&self, name: &str) -> String {
        custom::theme_file(name, self.base, &self.tokens)
    }
}

// 一个普通的配色文件通常在几百 KB 以内。对整条继承链共用读取预算。
const BYTE_LIMIT: usize = 16 * 1024 * 1024;

#[allow(
    clippy::disallowed_methods,
    reason = "读取用户选择的本机主题和扩展清单"
)]
fn read(path: &Path, budget: &mut usize) -> Result<String, String> {
    let mut read = || -> std::io::Result<String> {
        if !std::fs::metadata(path)?.is_file() {
            return Err(std::io::Error::other(t!("theme-import-invalid-file")));
        }
        let file = std::fs::File::open(path)?;
        let mut text = String::new();
        file.take(*budget as u64 + 1).read_to_string(&mut text)?;
        *budget = budget
            .checked_sub(text.len())
            .ok_or_else(|| std::io::Error::other(t!("theme-import-too-large")))?;
        Ok(text)
    };
    read().map_err(|error| format!("{}: {error}", path.display()))
}

fn json(path: &Path, budget: &mut usize) -> Result<Json, String> {
    Json::parse_jsonc(&read(path, budget)?)
        .map(|(value, _)| value)
        .ok_or_else(|| {
            format!(
                "{}: {}",
                path.display(),
                t!("config-custom-theme-invalid-json")
            )
        })
}

fn relative(path: &Path, value: &str) -> Result<PathBuf, String> {
    let child = Path::new(value);
    if value.is_empty()
        || child.has_root()
        || child
            .components()
            .any(|part| matches!(part, std::path::Component::Prefix(_)))
    {
        return Err(format!("{}: {value}", path.display()));
    }
    Ok(path.with_file_name(child))
}

#[derive(Default)]
struct Layers {
    /// 只允许读取这一目录（已规范化）之内的文件，`None` 时不限制。
    root: Option<PathBuf>,
    colors: BTreeMap<String, Json>,
    rules: Vec<Json>,
    kind: Option<String>,
    name: Option<String>,
    skipped: usize,
}

impl Layers {
    /// 规范化 `path`。限定了目录而文件在目录之外时返回错误。
    fn confine(&self, path: &Path) -> Result<PathBuf, String> {
        let canonical = winc_config::files::canonicalize(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        match &self.root {
            Some(root) if !canonical.starts_with(root) => Err(format!(
                "{}: {}",
                path.display(),
                t!("cmd-cli-plugin-import-outside")
            )),
            _ => Ok(canonical),
        }
    }

    fn load(
        &mut self,
        path: &Path,
        parents: &mut Vec<PathBuf>,
        budget: &mut usize,
    ) -> Result<(), String> {
        let canonical = self.confine(path)?;
        if parents.len() >= 32 || parents.contains(&canonical) {
            return Err(format!(
                "{}: {}",
                path.display(),
                t!("theme-import-inheritance")
            ));
        }
        let data = json(path, budget)?;
        if ["include", "colors", "tokenColors", "semanticTokenColors"]
            .iter()
            .all(|key| data.get(key).is_none())
        {
            return Err(format!(
                "{}: {}",
                path.display(),
                t!("theme-import-invalid-file")
            ));
        }
        parents.push(canonical);
        let invalid = |field: &str| {
            format!(
                "{}: {field}: {}",
                path.display(),
                t!("theme-import-invalid-file")
            )
        };
        if let Some(base) = data.get("include") {
            self.load(
                &relative(path, base.as_str().ok_or_else(|| invalid("include"))?)?,
                parents,
                budget,
            )?;
        }
        parents.pop();
        if let Some(colors) = data.get("colors") {
            self.colors
                .extend(colors.as_object().ok_or_else(|| invalid("colors"))?.clone());
        }
        if let Some(tokens) = data.get("tokenColors") {
            if let Some(file) = tokens.as_str() {
                let path = self.confine(&relative(path, file)?)?;
                self.rules.extend(sources::textmate(&path, budget)?);
            } else {
                self.rules
                    .extend_from_slice(tokens.as_array().ok_or_else(|| invalid("tokenColors"))?);
            }
        }
        self.skipped += data
            .get("semanticTokenColors")
            .and_then(Json::as_object)
            .map_or(0, BTreeMap::len);
        if let Some(kind) = data.get("type").and_then(Json::as_str) {
            self.kind = Some(kind.to_owned());
        }
        // 子文件未命名时用自己的文件名，不能沿用继承的主题名。
        self.name = data.get("name").and_then(Json::as_str).map(str::to_owned);
        Ok(())
    }
}

fn rgba(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let long = hex.len() >= 6;
    let byte = |i| {
        if long {
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()
        } else {
            u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|n| n * 17)
        }
    };
    let mut color = Color::hex(u32::from_be_bytes([0, byte(0)?, byte(1)?, byte(2)?]));
    if matches!(hex.len(), 4 | 8) {
        color.a = f32::from(byte(3)?) / 255.0;
    }
    Some(color)
}

// 用户主题保存为六位十六进制数，预览也使用取整后的同一颜色。
fn over(color: Color, background: Color) -> Color {
    if color.a == 1.0 {
        return color;
    }
    let c = mix(color, background, color.a);
    let byte = |v: f32| (v * 255.0).round() as u8;
    Color::hex(u32::from_be_bytes([0, byte(c.r), byte(c.g), byte(c.b)]))
}

/// 按作用域规则得出的语法色，下标同 [`Tokens::resolved_syntax`]。
///
/// 没有作用域的规则给出普通文字的颜色。没有前景色、不是任何语法色的生效规则或带字体样式的
/// 规则计入跳过的数量。
fn syntax(layers: &mut Layers) -> [Option<Color>; SYNTAX_COUNT] {
    let mut colors = [None; SYNTAX_COUNT];
    // 每个语法色当前生效的规则：代表作用域的序号、选择器段数、规则序号和颜色。
    let mut best: [Option<(usize, usize, usize, Color)>; SYNTAX_COUNT] = [None; SYNTAX_COUNT];
    let mut scoped = Vec::new();
    for (index, rule) in layers.rules.iter().enumerate() {
        let settings = rule.get("settings");
        let Some(fg) = settings
            .and_then(|s| s.get("foreground"))
            .and_then(Json::as_str)
            .and_then(rgba)
        else {
            layers.skipped += 1;
            continue;
        };
        let Some(scope) = rule.get("scope") else {
            colors[0] = Some(fg);
            continue;
        };
        let styled = settings.and_then(|s| s.get("fontStyle")).is_some();
        scoped.push((index, styled));
        let scopes = scope.as_array().unwrap_or(std::slice::from_ref(scope));
        for selector in scopes
            .iter()
            .filter_map(Json::as_str)
            .flat_map(|s| s.split(','))
            .map(str::trim)
        {
            for (key, names) in colors::SCOPES {
                for (rank, name) in names.iter().enumerate() {
                    let Some(depth) = colors::specificity(selector, name) else {
                        continue;
                    };
                    // 规则按出现顺序处理，同样具体的匹配由后出现的规则替换。
                    if best[key].is_none_or(|(r, d, ..)| rank < r || (rank == r && depth >= d)) {
                        best[key] = Some((rank, depth, index, fg));
                    }
                }
            }
        }
    }
    for (index, styled) in scoped {
        let used = best
            .iter()
            .flatten()
            .any(|&(_, _, winner, _)| winner == index);
        if !used || styled {
            layers.skipped += 1;
        }
    }
    for (color, found) in colors.iter_mut().zip(best).skip(1) {
        *color = found.map(|(.., fg)| fg);
    }
    colors
}

/// 加载继承的颜色和语法规则。扩展声明的名称、外观优先于文件本身。
///
/// # Errors
///
/// 文件无法读取、格式无效或超过大小预算时返回原因。
pub fn convert(
    path: &Path,
    source: Option<&Source>,
    fallback_dark: bool,
) -> Result<Import, String> {
    convert_in(Layers::default(), path, source, fallback_dark)
}

/// 同 [`convert`]，但主题文件及其引用的文件都须位于目录 `root` 之内，解析符号链接之后也是。
///
/// # Errors
///
/// 路径超出 `root`、文件无法读取、格式无效或超过大小预算时返回原因。
pub fn convert_inside(root: &Path, path: &Path, source: &Source) -> Result<Import, String> {
    let root =
        winc_config::files::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let layers = Layers {
        root: Some(root),
        ..Layers::default()
    };
    convert_in(layers, path, Some(source), source.dark)
}

fn convert_in(
    mut layers: Layers,
    path: &Path,
    source: Option<&Source>,
    fallback_dark: bool,
) -> Result<Import, String> {
    layers.load(path, &mut Vec::new(), &mut { BYTE_LIMIT })?;
    let syntax = syntax(&mut layers);
    let lookup = |key: &str| -> Result<Option<Color>, String> {
        let Some(value) = layers.colors.get(key) else {
            return Ok(None);
        };
        if matches!(value, Json::Null) {
            return Ok(None);
        }
        value.as_str().and_then(rgba).map(Some).ok_or_else(|| {
            format!(
                "{}: {key}: {}",
                path.display(),
                t!("theme-import-invalid-color")
            )
        })
    };
    let background = lookup(colors::BACKGROUND)?;
    let dark = source
        .map(|s| s.dark)
        .or(match layers.kind.as_deref() {
            Some("dark" | "hc" | "hcDark") => Some(true),
            Some("light" | "hcLight") => Some(false),
            _ => None,
        })
        .or_else(|| background.map(|c| luminance(c) < 0.35))
        .unwrap_or(fallback_dark);
    let base = BuiltIn::closest(dark, background);
    let mut tokens = base.tokens;
    if let Some(c) = background {
        tokens.card = over(c, tokens.card);
    }
    let card = tokens.card;
    for (i, color) in syntax.into_iter().enumerate() {
        if let Some(c) = color {
            tokens.set_syntax(i, over(c, card));
        }
    }
    for &(slot, keys) in colors::WORKBENCH {
        if let Some(c) = keys.iter().find_map(|key| lookup(key).transpose()) {
            *slot.color(&mut tokens) = over(c?, card);
        }
    }
    let name = source
        .map(|s| s.name.as_str())
        .or(layers.name.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| path.file_stem()?.to_str())
        .unwrap_or("VS Code")
        .to_owned();
    Ok(Import {
        name,
        palette: base.build(tokens),
        tokens,
        skipped: layers.skipped,
        base: base.id,
    })
}
