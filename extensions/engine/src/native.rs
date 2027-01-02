use super::*;
use std::sync::Arc;

/// Stable ABI implementations own no Rust values from the host.
pub type StableHandler = Arc<dyn Fn(&[u8]) -> Result<String> + Send + Sync>;

impl Registry {
    pub(super) fn load_approvals(&mut self) -> Result<()> {
        let path = self.dir.join("native-approvals.json");
        if !path.try_exists()? {
            return Ok(());
        }
        let mut saved: BTreeMap<String, String> = serde_json::from_slice(&fs::read(path)?)?;
        saved.retain(|id, digest| {
            self.items
                .get(id)
                .and_then(|item| item.native.as_ref())
                .is_some_and(|spec| spec.fingerprint == *digest)
        });
        self.approvals = saved;
        Ok(())
    }
    fn persist_approvals(&mut self, next: BTreeMap<String, String>) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut tmp, &next)?;
        tmp.persist(self.dir.join("native-approvals.json"))?;
        self.approvals = next;
        Ok(())
    }

    pub fn approved(&self, id: &str) -> bool {
        self.approvals.contains_key(id)
    }

    pub fn remember_native(&mut self, id: &str) -> Result<()> {
        let spec = self
            .items
            .get(id)
            .and_then(|m| m.native.as_ref())
            .context("Unknown native extension")?;
        if self.approved(id) {
            return Ok(());
        }
        let mut next = self.approvals.clone();
        next.insert(id.to_owned(), spec.fingerprint.clone());
        self.persist_approvals(next)
    }

    pub fn forget_native(&mut self, id: &str) -> Result<()> {
        let mut next = self.approvals.clone();
        if next.remove(id).is_some() {
            self.persist_approvals(next)?;
        }
        self.stable_handlers.remove(id);
        Ok(())
    }

    pub fn attach_stable(&mut self, id: &str, handler: StableHandler) -> Result<()> {
        let m = self.items.get(id).context("Unknown stable extension")?;
        ensure!(
            m.native.as_ref().is_some_and(DirectSpec::stable),
            "Expected Stable 1"
        );
        if let Some(key) = &m.shortcut {
            ensure!(
                !self.items().any(|other| other.id != id
                    && self.enabled(&other.id)
                    && other.shortcut.as_ref() == Some(key)),
                "Shortcut already in use"
            );
        }
        self.remember_native(id)?;
        self.stable_handlers.insert(id.to_owned(), handler);
        Ok(())
    }
}
