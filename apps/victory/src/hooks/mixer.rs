//! Native mixer kernels and numerical tests adapted from PengVIn AMD
//! a430b208107df142c894eb79c8bb25100884753a, apps/pengvin/src/title/mixer.rs
//! (GPL-3.0, upstream 628b3745). Keep the game's mixer by default.
use std::arch::x86_64::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static CLEAR: AtomicUsize = AtomicUsize::new(0);
static PLACE: AtomicUsize = AtomicUsize::new(0);
static SPREAD: AtomicUsize = AtomicUsize::new(0);
static BAND: AtomicUsize = AtomicUsize::new(0);

const SAMPLES: usize = 256;
const LEAST: f32 = -f32::MAX;

type Place = unsafe extern "win64" fn(u32, *const __m128, usize, *mut __m128) -> u32;

type Spread = unsafe extern "win64" fn(
    u32,
    *const __m128,
    *const f32,
    u32,
    usize,
    *mut f32,
    *const u32,
    *const __m128,
);

struct Hook {
    name: &'static str,
    at: usize,
    length: usize,
    signature: &'static str,
    displaced: usize,
    with: usize,
    original: &'static AtomicUsize,
}

#[target_feature(enable = "avx2")]
unsafe extern "win64" fn clear(to: usize) {
    // SAFETY: the verified mixer owns a writable 256-sample block.
    unsafe {
        let zero = _mm256_setzero_ps();
        for i in 0..SAMPLES / 8 {
            _mm256_storeu_ps((to + 32 * i) as *mut f32, zero);
        }
    }
}

#[inline]
#[target_feature(enable = "avx2,fma")]
unsafe fn eight(row: usize) -> [__m256; 3] {
    unsafe {
        let two = |i: usize| {
            _mm256_insertf128_ps::<1>(
                _mm256_castps128_ps256(_mm_loadu_ps((row + 48 * i) as *const f32)),
                _mm_loadu_ps((row + 48 * (i + 4)) as *const f32),
            )
        };
        let (a, b, c, d) = (two(0), two(1), two(2), two(3));
        let (ab, cd) = (_mm256_unpacklo_ps(a, b), _mm256_unpacklo_ps(c, d));
        [
            _mm256_shuffle_ps::<0x44>(ab, cd),
            _mm256_shuffle_ps::<0xee>(ab, cd),
            _mm256_shuffle_ps::<0x44>(_mm256_unpackhi_ps(a, b), _mm256_unpackhi_ps(c, d)),
        ]
    }
}

#[inline]
#[target_feature(enable = "avx2,fma")]
unsafe fn one(at: usize, to: __m128) -> __m128 {
    unsafe {
        let row = |i: usize| _mm_load_ps((at + 16 * i) as *const f32);
        let none = _mm_setzero_ps();
        let (r0, r1, r2) = (row(0), row(1), row(2));
        let (near, middle) = (_mm_unpacklo_ps(r0, r2), _mm_unpacklo_ps(r1, none));
        let far = _mm_unpacklo_ps(_mm_unpackhi_ps(r0, r2), _mm_unpackhi_ps(r1, none));
        let x = _mm_mul_ps(
            _mm_shuffle_ps::<0x00>(to, to),
            _mm_unpacklo_ps(near, middle),
        );
        let y = _mm_fmadd_ps(
            _mm_shuffle_ps::<0x55>(to, to),
            _mm_unpackhi_ps(near, middle),
            x,
        );
        _mm_fmadd_ps(_mm_shuffle_ps::<0xaa>(to, to), far, y)
    }
}

#[target_feature(enable = "avx2,fma")]
unsafe extern "win64" fn place(
    mode: u32,
    to: *const __m128,
    layout: usize,
    gains: *mut __m128,
) -> u32 {
    unsafe { nearest(mode, to, layout, gains) }
}

#[target_feature(enable = "avx2,fma")]
unsafe extern "win64" fn spread(
    mode: u32,
    to: *const __m128,
    weights: *const f32,
    count: u32,
    speakers: usize,
    out: *mut f32,
    known: *const u32,
    known_gains: *const __m128,
) {
    unsafe {
        if count == 0 {
            let original: Spread = std::mem::transmute(SPREAD.load(Ordering::Relaxed));
            return original(mode, to, weights, count, speakers, out, known, known_gains);
        }
        let (none, one, half) = (_mm_setzero_ps(), _mm_set1_ps(1.0), _mm_set1_ps(-0.5));
        let least = _mm_set1_ps(f32::MIN_POSITIVE);
        let among = _mm_set1_ps(count as f32);
        let rough = _mm_rcp_ps(among);
        let share = _mm_fmadd_ps(rough, _mm_or_ps(among, _mm_set1_ps(-0.0)), one);
        let share = _mm_fmadd_ps(share, rough, rough);
        let some = _mm_cmpneq_ps(among, none);
        let names = ((speakers + 8) as *const *const u16).read();
        let mut gains = none;
        for i in 0..count as usize {
            let set = if known.is_null() || known_gains.is_null() {
                nearest(mode, to.add(i), speakers + 0x20, &raw mut gains)
            } else {
                gains = known_gains.add(i).read();
                known.add(i).read()
            };
            if set == u32::MAX {
                continue;
            }
            let weight = if weights.is_null() {
                1.0
            } else {
                weights.add(i).read()
            };
            let name = |k: u32| usize::from(names.add(set.wrapping_add(k) as usize).read());
            let to = [name(0), name(1), name(2)];
            let squares = _mm_blend_ps::<8>(_mm_mul_ps(gains, gains), none);
            let squares = _mm_hadd_ps(squares, squares);
            let sum = _mm_hadd_ps(squares, squares);
            let rough = _mm_rsqrt_ps(sum);
            let fix = _mm_fmsub_ps(half, _mm_mul_ps(_mm_mul_ps(rough, rough), sum), half);
            let root = _mm_mul_ps(_mm_fmadd_ps(fix, rough, rough), sum);
            let root = _mm_and_ps(_mm_cmple_ps(least, sum), root);
            let rough = _mm_rcp_ps(root);
            let inverse = _mm_fnmadd_ps(_mm_fmsub_ps(root, rough, one), rough, rough);
            let level = _mm_and_ps(_mm_cmpneq_ps(root, none), _mm_mul_ps(inverse, gains));
            let level = _mm_and_ps(some, _mm_mul_ps(share, level));
            let level = _mm_mul_ps(level, _mm_set1_ps(weight));
            let mut parts = [0f32; 4];
            _mm_storeu_ps(parts.as_mut_ptr(), level);
            for (at, part) in to.into_iter().zip(parts) {
                *out.add(at) += part;
            }
        }
    }
}

#[inline]
#[target_feature(enable = "avx2,fma")]
unsafe fn nearest(mode: u32, to: *const __m128, layout: usize, gains: *mut __m128) -> u32 {
    unsafe {
        if mode & !2 != 0 {
            let original: Place = std::mem::transmute(PLACE.load(Ordering::Relaxed));
            return original(mode, to, layout, gains);
        }
        let direction = to.read();
        let still = _mm_mul_ps(direction, _mm_setzero_ps());
        if _mm_movemask_ps(_mm_cmpunord_ps(still, still)) != 0 {
            let original: Place = std::mem::transmute(PLACE.load(Ordering::Relaxed));
            return original(mode, to, layout, gains);
        }
        gains.write(_mm_setzero_ps());
        let count = ((layout + 4) as *const i32).read();
        if count <= 0 {
            return u32::MAX;
        }
        let count = count as usize;
        let sets = ((layout + 8) as *const usize).read();
        let (x, y, z) = (
            _mm256_broadcastss_ps(direction),
            _mm256_broadcastss_ps(_mm_shuffle_ps::<0x55>(direction, direction)),
            _mm256_broadcastss_ps(_mm_shuffle_ps::<0xaa>(direction, direction)),
        );
        let none = _mm256_setzero_ps();
        let (mut best, mut least, mut below) = (usize::MAX, LEAST, 3);
        let mut i = 0;
        while i + 8 <= count {
            let gain = |k: usize| {
                let [a, b, c] = eight(sets + 48 * i + 16 * k);
                _mm256_fmadd_ps(z, c, _mm256_fmadd_ps(y, b, _mm256_mul_ps(x, a)))
            };
            let g = [gain(0), gain(1), gain(2)];
            let lowest = _mm256_min_ps(_mm256_min_ps(g[0], g[1]), g[2]);
            let mut better =
                _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LT_OS>(_mm256_set1_ps(least), lowest))
                    as u32;
            if better != 0 {
                let mut low = [0f32; 8];
                _mm256_storeu_ps(low.as_mut_ptr(), lowest);
                let under = g.map(|g| {
                    _mm256_movemask_ps(_mm256_and_ps(g, _mm256_cmp_ps::<_CMP_NEQ_UQ>(g, none)))
                        as u32
                });
                while better != 0 {
                    let k = better.trailing_zeros();
                    better &= better - 1;
                    let count = under.iter().map(|mask| mask >> k & 1).sum::<u32>();
                    if least < low[k as usize] && count <= below {
                        (best, least, below) = (i + k as usize, low[k as usize], count);
                    }
                }
            }
            i += 8;
        }
        for i in i..count {
            let g = one(sets + 48 * i, direction);
            let lowest = _mm_cvtss_f32(_mm_min_ss(
                _mm_min_ss(g, _mm_shuffle_ps::<0x55>(g, g)),
                _mm_shuffle_ps::<0xaa>(g, g),
            ));
            if least < lowest {
                let under =
                    _mm_movemask_ps(_mm_and_ps(g, _mm_cmpneq_ps(g, _mm_setzero_ps()))).count_ones();
                if under <= below {
                    (best, least, below) = (i, lowest, under);
                }
            }
        }
        if best == usize::MAX {
            return u32::MAX;
        }
        gains.write(one(sets + 48 * best, direction));
        best as u32 * 3
    }
}

#[target_feature(enable = "avx2,fma")]
unsafe extern "win64" fn band(
    samples: *mut __m128,
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    state: *mut __m128,
) {
    // SAFETY: the mixer passes 64 aligned vectors and one history vector.
    unsafe {
        let (once, twice) = (_mm256_set1_ps(-a1), _mm256_set1_ps(-a2));
        let r0 = _mm256_setr_ps(0.0, 0.0, 0.0, b0, b1, b2, -a1, -a2);
        let r1 = _mm256_fmadd_ps(
            r0,
            once,
            _mm256_setr_ps(0.0, 0.0, b0, b1, b2, 0.0, -a2, 0.0),
        );
        let r2 = _mm256_fmadd_ps(
            r1,
            once,
            _mm256_setr_ps(0.0, b0, b1, b2, 0.0, 0.0, 0.0, 0.0),
        );
        let r2 = _mm256_fmadd_ps(r0, twice, r2);
        let r3 = _mm256_fmadd_ps(
            r2,
            once,
            _mm256_setr_ps(b0, b1, b2, 0.0, 0.0, 0.0, 0.0, 0.0),
        );
        let r3 = _mm256_fmadd_ps(r1, twice, r3);
        let (low, high) = (_mm256_unpacklo_ps(r0, r1), _mm256_unpackhi_ps(r0, r1));
        let (low_after, high_after) = (_mm256_unpacklo_ps(r2, r3), _mm256_unpackhi_ps(r2, r3));
        let pairs = [
            _mm256_shuffle_ps::<0x44>(low, low_after),
            _mm256_shuffle_ps::<0xee>(low, low_after),
            _mm256_shuffle_ps::<0x44>(high, high_after),
            _mm256_shuffle_ps::<0xee>(high, high_after),
        ];
        let [k0, k1, k2, k3] = pairs.map(|pair| _mm256_castps256_ps128(pair));
        let [k4, k5, k6, k7] = pairs.map(|pair| _mm256_extractf128_ps::<1>(pair));
        let held = state.read();
        let mut y3 = _mm_shuffle_ps::<0x00>(held, held);
        let mut y2 = _mm_shuffle_ps::<0x55>(held, held);
        let mut x3 = _mm_shuffle_ps::<0xaa>(held, held);
        let mut x2 = _mm_shuffle_ps::<0xff>(held, held);
        let (mut x, mut y) = (_mm_setzero_ps(), _mm_setzero_ps());
        for i in 0..SAMPLES / 4 {
            let near = _mm_fmadd_ps(k6, y3, _mm_mul_ps(x3, k4));
            let far = _mm_fmadd_ps(k7, y2, _mm_mul_ps(x2, k5));
            x = samples.add(i).read();
            x3 = _mm_shuffle_ps::<0xff>(x, x);
            x2 = _mm_shuffle_ps::<0xaa>(x, x);
            let near = _mm_fmadd_ps(x3, k0, near);
            let far = _mm_fmadd_ps(x2, k1, far);
            let near = _mm_fmadd_ps(k2, _mm_shuffle_ps::<0x55>(x, x), near);
            let far = _mm_fmadd_ps(k3, _mm_shuffle_ps::<0x00>(x, x), far);
            y = _mm_add_ps(far, near);
            samples.add(i).write(y);
            y3 = _mm_shuffle_ps::<0xff>(y, y);
            y2 = _mm_shuffle_ps::<0xaa>(y, y);
        }
        state.write(_mm_shuffle_ps::<0xbb>(y, x));
    }
}

/// # Safety
/// The loader owns this live image and has not started the title yet.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    if std::env::var("VICTORY_NATIVE_MIXER").as_deref() != Ok("1") {
        return;
    }
    if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("fma") {
        return;
    }
    let hooks = [
        Hook {
            name: "audio clears",
            at: 0x4d9_f6c0,
            length: 23,
            signature: "b22abe4a72e21952b470d87ac298e7b6cd35b32d1c345db63a433b1c521092cd",
            displaced: 8,
            with: clear as *const () as usize,
            original: &CLEAR,
        },
        Hook {
            name: "speaker gains",
            at: 0x4da_09d0,
            length: 6,
            signature: "1e818e9172afd79f0cda291ebdd35fea62331e70eb7b65b6d365de296257cf28",
            displaced: 6,
            with: place as *const () as usize,
            original: &PLACE,
        },
        Hook {
            name: "speaker levels",
            at: 0x4da_0750,
            length: 16,
            signature: "62167356b56e63e5a2a926ba2c29d586020c286c001806c900e93eca14335af0",
            displaced: 6,
            with: spread as *const () as usize,
            original: &SPREAD,
        },
        Hook {
            name: "audio bands",
            at: 0x4dc_d7d0,
            length: 19,
            signature: "132184e5e9cede0f75a7669148d4d4897e9e3db37f28675028781abe9a8d9110",
            displaced: 11,
            with: band as *const () as usize,
            original: &BAND,
        },
    ];
    if !super::simulation::BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("native mixer: unsupported game build");
        return;
    }
    // Verify every site before modifying code. Spread calls nearest, which
    // needs a working Place trampoline for unsupported modes and nonfinite input.
    for hook in &hooks {
        if hook.at + hook.length > size || hook.displaced > hook.length || hook.displaced > 19 {
            return;
        }
        // SAFETY: the checked code range belongs to this mapped build.
        let found =
            unsafe { std::slice::from_raw_parts((base + hook.at) as *const u8, hook.length) };
        if blake3::hash(found).to_hex().as_str() != hook.signature {
            tracing::warn!(name = hook.name, "native mixer: signature mismatch");
            return;
        }
    }
    let mut installed = 0;
    for hook in hooks {
        if std::ptr::eq(hook.original, &SPREAD) && PLACE.load(Ordering::Acquire) == 0 {
            continue;
        }
        let target = base + hook.at;
        let mut entry = [0u8; 19];
        let entry = &mut entry[..hook.displaced];
        // SAFETY: verified whole, position-independent instructions. Copy
        // them before patching so the loader sees an independent signature.
        unsafe {
            std::ptr::copy_nonoverlapping(target as *const u8, entry.as_mut_ptr(), entry.len())
        };
        // SAFETY: each replacement uses the title ABI and the loader
        // publishes its fallback before title execution.
        match unsafe { victory_loader::detour(target, entry, &[], hook.with, hook.original) } {
            Ok(()) => installed += 1,
            Err(error) => {
                tracing::warn!(%error, name = hook.name, "native mixer: keeping original routine")
            }
        }
    }
    tracing::info!(installed, "native mixer: AVX2 hooks installed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(32))]
    struct Aligned<T>(T);

    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
        }
    }

    fn able() -> bool {
        is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
    }

    #[test]
    fn clear_zeroes_the_samples_and_nothing_past_them() {
        if !able() {
            return;
        }
        let mut b = Aligned([1f32; SAMPLES + 16]);
        unsafe { clear(b.0.as_mut_ptr() as usize) };
        assert!(b.0[..SAMPLES].iter().all(|v| v.to_bits() == 0));
        assert!(b.0[SAMPLES..].iter().all(|&v| v == 1.0));
    }

    #[test]
    fn band_is_the_plain_filter_across_calls() {
        if !able() {
            return;
        }
        let mut rng = Rng(0x1234_5671);
        for [b0, b1, b2, a1, a2] in [
            [0.2, 0.4, 0.2, -0.6, 0.3],
            [0.9, -1.8, 0.9, -1.7, 0.75],
            [1.0, 0.0, 0.0, 0.0, 0.0],
        ] {
            let mut state = Aligned([0f32; 4]);
            let mut held = [0f64; 4];
            for call in 0..8 {
                let mut samples = Aligned([0f32; SAMPLES]);
                samples.0.iter_mut().for_each(|s| *s = rng.next());
                let want = samples.0.map(|x| {
                    let x = f64::from(x);
                    let [y1, y2, x1, x2] = held;
                    let y = f64::from(b0) * x + f64::from(b1) * x1 + f64::from(b2) * x2
                        - f64::from(a1) * y1
                        - f64::from(a2) * y2;
                    held = [y, y1, x, x1];
                    y
                });
                unsafe {
                    band(
                        samples.0.as_mut_ptr().cast(),
                        b0,
                        b1,
                        b2,
                        a1,
                        a2,
                        state.0.as_mut_ptr().cast(),
                    )
                };
                assert!(want.iter().any(|y| y.abs() > 0.01));
                for (i, (&got, want)) in samples.0.iter().zip(want).enumerate() {
                    assert!(
                        (f64::from(got) - want).abs() < 1e-4,
                        "call {call} sample {i}: {got} for {want}"
                    );
                }
                for (got, want) in state.0.iter().zip(held) {
                    assert!((f64::from(*got) - want).abs() < 1e-4);
                }
            }
        }
    }

    #[repr(C)]
    struct Layout {
        pad: u32,
        count: i32,
        sets: *const f32,
    }

    #[test]
    fn nearest_picks_the_set_the_plain_search_picks() {
        if !able() {
            return;
        }
        let mut rng = Rng(0x0bad_cafe);
        let mut picked = std::collections::BTreeSet::new();
        for count in [0usize, 1, 7, 8, 9, 16, 21, 40] {
            for _ in 0..200 {
                let mut sets = Aligned([0f32; 12 * 40]);
                sets.0.iter_mut().for_each(|v| *v = rng.next());
                let to = Aligned([rng.next(), rng.next(), rng.next(), 0.0]);
                let layout = Layout {
                    pad: 0,
                    count: count as i32,
                    sets: sets.0.as_ptr(),
                };
                let mut gains = Aligned([9f32; 4]);
                let got = unsafe {
                    nearest(
                        0,
                        to.0.as_ptr().cast(),
                        &raw const layout as usize,
                        gains.0.as_mut_ptr().cast(),
                    )
                };
                let gain = |i: usize, k: usize| {
                    (0..3)
                        .map(|a| sets.0[12 * i + 4 * k + a] * to.0[a])
                        .sum::<f32>()
                };
                let (mut best, mut least, mut below) = (None, LEAST, 3);
                for i in 0..count {
                    let g = [gain(i, 0), gain(i, 1), gain(i, 2)];
                    let lowest = g[0].min(g[1]).min(g[2]);
                    let under = g.iter().filter(|&&g| g < 0.0).count();
                    if least < lowest && under <= below {
                        (best, least, below) = (Some(i), lowest, under);
                    }
                }
                assert_eq!(got, best.map_or(u32::MAX, |i| 3 * i as u32), "of {count}");
                if let Some(i) = best {
                    picked.insert(i);
                    for k in 0..3 {
                        assert!((gains.0[k] - gain(i, k)).abs() < 1e-5);
                    }
                }
                assert_eq!(layout.pad, 0);
            }
        }
        assert!(
            picked.len() > 20,
            "both the groups of eight and the rest were picked from"
        );
    }

    #[repr(C)]
    struct Speakers {
        _pad0: u64,
        names: *const u16,
        _pad1: [u64; 2],
        layout: Layout,
    }

    const _: () = assert!(std::mem::offset_of!(Speakers, names) == 8);
    const _: () = assert!(std::mem::offset_of!(Speakers, layout) == 0x20);

    #[test]
    fn spread_matches_plain_math_with_and_without_known() {
        if !able() {
            return;
        }
        let mut rng = Rng(0x5eed_cafe);
        const SET_COUNT: usize = 12;
        const CHANNELS: usize = 8;
        const INPUTS: usize = 10;

        let mut sets = Aligned([0f32; 12 * SET_COUNT]);
        sets.0.iter_mut().for_each(|v| *v = rng.next());
        let names: Vec<u16> = (0..(3 * SET_COUNT))
            .map(|i| (i % CHANNELS) as u16)
            .collect();
        let speakers = Speakers {
            _pad0: 0,
            names: names.as_ptr(),
            _pad1: [0; 2],
            layout: Layout {
                pad: 0,
                count: SET_COUNT as i32,
                sets: sets.0.as_ptr(),
            },
        };

        let mut dirs = Aligned([[0f32; 4]; INPUTS]);
        for d in &mut dirs.0 {
            *d = [rng.next(), rng.next(), rng.next(), 0.0];
        }
        let weights: [f32; INPUTS] = std::array::from_fn(|i| 0.25 + 0.1 * i as f32);

        let plain_step =
            |out: &mut [f64; CHANNELS], set: u32, g: [f32; 3], weight: f32, count: usize| {
                if set == u32::MAX {
                    return;
                }
                let sum = f64::from(g[0]) * f64::from(g[0])
                    + f64::from(g[1]) * f64::from(g[1])
                    + f64::from(g[2]) * f64::from(g[2]);
                let root = if sum >= f64::from(f32::MIN_POSITIVE) {
                    sum.sqrt()
                } else {
                    0.0
                };
                if root == 0.0 {
                    return;
                }
                let scale = f64::from(weight) / (count as f64 * root);
                for k in 0..3 {
                    let ch = usize::from(names[set as usize + k]);
                    out[ch] += f64::from(g[k]) * scale;
                }
            };

        // 1) Without `known` (uses `nearest`), with and without `weights`.
        for use_weights in [false, true] {
            let mut got = [0f32; CHANNELS];
            let mut want = [0f64; CHANNELS];
            let w_ptr = if use_weights {
                weights.as_ptr()
            } else {
                std::ptr::null()
            };
            unsafe {
                spread(
                    0,
                    dirs.0.as_ptr().cast(),
                    w_ptr,
                    INPUTS as u32,
                    &raw const speakers as usize,
                    got.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                );
            }
            for i in 0..INPUTS {
                let mut g = Aligned([0f32; 4]);
                let set = unsafe {
                    nearest(
                        0,
                        dirs.0.as_ptr().add(i).cast(),
                        &raw const speakers.layout as usize,
                        g.0.as_mut_ptr().cast(),
                    )
                };
                let w = if use_weights { weights[i] } else { 1.0 };
                plain_step(&mut want, set, [g.0[0], g.0[1], g.0[2]], w, INPUTS);
            }
            assert!(
                want.iter().any(|&v| v.abs() > 1e-3),
                "non-trivial output expected"
            );
            for ch in 0..CHANNELS {
                assert!(
                    (f64::from(got[ch]) - want[ch]).abs() < 1e-3,
                    "without known (weights={use_weights}) ch={ch}: got={} want={}",
                    got[ch],
                    want[ch]
                );
            }
        }

        // 2) With `known` and `known_gains` (including one skipped u32::MAX entry).
        let mut known = [0u32; INPUTS];
        let mut known_gains = Aligned([[0f32; 4]; INPUTS]);
        for i in 0..INPUTS {
            known[i] = if i == 3 {
                u32::MAX
            } else {
                ((i % SET_COUNT) * 3) as u32
            };
            known_gains.0[i] = [rng.next(), rng.next(), rng.next(), 0.0];
        }
        for use_weights in [false, true] {
            let mut got = [0f32; CHANNELS];
            let mut want = [0f64; CHANNELS];
            let w_ptr = if use_weights {
                weights.as_ptr()
            } else {
                std::ptr::null()
            };
            unsafe {
                spread(
                    0,
                    dirs.0.as_ptr().cast(),
                    w_ptr,
                    INPUTS as u32,
                    &raw const speakers as usize,
                    got.as_mut_ptr(),
                    known.as_ptr(),
                    known_gains.0.as_ptr().cast(),
                );
            }
            for i in 0..INPUTS {
                let w = if use_weights { weights[i] } else { 1.0 };
                let g = known_gains.0[i];
                plain_step(&mut want, known[i], [g[0], g[1], g[2]], w, INPUTS);
            }
            assert!(
                want.iter().any(|&v| v.abs() > 1e-3),
                "non-trivial output expected"
            );
            for ch in 0..CHANNELS {
                assert!(
                    (f64::from(got[ch]) - want[ch]).abs() < 1e-3,
                    "with known (weights={use_weights}) ch={ch}: got={} want={}",
                    got[ch],
                    want[ch]
                );
            }
        }
    }
}
