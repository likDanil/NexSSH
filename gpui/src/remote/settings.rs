use super::http::Listener;
use crate::Client;
use gpui::{prelude::*, *};
use qrcodegen::{QrCode, QrCodeEcc};
use std::{sync::Arc, time::Instant};

impl Client {
    fn toggle_remote(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.remote_panel;
        panel.error.clear();
        if panel.task.is_some() {
            panel.stop();
        } else {
            let _guard = self.runtime.enter();
            match Listener::bind(&self.core.data_dir) {
                Err(error) => panel.error = format!("NexSSH Remote · {error}"),
                Ok(listener) => {
                    panel.origin = listener.origin.clone();
                    if panel.origin.starts_with("https://") {
                        panel.qr = QrCode::encode_text(&panel.origin, QrCodeEcc::Medium).ok().map(Arc::new);
                    }
                    panel.task = Some(self.runtime.spawn(listener.run(self.tx.clone(), panel.generation)));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn remote_settings(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.remote_panel;
        let on = panel.task.is_some();
        let label = if on { self.tr("Остановить", "Stop") } else { self.tr("Запустить", "Start") };
        let hint = self.tr("Работает до выхода из NexSSH. Запуск вручную.", "Stops when you quit NexSSH. Manual start.");
        let mut body = div().flex().flex_col().gap(px(10.)).child(self.setting("NexSSH Remote", hint,
            self.btn("remote-toggle", "", label, cx, |v, _, cx| v.toggle_remote(cx))
                .bg(self.c(if on { "elevated" } else { "active" }))));
        if !panel.error.is_empty() {
            body = body.child(div().text_color(self.c("red")).child(panel.error.clone()));
        }
        if panel.qr.is_none() {
            body = body.child(div().text_size(px(13.)).text_color(self.c("text-2"))
                .child(self.tr("По умолчанию доступ только с этого ПК. Для телефона настройте HTTPS в папке данных и перезапустите Remote.",
                    "Local PC only by default. For a phone, configure HTTPS in the data folder and restart Remote.")))
                .child(crate::layout::row().gap(px(8.))
                    .child(self.btn("remote-folder", "folder", self.tr("Папка данных", "Data folder"), cx,
                        |v, _, _| { let _ = open::that_detached(&v.core.data_dir); }).bg(self.c("elevated")))
                    .child(self.btn("remote-guide", "external", self.tr("Настройка HTTPS", "HTTPS setup"), cx,
                        |_, _, _| { let _ = open::that_detached("https://github.com/likDanil/NexSSH/blob/feature/nexssh-remote/gpui/docs/remote.md"); })));
        }
        if !on { return body; }
        body = body.child(self.setting(&panel.origin, self.tr("Адрес панели", "Panel address"),
            self.btn("remote-open", "external", self.tr("Открыть", "Open"), cx,
            |v, _, _| { let _ = open::that_detached(&v.remote_panel.origin); }).bg(self.c("elevated"))));
        if let Some(device) = panel.device.as_ref().filter(|d| !d.expired(Instant::now())) {
            let code = device.code.clone();
            let pending = device.access.is_none();
            let decline = if pending { self.tr("Отклонить", "Deny") } else { self.tr("Отключить", "Revoke") };
            let title = if pending { format!("{} · {}", device.peer, code) } else { device.peer.clone() };
            let message = if pending {
                self.tr("Сверьте код в браузере. По умолчанию доступен только обзор.", "Match the browser code. Overview only by default.")
            } else {
                self.tr("Подключено. Выход после 15 минут без запросов или через 8 часов.", "Connected. Signs out after 15 idle minutes or 8 hours.")
            };
            let key = code.clone();
            body = body.child(self.setting(&title, message,
                self.btn("remote-deny", "", decline, cx, move |v, _, cx| {
                    v.remote_panel.decide(&key, false);
                    cx.notify();
                }).bg(self.c("elevated"))));
            let access = device.access.unwrap_or(panel.grant);
            for (index, (enabled, label, hint)) in [
                (access.terminal, self.tr("Терминал", "Terminal"), self.tr("Чтение и ввод во всех открытых SSH-вкладках", "Read and write all open SSH terminals")),
                (access.files, self.tr("Файлы", "Files"), self.tr("SFTP и S3, скачивание и создание файлов", "SFTP and S3 downloads and file creation")),
                (access.approvals, self.tr("Запросы ИИ", "AI requests"), self.tr("Подтверждение отдельных операций агентов", "Approve individual agent actions")),
            ].into_iter().enumerate() {
                let label_state = if enabled { self.tr("Вкл", "On") } else { self.tr("Выкл", "Off") };
                body = body.child(self.setting(label, hint, self.btn(format!("scope-{index}"), "", label_state,
                    cx, move |v, _, cx| {
                        if !pending { return; }
                        let grant = &mut v.remote_panel.grant;
                        match index {
                            0 => grant.terminal = !enabled,
                            1 => grant.files = !enabled,
                            _ => grant.approvals = !enabled,
                        }
                        cx.notify();
                    }).bg(self.c(if enabled { "active" } else { "elevated" }))));
            }
            if pending {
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
                }).size_full()));
        } else {
            body = body.child(self.tr("Откройте панель и нажмите «Подключить устройство».", "Open the panel and select Pair device."));
        }
        body
    }
}
