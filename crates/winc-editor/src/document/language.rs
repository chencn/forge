//! 按文件名及首行确定文档语言。

use super::*;
use winc_syntax::{FileAssociations, Language, LanguageRegistry};

impl Document {
    /// 按文件名或首行中的 `#!` 确定语言并重建高亮状态。
    ///
    /// 语言变化会影响列对齐和折叠，因此递增 `revision`，使相关缓存失效。
    pub fn set_language(&mut self, file_name: &str) {
        self.detect_language(file_name, None, true);
    }

    /// 改用指定的语言并重建高亮状态。换用预览方式不同的语言时回到源代码。
    pub fn choose_language(&mut self, language: &'static Language) {
        self.choose_window_language(language, None);
    }

    pub(crate) fn choose_window_language(
        &mut self,
        language: &'static Language,
        associations: Option<&FileAssociations>,
    ) {
        self.choose_highlighter(make_highlighter(language, associations));
    }

    fn choose_highlighter(&mut self, highlighter: Highlighter) {
        self.language_chosen = true;
        self.restored_language = None;
        self.apply_language(highlighter);
    }

    fn apply_language(&mut self, highlighter: Highlighter) {
        if self.preview_mode() != PreviewMode::Source
            && PreviewKind::of(highlighter.language()) != self.preview_kind()
        {
            self.set_preview_mode(PreviewMode::Source);
        }
        self.highlighter = highlighter;
        self.plugin_changed();
        self.lookup_defaults();
        // 文件内容即使不变，列对齐、折叠和粘滞滚动的缓存也依赖所选语言。
        self.revision += 1;
        self.columns = None;
        self.follow_unicode_escapes();
    }

    /// 为文档选择窗口注册的词法定义。
    pub fn choose_runtime_language(&mut self, registry: &LanguageRegistry, id: &str) {
        self.choose_highlighter(registry.highlighter(id));
    }

    /// 返回手动指定的语言。按文件名识别时返回 `None`。
    pub fn chosen_language(&self) -> Option<&'static Language> {
        self.language_chosen.then(|| self.highlighter.language())
    }

    /// 恢复备份中的语言或按文件名更新未手动指定的语言。返回语言是否改变。
    pub fn update_language(&mut self, associations: Option<&FileAssociations>) -> bool {
        if let Some(language) = self
            .restored_language
            .as_deref()
            .and_then(|id| associations?.by_id(id))
        {
            self.choose_window_language(language, associations);
            return true;
        }
        let previous = self.highlighter.language();
        if self.language_chosen && !previous.has_highlighting() && previous.id != "text" {
            match associations.and_then(|types| types.by_id(previous.id)) {
                Some(language) => {
                    if !self.matches_language(language, associations) {
                        self.choose_window_language(language, associations);
                        return true;
                    }
                }
                None => {
                    self.language_chosen = false;
                    if self.path.is_none() {
                        self.choose_language(winc_syntax::detect(""));
                        self.language_chosen = false;
                        return true;
                    }
                }
            }
        }
        if self.language_chosen || self.is_pending() {
            return false;
        }
        let Some(name) = self
            .path
            .as_deref()
            .and_then(crate::file_name)
            .map(std::borrow::Cow::into_owned)
            .or_else(|| self.untitled_name.clone())
        else {
            return false;
        };
        self.detect_language(&name, associations, false)
    }

    pub(crate) fn reset_detected_language(
        &mut self,
        name: &str,
        associations: Option<&FileAssociations>,
    ) -> bool {
        self.restored_language = None;
        self.detect_language(name, associations, true)
    }

    pub(super) fn detect_language(
        &mut self,
        name: &str,
        associations: Option<&FileAssociations>,
        force: bool,
    ) -> bool {
        let first: String = self
            .text
            .line_prefix(0, SHEBANG_CHARS * 4)
            .slice()
            .chars()
            .take(SHEBANG_CHARS)
            .collect();
        let language = associations
            .unwrap_or(FileAssociations::empty())
            .detect(name, &first);
        let changed = !self.matches_language(language, associations);
        if changed || force {
            self.language_chosen = false;
            self.apply_language(make_highlighter(language, associations));
        }
        changed
    }

    fn matches_language(
        &self,
        language: &Language,
        associations: Option<&FileAssociations>,
    ) -> bool {
        std::ptr::eq(language, self.highlighter.language())
            && (language.has_highlighting()
                || self
                    .highlighter
                    .uses_runtime(associations.and_then(|types| types.registry(language))))
    }
}

pub(crate) fn make_highlighter(
    language: &'static Language,
    associations: Option<&FileAssociations>,
) -> Highlighter {
    if let Some(registry) = associations.and_then(|types| types.registry(language)) {
        Highlighter::with_runtime(language, registry.clone(), language.id)
    } else {
        Highlighter::new(language)
    }
}
