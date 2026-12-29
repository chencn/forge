//! 页面上的操作，由代码插件的进程接收。

use std::path::PathBuf;
use std::sync::Arc;

use winc_config::Json;

/// 页面标签发给插件的事件。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PageEvent {
    /// 文档链接的标识、快照和页内位置。
    ViewClick(String, Json),
    /// 双击或按回车激活的节点标识。
    Activate(String),
    /// 用户改动了控件 `id` 的属性 `property`，`value` 为改动后的值。
    Change {
        /// 控件标识。
        id: String,
        /// 改动的属性。
        property: &'static str,
        /// 改动后的值。
        value: Json,
    },
    /// 点击了标识为该值的按钮。
    Click(String),
    /// 点击了树形列表 `id` 中的项 `item`，或在它上面按了回车。
    ClickItem {
        /// 列表标识。
        id: String,
        /// 项的标识。
        item: String,
    },
    /// 用户展开或收起了树形列表 `id` 中的项 `item`。
    Expand {
        /// 列表标识。
        id: String,
        /// 项的标识。
        item: String,
        /// 是否展开。
        open: bool,
    },
    /// 点击了 Markdown 中地址为该值的链接，该地址不是网页或邮件地址。
    ClickUrl(String),
    /// 用户改动了输入框 `id` 的文字，`value` 为改动后的文字。
    Input {
        /// 输入框标识。
        id: String,
        /// 输入框的文字。
        value: crate::field::FieldValue,
    },
    /// 用户把文件 `paths` 放到了输入框或容器 `id` 上。
    Drop {
        /// 节点标识。
        id: String,
        /// 本机的普通文件。
        paths: Vec<PathBuf>,
    },
    /// 用户向输入框 `id` 粘贴了图片。
    Paste {
        /// 输入框标识。
        id: String,
        /// 图片类型，`image/png` 或 `image/jpeg`。
        mime: &'static str,
        /// 图片内容。
        data: Arc<Vec<u8>>,
    },
    /// 用户在输入框 `id` 中按下了它声明的按键 `key`。
    Key {
        /// 输入框标识。
        id: String,
        /// 按键名，见 [`super::controls::InputKeys::NAMES`]。
        key: &'static str,
    },
    /// 用户在输入框 `id` 中提交了文字 `value`。
    Submit {
        /// 输入框标识。
        id: String,
        /// 输入框的文字。
        value: crate::field::FieldValue,
    },
    /// 页面标签已关闭。
    Closed,
    /// 用户在插件进程停止后请求重新启动。
    Restart,
}
