//! Match only the live screen. Never persist output, login prompts or passwords.
use super::Terminal;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Profile {
    pub mode: u8, // inherit, disabled, custom
    pub disabled: HashSet<String>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    pub kind: u8,
    pub case: bool,
    pub screen: bool,
}

impl Rule {
    pub fn compile(&self) -> Result<Regex, String> {
        let escaped = regex::escape(&self.pattern);
        let source = match self.kind {
            1 => format!("^{escaped}"),
            2 => format!("{escaped}$"),
            3 => format!("^{escaped}$"),
            4 => self.pattern.clone(),
            _ => escaped,
        };
        let re = RegexBuilder::new(&source)
            .case_insensitive(!self.case)
            .size_limit(512 * 1024)
            .dfa_size_limit(256 * 1024)
            .build()
            .map_err(|e| e.to_string())?;
        if re.is_match("") {
            return Err("Empty match".into());
        }
        Ok(re)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub builtin: bool,
    pub custom: bool,
    pub dialogs: bool,
    pub bell: bool,
    pub flash: bool,
    pub ai_sound: bool,
    pub term_sound: bool,
    pub done_sound: bool,
    pub error_sound: bool,
    pub ai_focus: u8,
    pub term_focus: u8,
    pub delay: u64,
    pub badges: bool,
    pub sidebar: bool,
    pub global: Profile,
    pub profiles: HashMap<String, Profile>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            builtin: true,
            custom: true,
            dialogs: true,
            bell: true,
            flash: true,
            ai_sound: false,
            term_sound: false,
            done_sound: false,
            error_sound: false,
            ai_focus: 1,
            term_focus: 0,
            delay: 1000,
            badges: true,
            sidebar: true,
            global: Profile::default(),
            profiles: HashMap::new(),
        }
    }
}

pub const BUILTINS: &[(&str, &str, &str, &str)] = &[
    (
        "apt",
        "Продолжить установку",
        "Continue installation",
        r"(?:do you want to continue|continue|продолжить(?: установку)?|продолжить выполнение)[^?]{0,60}\?\s*(?:\[[yYnNдДнН/]+\])?\s*$",
    ),
    (
        "confirm",
        "Подтверждение",
        "Confirmation",
        r"(?:are you sure|вы уверены|подтвердите)[^\r\n]{0,160}\?\s*$|\[(?:y/n|n/y|д/н|н/д)\]\s*[:?]?\s*$|\(yes/no(?:/\[fingerprint\])?\)\?\s*$",
    ),
    (
        "config",
        "Замена файла конфигурации",
        "Configuration file",
        r"(?:\*\*\* .+\([YINODZ/]+\).*\?|configuration file .+\?)\s*$",
    ),
    (
        "sudo",
        "Пароль sudo",
        "sudo password",
        r"\[sudo\].{0,100}(?:password|пароль)[^:]{0,100}:\s*$",
    ),
    (
        "login",
        "Пароль или ключ",
        "Password or key",
        r"^(?:[^ ]+'s )?(?:(?:enter )?password(?: for [^:]+)?|пароль(?: для [^:]+)?|enter passphrase for key .+|введите пароль[^:]*)\s*:\s*$",
    ),
    (
        "enter",
        "Нажатие клавиши",
        "Press a key",
        r"(?:press (?:any key|enter|return)|нажмите (?:любую клавишу|enter))(?: to continue| для продолжения)?[ .…:]*$",
    ),
    (
        "more",
        "Постраничный вывод",
        "Pager",
        r"--\s*(more|далее)\s*--(?:\s*\(\d+%\))?\s*$",
    ),
    (
        "dialog",
        "Диалог выбора",
        "Selection dialog",
        r"(?is)(?:<\s*(?:ok|ок|да|yes)\s*>|\[\s*(?:ok|ок|да|yes)\s*\]).{0,120}(?:<\s*(?:cancel|отмена|нет|no)\s*>|\[\s*(?:cancel|отмена|нет|no)\s*\])|(?:package configuration|настройка пакета|which services should be restarted).*?<\s*(?:ok|ок)\s*>",
    ),
    ("bel", "Сигнал BEL", "Terminal bell", ""),
];

impl Config {
    pub fn profile(&self, id: &str) -> &Profile {
        self.profiles
            .get(id)
            .filter(|p| p.mode != 0)
            .unwrap_or(&self.global)
    }
    /// Match a live password prompt independently of notification delays. Input
    /// clears a notification, but a non-echoing password prompt remains visible.
    pub fn password_cursor(
        &self,
        term: &Terminal,
        patterns: &HashMap<String, Regex>,
        server: &str,
        watch: Option<&Watch>,
    ) -> Option<(u16, u16, u16)> {
        if !self.enabled || !self.builtin || self.profile(server).mode == 1 {
            return None;
        }
        let screen = term.parser.screen();
        let (row, col) = screen.cursor_position();
        let width = screen.size().1.get();
        if screen.scrollback() != 0 || col == 0 || col >= width {
            return None;
        }
        // Fast path for normal output. Read just the current, visible prompt,
        // never the scrollback or the input stream.
        let previous = (0..col).rev().find_map(|x| {
            let text = screen.cell(row, x)?.contents();
            (!text.trim().is_empty()).then_some(text)
        })?;
        if previous != ":" {
            return None;
        }
        if (col..width).any(|x| {
            screen
                .cell(row, x)
                .is_some_and(|c| !c.contents().trim().is_empty())
        }) {
            return None;
        }
        let line = screen.rows(0, col).nth(row.into())?;
        let key = ["sudo", "login"]
            .into_iter()
            .find(|k| patterns.get(*k).is_some_and(|r| r.is_match(line.trim())))?;
        if self.excluded(server, key)
            || watch.is_some_and(|w| w.muted.contains(key) || w.dismissed.as_deref() == Some(key))
        {
            return None;
        }
        Some((row, col, width))
    }
    pub fn edit(&mut self, id: &str) -> &mut Profile {
        if id.is_empty() {
            return &mut self.global;
        }
        self.profiles.entry(id.into()).or_default()
    }
    pub fn custom_rules<'a>(&'a self, id: &str) -> impl Iterator<Item = &'a Rule> {
        self.global.rules.iter().chain(
            self.profiles
                .get(id)
                .filter(|p| p.mode == 2)
                .into_iter()
                .flat_map(|p| p.rules.iter()),
        )
    }
    pub fn excluded(&self, id: &str, key: &str) -> bool {
        self.global.disabled.contains(key) || self.profile(id).disabled.contains(key)
    }
    pub fn compile(&self) -> HashMap<String, Regex> {
        let mut rules = HashMap::new();
        if !self.enabled {
            return rules;
        }
        if self.builtin || self.dialogs {
            for &(id, _, _, pattern) in BUILTINS {
                if !pattern.is_empty() {
                    rules.insert(
                        id.into(),
                        RegexBuilder::new(pattern)
                            .case_insensitive(true)
                            .build()
                            .unwrap(),
                    );
                }
            }
        }
        if self.custom {
            for rule in self
                .profiles
                .values()
                .chain([&self.global])
                .flat_map(|p| &p.rules)
            {
                if let Ok(re) = rule.compile() {
                    rules.insert(rule.id.clone(), re);
                }
            }
        }
        rules
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub struct Watch {
    revision: u64,
    bells: u64,
    due: Option<Instant>,
    pending_bell: bool,
    pub muted: HashSet<String>,
    pub hit: Option<Hit>,
    dismissed: Option<String>,
}
impl Watch {
    pub fn rescan(&mut self) {
        self.due = Some(Instant::now());
    }
    pub fn dismiss(&mut self) {
        self.dismissed = self.hit.take().map(|h| h.id);
    }
    pub fn input(&mut self, terminal: &Terminal) {
        self.hit = None;
        self.dismissed = None;
        self.due = None;
        self.pending_bell = false;
        self.revision = terminal.output_revision;
        self.bells = terminal.parser.callbacks().1;
    }
    pub fn scan(
        &mut self,
        term: &mut Terminal,
        config: &Config,
        patterns: &HashMap<String, Regex>,
        server: &str,
        ru: bool,
        now: Instant,
    ) -> bool {
        if !config.enabled || config.profile(server).mode == 1 {
            self.input(term);
            return false;
        }
        if term.output_revision != self.revision {
            self.revision = term.output_revision;
            let bells = term.parser.callbacks().1;
            self.pending_bell |= self.bells != bells;
            self.bells = bells;
            self.due = Some(now + Duration::from_millis(config.delay.clamp(250, 5000)));
        }
        if self.due.is_none_or(|t| now < t) {
            return false;
        }
        self.due = None;
        let bel = std::mem::take(&mut self.pending_bell);
        let allowed = |id: &str| !self.muted.contains(id) && !config.excluded(server, id);
        let screen = term.parser.screen_mut();
        let scroll = screen.scrollback();
        screen.set_scrollback(0);
        let (_, width) = screen.size();
        let (row, col) = screen.cursor_position();
        let line = screen
            .rows(0, width.get())
            .nth(row.into())
            .unwrap_or_default();
        let tail = screen
            .rows(
                col.min(width.get() - 1),
                width.get() - col.min(width.get() - 1),
            )
            .nth(row.into())
            .unwrap_or_default();
        let contents = std::cell::OnceCell::new();
        let text = |full: bool| {
            if full {
                contents.get_or_init(|| screen.contents()).as_str()
            } else if tail.trim().is_empty() {
                line.trim_end()
            } else {
                ""
            }
        };
        let custom = config.custom_rules(server).find(|r| {
            config.custom
                && allowed(&r.id)
                && patterns
                    .get(&r.id)
                    .is_some_and(|p| p.is_match(text(r.screen)))
        });
        let found = custom
            .map(|r| Hit {
                id: r.id.clone(),
                name: r.name.clone(),
            })
            .or_else(|| {
                BUILTINS
                    .iter()
                    .find(|&&(id, _, _, _)| match id {
                        "bel" => config.bell && bel,
                        "dialog" => {
                            config.dialogs
                                && patterns.get(id).is_some_and(|p| p.is_match(text(true)))
                        }
                        _ => {
                            config.builtin
                                && patterns.get(id).is_some_and(|p| p.is_match(text(false)))
                        }
                    })
                    // Classify first. Muting the installation question must
                    // not let its [Y/n] suffix trigger the generic rule.
                    .filter(|&&(id, _, _, _)| allowed(id))
                    .map(|&(id, r, e, _)| Hit {
                        id: id.into(),
                        name: if ru { r } else { e }.into(),
                    })
            });
        screen.set_scrollback(scroll);
        if found.is_none() {
            self.dismissed = None
        }
        if self.dismissed.is_some()
            && self.dismissed.as_deref() == found.as_ref().map(|h| h.id.as_str())
        {
            return false;
        }
        let changed = found.is_some() && found != self.hit;
        self.hit = found;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn detect(c: &Config, id: &str, out: &str) -> Option<String> {
        let mut t = Terminal::new(25, 160);
        let mut w = Watch::default();
        let now = Instant::now();
        let compiled = c.compile();
        t.process(out.as_bytes());
        assert!(!w.scan(&mut t, c, &compiled, id, true, now));
        w.scan(&mut t, c, &compiled, id, true, now + Duration::from_secs(6));
        w.hit.map(|h| h.id)
    }
    #[test]
    fn recognize_live_prompts() {
        let c = Config::default();
        for (out, key) in [
            ("Do you want to continue? [Y/n] ", "apt"),
            ("Продолжить? [Д/н] ", "apt"),
            ("[sudo] password for test: ", "sudo"),
            ("*** nginx.conf (Y/I/N/O/D/Z) [default=N] ? ", "config"),
            ("Enter passphrase for key 'test': ", "login"),
            ("\x1b[33m--More--\x1b[0m", "more"),
            ("Select a service\r\n   <Ok>     <Cancel>\r\n", "dialog"),
            ("Press ENTER to continue", "enter"),
            ("Нажмите любую клавишу для продолжения...", "enter"),
            ("test\x07", "bel"),
        ] {
            assert_eq!(detect(&c, "a", out).as_deref(), Some(key), "{out}");
        }
    }
    #[test]
    fn cursor_hint_tracks_only_the_live_password_prompt() {
        let mut c = Config::default();
        let patterns = c.compile();
        let mut t = Terminal::new(4, 64);
        let mut w = Watch::default();
        t.process(b"\r\n\x1b[33m[sudo] password for demo: \x1b[0m");
        let hint = |term: &Terminal, cfg: &Config, w: &Watch| {
            cfg.password_cursor(term, &patterns, "lab", Some(w))
        };
        assert_eq!(hint(&t, &c, &w), Some((1, 26, 64)));
        w.input(&t);
        assert!(hint(&t, &c, &w).is_some());
        w.muted.insert("sudo".into());
        assert_eq!(hint(&t, &c, &w), None);
        w.muted.clear();
        c.edit("lab").mode = 1;
        assert_eq!(hint(&t, &c, &w), None);
        c.edit("lab").mode = 2;
        c.edit("lab").disabled.insert("sudo".into());
        assert_eq!(hint(&t, &c, &w), None);
        c.edit("lab").disabled.clear();
        t.process(b"\r\nPassword: text\r\x1b[10C");
        assert_eq!(hint(&t, &c, &w), None);
        t.process("\r\nПароль для пользователя: ".as_bytes());
        assert!(hint(&t, &c, &w).is_some());
        t.process(b"\r\nEnter password: ");
        assert!(hint(&t, &c, &w).is_some());
        t.parser.screen_mut().set_scrollback(1);
        assert!(hint(&t, &c, &w).is_none());
        t.parser.screen_mut().set_scrollback(0);
        c.builtin = false;
        assert!(hint(&t, &c, &w).is_none());
        c.builtin = true;
        t.process(b"\r\nuser@host:~$ ");
        assert!(hint(&t, &c, &w).is_none());
    }
    #[test]
    fn ignore_scrolled_prompts_osc_and_echo() {
        let c = Config::default();
        for out in [
            "root@lab:~# ",
            "Password: \r\nWelcome\r\nuser$ ",
            "Do you want to continue? [Y/n] n",
            "\x1b]0;title\x07",
            "Downloading 20%",
            "[sudo] password for demo: \r\nfinished",
        ] {
            assert_eq!(detect(&c, "a", out), None, "{out}");
        }
    }
    #[test]
    fn global_and_server_exclusions_survive_settings_reload() {
        let mut c = Config::default();
        c.edit("a").mode = 1;
        c.edit("b").mode = 2;
        c.edit("b").disabled.insert("login".into());
        c.edit("b").rules.push(Rule {
            id: "local".into(),
            pattern: "Выберите режим >".into(),
            name: "Режим".into(),
            kind: 2,
            ..Default::default()
        });
        let mut c: Config = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
        assert_eq!(detect(&c, "a", "Password:"), None);
        assert_eq!(detect(&c, "b", "Password:"), None);
        assert_eq!(detect(&c, "c", "Password:").as_deref(), Some("login"));
        assert_eq!(
            detect(&c, "b", "Выберите режим >").as_deref(),
            Some("local")
        );
        assert_eq!(detect(&c, "c", "Выберите режим >"), None);
        c.global.disabled.insert("login".into());
        assert_eq!(detect(&c, "c", "Password:"), None);
        c.enabled = false;
        assert!(c.compile().is_empty());
        assert_eq!(detect(&c, "b", "Выберите режим >"), None);
    }
    #[test]
    fn debounce_mute_and_repeat_after_response() {
        let c = Config::default();
        let patterns = c.compile();
        let mut t = Terminal::new(24, 80);
        let mut w = Watch::default();
        let mut now = Instant::now();
        let mut emit = |t: &mut Terminal, w: &mut Watch| {
            t.process(b"\r\x1b[KPassword: ");
            assert!(!w.scan(t, &c, &patterns, "a", true, now));
            now += Duration::from_secs(2);
            w.scan(t, &c, &patterns, "a", true, now)
        };
        assert!(emit(&mut t, &mut w));
        assert!(!emit(&mut t, &mut w));
        w.dismiss();
        assert!(!emit(&mut t, &mut w));
        w.input(&t);
        assert!(emit(&mut t, &mut w));
        w.muted.insert("login".into());
        w.input(&t);
        assert!(!emit(&mut t, &mut w));
    }
    #[test]
    fn muting_specific_question_also_silences_generic_suffix() {
        let mut c = Config::default();
        c.edit("a").mode = 2;
        c.edit("a").disabled.insert("apt".into());
        assert_eq!(detect(&c, "a", "Do you want to continue? [Y/n] "), None);
        assert_eq!(
            detect(&c, "b", "Do you want to continue? [Y/n] ").as_deref(),
            Some("apt")
        );
        assert_eq!(
            detect(&c, "a", "Remove package? [Y/n] ").as_deref(),
            Some("confirm")
        );
    }
    #[test]
    fn custom_regex_disallows_empty_or_invalid_patterns() {
        for pattern in ["[", "^.*$", ""] {
            assert!(
                Rule {
                    kind: 4,
                    pattern: pattern.into(),
                    ..Default::default()
                }
                .compile()
                .is_err()
            );
        }
    }
}
