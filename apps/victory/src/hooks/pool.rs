//! Adapted from PengVIn AMD a430b208, x3d_fixes.rs (GPL-3.0).
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

const WORKER: usize = 0x524_7960;
const MASK: usize = 0x77a_ccd8;
const SIGNATURE: &str = "4cac81898c434a36453e307334b54ec0887670b6726c1972d3e1a2d7dd6a35c5";
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static PENDING: AtomicUsize = AtomicUsize::new(0);

fn serialized(f: impl FnOnce()) {
    static LOCK: Mutex<()> = Mutex::new(());
    thread_local! { static INSIDE: Cell<bool> = const { Cell::new(false) }; }
    INSIDE.with(|inside| {
        if inside.get() {
            return f();
        }
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        inside.set(true);
        f();
        inside.set(false);
    });
}

unsafe fn empty(mask: *const AtomicU32, slot: u32) -> bool {
    if mask.is_null() {
        return false;
    }
    // SAFETY: the caller supplies the title's live mask covering this slot.
    let word = unsafe { &*mask.add((slot >> 5) as usize) };
    word.load(Ordering::Acquire) & (1 << (slot & 31)) == 0
}

unsafe extern "system" fn worker(slot: u32) {
    let address = PENDING.load(Ordering::Acquire);
    if address != 0 {
        // SAFETY: the verified worker reads this aligned global and its
        // slot's bit before any mutation. The mask lives through the batch.
        let pointer = unsafe { &*(address as *const AtomicUsize) };
        let mask = pointer.load(Ordering::Acquire) as *const AtomicU32;
        if unsafe { empty(mask, slot) } {
            static SEEN: AtomicBool = AtomicBool::new(false);
            if !SEEN.swap(true, Ordering::Relaxed) {
                tracing::info!("simulation: empty pool slot avoided lock");
            }
            return;
        }
    }
    serialized(|| {
        // SAFETY: the loader publishes the original worker before entry.
        let original = unsafe {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(
                ORIGINAL.load(Ordering::Acquire),
            )
        };
        unsafe { original(slot) };
    });
}

pub(crate) fn install(hash: &str, base: usize, size: usize) {
    let peek = match std::env::var("VICTORY_FWPOOL_PEEK").as_deref() {
        Ok("1") => true,
        Ok("lock") => false,
        _ => return,
    };
    if !super::simulation::BUILD.eq_ignore_ascii_case(hash) || size < MASK + 8 {
        return;
    }
    // SAFETY: the mapped build contains the prologue and the entire bit test.
    let code = unsafe { std::slice::from_raw_parts((base + WORKER) as *const u8, 40) };
    if blake3::hash(code).to_hex().as_str() != SIGNATURE {
        tracing::warn!("simulation: pool worker signature differs, keeping original");
        return;
    }
    let entry: [u8; 16] = code[..16].try_into().unwrap();
    if peek {
        PENDING.store(base + MASK, Ordering::Release);
    }
    // SAFETY: verified position-independent prologue, before any worker runs.
    match unsafe {
        victory_loader::detour(
            base + WORKER,
            &entry,
            &[],
            worker as *const () as usize,
            &ORIGINAL,
        )
    } {
        Ok(()) => tracing::info!(peek, "simulation: pool worker guard installed"),
        Err(error) => tracing::warn!(%error, "simulation: keeping original pool worker"),
    }
}

#[test]
fn pool_guard_preserves_pending_and_recursive_work() {
    let words = [AtomicU32::new(1 << 31), AtomicU32::new(1)];
    // SAFETY: both words remain live for all tested indices.
    unsafe {
        assert!(!empty(std::ptr::null(), 0));
        assert!(empty(words.as_ptr(), 30));
        assert!(!empty(words.as_ptr(), 31));
        assert!(!empty(words.as_ptr(), 32));
        assert!(empty(words.as_ptr(), 33));
    }
    let mut calls = 0;
    serialized(|| serialized(|| calls += 1));
    assert_eq!(calls, 1);
}
