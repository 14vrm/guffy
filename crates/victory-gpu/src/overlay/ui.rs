//! Cached Dear ImGui draw lists. Both input and presentation use this grid.
use super::{Band, Panel, Picture, Tone};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
static OUTPUT: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct Label {
    text: *const u8,
    length: u32,
    color: u32,
    x: f32,
    y: f32,
    size: f32,
    width: f32,
}
#[repr(C)]
struct Cell {
    text: *const u8,
    length: u32,
    row: u32,
    column: u32,
    selected: u32,
    slider: f32,
}
unsafe extern "C" {
    fn guffy_hover(x: f32, y: f32) -> i32;
    fn guffy_hud(rgb: *mut u8, w: i32, h: i32, labels: *const Label, n: usize);
    fn guffy_menu(
        rgb: *mut u8,
        w: i32,
        h: i32,
        cells: *const Cell,
        n: usize,
        k: f32,
        rows: i32,
        x: f32,
        y: f32,
    ) -> i32;
}
// One context shared by the present thread, F9 worker and game input poll.
static LOCK: Mutex<()> = Mutex::new(());
const W: f32 = 1440.;
const H: f32 = 1024.;
const STEP: f32 = 46.;
pub const MENU_ROWS: usize = 14;

pub(super) fn hud(
    w: u32,
    h: u32,
    pixels: Vec<[u8; 3]>,
    look: super::Look,
    texts: &[(u32, u32, u32, &str, [u8; 3])],
) -> Picture {
    let k = look.scale;
    let labels: Vec<_> = texts
        .iter()
        .map(|&(col, y, big, s, [r, g, b])| Label {
            text: s.as_ptr(),
            length: s.len() as u32,
            color: u32::from_le_bytes([r, g, b, 255]),
            x: (look.margin + col * super::CELL_W) as f32 * k,
            y: y as f32 * k,
            size: 19. * big as f32 * k,
            width: (s.chars().count() as u32 * big * super::CELL_W) as f32 * k,
        })
        .collect();
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut pixels = pixels;
    assert_eq!(pixels.len(), w as usize * h as usize);
    // SAFETY: the synchronous renderer borrows labels and RGB storage under LOCK.
    unsafe {
        guffy_hud(
            pixels.as_mut_ptr().cast(),
            w as i32,
            h as i32,
            labels.as_ptr(),
            labels.len(),
        )
    };
    Picture {
        width: w,
        height: h,
        pixels,
    }
}

fn geometry((w, h): (u32, u32)) -> (u32, u32, f32) {
    let scale = (w as f32 / W).min(h as f32 / H) * 0.96;
    ((W * scale) as u32, (H * scale) as u32, scale)
}
fn dimensions(output: (u32, u32)) -> (u32, u32) {
    // Before the settings block settles, use the actual presented dimensions.
    let packed = OUTPUT.load(Ordering::Relaxed);
    if output.0 == 0 || output.1 == 0 {
        ((packed >> 32) as u32, packed as u32)
    } else {
        output
    }
}
fn point(output: (u32, u32), p: [f32; 2]) -> [f32; 2] {
    let output = dimensions(output);
    let (w, h, k) = geometry(output);
    [
        (p[0] * output.0 as f32 - ((output.0 - w) / 2) as f32) / k,
        (p[1] * output.1 as f32 - ((output.1 - h) / 2) as f32) / k,
    ]
}
#[derive(Debug, PartialEq)]
pub enum Tap {
    Tab(usize),
    Row(usize),
    Up,
    Down,
    Left,
    Right,
    Back,
    Apply,
}
fn widgets(
    panel: &Panel,
    output: (u32, u32),
    pixels: Option<&mut [[u8; 3]]>,
    pointer: [f32; 2],
) -> i32 {
    let (w, h, k) = geometry(output);
    let mut cells = Vec::new();
    for (row, r) in panel.rows.iter().enumerate() {
        for (index, s) in r.spans.iter().enumerate() {
            let (text, column, selected) = if row == 0 {
                if index == 0 {
                    continue;
                }
                (
                    s.text.trim_matches(['[', ']', ' ']),
                    (index - 1) as u32,
                    s.tone == Tone::Value,
                )
            } else {
                (
                    s.text.as_str(),
                    u32::from(s.column),
                    matches!(r.band, Band::Selected | Band::Slider { selected: true, .. }),
                )
            };
            cells.push(Cell {
                text: text.as_ptr(),
                length: text.len() as u32,
                row: row as u32,
                column,
                selected: u32::from(selected),
                slider: match r.band {
                    Band::Slider { mark, .. } => f32::from(mark) / 65535.,
                    _ => -1.,
                },
            });
        }
    }
    let rgb = pixels.map_or(std::ptr::null_mut(), |buf| {
        assert_eq!(buf.len(), w as usize * h as usize);
        buf.as_mut_ptr().cast()
    });
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: cells borrow the live panel. Null RGB requests only widget events.
    unsafe {
        guffy_menu(
            rgb,
            w as i32,
            h as i32,
            cells.as_ptr(),
            cells.len(),
            k,
            MENU_ROWS as i32,
            pointer[0],
            pointer[1],
        )
    }
}
pub fn menu_hover(output: (u32, u32), p: [f32; 2]) -> Option<usize> {
    let [x, y] = point(output, p);
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: rendered widget bounds are read under the same lock as writes.
    usize::try_from(unsafe { guffy_hover(x, y) }).ok()
}
pub fn menu_tap(output: (u32, u32), p: [f32; 2]) -> Option<Tap> {
    let slot = &super::SLOTS[super::Place::Middle as usize];
    let guard = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
    tap(&guard.as_ref()?.1, output, p)
}
fn tap(panel: &Panel, output: (u32, u32), p: [f32; 2]) -> Option<Tap> {
    let output = dimensions(output);
    if output.0 == 0 || output.1 == 0 {
        return None;
    }
    match widgets(panel, output, None, point(output, p)) {
        id @ 0..=3 => Some(Tap::Tab(id as usize)),
        id @ 10..=23 => Some(Tap::Row((id - 10) as usize)),
        30 => Some(Tap::Up),
        31 => Some(Tap::Down),
        32 => Some(Tap::Left),
        33 => Some(Tap::Right),
        34 => Some(Tap::Back),
        35 => Some(Tap::Apply),
        _ => None,
    }
}
pub(super) fn slider(panel: &Panel, output: (u32, u32), p: [f32; 2], drag: bool) -> Option<f32> {
    let [x, y] = point(output, p);
    for (i, r) in panel.rows.iter().skip(4).take(MENU_ROWS).enumerate() {
        if let Band::Slider { start, end, .. } = r.band {
            let top = 137. + STEP * i as f32;
            if drag || (top..top + STEP).contains(&y) {
                if !drag && (1146.0..1260.).contains(&x) {
                    return Some(60.);
                }
                return Some(start as f32 + ((x - 853.) / 254.) * f32::from(end - start));
            }
        }
    }
    None
}

pub(super) fn menu(panel: &Panel, output: (u32, u32)) -> Picture {
    OUTPUT.store(
        (u64::from(output.0) << 32) | u64::from(output.1),
        Ordering::Relaxed,
    );
    let (w, h, _) = geometry(output);
    let mut pixels = vec![[27, 26, 27]; (w * h) as usize];
    widgets(panel, output, Some(&mut pixels), [0.; 2]);
    Picture {
        width: w,
        height: h,
        pixels,
    }
}

#[test]
fn touch_matches_scaled_panel() {
    use super::{Row, Span};
    let mut rows = vec![
        Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 1,
                text: "value".into(),
                tone: Tone::Value
            }]
        };
        26
    ];
    let copy = rows[1].spans[0].clone();
    rows[0].spans.resize(5, copy);
    let panel = Panel { columns: 76, rows };
    for output in [(1280, 720), (1920, 1080), (2560, 1440)] {
        let (w, h, k) = geometry(output);
        let hit = |x: f32, y: f32| {
            tap(
                &panel,
                output,
                [
                    (((output.0 - w) / 2) as f32 + x * k) / output.0 as f32,
                    (((output.1 - h) / 2) as f32 + y * k) / output.1 as f32,
                ],
            )
        };
        assert_eq!(hit(132., 390.), Some(Tap::Tab(3)));
        assert_eq!(hit(422., 765.), Some(Tap::Row(13)));
        assert_eq!(hit(1290., 970.), Some(Tap::Apply));
        assert_eq!(hit(500., 900.), None);
        assert_eq!(hit(99., 970.), Some(Tap::Up));
        assert_eq!(hit(1050., 970.), Some(Tap::Back));
    }
}

#[test]
fn imgui_slider_hit_testing_and_rendering() {
    use super::{Row, Span};
    let span = |column, text: &str| Span {
        column,
        text: text.to_owned(),
        tone: Tone::Value,
    };
    let mut rows = vec![
        Row {
            band: Band::Plain,
            spans: vec![]
        };
        26
    ];
    rows[0].spans = vec![
        span(1, "Settings"),
        span(24, "Picture"),
        span(36, "HDR & FX"),
    ];
    rows[4] = Row {
        band: Band::Slider {
            start: 34,
            end: 57,
            mark: u16::MAX,
            selected: true,
        },
        spans: vec![span(1, "Field of view"), span(21, "90"), span(60, "Reset")],
    };
    let panel = Panel { columns: 76, rows };
    for output in [(1280, 720), (1920, 1080), (3440, 1440)] {
        let (w, h, k) = geometry(output);
        let p = [
            (((output.0 - w) / 2) as f32 + 1107. * k) / output.0 as f32,
            (((output.1 - h) / 2) as f32 + 160. * k) / output.1 as f32,
        ];
        assert!((slider(&panel, output, p, false).unwrap() - 57.).abs() < 0.001);
        assert_eq!(slider(&panel, output, [p[0], 0.], false), None);
        assert_eq!(
            slider(&panel, output, [p[0], 0.], true),
            slider(&panel, output, p, false)
        );
        let picture = menu(&panel, output);
        assert_eq!(
            picture.pixels[((160. * k) as u32 * w + (1107. * k) as u32) as usize],
            [251, 250, 251]
        );
        assert!(
            picture
                .pixels
                .iter()
                .any(|c| c[0] > 210 && c[1] > 205 && c[2] > 205)
        );
    }
}
