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
    trends: BTreeMap<SessionId, Trend>,
    readings: BTreeMap<SessionId, Option<Reading>>,
    formatted: BTreeMap<SessionId, [OnceCell<DisplayMetrics>; 2]>,
}
impl History {
    pub fn retain(&mut self, mut keep: impl FnMut(SessionId) -> bool) {
        self.readings.retain(|id, _| keep(*id));
        self.trends.retain(|id, _| self.readings.contains_key(id));
        self.formatted
            .retain(|id, _| self.readings.contains_key(id));
    }
    pub fn update(&mut self, id: SessionId, m: Metrics) {
        let at = Instant::now();
        record(&mut self.readings, id, m, at);
        if let Some(Some(r)) = self.readings.get(&id) {
            self.trends.entry(id).or_default().push(
                at,
                r.history.back().and_then(|s| s.values[0]),
                r.metrics.network,
            );
        } else {
            self.trends.remove(&id);
        }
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

// Keep the status bar's one-minute history independent of the dashboard.
#[derive(Default)]
struct Trend {
    samples: VecDeque<(Instant, f64)>,
    network: Option<(Instant, [u64; 2])>,
    rate: Option<[f64; 2]>,
}

impl Trend {
    fn push(&mut self, at: Instant, cpu: Option<f64>, network: Option<[u64; 2]>) {
        self.rate = self.network.and_then(|(then, old)| {
            let dt = at.duration_since(then);
            if dt.is_zero() || dt > STALE {
                return None;
            }
            let new = network?;
            let scale = 8.0 / dt.as_secs_f64() / 1_000_000.0;
            Some([
                new[0].checked_sub(old[0])? as f64 * scale,
                new[1].checked_sub(old[1])? as f64 * scale,
            ])
        });
        self.network = network.map(|bytes| (at, bytes));
        while self.samples.front().is_some_and(|(t, _)| at.duration_since(*t).as_secs() >= 3600) {
            self.samples.pop_front();
        }
        if let Some(value) = cpu {
            // Retain the peak of each 30 s interval, limiting memory to ~120 points.
            if let Some((start, peak)) = self.samples.back_mut()
                && at.duration_since(*start).as_secs() < 30
            {
                *peak = peak.max(value);
            } else {
                self.samples.push_back((at, value));
            }
        }
    }
}

pub(super) struct Summary {
    pub cpu: String,
    pub memory: Option<(String, f32)>,
    pub disk: Option<(String, f32)>,
    pub uptime: String,
    pub network: String,
    pub graph: Vec<Vec<(f64, f64)>>,
}

impl History {
    // Invalidate the status cache once when a server stops sending readings.
    // Preserve the hour trend until the session itself is closed.
    pub fn expire(&mut self) -> bool {
        let mut expired = false;
        for (id, reading) in &mut self.readings {
            if reading.as_ref().and_then(|r| r.history.back()).is_some_and(|s| s.at.elapsed() > STALE) {
                *reading = None;
                self.formatted.insert(*id, Default::default());
                expired = true;
            }
        }
        expired
    }

    pub fn summary(&self, id: SessionId, english: bool, hour: bool) -> Option<Summary> {
        let r = self.readings.get(&id)?.as_ref()?;
        let now = Instant::now();
        if now.duration_since(r.history.back()?.at) > STALE {
            return None;
        }
        let trend = self.trends.get(&id)?;
        let lang = if english { "en" } else { "ru" };
        let usage = |u| (pair(u, lang), used_share(u) as f32);
        let graph = if hour {
            let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
            let mut last = None;
            for &(t, value) in &trend.samples {
                let age = now.duration_since(t).as_secs_f64();
                if age > 3600.0 {
                    continue;
                }
                if last.is_none_or(|prev| t.duration_since(prev).as_secs() > 45) {
                    runs.push(Vec::new());
                }
                last = Some(t);
                runs.last_mut().unwrap().push((60.0 - age / 60.0, 15.0 - value * 14.0));
            }
            runs
        } else {
            runs(&r.history, 0)
        };
        Some(Summary {
            cpu: r.history.back()?.values[0].map_or_else(|| "—".into(), |v| percent(v, lang)),
            memory: r.metrics.memory.map(usage),
            disk: r.metrics.disk.map(usage),
            uptime: r.metrics.uptime.map(|v| uptime(v, lang)).unwrap_or_default(),
            network: trend.rate.map_or_else(String::new, |[rx, tx]| {
                format!("↓ {}  ↑ {} {}", decimal(rx, 1, lang, false), decimal(tx, 1, lang, false),
                    if english { "Mbps" } else { "Мбит/с" })
            }),
            graph,
        })
    }
}

#[cfg(test)]
mod trend_tests {
    use super::*;

    #[test]
    fn rates_reset_and_long_history_is_bounded() {
        let t = Instant::now();
        let mut trend = Trend::default();
        trend.push(t, Some(0.2), Some([0, 0]));
        assert!(trend.rate.is_none());
        trend.push(t + INTERVAL, Some(0.8), Some([250_000, 500_000]));
        assert_eq!(trend.rate, Some([1.0, 2.0]));
        assert_eq!(trend.samples[0].1, 0.8);
        trend.push(t + INTERVAL * 2, None, Some([0, 0]));
        assert!(trend.rate.is_none());
        for i in 1..=240 {
            trend.push(t + Duration::from_secs(i * 30), Some(0.1), None);
        }
        assert_eq!(trend.samples.len(), 120);
    }
}
