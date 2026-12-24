//! Offscreen pedestrian passes adapted from PengVIn entity_rates/crowd
//! (66d550ab and ebcfd966, GPL-3.0). Preserve the game's rate manager.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::*};

const FRAME: usize = 0xabb_ef44;
const GROUPS: usize = 0xab7_ef10;
const PLAYER: usize = 0xab5_6e38;
const KIND: usize = 0xabb_e8d0;
const SLOTS: usize = 4096;
const HIDDEN: u8 = 8;
const PED: u8 = 3;

#[repr(C)]
struct List {
    capacity: u32,
    count: u32,
    items: *const Item,
}

#[repr(C)]
struct Item {
    entity: *const u8,
    _fields: [u8; 13],
    seen: u8,
    _tail: [u8; 2],
}
const _: () = assert!(size_of::<Item>() == 24 && std::mem::offset_of!(Item, seen) == 21);

type Share = unsafe extern "system" fn(*mut u8, *const List);
type Group = unsafe extern "system" fn(*const u8, u32) -> *const u8;
type Lookup = unsafe extern "system" fn(u32) -> *const u8;

struct Title {
    base: usize,
    share: Share,
    director: Lookup,
    group: Group,
    probe: bool,
}
static TITLE: OnceLock<Title> = OnceLock::new();
static HISTORY: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
// A collision, a missed frame or a visible observation restarts the grace
// period. Only a stamp for this exact entity and frame can authorize work.
const MASK: u32 = 0x00ff_ffff;
fn stamp(id: u32, frame: u32, streak: u8) -> u64 {
    (u64::from(id) << 32) | (u64::from(frame & MASK) << 8) | u64::from(streak)
}
fn observe(old: u64, id: u32, frame: u32, hidden: bool) -> u64 {
    let count = if !hidden {
        0
    } else if old >> 8 == stamp(id, frame, 0) >> 8 {
        old as u8
    } else if old >> 8 == stamp(id, frame.wrapping_sub(1), 0) >> 8 {
        (old as u8).saturating_add(1)
    } else {
        1
    };
    stamp(id, frame, count)
}
fn candidate(old: u64, id: u32, frame: u32) -> bool {
    old >> 8 == stamp(id, frame, 0) >> 8 && old as u8 > HIDDEN && (id ^ frame) & 1 == 0
}

unsafe fn read<T: Copy>(p: *const u8, offset: usize) -> T {
    // SAFETY: callers use the verified title layout during its owning pass.
    unsafe { p.add(offset).cast::<T>().read_unaligned() }
}
impl Title {
    unsafe fn global<T: Copy>(&self, offset: usize) -> T {
        // SAFETY: installation checks the mapped image and global bounds.
        unsafe { ((self.base + offset) as *const T).read_volatile() }
    }
}

unsafe extern "system" fn share(manager: *mut u8, list: *const List) {
    let title = TITLE.get().unwrap();
    // SAFETY: the title owns the list through this distribution call.
    unsafe {
        (title.share)(manager, list);
        if list.is_null() {
            return;
        }
        let list = &*list;
        if list.items.is_null() || list.count > list.capacity || list.count > 65536 {
            return;
        }
        let frame: u32 = title.global(FRAME);
        let mut people = 0;
        let mut hidden = 0;
        let mut stages = [0u32; 6];
        let player = title.global(PLAYER);
        let groups = title.global(GROUPS);
        for item in std::slice::from_raw_parts(list.items, list.count as usize) {
            if item.entity.is_null() || read::<u8>(item.entity, 0x30) != PED {
                continue;
            }
            people += 1;
            let id: u32 = read(item.entity, 0x9c);
            let slot = &HISTORY[id as usize % SLOTS];
            let next = observe(slot.load(Relaxed), id, frame, item.seen & 15 == 0);
            slot.store(next, Relaxed);
            hidden += usize::from(next as u8 > HIDDEN);
            if candidate(next, id, frame) {
                let stage = schedule(title, id, item.entity, player, groups);
                stages[stage] += 1;
            }
        }
        if frame % 240 == 0 {
            tracing::info!(
                frame,
                people,
                hidden,
                distance_or_unknown = stages[0],
                missing_rate = stages[1],
                protected = stages[2],
                waiting = stages[3],
                grouped = stages[4],
                eligible = stages[5],
                probe = title.probe,
                "crowd: offscreen pass totals"
            );
        }
    }
}

fn far(a: ([f32; 3], [i16; 2]), b: ([f32; 3], [i16; 2])) -> bool {
    let mut d = 0.0;
    for i in 0..3 {
        let mut delta = a.0[i] - b.0[i];
        if i < 2 {
            delta += (f32::from(a.1[i]) - f32::from(b.1[i])) * 32.0;
        }
        d += delta * delta;
    }
    d.is_finite() && d > 50.0 * 50.0
}

// Respect both the visibility mask and independent requests for an update.
fn available(flags: u8, views: u8, countdown: u8, passes: u8) -> Result<(), usize> {
    if flags & 0x58 != 0 || views & 15 != 0 {
        Err(2)
    } else if countdown != 0 || passes & 8 == 0 {
        Err(3)
    } else {
        Ok(())
    }
}

// Return the eligibility stage for sampled diagnostics. Only change a
// countdown during distribution, before workers consume the rate table.
unsafe fn schedule(
    title: &Title,
    id: u32,
    entity: *const u8,
    player: *const u8,
    groups: *const u8,
) -> usize {
    // SAFETY: the caller supplies live entries from this distribution pass.
    unsafe {
        if player.is_null() || entity == player || groups.is_null() {
            return 0;
        }
        let pos = |p| (read(p, 0x70), read(p, 0x7c));
        if !far(pos(entity), pos(player)) {
            return 0;
        }
        let director = (title.director)(id);
        if director.is_null() || read::<*const u8>(director, 0) != entity {
            return 1;
        }
        let kind: u8 = title.global(KIND);
        if kind >= 22 {
            return 1;
        }
        let mut rate = std::ptr::null_mut::<u8>();
        for i in 0..6 {
            let n: u8 = read(director, 0x18 + usize::from(kind) * 6 + i);
            if n == 30 {
                continue;
            }
            if n > 30 {
                return 1;
            }
            rate = read(director, 0xa0 + usize::from(n) * 8);
            break;
        }
        if rate.is_null() {
            return 1;
        }
        if let Err(reason) = available(
            read(rate, 0x119),
            read(rate, 0xe8),
            read(rate, 0x116),
            read(rate, 0x11a),
        ) {
            return reason;
        }
        let group = (title.group)(groups.add(0x280), id);
        if !group.is_null() && read::<u32>(group, 4) > 1 {
            return 4;
        }
        // The opposite parity always runs unmodified. No pass is marked complete.
        if !title.probe {
            rate.add(0x116).write(1);
        }
        5
    }
}

/// # Safety
/// The image is mapped and no game thread has started.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let probe = match std::env::var("VICTORY_CROWD_OFFSCREEN").as_deref() {
        Ok("probe") => true,
        Ok("1") => false,
        _ => return,
    };
    if !super::simulation::BUILD.eq_ignore_ascii_case(hash) || size < FRAME + 4 {
        return;
    }
    for (start, end, digest) in [
        (
            0x500_7760,
            0x500_7875,
            "426c465d876f13ef0887d91b1f7c25ff33ccb1b4cbf487217aae6f3025e46059",
        ),
        (
            0x500_8010,
            0x500_85d6,
            "c2ea445ec77e39ffe1fe5dfb83bfc721b3942d25b0054e2e5423c5cc0110f390",
        ),
        (
            0x4ec_a690,
            0x4ec_a72f,
            "1e42eccef081453658741f1edb9fdd4d7f2b767caab5a5db079d99622d1a20fa",
        ),
        (
            0x4ec_a8c0,
            0x4ec_aa05,
            "1a3eef293eaea2056edc964f213bf414d5671a79f5c365f66966dccaf7ebb6cb",
        ),
    ] {
        // SAFETY: every routine ends before the checked global.
        let bytes = unsafe { std::slice::from_raw_parts((base + start) as *const u8, end - start) };
        if blake3::hash(bytes).to_hex().as_str() != digest {
            tracing::warn!(start, "crowd: routine differs, retaining game scheduling");
            return;
        }
    }
    // SAFETY: verified function signatures above match these Win64 ABIs.
    let t = unsafe {
        Title {
            base,
            probe,
            share: std::mem::transmute::<usize, Share>(base + 0x500_8010),
            director: std::mem::transmute::<usize, Lookup>(base + 0x4d9_fa40),
            group: std::mem::transmute::<usize, Group>(base + 0x4ec_a8c0),
        }
    };
    if TITLE.set(t).is_err() {
        return;
    }
    // SAFETY: the checked call site targets the verified distribution routine.
    if let Err(error) = unsafe {
        victory_loader::call_site(
            base + 0x500_77bc,
            &[0xe8, 0x4f, 8, 0, 0],
            share as *const () as usize,
        )
    } {
        tracing::warn!(%error,"crowd: original scheduling retained");
        return;
    }
    tracing::info!(probe, "crowd: offscreen scheduling installed");
}

#[test]
fn only_continuously_hidden_people_can_defer() {
    let mut history = 0;
    for n in 1..=8 {
        history = observe(history, 1, n, true);
        assert!(!candidate(history, 1, n));
    }
    history = observe(history, 1, 9, true);
    assert!(candidate(history, 1, 9));
    assert!(!candidate(history, 4097, 9));
    assert!(!candidate(history, 1, 11));
    assert!(!candidate(observe(history, 1, 10, true), 1, 10));
    assert_eq!(observe(history, 1, 11, true) as u8, 1);
    let shown = observe(history, 1, 9, false);
    assert!(!candidate(observe(shown, 1, 9, true), 1, 9));
    assert_eq!(observe(stamp(1, u32::MAX, 8), 1, 0, true) as u8, 9);
}
#[test]
fn nearby_or_unknown_positions_keep_full_updates() {
    let a = ([0.; 3], [0; 2]);
    assert!(!far(a, ([50., 0., 0.], [0; 2])));
    assert!(!far(a, ([-31., 0., 0.], [1, 0])));
    assert!(far(a, ([0.; 3], [0, 2])));
    assert!(!far(a, ([f32::NAN; 3], [0; 2])));
}

#[test]
fn only_unforced_pending_work_can_move() {
    assert!(available(0, 0, 0, 8).is_ok());
    for flag in [8, 16, 64] {
        assert!(available(flag, 0, 0, 8).is_err());
    }
    for mask in [1, 2, 4, 8] {
        assert!(available(0, mask, 0, 8).is_err());
    }
    assert!(available(0, 0, 1, 8).is_err());
    assert!(available(0, 0, 0, 0).is_err());
}
