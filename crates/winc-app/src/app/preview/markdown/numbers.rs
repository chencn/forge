//! Markdown 预览的标题编号（`markdown.numberHeadings`）：按解析结果计算，同一份解析结果只算
//! 一次。

use std::sync::Arc;

use winc_preview::markdown::Markdown;
use winc_preview::markdown::numbers::HeadingNumbers;

use crate::app::App;

impl App {
    /// 设置中是否为标题显示编号（`markdown.numberHeadings`）。
    pub(crate) fn markdown_numbers_on(&self) -> bool {
        self.config.markdown_number_headings == Some(true)
    }

    /// 返回解析结果 `parsed` 的标题编号，`serial` 是它的序号（`MarkdownPreview::parse_serial`）。
    ///
    /// 结果按序号缓存，解析结果换了或就地重新解析后重新计算。
    pub(crate) fn heading_numbers(
        &mut self,
        parsed: &Markdown,
        serial: usize,
    ) -> Arc<HeadingNumbers> {
        let md = &mut self.preview.markdown;
        if let Some((at, numbers)) = &md.numbers
            && *at == serial
        {
            return Arc::clone(numbers);
        }
        let numbers = Arc::new(HeadingNumbers::new(parsed));
        md.numbers = Some((serial, Arc::clone(&numbers)));
        numbers
    }
}
