//! The pieces every screen is made of: text, icons, buttons, switches, callouts.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    div, px, svg, AnyElement, AnyView, App, Div, ElementId, Hsla, MouseButton, Pixels, Render, SharedString, Stateful,
    Svg, TimedTransformation, Transformation, Window,
};

use super::assets;
use super::providers::Provider;
use super::theme::{halo, shadow, Theme, RADIUS, RADIUS_SM};

/// The line height everywhere unless noted, as a multiple of the text size.
pub const LINE: f32 = 1.45;

/// One line of text at `size`, exactly as tall as its line. (GPUI rounds line
/// heights to whole pixels, which adds up over a card.)
pub fn text(size: f32, content: impl Into<SharedString>) -> Div {
    let line = size * LINE;
    div().flex_none().text_size(px(size)).h(px(line)).top(nudge(size, line)).whitespace_nowrap().child(content.into())
}

/// A single line of text at the size set by what it's in, such as a button.
#[derive(IntoElement)]
pub struct Caption(SharedString);

pub fn caption(content: impl Into<SharedString>) -> Caption {
    Caption(content.into())
}

impl RenderOnce for Caption {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        text(window.text_style().font_size.to_pixels(window.rem_size()).into(), self.0)
    }
}

/// Text that wraps.
pub fn para(size: f32, content: impl Into<SharedString>) -> Div {
    let line = size * LINE;
    div().min_w_0().text_size(px(size)).min_h(px(line)).top(nudge(size, line)).child(content.into())
}

/// Segoe UI's letters take up this much above and below the baseline.
const ASCENT: f32 = 1.079;
const DESCENT: f32 = 0.251;

/// Where the baseline goes inside a line, in whole pixels: text then sits the
/// same distance from its surroundings everywhere.
fn whole_baseline(size: f32, line: f32) -> f32 {
    let (above, below) = ((ASCENT * size).round(), (DESCENT * size).round());
    above + ((line - above - below) / 2.).floor()
}

/// Moves text from where GPUI puts its baseline to `whole_baseline`.
pub fn nudge(size: f32, line: f32) -> Pixels {
    let drawn = (line.round() - (ASCENT + DESCENT) * size) / 2. + ASCENT * size;
    px(whole_baseline(size, line) - drawn)
}

/// How far down `small` text starts so it sits on the same baseline as `big`
/// text beside it (sizes and line heights in pixels).
pub fn baseline(big: (f32, f32), small: (f32, f32)) -> Pixels {
    px(whole_baseline(big.0, big.1) - whole_baseline(small.0, small.1))
}

pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("icon/{name}"))).size(px(size)).flex_none().text_color(color)
}

/// `weight` values the stylesheet uses that GPUI has no name for.
pub fn weight(value: f32) -> gpui::FontWeight {
    gpui::FontWeight(value)
}

/// The provider's logo on its colour.
pub fn avatar(p: &Provider) -> Div {
    let mut edge = halo(1., gpui::white().opacity(0.1));
    edge.inset = true;
    div()
        .size(px(32.))
        .flex_none()
        .rounded(px(RADIUS))
        .bg(gpui::rgb(p.color))
        .shadow(vec![edge])
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(assets::logo(p.kind)).size(px(18.)).text_color(gpui::white()))
}

pub fn pill(content: impl Into<SharedString>, t: &Theme) -> Div {
    empty_pill(t).child(text(11., content))
}

pub fn empty_pill(t: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .h(px(18.))
        .px(px(7.))
        .rounded_full()
        .text_size(px(11.))
        .font_weight(weight(600.))
        .bg(t.surface_2)
        .text_color(t.text_2)
        .border_1()
        .border_color(t.border)
}

/// A pill in a status colour.
pub fn tinted(pill: Div, color: Hsla) -> Div {
    pill.text_color(color).border_color(color.alpha(0.3)).bg(color.alpha(0.1))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    Primary,
    Danger,
    Ghost,
}

/// Where a control is: what's behind it, and whether it can be used now (not
/// when a dialog covers it).
#[derive(Clone, Copy)]
pub struct Place {
    pub theme: &'static Theme,
    pub behind: Hsla,
    pub active: bool,
}

/// Common to everything clickable: reachable with Tab, a focus outline, and a
/// press that doesn't start dragging what's underneath.
fn clickable(id: impl Into<ElementId>, at: Place) -> Stateful<Div> {
    let ring = at.theme.focus_ring(at.behind);
    div()
        .id(id)
        .relative()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(at.active, |b| b.tab_index(0).focus_visible(move |s| s.shadow(ring)))
}

/// A button. Give it content, then `on_click` unless it's disabled.
pub fn button(id: impl Into<ElementId>, look: Look, disabled: bool, at: Place) -> Stateful<Div> {
    let t = at.theme;
    let at = Place { active: at.active && !disabled, ..at };
    let (bg, border, color) = match look {
        Look::Plain => (t.surface, t.border, t.text),
        Look::Primary => (t.primary, gpui::transparent_black(), t.primary_text),
        Look::Danger => (t.danger, gpui::transparent_black(), gpui::white()),
        Look::Ghost => (gpui::transparent_black(), gpui::transparent_black(), t.text),
    };
    let (hover_bg, hover_border) = match look {
        Look::Plain => (t.surface_2, t.border_strong),
        Look::Primary => (t.primary_hover, t.border_strong),
        Look::Danger => (t.surface_2, t.border_strong),
        Look::Ghost => (t.surface_2, t.border_strong),
    };
    clickable(id, at)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(12.))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(color)
        .font_weight(weight(550.))
        .text_size(px(13.))
        .whitespace_nowrap()
        .when(look != Look::Ghost, |b| b.shadow(t.shadow_sm()))
        .map(|b| {
            if disabled {
                b.opacity(0.5)
            } else {
                b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(hover_border)).active(|s| s.top(px(0.5)))
            }
        })
}

pub fn small(button: Stateful<Div>) -> Stateful<Div> {
    button.h(px(28.)).px(px(10.)).text_size(px(12.5))
}

/// A square button with just an icon. `ghost` ones are smaller and have no box.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    size: f32,
    ghost: bool,
    at: Place,
) -> Stateful<Div> {
    // The design has icons in ghost buttons a little right of the middle.
    let shown = icon(name, size, at.theme.muted).left(px(if ghost { (size - 14.) / 2. } else { 0. }));
    icon_button_with(id, name, shown, ghost, at)
}

/// An icon button around an icon of your own, such as one that turns.
pub fn icon_button_with(
    id: impl Into<ElementId>,
    name: &'static str,
    shown: Svg,
    ghost: bool,
    at: Place,
) -> Stateful<Div> {
    let t = at.theme;
    let group: SharedString = format!("icon-button-{name}").into();
    clickable(id, at)
        .group(group.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .cursor_pointer()
        .map(|b| {
            if ghost {
                b.size(px(28.)).rounded(px(RADIUS_SM)).border_color(gpui::transparent_black())
            } else {
                b.size(px(32.)).rounded(px(RADIUS)).border_color(t.border).bg(t.surface).shadow(t.shadow_sm())
            }
        })
        .hover(|s| s.bg(t.surface_2).border_color(t.border_strong))
        .child(shown.group_hover(group, |s| s.text_color(t.text)))
}

/// Text that acts like a web link.
pub fn link(id: impl Into<ElementId>, size: f32, label: impl Into<SharedString>, disabled: bool, at: Place) -> Stateful<Div> {
    let t = at.theme;
    clickable(id, Place { active: at.active && !disabled, ..at })
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(size * LINE))
        .text_size(px(size))
        .font_weight(weight(550.))
        .text_color(if disabled { t.muted } else { t.primary })
        .whitespace_nowrap()
        .when(!disabled, |b| b.cursor_pointer().hover(|s| s.underline()))
        .child(text(size, label))
}

/// An on/off switch. `slide` is how far its thumb is towards "on" (0–1).
pub fn switch(id: impl Into<ElementId>, on: bool, slide: f32, disabled: bool, at: Place) -> Stateful<Div> {
    let t = at.theme;
    clickable(id, Place { active: at.active && !disabled, ..at })
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .border_1()
        .map(|s| if on { s.bg(t.primary).border_color(t.primary) } else { s.bg(t.surface_3).border_color(t.border_strong) })
        .when(!disabled, |s| s.cursor_pointer())
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(2. + 16. * slide))
                .size(px(14.))
                .rounded_full()
                .bg(gpui::white())
                .shadow(vec![shadow(1., 2., 0x0000004d)]),
        )
}

pub fn spinner(t: &Theme) -> Div {
    let turn = || TimedTransformation::rotation(Duration::from_millis(800), Transformation::default());
    div()
        .relative()
        .flex_none()
        .size(px(12.))
        .child(icon("ring", 12., t.track).absolute().top_0().left_0())
        .child(icon("arc", 12., t.primary).absolute().top_0().left_0().with_timed_transformation(turn()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Danger,
}

/// A boxed message with an icon.
pub fn callout(tone: Tone, name: &'static str, t: &Theme) -> Callout {
    let (bg, border, color) = match tone {
        Tone::Info => (t.info_soft, t.primary.alpha(0.18), t.primary),
        Tone::Danger => (t.danger_soft, t.danger.alpha(0.22), t.danger),
    };
    let body = div().flex().flex_col().min_w_0().items_start().gap(px(6.));
    Callout {
        outer: div()
            .flex()
            .items_start()
            .gap(px(10.))
            .px(px(12.))
            .py(px(11.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_size(px(12.5))
            .text_color(t.text_2)
            .child(icon(name, 18., color).mt(px(1.))),
        body,
    }
}

#[derive(IntoElement)]
pub struct Callout {
    outer: Div,
    body: Div,
}

impl ParentElement for Callout {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Callout {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.outer.child(self.body)
    }
}

/// The small text box that explains what's under the pointer.
struct Tip {
    text: SharedString,
    theme: &'static Theme,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div().font(super::theme::ui_font(cx, 400.)).pt(px(4.)).child(
            div()
                .max_w(px(400.))
                .px(px(9.))
                .py(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(t.border_strong)
                .bg(t.surface)
                .shadow(vec![shadow(2., 8., 0x00000033)])
                .text_color(t.text_2)
                .text_size(px(12.))
                .line_height(gpui::relative(1.35))
                .child(self.text.clone()),
        )
    }
}

/// For `.tooltip(..)`.
pub fn tip(text: impl Into<SharedString>, theme: &'static Theme) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip { text: text.clone(), theme }).into()
}
