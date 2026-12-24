#[derive(Debug)]
struct FormError {
    section: &'static str,
    message: String,
}

struct SaveRequest {
    server: Server,
    password: String,
    jump_password: String,
    clear_password: bool,
    clear_jump_password: bool,
    purge_unused_jump: bool,
}

struct Saved {
    server: Server,
    warning: Option<String>,
    access_changed: bool,
}

enum Jump {
    None,
    Saved { id: String, name: String },
    Chain,
    Typed,
}
fn jump(core: &Core, value: &str) -> Jump {
    let v = value.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("none") {
        Jump::None
    } else if v.contains(',') {
        Jump::Chain
    } else if let Some(server) = core.store.find(v) {
        Jump::Saved {
            id: server.id,
            name: server.name,
        }
    } else {
        Jump::Typed
    }
}

fn error(section: &'static str, message: impl ToString) -> FormError {
    FormError {
        section,
        message: message.to_string(),
    }
}
fn optional(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
fn number<T: std::str::FromStr>(
    value: &str,
    section: &'static str,
    label: &str,
) -> Result<T, FormError> {
    value
        .trim()
        .parse()
        .map_err(|_| error(section, format!("{label}: 0–65535")))
}
fn optional_seconds(value: &str, label: &str) -> Result<Option<u32>, FormError> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        value
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| error("connection", format!("{label}: 0–4294967295")))
    }
}

fn request(
    core: &Core,
    initial: &Server,
    f: &ServerForm,
    forwards: impl Iterator<Item = ForwardRow>,
    lang: &str,
) -> Result<SaveRequest, FormError> {
    let mut server = initial.clone();
    server.name = f.name.to_string();
    server.host = f.host.to_string();
    server.user = f.user.to_string();
    server.group = f.group.to_string();
    server.port = number(&f.port, "general", &i18n::tr("editor.port", lang))?;
    server.auth = match f.auth.as_str() {
        "password" => AuthKind::Password,
        "key" => AuthKind::Key,
        "agent" => AuthKind::Agent,
        _ => AuthKind::Auto,
    };
    server.identity_file = if matches!(server.auth, AuthKind::Auto | AuthKind::Key) {
        optional(&f.identity_file)
    } else {
        None
    };
    // Validate general and login before forwarding and connection fields, like the original tab order.
    server.forwards.clear();
    server.jump_user = None;
    let auth = server.auth;
    server.auth = AuthKind::Auto;
    server.normalize().map_err(|e| error("general", e))?;
    server.auth = auth;
    if auth == AuthKind::Key && server.identity_file.is_none() {
        return Err(error("login", nexssh_core::i18n::key_file_required()));
    }
    let typed = matches!(jump(core, &f.jump_host), Jump::Typed);
    let mut jump_host = f.jump_host.trim().to_owned();
    let mut jump_user = f.jump_user.trim().to_owned();
    if typed && let Some((user, host)) = jump_host.rsplit_once('@') {
        if jump_user.is_empty() {
            jump_user = user.to_owned();
        }
        jump_host = host.to_owned();
    }
    server.jump_host = match jump(core, &jump_host) {
        Jump::None => None,
        Jump::Saved { id, .. } => Some(id),
        _ => optional(&jump_host),
    };
    server.jump_user = if typed { optional(&jump_user) } else { None };
    if !server.id.is_empty() && server.jump_host.as_ref() == Some(&server.id) {
        return Err(error(
            "connection",
            i18n::tr("editor.jumpHost", lang) + ": " + &server.name,
        ));
    }
    server.keepalive_secs = optional_seconds(&f.keepalive, &i18n::tr("editor.keepalive", lang))?;
    server.connect_timeout_secs = optional_seconds(&f.timeout, &i18n::tr("editor.timeout", lang))?;
    for (index, f) in forwards.enumerate() {
        let kind = match f.kind.as_str() {
            "remote" => ForwardKind::Remote,
            "dynamic" => ForwardKind::Dynamic,
            _ => ForwardKind::Local,
        };
        let mut forward = ForwardSpec {
            kind,
            bind_host: f.bind_host.to_string(),
            bind_port: number(
                &f.bind_port,
                "forwarding",
                &i18n::tr("editor.localPort", lang),
            )?,
            target_host: f.target_host.to_string(),
            target_port: if kind == ForwardKind::Dynamic {
                0
            } else {
                number(&f.target_port, "forwarding", &i18n::tr("editor.port", lang))?
            },
        };
        forward
            .normalize()
            .map_err(|e| error("forwarding", format!("{}: {e}", index + 1)))?;
        server.forwards.push(forward);
    }
    server.startup_commands = (!f.commands.trim().is_empty()).then(|| f.commands.to_string());
    server.sftp_root = optional(&f.sftp_root);
    server.agents = match f.agents.as_str() {
        "ask" => AgentAccess::Ask,
        "allow" => AgentAccess::Allow,
        _ => AgentAccess::Off,
    };
    server.agent_interactive_ssh = f.agent_interactive_ssh;
    server.normalize().map_err(|e| error("connection", e))?;
    Ok(SaveRequest {
        server,
        password: if f.auth == "password" && !f.forget_password {
            f.password.to_string()
        } else {
            String::new()
        },
        jump_password: if typed && !f.forget_jump_password {
            f.jump_password.to_string()
        } else {
            String::new()
        },
        clear_password: f.forget_password,
        clear_jump_password: f.forget_jump_password,
        purge_unused_jump: !typed && !initial.id.is_empty(),
    })
}

fn save(core: &Core, req: SaveRequest) -> Result<Saved, String> {
    let access_changed =
        core.store.get(&req.server.id).map(|s| s.agents) != Some(req.server.agents);
    let server = core
        .store
        .save_server(req.server)
        .map_err(|e| e.to_string())?;
    let mut warnings = vec![];
    // An unused jump password is removed even if its metadata arrived after Save.
    let clear_jump = req.clear_jump_password
        || (req.purge_unused_jump
            && core
                .secrets
                .has(&Secrets::jump_password_account(&server.id)));
    for (account, secret, clear) in [
        (
            Secrets::password_account(&server.id),
            req.password,
            req.clear_password,
        ),
        (
            Secrets::jump_password_account(&server.id),
            req.jump_password,
            clear_jump,
        ),
    ] {
        let result = if !secret.is_empty() {
            core.secrets.set(&account, &secret)
        } else if clear {
            core.secrets.delete(&account)
        } else {
            Ok(())
        };
        if let Err(e) = result {
            warnings.push(e.to_string());
        }
    }
    Ok(Saved {
        server,
        access_changed,
        warning: (!warnings.is_empty())
            .then(|| nexssh_core::i18n::password_not_stored(warnings.join("; "))),
    })
}
