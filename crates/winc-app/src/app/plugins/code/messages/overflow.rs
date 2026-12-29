//! 流式读取超长请求的顶层标识，不保留参数。

use std::io::{self, Read};

use super::{Json, MAX_REQUEST_ID};

const TOKEN_BYTES: usize = 6 * MAX_REQUEST_ID + 2;

/// 只解析顶层字段名、方法和标识，字符串中的括号和转义引号不改变层次。
///
/// # Errors
///
/// 帧读取失败时返回错误。
pub(super) fn request_id(reader: &mut dyn Read) -> io::Result<Option<(Json, bool)>> {
    let mut buf = [0; 8192];
    let mut depth = 0usize;
    let (mut quoted, mut escape) = (false, false);
    let mut response = false;
    let mut token = Vec::new();
    let mut field = None;
    let (mut id, mut method) = (None, false);
    let parse = |bytes: &[u8]| {
        if bytes.len() > TOKEN_BYTES {
            return None;
        }
        Json::parse(std::str::from_utf8(bytes).ok()?)
    };
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        for &byte in &buf[..n] {
            if quoted {
                if escape {
                    escape = false
                } else if byte == b'\\' {
                    escape = true
                } else if byte == b'"' {
                    quoted = false
                }
            } else {
                match byte {
                    b'"' => quoted = true,
                    b'{' | b'[' => {
                        if depth == 0 && byte != b'{' {
                            return Ok(None);
                        }
                        depth += 1;
                        continue;
                    }
                    b'}' | b']' if depth > 1 => {
                        depth -= 1;
                        continue;
                    }
                    b':' if depth == 1 => {
                        field = parse(&token);
                        token.clear();
                        continue;
                    }
                    b',' | b'}' if depth == 1 => {
                        match field.take().as_ref().and_then(Json::as_str) {
                            Some("id") => id = parse(&token).filter(super::valid_request_id),
                            Some("result" | "error") => response = true,
                            Some("method") => method = token.first() == Some(&b'"'),
                            _ => {}
                        }
                        if byte == b'}' {
                            return Ok(id.filter(|_| method || response).map(|id| (id, !method)));
                        }
                        token.clear();
                        continue;
                    }
                    b if b.is_ascii_whitespace() => continue,
                    _ => {}
                }
            }
            if depth == 1 && token.len() <= TOKEN_BYTES {
                token.push(byte);
            }
        }
    }
}
