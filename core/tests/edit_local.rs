//! Remote files edited in a local program (`nexssh_core::edit`), against the server in this
//! process (see `local_server`): saves going back, conflicts, a disconnected session, sudo.

mod common;
mod local_server;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::Session;
use local_server::{LocalServer, Options};
use nexssh_core::SessionStatus;
use nexssh_core::edit::{EditInfo, EditState, Edits, Refusal, Resolution};

async fn connected(server: &LocalServer) -> Session {
    let core = Arc::new(common::core());
    let mut session = Session::open(core, server.server());
    session.accept_host_key().await;
    session.expect_status(SessionStatus::Connected).await;
    session
}

fn edits(session: &Session) -> Arc<Edits> {
    let root = common::temp_dir().join("edit");
    Edits::new(session.core.sessions.clone(), root, Box::new(|_| {}))
}

/// Waits until the edit is in `state` (and, for `Synced`, has been saved since `after`).
async fn until(edits: &Edits, id: u64, state: EditState, after: Option<u64>) -> EditInfo {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let info = edits.get(id).expect("still edited");
        let saved = after.is_none_or(|t| info.saved_at.is_some_and(|s| s > t));
        if info.state == state && saved {
            return info;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never {state:?}: {info:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Saves the local copy as an editor would.
fn save(info: &EditInfo, text: &str) {
    std::fs::write(&info.local_path, text).unwrap();
}

fn read(path: impl AsRef<Path>) -> String {
    String::from_utf8(std::fs::read(path).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_go_back_to_the_server() {
    let server = LocalServer::start(Options::default()).await;
    std::fs::create_dir_all(server.local("/srv")).unwrap();
    std::fs::write(server.local("/srv/app.conf"), "port = 80\n").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);

    let info = edits.open(session.id, "/srv/app.conf").await.unwrap();
    assert_eq!(info.name, "app.conf");
    assert!(info.local_path.ends_with("app.conf"), "{}", info.local_path);
    assert_eq!(read(&info.local_path), "port = 80\n");
    assert_eq!(info.state, EditState::Synced);
    let again = edits.open(session.id, "/srv/app.conf").await.unwrap();
    assert_eq!(again.id, info.id, "a file edited already keeps its copy");

    save(&info, "port = 8080\n");
    let synced = until(&edits, info.id, EditState::Synced, Some(0)).await;
    assert_eq!(read(server.local("/srv/app.conf")), "port = 8080\n");

    // Same size, another time of change: still noticed.
    save(&info, "port = 8081\n");
    until(&edits, info.id, EditState::Synced, synced.saved_at).await;
    assert_eq!(read(server.local("/srv/app.conf")), "port = 8081\n");

    assert!(edits.open(session.id, "/srv").await.is_err(), "a folder");
    assert!(edits.open(session.id, "/srv/missing").await.is_err());

    let dir = Path::new(&info.local_path).parent().unwrap().to_path_buf();
    edits.stop(info.id);
    assert!(edits.list().is_empty());
    for _ in 0..50 {
        if !dir.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!dir.exists(), "the copy is removed");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_on_the_server_is_not_overwritten() {
    let server = LocalServer::start(Options::default()).await;
    std::fs::write(server.local("/notes.txt"), "mine\n").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits.open(session.id, "/notes.txt").await.unwrap();

    // Someone else writes it, then the editor saves.
    std::fs::write(server.local("/notes.txt"), "theirs, longer\n").unwrap();
    save(&info, "edited\n");
    until(&edits, info.id, EditState::Conflict, None).await;
    assert_eq!(read(server.local("/notes.txt")), "theirs, longer\n");

    // Take theirs: the local copy becomes the server's.
    let after = edits.resolve(info.id, Resolution::Reload).await.unwrap();
    assert_eq!(after.state, EditState::Synced);
    assert_eq!(read(&info.local_path), "theirs, longer\n");

    // Again, and this time keep the local copy.
    std::fs::write(server.local("/notes.txt"), "theirs again\n").unwrap();
    save(&info, "mine wins\n");
    until(&edits, info.id, EditState::Conflict, None).await;
    let after = edits.resolve(info.id, Resolution::Overwrite).await.unwrap();
    assert_eq!(after.state, EditState::Synced);
    assert_eq!(read(server.local("/notes.txt")), "mine wins\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_wait_for_the_session_to_connect() {
    let server = LocalServer::start(Options::default()).await;
    std::fs::write(server.local("/run.sh"), "echo 1\n").unwrap();
    let mut session = connected(&server).await;
    let edits = edits(&session);
    let info = edits.open(session.id, "/run.sh").await.unwrap();

    session.core.sessions.disconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    save(&info, "echo 2\n");
    until(&edits, info.id, EditState::Waiting, None).await;

    session.core.sessions.reconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Connected).await;
    until(&edits, info.id, EditState::Synced, Some(0)).await;
    assert_eq!(read(server.local("/run.sh")), "echo 2\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sudo_reaches_what_sftp_may_not() {
    let server = LocalServer::start(Options {
        locked: Some("/root".into()),
        ..Options::default()
    })
    .await;
    std::fs::create_dir_all(server.local("/root")).unwrap();
    std::fs::write(server.local("/root/.bashrc"), "alias ll='ls -l'\n").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);

    match edits.open(session.id, "/root/.bashrc").await {
        Err(Refusal::Denied { .. }) => {}
        other => panic!("SFTP may not read it: {other:?}"),
    }
    let info = edits
        .open_sudo(session.id, "/root/.bashrc", None)
        .await
        .unwrap();
    assert!(info.sudo);
    assert_eq!(read(&info.local_path), "alias ll='ls -l'\n");

    save(&info, "alias ll='ls -la'\n");
    until(&edits, info.id, EditState::Synced, Some(0)).await;
    assert_eq!(read(server.local("/root/.bashrc")), "alias ll='ls -la'\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sudo_with_a_password() {
    let server = LocalServer::start(Options {
        locked: Some("/etc".into()),
        sudo_password: Some("s3cret".into()),
        ..Options::default()
    })
    .await;
    std::fs::create_dir_all(server.local("/etc")).unwrap();
    std::fs::write(server.local("/etc/hosts"), "127.0.0.1 localhost\n").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);

    match edits.open_sudo(session.id, "/etc/hosts", None).await {
        Err(Refusal::Password { wrong: false, .. }) => {}
        other => panic!("sudo wants a password: {other:?}"),
    }
    match edits
        .open_sudo(session.id, "/etc/hosts", Some("guess".into()))
        .await
    {
        Err(Refusal::Password { wrong: true, .. }) => {}
        other => panic!("a wrong password: {other:?}"),
    }
    let info = edits
        .open_sudo(session.id, "/etc/hosts", Some("s3cret".into()))
        .await
        .unwrap();
    assert_eq!(read(&info.local_path), "127.0.0.1 localhost\n");

    // The password typed once is used for the saves, and never lands in the file.
    save(&info, "127.0.0.1 localhost\n10.0.0.5 db\n");
    until(&edits, info.id, EditState::Synced, Some(0)).await;
    assert_eq!(
        read(server.local("/etc/hosts")),
        "127.0.0.1 localhost\n10.0.0.5 db\n"
    );
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_sftp_may_not_write_is_saved_with_sudo() {
    let server = LocalServer::start(Options::default()).await;
    let file = server.local("/motd");
    std::fs::write(&file, "hello\n").unwrap();
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions).unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);

    let info = edits.open(session.id, "/motd").await.unwrap();
    save(&info, "welcome\n");
    let denied = until(&edits, info.id, EditState::Denied, None).await;
    assert!(!denied.needs_password);
    assert_eq!(read(&file), "hello\n");

    let after = edits.use_sudo(info.id, None).await.unwrap();
    assert_eq!(after.state, EditState::Synced, "{after:?}");
    assert!(after.sudo);
    assert_eq!(read(&file), "welcome\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn same_size_same_timestamp_edits_need_a_decision() {
    let server = LocalServer::start(Options::default()).await;
    let file = server.local("/conflict.txt");
    std::fs::write(&file, "first").unwrap();
    let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits.open(session.id, "/conflict.txt").await.unwrap();
    std::fs::write(&file, "other").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    save(&info, "my revision");
    until(&edits, info.id, EditState::Conflict, None).await;
    assert_eq!(read(&file), "other");
    // A failed reload must not destroy the editor copy or silently re-enable saves.
    std::fs::remove_file(&file).unwrap();
    let failed = edits.resolve(info.id, Resolution::Reload).await.unwrap();
    assert_eq!(failed.state, EditState::Conflict);
    assert_eq!(read(&info.local_path), "my revision");
    std::fs::write(&file, "new server version").unwrap();
    let done = edits.resolve(info.id, Resolution::Reload).await.unwrap();
    assert_eq!(done.state, EditState::Synced);
    assert_eq!(read(&done.local_path), "new server version");
    // Stale double clicks cannot force a write after the first decision.
    std::fs::write(&file, "someone else").unwrap();
    edits.resolve(info.id, Resolution::Overwrite).await;
    assert_eq!(read(&file), "someone else");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sudo_uses_content_when_sftp_cannot_stat_the_file() {
    let server = LocalServer::start(Options {
        locked: Some("/root".into()),
        ..Options::default()
    })
    .await;
    std::fs::create_dir_all(server.local("/root")).unwrap();
    let file = server.local("/root/config");
    std::fs::write(&file, "alpha").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits
        .open_sudo(session.id, "/root/config", None)
        .await
        .unwrap();
    std::fs::write(&file, "bravo").unwrap();
    save(&info, "mine");
    until(&edits, info.id, EditState::Conflict, None).await;
    assert_eq!(read(&file), "bravo");
    assert_eq!(
        edits
            .resolve(info.id, Resolution::Overwrite)
            .await
            .unwrap()
            .state,
        EditState::Synced
    );
    assert_eq!(read(&file), "mine");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_requires_new_file_sudo_consent_and_password() {
    let server = LocalServer::start(Options {
        locked: Some("/root".into()),
        sudo_password: Some("test password".into()),
        ..Options::default()
    })
    .await;
    std::fs::create_dir_all(server.local("/root")).unwrap();
    let file = server.local("/root/config");
    std::fs::write(&file, "initial").unwrap();
    let mut session = connected(&server).await;
    let edits = edits(&session);
    let instance = session.core.sessions.ssh_instance(session.id).unwrap();
    let info = edits
        .open_sudo(session.id, "/root/config", Some("test password".into()))
        .await
        .unwrap();
    session.core.sessions.disconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    session.core.sessions.reconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Connected).await;
    assert_ne!(
        session.core.sessions.ssh_instance(session.id),
        Some(instance)
    );
    assert!(
        edits
            .open_sudo_on(
                session.id,
                instance,
                "/root/config",
                Some("test password".into())
            )
            .await
            .is_err()
    );
    save(&info, "updated");
    until(&edits, info.id, EditState::Denied, None).await;
    assert_eq!(read(&file), "initial");
    let prompt = edits.use_sudo(info.id, None).await.unwrap();
    assert!(prompt.needs_password);
    for wrong in ["no", "test password\nbad"] {
        let prompt = edits.use_sudo(info.id, Some(wrong.into())).await.unwrap();
        assert!(prompt.needs_password && prompt.error.is_some());
        assert_eq!(read(&file), "initial");
    }
    let sent = edits
        .use_sudo(info.id, Some("test password".into()))
        .await
        .unwrap();
    assert_eq!(sent.state, EditState::Synced, "{sent:?}");
    assert_eq!(read(&file), "updated");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn immediate_close_keeps_changes_before_first_poll() {
    let server = LocalServer::start(Options::default()).await;
    let file = server.local("/early");
    std::fs::write(&file, "original").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits.open(session.id, "/early").await.unwrap();
    assert!(!edits.unsent(info.id));
    save(&info, "unsent edits");
    assert!(edits.unsent(info.id));
    edits.stop_session(session.id);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(read(&file), "original");
    assert_eq!(read(&info.local_path), "unsent edits");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_check_distinguishes_unknown_from_absent() {
    let server = LocalServer::start(Options {
        locked: Some("/root".into()),
        ..Options::default()
    })
    .await;
    std::fs::write(server.local("/existing"), "unchanged").unwrap();
    let session = connected(&server).await;
    let sftp = session.core.sessions.sftp(session.id).await.unwrap();
    assert!(sftp.target_exists("/existing").await.unwrap());
    assert!(!sftp.target_exists("/absent").await.unwrap());
    assert!(sftp.target_exists("/root/secret").await.is_err());
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn passwordless_sudo_never_writes_credentials_into_the_file() {
    let server = LocalServer::start(Options::default()).await;
    let file = server.local("/example file");
    std::fs::write(&file, "before").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits
        .open_sudo(
            session.id,
            "/example file",
            Some("not consumed by sudo".into()),
        )
        .await
        .unwrap();
    save(&info, "line 1\nline 2\n");
    until(&edits, info.id, EditState::Synced, Some(0)).await;
    assert_eq!(read(&file), "line 1\nline 2\n");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_never_downloads_a_directory_or_an_oversized_file() {
    let (opened, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let server = LocalServer::start(Options {
        opened: Some(opened),
        ..Options::default()
    })
    .await;
    let file = server.local("/config");
    std::fs::write(&file, "initial").unwrap();
    let session = connected(&server).await;
    let edits = edits(&session);
    let info = edits.open(session.id, "/config").await.unwrap();
    assert_eq!(requests.try_recv().unwrap(), "/config");
    let dir = Path::new(&info.local_path).parent().unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("inside.txt"), "unexpected").unwrap();
    save(&info, "mine");
    until(&edits, info.id, EditState::Conflict, None).await;
    let check = |result: EditInfo| {
        assert_eq!(result.state, EditState::Conflict);
        assert!(result.error.is_some());
        assert_eq!(read(&info.local_path), "mine");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    };
    check(edits.resolve(info.id, Resolution::Reload).await.unwrap());
    std::fs::remove_dir_all(&file).unwrap();
    std::fs::File::create(&file)
        .unwrap()
        .set_len(nexssh_core::edit::MAX_SIZE + 1)
        .unwrap();
    check(edits.resolve(info.id, Resolution::Reload).await.unwrap());
    assert!(requests.is_empty(), "rejected paths must not be opened");
    std::fs::write(&file, "small again").unwrap();
    let done = edits.resolve(info.id, Resolution::Reload).await.unwrap();
    assert_eq!(done.state, EditState::Synced);
    assert_eq!(read(&info.local_path), "small again");
    session.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reauthorizing_a_reload_never_uploads_the_editor_copy() {
    let server = LocalServer::start(Options {
        locked: Some("/root".into()),
        sudo_password: Some("secret".into()),
        ..Options::default()
    })
    .await;
    std::fs::create_dir_all(server.local("/root")).unwrap();
    let file = server.local("/root/config");
    std::fs::write(&file, "initial").unwrap();
    let mut session = connected(&server).await;
    let edits = edits(&session);
    let info = edits
        .open_sudo(session.id, "/root/config", Some("secret".into()))
        .await
        .unwrap();
    std::fs::write(&file, "theirs").unwrap();
    save(&info, "mine");
    until(&edits, info.id, EditState::Conflict, None).await;
    session.core.sessions.disconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Disconnected).await;
    session.core.sessions.reconnect(session.id).unwrap();
    session.expect_status(SessionStatus::Connected).await;
    let instance = session.core.sessions.ssh_instance(session.id).unwrap();
    let denied = edits.resolve(info.id, Resolution::Reload).await.unwrap();
    assert_eq!(denied.state, EditState::Conflict);
    assert!(denied.reload_requires_sudo);
    assert!(edits.use_sudo(info.id, None).await.is_none());
    for password in [None, Some("wrong".into())] {
        let prompt = edits
            .reload_sudo_on(info.id, instance, password)
            .await
            .unwrap();
        assert_eq!(prompt.state, EditState::Conflict);
        assert!(prompt.reload_requires_sudo && prompt.needs_password);
        assert_eq!(read(&info.local_path), "mine");
        assert_eq!(read(&file), "theirs");
    }
    let done = edits
        .reload_sudo_on(info.id, instance, Some("secret".into()))
        .await
        .unwrap();
    assert_eq!(done.state, EditState::Synced);
    assert!(!done.reload_requires_sudo && !done.needs_password);
    assert_eq!(read(&info.local_path), "theirs");
    assert_eq!(read(&file), "theirs");
    save(&info, "new edit");
    until(&edits, info.id, EditState::Denied, None).await;
    assert_eq!(read(&file), "theirs");
    session.close().await;
}
