#![allow(dead_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use super::vterm::{Color, Placement, RgbaImage, VirtualTerm};

const PAGE_Z_THRESHOLD: i32 = -1_073_741_824;

pub fn render_to_rgba(term: &VirtualTerm) -> (u32, u32, Vec<u8>) {
    let w = (term.cols as u32) * (term.cell_w as u32);
    let h = (term.rows as u32) * (term.cell_h as u32);
    let mut canvas = vec![0u8; (w * h * 4) as usize];
    for px in canvas.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[20, 22, 28, 255]);
    }

    // 1. Page graphics (z < -2^30)
    let mut below: Vec<&Placement> = term
        .placements
        .iter()
        .filter(|p| p.z < PAGE_Z_THRESHOLD)
        .collect();
    below.sort_by_key(|p| (p.z, p.seq));
    for p in below {
        if let Some(img) = term.images.get(&p.image_id) {
            blit_placement(&mut canvas, w, h, term.cell_w, term.cell_h, p, img);
        }
    }

    // 2. Opaque cell backgrounds
    for r in 0..term.rows {
        for c in 0..term.cols {
            let cell = term.cells[(r as usize) * (term.cols as usize) + (c as usize)];
            let bg = if cell.reverse { cell.fg } else { cell.bg };
            if let Color::Rgb(cr, cg, cb) = bg {
                fill_rect(
                    &mut canvas,
                    w,
                    h,
                    (c as u32) * (term.cell_w as u32),
                    (r as u32) * (term.cell_h as u32),
                    term.cell_w as u32,
                    term.cell_h as u32,
                    [cr, cg, cb, 255],
                );
            }
        }
    }

    // 3. Mid-layer graphics (-2^30 <= z < 0, e.g. z = -1 cursor & previews)
    let mut mid: Vec<&Placement> = term
        .placements
        .iter()
        .filter(|p| p.z >= PAGE_Z_THRESHOLD && p.z < 0)
        .collect();
    mid.sort_by_key(|p| (p.z, p.seq));
    for p in mid {
        if let Some(img) = term.images.get(&p.image_id) {
            blit_placement(&mut canvas, w, h, term.cell_w, term.cell_h, p, img);
        }
    }

    // 4. Text glyphs
    for r in 0..term.rows {
        for c in 0..term.cols {
            let cell = term.cells[(r as usize) * (term.cols as usize) + (c as usize)];
            if cell.ch == ' ' {
                continue;
            }
            let fg_col = if cell.reverse { cell.bg } else { cell.fg };
            let mut rgb = match fg_col {
                Color::Rgb(cr, cg, cb) => [cr, cg, cb],
                Color::Reset => [230, 234, 240],
            };
            if cell.dim {
                rgb = [rgb[0] / 2, rgb[1] / 2, rgb[2] / 2];
            }
            draw_char(
                &mut canvas,
                w,
                h,
                (c as u32) * (term.cell_w as u32),
                (r as u32) * (term.cell_h as u32),
                term.cell_w as u32,
                term.cell_h as u32,
                cell.ch,
                [rgb[0], rgb[1], rgb[2], 255],
            );
        }
    }

    (w, h, canvas)
}

pub fn save_png(term: &VirtualTerm, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let (w, h, rgba) = render_to_rgba(term);
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    Ok(())
}

fn blit_placement(
    canvas: &mut [u8],
    cw: u32,
    ch: u32,
    cell_w: u16,
    cell_h: u16,
    p: &Placement,
    img: &RgbaImage,
) {
    if img.width == 0 || img.height == 0 {
        return;
    }
    let sx = p.src_x.min(img.width.saturating_sub(1));
    let sy = p.src_y.min(img.height.saturating_sub(1));
    let sw = if p.src_w == 0 {
        img.width.saturating_sub(sx)
    } else {
        p.src_w.min(img.width.saturating_sub(sx))
    };
    let sh = if p.src_h == 0 {
        img.height.saturating_sub(sy)
    } else {
        p.src_h.min(img.height.saturating_sub(sy))
    };
    if sw == 0 || sh == 0 {
        return;
    }

    let dx0 = (p.col as u32) * (cell_w as u32) + p.offset_x;
    let dy0 = (p.row as u32) * (cell_h as u32) + p.offset_y;
    let dw = if p.cols > 0 {
        (p.cols as u32) * (cell_w as u32)
    } else {
        sw
    };
    let dh = if p.rows > 0 {
        (p.rows as u32) * (cell_h as u32)
    } else {
        sh
    };
    if dw == 0 || dh == 0 {
        return;
    }

    for dy in 0..dh {
        let cy = dy0 + dy;
        if cy >= ch {
            break;
        }
        let iy = sy + (dy * sh / dh).min(sh - 1);
        for dx in 0..dw {
            let cx = dx0 + dx;
            if cx >= cw {
                break;
            }
            let ix = sx + (dx * sw / dw).min(sw - 1);
            let sidx = ((iy * img.width + ix) * 4) as usize;
            if sidx + 4 > img.rgba.len() {
                continue;
            }
            let a = img.rgba[sidx + 3] as u32;
            if a == 0 {
                continue;
            }
            let didx = ((cy * cw + cx) * 4) as usize;
            if a == 255 {
                canvas[didx..didx + 4].copy_from_slice(&img.rgba[sidx..sidx + 4]);
            } else {
                let inv = 255 - a;
                canvas[didx] =
                    ((img.rgba[sidx] as u32 * a + canvas[didx] as u32 * inv) / 255) as u8;
                canvas[didx + 1] =
                    ((img.rgba[sidx + 1] as u32 * a + canvas[didx + 1] as u32 * inv) / 255) as u8;
                canvas[didx + 2] =
                    ((img.rgba[sidx + 2] as u32 * a + canvas[didx + 2] as u32 * inv) / 255) as u8;
                canvas[didx + 3] = 255;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(canvas: &mut [u8], cw: u32, ch: u32, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
    let x1 = (x + w).min(cw);
    let y1 = (y + h).min(ch);
    for py in y..y1 {
        for px in x..x1 {
            let idx = ((py * cw + px) * 4) as usize;
            canvas[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_char(
    canvas: &mut [u8],
    cw: u32,
    ch: u32,
    x: u32,
    y: u32,
    cell_w: u32,
    cell_h: u32,
    glyph: char,
    color: [u8; 4],
) {
    // Handle common box-drawing chars cleanly
    match glyph {
        '─' => {
            fill_rect(canvas, cw, ch, x, y + cell_h / 2, cell_w, 1, color);
            return;
        }
        '│' => {
            fill_rect(canvas, cw, ch, x + cell_w / 2, y, 1, cell_h, color);
            return;
        }
        '╭' | '┌' => {
            fill_rect(
                canvas,
                cw,
                ch,
                x + cell_w / 2,
                y + cell_h / 2,
                cell_w - cell_w / 2,
                1,
                color,
            );
            fill_rect(
                canvas,
                cw,
                ch,
                x + cell_w / 2,
                y + cell_h / 2,
                1,
                cell_h - cell_h / 2,
                color,
            );
            return;
        }
        '╮' | '┐' => {
            fill_rect(canvas, cw, ch, x, y + cell_h / 2, cell_w / 2 + 1, 1, color);
            fill_rect(
                canvas,
                cw,
                ch,
                x + cell_w / 2,
                y + cell_h / 2,
                1,
                cell_h - cell_h / 2,
                color,
            );
            return;
        }
        '╰' | '└' => {
            fill_rect(
                canvas,
                cw,
                ch,
                x + cell_w / 2,
                y + cell_h / 2,
                cell_w - cell_w / 2,
                1,
                color,
            );
            fill_rect(canvas, cw, ch, x + cell_w / 2, y, 1, cell_h / 2 + 1, color);
            return;
        }
        '╯' | '┘' => {
            fill_rect(canvas, cw, ch, x, y + cell_h / 2, cell_w / 2 + 1, 1, color);
            fill_rect(canvas, cw, ch, x + cell_w / 2, y, 1, cell_h / 2 + 1, color);
            return;
        }
        _ => {}
    }

    // Minimal 5x7 bitmap representation for ASCII printable chars
    let bits = ascii_5x7(glyph);
    let ox = x + 1;
    let oy = y + (cell_h.saturating_sub(7)) / 2;
    for (row, &row_bits) in bits.iter().enumerate() {
        for col in 0..5u32 {
            if (row_bits >> (4 - col)) & 1 != 0 {
                let px = ox + col;
                let py = oy + row as u32;
                if px < cw && py < ch {
                    let idx = ((py * cw + px) * 4) as usize;
                    canvas[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

fn ascii_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        _ => [0x00, 0x0E, 0x0E, 0x0E, 0x0E, 0x0E, 0x00],
    }
}
