include!(concat!(env!("OUT_DIR"), "/locales.rs"));

pub fn resolve(language: &str) -> &'static str {
    let system = sys_locale::get_locale().unwrap_or_else(|| "en".into());
    let language = if language == "system" {
        &system
    } else {
        language
    };
    match nexssh_core::i18n::Lang::from_tag(language) {
        Some(nexssh_core::i18n::Lang::Ru) => "ru",
        _ => "en",
    }
}

fn lookup(key: &str, language: &str) -> Option<&'static str> {
    if let Ok(index) = TRANSLATIONS.binary_search_by_key(&key, |row| row.0) {
        let (_, en, ru) = TRANSLATIONS[index];
        return Some(if language == "ru" { ru } else { en });
    }
    None
}

pub fn tr(key: &str, language: &str) -> String {
    lookup(key, language).unwrap_or(key).to_owned()
}

/// Dialogs and background operations use the same application language as core errors.
pub fn ui(key: &'static str) -> &'static str {
    let lang = match nexssh_core::i18n::language() {
        nexssh_core::i18n::Lang::Ru => "ru",
        nexssh_core::i18n::Lang::En => "en",
    };
    lookup(key, lang).unwrap_or(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_confirmation_matches_the_visible_instruction() {
        for (lang, token) in [("en", "YES"), ("ru", "ДА")] {
            assert_eq!(lookup("gpui.yes", lang), Some(token));
            assert!(lookup("gpui.typeYes", lang).unwrap().ends_with(token));
        }
    }

    #[test]
    fn dialog_and_edit_messages_are_localized() {
        for &(key, en, ru) in TRANSLATIONS {
            if key.starts_with("gpui.") || key.starts_with("edit.") {
                assert!(!en.is_empty() && !ru.is_empty(), "{key}");
                assert!(
                    !en.chars().any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё')),
                    "{key}"
                );
                assert_eq!(lookup(key, "ru"), Some(ru));
                assert_eq!(lookup(key, "en"), Some(en));
            }
        }
    }
}
