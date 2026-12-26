use crate::cli::DarkMode;

#[derive(Debug, Clone)]
pub struct CachedThumb {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub target_id: String,
    pub session_id: Option<String>,
    pub opener_target_id: Option<String>,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub mru_seq: u64,
    pub thumbnail: Option<CachedThumb>,
    pub dark_mode: Option<DarkMode>,
}

pub struct TabManager {
    pub tabs: Vec<Tab>,
    pub active_idx: usize,
    mru_counter: u64,
}

impl TabManager {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active_idx: 0,
            mru_counter: 1,
        }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active_idx)
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active_idx)
    }

    pub fn active_session_id(&self) -> Option<&str> {
        self.active().and_then(|t| t.session_id.as_deref())
    }

    pub fn find_by_target(&self, target_id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.target_id == target_id)
    }

    pub fn find_by_session(&self, session_id: &str) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.session_id.as_deref() == Some(session_id))
    }

    pub fn add_tab(
        &mut self,
        target_id: String,
        url: String,
        title: String,
        opener_target_id: Option<String>,
        activate: bool,
    ) -> usize {
        if let Some(idx) = self.find_by_target(&target_id) {
            if activate {
                self.activate(idx);
            }
            return idx;
        }
        let seq = self.next_mru();
        self.tabs.push(Tab {
            target_id,
            session_id: None,
            opener_target_id,
            title,
            url,
            loading: true,
            mru_seq: seq,
            thumbnail: None,
            dark_mode: None,
        });
        let idx = self.tabs.len() - 1;
        if activate || self.tabs.len() == 1 {
            self.active_idx = idx;
        }
        idx
    }

    pub fn set_session(&mut self, target_id: &str, session_id: String) {
        if let Some(idx) = self.find_by_target(target_id) {
            self.tabs[idx].session_id = Some(session_id);
        }
    }

    pub fn activate(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.active_idx = idx;
            let seq = self.next_mru();
            self.tabs[idx].mru_seq = seq;
        }
    }

    #[allow(dead_code)]
    pub fn activate_next(&mut self) {
        if self.tabs.len() > 1 {
            let next = (self.active_idx + 1) % self.tabs.len();
            self.activate(next);
        }
    }

    #[allow(dead_code)]
    pub fn activate_prev(&mut self) {
        if self.tabs.len() > 1 {
            let prev = if self.active_idx == 0 {
                self.tabs.len() - 1
            } else {
                self.active_idx - 1
            };
            self.activate(prev);
        }
    }

    pub fn activate_last_used(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        if let Some((idx, _)) = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.active_idx)
            .max_by_key(|(_, t)| t.mru_seq)
        {
            self.activate(idx);
        }
    }

    /// Removes the tab at `idx` and returns the removed `Tab`.
    /// Focuses the tab's opener if still open, otherwise the most recently used tab.
    pub fn remove_tab(&mut self, idx: usize) -> Option<Tab> {
        if idx >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_idx = 0;
            return Some(removed);
        }
        if idx == self.active_idx {
            if let Some(ref opener) = removed.opener_target_id {
                if let Some(oi) = self.find_by_target(opener) {
                    self.activate(oi);
                    return Some(removed);
                }
            }
            if let Some((mru_idx, _)) = self.tabs.iter().enumerate().max_by_key(|(_, t)| t.mru_seq)
            {
                self.activate(mru_idx);
            }
        } else if idx < self.active_idx {
            self.active_idx -= 1;
        }
        Some(removed)
    }

    pub fn mru_order(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.tabs.len()).collect();
        indices.sort_by(|&a, &b| self.tabs[b].mru_seq.cmp(&self.tabs[a].mru_seq));
        indices
    }

    pub fn update_active_thumbnail(&mut self, rgb: &[u8], w: u32, h: u32) {
        if let Some(tab) = self.active_mut() {
            tab.thumbnail = Some(downscale_rgb(rgb, w, h, 360, 240));
        }
    }

    fn next_mru(&mut self) -> u64 {
        self.mru_counter += 1;
        self.mru_counter
    }
}

pub fn downscale_rgb(rgb: &[u8], w: u32, h: u32, max_w: u32, max_h: u32) -> CachedThumb {
    if w == 0 || h == 0 {
        return CachedThumb {
            width: 0,
            height: 0,
            rgb: Vec::new(),
        };
    }
    let scale = (max_w as f64 / w as f64)
        .min(max_h as f64 / h as f64)
        .min(1.0);
    let dw = ((w as f64 * scale).round() as u32).max(1);
    let dh = ((h as f64 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (dw * dh * 3) as usize];
    for dy in 0..dh {
        let sy = (dy * h / dh).min(h - 1);
        for dx in 0..dw {
            let sx = (dx * w / dw).min(w - 1);
            let si = ((sy * w + sx) * 3) as usize;
            let di = ((dy * dw + dx) * 3) as usize;
            if si + 3 <= rgb.len() {
                out[di..di + 3].copy_from_slice(&rgb[si..si + 3]);
            }
        }
    }
    CachedThumb {
        width: dw,
        height: dh,
        rgb: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opener_aware_close_and_mru_order() {
        let mut tm = TabManager::new();
        tm.add_tab("t1".into(), "https://a.test".into(), "A".into(), None, true);
        tm.add_tab("t2".into(), "https://b.test".into(), "B".into(), None, true);
        tm.add_tab(
            "t3".into(),
            "https://popup.test".into(),
            "Popup".into(),
            Some("t1".into()),
            true,
        );
        assert_eq!(tm.active().unwrap().target_id, "t3");

        // Closing t3 should return focus to its opener t1 (even though t2 was more recent than t1).
        tm.remove_tab(tm.active_idx);
        assert_eq!(tm.active().unwrap().target_id, "t1");

        // Ctrl-^ switches to t2.
        tm.activate_last_used();
        assert_eq!(tm.active().unwrap().target_id, "t2");
    }
}
