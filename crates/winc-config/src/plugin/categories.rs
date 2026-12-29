//! 清单中的插件分类，由作者声明，供插件列表筛选和搜索。

use winc_i18n::t;

use super::issue::{Expected, Issue, Reason, Report, choice, quoted};
use super::keys::CATEGORY_NAMES;
use crate::Json;

/// 插件的一个分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// 编程语言。
    Languages,
    /// 界面语言。
    Localizations,
    /// 主题与图标。
    Themes,
    /// 代码片段。
    Snippets,
    /// 格式化与修复。
    Formatters,
    /// 调试。
    Debuggers,
    /// 版本管理。
    SourceControl,
    /// 文件查看器。
    Viewers,
    /// 数据库。
    Databases,
    /// 人工智能。
    Ai,
    /// 工具。
    Tools,
}

impl Category {
    /// 全部分类，按界面显示的顺序排列。
    pub const ALL: [Self; 11] = [
        Self::Languages,
        Self::Localizations,
        Self::Themes,
        Self::Snippets,
        Self::Formatters,
        Self::Debuggers,
        Self::SourceControl,
        Self::Viewers,
        Self::Databases,
        Self::Ai,
        Self::Tools,
    ];

    /// 返回清单和市场索引中使用的名称。
    pub fn key(self) -> &'static str {
        CATEGORY_NAMES[self as usize]
    }

    /// 返回名称对应的分类。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|category| category.key() == key)
    }

    /// 返回界面中显示的名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::Languages => t!("config-plugin-category-languages"),
            Self::Localizations => t!("config-plugin-category-localizations"),
            Self::Themes => t!("config-plugin-category-themes"),
            Self::Snippets => t!("config-plugin-category-snippets"),
            Self::Formatters => t!("config-plugin-category-formatters"),
            Self::Debuggers => t!("config-plugin-category-debuggers"),
            Self::SourceControl => t!("config-plugin-category-source-control"),
            Self::Viewers => t!("config-plugin-category-viewers"),
            Self::Databases => t!("config-plugin-category-databases"),
            Self::Ai => t!("config-plugin-category-ai"),
            Self::Tools => t!("config-plugin-category-tools"),
        }
    }
}

/// 读取清单的 `categories`，没有时为空。未知和重复的分类记为问题并忽略。
pub(super) fn read(root: &Json, report: &mut Report) -> Vec<Category> {
    let Some(value) = root.get("categories") else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        let issue = Issue::from(Reason::Type(Expected::Strings)).at("categories");
        report.top(issue, true);
        return Vec::new();
    };
    let mut found = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let category = choice(item, CATEGORY_NAMES).and_then(|name| {
            Category::from_key(name)
                .filter(|category| !found.contains(category))
                .ok_or_else(|| Reason::Duplicate(quoted(name)).into())
        });
        match category {
            Ok(category) => found.push(category),
            Err(issue) => report.top(issue.index(index).at("categories"), true),
        }
    }
    found.sort_unstable();
    found
}
