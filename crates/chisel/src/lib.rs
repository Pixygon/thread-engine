//! # Chisel — the Thread's mesher
//!
//! Turns a [`Shape`] recipe (a signed-distance tree: primitives, smooth
//! blends, carves, lathed profiles) into a renderable triangle mesh. This is
//! the "Blender for agents" bet made concrete: an agent *describes* the
//! volume it wants — blend two spheres, carve a doorway, lathe a vase profile
//! — and Chisel gives it geometry with correct outward winding and smooth
//! gradient normals. No vertices cross any wire; the recipe is the model.
//!
//! Meshing is **naive surface nets** over a regular grid: one vertex per
//! sign-crossing cell (at the mean of its edge crossings), one quad per
//! sign-crossing grid edge. It handles every boolean/blend an SDF can
//! express, at a resolution the manifest chooses (load-time cost only —
//! never in the frame loop; a 40³ grid meshes in well under a millisecond).

pub mod analytic;
pub mod builtin;
pub mod ecs;
pub mod critic;
pub mod gltf;
pub mod impostor;
pub mod model;
pub mod params;
pub mod preview;
pub mod rock;
pub mod terrain;
pub mod world;
pub mod texture;
pub mod weft_model;

use infinite_manifest::shape::{Group, Lathe, Prim, Shape};

/// Default sampling resolution (grid cells along the longest axis).
pub const DEFAULT_RESOLUTION: u32 = 40;
/// The mesher's hard cap — a manifest cannot make a browser sample a 500³ grid.
pub const MAX_RESOLUTION: u32 = 128;
/// Default crease-angle threshold in degrees for sharp SDF normal splitting.
pub const DEFAULT_CREASE_DEG: f32 = 38.0;

/// A meshed shape: positions, smooth normals, box-projected UVs + tangents,
/// CCW-outside triangle indices.
#[derive(Debug, Clone, Default)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    /// Weathering baked per vertex from the SDF's curvature: convex edges
    /// lighten (wear), concave crevices darken (grime) — multiplied into
    /// albedo by every PBR renderer that honours vertex color.
    pub colors: Vec<[f32; 4]>,
    /// A second UV set (`TEXCOORD_1`), for what a mesh needs to say per vertex
    /// that is not a texture coordinate — Grove writes each vertex's branch id
    /// here, low 16 bits in `u`, high 16 in `v`, both exact in f32, so a game
    /// can hit-test a swing against the wood without asking anyone. Either
    /// empty or one entry per vertex; the exporter writes it only when full.
    pub uv2: Vec<[f32; 2]>,
    /// `TEXCOORD_2` and `TEXCOORD_3`: the wind, as Grove writes it —
    /// `(trunk sway, branch sway)` and `(leaf flutter, phase)`; the colour's
    /// alpha stays rigidity for everything that already reads it. Same rule as
    /// `uv2`: empty, or one entry per vertex.
    pub uv3: Vec<[f32; 2]>,
    pub uv4: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// Signed distance from `p` to the shape's surface (negative inside).
pub fn eval(shape: &Shape, p: [f32; 3]) -> f32 {
    match shape {
        Shape::Prim(prim) => eval_prim(prim, tilted(local(p, prim.at, prim.rot), prim.rx, prim.rz)),
        Shape::Group(g) => eval_group(g, tilted(local(p, g.at, g.rot), g.rx, g.rz)),
        Shape::Lathe(l) => eval_lathe(l, local(p, l.at, 0.0)),
    }
}

/// The curvature wear the carve bakes into vertex colour: convex edges
/// lighten, concave crevices darken. The same laplacian for every path.
fn wear(shape: &Shape, v: [f32; 3], e: f32) -> [f32; 4] {
    let d0 = eval(shape, v);
    let lap = (eval(shape, [v[0] + e, v[1], v[2]])
        + eval(shape, [v[0] - e, v[1], v[2]])
        + eval(shape, [v[0], v[1] + e, v[2]])
        + eval(shape, [v[0], v[1] - e, v[2]])
        + eval(shape, [v[0], v[1], v[2] + e])
        + eval(shape, [v[0], v[1], v[2] - e])
        - 6.0 * d0)
        / (e * e);
    let cell = e * 2.0;
    let shade = (0.92 + 0.14 * (lap * cell * 0.8).tanh()).clamp(0.65, 1.0);
    [shade, shade, shade, 1.0]
}

/// Newton-project a point onto the shape's surface (distance 0), at most
/// one cell away from where it started.
fn project_to_surface(shape: &Shape, start: [f32; 3], cell: f32) -> [f32; 3] {
    let mut v = start;
    let h = cell * 0.05;
    for _ in 0..4 {
        let d = eval(shape, v);
        if d.abs() < cell * 1e-3 {
            break;
        }
        let g = [
            (eval(shape, [v[0] + h, v[1], v[2]]) - eval(shape, [v[0] - h, v[1], v[2]])) / (2.0 * h),
            (eval(shape, [v[0], v[1] + h, v[2]]) - eval(shape, [v[0], v[1] - h, v[2]])) / (2.0 * h),
            (eval(shape, [v[0], v[1], v[2] + h]) - eval(shape, [v[0], v[1], v[2] - h])) / (2.0 * h),
        ];
        let gg = g[0] * g[0] + g[1] * g[1] + g[2] * g[2];
        if !gg.is_finite() || gg < 1e-8 {
            break;
        }
        for c in 0..3 {
            v[c] -= d * g[c] / gg;
        }
    }
    let moved = ((v[0] - start[0]).powi(2) + (v[1] - start[1]).powi(2) + (v[2] - start[2]).powi(2)).sqrt();
    if !moved.is_finite() || moved > cell {
        start
    } else {
        v
    }
}

/// Undo a part's tilt (about X, then Z) on a point already in its yawed frame.
fn tilted(q: [f32; 3], rx_deg: f32, rz_deg: f32) -> [f32; 3] {
    let mut q = q;
    if rx_deg != 0.0 {
        let (s, c) = (-rx_deg).to_radians().sin_cos();
        q = [q[0], q[1] * c - q[2] * s, q[1] * s + q[2] * c];
    }
    if rz_deg != 0.0 {
        let (s, c) = (-rz_deg).to_radians().sin_cos();
        q = [q[0] * c - q[1] * s, q[0] * s + q[1] * c, q[2]];
    }
    q
}

fn local(p: [f32; 3], at: [f32; 3], rot_deg: f32) -> [f32; 3] {
    let q = [p[0] - at[0], p[1] - at[1], p[2] - at[2]];
    if rot_deg == 0.0 {
        return q;
    }
    let a = (-rot_deg).to_radians();
    let (s, c) = a.sin_cos();
    [q[0] * c + q[2] * s, q[1], -q[0] * s + q[2] * c]
}

fn prim_has_modifiers(pr: &Prim) -> bool {
    pr.shell != 0.0
        || pr.bevel != 0.0
        || (!pr.displace.is_empty() && pr.displace_amp != 0.0)
        || pr.taper != 0.0
        || pr.twist != 0.0
}

fn eval_prim(pr: &Prim, p: [f32; 3]) -> f32 {
    // Rotational prims run Y-long internally; `axis` swizzles the sample
    // point so the same math serves lying-down cylinders (arch cuts).
    let mut p = match pr.axis.as_str() {
        "x" => [p[1], p[0], p[2]],
        "z" => [p[0], p[2], p[1]],
        _ => p,
    };

    // Twist around the primitive's long axis (degrees per metre).
    if pr.twist != 0.0 {
        let ang = (-pr.twist * p[1]).to_radians();
        let (s, c) = ang.sin_cos();
        p = [p[0] * c + p[2] * s, p[1], -p[0] * s + p[2] * c];
    }

    // Taper X/Z cross-section from bottom (-0.5) to top (+0.5) along the long axis.
    let taper_scale = if pr.taper != 0.0 {
        let axis_len = match pr.prim.as_str() {
            "sphere" => (2.0 * pr.r).max(1e-3),
            "box" | "ellipsoid" => pr.size.unwrap_or([1.0; 3])[1].max(1e-3),
            "cylinder" | "cone" => pr.h.max(1e-3),
            "capsule" => pr.h.max(2.0 * pr.r).max(1e-3),
            "torus" => (2.0 * pr.r2).max(1e-3),
            _ => pr.h.max(1e-3),
        };
        let u = (p[1] / axis_len).clamp(-0.5, 0.5);
        let s = (1.0 + pr.taper * u).max(0.08);
        p[0] /= s;
        p[2] /= s;
        s
    } else {
        1.0
    };

    let len2 = |x: f32, y: f32| (x * x + y * y).sqrt();
    let len3 = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let bev = pr.bevel.max(0.0);
    let mut d = match pr.prim.as_str() {
        "sphere" => len3(p) - pr.r - bev,
        "box" => {
            let b = pr.size.unwrap_or([1.0; 3]);
            let rd = (pr.rounded + bev).clamp(0.0, b[0].min(b[1]).min(b[2]) * 0.49);
            let q = [
                p[0].abs() - b[0] / 2.0 + rd,
                p[1].abs() - b[1] / 2.0 + rd,
                p[2].abs() - b[2] / 2.0 + rd,
            ];
            let outside = len3([q[0].max(0.0), q[1].max(0.0), q[2].max(0.0)]);
            outside + q[0].max(q[1]).max(q[2]).min(0.0) - rd
        }
        "cylinder" => {
            // `rounded` + `bevel` soften both rims inside the declared size.
            let rd = (pr.rounded + bev).clamp(0.0, pr.r.min(pr.h / 2.0));
            let d = [len2(p[0], p[2]) - pr.r + rd, p[1].abs() - pr.h / 2.0 + rd];
            len2(d[0].max(0.0), d[1].max(0.0)) + d[0].max(d[1]).min(0.0) - rd
        }
        "ellipsoid" => {
            let s = pr.size.unwrap_or([1.0; 3]);
            let r = [
                (s[0] / 2.0).max(1e-4),
                (s[1] / 2.0).max(1e-4),
                (s[2] / 2.0).max(1e-4),
            ];
            let k0 = len3([p[0] / r[0], p[1] / r[1], p[2] / r[2]]);
            let k1 = len3([
                p[0] / (r[0] * r[0]),
                p[1] / (r[1] * r[1]),
                p[2] / (r[2] * r[2]),
            ])
            .max(1e-6);
            k0 * (k0 - 1.0) / k1 - bev
        }
        "capsule" => {
            let half = (pr.h / 2.0 - pr.r).max(0.0);
            let y = (p[1].abs() - half).max(0.0);
            len3([p[0], y, p[2]]) - pr.r - bev
        }
        "cone" => {
            let rd = bev.min(pr.r.min(pr.h * 0.45));
            let profile = [
                [0.0, -pr.h / 2.0 + rd],
                [(pr.r - rd).max(1e-4), -pr.h / 2.0 + rd],
                [(pr.r2 - rd).max(1e-4), pr.h / 2.0 - rd],
                [0.0, pr.h / 2.0 - rd],
            ];
            polygon2(&profile, [len2(p[0], p[2]), p[1]]) - rd
        }
        "torus" => {
            let q = [len2(p[0], p[2]) - pr.r, p[1]];
            len2(q[0], q[1]) - pr.r2 - bev
        }
        _ => return f32::INFINITY,
    };

    if pr.taper != 0.0 {
        d *= taper_scale.clamp(0.25, 2.0);
    }

    // True 3D metric surface displacement for boulders, carved stone, fluted columns, etc.
    if !pr.displace.is_empty() && pr.displace_amp != 0.0 {
        let scale = if pr.displace_scale > 0.0 {
            pr.displace_scale
        } else {
            4.0
        };
        let disp = eval_displace3(&pr.displace, p, scale, pr.seed);
        d += pr.displace_amp * disp;
    }

    // Hollow shell modifier (`|d| - shell * 0.5`) — uniform wall thickness without shredded rims.
    if pr.shell > 0.0 {
        d = d.abs() - pr.shell * 0.5;
    }
    d
}

fn hash3(x: i32, y: i32, z: i32, seed: u32) -> u64 {
    let mut h = (x as i64 as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((y as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add((z as i64 as u64).wrapping_mul(0x1656_67B1_9E37_79F9))
        .wrapping_add((seed as u64).wrapping_mul(0x85EB_CA77_C2B2_AE63));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn hash3_unit(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    (hash3(x, y, z, seed) & 0xFF_FFFF) as f32 / 0xFF_FFFF as f32
}

/// 3D Perlin-style gradient noise in `[-1.0, 1.0]`.
fn grad_noise3(p: [f32; 3], seed: u32) -> f32 {
    const GRADS: [[f32; 3]; 12] = [
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [-1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [-1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [-1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, -1.0, 1.0],
        [0.0, 1.0, -1.0],
        [0.0, -1.0, -1.0],
    ];
    let (ix, iy, iz) = (p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32);
    let (fx, fy, fz) = (p[0] - ix as f32, p[1] - iy as f32, p[2] - iz as f32);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (ux, uy, uz) = (fade(fx), fade(fy), fade(fz));
    let corner = |dx: i32, dy: i32, dz: i32| {
        let g = GRADS[(hash3(ix + dx, iy + dy, iz + dz, seed) % 12) as usize];
        g[0] * (fx - dx as f32) + g[1] * (fy - dy as f32) + g[2] * (fz - dz as f32)
    };
    let x00 = corner(0, 0, 0) + ux * (corner(1, 0, 0) - corner(0, 0, 0));
    let x10 = corner(0, 1, 0) + ux * (corner(1, 1, 0) - corner(0, 1, 0));
    let x01 = corner(0, 0, 1) + ux * (corner(1, 0, 1) - corner(0, 0, 1));
    let x11 = corner(0, 1, 1) + ux * (corner(1, 1, 1) - corner(0, 1, 1));
    let y0 = x00 + uy * (x10 - x00);
    let y1 = x01 + uy * (x11 - x01);
    (y0 + uz * (y1 - y0)).clamp(-1.0, 1.0)
}

fn fbm3(p: [f32; 3], seed: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 0.55f32;
    let mut freq = 1.0f32;
    for o in 0..4u32 {
        sum += amp
            * grad_noise3(
                [p[0] * freq, p[1] * freq, p[2] * freq],
                seed.wrapping_add(o * 37),
            );
        amp *= 0.5;
        freq *= 2.0;
    }
    sum.clamp(-1.0, 1.0)
}

/// 3D Worley F1/F2 displacement producing planar Voronoi facets and crisp fracture ridges.
fn voronoi_rock3(p: [f32; 3], seed: u32) -> f32 {
    let (ix, iy, iz) = (p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32);
    let (mut f1, mut f2) = (f32::INFINITY, f32::INFINITY);
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (cx, cy, cz) = (ix + dx, iy + dy, iz + dz);
                let jx = hash3_unit(cx, cy, cz, seed);
                let jy = hash3_unit(cx, cy, cz, seed.wrapping_add(101));
                let jz = hash3_unit(cx, cy, cz, seed.wrapping_add(211));
                let qx = cx as f32 + 0.1 + 0.8 * jx - p[0];
                let qy = cy as f32 + 0.1 + 0.8 * jy - p[1];
                let qz = cz as f32 + 0.1 + 0.8 * jz - p[2];
                let d2 = qx * qx + qy * qy + qz * qz;
                if d2 < f1 {
                    f2 = f1;
                    f1 = d2;
                } else if d2 < f2 {
                    f2 = d2;
                }
            }
        }
    }
    let (d1, d2) = (f1.sqrt(), f2.sqrt());
    // Broad planar cleavage facets: d1^2 is piecewise quadratic (planar cell walls
    // between seeds), with crisp chamfered arrises along d2 - d1 -> 0 rather than spikes.
    let plane = (d1 * d1 - 0.34) * 0.72;
    let arris = (0.28 - (d2 - d1)).max(0.0) * -0.16;
    let micro = 0.08 * grad_noise3([p[0] * 1.9, p[1] * 1.9, p[2] * 1.9], seed.wrapping_add(73));
    (plane + arris + micro).clamp(-0.65, 0.65)
}

fn eval_displace3(kind: &str, p: [f32; 3], scale: f32, seed: u32) -> f32 {
    match kind {
        "fbm" => fbm3([p[0] * scale, p[1] * scale, p[2] * scale], seed) * 0.75,
        "voronoi" => voronoi_rock3([p[0] * scale, p[1] * scale, p[2] * scale], seed),
        "strata" => {
            let q = [p[0] * scale, p[1] * scale, p[2] * scale];
            let warp = 0.35 * fbm3([q[0] * 0.5, q[1] * 0.5, q[2] * 0.5], seed);
            let y = q[1] + warp;
            let bed = y.floor() as i32;
            let frac = y - bed as f32;
            let shelf = hash3_unit(bed, 7, 13, seed) - 0.5;
            let step_edge = (frac * 2.0 - 1.0) * 0.35;
            (shelf * 0.75 + step_edge + 0.2 * grad_noise3(q, seed.wrapping_add(19))).clamp(-0.85, 0.85)
        }
        "flutes" => {
            let n = scale.round().max(4.0);
            let theta = p[2].atan2(p[0]);
            // Semi-cylindrical concave architectural flutes separated by crisp fillets.
            let c = (n * theta).cos();
            let channel = c.max(0.0).powf(0.85);
            (channel - 0.35) * 0.85
        }
        _ => 0.0,
    }
}

fn eval_group(g: &Group, p: [f32; 3]) -> f32 {
    let mut it = g.parts.iter();
    let first = it.next().expect("validated: parts non-empty");
    let mut d = eval(first, p);
    for part in it {
        let e = eval(part, p);
        d = match g.op.as_str() {
            "blend" => smooth_min(d, e, g.k.max(1e-4)),
            "cut" => d.max(-e),
            "intersect" => d.max(e),
            _ => d.min(e),
        };
    }
    d
}

fn eval_lathe(l: &Lathe, p: [f32; 3]) -> f32 {
    let s = (p[0] * p[0] + p[2] * p[2]).sqrt();
    polygon2(&l.lathe, [s, p[1]])
}

/// Polynomial smooth minimum (the melt in `blend`).
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b * (1.0 - h) + a * h - k * h * (1.0 - h)
}

/// Signed distance to a closed 2D polygon (negative inside). Standard
/// edge-distance + winding-parity construction.
fn polygon2(pts: &[[f32; 2]], p: [f32; 2]) -> f32 {
    let n = pts.len();
    let mut d = f32::INFINITY;
    let mut sign = 1.0f32;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (pts[j], pts[i]);
        let e = [b[0] - a[0], b[1] - a[1]];
        let w = [p[0] - a[0], p[1] - a[1]];
        let t =
            ((w[0] * e[0] + w[1] * e[1]) / (e[0] * e[0] + e[1] * e[1]).max(1e-12)).clamp(0.0, 1.0);
        let dv = [w[0] - e[0] * t, w[1] - e[1] * t];
        d = d.min((dv[0] * dv[0] + dv[1] * dv[1]).sqrt());
        // Winding parity (crossing test).
        let cond = [(p[1] >= a[1]), (p[1] < b[1]), (e[0] * w[1] > e[1] * w[0])];
        if cond.iter().all(|c| *c) || cond.iter().all(|c| !*c) {
            sign = -sign;
        }
        j = i;
    }
    sign * d
}

/// How surface points become texture coordinates. The right projection is
/// most of what separates "textured" from "PBR-ready": a box projection on a
/// turned vase seams down its side, a cylindrical one wraps it like a label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvMode {
    /// Pick from the shape: cylindrical for lathes and rotational prims,
    /// spherical for spheres, box otherwise.
    Auto,
    /// Per-triangle projection along its dominant axis.
    Box,
    /// Angle around Y → u, height → v (turned things, columns, vases).
    Cylindrical,
    /// Longitude/latitude (balls, domes).
    Spherical,
}

impl UvMode {
    /// Parse the manifest spelling (`auto` · `box` · `cylindrical` · `spherical`).
    pub fn parse(s: &str) -> UvMode {
        match s {
            "box" => UvMode::Box,
            "cylindrical" | "cylinder" => UvMode::Cylindrical,
            "spherical" | "sphere" => UvMode::Spherical,
            _ => UvMode::Auto,
        }
    }

    /// Resolve `Auto` against the shape being meshed.
    fn resolve(self, shape: &Shape) -> UvMode {
        if self != UvMode::Auto {
            return self;
        }
        match shape {
            Shape::Lathe(_) => UvMode::Cylindrical,
            Shape::Prim(p) => match p.prim.as_str() {
                "sphere" => UvMode::Spherical,
                "cylinder" | "capsule" | "cone" | "torus" => UvMode::Cylindrical,
                _ => UvMode::Box,
            },
            // Boolean groups/cuts introduce perpendicular faces across which a
            // seed sphere's or cylinder's UVs would smear — use world-metric
            // dominant-axis box projection per triangle instead.
            Shape::Group(_) => UvMode::Box,
        }
    }
}

/// Meshing options. `Default` is the good default: 40³ sampling, automatic
/// projection, half a texture repeat per metre.
#[derive(Debug, Clone, Copy)]
pub struct MeshOptions {
    pub resolution: Option<u32>,
    pub uv: UvMode,
    /// Texture repeats per metre.
    pub uv_scale: f32,
}

impl Default for MeshOptions {
    fn default() -> Self {
        MeshOptions {
            resolution: None,
            uv: UvMode::Auto,
            uv_scale: 0.5,
        }
    }
}

/// Mesh a shape at `resolution` grid cells along its longest axis, with
/// automatic UVs. See [`mesh_with`] for projection control.
pub fn mesh(shape: &Shape, resolution: Option<u32>) -> MeshData {
    mesh_with(
        shape,
        MeshOptions {
            resolution,
            ..Default::default()
        },
    )
}

/// Mesh a shape with explicit options and default sharp crease splitting (`38°`).
pub fn mesh_with(shape: &Shape, opts: MeshOptions) -> MeshData {
    mesh_with_crease(shape, opts, DEFAULT_CREASE_DEG)
}

/// Mesh a shape using Hermite QEF Dual Contouring and crease-angle normal splitting.
///
/// At sharp boolean `cut` / `intersect` edges where incident triangle face normals
/// diverge (`dot < cos(crease_deg)`), vertices are split with side-evaluated crisp
/// SDF normals while smooth `blend`s and curved surfaces keep smooth gradient normals.
pub fn mesh_with_crease(shape: &Shape, opts: MeshOptions, crease_deg: f32) -> MeshData {
    // Exact path for unmodified lone primitives.
    if let Shape::Prim(p) = shape {
        if !prim_has_modifiers(p) {
            if p.prim == "box" && p.rounded == 0.0 && p.rx == 0.0 && p.rz == 0.0 {
                return exact_box(p, opts.uv_scale);
            }
            let res = opts.resolution.unwrap_or(DEFAULT_RESOLUTION);
            if let Some(mut m) = analytic::mesh_prim(p, res) {
                let (bmin, bmax) = shape.bounds();
                let longest = (bmax[0] - bmin[0])
                    .max(bmax[1] - bmin[1])
                    .max(bmax[2] - bmin[2])
                    .max(1e-3);
                let e = longest / res.clamp(8, MAX_RESOLUTION) as f32 * 0.5;
                for (i, v) in m.positions.clone().into_iter().enumerate() {
                    m.colors[i] = wear(shape, v, e);
                }
                project_uvs(&mut m, opts.uv.resolve(shape), opts.uv_scale, center_of(shape));
                weld(&mut m);
                return m;
            }
        }
    }
    if let Shape::Lathe(l) = shape {
        let res = opts.resolution.unwrap_or(DEFAULT_RESOLUTION);
        if let Some(mut m) = analytic::mesh_lathe(&l.lathe, l.at, res) {
            let (bmin, bmax) = shape.bounds();
            let longest = (bmax[0] - bmin[0])
                .max(bmax[1] - bmin[1])
                .max(bmax[2] - bmin[2])
                .max(1e-3);
            let e = longest / res.clamp(8, MAX_RESOLUTION) as f32 * 0.5;
            for (i, v) in m.positions.clone().into_iter().enumerate() {
                m.colors[i] = wear(shape, v, e);
            }
            project_uvs(&mut m, opts.uv.resolve(shape), opts.uv_scale, center_of(shape));
            weld(&mut m);
            return m;
        }
    }

    let resolution = opts.resolution;
    let res = resolution
        .unwrap_or(DEFAULT_RESOLUTION)
        .clamp(8, MAX_RESOLUTION) as usize;
    let (bmin, bmax) = shape.bounds();
    let extent = [bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2]];
    let longest = extent[0].max(extent[1]).max(extent[2]).max(1e-3);
    let cell = longest / res as f32;
    let dims = [
        ((extent[0] / cell).ceil() as usize + 3).max(4),
        ((extent[1] / cell).ceil() as usize + 3).max(4),
        ((extent[2] / cell).ceil() as usize + 3).max(4),
    ];
    let origin = [
        bmin[0] - 1.5 * cell,
        bmin[1] - 1.5 * cell,
        bmin[2] - 1.5 * cell,
    ];
    let corner = |i: usize, j: usize, k: usize| {
        [
            origin[0] + i as f32 * cell,
            origin[1] + j as f32 * cell,
            origin[2] + k as f32 * cell,
        ]
    };

    // Sample the field at every lattice corner.
    let (nx, ny, nz) = (dims[0] + 1, dims[1] + 1, dims[2] + 1);
    let idx = |i: usize, j: usize, k: usize| (i * ny + j) * nz + k;
    let mut field = vec![0.0f32; nx * ny * nz];
    for i in 0..nx {
        for j in 0..ny {
            for k in 0..nz {
                field[idx(i, j, k)] = eval(shape, corner(i, j, k));
            }
        }
    }

    // Precompute Hermite data (exact zero-crossing + unit SDF gradient) on every
    // sign-crossing grid edge so the 4 sharing cells reuse one root-find + gradient.
    let grad_h = (cell * 0.04).max(1e-5);
    let mut x_hermite: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; dims[0] * ny * nz];
    let mut y_hermite: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; nx * dims[1] * nz];
    let mut z_hermite: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; nx * ny * dims[2]];
    let x_eidx = |i: usize, j: usize, k: usize| (i * ny + j) * nz + k;
    let y_eidx = |i: usize, j: usize, k: usize| (i * dims[1] + j) * nz + k;
    let z_eidx = |i: usize, j: usize, k: usize| (i * ny + j) * dims[2] + k;

    for i in 0..nx {
        for j in 0..ny {
            for k in 0..nz {
                let fa = field[idx(i, j, k)];
                let pa = corner(i, j, k);
                if i < dims[0] {
                    let fb = field[idx(i + 1, j, k)];
                    if (fa < 0.0) != (fb < 0.0) {
                        let p = find_zero_crossing(shape, pa, corner(i + 1, j, k), fa, fb);
                        let n = sdf_gradient(shape, p, grad_h);
                        x_hermite[x_eidx(i, j, k)] = Some((p, n));
                    }
                }
                if j < dims[1] {
                    let fb = field[idx(i, j + 1, k)];
                    if (fa < 0.0) != (fb < 0.0) {
                        let p = find_zero_crossing(shape, pa, corner(i, j + 1, k), fa, fb);
                        let n = sdf_gradient(shape, p, grad_h);
                        y_hermite[y_eidx(i, j, k)] = Some((p, n));
                    }
                }
                if k < dims[2] {
                    let fb = field[idx(i, j, k + 1)];
                    if (fa < 0.0) != (fb < 0.0) {
                        let p = find_zero_crossing(shape, pa, corner(i, j, k + 1), fa, fb);
                        let n = sdf_gradient(shape, p, grad_h);
                        z_hermite[z_eidx(i, j, k)] = Some((p, n));
                    }
                }
            }
        }
    }

    // Hermite QEF Dual Contouring: solve min_x Σ (n_i · (x - p_i))² + λ‖x - mass_point‖²
    // in every sign-crossing cell, clamped strictly inside cell bounds.
    let mut cell_vertex = vec![u32::MAX; dims[0] * dims[1] * dims[2]];
    let cidx = |i: usize, j: usize, k: usize| (i * dims[1] + j) * dims[2] + k;
    let mut out = MeshData::default();
    let wear_e = cell * 0.15;

    for i in 0..dims[0] {
        for j in 0..dims[1] {
            for k in 0..dims[2] {
                let mut crossings: [([f32; 3], [f32; 3]); 12] = [([0.0; 3], [0.0; 3]); 12];
                let mut count = 0usize;
                for (dj, dk) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if let Some(pn) = x_hermite[x_eidx(i, j + dj, k + dk)] {
                        crossings[count] = pn;
                        count += 1;
                    }
                }
                for (di, dk) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if let Some(pn) = y_hermite[y_eidx(i + di, j, k + dk)] {
                        crossings[count] = pn;
                        count += 1;
                    }
                }
                for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if let Some(pn) = z_hermite[z_eidx(i + di, j + dj, k)] {
                        crossings[count] = pn;
                        count += 1;
                    }
                }

                if count > 0 {
                    let cmin = corner(i, j, k);
                    let cmax = [cmin[0] + cell, cmin[1] + cell, cmin[2] + cell];
                    let (qef_v, min_dot) = solve_cell_qef(&crossings[..count], cmin, cmax);
                    // On smooth regions (all edge normals aligned), polish onto d=0;
                    // on sharp creases/corners, preserve the exact QEF plane intersection!
                    let v = if min_dot >= 0.85 {
                        let proj = project_to_surface(shape, qef_v, cell * 0.5);
                        [
                            proj[0].clamp(cmin[0], cmax[0]),
                            proj[1].clamp(cmin[1], cmax[1]),
                            proj[2].clamp(cmin[2], cmax[2]),
                        ]
                    } else {
                        qef_v
                    };

                    cell_vertex[cidx(i, j, k)] = out.positions.len() as u32;
                    out.positions.push(v);
                    out.normals.push(sdf_gradient(shape, v, wear_e));
                    out.colors.push(wear(shape, v, wear_e));
                }
            }
        }
    }

    // One quad per sign-crossing lattice edge, wound CCW seen from outside,
    // choosing the quad diagonal that aligns with sharp creases.
    let mut quad = |v: [u32; 4], flip: bool| {
        if v.iter().any(|x| *x == u32::MAX) {
            return;
        }
        let [a, b, c, d] = if flip { [v[3], v[2], v[1], v[0]] } else { v };
        let dot_ac = dot(out.normals[a as usize], out.normals[c as usize]);
        let dot_bd = dot(out.normals[b as usize], out.normals[d as usize]);
        if dot_bd > dot_ac + 0.05 {
            out.indices.extend_from_slice(&[a, b, d, b, c, d]);
        } else {
            out.indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    };
    for i in 0..dims[0] {
        for j in 0..dims[1] {
            for k in 0..dims[2] {
                if j + 1 < dims[1] && k + 1 < dims[2] {
                    let fa = field[idx(i, j + 1, k + 1)];
                    let fb = field[idx(i + 1, j + 1, k + 1)];
                    if (fa < 0.0) != (fb < 0.0) {
                        quad(
                            [
                                cell_vertex[cidx(i, j, k)],
                                cell_vertex[cidx(i, j + 1, k)],
                                cell_vertex[cidx(i, j + 1, k + 1)],
                                cell_vertex[cidx(i, j, k + 1)],
                            ],
                            fb < 0.0,
                        );
                    }
                }
                if i + 1 < dims[0] && k + 1 < dims[2] {
                    let fa = field[idx(i + 1, j, k + 1)];
                    let fb = field[idx(i + 1, j + 1, k + 1)];
                    if (fa < 0.0) != (fb < 0.0) {
                        quad(
                            [
                                cell_vertex[cidx(i, j, k)],
                                cell_vertex[cidx(i, j, k + 1)],
                                cell_vertex[cidx(i + 1, j, k + 1)],
                                cell_vertex[cidx(i + 1, j, k)],
                            ],
                            fb < 0.0,
                        );
                    }
                }
                if i + 1 < dims[0] && j + 1 < dims[1] {
                    let fa = field[idx(i + 1, j + 1, k)];
                    let fb = field[idx(i + 1, j + 1, k + 1)];
                    if (fa < 0.0) != (fb < 0.0) {
                        quad(
                            [
                                cell_vertex[cidx(i, j, k)],
                                cell_vertex[cidx(i + 1, j, k)],
                                cell_vertex[cidx(i + 1, j + 1, k)],
                                cell_vertex[cidx(i, j + 1, k)],
                            ],
                            fb < 0.0,
                        );
                    }
                }
            }
        }
    }

    split_sharp_creases(&mut out, shape, cell, crease_deg);
    project_uvs(
        &mut out,
        opts.uv.resolve(shape),
        opts.uv_scale,
        center_of(shape),
    );
    weld(&mut out);
    out
}

/// Bracketed secant + bisection zero-crossing finder along grid edge `[pa, pb]`.
fn find_zero_crossing(
    shape: &Shape,
    pa: [f32; 3],
    pb: [f32; 3],
    mut fa: f32,
    mut fb: f32,
) -> [f32; 3] {
    let mut ta = 0.0f32;
    let mut tb = 1.0f32;
    let lerp3 = |t: f32| {
        [
            pa[0] + (pb[0] - pa[0]) * t,
            pa[1] + (pb[1] - pa[1]) * t,
            pa[2] + (pb[2] - pa[2]) * t,
        ]
    };
    for _ in 0..5 {
        let denom = fa - fb;
        let frac = if denom.abs() > 1e-12 {
            (fa / denom).clamp(0.15, 0.85)
        } else {
            0.5
        };
        let tm = ta + (tb - ta) * frac;
        let fm = eval(shape, lerp3(tm));
        if fm == 0.0 {
            return lerp3(tm);
        }
        if (fa < 0.0) == (fm < 0.0) {
            ta = tm;
            fa = fm;
        } else {
            tb = tm;
            fb = fm;
        }
    }
    let denom = fa - fb;
    let t = if denom.abs() > 1e-12 {
        ta + (tb - ta) * (fa / denom).clamp(0.0, 1.0)
    } else {
        0.5 * (ta + tb)
    };
    lerp3(t)
}

fn sdf_gradient(shape: &Shape, p: [f32; 3], h: f32) -> [f32; 3] {
    let g = [
        eval(shape, [p[0] + h, p[1], p[2]]) - eval(shape, [p[0] - h, p[1], p[2]]),
        eval(shape, [p[0], p[1] + h, p[2]]) - eval(shape, [p[0], p[1] - h, p[2]]),
        eval(shape, [p[0], p[1], p[2] + h]) - eval(shape, [p[0], p[1], p[2] - h]),
    ];
    normalize(g)
}

/// Solve regularized 3×3 QEF `min_x Σ (n_i · (x - p_i))² + λ‖x - mass_point‖²`,
/// returning `(clamped_vertex, min_normal_dot)`.
fn solve_cell_qef(
    crossings: &[([f32; 3], [f32; 3])],
    cmin: [f32; 3],
    cmax: [f32; 3],
) -> ([f32; 3], f32) {
    let inv_n = 1.0 / crossings.len() as f32;
    let mut mass = [0.0f32; 3];
    for &(p, _) in crossings {
        mass[0] += p[0] * inv_n;
        mass[1] += p[1] * inv_n;
        mass[2] += p[2] * inv_n;
    }

    let mut min_dot = 1.0f32;
    for a in 0..crossings.len() {
        for b in (a + 1)..crossings.len() {
            min_dot = min_dot.min(dot(crossings[a].1, crossings[b].1));
        }
    }

    let lambda = 0.05f64;
    let mut ata = [[0.0f64; 3]; 3];
    let mut atb = [0.0f64; 3];
    for i in 0..3 {
        ata[i][i] = lambda;
    }
    for &(p, n) in crossings {
        let d = [
            (p[0] - mass[0]) as f64,
            (p[1] - mass[1]) as f64,
            (p[2] - mass[2]) as f64,
        ];
        let nf = [n[0] as f64, n[1] as f64, n[2] as f64];
        let nd = nf[0] * d[0] + nf[1] * d[1] + nf[2] * d[2];
        for r in 0..3 {
            atb[r] += nf[r] * nd;
            for c in 0..3 {
                ata[r][c] += nf[r] * nf[c];
            }
        }
    }

    let delta = solve_3x3(ata, atb).unwrap_or([0.0; 3]);
    let solved = [
        (mass[0] + delta[0] as f32).clamp(cmin[0], cmax[0]),
        (mass[1] + delta[1] as f32).clamp(cmin[1], cmax[1]),
        (mass[2] + delta[2] as f32).clamp(cmin[2], cmax[2]),
    ];
    (solved, min_dot)
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        let mut best = a[col][col].abs();
        for row in (col + 1)..3 {
            if a[row][col].abs() > best {
                best = a[row][col].abs();
                piv = row;
            }
        }
        if best < 1e-12 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let inv_diag = 1.0 / a[col][col];
        for row in (col + 1)..3 {
            let factor = a[row][col] * inv_diag;
            for k in col..3 {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for row in (0..3).rev() {
        let mut sum = b[row];
        for k in (row + 1)..3 {
            sum -= a[row][k] * x[k];
        }
        x[row] = sum / a[row][row];
        if !x[row].is_finite() {
            return None;
        }
    }
    Some(x)
}

/// Split vertices across sharp creases where incident face normals diverge
/// (`dot < cos(crease_deg)`), assigning side-evaluated SDF normals per smooth
/// face group while leaving smooth curved surfaces and `blend`s untouched.
fn split_sharp_creases(m: &mut MeshData, shape: &Shape, cell: f32, crease_deg: f32) {
    if crease_deg >= 179.5 || m.indices.len() < 3 || m.positions.is_empty() {
        return;
    }
    let cos_thresh = crease_deg.clamp(0.0, 180.0).to_radians().cos();
    let n_tris = m.indices.len() / 3;
    let mut face_normals = vec![[0.0f32; 3]; n_tris];
    let mut centroids = vec![[0.0f32; 3]; n_tris];
    let mut valid_tri = vec![false; n_tris];
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); m.positions.len()];

    for t in 0..n_tris {
        let i0 = m.indices[t * 3] as usize;
        let i1 = m.indices[t * 3 + 1] as usize;
        let i2 = m.indices[t * 3 + 2] as usize;
        let (p0, p1, p2) = (m.positions[i0], m.positions[i1], m.positions[i2]);
        let fn_raw = cross(sub(p1, p0), sub(p2, p0));
        let len = length(fn_raw);
        centroids[t] = [
            (p0[0] + p1[0] + p2[0]) / 3.0,
            (p0[1] + p1[1] + p2[1]) / 3.0,
            (p0[2] + p1[2] + p2[2]) / 3.0,
        ];
        if len > 1e-10 {
            face_normals[t] = [fn_raw[0] / len, fn_raw[1] / len, fn_raw[2] / len];
            valid_tri[t] = true;
        }
        incident[i0].push(t);
        incident[i1].push(t);
        incident[i2].push(t);
    }

    let grad_h = (cell * 0.04).max(1e-5);
    for (vi, tris) in incident.iter().enumerate() {
        if tris.len() < 2 {
            continue;
        }
        // Check whether any pair of incident faces diverges beyond `crease_deg`.
        let mut is_crease = false;
        'pair: for a in 0..tris.len() {
            if !valid_tri[tris[a]] {
                continue;
            }
            for b in (a + 1)..tris.len() {
                if !valid_tri[tris[b]] {
                    continue;
                }
                if dot(face_normals[tris[a]], face_normals[tris[b]]) <= cos_thresh {
                    is_crease = true;
                    break 'pair;
                }
            }
        }
        if !is_crease {
            continue;
        }

        // Partition incident triangles into smooth clusters by `cos_thresh`.
        let mut clusters: Vec<([f32; 3], Vec<usize>)> = Vec::new();
        for &t in tris {
            let fn_t = if valid_tri[t] {
                face_normals[t]
            } else {
                m.normals[vi]
            };
            if let Some(cl) = clusters
                .iter_mut()
                .find(|(rep, _)| dot(*rep, fn_t) > cos_thresh)
            {
                cl.1.push(t);
                cl.0 = normalize([cl.0[0] + fn_t[0], cl.0[1] + fn_t[1], cl.0[2] + fn_t[2]]);
            } else {
                clusters.push((fn_t, vec![t]));
            }
        }
        if clusters.len() <= 1 && crease_deg > 0.1 {
            continue;
        }

        let pv = m.positions[vi];
        let cv = m.colors.get(vi).copied().unwrap_or([1.0; 4]);
        for (ci, (rep_fn, ctris)) in clusters.into_iter().enumerate() {
            // Side-evaluated SDF normal: step into each triangle's interior so central
            // differences stay strictly on this side of the boolean cut/crease.
            let mut acc_n = [0.0f32; 3];
            for &t in &ctris {
                let c = centroids[t];
                let q = [
                    0.72 * pv[0] + 0.28 * c[0],
                    0.72 * pv[1] + 0.28 * c[1],
                    0.72 * pv[2] + 0.28 * c[2],
                ];
                let ns = sdf_gradient(shape, q, grad_h);
                let side_n = if valid_tri[t] && dot(ns, face_normals[t]) >= 0.45 {
                    ns
                } else if valid_tri[t] {
                    face_normals[t]
                } else {
                    rep_fn
                };
                acc_n[0] += side_n[0];
                acc_n[1] += side_n[1];
                acc_n[2] += side_n[2];
            }
            let crisp_n = normalize(acc_n);
            let target_vi = if ci == 0 {
                m.normals[vi] = crisp_n;
                vi as u32
            } else {
                let new_vi = m.positions.len() as u32;
                m.positions.push(pv);
                m.normals.push(crisp_n);
                m.colors.push(cv);
                new_vi
            };
            if ci > 0 {
                for &t in &ctris {
                    for corner_idx in &mut m.indices[t * 3..t * 3 + 3] {
                        if *corner_idx == vi as u32 {
                            *corner_idx = target_vi;
                        }
                    }
                }
            }
        }
    }
}

/// Merge vertices that agree in every attribute. Projection splits every
/// triangle's corners so each face can own exact UVs; welding puts back the
/// ones that never differed — typically a two-thirds cut in vertex count and
/// file size, with the seams (which differ in UV or normal) left split, as
/// they must be.
fn weld(m: &mut MeshData) {
    use std::collections::HashMap;
    let key = |i: usize| -> [u32; 12] {
        let q = |v: f32, scale: f32| (v * scale).round() as i32 as u32;
        let p = m.positions[i];
        let n = m.normals[i];
        let uv = m.uvs.get(i).copied().unwrap_or([0.0; 2]);
        let t = m.tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let c = m.colors.get(i).copied().unwrap_or([1.0; 4]);
        [
            q(p[0], 1e5),
            q(p[1], 1e5),
            q(p[2], 1e5),
            q(n[0], 1e4),
            q(n[1], 1e4),
            q(n[2], 1e4),
            q(uv[0], 1e4),
            q(uv[1], 1e4),
            q(t[0], 1e3),
            q(t[3], 1.0),
            q(c[0], 1e3),
            q(c[1], 1e3),
        ]
    };
    let mut seen: HashMap<[u32; 12], u32> = HashMap::with_capacity(m.positions.len());
    let mut remap = vec![0u32; m.positions.len()];
    let (mut positions, mut normals, mut uvs, mut tangents, mut colors) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for i in 0..m.positions.len() {
        let k = key(i);
        let idx = *seen.entry(k).or_insert_with(|| {
            positions.push(m.positions[i]);
            normals.push(m.normals[i]);
            uvs.push(m.uvs.get(i).copied().unwrap_or([0.0; 2]));
            tangents.push(m.tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]));
            colors.push(m.colors.get(i).copied().unwrap_or([1.0; 4]));
            (positions.len() - 1) as u32
        });
        remap[i] = idx;
    }
    for i in m.indices.iter_mut() {
        *i = remap[*i as usize];
    }
    m.positions = positions;
    m.normals = normals;
    m.uvs = uvs;
    m.tangents = tangents;
    m.colors = colors;
}

/// The XZ centre + Y range of a shape (the axis cylindrical/spherical UVs
/// wrap around).
fn center_of(shape: &Shape) -> [f32; 3] {
    let (min, max) = shape.bounds();
    [
        (min[0] + max[0]) / 2.0,
        (min[1] + max[1]) / 2.0,
        (min[2] + max[2]) / 2.0,
    ]
}

/// Project UVs and derive tangents. Vertices are split per triangle
/// (normals are copied, so shading stays smooth) — that lets each face own
/// exact texture coordinates, and lets cylindrical wrapping resolve its
/// seam per triangle instead of smearing a whole band.
///
/// Tangents come from the UV derivatives (Lengyel's construction), not from
/// a guessed axis: normal maps only line up when the tangent frame is the
/// one the UVs actually imply.
fn project_uvs(m: &mut MeshData, mode: UvMode, uv_scale: f32, center: [f32; 3]) {
    let n_idx = m.indices.len();
    let mut positions = Vec::with_capacity(n_idx);
    let mut normals = Vec::with_capacity(n_idx);
    let mut uvs = Vec::with_capacity(n_idx);
    let mut tangents = Vec::with_capacity(n_idx);
    let mut colors = Vec::with_capacity(n_idx);
    let mut indices = Vec::with_capacity(n_idx);

    // Shape-wide reference radii snapped to integer tile turns around ±π so adjacent
    // latitude bands share continuous UVs and the back wrap seam is 100% seamless.
    let cyl_max_r = m
        .positions
        .iter()
        .map(|q| ((q[0] - center[0]).powi(2) + (q[2] - center[2]).powi(2)).sqrt())
        .fold(0.0f32, f32::max)
        .max(0.04);
    let cyl_turns = (cyl_max_r * 0.82 * std::f32::consts::TAU * uv_scale)
        .round()
        .max(1.0);

    let sph_max_r = m
        .positions
        .iter()
        .map(|q| length(sub(*q, center)))
        .fold(0.0f32, f32::max)
        .max(0.04);
    let sph_turns = (sph_max_r * 0.85 * std::f32::consts::TAU * uv_scale)
        .round()
        .max(1.0);

    for tri in m.indices.chunks(3) {
        let p: [[f32; 3]; 3] = [
            m.positions[tri[0] as usize],
            m.positions[tri[1] as usize],
            m.positions[tri[2] as usize],
        ];
        let e1 = sub(p[1], p[0]);
        let e2 = sub(p[2], p[0]);
        let face_n = cross(e1, e2);
        let fn_unit = normalize(face_n);

        // --- texture coordinates for this triangle's three corners ---
        let mut uv3: [[f32; 2]; 3] = [[0.0; 2]; 3];
        match mode {
            UvMode::Cylindrical if fn_unit[1].abs() <= 0.72 => {
                // u = angle about Y (snapped integer turns around), v = height.
                // Horizontal end-caps (|ny| > 0.72) fall through to planar (x, z)
                // projection so flat disks/steps never degenerate into dv=0 bullseyes.
                let mut u: [f32; 3] = [0.0; 3];
                let mut radial: [f32; 3] = [0.0; 3];
                for i in 0..3 {
                    let (dx, dz) = (p[i][0] - center[0], p[i][2] - center[2]);
                    radial[i] = (dx * dx + dz * dz).sqrt();
                    u[i] = dz.atan2(dx) / std::f32::consts::TAU + 0.5;
                }
                unwrap_angles(&mut u, radial);
                for i in 0..3 {
                    uv3[i] = [u[i] * cyl_turns, p[i][1] * uv_scale];
                }
            }
            UvMode::Spherical if fn_unit[1].abs() <= 0.78 => {
                let mut u: [f32; 3] = [0.0; 3];
                let mut v: [f32; 3] = [0.0; 3];
                let mut radial: [f32; 3] = [0.0; 3];
                for i in 0..3 {
                    let d = sub(p[i], center);
                    radial[i] = (d[0] * d[0] + d[2] * d[2]).sqrt();
                    u[i] = d[2].atan2(d[0]) / std::f32::consts::TAU + 0.5;
                    v[i] = (d[1] / length(d).max(1e-6)).clamp(-1.0, 1.0).asin()
                        / std::f32::consts::PI
                        + 0.5;
                }
                unwrap_angles(&mut u, radial);
                for i in 0..3 {
                    uv3[i] = [u[i] * sph_turns, v[i] * sph_turns * 0.5];
                }
            }
            _ => {
                // Box / Planar cap: project along the face's dominant axis.
                let ax = if fn_unit[0].abs() >= fn_unit[1].abs() && fn_unit[0].abs() >= fn_unit[2].abs()
                {
                    0
                } else if fn_unit[1].abs() >= fn_unit[2].abs() {
                    1
                } else {
                    2
                };
                let (ua, va) = match ax {
                    0 => (2, 1),
                    1 => (0, 2),
                    _ => (0, 1),
                };
                for i in 0..3 {
                    uv3[i] = [p[i][ua] * uv_scale, p[i][va] * uv_scale];
                }
            }
        }

        // --- tangent from the UV derivatives (per triangle, exact) ---
        let duv1 = [uv3[1][0] - uv3[0][0], uv3[1][1] - uv3[0][1]];
        let duv2 = [uv3[2][0] - uv3[0][0], uv3[2][1] - uv3[0][1]];
        let det = duv1[0] * duv2[1] - duv2[0] * duv1[1];
        let tangent3 = if det.abs() < 1e-12 {
            // Degenerate UVs: any perpendicular works better than a NaN.
            let n = normalize(face_n);
            let axis = if n[1].abs() < 0.9 {
                [0.0, 1.0, 0.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            normalize(cross(axis, n))
        } else {
            let r = 1.0 / det;
            normalize([
                (e1[0] * duv2[1] - e2[0] * duv1[1]) * r,
                (e1[1] * duv2[1] - e2[1] * duv1[1]) * r,
                (e1[2] * duv2[1] - e2[2] * duv1[1]) * r,
            ])
        };
        // Bitangent handedness (glTF's tangent.w).
        let bitangent = if det.abs() < 1e-12 {
            cross(normalize(face_n), tangent3)
        } else {
            let r = 1.0 / det;
            [
                (e2[0] * duv1[0] - e1[0] * duv2[0]) * r,
                (e2[1] * duv1[0] - e1[1] * duv2[0]) * r,
                (e2[2] * duv1[0] - e1[2] * duv2[0]) * r,
            ]
        };

        for (i, &vi) in tri.iter().enumerate() {
            let vn = m.normals[vi as usize];
            // Gram-Schmidt the tangent against this vertex's smooth normal.
            let t = normalize(sub(tangent3, scale3(vn, dot(vn, tangent3))));
            let w = if dot(cross(vn, t), bitangent) < 0.0 {
                -1.0
            } else {
                1.0
            };
            indices.push(positions.len() as u32);
            positions.push(p[i]);
            normals.push(vn);
            uvs.push(uv3[i]);
            tangents.push([t[0], t[1], t[2], w]);
            colors.push(m.colors.get(vi as usize).copied().unwrap_or([1.0; 4]));
        }
    }
    m.positions = positions;
    m.normals = normals;
    m.uvs = uvs;
    m.tangents = tangents;
    m.colors = colors;
    m.indices = indices;
}

/// A box, exactly: 24 vertices (each face its own, for hard edges), 12
/// triangles, per-face UVs at the same scale the projections use.
fn exact_box(p: &infinite_manifest::shape::Prim, uv_scale: f32) -> MeshData {
    let s = p.size.unwrap_or([1.0; 3]);
    let (hx, hy, hz) = (s[0] / 2.0, s[1] / 2.0, s[2] / 2.0);
    // (normal, tangent, the two extents the face spans)
    let faces: [([f32; 3], [f32; 3], [[f32; 3]; 4]); 6] = [
        // +X
        (
            [1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0],
            [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]],
        ),
        // −X
        (
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [
                [-hx, -hy, -hz],
                [-hx, -hy, hz],
                [-hx, hy, hz],
                [-hx, hy, -hz],
            ],
        ),
        // +Y
        (
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]],
        ),
        // −Y
        (
            [0.0, -1.0, 0.0],
            [1.0, 0.0, 0.0],
            [
                [-hx, -hy, -hz],
                [hx, -hy, -hz],
                [hx, -hy, hz],
                [-hx, -hy, hz],
            ],
        ),
        // +Z
        (
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
        ),
        // −Z
        (
            [0.0, 0.0, -1.0],
            [-1.0, 0.0, 0.0],
            [
                [hx, -hy, -hz],
                [-hx, -hy, -hz],
                [-hx, hy, -hz],
                [hx, hy, -hz],
            ],
        ),
    ];
    let yaw = (-p.rot).to_radians();
    let (sin, cos) = (yaw.sin(), yaw.cos());
    let turn = |v: [f32; 3]| {
        if p.rot == 0.0 {
            v
        } else {
            [v[0] * cos + v[2] * sin, v[1], -v[0] * sin + v[2] * cos]
        }
    };
    let mut m = MeshData::default();
    for (n, t, corners) in faces {
        let base = m.positions.len() as u32;
        let (n, t) = (turn(n), turn(t));
        let bt = cross(n, t);
        for c in corners {
            let world = turn(c);
            m.positions
                .push([world[0] + p.at[0], world[1] + p.at[1], world[2] + p.at[2]]);
            m.normals.push(n);
            // Face-local UVs: project the corner onto the face's own axes.
            m.uvs.push([dot(c, t) * uv_scale, dot(c, bt) * uv_scale]);
            m.tangents.push([t[0], t[1], t[2], 1.0]);
            m.colors.push([1.0, 1.0, 1.0, 1.0]);
        }
        m.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

/// Fix a triangle's angular coordinates: unwrap across the 0/1 seam, and —
/// when the corners still span most of the circle — collapse them onto the
/// corner furthest from the axis. That second case is a pole/axis triangle,
/// where longitude is meaningless; smearing the whole texture across it is
/// the classic sphere-seam artefact, so we simply don't.
fn unwrap_angles(u: &mut [f32; 3], radial: [f32; 3]) {
    let (umin, umax) = (
        u.iter().copied().fold(f32::MAX, f32::min),
        u.iter().copied().fold(f32::MIN, f32::max),
    );
    if umax - umin > 0.5 {
        for x in u.iter_mut() {
            if *x < 0.5 {
                *x += 1.0;
            }
        }
    }
    let (umin, umax) = (
        u.iter().copied().fold(f32::MAX, f32::min),
        u.iter().copied().fold(f32::MIN, f32::max),
    );
    if umax - umin > 0.5 {
        let best = (0..3)
            .max_by(|a, b| radial[*a].total_cmp(&radial[*b]))
            .unwrap_or(0);
        *u = [u[best]; 3];
    }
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
fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn normalize(a: [f32; 3]) -> [f32; 3] {
    let l = length(a).max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sphere(r: f32) -> Shape {
        serde_json::from_str(&format!(r#"{{ "prim": "sphere", "r": {r} }}"#)).unwrap()
    }

    #[test]
    fn a_sphere_meshes_at_its_radius_with_outward_ccw_winding() {
        let m = mesh(&sphere(1.0), Some(32));
        assert!(m.positions.len() > 500, "vertices: {}", m.positions.len());
        assert_eq!(m.indices.len() % 3, 0);
        // Every vertex sits on the surface (within a cell).
        for p in &m.positions {
            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((r - 1.0).abs() < 0.12, "vertex off the sphere: r={r}");
        }
        // Winding: each triangle's geometric normal points away from the centre
        // (CCW seen from outside — the repo's mesh convention).
        let mut outward = 0usize;
        for t in m.indices.chunks(3) {
            let (a, b, c) = (
                m.positions[t[0] as usize],
                m.positions[t[1] as usize],
                m.positions[t[2] as usize],
            );
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let centroid = [
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ];
            if n[0] * centroid[0] + n[1] * centroid[1] + n[2] * centroid[2] > 0.0 {
                outward += 1;
            }
        }
        let frac = outward as f32 / (m.indices.len() / 3) as f32;
        assert!(frac > 0.99, "outward-wound fraction: {frac}");
        // Normals agree with positions on a sphere.
        for (p, n) in m.positions.iter().zip(&m.normals) {
            let dot = p[0] * n[0] + p[1] * n[1] + p[2] * n[2];
            assert!(dot > 0.9, "normal ≈ radial on a sphere (dot {dot})");
        }
    }

    #[test]
    fn cut_carves_and_blend_melds() {
        // A box with a sphere carved out of its top face.
        let carved: Shape = serde_json::from_str(
            r#"{ "op": "cut", "parts": [
                 { "prim": "box", "size": [2, 1, 2] },
                 { "prim": "sphere", "r": 0.7, "at": [0, 0.5, 0] }
               ] }"#,
        )
        .unwrap();
        assert!(eval(&carved, [0.0, 0.45, 0.0]) > 0.0, "the bowl is hollow");
        assert!(eval(&carved, [0.8, 0.0, 0.8]) < 0.0, "the corners remain");
        let m = mesh(&carved, Some(32));
        assert!(!m.indices.is_empty());

        // Blend: midpoint between two spheres is INSIDE the meld but OUTSIDE
        // a plain union.
        let mk = |op: &str| -> Shape {
            serde_json::from_str(&format!(
                r#"{{ "op": "{op}", "k": 0.4, "parts": [
                     {{ "prim": "sphere", "r": 0.5, "at": [-0.6, 0, 0] }},
                     {{ "prim": "sphere", "r": 0.5, "at": [0.6, 0, 0] }}
                   ] }}"#
            ))
            .unwrap()
        };
        assert!(eval(&mk("union"), [0.0, 0.0, 0.0]) > 0.0);
        assert!(eval(&mk("blend"), [0.0, 0.0, 0.0]) < eval(&mk("union"), [0.0, 0.0, 0.0]));
    }

    #[test]
    fn lathe_revolves_a_profile() {
        // A goblet profile: solid at the stem radius, hollow beyond the rim.
        let vase: Shape = serde_json::from_str(
            r#"{ "lathe": [[0, 0], [0.5, 0], [0.62, 0.2], [0.4, 0.9], [0.55, 1.3], [0, 1.3]] }"#,
        )
        .unwrap();
        assert!(eval(&vase, [0.2, 0.1, 0.0]) < 0.0, "inside the base");
        assert!(eval(&vase, [1.0, 0.5, 0.0]) > 0.0, "outside the wall");
        // Revolution symmetry: same distance at same radius, any angle.
        let d1 = eval(&vase, [0.6, 0.5, 0.0]);
        let d2 = eval(&vase, [0.0, 0.5, 0.6]);
        assert!((d1 - d2).abs() < 1e-4, "{d1} vs {d2}");
        let m = mesh(&vase, Some(40));
        assert!(m.positions.len() > 300);
    }

    #[test]
    fn exact_primitive_meshes_sit_on_the_surface_they_describe() {
        // The analytic path must agree with the SDF: every vertex on the
        // zero set, every normal along the gradient, every triangle facing
        // out — for every primitive, on every axis, tilted and turned.
        let cases = [
            r#"{ "prim": "box", "size": [0.9, 0.4, 0.6], "rounded": 0.08, "at": [0.3, 0.2, -0.1], "rot": 30 }"#,
            r#"{ "prim": "box", "size": [0.6, 0.05, 0.3], "rounded": 0.02, "rx": -20, "rz": 15 }"#,
            r#"{ "prim": "cylinder", "r": 0.2, "h": 0.5, "rounded": 0.04, "axis": "z", "rx": 25 }"#,
            r#"{ "prim": "cylinder", "r": 0.03, "h": 0.4, "rz": -10, "at": [0.1, 0.2, 0.0] }"#,
            r#"{ "prim": "cone", "r": 0.3, "r2": 0.1, "h": 0.4, "axis": "x" }"#,
            r#"{ "prim": "capsule", "r": 0.05, "h": 0.4, "rz": 40 }"#,
            r#"{ "prim": "sphere", "r": 0.17, "at": [0.0, 0.17, 0.0] }"#,
            r#"{ "prim": "ellipsoid", "size": [0.6, 0.1, 0.28], "rot": 50, "rx": 17, "rz": -23 }"#,
            r#"{ "prim": "torus", "r": 0.32, "r2": 0.04, "axis": "z" }"#,
            r#"{ "lathe": [[0.0, 0.0], [0.08, 0.0], [0.09, 0.17], [0.075, 0.17], [0.065, 0.02], [0.0, 0.02]] }"#,
        ];
        for json in cases {
            let shape: Shape = serde_json::from_str(json).unwrap();
            let m = mesh_with(&shape, MeshOptions { resolution: Some(48), ..Default::default() });
            assert!(m.indices.len() >= 36, "{json}: some triangles");
            let (bmin, bmax) = shape.bounds();
            let size = (bmax[0] - bmin[0]).max(bmax[1] - bmin[1]).max(bmax[2] - bmin[2]);
            for (i, v) in m.positions.iter().enumerate() {
                let d = eval(&shape, *v);
                assert!(d.abs() < size * 2e-3, "{json}: vertex {i} off the surface by {d}");
                // Sample inside a triangle that uses this vertex — that point
                // is on the vertex's own face, even at a sharp rim where the
                // corner itself has no single gradient.
                let t = m.indices.chunks_exact(3).find(|t| t.contains(&(i as u32))).unwrap();
                let w = [0, 1, 2].iter().fold([0.0f32; 3], |acc, k| {
                    let p = m.positions[t[*k] as usize];
                    let wt = if t[*k] == i as u32 { 0.9 } else { 0.05 };
                    [acc[0] + p[0] * wt, acc[1] + p[1] * wt, acc[2] + p[2] * wt]
                });
                let e = size * 1e-3;
                let g = [
                    eval(&shape, [w[0] + e, w[1], w[2]]) - eval(&shape, [w[0] - e, w[1], w[2]]),
                    eval(&shape, [w[0], w[1] + e, w[2]]) - eval(&shape, [w[0], w[1] - e, w[2]]),
                    eval(&shape, [w[0], w[1], w[2] + e]) - eval(&shape, [w[0], w[1], w[2] - e]),
                ];
                let gl = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                if gl > 1e-6 && json.contains("prim") {
                    let n = m.normals[i];
                    let dot = (n[0] * g[0] + n[1] * g[1] + n[2] * g[2]) / gl;
                    assert!(dot > 0.9, "{json}: normal {i} disagrees with the gradient (dot {dot})");
                }
            }
            for t in m.indices.chunks_exact(3) {
                let (a, b, c) = (m.positions[t[0] as usize], m.positions[t[1] as usize], m.positions[t[2] as usize]);
                let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let f = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
                let n = m.normals[t[0] as usize];
                let area = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
                if area > 1e-9 {
                    assert!(f[0] * n[0] + f[1] * n[1] + f[2] * n[2] > -1e-9, "{json}: a triangle faces inward");
                }
            }
        }
    }

    #[test]
    fn uv_frames_are_pbr_correct_in_every_projection() {
        // Normal mapping is only as good as the tangent frame: every tangent
        // must be unit, perpendicular to its vertex normal, and consistent
        // with the UVs it was derived from. Checked in all three modes.
        let vase: Shape = serde_json::from_str(
            r#"{ "lathe": [[0,0],[0.5,0],[0.62,0.4],[0.35,1.0],[0.5,1.4],[0,1.4]] }"#,
        )
        .unwrap();
        for (shape, mode) in [
            (sphere(1.0), UvMode::Spherical),
            (vase.clone(), UvMode::Cylindrical),
            (sphere(1.0), UvMode::Box),
        ] {
            let m = mesh_with(
                &shape,
                MeshOptions {
                    resolution: Some(28),
                    uv: mode,
                    uv_scale: 0.5,
                },
            );
            assert_eq!(m.uvs.len(), m.positions.len());
            assert_eq!(m.tangents.len(), m.positions.len());
            for i in 0..m.positions.len() {
                let t = m.tangents[i];
                let n = m.normals[i];
                let len = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                assert!(
                    (len - 1.0).abs() < 1e-3,
                    "{mode:?}: unit tangent (len {len})"
                );
                let d = t[0] * n[0] + t[1] * n[1] + t[2] * n[2];
                assert!(d.abs() < 1e-3, "{mode:?}: tangent ⊥ normal (dot {d})");
                assert!(t[3] == 1.0 || t[3] == -1.0, "{mode:?}: handedness is ±1");
                assert!(
                    m.uvs[i].iter().all(|c| c.is_finite()),
                    "{mode:?}: finite UVs"
                );
            }
            // No triangle may straddle the wrap seam (the smear artefact):
            // after unwrapping, a face covers at most half a wrap — anything
            // wider would be running the texture backwards across the seam.
            let wrap = m.uvs.iter().map(|uv| uv[0]).fold(f32::MIN, f32::max)
                - m.uvs.iter().map(|uv| uv[0]).fold(f32::MAX, f32::min);
            for tri in m.indices.chunks(3) {
                let us: Vec<f32> = tri.iter().map(|&i| m.uvs[i as usize][0]).collect();
                let span = us.iter().copied().fold(f32::MIN, f32::max)
                    - us.iter().copied().fold(f32::MAX, f32::min);
                assert!(
                    span <= wrap * 0.5 + 0.05,
                    "{mode:?}: no seam-straddling triangle (span {span} of wrap {wrap})"
                );
            }
        }
        // Auto picks the right projection without being told.
        assert_eq!(UvMode::Auto.resolve(&vase), UvMode::Cylindrical);
        assert_eq!(UvMode::Auto.resolve(&sphere(1.0)), UvMode::Spherical);
    }

    #[test]
    fn a_plain_box_meshes_exactly() {
        let b: Shape =
            serde_json::from_str(r#"{ "prim": "box", "size": [2, 1, 3], "at": [0, 0.5, 0] }"#)
                .unwrap();
        let m = mesh(&b, Some(40));
        assert_eq!(
            m.indices.len() / 3,
            12,
            "twelve triangles, not two thousand"
        );
        assert_eq!(
            m.positions.len(),
            24,
            "hard edges: a vertex per face corner"
        );
        // Exactly the declared size, exactly where it was put.
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &m.positions {
            for c in 0..3 {
                lo[c] = lo[c].min(p[c]);
                hi[c] = hi[c].max(p[c]);
            }
        }
        assert!((hi[0] - lo[0] - 2.0).abs() < 1e-5 && (hi[1] - lo[1] - 1.0).abs() < 1e-5);
        assert!(
            (lo[1] - 0.0).abs() < 1e-5,
            "sits where it was placed: {lo:?}"
        );
        // Outward winding, and normals agreeing with the faces.
        for tri in m.indices.chunks(3) {
            let (a, b2, c) = (
                m.positions[tri[0] as usize],
                m.positions[tri[1] as usize],
                m.positions[tri[2] as usize],
            );
            let u = sub(b2, a);
            let v = sub(c, a);
            let n = cross(u, v);
            let vn = m.normals[tri[0] as usize];
            assert!(dot(n, vn) > 0.0, "face winding matches its normal");
        }
        // A rounded box still marches (rounding is a curve, not a box).
        let r: Shape =
            serde_json::from_str(r#"{ "prim": "box", "size": [2, 1, 3], "rounded": 0.2 }"#)
                .unwrap();
        assert!(mesh(&r, Some(24)).indices.len() / 3 > 12);
    }

    #[test]
    fn welding_shrinks_the_mesh_without_changing_the_surface() {
        let m = mesh(&sphere(1.0), Some(32));
        // Triangles are untouched; vertices are far fewer than 3-per-face.
        assert_eq!(m.indices.len() % 3, 0);
        // Corners that agree merge; the ones that differ (per-face UVs and
        // tangents on a smooth surface) must stay split, so the win is real
        // but partial — measure it honestly rather than wish for 3×.
        assert!(
            m.positions.len() < (m.indices.len() as f32 * 0.85) as usize,
            "welded: {} verts for {} indices",
            m.positions.len(),
            m.indices.len()
        );
        // Every index still addresses a vertex, and every parallel array agrees.
        assert!(m.indices.iter().all(|i| (*i as usize) < m.positions.len()));
        for arr_len in [
            m.normals.len(),
            m.uvs.len(),
            m.tangents.len(),
            m.colors.len(),
        ] {
            assert_eq!(arr_len, m.positions.len());
        }
        // The surface is unchanged: every vertex still sits on the sphere.
        for p in &m.positions {
            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((r - 1.0).abs() < 0.12, "still a sphere: r={r}");
        }
    }

    #[test]
    fn glb_export_roundtrips_through_the_engine_loader() {
        // Carve → bake → export → reload with the SAME reader the browser
        // uses for any glTF asset. The whole "creations leave the editor"
        // promise, in one test.
        let carved: Shape = serde_json::from_str(
            r#"{ "op": "blend", "k": 0.3, "parts": [
                 { "prim": "sphere", "r": 0.6, "at": [0, 0.5, 0] },
                 { "prim": "box", "size": [1.4, 0.5, 1.4] }
               ] }"#,
        )
        .unwrap();
        let m = mesh(&carved, Some(24));
        let recipe: infinite_manifest::texture::TextureRecipe = serde_json::from_str(
            r#"{ "kind": "voronoi", "colors": [[0.4,0.4,0.42],[0.6,0.58,0.55]],
                 "height": 0.5, "ao": 0.4, "size": 64 }"#,
        )
        .unwrap();
        let baked = crate::texture::bake(&recipe);
        let glb = crate::gltf::write_glb(&m, Some(&baked), "test-carving").unwrap();
        assert_eq!(&glb[0..4], b"glTF");

        let dir = std::env::temp_dir().join(format!("chisel-glb-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("carving.glb");
        std::fs::write(&path, &glb).unwrap();
        // Read it back with a **third-party** glTF implementation rather than
        // our own loader. A round trip through the same code that wrote it
        // proves only that we are self-consistent; the claim worth testing is
        // that anyone's reader can open what Chisel exports.
        // `::gltf` — the crate, not our own `gltf` module of the same name,
        // which `use super::*` would otherwise shadow it with.
        let (doc, buffers, _) =
            ::gltf::import(&path).expect("a standard glTF reader opens our GLB");
        let prim = doc
            .meshes()
            .flat_map(|me| me.primitives())
            .next()
            .expect("a primitive");
        let reader = prim.reader(|b| Some(&buffers[b.index()]));
        let positions: Vec<[f32; 3]> = reader.read_positions().expect("positions").collect();
        assert_eq!(positions.len(), m.positions.len(), "vertices survive");
        let indices: Vec<u32> = reader.read_indices().expect("indices").into_u32().collect();
        assert_eq!(indices.len(), m.indices.len(), "indices survive");
        assert!(reader.read_tex_coords(0).is_some(), "UVs survive");
        assert!(reader.read_tangents().is_some(), "tangents survive");
        // The PBR set arrives as embedded images, not as a promise in the JSON.
        assert!(doc.images().len() >= 3, "albedo, normal and ORM are all in the file");
        let mat = prim.material().pbr_metallic_roughness();
        assert!(mat.base_color_texture().is_some(), "albedo is bound to the material");
        assert!(
            mat.metallic_roughness_texture().is_some(),
            "metallic-roughness is bound to the material"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolution_is_clamped() {
        let m = mesh(&sphere(0.5), Some(100_000));
        assert!(
            m.positions.len() < 400_000,
            "cap held: {}",
            m.positions.len()
        );
    }

    #[test]
    fn dual_contouring_preserves_sharp_cut_creases_while_keeping_blends_smooth() {
        // Sphere sliced flat by a horizontal cut plane at y = 0.2:
        // QEF places rim vertices near (x²+z² ≈ 1 - 0.04, y ≈ 0.2), and crease
        // splitting produces crisp +Y normals on the flat cut and radial normals on the wall!
        let sharp_cut: Shape = serde_json::from_str(
            r#"{ "op": "cut", "parts": [
                { "prim": "sphere", "r": 1.0 },
                { "prim": "box", "size": [4.0, 2.0, 4.0], "at": [0.0, 1.2, 0.0] }
            ] }"#,
        )
        .unwrap();
        let m_cut = mesh_with_crease(
            &sharp_cut,
            MeshOptions {
                resolution: Some(40),
                ..Default::default()
            },
            38.0,
        );
        // Count vertices sitting near the cut rim (y ∈ [0.16, 0.24], r > 0.90) that have
        // flat top normals vs curved side normals — both populations must exist!
        let mut top_rim_normals = 0usize;
        let mut side_rim_normals = 0usize;
        for (p, n) in m_cut.positions.iter().zip(&m_cut.normals) {
            let r_xz = (p[0] * p[0] + p[2] * p[2]).sqrt();
            if (p[1] - 0.2).abs() < 0.045 && r_xz > 0.90 {
                if n[1] > 0.94 {
                    top_rim_normals += 1;
                } else if n[1] < 0.35 && (n[0] * p[0] + n[2] * p[2]) / r_xz > 0.85 {
                    side_rim_normals += 1;
                }
            }
        }
        assert!(
            top_rim_normals > 16 && side_rim_normals > 16,
            "sharp cut splits rim into flat +Y ({top_rim_normals}) and radial wall ({side_rim_normals}) normals"
        );

        // Smooth blend of two spheres has smooth continuous normals (no hard crease split).
        let smooth_blend: Shape = serde_json::from_str(
            r#"{ "op": "blend", "k": 0.35, "parts": [
                { "prim": "sphere", "r": 0.6, "at": [-0.45, 0.0, 0.0] },
                { "prim": "sphere", "r": 0.6, "at": [0.45, 0.0, 0.0] }
            ] }"#,
        )
        .unwrap();
        let m_sharp = mesh_with_crease(
            &smooth_blend,
            MeshOptions {
                resolution: Some(32),
                ..Default::default()
            },
            38.0,
        );
        let m_unsplit = mesh_with_crease(
            &smooth_blend,
            MeshOptions {
                resolution: Some(32),
                ..Default::default()
            },
            180.0,
        );
        assert_eq!(
            m_sharp.positions.len(),
            m_unsplit.positions.len(),
            "smooth blend does not trigger sharp crease splits"
        );
    }

    #[test]
    fn shell_displace_taper_and_twist_modify_3d_sdf_geometry() {
        // Hollow shelled sphere cut open into a bowl has both inner and outer walls.
        let bowl: Shape = serde_json::from_str(
            r#"{ "op": "cut", "parts": [
                { "prim": "sphere", "r": 1.0, "shell": 0.16 },
                { "prim": "box", "size": [4.0, 2.0, 4.0], "at": [0.0, 1.0, 0.0] }
            ] }"#,
        )
        .unwrap();
        assert!(eval(&bowl, [0.0, -0.5, 0.0]) > 0.2, "interior is hollow");
        assert!(eval(&bowl, [0.0, -1.0, 0.0]) < 0.0, "wall at r=1 is solid");
        let m_bowl = mesh(&bowl, Some(36));
        let radii: Vec<f32> = m_bowl
            .positions
            .iter()
            .filter(|p| p[1] < -0.2)
            .map(|p| length(*p))
            .collect();
        let rmin = radii.iter().copied().fold(f32::INFINITY, f32::min);
        let rmax = radii.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(rmin < 0.95 && rmax > 1.05, "inner & outer shell walls meshed: {rmin}..{rmax}");

        // Fluted tapered twisted column shaft produces real silhouette variation.
        let fluted: Shape = serde_json::from_str(
            r#"{ "prim": "cylinder", "r": 0.5, "h": 2.0, "taper": -0.2, "twist": 30.0,
                 "displace": "flutes", "displace_amp": 0.06, "displace_scale": 16.0 }"#,
        )
        .unwrap();
        let m_fluted = mesh(&fluted, Some(40));
        let mid_r: Vec<f32> = m_fluted
            .positions
            .iter()
            .filter(|p| p[1].abs() < 0.1)
            .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
            .collect();
        let lo = mid_r.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = mid_r.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(hi - lo > 0.025, "3D flutes vary shaft silhouette: {lo}..{hi}");
    }
}
