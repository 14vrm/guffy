// Host-independent limits for the Windows dispatch records.
mod indirect {
    pub const PART: u32 = 65_535;
    pub const SPLIT: u32 = 6;
}
#[path = "../src/draw/tiles.rs"]
mod tiles;
use tiles::*;

#[test]
fn dispatch_capacity_rounds_up_and_keeps_unknown_work() {
    for (groups, expected) in [
        (0, 6),
        (1, 1),
        (65535, 1),
        (65536, 2),
        (393210, 6),
        (u64::MAX, 6),
    ] {
        assert_eq!(parts_for_groups(groups), expected);
    }
}

#[test]
fn gather_requires_matching_mask_and_both_lists() {
    let size = (1280, 720);
    let grid = (80, 45);
    assert_eq!(gather_groups(size, grid, 28800), Some(28800));
    assert_eq!(gather_groups(size, (80, 44), 28800), None);
    assert_eq!(gather_groups(size, grid, 14400), None);
    assert_eq!(gather_groups((0, 0), (0, 0), 0), None);
    let groups = gather_groups((5120, 2160), (320, 135), 345600).unwrap();
    assert_eq!(parts_for_groups(groups), 6);
}

#[test]
fn decal_accepts_dense_or_padded_pairs_only() {
    let size = (17, 17);
    assert_eq!(decal_groups(size, 36, 144), Some(9));
    assert_eq!(decal_groups(size, 64, 256), Some(16));
    assert_eq!(decal_groups(size, 36, 256), None);
    assert_eq!(decal_groups(size, 0, 0), None);
}

#[test]
fn dispatch_requires_known_layout_and_thread_shape() {
    let gather = "2dc364df5d3278b8";
    assert_eq!(tile_list(gather, Some([8, 4, 1])), Some(TileList::Gather));
    assert_eq!(tile_list(gather, Some([64, 1, 1])), None);
    assert_eq!(tile_list(gather, None), None);
    assert_eq!(tile_list("unknown", Some([8, 4, 1])), None);
}
