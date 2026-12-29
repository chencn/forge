//! 运行模式对话框底部预览的命令行。

use winc_config::plugin::{
    ContextVariable, InputType, Reference, references, shell_words, whole_reference, written,
};
use winc_i18n::t;

use super::validate::path_value;
use super::{PluginInputDialog, PluginInputField, PluginInputMode, validate_raw};
use crate::app::plugins::contributions::command_references;
use crate::app::plugins::program_platform;
use crate::app::plugins::secrets::DOTS;
use crate::app::plugins::{PluginCommand, ResolvedInput};
use crate::app::terminal::run::PluginCommandContext;

/// 参数为空或含有空白、引号时加上双引号，使预览中的参数边界清楚。
///
/// 加上双引号时，内部的双引号前加反斜杠，紧挨双引号和结尾的反斜杠加倍，其余反斜杠不变。
fn quoted(argument: String) -> String {
    let plain = !argument.is_empty()
        && !(argument.chars()).any(|c| c.is_whitespace() || c == '"' || c == '\'');
    if plain {
        return argument;
    }
    let mut output = String::with_capacity(argument.len() + 2);
    output.push('"');
    let mut slashes = 0;
    for c in argument.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        let count = if c == '"' { slashes * 2 + 1 } else { slashes };
        output.extend(std::iter::repeat_n('\\', count));
        output.push(c);
        slashes = 0;
    }
    output.extend(std::iter::repeat_n('\\', slashes * 2));
    output.push('"');
    output
}

impl PluginCommand {
    /// 取得命令引用的当前文件与项目变量的值，供输入对话框的预览代入。选中的文字与多个文件的
    /// 变量可能很长或含有换行，不代入。
    pub(super) fn preview_values(
        &self,
        context: &PluginCommandContext<'_>,
    ) -> Vec<(ContextVariable, String)> {
        let mut values = Vec::new();
        for reference in command_references(&self.command) {
            let Reference::Context(variable) = reference else {
                continue;
            };
            let long = matches!(
                variable,
                ContextVariable::SelectionText
                    | ContextVariable::FilesPaths
                    | ContextVariable::FilesNames
            );
            if long || values.iter().any(|(seen, _)| *seen == variable) {
                continue;
            }
            if let Some(value) = context.value(variable) {
                values.push((variable, value));
            }
        }
        values
    }
}

impl PluginInputDialog {
    /// 返回字段 `key` 及按其当前值校验的结果。预览随每次绘制生成，路径只检查形式，不访问文件系统。
    fn current(&self, key: &str) -> Option<(&PluginInputField, Result<ResolvedInput, String>)> {
        let field = self.fields.iter().find(|field| field.spec.key == key)?;
        let (text, checked) = (field.text.text(), field.checked);
        let base = self.base_dir.as_deref();
        let resolved = if field.spec.is_path() {
            path_value(&field.spec, text, base, false)
        } else {
            validate_raw(
                &field.spec,
                text,
                checked,
                &field.choice,
                &field.picked,
                base,
            )
        };
        Some((field, resolved))
    }

    /// 返回预览中引用 `reference` 代入的文字，不代入时为 `None`。
    ///
    /// 运行时输入按各字段当前的值代入，路径字段和值无效的字段代入输入框中的文字。秘密输入与
    /// 秘密设置显示为圆点，插件目录代入它的路径，文件与项目变量代入打开对话框时取得的值，
    /// 取不到的变量保持原文。写了 `discover.auto` 的单选为空时代入基准目录所在主机的系统上的
    /// `auto`。
    fn value(&self, command: &PluginCommand, reference: Reference<'_>) -> Option<String> {
        if let Some(auto) = self.auto(command, reference) {
            return Some(auto);
        }
        match reference {
            Reference::Setting(key) if command.secret_settings.contains(key) => {
                Some(DOTS.to_owned())
            }
            Reference::Setting(key) => command.values.get(key).cloned(),
            Reference::Input(key) => {
                let (field, resolved) = self.current(key)?;
                let text = field.text.text();
                match field.spec.kind {
                    InputType::Secret if text.is_empty() => return Some(String::new()),
                    InputType::Secret => return Some(DOTS.to_owned()),
                    InputType::File | InputType::Folder | InputType::SaveFile => {
                        return Some(text.to_owned());
                    }
                    _ => {}
                }
                Some(resolved.map_or_else(|_| text.to_owned(), |item| item.substituted))
            }
            Reference::Context(ContextVariable::PluginDir) => {
                (command.plugin_dir.as_deref()).map(|dir| dir.display().to_string())
            }
            Reference::Context(variable) => {
                let PluginInputMode::Run { context, .. } = &self.mode else {
                    return None;
                };
                (context.iter())
                    .find(|(seen, _)| *seen == variable)
                    .map(|(_, value)| value.clone())
            }
            Reference::Nearest(_) | Reference::Unknown(_) => None,
        }
    }

    /// 返回引用 `reference` 为空、写了 `discover.auto` 时代入的基准目录所在主机的系统上的
    /// `auto`，否则为 `None`。
    fn auto(&self, command: &PluginCommand, reference: Reference<'_>) -> Option<String> {
        let platform = program_platform(self.base_dir.as_deref());
        match reference {
            Reference::Input(key) => {
                let (field, resolved) = self.current(key)?;
                let empty = resolved.ok()?.json.as_str().is_some_and(str::is_empty);
                let discover = field.spec.discover.as_ref().filter(|_| empty)?;
                discover.auto_on(platform).map(str::to_owned)
            }
            _ => (command.auto(reference, &Default::default(), platform)).map(str::to_owned),
        }
    }

    /// 返回作为整个参数引用 `reference` 时展开成的各个参数，不展开或代入 `auto` 时为 `None`。
    fn items(&self, command: &PluginCommand, reference: Reference<'_>) -> Option<Vec<String>> {
        if self.auto(command, reference).is_some() {
            return None;
        }
        match reference {
            Reference::Setting(key) => command.setting_arguments.get(key).cloned(),
            Reference::Input(key) => {
                let (field, resolved) = self.current(key)?;
                field.spec.arguments(&resolved.ok()?.json)
            }
            _ => None,
        }
    }

    /// 把 `text` 中的引用按 [`Self::value`] 代入，不代入的保持原文。
    fn render(&self, command: &PluginCommand, text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        for (before, reference) in references(text) {
            output.push_str(before);
            if let Some(reference) = reference {
                let value = self.value(command, reference);
                output.push_str(&value.unwrap_or_else(|| written(reference)));
            }
        }
        output
    }

    /// 返回运行模式下将要运行的命令行，其他模式为 `None`。
    ///
    /// 引用按 [`Self::value`] 代入。参数以及直接启动的程序为空或含有空白、引号时加上双引号。经
    /// shell 运行的命令中代入的每个值按同样的规则加引号。单独构成 `args` 中一项或 shell 命令行中
    /// 一个词的布尔开关与多选展开为各个参数，每个参数按同样的规则加引号，选中空选项的单选去掉
    /// 这一项或这个词。
    pub(crate) fn command_preview(&self) -> Option<String> {
        let PluginInputMode::Run { command, .. } = &self.mode else {
            return None;
        };
        let run = &command.command.run;
        let mut line = if command.command.shell {
            let mut line = String::with_capacity(run.command.len());
            let mut words = shell_words(&run.command).into_iter();
            for (before, reference) in references(&run.command) {
                line.push_str(before);
                let Some(reference) = reference else {
                    continue;
                };
                let word = words.next().unwrap_or(false);
                match self.items(command, reference).filter(|_| word) {
                    // 展开为空的词连同它前面的一个空白一起去掉。
                    Some(values) if values.is_empty() => {
                        if line.ends_with(char::is_whitespace) {
                            line.pop();
                        }
                    }
                    Some(values) => {
                        let values: Vec<String> = values.into_iter().map(quoted).collect();
                        line.push_str(&values.join(" "));
                    }
                    None => match self.value(command, reference) {
                        Some(value) => line.push_str(&quoted(value)),
                        None => line.push_str(&written(reference)),
                    },
                }
            }
            line.trim_start().to_owned()
        } else {
            // 直接启动的程序是一个词，路径中的空白与参数之间的空白要能分清。
            quoted(self.render(command, &run.command))
        };
        for argument in &run.args {
            let whole = whole_reference(argument);
            if let Some(values) = whole.and_then(|reference| self.items(command, reference)) {
                for value in values {
                    line.push(' ');
                    line.push_str(&quoted(value));
                }
                continue;
            }
            line.push(' ');
            line.push_str(&quoted(self.render(command, argument)));
        }
        Some(line)
    }

    /// 返回底部预览的行数：运行模式下为命令行一行，有运行环境时另加一行，其他模式为 0。
    pub(crate) fn preview_lines(&self) -> usize {
        match &self.mode {
            PluginInputMode::Run { .. } => 1 + usize::from(self.context_preview().is_some()),
            _ => 0,
        }
    }

    /// 返回运行模式下命令行之外的运行环境：命令写了 `cwd` 时的工作目录，以及 `env` 中的各个
    /// 环境变量，值按 [`Self::value`] 代入。都没有写或不是运行模式时为 `None`。
    pub(crate) fn context_preview(&self) -> Option<String> {
        let PluginInputMode::Run { command, .. } = &self.mode else {
            return None;
        };
        let run = &command.command.run;
        let mut parts = Vec::new();
        if let Some(cwd) = &run.cwd {
            let cwd = self.render(command, cwd);
            parts.push(t!("settings-plugin-input-preview-cwd", cwd = cwd));
        }
        let env: Vec<String> = (run.env.iter())
            .map(|(key, value)| format!("{key}={}", quoted(self.render(command, value))))
            .collect();
        if !env.is_empty() {
            parts.push(t!("settings-plugin-input-preview-env", env = env.join(" ")));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn quoted_arguments_escape_inner_quotes_and_the_backslashes_before_them() {
        assert_eq!(quoted("plain".into()), "plain");
        assert_eq!(quoted(r#"a"b"#.into()), r#""a\"b""#);
        assert_eq!(quoted(r#"a\"b c"#.into()), r#""a\\\"b c""#);
        assert_eq!(quoted(r"C:\My Tools\".into()), r#""C:\My Tools\\""#);
    }
}
