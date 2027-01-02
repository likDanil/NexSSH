//! Per-server opt-ins are edited on the modal and only committed after saving a server.
use super::*;
use nexssh_extensions::knowledge::{Binding, Bindings, Catalog};
use std::sync::Arc;

impl Client {
    pub(crate) fn active_agent_profile(&self, owner: &str) -> Option<serde_json::Value> {
        let pkg = self.extensions.active(owner)?;
        let profile = pkg.agent.as_ref()?;
        if !pkg.permissions.contains("data") || self.extension_bus.suspended {
            return None;
        }
        let id = &self.current()?.server.as_ref()?.id;
        let s = self
            .servers
            .servers
            .iter()
            .find(|s| &s.id == id && !s.agents.is_off())?;
        let binding = self.profile_bindings(id).remove(owner)?;
        if !profile.enabled_for(&binding) {
            return None;
        }
        Some(
            serde_json::json!({"id":id,"name":s.name,"host":s.host,"port":s.port,"options":binding.options}),
        )
    }

    pub(crate) fn profile_bindings(&self, id: &str) -> Bindings {
        serde_json::from_value(self.options.value["agentProfiles"][id].clone()).unwrap_or_default()
    }

    pub(crate) fn publish_profiles(&self) {
        let mut catalog = Catalog::new();
        if !self.extension_bus.suspended {
            let profiles: Vec<_> = self
                .extensions
                .agent_profiles()
                .map(|(id, p)| (id, Arc::new(p.clone())))
                .collect();
            for s in &self.servers.servers {
                if s.agents.is_off() {
                    continue;
                }
                let mut bindings = self.profile_bindings(&s.id);
                for (id, p) in &profiles {
                    if let Some(mut b) = bindings.remove(*id).filter(|b| p.enabled_for(b)) {
                        b.options.retain(|key| p.options.contains_key(key));
                        catalog
                            .entry(s.id.clone())
                            .or_default()
                            .insert(id.to_string(), (p.clone(), b));
                    }
                }
            }
        }
        self.integration.controller.publish_profiles(catalog);
    }

    pub(crate) fn profile_controls(&self, m: &dialogs::Modal, cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col().gap_2();
        if matches!(&m.kind,dialogs::Kind::Edit(s) if s.agents.is_off()) {
            view = view.child(div().text_size(px(12.)).text_color(self.c("text-2")).child(
                self.tr(
                    "Профили станут доступны агентам после разрешения доступа к серверу.",
                    "Profiles become available when you share this server with agents.",
                ),
            ));
        }
        for (id, p) in self.extensions.agent_profiles() {
            let key = id.to_owned();
            let revision = p.revision.clone();
            let binding = m.profiles.get(id).filter(|b| p.enabled_for(b));
            let on = binding.is_some();
            let toggle = self.switch(format!("agent-profile-{id}"), on, cx, move |v| {
                if let Some(m) = v.modal.as_mut() {
                    if on {
                        m.profiles.remove(&key);
                    } else {
                        m.profiles.insert(
                            key.clone(),
                            Binding {
                                revision: revision.clone(),
                                ..Default::default()
                            },
                        );
                    }
                }
            });
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(self.c("surface"))
                .child(self.setting(&p.title, &p.description, toggle))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.c("text-2"))
                        .child(format!(
                            "{id}   ·   {} {}   ·   {} {}",
                            p.documents.len(),
                            self.tr("док.", "docs"),
                            p.tools.len(),
                            self.tr("команд SSH", "SSH tools")
                        )),
                );
            if let Some(binding) = binding {
                for (option, title) in &p.options {
                    let selected = binding.options.contains(option);
                    let (key, option_id) = (id.to_owned(), option.clone());
                    let switch =
                        self.switch(format!("profile-{id}-{option}"), selected, cx, move |v| {
                            if let Some(b) = v.modal.as_mut().and_then(|m| m.profiles.get_mut(&key))
                            {
                                if !b.options.remove(&option_id) {
                                    b.options.insert(option_id.clone());
                                }
                            }
                        });
                    card = card.child(self.setting(title, "", switch));
                }
                for (name, tool) in &p.tools {
                    if p.tool(binding, name).is_some() {
                        card = card.child(self.setting(&tool.description, &tool.command, div()));
                    }
                }
            }
            view = view.child(card);
        }
        view
    }
}
