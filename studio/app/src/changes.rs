//! The one change flow of every screen: draft (in the app) → trial (on the keyboard) → saved.

use crate::actions::display_name;
use crate::ext_model::{self, ChangeEntry, ChangeId, ComboEdit, ExtOp, Screen};
use crate::model::{decode, DraftEdit};
use crate::{rpc, Editor, MacroEdit, Nav, Op, PickerTarget};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;

/// Every screen's drafts before one change (⌘Z).
pub struct Undo {
    keys: Vec<DraftEdit>,
    gesture: ext_model::GestureDraft,
    pointer: ext_model::PointerDraft,
    combo: Option<(ComboEdit, Option<rpc::pb::Combo>)>,
    macro_edit: Option<MacroEdit>,
}

const UNDO_LIMIT: usize = 30;

pub fn nav_of(screen: Screen) -> Nav {
    match screen {
        Screen::Keys => Nav::Keys,
        Screen::Combo => Nav::Combo,
        Screen::Macro => Nav::Macro,
        Screen::Gesture => Nav::Gesture,
        Screen::Cursor => Nav::Cursor,
    }
}

pub fn screen_of(nav: Nav) -> Option<Screen> {
    match nav {
        Nav::Keys => Some(Screen::Keys),
        Nav::Combo => Some(Screen::Combo),
        Nav::Macro => Some(Screen::Macro),
        Nav::Gesture => Some(Screen::Gesture),
        Nav::Cursor => Some(Screen::Cursor),
        Nav::Presets => None,
    }
}

impl Editor {
    pub fn push_undo(&mut self) {
        self.auto_key = None;
        self.undo_feel = None;
        if self.drafts_undo.len() == UNDO_LIMIT {
            self.drafts_undo.remove(0);
        }
        self.drafts_undo.push(Undo {
            keys: self.drafts.items.clone(),
            gesture: self.gesture_draft.clone(),
            pointer: self.pointer_draft.clone(),
            combo: self.combo_edit.clone().map(|e| (e, self.combo_original.clone())),
            macro_edit: self.macro_edit.clone(),
        });
    }

    /// Runs a combo or macro edit, recording an undo step only when it changed something.
    pub fn undoable(&mut self, edit: impl FnOnce(&mut Self)) {
        let combo = self.combo_edit.as_ref().and_then(|e| e.to_combo());
        let parts = self.combo_edit.as_ref().map(|e| (e.positions.clone(), e.binding.clone(), e.timeout_ms, e.prior_idle_ms, e.slow_release, e.layer_mask));
        let steps = self.macro_edit.as_ref().map(|m| m.steps.clone());
        self.push_undo();
        edit(self);
        let now = self.combo_edit.as_ref().map(|e| (e.positions.clone(), e.binding.clone(), e.timeout_ms, e.prior_idle_ms, e.slow_release, e.layer_mask));
        if parts == now && steps.as_ref() == self.macro_edit.as_ref().map(|m| &m.steps) && combo == self.combo_edit.as_ref().and_then(|e| e.to_combo()) {
            self.drafts_undo.pop();
        }
    }

    /// ⌘Z: back to the drafts as they were before the last change on any screen.
    pub fn undo_drafts(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.drafts_undo.pop() else { return };
        self.drafts.items = undo.keys;
        self.gesture_draft = undo.gesture;
        self.pointer_draft = undo.pointer;
        (self.combo_edit, self.combo_original) = match undo.combo {
            Some((edit, original)) => (Some(edit), original),
            None => (None, None),
        };
        self.macro_edit = undo.macro_edit;
        self.reapply_drafts();
        self.auto_key = None;
        self.undo_feel = None;
        self.notice = Some("直前の下書きの変更を元に戻しました".into());
        cx.notify();
    }

    /// Rebuilds the edit copies from the keyboard's values plus the drafts.
    fn reapply_drafts(&mut self) {
        let Some(data) = self.ext.data() else { return self.reset_draft() };
        self.pointer_edit = data.pointer.as_ref().and_then(|p| p.current.as_ref()).map(|c| self.pointer_draft.apply(c));
        self.gesture_edit = data.gesture.as_ref().and_then(|g| g.current.as_ref()).map(|c| self.gesture_draft.apply(c));
        self.controls_sync = true;
        self.reset_draft();
    }

    /// The unsent extension edits in the order they are sent, and the features they touch.
    pub fn pending_ext_ops(&self) -> (Vec<ExtOp>, u32) {
        let (mut ops, mut mask) = (Vec::new(), 0);
        let Some(data) = self.ext.data() else { return (ops, mask) };
        if let Some(combo) = self.pending_combo() {
            mask |= rpc::FEATURE_COMBO;
            ops.push(ExtOp::SetCombo(combo));
        }
        if let Some((slot, steps, chunk_steps)) = self.pending_macro() {
            mask |= rpc::FEATURE_MACRO;
            ops.push(ExtOp::SetMacro { slot, steps, chunk_steps });
        }
        if !self.pointer_draft.is_empty()
            && let Some(current) = data.pointer.as_ref().and_then(|p| p.current.as_ref())
        {
            mask |= rpc::FEATURE_POINTER;
            let edit = self.pointer_draft.apply(current);
            ops.push(ExtOp::SetPointer(ext_model::params_for_send(&edit, data.info.protocol_version)));
        }
        if !self.gesture_draft.is_empty()
            && let (Some(info), Some(current)) = (data.gesture_info(), data.gesture.as_ref().and_then(|g| g.current.as_ref()))
        {
            mask |= rpc::FEATURE_GESTURE;
            ops.push(ExtOp::SetGesture(ext_model::gesture_for_send(&self.gesture_draft.apply(current), info)));
        }
        (ops, mask)
    }

    /// The first input error among the drafts; sending is stopped while there is one.
    pub fn input_error(&self) -> Option<String> {
        let gesture = (!self.gesture_draft.is_empty()).then(|| self.gesture_problems()).unwrap_or_default();
        let pointer = (!self.pointer_draft.is_empty()).then(|| self.pointer_problems()).unwrap_or_default();
        let combo = self.combo_draft().then(|| self.combo_problems()).unwrap_or_default();
        let macros = self.macro_draft().then(|| self.macro_problems()).unwrap_or_default();
        gesture.into_iter().map(|p| p.1).chain(pointer.into_iter().map(|p| p.1)).chain(combo).chain(macros).next()
    }

    pub fn draft_count(&self) -> usize {
        self.drafts.len() + self.ext_draft_count()
    }

    pub fn has_trial(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.dirty) || self.ext_unsaved() != 0
    }

    /// The number of settings on the keyboard but not saved; `None` when it cannot be known.
    pub fn trial_count(&self) -> Option<usize> {
        let mut count = self.unsaved.len();
        if self.snapshot.as_ref().is_some_and(|s| s.dirty) && self.unsaved.is_empty() {
            return None;
        }
        let mask = self.ext_unsaved();
        if let Some(data) = self.ext.data() {
            if mask & rpc::FEATURE_COMBO != 0 {
                return None;
            }
            if mask & rpc::FEATURE_MACRO != 0 {
                count += data.macros.iter().filter(|m| m.unsaved).count();
            }
            if mask & rpc::FEATURE_POINTER != 0 {
                count += data.pointer.as_ref().and_then(ext_model::pointer_trial_count)?;
            }
            if mask & rpc::FEATURE_GESTURE != 0 {
                count += data.gesture.as_ref().and_then(ext_model::gesture_trial_count)?;
            }
        }
        (count > 0).then_some(count)
    }

    /// Whether a keymap position belongs to the gesture screen rather than the key board.
    pub fn is_gesture_position(&self, position: usize) -> bool {
        self.snapshot.as_ref().is_some_and(|s| position >= s.physical_key_count())
    }

    /// (has a draft, has a trial value) of one screen, for the mark in the navigation.
    pub fn screen_state(&self, screen: Screen) -> (bool, bool) {
        let mask = self.ext_unsaved();
        let drafts = self.changes();
        let draft = drafts.iter().any(|c| c.screen == screen);
        let trial = match screen {
            Screen::Keys => self.unsaved.iter().any(|(_, p)| !self.is_gesture_position(*p)) || (self.unsaved.is_empty() && self.snapshot.as_ref().is_some_and(|s| s.dirty)),
            Screen::Combo => mask & rpc::FEATURE_COMBO != 0,
            Screen::Macro => mask & rpc::FEATURE_MACRO != 0,
            Screen::Gesture => mask & rpc::FEATURE_GESTURE != 0 || self.unsaved.iter().any(|(_, p)| self.is_gesture_position(*p)),
            Screen::Cursor => mask & rpc::FEATURE_POINTER != 0,
        };
        (draft, trial)
    }

    /// Every unsent change, for the changes list.
    pub fn changes(&self) -> Vec<ChangeEntry> {
        let mut out = Vec::new();
        let Some(snapshot) = self.snapshot.as_ref() else { return out };
        let layers = snapshot.layer_list();
        let physical = snapshot.physical_key_count();
        let gesture_info = self.ext.data().and_then(|d| d.gesture_info());
        let name = |b: Option<BehaviorBinding>| b.map(|b| display_name(&decode(&snapshot.catalog, &b), &layers)).unwrap_or_default();
        for edit in &self.drafts.items {
            let layer = snapshot.keymap.layers.iter().position(|l| l.id == edit.layer_id).unwrap_or(0);
            let layer_name = crate::model::layer_name(&layers, edit.layer_id);
            let slot = gesture_info.filter(|_| edit.position >= physical).and_then(|i| ext_model::gesture_slot_at(i, edit.position));
            let (screen, label) = match slot {
                Some(s) => (Screen::Gesture, format!("{layer_name}・{}", ext_model::gslot_label(s.slot).unwrap_or_default())),
                None => (Screen::Keys, format!("{layer_name}・キー {}", edit.position + 1)),
            };
            out.push(ChangeEntry {
                screen,
                id: ChangeId::Key { layer_id: edit.layer_id, position: edit.position },
                label,
                from: name(snapshot.binding(layer, edit.position)),
                to: name(Some(edit.binding)),
            });
        }
        if self.combo_draft()
            && let Some(edit) = &self.combo_edit
        {
            out.push(ChangeEntry { screen: Screen::Combo, id: ChangeId::Combo(edit.slot), label: format!("同時押し {}", edit.slot + 1), from: if edit.is_new { "なし" } else { "変更前" }.into(), to: "編集した内容".into() });
        }
        if self.macro_draft()
            && let Some(edit) = &self.macro_edit
        {
            out.push(ChangeEntry { screen: Screen::Macro, id: ChangeId::Macro(edit.slot), label: format!("マクロ {}", edit.slot + 1), from: format!("{}手順", edit.original.len()), to: format!("{}手順", edit.steps.len()) });
        }
        if let Some(data) = self.ext.data() {
            if let (Some(info), Some(current)) = (data.gesture_info(), data.gesture.as_ref().and_then(|g| g.current.as_ref())) {
                out.extend(ext_model::gesture_changes(&self.gesture_draft, current, info));
            }
            if let (Some(info), Some(current)) = (data.pointer_info(), data.pointer.as_ref().and_then(|p| p.current.as_ref())) {
                out.extend(ext_model::pointer_changes(&self.pointer_draft, current, info, data.curve_info()));
            }
        }
        out
    }

    /// ↺ on one row of the changes list.
    pub fn remove_change(&mut self, id: &ChangeId, cx: &mut Context<Self>) {
        self.push_undo();
        match *id {
            ChangeId::Key { layer_id, position } => {
                self.drafts.remove(layer_id, position);
            }
            ChangeId::Combo(_) => (self.combo_edit, self.combo_original) = (None, None),
            ChangeId::Macro(_) => self.macro_edit = None,
            ChangeId::Gesture(change) => {
                self.gesture_draft.remove(change);
            }
            ChangeId::Cursor(change) => {
                self.pointer_draft.remove(change);
            }
        }
        if self.picker_target != PickerTarget::Key {
            self.picker_target = PickerTarget::Key;
        }
        self.reapply_drafts();
        cx.notify();
    }

    /// "この画面の下書きを消す".
    pub fn discard_screen_drafts(&mut self, screen: Screen, cx: &mut Context<Self>) {
        let ids: Vec<ChangeId> = self.changes().into_iter().filter(|c| c.screen == screen).map(|c| c.id).collect();
        self.discard_changes(&ids, cx);
    }

    /// "すべての下書きを消す".
    pub fn discard_all_drafts(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<ChangeId> = self.changes().into_iter().map(|c| c.id).collect();
        self.discard_changes(&ids, cx);
    }

    /// Several changes as one undo step.
    fn discard_changes(&mut self, ids: &[ChangeId], cx: &mut Context<Self>) {
        let depth = self.drafts_undo.len();
        for id in ids {
            self.remove_change(id, cx);
        }
        self.drafts_undo.truncate((depth + 1).min(self.drafts_undo.len()));
        self.notice = None;
    }

    /// "キーボードで試す" (⌘⏎).
    pub fn try_on_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_count() == 0 {
            return;
        }
        if let Some(message) = self.write_block().map(|b| b.text().to_string()).or_else(|| self.input_error()) {
            self.notice = Some(message);
            cx.notify();
            return;
        }
        let edits = self.drafts.items.clone();
        let (ext_edits, _) = self.pending_ext_ops();
        let dangerous = self.dangerous_drafts();
        if dangerous == 0 {
            self.run(Op::Apply { edits, ext_edits }, cx);
            return;
        }
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, edits, ext_edits) = (view.clone(), edits.clone(), ext_edits.clone());
            dialog
                .title("下書きをキーボードで試しますか？")
                .description(format!("ブートローダー・リセット・電源オフ・すべてのBluetooth消去を含む割り当てが {dangerous} 件あります。キーボードの動作に大きく影響します。"))
                .show_cancel(true)
                .ok_text("試す")
                .cancel_text("やめる")
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| this.run(Op::Apply { edits: edits.clone(), ext_edits: ext_edits.clone() }, cx));
                    true
                })
        });
    }
}
