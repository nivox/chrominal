use std::collections::VecDeque;

#[allow(dead_code)]
pub struct WindowTracker {
    pub window_id: Option<i64>,
    pub learned_margin: (u32, u32),
    pub requested_viewport: (u32, u32),
    recent_viewports: VecDeque<(u32, u32)>,
    pub needs_screencast_restart: bool,
}

#[allow(dead_code)]
impl WindowTracker {
    pub fn new(is_macos: bool) -> Self {
        Self {
            window_id: None,
            learned_margin: if is_macos { (0, 143) } else { (0, 0) },
            requested_viewport: (800, 600),
            recent_viewports: VecDeque::new(),
            needs_screencast_restart: false,
        }
    }

    pub fn desired_window_bounds(&mut self, viewport: (u32, u32)) -> (u32, u32) {
        if self.requested_viewport != viewport {
            self.recent_viewports.push_back(self.requested_viewport);
            while self.recent_viewports.len() > 8 {
                self.recent_viewports.pop_front();
            }
            self.requested_viewport = viewport;
        }
        (
            viewport.0.saturating_add(self.learned_margin.0).max(500),
            viewport.1.saturating_add(self.learned_margin.1).max(100),
        )
    }

    pub fn is_stale_frame(&self, frame_css: (u32, u32)) -> bool {
        frame_css != self.requested_viewport && self.recent_viewports.contains(&frame_css)
    }

    pub fn observe_frame(&mut self, frame_css: (u32, u32), window_bounds: (u32, u32)) {
        if !self.is_stale_frame(frame_css) && window_bounds.1 > frame_css.1 {
            let dy = window_bounds.1 - frame_css.1;
            if dy <= 300 {
                self.learned_margin.1 = dy;
            }
        }
    }

    pub fn crop_rgb_if_clamped(
        mut rgb: Vec<u8>,
        frame_w: u32,
        frame_h: u32,
        target_w: u32,
    ) -> (u32, Vec<u8>) {
        if frame_w <= target_w || target_w == 0 {
            return (frame_w, rgb);
        }
        let src_stride = (frame_w * 3) as usize;
        let dst_stride = (target_w * 3) as usize;
        for y in 0..frame_h as usize {
            let src_off = y * src_stride;
            rgb.copy_within(src_off..src_off + dst_stride, y * dst_stride);
        }
        rgb.truncate(dst_stride * frame_h as usize);
        (target_w, rgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_tracker_learns_margin_rejects_stale_and_crops_500px() {
        let mut wt = WindowTracker::new(true);
        assert_eq!(wt.learned_margin, (0, 143));
        let bounds = wt.desired_window_bounds((400, 300));
        assert_eq!(bounds, (500, 443));
        wt.observe_frame((400, 300), (500, 450));
        assert_eq!(wt.learned_margin.1, 150);

        let _ = wt.desired_window_bounds((600, 400));
        assert!(wt.is_stale_frame((400, 300)));
        assert!(!wt.is_stale_frame((600, 400)));

        // Crop 500px wide frame down to 400px
        let rgb = vec![42u8; 500 * 10 * 3];
        let (cw, cropped) = WindowTracker::crop_rgb_if_clamped(rgb, 500, 10, 400);
        assert_eq!(cw, 400);
        assert_eq!(cropped.len(), 400 * 10 * 3);
    }
}
