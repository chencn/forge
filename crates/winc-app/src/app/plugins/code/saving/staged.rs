//! 保存请求保持目标的独占权直到后台发布完成。

use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use views::{Barrier, FILE, wire::Lease};

#[derive(Debug)]
enum Phase {
    Waiting,
    Preparing(Receiver<Option<Lease>>),
    Sent(Lease),
    Publishing(Receiver<Result<(), String>>),
    Failed,
}
#[derive(Debug)]
pub(super) struct Output {
    generation: u64,
    token: u64,
    barrier: Option<Barrier>,
    phase: Phase,
    sent: bool,
    pub(super) failure: Option<String>,
}

impl Output {
    pub(super) fn new(generation: u64, barrier: Option<Barrier>) -> Self {
        Self {
            generation,
            token: views::serial(),
            barrier,
            phase: Phase::Waiting,
            sent: false,
            failure: None,
        }
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if let Phase::Sent(file) = std::mem::replace(&mut self.phase, Phase::Failed) {
            winc_editor::background::spawn(move || drop(file));
        }
    }
}

fn worker<T: Send + 'static>(
    proxy: Option<crate::winc::WindowProxy>,
    run: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    winc_editor::background::spawn_blocking(move || {
        if tx.send(run()).is_ok()
            && let Some(proxy) = proxy
        {
            let _ = proxy.send_event(UserEvent::ImageReady);
        }
    });
    rx
}

impl Pending {
    pub(super) fn publishing(&self) -> bool {
        self.stage
            .as_ref()
            .is_some_and(|o| matches!(o.phase, Phase::Publishing(_)))
    }

    fn advance(&mut self, app: &mut App) -> Option<bool> {
        let target = self.destination()?.to_owned();
        let output = self.stage.as_mut()?;
        if let Phase::Publishing(rx) = &output.phase {
            return match rx.try_recv() {
                Ok(Ok(())) => Some(true),
                Ok(Err(message)) => {
                    output.failure = Some(message);
                    Some(false)
                }
                Err(TryRecvError::Empty) => None,
                Err(_) => Some(false),
            };
        }
        if !app.code_process_live(&self.plugin, output.generation)
            || !self.receipt.valid()
            || app.plugin_page_file(self.tab) != Some(&self.file)
        {
            return Some(false);
        }
        match &output.phase {
            Phase::Failed => return Some(false),
            Phase::Sent(_) => return None,
            _ => {}
        }
        let plugins = app.plugins.as_mut()?;
        let code = &plugins.code;
        if let Some(b) = output.barrier {
            let Some(now) = code.views.as_ref().and_then(|v| v.barrier(self.tab)) else {
                return Some(false);
            };
            if !now.valid
                || now.view != b.view
                || now.snapshot != b.snapshot
                || now.rejected != b.rejected
            {
                return Some(false);
            }
            if !now.ready
                || app
                    .editor
                    .document(self.tab)
                    .is_some_and(|doc| doc.revision > now.version)
            {
                return None;
            }
            self.version = now.version;
        } else if !code
            .staged
            .get(&self.tab)
            .is_some_and(|input| input.ready())
        {
            return Some(false);
        }
        if app
            .editor
            .document(self.tab)
            .is_none_or(|doc| doc.revision != self.version)
        {
            return Some(false);
        }
        if matches!(output.phase, Phase::Waiting) {
            let reservation = code.reserve_output(app.link.proxy.clone())?;
            output.phase = Phase::Preparing(worker(app.link.proxy.clone(), move || {
                Lease::reserved(None, reservation).ok()
            }));
        }
        let Phase::Preparing(rx) = &output.phase else {
            return Some(false);
        };
        let lease = match rx.try_recv() {
            Ok(Some(lease)) => lease,
            Err(TryRecvError::Empty) => return None,
            _ => return Some(false),
        };
        let Some(handle) = lease.output(output.token) else {
            return Some(false);
        };
        let open = plugins.pages.get(self.tab)?;
        let (path, remote) = place::file_fields(Some(&target));
        let mut fields = vec![
            ("page", Json::String(open.page.clone())),
            ("tab", Json::Number(self.tab.0 as f64)),
            ("version", Json::Number(self.version as f64)),
            ("path", path),
            ("remote", remote),
            ("saveToken", Json::String(self.token.clone()?)),
            ("output", handle),
        ];
        if let Some(b) = output.barrier {
            fields.extend([
                ("view", Json::Number(b.view as f64)),
                ("snapshot", Json::Number(b.snapshot as f64)),
            ]);
        }
        let body = messages::request(
            Json::Number(self.id as f64),
            "winc/save",
            Json::object(fields),
        );
        let process = plugins.code.running.get_mut(&self.plugin)?;
        if !process.send(body, Instant::now()) {
            return Some(false);
        }
        output.sent = true;
        output.phase = Phase::Sent(lease);
        None
    }
}

impl App {
    pub(super) fn advance_stages(&mut self, now: Instant) -> bool {
        let Some(plugins) = self.plugins.as_ref() else {
            return false;
        };
        if !plugins.code.saving.iter().any(|p| p.stage.is_some()) {
            return false;
        }
        let mut done = None;
        for i in 0..plugins.code.saving.len() {
            let Some(p) = self.plugins.as_mut() else {
                return false;
            };
            let pending = &p.code.saving[i];
            if pending.stage.is_none() || now >= pending.until && !pending.publishing() {
                continue;
            }
            let mut req = p.code.saving.swap_remove(i);
            let result = req.advance(self);
            if let Some(success) = result {
                done = Some((req, success));
                break;
            }
            let Some(p) = self.plugins.as_mut() else {
                return false;
            };
            let last = p.code.saving.len();
            p.code.saving.push(req);
            p.code.saving.swap(i, last);
        }
        if let Some((req, success)) = done {
            self.complete_page_request(req, success, false);
            self.request_redraw();
            return true;
        }
        false
    }

    pub(in crate::app::plugins::code) fn staged_reply(
        &mut self,
        plugin: &str,
        id: u64,
        body: Arc<str>,
        received: Instant,
    ) -> bool {
        let Some(plugins) = self.plugins.as_ref() else {
            return false;
        };
        let Some((at, req)) = plugins
            .code
            .saving
            .iter()
            .enumerate()
            .find(|(_, p)| p.plugin == plugin && p.id == id && p.stage.is_some())
        else {
            return false;
        };
        let Some(output) = &req.stage else {
            return false;
        };
        if !matches!(output.phase, Phase::Sent(_)) || received < req.started {
            return true;
        }
        let Some(path) = req.destination().map(Path::to_owned) else {
            return true;
        };
        let all_files = plugins
            .active
            .code
            .get(plugin)
            .is_some_and(|spec| spec.grants.contains(&Permission::AllFiles));
        let root = (!all_files)
            .then(|| self.workspace_root_for(&path))
            .flatten();
        let protected = host::protected(self, &path, Some(req.tab));
        let order = plugins.code.writes.begin(Instant::now(), &path);
        let current = self.plugin_page_file(req.tab) == Some(&req.file)
            && self.code_process_live(plugin, output.generation);
        let Some(req) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.saving.get_mut(at))
        else {
            return true;
        };
        let Some(output) = &mut req.stage else {
            return true;
        };
        let Phase::Sent(lease) = std::mem::replace(&mut output.phase, Phase::Failed) else {
            return true;
        };
        let deadline = req.until;
        let (version, token) = (req.version, output.token);
        let minimum = if output.barrier.is_some() { 1. } else { 0. };
        let bound = req.receipt.clone();
        let disk = req.disk.clone();
        let permit = Arc::downgrade(&req.written);
        output.phase = Phase::Publishing(worker(self.link.proxy.clone(), move || {
            let mut failure = None;
            let publish = || {
                if !current
                    || !bound.valid()
                    || Instant::now() >= deadline
                    || permit.strong_count() == 0
                {
                    return None;
                }
                let message = Json::parse(&body)?;
                if message.get("jsonrpc")?.as_str()? != "2.0" {
                    return None;
                }
                if let Some(error) = message.get("error") {
                    failure = views::live::message(error).filter(|s| !s.trim().is_empty());
                    return None;
                }
                let protected = protected.ok()?;
                let result = message.get("result")?;
                if result.get("version")? != &Json::Number(version as f64) {
                    return None;
                }
                let count = integer(result.get("bytes"), minimum, FILE as f64)? as usize;
                let deadline = if bound.session.is_some() {
                    deadline + views::wire::allowance(count)
                } else {
                    deadline
                };
                let mut data = lease.verified(result, token, count)?;
                let mut version = disk.try_lock().ok()?;
                let access = fs::FileAccess {
                    root: root.as_deref(),
                    limit: FILE,
                    session: bound.session.as_ref(),
                    deadline,
                    cancelled: &|| !bound.valid() || permit.strong_count() == 0,
                };
                if let Err(error) =
                    order.guarded(&path, &protected, &access, |access, protected| {
                        version.write(&path, access, |meta| {
                            access.write_from_checked(&path, &mut data, count, meta, protected)
                        })
                    })
                {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        failure = Some(t!("plugin-page-conflict").to_owned());
                    }
                    return None;
                }
                Some(())
            };
            publish()
                .ok_or_else(|| failure.unwrap_or_else(|| t!("plugin-page-save-failed").to_owned()))
        }));
        true
    }

    pub(super) fn confirm_output(&mut self, req: &Pending, saved: bool) -> bool {
        let Some(output) = &req.stage else {
            return true;
        };
        if !output.sent || !self.code_process_live(&req.plugin, output.generation) {
            return false;
        }
        let Some(page) = self.plugin_page(req.tab) else {
            return false;
        };
        let mut fields = vec![
            ("page", Json::String(page.page.clone())),
            ("tab", Json::Number(req.tab.0 as f64)),
            ("token", Json::Number(output.token as f64)),
            ("version", Json::Number(req.version as f64)),
            ("saved", Json::Bool(saved)),
        ];
        if !saved {
            let reason = if Instant::now() >= req.until {
                "timeout"
            } else if !req.receipt.valid() {
                "sessionLost"
            } else {
                "saveFailed"
            };
            fields.push(("reason", Json::String(reason.to_owned())));
            fields.push((
                "message",
                Json::String(
                    output
                        .failure
                        .as_deref()
                        .unwrap_or(t!("plugin-page-save-failed"))
                        .to_owned(),
                ),
            ));
        }
        self.code_send(&req.plugin, "winc/saveFinished", Json::object(fields));
        if !saved || !req.receipt.valid() || self.plugin_page_file(req.tab) != Some(&req.file) {
            return false;
        }
        if let Some(input) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.staged.get_mut(&req.tab))
        {
            input.bound = req.receipt.clone()
        }
        if let Some(views) = self.plugins.as_mut().and_then(|p| p.code.views.as_mut()) {
            views.saved(req.tab, req.version, &req.receipt);
            if output.barrier.is_some() {
                return views
                    .barrier(req.tab)
                    .is_some_and(|b| b.ready && b.valid && b.version == req.version);
            }
        }
        output.barrier.is_none()
    }
}

#[test]
fn relocated_publish_does_not_confirm_a_moved_destination() {
    for relocated in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = winc_config::files::canonicalize(dir.path()).unwrap();
        let original = root.join("a.csv");
        let output = root.join("out");
        let moved = root.join("moved");
        std::fs::create_dir(&output).unwrap();
        std::fs::write(&original, b"source\n").unwrap();
        let copy = output.join("copy.csv");
        let mut app = App::for_test(Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        let plugin = "acme.a";
        app.code_fake_start(plugin, "test");
        app.code_fake_file_page(plugin, "grid", &["*.csv"]);
        let (tab, _) = app
            .open_page_tab(plugin, "grid", Some(&original), "grid")
            .unwrap();
        app.page_dirty(plugin, "grid", tab, true, (None, None), None);
        app.save_page(tab, Some(copy.clone()), None);
        let (tx, rx) = mpsc::channel();
        let code = &mut app.plugins.as_mut().unwrap().code;
        let mut stage = Output::new(code.running[plugin].generation, None);
        stage.sent = true;
        stage.phase = Phase::Publishing(rx);
        code.saving[0].stage = Some(Box::new(stage));
        // 发布可以使用额外传输时间；只有实际撤回请求才不确认成功。
        code.saving[0].until = Instant::now();
        std::fs::write(&copy, b"published\n").unwrap();
        tx.send(Ok(())).unwrap();
        let published = if relocated {
            let to = winc_backend::fs::Destination::rename(&output, moved.clone(), false).unwrap();
            app.renamed_on_disk(&output, &to);
            moved.join("copy.csv")
        } else {
            copy.clone()
        };
        app.code_tick(Instant::now());
        assert!(!app.page_request_pending(tab));
        assert_eq!(std::fs::read(published).unwrap(), b"published\n");
        let path = if relocated { &original } else { &copy };
        assert_eq!(app.plugin_page_file(tab), Some(path.as_path()));
        assert_eq!(app.editor.document(tab).unwrap().is_dirty(), relocated);
    }
}
