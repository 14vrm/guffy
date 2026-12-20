#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Recording {
    pub(super) delta: bool,
    pub(super) scoped: bool,
}

impl Recording {
    pub(super) fn resolve(value: Option<f64>, defaults: Self) -> Self {
        match value {
            Some(0.0) => Self {
                delta: false,
                scoped: false,
            },
            Some(1.0) => Self {
                delta: true,
                scoped: false,
            },
            Some(2.0) => Self {
                delta: true,
                scoped: true,
            },
            _ => defaults,
        }
    }
}

pub(super) struct PrepBindings<const N: usize> {
    previous: Option<([u32; N], u64)>,
}

impl<const N: usize> PrepBindings<N> {
    pub(super) fn new() -> Self {
        Self { previous: None }
    }

    pub(super) fn update(&mut self, constants: [u32; N], source: u64) -> (bool, bool) {
        let changed = self
            .previous
            .as_ref()
            .map_or((true, true), |(old, va)| (*old != constants, *va != source));
        self.previous = Some((constants, source));
        changed
    }

    pub(super) fn reset(&mut self) {
        self.previous = None;
    }
}

pub(super) fn unchanged_extra<T: Eq>(
    same_pipeline: bool,
    previous: Option<(u32, T)>,
    current: (u32, T),
) -> bool {
    same_pipeline && previous.as_ref() == Some(&current)
}

/// One contiguous update, even when the changed words are disjoint.
/// A different root parameter or layout always starts with a full write.
pub(super) fn constant_update<'a>(
    previous: Option<(u32, &[u32])>,
    param: u32,
    words: &'a [u32],
) -> Option<(u32, &'a [u32])> {
    if words.is_empty() {
        return None;
    }
    let Some((_, old)) = previous.filter(|(p, v)| *p == param && v.len() == words.len()) else {
        return Some((0, words));
    };
    let first = words.iter().zip(old).position(|(a, b)| a != b)?;
    let mut end = words.len();
    while end > first + 1 && words[end - 1] == old[end - 1] {
        end -= 1;
    }
    Some((first as u32, &words[first..end]))
}

/// Argument resources are held by the command list. Only an internal ring
/// split can carry this history forward, never a normal flush or a reset.
#[derive(Default)]
pub(crate) struct ArgsHistory {
    ids: [usize; 8],
    len: usize,
}

impl ArgsHistory {
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    /// Return the resources to order, or None for a global barrier. Unknown
    /// buffers and overflow must never turn a required barrier into a skip.
    pub(super) fn plan<T: Copy>(
        &mut self,
        args: impl Iterator<Item = Option<T>>,
        id: impl Fn(T) -> usize,
        writable: impl Fn(T) -> bool,
    ) -> Option<[Option<T>; 8]> {
        let mut pending = [None; 8];
        let mut count = 0;
        for arg in args {
            let Some(resource) = arg else {
                self.clear();
                return None;
            };
            let key = id(resource);
            if self.ids[..self.len].contains(&key) {
                continue;
            }
            if self.len == self.ids.len() {
                self.clear();
                return None;
            }
            self.ids[self.len] = key;
            self.len += 1;
            if writable(resource) {
                pending[count] = Some(resource);
                count += 1;
            }
        }
        Some(pending)
    }
}

/// An explicit preference changes only the first allocation attempt.
/// Budget checks and smaller fallback rings still apply.
pub(super) fn ring_preference(value: Option<&str>, automatic: usize) -> usize {
    match value {
        Some("64") => 64,
        Some("32") => 32,
        _ => automatic,
    }
}

#[test]
fn ring_preference_requires_a_supported_size() {
    for automatic in [32, 64] {
        for input in [None, Some(""), Some("0"), Some("33"), Some("128")] {
            assert_eq!(ring_preference(input, automatic), automatic);
        }
        assert_eq!(ring_preference(Some("32"), automatic), 32);
        assert_eq!(ring_preference(Some("64"), automatic), 64);
    }
}

/// Prefer a free slot in the active ring. Smaller pools leave high bits
/// clear, so a zero bit alone does not prove the slot exists.
pub(crate) fn vacant_slot(occupied: u64, slots: usize) -> Option<usize> {
    let slot = occupied.trailing_ones() as usize;
    (slot < slots).then_some(slot)
}

#[test]
fn vacancy_stays_inside_allocated_ring() {
    for slots in [8, 16, 32, 64] {
        let full = u64::MAX >> (64 - slots);
        assert_eq!(vacant_slot(full, slots), None);
        for index in 0..slots {
            let occupied = full ^ (1u64 << index);
            assert_eq!(vacant_slot(occupied, slots), Some(index));
        }
        let mut occupied = 0;
        while let Some(i) = vacant_slot(occupied, slots) {
            assert_eq!(occupied & (1 << i), 0);
            occupied |= 1 << i;
        }
        assert_eq!(occupied, full);
    }
}

/// Bounded, single-record PREP_FAST coverage. Other paths keep the base
/// capacity because their per-slot group maps cannot grow with the output.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Coverage {
    pub(crate) limit: usize,
    pub(crate) wide_bytes: Option<u64>,
    half: bool,
}

impl Coverage {
    pub(crate) fn new(split: Option<&str>, wide: Option<&str>, half: bool, custom: bool) -> Self {
        let limit = match split {
            Some("1") => usize::MAX, // original diagnostic, through group 65534
            Some("2") => 2,
            Some("4") => 4,
            None if half || matches!(wide, Some("1" | "2")) => 4,
            _ => 1,
        };
        let wide_bytes = match wide {
            Some("2") if limit == 4 && !custom && !half => Some(32 << 20),
            Some("1") if limit == 4 && !custom && !half => Some(16 << 20),
            _ => None,
        };
        Self {
            limit,
            wide_bytes,
            half,
        }
    }

    pub(crate) fn ranges(
        self,
        split: bool,
        bytes: u64,
        stride: u32,
        cap: u32,
    ) -> impl Iterator<Item = (u32, u32)> {
        let count = if split { self.limit } else { 1 };
        debug_assert!(count <= 4 && cap <= 4096);
        let factor = if count == 4
            && self.wide_bytes == Some(bytes)
            && u64::from(stride) * u64::from(cap) <= 8 << 20
        {
            (bytes >> 23) as u32
        } else {
            1
        };
        let parts = if self.half && count == 4 && cap > 1 {
            2
        } else {
            1
        };
        let width = cap * factor;
        (0..count as u32 / factor * parts).map(move |i| {
            let start = i * width / parts;
            (start, (i + 1) * width / parts - start)
        })
    }
}

#[test]
fn bounded_coverage_keeps_group_order_and_respects_slot_size() {
    for (wide, half, expected) in [
        (None, false, 4),
        (Some("1"), false, 2),
        (Some("2"), false, 1),
        (Some("2"), true, 8),
    ] {
        let plan = Coverage::new(Some("4"), wide, half, false);
        for cap in [1, 3, 127, 2047, 4096] {
            let bytes = plan.wide_bytes.unwrap_or(8 << 20);
            let mut end = 0;
            let mut n = 0;
            for (base, len) in plan.ranges(true, bytes, 2048, cap) {
                assert_eq!(base, end);
                assert!(len > 0 && u64::from(len) * 2048 <= bytes);
                end += len;
                n += 1;
            }
            assert_eq!(end, cap * 4);
            assert_eq!(n, if half && cap == 1 { 4 } else { expected });
            assert_eq!(
                plan.ranges(false, bytes, 2048, cap).collect::<Vec<_>>(),
                [(0, cap)]
            );
        }
    }
}

#[test]
fn coverage_honors_overrides_and_allocation_fallback() {
    for (value, n) in [
        (None, 1),
        (Some("0"), 1),
        (Some("bad"), 1),
        (Some("2"), 2),
        (Some("1"), usize::MAX),
    ] {
        assert_eq!(Coverage::new(value, None, false, false).limit, n);
    }
    assert_eq!(Coverage::new(None, Some("2"), false, true).wide_bytes, None);
    assert_eq!(
        Coverage::new(Some("0"), Some("2"), false, false).wide_bytes,
        None
    );
    let plan = Coverage::new(None, Some("2"), false, false);
    assert_eq!(plan.ranges(true, 8 << 20, 2048, 4096).count(), 4);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_overrides_both_flags_and_default_restores_the_environment() {
        let defaults = Recording {
            delta: false,
            scoped: true,
        };
        for (value, delta, scoped) in [
            (None, false, true),
            (Some(0.0), false, false),
            (Some(1.0), true, false),
            (Some(2.0), true, true),
            (Some(9.0), false, true),
        ] {
            assert_eq!(
                Recording::resolve(value, defaults),
                Recording { delta, scoped }
            );
        }
    }

    #[test]
    fn only_ring_splits_reuse_argument_barriers() {
        let mut history = ArgsHistory::default();
        let probes = std::cell::Cell::new(0);
        let mut batch = |ids: &[usize], split: bool| {
            if !split {
                history.clear();
            }
            history
                .plan(
                    ids.iter().copied().map(Some),
                    |id| id,
                    |id| {
                        probes.set(probes.get() + 1);
                        id != 4
                    },
                )
                .unwrap()
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        };
        assert_eq!(batch(&[1, 4, 1, 2], false), [1, 2]);
        assert_eq!(batch(&[2, 3, 4, 1], true), [3]);
        assert!(batch(&[1, 2], true).is_empty());
        assert_eq!(probes.get(), 4);
        assert_eq!(batch(&[2, 1], false), [2, 1]);
    }

    #[test]
    fn unknown_or_overflow_requires_global_order_and_forgets_history() {
        let mut history = ArgsHistory::default();
        for invalid in [vec![Some(1), None], (1..=9).map(Some).collect()] {
            assert!(history.plan(invalid.into_iter(), |n| n, |_| true).is_none());
            let plan = history
                .plan([Some(1)].into_iter(), |n| n, |_| true)
                .unwrap();
            assert_eq!(plan[0], Some(1));
        }
    }

    #[test]
    fn constants_replay_every_change_mask_with_one_write() {
        let old = [7u32; 16];
        for mask in 0u32..=0xffff {
            let words: [u32; 16] = std::array::from_fn(|i| old[i] + ((mask >> i) & 1));
            let mut replay = old;
            if let Some((offset, changed)) = constant_update(Some((3, &old)), 3, &words) {
                assert_eq!(offset, mask.trailing_zeros());
                let end = offset as usize + changed.len();
                assert_eq!(end, (32 - mask.leading_zeros()) as usize);
                replay[offset as usize..end].copy_from_slice(changed);
            }
            assert_eq!(replay, words);
        }
    }

    #[test]
    fn new_parameter_or_size_forces_complete_update() {
        let words = [1, 2, 3];
        for previous in [None, Some((1, &words[..])), Some((2, &words[..2]))] {
            assert_eq!(constant_update(previous, 2, &words), Some((0, &words[..])));
        }
        assert_eq!(constant_update(None, 0, &[]), None);
    }

    #[test]
    fn prep_root_replay_across_pipeline_switches() {
        let mut cache = PrepBindings::<4>::new();
        let mut actual = None;
        let mut constants_writes = 0;
        let mut source_writes = 0;
        for i in 0..128 {
            let root_changed = i % 32 == 0;
            if root_changed {
                cache.reset();
                actual = None;
            }
            let constants = [4096, 64, (i / 8) * 12, 0];
            let source = 0x10000 + u64::from(i / 16) * 0x1000;
            let (write_constants, write_source) = cache.update(constants, source);
            let (mut current, mut current_va) = actual.unwrap_or(([0; 4], 0));
            if write_constants {
                current = constants;
                constants_writes += 1;
            }
            if write_source {
                current_va = source;
                source_writes += 1;
            }
            actual = Some((current, current_va));
            assert_eq!(actual, Some((constants, source)));
        }
        assert_eq!(constants_writes, 16);
        assert_eq!(source_writes, 8);
    }

    #[test]
    fn preparation_rebinds_only_changed_fields() {
        let mut cache = PrepBindings::<4>::new();
        assert_eq!(cache.update([0; 4], 0), (true, true));
        assert_eq!(cache.update([0; 4], 0), (false, false));
        assert_eq!(cache.update([0, 0, 1, 0], 0), (true, false));
        assert_eq!(cache.update([0, 0, 1, 0], 1), (false, true));
        cache.reset();
        assert_eq!(cache.update([0, 0, 1, 0], 1), (true, true));
    }

    #[test]
    fn compaction_root_switch_forces_rebind() {
        let mut cache = PrepBindings::<7>::new();
        let constants = [64, 256, 8192, 32, 16, 0, 512];
        assert_eq!(cache.update(constants, 0x1000), (true, true));
        assert_eq!(cache.update(constants, 0x2000), (false, true));
        cache.reset();
        assert_eq!(cache.update(constants, 0x2000), (true, true));
    }

    #[test]
    fn compute_extras_compare_parameter_and_value() {
        assert!(unchanged_extra(true, Some((3, 0u32)), (3, 0)));
        assert!(!unchanged_extra(false, Some((3, 0u32)), (3, 0)));
        assert!(!unchanged_extra(true, Some((3, 0u32)), (4, 0)));
        assert!(!unchanged_extra(true, Some((3, 0u32)), (3, 1)));
        assert!(!unchanged_extra(true, None, (3, 0u32)));
        assert!(unchanged_extra(true, Some((4, 0x1000u64)), (4, 0x1000)));
        assert!(!unchanged_extra(true, Some((4, 0x1000u64)), (4, 0x2000)));
    }
}
