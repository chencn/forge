//! 已启用插件提供的调试适配器。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use winc_config::plugin::{Platform, Platforms};

use super::super::platforms::matches_platform;
use crate::app::debug::Adapter;

/// 一个插件在部分系统上提供的适配器，和插件的名称。
type Entry = (Platforms, Adapter, Arc<str>);

/// 插件提供的调试适配器。官方插件的排在其他插件之后，只在没有别的同类型适配器时使用。
#[derive(Debug, Default, PartialEq)]
pub(super) struct Debuggers {
    /// 官方插件以外的适配器，按类型归类，同一类型在每个系统上只有一个。
    others: BTreeMap<String, Vec<Entry>>,
    /// 官方插件的适配器，按加入的顺序排列。
    official: Vec<Entry>,
}

impl Debuggers {
    /// 加入插件 `source` 在 `platforms` 上提供的适配器。
    ///
    /// 同一插件中只有语言不同的适配器合为一个，官方插件的同类型适配器合为一个并使用先加入的。
    /// 官方插件以外的适配器与已有的同类型适配器系统重叠时，只在其余系统上加入并返回错误，错误值为
    /// 重叠的是否都来自同一插件。
    pub(super) fn insert(
        &mut self,
        platforms: Platforms,
        adapter: Adapter,
        source: Arc<str>,
    ) -> Result<(), bool> {
        let official = adapter.official;
        let entries = match official {
            true => &mut self.official,
            false => (self.others)
                .entry(adapter.declared.name.clone())
                .or_default(),
        };
        let mut rest = platforms;
        let mut split = Vec::new();
        for (used, existing, earlier) in entries.iter_mut() {
            let same = match official {
                true => existing.declared.name == adapter.declared.name,
                false => Arc::ptr_eq(earlier, &source) && existing.same_program(&adapter),
            };
            let overlap = used.without(used.without(rest));
            if same && !overlap.is_empty() {
                if *used == overlap {
                    merge_languages(&mut existing.languages, &adapter.languages);
                } else {
                    let mut merged = existing.clone();
                    merge_languages(&mut merged.languages, &adapter.languages);
                    *used = used.without(overlap);
                    split.push((overlap, merged, Arc::clone(earlier)));
                }
                rest = rest.without(overlap);
            }
        }
        entries.extend(split);
        let wanted = rest;
        let mut same = true;
        for (used, existing, earlier) in entries.iter() {
            if existing.declared.name == adapter.declared.name && wanted.without(*used) != wanted {
                same &= Arc::ptr_eq(earlier, &source);
                rest = rest.without(*used);
            }
        }
        if !rest.is_empty() {
            entries.push((rest, adapter, source));
        }
        if rest == wanted || official {
            Ok(())
        } else {
            Err(same)
        }
    }

    /// 是否没有插件提供调试适配器。
    pub(super) fn is_empty(&self) -> bool {
        self.official.is_empty() && self.others.is_empty()
    }

    /// 返回各适配器的类型，不论用于哪种系统，不重复，按名称排列。
    pub(super) fn types(&self) -> BTreeSet<&str> {
        let official = self.official.iter();
        let official = official.map(|(_, adapter, _)| adapter.declared.name.as_str());
        (self.others.keys().map(String::as_str))
            .chain(official)
            .collect()
    }

    /// 返回在系统 `platform` 上可用的适配器，同类型的只取优先的一个。
    ///
    /// 系统未知（`None`，如远端非 Linux Unix 主机或探测完成前）时，若某类型适配器的全部条目合集
    /// 覆盖全部 Unix 系统但按 `macos` 与其余系统拆成了不同命令，回退使用 `Linux` 条目（即 `default`
    /// 命令）。
    pub(super) fn on(&self, platform: Option<Platform>) -> impl Iterator<Item = &Adapter> {
        let mut chosen: Vec<&Adapter> = Vec::new();
        let mut covered: BTreeSet<&str> = BTreeSet::new();
        for (name, entries) in &self.others {
            let before = chosen.len();
            push_matching(entries, name, platform, &mut chosen);
            if chosen.len() > before {
                covered.insert(name.as_str());
            }
        }
        let mut official_names: Vec<&str> = Vec::new();
        for (_, adapter, _) in &self.official {
            let name = adapter.declared.name.as_str();
            if !covered.contains(name) && !official_names.contains(&name) {
                official_names.push(name);
            }
        }
        for name in official_names {
            push_matching(&self.official, name, platform, &mut chosen);
        }
        chosen.into_iter()
    }
}

fn merge_languages(dst: &mut Vec<&'static str>, src: &[&'static str]) {
    for &language in src {
        if !dst.contains(&language) {
            dst.push(language);
        }
    }
}

fn push_matching<'a>(
    entries: &'a [Entry],
    name: &str,
    platform: Option<Platform>,
    out: &mut Vec<&'a Adapter>,
) {
    let exact = entries.iter().any(|(platforms, adapter, _)| {
        adapter.declared.name == name && matches_platform(*platforms, platform)
    });
    let split_unix = platform.is_none() && !exact && {
        let mut union = Platforms::default();
        for (platforms, adapter, _) in entries {
            if adapter.declared.name == name {
                for p in platforms.iter() {
                    union = union.with(p);
                }
            }
        }
        union.includes(Platforms::UNIX)
    };
    for (platforms, adapter, _) in entries {
        let fits = adapter.declared.name == name
            && if split_unix {
                platforms.includes(Platforms::default().with(Platform::Linux))
            } else {
                matches_platform(*platforms, platform)
            };
        if fits {
            out.push(adapter);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_config::plugin::Plugin;

    /// 其他插件的适配器只在声明的系统上代替官方插件的，两者重叠不是冲突。
    #[test]
    fn a_plugin_replaces_the_official_adapter_on_its_platforms() {
        let entries = r#"[{"type":"lldb","languages":["c","cpp"],"commands":["a","b"]},
            {"type":"lldb","language":"rust","commands":["a","b"]},
            {"type":"lldb","language":"c","command":"own","platforms":["linux"]}]"#;
        let plugin = Plugin::parse(
            &format!(
                r#"{{"id":"acme.debug","name":"Debug","version":"1.0.0","winc":">=0.2.0",
                "permissions":["process"],"contributes":{{"debuggers":{entries}}}}}"#
            ),
            "0.2.500",
        )
        .unwrap();
        assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
        let mut found = Debuggers::default();
        for (tool, language) in plugin.debuggers.iter().zip(["c", "cpp", "rust", "c"]) {
            let declared = tool.debugger.as_ref().unwrap();
            let adapter = Adapter {
                declared: Arc::clone(declared),
                commands: declared.commands.on(None).to_vec(),
                languages: vec![language],
                official: tool.command == "a",
                bins: None,
                env: Vec::new(),
                interpreter: Arc::default(),
            };
            assert_eq!(found.insert(tool.platforms, adapter, "x".into()), Ok(()));
        }
        let on = |platform| -> Vec<_> {
            let adapters = found.on(Some(platform));
            adapters
                .map(|a| (&a.commands[0][..], a.languages.clone()))
                .collect()
        };
        assert_eq!(on(Platform::Linux), [("own", vec!["c"])]);
        assert_eq!(on(Platform::Macos), [("a", vec!["c", "cpp", "rust"])]);
    }

    /// 平台部分重叠时拆分条目并保留全部语言；按 macos/default 拆分的条目在未知 Unix 平台下回退到 default。
    #[test]
    fn partial_platform_overlap_preserves_languages_and_split_unix_matches_unknown_host() {
        let entries = r#"[{"type":"lldb","languages":["c","cpp"],"commands":{"macos":["xcrun lldb-dap"],"default":["lldb-dap"]}},
            {"type":"lldb","language":"rust","commands":["lldb-dap"],"platforms":["macos","linux"]}]"#;
        let plugin = Plugin::parse(
            &format!(
                r#"{{"id":"acme.debug","name":"Debug","version":"1.0.0","winc":">=0.2.0",
                "permissions":["process"],"contributes":{{"debuggers":{entries}}}}}"#
            ),
            "0.2.500",
        )
        .unwrap();
        let c_decl = plugin.debuggers[0].debugger.as_ref().unwrap();
        let r_decl = plugin.debuggers[2].debugger.as_ref().unwrap();
        let mut found = Debuggers::default();
        let make = |declared: &Arc<winc_config::plugin::Debugger>,
                    commands: Vec<String>,
                    languages: Vec<&'static str>| Adapter {
            declared: Arc::clone(declared),
            commands,
            languages,
            official: true,
            bins: None,
            env: Vec::new(),
            interpreter: Arc::default(),
        };
        let mac = Platforms::default().with(Platform::Macos);
        let lin_win = Platforms::default()
            .with(Platform::Linux)
            .with(Platform::Windows);
        let unix = Platforms::UNIX;
        assert_eq!(
            found.insert(
                mac,
                make(c_decl, vec!["xcrun lldb-dap".into()], vec!["c", "cpp"]),
                "c".into(),
            ),
            Ok(())
        );
        assert_eq!(
            found.insert(
                lin_win,
                make(c_decl, vec!["lldb-dap".into()], vec!["c", "cpp"]),
                "c".into(),
            ),
            Ok(())
        );
        assert_eq!(
            found.insert(
                unix,
                make(r_decl, vec!["lldb-dap".into()], vec!["rust"]),
                "rust".into(),
            ),
            Ok(())
        );
        let mac_langs: Vec<_> = found
            .on(Some(Platform::Macos))
            .flat_map(|a| a.languages.clone())
            .collect();
        let lin_langs: Vec<_> = found
            .on(Some(Platform::Linux))
            .flat_map(|a| a.languages.clone())
            .collect();
        let win_langs: Vec<_> = found
            .on(Some(Platform::Windows))
            .flat_map(|a| a.languages.clone())
            .collect();
        let unknown: Vec<_> = found
            .on(None)
            .map(|a| (a.commands[0].as_str(), a.languages.clone()))
            .collect();
        assert_eq!(mac_langs, ["c", "cpp", "rust"]);
        assert_eq!(lin_langs, ["c", "cpp", "rust"]);
        assert_eq!(win_langs, ["c", "cpp"]);
        assert_eq!(unknown, [("lldb-dap", vec!["c", "cpp", "rust"])]);
    }
}
