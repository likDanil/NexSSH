use super::*;

fn validate_tree(node: &Ui, depth: usize, count: &mut usize, repeated: bool) -> Result<()> {
    *count += 1;
    ensure!(depth <= 16 && *count <= 384, "UI too complex");
    ensure!(
        node.columns <= 8
            && node.width_pct <= 100
            && node.height_pct <= 100
            && node.opacity.unwrap_or(100) <= 100
            && node.size <= 256
            && node.fade_ms <= 5000
            && (node.pulse_ms == 0 || (250..=30000).contains(&node.pulse_ms))
            && node.page.is_none_or(|p| p < 12)
            && [node.gap, node.pad, node.px, node.py, node.radius]
                .iter()
                .all(|n| *n <= 1024),
        "Invalid UI dimensions"
    );
    ensure!(
        node.icon.len() <= 64
            && node
                .icon
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid icon"
    );
    ensure!(
        matches!(
            node.widget.as_str(),
            "" | "search"
                | "logo"
                | "bell"
                | "resize"
                | "drag"
                | "original"
                | "dialog_field"
                | "agent_profiles"
                | "dialog_body"
                | "form_input"
                | "form_toggle"
                | "canvas"
                | "location"
                | "settings_search"
        ),
        "Unknown widget"
    );
    ensure!(
        matches!(
            node.repeat.as_str(),
            "" | "servers"
                | "profiles"
                | "buckets"
                | "tabs"
                | "groups"
                | "files"
                | "settings"
                | "dialog_fields"
                | "notifications"
        ) && (node.repeat.is_empty() || (!repeated && node.children.len() == 1)),
        "Invalid UI repeater"
    );
    ensure!(
        node.paths.len() <= 64
            && node.paths.iter().all(|p| (2..=256).contains(&p.len()))
            && node.vector.len() <= 4096
            && node.stroke <= 32,
        "Invalid vector"
    );
    ensure!(node.target.len() <= 1024, "UI target too long");
    ensure!(
        !(node.widget == "original"
            && (repeated || !node.repeat.is_empty() || !node.children.is_empty())),
        "Original must be a single leaf"
    );
    ensure!(
        node.palette.len() <= 18
            && node.palette.iter().all(|n| *n <= 0xffffff)
            && matches!(node.cursor.as_str(), "" | "block" | "bar" | "underline"),
        "Invalid terminal style"
    );
    ensure!(
        node.frames.is_empty()
            || ((2..=64).contains(&node.frames.len())
                && (100..=30000).contains(&node.duration_ms)
                && node.frames.iter().all(|f| (0..=100).contains(&f[2]))),
        "Invalid keyframes"
    );
    ensure!(
        node.on_hover.len() <= 64
            && node
                .on_hover
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "Invalid hover event"
    );
    ensure!(
        node.keys.len() <= 32 && node.keys.iter().all(|k| !k.is_empty() && k.len() <= 32),
        "Invalid canvas keys"
    );
    if node.widget == "canvas" {
        ensure!(
            !node.canvas_id.is_empty()
                && node.canvas_id.len() <= 64
                && node
                    .canvas_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && node.canvas_data.len() <= 8192
                && !repeated
                && node.children.is_empty(),
            "Invalid canvas"
        );
    }
    let a = node.click.as_str();
    ensure!(
        matches!(
            a,
            "" | "panel"
                | "sidebar"
                | "settings"
                | "quick"
                | "shell"
                | "local"
                | "add"
                | "add_s3"
                | "import"
                | "clear"
                | "check"
                | "pause"
                | "pins"
                | "activity"
                | "tabs"
                | "connect"
                | "edit"
                | "pin"
                | "files"
                | "bucket"
                | "edit_bucket"
                | "select"
                | "home"
                | "dismiss_settings"
                | "settings_page"
                | "zoom_in"
                | "zoom_out"
                | "zoom_reset"
                | "status"
                | "fullscreen"
                | "close_tab"
                | "tab_options"
                | "next_tab"
                | "previous_tab"
                | "reconnect"
                | "find"
                | "copy"
                | "paste"
                | "history"
                | "forward"
                | "toggle_files"
                | "file_up"
                | "file_refresh"
                | "file_open"
                | "file_select"
                | "file_download"
                | "file_upload"
                | "file_menu"
                | "file_folder"
                | "file_rename"
                | "file_remove"
                | "file_mode"
                | "file_edit"
                | "file_detach"
                | "file_close"
                | "file_sort_name"
                | "file_sort_size"
                | "file_sort_date"
                | "dialog_open"
                | "dialog_submit"
                | "dialog_cancel"
                | "dialog_native"
                | "dialog_action"
                | "notice"
                | "notification_choose"
        ) || a.strip_prefix("event:").is_some_and(|k| !k.is_empty()
            && k.len() <= 64
            && !k.starts_with("app:")
            && !k.starts_with("host:")
            && k != "open"),
        "Unknown UI action"
    );
    for child in &node.children {
        validate_tree(child, depth + 1, count, repeated || !node.repeat.is_empty())?;
    }
    Ok(())
}

#[test]
fn stable_slots_validate_templates_motion_and_native_content() {
    let m: Manifest =
        toml::from_str("api=1\nid='test.layout'\nname='Test'\nversion='1.0.0'\npermissions=['ui']").unwrap();
    let mut m = m;
    m.native = Some(DirectSpec {
        target: "x86_64-pc-windows-msvc".into(),
        abi: Some("stable-1".into()),
        dll_sha256: String::new(),
        host_sha256: String::new(),
        fingerprint: String::new(),
    });
    let original = || Ui {
        widget: "original".into(),
        ..Ui::default()
    };
    let allowed = |tree: Ui| check_access(&m, &[tree.mount(Slot::Terminal)], true, false).is_ok();
    assert!(allowed(Ui {
        children: vec![original()],
        cursor: "bar".into(),
        palette: vec![0xff1122],
        ..Ui::default()
    }));
    assert!(!allowed(Ui {
        children: vec![original(), original()],
        ..Ui::default()
    }));
    assert!(!allowed(Ui {
        repeat: "files".into(),
        children: vec![original()],
        ..Ui::default()
    }));
    assert!(!allowed(Ui {
        frames: vec![[0, 0, 20], [1, 1, 101]],
        duration_ms: 200,
        ..Ui::default()
    }));
    assert!(!allowed(Ui {
        page: Some(12),
        ..Ui::default()
    }));
    assert!(!allowed(Ui {
        palette: vec![0x1000000],
        ..Ui::default()
    }));
    assert!(allowed(Ui {
        click: "file_download".into(),
        ..Ui::default()
    }));
}

#[test]
fn rejects_unsafe_or_unbounded_trees() {
    let valid = |u: &Ui| validate_tree(u, 0, &mut 0, false).is_ok();
    let mut u = Ui::default();
    u.click = "event:hello".into();
    assert!(valid(&u));
    u.click = "event:host:read".into();
    assert!(!valid(&u));
    u.click.clear();
    u.icon = "../secret".into();
    assert!(!valid(&u));
    u.icon.clear();
    u.repeat = "servers".into();
    assert!(!valid(&u));
    u.children.push(Ui::default());
    assert!(valid(&u));
    u.children[0].repeat = "servers".into();
    u.children[0].children.push(Ui::default());
    assert!(!valid(&u));
    let mut deep = Ui::default();
    for _ in 0..18 {
        deep = Ui {
            children: vec![deep],
            ..Default::default()
        };
    }
    assert!(!valid(&deep));
}

#[test]
fn rejects_invalid_layouts() {
    let invalid = |blocks: Vec<Block>| validate(&blocks, 0, &mut 0, &mut 0).is_err();
    assert!(invalid(vec![Block::Progress(101)]));
    assert!(invalid(vec![Block::Button("Button".into(), "open".into())]));
    assert!(invalid(vec![
        Block::Input("A".into()),
        Block::Row(vec![Block::Input("B".into())])
    ]));
    assert!(invalid((0..101).map(|_| Block::Divider).collect()));
    let deep = (0..6).fold(Block::Divider, |block, _| Block::Column(vec![block]));
    assert!(invalid(vec![deep]));
}

fn validate(blocks: &[Block], depth: u8, count: &mut usize, inputs: &mut usize) -> Result<()> {
    *count += blocks.len();
    ensure!(depth <= 5 && *count <= 100, "Panel too complex");
    for block in blocks {
        match block {
            Block::Button(label, key) => ensure!(
                !key.is_empty()
                    && key != "open"
                    && key.len() <= 64
                    && !label.trim().is_empty()
                    && label.len() <= 160,
                "Invalid button"
            ),
            Block::Input(_) => {
                *inputs += 1;
                ensure!(*inputs <= 1, "Only one input is supported");
            }
            Block::Row(children) | Block::Column(children) | Block::Mount(_, _, children) => {
                validate(children, depth + 1, count, inputs)?
            }
            Block::Progress(value) => ensure!(*value <= 100, "Invalid progress"),
            _ => {}
        }
    }
    Ok(())
}

fn validate_dialog(tree: &Ui) -> Result<()> {
    fn key(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    }
    fn fields(
        n: &Ui,
        custom: bool,
        repeated: bool,
        names: &mut std::collections::BTreeSet<String>,
    ) -> Result<()> {
        if matches!(n.widget.as_str(), "form_input" | "form_toggle") {
            ensure!(
                custom
                    && !repeated
                    && n.repeat.is_empty()
                    && n.children.is_empty()
                    && key(&n.field)
                    && names.insert(n.field.clone())
                    && names.len() <= 24
                    && n.initial.len() <= 2048,
                "Invalid or duplicate custom field"
            );
        }
        for child in &n.children {
            fields(child, custom, repeated || !n.repeat.is_empty(), names)?;
        }
        Ok(())
    }
    ensure!(
        !(tree.contains_widget("original") && tree.contains_widget("dialog_field")),
        "Cannot mount a native field twice"
    );
    let custom = tree.dialog.strip_prefix("custom:");
    ensure!(
        custom.map_or_else(|| key(&tree.dialog) || tree.dialog == "*", key)
            && matches!(
                tree.position.as_str(),
                "" | "center"
                    | "top"
                    | "bottom"
                    | "left"
                    | "right"
                    | "anchor"
                    | "screen"
                    | "absolute"
            ),
        "Invalid dialog name or position"
    );
    ensure!(
        custom.is_none() || !tree.contains_widget("original"),
        "Custom forms have no original"
    );
    fields(tree, custom.is_some(), false, &mut Default::default())
}

#[test]
fn dialog_forms_are_scoped_and_bounded() {
    fn valid(v: serde_json::Value) -> bool {
        let n = Ui::from_json(v).unwrap();
        validate_dialog(&n).is_ok() && validate_tree(&n, 0, &mut 0, false).is_ok()
    }
    use serde_json::json;
    let input = json!({"widget":"form_input","field":"title","required":true});
    assert!(valid(
        json!({"dialog":"custom:studio","position":"right","children":[input,{"widget":"form_toggle","field":"active"}]})
    ));
    assert!(valid(
        json!({"dialog":"*","repeat":"dialog_fields","children":[{"widget":"dialog_field","field":"{id}"}]})
    ));
    assert!(!valid(
        json!({"dialog":"custom:studio","children":[input,input]})
    ));
    assert!(!valid(json!({"dialog":"edit","children":[input]})));
    assert!(!valid(
        json!({"dialog":"custom:studio","repeat":"servers","children":[input]})
    ));
    assert!(!valid(
        json!({"dialog":"custom:studio","widget":"original"})
    ));
    assert!(!valid(json!({"dialog":"custom:"})));
    assert!(!valid(
        json!({"dialog":"quick","children":[{"widget":"original"},{"widget":"dialog_field","field":"0"}]})
    ));
}

fn count_originals(tree: &Ui) -> usize {
    usize::from(tree.widget == "original")
        + tree.children.iter().map(count_originals).sum::<usize>()
}

fn check_access(m: &Manifest, blocks: &[Block], root: bool, mounted: bool) -> Result<()> {
    for b in blocks {
        match b {
            Block::OpenDialog(key) => ensure!(
                root && m.permissions.contains("ui")
                    && m.native.as_ref().is_some_and(DirectSpec::stable)
                    && !key.is_empty()
                    && key.len() <= 64
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                "Invalid custom dialog"
            ),
            Block::Invoke(action) => ensure!(
                root && m.permissions.contains("canvas")
                    && m.permissions.contains("ui")
                    && matches!(
                        action.as_str(),
                        "home"
                            | "sidebar"
                            | "settings"
                            | "tabs"
                            | "next_tab"
                            | "previous_tab"
                            | "zoom_in"
                            | "zoom_out"
                            | "zoom_reset"
                            | "find"
                            | "toggle_files"
                    ),
                "Invalid canvas action"
            ),
            Block::Mount(slot, placement, children) => {
                if matches!(
                    slot,
                    Slot::Dialog | Slot::Notice | Slot::MenuItem | Slot::Popup
                ) {
                    let [Block::Ui(tree)] = children.as_slice() else {
                        anyhow::bail!("Expected UI template")
                    };
                    ensure!(*placement == Placement::Replace, "Expected replacement");
                    if *slot == Slot::Popup {
                        ensure!(
                            tree.contains_widget("original"),
                            "Popup must embed original"
                        );
                    }
                    if *slot == Slot::Dialog {
                        validate_dialog(tree)?;
                    }
                }
                if *slot == Slot::Setting {
                    ensure!(
                        *placement == Placement::Replace
                            && matches!(children.as_slice(), [Block::Ui(_)]),
                        "Setting requires one replacement template"
                    );
                }
                if let [Block::Ui(tree)] = children.as_slice() {
                    let originals = count_originals(tree);
                    ensure!(
                        originals <= 1 && (originals == 0 || *placement == Placement::Replace),
                        "Original requires a single replacement"
                    );
                }
                if matches!(
                    slot,
                    Slot::Terminal
                        | Slot::Storage
                        | Slot::Files
                        | Slot::Commands
                        | Slot::Settings
                        | Slot::Setting
                        | Slot::SettingsPage
                        | Slot::SettingsNav
                ) {
                    ensure!(
                        m.native.as_ref().is_some_and(DirectSpec::stable),
                        "This slot requires Stable DLL"
                    );
                }
                ensure!(
                    root && m.permissions.contains("ui"),
                    "Requires ui and a top-level mount"
                );
                check_access(m, children, false, true)?;
            }
            Block::Ui(tree) => {
                ensure!(
                    m.permissions.contains("ui")
                        && m.native.as_ref().is_some_and(DirectSpec::stable),
                    "UI trees require Stable DLL and ui"
                );
                validate_tree(tree, 0, &mut 0, false)?;
                ensure!(
                    m.permissions.contains("canvas")
                        || (!tree.paint_terminal && !tree.contains_widget("canvas")),
                    "Missing canvas permission"
                );
            }
            Block::Row(children) | Block::Column(children) => {
                check_access(m, children, false, mounted)?
            }
            Block::Input(_) if mounted => anyhow::bail!("Input is only allowed in the panel"),
            Block::Request(r) => {
                ensure!(
                    m.permissions.contains(r.permission()),
                    "Missing permission {}",
                    r.permission()
                );
                match r {
                    Request::Ssh(command) => ensure!(
                        !command.is_empty()
                            && command.len() <= 512
                            && command.bytes().all(|c| matches!(c, 32..=126)),
                        "Expected a single printable ASCII command"
                    ),
                    Request::HttpsGet(url) | Request::HttpsPost(url, _) => ensure!(
                        url.len() <= 512
                            && url.starts_with("https://")
                            && url.bytes().all(|c| matches!(c, 33..=126)),
                        "Invalid HTTPS URL"
                    ),
                    _ => {}
                }
            }
            Block::Button(_, key) => ensure!(
                !key.starts_with("app:") && !key.starts_with("host:"),
                "Reserved button key"
            ),
            _ => {}
        }
    }
    Ok(())
}

impl Registry {
    pub(super) fn state_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("state-{id}.txt"))
    }

    pub fn panel(&self, id: &str, mut event: Event) -> Result<View> {
        ensure!(self.enabled(id), "Disabled extension");
        ensure!(event.input.len() <= 4096, "Input exceeds 4096 bytes");
        let m = &self.items[id];
        ensure!(m.dock.is_some(), "Invalid panel");
        let path = self.state_path(id);
        event.state = if path.try_exists()? {
            let mut s = String::new();
            fs::File::open(&path)?.take(8193).read_to_string(&mut s)?;
            ensure!(s.len() <= 8192, "Invalid stored state");
            s
        } else {
            String::new()
        };
        let request = serde_json::to_vec(&event)?;
        let output = if let Some(handler) = self.stable_handlers.get(id) {
            handler(&request)?
        } else {
            let (actual, code) = parse(fs::File::open(self.path(id))?, true)?;
            ensure!(&actual == m && m.native.is_none(), "Invalid panel");
            runtime::execute(&code, runtime::Call::Panel(Some(&request)))?
        };
        let view: View = serde_json::from_str(&output)?;
        validate(&view.blocks, 0, &mut 0, &mut 0)?;
        check_access(m, &view.blocks, true, false)?;
        let invokes = view
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Invoke(_)))
            .count();
        let opens = view
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::OpenDialog(_)))
            .count();
        if opens != 0 {
            ensure!(
                opens == 1
                    && invokes == 0
                    && (event.action == "app:shortcut"
                        || (!event.action.starts_with("app:")
                            && !event.action.starts_with("hover:")
                            && !event.action.starts_with("host:"))),
                "Invalid dialog dispatch"
            );
        }
        if invokes != 0 {
            ensure!(
                invokes == 1
                    && self.stable_handlers.contains_key(id)
                    && matches!(
                        event
                            .action
                            .strip_prefix("canvas:")
                            .and_then(|s| s.split_once(':')),
                        Some((_, "down" | "right" | "key"))
                    ),
                "Invoke requires one canvas gesture"
            );
        }
        ensure!(view.state.len() <= 8192, "State exceeds 8192 bytes");
        if view.state != event.state {
            let mut temp = NamedTempFile::new_in(&self.dir)?;
            temp.write_all(view.state.as_bytes())?;
            temp.persist(path)?;
        }
        Ok(view)
    }
}
