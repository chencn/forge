//! 图片标签中的 GIF 播放。后台只预解码下一帧，到达显示时刻后才替换文档中的图片。

use super::*;
use std::sync::Weak;
use std::time::{Duration, Instant};
use winc_preview::image::Gif;

type Decoded = (Gif, Option<(Picture, Duration)>);

/// 失焦的 Wayland 窗口仍可能可见，给合成器留出送达帧回调的时间。
#[cfg(target_os = "linux")]
const GIF_REDRAW_TIMEOUT: Duration = Duration::from_millis(500);

/// 每次只将解码器交给一个后台任务。暂停或不可见时释放解码器持有的编码数据与画布。
pub(super) struct Playback {
    picture: Weak<Picture>,
    due: Option<Instant>,
    decoder: Option<Gif>,
    /// 暂停时后台任务还没结束，重新播放也要丢弃它返回的帧。
    discard: bool,
    sender: mpsc::Sender<Decoded>,
    receiver: mpsc::Receiver<Decoded>,
}

impl Playback {
    /// 绑定已装入的首帧，初始为暂停状态。
    pub(super) fn new(gif: Gif, picture: &Arc<Picture>) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            picture: Arc::downgrade(picture),
            due: None,
            decoder: Some(gif),
            discard: false,
            sender,
            receiver,
        }
    }

    /// 暂停播放并收回已完成的后台解码任务，立即释放编码数据与合成画布。
    fn stop(&mut self) {
        self.due = None;
        if let Ok((decoder, _)) = self.receiver.try_recv() {
            self.decoder = Some(decoder);
        }
        self.discard = self.decoder.is_none();
        if let Some(gif) = &mut self.decoder {
            gif.release();
        }
    }

    fn decode(&mut self, proxy: &Option<crate::winc::WindowProxy>) {
        let Some(mut gif) = self.decoder.take() else {
            return;
        };
        let (sender, proxy) = (self.sender.clone(), proxy.clone());
        winc_editor::background::spawn(move || {
            let frame = gif.next_frame();
            if sender.send((gif, frame)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::GifReady);
            }
        });
    }
}

impl App {
    /// 到期但仍在等待后台解码的 GIF 也算正在播放。
    #[cfg(target_os = "linux")]
    fn has_playing_gif(&self) -> bool {
        self.preview
            .images
            .gifs
            .values()
            .any(|gif| gif.due.is_some())
    }

    /// Linux 上应用主动请求最小化时立即暂停，窗口管理器可能不通知最小化状态。
    #[cfg(target_os = "linux")]
    pub(in crate::app) fn stop_gifs(&mut self) {
        if !self.frame.bench.silent() {
            for gif in self.preview.images.gifs.values_mut() {
                gif.stop();
            }
        }
    }

    /// 指定图片为多帧 GIF 时返回是否正在播放。
    pub(crate) fn gif_playing_for(&self, id: DocumentId, picture: &Arc<Picture>) -> Option<bool> {
        let gif = self.preview.images.gifs.get(&id)?;
        (gif.picture.as_ptr() == Arc::as_ptr(picture)).then_some(gif.due.is_some())
    }

    /// 当前图片为多帧 GIF 时返回是否正在播放。
    pub(crate) fn gif_playing(&self) -> Option<bool> {
        let doc = self.editor.active()?;
        self.gif_playing_for(doc.id, doc.picture()?)
    }

    /// 切换当前图片的播放状态。
    pub(in crate::app) fn toggle_gif(&mut self) {
        if let Some(playing) = self.gif_playing()
            && let Some(doc) = self.editor.active()
            && let Some(gif) = self.preview.images.gifs.get_mut(&doc.id)
        {
            if playing {
                gif.stop();
            } else {
                gif.due = Some(Instant::now());
            }
            self.request_redraw();
        }
    }

    /// 仅推进可见窗格中的动画，返回最近的显示时刻。解码超时时由后台任务唤醒。
    pub(in crate::app) fn gif_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.preview.images.gifs.is_empty() {
            return None;
        }
        let unseen = self.unseen();
        #[cfg(target_os = "linux")]
        if !unseen && !self.window.focused && !self.frame.bench.silent() && self.has_playing_gif() {
            if self.waits_for_callback() {
                return self.wayland_gif_tick(now);
            }
            // X11 最小化时有时既不变更尺寸也不通知遮挡。读取窗口属性需要一次往返，
            // 各窗格共用查询结果，且只在事件循环原本就会醒来时检查。
            let check = &mut self.preview.images.gif_minimize_check;
            if check.is_none_or(|at| now >= at) {
                *check = Some(now + Duration::from_millis(250));
                if self.window.handle.as_ref().and_then(|w| w.is_minimized()) == Some(true) {
                    return self.advance_gifs(now, true);
                }
            }
        } else {
            // 恢复焦点或暂停后，下一次失焦播放要重新等待重绘。
            self.preview.images.gif_redraw_deadline = None;
        }
        self.advance_gifs(now, unseen)
    }

    /// Wayland 没有最小化通知。重绘请求一直等不到帧回调时，按不可见处理。
    /// 重绘开始时由 `advance_images` 清除截止时间，之后再按 GIF 帧间隔唤醒。
    #[cfg(target_os = "linux")]
    fn wayland_gif_tick(&mut self, now: Instant) -> Option<Instant> {
        if let Some(deadline) = self.preview.images.gif_redraw_deadline {
            if now >= deadline {
                self.preview.images.gif_redraw_deadline = None;
                return self.advance_gifs(now, true);
            }
            return Some(deadline);
        }
        let wake = self.advance_gifs(now, false);
        if self.frame.dirty && self.has_playing_gif() {
            let deadline = now + GIF_REDRAW_TIMEOUT;
            self.preview.images.gif_redraw_deadline = Some(deadline);
            return Some(deadline);
        }
        wake
    }

    fn advance_gifs(&mut self, now: Instant, unseen: bool) -> Option<Instant> {
        let editor = &mut self.editor;
        let active = editor.active().map(|doc| doc.id);
        let mut redraw = false;
        let mut wake = None;
        self.preview.images.gifs.retain(|&id, gif| {
            let Some(index) = editor.index_of(id) else {
                return false;
            };
            let doc = &mut editor.documents[index];
            if !doc
                .picture()
                .is_some_and(|p| Arc::as_ptr(p) == gif.picture.as_ptr())
            {
                return false;
            }
            let Some(due) = gif.due else {
                gif.stop();
                return true;
            };
            let visible =
                (active == Some(id) && self.layout.editor.w > 0.0 && self.layout.editor.h > 0.0)
                    || editor.panes.others.iter().any(|pane| {
                        pane.active == Some(id)
                            && self
                                .panes
                                .rects
                                .iter()
                                .any(|r| r.id == pane.id && r.editor.w > 0.0 && r.editor.h > 0.0)
                    });
            if unseen || !visible {
                gif.stop();
                return true;
            }
            if now >= due {
                gif.decode(&self.link.proxy);
                let Ok((mut decoder, frame)) = gif.receiver.try_recv() else {
                    return true;
                };
                if std::mem::take(&mut gif.discard) {
                    decoder.release();
                    gif.decoder = Some(decoder);
                    gif.decode(&self.link.proxy);
                    return true;
                }
                gif.decoder = Some(decoder);
                redraw = true;
                let Some((picture, delay)) = frame else {
                    gif.due = None;
                    return true;
                };
                // 每帧使用新的图片标识，缩放缓存与仍在绘制的旧帧均不能用于新帧；
                // 刚退出的上一帧无人再持有时回收其像素缓冲，避免每帧重复分配整张画布。
                let picture = Arc::new(picture);
                gif.picture = Arc::downgrade(&picture);
                if let Some(PictureState::Ready(old)) =
                    doc.picture.replace(PictureState::Ready(picture))
                    && let Ok(Picture {
                        source: winc_preview::image::Source::Raster(pixels),
                        ..
                    }) = Arc::try_unwrap(old)
                    && let Some(decoder) = &mut gif.decoder
                {
                    decoder.recycle(pixels.rgba);
                }
                gif.due = Some(now + delay);
                gif.decode(&self.link.proxy);
            }
            wake = wake.into_iter().chain(gif.due).min();
            true
        });
        if redraw {
            self.request_redraw();
        }
        wake
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一黑一白两帧的 1 × 1 GIF。
    fn playing_gif() -> (App, DocumentId, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two.gif");
        let bytes = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\
            ,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
            ,\0\0\0\0\x01\0\x01\0\0\x02\x02\x4c\x01\0;";
        std::fs::write(&path, bytes).unwrap();
        let mut editor = winc_editor::Editor::default();
        editor.open(&path);
        let doc = editor.active().unwrap();
        let (id, revision) = (doc.id, doc.revision);
        let mut app = App::for_test(editor, winc_config::Config::default());
        app.layout.editor.w = 100.0;
        app.layout.editor.h = 100.0;
        app.accept_image((id, revision, image::load_tab(&path)));
        app.toggle_gif();
        assert_eq!(app.gif_playing(), Some(true));
        (app, id, dir)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_stops_only_when_redraw_stalls() {
        let (mut app, id, _dir) = playing_gif();
        app.window.focused = false;
        let now = Instant::now();
        let gif = app.preview.images.gifs.get_mut(&id).unwrap();
        let mut decoder = gif.decoder.take().unwrap();
        let next = decoder.next_frame();
        gif.sender.send((decoder, next)).unwrap();
        gif.due = Some(now + Duration::from_secs(10));

        // 帧间隔较长仍应按重绘请求计时。失焦后每次重绘又有其他动画请求重绘也能继续播放。
        assert_eq!(app.wayland_gif_tick(now), Some(now + GIF_REDRAW_TIMEOUT));
        app.advance_images();
        app.frame.dirty = true;
        let due = app.preview.images.gifs[&id].due.unwrap();
        let before = app.editor.active().unwrap().picture().unwrap().clone();
        let deadline = due + GIF_REDRAW_TIMEOUT;
        assert_eq!(app.wayland_gif_tick(due), Some(deadline));
        let shown = app.editor.active().unwrap().picture().unwrap().clone();
        assert!(!Arc::ptr_eq(&before, &shown));

        // 新帧未获得绘制机会，只等一次超时。还原时保持暂停。
        let late = due + Duration::from_millis(200);
        assert_eq!(app.wayland_gif_tick(late), Some(deadline));
        assert_eq!(app.wayland_gif_tick(deadline), None);
        app.advance_images();
        app.window.focused = true;
        assert_eq!(app.gif_tick(deadline), None);
        assert_eq!(app.gif_playing(), Some(false));
        assert!(Arc::ptr_eq(
            &shown,
            app.editor.active().unwrap().picture().unwrap()
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_stops_while_waiting_for_decode() {
        let (mut app, id, _dir) = playing_gif();
        app.window.focused = false;
        let gif = app.preview.images.gifs.get_mut(&id).unwrap();
        let mut decoder = gif.decoder.take().unwrap();
        let sender = gif.sender.clone();
        let now = Instant::now();
        let deadline = now + GIF_REDRAW_TIMEOUT;
        assert_eq!(app.wayland_gif_tick(now), Some(deadline));
        assert_eq!(app.wayland_gif_tick(deadline), None);
        let frame = decoder.next_frame();
        sender.send((decoder, frame)).unwrap();
        assert_eq!(app.gif_tick(deadline), None);
        assert_eq!(app.gif_playing(), Some(false));
        assert!(app.preview.images.gifs[&id].decoder.is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_redraw_timeout_resets_on_focus_and_pause() {
        let (mut app, id, _dir) = playing_gif();
        let now = Instant::now();
        let due = now + Duration::from_secs(10);
        app.preview.images.gifs.get_mut(&id).unwrap().due = Some(due);
        app.window.focused = false;
        let first = now + GIF_REDRAW_TIMEOUT;
        assert_eq!(app.wayland_gif_tick(now), Some(first));

        // 在重绘到来前重新获得焦点。再次失焦时应从本次请求开始计时。
        app.window.focused = true;
        assert_eq!(app.gif_tick(now), Some(due));
        app.window.focused = false;
        assert_eq!(
            app.wayland_gif_tick(first),
            Some(first + GIF_REDRAW_TIMEOUT)
        );
        app.toggle_gif();
        assert_eq!(app.gif_tick(first), None);
        assert!(app.preview.images.gif_redraw_deadline.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_checks_minimization_on_existing_wakes_while_a_pane_is_playing() {
        let (mut app, id, _dir) = playing_gif();
        let now = Instant::now();
        let due = now + Duration::from_secs(10);
        app.preview.images.gifs.get_mut(&id).unwrap().due = Some(due);
        app.window.focused = false;
        app.editor.split(winc_editor::panes::Axis::Row).unwrap();
        app.place_panes();
        app.editor.new_untitled();

        // 只有另一窗格仍显示 GIF。查询限频不应取代原来的帧定时器。
        let check = now + Duration::from_millis(250);
        assert_eq!(app.gif_tick(now), Some(due));
        assert_eq!(app.gif_tick(now + Duration::from_millis(100)), Some(due));
        assert_eq!(app.preview.images.gif_minimize_check, Some(check));
        assert_eq!(app.gif_tick(check), Some(due));
        assert!(app.preview.images.gif_minimize_check.unwrap() > check);
        app.editor.close_everywhere(id).unwrap();
        assert_eq!(app.gif_tick(check), None);
        assert!(app.preview.images.gifs.is_empty());
    }

    #[test]
    fn restart_discards_frame_in_flight_when_minimized() {
        let (mut app, id, _dir) = playing_gif();
        let gif = app.preview.images.gifs.get_mut(&id).unwrap();
        let mut decoder = gif.decoder.take().unwrap();
        let sender = gif.sender.clone();
        decoder.next_frame().unwrap();
        let second = decoder.next_frame().unwrap();
        let first = app.editor.active().unwrap().picture().unwrap().clone();

        // 最小化时第二帧还在解码，恢复并手动重播之后任务才返回。
        app.window.minimized = true;
        assert_eq!(app.gif_tick(Instant::now()), None);
        assert_eq!(app.gif_playing(), Some(false));
        app.window.minimized = false;
        app.toggle_gif();
        sender.send((decoder, Some(second))).unwrap();
        assert_eq!(app.gif_tick(Instant::now()), None);
        assert!(Arc::ptr_eq(
            &first,
            app.editor.active().unwrap().picture().unwrap()
        ));

        let gif = &app.preview.images.gifs[&id];
        let (_, frame) = gif.receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        let Source::Raster(pixels) = frame.unwrap().0.source else {
            panic!("GIF 应解码为位图");
        };
        assert_eq!(pixels.rgba, [0, 0, 0, 255]);
    }
}
