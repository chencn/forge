//! 代码插件格式化文档：`winc/format` 请求的发出，以及应答的解读。
//!
//! 请求发出前先把文档的修改同步给插件，插件只收到它已持有版本的文档的请求。应答中的修改按
//! 请求时的全文换算，等待、时限和结果的应用见 `editor::format`。

use std::ops::Range;

use ropey::Rope;
use winc_core::Change;
use winc_editor::DocumentId;
use winc_editor::format::FormatError;
use winc_editor::shell::PLUGIN_TEXT_LIMIT;

use super::documents::Flush;
use super::editor::{offset, point};
use super::messages::{MAX_EDITS, MAX_TEXT, plain, position};
use super::*;

/// 请求的方法名。
const METHOD: &str = "winc/format";

/// 格式化期间保留的文件权限核对状态，避免丢弃尚未完成的异步检查。
#[derive(Default)]
pub(in crate::app) struct FormatCheck(Option<Box<scope::Check>>);

/// 发给插件的格式化请求。
pub(in crate::app) struct FormatAsk<'a> {
    /// 文档标识。
    pub(in crate::app) document: DocumentId,
    /// 请求所依据的文档版本。
    pub(in crate::app) revision: u64,
    /// 该版本的全文。
    pub(in crate::app) text: &'a Rope,
    /// 文档的语言标识。
    pub(in crate::app) language: &'a str,
    /// 只格式化的字符范围，格式化整个文档时为 `None`。
    pub(in crate::app) range: Option<Range<usize>>,
    /// 一级缩进的宽度。
    pub(in crate::app) tab_size: usize,
    /// 是否用空格缩进。
    pub(in crate::app) insert_spaces: bool,
}

/// 解读插件的应答正文 `body`，`text` 是请求时的全文，`ending` 是文档的行尾。返回从后向前排列的
/// 修改，无法使用时返回写入输出记录的原因。
fn parse_reply(body: &str, text: &Rope, ending: &str) -> Result<Vec<Change>, String> {
    let bad = || t!("plugin-log-code-format-bad-reply", count = MAX_EDITS);
    let message = Json::parse(body).ok_or_else(bad)?;
    if let Some(error) = message.get("error") {
        let reason = error.get("message").and_then(Json::as_str).unwrap_or("");
        return Err(plain(reason, MAX_TEXT, false));
    }
    let items = match message.get("result") {
        None | Some(Json::Null) => return Ok(Vec::new()),
        Some(result @ Json::Object(_)) => match result.get("edits") {
            None | Some(Json::Null) => return Ok(Vec::new()),
            Some(Json::Array(items)) if items.len() <= MAX_EDITS => items,
            Some(_) => return Err(bad()),
        },
        Some(_) => return Err(bad()),
    };
    let mut edits = Vec::with_capacity(items.len());
    let mut size = 0;
    for item in items {
        let at = |key| offset(text, position(item.get(key))?);
        let inserted = item.get("text").and_then(Json::as_str);
        let (Some(start), Some(end), Some(inserted)) = (at("start"), at("end"), inserted) else {
            return Err(bad());
        };
        let inserted = winc_editor::normalize_newlines(inserted, ending);
        size += inserted.len();
        if end < start || size > PLUGIN_TEXT_LIMIT {
            return Err(bad());
        }
        edits.push((start..end, inserted.into_owned()));
    }
    // 同一位置的插入保持应答中的先后。
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    if (edits.windows(2)).any(|pair| pair[1].0.start < pair[0].0.end) {
        return Err(bad());
    }
    let changes = (edits.into_iter().rev()).filter_map(|(range, inserted)| {
        let removed = text.slice(range.clone()).to_string();
        (removed != inserted).then_some(Change {
            start: range.start,
            removed,
            inserted,
        })
    });
    Ok(changes.collect())
}

impl App {
    /// 格式化语言为 `language` 的文档的代码插件：声明格式化这种语言的插件中，安装列表里的
    /// 第一个。
    pub(in crate::app) fn code_formatter(&self, language: &str) -> Option<&str> {
        let active = self.contributions()?;
        (active.code_formatters.iter())
            .find(|id| (active.code.get(*id)).is_some_and(|code| code.formats(language)))
            .map(String::as_str)
    }

    /// 插件 `plugin` 的文件权限是否允许读取文档 `id`。未命名文档须有文件权限，符号链接工作区
    /// 同时认可真实根目录。
    pub(in crate::app) fn code_format_reaches(&self, plugin: &str, id: DocumentId) -> bool {
        let Some(path) = self.editor.document(id).map(|doc| doc.path.as_deref()) else {
            return false;
        };
        let grants = (self.contributions())
            .and_then(|active| active.code.get(plugin))
            .map_or(&[][..], |code| &code.grants);
        match path {
            None => scope::untitled_permitted(grants),
            Some(path) => {
                let (root, real_root) = super::super::file_pages::editor_roots(&self.editor);
                match scope::root(grants, root) {
                    Ok(None) => true,
                    Ok(Some(_)) => scope::inside_roots(path, root, real_root),
                    Err(_) => false,
                }
            }
        }
    }

    /// 插件 `plugin` 的进程是否正在启动或在运行。
    pub(in crate::app) fn code_format_alive(&self, plugin: &str) -> bool {
        self.code_format_generation(plugin).is_some()
    }

    /// 插件 `plugin` 正在启动或运行中的进程启动序号。
    pub(in crate::app) fn code_format_generation(&self, plugin: &str) -> Option<u64> {
        let p = (self.plugins.as_ref())?.code.running.get(plugin)?;
        p.live().then_some(p.generation)
    }

    /// 向插件 `plugin` 发出格式化请求 `ask`，返回插件进程的启动序号和请求序号。权限被拒绝时
    /// 返回 `Err(())`；仍在启动、检查权限或排队同步时返回 `Ok(None)`。
    pub(in crate::app) fn code_format_ask(
        &mut self,
        plugin: &str,
        ask: &FormatAsk<'_>,
        check: &mut FormatCheck,
    ) -> Result<Option<(u64, u64)>, ()> {
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let Some(generation) = running.filter(|p| p.running()).map(|p| p.generation) else {
            return Ok(None);
        };
        match self.code_flush_document(plugin, ask.document, ask.revision, &mut check.0) {
            Flush::Ready => {}
            Flush::Pending => return Ok(None),
            Flush::Denied => return Err(()),
        }
        let options = Json::object([
            ("tabSize", Json::Number(ask.tab_size as f64)),
            ("insertSpaces", Json::Bool(ask.insert_spaces)),
        ]);
        let mut fields = vec![
            ("document", Json::Number(ask.document.0 as f64)),
            ("revision", Json::Number(ask.revision as f64)),
            ("language", Json::String(ask.language.to_owned())),
            ("options", options),
        ];
        if let Some(range) = &ask.range {
            let range = Json::object([
                ("start", point(ask.text, range.start)),
                ("end", point(ask.text, range.end)),
            ]);
            fields.push(("range", range));
        }
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return Ok(None);
        };
        process.tokens += 1;
        let token = process.tokens;
        let body = messages::request(Json::Number(token as f64), METHOD, Json::object(fields));
        Ok(process
            .send(body, Instant::now())
            .then_some((generation, token)))
    }

    /// 插件 `plugin` 以 `body` 应答了请求 `id`，正文过大时为 `None`。请求是等待中的格式化请求
    /// 时把解读的结果交给格式化并返回真。
    pub(super) fn code_format_reply(&mut self, plugin: &str, id: u64, body: Option<&str>) -> bool {
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let Some(call) = running.map(|process| (process.generation, id)) else {
            return false;
        };
        let Some((document, text)) = self.format_waiting(plugin, call) else {
            return false;
        };
        let ending = self
            .editor
            .document(document)
            .map_or("\n", |doc| doc.line_ending.as_str());
        let outcome = match body {
            Some(body) => parse_reply(body, &text, ending),
            None => Err(t!("plugin-log-code-format-bad-reply", count = MAX_EDITS)),
        };
        match outcome {
            Ok(changes) => {
                let tool = self.plugin_display_name(plugin);
                self.format_answered(document, move || {
                    Ok(crate::app::editor::format::formatted_from_changes(
                        changes, tool,
                    ))
                });
            }
            Err(reason) => {
                self.code_format_log(plugin, &reason);
                self.format_answered(document, || Err(FormatError::Failed(reason)));
            }
        }
        true
    }

    /// 在插件 `plugin` 的输出记录中写入格式化请求失败的原因 `reason`。
    pub(in crate::app) fn code_format_log(&mut self, plugin: &str, reason: &str) {
        let line = t!(
            "plugin-log-code-request-failed",
            method = METHOD,
            reason = reason
        );
        self.code_log(plugin, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_reply_preserves_crlf_and_sanitizes_errors() {
        let text = Rope::from_str("a\r\nb\r\n");
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"edits":[{"start":{"line":1,"column":1},"end":{"line":3,"column":1},"text":"a\nb\n"}]}}"#;
        let changes = parse_reply(reply, &text, "\r\n").unwrap();
        assert!(changes.is_empty());

        let changed = r#"{"jsonrpc":"2.0","id":1,"result":{"edits":[{"start":{"line":1,"column":1},"end":{"line":3,"column":1},"text":"x\ny\n"}]}}"#;
        let changes = parse_reply(changed, &text, "\r\n").unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].inserted, "x\r\ny\r\n");

        let err = parse_reply(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"bad\u0007\u202eerr"}}"#,
            &text,
            "\r\n",
        )
        .unwrap_err();
        assert!(!err.contains('\u{0007}') && !err.contains('\u{202e}'));
    }
}
