//! 语言提示卡片（悬停说明、签名帮助、诊断卡片、补全说明）的交互：内容超过卡片最大高度时在卡片
//! 内滚动，拖动选择文字并复制，点击说明中的链接。
//!
//! 卡片的排版结果（[`TextMap`]）在绘制时生成并跨帧复用；交互依据上一帧记录的 [`TipHit`]，
//! 不重新排版。卡片不取得键盘焦点，只在有选区时接管复制快捷键。

use std::cell::Ref;
use std::ops::Range;

use cpui_render::Rect;
use winc_core::movement::word_class;
use winit::event::{MouseButton, MouseScrollDelta};

use super::*;

/// 滚轮转动一格时卡片滚动的距离（逻辑像素，54）：三行说明，每行 18 逻辑像素（`TIP_LINE`）。
///
/// 行数等于编辑区在 macOS 上每格滚动的行数。
const WHEEL_STEP: f32 = 54.0;

/// 拖动选择越过卡片上下边缘时，每次移动鼠标最多滚动的距离（逻辑像素，18），等于一行说明。
const DRAG_STEP: f32 = 18.0;

/// 可以交互的语言提示卡片。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TipCard {
    /// 鼠标或命令触发的悬停说明。
    Hover,
    /// 签名帮助。
    Signature,
    /// 指针所指诊断的卡片，可合并名字的说明。
    Diagnostic,
    /// 跳转到诊断后显示的诊断卡片。
    Hint,
    /// 补全列表旁的候选说明。
    Completion,
}

impl TipCard {
    /// 全部卡片，按 `as usize` 的顺序。
    const ALL: [TipCard; 5] = [
        TipCard::Hover,
        TipCard::Signature,
        TipCard::Diagnostic,
        TipCard::Hint,
        TipCard::Completion,
    ];
}

/// 卡片中一部分文字的排版结果所在的缓存。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TipSource {
    /// 悬停说明、签名帮助与诊断卡片共用的说明排版（`Manager::tip`）。
    Tip,
    /// 补全说明的排版。
    Completion,
    /// 诊断卡片中各条诊断的排版：0 为指针所指的卡片，1 为跳转后的卡片。
    Entries(usize),
}

/// 卡片中的一部分文字及其位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TipSection {
    /// 排版结果所在的缓存。
    pub(crate) source: TipSource,
    /// 文字起点的横坐标（逻辑像素，窗口坐标）。
    pub(crate) x: f32,
    /// 该部分第一行的上沿相对卡片内容顶部的距离（逻辑像素）。
    pub(crate) y: f32,
}

/// 本帧绘制的一张语言提示卡片，供滚动、选择和指针样式的命中测试使用。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TipHit {
    /// 卡片。
    pub(crate) card: TipCard,
    /// 卡片内容的标识，内容变化时改变；选区和滚动位置只对同一内容有效。
    pub(crate) stamp: u64,
    /// 卡片及其与所附一行之间的空隙；指针在其中时卡片保持显示。
    pub(crate) zone: Rect,
    /// 内容滚动的显示区域（窗口坐标），高度为卡片内容的显示高度。
    pub(crate) view: Rect,
    /// 内容的总高度（逻辑像素）；超过 `view` 的高度时可以滚动。
    pub(crate) content: f32,
    /// 卡片中可以选择的文字，按从上到下的顺序。
    pub(crate) sections: [Option<TipSection>; 2],
}

impl TipHit {
    /// 最大滚动距离（逻辑像素）；内容放得下时为 0。
    pub(crate) fn max_scroll(&self) -> f32 {
        (self.content - self.view.h).max(0.0)
    }
}

/// 卡片中文字的位置：所在部分、段落和段落中的字节偏移。按先后顺序比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct TipPos {
    /// 所在部分在 [`TipHit::sections`] 中的序号。
    pub(crate) section: usize,
    /// 段落在 [`TextMap::paras`] 中的序号。
    pub(crate) para: usize,
    /// 段落中的字节偏移，位于字符边界上。
    pub(crate) byte: usize,
}

/// 卡片一部分中所选的范围：起点与终点的（段落，字节偏移），起点早于终点。
pub(crate) type TipSpan = ((usize, usize), (usize, usize));

/// 卡片中的一个显示行。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextRow {
    /// 所属段落在 [`TextMap::paras`] 中的序号。
    pub(crate) para: usize,
    /// 本行在段落中的字节范围。
    pub(crate) bytes: Range<usize>,
    /// 本行的上沿（逻辑像素，相对所在部分第一行的上沿）。
    pub(crate) top: f32,
    /// 行高（逻辑像素）。
    pub(crate) height: f32,
    /// 本行各字符边界在 [`TextMap`] 的边界表中的范围。
    stops: Range<usize>,
}

/// 卡片中一部分文字的位置：各段落的源文字、各显示行及其中每个字符边界的横坐标。
///
/// 复制时按段落取源文字，段落之间以换行连接，不受折行影响。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct TextMap {
    /// 各段落的源文字；不可选择的段落（分隔线）为 `None`。
    pub(crate) paras: Vec<Option<String>>,
    /// 各显示行，按从上到下的顺序。
    pub(crate) rows: Vec<TextRow>,
    /// 各行的字符边界：段落中的字节偏移，及相对文字起点的横坐标（逻辑像素）。
    stops: Vec<(usize, f32)>,
    /// 可以打开的链接：段落、字节范围与地址，按段落和起点排列。
    links: Vec<(usize, Range<usize>, String)>,
}

impl TextMap {
    /// 清空全部内容，保留已分配的内存。
    pub(crate) fn clear(&mut self) {
        self.paras.clear();
        self.rows.clear();
        self.stops.clear();
        self.links.clear();
    }

    /// 加入一个段落：源文字 `text`（不可选择时为 `None`）及其中的链接，返回段落的序号。
    pub(crate) fn push_para(
        &mut self,
        text: Option<&str>,
        links: &[(Range<usize>, String)],
    ) -> usize {
        let para = self.paras.len();
        self.paras.push(text.map(str::to_owned));
        let links = links
            .iter()
            .map(|(range, url)| (para, range.clone(), url.clone()));
        self.links.extend(links);
        para
    }

    /// 加入段落 `para` 中字节范围 `bytes` 的一个显示行：上沿 `top`、行高 `height`（逻辑像素），
    /// `advances` 为其中每个字符的宽度（逻辑像素），个数不足时其余字符按 0 计。
    pub(crate) fn push_row(
        &mut self,
        para: usize,
        bytes: Range<usize>,
        (top, height): (f32, f32),
        advances: &[f32],
    ) {
        let text = self
            .paras
            .get(para)
            .and_then(Option::as_deref)
            .unwrap_or("");
        let start = self.stops.len();
        let mut x = 0.0;
        self.stops.push((bytes.start, x));
        let slice = text.get(bytes.clone()).unwrap_or("");
        for (k, (i, c)) in slice.char_indices().enumerate() {
            x += advances.get(k).copied().unwrap_or(0.0);
            self.stops.push((bytes.start + i + c.len_utf8(), x));
        }
        let stops = start..self.stops.len();
        self.rows.push(TextRow {
            para,
            bytes,
            top,
            height,
            stops,
        });
    }

    /// 返回第 `row` 行中字节偏移 `byte` 处的横坐标（逻辑像素，相对文字起点）；超出该行时取
    /// 最近的一端。
    pub(crate) fn x_of(&self, row: &TextRow, byte: usize) -> f32 {
        let stops = &self.stops[row.stops.clone()];
        let i = stops.partition_point(|&(at, _)| at < byte);
        stops.get(i).or(stops.last()).map_or(0.0, |&(_, x)| x)
    }

    /// 返回 (`x`, `y`)（逻辑像素，相对文字起点与第一行的上沿）处最近的字符边界：段落与字节
    /// 偏移。位于两行之间时取较近的一行，位于全部行之上或之下时取第一行或最后一行。
    pub(crate) fn locate(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let i = self.rows.partition_point(|row| row.top + row.height <= y);
        let row = match (i.checked_sub(1).map(|i| &self.rows[i]), self.rows.get(i)) {
            (Some(above), Some(below)) if y < below.top => {
                if y - (above.top + above.height) < below.top - y {
                    above
                } else {
                    below
                }
            }
            (_, Some(row)) => row,
            (Some(last), None) => last,
            (None, None) => return None,
        };
        let stops = &self.stops[row.stops.clone()];
        let j = stops.partition_point(|&(_, sx)| sx < x);
        let near = match (j.checked_sub(1).map(|j| stops[j]), stops.get(j)) {
            (Some(left), Some(&right)) if x - left.1 <= right.1 - x => left,
            (_, Some(&right)) => right,
            (Some(left), None) => left,
            (None, None) => (row.bytes.start, 0.0),
        };
        Some((row.para, near.0))
    }

    /// 返回 (`x`, `y`)（坐标同 [`Self::locate`]）处字符所在链接的地址；该处不是链接时为
    /// `None`。
    pub(crate) fn link_at(&self, x: f32, y: f32) -> Option<&str> {
        let row = self
            .rows
            .iter()
            .find(|row| (row.top..row.top + row.height).contains(&y))?;
        let stops = &self.stops[row.stops.clone()];
        let j = stops.partition_point(|&(_, sx)| sx <= x).checked_sub(1)?;
        stops.get(j + 1)?;
        let byte = stops[j].0;
        self.links
            .iter()
            .find(|(para, range, _)| *para == row.para && range.contains(&byte))
            .map(|(.., url)| url.as_str())
    }

    /// 返回段落 `para` 中与字节范围 `bytes` 相交的链接（字节范围），按起点排列。
    pub(crate) fn links_in(
        &self,
        para: usize,
        bytes: &Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> {
        let bytes = bytes.clone();
        self.links
            .iter()
            .filter(move |(p, range, _)| {
                *p == para && range.start < bytes.end && range.end > bytes.start
            })
            .map(|(_, range, _)| range.clone())
    }

    /// 返回各行的总高度（逻辑像素）：最后一行的下沿。
    pub(crate) fn height(&self) -> f32 {
        self.rows.last().map_or(0.0, |row| row.top + row.height)
    }

    /// 返回段落 `para` 的字节长度；不可选择的段落为 0。
    fn para_len(&self, para: usize) -> usize {
        self.paras
            .get(para)
            .and_then(Option::as_deref)
            .map_or(0, str::len)
    }

    /// 返回段落 `para` 中包含字节偏移 `byte` 的词的字节范围：连续的同类字符（见
    /// [`word_class`]）。`byte` 位于段落末尾时取前一个字符所在的词。
    pub(crate) fn word(&self, para: usize, byte: usize) -> Range<usize> {
        let text = self
            .paras
            .get(para)
            .and_then(Option::as_deref)
            .unwrap_or("");
        let byte = byte.min(text.len());
        let Some(c) = text[byte..]
            .chars()
            .next()
            .or_else(|| text[..byte].chars().next_back())
        else {
            return byte..byte;
        };
        let at = if byte < text.len() {
            byte
        } else {
            byte - c.len_utf8()
        };
        let class = word_class(c);
        let start = text[..at]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| word_class(c) == class)
            .last()
            .map_or(at, |(i, _)| i);
        let end = text[at..]
            .char_indices()
            .find(|&(_, c)| word_class(c) != class)
            .map_or(text.len(), |(i, _)| at + i);
        start..end
    }
}

/// 拖动选择的单位：单击按字符，双击按词，三击按段落。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Para,
}

/// 卡片中的选区。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Select {
    /// 选区所在的卡片。
    card: TipCard,
    /// 选择时卡片内容的标识。
    stamp: u64,
    /// 选区的起点，即开始拖动的位置。
    anchor: TipPos,
    /// 选区随拖动移动的一端。
    head: TipPos,
}

/// 进行中的拖动选择。
#[derive(Debug)]
struct TipDrag {
    /// 选择的单位。
    unit: Unit,
    /// 按下时按单位选中的范围（起点不晚于终点）。
    origin: (TipPos, TipPos),
    /// 按下处的链接地址及提供文件链接的服务器。
    link: Option<(String, Option<LspSource>)>,
    /// 按下后选区是否改变过。
    moved: bool,
}

/// 语言提示卡片的滚动位置、选区和拖动。
#[derive(Default)]
pub(super) struct TipView {
    /// 各卡片的内容标识及滚动距离（逻辑像素），按 [`TipCard`] 的顺序。
    scrolls: [(u64, f32); TipCard::ALL.len()],
    /// 卡片中的选区；没有选区或起止相同时为 `None`。
    select: Option<Select>,
    /// 进行中的拖动选择。
    drag: Option<TipDrag>,
}

/// 返回 `maps` 中从 `from` 到 `to` 的源文字，段落之间以换行连接；不可选择的段落不计入。
pub(crate) fn selected_text(maps: &[&TextMap], from: TipPos, to: TipPos) -> String {
    let mut out = String::new();
    let mut first = true;
    for (section, map) in maps.iter().enumerate() {
        for (para, text) in map.paras.iter().enumerate() {
            let Some(text) = text else { continue };
            let start = TipPos {
                section,
                para,
                byte: 0,
            };
            let end = TipPos {
                byte: text.len(),
                ..start
            };
            // 只在边界上与选区相接的非空段落不计入：选区止于下一段的开头时不多出一个换行。
            let touched = (end == from || start == to) && start < end;
            if end < from || start > to || (from < to && touched) {
                continue;
            }
            let a = if start < from { from.byte } else { 0 };
            let b = if end > to { to.byte } else { text.len() };
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(text.get(a.min(b)..b).unwrap_or(""));
        }
    }
    out
}

impl App {
    /// 返回窗口坐标 (`x`, `y`) 处最上层的语言提示卡片在本帧命中范围中的序号。
    pub(in crate::app) fn lsp_tip_at(&self, x: f32, y: f32) -> Option<usize> {
        self.hits
            .lsp_tips
            .iter()
            .rposition(|hit| hit.zone.contains(x, y))
    }

    /// 卡片 `card` 是否应保持显示：指针在上一帧绘制的该卡片上，或其中有选区（包括正在拖动
    /// 选择）。有选区时指针离开卡片后仍可复制；在别处按下鼠标或按键时选区清除。
    pub(in crate::app) fn lsp_tip_holds(&self, card: TipCard) -> bool {
        let (x, y) = self.mouse();
        let tips = &self.lsp.tips;
        let selected = tips.select.is_some_and(|select| {
            select.card == card && (select.anchor != select.head || tips.drag.is_some())
        });
        selected
            || (self.hits.lsp_tips.iter()).any(|hit| hit.card == card && hit.zone.contains(x, y))
    }

    /// 返回卡片 `card` 在内容为 `stamp` 时的滚动距离（逻辑像素），尚未滚动时为 0。
    pub(crate) fn lsp_tip_scroll(&self, card: TipCard, stamp: u64) -> f32 {
        let (seen, scroll) = self.lsp.tips.scrolls[card as usize];
        if seen == stamp { scroll } else { 0.0 }
    }

    /// 返回卡片 `card` 在内容为 `stamp` 时的选区，起点不晚于终点；没有选区时为 `None`。
    pub(crate) fn lsp_tip_selection(&self, card: TipCard, stamp: u64) -> Option<(TipPos, TipPos)> {
        let select = self.lsp.tips.select.filter(|select| {
            select.card == card && select.stamp == stamp && select.anchor != select.head
        })?;
        Some((
            select.anchor.min(select.head),
            select.anchor.max(select.head),
        ))
    }

    /// 是否有卡片中的选区。
    pub(in crate::app) fn lsp_tip_selected(&self) -> bool {
        self.lsp
            .tips
            .select
            .is_some_and(|select| select.anchor != select.head)
    }

    /// 清除卡片中的选区并结束拖动选择。
    pub(in crate::app) fn clear_lsp_tip_selection(&mut self) {
        self.lsp.tips.drag = None;
        if self.lsp.tips.select.take().is_some() {
            self.request_redraw();
        }
    }

    /// 依据上一帧绘制的卡片整理滚动位置和选区：未绘制或内容已改变的卡片回到顶部，其中的选区
    /// 清除。每帧清空命中范围之前调用。
    pub(crate) fn lsp_tips_settle(&mut self) {
        let hits = &self.hits.lsp_tips;
        let tips = &mut self.lsp.tips;
        for card in TipCard::ALL {
            let stamp = hits
                .iter()
                .find(|hit| hit.card == card)
                .map(|hit| hit.stamp);
            let slot = &mut tips.scrolls[card as usize];
            if stamp != Some(slot.0) {
                *slot = (stamp.unwrap_or(0), 0.0);
            }
        }
        let shown = |select: &Select| {
            hits.iter()
                .any(|hit| hit.card == select.card && hit.stamp == select.stamp)
        };
        if !tips.select.as_ref().is_some_and(shown) {
            tips.select = None;
            tips.drag = None;
        }
    }

    /// 返回排版结果所在缓存中的文字位置。
    fn tip_map(&self, source: TipSource) -> Ref<'_, TextMap> {
        match source {
            TipSource::Tip => Ref::map(self.lsp.tip.borrow(), |layout| &layout.map),
            TipSource::Completion => {
                Ref::map(self.lsp_completion_doc_layout().borrow(), |layout| {
                    &layout.map
                })
            }
            TipSource::Entries(slot) => self.lsp_entry_map(slot),
        }
    }

    /// 返回卡片 `hit` 此刻的滚动距离：不超过最大滚动距离。
    fn tip_scroll_of(&self, hit: &TipHit) -> f32 {
        self.lsp_tip_scroll(hit.card, hit.stamp)
            .min(hit.max_scroll())
    }

    /// 返回卡片 `hit` 中窗口坐标 (`x`, `y`) 处的文字所在的部分，及相对该部分文字起点的坐标。
    ///
    /// 位于两部分之间时取较近的一部分。
    fn tip_section_at(
        &self,
        hit: &TipHit,
        x: f32,
        y: f32,
    ) -> Option<(usize, TipSection, f32, f32)> {
        let cy = y - hit.view.y + self.tip_scroll_of(hit);
        let mut chosen: Option<(usize, TipSection)> = None;
        for (index, section) in hit.sections.iter().enumerate() {
            let Some(section) = *section else { continue };
            if let Some((_, prev)) = chosen {
                let end = prev.y + self.tip_map(prev.source).height();
                if cy < (end + section.y) / 2.0 {
                    break;
                }
            }
            chosen = Some((index, section));
        }
        let (index, section) = chosen?;
        Some((index, section, x - section.x, cy - section.y))
    }

    /// 返回卡片 `hit` 中窗口坐标 (`x`, `y`) 处最近的文字位置。
    fn tip_pos(&self, hit: &TipHit, x: f32, y: f32) -> Option<TipPos> {
        let (section, at, lx, ly) = self.tip_section_at(hit, x, y)?;
        let (para, byte) = self.tip_map(at.source).locate(lx, ly)?;
        Some(TipPos {
            section,
            para,
            byte,
        })
    }

    /// 返回卡片 `hit` 中窗口坐标 (`x`, `y`) 处链接的地址。
    fn tip_link(&self, hit: &TipHit, x: f32, y: f32) -> Option<String> {
        if !hit.view.contains(x, y) {
            return None;
        }
        let (_, at, lx, ly) = self.tip_section_at(hit, x, y)?;
        self.tip_map(at.source).link_at(lx, ly).map(str::to_owned)
    }

    /// 返回卡片 `hit` 中位置 `pos` 处按 `unit` 选中的范围。
    fn tip_unit(&self, hit: &TipHit, pos: TipPos, unit: Unit) -> (TipPos, TipPos) {
        let Some(section) = hit.sections.get(pos.section).copied().flatten() else {
            return (pos, pos);
        };
        let map = self.tip_map(section.source);
        let range = match unit {
            Unit::Char => return (pos, pos),
            Unit::Word => map.word(pos.para, pos.byte),
            Unit::Para => 0..map.para_len(pos.para),
        };
        let at = |byte| TipPos { byte, ..pos };
        (at(range.start), at(range.end))
    }

    /// 鼠标在第 `index` 张卡片上按下：左键开始选择文字，单击、双击、三击分别按字符、词、段落；
    /// 按在链接上且松开前没有拖动时打开链接。其余按键不做处理，卡片保持显示。
    pub(in crate::app) fn lsp_tip_mouse_down(&mut self, index: usize, button: MouseButton) {
        let Some(hit) = self.hits.lsp_tips.get(index).copied() else {
            return;
        };
        if button != MouseButton::Left {
            return;
        }
        self.lsp.tips.drag = None;
        let (x, y) = self.pointer.mouse;
        let count = self.click_count(x, y);
        let Some(pos) = self.tip_pos(&hit, x, y) else {
            self.clear_lsp_tip_selection();
            return;
        };
        let unit = match count {
            1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Para,
        };
        let (anchor, head) = self.tip_unit(&hit, pos, unit);
        let link = (unit == Unit::Char)
            .then(|| self.tip_link(&hit, x, y))
            .flatten()
            .map(|url| {
                let wake = match hit.card {
                    TipCard::Hover | TipCard::Diagnostic => Some(self.lsp.hover.wake),
                    TipCard::Signature => Some(self.lsp.signature.wake),
                    TipCard::Completion => self.lsp_completion_doc_wake(),
                    TipCard::Hint => None,
                };
                (url, wake.and_then(|wake| self.lsp_source(wake)))
            });
        self.lsp.tips.select = Some(Select {
            card: hit.card,
            stamp: hit.stamp,
            anchor,
            head,
        });
        self.lsp.tips.drag = Some(TipDrag {
            unit,
            origin: (anchor, head),
            link,
            moved: false,
        });
        self.request_redraw();
    }

    /// 拖动选择时鼠标移到窗口坐标 (`x`, `y`)：选区的一端随之移动，越过卡片上下边缘时卡片随之
    /// 滚动。返回是否正在拖动选择。
    pub(in crate::app) fn lsp_tip_drag(&mut self, x: f32, y: f32) -> bool {
        let (Some(drag), Some(select)) = (self.lsp.tips.drag.as_ref(), self.lsp.tips.select) else {
            return false;
        };
        let (unit, (start, end)) = (drag.unit, drag.origin);
        let Some(hit) = (self.hits.lsp_tips.iter())
            .find(|hit| hit.card == select.card && hit.stamp == select.stamp)
            .copied()
        else {
            self.lsp.tips.drag = None;
            return false;
        };
        let scroll = self.tip_scroll_of(&hit);
        let shift = if y < hit.view.y {
            -(hit.view.y - y).min(DRAG_STEP)
        } else if y > hit.view.bottom() {
            (y - hit.view.bottom()).min(DRAG_STEP)
        } else {
            0.0
        };
        if shift != 0.0 {
            let next = (scroll + shift).clamp(0.0, hit.max_scroll());
            self.lsp.tips.scrolls[hit.card as usize] = (hit.stamp, next);
        }
        let Some(pos) = self.tip_pos(&hit, x, y) else {
            return true;
        };
        let (from, to) = self.tip_unit(&hit, pos, unit);
        let (anchor, head) = if from < start {
            (end, from)
        } else {
            (start, to)
        };
        if (anchor, head) != (select.anchor, select.head) || shift != 0.0 {
            self.lsp.tips.select = Some(Select {
                anchor,
                head,
                ..select
            });
            if let Some(drag) = &mut self.lsp.tips.drag {
                drag.moved |= (anchor, head) != (select.anchor, select.head);
            }
            self.request_redraw();
        }
        true
    }

    /// 松开鼠标：结束拖动选择；按下后没有拖动且按在链接上时打开该链接。返回是否正在拖动选择。
    pub(in crate::app) fn lsp_tip_mouse_up(&mut self) -> bool {
        let Some(drag) = self.lsp.tips.drag.take() else {
            return false;
        };
        if !drag.moved
            && let Some((url, source)) = drag.link
        {
            self.clear_lsp_tip_selection();
            self.dismiss_lsp_hover();
            self.open_link_from(&url, source);
        }
        true
    }

    /// 结束拖动选择，保留已选的文字。
    pub(in crate::app) fn end_lsp_tip_drag(&mut self) {
        self.lsp.tips.drag = None;
    }

    /// (`x`, `y`) 处是否有内容放不下、可以滚动的卡片。
    pub(in crate::app) fn lsp_tip_scrolls_at(&self, x: f32, y: f32) -> bool {
        (self.lsp_tip_at(x, y))
            .and_then(|i| self.hits.lsp_tips.get(i))
            .is_some_and(|hit| hit.max_scroll() > 0.0)
    }

    /// 鼠标在可以滚动的卡片上时按滚轮的位移 `delta` 滚动该卡片，返回是否已处理。
    ///
    /// 卡片的内容放得下时不处理，滚轮照常滚动下方的编辑区。
    pub(in crate::app) fn lsp_tip_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        let (x, y) = self.pointer.mouse;
        let Some(hit) = (self.lsp_tip_at(x, y)).and_then(|i| self.hits.lsp_tips.get(i).copied())
        else {
            return false;
        };
        if hit.max_scroll() <= 0.0 {
            return false;
        }
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, lines) => lines * WHEEL_STEP,
            MouseScrollDelta::PixelDelta(p) => {
                let scale = (self.frame.renderer.as_ref()).map_or(1.0, |renderer| renderer.scale());
                p.y as f32 / scale
            }
        };
        let next = (self.tip_scroll_of(&hit) - dy).clamp(0.0, hit.max_scroll());
        self.lsp.tips.scrolls[hit.card as usize] = (hit.stamp, next);
        self.request_redraw();
        true
    }

    /// 指针是否在语言提示卡片上，或卡片中有选区：这时按下修饰键不收起卡片，以便按组合键。
    pub(in crate::app) fn lsp_tip_held(&self) -> bool {
        let (x, y) = self.mouse();
        self.lsp_tip_selected() || self.lsp_tip_at(x, y).is_some()
    }

    /// 返回卡片中所选的源文字；没有选区时为 `None`。
    pub(crate) fn lsp_tip_text(&self) -> Option<String> {
        let select = self
            .lsp
            .tips
            .select
            .filter(|select| select.anchor != select.head)?;
        let hit = (self.hits.lsp_tips.iter())
            .find(|hit| hit.card == select.card && hit.stamp == select.stamp)?;
        let maps: Vec<Ref<'_, TextMap>> = (hit.sections.iter().flatten())
            .map(|section| self.tip_map(section.source))
            .collect();
        let maps: Vec<&TextMap> = maps.iter().map(|map| &**map).collect();
        let (from, to) = (
            select.anchor.min(select.head),
            select.anchor.max(select.head),
        );
        Some(selected_text(&maps, from, to))
    }

    /// 把卡片中所选的源文字写入剪贴板，返回是否有选区。
    pub(in crate::app) fn copy_lsp_tip(&mut self) -> bool {
        let Some(text) = self.lsp_tip_text() else {
            return false;
        };
        self.set_clipboard(text, false);
        true
    }

    /// 返回鼠标在卡片上时的指针样式：链接上为手形，文字上为文本光标，其余位置为箭头；不在
    /// 卡片上且没有拖动选择时为 `None`。
    pub(in crate::app) fn lsp_tip_cursor(
        &self,
        x: f32,
        y: f32,
    ) -> Option<winit::window::CursorIcon> {
        use winit::window::CursorIcon;
        if self.lsp.tips.drag.is_some() {
            return Some(CursorIcon::Text);
        }
        let hit = self.hits.lsp_tips.get(self.lsp_tip_at(x, y)?)?;
        if self.tip_link(hit, x, y).is_some() {
            return Some(CursorIcon::Pointer);
        }
        let on_text = hit.view.contains(x, y)
            && self
                .tip_section_at(hit, x, y)
                .is_some_and(|(_, at, lx, ly)| {
                    let map = self.tip_map(at.source);
                    map.rows.iter().any(|row| {
                        (row.top..row.top + row.height).contains(&ly)
                            && lx >= 0.0
                            && lx <= map.x_of(row, row.bytes.end)
                    })
                });
        Some(if on_text {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        })
    }
}
