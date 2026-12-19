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

#[cfg(test)]
mod tests {
    use super::*;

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
