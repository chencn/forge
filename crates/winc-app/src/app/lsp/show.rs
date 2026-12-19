//! 服务器请求显示的文档（`window/showDocument`）：在编辑器中打开文件并选中范围，或用系统的默认
//! 应用打开网页。

use winc_lsp::{ServerRequestId, ShowDocument};

use super::*;

impl App {
    /// 处理此次运行的唤醒标识为 `wake` 的服务器请求显示的文档，并回复是否已显示。
    pub(super) fn lsp_show_document(
        &mut self,
        wake: u64,
        id: ServerRequestId,
        request: ShowDocument,
    ) {
        let shown = self.show_lsp_document(wake, request);
        self.lsp_hub().borrow().reply_show(wake, id, shown);
    }

    /// 显示服务器请求的文档，返回是否已显示。
    ///
    /// 交给外部程序的只接受 http 和 https 网址。文件 URI 按服务器根目录所在的主机换算为本程序的
    /// 路径（远端主机和 WSL 中的文件得到对应的虚拟路径），选区按该服务器协商的位置编码换算。
    fn show_lsp_document(&mut self, wake: u64, request: ShowDocument) -> bool {
        if request.external {
            return web_url(&request.uri) && crate::system::open_url(&request.uri).is_ok();
        }
        let target = {
            let hub = self.lsp_hub();
            let hub = hub.borrow();
            hub.find(wake).and_then(|(key, server)| {
                let encoding = server.caps.as_ref()?.encoding;
                let path = winc_editor::shell::lsp_path(&key.root, &request.uri)?;
                Some((path, encoding))
            })
        };
        let Some((path, encoding)) = target.filter(|(path, _)| self.may_be_file(path)) else {
            return false;
        };
        if request.take_focus {
            self.raise();
        }
        let selection = request.selection;
        self.open_lsp_path_then(&path, self.lsp_source(wake), move |app| {
            let Some(range) = selection else {
                return;
            };
            let Some(rope) = app.editor.active().and_then(|doc| doc.text().rope()) else {
                return;
            };
            // 文件在服务器发出请求后可能已改变，范围超出读入的文本时只打开文件。
            if let Some(chars) = encoding.char_range(rope, range) {
                let line = rope.char_to_line(chars.start);
                let col = chars.start - rope.line_to_char(line);
                app.jump_to(line, col, chars.len());
            }
        });
        true
    }
}

/// `url` 是否为 http 或 https 网址（协议名不区分大小写）。
fn web_url(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}
