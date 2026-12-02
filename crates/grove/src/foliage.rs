//! Leaves — the botanical foliage layer that dresses the wood.
//!
//! Each leaf card is a gently arched, V-cupped 3×3 botanical surface paired
//! with a deterministic `256×256` alpha-cutout PBR texture (`Baked`): crisp
//! silhouette alpha (`alphaMode: MASK`), raised midrib and secondary lateral
//! venation in tangent-space normals, waxy cuticle roughness and vein
//! occlusion in ORM, and soft foliage sheen.
//!
//! Every cluster carries a **key** — the twig's identity, not its position in
//! a list — and each leaf is [addressed](crate::rand) on it. So one seed grows
//! one crown, everywhere: a coarser LOD thins the count and the leaves that
//! remain are the very same leaves, and a sapling's crown is the crown its
//! grown self will have on the twigs it already has.
use infinite_manifest::texture::TextureRecipe;
use serde::{Deserialize, Serialize};

use chisel::texture::Baked;
use chisel::MeshData;

use crate::rand::{hash, Rnd};

/// Slots per leaf on its cluster's key: which way it points, how far it tilts,
/// how big it is, how it is rolled. A stride, so leaf 9 keeps its address
/// whether the cluster grows eight leaves or eighty.
const PER_LEAF: u32 = 4;
const SLOT_AROUND: u32 = 0;
const SLOT_TILT: u32 = 1;
const SLOT_SIZE: u32 = 2;
const SLOT_ROLL: u32 = 3;

/// Vertices and triangle indices per 3×3 arched V-cupped botanical card.
pub const VERTS_PER_LEAF: usize = 9;
pub const INDICES_PER_LEAF: usize = 24;

/// Synthesized botanical foliage map resolution.
const LEAF_TEX_SIZE: u32 = 256;

/// Botanical silhouette family for procedural leaf / needle / frond cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafShape {
    Ovate,
    Lanceolate,
    Serrated,
    Lobed,
    Compound,
    Needle,
    Frond,
    Scale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeafRecipe {
    /// Leaves in the cluster at each terminal tip.
    pub per_tip: u32,
    /// Also leaves along the last generation of twigs: this fraction of the
    /// twig, measured back from its tip (0 = tips only).
    pub along: f32,
    /// Leaves per twig along that stretch.
    pub along_count: u32,
    /// How many generations back from the outermost carry leaves (1 = the
    /// twigs only; 2 = the branches they grow from as well, along their
    /// length). A full crown is 2; a sparse or young one is 1.
    pub depth: u32,
    /// Leaf length and width in metres. A leaf is its own size from the start —
    /// a sapling's leaves are not miniatures — so this does not scale with age.
    pub length: f32,
    pub width: f32,
    /// Fold across the midrib, metres the margins cup above the spine.
    pub fold: f32,
    /// Cluster cone half-angle around the twig direction, degrees.
    pub spread: f32,
    /// 0 = leaves follow the twig; 1 = they hang straight down.
    pub droop: f32,
    /// ± fraction of random size per leaf.
    pub jitter: f32,
    /// Colour at the leaf base and at its tip (RGBA).
    pub color: [f32; 4],
    pub color_tip: [f32; 4],
    /// What the leaves turn before they drop.
    pub color_autumn: [f32; 4],
    /// Optional botanical silhouette (`"ovate"`, `"lanceolate"`, `"serrated"`,
    /// `"lobed"`, `"compound"`, `"needle"`, `"frond"`, `"scale"`). Empty =
    /// automatically chosen from aspect ratio and cluster arrangement.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shape: String,
    /// Optional custom surface recipe; absent = procedural botanical leaf PBR.
    pub texture: Option<TextureRecipe>,
    pub emissive: f32,
    /// Extra sway on top of the twig's, 0..1.
    pub sway: f32,
}

impl Default for LeafRecipe {
    fn default() -> Self {
        Self {
            per_tip: 6,
            along: 0.5,
            along_count: 6,
            depth: 1,
            length: 0.12,
            width: 0.07,
            fold: 0.012,
            spread: 55.0,
            droop: 0.35,
            jitter: 0.3,
            color: [0.16, 0.36, 0.12, 1.0],
            color_tip: [0.42, 0.62, 0.2, 1.0],
            color_autumn: [0.72, 0.44, 0.11, 1.0],
            shape: String::new(),
            texture: None,
            emissive: 0.0,
            sway: 0.25,
        }
    }
}

impl LeafRecipe {
    /// The same recipe with the leaves `t` of the way turned — 0 is green, 1
    /// is the autumn colour. The tip turns a shade brighter than the base, so
    /// a turned crown keeps the gradient a green one has.
    pub fn turned(&self, t: f32) -> LeafRecipe {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return self.clone();
        }
        let mix = |a: [f32; 4], b: [f32; 4], lift: f32| -> [f32; 4] {
            let m = |x: f32, y: f32| x + ((y * lift).min(1.0) - x) * t;
            [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2]), a[3]]
        };
        LeafRecipe {
            color: mix(self.color, self.color_autumn, 1.0),
            color_tip: mix(self.color_tip, self.color_autumn, 1.18),
            ..self.clone()
        }
    }

    /// Resolve the explicit `shape` string, or deduce an appropriate botanical
    /// silhouette from leaf dimensions, cluster arrangement and evergreen habit.
    pub fn resolved_shape(&self, evergreen: bool) -> LeafShape {
        let s = self.shape.trim();
        if !s.is_empty() {
            return match s.to_ascii_lowercase().as_str() {
                "ovate" | "broadleaf" => LeafShape::Ovate,
                "lanceolate" | "willow" | "narrow" => LeafShape::Lanceolate,
                "serrated" | "toothed" | "birch" | "elm" | "beech" => LeafShape::Serrated,
                "lobed" | "oak" | "maple" => LeafShape::Lobed,
                "compound" | "pinnate" | "ash" | "acacia" => LeafShape::Compound,
                "needle" | "conifer" | "pine" | "spruce" | "fir" => LeafShape::Needle,
                "frond" | "fern" | "palm" => LeafShape::Frond,
                "scale" | "cypress" | "cedar" | "juniper" => LeafShape::Scale,
                _ => LeafShape::Ovate,
            };
        }
        let aspect = self.length / self.width.max(1e-4);
        if aspect >= 4.2 || (evergreen && aspect >= 2.3) {
            LeafShape::Needle
        } else if evergreen && self.length <= 0.085 {
            LeafShape::Scale
        } else if self.length >= 0.38 && aspect >= 2.1 {
            LeafShape::Frond
        } else if self.length >= 0.26 && aspect >= 1.75 {
            LeafShape::Compound
        } else if aspect >= 2.45 {
            LeafShape::Lanceolate
        } else if self.length >= 0.18 || self.spread >= 62.0 {
            LeafShape::Lobed
        } else if self.per_tip >= 7 || aspect < 1.55 {
            LeafShape::Serrated
        } else {
            LeafShape::Ovate
        }
    }
}

/// Where a cluster grows: a point on a twig, the twig's direction there, and
/// how much that spot already sways.
pub struct LeafSite {
    /// The cluster's identity — hashed from the twig it grows on, so this
    /// cluster's leaves are the same leaves at every age and every LOD.
    pub key: u32,
    /// The twig itself, which every leaf vertex names in `TEXCOORD_1`: a
    /// swing through the crown hits the branch the leaves belong to.
    pub branch: u32,
    /// The twig's wind at this spot — `(trunk sway, branch sway)` — which the
    /// leaves ride, and the twig's phase, which they share.
    pub wind: [f32; 2],
    pub phase: f32,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub sway: f32,
    /// How many leaves this site carries (tips carry `per_tip`, along-sites
    /// fewer). Zero is a real answer — a bare twig in winter.
    pub count: u32,
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn rotate(v: [f32; 3], k: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    let kv = cross(k, v);
    let kd = dot(k, v);
    [
        v[0] * c + kv[0] * s + k[0] * kd * (1.0 - c),
        v[1] * c + kv[1] * s + k[1] * kd * (1.0 - c),
        v[2] * c + kv[2] * s + k[2] * kd * (1.0 - c),
    ]
}
fn perp(d: [f32; 3]) -> [f32; 3] {
    let alt = if d[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    norm(cross(d, alt))
}
/// Horizontal axis across a leaf so `cross(axis, flat)` faces the sky before roll.
fn sky_flat(axis: [f32; 3]) -> [f32; 3] {
    let alt = if axis[1].abs() < 0.92 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
    norm(cross(alt, axis))
}

/// Grow every leaf into one mesh. `detail` thins the count for coarser LODs
/// (never below one leaf per site) and `seed`, with each site's key, keeps the
/// crown the same.
pub fn leaves(sites: &[LeafSite], r: &LeafRecipe, detail: f32, seed: u32) -> MeshData {
    let mut m = MeshData::default();
    let spread = r.spread.to_radians();
    for site in sites {
        let rnd = Rnd::new(seed, site.key);
        if site.count == 0 {
            continue;
        }
        let n = ((site.count as f32 * detail).round() as u32).max(1);
        let d = norm(site.direction);
        let side0 = perp(d);
        for i in 0..n {
            let slot = i * PER_LEAF;
            let around = rnd.at(slot + SLOT_AROUND) * std::f32::consts::TAU;
            let tilt = spread * rnd.at(slot + SLOT_TILT).sqrt();
            let side = rotate(side0, d, around);
            let mut axis = norm(add(scale(d, tilt.cos()), scale(side, tilt.sin())));
            if r.droop > 0.0 {
                axis = norm(add(scale(axis, 1.0 - r.droop), scale([0.0, -1.0, 0.0], r.droop)));
            }
            let s = 1.0 + rnd.signed(slot + SLOT_SIZE) * r.jitter;
            let len = r.length * s;
            let wid = r.width * s;
            // Planophile roll: upper adaxial blade biases skyward with organic roll variation.
            let roll = rnd.signed(slot + SLOT_ROLL) * 1.15;
            let flat = rotate(sky_flat(axis), axis, roll);
            let up = norm(cross(axis, flat));
            let sway = (site.sway + r.sway).clamp(0.0, 1.0);
            leaf_card(
                &mut m,
                site.position,
                axis,
                flat,
                up,
                len,
                wid,
                r.fold * s,
                r.color,
                r.color_tip,
                sway,
                site.branch,
                site.wind,
                [r.sway.max(0.05), site.phase],
            );
        }
    }
    m
}

/// One 3×3 gently arched & V-cupped botanical card with `[0, 1]` UVs,
/// outward+skyward hemispherical normals, and UV-aligned orthogonal tangents.
#[allow(clippy::too_many_arguments)]
fn leaf_card(
    m: &mut MeshData,
    base: [f32; 3],
    axis: [f32; 3],
    flat: [f32; 3],
    up: [f32; 3],
    len: f32,
    wid: f32,
    fold: f32,
    c0: [f32; 4],
    c1: [f32; 4],
    sway: f32,
    branch: u32,
    wind: [f32; 2],
    flutter_phase: [f32; 2],
) {
    let i0 = m.positions.len() as u32;
    let arch_y = [0.0f32, len * 0.08, -len * 0.04];
    let cup_scale = [0.55f32, 1.15, 0.55];
    // Longitudinal tangent vectors along `v` at rows 0, 1, 2.
    let dp_dv_rows = [
        norm(add(scale(axis, (len * 0.5).max(1e-4)), scale(up, len * 0.08))),
        norm(add(scale(axis, len.max(1e-4)), scale(up, -len * 0.04))),
        norm(add(scale(axis, (len * 0.5).max(1e-4)), scale(up, -len * 0.12))),
    ];
    let hemi = norm(add(axis, [0.0, 1.15, 0.0]));

    for iv in 0..3usize {
        let v = iv as f32 * 0.5;
        let z_long = v * len;
        let y_arch = arch_y[iv];
        let cup_h = fold * cup_scale[iv];
        let dp_dv = dp_dv_rows[iv];
        for iu in 0..3usize {
            let u = iu as f32 * 0.5;
            let side = (u - 0.5) * 2.0; // -1, 0, +1
            let x_lat = (u - 0.5) * wid;
            let cup = side.abs() * cup_h;
            let pos = add(
                add(base, scale(axis, z_long)),
                add(scale(flat, x_lat), scale(up, y_arch + cup)),
            );

            // Transverse derivative dP/du across the V-cupped wings.
            let half_w = (wid * 0.5).max(1e-4);
            let dp_du = match iu {
                0 => norm(sub(scale(flat, half_w), scale(up, cup_h))),
                1 => flat,
                _ => norm(add(scale(flat, half_w), scale(up, cup_h))),
            };

            let n_geom = norm(cross(dp_dv, dp_du));
            let mut n = norm(add(scale(n_geom, 0.78), scale(hemi, 0.22)));
            if dot(n, up) < 0.15 {
                n = norm(add(scale(n_geom, 0.92), scale(up, 0.08)));
            }

            // Gram-Schmidt orthogonalize dP/du against vertex normal `n`.
            let t_proj = sub(dp_du, scale(n, dot(dp_du, n)));
            let t_len = (dot(t_proj, t_proj)).sqrt();
            let t_unit = if t_len > 1e-5 { scale(t_proj, 1.0 / t_len) } else { perp(n) };

            m.positions.push(pos);
            m.normals.push(n);
            m.uvs.push([u, v]);
            m.uv2.push(crate::grow::branch_uv(branch));
            m.uv3.push(wind);
            m.uv4.push(flutter_phase);
            m.tangents.push([t_unit[0], t_unit[1], t_unit[2], 1.0]);
            m.colors.push([
                c0[0] + (c1[0] - c0[0]) * v,
                c0[1] + (c1[1] - c0[1]) * v,
                c0[2] + (c1[2] - c0[2]) * v,
                1.0 - sway,
            ]);
        }
    }

    // 4 quads = 8 CCW front-facing triangles (`+up` normal).
    for iv in 0..2u32 {
        for iu in 0..2u32 {
            let a = i0 + iv * 3 + iu;
            let b = i0 + (iv + 1) * 3 + iu;
            let c = i0 + iv * 3 + (iu + 1);
            let d = i0 + (iv + 1) * 3 + (iu + 1);
            m.indices.extend_from_slice(&[a, b, c, c, b, d]);
        }
    }
}

/// Bake volumetric canopy-depth ambient occlusion into foliage vertex colours.
///
/// Interior and lower-inner crown vertices darken to `~0.52..0.68`, while
/// sun-exposed outer crown tips stay bright near `1.0`. When `textured_cutout`
/// is true (procedural botanical albedo already carries the pigment), vertex
/// RGB encodes the AO + subtle seasonal sun-warmth directly so albedo is not
/// squared; otherwise it modulates the existing vertex RGB.
pub fn apply_canopy_ao(mesh: &mut MeshData, autumn: f32, textured_cutout: bool) {
    if mesh.positions.is_empty() {
        return;
    }
    let mut cmin = [f32::MAX; 3];
    let mut cmax = [f32::MIN; 3];
    for p in &mesh.positions {
        for k in 0..3 {
            cmin[k] = cmin[k].min(p[k]);
            cmax[k] = cmax[k].max(p[k]);
        }
    }
    let span_x = (cmax[0] - cmin[0]).max(0.08);
    let span_y = (cmax[1] - cmin[1]).max(0.08);
    let span_z = (cmax[2] - cmin[2]).max(0.08);
    // Shift the occlusion core slightly into the lower-inner heart of the crown,
    // since sunlight and sky light arrive from above and around the canopy shell.
    let core = [
        (cmin[0] + cmax[0]) * 0.5,
        cmin[1] + span_y * 0.40,
        (cmin[2] + cmax[2]) * 0.5,
    ];
    let rx = span_x * 0.5;
    let ry = span_y * 0.5;
    let rz = span_z * 0.5;
    let autumn = autumn.clamp(0.0, 1.0);

    for k in 0..mesh.positions.len() {
        let p = mesh.positions[k];
        let uv = mesh.uvs[k];
        let dx = (p[0] - core[0]) / rx;
        let dy = (p[1] - core[1]) / ry;
        let dz = (p[2] - core[2]) / rz;
        let shell = ((dx * dx + dy * dy + dz * dz).sqrt() / 1.02).clamp(0.0, 1.0);
        let shell_s = shell * shell * (3.0 - 2.0 * shell);
        let sky = ((p[1] - cmin[1]) / span_y).clamp(0.0, 1.0);
        let exposure = (shell_s * 0.76 + sky * 0.24).clamp(0.0, 1.0);
        let crown_ao = (0.52 + 0.52 * exposure).clamp(0.52, 1.0);
        // Slight petiole-to-tip self-occlusion within each cluster.
        let blade_ao = 0.94 + 0.06 * uv[1];
        let ao = (crown_ao * blade_ao).clamp(0.52, 1.0);

        let alpha = mesh.colors[k][3];
        if textured_cutout {
            // Subtle warm golden lift as autumn progresses, without squaring albedo.
            let r = (ao * (1.0 + 0.04 * autumn)).clamp(0.0, 1.0);
            let g = (ao * (1.0 - 0.02 * autumn)).clamp(0.0, 1.0);
            let b = (ao * (1.0 - 0.07 * autumn)).clamp(0.0, 1.0);
            mesh.colors[k] = [r, g, b, alpha];
        } else {
            let c = mesh.colors[k];
            mesh.colors[k] = [c[0] * ao, c[1] * ao, c[2] * ao, alpha];
        }
    }
}

// ── Procedural 256×256 Botanical Leaf / Needle / Frond PBR Maps ─────────────

#[derive(Clone, Copy)]
struct Sample {
    cov: f32,
    height: f32,
    vein: f32,
    edge: f32,
}

#[inline]
fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth deterministic 2D value noise on `[0, 1]²` for organic chlorophyll mottling.
fn cell_noise(u: f32, v: f32, freq: f32, seed: u32) -> f32 {
    let x = u * freq;
    let y = v * freq;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let wx = fx * fx * (3.0 - 2.0 * fx);
    let wy = fy * fy * (3.0 - 2.0 * fy);
    let h = |gx: i32, gy: i32| -> f32 {
        let key = (gx as u32).wrapping_mul(73_856_093) ^ (gy as u32).wrapping_mul(19_349_663);
        (hash(seed, key, 0x4C45_4146) as f32) / (u32::MAX as f32)
    };
    let a = h(ix, iy);
    let b = h(ix + 1, iy);
    let c = h(ix, iy + 1);
    let d = h(ix + 1, iy + 1);
    let ab = a + (b - a) * wx;
    let cd = c + (d - c) * wx;
    ab + (cd - ab) * wy
}

/// Evaluate silhouette coverage, venation relief height, vein mask and relative
/// margin position at `(u, v)` in `[0, 1]²` (`v = 0` petiole base, `v = 1` tip).
fn sample_botanical(shape: LeafShape, u: f32, v: f32, aa: f32) -> Sample {
    let x = (u - 0.5) * 2.0; // -1..1
    let ax = x.abs();

    match shape {
        LeafShape::Ovate | LeafShape::Lanceolate | LeafShape::Serrated | LeafShape::Lobed => {
            let v_pet = match shape {
                LeafShape::Lobed => 0.11,
                LeafShape::Lanceolate => 0.075,
                _ => 0.085,
            };
            let t = ((v - (v_pet - 0.02)) / (0.985 - (v_pet - 0.02))).clamp(0.0, 1.0);

            let w_blade = if v < v_pet - 0.02 || v > 0.99 {
                0.0
            } else {
                match shape {
                    LeafShape::Ovate => {
                        0.85 * t.powf(0.42) * (1.0 - t).powf(0.76) * 2.14
                            + 0.012 * (t * 16.0).sin() * (1.0 - t)
                    }
                    LeafShape::Lanceolate => {
                        0.48 * t.powf(0.48) * (1.0 - t).powf(0.92) * 2.32
                    }
                    LeafShape::Serrated => {
                        let base_w = 0.80 * t.powf(0.45) * (1.0 - t).powf(0.74) * 2.12;
                        let n_teeth = 13.0;
                        let ph = t * n_teeth;
                        let fr = ph - ph.floor();
                        let tooth = if fr < 0.26 { fr / 0.26 } else { (1.0 - fr) / 0.74 };
                        let env = (t * std::f32::consts::PI).sin().powf(0.65);
                        (base_w + 0.082 * env * (tooth - 0.32)).max(0.0)
                    }
                    LeafShape::Lobed => {
                        let env = t.powf(0.55) * (1.0 - t * 0.90).powf(0.52) * 1.92;
                        let wave = (t * 4.5 * std::f32::consts::TAU - 0.85).cos();
                        let lobe = 0.52 + 0.48 * (0.5 + 0.5 * wave).powf(0.72);
                        let tip_taper = 1.0 - ((t - 0.88).max(0.0) / 0.12).powi(2);
                        (0.88 * env * lobe * tip_taper).max(0.0)
                    }
                    _ => 0.0,
                }
            };

            let w_pet = if v <= v_pet + 0.04 {
                0.028 * (1.0 - 0.25 * (v / (v_pet + 0.04)).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let half_w = w_blade.max(w_pet);
            let cov = smoothstep(half_w + aa, (half_w - aa).max(0.0), ax)
                * smoothstep(1.0, 0.985, v);

            // Central midrib tapering from petiole to apex.
            let mid_w = (0.032 * (1.0 - 0.74 * t)).max(0.007);
            let midrib = ((1.0 - (ax / mid_w).powi(2)).max(0.0)).sqrt() * (1.0 - 0.45 * t);

            // Secondary lateral veins sweeping outward & forward from the midrib.
            let (vein_freq, sweep) = match shape {
                LeafShape::Lobed => (4.5, 0.16),
                LeafShape::Serrated => (13.0, 0.19),
                LeafShape::Lanceolate => (10.0, 0.28),
                _ => (7.5, 0.22),
            };
            let rel_x = (ax / half_w.max(0.06)).clamp(0.0, 1.2);
            let v_curve = t - sweep * rel_x.powf(1.25);
            let lat_phase = (v_curve * vein_freq * std::f32::consts::TAU).cos();
            let lat_sharp = ((0.5 + 0.5 * lat_phase).powf(10.0))
                * (1.0 - 0.65 * rel_x).clamp(0.0, 1.0)
                * smoothstep(0.01, 0.06, ax)
                * smoothstep(0.02, 0.08, t)
                * smoothstep(0.98, 0.88, t);

            // Fine tertiary veinlet pillowing between secondary veins.
            let pillow = (0.5 - 0.5 * lat_phase) * 0.12 * (1.0 - rel_x).clamp(0.0, 1.0);
            let vein = (midrib + lat_sharp * 0.72).clamp(0.0, 1.0);
            let height = (midrib * 0.95 + lat_sharp * 0.52 + pillow) * cov.max(0.15);
            Sample { cov, height, vein, edge: rel_x.clamp(0.0, 1.0) }
        }

        LeafShape::Compound => {
            // Central slender rachis + 3 opposite leaflet pairs + 1 terminal leaflet.
            let rachis_w = if v <= 0.82 { 0.020 * (1.0 - 0.45 * v) } else { 0.0 };
            let mut cov = if rachis_w > 0.0 {
                smoothstep(rachis_w + aa, (rachis_w - aa).max(0.0), ax)
            } else {
                0.0
            };
            let mut height = if ax < rachis_w * 1.4 && v <= 0.82 {
                ((1.0 - (ax / rachis_w.max(0.006)).powi(2)).max(0.0)).sqrt() * 0.85
            } else {
                0.0
            };
            let mut vein = height;
            let mut edge = 0.5f32;

            // Lateral leaflet pairs (symmetric left/right using `ax`).
            let nodes = [(0.16f32, 0.48f32, 0.92f32), (0.41, 0.54, 0.88), (0.64, 0.44, 0.80)];
            for &(v0, len_l, ang) in &nodes {
                let (sa, ca) = ang.sin_cos(); // dir = (sa, ca) in (ax, v)
                let dx = ax - 0.012;
                let dv = v - v0;
                let s_along = dx * sa + dv * ca;
                let d_perp = (dx * ca - dv * sa).abs();
                let sr = s_along / len_l;
                if (0.0..=1.02).contains(&sr) {
                    let st = ((sr - 0.06) / 0.94).clamp(0.0, 1.0);
                    let w_lf = if sr < 0.07 {
                        0.015
                    } else {
                        0.155 * st.powf(0.45) * (1.0 - st).powf(0.78) * 2.15
                            + 0.012 * (st * 9.0 * std::f32::consts::TAU).cos() * (1.0 - st)
                    };
                    let lf_cov = smoothstep(w_lf + aa, (w_lf - aa).max(0.0), d_perp);
                    if lf_cov > 0.0 {
                        let mid = ((1.0 - (d_perp / 0.018).powi(2)).max(0.0)).sqrt() * (1.0 - 0.5 * st);
                        let rel = (d_perp / w_lf.max(0.02)).clamp(0.0, 1.0);
                        let sub_v = ((0.5 + 0.5 * ((st - 0.20 * rel) * 6.0 * std::f32::consts::TAU).cos()).powf(8.0))
                            * (1.0 - 0.6 * rel);
                        cov = cov.max(lf_cov);
                        vein = vein.max((mid + sub_v * 0.55).clamp(0.0, 1.0));
                        height = height.max((mid * 0.78 + sub_v * 0.36 + (1.0 - rel) * 0.12) * lf_cov);
                        edge = rel;
                    }
                }
            }

            // Terminal leaflet along `(ax, v)` from `v = 0.74..0.99`.
            if v >= 0.74 && v <= 0.99 {
                let sr = (v - 0.74) / 0.245;
                let st = ((sr - 0.06) / 0.94).clamp(0.0, 1.0);
                let w_lf = if sr < 0.07 {
                    0.015
                } else {
                    0.165 * st.powf(0.45) * (1.0 - st).powf(0.78) * 2.15
                };
                let lf_cov = smoothstep(w_lf + aa, (w_lf - aa).max(0.0), ax);
                if lf_cov > 0.0 {
                    let mid = ((1.0 - (ax / 0.018).powi(2)).max(0.0)).sqrt() * (1.0 - 0.5 * st);
                    let rel = (ax / w_lf.max(0.02)).clamp(0.0, 1.0);
                    let sub_v = ((0.5 + 0.5 * ((st - 0.20 * rel) * 6.0 * std::f32::consts::TAU).cos()).powf(8.0))
                        * (1.0 - 0.6 * rel);
                    cov = cov.max(lf_cov);
                    vein = vein.max((mid + sub_v * 0.55).clamp(0.0, 1.0));
                    height = height.max((mid * 0.78 + sub_v * 0.36 + (1.0 - rel) * 0.12) * lf_cov);
                    edge = rel;
                }
            }
            Sample { cov, height, vein, edge }
        }

        LeafShape::Needle => {
            // Conifer shoot: central woody stem + staggered bilateral individual needles.
            let stem_w = if v <= 0.89 { 0.022 * (1.0 - 0.45 * v) } else { 0.0 };
            let mut cov = if stem_w > 0.0 {
                smoothstep(stem_w + aa, (stem_w - aa).max(0.0), ax)
            } else {
                0.0
            };
            let mut height = if ax < stem_w * 1.3 && v <= 0.89 {
                ((1.0 - (ax / stem_w.max(0.006)).powi(2)).max(0.0)).sqrt() * 0.90
            } else {
                0.0
            };
            let mut vein = height * 0.8;
            let mut edge = 0.2f32;

            let side_stagger = if x >= 0.0 { 0.0f32 } else { 0.024 };
            for j in 0..13 {
                let jf = j as f32 / 12.0;
                let v0 = 0.05 + jf * 0.79 + side_stagger * (1.0 - jf * 0.4);
                let ang = 0.74 - jf * 0.28; // steeper near shoot tip
                let (sa, ca) = ang.sin_cos();
                let env = (0.55 + 0.45 * (jf * std::f32::consts::PI).sin()) * (1.0 - 0.32 * jf);
                let n_len = 0.58 * env;
                let dx = ax - 0.008;
                let dv = v - v0;
                let s_along = dx * sa + dv * ca;
                let d_perp = (dx * ca - dv * sa).abs();
                let sr = s_along / n_len.max(0.05);
                if (0.0..=1.0).contains(&sr) {
                    let nw = 0.019 * (1.0 - 0.62 * sr * sr);
                    let n_cov = smoothstep(nw + aa * 0.85, (nw - aa * 0.85).max(0.0), d_perp);
                    if n_cov > 0.0 {
                        let ridge = ((1.0 - (d_perp / (nw + aa)).powi(2)).max(0.0)).sqrt();
                        cov = cov.max(n_cov);
                        height = height.max(ridge * 0.85 * n_cov);
                        vein = vein.max(ridge * 0.55);
                        edge = sr;
                    }
                }
            }
            // Terminal needle tuft fanning at shoot apex (`v = 0.85..0.99`).
            for &ang in &[0.0f32, 0.20, 0.38] {
                let (sa, ca) = ang.sin_cos();
                let dv = v - 0.85;
                let s_along = ax * sa + dv * ca;
                let d_perp = (ax * ca - dv * sa).abs();
                let sr = s_along / 0.135;
                if (0.0..=1.0).contains(&sr) {
                    let nw = 0.017 * (1.0 - 0.65 * sr * sr);
                    let n_cov = smoothstep(nw + aa * 0.85, (nw - aa * 0.85).max(0.0), d_perp);
                    if n_cov > 0.0 {
                        let ridge = ((1.0 - (d_perp / (nw + aa)).powi(2)).max(0.0)).sqrt();
                        cov = cov.max(n_cov);
                        height = height.max(ridge * 0.85 * n_cov);
                        vein = vein.max(ridge * 0.55);
                        edge = sr;
                    }
                }
            }
            Sample { cov, height, vein, edge }
        }

        LeafShape::Frond => {
            // Pinnate fern / palm frond with 9 pairs of tapering falcate pinnae.
            let rachis_w = if v <= 0.95 { 0.020 * (1.0 - 0.65 * v) } else { 0.0 };
            let mut cov = if rachis_w > 0.0 {
                smoothstep(rachis_w + aa, (rachis_w - aa).max(0.0), ax)
            } else {
                0.0
            };
            let mut height = if ax < rachis_w * 1.4 && v <= 0.95 {
                ((1.0 - (ax / rachis_w.max(0.005)).powi(2)).max(0.0)).sqrt() * 0.88
            } else {
                0.0
            };
            let mut vein = height;
            let mut edge = 0.4f32;

            for j in 0..9 {
                let jf = j as f32 / 8.0;
                let v0 = 0.08 + jf * 0.80;
                let ang = 1.08 - jf * 0.36;
                let (sa, ca) = ang.sin_cos();
                let p_len = 0.72 * (1.0 - 0.72 * jf * jf) * (0.78 + 0.22 * (jf * std::f32::consts::PI).sin());
                let dx = ax - 0.010;
                let dv = v - v0;
                let s_along = dx * sa + dv * ca;
                let sr = s_along / p_len.max(0.06);
                // Slight forward falcate curve on each pinna.
                let d_perp = (dx * ca - dv * sa - 0.035 * sr * sr).abs();
                if (0.0..=1.0).contains(&sr) {
                    let pw = 0.046 * (1.0 - 0.45 * jf) * (1.0 - sr.powf(1.5));
                    let p_cov = smoothstep(pw + aa, (pw - aa).max(0.0), d_perp);
                    if p_cov > 0.0 {
                        let mid = ((1.0 - (d_perp / 0.014).powi(2)).max(0.0)).sqrt() * (1.0 - 0.5 * sr);
                        cov = cov.max(p_cov);
                        vein = vein.max(mid * 0.8);
                        height = height.max((mid * 0.65 + (1.0 - d_perp / pw.max(0.01)) * 0.22) * p_cov);
                        edge = sr;
                    }
                }
            }
            Sample { cov, height, vein, edge }
        }

        LeafShape::Scale => {
            // Cupressaceous imbricate scale-foliage spray (cedar / cypress).
            let mut cov = 0.0f32;
            let mut height = 0.0f32;
            let mut vein = 0.0f32;
            let mut edge = 0.3f32;

            // Central branchlet + 4 pairs of lateral scale-shoots.
            let shoots: &[(f32, f32, f32, f32)] = &[
                (0.0, 0.02, 0.95, 0.0),
                (0.01, 0.14, 0.58, 0.68),
                (0.01, 0.34, 0.54, 0.62),
                (0.01, 0.54, 0.44, 0.56),
                (0.01, 0.72, 0.30, 0.48),
            ];
            for &(x0, v0, s_len, ang) in shoots {
                let (sa, ca) = ang.sin_cos();
                let dx = ax - x0;
                let dv = v - v0;
                let s_along = dx * sa + dv * ca;
                let d_perp = (dx * ca - dv * sa).abs();
                let sr = s_along / s_len;
                if (0.0..=1.0).contains(&sr) {
                    let scallop = (s_along * 46.0).sin().abs();
                    let sw = (0.036 + 0.016 * scallop) * (1.0 - 0.55 * sr * sr);
                    let s_cov = smoothstep(sw + aa, (sw - aa).max(0.0), d_perp);
                    if s_cov > 0.0 {
                        let scale_bump = (0.5 + 0.5 * (s_along * 46.0).cos())
                            * ((1.0 - (d_perp / (sw + aa)).powi(2)).max(0.0)).sqrt();
                        cov = cov.max(s_cov);
                        height = height.max(scale_bump * 0.75 * s_cov);
                        vein = vein.max(scale_bump * 0.5);
                        edge = sr;
                    }
                }
            }
            Sample { cov, height, vein, edge }
        }
    }
}

/// Synthesize a deterministic `256×256` RGBA `Baked` texture pack (albedo +
/// alpha cutout, tangent-space venation normal map, and cuticle ORM) for a
/// botanical leaf / needle / frond recipe.
pub fn bake_foliage(r: &LeafRecipe, evergreen: bool, seed: u32) -> Baked {
    let size = LEAF_TEX_SIZE as usize;
    let total = size * size;
    let shape = r.resolved_shape(evergreen);
    let aa = 2.4 / size as f32;

    let mut samples = Vec::with_capacity(total);
    for py in 0..size {
        let v = (py as f32 + 0.5) / size as f32;
        for px in 0..size {
            let u = (px as f32 + 0.5) / size as f32;
            samples.push(sample_botanical(shape, u, v, aa));
        }
    }

    let mut albedo = vec![0u8; total * 4];
    let mut normal = vec![0u8; total * 4];
    let mut orm = vec![0u8; total * 4];

    for py in 0..size {
        let v = (py as f32 + 0.5) / size as f32;
        for px in 0..size {
            let u = (px as f32 + 0.5) / size as f32;
            let idx = py * size + px;
            let s = samples[idx];
            let p4 = idx * 4;

            // Chlorophyll base→tip gradient + vascular vein lift + cellular micro-variation.
            let mottle = cell_noise(u, v, 14.0, seed) * 0.08
                + cell_noise(u, v, 34.0, seed.wrapping_add(17)) * 0.04
                - 0.06;
            let grad = (v * 0.78 + s.edge * 0.22).clamp(0.0, 1.0);
            let mut cr = r.color[0] + (r.color_tip[0] - r.color[0]) * grad;
            let mut cg = r.color[1] + (r.color_tip[1] - r.color[1]) * grad;
            let mut cb = r.color[2] + (r.color_tip[2] - r.color[2]) * grad;

            // Vascular veins carry lighter yellow-green translucency; margins warm subtly.
            cr += s.vein * 0.075 + s.edge.powi(3) * 0.035 + mottle * 0.85;
            cg += s.vein * 0.095 + mottle;
            cb += s.vein * 0.025 + mottle * 0.45;

            // Write edge-matched RGB even on `alpha = 0` texels so bilinear
            // filtering never bleeds black halos along cutout borders.
            albedo[p4] = (cr.clamp(0.0, 1.0) * 255.0).round() as u8;
            albedo[p4 + 1] = (cg.clamp(0.0, 1.0) * 255.0).round() as u8;
            albedo[p4 + 2] = (cb.clamp(0.0, 1.0) * 255.0).round() as u8;
            albedo[p4 + 3] = (s.cov.clamp(0.0, 1.0) * 255.0).round() as u8;

            // Tangent-space normal map from central differences of `height`.
            if s.cov > 0.02 {
                let xm = if px > 0 { px - 1 } else { 0 };
                let xp = if px + 1 < size { px + 1 } else { size - 1 };
                let ym = if py > 0 { py - 1 } else { 0 };
                let yp = if py + 1 < size { py + 1 } else { size - 1 };
                let dh_du = (samples[py * size + xp].height - samples[py * size + xm].height) * 2.9;
                let dh_dv = (samples[yp * size + px].height - samples[ym * size + px].height) * 2.9;
                let n = norm([-dh_du, dh_dv, 1.0]);
                normal[p4] = ((n[0] * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                normal[p4 + 1] = ((n[1] * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                normal[p4 + 2] = ((n[2] * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                normal[p4 + 3] = 255;
            } else {
                normal[p4] = 128;
                normal[p4 + 1] = 128;
                normal[p4 + 2] = 255;
                normal[p4 + 3] = 255;
            }

            // ORM: R = Occlusion (vein/petiole creases), G = Roughness (0.38..0.68), B = Metallic (0).
            let base_occ = 0.82 + 0.18 * smoothstep(0.0, 0.25, v);
            let vein_occ = 1.0 - 0.14 * s.vein;
            let occ = (base_occ * vein_occ).clamp(0.70, 1.0);
            let waxy_base = if matches!(shape, LeafShape::Needle | LeafShape::Scale) { 0.38 } else { 0.42 };
            let rough = (waxy_base + 0.16 * s.vein + 0.08 * s.edge + (mottle + 0.06) * 0.25).clamp(0.38, 0.68);
            orm[p4] = (occ * 255.0).round() as u8;
            orm[p4 + 1] = (rough * 255.0).round() as u8;
            orm[p4 + 2] = 0;
            orm[p4 + 3] = 255;
        }
    }

    Baked { size: LEAF_TEX_SIZE, albedo, normal, orm }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(key: u32, count: u32) -> LeafSite {
        LeafSite {
            key,
            branch: 0xB0B,
            wind: [0.5, 0.8],
            phase: 0.25,
            position: [0.0, 2.0, 0.0],
            direction: [0.0, 1.0, 0.0],
            sway: 0.3,
            count,
        }
    }

    #[test]
    fn a_site_grows_its_leaves_and_thins_by_detail() {
        let sites = vec![site(11, 8)];
        let r = LeafRecipe::default();
        let full = leaves(&sites, &r, 1.0, 3);
        assert_eq!(full.positions.len(), 8 * VERTS_PER_LEAF);
        assert_eq!(full.indices.len(), 8 * INDICES_PER_LEAF);
        let half = leaves(&sites, &r, 0.5, 3);
        assert_eq!(half.positions.len(), 4 * VERTS_PER_LEAF);
        let tiny = leaves(&sites, &r, 0.05, 3);
        assert_eq!(tiny.positions.len(), VERTS_PER_LEAF, "never below one leaf per site");
        // Wind: leaf alpha carries site sway + leaf sway.
        assert!((full.colors[0][3] - (1.0 - 0.55)).abs() < 1e-5);
        assert_eq!(leaves(&sites, &r, 1.0, 3).positions, full.positions, "same seed, same crown");
    }

    #[test]
    fn thinning_keeps_the_leaves_it_keeps() {
        // A coarser LOD drops leaves; it does not grow a different cluster.
        let sites = vec![site(11, 8)];
        let r = LeafRecipe::default();
        let full = leaves(&sites, &r, 1.0, 3);
        let half = leaves(&sites, &r, 0.5, 3);
        assert_eq!(half.positions, full.positions[..half.positions.len()].to_vec());
    }

    #[test]
    fn a_bare_twig_grows_nothing() {
        let r = LeafRecipe::default();
        assert!(leaves(&[site(11, 0)], &r, 1.0, 3).positions.is_empty());
        assert_eq!(leaves(&[site(11, 0), site(12, 3)], &r, 1.0, 3).positions.len(), 3 * VERTS_PER_LEAF);
    }

    #[test]
    fn leaves_turn_towards_autumn_and_keep_their_gradient() {
        let r = LeafRecipe::default();
        assert_eq!(r.turned(0.0).color, r.color);
        let gold = r.turned(1.0);
        assert!(gold.color[0] > r.color[0] && gold.color[1] > r.color[1], "autumn is warmer");
        assert!(gold.color_tip[0] >= gold.color[0], "the tip stays the brighter end");
        let half = r.turned(0.5);
        assert!(half.color[0] > r.color[0] && half.color[0] < gold.color[0]);
        // The turn is colour only: the same leaves, in the same places.
        let a = leaves(&[site(11, 6)], &r, 1.0, 3);
        let b = leaves(&[site(11, 6)], &gold, 1.0, 3);
        assert_eq!(a.positions, b.positions);
        assert_ne!(a.colors, b.colors);
    }

    #[test]
    fn a_clusters_leaves_are_its_own() {
        let r = LeafRecipe::default();
        let a = leaves(&[site(11, 6)], &r, 1.0, 3);
        let b = leaves(&[site(12, 6)], &r, 1.0, 3);
        assert_ne!(a.positions, b.positions);
        let pair = leaves(&[site(12, 6), site(11, 6)], &r, 1.0, 3);
        assert_eq!(pair.positions[..b.positions.len()].to_vec(), b.positions);
        assert_eq!(pair.positions[b.positions.len()..].to_vec(), a.positions);
    }

    #[test]
    fn botanical_shapes_bake_alpha_cutouts_venation_normals_and_cuticle_orm() {
        for shape in ["ovate", "lanceolate", "serrated", "lobed", "compound", "needle", "frond", "scale"] {
            let r = LeafRecipe { shape: shape.into(), ..Default::default() };
            let baked = bake_foliage(&r, shape == "needle" || shape == "scale", 42);
            assert_eq!(baked.size, 256, "{shape}: size");
            assert_eq!(baked.albedo.len(), 256 * 256 * 4);
            assert_eq!(baked.normal.len(), 256 * 256 * 4);
            assert_eq!(baked.orm.len(), 256 * 256 * 4);

            let opaque = baked.albedo.chunks_exact(4).filter(|p| p[3] >= 250).count();
            let cutout = baked.albedo.chunks_exact(4).filter(|p| p[3] < 250).count();
            let fully_clear = baked.albedo.chunks_exact(4).filter(|p| p[3] == 0).count();
            assert!(opaque > 4_000, "{shape}: too few opaque blade pixels ({opaque})");
            assert!(cutout > 10_000 && fully_clear > 8_000, "{shape}: missing alpha cutout ({cutout})");

            let relieved = baked
                .normal
                .chunks_exact(4)
                .filter(|n| (n[0] as i32 - 128).abs() > 2 || (n[1] as i32 - 128).abs() > 2)
                .count();
            assert!(relieved > 1_500, "{shape}: normal map is flat ({relieved} relieved pixels)");

            for orm in baked.orm.chunks_exact(4) {
                // Roughness stays inside waxy cuticle range 0.38..0.68 (~97..173).
                assert!((95..=175).contains(&orm[1]), "{shape}: ORM roughness {} outside cuticle range", orm[1]);
                assert_eq!(orm[2], 0, "{shape}: leaves are non-metallic");
            }
            assert_eq!(baked.albedo, bake_foliage(&r, shape == "needle" || shape == "scale", 42).albedo);
        }
    }

    #[test]
    fn leaf_recipe_omits_empty_shape_and_auto_resolves_botanical_silhouettes() {
        let def = LeafRecipe::default();
        let val = serde_json::to_value(&def).unwrap();
        assert!(val.get("shape").is_none(), "default empty shape must be skipped on serialize");

        let oak_like = LeafRecipe { length: 0.22, width: 0.14, spread: 65.0, ..Default::default() };
        assert_eq!(oak_like.resolved_shape(false), LeafShape::Lobed);
        let conifer_like = LeafRecipe { length: 0.10, width: 0.02, ..Default::default() };
        assert_eq!(conifer_like.resolved_shape(true), LeafShape::Needle);
        let willow_like = LeafRecipe { length: 0.16, width: 0.05, ..Default::default() };
        assert_eq!(willow_like.resolved_shape(false), LeafShape::Lanceolate);
    }
}
