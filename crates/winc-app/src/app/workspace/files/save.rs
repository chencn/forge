//! 保存当前文档：`⌘S` 和「保存但不格式化」。

use super::*;

impl App {
    /// 保存当前文档（`⌘S`）。
    ///
    /// 未命名的文档和仍在读取的标准输入标签弹出「另存为」面板；开启了「保存时格式化」时先格式化
    /// 再保存。
    pub(in crate::app) fn save_active(&mut self) {
        self.save_active_with(false);
    }

    /// 「保存但不格式化」：同 [`Self::save_active`]，这一次不做保存时的修复、格式化和整理（删除
    /// 行尾空白、统一换行符等），设置不变；未命名的文档同「另存为」。
    pub(in crate::app) fn save_active_as_is(&mut self) {
        self.save_active_with(true);
    }

    fn save_active_with(&mut self, as_is: bool) {
        if let Some(id) = self.editor.active().map(|doc| doc.id) {
            self.save_tab(id, as_is);
        }
    }

    /// 保存指定文档并保持活动标签，`as_is` 的含义见 [`Self::save_active_as_is`]。
    pub(in crate::app) fn save_tab(&mut self, id: DocumentId, as_is: bool) {
        let Some(doc) = self.editor.document(id) else {
            return;
        };

        if self.reading_stdin(id) {
            self.pick(Pick::SaveAs(id));
        } else if doc.title.is_some() {
            // 格式化工具的输出标签只用于查看，不可保存。
            if let Some(reason) = doc.unwritable_reason() {
                self.flash(reason);
            }
        } else if doc.path.is_none() {
            self.pick(Pick::SaveAs(id));
        } else if !self.confirm_overwrite(id, as_is) {
            self.save_with(id, as_is);
        }
    }

    /// 保存有路径的文档 `id`：`as_is` 为真时原样写出，否则同 [`Self::save_by_id`]。
    pub(in crate::app) fn save_with(&mut self, id: DocumentId, as_is: bool) {
        match as_is {
            true => {
                self.write_document_as(id, None, false, true, true);
            }
            false => self.save_by_id(id),
        }
    }

    /// 保存有路径的文档 `id`：开启了「保存时格式化」时先格式化再保存。
    ///
    /// 不检查磁盘冲突，调用方已确认可以覆盖。
    pub(in crate::app) fn save_by_id(&mut self, id: DocumentId) {
        if self.prepares_on_save(id) {
            self.format_then_save(id);
        } else {
            self.write_document_with(id, None, false, true);
        }
    }
}
