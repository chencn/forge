//! 插件提供的语言服务器、调试适配器、格式化和修正命令。

use super::*;

/// 收集各插件的工具时共用的设置和位置。
pub(super) struct ToolPlugins<'a> {
    pub(super) config: &'a Config,
    pub(super) platform: Option<Platform>,
    pub(super) home: Option<&'a str>,
}

/// 按平台去重把一条工具记录加入 `entries`。与已有条目平台重叠时只在其余平台加入并返回错误，
/// 错误值为重叠条目是否都来自同一来源。
pub(super) fn push_tool_entry<T>(
    entries: &mut Vec<ToolEntry<T>>,
    (platforms, bins, needs): (Platforms, Bins, Requires),
    value: T,
    source: Arc<str>,
) -> Result<(), bool> {
    let mut available = platforms;
    let mut same = true;
    for (used, _, earlier, ..) in entries.iter() {
        if platforms.without(*used) != platforms {
            same &= Arc::ptr_eq(earlier, &source);
        }
        available = available.without(*used);
    }
    let overlap = available != platforms;
    if !available.is_empty() {
        entries.push((available, value, source, bins, needs));
    }
    if overlap { Err(same) } else { Ok(()) }
}

/// 加入一种语言的工具。与已有条目的系统重叠时只在其余系统上加入并返回错误，错误值为重叠的
/// 条目是否都来自同一来源。
pub(super) fn insert_tool<T>(
    map: &mut ToolTable<T>,
    id: &'static str,
    place: (Platforms, Bins, Requires),
    value: T,
    source: Arc<str>,
) -> Result<(), bool> {
    push_tool_entry(map.entry(id).or_default(), place, value, source)
}

/// 收集中的各插件的语言服务器声明。
#[derive(Default)]
pub(super) struct ServerLists {
    other: Vec<Arc<plugin::Server>>,
    official: Vec<Arc<plugin::Server>>,
}

impl ServerLists {
    /// 返回收集官方插件（`official` 为 `true`）或其他插件的声明的列表。
    pub(super) fn of(&mut self, official: bool) -> OwnServers<'_> {
        let list = if official {
            &mut self.official
        } else {
            &mut self.other
        };
        OwnServers { list, official }
    }

    /// 返回全部声明，官方插件的排在最后。
    pub(super) fn finish(mut self) -> plugin::Servers {
        self.other.append(&mut self.official);
        plugin::Servers::new(self.other)
    }
}

/// 一个插件的语言服务器声明加入的列表。
pub(super) struct OwnServers<'a> {
    list: &'a mut Vec<Arc<plugin::Server>>,
    official: bool,
}

impl OwnServers<'_> {
    /// 加入代入设置后命令为 `line`、适用于 `platforms` 的声明 `server`，并按已授予的权限 `grants`
    /// 过滤其安装命令。返回是否由它代替官方插件的服务器：来自其他插件，并且参与自动选择。
    fn add(
        &mut self,
        server: &Arc<plugin::Server>,
        line: &str,
        platforms: Platforms,
        grants: &[Permission],
    ) -> bool {
        let mut server = Arc::clone(server);
        if server.line != line {
            server = Arc::new(server.with_line(line.to_owned()));
        }
        let permitted = |recipe: &plugin::ServerInstall| {
            platforms.iter().all(|platform| {
                plugin::permits(grants, &recipe.command, platform == Platform::Windows)
            })
        };
        let drop_install = server.install.iter().any(|recipe| !permitted(recipe));
        if self.official || server.platforms != platforms || drop_install {
            let edited = Arc::make_mut(&mut server);
            if self.official {
                edited.official = true;
            }
            edited.platforms = platforms;
            if drop_install {
                edited.install.retain(permitted);
            }
        }
        let replaces = server.auto && !self.official;
        if !self.list.contains(&server) {
            self.list.push(server);
        }
        replaces
    }
}

/// 加入插件为语言 `id` 提供的语言服务器命令 `entry`。同一插件在相同系统、相同目录中查找的命令
/// 排在已有的之后依次尝试，否则按系统重叠报告重复或冲突。
fn insert_server(
    map: &mut ToolTable<Vec<winc_config::LspCommand>>,
    id: &'static str,
    place: (Platforms, Bins, Requires),
    entry: winc_config::LspCommand,
    source: Arc<str>,
) -> Result<(), bool> {
    let same =
        map.get_mut(id).into_iter().flatten().find(|known| {
            known.0 == place.0 && Arc::ptr_eq(&known.2, &source) && known.3 == place.1
        });
    match same {
        Some((_, commands, ..)) if !commands.contains(&entry) => {
            commands.push(entry);
            Ok(())
        }
        _ => insert_tool(map, id, place, vec![entry], source),
    }
}

pub(super) fn tool_on<'a, T>(
    map: &'a ToolTable<T>,
    id: &str,
    platform: Option<Platform>,
) -> Option<(&'a T, &'a str)> {
    map.get(id)?
        .iter()
        .find(|(platforms, ..)| matches_platform(*platforms, platform))
        .map(|(_, command, source, ..)| (command, source.as_ref()))
}

/// 返回插件为语言 `id` 在 `platform` 上的工具指定的存放程序的目录，以及插件需要的程序。
pub(super) fn place_on<T>(
    map: &ToolTable<T>,
    id: &str,
    platform: Option<Platform>,
) -> Option<(Bins, Requires)> {
    let entries = map.get(id)?;
    let entry = entries
        .iter()
        .find(|(platforms, ..)| matches_platform(*platforms, platform))?;
    Some((entry.3.clone(), Arc::clone(&entry.4)))
}

/// 返回插件各工具 `localBin` 列出的目录的合集，没有工具列出时为 `None`。
pub(in crate::app::plugins) fn plugin_bins(plugin: &Plugin) -> Bins {
    let tools = (plugin.language_servers.iter())
        .chain(&plugin.debuggers)
        .chain(&plugin.formatters)
        .chain(&plugin.fixers);
    let mut bins: Vec<String> = Vec::new();
    for bin in tools.flat_map(|tool| tool.local_bin.iter().flatten()) {
        if !bins.contains(bin) {
            bins.push(bin.clone());
        }
    }
    (!bins.is_empty()).then(|| Arc::from(bins))
}

/// 返回工具 `tool` 在其各系统上的命令，命令相同的系统共用一项。设置按 `values` 代入，值为空的
/// 选项代入该系统上的 `discover.auto`。工具命令不经过 shell，路径设置与 `auto` 开头的 `~/` 在
/// 代入前按 `home` 展开。引用无法代入时返回 `None`。调试适配器可以有多个依次尝试的命令，其他工具
/// 只有一个。
pub(super) fn tool_commands(
    tool: &plugin::Tool,
    plugin: &Plugin,
    values: &BTreeMap<String, String>,
    home: Option<&str>,
) -> Option<Vec<(Platforms, Vec<String>)>> {
    let mut commands: Vec<(Platforms, Vec<String>)> = Vec::new();
    for platform in tool.platforms.iter() {
        let value = |key: &str| {
            let setting = plugin.settings.iter().find(|setting| setting.key == key)?;
            let value = values.get(key)?;
            let auto = (setting.discover.as_ref())
                .and_then(|discover| discover.auto_on(Some(platform)))
                .filter(|_| value.is_empty());
            Some(match home {
                Some(home) if setting.is_path() || auto.is_some() => {
                    plugin::expand_home(auto.unwrap_or(value), home)
                }
                _ => auto.unwrap_or(value).to_owned(),
            })
        };
        let lines = match &tool.debugger {
            Some(debugger) => debugger.commands.on(Some(platform)),
            None => std::slice::from_ref(&tool.command),
        };
        let command = (lines.iter())
            .map(|line| plugin::tool_command(line, value))
            .collect::<Option<Vec<_>>>()?;
        match commands.iter_mut().find(|(_, seen)| *seen == command) {
            Some((platforms, _)) => *platforms = platforms.with(platform),
            None => commands.push((Platforms::default().with(platform), command)),
        }
    }
    Some(commands)
}

impl Contributions {
    /// 收集插件 `plugin` 的工具。`tools_only` 为 `true` 时只收集语言服务器和调试适配器。
    pub(super) fn add_tools(
        &mut self,
        plugin: &Plugin,
        (grants, tools_only): (&[Permission], bool),
        place: &ToolPlugins,
        (lookup, mut servers): (
            impl Fn(&str) -> Option<&'static winc_syntax::Language>,
            OwnServers<'_>,
        ),
        problems: &mut Vec<String>,
    ) {
        let source = Arc::<str>::from(plugin.name.as_str());
        let (values, _) = setting_values(plugin, place.config.plugins_settings.get(&plugin.id));
        let plugin_needs = required(&plugin.requires, plugin, &values);
        let settings = super::super::interface::setting_lookup(plugin, place.config);
        for (field, tools) in [
            ("languageServers", &plugin.language_servers),
            ("debuggers", &plugin.debuggers),
            ("formatters", &plugin.formatters),
            ("fixers", &plugin.fixers),
        ] {
            if tools_only && !matches!(field, "languageServers" | "debuggers") {
                continue;
            }
            for tool in tools {
                if !tool.when.settings_hold(&settings) {
                    continue;
                }
                if (!grants.contains(&Permission::Process)
                    && tool
                        .env
                        .iter()
                        .any(|(name, _)| plugin::changes_program_lookup(name)))
                    || (field == "debuggers" && !grants.contains(&Permission::Process))
                    || !tool.platforms.iter().all(|platform| {
                        plugin::permits_tool(grants, &tool.command, platform == Platform::Windows)
                    })
                {
                    problems.push(uncovered(field, &tool.command));
                    continue;
                }
                let Some(language) = lookup(&tool.language) else {
                    if matches_platform(tool.platforms, place.platform) {
                        problems.push(t!(
                            "settings-plugin-unknown-language",
                            id = tool.language.as_str()
                        ));
                    }
                    continue;
                };
                let Some(commands) = tool_commands(tool, plugin, &values, place.home) else {
                    problems.push(t!(
                        "settings-plugin-tool-skipped",
                        field = field,
                        command = tool.command.as_str()
                    ));
                    continue;
                };
                let mut inserted = Ok(());
                let mut conflict_target = language.id.to_owned();
                for (platforms, mut commands) in commands {
                    let source = Arc::clone(&source);
                    let bins = tool.local_bin.as_deref().map(Arc::from);
                    let entry_place = (platforms, bins.clone(), Arc::clone(&plugin_needs));
                    let id = language.id;
                    if let Some(debugger) = &tool.debugger {
                        conflict_target.clone_from(&debugger.name);
                        let adapter = Adapter {
                            declared: Arc::clone(debugger),
                            commands,
                            languages: vec![id],
                            official: servers.official,
                            bins,
                            env: tool.env.clone(),
                            interpreter: Arc::default(),
                        };
                        let added = self.debug.insert(platforms, adapter, source);
                        inserted = inserted.and(added);
                        continue;
                    }
                    let command = commands.swap_remove(0);
                    let added = match field {
                        "languageServers" => {
                            let server = tool.server.as_ref();
                            if server.is_some_and(|server| {
                                !servers.add(server, &command, platforms, grants)
                            }) {
                                continue;
                            }
                            let mut entry = winc_config::LspCommand::from(command);
                            entry.env.clone_from(&tool.env);
                            insert_server(&mut self.lsp, id, entry_place, entry, source)
                        }
                        "formatters" => {
                            let entry = (command, tool.format_on_save);
                            insert_tool(&mut self.format, id, entry_place, entry, source)
                        }
                        _ => insert_tool(&mut self.fix, id, entry_place, command, source),
                    };
                    inserted = inserted.and(added);
                }
                if let Err(same) = inserted {
                    let report = if same { repeated } else { conflict };
                    let note = report(field, &conflict_target);
                    // 一个调试适配器条目的各种语言重叠时只说明一次。
                    if tool.debugger.is_none() || !problems.contains(&note) {
                        problems.push(note);
                    }
                }
            }
        }
    }
}
