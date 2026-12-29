//! 联动编辑：语言服务器给出的一组范围（例如成对的标签名）中，任一处的修改同步到其余各处。
//!
//! 同步按多光标编辑执行：在每一处范围的相同位置各放一个光标，修改合成一个撤销单元。范围只在
//! 文本版本未变时有效，光标离开范围、修改越出范围或文字不再匹配时不再同步。

use std::ops::Range;

use regex::Regex;
use winc_config::AutoPairs;
use winc_core::{Lines, Selection};

use crate::{Command, Document};

/// 一组联动编辑的范围，及其对应的文本版本。
#[derive(Debug, Clone)]
pub(crate) struct Linked {
    /// 范围所依据的文本版本。
    revision: u64,
    /// 各处范围（字符偏移），按位置排序，互不相邻。
    ranges: Vec<Range<usize>>,
    /// 范围内文字必须整体匹配的表达式，没有时按词字符判断。
    pattern: Option<Regex>,
}

impl Linked {
    /// 范围内的文字是否有效：空文字有效，使整个名称删空后仍可继续输入。
    fn accepts(&self, text: &str) -> bool {
        text.is_empty()
            || match &self.pattern {
                Some(pattern) => pattern.is_match(text),
                None => text
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '$')),
            }
    }
}

impl Document {
    /// 设置联动编辑的范围 `ranges`（字符偏移）和服务器给出的表达式 `pattern`，返回是否生效。
    ///
    /// 范围依据当前版本：至少两处、互不相邻、文字相同且有效，光标位于其中一处内，且没有多个
    /// 光标时才生效，否则清除已有的范围。
    pub fn set_linked(&mut self, mut ranges: Vec<Range<usize>>, pattern: Option<&str>) -> bool {
        self.linked = None;
        ranges.sort_by_key(|r| r.start);
        let pattern = pattern.and_then(|p| Regex::new(&format!("^(?:{p})$")).ok());
        let linked = Linked {
            revision: self.revision,
            ranges,
            pattern,
        };
        let selection = self.selection;
        let texts: Option<Vec<String>> = linked
            .ranges
            .iter()
            .map(|r| self.text_range(r.start, r.end))
            .collect();
        let valid = !self.has_cursors()
            && linked.ranges.len() > 1
            && linked.ranges.windows(2).all(|w| w[0].end < w[1].start)
            && linked
                .ranges
                .iter()
                .any(|r| r.start <= selection.from() && selection.to() <= r.end)
            && texts.is_some_and(|t| linked.accepts(&t[0]) && t.iter().all(|x| *x == t[0]));
        if valid {
            self.linked = Some(linked);
        }
        valid
    }

    /// 当前版本有效的联动编辑范围，没有或已过期时为空。
    pub fn linked_ranges(&self) -> &[Range<usize>] {
        match &self.linked {
            Some(linked) if linked.revision == self.revision => &linked.ranges,
            _ => &[],
        }
    }

    /// 清除联动编辑的范围。
    pub fn clear_linked(&mut self) {
        self.linked = None;
    }

    /// 编辑命令 `command` 作用于联动范围内时，在每一处范围上同步执行，返回是否已经执行。
    ///
    /// 命令越出范围、会产生无效文字或不是简单的输入与删除时清除范围，返回 `false`，由调用方
    /// 按普通编辑执行。移动光标的命令保留范围。
    pub(super) fn execute_linked(
        &mut self,
        command: &Command,
        page_lines: usize,
        tab_width: usize,
        auto_pairs: AutoPairs,
    ) -> bool {
        if !command.is_edit() {
            return false;
        }
        let Some(linked) = self.linked.take() else {
            return false;
        };
        let selection = self.selection;
        let Some(index) = linked
            .ranges
            .iter()
            .position(|r| r.start <= selection.from() && selection.to() <= r.end)
        else {
            return false;
        };
        if linked.revision != self.revision || self.has_cursors() {
            return false;
        }
        let range = linked.ranges[index].clone();
        let Some(current) = self.text_range(range.start, range.end) else {
            return false;
        };
        let chars: Vec<char> = current.chars().collect();
        let (from, to) = (selection.from() - range.start, selection.to() - range.start);
        let (lo, hi, inserted) = match command {
            Command::Insert(text) | Command::Paste(text) => (from, to, text.as_str()),
            Command::Backspace { word: false } | Command::Delete { word: false } if from != to => {
                (from, to, "")
            }
            Command::Backspace { word: false } if from > 0 => (from - 1, to, ""),
            Command::Delete { word: false } if to < chars.len() => (from, to + 1, ""),
            _ => return false,
        };
        let expected: String = chars[..lo]
            .iter()
            .chain(inserted.chars().collect::<Vec<_>>().iter())
            .chain(&chars[hi..])
            .collect();
        if !linked.accepts(&expected) {
            return false;
        }

        let before = self.text.end_pos();
        let carets = (linked.ranges.iter())
            .map(|r| {
                Selection::new(
                    r.start + selection.anchor - range.start,
                    r.start + selection.head - range.start,
                )
            })
            .collect();
        self.set_selections(carets, index);
        self.execute_each_with(command.clone(), page_lines, tab_width, auto_pairs, false);
        self.extra = Default::default();

        // 每处范围的长度变化相同：据此推算修改后的范围，并核对文字确实一致。
        let count = linked.ranges.len() as isize;
        let grown = self.text.end_pos() as isize - before as isize;
        if grown % count != 0 {
            return true;
        }
        let each = grown / count;
        let ranges: Vec<Range<usize>> = (linked.ranges.iter())
            .enumerate()
            .map(|(i, r)| {
                let shift = each * i as isize;
                r.start.saturating_add_signed(shift)..r.end.saturating_add_signed(shift + each)
            })
            .collect();
        let intact = ranges
            .iter()
            .all(|r| self.text_range(r.start, r.end).as_deref() == Some(expected.as_str()))
            && ranges[index].start <= self.selection.from()
            && self.selection.to() <= ranges[index].end;
        if intact {
            self.linked = Some(Linked {
                revision: self.revision,
                ranges,
                ..linked
            });
        }
        true
    }
}
