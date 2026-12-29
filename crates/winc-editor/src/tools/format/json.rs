//! 流式 RFC 8259 JSON 格式化器：单遍状态机按块处理任意大小的 JSON（16 MiB、100 MiB、
//! 甚至 1 GiB），内存占用仅与嵌套深度成正比（数 KiB），不解析 DOM/AST、不改变数字精度与
//! 字符串转义，并精确检测内容是否变化。

use std::io::{self, Write};

use winc_i18n::t;

use super::FormatError;

/// 最大嵌套深度（防止畸形输入耗尽内存）。
const MAX_DEPTH: usize = 8192;
/// 跳过空白时在栈上保留的最大字节数，用于无分配比对输入与输出空白是否一致。
const WS_BUF: usize = 128;

/// 流式 JSON 格式化的排版选项。
#[derive(Debug, Clone, Copy)]
pub struct JsonFormatOptions<'a> {
    /// 单层缩进字符串（如 `"  "`、`"    "` 或 `"\t"`）。
    pub indent: &'a str,
    /// 换行符（`"\n"` 或 `"\r\n"`）。
    pub newline: &'a str,
    /// 是否压缩为单行无多余空白的 JSON。
    pub compact: bool,
}

/// 流式 JSON 格式化的统计结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonFormatSummary {
    /// 输出与输入是否不同；为 `false` 时文档已符合格式，无需替换。
    pub changed: bool,
    /// 格式化后的总行数。
    pub lines: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Object,
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumState {
    AfterMinus,
    AfterZero,
    InInt,
    AfterDot,
    InFrac,
    AfterExp,
    AfterExpSign,
    InExp,
}

impl NumState {
    fn accepting(self) -> bool {
        matches!(
            self,
            NumState::AfterZero | NumState::InInt | NumState::InFrac | NumState::InExp
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    ExpectValue,
    AfterObjectOpen,
    ExpectKey,
    ExpectColon,
    AfterArrayOpen,
    ExpectValueInArray,
    AfterValue,
    InString {
        is_key: bool,
        escaped: bool,
        unicode_left: u8,
    },
    InNumber(NumState),
    InLiteral {
        expected: &'static [u8],
        pos: usize,
    },
}

/// 推送式流式 JSON 格式化器：逐块喂入字节（[`Self::push`]），结束时调用 [`Self::finish`]。
pub struct JsonStreamFormatter<'a, W: Write> {
    out: W,
    indent: &'a [u8],
    newline: &'a [u8],
    compact: bool,
    state: State,
    stack: Vec<Container>,
    /// 是否尚未读完开头的 3 字节 UTF-8 BOM。
    bom_pos: u8,
    saw_root: bool,
    changed: bool,
    lines: u64,
    /// 当前输入位置（1 起始），用于语法错误提示。
    line: u64,
    col: u64,
    /// 上一个 token 与当前 token 之间跳过的原始空白，用于 O(1) 判断是否变化。
    ws: [u8; WS_BUF],
    ws_len: usize,
    ws_overflow: bool,
}

impl<'a, W: Write> JsonStreamFormatter<'a, W> {
    /// 创建流式格式化器，将结果写入 `out`。
    pub fn new(out: W, options: JsonFormatOptions<'a>) -> Self {
        Self {
            out,
            indent: options.indent.as_bytes(),
            newline: options.newline.as_bytes(),
            compact: options.compact,
            state: State::ExpectValue,
            stack: Vec::with_capacity(32),
            bom_pos: 0,
            saw_root: false,
            changed: false,
            lines: 0,
            line: 1,
            col: 1,
            ws: [0; WS_BUF],
            ws_len: 0,
            ws_overflow: false,
        }
    }

    /// 喂入一块 JSON 字节。
    ///
    /// # Errors
    ///
    /// 遇到非法 JSON 语法、嵌套深度超出上限或底层写入失败时返回 [`FormatError::Failed`]。
    pub fn push(&mut self, mut chunk: &[u8]) -> Result<(), FormatError> {
        // 跳过可选的 UTF-8 BOM（EF BB BF）。
        if self.bom_pos < 3 {
            const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
            while !chunk.is_empty() && (self.bom_pos as usize) < 3 {
                if chunk[0] == BOM[self.bom_pos as usize] {
                    self.bom_pos += 1;
                    chunk = &chunk[1..];
                } else if self.bom_pos == 0 {
                    self.bom_pos = 3;
                } else {
                    return Err(self.syntax_error());
                }
            }
        }

        let mut i = 0;
        while i < chunk.len() {
            // 字符串主体快路径：整段扫描到下一个 `"`、`\` 或控制字符，一次写入，大幅提升吞吐。
            if let State::InString {
                is_key,
                escaped: false,
                unicode_left: 0,
            } = self.state
            {
                let start = i;
                while i < chunk.len() {
                    let b = chunk[i];
                    if b == b'"' || b == b'\\' || b < 0x20 {
                        break;
                    }
                    i += 1;
                }
                if i > start {
                    self.write_all(&chunk[start..i])?;
                    self.col += (i - start) as u64;
                }
                if i >= chunk.len() {
                    break;
                }
                let b = chunk[i];
                i += 1;
                self.col += 1;
                if b == b'"' {
                    self.write_all(b"\"")?;
                    self.state = if is_key {
                        State::ExpectColon
                    } else {
                        State::AfterValue
                    };
                } else if b == b'\\' {
                    self.write_all(b"\\")?;
                    self.state = State::InString {
                        is_key,
                        escaped: true,
                        unicode_left: 0,
                    };
                } else {
                    return Err(self.syntax_error());
                }
                continue;
            }

            let b = chunk[i];
            i += 1;
            self.step(b)?;
        }
        Ok(())
    }

    /// 结束输入，校验完整性、刷出尾换行并返回底层写入器与统计信息。
    ///
    /// # Errors
    ///
    /// 输入不完整、存在未闭合容器或底层写入/刷盘失败时返回 [`FormatError::Failed`]。
    pub fn finish(mut self) -> Result<(W, JsonFormatSummary), FormatError> {
        if self.bom_pos > 0 && self.bom_pos < 3 {
            return Err(self.syntax_error());
        }
        match self.state {
            State::InNumber(ns) if ns.accepting() => {
                self.state = State::AfterValue;
            }
            State::AfterValue => {}
            _ => return Err(self.syntax_error()),
        }
        if !self.stack.is_empty() || !self.saw_root {
            return Err(self.syntax_error());
        }
        self.emit_ws_matches_newline()?;
        self.out.flush().map_err(io_err)?;
        Ok((
            self.out,
            JsonFormatSummary {
                changed: self.changed,
                lines: self.lines,
            },
        ))
    }

    fn step(&mut self, b: u8) -> Result<(), FormatError> {
        match self.state {
            State::InString {
                is_key,
                escaped,
                unicode_left,
            } => {
                self.advance_pos(b);
                if unicode_left > 0 {
                    if !b.is_ascii_hexdigit() {
                        return Err(self.syntax_error());
                    }
                    self.write_all(&[b])?;
                    self.state = State::InString {
                        is_key,
                        escaped: false,
                        unicode_left: unicode_left - 1,
                    };
                    return Ok(());
                }
                if escaped {
                    match b {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                            self.write_all(&[b])?;
                            self.state = State::InString {
                                is_key,
                                escaped: false,
                                unicode_left: 0,
                            };
                        }
                        b'u' => {
                            self.write_all(b"u")?;
                            self.state = State::InString {
                                is_key,
                                escaped: false,
                                unicode_left: 4,
                            };
                        }
                        _ => return Err(self.syntax_error()),
                    }
                    return Ok(());
                }
                // 正常非转义字符由 `push` 快路径处理；此处兜底单字节调用。
                if b < 0x20 {
                    return Err(self.syntax_error());
                }
                self.write_all(&[b])?;
                if b == b'"' {
                    self.state = if is_key {
                        State::ExpectColon
                    } else {
                        State::AfterValue
                    };
                } else if b == b'\\' {
                    self.state = State::InString {
                        is_key,
                        escaped: true,
                        unicode_left: 0,
                    };
                }
                Ok(())
            }
            State::InNumber(ns) => {
                let next = match (ns, b) {
                    (NumState::AfterMinus, b'0') => Some(NumState::AfterZero),
                    (NumState::AfterMinus, b'1'..=b'9') => Some(NumState::InInt),
                    (NumState::InInt, b'0'..=b'9') => Some(NumState::InInt),
                    (NumState::AfterZero | NumState::InInt, b'.') => Some(NumState::AfterDot),
                    (NumState::AfterDot | NumState::InFrac, b'0'..=b'9') => Some(NumState::InFrac),
                    (NumState::AfterZero | NumState::InInt | NumState::InFrac, b'e' | b'E') => {
                        Some(NumState::AfterExp)
                    }
                    (NumState::AfterExp, b'+' | b'-') => Some(NumState::AfterExpSign),
                    (
                        NumState::AfterExp | NumState::AfterExpSign | NumState::InExp,
                        b'0'..=b'9',
                    ) => Some(NumState::InExp),
                    _ => None,
                };
                if let Some(next) = next {
                    self.advance_pos(b);
                    self.write_all(&[b])?;
                    self.state = State::InNumber(next);
                    return Ok(());
                }
                if !ns.accepting() {
                    return Err(self.syntax_error());
                }
                self.state = State::AfterValue;
                self.step(b)
            }
            State::InLiteral { expected, pos } => {
                if b != expected[pos] {
                    return Err(self.syntax_error());
                }
                self.advance_pos(b);
                self.write_all(&[b])?;
                if pos + 1 == expected.len() {
                    self.state = State::AfterValue;
                } else {
                    self.state = State::InLiteral {
                        expected,
                        pos: pos + 1,
                    };
                }
                Ok(())
            }
            _ => {
                if is_json_ws(b) {
                    self.record_ws(b);
                    self.advance_pos(b);
                    return Ok(());
                }
                self.step_structural(b)
            }
        }
    }

    fn step_structural(&mut self, b: u8) -> Result<(), FormatError> {
        match self.state {
            State::ExpectValue => {
                if self.saw_root && self.stack.is_empty() {
                    return Err(self.syntax_error());
                }
                if self.saw_root {
                    // 在对象冒号之后，美化模式由 `ExpectColon` 输出单个空格，压缩模式不加空格。
                    self.finish_ws_expect(if self.compact { b"" } else { b" " });
                } else {
                    self.finish_ws_expect(b"");
                    self.saw_root = true;
                }
                self.start_value(b)
            }
            State::AfterArrayOpen => {
                if b == b']' {
                    self.finish_ws_expect(b"");
                    self.stack.pop();
                    self.advance_pos(b);
                    self.write_all(b"]")?;
                    self.state = State::AfterValue;
                    return Ok(());
                }
                self.emit_newline_indent(self.stack.len())?;
                self.start_value(b)
            }
            State::ExpectValueInArray => {
                self.emit_newline_indent(self.stack.len())?;
                self.start_value(b)
            }
            State::AfterObjectOpen => {
                if b == b'}' {
                    self.finish_ws_expect(b"");
                    self.stack.pop();
                    self.advance_pos(b);
                    self.write_all(b"}")?;
                    self.state = State::AfterValue;
                    return Ok(());
                }
                if b != b'"' {
                    return Err(self.syntax_error());
                }
                self.emit_newline_indent(self.stack.len())?;
                self.advance_pos(b);
                self.write_all(b"\"")?;
                self.state = State::InString {
                    is_key: true,
                    escaped: false,
                    unicode_left: 0,
                };
                Ok(())
            }
            State::ExpectKey => {
                if b != b'"' {
                    return Err(self.syntax_error());
                }
                self.emit_newline_indent(self.stack.len())?;
                self.advance_pos(b);
                self.write_all(b"\"")?;
                self.state = State::InString {
                    is_key: true,
                    escaped: false,
                    unicode_left: 0,
                };
                Ok(())
            }
            State::ExpectColon => {
                if b != b':' {
                    return Err(self.syntax_error());
                }
                self.finish_ws_expect(b"");
                self.advance_pos(b);
                self.write_all(if self.compact { b":" } else { b": " })?;
                self.state = State::ExpectValue;
                Ok(())
            }
            State::AfterValue => match (b, self.stack.last().copied()) {
                (b',', Some(Container::Object)) => {
                    self.finish_ws_expect(b"");
                    self.advance_pos(b);
                    self.write_all(b",")?;
                    self.state = State::ExpectKey;
                    Ok(())
                }
                (b',', Some(Container::Array)) => {
                    self.finish_ws_expect(b"");
                    self.advance_pos(b);
                    self.write_all(b",")?;
                    self.state = State::ExpectValueInArray;
                    Ok(())
                }
                (b'}', Some(Container::Object)) => {
                    self.stack.pop();
                    self.emit_newline_indent(self.stack.len())?;
                    self.advance_pos(b);
                    self.write_all(b"}")?;
                    self.state = State::AfterValue;
                    Ok(())
                }
                (b']', Some(Container::Array)) => {
                    self.stack.pop();
                    self.emit_newline_indent(self.stack.len())?;
                    self.advance_pos(b);
                    self.write_all(b"]")?;
                    self.state = State::AfterValue;
                    Ok(())
                }
                _ => Err(self.syntax_error()),
            },
            _ => Err(self.syntax_error()),
        }
    }

    fn start_value(&mut self, b: u8) -> Result<(), FormatError> {
        self.advance_pos(b);
        match b {
            b'{' => {
                if self.stack.len() >= MAX_DEPTH {
                    return Err(FormatError::Failed(
                        t!("format-json-depth-limit").to_owned(),
                    ));
                }
                self.stack.push(Container::Object);
                self.write_all(b"{")?;
                self.state = State::AfterObjectOpen;
            }
            b'[' => {
                if self.stack.len() >= MAX_DEPTH {
                    return Err(FormatError::Failed(
                        t!("format-json-depth-limit").to_owned(),
                    ));
                }
                self.stack.push(Container::Array);
                self.write_all(b"[")?;
                self.state = State::AfterArrayOpen;
            }
            b'"' => {
                self.write_all(b"\"")?;
                self.state = State::InString {
                    is_key: false,
                    escaped: false,
                    unicode_left: 0,
                };
            }
            b'-' => {
                self.write_all(b"-")?;
                self.state = State::InNumber(NumState::AfterMinus);
            }
            b'0' => {
                self.write_all(b"0")?;
                self.state = State::InNumber(NumState::AfterZero);
            }
            b'1'..=b'9' => {
                self.write_all(&[b])?;
                self.state = State::InNumber(NumState::InInt);
            }
            b't' => {
                self.write_all(b"t")?;
                self.state = State::InLiteral {
                    expected: b"true",
                    pos: 1,
                };
            }
            b'f' => {
                self.write_all(b"f")?;
                self.state = State::InLiteral {
                    expected: b"false",
                    pos: 1,
                };
            }
            b'n' => {
                self.write_all(b"n")?;
                self.state = State::InLiteral {
                    expected: b"null",
                    pos: 1,
                };
            }
            _ => return Err(self.syntax_error()),
        }
        Ok(())
    }

    fn record_ws(&mut self, b: u8) {
        if self.ws_len < WS_BUF {
            self.ws[self.ws_len] = b;
            self.ws_len += 1;
        } else {
            self.ws_overflow = true;
        }
    }

    fn finish_ws_expect(&mut self, expected: &[u8]) {
        if !self.changed && (self.ws_overflow || &self.ws[..self.ws_len] != expected) {
            self.changed = true;
        }
        self.ws_len = 0;
        self.ws_overflow = false;
    }

    fn emit_newline_indent(&mut self, depth: usize) -> Result<(), FormatError> {
        if self.compact {
            self.finish_ws_expect(b"");
            return Ok(());
        }
        if !self.changed {
            let expected_len = self.newline.len() + self.indent.len() * depth;
            let matches = !self.ws_overflow
                && self.ws_len == expected_len
                && self.ws[..self.newline.len()] == *self.newline
                && self.ws[self.newline.len()..self.ws_len]
                    .chunks_exact(self.indent.len().max(1))
                    .all(|chunk| self.indent.is_empty() || chunk == self.indent);
            if !matches {
                self.changed = true;
            }
        }
        self.ws_len = 0;
        self.ws_overflow = false;
        self.write_all(self.newline)?;
        self.lines += 1;
        for _ in 0..depth {
            self.write_all(self.indent)?;
        }
        Ok(())
    }

    fn emit_ws_matches_newline(&mut self) -> Result<(), FormatError> {
        if self.compact {
            self.finish_ws_expect(b"");
            self.lines = 1;
            return Ok(());
        }
        let newline = self.newline;
        self.finish_ws_expect(newline);
        self.write_all(newline)?;
        self.lines += 1;
        Ok(())
    }

    fn advance_pos(&mut self, b: u8) {
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), FormatError> {
        self.out.write_all(bytes).map_err(io_err)
    }

    fn syntax_error(&self) -> FormatError {
        FormatError::Failed(t!(
            "format-json-syntax-error",
            line = self.line,
            column = self.col
        ))
    }
}

fn is_json_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn io_err(e: io::Error) -> FormatError {
    FormatError::Failed(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::large::LargeText;
    use crate::tools::format::Cancel;
    use std::io::Write;

    fn run_chunks(
        input: &[u8],
        chunk_size: usize,
        compact: bool,
    ) -> Result<(String, JsonFormatSummary), FormatError> {
        let mut fmt = JsonStreamFormatter::new(
            Vec::new(),
            JsonFormatOptions {
                indent: "  ",
                newline: "\n",
                compact,
            },
        );
        for chunk in input.chunks(chunk_size) {
            fmt.push(chunk)?;
        }
        let (out, summary) = fmt.finish()?;
        Ok((String::from_utf8(out).expect("utf8"), summary))
    }

    #[test]
    fn streaming_matches_chunk_boundaries_and_detects_noop() {
        let input = concat!(
            "\u{feff}",
            r#"{"empty":{},"arr":[],"nums":[0,-0.25,1e+10,-3.14E-2],"lit":[true,false,null],"#,
            r#""str":"a\"b\\c\u4e2d\n","nested":{"k":[1,{"x":"中文"}]}}"#,
        );
        let expected = concat!(
            "{\n",
            "  \"empty\": {},\n",
            "  \"arr\": [],\n",
            "  \"nums\": [\n",
            "    0,\n",
            "    -0.25,\n",
            "    1e+10,\n",
            "    -3.14E-2\n",
            "  ],\n",
            "  \"lit\": [\n",
            "    true,\n",
            "    false,\n",
            "    null\n",
            "  ],\n",
            "  \"str\": \"a\\\"b\\\\c\\u4e2d\\n\",\n",
            "  \"nested\": {\n",
            "    \"k\": [\n",
            "      1,\n",
            "      {\n",
            "        \"x\": \"中文\"\n",
            "      }\n",
            "    ]\n",
            "  }\n",
            "}\n",
        );

        let (whole, s1) = run_chunks(input.as_bytes(), input.len(), false).expect("whole");
        let (byte_by_byte, s2) = run_chunks(input.as_bytes(), 1, false).expect("1-byte");
        assert_eq!(whole, expected);
        assert_eq!(byte_by_byte, expected);
        assert!(s1.changed);
        assert!(s2.changed);
        assert_eq!(s1.lines, expected.lines().count() as u64);

        let (again, s3) = run_chunks(expected.as_bytes(), 7, false).expect("idempotent");
        assert_eq!(again, expected);
        assert!(!s3.changed);

        // 压缩模式同样支持任意分块且幂等。
        let expected_compact = input.trim_start_matches('\u{feff}');
        let (compact, sc) = run_chunks(expected.as_bytes(), 5, true).expect("compact");
        assert_eq!(compact, expected_compact);
        assert!(sc.changed);
        let (compact_again, sc2) = run_chunks(compact.as_bytes(), 3, true).expect("compact noop");
        assert_eq!(compact_again, expected_compact);
        assert!(!sc2.changed);
    }

    #[test]
    fn rejects_invalid_json_and_depth_limit() {
        let invalid = [
            "",
            "   ",
            r#"{"a": 1,}"#,
            "[1, 2,]",
            "01",
            "-01",
            "1.",
            "1e",
            "\"raw\nnewline\"",
            "\"\\u123g\"",
            "true false",
            r#"{"a": tru}"#,
            r#"{"a""#,
        ];
        for case in invalid {
            assert!(
                run_chunks(case.as_bytes(), 3, false).is_err(),
                "expected error for {case:?}"
            );
        }

        let deep = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        assert!(run_chunks(deep.as_bytes(), 64, false).is_err());
    }

    #[test]
    fn large_text_formats_overlong_minified_json_and_unlocks() {
        let path = std::env::temp_dir().join(format!(
            "winc-large-json-format-test-{}.json",
            std::process::id()
        ));
        {
            let mut file = std::fs::File::create(&path).expect("create");
            file.write_all(b"{\"items\":[").expect("write");
            for i in 0..200 {
                if i > 0 {
                    file.write_all(b",").expect("write");
                }
                write!(file, "{{\"id\":{i},\"name\":\"item-{i}\",\"ok\":true}}").expect("write");
            }
            file.write_all(b"]}").expect("write");
        }

        let file = std::fs::File::open(&path).expect("open");
        let large = LargeText::open_with_cap(file, 1024).expect("large open");
        assert!(large.has_overlong_lines());

        let (formatted, lines) = large
            .format_json("  ", "\n", &Cancel::default())
            .expect("format")
            .expect("changed");
        assert!(!formatted.has_overlong_lines());
        assert!(lines > 1_000);
        assert!(!formatted.original_changed());

        // 幂等性：再次格式化返回 None（无改动）。
        assert!(
            formatted
                .format_json("  ", "\n", &Cancel::default())
                .expect("second format")
                .is_none()
        );

        // 原文件被外部改写后，保留的 decoded_from 仍能检出冲突。
        std::fs::write(&path, b"{}").expect("overwrite");
        assert!(formatted.original_changed());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn large_text_streaming_transforms_preserve_content_and_idempotency() {
        use winc_core::LineEnding;

        let path = std::env::temp_dir().join(format!(
            "winc-large-transforms-test-{}.txt",
            std::process::id()
        ));
        std::fs::write(&path, "    a  \t\n\tb   \r\n  c\t\n").expect("write");
        let large = LargeText::open(std::fs::File::open(&path).expect("open")).expect("large");
        let cancel = Cancel::default();

        // 1. 删除行尾空白
        let trimmed = large
            .trim_trailing_whitespace(&cancel)
            .expect("trim")
            .expect("changed");
        let mut out = Vec::new();
        trimmed.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"    a\n\tb\r\n  c\n");
        assert!(
            trimmed
                .trim_trailing_whitespace(&cancel)
                .expect("trim noop")
                .is_none()
        );

        // 2. 换行符转换（统一为 CRLF 再转回 LF）
        let crlf = trimmed
            .convert_line_endings(LineEnding::CrLf, &cancel)
            .expect("crlf")
            .expect("changed");
        out.clear();
        crlf.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"    a\r\n\tb\r\n  c\r\n");
        assert!(
            crlf.convert_line_endings(LineEnding::CrLf, &cancel)
                .expect("crlf noop")
                .is_none()
        );

        let lf = crlf
            .convert_line_endings(LineEnding::Lf, &cancel)
            .expect("lf")
            .expect("changed");
        out.clear();
        lf.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"    a\n\tb\n  c\n");

        // 3. 缩进转换（空格 ↔ Tab）
        let tabs = lf
            .convert_indentation(true, 4, &cancel)
            .expect("to tabs")
            .expect("changed");
        out.clear();
        tabs.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"\ta\n\tb\n  c\n");
        assert!(
            tabs.convert_indentation(true, 4, &cancel)
                .expect("tabs noop")
                .is_none()
        );

        let spaces = tabs
            .convert_indentation(false, 4, &cancel)
            .expect("to spaces")
            .expect("changed");
        out.clear();
        spaces.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"    a\n    b\n  c\n");

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn external_formatter_streams_large_file_stdin_and_temp_file() {
        use crate::tools::format::{Formatter, LargeJob, Plan};
        use std::time::Duration;
        use winc_core::LineEnding;

        let path =
            std::env::temp_dir().join(format!("winc-large-ext-fmt-{}.txt", std::process::id()));
        std::fs::write(&path, "hello world\nsecond line\n").expect("write");
        let large = LargeText::open(std::fs::File::open(&path).expect("open")).expect("large");
        let formatter = Formatter::default();
        let lang = winc_syntax::languages()
            .iter()
            .copied()
            .find(|l| l.id == "rust")
            .expect("rust lang");

        // stdin/stdout 外部工具：把小写转大写，验证流式输出并统一转换为 CRLF。
        let plan = Plan::new(lang, &path, None, Some("sh -c 'tr a-z A-Z'")).expect("plan");
        let res = formatter
            .run_large(
                LargeJob {
                    plan: plan.clone(),
                    text: large.try_clone().expect("clone"),
                    line_ending: LineEnding::CrLf,
                    timeout: Duration::from_secs(10),
                },
                &Cancel::default(),
            )
            .expect("run_large stdin")
            .expect("changed");
        let mut out = Vec::new();
        res.text.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"HELLO WORLD\r\nSECOND LINE\r\n");
        assert_eq!(res.lines, 2);

        // 幂等性：输出与输入完全一致时返回 None，不误标脏。
        assert!(
            formatter
                .run_large(
                    LargeJob {
                        plan,
                        text: res.text,
                        line_ending: LineEnding::CrLf,
                        timeout: Duration::from_secs(10),
                    },
                    &Cancel::default(),
                )
                .expect("run_large noop")
                .is_none()
        );

        // {file} 命令处理副本：原地改写时结果取自副本，只打印处理情况时内容不变。
        for (command, expected) in [
            (
                "sh -c 'tr a-z A-Z < \"$1\" > \"$1.out\" && mv \"$1.out\" \"$1\"; echo ok' _ {file}",
                Some("HELLO WORLD\nSECOND LINE\n"),
            ),
            ("sh -c 'echo ok' _ {file}", None),
        ] {
            let job = LargeJob {
                plan: Plan::new(lang, &path, None, Some(command)).expect("plan file"),
                text: large.try_clone().expect("clone"),
                line_ending: LineEnding::Lf,
                timeout: Duration::from_secs(10),
            };
            let res = formatter.run_large(job, &Cancel::default());
            let out = res.expect("run_large file").map(|res| {
                let mut out = Vec::new();
                res.text.write_to(&mut out).expect("write_to");
                String::from_utf8(out).expect("utf8")
            });
            assert_eq!(out.as_deref(), expected, "{command}");
            let original = std::fs::read(&path).expect("original intact");
            assert_eq!(original, b"hello world\nsecond line\n", "{command}");
        }

        // {temp-file} 就地临时文件外部工具：验证不改原文件、流式读回结果。
        let plan_temp = Plan::new(
            lang,
            &path,
            None,
            Some("sh -c 'tr a-z A-Z < \"$1\" > \"$1.out\" && mv \"$1.out\" \"$1\"' _ {temp-file}"),
        )
        .expect("plan temp");
        let res_temp = formatter
            .run_large(
                LargeJob {
                    plan: plan_temp,
                    text: large,
                    line_ending: LineEnding::Lf,
                    timeout: Duration::from_secs(10),
                },
                &Cancel::default(),
            )
            .expect("run_large temp")
            .expect("changed");
        out.clear();
        res_temp.text.write_to(&mut out).expect("write_to");
        assert_eq!(out, b"HELLO WORLD\nSECOND LINE\n");
        assert_eq!(
            std::fs::read(&path).expect("original intact"),
            b"hello world\nsecond line\n"
        );
        let _ = std::fs::remove_file(&path);
    }
}
