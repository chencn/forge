//! 插件输入与设置字段的取值校验及其提示文字。

use std::collections::BTreeMap;
use std::path::Path;

use winc_backend::fs;
use winc_config::Json;
use winc_config::plugin::{
    self, ContextVariable, Input, InputType, Platform, Reference, Violation,
};
use winc_editor::format::Places;
use winc_i18n::t;

use super::super::candidates;
use super::{PluginFieldKind, PluginInputField, ResolvedInput, paths};
use crate::app::terminal::run::PluginCommandContext;

/// 返回未记住值时字段的初始值。没有默认值时布尔为假，选项为第一项，多选不勾选任何一项，
/// 文本与路径为空。多选的初始值按 `options` 的顺序排列。
pub(in crate::app::plugins) fn initial_value(spec: &Input, default: Option<Json>) -> Option<Json> {
    if spec.kind == InputType::Flags {
        let picked = default.and_then(|value| spec.arguments(&value));
        return Some(flags_json(spec, &picked.unwrap_or_default()));
    }
    default.or_else(|| match spec.kind {
        InputType::Boolean => Some(Json::Bool(false)),
        InputType::Choice => spec.options.first().cloned().map(Json::String),
        InputType::Number | InputType::Flags => None,
        InputType::Text
        | InputType::File
        | InputType::Folder
        | InputType::SaveFile
        | InputType::Secret => Some(Json::String(String::new())),
    })
}

/// 返回字段当前生效的默认值，文本模板中的设置与上下文变量已展开。
///
/// 默认值为候选路径数组时，取项目目录下第一个有匹配的候选路径。
pub(in crate::app::plugins) fn input_default(
    spec: &Input,
    settings: &BTreeMap<String, String>,
    context: &PluginCommandContext<'_>,
) -> Option<Json> {
    if spec.default_candidates().next().is_some() {
        return candidates::resolve(spec, context.candidate_matches());
    }
    spec.resolve_default(
        |key| settings.get(key).cloned(),
        |template| {
            plugin::substitute(template, |reference| match reference {
                Reference::Setting(key) => settings.get(key).cloned(),
                Reference::Context(ContextVariable::SelectionText) => None,
                Reference::Context(variable) => context.value(variable),
                Reference::Input(_) | Reference::Nearest(_) | Reference::Unknown(_) => None,
            })
            .unwrap_or_default()
        },
    )
}

/// 返回提交的值是否与字段的初始值相同。路径字段比较去掉首尾空白后的文字。
pub(in crate::app::plugins) fn same_as_initial(
    spec: &Input,
    value: &Json,
    initial: Option<&Json>,
) -> bool {
    let Some(initial) = initial else {
        return false;
    };
    if spec.is_path() {
        return value.as_str() == initial.as_str().map(str::trim);
    }
    value == initial
}

/// 格式化展示在设置页「记住的值」分组中的值文字。
///
/// 带 `discover` 的选项中的路径按 `places` 写短，为空时写出系统 `platform` 上的 `auto`。
pub(in crate::app) fn format_remembered_value(
    spec: &Input,
    value: &Json,
    places: &Places,
    platform: Option<Platform>,
) -> String {
    match (spec.kind, value) {
        (InputType::Boolean, Json::Bool(true)) => t!("settings-plugin-remembered-true").to_owned(),
        (InputType::Boolean, Json::Bool(false)) => {
            t!("settings-plugin-remembered-false").to_owned()
        }
        (InputType::Number, Json::Number(number)) => number.to_string(),
        (InputType::Flags, Json::Array(_)) => {
            let picked = spec.arguments(value).unwrap_or_default();
            if picked.is_empty() {
                return t!("settings-plugin-remembered-none").to_owned();
            }
            let labels: Vec<_> = picked.iter().map(|item| spec.label_for(item)).collect();
            labels.join(t!("settings-list-separator"))
        }
        (_, Json::String(text)) => {
            let label = spec.label_for(text);
            crate::app::plugins::choice_text(spec, label, places, platform).into_owned()
        }
        _ => plugin::setting_text(value),
    }
}

/// 返回约束不满足时显示的文字，文本模式优先使用清单中的说明。
pub(in crate::app) fn violation_message(violation: Violation, pattern_message: &str) -> String {
    match violation {
        Violation::Range(Some(min), Some(max)) => t!(
            "settings-plugin-input-error-range",
            min = min.to_string(),
            max = max.to_string()
        ),
        Violation::Range(Some(min), None) => {
            t!("settings-plugin-input-error-min", min = min.to_string())
        }
        Violation::Range(None, Some(max)) => {
            t!("settings-plugin-input-error-max", max = max.to_string())
        }
        Violation::Range(None, None) => t!("settings-plugin-invalid-value").to_owned(),
        Violation::Integer => t!("settings-plugin-input-error-integer").to_owned(),
        Violation::Pattern if !pattern_message.is_empty() => pattern_message.to_owned(),
        Violation::Pattern => t!("settings-plugin-input-error-pattern").to_owned(),
        Violation::Path => t!("settings-plugin-input-error-global-path").to_owned(),
    }
}

fn text_value(spec: &Input, text: &str) -> Result<ResolvedInput, String> {
    if spec.required && text.trim().is_empty() {
        return Err(t!("settings-plugin-input-error-required").to_owned());
    }
    if let Some(violation) = spec.constraints.check_text(text) {
        return Err(violation_message(
            violation,
            &spec.constraints.pattern_message,
        ));
    }
    Ok(ResolvedInput {
        json: Json::String(text.to_owned()),
        substituted: text.to_owned(),
        folder: None,
    })
}

/// 校验字段当前的取值。全局设置的路径只检查形式，不检查是否存在。
pub(in crate::app) fn validate_field_value(
    field: &PluginInputField,
    base_dir: Option<&Path>,
) -> Result<ResolvedInput, String> {
    // 留空的机密设置表示保持已保存的值，不按约束校验。
    if field.kind == PluginFieldKind::Setting && field.spec.is_secret() {
        if field.text.text().is_empty() {
            return Ok(ResolvedInput {
                json: Json::String(String::new()),
                substituted: String::new(),
                folder: None,
            });
        }
    } else if field.kind == PluginFieldKind::Setting && field.spec.is_path() {
        let trimmed = field.text.text().trim();
        if let Some(violation) = plugin::check_global_path(trimmed) {
            return Err(violation_message(violation, ""));
        }
        if !trimmed.is_empty() && !field.spec.matches_extension(trimmed) {
            return Err(t!(
                "settings-plugin-input-error-extension",
                extensions = field.spec.extensions.join(", ")
            ));
        }
        return Ok(ResolvedInput {
            json: Json::String(trimmed.to_owned()),
            substituted: trimmed.to_owned(),
            folder: None,
        });
    }
    validate_raw(
        &field.spec,
        field.text.text(),
        field.checked,
        &field.choice,
        &field.picked,
        base_dir,
    )
}

/// 校验字段并记下结果与错误文字。
pub(in crate::app::plugins) fn validate_field(
    field: &mut PluginInputField,
    base_dir: Option<&Path>,
) {
    record(field, |field| validate_field_value(field, base_dir));
}

/// 输入过程中校验字段。远程目录下的路径输入只检查形式与扩展名，是否存在留到提交时检查。
pub(in crate::app::plugins) fn validate_typed_field(
    field: &mut PluginInputField,
    base_dir: Option<&Path>,
) {
    let remote = base_dir.is_some_and(winc_backend::is_remote);
    record(field, |field| {
        if remote && field.kind == PluginFieldKind::Input && field.spec.is_path() {
            path_value(&field.spec, field.text.text(), base_dir, false)
        } else {
            validate_field_value(field, base_dir)
        }
    });
}

fn record(
    field: &mut PluginInputField,
    check: impl FnOnce(&PluginInputField) -> Result<ResolvedInput, String>,
) {
    let result = match field.kind {
        PluginFieldKind::Button { .. } => Ok(()),
        _ => check(field).map(drop),
    };
    field.valid = result.is_ok();
    field.error = result.err();
}

/// 校验单个字段的取值，返回保存值与替换值，失败时返回本地化错误信息。`text`、`checked`、
/// `choice` 与 `picked` 分别是输入框、勾选框、单选与多选的取值，只读取与字段类型对应的一项。
pub(in crate::app) fn validate_raw(
    spec: &Input,
    text: &str,
    checked: bool,
    choice: &str,
    picked: &[String],
    base_dir: Option<&Path>,
) -> Result<ResolvedInput, String> {
    match spec.kind {
        InputType::Text | InputType::Secret => text_value(spec, text),
        InputType::Number => {
            let number = text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| t!("settings-plugin-input-error-number").to_owned())?;
            if let Some(violation) = spec.constraints.check_number(number) {
                return Err(violation_message(violation, ""));
            }
            Ok(ResolvedInput {
                json: Json::Number(number),
                substituted: number.to_string(),
                folder: None,
            })
        }
        InputType::Boolean => Ok(ResolvedInput {
            json: Json::Bool(checked),
            substituted: if checked { "true" } else { "false" }.to_owned(),
            folder: None,
        }),
        InputType::Choice => {
            if !spec.offers(choice) {
                return Err(t!("settings-plugin-input-error-choice").to_owned());
            }
            Ok(ResolvedInput {
                json: Json::String(choice.to_owned()),
                substituted: choice.to_owned(),
                folder: None,
            })
        }
        InputType::Flags => {
            if picked.iter().any(|item| !spec.options.contains(item)) {
                return Err(t!("settings-plugin-input-error-choice").to_owned());
            }
            let json = flags_json(spec, picked);
            Ok(ResolvedInput {
                substituted: json.compact(),
                json,
                folder: None,
            })
        }
        InputType::File | InputType::Folder | InputType::SaveFile => {
            path_value(spec, text, base_dir, true)
        }
    }
}

/// 返回多选勾选了 `picked` 中各项时的值：按 `options` 的顺序排列的字符串数组。
pub(in crate::app::plugins) fn flags_json(spec: &Input, picked: &[String]) -> Json {
    let chosen = spec.options.iter().filter(|option| picked.contains(option));
    Json::Array(chosen.cloned().map(Json::String).collect())
}

/// 校验路径输入。`exists` 为假时不访问文件系统，只检查形式与扩展名。
pub(super) fn path_value(
    spec: &Input,
    text: &str,
    base_dir: Option<&Path>,
    exists: bool,
) -> Result<ResolvedInput, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        if spec.required {
            return Err(t!("settings-plugin-input-error-required").to_owned());
        }
        return Ok(ResolvedInput {
            json: Json::String(String::new()),
            substituted: String::new(),
            folder: None,
        });
    }
    let Some((fs_path, native)) = paths::resolve_input_path(trimmed, base_dir) else {
        return Err(t!("settings-plugin-input-error-path").to_owned());
    };
    let extension_error = || {
        t!(
            "settings-plugin-input-error-extension",
            extensions = spec.extensions.join(", ")
        )
    };
    let mut folder = None;
    match spec.kind {
        InputType::File => {
            if !spec.matches_extension(trimmed) {
                return Err(extension_error());
            }
            if exists && !fs::is_file(&fs_path) {
                return Err(t!("settings-plugin-input-error-file-missing").to_owned());
            }
        }
        InputType::Folder => {
            if exists && !fs::is_dir(&fs_path) {
                return Err(t!("settings-plugin-input-error-folder-missing").to_owned());
            }
            folder = Some(fs_path);
        }
        _ => {
            if trimmed.ends_with(['/', '\\']) || (exists && fs::is_dir(&fs_path)) {
                return Err(t!("settings-plugin-input-error-save-folder").to_owned());
            }
            if !spec.matches_extension(trimmed) {
                return Err(extension_error());
            }
        }
    }
    Ok(ResolvedInput {
        json: Json::String(trimmed.to_owned()),
        substituted: native,
        folder,
    })
}

/// 校验来自状态文件的单个 JSON 值。
pub(in crate::app) fn validate_json_input(
    spec: &Input,
    value: &Json,
    base_dir: Option<&Path>,
) -> Result<ResolvedInput, String> {
    if !spec.accepts_type(value) {
        return Err(t!("settings-plugin-invalid-value").to_owned());
    }
    match spec.kind {
        InputType::Boolean => validate_raw(
            spec,
            "",
            value.as_bool().unwrap_or(false),
            "",
            &[],
            base_dir,
        ),
        InputType::Choice => {
            validate_raw(spec, "", false, value.as_str().unwrap_or(""), &[], base_dir)
        }
        // 记住的值中已不是选项的项略去，其余勾选的项照常使用。
        InputType::Flags => {
            let picked = spec.arguments(value).unwrap_or_default();
            validate_raw(spec, "", false, "", &picked, base_dir)
        }
        InputType::Number => {
            let text = value
                .as_number()
                .map_or_else(String::new, |n| n.to_string());
            validate_raw(spec, &text, false, "", &[], base_dir)
        }
        _ => validate_raw(spec, value.as_str().unwrap_or(""), false, "", &[], base_dir),
    }
}
