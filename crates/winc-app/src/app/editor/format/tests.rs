//! 格式化的测试：后台结果的收取与保存前的步骤。

use super::*;

impl App {
    /// 等待后台格式化送回一个结果并处理，最长等待 20 秒；没有正在进行的格式化时立即返回。
    ///
    /// 测试中没有事件循环。
    pub(in crate::app) fn wait_formatting(&mut self) {
        if let Some(token) =
            (self.format.running.iter()).find_map(|r| r.lsp.as_ref().map(|c| c.token))
        {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                self.lsp_hub().borrow_mut().drain(None);
                self.receive_lsp();
                self.poll_formatting();
                self.format_progress_tick(Instant::now());
                if !(self.format.running.iter())
                    .any(|r| r.lsp.as_ref().is_some_and(|c| c.token == token))
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            return;
        }
        if self.format.running.is_empty() {
            return;
        }
        if let Ok((id, result)) = self.format.receiver.recv_timeout(Duration::from_secs(20)) {
            self.formatting_done(id, result);
        }
    }

    /// 返回正在后台格式化的文件数。
    pub(in crate::app) fn formatting_count(&self) -> usize {
        self.format.running.len()
    }
}
