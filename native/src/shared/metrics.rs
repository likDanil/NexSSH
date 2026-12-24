const INTERVAL: Duration = Duration::from_secs(2);
const FIRST_CPU: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(15);
const UNSUPPORTED: Duration = Duration::from_secs(60);
const STALE: Duration = Duration::from_secs(10);
const HISTORY: Duration = Duration::from_secs(60);

struct Sample {
    at: Instant,
    values: [Option<f64>; 3],
}

struct Reading {
    metrics: Metrics,
    cpu: Option<f64>,
    previous: Option<(CpuTimes, Instant)>,
    history: VecDeque<Sample>,
}

#[derive(Default)]
pub(crate) struct DisplayMetrics {
    pub uptime: String,
    pub uptime_tip: String,
    pub rows: Vec<Meter>,
}
pub(crate) struct Meter {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub level: i32,
    pub graph: Vec<Vec<(f64, f64)>>,
}
fn record(
    readings: &mut BTreeMap<SessionId, Option<Reading>>,
    id: SessionId,
    metrics: Metrics,
    at: Instant,
) -> Duration {
    if metrics.is_empty() {
        readings.insert(id, None);
        return UNSUPPORTED;
    }
    let mut previous = readings.remove(&id).flatten();
    let last = previous
        .as_ref()
        .and_then(|r| r.previous)
        .filter(|(_, when)| at.saturating_duration_since(*when) < STALE);
    let cpu = metrics
        .cpu
        .and_then(|next| cpu_busy(last.map(|(times, _)| times), next));
    let delay = if metrics.cpu.is_some() && last.is_none() {
        FIRST_CPU
    } else {
        INTERVAL
    };
    let mut history = previous
        .as_mut()
        .map(|r| std::mem::take(&mut r.history))
        .unwrap_or_default();
    history.retain(|s| at.saturating_duration_since(s.at) <= HISTORY);
    history.push_back(Sample {
        at,
        values: [
            cpu,
            metrics.memory.map(used_share),
            metrics.disk.map(used_share),
        ],
    });
    let reading = Reading {
        cpu: cpu.or_else(|| previous.as_ref().and_then(|r| r.cpu)),
        previous: metrics.cpu.map(|times| (times, at)).or(last),
        metrics,
        history,
    };
    readings.insert(id, Some(reading));
    delay
}

fn display(reading: &Reading, lang: &str) -> DisplayMetrics {
    let mut rows = vec![];
    let mut up = String::new();
    let mut up_tip = String::new();
    let m = &reading.metrics;
    if let Some(seconds) = m.uptime {
        let time = uptime(seconds, lang);
        up = message("status.uptime", lang, &[("time", time.clone())]);
        up_tip = message("status.uptimeTip", lang, &[("time", time)]);
    }
    if m.cpu.is_some() {
        let mut tip = reading
            .cpu
            .map(|value| message("status.cpuTip", lang, &[("value", percent(value, lang))]))
            .unwrap_or_default();
        if let Some(load) = m.load {
            let load = load
                .iter()
                .map(|v| decimal(*v, 3, lang, false))
                .collect::<Vec<_>>()
                .join("  ");
            append(
                &mut tip,
                &message("status.loadTip", lang, &[("load", load)]),
            );
        }
        rows.push(meter(
            reading,
            0,
            reading.cpu,
            reading.cpu.map_or("—".into(), |v| percent(v, lang)),
            tip,
            lang,
        ));
    }
    if let Some(memory) = m.memory {
        let mut tip = usage_tip("status.memoryTip", memory, lang);
        if let Some(swap) = m.swap {
            append(&mut tip, &usage_tip("status.swapTip", swap, lang));
        }
        rows.push(meter(
            reading,
            1,
            Some(used_share(memory)),
            pair(memory, lang),
            tip,
            lang,
        ));
    }
    if let Some(disk) = m.disk {
        rows.push(meter(
            reading,
            2,
            Some(used_share(disk)),
            pair(disk, lang),
            usage_tip("status.diskTip", disk, lang),
            lang,
        ));
    }

    DisplayMetrics {
        uptime: up,
        uptime_tip: up_tip,
        rows,
    }
}
fn cpu_busy(previous: Option<CpuTimes>, next: CpuTimes) -> Option<f64> {
    let previous = previous?;
    let total = next.total.checked_sub(previous.total).filter(|n| *n > 0)?;
    let idle = next.idle.checked_sub(previous.idle)?;
    Some((1.0 - idle as f64 / total as f64).clamp(0.0, 1.0))
}

fn used_share(u: Usage) -> f64 {
    let of = u.used as f64 + u.free as f64;
    if of > 0.0 {
        (u.used as f64 / of).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn message(key: &str, lang: &str, values: &[(&str, String)]) -> String {
    let mut text = i18n::tr(key, lang);
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

fn append(text: &mut String, line: &str) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(line);
}

fn decimal(value: f64, places: usize, lang: &str, fixed: bool) -> String {
    let text = format!("{value:.places$}");
    let text = if fixed || places == 0 {
        text
    } else {
        text.trim_end_matches('0').trim_end_matches('.').into()
    };
    if lang == "ru" {
        text.replace('.', ",")
    } else {
        text
    }
}

fn percent(share: f64, lang: &str) -> String {
    format!(
        "{}{space}%",
        (share.clamp(0.0, 1.0) * 100.0).round() as u64,
        space = if lang == "ru" { "\u{a0}" } else { "" }
    )
}

fn unit_of(bytes: u64) -> usize {
    let mut unit = 0;
    while unit < 4 && bytes as f64 >= 1000.0 * 1024.0_f64.powi(unit as i32) {
        unit += 1;
    }
    unit
}

fn in_unit(bytes: u64, unit: usize, lang: &str) -> String {
    let value = bytes as f64 / 1024.0_f64.powi(unit as i32);
    decimal(value, usize::from(unit > 0 && value < 10.0), lang, true)
}

fn size(bytes: u64, lang: &str) -> String {
    let unit = unit_of(bytes);
    format!(
        "{} {}",
        in_unit(bytes, unit, lang),
        i18n::tr(
            ["size.b", "size.kb", "size.mb", "size.gb", "size.tb"][unit],
            lang
        )
    )
}

fn pair(u: Usage, lang: &str) -> String {
    let unit = unit_of(u.total);
    format!(
        "{} / {} {}",
        in_unit(u.used, unit, lang),
        in_unit(u.total, unit, lang),
        i18n::tr(
            ["size.b", "size.kb", "size.mb", "size.gb", "size.tb"][unit],
            lang
        )
    )
}

fn usage_tip(key: &str, usage: Usage, lang: &str) -> String {
    message(
        key,
        lang,
        &[
            ("used", size(usage.used, lang)),
            ("total", size(usage.total, lang)),
            ("free", size(usage.free, lang)),
        ],
    )
}

fn uptime(seconds: u64, lang: &str) -> String {
    let days = seconds / 86400;
    let hours = seconds % 86400 / 3600;
    let minutes = seconds % 3600 / 60;
    let parts = if days > 0 {
        vec![("days", days), ("hours", hours)]
    } else if hours > 0 {
        vec![("hours", hours), ("minutes", minutes)]
    } else {
        vec![("minutes", minutes)]
    };
    parts
        .iter()
        .enumerate()
        .filter(|(i, (_, n))| *i == 0 || *n > 0)
        .map(|(_, (unit, n))| message(&format!("time.{unit}"), lang, &[("count", n.to_string())]))
        .collect::<Vec<_>>()
        .join(" ")
}

fn meter(
    reading: &Reading,
    index: usize,
    share: Option<f64>,
    value: String,
    mut detail: String,
    lang: &str,
) -> Meter {
    let values: Vec<_> = reading
        .history
        .iter()
        .filter_map(|s| s.values[index])
        .collect();
    if reading.history.len() > 1 && !values.is_empty() {
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let avg = values.iter().sum::<f64>() / values.len() as f64;
        append(
            &mut detail,
            &message(
                "status.minuteTip",
                lang,
                &[
                    ("min", percent(min, lang)),
                    ("max", percent(max, lang)),
                    ("avg", percent(avg, lang)),
                ],
            ),
        );
    }

    Meter {
        label: i18n::tr(["status.cpu", "status.memory", "status.disk"][index], lang),
        value,
        detail,
        graph: runs(&reading.history, index),
        level: share.map_or(0, |s| {
            if s >= 0.9 {
                2
            } else if s >= 0.75 {
                1
            } else {
                0
            }
        }),
    }
}
fn runs(history: &VecDeque<Sample>, index: usize) -> Vec<Vec<(f64, f64)>> {
    let end = history.back().map(|s| s.at);
    let mut runs: Vec<Vec<(f64, f64)>> = vec![];
    let mut previous = None;
    let mut run = vec![];
    for sample in history {
        if (sample.values[index].is_none()
            || previous.is_some_and(|at| sample.at.saturating_duration_since(at) > INTERVAL * 3))
            && !run.is_empty()
        {
            runs.push(std::mem::take(&mut run));
        }
        previous = Some(sample.at);
        if let (Some(value), Some(end)) = (sample.values[index], end) {
            let x = 60.0
                * (1.0
                    - end.saturating_duration_since(sample.at).as_secs_f64()
                        / HISTORY.as_secs_f64());
            run.push((x.max(0.0), 1.0 + 14.0 * (1.0 - value.clamp(0.0, 1.0))));
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }

    for points in &mut runs {
        if points.len() == 1 {
            let (x, y) = points[0];
            points.insert(0, ((x - 2.0).max(0.0), y));
        }
    }
    runs
}
