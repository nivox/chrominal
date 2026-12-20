use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::viewport::effective_scale;
use crate::cli::{RenderScale, ScreencastFormat};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveFormat {
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScreencastAction {
    RestartScreencast,
    UpdateMetricsAndScreencast,
}

pub(super) const SUBSTANTIAL_PX: usize = 16_000;
pub(super) const HEAVY_PNG_BYTES: usize = 500_000;
pub(super) const BURST_PNG_BYTES: usize = 250_000;
pub(super) const RENDER_TIER_RATIOS: &[f64] = &[1.0, 0.75, 0.5, 0.375];
pub(super) const RENDER_TIER_EVERY_NTH: &[u8] = &[1, 1, 2, 3];

pub(super) struct ScreencastController {
    pub(super) pref: ScreencastFormat,
    pub(super) quality: u8,
    pub(super) render_scale: RenderScale,
    pub(super) max_fps: u8,
    pub(super) active: ActiveFormat,
    pub(super) tier: usize,
    pub(super) heavy_streak: u8,
    pub(super) slow_streak: u8,
    pub(super) fast_streak: u8,
    pub(super) recent_frames: VecDeque<Instant>,
    pub(super) last_downgrade: Option<Instant>,
    pub(super) last_tier_change: Option<Instant>,
    pub(super) last_frame_at: Instant,
    pub(super) last_any_change_at: Instant,
    pub(super) last_ack_sent_at: Option<Instant>,
    pub(super) last_frame_done_at: Instant,
    pub(super) chrome_frame_ms_ewma: f64,
    pub(super) cdp_rtt_ms_ewma: f64,
    pub(super) last_frame_cost_ms: f64,
}

impl ScreencastController {
    pub(super) fn new(
        pref: ScreencastFormat,
        quality: u8,
        render_scale: RenderScale,
        max_fps: u8,
    ) -> Self {
        let active = match pref {
            ScreencastFormat::Jpeg => ActiveFormat::Jpeg,
            ScreencastFormat::Auto | ScreencastFormat::Png => ActiveFormat::Png,
        };
        let now = Instant::now();
        Self {
            pref,
            quality,
            render_scale,
            max_fps: max_fps.clamp(1, 60),
            active,
            tier: 0,
            heavy_streak: 0,
            slow_streak: 0,
            fast_streak: 0,
            recent_frames: VecDeque::new(),
            last_downgrade: None,
            last_tier_change: None,
            last_frame_at: now,
            last_any_change_at: now,
            last_ack_sent_at: None,
            last_frame_done_at: now,
            chrome_frame_ms_ewma: 0.0,
            cdp_rtt_ms_ewma: 0.0,
            last_frame_cost_ms: 0.0,
        }
    }

    pub(super) fn clear_streak(&mut self) {
        self.heavy_streak = 0;
        self.slow_streak = 0;
        self.fast_streak = 0;
        self.recent_frames.clear();
    }

    pub(super) fn on_reset(&mut self) -> Option<ActiveFormat> {
        self.clear_streak();
        self.last_ack_sent_at = None;
        if self.pref == ScreencastFormat::Auto && self.active == ActiveFormat::Jpeg {
            self.active = ActiveFormat::Png;
            return Some(ActiveFormat::Png);
        }
        None
    }

    pub(super) fn on_ack_sent(&mut self, now: Instant) {
        self.last_ack_sent_at = Some(now);
    }

    pub(super) fn on_cdp_frame_arrived(&mut self, now: Instant) {
        if let Some(ack_at) = self.last_ack_sent_at.take() {
            let ms = now.saturating_duration_since(ack_at).as_secs_f64() * 1000.0;
            // Ignore long idle gaps where Chrome simply had nothing to paint.
            if ms <= 1000.0 {
                self.chrome_frame_ms_ewma = if self.chrome_frame_ms_ewma == 0.0 {
                    ms
                } else {
                    self.chrome_frame_ms_ewma * 0.7 + ms * 0.3
                };
            }
        }
    }

    pub(super) fn on_cdp_rtt(&mut self, rtt_ms: f64) {
        if rtt_ms.is_finite() && (0.0..=5000.0).contains(&rtt_ms) {
            self.cdp_rtt_ms_ewma = if self.cdp_rtt_ms_ewma == 0.0 {
                rtt_ms
            } else {
                self.cdp_rtt_ms_ewma * 0.7 + rtt_ms * 0.3
            };
        }
    }

    pub(super) fn every_nth_for_tier(&self, tier: usize) -> u8 {
        match self.render_scale {
            RenderScale::Fixed(_) => 1,
            RenderScale::Auto => RENDER_TIER_EVERY_NTH.get(tier).copied().unwrap_or(1),
        }
    }

    pub(super) fn every_nth_frame(&self) -> u8 {
        self.every_nth_for_tier(self.tier)
    }

    pub(super) fn render_dpr_for_tier(&self, tier: usize, layout_scale: f64, zoom_pct: u16) -> f64 {
        let eff_layout = effective_scale(layout_scale, zoom_pct);
        match self.render_scale {
            RenderScale::Fixed(fixed) => {
                (fixed * (zoom_pct as f64 / 100.0)).clamp(0.25, eff_layout.max(fixed))
            }
            RenderScale::Auto => {
                let ratio = RENDER_TIER_RATIOS.get(tier).copied().unwrap_or(1.0);
                // Never drop below 1.0 DPR automatically: sub-1x rendering makes text
                // blurry on 1x displays; only manual --render-scale can go below 1.0.
                let floor = eff_layout.min(1.0);
                (eff_layout * ratio).clamp(floor, eff_layout)
            }
        }
    }

    pub(super) fn render_dpr(&self, layout_scale: f64, zoom_pct: u16) -> f64 {
        self.render_dpr_for_tier(self.tier, layout_scale, zoom_pct)
    }

    pub(super) fn ack_pacing(
        &self,
        focused: bool,
        overlay_open: bool,
        last_activity: Instant,
        last_substantial_change: Instant,
        now: Instant,
    ) -> (Duration, Duration) {
        let min_interval = Duration::from_secs_f64(1.0 / (self.max_fps.max(1) as f64));
        let act_elapsed = now.saturating_duration_since(last_activity);
        let sub_elapsed = now.saturating_duration_since(last_substantial_change);
        let target_interval = if !focused {
            Duration::from_millis(500).max(min_interval)
        } else if overlay_open {
            Duration::from_millis(400).max(min_interval)
        } else if act_elapsed <= Duration::from_millis(500) {
            min_interval
        } else if sub_elapsed <= Duration::from_millis(1500) {
            min_interval.max(Duration::from_millis(66))
        } else if act_elapsed <= Duration::from_secs(2) {
            min_interval.max(Duration::from_millis(100))
        } else {
            min_interval.max(Duration::from_millis(400))
        };

        let cost_excess = (self.last_frame_cost_ms - 20.0).max(0.0);
        let rtt_excess = (self.cdp_rtt_ms_ewma - 60.0).max(0.0);
        let cooldown_ms = (cost_excess * 1.25 + rtt_excess * 0.5).min(300.0);
        (target_interval, Duration::from_millis(cooldown_ms as u64))
    }

    pub(super) fn step_tier(
        &mut self,
        dir: isize,
        layout_scale: f64,
        zoom_pct: u16,
        now: Instant,
    ) -> Option<ScreencastAction> {
        let old_dpr = self.render_dpr(layout_scale, zoom_pct);
        let old_nth = self.every_nth_frame();
        let max_tier = RENDER_TIER_RATIOS.len() - 1;
        let mut candidate = self.tier;
        loop {
            let next = if dir > 0 {
                if candidate >= max_tier {
                    return None;
                }
                candidate + 1
            } else {
                if candidate == 0 {
                    return None;
                }
                candidate - 1
            };
            candidate = next;
            let new_dpr = self.render_dpr_for_tier(candidate, layout_scale, zoom_pct);
            let new_nth = self.every_nth_for_tier(candidate);
            let dpr_changed = (new_dpr - old_dpr).abs() > 1e-6;
            if dpr_changed || new_nth != old_nth {
                self.tier = candidate;
                self.last_tier_change = Some(now);
                return Some(if dpr_changed {
                    ScreencastAction::UpdateMetricsAndScreencast
                } else {
                    ScreencastAction::RestartScreencast
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_frame(
        &mut self,
        encoded_len: usize,
        decode_total_ms: f64,
        layers_ms: f64,
        is_noop: bool,
        changed_px: usize,
        force_whole: bool,
        layout_scale: f64,
        zoom_pct: u16,
        now: Instant,
    ) -> Option<ScreencastAction> {
        if now.saturating_duration_since(self.last_frame_at) > Duration::from_secs(2) {
            self.heavy_streak = 0;
            self.slow_streak = 0;
        }
        self.last_frame_at = now;
        self.last_frame_done_at = now;

        // Use pure CPU/client pipeline time (plus CDP RTT below) rather than
        // ack-to-frame wall time, which includes idle time when the page isn't painting.
        let client_ms = decode_total_ms + layers_ms;
        self.last_frame_cost_ms = client_ms;

        let substantial = !is_noop && changed_px >= SUBSTANTIAL_PX;
        if !is_noop {
            self.last_any_change_at = now;
        }
        if force_whole || is_noop {
            return None;
        }

        if self.pref == ScreencastFormat::Auto && self.active == ActiveFormat::Png {
            let is_heavy =
                encoded_len >= HEAVY_PNG_BYTES || decode_total_ms >= 20.0 || client_ms >= 35.0;
            let is_burst_candidate =
                substantial && (encoded_len >= BURST_PNG_BYTES || decode_total_ms >= 15.0);
            if is_burst_candidate {
                self.recent_frames.push_back(now);
            }
            while self
                .recent_frames
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_millis(500))
            {
                self.recent_frames.pop_front();
            }
            if is_heavy {
                self.heavy_streak = self.heavy_streak.saturating_add(1);
            } else {
                self.heavy_streak = 0;
            }
            if self.heavy_streak >= 3 || self.recent_frames.len() >= 4 {
                self.active = ActiveFormat::Jpeg;
                self.heavy_streak = 0;
                self.slow_streak = 0;
                self.recent_frames.clear();
                self.last_downgrade = Some(now);
                return Some(ScreencastAction::RestartScreencast);
            }
        }

        if self.render_scale == RenderScale::Auto {
            let format_settled =
                self.pref != ScreencastFormat::Auto || self.active == ActiveFormat::Jpeg;
            let tier_cooldown_ok = self
                .last_tier_change
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(1500));
            let is_overloaded = client_ms >= 30.0 || self.cdp_rtt_ms_ewma >= 80.0;
            let is_very_fast = client_ms <= 12.0 && self.cdp_rtt_ms_ewma <= 30.0;

            if format_settled && tier_cooldown_ok && is_overloaded {
                self.slow_streak = self.slow_streak.saturating_add(1);
                self.fast_streak = 0;
                if self.slow_streak >= 3 {
                    self.slow_streak = 0;
                    return self.step_tier(1, layout_scale, zoom_pct, now);
                }
            } else if is_very_fast && self.tier > 0 {
                self.fast_streak = self.fast_streak.saturating_add(1);
                self.slow_streak = 0;
                let upgrade_cooldown_ok = self
                    .last_tier_change
                    .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5));
                if self.fast_streak >= 5 && upgrade_cooldown_ok {
                    self.fast_streak = 0;
                    return self.step_tier(-1, layout_scale, zoom_pct, now);
                }
            } else {
                self.slow_streak = 0;
                self.fast_streak = 0;
            }
        }
        None
    }

    pub(super) fn maybe_idle_upgrade(
        &mut self,
        last_scroll_input: Instant,
        force_whole: bool,
        now: Instant,
    ) -> Option<ActiveFormat> {
        if self.pref != ScreencastFormat::Auto || force_whole || self.active != ActiveFormat::Jpeg {
            return None;
        }
        if self
            .last_downgrade
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1500))
        {
            return None;
        }
        if now.saturating_duration_since(self.last_any_change_at) >= Duration::from_millis(500)
            && now.saturating_duration_since(last_scroll_input) >= Duration::from_millis(500)
        {
            self.active = ActiveFormat::Png;
            self.heavy_streak = 0;
            self.recent_frames.clear();
            return Some(ActiveFormat::Png);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub(super) fn screencast_controller_adapts_with_hysteresis() {
        let mut sc = ScreencastController::new(ScreencastFormat::Auto, 75, RenderScale::Auto, 30);
        let t0 = Instant::now();
        assert_eq!(sc.active, ActiveFormat::Png);

        // Tiny fast deltas in Png mode never trigger burst downgrade.
        for i in 0..6 {
            let now = t0 + Duration::from_millis(i * 40);
            assert_eq!(
                sc.on_frame(50_000, 5.0, 2.0, false, 500, false, 2.0, 100, now),
                None
            );
        }
        assert_eq!(sc.active, ActiveFormat::Png);

        // One or two heavy frames do not switch yet.
        let t1 = t0 + Duration::from_millis(300);
        assert_eq!(
            sc.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t1),
            None
        );
        assert_eq!(
            sc.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t1 + Duration::from_millis(40)
            ),
            None
        );
        assert_eq!(sc.active, ActiveFormat::Png);

        // Third consecutive heavy frame switches to Jpeg.
        let t_down = t1 + Duration::from_millis(80);
        assert_eq!(
            sc.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t_down),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc.active, ActiveFormat::Jpeg);

        // Idle upgrade blocked during 1.5s cooldown.
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_down + Duration::from_millis(1000)),
            None
        );

        // Active small animation blocks idle upgrade back to Png (prevents N100 PNG trap).
        let t_anim = t_down + Duration::from_secs(2);
        assert_eq!(
            sc.on_frame(60_000, 4.0, 2.0, false, 500, false, 2.0, 100, t_anim),
            None
        );
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_anim + Duration::from_millis(200)),
            None
        );

        // Once genuinely idle (>=500ms without non-noop changes), upgrades back to Png.
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_anim + Duration::from_millis(600)),
            Some(ActiveFormat::Png)
        );
        assert_eq!(sc.active, ActiveFormat::Png);

        // Small animation with heavy PNGs still downgrades to Jpeg (fixes N100 PNG trap).
        let t_png = t_anim + Duration::from_secs(1);
        assert_eq!(
            sc.on_frame(2_800_000, 45.0, 5.0, false, 500, false, 2.0, 100, t_png),
            None
        );
        assert_eq!(
            sc.on_frame(
                2_800_000,
                45.0,
                5.0,
                false,
                500,
                false,
                2.0,
                100,
                t_png + Duration::from_millis(100)
            ),
            None
        );
        assert_eq!(
            sc.on_frame(
                2_800_000,
                45.0,
                5.0,
                false,
                500,
                false,
                2.0,
                100,
                t_png + Duration::from_millis(200)
            ),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc.active, ActiveFormat::Jpeg);

        // Fixed format never switches format.
        let mut fixed =
            ScreencastController::new(ScreencastFormat::Png, 75, RenderScale::Fixed(2.0), 30);
        for i in 0..4 {
            assert_eq!(
                fixed.on_frame(
                    900_000,
                    80.0,
                    10.0,
                    false,
                    100_000,
                    false,
                    2.0,
                    100,
                    t0 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(fixed.active, ActiveFormat::Png);

        // Heavy streak decays if >2s elapsed between frames.
        let mut decay =
            ScreencastController::new(ScreencastFormat::Auto, 75, RenderScale::Auto, 30);
        assert_eq!(
            decay.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t0),
            None
        );
        assert_eq!(
            decay.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t0 + Duration::from_millis(50)
            ),
            None
        );
        assert_eq!(
            decay.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t0 + Duration::from_secs(4)
            ),
            None
        );
        assert_eq!(decay.active, ActiveFormat::Png);
    }

    #[test]
    pub(super) fn adaptive_render_dpr_tiers_and_duty_cycle_pacing() {
        let mut sc = ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Auto, 30);
        let t0 = Instant::now();
        assert_eq!(sc.tier, 0);
        assert!((sc.render_dpr(2.0, 100) - 2.0).abs() < 1e-6);
        assert_eq!(sc.every_nth_frame(), 1);

        // Idle gaps (e.g. 300ms between ack and next paint) with fast client_ms
        // must NOT trigger false overload on fast machines.
        for i in 0..4 {
            let ack_t = t0 + Duration::from_millis(i * 400);
            let frame_t = ack_t + Duration::from_millis(300);
            sc.on_ack_sent(ack_t);
            sc.on_cdp_frame_arrived(frame_t);
            assert_eq!(
                sc.on_frame(100_000, 6.0, 2.0, false, 50_000, false, 2.0, 100, frame_t),
                None
            );
        }
        assert_eq!(sc.tier, 0);

        // 3 consecutive slow frames (client_ms >= 30ms) step down to tier 1 (0.75x = 1.5 DPR).
        let t_slow = t0 + Duration::from_secs(2);
        for i in 0..2 {
            assert_eq!(
                sc.on_frame(
                    400_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    2.0,
                    100,
                    t_slow + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc.on_frame(
                400_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                2.0,
                100,
                t_slow + Duration::from_millis(200)
            ),
            Some(ScreencastAction::UpdateMetricsAndScreencast)
        );
        assert_eq!(sc.tier, 1);
        assert!((sc.render_dpr(2.0, 100) - 1.5).abs() < 1e-6);
        // On a 1x display, auto render DPR never drops below 1.0 (keeps text crisp).
        assert!((sc.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);

        // After 1.5s cooldown, 3 more slow frames step down to tier 2 (0.5x = 1.0 DPR, everyNthFrame=2).
        let t1 = t_slow + Duration::from_secs(2);
        for i in 0..2 {
            assert_eq!(
                sc.on_frame(
                    300_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    2.0,
                    100,
                    t1 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc.on_frame(
                300_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                2.0,
                100,
                t1 + Duration::from_millis(200)
            ),
            Some(ScreencastAction::UpdateMetricsAndScreencast)
        );
        assert_eq!(sc.tier, 2);
        assert!((sc.render_dpr(2.0, 100) - 1.0).abs() < 1e-6);
        assert!((sc.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);
        assert_eq!(sc.every_nth_frame(), 2);

        // On a 1x display, stepping down skips no-op tier 1 straight to tier 2 (everyNthFrame=2)
        // and restarts screencast without redundant setDeviceMetricsOverride.
        let mut sc_1x =
            ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Auto, 30);
        for i in 0..2 {
            assert_eq!(
                sc_1x.on_frame(
                    300_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    1.0,
                    100,
                    t0 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc_1x.on_frame(
                300_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                1.0,
                100,
                t0 + Duration::from_millis(200)
            ),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc_1x.tier, 2);
        assert_eq!(sc_1x.every_nth_frame(), 2);
        assert!((sc_1x.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);

        // Duty-cycle cooldown kicks in after slow frames, and overlay throttles ACKs.
        let (interval_active, cooldown_slow) = sc.ack_pacing(true, false, t1, t1, t1);
        assert_eq!(interval_active, Duration::from_secs_f64(1.0 / 30.0));
        assert!(cooldown_slow >= Duration::from_millis(20));

        let (interval_overlay, _) = sc.ack_pacing(true, true, t1, t1, t1);
        assert_eq!(interval_overlay, Duration::from_millis(400));

        // Fixed render_scale pins DPR and --max-fps caps active interval.
        let fixed =
            ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Fixed(1.0), 10);
        assert!((fixed.render_dpr(2.0, 100) - 1.0).abs() < 1e-6);
        let (interval_10fps, cooldown_fast) = fixed.ack_pacing(true, false, t1, t1, t1);
        assert_eq!(interval_10fps, Duration::from_millis(100));
        assert_eq!(cooldown_fast, Duration::ZERO);
    }
}
