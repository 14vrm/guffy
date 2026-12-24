// Wine opts in separately. Never enable fused writes or unordered compaction here.
pub(super) fn indexed_unpack_enabled_for(
    value: Option<&str>,
    batch: bool,
    compact: bool,
    wine: bool,
) -> bool {
    if wine {
        return matches!(value, Some("ordered" | "large")) && batch && !compact;
    }
    matches!(value, Some("1" | "2")) && (batch || compact)
}

#[test]
fn wine_requires_explicit_ordered_batches() {
    for value in [
        None,
        Some("0"),
        Some("1"),
        Some("2"),
        Some("ordered"),
        Some("large"),
    ] {
        for batch in [false, true] {
            for compact in [false, true] {
                assert_eq!(
                    indexed_unpack_enabled_for(value, batch, compact, true),
                    matches!(
                        (value, batch, compact),
                        (Some("ordered" | "large"), true, false)
                    )
                );
                assert_eq!(
                    indexed_unpack_enabled_for(value, batch, compact, false),
                    matches!(value, Some("1" | "2")) && (batch || compact)
                );
            }
        }
    }
}

// Ordered indirect draws use the same argument preparation as compaction.
pub(super) fn pipelines<T>(
    compact: bool,
    ordered: bool,
    prepare: impl FnOnce() -> Option<T>,
    legacy: impl FnOnce() -> Option<T>,
    index: impl FnOnce() -> Option<T>,
) -> (Option<T>, Option<T>, Option<T>) {
    if !(compact || ordered) {
        return (None, None, None);
    }
    let Some(prep) = prepare() else {
        return (None, None, None);
    };
    (
        Some(prep),
        compact.then(legacy).flatten(),
        ordered.then(index).flatten(),
    )
}

#[test]
fn indirect_indexing_requires_preparation_even_without_compaction() {
    let unused = || panic!("unexpected pipeline creation");
    assert_eq!(
        pipelines(false, true, || Some(1), unused, || Some(3)),
        (Some(1), None, Some(3))
    );
    assert_eq!(
        pipelines(false, false, unused, unused, unused),
        (None, None, None)
    );
    assert_eq!(
        pipelines(true, true, || None, unused, unused),
        (None, None, None)
    );
    assert_eq!(
        pipelines(true, true, || Some(1), || None, || Some(3)),
        (Some(1), None, Some(3))
    );
    assert_eq!(
        pipelines(true, true, || Some(1), || Some(2), || None),
        (Some(1), Some(2), None)
    );
}

// Indirect draw capacity is only an upper bound. Never use it as an estimate
// of actual work when deciding whether to pay for a second compute pass.
pub(super) fn large_direct(groups: u32, primitives: u32) -> bool {
    groups.saturating_mul(primitives) >= 1024
}

#[test]
fn direct_work_threshold() {
    assert!(!large_direct(0, u32::MAX));
    assert!(!large_direct(31, 32));
    assert!(large_direct(32, 32));
    assert!(large_direct(257, 4));
}
