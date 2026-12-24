use crate::{AppWindow, I18n};
use slint::ComponentHandle;
include!("shared/translations.rs");

pub fn init(ui: &AppWindow, language: &str) {
    ui.global::<I18n>()
        .on_translate(|key, language| tr(&key, &language).into());
    apply(ui, language);
}

pub fn apply(ui: &AppWindow, language: &str) {
    let language = resolve(language);
    ui.global::<I18n>().set_language(language.into());
    nexssh_core::i18n::set_language(nexssh_core::i18n::Lang::from_tag(language).unwrap());
}
