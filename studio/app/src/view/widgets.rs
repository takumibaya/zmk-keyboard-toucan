//! Small shared parts: state marks, the segmented control, the strength slider and open strokes.

use super::palette::{col, pal};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::rc::Rc;

/// A line that is not closed back to its start (arrows, arcs, curves).
pub fn stroke_open(
    window: &mut Window,
    pts: &[Point<Pixels>],
    width: f32,
    color: Hsla,
    dashed: bool,
) {
    let mut path = PathBuilder::stroke(px(width));
    if dashed {
        path = path.dash_array(&[px(4.), px(3.)]);
    }
    path.move_to(pts[0]);
    for p in &pts[1..] {
        path.line_to(*p);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The 8px mark of one item: a dotted ring for a draft, a filled dot while only tried on the keyboard.
/// A draft wins when both apply.
pub fn state_mark(draft: bool, trial: bool) -> Option<Div> {
    let mark = div().size(px(8.)).flex_shrink_0().rounded_full();
    if draft {
        Some(
            mark.border_1()
                .border_dashed()
                .border_color(col(pal().accent_text)),
        )
    } else if trial {
        Some(mark.bg(col(pal().trial)))
    } else {
        None
    }
}

/// Mutually exclusive choices as one control: `(label, selected, enabled)` per segment.
pub fn segmented(
    id: &'static str,
    items: &[(&'static str, bool, bool)],
    on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Div {
    let p = pal();
    let on_pick = Rc::new(on_pick);
    div()
        .flex()
        .h(px(28.))
        .flex_shrink_0()
        .rounded(px(6.))
        .border_1()
        .border_color(col(p.control))
        .bg(col(p.window))
        .overflow_hidden()
        .children(
            items
                .iter()
                .enumerate()
                .map(|(i, &(label, selected, enabled))| {
                    let on_pick = on_pick.clone();
                    div()
                        .id((id, i))
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(12.))
                        .when(selected, |d| {
                            d.bg(col(p.accent_soft))
                                .text_color(col(p.accent_text))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .child(label)
                        .map(|d| {
                            if enabled {
                                d.cursor_pointer()
                                    .tab_index(0)
                                    .focus_visible(|s| s.bg(col(p.accent_soft)))
                                    .on_click(move |_, window, cx| on_pick(&i, window, cx))
                            } else {
                                d.opacity(0.45)
                            }
                        })
                }),
        )
}

/// One "feel" slider: label and state on top, the track with the standard tick (and a ring at the saved
/// value when it differs), the words for both ends below. Positions are 0..1 along the track.
pub struct FeelSlider {
    pub id: SharedString,
    pub label: SharedString,
    pub slider: Entity<SliderState>,
    pub word: SharedString,
    pub left: &'static str,
    pub right: &'static str,
    pub standard: f32,
    pub saved: Option<f32>,
    pub draft: bool,
    pub trial: bool,
}

pub fn feel_slider(
    s: FeelSlider,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let p = pal();
    let changed = s.draft || s.trial;
    let accessible: SharedString = format!("{}、{}", s.label, s.word).into();
    // The track is inset by half a thumb so that the tick and the ring line up with the thumb's centre.
    let at = |x: f32| relative(x.clamp(0.0, 1.0));
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(24.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(s.label))
                .children(state_mark(s.draft, s.trial))
                .when(changed, |d| {
                    d.child(
                        div()
                            .id(s.id.clone())
                            .size(px(24.))
                            .rounded_full()
                            .border_1()
                            .border_color(col(p.control))
                            .bg(col(p.window))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.border_color(col(p.accent)))
                            .child("↺")
                            .tooltip(|window, cx| {
                                Tooltip::new("保存した値に戻す").build(window, cx)
                            })
                            .on_click(on_reset),
                    )
                })
                .child(div().ml_auto().text_color(col(p.dim)).child(s.word)),
        )
        .child(
            div()
                .relative()
                .h(px(24.))
                .flex()
                .items_center()
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .right(px(8.))
                        .bottom(px(0.))
                        .h(px(6.))
                        .child(
                            div()
                                .absolute()
                                .left(at(s.standard))
                                .ml(px(-1.))
                                .w(px(2.))
                                .h_full()
                                .bg(col(p.strong)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .child(Slider::new(&s.slider).accessibility_label(accessible)),
                )
                .when_some(s.saved, |d, saved| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(8.))
                            .right(px(8.))
                            .top(px(8.))
                            .h(px(8.))
                            .child(
                                div()
                                    .absolute()
                                    .left(at(saved))
                                    .ml(px(-4.))
                                    .size(px(8.))
                                    .rounded_full()
                                    .bg(col(p.window))
                                    .border_1()
                                    .border_color(col(p.strong)),
                            ),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(col(p.dim))
                .child(s.left)
                .child(s.right),
        )
}
