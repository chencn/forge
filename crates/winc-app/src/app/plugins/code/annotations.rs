//! 代码插件在文档各行上显示的标注：行尾的文字与行号栏的图标，由 `winc/setDecorations` 设置，
//! 点击时发出 `winc/decorationClicked`，声明了菜单时先弹出菜单。
//!
//! 标注按文档保存，文档关闭或进程停止时去掉，与颜色和行标记共用字节限额。没有标注的文档绘制时
//! 只多一次空表的查询。

pub(super) mod icons;
mod menu;

use cpui_render::Color;
use winc_editor::{Document, DocumentId};
use winc_theme::Palette;

use super::messages::{Inbound, MAX_INTEGER, Reason, integer, plain, valid_id};
use super::*;
use crate::app::lsp::Shift;
use crate::app::plugins::interface::builtin_icon;
use crate::app::plugins::pages::{SpanColor, Tone};

pub(super) use icons::IconFiles;
use icons::{IconCell, IconPaths, NoteIcon};
pub(crate) use menu::NoteMenu;

const METHOD: &str = "winc/setDecorations";
/// 一条消息中最多的标注数。
pub(super) const MAX_ITEMS: usize = 10_000;
/// 行尾文字最多保留的字符数。
pub(super) const MAX_TEXT: usize = 200;
/// 悬停提示最多保留的字符数。
pub(super) const MAX_TOOLTIP: usize = 1000;
/// 一个标注的菜单最多的项数。
pub(super) const MAX_MENU: usize = 32;
/// 菜单项标题最多保留的字符数。
const MAX_MENU_TITLE: usize = 200;

/// 标注的颜色，绘制时才换成主题的颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoteColor {
    /// 提示色调。
    Tone(Tone),
    /// 终端颜色或 `#rrggbb`。
    Given(SpanColor),
    /// 主题中的颜色。
    Shade(Shade),
}

/// 可以按名称使用的主题颜色，色调之外的部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shade {
    Text,
    Muted,
    Accent,
    Added,
    Modified,
    Deleted,
}

impl NoteColor {
    /// 主题颜色的名称，色调的名称同样可用。
    pub(super) const SHADES: [(&'static str, Shade); 6] = [
        ("text", Shade::Text),
        ("muted", Shade::Muted),
        ("accent", Shade::Accent),
        ("added", Shade::Added),
        ("modified", Shade::Modified),
        ("deleted", Shade::Deleted),
    ];

    /// 读取颜色：`#rrggbb`、`ansi:` 加终端颜色名、色调或主题颜色的名称。
    fn parse(value: &Json) -> Option<Self> {
        if let Some(given) = nodes::color(Some(value)) {
            return Some(Self::Given(given));
        }
        let name = value.as_str()?;
        if let Some(tone) = Tone::parse(name) {
            return Some(Self::Tone(tone));
        }
        (Self::SHADES.iter())
            .find(|(each, _)| *each == name)
            .map(|&(_, shade)| Self::Shade(shade))
    }

    /// 在主题 `palette` 中的颜色。
    pub(crate) fn of(self, palette: &Palette) -> Color {
        match self {
            Self::Tone(tone) => tone.color(palette),
            Self::Given(color) => color.color(palette),
            Self::Shade(shade) => match shade {
                Shade::Text => palette.text,
                Shade::Muted => palette.text_muted,
                Shade::Accent => palette.accent,
                Shade::Added => palette.git_added,
                Shade::Modified => palette.git_modified,
                Shade::Deleted => palette.git_deleted,
            },
        }
    }
}

/// 标注菜单中的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuItem {
    /// 选中时发回的标识。
    id: Box<str>,
    title: Box<str>,
    icon: Option<NoteIcon>,
    disabled: bool,
}

/// 一行上的一个标注，行尾文字与图标至少有一个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    /// 标注版本中的行，从 0 起。
    line: usize,
    /// 行尾的文字，空串表示没有。
    pub(crate) text: Box<str>,
    /// 行号栏的图标。
    icon: Option<NoteIcon>,
    /// 文字与图标的颜色，没有时用淡色。
    pub(crate) color: Option<NoteColor>,
    /// 悬停提示，空串表示没有。
    tooltip: Box<str>,
    /// 悬停提示开头的图标及其颜色。
    tooltip_icon: Option<(NoteIcon, Option<NoteColor>)>,
    /// 点击时发回的标识，没有时不能点击。
    id: Option<Box<str>>,
    /// 点击时弹出的菜单，为空时点击立即发回标识。
    menu: Box<[MenuItem]>,
}

impl Note {
    /// 鼠标指着标注时是否有提示或可以点击。
    pub(crate) fn responds(&self) -> bool {
        self.id.is_some() || !self.tooltip.is_empty()
    }
}

/// 屏幕上一个标注的位置信息，鼠标据此找到它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteKey {
    /// 标注所属的一次 `winc/setDecorations` 的序号。
    serial: u64,
    /// 在该次标注中的序号。
    index: usize,
    /// 当前文本中的行，从 0 起。
    line: usize,
    /// 是否为行号栏中的图标，否则为行尾的文字。
    gutter: bool,
}

/// 当前文本的一行上绘制的一个标注。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShownNote<'a> {
    /// 位置信息，指向行尾的文字。
    pub(crate) key: NoteKey,
    pub(crate) note: &'a Note,
    plugin: &'a str,
    provider: &'a Provider,
}

impl<'a> ShownNote<'a> {
    /// 指向行号栏中图标的位置信息。
    pub(crate) fn gutter(&self) -> NoteKey {
        NoteKey {
            gutter: true,
            ..self.key
        }
    }

    /// 以 `center` 为中心、颜色 `color` 在行号栏绘制图标，裁剪到 `clip`。`winc:run` 绘制为实心
    /// 三角形。
    pub(crate) fn draw_icon(
        &self,
        app: &App,
        frame: &mut cpui_render::Frame<'_>,
        center: (f32, f32),
        color: Color,
        clip: Rect,
    ) {
        match self.icon() {
            Some(PageIcon::Line(line)) if builtin_icon("run") == Some(line) => {
                crate::icons::play_solid(frame, center, color, clip);
            }
            Some(icon) => app.draw_page_icon(frame, &icon, center, color, clip),
            None => {}
        }
    }

    /// 行号栏的图标，插件自带的图标尚未读取完或无法读取时为 `None`。
    fn icon(&self) -> Option<PageIcon> {
        self.provider.icon(self.note.icon?)
    }

    /// 是否有可以绘制的行号栏图标。
    pub(crate) fn has_icon(&self) -> bool {
        (self.note.icon).is_some_and(|icon| self.provider.has_icon(icon))
    }
}

/// `winc/setDecorations` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NotesUpdate {
    document: u64,
    revision: u64,
    /// 按行排列，同一行内保持给出的先后。
    items: Vec<Note>,
    /// 各标注引用的插件自带图标的相对路径。
    icons: Vec<Box<str>>,
}

/// 一个插件为一个文档给出的标注。
#[derive(Debug)]
struct Provider {
    owner: std::sync::Weak<()>,
    serial: u64,
    /// 标注对应的文档版本。
    revision: u64,
    /// 该版本文本的行数。
    lines: usize,
    items: Vec<Note>,
    /// 各标注引用的插件自带图标。
    icons: Vec<IconCell>,
}

/// 一个文档的标注，按插件标识排列。
#[derive(Debug, Default)]
pub(super) struct Notes(BTreeMap<String, Provider>);

impl Notes {
    pub(super) fn contains(&self, name: &str) -> bool {
        (self.0.get(name)).is_some_and(|provider| provider.owner.strong_count() != 0)
    }

    pub(super) fn bytes(&self) -> usize {
        let note = |note: &Note| {
            let menu = |item: &MenuItem| size_of::<MenuItem>() + item.id.len() + item.title.len();
            note.text.len()
                + note.tooltip.len()
                + note.id.as_ref().map_or(0, |id| id.len())
                + note.menu.iter().map(menu).sum::<usize>()
        };
        (self.0.iter())
            .map(|(name, provider)| {
                name.capacity()
                    + 256
                    + provider.items.capacity() * size_of::<Note>()
                    + provider.items.iter().map(note).sum::<usize>()
            })
            .sum()
    }
}

/// 去掉插件 `plugin` 为文档 `id` 给出的标注。
pub(super) fn forget_notes(notes: &mut HashMap<DocumentId, Notes>, id: DocumentId, plugin: &str) {
    if let Some(entry) = notes.get_mut(&id) {
        entry.0.remove(plugin);
        if entry.0.is_empty() {
            notes.remove(&id);
        }
    }
}

/// 一帧中绘制的标注：各插件的标注与标注版本之后的修改。
#[derive(Debug, Default)]
pub(crate) struct ShownNotes<'a>(Vec<(&'a str, &'a Provider, Option<Shift>)>);

impl<'a> ShownNotes<'a> {
    /// 当前文本第 `line` 行上的标注。
    pub(crate) fn on(&self, line: usize) -> impl Iterator<Item = ShownNote<'a>> {
        self.0.iter().flat_map(move |&(plugin, provider, shift)| {
            let marked = match shift {
                None => Some(line),
                // 整行移到别处的标注只显示在移到的行上。
                Some(shift) => (shift.map(line).map(|(marked, _)| marked))
                    .filter(|&at| shift.forward(at).is_some_and(|(back, _)| back == line)),
            };
            let items = &provider.items;
            let range = marked.map_or(0..0, |marked| {
                items.partition_point(|note| note.line < marked)
                    ..items.partition_point(|note| note.line <= marked)
            });
            range.map(move |index| ShownNote {
                key: NoteKey {
                    serial: provider.serial,
                    index,
                    line,
                    gutter: false,
                },
                note: &items[index],
                plugin,
                provider,
            })
        })
    }
}

/// 读取 `item` 中的可选字段 `key`，字段缺失或为 `null` 时返回 `Some(None)`，无效时返回 `None`。
fn optional<'a, T>(
    item: &'a Json,
    key: &str,
    read: impl FnOnce(&'a Json) -> Option<T>,
) -> Option<Option<T>> {
    match item.get(key) {
        None | Some(Json::Null) => Some(None),
        Some(value) => read(value).map(Some),
    }
}

/// 读取一个菜单项。
fn menu_item(item: &Json, icons: &mut IconPaths) -> Option<MenuItem> {
    let id = item.get("id")?.as_str().filter(|id| valid_id(id))?;
    let title = plain(item.get("title")?.as_str()?, MAX_MENU_TITLE, false);
    let title = title.trim();
    (!title.is_empty()).then_some(())?;
    Some(MenuItem {
        id: Box::from(id),
        title: Box::from(title),
        icon: optional(item, "icon", |icon| icons.read(icon))?,
        disabled: optional(item, "disabled", Json::as_bool)?.unwrap_or_default(),
    })
}

/// 读取一个标注，引用的插件自带图标记入 `icons`。
fn note(item: &Json, icons: &mut IconPaths) -> Option<Note> {
    let line = integer(item.get("line"), 1.0, MAX_INTEGER)?;
    let text = |key, max, multiline| match item.get(key) {
        None | Some(Json::Null) => Some(Box::default()),
        Some(Json::String(text)) => Some(Box::from(plain(text, max, multiline).trim())),
        Some(_) => None,
    };
    let tone = optional(item, "tone", |tone| Tone::parse(tone.as_str()?))?;
    let color = optional(item, "color", NoteColor::parse)?;
    let tooltip_color = optional(item, "tooltipIconColor", NoteColor::parse)?;
    let tooltip_icon = optional(item, "tooltipIcon", |icon| icons.read(icon))?;
    let id = optional(item, "id", |id| id.as_str().filter(|id| valid_id(id)))?;
    let menu = optional(item, "menu", |menu| {
        (menu.as_array()?.iter())
            .map(|each| menu_item(each, icons))
            .collect::<Option<Box<[_]>>>()
            .filter(|menu| menu.len() <= MAX_MENU && (menu.is_empty() || id.is_some()))
    })?;
    let note = Note {
        line: usize::try_from(line).ok()? - 1,
        text: text("text", MAX_TEXT, false)?,
        icon: optional(item, "icon", |icon| icons.read(icon))?,
        color: color.or(tone.map(NoteColor::Tone)),
        tooltip: text("tooltip", MAX_TOOLTIP, true)?,
        tooltip_icon: tooltip_icon.map(|icon| (icon, tooltip_color)),
        id: id.map(Box::from),
        menu: menu.unwrap_or_default(),
    };
    (note.icon.is_some() || !note.text.is_empty()).then_some(note)
}

/// 读取 `winc/setDecorations` 的参数。
pub(super) fn set_decorations(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let number = |field| integer(params.get(field), 0.0, MAX_INTEGER).ok_or_else(|| bad(field));
    let mut icons = IconPaths::default();
    let mut items = (params.get("items").and_then(Json::as_array))
        .filter(|items| items.len() <= MAX_ITEMS)
        .and_then(|items| {
            (items.iter())
                .map(|item| note(item, &mut icons))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| bad("items"))?;
    items.sort_by_key(|note| note.line);
    Ok(Inbound::SetDecorations(NotesUpdate {
        document: number("document")?,
        revision: number("revision")?,
        items,
        icons: icons.into_paths(),
    }))
}

impl App {
    /// 以 `update` 替换插件 `plugin` 为文档给出的标注。版本须是最近发给插件的版本之一，且不早于
    /// 此前标注的版本，否则忽略。插件没有跟踪该文档时写入输出记录。
    pub(super) fn code_set_decorations(&mut self, plugin: &str, update: NotesUpdate) {
        let id = DocumentId(update.document);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let code = &mut plugins.code;
        let Some(process) = code.running.get_mut(plugin) else {
            return;
        };
        let followed = (process.followed.get_mut(&id))
            .filter(|_| self.editor.plugin_document_index(id).is_some());
        let Some(followed) = followed else {
            let text = t!(
                "plugin-log-code-decorations-unfollowed",
                document = update.document
            );
            return self.code_log(plugin, &text);
        };
        if followed.refresh != decorations::Refresh::Current {
            return;
        }
        let sent = followed.sent.iter().find(|&&(at, _)| at == update.revision);
        let Some(&(_, lines)) = sent else {
            return;
        };
        if (followed.annotated).is_some_and(|last| update.revision < last) {
            return;
        }
        followed.annotated = Some(update.revision);
        let mut items = update.items;
        items.truncate(items.partition_point(|note| note.line < lines));
        if items.is_empty() {
            forget_notes(&mut code.notes, id, plugin);
        } else {
            code.note_serial += 1;
            let folder = (plugins.active.code.get(plugin)).map(|spec| &spec.launch);
            let window = self.window.handle.as_ref();
            let icons = code.note_icons.cells(plugin, folder, &update.icons, window);
            let provider = Provider {
                owner: Arc::downgrade(&process.owner),
                serial: code.note_serial,
                revision: update.revision,
                lines,
                items,
                icons,
            };
            let notes = code.notes.entry(id).or_default();
            notes.0.insert(plugin.to_owned(), provider);
        }
        code.trim(id, &self.editor);
        self.request_redraw();
    }

    /// 文档 `doc` 这一帧要绘制的标注，没有时为空。
    pub(crate) fn plugin_notes(&self, doc: &Document) -> ShownNotes<'_> {
        let notes = (self.plugins.as_ref()).and_then(|p| p.code.notes.get(&doc.id));
        let Some(notes) = notes else {
            return ShownNotes::default();
        };
        let shown = (notes.0.iter())
            .filter(|(_, provider)| provider.owner.strong_count() != 0)
            .filter_map(|(plugin, provider)| {
                if provider.revision == doc.revision {
                    return Some((plugin.as_str(), provider, None));
                }
                let edit = doc.byte_span_since(provider.revision)?;
                let shift = Shift::new(doc.text().rope()?, &edit, provider.lines)?;
                Some((plugin.as_str(), provider, Some(shift)))
            });
        ShownNotes(shown.collect())
    }
}
