//! 解析选项：软换行的显示方式和 front matter 的排法。

/// 段落和列表项中单个换行（软换行）的显示方式；标题、表格中总是按空格连接。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SoftBreaks {
    /// 显示为换行，与原文的行对应。
    #[default]
    Lines,
    /// 按空格连接，中日韩文字之间不加空格；行尾两个空格或反斜杠才换行（严格换行）。
    Joined,
}

/// 解析选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// 段落、列表项中软换行的显示方式。
    pub soft_breaks: SoftBreaks,
    /// 文件开头的 front matter 排成一键一行的两列表，否则排成键为表头的两行表。
    pub front_vertical: bool,
}

impl From<SoftBreaks> for Options {
    fn from(soft_breaks: SoftBreaks) -> Self {
        Self {
            soft_breaks,
            ..Self::default()
        }
    }
}
