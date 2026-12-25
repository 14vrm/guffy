// Preserve line numbers, quoted strings and code following nested comments.
fn without_comments(source: &str) -> String {
    let mut bytes = source.as_bytes().to_vec();
    let (mut i, mut depth, mut string) = (0, 0, false);
    while i < bytes.len() {
        if string {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                string = false;
            }
        } else if bytes[i..].starts_with(b"/*") {
            depth += 1;
            bytes[i..i + 2].fill(b' ');
            i += 2;
            continue;
        } else if depth > 0 {
            if bytes[i..].starts_with(b"*/") {
                depth -= 1;
                bytes[i..i + 2].fill(b' ');
                i += 2;
                continue;
            }
            if bytes[i] != b'\n' {
                bytes[i] = b' ';
            }
        } else if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                bytes[i] = b' ';
                i += 1;
            }
            continue;
        } else if bytes[i] == b'"' && !bytes[i..].starts_with(b"\"'") {
            string = true;
        }
        i += 1;
    }
    String::from_utf8(bytes).unwrap()
}

// Skip indented test bodies, resuming at the next item even when a test
// appears in the middle of a production module.
fn production_lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut test_attr = false;
    let mut test_indent = None;
    source.lines().enumerate().filter_map(move |(i, line)| {
        let code = line.trim_end();
        let trimmed = code.trim_start();
        let indent = code.len() - trimmed.len();
        if trimmed.is_empty() || test_indent.is_some_and(|start| indent > start) {
            return None;
        }
        test_indent = None;
        if trimmed.starts_with("#[") {
            test_attr |= matches!(trimmed, "#[test]" | "#[cfg(test)]");
        } else if std::mem::take(&mut test_attr) {
            if trimmed.ends_with('{') {
                test_indent = Some(indent);
            }
            return None;
        }
        Some((i + 1, trimmed))
    })
}

fn policy_violation<'a>(
    file: &str,
    source: &'a str,
    exceptions: &mut Vec<(&str, &str)>,
) -> Option<(usize, &'a str)> {
    let mut previous = "";
    let mut quoted = false;
    for (number, line) in production_lines(source) {
        if let Some(index) = exceptions.iter().position(|&pair| pair == (file, line)) {
            exceptions.swap_remove(index);
            previous = "";
            continue;
        }
        // Match identifiers across whitespace and line breaks, including
        // unqualified imports of the translator's host selectors.
        for word in line
            .split_inclusive('"')
            .filter(|s| {
                let include = !quoted || s.contains("wine_get_version");
                if s.ends_with('"') {
                    quoted = !quoted;
                }
                include
            })
            .flat_map(|s| s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
            .filter(|s| !s.is_empty())
        {
            let value = word.split(['u', 'i']).next().unwrap().replace('_', "");
            let number_id = if let Some(hex) = value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))
            {
                u32::from_str_radix(hex, 16)
            } else {
                value.parse::<u32>()
            };
            let forbidden = matches!(
                word,
                "host_amd"
                    | "host_is_amd"
                    | "host_nvidia"
                    | "host_rdna2"
                    | "host_is_rdna2"
                    | "rdna2_device"
                    | "rx_9000_device"
                    | "host_rx_9000"
                    | "set_translator_facts"
                    | "set_view_heap_limit"
                    | "set_view_title_limit"
                    | "on_wine"
                    | "wine_get_version"
                    | "GpuFamily"
                    | "amd_switch"
                    | "HOST_IS_AMD"
                    | "HOST_NVIDIA"
                    | "HOST_RDNA2"
                    | "RX_9000"
                    | "kills_go_on_default_for"
                    | "driver_labels"
                    | "TranslatorPolicy"
                    | "publish_translator_facts"
                    | "Rdna2"
                    | "Rdna3"
                    | "Rdna4"
                    | "NvidiaBlackwell"
                    | "Amd"
                    | "Nvidia"
                    | "Intel"
                    | "AMD"
                    | "NVIDIA"
                    | "INTEL"
            ) || word.starts_with("set_host_")
                || matches!(
                    (previous, word),
                    ("HostPolicy", "detect" | "defaults") | ("policy", "family" | "translator")
                )
                || matches!(
                    number_id,
                    Ok(0x1002 | 0x10de | 0x8086 | 0x73f0 | 0x7550 | 0x7590)
                );
            if forbidden {
                return Some((number, word));
            }
            previous = word;
        }
    }
    None
}

#[test]
fn policy_lint_rejects_direct_vendor_checks() {
    for source in [
        "4318u32",
        "4_098",
        "32_902",
        "use crate::vendor::{self, AMD as X};",
        "use crate::vendor::Vendor::{Other, Nvidia as Card};",
        "use crate::vendor::GpuFamily as Family;",
        "set_translator_facts(facts)",
        "host::on_wine()",
        "policy().translator.join_edges",
        "0x10de",
        "0X10DE",
        "0x10_Deu32",
        "0x1002",
        "0X1002",
        "0x8086",
        "0X8086",
        "emit::rdna2_device(id)",
        "crate::vendor::AMD",
        "crate::vendor::NVIDIA",
        "crate::vendor::INTEL",
        "Vendor::Amd",
        "Vendor::Nvidia",
        "Vendor::Intel",
        "crate::vendor::Vendor::\n    Amd",
    ] {
        assert!(
            policy_violation("other.rs", source, &mut vec![]).is_some(),
            "{source}"
        );
    }
    let source = "#[test]\nfn check() {\n    let _ = Vendor::Intel;\n}\n0x10020\nVendor::Amd";
    assert_eq!(
        policy_violation("other.rs", source, &mut vec![]),
        Some((6, "Amd"))
    );
    let mut exceptions = vec![("dxgi.rs", "vendor: crate::vendor::AMD,")];
    let duplicate = "vendor: crate::vendor::AMD,\nvendor: crate::vendor::AMD,";
    assert_eq!(
        policy_violation("dxgi.rs", duplicate, &mut exceptions),
        Some((2, "AMD"))
    );
}

#[test]
fn only_vendor_module_selects_host_policy() {
    use std::{fs, path::Path};
    // Each exact exception can occur only once.
    let mut exceptions = vec![
        // FSR library variants and hardware-report labels describe available
        // software and hardware. Neither selects the renderer's policy.
        ("dlss.rs", "crate::ffx::Library::Amd"),
        ("dlssfg.rs", "crate::ffx::Library::Amd"),
        ("ffx.rs", "Amd,"),
        ("ffx.rs", "Library::Amd => \"FSR\","),
        ("ffx.rs", "Library::Amd => {"),
        ("fsr.rs", "prepare_for(ffx::Library::Amd)"),
        ("fsr.rs", "ready_for(ffx::Library::Amd)"),
        ("fsr.rs", "version_for(ffx::Library::Amd)"),
        (
            "fsrfg.rs",
            "let host = crate::host::host().filter(|_| library == ffx::Library::Amd && wanted.any());",
        ),
        ("hwinfo.rs", "Nvidia,"),
        ("hwinfo.rs", "Amd,"),
        ("hwinfo.rs", "Intel,"),
        ("hwinfo.rs", "0x10DE => Self::Nvidia,"),
        ("hwinfo.rs", "0x1002 | 0x1022 => Self::Amd,"),
        ("hwinfo.rs", "0x8086 => Self::Intel,"),
        ("hwinfo.rs", "pub const fn on_wine(self) -> bool {"),
        // Shader-side declarations, exports and consumers of published facts.
        (
            "shader/emit/lower.rs",
            "if (!host_is_amd() || buffer && !self.x.res.waterfall.loads.contains(&site))",
        ),
        ("shader/emit/lower.rs", "&& !host_is_amd()"),
        (
            "shader/emit/lower.rs",
            "resolve_host_float_bits(bits, host_nvidia())",
        ),
        ("shader/emit/lower.rs", "pub fn set_host_amd(amd: bool) {"),
        (
            "shader/emit/lower.rs",
            "HOST_IS_AMD.store(amd, std::sync::atomic::Ordering::Relaxed);",
        ),
        ("shader/emit/lower.rs", "_ => host_is_amd(),"),
        (
            "shader/emit/lower.rs",
            "pub fn set_host_nvidia(nvidia: bool) {",
        ),
        (
            "shader/emit/lower.rs",
            "HOST_NVIDIA.store(nvidia, std::sync::atomic::Ordering::Relaxed);",
        ),
        ("shader/emit/lower.rs", "host_is_amd(),"),
        ("shader/emit/lower.rs", "super::on_wine(),"),
        (
            "shader/emit/lower.rs",
            "pub(super) fn heap_first_lane_for(is_amd: bool, on_wine: bool, override_val: Option<&str>) -> bool {",
        ),
        ("shader/emit/lower.rs", "_ => is_amd && !on_wine,"),
        ("shader/emit/lower.rs", "set_host_wave_range(0, lanes);"),
        (
            "shader/emit/lower.rs",
            "pub fn set_host_wave_range(min: u32, max: u32) {",
        ),
        (
            "shader/emit/lower.rs",
            "if host_is_amd() && max_with_positive_zero(&self.s.m, max, a, b) {",
        ),
        (
            "shader/emit/mesh_emu.rs",
            "_ => super::lower::host_is_amd() && !super::on_wine(),",
        ),
        (
            "shader/emit/mesh_emu.rs",
            "let trim = super::lower::host_is_amd()",
        ),
        (
            "shader/emit/mod.rs",
            "fn takes(&self, host_amd: bool, hash: u64) -> bool {",
        ),
        (
            "shader/emit/mod.rs",
            "NoLiveQuads::ByHost => host_amd && AMD_NO_LIVE_QUADS.binary_search(&hash).is_ok(),",
        ),
        (
            "shader/emit/mod.rs",
            "fn key(&self, host_amd: bool) -> Option<String> {",
        ),
        (
            "shader/emit/mod.rs",
            "NoLiveQuads::ByHost => host_amd.then(|| {",
        ),
        ("shader/emit/mod.rs", "lower::host_is_amd() && !on_wine()"),
        ("shader/emit/mod.rs", "lower::host_is_amd(),"),
        (
            "shader/emit/mod.rs",
            "bvh_fences_enabled, coherent_views_enabled, heap_first_lane_enabled, host_is_amd, set_host_amd,",
        ),
        (
            "shader/emit/mod.rs",
            "host_float_bits, host_max_wave, host_nvidia, host_uses_wave32, host_wave64_only,",
        ),
        (
            "shader/emit/mod.rs",
            "promote_bindings_enabled, ps_keep_waterfall_enabled, root_budget_guard, set_host_max_wave,",
        ),
        ("shader/emit/mod.rs", "lower::host_is_amd(),"),
        (
            "shader/emit/mod.rs",
            "set_host_nvidia, set_host_wave_range, set_ps_keep_waterfall_default,",
        ),
        ("shader/emit/mod.rs", "(!lower::host_is_amd())"),
        (
            "shader/emit/mod.rs",
            "set_view_heap_limit, set_view_title_limit, view_heap_limit, view_title_limit,",
        ),
        ("shader/emit/mod.rs", "fn on_wine() -> bool {"),
        (
            "shader/emit/mod.rs",
            "&& GetProcAddress(ntdll, c\"wine_get_version\".as_ptr().cast()).is_some()",
        ),
        ("shader/emit/mod.rs", "_ => !on_wine(),"),
        ("shader/emit/mod.rs", "}) && host_is_amd()"),
        (
            "shader/emit/sites.rs",
            "pub fn set_host_no_rt(no_rt: bool) {",
        ),
        // Exact existing selector reads and publication sites.
        ("host.rs", "crate::vendor::driver_labels(vendor, version)"),
        ("aftermath.rs", "if crate::host::on_wine() {"),
        (
            "allocators.rs",
            "let after = retirement_limit(asked.as_deref(), crate::host::on_wine());",
        ),
        (
            "descriptor/host.rs",
            "victory_shader::emit::set_view_heap_limit(views - 1);",
        ),
        (
            "descriptor/host.rs",
            "victory_shader::emit::set_view_title_limit(end);",
        ),
        (
            "descriptor.rs",
            "victory_shader::emit::set_view_heap_limit(null_slot);",
        ),
        (
            "descriptor.rs",
            "victory_shader::emit::set_view_title_limit(host::title_end(null_slot.saturating_add(1)));",
        ),
        (
            "dlss/nr/runtime.rs",
            "let card = card(Vendor::from(desc.VendorId), crate::host::on_wine(), &model)",
        ),
        ("drivercache.rs", "if crate::host::on_wine() {"),
        (
            "host.rs",
            "fn driver_labels(vendor: u32, version: Option<u64>) -> (String, Option<String>) {",
        ),
        ("host.rs", "let (umd, driver_source) = if on_wine() {"),
        (
            "host.rs",
            "let (driver_umd, release) = driver_labels(desc.VendorId, umd);",
        ),
        (
            "host.rs",
            "rdna2 = policy.family == crate::vendor::GpuFamily::Rdna2,",
        ),
        ("host.rs", "&& !on_wine()"),
        ("host.rs", "pub(crate) fn on_wine() -> bool {"),
        (
            "host.rs",
            "!ntdll.is_null() && GetProcAddress(ntdll, c\"wine_get_version\".as_ptr().cast()).is_some()",
        ),
        ("host.rs", "let wine = on_wine();"),
        ("host.rs", "let wine = on_wine();"),
        ("nvprofile.rs", "if crate::host::on_wine() {"),
        ("pipeline/blobs.rs", "if !crate::host::on_wine() {"),
        (
            "pipeline/blobs.rs",
            "if DIR.get().is_none() || !crate::host::on_wine() {",
        ),
        (
            "pipeline/make.rs",
            "fn parse_preload_no_depth_mode(val: Option<&str>, on_wine: bool) -> PreloadNoDepthMode {",
        ),
        ("pipeline/make.rs", "let default = if on_wine {"),
        (
            "pipeline/make.rs",
            "let mode = parse_preload_no_depth_mode(env.as_deref(), crate::host::on_wine());",
        ),
        (
            "pipeline/samplers.rs",
            "if crate::host::on_wine() || !nvidia(device) {",
        ),
        ("shader_replace.rs", "crate::host::on_wine(),"),
        ("streamline.rs", "if !crate::host::on_wine() {"),
        ("watch.rs", "None if crate::host::on_wine() => 20.0,"),
        (
            "shader/emit/bitcode/opt.rs",
            "if hash == 0 || !crate::emit::lower::host_nvidia() {",
        ),
        (
            "shader/emit/bitcode/opt.rs",
            ".unwrap_or_else(|| (wave_uniform_opt(), crate::emit::lower::host_nvidia()))",
        ),
        ("shader/emit/bitcode/opt.rs", "crate::emit::host_is_amd(),"),
        (
            "shader/emit/by_hash.rs",
            "asked.unwrap_or_else(super::host_is_amd)",
        ),
        (
            "shader/emit/key.rs",
            "pub fn set_translator_facts(facts: TranslatorFacts) {",
        ),
        ("shader/emit/key.rs", "amd: host_is_amd(),"),
        ("shader/emit/key.rs", "rdna2: host_is_rdna2(),"),
        ("shader/emit/key.rs", "rx9000: host_rx_9000(),"),
        ("shader/emit/key.rs", "nvidia: host_nvidia(),"),
        (
            "shader/emit/lower.rs",
            "static HOST_NVIDIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);",
        ),
        (
            "shader/emit/lower.rs",
            "static HOST_IS_AMD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);",
        ),
        ("shader/emit/lower.rs", "pub fn host_is_amd() -> bool {"),
        (
            "shader/emit/lower.rs",
            "HOST_IS_AMD.load(std::sync::atomic::Ordering::Relaxed)",
        ),
        (
            "shader/emit/lower.rs",
            "static HOST_RDNA2: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);",
        ),
        ("shader/emit/lower.rs", "pub fn set_host_rdna2(on: bool) {"),
        (
            "shader/emit/lower.rs",
            "HOST_RDNA2.store(on, std::sync::atomic::Ordering::Relaxed);",
        ),
        ("shader/emit/lower.rs", "pub fn host_is_rdna2() -> bool {"),
        (
            "shader/emit/lower.rs",
            "HOST_RDNA2.load(std::sync::atomic::Ordering::Relaxed)",
        ),
        (
            "shader/emit/lower.rs",
            "fn amd_switch(name: &str) -> bool {",
        ),
        ("shader/emit/lower.rs", "_ => host_is_amd(),"),
        ("shader/emit/lower.rs", "amd_switch(\"VICTORY_PLAIN_INTS\")"),
        ("shader/emit/lower.rs", "amd_switch(\"VICTORY_BVH_FENCES\")"),
        ("shader/emit/lower.rs", "pub fn host_nvidia() -> bool {"),
        (
            "shader/emit/lower.rs",
            "HOST_NVIDIA.load(std::sync::atomic::Ordering::Relaxed)",
        ),
        (
            "shader/emit/lower.rs",
            "user_zero_for(host_nvidia(), stage)",
        ),
        (
            "shader/emit/lower.rs",
            "pub fn set_host_max_wave(lanes: u32) {",
        ),
        (
            "shader/emit/lower.rs",
            "let (is_buffer, cbv) = heap_load_kind(&mut self.s, self.cur, stride, host_is_amd());",
        ),
        ("shader/emit/lower.rs", "&& host_is_amd()"),
        (
            "shader/emit/mod.rs",
            "EffectiveSettings, TranslatorFacts, effective_settings, set_translator_facts,",
        ),
        (
            "shader/emit/mod.rs",
            "pub use lower::{host_is_rdna2, set_host_rdna2};",
        ),
        (
            "shader/emit/mod.rs",
            "static RX_9000: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);",
        ),
        (
            "shader/emit/mod.rs",
            "fn rx_9000_device(vendor: u32, device: u32) -> bool {",
        ),
        (
            "shader/emit/mod.rs",
            "vendor == 0x1002 && matches!(device, 0x7550 | 0x7590)",
        ),
        (
            "shader/emit/mod.rs",
            "pub fn set_host_rx_9000(vendor: u32, device: u32) -> bool {",
        ),
        (
            "shader/emit/mod.rs",
            "let selected = rx_9000_device(vendor, device);",
        ),
        (
            "shader/emit/mod.rs",
            "RX_9000.store(selected, std::sync::atomic::Ordering::Relaxed);",
        ),
        ("shader/emit/mod.rs", "pub fn host_rx_9000() -> bool {"),
        (
            "shader/emit/mod.rs",
            "RX_9000.load(std::sync::atomic::Ordering::Relaxed)",
        ),
        ("shader/emit/mod.rs", "if !host_is_amd() {"),
        (
            "shader/emit/mod.rs",
            "} else if RX_9000.load(std::sync::atomic::Ordering::Relaxed) {",
        ),
        (
            "shader/emit/mod.rs",
            "kills_go_on_default_for(lower::host_is_amd(), lower::host_is_rdna2())",
        ),
        (
            "shader/emit/mod.rs",
            "fn kills_go_on_default_for(is_amd: bool, rdna2: bool) -> bool {",
        ),
        (
            "shader/emit/mod.rs",
            "pub fn rdna2_device(device: u32) -> bool {",
        ),
        (
            "shader/emit/mod.rs",
            "device != 0x73F0 && matches!(device, 0x73A0..=0x73FF | 0x7420..=0x743F)",
        ),
        ("shader/emit/shader/nonuniform.rs", "lower::host_is_amd(),"),
        (
            "shader/emit/shader/nonuniform.rs",
            "lower::host_is_rdna2(),",
        ),
        (
            "shader/emit/shader.rs",
            "pub fn set_view_heap_limit(null_slot: u32) {",
        ),
        (
            "shader/emit/shader.rs",
            "pub fn set_view_title_limit(null_slot: u32) {",
        ),
        (
            "pipeline/samplers.rs",
            ".is_ok_and(|d| d.VendorId == 0x10de)",
        ),
        ("shader_replace.rs", "victory_shader::emit::host_is_amd(),"),
        // Guest adapter identity, candidate selection and device setup.
        ("dxgi.rs", "vendor: crate::vendor::AMD,"),
        (
            "host.rs",
            "if crate::vendor::Vendor::from(vendor) == crate::vendor::Vendor::Nvidia {",
        ),
        (
            "host.rs",
            "if crate::vendor::Vendor::from(desc.VendorId) != crate::vendor::Vendor::Amd",
        ),
        (
            "host.rs",
            "if policy.vendor == crate::vendor::Vendor::Nvidia {",
        ),
        // Vendor-specific SDK eligibility and replay adapter verification.
        (
            "dlss.rs",
            "if crate::vendor::policy().vendor != crate::vendor::Vendor::Nvidia {",
        ),
        (
            "dlss/nr/runtime.rs",
            "if vendor != Vendor::Nvidia || wine {",
        ),
        (
            "reflex.rs",
            "if crate::vendor::policy().vendor != crate::vendor::Vendor::Nvidia {",
        ),
        (
            "sharpen/replay/telemetry.rs",
            "if crate::vendor::Vendor::from(desc.VendorId) == crate::vendor::Vendor::Nvidia {",
        ),
    ];
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (root, prefix) in [
        (base.join("src"), ""),
        (base.join("../victory-shader/src"), "shader/"),
    ] {
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if !path.extension().is_some_and(|e| e == "rs") {
                    continue;
                }
                let file = format!(
                    "{prefix}{}",
                    path.strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/")
                );
                if matches!(
                    file.as_str(),
                    "vendor.rs" | "framewarp/field/tests.rs" | "host/wait_test_support.rs"
                ) {
                    continue;
                }
                let source = fs::read_to_string(&path).unwrap();
                let clean = without_comments(&source);
                if let Some((number, word)) = policy_violation(&file, &clean, &mut exceptions) {
                    panic!("{file}:{number}: use crate::vendor for {word}");
                }
            }
        }
    }
    assert!(
        exceptions.is_empty(),
        "stale policy exceptions: {exceptions:?}"
    );
}
