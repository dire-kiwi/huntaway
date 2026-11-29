//! How late the server's scheduler is (apps/server/src/platform/Lag.ts): a tick that should come every [`TICK_MS`];
//! when it comes late, the runtime was busy for the difference. Its lateness goes in a histogram (since the start or
//! the last reset, which `admin.eventLoop` shows, and the minute's, which telemetry takes), and a stall of
//! `lag_log_ms` or more is logged and kept (the last [`STALLS`]).
//!
//! The TS server has one thread, which a slow query holds up for everyone; tokio has several, so here a late tick says
//! the runtime's workers were all busy (a blocking call on each), which is rarer and as bad.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

/// The ticker's period.
pub const TICK_MS: u64 = 20;
/// Stalls kept.
pub const STALLS: usize = 50;

/// Lateness in tenths of a millisecond, counted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Histogram {
    counts: BTreeMap<i64, u64>,
    pub count: u64,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

impl Histogram {
    /// With one more sample, `ms` late.
    pub fn record(&mut self, ms: f64) {
        *self.counts.entry((ms * 10.0).round() as i64).or_default() += 1;
        self.min = if self.count == 0 {
            ms
        } else {
            self.min.min(ms)
        };
        self.max = self.max.max(ms);
        self.count += 1;
        self.sum += ms;
    }

    /// The `p`th percentile (0–100), in ms; 0 for an empty histogram.
    pub fn percentile(&self, p: f64) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let rank = ((p / 100.0) * self.count as f64).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (key, n) in &self.counts {
            seen += n;
            if seen >= rank {
                return *key as f64 / 10.0;
            }
        }
        self.max
    }
}

fn round(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

/// What has been measured (`EventLoopReport`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LagReport {
    pub since: String,
    pub stall_log_ms: f64,
    pub delay_ms: Option<Delays>,
    /// Newest first.
    pub stalls: Vec<Stall>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delays {
    pub count: u64,
    pub min: f64,
    pub mean: f64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stall {
    pub at: String,
    pub ms: i64,
}

/// The minute's figures, for telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct Minute {
    pub p50: f64,
    pub p99: f64,
    pub max: f64,
}

struct State {
    since: String,
    all: Histogram,
    minute: Histogram,
    stalls: Vec<Stall>,
}

pub struct Lag {
    /// A tick this late or later is a stall (ms); 0 logs none.
    lag_log_ms: f64,
    state: Mutex<State>,
}

fn now() -> String {
    huntaway_store::columns::now_timestamp()
}

impl Lag {
    pub fn new(lag_log_ms: f64) -> Lag {
        Lag {
            lag_log_ms,
            state: Mutex::new(State {
                since: now(),
                all: Histogram::default(),
                minute: Histogram::default(),
                stalls: vec![],
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One tick that came `ms` late (the ticker's; tests give their own).
    pub fn tick(&self, ms: f64) {
        let late = ms.max(0.0);
        let stalled = self.lag_log_ms > 0.0 && late >= self.lag_log_ms;
        let mut s = self.state();
        s.all.record(late);
        s.minute.record(late);
        if stalled {
            s.stalls.push(Stall {
                at: now(),
                ms: late.round() as i64,
            });
            if s.stalls.len() > STALLS {
                s.stalls.remove(0);
            }
            drop(s);
            tracing::warn!("the event loop was blocked for {} ms", late.round() as i64);
        }
    }

    /// What's been measured since the start (or the last reset).
    pub fn report(&self) -> LagReport {
        let s = self.state();
        let h = &s.all;
        LagReport {
            since: s.since.clone(),
            stall_log_ms: self.lag_log_ms,
            delay_ms: (h.count > 0).then(|| Delays {
                count: h.count,
                min: round(h.min),
                mean: round(h.sum / h.count as f64),
                p50: round(h.percentile(50.0)),
                p90: round(h.percentile(90.0)),
                p99: round(h.percentile(99.0)),
                max: round(h.max),
            }),
            stalls: s.stalls.iter().rev().cloned().collect(),
        }
    }

    pub fn reset(&self) {
        let mut s = self.state();
        s.since = now();
        s.all = Histogram::default();
        s.stalls.clear();
    }

    /// The minute's p50, p99 and max (None with no ticks), starting the next minute's.
    pub fn take_minute(&self) -> Option<Minute> {
        let mut s = self.state();
        let h = std::mem::take(&mut s.minute);
        (h.count > 0).then(|| Minute {
            p50: h.percentile(50.0),
            p99: h.percentile(99.0),
            max: h.max,
        })
    }

    /// The ticker: every [`TICK_MS`], how late it came, until the returned task is aborted. Not in tests (a paused
    /// clock would make it spin).
    pub fn spawn_ticker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let lag = self.clone();
        tokio::spawn(async move {
            let period = Duration::from_millis(TICK_MS);
            loop {
                let before = tokio::time::Instant::now();
                tokio::time::sleep(period).await;
                let took = before.elapsed().as_secs_f64() * 1000.0;
                lag.tick(took - TICK_MS as f64);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_of_the_histogram() {
        let mut h = Histogram::default();
        for ms in [1.0, 1.0, 2.0, 3.0, 100.0] {
            h.record(ms);
        }
        assert_eq!(h.percentile(50.0), 2.0);
        assert_eq!(h.percentile(99.0), 100.0);
        assert_eq!(h.max, 100.0);
        assert_eq!(Histogram::default().percentile(50.0), 0.0);
    }

    #[test]
    fn a_late_tick_past_the_threshold_is_a_stall_and_reset_starts_again() {
        let lag = Lag::new(60.0);
        lag.tick(0.4);
        lag.tick(150.0);
        lag.tick(2.0);
        let report = lag.report();
        assert_eq!(report.stall_log_ms, 60.0);
        assert_eq!(
            report.stalls.iter().map(|s| s.ms).collect::<Vec<_>>(),
            [150]
        );
        let delays = report.delay_ms.unwrap();
        assert_eq!((delays.count, delays.max, delays.p50), (3, 150.0, 2.0));
        // The minute's, for telemetry's metrics, start again once taken.
        assert_eq!(lag.take_minute().unwrap().max, 150.0);
        assert_eq!(lag.take_minute(), None);
        lag.reset();
        let after = lag.report();
        assert_eq!((after.delay_ms, after.stalls), (None, vec![]));
    }

    #[test]
    fn no_stall_is_logged_with_the_threshold_at_0() {
        let lag = Lag::new(0.0);
        lag.tick(10_000.0);
        assert!(lag.report().stalls.is_empty());
    }
}
