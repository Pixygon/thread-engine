//! Preview — a model, rendered to a PNG, with no GPU and no browser.
//!
//! Includes both turntable studio contact sheets ([`render`], [`write_png`])
//! and the 4-panel agent diagnostic proof sheet ([`render_diagnostic_png`])
//! combining a 3/4 PBR studio render with Front, Right, and Top orthographic
//! CAD projections, ground baseline, metric tick marks, socket crosshairs,
//! center-of-mass plumb line, and 2D convex support polygon.

use std::io::Cursor;

use crate::critic::CritiqueReport;
use crate::model::Built;

/// Preview settings. `Default` is a 3-view turntable at 512×512 per view.
#[derive(Debug, Clone, Copy)]
pub struct PreviewOptions {
    pub width: u32,
    pub height: u32,
    /// Turntable views laid out left to right (1 = a single three-quarter view).
    pub views: u32,
    /// Camera pitch in degrees above the horizon.
    pub pitch: f32,
    /// Supersampling factor (2 = 4× samples per pixel).
    pub ss: u32,
    /// How much of the frame the model fills.
    pub fill: f32,
    /// No studio backdrop: alpha is coverage, so the tile can be composited.
    pub transparent: bool,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        PreviewOptions {
            width: 512,
            height: 512,
            views: 3,
            pitch: 18.0,
            ss: 2,
            fill: 1.0,
            transparent: false,
        }
    }
}

/// Render the model to an RGBA8 buffer `(pixels, width, height)`.
pub fn render(built: &Built, opts: PreviewOptions) -> (Vec<u8>, u32, u32) {
    let views = opts.views.clamp(1, 8);
    let vw = opts.width.max(64);
    let vh = opts.height.max(64);
    let out_w = vw * views;
    let mut out = vec![0u8; (out_w * vh * 4) as usize];
    for v in 0..views {
        let yaw = 35.0 + v as f32 * 360.0 / views as f32;
        let tile = tile(built, yaw, opts.pitch, opts);
        for y in 0..vh {
            for x in 0..vw {
                let i = ((y * vw + x) * 4) as usize;
                let o = (((y * out_w) + v * vw + x) * 4) as usize;
                out[o..o + 4].copy_from_slice(&tile[i..i + 4]);
            }
        }
    }
    (out, out_w, vh)
}

/// One view of the model from `yaw_deg` around it and `pitch_deg` above the
/// horizon, at the sheet's tile size: RGBA8, `(pixels, width, height)`.
pub fn render_tile(
    built: &Built,
    yaw_deg: f32,
    pitch_deg: f32,
    opts: PreviewOptions,
) -> (Vec<u8>, u32, u32) {
    let (vw, vh) = (opts.width.max(64), opts.height.max(64));
    (tile(built, yaw_deg, pitch_deg, opts), vw, vh)
}

/// The camera framing every view shares: the bounding sphere, and the
/// distance that fits it at the sheet's `fill`.
pub fn framing(built: &Built, opts: PreviewOptions) -> ([f32; 3], f32, f32) {
    let (bmin, bmax) = built.bounds();
    let center = [
        (bmin[0] + bmax[0]) / 2.0,
        (bmin[1] + bmax[1]) / 2.0,
        (bmin[2] + bmax[2]) / 2.0,
    ];
    let radius = {
        let d = [bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(0.05) / 2.0
    };
    let dist = radius * 3.1 / opts.fill.clamp(0.2, 6.0);
    (center, radius, dist)
}

/// The vertical field of view every view uses, degrees.
pub const FOV_DEG: f32 = 42.0;

/// One supersampled, box-downsampled tile.
fn tile(built: &Built, yaw_deg: f32, pitch_deg: f32, opts: PreviewOptions) -> Vec<u8> {
    let vw = opts.width.max(64);
    let vh = opts.height.max(64);
    let ss = opts.ss.clamp(1, 3);
    let (sw, sh) = (vw * ss, vh * ss);
    let (center, radius, dist) = framing(built, opts);
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let eye = [
        center[0] + dist * yaw.cos() * pitch.cos(),
        center[1] + dist * pitch.sin(),
        center[2] + dist * yaw.sin() * pitch.cos(),
    ];
    let big = render_view(built, eye, center, radius, sw, sh, opts.transparent);
    let mut out = vec![0u8; (vw * vh * 4) as usize];
    for y in 0..vh {
        for x in 0..vw {
            let mut acc = [0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let i = (((y * ss + sy) * sw + (x * ss + sx)) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += big[i + c] as f32;
                    }
                }
            }
            let n = (ss * ss) as f32;
            let o = ((y * vw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / n).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Render the model to a PNG file.
pub fn write_png(built: &Built, opts: PreviewOptions, path: &str) -> Result<(), String> {
    let (pixels, w, h) = render(built, opts);
    let img = image::RgbaImage::from_raw(w, h, pixels).ok_or("preview buffer size")?;
    img.save(path).map_err(|e| e.to_string())
}

/// Render a `2×2` quad-view diagnostic PNG (`2 * panel_size × 2 * panel_size`):
/// - Top-left: 3/4 studio-lit PBR render + projected sockets,
/// - Top-right: Front orthographic (`X`, `Y`) with ground baseline, metric tick marks & sockets,
/// - Bottom-left: Right-side orthographic (`Z`, `Y`) with ground baseline, CoM plumb line & sockets,
/// - Bottom-right: Top orthographic (`X`, `Z`) with footprint, 2D convex support polygon & CoM.
pub fn render_diagnostic_png(
    built: &Built,
    sockets: &[([f32; 3], &str)],
    report: &CritiqueReport,
    panel_size: u32,
) -> Vec<u8> {
    let ps = panel_size.max(64);
    let out_w = ps * 2;
    let out_h = ps * 2;
    let mut sheet = vec![0u8; (out_w * out_h * 4) as usize];

    // 1. Top-left: 3/4 studio-lit PBR render.
    let pbr_opts = PreviewOptions {
        width: ps,
        height: ps,
        views: 1,
        pitch: 20.0,
        ss: 2,
        fill: 1.05,
        transparent: false,
    };
    let mut tl = tile(built, 35.0, 20.0, pbr_opts);
    overlay_perspective_sockets(&mut tl, ps, ps, built, pbr_opts, 35.0, 20.0, sockets);
    draw_text(&mut tl, ps, ps, 6, 6, "3/4 PBR", [225, 232, 245, 255]);
    let score_col = if report.quality_score >= 80 {
        [90, 230, 145, 255]
    } else if report.quality_score >= 55 {
        [245, 195, 80, 255]
    } else {
        [245, 95, 95, 255]
    };
    draw_text(
        &mut tl,
        ps,
        ps,
        6,
        ps.saturating_sub(13),
        &format!("SCORE {}", report.quality_score),
        score_col,
    );
    blit_panel(&mut sheet, out_w, 0, 0, &tl, ps, ps);

    // Shared orthographic framing so Front, Right, and Top share metric scale!
    let (bmin, bmax) = built.bounds();
    let min_y_view = bmin[1].min(0.0);
    let max_y_view = bmax[1].max(0.05);
    let span_x = (bmax[0] - bmin[0]).max(0.1);
    let span_y = (max_y_view - min_y_view).max(0.1);
    let span_z = (bmax[2] - bmin[2]).max(0.1);
    let max_span = span_x.max(span_y).max(span_z) * 1.28;
    let half_ext = max_span * 0.5;
    let cx = 0.5 * (bmin[0] + bmax[0]);
    let cy = 0.5 * (min_y_view + max_y_view);
    let cz = 0.5 * (bmin[2] + bmax[2]);
    let tick_step = choose_tick_step(max_span);

    // 2. Top-right: Front orthographic (+X right, +Y up, looking from +Z -> -Z).
    let mut tr = render_ortho_panel(built, OrthoAxis::Front, [cx, cy, cz], half_ext, ps);
    draw_ortho_grid_and_ticks(&mut tr, ps, cx, cy, half_ext, tick_step, true);
    draw_ground_baseline(&mut tr, ps, cy, half_ext, report.grounded);
    for &(pos, label) in sockets {
        let (sx, sy) = ortho_to_screen(pos[0], pos[1], cx, cy, half_ext, ps, false);
        draw_crosshair(&mut tr, ps, ps, sx, sy, label, [80, 220, 255, 255]);
    }
    draw_text(&mut tr, ps, ps, 6, 6, "FRONT ORTHO", [210, 225, 245, 255]);
    blit_panel(&mut sheet, out_w, ps, 0, &tr, ps, ps);

    // 3. Bottom-left: Right-side orthographic (+Z right, +Y up, looking from +X -> -X).
    let mut bl = render_ortho_panel(built, OrthoAxis::Right, [cx, cy, cz], half_ext, ps);
    draw_ortho_grid_and_ticks(&mut bl, ps, cz, cy, half_ext, tick_step, true);
    draw_ground_baseline(&mut bl, ps, cy, half_ext, report.grounded);
    // CoM vertical plumb line down to base.
    let com = report.center_of_mass;
    let com_col = if report.stable {
        [80, 235, 140, 255]
    } else {
        [255, 95, 95, 255]
    };
    let (plumb_x, plumb_y0) = ortho_to_screen(com[2], com[1], cz, cy, half_ext, ps, false);
    let (_, plumb_y1) = ortho_to_screen(com[2], bmin[1].min(0.0), cz, cy, half_ext, ps, false);
    draw_dashed_line(&mut bl, ps, ps, plumb_x, plumb_y0, plumb_x, plumb_y1, com_col);
    draw_diamond(&mut bl, ps, ps, plumb_x, plumb_y0, 4, com_col);
    for &(pos, label) in sockets {
        let (sx, sy) = ortho_to_screen(pos[2], pos[1], cz, cy, half_ext, ps, false);
        draw_crosshair(&mut bl, ps, ps, sx, sy, label, [80, 220, 255, 255]);
    }
    draw_text(&mut bl, ps, ps, 6, 6, "RIGHT + COM", [210, 225, 245, 255]);
    blit_panel(&mut sheet, out_w, 0, ps, &bl, ps, ps);

    // 4. Bottom-right: Top orthographic (+X right, +Z down, looking from +Y -> -Y).
    let mut br = render_ortho_panel(built, OrthoAxis::Top, [cx, cy, cz], half_ext, ps);
    draw_ortho_grid_and_ticks(&mut br, ps, cx, cz, half_ext, tick_step, false);
    // Draw 2D convex support polygon outline.
    if report.support_polygon.len() >= 2 {
        let poly_col = if report.stable {
            [95, 240, 155, 255]
        } else {
            [255, 145, 70, 255]
        };
        let n = report.support_polygon.len();
        for i in 0..n {
            let a = report.support_polygon[i];
            let b = report.support_polygon[(i + 1) % n];
            let (x0, y0) = ortho_to_screen(a[0], a[1], cx, cz, half_ext, ps, true);
            let (x1, y1) = ortho_to_screen(b[0], b[1], cx, cz, half_ext, ps, true);
            draw_line(&mut br, ps, ps, x0, y0, x1, y1, poly_col);
        }
    }
    let (com_tx, com_ty) = ortho_to_screen(com[0], com[2], cx, cz, half_ext, ps, true);
    draw_diamond(&mut br, ps, ps, com_tx, com_ty, 4, com_col);
    for &(pos, label) in sockets {
        let (sx, sy) = ortho_to_screen(pos[0], pos[2], cx, cz, half_ext, ps, true);
        draw_crosshair(&mut br, ps, ps, sx, sy, label, [80, 220, 255, 255]);
    }
    draw_text(&mut br, ps, ps, 6, 6, "TOP + SUPPORT", [210, 225, 245, 255]);
    blit_panel(&mut sheet, out_w, ps, ps, &br, ps, ps);

    // Crisp quadrant divider hairlines.
    let div_col = [58, 68, 84, 255];
    draw_line(
        &mut sheet,
        out_w,
        out_h,
        ps as i32,
        0,
        ps as i32,
        out_h as i32 - 1,
        div_col,
    );
    draw_line(
        &mut sheet,
        out_w,
        out_h,
        0,
        ps as i32,
        out_w as i32 - 1,
        ps as i32,
        div_col,
    );

    let Some(img) = image::RgbaImage::from_raw(out_w, out_h, sheet) else {
        return Vec::new();
    };
    let mut encoded = Cursor::new(Vec::new());
    if img.write_to(&mut encoded, image::ImageFormat::Png).is_err() {
        return Vec::new();
    }
    encoded.into_inner()
}

#[derive(Clone, Copy)]
enum OrthoAxis {
    Front,
    Right,
    Top,
}

fn render_ortho_panel(
    built: &Built,
    axis: OrthoAxis,
    center: [f32; 3],
    half_ext: f32,
    size: u32,
) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let mut depth = vec![f32::INFINITY; (size * size) as usize];

    // CAD dark slate backdrop.
    for y in 0..size {
        let t = y as f32 / size as f32;
        let bg = [
            ((0.11 - 0.03 * t) * 255.0) as u8,
            ((0.13 - 0.03 * t) * 255.0) as u8,
            ((0.17 - 0.03 * t) * 255.0) as u8,
            255,
        ];
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&bg);
        }
    }

    let light_dir = match axis {
        OrthoAxis::Front => norm([0.45, 0.65, 0.62]),
        OrthoAxis::Right => norm([0.62, 0.65, 0.45]),
        OrthoAxis::Top => norm([0.35, 0.85, -0.38]),
    };

    let map_point = |p: [f32; 3]| -> [f32; 3] {
        let (u, v, d) = match axis {
            OrthoAxis::Front => (
                (p[0] - center[0]) / half_ext,
                (p[1] - center[1]) / half_ext,
                center[2] + half_ext * 4.0 - p[2],
            ),
            OrthoAxis::Right => (
                (p[2] - center[2]) / half_ext,
                (p[1] - center[1]) / half_ext,
                center[0] + half_ext * 4.0 - p[0],
            ),
            OrthoAxis::Top => (
                (p[0] - center[0]) / half_ext,
                -(p[2] - center[2]) / half_ext,
                center[1] + half_ext * 4.0 - p[1],
            ),
        };
        [
            (u * 0.5 + 0.5) * size as f32,
            (1.0 - (v * 0.5 + 0.5)) * size as f32,
            d,
        ]
    };

    for part in &built.parts {
        let m = &part.mesh;
        for tri in m.indices.chunks_exact(3) {
            let idx = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            if idx.iter().any(|&i| i >= m.positions.len()) {
                continue;
            }
            let screen = [
                map_point(m.positions[idx[0]]),
                map_point(m.positions[idx[1]]),
                map_point(m.positions[idx[2]]),
            ];
            let area = (screen[1][0] - screen[0][0]) * (screen[2][1] - screen[0][1])
                - (screen[2][0] - screen[0][0]) * (screen[1][1] - screen[0][1]);
            if area.abs() < 1e-6 {
                continue;
            }
            let backface = area > 0.0;
            if backface && !part.double_sided {
                continue;
            }
            let minx = screen
                .iter()
                .map(|s| s[0])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as u32;
            let maxx = screen
                .iter()
                .map(|s| s[0])
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(size as f32 - 1.0);
            let miny = screen
                .iter()
                .map(|s| s[1])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as u32;
            let maxy = screen
                .iter()
                .map(|s| s[1])
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(size as f32 - 1.0);
            if maxx < 0.0 || maxy < 0.0 {
                continue;
            }
            for py in miny..=(maxy as u32) {
                for px in minx..=(maxx as u32) {
                    let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = edge(screen[1], screen[2], fx, fy);
                    let w1 = edge(screen[2], screen[0], fx, fy);
                    let w2 = edge(screen[0], screen[1], fx, fy);
                    if !((w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0)
                        || (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0))
                    {
                        continue;
                    }
                    let sum = w0 + w1 + w2;
                    if sum.abs() < 1e-12 {
                        continue;
                    }
                    let (b0, b1, b2) = (w0 / sum, w1 / sum, w2 / sum);
                    let z = b0 * screen[0][2] + b1 * screen[1][2] + b2 * screen[2][2];
                    let di = (py * size + px) as usize;
                    if z >= depth[di] {
                        continue;
                    }
                    let n0 = m.normals.get(idx[0]).copied().unwrap_or([0.0, 1.0, 0.0]);
                    let n1 = m.normals.get(idx[1]).copied().unwrap_or([0.0, 1.0, 0.0]);
                    let n2 = m.normals.get(idx[2]).copied().unwrap_or([0.0, 1.0, 0.0]);
                    let mut n_geo = norm([
                        n0[0] * b0 + n1[0] * b1 + n2[0] * b2,
                        n0[1] * b0 + n1[1] * b1 + n2[1] * b2,
                        n0[2] * b0 + n1[2] * b1 + n2[2] * b2,
                    ]);
                    if backface {
                        n_geo = scale(n_geo, -1.0);
                    }
                    let uv0 = m.uvs.get(idx[0]).copied().unwrap_or([0.0; 2]);
                    let uv1 = m.uvs.get(idx[1]).copied().unwrap_or([0.0; 2]);
                    let uv2 = m.uvs.get(idx[2]).copied().unwrap_or([0.0; 2]);
                    let uv = [
                        uv0[0] * b0 + uv1[0] * b1 + uv2[0] * b2,
                        uv0[1] * b0 + uv1[1] * b1 + uv2[1] * b2,
                    ];
                    let c0 = m.colors.get(idx[0]).copied().unwrap_or([1.0; 4]);
                    let c1 = m.colors.get(idx[1]).copied().unwrap_or([1.0; 4]);
                    let c2 = m.colors.get(idx[2]).copied().unwrap_or([1.0; 4]);
                    let vcol = [
                        c0[0] * b0 + c1[0] * b1 + c2[0] * b2,
                        c0[1] * b0 + c1[1] * b1 + c2[1] * b2,
                        c0[2] * b0 + c1[2] * b1 + c2[2] * b2,
                    ];
                    let base = if let Some(bk) = &part.baked {
                        if sample_alpha(&bk.albedo, bk.size, uv) < 0.5 {
                            continue;
                        }
                        let a = sample(&bk.albedo, bk.size, uv);
                        [
                            a[0] * part.color[0] * vcol[0],
                            a[1] * part.color[1] * vcol[1],
                            a[2] * part.color[2] * vcol[2],
                        ]
                    } else {
                        [
                            part.color[0] * vcol[0],
                            part.color[1] * vcol[1],
                            part.color[2] * vcol[2],
                        ]
                    };
                    depth[di] = z;
                    let ndl = dot(n_geo, light_dir).max(0.0);
                    let hemi = 0.34 + 0.66 * ndl;
                    let oi = di * 4;
                    for c in 0..3 {
                        let v = (base[c] * hemi + base[c] * part.emissive).max(0.0);
                        let mapped = (v / (1.0 + v)).powf(1.0 / 2.2);
                        rgba[oi + c] = (mapped.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                    rgba[oi + 3] = 255;
                }
            }
        }
    }
    rgba
}

fn ortho_to_screen(
    u_world: f32,
    v_world: f32,
    cu: f32,
    cv: f32,
    half_ext: f32,
    size: u32,
    invert_v: bool,
) -> (i32, i32) {
    let un = (u_world - cu) / half_ext;
    let vn = if invert_v {
        -(v_world - cv) / half_ext
    } else {
        (v_world - cv) / half_ext
    };
    let sx = ((un * 0.5 + 0.5) * size as f32).round() as i32;
    let sy = ((1.0 - (vn * 0.5 + 0.5)) * size as f32).round() as i32;
    (sx, sy)
}

fn choose_tick_step(span: f32) -> f32 {
    for &step in &[0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0] {
        if span / step <= 8.0 {
            return step;
        }
    }
    20.0
}

fn draw_ortho_grid_and_ticks(
    buf: &mut [u8],
    size: u32,
    cu: f32,
    cv: f32,
    half_ext: f32,
    step: f32,
    has_vertical_y: bool,
) {
    let grid_col = [42, 50, 64, 150];
    let tick_col = [155, 170, 195, 255];
    let k_u0 = ((cu - half_ext) / step).ceil() as i32;
    let k_u1 = ((cu + half_ext) / step).floor() as i32;
    for k in k_u0..=k_u1 {
        let u = k as f32 * step;
        let (sx, _) = ortho_to_screen(u, cv, cu, cv, half_ext, size, false);
        if sx >= 0 && sx < size as i32 {
            // Subtle background grid line (under drawn pixels only where close to bg, or soft alpha).
            blend_vline(buf, size, sx as u32, grid_col);
            draw_line(
                buf,
                size,
                size,
                sx,
                size as i32 - 5,
                sx,
                size as i32 - 1,
                tick_col,
            );
        }
    }
    let k_v0 = ((cv - half_ext) / step).ceil() as i32;
    let k_v1 = ((cv + half_ext) / step).floor() as i32;
    for k in k_v0..=k_v1 {
        let v = k as f32 * step;
        let (_, sy) = ortho_to_screen(cu, v, cu, cv, half_ext, size, !has_vertical_y);
        if sy >= 0 && sy < size as i32 {
            blend_hline(buf, size, sy as u32, grid_col);
            draw_line(buf, size, size, 0, sy, 4, sy, tick_col);
        }
    }
    let label = if step >= 1.0 {
        format!("TICK {:.0}M", step)
    } else {
        format!("TICK {:.2}M", step)
    };
    draw_text(
        buf,
        size,
        size,
        size.saturating_sub((label.len() as u32) * 4 + 6),
        size.saturating_sub(11),
        &label,
        [150, 165, 190, 255],
    );
}

fn draw_ground_baseline(buf: &mut [u8], size: u32, cy: f32, half_ext: f32, grounded: bool) {
    let (_, gy) = ortho_to_screen(0.0, 0.0, 0.0, cy, half_ext, size, false);
    if gy >= 0 && gy < size as i32 {
        let col = if grounded {
            [75, 205, 140, 220]
        } else {
            [240, 155, 70, 220]
        };
        draw_line(buf, size, size, 0, gy, size as i32 - 1, gy, col);
        draw_text(
            buf,
            size,
            size,
            7,
            (gy - 7).max(14) as u32,
            "Y0",
            col,
        );
    }
}

fn overlay_perspective_sockets(
    buf: &mut [u8],
    w: u32,
    h: u32,
    built: &Built,
    opts: PreviewOptions,
    yaw_deg: f32,
    pitch_deg: f32,
    sockets: &[([f32; 3], &str)],
) {
    if sockets.is_empty() {
        return;
    }
    let (target, radius, dist) = framing(built, opts);
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let eye = [
        target[0] + dist * yaw.cos() * pitch.cos(),
        target[1] + dist * pitch.sin(),
        target[2] + dist * yaw.sin() * pitch.cos(),
    ];
    let fwd = norm(sub(target, eye));
    let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
    let up = cross(right, fwd);
    let aspect = w as f32 / h as f32;
    let tan_half = (FOV_DEG.to_radians() * 0.5).tan();
    let near = radius * 0.05;

    for &(p, name) in sockets {
        let rel = sub(p, eye);
        let vz = dot(rel, fwd);
        if vz <= near {
            continue;
        }
        let ndc_x = dot(rel, right) / (vz * tan_half * aspect);
        let ndc_y = dot(rel, up) / (vz * tan_half);
        let sx = ((ndc_x * 0.5 + 0.5) * w as f32).round() as i32;
        let sy = ((1.0 - (ndc_y * 0.5 + 0.5)) * h as f32).round() as i32;
        draw_crosshair(buf, w, h, sx, sy, name, [80, 220, 255, 255]);
    }
}

fn blit_panel(dst: &mut [u8], dst_w: u32, ox: u32, oy: u32, src: &[u8], pw: u32, ph: u32) {
    for y in 0..ph {
        for x in 0..pw {
            let si = ((y * pw + x) * 4) as usize;
            let di = (((oy + y) * dst_w + (ox + x)) * 4) as usize;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

fn put_px(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, col: [u8; 4]) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let i = ((y as u32 * w + x as u32) * 4) as usize;
    let a = col[3] as f32 / 255.0;
    for c in 0..3 {
        buf[i + c] = (buf[i + c] as f32 * (1.0 - a) + col[c] as f32 * a).round() as u8;
    }
    buf[i + 3] = 255;
}

fn blend_vline(buf: &mut [u8], size: u32, x: u32, col: [u8; 4]) {
    for y in 0..size {
        let i = ((y * size + x) * 4) as usize;
        // Blend lightly so grid lines read subtly behind and softly over geometry.
        for c in 0..3 {
            buf[i + c] = ((buf[i + c] as u16 * 7 + col[c] as u16) / 8) as u8;
        }
    }
}

fn blend_hline(buf: &mut [u8], size: u32, y: u32, col: [u8; 4]) {
    for x in 0..size {
        let i = ((y * size + x) * 4) as usize;
        for c in 0..3 {
            buf[i + c] = ((buf[i + c] as u16 * 7 + col[c] as u16) / 8) as u8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    buf: &mut [u8],
    w: u32,
    h: u32,
    mut x0: i32,
    mut y0: i32,
    x1: i32,
    y1: i32,
    col: [u8; 4],
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        put_px(buf, w, h, x0, y0, col);
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dashed_line(
    buf: &mut [u8],
    w: u32,
    h: u32,
    mut x0: i32,
    mut y0: i32,
    x1: i32,
    y1: i32,
    col: [u8; 4],
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut step = 0i32;
    loop {
        if (step / 3) % 2 == 0 {
            put_px(buf, w, h, x0, y0, col);
        }
        step += 1;
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

fn draw_diamond(buf: &mut [u8], w: u32, h: u32, cx: i32, cy: i32, r: i32, col: [u8; 4]) {
    draw_line(buf, w, h, cx, cy - r, cx + r, cy, col);
    draw_line(buf, w, h, cx + r, cy, cx, cy + r, col);
    draw_line(buf, w, h, cx, cy + r, cx - r, cy, col);
    draw_line(buf, w, h, cx - r, cy, cx, cy - r, col);
}

fn draw_crosshair(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    label: &str,
    col: [u8; 4],
) {
    draw_line(buf, w, h, cx - 5, cy, cx + 5, cy, col);
    draw_line(buf, w, h, cx, cy - 5, cx, cy + 5, col);
    draw_diamond(buf, w, h, cx, cy, 3, col);
    if !label.is_empty() && cx + 6 >= 0 && cy - 3 >= 0 {
        let up = label.to_ascii_uppercase();
        let short = if up.len() > 8 { &up[..8] } else { &up };
        draw_text(buf, w, h, (cx + 6) as u32, (cy - 2) as u32, short, col);
    }
}

/// Compact 3×5 pixel uppercase/digit glyph rasterizer for diagnostic HUD labels.
fn glyph_3x5(ch: char) -> [u8; 5] {
    match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b011, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b101, 0b111, 0b111, 0b111, 0b101],
        'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
        'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '_' => [0b000, 0b000, 0b000, 0b000, 0b111],
        _ => [0; 5],
    }
}

fn draw_text(buf: &mut [u8], w: u32, h: u32, mut x: u32, y: u32, text: &str, col: [u8; 4]) {
    for ch in text.chars() {
        let rows = glyph_3x5(ch.to_ascii_uppercase());
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..3u32 {
                if (bits >> (2 - rx)) & 1 != 0 {
                    put_px(buf, w, h, (x + rx) as i32, (y + ry as u32) as i32, col);
                }
            }
        }
        x += 4;
    }
}

fn render_view(
    built: &Built,
    eye: [f32; 3],
    target: [f32; 3],
    radius: f32,
    w: u32,
    h: u32,
    transparent: bool,
) -> Vec<u8> {
    let mut color = vec![0f32; (w * h * 3) as usize];
    let mut depth = vec![f32::INFINITY; (w * h) as usize];

    for y in 0..(if transparent { 0 } else { h }) {
        let t = y as f32 / h as f32;
        let g = 0.30 - 0.16 * t;
        for x in 0..w {
            let i = ((y * w + x) * 3) as usize;
            let vign = {
                let (dx, dy) = (x as f32 / w as f32 - 0.5, y as f32 / h as f32 - 0.5);
                1.0 - 0.55 * (dx * dx + dy * dy)
            };
            color[i] = g * 0.95 * vign;
            color[i + 1] = g * 1.0 * vign;
            color[i + 2] = g * 1.12 * vign;
        }
    }

    let fwd = norm(sub(target, eye));
    let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
    let up = cross(right, fwd);
    let aspect = w as f32 / h as f32;
    let fov = FOV_DEG.to_radians();
    let tan_half = (fov / 2.0).tan();
    let (near, far) = (radius * 0.05, radius * 12.0);

    let key_dir = norm([0.55, 0.75, 0.38]);
    let fill_dir = norm([-0.6, 0.25, -0.35]);
    let rim_dir = norm([-0.25, 0.35, -0.9]);

    for part in &built.parts {
        let m = &part.mesh;
        for tri in m.indices.chunks(3) {
            let idx = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let mut screen = [[0f32; 3]; 3];
            let mut invw = [0f32; 3];
            let mut ok = true;
            for k in 0..3 {
                let p = m.positions[idx[k]];
                let rel = sub(p, eye);
                let vz = dot(rel, fwd);
                if vz <= near {
                    ok = false;
                    break;
                }
                let vx = dot(rel, right);
                let vy = dot(rel, up);
                let ndc_x = vx / (vz * tan_half * aspect);
                let ndc_y = vy / (vz * tan_half);
                screen[k] = [
                    (ndc_x * 0.5 + 0.5) * w as f32,
                    (1.0 - (ndc_y * 0.5 + 0.5)) * h as f32,
                    vz,
                ];
                invw[k] = 1.0 / vz;
            }
            if !ok {
                continue;
            }
            let area = (screen[1][0] - screen[0][0]) * (screen[2][1] - screen[0][1])
                - (screen[2][0] - screen[0][0]) * (screen[1][1] - screen[0][1]);
            let backface = area >= 0.0;
            if backface && !part.double_sided {
                continue;
            }
            let minx = screen
                .iter()
                .map(|s| s[0])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as u32;
            let maxx =
                (screen.iter().map(|s| s[0]).fold(f32::MIN, f32::max).ceil()).min(w as f32 - 1.0);
            let miny = screen
                .iter()
                .map(|s| s[1])
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as u32;
            let maxy =
                (screen.iter().map(|s| s[1]).fold(f32::MIN, f32::max).ceil()).min(h as f32 - 1.0);
            if maxx < 0.0 || maxy < 0.0 {
                continue;
            }
            for py in miny..=(maxy as u32) {
                for px in minx..=(maxx as u32) {
                    let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = edge(screen[1], screen[2], fx, fy);
                    let w1 = edge(screen[2], screen[0], fx, fy);
                    let w2 = edge(screen[0], screen[1], fx, fy);
                    if !((w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0)
                        || (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0))
                    {
                        continue;
                    }
                    let sum = w0 + w1 + w2;
                    if sum.abs() < 1e-12 {
                        continue;
                    }
                    let (b0, b1, b2) = (w0 / sum, w1 / sum, w2 / sum);
                    let iw = b0 * invw[0] + b1 * invw[1] + b2 * invw[2];
                    if iw <= 0.0 {
                        continue;
                    }
                    let z = 1.0 / iw;
                    if z > far {
                        continue;
                    }
                    let di = (py * w + px) as usize;
                    if z >= depth[di] {
                        continue;
                    }
                    let pw = [b0 * invw[0] / iw, b1 * invw[1] / iw, b2 * invw[2] / iw];

                    let interp2 = |f: &dyn Fn(usize) -> [f32; 2]| -> [f32; 2] {
                        let (a, b, c) = (f(idx[0]), f(idx[1]), f(idx[2]));
                        [
                            a[0] * pw[0] + b[0] * pw[1] + c[0] * pw[2],
                            a[1] * pw[0] + b[1] * pw[1] + c[1] * pw[2],
                        ]
                    };
                    let interp3 = |f: &dyn Fn(usize) -> [f32; 3]| -> [f32; 3] {
                        let (a, b, c) = (f(idx[0]), f(idx[1]), f(idx[2]));
                        [
                            a[0] * pw[0] + b[0] * pw[1] + c[0] * pw[2],
                            a[1] * pw[0] + b[1] * pw[1] + c[1] * pw[2],
                            a[2] * pw[0] + b[2] * pw[1] + c[2] * pw[2],
                        ]
                    };

                    let mut n_geo = norm(interp3(&|i| m.normals[i]));
                    if backface {
                        n_geo = scale(n_geo, -1.0);
                    }
                    let uv = interp2(&|i| m.uvs.get(i).copied().unwrap_or([0.0; 2]));
                    let vcol = interp3(&|i| {
                        let c = m.colors.get(i).copied().unwrap_or([1.0; 4]);
                        [c[0], c[1], c[2]]
                    });

                    let (mut albedo, mut rough, mut metal, mut occl, mut normal) = (
                        [part.color[0], part.color[1], part.color[2]],
                        part.finish.roughness.unwrap_or(0.85).clamp(0.04, 1.0),
                        part.finish.metallic.unwrap_or(0.0).clamp(0.0, 1.0),
                        1.0f32,
                        n_geo,
                    );
                    if let Some(b) = &part.baked {
                        if sample_alpha(&b.albedo, b.size, uv) < 0.5 {
                            continue;
                        }
                        let a = sample(&b.albedo, b.size, uv);
                        albedo = [
                            a[0] * part.color[0] * vcol[0],
                            a[1] * part.color[1] * vcol[1],
                            a[2] * part.color[2] * vcol[2],
                        ];
                        let orm = sample(&b.orm, b.size, uv);
                        occl = orm[0];
                        rough = (orm[1] * part.finish.roughness.unwrap_or(1.0)).clamp(0.04, 1.0);
                        metal = (orm[2] * part.finish.metallic.unwrap_or(1.0)).clamp(0.0, 1.0);
                        // Perspective-correct barycentrically interpolated tangent across the triangle!
                        let tn = sample(&b.normal, b.size, uv);
                        let tsn = [tn[0] * 2.0 - 1.0, tn[1] * 2.0 - 1.0, tn[2] * 2.0 - 1.0];
                        let t_xyz = interp3(&|i| {
                            let t4 = m.tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
                            [t4[0], t4[1], t4[2]]
                        });
                        let tw = {
                            let w0 = m.tangents.get(idx[0]).map(|t| t[3]).unwrap_or(1.0);
                            let w1 = m.tangents.get(idx[1]).map(|t| t[3]).unwrap_or(1.0);
                            let w2 = m.tangents.get(idx[2]).map(|t| t[3]).unwrap_or(1.0);
                            if w0 * pw[0] + w1 * pw[1] + w2 * pw[2] < 0.0 {
                                -1.0
                            } else {
                                1.0
                            }
                        };
                        let t = norm(sub(t_xyz, scale(n_geo, dot(n_geo, t_xyz))));
                        let bt = scale(cross(n_geo, t), tw);
                        normal = norm([
                            t[0] * tsn[0] + bt[0] * tsn[1] + n_geo[0] * tsn[2],
                            t[1] * tsn[0] + bt[1] * tsn[1] + n_geo[1] * tsn[2],
                            t[2] * tsn[0] + bt[2] * tsn[1] + n_geo[2] * tsn[2],
                        ]);
                    } else {
                        albedo = [
                            albedo[0] * vcol[0],
                            albedo[1] * vcol[1],
                            albedo[2] * vcol[2],
                        ];
                    }

                    let vdir = norm(sub(eye, world_point(m, idx, pw)));
                    let mut lit = [0f32; 3];
                    for (dir, tint, energy) in [
                        (key_dir, [1.0, 0.96, 0.90], 0.95f32),
                        (fill_dir, [0.72, 0.80, 1.0], 0.28),
                        (rim_dir, [0.9, 0.92, 1.0], 0.30),
                    ] {
                        let ndl = dot(normal, dir).max(0.0);
                        if ndl <= 0.0 {
                            continue;
                        }
                        let half = norm([dir[0] + vdir[0], dir[1] + vdir[1], dir[2] + vdir[2]]);
                        let ndh = dot(normal, half).max(0.0);
                        let shine = (2.0 / (rough * rough).max(1e-3) - 2.0).clamp(2.0, 2048.0);
                        let spec = ndh.powf(shine) * (1.0 - rough) * energy;
                        let kd = 1.0 - metal;
                        for c in 0..3 {
                            let spec_tint = metal * albedo[c] + (1.0 - metal) * 1.0;
                            lit[c] += ndl * energy * tint[c] * (albedo[c] * kd * 0.85)
                                + spec * spec_tint * tint[c] * 0.6;
                        }
                    }
                    let sky = (normal[1] * 0.5 + 0.5).clamp(0.0, 1.0);
                    for c in 0..3 {
                        let amb = [0.13, 0.15, 0.20][c] * sky + [0.07, 0.06, 0.05][c] * (1.0 - sky);
                        lit[c] += albedo[c] * amb * occl * (1.0 - metal * 0.7);
                        lit[c] *= 0.35 + 0.65 * occl;
                        lit[c] += albedo[c] * part.emissive;
                    }
                    let trans = part
                        .finish
                        .transmission
                        .unwrap_or(0.0)
                        .max(1.0 - part.color[3])
                        .clamp(0.0, 0.95);
                    let ci = di * 3;
                    if trans > 0.02 {
                        // Glass / water: Beer-Lambert absorption over the already-shaded seabed/interior
                        // plus Fresnel sky/key specular reflection.
                        let att = part
                            .finish
                            .attenuation_color
                            .unwrap_or([albedo[0] * 0.55, albedo[1] * 0.80, albedo[2] * 0.88]);
                        let ndv = dot(normal, vdir).abs().clamp(0.0, 1.0);
                        let fresnel = 0.05 + 0.95 * (1.0 - ndv).powi(4);
                        let opacity = ((1.0 - trans) + fresnel * 0.65).clamp(0.14, 0.92);
                        for c in 0..3 {
                            let bg_lin = color[ci + c].max(0.0).powf(2.2);
                            let tinted_bg = bg_lin * (att[c] * 0.82 + 0.18 * (1.0 - trans));
                            let surf_v = lit[c].max(0.0);
                            let combined = tinted_bg * (1.0 - opacity) + surf_v * opacity;
                            color[ci + c] = (combined / (1.0 + combined)).powf(1.0 / 2.2);
                        }
                        depth[di] = z;
                    } else {
                        depth[di] = z;
                        for c in 0..3 {
                            let v = lit[c].max(0.0);
                            color[ci + c] = (v / (1.0 + v)).powf(1.0 / 2.2);
                        }
                    }
                }
            }
        }
    }

    let mut rgba = vec![255u8; (w * h * 4) as usize];
    if transparent {
        for i in 0..(w * h) as usize {
            if depth[i].is_infinite() {
                rgba[i * 4 + 3] = 0;
            }
        }
    }
    for i in 0..(w * h) as usize {
        for c in 0..3 {
            rgba[i * 4 + c] = (color[i * 3 + c].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    rgba
}

fn world_point(m: &crate::MeshData, idx: [usize; 3], pw: [f32; 3]) -> [f32; 3] {
    let (a, b, c) = (
        m.positions[idx[0]],
        m.positions[idx[1]],
        m.positions[idx[2]],
    );
    [
        a[0] * pw[0] + b[0] * pw[1] + c[0] * pw[2],
        a[1] * pw[0] + b[1] * pw[1] + c[1] * pw[2],
        a[2] * pw[0] + b[2] * pw[1] + c[2] * pw[2],
    ]
}

/// Bilinear, wrapping sample of an RGBA8 map's alpha → 0..1.
fn sample_alpha(buf: &[u8], size: u32, uv: [f32; 2]) -> f32 {
    let s = size as f32;
    let (u, v) = (uv[0] * s - 0.5, uv[1] * s - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let at = |xi: f32, yi: f32| -> f32 {
        let x = ((xi as i64).rem_euclid(size as i64)) as usize;
        let y = ((yi as i64).rem_euclid(size as i64)) as usize;
        buf[(y * size as usize + x) * 4 + 3] as f32 / 255.0
    };
    let top = at(x0, y0) + (at(x0 + 1.0, y0) - at(x0, y0)) * fx;
    let bottom = at(x0, y0 + 1.0) + (at(x0 + 1.0, y0 + 1.0) - at(x0, y0 + 1.0)) * fx;
    top + (bottom - top) * fy
}

/// Bilinear, wrapping sample of an RGBA8 map → 0..1 RGB.
fn sample(buf: &[u8], size: u32, uv: [f32; 2]) -> [f32; 3] {
    let s = size as f32;
    let (u, v) = (uv[0] * s, uv[1] * s);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let at = |xi: f32, yi: f32| -> [f32; 3] {
        let x = ((xi as i64).rem_euclid(size as i64)) as usize;
        let y = ((yi as i64).rem_euclid(size as i64)) as usize;
        let i = (y * size as usize + x) * 4;
        [
            buf[i] as f32 / 255.0,
            buf[i + 1] as f32 / 255.0,
            buf[i + 2] as f32 / 255.0,
        ]
    };
    let (c00, c10, c01, c11) = (
        at(x0, y0),
        at(x0 + 1.0, y0),
        at(x0, y0 + 1.0),
        at(x0 + 1.0, y0 + 1.0),
    );
    let mut out = [0f32; 3];
    for c in 0..3 {
        let a = c00[c] + (c10[c] - c00[c]) * fx;
        let b = c01[c] + (c11[c] - c01[c]) * fx;
        out[c] = a + (b - a) * fy;
    }
    out
}

fn edge(a: [f32; 3], b: [f32; 3], px: f32, py: f32) -> f32 {
    (b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

#[cfg(test)]
mod tests {
    use super::*;
    use infinite_manifest::model::Model;

    #[test]
    fn a_preview_draws_the_model_over_the_backdrop() {
        let model: Model = serde_json::from_str(
            r#"{ "name": "ball",
                 "nodes": [ { "prim": "sphere", "r": 1.0 } ],
                 "materials": [ { "texture": { "kind": "voronoi", "colors": [[0.8,0.3,0.2],[0.9,0.8,0.6]],
                                                "height": 0.6, "ao": 0.5, "size": 64 } } ] }"#,
        )
        .unwrap();
        let built = crate::model::build(&model).unwrap();
        let opts = PreviewOptions {
            width: 96,
            height: 96,
            views: 2,
            ss: 1,
            ..Default::default()
        };
        let (px, w, h) = render(&built, opts);
        assert_eq!((w, h), (192, 96), "two views side by side");
        assert_eq!(px.len(), (w * h * 4) as usize);

        for v in 0..2u32 {
            let cx = v * 96 + 48;
            let centre = ((48 * w + cx) * 4) as usize;
            let corner = ((4 * w + v * 96 + 4) * 4) as usize;
            assert!(
                px[centre] > px[corner] + 10,
                "view {v}: subject brighter than backdrop ({} vs {})",
                px[centre],
                px[corner]
            );
            assert!(
                px[centre] > px[centre + 2],
                "view {v}: the red material reads red"
            );
        }
    }

    #[test]
    fn previews_are_deterministic() {
        let model: Model =
            serde_json::from_str(r#"{ "nodes": [ { "prim": "box", "w": 1, "h": 1, "d": 1 } ] }"#)
                .unwrap();
        let built = crate::model::build(&model).unwrap();
        let o = PreviewOptions {
            width: 64,
            height: 64,
            views: 1,
            ss: 1,
            ..Default::default()
        };
        assert_eq!(render(&built, o).0, render(&built, o).0);
    }

    #[test]
    fn diagnostic_sheet_renders_valid_quad_view_png() {
        let model: Model = serde_json::from_str(
            r#"{
                "name": "altar",
                "nodes": [
                    { "prim": "box", "w": 1.0, "h": 0.8, "d": 0.8, "y": 0.4 }
                ],
                "materials": [{ "preset": "ashlar" }],
                "sockets": [{ "name": "top", "ray": "top" }]
            }"#,
        )
        .unwrap();
        let built = crate::model::build(&model).unwrap();
        let report = crate::critic::critique(&built);
        let resolved = crate::model::compute_sockets(&model, &built);
        let sock_refs: Vec<([f32; 3], &str)> =
            resolved.iter().map(|(p, n)| (*p, n.as_str())).collect();

        let png = render_diagnostic_png(&built, &sock_refs, &report, 96);
        assert!(png.len() > 512, "non-empty PNG bytes: {}", png.len());
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        let decoded = image::load_from_memory(&png).expect("valid PNG").to_rgba8();
        assert_eq!(decoded.dimensions(), (192, 192));
    }
}
