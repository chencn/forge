//! 公开给其他程序的选中内容：编辑区（含可编辑的预览）中的主选区，只读的预览与终端中选中的文字，
//! 供划词、翻译、读屏等工具读取；输入框中的文字不公开。macOS 上经辅助功能接口公开，Linux 上写入
//! PRIMARY 选区。
//!
//! 每帧比较选区的标识（[`Picked`]），变化时才取出选中的内容；文档中的选区只保存原文的快照，
//! 文字在需要时取出，长度上限与复制相同（[`COPY_LIMIT`]）。

use ropey::Rope;
use winc_editor::{COPY_LIMIT, DocumentId};

#[cfg(target_os = "linux")]
use crate::app::Drag;
use crate::app::terminal::Point;
use crate::app::{App, Focus};

/// 大文件中公开的选区最多的字节数（64 KiB）。
///
/// 大文件按需从磁盘读取，选区变化时在界面线程上读出选中的文字。划词等工具处理的是一句或一段
/// 文字，该上限足以容纳，读取的耗时可以忽略；超出时不公开。
const LARGE_SELECTION: u64 = 64 << 10;

/// 选中的内容：范围与文字。
pub(in crate::app) struct Selected {
    /// 选中范围的起点和长度（UTF-16 码元）；预览与终端中的起点为 0。辅助功能接口使用，PRIMARY
    /// 选区只需要文字。
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub(in crate::app) range: (usize, usize),
    /// 文字的来源。
    source: Source,
}

/// 选中文字的来源。
enum Source {
    /// 文档原文的快照与选区（字符偏移），文字在被询问时取出。
    Rope { rope: Rope, from: usize, to: usize },
    /// 已经取出的文字：预览、终端中选中的文字，或不在内存中整篇保存的大文件中的一段。
    Copied(String),
}

impl Selected {
    /// 由已经取出的文字 `text` 创建，范围的起点为 0。
    fn copied(text: String) -> Self {
        let len = text.encode_utf16().count();
        Self {
            range: (0, len),
            source: Source::Copied(text),
        }
    }

    /// 返回选中的文字；超过复制上限时返回空字符串，与复制的处理一致。
    pub(in crate::app) fn text(&self) -> String {
        match &self.source {
            Source::Rope { rope, from, to } => {
                let slice = rope.slice(*from..*to);
                if slice.len_bytes() as u64 > COPY_LIMIT {
                    String::new()
                } else {
                    slice.to_string()
                }
            }
            Source::Copied(text) => text.clone(),
        }
    }
}

/// 选区的标识：标识相同时选中的内容不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Picked {
    /// 没有可以公开的选区。
    Nothing,
    /// 文档 `id` 的第 `revision` 版中的主选区（字符偏移）。
    Doc {
        id: DocumentId,
        revision: u64,
        from: usize,
        to: usize,
    },
    /// 文档 `id` 的预览中选中的文字（预览文字中的字符偏移），`serial` 是解析结果的序号。
    Preview {
        id: DocumentId,
        serial: usize,
        from: usize,
        to: usize,
    },
    /// 插件文档的快照和选区序号。
    View(DocumentId, u64),
    /// 终端标签 `id` 中的选区。
    Terminal { id: u16, from: Point, to: Point },
}

impl App {
    /// 返回当前选区的标识：焦点在编辑区（含预览）或终端、且有非空的选区时为该选区，其余为
    /// [`Picked::Nothing`]。只比较位置，耗时与选区大小无关。
    pub(in crate::app) fn picked_selection(&self) -> Picked {
        match self.focus {
            Focus::Editor if self.markdown_focused() => {
                let md = &self.preview.markdown;
                match (self.editor.active(), md.selection) {
                    (Some(doc), Some((a, b))) if a != b => Picked::Preview {
                        id: doc.id,
                        serial: md.parse_serial,
                        from: a.min(b),
                        to: a.max(b),
                    },
                    _ => Picked::Nothing,
                }
            }
            Focus::Editor if self.preview_has_focus() => self
                .preview_page()
                .and_then(|tab| self.document_selection(tab).map(|n| Picked::View(tab, n)))
                .unwrap_or(Picked::Nothing),
            Focus::Editor => match self.editor.active() {
                Some(doc) if crate::app::plugins::page_input::is_page(doc) => self
                    .document_selection(doc.id)
                    .map_or(Picked::Nothing, |n| Picked::View(doc.id, n)),
                Some(doc) if doc.edits_text() && !doc.selection.is_empty() => Picked::Doc {
                    id: doc.id,
                    revision: doc.revision,
                    from: doc.selection.from(),
                    to: doc.selection.to(),
                },
                _ => Picked::Nothing,
            },
            Focus::Terminal => {
                let tab = self.terminal.tab();
                match tab.and_then(|tab| Some((tab.id, tab.selection_range()?))) {
                    Some((id, (from, to))) => Picked::Terminal { id, from, to },
                    None => Picked::Nothing,
                }
            }
            _ => Picked::Nothing,
        }
    }

    /// 返回 `picked`（见 [`App::picked_selection`]）所指的选中内容；没有选区或取不到时返回
    /// `None`。
    ///
    /// 文档中的选区只克隆原文（常数时间）；大文件、预览与终端中的选区在此取出文字，耗时与选区
    /// 大小有关，只在选区变化时调用。
    pub(in crate::app) fn selected_for(&self, picked: Picked) -> Option<Selected> {
        match picked {
            Picked::Nothing => None,
            Picked::View(doc, epoch) => (self.document_selection(doc) == Some(epoch))
                .then(|| self.document_selected(doc))
                .flatten()
                .map(Selected::copied),
            Picked::Doc { from, to, .. } => {
                let doc = self.editor.active()?;
                let Some(rope) = doc.text().rope() else {
                    if doc.text().byte_len(from, to) > LARGE_SELECTION {
                        return None;
                    }
                    return doc.text_range(from, to).map(Selected::copied);
                };
                let (from, to) = (from.min(rope.len_chars()), to.min(rope.len_chars()));
                let start = rope.char_to_utf16_cu(from);
                Some(Selected {
                    range: (start, rope.char_to_utf16_cu(to) - start),
                    source: Source::Rope {
                        rope: rope.clone(),
                        from,
                        to,
                    },
                })
            }
            Picked::Preview { .. } => self.markdown_selected_text().map(Selected::copied),
            Picked::Terminal { .. } => {
                let text = self.terminal.tab()?.selected_text_lossy()?;
                Some(Selected::copied(text))
            }
        }
    }
}

#[cfg(target_os = "macos")]
impl App {
    /// 选区变化后把选中的内容公开给辅助功能接口；选区未变化、窗口没有焦点时不做任何事。每帧
    /// 绘制之后调用。
    pub(in crate::app) fn publish_selection(&mut self) {
        if !self.window.focused {
            return;
        }
        let picked = self.picked_selection();
        if self.window.published == Some(picked) {
            return;
        }
        self.window.published = Some(picked);
        let selected = self.selected_for(picked).map(|selected| {
            let range = selected.range;
            let text: crate::macos::SelectedText = Box::new(move || selected.text());
            (range, text)
        });
        if let Some(window) = &self.window.handle {
            crate::macos::publish_selection(window, selected);
        }
    }

    /// 窗口失去焦点：撤下公开的选中内容，不再保留文档的快照；重新获得焦点后的下一帧再公开。
    pub(in crate::app) fn withdraw_selection(&mut self) {
        if self.window.published.take().is_some()
            && let Some(window) = &self.window.handle
        {
            crate::macos::publish_selection(window, None);
        }
    }
}

#[cfg(target_os = "linux")]
impl App {
    /// 选区变化并确定之后，把选中的文字写入 PRIMARY 选区，供划词工具读取和中键粘贴；不改变
    /// 剪贴板。每帧绘制之后调用。
    ///
    /// 拖动选择期间不写入，松开后写入一次。取消选区、窗口失去焦点时 PRIMARY 选区保持不变，与
    /// X11 的约定一致。取消后再次选中同一范围时重新写入：其间 PRIMARY 选区可能已属于其他程序。
    pub(in crate::app) fn share_primary_selection(&mut self) {
        let picked = self.picked_selection();
        if picked == Picked::Nothing {
            if self.primary_source_cleared() {
                self.window.primary = None;
            }
            return;
        }
        if !matches!(self.pointer.drag, Drag::None) || self.window.primary == Some(picked) {
            return;
        }
        self.window.primary = Some(picked);
        let text = self.selected_for(picked).map(|selected| selected.text());
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.clipboard.set_primary(text);
        }
    }

    /// 最近一次写入 PRIMARY 选区的选区是否已在原处取消。
    ///
    /// 只是焦点移到别处或切换了标签时选区仍在，不算取消。插件文档的选区每次选择都有新的序号，
    /// 不需要判断。
    fn primary_source_cleared(&self) -> bool {
        let active = |id| self.editor.active().filter(|doc| doc.id == id);
        match self.window.primary {
            None | Some(Picked::Nothing | Picked::View(..)) => false,
            Some(Picked::Doc { id, .. }) => active(id).is_some_and(|doc| doc.selection.is_empty()),
            Some(Picked::Preview { id, .. }) => {
                let selection = self.preview.markdown.selection;
                active(id).is_some() && selection.is_none_or(|(a, b)| a == b)
            }
            Some(Picked::Terminal { id, .. }) => (self.terminal.tab())
                .is_some_and(|tab| tab.id == id && tab.selection_range().is_none()),
        }
    }
}
