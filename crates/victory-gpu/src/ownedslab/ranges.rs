//! Free ranges below the high-water mark and an untouched suffix above it.
use std::collections::BTreeMap;

pub(super) struct Ranges {
    size: u64,
    high: u64,
    free: BTreeMap<u64, u64>,
}

impl Ranges {
    pub(super) fn new(size: u64) -> Self {
        Self {
            size,
            high: 0,
            free: BTreeMap::new(),
        }
    }

    pub(super) fn candidate(&self, bytes: u64, can_zero: bool) -> Option<u64> {
        let fresh = self.size - self.high;
        if fresh >= bytes {
            return Some(self.high);
        }
        if !can_zero {
            return None;
        }
        self.free.iter().find_map(|(&at, &len)| {
            (len >= bytes || (at + len == self.high && len + fresh >= bytes)).then_some(at)
        })
    }

    /// A placement that straddles the high-water mark must clear the buffer
    /// just like a placement wholly within previously used space.
    pub(super) fn take(&mut self, offset: u64, bytes: u64) -> bool {
        let needs_zero = offset < self.high;
        let end = offset + bytes;
        debug_assert!(offset <= self.high && end <= self.size);
        if needs_zero {
            let len = self.free.remove(&offset).unwrap();
            debug_assert!(len >= bytes || offset + len == self.high);
            if len > bytes {
                self.free.insert(end, len - bytes);
            }
        }
        self.high = self.high.max(end);
        needs_zero
    }

    pub(super) fn give(&mut self, mut offset: u64, bytes: u64) {
        let mut len = bytes;
        if let Some((&at, &prev)) = self.free.range(..offset).next_back()
            && at + prev == offset
        {
            self.free.remove(&at);
            offset = at;
            len += prev;
        }
        if let Some(next) = self.free.remove(&(offset + len)) {
            len += next;
        }
        self.free.insert(offset, len);
    }
}

#[cfg(test)]
mod tests {
    use super::Ranges;

    #[test]
    fn bridge_requires_clear_and_preserves_unused_suffix() {
        let mut r = Ranges::new(16);
        assert!(!r.take(0, 12));
        r.give(8, 4);
        assert_eq!(r.candidate(6, false), None);
        assert_eq!(r.candidate(6, true), Some(8));
        assert!(r.take(8, 6));
        assert_eq!(r.candidate(2, false), Some(14));
        assert!(!r.take(14, 2));
        r.give(8, 6);
        r.give(14, 2);
        assert_eq!(r.candidate(8, true), Some(8));
        assert_eq!(r.candidate(8, false), None);
    }

    #[test]
    fn all_small_free_patterns_match_contiguous_space() {
        for mask in 0u32..256 {
            for high in 0..=8u64 {
                for size in 1..=9u64 {
                    let mut r = Ranges::new(8);
                    let mut occupied = [false; 8];
                    for i in 0..high {
                        assert!(!r.take(i, 1));
                        occupied[i as usize] = mask & (1 << i) != 0;
                    }
                    for i in (0..high).rev() {
                        if !occupied[i as usize] {
                            r.give(i, 1);
                        }
                    }
                    let fits = |n: u64| occupied.windows(n as usize).any(|w| !w.contains(&true));
                    assert_eq!(r.candidate(size, false), (high + size <= 8).then_some(high));
                    let at = r.candidate(size, true);
                    assert_eq!(at.is_some(), fits(size));
                    if let Some(at) = at {
                        assert!(!occupied[at as usize..(at + size) as usize].contains(&true));
                        assert_eq!(r.take(at, size), at < high);
                        r.give(at, size);
                        for n in 1..=8 {
                            assert_eq!(r.candidate(n, true).is_some(), fits(n));
                        }
                    }
                }
            }
        }
    }
}
