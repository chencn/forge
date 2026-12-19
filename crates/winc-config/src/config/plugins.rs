//! 插件目录的位置，以及合并不同窗口在配置文件中写入的插件设置。

use super::fields::read_bool;
use super::*;

/// 返回配置文件旁的插件目录。无法确定配置目录时返回 `None`。
pub fn plugins_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("plugins"))
}

const PLUGIN_ACTIVE: Field = Field {
    key: "active",
    hint: Hint::Object,
    read: |config, value, name, problems| {
        let Some(items) = value.as_object() else {
            problems.push(t!("config-not-object", name = name));
            return;
        };
        for (id, active) in items {
            let problems = &mut problems.key(id);
            if crate::plugin::valid_id(id) {
                if let Some(active) = read_bool(active, id, problems) {
                    config.plugins_active.insert(id.clone(), active);
                }
            } else {
                problems.on_key(t!("config-plugin-invalid", field = id.as_str()));
            }
        }
    },
    write: |config| {
        let active = &config.plugins_active;
        (!active.is_empty())
            .then(|| Json::object(active.iter().map(|(id, &on)| (id.as_str(), Json::Bool(on)))))
    },
};

const PLUGIN_SETTINGS: Field = Field {
    key: "settings",
    hint: Hint::Object,
    read: |config, value, name, problems| {
        let Some(plugins) = value.as_object() else {
            problems.push(t!("config-not-object", name = name));
            return;
        };
        for (id, values) in plugins {
            let problems = &mut problems.key(id);
            if !crate::plugin::valid_id(id) {
                problems.on_key(t!("config-plugin-invalid", field = id.as_str()));
            } else if let Some(values) = values.as_object() {
                config.plugins_settings.insert(id.clone(), values.clone());
            } else {
                problems.push(t!("config-not-object", name = id.as_str()));
            }
        }
    },
    write: |config| {
        let settings = &config.plugins_settings;
        (!settings.is_empty()).then(|| {
            Json::object(
                settings
                    .iter()
                    .map(|(id, values)| (id.as_str(), Json::Object(values.clone()))),
            )
        })
    },
};

const PLUGIN_DEV: Field = Field {
    key: "dev",
    hint: Hint::Array,
    read: |config, value, name, problems| {
        let Some(paths) = value.as_array() else {
            problems.push(t!("config-not-array", name = name));
            return;
        };
        for (index, path) in paths.iter().enumerate() {
            let problems = &mut problems.index(index);
            if let Some(path) = crate::run::text(path)
                .map(std::path::PathBuf::from)
                .filter(|path| path.is_absolute() && !winc_backend::is_remote(path))
            {
                if !config.plugins_dev.contains(&path) {
                    config.plugins_dev.push(path);
                }
            } else {
                problems.push(t!("config-plugin-dev-path", name = name));
            }
        }
    },
    write: |config| {
        (!config.plugins_dev.is_empty()).then(|| {
            Json::Array(
                config
                    .plugins_dev
                    .iter()
                    .map(|path| Json::String(path.to_string_lossy().into_owned()))
                    .collect(),
            )
        })
    },
};

pub(super) const PLUGINS: &[Field] = &[
    Field {
        key: "enabled",
        hint: Hint::Bool,
        read: |config, value, name, problems| {
            config.plugins_enabled = read_bool(value, name, problems)
        },
        write: |config| config.plugins_enabled.map(Json::Bool),
    },
    PLUGIN_ACTIVE,
    PLUGIN_SETTINGS,
    PLUGIN_DEV,
    Field {
        key: "checkUpdates",
        hint: Hint::Bool,
        read: |config, value, name, problems| {
            config.plugins_check_updates = read_bool(value, name, problems)
        },
        write: |config| config.plugins_check_updates.map(Json::Bool),
    },
];
pub(super) const PROJECT_PLUGINS: &[Field] = &[PLUGIN_ACTIVE];

pub(super) fn merge(
    field: &Field,
    new: &Config,
    base: &Config,
    old: Option<&Json>,
) -> Option<Json> {
    let new = (field.write)(new);
    let base = (field.write)(base);
    match field.key {
        "active" => merge_object(new.as_ref(), base.as_ref(), old, false),
        "settings" => merge_object(new.as_ref(), base.as_ref(), old, true),
        "dev" => {
            let new = new.as_ref().and_then(Json::as_array).unwrap_or_default();
            let base = base.as_ref().and_then(Json::as_array).unwrap_or_default();
            let mut old = old.and_then(Json::as_array).unwrap_or_default().to_vec();
            old.retain(|path| !base.contains(path) || new.contains(path));
            for path in new {
                if !base.contains(path) && !old.contains(path) {
                    old.push(path.clone());
                }
            }
            (!old.is_empty()).then_some(Json::Array(old))
        }
        _ => new,
    }
}

fn merge_object(
    new: Option<&Json>,
    base: Option<&Json>,
    old: Option<&Json>,
    nested: bool,
) -> Option<Json> {
    let new = new.and_then(Json::as_object);
    let base = base.and_then(Json::as_object);
    let mut result = old.and_then(Json::as_object).cloned().unwrap_or_default();
    let keys = new
        .into_iter()
        .flat_map(|map| map.keys())
        .chain(base.into_iter().flat_map(|map| {
            map.keys()
                .filter(|key| new.is_none_or(|map| !map.contains_key(*key)))
        }));
    for key in keys {
        let new = new.and_then(|map| map.get(key));
        let base = base.and_then(|map| map.get(key));
        if new == base {
            continue;
        }
        let value = if nested {
            merge_object(new, base, result.get(key), false)
        } else {
            new.cloned()
        };
        if let Some(value) = value {
            result.insert(key.clone(), value);
        } else {
            result.remove(key);
        }
    }
    (!result.is_empty()).then_some(Json::Object(result))
}
