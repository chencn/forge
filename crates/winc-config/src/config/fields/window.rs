//! 窗口标识色的读写规则。

use super::*;

/// `window` 一节，只在项目配置中使用。
pub(super) const WINDOW: &[Field] = &[Field {
    key: "color",
    hint: Hint::String,
    read: |config, value, name, problems| {
        let digits = value.as_str().and_then(|text| text.strip_prefix('#'));
        config.window_color = digits
            .filter(|digits| digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|digits| u32::from_str_radix(digits, 16).ok());
        if config.window_color.is_none() {
            problems.push(t!("config-window-color-invalid", name = name));
        }
    },
    write: |config| {
        let rgb = config.window_color?;
        Some(Json::String(format!("#{rgb:06x}")))
    },
}];
