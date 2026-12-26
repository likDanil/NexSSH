//! Windows Explorer -> real GPUI drop target, without moving the system cursor.
use crate::{Assets, Client, Core, Root};
use gpui::{AppContext, Application, Bounds, WindowBounds, WindowOptions, px, size};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL},
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::IDataObject,
            Ole::DROPEFFECT_COPY,
            SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
            WindowsAndMessaging::WM_APP,
        },
    },
    core::HSTRING,
};

pub(crate) const DROP: u32 = WM_APP + 0x53;
pub(crate) fn drop_fixture(hwnd: HWND) -> windows::core::Result<()> {
    let source = std::env::var_os("NEXSSH_DRAG_FROM").unwrap();
    let target = super::incoming::TARGET
        .with_borrow(Clone::clone)
        .expect("registered target");
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(source.as_os_str()), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        let mut pt = POINT { x: 1050, y: 420 };
        ClientToScreen(hwnd, &mut pt).ok()?;
        let p = POINTL { x: pt.x, y: pt.y };
        let mut effect = DROPEFFECT_COPY;
        target.DragEnter(&data, MK_LBUTTON, p, &mut effect)?;
        target.DragOver(MK_LBUTTON, p, &mut effect)?;
        target.Drop(&data, MODIFIERKEYS_FLAGS(0), p, &mut effect)?;
    }
    Ok(())
}

#[test]
#[ignore = "run via gpui/tests/transfer_ui.py with a disposable SFTP profile"]
fn explorer_roundtrip() {
    let dir = std::path::PathBuf::from(std::env::var_os("NEXSSH_DATA_DIR").unwrap());
    let port = std::env::var("NEXSSH_S3_TEST_PORT")
        .ok()
        .map(|s| s.parse::<u16>().unwrap());
    let core = std::sync::Arc::new(if port.is_some() {
        Core::with_secrets(dir, nexssh_core::secrets::Secrets::in_memory()).unwrap()
    } else {
        Core::open(dir).unwrap()
    });
    Application::new().with_assets(Assets).run(move |cx| {
        gpui_component::init(cx);
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |w, cx| {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let view =
                    cx.new(|cx| Client::new(core, false, runtime, Default::default(), w, cx));
                view.update(cx, |v, cx| {
                    if let Some(port) = port {
                        use crate::buckets::*;
                        let p = Profile {
                            name: "Test S3".into(),
                            bucket: "test-bucket".into(),
                            endpoint: format!("http://127.0.0.1:{port}"),
                            http: true,
                            region: "us-east-1".into(),
                            ..Default::default()
                        };
                        let keys = Keys(
                            String::from("fixture-id").into(),
                            String::from("fixture-secret").into(),
                            String::new().into(),
                        );
                        let profile = change(&v.core, None, Some(p), Some(&keys))
                            .unwrap()
                            .remove(0);
                        v.open_bucket(profile, false, w, cx)
                    } else {
                        let server = v.core.store.get("fixture").unwrap();
                        assert_eq!(server.host, "127.0.0.1");
                        v.connect(Some(server), None, w, cx)
                    }
                });

                cx.new(|cx| Root::new(view, w, cx))
            },
        )
        .unwrap();
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}
