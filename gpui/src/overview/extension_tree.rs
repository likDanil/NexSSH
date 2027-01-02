//! Stable UI interpreter. Only host code resolves live objects and invokes client methods.
use super::*;
mod files_ui;
use gpui_component::Sizable;
use nexssh_extensions::{Dock, Ui};
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};

fn expand(template: &str, item: &Value, globals: &Value) -> String {
    let mut result = String::new();
    let mut rest = template;
    while let Some((before, tail)) = rest.split_once('{') {
        result.push_str(before);
        let Some((key, after)) = tail.split_once('}') else {
            result.push('{');
            result.push_str(tail);
            return result;
        };
        match item.get(key).or_else(|| globals.get(key)) {
            Some(Value::String(s)) => result.push_str(s),
            Some(Value::Number(n)) => result.push_str(&n.to_string()),
            Some(Value::Bool(b)) => result.push_str(if *b { "true" } else { "false" }),
            _ => {}
        }
        rest = after;
        if result.len() > 4096 {
            break;
        }
    }
    result.push_str(rest);
    result
}

fn vector(node: &Ui, color: Rgba) -> impl IntoElement {
    let paths = node.paths.clone();
    let svg = node.vector.clone();
    let stroke = node.stroke;
    canvas(
        |_, _, _| {},
        move |bounds, _, w, _| {
            let pos = |x: f64, y: f64| {
                bounds.origin
                    + point(
                        bounds.size.width * (x.clamp(-1000., 1000.) as f32 / 100.),
                        bounds.size.height * (y.clamp(-1000., 1000.) as f32 / 100.),
                    )
            };
            if !svg.is_empty() {
                use svgtypes::SimplePathSegment::*;
                let mut path = if stroke == 0 {
                    PathBuilder::fill()
                } else {
                    PathBuilder::stroke(px(stroke as f32))
                };
                for part in svgtypes::SimplifyingPathParser::from(svg.as_str()) {
                    match part {
                        Ok(MoveTo { x, y }) => path.move_to(pos(x, y)),
                        Ok(LineTo { x, y }) => path.line_to(pos(x, y)),
                        Ok(CurveTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        }) => path.cubic_bezier_to(pos(x, y), pos(x1, y1), pos(x2, y2)),
                        Ok(Quadratic { x1, y1, x, y }) => path.curve_to(pos(x, y), pos(x1, y1)),
                        Ok(ClosePath) => path.close(),
                        Err(_) => return,
                    }
                }
                if let Ok(p) = path.build() {
                    w.paint_path(p, color);
                }
            }
            for ys in paths {
                let mut line = PathBuilder::stroke(px(stroke.max(1) as f32));
                for (i, y) in ys.iter().enumerate() {
                    let p = pos(
                        100. * i as f64 / (ys.len() - 1) as f64,
                        *y as f64 * 100. / 255.,
                    );
                    if i == 0 {
                        line.move_to(p);
                    } else {
                        line.line_to(p);
                    }
                }
                if let Ok(p) = line.build() {
                    w.paint_path(p, color);
                }
            }
        },
    )
    .size_full()
}

impl Client {
    fn ui_server(&self, s: &Server) -> Value {
        let live = self.live_slot(s);
        let (status, color) = self.dashboard_status(s);
        let mut v = json!({"id":s.id,"name":s.name,"address":format!("{}:{}",s.host,s.port),
            "host":s.host,"port":s.port,"group":s.group,"status":status,"connected":live.is_some(),
            "initial":s.name.chars().next().unwrap_or('#').to_uppercase().to_string(),
            "status_color":format!("#{:08x}",u32::from(color)),
            "pinned":self.is_favorite(s),"tcp_ms":self.overview.result(s).and_then(|r|r.ms)});
        if let Some(info) = live
            .filter(|_| self.overview_running())
            .and_then(|i| self.metrics.summary(self.tabs[i].id, self.english, false))
        {
            v["metrics"] = true.into();
            v["cpu"] = info.cpu.into();
            v["ram"] = info.memory.map(|m| m.0).into();
            v["disk"] = info.disk.map(|m| m.0).into();
            v["uptime"] = info.uptime.into();
        }
        v
    }

    fn ui_items(&self, source: &str, cx: &App) -> Vec<Value> {
        match source {
            "servers" | "profiles" => {
                let mut servers = self.matching(cx);
                if source == "servers" {
                    if self.overview.pinned_only {servers.retain(|s| self.is_favorite(s));}
                    servers.sort_by_key(|s| !self.is_favorite(s));
                } else {
                    servers.sort_by_key(|s| &s.group);
                }
                let mut previous = None;
                servers.into_iter().map(|s| {
                    let mut row = self.ui_server(s);
                    row["first_in_group"] = (previous != Some(&s.group)).into();
                    previous = Some(&s.group);
                    if s.group.is_empty() {row["group"] = self.tr("Без группы", "Ungrouped").into();}
                    row
                }).collect()
            }
            "files" => self.ui_file_items(),
            "settings" => self.ui_settings_titles().into_iter().enumerate().map(|(i,name)|json!({
                "id":i.to_string(),"name":name,"active":Some(i)==self.extension_bus.page
            })).collect(),
            "groups" => self.servers.groups.iter().map(|name| json!({"name": name})).collect(),
            "buckets" => {
                let query = self.filter.read(cx).value().to_lowercase();
                self.buckets.iter().filter(|p| p.matches(&query)).map(|p| json!({
                    "id": p.id, "name": p.name, "address": p.label(), "group": p.group
                })).collect()
            }
            "tabs" => self.tabs.iter().map(|t| json!({
                "id": t.id.to_string(), "name": t.title, "active": Some(t.id) == self.active,
                "status": format!("{:?}", t.status)
            })).collect(),
            _ => vec![],
        }
    }

    pub(crate) fn ui_snapshot(&self, cx: &App, include_files: bool) -> Value {
        // A bounded snapshot leaves space for input, state and metadata in Stable 1.
        let mut remaining = 40000usize;
        let mut data = json!({"truncated":false});
        if include_files {
            data["path"] = self.files.as_ref().map(|f| f.path.clone()).into();
        }
        for key in ["tabs", "groups", "buckets", "profiles", "files"] {
            if key == "files" && !include_files {
                continue;
            }
            let mut rows = Vec::new();
            for entry in self.ui_items(key, cx) {
                let size = entry.to_string().len() + 1;
                if size > remaining {
                    data["truncated"] = true.into();
                    break;
                }
                remaining -= size;
                rows.push(entry);
            }
            data[key] = rows.into();
        }
        data
    }
    pub(crate) fn ui_data_revision(&self, cx: &App) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // Avoid allocating a JSON snapshot on every tick when nothing changed.
        self.filter.read(cx).value().hash(&mut h);
        self.servers.groups.hash(&mut h);
        for s in &self.servers.servers {
            (
                &s.id,
                &s.name,
                &s.host,
                s.port,
                &s.group,
                self.is_favorite(s),
            )
                .hash(&mut h);
            self.overview.result(s).map(|r| r.ms).hash(&mut h);
            if let Some(i) = self.live_slot(s) {
                self.tabs[i].id.hash(&mut h);
                if let Some(m) = self.metrics.summary(self.tabs[i].id, self.english, false) {
                    (m.cpu, m.memory.map(|x| x.0), m.disk.map(|x| x.0), m.uptime).hash(&mut h);
                }
            }
        }
        for b in &self.buckets {
            (&b.id, &b.name, &b.bucket, &b.endpoint, &b.prefix, &b.group).hash(&mut h);
        }
        for t in &self.tabs {
            (t.id, &t.title, format!("{:?}", t.status)).hash(&mut h);
        }
        self.active.hash(&mut h);
        self.overview_running().hash(&mut h);
        h.finish()
    }

    pub(crate) fn ui_click(
        &mut self,
        owner: &str,
        action: &str,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.extension_bus.suspended || !self.extensions.enabled(owner) {
            return;
        }
        if action == "dialog_open" && self.modal.is_none() {
            self.open_extension_form(owner, id, w, cx);
            return;
        }
        if self.modal.is_some()
            && !matches!(action, "settings_page" | "dismiss_settings")
            && !action.starts_with("event:")
        {
            return;
        }
        if action.starts_with("file_") {
            self.ui_file_action(action, id, w, cx);
            cx.notify();
            return;
        }
        match action {
            "notice" => self.notice = id.chars().take(512).collect(),
            "home" => self.select(None, w, cx),
            "settings_page" => {
                if let Ok(page) = id.parse() {
                    self.ui_open_settings_page(page, w, cx)
                }
            }
            "dismiss_settings" => {
                if self
                    .modal
                    .as_ref()
                    .is_some_and(|m| matches!(m.kind, Kind::Settings))
                {
                    self.dismiss(w, cx)
                }
            }
            "fullscreen" => w.toggle_fullscreen(),
            "zoom_in" => self.panel_native(nexssh_extensions::Native::ZoomIn, w, cx),
            "zoom_out" => self.panel_native(nexssh_extensions::Native::ZoomOut, w, cx),
            "zoom_reset" => {
                self.font = 14.;
                self.save();
            }
            "next_tab" => self.panel_native(nexssh_extensions::Native::NextTab, w, cx),
            "previous_tab" => self.panel_native(nexssh_extensions::Native::PreviousTab, w, cx),
            "status" => {
                self.show_status = !self.show_status;
                self.monitor_active();
                self.save();
            }
            "tab_options" | "close_tab" | "reconnect" => {
                let selected = if id.is_empty() {
                    self.active
                } else {
                    id.parse::<u64>().ok()
                };
                if let Some(tab) = self.tabs.iter().find(|t| Some(t.id) == selected) {
                    match action {
                        "close_tab" => self.close(tab.id, w, cx),
                        "tab_options" => self.dialog(Kind::TabOptions(tab.id), w, cx),
                        _ if tab.bucket.is_none() => self.retry(tab.id, false, w, cx),
                        _ => {}
                    }
                }
            }
            "copy" if self.extension_bus.terminal => {
                if let Some(t) = self.current() {
                    let text = t.term.lock().unwrap().selected();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
            }
            "paste" if self.extension_bus.terminal && !self.extension_bus.hidden_terminal() => {
                self.paste(w, cx)
            }
            "find" if self.extension_bus.terminal => self.dialog(Kind::Search, w, cx),
            "history" => self.dialog(Kind::History, w, cx),
            "forward" if self.current().is_some_and(|t| t.remote) => {
                self.dialog(Kind::Forward, w, cx)
            }
            "toggle_files" if self.current().is_some_and(|t| t.remote) => {
                if self.files.take().is_none() {
                    self.show_files();
                } else {
                    w.focus(&self.focus);
                }
            }
            "panel" => {
                if self.extension_panel.as_ref().is_some_and(|p| p.id == owner) {
                    self.extension_panel = None;
                    w.focus(&self.focus)
                } else {
                    self.open_extension(owner, w, cx)
                }
            }
            "quick" => self.dialog(Kind::Quick, w, cx),
            "shell" => self.dialog(Kind::Shell, w, cx),
            "local" => self.connect(None, None, w, cx),
            "settings" => self.dialog(Kind::Settings, w, cx),
            "activity" => self.activity_page("center", w, cx),
            "tabs" => self.dialog(Kind::Tabs, w, cx),
            "sidebar" => {
                self.sidebar = !self.sidebar;
                self.save();
            }
            "add" => self.dialog(Kind::Edit(Box::default()), w, cx),
            "add_s3" => self.show_s3(w, cx),
            "import" => self.pick_ssh_config(w, cx),
            "clear" => {
                self.overview.pinned_only = false;
                self.filter.update(cx, |s, cx| s.set_value("", w, cx));
                w.focus(&self.focus);
            }
            "check" => self.check_hosts(cx),
            "pause" => {
                self.options.value["overviewPaused"] =
                    (!self.options.boolean("overviewPaused")).into();
                self.save();
                self.monitor_active();
            }
            "pins" => self.overview.pinned_only = !self.overview.pinned_only,
            "connect" => self.open_overview_server(id, w, cx),
            "pin" => {
                if self.servers.servers.iter().any(|s| s.id == id) {
                    self.toggle_favorite(id)
                }
            }
            "edit" => {
                if let Some(s) = self.core.store.get(id) {
                    self.dialog(Kind::Edit(Box::new(s)), w, cx)
                }
            }
            "files" => {
                if let Some(i) = self.core.store.get(id).and_then(|s| self.live_slot(&s)) {
                    self.select(Some(self.tabs[i].id), w, cx);
                    if self.files.is_none() {
                        self.show_files();
                    }
                }
            }
            "bucket" | "edit_bucket" => {
                if let Some(p) = self.buckets.iter().find(|p| p.id == id).cloned() {
                    if action == "bucket" {
                        self.open_bucket(p, false, w, cx)
                    } else {
                        self.s3_form(p, w, cx)
                    }
                }
            }
            "select" => {
                if let Some(t) = self.tabs.iter().find(|t| t.id.to_string() == id) {
                    self.select(Some(t.id), w, cx)
                }
            }
            _ => {
                if let Some(key) = action.strip_prefix("event:") {
                    self.dispatch_extension(owner, key, id.to_owned(), w, cx)
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn render_tree(
        &self,
        owner: &str,
        scope: &str,
        node: &Ui,
        cx: &mut Context<Self>,
    ) -> Div {
        self.tree_with_original(owner, scope, node, &mut None, cx)
    }
    pub(crate) fn tree_with_original(
        &self,
        owner: &str,
        scope: &str,
        node: &Ui,
        original: &mut Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        self.tree_for_item(owner, scope, node, original, &Value::Null, cx)
    }
    pub(crate) fn tree_for_item(
        &self,
        owner: &str,
        scope: &str,
        node: &Ui,
        original: &mut Option<Div>,
        item: &Value,
        cx: &mut Context<Self>,
    ) -> Div {
        let base = self.viewport_width - if self.sidebar { self.sidebar_width } else { 0. };
        let mut width = base
            - if matches!(self.panel_dock(), Some(Dock::Left | Dock::Right)) {
                (base * 0.45).clamp(170., 340.) + 10.
            } else {
                0.
            };
        let mut servers = if item.is_null() {
            self.matching(cx)
        } else {
            Vec::new()
        };
        if self.overview.pinned_only {
            servers.retain(|s| self.is_favorite(s));
        }
        let (online, down, avg) = self.overview_stats(&servers);
        let query = self.filter.read(cx).value().to_lowercase();
        let page = self.extension_bus.page;
        let mut vars = json!({"total":servers.len(),"empty":servers.is_empty(),"online":online,"down":down,"avg":avg,
            "storage":self.buckets.iter().any(|b|b.matches(&query)),"tabs":self.tabs.len(),"pins":self.overview.pinned_only,
            "running":self.overview_running(),"paused":self.options.boolean("overviewPaused"),"checking":self.overview.batch.is_some(),
            "light":self.theme==0,"sidebar":self.sidebar,"home":self.current().is_none(),"query":query});
        vars["settings_page"] = page.into();
        vars["settings_title"] = page
            .and_then(|i| self.ui_settings_titles().get(i).copied())
            .into();
        vars["terminal"] = self.extension_bus.terminal.into();
        vars["active_title"] = self.current().map(|t| t.title.clone()).into();
        vars["active_id"] = self.active.map(|id| id.to_string()).into();
        vars["remote"] = self.current().is_some_and(|t| t.remote).into();
        vars["files_open"] = self.files.is_some().into();
        vars["path"] = self.files.as_ref().map(|f| f.path.clone()).into();
        vars["busy"] = self.files.as_ref().is_some_and(|f| f.busy).into();
        vars["error"] = self
            .files
            .as_ref()
            .and_then(|f| f.last_error.clone())
            .into();
        let dialog = scope == "extension-dialog";
        if dialog {
            self.add_dialog_vars(&mut vars);
            width = if node.width > 0 {
                self.viewport_width.min(node.width as f32)
            } else {
                self.viewport_width
            };
        }
        if scope == "extension-notice" {
            vars["notice"] = self.notice.clone().into();
        }
        let mut tree = Tree {
            dialog,
            host: self,
            owner,
            prefix: format!("{owner}-{scope}"),
            width,
            vars,
            budget: 20000,
            original,
        };
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .when(node.grow, |d| d.flex_1())
            .when(node.height_pct == 100, |d| d.h_full())
            .children(tree.build(node, item, cx))
    }
}

struct Tree<'a> {
    dialog: bool,
    host: &'a Client,
    owner: &'a str,
    prefix: String,
    width: f32,
    vars: Value,
    budget: usize,
    original: &'a mut Option<Div>,
}

impl Tree<'_> {
    fn build(&mut self, n: &Ui, item: &Value, cx: &mut Context<Client>) -> Option<AnyElement> {
        if self.budget == 0
            || self.width < n.min_width as f32
            || (n.max_width != 0 && self.width > n.max_width as f32)
        {
            return None;
        }
        if !n.when.is_empty() {
            let k = n.when.trim_start_matches('!');
            let test = item
                .get(k)
                .or_else(|| self.vars.get(k))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if test == n.when.starts_with('!') {
                return None;
            }
        }
        self.budget -= 1;
        let key = SharedString::from(format!("{}-{}", self.prefix, self.budget));
        let v = self.host;
        let color = |s: &str| {
            let s = expand(s, item, &self.vars);
            if s.starts_with('#') && s.is_ascii() {
                Rgba::try_from(s.as_str()).unwrap_or_else(|_| v.c("text"))
            } else {
                v.c(&s)
            }
        };
        let ink = color(if n.color.is_empty() { "text" } else { &n.color });
        let mut d = div()
            .flex()
            .min_w_0()
            .min_h_0()
            .flex_shrink_0()
            .when(!n.row, |d| d.flex_col())
            .when(n.row, |d| d.items_center())
            .when(n.center, |d| d.items_center().justify_center())
            .when(n.between, |d| d.justify_between())
            .when(n.grow, |d| d.flex_1())
            .when(n.clip, |d| d.overflow_hidden())
            .when(n.shadow, |d| d.shadow_md())
            .when(n.absolute, |d| {
                d.absolute().left(px(n.x as f32)).top(px(n.y as f32))
            })
            .when(n.width > 0, |d| {
                d.w(px(if self.dialog {
                    (n.width as f32).min((v.viewport_width - 16.).max(1.))
                } else {
                    n.width as f32
                }))
            })
            .when(n.height > 0, |d| {
                d.h(px(if self.dialog {
                    (n.height as f32).min((v.viewport_height - 16.).max(1.))
                } else {
                    n.height as f32
                }))
            })
            .when(n.width_pct > 0, |d| {
                d.w(relative(n.width_pct as f32 / 100.))
            })
            .when(n.height_pct > 0, |d| {
                d.h(relative(n.height_pct as f32 / 100.))
            })
            .when(n.size > 0, |d| d.text_size(px(n.size as f32)))
            .when(n.bold, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(!n.color.is_empty(), |d| d.text_color(ink))
            .when(!n.border.is_empty(), |d| {
                d.border_1().border_color(color(&n.border))
            })
            .when(n.opacity.is_some(), |d| {
                d.opacity(n.opacity.unwrap_or(100) as f32 / 100.)
            })
            .rounded(px(n.radius as f32))
            .gap(px(n.gap as f32))
            .px(px(if n.px > 0 { n.px } else { n.pad } as f32))
            .py(px(if n.py > 0 { n.py } else { n.pad } as f32));
        if !n.gradient.is_empty() {
            d = d.bg(linear_gradient(
                n.angle as f32,
                linear_color_stop(color(&n.background), 0.),
                linear_color_stop(color(&n.gradient), 1.),
            ));
        } else if !n.background.is_empty() {
            d = d.bg(color(&n.background));
        }
        if !n.icon.is_empty() {
            d = d.child(
                icon(&n.icon)
                    .size(px(if n.size > 0 { n.size as f32 } else { 16. }))
                    .text_color(ink),
            );
        }
        if !n.text.is_empty() {
            let text = expand(&n.text, item, &self.vars);
            if n.children.is_empty() && n.icon.is_empty() && !n.row {
                d = d
                    .flex_row()
                    .items_center()
                    .child(div().min_w_0().truncate().child(text));
            } else {
                d = d.child(div().min_w_0().truncate().child(text));
            }
        }
        if !n.paths.is_empty() || !n.vector.is_empty() {
            d = d.child(vector(n, ink));
        }
        d = match n.widget.as_str() {
            "agent_profiles" if self.dialog => {
                if let Some(m) = v.modal.as_ref().filter(|m| matches!(m.kind, Kind::Edit(_))) {
                    d.child(v.profile_controls(m, cx))
                } else {
                    d
                }
            }
            "dialog_body" | "dialog_field" | "form_input" | "form_toggle" if self.dialog => {
                let key = expand(&n.field, item, &self.vars);
                d.child(v.extension_field(self.owner, &n.widget, &key, cx))
            }
            "canvas" => d.child(v.ui_canvas(self.owner, n, cx)),
            "original" => d.children(self.original.take()),
            "location" if v.files.is_some() => d.child(
                Input::new(&v.location)
                    .appearance(false)
                    .bordered(false)
                    .small(),
            ),
            "settings_search" if v.extension_bus.page.is_some() => {
                if let Some(m) = v.modal.as_ref()
                    && let Some((_, input)) = m.fields.iter().rev().nth(1)
                {
                    d.child(Input::new(input).appearance(false).bordered(false).small())
                } else {
                    d
                }
            }
            "logo" => d.child(img("nex/logo.png").size_full()),
            "search" => d.child(
                Input::new(&v.filter)
                    .appearance(false)
                    .bordered(false)
                    .small(),
            ),
            "bell" => d.child(v.bell(cx)),
            "drag" => Client::caption_area(d),
            "resize" => d.child(v.sidebar_resize_handle(cx)),
            _ => d,
        };
        let hover = if n.hover.is_empty() {
            v.c("hover")
        } else {
            color(&n.hover)
        };
        if !n.repeat.is_empty() {
            let data = match n.repeat.as_str() {
                "dialog_fields" if self.dialog => v.dialog_fields(),
                "notifications" if self.dialog => v.notification_items(),
                _ => v.ui_items(&n.repeat, cx),
            };
            let cols = if n.cell_width == 0 {
                n.columns.max(1) as usize
            } else {
                (self.width / n.cell_width as f32)
                    .floor()
                    .clamp(1., n.columns.max(1) as f32) as usize
            };
            for chunk in data.chunks(cols) {
                if self.budget == 0 {
                    break;
                }
                let mut line = div().flex().flex_shrink_0().gap(px(n.gap as f32));
                for entry in chunk {
                    let child = self.build(&n.children[0], entry, cx);
                    if cols == 1 {
                        d = d.children(child);
                    } else {
                        line =
                            line.child(div().flex().flex_col().min_w_0().flex_1().children(child));
                    }
                }
                if cols > 1 {
                    for _ in chunk.len()..cols {
                        line = line.child(div().flex_1());
                    }
                    d = d.child(line);
                }
            }
        } else {
            for c in &n.children {
                d = d.children(self.build(c, item, cx));
            }
        }
        let mut e = d.id(key.clone());
        if n.scroll {
            e = e.overflow_y_scroll();
        }
        if !n.hover.is_empty() {
            e = e.hover(move |d| d.bg(hover));
        }
        if !n.on_hover.is_empty() {
            let owner = self.owner.to_owned();
            let name = n.on_hover.clone();
            let id = item["id"].as_str().unwrap_or_default().to_owned();
            e = e.on_hover(cx.listener(move |v, inside: &bool, w, cx| {
                if !v.extension_bus.suspended {
                    let direction = if *inside { "enter" } else { "leave" };
                    v.dispatch_extension(
                        &owner,
                        &format!("hover:{name}:{direction}"),
                        id.clone(),
                        w,
                        cx,
                    );
                }
            }));
        }
        if !n.click.is_empty() {
            let owner = self.owner.to_owned();
            let dialog = self.dialog;
            let action = n.click.clone();
            let id = if n.target.is_empty() {
                item["id"].as_str().unwrap_or_default().to_owned()
            } else {
                expand(&n.target, item, &self.vars)
            };
            e = e
                .cursor_pointer()
                .on_click(cx.listener(move |v, _: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    if dialog && (action.starts_with("dialog_") || action == "notification_choose")
                    {
                        v.extension_dialog_action(&owner, &action, &id, w, cx);
                    } else {
                        v.ui_click(&owner, &action, &id, w, cx);
                    }
                }));
        }
        let slide = n.slide_px as f32;
        Some(if !n.frames.is_empty() {
            let frames = n.frames.clone();
            let anim = Animation::new(Duration::from_millis(n.duration_ms as u64));
            let anim = if n.looping { anim.repeat() } else { anim };
            let x = n.x as f32;
            let y = n.y as f32;
            e.with_animation(
                SharedString::from(format!("{key}-motion")),
                anim,
                move |d, t| {
                    let p = t.clamp(0., 1.) * (frames.len() - 1) as f32;
                    let i = (p as usize).min(frames.len() - 2);
                    let lerp = |j: usize| {
                        frames[i][j] as f32
                            + (p - i as f32) * (frames[i + 1][j] as f32 - frames[i][j] as f32)
                    };
                    d.left(px(x + lerp(0)))
                        .top(px(y + lerp(1)))
                        .opacity(lerp(2) / 100.)
                },
            )
            .into_any_element()
        } else if n.pulse_ms > 0 {
            let alpha = n.opacity.unwrap_or(100) as f32 / 100.;
            e.with_animation(
                SharedString::from(format!("{key}-pulse")),
                Animation::new(Duration::from_millis(n.pulse_ms as u64)).repeat(),
                move |d, t| d.opacity(alpha * (0.68 + 0.32 * (t * std::f32::consts::TAU).cos())),
            )
            .into_any_element()
        } else if n.fade_ms > 0 {
            e.with_animation(
                SharedString::from(format!("{key}-fade")),
                Animation::new(Duration::from_millis(n.fade_ms as u64)),
                move |d, t| {
                    d.opacity(t)
                        .when(slide != 0., |d| d.relative().left(px(slide * (1. - t))))
                },
            )
            .into_any_element()
        } else {
            e.into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{expand, json};
    #[test]
    fn template_values_are_not_reinterpreted() {
        assert_eq!(
            expand(
                "{name} / {total}",
                &json!({"name":"{total}"}),
                &json!({"total":4})
            ),
            "{total} / 4"
        );
    }
}
