//! 插件读取自己的机密设置：`winc/getSecret`。
//!
//! 只能读取同一插件的清单中声明为机密的设置。值在凭据线程中读取，不写入输出记录。

use super::messages::{Reason, Request};
use super::*;
use crate::credentials;

const METHOD: &str = "winc/getSecret";
/// 一个进程同时等待结果的 `winc/getSecret` 请求数。
pub(super) const MAX_READS: usize = 8;

/// 读到的机密设置和等待它的请求。
pub(in crate::app::plugins) struct SecretRead {
    plugin: String,
    /// 发出请求的那次运行的序号。
    generation: u64,
    id: Json,
    /// 凭据存储不可用时为 `Err`，没有保存时为 `Ok(None)`。
    value: Result<Option<String>, ()>,
}

/// 读取 `winc/getSecret` 的参数。
pub(super) fn get_secret(params: &Json) -> Result<Request, Reason> {
    let key = params.get("key").and_then(Json::as_str);
    let key = key.ok_or(Reason::BadParams {
        method: METHOD,
        field: "key",
    })?;
    Ok(Request::Secret(key.to_owned()))
}

impl App {
    /// 在凭据线程中读取插件 `plugin` 的机密设置 `key`，读完后应答请求 `id`。
    pub(super) fn code_get_secret(&mut self, plugin: &str, id: Json, key: String) {
        let declared = (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| code.secrets.contains(&key));
        if !declared {
            let text = t!("plugin-log-code-secret-unknown", key = key.as_str());
            return self.code_answer(plugin, id, METHOD, Err((host::DENIED, text)));
        }
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        if process.secrets >= MAX_READS {
            return self.code_answer(plugin, id, METHOD, Err(host::busy(MAX_READS)));
        }
        process.secrets += 1;
        let generation = process.generation;
        let plugin = plugin.to_owned();
        self.credential_task(move || {
            let value = (credentials::available())
                .then(|| credentials::find_plugin_secret(&plugin, &key))
                .ok_or(());
            crate::app::plugins::secrets::SecretsDone::read(SecretRead {
                plugin,
                generation,
                id,
                value,
            })
        });
    }

    /// 应答读完的 `winc/getSecret`。进程在此期间重新启动过时不应答。
    pub(in crate::app::plugins) fn code_secret_read(&mut self, read: SecretRead) {
        let process = (self.plugins.as_mut())
            .and_then(|p| p.code.running.get_mut(&read.plugin))
            .filter(|process| process.generation == read.generation);
        let Some(process) = process else {
            return;
        };
        process.secrets = process.secrets.saturating_sub(1);
        let result = match read.value {
            Ok(value) => Ok(Json::object([(
                "value",
                value.map_or(Json::Null, Json::String),
            )])),
            Err(()) => Err((
                host::FAILED,
                t!("settings-plugin-secret-unavailable").to_owned(),
            )),
        };
        self.code_answer(&read.plugin, read.id, METHOD, result);
    }
}
