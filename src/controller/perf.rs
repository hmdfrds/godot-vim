//! Per-keystroke latency measurement exposed via `:perf`.
//!
//! Records a four-phase timing breakdown (context build, engine process,
//! effects dispatch, UI update) per keystroke and computes percentile
//! statistics over a rolling window, with the time `begin_entry` took and
//! the drift node count.

/// Newtype preventing confusion between microsecond values and other `u64`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Microseconds(pub(crate) u64);

impl std::fmt::Display for Microseconds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}us", self.0)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FrameMetrics {
    pub(crate) context_build_us: Microseconds,
    pub(crate) engine_process_us: Microseconds,
    pub(crate) effects_dispatch_us: Microseconds,
    pub(crate) ui_update_us: Microseconds,
    pub(crate) total_us: Microseconds,
    /// The catch-up with Godot before the key reached the engine.
    pub(crate) begin_entry_us: Microseconds,
}

#[derive(Debug)]
pub(crate) struct PerfTracker {
    frames: Vec<FrameMetrics>,
    cursor: usize,
    count: usize,
    budget_us: Microseconds,
}

impl PerfTracker {
    #[must_use]
    pub(crate) fn new(capacity: usize, budget_us: Microseconds) -> Self {
        assert!(capacity > 0, "PerfTracker capacity must be > 0");
        Self {
            frames: vec![FrameMetrics::default(); capacity],
            cursor: 0,
            count: 0,
            budget_us,
        }
    }

    pub(crate) fn record(&mut self, metrics: FrameMetrics) {
        if metrics.total_us > self.budget_us {
            log::warn!(
                "Frame budget exceeded: {} > {} | ctx={} eng={} fx={} ui={}",
                metrics.total_us,
                self.budget_us,
                metrics.context_build_us,
                metrics.engine_process_us,
                metrics.effects_dispatch_us,
                metrics.ui_update_us,
            );
        }
        self.frames[self.cursor] = metrics;
        self.cursor = (self.cursor + 1) % self.frames.len();
        if self.count < self.frames.len() {
            self.count += 1;
        }
    }

    /// The median `begin_entry` time over the window.
    #[must_use]
    pub(crate) fn begin_entry_p50(&self) -> Microseconds {
        let mut times: Vec<Microseconds> = self.frames[..self.count]
            .iter()
            .map(|f| f.begin_entry_us)
            .collect();
        if times.is_empty() {
            return Microseconds(0);
        }
        times.sort_unstable();
        times[(times.len() - 1) / 2]
    }

    #[must_use]
    pub(crate) fn percentiles(&self) -> (Microseconds, Microseconds, Microseconds, Microseconds) {
        if self.count == 0 {
            return (
                Microseconds(0),
                Microseconds(0),
                Microseconds(0),
                Microseconds(0),
            );
        }
        let mut totals: Vec<Microseconds> = self.frames[..self.count]
            .iter()
            .map(|f| f.total_us)
            .collect();
        totals.sort_unstable();
        let p = |pct: f64| -> Microseconds {
            let idx = ((pct / 100.0) * (totals.len() as f64 - 1.0))
                .ceil()
                .max(0.0) as usize;
            totals[idx.min(totals.len() - 1)]
        };
        let &last = totals.last().unwrap_or(&Microseconds(0));
        (p(50.0), p(95.0), p(99.0), last)
    }

    pub(crate) fn reset(&mut self) {
        self.count = 0;
        self.cursor = 0;
        reset_counts();
    }

    /// `drift_nodes` is the attached editor's count (`HostSync`).
    #[must_use]
    pub(crate) fn format_report(&self, drift_nodes: u64) -> String {
        let (p50, p95, p99, max) = self.percentiles();
        format!(
            ":perf ({} frames)\n  p50: {}\n  p95: {}\n  p99: {}\n  max: {}\n  budget: {}\n  \
             begin_entry p50: {}\n  drift nodes: {}\n{}",
            self.count,
            p50,
            p95,
            p99,
            max,
            self.budget_us,
            self.begin_entry_p50(),
            drift_nodes,
            counts().report()
        )
    }
}

/// The gate counters of `:perf`, since the last `:perf reset`.
///
/// Thread-local: Godot calls the plugin on its main thread only, and each
/// test runs on its own thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Every read of a CodeEdit's whole text (`read_text`).
    pub(crate) text_reads: u64,
    /// Keys Godot typed in Insert mode, as noted.
    pub(crate) typed_keys: u64,
    /// Reads made by the pulls that took text Godot typed.
    pub(crate) typed_reads: u64,
    /// Keys the engine ran from its typeahead (mappings, macros, `.`) in a
    /// pass of their own: a mapping's first key runs in the pass of the key
    /// that completed it, so `Q` mapped to 200 keys drains 199.
    pub(crate) drained_keys: u64,
    /// The engine's own whole-text copies over the calls that drained keys.
    pub(crate) drained_copies: u64,
    /// Engine passes, one per context the session built, counted where it
    /// asks the host's `buffer_id`: counts the keys a call drained.
    pub(crate) passes: u64,
}

thread_local! {
    static COUNTS: std::cell::Cell<Counts> = const { std::cell::Cell::new(Counts {
        text_reads: 0,
        typed_keys: 0,
        typed_reads: 0,
        drained_keys: 0,
        drained_copies: 0,
        passes: 0,
    }) };
}

pub(crate) fn count(f: impl FnOnce(&mut Counts)) {
    COUNTS.with(|c| {
        let mut counts = c.get();
        f(&mut counts);
        c.set(counts);
    });
}

#[must_use]
pub(crate) fn counts() -> Counts {
    COUNTS.with(std::cell::Cell::get)
}

pub(crate) fn reset_counts() {
    COUNTS.with(|c| c.set(Counts::default()));
}

/// At most one whole-text read per Godot-typed key.
const GET_TEXT_PER_TYPED_KEY: u64 = 1;

impl Counts {
    /// `:perf gate`'s line: each gate is checked over the keys of its kind
    /// since `:perf reset`, and a window with no key of either kind fails.
    #[must_use]
    pub(crate) fn gate(&self) -> String {
        let mut failed = Vec::new();
        if self.typed_keys == 0 && self.drained_keys == 0 {
            failed.push("no key".to_owned());
        }
        if self.typed_reads > self.typed_keys * GET_TEXT_PER_TYPED_KEY {
            failed.push(format!("{} get_text calls", self.typed_reads));
        }
        if self.drained_copies > 0 {
            failed.push(format!("{} whole-text copies", self.drained_copies));
        }
        let verdict = if failed.is_empty() {
            "pass".to_owned()
        } else {
            format!("fail ({})", failed.join(", "))
        };
        format!(
            "perf gate: {verdict}, {} Godot-typed keys, {} drained keys",
            self.typed_keys, self.drained_keys
        )
    }

    fn per(n: u64, d: u64) -> String {
        n.saturating_mul(100).checked_div(d).map_or_else(
            || "-".to_owned(),
            |hundredths| format!("{}.{:02}", hundredths / 100, hundredths % 100),
        )
    }

    #[must_use]
    pub(crate) fn report(&self) -> String {
        format!(
            "  get_text per Godot-typed key: {} ({} reads, {} keys; {} reads in all)
  \
             whole-text copies per drained key: {} ({} copies, {} keys)",
            Self::per(self.typed_reads, self.typed_keys),
            self.typed_reads,
            self.typed_keys,
            self.text_reads,
            Self::per(self.drained_copies, self.drained_keys),
            self.drained_copies,
            self.drained_keys,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us(val: u64) -> Microseconds {
        Microseconds(val)
    }

    #[test]
    fn empty_tracker_returns_zeros() {
        let tracker = PerfTracker::new(100, us(2000));
        assert_eq!(tracker.percentiles(), (us(0), us(0), us(0), us(0)));
    }

    #[test]
    fn single_frame() {
        let mut tracker = PerfTracker::new(100, us(2000));
        tracker.record(FrameMetrics {
            total_us: us(500),
            ..Default::default()
        });
        let (p50, _, _, max) = tracker.percentiles();
        assert_eq!(p50, us(500));
        assert_eq!(max, us(500));
    }

    #[test]
    fn ring_buffer_wraps() {
        let mut tracker = PerfTracker::new(3, us(2000));
        tracker.record(FrameMetrics {
            total_us: us(100),
            ..Default::default()
        });
        tracker.record(FrameMetrics {
            total_us: us(200),
            ..Default::default()
        });
        tracker.record(FrameMetrics {
            total_us: us(300),
            ..Default::default()
        });
        tracker.record(FrameMetrics {
            total_us: us(400),
            ..Default::default()
        });
        // Capacity 3, so oldest (100) was overwritten
        assert_eq!(tracker.count, 3);
        let (_, _, _, max) = tracker.percentiles();
        assert_eq!(max, us(400));
    }

    #[test]
    fn reset_clears() {
        let mut tracker = PerfTracker::new(100, us(2000));
        tracker.record(FrameMetrics {
            total_us: us(500),
            ..Default::default()
        });
        tracker.reset();
        assert_eq!(tracker.percentiles(), (us(0), us(0), us(0), us(0)));
    }

    #[test]
    fn format_report_includes_stats() {
        let mut tracker = PerfTracker::new(100, us(2000));
        tracker.record(FrameMetrics {
            total_us: us(500),
            ..Default::default()
        });
        let report = tracker.format_report(0);
        assert!(report.contains(":perf"));
        assert!(report.contains("500us"));
    }

    #[test]
    fn format_report_shows_the_begin_entry_median_and_drift() {
        let mut tracker = PerfTracker::new(100, us(2000));
        for t in [9, 30, 12] {
            tracker.record(FrameMetrics {
                total_us: us(500),
                begin_entry_us: us(t),
                ..Default::default()
            });
        }
        let report = tracker.format_report(2);
        assert!(report.contains("\n  begin_entry p50: 12us"), "{report}");
        assert!(report.contains("\n  drift nodes: 2"), "{report}");
    }

    #[test]
    fn the_gate_checks_each_kind_it_has_keys_of() {
        let mut c = Counts::default();
        assert_eq!(
            c.gate(),
            "perf gate: fail (no key), 0 Godot-typed keys, 0 drained keys"
        );
        c.typed_keys = 200;
        c.typed_reads = 200;
        assert_eq!(
            c.gate(),
            "perf gate: pass, 200 Godot-typed keys, 0 drained keys"
        );
        c.typed_reads = 201;
        c.drained_keys = 200;
        c.drained_copies = 3;
        assert_eq!(
            c.gate(),
            "perf gate: fail (201 get_text calls, 3 whole-text copies), 200 Godot-typed keys, \
             200 drained keys"
        );
    }

    #[test]
    fn the_report_divides_in_hundredths() {
        let c = Counts {
            text_reads: 410,
            typed_keys: 200,
            typed_reads: 201,
            drained_keys: 0,
            ..Counts::default()
        };
        let report = c.report();
        assert!(
            report.contains("per Godot-typed key: 1.00 (201 reads, 200 keys; 410 reads in all)"),
            "{report}"
        );
        assert!(
            report.contains("per drained key: - (0 copies, 0 keys)"),
            "{report}"
        );
    }

    #[test]
    fn a_reset_clears_the_counters() {
        count(|c| c.typed_keys += 3);
        PerfTracker::new(1, us(1)).reset();
        assert_eq!(counts(), Counts::default());
    }

    #[test]
    #[should_panic(expected = "PerfTracker capacity must be > 0")]
    fn zero_capacity_panics() {
        let _ = PerfTracker::new(0, us(2000));
    }
}
