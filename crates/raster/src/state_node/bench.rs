//! Permanent benchmark, marked `#[ignore]`. Run on demand:
//!   `cargo test -p photrez-raster bench_sparse_tile_grid --release -- --ignored --nocapture`
//! Reports sparse ingest, blank allocation, region reads, and COW cost.

use super::*;
use crate::layer::PixelLayer;
use std::time::Instant;

fn row_major(w: u32, h: u32, v: u8) -> Vec<u8> {
    vec![v; (w * h * 4) as usize]
}

#[test]
#[ignore]
fn bench_sparse_tile_grid() {
    let w = 2048u32;
    let h = 2048u32;
    let bytes = row_major(w, h, 1);

    let t0 = Instant::now();
    let grid = TileGrid::from_row_major(w, h, &bytes);
    let ingest_ms = t0.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "[bench_sparse_tile_grid] ingest 2048x2048: {ingest_ms:.3} ms ({} tiles, {} bytes)",
        grid.tile_count(),
        grid.allocated_bytes()
    );

    let blank = TileGrid::new(w, h);
    eprintln!(
        "[bench_sparse_tile_grid] blank 2048x2048: {} tiles, {} bytes",
        blank.tile_count(),
        blank.allocated_bytes()
    );

    let t1 = Instant::now();
    let mut total = 0usize;
    for _ in 0..16 {
        total += grid.read_region(0, 0, w, h).len();
    }
    eprintln!(
        "[bench_sparse_tile_grid] materialize x16: {:.3} ms, {total} bytes",
        t1.elapsed().as_secs_f64() * 1e3
    );

    let t2 = Instant::now();
    let region = RegionChange::new(0, 0, 512, 512, vec![7u8; 512 * 512 * 4]);
    let mut owner = PixelLayer::new(w, h, bytes);
    let (before, after) = owner.cow_batch(&[region], 0);
    eprintln!(
        "[bench_sparse_tile_grid] cow_batch 512x512 region: {:.3} ms",
        t2.elapsed().as_secs_f64() * 1e3
    );
    assert_eq!(before.grid.tile_count(), after.grid.tile_count());
}
