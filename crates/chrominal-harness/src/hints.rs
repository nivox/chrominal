use serde::{Deserialize, Serialize};

use crate::render::render_page_layer_rgba;
use crate::vterm::{Color, VirtualTerm};

/// Exact hint pill background RGB used by `chrominal` (`src/hints/mod.rs`).
pub const HINT_PILL_BG: Color = Color::Rgb(245, 205, 50);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl PxRect {
    pub fn right(&self) -> u32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> u32 {
        self.y.saturating_add(self.h)
    }

    pub fn center_x(&self) -> f64 {
        self.x as f64 + self.w as f64 / 2.0
    }

    pub fn center_y(&self) -> f64 {
        self.y as f64 + self.h as f64 / 2.0
    }

    pub fn overlaps(&self, other: &PxRect) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn edge_distance(&self, other: &PxRect) -> f64 {
        let dx = if self.right() < other.x {
            (other.x - self.right()) as f64
        } else if other.right() < self.x {
            (self.x - other.right()) as f64
        } else {
            0.0
        };
        let dy = if self.bottom() < other.y {
            (other.y - self.bottom()) as f64
        } else if other.bottom() < self.y {
            (self.y - other.bottom()) as f64
        } else {
            0.0
        };
        (dx * dx + dy * dy).sqrt()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintPill {
    pub label: String,
    pub col: u16,
    pub row: u16,
    pub width_cells: u16,
    pub px_rect: PxRect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorTargetSpec {
    pub id: String,
    pub rgb: [u8; 3],
    #[serde(default)]
    pub tolerance: Option<u8>,
    #[serde(default)]
    pub min_pixels: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedTarget {
    pub id: String,
    pub rgb: [u8; 3],
    pub px_rect: PxRect,
    pub pixel_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintTargetMatch {
    pub target_id: String,
    pub target_rect: PxRect,
    pub hint_label: String,
    pub hint_rect: PxRect,
    pub dx_px: i32,
    pub dy_px: i32,
    pub center_dx_px: i32,
    pub center_dy_px: i32,
    pub edge_distance_px: f64,
    pub overlaps: bool,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintAssertionConfig {
    #[serde(default)]
    pub max_dx_px: Option<i32>,
    #[serde(default)]
    pub max_dy_px: Option<i32>,
    #[serde(default)]
    pub max_edge_distance_px: Option<f64>,
    #[serde(default = "default_true")]
    pub require_all_targets: bool,
    #[serde(default = "default_true")]
    pub forbid_pill_overlap: bool,
}

fn default_true() -> bool {
    true
}

impl Default for HintAssertionConfig {
    fn default() -> Self {
        Self {
            max_dx_px: None,
            max_dy_px: None,
            max_edge_distance_px: None,
            require_all_targets: true,
            forbid_pill_overlap: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintAlignmentReport {
    pub pills: Vec<HintPill>,
    pub targets: Vec<DetectedTarget>,
    pub matches: Vec<HintTargetMatch>,
    pub unmatched_targets: Vec<String>,
    pub overlapping_pills: Vec<(String, String)>,
    pub passed: bool,
    pub failures: Vec<String>,
}

/// Kitty graphics z-index used by `chrominal` hint badges (`src/hints/sprite.rs`).
pub const HINT_OVERLAY_Z: i32 = -2;

pub fn extract_hint_pills(term: &VirtualTerm) -> Vec<HintPill> {
    let mut gfx_pills: Vec<HintPill> = term
        .placements
        .iter()
        .filter(|p| p.z == HINT_OVERLAY_Z)
        .filter_map(|p| {
            let img = term.images.get(&p.image_id)?;
            let x = (p.col as u32) * (term.cell_w as u32) + p.offset_x;
            let y = (p.row as u32) * (term.cell_h as u32) + p.offset_y;
            let w = if p.cols > 0 {
                (p.cols as u32) * (term.cell_w as u32)
            } else {
                img.width
            };
            let h = if p.rows > 0 {
                (p.rows as u32) * (term.cell_h as u32)
            } else {
                img.height
            };
            Some(HintPill {
                label: format!("#{}", p.placement_id),
                col: p.col,
                row: p.row,
                width_cells: (w.div_ceil(term.cell_w.max(1) as u32)) as u16,
                px_rect: PxRect { x, y, w, h },
            })
        })
        .collect();
    if !gfx_pills.is_empty() {
        gfx_pills.sort_by_key(|p| (p.px_rect.y, p.px_rect.x));
        return gfx_pills;
    }

    let mut pills = Vec::new();
    for r in 0..term.rows {
        let row_start = (r as usize) * (term.cols as usize);
        let mut c = 0u16;
        while c < term.cols {
            let cell = term.cells[row_start + c as usize];
            if cell.bg != HINT_PILL_BG {
                c += 1;
                continue;
            }
            let start_c = c;
            let mut label = String::new();
            while c < term.cols && term.cells[row_start + c as usize].bg == HINT_PILL_BG {
                label.push(term.cells[row_start + c as usize].ch);
                c += 1;
            }
            let trimmed = label.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let width_cells = c - start_c;
            pills.push(HintPill {
                label: trimmed,
                col: start_c,
                row: r,
                width_cells,
                px_rect: PxRect {
                    x: (start_c as u32) * (term.cell_w as u32),
                    y: (r as u32) * (term.cell_h as u32),
                    w: (width_cells as u32) * (term.cell_w as u32),
                    h: term.cell_h as u32,
                },
            });
        }
    }
    pills
}

pub fn detect_color_targets(term: &VirtualTerm, specs: &[ColorTargetSpec]) -> Vec<DetectedTarget> {
    if specs.is_empty() {
        return Vec::new();
    }
    let (w, h, rgba) = render_page_layer_rgba(term);
    let mut out = Vec::new();

    for spec in specs {
        let tol = spec.tolerance.unwrap_or(10) as i16;
        let min_px = spec.min_pixels.unwrap_or(16);
        let [tr, tg, tb] = [spec.rgb[0] as i16, spec.rgb[1] as i16, spec.rgb[2] as i16];

        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut count = 0usize;

        for y in 0..h {
            let row_off = (y * w * 4) as usize;
            for x in 0..w {
                let idx = row_off + (x as usize) * 4;
                let dr = (rgba[idx] as i16 - tr).abs();
                let dg = (rgba[idx + 1] as i16 - tg).abs();
                let db = (rgba[idx + 2] as i16 - tb).abs();
                if dr <= tol && dg <= tol && db <= tol {
                    count += 1;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }

        if count >= min_px {
            out.push(DetectedTarget {
                id: spec.id.clone(),
                rgb: spec.rgb,
                px_rect: PxRect {
                    x: min_x,
                    y: min_y,
                    w: max_x - min_x + 1,
                    h: max_y - min_y + 1,
                },
                pixel_count: count,
            });
        }
    }

    out
}

pub fn analyze_hint_alignment(
    term: &VirtualTerm,
    specs: &[ColorTargetSpec],
    cfg: &HintAssertionConfig,
) -> HintAlignmentReport {
    let pills = extract_hint_pills(term);
    let targets = detect_color_targets(term, specs);

    let mut overlapping_pills = Vec::new();
    for i in 0..pills.len() {
        for j in (i + 1)..pills.len() {
            if pills[i].px_rect.overlaps(&pills[j].px_rect) {
                overlapping_pills.push((pills[i].label.clone(), pills[j].label.clone()));
            }
        }
    }

    let mut used_pills = vec![false; pills.len()];
    let mut matches = Vec::new();
    let mut unmatched_targets = Vec::new();
    let mut failures = Vec::new();

    for target in &targets {
        let best = pills
            .iter()
            .enumerate()
            .filter(|(idx, _)| !used_pills[*idx])
            .min_by(|(_, a), (_, b)| {
                let da = a.px_rect.edge_distance(&target.px_rect);
                let db = b.px_rect.edge_distance(&target.px_rect);
                da.total_cmp(&db).then_with(|| {
                    let ta = ((a.px_rect.x as i32 - target.px_rect.x as i32).abs()
                        + (a.px_rect.y as i32 - target.px_rect.y as i32).abs())
                        as u32;
                    let tb = ((b.px_rect.x as i32 - target.px_rect.x as i32).abs()
                        + (b.px_rect.y as i32 - target.px_rect.y as i32).abs())
                        as u32;
                    ta.cmp(&tb)
                })
            });

        if let Some((pill_idx, pill)) = best {
            used_pills[pill_idx] = true;
            let dx_px = pill.px_rect.x as i32 - target.px_rect.x as i32;
            let dy_px = pill.px_rect.y as i32 - target.px_rect.y as i32;
            let center_dx_px = (pill.px_rect.center_x() - target.px_rect.center_x()).round() as i32;
            let center_dy_px = (pill.px_rect.center_y() - target.px_rect.center_y()).round() as i32;
            let edge_distance_px = pill.px_rect.edge_distance(&target.px_rect);
            let overlaps = pill.px_rect.overlaps(&target.px_rect);

            let mut ok = true;
            if let Some(max_dx) = cfg.max_dx_px {
                if dx_px.abs() > max_dx {
                    ok = false;
                    failures.push(format!(
                        "target '{}' pill '{}' |dx_px|={} > max_dx_px={}",
                        target.id,
                        pill.label,
                        dx_px.abs(),
                        max_dx
                    ));
                }
            }
            if let Some(max_dy) = cfg.max_dy_px {
                if dy_px.abs() > max_dy {
                    ok = false;
                    failures.push(format!(
                        "target '{}' pill '{}' |dy_px|={} > max_dy_px={}",
                        target.id,
                        pill.label,
                        dy_px.abs(),
                        max_dy
                    ));
                }
            }
            if let Some(max_dist) = cfg.max_edge_distance_px {
                if edge_distance_px > max_dist {
                    ok = false;
                    failures.push(format!(
                        "target '{}' pill '{}' edge_distance_px={:.1} > max_edge_distance_px={:.1}",
                        target.id, pill.label, edge_distance_px, max_dist
                    ));
                }
            }

            matches.push(HintTargetMatch {
                target_id: target.id.clone(),
                target_rect: target.px_rect,
                hint_label: pill.label.clone(),
                hint_rect: pill.px_rect,
                dx_px,
                dy_px,
                center_dx_px,
                center_dy_px,
                edge_distance_px,
                overlaps,
                ok,
            });
        } else {
            unmatched_targets.push(target.id.clone());
            failures.push(format!("target '{}' has no matching hint pill", target.id));
        }
    }

    if cfg.require_all_targets {
        for spec in specs {
            if !targets.iter().any(|t| t.id == spec.id) {
                failures.push(format!("color target '{}' not detected on page", spec.id));
            }
        }
    }

    if cfg.forbid_pill_overlap && !overlapping_pills.is_empty() {
        for (a, b) in &overlapping_pills {
            failures.push(format!("hint pills '{a}' and '{b}' overlap"));
        }
    }

    let passed = failures.is_empty();
    HintAlignmentReport {
        pills,
        targets,
        matches,
        unmatched_targets,
        overlapping_pills,
        passed,
        failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vterm::{Placement, RgbaImage, TermConfig};

    fn make_term_with_page_box(x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) -> VirtualTerm {
        let mut vt = VirtualTerm::new(20, 10, 10, 20, TermConfig::default());
        let img_w = 200u32;
        let img_h = 200u32;
        let mut rgba = vec![0u8; (img_w * img_h * 4) as usize];
        for py in y..(y + h).min(img_h) {
            for px in x..(x + w).min(img_w) {
                let idx = ((py * img_w + px) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        vt.images.insert(
            1,
            RgbaImage {
                width: img_w,
                height: img_h,
                rgba,
            },
        );
        vt.placements.push(Placement {
            image_id: 1,
            placement_id: 1,
            col: 0,
            row: 0,
            src_x: 0,
            src_y: 0,
            src_w: img_w,
            src_h: img_h,
            offset_x: 0,
            offset_y: 0,
            cols: 0,
            rows: 0,
            z: -2_000_000_000,
            seq: 1,
        });
        vt
    }

    #[test]
    fn extracts_hint_pills_and_matches_aligned_target() {
        let mut vt = make_term_with_page_box(20, 40, 40, 20, [225, 29, 72]);
        vt.feed(b"\x1b[3;3H\x1b[48;2;245;205;50mS\x1b[0m");

        let specs = vec![ColorTargetSpec {
            id: "btn1".to_string(),
            rgb: [225, 29, 72],
            tolerance: Some(5),
            min_pixels: Some(16),
        }];
        let cfg = HintAssertionConfig {
            max_dx_px: Some(5),
            max_dy_px: Some(5),
            max_edge_distance_px: Some(0.0),
            require_all_targets: true,
            forbid_pill_overlap: true,
        };
        let report = analyze_hint_alignment(&vt, &specs, &cfg);
        assert!(report.passed, "expected pass, got {:?}", report.failures);
        assert_eq!(report.matches.len(), 1);
        assert_eq!(report.matches[0].hint_label, "S");
        assert_eq!(report.matches[0].dx_px, 0);
        assert_eq!(report.matches[0].dy_px, 0);
    }

    #[test]
    fn fails_when_hint_is_shifted_or_target_missing() {
        let mut vt = make_term_with_page_box(20, 40, 40, 20, [225, 29, 72]);
        vt.feed(b"\x1b[6;8H\x1b[48;2;245;205;50mA\x1b[0m");

        let specs = vec![
            ColorTargetSpec {
                id: "btn1".to_string(),
                rgb: [225, 29, 72],
                tolerance: Some(5),
                min_pixels: Some(16),
            },
            ColorTargetSpec {
                id: "missing".to_string(),
                rgb: [16, 185, 129],
                tolerance: Some(5),
                min_pixels: Some(16),
            },
        ];
        let cfg = HintAssertionConfig {
            max_dx_px: Some(10),
            max_dy_px: Some(10),
            ..Default::default()
        };
        let report = analyze_hint_alignment(&vt, &specs, &cfg);
        assert!(!report.passed);
        assert!(report.failures.len() >= 2);
    }
}
