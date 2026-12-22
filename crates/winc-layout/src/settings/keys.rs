//! 设置中「快捷键」页的几何。

use std::sync::Arc;

use super::*;

/// 「快捷键」页固定的部分：标题行右侧的搜索框，以及页面顶部的「键位方案」一行。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct KeysHeader {
    /// 「键位方案」一行，样式与设置页中带说明的一行相同。
    pub keymap: Rect,
    /// 「键位方案」一行右端点击后弹出菜单的值。
    pub value: Rect,
    /// 标题行右侧的搜索框。
    pub search: Rect,
    /// 搜索框右端的「录制按键」按钮。
    pub record: Rect,
}

/// 「快捷键」页中展开的行：正在修改的一行 `open`、同时收起的一行 `closing`，`t` 是展开、收起的
/// 进度（0 到 1）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct KeyRows {
    /// 正在修改快捷键的一行。
    pub open: Option<winc_keymap::RowId>,
    /// 正在收起的一行。
    pub closing: Option<winc_keymap::RowId>,
    /// 过渡的进度，1 表示已结束。
    pub t: f32,
}

impl KeyRows {
    /// 返回 `row` 一行的高度：展开的行由 [`KEYS_ROW`] 过渡到 [`KEYS_EDIT_H`]，收起的行相反。
    pub fn height(self, row: winc_keymap::RowId) -> f32 {
        let extra = KEYS_EDIT_H - KEYS_ROW;
        if self.open == Some(row) {
            KEYS_ROW + extra * self.t
        } else if self.closing == Some(row) {
            KEYS_ROW + extra * (1.0 - self.t)
        } else {
            KEYS_ROW
        }
    }
}

/// 「快捷键」页的几何：标题行中的搜索框（右端是「录制按键」）、页面顶部固定的「键位方案」，
/// 下方按分组列出命令和键位，可以滚动。内置命令的各组之后是「插件」一组。
///
/// 页面布局相同：组上方是小标题，组内每行一个命令，行与行之间有一条细线。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeysLayout {
    /// 顶部固定的部分。
    pub header: KeysHeader,
    /// 「键位方案」下方可以滚动的区域。
    pub list: Rect,
    /// 各组的标题：标题所在行的位置和标题文字。
    pub headings: Vec<(Rect, &'static str)>,
    /// 各组的底色区域。
    pub groups: Vec<Rect>,
    /// 组内行与行之间的细线。
    pub separators: Vec<Rect>,
    /// 各命令行的位置，以及对应的键位行在 `source` 中的序号（组，组内的行）。组的序号等于
    /// `source` 的长度时，行在 `plugins` 中。
    pub rows: Vec<(Rect, (usize, usize))>,
    /// 筛选前内置命令的全部键位行。
    pub source: GroupRows,
    /// 筛选前「插件」一组的全部行。
    pub plugins: Arc<[winc_keymap::Row]>,
    /// 内容的总高度（像素），用于计算最大滚动量。
    pub content_h: f32,
}

/// 按组排列的内置命令键位行。
pub type GroupRows = Arc<[(winc_keymap::Group, Vec<winc_keymap::Row>)]>;

impl KeysLayout {
    /// 计算「快捷键」页的几何。
    ///
    /// `source` 是内置命令的全部键位行，`plugins` 是「插件」一组的行。
    /// 只列出 `keep` 为真的行。各行的高度见 `edit`。`scroll` 是列表的滚动量（像素）。
    pub fn compute(
        settings: &SettingsLayout,
        (source, plugins): (GroupRows, Arc<[winc_keymap::Row]>),
        keep: impl Fn(&winc_keymap::Row) -> bool,
        edit: KeyRows,
        scroll: f32,
    ) -> Self {
        let body = settings.body;
        let x = body.x + SETTINGS_PAD;
        let w = (body.w - SETTINGS_PAD * 2.0).max(0.0);
        let header = Self::header(settings);
        let top = header.keymap.bottom() + SETTINGS_GROUP_GAP;
        let list = Rect::new(body.x, top, body.w, (body.bottom() - top).max(0.0));

        let mut layout = KeysLayout {
            header,
            list,
            source: Arc::clone(&source),
            plugins: Arc::clone(&plugins),
            ..KeysLayout::default()
        };
        let mut y = list.y - scroll;
        let mut shown = 0;
        let extra = (!plugins.is_empty()).then_some((winc_keymap::Group::Plugins, &plugins[..]));
        let groups = (source.iter()).map(|(group, rows)| (*group, rows.as_slice()));
        for (g, (group, rows)) in groups.chain(extra).enumerate() {
            let kept: Vec<usize> = (0..rows.len()).filter(|&r| keep(&rows[r])).collect();
            if kept.is_empty() {
                continue;
            }
            if shown > 0 {
                y += SETTINGS_GROUP_GAP;
            }
            shown += 1;
            let title = Rect::new(x + SETTINGS_INSET, y, w, SETTINGS_TITLE);
            layout.headings.push((title, group.title()));
            y += SETTINGS_TITLE;
            let block = y;
            for (n, r) in kept.into_iter().enumerate() {
                if n > 0 {
                    let inner = (w - SETTINGS_INSET * 2.0).max(0.0);
                    layout
                        .separators
                        .push(Rect::new(x + SETTINGS_INSET, y, inner, 1.0));
                }
                let h = edit.height(rows[r].id);
                layout.rows.push((Rect::new(x, y, w, h), (g, r)));
                y += h;
            }
            layout.groups.push(Rect::new(x, block, w, y - block));
        }
        layout.content_h = y + scroll - list.y + SETTINGS_BOTTOM;
        layout
    }

    /// 返回设置页顶部固定部分的位置。
    ///
    /// 这部分与列表内容和滚动无关；悬停、点击只需这几个矩形，不必筛选整张键位表。
    pub fn header(settings: &SettingsLayout) -> KeysHeader {
        let body = settings.body;
        let x = body.x + SETTINGS_PAD;
        let w = (body.w - SETTINGS_PAD * 2.0).max(0.0);
        let keymap = Rect::new(x, body.y + 4.0, w, SETTINGS_ROW_TALL);
        let value = Rect::new(
            keymap.right() - SETTINGS_INSET + SETTINGS_GLYPH_PAD - KEYS_KEYMAP_W,
            (keymap.y + (keymap.h - SETTINGS_CONTROL_H) / 2.0).round(),
            KEYS_KEYMAP_W,
            SETTINGS_CONTROL_H,
        );
        // 与分类栏顶部的搜索框同高、在标题行中垂直居中；右端避开关闭按钮（或独立窗口的右端窗口按钮）。
        let header = settings.header;
        let end = super::header::controls_right(header, settings.close, body.right());
        let search_w = KEYS_SEARCH_W.min((header.w / 2.0).max(0.0));
        let search = Rect::new(
            end - search_w,
            header.y + (header.h - SETTINGS_CONTROL_H) / 2.0,
            search_w,
            SETTINGS_CONTROL_H,
        );
        let record = Rect::new(
            search.right() - 4.0 - KEYS_RECORD,
            search.y + (search.h - KEYS_RECORD) / 2.0,
            KEYS_RECORD,
            KEYS_RECORD,
        );
        KeysHeader {
            keymap,
            value,
            search,
            record,
        }
    }

    /// 返回各命令行的位置和对应的键位行。
    pub fn rows(&self) -> impl Iterator<Item = (Rect, &winc_keymap::Row)> {
        (self.rows.iter()).map(|&(rect, (g, r))| match self.source.get(g) {
            Some((_, rows)) => (rect, &rows[r]),
            None => (rect, &self.plugins[r]),
        })
    }

    /// 返回列表的最大滚动量（像素）。
    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.list.h).max(0.0)
    }
}
