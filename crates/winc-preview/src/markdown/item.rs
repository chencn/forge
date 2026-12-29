//! 空列表项的内容：只有记号的项放入可供光标定位的段落。

use super::{Block, Builder, Container, Inline, Style, enter};

impl Builder<'_> {
    /// 列表项中的标题以只有一个 `-` 的一行为下划线时，返回这个 `-` 在原文中的位置。
    ///
    /// Markdown 把这一行当作上一行文字的二级标题下划线。列表项缩进成子项、还没有输入文字时原文
    /// 正是这样，因此按空的子项显示。
    pub(super) fn empty_sublist(&self) -> Option<usize> {
        if !matches!(self.stack.last(), Some(Container::Item(..))) || self.in_html {
            return None;
        }
        let block = self.source[self.start..self.end.max(self.start)].trim_end();
        let marker = block.strip_suffix('-')?;
        let line = &marker[marker.rfind('\n')? + 1..];
        (line.chars().all(|c| matches!(c, ' ' | '\t' | '>'))).then_some(self.start + marker.len())
    }

    /// 只有记号的列表项（`- `、`1. `、`- [ ] `）中放一个空段落；返回该项是否为记号之后没有
    /// 空格的空项（见 [`super::Item::bare`]）。
    ///
    /// 可编辑的预览中光标需要落在某个叶子块里：回车续出的新项在输入文字之前是空项，没有这个
    /// 空段落时光标只能归到下一项，该项改为显示原文，新项和下一项的原文混在一起。
    ///
    /// 记号之后还有空白时（在空项上输入了空格），把这段空白作为段落内容，叶子块从空白开始、
    /// 到行尾为止：光标才能随空格前进。零长度的锚点会让光标停在内容起点，源码里已有空格而
    /// 预览中的光标不动。
    pub(super) fn empty_item(&mut self) -> bool {
        let Some(Container::Item(task, blocks)) = self.stack.last() else {
            return false;
        };
        if !blocks.is_empty() || self.in_html {
            return false;
        }
        let task = task.is_some();
        let item = &self.source[self.start..self.end.max(self.start)];
        let line = item.find('\n').unwrap_or(item.len());
        let text = item[..line].trim_end_matches('\r');
        let at = self.start + text.len();
        let marker = text.trim_start();
        if !task && !marker.is_empty() && !marker.ends_with([' ', '\t']) {
            self.literal(at - marker.len()..at);
            return true;
        }
        // 内容起点：任务项在任务框之后，其余项在记号后的第一个空白之后（该空白算记号）。
        let prefix = enter::parse(text);
        if let Some(marker) = prefix.marker.as_ref() {
            let content = if marker.task {
                text.len() - prefix.rest.len()
            } else {
                prefix.quote.len() + prefix.indent.len() + marker.bullet.len() + 1
            };
            let content = content.min(text.len());
            if content < text.len() && text[content..].chars().all(char::is_whitespace) {
                let start = self.start + content;
                let rest = &text[content..];
                let mut inline = Inline {
                    source: start,
                    ..Inline::default()
                };
                inline.push(rest, Style::default());
                inline.map.push(0, start, rest.len());
                self.leaf = Some(start..at);
                self.push_block(Block::Paragraph(inline));
                self.leaf = None;
                return false;
            }
        }
        self.anchor(at);
        false
    }
}
