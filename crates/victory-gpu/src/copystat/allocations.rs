use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

// Keep each worker's small allocations on the same counter line when
// mimalloc serves them from the same page. Use the address, not TLS, so
// frees on other threads find the original shard without allocator recursion.
const SHARDS: usize = 128;

#[repr(align(64))]
struct Line([AtomicU64; 8]);

pub(super) struct Counters([Line; SHARDS]);

impl Counters {
    pub(super) const fn new() -> Self {
        Self([const { Line([const { AtomicU64::new(0) }; 8]) }; SHARDS])
    }

    pub(super) fn snapshot(&self) -> [u64; 8] {
        std::array::from_fn(|i| self.0.iter().map(|line| line.0[i].load(Relaxed)).sum())
    }

    /// The class of the counters a block of `size` bytes counts in.
    fn block_class(size: usize) -> usize {
        match size {
            0..0x1000 => 0,
            0x1000..0x1_0000 => 1,
            0x1_0000..0x10_0000 => 2,
            _ => 3,
        }
    }

    #[inline]
    pub(super) fn change(&self, at: *mut u8, size: usize, made: bool) {
        let page = (at as usize >> 16) as u64;
        let index = page.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - SHARDS.ilog2());
        let counters = &self.0[index as usize].0;
        let class = Self::block_class(size);
        if made {
            counters[class].fetch_add(size as u64, Relaxed);
            counters[4 + class].fetch_add(1, Relaxed);
        } else {
            counters[class].fetch_sub(size as u64, Relaxed);
            counters[4 + class].fetch_sub(1, Relaxed);
        }
    }
}

#[test]
fn cross_thread_frees_and_moved_reallocations_balance() {
    let c = Counters::new();
    let first = 0x1_0000 as *mut u8;
    let moved = 0x201_0000 as *mut u8;
    c.change(first, 8, true);
    c.change(first, 8, false);
    c.change(moved, 65536, true);
    assert_eq!(c.snapshot(), [0, 0, 65536, 0, 0, 0, 1, 0]);
    std::thread::scope(|scope| {
        scope.spawn(|| c.change(0x201_0000 as *mut u8, 65536, false));
    });
    assert_eq!(c.snapshot(), [0; 8]);
}
