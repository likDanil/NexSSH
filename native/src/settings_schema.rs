//! The sections and controls of SettingsDialog.svelte, backed by native preferences.
use crate::{Choice, SettingRow, i18n, settings::Settings};
use slint::{ModelRc, VecModel};

type Rows<T> = ModelRc<T>;
fn collect_rows<T: Clone + 'static>(items: Vec<T>) -> Rows<T> {
    ModelRc::new(VecModel::from(items))
}

include!("shared/settings_catalog.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    #[test]
    fn every_settings_section_uses_existing_translations_and_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::memory(dir.path());
        settings.set("agentsEnabled", "true").unwrap();
        settings.set("localShell", "custom").unwrap();
        settings.set("editor", "custom").unwrap();
        settings.set("fontFamily", "Consolas").unwrap();
        let fonts = vec!["Consolas".into(), "Courier New".into()];
        let context = Context {
            fonts: Some(&fonts),
            shells: &[],
            editors: &[],
            servers: &[],
            data_dir: dir.path(),
            agents_status: "",
            update_status: "",
            keychain_status: "",
        };
        for language in ["ru", "en"] {
            settings.set("language", language).unwrap();
            let general = rows(&settings, "general", &context);
            let font = general.iter().find(|row| row.key == "fontFamily").unwrap();
            assert_eq!(font.kind, 2);
            assert!(font.choices.iter().any(|choice| choice.value.is_empty()));
            assert!(font.choices.iter().any(|choice| choice.value == "Consolas"));
            for section in SECTIONS {
                for row in rows(&settings, section, &context).iter() {
                    for text in [&row.label, &row.hint] {
                        assert!(
                            ![
                                "settings.",
                                "files.",
                                "agents.",
                                "backup.",
                                "update.",
                                "logs.",
                                "shortcut."
                            ]
                            .iter()
                            .any(|prefix| text.starts_with(prefix)),
                            "{section}: {text}"
                        );
                    }
                    if [2, 8].contains(&row.kind) && !row.value.is_empty() {
                        assert!(
                            row.choices.iter().any(|choice| choice.value == row.value),
                            "{section}: {} = {}",
                            row.key,
                            row.value
                        );
                    }
                }
            }
        }
    }
}
