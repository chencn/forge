//! 文件页面显式请求的本地输入快照，只允许读取标签原有的文件。

use super::*;
use views::wire::{Input, Lease};

#[derive(Debug)]
pub(in crate::app::plugins::code) struct Content {
    pub(in crate::app::plugins::code) bound: Receipt,
    pub(in crate::app::plugins::code) plugin: String,
    pub(super) tab: DocumentId,
    file: Arc<Mutex<Option<Lease>>>,
    alive: Arc<()>,
    accepted: Arc<AtomicBool>,
}

impl Process {
    /// 页面关闭后使尚在读取的快照失效。
    pub(in crate::app::plugins::code) fn cancel_stage_read(&mut self, doc: DocumentId) {
        for job in &mut self.jobs {
            if let Some(stage) = &mut job.stage
                && stage.tab == doc
            {
                job.cancel.cancel();
                stage.alive = Arc::new(());
            }
        }
    }
}

impl Content {
    pub(super) fn registration(&self) -> impl FnOnce(&Receipt) -> bool + Send + use<> {
        let file = self.file.clone();
        let accepted = self.accepted.clone();
        let alive = Arc::downgrade(&self.alive);
        move |receipt| {
            if receipt.valid() && alive.upgrade().is_some() {
                accepted.store(true, Ordering::Release);
                true
            } else {
                drop(file.lock().unwrap_or_else(PoisonError::into_inner).take());
                false
            }
        }
    }
    pub(in crate::app::plugins::code) fn ready(&self) -> bool {
        self.accepted.load(Ordering::Acquire) && self.bound.workspace_valid()
    }
    pub(in crate::app::plugins::code) fn release(&self) {
        if let Ok(mut f) = self.file.try_lock()
            && let Some(lease) = f.take()
        {
            winc_editor::background::spawn(move || drop(lease));
        }
    }
}
impl Drop for Content {
    fn drop(&mut self) {
        self.release()
    }
}

impl App {
    pub(super) fn stage_content(
        &mut self,
        plugin: &str,
        id: Json,
        tab: DocumentId,
        (path, root): (PathBuf, Option<PathBuf>),
        disk: DiskVersion,
        bound: Receipt,
    ) {
        let method = "winc/readFile";
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let code = &mut plugins.code;
        if code.running.get(plugin).is_some_and(|p| {
            p.jobs
                .iter()
                .any(|j| j.stage.as_ref().is_some_and(|s| s.tab == tab))
        }) || code.saving.iter().any(|p| p.tab == tab)
            || self.editor.document(tab).is_none_or(|d| d.is_dirty())
        {
            return self.code_answer(plugin, id, method, Err(write_conflict()));
        }
        let size = views::wire::input_size(Some(&disk));
        let Some(room) = code.reserve_stage(size) else {
            return self.code_answer(plugin, id, method, Err(busy(MAX_JOBS)));
        };
        let state = Content {
            bound: bound.clone(),
            plugin: plugin.into(),
            tab,
            file: Default::default(),
            alive: Arc::new(()),
            accepted: Default::default(),
        };
        let holder = state.file.clone();

        let input = Input {
            path,
            root,
            deadline: Instant::now()
                + FILE_TIMEOUT
                + if bound.session.is_some() {
                    views::wire::allowance(size)
                } else {
                    Duration::ZERO
                },
            bound: bound.clone(),
            alive: Arc::downgrade(&state.alive),
        };

        let token = views::serial();
        self.code_spawn(
            plugin,
            (id, method, Some(Box::new(state))),
            false,
            bound,
            move |cancel, bound| {
                let alive = input.alive.clone();
                let lease =
                    Lease::reserved(Some(input), room).map_err(|error| match error.kind() {
                        io::ErrorKind::FileTooLarge => {
                            (TOO_LARGE, t!("plugin-log-code-file-too-large").to_owned())
                        }
                        io::ErrorKind::PermissionDenied => denied(),
                        io::ErrorKind::WouldBlock => busy(MAX_JOBS),
                        io::ErrorKind::AlreadyExists => write_conflict(),
                        _ => (FAILED, t!("plugin-view-failed").to_owned()),
                    })?;
                if cancel.is_cancelled() || !bound.valid() || alive.strong_count() == 0 {
                    return Err(lost());
                }
                let handle = lease.json(token, true).ok_or_else(denied)?;
                let mut version = disk.try_lock().map_err(|_| write_conflict())?;
                if !version.record_read(lease.version, false) {
                    return Err(write_conflict());
                }
                *holder.lock().unwrap_or_else(PoisonError::into_inner) = Some(lease);

                Ok(Payload::File(Json::object([("content", handle)])))
            },
        );
    }
}
