//! Render a stretch of the endless world from separate tiles, asked for out of order: the picture has no seams.
//! `cargo run --release -p thread-chisel --example terra_world -- <outdir> [relief] [x0] [y0] [tiles]`
use thread_chisel::terrain::{preview, Relief, TerraStudioRecipe, TerrainRecipe};
use thread_chisel::world::World;

fn main() {
    let arg = |n: usize| std::env::args().nth(n);
    let out = arg(1).unwrap_or_else(|| ".".into());
    let relief = Relief::from_str(&arg(2).unwrap_or_else(|| "alpine".into()));
    let x0: i64 = arg(3).and_then(|v| v.parse().ok()).unwrap_or(0);
    let y0: i64 = arg(4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let tiles: usize = arg(5).and_then(|v| v.parse().ok()).unwrap_or(12);
    let tile = 64usize;
    let core = TerrainRecipe { relief, cell_size: 4.0, latitude: 0.55, humidity: 0.7, ..Default::default() };
    let world = World::new(TerraStudioRecipe::from_recipe(&core));
    let side = tiles * tile;
    let mut px = vec![0u8; side * side * 3];
    // Out of order on purpose: every other tile first, then the gaps.
    let mut order: Vec<(usize, usize)> = (0..tiles * tiles).map(|k| (k % tiles, k / tiles)).collect();
    order.sort_by_key(|(tx, ty)| ((tx + ty) % 2, (tx * 7 + ty * 13) % 5));
    let all = std::time::Instant::now();
    let (mut lo, mut hi, mut first) = (f32::MAX, f32::MIN, None);
    for (tx, ty) in order {
        let t = std::time::Instant::now();
        let f = world.tile(x0 + (tx * tile) as i64, y0 + (ty * tile) as i64, tile);
        first.get_or_insert(t.elapsed().as_millis());
        let rgb = preview(&f, &core);
        for y in 0..tile {
            let row = (ty * tile + y) * side + tx * tile;
            px[row * 3..(row + tile) * 3].copy_from_slice(&rgb[y * tile * 3..(y + 1) * tile * 3]);
        }
        lo = f.height.iter().cloned().fold(lo, f32::min);
        hi = f.height.iter().cloned().fold(hi, f32::max);
    }
    let name = format!("{out}/world-{}-{x0}-{y0}.png", arg(2).unwrap_or_else(|| "alpine".into()));
    image::save_buffer(&name, &px, side as u32, side as u32, image::ColorType::Rgb8).expect("write png");
    println!("{name}: {side} cells ({:.1} km) across, {} tiles, first tile {} ms, all {} ms, {:.0} m .. {:.0} m", side as f32 * 4.0 / 1000.0, tiles * tiles, first.unwrap_or(0), all.elapsed().as_millis(), lo, hi);
}
