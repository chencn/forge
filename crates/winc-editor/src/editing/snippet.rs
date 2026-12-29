//! 解析并展开 LSP 与 VS Code 格式的代码片段。

mod expand;
mod parser;
mod transform;

pub use expand::{Expansion, Stop, Variable};
pub use transform::Transform;

/// 已解析的代码片段，可用不同的文档上下文重复展开。
#[derive(Debug)]
pub struct Snippet(Vec<parser::Part>);

impl Snippet {
    /// 解析片段。无法识别的标记保留为文字。
    pub fn parse(source: &str) -> Self {
        Self(parser::parse(source).0)
    }

    /// 解析片段，标记不完整或不合法时返回 `None`。
    pub fn parse_checked(source: &str) -> Option<Self> {
        let (parts, invalid) = parser::parse(source);
        (!invalid).then_some(Self(parts))
    }

    /// 使用调用方提供的变量、当前行缩进、单级缩进及换行符展开片段。
    pub fn expand(
        &self,
        indent: &str,
        unit: &str,
        line_ending: &str,
        resolve: impl FnMut(&str) -> Variable,
    ) -> Expansion {
        expand::expand(&self.0, (indent, unit, line_ending), resolve)
    }
}

#[cfg(test)]
mod tests;

/// 一处按应用顺序记录的字符修改。
#[derive(Clone, Copy)]
pub struct Edit {
    /// 修改开始的位置。
    pub start: usize,
    /// 删除的字符数。
    pub removed: usize,
    /// 插入的字符数。
    pub inserted: usize,
}

impl crate::Document {
    /// 开始或结束记录片段所需的编辑，清空先前的记录。
    pub fn track_snippet_edits(&mut self, track: bool) {
        self.snippet_edits = track.then(Vec::new);
    }

    /// 取出上次读取之后按应用顺序发生的编辑。
    pub fn take_snippet_edits(&mut self) -> Vec<Edit> {
        self.snippet_edits
            .as_mut()
            .map_or_else(Vec::new, std::mem::take)
    }

    /// 插入片段，并使其成为独立的撤销单元。
    pub fn apply_snippet_insertion(&mut self, transaction: winc_core::Transaction) {
        self.history.seal();
        self.apply(transaction);
        self.history.seal();
    }

    /// 当前文本在撤销栈中的版本。
    pub fn snippet_undo_version(&self) -> u64 {
        self.history.version()
    }
}
