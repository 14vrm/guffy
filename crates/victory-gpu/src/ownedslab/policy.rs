fn shadow_slabs_default(dedicated_bytes: u64) -> bool {
    dedicated_bytes >= (8u64 << 30)
}

pub(super) fn shadow_slabs_policy(
    dedicated_bytes: u64,
    override_value: Option<&std::ffi::OsStr>,
) -> bool {
    match override_value {
        Some(value) => value
            .to_str()
            .map(str::trim)
            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off")),
        None => shadow_slabs_default(dedicated_bytes),
    }
}

#[test]
fn shadow_slab_defaults_follow_adapter_capacity() {
    assert!(!shadow_slabs_default(0));
    assert!(!shadow_slabs_default(4u64 << 30));
    assert!(!shadow_slabs_default(6u64 << 30));
    // Proton reports 7936 MiB on the RX 5700. Pooling remains opt-in there.
    assert!(!shadow_slabs_default(7936u64 << 20));
    assert!(!shadow_slabs_default((8u64 << 30) - 1));
    assert!(shadow_slabs_default(8u64 << 30));
    assert!(shadow_slabs_default(16u64 << 30));
}

#[test]
fn all_shadow_slab_routes_use_the_same_override_policy() {
    use std::ffi::OsStr;
    for mib in [0, 4096, 6144, 7936, 8170, 8192, 16384] {
        assert_eq!(shadow_slabs_policy(mib << 20, None), mib >= 8192);
        assert!(!shadow_slabs_policy(mib << 20, Some(OsStr::new(" off "))));
        assert!(!shadow_slabs_policy(mib << 20, Some(OsStr::new("0"))));
        assert!(shadow_slabs_policy(mib << 20, Some(OsStr::new("1"))));
    }
}
