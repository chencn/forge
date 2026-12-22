//! 编辑区窗格树的会话状态及其 JSON 读写。

use crate::json::Json;

/// 编辑区拆分成的窗格：排列、各窗格的标签和前台的窗格。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPanes {
    /// 窗格的排列，叶子是 `panes` 中的序号。
    pub tree: PaneNode,
    /// 各窗格的标签。
    pub panes: Vec<SessionPane>,
    /// 前台的窗格（`panes` 中的序号）。
    pub focused: usize,
    /// 是否展开前台窗格（其余窗格压到最小）。
    pub expanded: bool,
}

/// 窗格排列的节点。
#[derive(Debug, Clone, PartialEq)]
pub enum PaneNode {
    /// 一个窗格（`SessionPanes::panes` 中的序号）。
    Pane(usize),
    /// 拆成两半：`column` 为真时上下排，`share` 是前一半所占的比例。
    Split {
        /// 是否上下排。
        column: bool,
        /// 前一半所占的比例。
        share: f32,
        /// 前一半。
        first: Box<PaneNode>,
        /// 后一半。
        second: Box<PaneNode>,
    },
}

/// 一个窗格的标签：`Session::tabs` 中的序号，以及其中的当前标签。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionPane {
    /// 标签，按标签栏中的顺序。
    pub tabs: Vec<usize>,
    /// 当前标签。
    pub active: Option<usize>,
}

/// 读取 `"panes"`：格式不对时返回 `None`，只是不恢复拆分。
pub(super) fn read_panes(value: &Json) -> Option<SessionPanes> {
    let object = value.as_object()?;
    let index = |v: &Json| {
        v.as_number()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n as usize)
    };
    let panes = (object.get("panes")?.as_array()?.iter())
        .map(|pane| {
            let pane = pane.as_object()?;
            let tabs = pane
                .get("tabs")?
                .as_array()?
                .iter()
                .filter_map(index)
                .collect();
            Some(SessionPane {
                tabs,
                active: pane.get("active").and_then(index),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let tree = read_node(object.get("tree")?, 0)?;
    let focused = object.get("focused").and_then(index).unwrap_or(0);
    // 较早的 `state.json` 没有这一项，按没有展开读。
    let expanded = object.get("expanded").and_then(Json::as_bool) == Some(true);
    Some(SessionPanes {
        tree,
        panes,
        focused,
        expanded,
    })
}

/// 读取窗格排列的一个节点；嵌套过深时放弃。
fn read_node(value: &Json, depth: usize) -> Option<PaneNode> {
    if depth > 32 {
        return None;
    }
    let object = value.as_object()?;
    if let Some(pane) = object.get("pane") {
        let at = pane.as_number().filter(|n| n.is_finite() && *n >= 0.0)?;
        return Some(PaneNode::Pane(at as usize));
    }
    let share = object.get("share")?.as_number()?.clamp(0.05, 0.95) as f32;
    Some(PaneNode::Split {
        column: object.get("split")?.as_str()? == "column",
        share,
        first: Box::new(read_node(object.get("first")?, depth + 1)?),
        second: Box::new(read_node(object.get("second")?, depth + 1)?),
    })
}

/// 返回写进 `state.json` 的窗格，格式见 [`read_panes`]。
pub(super) fn panes_json(panes: &SessionPanes) -> Json {
    let pane = |p: &SessionPane| {
        let tabs = p.tabs.iter().map(|&t| Json::Number(t as f64)).collect();
        let mut items = vec![("tabs", Json::Array(tabs))];
        if let Some(active) = p.active {
            items.push(("active", Json::Number(active as f64)));
        }
        Json::object(items)
    };
    let mut items = vec![
        ("tree", node_json(&panes.tree)),
        ("panes", Json::Array(panes.panes.iter().map(pane).collect())),
        ("focused", Json::Number(panes.focused as f64)),
    ];
    // 只在展开时写出，没有展开的现场与原来的写法相同。
    if panes.expanded {
        items.push(("expanded", Json::Bool(true)));
    }
    Json::object(items)
}

fn node_json(node: &PaneNode) -> Json {
    match node {
        PaneNode::Pane(at) => Json::object(vec![("pane", Json::Number(*at as f64))]),
        PaneNode::Split {
            column,
            share,
            first,
            second,
        } => Json::object(vec![
            (
                "split",
                Json::String(if *column { "column" } else { "row" }.into()),
            ),
            ("share", Json::Number(f64::from(*share))),
            ("first", node_json(first)),
            ("second", node_json(second)),
        ]),
    }
}
