use crate::i18n;
use nexssh_core::model::ResourceMonitoring;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Probe {
    Disabled,
    Interactive,
    NetworkCli,
    Linux,
}

impl Probe {
    pub fn decide(
        mode: ResourceMonitoring,
        profile_pty: bool,
        agent_pty: bool,
        screen: &str,
    ) -> Self {
        match mode {
            ResourceMonitoring::Off => Self::Disabled,
            ResourceMonitoring::On => Self::Linux,
            ResourceMonitoring::Auto if profile_pty || agent_pty => Self::Interactive,
            ResourceMonitoring::Auto => {
                let prompt = screen.trim_end().lines().next_back().unwrap_or("").trim();
                if prompt == "(config)>"
                    || (prompt.starts_with("(config-") && prompt.ends_with(")>"))
                {
                    Self::NetworkCli
                } else {
                    Self::Linux
                }
            }
        }
    }

    pub fn message(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Disabled, false) => "Мониторинг ресурсов выключен в профиле",
            (Self::Interactive, false) => "Опрос Linux пропущен для интерактивного SSH",
            (Self::NetworkCli, false) => "Опрос Linux пропущен для сетевого CLI",
            (Self::Linux, false) => "Запущен мониторинг ресурсов Linux",
            (Self::Disabled, true) => "Resource monitoring disabled in profile",
            (Self::Interactive, true) => "Skipping Linux probes for interactive SSH",
            (Self::NetworkCli, true) => "Skipping Linux probes for network CLI",
            (Self::Linux, true) => "Started Linux resource monitoring",
        }
    }
}

use nexssh_core::{
    SessionId,
    metrics::{CpuTimes, Metrics, Usage},
};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

include!("shared/metrics.rs");

#[derive(Default)]
pub(super) struct History {
    readings: BTreeMap<SessionId, Option<Reading>>,
    formatted: BTreeMap<SessionId, [OnceCell<DisplayMetrics>; 2]>,
}
impl History {
    pub fn retain(&mut self, mut keep: impl FnMut(SessionId) -> bool) {
        self.readings.retain(|id, _| keep(*id));
        self.formatted
            .retain(|id, _| self.readings.contains_key(id));
    }
    pub fn update(&mut self, id: SessionId, m: Metrics) {
        record(&mut self.readings, id, m, Instant::now());
        self.formatted.insert(id, Default::default());
    }
    pub fn get(&self, id: SessionId, english: bool) -> Option<&DisplayMetrics> {
        let reading = self.readings.get(&id)?;
        let data = self.formatted.get(&id)?[usize::from(english)].get_or_init(|| {
            let lang = if english { "en" } else { "ru" };
            if let Some(r) = reading {
                display(r, lang)
            } else {
                DisplayMetrics {
                    uptime: i18n::tr("status.unavailable", lang),
                    uptime_tip: i18n::tr("status.unavailableTip", lang),
                    rows: vec![],
                }
            }
        });
        Some(data)
    }
}
pub fn interval(m: &Metrics, first: bool) -> Duration {
    if m.is_empty() {
        UNSUPPORTED
    } else if first && m.cpu.is_some() {
        FIRST_CPU
    } else {
        INTERVAL
    }
}
pub fn retry() -> Duration {
    RETRY
}

#[cfg(test)]
mod probe_tests {
    use super::{Probe, ResourceMonitoring as Mode};
    #[test]
    fn auto_suppresses_pty_and_network_prompts_only() {
        assert_eq!(
            Probe::decide(Mode::Auto, true, false, ""),
            Probe::Interactive
        );
        assert_eq!(
            Probe::decide(Mode::Auto, false, true, ""),
            Probe::Interactive
        );
        for cli in ["(config)> ", "banner\n(config-if)>\n"] {
            assert_eq!(
                Probe::decide(Mode::Auto, false, false, cli),
                Probe::NetworkCli
            );
        }
        for sh in [
            "root@nas # ",
            "BusyBox\n~ # ",
            "(config)>\nuser@linux:~$ ",
            "",
        ] {
            assert_eq!(Probe::decide(Mode::Auto, false, false, sh), Probe::Linux);
        }
    }
    #[test]
    fn explicit_choices_take_priority() {
        for pty in [true, false] {
            assert_eq!(Probe::decide(Mode::On, pty, pty, "(config)>"), Probe::Linux);
            assert_eq!(Probe::decide(Mode::Off, pty, pty, "~ $"), Probe::Disabled);
        }
    }
}
