//! Forge 自有的 IDEA Islands Dark 主题：单独一份，不覆盖上游的 Winc 夜航。
//!
//! 配色取自同步前 forge 中改过的夜航 tokens（外框 #26282C、卡片 #191A1C）。
//! 以后同步上游 winc-theme 时整目录重抄，再重放本文件与挂接补丁
//! （lib.rs 的 mod/use 与三个 forge 布局数值、list.rs 的 BUILT_INS 一条、
//! kinds.rs 的 forge-project、custom.rs 的默认深色断言、winc-i18n 显示名），
//! 以及 git 第六档 ignored 专属色（Tokens.git 扩到 [Color; 6]、Palette.git_ignored、
//! custom.rs 的 GIT_KEYS 加 "ignored"、vscode/colors.rs 的 Git(5) 映射、17 个内置主题
//! 各补一个 ignored 值、winc-app 文件树 is_ignored 改用 git_ignored；上游只有五档，
//! 整目录重抄会把这一档冲掉，须逐项重放，IDEA 值固定 #D69A6B）。

use super::*;

const fn hex(rgb: u32) -> Color {
    Color::hex(rgb)
}

/// 「IDEA Islands Dark」：Forge 的默认深色主题。
pub static IDEA_ISLANDS_DARK: Palette = Palette::build(IDEA_TOKENS);

pub(super) const IDEA_TOKENS: Tokens = Tokens {
    overrides: custom::Overrides::NONE,
    dark: true,
    // 采用 Forge（IDEA Islands Dark）的配色：外框 #26282c、卡片 #191a1c。
    frame: hex(0x26282C),
    card: hex(0x191A1C),
    popup: hex(0x26282C),
    text: hex(0xDFE1E5),
    text_muted: hex(0x9FA2A8),
    text_dim: hex(0x73767C),
    accent: hex(0x3871E1),
    accent_fill: hex(0x3871E1),
    selection: hex(0x2A4371),
    gutter: [hex(0x4B5059), hex(0x9DA0A6)],
    error: hex(0xF57E84),
    warning: hex(0xD59637),
    git: [
        hex(0x70AEFF),
        hex(0x73BD79),
        hex(0x6F737A),
        hex(0xDE6A66),
        hex(0xE88F89),
        hex(0xD69A6B),
    ],
    diff: [None; 3],
    tinted_tab: true,
    tinted_rows: true,
    syntax: [
        hex(0xBCBEC4),
        hex(0xCF8E6D),
        hex(0xBCBEC4),
        hex(0x6AAB73),
        hex(0x2AACB8),
        hex(0x7A7E85),
        hex(0x56A8F5),
        hex(0xB3AE60),
        hex(0xC77DBB),
        hex(0x78AEF2),
    ],
    syntax_extra: [None; EXTRA_SYNTAX_COUNT],
    ansi: [
        hex(0x2A2E36),
        hex(0xEC7A7A),
        hex(0x8EC48A),
        hex(0xDDBB6E),
        hex(0x6FA6EE),
        hex(0xC890D0),
        hex(0x5FC6C2),
        hex(0xC9CED6),
        hex(0x6B7280),
        hex(0xF59A98),
        hex(0xA6D6A0),
        hex(0xEBCD88),
        hex(0x91BCF5),
        hex(0xDAAAE0),
        hex(0x80DAD6),
        hex(0xEEF0F4),
    ],
};

/// 窗口最上方 IDE 工具栏的高度（逻辑像素）：应用标记、工程、分支、运行和窗口按钮都在这一行，
/// 位于所有卡片之上。Forge 独有，上游 winc-theme 没有这一行工具栏。
pub const TOOLBAR_H: f32 = 40.0;
/// 左侧活动栏的宽度：只放图标按钮，位于工具栏下方、状态栏上方。Forge 独有。
pub const RAIL_W: f32 = 38.0;
/// 活动栏上图标按钮的边长。Forge 独有。
pub const RAIL_BUTTON: f32 = 30.0;
/// 活动栏上相邻按钮的间距。Forge 独有。
pub const RAIL_GAP: f32 = 4.0;
/// 活动栏顶部、底部到第一、最后一个按钮的留白。Forge 独有。
pub const RAIL_PAD: f32 = 6.0;
/// 工具栏上的小按钮（侧栏开关、搜索、设置、运行）的边长。Forge 独有。
pub const TOOLBAR_BUTTON: f32 = 25.0;

/// 活动项底色（浅色 #DDDFE4 / 深色 #40434A）：同步前 forge 的 `Palette::bg_active`，
/// 上游 Palette 没有这个字段，单独留在这里，颜色不变。
pub fn bg_active(palette: &Palette) -> Color {
    Color::hex(if palette.dark { 0x40434A } else { 0xDDDFE4 })
}
