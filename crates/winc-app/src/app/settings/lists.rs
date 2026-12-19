//! 以逗号分隔填写的列表设置：长行参考线的列号和排除的条目。

use winc_editor::DEFAULT_EXCLUDE;

use super::*;

impl App {
    /// 提交长行参考线的列号并写回配置；清空表示不显示。
    ///
    /// 无法识别时留在输入框中并说明原因，配置不变。
    pub(super) fn settings_commit_rulers(&mut self, value: Option<String>) {
        let Some(columns) = parse_rulers(value.as_deref().unwrap_or("")) else {
            let max = *Config::RULER_RANGE.end();
            let message = t!("settings-editor-rulers-invalid", max = max);
            self.settings.error = Some((Setting::EditorRulers, message));
            self.request_redraw();
            return;
        };
        self.settings_close_field();
        if self.config.editor_rulers != columns {
            self.config.editor_rulers = columns;
            self.save_config();
        }
        self.request_redraw();
    }

    /// 提交排除的条目并写回配置，随即重新列出文件树、文件表和搜索结果；清空表示全部列出。
    ///
    /// 未设置时与默认名单相同的内容不写入配置，默认名单以后更新时随之更新。
    pub(super) fn settings_commit_exclude(&mut self, value: Option<String>) {
        self.settings_close_field();
        let patterns = parse_exclude(value.as_deref().unwrap_or(""));
        let default = self.config.files_exclude.is_none() && patterns == DEFAULT_EXCLUDE;
        let patterns = (!default).then_some(patterns);
        if self.config.files_exclude != patterns {
            self.config.files_exclude = patterns;
            self.save_config();
            self.refresh_exclude();
        }
        self.request_redraw();
    }

    /// 离开提交成功的输入框，回到设置列表。
    fn settings_close_field(&mut self) {
        self.settings.editing = None;
        self.settings.editing_original = None;
        self.settings.error = None;
        self.set_focus(Focus::Settings);
    }
}

/// 返回设置中显示的长行参考线的列号，例如「80, 120」；未设置参考线时返回 `None`。
pub(crate) fn rulers_text(columns: &[usize]) -> Option<String> {
    let text: Vec<String> = columns.iter().map(usize::to_string).collect();
    (!text.is_empty()).then(|| text.join(", "))
}

/// 解析设置中输入的长行参考线列号，按从小到大排列并去掉重复的列。
///
/// 各项以逗号、顿号或空白分隔；任一项不是 [`Config::RULER_RANGE`] 内的整数时返回 `None`。
fn parse_rulers(text: &str) -> Option<Vec<usize>> {
    let separator = |c: char| matches!(c, ',' | '，' | '、') || c.is_whitespace();
    let mut columns = (text.split(separator).filter(|part| !part.is_empty()))
        .map(|part| {
            part.parse()
                .ok()
                .filter(|c| Config::RULER_RANGE.contains(c))
        })
        .collect::<Option<Vec<usize>>>()?;
    columns.sort_unstable();
    columns.dedup();
    Some(columns)
}

/// 返回设置中显示的排除的条目，例如 `.git, node_modules`；未设置时为默认名单，设为空时返回
/// `None`。
pub(crate) fn exclude_text(patterns: &Option<Vec<String>>) -> Option<String> {
    let text = match patterns {
        Some(patterns) => patterns.join(", "),
        None => DEFAULT_EXCLUDE.join(", "),
    };
    (!text.is_empty()).then_some(text)
}

/// 解析设置中输入的排除的条目：各项以逗号或顿号分隔（写法中可以有空格），去掉空项和重复项，
/// 保持原有顺序（`!` 开头的写法要排在它重新收录的条目之后）。
fn parse_exclude(text: &str) -> Vec<String> {
    let mut patterns: Vec<String> = Vec::new();
    for part in text.split([',', '，', '、']).map(str::trim) {
        if !part.is_empty() && !patterns.iter().any(|p| p == part) {
            patterns.push(part.to_owned());
        }
    }
    patterns
}
