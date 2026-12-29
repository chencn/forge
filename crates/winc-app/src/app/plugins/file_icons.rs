//! 插件提供的文件图标：按文件名查找插件目录中的 SVG 图标，并保持图标自身的颜色。

use cpui_render::{Frame, Rect};
use winc_syntax::FileNames;

use super::interface::{Icon, IconPixels};
use super::*;

/// 文件图标在逻辑像素中的最长边，略大于 12 像素宽的文件图标位，与同一行的文字留有间隔。
const EDGE: f32 = 13.0;

/// 已启用插件提供的文件图标。文件名查到的是 `icons` 中的序号。
#[derive(Debug, Default, PartialEq)]
pub(super) struct FileIcons {
    names: FileNames<usize>,
    icons: Vec<Icon>,
}

impl FileIcons {
    /// 加入插件 `plugin` 的文件图标，`loaded` 是各条目已读取的图标。
    ///
    /// 已有插件登记的扩展名或文件名保留原条目，冲突合并为 `problems` 中的一条。
    pub(super) fn add(
        &mut self,
        plugin: &Plugin,
        loaded: &[Option<Icon>],
        problems: &mut Vec<String>,
    ) {
        let mut taken = Vec::new();
        for (entry, icon) in plugin.file_icons.iter().zip(loaded) {
            let Some(icon) = icon else { continue };
            let index = self.icons.len();
            let mut used = false;
            let extensions = entry.extensions.iter().map(|name| (name, false));
            let names = entry.file_names.iter().map(|name| (name, true));
            for (name, exact) in extensions.chain(names) {
                if self.names.insert(name, exact, index) {
                    used = true;
                } else {
                    taken.push(name.clone());
                }
            }
            if used {
                self.icons.push(icon.clone());
            }
        }
        if !taken.is_empty() {
            let names = super::provides::listed(&taken);
            problems.push(super::contributions::conflict("fileIcons", &names));
        }
    }

    /// 返回文件名 `name` 的图标序号：先按完整文件名，再按最长的匹配扩展名。
    fn find(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }
}

impl App {
    /// 返回插件为文件名 `name` 提供的图标序号，没有时为 `None`。
    pub(crate) fn plugin_file_icon(&self, name: &str) -> Option<usize> {
        self.contributions()?.file_icons.find(name)
    }

    /// 以 `center` 为中心绘制序号为 `index` 的插件文件图标。图标正在栅格化时留空，无法绘制时返回
    /// `false`，调用方绘制内置图标。
    pub(crate) fn draw_plugin_file_icon(
        &self,
        frame: &mut Frame<'_>,
        index: usize,
        (cx, cy): (f32, f32),
        clip: Rect,
    ) -> bool {
        let Some(icon) = self
            .contributions()
            .and_then(|active| active.file_icons.icons.get(index))
        else {
            return false;
        };
        let scale = frame.scale();
        let edge = (EDGE * scale).round().max(1.0) as u32;
        let pixels = match icon.natural(self, edge) {
            IconPixels::Ready(pixels) => pixels,
            IconPixels::Pending => return true,
            IconPixels::Failed => return false,
        };
        let fit = EDGE / pixels.width.max(pixels.height).max(1) as f32;
        let (w, h) = (pixels.width as f32 * fit, pixels.height as f32 * fit);
        let snap = |value: f32| (value * scale).round() / scale;
        let rect = Rect::new(snap(cx - w / 2.0), snap(cy - h / 2.0), w, h);
        frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
        true
    }
}
