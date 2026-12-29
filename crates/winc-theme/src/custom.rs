//! 用户主题的 JSONC 解析和配色构建。

use winc_config::Json;
use winc_i18n::t;

use super::list::BuiltIn;
use super::{Color, Palette, Tokens};

/// 用户主题的标识、显示名、外观及配色。
#[derive(Debug)]
pub(super) struct UserTheme {
    /// 文件名去掉扩展名后的标识。
    pub(super) id: String,
    /// 主题的显示名称。
    pub(super) name: String,
    /// 是否为深色主题。
    pub(super) dark: bool,
    /// 继承的内置主题 id；没写 `base` 时是同一外观的默认主题。
    pub(super) base: &'static str,
    /// 合并了文件中颜色之后的基本颜色。
    pub(super) tokens: Tokens,
    /// 构建完成的配色。
    pub(super) palette: Palette,
}

/// `colors` 中单独一种颜色的键，顺序即新建主题文件中的顺序。
const COLOR_KEYS: [&str; 11] = [
    "frame",
    "card",
    "popup",
    "text",
    "textMuted",
    "textDim",
    "accent",
    "accentFill",
    "selection",
    "error",
    "warning",
];
/// `colors.gutter` 的键：普通行、光标所在行的行号。
const GUTTER_KEYS: [&str; 2] = ["normal", "current"];
/// `colors.git` 的键。
const GIT_KEYS: [&str; 6] = [
    "modified",
    "added",
    "deleted",
    "conflict",
    "untracked",
    "ignored",
];
/// `colors.diff` 的键：修改、新增、删除。
const DIFF_KEYS: [&str; 3] = ["modified", "added", "deleted"];
/// `colors.syntax` 的键，顺序同 [`Tokens::resolved_syntax`]。
const SYNTAX_KEYS: [&str; super::SYNTAX_COUNT] = [
    "text",
    "keyword",
    "type",
    "string",
    "number",
    "comment",
    "function",
    "decorator",
    "property",
    "interpolation",
    "variable",
    "parameter",
    "constant",
    "namespace",
    "builtin",
    "operator",
    "tag",
    "attribute",
    "escape",
    "macro",
];
/// `colors.ansi` 的键，顺序同 `Tokens::ansi`。
pub const ANSI_KEYS: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "brightBlack",
    "brightRed",
    "brightGreen",
    "brightYellow",
    "brightBlue",
    "brightMagenta",
    "brightCyan",
    "brightWhite",
];

struct ColorGroup {
    name: &'static str,
    keys: &'static [&'static str],
    fields: &'static [ColorField],
}

struct ColorField {
    value: fn(&mut Overrides) -> &mut Option<Color>,
    resolved: fn(&Palette) -> Color,
    sources: &'static [&'static str],
}

/// 同一份对照表用于解析、导入和生成主题文件，字段顺序也是文件中的顺序。
macro_rules! color_groups {
    ($($group:literal { $($key:literal => $field:ident [$($source:literal),*],)+ })+) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub(super) struct Overrides {
            $($( $field: Option<Color>, )+)+
        }

        impl Overrides {
            pub(super) const NONE: Self = Self { $($( $field: None, )+)+ };

            fn apply_fields(&self, p: &mut Palette) {
                $($( if let Some(color) = self.$field { p.$field = color; } )+)+
            }
        }

        const GROUPS: &[ColorGroup] = &[$(ColorGroup {
            name: $group,
            keys: &[$($key),+],
            fields: &[$(ColorField {
                value: |o| &mut o.$field,
                resolved: |p| p.$field,
                sources: &[$($source),*],
            }),+],
        }),+];
    };
}

color_groups! {
    "find" {
        "match" => search_match ["editor.findMatchHighlightBackground"],
        "current" => search_current ["editor.findMatchBackground"],
        "ruler" => search_ruler ["editorOverviewRuler.findMatchForeground"],
    }
    "terminal" {
        "foreground" => terminal_fg ["terminal.foreground"],
        "background" => terminal_bg ["terminal.background"],
        "cursor" => terminal_cursor ["terminalCursor.foreground"],
        "cursorText" => terminal_cursor_text ["terminalCursor.background"],
        "selection" => terminal_selection ["terminal.selectionBackground"],
    }
    "editor" {
        "caret" => caret ["editorCursor.foreground"],
        "currentLine" => current_line ["editor.lineHighlightBackground"],
        "selectionInactive" => selection_inactive ["editor.inactiveSelectionBackground"],
        "occurrence" => occurrence ["editor.wordHighlightBackground"],
        "matchBrace" => match_brace ["editorBracketMatch.background"],
        "indentGuide" => indent_guide [
            "editorIndentGuide.background1", "editorIndentGuide.background"
        ],
        "indentGuideActive" => indent_guide_active [
            "editorIndentGuide.activeBackground1", "editorIndentGuide.activeBackground"
        ],
    }
}

impl Overrides {
    pub(super) fn apply(&self, p: &mut Palette) {
        self.apply_fields(p);
        if let Some(bg) = self.terminal_bg {
            p.terminal_bg = super::opaque(bg, p.editor_bg);
            p.terminal_cursor_text = self.terminal_cursor_text.unwrap_or(p.terminal_bg);
        }
        // 未指定终端颜色时，光标沿用编辑区光标，组字沿用界面文字颜色，失焦选区沿用列表失焦底色。
        p.terminal_cursor = self.terminal_cursor.unwrap_or(p.caret);
        p.terminal_preedit = self.terminal_fg.unwrap_or(p.text);
        p.terminal_selection_inactive = self.terminal_selection.unwrap_or(p.selected_inactive);
        for (alpha, color) in p
            .search_overlay_alpha
            .iter_mut()
            .zip([self.search_match, self.search_current])
        {
            if let Some(color) = color
                && color.a < 1.0
            {
                *alpha = color.a;
            }
        }
    }

    /// 叠加色保留透明度。完全透明的标记没有可见内容，继续查找后备颜色。
    pub(super) fn import(
        &mut self,
        lookup: impl Fn(&str) -> Result<Option<Color>, String>,
    ) -> Result<(), String> {
        for field in GROUPS.iter().flat_map(|group| group.fields) {
            for &key in field.sources {
                if let Some(color) = lookup(key)?
                    && color.a > 0.0
                {
                    *(field.value)(self) = Some(color);
                    break;
                }
            }
        }
        Ok(())
    }
}

/// 解析用户主题，返回配色和被忽略的设置所对应的提示。
///
/// # Errors
///
/// 文本不是有效的 JSONC 或顶层不是对象时返回错误。
pub(super) fn parse_theme(id: &str, text: &str) -> Result<(UserTheme, Vec<String>), String> {
    let (root, _) =
        Json::parse_jsonc(text).ok_or_else(|| t!("config-custom-theme-invalid-json"))?;
    let fields = root
        .as_object()
        .ok_or_else(|| t!("config-custom-theme-root-not-object"))?;
    let mut problems = Vec::new();
    let mut name = id;
    let mut base = None;
    let mut dark = None;
    let mut tinted_tab = None;
    let mut tinted_rows = None;

    for (key, value) in fields {
        match key.as_str() {
            "name" => match value.as_str() {
                Some(value) => name = value,
                None => problems.push(t!("config-not-string", name = key.as_str())),
            },
            "base" => match value.as_str() {
                Some(value) => {
                    base = BuiltIn::by_id(value);
                    if base.is_none() {
                        problems.push(t!("config-custom-theme-unknown-base", value = value));
                    }
                }
                None => problems.push(t!("config-not-string", name = key.as_str())),
            },
            "dark" | "tintedTab" | "tintedRows" => match value.as_bool() {
                Some(value) if key == "dark" => dark = Some(value),
                Some(value) if key == "tintedTab" => tinted_tab = Some(value),
                Some(value) => tinted_rows = Some(value),
                None => problems.push(t!("config-not-bool", name = key.as_str())),
            },
            "colors" => {}
            _ => problems.push(t!("config-unknown-key", key = key.as_str())),
        }
    }

    let dark = dark.unwrap_or_else(|| base.is_some_and(|base| base.tokens.dark));
    let base = base.unwrap_or_else(|| BuiltIn::default_for(dark));
    let mut tokens = base.tokens;
    tokens.dark = dark;
    if let Some(tinted_tab) = tinted_tab {
        tokens.tinted_tab = tinted_tab;
    }
    if let Some(tinted_rows) = tinted_rows {
        tokens.tinted_rows = tinted_rows;
    }
    if let Some(colors) = fields.get("colors") {
        apply_colors(&mut tokens, colors, &mut problems);
    }

    let palette = base.build(tokens);
    Ok((
        UserTheme {
            id: id.to_owned(),
            name: name.to_owned(),
            dark,
            base: base.id,
            tokens,
            palette,
        },
        problems,
    ))
}

fn apply_colors(tokens: &mut Tokens, value: &Json, problems: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        problems.push(t!("config-not-object", name = "colors"));
        return;
    };
    for (key, value) in fields {
        let path = format!("colors.{key}");
        match key.as_str() {
            "gutter" => apply_group(&GUTTER_KEYS, value, &path, problems, |i, c| {
                tokens.gutter[i] = c;
            }),
            "git" => {
                apply_group(&GIT_KEYS, value, &path, problems, |i, c| {
                    tokens.git[i] = c;
                });
                // 兼容旧自定义主题：只改了 `added` 而未单独指定 `untracked` 时，`untracked` 随 `added` 更新。
                if value
                    .as_object()
                    .is_some_and(|m| m.contains_key("added") && !m.contains_key("untracked"))
                {
                    tokens.git[4] = tokens.git[1];
                }
            }
            "diff" => apply_group(&DIFF_KEYS, value, &path, problems, |i, c| {
                tokens.diff[i] = Some(c);
            }),
            "syntax" => apply_group(&SYNTAX_KEYS, value, &path, problems, |i, c| {
                tokens.set_syntax(i, c);
            }),
            "ansi" => apply_group(&ANSI_KEYS, value, &path, problems, |i, c| {
                tokens.ansi[i] = c;
            }),
            key if let Some(group) = GROUPS.iter().find(|group| group.name == key) => {
                apply_group(group.keys, value, &path, problems, |i, c| {
                    *(group.fields[i].value)(&mut tokens.overrides) = Some(c);
                });
            }
            key => match color_mut(tokens, key) {
                Some(target) => apply_color(target, value, &path, problems),
                None => problems.push(t!("config-unknown-key", key = path)),
            },
        }
    }
}

/// 返回 [`COLOR_KEYS`] 中的键对应的颜色。
fn color_mut<'a>(tokens: &'a mut Tokens, key: &str) -> Option<&'a mut Color> {
    Some(match key {
        "frame" => &mut tokens.frame,
        "card" => &mut tokens.card,
        "popup" => &mut tokens.popup,
        "text" => &mut tokens.text,
        "textMuted" => &mut tokens.text_muted,
        "textDim" => &mut tokens.text_dim,
        "accent" => &mut tokens.accent,
        "accentFill" => &mut tokens.accent_fill,
        "selection" => &mut tokens.selection,
        "error" => &mut tokens.error,
        "warning" => &mut tokens.warning,
        _ => return None,
    })
}

/// 返回新建主题文件的内容：写出 `tokens` 的全部颜色，用户改哪种就改哪一行。
///
/// `base` 是推算后做调整的内置主题；颜色都已写出，`base` 只保留该主题对配色的调整。
pub(super) fn theme_file(name: &str, base: &str, tokens: &Tokens, palette: &Palette) -> String {
    let mut tokens = *tokens;
    let hex = |color: Color| {
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
        let a = byte(color.a);
        if a == 255 {
            format!("\"#{r:02X}{g:02X}{b:02X}\"")
        } else {
            format!("\"#{r:02X}{g:02X}{b:02X}{a:02X}\"")
        }
    };
    let group = |keys: &[&str], colors: &[Color]| {
        let lines: Vec<String> = (keys.iter().zip(colors))
            .map(|(key, &color)| format!("      \"{key}\": {}", hex(color)))
            .collect();
        format!("{{\n{}\n    }}", lines.join(",\n"))
    };
    let mut colors: Vec<String> = COLOR_KEYS
        .iter()
        .map(|key| {
            let color = *color_mut(&mut tokens, key).expect("键与颜色一一对应");
            format!("    \"{key}\": {}", hex(color))
        })
        .collect();
    let groups: [(&str, &[&str], &[Color]); 2] = [
        ("gutter", &GUTTER_KEYS, &tokens.gutter),
        ("git", &GIT_KEYS, &tokens.git),
    ];
    for (key, keys, values) in groups {
        colors.push(format!("    \"{key}\": {}", group(keys, values)));
    }
    // `diff` 单独写出：`deleted` 未覆盖时以注释提示，保持新主题文件与原内置主题配色完全一致。
    let diff_modified = tokens.diff[0].unwrap_or(tokens.git[0]);
    let diff_added = tokens.diff[1].unwrap_or(tokens.git[1]);
    let diff_block = match tokens.diff[2] {
        Some(deleted) => group(&DIFF_KEYS, &[diff_modified, diff_added, deleted]),
        None => format!(
            "{{\n      \"modified\": {},\n      \"added\": {},\n      // \"deleted\": {}\n    }}",
            hex(diff_modified),
            hex(diff_added),
            hex(tokens.git[2]),
        ),
    };
    colors.push(format!("    \"diff\": {diff_block}"));
    // 只写入来源主题显式指定的颜色，其余行注释掉，保留随基本色变化的推算规则。
    for group in GROUPS {
        let entries: Vec<_> = group
            .keys
            .iter()
            .zip(group.fields)
            .map(|(key, field)| (*key, *(field.value)(&mut tokens.overrides), field))
            .collect();
        let last_active = entries.iter().rposition(|(_, value, _)| value.is_some());
        let mut lines = Vec::with_capacity(entries.len());
        for (i, (key, value, field)) in entries.into_iter().enumerate() {
            let prefix = if value.is_some() { "" } else { "// " };
            let comma = if last_active == Some(i) || (value.is_none() && i + 1 == group.keys.len())
            {
                ""
            } else {
                ","
            };
            let color = value.unwrap_or_else(|| (field.resolved)(palette));
            lines.push(format!("      {prefix}\"{key}\": {}{comma}", hex(color)));
        }
        let name = group.name;
        colors.push(format!("    \"{name}\": {{\n{}\n    }}", lines.join("\n")));
    }
    let syntax = tokens.resolved_syntax();
    for (key, keys, values) in [
        ("syntax", &SYNTAX_KEYS[..], &syntax[..]),
        ("ansi", &ANSI_KEYS[..], &tokens.ansi[..]),
    ] {
        colors.push(format!("    \"{key}\": {}", group(keys, values)));
    }
    let lines = [
        "{".to_owned(),
        format!("  // {}", t!("settings-theme-file-hint")),
        format!("  \"name\": {},", Json::String(name.to_owned()).compact()),
        format!("  \"base\": \"{base}\","),
        format!("  \"dark\": {},", tokens.dark),
        format!("  \"tintedTab\": {},", tokens.tinted_tab),
        format!("  \"tintedRows\": {},", tokens.tinted_rows),
        format!("  \"colors\": {{\n{}\n  }}", colors.join(",\n")),
        "}\n".to_owned(),
    ];
    lines.join("\n")
}

fn apply_group(
    names: &[&str],
    value: &Json,
    path: &str,
    problems: &mut Vec<String>,
    mut set: impl FnMut(usize, Color),
) {
    let Some(fields) = value.as_object() else {
        problems.push(t!("config-not-object", name = path));
        return;
    };
    for (key, value) in fields {
        let path = format!("{path}.{key}");
        if let Some(index) = names.iter().position(|&name| name == key) {
            if let Some(color) = value.as_str().and_then(parse_color) {
                set(index, color);
            } else {
                problems.push(t!("config-custom-theme-invalid-color", name = path));
            }
        } else {
            problems.push(t!("config-unknown-key", key = path));
        }
    }
}

fn apply_color(target: &mut Color, value: &Json, path: &str, problems: &mut Vec<String>) {
    if let Some(color) = value.as_str().and_then(parse_color) {
        *target = color;
    } else {
        problems.push(t!("config-custom-theme-invalid-color", name = path));
    }
}

fn parse_color(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let hex = u32::from_str_radix(digits, 16).ok()?;
    let rgba = match digits.len() {
        3 | 4 => {
            let v = if digits.len() == 3 {
                (hex << 4) | 0xf
            } else {
                hex
            };
            let c = |shift: u32| ((v >> shift) & 0xf) * 17;
            (c(12) << 24) | (c(8) << 16) | (c(4) << 8) | c(0)
        }
        6 => (hex << 8) | 0xff,
        8 => hex,
        _ => return None,
    };
    Some(Color::hex(rgba >> 8).alpha((rgba & 0xff) as f32 / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WINC_DAY;

    #[test]
    fn a_new_theme_file_reproduces_its_source_theme() {
        let themes = crate::Themes::built_in();
        for entry in themes.list(false).iter().chain(themes.list(true)) {
            let text = entry.template("名称 \"引号\"");
            let (theme, problems) = parse_theme("copy", &text).unwrap();
            assert!(problems.is_empty(), "{}: {problems:?}", entry.id);
            assert_eq!(theme.name, "名称 \"引号\"");
            assert_eq!(theme.palette, *entry.palette, "{}", entry.id);
        }
    }

    #[test]
    fn ignored_settings_report_paths_and_leave_valid_overrides_in_place() {
        let text = r##"{
            "name": 42,
            "base": "unknown-theme",
            "dark": true,
            "tintedTab": "true",
            "extra": 1,
            "colors": {
                "extra": "#123",
                "accent": "#aBc",
                "accentFill": false,
                "gutter": [],
                "syntax": {"comment": "bad color", "extra": "#123"}
            }
        }"##;
        let (theme, problems) = parse_theme("my-theme", text).unwrap();
        let paths = [
            "name",
            "base",
            "tintedTab",
            "extra",
            "colors.extra",
            "colors.accentFill",
            "colors.gutter",
            "colors.syntax.comment",
            "colors.syntax.extra",
        ];
        assert_eq!(problems.len(), paths.len(), "{problems:?}");
        for path in paths {
            assert!(
                problems.iter().any(|problem| problem.contains(path)),
                "{path}: {problems:?}"
            );
        }
        assert_eq!(theme.name, "my-theme");
        assert!(theme.dark);
        // forge 的深色默认是 IDEA Islands Dark，未知 base + dark 时回退到它。
        let base = BuiltIn::by_id("idea-islands-dark").unwrap();
        assert_eq!(
            theme.palette,
            base.build(Tokens {
                accent: Color::hex(0xAABBCC),
                ..base.tokens
            })
        );
    }

    #[test]
    fn wrong_base_dark_and_colors_types_leave_defaults() {
        let (theme, problems) =
            parse_theme("my-theme", r#"{"base":42,"dark":"true","colors":[]}"#).unwrap();
        assert_eq!(problems.len(), 3, "{problems:?}");
        for path in ["base", "dark", "colors"] {
            assert!(problems.iter().any(|problem| problem.contains(path)));
        }
        assert!(!theme.dark);
        assert_eq!(theme.palette, WINC_DAY);
    }

    #[test]
    fn invalid_json_and_non_object_roots_fail() {
        assert!(parse_theme("my-theme", "{").is_err());
        assert!(parse_theme("my-theme", "[]").is_err());
    }

    #[test]
    fn comments_and_trailing_commas_are_accepted() {
        let text = r##"{
            // 显示名称
            "name": "My paper",
            "tintedTab": true,
            "colors": {"accent": "#123456",},
        }"##;
        let (theme, problems) = parse_theme("my-theme", text).unwrap();
        assert!(problems.is_empty());
        assert_eq!(theme.name, "My paper");
        let base = BuiltIn::by_id("winc-day").unwrap();
        assert_eq!(
            theme.palette,
            base.build(Tokens {
                tinted_tab: true,
                accent: Color::hex(0x123456),
                ..base.tokens
            })
        );
    }

    #[test]
    fn colors_accept_three_four_six_or_eight_ascii_hex_digits() {
        for text in ["123456", "#+12345", "#12", "#12345", "#éABCD", "#12fg56"] {
            assert!(parse_color(text).is_none(), "{text}");
        }
        assert_eq!(parse_color("#AbC"), Some(Color::hex(0xAABBCC)));
        assert_eq!(parse_color("#aB12Ef"), Some(Color::hex(0xAB12EF)));
        assert_eq!(parse_color("#000").unwrap().a, 1.0);
        assert_eq!(
            parse_color("#AbC8"),
            Some(Color::hex(0xAABBCC).alpha(0x88 as f32 / 255.0))
        );
        assert_eq!(
            parse_color("#12345680"),
            Some(Color::hex(0x123456).alpha(0x80 as f32 / 255.0))
        );
    }

    #[test]
    fn git_untracked_supports_separate_color_and_falls_back_to_added() {
        let separate = r##"{
            "colors": { "git": { "added": "#11aa22", "untracked": "#cc7733" } }
        }"##;
        let (theme, problems) = parse_theme("separate", separate).unwrap();
        assert!(problems.is_empty());
        assert_eq!(theme.palette.git_added, Color::hex(0x11aa22));
        assert_eq!(theme.palette.git_untracked, Color::hex(0xcc7733));

        let legacy = r##"{
            "colors": { "git": { "added": "#11aa22" } }
        }"##;
        let (theme, problems) = parse_theme("legacy", legacy).unwrap();
        assert!(problems.is_empty());
        assert_eq!(theme.palette.git_added, Color::hex(0x11aa22));
        assert_eq!(theme.palette.git_untracked, Color::hex(0x11aa22));
    }

    #[test]
    fn diff_colors_default_to_soft_deleted_mark_and_allow_overrides() {
        let night = BuiltIn::by_id("winc-night").unwrap();
        // 默认差异正文保持中性灰，概览标尺/行号栏标记使用柔和的 `git.deleted` 混色以区分滚动条。
        assert_eq!(
            night.palette.diff_deleted.line,
            super::super::shade(super::super::DELETED_DARK, night.tokens.card, true).line
        );
        assert_eq!(
            night.palette.diff_deleted.mark,
            super::super::shade(night.tokens.git[2], night.tokens.card, true).mark
        );

        let custom = r##"{
            "base": "winc-night",
            "colors": {
                "diff": {
                    "modified": "#2266dd",
                    "added": "#11aa44",
                    "deleted": "#e5534b"
                }
            }
        }"##;
        let (theme, problems) = parse_theme("diff-custom", custom).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            theme.palette.diff_modified,
            super::super::shade(Color::hex(0x2266dd), night.tokens.card, true)
        );
        assert_eq!(
            theme.palette.diff_added,
            super::super::shade(Color::hex(0x11aa44), night.tokens.card, true)
        );
        assert_eq!(
            theme.palette.diff_deleted,
            super::super::shade(Color::hex(0xe5534b), night.tokens.card, true)
        );
    }

    #[test]
    fn extended_syntax_colors_inherit_base_fallbacks_and_allow_overrides() {
        let base_only = r##"{
            "base": "winc-night",
            "colors": { "syntax": { "type": "#123456", "property": "#654321" } }
        }"##;
        let (theme, problems) = parse_theme("base-only", base_only).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.palette.syntax_namespace, Color::hex(0x123456));
        assert_eq!(theme.palette.syntax_constant, Color::hex(0x123456));
        assert_eq!(theme.palette.syntax_parameter, Color::hex(0x654321));

        let custom = r##"{
            "base": "winc-night",
            "colors": { "syntax": { "variable": "#111111", "builtin": "#555555", "operator": "#666666" } }
        }"##;
        let (theme, problems) = parse_theme("custom-extra", custom).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.palette.syntax_variable, Color::hex(0x111111));
        assert_eq!(theme.palette.syntax_parameter, Color::hex(0x111111));
        assert_eq!(theme.palette.syntax_constant, Color::hex(0x555555));
        assert_eq!(theme.palette.syntax_operator, Color::hex(0x666666));
    }

    #[test]
    fn extended_theme_overrides_roundtrip_and_fallbacks() {
        // 未指定 terminal.cursor 时跟随 editor.caret；指定 terminal.background 且未指定 cursorText 时跟随背景色。
        let text = r##"{
            "base": "winc-night",
            "colors": {
                "find": {
                    "match": "#FFEE88",
                    "current": "#FF990080"
                },
                "terminal": {
                    "background": "#101820",
                    "foreground": "#E0E6ED"
                },
                "editor": {
                    "caret": "#55AAFF"
                }
            }
        }"##;
        let (theme, problems) = parse_theme("extended", text).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.palette.caret, Color::hex(0x55AAFF));
        assert_eq!(theme.palette.terminal_cursor, Color::hex(0x55AAFF));
        assert_eq!(theme.palette.terminal_bg, Color::hex(0x101820));
        assert_eq!(theme.palette.terminal_cursor_text, Color::hex(0x101820));
        assert_eq!(theme.palette.terminal_fg, Color::hex(0xE0E6ED));
        assert_eq!(theme.palette.terminal_preedit, Color::hex(0xE0E6ED));
        // 不透明查找匹配在图块叠层时降至 0.4 不透明度，半透明颜色保留原有不透明度。
        assert!((theme.palette.search_overlay(false).a - 0.4).abs() < 1e-4);
        assert!((theme.palette.search_overlay(true).a - (0x80 as f32 / 255.0)).abs() < 1e-4);

        // 生成的模板文件不包含内部 `ui` 分组、不产生活跃字段尾随逗号，且再次解析得到完全一致的配色且无警告。
        let file = theme_file("Extended", theme.base, &theme.tokens, &theme.palette);
        assert!(!file.contains("\"ui\":"));
        assert!(file.contains("\"current\": \"#FF990080\"\n"));
        assert!(file.contains("\"foreground\": \"#E0E6ED\",\n"));
        assert!(file.contains("\"background\": \"#101820\"\n"));
        let (reloaded, problems) = parse_theme("extended-2", &file).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(reloaded.palette, theme.palette);
    }
}
