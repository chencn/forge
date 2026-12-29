//! 同一插件在各窗口中的进程之间的消息：`winc/postMessage` 发出，对方收到 `winc/message`。
//!
//! 只送给正在启动或运行的进程，清单中声明了 `main.messages` 的插件先启动进程。对方等待的消息
//! 过多时丢弃，不影响编辑器发给它的其他消息。

use super::events::live;
use super::messages::{Inbound, Reason};
use super::*;
use crate::winc::{PluginMessage, WindowKey};

const METHOD: &str = "winc/postMessage";

/// `winc/postMessage` 的参数。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Post {
    /// 接收窗口的编号，`None` 时为其他所有窗口。
    window: Option<u32>,
    /// 消息内容的 JSON 文字。
    message: Arc<str>,
}

/// 读取 `winc/postMessage` 的参数。
pub(super) fn post_message(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let window = match params.get("window") {
        None | Some(Json::Null) => None,
        Some(Json::Number(n)) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => {
            Some(*n as u32)
        }
        Some(_) => return Err(bad("window")),
    };
    let message = params.get("message").ok_or_else(|| bad("message"))?;
    Ok(Inbound::PostMessage(Post {
        window,
        message: message.compact().into(),
    }))
}

impl App {
    /// 请应用层把插件 `plugin` 的消息 `post` 交给其他窗口。
    pub(super) fn code_post_message(&mut self, plugin: &str, post: Post) {
        let message = PluginMessage {
            from: self.link.key,
            to: post.window,
            plugin: plugin.to_owned(),
            message: post.message,
        };
        (self.link.shared).request(crate::winc::Request::PluginMessage(message));
    }

    /// 把窗口 `from` 中插件 `plugin` 发出的消息 `message` 交给本窗口中它的进程。
    pub(crate) fn receive_plugin_message(
        &mut self,
        plugin: &str,
        from: Option<WindowKey>,
        message: &Arc<str>,
    ) {
        let Some(plugins) = &self.plugins else {
            return;
        };
        let running = plugins.code.running.get(plugin).is_some_and(live);
        if !running {
            let declared = plugins.settled()
                && (plugins.active.code.get(plugin)).is_some_and(|code| code.messages);
            // 近期意外退出过多而不能启动时收不到。
            if !declared
                || self.window.hidden
                || self.closing_pending()
                || self.code_activate(plugin, false).is_err()
            {
                return;
            }
        }
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        let Some(process) = process else {
            return;
        };
        let bytes = message.len() + 128;
        if !process.has_room(bytes) {
            return self.code_log(plugin, t!("plugin-log-code-message-dropped"));
        }
        let from = projects::window_number(from).compact();
        let message = Arc::clone(message);
        process.notify_with(bytes, Instant::now(), move || {
            format!(
                r#"{{"jsonrpc":"2.0","method":"winc/message","params":{{"window":{from},"message":{message}}}}}"#
            )
        });
    }
}
