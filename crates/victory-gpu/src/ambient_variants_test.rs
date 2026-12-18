use super::ambient_dxil;

#[test]
fn wine_probe_pairs_share_the_default_root_signature() {
    fn root(bytes: &[u8]) -> &[u8] {
        assert_eq!(&bytes[..4], b"DXBC");
        let word = |pos| u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        assert_eq!(word(24), bytes.len());
        for i in 0..word(28) {
            let start = word(32 + 4 * i);
            if &bytes[start..start + 4] == b"RTS0" {
                return &bytes[start + 8..start + 8 + word(start + 4)];
            }
        }
        panic!("missing embedded root signature");
    }

    let expected = root(ambient_dxil("KEEP", b"keep").unwrap());
    for (g, r) in [
        ("", ""),
        (
            "\n#define PROBE_Z_CACHE",
            "\n#define PROBE_Z_CACHE\n#define FAST_RESOLVE",
        ),
    ] {
        let mut variants = std::collections::HashSet::new();
        for width in [48, 64, 80] {
            let part = format!("GATHER\n#define PERF_PROBES {width}{g}");
            let bytes = ambient_dxil(&part, b"gather").unwrap();
            assert_eq!(root(bytes), expected);
            assert!(variants.insert(bytes), "grid ignored for {part}");
        }
        for taps in [6, 8, 12] {
            let part = format!("RAISE\n#define AO_TAPS {taps}{r}");
            let bytes = ambient_dxil(&part, b"raise").unwrap();
            assert_eq!(root(bytes), expected);
            assert!(variants.insert(bytes), "tap count ignored for {part}");
        }
    }
    assert!(ambient_dxil("GATHER\n#define PERF_PROBES 32", b"gather").is_none());
    assert!(ambient_dxil("RAISE\n#define AO_TAPS 8\n#define PROBE_Z_CACHE", b"raise").is_none());
}
