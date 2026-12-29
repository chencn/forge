//! `editor` 一节配置项的读写规则。

use super::*;

/// `editor` 一节。
pub(super) const EDITOR: &[Field] = &[
    string_field!("font", editor_font),
    Field {
        key: "size",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-font-size");
            config.editor_size =
                read_number(value, name, Config::EDITOR_SIZE_RANGE, label, problems)
        },
        write: |config| config.editor_size.map(number),
    },
    Field {
        key: "lineHeight",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-line-height");
            config.editor_line_height =
                read_number(value, name, Config::LINE_HEIGHT_RANGE, label, problems)
        },
        write: |config| config.editor_line_height.map(number),
    },
    weight_field!(editor_font_weight),
    bool_field!("fontLigatures", editor_font_ligatures),
    string_field!("fontFeatures", editor_font_features),
    bool_field!("italicComments", editor_italic_comments),
    bool_field!("wheelZoom", wheel_zoom),
    bool_field!("httpResponseBeside", http_split_response),
    bool_field!("openPlacesBeside", open_places_beside),
    Field {
        key: "rulers",
        hint: Hint::Array,
        read: |config, value, name, problems| {
            let Some(items) = value.as_array() else {
                problems.push(t!("config-not-array", name = name));
                return;
            };
            let range = Config::RULER_RANGE;
            for (index, item) in items.iter().enumerate() {
                let problems = &mut problems.index(index);
                let column = item
                    .as_number()
                    .filter(|n| n.fract() == 0.0)
                    .map(|n| n as usize);
                match column.filter(|column| range.contains(column)) {
                    Some(column) if !config.editor_rulers.contains(&column) => {
                        config.editor_rulers.push(column);
                    }
                    Some(_) => {}
                    None => {
                        let max = *range.end();
                        problems.push(t!("config-item-not-column", name = name, max = max));
                    }
                }
            }
        },
        write: |config| {
            let columns = config.editor_rulers.iter().map(|&c| number(c as f32));
            (!config.editor_rulers.is_empty()).then(|| Json::Array(columns.collect()))
        },
    },
    Field {
        key: "tabWidth",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-tab-width");
            config.tab_width = read_number(value, name, Config::TAB_WIDTH_RANGE, label, problems)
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
        write: |config| config.tab_width.map(|width| Json::Number(width as f64)),
    },
    bool_field!("insertSpaces", insert_spaces),
    Field {
        key: "maxTabs",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-max-tabs");
            config.max_tabs = read_number(value, name, Config::MAX_TABS_RANGE, label, problems)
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
        write: |config| config.max_tabs.map(|count| Json::Number(count as f64)),
    },
    Field {
        key: "autoSave",
        hint: Hint::String,
        // 早先的版本是开关：`true` 即切换焦点时保存。
        read: |config, value, name, problems| {
            config.auto_save = match (value, value.as_str()) {
                (Json::Bool(false), _) | (_, Some("off")) => Some(AutoSave::Off),
                (Json::Bool(true), _) | (_, Some("onFocusChange")) => Some(AutoSave::OnFocusChange),
                (_, Some("afterDelay")) => Some(AutoSave::AfterDelay),
                _ => {
                    problems.push(t!("config-auto-save-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.auto_save? {
                AutoSave::Off => "off",
                AutoSave::OnFocusChange => "onFocusChange",
                AutoSave::AfterDelay => "afterDelay",
            };
            Some(Json::String(value.into()))
        },
    },
    bool_field!("hotExit", hot_exit),
    bool_field!("closeWithoutSaving", close_without_saving),
    bool_field!("confirmClose", confirm_close),
    bool_field!("quitOnLastWindowClose", quit_on_last_window_close),
    bool_field!("closeWhenEmpty", close_when_empty),
    bool_field!("restoreFolder", restore_folder),
    Field {
        key: "startupView",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.startup_view = match value {
                Json::String(view) if view == "startPage" => Some(StartupView::StartPage),
                Json::String(view) if view == "newFile" => Some(StartupView::NewFile),
                Json::String(view) if view == "terminal" => Some(StartupView::Terminal),
                // 旧键 `newFileOnStartup` 的开关值。
                Json::Bool(true) => Some(StartupView::NewFile),
                Json::Bool(false) => Some(StartupView::StartPage),
                _ => {
                    problems.push(t!("config-startup-view-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.startup_view? {
                StartupView::StartPage => "startPage",
                StartupView::NewFile => "newFile",
                StartupView::Terminal => "terminal",
            };
            Some(Json::String(value.into()))
        },
    },
    bool_field!("recordRecentFolders", record_recent_folders),
    bool_field!("recordRecentFiles", record_recent_files),
    string_field!("defaultLanguage", default_language),
    Field {
        key: "extensionLanguages",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_extension_languages(value, name, &mut config.extension_languages, problems)
        },
        write: |config| {
            let pairs = (config.extension_languages.iter())
                .map(|(extension, id)| (extension.as_str(), Json::String(id.clone())));
            (!config.extension_languages.is_empty()).then(|| Json::object(pairs))
        },
    },
    bool_field!("detectLanguageOnPaste", detect_language_on_paste),
    bool_field!("openFolderInNewWindow", open_folder_in_new_window),
    bool_field!("openFilesInNewWindow", open_files_in_new_window),
    Field {
        key: "dropFolder",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.drop_folder = match value.as_str() {
                Some("ask") => Some(FolderDrop::Ask),
                Some("add") => Some(FolderDrop::Add),
                Some("open") => Some(FolderDrop::Open),
                _ => {
                    problems.push(t!("config-drop-folder-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.drop_folder? {
                FolderDrop::Ask => "ask",
                FolderDrop::Add => "add",
                FolderDrop::Open => "open",
            };
            Some(Json::String(value.into()))
        },
    },
    Field {
        key: "findInFiles",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.find_in_files = match value.as_str() {
                Some("sidebar") => Some(SearchStyle::Sidebar),
                Some("dialog") => Some(SearchStyle::Dialog),
                _ => {
                    problems.push(t!("config-find-in-files-invalid", name = name));
                    None
                }
            };
        },
        write: |config| {
            let value = match config.find_in_files? {
                SearchStyle::Sidebar => "sidebar",
                SearchStyle::Dialog => "dialog",
            };
            Some(Json::String(value.into()))
        },
    },
    bool_field!("stickyScroll", sticky_scroll),
    bool_field!("dragAndDrop", drag_and_drop),
    auto_pair_field!(Brackets),
    auto_pair_field!(Quotes),
    auto_pair_field!(Cjk),
    bool_field!("wordWrap", word_wrap),
    bool_field!("alignColumns", align_columns),
    bool_field!("wholeLines", whole_lines),
    bool_field!("minimap", minimap),
    bool_field!("markUnsavedChanges", mark_unsaved_changes),
    bool_field!("renderLineEndings", render_line_endings),
    bool_field!("renderControlCharacters", render_control_characters),
    bool_field!("inlineDiagnostics", inline_diagnostics),
    bool_field!("hoverAbove", hover_above),
    bool_field!("previewImagesOnHover", preview_images_on_hover),
    bool_field!("colorDecorators", color_decorators),
    bool_field!("bracketPairColorization", bracket_pair_colorization),
    string_field!("wordSeparators", word_separators),
    Field {
        key: "indentGuides",
        hint: Hint::Bool,
        read: |config, value, name, problems| {
            config.indent_guides = read_bracket_guides(value, name, problems);
        },
        write: |config| config.indent_guides.map(bracket_guides_json),
    },
    Field {
        key: "bracketPairGuides",
        hint: Hint::Bool,
        read: |config, value, name, problems| {
            config.bracket_pair_guides = read_bracket_guides(value, name, problems);
        },
        write: |config| config.bracket_pair_guides.map(bracket_guides_json),
    },
    Field {
        key: "bracketPairGuidesHorizontal",
        hint: Hint::Bool,
        read: |config, value, name, problems| {
            config.bracket_pair_guides_horizontal = read_bracket_guides(value, name, problems);
        },
        write: |config| {
            config
                .bracket_pair_guides_horizontal
                .map(bracket_guides_json)
        },
    },
    bool_field!("highlightActiveBracketPair", highlight_active_bracket_pair),
    bool_field!("smoothScrolling", smooth_scrolling),
    Field {
        key: "mouseWheelScrollSensitivity",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("settings-mouse-wheel-speed");
            config.mouse_wheel_scroll_sensitivity =
                read_number(value, name, Config::WHEEL_SPEED_RANGE, label, problems)
        },
        write: |config| config.mouse_wheel_scroll_sensitivity.map(number),
    },
    Field {
        key: "smoothCaretMovement",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.smooth_caret_movement = value.as_str().and_then(SmoothCaret::from_value);
            if config.smooth_caret_movement.is_none() {
                problems.push(t!("config-smooth-caret-invalid", name = name));
            }
        },
        write: |config| {
            config
                .smooth_caret_movement
                .map(|choice| Json::String(choice.as_str().into()))
        },
    },
    bool_field!("outline", outline),
    Field {
        key: "outlinePosition",
        hint: Hint::String,
        read: |config, value, name, problems| {
            let found = (OutlinePosition::ALL.into_iter())
                .find(|position| value.as_str() == Some(position.key()));
            match found {
                Some(position) => config.outline_position = Some(position),
                None => problems.push(t!("config-outline-position-invalid", name = name)),
            }
        },
        write: |config| Some(Json::String(config.outline_position?.key().into())),
    },
    Field {
        key: "renderWhitespace",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.render_whitespace = match value.as_str() {
                Some("none") => Some(RenderWhitespace::None),
                Some("boundary") => Some(RenderWhitespace::Boundary),
                Some("selection") => Some(RenderWhitespace::Selection),
                Some("leading") => Some(RenderWhitespace::Leading),
                Some("trailing") => Some(RenderWhitespace::Trailing),
                Some("all") => Some(RenderWhitespace::All),
                _ => {
                    problems.push(t!("config-render-whitespace-invalid", name = name));
                    None
                }
            }
        },
        write: |config| {
            let value = match config.render_whitespace? {
                RenderWhitespace::None => "none",
                RenderWhitespace::Boundary => "boundary",
                RenderWhitespace::Selection => "selection",
                RenderWhitespace::Leading => "leading",
                RenderWhitespace::Trailing => "trailing",
                RenderWhitespace::All => "all",
            };
            Some(Json::String(value.to_owned()))
        },
    },
    cursor_style_field!(cursor_style),
    bool_field!("cursorBlinking", cursor_blinking),
    bool_field!("diffInline", diff_inline),
    bool_field!("diffAlignUnchanged", diff_align_unchanged),
    bool_field!("diffCollapseUnchanged", diff_collapse_unchanged),
    bool_field!("diffIndentHeuristic", diff_indent_heuristic),
    bool_field!("lineNumbers", line_numbers),
    bool_field!("statusBar", status_bar),
    bool_field!("fullTabNames", full_tab_names),
    bool_field!("tabBarNavigation", tab_bar_navigation),
    bool_field!("tabActionCloseVisibility", tab_action_close_visibility),
    bool_field!("closeTabOnDoubleClick", close_tab_on_double_click),
    bool_field!("renameOnTabClick", rename_on_tab_click),
    bool_field!("newFileOnDoubleClick", new_file_on_double_click),
    bool_field!("restoreWindow", restore_window),
];
