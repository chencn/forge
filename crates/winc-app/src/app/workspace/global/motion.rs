//! 结果列表中目录和文件折叠、展开的动画。

use super::*;

/// 结果列表中一个目录或文件折叠、展开的动画，实现方式与改动列表的 `CommitMotion` 相同。
#[derive(Debug)]
pub struct ResultMotion {
    /// 动画期间绘制的结果行：展开时为展开后的行，折叠时为折叠前的行。
    pub rows: Vec<ResultRow>,
    /// 正在折叠或展开的目录、文件行在 `rows` 中的下标。
    pub parent: usize,
    /// 露出或收回的行数。
    pub count: usize,
    /// 是否为展开；`false` 表示折叠。
    pub expanding: bool,
    /// 本次动画的时钟。
    pub(in crate::app) clock: Clock,
}

impl ResultMotion {
    /// 返回匹配行在 `rows` 中的下标范围 `[起, 止)`。
    pub fn block(&self) -> (usize, usize) {
        (self.parent + 1, self.parent + 1 + self.count)
    }

    /// 返回尚未露出的行的总高度（逻辑像素），其下方的行按该距离上移。
    pub fn hidden(&self) -> f32 {
        let eased = self.clock.progress();
        let reveal = if self.expanding { eased } else { 1.0 - eased };
        (1.0 - reveal) * self.count as f32 * TREE_ROW
    }

    /// 返回文件行箭头的旋转比例：0 朝右（折叠），1 朝下（展开）。
    pub fn turned(&self) -> f32 {
        1.0 - self.hidden() / (self.count as f32 * TREE_ROW)
    }
}
