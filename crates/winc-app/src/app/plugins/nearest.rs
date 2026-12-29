//! 为引用 `${file:nearest:<name>}` 的插件命令在后台查找当前文件上级目录中的标记。
//!
//! 查找从当前文件所在目录开始向上，文件在项目之内时到项目根目录为止，否则到文件系统根目录为止。
//! 远程项目的各级候选路径在一次往返中问完。查找期间命令等待，结果送回后按原来的目标和输入继续
//! 运行。多个命令可以同时等待，各自的结果按请求编号对应。

use super::*;

/// 等待查找结果的插件命令。
pub(in crate::app) struct PendingNearest {
    command: PluginCommand,
    target: OwnedPluginTarget,
    root: Option<PathBuf>,
    inputs: BTreeMap<String, ResolvedInput>,
    pinned_document: bool,
    request: u64,
}

/// 后台查找的结果：各名称所在的最近目录，找不到时为 `None`。
#[derive(Debug)]
pub(crate) struct NearestFound {
    request: u64,
    start: PathBuf,
    found: Vec<(String, Option<PathBuf>)>,
}

/// 查找得到、尚未用于展开命令的目录。
pub(in crate::app) struct NearestValues {
    start: PathBuf,
    found: Vec<(String, PathBuf)>,
}

/// 从 `start` 向上到 `stop`（含）为止依次查看各级目录，返回各名称最近的所在目录。
fn search(start: &Path, stop: Option<&Path>, names: &[String]) -> Vec<(String, Option<PathBuf>)> {
    let remote = winc_backend::is_remote(start);
    let mut levels = Vec::new();
    for level in start.ancestors() {
        if remote && !winc_backend::is_remote(level) {
            break;
        }
        levels.push(level);
        if Some(level) == stop {
            break;
        }
    }
    let paths: Vec<PathBuf> = (levels.iter())
        .flat_map(|level| names.iter().map(|name| winc_backend::join(level, name)))
        .collect();
    let found = winc_backend::fs::metadata_many(&paths);
    (names.iter().enumerate())
        .map(|(index, name)| {
            let level = (levels.iter().enumerate())
                .find(|(depth, _)| found[depth * names.len() + index].is_ok())
                .map(|(_, level)| level.to_path_buf());
            (name.clone(), level)
        })
        .collect()
}

impl App {
    /// 返回命令引用的各名称所在的最近目录。
    ///
    /// 结果尚未查找时在后台开始查找并返回 `Err(true)`，命令在结果送回后继续运行。有名称找不到
    /// 时提示命令不可用并返回 `Err(false)`。
    pub(in crate::app) fn plugin_nearest(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
        pinned_document: bool,
    ) -> Result<Vec<(String, PathBuf)>, bool> {
        if command.nearest.is_empty() {
            return Ok(Vec::new());
        }
        let at = self.plugin_command_context_at(target);
        let Some(start) = at.file_dir().map(Path::to_path_buf) else {
            return Err(false);
        };
        let stop = at.root().filter(|root| start.starts_with(root));
        let stop = stop.map(Path::to_path_buf);
        if let Some(values) = self.plugin_runtime.command_runs.nearest_values.take()
            && values.start == start
        {
            let found: Vec<(String, PathBuf)> = values
                .found
                .into_iter()
                .filter(|(name, _)| command.nearest.contains(name))
                .collect();
            if found.len() == command.nearest.len() {
                return Ok(found);
            }
        }
        let load = self.queue_plugin_nearest(command, target, inputs, pinned_document, start, stop);
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginNearest(Box::new(load())));
            });
            Err(true)
        } else {
            Err(self.receive_plugin_nearest(load()))
        }
    }

    /// 记下等待查找结果的命令，返回在 `start` 至 `stop` 之间查找的工作。
    pub(in crate::app) fn queue_plugin_nearest(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
        pinned_document: bool,
        start: PathBuf,
        stop: Option<PathBuf>,
    ) -> impl FnOnce() -> NearestFound + Send + use<> {
        // 查找期间用户可能切换标签，命令仍作用于发出请求时的当前文档。
        let target = match (target, self.editor.active()) {
            (PluginTarget::Active, Some(doc)) => PluginTarget::Tab(doc.id),
            _ => target,
        };
        let runs = &mut self.plugin_runtime.command_runs;
        runs.nearest_requests += 1;
        let request = runs.nearest_requests;
        runs.nearest.push(PendingNearest {
            command: command.clone(),
            target: OwnedPluginTarget::from_target(target),
            root: self.editor.root().map(Path::to_path_buf),
            inputs: inputs.clone(),
            pinned_document,
            request,
        });
        let names = command.nearest.clone();
        move || NearestFound {
            found: search(&start, stop.as_deref(), &names),
            request,
            start,
        }
    }

    /// 处理查找结果。项目与命令均未变化时按原来的目标和输入继续运行，有名称找不到时提示命令
    /// 不可用。返回命令是否已开始运行或提示。
    pub(in crate::app) fn receive_plugin_nearest(&mut self, done: NearestFound) -> bool {
        let runs = &mut self.plugin_runtime.command_runs;
        let Some(index) = (runs.nearest.iter()).position(|pending| pending.request == done.request)
        else {
            return false;
        };
        let pending = runs.nearest.remove(index);
        if pending.root.as_deref() != self.editor.root()
            || !self.plugin_commands().contains(&pending.command)
        {
            return false;
        }
        let mut found = Vec::with_capacity(done.found.len());
        for (name, level) in done.found {
            let Some(level) = level else {
                let message = t!("settings-plugin-command-nearest", name = name.as_str());
                self.notify(NoticeKind::Error, message.to_owned());
                return false;
            };
            found.push((name, level));
        }
        self.plugin_runtime.command_runs.nearest_values = Some(NearestValues {
            start: done.start,
            found,
        });
        let target = pending.target.as_target();
        // 文档已不是当前标签时，以它作为命令读写的文档。
        let moved = matches!(target, PluginTarget::Tab(id) if self.editor.active().map(|doc| doc.id) != Some(id));
        let started = self.execute_plugin_command_now(
            &pending.command,
            target,
            &pending.inputs,
            pending.pinned_document || moved,
        );
        self.plugin_runtime.command_runs.nearest_values = None;
        self.request_redraw();
        started
    }
}
