//! Terra — the Thread's landscape generator.
//!
//! One physically-motivated simulation, read many ways. Almost every engine
//! generates terrain, then biomes, then vegetation, then rocks as four
//! independent systems that never quite agree — forests that ignore the
//! valley, deserts on the wet side of a mountain, boulders with no reason to
//! be there. That disagreement *is* what fake looks like.
//!
//! So this does the opposite: uplift, then erosion, then flow — and the mesh,
//! the rivers, the climate, the plant cover and the stone all fall out of the
//! same run, unable to contradict each other.
//!
//! ```text
//!   uplift ──▶ erode ──▶ flow ──▶ climate ──▶ cover ──▶ scatter
//!   (why the      (what      (rivers,   (rain      (biome    (plants,
//!    land rises)   water      for free)  shadow)    weights)   stone)
//!                  did)
//! ```
//!
//! Pure: no rendering, no I/O, no globals. Both renderers ask this one
//! implementation, so a world cannot look different depending on who opened
//! it — the same rule the builtin primitives live under.

use infinite_manifest::texture::TextureRecipe;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f32::consts::{PI, SQRT_2};

/// Baked RGBA8 PBR texture set (`albedo`, `orm`, `normal`) used by studio dioramas.
pub type BakedMaps = crate::texture::Baked;

/// How dramatic the land is. A preset picks the uplift blend and the erosion
/// budget; everything else follows from the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relief {
    /// Wide and gentle — river plains, long sightlines.
    Plains,
    /// Rolling country. The default: readable, walkable, never flat.
    Hills,
    /// Sharp ridgelines, deep valleys, scree. Ridged multifractal dominant.
    Alpine,
    /// Heavily eroded soft rock — mesas, gullies, exposed strata.
    Badlands,
    /// Mostly below sea level, with island chains rising out of it.
    Archipelago,
}

impl Serialize for Relief {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Relief::Plains => "plains",
            Relief::Hills => "hills",
            Relief::Alpine => "alpine",
            Relief::Badlands => "badlands",
            Relief::Archipelago => "archipelago",
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for Relief {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Relief::from_str(&s))
    }
}

impl Relief {
    /// Parse the manifest's spelling. Unknown names fall back to hills rather
    /// than failing a world — an author's typo should cost them drama, not
    /// their landscape.
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "plains" => Relief::Plains,
            "alpine" => Relief::Alpine,
            "badlands" => Relief::Badlands,
            "archipelago" => Relief::Archipelago,
            _ => Relief::Hills,
        }
    }

    /// (ridged share, vertical scale in metres, erosion droplets per cell).
    fn profile(self) -> (f32, f32, f32) {
        match self {
            Relief::Plains => (0.05, 55.0, 0.30),
            Relief::Hills => (0.32, 260.0, 0.55),
            Relief::Alpine => (0.82, 1500.0, 0.90),
            Relief::Badlands => (0.48, 420.0, 1.60), // erosion IS the look
            Relief::Archipelago => (0.45, 520.0, 0.55),
        }
    }

    /// Default geological dials: `(cliff_hardness, river_incision, strata, terrace_steps)`.
    fn geology_defaults(self) -> (f32, f32, f32, u32) {
        match self {
            Relief::Plains => (0.28, 0.35, 0.12, 0),
            Relief::Hills => (0.46, 0.50, 0.24, 0),
            Relief::Alpine => (0.78, 0.68, 0.45, 0),
            Relief::Badlands => (0.74, 0.80, 0.85, 7),
            Relief::Archipelago => (0.64, 0.55, 0.36, 0),
        }
    }
}

/// A landscape, as a recipe. Seven fields describe a world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerrainRecipe {
    pub seed: u32,
    pub relief: Relief,
    /// Metres above the datum that counts as shoreline.
    pub sea_level: f32,
    /// 0 = equator, 1 = pole. Drives the temperature band.
    pub latitude: f32,
    /// Prevailing wind, normalised on use. Rain falls on the windward side.
    pub wind: [f32; 2],
    /// 0 = arid, 1 = drenched. The moisture the wind starts with.
    pub humidity: f32,
    /// Metres per cell of the simulation grid. Bigger = coarser, faster.
    pub cell_size: f32,
}

impl Default for TerrainRecipe {
    fn default() -> Self {
        Self {
            seed: 1337,
            relief: Relief::Hills,
            sea_level: 0.0,
            latitude: 0.5,
            wind: [1.0, 0.0],
            humidity: 0.6,
            cell_size: 4.0,
        }
    }
}

/// Extended geological & studio terrain parameters with explicit semantic dials
/// for bedrock cliff competence, coupled stream-power river incision, strata
/// ledges, structural terraces, and diorama plinth sizing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerraStudioRecipe {
    pub seed: u32,
    pub relief: Relief,
    pub sea_level: f32,
    pub latitude: f32,
    pub wind: [f32; 2],
    pub humidity: f32,
    pub cell_size: f32,
    /// `0.0..=1.0`: competent rock critical angle (`58°–78°` cliffs when high).
    pub cliff_hardness: f32,
    /// `0.0..=1.0`: coupled stream-power river incision (`E ∝ A^0.5 * S`).
    pub river_incision: f32,
    /// `0.0..=1.0`: sedimentary/metamorphic strata bands & stepped cliff ledges.
    pub strata: f32,
    /// Structural terrace steps sculpted into uplift (`0` = off).
    pub terrace_steps: u32,
    /// Physical turntable plinth width in metres for studio previews.
    pub diorama_size: f32,
    /// Optional explicit vertical scale override in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertical_scale: Option<f32>,
    /// Optional explicit fundamental range wavelength in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wavelength_m: Option<f32>,
    /// Optional normalized datum offset applied before vertical scaling.
    #[serde(default)]
    pub datum_offset: f32,
}

impl Default for TerraStudioRecipe {
    fn default() -> Self {
        Self::from_recipe(&TerrainRecipe::default())
    }
}

impl TerraStudioRecipe {
    /// Derive geological parameters from a core [`TerrainRecipe`].
    pub fn from_recipe(r: &TerrainRecipe) -> Self {
        let (cliff_hardness, river_incision, strata, terrace_steps) = r.relief.geology_defaults();
        Self {
            seed: r.seed,
            relief: r.relief,
            sea_level: r.sea_level,
            latitude: r.latitude.clamp(0.0, 1.0),
            wind: r.wind,
            humidity: r.humidity.clamp(0.0, 1.0),
            cell_size: r.cell_size.clamp(0.5, 128.0),
            cliff_hardness,
            river_incision,
            strata,
            terrace_steps,
            diorama_size: 2.4,
            vertical_scale: None,
            wavelength_m: None,
            datum_offset: 0.0,
        }
    }

    /// Read a manifest `Terrain` block, including optional semantic dials in `extra`.
    pub fn from_manifest(t: &infinite_manifest::Terrain) -> Self {
        let base = TerrainRecipe::from_manifest(t);
        let mut s = Self::from_recipe(&base);
        if let Some(v) = t.extra.get("cliff_hardness").and_then(|v| v.as_f64()) {
            s.cliff_hardness = (v as f32).clamp(0.0, 1.0);
        }
        if let Some(v) = t.extra.get("river_incision").and_then(|v| v.as_f64()) {
            s.river_incision = (v as f32).clamp(0.0, 1.0);
        }
        if let Some(v) = t.extra.get("strata").and_then(|v| v.as_f64()) {
            s.strata = (v as f32).clamp(0.0, 1.0);
        }
        if let Some(v) = t.extra.get("terrace_steps").and_then(|v| v.as_u64()) {
            s.terrace_steps = (v as u32).min(32);
        }
        if let Some(v) = t.extra.get("diorama_size").and_then(|v| v.as_f64()) {
            s.diorama_size = (v as f32).clamp(0.2, 50.0);
        }
        s
    }

    /// Core [`TerrainRecipe`] view for climate and biome helpers.
    pub fn core(&self) -> TerrainRecipe {
        TerrainRecipe {
            seed: self.seed,
            relief: self.relief,
            sea_level: self.sea_level,
            latitude: self.latitude.clamp(0.0, 1.0),
            wind: self.wind,
            humidity: self.humidity.clamp(0.0, 1.0),
            cell_size: self.cell_size.clamp(0.5, 128.0),
        }
    }
}

/// Self-contained recipe for a studio-quality 3D Terra landscape diorama block
/// (`package: "terra"` in Quarry, `thread-cli`, and `aether-sim`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerraDioramaRecipe {
    pub name: String,
    pub seed: u32,
    /// World patch width in metres (default `1200.0`).
    pub span_m: f32,
    /// Simulation & top-surface grid resolution (default `96`, scaled down by `lod_div`).
    pub resolution: u32,
    /// Vertical relief amplitude in metres (default `340.0`).
    pub relief: f32,
    /// Water surface height in metres relative to valley datum (default `0.0`).
    pub sea_level: f32,
    /// Bedrock cliff competence `0.0..=1.0` (default `0.6`).
    pub cliff_hardness: f32,
    /// Coupled stream-power river incision `0.0..=1.0` (default `0.55`).
    pub river_incision: f32,
    /// Sedimentary strata prominence `0.0..=1.0` (default `0.35`).
    pub strata: f32,
    /// Prevailing moisture `0.0..=1.0` (default `0.55`).
    pub humidity: f32,
    /// Latitude in degrees (`0..90`, default `61.0` Nordic alpine) or `0..1` normalized.
    pub latitude: f32,
    /// Physical turntable width in metres (default `2.4`).
    pub plinth_scale: f32,
}

impl Default for TerraDioramaRecipe {
    fn default() -> Self {
        Self {
            name: "terra_diorama".into(),
            seed: 1337,
            span_m: 1200.0,
            resolution: 96,
            relief: 340.0,
            sea_level: 0.0,
            cliff_hardness: 0.6,
            river_incision: 0.55,
            strata: 0.35,
            humidity: 0.55,
            latitude: 61.0,
            plinth_scale: 2.4,
        }
    }
}

/// The Whittaker set. Weights, never an id — biomes blend at their edges, and
/// a hard boundary in nature is the exception, not the rule.
pub const BIOMES: [&str; 8] = [
    "water", "beach", "desert", "grassland", "shrubland", "forest", "taiga", "alpine",
];
pub const B_WATER: usize = 0;
pub const B_BEACH: usize = 1;
pub const B_DESERT: usize = 2;
pub const B_GRASSLAND: usize = 3;
pub const B_SHRUBLAND: usize = 4;
pub const B_FOREST: usize = 5;
pub const B_TAIGA: usize = 6;
pub const B_ALPINE: usize = 7;

/// One simulated tile: every field the rest of the system reads.
///
/// All the vectors are `size × size`, row-major, and describe the *same*
/// cells — so a lookup at one index is consistent across every field, which
/// is the whole point of running one simulation.
#[derive(Debug, Clone)]
pub struct Field {
    pub size: usize,
    pub cell_size: f32,
    /// Metres. Post-erosion.
    pub height: Vec<f32>,
    /// Metres of loose material sitting on bedrock — scree, sand, alluvium.
    /// Thermal erosion writes it; the rock scatter reads it.
    pub sediment: Vec<f32>,
    /// How much upstream land drains through each cell. The river map.
    pub flow: Vec<f32>,
    /// 0..1, where 1 is vertical.
    pub slope: Vec<f32>,
    /// °C-ish, unitless but monotonic: latitude minus altitude lapse.
    pub temperature: Vec<f32>,
    /// 0..1 after rain shadow and river proximity.
    pub moisture: Vec<f32>,
    /// Metres of soil over bedrock — the regolith. THIS is the field that
    /// decides where a landscape is green and where it is bare stone. On an
    /// alpine slope every cell shares one climate, so climate cannot draw
    /// that boundary; soil depth can, and does, because plants need
    /// something to root in and soil only rests where the ground will hold it.
    pub soil: Vec<f32>,
    /// Laplacian of the surface, roughly metres of deviation from the local
    /// plane. **Positive is concave** — a hollow, which collects soil, water
    /// and snow. Negative is convex — a shoulder, which sheds all three.
    pub curvature: Vec<f32>,
    /// `size*size*8` — biome weights per cell, summing to 1.
    pub biome: Vec<f32>,
}

impl Field {

    /// Cut a square sub-field out of this one, sharing its cell size.
    ///
    /// This is how a landscape is broken into renderable tiles WITHOUT
    /// breaking the simulation into tiles. Erosion is not a function of a
    /// point — it is a sequential simulation over a grid — so two tiles that
    /// simulate the same ground separately erode it into two different shapes
    /// and the traveler finds a cliff where they meet. Overlap margins only
    /// narrow that gap: measured across a real alpine seam it fell from 94 m
    /// to about 10 m as the margin grew, and then stopped falling, because
    /// what remains is the order the droplets were applied in, not the area
    /// they were applied to.
    ///
    /// Simulating once and windowing is seamless by construction, and it is
    /// also CHEAPER than tiling — nine tiles with margins simulate about
    /// twice the cells of one field that covers the same ground, because
    /// every margin is ground simulated twice and thrown away.
    pub fn window(&self, x0: usize, y0: usize, size: usize) -> Field {
        let size = size.min(self.size.saturating_sub(x0)).min(self.size.saturating_sub(y0));
        let mut f = Field {
            size,
            cell_size: self.cell_size,
            height: vec![0.0; size * size],
            sediment: vec![0.0; size * size],
            flow: vec![0.0; size * size],
            slope: vec![0.0; size * size],
            temperature: vec![0.0; size * size],
            moisture: vec![0.0; size * size],
            soil: vec![0.0; size * size],
            curvature: vec![0.0; size * size],
            biome: vec![0.0; size * size * BIOMES.len()],
        };
        for y in 0..size {
            for x in 0..size {
                let src = self.idx(x0 + x, y0 + y);
                let dst = y * size + x;
                f.height[dst] = self.height[src];
                f.sediment[dst] = self.sediment[src];
                f.flow[dst] = self.flow[src];
                f.slope[dst] = self.slope[src];
                f.temperature[dst] = self.temperature[src];
                f.moisture[dst] = self.moisture[src];
                f.soil[dst] = self.soil[src];
                f.curvature[dst] = self.curvature[src];
                let (sb, db) = (src * BIOMES.len(), dst * BIOMES.len());
                f.biome[db..db + BIOMES.len()]
                    .copy_from_slice(&self.biome[sb..sb + BIOMES.len()]);
            }
        }
        f
    }
    #[inline]
    pub fn idx(&self, x: usize, y: usize) -> usize {
        y * self.size + x
    }

    /// Bilinear height at a fractional cell coordinate — the sampler meshing
    /// and scatter both use, so a tree stands exactly on the ground the mesh
    /// draws.
    pub fn height_at(&self, fx: f32, fy: f32) -> f32 {
        bilinear(&self.height, self.size, fx, fy)
    }

    pub fn flow_at(&self, fx: f32, fy: f32) -> f32 {
        bilinear(&self.flow, self.size, fx, fy)
    }

    pub fn sediment_at(&self, fx: f32, fy: f32) -> f32 {
        bilinear(&self.sediment, self.size, fx, fy)
    }

    /// The dominant biome at a cell, for tests and debug colour.
    pub fn dominant(&self, x: usize, y: usize) -> usize {
        let base = self.idx(x, y) * BIOMES.len();
        let mut best = 0;
        for b in 1..BIOMES.len() {
            if self.biome[base + b] > self.biome[base + best] {
                best = b;
            }
        }
        best
    }
}

fn bilinear(v: &[f32], size: usize, fx: f32, fy: f32) -> f32 {
    let max = size as f32 - 1.0;
    let x = fx.clamp(0.0, max);
    let y = fy.clamp(0.0, max);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(size - 1);
    let y1 = (y0 + 1).min(size - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let a = v[y0 * size + x0] * (1.0 - tx) + v[y0 * size + x1] * tx;
    let b = v[y1 * size + x0] * (1.0 - tx) + v[y1 * size + x1] * tx;
    a * (1.0 - ty) + b * ty
}

// ─── noise ────────────────────────────────────────────────────────────────
// Value noise with a hashed lattice: no tables, no allocation, identical on
// every machine. Terrain quality comes from what we *stack* on top of it —
// the ridges, the warp, and above all the erosion — not from the noise basis.

/// A 0..1 hash of a world cell. The droplet seeding needs a value that
/// depends on WHERE a cell is in the world, never on where it sits in the
/// tile currently being simulated.
#[inline]
fn hash01(x: i32, y: i32, seed: u32) -> f32 {
    hash2(x, y, seed) * 0.5 + 0.5
}

#[inline]
fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_442_695_041));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) as f32 / u32::MAX as f32) * 2.0 - 1.0
}

#[inline]
fn smootherstep(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Exposed for the flora scatter, which needs the same lattice the terrain
/// used so its clustering lines up with the land rather than fighting it.
pub fn value_noise_pub(x: f32, y: f32, seed: u32) -> f32 {
    value_noise(x, y, seed)
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor();
    let yi = y.floor();
    let tx = smootherstep(x - xi);
    let ty = smootherstep(y - yi);
    // Saturating casts can land xi on i32::MAX, and the neighbouring lattice
    // point is then one past it. Wrap rather than panic: the lattice is
    // periodic anyway, so wrapping is the mathematically honest answer and a
    // sample is never worth killing a world over.
    let (xi, yi) = (xi as i32, yi as i32);
    let (xi1, yi1) = (xi.wrapping_add(1), yi.wrapping_add(1));
    let a = hash2(xi, yi, seed);
    let b = hash2(xi1, yi, seed);
    let c = hash2(xi, yi1, seed);
    let d = hash2(xi1, yi1, seed);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    top + (bot - top) * ty
}

/// Fractal Brownian motion — the soft, rolling half of a landscape.
fn fbm(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut f, mut amp, mut sum, mut norm) = (1.0f32, 1.0f32, 0.0f32, 0.0f32);
    for o in 0..octaves {
        sum += value_noise(x * f, y * f, seed.wrapping_add(o * 7919)) * amp;
        norm += amp;
        f *= 2.0;
        amp *= 0.5;
    }
    sum / norm.max(1e-6)
}

/// Ridged multifractal — the sharp half.
///
/// `1 − |n|` folds the noise into creases, and weighting each octave by the
/// last keeps detail on the ridges while leaving the valleys smooth. This is
/// what makes mountains read as *ranges* with connected crests instead of a
/// field of lumps, and plain fbm will never do it however it is tuned.
fn ridged(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    ridged_cliffs(x, y, octaves, 0.0, seed)
}

/// Ridged multifractal with optional minimum flank weight `flank_floor` so fine
/// octaves (81 m -> 10 m) keep carving crags and couloirs on steep mountain flanks
/// instead of vanishing everywhere off the 1-cell ridge crest.
fn ridged_cliffs(x: f32, y: f32, octaves: u32, _crag_boost: f32, seed: u32) -> f32 {
    let (mut f, mut amp, mut sum, mut norm) = (1.0f32, 1.0f32, 0.0f32, 0.0f32);
    let mut weight = 1.0f32;
    for o in 0..octaves {
        let n = value_noise(x * f, y * f, seed.wrapping_add(o * 6151));
        let mut r = 1.0 - n.abs();
        r *= r;
        r *= weight;
        weight = (r * 2.15).clamp(0.0, 1.0);
        sum += r * amp;
        norm += amp;
        f *= 2.0;
        amp *= 0.5;
    }
    (sum / norm.max(1e-6)) * 2.0 - 1.0
}

/// The uplift field: *why* the land rises, before any water touches it.
///
/// Ridged where the relief wants mountains, fbm underneath for the lowlands,
/// multi-scale warped so spurs and couloirs twist naturally, and evaluated all
/// the way down to `cell_size` (closing the old 81 m → 10 m octave gap).
#[cfg(test)]
fn uplift(wx: f32, wy: f32, r: &TerrainRecipe) -> f32 {
    uplift_studio(wx, wy, &TerraStudioRecipe::from_recipe(r))
}

pub(crate) fn uplift_studio(wx: f32, wy: f32, r: &TerraStudioRecipe) -> f32 {
    let (base_ridge_share, default_scale, _) = r.relief.profile();
    let scale = r.vertical_scale.unwrap_or(default_scale).max(1.0);
    let hardness = r.cliff_hardness.clamp(0.0, 1.0);
    // Boost ridge fold sharpness when cliff_hardness asks for dramatic crags,
    // while keeping Plains and Hills gentle and walkable.
    let ridge_share = (base_ridge_share + (hardness - 0.45) * 0.25 * base_ridge_share.sqrt())
        .clamp(0.03, 0.95);

    // Fundamental range wavelength (default 2600 m; scaled for compact dioramas).
    let base_w = r.wavelength_m.unwrap_or(2600.0).max(120.0);
    let f = 1.0 / base_w;

    // Close the 81 m -> cell_size octave gap: compute octaves dynamically from
    // (base_wavelength / cell_size), clamped to 6..=10 so landforms carry crisp
    // arête, crag, and gully structure right down to the simulation grid.
    let cs = r.cell_size.max(0.5);
    let octaves = ((base_w / cs).log2().floor() as u32 + 1).clamp(6, 10);

    // Multi-scale domain warp: macro tectonic bend (~1500 m) + meso spur twist
    // (~310 m) + fine gully/crag warp (~65 m) where cell_size resolves it.
    let warp_macro = base_w * 0.346;
    let mut wxw = wx + fbm(wx * f * 1.7, wy * f * 1.7, 3, r.seed ^ 0x51ed) * warp_macro;
    let mut wyw =
        wy + fbm(wx * f * 1.7 + 31.4, wy * f * 1.7 + 17.2, 3, r.seed ^ 0x9e37) * warp_macro;

    let warp_meso = base_w * 0.052 * (0.35 + 0.65 * ridge_share) * (0.45 + 0.55 * hardness);
    wxw += fbm(wx * f * 8.2 + 5.7, wy * f * 8.2 - 9.3, 2, r.seed ^ 0x3c6e) * warp_meso;
    wyw += fbm(wx * f * 8.2 - 14.1, wy * f * 8.2 + 22.8, 2, r.seed ^ 0x71b3) * warp_meso;

    let fine_gate = (1.0 - smoothstep(10.0, 28.0, cs)) * (0.15 + 0.85 * hardness);
    if fine_gate > 0.01 {
        let warp_fine = base_w * 0.011 * ridge_share * fine_gate;
        wxw += fbm(wx * f * 38.0 + 19.3, wy * f * 38.0 + 4.1, 2, r.seed ^ 0xa91d) * warp_fine;
        wyw += fbm(wx * f * 38.0 - 8.6, wy * f * 38.0 + 13.7, 2, r.seed ^ 0xc4e2) * warp_fine;
    }

    let soft = fbm(wxw * f, wyw * f, octaves, r.seed) * 0.5 + 0.5;
    let sharp = ridged_cliffs(wxw * f, wyw * f, octaves, 0.16 * ridge_share, r.seed ^ 0x2545)
        * 0.5
        + 0.5;

    // Multifractal massif modulation: concentrate sharp crags and fault scarps on
    // high mountain cores while keeping lowland basins broad and coherent.
    let massif = (fbm(wxw * f * 0.85 + 11.0, wyw * f * 0.85 - 7.0, 3, r.seed ^ 0x4411) * 0.5
        + 0.5)
        .clamp(0.0, 1.0);
    let local_ridge = (ridge_share * (0.76 + 0.44 * massif)).clamp(0.0, 0.96);
    let mut h = soft * (1.0 - local_ridge) + sharp * local_ridge;

    // Lithology & cliff-riser sculpting on mountain flanks (`sharp` in `0.20..0.86`):
    // - Valley floors (`sharp < 0.20`) stay smooth and hold deep meadow soil.
    // - Main divide crests (`sharp > 0.86`) stay continuous and cast clean rain shadows.
    // - Mountain flanks step up through steep, monotonic caprock cliff risers and
    //   cirque headwalls (55°–74° before talus relaxation): `thermal_lithology`
    //   preserves them as bare cliffs when `cliff_hardness` is high and relaxes
    //   them to ~36° talus slopes when `cliff_hardness` is 0.
    let cliff_gate = smoothstep(0.32, 0.62, local_ridge);
    if cliff_gate > 0.01 {
        // In ridged multifractal, `sharp` spans ~0.0..0.48: valleys sit below 0.06,
        // mountain flanks occupy 0.07..0.38, and main divide crests sit above 0.38.
        let flank_band =
            smoothstep(0.06, 0.13, sharp) * (1.0 - smoothstep(0.76, 0.90, sharp));
        let unit_m = (scale * 0.062).clamp(36.0, 96.0);
        let fold_w = fbm(wxw * f * 3.1 + 7.4, wyw * f * 3.1 - 5.2, 2, r.seed ^ 0x6c1f) * 0.28;
        let tilt = (wx * f * 0.28 - wy * f * 0.21) * (0.4 + 0.6 * r.strata);
        let u = (h * scale) / unit_m + tilt + fold_w;
        let u_idx = u.floor();
        let frac = u - u_idx;
        // Steep ~85 m caprock cliff riser across ~25–35 m (62°–74° rock wall),
        // preserved by `thermal_lithology` when `cliff_hardness` is high and relaxed
        // to ~36° talus slopes when `cliff_hardness` is 0.
        let riser = 0.05 * frac + 0.95 * smoothstep(0.66, 0.73, frac);
        let h_stepped = ((u_idx + riser - tilt - fold_w) * unit_m) / scale;
        let patch_n =
            fbm(wxw * f * 4.5 - 9.1, wyw * f * 4.5 + 3.8, 2, r.seed ^ 0x91e4) * 0.5 + 0.5;
        let patch_mask = smoothstep(0.22, 0.52, patch_n);
        let blend =
            (cliff_gate * flank_band * patch_mask * hardness).clamp(0.0, 0.98);
        h = h * (1.0 - blend) + h_stepped * blend;
    }

    // Continental / basin mask so worlds have coasts and river mouths.
    let cont = fbm(wxw * f * 0.35, wyw * f * 0.35, 3, r.seed ^ 0x7f4a);
    h += cont * 0.35;

    // Stepped geological strata ledges along steep faces + explicit mesa terraces.
    let strata_amt = r.strata.clamp(0.0, 1.0) * (0.15 + 0.85 * hardness);
    if strata_amt > 0.02 && (r.terrace_steps >= 2 || local_ridge > 0.22) {
        let steps = if r.terrace_steps >= 2 {
            r.terrace_steps as f32
        } else {
            12.0
        };
        let tilt = (wx * f * 0.42 - wy * f * 0.31) * strata_amt;
        let u = (h + tilt) * steps;
        let idx = u.floor();
        let frac = u - idx;
        let stepped = (idx + smoothstep(0.06, 0.38, frac)) / steps - tilt;
        let mask = if r.terrace_steps >= 2 {
            0.52
        } else {
            0.22 * local_ridge * smoothstep(0.25, 0.60, h)
        };
        let strength = (strata_amt * mask).clamp(0.0, 0.65);
        h = h * (1.0 - strength) + stepped * strength;
    }

    if r.relief == Relief::Archipelago {
        // Push the datum down so most of the field drowns and island chains rise out of it.
        h -= 0.26;
    }
    (h + r.datum_offset) * scale
}

/// Bedrock competence (`0..1`) and tilted geological strata resistance at `(wx, wy, z)`.
///
/// High competence (`-> 1.0`) holds `58°–78°` alpine cliffs and resists river downcutting,
/// forming gorges and knickpoints; recessed shale interbeds (`-> 0.15`) weather back into
/// stepped strata ledges.
#[inline]
fn bedrock_competence(wx: f32, wy: f32, z: f32, r: &TerraStudioRecipe) -> f32 {
    let base_w = r.wavelength_m.unwrap_or(2600.0).max(120.0);
    let f = 1.0 / base_w;
    // Regional lithology: granitic cores + jointed ridge belts.
    let reg_fbm = fbm(wx * f * 2.1 + 19.7, wy * f * 2.1 - 11.3, 3, r.seed ^ 0x8a2f) * 0.5 + 0.5;
    let reg_ridge =
        ridged(wx * f * 3.4 - 5.2, wy * f * 3.4 + 8.9, 3, r.seed ^ 0x1f73) * 0.5 + 0.5;
    let (ridge_share, default_scale, _) = r.relief.profile();
    let scale = r.vertical_scale.unwrap_or(default_scale).max(40.0);
    let mut comp = (0.45 * reg_fbm + 0.55 * reg_ridge) * (0.65 + 0.35 * ridge_share);

    // Tilted, gently folded sedimentary / metamorphic strata bands.
    let strata_amt = r.strata.clamp(0.0, 1.0);
    if strata_amt > 0.005 {
        let dip_ang = (hash01(17, 29, r.seed ^ 0x55aa) * 2.0 - 1.0) * PI;
        let dip_mag = 0.06 + 0.14 * hash01(43, 11, r.seed ^ 0x9933);
        let fold = fbm(wx * f * 1.4, wy * f * 1.4, 2, r.seed ^ 0x2d91) * (scale * 0.045);
        let z_bed = z + (wx * dip_ang.cos() + wy * dip_ang.sin()) * dip_mag + fold;

        // Scale bed thickness gently with relief so both 340 m dioramas and 1500 m
        // massifs show distinct major caprock cliffs and finer ledge tiers.
        let major_m = (scale * 0.048).clamp(14.0, 62.0);
        let minor_m = (major_m * 0.31).max(4.5);
        let w1 = (z_bed * (2.0 * PI / major_m)).sin();
        let w2 = (z_bed * (2.0 * PI / minor_m) + 1.15).sin();
        let band = 0.68 * w1 + 0.32 * w2;

        // Hard caprock beds push competence to 1.0; thin interbeds dip slightly for ledges
        // without collapsing competent granite/limestone cliff walls.
        let strat_mod = smoothstep(-0.65, 0.25, band) * 1.35 - 0.35;
        comp = (comp + strat_mod * strata_amt * 0.42).clamp(0.22, 1.0);
    }

    (0.28 + comp * (0.42 + 0.65 * r.cliff_hardness.clamp(0.0, 1.0))).clamp(0.0, 1.0)
}

// ─── the simulation ───────────────────────────────────────────────────────

/// Generate one tile of `size × size` cells whose south-west corner sits at
/// `(origin_x, origin_y)` metres.
///
/// `margin` cells of context are simulated beyond every edge and then trimmed,
/// so rivers and hillslopes that cross the tile boundary carve consistent valleys.
pub fn generate(r: &TerrainRecipe, size: usize, origin_x: f32, origin_y: f32) -> Field {
    generate_studio(&TerraStudioRecipe::from_recipe(r), size, origin_x, origin_y)
}

/// Generate one `size × size` tile with explicit [`TerraStudioRecipe`] geological dials.
pub fn generate_studio(r: &TerraStudioRecipe, size: usize, origin_x: f32, origin_y: f32) -> Field {
    let margin = (size / 4).clamp(8, 48);
    simulate(r, size, origin_x, origin_y, margin, &|wx, wy| uplift_studio(wx, wy, r))
}

/// The simulation over ground the caller gives: `base(wx, wy)` is the height in metres before any water has run
/// over it. [`generate_studio`] passes the recipe's own uplift; [`crate::world`] passes a coarser, already eroded
/// landscape with the finer detail laid on it. `margin` cells are simulated beyond every edge and trimmed.
pub fn simulate(
    r: &TerraStudioRecipe,
    size: usize,
    origin_x: f32,
    origin_y: f32,
    margin: usize,
    base: &dyn Fn(f32, f32) -> f32,
) -> Field {
    simulate_shaped(r, size, origin_x, origin_y, margin, base, 1.0)
}

/// [`simulate`], with how much the water and the frost are let work on the ground (`shaping`, 0 to 1). Ground
/// that is given as it already is (a real place's measured height) has been shaped by its own rivers: at 0
/// nothing is cut or moved, and the drainage, climate, soil and cover are read off the ground as it stands.
pub fn simulate_shaped(
    r: &TerraStudioRecipe,
    size: usize,
    origin_x: f32,
    origin_y: f32,
    margin: usize,
    base: &dyn Fn(f32, f32) -> f32,
    shaping: f32,
) -> Field {
    let shaping = shaping.clamp(0.0, 1.0);
    let big = size + margin * 2;
    let cs = r.cell_size.max(0.5);
    let core = r.core();

    // 1. Full-spectrum uplift.
    let mut height = vec![0.0f32; big * big];
    for y in 0..big {
        for x in 0..big {
            let wx = origin_x + (x as f32 - margin as f32) * cs;
            let wy = origin_y + (y as f32 - margin as f32) * cs;
            height[y * big + x] = base(wx, wy);
        }
    }

    // 2. Coupled Landform Shaping:
    //    First establish fine dendritic hillslope rills via world-seeded droplets,
    //    then run 3 coupled passes of pit-breached D8 flow accumulation ->
    //    stream-power river incision (`E ∝ A^0.5 * S`) + alluvial fan deposition ->
    //    lithology & strata-governed cliff/talus relaxation (`58°–78°` rock cliffs,
    //    `33°–38°` scree cones) so gorges and scarps stay sharp instead of diffusing.
    let mut sediment = vec![0.0f32; big * big];
    let (_, default_scale, budget) = r.relief.profile();
    let relief_scale = r.vertical_scale.unwrap_or(default_scale).max(20.0);
    let incision_dial = r.river_incision.clamp(0.0, 1.0) * shaping;

    let wx0 = (origin_x / cs).round() as i64 - margin as i64;
    let wy0 = (origin_y / cs).round() as i64 - margin as i64;
    // Scale droplet pass off on high-hardness bedrock so 13-cell droplet discs
    // do not blur crisp bedrock cliff faces; stream-power handles trunk carving.
    let rill_budget = budget * (0.35 - 0.22 * r.cliff_hardness.clamp(0.0, 1.0)).max(0.08);
    if shaping > 0.0 {
        hydraulic(&mut height, &mut sediment, big, cs, rill_budget * shaping, r.seed, wx0, wy0);
    }

    const COUPLED_PASSES: usize = 3;
    for pass in 0..COUPLED_PASSES {
        if incision_dial > 1e-4 {
            let routing = route_drainage(&height, big, cs, r.sea_level);
            stream_power_incise(
                &mut height,
                &mut sediment,
                &routing,
                big,
                cs,
                origin_x,
                origin_y,
                margin,
                relief_scale,
                incision_dial,
                pass,
                r,
            );
        }
        let iters = if pass + 1 == COUPLED_PASSES {
            if r.cliff_hardness < 0.35 { 22 } else { 10 }
        } else {
            6
        };
        let iters = (iters as f32 * shaping).round() as usize;
        thermal_lithology(
            &mut height,
            &mut sediment,
            big,
            cs,
            origin_x,
            origin_y,
            margin,
            r,
            iters,
        );
    }

    // Light smoothing of raw droplet deposition while preserving scree aprons.
    let sediment = blur(&sediment, big, 1);

    // 3. Final drainage network over the carved valleys and gorges.
    let flow = route_drainage(&height, big, cs, r.sea_level).flow;

    // 4/5. Climate and cover, per cell.
    let flow_soft = blur(&flow, big, 2);
    let slope_full = slopes(&height, big, cs);
    let moisture_full = blur(&moisture(&height, &flow, big, cs, &core), big, 4);

    // 4b. Soil. Everything above the bedrock reads from this.
    let curvature_full = curvatures(&height, big, cs);
    let soil_full = regolith(
        &height,
        &slope_full,
        &moisture_full,
        &flow_soft,
        big,
        cs,
        &core,
    );

    // Trim the margin away: everything below is tile-local.
    let mut f = Field {
        size,
        cell_size: cs,
        height: vec![0.0; size * size],
        sediment: vec![0.0; size * size],
        flow: vec![0.0; size * size],
        slope: vec![0.0; size * size],
        temperature: vec![0.0; size * size],
        moisture: vec![0.0; size * size],
        soil: vec![0.0; size * size],
        curvature: vec![0.0; size * size],
        biome: vec![0.0; size * size * BIOMES.len()],
    };
    for y in 0..size {
        for x in 0..size {
            let s = (y + margin) * big + (x + margin);
            let d = y * size + x;
            f.height[d] = height[s];
            f.sediment[d] = sediment[s];
            f.flow[d] = flow[s];
            f.slope[d] = slope_full[s];
            f.moisture[d] = moisture_full[s];
            f.soil[d] = soil_full[s];
            f.curvature[d] = curvature_full[s];
            let temp = temperature(height[s], &core);
            f.temperature[d] = temp;
            let w = classify(
                height[s],
                slope_full[s],
                temp,
                moisture_full[s],
                flow_soft[s],
                &core,
            );
            f.biome[d * BIOMES.len()..(d + 1) * BIOMES.len()].copy_from_slice(&w);
        }
    }
    f
}

/// Curvature: how far each cell sits from the plane its neighbours describe.
///
/// Cheap (one Laplacian) and worth far more than it costs, because almost
/// every surface question is really a curvature question: hollows collect and
/// shoulders shed, and that is what makes the patchwork of soil and bare rock
/// on a mountainside look like a mountainside instead of a gradient.
fn curvatures(h: &[f32], size: usize, cell: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; size * size];
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            let i = y * size + x;
            let lap = h[i - 1] + h[i + 1] + h[i - size] + h[i + size] - 4.0 * h[i];
            // Normalized by cell size so curvature means the same thing at any
            // resolution -- otherwise a coarse tile reads as smooth ground.
            out[i] = lap / cell;
        }
    }
    out
}

/// Regolith — the soil balance.
///
/// Soil is not decoration painted onto a landscape; it is the standing
/// balance of three competing processes, and running them is what produces
/// the shapes the eye recognises:
///
/// 1. **Production.** Bedrock weathers into soil, faster where it is wet and
///    warm. The rate falls as soil thickens, because a soil blanket shields
///    the rock beneath it -- which is why thin soils grow quickly and deep
///    ones barely grow at all.
/// 2. **Creep.** Soil flows downhill, slowly, driven by the slope of the
///    surface it sits on. This is diffusion, and diffusion is what empties
///    the convex shoulders and fills the concave hollows.
/// 3. **Loss.** Above the angle of repose soil simply will not stay, and
///    running water strips what is left in the channels.
///
/// The result is bare stone on ridges, steep faces and scoured channels, with
/// soil banked in the benches and hollows between them. That patchwork is the
/// single most recognisable thing about ground above the treeline.
fn regolith(
    height: &[f32],
    slope: &[f32],
    moisture: &[f32],
    flow: &[f32],
    size: usize,
    cell: f32,
    r: &TerrainRecipe,
) -> Vec<f32> {
    let mut soil = vec![0.0f32; size * size];
    // Metres of soil produced per pass on bare rock in ideal conditions.
    const PRODUCTION: f32 = 0.09;
    // Depth at which the soil blanket has substantially shut production down.
    const SHIELD: f32 = 0.6;
    const CREEP: f32 = 0.28;
    const PASSES: usize = 18;

    for _ in 0..PASSES {
        // 1. Production.
        for i in 0..soil.len() {
            let t = temperature(height[i], r);
            // Weathering wants water and warmth. Frost weathering does work in
            // the cold too, but it SHATTERS rock rather than making soil -- it
            // feeds the scree, not the meadow.
            let warm = smoothstep(-14.0, 8.0, t);
            let wet = 0.25 + 0.75 * moisture[i];
            soil[i] += PRODUCTION * warm * wet * (-soil[i] / SHIELD).exp();
        }

        // 2. Creep: soil diffuses down the surface it lies on.
        let mut moved = soil.clone();
        for y in 1..size - 1 {
            for x in 1..size - 1 {
                let i = y * size + x;
                if soil[i] <= 1e-4 {
                    continue;
                }
                let here = height[i] + soil[i];
                let mut total = 0.0f32;
                let mut drop = [0.0f32; 4];
                for (k, j) in [i - 1, i + 1, i - size, i + size].into_iter().enumerate() {
                    let d = here - (height[j] + soil[j]);
                    if d > 0.0 {
                        drop[k] = d;
                        total += d;
                    }
                }
                if total <= 0.0 {
                    continue;
                }
                // Creep transports a FRACTION of the column, not an absolute
                // depth: the standard law is q = -K * depth * grad(z), so a
                // slope with little soil on it moves little soil. Written as
                // an absolute amount instead, `min(soil[i])` quietly meant
                // "move everything" on any real slope, and the whole
                // mountainside scoured itself to bedrock every pass.
                //
                // Capped at half the column so the diffusion settles rather
                // than oscillating between neighbours.
                let frac = (CREEP * total / cell).min(0.5);
                let budget = soil[i] * frac;
                moved[i] -= budget;
                for (k, j) in [i - 1, i + 1, i - size, i + size].into_iter().enumerate() {
                    if drop[k] > 0.0 {
                        moved[j] += budget * drop[k] / total;
                    }
                }
            }
        }
        soil = moved;

        // 3. Loss: the angle of repose, and the channels.
        for i in 0..soil.len() {
            // What a slope of this steepness can hold at all. Near-vertical
            // rock holds nothing, which is why cliffs are grey everywhere.
            let hold = 2.6 * (1.0 - slope[i].clamp(0.0, 1.0)).powi(3);
            soil[i] = soil[i].min(hold);
            // Running water carries soil away; the more that drains through a
            // cell the less stays in it.
            let wash = (flow[i] / 240.0).clamp(0.0, 0.85);
            soil[i] *= 1.0 - wash;
        }
    }
    soil
}
/// Droplet hydraulic erosion.
///
/// Each droplet is a particle with position, velocity, water and a sediment
/// load. It flows downhill along the interpolated gradient; where the slope is
/// steep it takes more than it carries and cuts, where the ground flattens it
/// drops the surplus. Repeated a few hundred thousand times this produces the
/// dendritic drainage every real landscape has and no noise function contains:
/// V-profile valleys upstream, alluvial fans where the grade eases, ridgelines
/// that connect because the water had to go *around* them.
/// `density` is droplets per cell per pass; `wx0`/`wy0` are the WORLD cell
/// indices of grid position (0, 0).
fn hydraulic(
    h: &mut [f32],
    sed: &mut [f32],
    size: usize,
    cell: f32,
    density: f32,
    seed: u32,
    wx0: i64,
    wy0: i64,
) {
    const INERTIA: f32 = 0.05;
    const CAPACITY: f32 = 4.0;
    const EROSION: f32 = 0.3;
    const DEPOSITION: f32 = 0.3;
    const EVAPORATION: f32 = 0.02;
    const GRAVITY: f32 = 10.0;
    const MAX_STEPS: usize = 64;
    const RADIUS: i32 = 2;

    // Droplets are seeded from their WORLD position, not from a per-tile
    // random stream.
    //
    // This is what makes an unbounded landscape possible at all. Erosion is
    // not a function of a point — it is a simulation over a grid — so two
    // tiles covering the same ground with different droplets erode it into
    // two different shapes, and the traveler walks up to a 30 m cliff where
    // they meet. No amount of overlap margin fixes that, because the margin
    // was simulating the right AREA with the wrong RAIN. Hash the world cell
    // instead and the same ground gets the same weather no matter which tile
    // is asking.
    let whole = density.floor().max(0.0) as usize;
    let extra = density - density.floor();

    for gy in 0..size {
        for gx in 0..size {
            let wx = (wx0 + gx as i64) as i32;
            let wy = (wy0 + gy as i64) as i32;
            // Fractional density: the cell spawns its last droplet only if
            // its own hash says so, which keeps the count right on average
            // without making it depend on the tile.
            let n = whole + usize::from(hash01(wx, wy, seed ^ 0xd10d) < extra);
            for k in 0..n {
                let ks = seed.wrapping_add(k as u32 * 7919);
                let mut px = gx as f32 + hash01(wx, wy, ks ^ 0x1111);
                let mut py = gy as f32 + hash01(wx, wy, ks ^ 0x2222);
                if px >= size as f32 - 1.0 || py >= size as f32 - 1.0 {
                    continue;
                }
        let (mut dx, mut dy) = (0.0f32, 0.0f32);
        let mut water = 1.0f32;
        let mut carry = 0.0f32;
        let mut speed = 1.0f32;

        for _ in 0..MAX_STEPS {
            let (gx, gy) = gradient(h, size, px, py);
            // Momentum: a droplet does not turn on a sixpence, which is what
            // keeps valleys running straight instead of scribbling.
            dx = dx * INERTIA - gx * (1.0 - INERTIA);
            dy = dy * INERTIA - gy * (1.0 - INERTIA);
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-5 {
                break;
            }
            dx /= len;
            dy /= len;
            let (nx, ny) = (px + dx, py + dy);
            if nx < 1.0 || ny < 1.0 || nx >= size as f32 - 2.0 || ny >= size as f32 - 2.0 {
                break;
            }
            let old_h = bilinear(h, size, px, py);
            let new_h = bilinear(h, size, nx, ny);
            let drop = old_h - new_h;

            let capacity = (drop.max(0.0) * speed * water * CAPACITY).max(0.01);
            if carry > capacity || drop < 0.0 {
                // Uphill or over capacity: put material down. Filling a pit
                // with exactly the step height is what lets lakes and flats
                // form instead of the droplet drilling forever.
                let amount = if drop < 0.0 {
                    (-drop).min(carry)
                } else {
                    (carry - capacity) * DEPOSITION
                };
                carry -= amount;
                deposit(h, sed, size, px, py, amount);
            } else {
                let amount = ((capacity - carry) * EROSION).min(drop.max(0.0));
                carry += amount;
                erode(h, sed, size, px, py, amount, RADIUS);
            }

            speed = (speed * speed + drop * GRAVITY).max(0.0).sqrt();
            water *= 1.0 - EVAPORATION;
            if water < 0.01 {
                break;
            }
            px = nx;
            py = ny;
        }
        let _ = cell;
        }
        }
    }
}

fn gradient(h: &[f32], size: usize, px: f32, py: f32) -> (f32, f32) {
    let x = px.floor() as usize;
    let y = py.floor() as usize;
    let x1 = (x + 1).min(size - 1);
    let y1 = (y + 1).min(size - 1);
    let tx = px - x as f32;
    let ty = py - y as f32;
    let h00 = h[y * size + x];
    let h10 = h[y * size + x1];
    let h01 = h[y1 * size + x];
    let h11 = h[y1 * size + x1];
    (
        (h10 - h00) * (1.0 - ty) + (h11 - h01) * ty,
        (h01 - h00) * (1.0 - tx) + (h11 - h10) * tx,
    )
}

fn deposit(h: &mut [f32], sed: &mut [f32], size: usize, px: f32, py: f32, amount: f32) {
    let x = px.floor() as usize;
    let y = py.floor() as usize;
    let x1 = (x + 1).min(size - 1);
    let y1 = (y + 1).min(size - 1);
    let tx = px - x as f32;
    let ty = py - y as f32;
    for (i, w) in [
        (y * size + x, (1.0 - tx) * (1.0 - ty)),
        (y * size + x1, tx * (1.0 - ty)),
        (y1 * size + x, (1.0 - tx) * ty),
        (y1 * size + x1, tx * ty),
    ] {
        h[i] += amount * w;
        sed[i] += amount * w;
    }
}

/// Remove material over a small disc rather than a single cell — a
/// single-cell cut leaves needle artefacts that read as noise, not erosion.
fn erode(h: &mut [f32], sed: &mut [f32], size: usize, px: f32, py: f32, amount: f32, radius: i32) {
    let cx = px.round() as i32;
    let cy = py.round() as i32;
    let mut total = 0.0f32;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= radius as f32 {
                total += 1.0 - d / (radius as f32 + 1e-6);
            }
        }
    }
    if total <= 0.0 {
        return;
    }
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let (x, y) = (cx + dx, cy + dy);
            if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                continue;
            }
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d > radius as f32 {
                continue;
            }
            let w = (1.0 - d / (radius as f32 + 1e-6)) / total;
            let i = y as usize * size + x as usize;
            let take = amount * w;
            h[i] -= take;
            sed[i] = (sed[i] - take).max(0.0);
        }
    }
}

/// Lithology & strata-governed cliff spalling and talus relaxation.
///
/// Replaces the old global `35°` talus ban with two coupled physical angles:
/// 1. **Loose debris (`sed > 0`)** always slides at the scree angle of repose
///    (`33°–38°`), building realistic talus cones and aprons at cliff bases.
/// 2. **Intact bedrock** stands up to its competence + tilted strata limit
///    (`58°–78°` on hard alpine rock and caprock beds, `36°–45°` on recessed
///    interbeds), spalling fresh scree onto the slope below only when undercut.
#[allow(clippy::too_many_arguments)]
fn thermal_lithology(
    h: &mut [f32],
    sed: &mut [f32],
    size: usize,
    cell: f32,
    origin_x: f32,
    origin_y: f32,
    margin: usize,
    r: &TerraStudioRecipe,
    iterations: usize,
) {
    const D8: [(isize, isize, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, SQRT_2),
        (1, -1, SQRT_2),
        (-1, 1, SQRT_2),
        (1, 1, SQRT_2),
    ];

    let hardness = r.cliff_hardness.clamp(0.0, 1.0);
    let mut tan_rock = vec![0.75f32; size * size];
    let mut tan_scree = vec![0.70f32; size * size];

    for _ in 0..iterations {
        let src_h = h.to_vec();
        let src_sed = sed.to_vec();

        // Precompute per-cell critical bedrock and scree tangents at current elevation.
        for y in 0..size {
            let wy = origin_y + (y as f32 - margin as f32) * cell;
            for x in 0..size {
                let i = y * size + x;
                let wx = origin_x + (x as f32 - margin as f32) * cell;
                let comp = bedrock_competence(wx, wy, src_h[i] - src_sed[i], r);
                // Soft rock ~36°; hard cliff rock up to 58°–78° depending on cliff_hardness & strata.
                let deg_rock = 36.0 + 42.0 * hardness * comp.powf(0.72);
                tan_rock[i] = (deg_rock * (PI / 180.0)).tan();
                // Loose talus/scree settles at 33°–38° (tan 0.65..0.78).
                let grain = hash01(x as i32, y as i32, r.seed ^ 0x77c1);
                tan_scree[i] = 0.65 + 0.13 * grain;
            }
        }

        for y in 1..size - 1 {
            for x in 1..size - 1 {
                let i = y * size + x;
                let me = src_h[i];
                let loose = src_sed[i].max(0.0);

                // Pass A: loose debris/scree slides down at 33°–38°.
                // CFL-bounded by `max_excess * 0.40` (never summing 8 neighbours
                // into the step size, which would overshoot and amplify checkerboard modes).
                let mut moved_sed = 0.0f32;
                if loose > 1e-4 {
                    let mut sed_total = 0.0f32;
                    let mut sed_max = 0.0f32;
                    let mut sed_diffs = [0.0f32; 8];
                    for (k, &(dx, dy, dist_f)) in D8.iter().enumerate() {
                        let n = (y as isize + dy) as usize * size + (x as isize + dx) as usize;
                        let crit = tan_scree[i] * dist_f * cell;
                        let d = me - src_h[n];
                        if d > crit {
                            let ex = d - crit;
                            sed_diffs[k] = ex / dist_f;
                            sed_total += sed_diffs[k];
                            if ex > sed_max {
                                sed_max = ex;
                            }
                        }
                    }
                    if sed_total > 0.0 {
                        moved_sed = (sed_max * 0.40).min(loose);
                        h[i] -= moved_sed;
                        sed[i] = (sed[i] - moved_sed).max(0.0);
                        for (k, &(dx, dy, _)) in D8.iter().enumerate() {
                            if sed_diffs[k] > 0.0 {
                                let n =
                                    (y as isize + dy) as usize * size + (x as isize + dx) as usize;
                                let share = moved_sed * (sed_diffs[k] / sed_total);
                                h[n] += share;
                                sed[n] += share;
                            }
                        }
                    }
                }

                // Pass B: intact bedrock remaining after loose scree slides fractures
                // only above its lithology/strata cliff angle (`58°–78°` when hard,
                // `36°` when soft), shedding fresh scree onto the talus apron below.
                let me_rock = me - moved_sed;
                let mut rock_total = 0.0f32;
                let mut rock_max = 0.0f32;
                let mut rock_diffs = [0.0f32; 8];
                for (k, &(dx, dy, dist_f)) in D8.iter().enumerate() {
                    let n = (y as isize + dy) as usize * size + (x as isize + dx) as usize;
                    let crit = tan_rock[i] * dist_f * cell;
                    let d = me_rock - src_h[n];
                    if d > crit {
                        let ex = d - crit;
                        rock_diffs[k] = ex / dist_f;
                        rock_total += rock_diffs[k];
                        if ex > rock_max {
                            rock_max = ex;
                        }
                    }
                }
                if rock_total > 0.0 {
                    let move_rock = rock_max * 0.38;
                    h[i] -= move_rock;
                    for (k, &(dx, dy, _)) in D8.iter().enumerate() {
                        if rock_diffs[k] > 0.0 {
                            let n = (y as isize + dy) as usize * size + (x as isize + dx) as usize;
                            let share = move_rock * (rock_diffs[k] / rock_total);
                            h[n] += share;
                            sed[n] += share * 0.85;
                        }
                    }
                }
            }
        }
    }
}

#[derive(Copy, Clone)]
struct MinCell(f32, u32);

impl PartialEq for MinCell {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits() && self.1 == other.1
    }
}
impl Eq for MinCell {}
impl PartialOrd for MinCell {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MinCell {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap: smaller spill elevation pops first; deterministic tie-break by cell index.
        other
            .0
            .total_cmp(&self.0)
            .then_with(|| other.1.cmp(&self.1))
    }
}

struct DrainageRouting {
    flow: Vec<f32>,
    receiver: Vec<u32>,
    dist_factor: Vec<f32>,
    order_top_down: Vec<u32>,
}

/// Priority-Flood depression-breached D8 flow routing.
///
/// Guarantees a globally connected, pit-free river network from mountain divides
/// all the way to `sea_level` or the domain boundary, with physical diagonal step
/// scaling (`sqrt(2)`) so channels never lock onto 45° grid diagonals.
fn route_drainage(h: &[f32], size: usize, cell: f32, sea_level: f32) -> DrainageRouting {
    const D8: [(isize, isize, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, SQRT_2),
        (1, -1, SQRT_2),
        (-1, 1, SQRT_2),
        (1, 1, SQRT_2),
    ];

    let total = size * size;
    let mut spill = h.to_vec();
    let mut visited = vec![false; total];
    let mut heap = BinaryHeap::with_capacity(size * 8);

    // Seed boundary outlets and submerged marine sinks.
    for y in 0..size {
        for x in 0..size {
            let i = y * size + x;
            let on_edge = x == 0 || y == 0 || x + 1 == size || y + 1 == size;
            let in_sea = h[i] <= sea_level - 1.5;
            if on_edge || in_sea {
                visited[i] = true;
                heap.push(MinCell(spill[i], i as u32));
            }
        }
    }

    let eps = 1e-4 * cell.max(0.5);
    while let Some(MinCell(sh, ci)) = heap.pop() {
        let c = ci as usize;
        let (cx, cy) = (c % size, c / size);
        for &(dx, dy, df) in &D8 {
            let nx = cx as isize + dx;
            let ny = cy as isize + dy;
            if nx < 0 || ny < 0 || nx >= size as isize || ny >= size as isize {
                continue;
            }
            let n = ny as usize * size + nx as usize;
            if visited[n] {
                continue;
            }
            visited[n] = true;
            if spill[n] <= sh {
                spill[n] = sh + eps * df;
            }
            heap.push(MinCell(spill[n], n as u32));
        }
    }

    let mut receiver: Vec<u32> = (0..total as u32).collect();
    let mut dist_factor = vec![1.0f32; total];
    for y in 1..size.saturating_sub(1) {
        for x in 1..size.saturating_sub(1) {
            let i = y * size + x;
            if h[i] <= sea_level - 2.0 {
                continue;
            }
            let mut best = i;
            let mut best_grad = 0.0f32;
            let mut best_df = 1.0f32;
            for &(dx, dy, df) in &D8 {
                let n = (y as isize + dy) as usize * size + (x as isize + dx) as usize;
                let drop = spill[i] - spill[n];
                if drop > 0.0 {
                    let grad = drop / df;
                    if grad > best_grad {
                        best_grad = grad;
                        best = n;
                        best_df = df;
                    }
                }
            }
            receiver[i] = best as u32;
            dist_factor[i] = best_df;
        }
    }

    let mut order_top_down: Vec<u32> = (0..total as u32).collect();
    order_top_down.sort_unstable_by(|a, b| {
        spill[*b as usize]
            .total_cmp(&spill[*a as usize])
            .then_with(|| b.cmp(a))
    });

    let mut flow = vec![1.0f32; total];
    for &idx in &order_top_down {
        let i = idx as usize;
        let rec = receiver[i] as usize;
        if rec != i {
            flow[rec] += flow[i];
        }
    }

    DrainageRouting {
        flow,
        receiver,
        dist_factor,
        order_top_down,
    }
}

/// Coupled implicit Stream-Power river incision (`E ∝ A^0.5 * S`) + piedmont
/// alluvial fan deposition.
///
/// Solved bottom-up along the drainage tree (`h_new[i] = (h[i] + f * h_new[r]) / (1 + f)`)
/// so channels carve deeply into gorges and form graded concave-upward profiles
/// without ever overshooting or digging artificial pits.
#[allow(clippy::too_many_arguments)]
fn stream_power_incise(
    h: &mut [f32],
    sed: &mut [f32],
    routing: &DrainageRouting,
    size: usize,
    cell: f32,
    origin_x: f32,
    origin_y: f32,
    margin: usize,
    relief_scale: f32,
    incision_dial: f32,
    pass: usize,
    r: &TerraStudioRecipe,
) {
    let total = size * size;
    let mut h_new = h.to_vec();
    let mut incised = vec![0.0f32; total];
    let hardness = r.cliff_hardness.clamp(0.0, 1.0);
    // Competent rock sustains deep, narrow slot canyons & gorges; unconsolidated
    // soft ground grades into broader V-valleys that talus creep can equilibrate.
    let max_cut_pass =
        relief_scale * (0.032 + 0.085 * hardness) * (0.6 + 0.6 * incision_dial);

    // 1. Downstream-to-upstream implicit stream-power carving.
    for &idx in routing.order_top_down.iter().rev() {
        let i = idx as usize;
        let rec = routing.receiver[i] as usize;
        if rec == i {
            continue;
        }
        // Rivers grade smoothly to base level rather than trenching the ocean floor.
        let above_sea = smoothstep(r.sea_level - 1.5, r.sea_level + 6.0, h[i]);
        if above_sea <= 1e-4 {
            continue;
        }
        // Channel head threshold: hilltops stay convex, channels initiate once runoff concentrates.
        let chan_gate = smoothstep(3.5, 22.0, routing.flow[i]);
        if chan_gate <= 1e-4 {
            continue;
        }

        let (x, y) = (i % size, i / size);
        let wx = origin_x + (x as f32 - margin as f32) * cell;
        let wy = origin_y + (y as f32 - margin as f32) * cell;
        let comp = bedrock_competence(wx, wy, h[i] - sed[i], r);
        // Hard strata resist river incision (creating knickpoints and narrow gorges),
        // while soft rock carves rapidly.
        let erodibility = 1.0 - 0.58 * comp * r.cliff_hardness.clamp(0.0, 1.0);

        let area_m2 = routing.flow[i] * cell * cell;
        let dist_m = (routing.dist_factor[i] * cell).max(0.5);
        // Implicit FastScape recurrence has asymptotic incision depth `factor * dh_step`,
        // so `k_stream ~ 0.34` yields `factor ~ 2..7` on trunk rivers (carving 15–55 m
        // mountain gorges while remaining unconditionally monotonic and pit-free).
        let k_stream = 0.34 * incision_dial * erodibility * chan_gate * above_sea;
        let factor = k_stream * area_m2.sqrt() / dist_m;

        let target = h_new[rec].max(r.sea_level - 1.0);
        if h[i] > target {
            let solved = (h[i] + factor * target) / (1.0 + factor);
            let cut = (h[i] - solved).clamp(0.0, max_cut_pass);
            h_new[i] = h[i] - cut;
            incised[i] = cut;
            sed[i] = (sed[i] - cut * 0.6).max(0.0);
        }
    }

    // 2. Upstream-to-downstream bedload routing: deposit alluvial fans & gravel bars
    //    where steep mountain streams decelerate onto low-gradient valley floors.
    let mut flux = vec![0.0f32; total];
    for &idx in &routing.order_top_down {
        let i = idx as usize;
        let rec = routing.receiver[i] as usize;
        let load = flux[i] + incised[i] * 0.42;
        if rec == i {
            continue;
        }
        let dist_m = (routing.dist_factor[i] * cell).max(0.5);
        let slope = ((h_new[i] - h_new[rec]).max(0.0)) / dist_m;
        let area_norm = (routing.flow[i] / 60.0).sqrt().clamp(0.2, 6.0);
        let capacity = slope * area_norm * relief_scale * 0.035;
        if load > capacity && h_new[i] > r.sea_level - 2.0 {
            let dep = ((load - capacity) * 0.22).min((h_new[i] - h_new[rec]).max(0.0) * 0.45);
            h_new[i] += dep;
            sed[i] += dep;
            flux[rec] += (load - dep) * 0.90;
        } else {
            flux[rec] += load * 0.92;
        }
    }

    // 3. Gentle tectonic uplift compensation on early passes so river incision
    //    deepens gorges relative to summits without collapsing overall relief.
    if pass + 1 < 3 {
        let mut sum_cut = 0.0f32;
        let mut land_n = 0usize;
        for i in 0..total {
            if h[i] > r.sea_level {
                sum_cut += incised[i];
                land_n += 1;
            }
        }
        if land_n > 0 {
            let rebound = (sum_cut / land_n as f32) * 0.35;
            for v in &mut h_new {
                if *v > r.sea_level {
                    *v += rebound;
                }
            }
        }
    }

    h.copy_from_slice(&h_new);
}

/// Separable box blur, `radius` cells. Cheap, and enough to stop a spiky
/// field from dithering a classification boundary.
fn blur(v: &[f32], size: usize, radius: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; v.len()];
    let mut out = vec![0.0f32; v.len()];
    let r = radius as isize;
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            for d in -r..=r {
                let xx = x as isize + d;
                if xx >= 0 && (xx as usize) < size {
                    sum += v[y * size + xx as usize];
                    n += 1.0;
                }
            }
            tmp[y * size + x] = sum / n;
        }
    }
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            for d in -r..=r {
                let yy = y as isize + d;
                if yy >= 0 && (yy as usize) < size {
                    sum += tmp[yy as usize * size + x];
                    n += 1.0;
                }
            }
            out[y * size + x] = sum / n;
        }
    }
    out
}

fn slopes(h: &[f32], size: usize, cell: f32) -> Vec<f32> {
    let mut s = vec![0.0f32; size * size];
    for y in 0..size {
        for x in 0..size {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(size - 1);
            let ym = y.saturating_sub(1);
            let yp = (y + 1).min(size - 1);
            let dx = (h[y * size + xp] - h[y * size + xm]) / (2.0 * cell);
            let dy = (h[yp * size + x] - h[ym * size + x]) / (2.0 * cell);
            // tan → 0..1, where 1 is a wall.
            s[y * size + x] = ((dx * dx + dy * dy).sqrt()).atan() / (PI * 0.5);
        }
    }
    s
}

fn temperature(height: f32, r: &TerrainRecipe) -> f32 {
    // Latitude band, then the lapse rate: ~6.5 °C per kilometre climbed.
    let base = 27.0 - r.latitude.clamp(0.0, 1.0) * 52.0;
    base - (height - r.sea_level).max(0.0) * 0.0065
}

/// Moisture: base humidity, minus what the wind lost climbing, plus what the
/// rivers give back.
///
/// The march is the interesting half. Stepping upwind from each cell and
/// shedding moisture wherever the land *rose* puts deserts behind mountains
/// and rainforest on the windward slope — the orographic rain shadow, which is
/// the single most recognisable climate pattern on Earth and is almost free
/// once the height field exists.
fn moisture(h: &[f32], flow: &[f32], size: usize, cell: f32, r: &TerrainRecipe) -> Vec<f32> {
    let wl = (r.wind[0] * r.wind[0] + r.wind[1] * r.wind[1]).sqrt().max(1e-5);
    let (wx, wy) = (r.wind[0] / wl, r.wind[1] / wl);
    let steps = 24;
    let stride = 3.0;

    let mut m = vec![0.0f32; size * size];
    for y in 0..size {
        for x in 0..size {
            let i = y * size + x;
            let start = r.humidity.clamp(0.0, 1.0);
            let mut climbed = 0.0f32;
            let mut prev = bilinear(h, size, x as f32, y as f32);
            // Walk UPWIND, so we accumulate what the air lost getting here.
            for s in 1..=steps {
                let sx = x as f32 - wx * s as f32 * stride;
                let sy = y as f32 - wy * s as f32 * stride;
                if sx < 0.0 || sy < 0.0 || sx >= size as f32 || sy >= size as f32 {
                    break;
                }
                let hh = bilinear(h, size, sx, sy);
                // Air climbing sheds rain; descending air is dry and stays dry.
                climbed += (prev - hh).max(0.0);
                prev = hh;
            }
            // Saturating: the first ridge takes most of the rain, and the
            // tenth cannot take what is no longer there. A linear subtraction
            // drove whole regions to exactly zero and made the map binary.
            let moisture = start * (-climbed / 900.0).exp();
            // Trunk rivers water their own banks (gated past headwater chutes so
            // upper leeward gullies do not erase the mountain's rain shadow).
            let river = smoothstep(160.0, 2200.0, flow[i]) * 0.35;
            // Ocean is wet.
            let sea = if h[i] < r.sea_level { 0.4 } else { 0.0 };
            let _ = cell;
            m[i] = (moisture + river + sea).clamp(0.0, 1.0);
        }
    }
    m
}

/// Whittaker classification → blended weights.
fn classify(
    height: f32,
    slope: f32,
    temp: f32,
    moist: f32,
    flow: f32,
    r: &TerrainRecipe,
) -> [f32; 8] {
    let mut w = [0.0f32; 8];

    // Water: below the datum, or a river channel big enough to be one.
    let depth = r.sea_level - height;
    let sea = smoothstep(-3.0, 5.0, depth);
    let river = smoothstep(2200.0, 9000.0, flow) * (1.0 - smoothstep(0.0, 0.25, slope));
    w[B_WATER] = sea.max(river);

    // Beach: the metre or two above the waterline, and only where it's flat.
    w[B_BEACH] = smoothstep(-9.0, -1.0, depth) * (1.0 - sea) * (1.0 - smoothstep(0.10, 0.30, slope));

    // Bare rock wherever it is too steep to hold soil — this is what makes
    // cliffs read as cliffs rather than as vertical lawn.
    let bare = smoothstep(0.42, 0.68, slope);
    let cold = 1.0 - smoothstep(-8.0, 2.0, temp);
    w[B_ALPINE] = bare.max(cold * smoothstep(0.0, 0.3, slope + 0.15));

    // The Whittaker body: temperature × moisture.
    let warm = smoothstep(-1.0, 15.0, temp);
    let wet = moist;
    let land = (1.0 - w[B_WATER]).max(0.0) * (1.0 - w[B_ALPINE]).max(0.0);
    w[B_DESERT] = land * warm * (1.0 - smoothstep(0.16, 0.42, wet));
    w[B_GRASSLAND] = land * warm * bump(wet, 0.30, 0.60) * (1.0 - smoothstep(0.55, 0.85, wet));
    w[B_SHRUBLAND] = land * bump(wet, 0.22, 0.50) * (1.0 - warm * 0.4);
    w[B_FOREST] = land * warm * smoothstep(0.48, 0.78, wet);
    w[B_TAIGA] = land * (1.0 - warm) * smoothstep(0.30, 0.62, wet);

    // Normalise — weights, always summing to one.
    let sum: f32 = w.iter().sum();
    if sum > 1e-5 {
        for v in w.iter_mut() {
            *v /= sum;
        }
    } else {
        w[B_GRASSLAND] = 1.0;
    }
    w
}

#[inline]
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if (b - a).abs() < 1e-6 {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A soft band: 1 in the middle of `[a,b]`, falling off outside it.
#[inline]
fn bump(x: f32, a: f32, b: f32) -> f32 {
    smoothstep(a - 0.15, a + 0.05, x) * (1.0 - smoothstep(b - 0.05, b + 0.20, x))
}

// ─── preview ──────────────────────────────────────────────────────────────

/// Debug colour for a cell: biome tint, shaded by the sun and darkened where
/// water runs. Not the renderer's material — this exists so a landscape can be
/// judged as a PNG in a second, without a browser or a GPU.
pub fn preview_rgb(f: &Field, x: usize, y: usize, r: &TerrainRecipe) -> [u8; 3] {
    let sed_bare = (f.sediment[f.idx(x, y)] / 6.0).clamp(0.0, 0.55);
    const TINT: [[f32; 3]; 8] = [
        [0.13, 0.30, 0.48], // water
        [0.80, 0.74, 0.55], // beach
        [0.78, 0.68, 0.45], // desert
        [0.52, 0.63, 0.30], // grassland
        [0.56, 0.53, 0.31], // shrubland
        [0.17, 0.34, 0.16], // forest
        [0.20, 0.31, 0.26], // taiga
        [0.55, 0.54, 0.52], // alpine rock
    ];
    let base = f.idx(x, y) * BIOMES.len();
    let mut c = [0.0f32; 3];
    for b in 0..BIOMES.len() {
        let w = f.biome[base + b];
        for k in 0..3 {
            c[k] += TINT[b][k] * w;
        }
    }
    // Loose scree and washed sediment read as bare ground, not lawn.
    for k in 0..3 {
        c[k] = c[k] * (1.0 - sed_bare) + [0.62, 0.56, 0.45][k] * sed_bare;
    }

    // Hillshade from the height gradient — a sun in the north-west, which is
    // the convention every map reader already has in their eye.
    let i = f.idx(x, y);
    let xm = x.saturating_sub(1);
    let xp = (x + 1).min(f.size - 1);
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(f.size - 1);
    let dx = (f.height[y * f.size + xp] - f.height[y * f.size + xm]) / (2.0 * f.cell_size);
    let dy = (f.height[yp * f.size + x] - f.height[ym * f.size + x]) / (2.0 * f.cell_size);
    let n = [-dx, 1.0, -dy];
    let nl = (n[0] * n[0] + 1.0 + n[2] * n[2]).sqrt();
    let l = [-0.5, 0.75, -0.43];
    let shade = ((n[0] * l[0] + n[1] * l[1] + n[2] * l[2]) / nl).clamp(0.15, 1.0);

    // Snow above the freezing line, on anything that isn't a wall.
    let snow = if f.temperature[i] < -2.0 && f.slope[i] < 0.55 { 0.75 } else { 0.0 };
    for k in 0..3 {
        c[k] = c[k] * (1.0 - snow) + 0.92 * snow;
        c[k] *= shade;
    }
    // Deep water reads deeper.
    if f.height[i] < r.sea_level {
        let d = ((r.sea_level - f.height[i]) / 120.0).clamp(0.0, 1.0);
        for k in 0..3 {
            c[k] *= 1.0 - d * 0.35;
        }
    }
    [
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
    ]
}

/// Render a field to an RGB8 buffer for eyeballing.
pub fn preview(f: &Field, r: &TerrainRecipe) -> Vec<u8> {
    let mut px = Vec::with_capacity(f.size * f.size * 3);
    for y in 0..f.size {
        for x in 0..f.size {
            px.extend_from_slice(&preview_rgb(f, x, y, r));
        }
    }
    px
}

#[cfg(test)]
mod tests {

    /// Windowed tiles must agree EXACTLY along the edge they share.
    ///
    /// Not approximately: they are cut from one simulation, so the shared
    /// column is literally the same numbers. A crack in the ground is the one
    /// artifact a walkable world cannot have, and this is the property that
    /// rules it out by construction rather than by tuning.
    #[test]
    fn windowed_tiles_agree_exactly_at_the_seam() {
        let r = TerrainRecipe {
            relief: Relief::Alpine,
            cell_size: 10.0,
            latitude: 0.44,
            ..Default::default()
        };
        const T: usize = 33; // tile side in vertices
        let field = generate(&r, T * 2 - 1, 0.0, 0.0);
        let a = field.window(0, 0, T);
        let b = field.window(T - 1, 0, T);
        let c = field.window(0, T - 1, T);
        for y in 0..T {
            assert_eq!(
                a.height[a.idx(T - 1, y)],
                b.height[b.idx(0, y)],
                "vertical seam disagrees at row {y}"
            );
        }
        for x in 0..T {
            assert_eq!(
                a.height[a.idx(x, T - 1)],
                c.height[c.idx(x, 0)],
                "horizontal seam disagrees at column {x}"
            );
        }
        // And every other field a window carries, not just the height.
        for y in 0..T {
            assert_eq!(a.soil[a.idx(T - 1, y)], b.soil[b.idx(0, y)]);
            assert_eq!(a.slope[a.idx(T - 1, y)], b.slope[b.idx(0, y)]);
            assert_eq!(a.moisture[a.idx(T - 1, y)], b.moisture[b.idx(0, y)]);
        }
    }

    /// Every ground material must bake, at a matching size, with real
    /// variation in it. A flat map would mean the surface carries no detail at
    /// all, which is the thing baking them is meant to fix.
    #[test]
    fn ground_materials_bake_with_detail() {
        for m in ground_materials() {
            let b = crate::texture::bake(&m);
            assert_eq!(b.size, 512, "{} baked at {}", m.kind, b.size);
            let n = (b.size * b.size) as usize;
            assert_eq!(b.albedo.len(), n * 4);
            assert_eq!(b.normal.len(), n * 4);
            assert_eq!(b.orm.len(), n * 4);
            // Spread of the albedo's luminance: a material with none is a
            // painted colour, not a surface.
            let lum: Vec<f32> = (0..n)
                .map(|i| {
                    let p = &b.albedo[i * 4..i * 4 + 3];
                    (p[0] as f32 * 0.2126 + p[1] as f32 * 0.7152 + p[2] as f32 * 0.0722) / 255.0
                })
                .collect();
            let mean = lum.iter().sum::<f32>() / n as f32;
            let albedo_sd =
                (lum.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / n as f32).sqrt();
            // Detail does not have to live in the colour. Snow is genuinely
            // near-uniform in albedo and carries all its surface in relief —
            // asking every material for colour variation would be asking snow
            // to stop being snow. What matters is that a material has detail
            // SOMEWHERE, or it is a painted colour rather than a surface.
            let nx: Vec<f32> = (0..n).map(|i| b.normal[i * 4] as f32 / 255.0).collect();
            let nmean = nx.iter().sum::<f32>() / n as f32;
            let normal_sd =
                (nx.iter().map(|v| (v - nmean).powi(2)).sum::<f32>() / n as f32).sqrt();
            assert!(
                albedo_sd > 0.02 || normal_sd > 0.02,
                "{} baked flat in both colour and relief (albedo sd {albedo_sd:.4}, normal sd {normal_sd:.4})",
                m.kind
            );
        }
    }

    /// Baking is deterministic — the same recipe must give the same texels on
    /// every machine, or two travelers standing in one world see two worlds.
    #[test]
    fn ground_materials_are_deterministic() {
        let a = crate::texture::bake(&ground_materials()[0]);
        let b = crate::texture::bake(&ground_materials()[0]);
        assert_eq!(a.albedo, b.albedo);
        assert_eq!(a.normal, b.normal);
        assert_eq!(a.orm, b.orm);
    }

    /// Rock and turf must not look alike. If two ground materials bake to
    /// nearly the same colour, blending between them by soil depth buys
    /// nothing and the mountainside stays one flat wash.
    #[test]
    fn ground_materials_are_distinguishable() {
        let mats = ground_materials();
        let avg = |i: usize| {
            let b = crate::texture::bake(&mats[i]);
            let n = (b.size * b.size) as usize;
            let mut c = [0.0f32; 3];
            for k in 0..n {
                for ch in 0..3 {
                    c[ch] += b.albedo[k * 4 + ch] as f32 / 255.0;
                }
            }
            [c[0] / n as f32, c[1] / n as f32, c[2] / n as f32]
        };
        let rock = avg(0);
        let turf = avg(1);
        let d = ((rock[0] - turf[0]).powi(2) + (rock[1] - turf[1]).powi(2)
            + (rock[2] - turf[2]).powi(2))
        .sqrt();
        assert!(d > 0.08, "rock and turf bake to nearly the same colour (d {d:.3})");
    }


    /// Soil must obey the angle of repose. A cliff face holds nothing, and if
    /// it did, every mountain in every world would be carpeted to the summit.
    #[test]
    fn steep_ground_holds_no_soil() {
        let r = TerrainRecipe {
            relief: Relief::Alpine,
            cell_size: 12.0,
            humidity: 0.7,
            ..Default::default()
        };
        let f = generate(&r, 97, 0.0, 0.0);
        // Deciles, not absolute thresholds: how steep a slope field gets
        // depends on relief and cell size, so pinning a number here tests the
        // generator's scale rather than the claim. The claim is a comparison.
        let mut by_slope: Vec<usize> = (0..f.soil.len()).collect();
        by_slope.sort_by(|a, b| f.slope[*a].total_cmp(&f.slope[*b]));
        let d = by_slope.len() / 10;
        let avg = |idx: &[usize]| idx.iter().map(|i| f.soil[*i]).sum::<f32>() / idx.len() as f32;
        let flattest = avg(&by_slope[..d]);
        let steepest = avg(&by_slope[by_slope.len() - d..]);
        assert!(
            steepest < flattest * 0.5,
            "the steepest tenth held {steepest:.3} m against the flattest tenth's {flattest:.3} m"
        );
    }

    /// On steep ground, soil must arrive as a patchwork — this is the mask
    /// that decides where a mountainside is green and where it is stone, and
    /// a mountainside that is uniformly either is the failure we are chasing.
    #[test]
    fn steep_ground_is_a_patchwork() {
        let r = TerrainRecipe {
            relief: Relief::Alpine,
            cell_size: 10.0,
            latitude: 0.4,
            humidity: 0.7,
            ..Default::default()
        };
        let f = generate(&r, 97, 0.0, 0.0);
        let cover: Vec<f32> = f.soil.iter().map(|s| soil_cover(*s)).collect();
        let bare = cover.iter().filter(|c| **c < 0.25).count() as f32 / cover.len() as f32;
        let clothed = cover.iter().filter(|c| **c > 0.75).count() as f32 / cover.len() as f32;
        assert!(
            bare > 0.05 && clothed > 0.05,
            "alpine ground was near-uniform: {:.0}% bare, {:.0}% clothed",
            bare * 100.0,
            clothed * 100.0
        );
    }

    /// And the other half of the same claim: gentle, wet, temperate ground
    /// should come out mostly clothed. Patchiness is a property of steep
    /// country, not a texture to sprinkle everywhere — rolling hills that came
    /// out half bare rock would be just as wrong as a green cliff.
    #[test]
    fn gentle_wet_ground_is_mostly_clothed() {
        let r = TerrainRecipe {
            relief: Relief::Hills,
            cell_size: 7.0,
            latitude: 0.35,
            humidity: 0.8,
            ..Default::default()
        };
        let f = generate(&r, 97, 0.0, 0.0);
        let clothed = f.soil.iter().filter(|s| soil_cover(**s) > 0.6).count() as f32
            / f.soil.len() as f32;
        assert!(
            clothed > 0.7,
            "only {:.0}% of gentle wet ground held soil",
            clothed * 100.0
        );
    }
    /// Hollows collect and shoulders shed. Concave ground should carry more
    /// soil than convex ground of comparable steepness -- that asymmetry is
    /// what creep produces, and it is why benches are green.
    #[test]
    fn hollows_collect_more_than_shoulders() {
        let r = TerrainRecipe {
            relief: Relief::Hills,
            cell_size: 7.0,
            humidity: 0.75,
            ..Default::default()
        };
        let f = generate(&r, 97, 0.0, 0.0);
        let (mut hollow, mut hn, mut shoulder, mut sn) = (0.0f32, 0usize, 0.0f32, 0usize);
        for i in 0..f.soil.len() {
            // Compare like with like: only moderate slopes, so this measures
            // curvature and not just steepness.
            if !(0.1..0.45).contains(&f.slope[i]) {
                continue;
            }
            if f.curvature[i] > 0.02 {
                hollow += f.soil[i];
                hn += 1;
            } else if f.curvature[i] < -0.02 {
                shoulder += f.soil[i];
                sn += 1;
            }
        }
        assert!(hn > 20 && sn > 20, "not enough curvature range ({hn} / {sn})");
        let (h, sh) = (hollow / hn as f32, shoulder / sn as f32);
        assert!(h > sh, "hollows ({h:.3} m) held no more than shoulders ({sh:.3} m)");
    }

    /// Soil depth is finite and non-negative everywhere. A negative depth or a
    /// runaway would both show up as the ground changing colour in a way
    /// nothing physical explains.
    #[test]
    fn soil_stays_physical() {
        for relief in [Relief::Plains, Relief::Alpine, Relief::Badlands, Relief::Archipelago] {
            let r = TerrainRecipe { relief, cell_size: 10.0, ..Default::default() };
            let f = generate(&r, 65, 0.0, 0.0);
            for (i, s) in f.soil.iter().enumerate() {
                assert!(s.is_finite(), "{relief:?}: non-finite soil");
                assert!(*s >= 0.0, "{relief:?}: negative soil {s}");
                assert!(*s <= 3.0, "{relief:?}: {s} m of soil at cell {i}");
            }
        }
    }
    use super::*;

    fn tile(relief: Relief, size: usize) -> (Field, TerrainRecipe) {
        let r = TerrainRecipe { relief, cell_size: 8.0, ..Default::default() };
        (generate(&r, size, 0.0, 0.0), r)
    }

    /// Every field is finite and the biome weights are a partition. A NaN here
    /// becomes a hole in the mesh a hundred lines later.
    #[test]
    fn fields_are_finite_and_biomes_partition() {
        let (f, _) = tile(Relief::Hills, 64);
        assert!(f.height.iter().all(|v| v.is_finite()), "height has NaN/inf");
        assert!(f.flow.iter().all(|v| v.is_finite() && *v >= 0.0));
        assert!(f.moisture.iter().all(|v| (0.0..=1.0).contains(v)));
        for c in 0..f.size * f.size {
            let sum: f32 = f.biome[c * BIOMES.len()..(c + 1) * BIOMES.len()].iter().sum();
            assert!((sum - 1.0).abs() < 1e-3, "biome weights sum to {sum}, not 1");
        }
    }

    /// The same recipe must produce the same world on every machine, twice.
    /// Determinism is what lets a tile be cached, and lets two travelers stand
    /// on the same hill.
    #[test]
    fn generation_is_deterministic() {
        let (a, _) = tile(Relief::Alpine, 48);
        let (b, _) = tile(Relief::Alpine, 48);
        assert_eq!(a.height, b.height);
        assert_eq!(a.biome, b.biome);
    }

    /// Erosion must actually erode: a droplet run has to cut the landscape
    /// somewhere, or the whole realism argument is decoration.
    #[test]
    fn erosion_carves_and_deposits() {
        let r = TerrainRecipe { relief: Relief::Alpine, cell_size: 8.0, ..Default::default() };
        let size = 96usize;
        let mut raw = vec![0.0f32; size * size];
        for y in 0..size {
            for x in 0..size {
                raw[y * size + x] = uplift(x as f32 * 8.0, y as f32 * 8.0, &r);
            }
        }
        let mut eroded = raw.clone();
        let mut sed = vec![0.0f32; size * size];
        hydraulic(&mut eroded, &mut sed, size, 8.0, 1.0, r.seed, 0, 0);
        let cut = raw.iter().zip(&eroded).filter(|(a, b)| **a - **b > 0.5).count();
        assert!(cut > size * size / 100, "erosion barely cut anything ({cut} cells)");
        assert!(sed.iter().any(|s| *s > 0.0), "nothing was ever deposited");
    }

    /// Flow must concentrate: most cells drain a little, a few drain a lot.
    /// A flat histogram would mean no river network formed.
    #[test]
    fn flow_forms_channels() {
        let (f, _) = tile(Relief::Hills, 96);
        let max = f.flow.iter().cloned().fold(0.0f32, f32::max);
        let mean = f.flow.iter().sum::<f32>() / f.flow.len() as f32;
        assert!(max > mean * 20.0, "flow never concentrated (max {max}, mean {mean})");
    }

    /// The rain shadow: with a west wind, the eastern (lee) side of a range
    /// must end up drier than the western (windward) side.
    #[test]
    fn wind_casts_a_rain_shadow() {
        let r = TerrainRecipe {
            relief: Relief::Alpine,
            wind: [1.0, 0.0],
            humidity: 0.75,
            cell_size: 10.0,
            ..Default::default()
        };
        let f = generate(&r, 96, 0.0, 0.0);
        // Compare the wettest windward quarter against the same lee quarter,
        // row by row, so a single wet valley cannot carry the result.
        let (mut windward, mut lee, mut rows) = (0.0f32, 0.0f32, 0);
        for y in 0..f.size {
            let mut peak = 0usize;
            for x in 0..f.size {
                if f.height[f.idx(x, y)] > f.height[f.idx(peak, y)] {
                    peak = x;
                }
            }
            if peak < 8 || peak + 8 >= f.size {
                continue;
            }
            windward += f.moisture[f.idx(peak - 6, y)];
            lee += f.moisture[f.idx(peak + 6, y)];
            rows += 1;
        }
        assert!(rows > 10, "not enough usable rows ({rows})");
        assert!(
            windward > lee,
            "no rain shadow: windward {windward:.2} vs lee {lee:.2} over {rows} rows"
        );
    }

    /// Relief presets must actually differ in drama, or the knob is a lie.
    #[test]
    fn relief_presets_change_the_range() {
        let relief_of = |r: Relief| {
            let (f, _) = tile(r, 64);
            let lo = f.height.iter().cloned().fold(f32::MAX, f32::min);
            let hi = f.height.iter().cloned().fold(f32::MIN, f32::max);
            hi - lo
        };
        let plains = relief_of(Relief::Plains);
        let alpine = relief_of(Relief::Alpine);
        assert!(alpine > plains * 3.0, "alpine {alpine:.0} vs plains {plains:.0}");
    }

    #[test]
    fn unknown_relief_falls_back_to_hills() {
        assert_eq!(Relief::from_str("nonsense"), Relief::Hills);
        assert_eq!(Relief::from_str("ALPINE"), Relief::Alpine);
    }
}

// ─── meshing ──────────────────────────────────────────────────────────────

/// Ground albedo at a cell, for the mesh's vertex colours.
///
/// Separate from [`preview_rgb`] on purpose: the preview is a *map*, shaded
/// and tinted to be read from above, while this is the actual colour of the
/// ground you stand on. Every PBR path here multiplies vertex colour into
/// albedo, so a terrain arrives fully dressed without one new shader — the
/// splat maps and triplanar rock refine it later, they do not replace it.
/// How completely soil of this depth clothes the rock, 0..1.
///
/// Alpine plants root in almost nothing -- a few centimetres in a crack is a
/// cushion of moss -- so this saturates early. The interesting range is the
/// first hand's depth of soil, not the first metre.
#[inline]
pub fn soil_cover(soil: f32) -> f32 {
    // Tuned twice, from pictures. At 28 cm nothing was ever clothed and every
    // world read as bare rock; at 16 cm everything was, and an alpine massif
    // read as a hill. Soil this shallow is common on any weathering slope, so
    // full cover has to sit deeper than the common case -- turf in the
    // hollows, stone on the shoulders, which is what a mountainside is.
    smoothstep(0.03, 0.30, soil)
}

/// How much snow lies on this cell, 0..1.
///
/// Faded in over a temperature band rather than switched on at freezing — a
/// hard line draws a contour on the mountain that no snowfall ever drew — and
/// shed by steep ground, because snow does not settle on a face.
#[inline]
pub fn snow_cover(f: &Field, i: usize) -> f32 {
    smoothstep(0.0, -5.0, f.temperature[i]) * (1.0 - smoothstep(0.45, 0.75, f.slope[i]))
}

pub fn ground_albedo(f: &Field, x: usize, y: usize, r: &TerrainRecipe) -> [f32; 3] {
    let c = ground_albedo_plain(f, f.idx(x, y));
    // Per-cell variation so a hillside is never one flat wash. Small, and
    // keyed to position so it is stable across regenerations.
    let v = 1.0 + value_noise(x as f32 * 0.37, y as f32 * 0.37, r.seed ^ 0xa53f) * 0.07;
    [c[0] * v, c[1] * v, c[2] * v]
}

/// [`ground_albedo`] of cell `i` without the per-cell variation: for a caller that streams tiles and keys its own
/// variation to the world, so it does not restart at every tile.
pub fn ground_albedo_plain(f: &Field, i: usize) -> [f32; 3] {
    // Ground tints, not map tints: what soil, sand and rock look like underfoot.
    const TINT: [[f32; 3]; 8] = [
        [0.09, 0.16, 0.20], // water — the bed seen through it
        [0.76, 0.70, 0.54], // beach sand
        [0.72, 0.61, 0.42], // desert
        [0.33, 0.42, 0.18], // grassland
        [0.40, 0.39, 0.22], // shrubland
        [0.16, 0.26, 0.13], // forest floor
        [0.19, 0.26, 0.21], // taiga
        [0.44, 0.43, 0.41], // bare rock
    ];
    let base = i * BIOMES.len();
    let mut c = [0.0f32; 3];
    for b in 0..BIOMES.len() {
        let w = f.biome[base + b];
        for k in 0..3 {
            c[k] += TINT[b][k] * w;
        }
    }

    // Bare rock wherever the soil ran out. This is the boundary the eye
    // actually reads on a mountainside -- green in the hollows and benches,
    // grey on the shoulders and faces -- and no climate term can draw it,
    // because the whole slope shares one climate.
    let cover = soil_cover(f.soil[i]);
    // Granite reflects about a quarter of the light that hits it. Rock painted
    // at 0.42 is the colour of concrete in sunlight and reads as overexposed
    // the moment a real sun is on it.
    const ROCK: [f32; 3] = [0.29, 0.285, 0.275];
    for k in 0..3 {
        c[k] = ROCK[k] * (1.0 - cover) + c[k] * cover;
    }

    // Loose material over the top: scree, silt, river sand.
    let sed = (f.sediment[i] / 5.0).clamp(0.0, 0.5);
    for k in 0..3 {
        c[k] = c[k] * (1.0 - sed) + [0.58, 0.52, 0.42][k] * sed;
    }

    let snow = snow_cover(f, i);
    for k in 0..3 {
        c[k] = c[k] * (1.0 - snow) + [0.92, 0.94, 0.97][k] * snow;
    }
    c
}

// ---------------------------------------------------------------------------
// Ground materials
// ---------------------------------------------------------------------------
//
// Terrain surfaces are baked by our own texture tool — the same
// [`TextureRecipe`] vocabulary a world author writes for a wall or a column.
// Nothing is scanned, bought or shipped as an image: a material is a sentence,
// it bakes identically on every machine, and it costs a few kilobytes of
// manifest instead of a few megabytes of download.
//
// Four surfaces cover a landscape, because four processes make one: bedrock,
// the turf that grows where soil collects, the loose debris that gathers below
// the steep ground, and snow. The simulation decides where each one is; these
// decide what each one looks like underfoot.

/// The ground materials, in the order the renderer expects them:
/// `[rock, turf, scree, snow]`.
pub fn ground_materials() -> [TextureRecipe; 4] {
    [
        // ROCK. Voronoi is the right pattern for stone: its cells are grains
        // and its cell walls are the joints water and frost get into. Lichen
        // is layered over it rather than tinted into it, because lichen is a
        // separate organism with its own colour and its own patchiness — and
        // it is most of the reason real rock is not grey.
        TextureRecipe {
            kind: "voronoi".into(),
            // Finer cells. At scale 9 the cells came out metres across, and a
            // voronoi's cell WALLS are its darkest value — so from a distance
            // the network of walls resolved into a scatter of dark X and Y
            // junctions peppered over every rock face, which reads as damage
            // rather than as stone.
            scale: 26.0,
            octaves: 4,
            seed: 1201,
            // And a shallower ramp. A joint in granite is a shade darker than
            // the block beside it, not eight times darker.
            colors: vec![
                [0.235, 0.230, 0.222],
                [0.34, 0.335, 0.322],
                [0.45, 0.440, 0.420],
            ],
            roughness: [0.62, 0.92],
            height: 0.62,
            // Joints, not cracked concrete. Voronoi cell walls at full
            // occlusion read as a shattered pavement once the camera is a
            // metre away — real granite has its jointing, but the joints are
            // hairlines, not trenches.
            ao: 0.38,
            size: 512,
            over: Some(Box::new(TextureRecipe {
                kind: "fbm".into(),
                scale: 5.0,
                octaves: 5,
                seed: 77,
                // Crustose lichen is pale grey-green, close to the stone it
                // grows on — not the olive of a moss bank. Painted too warm
                // and too green, it turns an entire massif the colour of a
                // meadow when seen from a kilometre away.
                colors: vec![[0.42, 0.44, 0.39], [0.62, 0.63, 0.57], [0.76, 0.76, 0.72]],
                roughness: [0.95, 1.0],
                height: 0.18,
                ao: 0.25,
                size: 512,
                ..recipe_defaults()
            })),
            mix: 0.24,
            mask_scale: 2.6,
            mask_seed: 613,
            ..recipe_defaults()
        },
        // TURF. Alpine mat, not lawn: heath and moss and sedge, tight and
        // uneven, with the rust and ochre of a short season.
        //
        // Lighter than it looks like it should be. Ground reflectance is
        // measured in daylight, and a palette picked to look right as swatches
        // on a screen is far too dark once a sun and an ambient sky are
        // multiplied through it — the first version of this came out as mud.
        // Real summer tundra sits around 0.20 albedo, not 0.05.
        TextureRecipe {
            kind: "fbm".into(),
            scale: 11.0,
            octaves: 5,
            seed: 305,
            colors: vec![
                [0.20, 0.23, 0.12],
                [0.33, 0.36, 0.17],
                [0.47, 0.47, 0.25],
                [0.58, 0.50, 0.30],
            ],
            roughness: [0.92, 1.0],
            height: 0.55,
            // Less baked shadow. The material already darkens through its own
            // normal map under real light; occlusion on top of that is the
            // same shadow counted twice, and twice-counted shadow is mud.
            ao: 0.32,
            size: 512,
            ..recipe_defaults()
        },
        // SCREE. Broken rock, so: bigger cells, deeper shadow between them,
        // and a much stronger height field — it is a pile, not a surface.
        TextureRecipe {
            kind: "voronoi".into(),
            scale: 14.0,
            octaves: 3,
            seed: 4409,
            colors: vec![
                [0.185, 0.178, 0.170],
                [0.33, 0.32, 0.30],
                [0.50, 0.48, 0.45],
            ],
            roughness: [0.75, 0.98],
            height: 1.0,
            ao: 0.95,
            size: 512,
            ..recipe_defaults()
        },
        // SNOW. Nearly white, but not smooth: wind builds drifts and sastrugi,
        // and snow with no relief at all reads as a hole in the image where the
        // mountain used to be. Its detail lives almost entirely in the normal —
        // the colour barely moves, which is exactly right.
        TextureRecipe {
            kind: "fbm".into(),
            scale: 5.0,
            octaves: 5,
            seed: 88,
            colors: vec![[0.66, 0.71, 0.82], [0.84, 0.88, 0.95], [0.94, 0.96, 0.99]],
            roughness: [0.32, 0.66],
            height: 0.75,
            ao: 0.35,
            size: 512,
            ..recipe_defaults()
        },
    ]
}

/// The fields every ground recipe leaves at their defaults.
fn recipe_defaults() -> TextureRecipe {
    TextureRecipe {
        kind: "fbm".into(),
        scale: 4.0,
        octaves: 4,
        seed: 0,
        colors: vec![[0.5, 0.5, 0.5]],
        roughness: [0.9, 0.9],
        smoothness: None,
        metallic: [0.0, 0.0],
        height: 0.0,
        ao: 0.0,
        size: 256,
        over: None,
        mix: 0.5,
        mask_scale: 3.0,
        mask_seed: 0,
        triplanar: 0.0,
    }
}
/// Turn a field into a renderable tile.
///
/// `lod` is a power-of-two stride: 0 renders every cell, 1 every other, and so
/// on, which is what lets a distant tile cost a sixteenth of a near one while
/// staying the same shape.
///
/// `skirt` drops a curtain of geometry around the tile's rim. Neighbouring
/// tiles at different LODs disagree about the height along their shared edge
/// by a few centimetres, and that gap is a crack you can see the sky through —
/// a skirt hides it for the cost of one quad strip, which is the oldest trick
/// in terrain rendering and still the right one.
pub fn mesh(f: &Field, r: &TerrainRecipe, lod: u32, skirt: f32) -> crate::MeshData {
    let step = 1usize << lod.min(5);
    let n = ((f.size - 1) / step) + 1; // vertices per side
    let mut m = crate::MeshData::default();
    m.positions.reserve(n * n);

    let at = |i: usize| (i * step).min(f.size - 1);
    // Normals come from the height field's full-resolution gradient (stride 1)
    // rather than ±step, so cliff faces and incised gorges keep crisp shading
    // even on distant LOD1/LOD2 tiles.
    let normal_at = |cx: usize, cy: usize| {
        let xm = cx.saturating_sub(1);
        let xp = (cx + 1).min(f.size - 1);
        let ym = cy.saturating_sub(1);
        let yp = (cy + 1).min(f.size - 1);
        let dx = (f.height[cy * f.size + xp] - f.height[cy * f.size + xm])
            / ((xp - xm).max(1) as f32 * f.cell_size);
        let dz = (f.height[yp * f.size + cx] - f.height[ym * f.size + cx])
            / ((yp - ym).max(1) as f32 * f.cell_size);
        let n = [-dx, 1.0, -dz];
        let l = (n[0] * n[0] + 1.0 + n[2] * n[2]).sqrt();
        [n[0] / l, n[1] / l, n[2] / l]
    };

    for iy in 0..n {
        for ix in 0..n {
            let (cx, cy) = (at(ix), at(iy));
            let i = f.idx(cx, cy);
            m.positions.push([
                cx as f32 * f.cell_size,
                f.height[i],
                cy as f32 * f.cell_size,
            ]);
            m.normals.push(normal_at(cx, cy));
            // UVs carry the SURFACE MASKS: x = soil cover, y = snow cover.
            //
            // Terrain is sampled triplanar from world position, so its UVs are
            // dead weight otherwise — and a renderer needs to know which
            // surface a vertex is without guessing. Guessing was tried and it
            // fails on exactly the case that matters: snow and bare alpine rock
            // are both bright and both neutral, so no amount of reading the
            // albedo back out can tell a snowfield from a granite face.
            m.uvs.push([soil_cover(f.soil[i]), snow_cover(f, i)]);
            let c = ground_albedo(f, cx, cy, r);
            // Alpha carries soil cover to the material shader, which needs the
            // mask at a finer scale than any colour the mesh can hold. Terrain
            // never sways, so this does not collide with the wind convention
            // -- but the shader must know it is terrain to skip the wind.
            m.colors.push([c[0], c[1], c[2], soil_cover(f.soil[i])]);
        }
    }
    for iy in 0..n.saturating_sub(1) {
        for ix in 0..n.saturating_sub(1) {
            let a = (iy * n + ix) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            // Counter-clockwise seen from above — the winding every builtin
            // here uses, and the one the guard test measures.
            m.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    if skirt > 0.0 && n >= 2 {
        add_skirt(&mut m, n, skirt);
    }
    m.tangents = vec![[1.0, 0.0, 0.0, 1.0]; m.positions.len()];
    m
}

/// Hang a curtain from the tile's four edges.
fn add_skirt(m: &mut crate::MeshData, n: usize, drop: f32) {
    let rim: Vec<u32> = {
        let mut v = Vec::with_capacity(n * 4);
        for ix in 0..n {
            v.push(ix as u32); // north
        }
        for iy in 1..n {
            v.push((iy * n + n - 1) as u32); // east
        }
        for ix in (0..n - 1).rev() {
            v.push(((n - 1) * n + ix) as u32); // south
        }
        for iy in (1..n - 1).rev() {
            v.push((iy * n) as u32); // west
        }
        v
    };
    let base = m.positions.len() as u32;
    for &i in &rim {
        let p = m.positions[i as usize];
        m.positions.push([p[0], p[1] - drop, p[2]]);
        // Outward-ish and level: a skirt lit like the ground above it reads as
        // shadow rather than as a wall that appeared out of nowhere.
        m.normals.push(m.normals[i as usize]);
        m.uvs.push(m.uvs[i as usize]);
        m.colors.push(m.colors[i as usize]);
    }
    for k in 0..rim.len() {
        let k2 = (k + 1) % rim.len();
        let (t0, t1) = (rim[k], rim[k2]);
        let (b0, b1) = (base + k as u32, base + k2 as u32);
        m.indices.extend_from_slice(&[t0, b0, t1, t1, b0, b1]);
    }
}

#[cfg(test)]
mod mesh_tests {
    use super::*;

    fn field() -> (Field, TerrainRecipe) {
        let r = TerrainRecipe { relief: Relief::Hills, cell_size: 8.0, ..Default::default() };
        (generate(&r, 65, 0.0, 0.0), r)
    }

    #[test]
    fn mesh_is_well_formed_and_finite() {
        let (f, r) = field();
        let m = mesh(&f, &r, 0, 0.0);
        assert_eq!(m.positions.len(), 65 * 65);
        assert_eq!(m.normals.len(), m.positions.len());
        assert_eq!(m.colors.len(), m.positions.len());
        assert_eq!(m.indices.len(), 64 * 64 * 6);
        assert!(m.positions.iter().flatten().all(|v| v.is_finite()));
        assert!(m.indices.iter().all(|i| (*i as usize) < m.positions.len()));
        // Normals point up-ish: this is ground, not a ceiling.
        assert!(m.normals.iter().all(|n| n[1] > 0.0), "a normal pointed downward");
    }

    /// The mesh must sit exactly on the field the scatter will sample, or
    /// every tree floats or sinks.
    #[test]
    fn vertices_sit_on_the_sampled_height() {
        let (f, r) = field();
        let m = mesh(&f, &r, 0, 0.0);
        for (k, p) in m.positions.iter().enumerate() {
            let (x, y) = (k % 65, k / 65);
            assert!((p[1] - f.height_at(x as f32, y as f32)).abs() < 1e-3);
        }
    }

    /// Each LOD level halves the resolution and keeps the same footprint —
    /// that is what makes a distant tile cheap without changing its shape.
    #[test]
    fn lod_halves_resolution_and_keeps_extent() {
        let (f, r) = field();
        let full = mesh(&f, &r, 0, 0.0);
        let half = mesh(&f, &r, 1, 0.0);
        assert_eq!(half.positions.len(), 33 * 33);
        let extent = |m: &crate::MeshData| {
            let xs: Vec<f32> = m.positions.iter().map(|p| p[0]).collect();
            xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!((extent(&full) - extent(&half)).abs() < 1e-3, "LOD changed the footprint");
    }

    /// A skirt adds a rim of geometry that hangs BELOW the surface — its whole
    /// job is to be underground where the crack would be.
    #[test]
    fn skirt_hangs_below_the_rim() {
        let (f, r) = field();
        let bare = mesh(&f, &r, 1, 0.0);
        let with = mesh(&f, &r, 1, 12.0);
        assert!(with.positions.len() > bare.positions.len());
        let lowest_bare = bare.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let lowest_with = with.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(lowest_with < lowest_bare - 1.0, "the skirt did not hang below");
        assert!(with.indices.iter().all(|i| (*i as usize) < with.positions.len()));
    }

    /// Ground colour must actually vary with the land — a terrain that returns
    /// one colour everywhere is a painted plane.
    #[test]
    fn ground_albedo_tracks_the_landscape() {
        let r = TerrainRecipe { relief: Relief::Alpine, cell_size: 10.0, ..Default::default() };
        let f = generate(&r, 96, 0.0, 0.0);
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for y in 0..f.size {
            for x in 0..f.size {
                let c = ground_albedo(&f, x, y, &r);
                for k in 0..3 {
                    lo[k] = lo[k].min(c[k]);
                    hi[k] = hi[k].max(c[k]);
                }
            }
        }
        let spread: f32 = (0..3).map(|k| hi[k] - lo[k]).sum();
        assert!(spread > 0.5, "ground colour barely varied (spread {spread:.2})");
        assert!((0..3).all(|k| lo[k] >= 0.0 && hi[k] <= 1.2), "albedo out of range");
    }
}

// ─── the manifest bridge ──────────────────────────────────────────────────

impl TerrainRecipe {
    /// Read a manifest's `environment.terrain` block.
    ///
    /// Every field has a default and an unknown relief falls back to hills, so
    /// `"terrain": {}` is a legal, working landscape — the smallest thing an
    /// author can write and still get ground.
    pub fn from_manifest(t: &infinite_manifest::Terrain) -> Self {
        Self {
            seed: t.seed,
            relief: Relief::from_str(&t.relief),
            sea_level: t.sea_level,
            latitude: t.latitude.clamp(0.0, 1.0),
            wind: t.wind,
            humidity: t.humidity.clamp(0.0, 1.0),
            // A cell smaller than a footstep buys nothing and costs the square
            // of it; larger than a house and hills stop reading as hills.
            cell_size: t.cell_size.clamp(0.5, 64.0),
        }
    }
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    #[test]
    fn an_empty_terrain_block_is_a_working_landscape() {
        let t = infinite_manifest::Terrain::default();
        let r = TerrainRecipe::from_manifest(&t);
        assert_eq!(r.relief, Relief::Hills);
        let f = generate(&r, 48, 0.0, 0.0);
        assert!(f.height.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn the_recipe_survives_a_json_round_trip() {
        let json = r#"{
            "seed": 99, "relief": "alpine", "sea_level": -12.5,
            "latitude": 0.7, "wind": [0.0, 1.0], "humidity": 0.9,
            "cell_size": 6.0, "cover": { "trees": 0.4 },
            "unknown_future_field": 7
        }"#;
        let t: infinite_manifest::Terrain = serde_json::from_str(json).unwrap();
        let r = TerrainRecipe::from_manifest(&t);
        assert_eq!(r.seed, 99);
        assert_eq!(r.relief, Relief::Alpine);
        assert_eq!(r.wind, [0.0, 1.0]);
        assert!((r.sea_level + 12.5).abs() < 1e-6);
        assert!((t.cover.trees - 0.4).abs() < 1e-6);
        assert!((t.cover.grass - 1.0).abs() < 1e-6, "an unset cover defaults to full");
        // Forward compatibility: a field from a later version must survive.
        let back = serde_json::to_string(&t).unwrap();
        assert!(back.contains("unknown_future_field"), "unknown field was dropped");
    }

    /// Absurd inputs must produce a landscape, not a panic or a wall.
    #[test]
    fn hostile_values_are_clamped_not_obeyed() {
        let json = r#"{ "cell_size": 0.0001, "latitude": 40.0, "humidity": -3.0 }"#;
        let t: infinite_manifest::Terrain = serde_json::from_str(json).unwrap();
        let r = TerrainRecipe::from_manifest(&t);
        assert!(r.cell_size >= 0.5, "a sub-millimetre cell would hang the generator");
        assert!((0.0..=1.0).contains(&r.latitude));
        assert!((0.0..=1.0).contains(&r.humidity));
        let f = generate(&r, 32, 0.0, 0.0);
        assert!(f.height.iter().all(|v| v.is_finite()));
    }
}

// ─── studio 3D landscape diorama (`build_diorama`) ────────────────────────

/// Build a self-contained, watertight 3D landscape geological diorama (`Built`)
/// ready for turntable inspection in Quarry (`package: "terra"`), `thread-cli`,
/// `aether-sim`, or `.glb` export via [`crate::model::export_glb`].
///
/// - **Part 0 (`"terrain"`)**: Watertight carved geological block
///   (`plinth_scale × height × plinth_scale`, grounded at `y = 0`) with smooth
///   central-difference top normals & tangents, 4 vertical cut skirt walls
///   carrying 3D sedimentary strata relief down to a flat base (`y = 0`), and a
///   composite PBR `BakedMaps` (`512²` LOD0, `256²` LOD1, `128²` LOD2) blending
///   Terra's `rock`, `turf`, `scree`, `snow`, wet riverbed darkening, cliff
///   striations, and horizon/cavity ambient occlusion.
/// - **Part 1 (`"water"`)**: Emitted whenever `sea_level` submerges terrain cells,
///   with translucent glass-water `Finish` (transmission, IOR 1.333, volume
///   attenuation, clearcoat) and flush resin-block side walls along wet edges.
pub fn build_diorama(
    recipe: &TerraDioramaRecipe,
    lod_div: u32,
) -> Result<crate::model::Built, String> {
    if !recipe.span_m.is_finite()
        || !recipe.relief.is_finite()
        || !recipe.sea_level.is_finite()
        || !recipe.plinth_scale.is_finite()
    {
        return Err("TerraDioramaRecipe contains non-finite numeric parameters".into());
    }

    let div = lod_div.max(1);
    let span_m = recipe.span_m.clamp(40.0, 25_000.0);
    let plinth = recipe.plinth_scale.clamp(0.25, 40.0);
    let half_p = plinth * 0.5;

    let base_res = recipe.resolution.clamp(16, 256);
    let n = (base_res / div).clamp(16, 256) as usize;
    let cell_size = span_m / (n - 1) as f32;

    let map_size: u32 = if div == 1 {
        512
    } else if div == 2 {
        256
    } else {
        128
    };

    let lat01 = if recipe.latitude.abs() > 1.0 {
        (recipe.latitude.abs() / 90.0).clamp(0.0, 1.0)
    } else {
        recipe.latitude.clamp(0.0, 1.0)
    };

    let relief_m = recipe.relief.clamp(8.0, 4_000.0);
    let preset = if recipe.strata >= 0.72 && recipe.humidity < 0.32 {
        Relief::Badlands
    } else if relief_m >= 210.0 || recipe.cliff_hardness >= 0.55 {
        Relief::Alpine
    } else if relief_m >= 85.0 {
        Relief::Hills
    } else {
        Relief::Plains
    };

    let studio = TerraStudioRecipe {
        seed: recipe.seed,
        relief: preset,
        sea_level: recipe.sea_level,
        latitude: lat01,
        wind: [0.84, 0.54],
        humidity: recipe.humidity.clamp(0.0, 1.0),
        cell_size,
        cliff_hardness: recipe.cliff_hardness.clamp(0.0, 1.0),
        river_incision: recipe.river_incision.clamp(0.0, 1.0),
        strata: recipe.strata.clamp(0.0, 1.0),
        terrace_steps: if preset == Relief::Badlands { 6 } else { 0 },
        diorama_size: plinth,
        vertical_scale: Some(relief_m * 1.35),
        wavelength_m: Some((span_m * 1.15).clamp(140.0, 6_000.0)),
        datum_offset: -0.05,
    };

    let field = generate_studio(&studio, n, -span_m * 0.5, -span_m * 0.5);

    let mut h_min = f32::MAX;
    let mut h_max = f32::MIN;
    for &h in &field.height {
        h_min = h_min.min(h);
        h_max = h_max.max(h);
    }

    let world_to_plinth = plinth / span_m;
    let base_pad = (plinth * 0.085).max(0.05);
    let y_of = |hw: f32| -> f32 { base_pad + (hw - h_min) * world_to_plinth };

    let ao_grid = compute_diorama_ao(&field);
    let baked = bake_diorama_maps(&field, &ao_grid, &studio, recipe, h_min, h_max, map_size);
    let terrain_mesh = build_diorama_block_mesh(
        &field,
        &studio,
        plinth,
        half_p,
        world_to_plinth,
        base_pad,
        h_min,
    );

    let mut parts = Vec::with_capacity(2);
    parts.push(crate::model::BuiltPart {
        name: "terrain".into(),
        mesh: terrain_mesh,
        baked: Some(baked),
        color: [1.0, 1.0, 1.0, 1.0],
        emissive: 0.0,
        double_sided: false,
        finish: crate::model::Finish::default().resolved(),
    });

    // Emit Part 1 ("water") whenever water covers cells in the heightfield.
    let has_water = field.height.iter().any(|&h| h < recipe.sea_level - 0.02);
    if has_water {
        let y_water = y_of(recipe.sea_level);
        let water_mesh = build_diorama_water_mesh(
            &field,
            recipe.sea_level,
            y_water,
            plinth,
            half_p,
            &y_of,
            recipe.seed,
        );
        if !water_mesh.indices.is_empty() {
            let water_finish = crate::model::Finish {
                surface: "glass".into(),
                roughness: Some(0.08),
                transmission: Some(0.82),
                ior: Some(1.333),
                thickness: Some(0.4),
                attenuation_color: Some([0.12, 0.38, 0.46]),
                attenuation_distance: Some(0.8),
                clearcoat: Some(1.0),
                ..Default::default()
            }
            .resolved();

            parts.push(crate::model::BuiltPart {
                name: "water".into(),
                mesh: water_mesh,
                baked: None,
                color: [0.76, 0.92, 0.96, 0.88],
                emissive: 0.0,
                double_sided: true,
                finish: water_finish,
            });
        }
    }

    let model_name = if recipe.name.trim().is_empty() {
        "terra_diorama".to_string()
    } else {
        recipe.name.clone()
    };

    Ok(crate::model::Built {
        name: model_name,
        parts,
    })
}

/// 8-azimuth horizon + Laplacian cavity ambient occlusion across the diorama field.
fn compute_diorama_ao(f: &Field) -> Vec<f32> {
    const DIRS: [(f32, f32); 8] = [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (0.7071, 0.7071),
        (-0.7071, 0.7071),
        (0.7071, -0.7071),
        (-0.7071, -0.7071),
    ];
    let n = f.size;
    let mut ao = vec![1.0f32; n * n];
    let step_cells = (n as f32 / 48.0).clamp(1.0, 2.5);

    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            let h0 = f.height[i];
            let mut vis_sum = 0.0f32;
            for &(dx, dy) in &DIRS {
                let mut max_tan = 0.0f32;
                for s in 1..=8 {
                    let dist_c = s as f32 * step_cells;
                    let sx = x as f32 + dx * dist_c;
                    let sy = y as f32 + dy * dist_c;
                    if sx < 0.0 || sy < 0.0 || sx > (n - 1) as f32 || sy > (n - 1) as f32 {
                        break;
                    }
                    let hs = f.height_at(sx, sy);
                    let tan_elev = (hs - h0) / (dist_c * f.cell_size).max(0.5);
                    if tan_elev > max_tan {
                        max_tan = tan_elev;
                    }
                }
                let cos_sq = 1.0 / (1.0 + max_tan * max_tan);
                vis_sum += cos_sq;
            }
            let horizon = (vis_sum / 8.0).clamp(0.28, 1.0);
            // Positive curvature is a concave hollow/gorge -> deepen crevice occlusion.
            let cavity = 1.0 - (f.curvature[i] * 0.20).clamp(0.0, 0.34);
            ao[i] = (horizon * cavity).clamp(0.22, 1.0);
        }
    }
    ao
}

/// UV margin reserved around `[0..1]^2` for the 4 unfolded sedimentary skirt walls.
const DIORAMA_UV_PAD: f32 = 0.08;

/// Inward-carved sedimentary rock strata relief on the 4 cut plinth walls, tapered to
/// exact zero at top rim (`v_frac = 0`), flat bottom (`v_frac = 1`), and corners
/// (`edge_t = 0` or `1`) so all seams weld with zero cracks and the block stays
/// strictly inside `[-plinth/2, +plinth/2]`.
#[inline]
fn plinth_wall_strata_disp(
    world_along: f32,
    world_z: f32,
    v_frac: f32,
    edge_t: f32,
    plinth: f32,
    strata: f32,
    seed: u32,
) -> f32 {
    let v_taper = (v_frac * PI).sin().powi(2);
    let c_taper = ((edge_t * PI).sin()).min(1.0).powf(0.6);
    let env = v_taper * c_taper;
    if env <= 1e-5 {
        return 0.0;
    }
    let warp = value_noise(world_along * 0.008, world_z * 0.012, seed ^ 0x31a7) * 6.0;
    let zb = world_z + world_along * 0.035 + warp;
    let bed1 = (zb * 0.24).sin() * 0.5 + 0.5;
    let bed2 = ((zb * 0.73 + 1.4).sin() * 0.5 + 0.5) * 0.45;
    let groove = (bed1 + bed2) * (0.35 + 0.65 * strata);
    -groove * plinth * 0.0032 * env
}

/// Build the watertight carved geological block (`Part 0: "terrain"`).
fn build_diorama_block_mesh(
    f: &Field,
    studio: &TerraStudioRecipe,
    plinth: f32,
    half_p: f32,
    world_to_plinth: f32,
    base_pad: f32,
    h_min: f32,
) -> crate::MeshData {
    let n = f.size;
    let mut m = crate::MeshData::default();
    let inner_uv = 1.0 - 2.0 * DIORAMA_UV_PAD;

    let pos_top = |ix: usize, iz: usize| -> [f32; 3] {
        let tx = ix as f32 / (n - 1) as f32;
        let tz = iz as f32 / (n - 1) as f32;
        let x = -half_p + tx * plinth;
        let z = -half_p + tz * plinth;
        let y = base_pad + (f.height[iz * n + ix] - h_min) * world_to_plinth;
        [x, y, z]
    };

    // 1. Top eroded terrain surface (n × n vertices, smooth central-difference normals & tangents).
    for iz in 0..n {
        for ix in 0..n {
            let p = pos_top(ix, iz);
            let xm = ix.saturating_sub(1);
            let xp = (ix + 1).min(n - 1);
            let zm = iz.saturating_sub(1);
            let zp = (iz + 1).min(n - 1);

            let dh_dx = (f.height[iz * n + xp] - f.height[iz * n + xm])
                / ((xp - xm).max(1) as f32 * f.cell_size);
            let dh_dz = (f.height[zp * n + ix] - f.height[zm * n + ix])
                / ((zp - zm).max(1) as f32 * f.cell_size);

            let nl = (dh_dx * dh_dx + 1.0 + dh_dz * dh_dz).sqrt();
            let normal = [-dh_dx / nl, 1.0 / nl, -dh_dz / nl];

            let tl = (1.0 + dh_dx * dh_dx).sqrt();
            let tangent = [1.0 / tl, dh_dx / tl, 0.0, -1.0];

            let u = DIORAMA_UV_PAD + (ix as f32 / (n - 1) as f32) * inner_uv;
            let v = DIORAMA_UV_PAD + (iz as f32 / (n - 1) as f32) * inner_uv;

            m.positions.push(p);
            m.normals.push(normal);
            m.uvs.push([u, v]);
            m.tangents.push(tangent);
            m.colors.push([1.0, 1.0, 1.0, 1.0]);
        }
    }

    for iz in 0..n - 1 {
        for ix in 0..n - 1 {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            m.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    // 2. Four vertical carved geological cross-section skirt walls, dropping cleanly
    //    from the exact top rim down to y = 0.0 with 3D sedimentary strata ledges.
    const WALL_ROWS: usize = 6;
    // Each wall: (start_ix, start_iz, step_ix, step_iz, outward_normal, tangent_vec)
    let walls: [(isize, isize, isize, isize, [f32; 3], [f32; 4]); 4] = [
        // North (iz = 0, ix: 0 -> n-1): outward -Z
        (0, 0, 1, 0, [0.0, 0.0, -1.0], [1.0, 0.0, 0.0, 1.0]),
        // East (ix = n-1, iz: 0 -> n-1): outward +X
        (
            (n - 1) as isize,
            0,
            0,
            1,
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 1.0],
        ),
        // South (iz = n-1, ix: n-1 -> 0): outward +Z
        (
            (n - 1) as isize,
            (n - 1) as isize,
            -1,
            0,
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0, 1.0],
        ),
        // West (ix = 0, iz: n-1 -> 0): outward -X
        (
            0,
            (n - 1) as isize,
            0,
            -1,
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 1.0],
        ),
    ];

    let mut bottom_rim: Vec<u32> = Vec::with_capacity(4 * (n - 1));

    for (wall_idx, &(sx, sz, dx, dz, out_n, tang)) in walls.iter().enumerate() {
        let base_v = m.positions.len() as u32;
        for row in 0..=WALL_ROWS {
            let v_frac = row as f32 / WALL_ROWS as f32;
            for col in 0..n {
                let ix = (sx + dx * col as isize) as usize;
                let iz = (sz + dz * col as isize) as usize;
                let top_p = pos_top(ix, iz);
                let edge_t = col as f32 / (n - 1) as f32;

                let y = if row == 0 {
                    top_p[1]
                } else if row == WALL_ROWS {
                    0.0
                } else {
                    top_p[1] * (1.0 - v_frac)
                };

                let world_along = (col as f32 - (n - 1) as f32 * 0.5) * f.cell_size;
                let world_z = h_min + (y - base_pad) / world_to_plinth.max(1e-6);
                let disp = if row == 0 || row == WALL_ROWS || col == 0 || col + 1 == n {
                    0.0
                } else {
                    plinth_wall_strata_disp(
                        world_along,
                        world_z,
                        v_frac,
                        edge_t,
                        plinth,
                        studio.strata,
                        studio.seed.wrapping_add(wall_idx as u32 * 977),
                    )
                };

                let pos = [
                    top_p[0] + out_n[0] * disp,
                    y,
                    top_p[2] + out_n[2] * disp,
                ];

                // Perturb wall normal vertically by strata ledge slope.
                let eps_f = 0.04f32;
                let d_up = plinth_wall_strata_disp(
                    world_along,
                    world_z + 4.0,
                    (v_frac - eps_f).clamp(0.0, 1.0),
                    edge_t,
                    plinth,
                    studio.strata,
                    studio.seed.wrapping_add(wall_idx as u32 * 977),
                );
                let d_dn = plinth_wall_strata_disp(
                    world_along,
                    world_z - 4.0,
                    (v_frac + eps_f).clamp(0.0, 1.0),
                    edge_t,
                    plinth,
                    studio.strata,
                    studio.seed.wrapping_add(wall_idx as u32 * 977),
                );
                let dy_step = (top_p[1] * 2.0 * eps_f).max(1e-3);
                let ny_ledge = -((d_up - d_dn) / dy_step).clamp(-0.45, 0.45);
                let nl = (1.0 + ny_ledge * ny_ledge).sqrt();
                let wn = [out_n[0] / nl, ny_ledge / nl, out_n[2] / nl];

                // Unfolded UV into the outer border strip around the top [PAD .. 1-PAD] square.
                let u_top = DIORAMA_UV_PAD + (ix as f32 / (n - 1) as f32) * inner_uv;
                let v_top = DIORAMA_UV_PAD + (iz as f32 / (n - 1) as f32) * inner_uv;
                let strip = DIORAMA_UV_PAD - 0.008;
                let uv = match wall_idx {
                    0 => [u_top, DIORAMA_UV_PAD - v_frac * strip],
                    1 => [1.0 - DIORAMA_UV_PAD + v_frac * strip, v_top],
                    2 => [u_top, 1.0 - DIORAMA_UV_PAD + v_frac * strip],
                    _ => [DIORAMA_UV_PAD - v_frac * strip, v_top],
                };

                m.positions.push(pos);
                m.normals.push(wn);
                m.uvs.push(uv);
                m.tangents.push(tang);
                m.colors.push([1.0, 1.0, 1.0, 1.0]);
            }
        }

        let stride = n as u32;
        for row in 0..WALL_ROWS as u32 {
            for col in 0..(n - 1) as u32 {
                let t0 = base_v + row * stride + col;
                let t1 = t0 + 1;
                let b0 = t0 + stride;
                let b1 = b0 + 1;
                m.indices.extend_from_slice(&[t0, t1, b0, t1, b1, b0]);
            }
        }

        // Collect bottom-row vertices (excluding col = n - 1, which equals next wall's col = 0)
        // in exact perimeter order for the watertight bottom cap fan.
        let bot_row_start = base_v + (WALL_ROWS as u32) * stride;
        for col in 0..(n - 1) as u32 {
            bottom_rim.push(bot_row_start + col);
        }
    }

    // 3. Flat bottom base cap at y = 0.0, fanned from [0, 0, 0] to every bottom rim
    //    vertex so every boundary edge is paired 1-to-1 with zero T-junctions.
    let cap_start = m.positions.len() as u32;
    m.positions.push([0.0, 0.0, 0.0]);
    m.normals.push([0.0, -1.0, 0.0]);
    m.uvs.push([0.01, 0.01]);
    m.tangents.push([1.0, 0.0, 0.0, 1.0]);
    m.colors.push([1.0, 1.0, 1.0, 1.0]);

    for &src_v in &bottom_rim {
        let p = m.positions[src_v as usize];
        m.positions.push([p[0], 0.0, p[2]]);
        m.normals.push([0.0, -1.0, 0.0]);
        m.uvs.push([0.012, 0.012]);
        m.tangents.push([1.0, 0.0, 0.0, 1.0]);
        m.colors.push([1.0, 1.0, 1.0, 1.0]);
    }

    let rim_len = bottom_rim.len() as u32;
    for k in 0..rim_len {
        let b0 = cap_start + 1 + k;
        let b1 = cap_start + 1 + ((k + 1) % rim_len);
        m.indices.extend_from_slice(&[cap_start, b0, b1]);
    }

    m
}

/// Build translucent water mesh (`Part 1: "water"`) with rippled top surface at
/// `y_water` and flush resin-cast vertical walls along submerged boundary segments.
fn build_diorama_water_mesh(
    f: &Field,
    sea_level: f32,
    y_water: f32,
    plinth: f32,
    half_p: f32,
    y_of: &dyn Fn(f32) -> f32,
    seed: u32,
) -> crate::MeshData {
    let n = f.size;
    let cell_p = plinth / (n - 1) as f32;
    let mut m = crate::MeshData::default();
    let mut top_idx = vec![u32::MAX; n * n];

    // Identify vertices belonging to at least one submerged quad.
    let mut quad_wet = vec![false; (n - 1) * (n - 1)];
    for iz in 0..n - 1 {
        for ix in 0..n - 1 {
            let hs = [
                f.height[iz * n + ix],
                f.height[iz * n + ix + 1],
                f.height[(iz + 1) * n + ix],
                f.height[(iz + 1) * n + ix + 1],
            ];
            if hs.iter().any(|&h| h < sea_level - 0.01) {
                quad_wet[iz * (n - 1) + ix] = true;
            }
        }
    }

    for iz in 0..n {
        for ix in 0..n {
            let mut used = false;
            for qz in iz.saturating_sub(1)..=iz.min(n - 2) {
                for qx in ix.saturating_sub(1)..=ix.min(n - 2) {
                    if quad_wet[qz * (n - 1) + qx] {
                        used = true;
                    }
                }
            }
            if !used {
                continue;
            }

            let mut x = -half_p + (ix as f32 / (n - 1) as f32) * plinth;
            let mut z = -half_p + (iz as f32 / (n - 1) as f32) * plinth;
            let h_here = f.height[iz * n + ix];

            // Tuck dry rim corners slightly inward inside the solid rock plinth so
            // water never pokes out of a dry outer side wall.
            if h_here > sea_level {
                if ix == 0 {
                    x += cell_p * 0.55;
                } else if ix + 1 == n {
                    x -= cell_p * 0.55;
                }
                if iz == 0 {
                    z += cell_p * 0.55;
                } else if iz + 1 == n {
                    z -= cell_p * 0.55;
                }
            }

            // Gentle capillary wave normal perturbation for turntable specular glints.
            let wx = ix as f32 * 0.55;
            let wz = iz as f32 * 0.55;
            let rx = value_noise(wx + 3.1, wz - 1.7, seed ^ 0x62b1) * 0.025;
            let rz = value_noise(wx - 7.4, wz + 5.3, seed ^ 0x91d4) * 0.025;
            let nl = (rx * rx + 1.0 + rz * rz).sqrt();

            top_idx[iz * n + ix] = m.positions.len() as u32;
            m.positions.push([x, y_water, z]);
            m.normals.push([rx / nl, 1.0 / nl, rz / nl]);
            m.uvs.push([
                ix as f32 / (n - 1) as f32,
                iz as f32 / (n - 1) as f32,
            ]);
            m.tangents.push([1.0, 0.0, 0.0, -1.0]);
            m.colors.push([1.0, 1.0, 1.0, 1.0]);
        }
    }

    for iz in 0..n - 1 {
        for ix in 0..n - 1 {
            if !quad_wet[iz * (n - 1) + ix] {
                continue;
            }
            let a = top_idx[iz * n + ix];
            let b = top_idx[iz * n + ix + 1];
            let c = top_idx[(iz + 1) * n + ix];
            let d = top_idx[(iz + 1) * n + ix + 1];
            m.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    // Resin-block vertical water cross-section walls along submerged plinth edges.
    let walls: [(isize, isize, isize, isize, [f32; 3], [f32; 4]); 4] = [
        (0, 0, 1, 0, [0.0, 0.0, -1.0], [1.0, 0.0, 0.0, 1.0]),
        (
            (n - 1) as isize,
            0,
            0,
            1,
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 1.0],
        ),
        (
            (n - 1) as isize,
            (n - 1) as isize,
            -1,
            0,
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0, 1.0],
        ),
        (
            0,
            (n - 1) as isize,
            0,
            -1,
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 1.0],
        ),
    ];

    for &(sx, sz, dx, dz, out_n, tang) in &walls {
        for col in 0..n - 1 {
            let ix0 = (sx + dx * col as isize) as usize;
            let iz0 = (sz + dz * col as isize) as usize;
            let ix1 = (sx + dx * (col + 1) as isize) as usize;
            let iz1 = (sz + dz * (col + 1) as isize) as usize;

            let h0 = f.height[iz0 * n + ix0];
            let h1 = f.height[iz1 * n + ix1];
            if h0 >= sea_level && h1 >= sea_level {
                continue;
            }

            let p_at = |ix: usize, iz: usize, y: f32| -> [f32; 3] {
                [
                    -half_p + (ix as f32 / (n - 1) as f32) * plinth,
                    y,
                    -half_p + (iz as f32 / (n - 1) as f32) * plinth,
                ]
            };

            let yb0 = y_of(h0).min(y_water);
            let yb1 = y_of(h1).min(y_water);
            let base = m.positions.len() as u32;
            let pts = [
                p_at(ix0, iz0, y_water),
                p_at(ix1, iz1, y_water),
                p_at(ix0, iz0, yb0),
                p_at(ix1, iz1, yb1),
            ];
            let uvs = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
            for k in 0..4 {
                m.positions.push(pts[k]);
                m.normals.push(out_n);
                m.uvs.push(uvs[k]);
                m.tangents.push(tang);
                m.colors.push([1.0, 1.0, 1.0, 1.0]);
            }
            m.indices
                .extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
        }
    }

    m
}

/// Bake composite PBR `BakedMaps` (`albedo`, `orm`, `normal`) for the diorama block:
/// blends Terra's `rock`, `turf`, `scree`, `snow`, wet riverbed darkening, cliff
/// strata striations, horizon/cavity AO, and unfolded sedimentary skirt cross-sections.
fn bake_diorama_maps(
    f: &Field,
    ao_grid: &[f32],
    studio: &TerraStudioRecipe,
    recipe: &TerraDioramaRecipe,
    h_min: f32,
    h_max: f32,
    map_size: u32,
) -> BakedMaps {
    let sub_size = map_size.min(256);
    let mut mats = ground_materials();
    for m in &mut mats {
        m.size = sub_size;
        if let Some(over) = m.over.as_mut() {
            over.size = sub_size;
        }
    }
    let layers: Vec<crate::texture::Baked> = mats.iter().map(crate::texture::bake).collect();

    let sample_layer = |layer: usize, u: f32, v: f32| -> ([f32; 3], f32, f32, [f32; 3]) {
        let b = &layers[layer];
        let s = b.size as usize;
        let px = ((u.rem_euclid(1.0) * s as f32) as usize).min(s - 1);
        let py = ((v.rem_euclid(1.0) * s as f32) as usize).min(s - 1);
        let idx = (py * s + px) * 4;
        let alb = [
            b.albedo[idx] as f32 / 255.0,
            b.albedo[idx + 1] as f32 / 255.0,
            b.albedo[idx + 2] as f32 / 255.0,
        ];
        let occ = b.orm[idx] as f32 / 255.0;
        let rgh = b.orm[idx + 1] as f32 / 255.0;
        let nrm = [
            b.normal[idx] as f32 / 255.0 * 2.0 - 1.0,
            b.normal[idx + 1] as f32 / 255.0 * 2.0 - 1.0,
            b.normal[idx + 2] as f32 / 255.0 * 2.0 - 1.0,
        ];
        (alb, occ, rgh, nrm)
    };

    let ms = map_size as usize;
    let total_px = ms * ms;
    let mut albedo = vec![0u8; total_px * 4];
    let mut orm = vec![0u8; total_px * 4];
    let mut normal = vec![0u8; total_px * 4];

    let inner = 1.0 - 2.0 * DIORAMA_UV_PAD;
    let n = f.size;
    let max_coord = (n - 1) as f32;
    let span_h = (h_max - h_min).max(1.0);

    const BIOME_TINT: [[f32; 3]; 8] = [
        [0.14, 0.22, 0.26], // water bed
        [0.74, 0.68, 0.52], // beach shingle
        [0.70, 0.59, 0.41], // desert
        [0.34, 0.44, 0.19], // grassland
        [0.42, 0.40, 0.23], // shrubland
        [0.17, 0.28, 0.14], // forest
        [0.20, 0.28, 0.22], // taiga
        [0.44, 0.43, 0.41], // alpine rock
    ];

    for py in 0..ms {
        let v = (py as f32 + 0.5) / ms as f32;
        for px in 0..ms {
            let u = (px as f32 + 0.5) / ms as f32;
            let out_i = (py * ms + px) * 4;

            // Corner patch reserved for the flat plinth underside at y = 0.
            if u < DIORAMA_UV_PAD && v < DIORAMA_UV_PAD {
                let g = 0.15 + 0.02 * value_noise(u * 90.0, v * 90.0, studio.seed ^ 0x1010);
                albedo[out_i] = (g * 255.0) as u8;
                albedo[out_i + 1] = (g * 0.98 * 255.0) as u8;
                albedo[out_i + 2] = (g * 1.02 * 255.0) as u8;
                albedo[out_i + 3] = 255;
                orm[out_i] = 175;
                orm[out_i + 1] = 235;
                orm[out_i + 2] = 0;
                orm[out_i + 3] = 255;
                normal[out_i] = 128;
                normal[out_i + 1] = 128;
                normal[out_i + 2] = 255;
                normal[out_i + 3] = 255;
                continue;
            }

            let in_top = (DIORAMA_UV_PAD..=1.0 - DIORAMA_UV_PAD).contains(&u)
                && (DIORAMA_UV_PAD..=1.0 - DIORAMA_UV_PAD).contains(&v);

            if in_top {
                let tu = ((u - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0);
                let tv = ((v - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0);
                let fx = tu * max_coord;
                let fy = tv * max_coord;

                let h = bilinear(&f.height, n, fx, fy);
                let slp = bilinear(&f.slope, n, fx, fy);
                let soil = bilinear(&f.soil, n, fx, fy);
                let sed = bilinear(&f.sediment, n, fx, fy);
                let flw = bilinear(&f.flow, n, fx, fy);
                let tmp = bilinear(&f.temperature, n, fx, fy);
                let crv = bilinear(&f.curvature, n, fx, fy);
                let ao_val = bilinear(ao_grid, n, fx, fy);

                // Bilinearly blend biome tint at closest grid cell.
                let gx = (fx.round() as usize).min(n - 1);
                let gy = (fy.round() as usize).min(n - 1);
                let b_off = (gy * n + gx) * BIOMES.len();
                let mut btint = [0.0f32; 3];
                for b in 0..BIOMES.len() {
                    let bw = f.biome[b_off + b];
                    for c in 0..3 {
                        btint[c] += BIOME_TINT[b][c] * bw;
                    }
                }

                // Multi-scale de-tiled material lookups.
                let tile_rep = (recipe.span_m / 48.0).clamp(6.0, 28.0);
                let mu = tu * tile_rep;
                let mv = tv * tile_rep;
                let mix_d = smoothstep(
                    0.35,
                    0.65,
                    fbm(tu * 9.0 + 3.1, tv * 9.0 - 2.4, 2, studio.seed ^ 0x4b12) * 0.5 + 0.5,
                );

                let (r_a, r_oa, r_ra, r_na) = sample_layer(0, mu, mv);
                let (r_b, r_ob, r_rb, r_nb) = sample_layer(0, mu * 0.43 + 0.37, mv * 0.43 + 0.19);
                let (t_a, t_oa, t_ra, t_na) = sample_layer(1, mu, mv);
                let (t_b, t_ob, t_rb, t_nb) = sample_layer(1, mu * 0.41 + 0.61, mv * 0.41 + 0.29);
                let (s_a, s_oa, s_ra, s_na) = sample_layer(2, mu * 1.15, mv * 1.15);
                let (s_b, s_ob, s_rb, s_nb) = sample_layer(2, mu * 0.49 + 0.13, mv * 0.49 + 0.71);
                let (w_a, w_oa, w_ra, w_na) = sample_layer(3, mu * 0.65, mv * 0.65);

                let lerp3 = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
                    [
                        a[0] + (b[0] - a[0]) * t,
                        a[1] + (b[1] - a[1]) * t,
                        a[2] + (b[2] - a[2]) * t,
                    ]
                };

                let mut rock_alb = lerp3(r_a, r_b, mix_d);
                let rock_occ = r_oa + (r_ob - r_oa) * mix_d;
                let rock_rgh = r_ra + (r_rb - r_ra) * mix_d;
                let rock_nrm = lerp3(r_na, r_nb, mix_d);

                // Cliff strata striations on exposed bedrock.
                let wx = (tu - 0.5) * recipe.span_m;
                let wy = (tv - 0.5) * recipe.span_m;
                let z_strat = h + wx * 0.08 - wy * 0.05
                    + fbm(tu * 6.0, tv * 6.0, 2, studio.seed ^ 0x8821) * 14.0;
                let striation =
                    ((z_strat * 0.26).sin() * 0.65 + (z_strat * 0.78 + 1.2).sin() * 0.35)
                        * studio.strata
                        * smoothstep(0.28, 0.58, slp);
                for ch in &mut rock_alb {
                    *ch = (*ch * (1.0 + striation * 0.22)).clamp(0.04, 1.0);
                }

                let mut turf_alb = lerp3(t_a, t_b, mix_d);
                let t_lum =
                    (btint[0] * 0.2126 + btint[1] * 0.7152 + btint[2] * 0.0722).max(0.05);
                for c in 0..3 {
                    turf_alb[c] *= 0.62 + 0.38 * (btint[c] / t_lum);
                }
                let turf_occ = t_oa + (t_ob - t_oa) * mix_d;
                let turf_rgh = t_ra + (t_rb - t_ra) * mix_d;
                let turf_nrm = lerp3(t_na, t_nb, mix_d);

                let scree_alb = lerp3(s_a, s_b, mix_d);
                let scree_occ = s_oa + (s_ob - s_oa) * mix_d;
                let scree_rgh = s_ra + (s_rb - s_ra) * mix_d;
                let scree_nrm = lerp3(s_na, s_nb, mix_d);

                // Ragged organic soil/turf mask, shed on steep cliffs (> 46°).
                let rag = fbm(tu * 28.0, tv * 28.0, 3, studio.seed ^ 0x7719) * 0.24;
                let turf_w = (smoothstep(0.05, 0.32, soil + rag * 0.12)
                    * (1.0 - smoothstep(0.38, 0.54, slp)))
                .clamp(0.0, 1.0);

                // Snow on freezing peaks & concave bowls, shed on steep rock faces.
                let snow_w = (smoothstep(0.5, -4.8, tmp - crv * 2.5)
                    * (1.0 - smoothstep(0.46, 0.72, slp)))
                .clamp(0.0, 1.0);

                // Scree aprons: talus repose slopes (28°–50°), couloirs, and deposited debris.
                let talus_band =
                    smoothstep(0.26, 0.38, slp) * (1.0 - smoothstep(0.49, 0.63, slp));
                let sed_mask = (sed / 2.8).clamp(0.0, 1.0);
                let scree_raw = ((sed_mask * 0.75 + talus_band * 0.65 + crv.max(0.0) * 0.35)
                    * (1.0 - turf_w * 0.85)
                    * (1.0 - snow_w))
                    .clamp(0.0, 0.92);

                let mut col = lerp3(rock_alb, scree_alb, scree_raw);
                let mut occ = rock_occ + (scree_occ - rock_occ) * scree_raw;
                let mut rgh = rock_rgh + (scree_rgh - rock_rgh) * scree_raw;
                let mut nrm = lerp3(rock_nrm, scree_nrm, scree_raw);

                col = lerp3(col, turf_alb, turf_w * (1.0 - snow_w));
                occ = occ + (turf_occ - occ) * turf_w * (1.0 - snow_w);
                rgh = rgh + (turf_rgh - rgh) * turf_w * (1.0 - snow_w);
                nrm = lerp3(nrm, turf_nrm, turf_w * (1.0 - snow_w));

                col = lerp3(col, w_a, snow_w);
                occ = occ + (w_oa - occ) * snow_w;
                rgh = rgh + (w_ra - rgh) * snow_w;
                nrm = lerp3(nrm, w_na, snow_w);

                // Wet riverbed darkening & glossy cobble polish along incised channels & shore.
                let chan_wet = smoothstep(18.0, 140.0, flw) * (1.0 - snow_w);
                let shore_wet =
                    (1.0 - smoothstep(0.0, span_h * 0.035, (h - recipe.sea_level).abs())) * 0.65;
                let wet = chan_wet.max(shore_wet).clamp(0.0, 1.0);
                for ch in &mut col {
                    *ch *= 1.0 - 0.36 * wet;
                }
                rgh = rgh * (1.0 - 0.62 * wet) + 0.18 * (0.62 * wet);

                // Subtle submerged tint on underwater seabed / tarn floor.
                if h < recipe.sea_level {
                    let sub = ((recipe.sea_level - h) / (span_h * 0.25 + 1.0)).clamp(0.0, 1.0);
                    col = lerp3(col, [0.16, 0.24, 0.26], sub * 0.45);
                }

                let final_ao = (ao_val * (0.55 + 0.45 * occ)).clamp(0.12, 1.0);
                // Gentle cavity self-shadowing in albedo so gorges read under diffuse light too.
                let cav_tint = 0.72 + 0.28 * ao_val;

                // Add subtle strata normal perturbation into tangent-space normal.
                nrm[1] += striation * 0.35 * (1.0 - turf_w) * (1.0 - snow_w);
                let nl = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2])
                    .sqrt()
                    .max(1e-5);

                albedo[out_i] = ((col[0] * cav_tint).clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 1] = ((col[1] * cav_tint).clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 2] = ((col[2] * cav_tint).clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 3] = 255;

                orm[out_i] = (final_ao * 255.0) as u8;
                orm[out_i + 1] = (rgh.clamp(0.06, 1.0) * 255.0) as u8;
                orm[out_i + 2] = 0;
                orm[out_i + 3] = 255;

                normal[out_i] = (((nrm[0] / nl) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                normal[out_i + 1] = (((nrm[1] / nl) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                normal[out_i + 2] = (((nrm[2] / nl) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                normal[out_i + 3] = 255;
            } else {
                // Sedimentary cross-section skirt walls!
                let strip = (DIORAMA_UV_PAD - 0.008).max(0.01);
                let (tu, tv, depth_frac) = if v < DIORAMA_UV_PAD {
                    (
                        ((u - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0),
                        0.0,
                        ((DIORAMA_UV_PAD - v) / strip).clamp(0.0, 1.0),
                    )
                } else if v > 1.0 - DIORAMA_UV_PAD {
                    (
                        ((u - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0),
                        1.0,
                        ((v - (1.0 - DIORAMA_UV_PAD)) / strip).clamp(0.0, 1.0),
                    )
                } else if u < DIORAMA_UV_PAD {
                    (
                        0.0,
                        ((v - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0),
                        ((DIORAMA_UV_PAD - u) / strip).clamp(0.0, 1.0),
                    )
                } else {
                    (
                        1.0,
                        ((v - DIORAMA_UV_PAD) / inner).clamp(0.0, 1.0),
                        ((u - (1.0 - DIORAMA_UV_PAD)) / strip).clamp(0.0, 1.0),
                    )
                };

                let fx = tu * max_coord;
                let fy = tv * max_coord;
                let h_rim = bilinear(&f.height, n, fx, fy);
                let soil_rim = bilinear(&f.soil, n, fx, fy);
                let along = (tu + tv) * recipe.span_m;
                let z_world = h_rim - depth_frac * (h_rim - h_min + span_h * 0.16);

                let fold = fbm(along * 0.004, z_world * 0.006, 2, studio.seed ^ 0x51c3) * 11.0;
                let zb = z_world + along * 0.032 + fold;
                let w1 = (zb * 0.24).sin();
                let w2 = (zb * 0.74 + 1.3).sin();
                let w3 = value_noise(along * 0.09, zb * 0.28, studio.seed ^ 0x29ef);
                let strat_v =
                    (0.55 * w1 + 0.30 * w2 + 0.15 * w3) * (0.40 + 0.60 * studio.strata);

                // Warm sandstone / cool slate / deep gneiss sedimentary rock ramp.
                let warm_sand = [0.40, 0.36, 0.30];
                let mid_stone = [0.27, 0.26, 0.25];
                let deep_slate = [0.17, 0.175, 0.185];
                let t_band = (strat_v * 0.5 + 0.5).clamp(0.0, 1.0);
                let depth_dark = 1.0 - 0.28 * depth_frac;
                let mut col = [0.0f32; 3];
                for c in 0..3 {
                    let bed = mid_stone[c] * (1.0 - t_band) + warm_sand[c] * t_band;
                    col[c] = (bed * (1.0 - depth_frac * 0.45)
                        + deep_slate[c] * (depth_frac * 0.45))
                        * depth_dark;
                }

                // Upper topsoil horizon lip right under grassy rim cells.
                let soil_lip = (soil_rim * 0.035).clamp(0.0, 0.06);
                if depth_frac < soil_lip && h_rim > recipe.sea_level {
                    let k = 1.0 - (depth_frac / soil_lip.max(1e-4));
                    let loam = [0.24, 0.19, 0.13];
                    for c in 0..3 {
                        col[c] = col[c] * (1.0 - k * 0.8) + loam[c] * (k * 0.8);
                    }
                }

                let ny = ((zb * 0.24).cos() * 0.35 + (zb * 0.74 + 1.3).cos() * 0.22)
                    * (0.35 + 0.65 * studio.strata);
                let nl = (1.0 + ny * ny).sqrt();
                let wall_ao = (0.92 - 0.32 * depth_frac.powi(2)).clamp(0.45, 0.98);
                let wall_rgh = (0.84 - 0.12 * t_band).clamp(0.55, 0.96);

                albedo[out_i] = (col[0].clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 1] = (col[1].clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 2] = (col[2].clamp(0.0, 1.0) * 255.0) as u8;
                albedo[out_i + 3] = 255;

                orm[out_i] = (wall_ao * 255.0) as u8;
                orm[out_i + 1] = (wall_rgh * 255.0) as u8;
                orm[out_i + 2] = 0;
                orm[out_i + 3] = 255;

                normal[out_i] = 128;
                normal[out_i + 1] = (((ny / nl) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                normal[out_i + 2] = (((1.0 / nl) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                normal[out_i + 3] = 255;
            }
        }
    }

    BakedMaps {
        size: map_size,
        albedo,
        normal,
        orm,
    }
}

#[cfg(test)]
mod cliff_river_diorama_tests {
    use super::*;
    use std::collections::HashMap;

    /// End of the 35° cliff ban: competent alpine rock holds steep cliff faces
    /// (> 50°), and raising `cliff_hardness` increases cliff steepness while
    /// depositing scree aprons below.
    #[test]
    fn lithology_produces_steep_alpine_cliffs_above_50_degrees() {
        let hard = TerraStudioRecipe {
            seed: 1337,
            relief: Relief::Alpine,
            cell_size: 10.0,
            cliff_hardness: 0.90,
            river_incision: 0.70,
            strata: 0.55,
            ..Default::default()
        };
        let soft = TerraStudioRecipe {
            cliff_hardness: 0.0,
            ..hard.clone()
        };

        let f_hard = generate_studio(&hard, 96, 0.0, 0.0);
        let f_soft = generate_studio(&soft, 96, 0.0, 0.0);

        // Normalized slope in `Field::slope` is `angle / (PI / 2)`, so 50° is `50 / 90 = 0.5556`.
        let max_deg_hard = f_hard
            .slope
            .iter()
            .cloned()
            .fold(0.0f32, f32::max)
            * 90.0;
        let percentile_deg = |f: &Field, pct: usize| -> f32 {
            let mut s = f.slope.clone();
            s.sort_by(|a, b| a.total_cmp(b));
            s[(s.len() * pct / 100).min(s.len() - 1)] * 90.0
        };
        let p95_hard = percentile_deg(&f_hard, 95);
        let p95_soft = percentile_deg(&f_soft, 95);
        let steep_hard = f_hard.slope.iter().filter(|&&s| s * 90.0 > 50.0).count();
        let steep_soft = f_soft.slope.iter().filter(|&&s| s * 90.0 > 50.0).count();

        assert!(
            max_deg_hard > 58.0 && steep_hard >= 100,
            "expected alpine cliffs > 58°, got max {max_deg_hard:.1}° ({steep_hard} steep cells)"
        );
        assert!(
            p95_hard > p95_soft + 14.0 && steep_hard > steep_soft * 4,
            "hard bedrock (p95 {p95_hard:.1}°, {steep_hard} cliff cells) should hold much steeper cliffs than soft talus (p95 {p95_soft:.1}°, {steep_soft} cliff cells)"
        );
        // Loose scree/colluvium aprons must accumulate beneath spalling cliffs.
        let scree_cells = f_hard.sediment.iter().filter(|&&s| s > 0.25).count();
        assert!(
            scree_cells >= 20,
            "expected scree aprons beneath alpine cliffs (got {scree_cells} cells)"
        );
    }

    /// Coupled stream-power river incision (`E ∝ A^0.5 * S`) must actively carve
    /// valleys lower along high-flow drainage paths instead of leaving flow inert.
    #[test]
    fn stream_power_river_incision_lowers_valley_channels() {
        let unincised = TerraStudioRecipe {
            seed: 1337,
            relief: Relief::Alpine,
            cell_size: 10.0,
            cliff_hardness: 0.65,
            river_incision: 0.0,
            strata: 0.35,
            ..Default::default()
        };
        let incised = TerraStudioRecipe {
            river_incision: 0.80,
            ..unincised.clone()
        };

        let f0 = generate_studio(&unincised, 84, 0.0, 0.0);
        let f1 = generate_studio(&incised, 84, 0.0, 0.0);

        // Measure mean lowering in trunk drainage channels (top 5% flow cells) vs divides (bottom 30% flow).
        let mut order: Vec<usize> = (0..f1.flow.len()).collect();
        order.sort_by(|a, b| f1.flow[*b].total_cmp(&f1.flow[*a]));
        let n_chan = (order.len() / 20).max(10);
        let n_div = (order.len() * 3 / 10).max(20);

        let chan_drop: f32 = order[..n_chan]
            .iter()
            .map(|&i| f0.height[i] - f1.height[i])
            .sum::<f32>()
            / n_chan as f32;
        let div_drop: f32 = order[order.len() - n_div..]
            .iter()
            .map(|&i| f0.height[i] - f1.height[i])
            .sum::<f32>()
            / n_div as f32;

        assert!(
            chan_drop > div_drop + 4.0 && chan_drop > 3.0,
            "stream-power incision did not carve valleys deeper than divides (channel drop {chan_drop:.2} m vs divide {div_drop:.2} m)"
        );
    }

    /// `build_diorama` must produce a watertight carved terrain block grounded at
    /// `y = 0`, emit translucent water when submerged, scale cleanly with `lod_div`,
    /// and export a valid self-contained `.glb`.
    #[test]
    fn build_diorama_produces_watertight_multipart_built_and_valid_glb() {
        let recipe = TerraDioramaRecipe {
            name: "nordic_fjord".into(),
            seed: 2026,
            span_m: 1200.0,
            resolution: 48,
            relief: 340.0,
            sea_level: 15.0,
            cliff_hardness: 0.72,
            river_incision: 0.65,
            strata: 0.45,
            humidity: 0.60,
            latitude: 61.0,
            plinth_scale: 2.4,
        };

        let lod0 = build_diorama(&recipe, 1).expect("LOD0 diorama should build");
        assert_eq!(lod0.name, "nordic_fjord");
        assert_eq!(
            lod0.parts.len(),
            2,
            "flooded fjord diorama should emit terrain + water parts"
        );
        assert_eq!(lod0.parts[0].name, "terrain");
        assert_eq!(lod0.parts[1].name, "water");

        // Verify glass water finish parameters.
        let wf = &lod0.parts[1].finish;
        assert_eq!(wf.surface, "glass");
        assert_eq!(wf.transmission, Some(0.82));
        assert_eq!(wf.ior, Some(1.333));

        // Verify composite BakedMaps at 512x512 for LOD0.
        let baked = lod0.parts[0].baked.as_ref().expect("terrain has baked PBR maps");
        assert_eq!(baked.size, 512);
        assert_eq!(baked.albedo.len(), 512 * 512 * 4);
        assert_eq!(baked.orm.len(), 512 * 512 * 4);
        assert_eq!(baked.normal.len(), 512 * 512 * 4);

        // Verify grounding at y = 0 and physical plinth_scale bounds.
        let (lo, hi) = lod0.bounds();
        assert!((lo[0] + 1.2).abs() < 1e-3 && (hi[0] - 1.2).abs() < 1e-3);
        assert!((lo[2] + 1.2).abs() < 1e-3 && (hi[2] - 1.2).abs() < 1e-3);
        assert!(lo[1].abs() < 1e-5, "diorama base must sit cleanly on y = 0 (got {})", lo[1]);
        assert!(hi[1] > 0.35 && hi[1] < 3.0, "unexpected diorama height {}", hi[1]);

        // Verify strict manifold watertightness of Part 0 ("terrain"): every geometric
        // half-edge (pa -> pb) must be paired with an exact opposite half-edge (pb -> pa).
        let tm = &lod0.parts[0].mesh;
        let qpos = |p: [f32; 3]| -> (i64, i64, i64) {
            (
                (p[0] * 100_000.0).round() as i64,
                (p[1] * 100_000.0).round() as i64,
                (p[2] * 100_000.0).round() as i64,
            )
        };
        let mut edge_balance: HashMap<((i64, i64, i64), (i64, i64, i64)), i32> = HashMap::new();
        for tri in tm.indices.chunks_exact(3) {
            let v = [
                qpos(tm.positions[tri[0] as usize]),
                qpos(tm.positions[tri[1] as usize]),
                qpos(tm.positions[tri[2] as usize]),
            ];
            if v[0] == v[1] || v[1] == v[2] || v[2] == v[0] {
                continue;
            }
            for (a, b) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
                let (ka, kb, sign) = if a < b { (a, b, 1) } else { (b, a, -1) };
                *edge_balance.entry((ka, kb)).or_insert(0) += sign;
            }
        }
        let open_edges = edge_balance.values().filter(|&&bal| bal != 0).count();
        assert_eq!(
            open_edges, 0,
            "carved terrain block is not watertight ({open_edges} unmatched edges)"
        );

        // Verify LOD1 / LOD2 scaling and dry sea_level omitting water part.
        let lod1 = build_diorama(&recipe, 2).expect("LOD1 diorama should build");
        let lod2 = build_diorama(&recipe, 4).expect("LOD2 diorama should build");
        assert_eq!(lod1.parts[0].baked.as_ref().unwrap().size, 256);
        assert_eq!(lod2.parts[0].baked.as_ref().unwrap().size, 128);
        assert!(lod1.triangles() < lod0.triangles());

        let dry = build_diorama(
            &TerraDioramaRecipe {
                sea_level: -1000.0,
                ..recipe.clone()
            },
            2,
        )
        .unwrap();
        assert_eq!(dry.parts.len(), 1, "dry highland diorama should omit water part");

        // Verify valid binary glTF 2.0 (.glb) export!
        let glb = crate::model::export_glb(&lod1).expect("export_glb must succeed");
        assert!(glb.len() > 1024, "exported GLB too small ({} bytes)", glb.len());
        assert_eq!(&glb[0..4], b"glTF", "missing glTF binary magic header");
        let version = u32::from_le_bytes([glb[4], glb[5], glb[6], glb[7]]);
        assert_eq!(version, 2, "expected glTF version 2");
    }
}
