//! 光标和鼠标处的语言服务器说明与图片预览，共用悬停提示的停留时间。

use std::ops::Range;
use std::sync::mpsc;
use std::time::Instant;

use winc_core::{Lines, Selection};
use winc_lsp::{Hover, Markup, MarkupKind, PositionEncoding, Request};
use winc_preview::image::{self, Pixels};
use winc_preview::markdown::{Block, IMAGE_MARK, Inline};

use super::features::{Feature, Lane};
use super::tip::{TextMap, TipCard};
use super::*;

/// 说明卡片的查询位置和版本。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    /// 说明所属的文档。
    doc: DocumentId,
    /// 说明对应的文本版本。
    revision: u64,
    /// 卡片所附的字符位置。
    at: usize,
    /// 鼠标触发时所指名字或链接的字符范围（含终点），由命令触发时为 `None`。
    word: Option<(usize, usize)>,
}

/// 每次悬停使用独立的接收端，收起卡片后不再接收或保留该图片；读取失败时发送 `None`。
enum HoverImage {
    Loading(mpsc::Receiver<Option<Pixels>>),
    Ready(Pixels),
}

/// 悬停说明的计时及可见结果。
#[derive(Default)]
pub(super) struct HoverState {
    /// 各服务器的应答，顺序与文档中的服务器一致。
    answers: Vec<Answer>,
    /// 最近一次在正文中的鼠标位置。
    point: Option<(f32, f32)>,
    /// 鼠标停稳后发起查询的时间。
    due: Option<Instant>,
    /// 查询或卡片当前附着的位置。
    anchor: Option<Anchor>,
    /// 当前链接的图片，加载期间不显示卡片。
    image: Option<HoverImage>,
    /// 服务器返回的行及其字体类型。
    lines: Vec<HoverLine>,
    /// 已缓存说明所属文档、版本、查询位置和显示位置。
    cached: Option<(DocumentId, u64, usize, usize)>,
    /// 内联提示所属的服务器，同一位置上名字的说明须另行查询。
    inlay: Option<u64>,
    /// 当前卡片显示的是插件命令的输出时，为命令启动时的选区，卡片依据它判断选区是否移动过。
    command: Option<Selection>,
}

/// 一次服务器运行在当前查询中的应答。
struct Answer {
    wake: u64,
    display: usize,
    /// 尚未应答时为 `None`，空应答为没有行的列表。
    lines: Option<Vec<HoverLine>>,
    /// 该应答在合并后的行列表中的结束位置，不含此位置。
    end: usize,
}

impl HoverState {
    /// 只显示每段文字的第一份应答，保留重复项供前面的服务器退出后使用。
    fn merge(&mut self) {
        self.lines.clear();
        for i in 0..self.answers.len() {
            let (earlier, rest) = self.answers.split_at_mut(i);
            let answer = &mut rest[0];
            if let Some(lines) = &answer.lines
                && !lines.is_empty()
                && !earlier
                    .iter()
                    .filter_map(|a| a.lines.as_ref())
                    .any(|other| other == lines)
            {
                if self.lines.is_empty()
                    && let Some((_, _, _, display)) = &mut self.cached
                {
                    *display = answer.display;
                }
                self.lines.extend_from_slice(lines);
            }
            answer.end = self.lines.len();
        }
    }

    /// 返回链接所在行的来源，供打开文件时沿用对应的服务器。
    pub(super) fn source(&self, line: usize) -> Option<u64> {
        self.inlay
            .or_else(|| self.answers.iter().find(|a| line < a.end).map(|a| a.wake))
    }
}

/// 语言服务器说明行的显示类别。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum HoverKind {
    /// 普通正文行。
    Text,
    /// 代码块中的一行，记录可选的语言标识以及是否为该代码块的首行。
    Code {
        /// 代码块围栏声明的语言名称。
        lang: Option<String>,
        /// 是否为当前代码块的第一行。
        first: bool,
    },
    /// 主题分隔线。
    Rule,
}

/// 一行语言服务器说明。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct HoverLine {
    /// 去掉行内标记后的文字，分隔线时为空。
    pub(crate) text: String,
    /// 该行的显示类别。
    pub(crate) kind: HoverKind,
    /// 正文中可以打开的链接：在 `text` 中的字节范围及地址，按起点排列；代码行和分隔线为空。
    pub(crate) links: Vec<(Range<usize>, String)>,
}

impl HoverLine {
    /// 构造一行普通正文说明。
    pub(crate) fn text(text: String) -> Self {
        Self {
            text,
            kind: HoverKind::Text,
            links: Vec::new(),
        }
    }

    /// 构造一行代码说明。
    pub(crate) fn code(text: String, lang: Option<String>, first: bool) -> Self {
        Self {
            text,
            kind: HoverKind::Code { lang, first },
            links: Vec::new(),
        }
    }

    /// 构造一条分隔线。
    pub(crate) fn rule() -> Self {
        Self {
            text: String::new(),
            kind: HoverKind::Rule,
            links: Vec::new(),
        }
    }

    /// 判断该行是否为分隔线。
    pub(crate) fn is_rule(&self) -> bool {
        matches!(self.kind, HoverKind::Rule)
    }

    /// 在正文前加上 `prefix`（列表的编号或圆点），链接随之后移，之后截断到 [`LINE_CHARS`] 个字符。
    fn prefix(&mut self, prefix: &str) {
        self.text.insert_str(0, prefix);
        for (range, _) in &mut self.links {
            *range = range.start + prefix.len()..range.end + prefix.len();
        }
        self.clip();
    }

    /// 将正文截断到 [`LINE_CHARS`] 个字符以内，去掉截断后超出正文的链接部分。
    fn clip(&mut self) {
        if let Some((end, _)) = self.text.char_indices().nth(LINE_CHARS) {
            self.text.truncate(end);
            self.links.retain_mut(|(range, _)| {
                range.end = range.end.min(end);
                range.start < range.end
            });
        }
    }
}

/// 语言提示卡片排版后的一行。文字以所属说明行的序号和其中的字节范围表示。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TipRow {
    /// 普通正文行。
    Text {
        /// 所属说明行的序号。
        line: usize,
        /// 本段在说明行中的字节范围。
        bytes: Range<usize>,
    },
    /// 代码块中的一行。
    Code {
        /// 所属说明行的序号。
        line: usize,
        /// 本段在说明行中的字节范围。
        bytes: Range<usize>,
        /// 本段在说明行中的起始字符偏移，用于对齐整行的词法标记。
        offset: usize,
    },
    /// 水平分隔线。
    Rule,
}

/// 语言提示卡片除说明内容以外的排版条件。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TipKey {
    /// 字号（逻辑像素）。
    pub(crate) size: f32,
    /// 卡片的最大宽度（逻辑像素）。内容不受高度限制，超出卡片最大高度的部分在卡片内滚动。
    pub(crate) width: f32,
    /// 界面字体与等宽字体的上伸高度和字符宽度（逻辑像素），代表当前使用的字体。
    pub(crate) fonts: [f32; 4],
    /// 是否为签名帮助：首行代码不折行，首行之后的文字以次要颜色绘制。
    pub(crate) signature: bool,
    /// 是否强调活动参数。强调时首行不做词法着色。
    pub(crate) emphasis: bool,
    /// 没有围栏语言时使用的当前文档语言。
    pub(crate) fallback: Option<&'static str>,
}

/// 语言提示卡片的排版结果，说明内容与排版条件均未变化时跨帧复用；滚动只改变绘制的起点。
///
/// 颜色在绘制时按当前主题取得，主题不影响排版。
#[derive(Default)]
pub(crate) struct TipLayout {
    /// 排版所依据的说明行。
    pub(crate) lines: Vec<HoverLine>,
    /// 排版所依据的其余条件；尚未排版时为 `None`。
    pub(crate) key: Option<TipKey>,
    /// 说明内容的标识（`lines` 的哈希值），内容变化时改变；选区和滚动位置只对同一内容有效。
    pub(crate) stamp: u64,
    /// 折行后的各行。
    pub(crate) rows: Vec<TipRow>,
    /// 各行的上沿（逻辑像素，相对第一行的上沿），与 `rows` 一一对应。
    pub(crate) tops: Vec<f32>,
    /// 各行文字的位置，供选择、复制和点击链接使用；段落与 `lines` 一一对应。
    pub(crate) map: TextMap,
    /// 各说明行的词法标记，与 `lines` 按相同顺序；非代码行为空。
    pub(crate) tokens: Vec<Vec<winc_syntax::Token>>,
    /// 最宽一行的宽度（逻辑像素）。
    pub(crate) width: f32,
    /// 各行的总高度（逻辑像素）。
    pub(crate) height: f32,
}

impl TipLayout {
    /// 是否已按 `lines` 和 `key` 排版。
    pub(crate) fn matches(&self, lines: &[HoverLine], key: &TipKey) -> bool {
        self.key.as_ref() == Some(key) && self.lines == lines
    }

    /// 返回上沿在 `top` 到 `bottom`（逻辑像素，相对第一行的上沿）之间可见的行的序号范围。
    ///
    /// 包含 `top` 的一行也算可见。
    pub(crate) fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let start = self.tops.partition_point(|&y| y <= top).saturating_sub(1);
        let end = self.tops.partition_point(|&y| y < bottom);
        start..end.max(start)
    }
}

/// 每行最多保留的字符数（个，480）。
///
/// 长行由提示卡折行，限制源文本长度可以约束窗口线程上的测量和分配。
const LINE_CHARS: usize = 480;

/// 一次说明在解析和排版前保留的字节数（字节，32 KiB）。
///
/// 解析与逐字测量都在界面线程上进行，开销与字节数成正比。卡片最宽 700 逻辑像素
/// （`TOOLTIP_MAX_WIDTH`），一行约 100 个字符，32 KiB 约 330 行，远超卡片的最大高度；
/// 超出的部分不显示，末尾以「…」一行标明。
const MARKUP_BYTES: usize = 32 * 1024;

/// 查找名字时在所指字符两侧读取的字符数（字符，256）。
///
/// 覆盖常见标识符的长度，读取量不随行长增长；更长的名字在窗口边缘截断。
const NAME_WINDOW: usize = 256;

impl App {
    /// 供键位表调用，立即查找光标处的说明。
    pub(in crate::app) fn show_lsp_hover(&mut self) {
        if let Some((at, _)) = self.name_span().filter(|_| self.lsp_any(|caps| caps.hover)) {
            self.request_hover(at, None);
        }
    }

    /// 收起说明，并取消还未处理的悬停请求。
    pub(in crate::app) fn dismiss_lsp_hover(&mut self) {
        self.lsp.hover.command = None;
        self.lsp.hover.image = None;
        if self.lsp.hover.anchor.take().is_some() {
            self.cancel_lsp(Lane::Hover);
            self.request_redraw();
        }
    }

    /// 收起由指针触发的说明；由命令触发的说明附在光标处，保持显示。
    pub(in crate::app) fn dismiss_pointer_hover(&mut self) {
        if self.lsp.hover.anchor.is_some_and(|a| a.word.is_some()) {
            self.dismiss_lsp_hover();
        }
    }

    /// 鼠标停稳时预览图片或查询名字的说明，指针离开所指文字和卡片时收起。
    ///
    /// 指针在诊断卡片或说明卡片上时保留已有的说明，不重新查询：说明与诊断合并在诊断卡片中
    /// 显示，移入卡片后可以滚动和选择其中的文字。
    pub(super) fn lsp_hover_tick(&mut self, now: Instant, hover: bool) -> Option<Instant> {
        if matches!(self.pointer.hover, crate::app::Hover::LspDiagnostic(_))
            && self.lsp_in_pointer_card()
        {
            return None;
        }
        let in_card = self.lsp_tip_holds(TipCard::Hover);
        let point = self.hover_point().filter(|_| !in_card);
        if self.lsp.hover.anchor.is_some_and(|anchor| {
            (!in_card && anchor.word.is_some_and(|word| !self.on_word(point, word)))
                || !self
                    .editor
                    .active()
                    .is_some_and(|doc| doc.id == anchor.doc && doc.revision == anchor.revision)
        }) {
            self.dismiss_lsp_hover();
        }
        // 命令输出的卡片显示期间不发起新的悬停查询，以免卡片被取代。
        if self.lsp.hover.command.is_some() {
            self.lsp.hover.point = point;
            self.lsp.hover.due = None;
            return None;
        }

        if self.lsp.hover.point != point {
            self.lsp.hover.point = point;
            self.lsp.hover.due = point.map(|_| now + winc_theme::LSP_HOVER_DELAY);
        }
        let due = self.lsp.hover.due?;
        if now < due {
            return Some(due);
        }
        self.lsp.hover.due = None;
        let (x, y) = point?;
        if self.lsp.hover.image.is_some() || (hover && self.lsp_inlay_tip(x, y)) {
            return None;
        }
        let at = self.pos_under(x, y)?;
        if self.config.preview_images_on_hover == Some(true)
            && let Some((link, path)) = self.image_link_at(at)
        {
            self.dismiss_lsp_hover();
            self.lsp.hover.cached = None;
            self.lsp.hover.anchor = Some(Anchor {
                doc: link.doc,
                revision: link.revision,
                at,
                word: Some((link.from, link.to - 1)),
            });
            self.load_hover_image(&path);
            return None;
        }
        if !hover {
            return None;
        }
        let range = name_range(self.editor.active()?, at).filter(|range| range.contains(&at))?;
        self.request_hover(range.start, Some((range.start, range.end - 1)));
        None
    }

    /// 在后台读取文件并按显示大小绘制，只保留缩小后的像素。
    fn load_hover_image(&mut self, path: &Path) {
        let (sender, receiver) = mpsc::channel();
        self.lsp.hover.image = Some(HoverImage::Loading(receiver));
        let proxy = self.link.proxy.clone();
        let scale = self.frame.renderer.as_ref().map_or(1.0, |r| r.scale());
        let read = self.markdown_image_reader(path, "");
        let svg = image::is_svg(path).then(|| path.to_owned());
        winc_editor::background::spawn(move || {
            let pixels = (|| {
                // 位图读取器已检查文件类型和大小，直接读取文本的矢量图在此检查。
                if let Some(path) = svg
                    && !winc_backend::fs::metadata(path)
                        .is_ok_and(|m| m.is_file() && m.len <= image::FILE_MAX)
                {
                    return None;
                }
                let picture = read().ok()?;
                let (w, h) = (picture.width as f32, picture.height as f32);
                let ratio = (320.0 / w).min(240.0 / h).min(1.0 / picture.density as f32) * scale;
                Some(picture.render(
                    (w * ratio).round().max(1.0) as u32,
                    (h * ratio).round().max(1.0) as u32,
                ))
            })();
            if sender.send(pixels).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
    }

    /// 收下当前链接的图片；读取失败时清除加载态以恢复诊断等其他悬停提示。
    pub(in crate::app) fn poll_hover_image(&mut self) {
        let Some(HoverImage::Loading(receiver)) = &self.lsp.hover.image else {
            return;
        };
        match receiver.try_recv() {
            Ok(pixels) => self.lsp.hover.image = pixels.map(HoverImage::Ready),
            Err(mpsc::TryRecvError::Disconnected) => self.lsp.hover.image = None,
            Err(mpsc::TryRecvError::Empty) => return,
        }
        self.request_redraw();
    }

    /// 返回图片卡片的位置及已就绪的像素，等待图片时也占用悬停位置。
    pub(crate) fn hover_image(&self) -> Option<(usize, Option<&Pixels>)> {
        let image = self.lsp.hover.image.as_ref()?;
        let anchor = self.lsp.hover.anchor?;
        let doc = self.editor.active()?;
        if self.config.preview_images_on_hover != Some(true)
            || !self.cursor_inside()
            || (doc.id, doc.revision) != (anchor.doc, anchor.revision)
        {
            return None;
        }
        Some((
            anchor.at,
            match image {
                HoverImage::Loading(_) => None,
                HoverImage::Ready(pixels) => Some(pixels),
            },
        ))
    }

    /// 返回可以查询说明的鼠标位置：鼠标在窗口内、位于编辑区的文字区域且没有被浮层或面板
    /// 挡住，不要求键盘焦点在编辑区，没有拖动、对话框、设置浮层或快速打开面板。
    fn hover_point(&self) -> Option<(f32, f32)> {
        let mouse = self.mouse();
        (self.cursor_inside()
            && !self.dragging()
            && !self.modal_open()
            && !self.settings.open
            && !self.overlays.has_dialog()
            && !self.overlays.picker.open
            && self.layout.text.contains(mouse.0, mouse.1)
            && self.over_editor_text())
        .then_some(mouse)
    }

    /// 鼠标位置 `point` 是否落在名字 `word`（起点，终点）上；终点处也算在内。
    fn on_word(&self, point: Option<(f32, f32)>, (start, end): (usize, usize)) -> bool {
        point
            .and_then(|(x, y)| self.pos_under(x, y))
            .is_some_and(|at| (start..=end).contains(&at))
    }

    /// 将已经定位的名字交给服务器查询。
    fn request_hover(&mut self, at: usize, word: Option<(usize, usize)>) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let anchor = Anchor {
            doc: doc.id,
            revision: doc.revision,
            at,
            word,
        };
        if self.lsp.hover.anchor == Some(anchor) {
            return;
        }
        self.dismiss_lsp_hover();
        let servers = || {
            self.lsp.keys(anchor.doc).filter_map(|key| {
                let sent = self.lsp.sessions.get(key)?.documents.get(&anchor.doc)?;
                self.lsp_server_caps(key)?.hover.then_some(sent.server)
            })
        };
        let answers = &self.lsp.hover.answers;
        if !answers.is_empty()
            && answers.iter().all(|a| a.lines.is_some())
            && servers().eq(answers.iter().map(|a| a.wake))
            && self.lsp.hover.cached.is_some_and(|(doc, revision, at, _)| {
                (doc, revision, at) == (anchor.doc, anchor.revision, anchor.at)
            })
        {
            self.lsp.hover.anchor = Some(anchor);
            self.request_redraw();
            return;
        }
        let answers = servers()
            .map(|wake| Answer {
                wake,
                display: at,
                lines: None,
                end: 0,
            })
            .collect();
        if self.request_lsp(Feature::Hover, move |doc, caps| {
            if !caps.hover {
                return None;
            }
            let position = caps.encoding.position(doc.text().rope()?, at)?;
            Some(Request::Hover(position))
        }) {
            let state = &mut self.lsp.hover;
            state.anchor = Some(anchor);
            state.cached = Some((anchor.doc, anchor.revision, at, at));
            state.inlay = None;
            state.lines.clear();
            state.answers = answers;
        }
    }

    /// 仅移除已与文档解除关联的服务器提供的说明。
    pub(super) fn forget_detached_hover(&mut self, id: DocumentId) {
        let state = &mut self.lsp.hover;
        let attached = |wake| {
            self.editor
                .document(id)
                .is_some_and(|d| d.lsp_attached_to(wake))
        };
        if state.command.is_some() || state.inlay.is_some_and(attached) {
            return;
        }
        state.answers.retain(|a| attached(a.wake));
        if state.answers.is_empty() {
            *state = HoverState::default();
        } else {
            state.merge();
        }
    }

    /// 只展示当前查询对应的说明。
    pub(super) fn lsp_hover_result(
        &mut self,
        wake: u64,
        encoding: PositionEncoding,
        hover: Option<Hover>,
    ) {
        let Some(anchor) = self.lsp.hover.anchor else {
            return;
        };
        if let Some(word) = anchor.word
            && !self.on_word(self.hover_point(), word)
            && !self.lsp_tip_holds(TipCard::Hover)
            && !self.lsp_in_pointer_card()
        {
            return;
        }
        let state = &mut self.lsp.hover;
        let Some(answer) = state.answers.iter_mut().find(|a| a.wake == wake) else {
            return;
        };
        let lines = hover
            .as_ref()
            .map_or_else(Vec::new, |h| markup_lines(&h.contents));
        let empty = lines.iter().all(|line| line.text.trim().is_empty());
        answer.lines = Some(if empty { Vec::new() } else { lines });
        if empty {
            return;
        }
        answer.display = hover
            .and_then(|h| h.range)
            .and_then(|range| {
                let rope = self.editor.active()?.text().rope()?;
                encoding.offset(rope, range.start)
            })
            .unwrap_or(anchor.at);
        state.merge();
        self.request_redraw();
    }

    /// 在字符位置 `at` 处的内联提示上显示其说明 `tooltip`，使用与名字的说明相同的卡片；鼠标离开
    /// 该位置时随悬停计时收起。
    pub(super) fn show_inlay_tip(&mut self, wake: u64, at: usize, tooltip: &Markup) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let anchor = Anchor {
            doc: doc.id,
            revision: doc.revision,
            at,
            word: Some((at, at)),
        };
        if self.lsp.hover.anchor == Some(anchor) && self.lsp.hover.inlay == Some(wake) {
            return;
        }
        self.dismiss_lsp_hover();
        self.lsp.hover.answers.clear();
        self.lsp.hover.cached = Some((anchor.doc, anchor.revision, at, at));
        self.lsp.hover.inlay = Some(wake);
        self.lsp.hover.lines = markup_lines(std::slice::from_ref(tooltip));
        self.lsp.hover.anchor = Some(anchor);
        self.request_redraw();
    }

    /// 在编辑区显示插件命令的输出 `text`，卡片附在选区末尾，没有选区时附在光标处。
    ///
    /// `(id, revision, selection)` 是命令启动时的文档、版本和选区，只有它们都与当前相同且焦点仍在
    /// 编辑区时才显示，否则丢弃输出。输出中没有可显示的内容时也不显示。
    pub(in crate::app) fn show_command_popup(
        &mut self,
        (id, revision, selection): (DocumentId, u64, Selection),
        text: String,
    ) {
        if !self.command_popup_held(id, revision, selection) {
            return;
        }
        let lines = markup_lines(&[Markup {
            kind: MarkupKind::PlainText,
            value: text,
        }]);
        if lines.is_empty() {
            return;
        }
        self.dismiss_lsp_hover();
        let at = selection.range().end;
        let hover = &mut self.lsp.hover;
        hover.anchor = Some(Anchor {
            doc: id,
            revision,
            at,
            word: None,
        });
        // 与内联提示的说明相同，同一位置之后的悬停查询不复用这段输出。
        hover.cached = Some((id, revision, at, at));
        hover.inlay = None;
        hover.answers.clear();
        hover.lines = lines;
        hover.command = Some(selection);
        self.request_redraw();
    }

    /// 核对插件命令输出的卡片：文档、版本或选区有变化，或焦点离开编辑区时收起。
    pub(in crate::app) fn settle_command_popup(&mut self) {
        let (Some(selection), Some(anchor)) = (self.lsp.hover.command, self.lsp.hover.anchor)
        else {
            return;
        };
        if !self.command_popup_held(anchor.doc, anchor.revision, selection) {
            self.dismiss_lsp_hover();
        }
    }

    /// 当前语言提示卡片是否正在显示插件命令的输出。
    pub(crate) fn command_popup_active(&self) -> bool {
        self.lsp.hover.command.is_some()
    }

    fn command_popup_held(&self, id: DocumentId, revision: u64, selection: Selection) -> bool {
        self.focus == crate::app::Focus::Editor
            && self.window.focused
            && self.editor.active().is_some_and(|doc| {
                doc.id == id && doc.revision == revision && doc.selection == selection
            })
    }

    /// 收起插件命令输出的卡片，当前卡片不是命令输出时不处理。
    pub(in crate::app) fn dismiss_command_popup(&mut self) {
        if self.lsp.hover.command.is_some() {
            self.dismiss_lsp_hover();
        }
    }

    /// 返回语言提示卡片的排版缓存。
    pub(crate) fn lsp_tip_layout(&self) -> &std::cell::RefCell<TipLayout> {
        &self.lsp.tip
    }

    /// 返回当前版本上可绘制的说明及其位置。
    pub(crate) fn lsp_hover_card(&self) -> Option<(usize, &[HoverLine])> {
        let anchor = self.lsp.hover.anchor?;
        let (cached_doc, cached_revision, query, display) = self.lsp.hover.cached?;
        if (cached_doc, cached_revision, query) != (anchor.doc, anchor.revision, anchor.at) {
            return None;
        }
        let doc = self.editor.active()?;
        if doc.id != anchor.doc
            || doc.revision != anchor.revision
            || !(doc.lsp_attached() || self.lsp.hover.command.is_some())
            || self.lsp.hover.lines.is_empty()
            || (anchor.word.is_some() && !self.cursor_inside())
        {
            return None;
        }
        Some((display, &self.lsp.hover.lines))
    }

    /// 返回由指针触发、可与诊断合并显示的说明。
    ///
    /// 与 [`Self::lsp_hover_card`] 不同，指针移出所查的名字后仍然返回：指针移入诊断卡片时说明
    /// 保持显示，离开卡片时由悬停计时收起。
    pub(crate) fn lsp_pointer_hover(&self) -> Option<&[HoverLine]> {
        let anchor = self
            .lsp
            .hover
            .anchor
            .filter(|anchor| anchor.word.is_some())?;
        let (doc, revision, query, _) = self.lsp.hover.cached?;
        let active = self.editor.active()?;
        ((doc, revision, query) == (anchor.doc, anchor.revision, anchor.at)
            && (active.id, active.revision) == (doc, revision)
            && !self.lsp.hover.lines.is_empty())
        .then_some(&self.lsp.hover.lines[..])
    }
}

/// 返回指定字符所在的语言名字范围。只读取该字符两侧各 [`NAME_WINDOW`] 个字符。
pub(super) fn name_range(doc: &Document, at: usize) -> Option<Range<usize>> {
    let (line, col) = doc.text().pos_to_line_col(at);
    let text = doc.text().line_content(line);
    let slice = text.slice();
    let from = col.saturating_sub(NAME_WINDOW);
    let len = slice.len_chars().min(col + NAME_WINDOW + 1) - from;
    let chars: Vec<_> = slice.get_chars_at(from)?.take(len).collect();
    let range = doc.highlighter.language().name_range(&chars, col - from)?;
    let start = doc.text().line_start(line) + from;
    Some(start + range.start..start + range.end)
}

/// 将语言服务器返回的标记内容转换为可供提示卡片绘制的行列表。
///
/// 各项合计只取开头 [`MARKUP_BYTES`] 个字节，有内容被略去时末尾加一行「…」。
pub(super) fn markup_lines(items: &[Markup]) -> Vec<HoverLine> {
    let mut rows = Vec::new();
    let mut budget = MARKUP_BYTES;
    let mut cut = false;
    for item in items {
        let (value, clipped) = clip_markup(&item.value, budget);
        budget -= value.len();
        cut |= clipped;
        match &item.kind {
            MarkupKind::Markdown => {
                let parsed = winc_preview::markdown::parse(value);
                push_blocks(&parsed.blocks, &mut rows);
            }
            MarkupKind::Code(lang) => {
                let lang = (!lang.is_empty()).then(|| lang.clone());
                push_code_lines(value, lang, &mut rows);
            }
            MarkupKind::PlainText => {
                for line in value.lines() {
                    if line.is_empty()
                        && (rows.is_empty()
                            || rows
                                .last()
                                .is_some_and(|row| row.text.is_empty() || row.is_rule()))
                    {
                        continue;
                    }
                    let mut row = HoverLine::text(line.to_owned());
                    row.clip();
                    rows.push(row);
                }
            }
        }
        if cut {
            break;
        }
    }
    while rows
        .last()
        .is_some_and(|row| row.is_rule() || (row.kind == HoverKind::Text && row.text.is_empty()))
    {
        rows.pop();
    }
    if cut && !rows.is_empty() {
        rows.push(HoverLine::text("…".to_owned()));
    }
    rows
}

/// 递归展开解析后的 Markdown 块列表，按行写入 `rows`。
fn push_blocks(blocks: &[Block], rows: &mut Vec<HoverLine>) {
    for block in blocks {
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                push_inline(inline, rows);
            }
            Block::Code { lang, text, .. } => {
                let lang = (!lang.is_empty()).then(|| lang.clone());
                push_code_lines(text, lang, rows);
            }
            Block::Rule(_) => {
                if !rows.is_empty() && !rows.last().is_some_and(HoverLine::is_rule) {
                    rows.push(HoverLine::rule());
                }
            }
            Block::Quote(_, inner) | Block::Footnote(_, inner) => {
                push_blocks(inner, rows);
            }
            Block::List(start, items) => {
                for (index, item) in items.iter().enumerate() {
                    let before = rows.len();
                    push_blocks(&item.blocks, rows);
                    if let Some(first) = rows.get_mut(before)
                        && first.kind == HoverKind::Text
                    {
                        match start {
                            Some(base) => first.prefix(&format!("{}. ", base + index as u64)),
                            None => first.prefix("• "),
                        }
                    }
                }
            }
            Block::Table(_, table_rows, _) => {
                for cells in table_rows {
                    let line: Vec<String> = cells
                        .iter()
                        .map(|cell| flatten_inline(cell).0)
                        .filter(|cell| !cell.is_empty())
                        .collect();
                    if !line.is_empty() {
                        let mut row = HoverLine::text(line.join(" | "));
                        row.clip();
                        rows.push(row);
                    }
                }
            }
            Block::Math(tex, _) => {
                push_code_lines(tex, None, rows);
            }
            Block::Details {
                summary, blocks, ..
            } => {
                push_inline(summary, rows);
                push_blocks(blocks, rows);
            }
        }
    }
}

/// 将代码块文本按行加入 `rows`，保留首行标记供词法高亮重置状态。
pub(super) fn push_code_lines(text: &str, lang: Option<String>, rows: &mut Vec<HoverLine>) {
    for (index, line) in text.lines().enumerate() {
        let mut row = HoverLine::code(line.to_owned(), lang.clone(), index == 0);
        row.clip();
        rows.push(row);
    }
}

/// 将单段行内文字折叠为普通正文行并加入 `rows`，保留其中的链接。
fn push_inline(inline: &Inline, rows: &mut Vec<HoverLine>) {
    let (text, links) = flatten_inline(inline);
    if !text.is_empty() {
        let mut row = HoverLine::text(text);
        row.links = links;
        row.clip();
        rows.push(row);
    }
}

/// 将行内文本中的软换行折叠为空格并去掉图片占位字符，返回折叠后的文字及其中可以打开的链接
/// （字节范围与地址）。
///
/// 每段两端的空白和图片占位字符一并去掉；相邻且地址相同的链接合并为一段。
fn flatten_inline(inline: &Inline) -> (String, Vec<(Range<usize>, String)>) {
    let text = inline.text.as_str();
    let skip = |c: char| c.is_whitespace() || c == IMAGE_MARK;
    let mut out = String::new();
    // 原文每个字节偏移对应的折叠后位置，供链接的边界换算。
    let mut at = vec![0; text.len() + 1];
    let mut base = 0;
    for segment in text.split('\n') {
        let lead = segment.len() - segment.trim_start_matches(skip).len();
        let tail = segment.trim_end_matches(skip).len();
        let mut opened = false;
        for (i, c) in segment.char_indices() {
            if i >= lead && i < tail && c != IMAGE_MARK {
                if !opened && !out.is_empty() {
                    out.push(' ');
                }
                opened = true;
                at[base + i] = out.len();
                out.push(c);
            } else {
                at[base + i] = out.len();
            }
            for k in 1..c.len_utf8() {
                at[base + i + k] = out.len();
            }
        }
        base += segment.len();
        at[base] = out.len();
        base += 1;
    }
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut from = 0;
    for run in &inline.runs {
        let end = run.end.min(text.len());
        let url = (usize::from(run.style.link).checked_sub(1))
            .and_then(|index| inline.links.get(index))
            .filter(|url| openable(url));
        if let Some(url) = url
            && from < end
        {
            let range = at[from]..at[end];
            match links.last_mut() {
                Some((last, prev)) if prev == url && last.end >= range.start => {
                    last.end = range.end;
                }
                _ if range.start < range.end => links.push((range, url.clone())),
                _ => {}
            }
        }
        from = end;
    }
    for (range, _) in &mut links {
        while range.end > range.start && out.as_bytes()[range.end - 1] == b' ' {
            range.end -= 1;
        }
    }
    links.retain(|(range, _)| range.start < range.end);
    (out, links)
}

/// 链接地址是否可以从说明中打开：带协议的绝对地址或 `mailto:`。
///
/// 相对地址相对于服务器内部的文档位置，无法可靠地解析，不作为链接显示。
fn openable(url: &str) -> bool {
    url.contains("://") || url.starts_with("mailto:")
}

/// 返回 `text` 的开头部分：不超过 `budget` 个字节，在行尾截断，以及是否略去了内容。
///
/// 最后一个换行距上限超过 [`LINE_CHARS`] 个字符时在上限处的字符边界截断，超长的行仍保留
/// 可以显示的开头。
fn clip_markup(text: &str, budget: usize) -> (&str, bool) {
    if text.len() <= budget {
        return (text, false);
    }
    let mut end = budget;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let head = match head.rfind('\n') {
        Some(line) if head[line + 1..].chars().nth(LINE_CHARS).is_none() => &head[..line],
        _ => head,
    };
    (head, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_hover_text_is_kept_up_to_the_byte_cap_and_marked() {
        // 每段一行：保留的段数远超卡片一屏，超出上限的部分以「…」一行标明。
        let long = "word\n\n".repeat(MARKUP_BYTES);
        let (head, cut) = clip_markup(&long, MARKUP_BYTES);
        assert!(cut && head.len() <= MARKUP_BYTES && long.starts_with(head));
        assert!(head.ends_with("word\n"));
        let markup = Markup {
            kind: MarkupKind::Markdown,
            value: long.clone(),
        };
        let lines = markup_lines(&[markup]);
        assert_eq!(lines.len(), MARKUP_BYTES / 6 + 1);
        assert_eq!(lines.last().unwrap().text, "…");
        let line = "é".repeat(MARKUP_BYTES);
        let (head, cut) = clip_markup(&line, MARKUP_BYTES + 1);
        assert!(cut && head.len() == MARKUP_BYTES);
        assert_eq!(clip_markup("short", MARKUP_BYTES), ("short", false));
    }

    #[test]
    fn markdown_links_keep_their_ranges_in_the_flattened_text() {
        let content = concat!(
            "See [the docs](https://example.com/docs) and\n",
            "![logo](a.png) [local](other.md) for `Vec`.\n\n",
            "- [Item](https://example.com/item) first\n",
        );
        let lines = markup_lines(&[Markup {
            kind: MarkupKind::Markdown,
            value: content.to_owned(),
        }]);
        let first = &lines[0];
        assert_eq!(first.text, "See the docs and local for Vec.");
        // 相对地址无法从说明中打开，不作为链接。
        assert_eq!(first.links.len(), 1);
        let (range, url) = &first.links[0];
        assert_eq!(&first.text[range.clone()], "the docs");
        assert_eq!(url, "https://example.com/docs");
        let item = &lines[1];
        assert_eq!(item.text, "• Item first");
        assert_eq!(&item.text[item.links[0].0.clone()], "Item");
    }

    #[test]
    fn name_range_reads_a_bounded_window_on_long_lines() {
        let pad = " ".repeat(NAME_WINDOW * 4);
        let text = format!("{pad}alpha_beta{pad}\nshort\n");
        let mut doc = Document::from_text(DocumentId(1), &text);
        doc.set_language("a.rs");
        let at = pad.len() + 3;
        assert_eq!(name_range(&doc, at), Some(pad.len()..pad.len() + 10));
        let second = text.find("short").unwrap();
        assert_eq!(name_range(&doc, second), Some(second..second + 5));
        assert_eq!(name_range(&doc, 0), None);
    }

    #[test]
    fn hover_merge_keeps_distinct_links_and_failed_image_clears_loading() {
        let link = |url: &str| {
            vec![HoverLine {
                text: "Docs".into(),
                kind: HoverKind::Text,
                links: vec![(0..4, url.into())],
            }]
        };
        let mut state = HoverState {
            answers: vec![
                Answer {
                    wake: 1,
                    display: 0,
                    lines: Some(link("https://example.com/a")),
                    end: 0,
                },
                Answer {
                    wake: 2,
                    display: 0,
                    lines: Some(link("https://example.com/b")),
                    end: 0,
                },
                Answer {
                    wake: 3,
                    display: 0,
                    lines: Some(link("https://example.com/b")),
                    end: 0,
                },
            ],
            ..HoverState::default()
        };
        state.merge();
        assert_eq!(state.lines.len(), 2);
        assert_eq!(state.lines[0].links[0].1, "https://example.com/a");
        assert_eq!(state.lines[1].links[0].1, "https://example.com/b");

        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        let (tx, rx) = mpsc::channel();
        app.lsp.hover.image = Some(HoverImage::Loading(rx));
        tx.send(None).unwrap();
        app.poll_hover_image();
        assert!(app.lsp.hover.image.is_none());
    }

    #[test]
    fn cursor_left_dismisses_pointer_hover_but_keeps_command_hover() {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.pointer.cursor_inside = true;
        let command = Anchor {
            doc: DocumentId(1),
            revision: 0,
            at: 2,
            word: None,
        };
        app.lsp.hover.anchor = Some(command);
        app.cursor_left();
        assert_eq!(app.lsp.hover.anchor, Some(command));

        app.pointer.cursor_inside = true;
        app.lsp.hover.anchor = Some(Anchor {
            word: Some((0, 4)),
            ..command
        });
        app.cursor_left();
        assert!(app.lsp.hover.anchor.is_none());
    }
}
