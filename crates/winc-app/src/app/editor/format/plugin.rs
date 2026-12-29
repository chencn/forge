//! 由代码插件的主进程格式化文档：按需启动进程，发出请求，等待应答并按时限结束。

use super::*;

use crate::app::plugins::code::format::{FormatAsk, FormatCheck};

/// 等待异步权限核对或进程就绪时的重试间隔。
const WAIT_POLL: Duration = Duration::from_millis(50);

/// 交给代码插件主进程的格式化请求。
pub(super) struct PluginCall {
    /// 插件标识。
    plugin: String,
    /// 已发出时为进程的启动序号与请求序号，等待进程就绪时为 `None`。
    call: Option<(u64, u64)>,
    /// 应答的时限，从任务开始时算起，包括启动进程的时间。
    timeout: Duration,
    /// 发起请求时的文档版本、语言与格式化范围。
    revision: u64,
    language: &'static str,
    range: Option<std::ops::Range<usize>>,
    /// 尚未完成的异步权限核对。
    check: FormatCheck,
}

impl App {
    /// 执行 `task` 时使用的代码插件：格式化时为格式化该语言的插件，修复时为 `None`。
    ///
    /// 只在项目和用户都没有为语言 `language` 设置命令时使用，由调用方检查。
    pub(super) fn plugin_formatter(&self, task: Task, language: &str) -> Option<&str> {
        (task == Task::Format)
            .then(|| self.code_formatter(language))
            .flatten()
    }

    fn plugin_not_ready_error(&self, plugin: &str) -> FormatError {
        let name = self.plugin_display_name(plugin);
        FormatError::Unavailable(t!("format-plugin-not-ready", name = name))
    }

    fn plugin_no_access_error(&self, plugin: &str) -> FormatError {
        let name = self.plugin_display_name(plugin);
        FormatError::Failed(t!("format-plugin-no-access", name = name))
    }

    /// 请代码插件 `plugin` 的主进程格式化文档 `id`，进程没有在运行时先启动它。`save` 为真时完成
    /// 后继续保存，`selection` 为真时只格式化文档的选区。
    ///
    /// # Errors
    ///
    /// 文档不可格式化，或插件不可用、近期意外退出过多而不再启动时返回 [`FormatError`]。
    pub(super) fn start_plugin_format(
        &mut self,
        plugin: String,
        id: DocumentId,
        save: bool,
        selection: bool,
    ) -> Result<(), FormatError> {
        let doc = self.editor.document(id).ok_or(FormatError::Cancelled)?;
        let sent = doc.format_source().map_err(FormatError::Unavailable)?;
        if let Some(target) = self.code_git_document(id) {
            let text = t!("plugin-log-code-in-git-folder", target = target);
            return Err(FormatError::Unavailable(text));
        }
        // 代码插件只跟踪以文本显示的文档，预览中的文档得不到应答。
        if !doc.shows_text() {
            return Err(FormatError::Unavailable(
                t!("editor-readonly-previewing").to_owned(),
            ));
        }
        if sent.len_bytes() > winc_editor::shell::PLUGIN_TEXT_LIMIT {
            return Err(FormatError::Unavailable(
                t!("format-file-too-large").to_owned(),
            ));
        }
        let revision = doc.revision;
        let language = doc.highlighter.language().id;
        let range = selection.then(|| doc.selection.from()..doc.selection.to());
        if !self.code_format_reaches(&plugin, id) {
            return Err(self.plugin_no_access_error(&plugin));
        }
        self.code_activate(&plugin, false)
            .map_err(FormatError::Unavailable)?;
        let timeout = if save { SAVE_TIMEOUT } else { TIMEOUT };
        self.format.running.push(Running {
            id,
            task: Task::Format,
            organize: false,
            source: RunningSource::Rope(sent),
            save,
            partial: selection,
            started: Instant::now(),
            shown: false,
            cancel: Cancel::default(),
            call: Some(PluginCall {
                plugin,
                call: None,
                timeout,
                revision,
                language,
                range,
                check: FormatCheck::default(),
            }),
            lsp: None,
        });
        self.send_plugin_call(id);
        Ok(())
    }

    /// 插件进程在运行并持有文档 `id` 的发起版本时发出等待中的格式化请求。
    /// 进程已停止、文档已变化或权限被拒绝时立即结束。
    fn send_plugin_call(&mut self, id: DocumentId) {
        let Some(at) = self.format.running.iter().position(|r| r.id == id) else {
            return;
        };
        let (plugin, revision, language, range, sent) = {
            let running = &self.format.running[at];
            let Some(call) = running.call.as_ref().filter(|call| call.call.is_none()) else {
                return;
            };
            let RunningSource::Rope(sent) = &running.source else {
                return;
            };
            (
                call.plugin.clone(),
                call.revision,
                call.language,
                call.range.clone(),
                sent.clone(),
            )
        };
        if !self.code_format_alive(&plugin) {
            let error = self.plugin_not_ready_error(&plugin);
            return self.formatting_done(id, Err(error));
        }
        let Some(doc) = self
            .editor
            .document(id)
            .filter(|doc| doc.revision == revision && doc.highlighter.language().id == language)
        else {
            // 保存时的格式化不提示，由保存继续进行。
            if !self.format.running[at].save && self.editor.document(id).is_some() {
                let task = Task::Format.key();
                self.flash(match self.background_name(id) {
                    None => t!("format-modified-during", task = task),
                    Some(name) => t!("format-modified-during-named", name = name, task = task),
                });
            }
            return self.formatting_done(id, Err(FormatError::Cancelled));
        };
        let ask = FormatAsk {
            document: id,
            revision,
            text: &sent,
            language,
            range,
            tab_size: doc.indent_size(self.editor.tab_width),
            insert_spaces: matches!(doc.indent(), winc_core::Indent::Spaces(_)),
        };
        let mut check = self.format.running[at]
            .call
            .as_mut()
            .map(|c| std::mem::take(&mut c.check))
            .unwrap_or_default();
        let outcome = self.code_format_ask(&plugin, &ask, &mut check);
        if let Some(waiting) = self
            .format
            .running
            .iter_mut()
            .find(|r| r.id == id)
            .and_then(|r| r.call.as_mut())
        {
            waiting.check = check;
            if let Ok(Some(call)) = outcome {
                waiting.call = Some(call);
            }
        }
        if outcome.is_err() {
            let error = self.plugin_no_access_error(&plugin);
            self.formatting_done(id, Err(error));
        }
    }

    /// 插件 `plugin` 停止时立即结束它正在处理的格式化请求。
    pub(in crate::app) fn fail_plugin_formats(&mut self, plugin: &str) {
        let ids: Vec<DocumentId> = (self.format.running.iter())
            .filter(|r| r.call.as_ref().is_some_and(|c| c.plugin == plugin))
            .map(|r| r.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let error = self.plugin_not_ready_error(plugin);
        for id in ids {
            self.formatting_done(id, Err(error.clone()));
        }
    }

    /// 插件 `plugin` 的请求 `call` 是等待中的格式化请求时，不再计时，返回文档和请求时的全文。
    pub(in crate::app) fn format_waiting(
        &mut self,
        plugin: &str,
        call: (u64, u64),
    ) -> Option<(DocumentId, Rope)> {
        let running = (self.format.running.iter_mut()).find(|r| {
            (r.call.as_ref()).is_some_and(|each| each.plugin == plugin && each.call == Some(call))
        })?;
        running.call = None;
        match &running.source {
            RunningSource::Rope(sent) => Some((running.id, sent.clone())),
            RunningSource::Large { .. } => None,
        }
    }

    /// 在后台由 `result` 算出插件对文档 `id` 的格式化结果，由 [`App::poll_formatting`] 处理。
    pub(in crate::app) fn format_answered(
        &mut self,
        id: DocumentId,
        result: impl FnOnce() -> Result<Formatted, FormatError> + Send + 'static,
    ) {
        let sender = self.format.sender.clone();
        self.spawn_then(UserEvent::Formatted, move || {
            let _ = sender.send((id, result().map(FormatOutput::Rope)));
        });
    }

    /// 通知插件取消已发出、仍在等待应答的请求 `call`。
    pub(super) fn cancel_plugin_call(&mut self, call: Option<PluginCall>) {
        if let Some(PluginCall {
            plugin,
            call: Some(call),
            ..
        }) = call
        {
            self.code_completion_cancel(&plugin, call);
        }
    }

    /// 发出进程已就绪的插件请求，结束超过时限仍未应答的请求并通知插件取消，返回下一个时限。
    pub(super) fn plugin_calls_tick(&mut self, now: Instant) -> Option<Instant> {
        let waiting: Vec<DocumentId> = (self.format.running.iter())
            .filter(|r| {
                r.call
                    .as_ref()
                    .is_some_and(|call| call.call.is_none() && now < r.started + call.timeout)
            })
            .map(|r| r.id)
            .collect();
        for id in waiting {
            self.send_plugin_call(id);
        }
        let mut next: Option<Instant> = None;
        let mut expired = Vec::new();
        let dead_ids: Vec<DocumentId> = (self.format.running.iter())
            .filter(|running| {
                running.call.as_ref().is_some_and(|call| {
                    call.call.is_some_and(|(generation, _)| {
                        self.code_format_generation(&call.plugin) != Some(generation)
                    })
                })
            })
            .map(|running| running.id)
            .collect();
        let mut dead = Vec::new();
        for running in &mut self.format.running {
            let Some(call) = running.call.as_ref() else {
                continue;
            };
            if dead_ids.contains(&running.id) {
                dead.extend(running.call.take().map(|call| (running.id, call)));
                continue;
            }
            let at = running.started + call.timeout;
            if now >= at {
                expired.extend(running.call.take().map(|call| (running.id, call)));
            } else {
                let wake = if call.call.is_none() {
                    (now + WAIT_POLL).min(at)
                } else {
                    at
                };
                next = Some(next.map_or(wake, |n| n.min(wake)));
            }
        }
        for (id, call) in dead {
            let error = self.plugin_not_ready_error(&call.plugin);
            self.formatting_done(id, Err(error));
        }
        for (id, call) in expired {
            let tool = self.plugin_display_name(&call.plugin);
            let count = call.timeout.as_secs();
            let error = t!("format-timeout", tool = tool.as_str(), count = count);
            self.code_format_log(&call.plugin, &error);
            self.cancel_plugin_call(Some(call));
            self.formatting_done(id, Err(FormatError::Failed(error)));
        }
        next
    }
}
