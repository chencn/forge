//! 编辑区、预览和背景图的外观选项。

/// 何时显示空格和制表符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderWhitespace {
    /// 不显示。
    None,
    /// 显示制表符和空格，但省略行内孤立的空格。
    Boundary,
    /// 只显示选中文字里的。
    #[default]
    Selection,
    /// 只显示行首的。
    Leading,
    /// 只显示行尾的。
    Trailing,
    /// 全部显示。
    All,
}

impl RenderWhitespace {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [RenderWhitespace; 6] = [
        RenderWhitespace::None,
        RenderWhitespace::Boundary,
        RenderWhitespace::Selection,
        RenderWhitespace::Leading,
        RenderWhitespace::Trailing,
        RenderWhitespace::All,
    ];
}

/// 括号对引导线显示哪些括号对。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BracketGuides {
    /// 不显示。
    #[default]
    Off,
    /// 只显示光标所在的括号对。
    Active,
    /// 显示所有括号对。
    All,
}

impl BracketGuides {
    /// 全部取值，顺序与设置中菜单的顺序一致。
    pub const ALL: [Self; 3] = [Self::Off, Self::Active, Self::All];
}

/// 编辑区光标的形状；开启 Vim 模式时只用于插入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorStyle {
    /// 字符之间的竖线。
    #[default]
    Line,
    /// 覆盖光标处字符的实心块。
    Block,
    /// 光标处字符下方的横线。
    Underline,
}

impl CursorStyle {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [CursorStyle; 3] = [
        CursorStyle::Line,
        CursorStyle::Block,
        CursorStyle::Underline,
    ];
}

/// 光标移动的动画方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmoothCaret {
    /// 不播放动画，光标直接出现在新位置。
    #[default]
    Off,
    /// 几乎立即落到新位置，再缓缓停住；连续移动时也不显得滞后。
    Snappy,
    /// 沿整段距离平滑移动，远距离跳转时也看得清方向。
    Gliding,
}

impl SmoothCaret {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [SmoothCaret; 3] = [SmoothCaret::Off, SmoothCaret::Snappy, SmoothCaret::Gliding];

    /// 返回配置文件中的写法。
    pub fn as_str(self) -> &'static str {
        match self {
            SmoothCaret::Off => "off",
            SmoothCaret::Snappy => "snappy",
            SmoothCaret::Gliding => "gliding",
        }
    }

    /// 读配置文件中的写法；不认识时返回 `None`。
    pub fn from_value(value: &str) -> Option<Self> {
        match value {
            "off" => Some(SmoothCaret::Off),
            "snappy" => Some(SmoothCaret::Snappy),
            "gliding" => Some(SmoothCaret::Gliding),
            _ => None,
        }
    }
}

/// Markdown 预览正文的最大宽度：更宽的预览中正文居中、两侧留白。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextWidth {
    /// 适合连续阅读的宽度。
    #[default]
    Standard,
    /// 比标准宽，适合宽表格和代码较多的文档。
    Wide,
    /// 铺满预览区域。
    Full,
}

impl TextWidth {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [TextWidth; 3] = [TextWidth::Standard, TextWidth::Wide, TextWidth::Full];
}

/// 分栏时预览所在的位置：左右分栏时在右侧或左侧，上下分栏时在下方或上方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplitPosition {
    /// 右侧。
    #[default]
    Right,
    /// 左侧。
    Left,
    /// 下方。
    Bottom,
    /// 上方。
    Top,
}

impl SplitPosition {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [SplitPosition; 4] = [Self::Right, Self::Left, Self::Bottom, Self::Top];

    /// 是否上下分栏。
    pub fn vertical(self) -> bool {
        matches!(self, Self::Bottom | Self::Top)
    }

    /// 预览是否在前（左侧或上方），源代码在后。
    pub fn preview_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

/// 背景图在窗口中的显示方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackgroundFit {
    /// 等比缩放并裁剪，铺满窗口。
    #[default]
    Fill,
    /// 等比缩放到整张可见。
    Fit,
    /// 拉伸到窗口的大小。
    Stretch,
    /// 按原始大小平铺。
    Tile,
}

impl BackgroundFit {
    /// 全部选项，顺序与设置中菜单的顺序一致。
    pub const ALL: [BackgroundFit; 4] = [
        BackgroundFit::Fill,
        BackgroundFit::Fit,
        BackgroundFit::Stretch,
        BackgroundFit::Tile,
    ];
}
