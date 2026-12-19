//! 程序状态协议（OSC 7501，修订 0.4）：程序报告自己空闲、运行中、已完成、等用户处理还是出错。
//!
//! 一个终端保存多条记录，按 `id`（`a/b` 形式的层级）区分，没有 `id` 的是根记录。一次报告整个
//! 替换它那条记录；`state=clear` 删掉那条记录和它下面的全部记录，没有 `id` 时全部删掉。记录最多
//! [`MAX_RECORDS`] 条，满了先去掉最久没有更新的。进程退出、出现新的提示符时去掉运行中和等用户
//! 处理的记录，已完成和出错的留着。
//!
//! 报告不合规（超长、base64 无效、含控制字符、`id` 不合语法、缺 `state`）时整条丢弃。

use std::collections::BTreeMap;

use crate::protocol::{ProgramStatus, StatusKind, StatusState};

/// 一个终端最多保存的记录数。
const MAX_RECORDS: usize = 256;
/// 一条序列的正文（`7501;` 之后、结束符之前）的字节上限：整条序列不超过 4096 字节。
const MAX_BODY: usize = 4096 - "\x1b]7501;".len() - 1;
/// 键的字节上限。
const MAX_KEY: usize = 16;
/// `app` 的字节上限。
const MAX_APP: usize = 32;
/// `id` 的字节上限、每一段的字节上限和层数上限。
const MAX_ID: usize = 128;
const MAX_ID_SEGMENT: usize = 32;
const MAX_ID_DEPTH: usize = 8;
/// `title` 编码后、解码后的字节上限。
const MAX_TITLE: (usize, usize) = (256, 192);
/// `msg` 编码后、解码后的字节上限。
const MAX_MSG: (usize, usize) = (2732, 2048);

/// OSC 9;4 进度序列使用的内部记录标识：含 NUL 字节，不与合法的 OSC 7501 `id` 冲突。
const OSC9_4_ID: &str = "\0osc9_4";

/// 回答功能查询（`OSC 7501;?`）的内容：支持的全部状态和停住的原因。
pub(super) const FEATURES: &str =
    "?:states=idle,working,done,blocked,error:kinds=permission,question,auth";

/// 一条解析好的序列。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Message {
    /// 设置一条记录：记录的 `id`（根记录为空）和内容。
    Set(String, ProgramStatus),
    /// 删掉一条记录和它下面的记录；`id` 为空时全部删掉。
    Clear(String),
    /// 功能查询。
    Query,
}

/// 解析一条序列的正文；不合规时返回 `None`，整条丢弃。
///
/// 写错的键值对跳过，不认识的键忽略，同一个键写了几次时以最后一次为准；任何一项超长、
/// `title` 和 `msg` 不是有效的 base64 编码的 UTF-8 文字或含控制字符时整条丢弃。
pub(super) fn parse(body: &[u8]) -> Option<Message> {
    if body.len() > MAX_BODY {
        return None;
    }
    let parts = body.split(|&b| b == b':');
    if parts.clone().next().is_some_and(|p| p.trim_ascii() == b"?") {
        return Some(Message::Query);
    }
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    for part in parts {
        let Some(eq) = part.iter().position(|&b| b == b'=') else {
            continue;
        };
        let (key, value) = (part[..eq].trim_ascii(), part[eq + 1..].trim_ascii());
        if key.len() > MAX_KEY {
            return None;
        }
        if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
            continue;
        }
        let key = std::str::from_utf8(key).ok()?;
        let limit = match key {
            "app" => MAX_APP,
            "title" => MAX_TITLE.0,
            "msg" => MAX_MSG.0,
            "id" => MAX_ID,
            _ => usize::MAX,
        };
        if value.len() > limit {
            return None;
        }
        let valid = value.iter().all(|&b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-')
        });
        match (valid, key) {
            // 跳过写错的 `id` 会把报告记到根记录上：整条丢弃。
            (false, "id") => return None,
            (false, _) => continue,
            (true, _) => {
                fields.insert(key, std::str::from_utf8(value).ok()?);
            }
        }
    }
    let id = fields.get("id").copied().unwrap_or_default();
    if !id.is_empty() && !valid_id(id) {
        return None;
    }
    let title = text(fields.get("title").copied(), MAX_TITLE)?;
    let msg = text(fields.get("msg").copied(), MAX_MSG)?;
    let state = match *fields.get("state")? {
        "clear" => return Some(Message::Clear(id.to_owned())),
        "idle" => StatusState::Idle,
        "working" => StatusState::Working,
        "done" => StatusState::Done,
        "blocked" => StatusState::Blocked,
        "error" => StatusState::Error,
        _ => return None,
    };
    let kind = match fields
        .get("kind")
        .copied()
        .filter(|_| state == StatusState::Blocked)
    {
        Some("permission") => Some(StatusKind::Permission),
        Some("question") => Some(StatusKind::Question),
        Some("auth") => Some(StatusKind::Auth),
        _ => None,
    };
    let progress = fields
        .get("progress")
        .filter(|_| matches!(state, StatusState::Working | StatusState::Blocked))
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .filter(|v| v.trim_start_matches('0').len() <= 3)
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|&n| n <= 100)
        .map(|n| n as u8);
    let app = (fields.get("app").copied())
        .filter(|a| !a.is_empty() && a.bytes().all(name_byte))
        .map(str::to_owned);
    let status = ProgramStatus {
        state,
        kind,
        progress,
        app,
        title,
        msg,
    };
    Some(Message::Set(id.to_owned(), status))
}

/// 解析 `ConEmu` / Windows Terminal 进度序列 `OSC 9;4;<state>[;<progress>]`；`params` 为 `9;4;`
/// 之后的参数（即 `[state]` 或 `[state, progress]`）。不合规时返回 `None`。
///
/// - `0`：清除进度
/// - `1`：正常进度（`progress` 为 0–100，省略或非数字时视为不确定进度）
/// - `2`：错误
/// - `3`：不确定进度（indeterminate）
/// - `4`：暂停（映射到等用户处理）
pub(super) fn parse_osc9_4(params: &[&[u8]]) -> Option<Message> {
    let state = std::str::from_utf8(params.first()?.trim_ascii()).ok()?;
    let progress = params
        .get(1)
        .and_then(|raw| std::str::from_utf8(raw.trim_ascii()).ok())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u16>().ok())
        .map(|n| n.min(100) as u8);
    let (state, progress) = match state {
        "0" => return Some(Message::Clear(OSC9_4_ID.to_owned())),
        "1" => (StatusState::Working, progress),
        "2" => (StatusState::Error, None),
        "3" => (StatusState::Working, None),
        "4" => (StatusState::Blocked, progress),
        _ => return None,
    };
    Some(Message::Set(
        OSC9_4_ID.to_owned(),
        ProgramStatus {
            state,
            kind: None,
            progress,
            app: None,
            title: None,
            msg: None,
        },
    ))
}

/// `id` 是否合语法：用 `/` 分开的 1 至 8 段，每段 1 至 32 个字母、数字或 `_.+-`。
fn valid_id(id: &str) -> bool {
    let segments: Vec<&str> = id.split('/').collect();
    segments.len() <= MAX_ID_DEPTH
        && segments
            .iter()
            .all(|s| !s.is_empty() && s.len() <= MAX_ID_SEGMENT && s.bytes().all(name_byte))
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

/// 解码 `title`、`msg`：空值视为没写；超长、不是有效的 base64 或 UTF-8、含控制字符时为
/// `None`（整条丢弃）。
fn text(value: Option<&str>, (encoded, decoded): (usize, usize)) -> Option<Option<String>> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Some(None);
    };
    if value.len() > encoded || value.len() % 4 != 0 {
        return None;
    }
    let bytes = super::perform::base64(value.as_bytes())?;
    let text = String::from_utf8(bytes).ok()?;
    (text.len() <= decoded && !text.chars().any(char::is_control)).then_some(Some(text))
}

/// 一个终端的全部记录。
#[derive(Debug, Default)]
pub(super) struct Records {
    /// 记录的 `id`（根记录为空）→（内容，最后更新的序号）。
    records: BTreeMap<String, (ProgramStatus, u64)>,
    /// 更新的序号，记录满了时去掉序号最小的。
    clock: u64,
}

impl Records {
    /// 按 `message` 改动记录，返回最要紧的一条是否变了。
    pub(super) fn apply(&mut self, message: Message) -> bool {
        let before = self.summary();
        match message {
            Message::Set(id, status) => {
                self.clock += 1;
                if !self.records.contains_key(&id) && self.records.len() >= MAX_RECORDS {
                    let oldest = (self.records.iter())
                        .min_by_key(|(_, (_, touched))| *touched)
                        .map(|(id, _)| id.clone());
                    if let Some(oldest) = oldest {
                        self.records.remove(&oldest);
                    }
                }
                self.records.insert(id, (status, self.clock));
            }
            Message::Clear(id) => self.records.retain(|key, _| !within(&id, key)),
            Message::Query => {}
        }
        self.summary() != before
    }

    /// 进程退出或出现新的提示符：去掉运行中和等用户处理的记录，返回最要紧的一条是否变了。
    pub(super) fn end_transient(&mut self) -> bool {
        let before = self.summary();
        self.records.retain(|_, (status, _)| {
            !matches!(status.state, StatusState::Working | StatusState::Blocked)
        });
        self.summary() != before
    }

    /// 终端复位：去掉全部记录，返回是否有记录。
    pub(super) fn clear(&mut self) -> bool {
        let had = !self.records.is_empty();
        self.records.clear();
        had
    }

    /// 最要紧的一条记录：状态按等用户处理、出错、运行中、已完成、空闲的顺序，同一状态取最近
    /// 更新的；没有写 `app` 的记录取最近的上层记录写的。
    pub(super) fn summary(&self) -> Option<ProgramStatus> {
        let (id, (status, _)) =
            (self.records.iter()).max_by_key(|(_, (status, touched))| (status.state, *touched))?;
        let mut status = status.clone();
        if status.app.is_none() {
            let mut key = id.as_str();
            while status.app.is_none() && !key.is_empty() {
                key = key.rfind('/').map_or("", |i| &key[..i]);
                status.app = (self.records.get(key)).and_then(|(s, _)| s.app.clone());
            }
        }
        Some(status)
    }
}

/// `key` 是否为 `ancestor` 本身或在它下面；`ancestor` 为空（根）时包括全部记录。
fn within(ancestor: &str, key: &str) -> bool {
    ancestor.is_empty()
        || key == ancestor
        || key
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc9_4_progress_maps_to_status_and_coexists_with_osc7501() {
        let mut records = Records::default();

        // 9;4;3 indeterminate -> Working(None)
        assert!(records.apply(parse_osc9_4(&[b"3"]).unwrap()));
        let summary = records.summary().unwrap();
        assert_eq!(summary.state, StatusState::Working);
        assert_eq!(summary.progress, None);

        // 9;4;1;42 -> Working(Some(42)), 超过 100 截断到 100
        assert!(records.apply(parse_osc9_4(&[b"1", b"42"]).unwrap()));
        assert_eq!(records.summary().unwrap().progress, Some(42));
        assert!(records.apply(parse_osc9_4(&[b"1", b"150"]).unwrap()));
        assert_eq!(records.summary().unwrap().progress, Some(100));

        // 9;4;4;70 paused -> Blocked(Some(70))
        assert!(records.apply(parse_osc9_4(&[b"4", b"70"]).unwrap()));
        let summary = records.summary().unwrap();
        assert_eq!(summary.state, StatusState::Blocked);
        assert_eq!(summary.progress, Some(70));

        // 与 OSC 7501 共存：9;4;0 只清除 9;4 记录，不清除 7501 记录。
        assert!(records.apply(parse(b"state=done:app=pi").unwrap()));
        assert!(records.apply(parse_osc9_4(&[b"0"]).unwrap()));
        let summary = records.summary().unwrap();
        assert_eq!(summary.state, StatusState::Done);
        assert_eq!(summary.app.as_deref(), Some("pi"));

        // 9;4;3 在新提示符或进程退出时随 end_transient 清除。
        assert!(records.apply(parse_osc9_4(&[b"3"]).unwrap()));
        assert_eq!(records.summary().unwrap().state, StatusState::Working);
        assert!(records.end_transient());
        assert_eq!(records.summary().unwrap().state, StatusState::Done);

        // 9;4;2 error -> Error
        assert!(records.apply(parse_osc9_4(&[b"2"]).unwrap()));
        assert_eq!(records.summary().unwrap().state, StatusState::Error);
    }
}
