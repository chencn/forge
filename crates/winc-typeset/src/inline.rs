//! 行内文字的排版：拆成一个个字、量宽度、按规则换行，再按样式合成一段段文字。
//!
//! [`Cx::flow_at`] 排一段行内文字（段落、标题、表格单元格都走这里），图片、行内公式、
//! 行内代码的留白各是一个不可再分的单位；换行规则见 [`break_lines`]。坐标和尺寸都是逻辑像素。

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use cpui_render::{Color, Direction, Font, FontKind, Rect};
use winc_core::text::shaping::needs_shaping;
use winc_preview::markdown::{Align, IMAGE_MARK, Inline, Length, Style};

use super::math::MathBox;
use super::words;
use super::{Cx, Flow, Item, Para, Span, TextSlice};
use crate::ImageSlot;

/// 行内文字拆出的一个单位（一个字、图片、行内代码两边的留白）。
/// 查找 emoji 序列的起点时向前看的字符数上限（个）：Unicode 推荐的 emoji 序列最长 10 个
/// 字符（带肤色的多人组合），取 16 留有余量。
const SEQUENCE_LOOKBACK: usize = 16;

/// 字符 `c` 接在 `atoms` 末尾的若干字符之后组成 emoji 序列时，返回序列第一个字符在 `atoms`
/// 中的下标；只看样式 `run` 相同的连续字符，取最长的一个序列。
fn sequence_start(atoms: &[Atom], c: char, run: usize) -> Option<usize> {
    let tail: Vec<char> = atoms
        .iter()
        .rev()
        .take(SEQUENCE_LOOKBACK)
        .map_while(|a| match a.kind {
            AtomKind::Char(p) if a.run == run => Some(p),
            _ => None,
        })
        .collect();
    (1..=tail.len()).rev().find_map(|count| {
        let unit = tail[..count].iter().rev().copied().chain([c]);
        (winc_emoji::sequence_len(unit) == count + 1).then(|| atoms.len() - count)
    })
}

struct Atom {
    kind: AtomKind,
    /// 在整段文字（`atoms` 返回的第三项）中的位置（字节偏移）。
    paragraph_at: usize,
    /// 宽度（逻辑像素）。
    width: f32,
    /// 在样式表（`atoms` 返回的第二项）中的序号。
    run: usize,
    /// 这一个前面能不能换行。
    brk: bool,
    /// 是否与前一个原子同属一个字素簇（带组合符号的字、emoji 序列）：两者之间不断行，
    /// 强制断行时同样不断开。
    joined: bool,
    /// 是否空格：折行时行首的空格去掉，行尾的空格不算进底色和链接范围。
    space: bool,
    /// 在原文中的位置（字节偏移，相对顶层块）；由原文生成的文字为 `None`。
    source: Option<u32>,
}

enum AtomKind {
    /// 一个字符（制表符已换成空格）。
    Char(char),
    /// 行内代码两边的留白。
    Pad,
    /// 行内图片。
    Image {
        /// 图片文件的路径。
        path: PathBuf,
        /// 显示高度（逻辑像素），宽度记在同名的 `width` 字段。
        h: f32,
        /// 图片标题，悬停时提示。
        title: Option<Arc<str>>,
    },
    /// 行内公式：排好的结果和原文（复制、查找用）。
    Math { b: Arc<MathBox>, tex: Arc<str> },
    /// 原文里的硬换行（`<br>`、行尾两个空格）。
    Newline,
}

/// 一段样式解析好以后的字体、字号和颜色。
#[derive(Clone, Copy)]
struct RunStyle {
    /// 字体：正文用正文字体，行内代码用等宽字体；字号以逻辑像素计。
    font: Font,
    /// 文字颜色。
    color: Color,
    /// 自定义文字背景色；为 `None` 时仅在带有 `Style::MARK` 时绘制默认荧光笔底色。
    background: Option<Color>,
    /// 样式位（`Style` 的位或）：决定底色、下划线、删除线、链接。
    flags: u16,
    /// 链接在 `Inline::links` 中的序号，从 1 起；不是链接时为 0。
    link: u16,
    /// 基线上移多少（脚注编号是上标）。
    rise: f32,
}

/// 链接的地址、完整文字与悬停标题。
type InlineLink = (Arc<str>, Arc<str>, Option<Arc<str>>, Option<usize>);

/// 按链接序号收集链接地址、完整文字与标题，保留自动折行时省略的空格，并用替代文字表示图片。
fn inline_links(inline: &Inline) -> Vec<InlineLink> {
    if inline.links.is_empty() {
        return Vec::new();
    }
    let mut labels = vec![String::new(); inline.links.len()];
    let mut images = inline.images.iter();
    for (range, style) in inline.runs() {
        let text = &inline.text[range];
        let Some(label) = style
            .link
            .checked_sub(1)
            .and_then(|i| labels.get_mut(usize::from(i)))
        else {
            for _ in text.matches(IMAGE_MARK) {
                images.next();
            }
            continue;
        };
        let mut parts = text.split(IMAGE_MARK);
        label.push_str(parts.next().unwrap_or_default());
        for part in parts {
            if let Some(image) = images.next() {
                label.push_str(&image.alt);
            }
            label.push_str(part);
        }
    }
    inline
        .links
        .iter()
        .enumerate()
        .zip(labels)
        .map(|((i, url), label)| {
            let title = inline
                .link_titles
                .get(i)
                .and_then(Option::as_deref)
                .map(Arc::from);
            (
                url.as_str().into(),
                label.replace('\t', " ").into(),
                title,
                None,
            )
        })
        .collect()
}

impl Cx<'_, '_> {
    fn style_of(&self, style: Style, colors: &[[u8; 4]], para: Para) -> RunStyle {
        let code = style.has(Style::CODE);
        let note = style.has(Style::NOTE);
        let (sup, sub) = (style.has(Style::SUP), style.has(Style::SUB));
        let size = if code {
            para.size * 0.85
        } else if note || sup || sub {
            para.size * 0.75
        } else if style.has(Style::SMALL) {
            para.size * 0.85
        } else {
            para.size
        };
        let mut font = Font::new(if code { FontKind::Mono } else { self.prose }, size);
        if !code && (para.bold || style.has(Style::STRONG)) {
            font = font.bold();
        }
        font.italic = style.has(Style::EMPHASIS);
        let custom = |index: u16| {
            index
                .checked_sub(1)
                .and_then(|i| colors.get(i as usize))
                .copied()
                .map(|[r, g, b, a]| {
                    Color::hex((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
                        .alpha(f32::from(a) / 255.0)
                })
        };
        let syntax = style.has(Style::SYNTAX);
        RunStyle {
            font,
            color: if syntax {
                self.colors.muted
            } else if let Some(color) = custom(style.color) {
                color
            } else if style.link != 0 || note {
                self.colors.link
            } else {
                para.color
            },
            background: (!syntax).then(|| custom(style.background)).flatten(),
            flags: style.flags,
            link: style.link,
            rise: if note || sup {
                para.size * 0.35
            } else if sub {
                -para.size * 0.15
            } else {
                0.0
            },
        }
    }

    /// 返回图片 `url` 的本地路径（网址的图片是下载到的缓存文件）和显示大小（逻辑像素）。
    ///
    /// 无法显示（读不了、下载不了、不让联网）时返回 `None`；还在读时大小为 0。
    fn image(
        &mut self,
        image: &winc_preview::markdown::Image,
        room: f32,
    ) -> Option<(PathBuf, f32, f32)> {
        // `<picture>` 给深色外观配了图时，深色主题用它。
        let url = match &image.dark {
            Some(dark) if self.dark => dark,
            _ => &image.url,
        };
        let path = (self.image_path)(url)?;
        let (width, height) = match self.images.get(&path) {
            Some(ImageSlot::Ready {
                width,
                height,
                density,
                ..
            }) => (*width / (*density).max(1), *height / (*density).max(1)),
            Some(ImageSlot::Failed) => return None,
            Some(ImageSlot::Loading) => return Some((path, 0.0, 0.0)),
            None => {
                self.wanted.push((path.clone(), url.clone()));
                return Some((path, 0.0, 0.0));
            }
        };
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        // 百分比按一行的宽度算（README 里 `width="49.45%"` 的几张图并排）。
        // 只量宽度、不限行宽时（`room` 无穷大）按原图大小。
        let width = image.width.and_then(|width| match width {
            Length::Px(px) => Some(px),
            Length::Percent(p) if room.is_finite() => {
                Some((room * p as f32 / 10000.0).floor().max(1.0) as u32)
            }
            Length::Percent(_) => None,
        });
        // HTML 写了宽或高时按它，只写其中一项时另一项按比例计算。
        let zoom = image.zoom.map_or(1.0, |z| z as f32 / 100.0);
        let (w, h) = match (width, image.height) {
            (Some(ww), Some(hh)) => (ww as f32, hh as f32),
            (Some(ww), None) => (ww as f32, h * ww as f32 / w),
            (None, Some(hh)) => (w * hh as f32 / h, hh as f32),
            (None, None) => (w * zoom, h * zoom),
        };
        // 不超过一行的宽度，按比例缩小。
        let edge = self.memo.image_edge.map_or(f32::INFINITY, f32::from);
        let fit = (room / w).min(edge / w.max(h)).min(1.0);
        let (w, h) = bounded((w * fit).floor().max(1.0), (h * fit).floor().max(1.0));
        Some((path, w, h))
    }

    /// 把行内文字拆成一个个字，量好宽度、标好哪里能换行。
    fn atoms(
        &mut self,
        inline: &Inline,
        para: Para,
        room: f32,
    ) -> (Vec<Atom>, Vec<RunStyle>, Arc<str>) {
        let mut atoms: Vec<Atom> = Vec::with_capacity(inline.text.len());
        let mut runs = Vec::new();
        let mut images = inline.images.iter();
        for (range, style) in inline.runs() {
            let run = runs.len();
            let st = self.style_of(style, &inline.colors, para);
            runs.push(st);
            if style.has(Style::MATH) {
                let tex = &inline.text[range.clone()];
                let b = self.math(tex, st.font.size, false, st.color);
                let width = b.w;
                atoms.push(Atom {
                    kind: AtomKind::Math {
                        b: Arc::new(b),
                        tex: tex.into(),
                    },
                    paragraph_at: 0,
                    width,
                    run,
                    brk: can_break_after_last(&atoms),
                    joined: false,
                    space: false,
                    source: source_of(inline, range.start),
                });
                continue;
            }
            let code = style.has(Style::CODE);
            let pad = st.font.size * 0.4;
            let lead = atoms.len();
            if code {
                atoms.push(Atom {
                    kind: AtomKind::Pad,
                    paragraph_at: 0,
                    width: pad,
                    run,
                    brk: can_break_after_last(&atoms),
                    joined: false,
                    space: false,
                    source: None,
                });
            }
            let start = range.start;
            for (i, c) in inline.text[range].char_indices() {
                // 不对应原文的生成文字（脚注末尾的 ↩）没有原文位置，排出时与正文分为两段。
                let source = inline
                    .char_source_of(start + i)
                    .and_then(|s| u32::try_from(s).ok());
                if c == IMAGE_MARK {
                    let Some(image) = images.next() else { continue };
                    match self.image(image, room) {
                        Some((path, w, h)) => atoms.push(Atom {
                            kind: AtomKind::Image {
                                path,
                                h,
                                title: image.title.as_deref().map(Arc::from),
                            },
                            paragraph_at: 0,
                            width: w,
                            run,
                            brk: can_break_after_last(&atoms),
                            joined: false,
                            space: false,
                            source,
                        }),
                        // 无法显示时用替代文字。
                        None => {
                            let alt = if image.alt.is_empty() {
                                winc_i18n::t!("preview-markdown-image-alt")
                            } else {
                                &image.alt
                            };
                            for c in alt.chars() {
                                Self::push_char(&mut atoms, c, run, source);
                            }
                        }
                    }
                    continue;
                }
                if c == '\n' {
                    atoms.push(Atom {
                        kind: AtomKind::Newline,
                        paragraph_at: 0,
                        width: 0.0,
                        run,
                        brk: true,
                        joined: false,
                        space: false,
                        source,
                    });
                    continue;
                }
                Self::push_char(&mut atoms, c, run, source);
            }
            if code {
                // 开头的留白和第一个字之间不换行：否则留白留在上一行的行尾，画成一块空的底色。
                if let Some(first) = atoms.get_mut(lead + 1) {
                    first.brk = false;
                }
                atoms.push(Atom {
                    kind: AtomKind::Pad,
                    paragraph_at: 0,
                    width: pad,
                    run,
                    brk: false,
                    joined: false,
                    space: false,
                    source: None,
                });
            }
        }
        // 整段文字：量宽和绘制都按它选用标点的字体。图片、公式、行内代码的留白记为对象替换符，
        // 硬换行记为换行符，标点不跨过它们与另一边的文字配对。
        let mut paragraph = String::with_capacity(atoms.len());
        for atom in &mut atoms {
            atom.paragraph_at = paragraph.len();
            paragraph.push(match atom.kind {
                AtomKind::Char(c) => c,
                AtomKind::Newline => '\n',
                _ => '\u{fffc}',
            });
        }
        let paragraph: Arc<str> = paragraph.into();
        self.measure_runs(&mut atoms, &runs, &paragraph);
        mark_word_breaks(&mut atoms);
        // 图片和公式后面可以换行，但紧跟行首禁则标点（如 `，`、`。`、`）`）时不拆开。
        for i in 1..atoms.len() {
            if matches!(
                atoms[i - 1].kind,
                AtomKind::Image { .. } | AtomKind::Math { .. }
            ) && !matches!(atoms[i].kind, AtomKind::Char(c) if no_break_before(c))
            {
                atoms[i].brk = true;
            }
        }
        (atoms, runs, paragraph)
    }

    /// 按绘制的方式量出每个字的宽度：连着的同一样式的字作为一段，按整段文字 `paragraph`
    /// 选用标点的字体（见 [`cpui_render::Frame::advances_in`]）。
    ///
    /// 一段文字整体绘制时有字距、连字，标点的字体随前后的文字而定，逐字量出的宽度与之不同，
    /// 后面的文字错位。段中有需要整形的字符（见 [`needs_shaping`]）时还标出字形簇
    /// （见 [`cpui_render::TextCluster`]），簇内的字之间不断行。
    fn measure_runs(&mut self, atoms: &mut [Atom], runs: &[RunStyle], paragraph: &str) {
        let mut i = 0;
        while i < atoms.len() {
            if !matches!(atoms[i].kind, AtomKind::Char(_)) {
                i += 1;
                continue;
            }
            let start = i;
            let run = atoms[i].run;
            while i < atoms.len()
                && atoms[i].run == run
                && matches!(atoms[i].kind, AtomKind::Char(_))
            {
                i += 1;
            }
            let end = atoms.get(i).map_or(paragraph.len(), |a| a.paragraph_at);
            let range = atoms[start].paragraph_at..end;
            let segment = &mut atoms[start..i];
            let len = segment.len();
            let font = runs[run].font;
            let widths = self.frame.advances_in(font, paragraph, range.clone());
            // emoji 序列（见 `push_char`）的宽度记在第一个字上：渲染层不按序列绘制时（字体中
            // 没有该序列）逐字给出宽度。
            let mut first = 0;
            for (k, width) in widths.into_iter().enumerate() {
                if segment[k].joined {
                    segment[first].width += width;
                } else {
                    segment[k].width = width;
                    first = k;
                }
            }
            let text = &paragraph[range];
            if !text.chars().any(needs_shaping) {
                continue;
            }
            // 字节偏移对应的字符序号：簇以字节范围给出。
            let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
            let index = |byte: usize| starts.partition_point(|&at| at < byte);
            let mut inner = Vec::new();
            let dir = Direction::of(text);
            self.frame.clusters(font, text, dir, |cluster| {
                inner.push(index(cluster.range.start) + 1..index(cluster.range.end));
            });
            for range in inner {
                for atom in &mut segment[range.start.min(len)..range.end.min(len)] {
                    atom.brk = false;
                    atom.joined = true;
                }
            }
        }
    }

    fn push_char(atoms: &mut Vec<Atom>, c: char, run: usize, source: Option<u32>) {
        let c = if c == '\t' { ' ' } else { c };
        let prev = atoms.last().and_then(|a| match a.kind {
            AtomKind::Char(p) => Some(p),
            _ => None,
        });
        // 与前面的字符组成 emoji 序列：中间不换行，宽度记在第一个字符上（见 `measure_runs`）。
        if prev.is_some_and(|p| winc_emoji::may_join(p, c))
            && let Some(start) = sequence_start(atoms, c, run)
        {
            for atom in &mut atoms[start + 1..] {
                atom.brk = false;
                atom.joined = true;
            }
            atoms.push(Atom {
                kind: AtomKind::Char(c),
                paragraph_at: 0,
                width: 0.0,
                run,
                brk: false,
                joined: true,
                space: false,
                source,
            });
            return;
        }
        let brk = match prev {
            Some(p) => can_break(p, c),
            None => !atoms.is_empty() && !no_break_before(c),
        };
        atoms.push(Atom {
            kind: AtomKind::Char(c),
            paragraph_at: 0,
            width: 0.0,
            run,
            brk,
            joined: false,
            space: is_space(c),
            source,
        });
    }

    /// 排一段行内文字：左上角在 `(x, y)`，最宽 `width`。
    ///
    /// 不经过缓存，见 [`Cx::flow`]。
    pub(crate) fn flow_at(
        &mut self,
        inline: &Inline,
        x: f32,
        y: f32,
        width: f32,
        para: Para,
        out: &mut Vec<Item>,
    ) -> Flow {
        let (atoms, runs, paragraph) = self.atoms(inline, para, width);
        let lines = break_lines(&atoms, width);
        let mut links = inline_links(inline);
        // 没有文字的段落（只有记号的列表项）仍记下原文位置，可编辑的预览中光标落在该行。
        // 光标所在的空段落按原文重新生成，没有对照，取段落的起点。
        let anchor = atoms
            .is_empty()
            .then(|| source_of(inline, 0).or_else(|| u32::try_from(inline.source).ok()))
            .flatten();
        let mut top = y;
        let mut first_baseline = None;
        let main = self.frame.metrics(Font::new(self.prose, para.size));
        let mut prev_end = 0;
        for line in lines {
            // 块文字里：`<br>`、硬换行处换行，自动折行处不插入字符。
            if atoms[prev_end..line.start]
                .iter()
                .any(|a| matches!(a.kind, AtomKind::Newline))
            {
                self.text.push('\n');
                self.chars += 1;
            }
            prev_end = line.end;
            let atoms = &atoms[line.clone()];
            // 行高取正文的行距，图片较高时增加该行的高度；基线以下保留正文的下行高度。
            let (mut ascent, mut descent) = (main.ascent, main.descent);
            let mut image_h: f32 = 0.0;
            let mut math_below: f32 = 0.0;
            let mut line_h = para.size * para.line;
            for atom in atoms {
                match &atom.kind {
                    AtomKind::Image { h, .. } => image_h = image_h.max(*h),
                    // 公式较高时增加该行的高度，上下各保留少量间距。
                    AtomKind::Math { b, .. } => {
                        image_h = image_h.max(b.asc + para.size * 0.15);
                        math_below = math_below.max(b.desc + para.size * 0.15);
                    }
                    AtomKind::Char(_) => {
                        let st = runs[atom.run];
                        if st.font.size > para.size {
                            let m = self.frame.metrics(st.font);
                            ascent = ascent.max(m.ascent);
                            descent = descent.max(m.descent);
                            line_h = line_h.max(st.font.size * para.line);
                        }
                    }
                    _ => {}
                }
            }
            let half = ((line_h - ascent - descent) / 2.0).max(0.0);
            let above = (ascent + half).max(image_h);
            let below = (descent + half).max(math_below);
            let baseline = top + above;
            // 只有图片的一行，列表记号的顶端与图片的顶端对齐。
            let text = atoms
                .iter()
                .any(|a| !a.space && matches!(a.kind, AtomKind::Char(_) | AtomKind::Math { .. }));
            let tall = !text && image_h > ascent + half;
            first_baseline.get_or_insert(if tall {
                top + main.cap_height
            } else {
                baseline
            });
            let height = above + below;

            let used: f32 = atoms
                .iter()
                .rev()
                .skip_while(|a| a.space)
                .map(|a| a.width)
                .sum();
            let align = match para.align {
                Align::None => inline.align,
                align => align,
            };
            let mut pen = x + match align {
                Align::Center => ((width - used) / 2.0).max(0.0),
                Align::Right => (width - used).max(0.0),
                Align::None | Align::Left => 0.0,
            };
            self.emit_line(
                atoms,
                &runs,
                &paragraph,
                &mut pen,
                baseline,
                (top, height),
                &mut links,
                out,
            );
            if let Some(source) = anchor {
                out.push(Item::Text {
                    x: pen,
                    baseline,
                    text: "".into(),
                    font: Font::new(self.prose, para.size),
                    color: para.color,
                    span: Some(Span {
                        start: self.chars,
                        advances: Arc::from([]),
                        source: Some(source),
                        jumps: None,
                    }),
                });
            }
            top += height;
        }
        self.end_paragraph();
        Flow {
            height: top - y,
            first_baseline,
        }
    }

    /// 绘制一行：同一样式连着的字合成一段文字，行内代码铺底色，删除线、链接范围一起记下。
    #[allow(clippy::too_many_arguments)]
    fn emit_line(
        &mut self,
        atoms: &[Atom],
        runs: &[RunStyle],
        paragraph: &Arc<str>,
        pen: &mut f32,
        baseline: f32,
        (top, height): (f32, f32),
        links: &mut [InlineLink],
        out: &mut Vec<Item>,
    ) {
        let mut i = 0;
        while i < atoms.len() {
            let run = atoms[i].run;
            let st = runs[run];
            let group = out.len();
            let start = *pen;
            let at = baseline - st.rise;
            let mut text = Pending::default();
            let mut j = i;
            while j < atoms.len() && atoms[j].run == run {
                let atom = &atoms[j];
                match &atom.kind {
                    AtomKind::Char(c) => {
                        if !text.range.is_empty() && text.source.is_some() != atom.source.is_some()
                        {
                            flush_text(out, &mut text, at, st, paragraph);
                        }
                        if text.range.is_empty() {
                            text.x = *pen;
                            text.start = self.chars;
                            text.range.start = atom.paragraph_at;
                            text.source = atom.source;
                        } else if let (Some(at), Some(source)) = (text.source, atom.source)
                            && source != text.next
                        {
                            let k = text.advances.len() as u32;
                            text.jumps.push((k, source.saturating_sub(at)));
                        }
                        text.next = atom.source.map_or(text.next, |s| s + c.len_utf8() as u32);
                        text.range.end = atom.paragraph_at + c.len_utf8();
                        text.advances.push(atom.width);
                        self.text.push(*c);
                        self.chars += 1;
                    }
                    AtomKind::Image { path, h, title } => {
                        flush_text(out, &mut text, at, st, paragraph);
                        out.push(Item::Image {
                            rect: Rect::new(*pen, baseline - h, atom.width, *h),
                            path: path.clone(),
                            at: atom.source.map(|s| (self.chars, s)),
                            title: title.clone(),
                        });
                    }
                    AtomKind::Math { b, tex } => {
                        flush_text(out, &mut text, at, st, paragraph);
                        let x = *pen;
                        out.extend(b.items.iter().map(|item| item.moved(x, baseline, 0)));
                        // 公式中没有可定位的字：点击公式时光标移到公式的原文处。
                        if let Some(source) = atom.source {
                            out.push(Item::Spot {
                                rect: Rect::new(x, baseline - b.asc, atom.width, b.asc + b.desc),
                                at: (self.chars, source),
                            });
                        }
                        self.text.push_str(tex);
                        self.chars += tex.chars().count();
                    }
                    AtomKind::Pad | AtomKind::Newline => {
                        flush_text(out, &mut text, at, st, paragraph)
                    }
                }
                *pen += atom.width;
                j += 1;
            }
            flush_text(out, &mut text, at, st, paragraph);
            // 末尾的空格不算进底色、删除线和链接的范围。
            let trailing: f32 = atoms[i..j]
                .iter()
                .rev()
                .take_while(|a| a.space)
                .map(|a| a.width)
                .sum();
            let end = *pen - trailing;
            if st.flags & Style::CODE != 0 && end > start {
                let m = self.frame.metrics(st.font);
                let pad = st.font.size * 0.2;
                let rect = Rect::new(
                    start,
                    baseline - m.ascent - pad,
                    end - start,
                    m.ascent + m.descent + pad * 2.0,
                );
                // 底色画在这一段的文字下面。
                let fill = Item::Fill {
                    rect,
                    color: self.colors.code_inline,
                    radius: 4.0,
                };
                out.insert(group, fill);
            }
            if (st.background.is_some() || st.flags & Style::MARK != 0) && end > start {
                let m = self.frame.metrics(st.font);
                let pad = st.font.size * 0.1;
                let rect = Rect::new(
                    start,
                    baseline - m.ascent - pad,
                    end - start,
                    m.ascent + m.descent + pad * 2.0,
                );
                // 高亮底色：优先使用行内自定义背景色，否则按主题给出默认荧光笔底色。
                let color = st.background.unwrap_or_else(|| {
                    if self.dark {
                        Color::hex(0xbb8009).alpha(0.3)
                    } else {
                        Color::hex(0xfff8c5)
                    }
                });
                if color.a > 0.0 {
                    out.insert(
                        group,
                        Item::Fill {
                            rect,
                            color,
                            radius: 2.0,
                        },
                    );
                }
            }
            if st.flags & Style::UNDERLINE != 0 && end > start {
                let thick = (st.font.size / 16.0).max(1.0);
                out.push(Item::Fill {
                    rect: Rect::new(start, baseline + st.font.size * 0.12, end - start, thick),
                    color: st.color,
                    radius: 0.0,
                });
            }
            if st.flags & Style::STRIKE != 0 && end > start {
                let thick = (st.font.size / 16.0).max(1.0);
                out.push(Item::Fill {
                    rect: Rect::new(start, baseline - st.font.size * 0.3, end - start, thick),
                    color: st.color,
                    radius: 0.0,
                });
            }
            if st.link != 0
                && let Some((url, text, title, first)) = links.get_mut(st.link as usize - 1)
            {
                out.push(Item::Link {
                    occurrence: *first.get_or_insert(out.len()),
                    rect: Rect::new(start, top, (end - start).max(1.0), height),
                    url: Arc::clone(url),
                    text: Some(Arc::clone(text)),
                    title: title.clone(),
                });
            }
            i = j;
        }
    }

    /// 返回行内文字的最长词宽、自然行宽和不能拆分或缩小的最大排版单元宽度，单位为逻辑像素。
    pub(crate) fn measure_raw(&mut self, inline: &Inline, para: Para) -> (f32, f32, f32) {
        let (atoms, _, _) = self.atoms(inline, para, f32::INFINITY);
        let (mut longest_word, mut word, mut line, mut longest_line) = (0f32, 0f32, 0f32, 0f32);
        let mut widest_atom = 0.0_f32;
        for atom in &atoms {
            if matches!(atom.kind, AtomKind::Newline) {
                longest_line = longest_line.max(line);
                line = 0.0;
                word = 0.0;
                continue;
            }
            if atom.brk {
                word = 0.0;
            }
            if !atom.space {
                word += atom.width;
                if !matches!(atom.kind, AtomKind::Image { .. }) {
                    widest_atom = widest_atom.max(atom.width);
                }
            }
            longest_word = longest_word.max(word);
            line += atom.width;
        }
        (longest_word, longest_line.max(line), widest_atom)
    }
}

/// 一行里攒着的一段同样式的文字：在整段文字中的范围、每个字的宽度、在块文字里的起点、横坐标。
#[derive(Default)]
struct Pending {
    range: Range<usize>,
    advances: Vec<f32>,
    start: usize,
    x: f32,
    /// 第一个字符在原文中的位置、原文不连续之处（见 [`Span`]）。
    source: Option<u32>,
    jumps: Vec<(u32, u32)>,
    /// 下一个字符在原文中紧跟其后的位置（字节偏移）。
    next: u32,
}

/// 攒着的一段文字（同一样式、中间没有图片）推成一项；没有原文位置的空格不画（块文字里仍然有）。
fn flush_text(
    out: &mut Vec<Item>,
    text: &mut Pending,
    baseline: f32,
    st: RunStyle,
    paragraph: &Arc<str>,
) {
    let pending = std::mem::take(text);
    if paragraph[pending.range.clone()].trim_end().is_empty() && pending.source.is_none() {
        return;
    }
    out.push(Item::Text {
        x: pending.x,
        baseline,
        text: TextSlice::new(Arc::clone(paragraph), pending.range),
        font: st.font,
        color: st.color,
        span: Some(Span {
            start: pending.start,
            advances: pending.advances.into(),
            source: pending.source,
            jumps: (!pending.jumps.is_empty()).then(|| pending.jumps.into()),
        }),
    });
}

/// `inline` 中第 `at` 个字节在原文中的位置（相对顶层块）。
fn source_of(inline: &Inline, at: usize) -> Option<u32> {
    inline.source_of(at).and_then(|s| u32::try_from(s).ok())
}

/// 返回各行的范围：按 `width`（逻辑像素）把 `atoms` 分成行。
fn break_lines(atoms: &[Atom], width: f32) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut x = 0.0;
    let mut last_break: Option<usize> = None;
    while i < atoms.len() {
        let atom = &atoms[i];
        if matches!(atom.kind, AtomKind::Newline) {
            lines.push(start..i);
            start = i + 1;
            i = start;
            x = 0.0;
            last_break = None;
            continue;
        }
        if atom.brk && i > start {
            last_break = Some(i);
        }
        // 保留 0.01 逻辑像素的余量：测得的宽度加上边距再减去（表格的列宽）会产生浮点误差，
        // 恰好放得下的最后一个字符不应折到下一行。
        if x + atom.width > width + 0.01 && i > start && !atom.space {
            // 没有可断处、只能在字与字之间强制断行时，若下一行将以不能出现在行首的标点或行内代码
            // 结尾的留白开头，断点向前移一个字，使它与前一个字一起换行；行内代码开头的留白不留在
            // 行尾。
            let forced = |mut at: usize| {
                while at > start + 1
                    && (atoms[at].joined
                        || match atoms[at].kind {
                            AtomKind::Char(c) => no_break_before(c),
                            AtomKind::Pad => !atoms[at].brk,
                            _ => false,
                        })
                {
                    at -= 1;
                }
                if at > start + 1
                    && matches!(atoms[at - 1].kind, AtomKind::Pad)
                    && atoms[at - 1].brk
                {
                    at -= 1;
                }
                // 一个字素簇比整行还宽时，整个簇留在这一行。
                while at < atoms.len() && atoms[at].joined {
                    at += 1;
                }
                at
            };
            let at = last_break
                .filter(|&b| b > start)
                .unwrap_or_else(|| forced(i));
            lines.push(start..at);
            start = at;
            while start < atoms.len() && atoms[start].space {
                start += 1;
            }
            i = start;
            x = 0.0;
            last_break = None;
            continue;
        }
        x += atom.width;
        i += 1;
    }
    if start < atoms.len() || lines.is_empty() {
        lines.push(start..atoms.len());
    }
    lines
}

/// 在词与词之间不写空格的文字中标出词边界（见 [`words::word_breaks`]），这些位置可以换行。
fn mark_word_breaks(atoms: &mut [Atom]) {
    let spaceless = |a: &Atom| matches!(a.kind, AtomKind::Char(c) if words::spaceless(c));
    if !atoms.iter().any(spaceless) {
        return;
    }
    // 图片、公式、留白和换行记作对象替换符（U+FFFC），词不跨过这些原子。
    let mut text = String::new();
    let mut starts = Vec::with_capacity(atoms.len());
    for atom in atoms.iter() {
        starts.push(text.len());
        text.push(match atom.kind {
            AtomKind::Char(c) => c,
            _ => '\u{fffc}',
        });
    }
    for at in words::word_breaks(&text) {
        if let Ok(i) = starts.binary_search(&at)
            && !atoms[i].joined
        {
            atoms[i].brk = true;
        }
    }
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// 中日韩文字和全角标点：每个字前后都可以换行。
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
        | 0x20000..=0x2FA1F)
}

/// 是否可以在字 `p` 与紧随其后的 `c` 之间换行。
///
/// 空格之后、中日韩文字前后可以换行；`c` 不能出现在行首时不换行；`p` 不能出现在行尾时，除非
/// `p` 是空格，否则不换行。
fn can_break(p: char, c: char) -> bool {
    (is_space(p) || is_cjk(p) || is_cjk(c))
        && !no_break_before(c)
        && (is_space(p) || !no_break_after(p))
}

/// 标点 `c` 是否不能出现在行首。
///
/// 包括中点 `·`、`・`：用空格隔开的中点作为分隔符时，留在前一个词所在行的末尾。
fn no_break_before(c: char) -> bool {
    "，。．、；：？！）〕］｝」』】》〉〗〙〟…‥—”’»›,.;:?!)]}%·・".contains(c)
}

/// 前一个原子是否允许在其后换行（前置开括号等行尾禁则标点后不断行）。
fn can_break_after_last(atoms: &[Atom]) -> bool {
    match atoms.last().map(|a| &a.kind) {
        Some(AtomKind::Char(p)) => !no_break_after(*p),
        None => false,
        _ => true,
    }
}

/// 标点 `c` 是否不能出现在行尾。
fn no_break_after(c: char) -> bool {
    "（〔［｛「『【《〈〖〘〝“‘«‹([{".contains(c)
}

/// 行内图片显示面积的上限（逻辑像素的平方）。
///
/// 图片按显示大小分配像素，显示大小取自文档（`height` 属性、SVG 自身的尺寸），不限制时一张
/// 图即可要求任意多的内存。取自调参：1600 万相当于 800 × 20000 的长截图，更大的图按比例
/// 缩小；长边因此不超过 1600 万，仍可由 `f32` 逐一表示。
const MAX_IMAGE_AREA: f32 = 16_000_000.0;

/// 返回把 `width` × `height`（逻辑像素，均不小于 1）按比例缩小到 [`MAX_IMAGE_AREA`] 以内的
/// 大小，每边至少 1 像素；已在上限以内时原样返回。
fn bounded(width: f32, height: f32) -> (f32, f32) {
    let shrink = (MAX_IMAGE_AREA / (width * height)).sqrt();
    if shrink >= 1.0 {
        return (width, height);
    }
    let side = |side: f32| (side * shrink).floor().clamp(1.0, MAX_IMAGE_AREA);
    (side(width), side(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinsoku_prevents_breaks_around_inline_objects_and_code_padding() {
        let mut atoms = Vec::new();
        Cx::push_char(&mut atoms, '（', 0, None);
        assert!(!can_break_after_last(&atoms));

        // 模拟行内代码首尾留白：前置 `（` 与代码之间不换行，代码与后续 `）` / `。` 之间也不换行。
        atoms.push(Atom {
            kind: AtomKind::Pad,
            paragraph_at: 0,
            width: 4.0,
            run: 0,
            brk: can_break_after_last(&atoms),
            joined: false,
            space: false,
            source: None,
        });
        Cx::push_char(&mut atoms, 'x', 0, None);
        atoms.push(Atom {
            kind: AtomKind::Pad,
            paragraph_at: 0,
            width: 4.0,
            run: 0,
            brk: false,
            joined: false,
            space: false,
            source: None,
        });
        Cx::push_char(&mut atoms, '）', 0, None);
        Cx::push_char(&mut atoms, '。', 0, None);
        Cx::push_char(&mut atoms, '文', 0, None);

        assert!(!atoms[1].brk); // `（` 后紧跟代码前置 Pad 不折行
        assert!(!atoms[4].brk); // 代码尾 Pad 后紧跟 `）` 不折行
        assert!(!atoms[5].brk); // `）` 后紧跟 `。` 不折行
        assert!(atoms[6].brk); // `。` 后正文 `文` 允许折行
    }
}
