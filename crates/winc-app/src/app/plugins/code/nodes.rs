//! 页面节点的读取：校验插件给出的节点树，按上限截取，标识去重。在读取线程中调用。

use crate::app::plugins::pages::ButtonImage;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use winc_config::Json;

pub(super) mod controls;
pub(super) mod item_tree;
pub(super) mod media;
mod typeset;

pub(in crate::app::plugins) use media::{decode, image_mime, valid_key};

use super::messages::{MAX_TEXT, clip, openable, plain, valid_id};
use crate::app::plugins::pages::controls::{HIGH, InputKeys, InputKind};
use crate::app::plugins::pages::{
    LinkTarget, MAX_CODE_INPUTS, MAX_CONTROLS, MAX_DEPTH, MAX_FIELD_TEXT, MAX_INPUTS, MAX_METADATA,
    MAX_NODES, MAX_PAGE_CELLS, MAX_PAGE_TEXT, MAX_TREE_ITEMS, NodeKind, PageNode, RichText, Span,
    SpanColor, SpanStyle, Tone,
};
use winc_theme::ANSI_KEYS;

/// 一条消息中最多检查的节点数，无效节点和嵌套的节点也计入。
pub(super) const MAX_SCANNED: usize = 4 * MAX_NODES;
/// 节点标识最多的字符数，更长的标识被忽略。
pub(super) const MAX_ID: usize = 128;
/// 段落最多保留的字符数。
pub(super) const MAX_RICH: usize = 100_000;
/// 一个段落最多的文字段数。
pub(super) const MAX_SPANS: usize = 10_000;
/// 悬停提示最多保留的字符数。
pub(super) const MAX_TOOLTIP: usize = 500;
/// 代码块的语言标识最多保留的字符数。
pub(super) const MAX_LANGUAGE: usize = 32;
/// 列表最多的项数，更长的列表被忽略。
pub(super) const MAX_LIST_ITEMS: usize = 100;
/// 标签组最多的子节点数，更多的子节点被略去。
pub(super) const MAX_TABS: usize = 64;
/// 容器子节点之间间距的上限（逻辑像素）。
pub(super) const MAX_GAP: f64 = 64.0;

/// 图标在每个进程的读取线程中解析，最多保留两代，每代至多 128 项。
#[derive(Debug, Default)]
pub(super) struct PageIcons {
    folder: Option<PathBuf>,
    bytes: std::cell::Cell<usize>,
    current: RefCell<HashMap<String, Option<ButtonImage>>>,
    previous: RefCell<HashMap<String, Option<ButtonImage>>>,
}

impl PageIcons {
    /// 以插件目录为起点读取相对路径。
    pub(super) fn new(folder: PathBuf) -> Self {
        Self {
            folder: Some(folder),
            ..Self::default()
        }
    }

    fn get(&self, value: &Json) -> Option<ButtonImage> {
        let name = value.as_str().filter(|s| s.len() <= 1024)?;
        let mut current = self.current.borrow_mut();
        if let Some(icon) = current.get(name) {
            return icon.clone();
        }
        let mut previous = self.previous.borrow_mut();
        let icon = previous.remove(name).unwrap_or_else(|| {
            let icon = winc_config::plugin::ButtonIcon::from_json(value)?;
            if self.folder.is_none() && matches!(icon, winc_config::plugin::ButtonIcon::File(_)) {
                return None;
            }
            let image = ButtonImage::of(
                self.folder
                    .as_deref()
                    .unwrap_or_else(|| std::path::Path::new("")),
                &icon,
            )?;
            (image.bytes() <= MAX_METADATA).then_some(image)
        });
        let bytes = name.len() + 128 + icon.as_ref().map_or(0, ButtonImage::bytes);
        if current.len() == 128 || self.bytes.get() + bytes > MAX_METADATA {
            *previous = std::mem::take(&mut *current);
            self.bytes.set(0);
        }
        if bytes > MAX_METADATA {
            return icon;
        }
        self.bytes.set(self.bytes.get() + bytes);
        current.insert(name.to_owned(), icon.clone());
        icon
    }
}

/// 读取节点时的计数：各项上限剩余的量和已用过的标识。
#[derive(Debug)]
pub(super) struct Reader<'a> {
    icons: &'a PageIcons,
    /// 局部替换不允许截断内容。
    strict: bool,
    /// 还可以保留的文字字符数。
    text: usize,
    /// 还可以保留的表格单元格数。
    cells: usize,
    /// 还可以保留的树形列表的项数。
    items: usize,
    blocks: usize,
    /// 剩余的元数据字节数。
    metadata: usize,
    /// 已保留的节点数。
    nodes: usize,
    /// 已检查的节点数。
    scanned: usize,
    /// 已保留的控件数。
    controls: usize,
    /// 已保留的输入框数。
    inputs: usize,
    code_inputs: usize,
    /// 已用过的节点标识。
    ids: HashSet<Arc<str>>,
    /// 因无效或超出上限而没有保留的节点数。
    pub(super) dropped: usize,
}

impl<'a> Reader<'a> {
    /// 各项上限都未使用的计数。
    pub(super) fn new(icons: &'a PageIcons) -> Self {
        Self {
            icons,
            strict: false,
            text: MAX_PAGE_TEXT,
            cells: MAX_PAGE_CELLS,
            items: MAX_TREE_ITEMS,
            blocks: super::super::pages::MAX_BLOCKS,
            metadata: MAX_METADATA,
            nodes: 0,
            scanned: 0,
            controls: 0,
            inputs: 0,
            code_inputs: 0,
            ids: HashSet::new(),
            dropped: 0,
        }
    }

    /// 读取局部替换的完整子树。
    pub(super) fn replacement(icons: &'a PageIcons) -> Self {
        Self {
            strict: true,
            ..Self::new(icons)
        }
    }

    /// 读取 `items` 中的节点，`depth` 为它们外面的容器层数。无效的节点、超出输入框和控件数
    /// 上限或标识重复的输入框、放不进页面文字总量的节点被略去，保留的节点总数不超过
    /// [`MAX_NODES`]。
    pub(super) fn list(&mut self, items: &[Json], depth: usize) -> Vec<PageNode> {
        let mut kept = Vec::new();
        for item in items {
            if self.scanned >= MAX_SCANNED || self.nodes >= MAX_NODES {
                break;
            }
            self.scanned += 1;
            if let Some(node) = self.node(item, depth, None) {
                kept.push(node);
            }
        }
        self.dropped += items.len() - kept.len();
        kept
    }

    /// 读取一个节点，`depth` 为它外面的容器层数。无效或超出上限时为 `None`。
    pub(super) fn node(
        &mut self,
        item: &Json,
        depth: usize,
        inherited: Option<&str>,
    ) -> Option<PageNode> {
        let id = match item.get("id") {
            Some(value) => value.as_str(),
            None => inherited,
        }
        .filter(|id| valid_id(id));
        if self.strict && (item.get("id").is_some() && id.is_none() || exceeds_limits(item)) {
            return None;
        }
        let mut kind = kind(item, id, self)?;
        if let Some(height) = kind.view_height()
            && (self.ids.contains(id?) || depth != 0 && height.is_none())
        {
            return None;
        }
        if let NodeKind::Box { click, drop, .. } = &mut kind
            && id.is_none_or(|id| self.ids.contains(id))
        {
            *click = false;
            *drop = false;
        }
        if kind.is_container() && depth >= MAX_DEPTH {
            return None;
        }
        if matches!(
            kind,
            NodeKind::Button { .. } | NodeKind::Link { url: None, .. } | NodeKind::Tree(_)
        ) && self.ids.contains(id?)
        {
            return None;
        }
        if matches!(kind, NodeKind::Control(..) | NodeKind::Input { .. }) {
            let id = id?;
            if id.ends_with(HIGH) || self.ids.contains(id) {
                return None;
            }
        }
        let control = kind.is_control();
        if control && self.controls >= MAX_CONTROLS {
            return None;
        }
        let code = matches!(
            kind,
            NodeKind::Input {
                language: Some(_),
                ..
            }
        );
        let plain = matches!(kind, NodeKind::Input { language: None, .. });
        if code && self.code_inputs >= MAX_CODE_INPUTS || plain && self.inputs >= MAX_INPUTS {
            return None;
        }
        let (text, cells) = (
            self.text.checked_sub(kind.text_len())?,
            self.cells.checked_sub(kind.cell_count())?,
        );
        let blocks = self.blocks.checked_sub(kind.blocks())?;
        self.metadata = self
            .metadata
            .checked_sub(kind.metadata() + PageNode::overhead(id))?;
        self.blocks = blocks;
        (self.text, self.cells) = (text, cells);
        self.items = self.items.saturating_sub(kind.item_count());
        self.inputs += usize::from(plain);
        self.code_inputs += usize::from(code);
        self.controls += usize::from(control);
        self.nodes += 1;
        let id = id
            .map(Arc::<str>::from)
            .filter(|id| self.ids.insert(Arc::clone(id)));
        let items = (item.get("children").and_then(Json::as_array)).unwrap_or(&[]);
        match &mut kind {
            NodeKind::Box { children, .. } => *children = self.list(items, depth + 1).into(),
            NodeKind::Tabs {
                children,
                titles,
                selected,
                accordion,
                ..
            } => {
                let mut kept = Vec::new();
                let mut skipped = Vec::new();
                for (at, child) in items.iter().take(MAX_TABS).enumerate() {
                    let before = kept.len();
                    kept.extend(self.list(std::slice::from_ref(child), depth + 1));
                    if kept.len() == before {
                        skipped.push(at);
                    }
                }
                *children = kept.into();
                let mut count = items.len().min(MAX_TABS);
                let titles = Arc::make_mut(titles);
                titles.truncate(count);
                for at in skipped.into_iter().rev() {
                    count -= 1;
                    if at < titles.len() {
                        titles.remove(at);
                    }
                    *selected =
                        super::super::pages::after_removal(*selected, at, count, *accordion);
                }
                self.dropped += items.len().saturating_sub(MAX_TABS);
            }
            _ => {}
        }
        Some(PageNode::new(id, kind))
    }
}

/// 在截取字段前检查替换节点的用量，子节点由读取器逐个检查。
fn exceeds_limits(item: &Json) -> bool {
    use crate::app::plugins::pages::{
        MAX_CELL_TEXT, MAX_HOTSPOTS, MAX_MARKDOWN, MAX_MATH, MAX_TABLE_CELLS, MAX_TABLE_COLUMNS,
    };
    let long = |value: &Json, max| value.as_str().is_some_and(|s| s.chars().nth(max).is_some());
    let over = |field, max| item.get(field).is_some_and(|v| long(v, max));
    let list = |field| item.get(field).and_then(Json::as_array).unwrap_or(&[]);
    let strings =
        |field, count, max| list(field).len() > count || list(field).iter().any(|s| long(s, max));
    let kind = item.get("type").and_then(Json::as_str).unwrap_or_default();
    if matches!(
        kind,
        "checkbox" | "play" | "slider" | "select" | "input" | "code" | "button"
    ) && (over("label", MAX_TEXT) || over("tooltip", MAX_TOOLTIP))
    {
        return true;
    }
    match kind {
        "text" if item.get("spans").is_some() => {
            let spans = list("spans");
            spans.len() > MAX_SPANS
                || spans.iter().any(|span| {
                    span.get("link")
                        .and_then(Json::as_str)
                        .is_some_and(|s| !openable(s) && s.chars().nth(MAX_ID).is_some())
                })
                || spans
                    .iter()
                    .filter_map(|s| s.get("text").unwrap_or(s).as_str())
                    .map(|s| s.chars().count())
                    .sum::<usize>()
                    > MAX_RICH
        }
        "text" => over("text", MAX_RICH),
        "code" => {
            over("language", MAX_LANGUAGE)
                || (!flag(item, "editable") && over("text", MAX_TEXT))
                || item.get("action").is_some_and(|act| {
                    act.get("id").is_some_and(|s| long(s, MAX_ID))
                        || act.get("tooltip").is_some_and(|s| long(s, MAX_TOOLTIP))
                })
        }
        "heading" | "button" | "progress" | "link" => over("text", MAX_TEXT),
        "list" => strings("items", MAX_LIST_ITEMS, MAX_TEXT),
        "box" => {
            item.get("gap")
                .and_then(Json::as_number)
                .is_some_and(|n| !(0.0..=MAX_GAP).contains(&n))
                || item.get("backdrop").is_some_and(exceeds_limits)
        }
        "tabs" => strings("titles", MAX_TABS, MAX_TEXT),
        "input" => over("value", MAX_FIELD_TEXT) || over("placeholder", MAX_TEXT),
        "select" => {
            let max = match item.get("kind").and_then(Json::as_str) {
                None | Some("dropdown") | Some("menu") => controls::MAX_DROPDOWN,
                _ => controls::MAX_OPTIONS,
            };
            let opts = list("options");
            opts.len() > max
                || opts.iter().any(|entry| {
                    if let Some(label) = entry.get("label") {
                        long(label, MAX_TEXT)
                            || entry.get("group").is_some_and(|g| long(g, MAX_TEXT))
                    } else {
                        long(entry, MAX_TEXT)
                    }
                })
                || list("value").len() > max
        }
        "markdown" => item
            .get("source")
            .and_then(Json::as_str)
            .is_some_and(|s| s.len() > MAX_MARKDOWN),
        "math" => over("latex", MAX_MATH),
        "table" => {
            let mut cells = 0;
            over("caption", MAX_CELL_TEXT)
                || list("head").len() + list("body").len() > MAX_TABLE_CELLS
                || list("head")
                    .iter()
                    .chain(list("body"))
                    .filter_map(Json::as_array)
                    .any(|row| {
                        cells += row.len();
                        cells > MAX_TABLE_CELLS
                            || row.len() > MAX_TABLE_COLUMNS
                            || row.iter().any(|cell| {
                                long(cell.get("text").unwrap_or(cell), MAX_CELL_TEXT)
                                    || cell
                                        .get("colspan")
                                        .and_then(Json::as_number)
                                        .is_some_and(|n| n > MAX_TABLE_COLUMNS as f64)
                                    || cell
                                        .get("rowspan")
                                        .and_then(Json::as_number)
                                        .is_some_and(|n| n > MAX_TABLE_CELLS as f64)
                            })
                    })
        }
        "image" | "svg" => {
            over("alt", MAX_TEXT)
                || list("hotspots").len() > MAX_HOTSPOTS
                || list("hotspots").iter().any(|spot| {
                    spot.get("tooltip").is_some_and(|s| long(s, MAX_TOOLTIP))
                        || spot.get("id").is_some_and(|s| long(s, MAX_ID))
                })
        }
        "animation" => {
            strings("labels", list("frames").len(), media::MAX_LABEL)
                || list("frames").iter().any(|frame| {
                    matches!(
                        frame.get("type").and_then(Json::as_str),
                        Some("image" | "svg")
                    ) && exceeds_limits(frame)
                })
        }
        _ => false,
    }
}

/// 读取 `item` 的布尔字段 `key`，只有 `true` 为真。
fn flag(item: &Json, key: &str) -> bool {
    item.get(key).and_then(Json::as_bool) == Some(true)
}

/// 读取 `item` 的色调字段 `tone`，没有或名称未知时为 `None`。
fn tone(item: &Json) -> Option<Tone> {
    item.get("tone")
        .and_then(Json::as_str)
        .and_then(Tone::parse)
}

/// 读取一个节点的种类和内容，容器的子节点留空。类型未知或缺少必需的字段时为 `None`。
fn kind(item: &Json, id: Option<&str>, reader: &mut Reader) -> Option<NodeKind> {
    let strict = reader.strict;
    let kind = item.get("type")?.as_str()?;
    let text = || item.get("text")?.as_str().map(|text| clip(text, MAX_TEXT));
    match kind {
        "heading" => Some(NodeKind::Heading(text()?)),
        "text" => text_kind(item),
        "documentView" => {
            super::views::declaration(item, |v| reader.icons.get(v)).map(NodeKind::DocumentView)
        }
        "canvas" => super::views::canvas_declaration(item).map(NodeKind::Canvas),
        "separator" => Some(NodeKind::Separator {
            bleed: flag(item, "bleed"),
        }),
        "markdown" => typeset::markdown(item, reader),
        "math" => typeset::math(item),
        "table" => typeset::table(item, strict),
        "image" => media::image(item),
        "svg" => media::svg(item),
        "animation" => media::animation(item),
        "code" => {
            let language = (item.get("language").and_then(Json::as_str))
                .map_or_else(String::new, |language| clip(language, MAX_LANGUAGE));
            let action = item.get("action").and_then(|act| {
                let id = act
                    .get("id")
                    .and_then(Json::as_str)
                    .filter(|s| super::messages::valid_id(s))?;
                let icon = reader.icons.get(act.get("icon")?)?;
                let tooltip = act
                    .get("tooltip")
                    .and_then(Json::as_str)
                    .map(|s| plain(s, MAX_TOOLTIP, true))
                    .filter(|s| !s.trim().is_empty())
                    .map(Arc::from);
                Some(super::super::pages::CodeAction {
                    id: Arc::from(id),
                    icon,
                    tooltip,
                })
            });
            if !flag(item, "editable") {
                return Some(NodeKind::Code {
                    text: text()?,
                    language,
                    action,
                });
            }
            let source = item.get("text")?.as_str()?;
            if super::super::pages::code_length(source).is_none() {
                let label = winc_i18n::t!("plugin-page-code-preview");
                return Some(NodeKind::Code {
                    text: format!("{label}\n{}", clip(source, MAX_TEXT)),
                    language,
                    action,
                });
            }
            Some(NodeKind::Input {
                kind: InputKind::Text,
                language: Some(language.into()),
                caption: controls::caption(item),
                value: Arc::new(source.to_owned()),
                placeholder: String::new(),
                multiline: true,
                min_lines: 1,
                enter_submits: false,
                keys: InputKeys::default(),
                images: false,
            })
        }
        "link" => {
            let url = match item.get("url") {
                Some(value) => Some(value.as_str().filter(|url| openable(url))?.to_owned()),
                None => None,
            };
            let label = url.as_deref().or(id)?;
            Some(NodeKind::Link {
                text: text().unwrap_or_else(|| clip(label, MAX_TEXT)),
                url,
            })
        }
        "list" => {
            let items = item.get("items")?.as_array()?;
            if items.is_empty() || items.len() > MAX_LIST_ITEMS {
                return None;
            }
            let items = (items.iter())
                .map(|item| item.as_str().map(|text| clip(text, MAX_TEXT)))
                .collect::<Option<Vec<_>>>()?;
            Some(NodeKind::List {
                items,
                ordered: flag(item, "ordered"),
            })
        }
        "progress" => {
            let spinner = match item.get("kind").and_then(Json::as_str) {
                None | Some("bar") => false,
                Some("spinner") => true,
                Some(_) => return None,
            };
            let permille = match item.get("value") {
                Some(Json::Null) => None,
                Some(value) => {
                    let value = value.as_number()?;
                    if value.is_nan() {
                        return None;
                    }
                    Some((value.clamp(0.0, 1.0) * 1000.0).round() as u16)
                }
                None if spinner => None,
                None => return None,
            };
            Some(NodeKind::Progress {
                permille,
                text: text().unwrap_or_default(),
                tone: tone(item),
                spinner,
                bleed: !spinner && flag(item, "bleed"),
            })
        }
        "button" => {
            let id = id?;
            let tooltip = (item.get("tooltip").and_then(Json::as_str))
                .map(|tip| plain(tip, MAX_TOOLTIP, true))
                .filter(|tip| !tip.trim().is_empty());
            let compact = flag(item, "compact");
            let text = if compact || item.get("icon").is_some() {
                text()?
            } else {
                text().unwrap_or_else(|| id.to_owned())
            };
            let icon = item.get("icon").and_then(|value| reader.icons.get(value));
            let chip = item.get("style").and_then(Json::as_str) == Some("chip");
            Some(NodeKind::Button {
                text,
                compact: !chip && compact && icon.is_some(),
                icon,
                primary: !chip && flag(item, "primary"),
                subtle: !chip && flag(item, "subtle"),
                chip,
                dismiss: chip && flag(item, "dismiss"),
                disabled: flag(item, "disabled"),
                tooltip,
            })
        }
        "checkbox" | "select" | "slider" | "play" => controls::read(item, kind, reader.icons),
        "input" => {
            let kind = controls::input_kind(item)?;
            let multiline = flag(item, "multiline") && kind == InputKind::Text;
            let min_lines = item
                .get("minLines")
                .and_then(Json::as_number)
                .filter(|n| n.is_finite() && *n >= 1.0)
                .map_or(4u8, |n| n.round().clamp(1.0, 12.0) as u8);
            let field = |key| item.get(key).and_then(Json::as_str).unwrap_or_default();
            Some(NodeKind::Input {
                kind,
                language: None,
                caption: controls::caption(item),
                value: Arc::new(super::messages::input_text(field("value"), multiline)),
                placeholder: plain(field("placeholder"), MAX_TEXT, false),
                multiline,
                min_lines,
                enter_submits: multiline && field("submit") == "enter",
                keys: controls::input_keys(item)?,
                images: flag(item, "images"),
            })
        }
        "box" => {
            if (item.get("children")).is_some_and(|children| children.as_array().is_none()) {
                return None;
            }
            let gap = match item.get("gap") {
                None | Some(Json::Null) => None,
                Some(gap) => Some(gap.as_number().filter(|gap| gap.is_finite())?),
            };
            let backdrop = match item.get("backdrop") {
                None | Some(Json::Null) => None,
                Some(backdrop) => Some(media::backdrop(backdrop)?),
            };
            let style = item.get("style").and_then(Json::as_str);
            let card = style == Some("card");
            let surface = style == Some("surface");
            let rail = style == Some("rail");
            let flush = style == Some("flush");
            let float_above = item.get("float").and_then(Json::as_str) == Some("above");
            let open = item.get("open").and_then(Json::as_bool).unwrap_or(true);
            Some(NodeKind::Box {
                activate: flag(item, "activate"),
                click: flag(item, "click") && id.is_some(),
                selected: !card && !surface && !rail && flag(item, "selected"),
                drop: flag(item, "drop") && id.is_some(),
                card: card.then(|| flag(item, "selected")),
                surface,
                rail,
                flush,
                float_above,
                open,
                anchor_end: item.get("anchor").and_then(Json::as_str) == Some("end"),
                grow: flag(item, "grow"),
                center: item.get("align").and_then(Json::as_str) == Some("center"),
                hover_reveal: item.get("reveal").and_then(Json::as_str) == Some("hover"),
                max_height: item
                    .get("maxHeight")
                    .and_then(Json::as_number)
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .map(|n| n.round().max(1.0) as u32),
                backdrop,
                row: item.get("direction").and_then(Json::as_str) == Some("row"),
                gap: gap.map(|gap| gap.clamp(0.0, MAX_GAP).round() as u16),
                children: Default::default(),
            })
        }
        "tabs" => {
            let (accordion, subtle) = match item.get("kind").and_then(Json::as_str) {
                None | Some("tabs") => (false, false),
                Some("accordion") => (true, false),
                Some("disclosure") => (true, true),
                Some(_) => return None,
            };
            item.get("children")?.as_array()?;
            let titles = (item.get("titles").and_then(Json::as_array)).unwrap_or(&[]);
            let titles = (titles.iter().take(MAX_TABS))
                .map(|title| {
                    title
                        .as_str()
                        .map_or_else(String::new, |t| plain(t, MAX_TEXT, false))
                })
                .collect();
            let selected = match item.get("selected") {
                None | Some(Json::Null) => None,
                Some(Json::Number(n)) if n.fract() == 0.0 && *n >= 0.0 => {
                    Some(n.min(f64::from(u16::MAX)) as u16)
                }
                Some(_) => return None,
            };
            Some(NodeKind::Tabs {
                accordion,
                subtle,
                bleed: !accordion && flag(item, "bleed"),
                loading: !accordion && flag(item, "loading"),
                closable: !accordion && flag(item, "closable"),
                titles: Arc::new(titles),
                selected,
                children: Default::default(),
            })
        }
        "tree" => item_tree::read(item, reader).map(NodeKind::Tree),
        _ => None,
    }
}

/// 读取 `text` 节点：有 `spans`、`mono` 或 `tone` 时为富文本，否则为普通或次要颜色的段落。
fn text_kind(item: &Json) -> Option<NodeKind> {
    let (mono, muted, tone) = (flag(item, "mono"), flag(item, "muted"), tone(item));
    let mut rich = RichText {
        text: String::new(),
        controls: Vec::new(),
        spans: Vec::new(),
        mono,
        muted,
        tone,
    };
    if let Some(spans) = item.get("spans") {
        let mut left = MAX_RICH;
        for span in spans.as_array()?.iter().take(MAX_SPANS) {
            let (text, style) = match span {
                Json::String(text) => (text.as_str(), SpanStyle::default()),
                span => match span.get("text").and_then(Json::as_str) {
                    Some(text) => (text, span_style(span)),
                    None => continue,
                },
            };
            let piece = plain(text, left, true);
            left -= piece.chars().count();
            push_span(&mut rich, text, &piece, style);
            if left == 0 {
                break;
            }
        }
        return Some(NodeKind::Rich(rich));
    }
    let text = item.get("text")?.as_str()?;
    if !mono && tone.is_none() {
        let text = clip(text, MAX_RICH);
        return Some(if muted {
            NodeKind::Muted(text)
        } else {
            NodeKind::Text(text)
        });
    }
    push_span(
        &mut rich,
        text,
        &plain(text, MAX_RICH, true),
        SpanStyle::default(),
    );
    Some(NodeKind::Rich(rich))
}

/// 在 `rich` 的末尾接上样式为 `style` 的文字 `piece`，与前一段样式相同时并入前一段。
fn push_span(rich: &mut RichText, source: &str, piece: &str, style: SpanStyle) {
    if piece.is_empty() {
        return;
    }
    super::super::pages::record_controls(&mut rich.controls, rich.text.len(), source, piece);
    rich.text.push_str(piece);
    let end = rich.text.len();
    match rich.spans.last_mut() {
        Some(last) if style.link.is_none() && last.style == style => last.end = end,
        _ => rich.spans.push(Span { end, style }),
    }
}

/// 读取文字段的样式。
fn span_style(span: &Json) -> SpanStyle {
    let link = (span.get("link").and_then(Json::as_str)).and_then(|link| {
        if openable(link) {
            Some(LinkTarget::Url(Arc::from(link)))
        } else {
            valid_id(link).then(|| LinkTarget::Click(Arc::from(link)))
        }
    });
    SpanStyle {
        fg: color(span.get("fg")),
        bg: color(span.get("bg")),
        bold: flag(span, "bold"),
        italic: flag(span, "italic"),
        underline: flag(span, "underline"),
        strike: flag(span, "strike"),
        dim: flag(span, "dim"),
        link,
    }
}

/// 读取颜色：`ansi:` 加终端颜色名，或 `#rrggbb`。无法识别时为 `None`。
pub(super) fn color(value: Option<&Json>) -> Option<SpanColor> {
    let text = value?.as_str()?;
    if let Some(name) = text.strip_prefix("ansi:") {
        let at = ANSI_KEYS.iter().position(|key| *key == name)?;
        return Some(SpanColor::Ansi(at as u8));
    }
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(SpanColor::Rgb)
}
