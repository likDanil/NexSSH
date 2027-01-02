use super::*;
use secure_tunnel::Action;
use serde_json::json;
use zeroize::Zeroizing;

fn mode(value: &str) -> AgentAccess {
    match value {
        "ask" => AgentAccess::Ask,
        "allow" => AgentAccess::Allow,
        _ => AgentAccess::Off,
    }
}
fn key(value: AgentAccess) -> &'static str {
    match value {
        AgentAccess::Ask => "ask",
        AgentAccess::Allow => "allow",
        AgentAccess::Off => "off",
    }
}
impl Client {
    pub(crate) fn update_tunnel(
        &mut self,
        state: secure_tunnel::Status,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = state.id != self.integration.state.id;
        if (changed || state.phase == "tunnel.working")
            && self
                .modal
                .as_ref()
                .is_some_and(|m| matches!(m.kind, Kind::Settings))
        {
            self.hide_secret(w, cx);
        }
        self.integration.state = state;
        if let Some(m) = self
            .modal
            .as_mut()
            .filter(|m| matches!(m.kind, Kind::Settings))
        {
            if changed {
                m.fields[13].1.update(cx, |field, cx| {
                    field.set_value(self.integration.state.id.clone(), w, cx)
                });
                m.fields[14]
                    .1
                    .update(cx, |field, cx| field.set_value("", w, cx));
            }
            cx.notify()
        }
    }

    pub(crate) fn agent_token(&mut self, renew: bool, w: &mut Window, cx: &mut Context<Self>) {
        let controller = self.integration.controller.clone();
        let core = self.core.clone();
        let guard = self
            .modal
            .as_ref()
            .and_then(|m| m.fields.first())
            .map(|f| f.1.clone());
        let job = self.runtime.spawn_blocking(move || {
            Zeroizing::new(if renew {
                controller.renew_token_blocking(&core.secrets)
            } else {
                controller.token_blocking(&core.secrets)
            })
        });
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(value) = job.await {
                let _ = view.update_in(cx, |v, _, cx| {
                    if renew {
                        v.notice =
                            i18n::tr("agents.newTokenDone", if v.english { "en" } else { "ru" })
                    } else if let Some(m) = v.modal.as_mut().filter(|m| {
                        m.page == 5
                            && m.agent_section == 0
                            && m.agent_client == 3
                            && v.options.boolean("agentsEnabled")
                            && m.fields.first().map(|f| &f.1) == guard.as_ref()
                    }) {
                        m.agent_token = Some(value)
                    }
                    cx.notify()
                });
            }
        })
        .detach()
    }
    fn share_server(&mut self, id: &str, value: &str) {
        if !self.options.boolean("agentsEnabled") {
            return;
        }
        let Some(mut server) = self.core.store.get(id) else {
            return;
        };
        server.agents = mode(value);
        match self.core.store.save_server(server) {
            Ok(_) => {
                self.integration.controller.forget_server(id);
                self.core.sessions.revoke_server_sudo(Some(id));
                self.servers = self.core.store.snapshot();
            }
            Err(e) => self.modal.as_mut().unwrap().error = e.to_string(),
        }
    }
    pub(crate) fn local_mode(&mut self, value: &str) {
        if !self.options.boolean("agentsEnabled") {
            return;
        }
        let mode = mode(value);
        self.patch("localAgentAccess", key(mode));
        let access = &self.integration.controller.local;
        let live = |t: &&Tab| {
            t.local_shell.is_some()
                && matches!(
                    t.status,
                    SessionStatus::Connected | SessionStatus::Connecting
                )
        };
        if mode == AgentAccess::Allow
            && let Some(tab) = self
                .current()
                .filter(live)
                .or_else(|| self.tabs.iter().rev().find(live))
        {
            let _ = access.claim(access.scope().revision, tab.id);
        }
    }
    fn agent_snippet(&self, client: usize, token: Option<&str>) -> String {
        let exe = &self.integration.status.exe;
        let quoted = serde_json::to_string(exe).unwrap();
        match client{
            0=>format!("claude mcp add --scope user nexssh\n  {quoted} mcp"),
            1=>format!("[mcp_servers.nexssh]\ncommand = {quoted}\nargs = [\"mcp\"]"),
            2=>serde_json::to_string_pretty(&json!({"mcpServers":{"nexssh":{"command":exe,"args":["mcp"]}}})).unwrap(),
            _=>serde_json::to_string_pretty(&json!({"mcpServers":{"nexssh":{"type":"http","url":self.integration.status.url,"headers":{"Authorization":format!("Bearer {}",token.unwrap_or("<token>"))}}}})).unwrap()
        }
    }
    pub(super) fn agent_settings(&self, m: &Modal, cx: &mut Context<Self>) -> Div {
        let lang = if self.english { "en" } else { "ru" };
        let tr = |k: &str| i18n::tr(k, lang);
        let note = |s: String| {
            div()
                .text_color(self.c("text-2"))
                .line_height(px(16.))
                .text_size(px(12.))
                .child(s)
        };
        let enabled = self.options.boolean("agentsEnabled");
        let status = &self.integration.status;
        let state = &self.integration.state;
        let active = !state.phase.is_empty() && state.phase != "tunnel.working";
        let busy = state.phase == "tunnel.working";
        let access = self.integration.controller.local.scope().mode;
        let choices = || {
            [
                ("off", "editor.agentsOff"),
                ("ask", "editor.agentsAsk"),
                ("allow", "editor.agentsAllow"),
            ]
            .into_iter()
            .map(|(k, label)| (k.into(), tr(label)))
            .collect()
        };

        let narrow = self.viewport_width < 910.;
        let heading = |label: &str| {
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(14.))
                .child(label.to_owned())
        };
        let badge = |label: &str, color: Rgba| {
            row()
                .gap(px(6.))
                .flex_shrink_0()
                .bg(Hsla::from(color).opacity(0.10))
                .text_color(color)
                .rounded(px(7.))
                .px(px(9.))
                .py(px(4.))
                .text_size(px(12.))
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(label.to_owned())
        };
        let (tunnel_label, tunnel_color) = if !state.error.is_empty() {
            (self.tr("Ошибка", "Error"), self.c("red"))
        } else if state.phase == "tunnel.ready" {
            (self.tr("Подключён", "Connected"), self.c("green"))
        } else if active || busy {
            (self.tr("Ожидание", "Pending"), self.c("amber"))
        } else {
            (self.tr("Отключён", "Offline"), self.c("text-2"))
        };
        let (label, color) = if !enabled {
            (self.tr("Выключен", "Off"), self.c("text-2"))
        } else if status.error.is_some() {
            (self.tr("Ошибка", "Error"), self.c("red"))
        } else if status.running {
            (self.tr("Запущен", "Running"), self.c("green"))
        } else {
            (self.tr("Запуск", "Starting"), self.c("amber"))
        };
        let detail = if !enabled {
            self.tr(
                "Включите сервер, чтобы подключить Claude Code, Codex или другой MCP-клиент.",
                "Enable the server to connect Claude Code, Codex or another MCP client.",
            )
            .to_owned()
        } else if let Some(error) = &status.error {
            error.clone()
        } else if status.running {
            status.url.clone()
        } else {
            tr("agents.starting")
        };
        let shared = self
            .servers
            .servers
            .iter()
            .filter(|s| !s.agents.is_off())
            .count();
        let top =
            self.settings_card()
                .child(
                    row()
                        .gap(px(12.))
                        .py(px(14.))
                        .child(
                            row()
                                .size(px(36.))
                                .rounded(px(10.))
                                .flex_shrink_0()
                                .justify_center()
                                .bg(Hsla::from(color).opacity(0.12))
                                .child(icon("sparkle").size(px(20.)).text_color(color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    row()
                                        .flex_wrap()
                                        .gap(px(10.))
                                        .child(heading(
                                            self.tr("Локальный MCP-сервер", "Local MCP server"),
                                        ))
                                        .child(badge(label, color)),
                                )
                                .child(note(detail).when(enabled && status.error.is_some(), |r| {
                                    r.text_color(color)
                                })),
                        )
                        .child(self.switch("agentsEnabled", enabled, cx, move |v| {
                            v.modal.as_mut().unwrap().agent_token = None;
                            v.patch("agentsEnabled", if enabled { "false" } else { "true" })
                        })),
                )
                .child(
                    row()
                        .border_t_1()
                        .border_color(self.c("border"))
                        .py(px(9.))
                        .gap(px(6.))
                        .justify_between()
                        .flex_wrap()
                        .child(
                            self.btn(
                                "agent-permissions",
                                "server",
                                &format!(
                                    "{}  {shared} / {}",
                                    self.tr("Доступ к серверам", "Servers shared"),
                                    self.servers.servers.len()
                                ),
                                cx,
                                |v, w, cx| v.agent_section(2, w, cx),
                            )
                            .child(icon("chevronRight").size(px(12.))),
                        )
                        .child(
                            self.btn(
                                "agent-notifications",
                                "bell",
                                self.tr("Запросы подтверждения", "Approval requests"),
                                cx,
                                |v, w, cx| v.activity_settings("", w, cx),
                            )
                            .bg(self.c("elevated")),
                        ),
                );
        let mut tabs = row()
            .w_full()
            .bg(self.c("hover"))
            .rounded(px(9.))
            .p(px(3.))
            .gap(px(2.));
        for (i, (symbol, name)) in [
            ("terminal", "MCP"),
            ("link", "OpenAI"),
            ("shield", self.tr("Доступ", "Access")),
            ("settings", self.tr("Инструменты", "Tools")),
            ("activity", self.tr("Журнал", "Activity")),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = i == m.agent_section;
            tabs = tabs.child(
                self.btn(
                    format!("agent-section-{i}"),
                    if narrow { "" } else { symbol },
                    name,
                    cx,
                    move |v, w, cx| v.agent_section(i, w, cx),
                )
                .h(px(32.))
                .gap(px(6.))
                .px(px(4.))
                .min_w_0()
                .flex_grow()
                .flex_shrink()
                .justify_center()
                .text_color(self.c(if selected { "text" } else { "text-2" }))
                .when(selected, |r| {
                    r.bg(self.c("elevated")).font_weight(FontWeight::SEMIBOLD)
                })
                .when(i == 1 && (active || busy || !state.error.is_empty()), |r| {
                    r.child(div().rounded_full().size(px(6.)).bg(tunnel_color))
                }),
            );
        }
        let mut body = div()
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(16.))
            .child(top)
            .child(tabs);
        if m.agent_section == 0 {
            if !enabled {
                return body.child(
                    self.settings_card()
                        .py(px(16.))
                        .gap(px(8.))
                        .child(heading(&tr("agents.connect")))
                        .child(note(tr("agents.enableHint")))
                        .child(row().gap(px(6.)).flex_wrap().children(
                            ["Claude Code", "Codex", "JSON", "HTTP"].map(|name| {
                                div()
                                    .text_size(px(12.))
                                    .rounded(px(6.))
                                    .px(px(9.))
                                    .py(px(4.))
                                    .bg(self.c("elevated"))
                                    .child(name)
                            }),
                        )),
                );
            }
            let mut setup = self.settings_card().py(px(14.)).gap(px(12.));
            let mut clients = row().p(px(2.)).rounded(px(7.)).bg(self.c("hover"));
            for (i, label) in ["Claude Code", "Codex", "JSON", "HTTP"].iter().enumerate() {
                clients = clients.child(self.segment(
                    &format!("client-{i}"),
                    label,
                    m.agent_client == i,
                    cx,
                    move |v, _, _| {
                        let m = v.modal.as_mut().unwrap();
                        m.agent_client = i;
                        m.agent_token = None;
                    },
                ))
            }
            let client = m.agent_client;
            let snippet = self.agent_snippet(client, m.agent_token.as_ref().map(|t| t.as_str()));
            setup = setup
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(px(8.))
                        .when(narrow, |r| r.flex_col().items_start())
                        .child(heading(&tr("agents.connect")))
                        .child(clients),
                )
                .child(
                    row()
                        .gap_2()
                        .when(narrow, |r| r.flex_col().items_start())
                        .bg(self.c("input"))
                        .border_1()
                        .border_color(self.c("border"))
                        .p_3()
                        .rounded(px(7.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family("JetBrains Mono")
                                .text_size(px(11.5))
                                .child(snippet),
                        )
                        .child(self.btn(
                            "copy-agent",
                            "copy",
                            &tr("agents.copy"),
                            cx,
                            move |v, _, cx| {
                                // Copy a template even while the credential is visible.
                                let mut text = v.agent_snippet(client, None);
                                if client == 0 {
                                    text = text.replace("\n  ", " ")
                                }
                                cx.write_to_clipboard(ClipboardItem::new_string(text))
                            },
                        )),
                )
                .child(note(match client {
                    0 => self.tr("Выполните команду один раз в терминале. Мост сам прочитает токен из хранилища системы.",
                        "Run once in a terminal. The bridge reads the token from system storage.").to_owned(),
                    3 => self.tr("При копировании токен скрыт. Не передавайте его другим пользователям.",
                        "The copied template excludes the token. Keep it private.").to_owned(),
                    1 => tr("agents.hintCodex"),
                    _ => self.tr("Вставьте этот блок в настройки MCP вашего клиента. Токен не нужен.",
                        "Paste this block into your client’s MCP settings. No token is required.").to_owned(),
                }).w_full());
            if client == 3 {
                setup = setup.child(
                    row()
                        .gap_2()
                        .child(self.btn(
                            "token",
                            "",
                            &tr(if m.agent_token.is_none() {
                                "agents.showToken"
                            } else {
                                "agents.hideToken"
                            }),
                            cx,
                            |v, w, cx| {
                                if v.modal.as_mut().unwrap().agent_token.take().is_none() {
                                    v.agent_token(false, w, cx)
                                }
                            },
                        ))
                        .child(
                            self.btn("renew", "", &tr("agents.newToken"), cx, |v, w, cx| {
                                v.dialog(Kind::RenewToken, w, cx)
                            }),
                        ),
                );
                if !status.token_kept {
                    setup = setup.child(note(tr("agents.tokenNotKept")).text_color(self.c("amber")))
                }
            }

            let mut preferences = self.settings_card();
            let show = self.options.boolean("showAgentCommands");
            preferences = preferences.child(self.setting(
                &tr("agents.showCommands"),
                "",
                self.switch("agent-commands", show, cx, move |v| {
                    v.patch("showAgentCommands", if show { "false" } else { "true" })
                }),
            ));
            preferences = preferences.child(self.setting(
                &tr("agents.port"),
                &tr("agents.portHint"),
                div().w(px(90.)).child(Input::new(&m.fields[2].1).small()),
            ));

            return body.child(setup).child(preferences);
        }
        if m.agent_section == 1 {
            let mut source = tr(match state.source {
                1 => "tunnel.managed",
                2 => "tunnel.external",
                _ => "tunnel.missing",
            });
            if !state.version.is_empty() {
                source.push_str(" · ");
                source.push_str(&state.version)
            }
            let mut actions = row().flex_wrap().gap_2();
            if state.source != 2 {
                actions = actions.child(
                    self.btn(
                        "tunnel-install",
                        "",
                        &tr(if state.source == 0 {
                            "tunnel.install"
                        } else {
                            "tunnel.update"
                        }),
                        cx,
                        move |v, _, _| {
                            if !busy && !active {
                                v.integration.tunnel.send(Action::Install)
                            }
                        },
                    )
                    .bg(self.c("elevated"))
                    .border_1()
                    .border_color(self.c("control-border"))
                    .px(px(12.))
                    .when(busy || active, |b| b.opacity(0.5)),
                )
            }
            actions = actions.child(
                self.btn(
                    "tunnel-browse",
                    "",
                    &tr(if state.source == 2 {
                        "tunnel.changePath"
                    } else {
                        "tunnel.browse"
                    }),
                    cx,
                    move |v, _, _| {
                        if !busy && !active {
                            v.integration.tunnel.send(Action::Browse)
                        }
                    },
                )
                .bg(self.c("elevated"))
                .border_1()
                .border_color(self.c("control-border"))
                .px(px(12.))
                .when(busy || active, |b| b.opacity(0.5)),
            );
            if state.source != 0 {
                actions = actions.child(
                    self.btn(
                        "tunnel-remove",
                        "",
                        &tr(if state.source == 1 {
                            "tunnel.remove"
                        } else {
                            "tunnel.unlink"
                        }),
                        cx,
                        move |v, w, cx| {
                            if !busy {
                                v.dialog(Kind::RemoveTunnel, w, cx)
                            }
                        },
                    )
                    .bg(self.c("elevated"))
                    .border_1()
                    .border_color(self.c("control-border"))
                    .px(px(12.)),
                )
            }
            let mut tunnel = self
                .settings_card()
                .flex()
                .flex_col()
                .gap(px(12.))
                .pt(px(14.))
                .pb(px(18.))
                .child(
                    row()
                        .gap(px(10.))
                        .child(icon("link").text_color(self.c("primary")))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(heading("OpenAI Secure MCP Tunnel"))
                                .child(note(source)),
                        )
                        .child(badge(tunnel_label, tunnel_color)),
                )
                .when(state.source == 0, |d| d.child(note(self.tr(
                    "Туннель подключает ChatGPT к локальному MCP-серверу. Установите клиент или выберите его на диске.",
                    "Connect ChatGPT to the local MCP server. Install the tunnel client or select an existing copy."
                ).to_owned()).w_full()))
                .child(actions);
            if !state.version.is_empty() {
                let auto = self.options.boolean("tunnelAutoStart");
                tunnel = tunnel.child(self.setting(
                    &tr("tunnel.autoStart"),
                    "",
                    self.switch("tunnel-auto", auto, cx, move |v| {
                        v.patch("tunnelAutoStart", if auto { "false" } else { "true" })
                    }),
                ));
                let mut fields = row()
                    .when(narrow, |r| r.flex_col().items_start())
                    .w_full()
                    .gap(px(14.))
                    .flex_shrink_0();
                for (i, label) in ["Tunnel ID", "API Key"].into_iter().enumerate() {
                    fields = fields.child(
                        self.secret_field(m, 13 + i, label, active || busy, cx)
                            .when(narrow, |f| f.w_full())
                            .when(!narrow, |f| f.flex_1())
                            .min_w_0(),
                    );
                }
                let valid = active
                    || enabled
                        && !busy
                        && !m.fields[13].1.read(cx).value().is_empty()
                        && (!m.fields[14].1.read(cx).value().is_empty()
                            || m.fields[13].1.read(cx).value().as_str() == state.id);
                let mut buttons = row().flex_wrap().gap_2().child(
                    self.btn(
                        "tunnel-link",
                        "",
                        &tr(if active {
                            "tunnel.disconnect"
                        } else {
                            "tunnel.connect"
                        }),
                        cx,
                        move |v, w, cx| {
                            if !valid {
                                return;
                            }
                            if active {
                                v.integration.tunnel.send(Action::Stop);
                                return;
                            }
                            let m = v.modal.as_mut().unwrap();
                            let id = m.fields[13].1.read(cx).value().to_string();
                            let secret =
                                Zeroizing::new(m.fields[14].1.read(cx).value().to_string());
                            m.fields[14].1.update(cx, |f, cx| f.set_value("", w, cx));
                            v.integration.tunnel.send(Action::Link(id, secret));
                        },
                    )
                    .bg(self.c("elevated"))
                    .border_1()
                    .border_color(self.c("control-border"))
                    .px(px(12.))
                    .when(!valid, |b| b.opacity(0.5)),
                );
                if !state.id.is_empty() {
                    buttons = buttons.child(self.btn(
                        "forget-tunnel",
                        "",
                        &tr("tunnel.forget"),
                        cx,
                        |v, w, cx| v.dialog(Kind::ForgetTunnel, w, cx),
                    ))
                }
                buttons = buttons.child(self.btn(
                    "platform",
                    "",
                    &tr("tunnel.openPlatform"),
                    cx,
                    |_, _, cx| {
                        cx.open_url("https://platform.openai.com/settings/organization/tunnels")
                    },
                ));
                tunnel = tunnel.child(fields).child(buttons);
                if !enabled {
                    tunnel = tunnel.child(note(tr("tunnel.enableAgents")))
                }
                if active {
                    tunnel = tunnel.child(note(tr("tunnel.chatgpt")))
                }
            }
            if !state.error.is_empty() || !state.phase.is_empty() {
                tunnel = tunnel.child(
                    note(tr(if state.error.is_empty() {
                        state.phase
                    } else {
                        &state.error
                    }))
                    .text_color(self.c(if state.phase == "tunnel.ready" {
                        "green"
                    } else {
                        "amber"
                    })),
                )
            }

            return body.child(tunnel);
        }
        if m.agent_section == 2 {
            let mut permissions = self.settings_card();
            if cfg!(windows) {
                let local = if enabled {
                    self.dropdown(
                        "local-access",
                        key(access),
                        154.,
                        choices(),
                        cx,
                        |v, value, _, _| v.local_mode(value),
                    )
                    .into_any_element()
                } else {
                    row()
                        .w(px(154.))
                        .h(px(32.))
                        .rounded(px(7.))
                        .bg(self.c("input"))
                        .border_1()
                        .border_color(self.c("control-border"))
                        .px(px(10.))
                        .opacity(0.5)
                        .child(div().flex_1().child(tr(match access {
                            AgentAccess::Ask => "editor.agentsAsk",
                            AgentAccess::Allow => "editor.agentsAllow",
                            AgentAccess::Off => "editor.agentsOff",
                        })))
                        .child(icon("chevronDown"))
                        .into_any_element()
                };
                permissions = permissions.child(self.setting(
                    &tr("agents.localAccess"),
                    &tr(if access == AgentAccess::Allow {
                        "agents.localFullHint"
                    } else {
                        "agents.localHint"
                    }),
                    local,
                ));
            }

            if cfg!(windows) {
                body = body.child(permissions);
            }
            let mut servers = self
                .settings_card()
                .pb(px(6.))
                .child(
                    row()
                        .py(px(14.))
                        .gap(px(8.))
                        .child(icon("server"))
                        .child(heading(self.tr("SSH-серверы", "SSH servers"))),
                )
                .child(
                    note(if enabled {
                        self.tr("«Спрашивать» требует подтверждения команд и изменений. «Полный доступ» разрешает их без запроса.",
                            "Ask requires approval for commands and changes. Full access allows them without prompting.").to_owned()
                    } else {
                        self.tr(
                            "Включите MCP-сервер, чтобы изменить права.",
                            "Enable the MCP server to change permissions.",
                        )
                        .to_owned()
                    })
                    .w_full().pb(px(12.)),
                );
            if self.servers.servers.is_empty() {
                servers = servers.child(
                    note(
                        self.tr("Нет сохранённых серверов", "No saved servers")
                            .to_owned(),
                    )
                    .py_2(),
                );
            }
            for server in &self.servers.servers {
                let id = server.id.clone();
                let mode = server.agents;
                let control = if enabled {
                    self.dropdown(
                        &format!("share-{id}"),
                        key(mode),
                        164.,
                        choices(),
                        cx,
                        move |v, value, _, _| v.share_server(&id, value),
                    )
                    .into_any_element()
                } else {
                    note(tr(match mode {
                        AgentAccess::Off => "editor.agentsOff",
                        AgentAccess::Ask => "editor.agentsAsk",
                        AgentAccess::Allow => "editor.agentsAllow",
                    }))
                    .into_any_element()
                };
                servers = servers.child(
                    row()
                        .border_t_1()
                        .border_color(self.c("border-soft"))
                        .py(px(10.))
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(server.name.clone()),
                                )
                                .child(note(format!("{}:{}", server.host, server.port)).truncate()),
                        )
                        .child(control),
                );
            }
            return body.child(servers);
        }
        if m.agent_section == 3 {
            let tools = agents::catalog();
            let mut catalog = self.settings_card().child(
                row()
                    .gap(px(8.))
                    .py(px(14.))
                    .child(heading(self.tr("Инструменты MCP", "MCP tools")))
                    .child(note(tools.len().to_string())),
            );
            for (group, symbol, label) in [
                (0, "server", self.tr("SSH и SFTP", "SSH and SFTP")),
                (1, "globe", self.tr("Хранилища S3", "S3 storage")),
                (
                    2,
                    "terminal",
                    self.tr("Локальные команды и вывод", "Local commands and output"),
                ),
            ] {
                let mut first = true;
                for tool in &tools {
                    let name = tool["name"].as_str().unwrap_or_default();
                    let kind = if name.starts_with("s3_") {
                        1
                    } else if matches!(name, "run_local_command" | "read_command_output") {
                        2
                    } else {
                        0
                    };
                    if kind != group {
                        continue;
                    }
                    if first {
                        catalog = catalog.child(
                            row()
                                .gap(px(8.))
                                .py(px(9.))
                                .px(px(10.))
                                .bg(self.c("hover"))
                                .rounded(px(7.))
                                .child(icon(symbol))
                                .child(div().font_weight(FontWeight::MEDIUM).child(label)),
                        );
                        first = false;
                    }
                    let summary = tool["description"]
                        .as_str()
                        .unwrap_or_default()
                        .split(". ")
                        .next()
                        .unwrap_or_default();
                    let purpose = if self.english {
                        summary
                    } else {
                        tool_description_ru(name).unwrap_or(summary)
                    };
                    catalog = catalog.child(
                        row()
                            .w_full()
                            .gap(px(if narrow { 4. } else { 14. }))
                            .when(narrow, |r| r.flex_col().items_start())
                            .border_b_1()
                            .border_color(self.c("border-soft"))
                            .py(px(11.))
                            .px(px(8.))
                            .child(
                                div()
                                    .w(px(182.))
                                    .flex_shrink_0()
                                    .font_family("JetBrains Mono")
                                    .text_size(px(12.))
                                    .child(name.to_owned()),
                            )
                            .child(
                                note(purpose.to_owned())
                                    .min_w_0()
                                    .when(narrow, |r| r.w_full())
                                    .when(!narrow, |r| r.flex_1()),
                            ),
                    );
                }
            }
            return body.child(catalog);
        }
        let mut log = self.settings_card().child(
            row()
                .py(px(10.))
                .justify_between()
                .child(heading(self.tr("Журнал действий", "Agent activity")))
                .when(!status.activity.is_empty(), |r| {
                    r.child(
                        self.btn(
                            "agents-clear",
                            "trash",
                            &tr("agents.clear"),
                            cx,
                            |v, _, _| v.integration.controller.clear_activity(),
                        )
                        .text_color(self.c("red")),
                    )
                }),
        );
        if status.activity.is_empty() {
            log = log.child(
                note(
                    self.tr(
                        "Здесь появятся действия агентов.",
                        "Agent actions will appear here.",
                    )
                    .to_owned(),
                )
                .pb(px(16.)),
            );
        }
        for a in &status.activity {
            use agents::ActivityStatus::*;
            let (key, color) = match a.status {
                Done => ("agents.status.done", "green"),
                Failed => ("agents.status.failed", "red"),
                Denied => ("agents.status.denied", "red"),
                Waiting => ("agents.status.waiting", "amber"),
                Running => ("agents.status.running", "primary"),
            };
            let at = chrono::DateTime::from_timestamp_millis(a.at as i64)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%d.%m  %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            log = log.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .py(px(12.))
                    .border_t_1()
                    .border_color(self.c("border-soft"))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!("{} · {}", a.agent, a.server_name)),
                            )
                            .child(note(at))
                            .child(badge(&tr(key), self.c(color))),
                    )
                    .child(
                        note(format!("{}  ·  {}", a.tool, a.detail))
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .font_family("JetBrains Mono")
                            .line_height(px(18.)),
                    ),
            );
        }
        body.child(log)
    }

    fn agent_section(&mut self, section: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.hide_secret(w, cx);
        if let Some(m) = self.modal.as_mut() {
            m.agent_section = section;
            m.agent_token = None;
            m.pick = None;
            m.scroll = ScrollHandle::new();
        }
        w.focus(&self.focus);
        cx.notify();
    }
}

fn tool_description_ru(name: &str) -> Option<&'static str> {
    Some(match name {
        "list_servers" => "Список доступных серверов, состояние и права доступа.",
        "run_command" => "Выполнение команды через SSH.",
        "server_knowledge" => "Поиск и чтение справочников расширений, включённых для сервера.",
        "run_server_tool" => "Запуск команды расширения через SSH с учётом разрешений сервера.",
        "read_file" => "Чтение текста из файла по SFTP.",
        "write_file" => "Создание или перезапись текстового файла по SFTP.",
        "list_directory" => "Список файлов и папок, их размеры и права.",
        "terminal_read" => "Чтение текста из открытого терминала сервера.",
        "upload" => "Копирование файла или папки с компьютера на сервер.",
        "download" => "Копирование файла или папки с сервера на компьютер.",
        "run_local_command" => "Выполнение команды в локальном терминале Windows.",
        "read_command_output" => {
            "Вывод команд этого агента за 15 минут. До 4 МиБ на команду, 16 МиБ суммарно."
        }
        "s3_list_buckets" => "Список подключений S3, открытых для агентов.",
        "s3_list_objects" => "Содержимое папки в пределах разрешённого пути.",
        "s3_head_object" => "Размер, время изменения и ETag объекта.",
        "s3_read_text" => "Чтение текста UTF-8 до 256 КиБ.",
        "s3_create_text" => "Создание файла UTF-8 до 64 КиБ с подтверждением, без перезаписи.",
        "s3_search" => "Поиск по именам файлов во вложенных папках.",
        "s3_read_image" => "Просмотр PNG, JPEG или WebP до 16 МиБ и 24 Мп.",
        "s3_upload" => "Загрузка файла в S3 с подтверждением, без перезаписи.",
        "s3_download" => "Скачивание объекта в «Загрузки» с подтверждением, без перезаписи.",
        "s3_delete_object" => "Удаление одного объекта с подтверждением.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_has_russian_descriptions() {
        for tool in crate::agents::catalog() {
            let name = tool["name"].as_str().unwrap();
            assert!(super::tool_description_ru(name).is_some(), "{name}");
        }
    }
}
