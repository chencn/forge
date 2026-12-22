//! IDEA 系列编辑器的键位方案：配置目录中的 `options/keymap.xml` 记着当前方案的名字，用户自定的
//! 方案在 `keymaps` 目录中，各自写明继承的方案和改过键的操作。
//!
//! 自定的方案中列出的操作整组取代所继承方案中的键，没有键的操作表示去掉了全部键。

use std::path::Path;

use winc_i18n::t;
use winc_preview::xml::{Token, Tokens, attribute};

use super::*;

/// 继承链上自定方案的层数上限，超过时视为循环继承。
const MAX_DEPTH: usize = 16;

/// 自定方案中一个操作的 id 和它的各个键：第一段和组合键的第二段（键盘按键的写法）。
type Shortcuts = (String, Vec<(String, Option<String>)>);

/// 一个自定的方案：继承的方案名，以及改过键的各操作。
struct Keymap {
    parent: String,
    actions: Vec<Shortcuts>,
}

/// 列出配置目录 `dir` 的 `keymaps` 中所有自定方案名及是否为当前激活方案（当前激活的排最前）。
pub(super) fn list_profiles(dir: &Path, os: Os) -> Vec<(String, bool)> {
    let active = active_keymap(dir, os);
    let Ok(entries) = std::fs::read_dir(dir.join("keymaps")) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "xml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some((name, _)) = parse_keymap(&text)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names.sort_by(|a, b| {
        let a_active = active.as_deref() == Some(a.as_str());
        let b_active = active.as_deref() == Some(b.as_str());
        b_active.cmp(&a_active).then_with(|| a.cmp(b))
    });
    names
        .into_iter()
        .map(|name| {
            let is_active = active.as_deref() == Some(name.as_str());
            (name, is_active)
        })
        .collect()
}

/// 读取配置目录 `dir` 中指定或当前激活的键位方案；按键写法取 `os` 上的。
pub(super) fn read(dir: &Path, profile: Option<&str>, os: Os) -> Result<Imported, String> {
    let Some(mut name) = profile
        .map(str::to_owned)
        .or_else(|| active_keymap(dir, os))
    else {
        return Ok(Imported::default());
    };
    // 从当前方案沿继承链往上，直到内置的方案。
    let mut chain = Vec::new();
    let preset = loop {
        match builtin(&name) {
            Some(Some(preset)) => break preset,
            Some(None) => return Err(t!("keymap-import-unsupported", name = name)),
            None => {}
        }
        if chain.len() >= MAX_DEPTH {
            return Err(t!("keymap-import-unsupported", name = name));
        }
        let Some(keymap) = custom_keymap(dir, &name) else {
            return Err(t!("keymap-import-missing", name = name));
        };
        name = keymap.parent.clone();
        chain.push(keymap);
    };
    Ok(apply_chain(preset, &chain))
}

/// 读取独立的 `JetBrains` XML 键位方案文件 `path`。
pub(super) fn read_file(path: &Path) -> Result<Imported, String> {
    let shown = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|e| {
        let error = e.to_string();
        t!(
            "keymap-import-read-failed",
            path = shown.as_str(),
            error = error
        )
    })?;
    parse_file_text(&text, &shown, path.parent())
}

/// 解析独立的 `JetBrains` XML 键位方案文本 `text`。
pub(super) fn parse_file_text(
    text: &str,
    shown: &str,
    siblings: Option<&Path>,
) -> Result<Imported, String> {
    let Some((_, keymap)) = parse_keymap(text) else {
        return Err(t!("keymap-import-invalid", path = shown));
    };
    let mut chain = vec![keymap];
    let mut parent = chain[0].parent.clone();
    let preset = loop {
        match builtin(&parent) {
            Some(Some(preset)) => break preset,
            Some(None) => return Err(t!("keymap-import-unsupported", name = parent)),
            None => {}
        }
        if chain.len() >= MAX_DEPTH {
            return Err(t!("keymap-import-unsupported", name = parent));
        }
        let next = siblings.and_then(|dir| custom_keymap_in(dir, &parent));
        let Some(next) = next else {
            // 独立导出的 XML 可能找不到父级自定方案，回退到 IDEA 默认基线。
            break Preset::Idea;
        };
        parent = next.parent.clone();
        chain.push(next);
    };
    Ok(apply_chain(preset, &chain))
}

/// 按继承链（从上层父方案到当前方案）合入所有操作，并记录跳过的操作标识。
fn apply_chain(preset: Preset, chain: &[Keymap]) -> Imported {
    let mut custom = Custom::default();
    let mut skipped: Vec<String> = Vec::new();
    for keymap in chain.iter().rev() {
        let mut layer: Vec<(Action, Vec<Keys>)> = Vec::new();
        for (id, shortcuts) in &keymap.actions {
            let actions = ids::from_idea(id);
            if actions.is_empty() {
                if !skipped.iter().any(|s| s == id) {
                    skipped.push(id.clone());
                }
                continue;
            }
            let mut parsed_keys = Vec::new();
            for (first, second) in shortcuts {
                let first_s = stroke(first);
                let second_s = second.as_deref().map(stroke);
                let parsed = match (first_s, second_s) {
                    (Some(first), None) => (first, None),
                    (Some(first), Some(Some(second))) => (first, Some(second)),
                    _ => {
                        let label = match second {
                            Some(s) => format!("{id} ({first}, {s})"),
                            None => format!("{id} ({first})"),
                        };
                        if !skipped.iter().any(|s| s == &label) {
                            skipped.push(label);
                        }
                        continue;
                    }
                };
                if !parsed_keys.contains(&parsed) {
                    parsed_keys.push(parsed);
                }
            }
            for action in actions {
                let index = match layer.iter().position(|(a, _)| *a == action) {
                    Some(index) => index,
                    None => {
                        layer.push((action, Vec::new()));
                        layer.len() - 1
                    }
                };
                let keys = &mut layer[index].1;
                for &parsed in &parsed_keys {
                    if !keys.contains(&parsed) {
                        keys.push(parsed);
                    }
                }
            }
        }
        for (action, keys) in layer {
            custom.set(action, keys);
        }
    }
    Imported {
        preset,
        custom,
        skipped,
    }
}

/// 返回内置方案 `name` 对应的键位方案：IDEA 的默认方案为 [`Preset::Idea`]，VS Code、Eclipse
/// 方案为 [`Preset::VsCode`]、[`Preset::Eclipse`]，其他内置方案为 `Some(None)`；不是内置方案
/// 时返回 `None`。
fn builtin(name: &str) -> Option<Option<Preset>> {
    match name {
        "$default" | "Mac OS X 10.5+" | "Mac OS X" | "Default for XWin" | "Default for GNOME"
        | "Default for KDE" => Some(Some(Preset::Idea)),
        "VSCode" | "VSCode OSX" => Some(Some(Preset::VsCode)),
        "Eclipse" | "Eclipse (Mac OS X)" => Some(Some(Preset::Eclipse)),
        "Emacs"
        | "NetBeans 6.5"
        | "Sublime Text"
        | "Sublime Text (Mac OS X)"
        | "Visual Studio"
        | "Visual Studio OSX"
        | "Xcode"
        | "ReSharper"
        | "ReSharper OSX"
        | "macOS System Shortcuts" => Some(None),
        _ => None,
    }
}

/// 返回配置目录 `dir` 中记录的当前方案名；没有记录时返回 `None`（使用默认方案）。
///
/// 较新的版本按系统分目录记录（如 `options/mac/keymap.xml`），较旧的版本记在
/// `options/keymap.xml`。
fn active_keymap(dir: &Path, os: Os) -> Option<String> {
    let system = match os {
        Os::Mac => "mac",
        Os::Windows => "windows",
        Os::Linux => "linux",
    };
    let options = dir.join("options");
    [
        options.join(system).join("keymap.xml"),
        options.join("keymap.xml"),
    ]
    .iter()
    .find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        Tokens::new(&text).find_map(|token| match token {
            Token::Open {
                name: "active_keymap",
                attributes,
                ..
            } => attribute(attributes, "name").map(|name| name.into_owned()),
            _ => None,
        })
    })
}

/// 读取配置目录 `dir` 的 `keymaps` 中名为 `name` 的自定方案；找不到或读不了时返回 `None`。
fn custom_keymap(dir: &Path, name: &str) -> Option<Keymap> {
    custom_keymap_in(&dir.join("keymaps"), name)
}

/// 在目录 `dir` 中查找名为 `name` 的自定方案 XML；找不到或读不了时返回 `None`。
fn custom_keymap_in(dir: &Path, name: &str) -> Option<Keymap> {
    let entries = std::fs::read_dir(dir).ok()?;
    entries.flatten().find_map(|entry| {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "xml") {
            return None;
        }
        let text = std::fs::read_to_string(&path).ok()?;
        parse_keymap(&text)
            .filter(|(own, _)| own == name)
            .map(|(_, keymap)| keymap)
    })
}

/// 解析自定方案的 XML，返回方案名和内容。
fn parse_keymap(text: &str) -> Option<(String, Keymap)> {
    let mut tokens = Tokens::new(text);
    let (name, parent) = tokens.find_map(|token| match token {
        Token::Open {
            name: "keymap",
            attributes,
            ..
        } => Some((
            attribute(attributes, "name")?.into_owned(),
            attribute(attributes, "parent")?.into_owned(),
        )),
        _ => None,
    })?;
    let mut actions: Vec<Shortcuts> = Vec::new();
    for token in tokens {
        let Token::Open {
            name: tag,
            attributes,
            ..
        } = token
        else {
            continue;
        };
        match tag {
            "action" => {
                if let Some(id) = attribute(attributes, "id") {
                    actions.push((id.into_owned(), Vec::new()));
                }
            }
            "keyboard-shortcut" => {
                let first = attribute(attributes, "first-keystroke");
                let second = attribute(attributes, "second-keystroke");
                if let (Some((_, shortcuts)), Some(first)) = (actions.last_mut(), first) {
                    shortcuts.push((first.into_owned(), second.map(|s| s.into_owned())));
                }
            }
            // 鼠标快捷键（如 `ctrl button2`）与按键同样写在一段里，见 [`key_code`]。
            "mouse-shortcut" => {
                let keystroke = attribute(attributes, "keystroke");
                if let (Some((_, shortcuts)), Some(keystroke)) = (actions.last_mut(), keystroke) {
                    shortcuts.push((keystroke.into_owned(), None));
                }
            }
            _ => {}
        }
    }
    Some((name, Keymap { parent, actions }))
}

/// 解析一段按键的写法，如 `meta shift A`、`control OPEN_BRACKET`；认不出时返回 `None`。
fn stroke(text: &str) -> Option<Stroke> {
    let mut mods = Mods::NONE;
    let mut key = None;
    for token in text.split_whitespace() {
        match token {
            "meta" => mods = mods | Mods::META,
            "control" | "ctrl" => mods = mods | Mods::CTRL,
            "alt" | "altGraph" => mods = mods | Mods::ALT,
            "shift" => mods = mods | Mods::SHIFT,
            "pressed" => {}
            name if key.is_none() => key = Some(key_code(name)?),
            _ => return None,
        }
    }
    Some(Stroke { key: key?, mods })
}

/// 返回 IDEA 写法中的键名 `name` 对应的键。
fn key_code(name: &str) -> Option<KeyCode> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c
            .is_ascii_alphanumeric()
            .then(|| KeyCode::Char(c.to_ascii_lowercase()));
    }
    if let Some(digit) = name.strip_prefix("NUMPAD").filter(|d| d.len() == 1) {
        return digit
            .chars()
            .next()
            .filter(char::is_ascii_digit)
            .map(KeyCode::Numpad);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=24).contains(&n).then_some(KeyCode::F(n));
    }
    Some(match name {
        "ENTER" => KeyCode::Enter,
        "BACK_SPACE" => KeyCode::Backspace,
        "DELETE" => KeyCode::Delete,
        "TAB" => KeyCode::Tab,
        "SPACE" => KeyCode::Space,
        "ESCAPE" => KeyCode::Escape,
        "UP" => KeyCode::Up,
        "DOWN" => KeyCode::Down,
        "LEFT" => KeyCode::Left,
        "RIGHT" => KeyCode::Right,
        "PAGE_UP" => KeyCode::PageUp,
        "PAGE_DOWN" => KeyCode::PageDown,
        "HOME" => KeyCode::Home,
        "END" => KeyCode::End,
        "INSERT" => KeyCode::Insert,
        "OPEN_BRACKET" => KeyCode::Char('['),
        "CLOSE_BRACKET" => KeyCode::Char(']'),
        "SLASH" => KeyCode::Char('/'),
        "BACK_SLASH" => KeyCode::Char('\\'),
        "MINUS" => KeyCode::Char('-'),
        "EQUALS" => KeyCode::Char('='),
        "COMMA" => KeyCode::Char(','),
        "PERIOD" => KeyCode::Char('.'),
        "SEMICOLON" => KeyCode::Char(';'),
        "QUOTE" => KeyCode::Char('\''),
        "BACK_QUOTE" => KeyCode::Char('`'),
        "ADD" => KeyCode::Numpad('+'),
        "SUBTRACT" => KeyCode::Numpad('-'),
        "MULTIPLY" => KeyCode::Numpad('*'),
        "DIVIDE" => KeyCode::Numpad('/'),
        "DECIMAL" => KeyCode::Numpad('.'),
        // 鼠标的中键和两个侧键；左键、右键和双击各有固定的用途，不导入。
        "button2" => KeyCode::MouseMiddle,
        "button4" => KeyCode::MouseBack,
        "button5" => KeyCode::MouseForward,
        _ => return None,
    })
}
