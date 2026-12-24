//! S3 profiles contain no credentials. Each keychain entry is bound to its destination.
use crate::Core;
use anyhow::{Context, Result, ensure};
use futures_util::TryStreamExt;
use object_store::{
    ObjectStore, PutMode, UpdateVersion, WriteMultipart, aws::AmazonS3Builder, path::Path as Key,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

pub type Store = Arc<dyn ObjectStore>;
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub group: String,
    pub name: String,
    pub bucket: String,
    #[serde(default)]
    pub agent_bucket: String,
    pub region: String,
    pub endpoint: String,
    pub prefix: String,
    pub virtual_host: bool,
    pub public: bool,
    pub readonly: bool,
    pub http: bool,
}
pub struct Keys(
    pub Zeroizing<String>,
    pub Zeroizing<String>,
    pub Zeroizing<String>,
);
impl Profile {
    pub fn matches(&self, q: &str) -> bool {
        format!(
            "{} s3://{} {} {}",
            self.name, self.bucket, self.group, self.endpoint
        )
        .to_lowercase()
        .contains(q)
    }
    pub fn label(&self) -> String {
        if self.bucket.is_empty() {
            self.endpoint
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .to_owned()
        } else {
            format!("s3://{}", self.bucket)
        }
    }
    pub fn normalize(&mut self) {
        if !self.endpoint.is_empty() && !self.endpoint.contains("://") {
            self.endpoint = format!("https://{}", self.endpoint)
        }
        self.endpoint = self.endpoint.trim_end_matches('/').to_owned();
        if self.name.is_empty() {
            self.name = if self.bucket.is_empty() {
                self.label()
            } else {
                self.bucket.clone()
            }
        }
    }
    pub fn tag(&self) -> String {
        format!("s3:{}", self.id)
    }

    pub(super) fn account(&self) -> String {
        use sha2::{Digest, Sha256};
        let identity = (
            &self.id,
            &self.revision,
            &self.bucket,
            &self.region,
            &self.endpoint,
            self.virtual_host,
        );
        format!(
            "s3:{:x}",
            Sha256::digest(serde_json::to_vec(&identity).unwrap())
        )
    }
    fn service(&self, keys: Option<&Keys>) -> Result<url::Url> {
        ensure!(
            !self.endpoint.is_empty(),
            "Укажите Endpoint (URL) сервиса S3, например https://s3.ru-6.storage.selcloud.ru"
        );
        let u =
            url::Url::parse(&self.endpoint).context("Endpoint (URL): https://s3.example.com")?;
        ensure!(
            matches!(u.scheme(), "https" | "http")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none(),
            "Укажите URL сервиса без ключей и параметров"
        );
        ensure!(
            u.scheme() == "https" || self.http,
            "HTTP отключён. Используйте HTTPS или разрешите HTTP в дополнительных настройках"
        );
        ensure!(
            !self.region.is_empty()
                && self
                    .region
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "Укажите регион, например ru-6"
        );
        Key::parse(&self.prefix)?;
        if !self.public {
            let Keys(id, secret, token) =
                keys.context("Введите Access Key ID и Secret Access Key")?;
            ensure!(
                !id.is_empty()
                    && !secret.is_empty()
                    && id.bytes().all(|b| b.is_ascii_graphic())
                    && token.bytes().all(|b| b.is_ascii_graphic()),
                "Проверьте ключи доступа и временный токен"
            );
        }
        Ok(u)
    }
    pub fn validate(&self, keys: Option<&Keys>) -> Result<()> {
        if !self.agent_bucket.is_empty() {
            ensure!(
                self.bucket.is_empty() || self.agent_bucket == self.bucket,
                "Укажите для ИИ тот же бакет или оставьте поле пустым"
            );
            let mut selected = self.clone();
            selected.bucket = self.agent_bucket.clone();
            selected.client(keys)?;
        }
        if self.bucket.is_empty() {
            self.service(keys)?;
        } else {
            self.client(keys)?;
        }
        Ok(())
    }
    pub fn client(&self, keys: Option<&Keys>) -> Result<Store> {
        let mut u = self.service(keys)?;
        ensure!(
            u.host_str() != Some(self.bucket.as_str()),
            "Адрес сервиса уже указан в Endpoint. Введите имя бакета или оставьте поле пустым"
        );
        let valid = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
                && !s.contains("..")
        };
        ensure!(
            valid(&self.bucket) && self.bucket != ".",
            "Некорректное имя бакета"
        );
        let mut b = AmazonS3Builder::new()
            .with_region(&self.region)
            .with_bucket_name(&self.bucket)
            .with_virtual_hosted_style_request(self.virtual_host)
            .with_allow_http(self.http);
        {
            if self.virtual_host {
                let host = format!(
                    "{}.{}",
                    self.bucket,
                    u.domain().context("Virtual host требует доменное имя")?
                );
                u.set_host(Some(&host))?;
            }
            b = b.with_endpoint(u.as_str().trim_end_matches('/'));
        }
        if self.public {
            b = b.with_skip_signature(true)
        } else {
            let Keys(id, secret, token) =
                keys.context("Введите Access Key ID и Secret Access Key")?;
            ensure!(!id.is_empty() && !secret.is_empty(), "Введите оба ключа");
            b = b
                .with_access_key_id(id.as_str())
                .with_secret_access_key(secret.as_str());
            if !token.is_empty() {
                b = b.with_token(token.as_str())
            }
        }
        Ok(Arc::new(b.build()?))
    }
    pub async fn list_buckets(&self, keys: Option<&Keys>) -> Result<Vec<Entry>> {
        use object_store::{
            aws::{AwsAuthorizer, AwsCredential},
            client::HttpRequest,
        };
        #[derive(Deserialize)]
        struct Response {
            #[serde(rename = "Buckets")]
            buckets: Names,
            #[serde(rename = "ContinuationToken")]
            next: Option<String>,
        }
        #[derive(Deserialize)]
        struct Names {
            #[serde(rename = "Bucket", default)]
            items: Vec<Bucket>,
        }
        #[derive(Deserialize)]
        struct Bucket {
            #[serde(rename = "Name")]
            name: String,
        }
        let endpoint = self.service(keys)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        let mut rows = Vec::new();
        let mut next = None::<String>;
        let mut seen = std::collections::HashSet::new();
        loop {
            let mut url = endpoint.clone();
            if let Some(token) = next {
                url.query_pairs_mut()
                    .append_pair("continuation-token", &token);
            }
            let mut request = HttpRequest::new(Vec::<u8>::new().into());
            *request.uri_mut() = url.as_str().parse()?;
            if !self.public
                && let Some(Keys(id, secret, token)) = keys
            {
                let creds = AwsCredential {
                    key_id: id.to_string(),
                    secret_key: secret.to_string(),
                    token: (!token.is_empty()).then(|| token.to_string()),
                };
                AwsAuthorizer::new(&creds, "s3", &self.region).authorize(&mut request, None);
            }
            let mut response = client
                .get(url)
                .headers(request.into_parts().0.headers)
                .send()
                .await?;
            ensure!(
                response.status().is_success(),
                "Сервис не вернул список бакетов (HTTP {}). Проверьте адрес и права ListBuckets или укажите имя бакета.",
                response.status()
            );
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    body.len() + chunk.len() <= 16 * 1024 * 1024,
                    "Слишком большой ответ ListBuckets"
                );
                body.extend_from_slice(&chunk)
            }
            let page: Response = quick_xml::de::from_reader(body.as_slice())
                .context("Endpoint не вернул список бакетов S3")?;
            for item in page.buckets.items {
                rows.push(Entry {
                    key: join(&Key::default(), &item.name)?,
                    meta: None,
                })
            }
            next = page.next.filter(|s| !s.is_empty());
            let Some(token) = &next else { break };
            ensure!(
                seen.insert(token.clone()) && seen.len() < 1000,
                "Ошибка разбивки списка бакетов на страницы"
            );
        }
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(rows)
    }
    pub fn writable(&self) -> bool {
        !self.public && !self.readonly
    }
}
pub fn load(core: &Core) -> Result<Vec<Profile>> {
    let file = core.data_dir.join("s3.json");
    if !file.try_exists()? {
        return Ok(vec![]);
    }
    Ok(serde_json::from_slice(&std::fs::read(file)?)?)
}
pub fn persist(core: &Core, profiles: &[Profile]) -> Result<()> {
    let file = tempfile::NamedTempFile::new_in(&core.data_dir)?;
    serde_json::to_writer_pretty(&file, profiles)?;
    file.as_file().sync_all()?;
    file.persist(core.data_dir.join("s3.json"))?;
    Ok(())
}
pub fn credentials(core: &Core, p: &Profile) -> Result<Option<Keys>> {
    if p.public {
        return Ok(None);
    }
    let raw = core
        .secrets
        .get(&p.account())?
        .context("Нет сохранённых ключей для этого адреса. Введите их заново")?;
    let (a, b, c): (String, String, String) = serde_json::from_str(&raw)?;
    Ok(Some(Keys(a.into(), b.into(), c.into())))
}
pub fn change(
    core: &Core,
    old: Option<&Profile>,
    new: Option<Profile>,
    keys: Option<&Keys>,
) -> Result<Vec<Profile>> {
    let mut all = load(core)?;
    let i = if let Some(prev) = old {
        all.iter()
            .position(|p| p == prev)
            .context("Профиль изменён. Откройте список заново")?
    } else {
        all.len()
    };
    if old.is_some() {
        all.remove(i);
    }
    let mut added = None;
    if let Some(mut p) = new {
        ensure!(
            !all.iter().any(|a| a.name.eq_ignore_ascii_case(&p.name)),
            "Такое имя уже используется"
        );
        if p.id.is_empty() || (keys.is_some() && old.is_some_and(|o| o.account() == p.account())) {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
            let unique = format!("{:032x}", u128::from_le_bytes(bytes));
            if p.id.is_empty() {
                p.id = unique
            } else {
                p.revision = unique
            }
        }
        if !p.public
            && let Some(Keys(a, b, c)) = keys
        {
            let raw = Zeroizing::new(serde_json::to_string(&(
                a.as_str(),
                b.as_str(),
                c.as_str(),
            ))?);
            core.secrets.set(&p.account(), &raw)?;
            added = Some(p.account());
        }
        all.insert(i, p);
    }
    if let Err(e) = persist(core, &all) {
        if let Some(k) = added {
            let _ = core.secrets.delete(&k);
        }
        return Err(e);
    }
    if let Some(prev) = old
        && !prev.public
        && !all
            .iter()
            .any(|v| !v.public && v.account() == prev.account())
    {
        core.secrets.delete(&prev.account())?;
    }
    Ok(all)
}
#[derive(Clone)]
pub struct Entry {
    pub key: Key,
    pub meta: Option<object_store::ObjectMeta>,
}
pub async fn list(store: &dyn ObjectStore, path: &Key) -> Result<Vec<Entry>> {
    let items = store.list_with_delimiter(Some(path)).await?;
    let mut rows: Vec<_> = items
        .common_prefixes
        .into_iter()
        .map(|key| Entry { key, meta: None })
        .collect();
    rows.extend(items.objects.into_iter().map(|o| Entry {
        key: o.location.clone(),
        meta: Some(o),
    }));
    rows.retain(|e| e.key.prefix_match(path).is_some_and(|p| p.count() == 1));
    rows.sort_by(|a, b| {
        a.meta
            .is_some()
            .cmp(&b.meta.is_some())
            .then(a.key.cmp(&b.key))
    });
    Ok(rows)
}
pub fn join(dir: &Key, name: &str) -> Result<Key> {
    ensure!(
        !name.is_empty() && !name.contains(['/', '\\']) && name.trim() == name,
        "Некорректное имя"
    );
    Ok(Key::parse(if dir.as_ref().is_empty() {
        name.into()
    } else {
        format!("{dir}/{name}")
    })?)
}
pub fn filename(key: &Key) -> Result<&str> {
    let name = key.filename().context("Имя файла отсутствует")?;
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    ensure!(
        !name.contains(['\\', '/', ':', '<', '>', '"', '|', '?', '*'])
            && !name.ends_with(['.', ' '])
            && !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            && !["COM", "LPT"].iter().any(|p| stem
                .strip_prefix(p)
                .is_some_and(|v| v.len() == 1 && v.as_bytes()[0].is_ascii_digit())),
        "Имя несовместимо с Windows. Сохраните под другим именем"
    );
    Ok(name)
}
pub async fn download(store: &dyn ObjectStore, key: &Key, path: &Path) -> Result<UpdateVersion> {
    let response = store.get(key).await?;
    let ver = UpdateVersion {
        e_tag: response.meta.e_tag.clone(),
        version: response.meta.version.clone(),
    };
    let tmp = tempfile::NamedTempFile::new_in(path.parent().context("Нет папки")?)?;
    let mut out = tokio::fs::File::from_std(tmp.reopen()?);
    let mut stream = response.into_stream();
    while let Some(bytes) = stream.try_next().await? {
        out.write_all(&bytes).await?;
    }
    out.flush().await?;
    drop(out);
    tmp.persist(path)?;
    Ok(ver)
}
pub async fn upload_paths(store: &dyn ObjectStore, dir: Key, paths: Vec<PathBuf>) -> Result<()> {
    let mut stack: Vec<_> = paths.into_iter().map(|p| (dir.clone(), p)).collect();
    while let Some((parent, path)) = stack.pop() {
        let meta = tokio::fs::symlink_metadata(&path).await?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Reparse point: {}",
                path.display()
            );
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid filename")?;
        let key = join(&parent, name)?;
        if meta.is_dir() {
            let mut entries = tokio::fs::read_dir(path).await?;
            while let Some(e) = entries.next_entry().await? {
                stack.push((key.clone(), e.path()))
            }
        } else {
            ensure!(meta.is_file(), "Unsupported file: {name}");
            upload(store, &key, &path, None)
                .await
                .with_context(|| key.to_string())?;
        }
    }
    Ok(())
}
pub async fn upload(
    store: &dyn ObjectStore,
    key: &Key,
    path: &Path,
    version: Option<UpdateVersion>,
) -> Result<UpdateVersion> {
    let mut file = tokio::fs::File::open(path).await?;
    let len = file.metadata().await?.len();
    let result = if len <= 64 * 1024 * 1024 {
        let mut data = Vec::with_capacity(len as usize);
        file.take(len + 1).read_to_end(&mut data).await?;
        ensure!(data.len() as u64 == len, "Файл изменился во время чтения");
        let mode = if let Some(v) = version {
            ensure!(v.e_tag.is_some(), "Нет ETag");
            PutMode::Update(v)
        } else {
            PutMode::Create
        };
        store.put_opts(key, data.into(), mode.into()).await?
    } else {
        ensure!(
            version.is_none(),
            "Для файла более 64 МиБ загрузите новую копию под другим именем"
        );
        match store.head(key).await {
            Err(object_store::Error::NotFound { .. }) => {}
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!("Объект уже существует"),
        }
        let mut writer = WriteMultipart::new_with_chunk_size(
            store.put_multipart(key).await?,
            (len.div_ceil(9900) as usize).max(8 * 1024 * 1024),
        );
        let transfer: Result<()> = async {
            let mut buf = vec![0; 1024 * 1024];
            let mut sent = 0;
            loop {
                let n = file.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                writer.wait_for_capacity(3).await?;
                writer.write(&buf[..n]);
                sent += n as u64;
            }
            ensure!(len == sent, "Файл изменился во время чтения");
            Ok(())
        }
        .await;
        if let Err(e) = transfer {
            let _ = writer.abort().await;
            return Err(e);
        }
        writer.finish().await?
    };
    Ok(result.into())
}
pub struct Local {
    pub path: PathBuf,
    pub version: UpdateVersion,
    dir: Option<tempfile::TempDir>,
    original: (u64, std::time::SystemTime),
}
impl Local {
    fn stamp(path: &Path) -> std::io::Result<(u64, std::time::SystemTime)> {
        let m = path.metadata()?;
        Ok((m.len(), m.modified()?))
    }
    pub fn new(dir: tempfile::TempDir, path: PathBuf, version: UpdateVersion) -> Result<Self> {
        let original = Self::stamp(&path)?;
        Ok(Self {
            path,
            version,
            original,
            dir: Some(dir),
        })
    }
}
impl Drop for Local {
    fn drop(&mut self) {
        // Keep edits that may not have reached S3, including changes made during upload.
        if Self::stamp(&self.path).ok() != Some(self.original)
            && let Some(dir) = self.dir.take()
        {
            let _ = dir.keep();
        }
    }
}

pub(crate) fn thumbnail(bytes: &[u8]) -> Result<(String, Vec<u8>)> {
    use ::image::{ImageFormat as Format, ImageReader};
    use std::io::Cursor;
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format().context("Неизвестный формат изображения")?;
    anyhow::ensure!(
        matches!(format, Format::Png | Format::Jpeg | Format::WebP),
        "Неподдерживаемый формат изображения"
    );
    let (width, height) = reader.into_dimensions()?;
    anyhow::ensure!(
        u64::from(width) * u64::from(height) <= 24_000_000,
        "Откройте большое изображение во внешней программе"
    );
    let mut image = ::image::load_from_memory_with_format(bytes, format)?;
    if width > 1600 || height > 1200 {
        image = image.thumbnail(1600, 1200)
    }
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, Format::Png)?;
    Ok((format!("{width} × {height}"), out.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Profile {
        Profile {
            name: "Demo".into(),
            bucket: "test-bucket".into(),
            region: "us-east-1".into(),
            ..Default::default()
        }
    }
    fn keys() -> Keys {
        Keys(
            "fixture-id".to_owned().into(),
            "unit-test-secret".to_owned().into(),
            "temp-token".to_owned().into(),
        )
    }
    #[test]
    fn profiles_and_secrets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let core = Core::with_secrets(dir.path(), nexssh_core::secrets::Secrets::in_memory())?;
        let p = change(&core, None, Some(profile()), Some(&keys()))?.remove(0);
        let file = std::fs::read_to_string(dir.path().join("s3.json"))?;
        for text in ["fixture-id", "unit-test-secret", "temp-token"] {
            assert!(!file.contains(text));
        }
        assert_eq!(
            credentials(&core, &p)?.unwrap().1.as_str(),
            "unit-test-secret"
        );
        let mut other = p.clone();
        other.endpoint = "https://example.com".into();
        assert!(credentials(&core, &other).is_err());
        change(&core, Some(&p), None, None)?;
        assert!(load(&core)?.is_empty());
        assert!(!core.secrets.has(&p.account()));
        Ok(())
    }
    #[test]
    fn selectel_service_without_bucket() -> Result<()> {
        let mut p = Profile {
            region: "ru-6".into(),
            endpoint: "s3.ru-6.storage.selcloud.ru".into(),
            ..Default::default()
        };
        p.normalize();
        assert_eq!(p.endpoint, "https://s3.ru-6.storage.selcloud.ru");
        p.validate(Some(&keys()))?;
        p.bucket = p.name.clone();
        assert!(p.validate(Some(&keys())).is_err());
        p.bucket = "example".into();
        p.validate(Some(&keys()))?;
        p.endpoint.clear();
        assert!(p.validate(Some(&keys())).is_err());
        Ok(())
    }
    #[test]
    fn validate() {
        let mut p = profile();
        assert!(p.client(None).is_err());
        p.public = true;
        assert!(!p.writable());
        p.endpoint = "http://localhost:9000".into();
        assert!(p.client(None).is_err());
        p.http = true;
        assert!(p.client(None).is_ok());
        for u in [
            "file:///tmp",
            "https://user:pass@example.com",
            "https://example.com?token=abc",
        ] {
            p.endpoint = u.into();
            assert!(p.client(None).is_err())
        }
        for name in ["..", ".", "a/b", "a\\b", ""] {
            assert!(join(&Key::default(), name).is_err())
        }
        for name in ["nul.txt", "COM1", "a:b", "dot."] {
            assert!(filename(&Key::parse(name).unwrap()).is_err())
        }
    }
    async fn roundtrip(store: Store) -> Result<()> {
        let root = Key::default();
        let dir = join(&root, "документы")?;
        let key = join(&dir, "a + b.txt")?;
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source.txt");
        let dest = tmp.path().join("down.txt");
        std::fs::write(&src, "Hello S3!")?;
        upload(store.as_ref(), &key, &src, None).await?;
        assert!(upload(store.as_ref(), &key, &src, None).await.is_err());
        assert_eq!(list(store.as_ref(), &root).await?[0].key, dir);
        assert_eq!(list(store.as_ref(), &dir).await?[0].key, key);
        let v = download(store.as_ref(), &key, &dest).await?;
        assert_eq!(std::fs::read_to_string(&dest)?, "Hello S3!");
        std::fs::write(&src, "changed")?;
        upload(store.as_ref(), &key, &src, Some(v.clone())).await?;
        assert!(upload(store.as_ref(), &key, &dest, Some(v)).await.is_err());
        assert_eq!(store.get(&key).await?.bytes().await?, "changed");
        store.delete(&key).await?;
        assert!(list(store.as_ref(), &root).await?.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn conditional_transfers() -> Result<()> {
        roundtrip(Arc::new(object_store::memory::InMemory::new())).await
    }
    #[tokio::test]
    #[ignore = "run with isolated Moto fixture"]
    async fn moto_roundtrip() -> Result<()> {
        let port = std::env::var("NEXSSH_S3_TEST_PORT")?.parse::<u16>()?;
        let mut p = profile();
        p.http = true;
        p.endpoint = format!("http://127.0.0.1:{port}");
        let mut service = p.clone();
        service.bucket.clear();
        let entries = service.list_buckets(Some(&keys())).await?;
        assert!(entries.iter().any(|e| e.key.as_ref() == p.bucket));
        let store = p.client(Some(&keys()))?;
        roundtrip(store.clone()).await?;
        let tmp = tempfile::NamedTempFile::new()?;
        tmp.as_file().set_len(65 * 1024 * 1024)?;
        let k = Key::parse("multi.bin")?;
        upload(store.as_ref(), &k, tmp.path(), None).await?;
        assert_eq!(store.head(&k).await?.size, 65 * 1024 * 1024);
        store.delete(&k).await?;
        Ok(())
    }
}
