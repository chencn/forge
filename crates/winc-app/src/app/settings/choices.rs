//! 菜单、步进器和快捷键改变的设置：字号、缩放、主题、语言、程序路径和各项选择，改动立刻
//! 生效并写回配置。

use super::*;

impl App {
    /// 放大或缩小字号（`⌘+` `⌘−`），`⌘0` 还原（`up` 为 `None`）。
    ///
    /// 焦点在终端时调整终端字号，否则调整编辑区字号，两者互不影响；还原即回到默认字号。改动
    /// 写回配置，界面字号不变。
    pub(in crate::app) fn step_font_size(&mut self, up: Option<bool>) {
        // 当前标签是 PDF 或图片时缩放预览。
        if !self.focus.in_terminal()
            && (self.zoom_pdf(up, None)
                || self.zoom_picture(up, None)
                || self.plugins.is_some() && self.document_zoom(up, None))
        {
            return;
        }
        self.step_font_size_in(self.focus.in_terminal(), up);
    }

    /// 同 [`Self::step_font_size`]，由 `terminal` 指定调整终端还是编辑区的字号。
    pub(in crate::app) fn step_font_size_in(&mut self, terminal: bool, up: Option<bool>) {
        let pick = |fonts: ViewFonts| if terminal { fonts.terminal } else { fonts.code };
        let current = pick(ViewFonts::of(&self.config));
        let next = up.map(|up| step(current, up, Config::EDITOR_SIZE_RANGE));
        if next == Some(current) {
            let size = current.to_string();
            self.flash(if terminal {
                t!("settings-terminal-font-size-limit", size = size)
            } else {
                t!("settings-font-size-limit", size = size)
            });
            return;
        }
        if terminal {
            self.config.terminal_size = next;
        } else {
            self.config.editor_size = next;
        }

        let size = pick(ViewFonts::of(&self.config)).to_string();
        self.apply_font_sizes();
        self.save_config();
        self.flash(if terminal {
            t!("settings-terminal-font-size", size = size)
        } else {
            t!("settings-font-size", size = size)
        });
    }

    /// 按档位（[`ZOOM_STEPS`]）放大或缩小界面（`up` 为 `true` 时放大），`up` 为 `None` 时还原为
    /// 100%。
    ///
    /// 配置文件中写了档位以外的值时，移到该方向上最近的档位。改动写回配置。
    pub(in crate::app) fn step_zoom(&mut self, up: Option<bool>) {
        let current = self.config.ui_zoom.unwrap_or(100);
        let next = match up {
            Some(true) => ZOOM_STEPS.into_iter().find(|&zoom| zoom > current),
            Some(false) => ZOOM_STEPS.into_iter().rev().find(|&zoom| zoom < current),
            None => Some(100),
        };
        let Some(next) = next else {
            self.flash(t!("settings-zoom-limit", zoom = current.to_string()));
            return;
        };
        self.set_zoom(next);
        self.flash(t!("settings-zoom", zoom = next.to_string()));
    }

    /// 把界面缩放设为 `zoom`（百分比）并写回配置；100% 时从配置中去掉该项。
    pub(in crate::app) fn set_zoom(&mut self, zoom: u16) {
        self.config.ui_zoom = (zoom != 100).then_some(zoom);
        self.apply_zoom();
        self.save_config();
    }

    /// 切换主题并记住选择。
    pub(in crate::app) fn set_theme_choice(&mut self, choice: ThemeChoice) {
        if choice != self.appearance.theme_choice {
            self.settings.mode_slide = self
                .clock(super::animation::VIEW_SLIDE)
                .map(|clock| (self.appearance.theme_choice, clock));
        }
        self.config.theme = Some(choice);
        self.apply_theme(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 返回设置与启动页语言下拉菜单的全部选项（跟随系统、内置语言、已启用插件提供的语言）。
    pub(crate) fn locale_choices(&self) -> Vec<(winc_i18n::LocaleChoice, String)> {
        let mut items: Vec<_> = winc_i18n::LocaleChoice::ALL
            .iter()
            .map(|choice| {
                (
                    choice.clone(),
                    winc_layout::locale_label(choice).into_owned(),
                )
            })
            .collect();
        if let Some(active) = self.contributions() {
            for loc in &active.localizations {
                items.push((
                    winc_i18n::LocaleChoice::Custom(loc.id.clone()),
                    loc.name.clone(),
                ));
            }
        }
        items
    }

    /// 返回语言选项 `choice` 的显示名称；插件语言优先显示其自称。
    pub(crate) fn locale_choice_label(&self, choice: &winc_i18n::LocaleChoice) -> String {
        if let winc_i18n::LocaleChoice::Custom(tag) = choice {
            if let Some(loc) = self.contributions().and_then(|active| {
                active
                    .localizations
                    .iter()
                    .find(|loc| loc.id.eq_ignore_ascii_case(tag))
            }) {
                return loc.name.clone();
            }
            if winc_i18n::external_tag().is_some_and(|active| active.eq_ignore_ascii_case(tag))
                && let Some(name) = winc_i18n::external_native_name()
            {
                return name;
            }
        }
        winc_layout::locale_label(choice).into_owned()
    }

    /// 按当前配置与已启用插件语言包同步正在生效的界面语言，返回汉字字形语言是否随之变化。
    pub(in crate::app) fn sync_active_locale(&mut self) -> bool {
        let before_tag = winc_i18n::active_tag();
        let choice = self.config.language.clone().unwrap_or_default();
        let matched = self.matching_plugin_localization(&choice).cloned();
        let glyph_changed = match matched {
            Some(loc) => crate::set_external_locale(&loc.id, &loc.name, &loc.sources)
                .unwrap_or_else(|_| crate::set_locale(choice.resolve())),
            None => crate::set_locale(choice.resolve()),
        };
        if glyph_changed {
            // 汉字改按新的语言选字形，字体要重新加载；新字体总能加载，失败时留着原来的字体。
            let _ = self.apply_fonts();
        }
        if winc_i18n::active_tag() != before_tag {
            self.settings_locale_changed();
            self.request_redraw();
        }
        glyph_changed
    }

    /// 按语言选择 `choice` 查找匹配的已启用插件语言包。
    fn matching_plugin_localization(
        &self,
        choice: &winc_i18n::LocaleChoice,
    ) -> Option<&crate::app::plugins::LoadedLocalization> {
        let localizations = &self.contributions()?.localizations;
        if localizations.is_empty() {
            return None;
        }
        match choice {
            winc_i18n::LocaleChoice::Fixed(_) => None,
            winc_i18n::LocaleChoice::Custom(tag) => localizations
                .iter()
                .find(|loc| loc.id.eq_ignore_ascii_case(tag)),
            winc_i18n::LocaleChoice::Auto => {
                for sys in winc_i18n::Locale::system_tags() {
                    // 内置语言只有简体中文，系统语言为繁体中文时先用插件提供的繁体中文。
                    if winc_i18n::Locale::is_traditional_chinese(&sys)
                        && let Some(loc) = (localizations.iter())
                            .find(|loc| winc_i18n::Locale::is_traditional_chinese(&loc.id))
                    {
                        return Some(loc);
                    }
                    if winc_i18n::Locale::matching(&sys).is_some() {
                        return None;
                    }
                    if let Some(exact) = localizations
                        .iter()
                        .find(|loc| loc.id.eq_ignore_ascii_case(&sys))
                    {
                        return Some(exact);
                    }
                    let primary = sys.split('-').next().unwrap_or(&sys);
                    if let Some(prefix) = localizations.iter().find(|loc| {
                        loc.id
                            .split('-')
                            .next()
                            .is_some_and(|p| p.eq_ignore_ascii_case(primary))
                    }) {
                        return Some(prefix);
                    }
                }
                None
            }
        }
    }

    /// 切换界面语言并记住选择。
    ///
    /// 界面语言对整个进程生效，各窗口和菜单栏在下一帧使用新语言的文案；系统原生面板在下次启动时生效。
    pub(in crate::app) fn set_locale_choice(&mut self, choice: winc_i18n::LocaleChoice) {
        // 先同步 AppleLanguages，跟随系统时系统语言不再含上次写入的值。
        #[cfg(target_os = "macos")]
        if self.window.handle.is_some() {
            crate::macos::sync_apple_languages(&choice);
        }
        let changed = self.config.language.as_ref() != Some(&choice);
        self.config.language = Some(choice);
        self.sync_active_locale();
        if changed {
            self.settings_locale_changed();
        }
        self.save_config();
        self.request_redraw();
    }

    /// 设置 `git` 程序的路径；`None` 表示在 `PATH` 里查找。随后重新查找 `git` 并刷新。
    pub(in crate::app) fn set_git_path(&mut self, path: Option<String>) {
        if self.config.git_path == path {
            return;
        }
        self.config.git_path = path;
        self.save_config();
        self.git_program_changed();
        self.request_redraw();
    }

    /// 设置编译 LaTeX 的程序，`None` 表示自动查找。
    pub(in crate::app) fn set_latex_path(&mut self, path: Option<String>) {
        if self.config.latex_path == path {
            return;
        }
        self.config.latex_path = path;
        self.save_config();
        self.preview.latex.forget_tool();
        self.find_latex_tool();
        self.request_redraw();
    }

    /// 设置点击工作树时在哪个窗口打开它。
    pub(in crate::app) fn set_open_worktree(&mut self, choice: winc_config::WorktreeOpen) {
        self.config.git_open_worktree = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置日志和文件历史显示的位置，已打开的日志随之移过去。
    pub(in crate::app) fn set_log_placement(&mut self, choice: winc_config::LogPlacement) {
        self.config.git_log_placement = Some(choice);
        self.save_config();
        self.apply_log_placement(true);
        self.request_redraw();
    }

    /// 设置启动且无可恢复的内容时打开的页面。
    pub(in crate::app) fn set_startup_view(&mut self, choice: winc_config::StartupView) {
        self.config.startup_view = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置拉取、同步时合并还是变基。
    pub(in crate::app) fn set_pull_mode(&mut self, choice: winc_config::PullMode) {
        self.config.git_pull = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置调用模型的接口协议。
    pub(in crate::app) fn set_ai_protocol(&mut self, choice: winc_config::AiProtocol) {
        self.config.ai_protocol = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置 Vim 模式下无名寄存器与系统剪贴板的同步方式。
    pub(in crate::app) fn set_vim_clipboard(&mut self, choice: winc_config::VimClipboard) {
        self.config.vim_clipboard = Some(choice);
        self.vim_apply_config();
        self.save_config();
        self.request_redraw();
    }

    /// 设置何时显示空格和制表符。
    pub(in crate::app) fn set_render_whitespace(&mut self, choice: winc_config::RenderWhitespace) {
        self.vim_forget_option(Setting::RenderWhitespace);
        self.config.render_whitespace = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置文件树的排序方式（`tree.sortOrder`），立即重排当前文件树并写入配置文件。
    pub(in crate::app) fn set_tree_sort_order(&mut self, choice: winc_config::TreeSortOrder) {
        self.config.tree_sort_order = Some(choice);
        self.apply_tree_sort_order();
        self.save_config();
        self.request_redraw();
    }

    /// 设置新建终端时运行的命令（`terminal.shell`）；`None` 表示系统默认。已打开的终端不受影响。
    pub(in crate::app) fn set_terminal_shell(&mut self, command: Option<String>) {
        self.settings.selected = Setting::TerminalShell;
        self.config.terminal_shell = command;
        self.save_config();
        self.request_redraw();
    }

    /// 设置分栏时预览所在的位置，并更新布局及配置文件。
    pub(in crate::app) fn set_split_preview_position(
        &mut self,
        position: winc_config::SplitPosition,
    ) {
        self.config.split_preview_position = Some(position);
        self.relayout();
        self.save_config();
        self.request_redraw();
    }

    /// 设置终端面板的位置：`right` 为编辑区右侧，否则为下方。
    pub(in crate::app) fn set_terminal_position(&mut self, right: bool) {
        if right != self.terminal_right() {
            self.toggle_terminal_position();
        }
    }

    /// 设置终端标签的位置：`right` 为右侧，否则为顶部。
    pub(in crate::app) fn set_terminal_tab_position(&mut self, right: bool) {
        self.settings.selected = Setting::TerminalTabPosition;
        if right == (self.config.terminal_vertical_tabs == Some(true)) {
            return;
        }
        self.config.terminal_vertical_tabs = Some(right);
        self.relayout();
        self.save_config();
        self.request_redraw();
    }

    /// 设置终端中用作 Meta 键的 ⌥。
    pub(in crate::app) fn set_option_as_meta(&mut self, choice: winc_config::OptionAsMeta) {
        self.config.option_as_meta = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 设置竖向或横向括号对引导线的显示方式。
    pub(in crate::app) fn set_bracket_guides(
        &mut self,
        setting: Setting,
        choice: winc_config::BracketGuides,
    ) {
        match setting {
            Setting::IndentGuides => self.config.indent_guides = Some(choice),
            Setting::BracketGuides => self.config.bracket_pair_guides = Some(choice),
            Setting::BracketGuidesHorizontal => {
                self.config.bracket_pair_guides_horizontal = Some(choice)
            }
            _ => return,
        }
        // 大文件不解析括号对：在此文档中打开引导线时说明原因。
        if setting != Setting::IndentGuides
            && self.bracket_pair_guides() != winc_config::BracketGuides::Off
            && self.editor.active().is_some_and(|doc| doc.is_large())
        {
            self.flash(t!("editor-bracket-guides-large"));
        }
        self.save_config();
        self.request_redraw();
    }

    /// 设置光标移动的动画方式，并写回配置。
    pub(in crate::app) fn set_smooth_caret(&mut self, style: winc_config::SmoothCaret) {
        self.config.smooth_caret_movement = Some(style);
        self.motion.caret_motion = None;
        self.save_config();
        self.request_redraw();
    }
}
