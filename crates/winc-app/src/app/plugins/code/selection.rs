//! 设置选区的请求 `winc/setSelection`，以及光标、选区与可见行变化的通知
//! `winc/selectionChanged`，后者由插件用 `winc/watchSelection` 开启。
//!
//! 只有开启了通知的进程才参与比较，没有这样的进程时每轮只多一次遍历。

use std::ops::Range;

use winc_editor::DocumentId;

use super::editor::{Failure, offset, selection_fields, snapshot_bytes, text_document};
use super::messages::{self, Inbound, Position, Reason, Request};
use super::*;

/// 两次 `winc/selectionChanged` 之间的最短间隔（50 毫秒）。
pub(super) const GAP: Duration = Duration::from_millis(50);
/// 一条通知最多列出的选区数，主选区总在其中。
pub(super) const MAX_SELECTIONS: usize = 1000;

/// 最近告知进程的光标状态。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Caret {
    document: DocumentId,
    revision: u64,
    /// 主选区在前，至多 [`MAX_SELECTIONS`] 个。
    selections: Vec<Selection>,
    /// 文本区中可见的行，从 0 起。
    visible: Range<usize>,
}

/// 一个进程的 `winc/selectionChanged` 通知。
#[derive(Debug, Default)]
pub(super) struct Watch {
    /// 最近告知的状态，尚未告知过时为 `None`，内层的 `None` 表示没有文本文档。
    sent: Option<Option<Caret>>,
    /// 最近一次发出的时刻。
    at: Option<Instant>,
}

/// `winc/setSelection` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SelectionRequest {
    /// 文档在本窗口中的标识。
    pub(super) document: u64,
    /// 插件读取文档时的版本号。
    revision: u64,
    /// 各选区的起点、终点和光标是否在起点，主选区在前。
    selections: Vec<(Position, Position, bool)>,
}

/// 读取 `winc/setSelection` 的参数，选区的形式同 `winc/getEditor` 的应答。位置是否在文本之内
/// 要对照文档检查。
pub(super) fn set_selection(params: &Json) -> Result<Request, Reason> {
    const METHOD: &str = "winc/setSelection";
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let number = |field| {
        messages::integer(params.get(field), 0.0, messages::MAX_INTEGER).ok_or_else(|| bad(field))
    };
    let selections = (params.get("selections").and_then(Json::as_array))
        .filter(|items| (1..=winc_editor::MAX_CURSORS).contains(&items.len()))
        .ok_or_else(|| bad("selections"))?
        .iter()
        .map(|item| {
            let start = messages::position(item.get("start")).ok_or_else(|| bad("start"))?;
            let end = (messages::position(item.get("end")).filter(|end| *end >= start))
                .ok_or_else(|| bad("end"))?;
            let reversed = messages::optional_bool(item, METHOD, "reversed")?.unwrap_or(false);
            Ok((start, end, reversed))
        })
        .collect::<Result<_, _>>()?;
    Ok(Request::SetSelection(SelectionRequest {
        document: number("document")?,
        revision: number("revision")?,
        selections,
    }))
}

/// 读取 `winc/watchSelection` 的参数。
pub(super) fn watch_selection(params: &Json) -> Result<Inbound, Reason> {
    match params.get("enabled") {
        Some(Json::Bool(enabled)) => Ok(Inbound::WatchSelection(*enabled)),
        _ => Err(Reason::BadParams {
            method: "winc/watchSelection",
            field: "enabled",
        }),
    }
}

impl App {
    /// 开启或关闭插件 `plugin` 的 `winc/selectionChanged`。重复开启时再告知一次当前的状态。
    pub(super) fn code_watch_selection(&mut self, plugin: &str, enabled: bool) {
        if let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        {
            process.selection = enabled.then(Watch::default);
        }
    }

    /// 执行插件 `plugin` 的 `winc/setSelection`：重叠的选区合并，光标撤销可以退回之前的选区。
    ///
    /// 要求获准的 `commands` 权限，不改变焦点和标签。文档显示着时滚动到主光标。插件的命令现在
    /// 不能执行，或用户正在组字、拖动文本、逐处确认替换时不改动选区，应答的 `applied` 为假。
    /// Vim 层作用于该文档时丢弃用户未完成的按键，避免命令作用于新的位置。
    pub(super) fn code_set_selection(
        &mut self,
        plugin: &str,
        request: &SelectionRequest,
        receipt: &workspace::Receipt,
    ) -> Result<Json, Failure> {
        if !self.code_has_permission(plugin, &Permission::Commands) {
            return Err(Failure::Denied);
        }
        let id = DocumentId(request.document);
        let doc = (self.editor.document(id))
            .filter(|doc| text_document(doc))
            .filter(|doc| doc.revision == request.revision && !doc.in_provisional())
            .ok_or(Failure::Changed)?;
        if let Some(path) = self.code_git_document(id) {
            return Err(Failure::InGitFolder(path));
        }
        let content = doc.text();
        snapshot_bytes(content, false)?;
        let place =
            |at, field| offset(content, at).ok_or(Failure::Params(Reason::SelectionOutside(field)));
        let selections = (request.selections.iter())
            .map(|&(start, end, reversed)| {
                let (start, end) = (place(start, "start")?, place(end, "end")?);
                Ok(match reversed {
                    true => Selection::new(end, start),
                    false => Selection::new(start, end),
                })
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        if !receipt.valid() {
            return Err(Failure::Changed);
        }
        let ready = self.code_command_surface_ready()
            && self.ime.preedit.is_empty()
            && !self.pointer.drag.on_text()
            && !self.vim_confirming();
        if ready {
            let select = |app: &mut App| {
                if let Some(doc) = app.editor.document_mut(id) {
                    doc.record_cursors();
                    doc.set_selections(selections.clone(), 0);
                }
            };
            let active = self.editor.active().is_some_and(|doc| doc.id == id);
            let shown_in: Vec<_> = self
                .background_panes()
                .into_iter()
                .filter(|&pane| {
                    self.editor
                        .panes
                        .other(pane)
                        .is_some_and(|tabs| tabs.active == Some(id))
                })
                .collect();
            if active || shown_in.is_empty() {
                select(self);
                if active {
                    self.cursors_changed();
                }
            }
            for pane in shown_in {
                // 各窗格的选区分开保存，更新显示着该文档的背景窗格并滚到主光标。
                self.with_pane(pane, |app| {
                    select(app);
                    app.cursors_changed();
                });
            }
            let target = self.vim_target().map(|at| self.editor.documents[at].id);
            if target == Some(id) {
                self.vim_drop_pending();
                self.vim_sync();
            }
            self.request_redraw();
        }
        Ok(Json::object([("applied", Json::Bool(ready))]))
    }

    /// 当前文本文档的光标状态，当前标签不是文本文档时为 `None`。
    fn caret(&self) -> Option<Caret> {
        let doc = self.editor.active().filter(|doc| text_document(doc))?;
        let top = doc.scroll_line.max(0.0) as usize;
        let start = doc.line_of_row(top);
        let end = doc.line_of_row(top + self.visible_lines()).max(start) + 1;
        Some(Caret {
            document: doc.id,
            revision: doc.revision,
            selections: std::iter::once(doc.selection)
                .chain(doc.extra_selections().iter().copied())
                .take(MAX_SELECTIONS)
                .collect(),
            visible: start..end,
        })
    }

    /// 光标、选区或可见的行变化时向开启了通知的进程发出 `winc/selectionChanged`，同一进程两次
    /// 之间至少相隔 [`GAP`]。返回下一次需要检查的时刻。
    pub(super) fn code_selection_tick(&mut self, now: Instant) -> Option<Instant> {
        let watched = |process: &Process| process.selection.is_some() && process.running();
        if !(self.plugins.as_ref()?.code.running.values()).any(watched) {
            return None;
        }
        let caret = self.caret();
        let content = caret
            .as_ref()
            .and_then(|caret| self.editor.document(caret.document))
            .map(winc_editor::Document::text);
        // 没有权限读取当前文档的插件得到与没有文本文档时相同的通知。
        let unreadable: Vec<String> = caret.as_ref().map_or_else(Vec::new, |caret| {
            (self.plugins.iter())
                .flat_map(|plugins| &plugins.code.running)
                .filter(|(_, process)| watched(process))
                .filter(|(name, _)| !self.code_format_reaches(name, caret.document))
                .map(|(name, _)| name.clone())
                .collect()
        });
        let mut wake: Option<Instant> = None;
        let mut bodies = [None, None];
        for (name, process) in &mut self.plugins.as_mut()?.code.running {
            if !process.running() {
                continue;
            }
            let Some(watch) = &mut process.selection else {
                continue;
            };
            let caret = caret.as_ref().filter(|_| !unreadable.contains(name));
            if watch.sent.as_ref().map(Option::as_ref) == Some(caret) {
                continue;
            }
            if let Some(next) = watch.at.map(|at| at + GAP).filter(|&next| now < next) {
                wake = Some(wake.map_or(next, |soon| soon.min(next)));
                continue;
            }
            *watch = Watch {
                sent: Some(caret.cloned()),
                at: Some(now),
            };
            let body = bodies[usize::from(caret.is_some())].get_or_insert_with(|| {
                let params = match caret.zip(content) {
                    None => vec![("document", Json::Null)],
                    Some((caret, content)) => {
                        let selections = caret.selections.iter().copied();
                        let line = |line: usize| Json::Number(line as f64);
                        let visible = Json::object([
                            ("start", line(caret.visible.start + 1)),
                            ("end", line(caret.visible.end)),
                        ]);
                        vec![
                            ("document", Json::Number(caret.document.0 as f64)),
                            ("revision", Json::Number(caret.revision as f64)),
                            ("selections", selection_fields(content, selections)),
                            ("visibleLines", visible),
                        ]
                    }
                };
                messages::notification("winc/selectionChanged", Json::object(params))
            });
            process.send(body.clone(), now);
        }
        wake
    }
}
