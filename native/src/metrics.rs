//! StatusBar.svelte / state/metrics.svelte.ts, using the same core SSH exec channel.
//! Only one visible, connected SSH tab is polled. No work runs on the GUI thread.
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use nexssh_core::{
    Core, SessionId,
    metrics::{CpuTimes, Metrics, Usage},
};
use slint::{ModelRc, VecModel};

use crate::{AppWindow, StatusMetric, i18n};

include!("shared/metrics.rs");

struct Completion {
    session: SessionId,
    generation: u64,
    at: Instant,
    result: Result<Metrics, String>,
}

pub struct Monitor {
    readings: BTreeMap<SessionId, Option<Reading>>,
    watching: Option<SessionId>,
    generation: u64,
    next: Instant,
    task: Option<tokio::task::JoinHandle<()>>,
    sender: mpsc::Sender<Completion>,
    receiver: mpsc::Receiver<Completion>,
    painted: Option<(Option<SessionId>, String)>,
    dirty: bool,
}

impl Default for Monitor {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            readings: BTreeMap::new(),
            watching: None,
            generation: 0,
            next: Instant::now(),
            task: None,
            sender,
            receiver,
            painted: None,
            dirty: true,
        }
    }
}

impl Monitor {
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.watching = None;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(SessionId) -> bool) {
        self.readings.retain(|id, _| keep(*id));
    }

    pub fn tick(
        &mut self,
        core: &Arc<Core>,
        runtime: &tokio::runtime::Runtime,
        session: Option<SessionId>,
        now: Instant,
    ) {
        if session != self.watching {
            self.stop();
            self.watching = session;
            self.next = now;
        }
        while let Ok(event) = self.receiver.try_recv() {
            // A response from a hidden/closed/switched tab must not repaint another one.
            if event.generation != self.generation || self.watching != Some(event.session) {
                continue;
            }
            self.task.take();
            let delay = match event.result {
                Ok(metrics) => {
                    self.dirty = true;
                    self.record(event.session, metrics, event.at)
                }
                Err(error) => {
                    log::debug!("Server metrics: {error}");
                    RETRY
                }
            };
            self.next = event.at + delay;
        }
        if let Some(session) = session
            && self.task.is_none()
            && now >= self.next
        {
            let core = Arc::clone(core);
            let sender = self.sender.clone();
            let generation = self.generation;
            self.task = Some(runtime.spawn(async move {
                let result = nexssh_core::metrics::read(&core.sessions, session)
                    .await
                    .map_err(|e| e.to_string());
                let _ = sender.send(Completion {
                    session,
                    generation,
                    at: Instant::now(),
                    result,
                });
            }));
        }
    }

    fn record(&mut self, id: SessionId, metrics: Metrics, at: Instant) -> Duration {
        self.dirty = true;
        record(&mut self.readings, id, metrics, at)
    }

    pub fn apply(&mut self, ui: &AppWindow, session: Option<SessionId>, lang: &str) {
        if !self.dirty
            && self
                .painted
                .as_ref()
                .is_some_and(|(id, language)| *id == session && language == lang)
        {
            return;
        }
        let state = session.and_then(|id| self.readings.get(&id));
        ui.set_metrics_unavailable(matches!(state, Some(None)));
        let data = state
            .and_then(Option::as_ref)
            .map(|r| display(r, lang))
            .unwrap_or_default();
        let rows: Vec<_> = data
            .rows
            .into_iter()
            .map(|m| StatusMetric {
                label: m.label.into(),
                value: m.value.into(),
                detail: m.detail.into(),
                level: m.level,
                graph: slint::Image::load_from_svg_data(graph(m.graph).as_bytes())
                    .unwrap_or_default(),
            })
            .collect();
        ui.set_status_uptime(data.uptime.into());
        ui.set_status_uptime_tip(data.uptime_tip.into());
        ui.set_status_metrics(ModelRc::new(VecModel::from(rows)));
        self.painted = Some((session, lang.to_owned()));
        self.dirty = false;
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn graph(runs: Vec<Vec<(f64, f64)>>) -> String {
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="16" viewBox="0 0 60 16">"#,
    );
    for points in runs {
        let line = points
            .iter()
            .enumerate()
            .map(|(i, (x, y))| format!("{}{x:.1} {y:.1}", if i == 0 { "M" } else { "L" }))
            .collect::<String>();
        let x0 = points[0].0;
        let xn = points.last().unwrap().0;
        svg.push_str(&format!(r#"<path fill="white" fill-opacity="0.18" d="M{x0:.1} 16 {} L{xn:.1} 16 Z"/><path fill="none" stroke="white" stroke-width="1.25" stroke-linejoin="round" stroke-linecap="round" d="{line}"/>"#,line.replacen('M',"L",1)));
    }
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn fixture(total: u64, idle: u64) -> Metrics {
        Metrics {
            cpu: Some(CpuTimes { total, idle }),
            memory: Some(Usage {
                total: 8 << 30,
                used: 3 << 30,
                free: 5 << 30,
            }),
            disk: Some(Usage {
                total: 64 << 30,
                used: 20 << 30,
                free: 40 << 30,
            }),
            uptime: Some(183840),
            load: Some([0.25, 0.5, 0.75]),
            ..Metrics::default()
        }
    }

    #[test]
    fn cpu_uses_deltas_and_rejects_missing_stopped_or_reset_counters() {
        let prev = CpuTimes {
            total: 100,
            idle: 50,
        };
        assert_eq!(cpu_busy(None, prev), None);
        assert_eq!(cpu_busy(Some(prev), prev), None);
        assert_eq!(
            cpu_busy(
                Some(prev),
                CpuTimes {
                    total: 200,
                    idle: 125
                }
            ),
            Some(0.25)
        );
        assert_eq!(
            cpu_busy(
                Some(prev),
                CpuTimes {
                    total: 99,
                    idle: 51
                }
            ),
            None
        );
        assert_eq!(
            cpu_busy(
                Some(prev),
                CpuTimes {
                    total: 200,
                    idle: 49
                }
            ),
            None
        );
        assert_eq!(
            cpu_busy(
                Some(prev),
                CpuTimes {
                    total: 200,
                    idle: 250
                }
            ),
            Some(0.0)
        );
    }

    #[test]
    fn readings_stay_with_their_session_and_stale_cpu_does_not_span_hidden_time() {
        let at = Instant::now();
        let mut monitor = Monitor::default();
        assert_eq!(monitor.record(1, fixture(100, 50), at), FIRST_CPU);
        assert_eq!(
            monitor.record(1, fixture(200, 125), at + INTERVAL),
            INTERVAL
        );
        assert_eq!(monitor.readings[&1].as_ref().unwrap().cpu, Some(0.25));
        monitor.record(2, fixture(1000, 10), at + INTERVAL);
        assert_eq!(monitor.readings[&2].as_ref().unwrap().cpu, None);
        assert_eq!(
            monitor.record(1, fixture(1000, 300), at + Duration::from_secs(13)),
            FIRST_CPU
        );
        let reading = monitor.readings[&1].as_ref().unwrap();
        assert_eq!(reading.history.back().unwrap().values[0], None);
        assert_eq!(reading.cpu, Some(0.25));
        monitor.record(1, fixture(1200, 400), at + Duration::from_secs(80));
        assert_eq!(monitor.readings[&1].as_ref().unwrap().history.len(), 1);
        monitor.retain(|id| id == 2);
        assert!(!monitor.readings.contains_key(&1));
    }

    #[test]
    fn empty_servers_back_off_but_partial_linux_readings_are_shown() {
        let mut monitor = Monitor::default();
        assert_eq!(
            monitor.record(1, Metrics::default(), Instant::now()),
            UNSUPPORTED
        );
        assert!(monitor.readings[&1].is_none());
        let mut partial = fixture(100, 0);
        partial.cpu = None;
        assert_eq!(monitor.record(1, partial, Instant::now()), INTERVAL);
        assert!(monitor.readings[&1].is_some());
    }

    #[test]
    fn polling_has_one_request_and_discards_late_results_after_switching_or_hiding() {
        let directory = tempfile::tempdir().unwrap();
        let core = Arc::new(
            Core::with_secrets(directory.path(), nexssh_core::secrets::Secrets::in_memory())
                .unwrap(),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut monitor = Monitor::default();
        let now = Instant::now();
        monitor.tick(&core, &runtime, Some(1), now);
        let task = monitor.task.as_ref().unwrap().id();
        let generation = monitor.generation;
        monitor.tick(&core, &runtime, Some(1), now + Duration::from_secs(30));
        assert_eq!(monitor.task.as_ref().unwrap().id(), task);
        monitor.tick(&core, &runtime, Some(2), now);
        assert_ne!(monitor.task.as_ref().unwrap().id(), task);
        monitor
            .sender
            .send(Completion {
                session: 1,
                generation,
                at: now,
                result: Ok(fixture(100, 0)),
            })
            .unwrap();
        monitor.tick(&core, &runtime, Some(2), now);
        assert!(!monitor.readings.contains_key(&1));
        let generation = monitor.generation;
        monitor.stop();
        monitor
            .sender
            .send(Completion {
                session: 2,
                generation,
                at: now,
                result: Ok(fixture(100, 0)),
            })
            .unwrap();
        monitor.tick(&core, &runtime, None, now);
        assert!(monitor.task.is_none());
        assert!(monitor.readings.is_empty());
    }

    #[test]
    fn error_backoff_keeps_the_last_good_reading_and_does_not_restart_early() {
        let directory = tempfile::tempdir().unwrap();
        let core = Arc::new(
            Core::with_secrets(directory.path(), nexssh_core::secrets::Secrets::in_memory())
                .unwrap(),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut monitor = Monitor::default();
        let at = Instant::now();
        monitor.record(1, fixture(100, 0), at);
        monitor.tick(&core, &runtime, Some(1), at);
        monitor
            .sender
            .send(Completion {
                session: 1,
                generation: monitor.generation,
                at,
                result: Err("exec refused".into()),
            })
            .unwrap();
        monitor.tick(&core, &runtime, Some(1), at + INTERVAL);
        assert!(monitor.task.is_none());
        assert_eq!(monitor.next, at + RETRY);
        assert!(monitor.readings[&1].is_some());
    }

    #[test]
    fn values_follow_the_original_units_reserved_disk_blocks_and_uptime_rules() {
        assert_eq!(size(3 << 30, "ru"), "3,0 ГБ");
        assert_eq!(size(3 << 30, "en"), "3.0 GB");
        assert_eq!(size((1023.9 * 1024.0 * 1024.0) as u64, "en"), "1.0 GB");
        assert_eq!(
            pair(
                Usage {
                    total: 8 << 30,
                    used: 3 << 30,
                    free: 5 << 30
                },
                "ru"
            ),
            "3,0 / 8,0 ГБ"
        );
        assert_eq!(percent(0.125, "en"), "13%");
        assert_eq!(
            used_share(Usage {
                total: 120,
                used: 80,
                free: 20
            }),
            0.8
        );
        assert_eq!(uptime(183840, "ru"), "2 д 3 ч");
        assert_eq!(uptime(3600, "en"), "1 h");
        assert_eq!(uptime(59, "en"), "0 min");
    }

    #[test]
    fn graphs_show_lone_samples_and_break_at_missing_data_or_long_gaps() {
        let at = Instant::now();
        let history = VecDeque::from([
            Sample {
                at,
                values: [Some(0.25); 3],
            },
            Sample {
                at: at + INTERVAL,
                values: [None; 3],
            },
            Sample {
                at: at + INTERVAL * 2,
                values: [Some(0.5); 3],
            },
            Sample {
                at: at + Duration::from_secs(30),
                values: [Some(1.0); 3],
            },
        ]);
        let svg = graph(runs(&history, 0));
        assert_eq!(svg.matches("stroke-width").count(), 3);
        let image = slint::Image::load_from_svg_data(svg.as_bytes()).unwrap();
        assert_eq!(image.size().width, 60);
        assert!(!svg.contains("NaN"));
    }

    #[test]
    fn ui_clears_other_sessions_and_reformats_cached_data_after_language_changes() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        i18n::init(&ui, "ru");
        let mut monitor = Monitor::default();
        let at = Instant::now();
        monitor.record(1, fixture(100, 50), at);
        monitor.record(1, fixture(200, 125), at + INTERVAL);
        monitor.apply(&ui, Some(1), "ru");
        assert_eq!(ui.get_status_metrics().row_count(), 3);
        assert_eq!(
            ui.get_status_metrics().row_data(0).unwrap().value,
            "25\u{a0}%"
        );
        assert_eq!(ui.get_status_uptime(), "работает 2 д 3 ч");
        monitor.apply(&ui, Some(1), "en");
        let row = ui.get_status_metrics().row_data(1).unwrap();
        assert_eq!(row.label, "RAM");
        assert_eq!(row.value, "3.0 / 8.0 GB");
        assert!(row.detail.contains("Last minute"));
        monitor.apply(&ui, None, "en");
        assert_eq!(ui.get_status_metrics().row_count(), 0);
        assert!(ui.get_status_uptime().is_empty());
        monitor.record(2, Metrics::default(), at);
        monitor.apply(&ui, Some(2), "en");
        assert!(ui.get_metrics_unavailable());
        assert_eq!(ui.get_status_metrics().row_count(), 0);
        monitor.apply(&ui, Some(1), "en");
        assert!(!ui.get_metrics_unavailable());
        assert_eq!(ui.get_status_metrics().row_count(), 3);
    }
}
