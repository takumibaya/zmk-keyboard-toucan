//! The gesture screen: list, pad figure and the detail pane of the selected gesture.

use super::pad::{gesture_icon, pad_figure, PadFigure, PadHit, Plate};
use super::*;
use crate::actions::{self, display_name};
use crate::ext_model::{self, ExtraGesture, GBool, GDir, GItem, GItemEnable, GItemInfo, GSummary, GField, GestureChange, GestureConflict, GestureSwitch, ItemState, ThreeFingerMode};
use crate::rpc::{pb, FEATURE_GESTURE};
use crate::{Feel, PickerTarget};
use gpui_kit::component::switch::Switch;

/// The catalogue item a changed setting belongs to.
pub fn item_of(change: GestureChange) -> Option<GItem> {
    ext_model::GITEM_LIST
        .iter()
        .find(|i| match change {
            GestureChange::Number(f) => i.adjust.iter().any(|a| a.field == f) || i.fields.contains(&f) || i.enable == GItemEnable::NonZero(f),
            GestureChange::Bool(b) => {
                let enables = matches!(
                    (i.enable, b),
                    (GItemEnable::Switch(GestureSwitch::Tap), GBool::Tap)
                        | (GItemEnable::Switch(GestureSwitch::TwoFingerTap), GBool::TwoFingerTap)
                        | (GItemEnable::Switch(GestureSwitch::Scroll), GBool::Scroll)
                        | (GItemEnable::Switch(GestureSwitch::Zoom), GBool::Zoom)
                        | (GItemEnable::Switch(GestureSwitch::Drag), GBool::Drag)
                        | (GItemEnable::Switch(GestureSwitch::Rim), GBool::Rim)
                        | (GItemEnable::ThreeFinger, GBool::Swipe)
                );
                enables || i.bools.contains(&b)
            }
            GestureChange::Extra(e) => {
                matches!(i.enable, GItemEnable::Switch(GestureSwitch::Extra(x)) if x == e) || (e == ExtraGesture::ThreeFingerDrag && i.enable == GItemEnable::ThreeFinger)
            }
        })
        .map(|i| i.item)
}

/// What the gesture screen is built from, when the firmware has gestures.
struct Data<'a> {
    info: &'a pb::TouchGestureInfo,
    edit: &'a pb::TouchGestureParams,
    current: &'a pb::TouchGestureParams,
    saved: &'a pb::TouchGestureParams,
}

impl Editor {
    fn gesture_data(&self) -> Option<Data<'_>> {
        let data = self.ext.data()?;
        let gesture = data.gesture.as_ref()?;
        Some(Data { info: data.gesture_info()?, edit: self.gesture_edit.as_ref()?, current: gesture.current.as_ref()?, saved: gesture.saved.as_ref()? })
    }

    /// The selected item, or the first one this firmware has.
    fn shown_item(&self, info: &pb::TouchGestureInfo) -> &'static GItemInfo {
        if ext_model::gitem_available(self.gesture_item, info) {
            self.gesture_item.info()
        } else {
            ext_model::gitems(info).first().copied().unwrap_or(GItem::Tap.info())
        }
    }

    pub fn select_gesture(&mut self, item: GItem, dir: Option<GDir>, cx: &mut Context<Self>) {
        self.gesture_item = item;
        self.gesture_dir = dir;
        if matches!(item, GItem::CornerTap | GItem::CornerSwipe) {
            self.last_corner = item;
        }
        self.chooser = None;
        if matches!(self.picker_target, PickerTarget::Gesture(_)) {
            self.picker_target = PickerTarget::Key;
            self.reset_draft();
        }
        cx.notify();
    }

    /// ↑↓ on the list.
    pub(super) fn gesture_step(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(info) = self.ext.data().and_then(|d| d.gesture_info()) else { return };
        let items = ext_model::gitems(info);
        let at = items.iter().position(|i| i.item == self.shown_item(info).item).unwrap_or(0);
        let next = if down { (at + 1).min(items.len().saturating_sub(1)) } else { at.saturating_sub(1) };
        if let Some(item) = items.get(next) {
            self.select_gesture(item.item, None, cx);
        }
    }

    /// Space: the selected gesture on or off.
    pub(super) fn gesture_flip(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.gesture_data() else { return };
        let item = self.shown_item(data.info);
        let on = ext_model::gitem_is_on(item.item, data.edit);
        self.set_item_on(item, !on, cx);
    }

    fn set_item_on(&mut self, item: &'static GItemInfo, on: bool, cx: &mut Context<Self>) {
        let Some(info) = self.ext.data().and_then(|d| d.gesture_info()).cloned() else { return };
        self.edit_gesture(cx, |p| match item.enable {
            GItemEnable::Switch(sw) => sw.set_on(p, on),
            GItemEnable::NonZero(field) => {
                let standard = ext_model::gesture_specs(&info).iter().find(|s| s.field == field).map_or(0, |s| ext_model::gesture_standard(field, s.min.max(1), s.max));
                ext_model::gset(p, field, if on { standard } else { 0 });
            }
            GItemEnable::ThreeFinger => ext_model::set_three_finger_mode(p, if on { ThreeFingerMode::Swipe } else { ThreeFingerMode::Off }),
        });
    }

    /// The binding of an action slot on the shown layer, drafts included.
    fn slot_binding(&self, position: usize) -> Option<zmk_studio_api::proto::zmk::keymap::BehaviorBinding> {
        self.layer_id().and_then(|l| self.staged_binding(l, position)).or_else(|| self.snapshot.as_ref()?.binding(self.layer, position))
    }

    fn slot_assignment(&self, slot: u32) -> Assignment {
        let binding = self.gesture_position(slot).and_then(|p| self.slot_binding(p));
        binding.zip(self.catalog()).map_or(Assignment::NoKey, |(b, c)| decode(c, &b))
    }

    /// (draft, trial) of one action slot on the shown layer.
    fn slot_state(&self, slot: u32) -> (bool, bool) {
        let (Some(position), Some(layer)) = (self.gesture_position(slot), self.layer_id()) else { return (false, false) };
        (self.staged_binding(layer, position).is_some(), self.unsaved.contains(&(layer, position)))
    }

    fn action_text(&self, slot: u32) -> String {
        let layers = self.snapshot.as_ref().map(|s| s.layer_list()).unwrap_or_default();
        match self.slot_assignment(slot) {
            Assignment::NoKey if self.layer == 0 => "割り当てなし".into(),
            a => display_name(&a, &layers),
        }
    }

    fn item_marks(&self, item: &GItemInfo, data: &Data) -> (bool, bool) {
        let state = ext_model::gitem_state(item.item, data.edit, data.current, data.saved);
        let slots = item.slots.iter().map(|s| self.slot_state(*s));
        let draft = state == ItemState::Draft || slots.clone().any(|s| s.0);
        let trial = state == ItemState::Trial || ext_model::gitem_changed(item.item, data.current, data.saved) || slots.clone().any(|s| s.1);
        (draft, trial)
    }

    pub(super) fn gesture_status(&self) -> String {
        let Some(data) = self.gesture_data() else { return String::new() };
        let item = self.shown_item(data.info);
        let slot = item.slots.iter().find(|s| ext_model::gslot(**s).is_some_and(|g| g.dir == self.gesture_dir));
        match slot.filter(|_| ext_model::gitem_has_actions(item.item, data.edit, data.info)) {
            Some(&slot) => {
                let a = self.slot_assignment(slot);
                let keys = actions::action_of(&a).map(|x| x.keys).filter(|k| !k.is_empty()).map(|k| format!("（{k}）")).unwrap_or_default();
                let dir = self.gesture_dir.map(|d| format!(" ・ {}", d.label())).unwrap_or_default();
                format!("{}{dir}: {}{keys}", item.title, self.action_text(slot))
            }
            None => item.title.to_string(),
        }
    }

    // ------------------------------------------------------------ centre

    pub(super) fn gesture_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(pane) = self.ext_unavailable(FEATURE_GESTURE, "ジェスチャー", cx) {
            return pane;
        }
        let Some(data) = self.gesture_data() else { return self.loading() };
        let layered = data.info.slots > 0;
        let selected = self.shown_item(data.info);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let list_width = if vw < 1280.0 { 232.0 } else if vw < 1400.0 { 300.0 } else { 320.0 };
        let gap = if vw < 1280.0 { 16.0 } else { 24.0 };
        let padding = if vw < 1200.0 { 20.0 } else { 24.0 };
        let column = vw - chrome::NAV_WIDTH - inspector_width(vw) - 2.0 * padding - list_width - gap;
        // Toolbar 40, status bar 28, padding 40, layer pills (two rows when narrow) with their gap.
        let available = vh - 40.0 - 28.0 - 40.0 - if layered { 72.0 } else { 0.0 };
        let width = column.min(480.0).min((available - 40.0) * 43.0 / 40.0).max(200.0);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(layered, |d| d.child(self.layer_bar(false, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_start()
                    .gap(px(gap))
                    .child(self.gesture_list(list_width, &data, selected.item, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(16.))
                            .child(self.gesture_pad(width, &data, selected, cx))
                            .child(div().text_center().child(description(selected, data.edit))),
                    ),
            )
            .into_any_element()
    }

    fn gesture_list(&self, width: f32, data: &Data, selected: GItem, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = pal();
        let snapshot = self.snapshot.as_ref();
        let layers = snapshot.map(|s| s.layer_list()).unwrap_or_default();
        // The keymap of the shown layer with its drafts, for the summaries.
        let bindings: Vec<_> = snapshot.map_or(Vec::new(), |s| (0..s.binding_count()).filter_map(|i| self.slot_binding(i)).collect());
        let mut group = "";
        let mut list = div()
            .id("gesture-list")
            .w(px(width))
            .flex_shrink_0()
            .max_h_full()
            .overflow_y_scroll()
            .p(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(col(p.border))
            .bg(col(p.card))
            .flex()
            .flex_col();
        for item in ext_model::gitems(data.info) {
            if item.group != group {
                group = item.group;
                list = list.child(div().flex_shrink_0().h(px(22.)).px(px(8.)).text_size(px(12.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(col(p.dim)).child(group));
            }
            let kind = item.item;
            let on = kind == selected;
            let enabled = ext_model::gitem_is_on(kind, data.edit);
            let summary = match snapshot {
                Some(s) => ext_model::gitem_summary(kind, data.edit, data.info, &bindings, &s.catalog, &layers),
                None => GSummary::Off,
            };
            let (draft, trial) = self.item_marks(item, data);
            let color = if on { p.accent_text } else if enabled { p.text } else { p.dim };
            list = list.child(
                div()
                    .id(("gesture-row", kind as usize))
                    .flex_shrink_0()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.bg(col(p.accent_soft)))
                    .text_color(col(color))
                    .when(on, |d| d.bg(col(p.accent_soft)).font_weight(FontWeight::SEMIBOLD))
                    .child(gesture_icon(kind, self::col(color)))
                    .child(div().flex_1().min_w_0().truncate().child(item.label))
                    .child(div().max_w(px(width * 0.45)).truncate().text_size(px(12.)).text_color(col(if on { p.accent_text } else { p.dim })).font_weight(FontWeight::NORMAL).child(summary.text()))
                    .child(div().w(px(8.)).flex_shrink_0().children(state_mark(draft, trial)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus.clone(), cx);
                        this.select_gesture(kind, None, cx)
                    })),
            );
        }
        list
    }

    fn gesture_pad(&self, width: f32, data: &Data, item: &'static GItemInfo, cx: &mut Context<Self>) -> Stateful<Div> {
        let drag = ext_model::three_finger_mode(data.edit) == ThreeFingerMode::Drag;
        let plates = if ext_model::gitem_has_actions(item.item, data.edit, data.info) {
            item.slots
                .iter()
                .filter_map(|&slot| {
                    let dir = ext_model::gslot(slot)?.dir?;
                    let selected = self.gesture_dir == Some(dir);
                    let empty = self.slot_assignment(slot) == Assignment::NoKey;
                    (!empty || selected).then(|| Plate { dir, text: self.action_text(slot).into(), draft: self.slot_state(slot).0, selected })
                })
                .collect()
        } else {
            Vec::new()
        };
        // Zones of the enabled corner and edge gestures, in tenths of a millimetre on a 43 mm wide pad.
        let on = |e: ExtraGesture| e.is_on(data.edit);
        let zone = |value: u32, initial: f32| if value == 0 { initial } else { value as f32 / 430.0 };
        let figure = PadFigure {
            item: item.item,
            width,
            round: !data.info.multi_touch,
            drag,
            plates,
            corner: (on(ExtraGesture::CornerTap) || on(ExtraGesture::CornerSwipe)).then(|| zone(data.edit.corner_size, 0.18)),
            edge: on(ExtraGesture::Edge).then(|| zone(data.edit.edge_width, 0.09)),
            right: data.edit.right_margin as f32 / 430.0,
            selected: self.gesture_dir,
        };
        let view = cx.entity();
        pad_figure(figure, self.pad_cell.clone(), move |hit, _, cx| {
            view.update(cx, |this, cx| match *hit {
                PadHit::Plate(dir) => this.select_gesture(item.item, Some(dir), cx),
                PadHit::Corner => {
                    let corner = if matches!(item.item, GItem::CornerTap | GItem::CornerSwipe) { item.item } else { this.last_corner };
                    this.select_gesture(corner, None, cx)
                }
                PadHit::Edge(dir) => this.select_gesture(GItem::Edge, Some(dir), cx),
            })
        })
    }

    // ------------------------------------------------------------ right pane

    pub(super) fn gesture_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        if matches!(self.picker_target, PickerTarget::Gesture(_)) {
            return self.ext_picker_panel(cx);
        }
        let Some(data) = self.gesture_data() else { return div().into_any_element() };
        let body = match self.chooser {
            Some(slot) => self.action_chooser(slot, cx),
            None => self.gesture_detail(&data, cx),
        };
        div().id("gesture-inspector").size_full().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(16.)).child(body).into_any_element()
    }

    fn gesture_detail(&self, data: &Data, cx: &mut Context<Self>) -> Div {
        let item = self.shown_item(data.info);
        let on = ext_model::gitem_is_on(item.item, data.edit);
        let mut body = div().flex().flex_col().gap(px(16.));
        let title = div().text_size(px(18.)).line_height(px(24.)).font_weight(FontWeight::BOLD).child(item.title);
        body = if item.item == GItem::ThreeFingerMove {
            let mode = ext_model::three_finger_mode(data.edit);
            let modes = ext_model::three_finger_modes(data.info);
            let segments: Vec<_> = modes
                .iter()
                .map(|m| {
                    let label = match m {
                        ThreeFingerMode::Swipe => "スワイプ",
                        ThreeFingerMode::Drag => "ドラッグ",
                        ThreeFingerMode::Off => "オフ",
                    };
                    (label, *m == mode, true)
                })
                .collect();
            let pick = cx.listener(move |this, i: &usize, _, cx| {
                if let Some(&m) = modes.get(*i) {
                    this.edit_gesture(cx, |g| ext_model::set_three_finger_mode(g, m));
                }
            });
            body.child(title).child(segmented("three-finger", &segments, pick))
        } else {
            body.child(
                div().flex().items_center().justify_between().gap(px(12.)).child(title).child(
                    Switch::new("gesture-on")
                        .checked(on)
                        .accessibility_label(item.title)
                        .on_click(cx.listener(move |this, &on, _, cx| this.set_item_on(item, on, cx))),
                ),
            )
        };
        if item.item == GItem::TipTap && ext_model::gesture_conflicts(data.edit).contains(&GestureConflict::TipTapAndSlowPercent) {
            let c = GestureConflict::TipTapAndSlowPercent;
            body = body.child(pair_notice(c.title_gesture(), c.message(), Button::new("slow-off").small().label(c.action_gesture()).on_click(cx.listener(|this, _, _, cx| this.edit_gesture(cx, |g| g.slow_percent = 0)))));
        }
        if ext_model::gitem_has_actions(item.item, data.edit, data.info) {
            body = body.child(self.action_rows(item, cx));
        }
        self.tuning(body, item, data, cx)
    }

    fn action_rows(&self, item: &'static GItemInfo, cx: &mut Context<Self>) -> Div {
        let p = pal();
        let layer = self.snapshot.as_ref().and_then(|s| s.keymap.layers.get(self.layer)).map(|l| l.name.clone()).unwrap_or_default();
        let badge = div().px(px(8.)).rounded_full().border_1().border_color(col(p.layer_border)).bg(col(p.layer_soft)).text_color(col(p.layer)).text_size(px(12.)).line_height(px(18.)).child(layer);
        let rows = item.slots.iter().filter_map(|&slot| {
            let dir = ext_model::gslot(slot)?.dir;
            ext_model::gesture_slot_position(self.ext.data()?.gesture_info()?, slot)?;
            let selected = dir.is_some() && self.gesture_dir == dir;
            let (draft, trial) = self.slot_state(slot);
            let keys = actions::action_of(&self.slot_assignment(slot)).map_or("", |a| a.keys);
            Some(
                div()
                    .id(("action-row", slot as usize))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(col(if selected || draft { p.accent } else { p.border }))
                    .when(draft, |d| d.border_dashed())
                    .bg(col(if selected { p.accent_soft } else { p.window }))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_color(col(p.accent)))
                    .children(dir.map(|d| div().flex_shrink_0().text_size(px(12.)).text_color(col(p.dim)).child(d.label())))
                    .child(div().flex_1().min_w_0().truncate().child(self.action_text(slot)))
                    .children(state_mark(draft, trial))
                    .child(div().flex_shrink_0().text_size(px(12.)).text_color(col(p.dim)).child(keys))
                    .child(div().flex_shrink_0().child("›"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Esc has to reach the editor to leave the chooser.
                        window.focus(&this.focus.clone(), cx);
                        this.gesture_dir = dir;
                        this.chooser = Some(slot);
                        this.chooser_search.update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    })),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().flex().items_center().gap(px(6.)).mb(px(4.)).child(badge).child(div().font_weight(FontWeight::SEMIBOLD).child("での動作")))
            .children(rows)
    }

    /// The adjustments shared by every layer, and the number inputs behind them.
    fn tuning(&self, mut body: Div, item: &'static GItemInfo, data: &Data, cx: &mut Context<Self>) -> Div {
        let p = pal();
        // Rim scroll needs the right half's coordinates; say so when the last touch did not carry them.
        if let Some(note) = self.ext.data().and_then(|d| ext_model::rim_notice(d.gesture.as_ref()?, data.info)).filter(|_| item.item == GItem::Rim) {
            body = body.child(div().text_size(px(12.)).text_color(col(p.trial_text)).child(note));
        }
        let mut parts: Vec<AnyElement> = Vec::new();
        if item.item == GItem::Scroll
            && let Some(slider) = self.feel(Feel::ScrollSpeed, "スクロールの速さ".into(), "遅い", "速い", cx)
        {
            parts.push(slider.into_any_element());
        }
        for adjust in item.adjust {
            if let Some(slider) = self.feel(Feel::Gesture(adjust.field), ext_model::gfield_label(adjust.field).into(), adjust.left, adjust.right, cx) {
                parts.push(slider.into_any_element());
            }
        }
        for &flag in item.bools {
            parts.push(switch_row(("gesture-bool", flag as usize), flag.label(), flag.get(data.edit), cx.listener(move |this, &on, _, cx| this.edit_gesture(cx, |g| flag.set(g, on)))).into_any_element());
        }
        if item.item == GItem::Scroll && data.info.scroll_inertia.is_some() {
            let range = data.info.scroll_inertia.unwrap_or_default();
            let standard = ext_model::gesture_standard(GField::ScrollInertia, range.min.max(1), range.max);
            parts.push(
                switch_row("scroll-inertia", ext_model::gfield_label(GField::ScrollInertia), data.edit.scroll_inertia != 0, cx.listener(move |this, &on, _, cx| this.edit_gesture(cx, |g| g.scroll_inertia = if on { standard } else { 0 })))
                    .into_any_element(),
            );
        }
        if parts.is_empty() {
            return body;
        }
        body = body.child(div().font_weight(FontWeight::SEMIBOLD).child(if data.info.slots > 0 { "すべてのレイヤーに共通" } else { "調整" })).children(parts);
        let fields: Vec<GField> = item.adjust.iter().map(|a| a.field).chain(item.fields.iter().copied()).collect();
        if fields.is_empty() {
            return body;
        }
        body = body.child(
            div()
                .id("numbers-toggle")
                .cursor_pointer()
                .tab_index(0)
                .text_size(px(12.))
                .text_color(col(p.dim))
                .child(if self.numbers_open { "▾ 数値で調整" } else { "▸ 数値で調整" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.numbers_open = !this.numbers_open;
                    cx.notify();
                })),
        );
        let problems = self.gesture_problems();
        if self.numbers_open {
            let specs = ext_model::gesture_specs(data.info);
            body = body.children(fields.iter().filter_map(|&field| {
                let spec = specs.iter().find(|s| s.field == field)?;
                Some(self.number_row(Feel::Gesture(field), spec.label, spec.unit, spec.min, spec.max))
            }));
        }
        // A value the keyboard would refuse is always shown, even with the numbers closed.
        body.children(problems.iter().filter(|(f, _)| fields.contains(f)).map(|(_, m)| div().text_size(px(12.)).text_color(col(p.danger)).child(m.clone())))
    }

    // ------------------------------------------------------------ action chooser

    fn action_chooser(&self, slot: u32, cx: &mut Context<Self>) -> Div {
        let p = pal();
        let Some(catalog) = self.catalog() else { return div() };
        let query = self.chooser_search.read(cx).value().trim().to_lowercase();
        let current = self.slot_assignment(slot);
        let mut group = "";
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, action) in actions::available(catalog).enumerate() {
            if (action.is_below_layer() && self.layer == 0) || !(query.is_empty() || action.name.to_lowercase().contains(&query) || action.group.contains(&query)) {
                continue;
            }
            if action.group != group {
                group = action.group;
                list = list.child(div().mt(px(6.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(col(p.dim)).child(group));
            }
            let chosen = action.assignment().as_ref() == Some(&current);
            list = list.child(
                div()
                    .id(("action", i))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.bg(col(p.accent_soft)))
                    .when(chosen, |d| d.bg(col(p.accent_soft)).text_color(col(p.accent_text)))
                    .child(action.name)
                    .child(div().text_size(px(12.)).text_color(col(p.dim)).child(action.keys))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let binding = action.assignment().zip(this.catalog()).and_then(|(a, c)| a.to_binding(c).ok());
                        if let (Some(binding), Some(position)) = (binding, this.gesture_position(slot)) {
                            this.stage(position, binding, cx);
                        }
                        this.chooser = None;
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Button::new("chooser-back").small().label("‹ 戻る").on_click(cx.listener(|this, _, _, cx| {
                        this.chooser = None;
                        cx.notify();
                    })))
                    .child(div().font_weight(FontWeight::BOLD).child("動作を選ぶ")),
            )
            .child(Input::new(&self.chooser_search).cleanable(true))
            .child(list)
            .child(Button::new("chooser-other").small().label("ほかの動作を選ぶ…").on_click(cx.listener(move |this, _, window, cx| {
                let binding = this.gesture_position(slot).and_then(|pos| this.slot_binding(pos)).map(|b| pb::Binding { behavior_id: b.behavior_id as u32, param1: b.param1, param2: b.param2 });
                this.chooser = None;
                this.open_picker(PickerTarget::Gesture(slot), binding.as_ref(), window, cx);
            })))
    }
}

/// The sentence under the pad.
fn description(item: &GItemInfo, edit: &pb::TouchGestureParams) -> &'static str {
    match item.item {
        GItem::ThreeFingerMove if ext_model::three_finger_mode(edit) == ThreeFingerMode::Drag => "3本の指で、つかんだまま動かします",
        _ => item.description,
    }
}

/// A notice for two settings that start from the same finger movement.
pub(super) fn pair_notice(title: &'static str, message: &'static str, action: Button) -> Div {
    let p = pal();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(col(p.trial_border))
        .bg(col(p.trial_soft))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(message)
        .child(action)
}

pub(super) fn switch_row(id: impl Into<ElementId>, label: &'static str, on: bool, change: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(label)
        .child(Switch::new(id).checked(on).accessibility_label(label).on_click(change))
}
