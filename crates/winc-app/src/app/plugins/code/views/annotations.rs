//! 批注版本和历史由插件维护，未确认的操作只叠加在本地。

use super::*;
use objects::{Point, colour, integer, scalar};
use pages::ButtonImage;
use std::collections::HashSet;

/// 批注的预设颜色，按回车键时依次切换，取色器中逐个列出。
pub(crate) const PALETTE: [u32; 9] = [
    0x111827, 0xffffff, 0xdc2626, 0xf97316, 0xfacc15, 0x16a34a, 0x0891b2, 0x2563eb, 0x9333ea,
];

/// 声明中的工具与初始选项。尺寸和透明度按原始位保存。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Tool {
    pub(crate) kind: &'static str,
    pub(crate) title: Option<Arc<str>>,
    pub(crate) icon: Option<ButtonImage>,
    pub(crate) rgb: u32,
    weight: u64,
    pub(super) opacity: u64,
    pub(super) pressure: bool,
}
impl Tool {
    pub(in crate::app::plugins) fn bytes(&self) -> usize {
        self.title.as_ref().map_or(0, |s| s.len() + 32)
            + self.icon.as_ref().map_or(0, ButtonImage::bytes)
    }
    pub(super) fn read(
        list: &Json,
        mut icon: impl FnMut(&Json) -> Option<ButtonImage>,
    ) -> Option<Option<Arc<[Self]>>> {
        let list = list.as_array()?;
        if list.len() > 32 {
            return None;
        }
        let mut tools = Vec::new();
        for v in list {
            let name = v.get("kind")?.as_str()?;
            let Some(&kind) = objects::TOOLS.iter().find(|&&k| k == name) else {
                continue;
            };
            if tools.iter().any(|t: &Tool| t.kind == kind) {
                return None;
            }
            let high = kind == "highlighter";
            let text = kind == "text";
            let rgb = match v.get("color") {
                Some(raw) => colour(raw)?,
                None => match kind {
                    "pen" => 0x2563eb,
                    "highlighter" => 0xfacc15,
                    "text" => 0x111827,
                    _ => 0xdc2626,
                },
            };
            let weight = match (text, v.get(if text { "fontSize" } else { "width" })) {
                (true, Some(n)) => scalar(n, 4., 512.)?,
                (_, Some(n)) => scalar(n, 0.25, 200.)?,
                _ if high || text => 14.,
                _ => 2.,
            };
            let opacity = match v.get("opacity") {
                Some(n) => scalar(n, 0., 1.)?,
                None if high => 0.4,
                None => 1.,
            };
            let title = v
                .get("title")
                .and_then(Json::as_str)
                .map(|s| Arc::from(messages::plain(s, 128, false)));
            tools.push(Self {
                kind,
                rgb,
                weight: weight.to_bits(),
                opacity: opacity.to_bits(),
                title,
                icon: v.get("icon").and_then(&mut icon),
                pressure: match v.get("pressure") {
                    None => true,
                    Some(p) => p.as_bool()?,
                },
            });
        }
        Some((!tools.is_empty()).then(|| tools.into()))
    }
    pub(crate) fn size(&self) -> f64 {
        f64::from_bits(self.weight)
    }
    pub(super) fn mark(&self) -> Mark {
        Mark {
            id: "".into(),
            kind: self.kind,
            rgb: self.rgb,
            weight: self.size(),
            opacity: f64::from_bits(self.opacity),
            samples: Vec::new(),
            rect: [0.; 4],
            text: "".into(),
        }
    }
}

/// 工具栏中可通过键盘操作的按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Tool(usize),
    Colour,
    Smaller,
    Larger,
    Undo,
    Redo,
    Save,
    Revert,
    ZoomOut,
    ZoomReset,
    ZoomIn,
}

/// 缩放倍数的百分比数值。
pub(super) fn percent(zoom: f64) -> String {
    (zoom * 100.).round().to_string()
}

/// 按钮与分组在工具栏内的排布结果。
pub(crate) struct ToolbarLayout {
    pub(crate) height: f32,
    /// 与 [`Toolbar::buttons`] 顺序一一对应的按钮区域。
    pub(crate) buttons: Vec<Rect>,
    /// 同行相邻分组之间的竖向分隔线 `(x, top_y)`，高度固定为 `SEP_HEIGHT`。
    pub(crate) separators: Vec<(f32, f32)>,
    /// 粗细/字号只读数值的显示区域（位于 `-` 与 `+` 之间）。
    pub(crate) size_rect: Option<Rect>,
    /// 多页文档当前页码 `3 / 24` 的显示区域。
    pub(crate) page_rect: Option<Rect>,
}

/// 竖向分隔线的高度（逻辑像素）。
pub(crate) const SEP_HEIGHT: f32 = 14.;
const ROW_H: f32 = 28.;
const ROW_PAD_Y: f32 = 4.;
const ROW_GAP: f32 = 4.;
const BTN_W: f32 = 28.;
const SIZE_W: f32 = 22.;
const ZOOM_W: f32 = 44.;
const INNER_GAP: f32 = 2.;
const SUB_GAP: f32 = 6.;
const SEP_SLOT: f32 = 13.;

/// 当前窗口会话中的选项与键盘焦点。
#[derive(Clone)]
pub(crate) struct Toolbar {
    pub(crate) tools: Arc<[Tool]>,
    pub(crate) active: usize,
    pub(crate) focus: Option<usize>,
    pub(crate) confirm: Option<u64>,
    pub(crate) undo: bool,
    pub(crate) redo: bool,
    pub(crate) locked: bool,
    pub(crate) busy: bool,
    pub(crate) file: bool,
    pub(crate) dirty: bool,
    /// 当前缩放倍数及其百分比文字。
    zoom: f64,
    pub(crate) level: Arc<str>,
    /// 是否还能缩小、放大。
    pub(super) zoomable: (bool, bool),
    /// 当前页与总页数（从 1 起），多页文档才显示。
    page_pos: (usize, usize),
    pub(crate) page: Option<Arc<str>>,
}
impl Toolbar {
    pub(crate) fn buttons(&self) -> impl Iterator<Item = Button> {
        use Button::*;
        (0..self.tools.len())
            .map(Tool)
            .chain([Colour, Smaller, Larger, Undo, Redo])
            .chain(self.file.then_some([Save, Revert]).into_iter().flatten())
            .chain([ZoomOut, ZoomReset, ZoomIn])
    }

    /// 当前激活工具的粗细或字号紧凑文本（如 `2`、`1.5`、`14`）。
    pub(crate) fn size_label(&self) -> String {
        let v = self.tools[self.active].size();
        if (v - v.round()).abs() < 0.05 {
            format!("{}", v.round() as i64)
        } else {
            format!("{v:.1}")
        }
    }

    /// 记下多页文档的当前页与总页数，只在变化时更新文字。
    pub(super) fn show_page(&mut self, current: usize, total: usize) {
        if total <= 1 {
            if self.page.is_some() {
                self.page_pos = (0, 0);
                self.page = None;
            }
            return;
        }
        let pos = (current.clamp(1, total), total);
        if self.page_pos != pos {
            self.page_pos = pos;
            self.page = Some(format!("{} / {}", pos.0, pos.1).into());
        }
    }

    /// 按语义分组（工具 / 样式 / 历史与文件 / 视图）排布按钮与分隔线，宽度不足时按组换行。
    pub(crate) fn layout(&self, area: Rect) -> ToolbarLayout {
        enum Item {
            Btn(usize, f32),
            Gap(f32),
            Size,
            Page(f32),
        }
        impl Item {
            fn width(&self) -> f32 {
                match *self {
                    Self::Btn(_, w) | Self::Gap(w) | Self::Page(w) => w,
                    Self::Size => SIZE_W,
                }
            }
        }

        let mut groups: Vec<Vec<Item>> = Vec::with_capacity(5);
        let mut cursor = 0usize;

        // 1. 工具组：若首个为选择光标，则单独成前置浏览组，与绘图工具以竖线区分。
        let split_select =
            self.tools.len() > 1 && self.tools.first().is_some_and(|t| t.kind == "select");
        if split_select {
            groups.push(vec![Item::Btn(0, BTN_W)]);
            cursor = 1;
        }
        if cursor < self.tools.len() {
            let mut draw_tools = Vec::new();
            for i in cursor..self.tools.len() {
                if !draw_tools.is_empty() {
                    draw_tools.push(Item::Gap(INNER_GAP));
                }
                draw_tools.push(Item::Btn(i, BTN_W));
            }
            groups.push(draw_tools);
            cursor = self.tools.len();
        }

        // 2. 样式组：颜色点 + 缩小 - 数值 + 放大。
        groups.push(vec![
            Item::Btn(cursor, BTN_W),
            Item::Gap(4.),
            Item::Btn(cursor + 1, BTN_W),
            Item::Size,
            Item::Btn(cursor + 2, BTN_W),
        ]);
        cursor += 3;

        // 3. 历史与文件组：撤销 / 重做 (+ 保存 / 还原)。
        let mut actions = vec![
            Item::Btn(cursor, BTN_W),
            Item::Gap(INNER_GAP),
            Item::Btn(cursor + 1, BTN_W),
        ];
        cursor += 2;
        if self.file {
            actions.extend([
                Item::Gap(SUB_GAP),
                Item::Btn(cursor, BTN_W),
                Item::Gap(INNER_GAP),
                Item::Btn(cursor + 1, BTN_W),
            ]);
            cursor += 2;
        }
        groups.push(actions);

        // 4. 视图组：多页页码 + 缩小 / 百分比 / 放大。
        let mut view = Vec::new();
        if let Some(page) = &self.page {
            let pw = ((page.len() as f32) * 7. + 12.).clamp(42., 76.);
            view.push(Item::Page(pw));
            view.push(Item::Gap(SUB_GAP));
        }
        view.extend([
            Item::Btn(cursor, BTN_W),
            Item::Btn(cursor + 1, ZOOM_W),
            Item::Btn(cursor + 2, BTN_W),
        ]);
        groups.push(view);

        let group_widths: Vec<f32> = groups
            .iter()
            .map(|g| g.iter().map(Item::width).sum())
            .collect();
        let avail = (area.w - 16.).max(BTN_W);

        // 按组换行，保证任意一组内的控件（如 `- 2 +`、`- 100% +`）不被截断。
        let mut rows: Vec<(Vec<usize>, f32)> = Vec::new();
        for (gi, &gw) in group_widths.iter().enumerate() {
            let fits = rows
                .last()
                .is_some_and(|(_, rw)| *rw + SEP_SLOT + gw <= avail);
            if fits {
                let row = rows.last_mut().unwrap();
                row.0.push(gi);
                row.1 += SEP_SLOT + gw;
            } else {
                rows.push((vec![gi], gw));
            }
        }

        let count = self.buttons().count();
        let mut buttons = vec![Rect::default(); count];
        let mut separators = Vec::new();
        let mut size_rect = None;
        let mut page_rect = None;

        for (ri, (row_groups, row_w)) in rows.iter().enumerate() {
            let y = area.y + ROW_PAD_Y + ri as f32 * (ROW_H + ROW_GAP);
            // 窄于单组时按比例微缩按钮宽，避免溢出视口。
            let scale = if *row_w > avail && *row_w > 0. {
                (avail / *row_w).max(0.7)
            } else {
                1.
            };
            let used_w = *row_w * scale;
            let mut x = (area.x + (area.w - used_w) * 0.5).max(area.x + 4.).round();
            for (pos, &gi) in row_groups.iter().enumerate() {
                if pos > 0 {
                    let sep_w = SEP_SLOT * scale;
                    separators.push(((x + sep_w * 0.5).round(), y + (ROW_H - SEP_HEIGHT) * 0.5));
                    x += sep_w;
                }
                for item in &groups[gi] {
                    let w = item.width() * scale;
                    match *item {
                        Item::Btn(idx, _) => {
                            buttons[idx] = Rect::new(x, y, w, ROW_H);
                        }
                        Item::Size => {
                            size_rect = Some(Rect::new(x, y, w, ROW_H));
                        }
                        Item::Page(_) => {
                            page_rect = Some(Rect::new(x, y, w, ROW_H));
                        }
                        Item::Gap(_) => {}
                    }
                    x += w;
                }
            }
        }

        let row_count = rows.len().max(1) as f32;
        let height = ROW_PAD_Y * 2. + row_count * ROW_H + (row_count - 1.) * ROW_GAP + 1.;
        ToolbarLayout {
            height,
            buttons,
            separators,
            size_rect,
            page_rect,
        }
    }

    /// 工具栏在视图上沿占的高度。
    pub(crate) fn height(&self, area: Rect) -> f32 {
        self.layout(area).height
    }
    /// 记下视图的缩放倍数，只在改变时重写文字。
    pub(super) fn show_zoom(&mut self, zoom: f64, (min, max): (f64, f64)) {
        self.zoomable = (zoom > min, zoom < max);
        if self.zoom != zoom {
            self.zoom = zoom;
            self.level = format!("{}%", percent(zoom)).into();
        }
    }
    pub(crate) fn enabled(&self, b: Button) -> bool {
        match b {
            Button::ZoomOut => return self.zoomable.0,
            Button::ZoomReset => return true,
            Button::ZoomIn => return self.zoomable.1,
            _ if self.locked => return false,
            _ => {}
        }
        match b {
            Button::Undo => self.undo,
            Button::Redo => self.redo,
            Button::Save | Button::Revert => !self.busy && self.dirty,
            Button::Tool(i) => i < self.tools.len(),
            _ => !matches!(self.tools[self.active].kind, "select" | "eraser"),
        }
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct History {
    pub version: u64,
    pub dirty: bool,
    pub undo: bool,
    pub redo: bool,
}
impl History {
    pub fn read(v: &Json, edit: bool) -> Option<Self> {
        Some(Self {
            version: integer(v, "version")?,
            dirty: edit && v.get("dirty")?.as_bool()?,
            undo: v.get("canUndo")?.as_bool()?,
            redo: v.get("canRedo")?.as_bool()?,
        })
    }
}

#[derive(Clone)]
pub(super) struct Operation {
    pub kind: &'static str,
    pub index: usize,
    pub mark: Option<Arc<Mark>>,
    pub delta: Point,
}
impl Operation {
    pub fn bytes(&self) -> usize {
        512 + self
            .mark
            .as_ref()
            .map_or(0, |m| m.bytes() + m.samples.len() * 64 + m.text.len() * 6)
    }
    pub(super) fn recovery(self) -> String {
        if let Some(mark) = &self.mark
            && mark.stroke()
            && matches!(self.kind, "add" | "replace")
        {
            let mut bytes = Vec::with_capacity(mark.samples.len() * 10);
            for &(x, y, p) in &mark.samples {
                bytes.extend((x as f32).to_le_bytes());
                bytes.extend((y as f32).to_le_bytes());
                bytes.extend(
                    p.map_or(u16::MAX, |v| (v * 65534.).round() as u16)
                        .to_le_bytes(),
                );
            }
            return Json::object([
                ("kind", string(self.kind)),
                ("index", number(self.index as u64)),
                ("id", string(&mark.id)),
                ("tool", string(mark.kind)),
                ("width", Json::Number(mark.weight)),
                ("rgb", number(mark.rgb.into())),
                ("opacity", Json::Number(mark.opacity)),
                ("xyF32PressureU16LE", string(&host::encode_base64(&bytes))),
            ])
            .compact();
        }
        self.json().compact()
    }
    fn json(self) -> Json {
        let mut f = vec![("kind", string(self.kind))];
        if let Some(m) = self.mark {
            f.push(("index", number(self.index as u64)));
            match self.kind {
                "add" | "replace" => {
                    f.push(("object", m.json()));
                    if self.kind == "replace" {
                        f.push(("id", string(&m.id)))
                    }
                }
                _ => {
                    f.push(("ids", Json::Array(vec![string(&m.id)])));
                    if self.kind == "move" {
                        f.extend([
                            ("dx", Json::Number(self.delta.0)),
                            ("dy", Json::Number(self.delta.1)),
                        ])
                    }
                }
            }
        }
        Json::object(f)
    }
    pub fn request(self, id: u64, view: u64, snapshot: u64, version: u64, seq: u64) -> String {
        Json::object([
            ("jsonrpc", string("2.0")),
            ("id", number(id)),
            ("method", string("winc/viewEdit")),
            (
                "params",
                Json::object([
                    ("view", number(view)),
                    ("snapshot", number(snapshot)),
                    ("version", number(version)),
                    ("sequence", number(seq)),
                    ("operation", self.json()),
                ]),
            ),
        ])
        .compact()
    }
}
pub(super) struct Caption {
    pub index: usize,
    pub mark: Mark,
    pub input: pages::PageField,
    pub layout: paint::Layout,
}

pub(super) struct EditorState {
    pub bar: Toolbar,
    pub history: History,
    pub seq: u64,
    pub queue: VecDeque<Operation>,
    pub published: Option<u64>,
    pub crossed_save: bool,
    pub retrying: bool,
    pub incomplete: bool,
    pub journal: VecDeque<String>,
    pub missing: HashSet<usize>,
    pub layers: HashMap<usize, Arc<Layer>>,
    pub selected: Option<(usize, Arc<Mark>)>,
    pub drag: Option<gesture::DragInk>,
    pub caption: Option<Box<Caption>>,
    pub submitted: Option<(u64, Box<Caption>)>,
    /// 解码期间只保留最新版本的最后一次报告。
    pub after_reply: Option<(u64, bool)>,
    pub uncertain: bool,
    pub revert: Option<u64>,
    pub rejected: u64,
}

impl EditorState {
    pub fn new(tools: Arc<[Tool]>, history: History, file: bool) -> Self {
        let active = tools.iter().position(|t| t.kind == "select").unwrap_or(0);
        Self {
            history,
            bar: Toolbar {
                tools,
                active,
                focus: None,
                confirm: None,
                undo: history.undo,
                redo: history.redo,
                locked: false,
                busy: false,
                file,
                dirty: history.dirty,
                zoom: 0.,
                level: "".into(),
                zoomable: (false, false),
                page_pos: (0, 0),
                page: None,
            },
            seq: 0,
            queue: VecDeque::new(),
            published: None,
            crossed_save: false,
            retrying: false,
            incomplete: false,
            journal: VecDeque::new(),
            layers: HashMap::new(),
            missing: HashSet::new(),
            selected: None,
            drag: None,
            caption: None,
            submitted: None,
            after_reply: None,
            uncertain: false,
            revert: None,
            rejected: 0,
        }
    }
    pub fn report(&mut self, version: u64, dirty: bool, decoding: bool) -> bool {
        if self.revert.is_some() || self.uncertain || version < self.history.version {
            return false;
        }
        if self.crossed_save && self.published.is_some_and(|v| version > v) {
            self.crossed_save = false;
            if !dirty {
                return false;
            }
        }
        if self.retrying && !decoding {
            return false;
        }
        if decoding {
            if self.after_reply.is_none_or(|(n, _)| version >= n) {
                self.after_reply = Some((version, dirty));
                return dirty;
            }
            return false;
        }
        if version == self.history.version
            && !dirty
            && self.history.dirty
            && self.published.is_none()
        {
            return false;
        }
        if version > self.history.version {
            self.bar.confirm = None;
            self.history.version = version;
            self.layers.clear();
            self.missing.clear();
            self.selected = None;
        }
        self.history.dirty = dirty;
        dirty || !self.pending()
    }

    pub fn complete_edit(&mut self, seq: u64, history: Option<History>) -> bool {
        self.retrying = false;
        self.seq = seq;
        self.queue.pop_front();
        if let Some(history) = history {
            if history.version != self.history.version {
                self.bar.confirm = None;
            }
            self.history = history;
            if self.published.is_some_and(|v| history.version > v) {
                self.history.dirty = true;
            }
        } else {
            self.crossed_save = false;
            while self
                .queue
                .front()
                .is_some_and(|op| matches!(op.kind, "undo" | "redo"))
            {
                self.queue.pop_front();
                if let Some((n, _)) = &mut self.submitted
                    && *n > seq
                {
                    *n -= 1;
                }
            }
        }
        if let Some((version, dirty)) = self.after_reply.take() {
            self.report(version, dirty, false);
        }
        if self.submitted.as_ref().is_some_and(|(n, _)| *n == seq)
            && let Some((_, caption)) = self.submitted.take()
            && history.is_none()
        {
            self.caption = Some(caption);
            return true;
        }
        false
    }

    pub fn pending(&self) -> bool {
        self.drag.is_some() || self.caption.is_some() || !self.queue.is_empty() || self.uncertain
    }
    pub fn push(&mut self, op: Operation) -> bool {
        self.bar.confirm = None;
        if self.queue.len() >= 32
            || self.queue.iter().map(Operation::bytes).sum::<usize>() + op.bytes() > 2 << 20
        {
            return false;
        }
        self.queue.push_back(op);
        true
    }
    /// 恢复记录保留能容纳的最近操作。仅确认的操作进入记录。
    pub fn record(&mut self, entry: String) {
        if !self.history.dirty {
            self.journal.clear();
            self.incomplete = false;
            return;
        }
        if entry.len() + 1 > JOURNAL_BYTES {
            self.incomplete = true;
            return;
        }
        let mut bytes = self.journal.iter().map(|s| s.len() + 1).sum::<usize>() + entry.len() + 1;
        while bytes > JOURNAL_BYTES {
            let Some(old) = self.journal.pop_front() else {
                return;
            };
            self.incomplete = true;
            bytes -= old.len() + 1;
        }
        self.journal.push_back(entry);
    }
    pub fn store(&mut self, index: usize, layer: Arc<Layer>) -> bool {
        self.layers.remove(&index);
        if self.layers.values().map(|l| l.bytes).sum::<usize>() + layer.bytes > 16 << 20 {
            self.missing.insert(index);
            return false;
        }
        self.layers.insert(index, layer);
        true
    }
    pub fn change(&mut self, b: Button) {
        self.bar.confirm = None;
        if let Button::Tool(i) = b {
            if i < self.bar.tools.len() {
                self.bar.active = i;
                self.selected = None;
            }
            return;
        }
        let tool = &mut Arc::make_mut(&mut self.bar.tools)[self.bar.active];
        if b == Button::Colour {
            let n = PALETTE
                .iter()
                .position(|&c| tool.rgb == c)
                .map_or(0, |n| (n + 1) % PALETTE.len());
            tool.rgb = PALETTE[n]
        } else {
            let (min, max) = if tool.kind == "text" {
                (4., 512.)
            } else {
                (0.25, 200.)
            };
            let size = tool.size();
            let step = if size <= 1. {
                0.25
            } else if size <= 20. {
                1.
            } else {
                2.
            };
            tool.weight = (size + if b == Button::Larger { step } else { -step })
                .clamp(min, max)
                .to_bits()
        }
    }

    pub fn need(&self, visible: &[usize]) -> Option<Kind> {
        if self.uncertain {
            return None;
        }
        if !self.queue.is_empty() {
            return Some(Kind::Edit(self.history.version, self.seq + 1));
        }
        if let Some(snapshot) = self.revert {
            return Some(Kind::Revert(snapshot, self.history.version));
        }
        visible.iter().find_map(|&i| {
            if self.missing.contains(&i) {
                return None;
            }
            let start = self.layers.get(&i).map_or(Some(0), |l| l.next)?;
            Some(Kind::Objects(i, self.history.version, start))
        })
    }
}

pub(super) struct Context {
    operation: Option<Operation>,
    pub index: usize,
    pub page: geometry::Page,
    pub layer: Option<Arc<Layer>>,
}
pub(super) struct Change {
    pub record: String,
    pub history: History,
    pub put: Option<(usize, Arc<Layer>)>,
    pub invalidate: Vec<usize>,
}
impl Context {
    pub fn decode(self, kind: Kind, v: &Json, pages: usize) -> Option<Answer> {
        let loaded = self.layer.is_some();
        let old = || self.layer.map(Arc::unwrap_or_clone).unwrap_or_default();
        if let Kind::Objects(i, version, start) = kind {
            return Some(Answer::Objects(
                Arc::new(old().chunk(v, self.page, version, start)?),
                i,
            ));
        }
        let Kind::Edit(version, seq) = kind else {
            return None;
        };
        let history = History::read(v, true)?;
        if history.version <= version || integer(v, "sequence")? != seq {
            return None;
        }
        let mut change = Change {
            record: self.operation?.recovery(),
            history,
            put: None,
            invalidate: Vec::new(),
        };
        let index =
            |n: &Json| messages::integer(Some(n), 0., (pages - 1) as f64).map(|i| i as usize);
        if let Some(list) = v.get("invalidate") {
            let list = list.as_array()?;
            if list.len() > pages {
                return None;
            }
            change.invalidate = list.iter().map(index).collect::<Option<_>>()?;
        } else {
            let list = v.get("changes")?.as_array()?;
            if list.len() > pages {
                return None;
            }
            if let [item] = list
                && index(item.get("index")?)? == self.index
            {
                let layer = old();
                if loaded && layer.next.is_none() {
                    change.put = Some((self.index, Arc::new(layer.update(item, self.page)?)))
                } else {
                    change.invalidate.push(self.index)
                }
            } else {
                for item in list {
                    change.invalidate.push(index(item.get("index")?)?)
                }
            }
        }
        Some(Answer::Edited(change))
    }
}

impl Mount {
    pub(super) fn sync_dirty(&self, app: &mut App) {
        if let Some(e) = &self.edit {
            app.sync_ink(self.doc, e.history.version, e.history.dirty || e.pending());
        }
    }
    pub(super) fn edit_context(&self, kind: Kind) -> Option<Context> {
        let e = self.edit.as_ref()?;
        let index = match kind {
            Kind::Objects(i, ..) => i,
            Kind::Edit(..) => e.queue.front()?.index,
            _ => return None,
        };
        Some(Context {
            operation: e.queue.front().cloned(),
            index,
            page: *self.book.as_ref()?.pages.get(index)?,
            layer: e.layers.get(&index).cloned(),
        })
    }
}
