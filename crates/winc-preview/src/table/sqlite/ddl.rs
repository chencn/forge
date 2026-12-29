//! SQLite `CREATE TABLE` 建表语句词法与列定义解析。

use super::ColumnHeader;

/// 从 `CREATE TABLE` SQL 中提取出的列信息。
#[derive(Default)]
pub(super) struct ParsedTable {
    pub(super) headers: Vec<ColumnHeader>,
    pub(super) rowid_col: Option<usize>,
    pub(super) without_rowid: bool,
    pub(super) record_to_col: Vec<usize>,
}

/// 解析 `CREATE TABLE` 建表语句，提取列名、声明类型、`INTEGER PRIMARY KEY` 和 `WITHOUT ROWID` 布局。
pub(super) fn parse_create_table(sql: &str) -> ParsedTable {
    let tokens = tokenize_sql(sql);
    let Some(open_idx) = tokens
        .iter()
        .position(|t| matches!(t.kind, TokenKind::LParen))
    else {
        return ParsedTable::default();
    };
    let mut depth = 0usize;
    let mut close_idx = None;
    for (i, tok) in tokens.iter().enumerate().skip(open_idx) {
        match tok.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close_idx) = close_idx else {
        return ParsedTable::default();
    };

    let trailing = &tokens[close_idx + 1..];
    let without_rowid = trailing
        .windows(2)
        .any(|w| w[0].is_kw("WITHOUT") && w[1].is_kw("ROWID"));

    // 把最外层括号内按顶层逗号切分成列定义和表级约束。
    let inner = &tokens[open_idx + 1..close_idx];
    let mut items: Vec<&[SqlToken]> = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    for (i, tok) in inner.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen => paren += 1,
            TokenKind::RParen => paren = paren.saturating_sub(1),
            TokenKind::Comma if paren == 0 => {
                if start < i {
                    items.push(&inner[start..i]);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < inner.len() {
        items.push(&inner[start..]);
    }

    let mut headers = Vec::new();
    let mut integer_cols: Vec<bool> = Vec::new();
    let mut inline_pk: Option<(usize, bool)> = None;
    let mut table_pk = Vec::new();

    for item in items {
        let Some(first) = item.first() else {
            continue;
        };
        if is_table_constraint(first) {
            if let Some(pk_cols) = parse_table_pk(item) {
                table_pk = pk_cols;
            }
            continue;
        }
        // 跳过 VIRTUAL 生成列：不存储在表记录中。
        if is_virtual_generated(item) {
            continue;
        }
        let Some(col_name) = first.ident() else {
            continue;
        };
        let col_idx = headers.len();
        let type_name = extract_type_name(sql, &item[1..]);
        let is_integer = type_name.eq_ignore_ascii_case("INTEGER");
        integer_cols.push(is_integer);

        let pk = find_inline_pk(item);
        if let Some(desc) = pk {
            inline_pk = Some((col_idx, desc));
        }
        headers.push(ColumnHeader {
            name: col_name.to_owned(),
            type_name,
            primary_key: pk.is_some(),
        });
    }

    // 表级 PRIMARY KEY (col1, col2, ...) 同步标记主键列。
    for pk_name in &table_pk {
        if let Some(col) = headers
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(pk_name))
        {
            col.primary_key = true;
        }
    }

    let rowid_col = if without_rowid {
        None
    } else if let Some((idx, desc)) = inline_pk {
        (!desc && integer_cols.get(idx).copied().unwrap_or(false)).then_some(idx)
    } else if table_pk.len() == 1 {
        let idx = headers
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&table_pk[0]));
        idx.filter(|&i| integer_cols.get(i).copied().unwrap_or(false))
    } else {
        None
    };

    let record_to_col = if without_rowid && !headers.is_empty() {
        let mut pk_indices = Vec::new();
        if let Some((idx, _)) = inline_pk {
            pk_indices.push(idx);
        } else {
            for pk_name in &table_pk {
                if let Some(idx) = headers
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(pk_name))
                    && !pk_indices.contains(&idx)
                {
                    pk_indices.push(idx);
                }
            }
        }
        let mut order = pk_indices;
        for idx in 0..headers.len() {
            if !order.contains(&idx) {
                order.push(idx);
            }
        }
        order
    } else {
        Vec::new()
    };

    ParsedTable {
        headers,
        rowid_col,
        without_rowid,
        record_to_col,
    }
}

/// 提取列定义中声明的类型名（如 `INTEGER`、`VARCHAR(255)`、`DECIMAL(10, 2)`）。
fn extract_type_name(sql: &str, rest: &[SqlToken]) -> String {
    let mut end = 0usize;
    let mut paren = 0usize;
    for (i, tok) in rest.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen => {
                if i == 0 {
                    break;
                }
                paren += 1;
                end = i + 1;
            }
            TokenKind::RParen if paren > 0 => {
                paren -= 1;
                end = i + 1;
                if paren == 0 {
                    break;
                }
            }
            _ if paren > 0 => {
                end = i + 1;
            }
            _ => {
                if is_col_constraint_kw(tok) {
                    break;
                }
                if matches!(tok.kind, TokenKind::Word(_) | TokenKind::Quoted(_)) {
                    end = i + 1;
                } else {
                    break;
                }
            }
        }
    }
    if end == 0 {
        return String::new();
    }
    if end == 1
        && let TokenKind::Quoted(name) = &rest[0].kind
    {
        return name.clone();
    }
    let slice = &sql[rest[0].start..rest[end - 1].end];
    let mut out = String::with_capacity(slice.len());
    let mut prev_space = false;
    for ch in slice.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim_end().to_owned()
}

#[derive(Debug)]
struct SqlToken {
    kind: TokenKind,
    start: usize,
    end: usize,
}

#[derive(Debug)]
enum TokenKind {
    Word(String),
    Quoted(String),
    LParen,
    RParen,
    Comma,
    Other,
}

impl SqlToken {
    fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.kind, TokenKind::Word(w) if w.eq_ignore_ascii_case(kw))
    }

    fn ident(&self) -> Option<&str> {
        match &self.kind {
            TokenKind::Word(s) | TokenKind::Quoted(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

fn is_table_constraint(tok: &SqlToken) -> bool {
    tok.is_kw("CONSTRAINT")
        || tok.is_kw("PRIMARY")
        || tok.is_kw("UNIQUE")
        || tok.is_kw("CHECK")
        || tok.is_kw("FOREIGN")
}

fn is_col_constraint_kw(tok: &SqlToken) -> bool {
    tok.is_kw("CONSTRAINT")
        || tok.is_kw("PRIMARY")
        || tok.is_kw("NOT")
        || tok.is_kw("NULL")
        || tok.is_kw("UNIQUE")
        || tok.is_kw("CHECK")
        || tok.is_kw("DEFAULT")
        || tok.is_kw("COLLATE")
        || tok.is_kw("REFERENCES")
        || tok.is_kw("GENERATED")
        || tok.is_kw("AS")
}

/// 在列定义中查找行内 `PRIMARY KEY [ASC|DESC]`；命中时返回是否为 `DESC`。
fn find_inline_pk(item: &[SqlToken]) -> Option<bool> {
    let mut paren = 0usize;
    for i in 1..item.len() {
        match item[i].kind {
            TokenKind::LParen => paren += 1,
            TokenKind::RParen => paren = paren.saturating_sub(1),
            _ if paren == 0
                && item[i].is_kw("PRIMARY")
                && item.get(i + 1).is_some_and(|t| t.is_kw("KEY")) =>
            {
                let desc = item.get(i + 2).is_some_and(|t| t.is_kw("DESC"));
                return Some(desc);
            }
            _ => {}
        }
    }
    None
}

/// 在表级约束中解析 `[CONSTRAINT name] PRIMARY KEY (col1 [ASC|DESC], ...)`。
fn parse_table_pk(item: &[SqlToken]) -> Option<Vec<String>> {
    let mut i = 0;
    if item.get(i)?.is_kw("CONSTRAINT") {
        i += 2;
    }
    if !(item.get(i)?.is_kw("PRIMARY") && item.get(i + 1)?.is_kw("KEY")) {
        return None;
    }
    i += 2;
    if !matches!(item.get(i)?.kind, TokenKind::LParen) {
        return None;
    }
    i += 1;
    let mut cols = Vec::new();
    let mut paren = 0usize;
    let mut cur_name: Option<String> = None;
    while let Some(tok) = item.get(i) {
        match tok.kind {
            TokenKind::LParen => paren += 1,
            TokenKind::RParen if paren > 0 => paren -= 1,
            TokenKind::RParen => {
                if let Some(name) = cur_name.take() {
                    cols.push(name);
                }
                break;
            }
            TokenKind::Comma if paren == 0 => {
                if let Some(name) = cur_name.take() {
                    cols.push(name);
                }
            }
            _ if paren == 0 && cur_name.is_none() => {
                cur_name = tok.ident().map(ToOwned::to_owned);
            }
            _ => {}
        }
        i += 1;
    }
    (!cols.is_empty()).then_some(cols)
}

/// 判断列定义是否为不落盘的 `VIRTUAL` 生成列（含 `GENERATED ALWAYS AS (...)` 省略存储类型时默认为 VIRTUAL）。
fn is_virtual_generated(item: &[SqlToken]) -> bool {
    let mut paren = 0usize;
    let mut has_generated = false;
    let mut stored = false;
    for i in 1..item.len() {
        match item[i].kind {
            TokenKind::LParen => paren += 1,
            TokenKind::RParen => paren = paren.saturating_sub(1),
            _ if paren == 0 => {
                if item[i].is_kw("AS")
                    && matches!(item.get(i + 1).map(|t| &t.kind), Some(TokenKind::LParen))
                {
                    has_generated = true;
                } else if has_generated && item[i].is_kw("STORED") {
                    stored = true;
                }
            }
            _ => {}
        }
    }
    has_generated && !stored
}

fn tokenize_sql(sql: &str) -> Vec<SqlToken> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // 行注释 `-- ...`
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // 块注释 `/* ... */`
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let start = i;
        match b {
            b'(' => {
                i += 1;
                out.push(SqlToken {
                    kind: TokenKind::LParen,
                    start,
                    end: i,
                });
            }
            b')' => {
                i += 1;
                out.push(SqlToken {
                    kind: TokenKind::RParen,
                    start,
                    end: i,
                });
            }
            b',' => {
                i += 1;
                out.push(SqlToken {
                    kind: TokenKind::Comma,
                    start,
                    end: i,
                });
            }
            b'"' | b'`' | b'\'' => {
                let quote = b;
                i += 1;
                let mut text = String::new();
                while i < bytes.len() {
                    if bytes[i] == quote {
                        if bytes.get(i + 1) == Some(&quote) {
                            text.push(quote as char);
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        let ch = sql[i..].chars().next().unwrap_or(' ');
                        text.push(ch);
                        i += ch.len_utf8();
                    }
                }
                out.push(SqlToken {
                    kind: TokenKind::Quoted(text),
                    start,
                    end: i,
                });
            }
            b'[' => {
                i += 1;
                let content_start = i;
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                let text = sql[content_start..i].to_owned();
                if i < bytes.len() {
                    i += 1;
                }
                out.push(SqlToken {
                    kind: TokenKind::Quoted(text),
                    start,
                    end: i,
                });
            }
            _ if is_ident_start(sql, i) => {
                while i < bytes.len() && is_ident_continue(sql, i) {
                    i += sql[i..].chars().next().map_or(1, char::len_utf8);
                }
                out.push(SqlToken {
                    kind: TokenKind::Word(sql[start..i].to_owned()),
                    start,
                    end: i,
                });
            }
            _ => {
                i += sql[i..].chars().next().map_or(1, char::len_utf8);
                out.push(SqlToken {
                    kind: TokenKind::Other,
                    start,
                    end: i,
                });
            }
        }
    }
    out
}

fn is_ident_start(sql: &str, i: usize) -> bool {
    sql[i..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_ascii() || c == '_' || c.is_ascii_alphabetic())
}

fn is_ident_continue(sql: &str, i: usize) -> bool {
    sql[i..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_ascii() || c == '_' || c == '$' || c.is_ascii_alphanumeric())
}
