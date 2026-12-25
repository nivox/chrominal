use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::term::layers::UpdateStats;

const FPS_WINDOW: Duration = Duration::from_secs(1);
const IDLE_THRESHOLD: Duration = Duration::from_secs(1);
const UI_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LayerSnapshot {
    pub(super) mode: &'static str,
    pub(super) placed_count: usize,
    pub(super) kept_pct: u8,
    pub(super) shifted_pct: u8,
    pub(super) replaced_pct: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PerfSnapshot {
    pub(super) fps: usize,
    pub(super) is_idle: bool,
    pub(super) layers: Option<LayerSnapshot>,
}

pub(super) struct PerfStats {
    frame_times: VecDeque<Instant>,
    last_layers: Option<LayerSnapshot>,
    last_frame_at: Option<Instant>,
    last_ui_refresh: Instant,
    last_rendered_snapshot: Option<PerfSnapshot>,
}

impl PerfStats {
    pub(super) fn new() -> Self {
        Self {
            frame_times: VecDeque::new(),
            last_layers: None,
            last_frame_at: None,
            last_ui_refresh: Instant::now(),
            last_rendered_snapshot: None,
        }
    }

    pub(super) fn on_frame(&mut self, stats: &UpdateStats, now: Instant) {
        self.prune(now);
        if stats.mode == "noop" {
            return;
        }
        self.frame_times.push_back(now);
        self.last_frame_at = Some(now);
        let (kept_pct, shifted_pct, replaced_pct) = to_percentages(
            stats.total_px,
            stats.kept_px,
            stats.shifted_px,
            stats.replaced_px,
        );
        self.last_layers = Some(LayerSnapshot {
            mode: stats.mode,
            placed_count: stats.placed_count,
            kept_pct,
            shifted_pct,
            replaced_pct,
        });
    }

    pub(super) fn snapshot(&self, now: Instant) -> PerfSnapshot {
        let fps = self
            .frame_times
            .iter()
            .filter(|&&t| now.saturating_duration_since(t) < FPS_WINDOW)
            .count();
        let is_idle = self
            .last_frame_at
            .is_none_or(|t| now.saturating_duration_since(t) >= IDLE_THRESHOLD);
        PerfSnapshot {
            fps,
            is_idle,
            layers: self.last_layers,
        }
    }

    /// Returns true if the perf bar should be redrawn.
    /// Throttles updates while active and redraws promptly when idle/FPS decays.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.prune(now);
        let snap = self.snapshot(now);
        let prev = self.last_rendered_snapshot;
        if prev == Some(snap) {
            return false;
        }
        let became_idle_or_zero =
            prev.is_some_and(|p| (!p.is_idle && snap.is_idle) || (p.fps > 0 && snap.fps == 0));
        let interval_elapsed =
            now.saturating_duration_since(self.last_ui_refresh) >= UI_REFRESH_INTERVAL;
        if prev.is_none() || became_idle_or_zero || interval_elapsed {
            self.last_rendered_snapshot = Some(snap);
            self.last_ui_refresh = now;
            return true;
        }
        false
    }

    pub(super) fn record_rendered(&mut self, snap: PerfSnapshot, now: Instant) {
        self.last_rendered_snapshot = Some(snap);
        self.last_ui_refresh = now;
    }

    pub(super) fn on_idle_flatten(&mut self, placed_count: usize) {
        if let Some(ref mut l) = self.last_layers {
            l.placed_count = placed_count;
        }
        self.invalidate_ui();
    }

    pub(super) fn invalidate_ui(&mut self) {
        self.last_rendered_snapshot = None;
    }

    fn prune(&mut self, now: Instant) {
        while self
            .frame_times
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= FPS_WINDOW)
        {
            self.frame_times.pop_front();
        }
    }
}

fn to_percentages(total_px: u64, kept_px: u64, shifted_px: u64, replaced_px: u64) -> (u8, u8, u8) {
    if total_px == 0 {
        return (100, 0, 0);
    }
    let vals = [kept_px, shifted_px, replaced_px];
    let mut floors = [0u8; 3];
    let mut rems = [(0usize, 0u128); 3];
    let denom = total_px as u128;
    let mut sum: u16 = 0;
    for (i, &v) in vals.iter().enumerate() {
        let num = (v as u128) * 100;
        let q = (num / denom).min(100) as u8;
        let r = num % denom;
        floors[i] = q;
        rems[i] = (i, r);
        sum += q as u16;
    }
    let mut leftover = 100u16.saturating_sub(sum) as usize;
    rems.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut idx = 0;
    while leftover > 0 {
        let slot = rems[idx % 3].0;
        if floors[slot] < 100 {
            floors[slot] += 1;
            leftover -= 1;
        }
        idx += 1;
    }
    (floors[0], floors[1], floors[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_stats(mode: &'static str, kept: u64, shifted: u64, replaced: u64) -> UpdateStats {
        let total_px = kept + shifted + replaced;
        UpdateStats {
            mode,
            strips: 1,
            placed_count: 4,
            changed_px: replaced as usize,
            total_px,
            kept_px: kept,
            shifted_px: shifted,
            replaced_px: replaced,
        }
    }

    #[test]
    fn tracks_fps_and_decays_to_idle_preserving_last_layers() {
        let mut perf = PerfStats::new();
        let t0 = Instant::now();

        let snap0 = perf.snapshot(t0);
        assert_eq!(snap0.fps, 0);
        assert!(snap0.is_idle);
        assert!(snap0.layers.is_none());

        perf.on_frame(&sample_stats("scroll_delta", 20, 60, 20), t0);
        perf.on_frame(
            &sample_stats("noop", 100, 0, 0),
            t0 + Duration::from_millis(50),
        );
        perf.on_frame(
            &sample_stats("delta", 70, 0, 30),
            t0 + Duration::from_millis(100),
        );

        let active = perf.snapshot(t0 + Duration::from_millis(200));
        assert_eq!(active.fps, 2);
        assert!(!active.is_idle);
        let l = active.layers.unwrap();
        assert_eq!(l.mode, "delta");
        assert_eq!((l.kept_pct, l.shifted_pct, l.replaced_pct), (70, 0, 30));

        // After > 1s without non-noop frames, FPS drops to 0 and idle is true,
        // while preserving the last non-noop layer breakdown.
        let idle = perf.snapshot(t0 + Duration::from_millis(1300));
        assert_eq!(idle.fps, 0);
        assert!(idle.is_idle);
        let l_idle = idle.layers.unwrap();
        assert_eq!(l_idle.mode, "delta");
        assert_eq!(
            (l_idle.kept_pct, l_idle.shifted_pct, l_idle.replaced_pct),
            (70, 0, 30)
        );
    }

    #[test]
    fn tick_throttles_active_updates_and_flushes_on_idle() {
        let mut perf = PerfStats::new();
        let t0 = Instant::now();
        assert!(perf.tick(t0));
        assert!(!perf.tick(t0 + Duration::from_millis(50)));

        perf.on_frame(
            &sample_stats("delta", 50, 0, 50),
            t0 + Duration::from_millis(100),
        );
        // Within 250ms refresh window: throttled.
        assert!(!perf.tick(t0 + Duration::from_millis(120)));
        // Past 250ms refresh window: redraw.
        assert!(perf.tick(t0 + Duration::from_millis(300)));
        // Transition to idle: redraws immediately.
        assert!(perf.tick(t0 + Duration::from_millis(1200)));
    }

    #[test]
    fn to_percentages_always_sums_to_100() {
        assert_eq!(to_percentages(0, 0, 0, 0), (100, 0, 0));
        let (k1, s1, r1) = to_percentages(1000, 334, 334, 332);
        assert_eq!(k1 + s1 + r1, 100);
        let (k2, s2, r2) = to_percentages(1000, 336, 336, 328);
        assert_eq!(k2 + s2 + r2, 100);
        let (k3, s3, r3) = to_percentages(3, 1, 1, 1);
        assert_eq!(k3 + s3 + r3, 100);
    }

    #[test]
    fn on_idle_flatten_updates_placed_count_and_invalidates() {
        let mut perf = PerfStats::new();
        let t0 = Instant::now();
        perf.on_frame(&sample_stats("delta", 70, 0, 30), t0);
        assert!(perf.tick(t0));
        assert!(!perf.tick(t0 + Duration::from_millis(10)));

        perf.on_idle_flatten(1);
        let snap = perf.snapshot(t0 + Duration::from_millis(10));
        let l = snap.layers.unwrap();
        assert_eq!(l.placed_count, 1);
        assert_eq!((l.kept_pct, l.shifted_pct, l.replaced_pct), (70, 0, 30));
        assert!(perf.tick(t0 + Duration::from_millis(10)));
    }

    #[test]
    fn record_rendered_prevents_redundant_tick_redraw() {
        let mut perf = PerfStats::new();
        let t0 = Instant::now();
        perf.on_frame(&sample_stats("delta", 50, 0, 50), t0);
        let snap = perf.snapshot(t0 + Duration::from_millis(50));
        perf.record_rendered(snap, t0 + Duration::from_millis(50));
        assert!(!perf.tick(t0 + Duration::from_millis(300)));
    }
}
