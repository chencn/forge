//! 带位置的宽容 JSONC 读取，供清单诊断与补全定位键和值。
//!
//! 输入可能正在编辑：缺少引号、冒号或括号时尽量读出已有部分，不报告错误。

/// 嵌套层数上限，超出后其余文字不再读取。
const MAX_DEPTH: usize = 128;

/// 一个值及其在文本中的字节范围。
#[derive(Debug)]
pub(crate) struct Node {
    /// 起始字节位置。
    pub start: usize,
    /// 结束字节位置，不含。
    pub end: usize,
    /// 值的内容。
    pub value: Value,
}

/// 值的内容。
#[derive(Debug)]
pub(crate) enum Value {
    /// 对象的成员，以及是否有结尾的 `}`。
    Object(Vec<Member>, bool),
    /// 数组的元素，以及是否有结尾的 `]`。
    Array(Vec<Node>, bool),
    /// 解码后的字符串，以及是否有结尾引号。
    String(String, bool),
    /// 数字、`true`、`false`、`null` 或无法识别的词。
    Word,
}

/// 对象中的一个成员。
#[derive(Debug)]
pub(crate) struct Member {
    /// 解码后的键。
    pub key: String,
    /// 键的起始字节位置，带引号时含引号。
    pub key_start: usize,
    /// 键的结束字节位置，不含。
    pub key_end: usize,
    /// 键是否写在引号中，以及是否有结尾引号。
    pub quoted: Option<bool>,
    /// 冒号的字节位置。
    pub colon: Option<usize>,
    /// 冒号后的值。
    pub value: Option<Node>,
}

/// 值的种类，供结构说明判断类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// 对象。
    Object,
    /// 数组。
    Array,
    /// 字符串。
    String,
    /// 数字。
    Number,
    /// 布尔值。
    Boolean,
    /// `null`。
    Null,
    /// 无法识别的词。
    Unknown,
}

impl Node {
    /// 是对象时返回成员。
    pub fn members(&self) -> Option<&[Member]> {
        match &self.value {
            Value::Object(members, _) => Some(members),
            _ => None,
        }
    }

    /// 是数组时返回元素。
    pub fn items(&self) -> Option<&[Node]> {
        match &self.value {
            Value::Array(items, _) => Some(items),
            _ => None,
        }
    }

    /// 是字符串时返回解码后的文字。
    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::String(text, _) => Some(text),
            _ => None,
        }
    }

    /// 是对象时返回键为 `key` 的最后一个成员，与读取清单时重复键的取舍一致。
    pub fn member(&self, key: &str) -> Option<&Member> {
        self.members()?
            .iter()
            .rev()
            .find(|member| member.key == key)
    }

    /// 返回键为 `key` 的成员的值。
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.member(key)?.value.as_ref()
    }

    /// `offset` 是否落在值的内部，可以在此处编辑这个值。
    ///
    /// 字符串与容器要求在开头的引号或括号之后，未结束时文字末尾也算在内。
    pub fn contains(&self, offset: usize) -> bool {
        match &self.value {
            Value::Word => self.start <= offset && offset <= self.end,
            Value::String(_, closed) | Value::Object(_, closed) | Value::Array(_, closed) => {
                self.start < offset && (offset < self.end || (!closed && offset == self.end))
            }
        }
    }
}

impl Member {
    /// `offset` 是否落在键的内部。
    pub fn key_contains(&self, offset: usize) -> bool {
        match self.quoted {
            Some(closed) => {
                self.key_start < offset
                    && (offset < self.key_end || (!closed && offset == self.key_end))
            }
            None => self.key_start <= offset && offset <= self.key_end,
        }
    }
}

/// 读取文本中的第一个值，没有值时返回 `None`。
pub(crate) fn parse(text: &str) -> Option<Node> {
    let mut reader = Reader { text, pos: 0 };
    reader.skip_trivia();
    reader.value(0)
}

struct Reader<'a> {
    text: &'a str,
    pos: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    /// 跳过一个字符，已在末尾时不动。
    fn bump(&mut self) {
        self.pos += self.text[self.pos..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
    }

    fn skip_trivia(&mut self) {
        let bytes = self.text.as_bytes();
        loop {
            if self.text[self.pos..].starts_with('\u{feff}') {
                self.pos += '\u{feff}'.len_utf8();
            } else if bytes.get(self.pos).is_some_and(u8::is_ascii_whitespace) {
                self.pos += 1;
            } else if self.text[self.pos..].starts_with("//") {
                self.pos = self.text[self.pos..]
                    .find('\n')
                    .map_or(self.text.len(), |at| self.pos + at);
            } else if self.text[self.pos..].starts_with("/*") {
                self.pos = self.text[self.pos + 2..]
                    .find("*/")
                    .map_or(self.text.len(), |at| self.pos + 2 + at + 2);
            } else {
                return;
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            self.pos = self.text.len();
            return None;
        }
        match self.peek()? {
            b'{' => Some(self.object(depth)),
            b'[' => Some(self.array(depth)),
            b'"' => {
                let start = self.pos;
                let (text, closed) = self.string();
                Some(Node {
                    start,
                    end: self.pos,
                    value: Value::String(text, closed),
                })
            }
            b',' | b':' | b'}' | b']' => None,
            _ => {
                let start = self.pos;
                let empty = self.word().is_empty();
                (!empty).then_some(Node {
                    start,
                    end: self.pos,
                    value: Value::Word,
                })
            }
        }
    }

    fn word(&mut self) -> &str {
        let start = self.pos;
        let rest = &self.text[start..];
        let len = rest
            .find(|c: char| c.is_ascii_whitespace() || ",:{}[]\"/".contains(c))
            .unwrap_or(rest.len());
        self.pos += len;
        &self.text[start..self.pos]
    }

    fn object(&mut self, depth: usize) -> Node {
        let start = self.pos;
        self.pos += 1;
        let mut members = Vec::new();
        let mut closed = false;
        loop {
            self.skip_trivia();
            let Some(byte) = self.peek() else { break };
            match byte {
                b'}' => {
                    self.pos += 1;
                    closed = true;
                    break;
                }
                b']' => break,
                b',' | b':' => self.pos += 1,
                b'{' | b'[' => {
                    self.value(depth + 1);
                }
                _ => {
                    let before = self.pos;
                    let member = self.member(depth);
                    if self.pos == before {
                        self.bump();
                    } else {
                        members.push(member);
                    }
                }
            }
        }
        Node {
            start,
            end: self.pos,
            value: Value::Object(members, closed),
        }
    }

    fn member(&mut self, depth: usize) -> Member {
        let key_start = self.pos;
        let (key, quoted) = if self.peek() == Some(b'"') {
            let (key, closed) = self.string();
            (key, Some(closed))
        } else {
            (self.word().to_owned(), None)
        };
        let key_end = self.pos;
        let mut member = Member {
            key,
            key_start,
            key_end,
            quoted,
            colon: None,
            value: None,
        };
        self.skip_trivia();
        if self.peek() == Some(b':') {
            member.colon = Some(self.pos);
            self.pos += 1;
            self.skip_trivia();
            member.value = self.value(depth + 1);
        }
        member
    }

    fn array(&mut self, depth: usize) -> Node {
        let start = self.pos;
        self.pos += 1;
        let mut items = Vec::new();
        let mut closed = false;
        loop {
            self.skip_trivia();
            let Some(byte) = self.peek() else { break };
            match byte {
                b']' => {
                    self.pos += 1;
                    closed = true;
                    break;
                }
                b'}' => break,
                b',' | b':' => self.pos += 1,
                _ => match self.value(depth + 1) {
                    Some(item) => items.push(item),
                    None => self.bump(),
                },
            }
        }
        Node {
            start,
            end: self.pos,
            value: Value::Array(items, closed),
        }
    }

    /// 读取从引号开始的字符串，未结束的字符串在行尾或文字末尾结束。
    fn string(&mut self) -> (String, bool) {
        self.pos += 1;
        let mut out = String::new();
        let mut chars = self.text[self.pos..].char_indices();
        let base = self.pos;
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => {
                    self.pos = base + at + 1;
                    return (out, true);
                }
                '\n' | '\r' => {
                    self.pos = base + at;
                    return (out, false);
                }
                '\\' => match chars.next() {
                    Some((_, 'n')) => out.push('\n'),
                    Some((_, 't')) => out.push('\t'),
                    Some((_, 'r')) => out.push('\r'),
                    Some((_, 'b')) => out.push('\u{8}'),
                    Some((_, 'f')) => out.push('\u{c}'),
                    Some((at, 'u')) => {
                        let hex = self.text.get(base + at + 1..base + at + 5);
                        let code = hex.and_then(|hex| u32::from_str_radix(hex, 16).ok());
                        if let Some(code) = code {
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                            for _ in 0..4 {
                                chars.next();
                            }
                        }
                    }
                    Some((at, '\n' | '\r')) => {
                        self.pos = base + at;
                        return (out, false);
                    }
                    Some((_, other)) => out.push(other),
                    None => break,
                },
                other => out.push(other),
            }
        }
        self.pos = self.text.len();
        (out, false)
    }
}
