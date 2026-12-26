//! Windows CF_HDROP carries an HDROP handle directly, not a pointer to a handle.
use crate::{Client, Message};
use gpui::{Bounds, IntoElement, Pixels, Styled, Window, canvas, point, px};
use nexssh_core::SessionId;
use std::{
    cell::{Cell, RefCell},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL, S_OK},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            Ole::*,
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
    core::{Ref, Result, implement},
};

#[derive(Clone)]
pub(crate) struct Zone {
    rect: Bounds<Pixels>,
    scale: f32,
    session: SessionId,
    seq: usize,
    dir: String,
    folder: bool,
}
pub(crate) type Zones = Rc<RefCell<Vec<Zone>>>;
impl Client {
    pub(crate) fn drop_area(
        &self,
        busy: bool,
        dir: String,
        folder: bool,
    ) -> Option<impl IntoElement + use<>> {
        let session = self.active?;
        if self.modal.is_some() || busy {
            return None;
        }
        let zones = self.drag.zones.clone();
        let seq = self.file_request;
        Some(
            canvas(
                move |bounds, w, _| {
                    let rect = bounds.intersect(&w.content_mask().bounds);
                    zones.borrow_mut().push(Zone {
                        rect,
                        scale: w.scale_factor(),
                        session,
                        seq,
                        dir,
                        folder,
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}
#[cfg(test)]
thread_local! {pub(super) static TARGET:RefCell<Option<IDropTarget>>=const{RefCell::new(None)};}
pub(crate) fn register(w: &Window, tx: async_channel::Sender<Message>) -> Zones {
    let zones = Zones::default();
    if let Some(hwnd) = crate::window_frame::handle(w) {
        let target: IDropTarget = Incoming {
            hwnd,
            zones: zones.clone(),
            tx,
            accept: Cell::new(false),
        }
        .into();
        // Window creation and destruction run on the same STA. GPUI revokes on teardown.
        unsafe {
            let _ = RevokeDragDrop(hwnd);
            if let Err(e) = RegisterDragDrop(hwnd, &target) {
                log::error!("SFTP drop target: {e}");
            }
            #[cfg(test)]
            TARGET.set(Some(target));
        }
    }
    zones
}
#[implement(IDropTarget)]
struct Incoming {
    hwnd: HWND,
    zones: Zones,
    tx: async_channel::Sender<Message>,
    accept: Cell<bool>,
}
fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as _,
        ..Default::default()
    }
}
impl Incoming {
    fn hit(&self, p: &POINTL) -> Option<Zone> {
        let mut pt = POINT { x: p.x, y: p.y };
        unsafe {
            ScreenToClient(self.hwnd, &mut pt).ok().ok()?;
        }
        self.zones
            .borrow()
            .iter()
            .filter(|z| {
                z.rect
                    .contains(&point(px(pt.x as f32 / z.scale), px(pt.y as f32 / z.scale)))
            })
            .max_by_key(|z| z.folder)
            .cloned()
    }
}
#[allow(non_snake_case)]
impl IDropTarget_Impl for Incoming_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        p: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        self.accept
            .set(unsafe { data.ok()?.QueryGetData(&format()) == S_OK });
        self.DragOver(keys, p, out)
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, p: &POINTL, out: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *out = if self.accept.get() && self.hit(p).is_some() {
                *out & DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.accept.set(false);
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        p: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe {
            let allowed = (*out & DROPEFFECT_COPY) == DROPEFFECT_COPY;
            *out = DROPEFFECT_NONE;
            if !self.accept.replace(false) || !allowed {
                return Ok(());
            }
            let Some(z) = self.hit(p) else { return Ok(()) };
            let mut medium = data.ok()?.GetData(&format())?;
            let handle = HDROP(medium.u.hGlobal.0);
            let mut paths = Vec::new();
            if !handle.is_invalid() {
                for i in 0..DragQueryFileW(handle, u32::MAX, None) {
                    let mut buf = vec![0; DragQueryFileW(handle, i, None) as usize + 1];
                    let len = DragQueryFileW(handle, i, Some(&mut buf)) as usize;
                    if len > 0 && len < buf.len() {
                        paths.push(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
                    }
                }
            }
            ReleaseStgMedium(&mut medium);
            if !paths.is_empty()
                && self
                    .tx
                    .try_send(Message::Upload(z.session, z.seq, z.dir, paths))
                    .is_ok()
            {
                *out = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }
}
