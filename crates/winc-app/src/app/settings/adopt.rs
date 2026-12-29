//! 采用配置文件中的新配置：按变化的项更新本窗口。

use super::*;

impl App {
    /// 改用配置文件中刚写好的配置 `config`，按变化的项更新本窗口。
    ///
    /// `config` 由另一个窗口写入，或者是本窗口写回时文件中带有手动修改的项。更新的内容包括字体和
    /// 字号、Tab 宽度、主题和各开关，效果与在本窗口的设置页中修改相同，只是不再写文件。
    pub(crate) fn adopt_config(&mut self, config: Config) {
        let (lsp, debug) = (self.lsp_enabled(), self.debug_enabled());
        let old = std::mem::replace(&mut self.config, config);
        let lsp_module = self.lsp_enabled() != lsp;
        let debug_module = self.debug_enabled() != debug;
        let new = &self.config;
        if old.keymap != new.keymap || old.shortcuts != new.shortcuts {
            for problem in winc_keymap::install_from(new) {
                eprintln!("winc: {problem}");
            }
            self.keymap_changed();
        }
        let new = &self.config;
        let zoom = old.ui_zoom != new.ui_zoom;
        let fonts = (old.editor_font != new.editor_font || old.ui_font != new.ui_font)
            || (old.editor_size != new.editor_size || old.ui_size != new.ui_size)
            || (old.terminal_font != new.terminal_font || old.terminal_size != new.terminal_size)
            || (old.markdown_font != new.markdown_font || old.markdown_size != new.markdown_size)
            || (old.ui_font_weight != new.ui_font_weight
                || old.editor_font_weight != new.editor_font_weight
                || old.terminal_font_weight != new.terminal_font_weight)
            || (old.editor_font_features != new.editor_font_features
                || old.terminal_font_features != new.terminal_font_features);
        let theme = (old.theme != new.theme || old.dark_theme != new.dark_theme)
            || old.light_theme != new.light_theme;
        let tab_width = (old.tab_width != new.tab_width)
            .then_some(new.tab_width)
            .flatten();
        let terminal = old.terminal_minimum_contrast != new.terminal_minimum_contrast
            || old.terminal_bold_is_bright != new.terminal_bold_is_bright;
        let (wrap, sticky) = (
            old.word_wrap != new.word_wrap,
            old.sticky_scroll != new.sticky_scroll,
        );
        let align = (old.align_columns != new.align_columns).then_some(new.align_columns);
        let controls = (old.render_control_characters != new.render_control_characters)
            .then_some(new.render_control_characters);
        let defaults = old.tab_width != new.tab_width
            || old.insert_spaces != new.insert_spaces
            || old.word_wrap != new.word_wrap
            || old.editor_rulers != new.editor_rulers
            || old.format_on_save != new.format_on_save;
        let images = old.markdown_remote_images != new.markdown_remote_images;
        let minimap = old.minimap != new.minimap
            || old.line_numbers != new.line_numbers
            || old.status_bar != new.status_bar;
        let compact = old.compact_folders != new.compact_folders;
        let tree_sort_order = old.tree_sort_order != new.tree_sort_order;
        let tree_details = old.tree_show_details != new.tree_show_details;
        let exclude = old.files_exclude != new.files_exclude
            || old.git_ignored_repositories != new.git_ignored_repositories;
        let diff_layout = old.diff_inline != new.diff_inline
            || old.diff_align_unchanged != new.diff_align_unchanged;
        let diff_collapse = old.diff_collapse_unchanged != new.diff_collapse_unchanged;
        let diff_indent = old.diff_indent_heuristic != new.diff_indent_heuristic;
        let commit_tree = old.git_commit_tree != new.git_commit_tree;
        let staging_view = old.git_staging_area != new.git_staging_area;
        let combined_view = old.git_combined_diff != new.git_combined_diff;
        let language = old.language != new.language;
        #[cfg(target_os = "macos")]
        if language && self.window.handle.is_some() {
            crate::macos::sync_apple_languages(&new.language.clone().unwrap_or_default());
        }
        let git = old.git_enabled != new.git_enabled;
        let git_program = old.git_path != new.git_path;
        let scan_depth = old.repository_scan_depth != new.repository_scan_depth;
        let trust_all = old.git_trust_all_repositories != new.git_trust_all_repositories;
        let forget_credentials = old.git_remember_credentials != Some(false)
            && new.git_remember_credentials == Some(false);
        let forget_passwords = old.remote_remember_passwords == Some(true)
            && new.remote_remember_passwords != Some(true);
        let title_bar = old.ui_native_title_bar != new.ui_native_title_bar;
        let stop_terminal =
            old.terminal_enabled != new.terminal_enabled && new.terminal_enabled == Some(false);
        let stop_outputs = (old.terminal_restore_output != new.terminal_restore_output
            && new.terminal_restore_output == Some(false))
            || (old.terminal_restore_session != new.terminal_restore_session
                && new.terminal_restore_session == Some(false));
        let stop_problems =
            old.terminal_mark_errors == Some(true) && new.terminal_mark_errors != Some(true);
        let stop_remote =
            old.remote_enabled != new.remote_enabled && new.remote_enabled != Some(true);
        let plugins = old.plugins_enabled != new.plugins_enabled
            || old.plugins_active != new.plugins_active
            || old.plugins_settings != new.plugins_settings
            || old.plugins_dev != new.plugins_dev
            || old.plugins_check_updates != new.plugins_check_updates
            || old.lsp_enabled != new.lsp_enabled
            || old.debug_enabled != new.debug_enabled;
        let inlays = old.lsp_inlay_hints != new.lsp_inlay_hints;
        let lsp_servers = old.lsp_servers != new.lsp_servers;
        let lsp_auto_start = old.lsp_auto_start != Some(true) && new.lsp_auto_start == Some(true);
        let extension_languages = old.extension_languages != new.extension_languages;
        let terminal_position = old.terminal_right != new.terminal_right;
        let terminal_theme = old.terminal_theme != new.terminal_theme;
        if old.remote_hosts != new.remote_hosts
            || old.remote_server_dir != new.remote_server_dir
            || old.remote_env != new.remote_env
        {
            crate::app::remote::hosts::install(new);
        }

        let line_height = old.editor_line_height != new.editor_line_height
            || old.terminal_line_height != new.terminal_line_height;
        // 窗口字体同步。
        let glyph_language = language && self.sync_active_locale();

        if fonts || glyph_language {
            // 别的窗口已经用上了这些字体，这里也用得上；万一用不上，留着原来的字体。
            let _ = self.apply_fonts();
        } else if line_height {
            // 行高只影响度量和排版，不必重新加载字体。
            self.apply_font_sizes();
        }
        if zoom {
            self.apply_zoom();
        }
        if terminal_theme {
            self.terminal_theme_changed();
        }
        if let Some(width) = tab_width {
            self.editor.tab_width = width;
            self.ensure_caret_visible();
        }
        if old.tab_width != self.config.tab_width || old.insert_spaces != self.config.insert_spaces
        {
            self.editor
                .set_indent_defaults(self.config.insert_spaces, self.config.tab_width);
        }
        if theme {
            self.apply_theme(self.config.theme.unwrap_or(ThemeChoice::Auto));
        } else if terminal {
            self.terminal_theme_changed();
        }
        if sticky {
            self.caches.sticky_cache.clear();
        }
        if extension_languages {
            self.extension_languages_changed();
        }
        if defaults {
            self.refresh_language_defaults();
        }
        if wrap {
            self.word_wrap_changed();
        }
        if let Some(align) = align {
            self.editor.set_align_columns(align != Some(false));
        }
        if let Some(controls) = controls {
            self.editor.set_render_controls(controls != Some(false));
            self.caches.sticky_cache.clear();
            self.relayout();
            self.clamp_scroll();
        }
        if minimap {
            self.relayout();
        }
        if compact {
            self.apply_compact_folders();
        }
        if tree_sort_order {
            self.apply_tree_sort_order();
        }
        if tree_details {
            self.apply_tree_details();
        }
        if exclude {
            self.refresh_exclude();
        }
        if diff_collapse {
            self.apply_diff_collapse();
        }
        if diff_indent {
            self.apply_diff_indent_heuristic();
        }
        if diff_layout {
            self.apply_diff_layout();
        }
        if commit_tree {
            // 重置回默认（配置中移除 `git.commitTree`）时同步清掉旧状态文件里的残留值，
            // 避免回退到旧状态文件导致重置不生效。
            if self.config.git_commit_tree.is_none() && self.state.commit_tree {
                self.update_state(|state| state.commit_tree = false);
            }
            self.apply_commit_layout();
        }
        if staging_view {
            self.apply_staging_view();
        }
        if combined_view {
            self.apply_combined_view();
        }
        if old.git_log_placement != self.config.git_log_placement {
            self.apply_log_placement(false);
        }
        if old.ai_headers != self.config.ai_headers {
            self.refresh_ai_header_rows();
        }
        if old.git_generate_commit_message != self.config.git_generate_commit_message {
            self.sync_ai_commit_visibility();
        }
        if old.remote_hosts != self.config.remote_hosts {
            self.update_workspace_watch(&old);
            self.refresh_host_rows();
        }
        if old.system_proxy != self.config.system_proxy
            || old.network_proxy != self.config.network_proxy
            || old.network_proxy_git != self.config.network_proxy_git
            || old.network_proxy_ai != self.config.network_proxy_ai
        {
            winc_editor::proxy::configure(&self.config);
        }
        if old.word_separators != self.config.word_separators {
            winc_core::movement::set_word_separators(self.config.word_separators.as_deref());
        }
        if images {
            self.preview.markdown.forget_images();
        }
        if git {
            self.git_folder_changed();
        } else if git_program {
            self.git_program_changed();
        } else if scan_depth {
            self.git_scan_repositories();
        } else if trust_all {
            self.git_trust_all_changed();
        }
        if forget_credentials {
            crate::app::git::question::forget_credentials();
        }
        if forget_passwords {
            crate::app::remote::passwords::forget_all();
        }
        if stop_terminal {
            self.stop_terminal();
        }
        if stop_outputs {
            self.stop_terminal_outputs();
        }
        if stop_problems {
            self.clear_run_problems();
        }
        if stop_remote {
            self.stop_remote();
        }
        if plugins {
            self.plugins_config_changed();
            if self.plugins_enabled() {
                self.reload_state();
            }
        }
        if lsp_module {
            self.lsp_module_changed();
        }
        if debug_module {
            self.debug_module_changed();
        }
        if inlays {
            self.lsp_inlays_changed();
        }
        self.sync_problems_tab();
        if !lsp_module {
            let host = self.workspace_host();
            let host = host.as_ref().map(winc_backend::Target::as_str);
            let languages: Vec<_> = (self.editor.documents.iter())
                .map(|doc| doc.highlighter.language().id)
                .filter(|id| old.lsp_command(id, host) != self.config.lsp_command(id, host))
                .collect();
            if !languages.is_empty() {
                self.plugin_lsp_changed(&languages);
            }
        }
        if lsp_servers {
            self.lsp_servers_changed();
        }
        if lsp_auto_start {
            self.auto_start_lsp();
        }
        if terminal_position {
            self.terminal_position_changed();
        }
        self.keep_one_aux_tab();
        self.leave_unlisted_settings_page();
        self.reload_run_configs();
        if title_bar {
            self.sync_title_bar();
        }
        self.vim_apply_config();
        if language {
            self.settings_locale_changed();
        }
        if self.settings.open {
            self.refresh_changed_settings();
        }
        self.relayout();
        self.request_redraw();
    }

    /// 界面语言改变后更新设置浮层中预先写好的文字：格式化页和语言服务器页的各行、出错提示，
    /// 以及含有旧文字的快照。
    pub(in crate::app) fn settings_locale_changed(&mut self) {
        self.sync_terminal_labels();
        #[cfg(target_os = "macos")]
        if self.window.handle.is_some() {
            crate::macos::relocalize_app_menu();
            crate::macos::relocalize_window_menus();
        }
        if self.plugins.is_some() {
            self.relocalize_plugins();
        }
        if self.plugins_enabled() {
            self.refresh_community_view();
            self.settings.community_readme_cache.clear();
            self.settings.local_readme_cache.clear();
            self.ensure_market_detail();
            if self.settings.open
                && self.settings.selected.page() == winc_layout::SettingsPage::Plugins
                && self.settings.listed.plugin_tab == winc_layout::PluginTab::Installed
            {
                self.ensure_local_plugin_readme(self.settings.listed.selected_installed);
            }
            self.settings.plugin_md_layout = None;
        }
        if !self.settings.open {
            return;
        }
        self.relocalize_format_rows();
        self.relocalize_lsp_rows();
        // 与换页时相同：输入框的出错提示在下次提交时重新写出，无法使用的字体立即按新语言说明。
        self.settings.error = self.broken_font(self.settings.selected.page());
        self.settings.cache = None;
        self.settings.scroll_base = None;
    }
}
