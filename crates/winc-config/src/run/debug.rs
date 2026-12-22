//! 运行配置文件中的调试配置：`debug` 列表的各项。

use std::collections::BTreeMap;

use winc_i18n::t;

use super::{required, text};
use crate::json::Json;
use crate::problem::Problems;

pub(crate) const DEBUG: &str = "debug";
/// 由 Winc 使用的字段和常用的启动参数，其余字段原样交给调试适配器。
pub(crate) const DEBUG_FIELDS: &[&str] = &[
    "name", "type", "request", "build", "adapter", "program", "args", "cwd", "env",
];

/// 一个调试配置。
#[derive(Debug, Clone, PartialEq)]
pub struct DebugConfig {
    /// 名字，在同一个文件中唯一。
    pub name: String,
    /// 调试适配器的名字，例如 `python`。
    pub adapter: String,
    /// 附加到运行中的程序，而不是启动程序。
    pub attach: bool,
    /// 开始调试之前在终端中执行的命令行。
    pub build: Option<String>,
    /// 代替适配器自带命令的命令行。
    pub command: Option<String>,
    /// 交给适配器的启动参数。
    pub arguments: BTreeMap<String, Json>,
}

impl DebugConfig {
    /// 返回运行内容的原文：用户同意后记下，内容改变时重新询问。名字不在其中。
    pub fn approval(&self) -> String {
        let text = |text: &Option<String>| text.clone().map_or(Json::Null, Json::String);
        Json::Array(vec![
            Json::String(self.adapter.clone()),
            Json::Bool(self.attach),
            text(&self.build),
            text(&self.command),
            Json::Object(self.arguments.clone()),
        ])
        .compact()
    }
}

/// 读取 `debug` 列表中的一项，必需的字段无效时返回 `None`。
pub(super) fn debug_config(item: &Json, problems: &mut Problems<'_>) -> Option<DebugConfig> {
    let Some(object) = item.as_object() else {
        problems.push(t!("config-not-object", name = "debug[]"));
        return None;
    };
    let name = required(item, "name", problems);
    let adapter = required(item, "type", problems);
    let mut optional = |key: &str| match item.get(key) {
        Some(_) => required(item, key, problems).map(Some),
        None => Some(None),
    };
    let (build, command) = (optional("build"), optional("adapter"));
    let attach = match item.get("request").map(text) {
        None => false,
        Some(Some(request)) if request == "launch" => false,
        Some(Some(request)) if request == "attach" => true,
        Some(_) => {
            problems
                .key("request")
                .push(t!("config-debug-request", name = "request"));
            return None;
        }
    };
    let own = ["name", "type", "request", "build", "adapter"];
    let arguments = (object.iter())
        .filter(|(key, _)| !own.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Some(DebugConfig {
        name: name?,
        adapter: adapter?,
        attach,
        build: build?,
        command: command?,
        arguments,
    })
}
