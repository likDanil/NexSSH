//! Run one command in a dedicated SSH shell without writing to the user's terminal.

use std::time::Duration;

use russh::client::{self, Handle};
use russh::{Channel, ChannelMsg, Pty};
use tokio::time::{Instant, timeout, timeout_at};
use vte::{Params, Parser, Perform};

use crate::error::{Error, Result};
use crate::exec::{Captured, ExecOptions, ExecOutput, ExecStream};
use crate::i18n;
use crate::session::handler::ClientHandler;

#[derive(Clone, Copy)]
pub struct InteractiveCommand<'a>(&'a str);

impl<'a> InteractiveCommand<'a> {
    pub fn parse(command: &'a str) -> Result<Self> {
        if command.trim().is_empty()
            || command.len() > 8192
            || command.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return Err(Error::invalid(i18n::interactive_command_line()));
        }
        Ok(Self(command.trim()))
    }
}

struct ShellGuard(Option<Channel<client::Msg>>);
impl Drop for ShellGuard {
    fn drop(&mut self) {
        if let Some(channel) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                let _ = timeout(Duration::from_secs(1), channel.data_bytes(vec![3])).await;
                let _ = channel.close().await;
            });
        }
    }
}

pub(crate) async fn run(
    handle: &Handle<ClientHandler>,
    command: InteractiveCommand<'_>,
    options: ExecOptions,
    mut emit: impl FnMut(ExecStream, &[u8]),
) -> Result<ExecOutput> {
    if !options.stdin.is_empty() {
        return Err(Error::invalid(i18n::interactive_stdin()));
    }
    let deadline = Instant::now() + options.timeout;
    let channel = timeout_at(deadline, handle.channel_open_session())
        .await
        .map_err(|_| Error::Timeout(options.timeout.as_secs() as u32))??;
    let mut guard = ShellGuard(Some(channel));
    let channel = guard.0.as_mut().unwrap();
    let mut output = ExecOutput {
        stdout: Captured::new(options.max_output),
        stderr: Captured::new(0),
        exit: None,
        timed_out: false,
    };
    let result = timeout_at(
        deadline,
        capture(channel, command, &mut output.stdout, &mut emit),
    )
    .await;
    let _ = timeout(Duration::from_secs(1), channel.close()).await;
    guard.0 = None;
    match result {
        Ok(result) => result?,
        Err(_) => output.timed_out = true,
    }
    Ok(output)
}

async fn capture(
    channel: &mut Channel<client::Msg>,
    command: InteractiveCommand<'_>,
    stdout: &mut Captured,
    emit: &mut impl FnMut(ExecStream, &[u8]),
) -> Result<()> {
    channel
        .request_pty(true, "xterm-256color", 160, 60, 0, 0, &[(Pty::ECHO, 1)])
        .await?;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => break,
            Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                return Err(Error::invalid(i18n::interactive_refused()));
            }
            Some(_) => {}
        }
    }
    channel.request_shell(true).await?;
    let mut parser = Parser::new();
    let mut view = ShellText::default();
    let mut prompt: Option<String> = None;
    let mut first_line = true;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                parser.advance(&mut view, &data);
                if view.overflow {
                    return Err(Error::invalid(i18n::interactive_line_too_long()));
                }
                if let Some(prompt) = &prompt {
                    for line in view.completed.drain(..) {
                        if first_line && line.trim().is_empty() {
                            continue;
                        }
                        if std::mem::take(&mut first_line) && is_echo(&line, prompt, command.0) {
                            continue;
                        }
                        stdout.push(line.as_bytes());
                        stdout.push(b"\n");
                        emit(ExecStream::Stdout, line.as_bytes());
                        emit(ExecStream::Stdout, b"\n");
                    }
                    if view.line.trim_end() == prompt {
                        return Ok(());
                    }
                } else {
                    view.completed.clear();
                    if let Some(ready) = view.prompt() {
                        prompt = Some(ready.to_owned());
                        view.line.clear();
                        channel
                            .data_bytes(format!("{}\r", command.0).into_bytes())
                            .await?;
                    }
                }
            }
            Some(ChannelMsg::Failure) => return Err(Error::invalid(i18n::interactive_refused())),
            Some(ChannelMsg::Close | ChannelMsg::Eof) | None => {
                return Err(Error::Disconnected(i18n::interactive_closed_before_prompt()));
            }
            Some(_) => {}
        }
    }
}

fn is_echo(line: &str, prompt: &str, command: &str) -> bool {
    let line = line.trim();
    line == command
        || line
            .strip_prefix(prompt)
            .is_some_and(|tail| tail.trim() == command)
}

const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct ShellText {
    line: String,
    completed: Vec<String>,
    returned: bool,
    overflow: bool,
}

impl ShellText {
    fn prompt(&self) -> Option<&str> {
        let line = self.line.trim_end();
        (line.len() <= 256 && line.ends_with(['>', '$', '#', '%'])).then_some(line)
    }
}

impl Perform for ShellText {
    fn print(&mut self, c: char) {
        if std::mem::take(&mut self.returned) {
            self.line.clear();
        }
        if self.line.len() + c.len_utf8() <= MAX_LINE_BYTES {
            self.line.push(c);
        } else {
            self.overflow = true;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.returned = true,
            b'\n' => {
                self.completed.push(std::mem::take(&mut self.line));
                self.returned = false;
            }
            b'\t' => self.print('\t'),
            8 => {
                self.line.pop();
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, _: &[u8], ignore: bool, action: char) {
        if !ignore
            && action == 'K'
            && (self.returned || params.iter().next().and_then(|param| param.first()) == Some(&2))
        {
            self.line.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_a_split_prompt_and_preserves_utf8_lines() {
        let mut parser = Parser::new();
        let mut screen = ShellText::default();
        parser.advance(&mut screen, b"KeeneticOS\r\n\x1b[");
        parser.advance(&mut screen, b"K(con");
        assert!(screen.prompt().is_none());
        parser.advance(&mut screen, b"fig)> ");
        assert_eq!(screen.prompt(), Some("(config)>"));
        assert_eq!(screen.completed, ["KeeneticOS"]);
        screen.line.clear();
        screen.completed.clear();
        let text = "show version\r\nМодель: Buddy 5S\r\n\x1b[K(config)> ".as_bytes();
        for b in text {
            parser.advance(&mut screen, std::slice::from_ref(b));
        }
        assert_eq!(screen.completed, ["show version", "Модель: Buddy 5S"]);
        assert_eq!(screen.prompt(), Some("(config)>"));
        assert!(is_echo(
            "(config)> show version",
            "(config)>",
            "show version"
        ));
        assert!(!is_echo(
            "version: show version",
            "(config)>",
            "show version"
        ));
    }

    #[test]
    fn only_a_single_text_command_is_accepted() {
        assert_eq!(
            InteractiveCommand::parse("show version").unwrap().0,
            "show version"
        );
        for input in [
            " ",
            "show version\nexit",
            "show\tversion",
            "show version\x1b",
        ] {
            assert!(InteractiveCommand::parse(input).is_err());
        }
    }
}
