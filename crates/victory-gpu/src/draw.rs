//! Draws on the host GPU (decision 0007, step 3). A list keeps the state
//! the title sets for its draws (pipeline, descriptor heaps, root
//! arguments, vertex and index buffers, targets); each draw then brings the
//! host list up to date: the host pipeline and our root signature, the
//! user data the translated shaders read, the host copies of the buffers
//! and descriptors they read, and the states of the textures involved.
//! State the host keeps across draws (viewports, scissors, blend factor,
//! stencil reference, topology, targets) is set on the host list as the
//! title sets it.

use std::sync::atomic::{AtomicU64, Ordering};

use victory_shader::resource::RootIndexedView;
use victory_shader::{ResourceType, RootType, UsedResource};

use crate::descriptor::View;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::host::HostList;
use crate::mesh_indirect::{AdjacentPolicy, AdjacentReason, adjacent_block, adjacent_enabled};
use crate::object::This;
use crate::pipeline::host::HostPipeline;

/// Compute passes in the screen-probe path that require ray tracing the host
/// cannot provide. The counter clear passes are intentionally not included.
const GI_SKIP_UPSTREAM_SHADERS: [&str; 10] = [
    "39f0e9aeb156a61c",
    "cb6adcc6da2613ff",
    "66d8f8f6a74feddb",
    "f22a76fcb967ee59",
    "ffdb43445541c981",
    "b48d48f8304e5bd3",
    "6bb493a39685ddcc",
    "34fb51b8a0312e82",
    "8cb27ccf2d50c606",
    "17e736204a05a105",
];

/// Every final-gather variant known by the RX 580 reference.
const GI_FINAL_GATHER_SHADERS: [&str; 16] = [
    "280ca1bc1c661b09",
    "4ffbe3ba14ce55f2",
    "6f2179fb967ad15a",
    "6a6ba6d64dfab671",
    "50d8d611c254e5ed",
    "d0e2a82c01b3fdf1",
    "2dc364df5d3278b8",
    "d19c3febe49c9d35",
    "fbfcd5cf080a1ed0",
    "dcfecfae48dceed5",
    "6f6258015564a908",
    "743d27046a4314fb",
    "1990de5f0da40d2e",
    "c940b98b5601d7a8",
    "940c2635dc1312f4",
    "20b29129b7ef19a1",
];

fn is_gi_final_gather(hash: &str) -> bool {
    GI_FINAL_GATHER_SHADERS.contains(&hash)
}

fn gi_standin_skips(hash: &str) -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        crate::ambient::gi_standin_color().is_some()
            && std::env::var("VICTORY_GI_STANDIN_SKIP")
                .is_ok_and(|value| matches!(value.trim(), "1" | "on" | "true"))
    }) && GI_SKIP_UPSTREAM_SHADERS.contains(&hash)
}

// Optional CPU recording-time measurements for the emulated mesh path.
static MESH_PROFILE: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

// Separate from timing because locking on every draw distorts the timings.
// This is opt-in and counts pipeline names, including their pixel shader.
static MESH_HOTSPOTS: std::sync::Mutex<Option<std::collections::HashMap<String, [u64; 2]>>> =
    std::sync::Mutex::new(None);

fn mesh_hotspot(name: &str, indirect: bool) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("VICTORY_MESH_HOTSPOTS").is_some_and(|v| v == "1"))
    {
        return;
    }
    let mut counts = MESH_HOTSPOTS.lock().unwrap_or_else(|e| e.into_inner());
    let counts = counts.get_or_insert_with(Default::default);
    count_mesh_hotspot(counts, name, indirect);
}

fn count_mesh_hotspot(
    counts: &mut std::collections::HashMap<String, [u64; 2]>,
    name: &str,
    indirect: bool,
) {
    if let Some(count) = counts.get_mut(name) {
        count[usize::from(indirect)] += 1;
    } else {
        let mut count = [0, 0];
        count[usize::from(indirect)] = 1;
        counts.insert(name.to_owned(), count);
    }
}

#[test]
fn mesh_hotspot_counts_direct_and_indirect_by_pipeline() {
    let mut counts = std::collections::HashMap::new();
    count_mesh_hotspot(&mut counts, "mesh-a", false);
    count_mesh_hotspot(&mut counts, "mesh-a", true);
    count_mesh_hotspot(&mut counts, "mesh-a", true);
    count_mesh_hotspot(&mut counts, "mesh-b", true);
    assert_eq!(counts["mesh-a"], [1, 2]);
    assert_eq!(counts["mesh-b"], [0, 1]);
}

pub(crate) fn take_mesh_hotspots() -> Vec<(String, [u64; 2])> {
    let mut counts = MESH_HOTSPOTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries: Vec<_> = counts
        .as_mut()
        .map(|c| c.drain().collect())
        .unwrap_or_default();
    entries.sort_unstable_by_key(|(_, counts)| std::cmp::Reverse(counts[0] + counts[1]));
    entries.truncate(10);
    entries
}

struct MeshProfile {
    started: Option<std::time::Instant>,
    index: usize,
}

impl MeshProfile {
    fn start(index: usize) -> Self {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let enabled = *ENABLED
            .get_or_init(|| std::env::var_os("VICTORY_MESH_PROFILE").is_some_and(|v| v == "1"));
        Self {
            started: enabled.then(std::time::Instant::now),
            index,
        }
    }
}

impl Drop for MeshProfile {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            MESH_PROFILE[self.index].fetch_add(1, Ordering::Relaxed);
            MESH_PROFILE[self.index + 1].fetch_add(
                started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
                Ordering::Relaxed,
            );
        }
    }
}

pub(crate) fn take_mesh_profile() -> [u64; 6] {
    std::array::from_fn(|i| MESH_PROFILE[i].swap(0, Ordering::Relaxed))
}

fn bind_pipeline<'a, T>(normal: &'a T, mesh_compute: Option<&'a T>, compute: bool) -> &'a T {
    if compute {
        mesh_compute.unwrap_or(normal)
    } else {
        normal
    }
}

fn binds_title_stage(mesh_fallback: bool, compute: bool, stage: &str) -> bool {
    !mesh_fallback || compute == (stage == "mesh")
}

#[test]
fn mesh_fallback_binds_each_title_stage_only_on_its_own_pass() {
    assert!(binds_title_stage(true, true, "mesh"));
    assert!(!binds_title_stage(true, false, "mesh"));
    assert!(!binds_title_stage(true, true, "pixel"));
    assert!(binds_title_stage(true, false, "pixel"));
    assert!(binds_title_stage(false, false, "mesh"));
    assert!(binds_title_stage(false, false, "pixel"));
    assert!(binds_title_stage(false, false, "vertex"));
    assert!(binds_title_stage(false, true, "compute"));
}

#[test]
fn bind_pipeline_selects_mesh_compute_only_for_compute_binding() {
    assert_eq!(*bind_pipeline(&1, Some(&2), true), 2);
    assert_eq!(*bind_pipeline(&1, Some(&2), false), 1);
    assert_eq!(*bind_pipeline(&1, None, true), 1);
    assert_eq!(*bind_pipeline(&1, None, false), 1);
}

/// A root argument as the title set it.
#[derive(Debug, Clone, Default)]
enum Root {
    #[default]
    None,
    /// A descriptor table's first descriptor (an address in a heap).
    Table(u64),
    Constants(Vec<u32>),
    /// A root view's GPU address.
    View(u64),
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VertexView {
    address: u64,
    size: u32,
    stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct IndexView {
    address: u64,
    size: u32,
    format: u32,
}

/// Host states of a depth target, and of a texture shaders read.
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;
const SHADER_RESOURCE: u32 = 0x40 | 0x80;

thread_local! {
    /// While a draw is prepared (`State::bind`, then its targets' states):
    /// the depth target the draw only tests (0: none, or one it writes),
    /// and whether a view its shaders read is of that same texture.
    static TESTED_DEPTH: std::cell::Cell<(usize, bool)> =
        const { std::cell::Cell::new((0, false)) };
    /// While a stage's tables are walked (`State::tables`): whether that
    /// stage's shader can store to buffers (`Translated::stores`).
    static STORES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Whether a buffer range a shader names through an unordered access view
/// is given to shaders as written (snapshot before the submission, compare
/// and write back after) only if that shader's code can store to buffers.
/// The title binds buffers its shaders only read through such views, and
/// every range declared costs a snapshot and a compare of its bytes: 3.97
/// GB a frame in 31 submissions, 0.49 s of snapshots and 0.28 s of
/// comparing (run 28). On by default; `VICTORY_WRITE_SKIP=0` declares
/// every such range, as before.
fn write_skip() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WRITE_SKIP").is_none_or(|v| v != "0"))
}

/// A run of indirect records clamped in one pass ([`windows`]): the host
/// copy they came from (its number), their kind and stride, the offset of
/// the first in that copy, how many, and the list's scratch buffer that
/// holds them clamped, record `i` at `i * step`.
#[derive(Clone)]
struct Window {
    copy: u64,
    kind: u32,
    stride: u32,
    /// How far apart the records are in the copy, and in the scratch
    /// buffer: what the title walks them by ([`windows`]).
    step: u32,
    base: u64,
    records: u32,
    scratch: ID3D12Resource,
}

/// The most records clamped in one pass ([`windows`]).
const WINDOW_MOST: u64 = 64;

/// Whether indirect draws that read record after record of one argument
/// buffer are clamped a window at a time (`VICTORY_INDIRECT_WINDOW=1`; off
/// by default).
///
/// The title issues its mesh draws one record per call, each from the next
/// slot of the same argument buffer: 3,460 a frame in gameplay, and before
/// each our clamp ran as a compute dispatch of its own between two waits,
/// so the card went from drawing to compute and back for every record. In
/// the timing run of the lit scene (run 79) a shadow draw of next to
/// nothing cost 14-16 microseconds, 4,126 records a frame.
///
/// With the switch, when a draw asks for a record a short step after the
/// one drawn before, the clamp takes that record and the ones that step
/// apart after it (16, then twice as many each time, [`WINDOW_MOST`] at
/// most, never past the buffer) into
/// the list's scratch buffer in one pass, and the draws that follow read
/// their record there with no pass of ours, until one of these: a compute
/// dispatch, a direct draw, an indirect call with a count buffer or more
/// than one record, a draw whose shaders can store to buffers, a record
/// outside the window, another host list.
///
/// The step is the one the title is seen to take, not the stride its
/// command signature names: it draws one record a call, for which the
/// stride means nothing, and the title names 12 bytes (the three
/// words of a mesh dispatch) for records it keeps 32 bytes apart (2,173 of
/// a frame's 3,349 mesh records in run 87's listed frame; 283 are 16
/// apart, which ends a window). Walked by the named stride the window
/// never opened: run 87, with the switch, still clamped 5,068 records a
/// frame one at a time.
///
/// What it costs the guard against garbage records: nothing against a
/// hang (every record is bounded as before and charged to the list's
/// budget as before), but the budget is charged when a window is clamped,
/// so also for records of the window's tail that are never drawn. Those
/// hold garbage in this title (slots of all ones: run 93 spent lists'
/// budgets on them and emptied the draws after), so in a window a record
/// that asks for more than can run is left empty and charges nothing
/// (`crate::indirect::bound_ahead`); a tail record that looks real is
/// charged what it asks, a few thousand of 2^27. And arguments the title's CPU side changes are seen as
/// before, at the next submission.
fn windows() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_INDIRECT_WINDOW").is_some_and(|v| v == "1"))
}

enum MeshRun {
    Direct {
        groups: Vec<u32>,
        total: u32,
    },
    Indirect {
        shadow: std::sync::Arc<crate::shadow::Shadow>,
        addresses: Vec<u64>,
        first_graphics: Option<Vec<Root>>,
        second_graphics: Option<Vec<Root>>,
    },
}

struct PendingMesh {
    run: MeshRun,
    _pipeline: crate::pipeline::MeshPipelineRef,
}

enum MeshBatch<'a> {
    Standalone,
    Adjacent,
    WithBindingsChange(&'a mut [Vec<Root>]),
}

struct MeshArguments {
    gpu: u64,
    count: Option<u64>,
    gather: bool,
}

/// What one title list has set, and what its host list was last given.
#[derive(Default)]
pub(crate) struct State {
    pipeline: usize,
    pending_mesh: Option<PendingMesh>,
    /// View heap, sampler heap.
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    vertex: [VertexView; 32],
    index: IndexView,
    /// Bound render target and depth resources, for their host states.
    targets: Vec<usize>,
    depth: usize,
    /// The host state the bound depth view needs ([`depth_state`]).
    depth_state: u32,
    /// The title's primitive topology (the host's may differ).
    topology: u32,
    /// What the title set that goes straight onto the host list, kept for
    /// the host list that continues this one after a cut ([`State::replay`]):
    /// whether a topology was set, the render target and depth handles, the
    /// viewports, the scissors, the blend factor and the stencil reference.
    topology_set: bool,
    target_handles: Vec<u64>,
    depth_handle: u64,
    targets_set: bool,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// The indirect records clamped last, if later draws may still read
    /// them ([`windows`]).
    window: Option<Window>,
    /// What the host list has: pipeline, root signature, heaps.
    host_pipeline: usize,
    /// Graphics, compute.
    host_roots: [usize; 2],
    host_heaps: [usize; 2],
    /// Tables made afresh in this list: (table, slot count, contents) → first
    /// dynamic slot.
    fresh_tables: std::collections::HashMap<(u64, u32, u64), u32>,
    /// Dynamic table bases for the currently bound adaptive-light shader.
    ambient_tables: Vec<(u8, u32)>,
    /// The dynamic slots the list holds: title heap, first, count; given
    /// back when the list has run, is reset or released.
    dynamic: Vec<(usize, u32, u32)>,
    /// Root SRVs bound as one-view tables in this list: (title heap, title
    /// address; 0 for none) → dynamic slot, and the host copy the slot
    /// shows: later draws of the list bring that one up to date, whatever
    /// copy the address would find by then (`shadow.rs` `tails`).
    root_srv_slots: std::collections::HashMap<(usize, u64), RootSlot>,
    /// Root UAVs bound as one-view tables in this list, likewise.
    root_uav_slots: std::collections::HashMap<(usize, u64), RootSlot>,
    /// The list ran and its dynamic slots were given back.
    tables_gone: bool,
}

impl Drop for State {
    fn drop(&mut self) {
        for &(heap, first, n) in &self.dynamic {
            crate::descriptor::release_dynamic(heap, first, n);
        }
    }
}

impl State {
    /// The list's submission has run (submissions are waited for): the
    /// dynamic slots its tables were made in are given back, not kept
    /// until the title resets the list. A frame of the opening cutscene
    /// asks for 12,500 tables; held until the resets they ran the 131,072
    /// slots out, and up to 4,900 draws a frame went without their tables.
    /// shortcut: a list the title runs a second time without a reset then
    /// reads slots others may have taken (logged once).
    pub(crate) fn tables_done(&mut self) {
        if self.tables_gone && self.dynamic.is_empty() {
            return;
        }
        if self.tables_gone {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!("a list ran again after its descriptor tables were given back")
            });
        }
        for (heap, first, n) in self.dynamic.drain(..) {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        self.fresh_tables.clear();
        self.ambient_tables.clear();
        self.root_srv_slots.clear();
        self.root_uav_slots.clear();
        self.tables_gone = true;
    }
}

/// An experiment on the title's scissor rectangles (`VICTORY_SCISSOR_TEST=full`):
/// they are all widened to the whole target. The title's room at
/// the start of the prologue lost its walls in five runs of seven, and in
/// those runs the player's body and the world outside were cut by one
/// rectangle around the window (run 85, frame 2046): one run with this on
/// says whether the walls are drawn and cut away by such a rectangle, or
/// not drawn at all. Off by default: a rectangle the title sets is part of
/// its picture.
fn scissor_test() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_SCISSOR_TEST").as_deref() == Ok("full"))
}

/// An experiment on mesh draws (`VICTORY_MESH_TEST`): 1 for `skip` (none
/// is issued), 2 for `scissor` (each runs its shaders but rasterises one
/// pixel), 0 otherwise. It tells a card hung by a mesh shader from one hung
/// by what the shader's triangles cover.
fn mesh_test() -> u8 {
    static ON: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_MESH_TEST").as_deref() {
        Ok("skip") => 1,
        Ok("scissor") => 2,
        _ => 0,
    })
}

/// `VICTORY_MESH_TEST=keep:<hex digits>[:<hex digits>]`: only the mesh
/// draws whose mesh shader's hash ends in one of the first digits (and
/// whose digit before it is one of the second, if given) are issued: a
/// search for the shaders that stop the card.
fn mesh_kept(pipeline: usize) -> bool {
    static KEEP: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
    let Some((last, before)) = KEEP.get_or_init(|| {
        let value = std::env::var("VICTORY_MESH_TEST").ok()?;
        let mut parts = value.strip_prefix("keep:")?.split(':');
        Some((
            parts.next()?.to_owned(),
            parts.next().unwrap_or("").to_owned(),
        ))
    }) else {
        return true;
    };
    let Some(p) = crate::pipeline::host_pipeline(pipeline as This) else {
        return true;
    };
    let Some(at) = p.name.find("mesh ") else {
        return true;
    };
    let hash = p.name[at + 5..].as_bytes();
    if hash.len() < 16 {
        return true;
    }
    last.as_bytes().contains(&hash[15])
        && (before.is_empty() || before.as_bytes().contains(&hash[14]))
}

/// Draws recorded on the host GPU since the last frame line.
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// Draws run on the host so far.
pub(crate) fn drawn() -> u64 {
    DRAWN.load(Ordering::Relaxed)
}

/// The draws traced since the last present (diagnostics builds, with
/// debug logging for this module): logged when the frame comes out black.
#[cfg(feature = "diagnostics")]
static FRAME: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The draws traced since the last call.
#[cfg(feature = "diagnostics")]
pub(crate) fn take_frame() -> Vec<String> {
    std::mem::take(&mut *FRAME.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Draws, mesh dispatches and dispatches recorded but not run on the host
/// (no host pipeline) since the last call.
pub(crate) fn take_dropped() -> u64 {
    DROPPED.swap(0, Ordering::Relaxed)
}
/// A root SRV's dynamic slot in a list, and the host copy it shows.
type RootSlot = (u32, Option<std::sync::Arc<crate::shadow::Shadow>>);

/// Buffer views of the heap whose slot showed another host buffer than
/// the copy the pass brought up to date for them, since the start
/// (diagnostics; for the memory line). It stays 0 while the pass and the
/// slots agree; with `VICTORY_VIEW_EXTENT=0` it counts the views that were
/// read stale.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_VIEWS_ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// Passes over the view heap's buffer views for shaders that pick them by
/// index ([`State::heap_buffers`]), and the microseconds they took.
pub(crate) static HEAP_BUFFER_PASSES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_BUFFER_MICROS: AtomicU64 = AtomicU64::new(0);
/// Textures brought up to date for shaders that pick them by index
/// ([`State::heap_textures`]), the bytes of their memory, and the slots
/// still waiting.
pub(crate) static HEAP_TEXTURES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_TEXTURES_WAITING: AtomicU64 = AtomicU64::new(0);
/// Passes that made no texture because the card had no room
/// (`crate::resource::room`), for the memory line.
pub(crate) static HEAP_TEXTURES_FULL: AtomicU64 = AtomicU64::new(0);

/// Frames after a whole upload of a texture picked by index at which its
/// memory is looked at again, each counted from the look before.
const RECHECK_FRAMES: [u64; 5] = [4, 12, 40, 120, 400];

/// Looks at uploaded textures picked by index that found the memory as it
/// was, and that found it changed (uploaded again), since the start.
pub(crate) static HEAP_TEXTURES_RECHECKED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

fn texture_preload() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PRELOAD_TEXTURES").is_some_and(|v| v == "1"))
}

/// Whether textures picked by index are looked at again after their upload
/// (`VICTORY_HEAP_RECHECK=0`: no).
fn heap_recheck() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HEAP_RECHECK").is_none_or(|v| v != "0"))
}
/// Times a placed texture's slot was passed over because its memory is not
/// mapped.
pub(crate) static HEAP_TEXTURES_AWAY: AtomicU64 = AtomicU64::new(0);
/// Slots the pass found up to date already: their texture is uploaded by
/// the draws that read it through a table (it has a staging buffer).
pub(crate) static HEAP_TEXTURES_TABLED: AtomicU64 = AtomicU64::new(0);
/// The queue of textures picked by index at the last pass
/// (`TextureQueue::census`): slots in it, due, waiting for their memory,
/// uploaded in part, and the frames the oldest due one has waited.
pub(crate) static HEAP_TEXTURES_QUEUE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Since the start: looks at a slot uploaded in part that found no more of
/// its memory mapped; uploads of textures not all mapped; and of those,
/// the ones whose first page was not there (asked by the first page alone,
/// as before, they counted as not there at all).
pub(crate) static HEAP_TEXTURES_PARTLY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Marks the last traced draw as not run on the host.
#[cfg(feature = "diagnostics")]
fn dropped(pipeline: usize) {
    crate::pipeline::note_drop(pipeline as This);
    if let Some(last) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).last_mut() {
        last.push_str(" DROPPED");
    }
}

/// Dispatches run on the host so far.
static DISPATCHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn dispatched() -> u64 {
    DISPATCHED.load(Ordering::Relaxed)
}

/// The host address of a root view: its buffer's host copy, or for a
/// constant buffer not 256-byte aligned there (the console needs 16) a
/// copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end), other views as all that is left of their
/// buffer. (They were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
/// streams of a cutscene frame reach further, and what lay past the first
/// megabyte was never brought up to date - meshes without bodies, exploded
/// triangles. `VICTORY_ROOT_VIEW_MB` sets a limit again.)
fn root_view(list: &HostList, address: u64, srv: bool) -> Option<u64> {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let limit = *LIMIT.get_or_init(|| {
        std::env::var("VICTORY_ROOT_VIEW_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(u64::MAX, |mb| mb << 20)
    });
    let shadow = crate::shadow::find(address, 1)?;
    let len = shadow.left(address).min(if srv { limit } else { 1 << 16 });
    let gpu = shadow.gpu(address);
    if srv || gpu % 256 == 0 {
        shadow.refresh(list, address, len);
        list.buffer_state(&shadow.buffer, crate::host::BUFFER_READ);
        return Some(gpu);
    }
    let (gpu, to) = list.scratch(len)?;
    list.defer_fill(to, address as *const u8, len as usize);
    Some(gpu)
}

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

fn set(roots: &mut Vec<Root>, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    roots[slot] = root;
}

impl State {
    /// The host list's pipeline, root signatures and heaps are unknown (host
    /// work bound its own): bind the title's again before the next command.
    pub(crate) fn forget_host(&mut self) {
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
    }

    pub(crate) fn reset(&mut self, pipeline: This) {
        *self = State::default();
        self.pipeline = pipeline as usize;
    }

    /// The title's topology; console-only ones become host lists (see
    /// [`crate::primitive`]).
    pub(crate) fn set_topology(&mut self, list: &HostList, topology: u32) {
        self.topology = topology;
        self.topology_set = true;
        let host = match topology {
            RECTANGLES => 4,
            TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => {
                once!(topology, "console topology drawn as a triangle list");
                4
            }
            t => t,
        };
        // SAFETY: an open list.
        unsafe {
            list.list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(host as i32))
        };
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
    }

    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        self.heaps = [0; 2];
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                self.heaps[usize::from(samplers)] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        set(self.roots(compute), slot, Root::Table(handle));
    }

    pub(crate) fn record_table(&mut self, list: &HostList, compute: bool, slot: u32, handle: u64) {
        if self.pending_mesh.is_some()
            && !compute
            && !matches!(self.graphics.get(slot as usize), Some(Root::Table(old)) if *old == handle)
        {
            if let Some(PendingMesh {
                run:
                    MeshRun::Indirect {
                        first_graphics,
                        second_graphics,
                        ..
                    },
                ..
            }) = &mut self.pending_mesh
            {
                if first_graphics.is_none() {
                    *first_graphics = Some(self.graphics.clone());
                } else {
                    *second_graphics = Some(self.graphics.clone());
                }
            } else {
                self.interrupt_adjacent_mesh(list, AdjacentReason::GraphicsTableChange);
            }
        }
        self.set_table(compute, slot, handle);
    }

    pub(crate) fn record_view(&mut self, list: &HostList, compute: bool, slot: u32, address: u64) {
        if self.pending_mesh.is_some()
            && !compute
            && !matches!(self.graphics.get(slot as usize), Some(Root::View(old)) if *old == address)
        {
            if let Some(PendingMesh {
                run:
                    MeshRun::Indirect {
                        first_graphics,
                        second_graphics,
                        ..
                    },
                ..
            }) = &mut self.pending_mesh
            {
                if first_graphics.is_none() {
                    *first_graphics = Some(self.graphics.clone());
                } else {
                    *second_graphics = Some(self.graphics.clone());
                }
            } else {
                self.interrupt_adjacent_mesh(list, AdjacentReason::GraphicsViewChange);
            }
        }
        self.set_view(compute, slot, address);
    }

    pub(crate) fn record_constants(
        &mut self,
        list: &HostList,
        compute: bool,
        slot: u32,
        values: &[u32],
        offset: u32,
    ) {
        let same = |old: &[u32]| {
            old.get(offset as usize..)
                .is_some_and(|tail| tail.starts_with(values))
        };
        if self.pending_mesh.is_some()
            && !compute
            && !matches!(self.graphics.get(slot as usize), Some(Root::Constants(old)) if same(old))
        {
            if let Some(PendingMesh {
                run:
                    MeshRun::Indirect {
                        first_graphics,
                        second_graphics,
                        ..
                    },
                ..
            }) = &mut self.pending_mesh
            {
                if first_graphics.is_none() {
                    *first_graphics = Some(self.graphics.clone());
                } else {
                    *second_graphics = Some(self.graphics.clone());
                }
            } else {
                self.interrupt_adjacent_mesh(list, AdjacentReason::GraphicsConstantsChange);
            }
        }
        self.set_constants(compute, slot, values, offset);
    }

    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64) {
        set(self.roots(compute), slot, Root::View(address));
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let roots = self.roots(compute);
        let s = slot as usize;
        if !matches!(roots.get(s), Some(Root::Constants(_))) {
            set(roots, slot, Root::Constants(Vec::new()));
        }
        if let Root::Constants(c) = &mut roots[s] {
            let end = offset as usize + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset as usize..end].copy_from_slice(values);
        }
    }

    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        for slot in self
            .vertex
            .iter_mut()
            .skip(start as usize)
            .take(count as usize)
        {
            *slot = VertexView::default();
        }
    }

    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.index = view.copied().unwrap_or_default();
    }

    /// Render targets and depth, set on the host list at once.
    pub(crate) fn set_targets(&mut self, list: &HostList, handles: &[u64], depth: u64) {
        let Some(host) = crate::host::host() else {
            return;
        };
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
        self.targets.clear();
        let mut rtvs = Vec::new();
        for &h in handles {
            let Some(record) = crate::descriptor::rtv_record(h) else {
                once!(
                    handle = format_args!("{h:#x}"),
                    "render target without a recorded view"
                );
                continue;
            };
            let Some(texture) = crate::resource::host_resource(record.resource) else {
                // A typed null view (or a target without a host copy) still
                // takes its slot: left out, the next live target would move
                // into it and the pixel shader's outputs reach the wrong
                // targets.
                // shortcut: a view without a description or a format has no
                // null view to stand for it and is left out, as before.
                let null = record
                    .desc()
                    .filter(|d| d.Format.0 != 0 && d.ViewDimension.0 != 0);
                if let Some(desc) = null {
                    rtvs.push(host.rtv(None, Some(&desc)));
                }
                continue;
            };
            if crate::host::legal_state(texture, 0x4) != 0x4 {
                once!(resource = ?record.resource, "title render target has no writable host view");
                continue;
            }
            self.targets.push(record.resource as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            rtvs.push(host.rtv(Some(texture), record.desc().as_ref()));
        }
        self.depth = 0;
        self.depth_state = DEPTH_WRITE;
        let dsv = crate::descriptor::dsv_record(depth).and_then(|record| {
            let texture = crate::resource::host_resource(record.resource)?;
            self.depth = record.resource as usize;
            self.depth_state = depth_state(texture, record.depth_desc().as_ref());
            if crate::resource::depth_and_unordered(record.resource) {
                crate::resource::DEPTH_UNORDERED[1].fetch_add(1, Ordering::Relaxed);
            }
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            Some(host.dsv(texture, record.depth_desc().as_ref()))
        });
        // SAFETY: an open list; the views were just made.
        unsafe {
            list.list.OMSetRenderTargets(
                rtvs.len() as u32,
                (!rtvs.is_empty()).then_some(rtvs.as_ptr()),
                false,
                dsv.as_ref().map(std::ptr::from_ref),
            )
        };
    }

    /// Viewports, scissors, the blend factor and the stencil reference: set
    /// on the host list at once, and kept for [`State::replay`].
    pub(crate) fn set_viewports(&mut self, list: &HostList, viewports: &[D3D12_VIEWPORT]) {
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        crate::draw::viewports(list, viewports);
    }

    pub(crate) fn set_scissors(&mut self, list: &HostList, rects: &[RECT]) {
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
        if scissor_test() {
            // The experiment: every rectangle the title sets is widened to
            // the largest target there is, so nothing is cut by one. What
            // the listing shows (`op_text`) stays the title's own.
            let full = RECT {
                left: 0,
                top: 0,
                right: 16384,
                bottom: 16384,
            };
            crate::draw::scissors(list, &vec![full; rects.len()]);
            return;
        }
        crate::draw::scissors(list, rects);
    }

    pub(crate) fn set_blend_factor(&mut self, list: &HostList, factor: Option<&[f32; 4]>) {
        self.blend = factor.copied();
        crate::draw::blend_factor(list, factor);
    }

    pub(crate) fn set_stencil_ref(&mut self, list: &HostList, reference: u32) {
        self.stencil = Some(reference);
        crate::draw::stencil_ref(list, reference);
    }

    pub(crate) fn set_depth_bounds(&mut self, list: &HostList, min: f32, max: f32) {
        self.depth_bounds = Some([min, max]);
        crate::draw::depth_bounds(list, min, max);
    }

    /// `list` is a new host list that continues the title's list (it was
    /// cut at a wait for a memory value, `crate::list::cut`): a new host
    /// list has nothing set, so what the title set so far is set again.
    /// The pipeline, the root signatures and the heaps are set by the next
    /// draw or dispatch (`bind`, which is told here that the host list has
    /// none); root arguments, vertex and index buffers are set by every
    /// draw anyway. The dynamic descriptor slots and the tables made in
    /// them stay: the parts before the cut have not run yet, and they are
    /// given back when the title's list is reset.
    /// shortcut: the render target views are made again from the handles'
    /// descriptors as they are now, not as they were when the title set
    /// the targets (a descriptor rewritten in between names another view).
    pub(crate) fn replay(&mut self, list: &HostList) {
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        if self.topology_set {
            self.set_topology(list, self.topology);
        }
        if self.targets_set {
            let handles = std::mem::take(&mut self.target_handles);
            self.set_targets(list, &handles, self.depth_handle);
        }
        if !self.viewports.is_empty() {
            crate::draw::viewports(list, &self.viewports);
        }
        if !self.scissors.is_empty() {
            let rects = std::mem::take(&mut self.scissors);
            self.set_scissors(list, &rects);
        }
        if let Some(factor) = self.blend {
            crate::draw::blend_factor(list, Some(&factor));
        }
        if let Some(reference) = self.stencil {
            crate::draw::stencil_ref(list, reference);
        }
        if let Some([min, max]) = self.depth_bounds {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// The user-data value of a root argument, as translated shaders read
    /// it: a table's byte offset in its heap, a constant's value.
    fn user_value(&self, compute: bool, slot: u8, root: RootType, dword: u32) -> u32 {
        match (self.roots_ref(compute).get(usize::from(slot)), root) {
            (Some(Root::Table(handle)), RootType::Table) => match self.heap_of(*handle) {
                Some(heap) => (handle - heap.start) as u32,
                None => {
                    once!(
                        handle = format_args!("{handle:#x}"),
                        "descriptor table outside the bound heaps"
                    );
                    0
                }
            },
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "a shader reads a root argument the title did not set"
                );
                0
            }
        }
    }

    /// A user-data dword the host computes for a translated shader
    /// (`victory_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use victory_shader::emit::{
            USER_GROUP_BASE, USER_MEMORY_BASE, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
        };
        // Set between the parts of a large dispatch (`group_base`).
        if kind == USER_GROUP_BASE {
            return 0;
        }
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        if kind == USER_VIEW_BIAS {
            // The view begins on 16 bytes of the copy the address finds
            // (`root_uav`, `root_srv_table`).
            // shortcut: found again here, not taken from the list's slot.
            return match self.roots_ref(compute).get(usize::from(slot)) {
                Some(&Root::View(address)) => crate::shadow::find(address, 1).map_or(0, |s| {
                    // SAFETY: a live buffer.
                    let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                    ((s.gpu(address) - base) & 15) as u32
                }),
                _ => 0,
            };
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(kind, "a shader reads a host value this build does not know");
            return 0;
        }
        // The title address of the buffer view at that dword of the table.
        let address = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4)
                .and_then(|view| crate::descriptor::host::view_address(&view))
                .unwrap_or(0),
            _ => 0,
        };
        if address == 0 {
            once!(
                slot,
                dword,
                "a shader takes the address of a buffer view that is not there: it reads 0"
            );
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    /// For a shader that reads title memory by address
    /// ([`crate::memory`]): its directory, fault notes and view slots,
    /// with the pages of the root views the list has set made ready.
    fn memory_ready(
        &self,
        list: &HostList,
        compute: bool,
        writes: bool,
    ) -> Option<crate::memory::Ready> {
        let heap = match self.heaps[0] {
            0 => None,
            h => crate::descriptor::heap(h as This).host(),
        }?;
        let (mut addresses, mut constants) = (Vec::new(), Vec::new());
        for root in self.roots_ref(compute) {
            match root {
                Root::View(address) => addresses.push(*address),
                Root::Constants(values) => constants.extend_from_slice(values),
                _ => {}
            }
        }
        crate::memory::ready(list, heap, &addresses, &constants, writes)
    }

    /// The bound heap holding `handle`.
    fn heap_of(&self, handle: u64) -> Option<&'static crate::descriptor::Heap> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| h.index(handle).is_some())
    }

    /// Brings the host list up to date for a draw; false if the draw cannot
    /// run on the host.
    fn prepare(&mut self, list: &HostList, indexed: bool) -> bool {
        self.prepare_for(list, indexed, false)
    }

    /// As [`State::prepare`], for draws (`mesh` false) or mesh dispatches.
    fn prepare_for(&mut self, list: &HostList, indexed: bool, mesh: bool) -> bool {
        #[cfg(windows)]
        if crate::pipeline::is_skipped(self.pipeline as This) {
            return false;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        if p.compute || (p.mesh != mesh && !(p.fallback.is_some() && !mesh)) {
            once!(
                mesh,
                "a draw or mesh dispatch with another kind of pipeline"
            );
            return false;
        }
        if p.rects && self.topology != RECTANGLES {
            // Its geometry stage would turn each triangle into a rectangle.
            once!("a rectangle pipeline drawn with another topology");
        }
        if !self.bind(list, p, false) {
            return false;
        }
        let l = &list.list;
        // Vertex buffers the input layout reads.
        let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); 32];
        let mut count = 0;
        for (slot, (view, &v)) in views.iter_mut().zip(&self.vertex).enumerate() {
            if p.slots & 1 << slot == 0 {
                continue;
            }
            count = slot + 1;
            if v.address == 0 || v.size == 0 {
                continue;
            }
            let Some(shadow) = crate::shadow::find_any(v.address, u64::from(v.size)) else {
                continue;
            };
            shadow.refresh(list, v.address, u64::from(v.size));
            // After `bind`: a shader may have written the buffer before.
            list.buffer_state(&shadow.buffer, crate::host::BUFFER_READ);
            *view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: shadow.gpu(v.address),
                SizeInBytes: v.size,
                StrideInBytes: v.stride,
            };
        }
        // SAFETY: an open list; the views name live host buffers.
        unsafe {
            if count > 0 {
                l.IASetVertexBuffers(0, Some(&views[..count]));
            }
        }
        if indexed {
            let v = self.index;
            let Some(shadow) = crate::shadow::find_any(v.address, u64::from(v.size)) else {
                return false;
            };
            shadow.refresh(list, v.address, u64::from(v.size));
            list.buffer_state(&shadow.buffer, crate::host::BUFFER_READ);
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: shadow.gpu(v.address),
                SizeInBytes: v.size,
                Format: DXGI_FORMAT(v.format as i32),
            };
            // SAFETY: an open list; the view names a live host buffer.
            unsafe { l.IASetIndexBuffer(Some(&view)) };
        }
        const RENDER_TARGET: u32 = 0x4;
        for &t in &self.targets {
            crate::list::ensure_state(list, t as This, RENDER_TARGET);
        }
        if self.depth != 0 {
            // A depth texture shaders also write: what they wrote, first.
            list.twin_use(self.depth as This, false, true);
            // A view that writes neither plane keeps the texture readable:
            // the depth read state, together with the shader read states
            // if this draw's shaders read the same texture (the write state
            // put it out of the state those views need, and a move to it
            // and back for every such draw).
            let state = if self.depth_state == DEPTH_READ {
                let (tested, read) = TESTED_DEPTH.get();
                if read && tested == self.depth {
                    DEPTH_READ | SHADER_RESOURCE
                } else {
                    DEPTH_READ
                }
            } else {
                DEPTH_WRITE
            };
            crate::list::ensure_state(list, self.depth as This, state);
        }
        true
    }

    /// A descriptor a shader reads through a table: its host slot made if
    /// it changed, constant data copied, textures made readable.
    /// What draws and dispatches share: heaps, our root signature, the
    /// pipeline, and per stage the user data, root views and the
    /// descriptors its tables hold.
    /// False if the draw or dispatch must not run: a root SRV it reads
    /// could not be given a view.
    pub(crate) fn bind(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        list.begin_command();
        let l = &list.list;
        // Heaps first: a root signature with directly indexed heaps must be
        // set after them.
        if self.host_heaps != self.heaps {
            let heaps: Vec<Option<ID3D12DescriptorHeap>> = self
                .heaps
                .iter()
                .filter(|&&h| h != 0)
                .filter_map(|&h| crate::descriptor::heap(h as This).host())
                .map(|h| Some(h.heap.clone()))
                .collect();
            heaps.iter().flatten().for_each(|h| list.keep(h));
            // SAFETY: an open list and shader-visible heaps.
            unsafe { l.SetDescriptorHeaps(&heaps) };
            self.host_heaps = self.heaps;
            self.host_roots = [0; 2];
        }
        if !compute
            && texture_preload()
            && let Some(heap) = self.view_heap()
            && let Some(host) = heap.host()
            && host.claim_texture_preload(crate::frame::current())
        {
            self.heap_textures(list, heap, host, true);
        }
        // The depth target a draw only tests, for the views of it that the
        // draw's shaders read (`readable`).
        let tested = if !compute && self.depth_state == DEPTH_READ {
            self.depth
        } else {
            0
        };
        TESTED_DEPTH.set((tested, false));
        let root = p.root.as_raw() as usize;
        if self.host_roots[usize::from(compute)] != root {
            // SAFETY: an open list and a live root signature.
            unsafe {
                if compute {
                    l.SetComputeRootSignature(&p.root);
                } else {
                    l.SetGraphicsRootSignature(&p.root);
                }
            }
            self.host_roots[usize::from(compute)] = root;
        }
        // By host object: a title pipeline released and another made at its
        // address is another host pipeline (the list keeps the old one).
        let pipeline = bind_pipeline(
            &p.pso,
            p.fallback.as_ref().map(|fallback| &fallback.compute),
            compute,
        );
        if self.host_pipeline != pipeline.as_raw() as usize {
            // SAFETY: an open list and a live pipeline.
            unsafe { l.SetPipelineState(pipeline) };
            self.host_pipeline = pipeline.as_raw() as usize;
            list.used_pipeline(&p.name);
            // The title may release the pipeline before it submits the list.
            list.keep(pipeline);
            list.keep(&p.root);
        }
        for stage in &p.stages {
            // The fallback draw's vertex shader reads only the generated
            // scratch records, bound separately by the draw path.
            if !binds_title_stage(p.fallback.is_some(), compute, stage.shader.stage) {
                continue;
            }
            let t = stage.translated();
            STORES.set(t.stores);
            let made = self.tables(list, &t.used, &t.host.root_indexed_views, compute);
            STORES.set(true);
            if compute && stage.shader.ambient.is_some() {
                self.ambient_tables.clear();
                self.ambient_tables.extend(made.iter().copied());
            }
            if made.iter().any(|m| m.1 == u32::MAX) {
                once!("a draw whose descriptor table found no free slots is dropped");
                return false;
            }
            // What the shader stores through root views and raw addresses is
            // copied back into title memory afterwards.
            let writes = (t.stores || !write_skip())
                && !crate::pipeline::builder_quarantined(self.pipeline as This);
            // Title memory by address: what the shader finds it by.
            let memory = if t
                .host
                .root_srvs
                .contains(&victory_shader::emit::SLOT_MEMORY)
            {
                let raw_writes = writes && (t.raw_stores || !write_skip());
                let Some(ready) = self.memory_ready(list, compute, raw_writes) else {
                    once!(
                        "a shader that reads title memory by address without a view heap to hold its views: the draw is dropped"
                    );
                    return false;
                };
                Some(ready)
            } else {
                None
            };
            if let Some((param, dwords)) = stage.user_data {
                let mut values = vec![0u32; dwords as usize];
                for u in &t.host.user_data {
                    if let RootType::Other(kind) = u.root {
                        values[u.index as usize] =
                            self.host_word(compute, kind, u.slot, u.dword, memory.as_ref());
                        continue;
                    }
                    let fresh = made
                        .iter()
                        .find(|m| m.0 == u.slot && u.root == RootType::Table);
                    values[u.index as usize] = match fresh {
                        Some(&(_, offset)) => offset,
                        None => self.user_value(compute, u.slot, u.root, u.dword),
                    };
                }
                #[cfg(feature = "diagnostics")]
                if !compute
                    && crate::material_trace::enabled()
                    && let Some(u) = t
                        .host
                        .user_data
                        .iter()
                        .find(|u| u.index == 14 && u.root == RootType::Constants)
                    && t.host
                        .user_data
                        .iter()
                        .any(|u| u.index == 8 && u.root == RootType::Table && u.slot == 0)
                    && let Some(&Root::Table(table)) = self.roots_ref(compute).first()
                    && let Some(heap) = self.heap_of(table)
                    && !heap.samplers()
                    && values.get(8).copied().map(u64::from) == table.checked_sub(heap.start)
                {
                    crate::material_trace::record(
                        list,
                        heap,
                        table,
                        self.user_value(compute, u.slot, u.root, u.dword),
                        &stage.shader.hash,
                    );
                }
                // SAFETY: an open list; `values` covers the parameter.
                unsafe {
                    if compute {
                        l.SetComputeRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                    } else {
                        l.SetGraphicsRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                    }
                }
            }
            for (views, srv) in [(&stage.root_cbvs, false), (&stage.root_srvs, true)] {
                for &(slot, param) in views {
                    if srv && slot == victory_shader::emit::SLOT_MEMORY {
                        // Ours: the directory of title memory by address.
                        if let Some(m) = &memory {
                            // SAFETY: an open list; the directory lives as
                            // long as the process and the list holds it.
                            unsafe {
                                if compute {
                                    l.SetComputeRootShaderResourceView(param, m.directory);
                                } else {
                                    l.SetGraphicsRootShaderResourceView(param, m.directory);
                                }
                            }
                        }
                        continue;
                    }
                    if srv && slot == victory_shader::emit::SLOT_STRIDES {
                        // Ours, not the title's: the shader picks buffers
                        // from the view heap by an index it computes.
                        match self.heap_buffers(list) {
                            // SAFETY: an open list; the table lives as long
                            // as the heap the list holds.
                            Some(gpu) => unsafe {
                                if compute {
                                    l.SetComputeRootShaderResourceView(param, gpu);
                                } else {
                                    l.SetGraphicsRootShaderResourceView(param, gpu);
                                }
                            },
                            None => {
                                once!("a shader picks buffers from a view heap that is not set")
                            }
                        }
                        continue;
                    }
                    let tabled = srv && crate::pipeline::host::bounded_root_srvs();
                    let Some(&Root::View(address)) = self.roots_ref(compute).get(usize::from(slot))
                    else {
                        once!(slot, "a shader reads a root view the title did not set");
                        // A table left unset is undefined: a null view.
                        if tabled && !self.root_srv_table(list, None, param, compute, false) {
                            return false;
                        }
                        continue;
                    };
                    // The shader adds the bytes a raw view begins early by.
                    let biased = srv
                        && t.host.user_data.iter().any(|u| {
                            u.slot == slot
                                && u.root == RootType::Other(victory_shader::emit::USER_VIEW_BIAS)
                        });
                    if tabled {
                        if !self.root_srv_table(list, Some(address), param, compute, biased) {
                            return false;
                        }
                        continue;
                    }
                    let Some(mut gpu) = root_view(list, address, srv) else {
                        continue;
                    };
                    if biased {
                        gpu -= u64::from(self.host_word(
                            compute,
                            victory_shader::emit::USER_VIEW_BIAS,
                            slot,
                            0,
                            None,
                        ));
                    }
                    // SAFETY: an open list; the address is in live memory.
                    unsafe {
                        match (compute, srv) {
                            (false, false) => l.SetGraphicsRootConstantBufferView(param, gpu),
                            (false, true) => l.SetGraphicsRootShaderResourceView(param, gpu),
                            (true, false) => l.SetComputeRootConstantBufferView(param, gpu),
                            (true, true) => l.SetComputeRootShaderResourceView(param, gpu),
                        }
                    }
                }
            }
            for &(slot, param) in &stage.root_uavs {
                if slot == victory_shader::emit::SLOT_FAULTS {
                    // Ours: where shaders note the pages they found empty.
                    if let Some(m) = &memory {
                        // SAFETY: an open list; the buffer lives as long as
                        // the process and the list holds it.
                        unsafe {
                            if compute {
                                l.SetComputeRootUnorderedAccessView(param, m.faults);
                            } else {
                                l.SetGraphicsRootUnorderedAccessView(param, m.faults);
                            }
                        }
                    }
                    continue;
                }
                let address = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(address)) => Some(address),
                    _ => {
                        once!(
                            slot,
                            "a shader writes through a root view the title did not set"
                        );
                        None
                    }
                };
                if !self.root_uav(list, address, param, compute, writes) {
                    return false;
                }
            }
        }
        // Depth textures it writes through unordered access: their colour
        // twins hold what they lack from here on.
        list.twins_written();
        true
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes), or as a root descriptor with
    /// `VICTORY_ROOT_SRV_DIRECT=1` (the dispatch is dropped then if there
    /// is nothing to bind). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer
    /// (`VICTORY_ROOT_UAV_MB` sets a limit for all three).
    fn root_uav(
        &mut self,
        list: &HostList,
        address: Option<u64>,
        param: u32,
        compute: bool,
        writes: bool,
    ) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let limit = *LIMIT.get_or_init(|| {
            std::env::var("VICTORY_ROOT_UAV_MB")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .map_or(u64::MAX, |mb| mb << 20)
        });
        let find = |a: u64| {
            let s = crate::shadow::find(a, 1)?;
            // SAFETY: a live buffer.
            let flags = unsafe { s.buffer.GetDesc() }.Flags;
            if flags.0 & UNORDERED == 0 {
                once!("a root UAV of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s)
        };
        let ready = |a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a).min(limit);
            s.refresh(list, a, len);
            // Bound for unordered access, written or not.
            list.buffer_state(&s.buffer, crate::host::BUFFER_WRITE);
            if writes {
                s.gpu_writes(list, a, len);
            }
        };
        if !crate::pipeline::host::bounded_root_srvs() {
            let Some((a, s)) = address.and_then(|a| Some((a, find(a)?))) else {
                once!("a root UAV with nothing to bind: the draw is dropped");
                return false;
            };
            ready(a, &s);
            // From the 16 bytes below: the shader adds the rest.
            // SAFETY: a live buffer.
            let base = unsafe { s.buffer.GetGPUVirtualAddress() };
            let gpu = base + ((s.gpu(a) - base) & !15);
            // SAFETY: an open list; the address is in a live buffer.
            unsafe {
                if compute {
                    list.list.SetComputeRootUnorderedAccessView(param, gpu);
                } else {
                    list.list.SetGraphicsRootUnorderedAccessView(param, gpu);
                }
            }
            return true;
        }
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("a root UAV without a bound view heap: the draw is dropped");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0));
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    // SAFETY: a live buffer.
                    let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                    let offset = s.gpu(*a) - base;
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`victory_shader::emit::USER_VIEW_BIAS`). (An address
                    // not on 16 bytes got a null view at first: the
                    // builder's counters are at such addresses.)
                    let bias = offset & 15;
                    host.raw_uav_at(
                        index,
                        &s.buffer,
                        offset - bias,
                        s.left(*a).min(limit) + bias,
                    );
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                }
                self.root_uav_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                (index, shadow)
            }
        };
        if let Some((a, s)) = &shadow {
            ready(*a, s);
        }
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe {
            if compute {
                list.list.SetComputeRootDescriptorTable(param, handle);
            } else {
                list.list.SetGraphicsRootDescriptorTable(param, handle);
            }
        }
        true
    }

    /// Binds a root SRV as a one-view table
    /// ([`crate::pipeline::host::bounded_root_srvs`]): a raw view of the
    /// title buffer's host copy from `address` to the copy's end, or a null
    /// view (no address, no host copy, or an address not on 16 bytes). One
    /// dynamic slot per address per list, given back with the list's
    /// others. False if no slot could be had or no view heap is bound.
    fn root_srv_table(
        &mut self,
        list: &HostList,
        address: Option<u64>,
        param: u32,
        compute: bool,
        biased: bool,
    ) -> bool {
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("a root SRV without a bound view heap: the draw is dropped");
            return false;
        };
        // A view that begins early is another view than one that does not
        // (title addresses stay below bit 63).
        let key = (
            std::ptr::from_ref(heap) as usize,
            address.unwrap_or(0) | u64::from(biased) << 63,
        );
        let (index, shadow) = match self.root_srv_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| crate::shadow::find(a, 1).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                self.dynamic.push((key.0, index, 1));
                self.root_srv_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                match &shadow {
                    Some((a, s)) => {
                        // SAFETY: a live buffer.
                        let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                        let offset = s.gpu(*a) - base;
                        if biased {
                            // From the 16 bytes below; the shader adds the
                            // rest (`victory_shader::emit::USER_VIEW_BIAS`).
                            let bias = offset & 15;
                            host.raw_at(index, &s.buffer, offset - bias, s.left(*a) + bias);
                        } else if offset.is_multiple_of(16) {
                            host.raw_at(index, &s.buffer, offset, s.left(*a));
                        } else {
                            // Raw views start on 16 bytes; one from the
                            // aligned start would shift every read.
                            once!(
                                address = format_args!("{a:#x}"),
                                "a root SRV not on 16 bytes reads zeros"
                            );
                            host.null_raw_at(index);
                        }
                    }
                    None => host.null_raw_at(index),
                }
                (index, shadow)
            }
        };
        // As for root descriptors (`root_view`): all that is left of the
        // buffer is brought up to date. The first 1 MiB only left what lay
        // past it stale (most mesh vertex streams reach further).
        if let Some((a, s)) = &shadow {
            s.refresh(list, *a, s.left(*a));
            list.buffer_state(&s.buffer, crate::host::BUFFER_READ);
        }
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe {
            if compute {
                list.list.SetComputeRootDescriptorTable(param, handle);
            } else {
                list.list.SetGraphicsRootDescriptorTable(param, handle);
            }
        }
        true
    }

    /// For a shader that picks buffers from the view heap by an index it
    /// computes (SM 6.6 dynamic resources): the GPU address of the heap's
    /// table of element strides, with every buffer view of the heap given
    /// its host slot and its memory brought up to date when `list` is
    /// submitted. Tables tell us which views a draw reads; nothing tells
    /// us which of the heap's a computed index names, so all of them are
    /// made ready, once per list.
    /// shortcut: the buffers are read, not written: what such a shader
    /// writes through a picked unordered access view stays in the host
    /// copy. A list refreshes them where it first runs such a shader;
    /// title writes recorded later in the same list are not seen.
    fn heap_buffers(&self, list: &HostList) -> Option<u64> {
        let heap = self.view_heap()?;
        let host = heap.host()?;
        let gpu = host.strides_gpu()?;
        let buffer = host.strides_buffer()?;
        if !list.first_use(buffer.as_raw() as usize) {
            return Some(gpu);
        }
        list.keep(buffer);
        // The pass itself once per heap per frame: per list it ran up to 51 times a
        // frame over 81,000 views and 4,100 host copies, 18 s of every
        // frame (2026-11-24, run 11).
        // shortcut: what the title writes into such buffers between lists
        // of one frame is seen a frame late.
        let frame = crate::frame::current();
        if host.buffer_frame.swap(frame, Ordering::Relaxed) == frame {
            return Some(gpu);
        }
        let started = std::time::Instant::now();
        // Per host heap: the host copy and range each slot's buffer view
        // reads, kept from pass to pass. Only the slots written since the
        // last pass are looked at again (83,000 slots a pass otherwise, 0.1 s
        // at best); all of them every 16 passes, because a view of a
        // released resource goes stale without a write, and a slot written
        // before its memory had a host copy is only made then.
        let mut sweep = host.buffer_sweep.lock().unwrap_or_else(|e| e.into_inner());
        let changed = host.buffer_changes();
        let slots = if sweep.passes.is_multiple_of(16) {
            sweep.clear();
            host.buffer_slots()
        } else {
            changed
        };
        sweep.passes += 1;
        // Whether the device was there before the pass: a view that removes
        // it is named below.
        static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let mut alive =
            !GONE.load(Ordering::Relaxed) && crate::descriptor::host::device_removed().is_none();
        for (n, &index) in slots.iter().enumerate() {
            let Some(handle) = heap.handle(index) else {
                sweep.remove(index);
                continue;
            };
            let binding = host.mirror_indexed_buffer(index, handle);
            // Every 64 views while the device lives (a cheap query).
            if alive
                && n % 64 == 63
                && let Some(why) = crate::descriptor::host::device_removed()
            {
                alive = false;
                GONE.store(true, Ordering::Relaxed);
                let last: Vec<String> = slots[n - 63..=n]
                    .iter()
                    .filter_map(|&i| {
                        crate::descriptor::view(heap.handle(i)?).map(|v| format!("{i}: {v:?}"))
                    })
                    .map(|s| s.chars().take(200).collect())
                    .collect();
                tracing::error!(
                    why,
                    slot = index,
                    "the host device went while buffer views of the heap were made; one of: {last:#?}"
                );
                crate::host::log_removal_context();
            }
            let Some((shadow, address, len)) = binding else {
                sweep.remove(index);
                continue;
            };
            #[cfg(feature = "diagnostics")]
            if host.shows(index, &shadow.buffer) == Some(false) {
                HEAP_VIEWS_ELSEWHERE.fetch_add(1, Ordering::Relaxed);
            }
            sweep.set(index, shadow.id(), shadow, (address, address + len));
        }
        let views = sweep.len() as u32;
        let spans = sweep.spans();
        drop(sweep);
        let bytes: u64 = spans.iter().map(|s| s.2 - s.1).sum();
        // Memory that is not write-watched is copied whole by every refresh.
        // It was once refreshed only every 120 frames (unmapped pages read
        // one by one cost 14 GB a frame in run 11, before they were
        // remembered): streamed geometry then drew from stale buffers, and
        // the garbage ended runs (the card stopped answering 14-90 frames
        // into the opening cutscene; with every frame it ran on). The pass
        // costs some 30 ms a frame this way.
        static WHOLE: std::sync::Mutex<Option<std::collections::HashMap<usize, u64>>> =
            std::sync::Mutex::new(None);
        let mut whole = WHOLE.lock().unwrap_or_else(|e| e.into_inner());
        let whole = whole.get_or_insert_with(Default::default);
        for (shadow, from, to) in &spans {
            if shadow.unwatched() {
                // By the copy's number: a copy made where one let go was
                // (`shadow::let_go_idle`) has never been refreshed.
                let key = shadow.id() as usize;
                // `VICTORY_UNWATCHED_FRAMES` sets the interval (1: every frame).
                static EVERY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
                let every = *EVERY.get_or_init(|| {
                    std::env::var("VICTORY_UNWATCHED_FRAMES")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1)
                });
                match whole.get(&key) {
                    Some(&last) if frame < last + every => continue,
                    _ => {
                        whole.insert(key, frame);
                    }
                }
            }
            shadow.refresh(list, *from, to - from);
        }
        self.heap_textures(list, heap, host, false);
        HEAP_BUFFER_PASSES.fetch_add(1, Ordering::Relaxed);
        HEAP_BUFFER_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        static LOGGED: AtomicU64 = AtomicU64::new(0);
        // The first pass and every growth of the set by half.
        let seen = LOGGED.load(Ordering::Relaxed);
        if u64::from(views) > seen + seen / 2 {
            LOGGED.store(u64::from(views), Ordering::Relaxed);
            tracing::info!(
                slots = slots.len(),
                views,
                copies = spans.len(),
                mb = bytes >> 20,
                ms = started.elapsed().as_millis(),
                "buffer views of the heap made ready for shaders that pick them by index"
            );
        }
        Some(gpu)
    }

    fn view_heap(&self) -> Option<&crate::descriptor::Heap> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())
    }

    /// The texture side of [`State::heap_buffers`]: textures the title fills
    /// itself (streamed pages, layout-library copies) whose views sit in the
    /// view heap are created (placed textures have no host texture until
    /// something reads them) and uploaded, as a table read would do, for
    /// shaders that pick them by a computed index. Within a budget of bytes
    /// per frame and in all; the rest waits for later lists and frames.
    /// The most recently written slots first (`TextureQueue::due`); slots
    /// draws read through tables are not in the queue.
    /// shortcut: uploaded once, and again only when the title rewrites the
    /// slot. A placed texture not all mapped yet is uploaded with what is
    /// there and looked at again (1, 2, 4, ... frames later, at most about
    /// a second): uploaded again when more of it is mapped. Pages mapped
    /// in place of others, and contents changed with no descriptor write,
    /// are missed (hook the page-mapping events for those).
    /// `VICTORY_HEAP_TEXTURES=0` turns it off.
    fn heap_textures(
        &self,
        list: &HostList,
        heap: &crate::descriptor::Heap,
        host: &crate::descriptor::host::HostHeap,
        preload: bool,
    ) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var_os("VICTORY_HEAP_TEXTURES").is_none_or(|v| v != "0")) {
            return;
        }
        /// Bytes of texture memory staged per frame.
        // `VICTORY_TEXTURE_STAGE_MB` (or `VICTORY_TEXTURE_QUEUE_MB`) sets it, 1024 by
        // default: at 3-4 fps the fork's 192 left thousands of textures waiting for minutes.
        static PER_FRAME_MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let per_frame: u64 = *PER_FRAME_MB.get_or_init(|| {
            ["VICTORY_TEXTURE_STAGE_MB", "VICTORY_TEXTURE_QUEUE_MB"]
                .iter()
                .find_map(|k| std::env::var(k).ok().and_then(|v| v.trim().parse().ok()))
                .unwrap_or(1024)
        }) << 20;
        static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
        static SPENT: AtomicU64 = AtomicU64::new(0);
        let frame = crate::frame::current();
        if FRAME.swap(frame, Ordering::Relaxed) != frame {
            SPENT.store(0, Ordering::Relaxed);
        }
        // No more of them are made while the card has no room
        // (`resource::room`): by what is alive now, not by what was ever
        // staged (4 GB in all, after which later textures stayed empty for
        // the run). The ones nothing names any more are let go, which
        // makes room again: so the slots are still looked at (the pass
        // returned here, and a slot whose texture had been streamed out
        // kept its host copy for as long as the card was full).
        let room = crate::resource::room();
        if preload && !room {
            return;
        }
        if !room {
            HEAP_TEXTURES_FULL.fetch_add(1, Ordering::Relaxed);
            once!("textures picked by index: the card has no room for more; they wait");
        }
        let mut refused = 0;
        // Slots whose texture's memory the runtime mapped, unmapped or
        // wrote since the last pass are due again.
        if !preload {
            host.texture_slots_remapped(frame);
            #[cfg(feature = "diagnostics")]
            crate::material_trace::report(heap, host, frame);
            host.texture_sweep(heap, frame);
        }
        let selection_started = std::time::Instant::now();
        let (due, census) = host.texture_slots_due(frame, if preload { 32 } else { 4096 });
        HEAP_TEXTURES_WAITING.store(census[0], Ordering::Relaxed);
        for (count, now) in HEAP_TEXTURES_QUEUE.iter().zip(census) {
            count.store(now, Ordering::Relaxed);
        }
        // The frames in about four seconds, between 16 and 256: how long a
        // slot with nothing to upload waits at most for its next look. In
        // frames alone it was 120: four minutes at the opening cutscene's
        // half a frame per second, while the title streams by the clock.
        // (About a second before the runtime told of the memory it maps:
        // the looks are now only for what that does not tell.)
        static PASSED: AtomicU64 = AtomicU64::new(0);
        let now = crate::host::now_ms();
        let took = if preload {
            33
        } else {
            now.saturating_sub(PASSED.swap(now, Ordering::Relaxed))
                .max(1)
        };
        let most = (4000 / took).clamp(16, 256);
        // What a table entry of a texture a shader samples says.
        let sampled = UsedResource {
            kind: ResourceType::Srv,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 8,
            user_data: 0,
            slot: 0,
        };
        // Also within a time per pass: the pass runs on a thread that
        // records the frame, and making and staging 192 MB of textures took
        // 1.6-2.2 s of each of the world's first twenty frames (run 20).
        // The rest waits for the next frames, as it does past the bytes.
        static SPAN_MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let span = std::time::Duration::from_millis(*SPAN_MS.get_or_init(|| {
            ["VICTORY_TEXTURE_STAGE_MS", "VICTORY_TEXTURE_QUEUE_MS"]
                .iter()
                .find_map(|k| std::env::var(k).ok().and_then(|v| v.trim().parse().ok()))
                .unwrap_or(1000)
        }));
        // A backlog (a scene's first minutes: 22,000 slots due) may get three times the
        // bytes and the time until it drains: `VICTORY_TEXTURE_CATCHUP=1` (off by default
        // here, the 1024 MB / 1000 ms budget being already above the fork's tripled one).
        static CATCHUP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let catchup = *CATCHUP
            .get_or_init(|| std::env::var_os("VICTORY_TEXTURE_CATCHUP").is_some_and(|v| v != "0"));
        let (per_frame, span) = if catchup && due.len() >= 1024 {
            (per_frame * 3, span * 3)
        } else {
            (per_frame, span)
        };
        let (per_frame, span) = if preload {
            (
                per_frame.min(8 << 20),
                span.min(std::time::Duration::from_millis(2)),
            )
        } else {
            (per_frame, span)
        };
        let (per_frame, span) = if preload {
            (per_frame, span)
        } else {
            let (bytes, millis) = crate::texture::admission_budget(
                per_frame,
                span.as_millis().min(u128::from(u64::MAX)) as u64,
                crate::host::available_physical_ram(),
                crate::texture::live_staging_bytes(),
            );
            (bytes, span.min(std::time::Duration::from_millis(millis)))
        };
        let began = if preload {
            selection_started
        } else {
            std::time::Instant::now()
        };
        for (index, write) in due {
            if SPENT.load(Ordering::Relaxed) >= per_frame || began.elapsed() > span {
                break;
            }
            let candidate = heap.handle(index).and_then(crate::descriptor::view);
            if preload
                && !matches!(&candidate, Some(View::Placed(false, resource, _))
                    if resource[0] != 1
                        && crate::resource::placed_bytes_from(resource, 0)
                            .is_some_and(|bytes| bytes <= per_frame.saturating_sub(SPENT.load(Ordering::Relaxed))))
            {
                continue;
            }
            // A placed texture whose memory is not mapped (not streamed in
            // yet, or streamed out again: the heap keeps tens of thousands
            // of such views) gets no host texture; looked at again soon (a
            // title writes a texture's view before its pages are mapped,
            // and the pass runs early in a frame). One of which some is
            // mapped (a texture streaming in: its smaller mips lie at the
            // start of its memory and arrive first) is uploaded with what
            // is there, and again when more is. (It was uploaded again
            // every 120 frames, changed or not; and asked by its first
            // page alone, one whose first page is the one missing counted
            // as not there.)
            // A slot uploaded whole is looked at again a few times
            // (`RECHECK_FRAMES`): the title writes a texture's view, and
            // may fill the texture's memory itself only afterwards, with
            // no descriptor write and nothing from the runtime to tell of
            // it. The host copy then kept what the memory held at the
            // first look for the rest of the run. The look reads 48 KiB;
            // only a changed texture is uploaded again.
            // `VICTORY_HEAP_RECHECK=0`: uploaded once, as before.
            if let Some((at, len, print, looks, uploaded)) = host.texture_slot_checked(index) {
                if crate::texture::fingerprint(at, len) == print {
                    HEAP_TEXTURES_RECHECKED[0].fetch_add(1, Ordering::Relaxed);
                    match RECHECK_FRAMES.get(usize::from(looks) + 1) {
                        Some(wait) => host.texture_slot_recheck(
                            index,
                            write,
                            frame + wait,
                            (at, len),
                            print,
                            looks + 1,
                            uploaded,
                        ),
                        None => host.texture_slot_done(index, write, None),
                    }
                    continue;
                }
                let n = HEAP_TEXTURES_RECHECKED[1].fetch_add(1, Ordering::Relaxed);
                if n < 200 || n.is_multiple_of(1000) {
                    tracing::warn!(
                        slot = index,
                        address = format_args!("{at:#x}"),
                        bytes = len,
                        frames_after_upload = frame.saturating_sub(uploaded),
                        looks,
                        changed = n + 1,
                        "a texture picked by index changed after its upload with nothing to tell of it: uploaded again"
                    );
                }
            }
            let mut partly = None;
            if let Some(View::Placed(false, resource, desc)) = candidate {
                let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                // Of the mips the view shows: what lies behind them is
                // another texture's.
                let len = crate::resource::placed_bytes_from(
                    &resource,
                    crate::resource::first_mip(&desc),
                )
                .unwrap_or(1);
                let mapped = crate::texture::mapped_bytes(address as *const u8, len as usize);
                if mapped == 0 {
                    HEAP_TEXTURES_AWAY.fetch_add(1, Ordering::Relaxed);
                    // Streamed out: what the slot showed is let go.
                    host.texture_slot_gone(index);
                    host.texture_slot_later(index, write, frame, most);
                    continue;
                }
                if mapped < len {
                    if mapped <= host.texture_slot_mapped(index) {
                        HEAP_TEXTURES_PARTLY[0].fetch_add(1, Ordering::Relaxed);
                        host.texture_slot_later(index, write, frame, most);
                        continue;
                    }
                    if !crate::texture::committed(address as *const u8, 1) {
                        HEAP_TEXTURES_PARTLY[2].fetch_add(1, Ordering::Relaxed);
                    }
                    partly = Some(mapped);
                }
            }
            // A texture object the host renders to or writes holds the
            // host's own contents: nothing to bring up to date, and this
            // pass is no use of it (its host copy is made when something
            // uses it, and its slots then: `descriptor::make_waiting`).
            if let Some(View::Shader(object, _)) =
                heap.handle(index).and_then(crate::descriptor::view)
                && crate::resource::buffer_bytes(object as This).is_none()
                && !crate::resource::title_fills(object as This)
            {
                host.texture_slot_done(index, write, None);
                continue;
            }
            // From here on a host texture is made: not without room. The
            // slot stays due.
            if !room {
                refused += 1;
                if refused > 256 {
                    break;
                }
                continue;
            }
            let view = heap
                .handle(index)
                .and_then(|handle| host.mirror(index, handle, true));
            let placed = view
                .as_ref()
                .and_then(crate::descriptor::host::placed_texture);
            let resource = match placed.as_ref().or(view.as_ref()) {
                Some(&View::Shader(resource, _)) => resource as This,
                _ => {
                    host.texture_slot_done(index, write, None);
                    continue;
                }
            };
            let title_fills =
                crate::resource::host_resource(resource).is_some_and(crate::texture::title_written);
            if !title_fills {
                // a render target, a depth or unordered access texture: the host's own
                host.texture_slot_done(index, write, None);
                continue;
            }
            // A texture that has a staging buffer now is one draws read
            // through a table: they upload it, and check it at every
            // submission that samples it.
            let tabled = crate::texture::is_staged(resource);
            if tabled {
                crate::texture::upload_again(resource);
            }
            if let Some(view) = &view {
                readable(list, sampled.kind, view);
            }
            // A texture view the host refuses removes the device: name it.
            static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !GONE.load(Ordering::Relaxed)
                && let Some(why) = crate::descriptor::host::device_removed()
            {
                GONE.store(true, Ordering::Relaxed);
                let text: String = format!("{view:?}").chars().take(300).collect();
                tracing::error!(
                    why,
                    slot = index,
                    "the host device went while textures picked by index were made ready; last: {text}"
                );
                crate::host::log_removal_context();
                return;
            }
            let (bytes, whole) = crate::texture::staged(resource).unwrap_or((0, true));
            // Not all of it there: looked at again next frame, and from
            // then on as a slot with nothing new (a placed texture: until
            // more of it is mapped; a texture object at an address the
            // title mapped: again in 120 frames, as before).
            let again = match partly {
                Some(mapped) => Some((frame + 1, mapped)),
                None => (!whole).then_some((frame + 120, 0)),
            };
            if again.is_some() {
                HEAP_TEXTURES_PARTLY[1].fetch_add(1, Ordering::Relaxed);
            }
            if tabled {
                // Nothing was staged here, so nothing is counted or spent,
                // and the staging buffer stays: taking it away made the
                // next draw that reads the texture through a table stage,
                // detile and upload all of it once more.
                HEAP_TEXTURES_TABLED.fetch_add(1, Ordering::Relaxed);
                host.texture_slot_done(index, write, again);
                continue;
            }
            // Uploaded: the list holds the staging buffer until it has run;
            // a table read, or the next look at a texture not all mapped
            // yet, makes it anew. (Kept for those until now: every partly
            // streamed texture of the heap held a staging buffer of its full
            // size for good.)
            let memory = if again.is_none() && heap_recheck() {
                crate::texture::staged_memory(resource)
            } else {
                None
            };
            crate::texture::unstage(resource);
            SPENT.fetch_add(bytes, Ordering::Relaxed);
            HEAP_TEXTURE_BYTES.fetch_add(bytes, Ordering::Relaxed);
            HEAP_TEXTURES.fetch_add(1, Ordering::Relaxed);
            if preload && bytes != 0 {
                once!("recorded an early indexed texture upload (VICTORY_PRELOAD_TEXTURES=1)");
            }
            match memory {
                // Whole and uploaded: looked at again (see above).
                Some((at, len)) => {
                    let print = crate::texture::fingerprint(at, len);
                    host.texture_slot_recheck(
                        index,
                        write,
                        frame + RECHECK_FRAMES[0],
                        (at, len),
                        print,
                        0,
                        frame,
                    );
                }
                None => host.texture_slot_done(index, write, again),
            }
        }
    }

    /// For the frame listing, after a dropped dispatch's line: its group
    /// counts and the compute root arguments it was recorded with (root
    /// constants as hex dwords, root views with the title buffer they
    /// point into). A program that does not translate has no bindings to
    /// list; these say which memory it would have read and written (the
    /// ray-tracing structure builder passes its buffers this way).
    #[cfg(feature = "diagnostics")]
    fn list_dropped_roots(&self, groups: [u32; 3]) {
        crate::capture::op(0, || {
            use std::fmt::Write;
            let [x, y, z] = groups;
            let mut text = format!("  its roots ({x}x{y}x{z}):");
            for (slot, root) in self.compute.iter().enumerate() {
                match root {
                    Root::None => {}
                    Root::Table(a) => {
                        let _ = write!(text, " {slot}=table {a:#x}");
                    }
                    Root::Constants(v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..v.len().min(48)]);
                    }
                    Root::View(a) => {
                        let _ = write!(text, " {slot}=view {a:#x}");
                        match crate::shadow::extent(*a) {
                            Some((start, len)) => {
                                let _ = write!(text, " in buffer {start:#x}+{len:#x}");
                            }
                            None => text.push_str(" in no buffer"),
                        }
                    }
                }
            }
            text
        });
    }

    /// Runs a dispatch on the host.
    pub(crate) fn dispatch(&mut self, list: &HostList, x: u32, y: u32, z: u32) {
        // It may write the arguments a window holds clamped.
        self.window = None;
        #[cfg(windows)]
        if crate::pipeline::is_skipped(self.pipeline as This) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return;
        }
        // The ray-tracing structure builder's stages run all or none.
        if crate::pipeline::is_builder(self.pipeline as This) && !crate::pipeline::builder_runs() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_why(
                    "a stage of the ray-tracing structure builder, which is off".to_owned(),
                );
                self.list_dropped_roots([x, y, z]);
            }
            return;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            once!(
                pipeline = format_args!("{:#x}", self.pipeline),
                "a dispatch without a host pipeline dropped"
            );
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                self.list_dropped_roots([x, y, z]);
            }
            return;
        };
        if p.compute
            && p.stages
                .first()
                .is_some_and(|stage| gi_standin_skips(&stage.shader.hash))
        {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            once!("VICTORY_GI_STANDIN_SKIP=1: skipped a known ray-probe pass");
            return;
        }
        if !p.compute {
            once!("a dispatch with a graphics pipeline");
            return;
        }
        if !self.bind(list, p, true) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            // A stage of the structure builder that cannot be bound is a
            // dropped stage: the others stop too.
            if crate::pipeline::is_builder(self.pipeline as This) {
                crate::pipeline::builder_off("one of its dispatches could not be bound");
            }
            return;
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| self.op_text(format!("dispatch {x}x{y}x{z}"), true));
        match group_base(p) {
            Some((param, dword)) if x > crate::indirect::PART => {
                // More than the host runs in one dimension: in parts.
                // SAFETY: an open list with everything set; the parameter
                // and dword are the pipeline's.
                unsafe {
                    let mut base = 0;
                    while base < x {
                        list.list.SetComputeRoot32BitConstant(param, base, dword);
                        list.list
                            .Dispatch((x - base).min(crate::indirect::PART), y, z);
                        base += crate::indirect::PART;
                    }
                    list.list.SetComputeRoot32BitConstant(param, 0, dword);
                }
            }
            // SAFETY: an open list with everything set.
            _ => unsafe { list.list.Dispatch(x, y, z) },
        }
        if x != 0 && y != 0 && z != 0 {
            if let Some(role) = p.stages.first().and_then(|stage| stage.shader.ambient)
                && crate::ambient::on()
                && self.ambient(list, p, role)
            {
                self.host_pipeline = 0;
                self.host_roots[1] = 0;
            }
            self.gi_standin(list, p);
        }
        DISPATCHED.fetch_add(1, Ordering::Relaxed);
    }

    fn gi_standin(&mut self, list: &HostList, p: &HostPipeline) {
        let Some(color) = crate::ambient::gi_standin_color() else {
            return;
        };
        let Some(stage) = p
            .stages
            .first()
            .filter(|stage| is_gi_final_gather(&stage.shader.hash))
        else {
            return;
        };
        let outputs: Vec<_> =
            stage
                .translated()
                .used
                .iter()
                .filter(|used| {
                    used.kind == ResourceType::Uav
                        && used.root == RootType::Table
                        && used.dwords == 8
                        && matches!(used.lower_bound, 32 | 36)
                })
                .filter_map(|used| {
                    let Some(Root::Table(table)) = self.roots_ref(true).get(usize::from(used.slot))
                    else {
                        return None;
                    };
                    let handle = table.checked_add(u64::from(used.table_offset_dwords) * 4)?;
                    let View::Unordered(resource, _, Some(desc)) = crate::descriptor::view(handle)?
                    else {
                        return None;
                    };
                    (resource != 0 && desc[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32)
                        .then_some((resource as This, desc[0], desc))
                })
                .collect();
        for (resource, format, desc) in outputs {
            if !crate::ambient::compatible_gi_view(&desc) {
                continue;
            }
            let Some(copy) = crate::resource::host_copy(resource) else {
                continue;
            };
            crate::list::ensure_state(
                list,
                resource,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32,
            );
            match crate::ambient::record_gi_standin(list, &copy.texture, format, color) {
                Ok(true) => {
                    self.host_heaps = [usize::MAX; 2];
                    once!(format, "GI stand-in cleared a final-gather output");
                }
                Ok(false) => {}
                Err(error) => once!(%error, "GI stand-in could not clear a final-gather output"),
            }
        }
    }

    fn ambient(&self, list: &HostList, p: &HostPipeline, role: crate::ambient::Role) -> bool {
        use crate::ambient::{AIR, DEPTH, LIGHT, MISS_DEPTH, MISS_LIGHT, RADIANCE, Role, Views};
        let Some(t) = p.stages.first().map(|stage| stage.translated()) else {
            return false;
        };
        let layer = match role {
            Role::Miss => t
                .used
                .iter()
                .find(|u| u.root == RootType::Constants)
                .and_then(|u| match self.roots_ref(true).get(usize::from(u.slot)) {
                    Some(Root::Constants(c)) => c.first().copied(),
                    _ => None,
                })
                .unwrap_or(u32::MAX),
            _ => 0,
        };
        let alpha_too =
            std::env::var("VICTORY_AMBIENT_SPECULAR_ALPHA").is_ok_and(|value| value.trim() == "1");
        if role == Role::Miss
            && !(layer == crate::ambient::MISS_OPAQUE
                || (alpha_too && layer == crate::ambient::MISS_ALPHA))
        {
            crate::ambient::note_miss(crate::ambient::MissNote::Water);
            return false;
        }
        let Some(heap) = (self.heaps[0] != 0)
            .then(|| crate::descriptor::heap(self.heaps[0] as This).host())
            .flatten()
        else {
            return false;
        };
        let entry = |kind: ResourceType, (slot, offset): (u8, u32)| {
            t.used.iter().find(|u| {
                u.kind == kind
                    && u.root == RootType::Table
                    && (u.slot, u.table_offset_dwords) == (slot, offset)
            })?;
            let Some(Root::Table(table)) = self.roots_ref(true).get(usize::from(slot)) else {
                return None;
            };
            let view_handle = table.checked_add(u64::from(offset) * 4)?;
            let view = crate::descriptor::view(view_handle)?;
            let view = crate::descriptor::host::placed_texture(&view).unwrap_or(view);
            let resource = match view {
                View::Shader(resource, _) | View::Unordered(resource, ..) => resource,
                _ => return None,
            };
            let start = match self.ambient_tables.iter().find(|entry| entry.0 == slot) {
                Some(entry) => entry.1,
                None => self.user_value(true, slot, RootType::Table, 0),
            };
            let host_resource = crate::resource::host_resource(resource as This)?;
            // SAFETY: the resource is held by the descriptor heap.
            let desc = unsafe { host_resource.GetDesc() };
            Some((desc, heap.gpu_handle((start + offset * 4) / 32)))
        };
        let at = match role {
            Role::Resolve => LIGHT,
            Role::Radiance => RADIANCE,
            Role::Air => AIR,
            Role::Miss => MISS_LIGHT,
        };
        fn stencil_view(view: Option<View>) -> bool {
            let view = view.map(|v| crate::descriptor::host::placed_texture(&v).unwrap_or(v));
            match view {
                Some(View::Shader(_, Some(desc))) => {
                    matches!(crate::resource::pc_format(desc[0]), 22 | 47)
                        || (desc[1] == 4 && desc[6] == 1)
                }
                _ => false,
            }
        }
        let stencil_at = |(slot, offset): (u8, u32)| {
            let Some(Root::Table(table)) = self.roots_ref(true).get(usize::from(slot)) else {
                return false;
            };
            stencil_view(crate::descriptor::view(table + u64::from(offset) * 4))
        };
        let depth_like = |desc: &D3D12_RESOURCE_DESC| {
            use windows::Win32::Graphics::Dxgi::Common::{
                DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_D32_FLOAT,
                DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R24G8_TYPELESS,
                DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32G8X24_TYPELESS,
            };
            desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && matches!(
                    desc.Format,
                    DXGI_FORMAT_R32_TYPELESS
                        | DXGI_FORMAT_D32_FLOAT
                        | DXGI_FORMAT_R32G8X24_TYPELESS
                        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
                        | DXGI_FORMAT_R24G8_TYPELESS
                        | DXGI_FORMAT_D24_UNORM_S8_UINT
                )
        };
        let scan = |kind: ResourceType, fits: &dyn Fn(&D3D12_RESOURCE_DESC) -> bool| {
            t.used
                .iter()
                .filter(|u| u.kind == kind && u.root == RootType::Table)
                .filter(|u| {
                    kind != ResourceType::Srv || !stencil_at((u.slot, u.table_offset_dwords))
                })
                .filter_map(|u| entry(kind, (u.slot, u.table_offset_dwords)))
                .find(|(desc, _)| fits(desc))
        };
        let image = match role {
            Role::Resolve => entry(ResourceType::Uav, at).or_else(|| {
                scan(ResourceType::Uav, &|desc| {
                    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.Format.0 == 42
                })
            }),
            Role::Radiance | Role::Miss => entry(ResourceType::Uav, at).or_else(|| {
                scan(ResourceType::Uav, &|desc| {
                    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.Format.0 == 26
                })
            }),
            Role::Air => entry(ResourceType::Uav, at),
        };
        let usual_depth = |at: (u8, u32)| {
            if stencil_at(at) {
                None
            } else {
                entry(ResourceType::Srv, at)
            }
        };
        let depth = match role {
            Role::Resolve => usual_depth(DEPTH).or_else(|| {
                let size = image.as_ref().map(|(desc, _)| (desc.Width, desc.Height));
                scan(ResourceType::Srv, &|desc| {
                    depth_like(desc) && size == Some((desc.Width, desc.Height))
                })
            }),
            Role::Miss => {
                use windows::Win32::Graphics::Dxgi::Common::{
                    DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R32_FLOAT,
                    DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32G8X24_TYPELESS,
                };
                let miss_depth_fmt = |desc: &D3D12_RESOURCE_DESC| {
                    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                        && matches!(
                            desc.Format,
                            DXGI_FORMAT_R32_TYPELESS
                                | DXGI_FORMAT_R32_FLOAT
                                | DXGI_FORMAT_D32_FLOAT
                                | DXGI_FORMAT_R32G8X24_TYPELESS
                                | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
                        )
                };
                let half = image.as_ref().map(|(desc, _)| (desc.Width, desc.Height));
                usual_depth(MISS_DEPTH)
                    .filter(|(desc, _)| {
                        miss_depth_fmt(desc)
                            && half.is_some_and(|(w, h)| {
                                (desc.Width.abs_diff(w * 2) <= 1
                                    && u64::from(desc.Height).abs_diff(u64::from(h) * 2) <= 1)
                                    || (desc.Width == w && desc.Height == h)
                            })
                    })
                    .or_else(|| {
                        scan(ResourceType::Srv, &|desc| {
                            miss_depth_fmt(desc)
                                && half.is_some_and(|(w, h)| {
                                    desc.Width.abs_diff(w * 2) <= 1
                                        && u64::from(desc.Height).abs_diff(u64::from(h) * 2) <= 1
                                })
                        })
                    })
                    .or_else(|| {
                        scan(ResourceType::Srv, &|desc| {
                            miss_depth_fmt(desc)
                                && half.is_some_and(|(w, h)| desc.Width == w && desc.Height == h)
                        })
                    })
            }
            Role::Radiance | Role::Air => image,
        };
        let (Some((image_desc, image)), Some((depth_desc, depth))) = (image, depth) else {
            once!(?role, "no stand-in for the indirect light: other tables");
            if role == Role::Miss {
                crate::ambient::note_miss(crate::ambient::MissNote::NotReady);
            }
            return false;
        };
        let format = if role == Role::Resolve { 42 } else { 26 };
        let volume = image_desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
        let sizes = match role {
            Role::Miss => {
                use windows::Win32::Graphics::Dxgi::Common::{
                    DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R32_FLOAT,
                    DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32G8X24_TYPELESS,
                };
                matches!(
                    depth_desc.Format,
                    DXGI_FORMAT_R32_TYPELESS
                        | DXGI_FORMAT_R32_FLOAT
                        | DXGI_FORMAT_D32_FLOAT
                        | DXGI_FORMAT_R32G8X24_TYPELESS
                        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
                ) && depth_desc.Width >= image_desc.Width
                    && depth_desc.Height >= image_desc.Height
                    && depth_desc.Width <= image_desc.Width * 4
            }
            _ => (depth_desc.Width, depth_desc.Height) == (image_desc.Width, image_desc.Height),
        };
        if image_desc.Format.0 != format || !sizes || volume != (role == Role::Air) {
            once!(
                ?role,
                format = image_desc.Format.0,
                "no stand-in for the indirect light: another image"
            );
            if role == Role::Miss {
                crate::ambient::note_miss(crate::ambient::MissNote::NotReady);
            }
            return false;
        }
        let ran = crate::ambient::after(
            list,
            role,
            &Views {
                image,
                depth,
                size: [image_desc.Width as u32, image_desc.Height],
                slices: u32::from(image_desc.DepthOrArraySize),
                depth_size: [depth_desc.Width as u32, depth_desc.Height],
            },
        );
        if ran && role == Role::Miss {
            crate::ambient::note_miss(crate::ambient::MissNote::Ran(layer));
        }
        ran
    }

    /// What a draw or dispatch runs, for the device-removed report
    /// (diagnostics): the pipeline, then per stage the user data it gets
    /// (with the view at that heap index, if one is), the host addresses
    /// of its root views and the views its tables name.
    #[cfg(feature = "diagnostics")]
    fn op_text(&self, kind: String, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return kind;
        };
        let mut text = format!("{kind} {}", p.name);
        // What it draws into (a dispatch writes through its views below).
        if !compute {
            let described = |t: usize| {
                crate::resource::host_made(t as This).map(|r| {
                    // SAFETY: a live resource.
                    let d = unsafe { r.GetDesc() };
                    format!("{t:#x} {}x{} f{}", d.Width, d.Height, d.Format.0)
                })
            };
            let targets: Vec<String> = self.targets.iter().filter_map(|&t| described(t)).collect();
            let _ = write!(
                text,
                " targets {targets:?} depth {:?} state [{}]",
                described(self.depth),
                p.state
            );
            // The title's scissor and viewport at this draw (the first of
            // each): the title draws what it sees through a
            // portal (a window, from inside a room) under the portal's
            // rectangle, and the listing did not say which draws those are.
            if let Some(r) = self.scissors.first() {
                let _ = write!(
                    text,
                    " scissor [{} {} {} {}]",
                    r.left, r.top, r.right, r.bottom
                );
            }
            if let Some(v) = self.viewports.first() {
                let _ = write!(
                    text,
                    " viewport [{} {} {} {} depth {}..{}]",
                    v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth
                );
            }
        }
        let views = (self.heaps[0] != 0)
            .then(|| crate::descriptor::heap(self.heaps[0] as This).host())
            .flatten();
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}:", stage.shader.hash);
            for u in &t.host.user_data {
                let v = match u.root {
                    RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                    _ => self.user_value(compute, u.slot, u.root, u.dword),
                };
                let _ = write!(text, " u{}={v:#x}", u.index);
                let index = if u.root == RootType::Table { v / 32 } else { v };
                if let Some(slot) = views.and_then(|h| h.describe_slot(index)) {
                    let _ = write!(text, " [heap {index}: {slot}]");
                }
            }
            for &(slot, _) in stage
                .root_cbvs
                .iter()
                .chain(&stage.root_srvs)
                .chain(&stage.root_uavs)
            {
                if let Some(Root::View(address)) = self.roots_ref(compute).get(usize::from(slot)) {
                    let host = crate::shadow::find(*address, 1)
                        .map(|s| (s.gpu(*address), s.left(*address)));
                    let _ = write!(text, " root{slot}={address:#x} host {host:#x?}");
                }
            }
        }
        let _ = write!(text, " tables {:?}", self.reads(compute));
        text
    }

    /// A mesh draw under `VICTORY_MESH_TEST=scissor` rasterises one pixel:
    /// the scissors before it (`on`), the title's after it.
    fn mesh_scissor(&self, list: &HostList, on: bool) {
        if mesh_test() != 2 {
            return;
        }
        if on {
            let one = RECT {
                left: 0,
                top: 0,
                right: 1,
                bottom: 1,
            };
            crate::draw::scissors(list, &vec![one; self.scissors.len().max(1)]);
        } else if !self.scissors.is_empty() {
            crate::draw::scissors(list, &self.scissors);
        }
    }

    pub(crate) fn pipeline_is(&self, pipeline: This) -> bool {
        self.pipeline == pipeline as usize
    }

    fn adjacent_pipeline(&self) -> Result<&'static HostPipeline, AdjacentReason> {
        use AdjacentReason::*;
        if mesh_test() != 0
            || !mesh_kept(self.pipeline)
            || crate::pipeline::is_skipped(self.pipeline as This)
        {
            return Err(TestOrSkipped);
        }
        let p = crate::pipeline::host_pipeline(self.pipeline as This).ok_or(PipelineUnavailable)?;
        let fallback = p.fallback.as_ref().ok_or(NativeOrNonMesh)?;
        let policy = fallback.adjacent?;
        if fallback.grid.is_some() {
            return Err(Grid3d);
        }
        if fallback.signatures.is_none()
            || (policy == AdjacentPolicy::Parallel
                && fallback.flat.is_none()
                && !crate::mesh_indirect::supports_merge())
        {
            return Err(SignatureUnavailable);
        }
        Ok(p)
    }

    pub(crate) fn interrupt_adjacent_mesh(&mut self, list: &HostList, reason: AdjacentReason) {
        if self.pending_mesh.is_some() {
            adjacent_block(reason);
            self.flush_adjacent_mesh(list);
        }
    }

    pub(crate) fn record_mesh(&mut self, list: &HostList, grid: [u32; 3]) {
        let [x, y, z] = grid;
        let capacity = if !adjacent_enabled() || x == 0 {
            None
        } else if y != 1 || z != 1 {
            adjacent_block(AdjacentReason::Grid3d);
            None
        } else {
            match self.adjacent_pipeline() {
                Ok(p) => p.fallback.as_ref().map(|f| {
                    crate::mesh_indirect::regions(&f.layout)
                        .capacity
                        .min(65_535)
                }),
                Err(reason) => {
                    adjacent_block(reason);
                    None
                }
            }
        };
        if capacity.is_some_and(|capacity| x > capacity) {
            adjacent_block(AdjacentReason::DirectSize);
        }
        if let Some(capacity) = capacity.filter(|&capacity| x <= capacity) {
            if let Some(PendingMesh {
                run: MeshRun::Direct { groups, total },
                ..
            }) = &mut self.pending_mesh
                && groups.len() < crate::mesh_indirect::FLAT_MAX_RECORDS as usize
                && x <= capacity - *total
            {
                groups.push(x);
                *total += x;
                return;
            }
            let reason = if self
                .pending_mesh
                .as_ref()
                .is_some_and(|pending| matches!(pending.run, MeshRun::Direct { .. }))
            {
                AdjacentReason::BatchCapacity
            } else {
                AdjacentReason::DifferentCallKind
            };
            self.interrupt_adjacent_mesh(list, reason);
            self.pending_mesh = Some(PendingMesh {
                run: MeshRun::Direct {
                    groups: vec![x],
                    total: x,
                },
                _pipeline: crate::pipeline::MeshPipelineRef::new(self.pipeline as This),
            });
        } else {
            self.flush_adjacent_mesh(list);
            self.dispatch_mesh(list, grid);
        }
    }

    pub(crate) fn try_adjacent_indirect(
        &mut self,
        list: &HostList,
        address: u64,
        stride: u32,
        max: u32,
        count: Option<u64>,
    ) -> bool {
        use AdjacentReason::*;
        if !adjacent_enabled() {
            return false;
        }
        let check = || {
            if max != 1 {
                return Err(IndirectRecordCount);
            }
            if count.is_some() {
                return Err(IndirectCountBuffer);
            }
            if stride < 12 || !stride.is_multiple_of(4) {
                return Err(IndirectStride);
            }
            let p = self.adjacent_pipeline()?;
            let fallback = p.fallback.as_ref().ok_or(NativeOrNonMesh)?;
            // Two unknown GPU counts must retain both standalone capacities.
            if matches!(fallback.adjacent, Ok(AdjacentPolicy::Parallel))
                && crate::mesh_indirect::regions(&fallback.layout).capacity > 65_535 / 2
            {
                return Err(IndirectSize);
            }
            if !address.is_multiple_of(4) {
                return Err(ArgumentAlignment);
            }
            let shadow = crate::shadow::find_any(address, 4).ok_or(ArgumentBuffer)?;
            shadow
                .offset_in(address)
                .and_then(|offset| u32::try_from(offset).ok())
                .ok_or(ArgumentOffset)?;
            Ok(shadow)
        };
        let shadow = match check() {
            Ok(shadow) => shadow,
            Err(reason) => {
                adjacent_block(reason);
                return false;
            }
        };
        if let Some(PendingMesh {
            run:
                MeshRun::Indirect {
                    shadow: prior,
                    addresses,
                    ..
                },
            ..
        }) = &mut self.pending_mesh
            && std::sync::Arc::ptr_eq(prior, &shadow)
        {
            addresses.push(address);
            self.flush_adjacent_mesh(list);
            return true;
        }
        let reason = if self
            .pending_mesh
            .as_ref()
            .is_some_and(|pending| matches!(pending.run, MeshRun::Indirect { .. }))
        {
            DifferentBuffer
        } else {
            DifferentCallKind
        };
        self.interrupt_adjacent_mesh(list, reason);
        self.pending_mesh = Some(PendingMesh {
            run: MeshRun::Indirect {
                shadow,
                addresses: vec![address],
                first_graphics: None,
                second_graphics: None,
            },
            _pipeline: crate::pipeline::MeshPipelineRef::new(self.pipeline as This),
        });
        true
    }

    pub(crate) fn flush_adjacent_mesh(&mut self, list: &HostList) {
        let Some(pending) = self.pending_mesh.take() else {
            return;
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return;
        };
        let Some(fallback) = &p.fallback else { return };
        use crate::mesh_indirect::{regions, regions_for};
        let ordered = matches!(fallback.adjacent, Ok(AdjacentPolicy::Ordered));
        match pending.run {
            MeshRun::Direct { groups, total } => {
                let records = groups.len() as u32;
                if records > 1
                    && let Some((gpu, ptr)) = list.scratch(u64::from(records) * 4)
                {
                    // SAFETY: the list owns this upload slice until completion.
                    unsafe {
                        std::ptr::copy_nonoverlapping(groups.as_ptr(), ptr.cast(), groups.len())
                    };
                    let args = MeshArguments {
                        gpu,
                        count: None,
                        gather: false,
                    };
                    let capacity = if ordered {
                        groups.iter().copied().max().unwrap_or_default()
                    } else {
                        total
                    };
                    if self.emit_indirect_mesh(
                        list,
                        p,
                        fallback,
                        (records, 4),
                        &regions_for(&fallback.layout, capacity),
                        args,
                        MeshBatch::Adjacent,
                    ) {
                        crate::mesh_indirect::note_adjacent(records, ordered, false);
                        return;
                    }
                }
                if records > 1 {
                    adjacent_block(AdjacentReason::ConverterOrScratch);
                }
                for x in groups {
                    self.dispatch_mesh(list, [x, 1, 1]);
                }
            }
            MeshRun::Indirect {
                shadow,
                addresses,
                mut first_graphics,
                mut second_graphics,
            } => {
                let table_change = first_graphics.is_some();
                let bindings_change = table_change || second_graphics.is_some();
                let ordered = ordered || bindings_change;
                let records = addresses.len() as u32;
                let mut batched = false;
                if records == 2
                    && let Some((offsets, ptr)) = list.scratch(8)
                {
                    let capacity = regions(&fallback.layout).capacity;
                    for (i, &address) in addresses.iter().enumerate() {
                        let offset = shadow.offset_in(address).unwrap() as u32;
                        // SAFETY: two u32 words in the allocated upload slice.
                        unsafe { ptr.cast::<u32>().add(i).write(offset) };
                        shadow.refresh(list, address, 4);
                    }
                    list.begin_command();
                    list.buffer_state(&shadow.buffer, crate::host::BUFFER_READ);
                    let args = MeshArguments {
                        gpu: shadow.gpu(shadow.span().0),
                        count: Some(offsets),
                        gather: true,
                    };
                    let budget = if ordered { capacity } else { 2 * capacity };
                    let result = if bindings_change {
                        let mut snapshots = [
                            first_graphics.take().unwrap_or_default(),
                            second_graphics.take().unwrap_or_default(),
                        ];
                        let result = self.emit_indirect_mesh(
                            list,
                            p,
                            fallback,
                            (records, capacity),
                            &regions_for(&fallback.layout, budget),
                            args,
                            MeshBatch::WithBindingsChange(&mut snapshots),
                        );
                        first_graphics = Some(snapshots[0].clone());
                        second_graphics = Some(snapshots[1].clone());
                        result
                    } else {
                        self.emit_indirect_mesh(
                            list,
                            p,
                            fallback,
                            (records, capacity),
                            &regions_for(&fallback.layout, budget),
                            args,
                            MeshBatch::Adjacent,
                        )
                    };
                    if result {
                        crate::mesh_indirect::note_adjacent(records, ordered, table_change);
                        batched = true;
                    }
                }
                if !batched && records > 1 {
                    adjacent_block(AdjacentReason::ConverterOrScratch);
                }
                for (record, address) in addresses.into_iter().enumerate().filter(|_| !batched) {
                    let snapshot = match record {
                        0 => first_graphics.as_mut(),
                        1 => second_graphics.as_mut(),
                        _ => None,
                    };
                    let drew = self.with_mesh_graphics(snapshot, |state| {
                        state.indirect_mesh_fallback(list, p, fallback, (12, 1, address, None))
                    });
                    if !drew {
                        DROPPED.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    fn with_mesh_graphics<T>(
        &mut self,
        snapshot: Option<&mut Vec<Root>>,
        record: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(snapshot) = snapshot else {
            return record(self);
        };
        std::mem::swap(&mut self.graphics, snapshot);
        let result = record(self);
        std::mem::swap(&mut self.graphics, snapshot);
        result
    }

    pub(crate) fn dispatch_mesh(&mut self, list: &HostList, grid: [u32; 3]) {
        let [x, y, z] = grid;
        self.window = None;
        match crate::mesh_indirect::group_count(grid) {
            Some(0) => return,
            Some(_) => {}
            None => {
                once!(x, y, z, "mesh dispatch grid exceeds the D3D12 limit");
                return;
            }
        }
        #[cfg(feature = "diagnostics")]
        self.trace("mesh", x, 0);
        let ran = mesh_test() != 1
            && mesh_kept(self.pipeline)
            && if let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) {
                if let Some(fallback) = &p.fallback {
                    self.dispatch_mesh_fallback(list, p, fallback, grid)
                } else {
                    self.prepare_for(list, false, true)
                        && match list.list.cast::<ID3D12GraphicsCommandList6>() {
                            Ok(l6) => {
                                #[cfg(feature = "diagnostics")]
                                list.note_op(|| self.op_text(format!("mesh {x}"), false));
                                self.mesh_scissor(list, true);
                                // SAFETY: an open list with everything set.
                                unsafe { l6.DispatchMesh(x, y, z) };
                                self.mesh_scissor(list, false);
                                DRAWN.fetch_add(1, Ordering::Relaxed);
                                true
                            }
                            Err(_) => false,
                        }
                }
            } else {
                false
            };
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    fn dispatch_mesh_fallback(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        fallback: &crate::pipeline::host::MeshFallback,
        grid: [u32; 3],
    ) -> bool {
        let _profile = MeshProfile::start(0);
        mesh_hotspot(&p.name, false);
        let [x, y, z] = grid;
        let Some(groups) = crate::mesh_indirect::group_count(grid) else {
            return false;
        };
        if fallback.grid.is_none() && (y != 1 || z != 1) {
            once!(pipeline = %p.name, x, y, z, "3D mesh grid requires VICTORY_MESH_GRID_3D=1");
            return false;
        }
        let [vertices, indices, primitives] = fallback.layout.bytes(groups);
        let align = |bytes: u64| bytes.next_multiple_of(256);
        let at_indices = align(vertices);
        let at_primitives = at_indices.saturating_add(align(indices));
        let size = at_primitives.saturating_add(primitives.max(16));
        if size > 32 << 20 {
            once!(
                groups,
                size,
                "mesh fallback output exceeds its 32 MiB per-dispatch budget"
            );
            return false;
        }
        let Some(buffer) = list.mesh_scratch(size) else {
            return false;
        };
        list.keep_mesh(&buffer);
        list.keep_mesh(&fallback.compute);
        list.buffer_state(&buffer, crate::host::BUFFER_WRITE);
        if !self.bind_mesh_fallback_compute(list, p) {
            return false;
        }
        let base = unsafe { buffer.GetGPUVirtualAddress() };
        unsafe {
            for (parameter, offset) in
                fallback
                    .outputs
                    .into_iter()
                    .zip([0, at_indices, at_primitives])
            {
                list.list
                    .SetComputeRootUnorderedAccessView(parameter, base + offset);
            }
            if let Some((parameter, offset)) = fallback.grid {
                list.list
                    .SetComputeRoot32BitConstant(parameter, x | (y << 16), offset);
            }
            list.list.Dispatch(x, y, z);
        }
        list.begin_command();
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32
            | D3D12_RESOURCE_STATE_INDEX_BUFFER.0 as u32;
        list.buffer_state(&buffer, read);
        if !self.prepare_for(list, false, false) {
            return false;
        }
        self.mesh_scissor(list, true);
        unsafe {
            for (parameter, offset) in
                fallback
                    .inputs
                    .into_iter()
                    .zip([0, at_indices, at_primitives])
            {
                list.list
                    .SetGraphicsRootShaderResourceView(parameter, base + offset);
            }
            list.list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
            if fallback.expanded {
                list.list
                    .DrawInstanced(3 * fallback.layout.max_primitives * groups, 1, 0, 0);
            } else {
                let Ok(index_bytes) = u32::try_from(indices) else {
                    return false;
                };
                list.list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                    BufferLocation: base + at_indices,
                    SizeInBytes: index_bytes,
                    Format: DXGI_FORMAT(42),
                }));
                list.list.DrawIndexedInstanced(
                    3 * fallback.layout.max_primitives * groups,
                    1,
                    0,
                    0,
                    0,
                );
            }
        }
        self.mesh_scissor(list, false);
        self.set_topology(list, self.topology);
        DRAWN.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// Mesh root arguments are set through the graphics slots by the title.
    /// Present that state as compute roots while binding the translated mesh
    /// stage, then restore the title's independent compute state.
    fn bind_mesh_fallback_compute(&mut self, list: &HostList, p: &HostPipeline) -> bool {
        std::mem::swap(&mut self.compute, &mut self.graphics);
        let bound = self.bind(list, p, true);
        std::mem::swap(&mut self.compute, &mut self.graphics);
        bound
    }

    fn table_entry(&self, list: &HostList, u: &UsedResource, compute: bool) {
        let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return;
        };
        let handle = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(handle) else {
            return;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(handle)) else {
            return;
        };
        if let Some(view) = host.mirror(index, handle, true) {
            readable(list, u.kind, &view);
            // Up to date by this draw: not the texture pass's to make.
            if crate::descriptor::host::is_texture_view(&view) {
                host.texture_slot_tabled(index, true);
            }
        }
    }

    /// The descriptors a shader reads through tables. Tables holding a
    /// constant buffer are made afresh for the draw in dynamic slots, with
    /// the constant data copied to upload memory when the list is
    /// submitted: the host wants constant buffers 256-byte aligned, the
    /// console only 16. Returns those tables' new byte offsets by root
    /// parameter; the other tables' slots are made from the title's.
    ///
    /// Within a list, the same table holding the same descriptors is made
    /// once: its constant data is copied at submission either way, and the
    /// big tables the world binds would otherwise take hundreds of slots per
    /// draw, wrapping the dynamic slots onto lists not yet submitted.
    pub(crate) fn tables(
        &mut self,
        list: &HostList,
        used: &[UsedResource],
        indexed: &[RootIndexedView],
        compute: bool,
    ) -> Vec<(u8, u32)> {
        let tables = |u: &&UsedResource| u.root == RootType::Table;
        let mut fresh: Vec<u8> = used
            .iter()
            .filter(tables)
            .filter(|u| u.kind == ResourceType::Cbv)
            .map(|u| u.slot)
            .collect();
        // Tables reaching past a host heap smaller than the title's (the
        // host's limit, 1,000,000 views on NVIDIA) are made afresh too: the
        // title's slots there have no host slot of their own.
        for u in used.iter().filter(tables) {
            if fresh.contains(&u.slot) {
                continue;
            }
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                continue;
            };
            let end = table + u64::from(u.table_offset_dwords) * 4;
            let Some(heap) = self.heap_of(table) else {
                continue;
            };
            let (Some(host), Some(index)) = (heap.host(), heap.index(end)) else {
                continue;
            };
            if index >= host.count() {
                fresh.push(u.slot);
            }
        }
        fresh.sort_unstable();
        fresh.dedup();
        for u in used.iter().filter(tables) {
            if !fresh.contains(&u.slot) {
                self.table_entry(list, u, compute);
            }
        }
        let mut made = Vec::new();
        for slot in fresh {
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                continue;
            };
            let entries: Vec<&UsedResource> = used
                .iter()
                .filter(tables)
                .filter(|u| u.slot == slot)
                .collect();
            let Some(heap) = self.heap_of(table) else {
                continue;
            };
            if heap.samplers() || (table - heap.start) % 32 != 0 {
                continue;
            }
            let Some(host) = heap.host() else {
                continue;
            };
            let mut selected: Vec<u32> = indexed
                .iter()
                .filter(|index| index.table_slot == slot)
                .map(|index| {
                    let constant = self.user_value(
                        compute,
                        index.constant_slot,
                        RootType::Constants,
                        index.constant_dword,
                    );
                    // The shader adds i32 byte offsets and shifts by 5.
                    index.byte_offset.wrapping_add(constant << index.shift) / 32
                })
                .collect();
            selected.sort_unstable();
            selected.dedup();
            let n = entries
                .iter()
                .map(|u| u.table_offset_dwords / 8)
                .chain(selected.last().copied())
                .max()
                .unwrap_or(0)
                + 1;
            let last = table.checked_add(u64::from(n - 1) * 32);
            if n > crate::descriptor::host::DYNAMIC
                || last.and_then(|handle| heap.index(handle)).is_none()
            {
                once!(slot, n, "fresh descriptor table exceeds the available span");
                continue;
            }
            // The table and what its entries hold (record words).
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                for k in 0..n {
                    let at = table + u64::from(k) * 32;
                    // SAFETY: a descriptor slot in title memory.
                    unsafe { (at as *const [u32; 3]).read_unaligned() }.hash(&mut h);
                }
                (table, n, h.finish())
            };
            if let Some(&first) = self.fresh_tables.get(&key) {
                for u in entries.iter().filter(|u| u.kind != ResourceType::Cbv) {
                    let handle = table + u64::from(u.table_offset_dwords) * 4;
                    if let Some(view) = crate::descriptor::view(handle) {
                        readable(list, u.kind, &view);
                    }
                }
                for k in selected {
                    if entries.iter().any(|u| u.table_offset_dwords / 8 == k) {
                        continue;
                    }
                    let handle = table + u64::from(k) * 32;
                    if let Some(view) = crate::descriptor::view(handle)
                        && let Some(kind) = view_kind(&view)
                    {
                        readable(list, kind, &view);
                    }
                }
                made.push((slot, first * 32));
                continue;
            }
            let Some(first) = host.dynamic(n) else {
                // No room: the draw must not run with the title's own
                // offsets (slots never made for it); `bind` drops it.
                made.push((slot, u32::MAX));
                continue;
            };
            self.fresh_tables.insert(key, first);
            self.dynamic
                .push((std::ptr::from_ref(heap) as usize, first, n));
            // The title's own slots of this table: what the draw reads of
            // them it brings up to date here, in the dynamic slots.
            let title_first = heap.index(table).filter(|first| first + n <= host.count());
            // The whole range: a shader may index past the entries its
            // used-resource list names (descriptor arrays).
            for k in 0..n {
                let index = first + k;
                let used = entries.iter().find(|u| u.table_offset_dwords / 8 == k);
                match crate::descriptor::view(table + u64::from(k) * 32) {
                    Some(View::Constant(address, size)) => {
                        let Some((gpu, to)) = list.scratch(u64::from(size)) else {
                            host.make_null(index);
                            continue;
                        };
                        list.defer_fill(to, address as *const u8, size as usize);
                        host.constant_at(index, gpu, size);
                    }
                    Some(view) => {
                        host.make_at(index, &view);
                        let kind = used.map(|u| u.kind).or_else(|| {
                            selected
                                .binary_search(&k)
                                .ok()
                                .and_then(|_| view_kind(&view))
                        });
                        if let Some(kind) = kind {
                            readable(list, kind, &view);
                        }
                        // The title's slot is a table's: out of the queue
                        // of textures picked by index if the draw read it
                        // (its texture is up to date now), and made in
                        // place as the texture pass would have made it,
                        // for a shader that picks it by index all the same.
                        if let Some(title) = title_first
                            && crate::descriptor::host::is_texture_view(&view)
                        {
                            host.texture_slot_tabled(title + k, kind.is_some());
                            if kind.is_some() {
                                host.mirror(title + k, table + u64::from(k) * 32, true);
                            }
                        }
                    }
                    None => {
                        host.make_null(index);
                        if used.is_some() {
                            once!(slot, "a table entry without a view");
                        }
                    }
                }
            }
            made.push((slot, first * 32));
        }
        made
    }

    /// The first draws, at debug level: what they bind and read
    /// (diagnostics builds).
    #[cfg(feature = "diagnostics")]
    fn trace(&self, kind: &str, count: u32, first: u32) {
        static TRACED: AtomicU64 = AtomicU64::new(0);
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let listed = crate::capture::listed(crate::queue::presented() + 1);
        let logged = listed || TRACED.fetch_add(1, Ordering::Relaxed) < 64;
        let targets: Vec<String> = self
            .targets
            .iter()
            .filter_map(|&t| crate::resource::host_made(t as This))
            .map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!("{}x{} f{}", d.Width, d.Height, d.Format.0)
            })
            .collect();
        let v = self.vertex[0];
        let line = format!(
            "{kind} {count} from {first} topology {} pipeline {:#x} targets {targets:?} vb {:#x}+{} stride {} reads {:?}",
            self.topology,
            self.pipeline,
            v.address,
            v.size,
            v.stride,
            self.reads(false)
        );
        if logged {
            tracing::debug!("draw {line}");
        }
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        if frame.len() < 256 {
            frame.push(line);
        }
    }

    /// What a draw's shaders read, one line per used resource (diagnostics
    /// builds).
    #[cfg(feature = "diagnostics")]
    fn reads(&self, compute: bool) -> Vec<String> {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return vec!["no host pipeline".into()];
        };
        let mut out = Vec::new();
        for stage in &p.stages {
            let t = stage.translated();
            for u in &t.used {
                let what = match (u.root, self.roots_ref(compute).get(usize::from(u.slot))) {
                    (RootType::Table, Some(Root::Table(table))) => {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        describe(crate::descriptor::view(handle).as_ref())
                    }
                    (root, _) => format!("{root:?}"),
                };
                out.push(format!(
                    "{} {:?} s{}+{}: {what}",
                    stage.shader.hash, u.kind, u.slot, u.table_offset_dwords
                ));
            }
        }
        out
    }

    pub(crate) fn draw(
        &mut self,
        list: &HostList,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        self.window = None;
        #[cfg(feature = "diagnostics")]
        self.trace("draw", vertices, first);
        let ready = self.prepare(list, false);
        // A pipeline with the rectangle geometry stage draws the title's
        // vertices as they are; any other gets its rectangles expanded.
        let rects = self.topology == RECTANGLES && !self.completes_rects();
        let ran = ready && (!rects || self.rectangles(list, vertices, first));
        if ran {
            // Rectangles were expanded into their own vertex buffers.
            let (count, from) = if rects {
                (vertices / 3 * 6, 0)
            } else {
                (vertices, first)
            };
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("draw {count}x{instances}"), false));
            // SAFETY: an open list with everything set.
            unsafe {
                list.list
                    .DrawInstanced(count, instances, from, first_instance)
            };
            DRAWN.fetch_add(1, Ordering::Relaxed);
        }
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// Whether the bound pipeline completes rectangles itself, in the
    /// geometry stage rectangle pipelines get (`HostPipeline::rects`).
    fn completes_rects(&self) -> bool {
        crate::pipeline::host_pipeline(self.pipeline as This).is_some_and(|p| p.rects)
    }

    /// Binds vertex buffers holding the rectangles of vertices `first..first
    /// + count` as triangles, made when the list is submitted.
    fn rectangles(&self, list: &HostList, count: u32, first: u32) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let rects = u64::from(count / 3);
        for slot in 0..32 {
            let elements: Vec<(u32, u32)> = p
                .inputs
                .iter()
                .filter(|e| e.slot == slot && !e.per_instance)
                .map(|e| (e.offset, e.format))
                .collect();
            if elements.is_empty() {
                continue;
            }
            let v = self.vertex[slot as usize];
            let stride = u64::from(v.stride);
            let from = v.address + u64::from(first) * stride;
            if v.address == 0
                || stride == 0
                || u64::from(first + count) * stride > u64::from(v.size)
                || crate::shadow::find(from, rects * 3 * stride).is_none()
            {
                once!(slot, "rectangle vertices outside their buffer");
                return false;
            }
            let Some((gpu, to)) = list.scratch(rects * 6 * stride) else {
                return false;
            };
            let (from, to, stride) = (from as usize, to as usize, stride as usize);
            let n = rects as usize;
            list.defer_host(move || {
                // The vertices are read in place, at submission: no change
                // of mapping under the read (see
                // `crate::watch::title_memory_reading`).
                let _mapped = crate::watch::title_memory_reading(from, n * 3 * stride);
                // SAFETY: the vertices lie in a title buffer (checked when
                // recorded) and the scratch memory is the list's.
                let (src, dst) = unsafe {
                    (
                        std::slice::from_raw_parts(from as *const u8, n * 3 * stride),
                        std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride),
                    )
                };
                crate::primitive::expand_rects(src, dst, stride, &elements);
            });
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: gpu,
                SizeInBytes: (rects * 6 * stride as u64) as u32,
                StrideInBytes: v.stride,
            };
            // SAFETY: an open list; the view names live scratch memory.
            unsafe { list.list.IASetVertexBuffers(slot, Some(&[view])) };
        }
        true
    }

    pub(crate) fn draw_indexed(
        &mut self,
        list: &HostList,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        self.window = None;
        #[cfg(feature = "diagnostics")]
        self.trace("indexed", indices, first);
        // Indexed rectangles are drawn by the rectangle geometry stage
        // alone (nothing expands them on the CPU).
        let lost = self.topology == RECTANGLES && !self.completes_rects();
        if lost {
            once!("indexed rectangles not drawn");
        }
        let ran = !lost && self.prepare(list, true);
        if ran {
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("indexed {indices}x{instances}"), false));
            // SAFETY: an open list with everything set.
            unsafe {
                list.list
                    .DrawIndexedInstanced(indices, instances, first, base, first_instance)
            };
            DRAWN.fetch_add(1, Ordering::Relaxed);
        }
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }
}

impl State {
    /// Indirect execution of a one-argument signature of `kind` (PC
    /// numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch) with
    /// records `stride` bytes apart at title address `arguments`, and the
    /// record count at `count` if the title gives one: the GPU reads them
    /// from the buffer's host copy, where earlier dispatches may have
    /// written them. False if it cannot run on the host.
    pub(crate) fn execute_indirect(
        &mut self,
        list: &HostList,
        (kind, stride, max): (u32, u32, u32),
        arguments: u64,
        count: Option<u64>,
    ) -> bool {
        // Skip before the argument clamp can mutate the indirect buffer.
        #[cfg(windows)]
        if crate::pipeline::is_skipped(self.pipeline as This) {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return false;
        }
        if crate::pipeline::is_builder(self.pipeline as This) && !crate::pipeline::builder_runs() {
            return false;
        }
        const DRAW: u32 = 0;
        const INDEXED: u32 = 1;
        const DISPATCH: u32 = 2;
        const MESH: u32 = 10;
        #[cfg(feature = "diagnostics")]
        let why = |what: &str| crate::pipeline::note_why(format!("indirect kind {kind}: {what}"));
        #[cfg(not(feature = "diagnostics"))]
        let why = |_: &str| {};
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return false;
        };
        // Indirect rectangles (the title's tiled lighting, 256
        // indirect draws a frame, makes their corners from the vertex
        // number) are completed by the pipeline's geometry stage: the
        // arguments stay the title's, three vertices a rectangle. They
        // cannot be expanded on the CPU, which does not know their count.
        // shortcut: in a pipeline without that stage, a rectangle with no
        // per-vertex inputs is drawn as its first triangle (three vertices,
        // half of it), and one with vertex buffers is not drawn.
        let made_rects = !p.rects
            && kind == DRAW
            && self.topology == RECTANGLES
            && !p.inputs.iter().any(|e| !e.per_instance);
        if made_rects {
            once!("indirect rectangles without vertex inputs drawn as their first triangle");
        }
        let matches_kind = match kind {
            DRAW | INDEXED => {
                (self.topology != RECTANGLES || made_rects || p.rects) && !p.compute && !p.mesh
            }
            MESH => !p.compute && p.mesh,
            DISPATCH => p.compute,
            _ => false,
        };
        if !matches_kind {
            why(&format!(
                "pipeline mismatch (compute {}, mesh {}, topology {})",
                p.compute, p.mesh, self.topology
            ));
            return false;
        }
        if kind == DISPATCH
            && p.stages
                .first()
                .is_some_and(|stage| gi_standin_skips(&stage.shader.hash))
        {
            once!("VICTORY_GI_STANDIN_SKIP=1: skipped a known indirect ray-probe pass");
            return true;
        }
        if kind == MESH
            && let Some(fallback) = &p.fallback
        {
            if mesh_test() == 1 || !mesh_kept(self.pipeline) {
                why("mesh draws are switched off (VICTORY_MESH_TEST=skip)");
                return false;
            }
            return self.indirect_mesh_fallback(list, p, fallback, (stride, max, arguments, count));
        }
        let len = u64::from(stride) * u64::from(max.max(1));
        let Some(args) = crate::shadow::find_any(arguments, len) else {
            why("arguments outside title buffers");
            return false;
        };
        let counter = match count {
            Some(at) => match crate::shadow::find_any(at, 4) {
                Some(s) => Some((s, at)),
                None => {
                    why("count outside title buffers");
                    return false;
                }
            },
            None => None,
        };
        let Some(signature) = matches!(kind, DRAW | INDEXED | DISPATCH | MESH)
            .then(|| host_signature(kind, stride))
            .flatten()
        else {
            why("no host signature");
            return false;
        };
        if kind == MESH && (mesh_test() == 1 || !mesh_kept(self.pipeline)) {
            why("mesh draws are switched off (VICTORY_MESH_TEST=skip)");
            return false;
        }
        // A window of records clamped in one pass (`windows`): for single
        // records without a count buffer, drawn by shaders that store to no
        // buffer. Anything else ends the window: it uses the scratch buffer
        // or may write the arguments.
        const WINDOW_USE: usize = usize::MAX - 0x77;
        let offset = args.offset(arguments);
        // A dispatch that may have more groups than the host runs in one
        // dimension, by a program that takes the number of its first group.
        let parts = if kind == DISPATCH && max == 1 && count.is_none() {
            group_base(p).zip(host_signature(DISPATCH, crate::indirect::PART_BYTES as u32))
        } else {
            None
        };
        let windowed = windows()
            && kind != DISPATCH
            && max == 1
            && count.is_none()
            && !p.stages.iter().any(|stage| stage.translated().stores);
        // Another host list (a new one after a cut, or this one after its
        // reset) has another scratch buffer, or this one's with old bytes.
        if !windowed || list.first_use(WINDOW_USE) {
            self.window = None;
        }
        let same = |w: &Window| w.copy == args.id() && w.kind == kind && w.stride == stride;
        let hit = self
            .window
            .as_ref()
            .filter(|w| same(w) && offset >= w.base)
            .filter(|w| {
                (offset - w.base) % u64::from(w.step) == 0
                    && (offset - w.base) / u64::from(w.step) < u64::from(w.records)
            })
            .map(|w| (w.scratch.clone(), offset - w.base));
        let (bounded, at) = match hit {
            Some(hit) => hit,
            None => {
                // A record a short step after the last window's last one
                // (the same step as that window's, if it had one): the
                // title walks the buffer, so the ones that step apart
                // after it are clamped with it.
                let (step, records) = match &self.window {
                    Some(w) if windowed && same(w) => {
                        let last = w.base + u64::from(w.records - 1) * u64::from(w.step);
                        let step = offset.saturating_sub(last);
                        let walks = step >= u64::from(stride)
                            && step <= 256
                            && step % 4 == 0
                            && (w.records == 1 || step == u64::from(w.step));
                        if walks {
                            let fit = (args.left(arguments) / step).min(WINDOW_MOST) as u32;
                            (
                                step as u32,
                                (if w.records == 1 { 16 } else { w.records * 2 })
                                    .min(fit)
                                    .max(1),
                            )
                        } else {
                            (stride, max)
                        }
                    }
                    _ => (stride, max),
                };
                args.refresh(
                    list,
                    arguments,
                    len.max(u64::from(step) * u64::from(records)),
                );
                if let Some((s, at)) = &counter {
                    s.refresh(list, *at, 4);
                }
                // Bounded first: the clamp binds a compute pipeline of its
                // own and copies clamped active records into a scratch
                // buffer at offset 0.
                let count_arg = counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at)));
                // More than the record asked for: a window clamped ahead,
                // whose unfilled slots must not spend the list's budget.
                let bounded = if parts.is_some() {
                    crate::indirect::bound_split(list, (&args.buffer, offset))
                } else if windowed && records > 1 {
                    crate::indirect::bound_ahead(
                        list,
                        (&args.buffer, offset),
                        (kind, step, records),
                    )
                } else {
                    crate::indirect::bound(
                        list,
                        (&args.buffer, offset),
                        count_arg,
                        (kind, step, records),
                    )
                };
                let Some(bounded) = bounded else {
                    self.window = None;
                    why("not bounded (no clamp, or arguments not 4-byte aligned)");
                    return false;
                };
                self.host_pipeline = 0;
                self.host_roots[1] = 0;
                self.window = windowed.then(|| Window {
                    copy: args.id(),
                    kind,
                    stride,
                    step,
                    base: offset,
                    records,
                    scratch: bounded.clone(),
                });
                (bounded, 0)
            }
        };
        let ran = match kind {
            DRAW | INDEXED => self.prepare(list, kind == INDEXED),
            MESH => self.prepare_for(list, false, true),
            DISPATCH => self.bind(list, p, true),
            _ => false,
        };
        if !ran {
            crate::indirect::done(list, &bounded);
            why("prepare failed");
            return false;
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            self.op_text(
                format!("indirect kind {kind} max {max} at {arguments:#x}"),
                kind == DISPATCH,
            )
        });
        if kind == MESH {
            self.mesh_scissor(list, true);
        }
        // The count is read from the title's host copy, after the command's
        // own binding (a copy that command writes stays writable).
        if let Some((s, _)) = &counter {
            list.buffer_state(&s.buffer, crate::host::BUFFER_READ);
        }
        // SAFETY: an open list with everything set; the scratch buffer and
        // host copies are kept alive by the list, and the signature is cached.
        unsafe {
            if let Some(((param, dword), signature)) = &parts {
                for part in 0..crate::indirect::SPLIT {
                    list.list.SetComputeRoot32BitConstant(
                        *param,
                        part * crate::indirect::PART,
                        *dword,
                    );
                    let at = u64::from(part) * crate::indirect::PART_BYTES;
                    list.list
                        .ExecuteIndirect(signature, 1, &bounded, at, None, 0);
                }
                list.list.SetComputeRoot32BitConstant(*param, 0, *dword);
            } else {
                list.list.ExecuteIndirect(
                    &signature,
                    max,
                    &bounded,
                    at,
                    counter.as_ref().map(|(s, _)| &s.buffer),
                    counter.as_ref().map_or(0, |(s, at)| s.offset(*at)),
                )
            }
        };
        if kind == MESH {
            self.mesh_scissor(list, false);
        }
        if kind == DISPATCH
            && let Some(role) = p.stages.first().and_then(|stage| stage.shader.ambient)
            && crate::ambient::on()
            && self.ambient(list, p, role)
        {
            self.host_pipeline = 0;
            self.host_roots[1] = 0;
        }
        crate::indirect::done(list, &bounded);
        if kind == DISPATCH {
            DISPATCHED.fetch_add(1, Ordering::Relaxed);
        } else {
            DRAWN.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn indirect_mesh_fallback(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        fallback: &crate::pipeline::host::MeshFallback,
        (stride, max, arguments, count): (u32, u32, u64, Option<u64>),
    ) -> bool {
        let _profile = MeshProfile::start(2);
        mesh_hotspot(&p.name, true);
        if max == 0 {
            return true;
        }
        if stride < 12 || stride % 4 != 0 {
            tracing::warn!(
                stride,
                "indirect mesh fallback has an invalid argument stride"
            );
            return false;
        }
        let records = max;
        if stride.checked_mul(records).is_none() {
            once!(pipeline = %p.name, stride, records, "indirect mesh argument range exceeds 32-bit buffer offsets");
            return false;
        }
        let grid = fallback.grid.is_some();
        let record_bytes = u64::from(stride) * u64::from(records - 1) + if grid { 12 } else { 4 };
        if !arguments.is_multiple_of(4) || count.is_some_and(|at| !at.is_multiple_of(4)) {
            once!(pipeline = %p.name, "indirect mesh argument or count buffer is not dword aligned");
            return false;
        }
        let refresh = MeshProfile::start(4);
        let Some(args) = crate::shadow::find_any(arguments, record_bytes) else {
            return false;
        };
        let count_shadow = match count {
            Some(address) => match crate::shadow::find_any(address, 4) {
                Some(shadow) => Some((shadow, address)),
                None => return false,
            },
            None => None,
        };
        args.refresh(list, arguments, record_bytes);
        if let Some((shadow, at)) = &count_shadow {
            shadow.refresh(list, *at, 4);
        }
        drop(refresh);
        list.begin_command();
        list.buffer_state(&args.buffer, crate::host::BUFFER_READ);
        if let Some((shadow, _)) = &count_shadow {
            list.buffer_state(&shadow.buffer, crate::host::BUFFER_READ);
        }
        let args = MeshArguments {
            gpu: args.gpu(arguments),
            count: count_shadow.as_ref().map(|(shadow, at)| shadow.gpu(*at)),
            gather: false,
        };
        self.emit_indirect_mesh(
            list,
            p,
            fallback,
            (records, stride),
            &crate::mesh_indirect::regions(&fallback.layout),
            args,
            MeshBatch::Standalone,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_indirect_mesh(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        fallback: &crate::pipeline::host::MeshFallback,
        (records, stride): (u32, u32),
        regions: &crate::mesh_indirect::Regions,
        args: MeshArguments,
        mut batch: MeshBatch<'_>,
    ) -> bool {
        use crate::mesh_indirect::{
            BatchMode, COMPUTE_STRIDE, FLAT_MAX_RECORDS, FLAT_TABLE_BYTES, FLAT_TABLE_OFFSET,
            batch_mode, draw_stride,
        };
        let (Some(signatures), Some(convert)) =
            (&fallback.signatures, crate::mesh_indirect::convert())
        else {
            once!(pipeline = %p.name, "indirect mesh fallback unavailable");
            return false;
        };
        let want = batch_mode();
        let adjacent = !matches!(batch, MeshBatch::Standalone);
        let ordered = matches!(batch, MeshBatch::WithBindingsChange(_))
            || (adjacent && matches!(fallback.adjacent, Ok(AdjacentPolicy::Ordered)));
        let flat = fallback
            .flat
            .as_ref()
            .filter(|_| {
                !ordered && want == BatchMode::Flat && (2..=FLAT_MAX_RECORDS).contains(&records)
            })
            .and_then(|(pso, parameter)| {
                let dispatch = host_signature(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH.0 as u32, 12)?;
                let draw = host_signature(D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED.0 as u32, 20)?;
                let converter = crate::mesh_indirect::convert_flat()?;
                Some((pso, *parameter, dispatch, draw, converter))
            });
        let merged_draw = (!ordered
            && !fallback.expanded
            && flat.is_none()
            && want != BatchMode::Original
            && records >= 2
            && crate::mesh_indirect::supports_merge())
        .then(|| host_signature(D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED.0 as u32, 32))
        .flatten();
        let compute_bytes = if flat.is_some() {
            256
        } else {
            (u64::from(records) * u64::from(COMPUTE_STRIDE)).next_multiple_of(256)
        };
        let command_bytes = if flat.is_some() {
            compute_bytes + u64::from(FLAT_TABLE_OFFSET + FLAT_TABLE_BYTES)
        } else {
            compute_bytes + u64::from(records) * u64::from(draw_stride(fallback.expanded))
        };
        if command_bytes > 32 << 20 {
            tracing::warn!(
                records,
                command_bytes,
                "indirect mesh fallback exceeds its 32 MiB command budget"
            );
            return false;
        }
        let (Ok(compute_offset), Ok(index_bytes)) = (
            u32::try_from(compute_bytes),
            u32::try_from(regions.index_bytes),
        ) else {
            return false;
        };
        if adjacent && !ordered && flat.is_none() && merged_draw.is_none() {
            return false;
        }
        let (Some(data), Some(commands)) = (
            list.mesh_scratch(regions.bytes),
            list.indirect_scratch(command_bytes),
        ) else {
            return false;
        };
        // The mesh converter overwrites the same scratch used by the
        // ordinary argument clamp, invalidating any cached records.
        self.window = None;
        list.keep_mesh(&data);
        list.keep_mesh(&commands);
        list.keep_mesh(&fallback.compute);
        list.keep_mesh(&signatures.compute);
        list.keep_mesh(&signatures.draw);
        let data_gpu = unsafe { data.GetGPUVirtualAddress() };
        let command_gpu = unsafe { commands.GetGPUVirtualAddress() };
        list.begin_command();
        list.buffer_state(&commands, crate::host::BUFFER_WRITE);
        let mut constants = crate::mesh_indirect::plan(
            (records, stride, args.count.is_some() && !args.gather),
            &fallback.layout,
            regions,
            fallback.expanded,
            data_gpu,
            compute_offset,
            fallback.grid.is_some(),
        );
        if args.gather {
            constants[15] |= 8;
        }
        if ordered {
            constants[15] |= 16;
        }
        if merged_draw.is_some() {
            constants[15] |= 2 | (fallback.layout.max_vertices << 8);
        }
        crate::mesh_indirect::record(
            &list.list,
            flat.as_ref().map_or(convert, |flat| flat.4),
            &constants,
            args.gpu,
            args.count,
            command_gpu,
        );
        // Cross the command boundary so BufferStates emits a UAV to
        // indirect argument transition instead of retaining write state.
        list.begin_command();
        let mut command_state = D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0 as u32;
        if flat.is_some() {
            command_state |= D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32;
        }
        list.buffer_state(&commands, command_state);
        self.host_pipeline = 0;
        self.host_roots[1] = 0;
        // Ordered batches only share conversion. Bind each record's own
        // tables and keep each draw before the next mesh dispatch.
        let iterations = if ordered { records } else { 1 };
        let calls = if ordered { 1 } else { records };
        for record in 0..iterations {
            if record != 0 {
                list.begin_command();
            }
            let snapshot = match &mut batch {
                MeshBatch::WithBindingsChange(snapshots) => Some(&mut snapshots[record as usize]),
                _ => None,
            };
            let drew = self.with_mesh_graphics(snapshot, |state| {
                if !state.bind_mesh_fallback_compute(list, p) {
                    return false;
                }
                list.buffer_state(&data, crate::host::BUFFER_WRITE);
                unsafe {
                    if let Some((pso, parameter, dispatch, _, _)) = &flat {
                        list.keep_mesh(*pso);
                        list.keep_mesh(dispatch);
                        list.list.SetPipelineState(*pso);
                        state.host_pipeline = pso.as_raw() as usize;
                        list.list.SetComputeRootShaderResourceView(
                            *parameter,
                            command_gpu + compute_bytes + u64::from(FLAT_TABLE_OFFSET),
                        );
                        for (parameter, offset) in
                            fallback
                                .outputs
                                .into_iter()
                                .zip([0, regions.indices, regions.prims])
                        {
                            list.list
                                .SetComputeRootUnorderedAccessView(parameter, data_gpu + offset);
                        }
                        list.list
                            .ExecuteIndirect(dispatch, 1, &commands, 0, None, 0);
                    } else {
                        let offset = u64::from(record) * u64::from(COMPUTE_STRIDE);
                        list.list.ExecuteIndirect(
                            &signatures.compute,
                            calls,
                            &commands,
                            offset,
                            None,
                            0,
                        );
                    }
                }
                list.begin_command();
                let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32
                    | D3D12_RESOURCE_STATE_INDEX_BUFFER.0 as u32;
                list.buffer_state(&data, read);
                if !state.prepare_for(list, false, false) {
                    return false;
                }
                state.mesh_scissor(list, true);
                unsafe {
                    list.list.SetGraphicsRootShaderResourceView(
                        fallback.inputs[1],
                        data_gpu + regions.indices,
                    );
                    list.list.SetGraphicsRootShaderResourceView(
                        fallback.inputs[2],
                        data_gpu + regions.prims,
                    );
                    list.list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
                    if !fallback.expanded {
                        list.list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                            BufferLocation: data_gpu + regions.indices,
                            SizeInBytes: index_bytes,
                            Format: DXGI_FORMAT(42),
                        }));
                    }
                    if let Some((draw, draws)) = flat
                        .as_ref()
                        .map(|(_, _, _, draw, _)| (draw, 1))
                        .or_else(|| merged_draw.as_ref().map(|draw| (draw, records)))
                    {
                        list.keep_mesh(draw);
                        list.list
                            .SetGraphicsRootShaderResourceView(fallback.inputs[0], data_gpu);
                        list.list
                            .ExecuteIndirect(draw, draws, &commands, compute_bytes, None, 0);
                    } else {
                        let offset = compute_bytes
                            + u64::from(record) * u64::from(draw_stride(fallback.expanded));
                        list.list.ExecuteIndirect(
                            &signatures.draw,
                            calls,
                            &commands,
                            offset,
                            None,
                            0,
                        );
                    }
                }
                state.mesh_scissor(list, false);
                state.set_topology(list, state.topology);
                true
            });
            if !drew {
                if record == 0 {
                    return false;
                }
                DROPPED.fetch_add(u64::from(records - record), Ordering::Relaxed);
                break;
            }
            DRAWN.fetch_add(1, Ordering::Relaxed);
        }
        if want != BatchMode::Original {
            let used = if flat.is_some() {
                BatchMode::Flat
            } else if merged_draw.is_some() {
                BatchMode::Merge
            } else {
                BatchMode::Original
            };
            crate::mesh_indirect::note_batch(records, used);
        }
        true
    }
}

#[test]
fn mesh_batch_restores_graphics_tables_after_recording() {
    let mut state = State::default();
    state.set_table(false, 2, 0x1000);
    state.set_table(true, 2, 0x2000);
    let mut first = state.graphics.clone();
    state.set_table(false, 2, 0x3000);

    let drew = state.with_mesh_graphics(Some(&mut first), |state| {
        assert!(matches!(state.graphics[2], Root::Table(0x1000)));
        assert!(matches!(state.compute[2], Root::Table(0x2000)));
        false
    });
    assert!(!drew);
    assert!(matches!(state.graphics[2], Root::Table(0x3000)));
    assert!(matches!(first[2], Root::Table(0x1000)));
}

/// Where a compute pipeline's program takes the number of its first thread
/// group (`victory_shader::emit::USER_GROUP_BASE`): the root parameter of
/// its user data and the dword in it.
fn group_base(p: &crate::pipeline::host::HostPipeline) -> Option<(u32, u32)> {
    let stage = p.stages.first().filter(|_| p.compute)?;
    let (param, _) = stage.user_data?;
    let base = RootType::Other(victory_shader::emit::USER_GROUP_BASE);
    let word = stage
        .translated()
        .host
        .user_data
        .iter()
        .find(|u| u.root == base)?;
    Some((param, word.index))
}

/// The host command signature for one argument of `kind` with records
/// `stride` bytes apart (no root arguments, so no root signature), made
/// once.
fn host_signature(kind: u32, stride: u32) -> Option<ID3D12CommandSignature> {
    static MADE: std::sync::Mutex<Vec<((u32, u32), ID3D12CommandSignature)>> =
        std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
        return Some(s.clone());
    }
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32),
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a description of one argument; no root arguments.
    let result = unsafe {
        crate::host::host()?.device.CreateCommandSignature(
            &desc,
            None::<&ID3D12RootSignature>,
            &mut signature,
        )
    };
    if let Err(e) = result {
        once!(error = %e, kind, stride, "host command signature refused");
        return None;
    }
    let signature = signature?;
    made.push(((kind, stride), signature.clone()));
    Some(signature)
}

/// Gets what a shader reads or writes through a view ready: buffer data
/// copied, textures moved to the state they need.
fn view_kind(view: &View) -> Option<ResourceType> {
    match view {
        View::Shader(..) | View::Placed(false, ..) => Some(ResourceType::Srv),
        View::Unordered(..) | View::Placed(true, ..) => Some(ResourceType::Uav),
        _ => None,
    }
}

/// The host state a depth view needs of its texture: the read state if the
/// view writes no plane the format has (the title's read-only flags), else
/// the write state.
/// shortcut: whole textures have one state, so a view that writes one of
/// two planes counts as writing.
fn depth_state(texture: &ID3D12Resource, desc: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>) -> u32 {
    // D16_UNORM and D32_FLOAT: depth formats without a stencil plane.
    const ONE_PLANE: [i32; 2] = [55, 40];
    let Some(desc) = desc else {
        return DEPTH_WRITE;
    };
    let format = if desc.Format.0 == 0 {
        // SAFETY: a live texture; a view without a format has its own.
        unsafe { texture.GetDesc() }.Format.0
    } else {
        desc.Format.0
    };
    let mut needed = D3D12_DSV_FLAG_READ_ONLY_DEPTH.0;
    if !ONE_PLANE.contains(&format) {
        needed |= D3D12_DSV_FLAG_READ_ONLY_STENCIL.0;
    }
    if desc.Flags.0 & needed == needed {
        DEPTH_READ
    } else {
        DEPTH_WRITE
    }
}

fn readable(list: &HostList, kind: ResourceType, view: &View) {
    const UNORDERED_ACCESS: u32 = 0x8;
    let placed = crate::descriptor::host::placed_texture(view);
    let view = placed.as_ref().unwrap_or(view);
    // Buffer views read title memory: their range is copied at submission;
    // what shaders write through unordered access goes back to it after.
    if let Some((shadow, address, len)) = crate::descriptor::host::buffer_copy(view) {
        shadow.refresh(list, address, len);
        list.buffer_state(
            &shadow.buffer,
            if kind == ResourceType::Uav {
                crate::host::BUFFER_WRITE
            } else {
                crate::host::BUFFER_READ
            },
        );
        if kind == ResourceType::Uav {
            // A shader that cannot store to buffers leaves the range as
            // the title has it: nothing to find afterwards.
            if STORES.get() || !write_skip() {
                shadow.gpu_writes(list, address, len);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOut, 1);
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOutBytes, len);
                }
            }
        }
    }
    match (view, kind) {
        (View::Shader(resource, _), ResourceType::Srv) => {
            // A view the title placed, in another format, in the memory of
            // a texture the host writes: that texture's texels, copied on
            // the host (title memory does not have them).
            let aliased = crate::resource::alias_of(*resource as This)
                .is_some_and(|source| crate::texture::alias(list, *resource as This, source));
            if !aliased
                && let Some(t) = crate::resource::host_resource(*resource as This)
                && crate::texture::title_written(t)
            {
                // Of a texture the title placed, the mips the view shows.
                let first = match (&placed, view) {
                    (Some(_), View::Shader(_, Some(desc))) => crate::resource::first_mip(desc),
                    _ => 0,
                };
                crate::texture::upload_from(list, *resource as This, t, first);
            }
            // A depth texture shaders also write: what they wrote, first.
            list.twin_use(*resource as This, false, false);
            // The depth target the draw only tests is read in both ways at
            // once: both read states, which its preparation asks for too.
            let (tested, _) = TESTED_DEPTH.get();
            let state = if tested != 0 && tested == *resource {
                TESTED_DEPTH.set((tested, true));
                DEPTH_READ | SHADER_RESOURCE
            } else {
                SHADER_RESOURCE
            };
            crate::list::ensure_state(list, *resource as This, state);
            #[cfg(feature = "diagnostics")]
            if let Some(t) = crate::resource::host_resource(*resource as This) {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                if d.Flags.0 & 7 == 0 {
                    tracing::debug!(
                        resource = format_args!("{resource:#x}"),
                        ?d,
                        "a shader reads a texture the title fills"
                    );
                }
            }
        }
        (View::Unordered(resource, _, _), ResourceType::Uav) => {
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(*resource as This);
            list.texture_written(*resource as This);
            // Unordered access to a depth texture is its colour twin's.
            if !list.twin_use(*resource as This, true, true) {
                crate::list::ensure_state(list, *resource as This, UNORDERED_ACCESS);
            }
        }
        _ => {}
    }
}

/// A view in a few words (diagnostics builds).
#[cfg(feature = "diagnostics")]
fn describe(view: Option<&View>) -> String {
    let texture = |r: This| {
        crate::resource::host_made(r).map(|t| {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            format!(
                "{}x{} f{} flags {:#x} of {r:?}",
                d.Width, d.Height, d.Format.0, d.Flags.0
            )
        })
    };
    match view {
        None => "no view".into(),
        Some(v @ View::Shader(r, _)) => texture(*r as This)
            .unwrap_or_else(|| format!("buffer {:?}", crate::descriptor::host::buffer_range(v))),
        Some(v @ View::Unordered(r, ..)) => match texture(*r as This) {
            Some(t) => format!("uav texture {t}"),
            None => format!(
                "uav resource {r:#x} buffer {:?}",
                crate::descriptor::host::buffer_range(v)
            ),
        },
        Some(View::Placed(u, r, d)) => format!(
            "placed uav={u} dim {} {}x{} f{} layout {:#x} at {:#x}",
            r[0],
            u64::from(r[4]) | u64::from(r[5]) << 32,
            r[6],
            r[8],
            r[11],
            u64::from(d[10]) | u64::from(d[11]) << 32
        ),
        // The first four values, as a colour rectangle's constants are.
        Some(View::Constant(address, size))
            if *size >= 16 && crate::texture::committed(*address as *const u8, 16) =>
        {
            // SAFETY: 16 committed bytes of title memory.
            let v = unsafe { (*address as *const [f32; 4]).read_unaligned() };
            format!("Constant({address:#x}, {size}) {v:?}")
        }
        Some(v) => format!("{v:?}").chars().take(60).collect(),
    }
}

/// The console's own primitive topologies.
const TRIANGLE_FAN: u32 = 6;
const RECTANGLES: u32 = 17;
const LINE_LOOP: u32 = 18;
const QUADS: u32 = 19;
const QUAD_STRIP: u32 = 20;

/// Fixed-function state, straight onto the host list.
pub(crate) fn viewports(list: &HostList, viewports: &[D3D12_VIEWPORT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetViewports(viewports) };
}

pub(crate) fn scissors(list: &HostList, rects: &[RECT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetScissorRects(rects) };
}

pub(crate) fn blend_factor(list: &HostList, factor: Option<&[f32; 4]>) {
    // SAFETY: an open list.
    unsafe { list.list.OMSetBlendFactor(factor) };
}

pub(crate) fn stencil_ref(list: &HostList, reference: u32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("STENCIL REF {reference:#x}")
    });
    // SAFETY: an open list.
    unsafe { list.list.OMSetStencilRef(reference) };
}

pub(crate) fn depth_bounds(list: &HostList, min: f32, max: f32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("DEPTH BOUNDS {min}..{max}")
    });
    if crate::host::host().is_some_and(|host| host.depth_bounds())
        && let Ok(list) = list.list.cast::<ID3D12GraphicsCommandList1>()
    {
        // SAFETY: this is an open list on a device that supports depth bounds.
        unsafe { list.OMSetDepthBounds(min, max) };
    }
}

#[cfg(test)]
mod address_tests {
    use super::*;

    #[test]
    fn structure_view_without_resource_supplies_both_address_words() {
        use victory_shader::emit::USER_VIEW_ADDRESS;
        let mut slots = [0u32; 32];
        let table = slots.as_mut_ptr() as u64;
        let address = 0x9_abcd_1240u64;
        let mut desc = [0u32; 10];
        desc[1] = 11;
        desc[4] = address as u32;
        desc[5] = (address >> 32) as u32;
        crate::descriptor::create_srv(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &desc,
            table + 16,
        );
        for compute in [false, true] {
            let mut state = State::default();
            state.set_table(compute, 3, table);
            assert_eq!(
                state.host_word(compute, USER_VIEW_ADDRESS, 3, 4, None),
                address as u32
            );
            assert_eq!(
                state.host_word(compute, USER_VIEW_ADDRESS + 1, 3, 4, None),
                (address >> 32) as u32
            );
        }
    }
}
