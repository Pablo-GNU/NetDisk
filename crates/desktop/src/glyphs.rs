//! Original artwork: the action symbols and the perspective disk of the panel. Everything is
//! drawn by us (no fonts, images on disk or emoji) with tiny-skia into a small RGBA bitmap at 3x
//! and shown through iced's image widget. iced 0.13's tiny-skia canvas clips each canvas to its
//! untranslated bounds, which hides every canvas that is not at the window origin, so canvas is
//! not used. Bitmaps are cached per (symbol, size, color) / (mounted, dark); the drive letter is
//! ordinary text on top, so one disk bitmap serves every letter.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::widget::{container, image, stack, text};
use iced::{Color, Element, Font, Length, Padding, alignment, font};
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap, Point, Rect, Shader,
    SpreadMode, Stroke, Transform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Symbol {
    Create,
    Mount,
    Unmount,
    Edit,
    Reconnect,
    Licenses,
}

/// Bitmaps are drawn at this multiple of their size so they stay crisp on scaled displays.
const SUPERSAMPLE: f32 = 3.0;
const DRIVE_W: f32 = 58.0;
const DRIVE_H: f32 = 52.0;

/// One action symbol, `size` pixels square, drawn in `color` with rounded strokes.
pub(crate) fn glyph<'a, M: 'a>(symbol: Symbol, size: f32, color: Color) -> Element<'a, M> {
    let key = Key::Glyph(symbol as u8, size.to_bits(), color.into_rgba8());
    let handle = cached(key, || render_glyph(symbol, size, color));
    image(handle)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// The panel's 58x52 disk showing the drive `letter`; green and lit when `mounted`.
pub(crate) fn drive<'a, M: 'a>(letter: char, mounted: bool, dark: bool) -> Element<'a, M> {
    let pal = palette(dark, mounted);
    let handle = cached(Key::Drive(mounted, dark), || render_drive(&pal, mounted));
    let body = image(handle)
        .width(Length::Fixed(DRIVE_W))
        .height(Length::Fixed(DRIVE_H));
    let label = |color: Color, lift: f32| {
        container(
            text(format!("{}:", letter.to_ascii_uppercase()))
                .size(19)
                .color(color)
                .font(Font {
                    weight: font::Weight::Bold,
                    ..Font::DEFAULT
                }),
        )
        .width(Length::Fixed(DRIVE_W))
        .height(Length::Fixed(DRIVE_H))
        .align_x(alignment::Horizontal::Center)
        .align_y(alignment::Vertical::Center)
        .padding(Padding {
            bottom: lift,
            ..Padding::ZERO
        })
    };
    // A dark offset copy keeps the letter legible over the lighter part of the gradient.
    stack![
        body,
        label(Color::from_rgba(0.0, 0.0, 0.0, 0.45), 4.0),
        label(pal.letter, 6.0)
    ]
    .width(Length::Fixed(DRIVE_W))
    .height(Length::Fixed(DRIVE_H))
    .into()
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Glyph(u8, u32, [u8; 4]),
    Drive(bool, bool),
}

thread_local! {
    static CACHE: RefCell<HashMap<Key, image::Handle>> = RefCell::new(HashMap::new());
}

/// Handles carry a unique id, so a fresh one per frame would grow the renderer's texture cache.
fn cached(key: Key, render: impl FnOnce() -> image::Handle) -> image::Handle {
    CACHE.with(|cache| {
        if let Some(handle) = cache.borrow().get(&key) {
            return handle.clone();
        }
        let handle = render();
        cache.borrow_mut().insert(key, handle.clone());
        handle
    })
}

fn into_handle(pixmap: &Pixmap) -> image::Handle {
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        rgba.extend([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    image::Handle::from_rgba(pixmap.width(), pixmap.height(), rgba)
}

fn skia(color: Color) -> tiny_skia::Color {
    let [r, g, b, a] = color.into_rgba8();
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

fn path(build: impl FnOnce(&mut PathBuilder)) -> Option<Path> {
    let mut builder = PathBuilder::new();
    build(&mut builder);
    builder.finish()
}

/// A rounded rectangle with circular corners of radius `r`.
fn rounded(b: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let k = r * 0.4477; // distance of a quarter circle's cubic control points from the corner
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + k, x + k, y, x + r, y);
    b.close();
}

/// Draws in design units: `ts` maps them to bitmap pixels.
struct Pen<'a> {
    pixmap: &'a mut Pixmap,
    ts: Transform,
}

impl Pen<'_> {
    fn fill(&mut self, path: &Option<Path>, shader: Shader<'_>) {
        if let Some(path) = path {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            self.pixmap
                .fill_path(path, &paint, FillRule::Winding, self.ts, None);
        }
    }

    fn fill_color(&mut self, path: &Option<Path>, color: Color) {
        self.fill(path, Shader::SolidColor(skia(color)));
    }

    fn stroke(&mut self, path: &Option<Path>, color: Color, width: f32) {
        if let Some(path) = path {
            let paint = Paint {
                shader: Shader::SolidColor(skia(color)),
                anti_alias: true,
                ..Paint::default()
            };
            let stroke = Stroke {
                width,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Stroke::default()
            };
            self.pixmap
                .stroke_path(path, &paint, &stroke, self.ts, None);
        }
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), color: Color, width: f32) {
        let line = path(|b| {
            b.move_to(from.0, from.1);
            b.line_to(to.0, to.1);
        });
        self.stroke(&line, color, width);
    }
}

fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    PathBuilder::from_circle(cx, cy, r)
}

fn oval(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    Rect::from_xywh(cx - rx, cy - ry, rx * 2.0, ry * 2.0).and_then(PathBuilder::from_oval)
}

fn render_glyph(symbol: Symbol, size: f32, color: Color) -> image::Handle {
    let side = (size * SUPERSAMPLE).round().max(1.0) as u32;
    let mut pixmap = Pixmap::new(side, side).expect("non-zero bitmap");
    // Every symbol lives on a 24-unit grid; the stroke weight scales with it.
    let mut pen = Pen {
        pixmap: &mut pixmap,
        ts: Transform::from_scale(side as f32 / 24.0, side as f32 / 24.0),
    };
    let w = 2.0;
    match symbol {
        Symbol::Create => {
            pen.stroke(&path(|b| rounded(b, 3.0, 11.0, 14.0, 9.0, 2.5)), color, w);
            pen.fill_color(&circle(7.5, 15.5, 1.2), color);
            pen.line((18.0, 3.0), (18.0, 9.0), color, w);
            pen.line((15.0, 6.0), (21.0, 6.0), color, w);
        }
        Symbol::Mount => {
            pen.stroke(&path(|b| rounded(b, 3.0, 14.0, 18.0, 7.0, 2.5)), color, w);
            pen.fill_color(&circle(7.5, 17.5, 1.2), color);
            pen.line((12.0, 3.0), (12.0, 10.5), color, w);
            let head = path(|b| {
                b.move_to(8.5, 7.5);
                b.line_to(12.0, 11.0);
                b.line_to(15.5, 7.5);
            });
            pen.stroke(&head, color, w);
        }
        Symbol::Unmount => {
            let triangle = path(|b| {
                b.move_to(12.0, 4.0);
                b.line_to(19.5, 13.0);
                b.line_to(4.5, 13.0);
                b.close();
            });
            pen.stroke(&triangle, color, w);
            pen.line((5.0, 19.0), (19.0, 19.0), color, w);
        }
        Symbol::Edit => {
            let pencil = path(|b| {
                b.move_to(15.0, 4.5);
                b.line_to(19.5, 9.0);
                b.line_to(8.5, 20.0);
                b.line_to(3.5, 20.5);
                b.line_to(4.0, 15.5);
                b.close();
            });
            pen.stroke(&pencil, color, w);
            pen.line((12.5, 7.0), (17.0, 11.5), color, w);
        }
        Symbol::Reconnect => {
            // Clockwise circle with a gap at the top, ending in an arrowhead.
            let (start, end, radius) = (-0.9_f32, 4.4_f32, 8.0_f32);
            let at = |a: f32| (12.0 + radius * a.cos(), 12.0 + radius * a.sin());
            let steps = 64;
            let arc = path(|b| {
                let (x, y) = at(start);
                b.move_to(x, y);
                for i in 1..=steps {
                    let (x, y) = at(start + (end - start) * i as f32 / steps as f32);
                    b.line_to(x, y);
                }
            });
            pen.stroke(&arc, color, w);
            let tip = at(end);
            let heading = end + std::f32::consts::FRAC_PI_2; // direction of travel at the tip
            let barb = |turn: f32| {
                let a = heading + std::f32::consts::PI + turn;
                (tip.0 + 5.0 * a.cos(), tip.1 + 5.0 * a.sin())
            };
            let (left, right) = (barb(0.65), barb(-0.65));
            let head = path(|b| {
                b.move_to(left.0, left.1);
                b.line_to(tip.0, tip.1);
                b.line_to(right.0, right.1);
            });
            pen.stroke(&head, color, w);
        }
        Symbol::Licenses => {
            let page = path(|b| {
                b.move_to(6.0, 3.0);
                b.line_to(14.0, 3.0);
                b.line_to(19.0, 8.0);
                b.line_to(19.0, 21.0);
                b.line_to(6.0, 21.0);
                b.close();
            });
            pen.stroke(&page, color, w);
            let fold = path(|b| {
                b.move_to(14.0, 3.0);
                b.line_to(14.0, 8.0);
                b.line_to(19.0, 8.0);
            });
            pen.stroke(&fold, color, w);
            pen.line((9.5, 12.5), (15.5, 12.5), color, w);
            pen.line((9.5, 16.5), (13.5, 16.5), color, w);
        }
    }
    into_handle(&pixmap)
}

/// The colors of one disk, taken from design/netdisk-ssh/03-panel.html.
struct Palette {
    light: Color,
    mid: Color,
    base: Color,
    letter: Color,
    led: Color,
}

fn palette(dark: bool, mounted: bool) -> Palette {
    let c = Color::from_rgb8;
    match (dark, mounted) {
        (true, true) => Palette {
            light: c(0x4a, 0x3f, 0x94),
            mid: c(0x2a, 0x24, 0x57),
            base: c(0x1f, 0x1b, 0x40),
            letter: c(0xb4, 0xff, 0x41),
            led: c(0xb4, 0xff, 0x41),
        },
        (false, true) => Palette {
            light: c(0x80, 0x57, 0xdd),
            mid: c(0x53, 0x2a, 0xaf),
            base: c(0x54, 0x34, 0xa9),
            letter: Color::WHITE,
            led: c(0x83, 0xff, 0xd0),
        },
        (true, false) => Palette {
            light: c(0x45, 0x42, 0x66),
            mid: c(0x2e, 0x2c, 0x48),
            base: c(0x24, 0x22, 0x3a),
            letter: c(0xcf, 0xcc, 0xea),
            led: c(0x8a, 0x86, 0xb4),
        },
        (false, false) => Palette {
            light: c(0x70, 0x6e, 0x94),
            mid: c(0x62, 0x60, 0x84),
            base: c(0x5a, 0x58, 0x7a),
            letter: Color::WHITE,
            led: c(0xc9, 0xc7, 0xe0),
        },
    }
}

fn render_drive(pal: &Palette, mounted: bool) -> image::Handle {
    let (w, h) = (
        (DRIVE_W * SUPERSAMPLE) as u32,
        (DRIVE_H * SUPERSAMPLE) as u32,
    );
    let mut pixmap = Pixmap::new(w, h).expect("non-zero bitmap");
    // The design's 64x54 drawing, fitted and centered.
    let scale = (w as f32 / 64.0).min(h as f32 / 54.0);
    let ts = Transform::from_translate(
        (w as f32 - 64.0 * scale) / 2.0,
        (h as f32 - 54.0 * scale) / 2.0,
    )
    .pre_scale(scale, scale);
    let mut pen = Pen {
        pixmap: &mut pixmap,
        ts,
    };
    let black = |a: f32| Color::from_rgba(0.0, 0.0, 0.0, a);
    let white = |a: f32| Color::from_rgba(1.0, 1.0, 1.0, a);

    // Soft contact shadow under the casing.
    for (grow, alpha) in [(3.0, 0.10), (1.5, 0.14), (0.0, 0.2)] {
        pen.fill_color(
            &oval(32.0, 51.0, 28.0 + grow, 2.0 + grow / 2.0),
            black(alpha),
        );
    }

    // Front bezel and the tapered top face.
    let bezel = path(|b| {
        b.move_to(3.0, 33.0);
        b.line_to(61.0, 33.0);
        b.line_to(61.0, 43.0);
        b.quad_to(61.0, 50.0, 54.0, 50.0);
        b.line_to(10.0, 50.0);
        b.quad_to(3.0, 50.0, 3.0, 43.0);
        b.close();
    });
    pen.fill_color(&bezel, pal.base);
    let top = path(|b| {
        b.move_to(3.0, 33.0);
        b.line_to(11.0, 9.0);
        b.quad_to(12.0, 4.0, 18.0, 4.0);
        b.line_to(46.0, 4.0);
        b.quad_to(52.0, 4.0, 53.0, 9.0);
        b.line_to(61.0, 33.0);
        b.quad_to(62.0, 39.0, 55.0, 39.0);
        b.line_to(9.0, 39.0);
        b.quad_to(2.0, 39.0, 3.0, 33.0);
        b.close();
    });
    let stops = vec![
        GradientStop::new(0.0, skia(pal.light)),
        GradientStop::new(1.0, skia(pal.mid)),
    ];
    if let Some(gradient) = LinearGradient::new(
        Point::from_xy(8.0, 4.0),
        Point::from_xy(40.0, 39.0),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        pen.fill(&top, gradient);
    }

    // Chrome: bright rim along the top and left edge, dark seam above the bezel.
    let rim = path(|b| {
        b.move_to(5.0, 31.0);
        b.line_to(12.6, 9.6);
        b.quad_to(13.4, 6.2, 18.0, 6.2);
        b.line_to(46.0, 6.2);
    });
    pen.stroke(&rim, white(0.55), 1.4);
    pen.line((4.5, 38.6), (59.5, 38.6), black(0.35), 1.2);
    pen.line((6.0, 39.9), (58.0, 39.9), white(0.22), 0.9);

    // Vent slot and LED on the bezel.
    pen.line((14.0, 44.5), (29.0, 44.5), black(0.5), 3.0);
    pen.line(
        (14.0, 44.0),
        (29.0, 44.0),
        Color {
            a: 0.6,
            ..pal.letter
        },
        1.6,
    );
    if mounted {
        pen.fill_color(&circle(51.0, 44.0, 4.6), Color { a: 0.28, ..pal.led });
    }
    pen.fill_color(&circle(51.0, 44.0, 2.6), pal.led);
    pen.fill_color(&circle(50.3, 43.2, 0.8), white(0.7));

    into_handle(&pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color) -> f32 {
        let f = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
        a.max(b) / a.min(b)
    }

    fn mix(a: Color, b: Color) -> Color {
        Color::from_rgb((a.r + b.r) / 2.0, (a.g + b.g) / 2.0, (a.b + b.b) / 2.0)
    }

    #[test]
    fn letter_contrasts_with_both_gradient_ends_and_middle() {
        for (dark, mounted) in [(true, true), (true, false), (false, true), (false, false)] {
            let pal = palette(dark, mounted);
            for (name, behind) in [
                ("light", pal.light),
                ("mid", pal.mid),
                ("middle", mix(pal.light, pal.mid)),
            ] {
                let ratio = contrast(pal.letter, behind);
                assert!(
                    ratio >= 4.5,
                    "dark={dark} mounted={mounted} {name}: {ratio:.2}"
                );
            }
            assert!(
                contrast(pal.led, pal.base) >= 3.0,
                "led dark={dark} mounted={mounted}"
            );
        }
    }

    #[test]
    fn mounted_and_idle_disks_differ_in_both_themes() {
        for dark in [true, false] {
            assert_ne!(palette(dark, true).led, palette(dark, false).led);
            assert_ne!(palette(dark, true).mid, palette(dark, false).mid);
        }
    }

    /// The rendered bitmaps must actually contain ink, which is what the canvas version lacked.
    #[test]
    fn symbols_and_disk_draw_visible_pixels() {
        let ink = |handle: image::Handle| match handle {
            image::Handle::Rgba { pixels, .. } => pixels.chunks(4).filter(|p| p[3] > 128).count(),
            _ => 0,
        };
        for symbol in [
            Symbol::Create,
            Symbol::Mount,
            Symbol::Unmount,
            Symbol::Edit,
            Symbol::Reconnect,
            Symbol::Licenses,
        ] {
            assert!(
                ink(render_glyph(symbol, 22.0, Color::WHITE)) > 150,
                "{symbol:?}"
            );
        }
        for (dark, mounted) in [(true, true), (false, false)] {
            assert!(ink(render_drive(&palette(dark, mounted), mounted)) > 5000);
        }
    }
}
