//! 用户配置、项目配置和运行配置共用的问题定位与显示。

use std::path::{Path, PathBuf};

use winc_i18n::t;

use crate::Json;
use crate::plugin::authoring::{Lines, locate, tree};
use crate::plugin::issue::{Spot, Step, display, suggestion};

/// 一处配置问题。行列从 1 开始，列按 Unicode 标量计算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
    /// 文件路径。
    pub path: PathBuf,
    /// 行号。
    pub line: usize,
    /// 起始列。
    pub column: usize,
    /// 同一行中的结束列，不含。
    pub end_column: usize,
    /// 从顶层开始的字段路径，数组序号从 1 开始。
    pub field: String,
    /// 问题说明。
    pub message: String,
    /// 可将此项移入设置的服务器名。
    pub move_server: Option<String>,
    /// 无效的 LSP 选项范围；项目热重读时应保留该范围内的上次有效值。
    pub lsp_options_error: Option<LspOptionsError>,
    /// 不是内置语言的语言 id：有插件提供这种语言时不算问题。
    pub language: Option<String>,
}

/// LSP 选项的结构或类型错误范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspOptionsError {
    /// 整个 LSP 节或其服务器表不是对象。
    Section,
    /// 一个服务器的条目或 `settings` 不是有效对象。
    Server(String),
    /// 一种语言的服务器选择无效。
    Selection(String),
}

impl std::fmt::Display for ConfigProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}:{}  {}  {}",
            self.path.display(),
            self.line,
            self.column,
            self.field,
            self.message
        )
    }
}

impl ConfigProblem {
    /// 按命令名称与按键序号定位快捷键解析器报告的问题。
    pub fn shortcuts(
        path: &Path,
        text: &str,
        errors: impl Iterator<Item = (String, Option<usize>, String)>,
    ) -> Vec<Self> {
        let mut pending = Pending::default();
        let mut problems = pending.root();
        for (command, index, message) in errors {
            let keyboard = &mut problems.key("keyboard");
            let shortcuts = &mut keyboard.key("shortcuts");
            let command = &mut shortcuts.key(&command);
            if let Some(index) = index {
                command.index(index).with_value(message)
            } else {
                command.on_key(message)
            }
        }
        pending.finish(path, text)
    }

    pub(crate) fn file(path: &Path, message: String) -> Self {
        Self {
            path: path.into(),
            line: 1,
            column: 1,
            end_column: 1,
            field: "$".into(),
            move_server: None,
            lsp_options_error: None,
            language: None,
            message,
        }
    }
}

/// 尚未换算成行列的配置问题。
#[derive(Default)]
pub(crate) struct Pending(Vec<(Spot, String, bool, Related)>);

/// 问题涉及的对象，对应 [`ConfigProblem`] 中的同名字段。
#[derive(Default)]
struct Related {
    move_server: Option<String>,
    language: Option<String>,
}

enum Trail<'a> {
    Root,
    Key(&'a Trail<'a>, &'a str),
    Index(&'a Trail<'a>, usize),
}

impl Trail<'_> {
    fn collect(&self, steps: &mut Vec<Step>) {
        match self {
            Self::Root => {}
            Self::Key(parent, key) => {
                parent.collect(steps);
                steps.push(Step::Key((*key).to_owned()));
            }
            Self::Index(parent, index) => {
                parent.collect(steps);
                steps.push(Step::Index(*index));
            }
        }
    }
}

/// 当前配置项的问题记录器，仅在报告问题时复制字段路径。
pub(crate) struct Problems<'a> {
    path: Trail<'a>,
    pending: &'a mut Pending,
}

impl Problems<'_> {
    /// 进入指定字段，借用字段名。
    pub(crate) fn key<'a>(&'a mut self, key: &'a str) -> Problems<'a> {
        Problems {
            path: Trail::Key(&self.path, key),
            pending: self.pending,
        }
    }

    /// 进入从零开始编号的数组项。
    pub(crate) fn index(&mut self, index: usize) -> Problems<'_> {
        Problems {
            path: Trail::Index(&self.path, index),
            pending: self.pending,
        }
    }

    /// 在值处记录问题并附上简短的值预览。
    pub(crate) fn push(&mut self, message: String) {
        self.record(message, false, true, Related::default());
    }

    /// 在值处记录已包含实际值的说明。
    pub(crate) fn with_value(&mut self, message: String) {
        self.record(message, false, false, Related::default());
    }

    /// 在字段名处记录问题。
    pub(crate) fn on_key(&mut self, message: String) {
        self.record(message, true, false, Related::default());
    }

    /// 在字段名处记录可移入服务器设置的选项。
    pub(crate) fn misplaced(&mut self, message: String, server: &str) {
        let move_server = Some(server.to_owned());
        self.record(
            message,
            true,
            false,
            Related {
                move_server,
                ..Related::default()
            },
        );
    }

    /// 在字段名（`key` 为真）或值处记录无法识别的语言，`language` 为插件可能提供的语言 id。
    pub(crate) fn language(&mut self, message: String, key: bool, language: Option<String>) {
        self.record(
            message,
            key,
            false,
            Related {
                language,
                ..Related::default()
            },
        );
    }

    /// 为无法识别的字段查找相近的名称。
    pub(crate) fn unknown(
        &mut self,
        key: &str,
        allowed: impl IntoIterator<Item = &'static str>,
        fallback: String,
    ) {
        self.on_key(match suggestion(key, allowed) {
            Some(suggestion) => t!(
                "config-unknown-key-suggest",
                key = key,
                suggestion = suggestion
            ),
            None => fallback,
        });
    }

    fn record(&mut self, message: String, key: bool, preview: bool, related: Related) {
        let mut steps = Vec::new();
        self.path.collect(&mut steps);
        self.pending.0.push((
            Spot {
                steps,
                key,
                ..Spot::default()
            },
            message,
            preview,
            related,
        ));
    }
}

impl Pending {
    /// 从配置文件顶层开始记录问题。
    pub(crate) fn root(&mut self) -> Problems<'_> {
        Problems {
            path: Trail::Root,
            pending: self,
        }
    }

    /// 按位置排列问题并补齐文件名和行列。
    pub(crate) fn finish(self, path: &Path, text: &str) -> Vec<ConfigProblem> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let tree = tree::parse(text);
        let lines = Lines::new(text);
        let mut out = Vec::new();
        for (spot, mut message, preview, related) in self.0 {
            let span = locate(text, tree.as_ref(), &spot);
            let field = field_path(&spot.steps);
            if preview && let Some(raw) = text.get(span.clone()) {
                let value = preview_value(raw, &spot.steps);
                message = t!("config-found-value", message = message, value = value);
            }
            message = entry_message(tree.as_ref(), &spot.steps, message);
            let problem = lines.problem(span, true, message);
            out.push(ConfigProblem {
                path: path.into(),
                line: problem.start.line + 1,
                column: problem.start.column + 1,
                end_column: problem.end.column + 1,
                field,
                message: problem.message,
                move_server: related.move_server,
                language: related.language,
                lsp_options_error: if spot.key {
                    None
                } else {
                    lsp_options_error(&spot.steps)
                },
            });
        }
        out.sort_by_key(|p| (p.line, p.column));
        out
    }
}

fn entry_message(tree: Option<&tree::Node>, steps: &[Step], message: String) -> String {
    if let [Step::Key(section), Step::Index(i), ..] = steps
        && section == "configurations"
        && let Some(name) = tree
            .and_then(|root| root.get(section)?.items()?.get(*i)?.get("name")?.as_str())
            .filter(|s| !s.trim().is_empty())
    {
        return t!("config-run-entry", name = name, message = message);
    }
    message
}

fn field_path(steps: &[Step]) -> String {
    if steps.is_empty() {
        "$".into()
    } else {
        display(steps)
    }
}

fn lsp_options_error(steps: &[Step]) -> Option<LspOptionsError> {
    match steps {
        [Step::Key(section)] if section == "lsp" => Some(LspOptionsError::Section),
        [Step::Key(section), Step::Key(field), rest @ ..]
            if section == "lsp" && field == "select" =>
        {
            match rest {
                [] => Some(LspOptionsError::Section),
                [Step::Key(language)] => winc_syntax::find(language)
                    .map(|language| LspOptionsError::Selection(language.id.to_owned())),
                _ => None,
            }
        }
        [Step::Key(section), Step::Key(field), rest @ ..]
            if section == "lsp" && field == "servers" =>
        {
            match rest {
                [] => Some(LspOptionsError::Section),
                [Step::Key(server)] => Some(LspOptionsError::Server(server.clone())),
                [Step::Key(server), Step::Key(field)] if field == "settings" => {
                    Some(LspOptionsError::Server(server.clone()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn sensitive(step: &Step) -> bool {
    let Step::Key(name) = step else { return false };
    matches!(
        name.as_str(),
        "proxy" | "apiKey" | "headers" | "env" | "settings"
    )
}

fn preview_value(raw: &str, steps: &[Step]) -> String {
    if steps.iter().any(sensitive) {
        return t!("config-value-hidden").into();
    }
    match raw.as_bytes().first() {
        Some(b'{') => "{…}".into(),
        Some(b'[') => "[…]".into(),
        _ => {
            let mut chars = raw.chars();
            let mut value: String = chars.by_ref().take(48).collect();
            if chars.next().is_some() {
                value.push('…')
            }
            value
        }
    }
}

/// 语法错误定位到解析停止处，字段路径取自该处所在的对象或数组。
pub(crate) fn root(path: &Path, text: &str) -> Result<Json, Vec<ConfigProblem>> {
    match Json::parse_jsonc_detailed(text) {
        Ok((value @ Json::Object(_), _)) => Ok(value),
        Ok(_) => {
            let mut pending = Pending::default();
            let mut problems = pending.root();
            problems.push(t!("config-not-object", name = "$"));
            Err(pending.finish(path, text))
        }
        Err(error) => {
            let mut steps = Vec::new();
            let node = tree::parse(text);
            let mut current = node.as_ref();
            while let Some(value) = current.filter(|v| error.offset <= v.end) {
                current = if let Some(members) = value.members() {
                    let Some(member) = members.iter().rev().find(|m| m.key_start <= error.offset)
                    else {
                        break;
                    };
                    steps.push(Step::Key(member.key.clone()));
                    member.value.as_ref()
                } else if let Some(items) = value.items() {
                    let index = items.partition_point(|item| item.end < error.offset);
                    steps.push(Step::Index(index));
                    items.get(index)
                } else {
                    break;
                };
            }
            Err(vec![ConfigProblem {
                path: path.into(),
                line: error.line,
                move_server: None,
                lsp_options_error: None,
                language: None,
                column: error.column,
                end_column: error.column + 1,
                field: field_path(&steps),
                message: entry_message(
                    node.as_ref(),
                    &steps,
                    t!("config-json-error", error = error.kind.text()),
                ),
            }])
        }
    }
}
