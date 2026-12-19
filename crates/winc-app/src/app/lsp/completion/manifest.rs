//! 插件清单文档的结构补全在补全列表中的行。

use winc_config::plugin::authoring;

use super::*;

/// 属性名候选使用的协议候选类别（`CompletionItemKind.Property`）。
const PROPERTY_KIND: u32 = 10;

/// 取值候选使用的协议候选类别（`CompletionItemKind.EnumMember`）。
const VALUE_KIND: u32 = 20;

/// 按前缀 `query`（小写）筛选清单候选，跳过与服务器候选同名的项。
///
/// 返回列表中的行和对应的候选，行的下标从 `base` 起依次递增。
pub(super) fn rows(
    items: Vec<authoring::CompletionItem>,
    query: &str,
    base: usize,
    server: &[CompletionItem],
) -> (Vec<Hit>, Vec<authoring::CompletionItem>) {
    let kept: Vec<authoring::CompletionItem> = items
        .into_iter()
        .filter(|item| item.label.to_lowercase().starts_with(query))
        .filter(|item| {
            !server
                .iter()
                .any(|other| other.label.trim_matches('"') == item.label)
        })
        .take(MATCHES)
        .collect();
    let hits = kept
        .iter()
        .enumerate()
        .map(|(at, item)| {
            Hit::LanguageServer(CompletionRow {
                index: base + at,
                label: item.label.clone(),
                suffix: String::new(),
                detail: capped(collapse(&item.detail)),
                kind: Some(if item.value {
                    VALUE_KIND
                } else {
                    PROPERTY_KIND
                }),
            })
        })
        .collect();
    (hits, kept)
}

impl App {
    /// 在当前文本上重新计算补全，插入与 `chosen` 同名同类的候选。
    pub(super) fn accept_manifest_completion(&mut self, chosen: &authoring::CompletionItem) {
        let Some((range, items)) = self.manifest_completion() else {
            return;
        };
        let Some(item) = items
            .into_iter()
            .find(|item| item.label == chosen.label && item.value == chosen.value)
        else {
            return;
        };
        self.insert_code_snippet(&item.insert, Some(range), Vec::new());
        if let Some(doc) = self.editor.active() {
            self.lsp.completion.seen = Some((doc.id, doc.revision, doc.selection.head));
        }
    }
}
