//! 字体菜单中悬停的字体名以该字体自己的字形显示。字形轮廓由后台从字体文件中读出，读出之前以界面
//! 字体显示。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cpui_render::{FontSpec, OutlineFont, OutlineFonts};
use zeno::{Command, Point};

use crate::app::{App, UserEvent};

/// 以图形符号代替字母的字体：用自己的字形显示时认不出名称，以界面字体显示。
const SYMBOL_FONTS: &[&str] = &[
    "Bodoni Ornaments",
    "Bookshelf Symbol 7",
    "Marlett",
    "MS Outlook",
    "MS Reference Specialty",
    "MT Extra",
    "Symbol",
    "Webdings",
    "Wingdings",
    "Wingdings 2",
    "Wingdings 3",
];

/// 一个字体名的字形轮廓，长度以字号为单位，原点在基线左端，y 轴向下。
#[derive(Debug)]
pub(crate) struct FontSample {
    /// 各个字形依次排开的轮廓。
    pub outline: Vec<Command>,
    /// 总宽度。
    pub width: f32,
}

impl FontSample {
    fn new(fonts: &OutlineFonts, family: &str) -> Self {
        let specs = [FontSpec::Name(family.to_owned())];
        let (mut outline, mut width) = (Vec::new(), 0.0);
        for c in family.chars() {
            let Some(glyph) = fonts.glyph(OutlineFont::new(&specs), c) else {
                continue;
            };
            let at = |p: Point| Point::new(p.x + width, p.y);
            outline.extend(glyph.outline.iter().map(|command| match *command {
                Command::MoveTo(p) => Command::MoveTo(at(p)),
                Command::LineTo(p) => Command::LineTo(at(p)),
                Command::QuadTo(a, p) => Command::QuadTo(at(a), at(p)),
                Command::CurveTo(a, b, p) => Command::CurveTo(at(a), at(b), at(p)),
                Command::Close => Command::Close,
            }));
            width += glyph.advance;
        }
        Self { outline, width }
    }
}

/// 一个菜单中已读出的字体名，随菜单关闭而释放。
#[derive(Debug, Clone, Default)]
pub(crate) struct FontSamples(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    ready: HashMap<String, Arc<FontSample>>,
    /// 最近一次绘制时悬停着但还没有读出的字体。
    wanted: Option<String>,
    loading: bool,
}

impl FontSamples {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 字体 `family` 的名称，还没有读出时为 `None`，并记下需要读取。
    pub(crate) fn get(&self, family: &str) -> Option<Arc<FontSample>> {
        if SYMBOL_FONTS.contains(&family) {
            return None;
        }
        let mut state = self.state();
        let ready = state.ready.get(family).cloned();
        if ready.is_none() {
            state.wanted = Some(family.to_owned());
        }
        ready
    }
}

impl App {
    /// 在后台读取 `samples` 中需要的字体，读完后重绘。同时只读取一次，期间划过的字体不排队。
    pub(crate) fn load_font_samples(&mut self, samples: &FontSamples) {
        let family = {
            let mut state = samples.state();
            let Some(family) = state.wanted.take().filter(|_| !state.loading) else {
                return;
            };
            state.loading = true;
            family
        };
        let samples = samples.clone();
        self.spawn_then(UserEvent::FontSamplesRead, move || {
            let sample = Arc::new(FontSample::new(&OutlineFonts::new(), &family));
            let mut state = samples.state();
            state.ready.insert(family, sample);
            state.loading = false;
        });
    }
}
