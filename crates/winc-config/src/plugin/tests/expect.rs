//! 测试中生成清单问题的说明文字。

use winc_i18n::t;

use crate::plugin::issue::Issue;

/// 带名称的贡献条目的问题文字，`index` 从 1 开始。
pub(crate) fn named(field: &str, index: usize, name: &str, issue: Issue) -> String {
    t!(
        "config-plugin-entry-named",
        field = field,
        index = index,
        name = name,
        reason = issue.text()
    )
}
