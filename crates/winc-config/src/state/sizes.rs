//! 大纲和终端面板的大小在状态文件中的读写。

use std::collections::BTreeMap;

use crate::json::Json;

/// 用户拖动调整过的各处大小（逻辑像素），0 表示默认值。所有窗口和目录共用，下次启动沿用。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PanelSizes {
    /// 文件树下方的大纲展开时的高度。
    pub outline: f32,
    /// 终端面板在编辑区下面时的高度。
    pub terminal_height: f32,
    /// 终端面板在编辑区右边时的宽度。
    pub terminal_width: f32,
    /// 终端标签排在右侧时竖向列表的宽度。
    pub terminal_list: f32,
}

impl PanelSizes {
    /// 从状态文件的根对象 `root` 读出。没有记录时取各目录的现场中最近记下的大小。
    pub(super) fn read(root: &BTreeMap<String, Json>) -> Self {
        if let Some(sizes) = root.get("panelSizes") {
            let read = |key: &str| size(sizes.get(key)).unwrap_or(0.0);
            return Self {
                outline: read("outline"),
                terminal_height: read("terminalHeight"),
                terminal_width: read("terminalWidth"),
                terminal_list: read("terminalList"),
            };
        }
        let sessions = root.get("sessions").and_then(Json::as_array);
        let sessions = sessions.unwrap_or_default();
        let recent = |groups: &[&str], key: &str| {
            let sizes = sessions.iter().flat_map(|session| {
                (groups.iter()).filter_map(move |group| size(session.get(group)?.get(key)))
            });
            sizes.into_iter().next().unwrap_or(0.0)
        };
        let outline = sessions.iter().find_map(|s| size(s.get("outlineHeight")));
        Self {
            outline: outline.unwrap_or(0.0),
            terminal_height: recent(&["terminal", "aux"], "height"),
            terminal_width: recent(&["terminal", "aux"], "width"),
            terminal_list: recent(&["terminal"], "listWidth"),
        }
    }

    /// 返回在状态文件中的写法，都是默认值时返回 `None`，不写这一项。
    pub(super) fn json(&self) -> Option<Json> {
        let sizes = [
            ("outline", self.outline),
            ("terminalHeight", self.terminal_height),
            ("terminalWidth", self.terminal_width),
            ("terminalList", self.terminal_list),
        ];
        let changed = sizes.into_iter().filter(|(_, size)| *size > 0.0);
        let fields: Vec<_> = changed
            .map(|(key, size)| (key, Json::Number(f64::from(size))))
            .collect();
        (!fields.is_empty()).then(|| Json::object(fields))
    }
}

/// 读出一个大小，不是正数时返回 `None`。
fn size(value: Option<&Json>) -> Option<f32> {
    let size = value.and_then(Json::as_number)? as f32;
    (size.is_finite() && size > 0.0).then_some(size)
}
