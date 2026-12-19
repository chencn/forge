//! 标题的层级编号（1、1.1、1.1.1）：只用于显示，不改动原文。
//!
//! 编号的标题是顶层块中有可见文字的标题，与预览的标题列表收录的相同。目录（`[TOC]`）中这些
//! 标题的项也加上编号，只有图片的标题不编号。层级按目录的嵌套计算：一个标题是它之前最近的、
//! 级别比它低（`#` 更少）的标题的下一层，没有这样的标题时在第一层。因此第一个标题总是在第一层，
//! 从二级标题开始的文档按 1、2 编号。跳过的级别不占一层，一级标题下直接写的三级标题编为 1.1。
//! 同一层的标题依次加一，回到上层后下层重新从 1 编起。

use std::fmt::Write;

use super::toc::{contents_list, listed};
use super::{Block, IMAGE_MARK, Markdown};

/// 一篇文档的标题编号，以及加上编号的目录列表。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeadingNumbers {
    /// 与顶层块一一对应：编号的标题为编号，其余块为 `None`。
    labels: Vec<Option<Box<str>>>,
    /// 目录所在的顶层块的序号和加上编号的目录列表，按序号排列。
    contents: Vec<(usize, Block)>,
}

impl HeadingNumbers {
    /// 为解析结果 `doc` 的顶层标题编号，并为其中的目录生成加上编号的列表。
    pub fn new(doc: &Markdown) -> HeadingNumbers {
        let blocks = &doc.blocks;
        let mut counter = Counter::default();
        let labels: Vec<Option<Box<str>>> = blocks
            .iter()
            .map(|block| match block {
                Block::Heading(level, inline) if visible(&inline.text) => {
                    Some(counter.next(*level))
                }
                _ => None,
            })
            .collect();
        let mut contents = Vec::new();
        // 目录是由标题生成的列表，与按当前标题重新生成的列表相同。先按开头一项筛掉其余列表。
        // 文中的各个目录相同，两种列表都只生成一次。
        let (mut plain, mut numbered) = (None, None);
        for (i, block) in blocks.iter().enumerate() {
            if !may_be_contents(block) {
                continue;
            }
            let plain = plain.get_or_insert_with(|| contents_list(blocks, &[]));
            if plain.as_ref() != Some(block) {
                continue;
            }
            let numbered = numbered.get_or_insert_with(|| {
                let listed =
                    (blocks.iter().zip(&labels)).filter(|(block, _)| listed(block).is_some());
                let numbers: Vec<Option<Box<str>>> =
                    listed.map(|(_, label)| label.clone()).collect();
                contents_list(blocks, &numbers)
            });
            if let Some(list) = numbered {
                contents.push((i, list.clone()));
            }
        }
        HeadingNumbers { labels, contents }
    }

    /// 第 `i` 个顶层块是编号的标题时返回其编号。
    pub fn heading(&self, i: usize) -> Option<&str> {
        self.labels.get(i)?.as_deref()
    }

    /// 第 `i` 个顶层块是目录时返回加上编号的目录列表。
    pub fn contents(&self, i: usize) -> Option<&Block> {
        let at = self.contents.binary_search_by_key(&i, |(at, _)| *at).ok()?;
        Some(&self.contents[at].1)
    }
}

/// 文字中是否有图片、空白和控制字符以外的字。
fn visible(text: &str) -> bool {
    text.chars()
        .any(|c| c != IMAGE_MARK && !c.is_whitespace() && !c.is_control())
}

/// 块是否可能是目录：无序列表，第一项是一段没有原文对照、只有一个链接的文字。
fn may_be_contents(block: &Block) -> bool {
    let Block::List(None, items) = block else {
        return false;
    };
    let first = items.first().and_then(|item| item.blocks.first());
    matches!(first, Some(Block::Paragraph(inline)) if inline.map.is_empty()
        && inline.links.len() == 1)
}

/// 按先后为标题编号：栈中每层记下该层最近一个标题的级别和序号。
#[derive(Debug, Default)]
struct Counter {
    stack: Vec<(u8, u32)>,
}

impl Counter {
    /// 返回下一个 `level` 级标题的编号。
    fn next(&mut self, level: u8) -> Box<str> {
        // 级别更深的层结束。最浅的一层结束时记下其序号，新标题在同一层时接着编号。
        let mut ended = None;
        while self.stack.last().is_some_and(|&(deeper, _)| deeper > level) {
            ended = self.stack.pop().map(|(_, n)| n);
        }
        match self.stack.last_mut() {
            Some((same, n)) if *same == level => *n += 1,
            _ => self.stack.push((level, ended.map_or(1, |n| n + 1))),
        }
        let mut label = String::new();
        for (k, (_, n)) in self.stack.iter().enumerate() {
            let dot = if k > 0 { "." } else { "" };
            let _ = write!(label, "{dot}{n}");
        }
        label.into()
    }
}
