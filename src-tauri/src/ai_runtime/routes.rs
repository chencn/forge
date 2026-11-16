//! 会话供应商快照：入队时冻结，启动时只覆盖当前子进程，不写全局 CLI 配置。
use crate::ai_cli::{codex_catalog, providers, Provider};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Command;
use tauri::{AppHandle, Manager};

/// Forge 新建 Codex 线程的供应商标识；恢复旧线程时沿用其原标识。
pub(super) const CODEX_PROVIDER: &str = "forge_session";
/// 恢复线程时使用原供应商身份承载本轮端点；只保存在后端内存中。
#[derive(Clone)]
pub(super) struct CodexResumeRoute {
    /// 原线程持久化的供应商标识。
    pub provider: String,
    /// 本轮配置来源的供应商标识。
    source: String,
    /// 配置来源的完整供应商定义；内置 OpenAI 使用原生认证默认值。
    definition: Value,
    /// 内置 OpenAI 重映射时使用的进程内临时凭据，不落全局认证文件。
    pub api_key: Option<String>,
}

impl CodexResumeRoute {
    /// 将当前有效配置映射到原线程身份；不读取或修改原生历史。
    ///
    /// # Errors
    ///
    /// 原标识为空或所选供应商没有有效定义时返回错误。
    pub fn new(provider: &str, config: &Value, environment: &BTreeMap<OsString, Option<OsString>>) -> Result<Self, String> {
        // 当前配置来源，与线程绑定的身份分开保留。
        let source = config["model_provider"].as_str().unwrap_or("openai");
        if provider.is_empty() { return Err("Codex 原线程缺少供应商标识，未发送消息".into()); }
        // 身份未改变时无需重建定义；内置供应商本来就不出现在 model_providers 表中。
        if provider == source {
            return Ok(Self { provider: provider.into(), source: source.into(), definition: json!({}), api_key: None });
        }
        // 内置 OpenAI 的端点与认证交由 CLI 根据账号类型决定。
        let definition = if source == "openai" {
            json!({"name":"OpenAI","wire_api":"responses","requires_openai_auth":true,"supports_websockets":true,"base_url":config["openai_base_url"]})
        } else {
            config["model_providers"][source].clone()
        };
        if !definition.is_object() { return Err("Codex 当前供应商定义缺失，未发送消息".into()); }
        // 只有跨来源恢复内置 OpenAI 时才需要临时登录；普通自定义表使用 env_key。
        let api_key = if provider == "openai" && source != "openai" {
            definition["experimental_bearer_token"].as_str().map(str::to_owned)
                .or_else(|| definition["env_key"].as_str().and_then(|key| environment_value(environment, key)))
        } else { None };
        if provider == "openai" && source != "openai" && api_key.is_none() {
            return Err("Codex 内置 OpenAI 端点切换缺少 API Key，未发送消息".into());
        }
        Ok(Self { provider: provider.into(), source: source.into(), definition, api_key })
    }

    /// 只覆盖当前子进程的供应商身份与定义，凭据通过环境传递。
    ///
    /// # Errors
    ///
    /// 配置无法编码为 TOML 或内置供应商不支持重映射时返回错误。
    pub fn apply(&self, command: &mut Command) -> Result<(), String> {
        if self.provider == self.source { return Ok(()); }
        // 去掉 config/read 的空可选字段；TOML 不支持 null。
        let mut definition = self.definition.clone();
        definition.as_object_mut().unwrap().retain(|_, value| !value.is_null());
        // 内联凭据不能进入进程参数，也不能让旧 bearer token 压过新供应商 Key。
        if let Some(token) = definition.as_object_mut().unwrap().remove("experimental_bearer_token").and_then(|value| value.as_str().map(str::to_owned)) {
            command.env("FORGE_SESSION_API_KEY", token);
            definition["env_key"] = json!("FORGE_SESSION_API_KEY");
        }
        // Agent 的固定请求头也可能携带认证信息；转成环境引用，避免凭据出现在参数中。
        if let Some(headers) = definition.as_object_mut().unwrap().remove("http_headers").and_then(|value| value.as_object().cloned()) {
            if definition.get("env_http_headers").is_none() { definition["env_http_headers"] = json!({}); }
            for (index, (header, value)) in headers.into_iter().enumerate() {
                // 每个固定请求头对应一个仅属于当前进程的环境槽位。
                let key = format!("FORGE_SESSION_HEADER_{index}");
                command.env(&key, value.as_str().ok_or("Codex 请求头配置无效，未发送消息")?);
                definition["env_http_headers"][header] = json!(key);
            }
        }
        command.arg("-c").arg(format!("model_provider={}", json!(self.provider)));
        if self.provider == "openai" {
            // 内置 ID 禁止写入 model_providers；端点走顶层配置，认证只在该进程内登录。
            if let Some(url) = definition["base_url"].as_str() { command.arg("-c").arg(format!("openai_base_url={}", json!(url))); }
            command.arg("-c").arg("forced_login_method=\"api\"");
            command.arg("-c").arg("cli_auth_credentials_store=\"ephemeral\"");
        } else if matches!(self.provider.as_str(), "ollama" | "lmstudio") {
            return Err("Codex 本地内置供应商不能映射远程端点，未发送消息".into());
        } else {
            // 整表覆盖避免 CLI 的点路径解析歧义，并清除原供应商遗留的认证字段。
            let value = toml::Value::try_from(json!({(self.provider.as_str()):definition})).map_err(|error| format!("Codex 供应商配置无效：{error}"))?;
            command.arg("-c").arg(format!("model_providers={value}"));
        }
        Ok(())
    }
}

/// 读取命令的有效环境覆盖；显式移除的变量不回退到宿主环境。
#[cfg(test)]
fn command_env(command: &Command, key: &str) -> Option<String> {
    match command.get_envs().find(|(name, _)| *name == OsStr::new(key)) {
        Some((_, value)) => value.map(|value| value.to_string_lossy().into_owned()),
        None => std::env::var(key).ok(),
    }
}

/// 从进程环境快照取凭据；显式移除的变量不会回退读取宿主值。
fn environment_value(environment: &BTreeMap<OsString, Option<OsString>>, key: &str) -> Option<String> {
    match environment.get(OsStr::new(key)) {
        Some(value) => value.as_ref().map(|value| value.to_string_lossy().into_owned()),
        None => std::env::var(key).ok(),
    }
}

/// 本轮供应商配置及已生成的目录；不序列化到事件或 IPC。
#[derive(Clone)]
pub(super) struct Route {
    /// 包含凭据的后端内存快照。
    supplier: providers::ModelProvider,
    /// 当前供应商可选模型与能力。
    pub catalog: Value,
    /// 不含凭据的不可变模型目录缓存。
    catalog_path: Option<PathBuf>,
}

/// 构建当前供应商的模型与凭据快照；None 表示沿用 Agent 配置。
///
/// # Errors
///
/// 供应商删除、跨引擎引用、目录生成或缓存写入失败时返回错误。
pub(super) fn resolve(app: &AppHandle, provider: Provider, id: Option<&str>, mut catalog: Value) -> Result<Option<Route>, String> {
    let Some(id) = id else { return Ok(None); };
    // 校验后读出的完整供应商快照；排队后不再回读配置。
    let supplier = providers::runtime_provider(app, provider, id)?;
    // 仅 Codex 使用目录文件，Claude 的模型槽位直接随进程注入。
    let mut catalog_path = None;
    if provider == Provider::Codex {
        // 供应商的模型字段保存完整目录意图。
        let intent = codex_catalog::parse_provider_model(Some(&supplier.model));
        // 运行目录与选择器模型来自同一次生成。
        let (document, choices) = codex_catalog::session_catalog(app, &intent)?;
        catalog["models"] = choices;
        catalog["customModels"] = json!([]);
        // 目录没有凭据；按内容寻址，使并行会话及排队回合不会覆盖彼此。
        let text = serde_json::to_string(&document).map_err(|error| error.to_string())?;
        // 内容哈希仅用于本地缓存命名，不用于安全校验。
        let mut hash = DefaultHasher::new();
        text.hash(&mut hash);
        // 应用缓存与用户的 Codex 全局目录分开保存。
        let directory = app.path().app_cache_dir().map_err(|error| error.to_string())?.join("session-model-catalogs");
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        // 同一份目录复用文件，不在每次打开模型菜单时重写。
        let path = directory.join(format!("{:016x}.json", hash.finish()));
        if std::fs::read_to_string(&path).ok().as_deref() != Some(&text) { crate::sys::write_atomic(&path, &text)?; }
        catalog_path = Some(path);
    } else {
        catalog["models"] = super::options::defaults(Provider::Claude)["models"].clone();
        // 从未应用全局映射的基础目录开始，避免残留其他供应商的模型别名。
        let mappings = serde_json::to_value(providers::claude_native_env(&supplier)).map_err(|error| error.to_string())?;
        super::options::apply_claude_mappings(&mut catalog, &mappings);
        if let Some(models) = catalog["models"].as_array_mut() {
            for model in models { model["isDefault"] = json!(model["id"] == "default"); }
        }
        catalog["customModels"] = json!([]);
    }
    Ok(Some(Route { supplier, catalog, catalog_path }))
}

impl Route {
    /// 当前供应商的默认模型；空配置让调用方沿用引擎默认。
    pub fn default_model(&self) -> Option<String> {
        if self.supplier.kind == "claude" {
            return Some(super::options::configured_model(&self.catalog, "default")).filter(|model| !model.is_empty() && model != "default");
        }
        self.catalog["models"].as_array()?.iter().find(|model| model["isDefault"] == true)?["id"].as_str().map(str::to_owned)
    }

    /// 只向当前命令注入供应商；Claude 用最高优先级 settings 覆盖用户/项目 env。
    pub fn apply(&self, command: &mut Command) {
        if self.supplier.kind == "claude" {
            // 空槽位也传入，清掉之前供应商的模型或 API Key 残留。
            let env = providers::claude_native_env(&self.supplier);
            command.envs(&env).arg("--settings").arg(json!({"env":env}).to_string());
        } else {
            command.env("FORGE_SESSION_API_KEY", &self.supplier.api_key);
            // TOML 值通过序列化转义；密钥仅通过环境传递，不进入命令行或目录。
            command.arg("-c").arg(format!("model_provider={}", json!(CODEX_PROVIDER)));
            command.arg("-c").arg(format!("model_providers.{CODEX_PROVIDER}={{ name = \"Forge session\", base_url = {}, env_key = \"FORGE_SESSION_API_KEY\", wire_api = \"responses\", requires_openai_auth = false }}", json!(self.supplier.api_url.trim_end_matches('/'))));
            if let Some(path) = &self.catalog_path {
                command.arg("-c").arg(format!("model_catalog_json={}", json!(path.to_string_lossy())));
            }
            if let Some(model) = self.default_model() { command.arg("-c").arg(format!("model={}", json!(model))); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// URL、认证与线程身份通过命令边界独立映射，切回 Agent 时也保留原身份。
    #[test]
    fn resumed_routes_keep_native_identity_and_selected_credentials() {
        for (native, source) in [("hf-space", CODEX_PROVIDER), (CODEX_PROVIDER, "hf-space"), ("team.gateway", CODEX_PROVIDER)] {
            // config/read 的可选字段允许为 null，不能原样编码为 TOML。
            let config = json!({"model_provider":source,"model_providers":{source:{
                "name":"Selected endpoint","base_url":"https://selected.example/v1","wire_api":"responses",
                "env_key":"SELECTED_KEY","requires_openai_auth":false,"experimental_bearer_token":null
            }}});
            // 每个会话独立生成子进程配置。
            let route = CodexResumeRoute::new(native, &config, &BTreeMap::new()).unwrap();
            // 测试 Key 仅存在于环境中。
            let mut command = Command::new("fixture-cli");
            command.env("SELECTED_KEY", "fixture-selected-key");
            route.apply(&mut command).unwrap();
            // 所有覆盖必须符合 CLI 接受的 TOML 契约。
            let overrides: Vec<toml::Value> = command.get_args().collect::<Vec<_>>().chunks_exact(2)
                .map(|pair| toml::from_str(pair[1].to_str().unwrap()).unwrap()).collect();
            assert_eq!(overrides[0]["model_provider"].as_str(), Some(native));
            assert_eq!(overrides[1]["model_providers"][native]["base_url"].as_str(), Some("https://selected.example/v1"));
            assert_eq!(overrides[1]["model_providers"][native]["env_key"].as_str(), Some("SELECTED_KEY"));
            assert_eq!(command_env(&command, "SELECTED_KEY").as_deref(), Some("fixture-selected-key"));
            assert!(!command.get_args().any(|arg| arg.to_string_lossy().contains("fixture-selected-key")));
        }
    }

    /// Agent 配置中的内联 Key 必须通过环境转交，不能泄漏到进程参数。
    #[test]
    fn resumed_agent_bearer_is_moved_to_process_environment() {
        // Agent 来源携带内联凭据和原生可选字段。
        let config = json!({"model_provider":"hf-space","model_providers":{"hf-space":{
            "name":"Agent","base_url":"https://agent.example/v1","wire_api":"responses",
            "experimental_bearer_token":"fixture-agent-key","env_key":null,"requires_openai_auth":false,
            "http_headers":{"X-Api-Key":"fixture-header-key"},"env_http_headers":{"X-Tenant":"EXISTING_TENANT"}
        }}});
        // 旧线程仍保持 Forge 创建时的身份。
        let route = CodexResumeRoute::new(CODEX_PROVIDER, &config, &BTreeMap::new()).unwrap();
        // 子进程拥有独立的凭据覆盖。
        let mut command = Command::new("fixture-cli");
        route.apply(&mut command).unwrap();
        assert_eq!(command_env(&command, "FORGE_SESSION_API_KEY").as_deref(), Some("fixture-agent-key"));
        assert!(!command.get_args().any(|arg| arg.to_string_lossy().contains("fixture-agent-key") || arg.to_string_lossy().contains("fixture-header-key")));
        // 认证请求头通过环境引用保留，既有动态请求头不丢失。
        let overrides: Vec<toml::Value> = command.get_args().collect::<Vec<_>>().chunks_exact(2)
            .map(|pair| toml::from_str(pair[1].to_str().unwrap()).unwrap()).collect();
        // 断言解析后的实际请求头契约，而不是环境变量的内部命名。
        let headers = &overrides[1]["model_providers"][CODEX_PROVIDER]["env_http_headers"];
        assert_eq!(command_env(&command, headers["X-Api-Key"].as_str().unwrap()).as_deref(), Some("fixture-header-key"));
        assert_eq!(headers["X-Tenant"].as_str(), Some("EXISTING_TENANT"));
    }

    /// 内置 OpenAI 线程走原生端点入口和临时凭据存储，不重新定义内置表。
    #[test]
    fn builtin_resume_uses_ephemeral_authentication_without_cli_secrets() {
        // 所选供应商的配置快照。
        let config = json!({"model_provider":CODEX_PROVIDER,"model_providers":{CODEX_PROVIDER:{
            "name":"Selected","base_url":"https://selected.example/v1","wire_api":"responses",
            "env_key":"FORGE_SESSION_API_KEY","requires_openai_auth":false
        }}});
        // 只有当前子进程的环境参与临时凭据解析。
        let environment = BTreeMap::from([(OsString::from("FORGE_SESSION_API_KEY"), Some(OsString::from("fixture-key")))]);
        // 旧线程仍使用内置 OpenAI 身份。
        let route = CodexResumeRoute::new("openai", &config, &environment).unwrap();
        // 临时登录动作通过协议单独发送 Key。
        let mut command = Command::new("fixture-cli");
        route.apply(&mut command).unwrap();
        assert_eq!(route.api_key.as_deref(), Some("fixture-key"));
        // CLI 参数只包含端点与存储策略。
        let overrides: Vec<toml::Value> = command.get_args().collect::<Vec<_>>().chunks_exact(2)
            .map(|pair| toml::from_str(pair[1].to_str().unwrap()).unwrap()).collect();
        assert!(overrides.iter().any(|value| value.get("openai_base_url").and_then(toml::Value::as_str) == Some("https://selected.example/v1")));
        assert!(overrides.iter().any(|value| value.get("cli_auth_credentials_store").and_then(toml::Value::as_str) == Some("ephemeral")));
        assert!(!overrides.iter().any(|value| value.get("model_providers").is_some()));
        assert!(!command.get_args().any(|arg| arg.to_string_lossy().contains("fixture-key")));
    }

    /// 切回内置 Agent 配置时采用 CLI 确认的端点，不让遗留环境变量改变路由。
    #[test]
    fn agent_openai_alias_keeps_the_effective_config_endpoint() {
        // 原生配置端点优先，环境中保留一个不生效的旧地址。
        let config = json!({"model_provider":"openai","openai_base_url":"https://effective.example/v1"});
        // 旧环境不能覆盖 config/read 的有效值。
        let environment = BTreeMap::from([(OsString::from("OPENAI_BASE_URL"), Some(OsString::from("https://stale.example/v1")))]);
        // Forge 原线程切回 Agent 时保留原线程身份。
        let route = CodexResumeRoute::new(CODEX_PROVIDER, &config, &environment).unwrap();
        // 进程覆盖必须仍使用有效配置的端点。
        let mut command = Command::new("fixture-cli");
        command.env("OPENAI_BASE_URL", "https://stale.example/v1");
        route.apply(&mut command).unwrap();
        // 解析 CLI 覆盖以验证实际配置契约。
        let overrides: Vec<toml::Value> = command.get_args().collect::<Vec<_>>().chunks_exact(2)
            .map(|pair| toml::from_str(pair[1].to_str().unwrap()).unwrap()).collect();
        assert_eq!(overrides[1]["model_providers"][CODEX_PROVIDER]["base_url"].as_str(), Some("https://effective.example/v1"));
        assert_eq!(overrides[1]["model_providers"][CODEX_PROVIDER]["requires_openai_auth"].as_bool(), Some(true));
        assert!(route.api_key.is_none());
    }

    /// 相同身份沿用既有配置，不重新定义内置供应商；缺失定义在发送前失败。
    #[test]
    fn unchanged_and_invalid_resume_routes_do_not_redirect() {
        for provider in ["openai", "ollama", "lmstudio", "hf-space"] {
            // 未切换身份时，既有认证与内置供应商都不需要任何覆盖。
            let mut command = Command::new("fixture-cli");
            CodexResumeRoute::new(provider, &json!({"model_provider":provider}), &BTreeMap::new()).unwrap().apply(&mut command).unwrap();
            assert_eq!(command.get_args().count(), 0);
        }
        assert!(CodexResumeRoute::new("", &json!({"model_provider":"openai"}), &BTreeMap::new()).is_err());
        assert!(CodexResumeRoute::new("hf-space", &json!({"model_provider":"missing"}), &BTreeMap::new()).is_err());
    }

    /// 命令边界验证：两个会话的环境和 CLI 覆盖独立，不读取或改写全局配置。
    #[test]
    fn route_overrides_are_isolated_per_process() {
        for kind in ["claude", "codex"] {
            for id in ["a", "b"] {
                let route = Route {
                    supplier: providers::ModelProvider { id: id.into(), kind: kind.into(), name: id.into(),
                        api_url: format!("https://{id}.example/v1"), api_key: format!("fixture-{id}"), model: "opus[1m]".into(),
                        models: std::collections::BTreeMap::from([("sonnet".into(), format!("{id}-sonnet[1m]"))]) },
                    catalog: json!({"models":[{"id":"test-model","isDefault":true}]}),
                    catalog_path: Some(PathBuf::from(format!("C:/cache/{id}.json"))),
                };
                let mut command = Command::new("fixture-cli");
                command.env("ANTHROPIC_API_KEY", "previous");
                route.apply(&mut command);
                let env: std::collections::BTreeMap<_, _> = command.get_envs().map(|(key, value)| (key.to_string_lossy().into_owned(), value.map(|value| value.to_string_lossy().into_owned()))).collect();
                let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
                if kind == "claude" {
                    let settings: Value = serde_json::from_str(&args[args.iter().position(|arg| arg == "--settings").unwrap() + 1]).unwrap();
                    assert_eq!(settings["env"]["ANTHROPIC_AUTH_TOKEN"], format!("fixture-{id}"));
                    assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], format!("https://{id}.example/v1"));
                    assert_eq!(settings["env"]["ANTHROPIC_MODEL"], "opus[1m]");
                    assert_eq!(settings["env"]["ANTHROPIC_API_KEY"], "");
                    assert_eq!(env["ANTHROPIC_AUTH_TOKEN"].as_deref(), Some(format!("fixture-{id}").as_str()));
                } else {
                    let overrides: Vec<toml::Value> = args.chunks_exact(2).map(|pair| {
                        assert_eq!(pair[0], "-c");
                        toml::from_str(&pair[1]).unwrap()
                    }).collect();
                    assert!(overrides.iter().any(|value| value.get("model_provider").and_then(toml::Value::as_str) == Some(CODEX_PROVIDER)));
                    let supplier = overrides.iter().find_map(|value| value.get("model_providers")).unwrap().get(CODEX_PROVIDER).unwrap();
                    assert_eq!(supplier["base_url"].as_str(), Some(format!("https://{id}.example/v1").as_str()));
                    assert_eq!(supplier["env_key"].as_str(), Some("FORGE_SESSION_API_KEY"));
                    assert_eq!(env["FORGE_SESSION_API_KEY"].as_deref(), Some(format!("fixture-{id}").as_str()));
                    assert!(!args.iter().any(|arg| arg.contains("fixture-")));
                }
            }
        }
    }
}
