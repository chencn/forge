//! 文件树和标签右键菜单中的「打开方式」子菜单：在文本编辑器或打开该文件的插件页面之间换用。

use winc_i18n::t;

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuTarget};

/// 菜单所指的文件当前的打开方式。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    /// 文件树中的文件，不在标签中。
    Tree,
    /// 文本标签。
    Text,
    /// 文件页面标签。
    Page(FilePage),
}

/// 菜单打开时固定文件和提供者，避免贡献变化后按序号误选。
#[derive(Debug, Clone)]
pub(in crate::app) struct Providers {
    file: PathBuf,
    pages: Vec<(String, String, String)>,
    pattern: Option<String>,
}

fn builtin(file: &Path) -> &'static str {
    if winc_preview::pdf::is_pdf(file) {
        t!("menu-open-with-pdf")
    } else if winc_preview::image::is_image(file) {
        t!("menu-open-with-image")
    } else {
        t!("menu-open-with-text")
    }
}

impl App {
    /// 菜单 `target` 所指的文件（编辑器中的文档路径）和它当前的打开方式：文件树中右键点击的
    /// 单个文件，或者文本标签和文件页面标签所示的文件。
    fn open_with_file(&self, target: &MenuTarget) -> Option<(PathBuf, PathBuf, Shown)> {
        match target {
            MenuTarget::Tree(Some(path)) => {
                let workspace = self.editor.workspace.as_ref()?;
                if workspace.multi_selected() || self.is_folder(path) {
                    return None;
                }
                Some((path.clone(), self.editor.document_path(path), Shown::Tree))
            }
            MenuTarget::Tab(id) => {
                if let Some(open) = self.plugin_page(*id) {
                    let page = (open.plugin.clone(), open.page.clone());
                    let file = open.file.clone()?;
                    return Some((file.clone(), file, Shown::Page(page)));
                }
                let doc = self.editor.document(*id).filter(|doc| doc.diff.is_none())?;
                let file = doc.path.clone()?;
                let raw = doc.opened_path.clone().unwrap_or_else(|| file.clone());
                Some((raw, file, Shown::Text))
            }
            _ => None,
        }
    }

    fn open_with_pages(&self, raw: &Path, file: &Path) -> Vec<(String, String, String)> {
        if self.is_protected_config_or_manifest(raw) || self.is_protected_config_or_manifest(file) {
            return Vec::new();
        }
        self.file_pages_for(file)
            .into_iter()
            .filter(|(plugin, _, _)| !self.blocks_workspace_escape(plugin, raw, file))
            .collect()
    }

    /// 菜单 `target` 所指的文件由插件页面打开时，在菜单 `items` 中「用默认应用打开」之前加入
    /// 「打开方式」子菜单，没有这一项时加在末尾。当前的打开方式不可选。没有页面声明 `opens`
    /// 时立即返回。
    pub(in crate::app) fn add_open_with_menu(
        &self,
        target: &MenuTarget,
        items: &mut Vec<MenuEntry>,
    ) -> Option<Box<Providers>> {
        if self.contributions()?.opens.is_empty() {
            return None;
        }
        let (raw, file, shown) = self.open_with_file(target)?;
        let pages = self.open_with_pages(&raw, &file);
        if pages.is_empty() {
            return None;
        }
        let pattern = file
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && !s.contains(['*', '?'])
                    && !s.chars().any(char::is_control)
            })
            .map(|s| format!("*.{s}"));
        let mut entries = vec![MenuEntry::Item(
            MenuCommand::OpenWith(0),
            shown != Shown::Text,
        )];
        for (row, (plugin, page, _)) in pages.iter().enumerate() {
            let current = matches!(&shown,Shown::Page((p,id)) if p==plugin && id==page);
            entries.push(MenuEntry::Item(MenuCommand::OpenWith(row + 1), !current));
        }
        if let Some(pattern) = &pattern {
            let choices = (0..=pages.len())
                .map(|i| MenuEntry::Item(MenuCommand::OpenWith(i + pages.len() + 1), true))
                .collect();
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Submenu(
                t!("menu-open-with-default", pattern = pattern.as_str()),
                choices,
            ));
        }
        let submenu = MenuEntry::Submenu(t!("menu-open-with").to_owned(), entries);
        let at = items
            .iter()
            .position(|item| matches!(item, MenuEntry::Item(MenuCommand::OpenWithDefaultApp, _)));
        match at {
            Some(at) => items.insert(at, submenu),
            None => {
                if items
                    .last()
                    .is_some_and(|last| *last != MenuEntry::Separator)
                {
                    items.push(MenuEntry::Separator);
                }
                items.push(submenu);
            }
        }
        Some(Box::new(Providers {
            file,
            pages,
            pattern,
        }))
    }

    /// 使用弹出菜单时记录的标题。
    pub(in crate::app) fn open_with_label(&self, index: usize) -> String {
        let Some(menu) = self
            .overlays
            .context_menu
            .as_ref()
            .and_then(|m| m.providers.as_ref())
        else {
            return String::new();
        };
        let at = index % (menu.pages.len() + 1);
        if at == 0 {
            builtin(&menu.file).to_owned()
        } else {
            menu.pages[at - 1].2.clone()
        }
    }

    /// 已停用、被替换或不再匹配的提供者不能接管这次操作。
    pub(in crate::app) fn choose_provider(
        &mut self,
        target: &MenuTarget,
        index: usize,
        menu: &Providers,
    ) {
        let Some((raw, file, _)) = self.open_with_file(target) else {
            return;
        };
        if file != menu.file {
            return;
        }
        let count = menu.pages.len() + 1;
        let at = index % count;
        let current = self.open_with_pages(&raw, &file);
        let chosen = if at == 0 {
            None
        } else {
            let (plugin, page, _) = &menu.pages[at - 1];
            let Some(row) = current
                .iter()
                .position(|(p, id, _)| p == plugin && id == page)
            else {
                return;
            };
            Some((row, (plugin.clone(), page.clone())))
        };
        if index >= count {
            if let Some(pattern) = menu.pattern.clone() {
                self.update_state(move |s| {
                    s.set_file_page_default(pattern, chosen.map(|(_, pair)| pair))
                });
            }
        } else {
            self.run_open_with(target, chosen.map_or(0, |(i, _)| i + 1));
        }
    }

    /// 执行「打开方式」子菜单中的第 `index` 项。
    ///
    /// 文件树中的文件在新标签中打开。标签换成新的打开方式，新标签留在原位置，原标签关闭。文本
    /// 标签有未保存的修改时保留它，新标签开在最后。
    pub(in crate::app) fn run_open_with(&mut self, target: &MenuTarget, index: usize) {
        self.flush_page_inputs();
        let Some((raw, file, shown)) = self.open_with_file(target) else {
            return;
        };
        if index > 0
            && (self.is_protected_config_or_manifest(&raw)
                || self.is_protected_config_or_manifest(&file))
        {
            return;
        }
        let old = match target {
            MenuTarget::Tab(id) => Some(*id),
            _ => None,
        };
        if let Some(old_id) = old {
            let can_replace = self.can_replace_in_place(old_id);
            if (matches!(shown, Shown::Page(_)) || self.editor.panes.elsewhere(old_id))
                && !can_replace
            {
                return;
            }
            if matches!(shown, Shown::Page(_)) && self.page_messages_pending(old_id) {
                let pane = self.editor.panes.focused;
                let owner = self.plugin_page(old_id).map(|p| p.plugin.clone());
                self.after_page_messages(owner.as_deref(), Some(old_id), move |app| {
                    if app.editor.panes.focused == pane && app.can_replace_in_place(old_id) {
                        app.run_open_with(&MenuTarget::Tab(old_id), index);
                    }
                });
                return;
            }
            if can_replace && self.editor.panes.elsewhere(old_id) {
                self.leave_other_panes(&[old_id]);
                self.forget_closed_panes();
                self.relayout();
            }
        }
        if index == 0 {
            self.open_text_path(&file);
            if let (Some(old), Shown::Page(_)) = (old, shown)
                && let Some(doc) = self.editor.active().map(|doc| doc.id)
            {
                self.put_in_place(old, doc);
            }
            return;
        }
        let Some((plugin, page, _)) = self.open_with_pages(&raw, &file).into_iter().nth(index - 1)
        else {
            return;
        };
        if let Some((doc, _)) = self.show_file_page(&plugin, &page, &file, OpenOrigin::User)
            && let Some(old) = old
        {
            self.put_in_place(old, doc);
        }
        self.request_redraw();
    }
}
