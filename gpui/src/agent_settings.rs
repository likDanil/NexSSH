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
            if changed || self.integration.state.phase == "tunnel.working" {
                m.tunnel_visible = [false; 2];
                for i in [13, 14] {
                    m.fields[i]
                        .1
                        .update(cx, |field, cx| field.set_masked(true, w, cx))
                }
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
    fn local_mode(&mut self, value: &str) {
        if !self.options.boolean("agentsEnabled") {
            return;
        }
        let mode = mode(value);
        if mode != AgentAccess::Allow {
            self.patch("localAgentAccess", value)
        }
        let access = &self.integration.controller.local;
        access.choose(mode);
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
    fn reveal_tunnel(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let m = self.modal.as_mut().unwrap();
        m.tunnel_visible[i] = !m.tunnel_visible[i];
        let field = m.fields[13 + i].1.clone();
        field.update(cx, |f, cx| f.set_masked(!m.tunnel_visible[i], w, cx));
        let id = self.integration.state.id.clone();
        if i != 1
            || !m.tunnel_visible[1]
            || !field.read(cx).value().is_empty()
            || id.is_empty()
            || m.fields[13].1.read(cx).value().as_str() != id
        {
            return;
        }
        let core = self.core.clone();
        let job = self
            .runtime
            .spawn_blocking(move || secure_tunnel::saved_key(&core, &id).map(|key| (id, key)));
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(Ok((id, Some(secret)))) = job.await {
                let _ = view.update_in(cx, |v, w, cx| {
                    if let Some(m) = v
                        .modal
                        .as_ref()
                        .filter(|m| m.tunnel_visible[1] && m.fields[14].1 == field)
                        && id == v.integration.state.id
                        && m.fields[13].1.read(cx).value().as_str() == id
                        && field.read(cx).value().is_empty()
                    {
                        field.update(cx, |f, cx| f.set_value(secret.to_string(), w, cx))
                    }
                });
            }
        })
        .detach()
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
        let mut body = div().flex().flex_col().flex_shrink_0().child(self.setting(
            &tr("agents.enable"),
            &tr("agents.enableHint"),
            self.switch("agentsEnabled", enabled, cx, move |v| {
                v.modal.as_mut().unwrap().agent_token = None;
                v.patch("agentsEnabled", if enabled { "false" } else { "true" })
            }),
        ));
        if enabled {
            let summary = status.error.clone().unwrap_or_else(|| {
                if status.running {
                    tr("agents.running").replace("{url}", &status.url)
                } else {
                    tr("agents.starting")
                }
            });
            body = body.child(note(summary).text_color(self.c(if status.error.is_some() {
                "amber"
            } else {
                "green"
            })));
        }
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
                    .child(div().flex_1().child(tr(if access == AgentAccess::Ask {
                        "editor.agentsAsk"
                    } else {
                        "editor.agentsOff"
                    })))
                    .child(icon("chevronDown"))
                    .into_any_element()
            };
            body = body.child(self.setting(
                &tr("agents.localAccess"),
                &tr(if access == AgentAccess::Allow {
                    "agents.localFullHint"
                } else {
                    "agents.localHint"
                }),
                local,
            ));
        }
        body = body.child(
            self.btn(
                "agent-notifications",
                "bell",
                self.tr("Запросы подтверждения", "Approval requests"),
                cx,
                |v, w, cx| v.activity_settings("", w, cx),
            )
            .bg(self.c("elevated"))
            .mt_2(),
        );
        let fold = |bit: u8, label: &str, cx: &mut Context<Self>| {
            let expanded = (self.links.folds & bit != 0) ^ (bit == 1);
            self.btn(
                format!("mcp-group-{bit}"),
                if expanded {
                    "chevronDown"
                } else {
                    "chevronRight"
                },
                label,
                cx,
                move |v, _, cx| {
                    v.links.folds ^= bit;
                    cx.notify()
                },
            )
            .mt_2()
            .bg(self.c("elevated"))
        };
        body = body.child(fold(
            1,
            self.tr("MCP · локальный сервер", "MCP · local server"),
            cx,
        ));
        if self.links.folds & 1 == 0 {
            if enabled {
                let show = self.options.boolean("showAgentCommands");
                body = body.child(self.setting(
                    &tr("agents.showCommands"),
                    "",
                    self.switch("agent-commands", show, cx, move |v| {
                        v.patch("showAgentCommands", if show { "false" } else { "true" })
                    }),
                ));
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
                let snippet =
                    self.agent_snippet(client, m.agent_token.as_ref().map(|t| t.as_str()));
                body = body
                    .child(self.setting(&tr("agents.connect"), "", clients))
                    .child(
                        row()
                            .gap_2()
                            .bg(self.c("surface"))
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
                    .child(
                        note(tr([
                            "agents.hintClaude",
                            "agents.hintCodex",
                            "agents.hintJson",
                            "agents.hintHttp",
                        ][client]))
                        .py_2(),
                    );
                if client == 3 {
                    body = body.child(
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
                            .child(self.btn(
                                "renew",
                                "",
                                &tr("agents.newToken"),
                                cx,
                                |v, w, cx| v.dialog(Kind::RenewToken, w, cx),
                            )),
                    );
                    if !status.token_kept {
                        body =
                            body.child(note(tr("agents.tokenNotKept")).text_color(self.c("amber")))
                    }
                }
                body = body.child(self.setting(
                    &tr("agents.port"),
                    &tr("agents.portHint"),
                    div().w(px(90.)).child(Input::new(&m.fields[2].1).small()),
                ));
            } else {
                body = body.child(note(
                    self.tr(
                        "Включите ИИ-агентов для запуска сервера MCP",
                        "Enable AI agents to start MCP",
                    )
                    .to_string(),
                ));
            }
        }
        body = body.child(fold(2, "OpenAI · Secure MCP Tunnel", cx));
        if self.links.folds & 2 != 0 {
            let mut source = tr(match state.source {
                1 => "tunnel.managed",
                2 => "tunnel.external",
                _ => "tunnel.missing",
            });
            if !state.version.is_empty() {
                source.push_str(" · ");
                source.push_str(&state.version)
            }
            let mut actions = row().gap_2();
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
            let mut tunnel = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .pt(px(14.))
                .pb(px(18.))
                .child(
                    div()
                        .line_height(px(20.))
                        .text_size(px(15.))
                        .child("OpenAI Secure MCP Tunnel"),
                )
                .child(note(source))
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
                let mut fields = row().w_full().gap(px(14.)).flex_shrink_0();
                for (i, label) in ["Tunnel ID", "API Key"].into_iter().enumerate() {
                    let visible = m.tunnel_visible[i];
                    let input = &m.fields[13 + i].1;
                    fields = fields.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(self.c("text-2"))
                                    .child(label),
                            )
                            .child(
                                row()
                                    .w_full()
                                    .h(px(34.))
                                    .rounded(px(7.))
                                    .bg(self.c("input"))
                                    .border_1()
                                    .border_color(self.c(if m.focused == Some(13 + i) {
                                        "text-2"
                                    } else {
                                        "control-border"
                                    }))
                                    .pl(px(8.))
                                    .pr(px(3.))
                                    .child(
                                        div().flex().flex_1().min_w_0().overflow_hidden().child(
                                            Input::new(input)
                                                .small()
                                                .appearance(false)
                                                .bordered(false)
                                                .disabled(active || busy),
                                        ),
                                    )
                                    .child(
                                        self.btn(
                                            format!("reveal-tunnel-{i}"),
                                            if visible { "eyeOff" } else { "eye" },
                                            "",
                                            cx,
                                            move |v, w, cx| v.reveal_tunnel(i, w, cx),
                                        )
                                        .when(visible, |b| b.bg(self.c("active"))),
                                    ),
                            ),
                    );
                }
                let valid = active
                    || enabled
                        && !busy
                        && !m.fields[13].1.read(cx).value().is_empty()
                        && (!m.fields[14].1.read(cx).value().is_empty()
                            || m.fields[13].1.read(cx).value().as_str() == state.id);
                let mut buttons = row().gap_2().child(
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

            body = body.child(tunnel);
        }
        body = body.child(fold(4, self.tr("Инструменты MCP", "MCP tools"), cx));
        if self.links.folds & 4 != 0 {
            let tools = agents::catalog();
            let label = if enabled && status.running {
                self.tr("Каталог сервера", "Server catalog")
            } else {
                self.tr(
                    "Сервер неактивен · поддерживается",
                    "Server inactive · supported",
                )
            };
            body = body.child(note(format!("{label} · {}", tools.len())));
            for tool in tools {
                let name = tool["name"].as_str().unwrap_or_default();
                let scope = if name.starts_with("s3_") {
                    self.tr("Права профиля S3", "S3 profile access")
                } else if name == "read_command_output" {
                    self.tr(
                        "Вывод этого агента · до 15 мин · 4 МиБ на команду, 16 МиБ суммарно",
                        "This agent’s output · up to 15 min · 4 MiB per command, 16 MiB total",
                    )
                } else if name == "run_local_command" {
                    self.tr(
                        "Доступ к локальной вкладке Windows",
                        "Windows local tab permissions",
                    )
                } else {
                    self.tr(
                        "Права SSH и доступные агенту серверы",
                        "SSH permissions and shared servers",
                    )
                };
                let purpose = tool["description"]
                    .as_str()
                    .unwrap_or_default()
                    .split(". ")
                    .next()
                    .unwrap_or_default();
                body = body.child(
                    note(format!(
                        "{name} · {scope}
{purpose}"
                    ))
                    .py_1(),
                );
            }
        }
        if !enabled {
            return body;
        }
        body = body.child(fold(8, &tr("agents.shared"), cx));
        if self.links.folds & 8 != 0 {
            let mut chips = row()
                .id("agents-shared")
                .gap_1()
                .w(px(348.))
                .overflow_x_scroll();
            let mut options = vec![];
            for server in &self.servers.servers {
                let id = server.id.clone();
                if server.agents.is_off() {
                    options.push((id, server.name.clone()));
                    continue;
                }
                let label = format!(
                    "{} · {}",
                    server.name,
                    tr(if server.agents == AgentAccess::Allow {
                        "agents.accessAllow"
                    } else {
                        "agents.accessAsk"
                    })
                );
                chips = chips.child(self.dropdown(
                    &format!("share-{id}"),
                    &label,
                    200.,
                    choices(),
                    cx,
                    move |v, value, _, _| v.share_server(&id, value),
                ))
            }
            body = body.child(self.setting(
                &tr("agents.shared"),
                "",
                row().gap_1().child(chips).child(self.dropdown(
                    "share-more",
                    "",
                    260.,
                    options,
                    cx,
                    |v, id, _, _| v.share_server(id, "ask"),
                )),
            ));
        }
        body = body.child(fold(16, &tr("agents.activity"), cx));
        if self.links.folds & 16 != 0 {
            body = body.child(self.setting(
                &tr("agents.activity"),
                "",
                self.btn("agents-clear", "", &tr("agents.clear"), cx, |v, _, _| {
                    v.integration.controller.clear_activity()
                }),
            ));
            if status.activity.is_empty() {
                body = body.child(note(tr("agents.activityEmpty")))
            }
            for a in &status.activity {
                body = body.child(
                    note(format!(
                        "{} · {} · {} · {:?}\n{}",
                        a.agent, a.server_name, a.tool, a.status, a.detail
                    ))
                    .py_1(),
                )
            }
        }
        body
    }
}
