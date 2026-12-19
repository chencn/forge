//! 语言服务器的命令行、参数边界和单条命令的环境变量。

use crate::{Json, problem::Problems, run, split_tool_command};

/// 参数按工具命令的引号规则编码，设置页与各主机使用同一条命令行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCommand {
    /// 供工具解析器读取的命令行。
    pub line: String,
    /// 仅应用于此进程的环境变量。
    pub env: Vec<(String, String)>,
    form: Form,
}

/// 原有写法：字符串命令行或对象；对象的空参数列表只在原文写过时保留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    String,
    Object { explicit_args: bool },
}

impl From<String> for LspCommand {
    fn from(line: String) -> Self {
        Self {
            line,
            env: Vec::new(),
            form: Form::String,
        }
    }
}

impl LspCommand {
    /// 对象中的 `command` 是程序，省略 `args` 与空数组含义相同。
    pub(crate) fn parse(item: &Json, problems: &mut Problems) -> Option<Self> {
        if let Some(line) = item.as_str() {
            let line = line.trim();
            return (!line.is_empty()).then(|| Self::from(line.to_owned()));
        }
        let (command, args, env) = run::command_fields(item, run::SERVER_FIELDS, problems)?;
        Some(Self {
            line: literal_line(&command, &args),
            env,
            form: Form::Object {
                explicit_args: item.get("args").is_some(),
            },
        })
    }

    /// 比较命令及其写法，忽略可独立修改的环境变量。
    pub(crate) fn same_command(&self, other: &Self) -> bool {
        self.line == other.line && self.form == other.form
    }

    /// 沿用原有写法和环境变量，新增的命令写成字符串。
    pub fn edited(previous: Option<&Self>, line: String) -> Self {
        let Some(mut command) = previous.cloned() else {
            return line.into();
        };
        command.line = if matches!(command.form, Form::Object { .. })
            && let Ok(words) = split_tool_command(&line, None)
            && let Some((program, args)) = words.split_first()
        {
            literal_line(program, args)
        } else {
            line
        };
        command
    }

    /// 按原有写法生成命令的配置值。
    pub(crate) fn json(&self) -> Json {
        if self.form == Form::String && self.env.is_empty() {
            return Json::String(self.line.clone());
        }
        let mut fields = std::collections::BTreeMap::new();
        let mut command = self.line.clone();
        if let Ok(words) = split_tool_command(&self.line, None)
            && let Some((name, args)) = words.split_first()
        {
            command = name.clone();
            if !args.is_empty()
                || matches!(
                    self.form,
                    Form::Object {
                        explicit_args: true
                    }
                )
            {
                fields.insert(
                    "args".into(),
                    Json::Array(args.iter().cloned().map(Json::String).collect()),
                );
            }
        }
        fields.insert("command".into(), Json::String(command));
        if !self.env.is_empty() {
            fields.insert(
                "env".into(),
                Json::object(
                    self.env
                        .iter()
                        .map(|(k, v)| (k.as_str(), Json::String(v.clone()))),
                ),
            );
        }
        Json::Object(fields)
    }
}

/// 程序名开头的 `~/` 按主机展开，参数保留空串、引号和字面量 `~/`。
pub(crate) fn literal_line(command: &str, args: &[String]) -> String {
    let word = |s: &str| {
        if s.is_empty()
            || s.starts_with("~/")
            || s.contains(['\'', '"'])
            || s.contains(char::is_whitespace)
        {
            format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            s.to_owned()
        }
    };
    let program = match command.strip_prefix("~/") {
        Some(rest) => format!("~/{}", word(rest)),
        None => word(command),
    };
    std::iter::once(program)
        .chain(args.iter().map(|s| word(s)))
        .collect::<Vec<_>>()
        .join(" ")
}
