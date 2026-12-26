//! Keyboard indicators are local to the window. Never inspect password characters,
//! switch layouts or send input to the terminal.
use super::*;
use gpui::prelude::*;
use layout::row;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Mode {
    language: SharedString,
    caps: bool,
    #[cfg(windows)]
    layout: usize,
}

#[cfg(windows)]
mod platform {
    use super::{App, Mode, Window};
    use windows::Win32::{
        Globalization::{GetLocaleInfoW, LOCALE_SISO639LANGNAME},
        UI::Input::KeyboardAndMouse::{
            GetKeyState, GetKeyboardLayout, GetKeyboardLayoutList, HKL, VK_CAPITAL,
        },
    };

    // The low word of an HKL is a LANGID. The high word identifies a layout
    // variant. Keep the whole HKL to notice a switch even within one language.
    fn language(layout: usize) -> Option<String> {
        let lang = u32::from(layout as u16);
        if lang == 0 {
            return None;
        }
        let mut name = [0u16; 9];
        let n = unsafe { GetLocaleInfoW(lang, LOCALE_SISO639LANGNAME, Some(&mut name)) };
        if n <= 1 {
            return None;
        }
        let code = String::from_utf16(&name[..n as usize - 1]).ok()?;
        ((2..=3).contains(&code.len()) && code.bytes().all(|c| c.is_ascii_alphabetic()))
            .then(|| code.to_ascii_uppercase())
    }

    pub(super) fn read(_: &Window, _: &App, previous: Option<&Mode>) -> Option<Mode> {
        // Called on the GPUI thread that receives input, including after Alt+Tab.
        let layout = unsafe { GetKeyboardLayout(0) }.0 as usize;
        let caps = unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0;
        let language = if let Some(old) = previous.filter(|m| m.layout == layout) {
            old.language.clone()
        } else {
            language(layout).unwrap_or_else(|| "?".into()).into()
        };
        Some(Mode {
            language,
            caps,
            layout,
        })
    }

    pub(super) fn installed(codes: &mut Vec<String>) {
        let count = unsafe { GetKeyboardLayoutList(None) };
        if count <= 0 {
            return;
        }
        let mut layouts = vec![HKL::default(); count as usize];
        let copied = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
        codes.extend(
            layouts
                .into_iter()
                .take(copied.max(0) as usize)
                .filter_map(|h| language(h.0 as usize)),
        );
    }

    #[cfg(test)]
    #[test]
    fn language_uses_only_the_input_language_word() {
        assert_eq!(language(0x04090409).as_deref(), Some("EN"));
        assert_eq!(language(0x04090419).as_deref(), Some("RU"));
        assert_eq!(language(0x0809).as_deref(), Some("EN"));
        assert_eq!(language(0x0407).as_deref(), Some("DE"));
        assert_eq!(language(0), None);
        let mut codes = Vec::new();
        installed(&mut codes);
        assert!(!codes.is_empty());
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub(super) fn read(w: &Window, cx: &App, _: Option<&Mode>) -> Option<Mode> {
        // GPUI exposes display names, not LANGIDs. Avoid guessing unknown layouts.
        let name = cx.keyboard_layout().name().split(" (").next()?;
        let code = match name {
            "English" | "US" | "U.S." | "ABC" => "EN",
            "Russian" => "RU",
            "Ukrainian" => "UK",
            "German" => "DE",
            "French" => "FR",
            "Spanish" => "ES",
            _ => return None,
        };
        Some(Mode {
            language: code.into(),
            caps: w.capslock().on,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Field,
    Status,
    Cursor,
}

// Anchor just below the prompt when possible so that the last lines of
// output remain readable. Fall back above it near the bottom of the pane.
pub(crate) fn hint_top(row: u16, rows: u16, line_height: f32) -> Option<f32> {
    let y = 13. + f32::from(row) * line_height;
    let below = y + line_height + 2.;
    if below + 23. <= 13. + f32::from(rows) * line_height + 11. {
        Some(below)
    } else if y >= 26. {
        Some(y - 26.)
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Parts {
    language: bool,
    caps: bool,
    mismatch: bool,
}

impl Mode {
    fn parts(&self, preferred: &str, display: &str) -> Option<Parts> {
        let mismatch = self.language.as_ref() != preferred;
        let all = display == "always";
        if !all && (display == "off" || !(mismatch || self.caps)) {
            return None;
        }
        Some(Parts {
            language: all || mismatch,
            caps: all || self.caps,
            mismatch,
        })
    }
}

impl Client {
    pub(crate) fn sync_keyboard(&mut self, w: &Window, cx: &mut Context<Self>) {
        if !w.is_window_active() {
            return;
        }
        let mode = platform::read(w, cx, self.keyboard.as_ref());
        if self.keyboard == mode {
            return;
        }
        if self.keyboard.is_some()
            && mode.is_some()
            && let Some(m) = self.modal.as_mut()
        {
            m.keyboard_changed();
        }
        self.keyboard = mode;
        cx.notify();
    }

    pub(crate) fn keyboard_badge(&self, place: Place) -> Option<Div> {
        let mode = self.keyboard.as_ref()?;
        let display = match place {
            Place::Status => self.options.text("keyboardIndicators.status"),
            Place::Field if !self.options.boolean("keyboardIndicators.fields") => return None,
            Place::Cursor if !self.options.boolean("keyboardIndicators.cursor") => return None,
            _ => "always",
        };
        let parts = mode.parts(self.options.text("keyboardIndicators.preferred"), display)?;
        let part = |label: SharedString, warning: bool| {
            div()
                .text_color(self.c(if warning { "amber" } else { "text-2" }))
                .when(warning, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(label)
        };
        let caps = if mode.caps {
            self.tr("Caps вкл.", "Caps on")
        } else {
            self.tr("Caps выкл.", "Caps off")
        };
        Some(
            row()
                .flex_shrink_0()
                .gap(px(8.))
                .text_size(px(11.5))
                .line_height(px(16.))
                .whitespace_nowrap()
                .when(parts.language, |r| {
                    r.child(part(mode.language.clone(), parts.mismatch))
                })
                .when(parts.caps, |r| r.child(part(caps.into(), mode.caps))),
        )
    }

    fn set_indicator(&mut self, key: &str, value: &str) {
        if self.options.set(key, value).is_ok() {
            self.save();
        }
    }

    pub(crate) fn keyboard_settings(&self, cx: &mut Context<Self>) -> Div {
        let pref = self.options.text("keyboardIndicators.preferred");
        let mut choices = vec![String::from("EN"), String::from("RU"), pref.to_string()];
        #[cfg(windows)]
        platform::installed(&mut choices);
        if let Some(mode) = &self.keyboard
            && mode.language.as_ref() != "?"
        {
            choices.push(mode.language.to_string());
        }
        choices.sort();
        choices.dedup();
        let languages = choices.into_iter().map(|s| (s.clone(), s)).collect();
        let toggle = |key: &'static str,
                      label: &'static str,
                      detail: &'static str,
                      cx: &mut Context<Self>| {
            let on = self.options.boolean(key);
            self.setting(
                label,
                detail,
                self.switch(key, on, cx, move |v| {
                    v.set_indicator(key, if on { "false" } else { "true" })
                }),
            )
        };
        let status = vec![
            ("always".into(), self.tr("Всегда", "Always").to_owned()),
            (
                "warnings".into(),
                self.tr("Только предупреждения", "Warnings only").to_owned(),
            ),
            ("off".into(), self.tr("Не показывать", "Off").to_owned()),
        ];
        div().flex().flex_col().flex_shrink_0().w_full().mt_3()
            .child(div().py_2().font_weight(FontWeight::SEMIBOLD)
                .child(self.tr("Клавиатура", "Keyboard")))
            .child(self.setting(
                self.tr("Предпочтительная раскладка паролей", "Preferred password layout"),
                self.tr("Другой язык ввода подсвечивается. Раскладка не переключается автоматически.",
                        "Highlights a different input language. Your layout stays unchanged."),
                self.dropdown("password-layout", pref, 106., languages, cx,
                    |v, code, _, _| v.set_indicator("keyboardIndicators.preferred", code))
            ))
            .child(toggle("keyboardIndicators.fields",
                self.tr("Раскладка и Caps Lock в полях паролей", "Layout and Caps Lock in password fields"), "", cx))
            .child(self.setting(
                self.tr("Индикация в строке состояния", "Terminal status bar"),
                self.tr("Предупреждать при другой раскладке или включённом Caps Lock.",
                    "Warn when the layout differs or Caps Lock is on."),
                self.dropdown("keyboard-status", self.options.text("keyboardIndicators.status"),
                    216., status, cx, |v, code, _, _| v.set_indicator("keyboardIndicators.status", code))
            ))
            .child(toggle("keyboardIndicators.cursor",
                self.tr("Подсказка у курсора терминала", "Hint at the terminal cursor"),
                self.tr("При распознавании запроса пароля в SSH или локальном терминале. Учитывает настройки уведомлений.",
                    "For detected password prompts in SSH and local terminals. Respects notification rules."), cx))
            .child(toggle("keyboardIndicators.warning",
                self.tr("Предупреждать о смене раскладки или Caps Lock", "Warn on layout or Caps Lock changes"),
                self.tr("Если ввод пароля в окне NexSSH уже начат.", "While entering a password in a NexSSH dialog."), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, hint_top};

    #[test]
    fn cursor_hint_does_not_cover_the_prompt() {
        for height in [9., 17., 23., 42.] {
            assert!(hint_top(0, 20, height).unwrap() >= 13. + height);
            assert!(hint_top(19, 20, height).unwrap() + 23. < 13. + 19. * height);
            assert_eq!(hint_top(0, 1, height), None);
        }
    }

    #[test]
    fn warning_mode_shows_only_the_affected_indicators() {
        for (lang, caps, shown) in [
            ("EN", false, None),
            ("RU", false, Some((true, false))),
            ("EN", true, Some((false, true))),
            ("RU", true, Some((true, true))),
        ] {
            let m = Mode {
                language: lang.into(),
                caps,
                #[cfg(windows)]
                layout: 0,
            };
            assert_eq!(
                m.parts("EN", "warnings").map(|p| (p.language, p.caps)),
                shown
            );
            assert!(m.parts("EN", "off").is_none());
            let full = m.parts("RU", "always").unwrap();
            assert!(full.language && full.caps);
            assert_eq!(full.mismatch, lang != "RU");
        }
    }
}
