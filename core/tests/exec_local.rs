//! Commands run on a session's connection without a terminal (`SessionManager::exec`),
//! against the server in this process (see `local_server`): they run anywhere, no sshd
//! needed.

mod common;
mod local_server;

use std::sync::Arc;
use std::time::Duration;

use common::Session;
use local_server::{LocalServer, Options};
use nexssh_core::exec::{
    ExecOptions, ExecOutput, ExecStream, Exit, SudoCommand, SudoEvent, SudoPassword,
};
use nexssh_core::{AgentAccess, InteractiveCommand, Prompt, PromptReply, SessionStatus};

fn stdout(output: &ExecOutput) -> String {
    let (head, tail) = output.stdout.parts();
    format!(
        "{}{}",
        String::from_utf8_lossy(head),
        String::from_utf8_lossy(&tail)
    )
}

fn stderr(output: &ExecOutput) -> String {
    let (head, tail) = output.stderr.parts();
    format!(
        "{}{}",
        String::from_utf8_lossy(head),
        String::from_utf8_lossy(&tail)
    )
}

async fn connected(server: &LocalServer, id: &str) -> Session {
    let core = Arc::new(common::core());
    let mut target = server.server();
    target.id = id.into();
    let mut session = Session::open(core, target);
    session.accept_host_key().await;
    session.expect_status(SessionStatus::Connected).await;
    session
}

#[tokio::test(flavor = "multi_thread")]
async fn sudo_requires_approval_redacts_the_password_and_expires_on_reconnect() {
    const PASSWORD: &str = "mock-password-for-ssh-test";
    let server = LocalServer::start(Options {
        sudo_password: Some(PASSWORD.into()),
        ..Options::default()
    })
    .await;
    let core = Arc::new(common::core());
    let mut target = server.server();
    target.agents = AgentAccess::Allow;
    let target = core.store.save_server(target).unwrap();
    let mut session = Session::open(core, target);
    session.accept_host_key().await;
    session.expect_status(SessionStatus::Connected).await;

    let task = start_sudo(&session, "agent-1", "sudo -n sudo-test");
    approve_sudo(
        &mut session,
        "sudo -n -- sudo-test",
        "sudo -n sudo-test",
        "",
        false,
    )
    .await;
    let (result, _, _) = task.await.unwrap();
    assert_eq!(result.unwrap().exit, Some(Exit::Code(1)));

    // A silent nonzero exit must not create a reusable grant.
    let task = start_sudo(&session, "agent-1", "sudo false");
    approve_sudo(&mut session, "sudo -- false", "sudo false", PASSWORD, true).await;
    assert_eq!(task.await.unwrap().0.unwrap().exit, Some(Exit::Code(1)));
    assert!(!session.core.sessions.sudo_active(session.id));

    for session_grant in [false, true] {
        let task = start_sudo(&session, "agent-1", "sudo true");
        approve_sudo(
            &mut session,
            "sudo -- true",
            "sudo sudo-test",
            PASSWORD,
            session_grant,
        )
        .await;
        let (output, command, stream) = task.await.unwrap();
        let output = output.unwrap();
        assert_eq!(output.exit, Some(Exit::Code(0)));
        assert_eq!(command, "sudo -- sudo-test");
        assert_eq!(stdout(&output), "[redacted]\nuid=0\n");
        assert_eq!(stderr(&output), "echo: [redacted]\n");
        assert!(!stream.contains(PASSWORD));
        assert!(!stream.contains("[nexssh-sudo-"));
        assert_eq!(session.core.sessions.sudo_active(session.id), session_grant);
        if !session_grant {
            let task = start_sudo(&session, "agent-1", "sudo sudo-test");
            approve_sudo(
                &mut session,
                "sudo -- sudo-test",
                "sudo sudo-test",
                "",
                false,
            )
            .await;
            assert!(matches!(
                task.await.unwrap().0,
                Err(nexssh_core::Error::SudoNeedsPassword)
            ));
        }
    }

    let task = start_sudo(&session, "agent-1", "sudo sudo-test");
    let (output, _, _) = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stdout(&output.unwrap()), "[redacted]\nuid=0\n");

    for (caller, revoke) in [("agent-2", false), ("agent-1", true)] {
        if revoke {
            session.core.sessions.revoke_sudo(session.id);
        }
        let task = start_sudo(&session, caller, "sudo sudo-test");
        let (id, prompt) = session.expect_prompt().await;
        assert!(matches!(prompt, Prompt::Sudo { .. }));
        session.answer(id, PromptReply::Cancel);
        assert!(matches!(
            task.await.unwrap().0,
            Err(nexssh_core::Error::Cancelled)
        ));
    }

    let task = start_sudo(&session, "agent-1", "sudo sudo-test");
    approve_sudo(
        &mut session,
        "sudo -- sudo-test",
        "sudo sudo-test",
        PASSWORD,
        true,
    )
    .await;
    assert_eq!(task.await.unwrap().0.unwrap().exit, Some(Exit::Code(0)));
    session.core.sessions.disconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    session.core.sessions.reconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Connected).await;
    assert!(!session.core.sessions.sudo_active(session.id));
    let task = start_sudo(&session, "agent-1", "sudo sudo-test");
    let (id, prompt) = session.expect_prompt().await;
    assert!(matches!(prompt, Prompt::Sudo { .. }));
    session.answer(id, PromptReply::Cancel);
    assert!(matches!(
        task.await.unwrap().0,
        Err(nexssh_core::Error::Cancelled)
    ));
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn combined_approval_is_bound_to_agent_server_and_live_connection() {
    let server = LocalServer::start(Options::default()).await;
    let core = Arc::new(common::core());
    let mut target = server.server();
    target.agents = AgentAccess::Ask;
    let target = core.store.save_server(target).unwrap();
    let host = target.id.clone();
    let mut session = Session::open(core.clone(), target);
    session.accept_host_key().await;
    session.expect_status(SessionStatus::Connected).await;
    let manager = &core.sessions;
    let id = session.id;
    let scope = manager.ssh_scope(id).unwrap();
    assert!(!manager.grant_all_for(id, &host, "", Some(&scope)));
    assert!(!manager.grant_all_for(id, "other", "agent", Some(&scope)));
    assert!(manager.grant_all_for(id, &host, "agent", Some(&scope)));
    assert!(manager.all_for(id, "agent") && manager.has_sudo_for(id, "agent"));
    assert!(!manager.all_for(id, "other"));
    manager.revoke_sudo_for(id, "agent");
    assert!(!manager.all_for(id, "agent"));
    assert!(!manager.grant_all_for(id, &host, "agent", Some(&scope)));
    let renewal = manager.ssh_scope(id).unwrap();
    assert!(manager.grant_all_for(id, &host, "agent", Some(&renewal)));
    manager.disconnect(id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    manager.reconnect(id).unwrap();
    session.expect_status(SessionStatus::Connected).await;
    assert!(!manager.all_for(id, "agent"));
    assert!(!manager.grant_all_for(id, &host, "agent", Some(&renewal)));
    session.close().await;
}

fn start_sudo(
    session: &Session,
    caller: &'static str,
    request: &'static str,
) -> tokio::task::JoinHandle<(nexssh_core::Result<ExecOutput>, String, String)> {
    let sessions = session.core.sessions.clone();
    let id = session.id;
    tokio::spawn(async move {
        let command = SudoCommand::parse(request).unwrap().unwrap();
        let mut actual = String::new();
        let mut chunks = Vec::new();
        let result = sessions
            .exec_sudo_with_output(
                id,
                caller,
                "test agent",
                &command,
                ExecOptions::default(),
                |event| match event {
                    SudoEvent::Command(command) => actual = command.to_owned(),
                    SudoEvent::Output(_, bytes) => chunks.extend_from_slice(bytes),
                },
            )
            .await;
        (result, actual, String::from_utf8(chunks).unwrap())
    })
}

async fn approve_sudo(
    session: &mut Session,
    requested: &str,
    edited: &str,
    password: &str,
    until_disconnect: bool,
) {
    let (id, prompt) = session.expect_prompt().await;
    let Prompt::Sudo { command, agent, .. } = prompt else {
        panic!("expected sudo approval")
    };
    assert_eq!(command, requested);
    assert_eq!(agent, "test agent");
    session.answer(
        id,
        PromptReply::Sudo {
            command: edited.into(),
            password: SudoPassword::new(password.into()),
            until_disconnect,
            all: false,
        },
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn extension_exec_requires_approved_instance() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let sessions = &session.core.sessions;
    let instance = sessions.ssh_instance(session.id).unwrap();
    assert!(
        sessions
            .exec_on_instance(session.id, instance.wrapping_add(1), "echo stale", ExecOptions::default())
            .await
            .is_err()
    );
    let out = sessions
        .exec_on_instance(session.id, instance, "echo approved", ExecOptions::default())
        .await
        .unwrap();
    assert_eq!(stdout(&out), "approved\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_commands_next_to_the_terminal() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let sessions = &session.core.sessions;

    let out = sessions
        .exec(session.id, "echo hello there", ExecOptions::default())
        .await
        .unwrap();
    assert_eq!(stdout(&out), "hello there\n");
    assert_eq!(stderr(&out), "");
    assert_eq!(out.exit, Some(Exit::Code(0)));
    assert!(!out.timed_out);

    let mut observed = Vec::new();
    let out = sessions
        .exec_with_output(
            session.id,
            "fail",
            ExecOptions::default(),
            |stream, bytes| {
                assert!(matches!(stream, ExecStream::Stderr));
                observed.extend_from_slice(bytes);
            },
        )
        .await
        .unwrap();
    assert_eq!(observed, b"boom\n");
    assert_eq!(stderr(&out), "boom\n");
    assert_eq!(out.exit, Some(Exit::Code(3)));

    // Messages may come before the server answers the request (OpenSSH widens the window).
    let out = sessions
        .exec(session.id, "early", ExecOptions::default())
        .await
        .unwrap();
    assert_eq!(stdout(&out), "early\n");
    assert_eq!(out.exit, Some(Exit::Code(0)));

    // Several at once, each on a channel of its own.
    let runs = (0..8).map(|i| {
        let sessions = sessions.clone();
        let id = session.id;
        tokio::spawn(async move {
            let command = format!("echo {i}");
            sessions.exec(id, &command, ExecOptions::default()).await
        })
    });
    for (i, run) in runs.enumerate() {
        let out = run.await.unwrap().unwrap();
        assert_eq!(stdout(&out), format!("{i}\n"));
    }
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_show_version_in_a_separate_interactive_channel() {
    let server = LocalServer::start(Options::default()).await;
    let mut session = connected(&server, "").await;
    session.wait_output("$ ").await;
    let command = InteractiveCommand::parse("show version").unwrap();
    let mut streamed = Vec::new();
    let out = session
        .core
        .sessions
        .exec_interactive_with_output(
            session.id,
            command,
            ExecOptions {
                timeout: Duration::from_secs(5),
                ..ExecOptions::default()
            },
            |stream, bytes| {
                assert!(matches!(stream, ExecStream::Stdout));
                streamed.extend_from_slice(bytes);
            },
        )
        .await
        .unwrap();

    assert_eq!(stdout(&out), "Version: mock CLI 1.0\n");
    assert_eq!(streamed, b"Version: mock CLI 1.0\n");
    assert_eq!(out.exit, None);
    assert!(!out.timed_out);
    session.write("hello\r");
    session.wait_output("ran: hello").await;
    assert!(!session.output.contains("show version"));
    session.close().await;
}

async fn agent_shell(session: &Session, agent: &str, cmd: &str) -> (String, bool) {
    let (out, reused) = session
        .core
        .sessions
        .exec_agent_interactive_with_output(
            session.id,
            agent,
            InteractiveCommand::parse(cmd).unwrap(),
            ExecOptions {
                timeout: Duration::from_secs(5),
                ..Default::default()
            },
            |_, _| {},
        )
        .await
        .unwrap();
    assert!(!out.timed_out);
    (stdout(&out), reused)
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_pty_stays_open_across_commands_until_tab_close() {
    let (closed, mut ended) = tokio::sync::mpsc::unbounded_channel();
    let server = LocalServer::start(Options {
        shell_closed: Some(closed),
        shell_prompt: "(config)> ",
        ..Default::default()
    })
    .await;
    let mut tab = connected(&server, "pty").await;
    tab.wait_output("(config)> ").await;
    let (first, reused) = agent_shell(&tab, "A", "test-channel-id").await;
    assert!(!reused);
    assert_eq!(
        agent_shell(&tab, "A", "show version").await,
        ("Version: mock CLI 1.0\n".into(), true)
    );
    // Match the observation window of the network-device regression.
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(ended.try_recv().is_err());
    assert_eq!(
        agent_shell(&tab, "A", "show log 20 once").await,
        ("ran: show log 20 once\n".into(), true)
    );
    assert_eq!(
        agent_shell(&tab, "A", "test-channel-id").await,
        (first.clone(), true)
    );
    tab.write("user-check\r");
    tab.wait_output("ran: user-check").await;
    assert!(!tab.output.contains("show version") && !tab.output.contains("show log"));
    assert!(ended.try_recv().is_err());
    tab.close().await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        let id = tokio::time::timeout(Duration::from_secs(3), ended.recv())
            .await
            .unwrap()
            .unwrap();
        ids.push(format!("{id:?}\n"));
    }
    assert!(ids.contains(&first));
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_pty_scopes_and_serializes_commands() {
    let server = LocalServer::start(Options::default()).await;
    let mut tab = connected(&server, "pty").await;
    let (a, b) = tokio::join!(
        agent_shell(&tab, "A", "first"),
        agent_shell(&tab, "A", "second")
    );
    assert_eq!(a.0, "ran: first\n");
    assert_eq!(b.0, "ran: second\n");
    assert_ne!(a.1, b.1);
    let (id, reused) = agent_shell(&tab, "A", "test-channel-id").await;
    assert!(reused);
    let other = agent_shell(&tab, "B", "test-channel-id").await;
    assert_ne!(id, other.0);
    assert!(!other.1);
    tab.core.sessions.forget_agent_shell(tab.id, "A");
    assert!(!agent_shell(&tab, "A", "test-channel-id").await.1);
    assert_eq!(
        agent_shell(&tab, "B", "test-channel-id").await,
        (other.0, true)
    );
    for _ in 0..2 {
        assert!(!agent_shell(&tab, "", "show version").await.1);
    }
    let mut profile = server.server();
    profile.id = "pty".into();
    let mut second = Session::open(tab.core.clone(), profile);
    second.expect_status(SessionStatus::Connected).await;
    assert!(!agent_shell(&second, "A", "show version").await.1);
    second.close().await;
    assert!(agent_shell(&tab, "A", "show version").await.1);
    tab.core.sessions.disconnect(tab.id).unwrap();
    tab.expect_status(SessionStatus::Disconnected).await;
    tab.core.sessions.reconnect(tab.id).unwrap();
    tab.expect_status(SessionStatus::Connected).await;
    assert!(!agent_shell(&tab, "A", "show version").await.1);
    tab.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_pty_discards_dead_timed_out_and_cancelled_shells() {
    let server = LocalServer::start(Options::default()).await;
    let tab = connected(&server, "pty").await;
    let run = |cmd, ms| {
        tab.core.sessions.exec_agent_interactive_with_output(
            tab.id,
            "A",
            InteractiveCommand::parse(cmd).unwrap(),
            ExecOptions {
                timeout: Duration::from_millis(ms),
                ..Default::default()
            },
            |_, _| {},
        )
    };
    assert!(run("test-close-before-prompt", 3000).await.is_err());
    assert!(!agent_shell(&tab, "A", "test-close-when-idle").await.1);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!agent_shell(&tab, "A", "show version").await.1);
    assert!(run("test-no-prompt", 400).await.unwrap().0.timed_out);
    assert!(!agent_shell(&tab, "A", "show version").await.1);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), run("test-no-prompt", 3000))
            .await
            .is_err()
    );
    assert!(!agent_shell(&tab, "A", "show version").await.1);
    tab.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn interactive_channels_close_without_losing_the_terminal() {
    // Exercise both paths on the same connection. No automatic reconnect is running here.
    let (closed, mut ended) = tokio::sync::mpsc::unbounded_channel();
    let server = LocalServer::start(Options {
        shell_closed: Some(closed),
        ..Options::default()
    })
    .await;
    let mut session = connected(&server, "channel-check").await;
    session.wait_output("$ ").await;
    let mut seen = Vec::new();
    for monitor in [false, true] {
        for command in ["show version", "show log 20 once"] {
            let client = &session.core.sessions;
            let run = client.exec_interactive_with_output(
                session.id,
                InteractiveCommand::parse(command).unwrap(),
                ExecOptions {
                    timeout: Duration::from_secs(5),
                    ..Default::default()
                },
                |_, _| {},
            );
            let result = if monitor {
                let (result, readings) =
                    tokio::join!(run, nexssh_core::metrics::read(client, session.id));
                assert!(readings.is_ok());
                result
            } else {
                run.await
            }
            .unwrap();
            assert!(!result.timed_out);
            assert!(stdout(&result).contains(if command == "show version" {
                "Version: mock CLI"
            } else {
                "ran: show log 20 once"
            }));
            let closed_id = tokio::time::timeout(Duration::from_secs(3), ended.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(!seen.contains(&closed_id));
            seen.push(closed_id);
            // On the reported device the terminal drops within a few seconds.
            tokio::time::sleep(Duration::from_secs(6)).await;
            assert!(client.is_ssh_connected(session.id));
            assert!(ended.try_recv().is_err());
            let check = format!("probe-{}", seen.len());
            session.write(&format!("{check}\r"));
            session.wait_output(&format!("ran: {check}")).await;
            eprintln!("{command} monitor={monitor} closed={closed_id:?} user shell still replies");
        }
    }
    assert!(!session.output.contains("show version") && !session.output.contains("show log"));
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_input_then_ends_it() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let sessions = &session.core.sessions;

    let input = "line one\nline two\n".repeat(20_000);
    let options = ExecOptions {
        stdin: input.clone().into_bytes(),
        max_output: 1024 * 1024,
        ..ExecOptions::default()
    };
    let out = sessions.exec(session.id, "cat", options).await.unwrap();
    assert_eq!(stdout(&out), input);

    // Without input the command sees its end at once instead of waiting.
    let out = sessions
        .exec(session.id, "cat", ExecOptions::default())
        .await
        .unwrap();
    assert_eq!(out.stdout.total(), 0);
    assert_eq!(out.exit, Some(Exit::Code(0)));
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_the_beginning_and_the_end_of_long_output() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let options = ExecOptions {
        max_output: 1000,
        ..ExecOptions::default()
    };
    let out = session
        .core
        .sessions
        .exec(session.id, "flood 3000000", options)
        .await
        .unwrap();
    assert_eq!(out.stdout.total(), 3_000_000);
    assert_eq!(out.stdout.omitted(), 2_999_000);
    let (head, tail) = out.stdout.parts();
    assert_eq!(head.len(), 250);
    assert!(head.starts_with(b"0123456789"));
    assert_eq!(tail.len(), 750);
    assert!(tail.ends_with(b"789"), "the very last digits");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_a_command_that_takes_too_long() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let options = ExecOptions {
        timeout: Duration::from_millis(300),
        ..ExecOptions::default()
    };
    let out = session
        .core
        .sessions
        .exec(session.id, "hang", options)
        .await
        .unwrap();
    assert!(out.timed_out);
    assert_eq!(out.exit, None);

    // The connection is fine afterwards.
    let out = session
        .core
        .sessions
        .exec(session.id, "echo still here", ExecOptions::default())
        .await
        .unwrap();
    assert_eq!(stdout(&out), "still here\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_the_connected_session_of_a_saved_server() {
    let server = LocalServer::start(Options::default()).await;
    let core = Arc::new(common::core());
    let mut changes = core.sessions.live_changes();
    assert_eq!(core.sessions.connected("web"), None);

    let mut target = server.server();
    target.id = "web".into();
    let mut session = Session::open(Arc::clone(&core), target);
    session.accept_host_key().await;
    session.expect_status(SessionStatus::Connected).await;
    assert!(changes.has_changed().unwrap(), "connecting is announced");
    changes.mark_unchanged();
    assert_eq!(core.sessions.connected("web"), Some(session.id));
    assert_eq!(core.sessions.connected("other"), None);
    assert_eq!(
        core.sessions.connected(""),
        None,
        "quick connections have no id"
    );

    core.sessions.disconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    assert!(
        changes.has_changed().unwrap(),
        "so is the end of the connection"
    );
    assert_eq!(core.sessions.connected("web"), None);
    let refused = core
        .sessions
        .exec(session.id, "echo no", ExecOptions::default())
        .await;
    assert!(refused.is_err(), "no connection, no commands");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_a_servers_load() {
    let server = LocalServer::start(Options::default()).await;
    let session = connected(&server, "").await;
    let sessions = &session.core.sessions;

    let first = nexssh_core::metrics::read(sessions, session.id)
        .await
        .unwrap();
    let memory = first.memory.unwrap();
    assert_eq!(memory.total, 4028180 * 1024);
    assert_eq!(memory.used, (4028180 - 1210388) * 1024);
    assert_eq!(first.disk.unwrap().used, 33604196 * 1024);
    assert_eq!(first.load, Some([0.42, 0.31, 0.18]));
    assert!(first.swap.is_some() && first.uptime.is_some());

    // The processor's counters go on between two readings.
    let second = nexssh_core::metrics::read(sessions, session.id)
        .await
        .unwrap();
    assert!(second.cpu.unwrap().total > first.cpu.unwrap().total);
}
