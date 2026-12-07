//! Terra without edges: one landscape, any tile of it, in any order.
//!
//! Erosion is a simulation over a grid, so it has edges, and two grids that cover the same ground erode it two ways.
//! A world that streams in tiles cannot simulate tile by tile (the tiles disagree where they meet), and it cannot
//! simulate everything first (there is no everything). This does neither:
//!
//! - The ground is covered by REGIONS on a fixed grid in world cells, each overlapping its neighbours by half. A
//!   region is one simulation, the same whoever asks for it, kept once made.
//! - Every cell lies in four regions. Its value is their weighted mean, with weights that are smooth, fall to nothing
//!   at a region's edge (where a simulation is at its worst) and sum to one. A blend of that kind has no seam to find:
//!   a cell's value depends only on where it is in the world, never on which tile was asked for.
//! - Regions come in LEVELS. The coarsest erodes the recipe's own uplift on big cells, so valleys and rivers are as
//!   long as its regions are wide. Each finer level starts from the level above (already eroded, read smoothly) plus
//!   the detail the coarser grid could not hold, and lets water run over that. So neighbouring fine regions agree on
//!   every large shape before they start, and what they still differ in is small enough for the blend to hide.
//!
//! Pure but for the cache; the same recipe gives the same world on every machine.

use crate::terrain::{self, Field, TerraStudioRecipe, BIOMES};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};

/// One scale of the world: how big a cell is, and how many cells across a region is (even).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    pub cell: f32,
    pub region: usize,
}

/// An endless landscape. Ask it for any square of cells; see the module doc.
pub struct World {
    recipe: TerraStudioRecipe,
    levels: Vec<Level>,
    /// How much the land's height follows its provinces (0: one relief everywhere; 1: lowlands to ranges).
    provinces: f32,
    /// The ground as it is given (a real place's measured height, metres at a point in metres), when the
    /// world is not raised from its recipe.
    ground: Option<Ground>,
    cache: Mutex<Cache>,
    /// Woken when a region is done, for those waiting on one another thread is making.
    done: Condvar,
}

/// A height in metres for any point in metres: see [`World::with_ground`].
pub type Ground = Arc<dyn Fn(f32, f32) -> f32 + Send + Sync>;

#[derive(Default)]
struct Cache {
    regions: HashMap<(usize, i64, i64), (Arc<Field>, u64)>,
    /// Regions some thread is simulating right now: nobody else starts the same one.
    making: HashSet<(usize, i64, i64)>,
    tick: u64,
}

/// Regions kept at once. One is a few megabytes; a walker needs a dozen near them.
const KEPT: usize = 96;

/// Weight of a region at `u` (0..1 across it): nothing at the edges, all in the middle, and with the neighbour half a
/// region along the two always sum to one.
fn hat(u: f32) -> f32 {
    let t = (if u < 0.5 { 2.0 * u } else { 2.0 - 2.0 * u }).clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// A smooth read of a square grid at a point between its cells (Catmull-Rom): no creases where the cells meet, which
/// a straight-line read leaves and erosion then carves into a grid of ridges.
fn smooth_read(v: &[f32], n: usize, fx: f32, fy: f32) -> f32 {
    let (x, y) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x, fy - y);
    let at = |i: isize, j: isize| v[(j.clamp(0, n as isize - 1) as usize) * n + i.clamp(0, n as isize - 1) as usize];
    let cubic = |p: [f32; 4], t: f32| p[1] + 0.5 * t * (p[2] - p[0] + t * (2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3] + t * (3.0 * (p[1] - p[2]) + p[3] - p[0])));
    let (xi, yi) = (x as isize, y as isize);
    let row = |j: isize| cubic([at(xi - 1, j), at(xi, j), at(xi + 1, j), at(xi + 2, j)], tx);
    cubic([row(yi - 1), row(yi), row(yi + 1), row(yi + 2)], ty)
}

impl World {
    /// The world of a recipe: its own cell size for the ground you stand on, and a level eight times coarser under
    /// it for the valleys and rivers.
    pub fn new(recipe: TerraStudioRecipe) -> World {
        let fine = recipe.cell_size.max(0.5);
        World::with_levels(recipe, vec![Level { cell: fine * 8.0, region: 192 }, Level { cell: fine, region: 192 }])
    }

    /// With its levels given, coarsest first. Each level's cell is a whole number of the next one's.
    pub fn with_levels(recipe: TerraStudioRecipe, levels: Vec<Level>) -> World {
        assert!(!levels.is_empty() && levels.iter().all(|l| l.region >= 16 && l.region % 2 == 0), "a level's region is even and at least 16 cells");
        for pair in levels.windows(2) {
            let ratio = pair[0].cell / pair[1].cell;
            assert!(ratio >= 2.0 && (ratio - ratio.round()).abs() < 1e-4, "each level's cell is a whole number of the next one's");
        }
        World { recipe, levels, provinces: 0.0, ground: None, cache: Mutex::new(Cache::default()), done: Condvar::new() }
    }

    /// With PROVINCES: the recipe's relief at full height only where the land stands high ([`World::rise`]), and
    /// sinking to low rolling country between, so one world holds plains, foothills and ranges. `share` is how
    /// much of that to apply (0 none, 1 all). Set before the first tile is asked for.
    pub fn with_provinces(mut self, share: f32) -> World {
        self.provinces = share.clamp(0.0, 1.0);
        self
    }

    /// With the ground GIVEN: its height comes from `ground` (a real place, as measured) and not from the
    /// recipe's uplift. Such ground has been cut by its own rivers already, so the coarse level leaves it as
    /// it stands and the fine level only roughens it a little; drainage, climate, soil and cover are read off
    /// it as off any land. `ground` is asked from several threads and must answer the same every time.
    /// Set before the first tile is asked for.
    pub fn with_ground(mut self, ground: Ground) -> World {
        self.ground = Some(ground);
        self
    }

    /// Whether the ground is given ([`World::with_ground`]).
    pub fn is_given(&self) -> bool {
        self.ground.is_some()
    }

    /// How high the land stands at a point (metres), 0 (lowland) to 1 (the heart of a range): slow noise several
    /// ranges wide, the same at every level.
    pub fn rise(&self, wx: f32, wy: f32) -> f32 {
        let w = self.recipe.wavelength_m.unwrap_or(2600.0).max(120.0) * 3.2;
        let s = self.recipe.seed ^ 0x7a31;
        let (x, y) = (wx / w, wy / w);
        let n = 0.55 * terrain::value_noise_pub(x, y, s) + 0.30 * terrain::value_noise_pub(x * 2.1 + 7.3, y * 2.1 - 3.1, s.wrapping_add(1)) + 0.15 * terrain::value_noise_pub(x * 4.3 - 5.9, y * 4.3 + 8.2, s.wrapping_add(2));
        let t = ((n - 0.36) / 0.30).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Look over a wide stretch of the world without simulating any of it: the best point within `reach` metres of
    /// `(cx, cy)` (metres), tried every `step` metres. `score` is given [`World::rise`] and the ground's height
    /// before erosion there (higher is better, `None` is unfit); of equals the nearest wins. This is how a wish
    /// like "a steep snowy range" or "a shore under mountains" finds its region; [`World::find`] then finds the spot.
    pub fn scout(&self, cx: f32, cy: f32, reach: f32, step: f32, score: impl Fn(f32, f32) -> Option<f32>) -> Option<(f32, f32)> {
        let recipe = TerraStudioRecipe { cell_size: self.far_cell(), ..self.recipe.clone() };
        let n = (reach / step.max(1.0)).ceil() as i32;
        let mut best: Option<(f32, i32, (f32, f32))> = None;
        for j in -n..=n {
            for i in -n..=n {
                let (wx, wy) = (cx + i as f32 * step, cy + j as f32 * step);
                let Some(s) = score(self.rise(wx, wy), self.uplift(wx, wy, &recipe)) else { continue };
                let d = i * i + j * j;
                if best.map_or(true, |(bs, bd, _)| s > bs || (s == bs && d < bd)) {
                    best = Some((s, d, (wx, wy)));
                }
            }
        }
        best.map(|b| b.2)
    }

    /// The ground before any water has run over it: the recipe's uplift, shaped by the provinces.
    fn uplift(&self, wx: f32, wy: f32, recipe: &TerraStudioRecipe) -> f32 {
        if let Some(ground) = &self.ground {
            return ground(wx, wy);
        }
        let h = terrain::uplift_studio(wx, wy, recipe);
        if self.provinces <= 0.0 {
            return h;
        }
        let keep = 1.0 - self.provinces * (1.0 - (0.10 + 0.90 * self.rise(wx, wy).powf(1.3)));
        // Lowlands stand a little above the sea, so they are land with lakes and inlets, not shallows.
        recipe.sea_level + (h - recipe.sea_level) * keep + 22.0 * (1.0 - keep)
    }

    /// The height of the land at a point (metres) as it was raised, before any water ran over it: what the
    /// land is like too far off to be worth simulating. It costs a few noise lookups, so a horizon can be
    /// drawn tens of kilometres out. Erosion lowers and cuts the real ground, so this stands a little higher
    /// and smoother than [`World::far`] says of the same place.
    pub fn raised(&self, wx: f32, wy: f32) -> f32 {
        self.uplift(wx, wy, &TerraStudioRecipe { cell_size: self.far_cell(), ..self.recipe.clone() })
    }

    /// Metres per cell of the ground level.
    pub fn cell(&self) -> f32 {
        self.levels[self.levels.len() - 1].cell
    }

    pub fn recipe(&self) -> &TerraStudioRecipe {
        &self.recipe
    }

    /// The square of ground cells whose south-west corner is world cell `(x0, y0)`, `size` across.
    pub fn tile(&self, x0: i64, y0: i64, size: usize) -> Field {
        self.window(self.levels.len() - 1, x0, y0, size)
    }

    /// The same ground seen from far away: a square of the coarsest level's cells ([`World::far_cell`] metres each),
    /// south-west corner at coarse cell `(x0, y0)`. It holds the valleys, ridges and shores, never the small detail.
    pub fn far(&self, x0: i64, y0: i64, size: usize) -> Field {
        self.window(0, x0, y0, size)
    }

    /// Metres per cell of [`World::far`].
    pub fn far_cell(&self) -> f32 {
        self.levels[0].cell
    }

    /// Ground cells per far cell.
    pub fn far_ratio(&self) -> i64 {
        (self.levels[0].cell / self.cell()).round() as i64
    }

    /// The best place within `reach` far cells of far cell `(cx, cy)`, as a far cell: `score` judges each cell of
    /// the far view (higher is better, `None` is unfit), and of equals the nearest to the centre wins.
    pub fn find(&self, cx: i64, cy: i64, reach: usize, score: impl Fn(&Field, usize, usize) -> Option<f32>) -> Option<(i64, i64)> {
        let size = reach * 2 + 1;
        let (x0, y0) = (cx - reach as i64, cy - reach as i64);
        let far = self.far(x0, y0, size);
        let mut best: Option<(f32, i64, (i64, i64))> = None;
        for y in 0..size {
            for x in 0..size {
                let Some(s) = score(&far, x, y) else { continue };
                let (dx, dy) = (x as i64 - reach as i64, y as i64 - reach as i64);
                let d = dx * dx + dy * dy;
                if best.map_or(true, |(bs, bd, _)| s > bs || (s == bs && d < bd)) {
                    best = Some((s, d, (x0 + x as i64, y0 + y as i64)));
                }
            }
        }
        best.map(|b| b.2)
    }

    /// The regions of a level that hold any of the cells `x0 .. x0 + size`.
    fn span(&self, level: usize, x0: i64, size: usize) -> std::ops::RangeInclusive<i64> {
        let stride = (self.levels[level].region / 2) as i64;
        x0.div_euclid(stride) - 1..=(x0 + size as i64 - 1).div_euclid(stride)
    }

    fn window(&self, level: usize, x0: i64, y0: i64, size: usize) -> Field {
        let Level { cell, region } = self.levels[level];
        let stride = (region / 2) as i64;
        // Make what is missing, side by side; what they all start from (the level above) first, once.
        let mut wanted = vec![];
        for j in self.span(level, y0, size) {
            for i in self.span(level, x0, size) {
                if !self.cache.lock().unwrap().regions.contains_key(&(level, i, j)) {
                    wanted.push((i, j));
                }
            }
        }
        if wanted.len() > 1 {
            if level > 0 {
                let ratio = (self.levels[level - 1].cell / cell).round() as i64;
                let (lo, hi) = (|v: i64| v.div_euclid(ratio) - 3, |v: i64| v.div_euclid(ratio) + 4);
                let xs: Vec<i64> = wanted.iter().map(|w| w.0 * stride).collect();
                let ys: Vec<i64> = wanted.iter().map(|w| w.1 * stride).collect();
                let (ax, ay) = (lo(*xs.iter().min().unwrap()), lo(*ys.iter().min().unwrap()));
                let (bx, by) = (hi(*xs.iter().max().unwrap() + region as i64), hi(*ys.iter().max().unwrap() + region as i64));
                let _ = self.window(level - 1, ax, ay, (bx - ax).max(by - ay) as usize);
            }
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(wanted.len());
            let next = Mutex::new(wanted.into_iter());
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| loop {
                        let Some((i, j)) = next.lock().unwrap().next() else { break };
                        self.region(level, i, j);
                    });
                }
            });
        }

        let n = size * size;
        let mut f = Field {
            size,
            cell_size: cell,
            height: vec![0.0; n],
            sediment: vec![0.0; n],
            flow: vec![0.0; n],
            slope: vec![0.0; n],
            temperature: vec![0.0; n],
            moisture: vec![0.0; n],
            soil: vec![0.0; n],
            curvature: vec![0.0; n],
            biome: vec![0.0; n * BIOMES.len()],
        };
        for j in self.span(level, y0, size) {
            for i in self.span(level, x0, size) {
                let part = self.region(level, i, j);
                // The cells of this region that fall in the window.
                let (rx, ry) = (i * stride, j * stride);
                let (xa, xb) = (rx.max(x0), (rx + region as i64).min(x0 + size as i64));
                let (ya, yb) = (ry.max(y0), (ry + region as i64).min(y0 + size as i64));
                for wy in ya..yb {
                    let ly = (wy - ry) as usize;
                    let weight_y = hat((ly as f32 + 0.5) / region as f32);
                    for wx in xa..xb {
                        let lx = (wx - rx) as usize;
                        let w = weight_y * hat((lx as f32 + 0.5) / region as f32);
                        let (s, d) = (ly * region + lx, (wy - y0) as usize * size + (wx - x0) as usize);
                        f.height[d] += w * part.height[s];
                        f.sediment[d] += w * part.sediment[s];
                        f.flow[d] += w * part.flow[s];
                        f.slope[d] += w * part.slope[s];
                        f.temperature[d] += w * part.temperature[s];
                        f.moisture[d] += w * part.moisture[s];
                        f.soil[d] += w * part.soil[s];
                        f.curvature[d] += w * part.curvature[s];
                        for b in 0..BIOMES.len() {
                            f.biome[d * BIOMES.len() + b] += w * part.biome[s * BIOMES.len() + b];
                        }
                    }
                }
            }
        }
        f
    }

    /// One region of one level: made once, the same whoever asks.
    fn region(&self, level: usize, i: i64, j: i64) -> Arc<Field> {
        {
            let mut cache = self.cache.lock().unwrap();
            loop {
                cache.tick += 1;
                let tick = cache.tick;
                if let Some(hit) = cache.regions.get_mut(&(level, i, j)) {
                    hit.1 = tick;
                    return hit.0.clone();
                }
                if cache.making.insert((level, i, j)) {
                    break;
                }
                cache = self.done.wait(cache).unwrap();
            }
        }
        let Level { cell, region } = self.levels[level];
        let stride = (region / 2) as i64;
        let (cx, cy) = (i * stride, j * stride);
        let (ox, oy) = (cx as f64 * cell as f64, cy as f64 * cell as f64);
        // A finer level starts from ground the rivers have already cut: it adds the small channels, and cutting
        // at full strength again would turn every slope into gullies.
        let incision = if level == 0 { self.recipe.river_incision } else { self.recipe.river_incision * 0.4 };
        let recipe = TerraStudioRecipe { cell_size: cell, river_incision: incision, ..self.recipe.clone() };
        // Given ground is left as it stands where it is coarse, and only roughened a little where it is fine.
        let shaping = match (&self.ground, level) {
            (None, _) => 1.0,
            (Some(_), 0) => 0.0,
            (Some(_), _) => 0.3,
        };
        let field = if level == 0 {
            terrain::simulate_shaped(&recipe, region, ox as f32, oy as f32, 0, &|wx, wy| self.uplift(wx, wy, &recipe), shaping)
        } else {
            // The level above, read smoothly, plus what its grid could not hold: the recipe's uplift at this cell
            // size, less the same uplift as the coarser grid sees it.
            let up = self.levels[level - 1].cell;
            let ratio = (up / cell).round() as i64;
            let (ux, uy) = (cx.div_euclid(ratio) - 3, cy.div_euclid(ratio) - 3);
            let un = (region as i64 / ratio + 8) as usize;
            let above = self.window(level - 1, ux, uy, un);
            let mut seen = vec![0.0f32; un * un];
            for y in 0..un {
                for x in 0..un {
                    seen[y * un + x] = self.uplift(((ux + x as i64) as f64 * up as f64) as f32, ((uy + y as i64) as f64 * up as f64) as f32, &recipe);
                }
            }
            let (bx, by) = (ux as f64 * up as f64, uy as f64 * up as f64);
            let base = |wx: f32, wy: f32| {
                let (fx, fy) = (((wx as f64 - bx) / up as f64) as f32, ((wy as f64 - by) / up as f64) as f32);
                smooth_read(&above.height, un, fx, fy) + self.uplift(wx, wy, &recipe) - smooth_read(&seen, un, fx, fy)
            };
            terrain::simulate_shaped(&recipe, region, ox as f32, oy as f32, 0, &base, shaping)
        };
        let field = Arc::new(field);
        let mut cache = self.cache.lock().unwrap();
        cache.tick += 1;
        let tick = cache.tick;
        cache.regions.insert((level, i, j), (field.clone(), tick));
        cache.making.remove(&(level, i, j));
        self.done.notify_all();
        while cache.regions.len() > KEPT {
            let Some(oldest) = cache.regions.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| *k) else { break };
            cache.regions.remove(&oldest);
        }
        field
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{Relief, TerrainRecipe};

    fn small(relief: Relief) -> World {
        let recipe = TerraStudioRecipe::from_recipe(&TerrainRecipe { relief, cell_size: 8.0, ..Default::default() });
        World::with_levels(recipe, vec![Level { cell: 32.0, region: 32 }, Level { cell: 8.0, region: 48 }])
    }

    #[test]
    fn the_weights_of_overlapping_regions_sum_to_one() {
        for k in 0..=100 {
            let u = k as f32 / 200.0;
            assert!((hat(u) + hat(u + 0.5) - 1.0).abs() < 1e-6, "{u}");
        }
        assert!(hat(0.0) == 0.0 && hat(1.0) == 0.0 && hat(0.5) == 1.0);
    }

    /// The same ground asked for as different tiles, in a different order, by a world that has made nothing yet, is
    /// the same ground to the last bit: far from the origin, across region edges, on both sides of zero.
    #[test]
    fn a_cell_is_the_same_whichever_tile_asks_for_it() {
        for (x0, y0) in [(-40i64, -30i64), (5000, -7000)] {
            let whole = small(Relief::Alpine).tile(x0, y0, 80);
            let pieces = small(Relief::Alpine);
            // Far corner first, then the rest, in tiles that do not line up with the regions.
            for (px, py, n) in [(50usize, 45usize, 30usize), (0, 0, 37), (37, 0, 43), (0, 37, 50), (20, 20, 40)] {
                let piece = pieces.tile(x0 + px as i64, y0 + py as i64, n);
                for y in 0..n.min(80 - py) {
                    for x in 0..n.min(80 - px) {
                        let (a, b) = (piece.height[y * n + x], whole.height[(py + y) * 80 + px + x]);
                        assert_eq!(a.to_bits(), b.to_bits(), "cell ({}, {}) from tile ({px}, {py})", px + x, py + y);
                        assert_eq!(piece.flow[y * n + x].to_bits(), whole.flow[(py + y) * 80 + px + x].to_bits());
                    }
                }
            }
        }
    }

    /// No cliff where regions meet: the step from one cell to the next is no bigger at a region's edge than anywhere.
    #[test]
    fn the_ground_has_no_step_where_regions_meet() {
        let world = small(Relief::Alpine);
        let n = 144;
        let f = world.tile(-72, -72, n);
        assert!(f.height.iter().all(|h| h.is_finite()));
        let (mut at_edges, mut elsewhere) = (0.0f32, vec![]);
        for y in 0..n {
            for x in 0..n - 1 {
                let step = (f.height[y * n + x + 1] - f.height[y * n + x]).abs();
                // Region edges of the ground level fall every 24 cells.
                if (x as i64 - 72 + 1).rem_euclid(24) == 0 {
                    at_edges = at_edges.max(step);
                } else {
                    elsewhere.push(step);
                }
            }
        }
        elsewhere.sort_by(|a, b| a.total_cmp(b));
        let common = elsewhere[elsewhere.len() * 999 / 1000];
        assert!(at_edges <= common * 1.5 + 1.0, "the biggest step at a region edge is {at_edges} m; elsewhere 999 in 1000 are under {common} m");
    }

    #[test]
    fn the_raised_land_is_the_far_land_before_water_ran_over_it() {
        let world = World::with_levels(TerraStudioRecipe::from_recipe(&TerrainRecipe { seed: 9, relief: Relief::Alpine, sea_level: 0.0, latitude: 0.4, wind: [0.85, 0.52], humidity: 0.6, cell_size: 8.0 }), vec![Level { cell: 32.0, region: 32 }, Level { cell: 8.0, region: 48 }]);
        let far = world.far(0, 0, 24);
        // Over a stretch of land the two tell the same story: where one is high the other is.
        let (mut raised, mut eroded) = (Vec::new(), Vec::new());
        for y in 0..24 {
            for x in 0..24 {
                raised.push(world.raised(x as f32 * 32.0, y as f32 * 32.0));
                eroded.push(far.height[y * 24 + x]);
            }
        }
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let (mr, me) = (mean(&raised), mean(&eroded));
        let together: f32 = raised.iter().zip(&eroded).map(|(r, e)| (r - mr) * (e - me)).sum();
        let spread = (raised.iter().map(|r| (r - mr).powi(2)).sum::<f32>() * eroded.iter().map(|e| (e - me).powi(2)).sum::<f32>()).sqrt();
        assert!(together / spread > 0.8, "raised and eroded heights go together: {}", together / spread);
        assert!((mr - me).abs() < 0.25 * (mr.abs() + me.abs()) + 30.0, "about the same height: {mr} raised, {me} eroded");
    }

    #[test]
    fn given_ground_is_kept_as_it_stands() {
        // A cone 600 m high and 6 km across, standing on a plain 40 m above the sea.
        let cone = |wx: f32, wy: f32| 40.0 + (600.0 * (1.0 - (wx * wx + wy * wy).sqrt() / 3000.0)).max(0.0);
        let world = World::new(TerraStudioRecipe { cell_size: 2.5, ..TerraStudioRecipe::default() }).with_ground(Arc::new(cone));
        assert!(world.is_given());
        assert_eq!(world.raised(0.0, 0.0), 640.0);
        // From afar: within a few metres of what was given, everywhere.
        let far = world.far(-160, -160, 320);
        let mut worst = 0.0f32;
        for y in 0..320 {
            for x in 0..320 {
                let (wx, wy) = ((x as f32 - 160.0) * world.far_cell(), (y as f32 - 160.0) * world.far_cell());
                worst = worst.max((far.height[y * 320 + x] - cone(wx, wy)).abs());
            }
        }
        assert!(worst < 6.0, "the far land is the given land: {worst} m off at worst");
        // Underfoot, on the cone's side: still the cone, roughened by less than a few metres.
        let (x0, y0) = (400i64, 0i64);
        let near = world.tile(x0, y0, 64);
        let mut worst = 0.0f32;
        for y in 0..64 {
            for x in 0..64 {
                let (wx, wy) = ((x0 + x as i64) as f32 * world.cell(), (y0 + y as i64) as f32 * world.cell());
                worst = worst.max((near.height[y * 64 + x] - cone(wx, wy)).abs());
            }
        }
        assert!(worst < 8.0, "the ground underfoot is the given ground: {worst} m off at worst");
    }
}