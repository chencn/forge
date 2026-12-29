//! `tree` 节点的读取：校验各项，按上限截取，平铺成显示顺序。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use winc_config::Json;

use super::super::marks::file_kind;
use super::super::messages::{MAX_INTEGER, integer, plain};
use super::{MAX_TOOLTIP, Reader, flag};
use crate::app::plugins::pages::{ButtonImage, ItemIcon, ItemTree, MAX_TREE_DEPTH, TreeItem};

/// 项的标识最多的字符数。文件路径可以直接用作标识，因此比节点的标识长。
pub(in crate::app::plugins::code) const MAX_ITEM_ID: usize = 1024;
/// 项的名称、说明和图标的文件名各自最多保留的字符数。
pub(in crate::app::plugins::code) const MAX_ITEM_TEXT: usize = 2000;

/// 读取 `tree` 节点。没有 `items` 或 `selected` 的类型不对时为 `None`。
///
/// 没有名称、标识无效或重复的项连同子项略去，超出项数和层数上限的项同样略去，都计入
/// [`Reader::dropped`]。
pub(super) fn read(item: &Json, reader: &mut Reader<'_>) -> Option<ItemTree> {
    let list = item.get("items")?.as_array()?;
    let selected = match item.get("selected") {
        None => None,
        Some(Json::Null) => Some(None),
        Some(value) => Some(Some(Arc::from(value.as_str()?))),
    };
    let mut items = Items {
        room: reader.metadata,
        reader,
        items: Vec::new(),
        ids: HashSet::new(),
        icons: Vec::new(),
        known: HashMap::new(),
    };
    items.list(list, None);
    Some(ItemTree {
        items: items.items.into(),
        icons: items.icons.into(),
        selected,
    })
}

/// 读取各项时的进度。
struct Items<'r, 'i, 'j> {
    reader: &'r mut Reader<'i>,
    /// 图标还可以占用的字节数。
    room: usize,
    /// 已保留的项。
    items: Vec<TreeItem>,
    /// 已用过的标识。
    ids: HashSet<Arc<str>>,
    /// 已用到的图标，不重复。
    icons: Vec<ButtonImage>,
    /// 各图标名称在 `icons` 中的序号，无法读取的为 `None`。
    known: HashMap<&'j str, Option<u16>>,
}

impl<'j> Items<'_, '_, 'j> {
    /// 读取第 `parent` 项（为 `None` 时是最上一级）的子项 `list`。
    fn list(&mut self, list: &'j [Json], parent: Option<u32>) {
        for (at, item) in list.iter().enumerate() {
            if self.items.len() >= self.reader.items {
                self.reader.dropped += list.len() - at;
                return;
            }
            if self.item(item, parent).is_none() {
                self.reader.dropped += 1;
            }
        }
    }

    /// 读取一项和它的子项。
    fn item(&mut self, item: &'j Json, parent: Option<u32>) -> Option<()> {
        let id = (item.get("id")?.as_str())
            .filter(|id| !id.is_empty() && id.chars().nth(MAX_ITEM_ID).is_none())?;
        let text = self.text(item, "text", MAX_ITEM_TEXT)?;
        let detail = self.text(item, "detail", MAX_ITEM_TEXT);
        let tip = self.text(item, "tooltip", MAX_TOOLTIP);
        let icon = self.icon(item);
        let id: Arc<str> = Arc::from(id);
        if !self.ids.insert(Arc::clone(&id)) {
            return None;
        }

        let at = self.items.len();
        let depth = parent.map_or(0, |parent| self.items[parent as usize].depth + 1);
        self.items.push(TreeItem {
            id,
            text: text.into(),
            detail: detail.unwrap_or_default().into(),
            icon,
            mark: item.get("mark").and_then(Json::as_str).and_then(file_kind),
            count: integer(item.get("count"), 0.0, MAX_INTEGER),
            tip: (tip.filter(|tip| !tip.trim().is_empty())).map(Arc::from),
            depth,
            parent,
            end: 0,
            expandable: flag(item, "expandable"),
            expanded: item.get("expanded").and_then(Json::as_bool),
        });

        let children = (item.get("items").and_then(Json::as_array)).unwrap_or(&[]);
        if usize::from(depth) + 1 < MAX_TREE_DEPTH {
            self.list(children, Some(at as u32));
        } else {
            self.reader.dropped += children.len();
        }
        let end = self.items.len();
        let own = &mut self.items[at];
        own.end = end as u32;
        own.expandable |= end > at + 1;
        Some(())
    }

    /// 读取 `item` 的文字字段 `key`，控制字符换成空格，最多保留 `max` 个字符。局部替换不允许
    /// 截断，超长时计为一次略去。
    fn text(&mut self, item: &Json, key: &str, max: usize) -> Option<String> {
        let text = item.get(key)?.as_str()?;
        if self.reader.strict && text.chars().nth(max).is_some() {
            self.reader.dropped += 1;
        }
        Some(plain(text, max, key == "tooltip"))
    }

    /// 读取 `item` 的图标：`icon` 优先于 `file`。
    fn icon(&mut self, item: &'j Json) -> Option<ItemIcon> {
        let named = item.get("icon").and_then(|value| {
            let name = value.as_str()?;
            if name == "winc:folder" {
                return Some(ItemIcon::Folder);
            }
            let known = self.known.entry(name).or_insert_with(|| {
                let at = u16::try_from(self.icons.len()).ok()?;
                let image = self.reader.icons.get(value)?;
                let Some(room) = self.room.checked_sub(image.bytes()) else {
                    self.reader.dropped += 1;
                    return None;
                };
                self.room = room;
                self.icons.push(image);
                Some(at)
            });
            known.map(ItemIcon::Image)
        });
        named.or_else(|| {
            let name = self.text(item, "file", MAX_ITEM_TEXT)?;
            (!name.is_empty()).then(|| ItemIcon::File(name.into()))
        })
    }
}
