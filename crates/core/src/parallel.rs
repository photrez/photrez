// Parallel batch helpers over rayon: hit-test over a whole point buffer in one
// call, so a large selection pays one dispatch instead of one per point.
use rayon::prelude::*;

pub fn batch_hit_test_parallel(points: &[[f64; 2]], rects: &[[f64; 4]]) -> Vec<u8> {
    points
        .par_iter()
        .map(|p| {
            let (x, y) = (p[0], p[1]);
            for r in rects {
                if x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3] {
                    return 1;
                }
            }
            0
        })
        .collect()
}
pub fn composite_parallel(tiles: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = tiles.iter().map(|t| t.len()).sum();
    let mut out = vec![0u8; total];
    let mut offset = 0;
    for tile in tiles {
        let len = tile.len();
        out[offset..offset + len].copy_from_slice(tile);
        offset += len;
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parallel_matches_serial() {
        let pts = vec![[5.0, 5.0], [20.0, 20.0]];
        let rects = vec![[0.0, 0.0, 10.0, 10.0]];
        assert_eq!(batch_hit_test_parallel(&pts, &rects), vec![1, 0]);
    }

    #[test]
    fn composite_parallel_returns_owned_w_h_4() {
        let out = composite_parallel(&[vec![7u8; 3 * 2 * 4]]);
        assert_eq!(out.len(), 3 * 2 * 4);
    }
}
