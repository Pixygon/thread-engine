//! Loose stone: boulders, blocks, slabs and pebbles, made by breaking a ball.
//!
//! A stone lying on the ground is what is left of a bigger rock after it split along a few planes and
//! weathered a little. So that is how one is made here: a ball is cut by planes (each cut leaves a flat
//! face and a hard edge where it meets the next), lumped by slow noise, squashed to its proportions and
//! set down on a flat underside. The SDF models in [`crate::model`] round every edge they make; this
//! does not, which is why its stones look broken and not moulded.
//!
//! A stone is about one unit across and rests on `y = 0`, so a placement's scale is its size.

use crate::MeshData;

/// How one stone is cut. The same recipe always makes the same stone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stone {
    pub seed: u32,
    /// How finely the ball is meshed, `0..=4`: 20 faces at 0, four times as many for each step.
    pub detail: u32,
    /// How many planes cut it. Few make a block, many a rounder boulder.
    pub cuts: usize,
    /// Its width, height and depth as shares of one unit: `[1.3, 0.4, 0.9]` is a slab.
    pub squash: [f32; 3],
    /// How lumpy its faces are, `0..=1`.
    pub rough: f32,
}

impl Default for Stone {
    fn default() -> Self {
        Stone { seed: 1, detail: 2, cuts: 9, squash: [1.0, 0.75, 0.9], rough: 0.5 }
    }
}

fn hash(mut x: u32) -> f32 {
    x = x.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x & 0xFF_FFFF) as f32 / 16_777_215.0
}

fn lattice(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    hash((x as u32).wrapping_mul(0x8DA6_B343) ^ (y as u32).wrapping_mul(0xD816_3841) ^ (z as u32).wrapping_mul(0xCB1A_B31F) ^ seed)
}

/// Smooth noise in space, `0..1`.
fn noise(p: [f32; 3], seed: u32) -> f32 {
    let cell = p.map(|c| c.floor());
    let t = [0, 1, 2].map(|k| {
        let f = p[k] - cell[k];
        f * f * (3.0 - 2.0 * f)
    });
    let at = |dx: i32, dy: i32, dz: i32| lattice(cell[0] as i32 + dx, cell[1] as i32 + dy, cell[2] as i32 + dz, seed);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    mix(
        mix(mix(at(0, 0, 0), at(1, 0, 0), t[0]), mix(at(0, 1, 0), at(1, 1, 0), t[0]), t[1]),
        mix(mix(at(0, 0, 1), at(1, 0, 1), t[0]), mix(at(0, 1, 1), at(1, 1, 1), t[0]), t[1]),
        t[2],
    )
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let len = dot(a, a).sqrt();
    if len > 1e-9 {
        a.map(|c| c / len)
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// A ball of unit radius: an icosahedron, each face split in four `detail` times.
fn ball(detail: u32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    let mut verts: Vec<[f32; 3]> = [
        [-1.0, t, 0.0], [1.0, t, 0.0], [-1.0, -t, 0.0], [1.0, -t, 0.0],
        [0.0, -1.0, t], [0.0, 1.0, t], [0.0, -1.0, -t], [0.0, 1.0, -t],
        [t, 0.0, -1.0], [t, 0.0, 1.0], [-t, 0.0, -1.0], [-t, 0.0, 1.0],
    ]
    .into_iter()
    .map(unit)
    .collect();
    let mut faces: Vec<[u32; 3]> = vec![
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
        [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
        [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    for _ in 0..detail.min(4) {
        let mut mid: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
        let mut next = Vec::with_capacity(faces.len() * 4);
        for [a, b, c] in faces {
            let mut between = |i: u32, j: u32| {
                *mid.entry((i.min(j), i.max(j))).or_insert_with(|| {
                    let (p, q) = (verts[i as usize], verts[j as usize]);
                    verts.push(unit([p[0] + q[0], p[1] + q[1], p[2] + q[2]]));
                    verts.len() as u32 - 1
                })
            };
            let (ab, bc, ca) = (between(a, b), between(b, c), between(c, a));
            next.extend_from_slice(&[[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
        }
        faces = next;
    }
    (verts, faces)
}

/// Make one stone: about a unit across, resting on `y = 0`, its faces their own (hard edges where cuts meet).
pub fn stone(recipe: &Stone) -> MeshData {
    let (ball, faces) = ball(recipe.detail);
    let seed = recipe.seed.wrapping_mul(0x9E37_79B9);
    // The planes that broke it: each a direction and how near the middle it passed.
    let cuts: Vec<([f32; 3], f32)> = (0..recipe.cuts as u32)
        .map(|k| {
            let h = |n: u32| hash(seed ^ (k * 7 + n).wrapping_mul(0x85EB_CA6B));
            let (y, turn) = (h(0) * 2.0 - 1.0, h(1) * std::f32::consts::TAU);
            let ring = (1.0 - y * y).max(0.0).sqrt();
            ([ring * turn.cos(), y, ring * turn.sin()], 0.60 + 0.32 * h(2))
        })
        .collect();
    let rough = recipe.rough.clamp(0.0, 1.0);
    let mut points: Vec<[f32; 3]> = ball
        .iter()
        .map(|&v| {
            let mut p = v;
            for (n, d) in &cuts {
                let over = dot(p, *n) - d;
                if over > 0.0 {
                    p = [p[0] - n[0] * over, p[1] - n[1] * over, p[2] - n[2] * over];
                }
            }
            // Slow lumps, and a finer grain on them.
            let lump = (noise(v.map(|c| c * 1.9 + 11.0), seed) - 0.5) * 0.42 + (noise(v.map(|c| c * 5.3 + 3.0), seed ^ 0x51) - 0.5) * 0.12;
            let grow = 1.0 + rough * lump;
            [p[0] * grow * 0.5 * recipe.squash[0], p[1] * grow * 0.5 * recipe.squash[1], p[2] * grow * 0.5 * recipe.squash[2]]
        })
        .collect();
    // A flat underside, a little below the middle, and that is what it rests on.
    let floor = -0.5 * recipe.squash[1] * 0.55;
    for p in &mut points {
        p[1] = p[1].max(floor) - floor;
    }

    // Each face keeps its own corners, lit mostly as the face lies and a little as the stone curves: broken
    // rock, with its edges just taken off.
    let mut smooth = vec![[0.0f32; 3]; points.len()];
    let face_normals: Vec<[f32; 3]> = faces
        .iter()
        .map(|&[a, b, c]| {
            let (pa, pb, pc) = (points[a as usize], points[b as usize], points[c as usize]);
            let n = cross(sub(pb, pa), sub(pc, pa));
            for i in [a, b, c] {
                let s = &mut smooth[i as usize];
                *s = [s[0] + n[0], s[1] + n[1], s[2] + n[2]];
            }
            unit(n)
        })
        .collect();
    let centre = [0.0, 0.5 * recipe.squash[1] * 0.45, 0.0];
    let mut mesh = MeshData::default();
    for (face, flat) in faces.iter().zip(&face_normals) {
        let middle = [0, 1, 2].map(|k| (points[face[0] as usize][k] + points[face[1] as usize][k] + points[face[2] as usize][k]) / 3.0);
        // Outside is away from the stone's middle; a face a cut turned over is put right.
        let outward = dot(*flat, sub(middle, centre)) >= 0.0;
        let (order, flat) = if outward { (*face, *flat) } else { ([face[0], face[2], face[1]], flat.map(|c| -c)) };
        let base = mesh.positions.len() as u32;
        for i in order {
            let p = points[i as usize];
            let mut curve = unit(smooth[i as usize]);
            if dot(curve, flat) < 0.0 {
                curve = curve.map(|c| -c);
            }
            mesh.positions.push(p);
            mesh.normals.push(unit([flat[0] * 0.6 + curve[0] * 0.4, flat[1] * 0.6 + curve[1] * 0.4, flat[2] * 0.6 + curve[2] * 0.4]));
            mesh.uvs.push([p[0], p[2]]);
            mesh.tangents.push([1.0, 0.0, 0.0, 1.0]);
            mesh.colors.push([1.0, 1.0, 1.0, 1.0]);
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stone_rests_on_the_ground_is_about_a_unit_across_and_faces_outward() {
        for (seed, squash) in [(1u32, [1.0, 0.75, 0.9]), (7, [1.3, 0.42, 0.9]), (19, [0.85, 0.85, 0.8])] {
            let mesh = stone(&Stone { seed, squash, ..Stone::default() });
            assert_eq!(mesh.indices.len(), 320 * 3);
            assert_eq!(mesh.positions.len(), mesh.normals.len());
            let low = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
            let wide = mesh.positions.iter().map(|p| p[0].abs()).fold(0.0, f32::max);
            assert!(low.abs() < 1e-5, "it rests on y = 0, lowest {low}");
            assert!((0.25..0.9).contains(&wide), "half as wide as a unit, about: {wide}");
            for n in &mesh.normals {
                assert!((dot(*n, *n).sqrt() - 1.0).abs() < 1e-3);
            }
            // Nearly every face looks away from the middle (a deep cut may leave the odd one edge-on).
            let centre = [0.0, 0.2, 0.0];
            let out = mesh.indices.chunks(3).filter(|t| {
                let (a, b, c) = (mesh.positions[t[0] as usize], mesh.positions[t[1] as usize], mesh.positions[t[2] as usize]);
                dot(cross(sub(b, a), sub(c, a)), sub(a, centre)) > 0.0
            });
            assert!(out.count() > 300);
        }
    }

    #[test]
    fn the_same_recipe_makes_the_same_stone_and_another_seed_another() {
        let a = stone(&Stone::default());
        assert_eq!(a.positions, stone(&Stone::default()).positions);
        assert_ne!(a.positions, stone(&Stone { seed: 2, ..Stone::default() }).positions);
    }
}
