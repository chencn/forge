//! 「幕」系列主题：为窗口背景图设计的两深两浅四套配色。
//!
//! 背景图透出后，文字下方的底色不再是单一的颜色。取色时按最不利的情况约束对比度：背景图的
//! 不透明度为 30%，深色主题下方是纯白的图，浅色主题下方是纯黑的图，此时正文至少 6.5:1，各语法色
//! 至少 4.5:1（WCAG AA），注释和次要文字至少 3:1。因此深色主题的语法色比一般主题更亮、彩度更低，
//! 浅色主题的更深。底色取中性的冷色或暖色，不带明显的色相，以免与图片的颜色冲突；浮层的底色与
//! 卡片不同，浮层因而保持不透明。

use super::*;

const fn hex(rgb: u32) -> Color {
    Color::hex(rgb)
}

/// 「夜幕」：冷色的近黑底，蓝色强调色，适合冷色调或颜色丰富的图片。
pub static VEIL_NIGHT: Palette = Palette::build(VEIL_NIGHT_TOKENS);

pub(super) const VEIL_NIGHT_TOKENS: Tokens = Tokens {
    dark: true,
    frame: hex(0x0A0B0D),
    card: hex(0x101114),
    popup: hex(0x1C1E23),
    text: hex(0xF4F5F8),
    text_muted: hex(0xA8AFBC),
    text_dim: hex(0x828995),
    accent: hex(0x8DBBFF),
    accent_fill: hex(0x3A6FCC),
    selection: hex(0x2B4A78),
    gutter: [hex(0x848992), hex(0xC9CFD7)],
    error: hex(0xFFBFBF),
    warning: hex(0xF1C97B),
    git: [
        hex(0x90BCF6),
        hex(0x66D0A8),
        hex(0xF7A494),
        hex(0xE4A2EA),
        hex(0x66D0A8),
    ],
    diff: [None; 3],
    syntax_extra: [None; EXTRA_SYNTAX_COUNT],
    tinted_tab: true,
    syntax: [
        hex(0xF4F5F8),
        hex(0xF5C5A1),
        hex(0x7FE3DE),
        hex(0xA3DBB3),
        hex(0xE3C4E8),
        hex(0xA2A9B6),
        hex(0xA3D3FF),
        hex(0xF0D987),
        hex(0xFFBDC8),
        hex(0x8DBBFF),
    ],
    ansi: [
        hex(0x2A2E36),
        hex(0xF7A494),
        hex(0xA3DBB3),
        hex(0xF0D987),
        hex(0x90BCF6),
        hex(0xE3C4E8),
        hex(0x7FE3DE),
        hex(0xD5DAE2),
        hex(0x808794),
        hex(0xFFBFBF),
        hex(0xB9E8C6),
        hex(0xF7E6A6),
        hex(0xB4D4FF),
        hex(0xEED6F2),
        hex(0xA6F0EC),
        hex(0xF4F5F8),
    ],
};

/// 「檀幕」：暖色的近黑底，琥珀色强调色，适合暖色调的图片；色相与「夜幕」错开，函数用金色。
pub static VEIL_UMBER: Palette = Palette::build(VEIL_UMBER_TOKENS);

pub(super) const VEIL_UMBER_TOKENS: Tokens = Tokens {
    dark: true,
    frame: hex(0x0D0B09),
    card: hex(0x14110E),
    popup: hex(0x221D18),
    text: hex(0xF8F5EF),
    text_muted: hex(0xB8AD9E),
    text_dim: hex(0x91877A),
    accent: hex(0xF0B463),
    accent_fill: hex(0x9A5E14),
    selection: hex(0x4A3A22),
    gutter: [hex(0x8F887D), hex(0xD7CDBE)],
    error: hex(0xFFBFB7),
    warning: hex(0xF2C96D),
    git: [
        hex(0x92BDEF),
        hex(0x8FCB8A),
        hex(0xF5A691),
        hex(0xE2A6DA),
        hex(0x8FCB8A),
    ],
    diff: [None; 3],
    syntax_extra: [None; EXTRA_SYNTAX_COUNT],
    tinted_tab: true,
    syntax: [
        hex(0xF8F5EF),
        hex(0xF6C4A6),
        hex(0x9FDACB),
        hex(0xC1D79D),
        hex(0xEAC4DA),
        hex(0xB0A89C),
        hex(0xF2CE7A),
        hex(0xB7D1F2),
        hex(0xF7C3B6),
        hex(0xF0B463),
    ],
    ansi: [
        hex(0x2E2924),
        hex(0xF5A691),
        hex(0xC1D79D),
        hex(0xF2CE7A),
        hex(0x92BDEF),
        hex(0xEAC4DA),
        hex(0x9FDACB),
        hex(0xDDD4C6),
        hex(0x8F887D),
        hex(0xFFBFB7),
        hex(0xD3E4B5),
        hex(0xF7DC9A),
        hex(0xB7D1F2),
        hex(0xF2D6E6),
        hex(0xB8E6DA),
        hex(0xF8F5EF),
    ],
};

/// 「雪幕」：冷色的近白底，深蓝强调色；语法色取深的宝石色，在偏暗的图片上仍然清晰。
pub static VEIL_SNOW: Palette = Palette::build(VEIL_SNOW_TOKENS);

pub(super) const VEIL_SNOW_TOKENS: Tokens = Tokens {
    dark: false,
    frame: hex(0xEDEFF2),
    card: hex(0xFCFCFD),
    popup: hex(0xFFFFFF),
    text: hex(0x14171C),
    text_muted: hex(0x4C5462),
    text_dim: hex(0x717986),
    accent: hex(0x194DA8),
    accent_fill: hex(0x194DA8),
    selection: hex(0xC4D8F7),
    gutter: [hex(0x737883), hex(0x2C323C)],
    error: hex(0x831C16),
    warning: hex(0x5E3D00),
    git: [
        hex(0x194DA8),
        hex(0x0F5D3E),
        hex(0x942D19),
        hex(0x84288F),
        hex(0x0F5D3E),
    ],
    diff: [None; 3],
    syntax_extra: [None; EXTRA_SYNTAX_COUNT],
    tinted_tab: true,
    syntax: [
        hex(0x14171C),
        hex(0x70310A),
        hex(0x064B4E),
        hex(0x164D2A),
        hex(0x602E76),
        hex(0x565E6B),
        hex(0x14408A),
        hex(0x574000),
        hex(0x792441),
        hex(0x14408A),
    ],
    ansi: [
        hex(0x14171C),
        hex(0x942D19),
        hex(0x164D2A),
        hex(0x574000),
        hex(0x14408A),
        hex(0x602E76),
        hex(0x064B4E),
        hex(0x565E6B),
        hex(0x4C5462),
        hex(0xB3261E),
        hex(0x1E6B3A),
        hex(0x7A5A00),
        hex(0x1A56B8),
        hex(0x7A3A96),
        hex(0x08676B),
        hex(0xB4B9C2),
    ],
};

/// 「纱幕」：暖色的近白底，棕色强调色，适合暖色调的图片；色相与「雪幕」错开，函数用深琥珀色。
pub static VEIL_LINEN: Palette = Palette::build(VEIL_LINEN_TOKENS);

pub(super) const VEIL_LINEN_TOKENS: Tokens = Tokens {
    dark: false,
    frame: hex(0xF0ECE4),
    card: hex(0xFDFBF7),
    popup: hex(0xFFFFFF),
    text: hex(0x1C1814),
    text_muted: hex(0x574E42),
    text_dim: hex(0x7D7365),
    accent: hex(0x7C4307),
    accent_fill: hex(0x7C4307),
    selection: hex(0xF0DDBF),
    gutter: [hex(0x80786B), hex(0x362F27)],
    error: hex(0x801F16),
    warning: hex(0x5E3D00),
    git: [
        hex(0x225097),
        hex(0x305C26),
        hex(0x90321C),
        hex(0x82317C),
        hex(0x305C26),
    ],
    diff: [None; 3],
    syntax_extra: [None; EXTRA_SYNTAX_COUNT],
    tinted_tab: true,
    syntax: [
        hex(0x1C1814),
        hex(0x742D0B),
        hex(0x164B48),
        hex(0x334A13),
        hex(0x6A2D5C),
        hex(0x655C4F),
        hex(0x5C3E00),
        hex(0x1F437B),
        hex(0x7B2435),
        hex(0x5C3E00),
    ],
    ansi: [
        hex(0x1C1814),
        hex(0x90321C),
        hex(0x334A13),
        hex(0x5C3E00),
        hex(0x1F437B),
        hex(0x6A2D5C),
        hex(0x164B48),
        hex(0x655C4F),
        hex(0x574E42),
        hex(0xB02A1E),
        hex(0x4A6B1C),
        hex(0x7A5200),
        hex(0x2A5CA8),
        hex(0x8A3A78),
        hex(0x1F6A66),
        hex(0xBDB5A8),
    ],
};
