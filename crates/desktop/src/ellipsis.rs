//! One line of text that never wraps: when it does not fit the width the layout gives it, it
//! is cut at a character boundary and ends in "…". The width is measured with the renderer's
//! own text shaping, so it depends on the real font, size and available width and not on a
//! character count. The original string is never changed; only what is drawn.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::paragraph::{self, Paragraph};
use iced::advanced::text::{self, LineHeight, Shaping, Text, Wrapping};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Widget, mouse};
use iced::{Color, Element, Length, Pixels, Point, Rectangle, Size, alignment};

const MARK: &str = "…";

/// `content` as one line: every control character (newline, tab, …) becomes a space.
pub(crate) fn one_line(content: &str) -> String {
    content
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) struct Ellipsis<Renderer: text::Renderer> {
    content: String,
    size: Pixels,
    font: Option<Renderer::Font>,
    color: Option<Color>,
}

pub(crate) fn ellipsis<Renderer: text::Renderer>(content: &str) -> Ellipsis<Renderer> {
    Ellipsis {
        content: content.to_owned(),
        size: Pixels(14.0),
        font: None,
        color: None,
    }
}

impl<Renderer: text::Renderer> Ellipsis<Renderer> {
    pub(crate) fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = size.into();
        self
    }

    pub(crate) fn font(mut self, font: impl Into<Renderer::Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    pub(crate) fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = Some(color.into());
        self
    }
}

#[derive(Default)]
struct State<P: Paragraph> {
    shown: paragraph::Plain<P>,
}

/// Width of `content` laid out on one line with the given text settings.
fn measure<P: Paragraph>(content: &str, size: Pixels, font: P::Font) -> f32 {
    P::with_text(line(content, size, font)).min_width()
}

fn line<F: Copy>(content: &str, size: Pixels, font: F) -> Text<&str, F> {
    Text {
        content,
        bounds: Size::INFINITY,
        size,
        line_height: LineHeight::default(),
        font,
        horizontal_alignment: alignment::Horizontal::Left,
        vertical_alignment: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    }
}

/// Characters that continue the one before them (accents, joiners, variation selectors,
/// skin tones): a cut never goes between them and what they modify.
fn continues(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}'
        | '\u{200c}' | '\u{200d}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0100}'..='\u{e01ef}')
}

/// Byte offsets where `text` may be cut: character boundaries that do not split a
/// character from its accents or joined parts.
fn cuts(text: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut before = None;
    for (at, c) in text.char_indices() {
        if at > 0 && !continues(c) && before != Some('\u{200d}') {
            out.push(at);
        }
        before = Some(c);
    }
    out
}

/// The longest prefix of `content` (cut where `cuts` allows) that, followed by "…", fits in
/// `room`; `content` itself, as one line, when it fits whole. Widths come from shaping the
/// real text, so the answer follows the font, the size and the room, not a character count.
pub(crate) fn fit<P: Paragraph>(content: &str, room: f32, size: Pixels, font: P::Font) -> String {
    let whole = one_line(content);
    if !room.is_finite() || measure::<P>(&whole, size, font) <= room {
        return whole;
    }
    let cuts = cuts(&whole);
    let with_mark = |k: usize| format!("{}{MARK}", whole[..cuts[k]].trim_end());
    // Widest prefix that fits: the width never shrinks when text is added, so bisect.
    let (mut fits, mut over) = (0, cuts.len());
    while over - fits > 1 {
        let mid = (fits + over) / 2;
        if measure::<P>(&with_mark(mid), size, font) <= room {
            fits = mid;
        } else {
            over = mid;
        }
    }
    with_mark(fits)
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for Ellipsis<Renderer>
where
    Renderer: text::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Renderer::Paragraph>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Renderer::Paragraph>::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State<Renderer::Paragraph>>();
        let font = self.font.unwrap_or_else(|| renderer.default_font());
        let room = limits.width(Length::Fill).max().width;
        let shown = fit::<Renderer::Paragraph>(&self.content, room, self.size, font);
        state.shown.update(Text {
            content: &shown,
            ..line("", self.size, font)
        });
        let height = state.shown.min_bounds().height;
        let width = if room.is_finite() {
            room
        } else {
            state.shown.min_width()
        };
        layout::Node::new(Size::new(width, height))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State<Renderer::Paragraph>>();
        let bounds = layout.bounds();
        renderer.fill_paragraph(
            state.shown.raw(),
            Point::new(bounds.x, bounds.y),
            self.color.unwrap_or(defaults.text_color),
            *viewport,
        );
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer: text::Renderer + 'a> From<Ellipsis<Renderer>>
    for Element<'a, Message, Theme, Renderer>
{
    fn from(widget: Ellipsis<Renderer>) -> Self {
        Element::new(widget)
    }
}
