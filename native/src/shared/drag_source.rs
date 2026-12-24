use nexssh_core::{
    Core, Error, SessionId, i18n,
    sftp::{Planned, Sftp},
};
use nexssh_dragout::{Ended, Item, Outcome, Source};
use std::{
    io::{self, Read},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, DuplexStream},
    runtime::Handle,
    sync::oneshot,
};
fn prepare(
    core: Arc<Core>,
    runtime: &Handle,
    session: SessionId,
    path: String,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
) -> Arc<RemoteSource> {
    let (planned, plan) = oneshot::channel();
    let planning_cancel = Arc::clone(&cancel);
    runtime.spawn(async move {
        let result = async {
            let sftp = core.sessions.sftp(session).await?;
            let files = sftp.plan(&[path], &planning_cancel).await?;
            Ok(Plan { sftp, files })
        }
        .await;
        let _ = planned.send(result);
    });
    Arc::new(RemoteSource {
        runtime: runtime.clone(),
        pending: Mutex::new(Some(plan)),
        plan: OnceLock::new(),
        plan_error: OnceLock::new(),
        cancel,
        progress: Arc::new(Progress {
            events: events.clone(),
            start: Instant::now(),
            total: AtomicU64::default(),
            done: AtomicU64::default(),
            next: AtomicU64::default(),
        }),
        events,
        session,
        finished: AtomicBool::default(),
    })
}

fn finish_drag(source: &RemoteSource, result: Result<Outcome, String>) {
    match result {
        Ok(Outcome::Dropped) => {}
        Ok(Outcome::Cancelled) => source.complete(
            source
                .plan_error
                .get()
                .cloned()
                .map_or_else(|| Ok(String::new()), Err),
            false,
        ),
        Err(error) => source.complete(Err(error), false),
    }
}

struct Plan {
    sftp: Arc<Sftp>,
    files: Vec<Planned>,
}

struct RemoteSource {
    runtime: Handle,
    pending: Mutex<Option<oneshot::Receiver<nexssh_core::Result<Plan>>>>,
    plan: OnceLock<Plan>,
    plan_error: OnceLock<String>,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
    progress: Arc<Progress>,
    session: SessionId,
    finished: AtomicBool,
}

impl RemoteSource {
    fn complete(&self, result: Result<String, String>, cancelled: bool) {
        if !self.finished.swap(true, Ordering::Relaxed) {
            self.cancel.store(true, Ordering::Relaxed);
            let _ = self.events.send(Event::Finished {
                session: self.session,
                result,
                cancelled,
                copy_out: true,
            });
        }
    }

    fn collect(&self) -> Result<Vec<Item>, String> {
        let pending = self
            .pending
            .lock()
            .unwrap()
            .take()
            .ok_or_else(i18n::cancelled)?;
        let plan = self
            .runtime
            .block_on(pending)
            .map_err(|_| i18n::cancelled())?
            .map_err(|error| error.to_string())?;
        let items: Vec<_> = plan
            .files
            .iter()
            .map(|file| Item {
                path: file.names.join("\\"),
                folder: file.folder,
                size: file.size,
                modified: file.modified,
            })
            .collect();
        let long = items
            .iter()
            .filter(|item| item.path.encode_utf16().count() > nexssh_dragout::MAX_PATH_LEN)
            .count();
        if long != 0 {
            return Err(i18n::drag_paths_too_long(long));
        }
        self.progress
            .total
            .store(items.iter().map(|item| item.size).sum(), Ordering::Relaxed);
        let _ = self.plan.set(plan);
        Ok(items)
    }
}

impl Source for RemoteSource {
    fn items(&self) -> Result<Vec<Item>, String> {
        self.collect().inspect_err(|error| {
            let _ = self.plan_error.set(error.clone());
        })
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read + Send>> {
        let plan = self.plan.get().ok_or(io::ErrorKind::NotFound)?;
        let file = plan
            .files
            .get(index)
            .filter(|file| !file.folder)
            .ok_or(io::ErrorKind::NotFound)?;
        let (mut writer, reader) = tokio::io::duplex(1024 * 1024);
        let (finished, result) = oneshot::channel();
        let sftp = Arc::clone(&plan.sftp);
        let cancel = Arc::clone(&self.cancel);
        let path = file.remote.clone();
        let size = file.size;
        self.runtime.spawn(async move {
            let outcome = sftp.read_into(&path, size, &mut writer, &cancel).await;
            drop(writer);
            let _ = finished.send(outcome);
        });
        Ok(Box::new(Reader {
            reader,
            result,
            runtime: self.runtime.clone(),
            eof: false,
            progress: Arc::clone(&self.progress),
        }))
    }

    fn finished(&self, ended: Ended) {
        match ended {
            Ended::Done => self.complete(Ok("dragged".into()), false),
            Ended::Cancelled => self.complete(Err(i18n::cancelled()), true),
            Ended::Failed(error) => self.complete(Err(error), false),
        }
    }
}

struct Reader {
    reader: DuplexStream,
    result: oneshot::Receiver<nexssh_core::Result<()>>,
    runtime: Handle,
    eof: bool,
    progress: Arc<Progress>,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.eof {
            return Ok(0);
        }
        let n = self.runtime.block_on(self.reader.read(buf))?;
        if n > 0 {
            self.progress.read(n as u64);
            return Ok(n);
        }
        self.eof = true;
        match self.runtime.block_on(&mut self.result) {
            Ok(Ok(())) => Ok(0),
            Ok(Err(Error::Cancelled)) | Err(_) => Err(io::ErrorKind::ConnectionAborted.into()),
            Ok(Err(error)) => Err(io::Error::other(error.to_string())),
        }
    }
}

struct Progress {
    events: mpsc::Sender<Event>,
    start: Instant,
    total: AtomicU64,
    done: AtomicU64,
    next: AtomicU64,
}

impl Progress {
    fn read(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
        let now = self.start.elapsed().as_millis() as u64;
        let next = self.next.load(Ordering::Relaxed);
        if now >= next
            && self
                .next
                .compare_exchange(next, now + 100, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let _ = self.events.send(Event::Transfer {
                done: self.done.load(Ordering::Relaxed),
                total: self.total.load(Ordering::Relaxed),
            });
        }
    }
}
