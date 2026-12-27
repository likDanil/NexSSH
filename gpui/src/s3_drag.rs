//! Windows virtual files backed by streaming GetObject requests.
use super::*;
use crate::buckets::{self, Entry, Store};
use crate::i18n::ui;
use futures_util::TryStreamExt;
use object_store::path::Path as Key;
use tokio::io::AsyncWriteExt;

pub(super) struct BucketSource {
    store: Store,
    root: Entry,
    runtime: Handle,
    session: SessionId,
    plan: OnceLock<Vec<Entry>>,
    error: OnceLock<String>,
    progress: Arc<Progress>,
    done: AtomicBool,
}
impl BucketSource {
    pub fn new(
        store: Store,
        root: Entry,
        runtime: Handle,
        session: SessionId,
        events: mpsc::Sender<Event>,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            root,
            runtime,
            session,
            plan: OnceLock::new(),
            error: OnceLock::new(),
            done: AtomicBool::new(false),
            progress: Arc::new(Progress {
                events,
                start: Instant::now(),
                done: AtomicU64::default(),
                total: AtomicU64::default(),
                next: AtomicU64::default(),
            }),
        })
    }
    fn complete(&self, result: Result<String, String>, cancelled: bool) {
        if !self.done.swap(true, Ordering::Relaxed) {
            let _ = self.progress.events.send(Event::Finished {
                session: self.session,
                result,
                cancelled,
                copy_out: true,
            });
        }
    }
    pub fn finish(&self, result: Result<Outcome, String>) {
        match result {
            Ok(Outcome::Dropped) => {}
            Ok(Outcome::Cancelled) => self.complete(
                self.error
                    .get()
                    .cloned()
                    .map_or_else(|| Ok(String::new()), Err),
                false,
            ),
            Err(e) => self.complete(Err(e), false),
        }
    }
    async fn collect(&self) -> anyhow::Result<Vec<Item>> {
        let mut todo = vec![(String::new(), self.root.clone())];
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        let mut plan = Vec::new();
        while let Some((parent, entry)) = todo.pop() {
            let name = buckets::filename(&entry.key)?;
            let path = format!("{parent}{name}");
            anyhow::ensure!(
                path.encode_utf16().count() <= nexssh_dragout::MAX_PATH_LEN,
                ui("gpui.longPath").replace("{path}", &path)
            );
            anyhow::ensure!(
                seen.insert(path.to_lowercase()),
                ui("gpui.duplicatePath").replace("{path}", &path)
            );
            if entry.meta.is_none() {
                for child in buckets::list(self.store.as_ref(), &entry.key)
                    .await?
                    .into_iter()
                    .rev()
                {
                    todo.push((format!("{path}\\"), child));
                }
            }
            items.push(Item {
                path,
                folder: entry.meta.is_none(),
                size: entry.meta.as_ref().map_or(0, |m| m.size),
                modified: entry
                    .meta
                    .as_ref()
                    .and_then(|m| m.last_modified.timestamp().try_into().ok()),
            });
            plan.push(entry)
        }
        self.progress
            .total
            .store(items.iter().map(|i| i.size).sum(), Ordering::Relaxed);
        let _ = self.plan.set(plan);
        Ok(items)
    }
}
impl Source for BucketSource {
    fn items(&self) -> Result<Vec<Item>, String> {
        self.runtime.block_on(self.collect()).map_err(|e| {
            let msg = e.to_string();
            let _ = self.error.set(msg.clone());
            msg
        })
    }
    fn open(&self, index: usize) -> io::Result<Box<dyn Read + Send>> {
        let file = self
            .plan
            .get()
            .and_then(|p| p.get(index))
            .and_then(|e| e.meta.clone())
            .ok_or(io::ErrorKind::NotFound)?;
        let store = self.store.clone();
        let (mut writer, reader) = tokio::io::duplex(1024 * 1024);
        let (tx, result) = oneshot::channel();
        self.runtime.spawn(async move {
            let outcome: io::Result<()> = async {
                let key: Key = file.location;
                let data = store
                    .get_opts(
                        &key,
                        object_store::GetOptions {
                            if_match: file.e_tag,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(io::Error::other)?;
                let mut stream = data.into_stream();
                let mut written = 0;
                while let Some(chunk) = stream.try_next().await.map_err(io::Error::other)? {
                    writer.write_all(&chunk).await?;
                    written += chunk.len() as u64;
                }
                if written != file.size {
                    return Err(io::Error::other(ui("gpui.s3Size")));
                }
                Ok(())
            }
            .await;
            drop(writer);
            let _ = tx.send(outcome.map_err(Error::Io));
        });
        Ok(Box::new(Reader {
            reader,
            result,
            runtime: self.runtime.clone(),
            eof: false,
            progress: self.progress.clone(),
        }))
    }
    fn finished(&self, ended: Ended) {
        match ended {
            Ended::Done => self.complete(Ok("dragged".into()), false),
            Ended::Cancelled => self.complete(Ok(String::new()), true),
            Ended::Failed(e) => self.complete(Err(e), false),
        }
    }
}
