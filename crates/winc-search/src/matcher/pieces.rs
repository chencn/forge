//! 跨行的纯文本查询：按换行符拆成几段，逐行比较。
//!
//! 查询含换行符时，一处匹配从某一行的末尾部分开始，经过若干整行，结束于之后某一行的开头部分。
//! 逐行比较各段即可判断，不必把整篇文本连接成一个字符串，按需读取的大文件同样适用。文档中的
//! `\r\n`、`\r`、`\n` 都是行与行的分隔，查询中的换行符因此与文档实际使用的换行符匹配。

use regex::{Regex, RegexBuilder};

use super::{char_after, char_before, is_word_char};

/// 按换行符拆开的纯文本查询，至少两段。
#[derive(Debug, Clone)]
pub struct Pieces {
    /// 各段文字，不含换行符。
    parts: Vec<String>,
    /// 不区分大小写时各段对应的正则：首段须延伸到行尾，中间各段须与整行相同，末段须从行首
    /// 开始。区分大小写时为空，各段按字节比较。
    folded: Vec<Regex>,
    /// 是否全字匹配：匹配的两端不能紧挨着字母、数字或下划线。
    whole_word: bool,
}

impl Pieces {
    /// 拆开纯文本查询 `query`，`\r\n` 与 `\n` 同样视为一处换行，不含换行符时返回 `None`。
    pub(super) fn new(query: &str, case_sensitive: bool, whole_word: bool) -> Option<Self> {
        if !query.contains('\n') {
            return None;
        }
        let parts: Vec<String> = query
            .split('\n')
            .map(|part| part.strip_suffix('\r').unwrap_or(part).to_owned())
            .collect();
        let folded = if case_sensitive {
            Vec::new()
        } else {
            let last = parts.len() - 1;
            let pattern = |(i, part): (usize, &String)| {
                let escaped = regex::escape(part);
                let pattern = match i {
                    0 => format!(r"(?:{escaped})\z"),
                    i if i == last => format!(r"\A(?:{escaped})"),
                    _ => format!(r"\A(?:{escaped})\z"),
                };
                RegexBuilder::new(&pattern)
                    .case_insensitive(true)
                    .build()
                    .ok()
            };
            parts
                .iter()
                .enumerate()
                .map(pattern)
                .collect::<Option<_>>()?
        };
        Some(Self {
            parts,
            folded,
            whole_word,
        })
    }

    /// 返回查询跨过的换行数（处），至少为 1。
    pub fn span(&self) -> usize {
        self.parts.len() - 1
    }

    /// 返回首段在 `line` 中的匹配起点（字节偏移）：首段须延伸到行尾，起点不早于 `from`。
    ///
    /// 各段与字符一一对应，满足条件的起点至多一处。
    pub fn first(&self, line: &str, from: usize) -> Option<usize> {
        let start = match self.folded.first() {
            Some(regex) => regex.find_at(line, from.min(line.len()))?.start(),
            None => {
                let part = self.parts[0].as_str();
                line.len()
                    .checked_sub(part.len())
                    .filter(|_| line.ends_with(part))?
            }
        };
        if start < from {
            return None;
        }
        // 首段为空时匹配从换行符开始，这一端总是分开的。
        let bytes = line.as_bytes();
        let separated = !self.whole_word
            || !char_before(bytes, start).is_some_and(is_word_char)
            || !char_after(bytes, start).is_some_and(is_word_char);
        separated.then_some(start)
    }

    /// 第 `index` 段（首末两段之间的一段）是否与整行 `line` 相同。
    pub fn middle(&self, index: usize, line: &str) -> bool {
        match self.folded.get(index) {
            Some(regex) => regex.is_match(line),
            None => line == self.parts[index],
        }
    }

    /// 返回末段从 `line` 开头匹配时的终点（字节偏移），不匹配时返回 `None`。
    pub fn last(&self, line: &str) -> Option<usize> {
        let index = self.parts.len() - 1;
        let end = match self.folded.get(index) {
            Some(regex) => regex.find(line)?.end(),
            None => {
                let part = self.parts[index].as_str();
                line.starts_with(part).then_some(part.len())?
            }
        };
        // 末段为空时匹配在换行符处结束，这一端总是分开的。
        let bytes = line.as_bytes();
        let separated = !self.whole_word
            || end == 0
            || !char_after(bytes, end).is_some_and(is_word_char)
            || !char_before(bytes, end).is_some_and(is_word_char);
        separated.then_some(end)
    }
}
