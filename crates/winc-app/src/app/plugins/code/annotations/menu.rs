//! 标注的悬停提示、点击和弹出菜单。
//!
//! 一行的行号栏中有多个图标时只绘制第一个，点击时把各标注的操作列在同一个菜单中，不同插件的
//! 操作以分隔线隔开，选中的项发回给所属的插件。

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuTarget, menu_below};
use crate::app::plugins::sidebar_pages::PageTabSymbol;

/// 合并的悬停提示最多列出的标注数。
const MAX_TIPS: usize = 5;

/// 标注弹出的菜单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoteMenu {
    document: DocumentId,
    /// 弹出时的文档版本和行，行从 1 起。
    revision: u64,
    line: usize,
    choices: Vec<Choice>,
}

/// 菜单中的一项。
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    plugin: String,
    /// 标注的标识。
    id: Box<str>,
    /// 标注的菜单中选中的项，标注没有菜单时为 `None`。
    item: Option<Box<str>>,
    title: Box<str>,
    icon: Option<PageIcon>,
    disabled: bool,
}

impl Eq for Choice {}

impl NoteMenu {
    /// 各菜单项，不同插件之间以分隔线隔开。
    pub(in crate::app) fn entries(&self) -> Vec<MenuEntry> {
        let mut entries = Vec::with_capacity(self.choices.len() + 4);
        for (at, choice) in self.choices.iter().enumerate() {
            if at > 0 && self.choices[at - 1].plugin != choice.plugin {
                entries.push(MenuEntry::Separator);
            }
            entries.push(MenuEntry::Item(
                MenuCommand::PageOption(at),
                !choice.disabled,
            ));
        }
        entries
    }

    /// 第 `at` 项的标题。
    pub(in crate::app) fn title(&self, at: usize) -> &str {
        self.choices.get(at).map_or("", |choice| &choice.title)
    }

    /// 第 `at` 项的图标。
    pub(in crate::app) fn icon(&self, at: usize) -> Option<PageTabSymbol> {
        (self.choices.get(at)?.icon.clone()).map(PageTabSymbol::of)
    }
}

impl Note {
    /// 标注没有菜单时，在合并的菜单中显示的标题：提示的第一行、行尾的文字或标识。
    fn title(&self) -> &str {
        let tip = self.tooltip.lines().next().unwrap_or_default().trim();
        match (tip, &*self.text, self.id.as_deref()) {
            ("", "", id) => id.unwrap_or_default(),
            ("", text, _) => text,
            (tip, ..) => tip,
        }
    }
}

impl App {
    /// 当前文档中 `key` 所指的各标注：行尾的文字只有一个，行号栏的图标包括同一行上的所有图标。
    /// 标注已被替换或进程已停止时为空。
    fn notes_at(&self, key: NoteKey) -> Vec<ShownNote<'_>> {
        let Some(doc) = self.editor.active() else {
            return Vec::new();
        };
        let mut notes: Vec<_> = self.plugin_notes(doc).on(key.line).collect();
        let own =
            |shown: &ShownNote<'_>| shown.key.serial == key.serial && shown.key.index == key.index;
        if !notes.iter().any(own) {
            return Vec::new();
        }
        notes.retain(|shown| match key.gutter {
            true => shown.has_icon(),
            false => own(shown),
        });
        notes
    }

    /// `key` 所指的标注是否可以点击。
    pub(in crate::app) fn plugin_note_clickable(&self, key: NoteKey) -> bool {
        self.notes_at(key)
            .iter()
            .any(|shown| shown.note.id.is_some())
    }

    /// `key` 所指的标注的悬停提示及其位置，没有提示时为 `None`。行号栏中合并了多个标注时依次列出
    /// 各自的提示，并写出可用的操作数。
    pub(crate) fn plugin_note_tip(&self, key: NoteKey) -> Option<(Rect, String)> {
        let rect = self.note_rect(key)?;
        let notes = self.notes_at(key);
        let mut tips = (notes.iter()).filter_map(|shown| match &*shown.note.tooltip {
            "" => None,
            tip => Some(tip),
        });
        if notes.len() < 2 {
            return tips.next().map(|tip| (rect, tip.to_owned()));
        }
        let mut text = tips.by_ref().take(MAX_TIPS).collect::<Vec<_>>().join("\n");
        let actions: usize = (notes.iter())
            .map(|shown| match shown.note.menu.len() {
                0 => usize::from(shown.note.id.is_some()),
                _ => shown.note.menu.iter().filter(|item| !item.disabled).count(),
            })
            .sum();
        if actions > 1 {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&t!("plugin-note-actions", count = actions));
        }
        (!text.is_empty()).then_some((rect, text))
    }

    /// `key` 所指的标注的悬停提示开头的图标及其颜色，没有时为 `None`。
    /// 合并了多条标注时只采用首条非空提示自身声明的图标，避免后一条标注的图标张冠李戴。
    pub(crate) fn plugin_note_tip_icon(&self, key: NoteKey) -> Option<(PageTabSymbol, Color)> {
        let notes = self.notes_at(key);
        let first = notes
            .iter()
            .find(|shown| !shown.note.tooltip.is_empty())
            .or_else(|| notes.first())?;
        let (icon, color) = first.note.tooltip_icon?;
        let color = color
            .or(first.note.color)
            .unwrap_or(NoteColor::Shade(Shade::Muted));
        let icon = first.provider.icon(icon)?;
        Some((PageTabSymbol::of(icon), color.of(&self.palette)))
    }

    /// 鼠标所在处 `key` 所指的标注的位置。
    fn note_rect(&self, key: NoteKey) -> Option<Rect> {
        let (x, y) = self.mouse();
        (self.hits.plugin_notes.iter())
            .find(|(rect, at)| *at == key && rect.contains(x, y))
            .map(|(rect, _)| *rect)
    }

    /// 点击了 `key` 所指的标注：只有一个没有菜单的标注时立即发出 `winc/decorationClicked`，否则
    /// 在标注下方弹出菜单。返回标注是否可以点击。
    pub(in crate::app) fn plugin_note_clicked(&mut self, key: NoteKey) -> bool {
        let Some((document, revision)) = self.editor.active().map(|doc| (doc.id, doc.revision))
        else {
            return false;
        };
        let mut choices = Vec::new();
        for shown in self.notes_at(key) {
            let Some(id) = &shown.note.id else {
                continue;
            };
            let choice = |item: Option<&MenuItem>| Choice {
                plugin: shown.plugin.to_owned(),
                id: id.clone(),
                item: item.map(|item| item.id.clone()),
                title: item
                    .map_or_else(|| Box::from(shown.note.title()), |item| item.title.clone()),
                icon: match item {
                    Some(item) => item.icon.and_then(|icon| shown.provider.icon(icon)),
                    None => shown.icon(),
                },
                disabled: item.is_some_and(|item| item.disabled),
            };
            if shown.note.menu.is_empty() {
                choices.push(choice(None));
            } else {
                choices.extend(shown.note.menu.iter().map(|item| choice(Some(item))));
            }
        }
        let menu = NoteMenu {
            document,
            revision,
            line: key.line + 1,
            choices,
        };
        match menu.choices.as_slice() {
            [] => return false,
            [only] if only.item.is_none() => self.plugin_note_chosen(&menu, 0),
            _ => {
                let Some(rect) = self.note_rect(key) else {
                    return false;
                };
                let target = MenuTarget::PluginNotes(Arc::new(menu));
                self.open_context_menu(target, menu_below(rect));
            }
        }
        true
    }

    /// 选中了标注菜单 `menu` 的第 `at` 项：记下用户的操作，向所属的插件发出
    /// `winc/decorationClicked`。
    pub(in crate::app) fn plugin_note_chosen(&mut self, menu: &NoteMenu, at: usize) {
        let Some(choice) = menu.choices.get(at).filter(|choice| !choice.disabled) else {
            return;
        };
        let number = |n: u64| Json::Number(n as f64);
        let mut params = vec![
            ("document", number(menu.document.0)),
            ("revision", number(menu.revision)),
            ("line", number(menu.line as u64)),
            ("id", Json::String(choice.id.to_string())),
        ];
        if let Some(item) = &choice.item {
            params.push(("item", Json::String(item.to_string())));
        }
        self.code_interacted(&choice.plugin);
        self.code_send(
            &choice.plugin,
            "winc/decorationClicked",
            Json::object(params),
        );
    }
}
