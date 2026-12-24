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

pub fn tr(key: &str, language: &str) -> String {
    if let Ok(index) = TRANSLATIONS.binary_search_by_key(&key, |row| row.0) {
        let (_, en, ru) = TRANSLATIONS[index];
        return if language == "ru" { ru } else { en }.into();
    }
    key.into()
}
