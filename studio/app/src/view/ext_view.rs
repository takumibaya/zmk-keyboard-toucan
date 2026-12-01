//! Screens for the firmware extension: combos, macros, touchpad, and their right-pane inspector.

use super::*;
use std::cell::Cell;
use crate::ext_model::{self, ComboEdit, Ext, ExtOp, PField, PGroup, TagTone};
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;
use crate::rpc::{FEATURE_COMBO, FEATURE_GESTURE, FEATURE_MACRO, FEATURE_POINTER, pb};
use crate::{MacroEdit, PickerTarget};

fn tone_tag(tone: TagTone) -> Tag {
    match tone {
        TagTone::Warn => Tag::warning(),
        TagTone::Info => Tag::info(),
        TagTone::Muted => Tag::secondary(),
        TagTone::Danger => Tag::danger(),
    }
}

/// Curve graph: x = finger speed, y = gain. The keyboard's current curve is grey, the edited one blue.
fn curve_graph(edit: &pb::PointerParams, current: &pb::PointerParams) -> Div {
    const W: f32 = 420.0;
    const H: f32 = 150.0;
    let (xmax, ymax) = ext_model::curve_extent(&[edit, current]);
    let edit = edit.clone();
    let current = current.clone();
    let map = move |(x, y): (f32, f32)| (x / xmax * W, H - y / ymax * H);
    let tick = format!("{:.1}倍", ymax);
    card()
        .child(div().font_weight(FontWeight::BOLD).child("カーブの形"))
        .child(note("横軸: 指の速さ（1報告あたりの移動量）／縦軸: 倍率。灰色が現在キーボードにある値、青が編集中の値です。"))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(div().w(px(34.)).h(px(H)).flex().flex_col().justify_between().text_size(px(10.)).text_color(col(DIM)).child(tick).child("0"))
                .child(
                    div().flex().flex_col().gap(px(2.)).child(
                        div().w(px(W)).h(px(H)).bg(col(0xffffff)).border_1().border_color(col(0xd6d6db)).rounded(px(4.)).child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |bounds, _, window, _| {
                                    let line = |window: &mut Window, pts: Vec<(f32, f32)>, color: Hsla, width: f32, dashed: bool| {
                                        let pts = points(bounds.origin, &pts);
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
                                    };
                                    // 1.0 倍の基準線
                                    line(window, vec![map((0.0, 1.0)), map((xmax, 1.0))], col(0xc8c8d0), 1.0, true);
                                    for (p, color, width) in [(&current, col(0x9a9aa6), 2.0), (&edit, col(ACCENT), 2.5)] {
                                        let pts = ext_model::curve_points(p, xmax, 60).into_iter().map(map).collect();
                                        line(window, pts, color, width, false);
                                    }
                                },
                            )
                            .size_full(),
                        ),
                    ).child(div().flex().justify_between().text_size(px(10.)).text_color(col(DIM)).child("0").child("指の速さ →").child(format!("{:.0}", xmax))),
                ),
        )
}

fn card() -> Div {
    div().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(10.)).border_1().border_color(col(0xe4e4e8)).bg(white())
}

fn problem_list(problems: &[String]) -> Div {
    div().flex().flex_col().gap(px(2.)).children(problems.iter().map(|p| div().text_size(px(11.5)).text_color(col(RED)).child(format!("• {p}"))))
}

impl Editor {
    // ------------------------------------------------------------ shared

    /// A screen-wide notice instead of the screen when the extension (or the feature) is not there.
    fn ext_unavailable(&self, feature: u32, name: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let message = |title: String, body: String, detail: Option<String>, retry: bool, cx: &mut Context<Self>| {
            div()
                .mx_auto()
                .mt(px(60.))
                .max_w(px(480.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .text_center()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child(title))
                .child(note(body).text_size(px(12.)))
                .when_some(detail, |d, t| d.child(note(t)))
                .when(retry, |d| d.child(Button::new("ext-retry").label("再読み込み").disabled(self.busy.is_some() || self.demo).on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx)))))
                .into_any_element()
        };
        match &self.ext {
            Ext::Unknown => Some(message(
                format!("{name}を読み込めていません"),
                "キーボードに接続して読み込むと表示されます。左ナビの「キー割り当て」で接続状態を確認してください。".into(),
                None,
                true,
                cx,
            )),
            Ext::Unsupported(reason) => Some(message(
                format!("このファームは{name}に対応していません"),
                "独自RPC（toucan__studio）に対応したファームウェアを書き込むと、同時押し・マクロ・タッチパッドを編集できます。キー割り当ては従来どおり使えます。".into(),
                Some(reason.clone()),
                false,
                cx,
            )),
            Ext::Failed(reason) => Some(message(format!("{name}の情報を読み込めませんでした"), reason.clone(), None, true, cx)),
            Ext::Ready(data) if !data.has(feature) => Some(message(
                format!("このファームには{name}の機能が含まれていません"),
                "ファームウェアのビルド設定でこの機能が無効になっています。".into(),
                Some(format!("機能ビット: {}", data.info.features)),
                false,
                cx,
            )),
            Ext::Ready(_) => None,
        }
    }

    /// Title row of an extension screen: name, unsaved tag, per-screen save / discard, then the last message.
    fn ext_header(&self, title: &'static str, subtitle: String, feature: u32, extra: Option<AnyElement>, cx: &mut Context<Self>) -> Div {
        let unsaved = self.ext_unsaved() & feature != 0;
        let can = self.writable();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(title))
                    .child(note(subtitle))
                    .when(unsaved, |d| d.child(Tag::warning().child("● 未保存")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .ml_auto()
                            .children(extra)
                            .child(
                                Button::new(("ext-discard", feature as usize))
                                    .small()
                                    .label("この画面の未保存を破棄")
                                    .disabled(!(unsaved && can))
                                    .on_click(cx.listener(move |this, _, window, cx| this.ext_confirm_feature(feature, false, window, cx))),
                            )
                            .child(
                                Button::new(("ext-save", feature as usize))
                                    .small()
                                    .primary()
                                    .label("この画面を保存")
                                    .disabled(!(unsaved && can))
                                    .on_click(cx.listener(move |this, _, window, cx| this.ext_confirm_feature(feature, true, window, cx))),
                            ),
                    ),
            )
            .when_some(self.ext_msg.clone(), |d, (m, err)| d.child(div().text_size(px(12.)).text_color(col(if err { RED } else { GREEN_TEXT })).child(m)))
    }

    fn ext_pane_shell() -> Stateful<Div> {
        div().id("ext-scroll").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(14.))
    }

    // ------------------------------------------------------------ the keyboard figure (mini)

    /// The physical layout drawn small. `marks` are highlighted; `labels` shows the BASE layer's keycap text.
    /// A clickable board toggles combo key positions.
    fn mini_board(&self, marks: &[u32], unit: f32, labels: bool, clickable: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else { return div().into_any_element() };
        let keys = &snapshot.layout().keys;
        let ext = layout_extent(keys);
        let pad = if clickable { 10.0 } else { 5.0 };
        let (bw, bh) = ((ext[2] - ext[0]) * unit + 2.0 * pad, (ext[3] - ext[1]) * unit + 2.0 * pad);
        let to_px = |p: [f32; 2]| ((p[0] - ext[0]) * unit + pad, (p[1] - ext[1]) * unit + pad);
        let shrink = if unit >= 28.0 { -3.0 } else { -1.2 };
        let layer_list = snapshot.layer_list();
        let mut paints = Vec::new();
        let mut caps = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let corners = key_corners(key);
            let marked = marks.contains(&(i as u32));
            let inset = scale_about(&corners, shrink, unit);
            let outline: Vec<(f32, f32)> = rounded_polygon(&inset, (if unit >= 28.0 { 6.0 } else { 2.0 }) / unit, 3).into_iter().map(to_px).collect();
            let (fill, border, width) = if marked { (col(ACCENT_BG), col(ACCENT), if unit >= 28.0 { 2.0 } else { 1.5 }) } else { (white(), col(KEY_BORDER), 1.0) };
            paints.push(KeyPaint { outline, ring: None, dot: None, fill, border, border_width: width, dashed: false });
            if labels {
                let center = to_px([corners.iter().map(|p| p[0]).sum::<f32>() / 4.0, corners.iter().map(|p| p[1]).sum::<f32>() / 4.0]);
                let text = snapshot.assignment(0, i).map(|a| truncate_chars(&a.cap(&layer_list).main, 4)).unwrap_or_default();
                let (text, px_size) = fit_caption(&text, unit * 0.8, (unit * 0.3).max(8.0), (unit * 0.25).max(7.0));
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
                        .text_color(col(if marked { ACCENT } else { DIM }))
                        .font_weight(if marked { FontWeight::BOLD } else { FontWeight::NORMAL })
                        .child(text),
                );
            }
        }
        let cell = if clickable { self.combo_board.clone() } else { Rc::new(Cell::new(Bounds::default())) };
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
                                let (x, y) = (f32::from(event.position.x - origin.x), f32::from(event.position.y - origin.y));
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

    pub(super) fn combos_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_COMBO, "同時押し", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else { return div().into_any_element() };
        let Some(info) = data.combo_info().cloned() else { return div().into_any_element() };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let used = data.combos.iter().filter(|c| !ext_model::has_flag(c, pb::ComboFlag::Deleted)).count();
        let free = info.slots as usize - data.combos.len();
        let header = self.ext_header(
            "同時押し",
            format!("{used} 件 ・ スロット {}（空き {free}）", info.slots),
            FEATURE_COMBO,
            Some(Button::new("combo-new").small().label("＋ 新規追加").disabled(self.combo_edit.is_some() || free == 0).on_click(cx.listener(|this, _, window, cx| this.combo_new(window, cx))).into_any_element()),
            cx,
        );
        let editor = self.combo_edit.as_ref().map(|edit| self.combo_editor(edit, &info, &layers, window, cx));
        let writable = self.writable();
        let rows = data.combos.iter().map(|combo| {
            let slot = combo.slot;
            let protected = ext_model::has_flag(combo, pb::ComboFlag::Protected);
            let deleted = ext_model::has_flag(combo, pb::ComboFlag::Deleted);
            let from_dt = ext_model::has_flag(combo, pb::ComboFlag::FromDt);
            let modified = ext_model::has_flag(combo, pb::ComboFlag::Modified);
            let assignment = combo.binding.as_ref().and_then(|b| self.snapshot.as_ref().map(|s| decode(&s.catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 })));
            let cap = assignment.as_ref().map(|a| a.cap(&layers)).unwrap_or_default();
            let summary = assignment.as_ref().map(|a| a.summary(&layers)).unwrap_or_else(|| "（割り当てなし）".into());
            let timing = format!(
                "タイムアウト {}ms ・ 前の入力から {} ・ {}{}",
                combo.timeout_ms,
                if combo.require_prior_idle_ms < 0 { "無効".to_string() } else { format!("{}ms", combo.require_prior_idle_ms) },
                ext_model::layer_mask_text(combo.layer_mask, &layers),
                if combo.slow_release { " ・ スロー解除" } else { "" }
            );
            card()
                .id(("combo-row", slot as usize))
                .flex_row()
                .items_center()
                .gap(px(14.))
                .when(deleted, |d| d.opacity(0.7))
                .child(self.mini_board(&combo.positions, 11.0, false, false, cx))
                .child(div().flex_shrink_0().child(swatch(&cap, 40.0, false)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(summary))
                        .child(note(timing))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(5.))
                                .child(div().text_size(px(10.5)).text_color(col(DIM)).child(format!("スロット {slot}")))
                                .children(ext_model::combo_tags(combo).into_iter().map(|(label, tone, tip)| div().id(("tag", slot as usize * 10 + label.len())).child(tone_tag(tone).small().child(label)).tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .when(protected, |d| d.child(note("変更できません")))
                        .when(!protected && !deleted, |d| d.child(Button::new(("combo-edit", slot as usize)).small().label("編集").on_click(cx.listener(move |this, _, window, cx| this.combo_open(slot, window, cx)))))
                        .when(!protected && !deleted && from_dt && modified, |d| {
                            d.child(Button::new(("combo-restore", slot as usize)).small().label("既定に戻す").disabled(!writable).on_click(cx.listener(move |this, _, _, cx| this.ext_run(ExtOp::RestoreCombo(slot), cx))))
                        })
                        .when(!protected && !deleted, |d| d.child(Button::new(("combo-delete", slot as usize)).small().label("削除").disabled(!writable).on_click(cx.listener(move |this, _, _, cx| this.ext_run(ExtOp::DeleteCombo(slot), cx)))))
                        .when(deleted, |d| d.child(Button::new(("combo-undelete", slot as usize)).small().label("復元").disabled(!writable).on_click(cx.listener(move |this, _, _, cx| this.ext_run(ExtOp::RestoreCombo(slot), cx))))),
                )
        });
        Self::ext_pane_shell()
            .child(header)
            .children(editor)
            .child(note("同時押しは、決めたキーを同時に押したときに別の割り当てを実行します。変更はまず RAM に反映され（すぐ使える）、保存するまでは再起動で元に戻ります。").text_size(px(11.)))
            .children(rows)
            .into_any_element()
    }

    fn combo_editor(&self, edit: &ComboEdit, info: &pb::ComboInfo, layers: &[(u32, String)], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let vp = window.viewport_size();
        let avail = f32::from(vp.width) - NAV_WIDTH - INSPECTOR_WIDTH - 48.0 - 48.0;
        let snapshot = self.snapshot.as_ref();
        let ext_w = snapshot.map(|s| layout_extent(&s.layout().keys)).map(|e| e[2] - e[0]).unwrap_or(14.0);
        let unit = (avail / ext_w).clamp(24.0, 40.0);
        let problems = self.combo_problems();
        let changed = ext_model::combo_changed(edit, self.combo_original.as_ref());
        let assignment = edit.binding.as_ref().and_then(|b| snapshot.map(|s| decode(&s.catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 })));
        let cap = assignment.as_ref().map(|a| a.cap(layers)).unwrap_or_default();
        let summary = assignment.as_ref().map(|a| a.summary(layers)).unwrap_or_else(|| "（まだ選んでいません）".into());
        let picking = self.picker_target == PickerTarget::ComboBinding;
        let can_send = self.writable() && problems.is_empty() && changed;
        let mask = edit.layer_mask;
        let positions_text = if edit.positions.is_empty() { "なし".to_string() } else { edit.positions.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ") };
        card()
            .border_color(col(ACCENT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().font_weight(FontWeight::BOLD).child(if edit.is_new { format!("新しい同時押し（スロット {}）", edit.slot) } else { format!("スロット {} を編集", edit.slot) }))
                    .child(note(format!("キーをクリックして {}〜{} 個選びます。選択中のキー: {positions_text}", 2, info.max_keys))),
            )
            .child(div().flex().justify_center().child(self.mini_board(&edit.positions, unit, true, true, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(70.)).text_color(col(DIM)).child("割り当て"))
                    .child(swatch(&cap, 36.0, false))
                    .child(div().flex_1().min_w_0().child(summary))
                    .child(
                        Button::new("combo-pick")
                            .small()
                            .label(if picking { "選択中…（右のペイン）" } else { "割り当てを選ぶ" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                let binding = this.combo_edit.as_ref().and_then(|e| e.binding.clone());
                                this.open_picker(PickerTarget::ComboBinding, binding.as_ref(), window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .child(div().flex().items_center().gap(px(6.)).child(div().text_color(col(DIM)).child("タイムアウト")).child(div().w(px(90.)).child(Input::new(&self.combo_timeout))).child(note("ms")))
                    .child(div().flex().items_center().gap(px(6.)).child(div().text_color(col(DIM)).child("前の入力から")).child(div().w(px(90.)).child(Input::new(&self.combo_idle))).child(note("ms（-1 で無効）")))
                    .child(pill("combo-slow", "スロー解除", edit.slow_release, true).on_click(cx.listener(|this, _, _, cx| this.combo_edit_with(cx, |e| e.slow_release = !e.slow_release)))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.))
                    .child(div().w(px(70.)).text_color(col(DIM)).child("レイヤー"))
                    .child(pill("combo-all-layers", "全レイヤー", mask == 0, true).on_click(cx.listener(|this, _, _, cx| this.combo_edit_with(cx, |e| e.layer_mask = 0))))
                    .children(layers.iter().map(|(id, name)| {
                        let id = *id;
                        pill(("combo-layer", id as usize), format!("{id} {name}"), mask & (1 << id) != 0, true)
                            .on_click(cx.listener(move |this, _, _, cx| this.combo_edit_with(cx, |e| e.layer_mask = ext_model::layer_mask_with(e.layer_mask, id, e.layer_mask & (1 << id) == 0))))
                    })),
            )
            .when(!problems.is_empty(), |d| d.child(problem_list(&problems)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("combo-cancel").label("やめる").on_click(cx.listener(|this, _, _, cx| this.combo_close(cx))))
                    .child(
                        Button::new("combo-submit")
                            .primary()
                            .label("キーボードに反映")
                            .tooltip(if self.demo { "デモ表示のため反映できません" } else { "この同時押しをキーボードへ送ります（保存するまでは再起動で元に戻ります）" })
                            .disabled(!can_send)
                            .on_click(cx.listener(|this, _, _, cx| this.combo_submit(cx))),
                    ),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ macros

    pub(super) fn macros_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_MACRO, "マクロ", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else { return div().into_any_element() };
        let Some(info) = data.macro_info().cloned() else { return div().into_any_element() };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let header = self.ext_header("マクロ", format!("{} スロット ・ 1つにつき最大 {} 手順", info.slots, info.max_steps), FEATURE_MACRO, None, cx);
        let open_slot = self.macro_edit.as_ref().map(|m| m.slot);
        let cards = (0..info.slots).map(|slot| {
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
                .map(|d| if on { d.border_color(col(ACCENT)).bg(col(ACCENT_BG)) } else { d.border_color(col(0xe4e4e8)).bg(white()) })
                .child(div().flex().items_center().gap(px(6.)).child(div().font_weight(FontWeight::SEMIBOLD).child(format!("スロット {slot}"))).when(unsaved, |d| d.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(col(WARN)))))
                .child(note(if steps == 0 { "空".to_string() } else { format!("{steps} 手順 ・ 動作 {queue}/{}", info.max_queue_items) }))
                .child(div().text_size(px(10.5)).text_color(col(PURPLE)).child(format!("&rtm {slot}")))
                .on_click(cx.listener(move |this, _, _, cx| this.macro_open(slot, cx)))
        }).collect::<Vec<_>>();
        let editor = self.macro_edit.as_ref().map(|m| self.macro_editor(m, &info, &layers, cx));
        Self::ext_pane_shell()
            .child(header)
            .child(note("マクロは、キー1つで決めた順にキー入力を送ります。キーに割り当てるには、キー割り当ての種別「マクロ」で「スロット N」を選びます（&rtm N）。").text_size(px(11.)))
            .child(div().flex().flex_wrap().gap(px(10.)).children(cards))
            .children(editor)
            .into_any_element()
    }

    fn macro_editor(&self, m: &MacroEdit, info: &pb::MacroInfo, layers: &[(u32, String)], cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.snapshot.as_ref();
        let problems = self.macro_problems();
        let changed = m.steps != m.original;
        let queue = ext_model::queue_items(&m.steps);
        let can_send = self.writable() && problems.is_empty() && changed && !m.loading;
        let selected = m.selected;
        let rows = m.steps.iter().enumerate().map(|(i, step)| {
            let on = selected == Some(i);
            let assignment = step.binding.as_ref().and_then(|b| snapshot.map(|s| decode(&s.catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 })));
            let cap = assignment.as_ref().map(|a| a.cap(layers)).unwrap_or_default();
            let summary = if step.action == pb::MacroAction::PauseForRelease as i32 { "キーを離すまで待つ".to_string() } else { assignment.as_ref().map(|a| a.summary(layers)).unwrap_or_else(|| "（割り当てなし）".into()) };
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
                .map(|d| if on { d.border_color(col(ACCENT)).bg(col(ACCENT_BG)) } else { d.border_color(col(0xe4e4e8)).bg(white()) })
                .child(div().w(px(24.)).text_color(col(DIM)).child((i + 1).to_string()))
                .child(div().w(px(84.)).font_weight(FontWeight::SEMIBOLD).child(ext_model::action_label(step.action)))
                .child(div().w(px(36.)).flex_shrink_0().when(!is_pause, |d| d.child(swatch(&cap, 30.0, false))))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(summary))
                .child(note(format!("{}{}待ち {}ms", if is_tap { format!("保持 {}ms ・ ", step.tap_ms) } else { String::new() }, "", step.wait_ms)))
                .on_click(cx.listener(move |this, _, window, cx| this.macro_select(Some(i), window, cx)))
        });
        card()
            .border_color(col(ACCENT))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(div().font_weight(FontWeight::BOLD).child(format!("スロット {} のマクロ", m.slot)))
                    .child(note(format!("手順 {}/{} ・ 動作 {queue}/{}（タップ=2、押す・離す=1）", m.steps.len(), info.max_steps, info.max_queue_items))),
            )
            .when(m.loading, |d| d.child(note("キーボードから手順を読み込み中…")))
            .when(!m.loading && m.steps.is_empty(), |d| d.child(note("手順がありません。「手順を追加」で作り始めます。")))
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
                    .child(Button::new("macro-clear").label("スロットを空にする").disabled(!self.writable()).on_click(cx.listener(|this, _, _, cx| {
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
                    .child(
                        Button::new("macro-submit")
                            .primary()
                            .label("キーボードに反映")
                            .tooltip(if self.demo { "デモ表示のため反映できません" } else { "このマクロをキーボードへ送ります（6手順ずつ。保存するまでは再起動で元に戻ります）" })
                            .disabled(!can_send)
                            .on_click(cx.listener(|this, _, _, cx| this.macro_write(cx))),
                    ),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ touchpad

    pub(super) fn touchpad_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_POINTER, "タッチパッド", cx) {
            return pane;
        }
        let Some(data) = self.ext.data() else { return div().into_any_element() };
        let (Some(info), Some(pointer)) = (data.pointer_info().cloned(), data.pointer.clone()) else { return div().into_any_element() };
        let current = pointer.current.clone().unwrap_or_default();
        let saved = pointer.saved.clone().unwrap_or_default();
        let edit = self.pointer_edit.clone().unwrap_or_else(|| current.clone());
        let curve_info = data.curve_info().cloned();
        let specs = ext_model::active_specs(&info, curve_info.as_ref(), edit.curve);
        let problems = self.pointer_problems();
        let pending = ext_model::pointer_changed(&edit, &current, &info, curve_info.as_ref());
        let can_send = self.writable() && problems.is_empty() && pending;
        let notices = ext_model::pointer_notices(&pointer, self.pointer_rechecked);
        let header = self.ext_header("タッチパッド", "左手のトラックパッド".to_string(), FEATURE_POINTER | FEATURE_GESTURE, None, cx);

        let group = |g: PGroup, title: &'static str, intro: &'static str| {
            let items: Vec<_> = specs.iter().filter(|s| s.group == g).cloned().collect();
            if items.is_empty() {
                return None;
            }
            let rows = items.into_iter().map(|spec| {
                let control = self.pointer_controls.iter().find(|c| c.field == spec.field);
                let (cur, sav, now) = (ext_model::pget(&current, spec.field), ext_model::pget(&saved, spec.field), ext_model::pget(&edit, spec.field));
                let problem = problems.iter().find(|(f, _)| *f == spec.field).map(|(_, m)| m.clone());
                let reading = if spec.factor { format!("（{}）", ext_model::factor_text(now)) } else { String::new() };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().w(px(150.)).child(spec.label))
                            .child(div().w(px(200.)).children(control.map(|c| gpui_kit::component::slider::Slider::new(&c.slider)).map(|s| s.into_any_element())))
                            .child(div().w(px(84.)).children(control.map(|c| Input::new(&c.input))))
                            .child(div().w(px(80.)).text_size(px(11.)).text_color(col(DIM)).child(reading))
                            .child(note(format!("現在 {cur} ・ 保存 {sav}{}", if cur != sav { "  ● 未保存" } else { "" }))),
                    )
                    .when(!spec.help.is_empty(), |d| d.child(div().ml(px(162.)).child(note(spec.help))))
                    .when_some(problem, |d, p| d.child(div().ml(px(162.)).text_size(px(11.5)).text_color(col(RED)).child(p)))
            });
            let ratio = match g {
                PGroup::Cursor => Some(ext_model::ratio_text(ext_model::pget(&edit, PField::XyMul), ext_model::pget(&edit, PField::XyDiv))),
                PGroup::Scroll => Some(ext_model::ratio_text(ext_model::pget(&edit, PField::ScrollMul), ext_model::pget(&edit, PField::ScrollDiv))),
                PGroup::Accel | PGroup::Smooth => None,
            };
            Some(card().child(div().font_weight(FontWeight::BOLD).child(title)).child(note(intro)).children(rows).when_some(ratio, |d, r| d.child(div().ml(px(162.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(r))))
        };
        let unavailable = |what: &'static str| card().child(note(format!("このファームでは{what}を調整できません")));
        Self::ext_pane_shell()
            .child(header)
            .children(notices.into_iter().map(|n| {
                let (border, bg, fg) = if n.warn { (col(WARN), col(0xfff8ee), col(0x7a3c00)) } else { (col(0xd6d6db), col(0xf4f4f7), col(DIM)) };
                div().p(px(10.)).rounded(px(8.)).border_1().border_color(border).bg(bg).text_size(px(12.)).text_color(fg).child(n.text)
            }))
            .child(
                div().flex().items_center().gap(px(8.)).child(
                    Button::new("pointer-recheck")
                        .small()
                        .label("動作を再確認")
                        .tooltip("タッチパッドを動かしたあとに押すと、カーソル側・スクロール側の処理が動いたかを読み直します（書き込みはしません）")
                        .disabled(self.busy.is_some() || self.demo)
                        .on_click(cx.listener(|this, _, _, cx| this.ext_run(ExtOp::RefreshPointer, cx))),
                ).child(note(if self.pointer_rechecked { "再確認済み" } else { "未確認" })),
            )
            .children(curve_info.as_ref().filter(|_| info.accel).map(|ci| self.curve_switch(ci, &edit, cx)))
            .children((info.accel && curve_info.is_some()).then(|| curve_graph(&edit, &current)))
            .children(if !info.accel {
                Some(unavailable("加速"))
            } else if curve_info.is_some() && edit.curve == ext_model::CURVE_SMOOTH {
                group(PGroup::Smooth, "加速（滑らか）", "指の速さに合わせて、倍率がなめらかに上がります。")
            } else {
                group(PGroup::Accel, "加速", "動きの速さに応じて、カーソルを速く動かします。")
            })
            .children(if info.xy_scale { group(PGroup::Cursor, "カーソル倍率", "カーソルの動く量を、分子 ÷ 分母 倍にします。") } else { Some(unavailable("カーソル倍率")) })
            .children(if info.scroll_scale { group(PGroup::Scroll, "スクロール倍率", "スクロールの量を、分子 ÷ 分母 倍にします。") } else { Some(unavailable("スクロール倍率")) })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .when(pending, |d| d.child(div().text_size(px(12.)).text_color(col(WARN)).child("編集中の値はまだキーボードに反映されていません")))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .ml_auto()
                            .child(Button::new("pointer-to-saved").label("保存値を入力").tooltip("入力欄を保存済みの値にします（キーボードにはまだ送りません）").on_click(cx.listener(|this, _, _, cx| this.pointer_revert(true, cx))))
                            .child(Button::new("pointer-to-current").label("現在値に戻す").disabled(!pending).on_click(cx.listener(|this, _, _, cx| this.pointer_revert(false, cx))))
                            .child(
                                Button::new("pointer-apply")
                                    .primary()
                                    .label("キーボードに反映")
                                    .tooltip(if self.demo { "デモ表示のため反映できません" } else { "この値をキーボードへ送ります（保存するまでは再起動で元に戻ります）" })
                                    .disabled(!can_send)
                                    .on_click(cx.listener(|this, _, _, cx| this.pointer_apply(cx))),
                            ),
                    ),
            )
            .children(self.gesture_section(cx))
            .into_any_element()
    }

    /// 「タップとジェスチャー」: tap-to-click and rim scroll. Its own apply / revert / recheck buttons.
    fn gesture_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let data = self.ext.data()?;
        let info = data.gesture_info()?.clone();
        let g = data.gesture.clone()?;
        let current = g.current.clone().unwrap_or_default();
        let saved = g.saved.clone().unwrap_or_default();
        let edit = self.gesture_edit.clone().unwrap_or_else(|| current.clone());
        let problems = self.gesture_problems();
        let pending = ext_model::gesture_changed(&edit, &current);
        let can_send = self.writable() && problems.is_empty() && pending;
        let specs = ext_model::gesture_specs(&info);

        let number = |spec: &ext_model::GSpec, enabled: bool| {
            let control = self.gesture_controls.iter().find(|c| c.field == spec.field);
            let (cur, sav) = (ext_model::gget(&current, spec.field), ext_model::gget(&saved, spec.field));
            let problem = problems.iter().find(|(f, _)| *f == spec.field).map(|(_, m)| m.clone());
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .when(!enabled, |d| d.opacity(0.45))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().w(px(150.)).child(spec.label))
                        .child(div().w(px(200.)).children(control.filter(|_| enabled).map(|c| gpui_kit::component::slider::Slider::new(&c.slider)).map(|s| s.into_any_element())))
                        .child(div().w(px(84.)).children(control.filter(|_| enabled).map(|c| Input::new(&c.input))))
                        .child(div().w(px(70.)).text_size(px(11.)).text_color(col(DIM)).child(spec.unit))
                        .child(note(format!("現在 {cur} ・ 保存 {sav}{}", if cur != sav { "  ● 未保存" } else { "" }))),
                )
                .child(div().ml(px(162.)).child(note(if enabled { spec.help } else { "このファームには入っていないため、変更できません" })))
                .when_some(problem, |d, p| d.child(div().ml(px(162.)).text_size(px(12.)).text_color(col(RED)).child(p)))
        };
        let toggle_row = |id: &'static str, label: &'static str, on: bool, was: bool, enabled: bool, which: u8, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .when(!enabled, |d| d.opacity(0.45))
                .child(div().w(px(150.)).child(label))
                .child(
                    Button::new(id)
                        .small()
                        .label(if on { "オン" } else { "オフ" })
                        .when(on, |b| b.primary())
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| this.gesture_toggle(which, cx))),
                )
                .child(note(format!("保存 {}{}", if was { "オン" } else { "オフ" }, if on != was { "  ● 変更あり" } else { "" })))
        };
        let tap_row = toggle_row("gesture-tap", "タップでクリック", edit.tap, saved.tap, info.tap, 0, cx);
        let rim_row = toggle_row("gesture-rim", "外周スクロール", edit.rim, saved.rim, info.rim, 1, cx);
        let rev_row = toggle_row("gesture-rev", "向きを反転", edit.rim_reverse, saved.rim_reverse, info.rim, 2, cx);
        let notice = ext_model::rim_notice(&g, &info);
        Some(
            card()
                .child(div().font_weight(FontWeight::BOLD).child("タップとジェスチャー"))
                .child(note("タップでクリックと、パッドの外周をなぞるスクロールです。どちらもキーボードの初期値はオフです。キーに「タッチ」を割り当てると、押すたびにオン・オフできます。"))
                .when(!info.rim, |d| d.child(note("このファームには外周スクロールが入っていません（外周の項目は変更できません）")))
                .children(notice.map(|t| div().p(px(8.)).rounded(px(8.)).border_1().border_color(col(0xd6d6db)).bg(col(0xf4f4f7)).text_size(px(12.)).text_color(col(DIM)).child(t)))
                .child(tap_row)
                .children(specs.iter().filter(|s| !s.rim).map(|s| number(s, info.tap)))
                .child(rim_row)
                .children(specs.iter().filter(|s| s.rim).map(|s| number(s, info.rim)))
                .child(rev_row)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .when(pending, |d| d.child(div().text_size(px(12.)).text_color(col(WARN)).child("編集中の値はまだキーボードに反映されていません")))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .ml_auto()
                                .child(
                                    Button::new("gesture-recheck")
                                        .small()
                                        .label("再確認")
                                        .tooltip("外周の補助座標が届いているかなど、キーボードの現在の状態を読み直します（書き込みはしません）")
                                        .disabled(self.busy.is_some() || self.demo)
                                        .on_click(cx.listener(|this, _, _, cx| this.ext_run(ExtOp::RefreshGesture, cx))),
                                )
                                .child(Button::new("gesture-to-saved").label("保存値を入力").on_click(cx.listener(|this, _, _, cx| this.gesture_revert(true, cx))))
                                .child(Button::new("gesture-to-current").label("現在値に戻す").disabled(!pending).on_click(cx.listener(|this, _, _, cx| this.gesture_revert(false, cx))))
                                .child(
                                    Button::new("gesture-apply")
                                        .primary()
                                        .label("キーボードに反映")
                                        .tooltip(if self.demo { "デモ表示のため反映できません" } else { "この値をキーボードへ送ります（保存するまでは再起動で元に戻ります）" })
                                        .disabled(!can_send)
                                        .on_click(cx.listener(|this, _, _, cx| this.gesture_apply(cx))),
                                ),
                        ),
                ),
        )
    }

    /// 方式の切り替え（滑らか / 従来）と、立ち上がりを中心に合わせる補助。
    fn curve_switch(&self, ci: &pb::PointerCurveInfo, edit: &pb::PointerParams, cx: &mut Context<Self>) -> Div {
        let choice = |id: &'static str, curve: i32| {
            let on = edit.curve == curve;
            let supported = ext_model::curve_supported(ci, curve);
            Button::new(id)
                .small()
                .label(ext_model::curve_label(curve))
                .when(on, |b| b.primary())
                .disabled(!supported)
                .on_click(cx.listener(move |this, _, _, cx| this.pointer_set_curve(curve, cx)))
        };
        card()
            .child(div().font_weight(FontWeight::BOLD).child("加速の方式"))
            .child(note("滑らか: 速さに応じて倍率がなめらかに変わります。従来: しきい値で倍率が上がる、これまでの加速です。使わない方の値はそのまま残ります。"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(choice("curve-smooth", ext_model::CURVE_SMOOTH))
                    .child(choice("curve-standard", ext_model::CURVE_STANDARD))
                    .when(edit.curve == ext_model::CURVE_SMOOTH, |d| {
                        d.child(
                            div().ml_auto().child(
                                Button::new("curve-soften")
                                    .small()
                                    .label("ゆるやかにする")
                                    .tooltip("立ち上がりのゆるやかさを、加速が効き始める中心に合わせます（0 付近から徐々に上がる形）")
                                    .on_click(cx.listener(|this, _, _, cx| this.pointer_soften(cx))),
                            ),
                        )
                    }),
            )
    }

    // ------------------------------------------------------------ right pane

    pub(super) fn ext_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let shell = div().w(px(INSPECTOR_WIDTH)).flex_shrink_0().h_full().bg(col(PANEL)).flex().flex_col().text_size(px(12.));
        if self.ext.data().is_none() {
            return shell.child(div().m_auto().max_w(px(260.)).text_center().child(note("独自RPCに対応したファームで使えます。"))).into_any_element();
        }
        if self.picker_target != PickerTarget::Key {
            return shell.child(self.ext_picker_panel(cx)).into_any_element();
        }
        let body = match self.nav {
            Nav::Combo => self.combo_help(cx),
            Nav::Macro => self.macro_step_panel(cx),
            _ => self.touchpad_help(),
        };
        shell.child(div().id("ext-inspector").flex_1().min_h_0().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(9.)).child(body)).into_any_element()
    }

    fn combo_help(&self, _cx: &mut Context<Self>) -> AnyElement {
        let problems = self.combo_problems();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("同時押し"))
            .child(note("一覧の「編集」か「＋ 新規追加」で、キーボード図のキーを2〜6個クリックして組み合わせを決めます。割り当ては、キー割り当てと同じ選び方です。"))
            .child(note("Studio を解除する同時押し（保護）は変更できません。同じキーの組み合わせを、重なるレイヤーに2つ作ることはできません。"))
            .when(self.combo_edit.is_some(), |d| {
                d.child(section("入力の確認")).child(if problems.is_empty() { div().text_size(px(11.5)).text_color(col(GREEN_TEXT)).child("問題ありません") } else { problem_list(&problems) })
            })
            .into_any_element()
    }

    fn touchpad_help(&self) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("タッチパッド"))
            .child(note("「反映」で RAM に送ると、すぐ手触りが変わります。気に入ったら「この画面を保存」（またはツールバーの保存）で残します。保存前でも、破棄すれば保存済みの値に戻ります。"))
            .child(note("最小倍率を 1000 未満にしても、1.0 倍より遅くはなりません（加速が始まる位置が少しずれるだけです）。"))
            .child(note("加速・カーソル倍率は、カーソル側の処理が動いているときだけ効きます。「動作を再確認」はトラックパッドを動かしたあとに押します。それでも警告が出るときは、現在のファーム構成では効きません。"))
            .into_any_element()
    }

    /// The selected macro step's details; "割り当てを選ぶ" opens the picker in this pane.
    fn macro_step_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let help = div().flex().flex_col().gap(px(8.)).child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("マクロ")).child(note("スロットを選んで手順を作ります。手順を選ぶと、ここで動作・割り当て・待ち時間を編集できます。"));
        let Some(m) = self.macro_edit.as_ref() else { return help.into_any_element() };
        let Some((i, step)) = m.selected.and_then(|i| m.steps.get(i).map(|s| (i, s))) else { return help.child(note("手順を選んでください")).into_any_element() };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let is_pause = step.action == pb::MacroAction::PauseForRelease as i32;
        let is_tap = step.action == pb::MacroAction::Tap as i32;
        let assignment = step.binding.as_ref().and_then(|b| self.snapshot.as_ref().map(|s| decode(&s.catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 })));
        let cap = assignment.as_ref().map(|a| a.cap(&layers)).unwrap_or_default();
        let summary = assignment.as_ref().map(|a| a.summary(&layers)).unwrap_or_else(|| "（まだ選んでいません）".into());
        let action = step.action;
        let binding = step.binding.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(format!("手順 {}", i + 1)))
            .child(section("動作"))
            .child(div().flex().flex_wrap().gap(px(5.)).children(ext_model::MACRO_ACTIONS.iter().map(|a| {
                let a = *a as i32;
                pill(("step-action", a as usize), ext_model::action_label(a), action == a, true).on_click(cx.listener(move |this, _, _, cx| this.macro_edit_step(cx, |s| s.action = a)))
            })))
            .child(note(ext_model::action_help(action)))
            .when(!is_pause, |d| {
                d.child(section("割り当て"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(swatch(&cap, 34.0, false))
                            .child(div().flex_1().min_w_0().child(summary))
                            .child(Button::new("step-pick").small().label("選ぶ").on_click(cx.listener(move |this, _, window, cx| this.open_picker(PickerTarget::MacroStep(i), binding.as_ref(), window, cx)))),
                    )
            })
            .child(section("待ち時間（この手順のあと）"))
            .child(div().flex().items_center().gap(px(6.)).child(div().w(px(100.)).child(Input::new(&self.step_wait))).child(note("ms")))
            .when(is_tap, |d| d.child(section("タップ時間（押している時間）")).child(div().flex().items_center().gap(px(6.)).child(div().w(px(100.)).child(Input::new(&self.step_tap))).child(note("ms"))))
            .into_any_element()
    }

    /// The assignment picker for a combo or a macro step, with its own footer.
    fn ext_picker_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = match self.picker_target {
            PickerTarget::ComboBinding => "同時押しの割り当て".to_string(),
            PickerTarget::MacroStep(i) => format!("手順 {} の割り当て", i + 1),
            PickerTarget::Key => String::new(),
        };
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        let chosen = self.draft.as_ref().zip(self.catalog()).and_then(|(d, c)| d.assignment(c));
        let (cap, summary) = chosen.as_ref().map(|a| (a.cap(&layers), a.summary(&layers))).unwrap_or_else(|| (Cap::default(), "（まだ選んでいません）".into()));
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(12.))
            .bg(col(PANEL))
            .border_t_1()
            .border_color(col(0xe4e4e8))
            .child(div().flex().items_center().gap(px(8.)).p(px(6.)).rounded(px(8.)).border_1().border_color(col(0xd6d6db)).bg(col(0xf4f4f7)).child(swatch(&cap, 34.0, chosen.is_some())).child(div().flex_1().min_w_0().text_size(px(11.5)).child(summary)))
            .when_some(self.ext_msg.clone().filter(|(_, err)| *err), |d, (m, _)| d.child(div().text_size(px(11.)).text_color(col(RED)).child(m)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("ext-pick-cancel").label("やめる（esc）").on_click(cx.listener(|this, _, window, cx| this.cancel_draft(window, cx))))
                    .child(Button::new("ext-pick-ok").primary().label("決定（⏎）").disabled(chosen.is_none()).on_click(cx.listener(|this, _, _, cx| this.commit_picker(cx)))),
            );
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(div().id("ext-picker-scroll").flex_1().min_h_0().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(9.)).child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(title)).child(self.picker(cx)))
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
            .child(note("キーを押すと、タップでクリックと外周スクロールをまとめてオン・オフします（&tgs）。切り替えは、どれかがオンなら全部オフ、すべてオフなら全部オンです。設定値はタッチパッド画面で変えます。"))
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
            .child(section("マクロのスロット"))
            .child(div().flex().flex_wrap().gap(px(5.)).children(slots.into_iter().map(|(slot, steps)| {
                pill(("macro-kind-slot", slot as usize), format!("スロット {slot}（{}）", if steps == 0 { "空".to_string() } else { format!("{steps}手順") }), chosen == Some(slot), true)
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.macro_slot = Some(slot))))
            })))
            .child(note("キーを押すと、そのスロットのマクロが実行されます（&rtm）。マクロの中身は左ナビの「マクロ」で作ります。"))
            .into_any_element()
    }
}
