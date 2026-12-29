//! 颜色装饰器的交互式取色器浮窗：点击编辑器中的颜色色块弹出，支持 HSV 色域选择、色相与
//! 透明度滑块、原色/当前色对比预览以及 `hex` / `rgb` / `hsl` 格式切换，拖动时实时写回文档。

use std::ops::Range;

use cpui_render::Rect;
use winc_editor::{ColorFormat, DocumentId, format_color};

use crate::app::App;
use crate::app::plugins::code::views::PALETTE;

/// 编辑区中绘制的一个色块的命中信息（每帧绘制时记录）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct SwatchHit {
    /// 所属文档编号。
    pub doc: DocumentId,
    /// 行号（从 0 起）。
    pub line: usize,
    /// 行内列（字符偏移）。
    pub col: usize,
    /// 色块在窗口中的矩形。
    pub rect: Rect,
}

/// 正在取色器中拖动的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorDrag {
    /// 饱和度 / 明度二维区域。
    Sv,
    /// 色相滑块。
    Hue,
    /// 透明度滑块。
    Alpha,
}

/// 取色器浮窗的状态。
#[derive(Debug, Clone)]
pub(crate) struct ColorPicker {
    /// 正在编辑的文档编号。
    pub doc: DocumentId,
    /// 批注工具由视图编号与工具索引定位，取色时不修改文档文字。
    ink: Option<(u64, usize)>,
    /// 当前颜色字面量在文档中的字符范围；实时修改后随之更新。
    pub range: Range<usize>,
    /// `range` 对应的文档版本。
    revision: u64,
    /// 当前输出格式。
    pub format: ColorFormat,
    /// 色相（0.0..360.0）。
    pub h: f32,
    /// 饱和度（0.0..=1.0）。
    pub s: f32,
    /// 明度（0.0..=1.0）。
    pub v: f32,
    /// 不透明度（0.0..=1.0）。
    pub alpha: f32,
    /// 打开时的原始 RGBA 与格式，用于对比预览及按 `Esc` 撤销。
    pub original: ([u8; 4], ColorFormat),
    /// 触发取色器的色块矩形，用于定位浮窗。
    pub anchor: Rect,
    /// 当前正在拖动的滑块或区域。
    pub drag: Option<ColorDrag>,
    /// 本次取色器交互是否已开启撤销分组（使整次调色合并为一个撤销单元）。
    undo_grouped: bool,
}

/// 取色器浮窗各部件的布局矩形，供绘制与鼠标命中测试共用。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColorPickerParts {
    /// 整个浮窗矩形。
    pub panel: Rect,
    /// 顶部原色预览半块（点击恢复原色）。
    pub preview_old: Rect,
    /// 顶部当前色预览半块。
    pub preview_new: Rect,
    /// 顶部颜色字面量与格式切换按钮（点击在 Hex / RGB / HSL 间切换）。
    pub format_button: Rect,
    /// 饱和度 / 明度二维面板。
    pub sv_box: Rect,
    /// 色相滑块条。
    pub hue_bar: Rect,
    /// 不透明度滑块条。
    pub alpha_bar: Rect,
    /// 批注预设颜色的色块，与 [`PALETTE`] 依次对应，修改文档中的颜色时没有这一行。
    pub swatches: Option<[Rect; PALETTE.len()]>,
}

impl ColorPicker {
    /// 将当前 HSVA 换算为 RGBA 字节数组。
    pub(crate) fn rgba(&self) -> [u8; 4] {
        let [r, g, b] = hsv_to_rgb(self.h, self.s, self.v);
        let byte = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        [byte(r), byte(g), byte(b), byte(self.alpha)]
    }

    /// 返回当前格式化后的颜色字面量文本。
    pub(crate) fn formatted(&self) -> String {
        format_color(self.rgba(), self.format)
    }

    /// 返回当前格式短标签（`HEX` / `RGB` / `HSL`）。
    pub(crate) fn format_tag(&self) -> &'static str {
        match self.format {
            ColorFormat::Hex => "HEX",
            ColorFormat::Rgb => "RGB",
            ColorFormat::Hsl => "HSL",
        }
    }

    /// 若当前色值或格式相对打开时已修改，则恢复原始值并返回 `true`。
    fn restore_original(&mut self) -> bool {
        if self.rgba() == self.original.0 && self.format == self.original.1 {
            return false;
        }
        let (rgba, format) = self.original;
        let (h, s, v, alpha) = rgba_to_hsva(rgba);
        (self.h, self.s, self.v, self.alpha, self.format) = (h, s, v, alpha, format);
        true
    }

    /// 计算取色器在窗口 `(window_w, window_h)` 中的各部件矩形。
    pub(crate) fn parts(&self, window_w: f32, window_h: f32) -> ColorPickerParts {
        const W: f32 = 236.0;
        const PAD: f32 = 12.0;
        const SV_H: f32 = 132.0;
        const CONTROLS_H: f32 = 28.0;
        const BAR_H: f32 = 10.0;
        const FOOTER_H: f32 = 26.0;
        const GAP: f32 = 10.0;
        const SWATCH: f32 = 18.0;
        const MARGIN: f32 = 8.0;
        let presets = if self.ink.is_some() {
            GAP + SWATCH
        } else {
            0.0
        };
        let h = PAD + SV_H + GAP + CONTROLS_H + GAP + FOOTER_H + presets + PAD;

        let x = self
            .anchor
            .x
            .clamp(MARGIN, (window_w - W - MARGIN).max(MARGIN));
        let below = self.anchor.bottom() + 6.0;
        let y = if below + h + MARGIN <= window_h {
            below
        } else {
            (self.anchor.y - h - 6.0).max(MARGIN)
        };
        let panel = Rect::new(x.round(), y.round(), W, h);
        let inner_w = W - 2.0 * PAD;
        let inner_x = panel.x + PAD;
        let mut cy = panel.y + PAD;

        let sv_box = Rect::new(inner_x, cy, inner_w, SV_H);
        cy += SV_H + GAP;

        let preview_size = CONTROLS_H;
        let preview_old = Rect::new(inner_x, cy, preview_size / 2.0, preview_size);
        let preview_new = Rect::new(preview_old.right(), cy, preview_size / 2.0, preview_size);
        let bar_x = preview_new.right() + 10.0;
        let bar_w = (panel.right() - PAD - bar_x).max(0.0);
        let hue_bar = Rect::new(bar_x, cy, bar_w, BAR_H);
        let alpha_bar = Rect::new(bar_x, cy + CONTROLS_H - BAR_H, bar_w, BAR_H);
        cy += CONTROLS_H + GAP;

        let tag_w = 44.0;
        let format_button = Rect::new(panel.right() - PAD - tag_w, cy, tag_w, FOOTER_H);
        cy += FOOTER_H + GAP;

        let step = (inner_w - SWATCH) / (PALETTE.len() - 1) as f32;
        let swatches = self.ink.is_some().then(|| {
            std::array::from_fn(|i| Rect::new(inner_x + i as f32 * step, cy, SWATCH, SWATCH))
        });

        ColorPickerParts {
            panel,
            preview_old,
            preview_new,
            format_button,
            sv_box,
            hue_bar,
            alpha_bar,
            swatches,
        }
    }
}

/// 将 HSV（`h` 为 0..360，`s`、`v` 为 0..=1）换算为线性 0..=1 的 RGB。
pub(crate) fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let [r, g, b] = match h as u32 {
        0..60 => [c, x, 0.0],
        60..120 => [x, c, 0.0],
        120..180 => [0.0, c, x],
        180..240 => [0.0, x, c],
        240..300 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    [r + m, g + m, b + m]
}

/// 将 RGBA 字节数组换算为 `(h, s, v, alpha)`。
fn rgba_to_hsva([r, g, b, a]: [u8; 4]) -> (f32, f32, f32, f32) {
    let (rf, gf, bf) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == rf {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if max == gf {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max, f32::from(a) / 255.0)
}

impl App {
    /// 返回坐标 `(x, y)` 命中的编辑区颜色色块。
    pub(in crate::app) fn swatch_at(&self, x: f32, y: f32) -> Option<SwatchHit> {
        self.overlays
            .swatch_hits
            .borrow()
            .iter()
            .copied()
            .find(|hit| hit.rect.contains(x, y))
    }

    /// 打开对应色块 `hit` 的交互式取色器浮窗。
    pub(in crate::app) fn open_color_picker(&mut self, hit: SwatchHit) {
        self.close_color_picker(false);
        let Some(doc) = self.editor.document(hit.doc) else {
            return;
        };
        if doc.unwritable_reason().is_some() {
            return;
        }
        let Some((range, rgba, format)) = doc.swatch_at(hit.line, hit.col) else {
            return;
        };
        self.show_picker(hit.doc, hit.rect, range, rgba, format, None);
    }

    pub(in crate::app) fn open_ink_picker(
        &mut self,
        doc: DocumentId,
        anchor: Rect,
        target: (u64, usize),
        rgba: [u8; 4],
    ) {
        self.show_picker(doc, anchor, 0..0, rgba, ColorFormat::Hex, Some(target));
    }

    fn show_picker(
        &mut self,
        doc: DocumentId,
        anchor: Rect,
        range: Range<usize>,
        rgba: [u8; 4],
        format: ColorFormat,
        ink: Option<(u64, usize)>,
    ) {
        let (h, s, v, alpha) = rgba_to_hsva(rgba);
        let revision = self.editor.document(doc).map_or(0, |doc| doc.revision);
        self.overlays.color_picker = Some(ColorPicker {
            doc,
            ink,
            range,
            revision,
            format,
            h,
            s,
            v,
            alpha,
            original: (rgba, format),
            anchor,
            drag: None,
            undo_grouped: false,
        });
        self.request_redraw();
    }

    /// 文档是否在取色器之外被修改过，此时 `range` 不再可靠。
    fn color_picker_stale(&self, picker: &ColorPicker) -> bool {
        picker.ink.is_none()
            && (self.editor.document(picker.doc)).is_none_or(|doc| doc.revision != picker.revision)
    }

    /// 关闭取色器浮窗；`revert` 为 `true` 且已改动时恢复打开前的原始色值与格式。
    pub(in crate::app) fn close_color_picker(&mut self, revert: bool) {
        let Some(picker) = self.overlays.color_picker.take() else {
            return;
        };
        if picker.undo_grouped
            && let Some(doc) = self.editor.document_mut(picker.doc)
        {
            doc.end_undo_group();
        }
        if revert
            && picker.undo_grouped
            && !self.color_picker_stale(&picker)
            && self.editor.active().is_some_and(|doc| doc.id == picker.doc)
        {
            self.run(winc_editor::Command::Undo);
        }
        self.request_redraw();
    }

    /// 处理取色器浮窗内的鼠标按下；返回是否已消费此次点击。
    pub(in crate::app) fn press_color_picker(&mut self, x: f32, y: f32) -> bool {
        let Some(picker) = self.overlays.color_picker.as_ref() else {
            return false;
        };
        let parts = picker.parts(self.layout.window.w, self.layout.window.h);
        if !parts.panel.contains(x, y) {
            self.close_color_picker(false);
            return false;
        }
        if self.color_picker_stale(picker) {
            self.close_color_picker(false);
            return true;
        }
        let mut picker = self.overlays.color_picker.take().unwrap();
        let drag = [
            (parts.sv_box, ColorDrag::Sv),
            (parts.hue_bar, ColorDrag::Hue),
            (parts.alpha_bar, ColorDrag::Alpha),
        ]
        .into_iter()
        .find(|(rect, _)| rect.contains(x, y))
        .map(|(_, drag)| drag);
        let preset = (parts.swatches.iter().flatten().zip(PALETTE))
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, rgb)| rgb);
        let changed = if let Some(rgb) = preset {
            let [_, r, g, b] = rgb.to_be_bytes();
            (picker.h, picker.s, picker.v, _) = rgba_to_hsva([r, g, b, 255]);
            true
        } else if parts.preview_old.contains(x, y) {
            picker.restore_original()
        } else if parts.format_button.contains(x, y) {
            picker.format = picker.format.next();
            true
        } else if let Some(drag) = drag {
            picker.drag = Some(drag);
            Self::update_color_from_point(&mut picker, parts, x, y);
            true
        } else {
            false
        };
        if changed {
            self.write_color_picker(&mut picker);
        }
        self.overlays.color_picker = Some(picker);
        self.request_redraw();
        true
    }

    /// 处理取色器浮窗内的鼠标拖动；返回是否正在拖动取色器。
    pub(in crate::app) fn drag_color_picker(&mut self, x: f32, y: f32) -> bool {
        if (self.overlays.color_picker.as_ref())
            .is_some_and(|picker| picker.drag.is_some() && self.color_picker_stale(picker))
        {
            self.close_color_picker(false);
            return true;
        }
        let Some(mut picker) = self.overlays.color_picker.take() else {
            return false;
        };
        let dragging = picker.drag.is_some();
        if dragging {
            let parts = picker.parts(self.layout.window.w, self.layout.window.h);
            Self::update_color_from_point(&mut picker, parts, x, y);
            self.write_color_picker(&mut picker);
            self.request_redraw();
        }
        self.overlays.color_picker = Some(picker);
        dragging
    }

    /// 结束取色器中的拖动状态。
    pub(in crate::app) fn release_color_picker(&mut self) {
        if let Some(picker) = &mut self.overlays.color_picker {
            picker.drag = None;
        }
    }

    fn update_color_from_point(picker: &mut ColorPicker, parts: ColorPickerParts, x: f32, y: f32) {
        match picker.drag {
            Some(ColorDrag::Sv) => {
                picker.s = ((x - parts.sv_box.x) / parts.sv_box.w.max(1.0)).clamp(0.0, 1.0);
                picker.v = 1.0 - ((y - parts.sv_box.y) / parts.sv_box.h.max(1.0)).clamp(0.0, 1.0);
            }
            Some(ColorDrag::Hue) => {
                let t = ((x - parts.hue_bar.x) / parts.hue_bar.w.max(1.0)).clamp(0.0, 1.0);
                picker.h = (t * 360.0).min(359.99);
            }
            Some(ColorDrag::Alpha) => {
                picker.alpha =
                    ((x - parts.alpha_bar.x) / parts.alpha_bar.w.max(1.0)).clamp(0.0, 1.0);
            }
            None => {}
        }
    }

    /// 将 `picker` 当前色值写回对应文档的字面量位置，并更新 `picker.range`。
    fn write_color_picker(&mut self, picker: &mut ColorPicker) {
        if let Some((view, tool)) = picker.ink {
            self.set_ink_colour(view, tool, picker.rgba());
            return;
        }
        let Some(index) = self.editor.index_of(picker.doc) else {
            return;
        };
        if self.editor.active != Some(index) {
            return;
        }
        let text = picker.formatted();
        let start = picker.range.start;
        let end = picker.range.end;
        let Some(rope) = self.editor.documents[index].text().rope() else {
            return;
        };
        if start > end || end > rope.len_chars() {
            return;
        }
        if rope.slice(start..end) == text.as_str() {
            return;
        }
        if !picker.undo_grouped {
            self.editor.documents[index].begin_undo_group();
            picker.undo_grouped = true;
        }
        self.editor.documents[index].selection = winc_core::Selection::new(start, end);
        self.run(winc_editor::Command::Insert(text.clone()));
        let new_end = start + text.chars().count();
        picker.range = start..new_end;
        if let Some(doc) = self.editor.document_mut(picker.doc) {
            doc.selection = winc_core::Selection::new(new_end, new_end);
            picker.revision = doc.revision;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_picker_drags_collapse_into_single_undo_and_esc_reverts_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("style.css");
        std::fs::write(&file, "a { color: #ff0000; }").unwrap();
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.open_path(&file);
        app.editor
            .active_mut()
            .unwrap()
            .update_swatches(std::slice::from_ref(&(0..1)), true);
        let doc_id = app.editor.active().unwrap().id;
        let hit = SwatchHit {
            doc: doc_id,
            line: 0,
            col: 11,
            rect: Rect::new(0.0, 0.0, 12.0, 12.0),
        };

        // 多次拖动调整颜色后关闭，一次 Undo 即可回到原色。
        app.open_color_picker(hit);
        let mut picker = app.overlays.color_picker.take().unwrap();
        for h in [60.0, 120.0, 200.0, 280.0] {
            picker.h = h;
            app.write_color_picker(&mut picker);
        }
        app.overlays.color_picker = Some(picker);
        app.close_color_picker(false);
        assert_ne!(
            app.editor
                .active()
                .unwrap()
                .text()
                .rope()
                .unwrap()
                .to_string(),
            "a { color: #ff0000; }"
        );
        app.run(winc_editor::Command::Undo);
        assert_eq!(
            app.editor
                .active()
                .unwrap()
                .text()
                .rope()
                .unwrap()
                .to_string(),
            "a { color: #ff0000; }"
        );

        // 打开后修改再按 Esc（revert = true）直接撤销回原状，不留多余历史。
        app.editor
            .active_mut()
            .unwrap()
            .update_swatches(std::slice::from_ref(&(0..1)), true);
        app.open_color_picker(hit);
        let mut picker = app.overlays.color_picker.take().unwrap();
        picker.h = 180.0;
        app.write_color_picker(&mut picker);
        app.overlays.color_picker = Some(picker);
        app.close_color_picker(true);
        assert_eq!(
            app.editor
                .active()
                .unwrap()
                .text()
                .rope()
                .unwrap()
                .to_string(),
            "a { color: #ff0000; }"
        );
    }

    /// 取色期间撤销后不再按旧范围写回，按 `Esc` 也不撤销之前的修改。
    #[test]
    fn color_picker_stops_writing_after_the_text_changed_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("style.css");
        std::fs::write(&file, "a { color: #f00; }").unwrap();
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.open_path(&file);
        app.run(winc_editor::Command::Insert(" ".into()));
        let hit = SwatchHit {
            doc: app.editor.active().unwrap().id,
            line: 0,
            col: 12,
            rect: Rect::new(0.0, 0.0, 12.0, 12.0),
        };
        let text = |app: &App| app.editor.active().unwrap().text_range(0, usize::MAX);
        let before = text(&app);
        for revert in [false, true] {
            let doc = app.editor.active_mut().unwrap();
            doc.update_swatches(std::slice::from_ref(&(0..1)), true);
            app.open_color_picker(hit);
            let picker = app.overlays.color_picker.as_ref().unwrap();
            let bar = picker
                .parts(app.layout.window.w, app.layout.window.h)
                .sv_box;
            assert!(app.press_color_picker(bar.x + 9.0, bar.y + 9.0));
            assert_ne!(text(&app), before);
            app.run(winc_editor::Command::Undo);
            assert_eq!(text(&app), before);
            if revert {
                app.close_color_picker(true);
            } else {
                assert!(app.drag_color_picker(bar.x + 30.0, bar.y + 30.0));
            }
            assert_eq!(text(&app), before);
            assert!(app.overlays.color_picker.is_none());
        }
    }
}
