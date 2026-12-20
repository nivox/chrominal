#[derive(Debug, Clone, Copy)]
pub(super) struct ChangedRect {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) w: u32,
    pub(super) h: u32,
}

#[derive(Clone, Copy)]
pub(super) struct ExposedBand {
    pub(super) x0: u32,
    pub(super) x1: u32,
    pub(super) y0: u32,
    pub(super) y1: u32,
}

pub(super) fn copy_rects_into_prev(prev: &mut [u8], curr: &[u8], w: u32, rects: &[ChangedRect]) {
    let row_bytes = (w * 3) as usize;
    for r in rects {
        if r.x == 0 && r.w == w {
            let start = (r.y as usize) * row_bytes;
            let end = ((r.y + r.h) as usize) * row_bytes;
            prev[start..end].copy_from_slice(&curr[start..end]);
        } else {
            let x0_b = (r.x * 3) as usize;
            let len = (r.w * 3) as usize;
            for y in r.y..(r.y + r.h) {
                let off = (y as usize) * row_bytes + x0_b;
                prev[off..off + len].copy_from_slice(&curr[off..off + len]);
            }
        }
    }
}

pub(super) fn slices_within_tol(a: &[u8], b: &[u8], tol: u8) -> bool {
    if tol == 0 || a == b {
        return a == b;
    }
    let (ac, ar) = a.as_chunks::<16>();
    let (bc, br) = b.as_chunks::<16>();
    for (x, y) in ac.iter().zip(bc.iter()) {
        if chunk16_differs(x, y, tol) {
            return false;
        }
    }
    ar.iter()
        .zip(br.iter())
        .all(|(&x, &y)| x.abs_diff(y) <= tol)
}

#[inline]
pub(super) fn chunk16_differs(a: &[u8; 16], b: &[u8; 16], tol: u8) -> bool {
    let mut any = false;
    for i in 0..16 {
        any |= a[i].abs_diff(b[i]) > tol;
    }
    any
}

pub(super) fn find_changed_rects(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    exposed: Option<ExposedBand>,
    tol: u8,
) -> (usize, Vec<ChangedRect>) {
    let row_bytes = (w * 3) as usize;
    let mut changed_px = 0usize;
    let mut rects = Vec::new();
    // (y0, min_x, max_x, is_exposed)
    let mut active: Option<(u32, u32, u32, bool)> = None;

    for y in 0..h {
        let off = (y as usize) * row_bytes;
        let exp_x = exposed.and_then(|e| {
            if y >= e.y0 && y < e.y1 {
                Some((e.x0, e.x1))
            } else {
                None
            }
        });
        let in_exposed = exp_x.is_some();
        let row_span = match exp_x {
            Some((0, x1)) if x1 == w => Some((0, w)),
            Some((ex0, ex1)) => {
                match diff_row_x_span(
                    &prev[off..off + row_bytes],
                    &curr[off..off + row_bytes],
                    tol,
                ) {
                    Some((dx0, dx1)) => Some((ex0.min(dx0), ex1.max(dx1))),
                    None => Some((ex0, ex1)),
                }
            }
            None => diff_row_x_span(
                &prev[off..off + row_bytes],
                &curr[off..off + row_bytes],
                tol,
            ),
        };
        if let Some((rx0, rx1)) = row_span {
            let row_w = rx1 - rx0;
            let should_flush = match active {
                Some((_, min_x, max_x, act_exp)) => {
                    let old_w = max_x - min_x;
                    let merged_w = max_x.max(rx1) - min_x.min(rx0);
                    in_exposed != act_exp || merged_w > old_w * 2 || old_w > row_w * 2
                }
                None => false,
            };
            if should_flush {
                if let Some((y0, min_x, max_x, _)) = active.take() {
                    let rw = max_x - min_x;
                    let rh = y - y0;
                    changed_px += (rw as usize) * (rh as usize);
                    rects.push(ChangedRect {
                        x: min_x,
                        y: y0,
                        w: rw,
                        h: rh,
                    });
                }
            }
            match active {
                Some((y0, min_x, max_x, act_exp)) => {
                    active = Some((y0, min_x.min(rx0), max_x.max(rx1), act_exp));
                }
                None => {
                    active = Some((y, rx0, rx1, in_exposed));
                }
            }
        } else if let Some((y0, min_x, max_x, _)) = active.take() {
            let rw = max_x - min_x;
            let rh = y - y0;
            changed_px += (rw as usize) * (rh as usize);
            rects.push(ChangedRect {
                x: min_x,
                y: y0,
                w: rw,
                h: rh,
            });
        }
    }
    if let Some((y0, min_x, max_x, _)) = active {
        let rw = max_x - min_x;
        let rh = h - y0;
        rects.push(ChangedRect {
            x: min_x,
            y: y0,
            w: rw,
            h: rh,
        });
    }
    let _ = changed_px;
    coalesce_changed_rects(rects, 8)
}

pub(super) fn coalesce_changed_rects(
    rects: Vec<ChangedRect>,
    max_gap: u32,
) -> (usize, Vec<ChangedRect>) {
    let mut merged: Vec<ChangedRect> = Vec::with_capacity(rects.len());
    for r in rects {
        if let Some(last) = merged.last_mut() {
            let v_gap = r.y.saturating_sub(last.y + last.h);
            let nx0 = last.x.min(r.x);
            let nx1 = (last.x + last.w).max(r.x + r.w);
            let nw = nx1 - nx0;
            let max_w = last.w.max(r.w);
            if v_gap <= max_gap && nw * 2 <= max_w * 3 {
                last.x = nx0;
                last.w = nw;
                last.h = (r.y + r.h) - last.y;
                continue;
            }
        }
        merged.push(r);
    }
    let changed_px = merged.iter().map(|r| (r.w as usize) * (r.h as usize)).sum();
    (changed_px, merged)
}

fn first_diff_byte_tol(prev_row: &[u8], curr_row: &[u8], tol: u8) -> Option<usize> {
    let (ac, ar) = prev_row.as_chunks::<16>();
    let (bc, br) = curr_row.as_chunks::<16>();
    for (ci, (x, y)) in ac.iter().zip(bc.iter()).enumerate() {
        if chunk16_differs(x, y, tol) {
            let rel = x
                .iter()
                .zip(y.iter())
                .position(|(&a, &b)| a.abs_diff(b) > tol)?;
            return Some(ci * 16 + rel);
        }
    }
    let rel = ar
        .iter()
        .zip(br.iter())
        .position(|(&a, &b)| a.abs_diff(b) > tol)?;
    Some(ac.len() * 16 + rel)
}

fn last_diff_byte_tol(prev_row: &[u8], curr_row: &[u8], tol: u8, first: usize) -> usize {
    let (ac, ar) = prev_row.as_chunks::<16>();
    let (bc, br) = curr_row.as_chunks::<16>();
    if let Some(rel) = ar
        .iter()
        .zip(br.iter())
        .rposition(|(&a, &b)| a.abs_diff(b) > tol)
    {
        return ac.len() * 16 + rel;
    }
    for ci in (first / 16..ac.len()).rev() {
        if chunk16_differs(&ac[ci], &bc[ci], tol) {
            if let Some(rel) = ac[ci]
                .iter()
                .zip(bc[ci].iter())
                .rposition(|(&a, &b)| a.abs_diff(b) > tol)
            {
                return ci * 16 + rel;
            }
        }
    }
    first
}

fn diff_row_x_span(prev_row: &[u8], curr_row: &[u8], tol: u8) -> Option<(u32, u32)> {
    if prev_row == curr_row {
        return None;
    }
    if tol == 0 {
        let first = prev_row
            .iter()
            .zip(curr_row.iter())
            .position(|(a, b)| a != b)?;
        let last = prev_row
            .iter()
            .zip(curr_row.iter())
            .rposition(|(a, b)| a != b)?;
        return Some(((first / 3) as u32, (last / 3) as u32 + 1));
    }
    let first = first_diff_byte_tol(prev_row, curr_row, tol)?;
    let last = last_diff_byte_tol(prev_row, curr_row, tol, first);
    Some(((first / 3) as u32, (last / 3) as u32 + 1))
}
