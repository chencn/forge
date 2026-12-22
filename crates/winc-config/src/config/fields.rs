//! 每一项设置在配置文件里的写法（键名、读入、写回），以及读入各类值时的检查。

use std::collections::BTreeMap;

use winc_i18n::t;

use super::*;

/// 一项设置在配置文件里的写法：键名、读入和写回。
///
/// 解析、序列化以及写回时保留不认识的键，都以 [`SECTIONS`] 和 [`TOP_LEVEL`] 两张表为准；新增一项
/// 设置在对应的表里加一行即可。
pub(super) struct Field {
    /// 键名：节内的键（如 `size`），或顶层的键（如 `theme`）。
    pub(super) key: &'static str,
    /// 补全时显示的值类型。
    pub(super) hint: Hint,
    /// 把 `value` 读入 `config`；类型不符、超出范围等问题记入 `problems`，文案中用 `name`（如
    /// `editor.size`）指代这一项。
    pub(super) read: fn(config: &mut Config, value: &Json, name: &str, problems: &mut Problems),
    /// 返回要写出的值；`None` 表示用户没写过，不写出。
    pub(super) write: fn(config: &Config) -> Option<Json>,
}

/// 布尔设置的 [`Field`]：键名和 [`Config`] 中对应的字段。
macro_rules! bool_field {
    ($key:literal, $field:ident) => {
        Field {
            key: $key,
            hint: Hint::Bool,
            read: |config, value, name, problems| config.$field = read_bool(value, name, problems),
            write: |config| config.$field.map(Json::Bool),
        }
    };
}

/// 自动配对开关的读写规则，按字符组分别保存。
macro_rules! auto_pair_field {
    ($group:ident) => {
        Field {
            key: AutoPair::$group.keys().0,
            hint: Hint::Bool,
            read: |config, value, name, problems| {
                config
                    .auto_pairs
                    .set(AutoPair::$group, read_bool(value, name, problems));
            },
            write: |config| {
                config
                    .auto_pairs
                    .configured(AutoPair::$group)
                    .map(Json::Bool)
            },
        }
    };
}

/// 字符串设置的 [`Field`]：键名和 [`Config`] 中对应的字段，读入规则见 [`read_string`]。
macro_rules! string_field {
    ($key:literal, $field:ident) => {
        Field {
            key: $key,
            hint: Hint::String,
            read: |config, value, name, problems| {
                config.$field = read_string(value, name, problems)
            },
            write: |config| config.$field.clone().map(Json::String),
        }
    };
}

/// 字重设置：范围见 [`Config::FONT_WEIGHT_RANGE`]，读出时取整。
macro_rules! weight_field {
    ($field:ident) => {
        Field {
            key: "fontWeight",
            hint: Hint::Number,
            read: |config, value, name, problems| {
                let label = t!("config-label-font-weight");
                let range = Config::FONT_WEIGHT_RANGE;
                config.$field =
                    read_number(value, name, range, label, problems).map(|w| w.round() as u16);
            },
            write: |config| config.$field.map(|weight| number(f32::from(weight))),
        }
    };
}

/// 光标形状设置的读写规则，各节分别指定对应的字段。
macro_rules! cursor_style_field {
    ($field:ident) => {
        Field {
            key: "cursorStyle",
            hint: Hint::String,
            read: |config, value, name, problems| {
                config.$field = match value.as_str() {
                    Some("line") => Some(CursorStyle::Line),
                    Some("block") => Some(CursorStyle::Block),
                    Some("underline") => Some(CursorStyle::Underline),
                    _ => {
                        problems.push(t!("config-cursor-style-invalid", name = name));
                        None
                    }
                }
            },
            write: |config| {
                let value = match config.$field? {
                    CursorStyle::Line => "line",
                    CursorStyle::Block => "block",
                    CursorStyle::Underline => "underline",
                };
                Some(Json::String(value.to_owned()))
            },
        }
    };
}

/// 复制路径的分隔符设置的读写规则，各设置分别指定对应的字段。
macro_rules! path_separator_field {
    ($key:literal, $field:ident) => {
        Field {
            key: $key,
            hint: Hint::String,
            read: |config, value, name, problems| {
                config.$field = match value.as_str() {
                    Some("auto") => Some(PathSeparator::Auto),
                    Some("slash") => Some(PathSeparator::Slash),
                    Some("backslash") => Some(PathSeparator::Backslash),
                    _ => {
                        problems.push(t!("config-path-separator-invalid", name = name));
                        None
                    }
                }
            },
            write: |config| {
                let value = match config.$field? {
                    PathSeparator::Auto => "auto",
                    PathSeparator::Slash => "slash",
                    PathSeparator::Backslash => "backslash",
                };
                Some(Json::String(value.to_owned()))
            },
        }
    };
}

/// 配置文件中的各节（顶层值为对象的键）和其中的设置，按写出的顺序排列。
pub(super) const SECTIONS: &[(&str, &[Field])] = &[
    ("editor", EDITOR),
    ("ui", UI),
    ("tree", TREE),
    ("markdown", MARKDOWN),
    ("latex", LATEX),
    ("update", UPDATE),
    ("terminal", TERMINAL),
    ("vim", VIM),
    ("git", GIT),
    ("ai", AI),
    ("network", NETWORK),
    ("remote", REMOTE),
    ("keyboard", KEYBOARD),
    ("format", FORMAT),
    ("files", FILES),
    ("lsp", LSP),
    ("debug", DEBUG),
    ("plugins", super::plugins::PLUGINS),
];

pub(super) const PROJECT_SECTIONS: &[(&str, &[Field])] = &[
    ("format", FORMAT),
    ("files", FILES),
    ("plugins", super::plugins::PROJECT_PLUGINS),
    ("lsp", PROJECT_LSP),
    ("window", WINDOW),
];

pub(super) fn user_only(key: &str) -> bool {
    matches!(key, "command" | "commands" | "args" | "env" | "lspCommands")
}

/// 顶层的单值设置，写在各节之后。
pub(super) const TOP_LEVEL: &[Field] = &[
    Field {
        key: "theme",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.theme = match value.as_str() {
                Some("auto") => Some(ThemeChoice::Auto),
                Some("dark") => Some(ThemeChoice::Dark),
                Some("light") => Some(ThemeChoice::Light),
                _ => {
                    problems.push(t!("config-theme-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            let theme = match config.theme? {
                ThemeChoice::Auto => "auto",
                ThemeChoice::Dark => "dark",
                ThemeChoice::Light => "light",
            };
            Some(Json::String(theme.to_owned()))
        },
    },
    Field {
        key: "appIcon",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.app_icon = value.as_str().and_then(AppIcon::from_key);
            if config.app_icon.is_none() {
                problems.push(t!("config-app-icon-invalid", name = name));
            }
        },
        write: |config| Some(Json::String(config.app_icon?.key().into())),
    },
    string_field!("lightTheme", light_theme),
    string_field!("darkTheme", dark_theme),
    Field {
        key: "language",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.language = value.as_str().and_then(LocaleChoice::from_key);
            if config.language.is_none() {
                problems.push(t!("config-language-invalid", name = name));
            }
        },
        write: |config| Some(Json::String(config.language.as_ref()?.key().to_owned())),
    },
];

/// `ui` 一节。
const UI: &[Field] = &[
    string_field!("font", ui_font),
    bool_field!("animations", ui_animations),
    bool_field!("expandLongNames", ui_expand_long_names),
    Field {
        key: "size",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-font-size");
            config.ui_size = read_number(value, name, Config::UI_SIZE_RANGE, label, problems)
        },
        write: |config| config.ui_size.map(number),
    },
    Field {
        key: "zoom",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-zoom");
            config.ui_zoom = read_number(value, name, Config::ZOOM_RANGE, label, problems)
                .map(|zoom| zoom.round() as u16);
        },
        write: |config| config.ui_zoom.map(|zoom| number(f32::from(zoom))),
    },
    weight_field!(ui_font_weight),
    string_field!("backgroundImage", ui_background_image),
    Field {
        key: "backgroundOpacity",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-background-opacity");
            let range = Config::BACKGROUND_OPACITY_RANGE;
            config.ui_background_opacity = read_number(value, name, range, label, problems);
        },
        write: |config| config.ui_background_opacity.map(number),
    },
    Field {
        key: "backgroundFit",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.ui_background_fit = match value.as_str() {
                Some("fill") => Some(BackgroundFit::Fill),
                Some("fit") => Some(BackgroundFit::Fit),
                Some("stretch") => Some(BackgroundFit::Stretch),
                Some("tile") => Some(BackgroundFit::Tile),
                _ => {
                    problems.push(t!("config-background-fit-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.ui_background_fit? {
                BackgroundFit::Fill => "fill",
                BackgroundFit::Fit => "fit",
                BackgroundFit::Stretch => "stretch",
                BackgroundFit::Tile => "tile",
            };
            Some(Json::String(value.into()))
        },
    },
    Field {
        // `titleBarStyle` 在配置中是字符串，读入后只保留是否用系统的标题栏。
        key: "titleBarStyle",
        hint: Hint::String,
        read: |config, value, name, problems| match value.as_str() {
            Some("custom") => config.ui_native_title_bar = Some(false),
            Some("native") => config.ui_native_title_bar = Some(true),
            _ => problems.push(t!("config-title-bar-style-invalid", name = name)),
        },
        write: |config| {
            let native = config.ui_native_title_bar?;
            Some(Json::String(
                if native { "native" } else { "custom" }.into(),
            ))
        },
    },
];

/// `tree` 一节。
const TREE: &[Field] = &[
    bool_field!("confirmDragAndDrop", confirm_drag_and_drop),
    bool_field!("compactFolders", compact_folders),
    bool_field!("previewOnClick", preview_on_click),
    bool_field!("autoReveal", tree_auto_reveal),
    bool_field!("showDetails", tree_show_details),
    bool_field!("stickyScroll", tree_sticky_scroll),
    bool_field!("showIndentGuides", tree_show_indent_guides),
    path_separator_field!("copyPathSeparator", copy_path_separator),
    path_separator_field!("copyRelativePathSeparator", copy_relative_path_separator),
    Field {
        key: "sortOrder",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.tree_sort_order = match value.as_str() {
                Some("name") => Some(TreeSortOrder::Name),
                Some("modified") => Some(TreeSortOrder::Modified),
                _ => {
                    problems.push(t!("config-tree-sort-order-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.tree_sort_order? {
                TreeSortOrder::Name => "name",
                TreeSortOrder::Modified => "modified",
            };
            Some(Json::String(value.to_owned()))
        },
    },
];

/// `markdown` 一节。
const MARKDOWN: &[Field] = &[
    Field {
        key: "splitPreviewPosition",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.split_preview_position = match value.as_str() {
                Some("right") => Some(SplitPosition::Right),
                Some("left") => Some(SplitPosition::Left),
                Some("bottom") => Some(SplitPosition::Bottom),
                Some("top") => Some(SplitPosition::Top),
                _ => {
                    problems.push(t!("config-split-preview-position-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.split_preview_position? {
                SplitPosition::Right => "right",
                SplitPosition::Left => "left",
                SplitPosition::Bottom => "bottom",
                SplitPosition::Top => "top",
            };
            Some(Json::String(value.into()))
        },
    },
    bool_field!("remoteImages", markdown_remote_images),
    string_field!("font", markdown_font),
    Field {
        key: "size",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-font-size");
            config.markdown_size =
                read_number(value, name, Config::EDITOR_SIZE_RANGE, label, problems)
        },
        write: |config| config.markdown_size.map(number),
    },
    bool_field!("lineNumbers", markdown_line_numbers),
    bool_field!("strictLineBreaks", markdown_strict_breaks),
    bool_field!("frontVertical", markdown_front_vertical),
    bool_field!("outline", markdown_outline),
    bool_field!("numberHeadings", markdown_number_headings),
    bool_field!("drag", markdown_drag),
    bool_field!("shortcuts", markdown_shortcuts),
    bool_field!("focusMode", markdown_focus),
    bool_field!("typewriterMode", markdown_typewriter),
    bool_field!("selectionToolbar", markdown_selection_toolbar),
    string_field!("imageFolder", markdown_image_folder),
    string_field!("imageName", markdown_image_name),
    Field {
        key: "textWidth",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.markdown_text_width = match value.as_str() {
                Some("standard") => Some(TextWidth::Standard),
                Some("wide") => Some(TextWidth::Wide),
                Some("full") => Some(TextWidth::Full),
                _ => {
                    problems.push(t!("config-text-width-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.markdown_text_width? {
                TextWidth::Standard => "standard",
                TextWidth::Wide => "wide",
                TextWidth::Full => "full",
            };
            Some(Json::String(value.into()))
        },
    },
    bool_field!("fitTablesToTextWidth", markdown_fit_tables),
];

/// `latex` 一节。
const LATEX: &[Field] = &[
    string_field!("path", latex_path),
    bool_field!("focusMode", latex_focus),
];

/// `update` 一节。
const UPDATE: &[Field] = &[bool_field!("autoCheck", update_auto_check)];

/// `vim` 一节。
const VIM: &[Field] = &[
    bool_field!("enabled", vim_enabled),
    Field {
        key: "clipboard",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.vim_clipboard = match value.as_str() {
                Some("register") => Some(VimClipboard::Register),
                Some("yank") => Some(VimClipboard::Yank),
                Some("always") => Some(VimClipboard::Always),
                _ => {
                    problems.push(t!("config-vim-clipboard-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            let value = match config.vim_clipboard? {
                VimClipboard::Register => "register",
                VimClipboard::Yank => "yank",
                VimClipboard::Always => "always",
            };
            Some(Json::String(value.to_owned()))
        },
    },
    bool_field!("findBar", vim_find_bar),
    bool_field!("ignoreCase", vim_ignore_case),
    bool_field!("smartCase", vim_smart_case),
    Field {
        key: "scrollOff",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-vim-scroll-off");
            let range = Config::VIM_SCROLL_OFF_RANGE;
            config.vim_scroll_off = read_number(value, name, range, label, problems)
                .filter(|v| {
                    let whole = v.fract() == 0.0;
                    if !whole {
                        let value = v.to_string();
                        problems.with_value(t!("config-not-integer", name = name, value = value));
                    }
                    whole
                })
                .map(|v| v as usize)
        },
        write: |config| {
            config
                .vim_scroll_off
                .map(|lines| Json::Number(lines as f64))
        },
    },
    Field {
        // 对象的每一项是按键的名字与 `vim` 或 `app`；写法有误的项逐个报告并忽略。
        key: "handleKeys",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(keys) = value.as_object() else {
                problems.push(t!("config-vim-handle-keys-invalid", name = name));
                return;
            };
            config.vim_handle_keys.clear();
            for (key, owner) in keys {
                let problems = &mut problems.key(key);
                let key = key.trim().to_lowercase();
                let vim = match owner.as_str() {
                    Some("vim") => true,
                    Some("app") => false,
                    _ => {
                        let name = format!("{name}.{key}");
                        problems.push(t!("config-vim-handle-keys-invalid", name = name));
                        continue;
                    }
                };
                config.vim_handle_keys.push((key, vim));
            }
            config.vim_handle_keys.sort();
        },
        write: |config| {
            if config.vim_handle_keys.is_empty() {
                return None;
            }
            let owner = |vim: &bool| Json::String(if *vim { "vim" } else { "app" }.to_owned());
            let keys = config.vim_handle_keys.iter();
            Some(Json::object(
                keys.map(|(key, vim)| (key.clone(), owner(vim))),
            ))
        },
    },
    bool_field!("relativeNumber", vim_relative_number),
    Field {
        key: "yankHighlight",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-vim-yank-highlight");
            let range = Config::VIM_YANK_HIGHLIGHT_RANGE;
            config.vim_yank_highlight = read_number(value, name, range, label, problems)
                .filter(|v| {
                    let whole = v.fract() == 0.0;
                    if !whole {
                        let value = v.to_string();
                        problems.with_value(t!("config-not-integer", name = name, value = value));
                    }
                    whole
                })
                .map(|v| v as u32)
        },
        write: |config| {
            config
                .vim_yank_highlight
                .map(|ms| Json::Number(f64::from(ms)))
        },
    },
    Field {
        key: "timeoutLen",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-vim-timeout-len");
            let range = Config::VIM_TIMEOUT_LEN_RANGE;
            config.vim_timeout_len = read_number(value, name, range, label, problems)
                .filter(|v| {
                    let whole = v.fract() == 0.0;
                    if !whole {
                        let value = v.to_string();
                        problems.with_value(t!("config-not-integer", name = name, value = value));
                    }
                    whole
                })
                .map(|v| v as u32)
        },
        write: |config| config.vim_timeout_len.map(|ms| Json::Number(f64::from(ms))),
    },
    Field {
        key: "leader",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.vim_leader = match value.as_str() {
                Some(key) if !key.is_empty() => Some(key.to_owned()),
                _ => {
                    problems.push(t!("config-vim-leader-invalid", name = name));
                    None
                }
            }
        },
        write: |config| config.vim_leader.clone().map(Json::String),
    },
    Field {
        // 数组的每一项是一条映射；写法有误的项逐个报告并忽略。
        key: "keys",
        hint: Hint::Array,
        read: |config, value, name, problems| {
            config.vim_keys.clear();
            let Some(items) = value.as_array() else {
                problems.push(t!("config-vim-keys-invalid", name = name));
                return;
            };
            for (index, item) in items.iter().enumerate() {
                let problems = &mut problems.index(index);
                let Some(fields) = item.as_object() else {
                    problems.push(t!(
                        "config-not-object",
                        name = format!("{name}[{}]", index + 1)
                    ));
                    continue;
                };
                for field in fields
                    .keys()
                    .filter(|k| !matches!(k.as_str(), "mode" | "keys" | "to"))
                {
                    problems.key(field).unknown(
                        field,
                        ["mode", "keys", "to"],
                        t!("config-unknown-key", key = field.as_str()),
                    );
                }
                let text = |key: &str| item.get(key)?.as_str().filter(|text| !text.is_empty());
                let mode = text("mode").and_then(|mode| {
                    let mut names = VimMapMode::NAMES.iter();
                    names.find(|(_, name)| *name == mode).map(|(mode, _)| *mode)
                });
                match (mode, text("keys"), text("to")) {
                    (Some(mode), Some(keys), Some(to)) => config.vim_keys.push(VimMapping {
                        mode,
                        keys: keys.to_owned(),
                        to: to.to_owned(),
                    }),
                    _ => {
                        for field in ["mode", "keys", "to"] {
                            if !fields.contains_key(field) {
                                problems
                                    .key(field)
                                    .on_key(t!("config-missing-field", key = field));
                            } else if field == "mode" && mode.is_none() {
                                problems
                                    .key(field)
                                    .push(t!("config-vim-keys-invalid", name = name));
                            } else if text(field).is_none() {
                                problems
                                    .key(field)
                                    .push(t!("config-item-not-non-empty-string", name = name));
                            }
                        }
                    }
                }
            }
        },
        write: |config| {
            if config.vim_keys.is_empty() {
                return None;
            }
            let item = |mapping: &VimMapping| {
                let mut names = VimMapMode::NAMES.iter();
                let mode = names
                    .find(|(mode, _)| *mode == mapping.mode)
                    .map_or("normal", |(_, name)| *name);
                Json::object([
                    ("mode".to_owned(), Json::String(mode.to_owned())),
                    ("keys".to_owned(), Json::String(mapping.keys.clone())),
                    ("to".to_owned(), Json::String(mapping.to.clone())),
                ])
            };
            Some(Json::Array(config.vim_keys.iter().map(item).collect()))
        },
    },
];

/// `terminal` 一节。
const TERMINAL: &[Field] = &[
    Field {
        key: "external",
        hint: Hint::String,
        // 只有空白视为没写，使用系统默认的终端程序，不报告。
        read: |config, value, name, problems| match value.as_str() {
            Some(app) => {
                let app = app.trim();
                config.external_terminal = (!app.is_empty()).then(|| app.to_owned());
            }
            None => problems.push(t!("config-not-string", name = name)),
        },
        write: |config| config.external_terminal.clone().map(Json::String),
    },
    bool_field!("enabled", terminal_enabled),
    string_field!("font", terminal_font),
    Field {
        key: "size",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-font-size");
            config.terminal_size =
                read_number(value, name, Config::EDITOR_SIZE_RANGE, label, problems)
        },
        write: |config| config.terminal_size.map(number),
    },
    Field {
        key: "lineHeight",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-line-height");
            config.terminal_line_height =
                read_number(value, name, Config::LINE_HEIGHT_RANGE, label, problems)
        },
        write: |config| config.terminal_line_height.map(number),
    },
    weight_field!(terminal_font_weight),
    string_field!("fontFeatures", terminal_font_features),
    Field {
        key: "theme",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.terminal_theme = match value.as_str() {
                Some("auto") => Some(ThemeChoice::Auto),
                Some("light") => Some(ThemeChoice::Light),
                Some("dark") => Some(ThemeChoice::Dark),
                _ => {
                    problems.push(t!("config-theme-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            let value = match config.terminal_theme? {
                ThemeChoice::Auto => "auto",
                ThemeChoice::Light => "light",
                ThemeChoice::Dark => "dark",
            };
            Some(Json::String(value.into()))
        },
    },
    cursor_style_field!(terminal_cursor_style),
    bool_field!("cursorBlinking", terminal_cursor_blinking),
    string_field!("shell", terminal_shell),
    string_field!("startFolder", terminal_start_folder),
    bool_field!("shellIntegration", terminal_shell_integration),
    bool_field!("markErrors", terminal_mark_errors),
    bool_field!("confirmClose", terminal_confirm_close),
    bool_field!("restoreSession", terminal_restore_session),
    bool_field!("restoreOutput", terminal_restore_output),
    bool_field!("prompt", terminal_prompt),
    bool_field!("gitEditor", terminal_git_editor),
    bool_field!("copyOnSelect", terminal_copy_on_select),
    Field {
        key: "rightClick",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.terminal_right_click = match value.as_str() {
                Some("menu") => Some(TerminalRightClick::Menu),
                Some("copyOrPaste") => Some(TerminalRightClick::CopyOrPaste),
                _ => {
                    problems.push(t!("config-right-click-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            let value = match config.terminal_right_click? {
                TerminalRightClick::Menu => "menu",
                TerminalRightClick::CopyOrPaste => "copyOrPaste",
            };
            Some(Json::String(value.to_owned()))
        },
    },
    bool_field!("boldIsBright", terminal_bold_is_bright),
    bool_field!("verticalTabs", terminal_vertical_tabs),
    bool_field!("applicationPriority", terminal_application_priority),
    Field {
        // `position` 在配置里是字符串，读入后只保留是否在右边。
        key: "position",
        hint: Hint::String,
        read: |config, value, name, problems| match value.as_str() {
            Some("bottom") => config.terminal_right = Some(false),
            Some("right") => config.terminal_right = Some(true),
            _ => problems.push(t!("config-terminal-position-invalid", name = name)),
        },
        write: |config| {
            let right = config.terminal_right?;
            Some(Json::String(if right { "right" } else { "bottom" }.into()))
        },
    },
    Field {
        key: "scrollback",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-lines");
            config.terminal_scrollback =
                read_number(value, name, Config::SCROLLBACK_RANGE, label, problems)
                    .map(|n| n.round() as u32);
        },
        write: |config| config.terminal_scrollback.map(|n| number(n as f32)),
    },
    Field {
        key: "minimumContrast",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-contrast");
            config.terminal_minimum_contrast =
                read_number(value, name, Config::CONTRAST_RANGE, label, problems);
        },
        write: |config| config.terminal_minimum_contrast.map(number),
    },
    Field {
        key: "optionAsMeta",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.option_as_meta = match value.as_str() {
                Some("left") => Some(OptionAsMeta::Left),
                Some("right") => Some(OptionAsMeta::Right),
                Some("both") => Some(OptionAsMeta::Both),
                Some("none") => Some(OptionAsMeta::None),
                _ => {
                    problems.push(t!("config-option-as-meta-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            config
                .option_as_meta
                .map(|o| Json::String(o.name().to_owned()))
        },
    },
];

/// `git` 一节。
const GIT: &[Field] = &[
    bool_field!("enabled", git_enabled),
    bool_field!("confirmPush", git_confirm_push),
    bool_field!("rememberCredentials", git_remember_credentials),
    bool_field!("trustAllRepositories", git_trust_all_repositories),
    bool_field!("inlineBlame", git_inline_blame),
    bool_field!("commitHistory", git_commit_history),
    bool_field!("lineCounts", git_line_counts),
    bool_field!("autoFetch", git_auto_fetch),
    bool_field!("logAllBranches", git_log_all_branches),
    Field {
        key: "forges",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_forges(value, name, &mut config.git_forges, problems)
        },
        write: |config| {
            let forges = &config.git_forges;
            (!forges.is_empty()).then(|| {
                Json::Object(
                    (forges.iter())
                        .map(|(host, forge)| (host.clone(), Json::String(forge.clone())))
                        .collect(),
                )
            })
        },
    },
    bool_field!("commitTree", git_commit_tree),
    bool_field!("stagingArea", git_staging_area),
    bool_field!("confirmCommitAll", git_confirm_commit_all),
    bool_field!("combinedDiff", git_combined_diff),
    bool_field!("generateCommitMessage", git_generate_commit_message),
    Field {
        key: "repositoryScanDepth",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-repository-scan-depth");
            let range = Config::REPOSITORY_SCAN_DEPTH_RANGE;
            config.repository_scan_depth = read_number(value, name, range, label, problems)
                .filter(|v| {
                    let whole = v.fract() == 0.0;
                    if !whole {
                        let value = v.to_string();
                        problems.with_value(t!("config-not-integer", name = name, value = value));
                    }
                    whole
                })
                .map(|v| v as usize)
        },
        write: |config| {
            config
                .repository_scan_depth
                .map(|depth| Json::Number(depth as f64))
        },
    },
    string_field!("path", git_path),
    string_field!("worktreeRoot", git_worktree_root),
    Field {
        key: "openWorktree",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.git_open_worktree = match value.as_str() {
                Some("ask") => Some(WorktreeOpen::Ask),
                Some("newWindow") => Some(WorktreeOpen::NewWindow),
                Some("currentWindow") => Some(WorktreeOpen::CurrentWindow),
                _ => {
                    problems.push(t!("config-open-worktree-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.git_open_worktree? {
                WorktreeOpen::Ask => "ask",
                WorktreeOpen::NewWindow => "newWindow",
                WorktreeOpen::CurrentWindow => "currentWindow",
            };
            Some(Json::String(value.into()))
        },
    },
    Field {
        key: "pull",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.git_pull = match value.as_str() {
                Some("config") => Some(PullMode::Config),
                Some("merge") => Some(PullMode::Merge),
                Some("rebase") => Some(PullMode::Rebase),
                _ => {
                    problems.push(t!("config-pull-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.git_pull? {
                PullMode::Config => "config",
                PullMode::Merge => "merge",
                PullMode::Rebase => "rebase",
            };
            Some(Json::String(value.into()))
        },
    },
    Field {
        key: "logPlacement",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.git_log_placement = match value.as_str() {
                Some("panel") => Some(LogPlacement::Panel),
                Some("editor") => Some(LogPlacement::Editor),
                _ => {
                    problems.push(t!("config-log-placement-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.git_log_placement? {
                LogPlacement::Panel => "panel",
                LogPlacement::Editor => "editor",
            };
            Some(Json::String(value.into()))
        },
    },
    Field {
        key: "worktreeCopy",
        hint: Hint::Array,
        read: |config, value, name, problems| {
            let Some(items) = value.as_array() else {
                problems.push(t!("config-not-array", name = name));
                return;
            };
            for (index, item) in items.iter().enumerate() {
                let problems = &mut problems.index(index);
                match item.as_str() {
                    Some(glob) if !glob.trim().is_empty() => {
                        config.git_worktree_copy.push(glob.to_owned());
                    }
                    _ => problems.push(t!("config-item-not-non-empty-string", name = name)),
                }
            }
        },
        write: |config| {
            let globs = &config.git_worktree_copy;
            (!globs.is_empty())
                .then(|| Json::Array(globs.iter().cloned().map(Json::String).collect()))
        },
    },
];

mod ai;
use ai::AI;
mod commands;
mod editor;
use commands::{DEBUG, commands_json, read_commands, read_server_commands, server_commands_json};
use editor::EDITOR;
pub(super) mod hosts;
use hosts::{hosts_json, read_env, read_hosts, read_trimmed};
mod network;
use network::NETWORK;
mod window;
use window::WINDOW;
pub(super) mod servers;
pub use servers::set_settings_sections;
use servers::{LSP, PROJECT_LSP, string_map};

/// 挪过位置或改名的设置：（旧的节，旧的键，新的节，新的键）。旧的位置仍然读入，写回时只写新的
/// 位置；同一节中的旧键须按字母顺序排在新键之前，两者都写了时以新键为准。
const MOVED: &[(&str, &str, &str, &str)] = &[
    ("editor", "newFileOnStartup", "editor", "startupView"),
    ("git", "systemProxy", "network", "systemProxy"),
];

/// 节 `name` 中的 `key` 挪去的位置的那一项。
fn moved_to(name: &str, key: &str) -> Option<&'static Field> {
    let &(_, _, section, key) = MOVED.iter().find(|m| (m.0, m.1) == (name, key))?;
    let &(_, fields) = SECTIONS.iter().find(|&&(n, _)| n == section)?;
    find(fields, key)
}

/// 原文件 `root` 中，挪到节 `name` 的 `key` 那一项在旧位置上的值。
pub(super) fn moved_from<'a>(
    root: &'a BTreeMap<String, Json>,
    name: &str,
    key: &str,
) -> Option<&'a Json> {
    let &(section, old, ..) = MOVED.iter().find(|m| (m.2, m.3) == (name, key))?;
    root.get(section)?.as_object()?.get(old)
}

/// 节 `name` 中的 `key` 是否已经挪走（见 [`MOVED`]）。
pub(super) fn is_moved(name: &str, key: &str) -> bool {
    MOVED.iter().any(|m| (m.0, m.1) == (name, key))
}

/// `remote` 一节。
const REMOTE: &[Field] = &[
    bool_field!("enabled", remote_enabled),
    bool_field!("rememberPasswords", remote_remember_passwords),
    Field {
        key: "localFolders",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_local_folders(value, name, &mut config.remote_local_folders, problems)
        },
        write: |config| {
            let folders = &config.remote_local_folders;
            let pairs = (folders.iter())
                .map(|(remote, local)| (remote.as_str(), Json::String(local.clone())));
            (!folders.is_empty()).then(|| Json::object(pairs))
        },
    },
    bool_field!("gitIdentity", remote_git_identity),
    Field {
        key: "serverDir",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.remote_server_dir =
                read_trimmed(value, name, problems).filter(|text| !text.is_empty());
        },
        write: |config| config.remote_server_dir.clone().map(Json::String),
    },
    Field {
        key: "env",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            config.remote_env = read_env(value, name, problems);
        },
        write: |config| {
            let env = &config.remote_env;
            let pairs = env
                .iter()
                .map(|(key, value)| (key.as_str(), Json::String(value.clone())));
            (!env.is_empty()).then(|| Json::object(pairs))
        },
    },
    Field {
        key: "hosts",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_hosts(value, name, &mut config.remote_hosts, problems)
        },
        write: |config| hosts_json(&config.remote_hosts),
    },
];

/// 把「域名 → 平台」的对象（`git.forges`）读入 `out`：域名转成小写，平台只能是 `github`、
/// `gitlab`、`bitbucket`、`gitea` 或 `forgejo`，其余记入 `problems`。
fn read_forges(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, String>,
    problems: &mut Problems,
) {
    let Some(pairs) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (host, forge) in pairs {
        let problems = &mut problems.key(host);
        let entry = format!("{name}.{host}");
        let forge = forge.as_str().map(str::to_ascii_lowercase);
        match forge.as_deref() {
            Some("github" | "gitlab" | "bitbucket" | "gitea" | "forgejo") => {
                out.insert(host.trim().to_ascii_lowercase(), forge.unwrap_or_default());
            }
            _ => problems.push(t!("config-forge-invalid", name = entry)),
        }
    }
}

/// 把「远端目录 → 本机目录」的对象（`remote.localFolders`）读入 `out`，无法理解的地方记入
/// `problems`，文案中用 `name` 指代这一项。
///
/// 键要写成 `目标:/路径`（远端目录的显示写法），按 [`remote_folder_key`] 规范；值去掉首尾
/// 空白，空字符串视为没写。规范后相同的两个键只取第一个，其余记为问题。
fn read_local_folders(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, String>,
    problems: &mut Problems,
) {
    let Some(folders) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (remote, local) in folders {
        let problems = &mut problems.key(remote);
        let entry = format!("{name}.{remote}");
        let local = match local.as_str().map(str::trim) {
            Some("") => continue,
            Some(local) => local.to_owned(),
            None => {
                problems.push(t!("config-not-string", name = entry));
                continue;
            }
        };
        let Some(remote) = remote_folder_key(remote) else {
            problems.push(t!("config-remote-folder-invalid", name = entry));
            continue;
        };
        if out.contains_key(&remote) {
            problems.push(t!("config-remote-folder-duplicate", name = entry));
            continue;
        }
        out.insert(remote, local);
    }
}

/// 把 `remote.localFolders` 的键规范为 `目标:/路径`：路径中的空段和 `.` 去掉、`..` 上移一级，
/// 与远端位置的比较方式相同（根目录是 `/`）。不是这种写法、目标不是有效的连接目标时返回
/// `None`。目标不含 `/`，第一个 `:/` 就是目标与路径的分界（目标可以带 `:端口`）。
fn remote_folder_key(key: &str) -> Option<String> {
    let key = key.trim();
    let at = key.find(":/")?;
    let target = winc_backend::Target::new(&key[..at])?;
    let mut segments: Vec<&str> = Vec::new();
    for segment in key[at + 1..].split('/') {
        match segment {
            "" | "." => {}
            ".." => _ = segments.pop(),
            name => segments.push(name),
        }
    }
    Some(format!("{}:/{}", target.as_str(), segments.join("/")))
}

/// `keyboard` 一节：键位方案和改过的快捷键；命令名和按键写法由应用检查。
const KEYBOARD: &[Field] = &[
    Field {
        key: "keymap",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.keymap = match value.as_str() {
                Some(key @ ("idea" | "vscode" | "eclipse")) => Some(key.to_owned()),
                _ => {
                    problems.push(t!("config-keymap-invalid", name = name));
                    None
                }
            }
        },
        write: |config| config.keymap.clone().map(Json::String),
    },
    Field {
        key: "shortcuts",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(object) = value.as_object() else {
                problems.push(t!("config-shortcuts-invalid", name = name));
                return;
            };
            let mut entries = BTreeMap::new();
            let mut valid = true;
            for (command, keys) in object {
                let problems = &mut problems.key(command);
                let Some(keys) = keys.as_array() else {
                    problems.push(t!("config-not-array", name = command.as_str()));
                    valid = false;
                    continue;
                };
                let mut list = Vec::new();
                for (index, key) in keys.iter().enumerate() {
                    if let Some(key) = key.as_str() {
                        list.push(key.to_owned());
                    } else {
                        problems
                            .index(index)
                            .push(t!("config-not-string", name = command.as_str()));
                        valid = false;
                    }
                }
                entries.insert(command.clone(), list);
            }
            if valid {
                config.shortcuts = entries;
            }
        },
        write: |config| {
            (!config.shortcuts.is_empty()).then(|| {
                let keys = |keys: &Vec<String>| {
                    Json::Array(keys.iter().cloned().map(Json::String).collect())
                };
                let object = config.shortcuts.iter().map(|(k, v)| (k.clone(), keys(v)));
                Json::Object(object.collect())
            })
        },
    },
];

/// `files` 一节，用户配置和项目配置共用。
pub(super) const FILES: &[Field] = &[
    bool_field!("trimTrailingWhitespace", files_trim_trailing_whitespace),
    bool_field!("insertFinalNewline", files_insert_final_newline),
    Field {
        key: "exclude",
        hint: Hint::Array,
        read: |config, value, name, problems| {
            let Some(items) = value.as_array() else {
                problems.push(t!("config-not-array", name = name));
                return;
            };
            let strings = items.iter().enumerate().filter_map(|(index, item)| {
                let problems = &mut problems.index(index);
                let text = item.as_str();
                if text.is_none() {
                    problems.push(t!("config-item-not-string", name = name));
                }
                text.map(str::to_owned)
            });
            config.files_exclude = Some(strings.collect());
        },
        write: |config| {
            let patterns = config.files_exclude.as_ref()?;
            Some(Json::Array(
                patterns.iter().cloned().map(Json::String).collect(),
            ))
        },
    },
];

/// `format` 一节，用户配置和项目配置共用。
///
/// 语言可以写 id 或状态栏上显示的名字（如 `json`、`JSON`），统一存成 id。
pub(super) const FORMAT: &[Field] = &[
    bool_field!("onSave", format_on_save),
    Field {
        key: "onSaveExclude",
        hint: Hint::Array,
        read: |config, value, name, problems| {
            let Some(items) = value.as_array() else {
                problems.push(t!("config-not-array", name = name));
                return;
            };
            for (index, item) in items.iter().enumerate() {
                let problems = &mut problems.index(index);
                let Some(language) = item.as_str() else {
                    problems.push(t!("config-item-not-string", name = name));
                    continue;
                };
                if let Some(id) = language_id(language, name, false, problems)
                    && !config.format_on_save_exclude.contains(&id)
                {
                    config.format_on_save_exclude.push(id);
                }
            }
        },
        write: |config| {
            let ids = &config.format_on_save_exclude;
            (!ids.is_empty()).then(|| Json::Array(ids.iter().cloned().map(Json::String).collect()))
        },
    },
    Field {
        key: "commands",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_commands(value, name, &mut config.format_commands, problems)
        },
        write: |config| commands_json(&config.format_commands),
    },
    bool_field!("fixOnSave", fix_on_save),
    Field {
        key: "fixCommands",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_commands(value, name, &mut config.fix_commands, problems)
        },
        write: |config| commands_json(&config.fix_commands),
    },
];

/// 在 `fields` 中找键名为 `key` 的一项。
pub(super) fn find<'a>(fields: &'a [Field], key: &str) -> Option<&'a Field> {
    fields.iter().find(|field| field.key == key)
}

/// 返回名为 `name` 的设置：节名加键名（如 `editor.size`），或顶层的键（如 `theme`）。
pub(super) fn named(name: &str) -> Option<&'static Field> {
    match name.split_once('.') {
        Some((section, key)) => {
            let fields = SECTIONS.iter().find(|&&(name, _)| name == section)?.1;
            find(fields, key)
        }
        None => find(TOP_LEVEL, name),
    }
}

/// 顶层的 `key` 是否是认识的设置：[`SECTIONS`] 中某一节的名字，或 [`TOP_LEVEL`] 中的一项。
pub(super) fn is_known(key: &str) -> bool {
    SECTIONS.iter().any(|&(name, _)| name == key) || find(TOP_LEVEL, key).is_some()
}

/// 把名为 `name` 的一节读入 `config`：不是对象，或其中有 `fields` 以外的键时，记入 `problems`。
pub(super) fn read_section(
    config: &mut Config,
    name: &str,
    fields: &[Field],
    section: &Json,
    problems: &mut Problems,
) {
    let Some(values) = section.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (key, value) in values {
        let problems = &mut problems.key(key);
        match find(fields, key).or_else(|| moved_to(name, key)) {
            Some(field) => (field.read)(config, value, &format!("{name}.{key}"), problems),
            None if name == "lsp" && user_only(key) && find(fields, "commands").is_none() => {
                problems.on_key(t!(
                    "config-project-user-only",
                    key = format!("{name}.{key}")
                ))
            }
            None => problems.unknown(
                key,
                fields.iter().map(|f| f.key),
                t!("config-unknown-key", key = format!("{name}.{key}")),
            ),
        }
    }
}

/// 把「扩展名 → 语言」的对象（`editor.extensionLanguages`）读入 `out`，无法理解的地方记入
/// `problems`，文案中用 `name` 指代这一项。
///
/// 扩展名去掉开头的点并转成小写；带其他点或路径分隔符的不是扩展名。语言写 id 或名字都可以，
/// 存成 id。
fn read_extension_languages(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, String>,
    problems: &mut Problems,
) {
    let Some(pairs) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (key, language) in pairs {
        let problems = &mut problems.key(key);
        let extension = key.trim().trim_start_matches('.').to_ascii_lowercase();
        if extension.is_empty() || extension.contains(['.', '/', '\\']) {
            problems.on_key(t!(
                "config-invalid-extension",
                name = name,
                extension = key.as_str()
            ));
            continue;
        }
        let Some(language) = language.as_str() else {
            problems.push(t!("config-not-string", name = format!("{name}.{key}")));
            continue;
        };
        if let Some(id) = language_id(language, name, false, problems) {
            out.insert(extension, id);
        }
    }
}

/// 把用户写的语言（id 或名字）转成语言的 id，无法识别时记入 `problems` 并返回 `None`。
///
/// 文案中用 `name` 指代所在的设置。
fn language_id(
    language: &str,
    name: &str,
    on_key: bool,
    problems: &mut Problems,
) -> Option<String> {
    let id = winc_syntax::find(language).map(|l| l.id.to_owned());
    if id.is_none() {
        let ids = winc_syntax::languages().iter().map(|l| l.id);
        let message = match crate::plugin::issue::suggestion(language, ids) {
            Some(suggestion) => t!(
                "config-language-suggest",
                language = language,
                suggestion = suggestion
            ),
            None => t!("config-unknown-language", name = name, language = language),
        };
        if on_key {
            problems.on_key(message);
        } else {
            problems.with_value(message);
        }
    }
    id
}

/// 把 `f32` 转成 JSON 数字，按 `f32` 的最短十进制写法输出：`12.3` 不写成 `12.300000190734863`。
fn number(value: f32) -> Json {
    Json::Number(value.to_string().parse().unwrap_or(f64::from(value)))
}

/// 读取字符串设置，类型不符或只有空白时向 `problems` 记录问题并返回 `None`。
fn read_string(value: &Json, key: &str, problems: &mut Problems) -> Option<String> {
    match value.as_str() {
        Some(text) if !text.trim().is_empty() => Some(text.to_string()),
        Some(_) => {
            problems.push(t!("config-empty", name = key));
            None
        }
        None => {
            problems.push(t!("config-not-string", name = key));
            None
        }
    }
}

/// 读取布尔设置，类型不符时向 `problems` 记录问题并返回 `None`。
pub(super) fn read_bool(value: &Json, key: &str, problems: &mut Problems) -> Option<bool> {
    let value = value.as_bool();
    if value.is_none() {
        problems.push(t!("config-not-bool", name = key));
    }
    value
}

/// 读取数字设置并检查范围，类型不符或超出 `range` 时向 `problems` 记录问题并返回 `None`。
///
/// 整数写法同样接受（如 `"size": 14`）；`label` 用于问题文案中的名称。
/// 读入一个指定范围内的整数秒（或整数 `u64`）；不是数字、超出范围或含小数时记入问题并返回 `None`。
pub(super) fn read_u64(
    value: &Json,
    name: &str,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
    problems: &mut Problems,
) -> Option<u64> {
    read_number(value, name, range, label, problems)
        .filter(|v| {
            let whole = v.fract() == 0.0;
            if !whole {
                let value = v.to_string();
                problems.with_value(t!("config-not-integer", name = name, value = value));
            }
            whole
        })
        .map(|v| v as u64)
}

fn read_number(
    value: &Json,
    key: &str,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
    problems: &mut Problems,
) -> Option<f32> {
    let Some(number) = value.as_number() else {
        problems.push(t!("config-not-number", name = key));
        return None;
    };

    if !number.is_finite() || !range.contains(&(number as f32)) {
        let setting = format!("{key} {number}");
        let range = format!("{}–{}", range.start(), range.end());
        problems.push(t!(
            "config-out-of-range",
            setting = setting,
            label = label,
            range = range
        ));
        return None;
    }

    Some(number as f32)
}

/// 读取三态的括号对引导线设置：`false`、`true` 或 `"active"`。
fn read_bracket_guides(value: &Json, name: &str, problems: &mut Problems) -> Option<BracketGuides> {
    match value {
        Json::Bool(false) => Some(BracketGuides::Off),
        Json::Bool(true) => Some(BracketGuides::All),
        Json::String(text) if text == "active" => Some(BracketGuides::Active),
        _ => {
            problems.push(t!("config-bracket-guides-invalid", name = name));
            None
        }
    }
}

/// 把三态的括号对引导线设置写回配置。
fn bracket_guides_json(guides: BracketGuides) -> Json {
    match guides {
        BracketGuides::Off => Json::Bool(false),
        BracketGuides::Active => Json::String("active".to_owned()),
        BracketGuides::All => Json::Bool(true),
    }
}
