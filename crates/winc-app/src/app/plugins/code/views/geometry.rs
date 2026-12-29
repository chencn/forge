//! 以原始页高的前缀和定位视口，缩放时保留指针所指的页内位置。

use super::mapping::Point;
use super::*;
use crate::app::preview::images::ZOOMS;
use crate::app::preview::pdf::{GAP, MAX_PAGE_WIDTH};

const PAD: f64 = 32.0;
/// 文档页面可选的缩放倍数。
const STEPS: [f32; 7] = [0.5, 0.67, 0.8, 1., 1.25, 1.5, 2.];

#[derive(Clone, Copy)]
pub(super) struct Page {
    pub width: f64,
    pub height: f64,
    before: f64,
}

pub(super) struct Book {
    pub pages: Vec<Page>,
    stamps: Vec<Option<Arc<str>>>,
    unique: HashMap<Arc<str>, Option<usize>>,
    width: f64,
    pub text: bool,
    pub links: bool,
    pub history: Option<annotations::History>,
    /// 节点和排版结果均支持源位置映射。
    pub mapped: bool,
    /// 源文档首尾在页面中的位置，未提供时为全部页面的首尾。
    range: Option<(Point, Point)>,
    /// 页面是图片：倍数为 1 时最多按原大小显示，可选的倍数与内置图片预览相同。
    pub picture: bool,
}

impl Book {
    /// 从小到大排列的可选缩放倍数。
    pub(super) fn zooms(&self) -> &'static [f32] {
        if self.picture { &ZOOMS } else { &STEPS }
    }

    /// 最小和最大的缩放倍数。
    pub(super) fn zoom_range(&self) -> (f64, f64) {
        let zooms = self.zooms();
        (zooms[0].into(), zooms[zooms.len() - 1].into())
    }

    /// 同一视图内按内容标记和尺寸迁移，重复的标记只允许沿用原页号。
    pub(super) fn unchanged(&self, other: &Self, i: usize) -> Option<usize> {
        let stamp = self.stamps.get(i)?.as_ref()?;
        let index = match (self.unique.get(stamp)?, other.unique.get(stamp)?) {
            (Some(_), Some(j)) => *j,
            _ if other.stamps.get(i)?.as_ref() == Some(stamp) => i,
            _ => return None,
        };
        let (a, b) = (self.pages[i], other.pages[index]);
        (a.width == b.width && a.height == b.height).then_some(index)
    }

    /// 校验页数和尺寸，并按逻辑页序累计高度。
    pub fn read(value: &Json, spec: &DocumentSpec) -> Option<Self> {
        let list = value.get("pages")?.as_array()?;
        if !(1..=PAGES).contains(&list.len()) {
            return None;
        }
        let mut pages = Vec::with_capacity(list.len());
        let mut stamps = Vec::with_capacity(list.len());
        let mut unique = HashMap::new();
        let mut before = 0.0;
        let mut width: f64 = 0.0;
        for item in list {
            let dimension = |field| {
                item.get(field)?
                    .as_number()
                    .filter(|&n| (1.0..=SIDE).contains(&n))
            };
            let page = Page {
                width: dimension("width")?,
                height: dimension("height")?,
                before,
            };
            width = width.max(page.width);
            before += page.height;
            let stamp = item
                .get("stamp")
                .and_then(Json::as_str)
                .filter(|s| s.chars().nth(64).is_none())
                .map(Arc::<str>::from);
            if let Some(name) = &stamp {
                unique
                    .entry(name.clone())
                    .and_modify(|i| *i = None)
                    .or_insert(Some(pages.len()));
            }
            stamps.push(stamp);
            pages.push(page);
        }
        let has = |name| value.get("features").is_none_or(|v| includes(v, name));
        let mut book = Self {
            history: if spec.tools.is_some()
                && has("annotations")
                && value.get("readOnly").and_then(Json::as_bool) == Some(false)
            {
                Some(annotations::History::read(value, false)?)
            } else {
                None
            },
            pages,
            stamps,
            unique,
            width,
            text: spec.text && has("text"),
            links: spec.links && has("links"),
            mapped: spec.source_map && has("sourceMap"),
            range: None,
            picture: false,
        };
        if let Some(range) = value.get("sourceRange") {
            let at = |key| Point::read(range.get(key)?).filter(|p| p.valid(&book));
            book.range = Some((at("start")?, at("end")?));
        }
        Some(book)
    }
}

pub(super) struct Port {
    /// 切换窗格前记录的滚动条位置。
    pub offset: f32,
    /// 按绘制顺序排列的可见页号。
    pub visible: Vec<usize>,
    /// 键盘选中的链接仅在当前窗格生效。
    pub link: Option<(usize, usize, text::Link)>,
    /// 当前帧已绘制。
    pub seen: bool,
    /// 上一帧可见。
    pub shown: bool,
    /// 本次排版的可见画面。
    pub scene: tiles::Scene,
    /// 新版本就绪前保留的旧画面。
    pub fallback: Option<tiles::Held>,
    /// 最近一次缩放结束后的像素比例。
    pub stable: f64,
    /// 缩放期间可复用的图块比例。
    pub previous: f64,
    /// 当前目标像素比例。
    pub current: f64,
    pub area: Rect,
    pub clip: Rect,
    pub scale: f64,
    pub dpr: f32,
    pub x: f64,
    pub y: f64,
    pub max: f32,
    pub zoom: f64,
    /// 查找条遮挡时在首页上方增加的留白，使首页顶部能滚动到查找条之下。
    pub head: f64,
    pub settle: Option<Instant>,
    pub down: bool,
    pub jump: Option<(usize, f32, f32)>,
}

impl Default for Port {
    fn default() -> Self {
        Self {
            offset: 0.,
            visible: Vec::new(),
            link: None,
            seen: false,
            shown: false,
            scene: Vec::new(),
            fallback: None,
            stable: 0.,
            previous: 0.,
            current: 0.,
            area: Rect::default(),
            clip: Rect::default(),
            scale: 1.,
            dpr: 1.,
            x: 0.,
            y: 0.,
            max: 0.,
            zoom: 1.,
            head: 0.,
            settle: None,
            down: true,
            jump: None,
        }
    }
}

impl Port {
    /// 位置、缩放和排版尺寸相同的新视口，不带画面和可见页的记录。
    pub(super) fn copied(&self) -> Self {
        Self {
            offset: self.offset,
            area: self.area,
            // 首次绘制前不命中指针，纵向位置仍按视口顶部计算。
            clip: Rect::new(self.area.x, self.area.y, 0., 0.),
            scale: self.scale,
            x: self.x,
            y: self.y,
            max: self.max,
            zoom: self.zoom,
            head: self.head,
            ..Self::default()
        }
    }

    /// 页顶相对于整个视图内容的纵坐标。
    pub(super) fn top(&self, book: &Book, i: usize) -> f64 {
        PAD + self.head + book.pages[i].before * self.scale + i as f64 * f64::from(GAP)
    }

    /// 源文档首尾对应的滚动位置，末尾对齐窗格底部。
    pub(super) fn ends(&self, book: &Book) -> (f64, f64) {
        let max = f64::from(self.max);
        let Some((start, end)) = book.range else {
            return (0., max);
        };
        let start = start.offset(self, book).min(max);
        let end = end.offset(self, book) + PAD - f64::from(self.area.h);
        (start, end.clamp(start, max))
    }

    /// 二分查找与窗口纵坐标相交的首个页面。
    pub fn first(&self, book: &Book, y: f32) -> usize {
        let y = self.y + f64::from(y - self.area.y);
        let mut a = 0;
        let mut b = book.pages.len();
        while a < b {
            let m = (a + b) / 2;
            if self.top(book, m) + book.pages[m].height * self.scale < y {
                a = m + 1;
            } else {
                b = m;
            }
        }
        a.min(book.pages.len() - 1)
    }

    /// 将指定页面映射到窗口逻辑坐标。
    pub fn rect(&self, book: &Book, i: usize) -> Rect {
        let p = book.pages[i];
        let w = p.width * self.scale;
        let x = (self.content_width(book) - w) / 2. - self.x;
        Rect::new(
            self.area.x + x as f32,
            self.area.y + (self.top(book, i) - self.y) as f32,
            w as f32,
            (p.height * self.scale) as f32,
        )
    }

    fn content_width(&self, book: &Book) -> f64 {
        (book.width * self.scale + PAD * 2.).max(f64::from(self.area.w))
    }

    /// 限制横向位移，避免页面完全移出视口。
    pub fn pan(&mut self, book: &Book, dx: f32) {
        self.x =
            (self.x + f64::from(dx)).clamp(0., self.content_width(book) - f64::from(self.area.w));
    }

    /// 重算适配宽度和纵向滚动范围。
    pub fn resize(&mut self, book: &Book, area: Rect, point: Option<(f32, f32)>) {
        let (x, y) = point.unwrap_or((self.area.w / 2., 0.));
        let i = self.first(book, self.area.y + y);
        let u = (self.x + f64::from(x) - self.content_width(book) / 2.) / self.scale;
        let v = (self.y + f64::from(y) - self.top(book, i)) / self.scale;
        let initial = self.area.w == 0.;
        self.area = area;
        let most = if book.picture {
            book.width
        } else {
            f64::from(MAX_PAGE_WIDTH)
        };
        let fit = (f64::from(area.w) - 2. * PAD).clamp(1., most);
        self.scale = (fit / book.width * self.zoom).min(1e6);
        let last = book.pages.len() - 1;
        self.max = (self.top(book, last) + book.pages[last].height * self.scale + PAD
            - f64::from(area.h))
        .max(0.) as f32;
        if !initial {
            self.x = self.content_width(book) / 2. + u * self.scale
                - f64::from(point.map_or(area.w / 2., |p| p.0));
            self.y = self.top(book, i) + v * self.scale - f64::from(y);
        }
        self.pan(book, 0.);
        self.y = self.y.clamp(0., f64::from(self.max));
    }

    /// 应用外层容器保存的偏移和待处理的跳转。`covered` 为视口上沿被查找条遮挡的高度，`head` 表示
    /// 是否为此在首页上方留白：高度固定的视图随页面滚动，遮挡的高度不断变化，不留白。
    pub fn sync(&mut self, book: &Book, area: Rect, scroll: f32, (covered, head): (f32, bool)) {
        if self.y as f32 != scroll {
            self.down = f64::from(scroll) > self.y;
            self.y = f64::from(scroll);
        }
        if self.area.w != area.w || self.area.h != area.h {
            self.resize(book, area, None);
        }
        self.area = area;
        let covered = f64::from(covered);
        let head = if head { (covered - PAD).max(0.) } else { 0. };
        if head != self.head {
            // 留白变化时已显示的内容保持在原位。
            self.y += head - self.head;
            self.head = head;
            self.resize(book, area, None);
        }
        if let Some((i, x, y)) = self.jump.take() {
            let p = book.pages[i];
            let margin = (covered + f64::from(GAP)).max(PAD);
            self.y = (self.top(book, i) + f64::from(y) * self.scale - margin)
                .clamp(0., f64::from(self.max));
            self.x = (self.content_width(book) - p.width * self.scale) / 2.
                + f64::from(x) * self.scale
                - f64::from(area.w) / 2.;
            self.pan(book, 0.);
        }
    }
}
