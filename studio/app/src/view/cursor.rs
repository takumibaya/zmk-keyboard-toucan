//! The cursor screen: speed, acceleration with its curve, the second-finger slow-down and inertia.
//! Also the feel slider and number row that the gesture screen shares.

use super::gesture::{pair_notice, switch_row};
use super::*;
use crate::ext_model::{self, ExtOp, FeelSpec, GField, GestureConflict, PField};
use crate::rpc::{pb, FEATURE_POINTER};
use crate::{Control, Feel};

/// Where a raw value sits on its track, 0..1.
fn track(spec: &FeelSpec, raw: u32) -> f32 {
    (ext_model::slider_pos(spec, raw) / 100.0) as f32
}

fn card() -> Div {
    let p = pal();
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(10.))
        .border_1()
        .border_color(col(p.border))
        .bg(col(p.card))
}

/// Speed on the horizontal axis, gain on the vertical: the edited curve ("いま") and the saved one.
fn curve_graph(width: f32, edit: &pb::PointerParams, saved: &pb::PointerParams) -> Div {
    const H: f32 = 160.0;
    let p = pal();
    let (xmax, ymax) = ext_model::curve_extent(&[edit, saved]);
    let map = move |(x, y): (f32, f32)| (x / xmax * (width - 72.0), H - y / ymax * (H - 12.0));
    let edited: Vec<_> = ext_model::curve_points(edit, xmax, 60)
        .into_iter()
        .map(map)
        .collect();
    let kept: Vec<_> = ext_model::curve_points(saved, xmax, 60)
        .into_iter()
        .map(map)
        .collect();
    let label = |text: &'static str, at: Option<&(f32, f32)>, offset: f32, color: u32| {
        let (x, y) = at.copied().unwrap_or_default();
        div()
            .absolute()
            .left(px(x + 4.0))
            .top(px(y - 9.0 + offset))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(col(color))
            .child(text)
    };
    // Keep the two words apart when the curves end at the same height.
    let apart = match (edited.last(), kept.last()) {
        (Some(a), Some(b)) if (a.1 - b.1).abs() < 16.0 => 16.0,
        _ => 0.0,
    };
    let labels = [
        label("いま", edited.last(), 0.0, p.accent_text),
        label("保存済み", kept.last(), apart, p.dim),
    ];
    let small = |text: &'static str| {
        div()
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(col(p.dim))
            .child(text)
    };
    card()
        .gap(px(4.))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("速さの変わり方"),
        )
        .child(small("カーソルが速い"))
        .child(
            div()
                .relative()
                .h(px(H))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let p = pal();
                            stroke_open(
                                window,
                                &points(bounds.origin, &kept),
                                2.0,
                                col(p.strong),
                                true,
                            );
                            stroke_open(
                                window,
                                &points(bounds.origin, &edited),
                                2.5,
                                col(p.accent),
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .children(labels),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .child(small("指がゆっくり"))
                .child(small("指が速い")),
        )
}

/// The pad with one resting finger and one moving finger.
fn slow_figure() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds, _, window, _| {
            let p = pal();
            let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let disc = |window: &mut Window, x: f32, y: f32, fill: Hsla| {
                let area = Bounds::new(at(x - 9.0, y - 9.0), size(px(18.), px(18.)));
                window.paint_quad(quad(
                    area,
                    px(9.),
                    fill,
                    px(2.),
                    col(pal().accent),
                    BorderStyle::default(),
                ));
            };
            window.paint_quad(quad(
                Bounds::new(at(0., 0.), bounds.size),
                px(10.),
                col(p.sunken),
                px(1.),
                col(p.control),
                BorderStyle::default(),
            ));
            disc(window, 28.0, 58.0, col(p.accent).opacity(0.45));
            disc(window, 56.0, 46.0, col(p.accent).opacity(0.18));
            stroke_open(
                window,
                &[at(62.0, 36.0), at(80.0, 20.0)],
                3.0,
                col(p.accent),
                false,
            );
            stroke_open(
                window,
                &[at(70.0, 20.0), at(80.0, 20.0), at(80.0, 30.0)],
                3.0,
                col(p.accent),
                false,
            );
        },
    )
    .w(px(96.))
    .h(px(89.))
    .flex_shrink_0()
}

impl Editor {
    fn control(&self, feel: Feel) -> Option<&Control> {
        self.controls.iter().find(|c| c.feel == feel)
    }

    /// The value the keyboard has now for a feel slider.
    fn feel_current(&self, feel: Feel) -> Option<u32> {
        let data = self.ext.data()?;
        match feel {
            Feel::Gesture(f) => data
                .gesture
                .as_ref()?
                .current
                .as_ref()
                .map(|p| ext_model::gget(p, f)),
            Feel::Pointer(f) => data
                .pointer
                .as_ref()?
                .current
                .as_ref()
                .map(|p| ext_model::pget(p, f)),
            Feel::CursorSpeed => data
                .pointer
                .as_ref()?
                .current
                .as_ref()
                .map(|p| (p.xy_mul as u64 * 1000 / p.xy_div.max(1) as u64) as u32),
            Feel::ScrollSpeed => data
                .pointer
                .as_ref()?
                .current
                .as_ref()
                .map(|p| (p.scroll_mul as u64 * 1000 / p.scroll_div.max(1) as u64) as u32),
        }
    }

    /// One strength slider, when the firmware has the setting.
    pub(super) fn feel(
        &self,
        feel: Feel,
        label: SharedString,
        left: &'static str,
        right: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let c = self.control(feel)?;
        let (now, current, saved) = (
            self.feel_value(feel)?,
            self.feel_current(feel)?,
            self.feel_saved(feel)?,
        );
        let slider = FeelSlider {
            id: format!("reset-{label}").into(),
            word: ext_model::strength_label(ext_model::slider_pos(&c.spec, now), left, right)
                .into(),
            label,
            slider: c.slider.clone(),
            left,
            right,
            standard: (c.spec.standard_pos() / 100.0) as f32,
            saved: (saved != now).then(|| track(&c.spec, saved)),
            draft: now != current,
            trial: current != saved,
        };
        Some(feel_slider(
            slider,
            cx.listener(move |this, _, window, cx| this.set_feel(feel, saved, window, cx)),
        ))
    }

    /// "数値で調整": the raw value with its unit, range and saved value.
    pub(super) fn number_row(
        &self,
        feel: Feel,
        label: &'static str,
        unit: &'static str,
        min: i32,
        max: i32,
    ) -> Div {
        let saved = self
            .feel_saved(feel)
            .map_or(String::new(), |v| v.to_string());
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(12.)).child(label))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(
                        self.control(feel)
                            .and_then(|c| c.input.as_ref())
                            .map(|i| div().w(px(90.)).child(Input::new(i))),
                    )
                    .child(note(format!("{unit}　{min}〜{max}　保存 {saved}"))),
            )
    }

    pub(super) fn cursor_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_POINTER, "カーソル", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else {
            return self.loading();
        };
        let (Some(info), Some(pointer), Some(edit)) = (
            data.pointer_info(),
            data.pointer.as_ref(),
            self.pointer_edit.as_ref(),
        ) else {
            return self.loading();
        };
        let p = pal();
        let saved = pointer.saved.clone().unwrap_or_default();
        let curve_info = data.curve_info();
        let smooth = curve_info.is_some() && edit.curve == ext_model::CURVE_SMOOTH;
        let narrow = f32::from(window.viewport_size().width) < 1280.0;
        let right = if narrow { 360.0 } else { 440.0 };
        let problems = self.pointer_problems();

        let mut left = div().flex_1().min_w_0().flex().flex_col().gap(px(16.));
        if info.xy_scale {
            left = left.child(card().children(self.feel(
                Feel::CursorSpeed,
                "カーソルの速さ".into(),
                "遅い",
                "速い",
                cx,
            )));
        }
        if info.accel {
            let mut accel = card().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("加速"))
                    .when_some(curve_info, |d, ci| {
                        let choices = [ext_model::CURVE_SMOOTH, ext_model::CURVE_STANDARD];
                        let segments = choices.map(|c| {
                            (
                                if c == ext_model::CURVE_SMOOTH {
                                    "なめらか"
                                } else {
                                    "従来"
                                },
                                edit.curve == c,
                                ext_model::curve_supported(ci, c),
                            )
                        });
                        let pick = cx.listener(move |this, i: &usize, _, cx| {
                            this.edit_pointer(cx, |p| p.curve = choices[*i])
                        });
                        d.child(segmented("curve", &segments, pick))
                    }),
            );
            let rows: &[(PField, &'static str, &'static str)] = if smooth {
                &[
                    (PField::LowGain, "遅い", "速い"),
                    (PField::HighGain, "遅い", "速い"),
                    (PField::MidSpeed, "早い", "遅い"),
                    (PField::RampWidth, "急", "ゆるやか"),
                    (PField::Smoothing, "弱い", "強い"),
                ]
            } else {
                &[
                    (PField::Sensitivity, "弱い", "強い"),
                    (PField::MinFactor, "遅い", "速い"),
                    (PField::MaxFactor, "遅い", "速い"),
                    (PField::SpeedThreshold, "早い", "遅い"),
                    (PField::SpeedMax, "早い", "遅い"),
                    (PField::YBoost, "標準", "大きい"),
                ]
            };
            accel = accel.children(rows.iter().filter_map(|&(f, l, r)| {
                self.feel(Feel::Pointer(f), ext_model::pfield_label(f).into(), l, r, cx)
            }));
            accel = accel.child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .id("numbers-toggle")
                            .cursor_pointer()
                            .tab_index(0)
                            .text_size(px(12.))
                            .text_color(col(p.dim))
                            .child(if self.numbers_open {
                                "▾ 数値で調整"
                            } else {
                                "▸ 数値で調整"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.numbers_open = !this.numbers_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("pointer-check")
                            .small()
                            .label("効いているか確認")
                            .disabled(self.busy.is_some() || self.demo)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pointer_checks += 1;
                                this.ext_run(ExtOp::RefreshPointer, cx)
                            })),
                    ),
            );
            if self.pointer_checks > 0 {
                let working = pointer.activity & ext_model::POINTER_ACTIVITY_CURSOR != 0;
                accel = accel.child(if working {
                    div().text_color(col(p.ok)).child("加速は効いています")
                } else if self.pointer_checks == 1 {
                    div().child("パッドを動かしてから、もう一度押してください")
                } else {
                    div()
                        .text_color(col(p.danger))
                        .child("今のファームでは加速が効いていません")
                });
            }
            if self.numbers_open {
                let specs = ext_model::active_specs(info, curve_info, edit.curve);
                accel =
                    accel.children(specs.iter().map(|s| {
                        self.number_row(Feel::Pointer(s.field), ext_model::pfield_label(s.field), "", s.min, s.max)
                    }));
            }
            left = left.child(accel);
        }
        left = left.children(problems.iter().map(|(_, m)| {
            div()
                .text_size(px(12.))
                .text_color(col(p.danger))
                .child(m.clone())
        }));

        let gesture_info = data.gesture_info();
        let gesture = self.gesture_edit.as_ref();
        let mut side = div()
            .w(px(right))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(16.));
        if info.accel {
            side = side.child(curve_graph(right - 34.0, edit, &saved));
        }
        // The first Toucan has no two-finger scroll item to hold its scroll speed.
        if info.scroll_scale && !gesture_info.is_some_and(|i| i.multi_touch) {
            side = side.child(card().children(self.feel(
                Feel::ScrollSpeed,
                "スクロールの速さ".into(),
                "遅い",
                "速い",
                cx,
            )));
        }
        if let (Some(gi), Some(g)) = (gesture_info, gesture) {
            if let Some(range) = gi.slow_percent {
                let standard =
                    ext_model::gesture_standard(GField::SlowPercent, range.min.max(1), range.max);
                let mut slow = card().child(switch_row(
                    "slow",
                    "2本目の指で減速",
                    g.slow_percent != 0,
                    cx.listener(move |this, &on, _, cx| {
                        this.edit_gesture(cx, |g| g.slow_percent = if on { standard } else { 0 })
                    }),
                ));
                if ext_model::gesture_conflicts(g).contains(&GestureConflict::TipTapAndSlowPercent)
                {
                    let c = GestureConflict::TipTapAndSlowPercent;
                    slow = slow.child(pair_notice(
                        c.title_cursor(),
                        c.message(),
                        Button::new("tiptap-off")
                            .small()
                            .label(c.action_cursor())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit_gesture(cx, |g| {
                                    ext_model::ExtraGesture::TipTap.set_on(g, false)
                                })
                            })),
                    ));
                }
                slow = slow.child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .items_center()
                        .child(slow_figure())
                        .children(
                            (g.slow_percent != 0)
                                .then(|| {
                                    self.feel(
                                        Feel::Gesture(GField::SlowPercent),
                                        ext_model::gfield_label(GField::SlowPercent).into(),
                                        "遅い",
                                        "速い",
                                        cx,
                                    )
                                })
                                .flatten()
                                .map(|d| d.flex_1()),
                        ),
                );
                side = side.child(slow);
            }
            if let Some(range) = gi.cursor_inertia {
                let standard =
                    ext_model::gesture_standard(GField::CursorInertia, range.min.max(1), range.max);
                side = side.child(
                    card()
                        .child(switch_row(
                            "inertia",
                            "カーソルの慣性",
                            g.cursor_inertia != 0,
                            cx.listener(move |this, &on, _, cx| {
                                this.edit_gesture(cx, |g| {
                                    g.cursor_inertia = if on { standard } else { 0 }
                                })
                            }),
                        ))
                        .children(
                            (g.cursor_inertia != 0)
                                .then(|| {
                                    self.feel(
                                        Feel::Gesture(GField::CursorInertia),
                                        ext_model::gfield_label(GField::CursorInertia).into(),
                                        "弱い",
                                        "強い",
                                        cx,
                                    )
                                })
                                .flatten(),
                        ),
                );
            }
        }
        div()
            .id("cursor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .max_w(px(1120.))
                    .mx_auto()
                    .flex()
                    .items_start()
                    .gap(px(24.))
                    .child(left)
                    .child(side),
            )
            .into_any_element()
    }
}
