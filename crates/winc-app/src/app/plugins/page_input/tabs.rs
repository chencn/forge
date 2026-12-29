//! 插件页面上的标签组和折叠面板：点击标题、左右键切换和回车展开收起。插件给了标识的标签组
//! 在选择变化时发出 `winc/change`。

use winc_config::Json;

use super::*;

impl App {
    /// 点击了页面 `doc` 中标签组 `key` 第 `at` 个子节点的标题：标签组打开它，折叠面板打开它，
    /// 它已打开时收起。
    pub(super) fn click_page_tab(&mut self, doc: DocumentId, key: &str, at: u16) {
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let Some(info) = page.tabs_info(key) else {
            return;
        };
        let open = page
            .view
            .open_child(key, info.accordion, info.rendered, info.count);
        let value = match info.accordion && open == Some(usize::from(at)) {
            true => None,
            false => Some(at),
        };
        self.choose_page_tab(doc, key, value);
    }

    /// 点击了可关闭标签组 `key` 第 `at` 个标签的关闭按钮：向插件发出 `property: "close"` 的变更事件。
    pub(super) fn close_page_tab(&mut self, doc: DocumentId, key: &str, at: u16) {
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let Some(info) = page.tabs_info(key) else {
            return;
        };
        let plugin = (!page.detached()).then(|| page.plugin.clone());
        if let Some(id) = info.id {
            self.send_page_event(
                doc,
                PageEvent::Change {
                    id: id.to_string(),
                    property: "close",
                    value: Json::Number(f64::from(at)),
                },
            );
            if let Some(plugin) = plugin {
                self.code_interacted(&plugin);
            }
        }
        self.request_redraw();
    }

    /// 折叠面板 `key` 展开或收起键盘作用的子节点，标签组不做什么。
    pub(super) fn toggle_page_tab(&mut self, doc: DocumentId, key: &str) {
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let Some(info) = page.tabs_info(key).filter(|info| info.accordion) else {
            return;
        };
        let at = page.view.cursor(key, &info) as u16;
        self.click_page_tab(doc, key, at);
    }

    /// 键盘焦点在页面 `doc` 的标签组上时打开下一个（`back` 为真时上一个）子节点，到达两端时
    /// 停住。焦点不在标签组上时不做什么。
    pub(super) fn step_focused_page_tab(&mut self, doc: DocumentId, back: bool) {
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let Some(key) = page.focus.clone() else {
            return;
        };
        let Some(info) = page.tabs_info(&key) else {
            return;
        };
        let at = page.view.cursor(&key, &info);
        let next = match back {
            true => at.saturating_sub(1),
            false => (at + 1).min(info.count.saturating_sub(1)),
        };
        let open = page
            .view
            .open_child(&key, info.accordion, info.rendered, info.count);
        if open != Some(next) {
            self.choose_page_tab(doc, &key, Some(next as u16));
            self.reveal_page_focus(doc, &key);
        }
    }

    /// 在页面 `doc` 的标签组 `key` 中打开第 `value` 个子节点（为 `None` 时都收起）并重绘。
    /// 标签组有插件给的标识时，把选择留待以 `winc/change` 合并发送，属性为 `selected`。
    fn choose_page_tab(&mut self, doc: DocumentId, key: &str, value: Option<u16>) {
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(info) = page.tabs_info(key) else {
            return;
        };
        page.focus = Some(key.to_owned());
        page.view.choose(key, info.rendered, value);
        let plugin = (!page.detached()).then(|| page.plugin.clone());
        if let Some(id) = info.id {
            let value = value.map_or(Json::Null, |at| Json::Number(f64::from(at)));
            self.queue_page_selection(doc, id, value);
            if let Some(plugin) = plugin {
                self.code_interacted(&plugin);
            }
        }
        self.request_redraw();
    }
}
