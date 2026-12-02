//! Building models: carve every part, bake every material, compute multi-part
//! contact ambient occlusion and directional weathering, and resolve raycast sockets.
//!
//! This is the join between the [format](infinite_manifest::model) an agent
//! writes (or a Weft program computes) and the geometry a machine draws. It
//! is deliberately the *only* place that decides defaults, so a model made
//! by any route — hand-written JSON, a Weft program, a generator — comes out
//! PBR-complete: base color, normal, metallic, roughness, occlusion.

pub use infinite_manifest::model::Finish;
use infinite_manifest::model::{Model, PartMaterial};

use crate::texture::Baked;
use crate::{MeshData, MeshOptions, UvMode};

/// One carved, textured part.
pub struct BuiltPart {
    pub name: String,
    pub mesh: MeshData,
    /// The baked PBR set. `None` only when the part declared neither recipe nor preset.
    pub baked: Option<Baked>,
    pub color: [f32; 4],
    pub emissive: f32,
    /// Render both faces: leaves, cloth, thin cards. Solid parts are false.
    pub double_sided: bool,
    /// The physical finish (preset already resolved): gloss, cloth, glass…
    pub finish: Finish,
}

/// A finished model: named parts, each with geometry and materials.
pub struct Built {
    pub name: String,
    pub parts: Vec<BuiltPart>,
}

impl Built {
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.indices.len() / 3).sum()
    }
    pub fn vertices(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.positions.len()).sum()
    }
    /// World bounds over every part (for framing a camera).
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for part in &self.parts {
            for p in &part.mesh.positions {
                for c in 0..3 {
                    min[c] = min[c].min(p[c]);
                    max[c] = max[c].max(p[c]);
                }
            }
        }
        if min[0] > max[0] {
            return ([0.0; 3], [1.0; 3]);
        }
        (min, max)
    }
}

/// Carve + bake a model, including preset synthesis, multi-part contact AO,
/// and directional `moss` / `grime` vertex shading.
pub fn build(model: &Model) -> Result<Built, String> {
    model.validate()?;
    let parts: Vec<BuiltPart> = model
        .resolve()?
        .into_iter()
        .map(|rp| {
            let m: &PartMaterial = &rp.material;
            let mut finish = m.finish.resolved();
            let crease_deg = finish.crease_angle.unwrap_or(crate::DEFAULT_CREASE_DEG);
            let uv_scale = if (m.uv_scale - 0.5).abs() < 1e-6
                && m.texture.is_none()
                && !m.finish.preset.is_empty()
            {
                1.35
            } else if m.uv_scale > 0.0 {
                m.uv_scale
            } else {
                0.5
            };
            let mesh = mesh_components(
                &rp.shape,
                MeshOptions {
                    resolution: m.resolution,
                    uv: UvMode::parse(&m.uv),
                    uv_scale,
                },
                crease_deg,
            );
            let baked = m
                .texture
                .as_ref()
                .map(crate::texture::bake)
                .or_else(|| m.finish.preset_texture().as_ref().map(crate::texture::bake));
            if let Some(ms) = finish.moss.filter(|v| *v > 0.15) {
                if let Some(r) = &mut finish.roughness {
                    *r = (*r + ms.clamp(0.0, 1.0) * (0.92 - *r).max(0.0)).clamp(0.0, 1.0);
                }
            }
            BuiltPart {
                name: rp.name,
                mesh,
                baked,
                color: m.color,
                emissive: m.emissive,
                double_sided: false,
                finish,
            }
        })
        .collect();

    let mut built = Built {
        name: model.name.clone(),
        parts,
    };
    bake_multipart_ao_and_weathering(&mut built);
    Ok(built)
}

/// Resolve declarative [`Model::sockets`] against `built` (explicit `at` points
/// or raycasts `"top"`, `"bottom"`, `"front"`, `"back"`, `"left"`, `"right"`).
pub fn compute_sockets(model: &Model, built: &Built) -> Vec<([f32; 3], String)> {
    if model.sockets.is_empty() {
        return Vec::new();
    }
    let (bmin, bmax) = built.bounds();
    let center = [
        0.5 * (bmin[0] + bmax[0]),
        0.5 * (bmin[1] + bmax[1]),
        0.5 * (bmin[2] + bmax[2]),
    ];
    let diag = len3(sub3(bmax, bmin)).max(0.1);
    let pad = diag * 0.5;
    let bvh = TriBvh::from_built(built, true);

    model
        .sockets
        .iter()
        .map(|s| {
            if s.ray.is_empty() {
                return (s.at, s.name.clone());
            }
            let (orig, dir, fallback, post_offset) = match s.ray.as_str() {
                "top" => (
                    [center[0] + s.at[0], bmax[1] + pad, center[2] + s.at[2]],
                    [0.0, -1.0, 0.0],
                    [center[0] + s.at[0], bmax[1], center[2] + s.at[2]],
                    [0.0, s.at[1], 0.0],
                ),
                "bottom" => (
                    [center[0] + s.at[0], bmin[1] - pad, center[2] + s.at[2]],
                    [0.0, 1.0, 0.0],
                    [center[0] + s.at[0], bmin[1], center[2] + s.at[2]],
                    [0.0, s.at[1], 0.0],
                ),
                "front" => (
                    [center[0] + s.at[0], center[1] + s.at[1], bmax[2] + pad],
                    [0.0, 0.0, -1.0],
                    [center[0] + s.at[0], center[1] + s.at[1], bmax[2]],
                    [0.0, 0.0, s.at[2]],
                ),
                "back" => (
                    [center[0] + s.at[0], center[1] + s.at[1], bmin[2] - pad],
                    [0.0, 0.0, 1.0],
                    [center[0] + s.at[0], center[1] + s.at[1], bmin[2]],
                    [0.0, 0.0, s.at[2]],
                ),
                "right" => (
                    [bmax[0] + pad, center[1] + s.at[1], center[2] + s.at[2]],
                    [-1.0, 0.0, 0.0],
                    [bmax[0], center[1] + s.at[1], center[2] + s.at[2]],
                    [s.at[0], 0.0, 0.0],
                ),
                "left" => (
                    [bmin[0] - pad, center[1] + s.at[1], center[2] + s.at[2]],
                    [1.0, 0.0, 0.0],
                    [bmin[0], center[1] + s.at[1], center[2] + s.at[2]],
                    [s.at[0], 0.0, 0.0],
                ),
                _ => return (s.at, s.name.clone()),
            };
            let hit = bvh
                .closest_hit(orig, dir, 0.0, diag * 2.5)
                .map(|t| [orig[0] + dir[0] * t, orig[1] + dir[1] * t, orig[2] + dir[2] * t])
                .unwrap_or(fallback);
            (
                [
                    hit[0] + post_offset[0],
                    hit[1] + post_offset[1],
                    hit[2] + post_offset[2],
                ],
                s.name.clone(),
            )
        })
        .collect()
}

/// Bake 12-ray hemisphere multi-part contact AO + curvature wear + directional
/// `moss` / `grime` into `mesh.colors` clamped strictly to `[0.0, 1.0]`.
fn bake_multipart_ao_and_weathering(built: &mut Built) {
    let (bmin, bmax) = built.bounds();
    let diag = len3(sub3(bmax, bmin));
    if !diag.is_finite() || diag < 1e-5 {
        return;
    }
    let bvh = TriBvh::from_built(built, false);
    let max_dist = (diag * 0.25).max(1e-3);
    let eps = (diag * 1.5e-3).max(1e-4);

    // 12 stratified Fibonacci hemisphere directions (elevation >= ~17° above tangent plane).
    let local_dirs: [[f32; 3]; 12] = {
        let mut arr = [[0.0f32; 3]; 12];
        let golden = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
        for (i, slot) in arr.iter_mut().enumerate() {
            let y = 0.30 + 0.68 * ((i as f32 + 0.5) / 12.0);
            let r = (1.0 - y * y).max(0.0).sqrt();
            let phi = i as f32 * golden;
            *slot = [r * phi.cos(), y, r * phi.sin()];
        }
        arr
    };

    for part in &mut built.parts {
        let is_emissive = part.emissive >= 0.8;
        let is_glass = part.finish.transmission.unwrap_or(0.0) > 0.5;
        let wear_w = part.finish.weathering.unwrap_or(1.0).clamp(0.0, 1.0);
        let moss_amt = part.finish.moss.unwrap_or(0.0).clamp(0.0, 1.0);
        let grime_amt = part.finish.grime.unwrap_or(0.0).clamp(0.0, 1.0);

        let n_verts = part.mesh.positions.len();
        if part.mesh.colors.len() < n_verts {
            part.mesh.colors.resize(n_verts, [1.0; 4]);
        }

        for i in 0..n_verts {
            let p = part.mesh.positions[i];
            let n = part
                .mesh
                .normals
                .get(i)
                .copied()
                .map(norm3)
                .unwrap_or([0.0, 1.0, 0.0]);
            let raw_c = part.mesh.colors[i][0].clamp(0.0, 1.0);
            let alpha = part.mesh.colors[i][3].clamp(0.0, 1.0);

            let occl = if is_emissive || is_glass || bvh.nodes.is_empty() {
                0.0
            } else {
                let (t1, t2) = tangent_basis(n);
                let spin = pos_hash(p, 0xA341) * std::f32::consts::TAU;
                let (ss, cs) = spin.sin_cos();
                let u_ax = [t1[0] * cs + t2[0] * ss, t1[1] * cs + t2[1] * ss, t1[2] * cs + t2[2] * ss];
                let v_ax = [-t1[0] * ss + t2[0] * cs, -t1[1] * ss + t2[1] * cs, -t1[2] * ss + t2[2] * cs];
                let orig = [p[0] + n[0] * eps, p[1] + n[1] * eps, p[2] + n[2] * eps];
                let mut hit_acc = 0.0f32;
                for ld in &local_dirs {
                    let dir = [
                        u_ax[0] * ld[0] + n[0] * ld[1] + v_ax[0] * ld[2],
                        u_ax[1] * ld[0] + n[1] * ld[1] + v_ax[1] * ld[2],
                        u_ax[2] * ld[0] + n[2] * ld[1] + v_ax[2] * ld[2],
                    ];
                    if let Some(t) = bvh.any_hit_dist(orig, dir, eps * 0.5, max_dist) {
                        hit_acc += (1.0 - t / max_dist).clamp(0.0, 1.0);
                    }
                }
                (hit_acc / 12.0).clamp(0.0, 1.0)
            };

            let ao = (1.0 - 0.72 * occl).clamp(0.24, 1.0);
            let wear_shade = (1.0 - wear_w * (1.0 - raw_c)).clamp(0.0, 1.0);
            let base_shade = (wear_shade * ao).clamp(0.0, 1.0);
            let mut rgb = [base_shade, base_shade, base_shade];

            if grime_amt > 0.0 {
                let cavity = ((1.0 - raw_c).max(0.0) * 2.2 + occl).clamp(0.0, 1.0);
                let g = (grime_amt * (0.25 + 0.75 * cavity) * 0.8).clamp(0.0, 0.85);
                let soot = [0.20, 0.17, 0.14];
                for c in 0..3 {
                    rgb[c] = rgb[c] * (1.0 - g) + soot[c] * base_shade * g;
                }
            }

            if moss_amt > 0.0 && n[1] > 0.35 {
                let up = ((n[1] - 0.35) / 0.65).clamp(0.0, 1.0);
                let patch = 0.68 + 0.32 * pos_hash(p, 0x55CC);
                let m = (moss_amt * up * patch).clamp(0.0, 0.92);
                let moss_rgb = [0.28, 0.46, 0.20];
                for c in 0..3 {
                    rgb[c] = rgb[c] * (1.0 - m) + moss_rgb[c] * ao * m;
                }
            }

            part.mesh.colors[i] = [
                rgb[0].clamp(0.0, 1.0),
                rgb[1].clamp(0.0, 1.0),
                rgb[2].clamp(0.0, 1.0),
                alpha,
            ];
        }
    }
}

fn pos_hash(p: [f32; 3], seed: u64) -> f32 {
    let qx = (p[0] * 4096.0).round() as i64 as u64;
    let qy = (p[1] * 4096.0).round() as i64 as u64;
    let qz = (p[2] * 4096.0).round() as i64 as u64;
    let mut h = qx
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(qy.wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add(qz.wrapping_mul(0x1656_67B1_9E37_79F9))
        .wrapping_add(seed);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    ((h & 0xFF_FFFF) as f32) / (0xFF_FFFF as f32)
}

fn tangent_basis(n: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let up = if n[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let t1 = norm3(cross3(up, n));
    let t2 = cross3(n, t1);
    (t1, t2)
}

#[derive(Clone, Copy)]
struct TriPrim {
    p0: [f32; 3],
    e1: [f32; 3],
    e2: [f32; 3],
    bmin: [f32; 3],
    bmax: [f32; 3],
    centroid: [f32; 3],
}

#[derive(Clone, Copy)]
struct BvhNode {
    bmin: [f32; 3],
    bmax: [f32; 3],
    /// When `count > 0`, `start..start+count` indexes `tris`; otherwise `start` is left child
    /// and `right` is right child.
    start: u32,
    right: u32,
    count: u32,
}

struct TriBvh {
    tris: Vec<TriPrim>,
    nodes: Vec<BvhNode>,
}

impl TriBvh {
    fn from_built(built: &Built, include_glass: bool) -> Self {
        let mut tris = Vec::new();
        for part in &built.parts {
            if !include_glass && part.finish.transmission.unwrap_or(0.0) > 0.5 {
                continue;
            }
            let m = &part.mesh;
            for tri in m.indices.chunks_exact(3) {
                let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                if i0 >= m.positions.len() || i1 >= m.positions.len() || i2 >= m.positions.len() {
                    continue;
                }
                let (p0, p1, p2) = (m.positions[i0], m.positions[i1], m.positions[i2]);
                let e1 = sub3(p1, p0);
                let e2 = sub3(p2, p0);
                if len3(cross3(e1, e2)) < 1e-10 {
                    continue;
                }
                let mut bmin = p0;
                let mut bmax = p0;
                for q in [p1, p2] {
                    for c in 0..3 {
                        bmin[c] = bmin[c].min(q[c]);
                        bmax[c] = bmax[c].max(q[c]);
                    }
                }
                let centroid = [
                    (p0[0] + p1[0] + p2[0]) / 3.0,
                    (p0[1] + p1[1] + p2[1]) / 3.0,
                    (p0[2] + p1[2] + p2[2]) / 3.0,
                ];
                tris.push(TriPrim {
                    p0,
                    e1,
                    e2,
                    bmin,
                    bmax,
                    centroid,
                });
            }
        }
        let mut bvh = TriBvh {
            tris,
            nodes: Vec::new(),
        };
        if !bvh.tris.is_empty() {
            let total = bvh.tris.len();
            bvh.build_range(0, total);
        }
        bvh
    }

    fn build_range(&mut self, start: usize, end: usize) -> u32 {
        let node_idx = self.nodes.len() as u32;
        self.nodes.push(BvhNode {
            bmin: [0.0; 3],
            bmax: [0.0; 3],
            start: 0,
            right: 0,
            count: 0,
        });
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        let mut cmin = [f32::INFINITY; 3];
        let mut cmax = [f32::NEG_INFINITY; 3];
        for t in &self.tris[start..end] {
            for c in 0..3 {
                bmin[c] = bmin[c].min(t.bmin[c]);
                bmax[c] = bmax[c].max(t.bmax[c]);
                cmin[c] = cmin[c].min(t.centroid[c]);
                cmax[c] = cmax[c].max(t.centroid[c]);
            }
        }
        let count = end - start;
        if count <= 8 {
            self.nodes[node_idx as usize] = BvhNode {
                bmin,
                bmax,
                start: start as u32,
                right: 0,
                count: count as u32,
            };
            return node_idx;
        }
        let span = sub3(cmax, cmin);
        let axis = if span[0] >= span[1] && span[0] >= span[2] {
            0
        } else if span[1] >= span[2] {
            1
        } else {
            2
        };
        if span[axis] < 1e-6 {
            self.nodes[node_idx as usize] = BvhNode {
                bmin,
                bmax,
                start: start as u32,
                right: 0,
                count: count as u32,
            };
            return node_idx;
        }
        let mid = start + count / 2;
        self.tris[start..end].select_nth_unstable_by(mid - start, |a, b| {
            a.centroid[axis].total_cmp(&b.centroid[axis])
        });
        let left = self.build_range(start, mid);
        let right = self.build_range(mid, end);
        self.nodes[node_idx as usize] = BvhNode {
            bmin,
            bmax,
            start: left,
            right,
            count: 0,
        };
        node_idx
    }

    fn closest_hit(&self, orig: [f32; 3], dir: [f32; 3], tmin: f32, mut tmax: f32) -> Option<f32> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv_d = [
            1.0 / if dir[0].abs() < 1e-12 { 1e-12 } else { dir[0] },
            1.0 / if dir[1].abs() < 1e-12 { 1e-12 } else { dir[1] },
            1.0 / if dir[2].abs() < 1e-12 { 1e-12 } else { dir[2] },
        ];
        let mut hit = None;
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let n = self.nodes[stack[sp] as usize];
            if !ray_aabb(orig, inv_d, n.bmin, n.bmax, tmin, tmax) {
                continue;
            }
            if n.count > 0 {
                let s = n.start as usize;
                for tri in &self.tris[s..s + n.count as usize] {
                    if let Some(t) = ray_tri(orig, dir, tri, tmin, tmax) {
                        tmax = t;
                        hit = Some(t);
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = n.start;
                stack[sp + 1] = n.right;
                sp += 2;
            }
        }
        hit
    }

    fn any_hit_dist(&self, orig: [f32; 3], dir: [f32; 3], tmin: f32, tmax: f32) -> Option<f32> {
        self.closest_hit(orig, dir, tmin, tmax)
    }
}

fn ray_aabb(
    orig: [f32; 3],
    inv_d: [f32; 3],
    bmin: [f32; 3],
    bmax: [f32; 3],
    mut tmin: f32,
    mut tmax: f32,
) -> bool {
    for c in 0..3 {
        let t0 = (bmin[c] - orig[c]) * inv_d[c];
        let t1 = (bmax[c] - orig[c]) * inv_d[c];
        let (lo, hi) = if t0 < t1 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(lo);
        tmax = tmax.min(hi);
        if tmax < tmin {
            return false;
        }
    }
    true
}

fn ray_tri(orig: [f32; 3], dir: [f32; 3], tri: &TriPrim, tmin: f32, tmax: f32) -> Option<f32> {
    let h = cross3(dir, tri.e2);
    let a = dot3(tri.e1, h);
    if a.abs() < 1e-9 {
        return None;
    }
    let f = 1.0 / a;
    let s = sub3(orig, tri.p0);
    let u = f * dot3(s, h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross3(s, tri.e1);
    let v = f * dot3(dir, q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = f * dot3(tri.e2, q);
    if t > tmin && t < tmax {
        Some(t)
    } else {
        None
    }
}

/// Mesh a shape, splitting plain unions into their own grids first.
fn mesh_components(
    shape: &infinite_manifest::shape::Shape,
    opts: MeshOptions,
    crease_deg: f32,
) -> MeshData {
    use infinite_manifest::shape::Shape;
    let splittable = match shape {
        Shape::Group(g) => {
            (g.op == "union")
                && g.at == [0.0; 3]
                && g.rot == 0.0
                && g.rx == 0.0
                && g.rz == 0.0
                && g.parts.len() > 1
        }
        _ => false,
    };
    if !splittable {
        return crate::mesh_with_crease(shape, opts, crease_deg);
    }
    let Shape::Group(g) = shape else {
        unreachable!()
    };
    let mut out = MeshData::default();
    for part in &g.parts {
        let piece = mesh_components(part, opts, crease_deg);
        let base = out.positions.len() as u32;
        out.positions.extend(piece.positions);
        out.normals.extend(piece.normals);
        out.uvs.extend(piece.uvs);
        out.tangents.extend(piece.tangents);
        out.colors.extend(piece.colors);
        out.indices.extend(piece.indices.iter().map(|i| i + base));
    }
    out
}

/// Export a built model as one self-contained binary glTF — every part a
/// mesh, every material complete.
pub fn export_glb(built: &Built) -> Result<Vec<u8>, String> {
    let meshes: Vec<crate::gltf::SceneMesh> = built
        .parts
        .iter()
        .map(|p| crate::gltf::SceneMesh {
            name: p.name.clone(),
            mesh: &p.mesh,
            baked: p.baked.as_ref(),
            base_color: p.color,
            emissive: p.emissive,
            finish: p.finish.clone(),
            double_sided: p.double_sided,
        })
        .collect();
    let nodes: Vec<crate::gltf::SceneNode> = built
        .parts
        .iter()
        .enumerate()
        .map(|(i, p)| crate::gltf::SceneNode {
            name: p.name.clone(),
            mesh: i,
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        })
        .collect();
    crate::gltf::write_glb_scene(&meshes, &nodes)
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len3(a: [f32; 3]) -> f32 {
    dot3(a, a).sqrt()
}
fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = len3(a).max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANTERN: &str = r#"{
      "name": "lantern",
      "nodes": [
        { "prim": "box", "w": 0.4, "h": 0.5, "d": 0.4, "y": 0.6, "round": 0.06 },
        { "prim": "box", "mode": "cut", "w": 0.3, "h": 0.36, "d": 0.6, "y": 0.6 },
        { "prim": "cylinder", "mode": "add", "r": 0.05, "h": 0.3, "y": 1.0 },
        { "prim": "sphere", "part": 1, "r": 0.12, "y": 0.6 }
      ],
      "materials": [
        { "name": "iron", "texture": { "kind": "fbm", "colors": [[0.2,0.19,0.22],[0.35,0.33,0.36]],
                                        "smoothness": [0.5, 0.7], "metallic": [0.9, 1.0], "height": 0.2, "size": 64 } },
        { "name": "flame", "color": [1.0, 0.7, 0.3, 1.0], "emissive": 1.0 }
      ]
    }"#;

    #[test]
    fn a_model_builds_pbr_complete_parts_and_exports() {
        let model: Model = serde_json::from_str(LANTERN).unwrap();
        let built = build(&model).unwrap();
        assert_eq!(built.parts.len(), 2, "two materials → two parts");
        assert!(
            built.triangles() > 100,
            "geometry: {} tris",
            built.triangles()
        );

        let iron = &built.parts[0];
        let baked = iron.baked.as_ref().expect("recipe baked");
        // Smoothness (Unity spelling) inverted into roughness: 0.5→0.5, 0.7→0.3.
        let roughs: Vec<u8> = baked.orm.chunks(4).map(|p| p[1]).collect();
        let min = *roughs.iter().min().unwrap() as f32 / 255.0;
        let max = *roughs.iter().max().unwrap() as f32 / 255.0;
        assert!(
            min > 0.25 && max < 0.55,
            "smoothness → roughness band: {min}..{max}"
        );
        // Metallic band came through.
        assert!(baked.orm.chunks(4).all(|p| p[2] > 200), "metal");
        // The emissive part carries its glow.
        assert_eq!(built.parts[1].emissive, 1.0);
        // All vertex color channels are strictly clamped to [0, 1].
        for p in &built.parts {
            for c in &p.mesh.colors {
                assert!(c.iter().all(|v| (0.0..=1.0).contains(v)), "clamped color {c:?}");
            }
        }

        let glb = export_glb(&built).unwrap();
        assert_eq!(&glb[0..4], b"glTF");
        let json = String::from_utf8_lossy(&glb[20..(20 + 4000).min(glb.len())]).to_string();
        for key in [
            "baseColorTexture",
            "metallicRoughnessTexture",
            "occlusionTexture",
            "normalTexture",
            "emissiveFactor",
        ] {
            assert!(json.contains(key), "glTF declares {key}");
        }
    }

    #[test]
    fn the_smallest_legal_model_still_comes_out_textured() {
        let model: Model =
            serde_json::from_str(r#"{ "nodes": [ { "prim": "sphere", "r": 0.5 } ] }"#).unwrap();
        let built = build(&model).unwrap();
        assert_eq!(built.parts.len(), 1);
        assert!(!built.parts[0].mesh.uvs.is_empty(), "UVs regardless");
        assert!(
            !built.parts[0].mesh.tangents.is_empty(),
            "tangents regardless"
        );
        assert!(export_glb(&built).is_ok());
    }

    #[test]
    fn preset_synthesizes_baked_pbr_and_multipart_ao_darkens_contact_joints() {
        let model: Model = serde_json::from_str(
            r#"{
                "name": "walnut_pedestal",
                "nodes": [
                    { "prim": "cylinder", "part": 0, "r": 0.6, "h": 0.12, "y": 0.06, "bevel": 0.01 },
                    { "prim": "cylinder", "part": 1, "r": 0.22, "h": 0.8, "y": 0.52 }
                ],
                "materials": [
                    { "name": "base", "preset": "walnut", "moss": 0.6, "grime": 0.4, "resolution": 40 },
                    { "name": "pillar", "preset": "marble", "resolution": 32 }
                ],
                "sockets": [
                    { "name": "top_mount", "ray": "top" },
                    { "name": "origin", "at": [0.0, 0.0, 0.0] }
                ]
            }"#,
        )
        .unwrap();
        let built = build(&model).unwrap();
        assert!(built.parts[0].baked.is_some(), "walnut preset synthesized PBR");
        assert!(built.parts[1].baked.is_some(), "marble preset synthesized PBR");
        assert!(built.parts[0].finish.clearcoat.unwrap_or(0.0) > 0.1);

        // Vertices on the base top near the pillar joint (r < 0.30, y > 0.10) get darker AO
        // than exposed outer rim vertices (r > 0.50, y > 0.10).
        let base_mesh = &built.parts[0].mesh;
        let mut inner_luma = Vec::new();
        let mut outer_luma = Vec::new();
        for (i, p) in base_mesh.positions.iter().enumerate() {
            let n = base_mesh.normals[i];
            if n[1] > 0.8 {
                let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
                let c = base_mesh.colors[i];
                let luma = (c[0] + c[1] + c[2]) / 3.0;
                if r > 0.23 && r < 0.34 {
                    inner_luma.push(luma);
                } else if r > 0.48 && r < 0.58 {
                    outer_luma.push(luma);
                }
            }
        }
        let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
        assert!(!inner_luma.is_empty() && !outer_luma.is_empty());
        assert!(
            avg(&inner_luma) < avg(&outer_luma),
            "contact AO darkens joint: inner {} vs outer {}",
            avg(&inner_luma),
            avg(&outer_luma)
        );

        let sockets = compute_sockets(&model, &built);
        assert_eq!(sockets.len(), 2);
        assert!((sockets[0].0[1] - 0.92).abs() < 0.03, "top ray hit pillar top: {:?}", sockets[0]);
        assert_eq!(sockets[1].0, [0.0, 0.0, 0.0]);
    }
}
