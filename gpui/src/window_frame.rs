//! Windows caption handling, resize handles and a notification icon while hidden.
use gpui::Window;
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{ClientToScreen, CreateRoundRectRgn, DeleteObject, ScreenToClient, SetWindowRgn},
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
};

#[cfg(windows)]
const TRAY: u32 = WM_APP + 0x4e;
#[cfg(windows)]
const ACTIVATE: u32 = WM_APP + 0x50;
#[cfg(windows)]
pub(crate) fn handle(w: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(w).ok()?.as_raw() else {
        return None;
    };
    Some(HWND(h.hwnd.get() as *mut _))
}

pub fn install(_w: &Window) -> bool {
    #[cfg(windows)]
    if let Some(hwnd) = handle(_w) {
        set_window_icons(hwnd);
        // The subclass owns no Rust data and is removed with its HWND.
        unsafe {
            let restart = RegisterWindowMessageW(windows::core::w!("TaskbarCreated"));
            return SetWindowSubclass(hwnd, Some(events), 1, restart as usize).as_bool();
        }
    }
    false
}

#[cfg(windows)]
fn set_window_icons(hwnd: HWND) {
    use windows::Win32::Foundation::HINSTANCE;
    unsafe {
        let module = HINSTANCE(GetWindowLongPtrW(hwnd, GWLP_HINSTANCE) as *mut _);
        let dpi = GetDpiForWindow(hwnd);
        // tauri-winres embeds icon.ico as resource 32512 (IDI_APPLICATION).
        // LR_SHARED keeps the handles valid for all windows for the module lifetime.
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let size = GetSystemMetricsForDpi(metric, dpi);
            if let Ok(icon) = LoadImageW(Some(module), IDI_APPLICATION, IMAGE_ICON, size, size, LR_SHARED) {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}

#[cfg(windows)]
const CAPTION_ONLY: usize = 2;

pub(crate) const FILE_RADIUS: i32 = 12;

/// Match the visible GPUI border even when the OS reserves invisible resize margins.
#[cfg(windows)]
fn shape_file_window(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return;
        }
        if IsZoomed(hwnd).as_bool() {
            SetWindowRgn(hwnd, None, true);
            return;
        }

        let mut frame = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        if GetWindowRect(hwnd, &mut frame).is_err()
            || GetClientRect(hwnd, &mut client).is_err()
            || !ClientToScreen(hwnd, &mut origin).as_bool()
            || client.right <= 0 || client.bottom <= 0
        {
            return;
        }
        let x = origin.x - frame.left;
        let y = origin.y - frame.top;
        let diameter = (2 * FILE_RADIUS * GetDpiForWindow(hwnd) as i32 + 48) / 96;
        // GDI excludes the final row and column of a round rect.
        let region = CreateRoundRectRgn(
            x, y, x + client.right + 1, y + client.bottom + 1, diameter, diameter,
        );
        // Ownership transfers to Windows only on success.
        if !region.is_invalid() && SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
        }
    }
}

/// File windows share native dragging and resize borders but have no tray icon.
#[cfg(windows)]
pub(crate) fn install_caption(hwnd: HWND) {
    set_window_icons(hwnd);
    // The subclass has no associated Rust data and is removed at WM_NCDESTROY.
    unsafe {
        if SetWindowSubclass(hwnd, Some(events), CAPTION_ONLY, 0).as_bool() {
            shape_file_window(hwnd);
        }
    }
}

#[cfg(windows)]
fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

#[cfg(windows)]
pub fn show_minimized(w: &mut Window) {
    // GPUI created a hidden window. Show it on the taskbar without taking focus.
    if let Some(hwnd) = handle(w)
        && unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE) }.as_bool()
    {
        return;
    }
    w.activate_window();
}

pub fn hide(_w: &Window, _english: bool) -> bool {
    #[cfg(windows)]
    if let Some(hwnd) = handle(_w) {
        // The window owns the shared image. Never hide unless Explorer accepted the icon.
        unsafe {
            let mut data = icon_data(hwnd);
            data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
            data.uCallbackMessage = TRAY + u32::from(_english);
            data.hIcon = HICON(
                SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_SMALL as usize)), None).0 as *mut _,
            );
            if data.hIcon.is_invalid() {
                data.hIcon = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
            }
            for (dst, ch) in data.szTip.iter_mut().zip("NexSSH".encode_utf16()) {
                *dst = ch;
            }
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                if !IsWindowVisible(hwnd).as_bool() || ShowWindowAsync(hwnd, SW_HIDE).as_bool() {
                    return true;
                }
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }
    false
}

#[cfg(windows)]
unsafe extern "system" fn events(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    restart: usize,
) -> LRESULT {
    // All coordinates here are physical client pixels, including on monitors left of the primary.
    unsafe {
        if matches!(msg, WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK) && wp.0 == HTCAPTION as usize {
            // GPUI's focus handler prevents the default mouse action. Let Windows
            // handle caption clicks directly so dragging and double-clicking work.
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCHITTEST
            && !IsZoomed(hwnd).as_bool()
            && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0
        {
            let mut pt = POINT {
                x: lp.0 as i16 as i32,
                y: (lp.0 >> 16) as i16 as i32,
            };
            let mut rect = RECT::default();
            if ScreenToClient(hwnd, &mut pt).as_bool()
                && GetClientRect(hwnd, &mut rect).is_ok()
                && (0..rect.right).contains(&pt.x)
                && (0..rect.bottom).contains(&pt.y)
            {
                let dpi = GetDpiForWindow(hwnd);
                let edge = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi).max(4);
                let x = if pt.x < edge {
                    0
                } else if pt.x >= rect.right - edge {
                    2
                } else {
                    1
                };
                let y = if pt.y < edge {
                    0
                } else if pt.y >= rect.bottom - edge {
                    2
                } else {
                    1
                };
                let hit = [
                    [HTTOPLEFT, HTTOP, HTTOPRIGHT],
                    [HTLEFT, HTCLIENT, HTRIGHT],
                    [HTBOTTOMLEFT, HTBOTTOM, HTBOTTOMRIGHT],
                ][y][x];
                if hit != HTCLIENT {
                    return LRESULT(hit as isize);
                }
            }
        }
        if msg == WM_DPICHANGED {
            set_window_icons(hwnd);
        }
        if id == CAPTION_ONLY {
            if matches!(msg, WM_SIZE | WM_DPICHANGED) {
                shape_file_window(hwnd);
            } else if msg == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(hwnd, Some(events), id);
            }
            return DefSubclassProc(hwnd, msg, wp, lp);
        }
        if msg == ACTIVATE {
            show(hwnd);
            return LRESULT(0);
        }
        #[cfg(test)]
        if msg == crate::drag::drop_window::DROP {
            if let Err(e) = crate::drag::drop_window::drop_fixture(hwnd) {
                eprintln!("OLE fixture: {e}");
            }
            return LRESULT(0);
        }
        if msg == crate::drag::START {
            crate::drag::start(hwnd);
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            let _ = RemoveWindowSubclass(hwnd, Some(events), id);
        }
        let tray = msg == TRAY || msg == TRAY + 1;
        if tray && wp.0 == 1 && !IsWindowVisible(hwnd).as_bool() {
            match lp.0 as u32 {
                WM_LBUTTONUP => {}
                WM_RBUTTONUP => {
                    let Ok(menu) = CreatePopupMenu() else {
                        return LRESULT(0);
                    };
                    let (open, quit) = if msg == TRAY {
                        (
                            windows::core::w!("Открыть NexSSH"),
                            windows::core::w!("Выйти"),
                        )
                    } else {
                        (windows::core::w!("Open NexSSH"), windows::core::w!("Quit"))
                    };
                    let _ = AppendMenuW(menu, MF_STRING, 1, open);
                    let _ = AppendMenuW(menu, MF_STRING, 2, quit);
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = SetForegroundWindow(hwnd);
                    let action = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        p.x,
                        p.y,
                        None,
                        hwnd,
                        None,
                    )
                    .0;
                    let _ = DestroyMenu(menu);
                    if action == 0 {
                        return LRESULT(0);
                    }
                    if action == 2 {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        return LRESULT(0);
                    }
                }
                _ => return LRESULT(0),
            }
            show(hwnd);
            return LRESULT(0);
        }
        if restart != 0 && msg as usize == restart && !IsWindowVisible(hwnd).as_bool() {
            show(hwnd);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(windows)]
fn show(hwnd: HWND) {
    unsafe {
        let hidden = !IsWindowVisible(hwnd).as_bool();
        if hidden {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if hidden {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}
#[cfg(windows)]
pub fn activate(w: &Window, installed: bool) {
    // ShowWindow synchronously dispatches resize and focus callbacks. Defer it
    // until GPUI has finished updating its borrowed window.
    if installed
        && let Some(hwnd) = handle(w)
        && unsafe { PostMessageW(Some(hwnd), ACTIVATE, WPARAM(0), LPARAM(0)) }.is_ok()
    {
        return;
    }
    w.activate_window();
}

pub fn is_hidden(_w: &Window) -> bool {
    #[cfg(windows)]
    if let Some(hwnd) = handle(_w)
        && !unsafe { IsWindowVisible(hwnd) }.as_bool()
    {
        return true;
    }
    false
}
