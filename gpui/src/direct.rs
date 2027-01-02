//! Direct is an in-process Rust ABI. Only use modules built against the exact host rlib.
pub use crate::Client;
use anyhow::{Context as _, Result, ensure};
pub use gpui;
use gpui::{Context, Div, Window};
pub use nexssh_core;
pub use nexssh_extensions::Slot;
use sha2::{Digest, Sha256};

type StableEntry = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> usize;

#[derive(Clone, Copy)]
pub(crate) enum Loaded {
    Direct(Hooks),
    Stable(StableEntry,Option<nexssh_extensions::paint::PaintEntry>),
}

fn stable_handler(entry: StableEntry) -> nexssh_extensions::StableHandler {
    std::sync::Arc::new(move |input| {
        ensure!(input.len() <= 65536, "Event too large");
        let mut output = vec![0u8; 32768];
        // SAFETY: the approved module stays mapped. Both buffers are host-owned
        // and live only for this call. No Rust objects cross the C boundary.
        let size = unsafe {
            entry(
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        ensure!(
            (1..=output.len()).contains(&size),
            "Invalid Stable 1 response"
        );
        output.truncate(size);
        Ok(String::from_utf8(output)?)
    })
}

#[derive(Clone, Copy)]
pub struct Hooks {
    pub activate: fn(&mut Client, &mut Window, &mut Context<Client>),
    pub compose: fn(Slot, Div, &Client, &mut Context<Client>) -> Div,
    pub deactivate: fn(&mut Client, &mut Window, &mut Context<Client>),
}

#[doc(hidden)]
pub const STAMP: [u8; 16] = include!(concat!(env!("OUT_DIR"), "/direct_stamp.rs")).to_le_bytes();

/// Export static data rather than passing Rust objects through an extern C signature.
#[macro_export]
macro_rules! direct_extension {
    ($hooks:expr) => {
        #[unsafe(no_mangle)]
        pub static NEXSSH_V1_BUILD: [u8; 16] = $crate::direct::STAMP;
        #[unsafe(no_mangle)]
        pub static NEXSSH_V1_HOOKS: $crate::direct::Hooks = $hooks;
    };
}

impl Client {
    pub fn core(&self) -> &nexssh_core::Core {
        &self.core
    }
    pub fn tabs(
        &self,
    ) -> impl Iterator<Item = (nexssh_core::SessionId, &str, nexssh_core::SessionStatus)> {
        self.tabs.iter().map(|t| (t.id, t.title.as_str(), t.status))
    }
    pub fn active_session(&self) -> Option<nexssh_core::SessionId> {
        self.active
    }
    pub fn activate_tab(
        &mut self,
        id: nexssh_core::SessionId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.iter().any(|t| t.id == id) {
            self.select(Some(id), w, cx)
        }
    }
    pub fn save_preferences(&mut self) {
        self.save()
    }

    pub(crate) fn toggle_direct(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.extension_busy {
            return;
        }
        if self.extensions.approved(id) {
            if let Err(e) = self.extensions.forget_native(id) {
                self.extension_result = Some(Err(e.to_string()));
                cx.notify();
                return;
            }
            if let Some(hooks) = self.direct_modules.remove(id) {
                (hooks.deactivate)(self, w, cx);
            }
            self.extension_bus.reconcile(&self.extensions);
            self.publish_profiles();
            if self.extension_panel.as_ref().is_some_and(|p| p.id == id) {
                self.extension_panel = None;
                w.focus(&self.focus);
            }
            cx.notify();
            return;
        }
        let Some(m) = self.extensions.items().find(|m| m.id == id).cloned() else {
            return;
        };
        let Some(spec) = m.native else { return };
        let registry = self.extensions.clone();
        let english = self.english;
        let id = id.to_owned();
        self.extension_busy = true;
        self.extension_result = None;
        cx.spawn_in(w,async move |this,cx|{
            let owner=id.clone();
            let result=cx.background_executor().spawn(async move{
                let image=prepare(&registry,&owner,&spec)?;
                let warning=if english {
                    "This DLL will run now and automatically at each NexSSH launch with full access to files, credentials and SSH sessions. Enable only if you trust this code. Disable it in Extensions to stop autostart."
                }else{
                    "DLL запустится сейчас и при каждом запуске NexSSH с полным доступом к файлам, паролям и SSH-сессиям. Включайте только доверенный код. Отменить автозапуск можно в разделе «Расширения»."
                };
                let answer=rfd::AsyncMessageDialog::new()
                    .set_title("NexSSH · Native API 1")
                    .set_level(rfd::MessageLevel::Warning)
                    .set_buttons(rfd::MessageButtons::OkCancel)
                    .set_description(format!("{warning}\n\n{owner} · {}\nSHA-256: {}",m.version,spec.dll_sha256))
                    .show().await;
                Ok::<_,anyhow::Error>((answer==rfd::MessageDialogResult::Ok).then_some(image))
            }).await;
            let _=this.update_in(cx,|v,w,cx|{
                v.extension_busy=false;
                if let Err(e)=result.and_then(|image|match image{
                    Some(bytes)=>v.start_direct(id,bytes,w,cx),
                    None=>Ok(())
                }){v.extension_result=Some(Err(format!("{e:#}")))}
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn restore_native(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let pending: Vec<_> = self
            .extensions
            .items()
            .filter(|m| self.extensions.approved(&m.id))
            .filter_map(|m| Some((m.id.clone(), m.native.clone()?)))
            .collect();
        if pending.is_empty() {
            return;
        }
        self.extension_busy = true;
        let registry = self.extensions.clone();
        cx.spawn_in(w, async move |this, cx| {
            for (id, spec) in pending {
                let source = registry.clone();
                let key = id.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { prepare(&source, &key, &spec) })
                    .await;
                if this
                    .update_in(cx, |v, w, cx| {
                        if let Err(error) =
                            result.and_then(|image| v.start_direct(id.clone(), image, w, cx))
                        {
                            v.extensions.warnings.push(format!("{id}: {error:#}"));
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update_in(cx, |v, w, cx| {
                v.extension_busy = false;
                v.tick_extensions(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_direct(
        &mut self,
        id: String,
        bytes: Vec<u8>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let spec = self
            .extensions
            .items()
            .find(|m| m.id == id)
            .and_then(|m| m.native.as_ref())
            .context("Missing native descriptor")?;
        let stable = spec.stable();
        let hash = format!("{stable}:{}", spec.dll_sha256);
        let hooks = if let Some(hooks) = self.direct_cache.get(&hash) {
            *hooks
        } else {
            let hooks = load_approved(&bytes, &self.core.data_dir, stable)?;
            self.direct_cache.insert(hash, hooks);
            hooks
        };
        match hooks {
            Loaded::Direct(hooks) => {
                (hooks.activate)(self, w, cx);
                if let Err(e) = self.extensions.remember_native(&id) {
                    (hooks.deactivate)(self, w, cx);
                    return Err(e);
                }
                self.direct_modules.insert(id, hooks);
            }
            Loaded::Stable(entry, painter) => {
                let active=self.extensions.items().any(|m|m.id==id && m.permissions.contains("canvas"));
                ensure!(!active || painter.is_some(),"Missing nexssh_paint_v1 export");
                self.extensions.attach_stable(&id, stable_handler(entry))?;
                self.publish_profiles();
                if active && let Some(paint)=painter {self.extension_bus.painters.insert(id,paint);}
            }
        }
        Ok(())
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_restore_stable(
        &mut self,
        expected: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        assert!(self.smoke);
        let id = "nexssh.stable-focus";
        self.extensions
            .install(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../extensions/examples/stable-focus.nexext"),
            )
            .unwrap();
        let spec = self
            .extensions
            .items()
            .find(|m| m.id == id)
            .unwrap()
            .native
            .as_ref()
            .unwrap();
        assert!(spec.stable());
        assert_eq!(spec.dll_sha256, expected);
        self.extensions.remember_native(id).unwrap();
        self.extensions = nexssh_extensions::Registry::load(&self.core.data_dir);
        self.restore_native(w, cx);
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_direct(&mut self, expected: &str, w: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke);
        let id = "nexssh.direct-demo";
        if !self.extensions.items().any(|m| m.id == id) {
            self.extensions
                .install(
                    &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../extensions/examples/direct-demo.nexext"),
                )
                .unwrap();
        }
        let spec = self
            .extensions
            .items()
            .find(|m| m.id == id)
            .unwrap()
            .native
            .clone()
            .unwrap();
        assert_eq!(spec.dll_sha256, expected);
        let mut wrong = spec.clone();
        wrong.host_sha256 = "0".repeat(64);
        assert!(prepare(&self.extensions, id, &wrong).is_err());
        let bytes = prepare(&self.extensions, id, &spec).unwrap();
        let before = self.compact;
        self.start_direct(id.into(), bytes, w, cx).unwrap();
        assert_eq!(
            self.direct_cache
                .values()
                .filter(|v| matches!(v, Loaded::Direct(_)))
                .count(),
            1
        );
        assert_ne!(before, self.compact);
        cx.notify();
        println!("GPUI_DIRECT_ACTIVATED");
    }
}

fn prepare(
    registry: &nexssh_extensions::Registry,
    id: &str,
    spec: &nexssh_extensions::DirectSpec,
) -> Result<Vec<u8>> {
    ensure!(
        cfg!(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc"
        )),
        "Direct API 1 requires Windows x64 MSVC"
    );
    if spec.stable() {
        return registry.direct_image(id);
    }
    let mut hash = Sha256::new();
    std::io::copy(
        &mut std::fs::File::open(std::env::current_exe()?)?,
        &mut hash,
    )?;
    ensure!(
        format!("{:x}", hash.finalize()) == spec.host_sha256,
        "Direct package requires another NexSSH build"
    );
    registry.direct_image(id)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn load_approved(bytes: &[u8], data: &std::path::Path, stable: bool) -> Result<Loaded> {
    use libloading::os::windows::Library;
    use std::{io::Write, os::windows::fs::OpenOptionsExt};
    // Keep an open read handle denying replacement while the loader maps the approved bytes.
    let directory = data.join("extensions/direct-cache");
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::Builder::new()
        .prefix("direct-")
        .suffix(".dll")
        .tempfile_in(directory)?;
    file.write_all(bytes)?;
    let path = file.into_temp_path();
    let mut lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut lock, &mut hash)?;
    ensure!(
        hash.finalize() == Sha256::digest(bytes),
        "Staged DLL changed"
    );
    // SAFETY: the user has approved native code, including DllMain. Restrict its
    // dependency search to System32. The ABI marker catches accidental mismatches,
    // not malicious code. GPUI closures can outlive deactivation, so pin the library.
    unsafe {
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
        let library = Library::load_with_flags(&path, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .context("Load Direct DLL")?;
        let hooks = if stable {
            Loaded::Stable(*library.get::<StableEntry>(b"nexssh_stable_v1\0")?,
                library.get::<nexssh_extensions::paint::PaintEntry>(b"nexssh_paint_v1\0").ok().map(|symbol|*symbol))
        } else {
            let stamp = library.get::<*const [u8; 16]>(b"NEXSSH_V1_BUILD\0")?;
            ensure!(**stamp == STAMP, "Incompatible Direct SDK build");
            Loaded::Direct(**library.get::<*const Hooks>(b"NEXSSH_V1_HOOKS\0")?)
        };
        std::mem::forget(library);
        Ok(hooks)
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
fn load_approved(_: &[u8], _: &std::path::Path, _: bool) -> Result<Loaded> {
    anyhow::bail!("Direct API 1 requires Windows x64 MSVC")
}

/// Windows may keep DLL files locked until process exit.
pub(crate) fn clean_cache(data: &std::path::Path) {
    let directory = data.join("extensions/direct-cache");
    if !directory
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_dir())
    {
        return;
    }
    if let Ok(files) = std::fs::read_dir(directory) {
        for entry in files.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("direct-")
                && name.ends_with(".dll")
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
