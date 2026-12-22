//! Adapted from Sazory, sazory28/vodka-nomesh-lowspec f36ee5c (GPL-3.0).
use crate::indirect::{PART, SPLIT};
/// Only one-dimensional lists with a known entry layout. A texture by
/// itself says nothing about how many times the writer can append a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TileList {
    Gather,
    DecalReduce,
    DecalResolve,
}

// Two equal lists, each one word per 16x16 tile. List 1 starts at
// tilesW * tilesH (940c2635dc1312f4). Both index within their list by
// group >> 3, or >> 2 for checkerboarding.
pub(super) fn gather_groups((w, h): (u32, u32), mask: (u32, u32), list_bytes: u64) -> Option<u64> {
    let grid = (w.div_ceil(16), h.div_ceil(16));
    let tiles = u64::from(grid.0) * u64::from(grid.1);
    (tiles != 0 && mask == grid && list_bytes == tiles * 2 * 4).then_some(tiles * 8)
}

// One word and one four-word mask per 8x8 group. The two variants
// walk the same allocation from opposite ends. Allow 16x16 padding.
pub(super) fn decal_groups((w, h): (u32, u32), list_bytes: u64, mask_bytes: u64) -> Option<u64> {
    let dense = u64::from(w.div_ceil(8)) * u64::from(h.div_ceil(8));
    let padded = u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16)) * 4;
    [dense, padded]
        .into_iter()
        .find(|&n| n != 0 && list_bytes == n * 4 && mask_bytes == n * 16)
}

pub(super) fn parts_for_groups(groups: u64) -> u32 {
    let parts = groups.div_ceil(u64::from(PART));
    if parts == 0 {
        SPLIT
    } else {
        parts.min(u64::from(SPLIT)) as u32
    }
}

pub(super) fn tile_list(hash: &str, threads: Option<[u32; 3]>) -> Option<TileList> {
    Some(match (hash, threads) {
        ("2dc364df5d3278b8" | "940c2635dc1312f4", Some([8, 4, 1])) => TileList::Gather,
        ("1f1fbd86759b3da2" | "b96880482a17f632", Some([64, 1, 1])) => TileList::DecalReduce,
        ("c4183d3cbee28e8e" | "e4a9f58e3acfcf7b", Some([64, 1, 1])) => TileList::DecalResolve,
        // The shadow counts depend on content. Neither a reflection
        // texture (possibly half size) nor Transmission establishes the
        // writer's grid. This also leaves redirected water unchanged.
        _ => return None,
    })
}
