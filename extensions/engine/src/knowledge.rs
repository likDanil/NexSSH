//! Server-scoped resources. Only catalog metadata is shared with the UI and MCP.
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
pub(crate) const BUDGET: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentSpec {
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default)]
    pub tools: BTreeMap<String, Tool>,
    #[serde(skip)]
    pub revision: String,
    #[serde(skip)]
    pub documents: BTreeMap<String, Arc<str>>,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub description: String,
    pub command: String,
    pub option: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Binding {
    pub revision: String,
    #[serde(default)]
    pub options: BTreeSet<String>,
}
pub type Bindings = BTreeMap<String, Binding>;
pub type Catalog = BTreeMap<String, BTreeMap<String, (Arc<AgentSpec>, Binding)>>;

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn label(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
impl AgentSpec {
    pub(crate) fn load<R: Read + Seek>(
        &mut self,
        zip: &mut ZipArchive<R>,
        manifest: &[u8],
        resources: &BTreeMap<String, String>,
        ssh: bool,
    ) -> Result<()> {
        ensure!(
            label(&self.title, 64)
                && label(&self.description, 240)
                && self.instructions.len() <= 4096,
            "Invalid agent metadata"
        );
        ensure!(
            self.options.len() <= 12
                && self
                    .options
                    .iter()
                    .all(|(k, v)| identifier(k) && label(v, 100)),
            "Invalid agent options"
        );
        ensure!(
            self.tools.is_empty() || ssh,
            "Agent commands require Stable DLL and ssh permission"
        );
        ensure!(self.tools.len() <= 32, "Too many agent tools");
        for (key, t) in &self.tools {
            ensure!(
                identifier(key)
                    && label(&t.description, 240)
                    && label(&t.command, 512)
                    && t.option
                        .as_ref()
                        .is_none_or(|o| self.options.contains_key(o)),
                "Invalid agent tool"
            );
        }
        ensure!(
            resources.len() <= 128
                && !(resources.is_empty()
                    && self.tools.is_empty()
                    && self.instructions.trim().is_empty()),
            "Invalid agent resource count"
        );
        self.revision = format!("{:x}", Sha256::digest(manifest));
        let mut budget = BUDGET;
        for (path, digest) in resources {
            let resource = path
                .strip_prefix("knowledge/")
                .context("Resource outside knowledge/")?;
            ensure!(
                resource.len() <= 192
                    && resource.split('/').all(|p| !p.is_empty()
                        && !p.starts_with('.')
                        && p.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
                    && [".md", ".txt", ".json"]
                        .iter()
                        .any(|e| resource.ends_with(e)),
                "Invalid knowledge path"
            );
            let data = member(zip, path, budget.min(2 * 1024 * 1024))?;
            budget -= data.len() as u64;
            ensure!(
                format!("{:x}", Sha256::digest(&data)) == *digest,
                "Changed resource {path}"
            );
            let text = String::from_utf8(data)?;
            ensure!(!text.contains(char::from(0)), "Invalid knowledge text");
            self.documents.insert(resource.to_owned(), Arc::from(text));
        }
        Ok(())
    }
    pub fn enabled_for(&self, b: &Binding) -> bool {
        self.revision == b.revision
    }
    pub fn visible(&self, b: &Binding, path: &str) -> bool {
        self.enabled_for(b)
            && path.split_once('/').is_none_or(|(prefix, _)| {
                !self.options.contains_key(prefix) || b.options.contains(prefix)
            })
    }
    pub fn tool(&self, b: &Binding, key: &str) -> Option<&Tool> {
        self.tools.get(key).filter(|t| {
            self.enabled_for(b) && t.option.as_ref().is_none_or(|o| b.options.contains(o))
        })
    }
    pub fn query(
        &self,
        b: &Binding,
        document: Option<&str>,
        query: Option<&str>,
        offset: usize,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        ensure!(self.enabled_for(b), "Profile needs reactivation");
        if let Some(path) = document {
            ensure!(query.is_none(), "Use document or query");
            let text = self
                .documents
                .get(path)
                .filter(|_| self.visible(b, path))
                .context("Unknown document")?;
            ensure!(
                offset <= text.len() && text.is_char_boundary(offset),
                "Invalid byte offset"
            );
            let mut end = (offset + 8192).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            return Ok(
                json!({"document":path,"content":&text[offset..end],"next":(end<text.len()).then_some(end)}),
            );
        }
        let docs = self.documents.iter().filter(|(p, _)| self.visible(b, p));
        if let Some(q) = query {
            ensure!(!q.trim().is_empty() && q.len() <= 128, "Invalid query");
            let q = q.trim().to_lowercase();
            let mut hits = Vec::new();
            for (p, doc) in docs {
                let mut start = 0;
                for (idx, line) in doc.split_inclusive('\n').enumerate() {
                    let offset = start;
                    start += line.len();
                    if line.to_lowercase().contains(&q) {
                        hits.push(json!({"document":p,"line":idx+1,"offset":offset,"text":line.trim_end().chars().take(240).collect::<String>()}));
                        if hits.len() == 16 {
                            return Ok(json!({"matches":hits,"limit_reached":true}));
                        }
                    }
                }
            }
            return Ok(json!({"matches":hits,"limit_reached":false}));
        }
        let tools: Vec<_> = self
            .tools
            .iter()
            .filter(|(k, _)| self.tool(b, k).is_some())
            .map(|(k, t)| json!({"id":k,"description":t.description,"command":t.command}))
            .collect();
        Ok(
            json!({"title":self.title,"description":self.description,"instructions":self.instructions,
            "options":b.options,"documents":docs.map(|(p,_)|p).collect::<Vec<_>>(),"tools":tools}),
        )
    }
}
impl Registry {
    pub fn agent_profiles(&self) -> impl Iterator<Item = (&str, &AgentSpec)> {
        self.items
            .values()
            .filter(|m| self.enabled(&m.id))
            .filter_map(|m| Some((m.id.as_str(), m.agent.as_ref()?)))
    }
}
