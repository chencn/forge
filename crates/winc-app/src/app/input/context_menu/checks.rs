//! 菜单项的勾选：选项和开关类的命令是否打勾。
//!
//! 系统菜单和窗口内的菜单共用同一判断；窗口内的菜单只在含有选项或开关时留出打勾的一列，
//! 因此判断同时区分「未打勾」和「从不打勾」。

use winc_core::Indent;
use winc_editor::encoding::CHOICES;
use winc_editor::format::PRESETS;

use super::*;

impl App {
    /// 是否给菜单项 `command` 打勾；系统菜单和测试使用。
    #[cfg(any(all(test, unix), target_os = "macos"))]
    pub(in crate::app) fn menu_checked(&self, command: MenuCommand) -> bool {
        self.menu_check(command) == Some(true)
    }

    /// 返回菜单项 `command` 是否打勾；不属于选项或开关、从不打勾的命令返回 `None`。
    ///
    /// 状态栏缩进、行尾、编码菜单中当前使用的那一项打勾；「排除的语言」菜单中已被排除的语言打勾；
    /// 格式化工具菜单中当前使用的那一项打勾。窗口内的菜单据此决定是否留出打勾的一列。
    pub(in crate::app) fn menu_check(&self, command: MenuCommand) -> Option<bool> {
        // 设置中的默认语言：当前的设置打勾。
        let target = self.overlays.context_menu.as_ref().map(|menu| &menu.target);
        if let (Some(MenuTarget::PreviewProviders(_, _, selected)), MenuCommand::PageOption(i)) =
            (target, command)
        {
            return Some(*selected == Some(i));
        }
        if let (Some(MenuTarget::PageSelect(_, _, _, _, selected)), MenuCommand::PageOption(i)) =
            (target, command)
        {
            return selected.map(|selected| usize::from(selected) == i);
        }
        if let Some(&MenuTarget::MarkdownBlock(element, _)) = target {
            return match command {
                MenuCommand::MarkdownBlock(BlockOp::Convert(want)) => {
                    Some(self.markdown_block_current(element) == Some(want))
                }
                _ => None,
            };
        }
        if let Some(&MenuTarget::LspServer(id, slot)) = target {
            return Some(self.lsp_menu_checked(id, slot, command));
        }
        if let Some(&MenuTarget::CodeLanguage(at)) = target {
            // 开围栏上写的那一种语言打勾；显式写着 `text`、`plaintext`、`txt` 时「纯文本」同样打勾。
            let info = self.code_language_at(at);
            let current = info.as_deref().and_then(winc_syntax::fence);
            return Some(match command {
                MenuCommand::UsePlainText => info.as_deref().is_some_and(|s| {
                    s.is_empty()
                        || s.eq_ignore_ascii_case("text")
                        || s.eq_ignore_ascii_case("plaintext")
                        || s.eq_ignore_ascii_case("txt")
                }),
                MenuCommand::UseLanguage(i) => current.is_some_and(|c| {
                    winc_syntax::languages()
                        .get(i)
                        .is_some_and(|l| l.id == c.id)
                }),
                _ => false,
            });
        }
        if let Some(MenuTarget::DefaultLanguage) = target {
            let chosen = self.default_language().map(|language| language.id);
            return Some(match command {
                MenuCommand::UsePlainText => chosen.is_none(),
                MenuCommand::UseLanguage(i) => {
                    chosen.is_some() && self.editor.languages().get(i).map(|l| l.id) == chosen
                }
                _ => false,
            });
        }
        if let MenuCommand::ShowTab(i) = command {
            return Some(self.editor.active == Some(i));
        }
        if let MenuCommand::ShowTableSheet(i) = command {
            return Some(self.active_table().is_some_and(|v| v.sheet == i));
        }
        if let MenuCommand::DebugSelect(i) = command {
            return Some(self.debug_choice(&self.debug_choices()) == Some(i));
        }
        if let MenuCommand::RunSelect(i) = command {
            let current = self.run.current();
            return Some(current.is_some_and(|c| self.run.list.get(i) == Some(c)));
        }
        if let MenuCommand::MergeBlame(part) = command {
            let id = self.editor.active()?.id;
            let panes = self.merge_panes_for(id)?;
            return Some(*panes.blamed.get(part)?);
        }
        if command == MenuCommand::ToggleBlame {
            let doc = self.editor.active();
            return Some(match doc.and_then(|d| d.diff.as_deref()) {
                Some(view) => view.blamed.contains(&true),
                None => doc.is_some_and(|d| self.git.blame.is_on(d.id)),
            });
        }
        if let MenuCommand::LogColumn(column) = command {
            return Some(self.log_column_shown(column));
        }
        if command == MenuCommand::LogFirstParent {
            return Some(self.log_view().is_some_and(|v| v.query.first_parent));
        }
        if let MenuCommand::LogSince(days) = command {
            return Some(
                self.log_view()
                    .is_some_and(|v| v.query.since_days.unwrap_or(0) == days),
            );
        }
        if command == MenuCommand::CommitAmend {
            return Some(self.git.commit.amend);
        }
        if command == MenuCommand::CommitTree {
            return Some(!self.git.commit.flat());
        }
        if command == MenuCommand::CommitList {
            return Some(self.git.commit.flat());
        }
        if command == MenuCommand::CommitChangeList {
            return Some(!self.git.commit.staging());
        }
        if let MenuCommand::CommitSortBy(sort) = command {
            return Some(self.git.commit.sort() == sort);
        }
        if command == MenuCommand::CommitAllRepositories {
            return Some(self.commit_all_repositories());
        }
        if command == MenuCommand::CommitStagingArea {
            return Some(self.git.commit.staging());
        }
        if command == MenuCommand::CommitSignOff {
            return Some(self.commit_signs_off());
        }
        if command == MenuCommand::CommitNoVerify {
            return Some(self.git.commit.no_verify);
        }
        if command == MenuCommand::CommitCheckTodo {
            return Some(self.state.commit_check_todo);
        }
        if command == MenuCommand::CommitReformat {
            return Some(self.state.commit_reformat);
        }
        if command == MenuCommand::CommitFix {
            return Some(self.state.commit_fix);
        }
        if command == MenuCommand::ToggleOpenEditors {
            return Some(self.panels.open_editors.visible);
        }
        if command == MenuCommand::ToggleOutlineSection {
            return Some(self.config.outline != Some(false));
        }
        if command == MenuCommand::TerminalMaximize {
            let dock = match &self.overlays.context_menu {
                Some(ContextMenu {
                    target: MenuTarget::TerminalMore(dock, _),
                    ..
                }) => *dock,
                _ => self.terminal_action_dock(),
            };
            return Some(self.terminal.dock(dock).maximized);
        }
        if let MenuCommand::PickTerminal(index, pane) = command {
            let active = !self.aux_tab_shown_in_group(self.terminal.group_at)
                && self.terminal.active == index
                && pane.is_none_or(|at| {
                    self.terminal
                        .tabs
                        .get(index)
                        .is_some_and(|tab| tab.pane_at() == at)
                });
            return Some(active);
        }
        if command == MenuCommand::MarkdownLineNumbers {
            return Some(self.markdown_line_numbers_on());
        }
        if let MenuCommand::FormRemote(i) = command {
            return Some(self.form_remote_chosen(i));
        }
        if let MenuCommand::StatusPlace(i) = command {
            return Some(self.location_places().get(i).is_some_and(|p| p.current));
        }
        // 状态栏的缩进、行尾、编码、语言菜单：当前使用的那一种。
        let status_doc = match &self.overlays.context_menu {
            Some(ContextMenu {
                target:
                    MenuTarget::Indent(id)
                    | MenuTarget::LineEnding(id)
                    | MenuTarget::Encoding(id)
                    | MenuTarget::Language(id),
                ..
            }) => self.editor.document(*id),
            _ => None,
        };
        if let Some(doc) = status_doc {
            let tab_width = self.editor.tab_width;
            return Some(match command {
                MenuCommand::IndentUsingSpaces => matches!(doc.indent(), Indent::Spaces(_)),
                MenuCommand::IndentUsingTabs => doc.indent() == Indent::Tabs,
                MenuCommand::IndentSize(n) => doc.indent_size(tab_width) == n,
                MenuCommand::LineEnding(eol) => doc.line_ending == eol,
                MenuCommand::ReopenEncoding(i) | MenuCommand::SaveEncoding(i) => {
                    doc.hex.is_none()
                        && CHOICES
                            .get(i)
                            .is_some_and(|(e, _)| *e == doc.encoding.choice())
                }
                MenuCommand::ReopenHex => doc.hex.is_some(),
                MenuCommand::UseLanguage(i) => (self.editor.languages().get(i))
                    .is_some_and(|l| std::ptr::eq(*l, doc.highlighter.language())),
                MenuCommand::UsePlainText => doc.highlighter.language().id == "text",
                _ => false,
            });
        }

        let tool = match &self.overlays.context_menu {
            Some(ContextMenu {
                target: MenuTarget::Tool(task, id),
                ..
            }) => Some((*task, *id)),
            _ => None,
        };
        let language = tool.map(|(_, id)| id);
        let vim_key = match &self.overlays.context_menu {
            Some(ContextMenu {
                target: MenuTarget::VimKey(c),
                ..
            }) => Some(*c),
            _ => None,
        };
        let configured = tool.and_then(|(task, id)| self.user_command(task, id));
        let configured = configured.as_deref();
        Some(match command {
            MenuCommand::PickSearchHistory(index) => {
                let current = match target {
                    Some(MenuTarget::SearchHistory(true)) => self.panels.global.query.text(),
                    _ => self.bars.find.input.text(),
                };
                self.state
                    .search_history
                    .get(index)
                    .is_some_and(|q| q == current)
            }
            MenuCommand::PluginPick(index) => return self.discover_checked(index),
            MenuCommand::SkipOnSave(i) => self.editor.languages().get(i).is_some_and(|l| {
                self.config
                    .format_on_save_exclude
                    .iter()
                    .any(|id| id == l.id)
            }),
            MenuCommand::Locale(i) => {
                let current = self.config.language.clone().unwrap_or_default();
                self.locale_choices()
                    .get(i)
                    .is_some_and(|(choice, _)| *choice == current)
            }
            MenuCommand::NamedTheme(dark, i) => self.theme_slot(dark) == i,
            MenuCommand::PluginCategory(category) => {
                self.settings.listed.plugin_category == category
            }
            MenuCommand::PluginChoice(index) => match target {
                Some(MenuTarget::PluginChoice(row)) => self
                    .plugin_setting(*row)
                    .and_then(|(_, setting)| setting.options.get(index))
                    .is_some_and(|option| {
                        self.plugin_value(*row).and_then(winc_config::Json::as_str) == Some(option)
                    }),
                Some(MenuTarget::PluginInputChoice(field)) => self
                    .overlays
                    .plugin_input
                    .as_ref()
                    .and_then(|dialog| dialog.fields.get(*field))
                    .is_some_and(|field| {
                        field
                            .spec
                            .options
                            .get(index)
                            .is_some_and(|option| option == &field.choice)
                    }),
                _ => return None,
            },
            MenuCommand::KeymapPreset(preset) => winc_keymap::current_preset() == preset,
            MenuCommand::Whitespace(i) => {
                winc_config::RenderWhitespace::ALL.get(i)
                    == Some(&self.config.render_whitespace.unwrap_or_default())
            }
            MenuCommand::BracketGuides(setting, i) => {
                let current = match setting {
                    Setting::IndentGuides => self.indent_guides(),
                    Setting::BracketGuides => self.bracket_pair_guides(),
                    Setting::BracketGuidesHorizontal => self.bracket_pair_guides_horizontal(),
                    _ => return Some(false),
                };
                winc_config::BracketGuides::ALL.get(i) == Some(&current)
            }
            MenuCommand::VimClipboard(i) => {
                winc_config::VimClipboard::ALL.get(i)
                    == Some(&self.config.vim_clipboard.unwrap_or_default())
            }
            MenuCommand::VimKeyOwner(vim) => vim_key.is_some_and(|c| self.vim_owns_key(c) == vim),
            MenuCommand::OpenWorktree(i) => {
                winc_config::WorktreeOpen::ALL.get(i)
                    == Some(&self.config.git_open_worktree.unwrap_or_default())
            }
            MenuCommand::StartupView(i) => {
                winc_config::StartupView::ALL.get(i) == Some(&self.startup_view())
            }
            MenuCommand::PullMode(i) => {
                winc_config::PullMode::ALL.get(i) == Some(&self.config.git_pull.unwrap_or_default())
            }
            MenuCommand::AiProtocol(i) => {
                let current = self.config.ai_protocol.unwrap_or_default();
                winc_config::AiProtocol::ALL.get(i) == Some(&current)
            }
            MenuCommand::LogPlacement(i) => {
                let current = self.config.git_log_placement.unwrap_or_default();
                winc_config::LogPlacement::ALL.get(i) == Some(&current)
            }
            MenuCommand::SearchStyle(i) => {
                winc_config::SearchStyle::ALL.get(i) == Some(&self.search_style())
            }
            MenuCommand::OpenFolderIn(i) => {
                winc_layout::OPEN_FOLDER_CHOICES.get(i)
                    == Some(&self.config.open_folder_in_new_window)
            }
            MenuCommand::DropFolder(i) => {
                winc_config::FolderDrop::ALL.get(i)
                    == Some(&self.config.drop_folder.unwrap_or_default())
            }
            MenuCommand::TreeSortOrder(i) => {
                winc_config::TreeSortOrder::ALL.get(i)
                    == Some(&self.config.tree_sort_order.unwrap_or_default())
            }
            MenuCommand::AutoSave(i) => {
                winc_config::AutoSave::ALL.get(i)
                    == Some(&self.config.auto_save.unwrap_or_default())
            }
            MenuCommand::PathSeparator(i) => {
                let Some(ContextMenu {
                    target: MenuTarget::PathSeparator(setting),
                    ..
                }) = &self.overlays.context_menu
                else {
                    return Some(false);
                };
                winc_config::PathSeparator::ALL.get(i) == Some(&self.path_separator_of(*setting))
            }
            MenuCommand::CursorStyle(i) => {
                let Some(ContextMenu {
                    target: MenuTarget::CursorStyle(setting),
                    ..
                }) = &self.overlays.context_menu
                else {
                    return Some(false);
                };
                winc_config::CursorStyle::ALL.get(i) == Some(&self.cursor_style_of(*setting))
            }
            MenuCommand::SmoothCaret(i) => {
                winc_config::SmoothCaret::ALL.get(i)
                    == Some(&self.config.smooth_caret_movement.unwrap_or_default())
            }
            MenuCommand::ProxyMode(mode) => self.proxy_mode() == mode,
            MenuCommand::DefaultShell(i) => {
                let listed = i.and_then(|i| self.menu_shells().into_iter().nth(i));
                self.menu_shell_command() == listed.map(|shell| shell.command)
            }
            MenuCommand::DefaultShellCustom => {
                self.menu_shell_command().is_some_and(|configured| {
                    (self.menu_shells().iter()).all(|shell| shell.command != configured)
                })
            }
            MenuCommand::SplitPreviewPosition(position) => self.split_position() == position,
            MenuCommand::ToggleOutline => self.config.outline != Some(false),
            MenuCommand::OutlinePosition(position) => {
                self.config.outline_position.unwrap_or_default() == position
            }
            MenuCommand::TerminalPosition(right) => self.terminal_right() == right,
            MenuCommand::TerminalTabPosition(right) => {
                (self.config.terminal_vertical_tabs == Some(true)) == right
            }
            MenuCommand::Zoom(i) => {
                crate::app::settings::ZOOM_STEPS.get(i) == Some(&self.config.ui_zoom.unwrap_or(100))
            }
            MenuCommand::BackgroundNone => self.config.ui_background_image.is_none(),
            MenuCommand::TextWidth(i) => {
                winc_config::TextWidth::ALL.get(i)
                    == Some(&self.config.markdown_text_width.unwrap_or_default())
            }
            MenuCommand::BackgroundFit(i) => {
                winc_config::BackgroundFit::ALL.get(i)
                    == Some(&self.config.ui_background_fit.unwrap_or_default())
            }
            MenuCommand::RightClick(i) => {
                winc_config::TerminalRightClick::ALL.get(i)
                    == Some(&self.config.terminal_right_click.unwrap_or_default())
            }
            MenuCommand::TerminalTheme(i) => {
                winc_config::ThemeChoice::ALL.get(i)
                    == Some(
                        &self
                            .config
                            .terminal_theme
                            .unwrap_or(winc_config::ThemeChoice::Auto),
                    )
            }
            MenuCommand::OutlineItem(i) => self.outline_current_item() == Some(i),
            MenuCommand::OptionAsMeta(i) => {
                let current =
                    (self.config.option_as_meta).unwrap_or(winc_config::OptionAsMeta::Left);
                winc_config::OptionAsMeta::ALL.get(i) == Some(&current)
            }
            MenuCommand::FontDefault | MenuCommand::Font(_) | MenuCommand::FallbackFont(_) => {
                let Some(ContextMenu {
                    target: MenuTarget::Font(setting),
                    ..
                }) = &self.overlays.context_menu
                else {
                    return Some(false);
                };
                // 字体菜单只看列表中的第一个字体，「后备字体」看其余的字体。
                let list = winc_config::font_list(self.font_value(*setting).as_deref());
                let name = |i: usize| cpui_render::installed_fonts().get(i).map(|f| &*f.name);
                match command {
                    MenuCommand::Font(i) => name(i).is_some_and(|n| list.first() == Some(&n)),
                    MenuCommand::FallbackFont(i) => {
                        name(i).is_some_and(|n| list.iter().skip(1).any(|&m| m == n))
                    }
                    _ => list.is_empty(),
                }
            }
            MenuCommand::ToolAuto => language.is_some() && configured.is_none(),
            MenuCommand::ToolPreset(i) => {
                configured.is_some_and(|c| PRESETS.get(i).is_some_and(|p| p.command == c))
            }
            MenuCommand::ToolCustom => configured.is_some_and(|c| {
                c != winc_config::NO_TOOL && PRESETS.iter().all(|p| p.command != c)
            }),
            _ => return None,
        })
    }
}
