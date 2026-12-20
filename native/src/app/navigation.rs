//! Group operations and ordering shared by the sidebar, home page and quick connect.
use super::*;

fn collapse_key(view: &str) -> &'static str {
    match view {
        "quick" => "collapsedQuickGroups",
        "home" => "collapsedHomeGroups",
        _ => "collapsedGroups",
    }
}

impl App {
    pub(super) fn folded(&self, view: &str) -> HashSet<String> {
        if view == "side" {
            return self.collapsed.clone();
        }
        self.settings.value[collapse_key(view)]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    }

    fn set_folded(&mut self, view: &str, folded: HashSet<String>) {
        self.settings
            .set_value(collapse_key(view), serde_json::json!(folded));
        if view == "side" {
            self.collapsed = folded;
        }
    }

    pub(super) fn group_command(
        &mut self,
        ui: &AppWindow,
        view: &str,
        action: &str,
        group: &str,
        input: &str,
    ) {
        let lang = i18n::resolve(self.settings.text("language"));
        let mut folded = self.folded(view);
        match action {
            "toggle" | "expand" | "collapse-all" | "expand-all" => {
                match action {
                    "collapse-all" => {
                        folded = self.core.store.snapshot().groups.into_iter().collect();
                        folded.insert(String::new());
                    }
                    "expand-all" => folded.clear(),
                    "expand" => {
                        folded.remove(group);
                    }
                    _ => {
                        if !folded.remove(group) {
                            folded.insert(group.into());
                        }
                    }
                }
                self.set_folded(view, folded);
            }
            "add" => {
                self.server_action(ui, "new", "");
                let mut form = ui.get_server_form();
                form.group = group.into();
                ui.set_server_form(form);
                return;
            }
            "rename" | "copy" | "copy-all" => {
                let name = input.trim();
                if name.is_empty() || name.chars().any(char::is_control) {
                    return;
                }
                let data = self.core.store.snapshot();
                if data.groups.iter().any(|g| {
                    g.to_lowercase() == name.to_lowercase() && (action != "rename" || g != group)
                }) {
                    ui.set_group_error(i18n::tr("navigation.duplicateName", lang).into());
                    return;
                }
                if action == "rename" && name == group {
                    ui.invoke_close_overlay();
                    return;
                }
                let result = if action == "rename" {
                    self.core.store.rename_group(group, name)
                } else {
                    self.core
                        .store
                        .duplicate_group(group, name, action == "copy-all")
                };
                if let Err(e) = result {
                    ui.set_group_error(e.to_string().into());
                    return;
                }
                for key in ["side", "home", "quick"] {
                    let mut state = self.folded(key);
                    state.remove(name);
                    if action == "rename" && state.remove(group) {
                        state.insert(name.to_owned());
                    }
                    self.set_folded(key, state);
                }
                ui.invoke_close_overlay();
            }
            _ => return,
        }
        self.servers(ui);
    }

    pub(super) fn move_row(
        &mut self,
        ui: &AppWindow,
        view: &str,
        from: ServerRow,
        to: ServerRow,
        after: bool,
    ) {
        let store = &self.core.store;
        let result = if from.header {
            let mut groups = store.snapshot().groups;
            if from.group == to.group || from.group.is_empty() {
                return;
            }
            let Some(i) = groups.iter().position(|g| g == from.group.as_str()) else {
                return;
            };
            let moved = groups.remove(i);
            let dest = groups
                .iter()
                .position(|g| g == to.group.as_str())
                .map_or(groups.len(), |i| i + usize::from(after));
            groups.insert(dest, moved);
            store.set_groups(groups)
        } else {
            store.move_server(&from.id, &to.group, &to.id, after)
        };
        if let Err(err) = result {
            ui.set_notice(err.to_string().into());
            return;
        }
        if !from.header {
            let mut folded = self.folded(view);
            if folded.remove(to.group.as_str()) {
                self.set_folded(view, folded);
            }
        }
        self.servers(ui);
    }

    pub(super) fn shell_choices(&self, ui: &AppWindow) {
        let mut choices: Vec<crate::Choice> = self
            .services
            .shells
            .iter()
            .map(|s| crate::Choice {
                label: s.name.clone().into(),
                value: s.id.clone().into(),
            })
            .collect();
        if !self.settings.text("localShellCommand").is_empty() {
            choices.push(crate::Choice {
                value: "custom".into(),
                label: i18n::tr(
                    "settings.shellCustom",
                    i18n::resolve(self.settings.text("language")),
                )
                .into(),
            });
        }
        let current = self.settings.text("localShell");
        ui.set_default_profile(if current.is_empty() {
            choices.first().map(|c| c.value.clone()).unwrap_or_default()
        } else {
            current.into()
        });
        ui.set_shell_choices(ModelRc::new(VecModel::from(choices)));
    }
}

// While dragging a group, return the insertion boundary between whole groups.
// Normal row hits skip collapsed members, whose offsets coincide with the next header.
pub(super) fn row_at(rows: ModelRc<ServerRow>, y: f32, group: bool) -> i32 {
    let mut last = -1;
    for (i, r) in rows.iter().enumerate() {
        if r.hidden || (group && !r.header) {
            continue;
        }
        if group {
            if y < (r.top + 16) as f32 || r.group.is_empty() {
                return i as i32;
            }
        } else if y < (r.top as f32) {
            break;
        }
        last = i as i32;
    }
    last
}
