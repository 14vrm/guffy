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

#[cfg(test)]
mod tests {
    use super::*;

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
