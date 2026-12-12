//! Original vector artwork: the action symbols and the perspective disk of the panel. Everything
//! is drawn with iced canvas paths (no fonts, images or emoji), so it follows the supplied colors
//! and stays crisp at any size. The canvases never capture events: a button around one keeps
//! receiving the clicks.

use iced::mouse;
use iced::widget::canvas::{self, Canvas, Fill, Frame, Geometry, Path, Stroke, Text, path};
use iced::{
    Color, Element, Length, Pixels, Point, Radians, Rectangle, Renderer, Size, Theme, Vector,
    alignment, font,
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

/// One action symbol, `size` pixels square, drawn in `color` with rounded strokes.
pub(crate) fn glyph<'a, M: 'a>(symbol: Symbol, size: f32, color: Color) -> Element<'a, M> {
    Canvas::new(Glyph { symbol, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// The panel's 58x52 disk showing the drive `letter`; green and lit when `mounted`.
pub(crate) fn drive<'a, M: 'a>(letter: char, mounted: bool, dark: bool) -> Element<'a, M> {
    Canvas::new(Drive {
        letter,
        mounted,
        dark,
    })
    .width(Length::Fixed(DRIVE_SIZE.width))
    .height(Length::Fixed(DRIVE_SIZE.height))
    .into()
}

const DRIVE_SIZE: Size = Size::new(58.0, 52.0);

struct Glyph {
    symbol: Symbol,
    color: Color,
}

impl<M> canvas::Program<M> for Glyph {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        // All symbols live on a 24-unit grid; the stroke weight scales with them.
        frame.scale(bounds.width.min(bounds.height) / 24.0);
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width(2.0)
            .with_line_cap(canvas::LineCap::Round)
            .with_line_join(canvas::LineJoin::Round);
        let line = |frame: &mut Frame, from: (f32, f32), to: (f32, f32)| {
            frame.stroke(&Path::line(p(from), p(to)), stroke);
        };
        match self.symbol {
            Symbol::Create => {
                frame.stroke(
                    &Path::rounded_rectangle(p((3.0, 11.0)), Size::new(14.0, 9.0), 2.5.into()),
                    stroke,
                );
                frame.fill(&Path::circle(p((7.5, 15.5)), 1.2), self.color);
                line(&mut frame, (18.0, 3.0), (18.0, 9.0));
                line(&mut frame, (15.0, 6.0), (21.0, 6.0));
            }
            Symbol::Mount => {
                frame.stroke(
                    &Path::rounded_rectangle(p((3.0, 14.0)), Size::new(18.0, 7.0), 2.5.into()),
                    stroke,
                );
                frame.fill(&Path::circle(p((7.5, 17.5)), 1.2), self.color);
                line(&mut frame, (12.0, 3.0), (12.0, 10.5));
                let head = Path::new(|b| {
                    b.move_to(p((8.5, 7.5)));
                    b.line_to(p((12.0, 11.0)));
                    b.line_to(p((15.5, 7.5)));
                });
                frame.stroke(&head, stroke);
            }
            Symbol::Unmount => {
                let triangle = Path::new(|b| {
                    b.move_to(p((12.0, 4.0)));
                    b.line_to(p((19.5, 13.0)));
                    b.line_to(p((4.5, 13.0)));
                    b.close();
                });
                frame.stroke(&triangle, stroke);
                line(&mut frame, (5.0, 19.0), (19.0, 19.0));
            }
            Symbol::Edit => {
                let pencil = Path::new(|b| {
                    b.move_to(p((15.0, 4.5)));
                    b.line_to(p((19.5, 9.0)));
                    b.line_to(p((8.5, 20.0)));
                    b.line_to(p((3.5, 20.5)));
                    b.line_to(p((4.0, 15.5)));
                    b.close();
                });
                frame.stroke(&pencil, stroke);
                line(&mut frame, (12.5, 7.0), (17.0, 11.5));
            }
            Symbol::Reconnect => {
                let arc = Path::new(|b| {
                    b.arc(path::Arc {
                        center: p((12.0, 12.0)),
                        radius: 8.0,
                        start_angle: Radians(-0.6),
                        end_angle: Radians(4.45),
                    });
                });
                frame.stroke(&arc, stroke);
                // Arrowhead at the arc's start, pointing along the circulation.
                let head = Path::new(|b| {
                    b.move_to(p((20.0, 3.5)));
                    b.line_to(p((19.8, 8.0)));
                    b.line_to(p((15.4, 7.3)));
                });
                frame.stroke(&head, stroke);
            }
            Symbol::Licenses => {
                let page = Path::new(|b| {
                    b.move_to(p((6.0, 3.0)));
                    b.line_to(p((14.0, 3.0)));
                    b.line_to(p((19.0, 8.0)));
                    b.line_to(p((19.0, 21.0)));
                    b.line_to(p((6.0, 21.0)));
                    b.close();
                });
                frame.stroke(&page, stroke);
                let fold = Path::new(|b| {
                    b.move_to(p((14.0, 3.0)));
                    b.line_to(p((14.0, 8.0)));
                    b.line_to(p((19.0, 8.0)));
                });
                frame.stroke(&fold, stroke);
                line(&mut frame, (9.5, 12.5), (15.5, 12.5));
                line(&mut frame, (9.5, 16.5), (13.5, 16.5));
            }
        }
        vec![frame.into_geometry()]
    }
}

fn p((x, y): (f32, f32)) -> Point {
    Point::new(x, y)
}

struct Drive {
    letter: char,
    mounted: bool,
    dark: bool,
}

/// The colors of one disk, taken from design/netdisk-ssh/03-panel.html.
struct Palette {
    light: Color,
    mid: Color,
    base: Color,
    letter: Color,
    led: Color,
}

impl Drive {
    fn palette(&self) -> Palette {
        let c = Color::from_rgb8;
        match (self.dark, self.mounted) {
            (true, true) => Palette {
                light: c(0x4a, 0x3f, 0x94),
                mid: c(0x2a, 0x24, 0x57),
                base: c(0x1f, 0x1b, 0x40),
                letter: c(0xb4, 0xff, 0x41),
                led: c(0xb4, 0xff, 0x41),
            },
            (false, true) => Palette {
                light: c(0x97, 0x69, 0xee),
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
                light: c(0x9d, 0x9b, 0xb8),
                mid: c(0x62, 0x60, 0x84),
                base: c(0x5a, 0x58, 0x7a),
                letter: Color::WHITE,
                led: c(0xc9, 0xc7, 0xe0),
            },
        }
    }
}

impl<M> canvas::Program<M> for Drive {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let pal = self.palette();
        let mut frame = Frame::new(renderer, bounds.size());
        // The design's 64x54 drawing, fitted and centered in the canvas.
        let scale = (bounds.width / 64.0).min(bounds.height / 54.0);
        frame.translate(Vector::new(
            (bounds.width - 64.0 * scale) / 2.0,
            (bounds.height - 54.0 * scale) / 2.0,
        ));
        frame.scale(scale);

        // Soft contact shadow under the casing.
        for (grow, alpha) in [(3.0, 0.10), (1.5, 0.14), (0.0, 0.18)] {
            let shadow = ellipse(p((32.0, 51.2)), 28.0 + grow, 2.0 + grow / 2.0);
            frame.fill(
                &shadow,
                Color::from_rgba(0.0, 0.0, 0.0, if self.dark { alpha * 1.6 } else { alpha }),
            );
        }

        // Front bezel (the thick lower edge) and the tapered top face.
        let bezel = Path::new(|b| {
            b.move_to(p((3.0, 33.0)));
            b.line_to(p((61.0, 33.0)));
            b.line_to(p((61.0, 43.0)));
            b.quadratic_curve_to(p((61.0, 50.0)), p((54.0, 50.0)));
            b.line_to(p((10.0, 50.0)));
            b.quadratic_curve_to(p((3.0, 50.0)), p((3.0, 43.0)));
            b.close();
        });
        frame.fill(&bezel, pal.base);
        let top = Path::new(|b| {
            b.move_to(p((3.0, 33.0)));
            b.line_to(p((11.0, 9.0)));
            b.quadratic_curve_to(p((12.0, 4.0)), p((18.0, 4.0)));
            b.line_to(p((46.0, 4.0)));
            b.quadratic_curve_to(p((52.0, 4.0)), p((53.0, 9.0)));
            b.line_to(p((61.0, 33.0)));
            b.quadratic_curve_to(p((62.0, 39.0)), p((55.0, 39.0)));
            b.line_to(p((9.0, 39.0)));
            b.quadratic_curve_to(p((2.0, 39.0)), p((3.0, 33.0)));
            b.close();
        });
        let gradient = canvas::gradient::Linear::new(p((8.0, 4.0)), p((40.0, 39.0)))
            .add_stop(0.0, pal.light)
            .add_stop(1.0, pal.mid);
        frame.fill(&top, Fill::from(canvas::Gradient::Linear(gradient)));

        // Chrome: bright rim along the top and left edge, dark seam above the bezel.
        let rim = Path::new(|b| {
            b.move_to(p((5.0, 31.0)));
            b.line_to(p((12.6, 9.6)));
            b.quadratic_curve_to(p((13.4, 6.2)), p((18.0, 6.2)));
            b.line_to(p((46.0, 6.2)));
        });
        let rim_stroke = |color: Color, width: f32| {
            Stroke::default()
                .with_color(color)
                .with_width(width)
                .with_line_cap(canvas::LineCap::Round)
                .with_line_join(canvas::LineJoin::Round)
        };
        frame.stroke(&rim, rim_stroke(Color::from_rgba(1.0, 1.0, 1.0, 0.55), 1.4));
        let seam = Path::line(p((4.5, 38.6)), p((59.5, 38.6)));
        frame.stroke(
            &seam,
            rim_stroke(Color::from_rgba(0.0, 0.0, 0.0, 0.35), 1.2),
        );
        let lip = Path::line(p((6.0, 39.9)), p((58.0, 39.9)));
        frame.stroke(&lip, rim_stroke(Color::from_rgba(1.0, 1.0, 1.0, 0.22), 0.9));

        // Vent slot and LED on the bezel.
        frame.stroke(
            &Path::line(p((14.0, 44.5)), p((29.0, 44.5))),
            rim_stroke(Color::from_rgba(0.0, 0.0, 0.0, 0.5), 3.0),
        );
        frame.stroke(
            &Path::line(p((14.0, 44.0)), p((29.0, 44.0))),
            rim_stroke(
                Color {
                    a: 0.6,
                    ..pal.letter
                },
                1.6,
            ),
        );
        if self.mounted {
            frame.fill(
                &Path::circle(p((51.0, 44.0)), 4.6),
                Color { a: 0.28, ..pal.led },
            );
        }
        frame.fill(&Path::circle(p((51.0, 44.0)), 2.6), pal.led);
        frame.fill(
            &Path::circle(p((50.3, 43.2)), 0.8),
            Color::from_rgba(1.0, 1.0, 1.0, 0.7),
        );

        // The actual drive letter, with a dark offset for legibility on the lighter gradient.
        let text = |at: Point, color: Color| Text {
            content: format!("{}:", self.letter.to_ascii_uppercase()),
            position: at,
            color,
            size: Pixels(22.0),
            font: iced::Font {
                weight: font::Weight::Bold,
                ..iced::Font::DEFAULT
            },
            horizontal_alignment: alignment::Horizontal::Center,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        };
        frame.fill_text(text(p((32.0, 24.8)), Color::from_rgba(0.0, 0.0, 0.0, 0.45)));
        frame.fill_text(text(p((32.0, 23.6)), pal.letter));

        vec![frame.into_geometry()]
    }
}

fn ellipse(center: Point, rx: f32, ry: f32) -> Path {
    Path::new(|b| {
        b.ellipse(path::arc::Elliptical {
            center,
            radii: Vector::new(rx, ry),
            rotation: Radians(0.0),
            start_angle: Radians(0.0),
            end_angle: Radians(std::f32::consts::TAU),
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_and_idle_disks_differ_in_both_themes() {
        for dark in [true, false] {
            let on = Drive {
                letter: 'Z',
                mounted: true,
                dark,
            }
            .palette();
            let off = Drive {
                letter: 'Z',
                mounted: false,
                dark,
            }
            .palette();
            assert_ne!(on.led, off.led);
            assert_ne!(on.mid, off.mid);
        }
    }

    #[test]
    fn letter_contrasts_with_casing() {
        fn lum(c: Color) -> f32 {
            let f = |v: f32| {
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
        }
        for (dark, mounted) in [(true, true), (true, false), (false, true), (false, false)] {
            let pal = Drive {
                letter: 'C',
                mounted,
                dark,
            }
            .palette();
            let (a, b) = (lum(pal.letter) + 0.05, lum(pal.mid) + 0.05);
            assert!(a.max(b) / a.min(b) >= 4.5, "dark={dark} mounted={mounted}");
        }
    }
}
