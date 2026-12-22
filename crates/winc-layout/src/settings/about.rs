//! 「关于」页的几何与内容：产品信息、版本号与各链接。

use winc_i18n::t;

use super::Setting;
use crate::{SETTINGS_GLYPH_PAD, SETTINGS_LOGO};
use cpui_render::Rect;

/// Winc 官网地址：点击「基于 Winc」时打开。
pub const WINC_URL: &str = "https://winc.si";

/// 社区群组（Telegram）的地址。
const COMMUNITY_URL: &str = "https://t.me/deeix_chat";

/// Discord 社区的邀请地址。
const DISCORD_URL: &str = "https://discord.gg/6jd567tUkH";

/// 官网赞助页的地址：页面上列出各种赞助方式，渠道变化时不必改动应用。
const SPONSOR_URL: &str = "https://winc.si/sponsor";

/// 链接文字与其后外链箭头之间的距离，加上箭头的宽度（逻辑像素）。
pub const LINK_ICON_W: f32 = 6.0 + 9.0;

/// 产品名称，与 README 的标题和 macOS 应用包的显示名一致：显示在「关于」页顶部、开始页，
/// 以及没有打开目录时的窗口标题中。命令行命令仍是小写的 `winc`。
pub const PRODUCT_NAME: &str = "Forge";

/// 「关于」页顶部产品信息的各部分：图标、名称所在的行、版本号所在的行，水平居中。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProductParts {
    /// 产品图标，边长 [`SETTINGS_LOGO`]。
    pub logo: Rect,
    /// 名称所在的行。
    pub name: Rect,
    /// 产品说明所在的行。
    pub tagline: Rect,
    /// 版本号所在的行。
    pub version: Rect,
}

impl ProductParts {
    /// 根据产品信息一行 `row` 计算各部分的位置（见 [`SETTINGS_PRODUCT_H`]）。
    pub fn new(row: Rect) -> ProductParts {
        let x = (row.x + (row.w - SETTINGS_LOGO) / 2.0).round();
        let logo = Rect::new(x, row.y + 18.0, SETTINGS_LOGO, SETTINGS_LOGO);
        let name = Rect::new(row.x, logo.bottom() + 8.0, row.w, 28.0);
        let tagline = Rect::new(row.x, name.bottom() + 1.0, row.w, 18.0);
        let version = Rect::new(row.x, tagline.bottom() + 1.0, row.w, 24.0);
        ProductParts {
            logo,
            name,
            tagline,
            version,
        }
    }

    /// 返回版本号实际占的区域：宽为文字宽 `text_w` 加左右各 10 的内边距，水平居中；悬停底色和
    /// 点击范围都取这一块。
    pub fn version_area(&self, text_w: f32) -> Rect {
        let w = (text_w + 20.0).min(self.version.w);
        let x = self.version.x + (self.version.w - w) / 2.0;
        Rect::new(x, self.version.y, w, self.version.h)
    }

    /// 返回产品说明（「基于 Winc ↗」）实际占的区域：内容宽 `content_w` 加左右各 10 的内边距，
    /// 水平居中；悬停底色和点击范围都取这一块。
    pub fn tagline_area(&self, content_w: f32) -> Rect {
        let w = (content_w + 20.0).min(self.tagline.w);
        let x = self.tagline.x + (self.tagline.w - w) / 2.0;
        Rect::new(x, self.tagline.y, w, self.tagline.h)
    }
}

/// 返回「关于」页顶部产品说明一行，例如「基于 Winc」。
pub fn tagline() -> &'static str {
    t!("settings-about-tagline")
}

/// 返回「关于」页顶部版本号一行的文字，例如「版本 2.0 (x86_64)」。
pub fn version_line() -> String {
    t!("settings-version-line", version = version_label())
}

/// 返回「关于」页最下方的版权与许可声明，许可证取自 `Cargo.toml` 的 `license`。
///
/// 与「开源许可」一行的全文链接一起，构成交互界面应显示的法律声明（GPL 第 0 条）。
pub fn legal_line() -> String {
    t!("settings-legal", license = env!("CARGO_PKG_LICENSE"))
}

/// 返回「关于」页中链接的显示名（如「chencn/forge」）；不是链接时返回 `None`。
///
/// 官网、仓库和许可证取自 `Cargo.toml` 的 `homepage`、`repository` 和 `license`；更新日志在
/// 应用内打开，显示「查看」。
pub fn about_value(setting: Setting) -> Option<String> {
    let text = match setting {
        Setting::ReleaseNotes => return Some(t!("settings-release-notes-view").to_owned()),
        Setting::Website => env!("CARGO_PKG_HOMEPAGE"),
        Setting::Repository => env!("CARGO_PKG_REPOSITORY"),
        Setting::Community => COMMUNITY_URL,
        Setting::Discord => DISCORD_URL,
        Setting::Sponsor => SPONSOR_URL,
        Setting::License => env!("CARGO_PKG_LICENSE"),
        _ => return None,
    };
    let text = text.trim_start_matches("https://");
    Some(text.strip_prefix("github.com/").unwrap_or(text).to_owned())
}

/// 返回「关于」页中链接的地址；不是链接时返回 `None`。许可证链接到仓库中的许可证全文。
pub fn about_link(setting: Setting) -> Option<String> {
    let repository = env!("CARGO_PKG_REPOSITORY");
    Some(match setting {
        Setting::Website => env!("CARGO_PKG_HOMEPAGE").to_owned(),
        Setting::Repository => repository.to_owned(),
        Setting::Community => COMMUNITY_URL.to_owned(),
        Setting::Discord => DISCORD_URL.to_owned(),
        Setting::Sponsor => SPONSOR_URL.to_owned(),
        Setting::License => format!("{repository}/blob/HEAD/LICENSE"),
        _ => return None,
    })
}

/// 返回链接实际占的区域：右缘与控件 `control` 对齐，宽为内容宽 `content` 加左右内边距，不超过
/// 控件；悬停底色和点击范围都取这一块。
pub fn value_area(control: Rect, content: f32) -> Rect {
    let w = (content + 10.0 + SETTINGS_GLYPH_PAD).min(control.w);
    Rect::new(control.right() - w, control.y, w, control.h)
}

/// 「关于」页的版本号：版本和处理器架构，例如「0.1.368 (arm64)」。
pub fn version_label() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{} ({arch})", winc_version::VERSION)
}
