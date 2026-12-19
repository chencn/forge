//! 校验消息后按需遍历片段，数组元素和数值不分配中间节点。

use std::borrow::Cow;
use std::fmt::Write as _;

/// 借用消息缓冲区中的一个完整 JSON 值。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Value<'a>(
    /// 包含外层定界符的值原文。
    pub &'a str,
);

impl<'a> Value<'a> {
    /// 校验完整的 JSON 文本。只允许值前后的 JSON 空白，正文有多余内容时返回 `None`。
    #[cfg(test)]
    pub fn parse(input: &'a str) -> Option<Self> {
        Self::parse_fields(input, |_, _| {})
    }

    /// 校验完整的 JSON 文本，同时按出现顺序交出顶层对象的字段原文。
    pub fn parse_fields(input: &'a str, field: impl FnMut(Self, Self)) -> Option<Self> {
        let mut rest = input;
        let value = take_with_fields(&mut rest, 0, field)?;
        rest.trim_start_matches([' ', '\t', '\r', '\n'])
            .is_empty()
            .then_some(value)
    }

    /// 按名称查找对象中的字段。不是对象或缺少该字段时返回 `None`。
    pub fn field(self, name: &str) -> Option<Self> {
        let mut rest = self.0.strip_prefix('{')?;
        loop {
            let key = take(&mut rest, 0)?.string()?;
            rest = rest
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(':')?;
            let value = take(&mut rest, 0)?;
            if key == name {
                return Some(value);
            }
            rest = rest
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(',')?;
        }
    }

    /// 依次返回数组元素所占的原文片段。不是数组时返回 `None`。
    pub fn array(self) -> Option<impl Iterator<Item = Self> + 'a> {
        let mut rest = self.0.strip_prefix('[')?;
        Some(std::iter::from_fn(move || {
            let value = take(&mut rest, 0)?;
            rest = rest
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(',')
                .unwrap_or("");
            Some(value)
        }))
    }

    /// 依次返回对象中字段名与字段值的原文。
    pub fn object(self) -> Option<impl Iterator<Item = (Self, Self)> + 'a> {
        let mut rest = self.0.strip_prefix('{')?;
        Some(std::iter::from_fn(move || {
            let key = take(&mut rest, 0)?;
            rest = rest
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(':')?;
            let value = take(&mut rest, 0)?;
            rest = rest
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .strip_prefix(',')
                .unwrap_or("");
            Some((key, value))
        }))
    }

    /// 解出字符串内容。无转义时借用原文字节，有转义时分配字符串。
    pub fn string(self) -> Option<Cow<'a, str>> {
        let body = self.0.strip_prefix('"')?.strip_suffix('"')?;
        let Some(first) = body.find('\\') else {
            return Some(Cow::Borrowed(body));
        };
        let mut out = String::with_capacity(body.len());
        out.push_str(&body[..first]);
        let mut rest = &body[first..];
        while let Some(escape) = rest.strip_prefix('\\') {
            rest = escape;
            out.push(unescape(&mut rest)?);
            // 转义解码后继续复制下一段原文。
            let next = rest.find('\\').unwrap_or(rest.len());
            out.push_str(&rest[..next]);
            rest = &rest[next..];
        }
        Some(Cow::Owned(out))
    }

    /// 解出字符串内容，供结果在消息缓冲区释放后继续使用。
    pub fn text(self) -> Option<String> {
        Some(self.string()?.into_owned())
    }

    /// 把值按调用方需要的数值类型解析，失败时返回 `None`。
    pub fn number<T: std::str::FromStr>(self) -> Option<T> {
        self.0.parse().ok()
    }

    /// 值是否为 JSON 的 `null`。
    pub fn is_null(self) -> bool {
        self.0 == "null"
    }

    /// 值是否为 JSON 的 `true`。
    pub fn is_true(self) -> bool {
        self.0 == "true"
    }
}

/// 跳过开头的空白，校验并取出一个值，将 `input` 前移到值之后。
///
/// 递归深度达到 128 时拒绝解析。该上限给嵌套的协议数据留出空间，并限制解析所需的栈空间。
fn take<'a>(input: &mut &'a str, depth: usize) -> Option<Value<'a>> {
    take_with_fields(input, depth, |_, _| {})
}

/// 取出一个值，并在校验对象时交出其直接包含的字段。
fn take_with_fields<'a>(
    input: &mut &'a str,
    depth: usize,
    mut field: impl FnMut(Value<'a>, Value<'a>),
) -> Option<Value<'a>> {
    if depth == 128 {
        return None;
    }
    let start = input.trim_start_matches([' ', '\t', '\r', '\n']);
    let mut rest;
    match start.as_bytes().first()? {
        b'{' | b'[' => {
            let object = start.starts_with('{');
            let close = if object { '}' } else { ']' };
            rest = start[1..].trim_start_matches([' ', '\t', '\r', '\n']);
            if !rest.starts_with(close) {
                loop {
                    if object {
                        let end = string_end(rest)?;
                        let name = Value(&rest[..rest.len() - end.len()]);
                        rest = end
                            .trim_start_matches([' ', '\t', '\r', '\n'])
                            .strip_prefix(':')?;
                        let value = take(&mut rest, depth + 1)?;
                        field(name, value);
                    } else {
                        take(&mut rest, depth + 1)?;
                    }
                    rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
                    if rest.starts_with(close) {
                        break;
                    }
                    rest = rest
                        .strip_prefix(',')?
                        .trim_start_matches([' ', '\t', '\r', '\n']);
                }
            }
            rest = rest.strip_prefix(close)?;
        }
        b'"' => rest = string_end(start)?,
        b't' => rest = start.strip_prefix("true")?,
        b'f' => rest = start.strip_prefix("false")?,
        b'n' => rest = start.strip_prefix("null")?,
        b'-' | b'0'..=b'9' => rest = number_end(start)?,
        _ => return None,
    }
    *input = rest;
    Some(Value(&start[..start.len() - rest.len()]))
}

/// 校验带引号的字符串，返回闭引号之后的未读文本。
fn string_end(mut rest: &str) -> Option<&str> {
    rest = rest.strip_prefix('"')?;
    loop {
        let at = rest
            .bytes()
            .position(|b| b < 0x20 || b == b'"' || b == b'\\')?;
        match rest.as_bytes()[at] {
            b'"' => return Some(&rest[at + 1..]),
            b'\\' => {
                rest = &rest[at + 1..];
                unescape(&mut rest)?;
            }
            _ => return None,
        }
    }
}

/// 读取反斜杠之后的转义序列并返回一个字符。将两个配对的 UTF-16 代理项合为一个标量。
///
/// 未配对的代理项解码为 U+FFFD，不使整条消息无效：RFC 8259 §8.2 允许这类转义，
/// 按 UTF-16 代码单元截断文本的服务器会输出它们。
fn unescape(rest: &mut &str) -> Option<char> {
    let code = *rest.as_bytes().first()?;
    if !code.is_ascii() {
        return None;
    }
    *rest = &rest[1..];
    Some(match code {
        b'"' => '"',
        b'\\' => '\\',
        b'/' => '/',
        b'b' => '\u{8}',
        b'f' => '\u{c}',
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'u' => {
            let hi = hex_quad(rest)?;
            if (0xd800..=0xdbff).contains(&hi) {
                // 后面不是低位代理项时不前移，交给下一次调用按独立的转义解码。
                let mut low = rest.strip_prefix("\\u").unwrap_or_default();
                if let Some(lo) = hex_quad(&mut low).filter(|lo| (0xdc00..=0xdfff).contains(lo)) {
                    *rest = low;
                    let scalar = 0x10000 + ((hi - 0xd800) << 10) + lo - 0xdc00;
                    return Some(char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
            char::from_u32(hi).unwrap_or(char::REPLACEMENT_CHARACTER)
        }
        _ => return None,
    })
}

/// 读取四位十六进制数字，成功时将 `rest` 前移四个字节。
fn hex_quad(rest: &mut &str) -> Option<u32> {
    let hex = rest.get(..4)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    *rest = &rest[4..];
    u32::from_str_radix(hex, 16).ok()
}

/// 校验 JSON 数值的整数、小数和指数部分，返回其后的未读文本。
fn number_end(mut rest: &str) -> Option<&str> {
    rest = rest.strip_prefix('-').unwrap_or(rest);
    rest = if let Some(after) = rest.strip_prefix('0') {
        after
    } else {
        digits(rest)?
    };
    if let Some(after) = rest.strip_prefix('.') {
        rest = digits(after)?;
    }
    if let Some(after) = rest.strip_prefix(['e', 'E']) {
        rest = digits(after.strip_prefix(['+', '-']).unwrap_or(after))?;
    }
    Some(rest)
}

/// 跳过至少一位 ASCII 十进制数字，返回其后的未读文本。
fn digits(rest: &str) -> Option<&str> {
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    (after.len() < rest.len()).then_some(after)
}

/// 向输出追加带引号的 JSON 字符串。
pub(crate) fn string(out: &mut String, value: &str) {
    out.push('"');
    escape(out, value);
    out.push('"');
}

/// 追加字符串内的转义文本，不写外层引号。调用方可用它逐块编码全文。
pub(crate) fn escape(out: &mut String, value: &str) {
    let mut start = 0;
    for (at, b) in value.bytes().enumerate() {
        let escaped = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0..=31 => {
                out.push_str(&value[start..at]);
                let _ = write!(out, "\\u{b:04x}");
                start = at + 1;
                continue;
            }
            _ => continue,
        };
        out.push_str(&value[start..at]);
        out.push_str(escaped);
        start = at + 1;
    }
    out.push_str(&value[start..]);
}

#[cfg(test)]
mod tests;
