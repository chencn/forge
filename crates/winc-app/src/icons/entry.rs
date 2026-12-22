//! 项目树条目图标（文件 / 目录 / Java 类型 / pom.xml / Spring 配置）。
//! 图标的 SVG 数据见 `forge_file_data.rs`，运行时用 `winc_preview::svg` 光栅化后贴到界面上。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;

use cpui_render::{Color, Frame, Rect};
use winc_preview::image::Pixels;

use super::forge_file_data as data;

/// 图标数据的查找表（首次使用时建立一次）。
struct Tables {
    extension: HashMap<&'static str, &'static str>,
    suffix: HashMap<&'static str, &'static str>,
    suffix_keys: Vec<&'static str>,
    file_name: HashMap<&'static str, &'static str>,
    folder: HashMap<&'static str, &'static str>,
    light: HashMap<&'static str, &'static str>,
    dark: HashMap<&'static str, &'static str>,
    folder_light: HashMap<&'static str, &'static str>,
    folder_dark: HashMap<&'static str, &'static str>,
    java_light: HashMap<&'static str, &'static str>,
    java_dark: HashMap<&'static str, &'static str>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut suffix_keys: Vec<&'static str> =
            data::SUFFIX_ICONS.iter().map(|(k, _)| *k).collect();
        suffix_keys.sort_by(|a, b| b.len().cmp(&a.len()));
        Tables {
            extension: data::EXTENSION_ICONS.iter().copied().collect(),
            suffix: data::SUFFIX_ICONS.iter().copied().collect(),
            suffix_keys,
            file_name: data::FILE_NAME_ICONS.iter().copied().collect(),
            folder: data::FOLDER_ICONS.iter().copied().collect(),
            light: data::ICONS_LIGHT.iter().copied().collect(),
            dark: data::ICONS_DARK.iter().copied().collect(),
            folder_light: data::FOLDER_KIND_LIGHT.iter().copied().collect(),
            folder_dark: data::FOLDER_KIND_DARK.iter().copied().collect(),
            java_light: data::JAVA_KIND_LIGHT.iter().copied().collect(),
            java_dark: data::JAVA_KIND_DARK.iter().copied().collect(),
        }
    })
}

/// 忽略文件统一使用灰圆加斜杠的 ignored 图标。
const IGNORED_FILE: &str = "expui/fileTypes/ignored.svg";
const IGNORED_FILE_NAMES: &[&str] = &[
    ".dockerignore",
    ".npmignore",
    ".prettierignore",
    ".eslintignore",
    ".stylelintignore",
    ".hgignore",
    ".ignore",
    ".rgignore",
    ".fdignore",
    ".helmignore",
    ".vscodeignore",
    ".gcloudignore",
    ".slugignore",
    ".cfignore",
    ".bzrignore",
    ".containerignore",
];
/// 取图标相对路径对应的 SVG 原文（深色缺省回退浅色）。
fn icon_svg(path: &str, dark: bool) -> Option<&'static str> {
    let t = tables();
    if !dark {
        return t.light.get(path).copied();
    }
    let darker = path
        .strip_suffix(".svg")
        .map(|stem| format!("{stem}_dark.svg"));
    if let Some(darker) = darker {
        if let Some(svg) = t.dark.get(darker.as_str()) {
            return Some(*svg);
        }
    }
    t.light.get(path).copied()
}

/// 解析文件（非目录）的图标相对路径。
fn resolve_file_icon_path(base_name: &str) -> &'static str {
    let t = tables();
    let lower = base_name.to_lowercase();
    if IGNORED_FILE_NAMES.contains(&lower.as_str()) {
        return IGNORED_FILE;
    }
    if let Some(hit) = t.file_name.get(lower.as_str()) {
        return hit;
    }
    if lower.starts_with("docker") {
        return t
            .file_name
            .get("docker-compose.yml")
            .copied()
            .unwrap_or(data::DEFAULT_FILE);
    }
    for suffix in &t.suffix_keys {
        let tail = format!(".{suffix}");
        if lower.ends_with(&tail) {
            return t.suffix.get(suffix).copied().unwrap_or(data::DEFAULT_FILE);
        }
    }
    let dot = lower.rfind('.');
    let ext = match dot {
        Some(i) if i > 0 => &lower[i + 1..],
        Some(_) => &lower[1..],
        None => "",
    };
    let key = if ext.is_empty() { lower.as_str() } else { ext };
    t.extension.get(key).copied().unwrap_or(data::DEFAULT_FILE)
}

/// 按目录名和路径判断目录角色。
fn folder_kind(name: &str, path: Option<&Path>) -> &'static str {
    let lower = name.to_lowercase();
    if lower == ".github" {
        return "github";
    }
    if lower == "node_modules" {
        return "library";
    }
    if let Some(path) = path {
        let norm = path.to_string_lossy().replace('\\', "/").to_lowercase();
        let parts: Vec<&str> = norm.split('/').collect();
        let sets = ["main", "test"];
        let langs = ["java", "kotlin", "groovy", "scala"];
        // resourcesRootKind：只有 src/{main,test}/resources 这一层。
        for i in 0..parts.len() {
            if i + 2 >= parts.len() {
                break;
            }
            if parts[i] == "src" && sets.contains(&parts[i + 1]) && parts[i + 2] == "resources" {
                if parts.len() == i + 3 {
                    return if parts[i + 1] == "test" {
                        "testResources"
                    } else {
                        "resources"
                    };
                }
                break;
            }
        }
        // jvmSourceRootLanguage / isUnderJvmSourceRoot：src/{main,test}/{java,kotlin,groovy,scala}
        for i in 0..parts.len() {
            if i + 2 >= parts.len() {
                break;
            }
            if parts[i] == "src" && sets.contains(&parts[i + 1]) && langs.contains(&parts[i + 2]) {
                let below = parts.len() - (i + 3);
                if below == 0 {
                    return if norm.contains("/src/test/") {
                        "test"
                    } else {
                        "source"
                    };
                }
                return "package";
            }
        }
    }
    "plain"
}

/// 解析 .java 文件的顶层声明种类。
mod java_kind {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    const MAX_BYTES: u64 = 256 * 1024;

    /// 构建产物里的 .java 不读。
    fn eligible_path(path: &Path) -> bool {
        let norm = path.to_string_lossy().replace('\\', "/");
        let local = norm.starts_with('/')
            || (norm.len() >= 3
                && norm.as_bytes()[0].is_ascii_alphabetic()
                && norm.as_bytes()[1] == b':'
                && norm.as_bytes()[2] == b'/');
        if !local || norm.starts_with("//") {
            return false;
        }
        !norm.to_lowercase().split('/').any(|seg| {
            matches!(
                seg,
                "target" | "build" | "out" | "generated" | "generated-sources"
            )
        })
    }

    /// 把注释与字符串字面量（含 text block）掩成空格，保留换行。
    fn mask_comments_and_literals(source: &str) -> String {
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            Code,
            LineComment,
            BlockComment,
            Str,
            Char,
            TextBlock,
        }
        let bytes = source.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0;
        let mut state = State::Code;
        let push_masked = |out: &mut Vec<u8>, ch: u8| {
            if ch == b'\r' || ch == b'\n' {
                out.push(ch);
            } else {
                out.push(b' ');
            }
        };
        while i < bytes.len() {
            let c = bytes[i];
            let next2 = if i + 1 < bytes.len() {
                &bytes[i..i + 2]
            } else {
                &bytes[i..]
            };
            let next3 = if i + 2 < bytes.len() {
                &bytes[i..i + 3]
            } else {
                &bytes[i..]
            };
            match state {
                State::Code => {
                    if next2 == b"//" {
                        out.extend_from_slice(b"  ");
                        i += 2;
                        state = State::LineComment;
                    } else if next2 == b"/*" {
                        out.extend_from_slice(b"  ");
                        i += 2;
                        state = State::BlockComment;
                    } else if next3 == b"\"\"\"" {
                        out.extend_from_slice(b"   ");
                        i += 3;
                        state = State::TextBlock;
                    } else if c == b'"' {
                        push_masked(&mut out, c);
                        i += 1;
                        state = State::Str;
                    } else if c == b'\'' {
                        push_masked(&mut out, c);
                        i += 1;
                        state = State::Char;
                    } else {
                        out.push(c);
                        i += 1;
                    }
                }
                State::LineComment => {
                    push_masked(&mut out, c);
                    i += 1;
                    if c == b'\n' {
                        state = State::Code;
                    }
                }
                State::BlockComment => {
                    if next2 == b"*/" {
                        out.extend_from_slice(b"  ");
                        i += 2;
                        state = State::Code;
                    } else {
                        push_masked(&mut out, c);
                        i += 1;
                    }
                }
                State::TextBlock => {
                    if next3 == b"\"\"\"" {
                        out.extend_from_slice(b"   ");
                        i += 3;
                        state = State::Code;
                    } else {
                        push_masked(&mut out, c);
                        i += 1;
                    }
                }
                State::Str | State::Char => {
                    if c == b'\\' {
                        push_masked(&mut out, c);
                        i += 1;
                        if i < bytes.len() {
                            push_masked(&mut out, bytes[i]);
                            i += 1;
                        }
                    } else {
                        push_masked(&mut out, c);
                        i += 1;
                        if (state == State::Str && c == b'"')
                            || (state == State::Char && c == b'\'')
                        {
                            state = State::Code;
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_ident_start(c: u8) -> bool {
        c == b'_' || c == b'$' || c.is_ascii_alphabetic()
    }
    fn is_ident_part(c: u8) -> bool {
        is_ident_start(c) || c.is_ascii_digit()
    }
    fn is_ws(c: u8) -> bool {
        matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
    }

    /// 从 `i` 起跳过空白并读一个 Java 标识符；返回标识符和其后的位置。
    fn read_ident(s: &[u8], mut i: usize) -> Option<(&str, usize)> {
        while i < s.len() && is_ws(s[i]) {
            i += 1;
        }
        if i >= s.len() || !is_ident_start(s[i]) {
            return None;
        }
        let start = i;
        i += 1;
        while i < s.len() && is_ident_part(s[i]) {
            i += 1;
        }
        std::str::from_utf8(&s[start..i]).ok().map(|id| (id, i))
    }

    /// 找下一个顶层声明（`@interface X` 或 `class|interface|enum|record X`）的位置与名字/种类。
    fn next_decl(s: &str, from: usize) -> Option<(usize, usize, &'static str, String)> {
        let bytes = s.as_bytes();
        let mut i = from;
        while i < bytes.len() {
            // @interface
            if bytes[i] == b'@' && s[i..].starts_with("@interface") {
                let after = i + "@interface".len();
                if after >= bytes.len() || !is_ident_part(bytes[after]) {
                    // 后面必须有空白
                    if after < bytes.len() && is_ws(bytes[after]) {
                        if let Some((name, end)) = read_ident(bytes, after) {
                            return Some((i, end, "annotation", name.to_string()));
                        }
                    }
                }
            }
            if is_ident_start(bytes[i]) && (i == 0 || !is_ident_part(bytes[i - 1])) {
                for kw in ["class", "interface", "enum", "record"] {
                    if s[i..].starts_with(kw) {
                        let after = i + kw.len();
                        if after < bytes.len()
                            && is_ws(bytes[after])
                            && !s[i..].starts_with("class_")
                        {
                            if let Some((name, end)) = read_ident(bytes, after) {
                                let kind = match kw {
                                    "class" => "class",
                                    "interface" => "interface",
                                    "enum" => "enum",
                                    _ => "record",
                                };
                                return Some((i, end, kind, name.to_string()));
                            }
                        }
                    }
                }
                while i < bytes.len() && is_ident_part(bytes[i]) {
                    i += 1;
                }
                continue;
            }
            i += 1;
        }
        None
    }

    /// 跳过泛型参数 `<T>`，返回剥掉泛型与空白后的尾串。
    fn strip_type_params(tail: &str) -> &str {
        let bytes = tail.as_bytes();
        let mut i = 0;
        while i < bytes.len() && is_ws(bytes[i]) {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'<' {
            return &tail[i..];
        }
        let mut depth = 0i32;
        while i < bytes.len() {
            match bytes[i] {
                b'<' => depth += 1,
                b'>' => {
                    depth -= 1;
                    if depth == 0 {
                        return &tail[i + 1..];
                    }
                }
                _ => {}
            }
            i += 1;
        }
        ""
    }

    fn extends_exception(tail: &str) -> bool {
        let s = strip_type_params(tail);
        let bytes = s.as_bytes();
        let mut i = 0;
        while i + "extends".len() <= bytes.len() {
            if s[i..].starts_with("extends")
                && (i == 0 || !is_ident_part(bytes[i - 1]))
                && (i + 7 >= bytes.len() || !is_ident_part(bytes[i + 7]))
            {
                let mut j = i + 7;
                while j < bytes.len() && is_ws(bytes[j]) {
                    j += 1;
                }
                if s[j..].starts_with("java.lang.") {
                    j += "java.lang.".len();
                }
                for name in ["RuntimeException", "Exception", "Throwable", "Error"] {
                    if s[j..].starts_with(name) {
                        let end = j + name.len();
                        if end >= bytes.len() || !is_ident_part(bytes[end]) {
                            return true;
                        }
                    }
                }
            }
            i += 1;
        }
        false
    }

    /// 判定 Java 文件的图标种类；认不出返回 `None`。
    pub fn detect(file_name: &str, source: &str) -> Option<&'static str> {
        let leaf = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
        if !leaf.to_lowercase().ends_with(".java") {
            return None;
        }
        let base = &leaf[..leaf.len() - ".java".len()];
        let masked = mask_comments_and_literals(source);
        let bytes = masked.as_bytes();
        let mut brace_depth = 0i32;
        let mut scan = 0usize;
        let mut from = 0usize;
        while let Some((start, end, kind, name)) = next_decl(&masked, from) {
            // 统计 match 之前的括号深度
            while scan < start {
                match bytes[scan] {
                    b'{' => brace_depth += 1,
                    b'}' => brace_depth = (brace_depth - 1).max(0),
                    _ => {}
                }
                scan += 1;
            }
            from = end;
            if brace_depth != 0 || name != base {
                continue;
            }
            match kind {
                "annotation" => return Some("java.annotation"),
                "interface" => return Some("java.interface"),
                "enum" => return Some("java.enum"),
                "record" => return Some("java.record"),
                _ => {
                    let decl_end = masked[end..]
                        .find('{')
                        .map(|p| end + p)
                        .unwrap_or(masked.len());
                    let tail = &masked[end..decl_end];
                    if extends_exception(tail) {
                        return Some("java.exception");
                    }
                    return Some("java.class");
                }
            }
        }
        None
    }

    /// 读 `.java` 文件判定图标种类；缓存按（路径、修改时间）。
    pub fn file_kind(path: &Path) -> Option<&'static str> {
        thread_local! {
            static CACHE: RefCell<HashMap<PathBuf, (SystemTime, Option<&'static str>)>> =
                RefCell::new(HashMap::new());
        }
        if !eligible_path(path) {
            return None;
        }
        let name = path.file_name()?.to_string_lossy().to_string();
        if !name.to_lowercase().ends_with(".java") {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mtime = meta.modified().ok()?;
        if let Some(hit) = CACHE.with(|c| c.borrow().get(path).copied()) {
            if hit.0 == mtime {
                return hit.1;
            }
        }
        let source = std::fs::read(path)
            .ok()
            .filter(|b| b.len() as u64 <= MAX_BYTES)
            .map(|b| String::from_utf8_lossy(&b).into_owned())?;
        let kind = detect(&name, &source);
        CACHE.with(|c| {
            c.borrow_mut().insert(path.to_path_buf(), (mtime, kind));
        });
        kind
    }
}

type CacheKey = (String, u32);
thread_local! {
    static PIXELS: RefCell<HashMap<CacheKey, Rc<Pixels>>> = RefCell::new(HashMap::new());
}

/// 把 SVG 原文光栅化成 `px` 见方的位图，带线程内缓存。
fn rasterize(key: String, svg: &str, px: u32) -> Option<Rc<Pixels>> {
    let px = px.max(1);
    if let Some(hit) = PIXELS.with(|c| c.borrow().get(&(key.clone(), px)).cloned()) {
        return Some(hit);
    }
    let drawing = winc_preview::svg::Drawing::parse_icon(svg).ok()?;
    let pixels = Rc::new(drawing.render(px, px));
    PIXELS.with(|c| {
        c.borrow_mut().insert((key, px), pixels.clone());
    });
    Some(pixels)
}

/// 解析条目应画的图标并直接画到 `rect`（16×16 逻辑像素）。
///
/// 依次判断 Java 类型图标、`pom.xml` 的 Maven 字形、Maven 工程里的 Spring 配置叶子、
/// 目录（folderKind / 专属文件夹图标）、普通文件图标。
/// 数据缺失时返回 `false`，调用方继续用单色图标兜底。
#[allow(clippy::too_many_arguments)]
pub fn draw_entry_icon(
    frame: &mut Frame<'_>,
    rect: Rect,
    name: &str,
    is_dir: bool,
    path: Option<&Path>,
    dark: bool,
    maven_project: bool,
    clip: Rect,
) -> bool {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let scale = frame.scale().max(1.0);
    let px = (rect.w * scale).round().max(1.0) as u32;

    if !is_dir {
        // 1) Java 顶层声明（class / interface / enum / annotation / record / exception）
        if base.to_lowercase().ends_with(".java") {
            if let Some(p) = path {
                if let Some(kind) = java_kind::file_kind(p) {
                    let t = tables();
                    let table = if dark { &t.java_dark } else { &t.java_light };
                    if let Some(svg) = table.get(kind).copied() {
                        let key = format!("{}:{kind}", if dark { "J" } else { "j" });
                        if let Some(pixels) = rasterize(key, svg, px) {
                            frame.pixels_scaled(
                                rect,
                                pixels.width,
                                pixels.height,
                                &pixels.rgba,
                                clip,
                            );
                            return true;
                        }
                    }
                }
            }
        }
        // 2) pom.xml → 侧栏那枚 Maven 的 M
        if base.to_lowercase() == "pom.xml" {
            super::forge::maven_size(frame, center, rect.w, Color::hex(0x3871E1), clip);
            return true;
        }
        // 3) Java（Maven）工程里的 Spring 配置：application.yml / application-dev.yaml 这一族
        if maven_project && is_spring_config(base) {
            let color = Color::hex(if dark { 0x6DB083 } else { 0x338555 });
            super::forge::run_kind(
                frame,
                center,
                rect.w,
                crate::app::terminal::run::RunIconKind::Spring,
                color,
                clip,
            );
            return true;
        }
    }

    // 4) 目录 / 包图标
    if is_dir {
        let kind = folder_kind(base, path);
        if kind != "plain" {
            let t = tables();
            let table = if dark {
                &t.folder_dark
            } else {
                &t.folder_light
            };
            if let Some(svg) = table.get(kind).copied() {
                let key = format!("{}:{kind}", if dark { "F" } else { "f" });
                if let Some(pixels) = rasterize(key, svg, px) {
                    frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
                    return true;
                }
            }
        }
        // Forge：普通目录按 FOLDER_ICONS 查专属图标（.git、.idea 等），查不到用 DEFAULT_FOLDER
        let t = tables();
        let lower = base.to_lowercase();
        let icon_path = t
            .folder
            .get(lower.as_str())
            .copied()
            .unwrap_or(data::DEFAULT_FOLDER);
        if let Some(svg) = icon_svg(icon_path, dark) {
            let key = format!("{}:{icon_path}", if dark { "D" } else { "L" });
            if let Some(pixels) = rasterize(key, svg, px) {
                frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
                return true;
            }
        }
        return false;
    }

    // 5) 普通文件：按文件名 / 后缀 / 扩展名依次解析
    let icon_path = resolve_file_icon_path(base);
    if let Some(svg) = icon_svg(icon_path, dark) {
        let key = format!("{}:{icon_path}", if dark { "D" } else { "L" });
        if let Some(pixels) = rasterize(key, svg, px) {
            frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
            return true;
        }
    }
    false
}

/// 按 `.java` 源文件画 Java 类型图标。
///
/// 与文件树里的 Java 源文件图标同一份数据（class / interface / enum / annotation / record / exception）。
pub fn draw_java_file_icon(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    path: &Path,
    dark: bool,
    clip: Rect,
) -> bool {
    let Some(kind) = java_kind::file_kind(path) else {
        return false;
    };
    let t = tables();
    let table = if dark { &t.java_dark } else { &t.java_light };
    let Some(svg) = table.get(kind).copied() else {
        return false;
    };
    let scale = frame.scale().max(1.0);
    let px = (size * scale).round().max(1.0) as u32;
    let key = format!("{}:{kind}", if dark { "J" } else { "j" });
    let Some(pixels) = rasterize(key, svg, px) else {
        return false;
    };
    let rect = Rect::new(center.0 - size / 2.0, center.1 - size / 2.0, size, size);
    frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
    true
}

/// `^application(?:-[^.]+)?\.ya?ml$`（不区分大小写）。
fn is_spring_config(name: &str) -> bool {
    let lower = name.to_lowercase();
    for ext in [".yml", ".yaml"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            if let Some(rest) = stem.strip_prefix("application") {
                if rest.is_empty() {
                    return true;
                }
                if let Some(after) = rest.strip_prefix('-') {
                    return !after.is_empty() && !after.contains('.');
                }
            }
        }
    }
    false
}
