//! How late what is due on this server is run, which says when something holds it up.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use crate::app::App;
use crate::contract::types::{EventLoopReport, EventLoopReportDelayMs, EventLoopReportStall};
use crate::error::Res;
use crate::platform::lock::held;
use crate::platform::time;
use crate::warn;

const TICK: Duration = Duration::from_millis(50);
const STALLS: usize = 50;

/// How often there was which delay, in tenths of a millisecond.
#[derive(Clone, Default)]
pub struct Histogram {
    counts: BTreeMap<u64, u32>,
    count: u32,
    sum: f64,
    least: f64,
    most: f64,
}
impl Histogram {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a delay, which is never below 0")]
    pub fn add(&mut self, ms: f64) {
        *self.counts.entry((ms * 10.0).round() as u64).or_default() += 1;
        self.least = if self.count == 0 { ms } else { self.least.min(ms) };
        self.most = self.most.max(ms);
        self.count += 1;
        self.sum += ms;
    }
    #[expect(clippy::cast_precision_loss, reason = "a delay in tenths of a millisecond")]
    pub fn percentile(&self, p: f64) -> f64 {
        let rank = (p / 100.0 * f64::from(self.count)).ceil().max(1.0);
        let mut seen = 0;
        let at = self.counts.iter().find(|(_, n)| {
            seen += **n;
            f64::from(seen) >= rank
        });
        at.map_or(self.most, |(tenths, _)| *tenths as f64 / 10.0)
    }
}

#[derive(Default)]
struct Seen {
    since: Option<String>,
    all: Histogram,
    minute: Histogram,
    stalls: VecDeque<EventLoopReportStall>,
}
#[derive(Default)]
pub struct Lag(Mutex<Seen>);

impl Lag {
    /// Something was run this much too late. `stall` is from when that is worth a line in the log, or 0 for never.
    pub fn add(&self, ms: f64, stall: f64) {
        let mut seen = held(&self.0);
        seen.all.add(ms);
        seen.minute.add(ms);
        if stall > 0.0 && ms >= stall {
            warn!("lag", "the server was held up for {ms:.0} ms");
            seen.stalls.push_front(EventLoopReportStall { at: time::now(), ms: ms.round() });
            seen.stalls.truncate(STALLS);
        }
    }
    pub fn report(&self, stall: f64, reset: bool) -> EventLoopReport {
        let mut seen = held(&self.0);
        let since = seen.since.get_or_insert_with(time::now).clone();
        let (h, tenth) = (&seen.all, |n: f64| (n * 10.0).round() / 10.0);
        let delay_ms = (h.count > 0).then(|| EventLoopReportDelayMs {
            count: h.count.into(),
            min: tenth(h.least),
            mean: tenth(h.sum / f64::from(h.count)),
            p50: h.percentile(50.0),
            p90: h.percentile(90.0),
            p99: h.percentile(99.0),
            max: tenth(h.most),
        });
        let report = EventLoopReport { since, stall_log_ms: stall, delay_ms, stalls: seen.stalls.iter().cloned().collect() };
        if reset {
            *seen = Seen { since: Some(time::now()), minute: std::mem::take(&mut seen.minute), ..Seen::default() };
        }
        report
    }
    /// The last minute's median, 99th percentile and longest.
    pub fn minute(&self) -> Option<[f64; 3]> {
        let h = std::mem::take(&mut held(&self.0).minute);
        (h.count > 0).then(|| [h.percentile(50.0), h.percentile(99.0), h.most])
    }
}

pub async fn ticking(app: App) -> Res<()> {
    held(&app.telemetry.lag.0).since = Some(time::now());
    loop {
        let due = Instant::now() + TICK;
        tokio::time::sleep_until(due).await;
        app.telemetry.lag.add(due.elapsed().as_secs_f64() * 1000.0, app.config.lag_log_ms);
    }
}
