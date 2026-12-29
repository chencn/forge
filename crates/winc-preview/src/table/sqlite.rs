//! 读 SQLite 3 数据库文件（含可选 `-wal` 日志），把各张数据表读成只读工作表。
//!
//! 直接按 SQLite 3 公开磁盘格式（fileformat2）解析文件头、WAL 帧、`sqlite_schema`、
//! B-Tree 页（支持常规表 `0x05`/`0x0D` 与 `WITHOUT ROWID` 索引表 `0x02`/`0x0A`）、
//! 溢出页链和记录编码，不引入外部 C 库或 SQL 执行引擎。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use winc_i18n::t;

use super::{ColumnHeader, MAX_COLUMNS, MAX_FILE, MAX_ROWS, Rows, Sheet, Table};

mod ddl;

use ddl::parse_create_table;

/// SQLite 3 文件头魔数（前 16 字节）。
const MAGIC: &[u8; 16] = b"SQLite format 3\0";
/// WAL 文件头长度（字节）。
const WAL_HEADER_LEN: usize = 32;
/// WAL 每帧的帧头长度（字节）。
const WAL_FRAME_HEADER_LEN: usize = 24;
/// WAL 魔数：校验和按小端 32 位字计算。
const WAL_MAGIC_LE: u32 = 0x377f_0682;
/// WAL 魔数：校验和按大端 32 位字计算。
const WAL_MAGIC_BE: u32 = 0x377f_0683;
/// 单条记录允许拼装的最大字节数（64 MiB），防止损坏页头触发巨额分配。
const MAX_PAYLOAD: usize = 64 << 20;
/// B-Tree 最大遍历深度，防止损坏文件出现环或过深递归。
const MAX_BTREE_DEPTH: usize = 64;
/// 小于等于此长度的 BLOB 直接按十六进制展示（便于查看 UUID、哈希等短二进制值）。
const INLINE_BLOB_LIMIT: usize = 16;

/// 数据库文本编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// 磁盘与可选 WAL 组合后的只读页访问器。
struct Pager<'a> {
    db: &'a [u8],
    wal: Option<&'a [u8]>,
    /// 已提交的 WAL 帧映射：1-based 页号 -> 页内容在 `wal` 中的起始偏移。
    wal_pages: HashMap<u32, usize>,
    page_size: usize,
    usable_size: usize,
    page_count: u32,
    encoding: Encoding,
}

impl<'a> Pager<'a> {
    fn open(db: &'a [u8], wal: Option<&'a [u8]>) -> Result<Self, String> {
        if db.is_empty() && wal.is_none_or(<[u8]>::is_empty) {
            return Err(t!("preview-sqlite-no-tables").to_owned());
        }
        let page_size = if db.len() >= 100 {
            if &db[0..16] != MAGIC {
                return Err(invalid());
            }
            decode_page_size(u16_be(db, 16)?)?
        } else if let Some(wal) = wal.filter(|w| w.len() >= WAL_HEADER_LEN) {
            let size = u32_be(wal, 8)? as usize;
            validate_page_size(size)?
        } else {
            return Err(invalid());
        };

        let (wal_pages, wal_db_pages) = match wal {
            Some(wal) => parse_wal(wal, page_size),
            None => (HashMap::new(), 0),
        };

        // 优先从最新已提交的 Page 1（可能在 WAL 中）校验文件头字段。
        let page1 = wal_pages
            .get(&1)
            .and_then(|&off| wal.and_then(|w| w.get(off..off + page_size)))
            .or_else(|| db.get(0..page_size.min(db.len())))
            .ok_or_else(invalid)?;
        if page1.len() < 100 || &page1[0..16] != MAGIC {
            return Err(invalid());
        }
        if decode_page_size(u16_be(page1, 16)?)? != page_size {
            return Err(invalid());
        }
        let reserved = usize::from(page1[20]);
        let usable_size = page_size
            .checked_sub(reserved)
            .filter(|&u| u >= 480)
            .ok_or_else(invalid)?;
        let encoding = match u32_be(page1, 56)? {
            0 | 1 => Encoding::Utf8,
            2 => Encoding::Utf16Le,
            3 => Encoding::Utf16Be,
            _ => return Err(invalid()),
        };
        let header_pages = u32_be(page1, 28)?;
        let file_pages = (db.len() / page_size) as u32;
        let page_count = if wal_db_pages > 0 {
            wal_db_pages
        } else if header_pages > 0 {
            header_pages.min(file_pages)
        } else {
            file_pages
        };

        Ok(Self {
            db,
            wal,
            wal_pages,
            page_size,
            usable_size,
            page_count,
            encoding,
        })
    }

    /// 读取 1-based 页号 `page_no` 的完整页字节（优先命中已提交 WAL 帧）。
    fn page(&self, page_no: u32) -> Option<&'a [u8]> {
        if page_no == 0 || (self.page_count > 0 && page_no > self.page_count) {
            return None;
        }
        if let Some(&off) = self.wal_pages.get(&page_no) {
            return self.wal?.get(off..off + self.page_size);
        }
        let start = (page_no as usize - 1).checked_mul(self.page_size)?;
        let end = start.checked_add(self.page_size)?;
        self.db.get(start..end)
    }

    /// 读取单条 cell 的完整载荷：无溢出页时零拷贝借用，有溢出页时按链拼装。
    fn read_payload(
        &self,
        page: &'a [u8],
        local_start: usize,
        payload_size: usize,
        is_index: bool,
    ) -> Option<Cow<'a, [u8]>> {
        if payload_size > MAX_PAYLOAD {
            return None;
        }
        let u = self.usable_size;
        let x = if is_index {
            ((u - 12) * 64 / 255).saturating_sub(23)
        } else {
            u.saturating_sub(35)
        };
        if payload_size <= x {
            return Some(Cow::Borrowed(
                page.get(local_start..local_start + payload_size)?,
            ));
        }
        let m = ((u - 12) * 32 / 255).saturating_sub(23);
        let k = m + ((payload_size - m) % (u - 4));
        let local = if k <= x { k } else { m };
        let local_slice = page.get(local_start..local_start + local)?;
        let mut overflow = u32_be(page, local_start + local).ok()?;

        // 限制预分配上限，防止损坏页头声明超大 payload 触发无效巨额分配。
        let source_cap = self
            .db
            .len()
            .saturating_add(self.wal.map_or(0, <[u8]>::len));
        let mut out = Vec::with_capacity(payload_size.min(source_cap).min(1 << 20));
        out.extend_from_slice(local_slice);
        let mut remaining = payload_size - local;
        let max_hops = remaining / (u - 4) + 2;
        let mut hops = 0usize;
        while remaining > 0 {
            if overflow == 0 || hops >= max_hops {
                return None;
            }
            hops += 1;
            let ov_page = self.page(overflow)?;
            overflow = u32_be(ov_page, 0).ok()?;
            let take = remaining.min(u - 4);
            out.extend_from_slice(ov_page.get(4..4 + take)?);
            remaining -= take;
        }
        Some(Cow::Owned(out))
    }
}

/// 从磁盘路径 `path` 读取 SQLite 3 数据库（自动尝试读取同目录 `<path>-wal`）。
pub(super) fn load(path: &Path) -> Result<Table, String> {
    let metadata = winc_backend::fs::metadata(path).map_err(|e| e.to_string())?;
    if metadata.len > MAX_FILE {
        return Err(t!("preview-table-too-large").to_owned());
    }
    let db = winc_backend::fs::read(path).map_err(|e| e.to_string())?;
    let wal_path = sidecar_path(path, "-wal");
    let wal = winc_backend::fs::metadata(&wal_path)
        .ok()
        .filter(|m| m.len > 0 && m.len <= MAX_FILE)
        .and_then(|_| winc_backend::fs::read(&wal_path).ok());
    read_with_wal(&db, wal.as_deref())
}

/// 从内存中的 SQLite 3 数据库字节和可选 WAL 日志字节读取各张表。
fn read_with_wal(db: &[u8], wal: Option<&[u8]>) -> Result<Table, String> {
    let pager = Pager::open(db, wal)?;
    let schemas = read_schema(&pager)?;
    if schemas.is_empty() {
        return Err(t!("preview-sqlite-no-tables").to_owned());
    }
    let mut sheets = Vec::with_capacity(schemas.len());
    for entry in schemas {
        sheets.push(read_table_sheet(&pager, &entry)?);
    }
    Ok(Table { sheets })
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}

/// 解析 WAL 文件，返回已提交帧的最新页映射 `(page_no -> offset)` 以及最后一次提交后的总页数。
fn parse_wal(wal: &[u8], page_size: usize) -> (HashMap<u32, usize>, u32) {
    if wal.len() < WAL_HEADER_LEN {
        return (HashMap::new(), 0);
    }
    let Ok(magic) = u32_be(wal, 0) else {
        return (HashMap::new(), 0);
    };
    let big_endian = match magic {
        WAL_MAGIC_LE => false,
        WAL_MAGIC_BE => true,
        _ => return (HashMap::new(), 0),
    };
    let Ok(wal_page_size) = u32_be(wal, 8) else {
        return (HashMap::new(), 0);
    };
    if wal_page_size as usize != page_size {
        return (HashMap::new(), 0);
    }
    let (Ok(salt1), Ok(salt2), Ok(hs0), Ok(hs1)) = (
        u32_be(wal, 16),
        u32_be(wal, 20),
        u32_be(wal, 24),
        u32_be(wal, 28),
    ) else {
        return (HashMap::new(), 0);
    };
    let mut cksum = wal_checksum(&wal[0..24], (0, 0), big_endian);
    if cksum != (hs0, hs1) {
        return (HashMap::new(), 0);
    }

    let frame_size = WAL_FRAME_HEADER_LEN + page_size;
    let mut committed = HashMap::new();
    let mut pending = Vec::new();
    let mut db_pages = 0u32;
    let mut offset = WAL_HEADER_LEN;

    while let Some(frame) = wal.get(offset..offset + frame_size) {
        let (Ok(page_no), Ok(commit_size), Ok(fs1), Ok(fs2), Ok(fc0), Ok(fc1)) = (
            u32_be(frame, 0),
            u32_be(frame, 4),
            u32_be(frame, 8),
            u32_be(frame, 12),
            u32_be(frame, 16),
            u32_be(frame, 20),
        ) else {
            break;
        };
        if page_no == 0 || fs1 != salt1 || fs2 != salt2 {
            break;
        }
        cksum = wal_checksum(&frame[0..8], cksum, big_endian);
        cksum = wal_checksum(&frame[WAL_FRAME_HEADER_LEN..], cksum, big_endian);
        if cksum != (fc0, fc1) {
            break;
        }
        pending.push((page_no, offset + WAL_FRAME_HEADER_LEN));
        if commit_size > 0 {
            for (p, off) in pending.drain(..) {
                committed.insert(p, off);
            }
            db_pages = commit_size;
        }
        offset += frame_size;
    }

    (committed, db_pages)
}

fn wal_checksum(data: &[u8], (mut s0, mut s1): (u32, u32), big_endian: bool) -> (u32, u32) {
    let (chunks, _) = data.as_chunks::<8>();
    for chunk in chunks {
        let (x0, x1) = if big_endian {
            (
                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        } else {
            (
                u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            )
        };
        s0 = s0.wrapping_add(x0).wrapping_add(s1);
        s1 = s1.wrapping_add(x1).wrapping_add(s0);
    }
    (s0, s1)
}

/// `sqlite_schema` 中一张可浏览的数据表定义。
struct TableSchema {
    name: String,
    rootpage: u32,
    headers: Vec<ColumnHeader>,
    /// `INTEGER PRIMARY KEY` 列（在记录中存 NULL，真实值为 cell 的 `rowid`）。
    rowid_col: Option<usize>,
    /// 是否为 `WITHOUT ROWID` 表。
    without_rowid: bool,
    /// `WITHOUT ROWID` 记录字段到 `headers` 下标的映射；普通表或解析失败时为空。
    record_to_col: Vec<usize>,
}

/// 读取第 1 页的 `sqlite_schema` 系统表，返回全部带真实 B-Tree 根页的数据表。
fn read_schema(pager: &Pager<'_>) -> Result<Vec<TableSchema>, String> {
    let mut user_tables = Vec::new();
    let mut internal_tables = Vec::new();
    let mut visited = HashSet::new();
    let mut ok = true;

    walk_btree(pager, 1, 0, &mut visited, &mut |rowid, payload| {
        let Some(values) = decode_record(payload, pager.encoding) else {
            ok = false;
            return false;
        };
        let _ = rowid;
        let kind = values.first().and_then(Value::as_text);
        if kind != Some("table") {
            return true;
        }
        let Some(name) = values.get(1).and_then(Value::as_text) else {
            return true;
        };
        let rootpage = match values.get(3) {
            Some(Value::Integer(n)) if *n > 0 => *n as u32,
            _ => return true,
        };
        let sql = values.get(4).and_then(Value::as_text).unwrap_or("");
        let parsed = parse_create_table(sql);
        let entry = TableSchema {
            name: name.to_owned(),
            rootpage,
            headers: parsed.headers,
            rowid_col: parsed.rowid_col,
            without_rowid: parsed.without_rowid,
            record_to_col: parsed.record_to_col,
        };
        if name.starts_with("sqlite_") {
            internal_tables.push(entry);
        } else {
            user_tables.push(entry);
        }
        true
    })?;

    if !ok {
        return Err(invalid());
    }
    // 用户表排在前，内部表（如 sqlite_sequence）排在后，便于第一时间浏览业务数据。
    user_tables.extend(internal_tables);
    Ok(user_tables)
}

/// 把一张 SQLite 数据表读成 [`Sheet`]：列名与类型放在独立列头，全部行均为数据行。
fn read_table_sheet(pager: &Pager<'_>, schema: &TableSchema) -> Result<Sheet, String> {
    let mut rows = Rows::default();
    let col_count = schema.headers.len().min(MAX_COLUMNS);
    let mut truncated = schema.headers.len() > MAX_COLUMNS;

    let mut visited = HashSet::new();
    let mut cell_buf = String::new();
    let mut mapped: Vec<Option<usize>> = Vec::new();
    let mut data_rows = 0usize;

    walk_btree(
        pager,
        schema.rootpage,
        0,
        &mut visited,
        &mut |rowid, payload| {
            if data_rows >= MAX_ROWS {
                truncated = true;
                return false;
            }
            let Some(values) = decode_record(payload, pager.encoding) else {
                return true;
            };
            let width = if col_count > 0 {
                col_count
            } else {
                values.len().min(MAX_COLUMNS)
            };
            if values.len() > MAX_COLUMNS {
                truncated = true;
            }

            if schema.without_rowid && !schema.record_to_col.is_empty() && col_count > 0 {
                mapped.clear();
                mapped.resize(width, None);
                for (rec_idx, &col_idx) in schema.record_to_col.iter().enumerate() {
                    if col_idx < width && rec_idx < values.len() {
                        mapped[col_idx] = Some(rec_idx);
                    }
                }
                for rec_idx in mapped.iter().copied() {
                    cell_buf.clear();
                    match rec_idx.and_then(|i| values.get(i)) {
                        Some(v) => format_value(v, &mut cell_buf),
                        None => cell_buf.push_str("NULL"),
                    }
                    rows.push(&cell_buf);
                }
            } else {
                for col_idx in 0..width {
                    cell_buf.clear();
                    if schema.rowid_col == Some(col_idx)
                        && matches!(values.get(col_idx), Some(Value::Null) | None)
                        && let Some(id) = rowid
                    {
                        let _ = write!(cell_buf, "{id}");
                    } else if let Some(v) = values.get(col_idx) {
                        format_value(v, &mut cell_buf);
                    } else {
                        cell_buf.push_str("NULL");
                    }
                    rows.push(&cell_buf);
                }
            }
            rows.end_row();
            data_rows += 1;
            !rows.full
        },
    )?;

    let headers = schema.headers.iter().take(col_count).cloned().collect();
    Ok(rows.finish_with_headers(schema.name.clone(), headers, truncated))
}

/// 按键顺序遍历 B-Tree（支持表 B-Tree 与 `WITHOUT ROWID` 索引 B-Tree）。
///
/// 回调返回 `false` 时提前终止遍历（如达到行数上限）。
fn walk_btree<'a>(
    pager: &Pager<'a>,
    page_no: u32,
    depth: usize,
    visited: &mut HashSet<u32>,
    visit: &mut impl FnMut(Option<i64>, &[u8]) -> bool,
) -> Result<bool, String> {
    if depth >= MAX_BTREE_DEPTH || !visited.insert(page_no) {
        return Err(invalid());
    }
    let page = pager.page(page_no).ok_or_else(invalid)?;
    let header_off = if page_no == 1 { 100 } else { 0 };
    let page_type = *page.get(header_off).ok_or_else(invalid)?;
    let cell_count = usize::from(u16_be(page, header_off + 3)?);

    match page_type {
        // Table B-Tree Interior Page
        0x05 => {
            let right_child = u32_be(page, header_off + 8)?;
            let ptrs_off = header_off + 12;
            for i in 0..cell_count {
                let cell_off = usize::from(u16_be(page, ptrs_off + i * 2)?);
                let left_child = u32_be(page, cell_off)?;
                if !walk_btree(pager, left_child, depth + 1, visited, visit)? {
                    return Ok(false);
                }
            }
            walk_btree(pager, right_child, depth + 1, visited, visit)
        }
        // Table B-Tree Leaf Page
        0x0D => {
            let ptrs_off = header_off + 8;
            for i in 0..cell_count {
                let mut pos = usize::from(u16_be(page, ptrs_off + i * 2)?);
                let (payload_len, n1) =
                    page.get(pos..).and_then(read_varint).ok_or_else(invalid)?;
                pos += n1;
                let (rowid, n2) = page.get(pos..).and_then(read_varint).ok_or_else(invalid)?;
                pos += n2;
                let Ok(payload_len) = usize::try_from(payload_len) else {
                    return Err(invalid());
                };
                let payload = pager
                    .read_payload(page, pos, payload_len, false)
                    .ok_or_else(invalid)?;
                if !visit(Some(rowid), &payload) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        // Index B-Tree Interior Page (WITHOUT ROWID)
        0x02 => {
            let right_child = u32_be(page, header_off + 8)?;
            let ptrs_off = header_off + 12;
            for i in 0..cell_count {
                let cell_off = usize::from(u16_be(page, ptrs_off + i * 2)?);
                let left_child = u32_be(page, cell_off)?;
                if !walk_btree(pager, left_child, depth + 1, visited, visit)? {
                    return Ok(false);
                }
                let payload = read_index_cell_payload(pager, page, cell_off + 4)?;
                if !visit(None, &payload) {
                    return Ok(false);
                }
            }
            walk_btree(pager, right_child, depth + 1, visited, visit)
        }
        // Index B-Tree Leaf Page (WITHOUT ROWID)
        0x0A => {
            let ptrs_off = header_off + 8;
            for i in 0..cell_count {
                let cell_off = usize::from(u16_be(page, ptrs_off + i * 2)?);
                let payload = read_index_cell_payload(pager, page, cell_off)?;
                if !visit(None, &payload) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Err(invalid()),
    }
}

fn read_index_cell_payload<'a>(
    pager: &Pager<'a>,
    page: &'a [u8],
    pos: usize,
) -> Result<Cow<'a, [u8]>, String> {
    let (payload_len, n) = page.get(pos..).and_then(read_varint).ok_or_else(invalid)?;
    let Ok(payload_len) = usize::try_from(payload_len) else {
        return Err(invalid());
    };
    pager
        .read_payload(page, pos + n, payload_len, true)
        .ok_or_else(invalid)
}

/// 解码后的单列值。
enum Value<'a> {
    Null,
    Integer(i64),
    Float(f64),
    Text(Cow<'a, str>),
    Blob(&'a [u8]),
}

impl<'a> Value<'a> {
    fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s.as_ref()),
            _ => None,
        }
    }
}

/// 按 SQLite 记录格式解码一条载荷，至多取前 `MAX_COLUMNS + 1` 列。
fn decode_record<'a>(payload: &'a [u8], encoding: Encoding) -> Option<Vec<Value<'a>>> {
    let (header_size, mut header_pos) = read_varint(payload)?;
    let header_size = usize::try_from(header_size).ok()?;
    if header_size < header_pos || header_size > payload.len() {
        return None;
    }

    let mut serial_types = Vec::new();
    while header_pos < header_size && serial_types.len() <= MAX_COLUMNS {
        let (st, n) = read_varint(&payload[header_pos..header_size])?;
        if st < 0 {
            return None;
        }
        serial_types.push(st as u64);
        header_pos += n;
    }

    let mut body_pos = header_size;
    let mut values = Vec::with_capacity(serial_types.len());
    for st in serial_types {
        let value = match st {
            0 | 10 | 11 => Value::Null,
            1 => {
                let b = *payload.get(body_pos)?;
                body_pos += 1;
                Value::Integer(i64::from(b as i8))
            }
            2 => {
                let s = payload.get(body_pos..body_pos + 2)?;
                body_pos += 2;
                Value::Integer(i64::from(i16::from_be_bytes([s[0], s[1]])))
            }
            3 => {
                let s = payload.get(body_pos..body_pos + 3)?;
                body_pos += 3;
                let v = (i64::from(s[0] as i8) << 16) | (i64::from(s[1]) << 8) | i64::from(s[2]);
                Value::Integer(v)
            }
            4 => {
                let s = payload.get(body_pos..body_pos + 4)?;
                body_pos += 4;
                Value::Integer(i64::from(i32::from_be_bytes([s[0], s[1], s[2], s[3]])))
            }
            5 => {
                let s = payload.get(body_pos..body_pos + 6)?;
                body_pos += 6;
                let v = (i64::from(s[0] as i8) << 40)
                    | (i64::from(s[1]) << 32)
                    | (i64::from(s[2]) << 24)
                    | (i64::from(s[3]) << 16)
                    | (i64::from(s[4]) << 8)
                    | i64::from(s[5]);
                Value::Integer(v)
            }
            6 => {
                let s = payload.get(body_pos..body_pos + 8)?;
                body_pos += 8;
                Value::Integer(i64::from_be_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            7 => {
                let s = payload.get(body_pos..body_pos + 8)?;
                body_pos += 8;
                Value::Float(f64::from_be_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            8 => Value::Integer(0),
            9 => Value::Integer(1),
            st if st >= 12 && st % 2 == 0 => {
                let len = usize::try_from((st - 12) / 2).ok()?;
                let bytes = payload.get(body_pos..body_pos + len)?;
                body_pos += len;
                Value::Blob(bytes)
            }
            st if st >= 13 => {
                let len = usize::try_from((st - 13) / 2).ok()?;
                let bytes = payload.get(body_pos..body_pos + len)?;
                body_pos += len;
                Value::Text(decode_text(bytes, encoding))
            }
            _ => return None,
        };
        values.push(value);
    }
    Some(values)
}

fn decode_text<'a>(bytes: &'a [u8], encoding: Encoding) -> Cow<'a, str> {
    if encoding == Encoding::Utf8 {
        return String::from_utf8_lossy(bytes);
    }
    let from_bytes = match encoding {
        Encoding::Utf16Le => u16::from_le_bytes,
        Encoding::Utf16Be => u16::from_be_bytes,
        Encoding::Utf8 => unreachable!(),
    };
    let units = bytes.as_chunks::<2>().0.iter().map(|&c| from_bytes(c));
    Cow::Owned(
        char::decode_utf16(units)
            .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

fn format_value(value: &Value<'_>, out: &mut String) {
    match value {
        Value::Null => out.push_str("NULL"),
        Value::Integer(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(f) => {
            if *f == 0.0 {
                out.push('0');
            } else if f.is_finite() {
                let _ = write!(out, "{f}");
            } else if f.is_nan() {
                out.push_str("NULL");
            } else if f.is_sign_positive() {
                out.push_str("Inf");
            } else {
                out.push_str("-Inf");
            }
        }
        Value::Text(s) => out.push_str(s),
        Value::Blob(bytes) => {
            if bytes.len() <= INLINE_BLOB_LIMIT {
                out.push_str("0x");
                for &b in *bytes {
                    let _ = write!(out, "{b:02x}");
                }
            } else {
                let _ = write!(out, "<BLOB {} B>", bytes.len());
            }
        }
    }
}

fn invalid() -> String {
    t!("preview-sqlite-invalid").to_owned()
}

fn decode_page_size(raw: u16) -> Result<usize, String> {
    let size = if raw == 1 { 65536 } else { usize::from(raw) };
    validate_page_size(size)
}

fn validate_page_size(size: usize) -> Result<usize, String> {
    if (512..=65536).contains(&size) && size.is_power_of_two() {
        Ok(size)
    } else {
        Err(invalid())
    }
}

fn u16_be(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let s = bytes.get(offset..offset + 2).ok_or_else(invalid)?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

fn u32_be(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let s = bytes.get(offset..offset + 4).ok_or_else(invalid)?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_varint(data: &[u8]) -> Option<(i64, usize)> {
    let mut value: u64 = 0;
    for i in 0..8 {
        let b = *data.get(i)?;
        value = (value << 7) | u64::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some((value as i64, i + 1));
        }
    }
    let b = *data.get(8)?;
    value = (value << 8) | u64::from(b);
    Some((value as i64, 9))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_varint(out: &mut Vec<u8>, v: u64) {
        if v <= 0x7f {
            out.push(v as u8);
            return;
        }
        let mut buf = [0u8; 9];
        let mut n = 0usize;
        let mut x = v;
        buf[0] = (x & 0x7f) as u8;
        x >>= 7;
        n += 1;
        while x > 0 {
            buf[n] = ((x & 0x7f) as u8) | 0x80;
            x >>= 7;
            n += 1;
        }
        for i in (0..n).rev() {
            out.push(buf[i]);
        }
    }

    enum TestVal<'a> {
        Null,
        Int(i64),
        Float(f64),
        Text(&'a str),
        Blob(&'a [u8]),
    }

    fn encode_record(vals: &[TestVal<'_>]) -> Vec<u8> {
        let mut header = Vec::new();
        let mut body = Vec::new();
        for v in vals {
            match v {
                TestVal::Null => push_varint(&mut header, 0),
                TestVal::Int(0) => push_varint(&mut header, 8),
                TestVal::Int(1) => push_varint(&mut header, 9),
                TestVal::Int(n) => {
                    push_varint(&mut header, 6);
                    body.extend_from_slice(&n.to_be_bytes());
                }
                TestVal::Float(f) => {
                    push_varint(&mut header, 7);
                    body.extend_from_slice(&f.to_be_bytes());
                }
                TestVal::Text(s) => {
                    push_varint(&mut header, (s.len() as u64) * 2 + 13);
                    body.extend_from_slice(s.as_bytes());
                }
                TestVal::Blob(b) => {
                    push_varint(&mut header, (b.len() as u64) * 2 + 12);
                    body.extend_from_slice(b);
                }
            }
        }
        let mut prefix = Vec::new();
        let mut total = header.len() + 1;
        loop {
            prefix.clear();
            push_varint(&mut prefix, total as u64);
            if prefix.len() + header.len() == total {
                break;
            }
            total = prefix.len() + header.len();
        }
        prefix.extend_from_slice(&header);
        prefix.extend_from_slice(&body);
        prefix
    }

    fn build_leaf_page(
        page_size: usize,
        header_off: usize,
        page_type: u8,
        cells: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut page = vec![0u8; page_size];
        page[header_off] = page_type;
        page[header_off + 3..header_off + 5].copy_from_slice(&(cells.len() as u16).to_be_bytes());
        let mut cursor = page_size;
        for (i, cell) in cells.iter().enumerate() {
            cursor -= cell.len();
            page[cursor..cursor + cell.len()].copy_from_slice(cell);
            let ptr_off = header_off + 8 + i * 2;
            page[ptr_off..ptr_off + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
        }
        page[header_off + 5..header_off + 7].copy_from_slice(&(cursor as u16).to_be_bytes());
        page
    }

    fn table_cell(rowid: u64, payload: &[u8]) -> Vec<u8> {
        let mut cell = Vec::new();
        push_varint(&mut cell, payload.len() as u64);
        push_varint(&mut cell, rowid);
        cell.extend_from_slice(payload);
        cell
    }

    fn index_cell(payload: &[u8]) -> Vec<u8> {
        let mut cell = Vec::new();
        push_varint(&mut cell, payload.len() as u64);
        cell.extend_from_slice(payload);
        cell
    }

    fn write_db_header(page1: &mut [u8], page_size: usize, pages: u32) {
        page1[0..16].copy_from_slice(MAGIC);
        let raw = if page_size == 65536 {
            1u16
        } else {
            page_size as u16
        };
        page1[16..18].copy_from_slice(&raw.to_be_bytes());
        page1[18] = 1;
        page1[19] = 1;
        page1[20] = 0; // reserved
        page1[21] = 64;
        page1[22] = 32;
        page1[23] = 32;
        page1[28..32].copy_from_slice(&pages.to_be_bytes());
        page1[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8
    }

    fn build_wal(page_size: usize, frames: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let (salt1, salt2) = (0x1122_3344u32, 0x5566_7788u32);
        let mut wal = Vec::new();
        wal.extend_from_slice(&WAL_MAGIC_LE.to_be_bytes());
        wal.extend_from_slice(&3_007_000u32.to_be_bytes());
        wal.extend_from_slice(&(page_size as u32).to_be_bytes());
        wal.extend_from_slice(&1u32.to_be_bytes());
        wal.extend_from_slice(&salt1.to_be_bytes());
        wal.extend_from_slice(&salt2.to_be_bytes());
        let mut cksum = wal_checksum(&wal[0..24], (0, 0), false);
        wal.extend_from_slice(&cksum.0.to_be_bytes());
        wal.extend_from_slice(&cksum.1.to_be_bytes());

        for &(page_no, commit_size, page_bytes) in frames {
            let mut hdr = [0u8; WAL_FRAME_HEADER_LEN];
            hdr[0..4].copy_from_slice(&page_no.to_be_bytes());
            hdr[4..8].copy_from_slice(&commit_size.to_be_bytes());
            hdr[8..12].copy_from_slice(&salt1.to_be_bytes());
            hdr[12..16].copy_from_slice(&salt2.to_be_bytes());
            cksum = wal_checksum(&hdr[0..8], cksum, false);
            cksum = wal_checksum(page_bytes, cksum, false);
            hdr[16..20].copy_from_slice(&cksum.0.to_be_bytes());
            hdr[20..24].copy_from_slice(&cksum.1.to_be_bytes());
            wal.extend_from_slice(&hdr);
            wal.extend_from_slice(page_bytes);
        }
        wal
    }

    #[test]
    fn reads_normal_without_rowid_overflow_and_wal_atomicity() {
        let page_size = 512usize;
        // Page 1: sqlite_schema with 2 tables (users on page 2, kv WITHOUT ROWID on page 3)
        let schema_cells = vec![
            table_cell(
                1,
                &encode_record(&[
                    TestVal::Text("table"),
                    TestVal::Text("users"),
                    TestVal::Text("users"),
                    TestVal::Int(2),
                    TestVal::Text(
                        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score REAL, raw BLOB, note TEXT)",
                    ),
                ]),
            ),
            table_cell(
                2,
                &encode_record(&[
                    TestVal::Text("table"),
                    TestVal::Text("kv"),
                    TestVal::Text("kv"),
                    TestVal::Int(3),
                    TestVal::Text(
                        "CREATE TABLE kv (val TEXT, k TEXT, PRIMARY KEY (k)) WITHOUT ROWID",
                    ),
                ]),
            ),
        ];
        let mut page1 = build_leaf_page(page_size, 100, 0x0D, &schema_cells);
        write_db_header(&mut page1, page_size, 4);

        // Page 2: users leaf with 1 inline row and 1 overflow row pointing to page 4
        let long_note = "A".repeat(600);
        let overflow_payload = encode_record(&[
            TestVal::Null, // INTEGER PRIMARY KEY stored in rowid
            TestVal::Text("Bob"),
            TestVal::Float(-12.5),
            TestVal::Blob(&[0xde, 0xad, 0xbe, 0xef]),
            TestVal::Text(&long_note),
        ]);
        // Compute local payload split for usable_size = 512, table leaf X = 477, M = 39
        let u = page_size;
        let x = u - 35;
        let m = ((u - 12) * 32 / 255) - 23;
        let k = m + ((overflow_payload.len() - m) % (u - 4));
        let local = if k <= x { k } else { m };
        let mut overflow_cell = Vec::new();
        push_varint(&mut overflow_cell, overflow_payload.len() as u64);
        push_varint(&mut overflow_cell, 42);
        overflow_cell.extend_from_slice(&overflow_payload[..local]);
        overflow_cell.extend_from_slice(&4u32.to_be_bytes()); // overflow page 4

        let page2 = build_leaf_page(
            page_size,
            0,
            0x0D,
            &[
                table_cell(
                    7,
                    &encode_record(&[
                        TestVal::Null,
                        TestVal::Text("Alice"),
                        TestVal::Int(1),
                        TestVal::Null,
                        TestVal::Text("ok"),
                    ]),
                ),
                overflow_cell,
            ],
        );

        // Page 3: kv WITHOUT ROWID (Index Leaf 0x0A, record stores PK 'k' first then 'val')
        let page3 = build_leaf_page(
            page_size,
            0,
            0x0A,
            &[index_cell(&encode_record(&[
                TestVal::Text("theme"),
                TestVal::Text("dark"),
            ]))],
        );

        // Page 4: overflow page for Bob's long note
        let mut page4 = vec![0u8; page_size];
        let rest = &overflow_payload[local..];
        page4[4..4 + rest.len()].copy_from_slice(rest);

        let mut db = Vec::new();
        db.extend_from_slice(&page1);
        db.extend_from_slice(&page2);
        db.extend_from_slice(&page3);
        db.extend_from_slice(&page4);

        let table = read_with_wal(&db, None).expect("valid sqlite");
        assert_eq!(table.sheets.len(), 2);
        let users = &table.sheets[0];
        assert_eq!(users.name, "users");
        assert_eq!(
            users
                .headers
                .iter()
                .map(|h| (h.name.as_str(), h.type_name.as_str(), h.primary_key))
                .collect::<Vec<_>>(),
            [
                ("id", "INTEGER", true),
                ("name", "TEXT", false),
                ("score", "REAL", false),
                ("raw", "BLOB", false),
                ("note", "TEXT", false),
            ]
        );
        assert_eq!(
            users.row(0).collect::<Vec<_>>(),
            ["7", "Alice", "1", "NULL", "ok"]
        );
        assert_eq!(
            users.row(1).collect::<Vec<_>>(),
            ["42", "Bob", "-12.5", "0xdeadbeef", long_note.as_str()]
        );

        // WITHOUT ROWID reorders record [k, val] back to CREATE TABLE column order [val, k].
        let kv = &table.sheets[1];
        assert_eq!(kv.name, "kv");
        assert_eq!(
            kv.headers
                .iter()
                .map(|h| (h.name.as_str(), h.type_name.as_str(), h.primary_key))
                .collect::<Vec<_>>(),
            [("val", "TEXT", false), ("k", "TEXT", true)]
        );
        assert_eq!(kv.row(0).collect::<Vec<_>>(), ["dark", "theme"]);

        // WAL: frame 1 commits updated kv='light'; frame 2 updates kv='uncommitted' with commit=0.
        let page3_committed = build_leaf_page(
            page_size,
            0,
            0x0A,
            &[index_cell(&encode_record(&[
                TestVal::Text("theme"),
                TestVal::Text("light"),
            ]))],
        );
        let page3_uncommitted = build_leaf_page(
            page_size,
            0,
            0x0A,
            &[index_cell(&encode_record(&[
                TestVal::Text("theme"),
                TestVal::Text("uncommitted"),
            ]))],
        );
        let wal = build_wal(
            page_size,
            &[(3, 4, &page3_committed), (3, 0, &page3_uncommitted)],
        );
        let with_wal = read_with_wal(&db, Some(&wal)).expect("valid sqlite+wal");
        assert_eq!(
            with_wal.sheets[1].row(0).collect::<Vec<_>>(),
            ["light", "theme"]
        );

        // Invalid magic is rejected cleanly.
        assert!(read_with_wal(b"not a sqlite database", None).is_err());
    }
}
