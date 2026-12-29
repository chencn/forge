//! 在写入线程编码交互查询与工作区编辑的应答。

use super::*;
use crate::{InteractiveRequest, Range, ServerRequestId};

/// 将交互查询写入请求缓冲区。
pub(super) fn encode(out: &mut String, id: RequestId, uri: &str, request: &InteractiveRequest) {
    use InteractiveRequest as Q;

    let method = match request {
        Q::Format(options) if options.range.is_some() => "textDocument/rangeFormatting",
        Q::Format(_) => "textDocument/formatting",
        Q::Symbols => "textDocument/documentSymbol",
        Q::Folding => "textDocument/foldingRange",
        Q::PrepareRename(_) => "textDocument/prepareRename",
        Q::Highlights(_) => "textDocument/documentHighlight",
        Q::LinkedEditing(_) => "textDocument/linkedEditingRange",
        Q::Rename { .. } => "textDocument/rename",
        Q::Actions { .. } => "textDocument/codeAction",
        Q::Signature(_) => "textDocument/signatureHelp",
        Q::SemanticFull(Some(_)) => "textDocument/semanticTokens/full/delta",
        Q::SemanticFull(None) => "textDocument/semanticTokens/full",
        Q::SemanticRange(_) => "textDocument/semanticTokens/range",
        Q::InlayHints(_) => "textDocument/inlayHint",
        Q::Diagnostics(_) => "textDocument/diagnostic",
        Q::PrepareTypeHierarchy(_) => "textDocument/prepareTypeHierarchy",
        Q::TypeHierarchySupertypes(item) => {
            let _ = write!(
                out,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"typeHierarchy/supertypes","params":{{"item":{}}}}}"#,
                item.original
            );
            return;
        }
        Q::WorkspaceSymbols(query) => {
            let _ = write!(
                out,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"workspace/symbol","params":{{"query":"#
            );
            json::string(out, query);
            out.push_str("}}");
            return;
        }
        Q::ResolveWorkspaceSymbol(symbol) => {
            if let Some(original) = &symbol.original {
                let _ = write!(
                    out,
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"workspaceSymbol/resolve","params":{original}}}"#
                );
            }
            return;
        }
        Q::SwitchSourceHeader => {
            let _ = write!(
                out,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"textDocument/switchSourceHeader","params":{{"uri":"#
            );
            json::string(out, uri);
            out.push_str("}}");
            return;
        }
        Q::ResolveInlay(hint) => {
            if let Some(original) = &hint.original {
                let _ = write!(
                    out,
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"inlayHint/resolve","params":{original}}}"#
                );
            }
            return;
        }
        Q::ResolveAction(action) => {
            if let Some(original) = &action.original {
                let _ = write!(
                    out,
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"codeAction/resolve","params":{original}}}"#
                );
            }
            return;
        }
        Q::Tsserver(call) => {
            // 异步、低优先级执行：Vue 的查询不推迟编辑引起的请求。
            let _ = write!(
                out,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"workspace/executeCommand","params":"#
            );
            out.push_str(r#"{"command":"typescript.tsserverRequest","arguments":["#);
            json::string(out, &call.command);
            let _ = write!(
                out,
                r#",{},{{"isAsync":true,"lowPriority":true}}]}}}}"#,
                call.args
            );
            return;
        }
        Q::Execute(command) => {
            let _ = write!(
                out,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"workspace/executeCommand","params":{{"command":"#
            );
            json::string(out, &command.name);
            if let Some(arguments) = &command.arguments {
                let _ = write!(out, r#","arguments":{arguments}"#);
            }
            out.push_str("}}");
            return;
        }
    };
    document(out, method, uri, Some(id));
    match request {
        Q::Format(options) => {
            let _ = write!(
                out,
                r#","options":{{"tabSize":{},"insertSpaces":{}}}"#,
                options.tab_size, options.insert_spaces
            );
            if let Some(span) = options.range {
                out.push_str(r#","range":"#);
                range(out, span);
            }
        }
        Q::PrepareRename(pos)
        | Q::Highlights(pos)
        | Q::LinkedEditing(pos)
        | Q::PrepareTypeHierarchy(pos) => named_position(out, *pos),
        Q::Rename {
            position: pos,
            name,
        } => {
            named_position(out, *pos);
            out.push_str(r#","newName":"#);
            json::string(out, name);
        }
        Q::Actions {
            range: span,
            diagnostics,
            only,
            automatic,
        } => {
            out.push_str(r#","range":"#);
            range(out, *span);
            out.push_str(r#","context":{"diagnostics":["#);
            for (i, item) in diagnostics.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push_str(r#"{"range":"#);
                range(out, item.range);
                out.push_str(r#","message":"#);
                json::string(out, &item.message);
                if let Some(source) = &item.source {
                    out.push_str(r#","source":"#);
                    json::string(out, source);
                }
                if let Some(code) = &item.code {
                    out.push_str(r#","code":"#);
                    match code {
                        crate::DiagnosticCode::Number(number) => {
                            let _ = write!(out, "{number}");
                        }
                        crate::DiagnosticCode::String(text) => json::string(out, text),
                    }
                }
                if let Some(severity) = item.severity {
                    use crate::Severity::*;
                    let number = match severity {
                        Error => 1,
                        Warning => 2,
                        Information => 3,
                        Hint => 4,
                    };
                    let _ = write!(out, r#","severity":{number}"#);
                }
                let tags = [(item.tags.unnecessary, 1), (item.tags.deprecated, 2)];
                if tags.iter().any(|&(set, _)| set) {
                    out.push_str(r#","tags":["#);
                    let mut first = true;
                    for (_, value) in tags.iter().filter(|&&(set, _)| set) {
                        if !std::mem::take(&mut first) {
                            out.push(',');
                        }
                        let _ = write!(out, "{value}");
                    }
                    out.push(']');
                }
                if let Some(data) = &item.data {
                    out.push_str(r#","data":"#);
                    out.push_str(data);
                }
                out.push('}');
            }
            out.push(']');
            if let Some(kind) = only {
                out.push_str(r#","only":["#);
                json::string(out, kind);
                out.push(']');
            }
            let trigger = if *automatic { 2 } else { 1 };
            let _ = write!(out, r#","triggerKind":{trigger}}}"#);
        }
        Q::Signature(query) => {
            named_position(out, query.position);
            let kind = if query.trigger.is_some() {
                2
            } else if query.retrigger {
                3
            } else {
                1
            };
            let _ = write!(
                out,
                r#","context":{{"triggerKind":{kind},"isRetrigger":{}"#,
                query.retrigger
            );
            if let Some(trigger) = query.trigger {
                out.push_str(r#","triggerCharacter":"#);
                json::string(out, trigger.encode_utf8(&mut [0; 4]));
            }
            out.push('}');
        }
        Q::SemanticFull(Some(previous)) => {
            out.push_str(r#","previousResultId":"#);
            json::string(out, previous);
        }
        Q::Diagnostics(query) => {
            if let Some(identifier) = &query.identifier {
                out.push_str(r#","identifier":"#);
                json::string(out, identifier);
            }
            if let Some(previous) = &query.previous {
                out.push_str(r#","previousResultId":"#);
                json::string(out, previous);
            }
        }
        Q::SemanticRange(span) | Q::InlayHints(span) => {
            out.push_str(r#","range":"#);
            range(out, *span);
        }
        _ => {}
    }
    out.push_str("}}");
}

/// 写入请求位置字段。
fn named_position(out: &mut String, pos: Position) {
    out.push_str(r#","position":"#);
    position(out, pos);
}

/// 写入协议半开范围。
fn range(out: &mut String, range: Range) {
    out.push_str(r#"{"start":"#);
    position(out, range.start);
    out.push_str(r#","end":"#);
    position(out, range.end);
    out.push('}');
}

/// 写入工作区编辑的处理结果。
pub(super) fn edit_reply(out: &mut String, id: ServerRequestId, result: Result<(), String>) {
    let applied = result.is_ok();
    let _ = write!(
        out,
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"applied":{applied}"#,
        id.0
    );
    if let Err(reason) = result {
        out.push_str(r#","failureReason":"#);
        json::string(out, &reason);
    }
    out.push_str("}}");
}

#[cfg(test)]
mod tests;
