//! The few things GPUI has no ready-made element for.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, point, px, size, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Point, ShapedLine, SharedString, Style, TextAlign, Window,
};
use unicode_segmentation::UnicodeSegmentation;

/// CSS's cubic-bezier(x1, y1, x2, y2) at time `t` (0–1).
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let at = |a: f32, b: f32, s: f32| 3. * (1. - s) * (1. - s) * s * a + 3. * (1. - s) * s * s * b + s * s * s;
    let (mut low, mut high) = (0f32, 1f32);
    for _ in 0..20 {
        let mid = (low + high) / 2.;
        if at(x1, x2, mid) < t { low = mid } else { high = mid }
    }
    at(y1, y2, (low + high) / 2.)
}

pub fn ease(t: f32) -> f32 {
    bezier(0.25, 0.1, 0.25, 1., t)
}

pub fn ease_out(t: f32) -> f32 {
    bezier(0., 0., 0.58, 1., t)
}

/// How far (0–1) an animation that started at `start` is; `None` once it's over.
pub fn progress(start: Instant, duration: Duration) -> Option<f32> {
    let t = start.elapsed().as_secs_f32() / duration.as_secs_f32();
    (t < 1.).then_some(t)
}

/// Where an element was last drawn, for popups that open next to it.
pub type Spot = Rc<Cell<Bounds<Pixels>>>;

/// Put inside a `relative` element to keep `spot` up to date with its bounds.
pub fn mark(spot: &Spot) -> impl IntoElement + use<> {
    let spot = spot.clone();
    canvas(move |bounds, _, _| spot.set(bounds), |_, _, _, _| {}).absolute().inset_0()
}

/// A line of text with letter-spacing (in em), which GPUI text doesn't have.
pub struct Spaced {
    text: SharedString,
    spacing: f32,
}

pub fn spaced(text: impl Into<SharedString>, spacing: f32) -> Spaced {
    Spaced { text: text.into(), spacing }
}

impl Element for Spaced {
    /// The letters and where they go, and the line's height.
    type RequestLayoutState = (Vec<(ShapedLine, Point<Pixels>)>, Pixels);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style.line_height_in_pixels(window.rem_size());
        // Not rounded, as the line height above is.
        let line = f32::from(style.line_height.to_pixels(style.font_size, window.rem_size()));
        let top = super::controls::nudge(font_size.into(), line);
        let height = px(line);
        let gap = font_size * self.spacing;
        let shape = |text: SharedString| {
            let run = style.to_run(text.len());
            window.text_system().shape_line(text, font_size, &[run], None)
        };
        // Placed as in the whole line, so kerning is kept.
        let line = shape(self.text.clone());
        let letters: Vec<_> = self
            .text
            .grapheme_indices(true)
            .enumerate()
            .map(|(n, (at, letter))| {
                (shape(SharedString::from(letter.to_string())), point(line.x_for_index(at) + gap * n as f32, top))
            })
            .collect();
        let width = line.width + gap * letters.len() as f32;
        let layout = Style { size: size(width.into(), height.into()), flex_shrink: 0., ..Default::default() };
        (window.request_layout(layout, [], cx), (letters, line_height))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (letters, line_height): &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for (letter, at) in letters {
            let _ = letter.paint(bounds.origin + *at, *line_height, TextAlign::Left, None, window, cx);
        }
    }
}

/// Where the cards are, so that after a reorder each slides from where it was
/// to where the layout now puts it.
#[derive(Default)]
pub struct Slides {
    /// Where each card is laid out, whatever its slide currently shows.
    pub places: HashMap<String, Bounds<Pixels>>,
    drawn: HashMap<String, Point<Pixels>>,
    moves: HashMap<String, (Point<Pixels>, Instant)>,
    /// Cards that haven't been laid out since the last reorder.
    waiting: Vec<String>,
}

const SLIDE: Duration = Duration::from_millis(180);

impl Slides {
    /// Call right after changing the order.
    pub fn start(&mut self, except: &str) {
        self.waiting = self.places.keys().filter(|id| *id != except).cloned().collect();
    }

    /// Every card has been laid out since the last reorder.
    pub fn settled(&self) -> bool {
        self.waiting.is_empty()
    }

    fn offset(&mut self, id: &str, bounds: Bounds<Pixels>) -> Point<Pixels> {
        if let Some(i) = self.waiting.iter().position(|w| w == id) {
            self.waiting.swap_remove(i);
            if let Some(from) = self.drawn.get(id).map(|from| *from - bounds.origin).filter(|d| *d != Point::default()) {
                self.moves.insert(id.into(), (from, Instant::now()));
            }
        }
        let offset = self.moves.get(id).and_then(|(from, start)| {
            let left = 1. - bezier(0.2, 0.8, 0.2, 1., progress(*start, SLIDE)?);
            Some(point(from.x * left, from.y * left))
        });
        if offset.is_none() {
            self.moves.remove(id);
        }
        let offset = offset.unwrap_or_default();
        self.places.insert(id.into(), bounds);
        self.drawn.insert(id.into(), bounds.origin + offset);
        offset
    }
}

/// Wraps a card that slides when the order changes.
pub struct Sliding {
    id: String,
    slides: Rc<RefCell<Slides>>,
    child: AnyElement,
}

pub fn sliding(id: &str, slides: &Rc<RefCell<Slides>>, child: impl IntoElement) -> Sliding {
    Sliding { id: id.into(), slides: slides.clone(), child: child.into_any_element() }
}

impl Element for Sliding {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = self.slides.borrow_mut().offset(&self.id, bounds);
        if offset != Point::default() {
            window.request_animation_frame();
        }
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_matches_css() {
        for f in [ease, ease_out] {
            assert!(f(0.).abs() < 0.001 && (f(1.) - 1.).abs() < 0.001);
        }
        // Known values of CSS `ease` and `ease-out` half way.
        assert!((ease(0.5) - 0.802).abs() < 0.005);
        assert!((ease_out(0.5) - 0.685).abs() < 0.005);
    }
}
