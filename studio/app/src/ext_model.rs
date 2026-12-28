//! Pure model of the firmware extension screens (combos, macros, touchpad): what was read from the keyboard,
//! the editors' working copies, validation against the ranges the firmware advertises, and display helpers.
//! No GPUI and no device I/O.

use crate::model::{Assignment, Catalog, decode};
use crate::rpc::{FEATURE_COMBO, FEATURE_GESTURE, FEATURE_MACRO, FEATURE_POINTER, pb};
use std::collections::{BTreeMap, HashMap};
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;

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
    /// Gesture settings and what the firmware has built (protocol 3 and later).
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

pub const FEATURES: [(u32, &str); 4] = [(FEATURE_COMBO, "同時押し"), (FEATURE_MACRO, "マクロ"), (FEATURE_POINTER, "カーソル"), (FEATURE_GESTURE, "ジェスチャー")];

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

/// Like [`save_summary`] plus the unsent extension editor drafts (combo, macro, cursor, gesture).
pub fn save_summary_with(drafts: usize, keymap_dirty: bool, ext_unsaved: u32, ext_drafts: usize) -> Vec<String> {
    let mut lines = Vec::new();
    match (drafts, keymap_dirty) {
        (0, false) => {}
        (n, false) => lines.push(format!("キー割り当て: 下書き {n} 件を送って保存")),
        (0, true) => lines.push("キー割り当て: お試し中の変更を保存".to_string()),
        (n, true) => lines.push(format!("キー割り当て: 下書き {n} 件を送り、お試し中の変更とあわせて保存")),
    }
    if ext_drafts != 0 {
        lines.push(format!("同時押し・マクロ・カーソル・ジェスチャー: 下書き {ext_drafts} 件を送って保存"));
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
        lines.push("キー割り当て: お試し中の変更を戻す（下書きは残ります）".to_string());
    }
    for (bit, name) in FEATURES {
        if ext_unsaved & bit != 0 {
            lines.push(format!("{name}: 未保存の変更を戻す"));
        }
    }
    lines
}

// ---------------------------------------------------------------- combos

pub fn has_flag(combo: &pb::Combo, flag: pb::ComboFlag) -> bool {
    combo.flags & flag as u32 != 0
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
        problems.push(format!("同じキーの組み合わせが、重なるレイヤーにすでにあります（同時押し {}）", dup.slot + 1));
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
        add(PField::ScrollDiv, PGroup::Scroll, "分母", "大きくするほど、スクロールが遅くなります", &info.scroll_div, 1, false, 10);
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

/// Out-of-range values and the cross conditions for the active curve: standard — min ≤ max factor, threshold < max
/// speed; smooth — low ≤ high gain, ramp width ≤ mid speed. Also a curve the firmware does not support.
pub fn validate_pointer(params: &pb::PointerParams, info: &pb::PointerInfo, ci: Option<&pb::PointerCurveInfo>) -> Vec<(PField, String)> {
    let mut problems = Vec::new();
    let active = active_specs(info, ci, params.curve);
    for spec in &active {
        let v = pget(params, spec.field) as i32;
        if v < spec.min || v > spec.max {
            problems.push((spec.field, format!("{}は {}〜{} にしてください", pfield_change_label(spec.field), spec.min, spec.max)));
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

pub const POINTER_ACTIVITY_CURSOR: u32 = pb::PointerActivity::CursorChain as u32;
pub const POINTER_ACTIVITY_SCROLL: u32 = pb::PointerActivity::ScrollChain as u32;

// ---------------------------------------------------------------- touch gestures (tap; Toucan: rim scroll, Toucan2: multi-touch)

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GField {
    TapMs,
    TapMove,
    DragMs,
    ZoomStep,
    SwipeMove,
    RimWidth,
    RimStartDeg,
    RimSteps,
    RotateStep,
    LongPressMs,
    CornerSize,
    EdgeWidth,
    EdgeStep,
    GuardMs,
    SlowPercent,
    CursorInertia,
    ScrollInertia,
    FlickMs,
    RightMargin,
    /// Problems about `TouchGestureParams.extra` as a whole (a bit the firmware does not have).
    /// Not a numeric control: `gesture_specs` never returns it.
    Extra,
}

/// Which gesture a numeric item belongs to; the screen shows it below that gesture's switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GGroup {
    Tap,
    Drag,
    Zoom,
    Swipe,
    Rim,
    LongPress,
    Rotate,
    Corner,
    Edge,
    Flick,
    /// Settings that are not attached to one gesture switch: guard_ms, slow_percent and the inertias.
    Tuning,
}

/// One bit of `TouchGestureParams.extra` (protocol 5): a gesture that has no bool field of its own.
/// The bits follow the firmware's flag list (three_finger_tap, two_finger_double_tap, long_press,
/// rotate, three_finger_drag, corner_tap, corner_swipe, edge, tiptap, flick).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ExtraGesture {
    ThreeFingerTap = 0,
    TwoFingerDoubleTap = 1,
    LongPress = 2,
    Rotate = 3,
    ThreeFingerDrag = 4,
    CornerTap = 5,
    CornerSwipe = 6,
    Edge = 7,
    TipTap = 8,
    Flick = 9,
}

impl ExtraGesture {
    pub const ALL: [ExtraGesture; 10] = [
        Self::ThreeFingerTap,
        Self::TwoFingerDoubleTap,
        Self::LongPress,
        Self::Rotate,
        Self::ThreeFingerDrag,
        Self::CornerTap,
        Self::CornerSwipe,
        Self::Edge,
        Self::TipTap,
        Self::Flick,
    ];

    /// Bit in `TouchGestureParams.extra` / `TouchGestureInfo.extra`.
    pub fn bit(self) -> u32 {
        1 << (self as u32)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ThreeFingerTap => "3本指でタップ",
            Self::TwoFingerDoubleTap => "2本指でダブルタップ",
            Self::LongPress => "1本指で長押し",
            Self::Rotate => "2本指で回転",
            Self::ThreeFingerDrag => "3本指ドラッグ",
            Self::CornerTap => "角をタップ",
            Self::CornerSwipe => "角から中央へ",
            Self::Edge => "端をなぞる",
            Self::TipTap => "左右をタップ",
            Self::Flick => "2本指で横にはらう",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::ThreeFingerTap => "3本指で短くタップしたときに、割り当てた動作をします",
            Self::TwoFingerDoubleTap => "2本指で続けて2回タップしたときに、割り当てた動作をします（2本指タップは待ってから動きます）",
            Self::LongPress => "1本指を置いたまま一定時間が過ぎたときに、割り当てた動作をします",
            Self::Rotate => "2本指で回したときに、回す向きに応じた動作をします",
            Self::ThreeFingerDrag => "3本指で触れたまま動かすとドラッグします。オンの間は3本指スワイプは使われません",
            Self::CornerTap => "パッドの角をタップしたときに、角ごとの動作をします",
            Self::CornerSwipe => "パッドの角から内側へなぞったときに、角ごとの動作をします",
            Self::Edge => "パッドの端をなぞったときに、端と向きごとの動作をします",
            Self::TipTap => "指を置いたまま別の指でタップしたときに、左右の動作をします",
            Self::Flick => "2本指で横にすばやくはらったときに、左右の動作をします。ゆっくり動かすと横スクロールになります",
        }
    }

    /// Whether the firmware reports this bit in `TouchGestureInfo.extra`.
    pub fn supported(self, info: &pb::TouchGestureInfo) -> bool {
        info.extra & self.bit() != 0
    }

    pub fn is_on(self, params: &pb::TouchGestureParams) -> bool {
        params.extra & self.bit() != 0
    }

    pub fn set_on(self, params: &mut pb::TouchGestureParams, on: bool) {
        if on {
            params.extra |= self.bit();
        } else {
            params.extra &= !self.bit();
        }
    }
}

/// Mask of every extra bit this app knows (`ExtraGesture::ALL`).
pub const GESTURE_EXTRA_KNOWN: u32 = 0x3FF;

/// Boolean switches of `TouchGestureParams` that have a field of their own (protocol 3/4/5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GBool {
    Tap,
    Rim,
    RimReverse,
    TwoFingerTap,
    Scroll,
    ScrollReverse,
    Zoom,
    Swipe,
    Drag,
}

impl GBool {
    pub const ALL: [GBool; 9] = [
        Self::Tap,
        Self::Rim,
        Self::RimReverse,
        Self::TwoFingerTap,
        Self::Scroll,
        Self::ScrollReverse,
        Self::Zoom,
        Self::Swipe,
        Self::Drag,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tap => "1本指でタップ",
            Self::Rim => "外周スクロール",
            Self::RimReverse | Self::ScrollReverse => "向きを逆にする",
            Self::TwoFingerTap => "2本指でタップ",
            Self::Scroll => "2本指でスクロール",
            Self::Zoom => "ピンチ",
            Self::Swipe => "3本指スワイプ",
            Self::Drag => "タップしてドラッグ",
        }
    }

    pub fn get(self, p: &pb::TouchGestureParams) -> bool {
        match self {
            Self::Tap => p.tap,
            Self::Rim => p.rim,
            Self::RimReverse => p.rim_reverse,
            Self::TwoFingerTap => p.two_finger_tap,
            Self::Scroll => p.scroll,
            Self::ScrollReverse => p.scroll_reverse,
            Self::Zoom => p.zoom,
            Self::Swipe => p.swipe,
            Self::Drag => p.drag,
        }
    }

    pub fn set(self, p: &mut pb::TouchGestureParams, on: bool) {
        match self {
            Self::Tap => p.tap = on,
            Self::Rim => p.rim = on,
            Self::RimReverse => p.rim_reverse = on,
            Self::TwoFingerTap => p.two_finger_tap = on,
            Self::Scroll => p.scroll = on,
            Self::ScrollReverse => p.scroll_reverse = on,
            Self::Zoom => p.zoom = on,
            Self::Swipe => p.swipe = on,
            Self::Drag => p.drag = on,
        }
    }
}

/// What turns a gesture item on: a bool field of `TouchGestureParams` or a bit of `extra`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GestureSwitch {
    Tap,
    TwoFingerTap,
    Scroll,
    Zoom,
    Swipe,
    Drag,
    Rim,
    Extra(ExtraGesture),
}

impl GestureSwitch {
    /// Whether the firmware builds this switch (`TouchGestureInfo`).
    pub fn supported(self, info: &pb::TouchGestureInfo) -> bool {
        match self {
            Self::Tap => info.tap,
            Self::TwoFingerTap | Self::Scroll | Self::Zoom | Self::Swipe => info.multi_touch,
            Self::Drag => info.drag,
            Self::Rim => info.rim,
            Self::Extra(e) => e.supported(info),
        }
    }

    pub fn is_on(self, params: &pb::TouchGestureParams) -> bool {
        match self {
            Self::Tap => params.tap,
            Self::TwoFingerTap => params.two_finger_tap,
            Self::Scroll => params.scroll,
            Self::Zoom => params.zoom,
            Self::Swipe => params.swipe,
            Self::Drag => params.drag,
            Self::Rim => params.rim,
            Self::Extra(e) => e.is_on(params),
        }
    }

    pub fn set_on(self, params: &mut pb::TouchGestureParams, on: bool) {
        match self {
            Self::Tap => params.tap = on,
            Self::TwoFingerTap => params.two_finger_tap = on,
            Self::Scroll => params.scroll = on,
            Self::Zoom => params.zoom = on,
            Self::Swipe => params.swipe = on,
            Self::Drag => params.drag = on,
            Self::Rim => params.rim = on,
            Self::Extra(e) => e.set_on(params, on),
        }
    }
}

/// The 16 gesture items of the gesture screen plus the first Toucan's rim scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GItem {
    Tap,
    LongPress,
    Drag,
    TwoFingerTap,
    TwoFingerDoubleTap,
    Scroll,
    Flick,
    Pinch,
    Rotate,
    ThreeFingerTap,
    ThreeFingerMove,
    TipTap,
    CornerTap,
    CornerSwipe,
    Edge,
    Guard,
    Rim,
}

/// Direction (or corner / edge) of a gesture action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GDir {
    Left,
    Right,
    Up,
    Down,
    Spread,
    Pinch,
    Clockwise,
    CounterClockwise,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    EdgeTopLeft,
    EdgeTopRight,
    EdgeBottomLeft,
    EdgeBottomRight,
    EdgeLeftUp,
    EdgeLeftDown,
    EdgeRightUp,
    EdgeRightDown,
}

impl GDir {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "左",
            Self::Right => "右",
            Self::Up => "上",
            Self::Down => "下",
            Self::Spread => "広げる",
            Self::Pinch => "つまむ",
            Self::Clockwise => "右回り",
            Self::CounterClockwise => "左回り",
            Self::TopLeft => "左上",
            Self::TopRight => "右上",
            Self::BottomLeft => "左下",
            Self::BottomRight => "右下",
            Self::EdgeTopLeft => "上の端 ←",
            Self::EdgeTopRight => "上の端 →",
            Self::EdgeBottomLeft => "下の端 ←",
            Self::EdgeBottomRight => "下の端 →",
            Self::EdgeLeftUp => "左の端 ↑",
            Self::EdgeLeftDown => "左の端 ↓",
            Self::EdgeRightUp => "右の端 ↑",
            Self::EdgeRightDown => "右の端 ↓",
        }
    }

    /// Arrow form used in the change list ("3本指で動かす ↑").
    pub fn arrow(self) -> Option<&'static str> {
        Some(match self {
            Self::Left => "←",
            Self::Right => "→",
            Self::Up => "↑",
            Self::Down => "↓",
            _ => return None,
        })
    }
}

/// One gesture action slot: a keymap binding at `first_position + slot` (protocol 5), in
/// `enum tcn_gesture_slot` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GSlot {
    /// Index in `enum tcn_gesture_slot` order (0-based within the action slots).
    pub slot: u32,
    pub item: GItem,
    pub dir: Option<GDir>,
}

/// Number of gesture action slots the firmware's keymap layout defines.
pub const GESTURE_SLOT_COUNT: usize = 33;

/// The gesture action slots in `enum tcn_gesture_slot` order.
pub const GSLOTS: [GSlot; GESTURE_SLOT_COUNT] = [
    GSlot { slot: 0, item: GItem::Tap, dir: None },
    GSlot { slot: 1, item: GItem::TwoFingerTap, dir: None },
    GSlot { slot: 2, item: GItem::ThreeFingerTap, dir: None },
    GSlot { slot: 3, item: GItem::TwoFingerDoubleTap, dir: None },
    GSlot { slot: 4, item: GItem::LongPress, dir: None },
    GSlot { slot: 5, item: GItem::ThreeFingerMove, dir: Some(GDir::Left) },
    GSlot { slot: 6, item: GItem::ThreeFingerMove, dir: Some(GDir::Up) },
    GSlot { slot: 7, item: GItem::ThreeFingerMove, dir: Some(GDir::Down) },
    GSlot { slot: 8, item: GItem::ThreeFingerMove, dir: Some(GDir::Right) },
    GSlot { slot: 9, item: GItem::Pinch, dir: Some(GDir::Pinch) },
    GSlot { slot: 10, item: GItem::Pinch, dir: Some(GDir::Spread) },
    GSlot { slot: 11, item: GItem::Rotate, dir: Some(GDir::Clockwise) },
    GSlot { slot: 12, item: GItem::Rotate, dir: Some(GDir::CounterClockwise) },
    GSlot { slot: 13, item: GItem::CornerTap, dir: Some(GDir::TopLeft) },
    GSlot { slot: 14, item: GItem::CornerTap, dir: Some(GDir::TopRight) },
    GSlot { slot: 15, item: GItem::CornerTap, dir: Some(GDir::BottomLeft) },
    GSlot { slot: 16, item: GItem::CornerTap, dir: Some(GDir::BottomRight) },
    GSlot { slot: 17, item: GItem::CornerSwipe, dir: Some(GDir::TopLeft) },
    GSlot { slot: 18, item: GItem::CornerSwipe, dir: Some(GDir::TopRight) },
    GSlot { slot: 19, item: GItem::CornerSwipe, dir: Some(GDir::BottomLeft) },
    GSlot { slot: 20, item: GItem::CornerSwipe, dir: Some(GDir::BottomRight) },
    GSlot { slot: 21, item: GItem::Edge, dir: Some(GDir::EdgeTopLeft) },
    GSlot { slot: 22, item: GItem::Edge, dir: Some(GDir::EdgeTopRight) },
    GSlot { slot: 23, item: GItem::Edge, dir: Some(GDir::EdgeBottomLeft) },
    GSlot { slot: 24, item: GItem::Edge, dir: Some(GDir::EdgeBottomRight) },
    GSlot { slot: 25, item: GItem::Edge, dir: Some(GDir::EdgeLeftUp) },
    GSlot { slot: 26, item: GItem::Edge, dir: Some(GDir::EdgeLeftDown) },
    GSlot { slot: 27, item: GItem::Edge, dir: Some(GDir::EdgeRightUp) },
    GSlot { slot: 28, item: GItem::Edge, dir: Some(GDir::EdgeRightDown) },
    GSlot { slot: 29, item: GItem::TipTap, dir: Some(GDir::Left) },
    GSlot { slot: 30, item: GItem::TipTap, dir: Some(GDir::Right) },
    GSlot { slot: 31, item: GItem::Flick, dir: Some(GDir::Left) },
    GSlot { slot: 32, item: GItem::Flick, dir: Some(GDir::Right) },
];

/// The catalogue entry of a slot index (0..32).
pub fn gslot(slot: u32) -> Option<&'static GSlot> {
    GSLOTS.get(slot as usize)
}

/// How a gesture item is switched on / off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GItemEnable {
    /// A boolean switch of `TouchGestureParams` (or a bit of `extra`).
    Switch(GestureSwitch),
    /// On when the numeric setting is nonzero (guard_ms, 0 = off).
    NonZero(GField),
    /// Swipe / Drag / Off: the two fields are one segmented switch (drag replaces swipe).
    ThreeFinger,
}

/// One adjustment slider of a gesture item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GAdjust {
    pub field: GField,
    /// Word at the left end of the slider (position 0).
    pub left: &'static str,
    /// Word at the right end of the slider (position 100).
    pub right: &'static str,
    /// The raw value is the opposite of the slider direction (right = more sensitive / faster).
    pub inverted: bool,
}

/// Everything the gesture screen needs about one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GItemInfo {
    pub item: GItem,
    /// Group heading on the list ("1本指", "2本指", ...).
    pub group: &'static str,
    /// Row label in the list ("タップ", "長押し", ...).
    pub label: &'static str,
    /// Right pane title ("1本指でタップ", ...).
    pub title: &'static str,
    /// Description under the pad figure.
    pub description: &'static str,
    pub enable: GItemEnable,
    /// Slots of [`GSLOTS`] whose bindings are this item's per-layer actions (empty when fixed).
    pub slots: &'static [u32],
    /// Sliders shown under the item (`feel_slider`).
    pub adjust: &'static [GAdjust],
    /// Bool switches that belong to the item besides its enable (scroll_reverse, rim_reverse).
    pub bools: &'static [GBool],
    /// Other numeric fields that belong to the item besides the adjustment sliders (edge_step, scroll_inertia).
    pub fields: &'static [GField],
}

const ADJ_TAP_MS: GAdjust = GAdjust { field: GField::TapMs, left: "短い", right: "長い", inverted: false };
const ADJ_TAP_MOVE: GAdjust = GAdjust { field: GField::TapMove, left: "きびしい", right: "ゆるい", inverted: false };
const ADJ_LONG_PRESS: GAdjust = GAdjust { field: GField::LongPressMs, left: "早い", right: "遅い", inverted: false };
const ADJ_DRAG_MS: GAdjust = GAdjust { field: GField::DragMs, left: "短い", right: "長い", inverted: false };
const ADJ_ZOOM_STEP: GAdjust = GAdjust { field: GField::ZoomStep, left: "にぶい", right: "敏感", inverted: true };
const ADJ_ROTATE_STEP: GAdjust = GAdjust { field: GField::RotateStep, left: "にぶい", right: "敏感", inverted: true };
const ADJ_SWIPE_MOVE: GAdjust = GAdjust { field: GField::SwipeMove, left: "にぶい", right: "敏感", inverted: true };
const ADJ_CORNER_SIZE: GAdjust = GAdjust { field: GField::CornerSize, left: "狭い", right: "広い", inverted: false };
const ADJ_EDGE_WIDTH: GAdjust = GAdjust { field: GField::EdgeWidth, left: "細い", right: "太い", inverted: false };
const ADJ_RIGHT_MARGIN: GAdjust = GAdjust { field: GField::RightMargin, left: "なし", right: "広い", inverted: false };
const ADJ_FLICK_MS: GAdjust = GAdjust { field: GField::FlickMs, left: "にぶい", right: "敏感", inverted: false };
const ADJ_GUARD_MS: GAdjust = GAdjust { field: GField::GuardMs, left: "短い", right: "長い", inverted: false };
const ADJ_RIM_WIDTH: GAdjust = GAdjust { field: GField::RimWidth, left: "細い", right: "太い", inverted: false };
const ADJ_RIM_START: GAdjust = GAdjust { field: GField::RimStartDeg, left: "早い", right: "遅い", inverted: false };
const ADJ_RIM_STEPS: GAdjust = GAdjust { field: GField::RimSteps, left: "遅い", right: "速い", inverted: false };

/// Every gesture item in screen order (16 items plus the first Toucan's rim scroll).
pub const GITEM_LIST: [GItemInfo; 17] = [
    GItemInfo {
        item: GItem::Tap, group: "1本指", label: "タップ", title: "1本指でタップ", description: "1本の指で軽くたたきます",
        enable: GItemEnable::Switch(GestureSwitch::Tap), slots: &[0], adjust: &[ADJ_TAP_MS, ADJ_TAP_MOVE], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::LongPress, group: "1本指", label: "長押し", title: "1本指で長押し", description: "1本の指を置いたまま待ちます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::LongPress)), slots: &[4], adjust: &[ADJ_LONG_PRESS], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Drag, group: "1本指", label: "タップ＋ドラッグ", title: "タップしてドラッグ", description: "1回たたき、すぐにもう一度触れて動かします",
        enable: GItemEnable::Switch(GestureSwitch::Drag), slots: &[], adjust: &[ADJ_DRAG_MS], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::TwoFingerTap, group: "2本指", label: "タップ", title: "2本指でタップ", description: "2本の指で同時に軽くたたきます",
        enable: GItemEnable::Switch(GestureSwitch::TwoFingerTap), slots: &[1], adjust: &[], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::TwoFingerDoubleTap, group: "2本指", label: "ダブルタップ", title: "2本指でダブルタップ", description: "2本の指で同時に2回たたきます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::TwoFingerDoubleTap)), slots: &[3], adjust: &[], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Scroll, group: "2本指", label: "スクロール", title: "2本指でスクロール", description: "2本の指をそろえて動かします",
        enable: GItemEnable::Switch(GestureSwitch::Scroll), slots: &[], adjust: &[], bools: &[GBool::ScrollReverse], fields: &[GField::ScrollInertia],
    },
    GItemInfo {
        item: GItem::Flick, group: "2本指", label: "横にはらう", title: "2本指で横にはらう", description: "2本の指をそろえて、横にすばやくはらいます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::Flick)), slots: &[31, 32], adjust: &[ADJ_FLICK_MS], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Pinch, group: "2本指", label: "ピンチ", title: "ピンチ", description: "2本の指を広げたり、つまんだりします",
        enable: GItemEnable::Switch(GestureSwitch::Zoom), slots: &[9, 10], adjust: &[ADJ_ZOOM_STEP], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Rotate, group: "2本指", label: "回転", title: "2本指で回転", description: "2本の指を、円を描くように回します",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::Rotate)), slots: &[11, 12], adjust: &[ADJ_ROTATE_STEP], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::ThreeFingerTap, group: "3本指", label: "タップ", title: "3本指でタップ", description: "3本の指で同時に軽くたたきます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::ThreeFingerTap)), slots: &[2], adjust: &[], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::ThreeFingerMove, group: "3本指", label: "動かす", title: "3本指で動かす", description: "3本の指をそろえて、上下左右に動かします",
        enable: GItemEnable::ThreeFinger, slots: &[5, 6, 7, 8], adjust: &[ADJ_SWIPE_MOVE], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::TipTap, group: "1本置いたまま", label: "左右をタップ", title: "左右をタップ", description: "1本置いたまま、その左か右を別の指でたたきます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::TipTap)), slots: &[29, 30], adjust: &[], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::CornerTap, group: "角", label: "角をタップ", title: "角をタップ", description: "パッドの角を軽くたたきます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::CornerTap)), slots: &[13, 14, 15, 16], adjust: &[ADJ_CORNER_SIZE, ADJ_RIGHT_MARGIN], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::CornerSwipe, group: "角", label: "角から中央へ", title: "角から中央へ", description: "角から中央へ指をすべらせます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::CornerSwipe)), slots: &[17, 18, 19, 20], adjust: &[ADJ_CORNER_SIZE, ADJ_RIGHT_MARGIN], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Edge, group: "端", label: "端をなぞる", title: "端をなぞる", description: "パッドの端に沿って指をすべらせます",
        enable: GItemEnable::Switch(GestureSwitch::Extra(ExtraGesture::Edge)), slots: &[21, 22, 23, 24, 25, 26, 27, 28], adjust: &[ADJ_EDGE_WIDTH, ADJ_RIGHT_MARGIN], bools: &[], fields: &[GField::EdgeStep],
    },
    GItemInfo {
        item: GItem::Guard, group: "キー入力中", label: "パッドを無視", title: "キー入力中はパッドを無視", description: "文字を打った直後は、パッドに触れても反応しません",
        enable: GItemEnable::NonZero(GField::GuardMs), slots: &[], adjust: &[ADJ_GUARD_MS], bools: &[], fields: &[],
    },
    GItemInfo {
        item: GItem::Rim, group: "端", label: "外周スクロール", title: "外周スクロール", description: "パッドの外周をなぞってスクロールします",
        enable: GItemEnable::Switch(GestureSwitch::Rim), slots: &[], adjust: &[ADJ_RIM_WIDTH, ADJ_RIM_START, ADJ_RIM_STEPS], bools: &[GBool::RimReverse], fields: &[],
    },
];

impl GItem {
    pub fn info(self) -> &'static GItemInfo {
        GITEM_LIST.iter().find(|i| i.item == self).expect("every gesture item is listed")
    }
}

/// Whether this firmware builds the item (the screen hides what is not built).
pub fn gitem_available(item: GItem, info: &pb::TouchGestureInfo) -> bool {
    match item {
        GItem::Tap => info.tap,
        GItem::LongPress => ExtraGesture::LongPress.supported(info),
        GItem::Drag => info.drag,
        GItem::TwoFingerTap | GItem::Scroll | GItem::Pinch => info.multi_touch,
        GItem::TwoFingerDoubleTap => ExtraGesture::TwoFingerDoubleTap.supported(info),
        GItem::Rotate => ExtraGesture::Rotate.supported(info),
        GItem::ThreeFingerTap => ExtraGesture::ThreeFingerTap.supported(info),
        GItem::ThreeFingerMove => info.multi_touch || ExtraGesture::ThreeFingerDrag.supported(info),
        GItem::TipTap => ExtraGesture::TipTap.supported(info),
        GItem::Flick => ExtraGesture::Flick.supported(info),
        GItem::CornerTap => ExtraGesture::CornerTap.supported(info),
        GItem::CornerSwipe => ExtraGesture::CornerSwipe.supported(info),
        GItem::Edge => ExtraGesture::Edge.supported(info),
        GItem::Guard => info.guard_ms.is_some(),
        GItem::Rim => info.rim,
    }
}

/// The items to show for this firmware, in screen order.
pub fn gitems(info: &pb::TouchGestureInfo) -> Vec<&'static GItemInfo> {
    GITEM_LIST.iter().filter(|i| gitem_available(i.item, info)).collect()
}

/// The three-finger "move" switch: swipe, drag, or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreeFingerMode {
    Off,
    Swipe,
    Drag,
}

pub fn three_finger_mode(p: &pb::TouchGestureParams) -> ThreeFingerMode {
    if ExtraGesture::ThreeFingerDrag.is_on(p) {
        ThreeFingerMode::Drag
    } else if p.swipe {
        ThreeFingerMode::Swipe
    } else {
        ThreeFingerMode::Off
    }
}

/// Switches the segmented switch. Switching to drag clears `swipe` but leaves every swipe
/// binding in the keymap untouched.
pub fn set_three_finger_mode(p: &mut pb::TouchGestureParams, mode: ThreeFingerMode) {
    match mode {
        ThreeFingerMode::Swipe => {
            p.swipe = true;
            ExtraGesture::ThreeFingerDrag.set_on(p, false);
        }
        ThreeFingerMode::Drag => {
            p.swipe = false;
            ExtraGesture::ThreeFingerDrag.set_on(p, true);
        }
        ThreeFingerMode::Off => {
            p.swipe = false;
            ExtraGesture::ThreeFingerDrag.set_on(p, false);
        }
    }
}

/// The choices of the segmented switch for this firmware (RPC 4 has no drag: swipe / off).
pub fn three_finger_modes(info: &pb::TouchGestureInfo) -> Vec<ThreeFingerMode> {
    if ExtraGesture::ThreeFingerDrag.supported(info) {
        vec![ThreeFingerMode::Swipe, ThreeFingerMode::Drag, ThreeFingerMode::Off]
    } else if info.multi_touch {
        vec![ThreeFingerMode::Swipe, ThreeFingerMode::Off]
    } else {
        Vec::new()
    }
}

/// Whether an item is switched on in these parameters.
pub fn gitem_is_on(item: GItem, p: &pb::TouchGestureParams) -> bool {
    match item.info().enable {
        GItemEnable::Switch(sw) => sw.is_on(p),
        GItemEnable::NonZero(f) => gget(p, f) != 0,
        GItemEnable::ThreeFinger => three_finger_mode(p) != ThreeFingerMode::Off,
    }
}

/// Whether the item has per-layer action rows on the right pane. Scroll, drag, three-finger
/// drag, guard and rim are fixed actions (no keymap slot); RPC 3/4 report no action slots at all.
pub fn gitem_has_actions(item: GItem, p: &pb::TouchGestureParams, info: &pb::TouchGestureInfo) -> bool {
    if info.slots == 0 || item.info().slots.is_empty() {
        return false;
    }
    !(item == GItem::ThreeFingerMove && three_finger_mode(p) == ThreeFingerMode::Drag)
}

/// Summary of an item on the list (見出しの右の要約).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GSummary {
    Off,
    /// Fixed action on ("オン").
    FixedOn,
    NoneSet,
    One(String),
    Many(usize),
}

impl GSummary {
    pub fn text(&self) -> String {
        match self {
            Self::Off => "オフ".into(),
            Self::FixedOn => "オン".into(),
            Self::NoneSet => "割り当てなし".into(),
            Self::One(name) => name.clone(),
            Self::Many(n) => format!("{n}つ設定"),
        }
    }
}

/// The list summary of an item: off when its switch is off; "オン" for a fixed action; one action
/// name when one slot is set; "Nつ設定" when several directions are set; "割り当てなし" when none.
pub fn gitem_summary(
    item: GItem,
    p: &pb::TouchGestureParams,
    info: &pb::TouchGestureInfo,
    bindings: &[BehaviorBinding],
    catalog: &Catalog,
    layers: &[(u32, String)],
) -> GSummary {
    if !gitem_is_on(item, p) {
        return GSummary::Off;
    }
    let fixed = match item {
        GItem::Scroll | GItem::Drag | GItem::Guard | GItem::Rim => true,
        GItem::ThreeFingerMove => three_finger_mode(p) == ThreeFingerMode::Drag,
        _ => false,
    };
    if fixed || info.slots == 0 {
        return GSummary::FixedOn;
    }
    let mut names = Vec::new();
    for slot in item.info().slots {
        let Some(pos) = gesture_slot_position(info, *slot) else { continue };
        let Some(b) = bindings.get(pos) else { continue };
        let a = decode(catalog, b);
        if matches!(a, Assignment::NoKey) {
            continue;
        }
        names.push(crate::actions::display_name(&a, layers));
    }
    match names.len() {
        0 => GSummary::NoneSet,
        1 => GSummary::One(names.remove(0)),
        n => GSummary::Many(n),
    }
}

/// Change-list label of a slot: "3本指で動かす ↑", "角をタップ 左上".
pub fn gslot_label(slot: u32) -> Option<String> {
    let s = gslot(slot)?;
    let info = s.item.info();
    Some(match s.dir {
        None => info.title.to_string(),
        Some(d) => match (d.arrow(), s.item) {
            (Some(arrow), GItem::ThreeFingerMove | GItem::TipTap) => format!("{} {arrow}", info.title),
            _ => format!("{} {}", info.title, d.label()),
        },
    })
}

/// Whether an item differs between two parameter sets (its switch, adjustments and related fields).
pub fn gitem_changed(item: GItem, a: &pb::TouchGestureParams, b: &pb::TouchGestureParams) -> bool {
    let info = item.info();
    let enable_changed = match info.enable {
        GItemEnable::Switch(sw) => sw.is_on(a) != sw.is_on(b),
        GItemEnable::NonZero(f) => gget(a, f) != gget(b, f),
        GItemEnable::ThreeFinger => {
            a.swipe != b.swipe || ExtraGesture::ThreeFingerDrag.is_on(a) != ExtraGesture::ThreeFingerDrag.is_on(b)
        }
    };
    enable_changed
        || info.adjust.iter().any(|adj| gget(a, adj.field) != gget(b, adj.field))
        || info.fields.iter().any(|f| gget(a, *f) != gget(b, *f))
        || info.bools.iter().any(|f| f.get(a) != f.get(b))
}

/// State of one setting item: draft (effective differs from the keyboard's current values),
/// trial (the keyboard has it, not saved) or saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemState {
    Saved,
    Draft,
    Trial,
}

pub fn gitem_state(item: GItem, edit: &pb::TouchGestureParams, current: &pb::TouchGestureParams, saved: &pb::TouchGestureParams) -> ItemState {
    if gitem_changed(item, edit, current) {
        ItemState::Draft
    } else if gitem_changed(item, current, saved) {
        ItemState::Trial
    } else {
        ItemState::Saved
    }
}

/// Keymap position of an action slot: `first_position + slot`, when the firmware reports that slot.
pub fn gesture_slot_position(info: &pb::TouchGestureInfo, slot: u32) -> Option<usize> {
    if slot >= info.slots || slot as usize >= GSLOTS.len() {
        return None;
    }
    Some(info.first_position as usize + slot as usize)
}

/// The slot for a keymap position, when it is an action slot of this firmware.
pub fn gesture_slot_at(info: &pb::TouchGestureInfo, position: usize) -> Option<&'static GSlot> {
    let slot = position.checked_sub(info.first_position as usize)?;
    if slot >= info.slots as usize {
        return None;
    }
    GSLOTS.get(slot)
}

/// Two gesture settings that interfere with each other. The firmware accepts both; the screen
/// should explain which one wins or where they overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureConflict {
    /// three_finger_drag is on: the three-finger swipe actions never fire (drag replaces swipe).
    ThreeFingerDragReplacesSwipe,
    /// tiptap ("左右をタップ") and slow_percent ("2本目の指で減速") both start with one finger resting.
    TipTapAndSlowPercent,
}

impl GestureConflict {
    /// Common body text.
    pub fn message(self) -> &'static str {
        match self {
            Self::ThreeFingerDragReplacesSwipe => "3本指ドラッグがオンなので、3本指スワイプは使われません（割り当ては残ります）",
            Self::TipTapAndSlowPercent => "どちらも、1本置いたまま指を足すと始まります。短くたたくと左右をタップ、置いたままにすると減速です。",
        }
    }

    /// Heading on the gesture screen (empty when the conflict has no gesture-side heading).
    pub fn title_gesture(self) -> &'static str {
        match self {
            Self::ThreeFingerDragReplacesSwipe => "3本指ドラッグがオンです",
            Self::TipTapAndSlowPercent => "「2本目の指で減速」もオンです",
        }
    }

    /// Heading on the cursor screen.
    pub fn title_cursor(self) -> &'static str {
        match self {
            Self::ThreeFingerDragReplacesSwipe => "",
            Self::TipTapAndSlowPercent => "「左右をタップ」もオンです",
        }
    }

    /// Button on the gesture-side notice.
    pub fn action_gesture(self) -> &'static str {
        match self {
            Self::ThreeFingerDragReplacesSwipe => "",
            Self::TipTapAndSlowPercent => "減速をオフにする",
        }
    }

    /// Button on the cursor-side notice.
    pub fn action_cursor(self) -> &'static str {
        match self {
            Self::ThreeFingerDragReplacesSwipe => "",
            Self::TipTapAndSlowPercent => "左右をタップをオフにする",
        }
    }

}

/// Conflicts in these settings, in a stable order. Empty when nothing interferes.
pub fn gesture_conflicts(params: &pb::TouchGestureParams) -> Vec<GestureConflict> {
    let mut out = Vec::new();
    if ExtraGesture::ThreeFingerDrag.is_on(params) && params.swipe {
        out.push(GestureConflict::ThreeFingerDragReplacesSwipe);
    }
    if ExtraGesture::TipTap.is_on(params) && params.slow_percent != 0 {
        out.push(GestureConflict::TipTapAndSlowPercent);
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct GSpec {
    pub field: GField,
    pub group: GGroup,
    pub label: &'static str,
    pub help: &'static str,
    pub unit: &'static str,
    pub min: i32,
    pub max: i32,
    pub field_no: u32,
}

/// The numeric items with the ranges the firmware reported. A range the firmware did not report (the gesture is not
/// built) falls back to a single value, so the control exists but the screen disables it. The drag, pinch, swipe
/// and protocol 5 gesture items are listed only when the firmware reports their range.
pub fn gesture_specs(info: &pb::TouchGestureInfo) -> Vec<GSpec> {
    let r = |range: &Option<pb::Range>| {
        let r = range.unwrap_or_default();
        (r.min, r.max.max(r.min))
    };
    let mut out = Vec::new();
    let mut add = |field, group, label, help, unit, range: &Option<pb::Range>, field_no| {
        let (min, max) = r(range);
        out.push(GSpec { field, group, label, help, unit, min, max, field_no });
    };
    add(GField::TapMs, GGroup::Tap, "タップ判定時間", "この時間以内に指を離すとタップ（クリック）と見なします", "ms", &info.tap_ms, 2);
    add(GField::TapMove, GGroup::Tap, "タップ中の移動許容量", "タップ中にこれ以上動くと、タップではなく移動として扱います（センサーの値）", "", &info.tap_move, 3);
    if info.drag_ms.is_some() {
        add(GField::DragMs, GGroup::Drag, "2回目のタップを待つ時間", "ドラッグになりにくいときは長く、タップの反応が遅いときは短くします", "ms", &info.drag_ms, 15);
    }
    if info.zoom_step.is_some() {
        add(GField::ZoomStep, GGroup::Zoom, "1段階に必要な動き", "小さいほど、少しのピンチで大きく拡大・縮小します", "", &info.zoom_step, 17);
    }
    if info.swipe_move.is_some() {
        add(GField::SwipeMove, GGroup::Swipe, "反応するまでの距離", "小さいほど、短い動きで反応します（100 で約2mm）", "", &info.swipe_move, 16);
    }
    add(GField::RimWidth, GGroup::Rim, "外周の幅", "パッドの半径に対する、外周の帯の幅です。この帯から触り始めると外周スクロールになります", "%", &info.rim_width, 5);
    add(GField::RimStartDeg, GGroup::Rim, "回し始めの角度", "外周をなぞって、この角度だけ回すとスクロールが始まります", "°", &info.rim_start_deg, 6);
    add(GField::RimSteps, GGroup::Rim, "スクロール1回あたりの角度刻み", "90°回したときのスクロール回数です。大きいほど細かく動きます", "回/90°", &info.rim_steps, 7);
    if info.long_press_ms.is_some() {
        add(GField::LongPressMs, GGroup::LongPress, "長押しの判定時間", "指を置いたままこの時間が過ぎると、長押しの動作をします", "ms", &info.long_press_ms, 20);
    }
    if info.rotate_step.is_some() {
        add(GField::RotateStep, GGroup::Rotate, "回転1回あたりの角度", "この角度回すごとに、回転の動作を1回します", "°", &info.rotate_step, 19);
    }
    if info.corner_size.is_some() {
        add(GField::CornerSize, GGroup::Corner, "コーナーの大きさ", "パッドの角からこの距離以内がコーナーの領域になります（0.1 mm 単位）", "0.1mm", &info.corner_size, 21);
    }
    if info.edge_width.is_some() {
        add(GField::EdgeWidth, GGroup::Edge, "端の幅", "パッドの端からこの距離以内が端の領域になります（0.1 mm 単位）", "0.1mm", &info.edge_width, 22);
    }
    if info.edge_step.is_some() {
        add(GField::EdgeStep, GGroup::Edge, "端をなぞる距離", "端に沿ってこの距離動くごとに1回動作します（0.1 mm 単位）", "0.1mm", &info.edge_step, 23);
    }
    if info.flick_ms.is_some() {
        add(GField::FlickMs, GGroup::Flick, "はらいと見なす時間", "6 mm をこの時間以内に動かすと、はらったと見なします。長いほど、ゆっくりでも反応します", "ms", &info.flick_ms, 28);
    }
    if info.right_margin.is_some() {
        add(GField::RightMargin, GGroup::Edge, "右側を内側へ広げる", "右の端と右の角の領域を、この距離だけ内側へ広げます（0.1 mm 単位）", "0.1mm", &info.right_margin, 29);
    }
    if info.guard_ms.is_some() {
        add(GField::GuardMs, GGroup::Tuning, "キー操作の直後に無視する時間", "キーを押したあと、この時間内に始まったタッチを無視します（0 で無効）", "ms", &info.guard_ms, 24);
    }
    if info.slow_percent.is_some() {
        add(GField::SlowPercent, GGroup::Tuning, "置いた指の移動量", "指を置いたまま2本目が動いたとき、カーソルを動かす割合です（0 で無効）", "%", &info.slow_percent, 25);
    }
    if info.cursor_inertia.is_some() {
        add(GField::CursorInertia, GGroup::Tuning, "カーソルの慣性", "指を離したあともカーソルが動き続ける強さです（0 で無効）", "%", &info.cursor_inertia, 26);
    }
    if info.scroll_inertia.is_some() {
        add(GField::ScrollInertia, GGroup::Tuning, "スクロールの慣性", "指を離したあともスクロールが続く強さです（0 で無効）", "%", &info.scroll_inertia, 27);
    }
    out
}

pub fn gget(p: &pb::TouchGestureParams, f: GField) -> u32 {
    match f {
        GField::TapMs => p.tap_ms,
        GField::TapMove => p.tap_move,
        GField::DragMs => p.drag_ms,
        GField::ZoomStep => p.zoom_step,
        GField::SwipeMove => p.swipe_move,
        GField::RimWidth => p.rim_width,
        GField::RimStartDeg => p.rim_start_deg,
        GField::RimSteps => p.rim_steps,
        GField::LongPressMs => p.long_press_ms,
        GField::RotateStep => p.rotate_step,
        GField::CornerSize => p.corner_size,
        GField::EdgeWidth => p.edge_width,
        GField::EdgeStep => p.edge_step,
        GField::GuardMs => p.guard_ms,
        GField::SlowPercent => p.slow_percent,
        GField::CursorInertia => p.cursor_inertia,
        GField::ScrollInertia => p.scroll_inertia,
        GField::FlickMs => p.flick_ms,
        GField::RightMargin => p.right_margin,
        GField::Extra => p.extra,
    }
}

pub fn gset(p: &mut pb::TouchGestureParams, f: GField, v: u32) {
    match f {
        GField::TapMs => p.tap_ms = v,
        GField::TapMove => p.tap_move = v,
        GField::DragMs => p.drag_ms = v,
        GField::ZoomStep => p.zoom_step = v,
        GField::SwipeMove => p.swipe_move = v,
        GField::RimWidth => p.rim_width = v,
        GField::RimStartDeg => p.rim_start_deg = v,
        GField::RimSteps => p.rim_steps = v,
        GField::LongPressMs => p.long_press_ms = v,
        GField::RotateStep => p.rotate_step = v,
        GField::CornerSize => p.corner_size = v,
        GField::EdgeWidth => p.edge_width = v,
        GField::EdgeStep => p.edge_step = v,
        GField::GuardMs => p.guard_ms = v,
        GField::SlowPercent => p.slow_percent = v,
        GField::CursorInertia => p.cursor_inertia = v,
        GField::ScrollInertia => p.scroll_inertia = v,
        GField::FlickMs => p.flick_ms = v,
        GField::RightMargin => p.right_margin = v,
        GField::Extra => p.extra = v,
    }
}

/// Range problems and unsupported extra bits. Tap items are checked when tap is built, rim items when rim is
/// built; turning rim on without rim support is a problem of its own (the keyboard would answer NOT_SUPPORTED).
/// The extra mask can only use bits the firmware reports in `TouchGestureInfo.extra`.
pub fn validate_gesture(params: &pb::TouchGestureParams, info: &pb::TouchGestureInfo) -> Vec<(GField, String)> {
    let mut problems = Vec::new();
    for spec in gesture_specs(info) {
        let built = match spec.group {
            GGroup::Rim => info.rim,
            GGroup::Tap => info.tap,
            GGroup::Drag | GGroup::Zoom | GGroup::Swipe | GGroup::LongPress | GGroup::Rotate | GGroup::Corner | GGroup::Edge | GGroup::Flick | GGroup::Tuning => true,
        };
        let v = gget(params, spec.field) as i32;
        if built && (v < spec.min || v > spec.max) {
            problems.push((spec.field, format!("{}は {}〜{} にしてください", gfield_change_label(spec.field), spec.min, spec.max)));
        }
    }
    if params.rim && !info.rim {
        problems.push((GField::RimWidth, "このファームには外周スクロールが入っていません".to_string()));
    }
    let unsupported = params.extra & !info.extra;
    if unsupported != 0 {
        let names: Vec<&str> = ExtraGesture::ALL
            .into_iter()
            .filter(|e| unsupported & e.bit() != 0)
            .map(|e| e.label())
            .collect();
        let message = if names.is_empty() {
            "このファームでは対応していないジェスチャーが選ばれています".to_string()
        } else {
            format!("このファームでは対応していないジェスチャーが選ばれています（{}）", names.join("・"))
        };
        problems.push((GField::Extra, message));
    }
    problems
}

/// What goes on the wire: the whole edit copy (set is a full replace). Without rim support the rim switch is forced
/// off (the firmware refuses `rim = true` then); the other rim values stay as read. Extra bits the firmware does
/// not report are cleared likewise; bits it reports (including bits this app does not name yet) are kept as read.
pub fn gesture_for_send(edit: &pb::TouchGestureParams, info: &pb::TouchGestureInfo) -> pb::TouchGestureParams {
    let mut params = edit.clone();
    if !info.rim {
        params.rim = false;
    }
    if !info.tap {
        params.tap = false;
    }
    params.extra &= info.extra;
    params
}

/// The note about rim scroll's auxiliary coordinates: only when rim scroll is on and built but the latest touch did
/// not carry them (the right half's firmware stage 1). `None` otherwise — including right after loading with no touch.
pub fn rim_notice(g: &pb::TouchGestures, info: &pb::TouchGestureInfo) -> Option<&'static str> {
    let rim_on = g.current.as_ref().is_some_and(|c| c.rim);
    (info.rim && rim_on && !g.rim_samples_seen).then_some("補助座標が届いていません。右側のファーム（段1）を確認してください（パッドを触ってから、この画面を開き直すと判定できます）")
}

// ---------------------------------------------------------------- slider conversion (feel_slider)

/// Conversion between a raw value and the 0–100 feel slider position.
///
/// The standard value sits at 50; min..standard and standard..max are each geometric when the
/// lower end is above 0, or linear when it is 0. Inverted items (smaller raw value = more
/// sensitive/faster) map the smaller raw value to the right (100). When the standard is at an
/// end, the whole range is one segment and the standard's tick stays at that end (0 or 100).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeelSpec {
    pub min: f64,
    pub max: f64,
    pub standard: f64,
    pub inverted: bool,
}

impl FeelSpec {
    pub fn new(min: i32, max: i32, standard: u32, inverted: bool) -> Self {
        let lo = min as f64;
        let hi = (max.max(min)) as f64;
        let standard = (standard as f64).clamp(lo, hi);
        Self { min: lo, max: hi, standard, inverted }
    }

    /// The slider position of the standard value: 50 normally, 0/100 when the standard is at an end.
    pub fn standard_pos(&self) -> f64 {
        let base = if (self.standard - self.min).abs() < 1e-12 {
            0.0
        } else if (self.standard - self.max).abs() < 1e-12 {
            100.0
        } else {
            50.0
        };
        if self.inverted { 100.0 - base } else { base }
    }
}

fn segment_t(x: f64, x0: f64, x1: f64) -> f64 {
    if (x1 - x0).abs() < 1e-12 {
        return 0.0;
    }
    if x0 > 0.0 && x1 > 0.0 && (x1 / x0 - 1.0).abs() > 1e-12 {
        (x / x0).ln() / (x1 / x0).ln()
    } else {
        (x - x0) / (x1 - x0)
    }
}

fn segment_from(t: f64, x0: f64, x1: f64) -> f64 {
    if (x1 - x0).abs() < 1e-12 {
        return x0;
    }
    if x0 > 0.0 && x1 > 0.0 && (x1 / x0 - 1.0).abs() > 1e-12 {
        x0 * (x1 / x0).powf(t)
    } else {
        x0 + t * (x1 - x0)
    }
}

fn base_pos(spec: &FeelSpec, raw: f64) -> f64 {
    let x = raw.clamp(spec.min, spec.max);
    let (a, b, s) = (spec.min, spec.max, spec.standard);
    if (s - a).abs() < 1e-12 || (s - b).abs() < 1e-12 {
        segment_t(x, a, b) * 100.0
    } else if x <= s {
        segment_t(x, a, s) * 50.0
    } else {
        50.0 + segment_t(x, s, b) * 50.0
    }
}

fn base_raw(spec: &FeelSpec, pos: f64) -> f64 {
    let p = pos.clamp(0.0, 100.0);
    let (a, b, s) = (spec.min, spec.max, spec.standard);
    if (s - a).abs() < 1e-12 || (s - b).abs() < 1e-12 {
        segment_from(p / 100.0, a, b)
    } else if p <= 50.0 {
        segment_from(p / 50.0, a, s)
    } else {
        segment_from((p - 50.0) / 50.0, s, b)
    }
}

/// Slider position (0..=100) of a raw value.
pub fn slider_pos(spec: &FeelSpec, raw: u32) -> f64 {
    let p = base_pos(spec, raw as f64);
    if spec.inverted { 100.0 - p } else { p }
}

/// Raw value for a slider position (0..=100), rounded to an integer and clamped to the range.
pub fn slider_raw(spec: &FeelSpec, pos: f64) -> u32 {
    let p = if spec.inverted { 100.0 - pos.clamp(0.0, 100.0) } else { pos.clamp(0.0, 100.0) };
    base_raw(spec, p).round().clamp(spec.min, spec.max) as u32
}

/// Five-band strength position: 0 = とても(left), 1 = left, 2 = 標準, 3 = right, 4 = とても(right).
pub fn strength_band(pos: f64) -> u8 {
    let p = pos.clamp(0.0, 100.0);
    if p < 20.0 {
        0
    } else if p < 40.0 {
        1
    } else if p <= 60.0 {
        2
    } else if p <= 80.0 {
        3
    } else {
        4
    }
}

/// Strength word for a slider position using the item's left and right words.
pub fn strength_label(pos: f64, left: &str, right: &str) -> String {
    match strength_band(pos) {
        0 => format!("とても{left}"),
        1 => left.to_string(),
        2 => "標準".to_string(),
        3 => right.to_string(),
        _ => format!("とても{right}"),
    }
}

/// The firmware's factory values, shown as "標準": the pointer values of `toucan.dtsi`
/// (`&pointer_accel` with the smooth curve, the kept legacy values, `&tcn_xy_scale`) and the scroll
/// ratio of `toucan_runtime_scaler.dtsi`. Ratios are not listed: see the two speed constants.
pub const POINTER_DEFAULTS: [(PField, u32); 15] = [
    (PField::LowGain, 900),
    (PField::HighGain, 2500),
    (PField::MidSpeed, 30),
    (PField::RampWidth, 30),
    (PField::Smoothing, 4),
    (PField::Sensitivity, 500),
    (PField::MinFactor, 900),
    (PField::MaxFactor, 4000),
    (PField::SpeedThreshold, 500),
    (PField::SpeedMax, 2400),
    (PField::YBoost, 1000),
    (PField::XyMul, 1),
    (PField::XyDiv, 1),
    (PField::ScrollMul, 1),
    (PField::ScrollDiv, 20),
];

pub fn pointer_default(field: PField) -> u32 {
    POINTER_DEFAULTS.iter().find(|(f, _)| *f == field).map_or(0, |(_, v)| *v)
}

/// The factory speed of a `mul / div` pair, in thousandths.
pub fn speed_default(mul: PField, div: PField) -> u32 {
    pointer_default(mul) * 1000 / pointer_default(div).max(1)
}

/// The default of a numeric gesture setting (`TCN_GESTURE_NUMBERS`). The four that the firmware
/// leaves off (0) have the value they get when switched on. The rim scroll of protocol 3 has none.
pub fn gesture_default(field: GField) -> Option<u32> {
    Some(match field {
        GField::TapMs => 170,
        GField::TapMove => 44,
        GField::DragMs => 200,
        GField::SwipeMove => 150,
        GField::ZoomStep => 60,
        GField::RotateStep => 20,
        GField::LongPressMs => 500,
        GField::CornerSize => 80,
        GField::EdgeWidth => 40,
        GField::EdgeStep => 50,
        GField::GuardMs => 300,
        GField::SlowPercent => 40,
        GField::CursorInertia => 50,
        GField::ScrollInertia => 50,
        GField::FlickMs => 60,
        GField::RightMargin => 50,
        GField::RimWidth | GField::RimStartDeg | GField::RimSteps | GField::Extra => return None,
    })
}

/// Standard value of a numeric gesture setting inside `min..=max`.
pub fn gesture_standard(field: GField, min: i32, max: i32) -> u32 {
    match gesture_default(field) {
        Some(v) => clamp_i32(v as i32, min, max) as u32,
        None => (((min + max) as f64) / 2.0).round().clamp(min as f64, max as f64) as u32,
    }
}

fn clamp_i32(v: i32, min: i32, max: i32) -> i32 {
    v.clamp(min, max.max(min))
}

/// Whether the raw value of a gesture field runs opposite to the slider (smaller = more sensitive).
pub fn gfield_inverted(field: GField) -> bool {
    matches!(field, GField::ZoomStep | GField::RotateStep | GField::SwipeMove)
}

/// Slider conversion spec of a gesture field from its advertised range.
pub fn gesture_feel(field: GField, specs: &[GSpec]) -> Option<FeelSpec> {
    let spec = specs.iter().find(|s| s.field == field)?;
    let standard = gesture_standard(field, spec.min, spec.max);
    Some(FeelSpec::new(spec.min, spec.max, standard, gfield_inverted(field)))
}


/// The one name of a gesture number: the detail pane, 数値で調整, error messages and the changes list all
/// use it. `gfield_change_label` adds the item where the name alone does not tell which setting it is.
pub fn gfield_label(field: GField) -> &'static str {
    match field {
        GField::TapMs => "タップと見なす長さ",
        GField::TapMove => "指のずれ",
        GField::DragMs => "2回目を待つ時間",
        GField::ZoomStep | GField::RotateStep | GField::SwipeMove | GField::FlickMs => "反応しやすさ",
        GField::RightMargin => "右側を内側へ広げる",
        GField::RimWidth => "帯の幅",
        GField::RimStartDeg => "始まるまで",
        GField::RimSteps => "速さ",
        GField::LongPressMs => "反応するまで",
        GField::CornerSize => "角の広さ",
        GField::EdgeWidth => "端の幅",
        GField::EdgeStep => "端をなぞる距離",
        GField::GuardMs => "無視する時間",
        GField::SlowPercent => "減速中の速さ",
        GField::CursorInertia => "強さ",
        GField::ScrollInertia => "指を離したあとも流れる",
        GField::Extra => "追加のジェスチャー",
    }
}

pub fn gfield_change_label(field: GField) -> String {
    let owner = match field {
        GField::TapMs | GField::TapMove => "1本指タップ",
        GField::DragMs => "タップしてドラッグ",
        GField::ZoomStep => "ピンチ",
        GField::RotateStep => "2本指で回転",
        GField::SwipeMove => "3本指スワイプ",
        GField::RimWidth | GField::RimStartDeg | GField::RimSteps => "外周スクロール",
        GField::LongPressMs => "1本指で長押し",
        GField::GuardMs => "キー入力中はパッドを無視",
        GField::SlowPercent => "2本目の指で減速",
        GField::CursorInertia => "カーソルの慣性",
        GField::ScrollInertia => "2本指スクロール",
        GField::FlickMs => "2本指で横にはらう",
        GField::CornerSize | GField::EdgeWidth | GField::EdgeStep | GField::RightMargin | GField::Extra => return gfield_label(field).to_string(),
    };
    format!("{owner}: {}", gfield_label(field))
}

/// The one name of a cursor setting. The two acceleration curves share names, told apart in the changes list.
pub fn pfield_label(field: PField) -> &'static str {
    match field {
        PField::Sensitivity => "加速の強さ",
        PField::MinFactor | PField::LowGain => "ゆっくり動かしたとき",
        PField::MaxFactor | PField::HighGain => "速く動かしたとき",
        PField::SpeedThreshold | PField::MidSpeed => "加速の始まり",
        PField::SpeedMax => "いちばん速くなるまで",
        PField::YBoost => "縦の動き",
        PField::RampWidth => "立ち上がり",
        PField::Smoothing => "動きのなめらかさ",
        PField::XyMul => "カーソルの速さ（分子）",
        PField::XyDiv => "カーソルの速さ（分母）",
        PField::ScrollMul => "スクロールの速さ（分子）",
        PField::ScrollDiv => "スクロールの速さ（分母）",
    }
}

pub fn pfield_change_label(field: PField) -> String {
    let owner = match field {
        PField::LowGain | PField::HighGain | PField::MidSpeed | PField::RampWidth | PField::Smoothing => "加速（なめらか）",
        PField::Sensitivity | PField::MinFactor | PField::MaxFactor | PField::SpeedThreshold | PField::SpeedMax | PField::YBoost => "加速（従来）",
        PField::XyMul | PField::XyDiv | PField::ScrollMul | PField::ScrollDiv => return pfield_label(field).to_string(),
    };
    format!("{owner}: {}", pfield_label(field))
}

/// The `mul / div` pair inside the ranges whose ratio is closest to `target`; 1/1 wins ties.
pub fn best_ratio(target: f64, mul: (i32, i32), div: (i32, i32)) -> (u32, u32) {
    let (mut best, mut error) = ((mul.0.max(1) as u32, div.0.max(1) as u32), f64::INFINITY);
    for d in div.0.max(1)..=div.1.max(1) {
        let m = ((target * d as f64).round() as i32).clamp(mul.0.max(1), mul.1.max(1));
        let e = (m as f64 / d as f64 - target).abs();
        if e < error - 1e-12 {
            best = (m as u32, d as u32);
            error = e;
        }
    }
    best
}

/// After `moved` changed, drags its partner along so the pair cannot be inverted
/// (low ≤ high, start < end, ramp width ≤ centre speed).
pub fn keep_order(p: &mut pb::PointerParams, moved: PField) {
    match moved {
        PField::MinFactor => p.max_factor = p.max_factor.max(p.min_factor),
        PField::MaxFactor => p.min_factor = p.min_factor.min(p.max_factor),
        PField::LowGain => p.high_gain = p.high_gain.max(p.low_gain),
        PField::HighGain => p.low_gain = p.low_gain.min(p.high_gain),
        PField::SpeedThreshold => p.speed_max = p.speed_max.max(p.speed_threshold + 1),
        PField::SpeedMax => p.speed_threshold = p.speed_threshold.min(p.speed_max.saturating_sub(1)),
        PField::MidSpeed => p.ramp_width = p.ramp_width.min(p.mid_speed),
        PField::RampWidth => p.ramp_width = p.ramp_width.min(p.mid_speed),
        _ => {}
    }
}

// ---------------------------------------------------------------- drafts (unsent diffs)

/// Numeric gesture fields (everything but `GField::Extra`).
pub const G_NUMBER_FIELDS: [GField; 19] = [
    GField::TapMs, GField::TapMove, GField::DragMs, GField::ZoomStep, GField::SwipeMove,
    GField::RimWidth, GField::RimStartDeg, GField::RimSteps,
    GField::RotateStep, GField::LongPressMs, GField::CornerSize, GField::EdgeWidth, GField::EdgeStep,
    GField::GuardMs, GField::SlowPercent, GField::CursorInertia, GField::ScrollInertia,
    GField::FlickMs, GField::RightMargin,
];

/// Numeric pointer fields (everything the pointer params carry as numbers).
pub const P_NUMBER_FIELDS: [PField; 15] = [
    PField::Sensitivity, PField::MinFactor, PField::MaxFactor, PField::SpeedThreshold, PField::SpeedMax,
    PField::YBoost, PField::XyMul, PField::XyDiv, PField::ScrollMul, PField::ScrollDiv,
    PField::LowGain, PField::HighGain, PField::MidSpeed, PField::RampWidth, PField::Smoothing,
];

/// Unsent changes to the touch gesture settings, as a diff over the keyboard's current values.
/// Applying it to a freshly read copy keeps every value the user did not touch, and keeps the
/// draft through a reload or a save of another feature.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GestureDraft {
    pub numbers: BTreeMap<GField, u32>,
    pub bools: BTreeMap<GBool, bool>,
    pub extras: BTreeMap<ExtraGesture, bool>,
}

impl GestureDraft {
    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty() && self.bools.is_empty() && self.extras.is_empty()
    }

    pub fn len(&self) -> usize {
        self.numbers.len() + self.bools.len() + self.extras.len()
    }

    /// The diff between an edit copy and the keyboard's current values.
    pub fn diff(edit: &pb::TouchGestureParams, current: &pb::TouchGestureParams) -> Self {
        let mut d = Self::default();
        for f in G_NUMBER_FIELDS {
            let v = gget(edit, f);
            if v != gget(current, f) {
                d.numbers.insert(f, v);
            }
        }
        for b in GBool::ALL {
            let on = b.get(edit);
            if on != b.get(current) {
                d.bools.insert(b, on);
            }
        }
        for e in ExtraGesture::ALL {
            let on = e.is_on(edit);
            if on != e.is_on(current) {
                d.extras.insert(e, on);
            }
        }
        d
    }

    /// Applies the diff over the keyboard's current values.
    pub fn apply(&self, current: &pb::TouchGestureParams) -> pb::TouchGestureParams {
        let mut p = current.clone();
        for (&f, &v) in &self.numbers {
            gset(&mut p, f, v);
        }
        for (&b, &on) in &self.bools {
            b.set(&mut p, on);
        }
        for (&e, &on) in &self.extras {
            e.set_on(&mut p, on);
        }
        p
    }

    /// Drops entries that no longer differ from the keyboard's values (after a reload or a send).
    pub fn prune(&mut self, current: &pb::TouchGestureParams) {
        self.numbers.retain(|f, v| gget(current, *f) != *v);
        self.bools.retain(|b, on| b.get(current) != *on);
        self.extras.retain(|e, on| e.is_on(current) != *on);
    }

    pub fn set_number(&mut self, field: GField, value: u32, current: &pb::TouchGestureParams) {
        if gget(current, field) == value {
            self.numbers.remove(&field);
        } else {
            self.numbers.insert(field, value);
        }
    }

    pub fn set_bool(&mut self, b: GBool, on: bool, current: &pb::TouchGestureParams) {
        if b.get(current) == on {
            self.bools.remove(&b);
        } else {
            self.bools.insert(b, on);
        }
    }

    pub fn set_extra(&mut self, e: ExtraGesture, on: bool, current: &pb::TouchGestureParams) {
        if e.is_on(current) == on {
            self.extras.remove(&e);
        } else {
            self.extras.insert(e, on);
        }
    }

    /// Removes one change (↺ on a change row).
    pub fn remove(&mut self, change: GestureChange) -> bool {
        match change {
            GestureChange::Number(f) => self.numbers.remove(&f).is_some(),
            GestureChange::Bool(b) => self.bools.remove(&b).is_some(),
            GestureChange::Extra(e) => self.extras.remove(&e).is_some(),
        }
    }
}

/// Unsent changes to the cursor/pointer settings, as a diff over the keyboard's current values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointerDraft {
    pub numbers: BTreeMap<PField, u32>,
    /// Curve override when the acceleration curve is changed.
    pub curve: Option<i32>,
}

impl PointerDraft {
    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty() && self.curve.is_none()
    }

    pub fn len(&self) -> usize {
        self.numbers.len() + usize::from(self.curve.is_some())
    }

    pub fn diff(edit: &pb::PointerParams, current: &pb::PointerParams) -> Self {
        let mut d = Self::default();
        for f in P_NUMBER_FIELDS {
            let v = pget(edit, f);
            if v != pget(current, f) {
                d.numbers.insert(f, v);
            }
        }
        if edit.curve != current.curve {
            d.curve = Some(edit.curve);
        }
        d
    }

    pub fn apply(&self, current: &pb::PointerParams) -> pb::PointerParams {
        let mut p = current.clone();
        for (&f, &v) in &self.numbers {
            pset(&mut p, f, v);
        }
        if let Some(curve) = self.curve {
            p.curve = curve;
        }
        p
    }

    pub fn prune(&mut self, current: &pb::PointerParams) {
        self.numbers.retain(|f, v| pget(current, *f) != *v);
        if self.curve.is_some_and(|c| c == current.curve) {
            self.curve = None;
        }
    }

    pub fn set_number(&mut self, field: PField, value: u32, current: &pb::PointerParams) {
        if pget(current, field) == value {
            self.numbers.remove(&field);
        } else {
            self.numbers.insert(field, value);
        }
    }

    pub fn set_curve(&mut self, curve: i32, current: &pb::PointerParams) {
        if current.curve == curve {
            self.curve = None;
        } else {
            self.curve = Some(curve);
        }
    }

    pub fn remove(&mut self, change: PointerChange) -> bool {
        match change {
            PointerChange::Number(f) => self.numbers.remove(&f).is_some(),
            PointerChange::Curve => self.curve.take().is_some(),
        }
    }
}

/// Number of gesture settings that differ between two parameter sets (same counting as the
/// change list: numbers, bool switches and extra bits).
pub fn gesture_diff_count(a: &pb::TouchGestureParams, b: &pb::TouchGestureParams) -> usize {
    GestureDraft::diff(a, b).len()
}

/// Number of gesture settings the keyboard has but has not saved (お試し中), when current and
/// saved are both present.
pub fn gesture_trial_count(g: &pb::TouchGestures) -> Option<usize> {
    Some(gesture_diff_count(g.current.as_ref()?, g.saved.as_ref()?))
}

/// Number of cursor settings the keyboard has but has not saved (お試し中).
pub fn pointer_trial_count(p: &pb::Pointer) -> Option<usize> {
    Some(PointerDraft::diff(p.current.as_ref()?, p.saved.as_ref()?).len())
}

/// The screen a change belongs to (the change list groups by this).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Screen {
    Keys,
    Combo,
    Macro,
    Gesture,
    Cursor,
}

impl Screen {
    pub const ALL: [Screen; 5] = [Self::Keys, Self::Combo, Self::Macro, Self::Gesture, Self::Cursor];

    pub fn label(self) -> &'static str {
        match self {
            Self::Keys => "キー割り当て",
            Self::Combo => "同時押し",
            Self::Macro => "マクロ",
            Self::Gesture => "ジェスチャー",
            Self::Cursor => "カーソル",
        }
    }
}

/// One changed gesture setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GestureChange {
    Number(GField),
    Bool(GBool),
    Extra(ExtraGesture),
}

/// One changed cursor setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PointerChange {
    Number(PField),
    Curve,
}

/// Identifies one entry of the change list (for the ↺ that undoes only that change).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeId {
    Key { layer_id: u32, position: usize },
    Combo(u32),
    Macro(u32),
    Gesture(GestureChange),
    Cursor(PointerChange),
}

/// One row of the change list (the toolbar tag popover).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub screen: Screen,
    pub id: ChangeId,
    /// Setting label, e.g. "3本指で動かす ↑" or "タップ判定時間".
    pub label: String,
    pub from: String,
    pub to: String,
}

impl ChangeEntry {
    /// "label　from → to"
    pub fn text(&self) -> String {
        format!("{}　{} → {}", self.label, self.from, self.to)
    }
}

fn on_off(v: bool) -> String {
    if v { "オン".into() } else { "オフ".into() }
}

/// The unsent gesture changes as change-list rows (grouped later by `screen`).
pub fn gesture_changes(draft: &GestureDraft, current: &pb::TouchGestureParams, _info: &pb::TouchGestureInfo) -> Vec<ChangeEntry> {
    let mut out = Vec::new();
    for f in G_NUMBER_FIELDS {
        if let Some(&to) = draft.numbers.get(&f) {
            out.push(ChangeEntry {
                screen: Screen::Gesture,
                id: ChangeId::Gesture(GestureChange::Number(f)),
                label: gfield_change_label(f),
                from: gget(current, f).to_string(),
                to: to.to_string(),
            });
        }
    }
    for b in GBool::ALL {
        if let Some(&to) = draft.bools.get(&b) {
            out.push(ChangeEntry {
                screen: Screen::Gesture,
                id: ChangeId::Gesture(GestureChange::Bool(b)),
                label: match b {
                    GBool::ScrollReverse => format!("2本指スクロール: {}", b.label()),
                    GBool::RimReverse => format!("外周スクロール: {}", b.label()),
                    _ => b.label().to_string(),
                },
                from: on_off(b.get(current)),
                to: on_off(to),
            });
        }
    }
    for e in ExtraGesture::ALL {
        if let Some(&to) = draft.extras.get(&e) {
            out.push(ChangeEntry {
                screen: Screen::Gesture,
                id: ChangeId::Gesture(GestureChange::Extra(e)),
                label: e.label().to_string(),
                from: on_off(e.is_on(current)),
                to: on_off(to),
            });
        }
    }
    out
}

/// The unsent cursor changes as change-list rows. Scroll speed lives on the gesture screen, as
/// the design places it there; every other pointer setting belongs to the cursor screen.
pub fn pointer_changes(draft: &PointerDraft, current: &pb::PointerParams, _info: &pb::PointerInfo, _ci: Option<&pb::PointerCurveInfo>) -> Vec<ChangeEntry> {
    let mut out = Vec::new();
    for f in P_NUMBER_FIELDS {
        if let Some(&to) = draft.numbers.get(&f) {
            let screen = if matches!(f, PField::ScrollMul | PField::ScrollDiv) { Screen::Gesture } else { Screen::Cursor };
            out.push(ChangeEntry {
                screen,
                id: ChangeId::Cursor(PointerChange::Number(f)),
                label: pfield_change_label(f),
                from: pget(current, f).to_string(),
                to: to.to_string(),
            });
        }
    }
    if let Some(curve) = draft.curve {
        out.push(ChangeEntry {
            screen: Screen::Cursor,
            id: ChangeId::Cursor(PointerChange::Curve),
            label: "加速の方式".to_string(),
            from: curve_label(current.curve).to_string(),
            to: curve_label(curve).to_string(),
        });
    }
    out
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

/// The first Toucan's firmware (protocol 3): rim scroll instead of the multi-touch gestures.
#[cfg(test)]
pub fn demo_ext_rim(catalog: &crate::model::Catalog) -> ExtData {
    let mut data = demo_ext(catalog);
    data.info.protocol_version = 3;
    let info = data.gesture_info.as_mut().unwrap();
    info.multi_touch = false;
    info.drag = false;
    info.drag_ms = None;
    info.swipe_move = None;
    info.zoom_step = None;
    info.rotate_step = None;
    info.long_press_ms = None;
    info.corner_size = None;
    info.edge_width = None;
    info.edge_step = None;
    info.guard_ms = None;
    info.slow_percent = None;
    info.cursor_inertia = None;
    info.scroll_inertia = None;
    info.first_position = 0;
    info.slots = 0;
    info.flick_ms = None;
    info.right_margin = None;
    info.extra = 0;
    info.rim = true;
    info.rim_width = Some(pb::Range { min: 5, max: 40 });
    info.rim_start_deg = Some(pb::Range { min: 5, max: 90 });
    info.rim_steps = Some(pb::Range { min: 1, max: 32 });
    let rim = pb::TouchGestureParams { tap: true, tap_ms: 180, tap_move: 8, rim: true, rim_width: 20, rim_start_deg: 15, rim_steps: 6, ..Default::default() };
    data.gesture = Some(pb::TouchGestures { saved: Some(pb::TouchGestureParams { tap: false, rim: false, ..rim.clone() }), current: Some(rim), unsaved: true, rim_samples_seen: true });
    data
}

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
        protocol_version: 5,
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
            scroll_div: Some(pb::Range { min: 1, max: 100 }),
        }),
    };
    // Protocol 2 demo: the smooth curve is active; the standard values stay as the inactive curve's memory.
    // The factory values, with one unsaved edit (max_factor is the top of the firmware's range).
    let factory = |f| pointer_default(f);
    let saved = pb::PointerParams {
        sensitivity: factory(PField::Sensitivity), min_factor: factory(PField::MinFactor), max_factor: 3000,
        speed_threshold: factory(PField::SpeedThreshold), speed_max: factory(PField::SpeedMax), y_boost: factory(PField::YBoost),
        xy_mul: factory(PField::XyMul), xy_div: factory(PField::XyDiv), scroll_mul: factory(PField::ScrollMul), scroll_div: factory(PField::ScrollDiv),
        curve: CURVE_SMOOTH, low_gain: factory(PField::LowGain), high_gain: factory(PField::HighGain), mid_speed: factory(PField::MidSpeed),
        ramp_width: factory(PField::RampWidth), smoothing: factory(PField::Smoothing),
    };
    let current = pb::PointerParams { high_gain: 2800, ..saved.clone() };
    ExtData {
        info,
        unsaved: FEATURE_COMBO | FEATURE_MACRO | FEATURE_POINTER | FEATURE_GESTURE,
        combos,
        macros: summaries,
        macro_steps,
        gesture_info: Some(pb::TouchGestureInfo {
            tap: true,
            multi_touch: true,
            drag: true,
            drag_ms: Some(pb::Range { min: 100, max: 500 }),
            swipe_move: Some(pb::Range { min: 40, max: 800 }),
            zoom_step: Some(pb::Range { min: 10, max: 300 }),
            tap_ms: Some(pb::Range { min: 60, max: 350 }),
            tap_move: Some(pb::Range { min: 0, max: 255 }),
            rotate_step: Some(pb::Range { min: 5, max: 90 }),
            long_press_ms: Some(pb::Range { min: 200, max: 1500 }),
            corner_size: Some(pb::Range { min: 30, max: 150 }),
            edge_width: Some(pb::Range { min: 10, max: 100 }),
            edge_step: Some(pb::Range { min: 10, max: 200 }),
            guard_ms: Some(pb::Range { min: 0, max: 1000 }),
            slow_percent: Some(pb::Range { min: 0, max: 100 }),
            cursor_inertia: Some(pb::Range { min: 0, max: 100 }),
            scroll_inertia: Some(pb::Range { min: 0, max: 100 }),
            flick_ms: Some(pb::Range { min: 20, max: 200 }),
            right_margin: Some(pb::Range { min: 0, max: 120 }),
            first_position: 42,
            slots: GESTURE_SLOT_COUNT as u32,
            extra: GESTURE_EXTRA_KNOWN,
            switch_behavior_id: 27,
            ..Default::default()
        }),
        // Saved is the factory state; two edits are only tried on the keyboard.
        gesture: Some({
            let saved = pb::TouchGestureParams {
                tap: true, tap_ms: 170, tap_move: 44, two_finger_tap: true, scroll: true, zoom: true, drag: true, drag_ms: 200, swipe_move: 150, zoom_step: 60,
                extra: ExtraGesture::ThreeFingerTap.bit(),
                rotate_step: 20, long_press_ms: 500, corner_size: 80, edge_width: 40, edge_step: 50, flick_ms: 60, right_margin: 50,
                ..Default::default()
            };
            pb::TouchGestures {
            current: Some(pb::TouchGestureParams { tap_ms: 200, swipe: true, ..saved.clone() }),
            saved: Some(saved),
            unsaved: true,
            rim_samples_seen: false,
        }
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
        assert!(validate_combo(&e, &info, &d.combos).iter().any(|x| x.contains("同時押し 8")));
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
        assert!(validate_pointer(&p, &info, None).iter().any(|(f, m)| *f == PField::XyDiv && m.contains("カーソルの速さ（分母）")));
    }

    #[test]
    fn unsaved_pointer_values_are_reported() {
        assert!(data().pointer.unwrap().unsaved);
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
    fn save_and_discard_dialogs_list_every_target() {
        assert_eq!(discard_summary(false, FEATURE_COMBO), vec!["同時押し: 未保存の変更を戻す"]);
        assert_eq!(discard_summary(true, 0), vec!["キー割り当て: お試し中の変更を戻す（下書きは残ります）"]);
        assert!(discard_summary(false, 0).is_empty());
    }

    #[test]
    fn feature_bits_read_as_screen_names() {
        assert_eq!(feature_names(FEATURE_COMBO | FEATURE_POINTER), "同時押し・カーソル");
        assert_eq!(feature_names(0), "");
    }

    #[test]
    fn multi_touch_numbers_follow_the_reported_ranges() {
        let d = demo_ext(&demo::catalog());
        let mut info = d.gesture_info().unwrap().clone();
        let mut p = d.gesture.clone().unwrap().current.unwrap();
        assert!(validate_gesture(&p, &info).is_empty());
        p.drag_ms = 501;
        p.swipe_move = 19;
        p.zoom_step = 2;
        let bad: Vec<_> = validate_gesture(&p, &info).into_iter().map(|(f, _)| f).collect();
        assert_eq!(bad, vec![GField::DragMs, GField::ZoomStep, GField::SwipeMove]);
        // Firmware with fixed values reports no ranges and sends 0: not shown, not a problem.
        (info.drag_ms, info.swipe_move, info.zoom_step) = (None, None, None);
        (p.drag_ms, p.swipe_move, p.zoom_step) = (0, 0, 0);
        assert!(validate_gesture(&p, &info).is_empty());
    }

    #[test]
    fn gesture_ranges_and_the_rim_notice_follow_the_firmware() {
        let d = demo_ext_rim(&demo::catalog());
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
        assert!(feature_names(FEATURE_GESTURE).contains("ジェスチャー"));
    }

    fn smooth() -> (pb::PointerParams, pb::PointerCurveInfo) {
        let d = data();
        (d.pointer.as_ref().unwrap().saved.clone().unwrap(), d.curve_info.clone().unwrap())
    }

    #[test]
    fn the_demo_is_protocol_2_smooth_with_the_firmware_values() {
        let d = data();
        assert_eq!(d.info.protocol_version, 5);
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
        let (_, ci) = smooth();
        let fields = |curve| active_specs(&info, Some(&ci), curve).iter().map(|s| s.field).collect::<Vec<_>>();
        assert!(fields(CURVE_SMOOTH).contains(&PField::MidSpeed) && !fields(CURVE_SMOOTH).contains(&PField::Sensitivity));
        assert!(fields(CURVE_STANDARD).contains(&PField::Sensitivity) && !fields(CURVE_STANDARD).contains(&PField::MidSpeed));
    }

    #[test]
    fn the_curve_graph_follows_the_firmware_formula() {
        let (p, _) = smooth(); // low 0.9, high 2.5, mid 30, ramp 30 → ramps over 0..60
        assert!((smooth_gain(&p, 0.0) - 0.9).abs() < 1e-5);
        assert!((smooth_gain(&p, 30.0) - 1.7).abs() < 1e-5, "the middle is halfway");
        assert!((smooth_gain(&p, 60.0) - 2.5).abs() < 1e-5);
        assert!((smooth_gain(&p, 500.0) - 2.5).abs() < 1e-5);
        let pts = curve_points(&p, 90.0, 30);
        assert_eq!((pts.len(), pts[0].0, pts[30].0), (31, 0.0, 90.0));
        assert!(pts.windows(2).all(|w| w[1].1 >= w[0].1), "monotonic");
        let (x, y) = curve_extent(&[&p]);
        assert!(x >= 60.0 && y >= 2.5);
        // Standard: a polyline from the minimum factor, flat to the threshold, up to the maximum at the top speed.
        let mut s = p.clone();
        s.curve = CURVE_STANDARD;
        let pts = curve_points(&s, 5000.0, 10);
        assert_eq!(pts[0], (0.0, 0.9));
        assert_eq!(pts[1], (500.0, 0.9));
        assert_eq!(pts[2], (2400.0, 3.0));
    }

    #[test]
    fn every_gesture_item_is_listed_with_the_slots_of_its_actions() {
        assert_eq!(GITEM_LIST.len(), 17);
        // Every action slot belongs to exactly one item, and the slots cover 0..32 once.
        let mut slots: Vec<u32> = GITEM_LIST.iter().flat_map(|i| i.slots.iter().copied()).collect();
        slots.sort_unstable();
        assert_eq!(slots, (0..33).collect::<Vec<_>>());
        assert_eq!(GSLOTS.len(), 33);
        assert_eq!(GSLOTS[0].item, GItem::Tap);
        assert_eq!(GSLOTS[4].item, GItem::LongPress);
        assert_eq!(GSLOTS[5].dir, Some(GDir::Left));
        assert_eq!(GSLOTS[9].dir, Some(GDir::Pinch));
        assert_eq!(GSLOTS[10].dir, Some(GDir::Spread));
        assert_eq!(GSLOTS[13].dir, Some(GDir::TopLeft));
        assert_eq!(GSLOTS[21].dir, Some(GDir::EdgeTopLeft));
        assert_eq!(GSLOTS[30].dir, Some(GDir::Right));
        assert_eq!((GSLOTS[31].item, GSLOTS[31].dir), (GItem::Flick, Some(GDir::Left)));
        // Added gestures are named in Japanese and switch through the extra mask.
        assert_eq!(ExtraGesture::ThreeFingerTap.label(), "3本指でタップ");
        assert_eq!(ExtraGesture::LongPress.bit(), 1 << 2);
        // v5 demo: all items except the first Toucan's rim scroll (rim is false).
        let d = demo_ext(&demo::catalog());
        let info = d.gesture_info.unwrap();
        let items: Vec<GItem> = gitems(&info).iter().map(|i| i.item).collect();
        assert_eq!(items.len(), 16);
        assert!(!items.contains(&GItem::Rim));
        // v3 (the first Toucan): only the tap and the rim scroll.
        let rim = demo_ext_rim(&demo::catalog()).gesture_info.unwrap();
        let items: Vec<GItem> = gitems(&rim).iter().map(|i| i.item).collect();
        assert_eq!(items, vec![GItem::Tap, GItem::Rim]);
        // v4: tap, drag, two-finger tap/scroll/pinch and the three-finger swipe, nothing from extra.
        let mut v4 = info.clone();
        v4.extra = 0;
        v4.slots = 0;
        v4.first_position = 0;
        v4.guard_ms = None;
        v4.slow_percent = None;
        v4.cursor_inertia = None;
        v4.scroll_inertia = None;
        v4.rotate_step = None;
        v4.long_press_ms = None;
        v4.corner_size = None;
        v4.edge_width = None;
        v4.edge_step = None;
        v4.flick_ms = None;
        v4.right_margin = None;
        let items: Vec<GItem> = gitems(&v4).iter().map(|i| i.item).collect();
        assert_eq!(items, vec![GItem::Tap, GItem::Drag, GItem::TwoFingerTap, GItem::Scroll, GItem::Pinch, GItem::ThreeFingerMove]);
        assert_eq!(three_finger_modes(&v4), vec![ThreeFingerMode::Swipe, ThreeFingerMode::Off]);
        assert_eq!(three_finger_modes(&info), vec![ThreeFingerMode::Swipe, ThreeFingerMode::Drag, ThreeFingerMode::Off]);
    }

    #[test]
    fn gesture_slot_positions_follow_first_position_and_slots() {
        let d = demo_ext(&demo::catalog());
        let info = d.gesture_info.unwrap();
        assert_eq!((info.first_position, info.slots), (42, 33));
        assert_eq!(gesture_slot_position(&info, 0), Some(42));
        assert_eq!(gesture_slot_position(&info, 32), Some(74));
        assert_eq!(gesture_slot_position(&info, 33), None);
        assert_eq!(gesture_slot_at(&info, 42).unwrap().item, GItem::Tap);
        assert_eq!(gesture_slot_at(&info, 46).unwrap().slot, 4);
        assert_eq!(gesture_slot_at(&info, 42 + 29).unwrap().item, GItem::TipTap);
        assert!(gesture_slot_at(&info, 41).is_none());
        assert_eq!(gslot_label(6).unwrap(), "3本指で動かす ↑");
        assert_eq!(gslot_label(13).unwrap(), "角をタップ 左上");
        assert_eq!(gslot_label(21).unwrap(), "端をなぞる 上の端 ←");
        // v3 / v4 report no action slots.
        let rim = demo_ext_rim(&demo::catalog()).gesture_info.unwrap();
        assert_eq!(rim.slots, 0);
        assert!(gesture_slot_at(&rim, 42).is_none());
    }

    #[test]
    fn v5_numbers_validate_against_the_reported_ranges() {
        let d = demo_ext(&demo::catalog());
        let info = d.gesture_info().unwrap().clone();
        let ok = d.gesture.as_ref().unwrap().current.clone().unwrap();
        assert!(validate_gesture(&ok, &info).is_empty());
        for (field, v) in [
            (GField::LongPressMs, 199),
            (GField::RotateStep, 4),
            (GField::CornerSize, 151),
            (GField::EdgeWidth, 9),
            (GField::EdgeStep, 201),
            (GField::GuardMs, 1001),
            (GField::SlowPercent, 101),
            (GField::CursorInertia, 101),
            (GField::ScrollInertia, 101),
            (GField::FlickMs, 19),
            (GField::RightMargin, 121),
        ] {
            let mut p = ok.clone();
            gset(&mut p, field, v);
            let problems = validate_gesture(&p, &info);
            assert!(
                problems.iter().any(|(f, m)| *f == field && m.contains(&gfield_change_label(field)) && m.contains("にしてください")),
                "{field:?}: {problems:?}"
            );
        }
        // v4 firmware does not report the new ranges: the fields are not checked (and stay 0).
        let mut v4 = info.clone();
        v4.extra = 0;
        v4.long_press_ms = None;
        v4.rotate_step = None;
        v4.corner_size = None;
        v4.edge_width = None;
        v4.edge_step = None;
        v4.guard_ms = None;
        v4.slow_percent = None;
        v4.cursor_inertia = None;
        v4.scroll_inertia = None;
        v4.flick_ms = None;
        v4.right_margin = None;
        let mut p = ok.clone();
        p.extra = 0;
        p.long_press_ms = 0;
        p.guard_ms = 0;
        assert!(validate_gesture(&p, &v4).is_empty());
        assert!(gesture_specs(&v4).iter().all(|s| !matches!(s.group, GGroup::LongPress | GGroup::Rotate | GGroup::Corner | GGroup::Edge | GGroup::Flick | GGroup::Tuning)));
    }

    #[test]
    fn extra_mask_round_trips_and_unsupported_bits_are_kept_or_rejected() {
        let d = demo_ext(&demo::catalog());
        let info = d.gesture_info().unwrap().clone();
        let mut p = d.gesture.unwrap().current.unwrap();
        // A bit this app does not name yet but the firmware reports as supported stays as read.
        let future = 1 << 20;
        let mut new_fw = info.clone();
        new_fw.extra |= future;
        p.extra |= future;
        let sent = gesture_for_send(&p, &new_fw);
        assert!(sent.extra & future != 0, "an unknown but supported bit must not be cleared");
        assert!(validate_gesture(&p, &new_fw).is_empty());
        // A bit the firmware does not report is a validation problem and is cleared on send.
        let sent = gesture_for_send(&p, &info);
        assert_eq!(sent.extra & future, 0);
        let problems = validate_gesture(&p, &info);
        assert!(problems.iter().any(|(f, m)| *f == GField::Extra && m.contains("対応していない")));
        // Toggling one extra switch preserves every other bit.
        let mut q = p.clone();
        ExtraGesture::ThreeFingerTap.set_on(&mut q, false);
        assert!(!ExtraGesture::ThreeFingerTap.is_on(&q));
        assert_eq!(q.extra & !ExtraGesture::ThreeFingerTap.bit(), p.extra & !ExtraGesture::ThreeFingerTap.bit());
        // The set of extra bits that differ is reported in enum order.
        let mut r = p.clone();
        ExtraGesture::LongPress.set_on(&mut r, false);
        ExtraGesture::TipTap.set_on(&mut r, true);
        assert_eq!(GESTURE_EXTRA_KNOWN, 0x3FF);
    }

    #[test]
    fn conflicting_gestures_are_reported_and_three_finger_is_one_switch() {
        let mut p = pb::TouchGestureParams { swipe: true, ..Default::default() };
        assert!(gesture_conflicts(&p).is_empty());
        set_three_finger_mode(&mut p, ThreeFingerMode::Drag);
        assert!(!p.swipe && ExtraGesture::ThreeFingerDrag.is_on(&p));
        assert_eq!(three_finger_mode(&p), ThreeFingerMode::Drag);
        set_three_finger_mode(&mut p, ThreeFingerMode::Off);
        assert_eq!(three_finger_mode(&p), ThreeFingerMode::Off);
        set_three_finger_mode(&mut p, ThreeFingerMode::Swipe);
        assert!(p.swipe && !ExtraGesture::ThreeFingerDrag.is_on(&p));
        // Both on (e.g. values written by an older app) is reported once on the swipe slots.
        p.swipe = true;
        ExtraGesture::ThreeFingerDrag.set_on(&mut p, true);
        assert_eq!(gesture_conflicts(&p), vec![GestureConflict::ThreeFingerDragReplacesSwipe]);
        // Tip tap and slow movement both start from a resting finger.
        let mut q = pb::TouchGestureParams { slow_percent: 50, ..Default::default() };
        ExtraGesture::TipTap.set_on(&mut q, true);
        assert_eq!(gesture_conflicts(&q), vec![GestureConflict::TipTapAndSlowPercent]);
        assert!(GestureConflict::TipTapAndSlowPercent.message().contains("1本置いたまま"));
        assert!(GestureConflict::TipTapAndSlowPercent.title_gesture().contains("減速"));
        assert!(GestureConflict::TipTapAndSlowPercent.title_cursor().contains("左右をタップ"));
        q.slow_percent = 0;
        assert!(gesture_conflicts(&q).is_empty());
    }

    #[test]
    fn gesture_items_have_summaries_and_draft_trial_states() {
        let snap = crate::demo::snapshot(false);
        let d = demo_ext(&snap.catalog);
        let info = d.gesture_info().unwrap().clone();
        let cur = d.gesture.as_ref().unwrap().current.clone().unwrap();
        let saved = d.gesture.as_ref().unwrap().saved.clone().unwrap();
        let bindings = &snap.keymap.layers[0].bindings;
        let layers = snap.layer_list();
        assert!(matches!(gitem_summary(GItem::Tap, &cur, &info, bindings, &snap.catalog, &layers), GSummary::One(_)));
        assert_eq!(gitem_summary(GItem::Pinch, &cur, &info, bindings, &snap.catalog, &layers), GSummary::Many(2));
        assert_eq!(gitem_summary(GItem::Scroll, &cur, &info, bindings, &snap.catalog, &layers), GSummary::FixedOn);
        let mut off = cur.clone();
        GestureSwitch::Tap.set_on(&mut off, false);
        assert_eq!(gitem_summary(GItem::Tap, &off, &info, bindings, &snap.catalog, &layers), GSummary::Off);
        // RPC 4 reports no action slots: an enabled item shows the fixed name オン.
        let mut v4 = info.clone();
        v4.slots = 0;
        assert_eq!(gitem_summary(GItem::Tap, &cur, &v4, bindings, &snap.catalog, &layers), GSummary::FixedOn);
        // No slot set → 割り当てなし.
        let mut on = cur.clone();
        ExtraGesture::LongPress.set_on(&mut on, true);
        let blank = vec![BehaviorBinding::default(); 73];
        assert_eq!(gitem_summary(GItem::LongPress, &on, &info, &blank, &snap.catalog, &layers), GSummary::NoneSet);
        assert_eq!(GSummary::Many(2).text(), "2つ設定");
        // State: edit differs from current → Draft; current differs from saved → Trial; else Saved.
        let mut edit = cur.clone();
        edit.long_press_ms += 10;
        assert_eq!(gitem_state(GItem::LongPress, &edit, &cur, &saved), ItemState::Draft);
        assert_eq!(gitem_state(GItem::ThreeFingerMove, &cur, &cur, &saved), ItemState::Trial);
        assert_eq!(gitem_state(GItem::Tap, &cur, &cur, &saved), ItemState::Trial);
        assert_eq!(gitem_state(GItem::TwoFingerTap, &cur, &cur, &saved), ItemState::Saved);
        // Fixed actions have no action rows; three-finger swipe has rows, drag does not.
        assert!(!gitem_has_actions(GItem::Scroll, &cur, &info));
        assert!(gitem_has_actions(GItem::Tap, &cur, &info));
        assert!(gitem_has_actions(GItem::ThreeFingerMove, &cur, &info));
        let mut drag = cur.clone();
        set_three_finger_mode(&mut drag, ThreeFingerMode::Drag);
        assert!(!gitem_has_actions(GItem::ThreeFingerMove, &drag, &info));
        assert_eq!(gitem_summary(GItem::ThreeFingerMove, &drag, &info, bindings, &snap.catalog, &layers), GSummary::FixedOn);
    }

    #[test]
    fn gesture_and_pointer_drafts_are_diffs_that_survive_reloads() {
        let d = demo_ext(&demo::catalog());
        let info = d.gesture_info().unwrap().clone();
        let g = d.gesture.clone().unwrap();
        let current = g.current.clone().unwrap();
        let mut edit = current.clone();
        edit.tap_ms = 220;
        ExtraGesture::TipTap.set_on(&mut edit, true);
        edit.scroll_reverse = true;
        let draft = GestureDraft::diff(&edit, &current);
        assert_eq!(draft.len(), 3);
        assert_eq!(draft.numbers.get(&GField::TapMs), Some(&220));
        assert_eq!(draft.extras.get(&ExtraGesture::TipTap), Some(&true));
        assert_eq!(draft.bools.get(&GBool::ScrollReverse), Some(&true));
        // Applying over a freshly read current keeps unrelated values, including an unknown extra bit.
        let mut fresh = current.clone();
        fresh.extra |= 1 << 20;
        fresh.tap_ms = 170;
        let applied = draft.apply(&fresh);
        assert_eq!(applied.tap_ms, 220);
        assert!(ExtraGesture::TipTap.is_on(&applied));
        assert_eq!(applied.extra & (1 << 20), 1 << 20);
        // A reload where the keyboard already has the draft values drops the drafts that match.
        let mut kept = draft.clone();
        kept.prune(&applied);
        assert!(kept.is_empty(), "everything already matches");
        let mut partial = draft.clone();
        partial.prune(&current);
        assert_eq!(partial.len(), 3, "nothing changed on the keyboard yet");
        // Going back to the keyboard's value removes the entry.
        let mut back = GestureDraft::diff(&edit, &current);
        back.set_number(GField::TapMs, current.tap_ms, &current);
        assert!(!back.numbers.contains_key(&GField::TapMs));
        assert!(back.remove(GestureChange::Extra(ExtraGesture::TipTap)));
        assert_eq!(back.len(), 1);
        // Change list rows carry screen, from and to.
        let changes = gesture_changes(&draft, &current, &info);
        assert!(changes.iter().any(|c| c.screen == Screen::Gesture && c.id == ChangeId::Gesture(GestureChange::Number(GField::TapMs)) && c.text().contains("200 → 220")));
        assert!(changes.iter().any(|c| c.label == "左右をタップ" && c.to == "オン"));
        assert_eq!(gesture_diff_count(&edit, &current), 3);
        // Pointer draft: scroll speed belongs to the gesture screen, other settings to the cursor screen.
        let p = d.pointer.clone().unwrap();
        let pcur = p.current.clone().unwrap();
        let mut pedit = pcur.clone();
        pedit.scroll_mul = 2;
        pedit.high_gain += 100;
        let pd = PointerDraft::diff(&pedit, &pcur);
        assert_eq!(pd.len(), 2);
        let pchanges = pointer_changes(&pd, &pcur, d.pointer_info().unwrap(), d.curve_info());
        assert!(pchanges.iter().any(|c| c.screen == Screen::Gesture && c.label.contains("スクロール")));
        assert!(pchanges.iter().any(|c| c.screen == Screen::Cursor && c.label == "加速（なめらか）: 速く動かしたとき"));
        let papplied = pd.apply(&pcur);
        assert_eq!((papplied.scroll_mul, papplied.high_gain), (2, pcur.high_gain + 100));
        let mut pkept = pd.clone();
        pkept.prune(&pcur);
        assert_eq!(pkept.len(), 2);
        pkept.prune(&papplied);
        assert!(pkept.is_empty());
    }

    #[test]
    fn feel_slider_round_trips_inverts_and_handles_a_standard_at_an_end() {
        // Standard in the middle sits at 50; min..standard and standard..max are geometric.
        let spec = FeelSpec::new(60, 350, 170, false);
        assert!((spec.standard_pos() - 50.0).abs() < 1e-9);
        assert!((slider_pos(&spec, 170) - 50.0).abs() < 1e-9);
        for raw in [60, 61, 100, 170, 171, 250, 350] {
            assert_eq!(slider_raw(&spec, slider_pos(&spec, raw)), raw);
        }
        assert!(slider_pos(&spec, 350) > 50.0);
        let expect = (60.0f64 * 170.0).sqrt().round() as u32;
        assert_eq!(slider_raw(&spec, 25.0), expect);
        // Inverted: the smaller raw value is on the right.
        let inv = FeelSpec::new(10, 300, 60, true);
        assert!((inv.standard_pos() - 50.0).abs() < 1e-9);
        assert!(slider_pos(&inv, 10) > 90.0);
        assert!(slider_pos(&inv, 300) < 1.0);
        for raw in [10, 11, 60, 61, 150, 300] {
            assert_eq!(slider_raw(&inv, slider_pos(&inv, raw)), raw);
        }
        // min == 0: linear segments.
        let zero = FeelSpec::new(0, 100, 50, false);
        assert!((slider_pos(&zero, 25) - 25.0).abs() < 1e-9);
        assert_eq!(slider_raw(&zero, 25.0), 25);
        // Standard at an end: the whole range is one segment and the tick stays at that end.
        let edge = FeelSpec::new(0, 1000, 0, false);
        assert!((edge.standard_pos() - 0.0).abs() < 1e-9);
        assert!((slider_pos(&edge, 250) - 25.0).abs() < 1e-9);
        for raw in [0, 1, 250, 500, 1000] {
            assert_eq!(slider_raw(&edge, slider_pos(&edge, raw)), raw);
        }
        let edge_inv = FeelSpec::new(0, 1000, 0, true);
        assert!((edge_inv.standard_pos() - 100.0).abs() < 1e-9);
        assert!((slider_pos(&edge_inv, 0) - 100.0).abs() < 1e-9);
        // Strength words.
        assert_eq!(strength_label(10.0, "遅い", "速い"), "とても遅い");
        assert_eq!(strength_label(30.0, "遅い", "速い"), "遅い");
        assert_eq!(strength_label(50.0, "遅い", "速い"), "標準");
        assert_eq!(strength_label(70.0, "遅い", "速い"), "速い");
        assert_eq!(strength_label(90.0, "遅い", "速い"), "とても速い");
        // Standards: the firmware defaults where it has them, else the middle of the advertised range.
        assert_eq!(gesture_standard(GField::TapMs, 60, 350), 170);
        assert_eq!(gesture_standard(GField::SwipeMove, 20, 1000), 150);
        assert_eq!(gesture_standard(GField::LongPressMs, 200, 1500), 500);
        assert_eq!(gesture_standard(GField::RotateStep, 5, 90), 20);
        assert_eq!(gesture_standard(GField::RimWidth, 10, 40), 25);
        // gesture_feel reads the advertised range and the item's inversion.
        let d = demo_ext(&demo::catalog());
        let specs = gesture_specs(d.gesture_info().unwrap());
        let feel = gesture_feel(GField::ZoomStep, &specs).unwrap();
        assert!(feel.inverted && (feel.standard_pos() - 50.0).abs() < 1e-9);
        assert!(slider_pos(&feel, 3) > slider_pos(&feel, 100));
        let tap = gesture_feel(GField::TapMs, &specs).unwrap();
        assert!(!tap.inverted && (tap.standard_pos() - 50.0).abs() < 1e-9);
        assert_eq!(gesture_feel(GField::GuardMs, &specs).unwrap().min, 0.0);
    }

    #[test]
    fn change_list_groups_by_screen_and_trial_counts_are_known() {
        let d = demo_ext(&demo::catalog());
        let g = d.gesture.clone().unwrap();
        let cur = g.current.clone().unwrap();
        let mut edit = cur.clone();
        edit.tap_ms = 200;
        let draft = GestureDraft::diff(&edit, &cur);
        let mut entries = gesture_changes(&draft, &cur, d.gesture_info().unwrap());
        let p = d.pointer.clone().unwrap();
        let pcur = p.current.clone().unwrap();
        let mut pedit = pcur.clone();
        pedit.scroll_mul = 2;
        pedit.high_gain += 100;
        let pd = PointerDraft::diff(&pedit, &pcur);
        entries.extend(pointer_changes(&pd, &pcur, d.pointer_info().unwrap(), d.curve_info()));
        // The demo has unsaved gesture and pointer settings; the count follows current vs saved.
        assert_eq!(gesture_trial_count(&g), Some(gesture_diff_count(&cur, g.saved.as_ref().unwrap())));
        assert!(gesture_trial_count(&g).unwrap() > 0);
        assert!(pointer_trial_count(&p).unwrap() > 0);
    }
}

#[cfg(test)]
mod ratio_tests {
    use super::*;

    #[test]
    fn the_nearest_ratio_is_picked_and_pairs_stay_ordered() {
        assert_eq!(best_ratio(1.0, (1, 100), (1, 100)), (1, 1));
        assert_eq!(best_ratio(0.5, (1, 100), (1, 100)), (1, 2));
        assert_eq!(best_ratio(3.0, (1, 4), (1, 4)), (3, 1));
        assert_eq!(best_ratio(100.0, (1, 4), (1, 4)), (4, 1));
        let mut p = pb::PointerParams { low_gain: 900, high_gain: 500, mid_speed: 10, ramp_width: 30, ..Default::default() };
        keep_order(&mut p, PField::LowGain);
        keep_order(&mut p, PField::RampWidth);
        assert_eq!((p.high_gain, p.ramp_width), (900, 10));
    }
}

#[cfg(test)]
mod default_tests {
    use super::*;

    const BOARD: &str = include_str!("../../../boards/shields/toucan/toucan.dtsi");
    const SCALERS: &str = include_str!("../../../firmware/dts/input/toucan_runtime_scaler.dtsi");
    const HEADER: &str = include_str!("../../../firmware/include/toucan/touch_gestures.h");

    /// `name = <value>;` of the first such property after `node`.
    fn property(source: &str, node: &str, name: &str) -> u32 {
        let body = &source[source.find(node).unwrap_or_else(|| panic!("{node}"))..];
        body.lines()
            .find_map(|l| l.trim().strip_prefix(name)?.trim_start().strip_prefix("= <")?.split('>').next()?.parse().ok())
            .unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn pointer_defaults_match_the_devicetree() {
        for (field, name) in [
            (PField::LowGain, "low-gain"),
            (PField::HighGain, "high-gain"),
            (PField::MidSpeed, "mid-speed"),
            (PField::RampWidth, "ramp-width"),
            (PField::Smoothing, "smoothing"),
            (PField::Sensitivity, "sensitivity"),
            (PField::MinFactor, "min-factor"),
            (PField::MaxFactor, "max-factor"),
            (PField::SpeedThreshold, "speed-threshold"),
            (PField::SpeedMax, "speed-max"),
            (PField::YBoost, "y-boost"),
        ] {
            assert_eq!(pointer_default(field), property(BOARD, "&pointer_accel {", name), "{name}");
        }
        assert_eq!(pointer_default(PField::XyMul), property(BOARD, "&tcn_xy_scale {", "default-mul"));
        assert_eq!(pointer_default(PField::XyDiv), property(BOARD, "&tcn_xy_scale {", "default-div"));
        assert_eq!(pointer_default(PField::ScrollMul), property(SCALERS, "tcn_scroll_scale:", "default-mul"));
        assert_eq!(pointer_default(PField::ScrollDiv), property(SCALERS, "tcn_scroll_scale:", "default-div"));
    }

    #[test]
    fn gesture_defaults_match_the_firmware_header() {
        let table = &HEADER[HEADER.find("#define TCN_GESTURE_NUMBERS(X)").unwrap()..HEADER.find("#define TCN_GESTURE_FLAGS(X)").unwrap()];
        let mut seen = 0;
        for line in table.lines() {
            let Some(row) = line.trim().strip_prefix("X(").and_then(|r| r.split(')').next()) else { continue };
            let parts: Vec<&str> = row.split(',').map(str::trim).collect();
            let Ok(default) = parts[3].parse::<u32>() else { continue };
            let field = match parts[0] {
                "tap_ms" => GField::TapMs,
                "tap_move" => GField::TapMove,
                "drag_ms" => GField::DragMs,
                "swipe_move" => GField::SwipeMove,
                "zoom_step" => GField::ZoomStep,
                "rotate_step" => GField::RotateStep,
                "long_press_ms" => GField::LongPressMs,
                "corner_size" => GField::CornerSize,
                "edge_width" => GField::EdgeWidth,
                "edge_step" => GField::EdgeStep,
                "guard_ms" => GField::GuardMs,
                "slow_percent" => GField::SlowPercent,
                "cursor_inertia" => GField::CursorInertia,
                "scroll_inertia" => GField::ScrollInertia,
                "flick_ms" => GField::FlickMs,
                "right_margin" => GField::RightMargin,
                other => panic!("unknown gesture number {other}"),
            };
            if default != 0 {
                assert_eq!(gesture_default(field), Some(default), "{}", parts[0]);
            }
            seen += 1;
        }
        assert_eq!(seen, 16);
    }
}
