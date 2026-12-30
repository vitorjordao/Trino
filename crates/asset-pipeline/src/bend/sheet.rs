//! The picture of a deformation test: the worst pose of each joint from two
//! sides, what broke in red. Drawn in software, so a machine with no GPU
//! draws the same one.

use std::path::Path;

use trino_core::Vec3;

/// The poses to draw, all of one mesh.
#[derive(Clone, Debug)]
pub struct Sheet {
    pub tris: Vec<[usize; 3]>,
    pub tiles: Vec<Tile>,
}

/// One pose.
#[derive(Clone, Debug)]
pub struct Tile {
    pub title: String,
    pub value: String,
    pub ok: bool,
    pub fix: String,
    pub positions: Vec<Vec3>,
    /// Per triangle: drawn in red.
    pub bad: Vec<bool>,
    /// The vertices the picture frames (all of them when empty).
    pub focus: Vec<usize>,
    /// The first view looks along it: the axis the joint turned about.
    pub side: Vec3,
}

const TILE_W: usize = 440;
const TILE_H: usize = 256;
const HEADER_H: usize = 30;
const FOOTER_H: usize = 20;
const VIEW_H: usize = TILE_H - HEADER_H - FOOTER_H;
const VIEW_W: usize = (TILE_W - 6) / 2;
const PAD: usize = 10;

const BG_SHEET: [u8; 4] = [18, 20, 26, 255];
const BG_TILE: [u8; 4] = [28, 31, 40, 255];
const BG_VIEW: [u8; 4] = [22, 25, 34, 255];
const COL_BORDER: [u8; 4] = [56, 62, 78, 255];
const COL_TEXT: [u8; 4] = [232, 236, 244, 255];
const COL_DIM: [u8; 4] = [165, 174, 192, 255];
const COL_PASS: [u8; 4] = [68, 202, 114, 255];
const COL_FAIL: [u8; 4] = [238, 68, 68, 255];

struct Canvas {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize, bg: [u8; 4]) -> Self {
        let mut rgba = vec![0u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&bg);
        }
        Self { w, h, rgba }
    }

    #[inline]
    fn set(&mut self, x: usize, y: usize, col: [u8; 4]) {
        if x < self.w && y < self.h {
            let i = (y * self.w + x) * 4;
            self.rgba[i..i + 4].copy_from_slice(&col);
        }
    }

    fn fill_rect(&mut self, x0: usize, y0: usize, w: usize, h: usize, col: [u8; 4]) {
        let x1 = (x0 + w).min(self.w);
        let y1 = (y0 + h).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                self.set(x, y, col);
            }
        }
    }

    fn stroke_rect(&mut self, x0: usize, y0: usize, w: usize, h: usize, col: [u8; 4]) {
        if w == 0 || h == 0 {
            return;
        }
        for x in x0..(x0 + w).min(self.w) {
            self.set(x, y0, col);
            self.set(x, y0 + h - 1, col);
        }
        for y in y0..(y0 + h).min(self.h) {
            self.set(x0, y, col);
            self.set(x0 + w - 1, y, col);
        }
    }

    fn draw_text(&mut self, mut x: usize, y: usize, scale: usize, col: [u8; 4], text: &str) {
        let step = 6 * scale;
        for ch in text.chars() {
            let g = glyph(ch);
            for (row, &bits) in g.iter().enumerate() {
                for col_i in 0..5 {
                    if (bits >> (4 - col_i)) & 1 != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                self.set(x + col_i * scale + sx, y + row * scale + sy, col);
                            }
                        }
                    }
                }
            }
            x += step;
            if x + step >= self.w {
                break;
            }
        }
    }
}

/// The sheet as RGBA8: width, height, pixels.
pub fn render_sheet_rgba(title: &str, sheet: &Sheet) -> (u32, u32, Vec<u8>) {
    let entries = &sheet.tiles;
    let title_h = 34;
    if entries.is_empty() {
        let w = TILE_W + PAD * 2;
        let h = title_h + 64;
        let mut c = Canvas::new(w, h, BG_SHEET);
        c.draw_text(PAD, 10, 2, COL_TEXT, title);
        c.draw_text(PAD, title_h + 18, 1, COL_DIM, "no joints to display");
        return (w as u32, h as u32, c.rgba);
    }

    let cols = if entries.len() == 1 {
        1
    } else if entries.len() <= 4 {
        2
    } else {
        3
    };
    let rows = entries.len().div_ceil(cols);
    let sheet_w = PAD + cols * (TILE_W + PAD);
    let sheet_h = title_h + PAD + rows * (TILE_H + PAD);
    let mut canvas = Canvas::new(sheet_w, sheet_h, BG_SHEET);

    canvas.draw_text(PAD, 10, 2, COL_TEXT, title);
    // Legend on the right of the header.
    let legend = "RED = bad tris  |  LEFT: bend side  RIGHT: 3/4 view";
    let lx = sheet_w.saturating_sub(legend.len() * 6 + PAD);
    if lx > PAD + title.len() * 12 + 12 {
        canvas.draw_text(lx, 14, 1, COL_DIM, legend);
    }

    for (idx, entry) in entries.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let tx = PAD + col * (TILE_W + PAD);
        let ty = title_h + PAD + row * (TILE_H + PAD);
        draw_tile(&mut canvas, tx, ty, &sheet.tris, entry);
    }

    (sheet_w as u32, sheet_h as u32, canvas.rgba)
}

/// Draw the sheet to a PNG at `path`.
pub fn write_sheet_png(path: &Path, title: &str, sheet: &Sheet) -> Result<(u32, u32), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let (w, h, rgba) = render_sheet_rgba(title, sheet);
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writer
        .write_image_data(&rgba)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((w, h))
}

fn draw_tile(canvas: &mut Canvas, tx: usize, ty: usize, tris: &[[usize; 3]], e: &Tile) {
    canvas.fill_rect(tx, ty, TILE_W, TILE_H, BG_TILE);
    canvas.stroke_rect(tx, ty, TILE_W, TILE_H, COL_BORDER);

    let (mark, mark_col) = match e.ok {
        true => ("PASS", COL_PASS),
        false => ("FAIL", COL_FAIL),
    };
    canvas.fill_rect(tx + 1, ty + 1, TILE_W - 2, 3, mark_col);
    let text = (TILE_W - 56) / 6;
    canvas.draw_text(tx + 8, ty + 8, 1, COL_TEXT, &cut(&e.title, text));
    canvas.draw_text(tx + 8, ty + 19, 1, COL_DIM, &cut(&e.value, text));
    canvas.draw_text(tx + TILE_W - 36, ty + 10, 1, mark_col, mark);

    // Frame camera around focus vertices (falling back to all vertices).
    let (center, radius) = focus_bounds(&e.positions, &e.focus);

    let axis = safe_norm(e.side, Vec3::new(1.0, 0.0, 0.0));
    let level = Vec3::new(0.0, 1.0, 0.0).cross(axis);
    let perp = safe_norm(level, Vec3::new(0.0, 0.0, 1.0));
    let up_hint = if axis.y.abs() < 0.9 {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        perp
    };

    // View 1: looking along the bend axis (side silhouette of the bend).
    let vx0 = tx + 2;
    let vy0 = ty + HEADER_H;
    render_view(
        canvas, vx0, vy0, VIEW_W, VIEW_H, tris, e, center, radius, axis, up_hint, "SIDE",
    );

    // View 2: 3/4 view orthogonal to the bend axis.
    let vx1 = tx + 4 + VIEW_W;
    let dir2 = safe_norm(
        perp * 0.85 + axis * 0.35 + up_hint * 0.25,
        Vec3::new(0.0, 0.0, 1.0),
    );
    render_view(
        canvas, vx1, vy0, VIEW_W, VIEW_H, tris, e, center, radius, dir2, up_hint, "3/4",
    );

    if !e.fix.is_empty() {
        let fix = cut(&format!("fix: {}", e.fix), (TILE_W - 16) / 6);
        canvas.draw_text(tx + 8, ty + HEADER_H + VIEW_H + 6, 1, COL_DIM, &fix);
    }
}

/// `text` in `most` letters.
fn cut(text: &str, most: usize) -> String {
    match text.chars().count() > most {
        true => text.chars().take(most - 2).chain("..".chars()).collect(),
        false => text.to_string(),
    }
}

fn focus_bounds(positions: &[Vec3], focus: &[usize]) -> (Vec3, f32) {
    let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    if !focus.is_empty() {
        for &vi in focus {
            if let Some(&p) = positions.get(vi) {
                lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
        }
    } else {
        for &p in positions {
            lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
    }
    if lo.x > hi.x {
        return (Vec3::ZERO, 1.0);
    }
    let c = (lo + hi) * 0.5;
    let d = hi - c;
    let r = d.dot(d).sqrt().max(0.05);
    (c, r)
}

fn safe_norm(v: Vec3, fallback: Vec3) -> Vec3 {
    let l = v.dot(v).sqrt();
    if l > 1e-6 { v * (1.0 / l) } else { fallback }
}

#[allow(clippy::too_many_arguments)]
fn render_view(
    canvas: &mut Canvas,
    ox: usize,
    oy: usize,
    w: usize,
    h: usize,
    tris: &[[usize; 3]],
    e: &Tile,
    center: Vec3,
    radius: f32,
    view_dir: Vec3,
    up_hint: Vec3,
    tag: &str,
) {
    canvas.fill_rect(ox, oy, w, h, BG_VIEW);
    canvas.stroke_rect(ox, oy, w, h, COL_BORDER);

    let fwd = safe_norm(view_dir, Vec3::new(0.0, 0.0, 1.0));
    let mut right = up_hint.cross(fwd);
    if right.dot(right) < 1e-6 {
        right = Vec3::new(1.0, 0.0, 0.0).cross(fwd);
        if right.dot(right) < 1e-6 {
            right = Vec3::new(0.0, 1.0, 0.0).cross(fwd);
        }
    }
    right = safe_norm(right, Vec3::new(1.0, 0.0, 0.0));
    let up = safe_norm(fwd.cross(right), Vec3::new(0.0, 1.0, 0.0));

    // Orthographic projection scaled to fit the focus sphere with margin.
    let half = radius * 1.25;
    let scale = (w.min(h) as f32 * 0.48) / half;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    let light1 = safe_norm(fwd * 0.7 + right * 0.45 + up * 0.55, fwd);
    let light2 = safe_norm(-right * 0.6 + up * 0.3 + fwd * 0.3, fwd);

    let mut zbuf = vec![f32::NEG_INFINITY; w * h];

    let project = |p: Vec3| -> (f32, f32, f32) {
        let d = p - center;
        let sx = cx + d.dot(right) * scale;
        let sy = cy - d.dot(up) * scale;
        let sz = d.dot(fwd);
        (sx, sy, sz)
    };

    for (ti, &[ia, ib, ic]) in tris.iter().enumerate() {
        let (pa, pb, pc) = (e.positions[ia], e.positions[ib], e.positions[ic]);
        let n = (pb - pa).cross(pc - pa);
        let n_len = n.dot(n).sqrt();
        let n = if n_len > 1e-10 {
            n * (1.0 / n_len)
        } else {
            fwd
        };
        let bad = e.bad.get(ti).copied().unwrap_or(false);
        let ndl = n.dot(light1).abs() * 0.68 + n.dot(light2).abs() * 0.22 + 0.22;
        let ndl = ndl.clamp(0.18, 1.0);
        let base = if bad {
            [240.0, 42.0, 42.0]
        } else {
            [178.0, 192.0, 212.0]
        };
        let col = [
            (base[0] * ndl).min(255.0) as u8,
            (base[1] * ndl).min(255.0) as u8,
            (base[2] * ndl).min(255.0) as u8,
            255,
        ];

        let (ax, ay, az) = project(pa);
        let (bx, by, bz) = project(pb);
        let (cxp, cyp, cz) = project(pc);

        let min_x = ax.min(bx).min(cxp).floor().max(0.0) as usize;
        let max_x = ax.max(bx).max(cxp).ceil().min((w - 1) as f32) as usize;
        let min_y = ay.min(by).min(cyp).floor().max(0.0) as usize;
        let max_y = ay.max(by).max(cyp).ceil().min((h - 1) as f32) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let area = edge_fn(ax, ay, bx, by, cxp, cyp);
        if area.abs() < 1e-4 {
            // Draw degenerate bad triangles as a red line so collapsed folds are visible.
            if bad {
                draw_line(
                    canvas,
                    &mut zbuf,
                    ox,
                    oy,
                    w,
                    h,
                    (ax, ay, az),
                    (bx, by, bz),
                    col,
                );
                draw_line(
                    canvas,
                    &mut zbuf,
                    ox,
                    oy,
                    w,
                    h,
                    (bx, by, bz),
                    (cxp, cyp, cz),
                    col,
                );
                draw_line(
                    canvas,
                    &mut zbuf,
                    ox,
                    oy,
                    w,
                    h,
                    (cxp, cyp, cz),
                    (ax, ay, az),
                    col,
                );
            }
            continue;
        }
        let inv_area = 1.0 / area;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let w0 = edge_fn(bx, by, cxp, cyp, fx, fy) * inv_area;
                let w1 = edge_fn(cxp, cyp, ax, ay, fx, fy) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                    let z = w0 * az + w1 * bz + w2 * cz + if bad { 1e-3 } else { 0.0 };
                    let zi = py * w + px;
                    if z > zbuf[zi] {
                        zbuf[zi] = z;
                        // Subtle edge darkening so mesh topology reads clearly.
                        let edge = w0.min(w1).min(w2) < 0.04;
                        let out_col = if edge && !bad {
                            [
                                (col[0] as u16 * 3 / 4) as u8,
                                (col[1] as u16 * 3 / 4) as u8,
                                (col[2] as u16 * 3 / 4) as u8,
                                255,
                            ]
                        } else {
                            col
                        };
                        canvas.set(ox + px, oy + py, out_col);
                    }
                }
            }
        }
    }

    canvas.draw_text(ox + 5, oy + 5, 1, COL_DIM, tag);
}

#[inline]
fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    canvas: &mut Canvas,
    zbuf: &mut [f32],
    ox: usize,
    oy: usize,
    w: usize,
    h: usize,
    a: (f32, f32, f32),
    b: (f32, f32, f32),
    col: [u8; 4],
) {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0) as usize;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = (a.0 + (b.0 - a.0) * t).round() as isize;
        let y = (a.1 + (b.1 - a.1) * t).round() as isize;
        let z = a.2 + (b.2 - a.2) * t + 2e-3;
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let zi = y as usize * w + x as usize;
            if z > zbuf[zi] {
                zbuf[zi] = z;
                canvas.set(ox + x as usize, oy + y as usize, col);
            }
        }
    }
}

/// Minimal 5x7 uppercase/lowercase/digit ASCII bitmap font.
fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10011, 0b10101, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        ',' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '_' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '=' => [
            0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000,
        ],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        ';' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        '%' => [
            0b11001, 0b11001, 0b00010, 0b00100, 0b01000, 0b10011, 0b10011,
        ],
        '`' | '\'' => [
            0b00100, 0b00100, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
        '#' => [
            0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010,
        ],
        _ => [0; 7],
    }
}
