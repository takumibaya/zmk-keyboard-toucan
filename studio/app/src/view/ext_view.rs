//! Screens for the firmware extension: combos, macros, touchpad, and their right-pane inspector.

use super::*;
use crate::ext_model::{self, Ext, ExtOp};
use crate::rpc::{pb, FEATURE_COMBO, FEATURE_MACRO};
use crate::{MacroEdit, PickerTarget};
use std::cell::Cell;
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(col(pal().border))
        .bg(col(pal().window))
}

fn problem_list(problems: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(problems.iter().map(|p| {
            div()
                .text_size(px(11.5))
                .text_color(col(pal().danger))
                .child(format!("• {p}"))
        }))
}

impl Editor {
    // ------------------------------------------------------------ shared

    /// A screen-wide notice instead of the screen when the extension (or the feature) is not there.
    pub(super) fn ext_unavailable(
        &self,
        feature: u32,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let message = |title: String,
                       body: String,
                       detail: Option<String>,
                       retry: bool,
                       cx: &mut Context<Self>| {
            div()
                .mx_auto()
                .mt(px(60.))
                .max_w(px(480.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .text_center()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .child(title),
                )
                .child(note(body).text_size(px(12.)))
                .when_some(detail, |d, t| d.child(note(t)))
                .when(retry, |d| {
                    d.child(
                        Button::new("ext-retry")
                            .label("再読み込み")
                            .disabled(self.busy.is_some() || self.demo)
                            .on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))),
                    )
                })
                .into_any_element()
        };
        match &self.ext {
            Ext::Unknown => Some(message(
                format!("{name}を読み込めていません"),
                "キーボードに接続して読み込むと表示されます。".into(),
                None,
                true,
                cx,
            )),
            Ext::Unsupported(reason) => Some(message(
                format!("このファームでは{name}を設定できません"),
                "対応するファームを書き込むと使えます。キー割り当てはこのまま使えます。".into(),
                Some(reason.clone()),
                false,
                cx,
            )),
            Ext::Failed(reason) => Some(message(format!("{name}の情報を読み込めませんでした"), reason.clone(), None, true, cx)),
            Ext::Ready(data) if !data.has(feature) => Some(message(
                format!("このファームでは{name}を設定できません"),
                "対応するファームを書き込むと使えます。キー割り当てはこのまま使えます。".into(),
                None,
                false,
                cx,
            )),
            Ext::Ready(_) => None,
        }
    }

    /// The last answer of the keyboard about this screen.
    fn ext_message(&self) -> Option<Div> {
        self.ext_msg.clone().map(|(m, err)| div().flex_shrink_0().text_size(px(12.)).text_color(col(if err { pal().danger } else { pal().ok })).child(m))
    }

    fn ext_pane_shell() -> Stateful<Div> {
        div()
            .id("ext-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
    }

    // ------------------------------------------------------------ the keyboard figure (mini)

    /// The physical layout drawn small. `marks` are highlighted; `labels` shows the BASE layer's keycap text.
    /// A clickable board toggles combo key positions.
    fn mini_board(
        &self,
        marks: &[u32],
        unit: f32,
        labels: bool,
        clickable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let keys = &snapshot.layout().keys;
        let ext = layout_extent(keys);
        let pad = if clickable { 10.0 } else { 5.0 };
        let (bw, bh) = (
            (ext[2] - ext[0]) * unit + 2.0 * pad,
            (ext[3] - ext[1]) * unit + 2.0 * pad,
        );
        let to_px = |p: [f32; 2]| ((p[0] - ext[0]) * unit + pad, (p[1] - ext[1]) * unit + pad);
        let shrink = if unit >= 28.0 { -3.0 } else { -1.2 };
        let layer_list = snapshot.layer_list();
        let mut paints = Vec::new();
        let mut caps = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let corners = key_corners(key);
            let marked = marks.contains(&(i as u32));
            let inset = scale_about(&corners, shrink, unit);
            let outline: Vec<(f32, f32)> =
                rounded_polygon(&inset, (if unit >= 28.0 { 6.0 } else { 2.0 }) / unit, 3)
                    .into_iter()
                    .map(to_px)
                    .collect();
            let (fill, border, width) = if marked {
                (
                    col(pal().accent_soft),
                    col(pal().accent),
                    if unit >= 28.0 { 2.0 } else { 1.5 },
                )
            } else {
                (col(pal().card), col(pal().control), 1.0)
            };
            paints.push(KeyPaint {
                outline,
                ring: None,
                dot: None,
                fill,
                border,
                border_width: width,
                dashed: false,
            });
            if labels {
                let center = to_px([
                    corners.iter().map(|p| p[0]).sum::<f32>() / 4.0,
                    corners.iter().map(|p| p[1]).sum::<f32>() / 4.0,
                ]);
                let text = snapshot
                    .assignment(0, i)
                    .map(|a| truncate_chars(&a.cap(&layer_list).main, 4))
                    .unwrap_or_default();
                let (text, px_size) = fit_caption(
                    &text,
                    unit * 0.8,
                    (unit * 0.3).max(8.0),
                    (unit * 0.25).max(7.0),
                );
                caps.push(
                    div()
                        .absolute()
                        .left(px(center.0 - unit * 0.5))
                        .top(px(center.1 - unit * 0.5))
                        .w(px(unit))
                        .h(px(unit))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .text_size(px(px_size))
                        .whitespace_nowrap()
                        .text_color(col(if marked { pal().accent_text } else { pal().dim }))
                        .font_weight(if marked {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(text),
                );
            }
        }
        let cell = if clickable {
            self.combo_board.clone()
        } else {
            Rc::new(Cell::new(Bounds::default()))
        };
        let cell_for_canvas = cell.clone();
        if clickable {
            self.combo_unit.set(unit);
        }
        let layout_keys = keys.clone();
        div()
            .relative()
            .flex_shrink_0()
            .w(px(bw))
            .h(px(bh))
            .child(
                canvas(
                    move |bounds, _, _| {
                        cell_for_canvas.set(bounds);
                        bounds
                    },
                    move |bounds, _, window, _| {
                        for key in &paints {
                            key.paint(bounds.origin, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(caps)
            .when(clickable, |d| {
                d.child(
                    div()
                        .id("combo-board-hit")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                let origin = cell.get().origin;
                                let (x, y) = (
                                    f32::from(event.position.x - origin.x),
                                    f32::from(event.position.y - origin.y),
                                );
                                let point = [(x - pad) / unit + ext[0], (y - pad) / unit + ext[1]];
                                if let Some(hit) = hit_test(&layout_keys, point) {
                                    this.combo_toggle_position(hit as u32, cx);
                                }
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    // ------------------------------------------------------------ combos

    fn combo_assignment(&self, binding: Option<&pb::Binding>) -> Option<crate::model::Assignment> {
        let snapshot = self.snapshot.as_ref()?;
        binding.map(|b| decode(&snapshot.catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 }))
    }

    /// The keyboard figure on top (it lights the selected combo's keys) and the list below.
    pub(super) fn combos_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_COMBO, "同時押し", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else { return div().into_any_element() };
        let Some(info) = data.combo_info() else { return div().into_any_element() };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let free = data.combos.len() < info.slots as usize;
        let vp = window.viewport_size();
        let avail = f32::from(vp.width) - chrome::NAV_WIDTH - inspector_width(f32::from(vp.width)) - 72.0;
        let span = self.snapshot.as_ref().map(|s| layout_extent(&s.layout().keys)).map_or(14.0, |e| e[2] - e[0]);
        let unit = (avail / span).min((f32::from(vp.height) - 420.0) / 4.5).clamp(26.0, 52.0);
        let edit = self.combo_edit.as_ref();
        let marks = edit.map(|e| e.positions.clone()).unwrap_or_default();
        let rows = data.combos.iter().map(|combo| {
            let slot = combo.slot;
            let protected = ext_model::has_flag(combo, pb::ComboFlag::Protected);
            let deleted = ext_model::has_flag(combo, pb::ComboFlag::Deleted);
            let selected = edit.is_some_and(|e| e.slot == slot);
            let assignment = self.combo_assignment(combo.binding.as_ref());
            let cap = assignment.as_ref().map(|a| a.cap(&layers)).unwrap_or_default();
            let summary = assignment.as_ref().map(|a| a.summary(&layers)).unwrap_or_else(|| "（割り当てなし）".into());
            let keys = combo.positions.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(" + ");
            div()
                .id(("combo-row", slot as usize))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(col(if selected { pal().accent } else { pal().border }))
                .bg(col(if selected { pal().accent_soft } else { pal().card }))
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_color(col(pal().accent)))
                .when(deleted, |d| d.opacity(0.6))
                .child(swatch(&cap, 36.0, false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(summary))
                        .child(note(format!("キー {keys} ・ {}", ext_model::layer_mask_text(combo.layer_mask, &layers)))),
                )
                .children(state_mark(selected && self.combo_draft(), false))
                .when(protected, |d| d.child(note("Studio ロック解除用のため変更できません")))
                .when(deleted, |d| {
                    d.child(Button::new(("combo-undelete", slot as usize)).small().label("復元").disabled(!self.writable()).on_click(cx.listener(move |this, _, _, cx| this.ext_run(ExtOp::RestoreCombo(slot), cx))))
                })
                .when(!deleted && !protected, |d| d.on_click(cx.listener(move |this, _, window, cx| this.combo_open(slot, window, cx))))
        });
        let editing = edit.is_some();
        let rows: Vec<_> = rows.collect();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex_shrink_0().flex().justify_center().child(self.mini_board(&marks, unit, true, editing, cx)))
            .children(self.ext_message())
            .child(div().flex_shrink_0().flex().child(Button::new("combo-new").small().label("＋ 同時押しを追加").disabled(!free).on_click(cx.listener(|this, _, window, cx| this.combo_new(window, cx)))))
            .child(div().id("combo-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.)).children(rows))
            .into_any_element()
    }

    /// The right pane of the selected combo.
    fn combo_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(edit), Some(data)) = (self.combo_edit.as_ref(), self.ext.data()) else {
            return div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().font_weight(FontWeight::BOLD).text_size(px(14.)).child("同時押しを選んでください"))
                .child(note("一覧で選ぶと、図でそのキーが光ります。"))
                .into_any_element();
        };
        let Some(info) = data.combo_info() else { return div().into_any_element() };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let listed = data.combos.iter().find(|c| c.slot == edit.slot);
        let from_dt = listed.is_some_and(|c| ext_model::has_flag(c, pb::ComboFlag::FromDt) && ext_model::has_flag(c, pb::ComboFlag::Modified));
        let problems = self.combo_problems();
        let assignment = self.combo_assignment(edit.binding.as_ref());
        let cap = assignment.as_ref().map(|a| a.cap(&layers)).unwrap_or_default();
        let summary = assignment.as_ref().map(|a| a.summary(&layers)).unwrap_or_else(|| "（まだ選んでいません）".into());
        let (slot, mask, is_new, writable) = (edit.slot, edit.layer_mask, edit.is_new, self.writable());
        let idle_on = edit.prior_idle_ms >= 0;
        let field = |input, unit: &'static str| div().flex().items_center().gap(px(6.)).child(div().w(px(90.)).child(Input::new(input))).child(note(unit));
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).child(if is_new { "新しい同時押し".to_string() } else { format!("同時押し {}", slot + 1) }))
            .child(note(format!("図のキーを 2〜{} 個クリックして選びます。", info.max_keys)))
            .child(section("割り当て"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(swatch(&cap, 36.0, false))
                    .child(div().flex_1().min_w_0().child(summary))
                    .child(Button::new("combo-pick").small().label("選ぶ").on_click(cx.listener(|this, _, window, cx| {
                        let binding = this.combo_edit.as_ref().and_then(|e| e.binding.clone());
                        this.open_picker(PickerTarget::ComboBinding, binding.as_ref(), window, cx);
                    }))),
            )
            .child(section("レイヤー"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .child(pill("combo-all-layers", "全レイヤー", mask == 0, true).on_click(cx.listener(|this, _, _, cx| this.combo_edit_with(cx, |e| e.layer_mask = 0))))
                    .children(layers.iter().map(|(id, name)| {
                        let id = *id;
                        pill(("combo-layer", id as usize), format!("{id} {name}"), mask & (1 << id) != 0, true)
                            .on_click(cx.listener(move |this, _, _, cx| this.combo_edit_with(cx, |e| e.layer_mask = ext_model::layer_mask_with(e.layer_mask, id, e.layer_mask & (1 << id) == 0))))
                    })),
            )
            .child(section("同時と見なす時間"))
            .child(field(&self.combo_timeout, "ms"))
            .child(gesture::switch_row("combo-idle", "直前の入力から空ける", idle_on, cx.listener(|this, &on, window, cx| {
                let value = if on { 150 } else { -1 };
                this.combo_edit_with(cx, |e| e.prior_idle_ms = value);
                this.combo_idle.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            })))
            .when(idle_on, |d| d.child(field(&self.combo_idle, "ms")))
            .child(gesture::switch_row("combo-slow", "全部のキーを離すまで続ける", edit.slow_release, cx.listener(|this, &on, _, cx| this.combo_edit_with(cx, |e| e.slow_release = on))))
            .when(!problems.is_empty(), |d| d.child(problem_list(&problems)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(Button::new("combo-cancel").small().label("やめる").on_click(cx.listener(|this, _, _, cx| this.combo_close(cx))))
                    .when(!is_new, |d| d.child(Button::new("combo-delete").small().label("削除").disabled(!writable).on_click(cx.listener(move |this, _, _, cx| {
                        this.combo_close(cx);
                        this.ext_run(ExtOp::DeleteCombo(slot), cx)
                    }))))
                    .when(from_dt, |d| d.child(Button::new("combo-restore").small().label("初期設定に戻す").disabled(!writable).on_click(cx.listener(move |this, _, _, cx| {
                        this.combo_close(cx);
                        this.ext_run(ExtOp::RestoreCombo(slot), cx)
                    })))),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ macros

    pub(super) fn macros_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_MACRO, "マクロ", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else {
            return div().into_any_element();
        };
        let Some(info) = data.macro_info().cloned() else {
            return div().into_any_element();
        };
        let layers = self
            .snapshot
            .as_ref()
            .map(|s| s.layer_list())
            .unwrap_or_default();
        let open_slot = self.macro_edit.as_ref().map(|m| m.slot);
        let cards = (0..info.slots)
            .map(|slot| {
                let summary = data.macros.iter().find(|m| m.slot == slot);
                let steps = summary.map_or(0, |m| m.steps);
                let queue = summary.map_or(0, |m| m.queue_items);
                let unsaved = summary.is_some_and(|m| m.unsaved);
                let on = open_slot == Some(slot);
                div()
                    .id(("macro-slot", slot as usize))
                    .w(px(150.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .cursor_pointer()
                    .map(|d| {
                        if on {
                            d.border_color(col(pal().accent)).bg(col(pal().accent_soft))
                        } else {
                            d.border_color(col(pal().border)).bg(col(pal().window))
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("マクロ {}", slot + 1)),
                            )
                            .when(unsaved, |d| {
                                d.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(col(pal().trial)))
                            }),
                    )
                    .child(note(if steps == 0 {
                        "空".to_string()
                    } else {
                        format!("{steps} 手順 ・ 動作 {queue}/{}", info.max_queue_items)
                    }))
                    .tooltip(move |window, cx| Tooltip::new(format!("&rtm {slot}")).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.macro_open(slot, cx)))
            })
            .collect::<Vec<_>>();
        let editor = self
            .macro_edit
            .as_ref()
            .map(|m| self.macro_editor(m, &info, &layers, cx));
        Self::ext_pane_shell()
            .children(self.ext_message())
            .child(note("マクロは、キー1つで決めた順にキー入力を送ります。キーに割り当てるには、キー割り当ての種別「マクロ」で選びます。"))
            .child(div().flex().flex_wrap().gap(px(10.)).children(cards))
            .children(editor)
            .into_any_element()
    }

    fn macro_editor(
        &self,
        m: &MacroEdit,
        info: &pb::MacroInfo,
        layers: &[(u32, String)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snapshot = self.snapshot.as_ref();
        let problems = self.macro_problems();
        let changed = m.steps != m.original;
        let queue = ext_model::queue_items(&m.steps);
        let selected = m.selected;
        let rows = m.steps.iter().enumerate().map(|(i, step)| {
            let on = selected == Some(i);
            let assignment = step.binding.as_ref().and_then(|b| {
                snapshot.map(|s| {
                    decode(
                        &s.catalog,
                        &BehaviorBinding {
                            behavior_id: b.behavior_id as i32,
                            param1: b.param1,
                            param2: b.param2,
                        },
                    )
                })
            });
            let cap = assignment
                .as_ref()
                .map(|a| a.cap(layers))
                .unwrap_or_default();
            let summary = if step.action == pb::MacroAction::PauseForRelease as i32 {
                "キーを離すまで待つ".to_string()
            } else {
                assignment
                    .as_ref()
                    .map(|a| a.summary(layers))
                    .unwrap_or_else(|| "（割り当てなし）".into())
            };
            let is_tap = step.action == pb::MacroAction::Tap as i32;
            let is_pause = step.action == pb::MacroAction::PauseForRelease as i32;
            div()
                .id(("macro-step", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .border_1()
                .cursor_pointer()
                .map(|d| {
                    if on {
                        d.border_color(col(pal().accent)).bg(col(pal().accent_soft))
                    } else {
                        d.border_color(col(pal().border)).bg(col(pal().window))
                    }
                })
                .child(
                    div()
                        .w(px(24.))
                        .text_color(col(pal().dim))
                        .child((i + 1).to_string()),
                )
                .child(
                    div()
                        .w(px(84.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(ext_model::action_label(step.action)),
                )
                .child(
                    div()
                        .w(px(36.))
                        .flex_shrink_0()
                        .when(!is_pause, |d| d.child(swatch(&cap, 30.0, false))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(summary),
                )
                .child(note(format!(
                    "{}{}待ち {}ms",
                    if is_tap {
                        format!("保持 {}ms ・ ", step.tap_ms)
                    } else {
                        String::new()
                    },
                    "",
                    step.wait_ms
                )))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.macro_select(Some(i), window, cx)),
                )
        });
        card()
            .border_color(col(pal().accent))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(div().font_weight(FontWeight::BOLD).child(format!("マクロ {}", m.slot + 1)))
                    .child(note(format!("手順 {}/{} ・ 動作 {queue}/{}（タップ=2、押す・離す=1）", m.steps.len(), info.max_steps, info.max_queue_items))),
            )
            .when(m.loading, |d| d.child(note("キーボードから手順を読み込み中…")))
            .when(!m.loading && m.steps.is_empty(), |d| d.child(note("手順がありません。「＋ 手順を追加」で作り始めます。")))
            .child(div().flex().flex_col().gap(px(4.)).children(rows))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(Button::new("step-add").small().label("＋ 手順を追加").disabled(m.loading).on_click(cx.listener(|this, _, window, cx| this.macro_add_step(window, cx))))
                    .child(Button::new("step-up").small().label("↑").disabled(selected.is_none_or(|i| i == 0)).on_click(cx.listener(|this, _, _, cx| this.macro_move_step(-1, cx))))
                    .child(Button::new("step-down").small().label("↓").disabled(selected.is_none_or(|i| i + 1 >= m.steps.len())).on_click(cx.listener(|this, _, _, cx| this.macro_move_step(1, cx))))
                    .child(Button::new("step-del").small().label("手順を削除").disabled(selected.is_none()).on_click(cx.listener(|this, _, window, cx| this.macro_remove_step(window, cx)))),
            )
            .when(!problems.is_empty(), |d| d.child(problem_list(&problems)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("macro-clear").label("空にする").disabled(!self.writable()).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(slot) = this.macro_edit.as_ref().map(|m| m.slot) {
                            this.ext_run(ExtOp::ClearMacro(slot), cx);
                        }
                    })))
                    .child(Button::new("macro-revert").label("元に戻す").disabled(!changed).on_click(cx.listener(|this, _, window, cx| {
                        if let Some(m) = this.macro_edit.as_mut() {
                            m.steps = m.original.clone();
                            m.selected = None;
                        }
                        this.sync_step_inputs(window, cx);
                        cx.notify();
                    })))
                    .child(Button::new("macro-close").label("閉じる").on_click(cx.listener(|this, _, _, cx| this.macro_close(cx))))
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ right pane

    pub(super) fn ext_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.ext.data().is_none() {
            return div().into_any_element();
        }
        if self.picker_target != PickerTarget::Key {
            return self.ext_picker_panel(cx);
        }
        let body = match self.nav {
            Nav::Combo => self.combo_detail(cx),
            _ => self.macro_step_panel(cx),
        };
        div().id("ext-inspector").size_full().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(9.)).text_size(px(12.)).child(body).into_any_element()
    }

    /// The selected macro step's details; "割り当てを選ぶ" opens the picker in this pane.
    fn macro_step_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let help = div().flex().flex_col().gap(px(8.)).child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("マクロ")).child(note("マクロを選んで手順を作ります。手順を選ぶと、ここで動作・割り当て・待ち時間を編集できます。"));
        let Some(m) = self.macro_edit.as_ref() else {
            return help.into_any_element();
        };
        let Some((i, step)) = m.selected.and_then(|i| m.steps.get(i).map(|s| (i, s))) else {
            return help.child(note("手順を選んでください")).into_any_element();
        };
        let layers = self
            .snapshot
            .as_ref()
            .map(|s| s.layer_list())
            .unwrap_or_default();
        let is_pause = step.action == pb::MacroAction::PauseForRelease as i32;
        let is_tap = step.action == pb::MacroAction::Tap as i32;
        let assignment = step.binding.as_ref().and_then(|b| {
            self.snapshot.as_ref().map(|s| {
                decode(
                    &s.catalog,
                    &BehaviorBinding {
                        behavior_id: b.behavior_id as i32,
                        param1: b.param1,
                        param2: b.param2,
                    },
                )
            })
        });
        let cap = assignment
            .as_ref()
            .map(|a| a.cap(&layers))
            .unwrap_or_default();
        let summary = assignment
            .as_ref()
            .map(|a| a.summary(&layers))
            .unwrap_or_else(|| "（まだ選んでいません）".into());
        let action = step.action;
        let binding = step.binding.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!("手順 {}", i + 1)),
            )
            .child(section("動作"))
            .child(div().flex().flex_wrap().gap(px(5.)).children(
                ext_model::MACRO_ACTIONS.iter().map(|a| {
                    let a = *a as i32;
                    pill(
                        ("step-action", a as usize),
                        ext_model::action_label(a),
                        action == a,
                        true,
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.macro_edit_step(cx, |s| s.action = a)
                        }),
                    )
                }),
            ))
            .child(note(ext_model::action_help(action)))
            .when(!is_pause, |d| {
                d.child(section("割り当て")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(swatch(&cap, 34.0, false))
                        .child(div().flex_1().min_w_0().child(summary))
                        .child(Button::new("step-pick").small().label("選ぶ").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.open_picker(
                                    PickerTarget::MacroStep(i),
                                    binding.as_ref(),
                                    window,
                                    cx,
                                )
                            }),
                        )),
                )
            })
            .child(section("待ち時間（この手順のあと）"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(100.)).child(Input::new(&self.step_wait)))
                    .child(note("ms")),
            )
            .when(is_tap, |d| {
                d.child(section("タップ時間（押している時間）")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(100.)).child(Input::new(&self.step_tap)))
                        .child(note("ms")),
                )
            })
            .into_any_element()
    }

    /// The assignment picker for a combo or a macro step, with its own footer.
    pub(super) fn ext_picker_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = match self.picker_target {
            PickerTarget::ComboBinding => "同時押しの割り当て".to_string(),
            PickerTarget::MacroStep(i) => format!("手順 {} の割り当て", i + 1),
            PickerTarget::Gesture(slot) => format!("{}の動作", ext_model::gslot_label(slot).unwrap_or_default()),
            PickerTarget::Key => String::new(),
        };
        let layers = self
            .snapshot
            .as_ref()
            .map(|s| s.layer_list())
            .unwrap_or_default();
        let chosen = self
            .draft
            .as_ref()
            .zip(self.catalog())
            .and_then(|(d, c)| d.assignment(c));
        let (cap, summary) = chosen
            .as_ref()
            .map(|a| (a.cap(&layers), a.summary(&layers)))
            .unwrap_or_else(|| (Cap::default(), "（まだ選んでいません）".into()));
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .m(px(12.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(col(pal().border))
            .bg(col(pal().window))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(col(pal().border))
                    .bg(col(pal().sunken))
                    .child(swatch(&cap, 34.0, chosen.is_some()))
                    .child(div().flex_1().min_w_0().text_size(px(11.5)).child(summary)),
            )
            .when_some(self.ext_msg.clone().filter(|(_, err)| *err), |d, (m, _)| {
                d.child(div().text_size(px(11.)).text_color(col(pal().danger)).child(m))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("ext-pick-cancel")
                            .label("やめる（esc）")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_draft(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("ext-pick-ok")
                            .primary()
                            .label("決定（⏎）")
                            .disabled(chosen.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.commit_picker(cx))),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .size_full()
            .text_size(px(12.))
            .child(
                div()
                    .id("ext-picker-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(self.picker(cx)),
            )
            .child(footer)
            .into_any_element()
    }

    /// The "タッチ" kind: the touch gesture on/off key (`&tgs`).
    pub(super) fn gesture_kind_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.draft.as_ref().and_then(|d| d.gesture_mode);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(section("タッチジェスチャーのオン・オフ"))
            .child(div().flex().flex_wrap().gap(px(5.)).children([0u32, 1, 2].map(|mode| {
                pill(("gesture-kind-mode", mode as usize), crate::model::gesture_mode_name(mode), chosen == Some(mode), true)
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.gesture_mode = Some(mode))))
            })))
            .child(note("キーを押すと、タップ（1本指・2本指。初代 Toucan では1本指と外周スクロール）をまとめてオン・オフします（&tgs）。切り替えは、どれかがオンなら全部オフ、すべてオフなら全部オンです。設定値はジェスチャー画面で変えます。"))
            .into_any_element()
    }

    /// Slots to choose from for the "マクロ" kind of the assignment picker.
    pub(super) fn macro_kind_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.draft.as_ref().and_then(|d| d.macro_slot);
        let slots: Vec<(u32, u32)> = match self.ext.data() {
            Some(d) => d.macros.iter().map(|m| (m.slot, m.steps)).collect(),
            None => Vec::new(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(section("マクロ"))
            .child(div().flex().flex_wrap().gap(px(5.)).children(slots.into_iter().map(|(slot, steps)| {
                pill(("macro-kind-slot", slot as usize), format!("マクロ {}（{}）", slot + 1, if steps == 0 { "空".to_string() } else { format!("{steps}手順") }), chosen == Some(slot), true)
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.macro_slot = Some(slot))))
            })))
            .child(note("キーを押すと、選んだマクロが実行されます（&rtm）。マクロの中身は左ナビの「マクロ」で作ります。"))
            .into_any_element()
    }
}
