// Adapted from sazory28/vodka-nomesh-lowspec f36ee5c9100918a3d016486db09252be87bb2627.
// victory-formats accepts up to 16 mip levels. A volume has one slice.
pub(super) type Masks = smallvec::SmallVec<[u16; 4]>;

pub(super) fn mark(done: &mut Masks, slices: u32, pieces: impl IntoIterator<Item = (u32, u32)>) {
    for (level, slice) in pieces {
        if slice >= slices || level >= u16::BITS {
            continue;
        }
        let index = slice as usize;
        if index >= done.len() {
            done.resize(index + 1, 0);
        }
        done[index] |= 1u16 << level;
    }
}

fn mask((first, end): (u32, u32)) -> u16 {
    let from = |n| u16::MAX.checked_shl(n).unwrap_or(0);
    from(first) & !from(end)
}

pub(super) fn any(done: &[u16], levels: (u32, u32)) -> bool {
    let requested = mask(levels);
    done.iter().any(|bits| bits & requested != 0)
}

pub(super) fn missing(done: &[u16], levels: (u32, u32), slices: u32) -> usize {
    let requested = mask(levels);
    let complete: usize = done
        .iter()
        .take(slices as usize)
        .map(|bits| (bits & requested).count_ones() as usize)
        .sum();
    // A request extending beyond the layout must not appear complete.
    levels.1.saturating_sub(levels.0) as usize * slices as usize - complete
}
