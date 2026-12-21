use nexssh_core::{Prompt, PromptReply, exec::SudoPassword, known_hosts::HostKeyStatus};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{AppWindow, I18n, PromptField, i18n};

pub fn show(ui: &AppWindow, prompt: &Prompt) {
    ui.set_prompt_auth(true);
    ui.set_prompt_sudo(matches!(prompt, Prompt::Sudo { .. }));
    ui.set_remember_sudo(false);
    let field = |label: &str, secret: bool, value: &str| PromptField {
        label: label.into(),
        secret,
        value: value.into(),
    };
    let (title, detail, fields) = match prompt {
        Prompt::HostKey {
            host,
            port,
            key_type,
            fingerprint,
            check,
        } => {
            let warning = match check {
                HostKeyStatus::Changed {
                    known_fingerprint,
                    file,
                    line,
                } => format!(
                    "КЛЮЧ ИЗМЕНИЛСЯ. Возможна подмена сервера.\nПрежний: {known_fingerprint}\nЗапись: {file}:{line}\n\n"
                ),
                HostKeyStatus::Revoked => "Ключ отозван. Подключение запрещено.\n\n".into(),
                _ => "Проверьте отпечаток ключа перед подключением.\n\n".into(),
            };
            (
                "Ключ сервера".into(),
                format!("{warning}{host}:{port}\n{key_type}\n{fingerprint}"),
                vec![],
            )
        }
        Prompt::User {
            host, suggestion, ..
        } => (
            "Имя пользователя".into(),
            host.clone(),
            vec![field("Логин", false, suggestion)],
        ),
        Prompt::Password {
            user, host, error, ..
        } => (
            "Пароль SSH".into(),
            format!("{user}@{host}\n{}", error.as_deref().unwrap_or("")),
            vec![field("Пароль", true, "")],
        ),
        Prompt::Passphrase {
            key_path, error, ..
        } => (
            "Пароль ключа".into(),
            format!("{key_path}\n{}", error.as_deref().unwrap_or("")),
            vec![field("Парольная фраза", true, "")],
        ),
        Prompt::KeyboardInteractive {
            host,
            name,
            instructions,
            prompts,
        } => (
            "Авторизация SSH".into(),
            format!("{host}\n{name}\n{instructions}"),
            prompts
                .iter()
                .map(|p| field(&p.text, !p.echo, ""))
                .collect(),
        ),
        Prompt::Sudo {
            agent,
            server,
            host,
            user,
            command,
        } => {
            let language = ui.global::<I18n>().get_language();
            let tr = |key| i18n::tr(key, &language);
            let help = tr("agents.sudo.session");
            let address = if user.is_empty() {
                host.clone()
            } else {
                format!("{user}@{host}")
            };
            (
                tr("agents.sudo.title").into(),
                format!("{agent} · {server} ({address})\n\n{help}"),
                vec![
                    field(&tr("agents.sudo.command"), false, command),
                    field(&tr("agents.sudo.password"), true, ""),
                ],
            )
        }
    };
    ui.set_prompt_title(title);
    ui.set_prompt_detail(detail.into());
    ui.set_prompt_fields(ModelRc::new(VecModel::from(fields)));
    ui.set_prompt_host_key(matches!(prompt, Prompt::HostKey { .. }));
    ui.set_prompt_can_accept(!matches!(
        prompt,
        Prompt::HostKey {
            check: HostKeyStatus::Revoked,
            ..
        }
    ));
    ui.set_remember_host(false);
    ui.set_prompt_visible(true);
}

pub fn reply(ui: &AppWindow, prompt: &Prompt, accept: bool) -> PromptReply {
    if !accept {
        return PromptReply::Cancel;
    }
    if matches!(prompt, Prompt::Sudo { .. }) {
        let fields = ui.get_prompt_fields();
        let command = fields
            .row_data(0)
            .map(|field| field.value.to_string())
            .unwrap_or_default();
        let password = fields
            .row_data(1)
            .map(|mut field| {
                let value = SudoPassword::new(field.value.to_string());
                field.value = "".into();
                fields.set_row_data(1, field);
                value
            })
            .unwrap_or_else(|| SudoPassword::new(String::new()));
        return PromptReply::Sudo {
            command,
            password,
            until_disconnect: ui.get_remember_sudo(),
        };
    }
    let values: Vec<String> = ui
        .get_prompt_fields()
        .iter()
        .map(|f| f.value.to_string())
        .collect();
    match prompt {
        Prompt::HostKey { check, .. } => PromptReply::HostKey {
            accept: !matches!(check, HostKeyStatus::Revoked),
            remember: ui.get_remember_host(),
        },
        Prompt::User { .. } => PromptReply::User {
            name: values.first().cloned().unwrap_or_default(),
        },
        Prompt::KeyboardInteractive { .. } => PromptReply::Answers { values },
        _ => PromptReply::Secret {
            value: values.first().cloned().unwrap_or_default(),
            remember: false,
        },
    }
}

pub fn clear(ui: &AppWindow) {
    ui.set_queue_time("".into());
    if ui.get_prompt_sudo() {
        let fields = ui.get_prompt_fields();
        if let Some(mut field) = fields.row_data(1) {
            field.value = "".into();
            fields.set_row_data(1, field);
        }
    }
    ui.set_prompt_accept_label("".into());
    ui.set_prompt_visible(false);
    ui.set_prompt_auth(false);
    ui.set_prompt_agent(false);
    ui.set_prompt_tab_approval(false);
    ui.set_prompt_tab_can_remember(false);
    ui.set_prompt_tab_remembers_by_name(false);
    ui.set_prompt_sudo(false);
    ui.set_remember_sudo(false);
    ui.set_remember_agent(false);
    ui.set_prompt_fields(ModelRc::default());
    ui.set_prompt_detail("".into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_keys_cannot_be_accepted_and_fields_are_cleared() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        let prompt = Prompt::HostKey {
            host: "example.org".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:test".into(),
            check: HostKeyStatus::Revoked,
        };
        show(&ui, &prompt);
        assert!(!ui.get_prompt_can_accept());
        assert!(matches!(
            reply(&ui, &prompt, true),
            PromptReply::HostKey { accept: false, .. }
        ));
        clear(&ui);
        assert!(!ui.get_prompt_visible());
        assert_eq!(ui.get_prompt_fields().row_count(), 0);
    }
}
