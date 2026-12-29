//! 插件的侧栏页面在视图切换图标上的提示点：`winc/setBadge`。
//!
//! 提示点保存在进程的记录中，进程停止时随之清空。

use super::messages::{Inbound, MAX_INTEGER, Reason, integer, plain};
use super::*;

/// 悬停提示中附加文字最多保留的字符数。
pub(super) const MAX_TOOLTIP: usize = 200;

/// 一个页面图标上的提示点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Badge {
    /// 悬停提示中页面标题后的数字。
    count: Option<u64>,
    /// 悬停提示中标题之下的一行，空串表示没有。
    tooltip: String,
}

/// `winc/setBadge` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BadgeUpdate {
    /// 插件内的页面标识。
    page: String,
    /// 新的提示点，`None` 表示去掉。
    badge: Option<Badge>,
}

/// 读取 `winc/setBadge` 的参数：`badge` 为 `true` 或正整数时显示，为 `null`、`false` 或 0 时去掉。
pub(super) fn set_badge(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setBadge",
        field,
    };
    let page = (params.get("page").and_then(Json::as_str)).ok_or_else(|| bad("page"))?;
    let shown = match params.get("badge") {
        Some(Json::Null | Json::Bool(false)) => None,
        Some(Json::Bool(true)) => Some(None),
        value => match integer(value, 0.0, MAX_INTEGER).ok_or_else(|| bad("badge"))? {
            0 => None,
            count => Some(Some(count)),
        },
    };
    let tooltip = match params.get("tooltip") {
        None | Some(Json::Null) => String::new(),
        Some(Json::String(text)) => plain(text, MAX_TOOLTIP, false).trim().to_owned(),
        Some(_) => return Err(bad("tooltip")),
    };
    Ok(Inbound::SetBadge(BadgeUpdate {
        page: page.to_owned(),
        badge: shown.map(|count| Badge { count, tooltip }),
    }))
}

impl App {
    /// 按 `update` 设置或去掉插件 `plugin` 的侧栏页面的提示点。没有这个侧栏页面时写入输出记录。
    pub(super) fn code_set_badge(&mut self, plugin: &str, update: BadgeUpdate) {
        if !self.code_page_in_sidebar(plugin, &update.page) {
            let reason = Reason::BadParams {
                method: "winc/setBadge",
                field: "page",
            };
            return self.code_invalid(plugin, &reason);
        }
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let changed = match update.badge {
            None => process.badges.remove(&update.page).is_some(),
            Some(badge) if process.badges.get(&update.page) == Some(&badge) => false,
            Some(badge) => {
                process.badges.insert(update.page, badge);
                true
            }
        };
        if changed {
            self.request_redraw();
        }
    }

    /// 插件 `plugin` 的页面 `page` 是否有提示点。
    pub(in crate::app::plugins) fn code_badge(&self, plugin: &str, page: &str) -> bool {
        self.badge(plugin, page).is_some()
    }

    fn badge(&self, plugin: &str, page: &str) -> Option<&Badge> {
        let process = self.plugins.as_ref()?.code.running.get(plugin)?;
        process.badges.get(page)
    }

    /// 在页面标题 `title` 后加上插件 `plugin` 的页面 `page` 的提示点的数字和附加文字。
    pub(in crate::app::plugins) fn badge_title(
        &self,
        plugin: &str,
        page: &str,
        title: &str,
    ) -> String {
        let mut text = title.to_owned();
        if let Some(badge) = self.badge(plugin, page) {
            if let Some(count) = badge.count {
                text.push_str(&format!(" ({count})"));
            }
            if !badge.tooltip.is_empty() {
                text.push('\n');
                text.push_str(&badge.tooltip);
            }
        }
        text
    }
}
