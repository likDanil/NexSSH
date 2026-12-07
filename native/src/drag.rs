//! Windows shell file drops and streaming SFTP files as virtual Explorer files.
use crate::{AppWindow, files::Event};
use nexssh_core::{
    Core, Error, SessionId, i18n,
    sftp::{self, Planned, Sftp},
};
use nexssh_dragout::{Ended, Item, Outcome, Source};
use slint::{
    ComponentHandle,
    winit_030::{
        WinitWindowAccessor,
        winit::{
            raw_window_handle::{HasWindowHandle, RawWindowHandle},
            window::Window,
        },
    },
};
use std::{
    io::{self, Read},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, DuplexStream},
    runtime::Handle,
    sync::oneshot,
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::GetCursorPos,
};

pub struct LocalDrop {
    pub path: PathBuf,
    pub x: f32,
    pub y: f32,
}

pub fn cursor(window: &Window, scale: f32) -> Option<(f32, f32)> {
    let origin = window.inner_position().ok()?;
    let mut point = POINT::default();
    // Winit's file event has no position. Both coordinates are in physical screen pixels.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((
        (point.x - origin.x) as f32 / scale,
        (point.y - origin.y) as f32 / scale,
    ))
}

pub fn start(
    ui: &AppWindow,
    core: Arc<Core>,
    runtime: &Handle,
    session: SessionId,
    path: String,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
) -> Result<(), String> {
    #[cfg(debug_assertions)]
    let test_folder = std::env::var_os("NEXSSH_DRAG_INTO").map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let test_folder: Option<PathBuf> = None;
    let hwnd = ui
        .window()
        .with_winit_window(|window| {
            let RawWindowHandle::Win32(raw) = window.window_handle().ok()?.as_raw() else {
                return None;
            };
            Some(raw.hwnd.get())
        })
        .flatten();
    if hwnd.is_none() && test_folder.is_none() {
        return Err("Windows drag-and-drop is unavailable for this window".into());
    }
    let name = sftp::base_name(&path);
    let (planned, plan) = oneshot::channel();
    let planning_cancel = Arc::clone(&cancel);
    runtime.spawn(async move {
        let result = async {
            let sftp = core.sessions.sftp(session).await?;
            let files = sftp.plan(&[path], &planning_cancel).await?;
            Ok(Plan { sftp, files })
        }
        .await;
        let _ = planned.send(result);
    });
    let source = Arc::new(RemoteSource {
        runtime: runtime.clone(),
        pending: Mutex::new(Some(plan)),
        plan: OnceLock::new(),
        plan_error: OnceLock::new(),
        cancel,
        progress: Arc::new(Progress {
            events: events.clone(),
            start: Instant::now(),
            total: AtomicU64::default(),
            done: AtomicU64::default(),
            next: AtomicU64::default(),
        }),
        events,
        session,
        finished: AtomicBool::default(),
    });
    let window = ui.as_weak();
    slint::invoke_from_event_loop(move || {
        let Some(ui) = window.upgrade() else {
            source.cancel.store(true, Ordering::Relaxed);
            return;
        };
        let _ = source.events.send(Event::TransferStarted(name));
        let result = match test_folder {
            Some(folder) => {
                use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
                // The headless test backend does not initialize OLE.
                unsafe { OleInitialize(None) }
                    .map(|_| {
                        let result = nexssh_dragout::drop_into(&folder, source.clone());
                        unsafe { OleUninitialize() };
                        result
                    })
                    .and_then(|result| result)
            }
            None => nexssh_dragout::drag(HWND(hwnd.unwrap_or_default() as _), source.clone()),
        };
        // OLE consumes the mouse release, so clear the Slint row's pointer grab.
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerExited);
        match result {
            Ok(Outcome::Dropped) => {}
            Ok(Outcome::Cancelled) => source.complete(
                source
                    .plan_error
                    .get()
                    .cloned()
                    .map_or_else(|| Ok(String::new()), Err),
                false,
            ),
            Err(error) => source.complete(Err(error.message()), false),
        }
    })
    .map_err(|error| error.to_string())
}

struct Plan {
    sftp: Arc<Sftp>,
    files: Vec<Planned>,
}

struct RemoteSource {
    runtime: Handle,
    pending: Mutex<Option<oneshot::Receiver<nexssh_core::Result<Plan>>>>,
    plan: OnceLock<Plan>,
    plan_error: OnceLock<String>,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
    progress: Arc<Progress>,
    session: SessionId,
    finished: AtomicBool,
}

impl RemoteSource {
    fn complete(&self, result: Result<String, String>, cancelled: bool) {
        if !self.finished.swap(true, Ordering::Relaxed) {
            self.cancel.store(true, Ordering::Relaxed);
            let _ = self.events.send(Event::Finished {
                session: self.session,
                result,
                cancelled,
                copy_out: true,
            });
        }
    }

    fn collect(&self) -> Result<Vec<Item>, String> {
        let pending = self
            .pending
            .lock()
            .unwrap()
            .take()
            .ok_or_else(i18n::cancelled)?;
        let plan = self
            .runtime
            .block_on(pending)
            .map_err(|_| i18n::cancelled())?
            .map_err(|error| error.to_string())?;
        let items: Vec<_> = plan
            .files
            .iter()
            .map(|file| Item {
                path: file.names.join("\\"),
                folder: file.folder,
                size: file.size,
                modified: file.modified,
            })
            .collect();
        let long = items
            .iter()
            .filter(|item| item.path.encode_utf16().count() > nexssh_dragout::MAX_PATH_LEN)
            .count();
        if long != 0 {
            return Err(i18n::drag_paths_too_long(long));
        }
        self.progress
            .total
            .store(items.iter().map(|item| item.size).sum(), Ordering::Relaxed);
        let _ = self.plan.set(plan);
        Ok(items)
    }
}

impl Source for RemoteSource {
    fn items(&self) -> Result<Vec<Item>, String> {
        self.collect().inspect_err(|error| {
            let _ = self.plan_error.set(error.clone());
        })
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read + Send>> {
        let plan = self.plan.get().ok_or(io::ErrorKind::NotFound)?;
        let file = plan
            .files
            .get(index)
            .filter(|file| !file.folder)
            .ok_or(io::ErrorKind::NotFound)?;
        let (mut writer, reader) = tokio::io::duplex(1024 * 1024);
        let (finished, result) = oneshot::channel();
        let sftp = Arc::clone(&plan.sftp);
        let cancel = Arc::clone(&self.cancel);
        let path = file.remote.clone();
        let size = file.size;
        self.runtime.spawn(async move {
            let outcome = sftp.read_into(&path, size, &mut writer, &cancel).await;
            drop(writer);
            let _ = finished.send(outcome);
        });
        Ok(Box::new(Reader {
            reader,
            result,
            runtime: self.runtime.clone(),
            eof: false,
            progress: Arc::clone(&self.progress),
        }))
    }

    fn finished(&self, ended: Ended) {
        match ended {
            Ended::Done => self.complete(Ok("dragged".into()), false),
            Ended::Cancelled => self.complete(Err(i18n::cancelled()), true),
            Ended::Failed(error) => self.complete(Err(error), false),
        }
    }
}

struct Reader {
    reader: DuplexStream,
    result: oneshot::Receiver<nexssh_core::Result<()>>,
    runtime: Handle,
    eof: bool,
    progress: Arc<Progress>,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.eof {
            return Ok(0);
        }
        let n = self.runtime.block_on(self.reader.read(buf))?;
        if n > 0 {
            self.progress.read(n as u64);
            return Ok(n);
        }
        self.eof = true;
        match self.runtime.block_on(&mut self.result) {
            Ok(Ok(())) => Ok(0),
            Ok(Err(Error::Cancelled)) | Err(_) => Err(io::ErrorKind::ConnectionAborted.into()),
            Ok(Err(error)) => Err(io::Error::other(error.to_string())),
        }
    }
}

struct Progress {
    events: mpsc::Sender<Event>,
    start: Instant,
    total: AtomicU64,
    done: AtomicU64,
    next: AtomicU64,
}

impl Progress {
    fn read(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
        let now = self.start.elapsed().as_millis() as u64;
        let next = self.next.load(Ordering::Relaxed);
        if now >= next
            && self
                .next
                .compare_exchange(next, now + 100, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let _ = self.events.send(Event::Transfer {
                done: self.done.load(Ordering::Relaxed),
                total: self.total.load(Ordering::Relaxed),
            });
        }
    }
}
