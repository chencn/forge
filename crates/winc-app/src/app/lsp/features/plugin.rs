//! 代码插件使用的文档服务器接口：列出文档关联的服务器，向其中一个发出原始请求。

use winc_lsp::{PositionEncoding, Request};

use super::{Feature, ServerKey};
use crate::app::App;
use winc_editor::DocumentId;

/// 文档已关联且已就绪的一个服务器。
#[derive(Clone)]
pub(in crate::app) struct Attached {
    /// 在插件之间区分同名程序的名称：程序文件名去掉扩展名，重名的依次加 `#2`、`#3`。
    pub(in crate::app) name: String,
    /// 服务器的键。
    pub(in crate::app) key: ServerKey,
    /// 服务器协商的位置编码。
    pub(in crate::app) encoding: PositionEncoding,
    /// 服务器识别该文档所用的 URI。
    pub(in crate::app) uri: String,
}

impl Attached {
    /// 位置编码在协议中的名称。
    pub(in crate::app) fn encoding_name(&self) -> &'static str {
        match self.encoding {
            PositionEncoding::Utf8 => "utf-8",
            PositionEncoding::Utf16 => "utf-16",
            PositionEncoding::Utf32 => "utf-32",
        }
    }
}

impl App {
    /// 按文档 `id` 的服务器顺序（主服务器在前）返回已关联、已就绪的服务器。
    pub(in crate::app) fn lsp_attached(&self, id: DocumentId) -> Vec<Attached> {
        let hub = self.link.shared.lsp.borrow();
        let Some(doc) = self.editor.document(id).filter(|doc| doc.lsp_attached()) else {
            return Vec::new();
        };
        if !hub.running() {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut stems: Vec<String> = Vec::new();
        for key in self.lsp.keys(id) {
            let Some(caps) = hub
                .get(key)
                .filter(|s| !s.stopping)
                .and_then(|s| s.caps.as_ref())
            else {
                continue;
            };
            let sent = (self.lsp.sessions.get(key)).and_then(|session| session.documents.get(&id));
            let Some(sent) = sent.filter(|sent| doc.lsp_attached_to(sent.server)) else {
                continue;
            };
            let stem = (key.program.file_stem())
                .unwrap_or(key.program.as_os_str())
                .to_string_lossy()
                .into_owned();
            let same = stems.iter().filter(|other| **other == stem).count();
            let name = match same {
                0 => stem.clone(),
                _ => format!("{stem}#{}", same + 1),
            };
            stems.push(stem);
            found.push(Attached {
                name,
                key: key.clone(),
                encoding: caps.encoding,
                uri: sent.uri.clone(),
            });
        }
        found
    }

    /// 把方法 `method` 与参数 `params`（JSON 原文）交给服务器 `server`，作为文档 `id` 的请求，
    /// 先同步文档的修改。服务器已不可用时返回假。
    pub(in crate::app) fn lsp_plugin_send(
        &mut self,
        id: DocumentId,
        server: &Attached,
        (plugin, generation, token): (&str, u64, u64),
        (method, params): (String, String),
    ) -> bool {
        let feature = Feature::Plugin {
            name: plugin.to_owned(),
            generation,
            token,
        };
        self.request_lsp_to(id, server.key.clone(), feature, move |_, _| {
            Some(Request::Raw {
                method: method.clone(),
                params: params.clone(),
            })
        })
    }

    /// 插件的请求 `call`（进程的启动序号与请求序号）是否仍在等待服务器 `key` 的应答。
    pub(in crate::app) fn lsp_plugin_waiting(&self, key: &ServerKey, call: (u64, u64)) -> bool {
        (self.lsp.sessions.get(key)).is_some_and(|session| {
            session
                .requests
                .values()
                .any(|pending| plugin_call(&pending.feature) == Some(call))
        })
    }

    /// 取消插件的请求 `call`，之后到达的应答不再交给插件。
    pub(in crate::app) fn lsp_plugin_cancel(&mut self, key: &ServerKey, call: (u64, u64)) {
        let Some(session) = self.lsp.sessions.get_mut(key) else {
            return;
        };
        let lane = (session.requests.iter()).find_map(|(&lane, pending)| {
            (plugin_call(&pending.feature) == Some(call)).then_some(lane)
        });
        if let Some(pending) = lane.and_then(|lane| session.requests.remove(&lane)) {
            self.lsp_hub().borrow_mut().cancel(key, pending.id);
        }
    }
}

/// 请求若出自插件，返回进程的启动序号与请求序号。
fn plugin_call(feature: &Feature) -> Option<(u64, u64)> {
    match feature {
        Feature::Plugin {
            generation, token, ..
        } => Some((*generation, *token)),
        _ => None,
    }
}
