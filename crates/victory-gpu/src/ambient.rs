#![allow(dead_code)]
//! A stand-in for the indirect light the title traces rays for.
//!
//! With the ray-tracing structure builder off (`crate::pipeline::builder_runs`)
//! the title's rays find nothing. Its program that resolves the diffuse light
//! of its screen probes (`CS_ScreenProbes_TemporalResolve_*`) then leaves the
//! sky's light outdoors, nothing indoors (walls are black where no lamp or
//! sun reaches) and, in blocks of the picture's tiles, what the probes'
//! memory held. Right after that program the light is raised to an estimate
//! and bounded by a multiple of it.
//!
//! That a stand-in can be put there, and in which of the program's images,
//! is beloooo's find (VIctory-Belobug-AMD, 06031237, 4f45ab88, cd9f78ce,
//! GPL-3.0-or-later), which puts a constant there, shaded in creases from the
//! scene's depth. The estimate here is worked out from the frame instead, so
//! it follows the hour, the room and its lamps by itself: the light the
//! visible surfaces send out (the title keeps it for its own screen traces:
//! `CS_CacheScreenSpaceRadiance`, the frame before) is averaged in 64x36
//! cells, and every point gets the mean of the cells weighted by the share of
//! its surroundings they cover, as a directional value (first-order harmonics
//! at 160x90 points, taken between them by depth). Non-RT diffuse uses
//! 80x45 spatial probes; optional history tracing is experimental.
//!
//! What it assumes: what is not on screen sends out what is (with a slow
//! mean of the last seconds, so that turning into a dark corner is not black
//! at once). No occlusion but the creases'.
//!
//! With the builder running the title's rays find something and its traced
//! diffuse light is its own; but while the structures its rays walk are
//! partly wrong, that light flickers and goes black indoors (walls and
//! ceilings under lit lamps). `VICTORY_AMBIENT_RT=<least>,<most>` (off by
//! default, [`rt_band`]) keeps the diffuse stand-in on with rays too, and
//! keeps what the resolve left between `least` and `most` times the
//! estimate (`VICTORY_AMBIENT`'s share: without one, or with a constant,
//! the band does nothing); reflections and the air stay the title's then,
//! and `VICTORY_PROBE_NEUTRAL` does not replace the traced light.
//! From avatarmanz/VIctory-7900XTX 77137b9 and 126acb3 (GPL-3.0-or-later),
//! which ships it at 0.7,1.5.
//!
//! `VICTORY_AMBIENT`:
//! - unset or `0`/`off`: the title's own output.
//! - a number: that share of the estimate (1: all of it).
//! - `constant:<level>`: the constant, as beloooo's fork has it.
//!
//! `VICTORY_PROBE_NEUTRAL=<level>` replaces diffuse screen-probe light with
//! neutral irradiance (positive finite, capped at 2; unset/0: unchanged).
//! This opt-in workaround removes stale flashing colour and valid indirect
//! colour alike. It follows only direct, nonempty diffuse resolves, requires
//! the existing stand-in to be enabled, and does not read depth or UI pixels.
//!
//! `VICTORY_AMBIENT_SHADE=<strength>,<radius in metres>` sets the creases.
//! `VICTORY_AMBIENT_ONCE=1`: one bounce of the title's own light, without the
//! stand-in's light coming back to it ([`once`]).
//!
//! The air of a room is lit by the same probes: without rays they hold the
//! sky's light indoors too, a brown veil at sunset. `VICTORY_AMBIENT_AIR`
//! bounds what the air scatters by a multiple of the light around.
//!
//! Reflections are traced too, at half the picture's size: rays the
//! title's screen-space march resolves (`CS_ResolveScreenSpace`) take the
//! light seen on screen; the others go to the structures, find nothing, and
//! `CS_RayMiss` gives each the sky's light from the sky's cube maps (in a
//! cutscene frame, capture haze2: 10 to 30 against 0.01 to 0.1 for the room
//! the eyes and floors are in, and blue). `VICTORY_AMBIENT_SPECULAR` puts in,
//! right after that program, the same estimate taken along the reflected
//! direction ([`Role::Miss`]); the screen-space resolve that comes next
//! still writes what it found over it.

use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

/// Programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the diffuse light.
    Resolve,
    /// Keeps the light visible surfaces send out.
    Radiance,
    /// Adds the lamps' light to what the air scatters (the last program
    /// that writes that volume before it is summed up along the view).
    Air,
    /// Filters the light transparent surfaces and particles get, a volume
    /// before the eye (`CS_SpatialFilterAlpha`, the last program that writes
    /// it; `VICTORY_AMBIENT_ALPHA`).
    Alpha,
    /// Gives the reflection rays that found nothing the sky's light
    /// (`CS_RayMiss`, not `CS_RayMiss_Volumetrics` nor the screen probes').
    Miss,
}

pub(crate) fn output_view_valid(
    role: Role,
    dimension: u32,
    format: u32,
    width: u64,
    height: u32,
    slices: u16,
    samples: u32,
    view: Option<[u32; 10]>,
) -> bool {
    if width == 0 || width > u64::from(u32::MAX) || height == 0 || slices == 0 || samples != 1 {
        return false;
    }
    let volume = matches!(role, Role::Air | Role::Alpha);
    if dimension != (if volume { 4 } else { 3 }) || (!volume && slices != 1) {
        return false;
    }
    let compatible = match role {
        Role::Resolve => format == 42,
        Role::Radiance => format == 26,
        Role::Miss | Role::Air | Role::Alpha => matches!(format, 2 | 10 | 26),
    };
    if !compatible {
        return false;
    }
    view.is_none_or(|v| {
        crate::resource::pc_format(v[0]) == format
            && v[1] == (if volume { 8 } else { 4 })
            && v[2] == 0
            && v[3] == 0
            && (!volume || v[4] == u32::MAX || v[4] == u32::from(slices))
    })
}

#[cfg(test)]
#[test]
fn output_views_match_native_ambient_shader_types() {
    let check =
        |role, dim, fmt, slices, v| output_view_valid(role, dim, fmt, 1920, 1080, slices, 1, v);
    for (role, format) in [(Role::Resolve, 42), (Role::Radiance, 26), (Role::Miss, 26)] {
        assert!(check(role, 3, format, 1, None));
        assert!(!check(role, 4, format, 1, None));
        assert!(!check(role, 3, format, 2, None));
        assert!(!check(role, 3, 28, 1, None));
        let mut v = [0; 10];
        v[0] = format;
        v[1] = 4;
        assert!(check(role, 3, format, 1, Some(v)));
        v[2] = 1;
        assert!(!check(role, 3, format, 1, Some(v)));
    }
    for role in [Role::Air, Role::Alpha] {
        let mut v = [0; 10];
        v[0] = 26;
        v[1] = 8;
        v[4] = 16;
        assert!(check(role, 4, 26, 16, Some(v)));
        assert!(!check(role, 3, 26, 16, None));
        v[4] = 8;
        assert!(!check(role, 4, 26, 16, Some(v)));
    }
    assert!(!output_view_valid(Role::Miss, 3, 26, 0, 1080, 1, 1, None));
    assert!(!output_view_valid(
        Role::Miss,
        3,
        26,
        1920,
        1080,
        1,
        4,
        None
    ));
}

/// The program's part in this, by its name in the container.
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve)
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if has(b"CS_SpatialFilterAlpha") {
        Some(Role::Alpha)
    } else if is_miss(container) {
        Some(Role::Miss)
    } else {
        None
    }
}

/// `CS_RayMiss_` and the eight hex digits of a variant's hash.
fn is_miss(container: &[u8]) -> bool {
    const NAME: &[u8] = b"CS_RayMiss_";
    container.windows(NAME.len() + 9).any(|w| {
        w.starts_with(NAME)
            && w[NAME.len()..NAME.len() + 8]
                .iter()
                .all(u8::is_ascii_hexdigit)
            && w[NAME.len() + 8] == b'_'
    })
}

/// Where the resolve writes the diffuse light (R9G9B9E5 as 32-bit integers)
/// and reads the scene's depth, and where the other writes the light of
/// visible surfaces: root parameter and place in its table, in dwords.
pub(crate) const LIGHT: (u8, u32) = (1, 176);
pub(crate) const DEPTH: (u8, u32) = (0, 464);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);
/// Where the light the air scatters is.
pub(crate) const AIR: (u8, u32) = (1, 32);
/// Where `CS_SpatialFilterAlpha` writes the light of transparent surfaces and
/// particles (a volume of R11G11B10).
pub(crate) const ALPHA: (u8, u32) = (1, 24);
/// Where the miss program writes the reflected light (R11G11B10, half the
/// picture's size) and where it reads the depth it is given (a 32-bit depth
/// of the picture's size).
pub(crate) const MISS_LIGHT: (u8, u32) = (1, 104);
pub(crate) const MISS_DEPTH: (u8, u32) = (0, 1000);
/// The miss program's first root constant: which surfaces its rays are of.
pub(crate) const MISS_OPAQUE: u32 = 0;
pub(crate) const MISS_ALPHA: u32 = 1;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Set {
    Off,
    Estimate(f32),
    Constant(f32),
}

fn parse(set: &str) -> Set {
    let set = set.trim();
    let number = |t: &str| {
        t.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    match set.strip_prefix("constant:") {
        Some(level) => number(level).map_or(Set::Off, Set::Constant),
        None => number(set).map_or(Set::Off, Set::Estimate),
    }
}

fn set() -> Set {
    static SET: OnceLock<Set> = OnceLock::new();
    *SET.get_or_init(|| {
        if let Ok(val) = std::env::var("VICTORY_AMBIENT") {
            return parse(&val);
        }
        if !crate::rt::on() {
            tracing::info!(
                "ambient fallback: enabled automatically at 0.72 (once=0, hold=0.45, floor={}, alpha=0.5, air_room=1, aside=1; set VICTORY_AMBIENT=0 to disable)",
                floor_level()
            );
            return Set::Estimate(0.72);
        }
        Set::Off
    })
}

/// Whether the stand-in runs after the title's program of `role`: set, and
/// the title's rays find nothing; or, with them, the band asked for, the
/// estimate on and the program one of the diffuse light's ([`runs`]). With
/// no stand-in set the builder is not asked (asking it can make its
/// pipelines).
pub(crate) fn on(role: Role) -> bool {
    let set = set();
    if set == Set::Off && specular().is_none() {
        return false;
    }
    let builder = crate::rt::on();
    runs(
        role,
        true,
        matches!(set, Set::Estimate(_)),
        builder,
        builder && band_now().is_some(),
    )
}

/// [`on`] from what it depends on: `any` stand-in set, the diffuse one an
/// `estimate`, the `builder` running, the `band` asked for. Frames where the
/// builder rests count as frames without rays, as for `VICTORY_AMBIENT`.
fn runs(role: Role, any: bool, estimate: bool, builder: bool, band: bool) -> bool {
    if builder {
        band && estimate && matches!(role, Role::Resolve | Role::Radiance)
    } else {
        any
    }
}

/// With ray tracing (`VICTORY_AMBIENT_RT=<least>,<most>`; unset: off, the
/// title's own light whenever the builder runs): the diffuse light the
/// title's resolve leaves is kept between `least` and `most` times the
/// estimate, its detail inside the band, its swings and black rooms not.
/// The estimate is `VICTORY_AMBIENT`'s share (`darner play` sets 0.8): with
/// it unset or a constant, the band does nothing, and says so once.
/// (77137b9's third field, a share of its own, is not taken.)
#[derive(Clone, Copy, PartialEq, Debug)]
struct Band {
    least: f32,
    most: f32,
}

/// What `VICTORY_AMBIENT_RT` is when only `VICTORY_AB` names it.
#[cfg(feature = "diagnostics")]
const BAND: Band = Band {
    least: 0.7,
    most: 1.5,
};

fn parse_band(set: &str) -> Option<Band> {
    let mut parts = set.split(',').map(|p| {
        p.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
    });
    let least = parts.next().flatten()?;
    // The top is never under the floor; a missing top is four times, as without rays.
    let most = parts.next().flatten().unwrap_or(4.0).max(least).max(1e-3);
    Some(Band { least, most })
}

fn rt_band() -> Option<Band> {
    static SET: OnceLock<Option<Band>> = OnceLock::new();
    *SET.get_or_init(|| {
        let text = std::env::var("VICTORY_AMBIENT_RT").ok()?;
        let Some(band) = parse_band(&text) else {
            tracing::warn!(set = %text, "VICTORY_AMBIENT_RT is not <least>,<most>: no band");
            return None;
        };
        if !matches!(set(), Set::Estimate(_)) {
            tracing::warn!(
                "VICTORY_AMBIENT_RT needs VICTORY_AMBIENT=<share> (the estimate): no band"
            );
            return None;
        }
        if text.split(',').count() > 2 {
            tracing::warn!(set = %text, "VICTORY_AMBIENT_RT: only <least>,<most> are taken");
        }
        tracing::info!(
            least = band.least,
            most = band.most,
            "the stand-in keeps the traced indirect light in a band (VICTORY_AMBIENT_RT)"
        );
        Some(band)
    })
}

/// The band now: with `VICTORY_AB` naming `VICTORY_AMBIENT_RT` (diagnostics
/// builds), on and off while the title runs, at its value or 0.7,1.5.
fn band_now() -> Option<Band> {
    rt_band()
}

/// The multiples of the estimate the title's leftover light is kept
/// between ([`bounds_of`]).
/// `VICTORY_AMBIENT_HOLD=<share>` (0 to 0.9; unset or 0: off): how much of a
/// point's light comes from the room's slow mean instead of what is on screen
/// now (0.2 without it), with the mean falling four times slower than it
/// rises. For rooms that go dark when their lamp leaves the view (#305).
fn hold() -> f32 {
    static HOLD: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *HOLD.get_or_init(|| {
        let share = match std::env::var("VICTORY_AMBIENT_HOLD") {
            Ok(v) => v.trim().parse::<f32>().ok().unwrap_or(0.0),
            Err(_) if !crate::rt::on() => 0.45,
            Err(_) => 0.0,
        };
        let share = if share.is_finite() {
            share.clamp(0.0, 0.9)
        } else {
            0.0
        };
        if share > 0.0 {
            tracing::info!(
                share,
                "the stand-in holds the room's light (VICTORY_AMBIENT_HOLD)"
            );
        }
        share
    })
}

fn bounds() -> (f32, f32) {
    match band_now() {
        Some(band) => bounds_of(Some(band), crate::rt::on()),
        None => bounds_of(None, false),
    }
}

/// With rays and a band, the band's; else at least the estimate and at most
/// four times it.
fn bounds_of(band: Option<Band>, builder: bool) -> (f32, f32) {
    match band {
        Some(b) if builder => (b.least, b.most),
        _ => (1.0, 4.0),
    }
}

/// `VICTORY_AMBIENT_SPECULAR=<share>[,<sky>]`: reflections whose rays found
/// nothing take `share` of the estimate along the reflected direction
/// instead of the sky's light; `sky` (0 to 1, 0 if not given) of them stays
/// the title's sky, made no brighter than the estimate. Unset or 0: the
/// title's sky.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Specular {
    share: f32,
    sky: f32,
}

fn parse_specular(set: &str) -> Option<Specular> {
    let mut parts = set
        .split(',')
        .map(|t| t.trim().parse::<f32>().ok().filter(|v| v.is_finite()));
    let share = parts.next().flatten().filter(|v| *v > 0.0)?;
    let sky = parts.next().flatten().map_or(0.0, |v| v.clamp(0.0, 1.0));
    Some(Specular { share, sky })
}

/// Whether the reflection stand-in is asked for (`VICTORY_AMBIENT_SPECULAR`): only then does
/// anything follow a dispatch of the miss program.
pub(crate) fn specular_on() -> bool {
    specular().is_some()
}

fn specular() -> Option<Specular> {
    static SET: OnceLock<Option<Specular>> = OnceLock::new();
    *SET.get_or_init(|| {
        if let Ok(val) = std::env::var("VICTORY_AMBIENT_SPECULAR") {
            return parse_specular(&val);
        }
        if !crate::rt::on() {
            tracing::info!(
                "ambient specular fallback: enabled automatically at 0.75,0.0 (stable depth-free fill=1; set VICTORY_AMBIENT_SPECULAR=0 to disable)"
            );
            return Some(Specular { share: 0.75, sky: 0.0 });
        }
        None
    })
}

/// `VICTORY_AMBIENT_ONCE=1`: the estimate is one bounce of the light the
/// title's own lighting put there, not of the stand-in's too.
///
/// The light the visible surfaces send out (the estimate's source) is that of
/// the frame before, which the stand-in had raised: its own light comes back
/// to it, reflected. With a share `level` of what surfaces send out, and
/// surfaces sending out a share `a` of the light they get (`e` their own),
/// the light settles at `level * e / (1 - level * a)` instead of
/// `level * (a * l + e)`: at 0.8 and walls that send out 0.6, 1.9 times
/// one bounce, more near pale surfaces and lamps (the overexposed rooms).
/// With this switch the raise notes, at the 25 places of each cell that the
/// next keep reads, which share of the light there is the title's own; the
/// keep counts each place's light by that share. Light that is the
/// surface's own (lamps) is counted down as well where the stand-in raised
/// it: shortcut, no albedo to tell the two apart.
fn once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_AMBIENT_ONCE").is_some_and(|v| v == "1"))
}

/// The most the air scatters, as a multiple of the light around
/// (`VICTORY_AMBIENT_AIR=<multiple>`; unset or 0: what the title has).
fn air() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| {
        if let Ok(set) = std::env::var("VICTORY_AMBIENT_AIR") {
            return set
                .trim()
                .parse()
                .ok()
                .filter(|v: &f32| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0);
        }
        if !crate::rt::on() { 1.0 } else { 0.0 }
    })
}

/// The most light transparent surfaces and particles get from their volume,
/// as a multiple of the light around (`VICTORY_AMBIENT_ALPHA=<multiple>`;
/// unset: 1, on; 0: what the title has; [`Role::Alpha`]).
fn alpha() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| {
        if let Ok(set) = std::env::var("VICTORY_AMBIENT_ALPHA") {
            return alpha_from(&set);
        }
        if !crate::rt::on() { 0.5 } else { 1.0 }
    })
}

/// [`alpha`] from its setting: a finite multiple over 0, else 0 (off).
fn alpha_from(set: &str) -> f32 {
    set.trim()
        .parse()
        .ok()
        .filter(|v: &f32| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0)
}

/// Opt-in chromatic probe-garbage scrub (`VICTORY_AMBIENT_CHROMA_SCRUB=1`; off
/// by default): drops acid-green and electric-cyan spikes left by unbuilt or
/// stale screen probes on thin foliage edges while preserving neutral daylight,
/// blue sky, coastal/deep water tones, warm lighting, and natural foliage
/// bounce.
fn chroma_scrub() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        chroma_scrub_for(std::env::var_os("VICTORY_AMBIENT_CHROMA_SCRUB").as_deref())
    })
}

fn chroma_scrub_for(env: Option<&std::ffi::OsStr>) -> bool {
    env.is_some_and(|v| v == "1")
}

/// Strength and radius of the creases' shade.
fn shade() -> [f32; 2] {
    static SET: OnceLock<[f32; 2]> = OnceLock::new();
    *SET.get_or_init(|| {
        let mut shade = [1.0, 0.6];
        let set = std::env::var("VICTORY_AMBIENT_SHADE").unwrap_or_default();
        for (to, v) in shade.iter_mut().zip(set.split(',')) {
            if let Ok(v) = v.trim().parse() {
                *to = v;
            }
        }
        shade
    })
}

const SOURCE: &str = include_str!("ambient.hlsl");

/// The passes' root constants (the `Set` cbuffer of [`SOURCE`]), and the
/// places in them of the band's top and floor (`most`, `least`).
const WORDS: usize = 40;
const MOST: usize = 9;
const LEAST: usize = 13;

/// Bytes of the cells' buffer and of the points'.
const CELLS: u64 = 64 * 36;
const CELL_BYTES: u64 = (2 * CELLS
    + 1
    + 25 * CELLS
    + 12
    + 2 * 320 * 180
    + 80 * 45
    + 4
    + 2 * (CELLS / 4)
    + 2 * CELLS
    + 1
    + 12
    + 2 * CELLS
    + 3
    + 8
    + 80 * 45
    + 160 * 90)
    * 16;
// Includes the readiness element at POINTS_READY in the shaders.
const POINT_BYTES: u64 = (160 * 90 * 3 + 1) * 16;

/// `VICTORY_AMBIENT_AIR_ROOM=1` (off by default; read once, when the passes are made): the air
/// pass (`clear_air`, after the title's local-light inscattering volume) holds the air near the
/// camera to the lesser of the room's light and the light of the surface seen in that direction,
/// instead of the room's light alone. Without it, in a dark interior whose room mean is raised by a
/// menu's white text, a lamp or the outdoors of the last seconds, the near air may glow up to that
/// mean: a milky green veil over garages, bedrooms at night and the wardrobe and mod-shop menus with
/// ray tracing off (old GitHub issue #1395). Towards a bright window the cap still rises with the
/// distance to the window's light, so daylight haze and sunbeams outdoors stay. Port of
/// dheerajc8073's fork commit 23e8243c3, where it was unconditional.
/// Minimum indirect GI floor for non-RT dark cutscenes (`VICTORY_AMBIENT_FLOOR`;
/// defaults to 0.15 when ray tracing is off, scaled by scene luminance so
/// the floor varies with the estimated scene luminance).
fn floor_level() -> f32 {
    static FLOOR: OnceLock<f32> = OnceLock::new();
    *FLOOR.get_or_init(|| {
        if let Ok(v) = std::env::var("VICTORY_AMBIENT_FLOOR") {
            return v
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .unwrap_or(0.0);
        }
        if !crate::rt::on() { 0.15 } else { 0.0 }
    })
}

fn air_room_asked() -> bool {
    match std::env::var_os("VICTORY_AMBIENT_AIR_ROOM") {
        Some(v) => v == "1",
        None => !crate::rt::on(),
    }
}

struct HybridPass {
    snapshot: ID3D12PipelineState,
    link: ID3D12PipelineState,
    trace: ID3D12PipelineState,
}

struct PerfPass {
    gather: ID3D12PipelineState,
    raise: ID3D12PipelineState,
    probes: u32,
}

struct WorldPass {
    keep: ID3D12PipelineState,
    place: ID3D12PipelineState,
    update: ID3D12PipelineState,
    reflect: ID3D12PipelineState,
    bound: ID3D12PipelineState,
}

pub(crate) fn world_cache_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_AMBIENT_WORLD_CACHE").is_some_and(|v| v == "1"))
}

struct Pass {
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    compact: Option<ID3D12PipelineState>,
    perf: Option<PerfPass>,
    hybrid: Option<HybridPass>,
    world: Option<WorldPass>,
    raise: ID3D12PipelineState,
    raise_without_depth: Option<ID3D12PipelineState>,
    air: ID3D12PipelineState,
    reflect: Option<ID3D12PipelineState>,
    /// `None`: it did not compile (the others stand all the same).
    bound: Option<ID3D12PipelineState>,
    cells: ID3D12Resource,
    points: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn turn_hold_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VICTORY_AMBIENT_TURN_HOLD").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        })
    })
}

// Exact variants only. Custom defines and tuning retain runtime compilation.
include!(concat!(env!("OUT_DIR"), "/ambient_passes.rs"));

fn make(
    device: &ID3D12Device,
    buffer: impl Fn(u64) -> Option<ID3D12Resource>,
) -> windows::core::Result<Pass> {
    let mut root: Option<ID3D12RootSignature> = None;
    let turn_hold_def = if turn_hold_enabled() {
        "#define TURN_HOLD\n"
    } else {
        ""
    };
    let stable = std::env::var("VICTORY_AMBIENT_STABLE").as_deref() == Ok("1");
    let tint = std::env::var("VICTORY_AMBIENT_TINTED_FILL").as_deref() == Ok("1");
    let use_dxil = crate::vendor::wine_runtime()
        && turn_hold_def.is_empty()
        && hold() == 0.45
        && floor_level() == 0.15;
    let mut pipeline = |part: &str,
                        entry: windows::core::PCSTR|
     -> windows::core::Result<ID3D12PipelineState> {
        // SAFETY: all entry points below are static, NUL-terminated literals.
        let name = unsafe { entry.as_bytes() };
        let variant;
        let part = if stable && part.starts_with("KEEP") {
            variant = format!("{part}\n#define STABLE_AMBIENT");
            &variant
        } else if tint && part.starts_with("RAISE") {
            variant = format!("{part}\n#define TINTED_FILL");
            &variant
        } else {
            part
        };
        let compiled;
        let code = if use_dxil && let Some(bytes) = ambient_dxil(part, name) {
            bytes
        } else {
            compiled = crate::host::compile(
                &format!(
                    "#define {part}\n{turn_hold_def}#define HOLD {:?}\n#define FLOOR {:?}\n{SOURCE}",
                    hold(),
                    floor_level()
                ),
                entry,
                s!("cs_5_1"),
            )?;
            compiled.as_slice()
        };
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            };
            device
                .CreateComputePipelineState(&desc)
                .inspect_err(|error| {
                    tracing::warn!(part, %error, "ambient compute pipeline creation failed");
                })
        }
    };
    let keep = pipeline("KEEP", s!("keep"))?;
    let mean = pipeline("KEEP", s!("mean"))?;
    let (place, gather, compact) =
        if std::env::var_os("VICTORY_AMBIENT_COHERENT_GATHER").is_some_and(|v| v == "1") {
            match (
                pipeline("PLACE\n#define COHERENT_GATHER", s!("place")),
                pipeline("GATHER\n#define COHERENT_GATHER", s!("gather")),
                pipeline("COMPACT_CELLS", s!("compact_cells")),
            ) {
                (Ok(place), Ok(gather), Ok(compact)) => (place, gather, Some(compact)),
                _ => (
                    pipeline("PLACE", s!("place"))?,
                    pipeline("GATHER", s!("gather"))?,
                    None,
                ),
            }
        } else {
            (
                pipeline("PLACE", s!("place"))?,
                pipeline("GATHER", s!("gather"))?,
                None,
            )
        };
    let probes = match std::env::var("VICTORY_AMBIENT_PROBE_GRID").as_deref() {
        Ok("48") => 48,
        Ok("64") => 64,
        _ => 80,
    };
    let fast_resolve = std::env::var_os("VICTORY_AMBIENT_FAST_RESOLVE").is_some_and(|v| v == "1");
    let ao_taps = match std::env::var("VICTORY_AMBIENT_AO_TAPS").as_deref() {
        Ok("6") => 6,
        Ok("8") => 8,
        _ => 12,
    };
    let perf = if (fast_resolve || probes != 80 || ao_taps != 12) && !crate::rt::on() {
        (|| -> windows::core::Result<PerfPass> {
            let mut gather_define = format!("GATHER\n#define PERF_PROBES {probes}");
            if compact.is_some() { gather_define.push_str("\n#define COHERENT_GATHER"); }
            if fast_resolve { gather_define.push_str("\n#define PROBE_Z_CACHE"); }
            let mut raise_define = format!("RAISE\n#define AO_TAPS {ao_taps}");
            if fast_resolve { raise_define.push_str("\n#define PROBE_Z_CACHE\n#define FAST_RESOLVE"); }
            Ok(PerfPass {
                gather: pipeline(&gather_define, s!("gather"))?,
                raise: pipeline(&raise_define, s!("raise"))?,
                probes,
            })
        })().inspect_err(|e| tracing::warn!(error=%e, "optimized probe pipelines not available; keeping original grid")).ok()
    } else {
        None
    };
    let world = if world_cache_asked() && !crate::rt::on() {
        (|| -> windows::core::Result<WorldPass> {
            Ok(WorldPass {
                keep: pipeline("KEEP\n#define WORLD_CACHE", s!("keep"))?,
                place: pipeline(if compact.is_some() { "PLACE\n#define WORLD_CACHE\n#define COHERENT_GATHER" } else { "PLACE\n#define WORLD_CACHE" }, s!("place"))?,
                update: pipeline("WORLD_UPDATE", s!("world_update"))?,
                reflect: pipeline("WORLD_REFLECT", s!("world_reflect"))?,
                bound: pipeline(if specular().is_some_and(|s| s.sky > 0.0) { "BOUND\n#define WORLD_BOUND\n#define BOUND_SKY" } else { "BOUND\n#define WORLD_BOUND" }, s!("bound_light"))?,
            })
        })().inspect_err(|e| tracing::warn!(error = %e, "world lighting cache unavailable; keeping neutral reflection fill")).ok()
    } else {
        None
    };
    let hybrid = if std::env::var_os("VICTORY_AMBIENT_HISTORY").is_some_and(|v| v == "1") {
        (|| -> windows::core::Result<HybridPass> {
        Ok(HybridPass {
            snapshot: pipeline("SNAPSHOT", s!("snapshot"))?,
            link: pipeline("LINK_HISTORY", s!("link_history"))?,
            trace: pipeline("TRACE_DIFFUSE", s!("trace_diffuse"))?,
        })
    })().inspect_err(|e| tracing::warn!(error = %e, "no history-aware diffuse light; keeping the spatial estimate")).ok()
    } else {
        None
    };
    let raise = pipeline("RAISE", s!("raise"))?;
    let raise_without_depth = if crate::vendor::radeon_translation()
        && victory_shader::emit::mesh_emulation()
        && !crate::rt::on()
    {
        pipeline("RAISE", s!("raise_without_depth"))
            .inspect_err(|error| tracing::warn!(%error, "depth-free diffuse recovery unavailable"))
            .ok()
    } else {
        None
    };
    let air = pipeline(
        if air_room_asked() {
            "AIR\n#define AIR_ROOM"
        } else {
            "AIR"
        },
        s!("clear_air"),
    )?;
    let reflect = if fill_asked() {
        None
    } else {
        pipeline("REFLECT", s!("reflect_light")).ok()
    };
    let bound = if specular().is_some_and(|s| s.sky > 0.0) {
        pipeline("BOUND\n#define BOUND_SKY", s!("bound_light"))
            .or_else(|_| pipeline("BOUND", s!("bound_light")))
    } else {
        pipeline("BOUND", s!("bound_light"))
    }
    .inspect_err(
        |e| tracing::warn!(error = %e, "no stand-in for reflections without the scene's depth"),
    )
    .ok();
    let made = |bytes| buffer(bytes).ok_or_else(windows::core::Error::empty);
    Ok(Pass {
        root: root.ok_or_else(windows::core::Error::empty)?,
        keep,
        mean,
        place,
        gather,
        compact,
        perf,
        hybrid,
        world,
        raise,
        raise_without_depth,
        air,
        reflect,
        bound,
        cells: made(CELL_BYTES)?,
        points: made(POINT_BYTES)?,
    })
}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

fn build() -> Option<Pass> {
    let host = host()?;
    // Readiness starts at zero in fresh committed buffers.
    make(&host.device, |bytes| host.uav_buffer_now(bytes))
        .inspect_err(|e| tracing::warn!(error = %e, "no stand-in for the indirect light"))
        .ok()
}

/// Whether the passes are made by a thread of ours and left out until they
/// are (`VICTORY_AMBIENT_ASIDE=1`). Made by the list thread that first wants
/// them, the seven creations took the driver as long as the title's own
/// pipelines in a run with an empty cache, tens of seconds; the list threads
/// behind it waited too, the submission they were translating stood at the
/// head of the line, and the present behind it with the title's thread in it
/// past the title's 30 s watchdog.
fn aside() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_AMBIENT_ASIDE") {
        Ok(v) => v.trim() != "0",
        Err(_) => true,
    })
}

fn pass() -> Option<&'static Pass> {
    if !aside() {
        return PASS.get_or_init(build).as_ref();
    }
    static ASKED: std::sync::Once = std::sync::Once::new();
    ASKED.call_once(|| {
        let made = std::thread::Builder::new()
            .name("darner-ambient".into())
            .spawn(|| {
                let began = std::time::Instant::now();
                let ready = PASS.get_or_init(build).is_some();
                tracing::info!(
                    ready,
                    ms = began.elapsed().as_millis() as u64,
                    "indirect light fallback initialization finished"
                );
            });
        if let Err(e) = made {
            tracing::warn!(error = %e, "no thread to make the stand-in for the indirect light");
            let _ = PASS.set(None);
        }
    });
    PASS.get()?.as_ref()
}

/// For the light of a mirror's view ([`crate::mirror`]): what the resolve's
/// stand-in gives a room, to be given to the mirror's view too. The cells
/// (their last one the slow mean of the light the picture sends out) and the
/// points (each colour's light at a place of the picture, in `w`), both
/// buffers in the unordered access state; the share of the estimate and the
/// constant. `None` while the stand-in is off or its passes are unavailable.
pub(crate) fn around() -> Option<(&'static ID3D12Resource, &'static ID3D12Resource, f32, f32)> {
    let (level, constant) = match set() {
        Set::Off => return None,
        Set::Estimate(level) => (level, 0.0),
        Set::Constant(level) => (0.0, level),
    };
    let pass = pass()?;
    Some((&pass.cells, &pass.points, level, constant))
}

fn uav_barrier(list: &ID3D12GraphicsCommandList) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        ..Default::default()
    };
    // SAFETY: an open list; the barrier names no resource.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

fn parse_neutral(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.min(2.0))
}

pub(crate) fn neutral_level() -> Option<f32> {
    static LEVEL: OnceLock<Option<f32>> = OnceLock::new();
    *LEVEL
        .get_or_init(|| parse_neutral(&std::env::var("VICTORY_PROBE_NEUTRAL").unwrap_or_default()))
}

fn neutral_image(role: Role, desc: &D3D12_RESOURCE_DESC) -> bool {
    role == Role::Resolve
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT
        && desc.SampleDesc.Count == 1
        && desc.DepthOrArraySize == 1
        && desc.Width > 0
        && desc.Width <= u64::from(u32::MAX)
        && desc.Height > 0
}

/// A default UAV uses mip zero; explicit views must name a 2D R32_UINT
/// mip-zero colour plane so full-resource dispatch bounds are valid.
pub(crate) fn neutral_uav(words: Option<&[u32; 10]>) -> bool {
    words.is_none_or(|d| {
        crate::resource::pc_format(d[0]) == 42 && d[1] == 4 && d[4] == 0 && d[5] == 0
    })
}

const NEUTRAL_SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=3, b0), DescriptorTable(UAV(u0))"
cbuffer Params : register(b0) { float level; uint width; uint height; };
RWTexture2D<uint> light : register(u0);
uint pack(float3 c) {
    float peak = max(c.r, max(c.g, c.b));
    int exponent = max(-16, int(floor(log2(max(peak, 1e-9))))) + 1;
    float scale = exp2(float(exponent - 9));
    uint3 m = uint3(floor(c / scale + 0.5));
    if (max(m.r, max(m.g, m.b)) > 511) {
        exponent++; scale *= 2; m = uint3(floor(c / scale + 0.5));
    }
    return (uint(exponent + 15) << 27) | m.r | (m.g << 9) | (m.b << 18);
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void neutral(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    light[at.xy] = pack(float3(1.0, 0.98, 0.94) * level);
}
"#;

struct NeutralPass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

fn make_neutral(device: &ID3D12Device) -> windows::core::Result<NeutralPass> {
    let code = crate::host::compile(NEUTRAL_SOURCE, s!("neutral"), s!("cs_5_1"))?;
    // SAFETY: the shader contains its root signature; the code lives through creation.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        Ok(NeutralPass {
            root,
            pipeline: device.CreateComputePipelineState(&desc)?,
        })
    }
}

/// Replaces only the diffuse probe UAV, before materials and the UI are composed.
/// Called after a direct nonempty dispatch, even when no matching depth exists.
pub(crate) fn neutral_after(
    list: &HostList,
    role: Role,
    desc: &D3D12_RESOURCE_DESC,
    image: D3D12_GPU_DESCRIPTOR_HANDLE,
) -> bool {
    let Some(level) = neutral_level().filter(|_| neutral_image(role, desc)) else {
        return false;
    };
    // With rays (here only with `VICTORY_AMBIENT_RT`'s band, [`on`]) the
    // band's keep and raise run instead: the traced light is kept, not replaced.
    if crate::rt::on() {
        return false;
    }
    static PASS: OnceLock<Option<NeutralPass>> = OnceLock::new();
    let Some(pass) = PASS.get_or_init(|| {
        make_neutral(&host()?.device)
            .inspect_err(|error| tracing::warn!(%error, "neutral probe replacement unavailable"))
            .ok()
    }) else {
        return false;
    };
    let words = [level.to_bits(), desc.Width as u32, desc.Height];
    let l = &list.list;
    // SAFETY: the title just wrote this UAV; its heap remains set and its
    // lifetime is held by the title's dispatch. No depth descriptor is bound.
    unsafe {
        uav_barrier(l);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, 3, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, image);
        l.SetPipelineState(&pass.pipeline);
        l.Dispatch((desc.Width as u32).div_ceil(8), desc.Height.div_ceil(8), 1);
        uav_barrier(l);
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            level,
            "neutral probe replacement recorded (VICTORY_PROBE_NEUTRAL)"
        )
    });
    true
}

/// `VICTORY_AMBIENT_SPECULAR_BOUND=1` (off by default): a dispatch of the miss
/// program whose tables hold the rays' image and no depth of the picture is
/// followed all the same, by [`without_depth`].
///
/// Why: in the title's first minutes (the office of the opening, sessions
/// 2026-11-28 00:37 and 00:45) the place of the depth held a 1x1 texture and
/// no table entry was a depth of twice the image's size, so the stand-in ran
/// in no frame for about three minutes: 241 to 570 dispatches every ten
/// seconds left with the sky's light, in a room a hundred times darker. Skin,
/// glasses and eyes mirrored the sky.
fn bound_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_AMBIENT_SPECULAR_BOUND").is_some_and(|v| v == "1"))
}

/// `VICTORY_AMBIENT_SPECULAR_FILL=1` (off by default; with the reflection stand-in on): every
/// dispatch of the miss program for opaque and transparent surfaces is followed by
/// [`without_depth`], which gives every texel of the rays' image the light around, in place of the
/// estimate along the reflected direction and of the bound; and the opaque layer's program, left
/// out otherwise, runs (`draw.rs`, `sky_miss_left_out`).
///
/// Why: the rays' image is written in tiles, and only the miss program writes the tiles of rays
/// that found nothing. Left out (for the white grain of its sky light on floors), those tiles kept
/// bytes of earlier frames: pieces of the picture from other views and black blocks, read by every
/// glossy surface as a shimmer that moves with the camera (a blue bucket, blinds, a counter; a
/// fork's frame capture, 2026-11-28). The estimate along the reflected direction makes its normals
/// from the depth and is the grain itself on a floor seen at a grazing angle. The light around has
/// no direction and no texel of its own: nothing to be ragged. Port of the fill in advxrsary's
/// fork commit dd8979582 (fork PR #4347), where it was on by default.
pub(crate) fn fill_asked() -> bool {
    if specular().is_none() {
        return false;
    }
    match std::env::var_os("VICTORY_AMBIENT_SPECULAR_FILL") {
        Some(v) => v == "1",
        None => !crate::rt::on(),
    }
}

/// What the passes read and write, as views in the heap the list has set.
pub(crate) struct Views {
    /// The image the title's program just wrote.
    pub(crate) image: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// The scene's depth, for [`Role::Resolve`].
    pub(crate) depth: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// The size of the image, and how many slices it has.
    pub(crate) size: [u32; 2],
    pub(crate) slices: u32,
    /// The size of the depth (the image's but for [`Role::Miss`]).
    pub(crate) depth_size: [u32; 2],
    pub(crate) history_depth: bool,
}

/// For the line every ten seconds: what the stand-in for reflections did.
struct Said {
    /// Dispatches of the miss program with a pass recorded, frames they were
    /// in, and those left alone because of their layer or missing views.
    ran: AtomicU64,
    frames: AtomicU64,
    water: AtomicU64,
    not_ready: AtomicU64,
    /// Those followed without a depth ([`without_depth`]).
    bound: AtomicU64,
    last_frame: AtomicU64,
    /// Bit 0 opaque surfaces, 1 alpha, 2 water, 3 others.
    layers: AtomicU64,
}

static SAID_MISS: Said = Said {
    ran: AtomicU64::new(0),
    frames: AtomicU64::new(0),
    water: AtomicU64::new(0),
    not_ready: AtomicU64::new(0),
    bound: AtomicU64::new(0),
    last_frame: AtomicU64::new(u64::MAX),
    layers: AtomicU64::new(0),
};

/// What came of a dispatch of the miss program, counted for the line.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MissNote {
    Ran(u32),
    Water,
    NotReady,
    /// Followed without a depth ([`without_depth`]).
    Bound,
}

/// Counts what came of a dispatch of the miss program; every ten seconds an
/// info line says it, so a run shows that the stand-in ran and where.
pub(crate) fn note_miss(note: MissNote) {
    use AtomicOrdering::Relaxed;
    if specular().is_none() {
        return;
    }
    let s = &SAID_MISS;
    match note {
        MissNote::Ran(layer) => {
            s.ran.fetch_add(1, Relaxed);
            s.layers.fetch_or(1 << layer.min(3), Relaxed);
            let frame = crate::frame::current();
            if s.last_frame.swap(frame, Relaxed) != frame {
                s.frames.fetch_add(1, Relaxed);
            }
        }
        MissNote::Water => {
            s.water.fetch_add(1, Relaxed);
        }
        MissNote::NotReady => {
            s.not_ready.fetch_add(1, Relaxed);
        }
        MissNote::Bound => {
            s.bound.fetch_add(1, Relaxed);
        }
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let Some(since) = *last else {
        *last = Some(now);
        return;
    };
    if now.duration_since(since).as_secs_f32() < 10.0 {
        return;
    }
    *last = Some(now);
    let layers = s.layers.swap(0, Relaxed);
    let named: Vec<&str> = [(1, "opaque"), (2, "alpha"), (4, "water"), (8, "other")]
        .iter()
        .filter(|(bit, _)| layers & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    let Specular { share, sky } = specular().unwrap_or(Specular {
        share: 0.0,
        sky: 0.0,
    });
    tracing::info!(
        "a stand-in for reflections (VICTORY_AMBIENT_SPECULAR={share},{sky}) in the last {:.0} s: \
         {} frames, {} directional passes recorded after CS_RayMiss (surfaces: {}); {} of water or the alpha layer \
         and {} without usable views left as the title had them; {} depth-free passes recorded \
         (VICTORY_AMBIENT_SPECULAR_BOUND=1: now {})",
        now.duration_since(since).as_secs_f32(),
        s.frames.swap(0, Relaxed),
        s.ran.swap(0, Relaxed),
        if named.is_empty() {
            "none".to_owned()
        } else {
            named.join(", ")
        },
        s.water.swap(0, Relaxed),
        s.not_ready.swap(0, Relaxed),
        s.bound.swap(0, Relaxed),
        if bound_asked() { "on" } else { "off" },
    );
}

/// After a dispatch of the miss program whose tables hold the rays' image
/// (`views.image`) and no depth of the picture, in `list` with the program's
/// view heap set ([`bound_asked`]). No point and no normal can be had, so no
/// reflected direction: every texel takes the light the points gathered
/// around the surface seen there (last frame's, by its place on screen), and
/// the room's slow mean before any were gathered. The screen-space resolve
/// that comes next still writes what it found over it, as after [`after`].
/// Replaces the list's compute root signature and pipeline; false if it
/// recorded nothing. The pass leaves the image alone until the GPU has kept
/// a room mean.
pub(crate) fn without_depth(list: &HostList, views: &Views) -> bool {
    reflection_fill(list, views, false)
}

pub(crate) fn reflection_fill(list: &HostList, views: &Views, world_depth: bool) -> bool {
    let Some(Specular { share, sky }) = specular() else {
        return false;
    };
    if !(bound_asked() || fill_asked()) {
        return false;
    }
    let Some(pass) = pass() else {
        return false;
    };
    let Some(bound) = &pass.bound else {
        return false;
    };
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            size = ?views.size,
            share,
            sky,
            "a stand-in for reflections without the scene's depth (VICTORY_AMBIENT_SPECULAR_BOUND=1)"
        );
    });
    crate::cardzones::own(list, "layer: ambient reflection miss fill");
    list.ambient_used();
    list.keep(&pass.cells);
    list.keep(&pass.points);
    let mut words = [0u32; WORDS];
    for (to, v) in words.iter_mut().zip([share, sky]) {
        *to = v.to_bits();
    }
    words[38] = u32::from(!crate::rt::on());
    if words[38] != 0 {
        let size = if world_depth {
            views.depth_size
        } else {
            views.size
        };
        words[6] = size[0];
        words[7] = size[1];
        camera_words(
            &mut words,
            size,
            crate::frame::current(),
            crate::dlssfg::current_camera(),
        );
    }
    let world = pass
        .world
        .as_ref()
        .filter(|_| world_depth && words[17] != 0 && words[38] != 0);
    if world.is_some() {
        static WORLD_SAID: std::sync::Once = std::sync::Once::new();
        WORLD_SAID.call_once(|| tracing::info!("world lighting cache: validated opaque depth and camera; directional miss fill enabled"));
    }
    let l = &list.list;
    // SAFETY: an open list with the heap of the view set; the title's
    // program has just used the image through this view, so its texture is in the
    // state the view needs; the pass reads no depth (the table is given the
    // image's view, as the keep is: `draw.rs`); buffers the list keeps.
    unsafe {
        uav_barrier(l);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(
            1,
            if world.is_some() {
                views.depth
            } else {
                views.image
            },
        );
        l.SetComputeRootDescriptorTable(2, views.image);
        l.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(4, pass.points.GetGPUVirtualAddress());
        if let Some(w) = world {
            l.SetPipelineState(&w.reflect);
            l.Dispatch(10, 6, 1);
            uav_barrier(l);
            l.SetPipelineState(&w.bound);
        } else {
            l.SetPipelineState(bound);
        }
        l.Dispatch(views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
        uav_barrier(l);
    }
    true
}

fn camera_words(
    words: &mut [u32; WORDS],
    size: [u32; 2],
    frame: u64,
    camera: Option<crate::dlssfg::Camera>,
) {
    words[15] = frame as u32;
    words[16] = (frame >> 32) as u32;
    words[17] = 0;
    words[39] = crate::host::now_ms() as u32;
    let Some(c) = camera else { return };
    if frame == 0 || size.contains(&0) || !c.matrix.iter().flatten().all(|v| v.is_finite()) {
        return;
    }
    let dot = |a: [f32; 4], b: [f32; 4]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    let [right, up, back, at] = c.matrix;
    let unit = |v| (dot(v, v) - 1.0).abs() < 0.02;
    let square = |a, b| dot(a, b).abs() < 0.02;
    let near = c.near.min(c.far);
    let far = c.near.max(c.far);
    let tan = (c.fov_degrees.to_radians() * 0.5).tan();
    let aspect = size[0] as f32 / size[1] as f32;
    if !(unit(right)
        && unit(up)
        && unit(back)
        && square(right, up)
        && square(up, back)
        && square(back, right)
        && c.near.is_finite()
        && c.far.is_finite()
        && near.is_finite()
        && far.is_finite()
        && near > 0.0
        && far > near
        && (near * far).is_finite()
        && c.fov_degrees.is_finite()
        && (1.0..175.0).contains(&c.fov_degrees)
        && tan.is_finite()
        && tan > 0.0
        && c.aspect.is_finite()
        && c.aspect > 0.0
        && (aspect - c.aspect).abs() < 0.02 * c.aspect)
    {
        return;
    }
    words[17] = 1;
    words[18] = near.to_bits();
    words[19] = tan.to_bits();
    let forward = [-back[0], -back[1], -back[2], 0.0];
    for (i, row) in [right, up, forward, at].into_iter().enumerate() {
        for j in 0..4 {
            words[20 + i * 4 + j] = row[j].to_bits();
        }
    }
    words[36] = far.to_bits();
    words[37] = c.aspect.to_bits();
}

/// After the title's program of that role, in `list` with the program's view
/// heap set. Replaces the list's compute root signature and pipeline; false
/// if it recorded nothing.
static DIFFUSE_DEPTH_FREE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note_diffuse(role: Role, recorded: bool) {
    use AtomicOrdering::Relaxed;
    if crate::rt::on()
        || !crate::vendor::radeon_translation()
        || !victory_shader::emit::mesh_emulation()
        || !matches!(role, Role::Resolve | Role::Radiance)
    {
        return;
    }
    static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static LAST: AtomicU64 = AtomicU64::new(0);
    let i = usize::from(role == Role::Resolve) * 2 + usize::from(!recorded);
    COUNTS[i].fetch_add(1, Relaxed);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now.saturating_sub(last) < 10_000
        || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err()
    {
        return;
    }
    tracing::info!(
        radiance_recorded = COUNTS[0].swap(0, Relaxed),
        radiance_skipped = COUNTS[1].swap(0, Relaxed),
        diffuse_recorded = COUNTS[2].swap(0, Relaxed),
        diffuse_skipped = COUNTS[3].swap(0, Relaxed),
        depth_free_recorded = DIFFUSE_DEPTH_FREE.swap(0, Relaxed),
        "AMD NoMesh ambient dispatch coverage"
    );
}

pub(crate) fn resolve_without_depth(
    list: &HostList,
    image: D3D12_GPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
) -> bool {
    if crate::rt::on()
        || !crate::vendor::radeon_translation()
        || !victory_shader::emit::mesh_emulation()
    {
        return false;
    }
    let Set::Estimate(level) = set() else {
        return false;
    };
    let Some(pass) = pass() else { return false };
    let Some(pipeline) = &pass.raise_without_depth else {
        return false;
    };
    let mut words = [0u32; WORDS];
    words[0] = level.to_bits();
    words[6] = size[0];
    words[7] = size[1];
    words[38] = 1;
    camera_words(&mut words, size, crate::frame::current(), None);
    list.ambient_used();
    list.keep(&pass.cells);
    crate::cardzones::own(list, "layer: ambient depth-free diffuse");
    let l = &list.list;
    unsafe {
        uav_barrier(l);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(2, image);
        l.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
        l.SetPipelineState(pipeline);
        l.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        uav_barrier(l);
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            ?size,
            "ambient: depth-free diffuse recovery recorded (fresh radiance only)"
        )
    });
    DIFFUSE_DEPTH_FREE.fetch_add(1, AtomicOrdering::Relaxed);
    true
}

pub(crate) fn after(list: &HostList, role: Role, views: &Views) -> bool {
    let Some(pass) = pass() else {
        return false;
    };
    // The share of the estimate, and the constant (for reflections: the
    // share of the title's sky kept); the keep runs for either stand-in.
    let (level, constant) = match (role, set(), specular()) {
        (Role::Miss, _, Some(s)) => (s.share, s.sky),
        (Role::Miss, _, None) => return false,
        (Role::Radiance, Set::Off, Some(_)) => (0.0, 0.0),
        (_, Set::Off, _) => return false,
        (_, Set::Estimate(level), _) => (level, 0.0f32),
        (_, Set::Constant(level), _) => (0.0, level),
    };
    if role == Role::Air && (constant > 0.0 || air() == 0.0) {
        return false;
    }
    if role == Role::Alpha && (constant > 0.0 || alpha() == 0.0) {
        return false;
    }
    static SAID: Mutex<u32> = Mutex::new(0);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if *said < 5 {
            *said += 1;
            tracing::info!(?role, size = ?views.size, level, constant, "a stand-in for the indirect light");
        }
    }
    list.ambient_used();
    list.keep(&pass.cells);
    list.keep(&pass.points);
    let [strength, radius] = shade();
    let floats = [level, constant, strength, radius, 0.1, 0.45];
    let mut words = [0u32; WORDS];
    for (to, v) in words.iter_mut().zip(floats) {
        *to = v.to_bits();
    }
    let (least, most) = bounds();
    words[6] = views.depth_size[0];
    words[7] = views.depth_size[1];
    words[8] = 0.04f32.to_bits();
    words[MOST] = most.to_bits();
    words[10] = if role == Role::Alpha { alpha() } else { air() }.to_bits();
    words[11] = if once() { 1.0f32 } else { 0.0 }.to_bits();
    words[12] = u32::from(chroma_scrub());
    words[LEAST] = least.to_bits();
    words[38] = u32::from(!crate::rt::on());
    let hybrid = pass.hybrid.as_ref().filter(|_| !crate::rt::on());
    if !crate::rt::on() && matches!(role, Role::Resolve | Role::Radiance) {
        words[14] = u32::from(hybrid.is_some() && role == Role::Resolve && constant == 0.0);
        let camera = if role == Role::Radiance || views.history_depth {
            crate::dlssfg::current_camera()
        } else {
            None
        };
        camera_words(
            &mut words,
            views.depth_size,
            crate::frame::current(),
            camera,
        );
        if role == Role::Resolve {
            static CAMERA_SAID: std::sync::Once = std::sync::Once::new();
            if words[14] != 0 && words[17] != 0 {
                CAMERA_SAID.call_once(|| {
                    tracing::info!(
                        "non-RT diffuse: history-aware screen tracer has a usable viewport record"
                    )
                });
            }
        }
    }
    if role == Role::Miss && pass.reflect.is_none() {
        return false;
    }
    let perf = pass
        .perf
        .as_ref()
        .filter(|_| words[38] != 0 && words[14] == 0 && role == Role::Resolve && constant == 0.0);
    if let Some(fast) = perf {
        static PERF_SAID: std::sync::Once = std::sync::Once::new();
        PERF_SAID.call_once(|| {
            tracing::info!(
                probes = fast.probes,
                "optimized diffuse probe resolution enabled"
            )
        });
    }
    crate::cardzones::own(
        list,
        match role {
            Role::Resolve => "layer: ambient diffuse",
            Role::Radiance => "layer: ambient radiance",
            Role::Air | Role::Alpha => "layer: ambient volume",
            Role::Miss => "layer: ambient directional reflection",
        },
    );
    let l = &list.list;
    // SAFETY: an open list with the heap of the views set; the title's
    // program has just used both views, so their textures are in the states
    // these views need; buffers the list keeps.
    unsafe {
        uav_barrier(l);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, views.depth);
        l.SetComputeRootDescriptorTable(2, views.image);
        l.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(4, pass.points.GetGPUVirtualAddress());
        let run = |pso: &ID3D12PipelineState, x, y, z| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, z);
            uav_barrier(l);
        };
        match role {
            Role::Radiance => {
                run(pass.world.as_ref().map_or(&pass.keep, |w| &w.keep), 8, 9, 1);
                run(&pass.mean, 1, 1, 1);
                if let Some(w) = &pass.world {
                    run(&w.update, 1, 1, 1);
                }
                if let Some(h) = hybrid {
                    if words[17] != 0 {
                        run(&h.link, 40, 23, 1);
                    } else {
                        run(&h.link, 1, 1, 1);
                    }
                }
            }
            Role::Air | Role::Alpha => run(
                &pass.air,
                views.size[0].div_ceil(8),
                views.size[1].div_ceil(8),
                views.slices.div_ceil(2),
            ),
            Role::Resolve => {
                if constant == 0.0 {
                    run(
                        pass.world.as_ref().map_or(&pass.place, |w| &w.place),
                        8,
                        9,
                        1,
                    );
                    if let Some(w) = &pass.world {
                        run(&w.update, 1, 1, 1);
                    }
                    if let Some(compact) = &pass.compact {
                        run(compact, 1, 1, 1);
                    }
                    if let Some(fast) = perf {
                        run(
                            &fast.gather,
                            fast.probes.div_ceil(16),
                            (fast.probes * 9 / 16).div_ceil(8),
                            1,
                        );
                    } else if words[38] != 0 {
                        run(&pass.gather, 5, 6, 1);
                    } else {
                        run(&pass.gather, 10, 12, 1);
                    }
                    if let Some(h) = hybrid.filter(|_| words[17] != 0) {
                        run(&h.trace, 10, 6, 1);
                    }
                }
                run(
                    perf.map_or(&pass.raise, |p| &p.raise),
                    views.size[0].div_ceil(8),
                    views.size[1].div_ceil(8),
                    1,
                );
                if let Some(h) = hybrid {
                    if words[17] != 0 {
                        run(&h.snapshot, 40, 23, 1);
                    } else {
                        run(&h.snapshot, 1, 1, 1);
                    }
                }
            }
            Role::Miss => {
                // The points afresh, from this frame's depth: the diffuse
                // stand-in makes them later in the frame.
                run(&pass.place, 8, 9, 1);
                if let Some(compact) = &pass.compact {
                    run(compact, 1, 1, 1);
                }
                if words[38] != 0 {
                    run(&pass.gather, 5, 6, 1);
                } else {
                    run(&pass.gather, 10, 12, 1);
                }
                run(
                    pass.reflect.as_ref().unwrap(),
                    views.size[0].div_ceil(8),
                    views.size[1].div_ceil(8),
                    1,
                );
            }
        }
    }
    true
}

#[cfg(test)]
#[path = "ambient_variants_test.rs"]
mod variant_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pass compiles: one that did not would take the stand-in away
    /// at the first frame (and the one without a depth, itself alone).
    #[test]
    fn the_passes_compile() {
        let passes = [
            ("KEEP", s!("keep")),
            ("KEEP", s!("mean")),
            ("PLACE", s!("place")),
            ("GATHER", s!("gather")),
            ("PLACE\n#define COHERENT_GATHER", s!("place")),
            ("GATHER\n#define COHERENT_GATHER", s!("gather")),
            ("COMPACT_CELLS", s!("compact_cells")),
            (
                "GATHER\n#define COHERENT_GATHER\n#define PROBE_Z_CACHE\n#define PERF_PROBES 48",
                s!("gather"),
            ),
            (
                "RAISE\n#define PROBE_Z_CACHE\n#define FAST_RESOLVE",
                s!("raise"),
            ),
            (
                "RAISE\n#define PROBE_Z_CACHE\n#define FAST_RESOLVE\n#define AO_TAPS 6",
                s!("raise"),
            ),
            (
                "RAISE\n#define PROBE_Z_CACHE\n#define FAST_RESOLVE\n#define AO_TAPS 8",
                s!("raise"),
            ),
            ("KEEP\n#define WORLD_CACHE", s!("keep")),
            (
                "PLACE\n#define WORLD_CACHE\n#define COHERENT_GATHER",
                s!("place"),
            ),
            ("WORLD_UPDATE", s!("world_update")),
            ("WORLD_REFLECT", s!("world_reflect")),
            ("BOUND\n#define WORLD_BOUND", s!("bound_light")),
            ("SNAPSHOT", s!("snapshot")),
            ("LINK_HISTORY", s!("link_history")),
            ("TRACE_DIFFUSE", s!("trace_diffuse")),
            ("RAISE", s!("raise")),
            ("RAISE", s!("raise_without_depth")),
            ("AIR", s!("clear_air")),
            ("AIR\n#define AIR_ROOM", s!("clear_air")),
            ("REFLECT", s!("reflect_light")),
            ("BOUND", s!("bound_light")),
        ];
        for (part, entry) in passes {
            let code = crate::host::compile(
                &format!("#define {part}\n#define FLOOR 0.55\n{SOURCE}"),
                entry,
                s!("cs_5_1"),
            );
            assert!(code.is_ok(), "{part}: {:?}", code.err());
        }
    }

    #[test]
    fn history_camera_words_reject_bad_views_and_keep_frame_tags() {
        let camera = crate::dlssfg::Camera {
            matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [2.0, 3.0, 4.0, 1.0],
            ],
            near: 0.1,
            far: 1000.0,
            fov_degrees: 60.0,
            aspect: 16.0 / 9.0,
        };
        let mut words = [0u32; WORDS];
        camera_words(&mut words, [1920, 1080], 0x1_0000_0002, Some(camera));
        assert_eq!(&words[15..18], &[2, 1, 1]);
        assert_eq!(f32::from_bits(words[30]), -1.0);
        assert_eq!(f32::from_bits(words[32]), 2.0);
        assert_eq!(f32::from_bits(words[36]), 1000.0);
        camera_words(&mut words, [1024, 1024], 3, Some(camera));
        assert_eq!(words[17], 0);
        camera_words(
            &mut words,
            [1920, 1080],
            3,
            Some(crate::dlssfg::Camera {
                near: f32::NAN,
                ..camera
            }),
        );
        assert_eq!(words[17], 0);
        camera_words(&mut words, [1920, 1080], 0, Some(camera));
        assert_eq!(words[17], 0);
        camera_words(&mut words, [1920, 1080], 4, None);
        assert_eq!(words[17], 0);
    }

    /// In dark interiors or menus, the near air cap must not exceed the local
    /// surface light seen in that direction, avoiding milky haze (#1395): the
    /// sum `clear_air` makes with AIR_ROOM, on numbers. (dheerajc8073's test.)
    #[test]
    fn clear_air_cap_bounds_dark_interiors() {
        let luma = [0.2126f32, 0.7152, 0.0722];
        let dot_luma = |rgb: [f32; 3]| rgb[0] * luma[0] + rgb[1] * luma[1] + rgb[2] * luma[2];

        // A screen mean raised by a white menu or a distant lamp, the camera
        // on a dark interior wall.
        let cells_luma = dot_luma([0.8, 0.8, 0.8]);
        let seen_luma = dot_luma([0.01, 0.01, 0.01]);
        let room = cells_luma.min(seen_luma);
        let air = 1.5f32;

        // Near slices (far = 0): bounded by the wall, not the menu.
        let cap_near = air * (room + (seen_luma - room) * 0.0);
        let cap_far = air * (room + (seen_luma - room) * 1.0);
        assert!((cap_near - air * seen_luma).abs() < 1e-6);
        assert!((cap_far - air * seen_luma).abs() < 1e-6);
        assert!(
            cap_near < 0.02,
            "cap_near {cap_near} should not blow out to menu level"
        );

        // A dark room, looking towards a bright window.
        let r_luma = dot_luma([0.03, 0.03, 0.03]);
        let w_luma = dot_luma([2.0, 2.0, 2.0]);
        let room_win = r_luma.min(w_luma);
        let cap_room_near = air * (room_win + (w_luma - room_win) * 0.0);
        let cap_room_far = air * (room_win + (w_luma - room_win) * 1.0);
        assert!((cap_room_near - air * r_luma).abs() < 1e-6);
        assert!((cap_room_far - air * w_luma).abs() < 1e-6);
        assert!(cap_room_near < cap_room_far);
    }

    #[test]
    fn neutral_probe_settings_and_image_scope() {
        for value in ["", "0", "off", "-1", "nan", "inf", "constant:0.3"] {
            assert_eq!(parse_neutral(value), None, "{value}");
        }
        assert_eq!(parse_neutral(" 0.3 "), Some(0.3));
        assert_eq!(parse_neutral("100"), Some(2.0));
        assert!(neutral_uav(None));
        let mut view = [0u32; 10];
        view[0] = 42;
        view[1] = 4;
        assert!(neutral_uav(Some(&view)));
        for (word, value) in [(0, 26), (1, 5), (4, 1), (5, 1)] {
            let mut invalid = view;
            invalid[word] = value;
            assert!(!neutral_uav(Some(&invalid)));
        }
        let image = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT,
            Width: 1280,
            Height: 720,
            DepthOrArraySize: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        assert!(neutral_image(Role::Resolve, &image));
        for role in [Role::Radiance, Role::Air, Role::Miss] {
            assert!(!neutral_image(role, &image));
        }
        for bad in [
            D3D12_RESOURCE_DESC { Width: 0, ..image },
            D3D12_RESOURCE_DESC {
                DepthOrArraySize: 2,
                ..image
            },
            D3D12_RESOURCE_DESC {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT,
                ..image
            },
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                ..image
            },
        ] {
            assert!(!neutral_image(Role::Resolve, &bad));
        }
    }

    #[test]
    fn ambient_variants_match_exact_entry_and_defines() {
        for (part, name) in [
            ("KEEP", "keep"),
            ("KEEP", "mean"),
            ("PLACE", "place"),
            ("GATHER", "gather"),
            ("RAISE", "raise"),
            ("RAISE", "raise_without_depth"),
            ("AIR\n#define AIR_ROOM", "clear_air"),
            ("BOUND", "bound_light"),
        ] {
            let bytes = ambient_dxil(part, name.as_bytes()).unwrap();
            assert!(bytes.starts_with(b"DXBC"));
            assert!(bytes.windows(4).any(|w| w == b"RTS0"));
        }
        assert!(ambient_dxil("KEEP", b"raise").is_none());
        assert!(ambient_dxil("RAISE\n#define FAST_RESOLVE", b"raise").is_none());
    }

    #[test]
    #[ignore = "requires an AMD D3D12 adapter"]
    fn amd_ambient_dxil_pipelines() {
        let device = crate::host::amd_test_device().expect("AMD D3D12 adapter");
        let keep = ambient_dxil("KEEP", b"keep").unwrap();
        // SAFETY: the shader containers are static. The root signature
        // remains alive through every synchronous pipeline creation.
        unsafe {
            let root: Option<ID3D12RootSignature> =
                Some(device.CreateRootSignature(0, keep).unwrap());
            for (part, name) in [
                ("KEEP", "keep"),
                ("KEEP", "mean"),
                ("PLACE", "place"),
                ("GATHER", "gather"),
                ("RAISE", "raise"),
                ("RAISE", "raise_without_depth"),
                ("AIR\n#define AIR_ROOM", "clear_air"),
                ("BOUND", "bound_light"),
            ] {
                let code = ambient_dxil(part, name.as_bytes()).unwrap();
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                };
                device
                    .CreateComputePipelineState::<ID3D12PipelineState>(&desc)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }
    }

    #[test]
    fn v100_ambient_pipeline_test() {
        if host().is_none() {
            eprintln!("no host GPU; skipping hardware-only ambient pipeline test");
            return;
        }
        assert!(
            build().is_some(),
            "ambient fallback full Pass must compile on host GPU"
        );
        assert_eq!(
            role(b"xxxxCS_ScreenProbes_TemporalResolve.pdb"),
            Some(Role::Resolve)
        );
        assert_eq!(
            role(b"xxxxCS_CacheScreenSpaceRadiance.pdb"),
            Some(Role::Radiance)
        );
        assert_eq!(
            role(b"xxxxCS_AccumulateLocalLightInscatteringVolume.pdb"),
            Some(Role::Air)
        );
    }
}
