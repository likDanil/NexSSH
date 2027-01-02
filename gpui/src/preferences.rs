use crate::i18n;
use serde_json::{Map, Value};
use std::time::Instant;

pub struct Settings {
    pub value: Value,
    dirty: Option<Instant>,
}
include!("shared/preferences.rs");

impl Settings {
    pub fn load(dir: &std::path::Path) -> std::io::Result<Self> {
        let read = |name: &str| -> std::io::Result<Value> {
            match std::fs::read(dir.join(name)) {
                Ok(data) => Ok(serde_json::from_slice(&data)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
                Err(e) => Err(e),
            }
        };
        Ok(Self::from_profiles(
            read("settings.json")?,
            read("native-settings.json")?,
            &read("gpui-settings.json")?,
        ))
    }
    pub fn from_profiles(legacy: Value, native: Value, prefs: &Value) -> Self {
        let mut value = defaults();
        for profile in [legacy, native, prefs["options"].clone()] {
            if let Some(fields) = profile.as_object() {
                for (key, item) in fields {
                    if matches!(
                        key.as_str(),
                        "activityCenter" | "connectionRules" | "markers"
                    ) || value.get(key).is_some()
                    {
                        merge(&mut value, serde_json::json!({(key):item}));
                    }
                }
            }
        }
        let mut result = Self { value, dirty: None };
        result.normalize();
        // Agent profile grants are local and cannot be inherited from legacy settings.
        result.value["agentProfiles"]=prefs["options"]["agentProfiles"].as_object().cloned().unwrap_or_default().into();
        if result.text("localAgentAccess") == "allow"
            && prefs["options"]["localAgentAccess"].as_str() != Some("allow")
        {
            result.value["localAgentAccess"] = "off".into();
        }
        // Only a GPUI opt-in may start the GPUI listener.
        for key in ["remoteAutoStart", "remoteVpnEnabled"] {
            result.value[key] = prefs["options"][key].as_bool().unwrap_or(false).into();
        }
        result.value["remoteVpnNetworks"] = prefs["options"]["remoteVpnNetworks"]
            .as_str().unwrap_or_default().into();
        result.value["agentsEnabled"] = prefs["options"]["agentsEnabled"]
            .as_bool()
            .unwrap_or(false)
            .into();
        result
            .value
            .as_object_mut()
            .unwrap()
            .remove("gpuAcceleration");
        result
    }
}

#[allow(clippy::useless_conversion)]
pub mod catalog {
    use super::{Settings, i18n};
    pub struct Choice {
        pub label: String,
        pub value: String,
    }
    pub struct SettingRow {
        pub key: String,
        pub label: String,
        pub hint: String,
        pub value: String,
        pub kind: i32,
        pub checked: bool,
        pub enabled: bool,
        pub choices: Vec<Choice>,
    }
    type Rows<T> = Vec<T>;
    fn collect_rows<T>(items: Vec<T>) -> Rows<T> {
        items
    }
    include!("shared/settings_catalog.rs");
}

impl Settings {
    pub fn association(
        &mut self,
        index: Option<usize>,
        extensions: &str,
        editor: &str,
        command: &str,
    ) {
        let mut rules = self.value["editorAssociations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let extensions = extensions
            .split([',', ';', ' '])
            .map(|s| s.trim().trim_start_matches("*.").to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(i) = index.filter(|i| *i < rules.len()) {
            rules.remove(i);
        }
        if !extensions.is_empty() {
            for rule in &mut rules {
                if let Some(list) = rule["extensions"].as_array_mut() {
                    list.retain(|v| !extensions.contains(v.as_str().unwrap_or("")))
                }
            }
            rules.retain(|r| r["extensions"].as_array().is_some_and(|a| !a.is_empty()));
            rules.push(
                serde_json::json!({"extensions":extensions,"editor":editor,"command":command}),
            );
        }
        self.value["editorAssociations"] = rules.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_full_access_is_restored_from_saved_gpui_options() {
        let mut settings = Settings::from_profiles(Value::Null, Value::Null, &Value::Null);
        assert_eq!(settings.text("localAgentAccess"), "off");
        for mode in ["allow", "ask", "off"] {
            settings.set("localAgentAccess", mode).unwrap();
            let prefs = json!({"options": settings.value});
            let reloaded = Settings::from_profiles(Value::Null, Value::Null, &prefs);
            assert_eq!(reloaded.text("localAgentAccess"), mode);
        }
        let imported = json!({"localAgentAccess": "allow"});
        let settings = Settings::from_profiles(imported, Value::Null, &Value::Null);
        assert_eq!(settings.text("localAgentAccess"), "off");
    }

    #[test]
    fn remote_access_requires_local_opt_in() {
        let options = json!({"remoteAutoStart":true,"remoteVpnEnabled":true,"remoteVpnNetworks":"10.1.1.2"});
        let imported = Settings::from_profiles(options.clone(), options.clone(), &Value::Null);
        assert!(!imported.boolean("remoteAutoStart") && !imported.boolean("remoteVpnEnabled"));
        assert_eq!(imported.text("remoteVpnNetworks"), "");
        let local = Settings::from_profiles(Value::Null, Value::Null, &json!({"options":options}));
        assert!(local.boolean("remoteAutoStart") && local.boolean("remoteVpnEnabled"));
        assert_eq!(local.text("remoteVpnNetworks"), "10.1.1.2");
    }
    #[test]
    fn only_the_window_mode_is_portable() {
        for (raw, expected) in [
            ("normal", "normal"),
            ("minimized", "minimized"),
            ("tray", "tray"),
            ("unknown", "normal"),
        ] {
            let prefs = json!({"options": {"startupMode": raw, "startWithWindows": true}});
            let settings = Settings::from_profiles(Value::Null, Value::Null, &prefs);
            assert_eq!(settings.text("startupMode"), expected);
            assert!(settings.get("startWithWindows").is_none());
        }
    }

    #[test]
    fn sidebar_options_are_independent_of_opening_new_servers() {
        let load = |options| {
            Settings::from_profiles(Value::Null, Value::Null, &json!({"options":options}))
        };
        let mut s = load(
            json!({"connectionClick":"single", "openTabClick":"invalid","showTabCount":"bad"}),
        );
        assert_eq!(s.text("openTabClick"), "row");
        assert!(
            s.boolean("showTabCount")
                && s.boolean("scrollToActiveServer")
                && s.boolean("groupActivity")
        );
        assert!(!s.boolean("expandActiveGroup"));
        s.set("openTabClick", "indicator").unwrap();
        s.set("showTabCount", "false").unwrap();
        s.set("expandActiveGroup", "true").unwrap();
        let s = load(s.value);
        assert_eq!(s.text("openTabClick"), "indicator");
        assert_eq!(s.text("connectionClick"), "single");
        assert!(!s.boolean("showTabCount") && s.boolean("expandActiveGroup"));
    }

    #[test]
    fn keyboard_defaults_and_independent_overrides() {
        let load = |options| {
            Settings::from_profiles(Value::Null, Value::Null, &json!({"options":options}))
        };
        let mut settings = load(
            json!({"keyboardIndicators":{"preferred":"invalid","status":false,"cursor":null}}),
        );
        assert_eq!(settings.text("keyboardIndicators.preferred"), "EN");
        assert_eq!(settings.text("keyboardIndicators.status"), "warnings");
        for key in ["fields", "cursor", "warning"] {
            assert!(settings.boolean(&format!("keyboardIndicators.{key}")));
        }
        settings.set("keyboardIndicators.status", "off").unwrap();
        settings.set("keyboardIndicators.preferred", "RU").unwrap();
        settings.set("keyboardIndicators.warning", "false").unwrap();
        let reloaded = load(settings.value);
        assert_eq!(reloaded.text("keyboardIndicators.preferred"), "RU");
        assert_eq!(reloaded.text("keyboardIndicators.status"), "off");
        assert!(!reloaded.boolean("keyboardIndicators.warning"));
        assert!(reloaded.boolean("keyboardIndicators.cursor"));
    }
    #[test]
    fn restore_group_and_server_colors_from_saved_options() {
        let colors = json!({
            "group": {"Network": "53bdba"},
            "server": {"backup": "e6bc54"}
        });
        let prefs = json!({"options": {"markers": colors}});
        let settings = Settings::from_profiles(Value::Null, Value::Null, &prefs);
        assert_eq!(settings.value["markers"], colors);
    }

    #[test]
    fn migrate_settings_and_keep_renderer_out_of_the_ui() {
        let mut settings = Settings::from_profiles(
            json!({"language":"en","gpuAcceleration":true,"fontSize":18,"password":"ignore"}),
            json!({"fontSize":21}),
            &json!({"options":{"fontSize":23}}),
        );
        assert_eq!(settings.number("fontSize"), 23.);
        assert!(settings.value.get("password").is_none());
        assert!(settings.value.get("gpuAcceleration").is_none());
        settings.set("highlightColors.warning", "#C0D0E0").unwrap();
        assert!(settings.set("highlightColors.warning", "#123").is_err());
        assert_eq!(settings.text("highlightColors.warning"), "#C0D0E0");
        settings.set("scrollback", "999999").unwrap();
        assert_eq!(settings.number("scrollback"), 100000.);
        let context = catalog::Context {
            fonts: Some(&[]),
            shells: &[],
            editors: &[],
            data_dir: std::path::Path::new("."),
            agents_status: "",
            servers: &[],
            update_status: "",
            keychain_status: "",
            #[cfg(windows)]
            start_with_windows: Some(false),
        };
        #[cfg(windows)]
        for state in [None, Some(false), Some(true)] {
            let current = catalog::Context {
                start_with_windows: state,
                ..context
            };
            let rows = catalog::rows(&settings, "general", &current);
            let switch = rows.iter().find(|r| r.key == "startWithWindows").unwrap();
            let mode = rows.iter().find(|r| r.key == "startupMode").unwrap();
            assert_eq!(switch.enabled, state.is_some());
            assert_eq!(switch.checked, state == Some(true));
            assert_eq!(mode.enabled, switch.checked);
            assert_eq!(mode.choices.len(), 3);
            assert_eq!(mode.value, "normal");
        }
        for lang in ["ru", "en"] {
            settings.set("language", lang).unwrap();
            for section in catalog::SECTIONS {
                let rows = catalog::rows(&settings, section, &context);
                assert!(!rows.is_empty());
                for row in rows {
                    assert_ne!(row.key, "gpuAcceleration");
                    assert!(!row.label.starts_with("settings."));
                }
            }
        }
    }
    #[test]
    fn matching_extensions_move_to_the_new_editor() {
        let mut settings = Settings::from_profiles(Value::Null, Value::Null, &Value::Null);
        settings.association(None, "*.TXT; log", "system", "");
        settings.association(None, "log,ini", "custom", "code {file}");
        assert_eq!(
            settings.value["editorAssociations"][0]["extensions"],
            json!(["txt"])
        );
        settings.association(Some(0), "", "", "");
        assert_eq!(
            settings.value["editorAssociations"][0]["extensions"],
            json!(["ini", "log"])
        );
    }
}
