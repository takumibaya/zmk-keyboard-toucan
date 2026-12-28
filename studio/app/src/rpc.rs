//! Client side of the firmware's custom RPC (`toucan__studio`, proto in `proto/toucan/studio.proto`).
//!
//! Layers, bottom to top:
//! - [`CustomLink`]: the custom call of the (vendored) `StudioClient` — list subsystems, send a payload.
//! - [`Session`]: wraps `toucan.studio.Request/Response`, resolves errors, retries `BUSY`.
//! - [`Device`] + the typed functions below: combo paging, macro chunking, pointer, save/discard.
//!
//! Everything above `CustomLink` is generic over [`Device`], so paging, chunking, BUSY retry and error
//! conversion are unit-tested against an in-memory fake without Bluetooth.

use prost::Message;
use std::io::{Read, Write};
use std::time::Duration;
use zmk_studio_api::proto::zmk::meta::ErrorConditions;
use zmk_studio_api::{ClientError, StudioClient};

#[allow(dead_code, clippy::all)]
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/toucan.studio.rs"));
}

use pb::request::Op;
use pb::response::Result as Res;

pub const SUBSYSTEM: &str = "toucan__studio";
/// The newest protocol the app speaks. Older firmware is still accepted: 3 added touch gestures (tap, rim
/// scroll, later multi-touch), 4 added multi-touch gestures and drag, 5 adds the extra gesture switches in
/// `TouchGestureParams.extra`, their numeric settings, and the 31 gesture action slots in the keymap.
/// Versions 3 and 4 keep the protocol-5 fields at their defaults (0 / false). Unknown feature bits and
/// unknown fields are ignored.
pub const PROTOCOL_VERSION: u32 = 5;
pub const BUSY_RETRIES: u32 = 5;
pub const BUSY_WAIT: Duration = Duration::from_millis(200);

pub const FEATURE_COMBO: u32 = pb::Feature::Combo as u32;
pub const FEATURE_MACRO: u32 = pb::Feature::Macro as u32;
pub const FEATURE_POINTER: u32 = pb::Feature::Pointer as u32;
pub const FEATURE_GESTURE: u32 = pb::Feature::Gesture as u32;

#[derive(Clone, Debug, PartialEq)]
pub enum RpcError {
    /// No `toucan__studio` subsystem (firmware without the extension, `RPC_NOT_FOUND`).
    NotSupported,
    /// The firmware speaks another protocol version.
    Version(u32),
    /// Studio is locked (`UNLOCK_REQUIRED`).
    Locked,
    /// The firmware refused the request (`Error{code, field, index}`).
    Device(pb::Error),
    /// Transport or timeout; the connection should be treated as lost.
    Comm(String),
    /// A response that does not fit the request.
    Protocol(String),
}

impl From<ClientError> for RpcError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Meta(ErrorConditions::RpcNotFound) => Self::NotSupported,
            ClientError::Meta(ErrorConditions::UnlockRequired) => Self::Locked,
            other => Self::Comm(other.to_string()),
        }
    }
}

/// Which message the `field` of an `Error` refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctx {
    Combo,
    Macro,
    Pointer,
    Gesture,
    Other,
}

fn field_name(ctx: Ctx, field: u32) -> Option<&'static str> {
    Some(match (ctx, field) {
        (Ctx::Combo, 1) => "番号",
        (Ctx::Combo, 2) => "キー位置",
        (Ctx::Combo, 3) => "割り当て",
        (Ctx::Combo, 4) => "タイムアウト",
        (Ctx::Combo, 5) => "前の入力からの待ち時間",
        (Ctx::Combo, 6) => "レイヤー",
        (Ctx::Combo, 7) => "スロー解除",
        (Ctx::Macro, 1) => "動作",
        (Ctx::Macro, 2) => "割り当て",
        (Ctx::Macro, 3) => "待ち時間",
        (Ctx::Macro, 4) => "タップ時間",
        (Ctx::Pointer, 1) => "感度",
        (Ctx::Pointer, 2) => "最小倍率",
        (Ctx::Pointer, 3) => "最大倍率",
        (Ctx::Pointer, 4) => "加速開始速度",
        (Ctx::Pointer, 5) => "加速最大速度",
        (Ctx::Pointer, 6) => "Y方向ブースト",
        (Ctx::Pointer, 7) => "カーソル倍率（分子）",
        (Ctx::Pointer, 8) => "カーソル倍率（分母）",
        (Ctx::Pointer, 9) => "スクロール倍率（分子）",
        (Ctx::Pointer, 10) => "スクロール倍率（分母）",
        (Ctx::Pointer, 11) => "加速の方式",
        (Ctx::Pointer, 12) => "ゆっくりの速さ",
        (Ctx::Pointer, 13) => "最大の速さ",
        (Ctx::Pointer, 14) => "加速が効き始める中心",
        (Ctx::Pointer, 15) => "立ち上がりのゆるやかさ",
        (Ctx::Pointer, 16) => "なめらかさ",
        (Ctx::Gesture, 1) => "タップでクリック",
        (Ctx::Gesture, 2) => "タップ判定時間",
        (Ctx::Gesture, 3) => "タップ中の移動許容量",
        (Ctx::Gesture, 4) => "外周スクロール",
        (Ctx::Gesture, 5) => "外周の幅",
        (Ctx::Gesture, 6) => "回し始めの角度",
        (Ctx::Gesture, 7) => "スクロール1回あたりの角度刻み",
        (Ctx::Gesture, 8) => "向きを反転",
        (Ctx::Gesture, 9) => "2本指タップで右クリック",
        (Ctx::Gesture, 10) => "2本指スクロール",
        (Ctx::Gesture, 11) => "スクロールの向きを反転",
        (Ctx::Gesture, 12) => "ピンチで拡大・縮小",
        (Ctx::Gesture, 13) => "3本指スワイプ",
        (Ctx::Gesture, 14) => "ダブルタップでドラッグ",
        (Ctx::Gesture, 15) => "2回目のタップを待つ時間",
        (Ctx::Gesture, 16) => "3本指スワイプが反応するまでの距離",
        (Ctx::Gesture, 17) => "ピンチの1段階に必要な動き",
        (Ctx::Gesture, 18) => "追加のジェスチャー",
        (Ctx::Gesture, 19) => "回転1回あたりの角度",
        (Ctx::Gesture, 20) => "長押しの判定時間",
        (Ctx::Gesture, 21) => "コーナーの大きさ",
        (Ctx::Gesture, 22) => "端の幅",
        (Ctx::Gesture, 23) => "端をなぞる距離",
        (Ctx::Gesture, 24) => "キー操作の直後に無視する時間",
        (Ctx::Gesture, 25) => "置いた指の移動量",
        (Ctx::Gesture, 26) => "カーソルの慣性",
        (Ctx::Gesture, 27) => "スクロールの慣性",
        _ => return None,
    })
}

/// Japanese text for a firmware error, naming the failing field and element when the firmware says which.
pub fn error_text(ctx: Ctx, error: &pb::Error) -> String {
    use pb::ErrorCode as C;
    let code = C::try_from(error.code).unwrap_or(C::Unspecified);
    let base = match code {
        C::Unspecified => "不明なエラーです",
        C::Invalid => "リクエストの内容が不正です",
        C::OutOfRange if ctx == Ctx::Gesture && error.field == 18 => {
            "このファームでは対応していないジェスチャーが含まれています"
        }
        C::OutOfRange => "値が範囲外です",
        C::Duplicate => "同じキーの組み合わせの同時押しが、重なるレイヤーにすでにあります",
        C::Protected => "Studio ロック解除に使う同時押しのため、変更できません",
        C::Busy => {
            "キーが押されているため処理できませんでした。キーを離してからもう一度試してください"
        }
        C::NoSpace => "マクロが大きすぎます（動作数の上限を超えています）",
        C::NotFound => "その番号の項目がありません",
        C::NotSupported if ctx == Ctx::Gesture && error.field == 4 => {
            "このファームには外周スクロールが入っていません"
        }
        C::NotSupported => "このファームでは対応していない操作です",
        C::Storage => "キーボードの保存領域に書き込めませんでした",
    };
    let mut place = Vec::new();
    if let Some(name) = field_name(ctx, error.field) {
        place.push(name.to_string());
    }
    if error.index > 0
        || (error.field != 0
            && matches!(code, C::OutOfRange | C::Invalid | C::NoSpace)
            && ctx == Ctx::Macro)
    {
        match ctx {
            Ctx::Combo if error.field == 2 => place.push(format!("{}番目", error.index + 1)),
            Ctx::Macro => place.push(format!("手順 {}", error.index + 1)),
            _ => {}
        }
    }
    if place.is_empty() {
        base.to_string()
    } else {
        format!("{base}（{}）", place.join("・"))
    }
}

impl RpcError {
    pub fn text(&self, ctx: Ctx) -> String {
        match self {
            Self::NotSupported => {
                "このファームは独自RPC（toucan__studio）に対応していません".into()
            }
            Self::Version(v) => format!(
                "このファームのRPC版（{v}）にアプリが対応していません（対応: {PROTOCOL_VERSION}）"
            ),
            Self::Locked => "キーボード側で編集が許可されていません".into(),
            Self::Device(e) => error_text(ctx, e),
            Self::Comm(m) => format!("通信できませんでした（{m}）"),
            Self::Protocol(m) => format!("想定外の応答です（{m}）"),
        }
    }
}

// ---------------------------------------------------------------- custom link

/// The custom-call surface of a Studio connection.
pub trait CustomLink {
    fn list_subsystems(&mut self) -> Result<Vec<(u32, String)>, RpcError>;
    fn call(&mut self, index: u32, payload: Vec<u8>) -> Result<Vec<u8>, RpcError>;
}

impl<T: Read + Write> CustomLink for StudioClient<T> {
    fn list_subsystems(&mut self) -> Result<Vec<(u32, String)>, RpcError> {
        Ok(self
            .list_custom_subsystems()?
            .into_iter()
            .map(|s| (s.index, s.identifier))
            .collect())
    }

    fn call(&mut self, index: u32, payload: Vec<u8>) -> Result<Vec<u8>, RpcError> {
        Ok(self.call_custom(index, payload)?)
    }
}

/// Resolves the subsystem index by name (it can change per build and per boot, so every connection asks again).
/// `Ok(None)` means the firmware has no `toucan__studio`, including firmware without the custom RPC at all.
pub fn resolve_index(link: &mut impl CustomLink) -> Result<Option<u32>, RpcError> {
    match link.list_subsystems() {
        Ok(list) => Ok(list
            .into_iter()
            .find(|(_, name)| name == SUBSYSTEM)
            .map(|(index, _)| index)),
        Err(RpcError::NotSupported) => Ok(None),
        Err(other) => Err(other),
    }
}

// ---------------------------------------------------------------- session

/// What the typed functions need: send one op, get one result. Errors from the firmware arrive as `Err`.
pub trait Device {
    fn send(&mut self, op: Op) -> Result<Res, RpcError>;
}

pub struct Session<'a, L: CustomLink> {
    pub link: &'a mut L,
    pub index: u32,
    pub busy_wait: Duration,
}

impl<'a, L: CustomLink> Session<'a, L> {
    pub fn new(link: &'a mut L, index: u32) -> Self {
        Self {
            link,
            index,
            busy_wait: BUSY_WAIT,
        }
    }
}

impl<L: CustomLink> Device for Session<'_, L> {
    /// Sends the request; on `BUSY` waits ~200 ms and sends the same request again, up to [`BUSY_RETRIES`] times.
    /// Every mutating op is "make this exactly so", so a repeated request is safe.
    fn send(&mut self, op: Op) -> Result<Res, RpcError> {
        let payload = pb::Request { op: Some(op) }.encode_to_vec();
        for attempt in 0..=BUSY_RETRIES {
            let bytes = self.link.call(self.index, payload.clone())?;
            let response = pb::Response::decode(bytes.as_slice())
                .map_err(|e| RpcError::Protocol(e.to_string()))?;
            match response.result {
                Some(Res::Error(e))
                    if e.code == pb::ErrorCode::Busy as i32 && attempt < BUSY_RETRIES =>
                {
                    std::thread::sleep(self.busy_wait)
                }
                Some(Res::Error(e)) => return Err(RpcError::Device(e)),
                Some(other) => return Ok(other),
                None => return Err(RpcError::Protocol("空の応答".into())),
            }
        }
        unreachable!("the last attempt always returns")
    }
}

fn unexpected(result: Res) -> RpcError {
    let name = format!("{result:?}");
    RpcError::Protocol(name.split('(').next().unwrap_or("?").to_string())
}

// ---------------------------------------------------------------- typed operations

pub fn get_info(d: &mut impl Device) -> Result<pb::Info, RpcError> {
    match d.send(Op::GetInfo(pb::Empty {}))? {
        Res::Info(info) if (1..=PROTOCOL_VERSION).contains(&info.protocol_version) => Ok(info),
        Res::Info(info) => Err(RpcError::Version(info.protocol_version)),
        other => Err(unexpected(other)),
    }
}

pub fn get_changes(d: &mut impl Device) -> Result<u32, RpcError> {
    match d.send(Op::GetChanges(pb::Empty {}))? {
        Res::Changes(c) => Ok(c.unsaved),
        other => Err(unexpected(other)),
    }
}

/// Persists the given feature bits; returns the bits still unsaved.
pub fn save(d: &mut impl Device, features: u32) -> Result<u32, RpcError> {
    match d.send(Op::Save(pb::Mask { features }))? {
        Res::Changes(c) => Ok(c.unsaved),
        other => Err(unexpected(other)),
    }
}

/// Reverts the given feature bits to their saved state; returns the bits still unsaved.
pub fn discard(d: &mut impl Device, features: u32) -> Result<u32, RpcError> {
    match d.send(Op::Discard(pb::Mask { features }))? {
        Res::Changes(c) => Ok(c.unsaved),
        other => Err(unexpected(other)),
    }
}

/// Every used (or DT-deleted) combo slot, following `next_slot` page by page.
pub fn list_combos_all(d: &mut impl Device) -> Result<Vec<pb::Combo>, RpcError> {
    let mut all = Vec::new();
    let mut start = 0;
    loop {
        match d.send(Op::ListCombos(pb::ListCombosRequest { start_slot: start }))? {
            Res::Combos(page) => {
                all.extend(page.combos);
                if page.next_slot >= page.total_slots {
                    return Ok(all);
                }
                if page.next_slot <= start {
                    return Err(RpcError::Protocol("ページが進みません".into()));
                }
                start = page.next_slot;
            }
            other => return Err(unexpected(other)),
        }
    }
}

fn combo_result(result: Res) -> Result<pb::Combo, RpcError> {
    match result {
        Res::Combo(c) => Ok(c),
        other => Err(unexpected(other)),
    }
}

pub fn set_combo(d: &mut impl Device, combo: pb::Combo) -> Result<pb::Combo, RpcError> {
    combo_result(d.send(Op::SetCombo(pb::SetComboRequest { combo: Some(combo) }))?)
}

pub fn delete_combo(d: &mut impl Device, slot: u32) -> Result<pb::Combo, RpcError> {
    combo_result(d.send(Op::DeleteCombo(pb::SlotRequest { slot }))?)
}

pub fn restore_combo(d: &mut impl Device, slot: u32) -> Result<pb::Combo, RpcError> {
    combo_result(d.send(Op::RestoreCombo(pb::SlotRequest { slot }))?)
}

pub fn list_macros(d: &mut impl Device) -> Result<Vec<pb::MacroSummary>, RpcError> {
    match d.send(Op::ListMacros(pb::Empty {}))? {
        Res::Macros(list) => Ok(list.macros),
        other => Err(unexpected(other)),
    }
}

/// All steps of a slot, `chunk_steps` at a time.
pub fn get_macro_all(d: &mut impl Device, slot: u32) -> Result<Vec<pb::MacroStep>, RpcError> {
    let mut steps = Vec::new();
    loop {
        let offset = steps.len() as u32;
        match d.send(Op::GetMacro(pb::GetMacroRequest { slot, offset }))? {
            Res::Macro(chunk) => {
                if chunk.offset != offset {
                    return Err(RpcError::Protocol("手順の位置が一致しません".into()));
                }
                let got = chunk.steps.len();
                steps.extend(chunk.steps);
                if steps.len() as u32 >= chunk.total {
                    steps.truncate(chunk.total as usize);
                    return Ok(steps);
                }
                if got == 0 {
                    return Err(RpcError::Protocol("手順が途中で途切れました".into()));
                }
            }
            other => return Err(unexpected(other)),
        }
    }
}

/// Writes a slot: `chunk_steps` steps per request, all with the same `seq`. The firmware replaces the slot only when
/// every step has arrived, so a failure in the middle leaves the old content active. Returns the last write result.
pub fn set_macro_all(
    d: &mut impl Device,
    slot: u32,
    seq: u32,
    steps: &[pb::MacroStep],
    chunk_steps: u32,
) -> Result<pb::MacroWriteResult, RpcError> {
    let chunk = chunk_steps.max(1) as usize;
    let total = steps.len() as u32;
    let mut requests: Vec<(u32, &[pb::MacroStep])> = steps
        .chunks(chunk)
        .enumerate()
        .map(|(i, c)| ((i * chunk) as u32, c))
        .collect();
    if requests.is_empty() {
        requests.push((0, &[]));
    }
    let mut last = None;
    for (offset, chunk_steps) in requests {
        let request = pb::SetMacroChunkRequest {
            slot,
            seq,
            total,
            offset,
            steps: chunk_steps.to_vec(),
        };
        match d.send(Op::SetMacro(request))? {
            Res::MacroWrite(result) => last = Some(result),
            other => return Err(unexpected(other)),
        }
    }
    let result = last.expect("at least one chunk was sent");
    if !result.committed {
        return Err(RpcError::Protocol(format!(
            "書き込みが完了しませんでした（{}/{} 手順）",
            result.received, result.total
        )));
    }
    Ok(result)
}

pub fn clear_macro(d: &mut impl Device, slot: u32) -> Result<pb::MacroWriteResult, RpcError> {
    match d.send(Op::ClearMacro(pb::SlotRequest { slot }))? {
        Res::MacroWrite(result) => Ok(result),
        other => Err(unexpected(other)),
    }
}

pub fn get_pointer(d: &mut impl Device) -> Result<pb::Pointer, RpcError> {
    match d.send(Op::GetPointer(pb::Empty {}))? {
        Res::Pointer(p) => Ok(p),
        other => Err(unexpected(other)),
    }
}

/// Ranges of the smooth-curve parameters (protocol 2).
pub fn get_pointer_curve_info(d: &mut impl Device) -> Result<pb::PointerCurveInfo, RpcError> {
    match d.send(Op::GetPointerCurveInfo(pb::Empty {}))? {
        Res::PointerCurveInfo(info) => Ok(info),
        other => Err(unexpected(other)),
    }
}

/// Gesture settings (protocol 3 and later, FEATURE_GESTURE).
pub fn get_touch_gesture_settings(d: &mut impl Device) -> Result<pb::TouchGestures, RpcError> {
    match d.send(Op::GetTouchGestureSettings(pb::Empty {}))? {
        Res::TouchGestureSettings(g) => Ok(g),
        other => Err(unexpected(other)),
    }
}

pub fn get_touch_gesture_info(d: &mut impl Device) -> Result<pb::TouchGestureInfo, RpcError> {
    match d.send(Op::GetTouchGestureInfo(pb::Empty {}))? {
        Res::TouchGestureInfo(g) => Ok(g),
        other => Err(unexpected(other)),
    }
}

/// Full replace, RAM only.
pub fn set_touch_gesture_settings(
    d: &mut impl Device,
    params: pb::TouchGestureParams,
) -> Result<pb::TouchGestures, RpcError> {
    match d.send(Op::SetTouchGestureSettings(pb::SetTouchGestureRequest {
        params: Some(params),
    }))? {
        Res::TouchGestureSettings(g) => Ok(g),
        other => Err(unexpected(other)),
    }
}

pub fn set_pointer(
    d: &mut impl Device,
    params: pb::PointerParams,
) -> Result<pb::Pointer, RpcError> {
    match d.send(Op::SetPointer(pb::SetPointerRequest {
        params: Some(params),
    }))? {
        Res::Pointer(p) => Ok(p),
        other => Err(unexpected(other)),
    }
}

// ---------------------------------------------------------------- extension commands

use crate::ext_model::{ExtData, ExtDone, ExtOp};

/// Reads everything the screens need: info, unsaved bits, every combo page, the macro list, the pointer values.
/// Macro steps are loaded when a slot is opened.
pub fn load_ext_data(d: &mut impl Device) -> Result<ExtData, RpcError> {
    let info = get_info(d)?;
    let unsaved = get_changes(d)?;
    let mut data = ExtData {
        info,
        unsaved,
        ..ExtData::default()
    };
    if data.has(FEATURE_COMBO) {
        data.combos = list_combos_all(d)?;
    }
    if data.has(FEATURE_MACRO) {
        data.macros = list_macros(d)?;
    }
    if data.has(FEATURE_GESTURE) && data.info.protocol_version >= 3 {
        data.gesture_info = Some(get_touch_gesture_info(d)?);
        data.gesture = Some(get_touch_gesture_settings(d)?);
    }
    if data.has(FEATURE_POINTER) {
        data.pointer = Some(get_pointer(d)?);
        // Protocol 2 adds the curve selection; an older firmware simply has no curve info.
        if data.info.protocol_version >= 2 {
            data.curve_info = Some(get_pointer_curve_info(d)?);
        }
    }
    Ok(data)
}

/// Runs one command and returns what changed. Each mutating command ends with one `get_changes` so the unsaved bits
/// are exact. `seq` is the macro write id counter.
pub fn run_ext_op(d: &mut impl Device, op: ExtOp, seq: &mut u16) -> Result<ExtDone, RpcError> {
    Ok(match op {
        ExtOp::SetCombo(combo) => {
            let combo = set_combo(d, combo)?;
            ExtDone::Combo {
                combo,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::DeleteCombo(slot) => {
            let combo = delete_combo(d, slot)?;
            ExtDone::Combo {
                combo,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::RestoreCombo(slot) => {
            let combo = restore_combo(d, slot)?;
            ExtDone::Combo {
                combo,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::GetMacro(slot) => ExtDone::MacroSteps {
            slot,
            steps: get_macro_all(d, slot)?,
        },
        ExtOp::SetMacro {
            slot,
            steps,
            chunk_steps,
        } => {
            set_macro_all(
                d,
                slot,
                crate::ext_model::next_seq(seq),
                &steps,
                chunk_steps,
            )?;
            ExtDone::MacroWritten {
                slot,
                steps,
                summaries: list_macros(d)?,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::ClearMacro(slot) => {
            clear_macro(d, slot)?;
            ExtDone::MacroWritten {
                slot,
                steps: Vec::new(),
                summaries: list_macros(d)?,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::RefreshPointer => ExtDone::PointerRefreshed(get_pointer(d)?),
        ExtOp::RefreshGesture => ExtDone::GestureRefreshed(get_touch_gesture_settings(d)?),
        ExtOp::SetGesture(params) => {
            let gesture = set_touch_gesture_settings(d, params)?;
            ExtDone::Gesture {
                gesture,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::SetPointer(params) => {
            let pointer = set_pointer(d, params)?;
            ExtDone::Pointer {
                pointer,
                unsaved: get_changes(d)?,
            }
        }
        ExtOp::SaveFeature(mask) => {
            save(d, mask)?;
            ExtDone::Reloaded(Box::new(load_ext_data(d)?))
        }
        ExtOp::DiscardFeature(mask) => {
            discard(d, mask)?;
            ExtDone::Reloaded(Box::new(load_ext_data(d)?))
        }
    })
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::VecDeque;
    use zmk_studio_api::framing::{encode_frame, FrameDecoder};
    use zmk_studio_api::proto::zmk::{custom, studio};

    // ---- an in-memory device behind the `Device` trait

    #[derive(Default)]
    pub struct Fake {
        pub combos: Vec<pb::Combo>,
        pub page_size: usize,
        pub total_slots: u32,
        pub macros: Vec<Vec<pb::MacroStep>>,
        pub staging: Vec<(u32, u32, Vec<pb::MacroStep>)>,
        pub chunk_steps: usize,
        pub busy_before_answer: u32,
        pub log: Vec<String>,
        pub fail_with: Option<pb::Error>,
        pub pointer: pb::Pointer,
        pub unsaved: u32,
    }

    impl Fake {
        pub fn new() -> Self {
            Self {
                page_size: 3,
                total_slots: 12,
                macros: vec![Vec::new(); 8],
                chunk_steps: 6,
                ..Default::default()
            }
        }
    }

    impl Device for Fake {
        fn send(&mut self, op: Op) -> Result<Res, RpcError> {
            if self.busy_before_answer > 0 {
                self.busy_before_answer -= 1;
                self.log.push("busy".into());
                return Err(RpcError::Device(pb::Error {
                    code: pb::ErrorCode::Busy as i32,
                    field: 0,
                    index: 0,
                }));
            }
            if let Some(e) = self.fail_with.take() {
                return Err(RpcError::Device(e));
            }
            Ok(match op {
                Op::ListCombos(r) => {
                    self.log.push(format!("list_combos {}", r.start_slot));
                    let rest: Vec<_> = self
                        .combos
                        .iter()
                        .filter(|c| c.slot >= r.start_slot)
                        .cloned()
                        .collect();
                    let page: Vec<_> = rest.iter().take(self.page_size).cloned().collect();
                    let next = if rest.len() > self.page_size {
                        page.last().unwrap().slot + 1
                    } else {
                        self.total_slots
                    };
                    Res::Combos(pb::ComboPage {
                        total_slots: self.total_slots,
                        combos: page,
                        next_slot: next,
                    })
                }
                Op::GetMacro(r) => {
                    self.log.push(format!("get_macro {} {}", r.slot, r.offset));
                    let all = &self.macros[r.slot as usize];
                    let steps = all
                        .iter()
                        .skip(r.offset as usize)
                        .take(self.chunk_steps)
                        .cloned()
                        .collect();
                    Res::Macro(pb::MacroSteps {
                        slot: r.slot,
                        total: all.len() as u32,
                        offset: r.offset,
                        steps,
                    })
                }
                Op::SetMacro(r) => {
                    self.log.push(format!(
                        "set_macro slot={} seq={} total={} offset={} n={}",
                        r.slot,
                        r.seq,
                        r.total,
                        r.offset,
                        r.steps.len()
                    ));
                    assert!(r.steps.len() <= self.chunk_steps, "chunk too large");
                    let entry = match self
                        .staging
                        .iter_mut()
                        .position(|(s, q, _)| *s == r.slot && *q == r.seq)
                    {
                        Some(i) => i,
                        None => {
                            self.staging.push((r.slot, r.seq, Vec::new()));
                            self.staging.len() - 1
                        }
                    };
                    let (_, _, buf) = &mut self.staging[entry];
                    buf.resize(r.offset as usize, pb::MacroStep::default());
                    buf.extend(r.steps.clone());
                    let received = buf.len() as u32;
                    let committed = received >= r.total;
                    if committed {
                        let (_, _, buf) = self.staging.remove(entry);
                        self.macros[r.slot as usize] = buf;
                    }
                    Res::MacroWrite(pb::MacroWriteResult {
                        slot: r.slot,
                        seq: r.seq,
                        received,
                        total: r.total,
                        committed,
                    })
                }
                Op::GetPointer(_) => Res::Pointer(self.pointer.clone()),
                Op::Save(m) => {
                    self.unsaved &= !m.features;
                    Res::Changes(pb::Changes {
                        unsaved: self.unsaved,
                    })
                }
                Op::GetChanges(_) => Res::Changes(pb::Changes {
                    unsaved: self.unsaved,
                }),
                _ => return Err(RpcError::Protocol("unused in fake".into())),
            })
        }
    }

    fn combo(slot: u32) -> pb::Combo {
        pb::Combo {
            slot,
            positions: vec![1, 2],
            timeout_ms: 50,
            require_prior_idle_ms: -1,
            ..Default::default()
        }
    }

    fn step(action: pb::MacroAction, p1: u32) -> pb::MacroStep {
        pb::MacroStep {
            action: action as i32,
            binding: Some(pb::Binding {
                behavior_id: 1,
                param1: p1,
                param2: 0,
            }),
            wait_ms: 10,
            tap_ms: 0,
        }
    }

    #[test]
    fn combos_are_collected_page_by_page_until_next_slot_reaches_total() {
        let mut fake = Fake::new();
        fake.combos = [0, 1, 2, 5, 6, 9, 11].into_iter().map(combo).collect();
        let all = list_combos_all(&mut fake).unwrap();
        assert_eq!(
            all.iter().map(|c| c.slot).collect::<Vec<_>>(),
            vec![0, 1, 2, 5, 6, 9, 11]
        );
        // 7 combos at 3 per page: three requests, each resuming from the previous next_slot.
        assert_eq!(
            fake.log,
            vec!["list_combos 0", "list_combos 3", "list_combos 10"]
        );
    }

    #[test]
    fn an_empty_combo_list_is_one_request() {
        let mut fake = Fake::new();
        assert!(list_combos_all(&mut fake).unwrap().is_empty());
        assert_eq!(fake.log, vec!["list_combos 0"]);
    }

    #[test]
    fn a_stuck_page_is_a_protocol_error_not_an_endless_loop() {
        struct Stuck;
        impl Device for Stuck {
            fn send(&mut self, _: Op) -> Result<Res, RpcError> {
                Ok(Res::Combos(pb::ComboPage {
                    total_slots: 10,
                    combos: vec![],
                    next_slot: 0,
                }))
            }
        }
        assert!(matches!(
            list_combos_all(&mut Stuck),
            Err(RpcError::Protocol(_))
        ));
    }

    #[test]
    fn macro_writes_are_split_into_six_steps_with_one_seq_and_read_back_whole() {
        let mut fake = Fake::new();
        let steps: Vec<_> = (0..14).map(|i| step(pb::MacroAction::Tap, 4 + i)).collect();
        let result = set_macro_all(&mut fake, 2, 777, &steps, 6).unwrap();
        assert!(result.committed);
        assert_eq!(
            fake.log,
            vec![
                "set_macro slot=2 seq=777 total=14 offset=0 n=6",
                "set_macro slot=2 seq=777 total=14 offset=6 n=6",
                "set_macro slot=2 seq=777 total=14 offset=12 n=2",
            ]
        );
        fake.log.clear();
        assert_eq!(get_macro_all(&mut fake, 2).unwrap(), steps);
        assert_eq!(
            fake.log,
            vec!["get_macro 2 0", "get_macro 2 6", "get_macro 2 12"]
        );
    }

    #[test]
    fn writing_zero_steps_sends_one_empty_chunk_that_clears_the_slot() {
        let mut fake = Fake::new();
        fake.macros[1] = vec![step(pb::MacroAction::Tap, 4)];
        let result = set_macro_all(&mut fake, 1, 5, &[], 6).unwrap();
        assert!(result.committed);
        assert_eq!(
            fake.log,
            vec!["set_macro slot=1 seq=5 total=0 offset=0 n=0"]
        );
        assert!(fake.macros[1].is_empty());
    }

    #[test]
    fn a_macro_that_never_commits_is_reported() {
        struct NoCommit;
        impl Device for NoCommit {
            fn send(&mut self, _: Op) -> Result<Res, RpcError> {
                Ok(Res::MacroWrite(pb::MacroWriteResult {
                    slot: 0,
                    seq: 1,
                    received: 6,
                    total: 8,
                    committed: false,
                }))
            }
        }
        let steps = vec![step(pb::MacroAction::Tap, 4); 8];
        let err = set_macro_all(&mut NoCommit, 0, 1, &steps, 6).unwrap_err();
        assert!(err.text(Ctx::Macro).contains("6/8"));
    }

    #[test]
    fn save_and_discard_use_feature_masks() {
        let mut fake = Fake::new();
        fake.unsaved = FEATURE_COMBO | FEATURE_POINTER;
        assert_eq!(get_changes(&mut fake).unwrap(), 5);
        assert_eq!(save(&mut fake, FEATURE_COMBO).unwrap(), FEATURE_POINTER);
    }

    // ---- custom call envelope over a fake transport (real framing, real StudioClient)

    #[derive(Default)]
    struct Shared {
        sent_payloads: std::cell::RefCell<Vec<(u32, Vec<u8>)>>,
        meta_error: std::cell::Cell<Option<i32>>,
    }

    /// A transport that answers every request frame the way the firmware would: custom list / call.
    struct FakeWire {
        decoder: FrameDecoder,
        out: VecDeque<u8>,
        shared: std::rc::Rc<Shared>,
        reply: Box<dyn FnMut(u32, &[u8]) -> Vec<u8>>,
        subsystems: Vec<(u32, String)>,
    }

    impl Read for FakeWire {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.out.is_empty() {
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "idle"));
            }
            let n = buf.len().min(self.out.len());
            for slot in buf.iter_mut().take(n) {
                *slot = self.out.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    impl Write for FakeWire {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            for frame in self.decoder.push(data) {
                let request = studio::Request::decode(frame.as_slice()).unwrap();
                let Some(studio::request::Subsystem::Custom(custom_request)) = request.subsystem
                else {
                    panic!("not a custom request")
                };
                let subsystem = if let Some(code) = self.shared.meta_error.get() {
                    studio::request_response::Subsystem::Meta(zmk_studio_api::proto::zmk::meta::Response {
                        response_type: Some(zmk_studio_api::proto::zmk::meta::response::ResponseType::SimpleError(code)),
                    })
                } else {
                    let response = match custom_request.request_type.unwrap() {
                        custom::request::RequestType::ListCustomSubsystems(_) => {
                            custom::response::ResponseType::ListCustomSubsystems(
                                custom::ListCustomSubsystemResponse {
                                    subsystems: self
                                        .subsystems
                                        .iter()
                                        .map(|(i, n)| custom::CustomSubsystemInfo {
                                            index: *i,
                                            identifier: n.clone(),
                                            ui_url: vec![],
                                        })
                                        .collect(),
                                },
                            )
                        }
                        custom::request::RequestType::Call(call) => {
                            self.shared
                                .sent_payloads
                                .borrow_mut()
                                .push((call.subsystem_index, call.payload.clone()));
                            let payload = (self.reply)(call.subsystem_index, &call.payload);
                            custom::response::ResponseType::Call(custom::CallResponse {
                                subsystem_index: call.subsystem_index,
                                payload,
                            })
                        }
                    };
                    studio::request_response::Subsystem::Custom(custom::Response {
                        response_type: Some(response),
                    })
                };
                let envelope = studio::Response {
                    r#type: Some(studio::response::Type::RequestResponse(
                        studio::RequestResponse {
                            request_id: request.request_id,
                            subsystem: Some(subsystem),
                        },
                    )),
                };
                self.out.extend(encode_frame(&envelope.encode_to_vec()));
            }
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn wire(
        subsystems: Vec<(u32, String)>,
        reply: impl FnMut(u32, &[u8]) -> Vec<u8> + 'static,
    ) -> (StudioClient<FakeWire>, std::rc::Rc<Shared>) {
        let shared = std::rc::Rc::new(Shared::default());
        let mut client = StudioClient::new(FakeWire {
            decoder: FrameDecoder::new(),
            out: VecDeque::new(),
            shared: shared.clone(),
            reply: Box::new(reply),
            subsystems,
        });
        client.set_call_timeout(Duration::from_millis(300));
        (client, shared)
    }

    #[test]
    fn the_subsystem_index_is_resolved_by_name_on_the_wire() {
        let (mut client, _) = wire(
            vec![(0, "other__thing".into()), (3, SUBSYSTEM.into())],
            |_, _| vec![],
        );
        assert_eq!(resolve_index(&mut client).unwrap(), Some(3));
        let (mut none, _) = wire(vec![(0, "other__thing".into())], |_, _| vec![]);
        assert_eq!(resolve_index(&mut none).unwrap(), None);
    }

    #[test]
    fn firmware_without_the_extension_answers_rpc_not_found() {
        let (mut client, shared) = wire(vec![], |_, _| vec![]);
        shared
            .meta_error
            .set(Some(ErrorConditions::RpcNotFound as i32));
        assert_eq!(resolve_index(&mut client).unwrap(), None);
        // The same error on a real call means the feature is not there either.
        assert_eq!(
            CustomLink::call(&mut client, 3, vec![1]).unwrap_err(),
            RpcError::NotSupported
        );
        shared
            .meta_error
            .set(Some(ErrorConditions::UnlockRequired as i32));
        assert_eq!(resolve_index(&mut client).unwrap_err(), RpcError::Locked);
    }

    #[test]
    fn requests_travel_as_toucan_payloads_inside_a_custom_call() {
        let info = pb::Info {
            protocol_version: 1,
            features: 7,
            ..Default::default()
        };
        let reply = pb::Response {
            result: Some(Res::Info(info.clone())),
        }
        .encode_to_vec();
        let (mut client, shared) = wire(vec![(4, SUBSYSTEM.into())], move |_, _| reply.clone());
        let got = {
            let mut session = Session::new(&mut client, 4);
            get_info(&mut session).unwrap()
        };
        assert_eq!(got, info);
        let (index, payload) = shared.sent_payloads.borrow()[0].clone();
        assert_eq!(index, 4);
        let sent = pb::Request::decode(payload.as_slice()).unwrap();
        assert_eq!(sent.op, Some(Op::GetInfo(pb::Empty {})));
    }

    #[test]
    fn busy_is_retried_after_a_wait_and_gives_up_after_five_retries() {
        let ok = pb::Response {
            result: Some(Res::Changes(pb::Changes { unsaved: 2 })),
        }
        .encode_to_vec();
        let busy = pb::Response {
            result: Some(Res::Error(pb::Error {
                code: pb::ErrorCode::Busy as i32,
                field: 0,
                index: 0,
            })),
        }
        .encode_to_vec();
        // BUSY twice, then success.
        let mut count = 0;
        let (ok2, busy2) = (ok.clone(), busy.clone());
        let (mut client, shared) = wire(vec![(1, SUBSYSTEM.into())], move |_, _| {
            count += 1;
            if count <= 2 {
                busy2.clone()
            } else {
                ok2.clone()
            }
        });
        let mut session = Session::new(&mut client, 1);
        session.busy_wait = Duration::from_millis(1);
        assert_eq!(get_changes(&mut session).unwrap(), 2);
        assert_eq!(shared.sent_payloads.borrow().len(), 3);

        let (mut always, shared) = wire(vec![(1, SUBSYSTEM.into())], move |_, _| busy.clone());
        let mut session = Session::new(&mut always, 1);
        session.busy_wait = Duration::from_millis(1);
        let err = get_changes(&mut session).unwrap_err();
        assert!(matches!(&err, RpcError::Device(e) if e.code == pb::ErrorCode::Busy as i32));
        assert!(err.text(Ctx::Combo).contains("キーを離して"));
        assert_eq!(
            shared.sent_payloads.borrow().len(),
            1 + BUSY_RETRIES as usize
        );
    }

    #[test]
    fn protocol_3_is_accepted_and_unknown_feature_bits_and_fields_are_ignored() {
        // Unknown field 99 (varint) on Info and an unknown feature bit (1 << 5) next to the three known ones.
        let mut bytes = pb::Info {
            protocol_version: 3,
            features: 0b10_0111,
            ..Default::default()
        }
        .encode_to_vec();
        bytes.extend_from_slice(&[0xF8, 0x06, 0x07]); // field 111, varint 7
        let info = pb::Info::decode(bytes.as_slice()).unwrap();
        let reply = pb::Response {
            result: Some(Res::Info(info)),
        }
        .encode_to_vec();
        let (mut client, _) = wire(vec![(1, SUBSYSTEM.into())], move |_, _| reply.clone());
        let mut session = Session::new(&mut client, 1);
        let info = get_info(&mut session).unwrap();
        assert_eq!(info.protocol_version, 3);
        let data = ExtData {
            info,
            ..crate::ext_model::demo_ext(&crate::demo::catalog())
        };
        assert!(data.has(FEATURE_COMBO) && data.has(FEATURE_MACRO) && data.has(FEATURE_POINTER));
        assert_eq!(
            data.info.features & !(FEATURE_COMBO | FEATURE_MACRO | FEATURE_POINTER),
            0b10_0000
        );
    }

    #[test]
    fn protocol_versions_3_4_and_5_are_accepted_and_a_newer_one_is_refused() {
        for version in [3u32, 4, 5] {
            let reply = pb::Response {
                result: Some(Res::Info(pb::Info {
                    protocol_version: version,
                    ..Default::default()
                })),
            }
            .encode_to_vec();
            let (mut client, _) = wire(vec![(1, SUBSYSTEM.into())], move |_, _| reply.clone());
            let mut session = Session::new(&mut client, 1);
            assert_eq!(get_info(&mut session).unwrap().protocol_version, version);
        }
        let reply = pb::Response {
            result: Some(Res::Info(pb::Info {
                protocol_version: 6,
                ..Default::default()
            })),
        }
        .encode_to_vec();
        let (mut client, _) = wire(vec![(1, SUBSYSTEM.into())], move |_, _| reply.clone());
        let mut session = Session::new(&mut client, 1);
        assert_eq!(get_info(&mut session).unwrap_err(), RpcError::Version(6));
    }

    #[test]
    fn firmware_errors_become_japanese_text_naming_the_field() {
        let e = |code: pb::ErrorCode, field, index| pb::Error {
            code: code as i32,
            field,
            index,
        };
        assert!(
            error_text(Ctx::Combo, &e(pb::ErrorCode::Duplicate, 0, 0)).contains("すでにあります")
        );
        assert!(error_text(Ctx::Combo, &e(pb::ErrorCode::Protected, 0, 0)).contains("解除"));
        assert_eq!(
            error_text(Ctx::Combo, &e(pb::ErrorCode::OutOfRange, 4, 0)),
            "値が範囲外です（タイムアウト）"
        );
        assert_eq!(
            error_text(Ctx::Combo, &e(pb::ErrorCode::OutOfRange, 2, 2)),
            "値が範囲外です（キー位置・3番目）"
        );
        assert_eq!(
            error_text(Ctx::Macro, &e(pb::ErrorCode::OutOfRange, 3, 4)),
            "値が範囲外です（待ち時間・手順 5）"
        );
        assert!(error_text(Ctx::Macro, &e(pb::ErrorCode::NoSpace, 0, 0)).contains("上限"));
        assert!(error_text(Ctx::Pointer, &e(pb::ErrorCode::OutOfRange, 2, 0)).contains("最小倍率"));
        assert!(error_text(Ctx::Other, &e(pb::ErrorCode::Storage, 0, 0)).contains("保存領域"));
        assert!(error_text(Ctx::Other, &e(pb::ErrorCode::NotFound, 0, 0)).contains("番号"));
        assert!(RpcError::Locked.text(Ctx::Other).contains("許可"));
        assert!(RpcError::NotSupported
            .text(Ctx::Other)
            .contains("対応していません"));
    }
}

#[cfg(test)]
mod ext_tests {
    use super::*;
    use crate::demo;
    use crate::ext_model::demo_ext;

    /// A fake firmware that keeps real state for the extension commands.
    struct FakeFw {
        data: ExtData,
        saved: ExtData,
        pending_macro: Vec<pb::MacroStep>,
        log: Vec<String>,
    }

    impl FakeFw {
        fn new() -> Self {
            let mut data = demo_ext(&demo::catalog());
            data.unsaved = 0;
            Self {
                saved: data.clone(),
                data,
                pending_macro: Vec::new(),
                log: Vec::new(),
            }
        }
    }

    impl Device for FakeFw {
        fn send(&mut self, op: Op) -> Result<Res, RpcError> {
            let changes = |d: &ExtData| Res::Changes(pb::Changes { unsaved: d.unsaved });
            Ok(match op {
                Op::GetInfo(_) => Res::Info(self.data.info.clone()),
                Op::GetChanges(_) => changes(&self.data),
                Op::ListCombos(r) => {
                    let rest: Vec<_> = self
                        .data
                        .combos
                        .iter()
                        .filter(|c| c.slot >= r.start_slot)
                        .cloned()
                        .collect();
                    let page: Vec<_> = rest.iter().take(3).cloned().collect();
                    let next = if rest.len() > 3 {
                        page.last().unwrap().slot + 1
                    } else {
                        32
                    };
                    Res::Combos(pb::ComboPage {
                        total_slots: 32,
                        combos: page,
                        next_slot: next,
                    })
                }
                Op::SetCombo(r) => {
                    let mut c = r.combo.unwrap();
                    c.flags = pb::ComboFlag::Modified as u32 | pb::ComboFlag::Unsaved as u32;
                    self.data.upsert_combo(c.clone());
                    self.data.unsaved |= FEATURE_COMBO;
                    self.log.push(format!("set_combo {}", c.slot));
                    Res::Combo(c)
                }
                Op::DeleteCombo(r) => {
                    self.data.upsert_combo(pb::Combo {
                        slot: r.slot,
                        ..Default::default()
                    });
                    self.data.unsaved |= FEATURE_COMBO;
                    Res::Combo(pb::Combo {
                        slot: r.slot,
                        ..Default::default()
                    })
                }
                Op::ListMacros(_) => Res::Macros(pb::MacroList {
                    macros: self.data.macros.clone(),
                }),
                Op::SetMacro(r) => {
                    self.log
                        .push(format!("set_macro {} {}/{}", r.slot, r.offset, r.total));
                    self.pending_macro.truncate(r.offset as usize);
                    let n = r.steps.len() as u32;
                    self.pending_macro.extend(r.steps);
                    let committed = self.pending_macro.len() as u32 >= r.total;
                    if committed {
                        let steps = std::mem::take(&mut self.pending_macro);
                        self.data.macros[r.slot as usize] = pb::MacroSummary {
                            slot: r.slot,
                            steps: steps.len() as u32,
                            queue_items: crate::ext_model::queue_items(&steps),
                            unsaved: true,
                        };
                        self.data.macro_steps.insert(r.slot, steps);
                        self.data.unsaved |= FEATURE_MACRO;
                    }
                    Res::MacroWrite(pb::MacroWriteResult {
                        slot: r.slot,
                        seq: r.seq,
                        received: r.offset + n,
                        total: r.total,
                        committed,
                    })
                }
                Op::GetMacro(r) => {
                    let all = self
                        .data
                        .macro_steps
                        .get(&r.slot)
                        .cloned()
                        .unwrap_or_default();
                    Res::Macro(pb::MacroSteps {
                        slot: r.slot,
                        total: all.len() as u32,
                        offset: r.offset,
                        steps: all.into_iter().skip(r.offset as usize).take(6).collect(),
                    })
                }
                Op::ClearMacro(r) => {
                    self.data.macro_steps.remove(&r.slot);
                    self.data.macros[r.slot as usize] = pb::MacroSummary {
                        slot: r.slot,
                        steps: 0,
                        queue_items: 0,
                        unsaved: true,
                    };
                    self.data.unsaved |= FEATURE_MACRO;
                    Res::MacroWrite(pb::MacroWriteResult {
                        slot: r.slot,
                        seq: 0,
                        received: 0,
                        total: 0,
                        committed: true,
                    })
                }
                Op::GetPointer(_) => Res::Pointer(self.data.pointer.clone().unwrap()),
                Op::GetTouchGestureInfo(_) => {
                    Res::TouchGestureInfo(self.data.gesture_info.clone().unwrap_or_default())
                }
                Op::GetTouchGestureSettings(_) => {
                    Res::TouchGestureSettings(self.data.gesture.clone().unwrap_or_default())
                }
                Op::SetTouchGestureSettings(r) => {
                    let params = r.params.clone().unwrap_or_default();
                    self.log
                        .push(format!("set_gesture tap={} rim={}", params.tap, params.rim));
                    let rim_built = self.data.gesture_info.as_ref().is_some_and(|i| i.rim);
                    if params.rim && !rim_built {
                        return Err(RpcError::Device(pb::Error {
                            code: pb::ErrorCode::NotSupported as i32,
                            field: 4,
                            index: 0,
                        }));
                    }
                    let extra_built = self.data.gesture_info.as_ref().map_or(0, |i| i.extra);
                    if params.extra & !extra_built != 0 {
                        return Err(RpcError::Device(pb::Error {
                            code: pb::ErrorCode::OutOfRange as i32,
                            field: 18,
                            index: 0,
                        }));
                    }
                    let g = self.data.gesture.as_mut().unwrap();
                    g.current = Some(params);
                    g.unsaved = true;
                    self.data.unsaved |= FEATURE_GESTURE;
                    Res::TouchGestureSettings(g.clone())
                }
                Op::GetPointerCurveInfo(_) => {
                    Res::PointerCurveInfo(self.data.curve_info.clone().unwrap_or_default())
                }
                Op::SetPointer(r) => {
                    self.log.push(format!(
                        "set_pointer curve={}",
                        r.params.as_ref().map_or(-1, |p| p.curve)
                    ));
                    let p = self.data.pointer.as_mut().unwrap();
                    p.current = r.params;
                    p.unsaved = p.current != p.saved;
                    self.data.unsaved |= FEATURE_POINTER;
                    Res::Pointer(p.clone())
                }
                Op::Save(m) => {
                    self.log.push(format!("save {}", m.features));
                    self.data.unsaved &= !m.features;
                    self.saved = self.data.clone();
                    changes(&self.data)
                }
                Op::Discard(m) => {
                    self.log.push(format!("discard {}", m.features));
                    let keep = self.data.unsaved & !m.features;
                    self.data = self.saved.clone();
                    self.data.unsaved = keep;
                    changes(&self.data)
                }
                _ => return Err(RpcError::Protocol("unused".into())),
            })
        }
    }

    #[test]
    fn everything_the_screens_need_is_read_in_one_pass() {
        let mut fw = FakeFw::new();
        let data = load_ext_data(&mut fw).unwrap();
        assert_eq!(
            (data.combos.len(), data.macros.len(), data.unsaved),
            (13, 8, 0)
        );
        assert!(data.pointer.is_some() && data.macro_steps.is_empty());
        assert_eq!(
            data.combos.iter().map(|c| c.slot).collect::<Vec<_>>(),
            (0..13).collect::<Vec<_>>()
        );
    }

    #[test]
    fn set_combo_returns_the_slot_and_the_exact_unsaved_bits() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        let combo = pb::Combo {
            slot: 13,
            positions: vec![4, 5],
            binding: Some(pb::Binding {
                behavior_id: 1,
                param1: 4,
                param2: 0,
            }),
            timeout_ms: 40,
            require_prior_idle_ms: -1,
            ..Default::default()
        };
        let done = run_ext_op(&mut fw, ExtOp::SetCombo(combo), &mut seq).unwrap();
        assert!(
            matches!(&done, ExtDone::Combo { combo, unsaved } if combo.slot == 13 && *unsaved == FEATURE_COMBO)
        );
        let mut local = load_ext_data(&mut FakeFw::new()).unwrap();
        local.absorb(done);
        assert_eq!(local.combos.last().unwrap().slot, 13);
        // Deleting frees the slot again.
        let done = run_ext_op(&mut fw, ExtOp::DeleteCombo(13), &mut seq).unwrap();
        local.absorb(done);
        assert!(local.combos.iter().all(|c| c.slot != 13));
    }

    #[test]
    fn a_macro_write_is_chunked_and_comes_back_with_summaries() {
        let mut fw = FakeFw::new();
        let mut seq = 9;
        let steps: Vec<_> = (0..8)
            .map(|_| demo_ext(&demo::catalog()).macro_steps[&0][0].clone())
            .collect();
        let done = run_ext_op(
            &mut fw,
            ExtOp::SetMacro {
                slot: 4,
                steps: steps.clone(),
                chunk_steps: 6,
            },
            &mut seq,
        )
        .unwrap();
        assert_eq!(fw.log, vec!["set_macro 4 0/8", "set_macro 4 6/8"]);
        match done {
            ExtDone::MacroWritten {
                slot,
                steps: written,
                summaries,
                unsaved,
            } => {
                assert_eq!((slot, written.len(), unsaved), (4, 8, FEATURE_MACRO));
                assert_eq!((summaries[4].steps, summaries[4].queue_items), (8, 8));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(seq, 10, "one write id per write");
        let read = run_ext_op(&mut fw, ExtOp::GetMacro(4), &mut seq).unwrap();
        assert!(matches!(read, ExtDone::MacroSteps { steps, .. } if steps == steps_clone(&steps)));
        let cleared = run_ext_op(&mut fw, ExtOp::ClearMacro(4), &mut seq).unwrap();
        assert!(
            matches!(cleared, ExtDone::MacroWritten { steps, summaries, .. } if steps.is_empty() && summaries[4].steps == 0)
        );
    }

    fn steps_clone(steps: &[pb::MacroStep]) -> Vec<pb::MacroStep> {
        steps.to_vec()
    }

    #[test]
    fn pointer_values_round_trip_and_report_unsaved() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        let mut params = fw.data.pointer.as_ref().unwrap().current.clone().unwrap();
        params.sensitivity = 700;
        let done = run_ext_op(&mut fw, ExtOp::SetPointer(params.clone()), &mut seq).unwrap();
        match done {
            ExtDone::Pointer { pointer, unsaved } => {
                assert_eq!(
                    (
                        pointer.current.unwrap().sensitivity,
                        pointer.unsaved,
                        unsaved
                    ),
                    (700, true, FEATURE_POINTER)
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn protocol_2_loads_the_curve_info_and_sends_the_curve_whole() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        let data = load_ext_data(&mut fw).unwrap();
        assert_eq!(data.info.protocol_version, 5);
        assert_eq!(data.curve_info.as_ref().map(|c| c.curves), Some(3));
        let mut params = data.pointer.unwrap().current.unwrap();
        assert_eq!(params.curve, crate::ext_model::CURVE_SMOOTH);
        params.mid_speed = 40;
        let sent = crate::ext_model::params_for_send(&params, data.info.protocol_version);
        let done = run_ext_op(&mut fw, ExtOp::SetPointer(sent), &mut seq).unwrap();
        assert!(
            matches!(&done, ExtDone::Pointer { pointer, .. } if pointer.current.as_ref().map(|c| (c.curve, c.mid_speed, c.low_gain)) == Some((1, 40, 900)))
        );
        assert!(fw.log.contains(&"set_pointer curve=1".to_string()));
    }

    #[test]
    fn a_protocol_3_firmware_still_loads_and_sends_the_pointer_curve_whole() {
        let mut fw = FakeFw::new();
        fw.data.info.protocol_version = 3;
        fw.data.info.features |= 1 << 5;
        let data = load_ext_data(&mut fw).unwrap();
        assert!(data.curve_info.is_some() && data.combos.len() + data.macros.len() > 0);
        let params = crate::ext_model::params_for_send(
            &data.pointer.unwrap().current.unwrap(),
            data.info.protocol_version,
        );
        assert_eq!(params.curve, crate::ext_model::CURVE_SMOOTH);
    }

    #[test]
    fn protocol_3_loads_the_gesture_settings_and_sends_every_item() {
        let mut fw = FakeFw::new();
        fw.data = crate::ext_model::demo_ext_rim(&crate::demo::catalog());
        let mut seq = 0;
        let data = load_ext_data(&mut fw).unwrap();
        assert!(data.gesture_info().is_some_and(|i| i.rim && i.tap));
        let mut edit = data.gesture.unwrap().current.unwrap();
        edit.tap_ms = 200;
        edit.rim_reverse = true;
        let sent =
            crate::ext_model::gesture_for_send(&edit, &fw.data.gesture_info.clone().unwrap());
        assert_eq!(sent, edit, "a full set, nothing dropped");
        let done = run_ext_op(&mut fw, ExtOp::SetGesture(sent), &mut seq).unwrap();
        match done {
            ExtDone::Gesture { gesture, unsaved } => {
                let c = gesture.current.unwrap();
                assert_eq!(
                    (c.tap_ms, c.rim_reverse, c.rim_width, c.rim_steps),
                    (200, true, 20, 6)
                );
                assert!(gesture.unsaved && unsaved & FEATURE_GESTURE != 0);
            }
            other => panic!("{other:?}"),
        }
        assert!(fw
            .log
            .contains(&"set_gesture tap=true rim=true".to_string()));
    }

    #[test]
    fn a_firmware_without_rim_refuses_rim_and_the_app_never_sends_it() {
        let mut fw = FakeFw::new();
        fw.data = crate::ext_model::demo_ext_rim(&crate::demo::catalog());
        fw.data.gesture_info.as_mut().unwrap().rim = false;
        let mut seq = 0;
        let edit = fw.data.gesture.clone().unwrap().current.unwrap(); // rim: true in the demo
        let info = fw.data.gesture_info.clone().unwrap();
        assert!(!crate::ext_model::validate_gesture(&edit, &info).is_empty());
        let sent = crate::ext_model::gesture_for_send(&edit, &info);
        assert!(!sent.rim && sent.tap);
        assert!(run_ext_op(&mut fw, ExtOp::SetGesture(sent), &mut seq).is_ok());
        // Sent anyway, the firmware answers NOT_SUPPORTED on field 4 and the text says so.
        let err = run_ext_op(&mut fw, ExtOp::SetGesture(edit), &mut seq);
        let text = match err {
            Ok(ExtDone::Rejected(t)) => t,
            Err(e) => e.text(Ctx::Gesture),
            other => panic!("{other:?}"),
        };
        assert!(text.contains("外周スクロール"), "{text}");
    }

    #[test]
    fn gesture_errors_and_messages_round_trip() {
        let e = |code: pb::ErrorCode, field| pb::Error {
            code: code as i32,
            field,
            index: 0,
        };
        for (field, name) in [
            (2, "タップ判定時間"),
            (3, "タップ中の移動許容量"),
            (5, "外周の幅"),
            (6, "回し始めの角度"),
            (7, "スクロール1回あたりの角度刻み"),
            (18, "追加のジェスチャー"),
            (19, "回転1回あたりの角度"),
            (20, "長押しの判定時間"),
            (21, "コーナーの大きさ"),
            (22, "端の幅"),
            (23, "端をなぞる距離"),
            (24, "キー操作の直後に無視する時間"),
            (25, "置いた指の移動量"),
            (26, "カーソルの慣性"),
            (27, "スクロールの慣性"),
        ] {
            assert!(error_text(Ctx::Gesture, &e(pb::ErrorCode::OutOfRange, field)).contains(name));
        }
        assert!(error_text(Ctx::Gesture, &e(pb::ErrorCode::NotSupported, 4))
            .contains("外周スクロールが入っていません"));
        assert!(error_text(Ctx::Gesture, &e(pb::ErrorCode::OutOfRange, 18))
            .contains("対応していないジェスチャー"));
        let g = pb::TouchGestures {
            current: Some(pb::TouchGestureParams {
                tap: true,
                tap_ms: 150,
                tap_move: 8,
                rim: true,
                rim_width: 20,
                rim_start_deg: 15,
                rim_steps: 6,
                rim_reverse: true,
                two_finger_tap: true,
                scroll: true,
                scroll_reverse: true,
                zoom: true,
                swipe: true,
                drag: true,
                drag_ms: 300,
                swipe_move: 120,
                zoom_step: 8,
                // Protocol 5: extra mask + numeric settings survive encode/decode whole.
                extra: (1 << 0) | (1 << 2) | (1 << 3) | (1 << 7),
                rotate_step: 25,
                long_press_ms: 550,
                corner_size: 75,
                edge_width: 35,
                edge_step: 45,
                guard_ms: 120,
                slow_percent: 40,
                cursor_inertia: 20,
                scroll_inertia: 30,
                flick_ms: 70,
                right_margin: 60,
                ..Default::default()
            }),
            saved: Some(pb::TouchGestureParams::default()),
            unsaved: true,
            rim_samples_seen: true,
        };
        let reply = pb::Response {
            result: Some(Res::TouchGestureSettings(g.clone())),
        }
        .encode_to_vec();
        assert_eq!(
            pb::Response::decode(reply.as_slice()).unwrap().result,
            Some(Res::TouchGestureSettings(g))
        );
        let info = pb::TouchGestureInfo {
            tap: true,
            rim: true,
            rim_steps: Some(pb::Range { min: 1, max: 32 }),
            rotate_step: Some(pb::Range { min: 5, max: 90 }),
            long_press_ms: Some(pb::Range {
                min: 200,
                max: 1500,
            }),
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
            slots: 33,
            extra: crate::ext_model::GESTURE_EXTRA_KNOWN,
            switch_behavior_id: 27,
            ..Default::default()
        };
        let reply = pb::Response {
            result: Some(Res::TouchGestureInfo(info.clone())),
        }
        .encode_to_vec();
        assert_eq!(
            pb::Response::decode(reply.as_slice()).unwrap().result,
            Some(Res::TouchGestureInfo(info))
        );
        for op in [
            Op::GetTouchGestureSettings(pb::Empty {}),
            Op::GetTouchGestureInfo(pb::Empty {}),
            Op::SetTouchGestureSettings(pb::SetTouchGestureRequest {
                params: Some(Default::default()),
            }),
        ] {
            let req = pb::Request { op: Some(op) };
            assert_eq!(
                pb::Request::decode(req.encode_to_vec().as_slice()).unwrap(),
                req
            );
        }
        assert_eq!(FEATURE_GESTURE, 8);
    }

    #[test]
    fn protocol_1_firmware_gets_no_curve_request() {
        let mut fw = FakeFw::new();
        fw.data.info.protocol_version = 1;
        fw.data.curve_info = None;
        let data = load_ext_data(&mut fw).unwrap();
        assert!(data.curve_info.is_none());
        let sent = crate::ext_model::params_for_send(&data.pointer.unwrap().current.unwrap(), 1);
        assert_eq!(sent.curve, 0);
    }

    #[test]
    fn the_new_proto_messages_round_trip() {
        let ci = pb::PointerCurveInfo {
            curves: 3,
            low_gain: Some(pb::Range {
                min: 200,
                max: 2000,
            }),
            smoothing: Some(pb::Range { min: 1, max: 16 }),
            ..Default::default()
        };
        let reply = pb::Response {
            result: Some(Res::PointerCurveInfo(ci.clone())),
        }
        .encode_to_vec();
        assert_eq!(
            pb::Response::decode(reply.as_slice()).unwrap().result,
            Some(Res::PointerCurveInfo(ci))
        );
        let p = pb::PointerParams {
            curve: pb::PointerCurve::Smooth as i32,
            low_gain: 900,
            high_gain: 2500,
            mid_speed: 30,
            ramp_width: 30,
            smoothing: 4,
            ..Default::default()
        };
        assert_eq!(
            pb::PointerParams::decode(p.encode_to_vec().as_slice()).unwrap(),
            p
        );
        let req = pb::Request {
            op: Some(Op::GetPointerCurveInfo(pb::Empty {})),
        };
        assert_eq!(
            pb::Request::decode(req.encode_to_vec().as_slice()).unwrap(),
            req
        );
        assert_eq!(field_name(Ctx::Pointer, 15), Some("立ち上がりのゆるやかさ"));
    }

    #[test]
    fn a_recheck_reads_only_the_pointer_and_keeps_the_edit_copy_out_of_it() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        fw.data.pointer.as_mut().unwrap().activity = crate::ext_model::POINTER_ACTIVITY_CURSOR;
        let done = run_ext_op(&mut fw, ExtOp::RefreshPointer, &mut seq).unwrap();
        assert!(
            matches!(&done, ExtDone::PointerRefreshed(p) if p.activity == crate::ext_model::POINTER_ACTIVITY_CURSOR)
        );
        assert!(fw.log.is_empty(), "nothing was written or saved");
        let mut local = load_ext_data(&mut FakeFw::new()).unwrap();
        local.absorb(done);
        assert_eq!(
            local.pointer.unwrap().activity,
            crate::ext_model::POINTER_ACTIVITY_CURSOR
        );
    }

    #[test]
    fn saving_one_feature_leaves_the_others_unsaved_and_re_reads() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        fw.data.unsaved = FEATURE_COMBO | FEATURE_MACRO;
        let done = run_ext_op(&mut fw, ExtOp::SaveFeature(FEATURE_COMBO), &mut seq).unwrap();
        assert!(matches!(&done, ExtDone::Reloaded(d) if d.unsaved == FEATURE_MACRO));
        assert_eq!(fw.log, vec!["save 1"]);
        // Discard reverts to the saved copy and reports what is still unsaved.
        fw.data.unsaved = FEATURE_POINTER | FEATURE_MACRO;
        let done = run_ext_op(&mut fw, ExtOp::DiscardFeature(FEATURE_POINTER), &mut seq).unwrap();
        assert!(matches!(&done, ExtDone::Reloaded(d) if d.unsaved == FEATURE_MACRO));
    }

    #[test]
    fn a_protocol_5_gesture_write_round_trips_the_extra_mask() {
        let mut fw = FakeFw::new();
        let mut seq = 0;
        let data = load_ext_data(&mut fw).unwrap();
        assert_eq!(data.info.protocol_version, 5);
        let info = data.gesture_info().unwrap().clone();
        assert_eq!(info.first_position, 42);
        assert_eq!(info.slots, 33);
        assert_eq!(info.extra, crate::ext_model::GESTURE_EXTRA_KNOWN);
        let mut edit = data.gesture.unwrap().current.unwrap();
        edit.tap_ms = 210;
        edit.extra = crate::ext_model::ExtraGesture::ThreeFingerTap.bit()
            | crate::ext_model::ExtraGesture::Rotate.bit()
            | crate::ext_model::ExtraGesture::CornerTap.bit();
        edit.rotate_step = 25;
        edit.corner_size = 100;
        edit.long_press_ms = 700;
        edit.guard_ms = 200;
        edit.slow_percent = 40;
        edit.cursor_inertia = 15;
        edit.scroll_inertia = 25;
        assert!(crate::ext_model::validate_gesture(&edit, &info).is_empty());
        let sent = crate::ext_model::gesture_for_send(&edit, &info);
        let done = run_ext_op(&mut fw, ExtOp::SetGesture(sent.clone()), &mut seq).unwrap();
        match done {
            ExtDone::Gesture { gesture, unsaved } => {
                let c = gesture.current.unwrap();
                assert_eq!(c.extra, sent.extra);
                assert_eq!(
                    (
                        c.tap_ms,
                        c.rotate_step,
                        c.corner_size,
                        c.long_press_ms,
                        c.guard_ms,
                        c.slow_percent,
                        c.cursor_inertia,
                        c.scroll_inertia
                    ),
                    (210, 25, 100, 700, 200, 40, 15, 25)
                );
                assert!(unsaved & FEATURE_GESTURE != 0);
            }
            other => panic!("{other:?}"),
        }
        // A bit the firmware does not report is refused with OUT_OF_RANGE on field 18.
        let mut bad = sent;
        bad.extra |= 1 << 20;
        let err = run_ext_op(&mut fw, ExtOp::SetGesture(bad), &mut seq).unwrap_err();
        let text = err.text(Ctx::Gesture);
        assert!(text.contains("対応していないジェスチャー"), "{text}");
        assert!(
            matches!(&err, RpcError::Device(e) if e.code == pb::ErrorCode::OutOfRange as i32 && e.field == 18)
        );
    }

    #[test]
    fn a_protocol_4_firmware_loads_the_old_gesture_fields_only() {
        let mut fw = FakeFw::new();
        fw.data.info.protocol_version = 4;
        let gi = fw.data.gesture_info.as_mut().unwrap();
        gi.extra = 0;
        gi.slots = 0;
        gi.first_position = 0;
        gi.rotate_step = None;
        gi.long_press_ms = None;
        gi.corner_size = None;
        gi.edge_width = None;
        gi.edge_step = None;
        gi.guard_ms = None;
        gi.slow_percent = None;
        gi.flick_ms = None;
        gi.right_margin = None;
        gi.cursor_inertia = None;
        gi.scroll_inertia = None;
        let mut seq = 0;
        let data = load_ext_data(&mut fw).unwrap();
        assert_eq!(data.info.protocol_version, 4);
        let info = data.gesture_info().unwrap().clone();
        assert!(crate::ext_model::gitems(&info).iter().all(|i| !matches!(
            i.item,
            crate::ext_model::GItem::LongPress
                | crate::ext_model::GItem::Rim
                | crate::ext_model::GItem::Rotate
        )));
        assert!(crate::ext_model::gesture_specs(&info)
            .iter()
            .all(|s| matches!(
                s.group,
                crate::ext_model::GGroup::Tap
                    | crate::ext_model::GGroup::Drag
                    | crate::ext_model::GGroup::Zoom
                    | crate::ext_model::GGroup::Swipe
                    | crate::ext_model::GGroup::Rim
            )));
        // The old fields still send whole; the protocol 5 fields stay at their defaults.
        let mut edit = data.gesture.unwrap().current.unwrap();
        edit.tap_ms = 200;
        edit.zoom_step = 12;
        edit.extra = 0;
        edit.long_press_ms = 0;
        let done = run_ext_op(&mut fw, ExtOp::SetGesture(edit.clone()), &mut seq).unwrap();
        match done {
            ExtDone::Gesture { gesture, .. } => {
                let c = gesture.current.unwrap();
                assert_eq!((c.tap_ms, c.zoom_step, c.extra), (200, 12, 0));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn errors_from_the_firmware_pass_through_as_device_errors() {
        struct Refuses;
        impl Device for Refuses {
            fn send(&mut self, _: Op) -> Result<Res, RpcError> {
                Err(RpcError::Device(pb::Error {
                    code: pb::ErrorCode::Duplicate as i32,
                    field: 0,
                    index: 0,
                }))
            }
        }
        let err =
            run_ext_op(&mut Refuses, ExtOp::SetCombo(pb::Combo::default()), &mut 0).unwrap_err();
        assert!(err.text(Ctx::Combo).contains("すでにあります"));
    }
}
