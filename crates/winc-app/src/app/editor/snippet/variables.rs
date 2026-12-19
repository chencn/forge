use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use winc_core::{Selection, movement, text::Lines};
use winc_editor::Document;
use winc_editor::snippet::Variable;

use super::super::clipboard::Clipboard;

#[derive(Default)]
pub(super) struct Shared {
    clock: Option<Clock>,
    clipboard: Option<Option<String>>,
}

impl Shared {
    pub(super) fn resolve(
        &mut self,
        doc: &Document,
        selection: Selection,
        root: Option<&Path>,
        clipboard: &mut Clipboard,
        name: &str,
    ) -> Variable {
        self.resolve_inner(doc, selection, root, Some(clipboard), name)
    }

    pub(super) fn resolve_preview(
        &mut self,
        doc: &Document,
        selection: Selection,
        root: Option<&Path>,
        name: &str,
    ) -> Variable {
        self.resolve_inner(doc, selection, root, None, name)
    }

    fn resolve_inner(
        &mut self,
        doc: &Document,
        selection: Selection,
        root: Option<&Path>,
        clipboard: Option<&mut Clipboard>,
        name: &str,
    ) -> Variable {
        let path = doc.path.as_deref();
        let text = doc.text();
        let at = selection.head;
        let line = text.line_of(at);
        let language = doc.highlighter.language();
        let value = match name {
            "TM_SELECTED_TEXT" => {
                (!selection.is_empty()).then(|| text.substring(selection.from(), selection.to()))
            }
            "TM_CURRENT_LINE" => Some(text.substring(text.line_start(line), text.line_end(line))),
            "TM_CURRENT_WORD" => {
                let (start, end) = movement::word_at(text, at);
                text.char_at(start)
                    .filter(|&ch| start != end && movement::word_class(ch).is_word())
                    .map(|_| text.substring(start, end))
            }
            "TM_LINE_INDEX" => Some(line.to_string()),
            "TM_LINE_NUMBER" => Some((line + 1).to_string()),
            "TM_FILENAME" => path.and_then(Path::file_name).map(lossy),
            "TM_FILENAME_BASE" => path.and_then(Path::file_stem).map(lossy),
            "TM_DIRECTORY" => path.and_then(Path::parent).map(display_path),
            "TM_FILEPATH" => path.map(display_path),
            "RELATIVE_FILEPATH" => path.map(|path| {
                root.and_then(|root| winc_backend::relative_lossy(path, root))
                    .unwrap_or_else(|| display_path(path))
            }),
            "WORKSPACE_NAME" => root.and_then(Path::file_name).map(lossy),
            "WORKSPACE_FOLDER" => root.map(display_path),
            "CLIPBOARD" => clipboard.and_then(|clipboard| {
                self.clipboard
                    .get_or_insert_with(|| clipboard.text())
                    .clone()
            }),
            "LINE_COMMENT" => language.line_comments.first().map(|s| (*s).into()),
            "BLOCK_COMMENT_START" => language.block_comments.first().map(|&(s, _)| s.into()),
            "BLOCK_COMMENT_END" => language.block_comments.first().map(|&(_, s)| s.into()),
            "RANDOM" => Some(format!("{:06}", random() % 1_000_000)),
            "RANDOM_HEX" => Some(format!("{:06x}", random() & 0xff_ffff)),
            "UUID" => Some(uuid()),
            _ => return self.clock_var(name),
        };
        value.map_or(Variable::Unavailable, Variable::Value)
    }

    fn clock_var(&mut self, name: &str) -> Variable {
        const NAMES: [&str; 13] = [
            "CURRENT_YEAR",
            "CURRENT_YEAR_SHORT",
            "CURRENT_MONTH",
            "CURRENT_MONTH_NAME",
            "CURRENT_MONTH_NAME_SHORT",
            "CURRENT_DATE",
            "CURRENT_DAY_NAME",
            "CURRENT_DAY_NAME_SHORT",
            "CURRENT_HOUR",
            "CURRENT_MINUTE",
            "CURRENT_SECOND",
            "CURRENT_SECONDS_UNIX",
            "CURRENT_TIMEZONE_OFFSET",
        ];
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        const DAYS: [&str; 7] = [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ];
        if !NAMES.contains(&name) {
            return Variable::Unknown;
        }
        let clock = self.clock.get_or_insert_with(Clock::now);
        let (y, m, d, h, min, s) = clock.parts;
        let month = MONTHS[(m - 1) as usize];
        let day = DAYS[((clock.day + 3).rem_euclid(7)) as usize];
        Variable::Value(match name {
            "CURRENT_YEAR" => format!("{y:04}"),
            "CURRENT_YEAR_SHORT" => format!("{:02}", y.rem_euclid(100)),
            "CURRENT_MONTH" => format!("{m:02}"),
            "CURRENT_MONTH_NAME" => month.into(),
            "CURRENT_MONTH_NAME_SHORT" => month[..3].into(),
            "CURRENT_DATE" => format!("{d:02}"),
            "CURRENT_DAY_NAME" => day.into(),
            "CURRENT_DAY_NAME_SHORT" => day[..3].into(),
            "CURRENT_HOUR" => format!("{h:02}"),
            "CURRENT_MINUTE" => format!("{min:02}"),
            "CURRENT_SECOND" => format!("{s:02}"),
            "CURRENT_SECONDS_UNIX" => clock.unix.to_string(),
            "CURRENT_TIMEZONE_OFFSET" => {
                let offset = clock.offset.unsigned_abs() / 60;
                let sign = if clock.offset < 0 { '-' } else { '+' };
                format!("{sign}{:02}:{:02}", offset / 60, offset % 60)
            }
            _ => return Variable::Unknown,
        })
    }
}

fn display_path(path: &Path) -> String {
    winc_backend::native_lossy(path).into_owned()
}

fn lossy(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().into_owned()
}

fn random() -> u64 {
    RandomState::new().hash_one(0u8)
}

fn uuid() -> String {
    let a = random();
    let b = random();
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        (a & 0xfff) | 0x4000,
        (b >> 48) & 0x3fff | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

struct Clock {
    unix: i64,
    parts: (i32, i32, i32, i32, i32, i32),
    day: i64,
    offset: i64,
}

impl Clock {
    fn now() -> Self {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |span| span.as_secs() as i64);
        let parts = crate::system::local_time_at(unix);
        let (y, m, d, h, min, s) = parts;
        let day = crate::system::days_from_civil(y.into(), m.into(), d.into());
        let offset = day * 86_400 + i64::from(h * 3600 + min * 60 + s) - unix;
        Self {
            unix,
            parts,
            day,
            offset,
        }
    }
}
