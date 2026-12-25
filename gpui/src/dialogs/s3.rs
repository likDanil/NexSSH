use super::*;
use crate::{
    buckets::{self, Entry, Keys, Local, Profile, Store},
    layout::icon,
};
use anyhow::{Context as _, Result};
use gpui_component::{Sizable, tooltip::Tooltip};
use object_store::path::Path as Key;
use std::collections::HashMap;

#[derive(Clone)]
pub enum Page {
    Form,

    Folder,
    Forget,
    Delete(Key),
    Preview(Key),
}
#[derive(Default)]
pub(crate) struct State {
    pub input: Option<Entity<InputState>>,
    scroll: ScrollHandle,
    page: usize,
    selected: Option<Key>,
    pub dirty: bool,
    error: String,
    pub profile: Profile,
    pub(super) chosen: String,
    store: Option<Store>,
    pub(super) path: Key,
    rows: Vec<Entry>,
    busy: bool,
    pub(crate) status: String,
    preview: String,
    image: Option<Arc<Image>>,
    local: HashMap<(String, Key), Local>,
}
impl State {
    #[cfg(windows)]
    pub(crate) fn drag_entry(&self, key: &str) -> Option<(Store, Entry)> {
        if self.busy {
            return None;
        }
        Some((
            self.store.clone()?,
            self.rows.iter().find(|e| e.key.as_ref() == key)?.clone(),
        ))
    }
    pub(super) fn clear_status(&mut self) {
        self.status.clear()
    }
    pub(super) fn fields(&self, page: &Page, field: &mut impl FnMut(&str, &str, bool), en: bool) {
        let p = &self.profile;
        let tr = |ru, en_text| if en { en_text } else { ru };
        match page {
            Page::Form => {
                // Some older profiles have the provider hostname in the bucket field.
                // Suggest the corrected fields on edit only. Sending saved keys needs explicit opt-in.
                let misplaced = p.endpoint.is_empty()
                    && p.bucket.starts_with("s3.")
                    && p.bucket.ends_with(".storage.selcloud.ru");
                let endpoint = if misplaced {
                    format!("https://{}", p.bucket)
                } else {
                    p.endpoint.clone()
                };
                field(tr("Название", "Name"), &p.name, false);
                field(
                    tr("Бакет (необязательно)", "Bucket (optional)"),
                    if misplaced { "" } else { &p.bucket },
                    false,
                );
                field(tr("Регион", "Region"), &p.region, false);
                field("Endpoint (URL)", &endpoint, false);
                field("Access Key ID", "", true);
                field("Secret Access Key", "", true);
                field("Session Token", "", true);
                field(tr("Начальная папка", "Root prefix"), &p.prefix, false);
                field(tr("Группа", "Group"), &p.group, false);
                field(
                    tr("Бакет для ИИ (пусто — выкл.)", "AI bucket (blank = off)"),
                    &p.agent_bucket,
                    false,
                );
            }

            Page::Folder => field(tr("Имя папки", "Folder name"), "", false),
            _ => {}
        }
    }
    fn bucket_name(&self) -> &str {
        if self.profile.bucket.is_empty() {
            &self.chosen
        } else {
            &self.profile.bucket
        }
    }
    fn cached(&self, key: &Key) -> Option<&Local> {
        self.local.get(&(self.bucket_name().into(), key.clone()))
    }
}
enum Output {
    Saved(Vec<Profile>),
    Connected(Option<Store>, String, Key, Vec<Entry>),
    Loaded(Keys),
    Listed(Key, Vec<Entry>),
    Preview(Key, String, Option<Arc<Image>>),
    Opened(Key, Local),
    Synced(Key, object_store::UpdateVersion),
    Refresh,
    Done,
}
impl Client {
    pub(crate) fn show_s3(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.s3_form(
            Profile {
                region: "us-east-1".into(),
                ..Default::default()
            },
            w,
            cx,
        );
    }
    pub(crate) fn s3_form(&mut self, p: Profile, w: &mut Window, cx: &mut Context<Self>) {
        if self.s3.busy {
            return;
        }
        self.s3.profile = p.clone();
        self.s3.status.clear();
        self.dialog(Kind::S3(Page::Form), w, cx);
        if !p.id.is_empty() && !p.public {
            let core = self.core.clone();
            self.s3_task(w, cx, async move {
                let keys =
                    tokio::task::spawn_blocking(move || buckets::credentials(&core, &p)).await??;
                Ok(Output::Loaded(keys.context("Ключи не найдены")?))
            })
        }
    }
    pub(crate) fn move_buckets(&mut self, from: &str, to: &str) -> Result<()> {
        if !self.buckets.iter().any(|b| b.group == from) {
            return Ok(());
        }
        let mut updated = buckets::load(&self.core)?;
        for p in &mut updated {
            if p.group == from {
                p.group = to.into()
            }
        }
        buckets::persist(&self.core, &updated)?;
        self.buckets = updated;
        for tab in &mut self.tabs {
            if let Some(b) = tab.bucket.as_mut()
                && b.profile.group == from
            {
                b.profile.group = to.into()
            }
        }
        Ok(())
    }
    pub(crate) fn bucket_tab(
        &mut self,
        profile: Profile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionId {
        self.seq += 1;
        let id = u64::MAX - self.seq as u64;
        let input = cx.new(|cx| {
            InputState::new(w, cx).placeholder(self.tr("Поиск в папке", "Search folder"))
        });
        cx.subscribe(&input, move |v, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change)
                && let Some(b) = v
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id)
                    .and_then(|t| t.bucket.as_mut())
            {
                b.selected = None;
                b.page = 0;
                b.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        })
        .detach();
        self.tabs.push(Tab {
            interactive_agent: false,
            slot: getrandom::u64().expect("tab identifier"),
            pinned: false,
            panel: Default::default(),
            link: Default::default(),
            pending_target: None,
            local_shell: None,
            id,
            token: self.seq,
            title: profile.name.clone(),
            remote: false,
            server: None,
            bucket: Some(Box::new(State {
                profile,
                input: Some(input),
                ..Default::default()
            })),
            status: SessionStatus::Disconnected,
            term: Arc::new(Mutex::new(Terminal::with_scrollback(1, 1, 0))),
            log: VecDeque::new(),
            forwards: vec![],
        });
        id
    }
    pub(crate) fn open_bucket(
        &mut self,
        p: Profile,
        duplicate: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !duplicate
            && let Some(t) = self
                .tabs
                .iter()
                .find(|t| t.bucket.as_ref().is_some_and(|b| b.profile.id == p.id))
        {
            self.select(Some(t.id), w, cx);
            if self.bucket().store.is_none() {
                self.refresh_bucket(w, cx)
            }
            return;
        }
        let id = self.bucket_tab(p, w, cx);
        self.select(Some(id), w, cx);
        self.refresh_bucket(w, cx)
    }
    fn bucket(&self) -> &State {
        self.current()
            .and_then(|t| t.bucket.as_deref())
            .unwrap_or(&self.s3)
    }
    fn bucket_mut(&mut self, id: SessionId) -> Option<&mut State> {
        self.tabs
            .iter_mut()
            .find(|t| t.id == id)?
            .bucket
            .as_deref_mut()
    }
    fn s3_task(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        job: impl Future<Output = Result<Output>> + Send + 'static,
    ) {
        let config = matches!(
            self.modal.as_ref().map(|m| &m.kind),
            Some(Kind::S3(Page::Form | Page::Forget))
        );
        let id = if config { None } else { self.active };
        let state = if let Some(id) = id {
            let Some(b) = self.bucket_mut(id) else { return };
            b
        } else {
            &mut self.s3
        };
        if state.busy {
            return;
        }
        state.busy = true;
        state.status.clear();
        state.error.clear();
        if let Some(m) = self.modal.as_mut() {
            m.error.clear()
        }
        let task = self.runtime.spawn(job);
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
            let _ = view.update_in(cx, |v, w, cx| {
                cx.notify();
                let ok = v.tr("Готово", "Done");
                let Some(id) = id else {
                    v.s3.busy = false;
                    let visible = matches!(
                        v.modal.as_ref().map(|m| &m.kind),
                        Some(Kind::S3(Page::Form | Page::Forget))
                    );
                    match result {
                        Err(e) => {
                            if visible {
                                v.modal.as_mut().unwrap().error = format!("{e:#}")
                            } else {
                                v.notice = e.to_string()
                            }
                        }
                        Ok(Output::Loaded(keys)) => {
                            if visible
                                && let Some(m) = v.modal.as_mut()
                                && matches!(m.kind, Kind::S3(Page::Form))
                            {
                                for (i, key) in [&keys.0, &keys.1, &keys.2].iter().enumerate() {
                                    m.fields[4 + i].1.update(cx, |field, cx| {
                                        field.set_value(key.to_string(), w, cx)
                                    });
                                }
                            }
                        }
                        Ok(Output::Saved(profiles)) => {
                            let old = &v.s3.profile.id;
                            let changed = profiles.iter().find(|p| &p.id == old);
                            let mut closed = vec![];
                            for t in &mut v.tabs {
                                if let Some(b) = &mut t.bucket
                                    && &b.profile.id == old
                                {
                                    if let Some(p) = changed
                                        && p.bucket == b.profile.bucket
                                        && p.endpoint == b.profile.endpoint
                                        && p.prefix == b.profile.prefix
                                        && p.revision == b.profile.revision
                                        && p.public == b.profile.public
                                        && p.region == b.profile.region
                                        && p.virtual_host == b.profile.virtual_host
                                    {
                                        b.profile = p.clone();
                                        t.title = p.name.clone()
                                    } else {
                                        closed.push(t.id)
                                    }
                                }
                            }
                            v.buckets = profiles;
                            v.servers = v.core.store.snapshot();
                            for id in closed {
                                v.finish_close(id, w, cx)
                            }
                            if visible {
                                v.dismiss(w, cx)
                            }
                        }
                        Ok(_) => {
                            v.s3.status = v
                                .tr("Подключение установлено", "Connection successful")
                                .into()
                        }
                    }
                    return;
                };
                let visible = v.active == Some(id) && v.modal.is_none();
                let Some(tab) = v.tabs.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                let Some(b) = tab.bucket.as_deref_mut() else {
                    return;
                };
                b.busy = false;
                match result {
                    Err(e) => {
                        b.error = format!("{e:#}");
                        if b.store.is_none() {
                            tab.status = SessionStatus::Disconnected
                        }
                    }
                    Ok(Output::Connected(store, chosen, path, rows)) => {
                        if visible {
                            v.file_request = v.file_request.wrapping_add(1)
                        }
                        b.chosen = chosen;
                        b.selected = None;
                        b.page = 0;
                        b.scroll = ScrollHandle::new();
                        if let Some(input) = &b.input {
                            input.update(cx, |i, cx| i.set_value("", w, cx))
                        }

                        tab.status = SessionStatus::Connected;
                        b.store = store;
                        b.path = path;
                        b.rows = rows
                    }
                    Ok(Output::Listed(path, rows)) => {
                        if visible {
                            v.file_request = v.file_request.wrapping_add(1)
                        }
                        if path != b.path {
                            b.selected = None;
                            b.page = 0;
                            b.scroll = ScrollHandle::new();
                            if let Some(input) = &b.input {
                                input.update(cx, |i, cx| i.set_value("", w, cx))
                            }
                        }
                        b.path = path;
                        b.rows = rows;
                        b.dirty = false;
                        b.page = b.page.min(b.rows.len().saturating_sub(1) / 100)
                    }
                    Ok(Output::Preview(key, text, image)) if visible => {
                        b.image = image;
                        b.preview = text;
                        v.dialog(Kind::S3(Page::Preview(key)), w, cx)
                    }
                    Ok(Output::Opened(key, file)) => {
                        b.local.insert((b.bucket_name().into(), key), file);
                        b.status = if b.profile.writable() {
                            if v.english {
                                "Save in the editor, then upload changes with ↑"
                            } else {
                                "После сохранения отправьте изменения кнопкой ↑ у файла"
                            }
                        } else if v.english {
                            "Opened a local copy"
                        } else {
                            "Открыта локальная копия"
                        }
                        .into()
                    }
                    Ok(Output::Synced(key, ver)) => {
                        if let Some(local) = b.local.get_mut(&(b.bucket_name().into(), key)) {
                            local.version = ver
                        }
                        b.status = ok.into();
                        b.dirty = true;
                        if visible {
                            v.refresh_bucket(w, cx)
                        }
                    }
                    Ok(Output::Refresh) => {
                        b.dirty = true;
                        if visible {
                            v.refresh_bucket(w, cx)
                        } else {
                            b.status = ok.into()
                        }
                    }
                    Ok(_) => b.status = ok.into(),
                }
            });
        })
        .detach();
        cx.notify()
    }
    pub(crate) fn refresh_bucket(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bucket().busy {
            return;
        }
        if self.bucket().store.is_some() {
            return self.s3_list(self.bucket().path.clone(), w, cx);
        }
        self.s3_browse(String::new(), w, cx)
    }
    pub(super) fn duplicate_bucket(
        &mut self,
        p: Profile,
        chosen: String,
        path: Key,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.bucket_tab(p, w, cx);
        self.select(Some(id), w, cx);
        self.browse_path(chosen, Some(path), w, cx);
    }
    fn s3_browse(&mut self, chosen: String, w: &mut Window, cx: &mut Context<Self>) {
        self.browse_path(chosen, None, w, cx)
    }
    fn browse_path(
        &mut self,
        chosen: String,
        requested: Option<Key>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bucket().busy {
            return;
        }
        let mut p = self.bucket().profile.clone();
        let core = self.core.clone();
        if let Some(t) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) {
            t.status = SessionStatus::Connecting
        }
        self.s3_task(w, cx, async move {
            if p.endpoint.is_empty() {
                anyhow::bail!(
                    "Укажите Endpoint (URL) в настройках S3. Имя бакета можно оставить пустым."
                )
            }
            let keys = buckets::credentials(&core, &p)?;
            if p.bucket.is_empty() {
                if chosen.is_empty() {
                    let rows = p.list_buckets(keys.as_ref()).await?;
                    return Ok(Output::Connected(None, String::new(), Key::default(), rows));
                }
                p.bucket = chosen.clone();
            }
            let store = p.client(keys.as_ref())?;
            let root = Key::parse(&p.prefix)?;
            let path = requested
                .filter(|k| k.prefix_matches(&root))
                .unwrap_or(root);
            let rows = buckets::list(store.as_ref(), &path).await?;
            Ok(Output::Connected(Some(store), chosen, path, rows))
        })
    }
    fn s3_list(&mut self, path: Key, w: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.bucket().store.clone() else {
            return;
        };
        self.s3_task(w, cx, async move {
            let rows = buckets::list(store.as_ref(), &path).await?;
            Ok(Output::Listed(path, rows))
        })
    }
    fn s3_save(&mut self, test: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.modal.as_ref() else { return };
        let val = |i: usize| m.fields[i].1.read(cx).value().trim().to_owned();
        let prev = self.s3.profile.clone();
        let [virtual_host, public, readonly] = m.search_flags;
        let mut p = Profile {
            id: prev.id.clone(),
            revision: prev.revision.clone(),
            agent_bucket: val(9),
            group: val(8),
            name: val(0),
            bucket: val(1),
            region: val(2),
            endpoint: val(3),
            prefix: val(7).trim_matches('/').into(),
            virtual_host,
            public,
            readonly,
            http: m.remember,
        };
        p.normalize();
        let reuse = m.s3_reuse;
        let keys = Keys(val(4).into(), val(5).into(), val(6).into());
        let core = self.core.clone();
        self.s3_task(w, cx, async move {
            let saved = if !prev.id.is_empty() && !prev.public && !public {
                buckets::credentials(&core, &prev).ok().flatten()
            } else {
                None
            };
            let unchanged = saved
                .as_ref()
                .is_some_and(|k| k.0 == keys.0 && k.1 == keys.1 && k.2 == keys.2);
            if !public
                && prev.endpoint.trim_end_matches('/') != p.endpoint
                && saved
                    .as_ref()
                    .is_some_and(|k| k.1 == keys.1 || (!k.2.is_empty() && k.2 == keys.2))
                && !reuse
            {
                anyhow::bail!(
                    "Адрес изменился. Подтвердите использование сохранённых ключей для нового URL."
                );
            }
            let fresh = !public && (!unchanged || prev.account() != p.account());
            let keys = (!public).then_some(keys);
            p.validate(keys.as_ref())?;
            if test {
                if p.bucket.is_empty() {
                    p.list_buckets(keys.as_ref()).await?;
                } else {
                    let store = p.client(keys.as_ref())?;
                    buckets::list(store.as_ref(), &Key::parse(&p.prefix)?).await?;
                }
                return Ok(Output::Done);
            }
            if !p.group.is_empty() {
                let mut groups = core.store.snapshot().groups;
                if !groups.contains(&p.group) {
                    groups.push(p.group.clone());
                    core.store.set_groups(groups)?
                }
            }
            Ok(Output::Saved(buckets::change(
                &core,
                (!prev.id.is_empty()).then_some(&prev),
                Some(p),
                keys.as_ref().filter(|_| fresh),
            )?))
        })
    }
    pub(super) fn s3_submit(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.s3.busy {
            return;
        }
        match page {
            Page::Form => self.s3_save(false, w, cx),
            Page::Folder => {
                let path = self.bucket().path.clone();
                let m = self.modal.as_mut().unwrap();
                let name = m.fields[0].1.read(cx).value();
                match buckets::join(&path, &name) {
                    Ok(k) => {
                        self.modal = None;
                        w.focus(&self.focus);
                        self.s3_list(k, w, cx)
                    }
                    Err(e) => m.error = e.to_string(),
                }
            }
            Page::Forget => {
                let core = self.core.clone();
                let prev = self.s3.profile.clone();
                self.s3_task(w, cx, async move {
                    Ok(Output::Saved(buckets::change(
                        &core,
                        Some(&prev),
                        None,
                        None,
                    )?))
                })
            }
            Page::Delete(key) if self.bucket().profile.writable() => {
                let Some(store) = self.bucket().store.clone() else {
                    return;
                };
                self.modal = None;
                w.focus(&self.focus);
                self.s3_task(w, cx, async move {
                    store.delete(&key).await?;
                    Ok(Output::Refresh)
                })
            }
            _ => {}
        }
    }
    #[cfg(windows)]
    pub(crate) fn s3_drop(
        &mut self,
        dir: String,
        paths: Vec<std::path::PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = self.bucket();
        let Some(store) = s.store.clone() else { return };
        if s.busy || !s.profile.writable() {
            return;
        }
        let dir = if s.path.as_ref() == dir {
            s.path.clone()
        } else if let Some(e) = s
            .rows
            .iter()
            .find(|e| e.meta.is_none() && e.key.as_ref() == dir)
        {
            e.key.clone()
        } else {
            return;
        };
        self.s3_task(w, cx, async move {
            buckets::upload_paths(store.as_ref(), dir, paths).await?;
            Ok(Output::Refresh)
        })
    }
    fn s3_upload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.bucket().profile.writable() {
            return;
        }
        let Some(store) = self.bucket().store.clone() else {
            return;
        };
        let dir = self.bucket().path.clone();
        self.s3_task(w, cx, async move {
            let Some(files) = rfd::AsyncFileDialog::new().pick_files().await else {
                return Ok(Output::Done);
            };
            buckets::upload_paths(
                store.as_ref(),
                dir,
                files.into_iter().map(|f| f.path().to_owned()).collect(),
            )
            .await?;
            Ok(Output::Refresh)
        })
    }
    pub(crate) fn s3_enter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.bucket().selected.clone() {
            let action = if self.options.text("filesDoubleClick") == "edit" {
                "edit"
            } else {
                "download"
            };
            self.s3_file(key, action, w, cx)
        } else {
            self.refresh_bucket(w, cx)
        }
    }
    fn s3_file(&mut self, key: Key, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.bucket().store.clone() else {
            return;
        };
        let local = self
            .bucket()
            .cached(&key)
            .map(|l| (l.path.clone(), l.version.clone()));
        let settings = self.options.value.clone();
        let edits = self.core.data_dir.join("s3-edits");
        let size = self
            .bucket()
            .rows
            .iter()
            .find(|r| r.key == key)
            .and_then(|r| r.meta.as_ref())
            .map(|m| m.size);
        match action {
            "eye" => self.s3_task(w, cx, async move {
                if size == Some(0) {
                    return Ok(Output::Preview(key, "0 B".into(), None));
                }
                let is_image =
                    key.filename()
                        .and_then(|n| n.rsplit_once('.'))
                        .is_some_and(|(_, ext)| {
                            matches!(
                                ext.to_ascii_lowercase().as_str(),
                                "png" | "jpg" | "jpeg" | "webp"
                            )
                        });
                if is_image {
                    let data = store.get(&key).await?;
                    anyhow::ensure!(
                        data.meta.size <= 16 * 1024 * 1024,
                        "Для изображения больше 16 МиБ используйте внешнюю программу"
                    );
                    let bytes = data.bytes().await?;
                    let (text, image) =
                        tokio::task::spawn_blocking(move || thumbnail(&bytes)).await??;
                    return Ok(Output::Preview(key, text, Some(image)));
                }
                let data = store
                    .get_opts(
                        &key,
                        object_store::GetOptions {
                            range: Some((0..65536).into()),
                            ..Default::default()
                        },
                    )
                    .await?;
                let truncated = data.meta.size > 65536;
                let bytes = data.bytes().await?;
                let text = if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
                    bytes
                        .chunks(16)
                        .take(256)
                        .enumerate()
                        .map(|(i, b)| format!("{:08x}   {:02x?}\n", i * 16, b))
                        .collect()
                } else {
                    format!(
                        "{}{}",
                        String::from_utf8_lossy(&bytes),
                        if truncated { "\n…" } else { "" }
                    )
                };
                Ok(Output::Preview(key, text, None))
            }),
            "download" => self.s3_task(w, cx, async move {
                let name = buckets::filename(&key).unwrap_or("object.bin");
                if let Some(dest) = rfd::AsyncFileDialog::new()
                    .set_file_name(name)
                    .save_file()
                    .await
                {
                    buckets::download(store.as_ref(), &key, dest.path()).await?;
                }
                Ok(Output::Done)
            }),
            "edit" => self.s3_task(w, cx, async move {
                if let Some((path, _)) = local
                    && path.exists()
                {
                    tokio::task::spawn_blocking(move || editor::launch(&settings, &path)).await??;
                    return Ok(Output::Done);
                }
                std::fs::create_dir_all(&edits)?;
                let dir = tempfile::tempdir_in(edits)?;
                let path = dir.path().join(buckets::filename(&key)?);
                let version = buckets::download(store.as_ref(), &key, &path).await?;
                let local = Local::new(dir, path.clone(), version)?;
                let open = path.clone();
                tokio::task::spawn_blocking(move || editor::launch(&settings, &open)).await??;
                Ok(Output::Opened(key, local))
            }),
            "upload" if self.bucket().profile.writable() => self.s3_task(w, cx, async move {
                let (path, version) = local.context("Нет локальной копии")?;
                let new = buckets::upload(store.as_ref(), &key, &path, Some(version)).await?;
                Ok(Output::Synced(key, new))
            }),
            "trash" => self.dialog(Kind::S3(Page::Delete(key)), w, cx),
            "copy" => cx.write_to_clipboard(ClipboardItem::new_string(format!(
                "s3://{}/{}",
                self.bucket().bucket_name(),
                key
            ))),
            _ => {}
        }
    }
}

impl Client {
    pub(super) fn bucket_panel(&self, m: &Modal, page: &Page, cx: &mut Context<Self>) -> Div {
        let s = if matches!(page, Page::Form | Page::Forget) {
            &self.s3
        } else {
            self.bucket()
        };
        let p = &s.profile;
        let muted = self.c("text-2");

        let title = match page {
            Page::Form if p.id.is_empty() => self.tr("Добавить S3-бакет", "Add S3 bucket"),
            Page::Form => self.tr("Настройки бакета", "Bucket settings"),

            Page::Forget => self.tr("Удалить подключение?", "Remove connection?"),
            Page::Delete(_) => self.tr("Удалить объект из бакета?", "Delete object from bucket?"),
            Page::Folder => self.tr("Новая папка", "New folder"),
            Page::Preview(_) => self.tr("Просмотр", "Preview"),
        };
        let head = row()
            .gap_2()
            .flex_shrink_0()
            .child(icon("globe"))
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .child(self.btn("close-s3", "x", "", cx, |v, w, cx| v.dismiss(w, cx)));
        let mut body = div()
            .id("bucket-body")
            .overflow_y_scroll()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .track_scroll(&m.scroll);
        let mut foot = row().flex_shrink_0().gap_2();
        let spacer = div().flex_1();
        let field = |i: usize| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(m.fields[i].0.clone()),
                )
                .child(Input::new(&m.fields[i].1))
        };
        let hint = |t: &str| {
            div()
                .text_color(muted)
                .text_size(px(12.))
                .flex_shrink_0()
                .child(t.to_owned())
        };
        let secret = |i: usize, cx: &mut Context<Self>| {
            let show = m.s3_reveal[i - 4];
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(hint(&m.fields[i].0))
                .child(
                    row()
                        .gap_1()
                        .child(div().min_w_0().flex_1().child(Input::new(&m.fields[i].1)))
                        .child(self.btn(
                            format!("s3-eye-{i}"),
                            if show { "eyeOff" } else { "eye" },
                            "",
                            cx,
                            move |v, w, cx| {
                                let m = v.modal.as_mut().unwrap();
                                m.s3_reveal[i - 4] = !show;
                                m.fields[i]
                                    .1
                                    .update(cx, |field, cx| field.set_masked(show, w, cx));
                            },
                        )),
                )
        };
        let cancel = self.btn(
            "s3-cancel",
            "",
            self.tr("Отмена", "Cancel"),
            cx,
            |v, w, cx| v.dismiss(w, cx),
        );
        let primary = |label: &str, cx: &mut Context<Self>| {
            self.btn("submit", "", label, cx, |v, w, cx| v.submit(w, cx))
                .bg(self.c("primary"))
                .text_color(self.c("primary-text"))
        };
        match page {
            Page::Form => {
                body=body.child(row().flex_shrink_0().gap_3().child(field(0)).child(field(1)))
            .child(row().flex_shrink_0().gap_3().child(field(2)).child(field(3)))
            .child(hint(self.tr("Укажите адрес сервиса. Оставьте бакет пустым, чтобы увидеть список бакетов.","Enter the service URL. Leave the bucket blank to list available buckets.")));
                body = body.child(
                    row()
                        .flex_shrink_0()
                        .gap_3()
                        .child(hint(self.tr("Группа", "Group")).flex_1())
                        .child(self.suggestions(
                            m,
                            8,
                            self.servers.groups.clone(),
                            div().w(px(300.)).child(Input::new(&m.fields[8].1)),
                            cx,
                        )),
                );
                if !m.search_flags[1] {
                    body = body
                        .child(
                            row()
                                .flex_shrink_0()
                                .gap_3()
                                .child(secret(4, cx))
                                .child(secret(5, cx)),
                        )
                        .child(hint(if p.id.is_empty() {
                            self.tr(
                                "Ключи сохраняются в системном хранилище паролей.",
                                "Keys are stored in the system keychain.",
                            )
                        } else {
                            self.tr(
                                "Нажмите на глаз рядом с полем, чтобы посмотреть сохранённый ключ.",
                                "Use the eye button to view a saved key.",
                            )
                        }));
                }
                if !p.id.is_empty()
                    && !p.public
                    && !m.search_flags[1]
                    && p.endpoint != m.fields[3].1.read(cx).value().trim()
                {
                    body = body.child(
                        row()
                            .flex_shrink_0()
                            .justify_between()
                            .child(hint(self.tr(
                                "Использовать сохранённые ключи для нового URL",
                                "Use saved keys for the new URL",
                            )))
                            .child(self.switch("s3-reuse", m.s3_reuse, cx, |v| {
                                let m = v.modal.as_mut().unwrap();
                                m.s3_reuse = !m.s3_reuse
                            })),
                    );
                }
                body = body.child(self.btn(
                    "advanced",
                    if m.page == 0 {
                        "chevronRight"
                    } else {
                        "chevronDown"
                    },
                    self.tr("Дополнительные настройки", "Advanced settings"),
                    cx,
                    |v, _, _| {
                        let m = v.modal.as_mut().unwrap();
                        m.page = 1 - m.page
                    },
                ));
                if m.page == 1 {
                    body = body.child(
                        row()
                            .flex_shrink_0()
                            .gap_3()
                            .child(field(7))
                            .child(field(9))
                            .when(!m.search_flags[1], |r| r.child(secret(6, cx))),
                    );
                    for (i, label) in [
                        self.tr(
                            "Бакет в домене (Virtual-hosted style)",
                            "Virtual-hosted style",
                        ),
                        self.tr("Публичный доступ без ключей", "Anonymous public access"),
                        self.tr("Только чтение", "Read only"),
                        self.tr("Разрешить HTTP без шифрования", "Allow unencrypted HTTP"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i == 2 && m.search_flags[1] {
                            continue;
                        }
                        body = body.child(
                            row()
                                .flex_shrink_0()
                                .h(px(27.))
                                .justify_between()
                                .child(label)
                                .child(self.switch(
                                    format!("s3-flag{i}"),
                                    if i == 3 {
                                        m.remember
                                    } else {
                                        m.search_flags[i]
                                    },
                                    cx,
                                    move |v| {
                                        let m = v.modal.as_mut().unwrap();
                                        if i == 3 {
                                            m.remember = !m.remember
                                        } else {
                                            m.search_flags[i] = !m.search_flags[i]
                                        }
                                    },
                                )),
                        );
                    }
                }
                foot = foot
                    .when(!p.id.is_empty(), |r| {
                        r.child(
                            self.btn("forget", "trash", "", cx, |v, w, cx| {
                                v.dialog(Kind::S3(Page::Forget), w, cx)
                            })
                            .text_color(self.c("red")),
                        )
                    })
                    .child(cancel)
                    .child(spacer)
                    .child(self.btn(
                        "test-s3",
                        "refresh",
                        self.tr("Проверить подключение", "Test connection"),
                        cx,
                        |v, w, cx| v.s3_save(true, w, cx),
                    ))
                    .child(primary(self.tr("Сохранить", "Save"), cx));
            }
            Page::Preview(key) => {
                body = body
                    .child(hint(key.as_ref()))
                    .when_some(s.image.clone(), |r, image| {
                        r.child(
                            img(image)
                                .w_full()
                                .h(px(self.viewport_height * 0.49))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        div()
                            .font_family("JetBrains Mono")
                            .text_size(px(12.))
                            .flex_shrink_0()
                            .child(s.preview.clone()),
                    );
                let k = key.clone();
                foot = foot.child(cancel).child(spacer).child(self.btn(
                    "open-s3",
                    "external",
                    self.tr("Открыть в программе", "Open in editor"),
                    cx,
                    move |v, w, cx| v.s3_file(k.clone(), "edit", w, cx),
                ));
            }
            Page::Folder => {
                body = body.child(row().child(field(0))).child(hint(self.tr(
                    "Папка появится в бакете после загрузки первого файла.",
                    "The folder will appear after you upload its first file.",
                )));
                foot = foot
                    .child(cancel)
                    .child(spacer)
                    .child(primary(self.tr("Перейти", "Go"), cx));
            }
            Page::Delete(_) | Page::Forget => {
                body = body.child(if let Page::Delete(k) = page {
                    format!("s3://{}/{k}", s.bucket_name())
                } else {
                    format!(
                        "{} · {}",
                        p.name,
                        self.tr(
                            "Бакет и файлы останутся в хранилище.",
                            "The bucket and files will remain in storage."
                        )
                    )
                });
                foot = foot
                    .child(cancel)
                    .child(spacer)
                    .child(primary(self.tr("Удалить", "Remove"), cx));
            }
        }
        let busy = s.busy;
        let wide = matches!(page, Page::Preview(_));
        let mut panel = self
            .panel(if wide { 940. } else { 610. })
            .relative()
            .max_h(relative(0.9))
            .p(px(20.))
            .gap_3()
            .child(head)
            .child(body.when(wide, |r| r.h(px(self.viewport_height * 0.62))));
        if busy {
            panel = panel.child(hint(self.tr("Выполняется…", "Working…")))
        } else if !m.error.is_empty() {
            panel = panel.child(
                div()
                    .text_color(self.c("red"))
                    .child(m.error.chars().take(320).collect::<String>()),
            )
        } else if !s.status.is_empty() {
            panel = panel.child(hint(&s.status))
        }
        self.backdrop(cx).pt_0().items_center().child(
            panel
                .child(foot)
                .when(busy, |r| r.child(div().absolute().inset_0().occlude())),
        )
    }
}

impl Client {
    pub(crate) fn bucket_view(&self, s: &State, cx: &mut Context<Self>) -> Div {
        let p = &s.profile;
        let input = s.input.as_ref().unwrap();
        let muted = self.c("text-2");
        let hint = |t: &str| {
            div()
                .text_color(muted)
                .text_size(px(12.))
                .flex_shrink_0()
                .child(t.to_owned())
        };
        let mut body = div()
            .id("bucket-body")
            .track_scroll(&s.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_1();
        let mut foot = row().flex_shrink_0().gap_2();
        let spacer = div().flex_1();
        let catalog = p.bucket.is_empty() && s.chosen.is_empty();
        let path = s.path.to_string();
        let up = Key::parse(path.rsplit_once('/').map_or("", |v| v.0)).unwrap_or_default();
        let root = Key::parse(&p.prefix).unwrap_or_default();
        let mut tools = row()
            .flex_shrink_0()
            .gap_2()
            .child(icon("globe"))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.name.clone())
                    .max_w(px(190.))
                    .truncate(),
            )
            .when(!p.writable(), |r| {
                r.child(
                    hint(self.tr("Только чтение", "Read only"))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(self.c("hover")),
                )
            })
            .when(!s.chosen.is_empty(), |r| {
                r.child(self.btn(
                    "s3-root",
                    "globe",
                    self.tr("Все бакеты", "All buckets"),
                    cx,
                    |v, w, cx| v.s3_browse(String::new(), w, cx),
                ))
            })
            .when(s.store.is_some() && s.path != root, |r| {
                r.child(self.btn("up", "arrowUp", "", cx, move |v, w, cx| {
                    v.s3_list(up.clone(), w, cx)
                }))
            })
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(muted)
                    .child(if catalog {
                        p.label()
                    } else {
                        format!("s3://{}/{path}", s.bucket_name())
                    }),
            )
            .when(
                self.integration.hidden && self.command_text().is_some(),
                |r| {
                    r.child(self.btn(
                        "s3-commands",
                        "terminal",
                        self.tr("Команды ИИ", "AI commands"),
                        cx,
                        |v, _, _| {
                            v.integration.hidden = false;
                            v.commands_collapsed = false
                        },
                    ))
                },
            )
            .child(self.btn("reload", "refresh", "", cx, |v, w, cx| {
                v.refresh_bucket(w, cx)
            }));
        if p.writable() && s.store.is_some() {
            tools = tools
                .child(self.btn("folder", "folderPlus", "", cx, |v, w, cx| {
                    v.dialog(Kind::S3(Page::Folder), w, cx)
                }))
                .child(
                    self.btn(
                        "upload",
                        "upload",
                        self.tr("Загрузить", "Upload"),
                        cx,
                        |v, w, cx| v.s3_upload(w, cx),
                    )
                    .bg(self.c("active")),
                );
        }
        let query = input.read(cx).value().to_lowercase();
        let filtered: Vec<_> = s
            .rows
            .iter()
            .filter(|e| {
                e.key
                    .filename()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
            })
            .collect();
        let count = filtered.len();
        let controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_shrink_0()
            .child(tools)
            .child(
                row()
                    .flex_shrink_0()
                    .gap_2()
                    .child(icon("search"))
                    .child(div().flex_1().child(Input::new(input).small()))
                    .child(hint(&format!("{} / {}", count, s.rows.len()))),
            );
        if count == 0 && catalog && s.error.is_empty() && !s.busy {
            body = body.child(hint(
                self.tr("Нет доступных бакетов", "No available buckets"),
            ))
        }
        if count == 0 && !s.busy && s.store.is_some() {
            body = body.child(hint(self.tr("Здесь нет файлов", "No files here")).py_4())
        }
        for (i, e) in filtered
            .into_iter()
            .skip(s.page * 100)
            .take(100)
            .enumerate()
        {
            let dir = e.meta.is_none();
            let k = e.key.clone();
            let action = if self.options.text("filesDoubleClick") == "edit" {
                "edit"
            } else {
                "download"
            };
            #[cfg(windows)]
            let drag_key = k.to_string();
            let mut line = row()
                .flex_shrink_0()
                .rounded_md()
                .px_1()
                .gap_2()
                .h(px(33.))
                .hover(|r| r.bg(self.c("hover")))
                .when(s.selected.as_ref() == Some(&k), |r| r.bg(self.c("active")))
                .child(
                    row()
                        .id(SharedString::from(format!("s3-key-{i}")))
                        .map(|r| {
                            #[cfg(windows)]
                            let r = r.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, _| {
                                    if !catalog {
                                        v.drag.origin =
                                            v.active.map(|id| (e.position, id, drag_key.clone()))
                                    }
                                }),
                            );
                            r
                        })
                        .min_w_0()
                        .flex_1()
                        .h_full()
                        .pl(px(10.))
                        .gap(px(9.))
                        .cursor_pointer()
                        .child(
                            icon(if catalog {
                                "globe"
                            } else if dir {
                                "folder"
                            } else {
                                "file"
                            })
                            .size(px(15.)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(k.filename().unwrap_or("").to_string()),
                        )
                        .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                            if catalog {
                                v.s3_browse(k.to_string(), w, cx)
                            } else if dir {
                                v.s3_list(k.clone(), w, cx)
                            } else if e.click_count() >= 2 {
                                v.s3_file(k.clone(), action, w, cx)
                            } else if let Some(b) = v.active.and_then(|id| v.bucket_mut(id)) {
                                b.selected = Some(k.clone());
                                w.focus(&v.focus);
                                cx.notify()
                            }
                        })),
                );
            #[cfg(windows)]
            if dir && !catalog && p.writable() {
                line = line
                    .relative()
                    .children(self.drop_area(s.busy, e.key.to_string(), true))
            }
            if let Some(meta) = &e.meta {
                let bytes = meta.size;
                let size = if bytes < 1024 {
                    format!("{bytes} B")
                } else if bytes < 1048576 {
                    format!("{:.1} KiB", bytes as f64 / 1024.)
                } else {
                    format!("{:.1} MiB", bytes as f64 / 1048576.)
                };
                line = line
                    .child(hint(&size))
                    .when(self.viewport_width > 790., |r| {
                        r.child(
                            hint(
                                &meta
                                    .last_modified
                                    .with_timezone(&chrono::Local)
                                    .format("%d.%m.%Y %H:%M")
                                    .to_string(),
                            )
                            .mx_2(),
                        )
                    });
                for (a, tip) in [
                    ("eye", self.tr("Просмотр", "Preview")),
                    ("edit", self.tr("Открыть в программе", "Open in editor")),
                    ("download", self.tr("Скачать", "Download")),
                    ("copy", self.tr("Копировать S3 URI", "Copy S3 URI")),
                    ("upload", self.tr("Отправить изменения", "Upload changes")),
                    ("trash", self.tr("Удалить", "Delete")),
                ] {
                    if (a == "trash" || a == "upload") && !p.writable()
                        || a == "upload" && s.cached(&e.key).is_none()
                    {
                        continue;
                    }
                    let key = e.key.clone();
                    line = line.child(
                        self.btn(format!("{a}{i}"), a, "", cx, move |v, w, cx| {
                            v.s3_file(key.clone(), a, w, cx)
                        })
                        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx)),
                    );
                }
            }
            body = body.child(line);
        }
        foot = foot
            .child(hint(&format!("{} · {}", p.name, p.region)))
            .child(spacer);
        if count > 100 {
            for (label, n) in [
                ("‹", s.page.saturating_sub(1)),
                ("›", (s.page + 1).min((count - 1) / 100)),
            ] {
                foot =
                    foot.child(
                        self.btn(format!("page{label}"), "", label, cx, move |v, _, _| {
                            let Some(s) = v.active.and_then(|id| v.bucket_mut(id)) else {
                                return;
                            };
                            s.page = n;
                            s.scroll = ScrollHandle::new()
                        }),
                    );
            }
            foot = foot.child(format!("{} / {}", s.page + 1, count.div_ceil(100)));
        }

        let mut pane = div()
            .size_full()
            .p_4()
            .gap_3()
            .flex()
            .flex_col()
            .child(controls);
        #[cfg(windows)]
        if p.writable() && s.store.is_some() {
            pane = pane
                .relative()
                .children(self.drop_area(s.busy, s.path.to_string(), false))
        }
        if !s.error.is_empty() {
            pane = pane.child(
                div()
                    .text_color(self.c("red"))
                    .child(s.error.chars().take(380).collect::<String>()),
            )
        }
        if s.store.is_none()
            && !s.busy
            && self
                .current()
                .is_some_and(|t| t.status != SessionStatus::Connected)
        {
            body = body.child(self.btn(
                "s3-open",
                "refresh",
                self.tr("Подключиться", "Connect"),
                cx,
                |v, w, cx| v.refresh_bucket(w, cx),
            ));
        }
        let profile = p.clone();
        foot = foot
            .child(hint(if s.busy {
                self.tr("Выполняется…", "Working…")
            } else {
                &s.status
            }))
            .child(self.btn("s3-edit", "settings", "", cx, move |v, w, cx| {
                v.s3_form(profile.clone(), w, cx)
            }));
        pane.child(body).child(foot)
    }
}

fn thumbnail(bytes: &[u8]) -> Result<(String, Arc<Image>)> {
    let (size, data) = buckets::thumbnail(bytes)?;
    Ok((
        size,
        Arc::new(Image::from_bytes(gpui::ImageFormat::Png, data)),
    ))
}
