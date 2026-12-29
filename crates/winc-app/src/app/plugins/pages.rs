//! 代码插件的页面标签：页面内容的模型和窗口中打开的页面。

use std::collections::{BTreeSet, HashMap, HashSet};

use winc_config::Json;
use winc_editor::DocumentId;

use super::*;

pub(crate) mod controls;
mod event;
pub(crate) use event::PageEvent;
mod item_tree;
mod media;
mod retained;
pub(crate) use retained::Slot;
mod shown;
mod tree;
pub(super) use tree::after_removal;
mod typeset;

pub(crate) use super::interface::{Icon as ButtonImage, IconPixels};
use controls::{Controls, InputKind};
pub(crate) use item_tree::{
    ItemIcon, ItemTree, MAX_TREE_DEPTH, MAX_TREE_ITEMS, TreeItem, TreeState,
};

pub(crate) use media::{
    Anim, Blob, DEFAULT_FRAME_MS, Hotspot, MAX_BOX, MAX_FRAMES, MAX_HOTSPOTS, MAX_IMAGE,
    MAX_PIXELS, MAX_SVG, MIN_FRAME_MS, Media, MediaSource, Repeat,
};
pub(crate) use shown::{
    AnimState, MAX_SPAN_LINKS, PageView, Reveal, link_index, link_key, tab_title, text_mark,
    title_mark,
};
pub(crate) use tree::{
    CodeAction, MAX_CODE_INPUTS, MAX_CONTROLS, MAX_DEPTH, MAX_INPUTS, MAX_METADATA, MAX_NODES,
    MAX_PAGE_TEXT, MAX_VIEWS, NodeKind, Nodes, PageNode, PageTree, RichText, Span, SpanColor,
    SpanStyle, TextTarget, Tone, tabs_key,
};
pub(super) use typeset::record_controls;
pub(crate) use typeset::{
    Cell, ImageRef, MAX_BLOCKS, MAX_CELL_TEXT, MAX_MARKDOWN, MAX_MATH, MAX_PAGE_CELLS,
    MAX_TABLE_CELLS, MAX_TABLE_COLUMNS, TableSpec, Typeset,
};

/// 网址链接的焦点键前缀。按钮和标识链接的焦点键就是插件给出的标识，标识不会以这个字符开头。
pub(crate) const URL_KEY: char = '\0';
/// 窗口内各标签的输入框按当前文字分别计量。
pub(super) const WINDOW_FIELD_CHARS: usize = 16 * MAX_PAGE_TEXT;
/// 普通输入框的字符数上限。
pub(crate) const MAX_FIELD_TEXT: usize = 10_000;
/// 代码框语法着色的字符数上限。
pub(crate) const MAX_HIGHLIGHT: usize = 50_000;
/// 代码框显示的行数上限。
pub(crate) const MAX_LINES: usize = 30;
/// 可编辑代码框的字符数上限。
pub(crate) const MAX_CODE_TEXT: usize = 100_000;

/// 返回可原样编辑的代码字符数，超长或含不支持的控制字符时拒绝整段文字。
pub(super) fn code_length(text: &str) -> Option<usize> {
    if text.len() > 4 * MAX_CODE_TEXT {
        return None;
    }
    let mut count = 0;
    for c in text.chars() {
        count += 1;
        if count > MAX_CODE_TEXT || (c.is_control() && !matches!(c, '\n' | '\t')) {
            return None;
        }
    }
    Some(count)
}

/// 链接被点击时的去向。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum LinkTarget {
    /// 用系统的默认应用打开网址。
    Url(Arc<str>),
    /// 像按钮一样把标识发回插件。
    Click(Arc<str>),
}

/// 激活一个可聚焦的节点所做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageAction {
    /// 聚焦后按回车时通知插件。
    Activate,
    /// 把标识发回插件。
    Click(String),
    /// 打开网址。
    Open(String),
    /// 把 Markdown 链接的地址发回插件，没有节点标识。
    ClickUrl(String),
    /// 输入框获得键盘输入。
    Field,
    /// 标签组：折叠面板打开或收起当前的子节点，标签组不做什么。
    Tabs,
    /// 由控件处理按键。
    Control,
    /// 树形列表，由列表处理按键。
    Tree,
    /// 动画：开始或暂停播放。
    Anim,
    /// 画布，按键交给插件。
    Canvas,
}

/// 页面的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageState {
    /// 插件进程正在启动，或还没有发来页面内容。
    Starting,
    /// 插件发来的页面内容，同一页面的各标签共用一份。
    Ready(Arc<PageTree>),
    /// 插件进程已退出或无法启动，值为说明文字。
    Failed(Arc<str>),
}

/// 文件页面的编辑归属。脱离进程的页面只保留本地内容。
#[derive(Debug, Clone, Default)]
pub(super) enum Editing {
    #[default]
    Inactive,
    Active(Option<Arc<std::collections::HashSet<String>>>),
    /// 批注与插件报告的表单检查点各自有界，迟到的应答只更新批注部分。
    Detached(Option<Arc<str>>),
}

impl Editing {
    /// 播放进度始终是临时状态。
    pub(super) fn control(&self, id: &str, widget: Option<&controls::Widget>) -> bool {
        use controls::Widget;
        match widget {
            Some(Widget::Play { .. }) => false,
            Some(Widget::Check { .. } | Widget::Select { .. }) => self.persists(id, true),
            _ => self.persists(id, false),
        }
    }

    /// 声明了持久化控件时只记录列出的标识。
    pub(super) fn persists(&self, id: &str, default: bool) -> bool {
        match self {
            Self::Active(ids) => ids.as_ref().map_or(default, |ids| ids.contains(id)),
            Self::Detached(_) => default,
            Self::Inactive => false,
        }
    }
}

/// 文件页面在工作线程上读写的磁盘版本。
pub(super) type DiskVersion = Arc<std::sync::Mutex<FileBasis>>;

/// 未读取与已明确删除都没有元数据，但只有前者允许后续读取建立版本。
#[derive(Debug, Default)]
pub(super) struct FileBasis {
    metadata: Option<winc_backend::fs::Metadata>,
    /// 被删条目与文件之间的层级数，移动上级目录时仍然有效。
    removed: Option<usize>,
}

impl FileBasis {
    pub(super) fn removed(depth: usize) -> Self {
        Self {
            removed: Some(depth),
            ..Self::default()
        }
    }

    pub(super) fn unread(&self) -> bool {
        self.removed.is_none() && self.metadata.is_none()
    }

    pub(super) fn metadata(&self) -> Option<&winc_backend::fs::Metadata> {
        self.metadata.as_ref()
    }

    pub(super) fn record_read(
        &mut self,
        seen: Option<winc_backend::fs::Metadata>,
        replace: bool,
    ) -> bool {
        if (self.removed.is_some() && seen.is_some())
            || (!replace && !self.unread() && self.metadata != seen)
        {
            return false;
        }
        self.metadata = seen;
        true
    }

    pub(super) fn write<T>(
        &mut self,
        path: &Path,
        access: &winc_backend::fs::FileAccess<'_>,
        publish: impl FnOnce(&mut Option<winc_backend::fs::Metadata>) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        if let Some(depth) = self.removed {
            let removed = path
                .ancestors()
                .nth(depth)
                .ok_or(std::io::ErrorKind::InvalidInput)?;
            access.recreate_removed_parent(path, removed)?;
        }
        let result = publish(&mut self.metadata)?;
        self.removed = None;
        Ok(result)
    }
}

/// 文档节点协商后的显示参数。
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(crate) struct DocumentSpec {
    /// 按声明顺序保存批注工具。
    pub tools: Option<Arc<[super::code::views::Tool]>>,
    /// 嵌入高度，独占页面时留空。
    pub height: Option<u16>,
    /// 使用本机文件传递像素。
    pub file: bool,
    /// 允许请求逻辑文字。
    pub text: bool,
    /// 允许读取链接。
    pub links: bool,
    /// 允许查询源文档位置。
    pub source_map: bool,
    /// 优先尝试受限矢量页。
    pub vector: bool,
    /// 矢量页不可用时允许使用像素。
    pub raster: bool,
    /// 同时请求的图块数。
    pub parallel: u8,
    /// 排版编号，与上次不同时预览重新排版同一版本的源文档。
    pub layout_revision: u64,
}

/// 窗口中打开的一个插件页面。
#[derive(Debug, Clone)]
pub(crate) struct PluginPage {
    /// 页面所在标签的文档标识。侧栏和面板页面没有标签，值由
    /// [`winc_editor::Editor::allocate_id`] 分配，不是任何文档的标识。
    pub doc: DocumentId,
    /// 预览页面跟随的文档，独立于文件页面。
    pub(super) preview: Option<Box<super::preview_pages::Source>>,
    /// 是否为侧栏页面。
    pub sidebar: bool,
    /// 是否为文件树下方收缩栏中的页面。
    pub section: bool,
    /// 是否为面板页面。
    pub panel: bool,
    /// 是否为终端停靠栏中的页面。
    pub dock: bool,
    /// 最近告诉进程的内容尺寸。
    pub(super) size: code::SentSize,
    /// 插件标识。
    pub plugin: String,
    /// 插件内的页面标识。
    pub page: String,
    /// 文件页面所示的文件（编辑器中的文档路径），不是文件页面时为 `None`。
    pub file: Option<PathBuf>,
    /// 文件页面的编辑状态。
    pub(super) editing: Editing,
    /// 持久化控件与页面操作的修改独立于批注历史。
    pub(super) fields_dirty: bool,
    /// 本地修改序号独立于发送给进程的版本。
    pub(in crate::app) local_revision: u64,
    /// 首次读取文件时记录版本，成功写入后更新。
    pub(super) disk: Option<DiskVersion>,
    /// 同一次运行留下的页面共享停止时的图片库。
    pub(super) frozen: Option<Arc<code::assets::Assets>>,
    /// 插件最近提交的恢复文本。
    pub(in crate::app) checkpoint: Option<Arc<str>>,
    /// 页面的状态。
    pub state: PageState,
    /// 内容向上滚动的距离（像素）。
    pub scroll: f32,
    /// 键盘焦点所在节点的焦点键（见 [`PluginPage::focus_stops`]），内容中没有这个节点时视为
    /// 没有焦点。
    pub focus: Option<String>,
    /// 内容中各输入框的状态，与内容的对应见 [`PluginPage::sync_fields`]。
    pub inputs: Vec<Slot>,
    /// 标签输入框的合计字符数和结构预留。
    pub(super) live: usize,
    /// 输入结构的预留字节数。
    pub(super) field_bytes: usize,
    /// 用户在标签组中的选择。
    pub view: PageView,
    /// 本标签的控件状态。
    pub controls: Controls,
}

/// 页面上一个输入框的状态。
#[derive(Debug, Clone)]
pub(crate) struct PageField {
    /// 插件给出的输入框标识。
    pub id: String,
    /// 输入框的文字、光标和撤销记录。
    pub field: TextField,
    /// 已计入窗口用量的字符数。
    pub(crate) chars: usize,
    /// 文字在上次发出 `winc/input` 之后是否被用户改过。
    pub changed: bool,
    /// 尚未确认保存的本地输入，进程退出时保留。
    pub(super) local: bool,
    /// 文字类型。
    pub kind: InputKind,
    /// 代码框的语言，普通输入框没有语言。
    pub language: Option<Arc<str>>,
    /// 输入框创建时分配的稳定标识，文字编辑不会改变它（供 IME 核对同一字段）。
    pub instance: u64,
    /// 输入框创建或文字改变时更新的版本号。
    pub revision: u64,
    /// 禁用时保留文字和撤销记录。
    pub disabled: bool,
    /// 多行输入框默认最少显示的行数。
    pub min_lines: u8,
}

impl PageField {
    /// 只有编辑方式不变时，旧输入框的组字、按键和提交才仍适用于新节点。
    pub(super) fn compatible(&self, tree: &PageTree) -> bool {
        matches!(tree.find(&self.id).map(|n| &n.kind),
            Some(NodeKind::Input { kind, multiline, language, .. })
            if *kind == self.kind && *multiline == self.field.is_multiline()
                && language.is_some() == self.language.is_some())
    }

    /// 文字变化后使所有窗格的旧排版失效。
    pub(super) fn edited(&mut self) {
        self.revision = tree::next_revision();
    }

    /// 创建文字为 `value` 的输入框，`multiline` 为真时可以输入多行。
    pub(super) fn new(
        id: &str,
        value: &Arc<String>,
        chars: usize,
        (multiline, min_lines): (bool, u8),
        kind: InputKind,
        disabled: bool,
        language: Option<&Arc<str>>,
    ) -> Self {
        let field = if language.is_some() {
            TextField::multiline()
                .keeping_tabs()
                .shared(value.clone(), MAX_CODE_TEXT)
        } else {
            new_field(value.clone(), multiline, kind)
        };
        let instance = tree::next_revision();
        Self {
            id: id.to_owned(),
            chars,
            field,
            language: language.cloned(),
            instance,
            revision: instance,
            kind,
            disabled,
            min_lines: min_lines.clamp(1, 12),
            changed: false,
            local: false,
        }
    }
}

/// 返回文字为 `text`、光标在末尾的输入框，`multiline` 为真时可以输入多行。
fn new_field(text: Arc<String>, multiline: bool, kind: InputKind) -> TextField {
    let mut field = match kind {
        InputKind::Text if multiline => TextField::multiline().keeping_tabs(),
        InputKind::Text => TextField::default().keeping_tabs(),
        InputKind::Password => TextField::masked().keeping_tabs(),
        InputKind::Int => TextField::with_filter(|c| c.is_ascii_digit() || matches!(c, '-' | '+')),
        InputKind::Float => TextField::with_filter(|c| c.is_ascii_digit() || "-+.eE".contains(c)),
    }
    .shared(text, MAX_FIELD_TEXT);
    field.set_caret(field.text().len(), false);
    field
}

/// 只有成功发布删除时才按剩余子项换算，普通事件和等待附件的事件使用同一规则。
pub(super) fn remap_selection(
    value: &mut Json,
    (_, at, count, accordion): &(String, usize, usize, bool),
) {
    let selected = value.as_number().map(|n| n as u16);
    *value = after_removal(selected, *at, *count, *accordion)
        .map_or(Json::Null, |i| Json::Number(f64::from(i)));
}

impl PluginPage {
    /// 没有标签的页面：`panel` 为真时放在面板中，否则放在侧栏中。`doc` 由
    /// [`winc_editor::Editor::allocate_id`] 分配。
    pub(super) fn docked_new(doc: DocumentId, plugin: &str, page: &str, panel: bool) -> Self {
        Self {
            doc,
            sidebar: !panel,
            section: false,
            panel,
            dock: false,
            size: code::SentSize::default(),
            preview: None,
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            file: None,
            editing: Editing::Inactive,
            fields_dirty: false,
            local_revision: 0,
            disk: None,
            frozen: None,
            checkpoint: None,
            state: PageState::Starting,
            scroll: 0.0,
            focus: None,
            inputs: Vec::new(),
            live: 0,
            field_bytes: 0,
            view: PageView::default(),
            controls: Controls::default(),
        }
    }

    /// 页面是否停靠在侧栏、面板或终端停靠栏中，而不在编辑区的标签里。
    pub(crate) fn docked(&self) -> bool {
        self.sidebar || self.section || self.panel || self.dock
    }

    /// 新内容须保留正在组字的输入框、输入类型和可见性。
    pub(super) fn keeps_input(
        &self,
        tree: &PageTree,
        removal: Option<&(String, usize, usize, bool)>,
    ) -> bool {
        let shifted = removal.map(|r| self.view.after_removal(r));
        let Some(id) = self.focus.as_deref() else {
            return false;
        };
        matches!(tree.visible(id, shifted.as_ref().unwrap_or(&self.view)).map(|node| &node.kind),
            Some(NodeKind::Input { caption, .. }) if !caption.disabled)
            && self
                .inputs
                .iter()
                .find(|field| field.id == id)
                .is_some_and(|field| field.compatible(tree))
    }

    /// 事件是否修改持久内容。
    pub(super) fn edits(&self, event: &PageEvent) -> bool {
        match event {
            PageEvent::Input { id, value } => value.applies() && self.editing.persists(id, true),
            PageEvent::Activate(id)
            | PageEvent::ViewClick(id, _)
            | PageEvent::Click(id)
            | PageEvent::ClickItem { id, .. }
            | PageEvent::Expand { id, .. }
            | PageEvent::Submit { id, .. } => self.editing.persists(id, false),
            PageEvent::Change { id, .. } => self.editing.control(id, self.widget(id)),
            _ => false,
        }
    }

    /// 页面内容是否只由本窗口保留。
    pub(super) fn detached(&self) -> bool {
        matches!(self.editing, Editing::Detached(_))
    }

    pub(super) fn recoverable(&self) -> bool {
        matches!(&self.editing, Editing::Detached(ink) if ink.is_some() || self.checkpoint.is_some())
    }

    /// 只在用户打开恢复内容时合并两份快照。
    pub(in crate::app) fn recovery_text(&self) -> Option<String> {
        let Editing::Detached(ink) = &self.editing else {
            return None;
        };
        match (self.checkpoint.as_deref(), ink.as_deref()) {
            (Some(fields), Some(ink)) => Some(format!("{fields}\n{ink}")),
            (fields, ink) => fields.or(ink).map(str::to_owned),
        }
    }

    fn live_chars(&self) -> usize {
        self.live
    }

    fn static_chars(&self) -> usize {
        match &self.state {
            PageState::Ready(tree) => tree.text_usage().0,
            _ => 0,
        }
    }

    /// 先按同步规则计算将保留的输入，超额时仍允许缩减内容。
    pub(super) fn field_budget(&self, tree: &PageTree, window: usize) -> Option<usize> {
        let (fixed, mut next) = tree.text_usage();
        let old = self.live_chars();
        for field in &self.inputs {
            if matches!(tree.find(&field.id).map(|n| &n.kind),
                Some(NodeKind::Input { language, .. }) if field.language.is_some() == language.is_some())
            {
                next = next - tree.initial_chars(&field.id) + field.count();
            }
        }
        let total = window - old + next;
        (fixed + next <= MAX_PAGE_TEXT.max(self.static_chars() + old)
            && total <= WINDOW_FIELD_CHARS.max(window))
        .then_some(total)
    }

    /// 把普通输入框 `id` 的文字换成 `value`，尚未发出的改动作废。单行输入框中的换行变为
    /// 空格。找不到普通输入框时返回空，超出文字限额时返回假。
    pub(crate) fn set_input(
        &mut self,
        id: &str,
        value: &Arc<String>,
        single: &Arc<String>,
        window: &mut usize,
        room: usize,
    ) -> Option<bool> {
        let page = self.static_chars() + self.live_chars();
        let input = self
            .inputs
            .iter_mut()
            .find(|input| input.id == id && input.language.is_none())?;
        let input = &mut **input;
        let chars = value.chars().count();
        if chars > input.chars
            && (page - input.chars + chars > MAX_PAGE_TEXT
                || *window - input.chars + chars > WINDOW_FIELD_CHARS
                || chars - input.chars > room)
        {
            return Some(false);
        }
        *window = *window - input.chars + chars;
        self.live = self.live - input.chars + chars;
        input.chars = chars;
        let text = if input.field.is_multiline() {
            self.view.geometry += 1;
            self.view.revision += 1;
            value
        } else {
            single
        };
        input.field.set_shared(text.clone());
        input.edited();
        input.changed = false;
        input.local = false;
        Some(true)
    }

    /// 键盘焦点所在的输入框，焦点不在输入框上时返回 `None`。
    pub(crate) fn focused_input(&mut self) -> Option<&mut PageField> {
        if !matches!(self.state, PageState::Ready(_)) {
            return None;
        }
        let focus = self.focus.as_deref()?;
        self.inputs
            .iter_mut()
            .find(|input| input.id == focus && !input.disabled)
            .map(|s| &mut **s)
    }

    /// 键盘焦点所在的输入框是否为回车提交的多行输入框。
    pub(crate) fn enter_submits(&self) -> bool {
        let (PageState::Ready(tree), Some(focus)) = (&self.state, self.focus.as_deref()) else {
            return false;
        };
        matches!(
            tree.find(focus).map(|node| &node.kind),
            Some(NodeKind::Input {
                enter_submits: true,
                ..
            })
        )
    }

    /// 只向仍然显示且允许接收本次操作的节点投递。
    pub(super) fn accepts_files(&self, id: &str, paste: bool) -> bool {
        let PageState::Ready(tree) = &self.state else {
            return false;
        };
        match tree.visible(id, &self.view).map(|node| &node.kind) {
            Some(NodeKind::Input {
                images: true,
                caption,
                ..
            }) => !caption.disabled,
            Some(NodeKind::Box { drop: true, .. }) => !paste,
            _ => false,
        }
    }

    /// 键盘焦点所在的输入框是否声明了按键 `name`，由插件自行处理。
    pub(crate) fn declares_key(&self, name: &str) -> bool {
        let (PageState::Ready(tree), Some(focus)) = (&self.state, self.focus.as_deref()) else {
            return false;
        };
        matches!(
            tree.find(focus).map(|node| &node.kind),
            Some(NodeKind::Input { keys, .. }) if keys.has(name)
        )
    }

    /// 焦点键为 `key` 的节点激活时所做的事，它不是显示出来的可聚焦节点时返回 `None`。
    pub(crate) fn action_of(&self, key: &str) -> Option<PageAction> {
        let PageState::Ready(tree) = &self.state else {
            return None;
        };
        if !key.starts_with(URL_KEY) {
            let id = if tree.contains(key) {
                key
            } else {
                key.strip_suffix(controls::HIGH)?
            };
            let node = tree.visible(id, &self.view)?;
            return match &node.kind {
                NodeKind::Control(caption, widget)
                    if !caption.disabled && (id == key || widget.range()) =>
                {
                    Some(PageAction::Control)
                }
                NodeKind::Button {
                    disabled: false, ..
                }
                | NodeKind::Link { url: None, .. }
                    if id == key =>
                {
                    Some(PageAction::Click(id.into()))
                }
                NodeKind::Input { caption, .. } if !caption.disabled && id == key => {
                    Some(PageAction::Field)
                }
                NodeKind::Tabs { .. } if id == key => Some(PageAction::Tabs),
                NodeKind::Tree(_) if id == key => Some(PageAction::Tree),
                NodeKind::Anim(_) if id == key => Some(PageAction::Anim),
                NodeKind::Canvas(_) if id == key => Some(PageAction::Canvas),
                kind if id == key && kind.activatable() => Some(PageAction::Activate),
                _ => None,
            };
        }
        self.stops(Some(key)).pop().map(|(_, action)| action)
    }
}

/// 同一进程下的标签和内嵌图片用量，共用同一棵树时只计一次。
#[derive(Default, Debug)]
struct Directory {
    usage: code::assets::Usage,
    tabs: HashMap<String, BTreeSet<u64>>,
    trees: HashMap<u64, usize>,
    frozen: HashMap<u64, usize>,
    bytes: usize,
}

impl Directory {
    fn retain_assets(&mut self, assets: &code::assets::Assets) {
        let count = self.frozen.entry(assets.revision()).or_default();
        if *count == 0 {
            self.bytes += assets.bytes();
        }
        *count += 1;
    }
    fn release_assets(&mut self, assets: &code::assets::Assets) -> usize {
        if let Some(count) = self.frozen.get_mut(&assets.revision()) {
            *count -= 1;
            if *count == 0 {
                self.frozen.remove(&assets.revision());
                self.bytes -= assets.bytes();
                return assets.bytes();
            }
        }
        0
    }

    fn attach(&mut self, state: &PageState, active: bool) {
        if active && let PageState::Ready(tree) = state {
            self.usage.change(tree, true);
        }
        if let PageState::Ready(tree) = state
            && tree.image_bytes() != 0
        {
            let count = self.trees.entry(tree.revision).or_default();
            if *count == 0 {
                self.bytes += tree.image_bytes();
            }
            *count += 1;
        }
    }

    fn detach(&mut self, state: &PageState, active: bool) {
        if active && let PageState::Ready(tree) = state {
            self.usage.change(tree, false);
        }
        if let PageState::Ready(tree) = state
            && let Some(count) = self.trees.get_mut(&tree.revision)
        {
            *count -= 1;
            if *count == 0 {
                self.trees.remove(&tree.revision);
                self.bytes -= tree.image_bytes();
            }
        }
    }
}

/// 窗口中打开的全部插件页面。
#[derive(Debug, Default)]
pub(crate) struct PluginPages {
    pages: Vec<PluginPage>,
    focus_owner: Option<DocumentId>,
    pub(super) freezing: Vec<code::assets::Freezing>,
    /// 当前窗口各标签所保留的输入文字总量。
    pub(super) field_chars: usize,
    /// 页面树与输入结构共用的窗口额度。
    pub(super) storage: retained::Storage,
    positions: HashMap<DocumentId, usize>,
    directory: HashMap<String, Directory>,
    edited: HashSet<DocumentId>,
    queued: HashMap<(DocumentId, Arc<str>, &'static str), usize>,
    /// 文件索引随页面增减，分块请求不遍历其他标签。
    files: BTreeMap<String, BTreeMap<PathBuf, std::collections::BTreeSet<u64>>>,
    /// 是否有输入框或控件的改动尚未发出，见 [`PageField::changed`] 和
    /// [`PluginPages::queue_change`]。
    pub pending: bool,
    /// 最近获得键盘输入的页面输入框所在的页面，侧栏页面据此与当前标签中的页面区分。
    pub typing: Option<DocumentId>,
    /// 最近一次操作是页面上的按键而不是鼠标按下，只有这时绘制焦点环。
    pub(crate) keyboard: bool,
    /// 上次操作的页面、所在窗格和进入该页面的时刻。
    pub(super) interaction: Option<(
        DocumentId,
        Option<winc_editor::panes::PaneId>,
        std::time::Instant,
    )>,
    /// 同一次放下、尚未发出的文件：页面、节点标识和各文件。
    pub(crate) drops: Option<(DocumentId, Arc<str>, Vec<PathBuf>)>,
    /// 最近告知进程的控件焦点。
    pub(super) reported: Option<(DocumentId, Arc<str>)>,
    /// 按声明顺序排列的侧栏视图和各视图的页面。
    pub(super) sidebar_views: Vec<winc_layout::SidebarView>,
    /// 编辑区右边的面板。
    pub(super) panel: super::panel::PanelState,
    /// 按视图序号查找插件标识和页面声明。
    pub(super) views: std::collections::HashMap<u32, (String, code::CodePage)>,
    /// 下一个新侧栏页面的视图序号。
    pub(super) next_view: u32,
    /// 尚未发出的控件改动：（标签，控件标识，属性，值），同一控件的同一属性只留最新的值。
    changes: Vec<(DocumentId, Arc<str>, &'static str, Json)>,
}

/// 尚未发出的一项控件改动：（标签，插件，页面，事件）。
pub(crate) type PendingChange = (DocumentId, String, String, PageEvent);

impl PluginPages {
    /// 限制本窗口同时保留的页面和恢复副本总数。
    pub(super) fn full(&self) -> bool {
        self.pages.len() >= code::MAX_PAGES
    }

    /// 登记页面，恢复的标签沿用原编号，按编号插入。
    pub(super) fn register_tab(
        &mut self,
        doc: DocumentId,
        plugin: &str,
        page: &str,
        file: Option<&Path>,
    ) {
        if let Some(file) = file {
            self.files
                .entry(plugin.to_owned())
                .or_default()
                .entry(file.to_owned())
                .or_default()
                .insert(doc.0);
        }
        self.directory
            .entry(plugin.into())
            .or_default()
            .tabs
            .entry(page.into())
            .or_default()
            .insert(doc.0);
        let index = self.pages.partition_point(|open| open.doc.0 < doc.0);
        self.pages.insert(
            index,
            PluginPage {
                doc,
                sidebar: false,
                section: false,
                panel: false,
                dock: false,
                size: code::SentSize::default(),
                preview: None,
                plugin: plugin.to_owned(),
                page: page.to_owned(),
                file: file.map(Path::to_path_buf),
                editing: Editing::Inactive,
                fields_dirty: false,
                local_revision: 0,
                disk: file.map(|_| DiskVersion::default()),
                frozen: None,
                checkpoint: None,
                state: PageState::Starting,
                scroll: 0.0,
                focus: None,
                inputs: Vec::new(),
                live: 0,
                field_bytes: 0,
                view: PageView::default(),
                controls: Controls::default(),
            },
        );
        self.reindex(index);
    }

    fn reindex(&mut self, from: usize) {
        for (i, page) in self.pages.iter().enumerate().skip(from) {
            self.positions.insert(page.doc, i);
        }
    }

    /// 记下标签 `doc` 中控件 `id` 的属性 `property` 改为 `value`，留待合并发送。
    pub(crate) fn queue_change(
        &mut self,
        doc: DocumentId,
        id: Arc<str>,
        property: &'static str,
        value: Json,
    ) {
        let position = self
            .queued
            .entry((doc, id.clone(), property))
            .or_insert(self.changes.len());
        if let Some(change) = self.changes.get_mut(*position) {
            change.3 = value;
        } else {
            self.changes.push((doc, id, property, value));
        }
        self.pending = true;
    }

    /// 只取出指定标签的文字输入，控件拖动仍按帧合并。
    pub(super) fn field_events(&mut self, doc: DocumentId) -> Vec<PageEvent> {
        let mut events = Vec::new();
        if !self.pending {
            return events;
        }
        self.edited.remove(&doc);
        if let Some(page) = self.get_mut(doc) {
            for input in page.active_inputs() {
                if std::mem::take(&mut input.changed) {
                    events.push(PageEvent::Input {
                        id: input.id.clone(),
                        value: input.field.field_value(),
                    });
                }
            }
        }
        self.pending = !self.edited.is_empty() || !self.changes.is_empty();
        events
    }

    /// 只取出即将关闭的页面上的事件，其他页面继续合并。
    pub(super) fn closing_events(&mut self, doc: DocumentId) -> Vec<PageEvent> {
        let mut events = self.field_events(doc);
        if self.changes.is_empty() {
            return events;
        }
        self.changes.retain(|(owner, id, property, value)| {
            if *owner != doc {
                return true;
            }
            events.push(PageEvent::Change {
                id: id.to_string(),
                property,
                value: value.clone(),
            });
            false
        });
        self.queued.clear();
        self.queued.extend(
            self.changes
                .iter()
                .enumerate()
                .map(|(i, (doc, id, property, _))| ((*doc, id.clone(), *property), i)),
        );
        events
    }

    /// 取出尚未发出的控件改动，标签已关闭的改动被丢弃。
    pub(crate) fn take_value_changes(&mut self) -> Vec<PendingChange> {
        self.pending = !self.edited.is_empty();
        self.queued.clear();
        let changes = std::mem::take(&mut self.changes);
        (changes.into_iter())
            .filter_map(|(doc, id, property, value)| {
                let page = self.get(doc)?;
                let event = PageEvent::Change {
                    id: id.to_string(),
                    property,
                    value,
                };
                Some((doc, page.plugin.clone(), page.page.clone(), event))
            })
            .collect()
    }

    /// 取出各页面输入框尚未发出的改动：（标签，插件，页面，输入框标识，文字）。
    pub(crate) fn take_changes(
        &mut self,
    ) -> Vec<(DocumentId, String, String, String, crate::field::FieldValue)> {
        self.pending = !self.changes.is_empty();
        let mut changes = Vec::new();
        for doc in self.edited.drain() {
            let Some(page) = self
                .positions
                .get(&doc)
                .and_then(|&i| self.pages.get_mut(i))
            else {
                continue;
            };
            for input in page
                .inputs
                .iter_mut()
                .filter_map(Slot::active_mut)
                .filter(|input| input.changed)
            {
                input.changed = false;
                let text = input.field.field_value();
                changes.push((
                    page.doc,
                    page.plugin.clone(),
                    page.page.clone(),
                    input.id.clone(),
                    text,
                ));
            }
        }
        changes
    }

    pub(super) fn removed(&mut self, doc: DocumentId, removal: &(String, usize, usize, bool)) {
        for (target, group, property, value) in &mut self.changes {
            if *target == doc && *property == "selected" && **group == removal.0 {
                remap_selection(value, removal);
            }
        }
    }

    /// 登记有文字变化的页面。
    pub(super) fn field_changed(&mut self, doc: DocumentId, old: usize, new: usize) {
        self.field_chars = self.field_chars - old + new;
        if let Some(page) = self.get_mut(doc) {
            page.live = page.live - old + new;
        }
        self.edited.insert(doc);
        self.pending = true;
    }

    /// 广播在开始时固定编号上界，分批读取后续标签。
    pub(super) fn tabs(&self, plugin: &str, page: &str) -> Option<&BTreeSet<u64>> {
        self.directory.get(plugin)?.tabs.get(page)
    }

    /// 各批次共用节点和图片名称的处理限额。
    pub(super) fn advance_assets(&mut self, plugin: &str, spent: &mut usize) -> bool {
        self.directory
            .get_mut(plugin)
            .is_none_or(|dir| dir.usage.advance(spent))
    }

    /// 当前进程的图片引用和清理顺序。
    pub(super) fn asset_usage(&mut self, plugin: &str) -> &mut code::assets::Usage {
        &mut self.directory.entry(plugin.to_owned()).or_default().usage
    }

    /// 进程退出时一次取走该进程的名称索引，保留页面和图片字节记录。
    pub(super) fn release_assets(&mut self, plugin: &str) -> Option<code::assets::Usage> {
        let dir = self.directory.get_mut(plugin)?;
        if !dir.tabs.is_empty() {
            return Some(std::mem::take(&mut dir.usage));
        }
        Some(self.directory.remove(plugin)?.usage)
    }

    /// 当前保留的内嵌图片和冻结图片库占用的字节数。
    pub(super) fn retained_bytes(&self, plugin: &str) -> usize {
        self.directory.get(plugin).map_or(0, |dir| dir.bytes)
    }

    /// 同一棵树持有的图片只在最后一个标签替换时释放。
    pub(super) fn references(&self, plugin: &str, revision: u64) -> usize {
        self.directory
            .get(plugin)
            .and_then(|d| d.trees.get(&revision))
            .copied()
            .unwrap_or(0)
    }

    /// 切换页面内容时同步图片用量。
    pub(super) fn install(
        &mut self,
        doc: DocumentId,
        state: PageState,
        change: Option<(&str, Option<&str>)>,
    ) -> Option<&mut PluginPage> {
        let at = self.index(doc)?;
        let page = &mut self.pages[at];
        let dir = self.directory.get_mut(&page.plugin)?;
        let full = !page.detached() && change.is_none();
        if let Some((removed, added)) = change
            && !page.detached()
        {
            if let PageState::Ready(new) = &state
                && let Some(node) = added.and_then(|id| new.find(id))
            {
                dir.usage.visit(node, true);
            }
            if let PageState::Ready(old) = &page.state
                && let Some(node) = old.find(removed)
            {
                dir.usage.visit(node, false);
            }
        }
        dir.attach(&state, full);
        dir.detach(&page.state, full);
        if let Some(selection) = &mut page.view.selection {
            let keep = match (&page.state, &state) {
                (PageState::Ready(old), PageState::Ready(new)) => {
                    TextTarget::refresh(&mut selection.target, old, new)
                }
                _ => false,
            };
            if !keep {
                page.view.selection = None;
            }
        }
        page.view.clear_focus_index();
        self.storage.detach(&page.state);
        self.storage.attach(&state);
        self.storage.bytes -= page.field_bytes;
        page.field_bytes = match &state {
            PageState::Ready(tree) => tree.input_bytes(),
            _ => 0,
        };
        self.storage.bytes += page.field_bytes;
        self.storage
            .retire(std::mem::replace(&mut page.state, state));
        Some(page)
    }

    /// 同一次运行的图片库只计费一次，最后一个引用关闭时释放。
    pub(super) fn freeze(&mut self, doc: DocumentId, assets: Arc<code::assets::Assets>) {
        let Some(at) = self.index(doc) else { return };
        let page = &mut self.pages[at];
        let dir = self.directory.entry(page.plugin.clone()).or_default();
        if let Some(old) = page.frozen.take() {
            self.storage.bytes -= dir.release_assets(&old);
        }
        if !dir.frozen.contains_key(&assets.revision()) {
            self.storage.bytes += assets.bytes();
        }
        dir.retain_assets(&assets);
        page.frozen = Some(assets);
    }
    /// 同一进程的全部活动页面停止时归还内嵌图片的字节。
    pub(super) fn release_states(&mut self, plugin: &str, states: Vec<PageState>) {
        if states.is_empty() {
            return;
        }
        if let Some(dir) = self.directory.get_mut(plugin) {
            for old in &states {
                dir.detach(old, false);
                self.storage.detach(old);
            }
            winc_editor::background::spawn(move || drop(states));
        }
    }

    /// 文件路径改变时只重建路径索引。
    pub(super) fn index_files(&mut self) {
        self.files.clear();
        for page in &self.pages {
            if let Some(file) = &page.file {
                self.files
                    .entry(page.plugin.clone())
                    .or_default()
                    .entry(file.clone())
                    .or_default()
                    .insert(page.doc.0);
            }
        }
    }

    /// 未指定标签时只能为唯一的文件页面记录读取版本。
    pub(super) fn unique_file(&self, plugin: &str, file: &Path) -> bool {
        self.files
            .get(plugin)
            .and_then(|files| files.get(file))
            .is_none_or(|tabs| tabs.len() == 1)
    }

    /// 按发起请求的进程和文件位置查找页面。
    pub(super) fn file_page(&self, plugin: &str, file: &Path) -> Option<&PluginPage> {
        self.get(DocumentId(*self.files.get(plugin)?.get(file)?.first()?))
    }

    /// 停用模块时只保留脱离进程的页面。
    pub(super) fn detached_pages(self) -> Option<Self> {
        let pages: Vec<_> = self
            .pages
            .into_iter()
            .filter(PluginPage::detached)
            .collect();
        (!pages.is_empty()).then(|| {
            let mut kept = Self {
                pages,
                freezing: self.freezing,
                ..Self::default()
            };
            kept.reindex(0);
            for page in &kept.pages {
                kept.field_chars += page.live_chars();
                kept.storage.attach(&page.state);
                kept.storage.bytes += page.field_bytes;
                let dir = kept.directory.entry(page.plugin.clone()).or_default();
                dir.tabs
                    .entry(page.page.clone())
                    .or_default()
                    .insert(page.doc.0);
                dir.attach(&page.state, false);
                if let Some(assets) = &page.frozen {
                    if !dir.frozen.contains_key(&assets.revision()) {
                        kept.storage.bytes += assets.bytes();
                    }
                    dir.retain_assets(assets);
                }
            }
            kept.index_files();
            kept
        })
    }

    /// 依次返回打开着的全部页面。
    pub(crate) fn iter(&self) -> impl Iterator<Item = &PluginPage> {
        self.pages.iter()
    }

    /// 依次返回打开着的全部页面，可修改。
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut PluginPage> {
        self.pages.iter_mut()
    }

    /// 标签和侧栏页面都按文档标识的分配顺序追加。
    fn index(&self, doc: DocumentId) -> Option<usize> {
        self.positions.get(&doc).copied()
    }

    /// 返回标签 `doc` 中的页面。
    pub(crate) fn get(&self, doc: DocumentId) -> Option<&PluginPage> {
        self.pages.get(self.index(doc)?)
    }

    /// 返回标签 `doc` 中的页面，可修改。
    pub(crate) fn get_mut(&mut self, doc: DocumentId) -> Option<&mut PluginPage> {
        let index = self.index(doc)?;
        self.pages.get_mut(index)
    }

    /// 返回插件 `plugin` 的页面 `page` 显示文件 `file` 的标签，`file` 为 `None` 时返回不显示
    /// 文件的那个标签。
    pub(crate) fn find(&self, plugin: &str, page: &str, file: Option<&Path>) -> Option<DocumentId> {
        (self.pages.iter())
            .find(|open| {
                !open.docked()
                    && open.preview.is_none()
                    && open.plugin == plugin
                    && open.page == page
                    && open.file.as_deref() == file
            })
            .map(|open| open.doc)
    }

    /// 返回插件 `plugin` 的页面 `page` 最先打开的标签。
    #[cfg(test)]
    pub(crate) fn first_of(&self, plugin: &str, page: &str) -> Option<DocumentId> {
        (self.pages.iter())
            .find(|open| open.plugin == plugin && open.page == page)
            .map(|open| open.doc)
    }

    /// 返回插件 `plugin` 打开着的全部页面，可修改。
    pub(crate) fn of_plugin_mut<'a>(
        &'a mut self,
        plugin: &'a str,
    ) -> impl Iterator<Item = &'a mut PluginPage> + 'a {
        self.pages
            .iter_mut()
            .filter(move |page| page.plugin == plugin && !page.detached())
    }

    /// 按插件索引访问页面，包含已脱离进程但仍持有内容的标签。
    pub(super) fn of_plugin(&self, plugin: &str) -> impl Iterator<Item = &PluginPage> {
        self.directory
            .get(plugin)
            .into_iter()
            .flat_map(|d| d.tabs.values().flatten())
            .filter_map(|&id| self.get(DocumentId(id)))
    }

    /// 插件 `plugin` 是否还有打开着的页面。
    pub(crate) fn any_of(&self, plugin: &str) -> bool {
        self.of_plugin(plugin).any(|page| !page.detached())
    }

    /// 只保留最近使用的焦点索引。
    pub(super) fn next_focus(
        &mut self,
        doc: DocumentId,
        back: bool,
    ) -> Option<(String, bool, bool)> {
        if let Some(old) = self.focus_owner.replace(doc)
            && old != doc
            && let Some(page) = self.get_mut(old)
        {
            page.view.clear_focus_index();
        }
        let result = self.get_mut(doc)?.focus_stops(back);
        if self.get(doc)?.view.focus_bytes() > self.field_room_without_focus() {
            self.get_mut(doc)?.view.clear_focus_index();
        }
        result
    }
    /// 去掉标签并在后台释放页面树。
    pub(crate) fn remove(&mut self, doc: DocumentId) -> Option<PluginPage> {
        let at = self.positions.remove(&doc)?;
        let mut removed = self.pages.remove(at);
        self.field_chars -= removed.live_chars();
        self.storage.detach(&removed.state);
        self.storage.bytes -= removed.field_bytes;
        self.reindex(at);
        self.edited.remove(&doc);
        if let Some(dir) = self.directory.get_mut(&removed.plugin) {
            dir.detach(&removed.state, !removed.detached());
            if let Some(assets) = &removed.frozen {
                self.storage.bytes -= dir.release_assets(assets);
            }
            if let Some(ids) = dir.tabs.get_mut(&removed.page) {
                ids.remove(&doc.0);
                if ids.is_empty() {
                    dir.tabs.remove(&removed.page);
                }
            }
            if dir.tabs.is_empty()
                && let Some(directory) = self.directory.remove(&removed.plugin)
            {
                winc_editor::background::spawn(move || drop(directory));
            }
        }
        if let Some(path) = &removed.file
            && let Some(files) = self.files.get_mut(&removed.plugin)
            && let Some(ids) = files.get_mut(path)
        {
            ids.remove(&doc.0);
            if ids.is_empty() {
                files.remove(path);
            }
            if files.is_empty() {
                self.files.remove(&removed.plugin);
            }
        }
        self.storage
            .retire(std::mem::replace(&mut removed.state, PageState::Starting));
        Some(removed)
    }

    /// 加入侧栏或面板页面 `page`。
    pub(crate) fn push_docked(&mut self, page: PluginPage) {
        self.positions.insert(page.doc, self.pages.len());
        let dir = self.directory.entry(page.plugin.clone()).or_default();
        dir.tabs
            .entry(page.page.clone())
            .or_default()
            .insert(page.doc.0);
        dir.attach(&page.state, !page.detached());
        self.pages.push(page);
    }

    /// 插件 `plugin` 的侧栏或面板页面 `page` 的标识，尚未显示过时为 `None`。
    pub(crate) fn docked(&self, plugin: &str, page: &str) -> Option<DocumentId> {
        self.directory
            .get(plugin)?
            .tabs
            .get(page)?
            .iter()
            .copied()
            .map(DocumentId)
            .find(|&doc| self.get(doc).is_some_and(PluginPage::docked))
    }

    /// 侧栏页面当前登记的视图序号。
    pub(super) fn view_of(&self, plugin: &str, page: &str) -> Option<u32> {
        self.views
            .iter()
            .find_map(|(&id, (owner, spec))| (owner == plugin && spec.id == page).then_some(id))
    }
}

impl App {
    /// 返回标签 `doc` 中的插件页面。
    pub(crate) fn plugin_page(&self, doc: DocumentId) -> Option<&PluginPage> {
        self.plugins.as_ref()?.pages.get(doc)
    }

    /// 返回第 `index` 个标签在名字旁标注的小字，只有另有同名标签时才有：文件标签为区分所需的
    /// 上级目录，插件页面为所属插件的名称。
    pub(crate) fn tab_hint(&self, index: usize) -> Option<String> {
        let docs = self.editor.tabs();
        if let Some(folder) = crate::app::workspace::tab_names::tab_folder(docs, index) {
            return Some(folder);
        }
        let doc = docs.get(index)?;
        let page = self.plugin_page(doc.id)?;
        let name = doc.name();
        (docs
            .iter()
            .any(|other| other.id != doc.id && other.name() == name))
        .then(|| self.plugin_display_name(&page.plugin))
    }

    /// 返回标签 `doc` 中的插件页面，可修改。
    pub(crate) fn plugin_page_mut(&mut self, doc: DocumentId) -> Option<&mut PluginPage> {
        self.plugins.as_mut()?.pages.get_mut(doc)
    }

    /// 同 [`App::open_page_tab`]，打开不显示文件的页面。
    #[cfg(test)]
    pub(crate) fn open_plugin_page(
        &mut self,
        plugin: &str,
        page: &str,
        title: &str,
    ) -> Option<(DocumentId, bool)> {
        self.open_page_tab(plugin, page, None, title)
    }

    /// 打开插件 `plugin` 的页面 `page` 并切换过去，标签上显示 `title`，返回标签的文档标识和
    /// 是否新开了标签。`file` 为文件页面所示的文件（编辑器中的文档路径），每个文件一个标签，
    /// 为 `None` 时页面只有一个标签。
    ///
    /// 页面已经打开时切换到它所在的标签。新页面的状态为 [`PageState::Starting`]。插件功能
    /// 关闭时返回 `None`。
    pub(crate) fn open_page_tab(
        &mut self,
        plugin: &str,
        page: &str,
        file: Option<&Path>,
        title: &str,
    ) -> Option<(DocumentId, bool)> {
        let plugins = self.plugins.as_mut()?;
        let stale: Vec<_> = plugins
            .pages
            .iter()
            .filter(|open| {
                !open.docked()
                    && open.preview.is_none()
                    && self.editor.page_index(open.doc).is_none()
            })
            .map(|open| open.doc)
            .collect();
        for doc in stale {
            plugins.pages.remove(doc);
        }
        let existing = plugins.pages.find(plugin, page, file);
        self.close_settings();
        let (doc, opened) = match existing.and_then(|doc| Some((doc, self.editor.page_index(doc)?)))
        {
            Some((doc, index)) => {
                self.activate_tab(index);
                (doc, false)
            }
            None => {
                if self.plugins.as_ref()?.pages.full() {
                    self.notify(
                        NoticeKind::Error,
                        t!("plugin-page-limit", count = code::MAX_PAGES),
                    );
                    return None;
                }
                self.auto_save_active();
                let index = self.editor.open_page(title);
                let doc = self.editor.documents[index].id;
                let plugins = self.plugins.as_mut()?;
                plugins.pages.register_tab(doc, plugin, page, file);
                self.make_room_for_editor();
                (doc, true)
            }
        };
        self.set_focus(Focus::Editor);
        self.relayout();
        self.request_redraw();
        Some((doc, opened))
    }

    /// 去掉标签 `doc` 中的插件页面，并告诉插件页面已关闭。插件打开的差异标签同样告诉插件。
    /// 两者都不是时不做什么。
    pub(crate) fn forget_plugin_page(&mut self, doc: DocumentId) {
        self.code_diff_closed(doc);
        self.release_document_views(doc);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(page) = plugins.pages.get(doc) else {
            return;
        };
        let (plugin, name) = (page.plugin.clone(), page.page.clone());
        self.clear_page_target(doc);
        let events = self.closing_page_events(&plugin, doc);
        if self
            .plugins
            .as_ref()
            .is_some_and(|p| p.pages.typing == Some(doc))
        {
            if let Some(plugins) = self.plugins.as_mut() {
                plugins.pages.typing = None;
            }
            self.leave_page_field(doc);
        }
        for event in events {
            self.page_tab_event(&plugin, &name, Some(doc), event);
        }
        let Some(page) = self.plugins.as_mut().and_then(|p| {
            p.timers.take_players(doc);
            self.preview
                .pages
                .retire(doc, |bytes, layout| p.pages.storage.release(bytes, layout));
            p.pages.remove(doc)
        }) else {
            return;
        };
        if !page.detached() {
            self.page_tab_event(&page.plugin, &page.page, Some(doc), PageEvent::Closed);
        } else if !self.plugins_enabled()
            && self
                .plugins
                .as_ref()
                .is_some_and(|p| p.pages.pages.is_empty())
        {
            self.plugins = None;
        }
    }

    /// 标签 `doc` 中的文件页面所示的文件，不是文件页面时为 `None`。
    pub(crate) fn plugin_page_file(&self, doc: DocumentId) -> Option<&Path> {
        self.plugin_page(doc)?.file.as_deref()
    }
}
