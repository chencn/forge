//! 现场里的辅助栏：结果标签、各面板正在显示的标签和面板的状态，以及在状态文件中的读写。

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::json::Json;

/// 现场里的辅助栏。终端标签记在 [`crate::TerminalSession`] 中，大纲的位置记在配置中；用法和
/// 定义的标签不记。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuxSession {
    /// 结果标签，按标签栏上的顺序：种类（不会是大纲），是否在右侧的辅助栏。
    pub tabs: Vec<(AuxKind, bool)>,
    /// 「搜索」标签的查询和选项；没有这个标签时为 `None`。
    pub search: Option<AuxSearch>,
    /// 书签标签中哪个文件的书签排在最前，没有这个标签或没有这样的文件时为 `None`。
    pub bookmarks: Option<PathBuf>,
    /// 下方的辅助栏。
    pub bottom: AuxPanel,
    /// 右侧的辅助栏。
    pub right: AuxPanel,
    /// 下方辅助栏的高度（逻辑像素），0 表示默认值。
    pub height: f32,
    /// 右侧辅助栏的宽度（逻辑像素），0 表示默认值。
    pub width: f32,
}

/// 辅助标签的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxKind {
    /// 大纲。
    Outline,
    /// 「搜索」标签，列出查找结果。
    Search,
    /// 书签。
    Bookmarks,
}

impl AuxKind {
    const ALL: [AuxKind; 3] = [AuxKind::Outline, AuxKind::Search, AuxKind::Bookmarks];

    fn key(self) -> &'static str {
        match self {
            AuxKind::Outline => "outline",
            AuxKind::Search => "search",
            AuxKind::Bookmarks => "bookmarks",
        }
    }

    fn from_key(key: &str) -> Option<AuxKind> {
        AuxKind::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// 一侧的辅助栏：开着没有、是否最大化、正在显示的辅助标签（显示终端时为 `None`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AuxPanel {
    /// 面板是否展开。
    pub open: bool,
    /// 面板是否最大化。
    pub maximized: bool,
    /// 正在显示的辅助标签。
    pub shown: Option<AuxKind>,
}

/// 「搜索」标签的查询和选项。恢复后不立即搜索，标签第一次显示时重新搜索。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuxSearch {
    /// 查询的文字。
    pub query: String,
    /// 文件筛选的文字。
    pub mask: String,
    /// 是否按文件筛选。
    pub mask_on: bool,
    /// 是否只在 `dir` 中搜索。
    pub in_dir: bool,
    /// 只在其中搜索的目录。
    pub dir: Option<PathBuf>,
    /// 区分大小写。
    pub case_sensitive: bool,
    /// 全字匹配。
    pub whole_word: bool,
    /// 正则表达式。
    pub regex: bool,
}

/// 返回辅助栏 `aux` 在状态文件中的写法。
pub(super) fn aux_json(aux: &AuxSession) -> Json {
    let path = |p: &PathBuf| Json::String(p.to_string_lossy().into_owned());
    let number = |n: f32| Json::Number(f64::from(n));
    let tabs = aux.tabs.iter().map(|&(kind, right)| {
        let kind = ("kind", Json::String(kind.key().to_owned()));
        Json::object(vec![kind, ("right", Json::Bool(right))])
    });
    let panel = |panel: &AuxPanel| {
        let mut fields = vec![("open", Json::Bool(panel.open))];
        if panel.maximized {
            fields.push(("maximized", Json::Bool(true)));
        }
        if let Some(kind) = panel.shown {
            fields.push(("shown", Json::String(kind.key().to_owned())));
        }
        Json::object(fields)
    };
    let mut fields = vec![
        ("tabs", Json::Array(tabs.collect())),
        ("bottom", panel(&aux.bottom)),
        ("right", panel(&aux.right)),
        ("height", number(aux.height)),
        ("width", number(aux.width)),
    ];
    if let Some(s) = &aux.search {
        let mut search = vec![
            ("query", Json::String(s.query.clone())),
            ("mask", Json::String(s.mask.clone())),
            ("maskOn", Json::Bool(s.mask_on)),
            ("inDir", Json::Bool(s.in_dir)),
            ("case", Json::Bool(s.case_sensitive)),
            ("word", Json::Bool(s.whole_word)),
            ("regex", Json::Bool(s.regex)),
        ];
        search.extend(s.dir.as_ref().map(|dir| ("dir", path(dir))));
        fields.push(("search", Json::object(search)));
    }
    if let Some(file) = &aux.bookmarks {
        fields.push(("bookmarks", path(file)));
    }
    Json::object(fields)
}

/// 读出现场 `s` 中的辅助栏，没有记录时为 `None`。认不出的标签跳过，没有记下查询的「搜索」标签
/// 一并跳过。
pub(super) fn read_aux(s: &BTreeMap<String, Json>) -> Option<AuxSession> {
    let a = s.get("aux").and_then(Json::as_object)?;
    let flag =
        |o: &BTreeMap<String, Json>, key: &str| o.get(key).and_then(Json::as_bool) == Some(true);
    let number = |key: &str| {
        let n = a.get(key).and_then(Json::as_number);
        n.filter(|n| n.is_finite() && *n >= 0.0).unwrap_or(0.0) as f32
    };
    let panel = |key: &str| {
        let Some(p) = a.get(key).and_then(Json::as_object) else {
            return AuxPanel::default();
        };
        AuxPanel {
            open: flag(p, "open"),
            maximized: flag(p, "maximized"),
            shown: p
                .get("shown")
                .and_then(Json::as_str)
                .and_then(AuxKind::from_key),
        }
    };
    let search = a.get("search").and_then(Json::as_object).map(|s| {
        let text = |key: &str| {
            s.get(key)
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        AuxSearch {
            query: text("query"),
            mask: text("mask"),
            mask_on: flag(s, "maskOn"),
            in_dir: flag(s, "inDir"),
            dir: s.get("dir").and_then(Json::as_str).map(PathBuf::from),
            case_sensitive: flag(s, "case"),
            whole_word: flag(s, "word"),
            regex: flag(s, "regex"),
        }
    });
    let bookmarks = a.get("bookmarks").and_then(Json::as_str);
    let bookmarks = bookmarks.filter(|p| !p.is_empty()).map(PathBuf::from);
    let items = a.get("tabs").and_then(Json::as_array).into_iter().flatten();
    let tabs = items
        .filter_map(Json::as_object)
        .filter_map(|t| {
            let kind = t.get("kind").and_then(Json::as_str)?;
            Some((AuxKind::from_key(kind)?, flag(t, "right")))
        })
        .filter(|&(kind, _)| match kind {
            AuxKind::Outline => false,
            AuxKind::Search => search.is_some(),
            AuxKind::Bookmarks => true,
        })
        .collect();
    Some(AuxSession {
        tabs,
        search,
        bookmarks,
        bottom: panel("bottom"),
        right: panel("right"),
        height: number("height"),
        width: number("width"),
    })
}
