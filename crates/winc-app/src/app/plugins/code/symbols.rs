//! 插件读取 Winc 识别的符号：`winc/getSymbols`。
//!
//! 结果与侧栏大纲相同：文档有当前版本的语言服务器符号时用它们，否则逐行识别。识别和编码都在
//! 写入线程上进行。

use winc_editor::DocumentId;
use winc_editor::shell::PLUGIN_TEXT_LIMIT;
use winc_editor::symbols::{self, Symbol, SymbolKind};

use super::editor::Failure;
use super::language::{LanguageRequest, MAX_RESULT};
use super::messages::{self, MAX_INTEGER, Reason, Request, integer};
use super::workspace::Receipt;
use super::*;

/// 请求的方法名。
const METHOD: &str = "winc/getSymbols";
/// 一个符号除名字以外的字段编码后的字节数上限。
const SYMBOL_BYTES: usize = 160;

/// 读取 `winc/getSymbols` 的参数。
pub(super) fn get_symbols(params: &Json) -> Result<Request, Reason> {
    let read = |field| {
        integer(params.get(field), 0.0, MAX_INTEGER).ok_or(Reason::BadParams {
            method: METHOD,
            field,
        })
    };
    Ok(Request::Language(LanguageRequest::Symbols {
        document: read("document")?,
        revision: read("revision")?,
    }))
}

/// 协议中符号种类的名称。
fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Method => "method",
        SymbolKind::Type => "type",
        SymbolKind::Module => "module",
        SymbolKind::Variable => "variable",
        SymbolKind::Heading => "heading",
        SymbolKind::Section => "section",
    }
}

/// 按文件中的顺序编码 `symbols`，总大小到达 `limit` 字节时停下。返回编码的符号，以及是否有
/// 符号没有列出。
fn encode(symbols: Vec<Symbol>, limit: usize) -> (Json, bool) {
    let total = symbols.len();
    let mut size = 0;
    let number = |n: usize| Json::Number(n as f64);
    let list: Vec<_> = (symbols.into_iter())
        .take_while(|symbol| {
            let text = symbol.name.len() + symbol.container.as_ref().map_or(0, String::len);
            size += SYMBOL_BYTES + text;
            size <= limit
        })
        .map(|symbol| {
            Json::object([
                ("name", Json::String(symbol.name)),
                ("kind", Json::String(kind_name(symbol.kind).to_owned())),
                ("line", number(symbol.line + 1)),
                ("column", number(symbol.col + 1)),
                ("depth", number(symbol.depth)),
                (
                    "container",
                    symbol.container.map_or(Json::Null, Json::String),
                ),
            ])
        })
        .collect();
    let truncated = list.len() < total;
    (Json::Array(list), truncated)
}

impl App {
    /// 以文档 `document` 的符号应答插件 `plugin` 的请求 `id`。`revision` 须为文档的当前版本。
    pub(super) fn code_symbols(
        &mut self,
        plugin: &str,
        id: &Json,
        (document, revision): (DocumentId, u64),
        receipt: &Receipt,
    ) -> Result<(), Failure> {
        let doc = (self.editor.document(document))
            .filter(|doc| doc.revision == revision && !doc.in_provisional())
            .ok_or(Failure::Changed)?;
        let rope = (doc.text().rope())
            .filter(|rope| rope.len_bytes() <= PLUGIN_TEXT_LIMIT)
            .cloned()
            .ok_or(Failure::TooLarge)?;
        let language = doc.highlighter.language();
        let served = self.lsp_symbols(doc).map(<[Symbol]>::to_vec);
        let read = rope.len_bytes();
        let bytes = read.max(MAX_RESULT) + id.as_str().map_or(0, str::len) + 1024;
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return Err(Failure::Changed);
        };
        if !process.can_defer(bytes) {
            let failure = (host::BUSY, t!("plugin-log-code-reply-full").to_owned());
            let receipt = Some(receipt.clone());
            self.code_session_answer(plugin, id.clone(), METHOD, Err(failure), receipt);
            return Ok(());
        }
        let (id, receipt) = (id.clone(), receipt.clone());
        process.send_with(bytes, Instant::now(), move || {
            let (source, found) = match served {
                Some(found) => ("languageServer", found),
                None => ("text", symbols::symbols(&rope, language)),
            };
            let (list, truncated) = encode(found, MAX_RESULT);
            let result = Json::object([
                ("source", Json::String(source.to_owned())),
                ("symbols", list),
                ("truncated", Json::Bool(truncated)),
            ]);
            let body = messages::response(id.clone(), result);
            host::session_response(&receipt, id, METHOD, body)
        });
        self.code_read(plugin, read);
        Ok(())
    }
}
