use crate::i18n;
use nexssh_core::{
    SessionId,
    metrics::{CpuTimes, Metrics, Usage},
};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

include!("../../native/src/shared/metrics.rs");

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
