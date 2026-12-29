//! 设置页中的数值设置：字号、行高、字重、不透明度、制表符长度、查找仓库的层数、等待模型响应的
//! 时间的显示值和逐档调整。

use std::ops::RangeInclusive;

use super::*;

/// 设置页中背景图片不透明度每次调整的量（百分比）。
const OPACITY_STEP: f32 = 5.0;

/// 设置页中字重每次调整的量。
const FONT_WEIGHT_STEP: u16 = 100;

/// 设置页中行高与字号之比每 1 倍分成的档数：每档 0.1 倍，12 号字下约 1 像素。
const LINE_HEIGHT_DIVISIONS: f32 = 10.0;

/// 设置页中鼠标滚轮灵敏度每 1 倍分成的档数：每档 0.25 倍。
const WHEEL_SPEED_DIVISIONS: f32 = 4.0;

/// 设置页中等待模型响应的时间每次调整的量（秒）：取自调参，逐秒调整过细。
const AI_TIMEOUT_STEP: u64 = 10;

/// 设置页中行尾追溯悬浮延迟每次调整的量（毫秒）。
const BLAME_HOVER_DELAY_STEP: u64 = 100;

/// 把 `value` 加 1（`up` 为 `true`）或减 1，结果限制在 `range` 之内。
pub(super) fn step(value: f32, up: bool, range: RangeInclusive<f32>) -> f32 {
    let next = if up { value + 1.0 } else { value - 1.0 };
    next.clamp(*range.start(), *range.end())
}

/// 按 `1 / divisions` 一档把 `current` 调大（`up` 为 `true`）或调小一档，限制在 `range` 内。
///
/// 不在档位上的值移到该方向上最近的一档；按档位序号计算，避免浮点累加误差。
fn step_fraction(current: f32, divisions: f32, up: bool, range: RangeInclusive<f32>) -> f32 {
    // 序号的浮点误差在 0.001 档以内时视为已在档位上。
    let index = current * divisions;
    let next = if up {
        (index + 1e-3).floor() + 1.0
    } else {
        (index - 1e-3).ceil() - 1.0
    };
    (next / divisions).clamp(*range.start(), *range.end())
}

/// 把行高与字号之比 `current` 调大（`up` 为 `true`）或调小一档，限制在
/// [`Config::LINE_HEIGHT_RANGE`] 内。
fn step_line_height(current: f32, up: bool) -> f32 {
    step_fraction(
        current,
        LINE_HEIGHT_DIVISIONS,
        up,
        Config::LINE_HEIGHT_RANGE,
    )
}

/// 返回行高与字号之比的显示文字：保留两位小数，第二位为 0 时省去（`1.54`、`1.6`、`2.0`）。
fn line_height_text(ratio: f32) -> String {
    let mut text = format!("{ratio:.2}");
    if text.ends_with('0') {
        text.pop();
    }
    text
}

/// 返回鼠标滚轮速度的显示文字：保留最多两位小数并省去末尾的零（`0.25`、`1`、`1.5`）。
fn wheel_speed_text(speed: f32) -> String {
    let mut text = format!("{speed:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

impl App {
    /// 返回数值设置当前的显示值，以及是否已到范围的下限、上限（到限的一侧按钮变淡）。
    pub(crate) fn setting_value(&self, setting: Setting) -> (String, bool, bool) {
        let (value, range) = match setting {
            Setting::EditorSize => (
                self.config.editor_size.unwrap_or(CODE_FONT),
                Config::EDITOR_SIZE_RANGE,
            ),
            Setting::EditorLineHeight => (
                self.config.editor_line_height.unwrap_or(LINE_HEIGHT_RATIO),
                Config::LINE_HEIGHT_RANGE,
            ),
            Setting::MouseWheelSpeed => (
                self.config.mouse_wheel_scroll_sensitivity.unwrap_or(1.0),
                Config::WHEEL_SPEED_RANGE,
            ),
            Setting::UiSize => (
                self.config.ui_size.unwrap_or(UI_FONT),
                Config::UI_SIZE_RANGE,
            ),
            Setting::FontWeight => (
                f32::from(ui_font_weight(&self.config)),
                Config::FONT_WEIGHT_RANGE,
            ),
            Setting::EditorFontWeight => (
                f32::from(editor_font_weight(&self.config)),
                Config::FONT_WEIGHT_RANGE,
            ),
            Setting::BackgroundOpacity => (
                (self.config.ui_background_opacity).unwrap_or(Config::BACKGROUND_OPACITY),
                Config::BACKGROUND_OPACITY_RANGE,
            ),
            Setting::TerminalSize => (
                ViewFonts::of(&self.config).terminal,
                Config::EDITOR_SIZE_RANGE,
            ),
            Setting::TerminalLineHeight => (
                self.config
                    .terminal_line_height
                    .unwrap_or(LINE_HEIGHT_RATIO),
                Config::LINE_HEIGHT_RANGE,
            ),
            Setting::TerminalFontWeight => (
                f32::from(terminal_font_weight(&self.config)),
                Config::FONT_WEIGHT_RANGE,
            ),
            Setting::MarkdownSize => (
                crate::app::preview::markdown::laid::body_size(self),
                Config::EDITOR_SIZE_RANGE,
            ),
            Setting::TabWidth => (
                self.config.tab_width.unwrap_or(self.editor.tab_width) as f32,
                Config::TAB_WIDTH_RANGE,
            ),
            Setting::MaxTabs => (
                self.config.max_tabs.unwrap_or(0) as f32,
                Config::MAX_TABS_RANGE,
            ),
            Setting::GitScanDepth => (
                self.repository_scan_depth() as f32,
                Config::REPOSITORY_SCAN_DEPTH_RANGE,
            ),
            Setting::GitInlineBlameHoverDelay => (
                self.config
                    .git_inline_blame_hover_delay
                    .unwrap_or(Config::GIT_INLINE_BLAME_HOVER_DELAY) as f32,
                Config::GIT_INLINE_BLAME_HOVER_DELAY_RANGE,
            ),
            Setting::LspInitializeTimeout => (
                self.config
                    .lsp_initialize_timeout
                    .unwrap_or(Config::LSP_INITIALIZE_TIMEOUT) as f32,
                Config::LSP_INITIALIZE_TIMEOUT_RANGE,
            ),
            Setting::AiTimeout => (
                self.config.ai_timeout.unwrap_or(Config::AI_TIMEOUT) as f32,
                Config::AI_TIMEOUT_RANGE,
            ),
            _ => return (String::new(), true, true),
        };

        let text = match setting {
            Setting::EditorLineHeight | Setting::TerminalLineHeight => line_height_text(value),
            Setting::MouseWheelSpeed => wheel_speed_text(value),
            Setting::MaxTabs if value == 0.0 => t!("settings-max-tabs-unlimited").to_owned(),
            _ => format!("{value:.0}"),
        };
        (text, value <= *range.start(), value >= *range.end())
    }

    /// 把字重设置改为 `weight` 并写回配置，值没有变化时不做任何事。
    pub(super) fn set_font_weight(&mut self, setting: Setting, weight: u16) {
        if self.setting_value(setting).0 == weight.to_string() {
            return;
        }
        let changed = (weight != Config::FONT_WEIGHT).then_some(weight);
        match setting {
            Setting::FontWeight => self.config.ui_font_weight = changed,
            Setting::EditorFontWeight => self.config.editor_font_weight = changed,
            // 与终端字号相同：调整后写入配置，不再随编辑区字重变化。
            _ => self.config.terminal_font_weight = Some(weight),
        }
        self.apply_fonts().ok();
        self.save_config();
        self.request_redraw();
    }

    /// 把字号、行高、制表符长度这类数值设置调大（`up` 为 `true`）或调小一档，并写回配置。
    pub(in crate::app) fn settings_adjust(&mut self, setting: Setting, up: bool) {
        match setting {
            Setting::EditorSize => {
                let current = self.config.editor_size.unwrap_or(CODE_FONT);
                self.config.editor_size = Some(step(current, up, Config::EDITOR_SIZE_RANGE));
                self.apply_fonts().ok();
            }
            // 只改行高，无需重新加载字体。
            Setting::EditorLineHeight => {
                let current = self.config.editor_line_height.unwrap_or(LINE_HEIGHT_RATIO);
                self.config.editor_line_height = Some(step_line_height(current, up));
                self.apply_font_sizes();
            }
            Setting::MouseWheelSpeed => {
                let current = self.config.mouse_wheel_scroll_sensitivity.unwrap_or(1.0);
                self.config.mouse_wheel_scroll_sensitivity = Some(step_fraction(
                    current,
                    WHEEL_SPEED_DIVISIONS,
                    up,
                    Config::WHEEL_SPEED_RANGE,
                ));
            }
            Setting::UiSize => {
                let current = self.config.ui_size.unwrap_or(UI_FONT);
                self.config.ui_size = Some(step(current, up, Config::UI_SIZE_RANGE));
                self.apply_fonts().ok();
            }
            Setting::FontWeight | Setting::EditorFontWeight | Setting::TerminalFontWeight => {
                let current = match setting {
                    Setting::FontWeight => ui_font_weight(&self.config),
                    Setting::EditorFontWeight => editor_font_weight(&self.config),
                    _ => terminal_font_weight(&self.config),
                };
                let next = if up {
                    current + FONT_WEIGHT_STEP
                } else {
                    current.saturating_sub(FONT_WEIGHT_STEP)
                };
                let range = Config::FONT_WEIGHT_RANGE;
                let next = next.clamp(*range.start() as u16, *range.end() as u16);
                return self.set_font_weight(setting, next);
            }
            Setting::BackgroundOpacity => {
                let range = Config::BACKGROUND_OPACITY_RANGE;
                let current =
                    (self.config.ui_background_opacity).unwrap_or(Config::BACKGROUND_OPACITY);
                let next = current + if up { OPACITY_STEP } else { -OPACITY_STEP };
                self.config.ui_background_opacity = Some(next.clamp(*range.start(), *range.end()));
            }
            // 只改字号，无需重新加载字体。
            Setting::TerminalSize => {
                let current = ViewFonts::of(&self.config).terminal;
                self.config.terminal_size = Some(step(current, up, Config::EDITOR_SIZE_RANGE));
                self.apply_font_sizes();
            }
            Setting::TerminalLineHeight => {
                let current = self
                    .config
                    .terminal_line_height
                    .unwrap_or(LINE_HEIGHT_RATIO);
                self.config.terminal_line_height = Some(step_line_height(current, up));
                self.apply_font_sizes();
            }
            Setting::MarkdownSize => {
                use crate::app::preview::markdown::laid::{body_size, scaled_body_size};
                // 调回随编辑区变化的字号时清除设置，之后继续随编辑区字号变化。
                let next = step(body_size(self), up, Config::EDITOR_SIZE_RANGE);
                self.config.markdown_size = (next != scaled_body_size(self)).then_some(next);
                self.request_redraw();
            }
            Setting::TabWidth => {
                let current = self.config.tab_width.unwrap_or(self.editor.tab_width);
                let next = step(current as f32, up, Config::TAB_WIDTH_RANGE) as usize;
                self.config.tab_width = Some(next);
                self.editor.tab_width = next;
                self.editor
                    .set_indent_defaults(self.config.insert_spaces, self.config.tab_width);
                self.refresh_language_defaults();
                self.ensure_caret_visible();
            }
            Setting::MaxTabs => {
                let current = self.config.max_tabs.unwrap_or(0) as f32;
                self.config.max_tabs = Some(step(current, up, Config::MAX_TABS_RANGE) as usize);
            }
            // 加深后查找新增的层；减少层数不移除已列出的仓库。
            Setting::GitScanDepth => {
                let current = self.repository_scan_depth() as f32;
                let next = step(current, up, Config::REPOSITORY_SCAN_DEPTH_RANGE) as usize;
                self.config.repository_scan_depth = Some(next);
                self.git_scan_repositories();
            }
            Setting::LspInitializeTimeout => {
                self.config.lsp_initialize_timeout = Some(step_u64(
                    self.config
                        .lsp_initialize_timeout
                        .unwrap_or(Config::LSP_INITIALIZE_TIMEOUT),
                    5,
                    Config::LSP_INITIALIZE_TIMEOUT_RANGE,
                    up,
                ));
            }
            Setting::AiTimeout => {
                self.config.ai_timeout = Some(step_u64(
                    self.config.ai_timeout.unwrap_or(Config::AI_TIMEOUT),
                    AI_TIMEOUT_STEP,
                    Config::AI_TIMEOUT_RANGE,
                    up,
                ));
            }
            Setting::GitInlineBlameHoverDelay => {
                self.config.git_inline_blame_hover_delay = Some(step_u64(
                    self.config
                        .git_inline_blame_hover_delay
                        .unwrap_or(Config::GIT_INLINE_BLAME_HOVER_DELAY),
                    BLAME_HOVER_DELAY_STEP,
                    Config::GIT_INLINE_BLAME_HOVER_DELAY_RANGE,
                    up,
                ));
            }
            _ => return,
        }

        self.save_config();
        self.request_redraw();
    }
}

fn step_u64(current: u64, step: u64, range: std::ops::RangeInclusive<f32>, up: bool) -> u64 {
    let next = if up {
        current + step
    } else {
        current.saturating_sub(step)
    };
    (next as f32).clamp(*range.start(), *range.end()) as u64
}
