#[path = "../src/mips/completion.rs"]
mod completion;

use completion::{Masks, any, mark, missing};
use std::collections::BTreeSet;

#[test]
fn masks_match_piece_sets_for_partial_arrays_and_volumes() {
    for slices in [1, 2, 4, 6, 17] {
        let mut done = Masks::new();
        let mut reference = BTreeSet::new();
        for pass in 0..4 {
            let pieces: Vec<_> = (0..slices)
                .flat_map(|s| (0..16).map(move |l| (l, s)))
                .filter(|(l, s)| (l + s) % 4 == pass)
                .collect();
            reference.extend(pieces.iter().copied());
            // Partial reads can finish out of order and overlap.
            mark(&mut done, slices, pieces.iter().rev().copied());
            mark(&mut done, slices, pieces);
            for start in 0..=17 {
                for end in 0..=18 {
                    let count = (start..end)
                        .flat_map(|l| (0..slices).map(move |s| (l, s)))
                        .filter(|p| !reference.contains(p))
                        .count();
                    assert_eq!(missing(&done, (start, end), slices), count);
                    assert_eq!(
                        any(&done, (start, end)),
                        reference.iter().any(|(l, _)| (start..end).contains(l))
                    );
                }
            }
        }
        assert_eq!(done.spilled(), slices > 4);
    }
}

#[test]
fn invalid_pieces_cannot_complete_a_read_or_grow_the_array() {
    let mut done = Masks::new();
    mark(&mut done, 4, [(16, 0), (0, 4), (2, u32::MAX)]);
    assert!(done.is_empty());
    mark(&mut done, 4, [(15, 3)]);
    assert_eq!(missing(&done, (15, 16), 4), 3);
    assert_eq!(missing(&done, (15, 16), 1), 1);
    assert_eq!(missing(&done, (15, 17), 4), 7);
    assert!(!any(&done, (0, 15)));
}
