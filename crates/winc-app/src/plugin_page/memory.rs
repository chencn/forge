//! 按实际容量计量输入坐标。页面只在重新排版时统计行和索引。

use super::*;

const LAYOUT_BYTES: usize = 128 << 20;
const FIELD_BYTES: usize = 32 << 20;

fn bytes<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}

impl FieldPaint {
    /// 折行尚未覆盖的文字不能用于光标定位。
    pub(crate) fn wrapping(&self) -> bool {
        self.lines
            .as_ref()
            .is_some_and(|lines| lines.wrap.end < lines.wrap.display.len())
    }

    /// 统计坐标、折行和着色缓存的实际容量。
    pub(crate) fn bytes(&self) -> usize {
        let Some(view) = &self.geometry else { return 0 };
        size_of_val(&**view)
            + 64
            + bytes(&view.stops)
            + bytes(&view.rows)
            + bytes(&view.ends)
            + view.measured.as_ref().map_or(0, |(s, _)| s.capacity())
            + self.tokens.as_ref().map_or(0, |tokens| {
                tokens.text.capacity()
                    + bytes(&tokens.interim)
                    + tokens.result.get().map_or(0, bytes)
            })
            + self.lines.as_ref().map_or(0, |l| {
                size_of::<FieldLines>()
                    + l.wrap.display.capacity()
                    + l.widths.capacity() * size_of::<f32>()
                    + l.tail
                        .as_ref()
                        .map_or(0, |tail| size_of_val(&**tail) + tail.starts.bytes())
                    + l.wrap.row_starts.bytes()
                    + l.preedit.as_ref().map_or(0, |(_, _, s)| s.capacity())
            })
    }

    fn release(&mut self) {
        if self.lines.as_ref().is_some_and(|l| l.preedit.is_some()) {
            self.measured = None;
        }
        self.geometry = None;
        self.lines = None;
        self.tokens = None;
    }
}

impl Laid {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + bytes(&self.rows)
            + bytes(&self.bounds)
            + bytes(&self.widths)
            + bytes(&self.fields)
            + bytes(&self.anchors)
            + bytes(&self.sections)
            + self.images.capacity() * 128
            + self.rows.iter().map(PageRow::extra_bytes).sum::<usize>()
    }
}

impl PageRow {
    pub(super) fn extra_bytes(&self) -> usize {
        128 + match &self.kind {
            RowKind::Text(lines)
            | RowKind::Muted(lines)
            | RowKind::Heading(lines)
            | RowKind::Link { lines, .. }
            | RowKind::Progress { caption: lines, .. } => lines.bytes(),
            RowKind::Container { content, .. } => content.bytes(),
            RowKind::Rich(r) => r.bytes(),
            RowKind::Code(lines, action) => {
                lines.bytes()
                    + action
                        .as_ref()
                        .map_or(0, crate::app::plugins::pages::CodeAction::bytes)
            }
            RowKind::List { items, .. } => {
                bytes(items) + items.iter().map(|i| i.lines.bytes() + 32).sum::<usize>()
            }
            RowKind::Typeset(t) => {
                let block = &t.laid;
                block.text.len() * 8
                    + bytes(&block.items)
                    + block.items.capacity() * 96
                    + size_of_val(block.memo.as_ref())
                    + t.links.len() * 96
            }
            RowKind::TabStrip { titles, .. } => bytes(titles),
            RowKind::Tree(_, rows) => rows.bytes(),
            _ => 0,
        }
    }
}

impl PageLayout {
    fn frozen_bytes(&self) -> usize {
        self.frozen.as_ref().map_or(0, |(blocks, _)| {
            bytes(blocks) + blocks.iter().map(|b| b.laid.bytes()).sum::<usize>()
        })
    }

    pub(super) fn clear_frozen(&mut self) -> usize {
        let fb = self.frozen_bytes();
        self.frozen = None;
        self.storage = self.storage.saturating_sub(fb);
        fb
    }

    pub(super) fn account(&mut self, tree: &PageTree) {
        // 节点文字、图片附属数据和可变标签按整页上界预留。
        self.storage = size_of::<Self>()
            + bytes(&self.blocks)
            + self.frozen_bytes()
            + tree.layout_bytes()
            + self.progress.bytes()
            + self.blocks.len() * 256
            + if self.memo.0.is_empty() { 0 } else { 16 << 20 };
        self.geometry_bytes = Arc::new(self.blocks.iter().map(|b| b.laid.bytes()).sum());
    }

    pub(super) fn finish_fields(&mut self) {
        self.details = 0;
        self.resident.retain(|id| {
            let Some(cache) = self.wraps.get_mut(&**id) else {
                return false;
            };
            if !std::mem::take(&mut cache.used) {
                cache.release();
                return false;
            }
            self.details += cache.bytes();
            true
        });
    }

    /// 着色结果由后台任务写入，缓存在两帧之间仍会变大，因此每次按当前容量重新结算。
    /// 返回后 `details` 不超过 `available`。
    fn trim_fields(&mut self, available: usize) {
        if let Some(id) = &self.typing
            && let Some(index) = self.resident.iter().position(|v| v == id)
        {
            self.resident.swap(0, index);
        }
        self.details = 0;
        self.resident.retain(|id| {
            let Some(field) = self.wraps.get_mut(&**id) else {
                return false;
            };
            let bytes = field.bytes();
            if bytes <= available - self.details {
                self.details += bytes;
                return true;
            }
            if field.lines.as_ref().is_some_and(|l| l.preedit.is_some()) {
                self.key.revision = 0;
            }
            field.release();
            false
        });
    }
}

impl PageLayouts {
    /// 在量取坐标之前按窗口结算已有缓存，优先保证正在编辑和定位的输入框。
    pub(crate) fn field_room(
        &mut self,
        current: Option<&mut PageLayout>,
        priority: bool,
    ) -> (usize, usize) {
        let reserve = if priority { 12 << 20 } else { 0 };
        let mut room = FIELD_BYTES - reserve;
        if let Some(layout) = current {
            layout.trim_fields(room);
            room -= layout.details;
        }
        for layout in self.entries.iter_mut().rev() {
            layout.trim_fields(room);
            room -= layout.details;
        }
        (room + reserve, reserve)
    }

    /// 同文档、尺寸和显示状态的只读块共用几何，滚动位置仍由各窗格持有。
    pub(crate) fn share_geometry(&self, layout: &mut PageLayout) {
        if layout.pending || !layout.sections.is_empty() {
            return;
        }
        if let Some(other) = self.entries.iter().find(|other| {
            other.doc == layout.doc
                && !other.pending
                && other.key == layout.key
                && other.blocks.len() == layout.blocks.len()
                && other
                    .blocks
                    .iter()
                    .zip(&layout.blocks)
                    .all(|(a, b)| a.hash == b.hash && b.laid.fields.is_empty())
        }) {
            layout.blocks.clone_from(&other.blocks);
            layout.cache.clone_from(&other.cache);
            layout.geometry_bytes = other.geometry_bytes.clone();
        }
    }

    pub(super) fn evict(&mut self) -> bool {
        let mut redraw = false;
        self.charged.clear();
        let (mut space, mut fields) = (LAYOUT_BYTES, FIELD_BYTES);
        let mut working = LAYOUT_BYTES;
        // 刚绘制的窗格位于末尾，优先保留较新的布局。
        for layout in self.entries.iter_mut().rev() {
            let mut base = layout.storage
                + bytes(&layout.shown)
                + layout.wraps.capacity() * (size_of::<FieldPaint>() + 128);
            let group = Arc::as_ptr(&layout.geometry_bytes) as usize;
            if !self.charged.contains(&group) {
                base += *layout.geometry_bytes;
            }
            layout.trim_fields(if layout.drawn { fields } else { 0 });
            if layout.drawn && base + layout.details > space && !layout.memo.0.is_empty() {
                layout.memo = PageMemo::default();
                layout.storage -= 16 << 20;
                base -= 16 << 20;
            }
            // 可见的续排任务独立结算，完成后必须转入布局缓存。
            let allowance = if layout.drawn && layout.pending {
                &mut working
            } else {
                &mut space
            };
            if layout.drawn && base + layout.details > *allowance && layout.frozen.is_some() {
                let fb = layout.clear_frozen();
                base = base.saturating_sub(fb);
            }
            layout.trim_fields(allowance.saturating_sub(base).min(fields));
            let charge = base + layout.details;
            if charge > *allowance {
                if layout.drawn {
                    redraw |= !layout.too_large;
                    layout.too_large = true;
                    layout.pending = false;
                    layout.frozen = None;
                    layout.progress = Progress::default();
                    layout.memo = PageMemo::default();
                    layout.named = HashMap::new();
                    layout.labels = HashMap::new();
                    layout.readouts = HashMap::new();
                    layout.blocks = Vec::new();
                    layout.cache = HashMap::new();
                    layout.sections = HashMap::new();
                    layout.dependencies = HashMap::new();
                    layout.wraps = HashMap::new();
                    layout.resident = Vec::new();
                    layout.shown = Vec::new();
                    layout.height = 0.;
                    layout.details = 0;
                    layout.storage = size_of::<PageLayout>();
                    layout.geometry_bytes = Arc::new(0);
                } else {
                    layout.frozen = None;
                    layout.storage = 0;
                }
            } else {
                self.charged.insert(group);
                *allowance -= charge;
                fields -= layout.details;
            }
        }
        self.entries.retain(|layout| layout.storage != 0);
        redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_layout() -> PageLayout {
        PageLayout {
            doc: DocumentId(1),
            pane: None,
            background: None,
            placement: (0.0, 0.0, 1.0),
            wraps: HashMap::new(),
            labels: HashMap::new(),
            readouts: HashMap::new(),
            shown: Vec::new(),
            key: LayoutKey {
                revision: 1,
                width: 400.0,
                font: [14.0, 14.0],
                images: 0,
                theme: 0,
                view: 0,
                height: None,
            },
            resident: Vec::new(),
            typing: None,
            edit: 0,
            storage: LAYOUT_BYTES + 1024,
            geometry_bytes: Arc::new(0),
            details: 0,
            blocks: Vec::new(),
            dependencies: HashMap::new(),
            drawn: true,
            cache: HashMap::new(),
            named: HashMap::new(),
            pending: true,
            frozen: Some((Vec::new(), 120.0)),
            too_large: false,
            progress: Progress::default(),
            sections: HashMap::new(),
            memo: PageMemo::default(),
            height: 0.0,
            max_scroll: 0.0,
            viewport: (0.0, 0.0),
            bars: PageBars::default(),
        }
    }

    #[test]
    fn evict_clears_frozen_blocks_on_too_large() {
        let mut layouts = PageLayouts::default();
        layouts.entries.push(test_layout());
        assert!(layouts.evict());
        let layout = &layouts.entries[0];
        assert!(layout.too_large);
        assert!(layout.frozen.is_none());
        assert_eq!(layout.display_height(), 0.0);
        assert_eq!(layout.storage, size_of::<PageLayout>());
    }
}
