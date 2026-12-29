//! 插件页面上树形列表的操作，规则与文件树相同：按下即选中，松开时展开或收起有子项的行，方向键
//! 移动选中的行。选中和展开由 Winc 立即显示，再以 `winc/change` 和 `winc/click` 告知插件。

use winc_config::Json;
use winc_theme::TREE_ROW;

use super::super::pages::{ItemTree, TreeState};
use super::*;

/// 树形列表中的一项：所在页面、列表的标识和项的标识。
pub(crate) type PageItem = (DocumentId, Arc<str>, Arc<str>);

impl App {
    /// 页面 `doc` 上标识为 `id` 的列表和它的状态。
    fn page_tree(&self, doc: DocumentId, id: &str) -> Option<(ItemTree, &TreeState)> {
        let page = self.plugin_page(doc)?;
        Some((page.item_tree(id)?.clone(), page.view.trees.get(id)?))
    }

    /// 本帧第 `index` 个命中范围为列表的一行时，返回它所示的项。按下和松开据此核对是否为同一项。
    pub(crate) fn page_tree_row(&self, index: usize, at: (f32, f32)) -> Option<PageItem> {
        let (_, hit) = self.page_hit_at(index, at)?;
        let HitKind::TreeRow(at) = hit.kind else {
            return None;
        };
        let (item, _) = self.hits.page_items.get(at)?;
        Some((hit.doc, hit.id, Arc::clone(item)))
    }

    /// 命中范围 `hit` 所在的行没有完整显示时，返回完整的名称和说明。`at` 是本帧各行中的序号。
    pub(super) fn tree_row_tip(&self, hit: &PageHit, at: usize) -> Option<Arc<str>> {
        let (item, _) = self.hits.page_items.get(at).filter(|(_, cut)| *cut)?;
        let tree = self.plugin_page(hit.doc)?.item_tree(&hit.id)?;
        let item = &tree.items[tree.find(item)?];
        Some(match item.detail.is_empty() {
            true => Arc::from(&*item.text),
            false => Arc::from(format!("{}\n{}", item.text, item.detail)),
        })
    }

    /// 在列表的一行 `row` 上按下：立即选中，键盘焦点移到列表。松开时才算点击。
    pub(in crate::app) fn press_tree_row(&mut self, row: &PageItem) {
        let (doc, id, item) = row;
        let Some((tree, _)) = self.page_tree(*doc, id) else {
            return;
        };
        let Some(at) = tree.find(item).filter(|_| self.page_visible(*doc)) else {
            return;
        };
        self.page_interaction(Some(*doc));
        self.leave_page_field(*doc);
        if self.preview_page() == Some(*doc) {
            self.focus_preview(true);
        }
        self.set_focus(self.page_home_focus(*doc));
        if let Some(page) = self.plugin_page_mut(*doc) {
            page.view.selection = None;
        }
        self.select_tree_item(*doc, id, &tree, at);
        self.report_page_focus();
    }

    /// 点击了页面 `doc` 的列表 `id` 中的项 `item`，或在它上面按了回车：选中它，展开或收起它的
    /// 子项，然后通知插件。内容中已没有这一项时不做什么。
    pub(super) fn click_tree_item(&mut self, doc: DocumentId, id: &str, item: &str) {
        let Some((tree, _)) = self.page_tree(doc, id) else {
            return;
        };
        let Some(at) = tree.find(item) else {
            return;
        };
        let item = &tree.items[at];
        self.select_tree_item(doc, id, &tree, at);
        if item.expandable {
            self.toggle_tree_item(doc, id, &tree, at);
        }
        let (id, item) = (id.to_owned(), item.id.to_string());
        self.send_page_event(doc, PageEvent::ClickItem { id, item });
    }

    /// 选中 `tree` 中的第 `at` 项，键盘焦点移到列表。选中项改变时告知插件。
    fn select_tree_item(&mut self, doc: DocumentId, id: &str, tree: &ItemTree, at: usize) {
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        page.focus = Some(id.to_owned());
        let plugin = (!page.detached()).then(|| page.plugin.clone());
        let changed = page
            .view
            .trees
            .get_mut(id)
            .is_some_and(|state| state.select(tree, at));
        if changed {
            let item = Json::String(tree.items[at].id.to_string());
            self.queue_page_selection(doc, Arc::from(id), item);
            if let Some(plugin) = plugin {
                self.code_interacted(&plugin);
            }
        }
        self.request_redraw();
    }

    /// 把节点 `id` 的选中项 `value` 留待以 `winc/change` 合并发送，属性为 `selected`。
    pub(super) fn queue_page_selection(&mut self, doc: DocumentId, id: Arc<str>, value: Json) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let persistent = plugins
            .pages
            .get(doc)
            .is_some_and(|page| page.editing.persists(&id, false));
        plugins.pages.queue_change(doc, id, "selected", value);
        if persistent {
            if let Some(page) = plugins.pages.get_mut(doc) {
                page.local_revision += 1;
            }
            self.page_modified(doc);
        }
    }

    /// 切换 `tree` 中第 `at` 项的展开状态并告知插件。
    fn toggle_tree_item(&mut self, doc: DocumentId, id: &str, tree: &ItemTree, at: usize) {
        let item = &tree.items[at];
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(state) = page.view.trees.get_mut(id) else {
            return;
        };
        let open = state.toggle(item);
        page.view.revision += 1;
        let (id, item) = (id.to_owned(), item.id.to_string());
        self.send_page_event(doc, PageEvent::Expand { id, item, open });
        self.request_redraw();
    }

    /// 展开页面 `doc` 的列表 `id` 中选中项的各级上级，使它显示出来。
    pub(in crate::app::plugins) fn open_to_tree_selection(&mut self, doc: DocumentId, id: &str) {
        let Some((tree, state)) = self.page_tree(doc, id) else {
            return;
        };
        let parent = |at: usize| tree.items[at].parent.map(|at| at as usize);
        let selected = state.selected().and_then(|item| tree.find(item));
        let closed: Vec<usize> = std::iter::successors(selected.and_then(parent), |&at| parent(at))
            .filter(|&at| !state.is_open(&tree.items[at]))
            .collect();
        for at in closed {
            self.toggle_tree_item(doc, id, &tree, at);
        }
    }

    /// 键盘焦点是否在页面的树形列表上。
    pub(in crate::app) fn page_tree_focused(&self) -> bool {
        self.keyboard_page()
            .and_then(|doc| self.plugin_page(doc))
            .is_some_and(|page| {
                let key = page.focus.as_deref();
                key.is_some_and(|key| page.item_tree(key).is_some())
            })
    }

    /// 键盘焦点在页面 `doc` 的树形列表上时处理按键 `key`，返回是否已处理。
    ///
    /// `↑` `↓` 移动选中的行，`Home` `End` 选中第一行、最后一行，`PageUp` `PageDown` 翻一屏。
    /// `→` 展开或进入第一个子项，`←` 收起或回到上级。回车和空格等于点击。列表为空时不处理。
    pub(super) fn tree_key(&mut self, doc: DocumentId, key: &Key, space: bool) -> bool {
        let Some(id) = self.plugin_page(doc).and_then(|page| page.focus.clone()) else {
            return false;
        };
        let Some((tree, state)) = self.page_tree(doc, &id) else {
            return false;
        };
        let rows = state.shown(&tree);
        let Some(last) = rows.len().checked_sub(1) else {
            return false;
        };
        let current = state.row(&tree, &rows);
        let row = current.unwrap_or(0);
        let at = rows[row] as usize;
        let item = &tree.items[at];
        let open = state.is_open(item);
        // 翻一屏移动的行数为可见整行数减一，翻页后原来的最后一行仍然可见。
        let page = ((state.view_h / TREE_ROW).floor() as usize)
            .saturating_sub(1)
            .max(1);

        let next = match key {
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) if current.is_none() => 0,
            Key::Named(NamedKey::ArrowUp) => row.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => (row + 1).min(last),
            Key::Named(NamedKey::PageUp) => row.saturating_sub(page),
            Key::Named(NamedKey::PageDown) => (row + page).min(last),
            Key::Named(NamedKey::Home) => 0,
            Key::Named(NamedKey::End) => last,
            Key::Named(NamedKey::ArrowRight) if open => (row + 1).min(last),
            Key::Named(NamedKey::ArrowLeft) if !open => {
                let parent = item
                    .parent
                    .and_then(|at| rows.iter().position(|&r| r == at));
                parent.unwrap_or(row)
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                if item.expandable {
                    let page = self.plugin_page(doc).filter(|page| !page.detached());
                    if let Some(plugin) = page.map(|page| page.plugin.clone()) {
                        self.code_interacted(&plugin);
                    }
                    self.toggle_tree_item(doc, &id, &tree, at);
                    self.reveal_page_focus(doc, &id);
                }
                return true;
            }
            _ if space || *key == Key::Named(NamedKey::Enter) => {
                if current.is_some() {
                    self.click_tree_item(doc, &id, &item.id);
                    self.reveal_page_focus(doc, &id);
                }
                return true;
            }
            _ => return false,
        };
        if current != Some(next) {
            self.select_tree_item(doc, &id, &tree, rows[next] as usize);
        }
        self.reveal_page_focus(doc, &id);
        true
    }
}
