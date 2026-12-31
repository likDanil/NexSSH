pub fn defaults() -> Value {
    let mut defaults: Value = serde_json::from_str(include_str!(concat!(
        env!("OUT_DIR"),
        "/settings_defaults.json"
    )))
    .expect("generated defaults");
    defaults["overviewView"] = "cards".into();
    defaults["overviewPins"] = serde_json::json!([]);
    defaults["overviewPaused"] = false.into();
    defaults["startupMode"] = "normal".into();
    defaults["tunnelAutoStart"] = false.into();
    defaults["gpuAcceleration"] = false.into();
    defaults["connectionClick"] = "double".into();
    defaults["openTabClick"] = "row".into();
    defaults["showTabCount"] = true.into();
    defaults["scrollToActiveServer"] = true.into();
    defaults["expandActiveGroup"] = false.into();
    defaults["groupActivity"] = true.into();
    defaults["compactNavigation"] = false.into();
    defaults["collapsedQuickGroups"] = serde_json::json!([]);
    defaults["collapsedHomeGroups"] = serde_json::json!([]);
    defaults["showAgentCommands"] = true.into();
    defaults["localAgentAccess"] = "off".into();
    defaults["keyboardIndicators"] = serde_json::json!({
        "preferred": "EN", "fields": true, "status": "warnings", "cursor": true, "warning": true
    });
    defaults
}

fn merge(destination: &mut Value, patch: Value) {
    if let (Some(destination), Some(patch)) = (destination.as_object_mut(), patch.as_object()) {
        for (key, value) in patch {
            if destination.get(key).is_some_and(Value::is_object) && value.is_object() {
                merge(destination.get_mut(key).unwrap(), value.clone());
            } else {
                destination.insert(key.clone(), value.clone());
            }
        }
    }
}

impl Settings {
    pub fn text(&self, key: &str) -> &str {
        self.get(key).and_then(Value::as_str).unwrap_or("")
    }
    pub fn boolean(&self, key: &str) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn number(&self, key: &str) -> f64 {
        self.get(key).and_then(Value::as_f64).unwrap_or(0.0)
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match key.split_once('.') {
            Some((outer, inner)) => self.value.get(outer)?.get(inner),
            None => self.value.get(key),
        }
    }
    pub fn set(&mut self, key: &str, raw: &str) -> Result<(), String> {
        let baseline = defaults();
        let fallback = match key.split_once('.') {
            Some((outer, inner)) => baseline.get(outer).and_then(|v| v.get(inner)),
            None => baseline.get(key),
        }
        .ok_or_else(|| format!("Unknown preference: {key}"))?;
        let value = match fallback {
            Value::String(_) => Value::String(raw.into()),
            Value::Bool(_) => match raw {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => return Err("Expected true or false".into()),
            },
            Value::Number(_) => serde_json::from_str::<Value>(raw)
                .ok()
                .filter(Value::is_number)
                .ok_or("Enter a number")?,
            _ => serde_json::from_str(raw).map_err(|e| e.to_string())?,
        };
        if key.starts_with("highlightColors.") && !valid_color(raw) {
            return Err("Use #RRGGBB".into());
        }
        if key == "localShellCommand" && !raw.trim().is_empty() {
            nexssh_core::LocalCommand::parse(raw, None).map_err(|e| e.to_string())?;
        }
        if self.get(key) == Some(&value) {
            return Ok(());
        }
        match key.split_once('.') {
            Some((outer, inner)) => {
                if !self.value[outer].is_object() {
                    self.value[outer] = Value::Object(Map::new());
                }
                self.value[outer][inner] = value;
            }
            None => self.value[key] = value,
        }
        self.normalize();
        self.dirty = Some(Instant::now());
        Ok(())
    }
    fn normalize(&mut self) {
        let baseline = defaults();
        for (key, fallback) in baseline.as_object().unwrap() {
            if !same_type(&self.value[key], fallback) {
                self.value[key] = fallback.clone();
            }
        }
        let keys = &mut self.value["keyboardIndicators"];
        let preferred = keys["preferred"].as_str().unwrap_or("");
        if !(2..=3).contains(&preferred.len()) || !preferred.bytes().all(|c| c.is_ascii_uppercase())
        {
            keys["preferred"] = "EN".into();
        }
        if !matches!(keys["status"].as_str(), Some("always" | "warnings" | "off")) {
            keys["status"] = "warnings".into();
        }
        for option in ["fields", "cursor", "warning"] {
            if !keys[option].is_boolean() {
                keys[option] = true.into();
            }
        }
        for (key, low, high) in [
            ("fontSize", 9.0, 28.0),
            ("lineHeight", 1.0, 1.5),
            ("sidebarWidth", 190.0, 380.0),
            ("filesWidth", 300.0, 640.0),
            ("scrollback", 1000.0, 100000.0),
            ("agentsPort", 1.0, 65535.0),
        ] {
            let number = self.number(key).clamp(low, high);
            self.value[key] = if number.fract() == 0.0 {
                Value::from(number as u64)
            } else {
                Value::from(number)
            };
        }
        for (key, choices, fallback) in [
            ("language", &["system", "ru", "en"][..], "system"),
            ("localAgentAccess", &["off", "ask", "allow"][..], "off"),
            (
                "theme",
                &["system", "light", "graphite", "black", "navy"][..],
                "light",
            ),
            ("cursorStyle", &["bar", "block", "underline"][..], "bar"),
            ("pasteWarning", &["auto", "always", "never"][..], "auto"),
            ("startupMode", &["normal", "minimized", "tray"][..], "normal"),
            ("closeAction", &["ask", "tray", "quit"][..], "ask"),
            ("restoreTabs", &["ask", "always", "never"][..], "ask"),
            ("openTabClick", &["row","indicator","double"][..], "row"),
            ("connectionClick", &["single", "double"][..], "double"),
            ("filesDoubleClick", &["download", "edit"][..], "download"),
            ("filesSort", &["name", "size", "modified"][..], "name"),
        ] {
            if !choices.contains(&self.text(key)) {
                self.value[key] = fallback.into();
            }
        }
        let fallback = defaults();
        for kind in ["error", "warning", "ok", "info", "debug", "address"] {
            if !self.value["highlightColors"][kind]
                .as_str()
                .is_some_and(valid_color)
            {
                self.value["highlightColors"][kind] = fallback["highlightColors"][kind].clone();
            }
        }
    }
}
fn same_type(value: &Value, fallback: &Value) -> bool {
    matches!(
        (value, fallback),
        (Value::String(_), Value::String(_))
            | (Value::Bool(_), Value::Bool(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::Array(_), Value::Array(_))
            | (Value::Object(_), Value::Object(_))
    ) || fallback.is_null()
}
pub fn valid_color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|c| c.is_ascii_hexdigit())
}
