//! 插件清单中的运行平台及继承规则。

use crate::Json;

use super::issue::{Expected, Issue, Reason, choice, quoted};
use super::keys::PLATFORM_NAMES;

/// 插件支持的操作系统。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// macOS。
    Macos = 1,
    /// Linux（含 WSL）。
    Linux = 2,
    /// Windows。
    Windows = 4,
}

impl Platform {
    /// 本机操作系统。
    pub const LOCAL: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else {
        Self::Linux
    };

    /// 返回清单中使用的系统名称，也是 `${host:os}` 的取值。
    pub fn key(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    /// 返回界面中使用的系统名称。
    pub fn name(self) -> &'static str {
        match self {
            Self::Macos => "macOS",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }
}

/// 清单项适用的系统集合。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Platforms(u8);

impl From<Platform> for Platforms {
    fn from(platform: Platform) -> Self {
        Self(platform as u8)
    }
}

impl Platforms {
    /// 未限定平台的清单项。
    pub const ALL: Self = Self(7);
    /// 尚未识别的 Unix 主机需要同时适用的系统。
    pub const UNIX: Self = Self(3);

    pub(super) fn read(item: &Json, default: Self) -> Result<Self, Issue> {
        let Some(value) = item.get("platforms") else {
            return Ok(default);
        };
        let items = value
            .as_array()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)).at("platforms"))?;
        let mut found = Self::default();
        for (index, value) in items.iter().enumerate() {
            let at = |issue: Issue| issue.index(index).at("platforms");
            let name = choice(value, PLATFORM_NAMES).map_err(at)?;
            let platform = match name {
                "macos" => Platform::Macos,
                "linux" => Platform::Linux,
                _ => Platform::Windows,
            };
            if !default.contains(platform) {
                return Err(at(Reason::UndeclaredPlatform(name.to_owned()).into()));
            }
            if found.contains(platform) {
                return Err(at(Reason::Duplicate(quoted(name)).into()));
            }
            found.0 |= platform as u8;
        }
        if found.is_empty() {
            return Err(Issue::from(Reason::Empty).at("platforms"));
        }
        Ok(found)
    }

    /// 是否包含单个系统。
    pub fn contains(self, platform: Platform) -> bool {
        self.0 & platform as u8 != 0
    }

    /// 是否覆盖所给系统集合。
    pub fn includes(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// 是否没有适用系统。
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 按界面显示顺序返回所有适用系统。
    pub fn iter(self) -> impl Iterator<Item = Platform> {
        [Platform::Macos, Platform::Linux, Platform::Windows]
            .into_iter()
            .filter(move |&platform| self.contains(platform))
    }

    /// 移除另一个清单项已占用的系统。
    pub fn without(self, used: Self) -> Self {
        Self(self.0 & !used.0)
    }

    /// 加入单个系统。
    pub fn with(self, platform: Platform) -> Self {
        Self(self.0 | platform as u8)
    }

    /// 返回两个集合的并集。
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 返回两个集合的交集。
    pub fn intersect(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}
