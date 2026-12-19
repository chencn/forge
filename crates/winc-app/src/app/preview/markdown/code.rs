//! 可编辑的预览中，围栏代码块上的语言按钮：定位按钮所在的代码块，以及改写开围栏上的语言
//! 标识。

use super::*;
use winc_core::text::fence;

impl App {
    /// 原文位置 `at` 所在的围栏代码块的开围栏：这一行在文档中的起点（字节偏移）和这一行的原文。
    ///
    /// `at` 不在代码块的叶子块中、文档不是文本、或位置不在字符边界上时为 `None`；这一行不一定是
    /// 围栏（缩进代码块没有），见 [`winc_core::text::fence::info_at`]。
    fn fence_line(&self, at: usize) -> Option<(usize, String)> {
        let parsed = self.preview.markdown.parsed.as_ref()?;
        let rope = self.editor.active()?.text().rope()?;
        let len = rope.len_bytes();
        // 解析结果中的范围先换算为当前文字中的位置，再与 `at` 比较。
        let drift = self.markdown_drift();
        let i = parsed
            .leaves
            .partition_point(|l| drift.moved_start(l.range.start) <= at)
            .checked_sub(1)?;
        let leaf = &parsed.leaves[i];
        let start = drift.moved_start(leaf.range.start).min(len);
        let end = drift.moved(leaf.range.end).min(len);
        if leaf.prose || leaf.table || at >= end.max(start + 1) {
            return None;
        }
        let next = rope
            .try_line_to_byte(rope.byte_to_line(start) + 1)
            .map_or(len, |line| line.min(end));
        let line = rope.get_byte_slice(start..next)?.to_string();
        Some((start, line))
    }

    /// 原文位置 `at` 所在的围栏代码块开围栏上写的语言标识（按 `winc_syntax::fence` 的规则切出，
    /// 没有写语言时为空串）；不在围栏代码块中时为 `None`。
    pub(crate) fn code_language_at(&self, at: usize) -> Option<String> {
        let (_, line) = self.fence_line(at)?;
        let language = fence::language_at(&line)?;
        Some(line[language].to_owned())
    }

    /// 把原文位置 `at` 所在的围栏代码块的语言标识改为 `lang`（`None` 为纯文本）；`at` 不在围栏
    /// 代码块中时返回 `false`。
    ///
    /// 选中语言时只改写开围栏那一行信息字符串里的语言标识本身，其后的属性（如 `,ignore`、
    /// `{.numberLines}`）和代码内容都不变；选中「纯文本」时清空整个信息字符串——只删标识符会
    /// 留下分隔符（`,ignore` 会被认成 `Ignore` 语言）。光标留在原来的位置（位于改写范围之后时
    /// 随之平移），一次撤销即可恢复。
    pub(crate) fn set_code_language(&mut self, at: usize, lang: Option<&str>) -> bool {
        let Some((start, text)) = self.fence_line(at) else {
            return false;
        };
        let Some(info) = fence::info_at(&text) else {
            return false;
        };
        let range = match lang {
            // 只改写语言标识本身：其后的属性保持不变。
            Some(_) => fence::language_at(&text).unwrap_or(info),
            // 「纯文本」：整个信息字符串都去掉，不留下分隔符。
            None => info,
        };
        let mut replacement = lang.unwrap_or_default().to_owned();
        // 信息字符串里原来只有属性（`{#id}`）：语言写在属性之前，用空格隔开，否则 `rust{#id}` 在
        // 其他渲染器里是一个语言名。
        if lang.is_some()
            && range.is_empty()
            && text[range.end..].starts_with(|c: char| !c.is_whitespace())
        {
            replacement.push(' ');
        }
        if text[range.clone()] == replacement {
            return true;
        }
        let mut new = String::with_capacity(text.len() + replacement.len());
        new.push_str(&text[..range.start]);
        new.push_str(&replacement);
        new.push_str(&text[range.end..]);
        // 光标在改写范围之前时不动，之后时按改写的字数平移，位于其中时移到改写后的末尾。
        let (from, to) = (start + range.start, start + range.end);
        let caret = self.live_caret_source().unwrap_or(from);
        let caret = if caret <= from {
            caret
        } else if caret >= to {
            caret + replacement.len() - (to - from)
        } else {
            from + replacement.len()
        };
        self.replace_live_text(start, &text, &new, caret)
    }
}
