//! Start OLE outside the GPUI mouse callback. DoDragDrop runs its own message loop.
use crate::Client;
use gpui::{Context, MouseMoveEvent, Pixels, Point, Window};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};
include!("../../native/src/shared/drag_source.rs");

pub(super) enum Event {
    Transfer {
        done: u64,
        total: u64,
    },
    Finished {
        session: SessionId,
        result: Result<String, String>,
        cancelled: bool,
        copy_out: bool,
    },
}
pub const START: u32 = WM_APP + 0x52;
#[path = "s3_drag.rs"]
mod s3_drag;
enum Pending {
    Sftp(Arc<RemoteSource>),
    Bucket(Arc<s3_drag::BucketSource>),
}
thread_local! {
    static PENDING:std::cell::RefCell<Option<Pending>>=const{std::cell::RefCell::new(None)};
}
#[derive(Default)]
pub(super) struct State {
    pub(super) transfer: Option<SessionId>,
    pub zones: incoming::Zones,
    pub installed: bool,
    pub origin: Option<(Point<Pixels>, SessionId, String)>,
    pub(super) events: Option<mpsc::Receiver<Event>>,
}

pub fn start(hwnd: HWND) {
    let Some(pending) = PENDING.take() else {
        return;
    };
    let source: Arc<dyn Source> = match &pending {
        Pending::Sftp(s) => s.clone(),
        Pending::Bucket(s) => s.clone(),
    };
    let finish = |r| match &pending {
        Pending::Sftp(s) => finish_drag(s, r),
        Pending::Bucket(s) => s.finish(r),
    };
    #[cfg(test)]
    if let Some(folder) = std::env::var_os("NEXSSH_DRAG_INTO") {
        let result = nexssh_dragout::drop_into(std::path::Path::new(&folder), source.clone());
        finish(result.map_err(|e| e.message()));
        return;
    }
    let result = nexssh_dragout::drag(hwnd, source.clone());
    finish(result.map_err(|e| e.message()));
}
impl Client {
    pub(super) fn drag_file(&mut self, e: &MouseMoveEvent, w: &Window, cx: &mut Context<Self>) {
        let Some((origin, _, _)) = &self.drag.origin else {
            return;
        };
        if !e.dragging() {
            self.drag.origin = None;
            return;
        }
        if f32::from(e.position.x - origin.x)
            .abs()
            .max(f32::from(e.position.y - origin.y).abs())
            < 5.
        {
            return;
        }
        let Some((_, session, path)) = self.drag.origin.take() else {
            return;
        };
        if self.active != Some(session) || self.modal.is_some() || self.drag.events.is_some() {
            return;
        }
        let Some(hwnd) = crate::window_frame::handle(w) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let source = if let Some(b) = self.current().and_then(|t| t.bucket.as_ref()) {
            let Some((store, entry)) = b.drag_entry(&path) else {
                return;
            };
            Pending::Bucket(s3_drag::BucketSource::new(
                store,
                entry,
                self.runtime.handle().clone(),
                session,
                tx,
            ))
        } else {
            if self.files.as_ref().is_none_or(|f| f.busy) {
                return;
            }
            Pending::Sftp(prepare(
                self.core.clone(),
                self.runtime.handle(),
                session,
                path,
                Arc::new(AtomicBool::new(false)),
                tx,
            ))
        };
        PENDING.set(Some(source));
        // No pointers cross the message queue. The source stays on this window thread.
        if self.drag.installed
            && unsafe { PostMessageW(Some(hwnd), START, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            self.drag.events = Some(rx);
            self.drag.transfer = Some(session);
        } else {
            PENDING.take();
            self.notice = self
                .tr("Не удалось начать перетаскивание", "Could not start drag")
                .into();
        }
        cx.notify();
    }
    pub(super) fn poll_drag(&mut self, cx: &mut Context<Self>) {
        while let Some(rx) = &self.drag.events {
            match rx.try_recv() {
                Ok(Event::Transfer { done, total }) => {
                    if let Some(b) = self
                        .tabs
                        .iter_mut()
                        .find(|t| Some(t.id) == self.drag.transfer)
                        .and_then(|t| t.bucket.as_mut())
                    {
                        b.status = format!("S3 · {done} / {total}")
                    } else {
                        self.notice = format!("SFTP · {done} / {total}")
                    }
                }
                Ok(Event::Finished {
                    session,
                    result,
                    cancelled,
                    copy_out,
                }) => {
                    self.drag.events = None;
                    if copy_out {
                        let message = match result {
                            Ok(s) if !s.is_empty() => self
                                .tr("Скопировано в Проводник", "Copied to Explorer")
                                .into(),
                            Err(e) if !cancelled => e,
                            _ => String::new(),
                        };
                        if let Some(b) = self
                            .tabs
                            .iter_mut()
                            .find(|t| t.id == session)
                            .and_then(|t| t.bucket.as_mut())
                        {
                            b.status = message
                        } else if Some(session) == self.active {
                            self.notice = message
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.drag.events = None,
                Err(mpsc::TryRecvError::Empty) => break,
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
#[path = "drop_window.rs"]
pub(crate) mod drop_window;

#[path = "incoming.rs"]
pub(crate) mod incoming;
