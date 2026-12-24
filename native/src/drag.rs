//! Windows shell file drops and streaming SFTP files as virtual Explorer files.
use crate::{AppWindow, files::Event};
include!("shared/drag_source.rs");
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
use std::path::PathBuf;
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
    let name = nexssh_core::sftp::base_name(&path);
    let source = prepare(core, runtime, session, path, cancel, events);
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
        finish_drag(&source, result.map_err(|error| error.message()));
    })
    .map_err(|error| error.to_string())
}
