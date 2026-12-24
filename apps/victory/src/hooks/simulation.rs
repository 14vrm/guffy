//! Simulation wake policy adapted from PengVIn AMD a430b208, ready.rs (GPL-3.0).
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

pub(super) const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const PUBLISH: usize = 0x4da_4110;
const BODY: usize = 0x1c6;
const SIGNATURE: &str = "c8f6cb71c4f70406d2ebc68e9949ac118da8b9ba85bebd9230dfc86826f9f1a9";

#[repr(C)]
struct Queue {
    workers: usize,
    rings: usize,
    index: u32,
    count: u32,
    state: [u32; 3],
    helpers: AtomicPtr<Queue>,
}
const _: () = assert!(std::mem::offset_of!(Queue, helpers) == 0x28);

type Signal = unsafe extern "system" fn(*mut Queue, u32);
static POLICY: OnceLock<(Signal, u32)> = OnceLock::new();

fn request(index: u32, count: u32, weight: u32, limit: u32) -> u32 {
    let wanted = weight.wrapping_add(15) >> 4;
    if index == 0 && count == 8 {
        wanted.min(limit)
    } else {
        wanted
    }
}

unsafe extern "system" fn wake(queue: *mut Queue, weight: u32) {
    let &(signal, limit) = POLICY.get().expect("policy published before title startup");
    // SAFETY: the verified dispatcher receives a live queue. Its identity
    // and worker count are immutable. Read no shared job counters.
    let (index, count) = unsafe { ((*queue).index, (*queue).count) };
    let wanted = request(index, count, weight, limit);
    static SEEN: AtomicBool = AtomicBool::new(false);
    if wanted < weight.wrapping_add(15) >> 4 && !SEEN.swap(true, Ordering::Relaxed) {
        tracing::info!(weight, wanted, "simulation: capped first worker wake");
    }
    // SAFETY: preserve the original signal and helper lifetime protocol.
    unsafe {
        signal(queue, wanted);
        if wanted > count {
            let helpers = (*queue).helpers.load(Ordering::Acquire);
            if !helpers.is_null() {
                signal(helpers, wanted - count);
            }
        }
    }
}

pub(crate) fn install(hash: &str, base: usize, size: usize) {
    let Some(limit) = std::env::var("VICTORY_JOB_WAKE_MAX")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|n| (1..=8).contains(n))
    else {
        return;
    };
    if !BUILD.eq_ignore_ascii_case(hash) || size < PUBLISH + BODY {
        tracing::warn!("simulation: unsupported image, keeping original wake");
        return;
    }
    // SAFETY: the loader has mapped this build's code before starting any
    // title threads. Verify the publisher, dispatcher and signal together.
    let body = unsafe { std::slice::from_raw_parts((base + PUBLISH) as *const u8, BODY) };
    if blake3::hash(body).to_hex().as_str() != SIGNATURE {
        tracing::warn!("simulation: queue signature differs, keeping original wake");
        return;
    }
    // SAFETY: the verified signal takes the queue and worker count.
    let signal = unsafe { std::mem::transmute::<usize, Signal>(base + PUBLISH + 0x130) };
    if POLICY.set((signal, limit)).is_err() {
        return;
    }
    let entry: [u8; 17] = body[0xf0..0x101].try_into().unwrap();
    // SAFETY: the verified dispatcher entry spans whole instructions and
    // wake uses its ABI. No title code has run yet.
    match unsafe {
        victory_loader::replace(base + PUBLISH + 0xf0, &entry, wake as *const () as usize)
    } {
        Ok(()) => tracing::info!(limit, "simulation: worker wake limit installed"),
        Err(error) => tracing::warn!(%error, "simulation: keeping original wake"),
    }
}

#[test]
fn simulation_wakes_preserve_small_batches_and_other_queues() {
    for (weight, expected) in [
        (0, 0),
        (1, 1),
        (16, 1),
        (17, 2),
        (112, 7),
        (113, 7),
        (256, 7),
        (u32::MAX, 0),
    ] {
        assert_eq!(request(0, 8, weight, 7), expected);
    }
    assert_eq!(request(1, 8, 256, 7), 16);
    assert_eq!(request(0, 6, 256, 7), 16);
}
