use super::*;
use nexssh_core::{AgentAccess, Core, secrets::Secrets};

#[derive(Default)]
struct ServerForm {
    name: String,
    host: String,
    port: String,
    user: String,
    group: String,
    identity_file: String,
    jump_host: String,
    jump_user: String,
    sftp_root: String,
    keepalive: String,
    timeout: String,
    commands: String,
    password: String,
    jump_password: String,
    auth: String,
    agents: String,
    agent_interactive_ssh: bool,
    forget_password: bool,
    forget_jump_password: bool,
}
struct ForwardRow {
    kind: String,
    bind_host: String,
    bind_port: String,
    target_host: String,
    target_port: String,
}
include!("shared/server_save.rs");

pub(super) struct Forward {
    pub kind: ForwardKind,
    bind_host: String,
    pub fields: [Entity<InputState>; 3],
}
impl Forward {
    pub fn new(f: Option<&ForwardSpec>, w: &mut Window, cx: &mut Context<Client>) -> Self {
        let values = f
            .map(|f| {
                [
                    f.bind_port.to_string(),
                    f.target_host.clone(),
                    if f.target_port == 0 {
                        String::new()
                    } else {
                        f.target_port.to_string()
                    },
                ]
            })
            .unwrap_or_else(|| ["".into(), "localhost".into(), "".into()]);
        Self {
            kind: f.map_or(ForwardKind::Local, |f| f.kind),
            bind_host: f.map_or_else(|| "127.0.0.1".into(), |f| f.bind_host.clone()),
            fields: values.map(|value| cx.new(|cx| InputState::new(w, cx).default_value(value))),
        }
    }
    fn row(&self, cx: &App) -> ForwardRow {
        let [bind_port, target_host, target_port] = self
            .fields
            .each_ref()
            .map(|f| f.read(cx).value().to_string());
        ForwardRow {
            kind: format!("{:?}", self.kind).to_lowercase(),
            bind_host: self.bind_host.clone(),
            bind_port,
            target_host,
            target_port,
        }
    }
}
pub(super) fn jump_detail(core: &Core, value: &str, lang: &str) -> (bool, String) {
    match jump(core, value) {
        Jump::Saved { name, .. } => (
            false,
            i18n::tr("editor.jumpSaved", lang).replace("{name}", &name),
        ),
        Jump::Typed => (true, String::new()),
        Jump::Chain => (false, i18n::tr("editor.jumpChain", lang)),
        Jump::None => (false, String::new()),
    }
}
pub(super) fn commit(
    core: &Core,
    m: &Modal,
    s: &Server,
    lang: &str,
    cx: &App,
) -> Result<(Server, Option<String>, bool), (usize, String)> {
    let field = |i: usize| m.fields[i].1.read(cx).value().to_string();
    let form = ServerForm {
        name: field(0),
        host: field(1),
        port: field(2),
        user: field(3),
        group: field(4),
        identity_file: field(5),
        jump_host: field(6),
        jump_user: field(7),
        sftp_root: field(8),
        keepalive: field(9),
        timeout: field(10),
        commands: field(11),
        password: field(12),
        jump_password: field(13),
        forget_password: m.forget[0],
        forget_jump_password: m.forget[1],
        auth: format!("{:?}", s.auth).to_lowercase(),
        agents: format!("{:?}", s.agents).to_lowercase(),
        agent_interactive_ssh: s.agent_interactive_ssh,
    };
    let req = request(core, s, &form, m.forwards.iter().map(|f| f.row(cx)), lang).map_err(|e| {
        (
            match e.section {
                "login" => 1,
                "connection" => 2,
                "forwarding" => 3,
                _ => 0,
            },
            e.message,
        )
    })?;
    let saved = save(core, req).map_err(|e| (m.page, e))?;
    Ok((saved.server, saved.warning, saved.access_changed))
}

#[cfg(test)]
mod tests {
    use super::{Core, ForwardRow, Secrets, Server, ServerForm, request, save};

    #[test]
    fn resource_modes_roundtrip_by_server_and_legacy_profiles_use_auto() {
        use nexssh_core::model::ResourceMonitoring as Mode;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_secrets(dir.path(), Secrets::in_memory()).unwrap();
        let mut profile: Server = serde_json::from_str(r#"{"host":"router.test"}"#).unwrap();
        assert_eq!(profile.resource_monitoring, Mode::Auto);
        let mut ids = Vec::new();
        for (i, mode) in [Mode::Off, Mode::On, Mode::Auto].into_iter().enumerate() {
            profile.resource_monitoring = mode;
            let f = ServerForm {
                host: format!("lab{i}.test"),
                port: "22".into(),
                auth: "auto".into(),
                ..Default::default()
            };
            let saved = save(
                &core,
                request(&core, &profile, &f, std::iter::empty(), "en").unwrap(),
            )
            .unwrap()
            .server;
            ids.push((saved.id, mode));
        }
        let reloaded = Core::with_secrets(dir.path(), Secrets::in_memory()).unwrap();
        for (id, mode) in ids {
            assert_eq!(reloaded.store.get(&id).unwrap().resource_monitoring, mode);
        }
    }
    #[test]
    fn typed_jump_and_secrets_survive_an_edit_without_entering_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_secrets(dir.path(), Secrets::in_memory()).unwrap();
        let mut form = ServerForm {
            host: "example.test".into(),
            port: "22".into(),
            auth: "password".into(),
            password: "dummy-ssh-secret".into(),
            jump_host: "guest@bastion.test:2222".into(),
            jump_password: "dummy-jump-secret".into(),
            commands: "cd /tmp\npwd".into(),
            ..Default::default()
        };
        let submit = |s: &Server, f: &ServerForm| {
            save(
                &core,
                request(&core, s, f, std::iter::empty(), "ru").unwrap(),
            )
            .unwrap()
            .server
        };
        let server = submit(&Server::default(), &form);
        assert_eq!(server.jump_user.as_deref(), Some("guest"));
        assert_eq!(server.startup_commands.as_deref(), Some("cd /tmp\npwd"));
        let account = Secrets::password_account(&server.id);
        let jump = Secrets::jump_password_account(&server.id);
        form.password.clear();
        form.jump_password.clear();
        let saved = submit(&server, &form);
        assert!(core.secrets.has(&account) && core.secrets.has(&jump));
        assert!(
            !std::fs::read_to_string(dir.path().join("servers.json"))
                .unwrap()
                .contains("dummy-")
        );
        form.forget_password = true;
        form.jump_host.clear();
        submit(&saved, &form);
        assert!(!core.secrets.has(&account) && !core.secrets.has(&jump));
    }
    #[test]
    fn invalid_fields_report_the_right_tab_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_secrets(dir.path(), Secrets::in_memory()).unwrap();
        let mut form = ServerForm {
            host: "fixture.test".into(),
            port: "65536".into(),
            auth: "key".into(),
            ..Default::default()
        };
        let invalid = |f: &ServerForm| {
            request(
                &core,
                &Server::default(),
                f,
                std::iter::once(ForwardRow {
                    kind: "local".into(),
                    bind_host: "127.0.0.1".into(),
                    bind_port: "bad".into(),
                    target_host: "localhost".into(),
                    target_port: "80".into(),
                }),
                "en",
            )
            .err()
            .unwrap()
            .section
        };
        assert_eq!(invalid(&form), "general");
        form.port = "22".into();
        assert_eq!(invalid(&form), "login");
        form.auth = "auto".into();
        form.timeout = "-1".into();
        assert_eq!(invalid(&form), "connection");
        form.timeout.clear();
        assert_eq!(invalid(&form), "forwarding");
        assert!(core.store.snapshot().servers.is_empty());
    }
}
