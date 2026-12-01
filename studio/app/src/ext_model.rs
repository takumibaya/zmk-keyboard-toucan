//! Pure model of the firmware extension screens (combos, macros, touchpad): what was read from the keyboard,
//! the editors' working copies, validation against the ranges the firmware advertises, and display helpers.
//! No GPUI and no device I/O.

use crate::rpc::{FEATURE_COMBO, FEATURE_GESTURE, FEATURE_MACRO, FEATURE_POINTER, pb};
use std::collections::HashMap;

// ---------------------------------------------------------------- what was read

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtData {
    pub info: pb::Info,
    /// Feature bits with RAM changes not saved yet.
    pub unsaved: u32,
    /// Every used (or DT-deleted) combo slot, ascending.
    pub combos: Vec<pb::Combo>,
    pub macros: Vec<pb::MacroSummary>,
    /// Steps by slot, loaded when a slot is opened and refreshed after writes.
    pub macro_steps: HashMap<u32, Vec<pb::MacroStep>>,
    pub pointer: Option<pb::Pointer>,
    /// Smooth-curve ranges and the supported curves (protocol 2 firmware only).
    pub curve_info: Option<pb::PointerCurveInfo>,
    /// Tap / rim-scroll settings and what the firmware has built (protocol 3 firmware only).
    pub gesture: Option<pb::TouchGestures>,
    pub gesture_info: Option<pb::TouchGestureInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ext {
    /// Not loaded (no connection yet).
    Unknown,
    /// The firmware has no `toucan__studio` (the reason is shown on the screens).
    Unsupported(String),
    /// The extension exists but reading it failed.
    Failed(String),
    Ready(Box<ExtData>),
}

impl Ext {
    pub fn data(&self) -> Option<&ExtData> {
        match self {
            Self::Ready(d) => Some(d),
            _ => None,
        }
    }

    pub fn data_mut(&mut self) -> Option<&mut ExtData> {
        match self {
            Self::Ready(d) => Some(d),
            _ => None,
        }
    }
}

pub const FEATURES: [(u32, &str); 4] = [(FEATURE_COMBO, "同時押し"), (FEATURE_MACRO, "マクロ"), (FEATURE_POINTER, "タッチパッド"), (FEATURE_GESTURE, "タップ・外周スクロール")];

/// "同時押し・マクロ" for the bits in `mask`.
pub fn feature_names(mask: u32) -> String {
    FEATURES.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, n)| *n).collect::<Vec<_>>().join("・")
}

impl ExtData {
    pub fn has(&self, feature: u32) -> bool {
        self.info.features & feature != 0
    }

    pub fn combo_info(&self) -> Option<&pb::ComboInfo> {
        self.has(FEATURE_COMBO).then_some(self.info.combo.as_ref()).flatten()
    }

    pub fn macro_info(&self) -> Option<&pb::MacroInfo> {
        self.has(FEATURE_MACRO).then_some(self.info.r#macro.as_ref()).flatten()
    }

    pub fn pointer_info(&self) -> Option<&pb::PointerInfo> {
        self.has(FEATURE_POINTER).then_some(self.info.pointer.as_ref()).flatten()
    }

    pub fn gesture_info(&self) -> Option<&pb::TouchGestureInfo> {
        self.has(FEATURE_GESTURE).then_some(self.gesture_info.as_ref()).flatten()
    }

    pub fn curve_info(&self) -> Option<&pb::PointerCurveInfo> {
        self.has(FEATURE_POINTER).then_some(self.curve_info.as_ref()).flatten()
    }

    /// Applies a combo the firmware returned after set / delete / restore. Slots that are unused (not DT-deleted)
    /// leave the list.
    pub fn upsert_combo(&mut self, combo: pb::Combo) {
        let keep = !combo.positions.is_empty() || combo.flags & pb::ComboFlag::Deleted as u32 != 0;
        self.combos.retain(|c| c.slot != combo.slot);
        if keep {
            self.combos.push(combo);
            self.combos.sort_by_key(|c| c.slot);
        }
    }

    /// First slot no listed combo occupies.
    pub fn free_combo_slot(&self) -> Option<u32> {
        let slots = self.combo_info()?.slots;
        (0..slots).find(|s| !self.combos.iter().any(|c| c.slot == *s))
    }
}

// ---------------------------------------------------------------- operations and results

/// One firmware extension command, as the UI asks the connection worker to run it.
#[derive(Clone, Debug, PartialEq)]
pub enum ExtOp {
    SetCombo(pb::Combo),
    DeleteCombo(u32),
    RestoreCombo(u32),
    GetMacro(u32),
    /// `chunk_steps` is the firmware's per-request step count (`MacroInfo.chunk_steps`).
    SetMacro { slot: u32, steps: Vec<pb::MacroStep>, chunk_steps: u32 },
    ClearMacro(u32),
    SetPointer(pb::PointerParams),
    /// Re-read the pointer values and activity only (nothing is written).
    RefreshPointer,
    SetGesture(pb::TouchGestureParams),
    /// Re-read the gesture settings (and `rim_samples_seen`) only.
    RefreshGesture,
    /// Persist / revert the given feature bits, then re-read everything.
    SaveFeature(u32),
    DiscardFeature(u32),
}

impl ExtOp {
    /// Which message a firmware error's `field` refers to.
    pub fn ctx(&self) -> crate::rpc::Ctx {
        use crate::rpc::Ctx;
        match self {
            Self::SetCombo(_) | Self::DeleteCombo(_) | Self::RestoreCombo(_) => Ctx::Combo,
            Self::GetMacro(_) | Self::SetMacro { .. } | Self::ClearMacro(_) => Ctx::Macro,
            Self::SetPointer(_) | Self::RefreshPointer => Ctx::Pointer,
            Self::SetGesture(_) | Self::RefreshGesture => Ctx::Gesture,
            Self::SaveFeature(_) | Self::DiscardFeature(_) => Ctx::Other,
        }
    }
}

/// What a finished extension command returns. Applied to the local copy without re-reading everything.
#[derive(Clone, Debug, PartialEq)]
pub enum ExtDone {
    /// The slot as the firmware now has it, and the unsaved feature bits.
    Combo { combo: pb::Combo, unsaved: u32 },
    MacroSteps { slot: u32, steps: Vec<pb::MacroStep> },
    MacroWritten { slot: u32, steps: Vec<pb::MacroStep>, summaries: Vec<pb::MacroSummary>, unsaved: u32 },
    Pointer { pointer: pb::Pointer, unsaved: u32 },
    /// A re-read of the pointer only: the screen's edit copy is left alone.
    PointerRefreshed(pb::Pointer),
    Gesture { gesture: pb::TouchGestures, unsaved: u32 },
    GestureRefreshed(pb::TouchGestures),
    /// After save / discard: everything read again.
    Reloaded(Box<ExtData>),
    /// The firmware refused the request; the connection is fine. The text is ready to show.
    Rejected(String),
}

impl ExtData {
    /// Applies a result to the local copy. Returns the refusal text for `Rejected`.
    pub fn absorb(&mut self, done: ExtDone) -> Option<String> {
        match done {
            ExtDone::Combo { combo, unsaved } => {
                self.upsert_combo(combo);
                self.unsaved = unsaved;
            }
            ExtDone::MacroSteps { slot, steps } => {
                self.macro_steps.insert(slot, steps);
            }
            ExtDone::MacroWritten { slot, steps, summaries, unsaved } => {
                self.macro_steps.insert(slot, steps);
                self.macros = summaries;
                self.unsaved = unsaved;
            }
            ExtDone::Pointer { pointer, unsaved } => {
                self.pointer = Some(pointer);
                self.unsaved = unsaved;
            }
            ExtDone::PointerRefreshed(pointer) => self.pointer = Some(pointer),
            ExtDone::Gesture { gesture, unsaved } => {
                self.gesture = Some(gesture);
                self.unsaved = unsaved;
            }
            ExtDone::GestureRefreshed(gesture) => self.gesture = Some(gesture),
            ExtDone::Reloaded(fresh) => *self = *fresh,
            ExtDone::Rejected(text) => return Some(text),
        }
        None
    }
}

// ---------------------------------------------------------------- what a save / discard covers

/// Lines for the save confirmation: every target with unsaved changes, so the one "保存" is explicit about its scope.
pub fn save_summary(drafts: usize, keymap_dirty: bool, ext_unsaved: u32) -> Vec<String> {
    let mut lines = Vec::new();
    match (drafts, keymap_dirty) {
        (0, false) => {}
        (n, false) => lines.push(format!("キー割り当て: 下書き {n} 件を適用して保存")),
        (0, true) => lines.push("キー割り当て: 適用済みの未保存の変更を保存".to_string()),
        (n, true) => lines.push(format!("キー割り当て: 下書き {n} 件を適用し、適用済みの未保存の変更とあわせて保存")),
    }
    for (bit, name) in FEATURES {
        if ext_unsaved & bit != 0 {
            lines.push(format!("{name}: 未保存の変更を保存"));
        }
    }
    lines
}

/// Lines for the discard confirmation. Drafts are never touched by a discard.
pub fn discard_summary(keymap_dirty: bool, ext_unsaved: u32) -> Vec<String> {
    let mut lines = Vec::new();
    if keymap_dirty {
        lines.push("キー割り当て: 適用済みの未保存の変更を戻す（下書きは残ります）".to_string());
    }
    for (bit, name) in FEATURES {
        if ext_unsaved & bit != 0 {
            lines.push(format!("{name}: 未保存の変更を戻す"));
        }
    }
    lines
}

/// Short toolbar text for everything unsaved: just "適用済み・未保存" when only the keymap is, else the names.
pub fn unsaved_label(keymap_dirty: bool, mask: u32) -> Option<String> {
    match (keymap_dirty, mask) {
        (false, 0) => None,
        (true, 0) => Some("● 適用済み・未保存".to_string()),
        (dirty, mask) => {
            let mut names = Vec::new();
            if dirty {
                names.push("キー");
            }
            names.extend(FEATURES.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, n)| *n));
            Some(format!("● 未保存: {}", names.join("・")))
        }
    }
}

// ---------------------------------------------------------------- combos

pub fn has_flag(combo: &pb::Combo, flag: pb::ComboFlag) -> bool {
    combo.flags & flag as u32 != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagTone {
    Warn,
    Info,
    Muted,
    Danger,
}

/// Status tags of a combo, as shown on the list (Japanese label, tone, explanation).
pub fn combo_tags(combo: &pb::Combo) -> Vec<(&'static str, TagTone, &'static str)> {
    use pb::ComboFlag as F;
    let mut tags = Vec::new();
    if has_flag(combo, F::Protected) {
        tags.push(("保護", TagTone::Warn, "PROTECTED: Studio の解除に使う同時押しです。変更・削除できません"));
    }
    if has_flag(combo, F::FromDt) {
        tags.push(("DT由来", TagTone::Muted, "FROM_DT: キーマップ（DT）で定義された同時押しです"));
    }
    if has_flag(combo, F::Modified) {
        tags.push(("変更済み", TagTone::Info, "MODIFIED: DT の既定と違います（追加した同時押しは常に付きます）"));
    }
    if has_flag(combo, F::Unsaved) {
        tags.push(("未保存", TagTone::Warn, "UNSAVED: キーボードの RAM では有効ですが、まだ保存していません"));
    }
    if has_flag(combo, F::Deleted) {
        tags.push(("削除済み", TagTone::Danger, "DELETED: DT の同時押しを削除した状態です。復元できます"));
    }
    tags
}

/// "全レイヤー" for mask 0, else the layer names.
pub fn layer_mask_text(mask: u32, layers: &[(u32, String)]) -> String {
    if mask == 0 {
        return "全レイヤー".into();
    }
    let names: Vec<String> = (0..32).filter(|bit| mask & (1 << bit) != 0).map(|bit| crate::model::layer_name(layers, bit)).collect();
    names.join("・")
}

pub fn layer_mask_with(mask: u32, layer_id: u32, on: bool) -> u32 {
    if layer_id >= 32 {
        return mask;
    }
    if on { mask | (1 << layer_id) } else { mask & !(1 << layer_id) }
}

pub const DEFAULT_COMBO_TIMEOUT_MS: u32 = 50;

/// The combo editor's working copy.
#[derive(Clone, Debug, PartialEq)]
pub struct ComboEdit {
    pub slot: u32,
    pub is_new: bool,
    /// Ascending key positions.
    pub positions: Vec<u32>,
    pub binding: Option<pb::Binding>,
    pub timeout_ms: u32,
    /// -1 = disabled.
    pub prior_idle_ms: i32,
    pub layer_mask: u32,
    pub slow_release: bool,
}

impl ComboEdit {
    pub fn new(slot: u32, info: &pb::ComboInfo) -> Self {
        let range = info.timeout_ms.unwrap_or(pb::Range { min: 1, max: 2000 });
        Self {
            slot,
            is_new: true,
            positions: Vec::new(),
            binding: None,
            timeout_ms: (DEFAULT_COMBO_TIMEOUT_MS as i32).clamp(range.min, range.max.max(range.min)) as u32,
            prior_idle_ms: -1,
            layer_mask: 0,
            slow_release: false,
        }
    }

    pub fn from_combo(combo: &pb::Combo) -> Self {
        let mut positions = combo.positions.clone();
        positions.sort_unstable();
        Self {
            slot: combo.slot,
            is_new: false,
            positions,
            binding: combo.binding.clone(),
            timeout_ms: combo.timeout_ms,
            prior_idle_ms: combo.require_prior_idle_ms,
            layer_mask: combo.layer_mask,
            slow_release: combo.slow_release,
        }
    }

    /// Adds or removes a key position. Fails when the combo would exceed the firmware's key limit.
    pub fn toggle_position(&mut self, position: u32, max_keys: u32) -> Result<(), String> {
        if let Some(i) = self.positions.iter().position(|p| *p == position) {
            self.positions.remove(i);
            return Ok(());
        }
        if self.positions.len() as u32 >= max_keys {
            return Err(format!("1つの同時押しに使えるキーは最大 {max_keys} 個です"));
        }
        self.positions.push(position);
        self.positions.sort_unstable();
        Ok(())
    }

    /// The request body; `None` until a binding is chosen.
    pub fn to_combo(&self) -> Option<pb::Combo> {
        Some(pb::Combo {
            slot: self.slot,
            positions: self.positions.clone(),
            binding: Some(self.binding.clone()?),
            timeout_ms: self.timeout_ms,
            require_prior_idle_ms: self.prior_idle_ms,
            layer_mask: self.layer_mask,
            slow_release: self.slow_release,
            flags: 0,
        })
    }
}

fn masks_overlap(a: u32, b: u32) -> bool {
    a == 0 || b == 0 || a & b != 0
}

/// Everything wrong with the working copy, in Japanese, checked against the firmware's advertised limits.
/// `others` are the other listed combos (a duplicate is the same key set on an overlapping layer).
pub fn validate_combo(edit: &ComboEdit, info: &pb::ComboInfo, others: &[pb::Combo]) -> Vec<String> {
    let mut problems = Vec::new();
    let n = edit.positions.len() as u32;
    if n < 2 {
        problems.push("キーを2個以上選んでください".to_string());
    }
    if n > info.max_keys {
        problems.push(format!("キーは最大 {} 個までです", info.max_keys));
    }
    if let Some(p) = edit.positions.iter().find(|p| **p >= info.key_positions) {
        problems.push(format!("キー位置 {} は範囲外です（0〜{}）", p, info.key_positions.saturating_sub(1)));
    }
    if edit.binding.is_none() {
        problems.push("割り当てを選んでください".to_string());
    }
    if let Some(r) = &info.timeout_ms
        && !(r.min..=r.max).contains(&(edit.timeout_ms as i32))
    {
        problems.push(format!("タイムアウトは {}〜{} ms にしてください", r.min, r.max));
    }
    if let Some(r) = &info.prior_idle_ms
        && edit.prior_idle_ms != -1
        && !(r.min..=r.max).contains(&edit.prior_idle_ms)
    {
        problems.push(format!("前の入力からの待ち時間は -1（無効）または {}〜{} ms にしてください", r.min, r.max));
    }
    if info.layers > 0 && edit.layer_mask >> info.layers.min(31) != 0 && info.layers < 32 {
        problems.push("存在しないレイヤーが選ばれています".to_string());
    }
    let mut mine = edit.positions.clone();
    mine.sort_unstable();
    if let Some(dup) = others.iter().find(|c| {
        c.slot != edit.slot
            && c.flags & pb::ComboFlag::Deleted as u32 == 0
            && !c.positions.is_empty()
            && {
                let mut theirs = c.positions.clone();
                theirs.sort_unstable();
                theirs == mine
            }
            && masks_overlap(c.layer_mask, edit.layer_mask)
    }) {
        problems.push(format!("同じキーの組み合わせの同時押し（スロット {}）が、重なるレイヤーにすでにあります", dup.slot));
    }
    problems
}

/// The combo as it differs from the list entry the user opened, used to enable "保存" only when something changed.
pub fn combo_changed(edit: &ComboEdit, original: Option<&pb::Combo>) -> bool {
    match (original, edit.to_combo()) {
        (Some(o), Some(mut n)) => {
            n.flags = o.flags;
            let mut o = o.clone();
            o.positions.sort_unstable();
            n.positions.sort_unstable();
            o != n
        }
        _ => true,
    }
}

// ---------------------------------------------------------------- macros

pub fn action_label(action: i32) -> &'static str {
    match pb::MacroAction::try_from(action) {
        Ok(pb::MacroAction::Tap) => "タップ",
        Ok(pb::MacroAction::Press) => "押す",
        Ok(pb::MacroAction::Release) => "離す",
        Ok(pb::MacroAction::PauseForRelease) => "離すまで待つ",
        Err(_) => "?",
    }
}

pub fn action_help(action: i32) -> &'static str {
    match pb::MacroAction::try_from(action) {
        Ok(pb::MacroAction::Tap) => "押して、タップ時間だけ保持して離し、待ち時間だけ待つ",
        Ok(pb::MacroAction::Press) => "押して、待ち時間だけ待つ（離す手順を別に入れる）",
        Ok(pb::MacroAction::Release) => "離して、待ち時間だけ待つ",
        Ok(pb::MacroAction::PauseForRelease) => "マクロのキーを離すまで止まり、以降の手順は離したときに実行する",
        Err(_) => "",
    }
}

pub const MACRO_ACTIONS: [pb::MacroAction; 4] = [pb::MacroAction::Tap, pb::MacroAction::Press, pb::MacroAction::Release, pb::MacroAction::PauseForRelease];

/// Actions in the per-macro queue: TAP counts 2, PRESS / RELEASE 1, PAUSE 0.
pub fn queue_items(steps: &[pb::MacroStep]) -> u32 {
    steps
        .iter()
        .map(|s| match pb::MacroAction::try_from(s.action) {
            Ok(pb::MacroAction::Tap) => 2,
            Ok(pb::MacroAction::Press | pb::MacroAction::Release) => 1,
            _ => 0,
        })
        .sum()
}

pub fn default_step(info: &pb::MacroInfo) -> pb::MacroStep {
    let wait = info.wait_ms.unwrap_or(pb::Range { min: 0, max: 1000 });
    let tap = info.tap_ms.unwrap_or(pb::Range { min: 0, max: 500 });
    pb::MacroStep {
        action: pb::MacroAction::Tap as i32,
        binding: None,
        wait_ms: 10i32.clamp(wait.min, wait.max.max(wait.min)) as u32,
        tap_ms: 30i32.clamp(tap.min, tap.max.max(tap.min)) as u32,
    }
}

pub fn validate_macro(steps: &[pb::MacroStep], info: &pb::MacroInfo) -> Vec<String> {
    let mut problems = Vec::new();
    if steps.len() as u32 > info.max_steps {
        problems.push(format!("手順は最大 {} 個までです（いま {} 個）", info.max_steps, steps.len()));
    }
    let queue = queue_items(steps);
    if queue > info.max_queue_items {
        problems.push(format!("動作数が上限を超えています（{queue} / {}。タップは2、押す・離すは1と数えます）", info.max_queue_items));
    }
    let (wait, tap) = (info.wait_ms.unwrap_or_default(), info.tap_ms.unwrap_or_default());
    for (i, s) in steps.iter().enumerate() {
        let n = i + 1;
        let action = pb::MacroAction::try_from(s.action).ok();
        let needs_binding = action != Some(pb::MacroAction::PauseForRelease);
        match &s.binding {
            None if needs_binding => problems.push(format!("手順 {n}: 割り当てを選んでください")),
            Some(b) if needs_binding && b.behavior_id == info.behavior_id && info.behavior_id != 0 => {
                problems.push(format!("手順 {n}: マクロ自身（&rtm）は手順に入れられません"))
            }
            _ => {}
        }
        if !(wait.min..=wait.max).contains(&(s.wait_ms as i32)) {
            problems.push(format!("手順 {n}: 待ち時間は {}〜{} ms にしてください", wait.min, wait.max));
        }
        if action == Some(pb::MacroAction::Tap) && !(tap.min..=tap.max).contains(&(s.tap_ms as i32)) {
            problems.push(format!("手順 {n}: タップ時間は {}〜{} ms にしてください", tap.min, tap.max));
        }
    }
    problems
}

pub fn move_step(steps: &mut [pb::MacroStep], index: usize, delta: i32) -> Option<usize> {
    let target = index as i32 + delta;
    if target < 0 || target as usize >= steps.len() || index >= steps.len() {
        return None;
    }
    steps.swap(index, target as usize);
    Some(target as usize)
}

/// Inserts after `after` (or at the end for `None`); returns the new step's index.
pub fn insert_step(steps: &mut Vec<pb::MacroStep>, after: Option<usize>, step: pb::MacroStep) -> usize {
    let at = after.map_or(steps.len(), |i| (i + 1).min(steps.len()));
    steps.insert(at, step);
    at
}

/// A random-looking write id in 0..=65535 (the firmware limit), distinct per write within a session.
pub fn next_seq(counter: &mut u16) -> u32 {
    *counter = counter.wrapping_add(1);
    *counter as u32
}

// ---------------------------------------------------------------- pointer

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PField {
    Sensitivity,
    MinFactor,
    MaxFactor,
    SpeedThreshold,
    SpeedMax,
    YBoost,
    XyMul,
    XyDiv,
    ScrollMul,
    ScrollDiv,
    LowGain,
    HighGain,
    MidSpeed,
    RampWidth,
    Smoothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PGroup {
    /// The standard (older) acceleration.
    Accel,
    /// The smooth curve (protocol 2).
    Smooth,
    Cursor,
    Scroll,
}

pub const CURVE_STANDARD: i32 = pb::PointerCurve::Standard as i32;
pub const CURVE_SMOOTH: i32 = pb::PointerCurve::Smooth as i32;

pub fn curve_label(curve: i32) -> &'static str {
    match curve {
        CURVE_SMOOTH => "滑らか",
        CURVE_STANDARD => "従来",
        _ => "?",
    }
}

/// The ramp width that matches `mid_speed` (the widest ramp the curve allows), kept inside the advertised range.
pub fn soften_ramp(mid_speed: u32, ci: &pb::PointerCurveInfo) -> u32 {
    let r = ci.ramp_width.unwrap_or_default();
    (mid_speed as i32).clamp(r.min, r.max.max(r.min)).max(0) as u32
}

/// Whether the firmware supports `curve` (bit `1 << curve` of `PointerCurveInfo.curves`).
pub fn curve_supported(info: &pb::PointerCurveInfo, curve: i32) -> bool {
    (0..32).contains(&curve) && info.curves & (1 << curve) != 0
}

#[derive(Clone, Debug, PartialEq)]
pub struct PSpec {
    pub field: PField,
    pub group: PGroup,
    pub label: &'static str,
    pub help: &'static str,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    /// ×1000 factor: shown with a "×" reading next to the raw value.
    pub factor: bool,
    /// The firmware's protobuf field number (for error text).
    pub field_no: u32,
}

pub fn pointer_specs(info: &pb::PointerInfo) -> Vec<PSpec> {
    let r = |range: &Option<pb::Range>| {
        let r = range.unwrap_or_default();
        (r.min, r.max.max(r.min))
    };
    let mut out = Vec::new();
    let mut add = |field, group, label, help, range: &Option<pb::Range>, step, factor, field_no| {
        let (min, max) = r(range);
        out.push(PSpec { field, group, label, help, min, max, step, factor, field_no });
    };
    if info.accel {
        add(PField::Sensitivity, PGroup::Accel, "感度", "加速の効き始めの強さ（×1000）", &info.sensitivity, 10, true, 1);
        add(PField::MinFactor, PGroup::Accel, "最小倍率", "遅い動きの倍率（×1000）。1000 未満にしても 1.0 倍より遅くはなりません", &info.min_factor, 10, true, 2);
        add(PField::MaxFactor, PGroup::Accel, "最大倍率", "速い動きの倍率の上限（×1000）。最小倍率以上にします", &info.max_factor, 50, true, 3);
        add(PField::SpeedThreshold, PGroup::Accel, "加速開始速度", "この速さを超えると加速が始まります。加速最大速度より小さくします", &info.speed_threshold, 10, false, 4);
        add(PField::SpeedMax, PGroup::Accel, "加速最大速度", "この速さで倍率が最大になります", &info.speed_max, 50, false, 5);
        add(PField::YBoost, PGroup::Accel, "Y方向ブースト", "縦方向の増幅（×1000）", &info.y_boost, info.y_boost_step.max(1) as i32, true, 6);
    }
    if info.xy_scale {
        add(PField::XyMul, PGroup::Cursor, "分子", "カーソル倍率 = 分子 ÷ 分母", &info.xy_mul, 1, false, 7);
        add(PField::XyDiv, PGroup::Cursor, "分母", "", &info.xy_div, 1, false, 8);
    }
    if info.scroll_scale {
        add(PField::ScrollMul, PGroup::Scroll, "分子", "スクロール倍率 = 分子 ÷ 分母", &info.scroll_mul, 1, false, 9);
        add(PField::ScrollDiv, PGroup::Scroll, "分母", "", &info.scroll_div, 1, false, 10);
    }
    out
}

/// The smooth-curve controls, with the ranges from `get_pointer_curve_info`.
pub fn curve_specs(ci: &pb::PointerCurveInfo) -> Vec<PSpec> {
    let r = |range: &Option<pb::Range>| {
        let r = range.unwrap_or_default();
        (r.min, r.max.max(r.min))
    };
    let mut out = Vec::new();
    let mut add = |field, label, help, range: &Option<pb::Range>, step, factor, field_no| {
        let (min, max) = r(range);
        out.push(PSpec { field, group: PGroup::Smooth, label, help, min, max, step, factor, field_no });
    };
    add(PField::LowGain, "ゆっくりの速さ", "指をゆっくり動かすときの倍率（×1000）", &ci.low_gain, 10, true, 12);
    add(PField::HighGain, "最大の速さ", "指を速く動かすときの倍率（×1000）。ゆっくりの速さ以上にします", &ci.high_gain, 50, true, 13);
    add(PField::MidSpeed, "加速が効き始める中心", "この速さを中心に倍率が上がります（1報告あたりの移動量）", &ci.mid_speed, 1, false, 14);
    add(PField::RampWidth, "立ち上がりのゆるやかさ", "大きいほど、倍率がゆっくり上がります。中心以下にします", &ci.ramp_width, 1, false, 15);
    add(PField::Smoothing, "なめらかさ", "大きいほど、動きが滑らかになります（その分わずかに遅れます）", &ci.smoothing, 1, false, 16);
    out
}

/// Every control the screen may need (the standard ones plus, on protocol 2, the smooth ones).
pub fn all_specs(info: &pb::PointerInfo, ci: Option<&pb::PointerCurveInfo>) -> Vec<PSpec> {
    let mut out = pointer_specs(info);
    if let Some(ci) = ci {
        out.extend(curve_specs(ci));
    }
    out
}

/// The controls that count for `curve`: the standard acceleration only for STANDARD, the smooth ones only for SMOOTH.
/// Without curve info (protocol 1) the standard acceleration is the only one.
pub fn active_specs(info: &pb::PointerInfo, ci: Option<&pb::PointerCurveInfo>, curve: i32) -> Vec<PSpec> {
    all_specs(info, ci)
        .into_iter()
        .filter(|s| match s.group {
            PGroup::Accel => ci.is_none() || curve == CURVE_STANDARD,
            PGroup::Smooth => curve == CURVE_SMOOTH,
            _ => true,
        })
        .collect()
}

pub fn pget(p: &pb::PointerParams, f: PField) -> u32 {
    match f {
        PField::LowGain => p.low_gain,
        PField::HighGain => p.high_gain,
        PField::MidSpeed => p.mid_speed,
        PField::RampWidth => p.ramp_width,
        PField::Smoothing => p.smoothing,
        PField::Sensitivity => p.sensitivity,
        PField::MinFactor => p.min_factor,
        PField::MaxFactor => p.max_factor,
        PField::SpeedThreshold => p.speed_threshold,
        PField::SpeedMax => p.speed_max,
        PField::YBoost => p.y_boost,
        PField::XyMul => p.xy_mul,
        PField::XyDiv => p.xy_div,
        PField::ScrollMul => p.scroll_mul,
        PField::ScrollDiv => p.scroll_div,
    }
}

pub fn pset(p: &mut pb::PointerParams, f: PField, v: u32) {
    match f {
        PField::LowGain => p.low_gain = v,
        PField::HighGain => p.high_gain = v,
        PField::MidSpeed => p.mid_speed = v,
        PField::RampWidth => p.ramp_width = v,
        PField::Smoothing => p.smoothing = v,
        PField::Sensitivity => p.sensitivity = v,
        PField::MinFactor => p.min_factor = v,
        PField::MaxFactor => p.max_factor = v,
        PField::SpeedThreshold => p.speed_threshold = v,
        PField::SpeedMax => p.speed_max = v,
        PField::YBoost => p.y_boost = v,
        PField::XyMul => p.xy_mul = v,
        PField::XyDiv => p.xy_div = v,
        PField::ScrollMul => p.scroll_mul = v,
        PField::ScrollDiv => p.scroll_div = v,
    }
}

/// Rounds to the spec's step (from its minimum) and keeps the value inside the advertised range.
pub fn snap(spec: &PSpec, value: f64) -> u32 {
    let step = spec.step.max(1) as f64;
    let steps = ((value - spec.min as f64) / step).round();
    (spec.min as f64 + steps * step).clamp(spec.min as f64, spec.max as f64) as u32
}

/// Out-of-range values and the cross conditions for the active curve: standard — min ≤ max factor, threshold < max
/// speed; smooth — low ≤ high gain, ramp width ≤ mid speed. Also a curve the firmware does not support.
pub fn validate_pointer(params: &pb::PointerParams, info: &pb::PointerInfo, ci: Option<&pb::PointerCurveInfo>) -> Vec<(PField, String)> {
    let mut problems = Vec::new();
    let active = active_specs(info, ci, params.curve);
    for spec in &active {
        let v = pget(params, spec.field) as i32;
        if v < spec.min || v > spec.max {
            problems.push((spec.field, format!("{}は {}〜{} にしてください", spec.label_with_group(), spec.min, spec.max)));
        }
    }
    if let Some(ci) = ci
        && !curve_supported(ci, params.curve)
    {
        problems.push((PField::LowGain, format!("このファームは「{}」の方式に対応していません", curve_label(params.curve))));
    }
    let advertised = |f: PField| active.iter().any(|s| s.field == f);
    if advertised(PField::MinFactor) && params.min_factor > params.max_factor {
        problems.push((PField::MinFactor, "最小倍率は最大倍率以下にしてください".to_string()));
    }
    if advertised(PField::SpeedThreshold) && params.speed_threshold >= params.speed_max {
        problems.push((PField::SpeedThreshold, "加速開始速度は加速最大速度より小さくしてください".to_string()));
    }
    if advertised(PField::LowGain) && params.low_gain > params.high_gain {
        problems.push((PField::HighGain, "最大の速さは、ゆっくりの速さ以上にしてください".to_string()));
    }
    if advertised(PField::MidSpeed) && params.ramp_width > params.mid_speed {
        problems.push((PField::RampWidth, "立ち上がりのゆるやかさは、加速が効き始める中心以下にしてください".to_string()));
    }
    problems
}

/// What goes on the wire. `set_pointer` replaces everything, and a request without a curve means STANDARD, so on
/// protocol 2 the current values (curve and the new items included) are always sent whole; the caller edits a copy of
/// the values read from the keyboard. Protocol 1 firmware does not know these fields, so they are cleared.
pub fn params_for_send(edit: &pb::PointerParams, protocol_version: u32) -> pb::PointerParams {
    let mut params = edit.clone();
    if protocol_version < 2 {
        params.curve = 0;
        params.low_gain = 0;
        params.high_gain = 0;
        params.mid_speed = 0;
        params.ramp_width = 0;
        params.smoothing = 0;
    }
    params
}

impl PSpec {
    pub fn label_with_group(&self) -> String {
        match self.group {
            PGroup::Accel => self.label.to_string(),
            PGroup::Smooth => self.label.to_string(),
            PGroup::Cursor => format!("カーソル倍率の{}", self.label),
            PGroup::Scroll => format!("スクロール倍率の{}", self.label),
        }
    }
}

/// "0.75倍" for a ×1000 factor.
pub fn factor_text(v: u32) -> String {
    format!("{:.2}倍", v as f32 / 1000.0)
}

/// "3/4 = 0.75倍"
pub fn ratio_text(mul: u32, div: u32) -> String {
    if div == 0 { format!("{mul}/0") } else { format!("{mul}/{div} = {:.2}倍", mul as f32 / div as f32) }
}

pub const POINTER_ACTIVITY_CURSOR: u32 = pb::PointerActivity::CursorChain as u32;
pub const POINTER_ACTIVITY_SCROLL: u32 = pb::PointerActivity::ScrollChain as u32;

/// A note on the touchpad screen. `warn` notes assert something; the others only say it is not known yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerNotice {
    pub warn: bool,
    pub text: String,
}

/// Notes from the diagnostic `activity` bits ("has the scaler processed movement since boot").
///
/// Zero right after loading is normal (the pad was not touched yet), so it never asserts anything by itself: the
/// "acceleration is not used" warning needs `rechecked` — the user pressed 動作を再確認 (a fresh `get_pointer`)
/// after moving the pad — and the cursor bit still zero.
pub fn pointer_notices(pointer: &pb::Pointer, rechecked: bool) -> Vec<PointerNotice> {
    let mut notes = Vec::new();
    if pointer.activity & POINTER_ACTIVITY_CURSOR == 0 {
        notes.push(if rechecked {
            PointerNotice {
                warn: true,
                text: "現在の構成では加速は使われていません。トラックパッドを動かしたあとに再確認しても、カーソル側の処理が一度も動いていません（加速とカーソル倍率は効きません）".to_string(),
            }
        } else {
            PointerNotice {
                warn: false,
                text: "加速が効いているか、まだ動作が確認できていません。トラックパッドを動かしてから「動作を再確認」を押すと判定できます".to_string(),
            }
        });
    }
    if pointer.activity & POINTER_ACTIVITY_SCROLL == 0 {
        notes.push(PointerNotice { warn: false, text: "スクロール側の処理は、起動後まだ動作が確認できていません（スクロールレイヤーでトラックパッドを動かしてから再確認すると判定できます）".to_string() });
    }
    notes
}

/// Whether the two parameter sets differ on a field the firmware advertises.
pub fn pointer_changed(a: &pb::PointerParams, b: &pb::PointerParams, info: &pb::PointerInfo, ci: Option<&pb::PointerCurveInfo>) -> bool {
    (ci.is_some() && a.curve != b.curve) || active_specs(info, ci, a.curve).iter().any(|s| pget(a, s.field) != pget(b, s.field))
}

// ---------------------------------------------------------------- touch gestures (tap, rim scroll)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GField {
    TapMs,
    TapMove,
    RimWidth,
    RimStartDeg,
    RimSteps,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GSpec {
    pub field: GField,
    /// True for the rim items (disabled without rim support).
    pub rim: bool,
    pub label: &'static str,
    pub help: &'static str,
    pub unit: &'static str,
    pub min: i32,
    pub max: i32,
    pub field_no: u32,
}

/// The numeric items with the ranges the firmware reported. A range the firmware did not report (the gesture is not
/// built) falls back to a single value, so the control exists but the screen disables it.
pub fn gesture_specs(info: &pb::TouchGestureInfo) -> Vec<GSpec> {
    let r = |range: &Option<pb::Range>| {
        let r = range.unwrap_or_default();
        (r.min, r.max.max(r.min))
    };
    let mut out = Vec::new();
    let mut add = |field, rim, label, help, unit, range: &Option<pb::Range>, field_no| {
        let (min, max) = r(range);
        out.push(GSpec { field, rim, label, help, unit, min, max, field_no });
    };
    add(GField::TapMs, false, "タップ判定時間", "この時間以内に指を離すとタップ（クリック）と見なします", "ms", &info.tap_ms, 2);
    add(GField::TapMove, false, "タップ中の移動許容量", "タップ中にこれ以上動くと、タップではなく移動として扱います（センサーの値）", "", &info.tap_move, 3);
    add(GField::RimWidth, true, "外周の幅", "パッドの半径に対する、外周の帯の幅です。この帯から触り始めると外周スクロールになります", "%", &info.rim_width, 5);
    add(GField::RimStartDeg, true, "回し始めの角度", "外周をなぞって、この角度だけ回すとスクロールが始まります", "°", &info.rim_start_deg, 6);
    add(GField::RimSteps, true, "スクロール1回あたりの角度刻み", "90°回したときのスクロール回数です。大きいほど細かく動きます", "回/90°", &info.rim_steps, 7);
    out
}

pub fn gget(p: &pb::TouchGestureParams, f: GField) -> u32 {
    match f {
        GField::TapMs => p.tap_ms,
        GField::TapMove => p.tap_move,
        GField::RimWidth => p.rim_width,
        GField::RimStartDeg => p.rim_start_deg,
        GField::RimSteps => p.rim_steps,
    }
}

pub fn gset(p: &mut pb::TouchGestureParams, f: GField, v: u32) {
    match f {
        GField::TapMs => p.tap_ms = v,
        GField::TapMove => p.tap_move = v,
        GField::RimWidth => p.rim_width = v,
        GField::RimStartDeg => p.rim_start_deg = v,
        GField::RimSteps => p.rim_steps = v,
    }
}

/// Range problems. Tap items are checked when tap is built, rim items when rim is built; turning rim on without
/// rim support is a problem of its own (the keyboard would answer NOT_SUPPORTED).
pub fn validate_gesture(params: &pb::TouchGestureParams, info: &pb::TouchGestureInfo) -> Vec<(GField, String)> {
    let mut problems = Vec::new();
    for spec in gesture_specs(info) {
        let built = if spec.rim { info.rim } else { info.tap };
        let v = gget(params, spec.field) as i32;
        if built && (v < spec.min || v > spec.max) {
            problems.push((spec.field, format!("{}は {}〜{} にしてください", spec.label, spec.min, spec.max)));
        }
    }
    if params.rim && !info.rim {
        problems.push((GField::RimWidth, "このファームには外周スクロールが入っていません".to_string()));
    }
    problems
}

/// What goes on the wire: the whole edit copy (set is a full replace). Without rim support the rim switch is forced
/// off (the firmware refuses `rim = true` then); the other rim values stay as read.
pub fn gesture_for_send(edit: &pb::TouchGestureParams, info: &pb::TouchGestureInfo) -> pb::TouchGestureParams {
    let mut params = edit.clone();
    if !info.rim {
        params.rim = false;
    }
    if !info.tap {
        params.tap = false;
    }
    params
}

pub fn gesture_changed(a: &pb::TouchGestureParams, b: &pb::TouchGestureParams) -> bool {
    a != b
}

/// The note about rim scroll's auxiliary coordinates: only when rim scroll is on and built but the latest touch did
/// not carry them (the right half's firmware stage 1). `None` otherwise — including right after loading with no touch.
pub fn rim_notice(g: &pb::TouchGestures, info: &pb::TouchGestureInfo) -> Option<&'static str> {
    let rim_on = g.current.as_ref().is_some_and(|c| c.rim);
    (info.rim && rim_on && !g.rim_samples_seen).then_some("補助座標が届いていません。右側のファーム（段1）を確認してください（タッチパッドを触ってから「再確認」で判定できます）")
}

// ---------------------------------------------------------------- curve graph

/// Gain (×1, not ×1000) of the smooth curve at finger speed `v`:
/// t = clamp((v − (mid − ramp)) / (2·ramp), 0, 1), gain = low + (high − low)·t²(3 − 2t).
pub fn smooth_gain(p: &pb::PointerParams, v: f32) -> f32 {
    let (low, high) = (p.low_gain as f32, p.high_gain as f32);
    let (mid, ramp) = (p.mid_speed as f32, p.ramp_width as f32);
    let t = if ramp <= 0.0 { if v >= mid { 1.0 } else { 0.0 } } else { ((v - (mid - ramp)) / (2.0 * ramp)).clamp(0.0, 1.0) };
    (low + (high - low) * t * t * (3.0 - 2.0 * t)) / 1000.0
}

/// A curve as points (speed, gain ×1): the smooth curve sampled, the standard one as a polyline
/// (min factor up to the threshold, rising to the max factor at the maximum speed, flat after).
pub fn curve_points(p: &pb::PointerParams, xmax: f32, samples: usize) -> Vec<(f32, f32)> {
    if p.curve == CURVE_SMOOTH {
        let n = samples.max(2);
        return (0..=n).map(|i| {
            let v = xmax * i as f32 / n as f32;
            (v, smooth_gain(p, v))
        }).collect();
    }
    let (min, max) = (p.min_factor as f32 / 1000.0, p.max_factor as f32 / 1000.0);
    let (lo, hi) = (p.speed_threshold as f32, p.speed_max as f32);
    vec![(0.0, min), (lo.min(xmax), min), (hi.min(xmax), if hi <= xmax { max } else { min + (max - min) * (xmax - lo) / (hi - lo).max(1.0) }), (xmax, if hi <= xmax { max } else { min + (max - min) * (xmax - lo) / (hi - lo).max(1.0) })]
}

/// Axis ends that fit every given curve (all of the same kind): (max speed, max gain).
pub fn curve_extent(curves: &[&pb::PointerParams]) -> (f32, f32) {
    let mut x = 10.0_f32;
    let mut y = 1.0_f32;
    for p in curves {
        if p.curve == CURVE_SMOOTH {
            x = x.max((p.mid_speed + p.ramp_width) as f32 * 1.4);
            y = y.max(p.high_gain.max(p.low_gain) as f32 / 1000.0);
        } else {
            x = x.max(p.speed_max as f32 * 1.2);
            y = y.max(p.max_factor.max(p.min_factor) as f32 / 1000.0);
        }
    }
    (x, y * 1.15)
}

// ---------------------------------------------------------------- demo data

/// Extension data shaped like the Toucan firmware reports it, for `--demo` (no Bluetooth).
pub fn demo_ext(catalog: &crate::model::Catalog) -> ExtData {
    use pb::ComboFlag as F;
    let binding = |role: zmk_studio_api::BehaviorRole, p1: u32, p2: u32| pb::Binding {
        behavior_id: catalog.by_role(role).map(|b| b.id as u32).unwrap_or(0),
        param1: p1,
        param2: p2,
    };
    let kp = |expr: &str| binding(zmk_studio_api::BehaviorRole::KeyPress, crate::demo::usage_of(expr), 0);
    let layers = crate::demo::layers();
    let lid = |name: &str| layers.iter().find(|(_, n)| n == name).map(|(i, _)| *i).unwrap_or(0);
    let dt = |slot: u32, positions: &[u32], binding: pb::Binding, mask: u32, extra: u32| pb::Combo {
        slot,
        positions: positions.to_vec(),
        binding: Some(binding),
        timeout_ms: 50,
        require_prior_idle_ms: -1,
        layer_mask: mask,
        slow_release: false,
        flags: F::FromDt as u32 | extra,
    };
    let sl = |name: &str| binding(zmk_studio_api::BehaviorRole::StickyLayer, lid(name), 0);
    let mut combos = vec![
        dt(0, &[16, 37], kp("LG(SPACE)"), 0, 0),
        dt(1, &[19, 40], kp("LA(SPACE)"), 0, 0),
        dt(2, &[3, 2], kp("LANG2"), 0, 0),
        dt(3, &[8, 9], kp("LANG1"), 0, 0),
        dt(4, &[0, 1], binding(zmk_studio_api::BehaviorRole::ToLayer, lid("BASE"), 0), 0, 0),
        dt(5, &[0, 1, 10, 11], binding(zmk_studio_api::BehaviorRole::StudioUnlock, 0, 0), 0, F::Protected as u32),
        // `to-qwerty` was deleted by the user: no positions, DELETED.
        pb::Combo { positions: vec![], flags: F::FromDt as u32 | F::Modified as u32 | F::Deleted as u32 | F::Unsaved as u32, ..dt(6, &[], binding(zmk_studio_api::BehaviorRole::ToLayer, lid("QWRT"), 0), 0, 0) },
        dt(7, &[6, 18], sl("APLF"), 1 << lid("APL"), 0),
        dt(8, &[5, 29], sl("APLF"), 1 << lid("APL"), 0),
        dt(9, &[30, 31], sl("APLF"), 1 << lid("APL"), 0),
        dt(10, &[6, 18], sl("CTLF"), 1 << lid("CTRL"), 0),
        dt(11, &[31, 33], sl("CTLF"), 1 << lid("CTRL"), 0),
    ];
    // A combo added in this session (not saved).
    combos.push(pb::Combo {
        slot: 12,
        positions: vec![13, 14, 15],
        binding: Some(kp("ESCAPE")),
        timeout_ms: 60,
        require_prior_idle_ms: 150,
        layer_mask: 0,
        slow_release: true,
        flags: F::Modified as u32 | F::Unsaved as u32,
    });
    let step = |action: pb::MacroAction, expr: &str, wait: u32, tap: u32| pb::MacroStep { action: action as i32, binding: Some(kp(expr)), wait_ms: wait, tap_ms: tap };
    use pb::MacroAction as A;
    let shot = vec![step(A::Press, "LEFT_COMMAND", 10, 0), step(A::Press, "LEFT_SHIFT", 10, 0), step(A::Tap, "NUMBER_4", 30, 30), step(A::Release, "LEFT_SHIFT", 10, 0), step(A::Release, "LEFT_COMMAND", 0, 0)];
    let thanks: Vec<_> = ["T", "H", "A", "N", "K", "S", "ENTER"].iter().map(|k| step(A::Tap, k, 20, 30)).collect();
    let summaries = (0..8u32)
        .map(|slot| {
            let steps = match slot {
                0 => &shot,
                1 => &thanks,
                _ => &Vec::new(),
            };
            pb::MacroSummary { slot, steps: steps.len() as u32, queue_items: queue_items(steps), unsaved: slot == 1 }
        })
        .collect();
    let mut macro_steps = HashMap::new();
    macro_steps.insert(0, shot);
    macro_steps.insert(1, thanks);
    let info = pb::Info {
        protocol_version: 3,
        features: FEATURE_COMBO | FEATURE_MACRO | FEATURE_POINTER | FEATURE_GESTURE,
        combo: Some(pb::ComboInfo { slots: 32, max_keys: 6, key_positions: 42, page_size: 3, layers: 10, timeout_ms: Some(pb::Range { min: 1, max: 2000 }), prior_idle_ms: Some(pb::Range { min: 0, max: 2000 }) }),
        r#macro: Some(pb::MacroInfo {
            slots: 8,
            max_steps: 32,
            chunk_steps: 6,
            max_queue_items: 60,
            wait_ms: Some(pb::Range { min: 0, max: 1000 }),
            tap_ms: Some(pb::Range { min: 0, max: 500 }),
            behavior_id: catalog.rtm.map(|id| id as u32).unwrap_or(0),
        }),
        pointer: Some(pb::PointerInfo {
            accel: true,
            xy_scale: true,
            scroll_scale: true,
            sensitivity: Some(pb::Range { min: 300, max: 1000 }),
            min_factor: Some(pb::Range { min: 200, max: 1500 }),
            max_factor: Some(pb::Range { min: 1000, max: 3000 }),
            speed_threshold: Some(pb::Range { min: 100, max: 2000 }),
            speed_max: Some(pb::Range { min: 1000, max: 8000 }),
            y_boost: Some(pb::Range { min: 1000, max: 3000 }),
            y_boost_step: 10,
            xy_mul: Some(pb::Range { min: 1, max: 8 }),
            xy_div: Some(pb::Range { min: 1, max: 8 }),
            scroll_mul: Some(pb::Range { min: 1, max: 4 }),
            scroll_div: Some(pb::Range { min: 1, max: 16 }),
        }),
    };
    // Protocol 2 demo: the smooth curve is active; the standard values stay as the inactive curve's memory.
    let saved = pb::PointerParams {
        sensitivity: 600, min_factor: 900, max_factor: 3000, speed_threshold: 500, speed_max: 2400, y_boost: 1000, xy_mul: 3, xy_div: 4, scroll_mul: 1, scroll_div: 1,
        curve: CURVE_SMOOTH, low_gain: 900, high_gain: 2200, mid_speed: 30, ramp_width: 30, smoothing: 4,
    };
    let current = pb::PointerParams { high_gain: 2500, ..saved.clone() };
    ExtData {
        info,
        unsaved: FEATURE_COMBO | FEATURE_MACRO | FEATURE_POINTER | FEATURE_GESTURE,
        combos,
        macros: summaries,
        macro_steps,
        gesture_info: Some(pb::TouchGestureInfo {
            tap: true,
            rim: true,
            tap_ms: Some(pb::Range { min: 60, max: 350 }),
            tap_move: Some(pb::Range { min: 0, max: 255 }),
            rim_width: Some(pb::Range { min: 5, max: 40 }),
            rim_start_deg: Some(pb::Range { min: 5, max: 90 }),
            rim_steps: Some(pb::Range { min: 1, max: 32 }),
            switch_behavior_id: 27,
        }),
        gesture: Some(pb::TouchGestures {
            current: Some(pb::TouchGestureParams { tap: true, tap_ms: 180, tap_move: 8, rim: true, rim_width: 20, rim_start_deg: 15, rim_steps: 6, rim_reverse: false }),
            saved: Some(pb::TouchGestureParams { tap: false, tap_ms: 150, tap_move: 8, rim: false, rim_width: 20, rim_start_deg: 15, rim_steps: 6, rim_reverse: false }),
            unsaved: true,
            rim_samples_seen: true,
        }),
        pointer: Some(pb::Pointer { current: Some(current), saved: Some(saved), unsaved: true, activity: POINTER_ACTIVITY_SCROLL }),
        curve_info: Some(pb::PointerCurveInfo {
            curves: (1 << CURVE_STANDARD) | (1 << CURVE_SMOOTH),
            low_gain: Some(pb::Range { min: 200, max: 2000 }),
            high_gain: Some(pb::Range { min: 1000, max: 6000 }),
            mid_speed: Some(pb::Range { min: 1, max: 100 }),
            ramp_width: Some(pb::Range { min: 1, max: 100 }),
            smoothing: Some(pb::Range { min: 1, max: 16 }),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn combo_info() -> pb::ComboInfo {
        demo_ext(&demo::catalog()).info.combo.unwrap()
    }

    fn data() -> ExtData {
        demo_ext(&demo::catalog())
    }

    #[test]
    fn combo_flags_become_status_tags() {
        let d = data();
        let tags = |slot: u32| combo_tags(d.combos.iter().find(|c| c.slot == slot).unwrap()).iter().map(|t| t.0).collect::<Vec<_>>();
        assert_eq!(tags(0), vec!["DT由来"]);
        assert_eq!(tags(5), vec!["保護", "DT由来"]);
        assert_eq!(tags(6), vec!["DT由来", "変更済み", "未保存", "削除済み"]);
        assert_eq!(tags(12), vec!["変更済み", "未保存"]);
    }

    #[test]
    fn layer_masks_read_as_names() {
        let layers = demo::layers();
        assert_eq!(layer_mask_text(0, &layers), "全レイヤー");
        assert_eq!(layer_mask_text(1 << 4, &layers), "APL");
        assert_eq!(layer_mask_text((1 << 4) | (1 << 5), &layers), "APL・CTRL");
        assert_eq!(layer_mask_with(0, 3, true), 8);
        assert_eq!(layer_mask_with(8, 3, false), 0);
    }

    #[test]
    fn the_real_unlock_combo_is_listed_as_protected() {
        let d = data();
        let unlock = d.combos.iter().find(|c| has_flag(c, pb::ComboFlag::Protected)).unwrap();
        assert_eq!(unlock.positions, vec![0, 1, 10, 11]);
    }

    #[test]
    fn new_combos_use_a_free_slot_and_start_from_dt_defaults() {
        let d = data();
        assert_eq!(d.free_combo_slot(), Some(13));
        let edit = ComboEdit::new(13, &combo_info());
        assert_eq!((edit.timeout_ms, edit.prior_idle_ms, edit.layer_mask), (50, -1, 0));
        assert!(edit.to_combo().is_none(), "no binding yet");
    }

    #[test]
    fn upsert_adds_replaces_and_drops_unused_slots() {
        let mut d = data();
        let before = d.combos.len();
        let mut c = d.combos[0].clone();
        c.timeout_ms = 80;
        d.upsert_combo(c);
        assert_eq!((d.combos.len(), d.combos[0].timeout_ms), (before, 80));
        // Deleting a user-added combo frees the slot (empty positions, not DT-deleted).
        d.upsert_combo(pb::Combo { slot: 12, ..Default::default() });
        assert_eq!(d.combos.len(), before - 1);
        assert_eq!(d.free_combo_slot(), Some(12));
        // A DT combo deleted by the user stays listed as DELETED.
        d.upsert_combo(pb::Combo { slot: 1, flags: pb::ComboFlag::FromDt as u32 | pb::ComboFlag::Deleted as u32, ..Default::default() });
        assert!(d.combos.iter().any(|c| c.slot == 1 && has_flag(c, pb::ComboFlag::Deleted)));
    }

    #[test]
    fn positions_toggle_within_the_key_limit_and_stay_sorted() {
        let mut e = ComboEdit::new(13, &combo_info());
        for p in [20, 4, 11] {
            e.toggle_position(p, 6).unwrap();
        }
        assert_eq!(e.positions, vec![4, 11, 20]);
        e.toggle_position(11, 6).unwrap();
        assert_eq!(e.positions, vec![4, 20]);
        for p in [1, 2, 3, 5] {
            e.toggle_position(p, 6).unwrap();
        }
        assert!(e.toggle_position(40, 6).unwrap_err().contains("最大 6"));
    }

    #[test]
    fn combo_validation_matches_the_advertised_ranges() {
        let d = data();
        let info = combo_info();
        let mut e = ComboEdit::new(13, &info);
        let problems = validate_combo(&e, &info, &d.combos);
        assert!(problems.iter().any(|p| p.contains("2個以上")) && problems.iter().any(|p| p.contains("割り当て")));
        e.positions = vec![5, 6];
        e.binding = Some(pb::Binding { behavior_id: 1, param1: 4, param2: 0 });
        assert!(validate_combo(&e, &info, &d.combos).is_empty());
        e.timeout_ms = 5000;
        e.prior_idle_ms = 5000;
        e.positions = vec![5, 99];
        let p = validate_combo(&e, &info, &d.combos);
        assert!(p.iter().any(|x| x.contains("タイムアウト")) && p.iter().any(|x| x.contains("前の入力")) && p.iter().any(|x| x.contains("範囲外")));
        e.prior_idle_ms = -1;
        e.timeout_ms = 50;
        e.layer_mask = 1 << 12;
        assert!(validate_combo(&e, &info, &d.combos).iter().any(|x| x.contains("存在しないレイヤー")));
    }

    #[test]
    fn a_duplicate_key_set_is_caught_only_on_overlapping_layers() {
        let d = data();
        let info = combo_info();
        // Slot 7 is [6, 18] on APL only; slot 10 is the same keys on CTRL only.
        let mut e = ComboEdit::new(13, &info);
        e.positions = vec![18, 6];
        e.binding = Some(pb::Binding { behavior_id: 1, param1: 4, param2: 0 });
        e.layer_mask = 1 << 3; // NAV: overlaps neither
        assert!(validate_combo(&e, &info, &d.combos).is_empty());
        e.layer_mask = 1 << 4; // APL
        assert!(validate_combo(&e, &info, &d.combos).iter().any(|x| x.contains("スロット 7")));
        e.layer_mask = 0; // all layers overlap everything
        assert!(validate_combo(&e, &info, &d.combos).iter().any(|x| x.contains("すでにあります")));
        // Editing an existing combo does not collide with itself; a DT-deleted slot is ignored.
        let own = ComboEdit::from_combo(d.combos.iter().find(|c| c.slot == 7).unwrap());
        assert!(validate_combo(&own, &info, &d.combos).is_empty());
    }

    #[test]
    fn unchanged_combos_are_not_saved_again() {
        let d = data();
        let original = d.combos[1].clone();
        let mut e = ComboEdit::from_combo(&original);
        assert!(!combo_changed(&e, Some(&original)));
        e.timeout_ms += 10;
        assert!(combo_changed(&e, Some(&original)));
        assert!(combo_changed(&ComboEdit::new(13, &combo_info()), None));
    }

    #[test]
    fn macro_queue_counts_taps_twice_and_pauses_not_at_all() {
        let d = data();
        let steps = &d.macro_steps[&0];
        // press, press, tap, release, release = 1 + 1 + 2 + 1 + 1
        assert_eq!(queue_items(steps), 6);
        let mut with_pause = steps.clone();
        with_pause.push(pb::MacroStep { action: pb::MacroAction::PauseForRelease as i32, ..Default::default() });
        assert_eq!(queue_items(&with_pause), 6);
        assert_eq!(d.macros[1].queue_items, 14);
    }

    #[test]
    fn macro_validation_checks_limits_ranges_bindings_and_self_reference() {
        let d = data();
        let info = d.info.r#macro.clone().unwrap();
        assert!(validate_macro(&d.macro_steps[&0], &info).is_empty());
        let good = d.macro_steps[&0][0].clone();
        let too_many = vec![good.clone(); 33];
        assert!(validate_macro(&too_many, &info).iter().any(|p| p.contains("最大 32")));
        let queue_heavy = vec![pb::MacroStep { action: pb::MacroAction::Tap as i32, ..good.clone() }; 31];
        assert!(validate_macro(&queue_heavy, &info).iter().any(|p| p.contains("動作数")));
        let mut bad = good.clone();
        bad.wait_ms = 5000;
        bad.binding = None;
        let p = validate_macro(&[bad], &info);
        assert!(p.iter().any(|x| x.contains("手順 1: 割り当て")) && p.iter().any(|x| x.contains("待ち時間")));
        let rtm = pb::MacroStep { binding: Some(pb::Binding { behavior_id: info.behavior_id, param1: 0, param2: 0 }), ..good };
        assert!(validate_macro(&[rtm], &info).iter().any(|x| x.contains("&rtm")));
        // PAUSE_FOR_RELEASE needs no binding.
        let pause = pb::MacroStep { action: pb::MacroAction::PauseForRelease as i32, binding: None, wait_ms: 0, tap_ms: 0 };
        assert!(validate_macro(&[pause], &info).is_empty());
    }

    #[test]
    fn steps_move_insert_and_keep_their_order() {
        let mut steps: Vec<_> = (0..4).map(|i| pb::MacroStep { wait_ms: i, ..Default::default() }).collect();
        assert_eq!(move_step(&mut steps, 1, 1), Some(2));
        assert_eq!(steps.iter().map(|s| s.wait_ms).collect::<Vec<_>>(), vec![0, 2, 1, 3]);
        assert_eq!(move_step(&mut steps, 0, -1), None);
        assert_eq!(move_step(&mut steps, 3, 1), None);
        assert_eq!(insert_step(&mut steps, Some(0), pb::MacroStep { wait_ms: 9, ..Default::default() }), 1);
        assert_eq!(insert_step(&mut steps, None, pb::MacroStep { wait_ms: 8, ..Default::default() }), 5);
        assert_eq!(steps.iter().map(|s| s.wait_ms).collect::<Vec<_>>(), vec![0, 9, 2, 1, 3, 8]);
    }

    #[test]
    fn write_ids_stay_inside_the_firmware_limit() {
        let mut c = 65534;
        assert_eq!(next_seq(&mut c), 65535);
        assert_eq!(next_seq(&mut c), 0);
        assert_eq!(next_seq(&mut c), 1);
    }

    #[test]
    fn pointer_controls_follow_what_the_firmware_advertises() {
        let info = data().info.pointer.unwrap();
        let specs = pointer_specs(&info);
        assert_eq!(specs.len(), 10);
        let y = specs.iter().find(|s| s.field == PField::YBoost).unwrap();
        assert_eq!((y.min, y.max, y.step), (1000, 3000, 10));
        // Nothing adjustable: no controls.
        let none = pb::PointerInfo::default();
        assert!(pointer_specs(&none).is_empty());
        let only_scroll = pb::PointerInfo { scroll_scale: true, scroll_mul: Some(pb::Range { min: 1, max: 4 }), scroll_div: Some(pb::Range { min: 1, max: 16 }), ..Default::default() };
        assert_eq!(pointer_specs(&only_scroll).iter().map(|s| s.field).collect::<Vec<_>>(), vec![PField::ScrollMul, PField::ScrollDiv]);
    }

    #[test]
    fn slider_values_snap_to_the_step_inside_the_range() {
        let info = data().info.pointer.unwrap();
        let specs = pointer_specs(&info);
        let y = specs.iter().find(|s| s.field == PField::YBoost).unwrap();
        assert_eq!(snap(y, 1234.0), 1230);
        assert_eq!(snap(y, 99999.0), 3000);
        assert_eq!(snap(y, -5.0), 1000);
        let mul = specs.iter().find(|s| s.field == PField::XyMul).unwrap();
        assert_eq!(snap(mul, 3.4), 3);
    }

    #[test]
    fn pointer_validation_covers_ranges_and_cross_conditions() {
        let d = data();
        let info = d.info.pointer.clone().unwrap();
        let ok = d.pointer.as_ref().unwrap().current.clone().unwrap();
        assert!(validate_pointer(&ok, &info, None).is_empty());
        let mut p = ok.clone();
        p.sensitivity = 5000;
        assert!(validate_pointer(&p, &info, None).iter().any(|(f, m)| *f == PField::Sensitivity && m.contains("300〜1000")));
        let mut p = ok.clone();
        p.min_factor = 1500;
        p.max_factor = 1200;
        assert!(validate_pointer(&p, &info, None).iter().any(|(_, m)| m.contains("最大倍率以下")));
        let mut p = ok.clone();
        p.speed_threshold = 2000;
        p.speed_max = 1500;
        assert!(validate_pointer(&p, &info, None).iter().any(|(_, m)| m.contains("より小さく")));
        let mut p = ok;
        p.xy_div = 0;
        assert!(validate_pointer(&p, &info, None).iter().any(|(f, m)| *f == PField::XyDiv && m.contains("カーソル倍率の分母")));
    }

    #[test]
    fn unsaved_pointer_values_and_unused_acceleration_are_reported() {
        let d = data();
        let p = d.pointer.as_ref().unwrap();
        let info = d.info.pointer.as_ref().unwrap();
        assert!(p.unsaved);
        assert!(pointer_changed(p.current.as_ref().unwrap(), p.saved.as_ref().unwrap(), info, d.curve_info.as_ref()));
        // Right after loading, activity 0 is normal: only a soft note, never the "not used" claim.
        let before = pointer_notices(p, false);
        assert!(!before[0].warn && before[0].text.contains("まだ動作が確認できていません") && !before[0].text.contains("使われていません"));
        // Only a recheck that still reads 0 asserts it.
        let after = pointer_notices(p, true);
        assert!(after[0].warn && after[0].text.starts_with("現在の構成では加速は使われていません"));
        // Cursor chain running: no cursor note, with or without a recheck.
        let running = pb::Pointer { activity: POINTER_ACTIVITY_CURSOR, ..p.clone() };
        assert!(pointer_notices(&running, false).iter().all(|n| !n.text.contains("加速")));
        assert!(pointer_notices(&running, true).iter().all(|n| !n.warn));
        let all = pb::Pointer { activity: POINTER_ACTIVITY_CURSOR | POINTER_ACTIVITY_SCROLL, ..p.clone() };
        assert!(pointer_notices(&all, true).is_empty());
        assert_eq!(factor_text(750), "0.75倍");
        assert_eq!(ratio_text(3, 4), "3/4 = 0.75倍");
    }

    #[test]
    fn results_are_absorbed_without_re_reading() {
        let mut d = data();
        d.unsaved = 0;
        let mut c = d.combos[1].clone();
        c.timeout_ms = 90;
        assert!(d.absorb(ExtDone::Combo { combo: c, unsaved: FEATURE_COMBO }).is_none());
        assert_eq!((d.combos[1].timeout_ms, d.unsaved), (90, FEATURE_COMBO));
        let summaries = vec![pb::MacroSummary { slot: 3, steps: 1, queue_items: 2, unsaved: true }];
        let steps = vec![d.macro_steps[&0][0].clone()];
        d.absorb(ExtDone::MacroWritten { slot: 3, steps: steps.clone(), summaries: summaries.clone(), unsaved: FEATURE_COMBO | FEATURE_MACRO });
        assert_eq!((d.macros.clone(), d.macro_steps[&3].clone(), d.unsaved), (summaries, steps, 3));
        let pointer = pb::Pointer { unsaved: true, ..Default::default() };
        d.absorb(ExtDone::Pointer { pointer: pointer.clone(), unsaved: 7 });
        assert_eq!((d.pointer.clone(), d.unsaved), (Some(pointer), 7));
        assert_eq!(d.absorb(ExtDone::Rejected("だめ".into())).as_deref(), Some("だめ"));
        let fresh = ExtData { unsaved: 0, ..ExtData::default() };
        d.absorb(ExtDone::Reloaded(Box::new(fresh.clone())));
        assert_eq!(d, fresh);
    }

    #[test]
    fn commands_know_which_message_their_errors_belong_to() {
        use crate::rpc::Ctx;
        assert_eq!(ExtOp::DeleteCombo(1).ctx(), Ctx::Combo);
        assert_eq!(ExtOp::ClearMacro(1).ctx(), Ctx::Macro);
        assert_eq!(ExtOp::SetPointer(pb::PointerParams::default()).ctx(), Ctx::Pointer);
        assert_eq!(ExtOp::RefreshPointer.ctx(), Ctx::Pointer);
        assert_eq!(ExtOp::SaveFeature(1).ctx(), Ctx::Other);
    }

    #[test]
    fn the_toolbar_tag_names_what_is_unsaved() {
        assert_eq!(unsaved_label(false, 0), None);
        assert_eq!(unsaved_label(true, 0).as_deref(), Some("● 適用済み・未保存"));
        assert_eq!(unsaved_label(true, FEATURE_COMBO | FEATURE_MACRO).as_deref(), Some("● 未保存: キー・同時押し・マクロ"));
        assert_eq!(unsaved_label(false, FEATURE_POINTER).as_deref(), Some("● 未保存: タッチパッド"));
    }

    #[test]
    fn save_and_discard_dialogs_list_every_target() {
        assert!(save_summary(0, false, 0).is_empty());
        assert_eq!(save_summary(3, false, 0), vec!["キー割り当て: 下書き 3 件を適用して保存"]);
        assert_eq!(
            save_summary(2, true, FEATURE_COMBO | FEATURE_POINTER),
            vec!["キー割り当て: 下書き 2 件を適用し、適用済みの未保存の変更とあわせて保存", "同時押し: 未保存の変更を保存", "タッチパッド: 未保存の変更を保存"]
        );
        assert_eq!(save_summary(0, false, FEATURE_MACRO), vec!["マクロ: 未保存の変更を保存"]);
        assert_eq!(discard_summary(false, FEATURE_COMBO), vec!["同時押し: 未保存の変更を戻す"]);
        assert_eq!(discard_summary(true, 0), vec!["キー割り当て: 適用済みの未保存の変更を戻す（下書きは残ります）"]);
        assert!(discard_summary(false, 0).is_empty());
    }

    #[test]
    fn feature_bits_read_as_screen_names() {
        assert_eq!(feature_names(FEATURE_COMBO | FEATURE_POINTER), "同時押し・タッチパッド");
        assert_eq!(feature_names(0), "");
    }

    #[test]
    fn gesture_ranges_and_the_rim_notice_follow_the_firmware() {
        let d = data();
        let info = d.gesture_info().unwrap().clone();
        let mut g = d.gesture.clone().unwrap();
        let ok = g.current.clone().unwrap();
        assert!(validate_gesture(&ok, &info).is_empty());
        let mut p = ok.clone();
        p.tap_ms = 59;
        assert!(validate_gesture(&p, &info).iter().any(|(f, m)| *f == GField::TapMs && m.contains("60〜350")));
        p = ok.clone();
        p.rim_steps = 33;
        assert!(validate_gesture(&p, &info).iter().any(|(f, _)| *f == GField::RimSteps));
        p = ok.clone();
        p.rim_start_deg = 4;
        assert!(validate_gesture(&p, &info).iter().any(|(f, _)| *f == GField::RimStartDeg));
        // Without rim: the rim items are not range-checked, and rim on is a problem.
        let mut no_rim = info.clone();
        no_rim.rim = false;
        no_rim.rim_width = None;
        p = ok.clone();
        p.rim = false;
        p.rim_width = 0;
        assert!(validate_gesture(&p, &no_rim).is_empty());
        assert!(!validate_gesture(&ok, &no_rim).is_empty());
        assert!(!gesture_for_send(&ok, &no_rim).rim);
        // The aux-coordinates note: only for rim built + on + not seen.
        assert_eq!(rim_notice(&g, &info), None, "seen");
        g.rim_samples_seen = false;
        assert!(rim_notice(&g, &info).is_some_and(|t| t.contains("補助座標が届いていません")));
        assert_eq!(rim_notice(&g, &no_rim), None, "rim not built");
        g.current.as_mut().unwrap().rim = false;
        assert_eq!(rim_notice(&g, &info), None, "rim off");
        // The feature shows in the save / unsaved texts.
        assert!(feature_names(FEATURE_GESTURE).contains("外周"));
    }

    fn smooth() -> (pb::PointerParams, pb::PointerCurveInfo) {
        let d = data();
        (d.pointer.as_ref().unwrap().current.clone().unwrap(), d.curve_info.clone().unwrap())
    }

    #[test]
    fn the_demo_is_protocol_2_smooth_with_the_firmware_values() {
        let d = data();
        assert_eq!(d.info.protocol_version, 3);
        let (p, _) = smooth();
        assert_eq!((p.curve, p.low_gain, p.high_gain, p.mid_speed, p.ramp_width, p.smoothing), (CURVE_SMOOTH, 900, 2500, 30, 30, 4));
    }

    #[test]
    fn smooth_validation_uses_the_curve_ranges_and_cross_conditions() {
        let d = data();
        let info = d.info.pointer.clone().unwrap();
        let (ok, ci) = smooth();
        assert!(validate_pointer(&ok, &info, Some(&ci)).is_empty());
        let mut p = ok.clone();
        p.low_gain = 100;
        assert!(validate_pointer(&p, &info, Some(&ci)).iter().any(|(f, m)| *f == PField::LowGain && m.contains("200〜2000")));
        let mut p = ok.clone();
        p.low_gain = 2000;
        p.high_gain = 1500;
        assert!(validate_pointer(&p, &info, Some(&ci)).iter().any(|(f, _)| *f == PField::HighGain));
        let mut p = ok.clone();
        p.ramp_width = 40;
        assert!(validate_pointer(&p, &info, Some(&ci)).iter().any(|(f, _)| *f == PField::RampWidth));
        let mut p = ok.clone();
        p.smoothing = 17;
        assert!(validate_pointer(&p, &info, Some(&ci)).iter().any(|(f, _)| *f == PField::Smoothing));
        // The inactive curve's values are not checked: a standard-curve problem does not block a smooth send.
        let mut p = ok.clone();
        p.min_factor = 5000;
        assert!(validate_pointer(&p, &info, Some(&ci)).is_empty());
        // A firmware that lacks SMOOTH refuses it.
        let mut only_standard = ci.clone();
        only_standard.curves = 1;
        assert!(!validate_pointer(&ok, &info, Some(&only_standard)).is_empty());
    }

    #[test]
    fn protocol_1_keeps_the_old_behaviour() {
        let d = data();
        let info = d.info.pointer.clone().unwrap();
        let (mut p, _) = smooth();
        p.low_gain = 5; // nonsense for protocol 1, and ignored
        assert!(validate_pointer(&p, &info, None).is_empty(), "only the standard items are checked without curve info");
        assert_eq!(active_specs(&info, None, CURVE_SMOOTH).len(), pointer_specs(&info).len());
        let sent = params_for_send(&p, 1);
        assert_eq!((sent.curve, sent.low_gain, sent.high_gain, sent.mid_speed, sent.ramp_width, sent.smoothing), (0, 0, 0, 0, 0, 0));
        assert_eq!(sent.sensitivity, p.sensitivity);
        // Protocol 2 sends everything, curve included.
        assert_eq!(params_for_send(&p, 2), p);
    }

    #[test]
    fn switching_the_curve_changes_which_items_count() {
        let d = data();
        let info = d.info.pointer.clone().unwrap();
        let (p, ci) = smooth();
        let fields = |curve| active_specs(&info, Some(&ci), curve).iter().map(|s| s.field).collect::<Vec<_>>();
        assert!(fields(CURVE_SMOOTH).contains(&PField::MidSpeed) && !fields(CURVE_SMOOTH).contains(&PField::Sensitivity));
        assert!(fields(CURVE_STANDARD).contains(&PField::Sensitivity) && !fields(CURVE_STANDARD).contains(&PField::MidSpeed));
        let mut q = p.clone();
        q.curve = CURVE_STANDARD;
        assert!(pointer_changed(&p, &q, &info, Some(&ci)));
        // An edit of an inactive item is not a change.
        let mut r = p.clone();
        r.sensitivity += 10;
        assert!(!pointer_changed(&p, &r, &info, Some(&ci)));
    }

    #[test]
    fn the_curve_graph_follows_the_firmware_formula() {
        let (p, ci) = smooth(); // low 0.9, high 2.5, mid 30, ramp 30 → ramps over 0..60
        assert!((smooth_gain(&p, 0.0) - 0.9).abs() < 1e-5);
        assert!((smooth_gain(&p, 30.0) - 1.7).abs() < 1e-5, "the middle is halfway");
        assert!((smooth_gain(&p, 60.0) - 2.5).abs() < 1e-5);
        assert!((smooth_gain(&p, 500.0) - 2.5).abs() < 1e-5);
        let pts = curve_points(&p, 90.0, 30);
        assert_eq!((pts.len(), pts[0].0, pts[30].0), (31, 0.0, 90.0));
        assert!(pts.windows(2).all(|w| w[1].1 >= w[0].1), "monotonic");
        let (x, y) = curve_extent(&[&p]);
        assert!(x >= 60.0 && y >= 2.5);
        assert_eq!(soften_ramp(30, &ci), 30);
        assert_eq!(soften_ramp(500, &ci), 100);
        // Standard: a polyline from the minimum factor, flat to the threshold, up to the maximum at the top speed.
        let mut s = p.clone();
        s.curve = CURVE_STANDARD;
        let pts = curve_points(&s, 5000.0, 10);
        assert_eq!(pts[0], (0.0, 0.9));
        assert_eq!(pts[1], (500.0, 0.9));
        assert_eq!(pts[2], (2400.0, 3.0));
    }
}
