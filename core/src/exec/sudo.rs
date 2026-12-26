use std::fmt;

use zeroize::{Zeroize, Zeroizing};

use crate::{
    error::{Error, Result},
    i18n, util,
};

/// A single sudo invocation. Shell expansion and compound shell input are refused.
/// Quote every parsed argument so the login shell cannot expand it or run a second command.
#[derive(Clone)]
pub struct SudoCommand {
    arguments: String,
    non_interactive: bool,
}

impl SudoCommand {
    pub fn parse(command: &str) -> Result<Option<Self>> {
        let command = command.trim();
        let name = command.split_whitespace().next().unwrap_or_default();
        if !matches!(name, "sudo" | "/usr/bin/sudo" | "/bin/sudo") {
            return Ok(None);
        }
        let rest = &command[name.len()..];
        if !is_literal_shell_line(rest) {
            return Err(Error::invalid(i18n::sudo_single_command()));
        }
        let words =
            shell_words::split(rest).map_err(|_| Error::invalid(i18n::sudo_single_command()))?;
        let mut args = words.as_slice();
        let non_interactive = args
            .first()
            .is_some_and(|flag| matches!(flag.as_str(), "-n" | "--non-interactive"));
        if non_interactive {
            args = &args[1..];
        }
        if args.first().is_some_and(|flag| flag == "--") {
            args = &args[1..];
        }
        if args.first().is_none_or(|program| {
            program.is_empty() || program.starts_with('-') || program.contains('=')
        }) {
            return Err(Error::invalid(i18n::sudo_single_command()));
        }
        Ok(Some(Self {
            arguments: shell_words::join(args),
            non_interactive,
        }))
    }

    pub fn display(&self) -> String {
        let prefix = if self.non_interactive {
            "sudo -n --"
        } else {
            "sudo --"
        };
        format!("{prefix} {}", self.arguments)
    }

    pub(crate) fn non_interactive(&self) -> bool {
        self.non_interactive
    }

    pub(crate) fn remote_command(&self, marker: &str) -> String {
        // Ignore server-side cached credentials for this run, and do not refresh them.
        // The password stays local until sudo itself emits this invocation's prompt.
        // Use the system binary rather than resolving a password recipient through PATH.
        let flags = if self.non_interactive {
            "-k -n".to_owned()
        } else {
            format!("-k -S -p '{marker}'")
        };
        format!(
            "nexssh_sudo=/usr/bin/sudo; if [ ! -x \"$nexssh_sudo\" ]; then nexssh_sudo=/bin/sudo; fi; \
             LC_ALL=C \"$nexssh_sudo\" {flags} -- {}",
            self.arguments
        )
    }
}

fn is_literal_shell_line(text: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    for ch in text.chars() {
        if (ch.is_control() && ch != '\t')
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            return false;
        }
        if escaped {
            escaped = false;
        } else if quote == Some(ch) {
            quote = None;
        } else if quote == Some('\'') {
            continue;
        } else if ch == '\\' {
            escaped = true;
        } else if matches!(ch, '$' | '`') {
            return false;
        } else if quote.is_none() {
            match ch {
                '\'' | '"' => quote = Some(ch),
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '*' | '?' | '[' | '#' | '~' => {
                    return false;
                }
                _ => {}
            }
        }
    }
    quote.is_none() && !escaped
}

/// A password entered in the native sudo modal. Omit it from debug output.
#[derive(Clone)]
pub struct SudoPassword(Zeroizing<String>);

impl SudoPassword {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub(crate) fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for SudoPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

pub enum SudoEvent<'a> {
    Command(&'a str),
    Output(super::ExecStream, &'a [u8]),
}

pub(crate) struct SudoInput<'a> {
    marker: String,
    password: Option<&'a str>,
    sent: bool,
    stdout: Filter,
    stderr: Filter,
}

impl<'a> SudoInput<'a> {
    pub(crate) fn new(password: Option<&'a str>) -> Self {
        Self {
            marker: format!("[nexssh-sudo-{}]", util::random_id()),
            password,
            sent: false,
            stdout: Filter::default(),
            stderr: Filter::default(),
        }
    }

    pub(crate) fn marker(&self) -> &str {
        &self.marker
    }

    pub(crate) fn has_password(&self) -> bool {
        self.password.is_some()
    }

    pub(crate) fn sent_password(&self) -> bool {
        self.sent
    }

    pub(crate) fn password_line(&mut self) -> Option<Zeroizing<Vec<u8>>> {
        let password = self.password?;
        self.sent = true;
        let mut line = Zeroizing::new(Vec::with_capacity(password.len() + 1));
        line.extend_from_slice(password.as_bytes());
        line.push(b'\n');
        Some(line)
    }

    pub(super) fn stdout(&mut self, data: &[u8]) -> Vec<u8> {
        self.stdout.feed(data, self.password, &self.marker).0
    }

    pub(super) fn stderr(&mut self, data: &[u8]) -> (Vec<u8>, usize) {
        self.stderr.feed(data, self.password, &self.marker)
    }
}

/// Redact an echoed password and remove sudo's prompt, including across SSH packets.
/// Keep only a suffix that may still form a token. An incomplete token is discarded.
#[derive(Default)]
struct Filter(Zeroizing<Vec<u8>>);

impl Filter {
    fn feed(&mut self, data: &[u8], password: Option<&str>, marker: &str) -> (Vec<u8>, usize) {
        let password = password.unwrap_or_default().as_bytes();
        let marker = marker.as_bytes();
        let mut safe = Vec::with_capacity(data.len());
        let mut prompts = 0;
        for &byte in data {
            self.0.push(byte);
            while !self.0.is_empty() {
                if self.0.as_slice() == marker {
                    prompts += 1;
                    self.0.zeroize();
                } else if marker.starts_with(&self.0) {
                    break;
                } else if !password.is_empty() && self.0.starts_with(password) {
                    safe.extend_from_slice(b"[redacted]");
                    self.0[..password.len()].zeroize();
                    self.0.drain(..password.len());
                } else if password.starts_with(&self.0) {
                    break;
                } else {
                    safe.push(self.0.remove(0));
                }
            }
        }
        (safe, prompts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_plain_sudo_preserves_non_interactive_and_rejects_shell_syntax() {
        for request in ["sudo id -u", "sudo -- id -u", "/usr/bin/sudo id -u"] {
            let command = SudoCommand::parse(request).unwrap().unwrap();
            assert_eq!(command.display(), "sudo -- id -u");
            assert!(!command.non_interactive());
        }
        let probe = SudoCommand::parse("sudo -n id").unwrap().unwrap();
        assert!(probe.non_interactive());
        assert!(probe.remote_command("test").ends_with("-k -n -- id"));
        assert!(
            SudoCommand::parse("sudo grep 'a|b' /var/log/messages").is_ok_and(|cmd| cmd.is_some())
        );
        for request in [
            "sudo id; uptime",
            "sudo id | head",
            "sudo cat $HOME/file",
            "sudo -i",
            "sudo id >out",
        ] {
            assert!(SudoCommand::parse(request).is_err(), "{request}");
        }
        assert!(SudoCommand::parse("sudoku -- id").unwrap().is_none());
    }
}
