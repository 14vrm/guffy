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
struct Card {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    color: u32,
}
unsafe extern "C" {
    fn guffy_panel(
        rgb: *mut u8,
        w: i32,
        h: i32,
        labels: *const Label,
        n: usize,
        cards: *const Card,
        count: usize,
    );
}
const W: f32 = 1200.;
const H: f32 = 1024.;
const STEP: f32 = 48.;
pub const MENU_ROWS: usize = 14;
const WHITE: u32 = 0xfffaf9fb;
const MUTED: u32 = 0xffc3baba;
const GOLD: u32 = 0xff41bbff;
const DARK: u32 = 0xff201b1c;
const GREY: u32 = 0xff393335;

#[derive(Default)]
struct Canvas<'a> {
    labels: Vec<Label>,
    cards: Vec<Card>,
    life: std::marker::PhantomData<&'a str>,
}
impl<'a> Canvas<'a> {
    fn text(&mut self, s: &'a str, x: f32, y: f32, size: f32, width: f32, color: u32) {
        self.labels.push(Label {
            text: s.as_ptr(),
            length: s.len() as u32,
            color,
            x,
            y,
            size,
            width,
        });
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32) {
        self.cards.push(Card {
            x,
            y,
            w,
            h,
            radius,
            color,
        });
    }
    fn finish(mut self, w: u32, h: u32, scale: f32, mut pixels: Vec<[u8; 3]>) -> Picture {
        for l in &mut self.labels {
            l.x *= scale;
            l.y *= scale;
            l.size *= scale;
            l.width *= scale;
        }
        for c in &mut self.cards {
            c.x *= scale;
            c.y *= scale;
            c.w *= scale;
            c.h *= scale;
            c.radius *= scale;
        }
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(pixels.len(), w as usize * h as usize);
        // SAFETY: all labels borrow live strings until the synchronous draw returns.
        // The panel mutex serializes the private ImGui context across F9 and present.
        unsafe {
            guffy_panel(
                pixels.as_mut_ptr().cast(),
                w as i32,
                h as i32,
                self.labels.as_ptr(),
                self.labels.len(),
                self.cards.as_ptr(),
                self.cards.len(),
            )
        };
        Picture {
            width: w,
            height: h,
            pixels,
        }
    }
}

pub(super) fn hud(
    w: u32,
    h: u32,
    pixels: Vec<[u8; 3]>,
    look: super::Look,
    texts: &[(u32, u32, u32, &str, [u8; 3])],
) -> Picture {
    let mut ui = Canvas::default();
    for &(col, y, big, s, [r, g, b]) in texts {
        ui.text(
            s,
            (look.margin + col * super::CELL_W) as f32,
            y as f32,
            19. * big as f32,
            (s.chars().count() as u32 * big * super::CELL_W) as f32,
            u32::from_le_bytes([r, g, b, 255]),
        );
    }
    ui.finish(w, h, look.scale, pixels)
}

fn geometry((w, h): (u32, u32)) -> (u32, u32, f32) {
    let scale = (w as f32 / W).min(h as f32 / H) * 0.96;
    ((W * scale) as u32, (H * scale) as u32, scale)
}
fn point(output: (u32, u32), p: [f32; 2]) -> [f32; 2] {
    // Before the settings block settles, use the actual presented dimensions.
    let packed = OUTPUT.load(Ordering::Relaxed);
    let output = if output.0 == 0 || output.1 == 0 {
        ((packed >> 32) as u32, packed as u32)
    } else {
        output
    };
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
pub fn menu_tap(output: (u32, u32), p: [f32; 2]) -> Option<Tap> {
    let [x, y] = point(output, p);
    if (320.0..1176.).contains(&x) && (14.0..78.).contains(&y) {
        return Some(Tap::Tab(((x - 320.) / 214.) as usize));
    }
    if (24.0..1176.).contains(&x) && (136.0..808.).contains(&y) {
        return Some(Tap::Row(((y - 136.) / STEP) as usize));
    }
    if (24.0..1176.).contains(&x) && (948.0..1012.).contains(&y) {
        return Some(
            [
                Tap::Up,
                Tap::Down,
                Tap::Left,
                Tap::Right,
                Tap::Back,
                Tap::Apply,
            ]
            .into_iter()
            .nth(((x - 24.) / 192.) as usize)?,
        );
    }
    None
}
pub(super) fn slider(panel: &Panel, output: (u32, u32), p: [f32; 2], drag: bool) -> Option<f32> {
    let [x, y] = point(output, p);
    for (i, r) in panel.rows.iter().skip(4).take(MENU_ROWS).enumerate() {
        if let Band::Slider { start, end, .. } = r.band {
            let top = 136. + STEP * i as f32;
            if drag || (top..top + STEP).contains(&y) {
                if !drag && (952.0..1064.).contains(&x) {
                    return Some(60.);
                }
                return Some(start as f32 + ((x - 554.) / 366.) * f32::from(end - start));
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
    let (w, h, k) = geometry(output);
    let mut ui = Canvas::default();
    ui.rect(0., 0., 600., 5., 0., 0xffc634de);
    ui.rect(600., 0., 600., 5., 0., GOLD);
    ui.text("Settings", 32., 22., 42., 260., WHITE);
    for (i, tab) in panel.rows[0].spans.iter().skip(1).enumerate() {
        let x = 320. + 214. * i as f32;
        let active = tab.tone == Tone::Value;
        ui.rect(x, 17., 206., 56., 12., if active { GOLD } else { GREY });
        ui.text(
            tab.text.trim_matches(['[', ']', ' ']),
            x + 24.,
            31.,
            26.,
            160.,
            if active { DARK } else { WHITE },
        );
    }
    for (i, r) in panel.rows[1..3].iter().enumerate() {
        for s in &r.spans {
            ui.text(
                &s.text,
                32. + s.column as f32 * 14.5,
                82. + 23. * i as f32,
                20.,
                if s.column > 60 { 130. } else { 950. },
                MUTED,
            );
        }
    }
    for (i, r) in panel.rows.iter().skip(4).take(MENU_ROWS).enumerate() {
        if r.spans.is_empty() {
            continue;
        }
        let y = 136. + STEP * i as f32;
        let active = matches!(r.band, Band::Selected | Band::Slider { selected: true, .. });
        ui.rect(
            24.,
            y,
            1152.,
            45.,
            9.,
            if active { 0xff473444 } else { 0xff2a2526 },
        );
        if active {
            ui.rect(24., y + 4., 5., 37., 2., GOLD);
        }
        if let Band::Slider { mark, .. } = r.band {
            ui.rect(554., y + 20., 366., 6., 3., MUTED);
            let at = 366. * f32::from(mark) / 65535.;
            ui.rect(554., y + 20., at, 6., 3., GOLD);
            ui.rect(544. + at, y + 13., 20., 20., 10., WHITE);
        }
        for s in &r.spans {
            let (x, width, c) = match s.column {
                0..=20 => (48., 385., WHITE),
                21..=59 => (
                    450.,
                    if matches!(r.band, Band::Slider { .. }) {
                        98.
                    } else {
                        480.
                    },
                    GOLD,
                ),
                60..=69 => (956., 176., MUTED),
                _ => (1090., 80., MUTED),
            };
            ui.text(&s.text, x, y + 10., 24., width, c);
        }
    }
    for (i, r) in panel.rows.iter().skip(5 + MENU_ROWS).take(5).enumerate() {
        for s in &r.spans {
            ui.text(
                &s.text,
                40.,
                816. + 21. * i as f32,
                20.,
                1110.,
                if i < 2 { WHITE } else { MUTED },
            );
        }
    }
    for (i, label) in [
        "Up",
        "Down",
        "<  Previous",
        "Next  >",
        "Back / Esc",
        "OK / Enter",
    ]
    .iter()
    .enumerate()
    {
        let x = 24. + 192. * i as f32;
        ui.rect(x, 948., 184., 60., 12., if i == 5 { GOLD } else { GREY });
        ui.text(
            label,
            x + 28.,
            965.,
            25.,
            144.,
            if i == 5 { DARK } else { WHITE },
        );
    }
    ui.finish(w, h, k, vec![[28, 27, 32]; (w * h) as usize])
}

#[test]
fn touch_matches_scaled_panel() {
    for output in [(1280, 720), (1920, 1080), (2560, 1440)] {
        let (w, h, k) = geometry(output);
        let hit = |x: f32, y: f32| {
            menu_tap(
                output,
                [
                    (((output.0 - w) / 2) as f32 + x * k) / output.0 as f32,
                    (((output.1 - h) / 2) as f32 + y * k) / output.1 as f32,
                ],
            )
        };
        assert_eq!(hit(1120., 32.), Some(Tap::Tab(3)));
        assert_eq!(hit(45., 800.), Some(Tap::Row(13)));
        assert_eq!(hit(1100., 978.), Some(Tap::Apply));
        assert_eq!(hit(500., 900.), None);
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
            (((output.0 - w) / 2) as f32 + 920. * k) / output.0 as f32,
            (((output.1 - h) / 2) as f32 + 159. * k) / output.1 as f32,
        ];
        assert!((slider(&panel, output, p, false).unwrap() - 57.).abs() < 0.001);
        assert_eq!(slider(&panel, output, [p[0], 0.], false), None);
        assert_eq!(
            slider(&panel, output, [p[0], 0.], true),
            slider(&panel, output, p, false)
        );
        let picture = menu(&panel, output);
        assert_eq!(
            picture.pixels[((159. * k) as u32 * w + (920. * k) as u32) as usize],
            [251, 249, 250]
        );
        assert!(
            picture
                .pixels
                .iter()
                .any(|c| c[0] > 210 && c[1] > 205 && c[2] > 205)
        );
    }
}
