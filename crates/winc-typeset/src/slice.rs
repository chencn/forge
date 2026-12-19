//! 文字项的内容：一段共享文字中的一个范围（[`TextSlice`]）。

use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

use cpui_render::{Color, Font, Frame, Rect};

/// 一段共享文字（`whole`）中的一个字节范围，按其中的文字使用（解引用为 `&str`）。
///
/// 一个段落拆成的各项共享整段文字：整段中的破折号、引号等标点按前后的文字选用字体，排版按整段
/// 量宽，绘制时也须按整段选字体（[`Self::draw`]），两者才一致。单独排的文字（列表记号、行号、
/// 代码）的范围是整段。
#[derive(Clone)]
pub struct TextSlice {
    /// 整段文字。
    whole: Arc<str>,
    /// 在 `whole` 中的字节范围。
    range: Range<usize>,
}

impl TextSlice {
    /// `whole` 中 `range`（字节范围）这一段。
    ///
    /// # Panics
    ///
    /// 范围越界、起点大于终点或不在字符边界上时 panic。
    pub fn new(whole: Arc<str>, range: Range<usize>) -> Self {
        assert!(whole.get(range.clone()).is_some(), "范围不在文字内");
        Self { whole, range }
    }

    /// 在 `frame` 上以 `font`、`color` 绘制，`at` 是起点在基线上的位置，裁剪到 `clip`；返回
    /// 终点的横坐标。标点按整段文字选用字体（见 [`Frame::text_in`]）。
    pub fn draw(
        &self,
        frame: &mut Frame<'_>,
        font: Font,
        at: (f32, f32),
        color: Color,
        clip: Rect,
    ) -> f32 {
        frame.text_in(font, at, &self.whole, self.range.clone(), color, clip)
    }
}

impl Deref for TextSlice {
    type Target = str;

    fn deref(&self) -> &str {
        &self.whole[self.range.clone()]
    }
}

impl AsRef<str> for TextSlice {
    fn as_ref(&self) -> &str {
        self
    }
}

impl From<&str> for TextSlice {
    fn from(text: &str) -> Self {
        Self::from(Arc::<str>::from(text))
    }
}

impl From<String> for TextSlice {
    fn from(text: String) -> Self {
        Self::from(Arc::<str>::from(text))
    }
}

impl From<Arc<str>> for TextSlice {
    fn from(whole: Arc<str>) -> Self {
        let range = 0..whole.len();
        Self { whole, range }
    }
}

impl fmt::Debug for TextSlice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}
