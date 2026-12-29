//! 预览中收起、展开标题下面的一节：点标题左边的箭头切换，收起的标题按文档记下。
//!
//! 收起的块不排版，见 `laid::hidden_blocks`；光标所在的一节始终显示。

use super::*;
use winc_preview::markdown::{Block, Inline, slug};

/// 返回 `parsed` 中锚点 `key`（已解码，小写）所在的顶层块的序号，收起的一节和折叠块中的同样
/// 查找。没有时为 `None`。
pub(super) fn anchor_block(parsed: &Markdown, key: &str) -> Option<usize> {
    let mut titles = parsed.heading_keys().into_iter();
    (titles.position(|k| k.as_deref() == Some(key)))
        .or_else(|| parsed.blocks.iter().position(|b| b.any(&has_anchor(key))))
}

/// 返回判断一个块自身是否带有锚点 `key` 的函数，锚点的含义同 [`laid::anchor_box`]。
fn has_anchor(key: &str) -> impl Fn(&Block) -> bool {
    let reference = key.strip_prefix("fnref-").map(|n| format!("#fn-{n}"));
    move |block| {
        let named = |inline: &Inline| match &reference {
            Some(url) => inline.links.contains(url),
            None => inline.ids.iter().any(|id| id == key),
        };
        match block {
            Block::Heading(_, inline) => {
                named(inline) || (reference.is_none() && slug(&inline.text) == key)
            }
            Block::Paragraph(inline)
            | Block::Details {
                summary: inline, ..
            } => named(inline),
            Block::Table(_, rows, _) => rows.iter().flatten().any(named),
            _ => false,
        }
    }
}

impl App {
    /// 收起或展开键为 `key` 的标题（见 `Markdown::sections`）。收起时光标在这一节里的移到
    /// 标题末尾，免得这一节因为光标在里面又显示出来。
    pub(in crate::app) fn toggle_heading_fold(&mut self, key: &str) {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return;
        };
        let folds = self.preview.markdown.folds.entry(id).or_default();
        let folding = !folds.remove(key);
        if folding {
            folds.insert(key.to_owned());
            self.leave_folded_section(key);
        } else if folds.is_empty() {
            self.preview.markdown.folds.remove(&id);
        }
        // 各块从原来的位置滑到新位置：收起的一节合上，展开的一节从标题下面展开。
        self.preview.markdown.refold = true;
        self.preview.markdown.slide = true;
        self.request_redraw();
    }

    /// 锚点 `anchor`（未解码）位于收起的一节或折叠块中时展开包含它的各层，排版后跳转。返回是否
    /// 展开了。
    pub(in crate::app) fn unfold_to_anchor(&mut self, anchor: &str) -> bool {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return false;
        };
        if !self.open_around_anchor(id, anchor) {
            return false;
        }
        self.track_navigation();
        let from = self.markdown_top_line();
        self.preview.markdown.pending_anchor = Some((id, anchor.to_owned(), from));
        true
    }

    /// 展开文档 `id` 中包含锚点 `anchor`（未解码）的收起的各节和折叠块，其余的不变。返回是否展开
    /// 了。
    pub(super) fn open_around_anchor(&mut self, id: DocumentId, anchor: &str) -> bool {
        let key = percent_decode(anchor).to_lowercase();
        let md = &mut self.preview.markdown;
        let Some((parsed, block)) =
            (md.parsed.as_ref()).and_then(|parsed| Some((parsed, anchor_block(parsed, &key)?)))
        else {
            return false;
        };
        let mut opened = false;
        if let Some(folds) = md.folds.get_mut(&id) {
            for (i, section) in parsed.sections().into_iter().enumerate() {
                if let Some(section) = section.filter(|s| i < block && block < s.end) {
                    opened |= folds.remove(&section.key);
                }
            }
            if folds.is_empty() {
                md.folds.remove(&id);
            }
        }
        // 内容相同的顶层块按序号区分开合状态，与排版时一致。
        let hash = parsed.hashes[block];
        let repeat = parsed.hashes[..block].iter().filter(|&&h| h == hash);
        let closed = winc_typeset::closed_around(
            &parsed.blocks[block],
            repeat.count() as u32,
            &md.toggled,
            &has_anchor(&key),
        );
        for id in &closed {
            if !md.toggled.remove(id) {
                md.toggled.insert(*id);
            }
        }
        // 各层折叠块在同一个顶层块中，按最外层的一个重排这一块。
        if let Some(id) = closed.first() {
            md.toggled_now = Some(format!("{}{id:x}", laid::DETAILS));
            opened = true;
        }
        if opened {
            md.refold = true;
            self.request_redraw();
        }
        opened
    }

    /// 光标在键为 `key` 的一节里时移到标题末尾。
    fn leave_folded_section(&mut self, key: &str) {
        let Some(laid) = self.preview.markdown.layout.as_ref() else {
            return;
        };
        let Some((i, section)) = (laid.sections.iter().enumerate())
            .find_map(|(i, s)| s.as_ref().filter(|s| s.key == key).map(|s| (i, s)))
        else {
            return;
        };
        let (Some(heading), Some(last)) = (laid.ranges.get(i), laid.ranges.get(section.end - 1))
        else {
            return;
        };
        let (inside, heading_end) = (heading.end..last.end, heading.end);
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let caret = rope.char_to_byte(doc.selection.head.min(rope.len_chars()));
        if inside.contains(&caret) {
            // 标题的原文范围带着行尾的换行：光标放在换行之前。
            let mut at = rope.byte_to_char(heading_end.min(rope.len_bytes()));
            while at > 0 && matches!(rope.char(at - 1), '\n' | '\r') {
                at -= 1;
            }
            doc.selection = winc_core::Selection::point(at);
        }
    }
}
