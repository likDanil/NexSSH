use super::http::{Listener, vpn_networks};
use gpui_component::{Sizable, input::Input};
use crate::{Client, layout::{icon, row}};
use gpui::{prelude::*, *};
use qrcodegen::{QrCode, QrCodeEcc};
use std::{sync::Arc, time::Instant};

impl Client {
    fn invalid_networks(&mut self) {
        self.remote_panel.error = self.tr(
            "Укажите частный IPv4 или адрес сети с маской, например 10.7.0.2 или 10.7.0.0/24.",
            "Enter a private IPv4 address or network, e.g. 10.7.0.2 or 10.7.0.0/24.",
        ).to_owned();
    }

    fn save_vpn(&mut self, enabled: bool, cx: &App) -> bool {
        if self.remote_panel.task.is_some() { return false; }
        let value = self.remote_networks.read(cx).value();
        if enabled {
            if vpn_networks(&value).is_none() {
                self.invalid_networks();
                return false;
            }
            self.options.value["remoteVpnNetworks"] = value.trim().into();
        }
        self.options.value["remoteVpnEnabled"] = enabled.into();
        self.remote_panel.error.clear();
        self.save();
        true
    }

    pub(crate) fn start_remote(&mut self) {
        if self.remote_panel.task.is_some() { return; }
        let vpn = if self.options.boolean("remoteVpnEnabled") {
            let Some(networks) = vpn_networks(self.options.text("remoteVpnNetworks")) else {
                self.invalid_networks();
                return;
            };
            networks
        } else { Vec::new() };
        let panel = &mut self.remote_panel;
        panel.error.clear();
        let _guard = self.runtime.enter();
        match Listener::bind(vpn) {
            Err(error) => panel.error = if self.english {
                format!("Check your Wi-Fi or Ethernet connection and port 7423. {error}")
            } else {
                format!("Проверьте подключение к Wi-Fi или Ethernet и доступность порта 7423. {error}")
            },
            Ok(listener) => {
                panel.origin = listener.origin.clone();
                panel.qr = QrCode::encode_text(&panel.origin, QrCodeEcc::Medium).ok().map(Arc::new);
                panel.task = Some(self.runtime.spawn(listener.run(self.tx.clone(), panel.generation)));
            }
        }
    }

    fn toggle_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_panel.task.is_some() {
            self.remote_panel.stop();
        } else if !self.options.boolean("remoteVpnEnabled") || self.save_vpn(true, cx) {
            self.start_remote();
        }
        cx.notify();
    }

    fn remote_options(&self, body: Div, cx: &mut Context<Self>) -> Div {
        let auto = self.options.boolean("remoteAutoStart");
        let vpn = self.options.boolean("remoteVpnEnabled");
        let mut body = body.child(self.setting(
            self.tr("Запускать Remote вместе с NexSSH", "Start Remote with NexSSH"),
            self.tr("При каждом запуске, в том числе в трее. Используйте только в доверенной сети.",
                "Includes launches to the tray. Use only on trusted networks."),
            self.switch("remote-auto", auto, cx, move |v| {
                v.options.value["remoteAutoStart"] = (!auto).into();
                v.save();
            })));
        let title = self.tr("Доступ через VPN", "VPN access");
        if self.remote_panel.task.is_some() {
            let status = if vpn { self.options.text("remoteVpnNetworks") }
                else { self.tr("Выключен", "Off") };
            return body.child(self.setting(title,
                self.tr("Чтобы изменить доступ, остановите Remote.", "Stop Remote to change access."),
                div().max_w(px(210.)).truncate().child(status.to_owned())));
        }
        body = body.child(self.setting(title,
            self.tr("Введите IP телефона в WireGuard или подсети через запятую. Доступ проверяется по IP.",
                "Enter the phone’s WireGuard IP or comma-separated networks. Access is checked by source IP."),
            self.btn("remote-vpn", "", if vpn { self.tr("Отключить", "Disable") }
                else { self.tr("Разрешить", "Allow") }, cx, move |v, _, cx| {
                    v.save_vpn(!vpn, cx);
                }).bg(self.c(if vpn { "active" } else { "elevated" }))));
        body.child(row().w_full().gap(px(8.))
            .child(div().w(px(440.)).min_w_0().child(Input::new(&self.remote_networks).small().w_full()))
            .when(vpn, |r| r.child(self.btn("remote-save-vpn", "", self.tr("Сохранить", "Save"),
                cx, |v, _, cx| { v.save_vpn(true, cx); }).bg(self.c("elevated")))))
    }

    pub(crate) fn remote_settings(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.remote_panel;
        let on = panel.task.is_some();
        let label = if on { self.tr("Остановить", "Stop") } else { self.tr("Запустить", "Start") };
        let hint = self.tr("Локальная сеть · HTTP без шифрования", "Local network · Unencrypted HTTP");
        let mut body = div().w_full().flex().flex_col().gap(px(10.)).child(self.setting("NexSSH Remote", hint,
            self.btn("remote-toggle", "", label, cx, |v, _, cx| v.toggle_remote(cx))
                .bg(self.c(if on { "elevated" } else { "active" }))));
        if !panel.error.is_empty() {
            body = body.child(div().text_color(self.c("red")).child(panel.error.clone()));
        }
        if !on {
            body = body.child(div().text_size(px(13.)).text_color(self.c("text-2"))
                .child(self.tr(
                    "Подключитесь к домашней сети или VPN. Нажмите «Запустить» и отсканируйте QR-код. HTTP-трафик можно перехватить.",
                    "Connect to your home network or VPN. Click Start and scan the QR code. HTTP traffic can be intercepted.")));
            let body = self.remote_options(body, cx);
            return self.trusted_devices(body, cx);
        }
        body = body.child(self.setting(&panel.origin, self.tr("Адрес в домашней сети", "Home network address"),
            self.btn("remote-open", "external", self.tr("Открыть", "Open"), cx,
            |v, _, _| { let _ = open::that_detached(&v.remote_panel.origin); }).bg(self.c("elevated"))));
        if let Some(device) = panel.device.as_ref().filter(|d| !d.expired(Instant::now())) {
            let code = device.code.clone();
            let pending = device.access.is_none();
            let decline = if pending { self.tr("Отклонить", "Deny") } else { self.tr("Отключить", "Disconnect") };
            let title = if pending { format!("{code}  ·  {}  ·  {}", device.name, device.peer) } else { format!("{}  ·  {}", device.name, device.peer) };
            let message = if pending {
                self.tr("Сверьте код в браузере. По умолчанию доступен только обзор.", "Match the browser code. Overview only by default.")
            } else if device.saved_id.is_some() {
                self.tr("Автовход включён. Отключение завершит только текущий сеанс.", "Automatic sign-in enabled. Disconnect ends this session only.")
            } else {
                self.tr("Разовый сеанс. При следующем входе потребуется подтверждение.", "One-time session. The next sign-in requires approval.")
            };
            let key = code.clone();
            body = body.child(self.setting(&title, message,
                self.btn("remote-deny", "", decline, cx, move |v, _, cx| {
                    v.remote_panel.decide(&key, false);
                    cx.notify();
                }).bg(self.c("elevated"))));
            if let Some(access) = device.access {
                if device.saved_id.is_none() {
                    body = body.child(div().text_size(px(13.)).text_color(self.c("text-2"))
                        .child(self.remote_scopes(access)));
                }
                let body = self.trusted_devices(body, cx);
                return self.remote_options(body, cx);
            }
            let access = panel.grant;
            for (index, (enabled, label, hint)) in [
                (access.terminal, self.tr("Терминал", "Terminal"), self.tr("Чтение и ввод во всех открытых SSH-вкладках", "Read and write all open SSH terminals")),
                (access.files, self.tr("Файлы", "Files"), self.tr("SFTP и S3, скачивание и создание файлов", "SFTP and S3 downloads and file creation")),
                (access.approvals, self.tr("Запросы ИИ", "AI requests"), self.tr("Подтверждение отдельных операций агентов", "Approve individual agent actions")),
                (panel.remember, self.tr("Запомнить устройство", "Remember device"),
                    self.tr("Автовход с этими правами на год. Только для личного браузера.", "Sign in automatically for a year. Use a personal browser only.")),
            ].into_iter().enumerate() {
                let label_state = if enabled { self.tr("Вкл", "On") } else { self.tr("Выкл", "Off") };
                body = body.child(self.setting(label, hint, self.btn(format!("scope-{index}"), "", label_state,
                    cx, move |v, _, cx| {
                        if v.remote_panel.device.as_ref().is_none_or(|d| d.access.is_some()) { return; }
                        let grant = &mut v.remote_panel.grant;
                        match index {
                            0 => grant.terminal = !enabled,
                            1 => grant.files = !enabled,
                            2 => grant.approvals = !enabled,
                            _ => v.remote_panel.remember = !enabled,
                        }
                        cx.notify();
                    }).bg(self.c(if enabled { "active" } else { "elevated" }))));
            }
            let mut controls = row().w_full().gap(px(10.)).flex_shrink_0();
            for (id, label, enabled) in [
                ("scope-connect", self.tr("Запуск SSH и S3", "Open SSH and S3"), access.connect),
                ("scope-tunnels", self.tr("Управление туннелями", "Manage tunnels"), access.tunnels),
            ] {
                controls = controls.child(row().flex_1().min_w_0().gap(px(6.))
                    .child(div().flex_1().min_w_0().child(label))
                    .child(self.switch(id, enabled, cx, move |v| {
                        if v.remote_panel.device.as_ref().is_none_or(|d| d.access.is_some()) { return; }
                        if id == "scope-connect" { v.remote_panel.grant.connect = !enabled; }
                        else { v.remote_panel.grant.tunnels = !enabled; }
                    })));
            }
            body = body.child(controls);
            {
                body = body.child(self.btn("remote-confirm", "", self.tr("Разрешить подключение", "Allow connection"),
                    cx, move |v, _, cx| {
                        v.remote_panel.decide(&code, true);
                        cx.notify();
                    }).bg(self.c("primary")).text_color(self.c("primary-text")).h(px(38.)).justify_center());
            }
        } else if let Some(qr) = panel.qr.clone() {
            let step = (190 / (qr.size() + 8)).max(1) as f32;
            let width = step * (qr.size() + 8) as f32;
            body = body.child(div().bg(rgb(0xffffff)).size(px(width)).child(canvas(
                |_, _, _| {},
                move |bounds, _, w, _| {
                    for y in 0..qr.size() {
                        for x in 0..qr.size() {
                            if qr.get_module(x, y) {
                                let pos = point(bounds.left() + px((x + 4) as f32 * step),
                                                bounds.top() + px((y + 4) as f32 * step));
                                w.paint_quad(fill(Bounds::new(pos, size(px(step), px(step))), rgb(0)));
                            }
                        }
                    }
                }).size_full()))
                .child(self.tr("Откройте адрес на телефоне или отсканируйте код", "Open the address on your phone or scan the code"));
        } else {
            body = body.child(self.tr("Откройте панель и нажмите «Подключить устройство».", "Open the panel and select Pair device."));
        }
        if panel.device.is_some() {
            let body = self.trusted_devices(body, cx);
            self.remote_options(body, cx)
        } else {
            let body = self.remote_options(body, cx);
            self.trusted_devices(body, cx)
        }
    }

    fn remote_scopes(&self, access: super::Access) -> String {
        let mut labels = vec![self.tr("Обзор", "Overview")];
        if access.terminal { labels.push(self.tr("Терминал", "Terminal")); }
        if access.files { labels.push(self.tr("Файлы", "Files")); }
        if access.approvals { labels.push(self.tr("Запросы ИИ", "AI requests")); }
        if access.connect { labels.push(self.tr("Запуск SSH и S3", "Open SSH and S3")); }
        if access.tunnels { labels.push(self.tr("Туннели", "Tunnels")); }
        labels.join("  ·  ")
    }

    fn trusted_devices(&self, mut body: Div, cx: &mut Context<Self>) -> Div {
        let panel = &self.remote_panel;
        let now = chrono::Utc::now().timestamp();
        let current = panel.device.as_ref().filter(|d| !d.expired(Instant::now()))
            .and_then(|d| d.saved_id.as_ref());
        let mut devices: Vec<_> = panel.saved.iter().filter(|d| d.expires > now).collect();
        devices.sort_by_key(|d| std::cmp::Reverse((Some(&d.digest) == current, d.last_login)));
        body = body.child(row().mt(px(12.)).gap(px(9.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(self.tr("Доверенные устройства", "Trusted devices")))
            .child(div().text_size(px(12.)).text_color(self.c("text-2")).bg(self.c("elevated"))
                .rounded(px(6.)).px(px(7.)).child(devices.len().to_string())));
        if panel.store_failed {
            return body.child(div().text_color(self.c("red")).child(self.tr(
                "Не удалось прочитать список. Автовход отключён.", "Cannot read saved devices. Automatic sign-in is disabled.")));
        }
        if devices.is_empty() {
            return body.child(div().text_size(px(13.)).text_color(self.c("text-2")).child(self.tr(
                "При подключении включите «Запомнить устройство» для входа без кода.",
                "Enable Remember device when pairing to sign in without a code.")));
        }
        for (index, d) in devices.into_iter().enumerate() {
            let active = Some(&d.digest) == current;
            let status = if active { self.tr("Сеанс активен", "Active session") }
                else { self.tr("Сохранено", "Saved") };
            let color = self.c(if active { "green" } else { "text-2" });
            let time = chrono::DateTime::from_timestamp(d.last_login, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y  %H:%M").to_string())
                .unwrap_or_default();
            let id = d.digest.clone();
            let details = div().flex().flex_col().flex_1().min_w_0().gap(px(5.))
                .child(row().gap(px(10.))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(d.name.clone()))
                    .child(row().gap(px(5.)).flex_shrink_0().text_size(px(12.)).text_color(color)
                        .child(div().size(px(6.)).rounded_full().bg(color)).child(status)))
                .child(div().truncate().text_size(px(12.)).text_color(self.c("text-2"))
                    .child(format!("{}   ·   {} {time}", d.peer, self.tr("Вход", "Login"))))
                .child(div().truncate().text_size(px(12.)).child(self.remote_scopes(d.access)));
            body = body.child(row().gap(px(14.)).p(px(14.)).rounded(px(12.))
                .border_1().border_color(self.c("border")).bg(self.c("surface"))
                .child(row().justify_center().flex_shrink_0().size(px(36.)).rounded(px(10.)).bg(self.c("elevated"))
                    .child(icon("globe").size(px(18.)).text_color(color)))
                .child(details)
                .child(self.btn(format!("forget-device-{index}"), "", self.tr("Забыть", "Forget"), cx,
                    move |v, _, cx| {
                        v.remote_panel.forget(&id);
                        cx.notify();
                    }).text_color(self.c("red")).bg(self.c("elevated"))));
        }
        body.child(div().text_size(px(12.)).text_color(self.c("text-2")).child(self.tr(
            "«Забыть» завершит сеанс и отключит автовход для этого браузера.",
            "Forget ends the session and removes automatic sign-in for this browser.")))
    }
}
