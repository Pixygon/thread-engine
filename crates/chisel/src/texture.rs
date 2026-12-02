//! The texture baker: [`TextureRecipe`] → the full PBR set (`<= 1024²`).
//!
//! Decoupled multi-channel procedural baking:
//! - Macro + meso surface height drives a wrapped **3×3 Sobel** tangent-space normal map,
//! - Independent high-frequency periodic micro-grain modulates roughness so surfaces
//!   read as tactile stone, wood, cloth, or brushed metal rather than plastic,
//! - Explicit crevice / mortar / weave-crossing / pore masks drive ORM ambient occlusion.
//!
//! Every noise kernel (quintic 2D gradient noise, radial-kernel hexagonal simplex
//! noise, cellular Worley F1/F2, anisotropic fibers, weave, and strata) uses pure
//! integer lattice hashing so the same recipe bakes byte-identically on every machine.

use infinite_manifest::texture::{TextureRecipe, MAX_SIZE};

/// Baked RGBA8 maps, each `size × size`. `orm` is glTF-packed:
/// R = occlusion, G = roughness, B = metallic.
#[derive(Clone)]
pub struct Baked {
    pub size: u32,
    pub albedo: Vec<u8>,
    pub normal: Vec<u8>,
    pub orm: Vec<u8>,
}

#[derive(Clone, Copy)]
struct TexSample {
    albedo_t: f32,
    height: f32,
    crevice: f32,
}

/// Bake a recipe. A layered recipe (`over`) bakes both and blends every map by
/// a periodic gradient-noise fBm mask — moss creeping over granite, rust blooming on iron.
pub fn bake(t: &TextureRecipe) -> Baked {
    let base = bake_single(t);
    let Some(over) = &t.over else { return base };
    if t.mix <= 0.0 {
        return base;
    }
    let mut top_recipe = (**over).clone();
    top_recipe.size = t.size;
    let top = bake_single(&top_recipe);
    let size = base.size as usize;
    let mut out = base;
    let mask_period = t.mask_scale.max(1.0).round() as i64;
    for y in 0..size {
        for x in 0..size {
            let u = x as f32 / size as f32 * mask_period as f32;
            let v = y as f32 / size as f32 * mask_period as f32;
            let mut m = 0.0;
            let mut amp = 0.5;
            let mut freq = 1.0;
            for o in 0..3u32 {
                m += amp
                    * grad_noise2(
                        u * freq,
                        v * freq,
                        mask_period * (1 << o),
                        mask_period * (1 << o),
                        t.mask_seed.wrapping_add(77 + o),
                    );
                amp *= 0.5;
                freq *= 2.0;
            }
            let thresh = (1.0 - t.mix).clamp(0.0, 1.0);
            let blend = smoothstep(thresh - 0.12, thresh + 0.12, m + 0.5);
            let edge_ridge = 4.0 * blend * (1.0 - blend);
            let i = (y * size + x) * 4;
            for c in 0..4 {
                let a = out.albedo[i + c] as f32;
                let b = top.albedo[i + c] as f32;
                out.albedo[i + c] = (a + (b - a) * blend).clamp(0.0, 255.0) as u8;
                let oa = out.orm[i + c] as f32;
                let ob = top.orm[i + c] as f32;
                let mut ov = oa + (ob - oa) * blend;
                if c == 0 {
                    ov *= 1.0 - 0.22 * edge_ridge;
                }
                out.orm[i + c] = ov.clamp(0.0, 255.0) as u8;
            }
            let na = [
                out.normal[i] as f32 / 127.5 - 1.0,
                out.normal[i + 1] as f32 / 127.5 - 1.0,
                out.normal[i + 2] as f32 / 127.5 - 1.0,
            ];
            let nb = [
                top.normal[i] as f32 / 127.5 - 1.0,
                top.normal[i + 1] as f32 / 127.5 - 1.0,
                top.normal[i + 2] as f32 / 127.5 - 1.0,
            ];
            let nx = na[0] + (nb[0] - na[0]) * blend;
            let ny = na[1] + (nb[1] - na[1]) * blend;
            let nz = (na[2] + (nb[2] - na[2]) * blend).max(0.05);
            let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
            out.normal[i] = (((nx / nlen) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.normal[i + 1] = (((ny / nlen) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.normal[i + 2] = (((nz / nlen) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.normal[i + 3] = 255;
        }
    }
    out
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn bake_single(t: &TextureRecipe) -> Baked {
    let size = t.size.clamp(16, MAX_SIZE) as usize;
    let n = size * size;
    let period = t.scale.max(1.0).round() as i64;
    let scale = t.scale.max(1.0);
    let is_flat = t.kind == "flat";

    let mut samples = vec![
        TexSample {
            albedo_t: 0.5,
            height: 0.5,
            crevice: 0.0,
        };
        n
    ];
    let mut height_field = vec![0.5f32; n];
    let mut micro_field = vec![0.5f32; n];

    for y in 0..size {
        for x in 0..size {
            let u = x as f32 / size as f32 * scale;
            let v = y as f32 / size as f32 * scale;
            let s = eval_sample(t, u, v);
            let micro = if is_flat {
                0.5
            } else {
                let mp = (period * 4).max(4);
                let g1 = grad_noise2(u * 4.0, v * 4.0, mp, mp, t.seed.wrapping_add(0x9E37));
                let g2 = grad_noise2(
                    u * 8.0,
                    v * 8.0,
                    mp * 2,
                    mp * 2,
                    t.seed.wrapping_add(0x517C),
                );
                (0.5 + 0.75 * g1 + 0.35 * g2).clamp(0.0, 1.0)
            };
            let idx = y * size + x;
            samples[idx] = s;
            micro_field[idx] = micro;
            height_field[idx] = if is_flat {
                0.5
            } else {
                (s.height + 0.07 * (micro - 0.5)).clamp(0.0, 1.0)
            };
        }
    }

    let mut albedo = vec![0u8; n * 4];
    let mut orm = vec![0u8; n * 4];
    let mut normal = vec![0u8; n * 4];
    let to8 = |f: f32| (f.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let rb = t.rough_band();

    for i in 0..n {
        let s = samples[i];
        let micro = micro_field[i];
        let c = ramp(&t.colors, s.albedo_t);
        albedo[i * 4] = to8(c[0]);
        albedo[i * 4 + 1] = to8(c[1]);
        albedo[i * 4 + 2] = to8(c[2]);
        albedo[i * 4 + 3] = 255;

        // Crevice / mortar / pore mask drives realistic ORM occlusion.
        let occl = (1.0 - t.ao * s.crevice.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        orm[i * 4] = to8(occl);

        // Secondary high-frequency micro-grain modulates roughness independently of albedo
        // while staying strictly inside the declared roughness band.
        let rough_t = if is_flat {
            0.5
        } else {
            (0.72 * s.albedo_t + 0.28 * micro).clamp(0.0, 1.0)
        };
        orm[i * 4 + 1] = to8(rb[0] + (rb[1] - rb[0]) * rough_t);

        let metal_t = (s.albedo_t * (1.0 - 0.15 * s.crevice)).clamp(0.0, 1.0);
        orm[i * 4 + 2] = to8(t.metallic[0] + (t.metallic[1] - t.metallic[0]) * metal_t);
        orm[i * 4 + 3] = 255;
    }

    // 3×3 wrapped Sobel operator on the combined macro+meso+micro height field.
    // `gx` scales as `1 / size`, so multiplying by `size / 64.0 * 0.42` produces
    // resolution-independent natural normal slopes without plastic over-embossing.
    let slope_scale = (t.height * size as f32 / 64.0) * 0.42;
    for y in 0..size {
        for x in 0..size {
            let at = |dx: isize, dy: isize| {
                let xx = (x as isize + dx).rem_euclid(size as isize) as usize;
                let yy = (y as isize + dy).rem_euclid(size as isize) as usize;
                height_field[yy * size + xx]
            };
            let gx = (at(1, -1) + 2.0 * at(1, 0) + at(1, 1))
                - (at(-1, -1) + 2.0 * at(-1, 0) + at(-1, 1));
            let gy = (at(-1, 1) + 2.0 * at(0, 1) + at(1, 1))
                - (at(-1, -1) + 2.0 * at(0, -1) + at(1, -1));
            let dx = gx * slope_scale;
            let dy = gy * slope_scale;
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let i = (y * size + x) * 4;
            normal[i] = to8((-dx / len) * 0.5 + 0.5);
            normal[i + 1] = to8((-dy / len) * 0.5 + 0.5);
            normal[i + 2] = to8((1.0 / len) * 0.5 + 0.5);
            normal[i + 3] = 255;
        }
    }
    Baked {
        size: size as u32,
        albedo,
        normal,
        orm,
    }
}

/// Scalar albedo pattern value at tile-space `(u, v)` — 0..1, wrapping at `t.scale`.
#[cfg_attr(not(test), allow(dead_code))]
fn pattern(t: &TextureRecipe, u: f32, v: f32) -> f32 {
    eval_sample(t, u, v).albedo_t
}

/// Multi-channel pattern evaluation at tile-space `(u, v)` wrapping at `t.scale`.
fn eval_sample(t: &TextureRecipe, u: f32, v: f32) -> TexSample {
    let period = t.scale.max(1.0).round() as i64;
    let octaves = t.octaves.clamp(1, 8);
    match t.kind.as_str() {
        "fbm" => {
            let mut sum = 0.0;
            let mut meso = 0.0;
            let mut amp = 0.5;
            let mut freq = 1.0;
            for o in 0..octaves {
                let p = period * (1 << o);
                let n = grad_noise2(u * freq, v * freq, p, p, t.seed.wrapping_add(o));
                sum += amp * n;
                if o >= 1 {
                    meso += amp * n.abs();
                }
                amp *= 0.5;
                freq *= 2.0;
            }
            let val = (sum * 1.35 + 0.5).clamp(0.0, 1.0);
            let height = (val * 0.8 + (0.5 - meso) * 0.2).clamp(0.0, 1.0);
            let crevice = ((1.0 - val) * 0.85 + meso * 0.3).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "simplex" => {
            let wu = simplex_noise2(u, v, period, t.seed.wrapping_add(31)) * 0.28;
            let wv = simplex_noise2(u, v, period, t.seed.wrapping_add(67)) * 0.28;
            let mut sum = 0.0;
            let mut ridge = 0.0;
            let mut amp = 0.5;
            let mut freq = 1.0;
            for o in 0..octaves {
                let p = period * (1 << o);
                let n = simplex_noise2(
                    (u + wu) * freq,
                    (v + wv) * freq,
                    p,
                    t.seed.wrapping_add(o * 13),
                );
                sum += amp * n;
                ridge += amp * (1.0 - (n * 2.0).abs().min(1.0));
                amp *= 0.5;
                freq *= 2.0;
            }
            let val = (sum + 0.5).clamp(0.0, 1.0);
            let height = (0.65 * val + 0.35 * ridge).clamp(0.0, 1.0);
            let crevice = (1.0 - height).powf(1.3).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "voronoi" => {
            let (f1, f2, cid) = voronoi_f1f2(u, v, period, t.seed);
            let edge = ((f2 - f1) * 2.5).clamp(0.0, 1.0);
            let bevel = smoothstep(0.0, 0.22, f2 - f1);
            let grain = grad_noise2(
                u * 2.0,
                v * 2.0,
                period * 2,
                period * 2,
                t.seed.wrapping_add(17),
            ) * 0.12;
            let val = (edge * (0.78 + 0.22 * cid) + grain).clamp(0.0, 1.0);
            let height = (bevel * (0.75 + 0.25 * cid) + grain).clamp(0.0, 1.0);
            let crevice = (1.0 - smoothstep(0.0, 0.30, f2 - f1)).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "cellular" => {
            let (f1, f2, cid) = voronoi_f1f2(u, v, period, t.seed);
            let dome = (1.0 - (f1 * 1.35).min(1.0)).powf(0.8);
            let seam = smoothstep(0.0, 0.18, f2 - f1);
            let pore = simplex_noise2(u * 2.0, v * 2.0, period * 2, t.seed.wrapping_add(43)) * 0.15;
            let val = (0.45 * dome + 0.40 * cid + 0.15 * seam + pore).clamp(0.0, 1.0);
            let height = (dome * seam + pore * 0.5).clamp(0.0, 1.0);
            let crevice = (1.0 - seam * (0.4 + 0.6 * dome)).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "bricks" => {
            // Ensure course count is even so alternating half-brick offsets wrap cleanly.
            let courses = if period % 2 == 0 {
                period.max(2)
            } else {
                (period * 2).max(2)
            };
            let sy = courses as f32 / t.scale.max(1.0);
            let vv = v * sy;
            let row = vv.floor();
            let uu = u + if (row as i64).rem_euclid(2) == 1 {
                0.5
            } else {
                0.0
            };
            let (bu, bv) = (uu.fract(), vv.fract());
            let mu = 0.055;
            let mv = 0.09;
            let dist_u = bu.min(1.0 - bu);
            let dist_v = bv.min(1.0 - bv);
            let id = hash2(
                (uu.floor() as i64).rem_euclid(period),
                (row as i64).rem_euclid(courses),
                t.seed,
            );
            let surface_n = grad_noise2(
                u * 2.0,
                v * 2.0,
                period * 2,
                period * 2,
                t.seed.wrapping_add(29),
            ) * 0.12;
            let bevel = smoothstep(mu * 0.4, mu * 1.8, dist_u)
                * smoothstep(mv * 0.4, mv * 1.8, dist_v);
            if dist_u < mu || dist_v < mv {
                let mortar_n = (0.12 + surface_n * 0.5).clamp(0.0, 0.25);
                TexSample {
                    albedo_t: mortar_n * 0.35,
                    height: bevel * 0.25,
                    crevice: (1.0 - bevel * 0.3).clamp(0.0, 1.0),
                }
            } else {
                let val = (0.52 + 0.44 * id + surface_n).clamp(0.0, 1.0);
                let height = (bevel * (0.82 + 0.18 * id) + surface_n * 0.5).clamp(0.0, 1.0);
                let crevice = ((1.0 - bevel) * 0.85 + (0.5 - surface_n).max(0.0) * 0.15)
                    .clamp(0.0, 1.0);
                TexSample {
                    albedo_t: val,
                    height,
                    crevice,
                }
            }
        }
        "wood" => {
            // Natural architectural timber: subtle cathedral grain running along v + fine vessel pores.
            let warp = grad_noise2(u, v, period, period, t.seed) * 0.34
                + grad_noise2(
                    u * 2.0,
                    v,
                    period * 2,
                    period,
                    t.seed.wrapping_add(0x51),
                ) * 0.14;
            let ring_phase = ((u * 2.5 + warp) * 2.0).fract().abs();
            // Smooth earlywood transition with delicate dark latewood growth line.
            let raw_ring = 1.0 - (ring_phase * 2.0 - 1.0).abs();
            let ring = smoothstep(0.06, 0.92, raw_ring.powf(0.75));
            // Fine longitudinal wood fibers & open vessel pores stretched along v.
            let fibers = grad_noise2(
                u * 16.0,
                v * 3.0,
                period * 16,
                period * 3,
                t.seed.wrapping_add(0x99),
            );
            let micro_ray = grad_noise2(
                u * 32.0,
                v * 6.0,
                period * 32,
                period * 6,
                t.seed.wrapping_add(0xC3),
            );
            let pores = ((-fibers - 0.16) * 2.6).clamp(0.0, 1.0);
            let plank_tone = grad_noise2(u, v, period, period, t.seed.wrapping_add(0x77)) * 0.12;
            let val = (0.34 + 0.50 * ring + 0.12 * fibers + 0.06 * micro_ray + plank_tone - 0.16 * pores)
                .clamp(0.0, 1.0);
            let height = (0.52 + 0.16 * ring + 0.14 * fibers + 0.08 * micro_ray - 0.24 * pores)
                .clamp(0.0, 1.0);
            let crevice = (0.18 * (1.0 - ring) + 0.65 * pores).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "veins" => {
            // Multi-scale stone/ceramic veining: soft subsurface clouding + crisp meandering mineral
            // primary veins + delicate secondary breccia capillaries.
            let mut wu = 0.0;
            let mut wv = 0.0;
            let mut turb = 0.0;
            let mut turb2 = 0.0;
            let mut amp = 0.5;
            let mut freq = 1.0;
            for o in 0..octaves.min(6) {
                let p = period * (1 << o);
                let nx = grad_noise2(u * freq, v * freq, p, p, t.seed.wrapping_add(o));
                let ny = grad_noise2(u * freq, v * freq, p, p, t.seed.wrapping_add(53 + o));
                wu += amp * nx;
                wv += amp * ny;
                turb += amp * nx.abs();
                turb2 += amp * ny.abs();
                amp *= 0.5;
                freq *= 2.0;
            }
            let p_f = period.max(1) as f32;
            let du = u + wu * 0.65;
            let dv = v + wv * 0.65;
            let wave1 = ((du + dv * 0.5) * std::f32::consts::TAU / p_f + turb * 5.4)
                .sin()
                .abs();
            let wave2 = ((du * 2.0 - dv) * std::f32::consts::TAU / p_f + turb2 * 6.8)
                .sin()
                .abs();
            let primary = (1.0 - wave1).powf(11.0);
            let halo = (1.0 - wave1).powf(3.2) * 0.24;
            let capillary = (1.0 - wave2).powf(18.0) * 0.55;
            let cloud = grad_noise2(u * 2.0, v * 2.0, period * 2, period * 2, t.seed.wrapping_add(33)) * 0.16;
            let seam = (primary * 0.78 + halo + capillary * 0.48).clamp(0.0, 1.0);
            let val = (0.88 - seam * 0.72 + cloud).clamp(0.0, 1.0);
            let height = (0.82 - primary * 0.22 - capillary * 0.12 + cloud * 0.25).clamp(0.0, 1.0);
            let crevice = (primary * 0.55 + capillary * 0.30).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "strata" => {
            // Fine-grained sedimentary stone: subtle cross-bedding + quartz/feldspar mineral speckle.
            let mut warp = 0.0;
            let mut amp = 0.28;
            let mut freq = 1.0;
            for o in 0..octaves.min(5) {
                let p = period * (1 << o);
                warp += amp * grad_noise2(u * freq, v * freq, p, p, t.seed.wrapping_add(o));
                amp *= 0.5;
                freq *= 2.0;
            }
            let y_bed = v * 2.0 + warp * 0.85;
            let bed_wave = (y_bed * std::f32::consts::PI).sin() * 0.5 + 0.5;
            let fine_beds = ((y_bed * 3.0 * std::f32::consts::PI).sin() * 0.5 + 0.5) * 0.22;
            let sand_grain = grad_noise2(
                u * 12.0,
                v * 12.0,
                period * 12,
                period * 12,
                t.seed.wrapping_add(71),
            ) * 0.16
                + simplex_noise2(u * 6.0, v * 6.0, period * 6, t.seed.wrapping_add(113)) * 0.12;
            let parting = (1.0 - (y_bed.fract() * 2.0 - 1.0).abs()).powf(8.0);
            let val = (0.38 + 0.36 * bed_wave + fine_beds + sand_grain - 0.16 * parting)
                .clamp(0.0, 1.0);
            let height = (0.55 + 0.22 * bed_wave + sand_grain * 0.8 - 0.28 * parting)
                .clamp(0.0, 1.0);
            let crevice = (parting * 0.65 + (0.5 - sand_grain).max(0.0) * 0.20).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "weave" => {
            // Fine textile weave with soft plush yarn profile and subtle nap variation.
            let cells = (period * 2).max(2);
            let su = u * 2.0;
            let sv = v * 2.0;
            let iu = su.floor() as i64;
            let iv = sv.floor() as i64;
            let fu = su.fract();
            let fv = sv.fract();
            let warp_on_top = (iu + iv).rem_euclid(2) == 0;
            let (across, along) = if warp_on_top { (fu, fv) } else { (fv, fu) };
            let edge_d = (across * 2.0 - 1.0).abs();
            let thread_mask = 1.0 - smoothstep(0.76, 0.98, edge_d);
            let crown = (1.0 - (edge_d / 0.90).min(1.0).powi(2)).sqrt();
            let arch = (along * std::f32::consts::PI).sin();
            let nap = grad_noise2(
                u * 2.0,
                v * 2.0,
                period * 2,
                period * 2,
                t.seed.wrapping_add(41),
            ) * 0.18;
            let twist = grad_noise2(
                su * 4.0,
                sv * 4.0,
                cells * 4,
                cells * 4,
                t.seed.wrapping_add(if warp_on_top { 3 } else { 19 }),
            ) * 0.08;
            let yarn_tone = if warp_on_top { 0.54 } else { 0.48 };
            let height = (thread_mask * (0.52 + 0.30 * crown + 0.12 * arch) + twist)
                .clamp(0.0, 1.0);
            let val = (0.32 + thread_mask * (yarn_tone * 0.72 + 0.22 * crown + twist) + nap)
                .clamp(0.0, 1.0);
            let crevice = ((1.0 - thread_mask) * 0.55 + (1.0 - crown) * 0.20).clamp(0.0, 1.0);
            TexSample {
                albedo_t: val,
                height,
                crevice,
            }
        }
        "brushed" => {
            // Fine anisotropic burnished metal: micro-striations along u & v without coarse banding.
            let p_fast = (period * 24).max(24);
            let g1 = grad_noise2(u * 24.0, v * 2.0, p_fast, period * 2, t.seed);
            let g2 = grad_noise2(
                u * 2.0,
                v * 24.0,
                period * 2,
                p_fast,
                t.seed.wrapping_add(11),
            );
            let patina = simplex_noise2(u * 2.0, v * 2.0, period * 2, t.seed.wrapping_add(29)) * 0.22;
            let scratch = (0.52 + 0.34 * g1 + 0.22 * g2 + patina).clamp(0.0, 1.0);
            let crevice = ((0.48 - scratch).max(0.0) * 0.85).clamp(0.0, 1.0);
            TexSample {
                albedo_t: scratch,
                height: (0.5 + 0.28 * g1 + 0.18 * g2).clamp(0.0, 1.0),
                crevice,
            }
        }
        "checker" => {
            let c = (u.floor() as i64 + v.floor() as i64).rem_euclid(2);
            let edge = u
                .fract()
                .min(1.0 - u.fract())
                .min(v.fract().min(1.0 - v.fract()));
            let bevel = smoothstep(0.0, 0.04, edge);
            let val = if c == 0 { 0.25 } else { 0.75 };
            TexSample {
                albedo_t: val,
                height: bevel * (0.45 + 0.2 * val),
                crevice: (1.0 - bevel) * 0.6,
            }
        }
        _ => TexSample {
            albedo_t: 0.5,
            height: 0.5,
            crevice: 0.0,
        },
    }
}

/// Evenly-spaced color ramp lookup.
fn ramp(colors: &[[f32; 3]], t: f32) -> [f32; 3] {
    match colors.len() {
        0 => [0.6, 0.6, 0.6],
        1 => colors[0],
        n => {
            let x = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (x.floor() as usize).min(n - 2);
            let f = x - i as f32;
            let (a, b) = (colors[i], colors[i + 1]);
            [
                a[0] + (b[0] - a[0]) * f,
                a[1] + (b[1] - a[1]) * f,
                a[2] + (b[2] - a[2]) * f,
            ]
        }
    }
}

/// Deterministic integer hash → `u64`.
fn mix64(x: i64, y: i64, seed: u32) -> u64 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add((seed as u64).wrapping_mul(0x1656_67B1_9E37_79F9));
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Deterministic lattice hash → `0..1`.
fn hash2(x: i64, y: i64, seed: u32) -> f32 {
    (mix64(x, y, seed) & 0xFF_FFFF) as f32 / 0xFF_FFFF as f32
}

/// 12 evenly-spaced 2D unit gradient vectors.
fn grad_vec2(x: i64, y: i64, seed: u32) -> [f32; 2] {
    const GRADS: [[f32; 2]; 12] = [
        [1.0, 0.0],
        [0.866_025_4, 0.5],
        [0.5, 0.866_025_4],
        [0.0, 1.0],
        [-0.5, 0.866_025_4],
        [-0.866_025_4, 0.5],
        [-1.0, 0.0],
        [-0.866_025_4, -0.5],
        [-0.5, -0.866_025_4],
        [0.0, -1.0],
        [0.5, -0.866_025_4],
        [0.866_025_4, -0.5],
    ];
    GRADS[(mix64(x, y, seed) % 12) as usize]
}

/// True 2D periodic Perlin/gradient noise with quintic C² fade, returning `~[-0.5, 0.5]`.
fn grad_noise2(u: f32, v: f32, period_u: i64, period_v: i64, seed: u32) -> f32 {
    let pu = period_u.max(1);
    let pv = period_v.max(1);
    let (iu, iv) = (u.floor() as i64, v.floor() as i64);
    let (fu, fv) = (u - iu as f32, v - iv as f32);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (su, sv) = (fade(fu), fade(fv));
    let dot_corner = |dx: i64, dy: i64| {
        let g = grad_vec2(
            (iu + dx).rem_euclid(pu),
            (iv + dy).rem_euclid(pv),
            seed,
        );
        g[0] * (fu - dx as f32) + g[1] * (fv - dy as f32)
    };
    let n00 = dot_corner(0, 0);
    let n10 = dot_corner(1, 0);
    let n01 = dot_corner(0, 1);
    let n11 = dot_corner(1, 1);
    let a = n00 + su * (n10 - n00);
    let b = n01 + su * (n11 - n01);
    (a + sv * (b - a)) * 0.7071
}

/// Seamless 2D hexagonal radial-kernel Simplex noise wrapping at `period`, returning `~[-0.5, 0.5]`.
fn simplex_noise2(u: f32, v: f32, period: i64, seed: u32) -> f32 {
    let pu = period.max(1);
    let pv = (period * 2).max(2);
    let vv = v * 2.0;
    let base_y = vv.floor() as i64;
    let base_x = u.floor() as i64;
    let mut sum = 0.0f32;
    for dy in -2..=2 {
        let cy = base_y + dy;
        let stagger = if cy.rem_euclid(2) != 0 { 0.5 } else { 0.0 };
        let py = cy as f32 * 0.5;
        let dv = v - py;
        for dx in -1..=2 {
            let cx = base_x + dx;
            let px = cx as f32 + stagger;
            let du = u - px;
            let r2 = du * du + dv * dv;
            if r2 < 0.6 {
                let atten = (0.6 - r2).powi(4);
                let g = grad_vec2(cx.rem_euclid(pu), cy.rem_euclid(pv), seed);
                sum += atten * (g[0] * du + g[1] * dv);
            }
        }
    }
    (sum * 9.5).clamp(-0.5, 0.5)
}

/// Tiling cellular Worley noise: nearest distance `f1`, second-nearest `f2`, and cell tone `0..1`.
fn voronoi_f1f2(u: f32, v: f32, period: i64, seed: u32) -> (f32, f32, f32) {
    let p = period.max(1);
    let (iu, iv) = (u.floor() as i64, v.floor() as i64);
    let (mut f1, mut f2) = (f32::INFINITY, f32::INFINITY);
    let mut best_id = 0.5f32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (cx, cy) = (iu + dx, iv + dy);
            let (wx, wy) = (cx.rem_euclid(p), cy.rem_euclid(p));
            let jx = hash2(wx, wy, seed);
            let jy = hash2(wx, wy, seed.wrapping_add(101));
            let px = cx as f32 + 0.1 + 0.8 * jx;
            let py = cy as f32 + 0.1 + 0.8 * jy;
            let d = ((px - u).powi(2) + (py - v).powi(2)).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
                best_id = hash2(wx, wy, seed.wrapping_add(211));
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    (f1, f2, best_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(kind: &str) -> TextureRecipe {
        serde_json::from_str(&format!(
            r#"{{ "kind": "{kind}", "scale": 4, "seed": 7,
                 "colors": [[0.2,0.2,0.2],[0.8,0.8,0.8]],
                 "roughness": [0.9, 0.6], "height": 0.8, "ao": 0.5, "size": 64 }}"#
        ))
        .unwrap()
    }

    #[test]
    fn bakes_deterministically_and_tiles_seamlessly() {
        for kind in [
            "fbm", "voronoi", "bricks", "checker", "wood", "veins", "simplex", "cellular",
            "strata", "weave", "brushed",
        ] {
            let t = recipe(kind);
            let a = bake(&t);
            let b = bake(&t);
            assert_eq!(a.albedo, b.albedo, "{kind} deterministic");
            // Seamless: the pattern field at u and u+scale is identical.
            let s = t.scale;
            for probe in [(0.13, 0.77), (0.5, 0.25), (0.9, 0.9)] {
                let p0 = pattern(&t, probe.0, probe.1);
                let p1 = pattern(&t, probe.0 + s, probe.1 + s);
                assert!((p0 - p1).abs() < 1e-4, "{kind} tiles: {p0} vs {p1}");
            }
            let distinct: std::collections::BTreeSet<u8> =
                a.albedo.iter().step_by(4).copied().collect();
            assert!(distinct.len() >= 2, "{kind} has variation");
        }
    }

    #[test]
    fn normal_map_is_unit_ish_and_orm_packs_the_ranges() {
        let t = recipe("voronoi");
        let b = bake(&t);
        for px in b.normal.chunks(4).step_by(97) {
            let v = [
                px[0] as f32 / 127.5 - 1.0,
                px[1] as f32 / 127.5 - 1.0,
                px[2] as f32 / 127.5 - 1.0,
            ];
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            assert!((len - 1.0).abs() < 0.1, "unit normal (len {len})");
            assert!(v[2] > 0.0, "z-up tangent space");
        }
        for px in b.orm.chunks(4).step_by(53) {
            let r = px[1] as f32 / 255.0;
            assert!((0.58..=0.92).contains(&r), "roughness in band: {r}");
        }
        assert!(
            b.orm.chunks(4).any(|p| p[0] < 200),
            "crevices darken occlusion"
        );
    }

    #[test]
    fn supports_1024_and_decouples_roughness_from_albedo() {
        let t = TextureRecipe {
            kind: "simplex".into(),
            size: 1024,
            colors: vec![[0.5, 0.5, 0.5], [0.5, 0.5, 0.5]],
            roughness: [0.2, 0.8],
            height: 0.4,
            ao: 0.4,
            ..Default::default()
        };
        t.validate().unwrap();
        // Uniform albedo still gets micro-grain roughness variation; test at 64 for speed
        // and verify 1024 cap holds.
        let mut fast = t.clone();
        fast.size = 64;
        let baked = bake(&fast);
        let albedo_vals: std::collections::BTreeSet<u8> =
            baked.albedo.iter().step_by(4).copied().collect();
        let rough_vals: std::collections::BTreeSet<u8> =
            baked.orm.iter().skip(1).step_by(4).copied().collect();
        assert_eq!(albedo_vals.len(), 1, "constant ramp gives flat albedo");
        assert!(
            rough_vals.len() > 8,
            "micro-grain still varies roughness ({})",
            rough_vals.len()
        );
        let big = TextureRecipe {
            kind: "flat".into(),
            size: 1024,
            ..Default::default()
        };
        assert_eq!(bake(&big).size, 1024);
    }
}
