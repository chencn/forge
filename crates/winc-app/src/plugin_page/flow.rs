//! 节点树的排版：一列中的节点自上而下排列，相邻的按钮排在同一排。横排的容器给按钮和链接
//! 自然宽度，其余子节点平分剩下的宽度，放不下时换行。标签组只排打开的子节点。

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use cpui_render::Font;

use super::code::{code_line, code_runs};
use super::rich::{TONE_PAD, lay_rich};
use super::*;
use crate::app::plugins::pages::{
    MAX_BOX, NodeKind, Nodes, PageNode, link_key, tab_title, tabs_key, title_mark,
};
use winc_theme::{DIALOG_BUTTON_PAD, DIALOG_BUTTON_W};

/// 同一排相邻两个按钮之间的间距（逻辑像素）。
const BUTTON_GAP: f32 = 8.0;
/// 进度条与上方说明之间的间距（逻辑像素）。
const PROGRESS_GAP: f32 = 6.0;
/// 横排容器中平分宽度的子节点最窄的宽度（逻辑像素）。
const MIN_FILL: f32 = 160.0;
/// 横排容器中子节点之间默认的间距（逻辑像素）。
const ROW_GAP: f32 = 8.0;
/// 标签条与打开的标签页之间的间距（逻辑像素）。
const TAB_GAP: f32 = 12.0;
/// 标签条上标题文字两侧的留白（逻辑像素）。
pub(crate) const TAB_PAD: f32 = 8.0;
/// 折叠面板中标题之间、标题与打开的内容之间的间距（逻辑像素）。
const HEAD_GAP: f32 = 4.0;

/// 节点在一列中与相邻节点的间距类别。
pub(super) fn gap_kind(node: &PageNode) -> Gap {
    match node.kind {
        NodeKind::Button { .. } => Gap::Button,
        NodeKind::Heading(_) => Gap::Heading,
        _ => Gap::Other,
    }
}

/// 一列中相邻两个节点之间的间距（逻辑像素）。
pub(super) fn between(prev: Gap, next: Gap) -> f32 {
    match (prev, next) {
        (Gap::Button, Gap::Button) => 8.0,
        (_, Gap::Heading) => 20.0,
        (Gap::Heading, _) => 8.0,
        _ => 12.0,
    }
}

/// 把顶层节点分成块：相邻的一串按钮是一块，其余每个节点一块。
pub(super) fn block_ranges(roots: &Nodes) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (at, node) in roots.iter().enumerate() {
        let button = gap_kind(node) == Gap::Button;
        match ranges.last_mut() {
            Some(last) if button && gap_kind(&roots[last.end - 1]) == Gap::Button => {
                last.end = at + 1;
            }
            _ => ranges.push(at..at + 1),
        }
    }
    ranges
}

/// 顶层节点 `roots[range]` 组成的块的缓存键：各节点的散列，以及其中显示出来的标签组的焦点键、
/// 打开的子节点和最近打开过的子节点。多行输入框另按实测高度核对。
pub(super) fn block_key(
    roots: &Nodes,
    range: Range<usize>,
    view: &PageView,
    images: &mut dyn FnMut(&MediaSource) -> u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut path = Vec::new();
    for at in range {
        roots[at].hash.hash(&mut hasher);
        path.push(at as u16);
        key_walk(&roots[at], &mut path, view, images, &mut hasher);
        path.pop();
    }
    hasher.finish()
}

/// 计入可见节点的开合状态和所用图片的版本。
fn key_walk(
    node: &PageNode,
    path: &mut Vec<u16>,
    view: &PageView,
    images: &mut dyn FnMut(&MediaSource) -> u64,
    hasher: &mut DefaultHasher,
) {
    match &node.kind {
        NodeKind::Media(media) => images(&media.source).hash(hasher),
        NodeKind::Anim(anim) => {
            images(&anim.frames[0].source).hash(hasher);
            tabs_key(node.id.as_ref(), path).hash(hasher);
        }
        NodeKind::Link { .. }
        | NodeKind::Rich(_)
        | NodeKind::Text(_)
        | NodeKind::Muted(_)
        | NodeKind::Code { .. } => {
            node.scope(path).hash(hasher);
        }
        NodeKind::Typeset(typeset) => {
            node.scope(path).hash(hasher);
            for image in typeset.images.iter() {
                images(&image.source).hash(hasher);
            }
            if typeset.toggles {
                let scope = node.scope(path);
                let sig = view
                    .toggled
                    .get(&scope)
                    .map(|ids| ids.iter().fold(0u64, |sig, id| sig ^ id));
                sig.hash(hasher);
            }
        }
        NodeKind::Tabs {
            accordion,
            subtle,
            selected,
            children,
            ..
        } => {
            let key = tabs_key(node.id.as_ref(), path);
            let open = view.open_child(&key, *accordion, *selected, children.len());
            key.hash(hasher);
            open.hash(hasher);
            view.last_open(&key).hash(hasher);
            if *accordion && *subtle {
                if let Some((at, t)) = view.disclosure_panel(&key, open) {
                    ((t * 1000.0).round() as u16).hash(hasher);
                    path.push(at as u16);
                    key_walk(&children[at], path, view, images, hasher);
                    path.pop();
                }
                return;
            }
            let Some(at) = open else {
                return;
            };
            path.push(at as u16);
            key_walk(&children[at], path, view, images, hasher);
            path.pop();
        }
        NodeKind::Tree(_) => item_tree::state_key(node, view).hash(hasher),
        NodeKind::Control(_, Widget::Select { compact: true, .. }) => {
            node.id
                .as_ref()
                .and_then(|id| view.picks.get(id))
                .hash(hasher);
        }
        NodeKind::Box {
            children,
            max_height,
            grow,
            float_above,
            backdrop,
            open,
            rail,
            ..
        } => {
            if let Some(backdrop) = backdrop {
                images(&backdrop.source).hash(hasher);
            }
            if (max_height.is_some() || *grow || *float_above) && node.id.is_none() {
                path.hash(hasher);
            }
            if *rail || !*open || node.id.is_some() {
                let t = view.fold_factor(node.id.as_ref(), *open);
                ((t * 1000.0).round() as u16).hash(hasher);
                if t <= 0.0 {
                    return;
                }
            }
            children.iter().enumerate().for_each(|(at, child)| {
                path.push(at as u16);
                key_walk(child, path, view, images, hasher);
                path.pop();
            });
        }
        _ => {}
    }
}

/// 排版时的状态。
pub(super) struct Flow<'a> {
    /// 量取文字和输入框。
    pub(super) m: &'a mut dyn PageMeasure,
    /// 页面的显示状态。
    pub(super) view: &'a PageView,
    /// 排版引擎的排版缓存。
    pub(super) memo: &'a mut Memo,
    /// 正文字号。
    pub(super) size: f32,
    /// 正文列的宽度。
    pub(super) width: f32,
    /// 已排的多行输入框。
    pub(super) fields: Vec<FieldSlot>,
    /// 顶层块内有标识的节点及其容器路径。
    pub(super) anchors: Vec<Position>,
    /// 当前行所属的节点序号。
    pub(super) anchor: Option<u16>,
    /// 各层容器的行号，行数受节点、标签标题和排版块总数限制。
    pub(super) route: [u16; MAX_DEPTH],
    pub(super) sections: HashMap<u64, typeset::Section>,
    pub(super) used: Vec<u64>,
    pub(super) progress: Progress,
    pub(super) widths: Vec<Option<f32>>,
    pub(super) width_at: usize,
    pub(super) remaining: usize,
    pub(super) pending: bool,
    /// 正在排的节点是否为页面顶层或纵向 grow 容器的直接子节点，只有这样的 grow 才生效。
    pub(super) grows: bool,
    /// 正在排的节点所在的纵排容器是否让子节点横向居中。
    pub(super) center: bool,
    /// 正在排的节点是横排中按自身内容定宽的一个时，该横排的宽度。
    pub(super) row: Option<f32>,
}

impl Flow<'_> {
    /// 排出顶层节点 `roots[range]` 组成的块。
    pub(super) fn block(&mut self, roots: &Nodes, range: Range<usize>) -> Laid {
        let mut rows = Vec::new();
        let mut path = Vec::new();
        self.grows = true;
        let h = self.column(
            roots,
            range,
            &mut path,
            (0.0, 0.0, self.width),
            None,
            &mut rows,
        );
        self.width_at = 0;
        Laid {
            widths: std::mem::take(&mut self.widths),
            fields: std::mem::take(&mut self.fields),
            anchors: std::mem::take(&mut self.anchors),
            sections: std::mem::take(&mut self.used),
            bounds: Laid::bounds(&rows),
            rows,
            h,
            images: self.m.take_images(),
        }
    }

    /// 文字块 `lines` 占的宽度：居中的容器中为最宽一行的宽度，其余为列宽 `width`。
    fn block_width(&mut self, lines: &Lines, font: Font, width: f32) -> f32 {
        if !self.center {
            return width;
        }
        let widest =
            (lines.iter()).fold(0.0f32, |most, (_, line)| most.max(self.m.text(font, line)));
        widest.ceil().clamp(1.0, width)
    }

    /// 返回文字为 `text` 的按钮在宽度 `width` 中的宽度。
    fn button_width(&mut self, kind: &NodeKind, width: f32) -> f32 {
        let NodeKind::Button {
            text,
            compact,
            primary,
            subtle,
            chip,
            dismiss,
            icon,
            ..
        } = kind
        else {
            return width;
        };
        if *chip {
            let small = (self.size - 1.0).max(10.0);
            let pad_l = if icon.is_some() { 24.0 } else { 8.0 };
            let pad_r = if *dismiss { 22.0 } else { 8.0 };
            let w = self.m.text(Font::ui(small), text) + pad_l + pad_r + 4.0;
            return w.min(200.0).min(width).ceil().max(24.0);
        }
        if *compact {
            return BUTTON_H.min(width);
        }
        let extra = if icon.is_some() { 22.0 } else { 0.0 };
        if *subtle && !*primary {
            let w = self.m.text(Font::ui(self.size), text) + extra + 16.0;
            return w.min(width).ceil();
        }
        let w = (self.m.text(Font::ui(self.size), text) + extra + 2.0 * DIALOG_BUTTON_PAD)
            .max(DIALOG_BUTTON_W);
        w.min(width).ceil()
    }

    /// 把 `nodes[range]` 竖排在左边为 `x`、宽 `width` 的一列中，从 `y` 起，返回总高度。`path`
    /// 为 `nodes` 所在的位置。`gap` 给出时节点之间都用这个间距，否则按种类而定。
    fn column(
        &mut self,
        nodes: &Nodes,
        range: Range<usize>,
        path: &mut Vec<u16>,
        (x, y, width): (f32, f32, f32),
        gap: Option<f32>,
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        let mut bottom = y;
        let mut prev: Option<Gap> = None;
        // 上一个节点是按钮时它的右边和上沿，下一个按钮放得下时接在它右边。
        let mut line: Option<(f32, f32)> = None;
        for at in range {
            if self.pending {
                break;
            }
            let node = &nodes[at];
            path.push(at as u16);
            if let (NodeKind::Button { .. }, Some((right, top))) = (&node.kind, line) {
                let w = if let Some(w) = self.progress.button() {
                    w
                } else if self.remaining == 0 {
                    self.pending = true;
                    path.pop();
                    break;
                } else {
                    self.button_width(&node.kind, width)
                };
                if right + BUTTON_GAP + w <= x + width {
                    let left = right + BUTTON_GAP;
                    self.node(node, path, (left, top, w), rows);
                    line = Some((left + w, top));
                    path.pop();
                    continue;
                }
            }
            let kind = gap_kind(node);
            let top = match prev {
                Some(prev) => bottom + gap.unwrap_or_else(|| between(prev, kind)),
                None => bottom,
            };
            let growing = matches!(node.kind, NodeKind::Box { grow: true, .. }) && self.grows;
            let h = self.node(node, path, (x, top, width), rows);
            if h > 0.0 || growing {
                line = match (kind, rows.last()) {
                    (Gap::Button, Some(row)) => Some((row.x + row.w, top)),
                    _ => None,
                };
                bottom = top + h;
                prev = Some(kind);
            }
            path.pop();
        }
        bottom - y
    }

    /// 把 `nodes` 横排在左边为 `x`、宽 `width` 的范围中，从 `y` 起，节点之间相距 `gap`，返回
    /// 总高度。放不下时换行，每一排的高度为其中最高的节点。
    fn row(
        &mut self,
        nodes: &Nodes,
        path: &mut Vec<u16>,
        (x, y, width): (f32, f32, f32),
        gap: f32,
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        let least = MIN_FILL.min(width);
        // 横排宽度按块内遍历次序保存，嵌套横排使用后续区间。
        let base = self.width_at;
        let end = base + nodes.len();
        while self.widths.len() < end {
            if self.remaining == 0 {
                self.pending = true;
                return 0.0;
            }
            self.remaining -= 1;
            let node = &nodes[self.widths.len() - base];
            let fixed = match &node.kind {
                NodeKind::Button { .. } => Some(self.button_width(&node.kind, width)),
                NodeKind::Control(caption, widget) => {
                    let id = node.id.as_deref().unwrap_or_default();
                    Some(self.control_size(id, caption, widget, width).0)
                }
                NodeKind::Input {
                    caption,
                    language: None,
                    ..
                } => Some((200.0 + self.label_width(caption, width)).min(width)),
                NodeKind::Media(media) => Some(self.media_box(media, None, width).0),
                NodeKind::Anim(anim) => Some(self.animation_box(anim, width).0),
                NodeKind::Progress { spinner: true, .. } => Some(16.0),
                NodeKind::Link { text, .. } => Some(
                    self.m
                        .text(Font::ui(self.size), text)
                        .ceil()
                        .clamp(1.0, width),
                ),
                _ => None,
            };
            self.widths.push(fixed);
        }
        self.width_at = end;
        let fixed = &self.widths[base..end];
        let mut lines: Vec<Range<usize>> = Vec::new();
        let (mut start, mut used) = (0, 0.0);
        for (at, w) in fixed.iter().enumerate() {
            let need = w.unwrap_or(least);
            if at > start && used + gap + need > width {
                lines.push(start..at);
                (start, used) = (at, need);
            } else {
                used += if at > start { gap + need } else { need };
            }
        }
        if start < nodes.len() {
            lines.push(start..nodes.len());
        }
        let mut top = y;
        for (n, line) in lines.into_iter().enumerate() {
            if self.pending {
                break;
            }
            if n > 0 {
                top += gap;
            }
            let widths = &self.widths[base + line.start..base + line.end];
            let taken: f32 = widths.iter().flatten().sum();
            let fills = widths.iter().filter(|w| w.is_none()).count();
            let gaps = gap * (line.len() - 1) as f32;
            let fill = match fills {
                0 => 0.0,
                fills => ((width - taken - gaps) / fills as f32).floor().max(least),
            };
            let (mut left, mut tallest) = (x, 0.0f32);
            let mut placed: Vec<(usize, usize, usize, usize, f32)> = Vec::with_capacity(line.len());
            for at in line {
                if self.pending {
                    break;
                }
                let w = self.widths[base + at]
                    .unwrap_or(fill)
                    .min(x + width - left)
                    .max(1.0);
                let r_start = rows.len();
                let a_start = self.anchors.len();
                path.push(at as u16);
                self.row = self.widths[base + at].map(|_| width);
                let h = self.node(&nodes[at], path, (left, top, w), rows);
                self.row = None;
                path.pop();
                placed.push((r_start, rows.len(), a_start, self.anchors.len(), h));
                tallest = tallest.max(h);
                left += w + gap;
            }
            if !self.pending && tallest > 0.0 {
                // 单行横排（图标、文字、按钮、下拉等）按整行高度垂直居中；
                // 多行横排（折行文本旁配图标）将矮元素与首行文字中心对齐。
                let align_h = if tallest <= BUTTON_H + 4.0 {
                    tallest
                } else {
                    text_line(self.size).max(20.0)
                };
                for (r_start, r_end, a_start, a_end, h) in placed {
                    if h > 0.0 && h < align_h {
                        let dy = ((align_h - h) / 2.0).round();
                        if dy > 0.0 {
                            for row in &mut rows[r_start..r_end] {
                                row.y += dy;
                            }
                            for pos in &mut self.anchors[a_start..a_end] {
                                if pos.route == self.route {
                                    pos.y += dy;
                                }
                            }
                        }
                    }
                }
            }
            top += tallest;
        }
        top - y
    }

    /// 把位置 `path` 上的节点 `node` 排在左边为 `x`、宽 `width` 的范围中，从 `y` 起，返回高度。
    fn node(
        &mut self,
        node: &PageNode,
        path: &mut Vec<u16>,
        pos: (f32, f32, f32),
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        if self.pending {
            return 0.0;
        }
        let start = rows.len();
        let parent = self.anchor;
        if let Some(id) = &node.id {
            self.anchor = Some(self.anchors.len() as u16);
            self.anchors.push(Position {
                id: id.clone(),
                row: start as u16,
                y: pos.1,
                h: 0.0,
                route: self.route,
            });
            if node.kind.activatable() {
                rows.push(PageRow {
                    anchor: self.anchor,
                    target: None,
                    x: pos.0,
                    y: pos.1,
                    w: pos.2,
                    h: 0.0,
                    kind: RowKind::Activation(id.clone()),
                });
            }
        }
        let content = rows.len();
        let h = self.place(node, path, pos, rows);
        if content != start {
            rows[start].h = h;
        }
        if let Some(index) = self.anchor.filter(|_| node.id.is_some()) {
            self.anchors[usize::from(index)].h = h;
        }
        self.anchor = parent;
        if rows.get(content).is_some_and(|r| r.target.is_none())
            && let Some(target) = TextTarget::new(node, path)
        {
            for row in &mut rows[content..] {
                row.target = Some(target.clone());
            }
        }
        h
    }

    fn place(
        &mut self,
        node: &PageNode,
        path: &mut Vec<u16>,
        (x, y, width): (f32, f32, f32),
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        if self.pending {
            return 0.0;
        }
        if !node.kind.is_container() && !matches!(node.kind, NodeKind::Typeset(_)) {
            if let Some(mut row) = self.progress.next() {
                if let RowKind::Input { id, label, .. } = &row.kind
                    && matches!(
                        node.kind,
                        NodeKind::Input {
                            multiline: true,
                            ..
                        }
                    )
                {
                    let width = (width - *label).max(1.0);
                    row.h = self.m.field(id, width);
                    self.fields.push(FieldSlot {
                        id: id.clone(),
                        width,
                        h: row.h,
                    });
                }
                row.x = x;
                row.y = y;
                row.anchor = self.anchor;
                let h = row.h;
                rows.push(row);
                return h;
            }
            if self.remaining == 0 {
                self.pending = true;
                return 0.0;
            }
            let cost = match &node.kind {
                NodeKind::Text(_)
                | NodeKind::Heading(_)
                | NodeKind::Muted(_)
                | NodeKind::Link { .. }
                | NodeKind::List { .. }
                | NodeKind::Progress { .. } => 0,
                NodeKind::Rich(_) => 0,
                NodeKind::Code { text, .. } => text.len().div_ceil(256).max(1),
                _ => 1,
            };
            if cost > self.remaining {
                self.pending = true;
                return 0.0;
            }
            self.remaining -= cost;
        }
        let size = self.size;
        let body = Font::ui(size);
        let heading = Font::ui(heading_size(size)).bold();
        let text_h = text_line(size);
        let (kind, h, w) = match &node.kind {
            NodeKind::DocumentView(spec) => {
                let Some(id) = &node.id else { return 0.0 };
                (
                    RowKind::DocumentView(id.clone(), spec.clone()),
                    f32::from(spec.height.unwrap_or(1)),
                    width,
                )
            }
            NodeKind::Canvas(spec) => {
                let Some(id) = &node.id else { return 0.0 };
                (
                    RowKind::Canvas(id.clone(), spec.clone()),
                    f32::from(spec.height.unwrap_or(1)),
                    width,
                )
            }
            NodeKind::Heading(text) => {
                let Some(lines) = self.lines(node, text, width, heading) else {
                    return 0.0;
                };
                let h = lines.len() as f32 * heading_line(size);
                let width = self.block_width(&lines, heading, width);
                (RowKind::Heading(lines), h, width)
            }
            NodeKind::Text(text) | NodeKind::Muted(text) => {
                let Some(lines) = self.lines(node, text, width, body) else {
                    return 0.0;
                };
                let h = lines.len() as f32 * text_h;
                let width = self.block_width(&lines, body, width);
                let kind = if matches!(node.kind, NodeKind::Muted(_)) {
                    RowKind::Muted(lines)
                } else {
                    RowKind::Text(lines)
                };
                (kind, h, width)
            }
            NodeKind::Rich(_) => {
                let Some(lines) = lay_rich(
                    &mut self.progress.rich,
                    &mut self.remaining,
                    node,
                    node.scope(path),
                    width,
                    size,
                    &mut |font, text| self.m.text(font, text),
                ) else {
                    self.pending = true;
                    return 0.0;
                };
                let h = lines.height(size);
                // 居中时段落按最宽一行的宽度排放，带色调的段落再加上两侧的内边距。
                let width = if self.center {
                    let pad = if lines.tone.is_some() { TONE_PAD } else { 0.0 };
                    (lines.widest() + 2.0 * pad).ceil().clamp(1.0, width)
                } else {
                    width
                };
                (RowKind::Rich(lines), h, width)
            }
            NodeKind::Code {
                text,
                language,
                action,
            } => {
                let reserve = if action.is_some() { 30.0 } else { 0.0 };
                let room = (width - 2.0 * CODE_PAD_X - reserve).max(size);
                let runs = code_runs(text, language, room, size, |font, text| {
                    self.m.text(font, text)
                });
                let h = 2.0 * CODE_PAD_Y + runs.len() as f32 * code_line(size);
                (RowKind::Code(runs, action.clone()), h, width)
            }
            NodeKind::Link { text, url } => {
                let target = match (url, &node.id) {
                    (Some(url), _) => LinkTarget::Url(Arc::from(url.as_str())),
                    (_, Some(id)) => LinkTarget::Click(id.clone()),
                    _ => return 0.0,
                };
                let Some(lines) = self.lines(node, text, width, body) else {
                    return 0.0;
                };
                let h = lines.len() as f32 * text_h;
                let widest = lines
                    .iter()
                    .fold(0.0f32, |most, (_, line)| most.max(self.m.text(body, line)));
                let key: Arc<str> = match &target {
                    LinkTarget::Url(_) => Arc::from(link_key(node.scope(path), 0)),
                    LinkTarget::Click(id) => id.clone(),
                };
                let kind = RowKind::Link { lines, key, target };
                (kind, h, widest.ceil().min(width))
            }
            NodeKind::List { items, ordered } => {
                let Some(row) = self.list(node, items, *ordered, width) else {
                    return 0.0;
                };
                row
            }
            NodeKind::Progress {
                permille,
                text,
                tone,
                spinner,
                bleed,
            } => {
                if *spinner {
                    let Some(caption) = self.lines(node, "", width, body) else {
                        return 0.0;
                    };
                    let kind = RowKind::Progress {
                        permille: None,
                        caption,
                        tone: *tone,
                        spinner: true,
                        bleed: false,
                    };
                    (kind, text_h.max(20.0), 16.0)
                } else {
                    let Some(caption) = self.lines(node, text, width, body) else {
                        return 0.0;
                    };
                    let bar_h = match (permille.is_none(), caption.is_empty()) {
                        (true, true) => 1.0,
                        _ => PROGRESS_H,
                    };
                    let above = match caption.is_empty() {
                        true => 0.0,
                        false => caption.len() as f32 * text_h + PROGRESS_GAP,
                    };
                    let kind = RowKind::Progress {
                        permille: *permille,
                        caption,
                        tone: *tone,
                        spinner: false,
                        bleed: *bleed,
                    };
                    (kind, above + bar_h, width)
                }
            }
            NodeKind::Button {
                text,
                primary,
                subtle,
                chip,
                dismiss,
                disabled,
                tooltip,
                icon,
                compact,
            } => {
                let w = self.button_width(&node.kind, width);
                let Some(id) = &node.id else { return 0.0 };
                let kind = RowKind::Button {
                    id: id.clone(),
                    text: text.clone(),
                    primary: *primary,
                    subtle: *subtle,
                    chip: *chip,
                    dismiss: *dismiss,
                    disabled: *disabled,
                    icon: icon.clone(),
                    compact: *compact,
                    tip: tooltip
                        .as_deref()
                        .or_else(|| compact.then_some(text.as_str()))
                        .map(Arc::from),
                };
                (kind, if *chip { CHIP_H } else { BUTTON_H }, w)
            }
            NodeKind::Control(caption, widget) => {
                let Some(id) = &node.id else { return 0.0 };
                let (w, h, columns) = self.control_size(id, caption, widget, width);
                let kind = RowKind::Control {
                    id: id.clone(),
                    caption: caption.clone(),
                    label: self.label_width(caption, width),
                    widget: widget.clone(),
                    columns,
                };
                (kind, h, w)
            }
            NodeKind::Input {
                caption,
                placeholder,
                multiline,
                images,
                ..
            } => {
                let Some(id) = &node.id else { return 0.0 };
                let label = self.label_width(caption, width);
                let h = match multiline {
                    true => {
                        let width = (width - label).max(1.0);
                        let h = self.m.field(id, width);
                        self.fields.push(FieldSlot {
                            id: id.clone(),
                            width,
                            h,
                        });
                        h
                    }
                    false => BUTTON_H,
                };
                let kind = RowKind::Input {
                    caption: caption.clone(),
                    label,
                    id: id.clone(),
                    placeholder: placeholder.clone(),
                    images: *images,
                };
                (kind, h, width)
            }
            NodeKind::Tree(tree) => {
                let Some(id) = &node.id else { return 0.0 };
                let full = x == 0.0 && width == self.width;
                let rows = TreeRows::new(tree, self.view.trees.get(id), full);
                let h = rows.height();
                (RowKind::Tree(id.clone(), rows), h, width)
            }
            NodeKind::Separator { bleed } => (RowKind::Separator { bleed: *bleed }, 1.0, width),
            NodeKind::Media(media) => {
                let (w, h, scale) = self.media_box(media, None, width);
                (RowKind::Media(media.clone(), scale), h, w)
            }
            NodeKind::Anim(anim) => {
                let (w, h, image_w, scale) = self.animation_box(anim, width);
                let key = Arc::from(&*tabs_key(node.id.as_ref(), path));
                (RowKind::Anim(key, anim.clone(), image_w, scale), h, w)
            }
            NodeKind::Typeset(typeset) => {
                return self.typeset(node.scope(path), typeset, (x, y, width), rows);
            }
            NodeKind::Box {
                row,
                gap,
                children,
                card,
                surface,
                rail,
                flush,
                float_above,
                open,
                max_height,
                anchor_end,
                grow,
                center,
                hover_reveal,
                backdrop,
                click,
                selected,
                drop,
                ..
            } => {
                let reveal = self.view.fold_factor(node.id.as_ref(), *open);
                if reveal <= 0.0 {
                    return 0.0;
                }
                let gap = gap.map(f32::from);
                let grows = *grow && self.grows && !*row && !*float_above;
                let outer = std::mem::replace(&mut self.grows, grows);
                // 不单独成行的纵排容器沿用外层的居中，其余容器只看自己的设置。
                let inherits = card.is_none()
                    && !*surface
                    && !*rail
                    && !*flush
                    && !*float_above
                    && reveal >= 1.0
                    && max_height.is_none()
                    && !grows;
                let click = node.id.clone().filter(|_| *click);
                let drop = node.id.clone().filter(|_| *drop);
                let plain =
                    inherits && click.is_none() && drop.is_none() && !*selected && !*hover_reveal;
                let centers = !*row && (*center || inherits && self.center);
                let outer_center = std::mem::replace(&mut self.center, centers);
                let mut layout = |flow: &mut Self, pos, out: &mut Vec<PageRow>| match row {
                    true => flow.row(children, path, pos, gap.unwrap_or(ROW_GAP), out),
                    false => flow.column(children, 0..children.len(), path, pos, gap, out),
                };
                if plain && backdrop.is_none() {
                    let first = rows.len();
                    let h = layout(self, (x, y, width), rows);
                    (self.grows, self.center) = (outer, outer_center);
                    if centers {
                        center::rows(&mut rows[first..], (x, width));
                    }
                    return h;
                }
                let scrolls = max_height.is_some() || grows || *float_above;
                let limit = match grows {
                    true => f32::INFINITY,
                    false => max_height.map_or(f32::INFINITY, |h| h as f32),
                };
                // 卡片、表面与悬浮弹层上下留 8px、左右留 10px；引导轨上下 2px、左缩进 30px；
                // 紧凑交互行（flush / 可点击 / 选中）上下 4px、左右 8px，确保悬停胶囊四周呼吸感均匀不贴边。
                let pad = if *float_above || card.is_some() || *surface {
                    8.0_f32.min((limit - 1.0) / 2.0)
                } else if *rail {
                    2.0_f32.min((limit - 1.0) / 2.0)
                } else if *flush || click.is_some() || *selected {
                    4.0_f32.min((limit - 1.0) / 2.0)
                } else {
                    0.0
                };
                let (left_inset, right_inset) = if *rail {
                    (RAIL_PAD.min((width - 1.0).max(0.0)), 0.0)
                } else if *float_above || card.is_some() || *surface {
                    let inset = 10.0_f32.min((width - 1.0) / 2.0);
                    (inset, inset)
                } else if *flush || click.is_some() || *selected {
                    let inset = 8.0_f32.min((width - 1.0) / 2.0);
                    (inset, inset)
                } else {
                    (0.0, 0.0)
                };
                // 滚动条叠在内容的右缘，不占用内容的宽度，各列的左右边缘因此一致。
                let inner = (width - left_inset - right_inset).max(1.0);
                let mut nested = Vec::new();
                let level = self.route.iter().position(|&at| at == 0);
                if let Some(level) = level {
                    self.route[level] = rows.len() as u16 + 1;
                }
                let anchor = self.anchor.take();
                let h = layout(self, (x + left_inset, 0.0, inner), &mut nested);
                self.anchor = anchor;
                (self.grows, self.center) = (outer, outer_center);
                if centers {
                    center::rows(&mut nested, (x + left_inset, inner));
                }
                if let Some(level) = level {
                    self.route[level] = 0;
                }
                let full = pad == 0.0
                    && !*rail
                    && nested.iter().any(|row| {
                        matches!(
                            &row.kind,
                            RowKind::Tree(_, TreeRows { full: true, .. })
                                | RowKind::Container { full: true, .. }
                        )
                    });
                let content = Laid {
                    widths: Vec::new(),
                    anchors: Vec::new(),
                    bounds: Laid::bounds(&nested),
                    rows: nested,
                    h,
                    fields: Vec::new(),
                    sections: Vec::new(),
                    images: HashMap::new(),
                };
                let key = scrolls.then(|| Arc::from(&*tabs_key(node.id.as_ref(), path)));
                let backdrop = backdrop.as_ref().map(|media| {
                    let (w, h, _) = self.media_box(media, None, f32::from(MAX_BOX));
                    (media.source.clone(), (w, h))
                });
                // grow 容器的高度在整页排好后由 `grow` 模块确定，排版时先按零高度占位。
                let natural = (h + 2.0 * pad).min(limit);
                let height = if grows {
                    0.0
                } else if reveal < 1.0 {
                    (natural * reveal).round().max(1.0)
                } else {
                    natural
                };
                let container = RowKind::Container {
                    end: *anchor_end && scrolls,
                    grow: grows,
                    middle: (grows && *center).then_some(0.0),
                    key,
                    click,
                    drop,
                    selected: *selected,
                    hover_reveal: *hover_reveal,
                    card: *card,
                    surface: *surface,
                    rail: *rail,
                    float_above: *float_above,
                    reveal,
                    pad,
                    backdrop,
                    full,
                    content: Arc::new(content),
                };
                if *float_above {
                    rows.push(PageRow {
                        anchor: self.anchor,
                        x,
                        y,
                        h: natural,
                        w: width,
                        kind: container,
                        target: None,
                    });
                    return 0.0;
                }
                (container, height, width)
            }
            NodeKind::Tabs { .. } => {
                let outer = std::mem::replace(&mut self.grows, false);
                let centered = std::mem::replace(&mut self.center, false);
                let h = self.tabs(node, path, (x, y, width), rows);
                (self.grows, self.center) = (outer, centered);
                return h;
            }
        };
        rows.push(PageRow {
            anchor: self.anchor,
            x,
            y,
            h,
            w,
            kind,
            target: None,
        });
        h
    }

    /// 排出位置 `path` 上的标签组 `node`：标签条或折叠面板的各标题，以及打开的子节点。
    fn tabs(
        &mut self,
        node: &PageNode,
        path: &mut Vec<u16>,
        (x, y, width): (f32, f32, f32),
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        let NodeKind::Tabs {
            accordion,
            subtle,
            bleed,
            loading,
            closable,
            titles,
            selected,
            children,
        } = &node.kind
        else {
            return 0.0;
        };
        let count = children.len();
        if count == 0 {
            return 0.0;
        }
        let key: Arc<str> = Arc::from(&*tabs_key(node.id.as_ref(), path));
        let open = self.view.open_child(&key, *accordion, *selected, count);
        let title = |at: usize| tab_title(titles, at).into_owned();
        let mut top = y;
        if *accordion {
            let head_h = if *subtle { DISCLOSURE_H } else { TAB_H };
            let cursor = open
                .unwrap_or_else(|| self.view.last_open(&key))
                .min(count - 1);
            let animated = (*subtle)
                .then(|| self.view.disclosure_panel(&key, open))
                .flatten();
            for (at, child) in children.iter().enumerate() {
                if at > 0 {
                    top += HEAD_GAP;
                }
                let title = title(at);
                let kind = RowKind::AccordionHead {
                    key: Arc::clone(&key),
                    index: at as u16,
                    mark: title_mark(&key, count, &title),
                    subtle: *subtle,
                    title,
                    open: open == Some(at),
                    cursor: cursor == at,
                };
                rows.push(PageRow {
                    anchor: self.anchor,
                    target: None,
                    x,
                    y: top,
                    h: head_h,
                    w: width,
                    kind,
                });
                top += head_h;
                if *subtle {
                    if let Some((shown, reveal)) = animated
                        && shown == at
                    {
                        let left_inset = RAIL_PAD.min((width - 1.0).max(0.0));
                        let inner = (width - left_inset).max(1.0);
                        let pad = 2.0;
                        let mut nested = Vec::new();
                        let level = self.route.iter().position(|&slot| slot == 0);
                        if let Some(level) = level {
                            self.route[level] = rows.len() as u16 + 1;
                        }
                        path.push(at as u16);
                        let anchor = self.anchor.take();
                        let h = self.node(child, path, (x + left_inset, 0.0, inner), &mut nested);
                        self.anchor = anchor;
                        path.pop();
                        if let Some(level) = level {
                            self.route[level] = 0;
                        }
                        if !nested.is_empty() {
                            top += (HEAD_GAP * reveal).round();
                            let content = Laid {
                                widths: Vec::new(),
                                anchors: Vec::new(),
                                bounds: Laid::bounds(&nested),
                                rows: nested,
                                h,
                                fields: Vec::new(),
                                sections: Vec::new(),
                                images: HashMap::new(),
                            };
                            let natural = h + 2.0 * pad;
                            let height = if reveal < 1.0 {
                                (natural * reveal).round().max(1.0)
                            } else {
                                natural
                            };
                            rows.push(PageRow {
                                anchor: self.anchor,
                                target: None,
                                x,
                                y: top,
                                h: height,
                                w: width,
                                kind: RowKind::Container {
                                    end: false,
                                    grow: false,
                                    middle: None,
                                    key: None,
                                    click: None,
                                    drop: None,
                                    selected: false,
                                    hover_reveal: false,
                                    card: None,
                                    surface: false,
                                    rail: true,
                                    float_above: false,
                                    reveal,
                                    pad,
                                    backdrop: None,
                                    full: false,
                                    content: Arc::new(content),
                                },
                            });
                            top += height;
                        }
                    }
                } else if open == Some(at) {
                    top += HEAD_GAP;
                    path.push(at as u16);
                    top += self.node(child, path, (x, top, width), rows);
                    path.pop();
                }
            }
            return top - y;
        }
        let font = Font::ui(self.size);
        let (mut left, mut line) = (0.0, 0.0);
        let mut list = Vec::with_capacity(count);
        for at in 0..count {
            let text = title(at);
            let extra = if *closable {
                TAB_PAD + 24.0
            } else {
                2.0 * TAB_PAD
            };
            let w = (self.m.text(font, &text) + extra).ceil().min(width);
            if left > 0.0 && left + w > width {
                (left, line) = (0.0, line + TAB_H);
            }
            list.push(TabTitle {
                mark: title_mark(&key, count, &text),
                text,
                x: left,
                y: line,
                w,
            });
            left += w;
        }
        let kind = RowKind::TabStrip {
            key,
            titles: list,
            open: open.map(|at| at as u16),
            bleed: *bleed,
            loading: *loading,
            closable: *closable,
        };
        let h = line + TAB_H;
        rows.push(PageRow {
            anchor: self.anchor,
            target: None,
            x,
            y,
            h,
            w: width,
            kind,
        });
        top += h;
        if let Some(at) = open {
            top += TAB_GAP;
            path.push(at as u16);
            top += self.node(&children[at], path, (x, top, width), rows);
            path.pop();
        }
        top - y
    }
}
