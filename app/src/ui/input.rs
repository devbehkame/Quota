//! A single-line text field: typing (with input methods), selection, the usual
//! shortcuts, undo, and hiding for keys.

use std::ops::Range;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, fill, point, px, relative, size, App, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use super::theme::Theme;

const BULLET: char = '•';

pub struct Input {
    focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    selected: Range<usize>,
    reversed: bool,
    /// Text an input method is still composing.
    marked: Option<Range<usize>>,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled left to keep the cursor in view.
    scroll: Pixels,
    selecting: bool,
    undo: Vec<(String, Range<usize>)>,
    redo: Vec<(String, Range<usize>)>,
    cursor_on: bool,
    blink: Option<Task<()>>,
    max_chars: usize,
    numeric: bool,
    pub hidden: bool,
}

impl Input {
    pub fn new(text: &str, placeholder: &str, cx: &mut Context<Self>) -> Self {
        Input {
            focus: cx.focus_handle().tab_stop(true).tab_index(0),
            text: text.into(),
            placeholder: SharedString::from(placeholder.to_string()),
            selected: text.len()..text.len(),
            reversed: false,
            marked: None,
            line: None,
            bounds: None,
            scroll: px(0.),
            selecting: false,
            undo: Vec::new(),
            redo: Vec::new(),
            cursor_on: true,
            blink: None,
            max_chars: 4096,
            numeric: false,
            hidden: false,
        }
    }

    pub fn max_chars(mut self, max: usize) -> Self {
        self.max_chars = max;
        self
    }

    /// Only takes digits and a decimal point.
    pub fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }

    /// For keys: shows bullets, and doesn't let them be copied.
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.into();
        self.selected = text.len()..text.len();
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        cx.notify();
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    fn move_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.selected = at..at;
        self.reversed = false;
        self.show_cursor(cx);
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = at;
        } else {
            self.selected.end = at;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        self.show_cursor(cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.show_cursor(cx);
    }

    /// Solid while typing or moving, then blinking again.
    fn show_cursor(&mut self, cx: &mut Context<Self>) {
        self.cursor_on = true;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let blinked = this.update(cx, |this, cx| {
                    this.cursor_on = !this.cursor_on;
                    cx.notify();
                });
                if blinked.is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }

    fn previous_word(&self, at: usize) -> usize {
        if self.hidden {
            return 0;
        }
        self.text[..at].unicode_word_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_word(&self, at: usize) -> usize {
        if self.hidden {
            return self.text.len();
        }
        self.text[at..].unicode_word_indices().map(|(i, _)| at + i).find(|i| *i > at).unwrap_or(self.text.len())
    }

    fn edit(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        let kept = self.text.chars().count() - self.text[range.clone()].chars().count();
        let new: String = new
            .chars()
            .filter(|c| !c.is_control() && (!self.numeric || c.is_ascii_digit() || *c == '.'))
            .take(self.max_chars.saturating_sub(kept))
            .collect();
        self.undo.push((self.text.clone(), self.selected.clone()));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.text.replace_range(range.clone(), &new);
        self.marked = None;
        self.move_to(range.start + new.len(), cx);
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let now = (self.text.clone(), self.selected.clone());
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((text, selected)) = from.pop() else { return };
        to.push(now);
        self.text = text;
        self.selected = selected;
        self.reversed = false;
        self.marked = None;
        self.show_cursor(cx);
    }

    fn copy(&self, cx: &mut Context<Self>) -> bool {
        if self.selected.is_empty() || self.hidden {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        let (ctrl, shift) = (m.control || m.platform, m.shift);
        if m.alt {
            return;
        }
        let at = self.cursor();
        let go = |this: &mut Self, to: usize, cx: &mut Context<Self>| {
            if shift { this.select_to(to, cx) } else { this.move_to(to, cx) }
        };
        match event.keystroke.key.as_str() {
            "left" if !shift && !ctrl && !self.selected.is_empty() => self.move_to(self.selected.start, cx),
            "right" if !shift && !ctrl && !self.selected.is_empty() => self.move_to(self.selected.end, cx),
            "left" => go(self, if ctrl { self.previous_word(at) } else { self.previous(at) }, cx),
            "right" => go(self, if ctrl { self.next_word(at) } else { self.next(at) }, cx),
            "home" | "up" => go(self, 0, cx),
            "end" | "down" => go(self, self.text.len(), cx),
            key @ ("backspace" | "delete") => {
                let mut range = self.selected.clone();
                if range.is_empty() {
                    range = match (key, ctrl) {
                        ("backspace", true) => self.previous_word(at)..at,
                        ("backspace", false) => self.previous(at)..at,
                        (_, true) => at..self.next_word(at),
                        (_, false) => at..self.next(at),
                    };
                }
                if !range.is_empty() {
                    self.edit(range, "", cx);
                }
            }
            "a" if ctrl => self.select_all(cx),
            "c" if ctrl => {
                self.copy(cx);
            }
            "x" if ctrl => {
                if self.copy(cx) {
                    self.edit(self.selected.clone(), "", cx);
                }
            }
            "v" if ctrl => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit(self.selected.clone(), &text, cx);
                }
            }
            "z" if ctrl => self.step(!shift, cx),
            "y" if ctrl => self.step(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        let at = self.index_at(event.position);
        match event.click_count {
            2 if !self.hidden => {
                let word = self.text.split_word_bound_indices().find(|(i, w)| (*i..=i + w.len()).contains(&at));
                self.selected = word.map_or(0..self.text.len(), |(i, w)| i..i + w.len());
                self.reversed = false;
                self.show_cursor(cx);
            }
            n if n >= 2 => self.select_all(cx),
            _ => {
                self.selecting = true;
                if event.modifiers.shift { self.select_to(at, cx) } else { self.move_to(at, cx) }
            }
        }
    }

    /// The text as drawn.
    fn shown(&self) -> SharedString {
        if self.hidden {
            self.text.chars().map(|_| BULLET).collect::<String>().into()
        } else {
            self.text.clone().into()
        }
    }

    fn to_shown(&self, at: usize) -> usize {
        if self.hidden { self.text[..at].chars().count() * BULLET.len_utf8() } else { at }
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.bounds, self.line.as_ref()) else { return 0 };
        let at = line.closest_index_for_x(position.x - bounds.left() + self.scroll);
        if self.hidden {
            let nth = at / BULLET.len_utf8();
            return self.text.char_indices().nth(nth).map_or(self.text.len(), |(i, _)| i);
        }
        at.min(self.text.len())
    }

    fn utf8(&self, utf16: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.text.char_indices() {
            if units >= utf16 {
                return i;
            }
            units += c.len_utf16();
        }
        self.text.len()
    }

    fn utf16(&self, range: &Range<usize>) -> Range<usize> {
        let units = |at: usize| self.text[..at].encode_utf16().count();
        units(range.start)..units(range.end)
    }
}

impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.utf8(range.start)..self.utf8(range.end);
        actual.replace(self.utf16(&range));
        // Keys aren't handed to input methods.
        let text = &self.text[range];
        Some(if self.hidden { text.chars().map(|_| BULLET).collect() } else { text.into() })
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16(&self.selected), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.utf8(r.start)..self.utf8(r.end))
            .or(self.marked.clone())
            .unwrap_or(self.selected.clone());
        self.edit(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = range
            .as_ref()
            .map(|r| self.utf8(r.start))
            .or(self.marked.as_ref().map(|r| r.start))
            .unwrap_or(self.selected.start);
        self.replace_text_in_range(range, text, window, cx);
        let end = self.selected.end;
        self.marked = (end > start).then_some(start..end);
        if let Some(selected) = selected {
            let base = self.utf16(&(0..start)).end;
            let at = |offset: usize| self.utf8(base + offset).min(end);
            self.selected = at(selected.start)..at(selected.end);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.line.as_ref()?;
        let x = |at| bounds.left() - self.scroll + line.x_for_index(self.to_shown(self.utf8(at)));
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn character_index_for_point(
        &mut self,
        at: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.index_at(at);
        Some(self.utf16(&(0..at)).end)
    }
}

/// The text, cursor and selection inside a field.
struct Line {
    input: Entity<Input>,
    theme: &'static Theme,
}

struct Drawn {
    line: ShapedLine,
    scroll: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Drawn;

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
        let style = Style { size: size(relative(1.).into(), window.line_height().into()), ..Default::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Drawn {
        let t = self.theme;
        let input = self.input.read(cx);
        let style = window.text_style();
        let empty = input.text.is_empty();
        let text = if empty { input.placeholder.clone() } else { input.shown() };
        let mut run = style.to_run(text.len());
        if empty {
            run.color = t.placeholder();
        }
        let runs: Vec<TextRun> = match &input.marked {
            Some(marked) if !empty => {
                let (a, b) = (input.to_shown(marked.start), input.to_shown(marked.end));
                let underline = UnderlineStyle { color: Some(run.color), thickness: px(1.), wavy: false };
                [(a, None), (b - a, Some(underline)), (text.len() - b, None)]
                    .into_iter()
                    .filter(|(len, _)| *len > 0)
                    .map(|(len, underline)| TextRun { len, underline, ..run.clone() })
                    .collect()
            }
            _ => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(text, font_size, &runs, None);

        let x = |at: usize| if empty { px(0.) } else { line.x_for_index(input.to_shown(at)) };
        let cursor = x(input.cursor());
        let width = bounds.size.width;
        let end = if empty { px(0.) } else { line.width };
        // Keep the cursor (one pixel wide) in view, and no gap after the text.
        let mut scroll = input.scroll.min((end + px(1.) - width).max(px(0.)));
        scroll = scroll.min(cursor).max(cursor + px(1.) - width).max(px(0.));
        let origin = bounds.origin - point(scroll, px(0.));

        let focused = input.focus.is_focused(window);
        let selection = (focused && !input.selected.is_empty()).then(|| {
            let (a, b) = (x(input.selected.start), x(input.selected.end));
            let area = Bounds::from_corners(origin + point(a, px(0.)), point(origin.x + b, bounds.bottom()));
            fill(area, t.selection())
        });
        let blink = focused && window.is_window_active() && input.cursor_on && input.selected.is_empty();
        let cursor = blink.then(|| {
            // As tall as the letters, not the line.
            let tall = font_size * 1.33;
            let top = origin.y + (bounds.size.height - tall) / 2.;
            fill(Bounds::new(point(origin.x + cursor, top), size(px(1.), tall)), t.text)
        });
        Drawn { line, scroll, cursor, selection }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut Drawn,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
        if let Some(selection) = drawn.selection.take() {
            window.paint_quad(selection);
        }
        let origin = bounds.origin - point(drawn.scroll, px(0.));
        let line_height = window.line_height();
        let _ = drawn.line.paint(origin, line_height, TextAlign::Left, None, window, cx);
        if let Some(cursor) = drawn.cursor.take() {
            window.paint_quad(cursor);
        }
        let (line, scroll) = (drawn.line.clone(), drawn.scroll);
        self.input.update(cx, |input, _| {
            input.line = (!input.text.is_empty()).then_some(line);
            input.bounds = Some(bounds);
            input.scroll = scroll;
        });
    }
}

/// What goes inside a field's box: draws the text, and takes the keyboard and mouse.
pub fn line(input: &Entity<Input>, theme: &'static Theme, window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    let focus = input.read(cx).focus.clone();
    let focused = focus.is_focused(window);
    if focused != input.read(cx).blink.is_some() {
        input.update(cx, |input, cx| if focused { input.show_cursor(cx) } else { input.blink = None });
    }
    div()
        .id(("input", input.entity_id()))
        .track_focus(&focus)
        .size_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .cursor(CursorStyle::IBeam)
        .on_key_down(to(input, Input::on_key))
        .on_mouse_down(MouseButton::Left, to(input, Input::on_mouse_down))
        .on_mouse_move(to(input, |this, event: &MouseMoveEvent, _, cx| {
            if this.selecting && event.pressed_button == Some(MouseButton::Left) {
                let at = this.index_at(event.position);
                this.select_to(at, cx);
            }
        }))
        .on_mouse_up(MouseButton::Left, to(input, |this, _: &MouseUpEvent, _, _| this.selecting = false))
        .on_mouse_up_out(MouseButton::Left, to(input, |this, _: &MouseUpEvent, _, _| this.selecting = false))
        .child(Line { input: input.clone(), theme })
}

/// `cx.listener`, for an entity other than the one being drawn.
fn to<E: 'static>(
    input: &Entity<Input>,
    f: impl Fn(&mut Input, &E, &mut Window, &mut Context<Input>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let input = input.downgrade();
    move |event, window, cx| {
        let _ = input.update(cx, |input, cx| f(input, event, window, cx));
    }
}
