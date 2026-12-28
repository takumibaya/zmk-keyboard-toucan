mod actions;
mod changes;
mod demo;
mod devices;
mod ext_model;
mod keys;
mod model;
mod presets;
mod rpc;
mod settings;
mod view;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

actions!(toucan_studio, [Quit]);

/// The question shown before the app or a window closes while something would be lost.
fn confirm_discard(window: &mut Window, cx: &mut App, then: impl Fn(&mut Window, &mut App) + 'static) {
    let then = std::rc::Rc::new(then);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let then = then.clone();
        dialog
            .title("保存せずに閉じますか？")
            .description("送っていない下書きは失われます。お試し中の変更（キー割り当て・同時押し・マクロ・カーソル・ジェスチャー）は、キーボードの電源を切るまで有効で、再起動で元に戻ります。")
            .show_cancel(true)
            .ok_text("閉じる")
            .cancel_text("やめる")
            .on_ok(move |_, window, cx| {
                then(window, cx);
                true
            })
    });
}

fn has_unsaved(editor: &WeakEntity<Editor>, cx: &App) -> bool {
    editor.read_with(cx, |e, _| {
        e.snapshot.as_ref().is_some_and(|s| s.dirty) || !e.drafts.is_empty() || e.ext_unsaved() != 0 || e.ext_draft_count() != 0
    })
    .unwrap_or(false)
}

/// ⌘Q (Ctrl+Q elsewhere) and the app menu's 終了: asks first when something would be lost, then quits the app.
fn request_quit(handle: &AnyWindowHandle, editor: &WeakEntity<Editor>, cx: &mut App) {
    if !has_unsaved(editor, cx) {
        cx.quit();
        return;
    }
    _ = handle.update(cx, |_, window, cx| {
        window.activate_window();
        confirm_discard(window, cx, |_, cx| cx.quit());
        window.refresh();
    });
}
use ext_model::{ComboEdit, Ext, ExtDone, ExtOp, PField};
use model::{decode, DraftEdit, Drafts, Space, SpaceAdd, plan_board_drop, send_all, Assignment, BehaviorInfo, Catalog, Draft, Kind, ParamKind, Snapshot, param_kind};
use std::{cell::Cell, collections::HashSet, rc::Rc, time::Duration};
use toucan_studio_probe::connect;
use zmk_studio_api::proto::zmk::core::LockState;
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;
use zmk_studio_api::proto::zmk::meta::ErrorConditions;
use zmk_studio_api::{ClientError, StudioClient, transport::PlatformBleTransport};

type Client = StudioClient<PlatformBleTransport>;

pub fn now_hhmm() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// What the app knows about the connection; `busy` is tracked separately because the previous view stays on screen.
#[derive(Clone, PartialEq, Debug)]
pub enum Conn {
    Loading,
    Disconnected(String),
    Locked,
    Failed(String),
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Busy {
    Reading,
    Writing,
    Saving,
    Discarding,
}

/// Why the keyboard cannot be written right now. Unsaved changes are deliberately not an input:
/// ZMK Studio keeps any number of unsaved edits, so the dirty flag never blocks a write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WriteBlock {
    Demo,
    NotConnected,
    Locked,
    Failed,
    Busy(Busy),
}

impl WriteBlock {
    pub fn text(self) -> &'static str {
        match self {
            Self::Demo => "デモ表示のため書き込めません",
            Self::NotConnected => "未接続のため書き込めません。再読み込みしてください",
            Self::Locked => "キーボードがロック中です。解除してから再読み込みしてください",
            Self::Failed => "通信エラー中のため書き込めません。再読み込みしてください",
            Self::Busy(_) => "通信中です。完了までお待ちください",
        }
    }
}

/// Only sending to the keyboard (apply / save / discard / reload) is gated; editing drafts never is.
pub fn write_block(demo: bool, conn: &Conn, busy: Option<Busy>) -> Option<WriteBlock> {
    if demo {
        return Some(WriteBlock::Demo);
    }
    match conn {
        Conn::Ready => {}
        Conn::Locked => return Some(WriteBlock::Locked),
        Conn::Failed(_) => return Some(WriteBlock::Failed),
        Conn::Loading | Conn::Disconnected(_) => return Some(WriteBlock::NotConnected),
    }
    busy.map(WriteBlock::Busy)
}

pub enum Op {
    Read,
    /// "キーボードで試す": send the drafts in screen order, stopping at the first failure.
    Apply { edits: Vec<DraftEdit>, ext_edits: Vec<ExtOp> },
    /// Send any staged drafts first, then unsent extension drafts (`ext_edits`), then `save_changes` (when `keymap`),
    /// then save the extension features in `ext_mask`.
    Save { edits: Vec<DraftEdit>, keymap: bool, ext_mask: u32, ext_edits: Vec<ExtOp> },
    /// Revert the applied-but-unsaved keymap changes (when `keymap`) and the extension features in `ext_mask`.
    Discard { keymap: bool, ext_mask: u32 },
    /// A combo / macro / touchpad command.
    Ext(ExtOp),
}

enum Failure {
    NoDevice(String),
    Locked,
    Comm(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Keys,
    Presets,
    Combo,
    Macro,
    Gesture,
    Cursor,
}

fn classify(error: ClientError) -> Failure {
    match error {
        ClientError::Meta(ErrorConditions::UnlockRequired) => Failure::Locked,
        other => Failure::Comm(other.to_string()),
    }
}

fn read_snapshot(client: &mut Client, known: Option<Catalog>) -> Result<Snapshot, Failure> {
    let layouts = client.get_physical_layouts().map_err(classify)?;
    let keymap = client.get_keymap().map_err(classify)?;
    let dirty = client.check_unsaved_changes().map_err(classify)?;
    let layout = layouts
        .layouts
        .get(layouts.active_layout_index as usize)
        .ok_or_else(|| Failure::Comm("有効な物理レイアウトがありません".into()))?;
    // Protocol 5 layers carry the gesture action slots after the physical keys; layers may have more
    // bindings than the layout has keys, but never fewer, and every layer has the same count.
    model::validate_keymap(&keymap, layout.keys.len()).map_err(Failure::Comm)?;
    // Whole behavior catalog, not only the ones the array uses, so &mo etc. stay assignable.
    // Writes keep the catalog read at load time; it cannot change without a firmware change.
    let catalog = match known {
        Some(catalog) => catalog,
        None => {
            let mut details = Vec::new();
            for id in client.list_all_behaviors().map_err(classify)? {
                details.push(client.get_behavior_details(id).map_err(classify)?);
            }
            Catalog::from_details(details)
        }
    };
    Ok(Snapshot { keymap, layouts, dirty, catalog, loaded_at: now_hhmm() })
}

/// What a finished command tells the UI. Only a full read replaces the snapshot; writes are applied locally.
enum Done {
    Full(Snapshot, Ext),
    /// Drafts that reached the keyboard, and the failure that stopped the rest (if any).
    Tried { sent: Vec<DraftEdit>, done: Vec<ExtDone>, failed: Option<Failure> },
    Applied { sent: Vec<DraftEdit>, failed: Option<Failure> },
    /// `dirty` is `None` when the keymap was not part of the save. `ext` is the re-read extension data when it was saved.
    Saved { sent: Vec<DraftEdit>, dirty: Option<bool>, ext: Option<Ext>, ext_error: Option<String> },
    Discarded { keymap: Option<zmk_studio_api::proto::zmk::keymap::Keymap>, ext: Option<Ext>, ext_error: Option<String> },
    Ext(ExtDone),
}

struct Job {
    op: Op,
    /// The keyboard to connect to when `op` is a Read.
    id: String,
    reply: std::sync::mpsc::Sender<Result<Done, Failure>>,
}

/// The one connection: the Studio client plus the index of the firmware extension on it (resolved by name per connection).
struct Link {
    client: Client,
    ext_index: Option<u32>,
}

/// One thread owns the BLE connection for the life of the app; the UI only sends commands.
/// Round trips per command (connection already open):
///   Apply N drafts   N  (one set_layer_binding each; no re-read)      — was per key: connect + lock + set + layouts + keymap + unsaved
///   Save             N + 2 (sets, save_changes, check_unsaved_changes) + 1 per saved extension feature + a re-read of it
///   Discard          2  (discard_changes + get_keymap) + the extension re-read
///   Ext command      1 (+1 get_changes); macro write: one per 6 steps + list + get_changes
///   Read             connect + lock + layouts + keymap + unsaved + 1 + N behavior calls + list subsystems + the extension read
/// A failed command drops the connection; the next Read reconnects, and sending stays blocked until then.
fn spawn_worker() -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    std::thread::spawn(move || {
        let mut link: Option<Link> = None;
        let mut seq: u16 = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) & 0xFFFF) as u16;
        for Job { op, id, reply } in rx {
            let result = run_job(&id, &mut link, op, &mut seq);
            if matches!(result, Err(_) | Ok(Done::Applied { failed: Some(_), .. } | Done::Tried { failed: Some(_), .. })) {
                link = None;
            }
            _ = reply.send(result);
        }
    });
    tx
}

fn ext_failure(error: rpc::RpcError) -> Failure {
    match error {
        rpc::RpcError::Locked => Failure::Locked,
        other => Failure::Comm(other.text(rpc::Ctx::Other)),
    }
}

/// Reads the extension state. Firmware without it is a normal answer ("unsupported"), not an error.
fn load_ext(link: &mut Link) -> Result<Ext, Failure> {
    let Some(index) = link.ext_index else {
        return Ok(Ext::Unsupported("このファームには独自RPC（toucan__studio）がありません".into()));
    };
    let mut session = rpc::Session::new(&mut link.client, index);
    match rpc::load_ext_data(&mut session) {
        Ok(data) => Ok(Ext::Ready(Box::new(data))),
        Err(rpc::RpcError::NotSupported) => Ok(Ext::Unsupported("このファームには独自RPC（toucan__studio）がありません".into())),
        Err(e @ (rpc::RpcError::Locked | rpc::RpcError::Comm(_))) => Err(ext_failure(e)),
        Err(other) => Ok(Ext::Failed(other.text(rpc::Ctx::Other))),
    }
}

fn run_ext_op(link: &mut Link, op: ExtOp, seq: &mut u16) -> Result<Done, Failure> {
    let Some(index) = link.ext_index else {
        return Ok(Done::Ext(ExtDone::Rejected("このファームは独自RPCに対応していません".into())));
    };
    let ctx = op.ctx();
    let mut session = rpc::Session::new(&mut link.client, index);
    match rpc::run_ext_op(&mut session, op, seq) {
        Ok(done) => Ok(Done::Ext(done)),
        // A refusal is an answer, not a broken connection.
        Err(e @ (rpc::RpcError::Locked | rpc::RpcError::Comm(_))) => Err(ext_failure(e)),
        Err(other) => Ok(Done::Ext(ExtDone::Rejected(other.text(ctx)))),
    }
}

fn run_job(id: &str, link: &mut Option<Link>, op: Op, seq: &mut u16) -> Result<Done, Failure> {
    if matches!(op, Op::Read) {
        *link = None;
        let mut client = connect(id).map_err(|e| Failure::NoDevice(e.to_string()))?;
        client.set_call_timeout(Duration::from_secs(15));
        if client.get_lock_state().map_err(classify)? == LockState::ZmkStudioCoreLockStateLocked {
            return Err(Failure::Locked);
        }
        let mut snapshot = read_snapshot(&mut client, None)?;
        let ext_index = rpc::resolve_index(&mut client).map_err(ext_failure)?;
        let mut fresh = Link { client, ext_index };
        let ext = load_ext(&mut fresh)?;
        snapshot.catalog.tgs = ext.data().and_then(|d| d.gesture_info.as_ref()).map(|g| g.switch_behavior_id).filter(|id| *id != 0).map(|id| id as i32);
        snapshot.catalog.rtm = ext.data().and_then(|d| d.macro_info()).map(|m| m.behavior_id).filter(|id| *id != 0).map(|id| id as i32);
        *link = Some(fresh);
        return Ok(Done::Full(snapshot, ext));
    }
    let link = link.as_mut().ok_or_else(|| Failure::NoDevice("接続が切れています。再読み込みしてください".into()))?;
    let send = |edits: &[DraftEdit], client: &mut Client| {
        send_all(edits, |e| client.set_layer_binding(e.layer_id, e.position as i32, e.binding).map_err(classify))
    };
    match op {
        Op::Read => unreachable!(),
        Op::Apply { edits, ext_edits } => {
            let (sent, mut failed) = send(&edits, &mut link.client);
            let mut done = Vec::new();
            if failed.is_none() {
                for op in ext_edits {
                    match run_ext_op(link, op, seq) {
                        Ok(Done::Ext(result)) => {
                            let rejected = matches!(result, ExtDone::Rejected(_));
                            done.push(result);
                            if rejected {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(failure) => {
                            failed = Some(failure);
                            break;
                        }
                    }
                }
            }
            Ok(Done::Tried { sent, done, failed })
        }
        Op::Save { edits, keymap, ext_mask, ext_edits } => {
            let (sent, failed) = send(&edits, &mut link.client);
            if failed.is_some() {
                return Ok(Done::Applied { sent, failed });
            }
            let dirty = if keymap {
                link.client.save_changes().map_err(classify)?;
                Some(link.client.check_unsaved_changes().map_err(classify)?)
            } else {
                None
            };
            // Unsent extension drafts (combo / macro / cursor / gesture) go to the keyboard before
            // the features are persisted, so "保存" includes what the confirmation listed.
            for op in ext_edits {
                if let Done::Ext(ExtDone::Rejected(text)) = run_ext_op(link, op, seq)? {
                    return Ok(Done::Saved { sent, dirty, ext: None, ext_error: Some(text) });
                }
            }
            let (ext, ext_error) = match ext_op_result(link, (ext_mask != 0).then_some(ExtOp::SaveFeature(ext_mask)), seq)? {
                Some(ExtDone::Reloaded(data)) => (Some(Ext::Ready(data)), None),
                Some(ExtDone::Rejected(text)) => (None, Some(text)),
                _ => (None, None),
            };
            Ok(Done::Saved { sent, dirty, ext, ext_error })
        }
        Op::Discard { keymap, ext_mask } => {
            let keymap = if keymap {
                if !link.client.discard_changes().map_err(classify)? {
                    return Err(Failure::Comm("キーボードが変更を破棄できませんでした".into()));
                }
                Some(link.client.get_keymap().map_err(classify)?)
            } else {
                None
            };
            let (ext, ext_error) = match ext_op_result(link, (ext_mask != 0).then_some(ExtOp::DiscardFeature(ext_mask)), seq)? {
                Some(ExtDone::Reloaded(data)) => (Some(Ext::Ready(data)), None),
                Some(ExtDone::Rejected(text)) => (None, Some(text)),
                _ => (None, None),
            };
            Ok(Done::Discarded { keymap, ext, ext_error })
        }
        Op::Ext(ext_op) => run_ext_op(link, ext_op, seq),
    }
}

/// Runs an optional extension command inside a combined save / discard.
fn ext_op_result(link: &mut Link, op: Option<ExtOp>, seq: &mut u16) -> Result<Option<ExtDone>, Failure> {
    match op {
        None => Ok(None),
        Some(op) => match run_ext_op(link, op, seq)? {
            Done::Ext(done) => Ok(Some(done)),
            _ => Ok(None),
        },
    }
}

pub struct Editor {
    /// The device id to connect to; empty until the user picks one (no command-line argument, nothing saved).
    pub id: String,
    pub device_name: String,
    /// The connection-target picker is open.
    pub choosing: bool,
    pub devices: devices::DeviceState,
    pub demo: bool,
    pub conn: Conn,
    pub busy: Option<Busy>,
    pub snapshot: Option<Snapshot>,
    pub nav: Nav,
    pub layer: usize,
    pub selected: Option<usize>,
    pub hover: Option<usize>,
    /// The hovered key whose tooltip is showing (set after the hover delay; never during a drag).
    pub hover_shown: Option<usize>,
    pub draft: Option<Draft>,
    /// (layer id, position) written in this session and not yet saved.
    pub unsaved: HashSet<(u32, usize)>,
    pub copied: Option<BehaviorBinding>,
    /// Staged local edits; nothing here has been sent to the keyboard.
    pub drafts: Drafts,
    /// Earlier draft states, newest last, for ⌘Z.
    pub drafts_undo: Vec<changes::Undo>,
    /// The key whose picker edits are being merged into one undo step (consecutive modifier toggles).
    pub auto_key: Option<(u32, usize)>,
    /// The setting whose slider edits are being merged into one undo step.
    pub undo_feel: Option<Feel>,
    /// While a board key is dragged: where it started (to show ⇄ on both keys).
    pub swap_from: Option<usize>,
    worker: Option<std::sync::mpsc::Sender<Job>>,
    pub notice: Option<String>,
    pub category: Option<keys::Category>,
    pub cursor: usize,
    /// The list cursor is only shown after ↑↓ was used, so opening a key does not look like a pending choice.
    pub cursor_on: bool,
    pub search: Entity<InputState>,
    pub amount: Entity<InputState>,
    pub args: [Entity<InputState>; 2],
    pub list_scroll: UniformListScrollHandle,
    /// Palette (key tile list) search and category, independent of the inspector picker.
    pub palette_search: Entity<InputState>,
    pub palette_cat: Option<keys::Category>,
    /// Key under the pointer while dragging; only meaningful while a drag is active.
    pub drop_target: Option<usize>,
    /// Scratch slots, memory only.
    pub space: Space,
    pub preset_dir: std::path::PathBuf,
    pub presets: Vec<presets::Listed>,
    pub preset_input: Entity<InputState>,
    pub preset_include_drafts: bool,
    /// Set while the name field is renaming this preset instead of saving a new one.
    pub preset_rename: Option<String>,
    /// (message, is_error) shown on the presets screen.
    pub preset_msg: Option<(String, bool)>,
    /// Packed palette rows for the current query/category/width, reused across renders (e.g. while dragging).
    pub palette_cache: std::cell::RefCell<Option<view::PaletteCache>>,
    pub perf: std::cell::RefCell<view::Perf>,
    pub perf_on: bool,
    pub board: Rc<Cell<Bounds<Pixels>>>,
    /// Pixels per key unit used by the last board render (for hit testing).
    pub unit: Rc<Cell<f32>>,
    pub focus: FocusHandle,
    // ---- firmware extension screens (combos / macros / touchpad)
    pub ext: Ext,
    /// (message, is_error) shown at the top of the extension screens.
    pub ext_msg: Option<(String, bool)>,
    pub picker_target: PickerTarget,
    pub combo_edit: Option<ComboEdit>,
    /// The listed combo being edited (None for a new one), to tell whether anything changed.
    pub combo_original: Option<rpc::pb::Combo>,
    pub combo_timeout: Entity<InputState>,
    pub combo_idle: Entity<InputState>,
    pub combo_board: Rc<Cell<Bounds<Pixels>>>,
    pub combo_unit: Rc<Cell<f32>>,
    pub macro_edit: Option<MacroEdit>,
    pub step_wait: Entity<InputState>,
    pub step_tap: Entity<InputState>,
    pub pointer_edit: Option<rpc::pb::PointerParams>,
    /// The gesture settings being edited.
    pub gesture_edit: Option<rpc::pb::TouchGestureParams>,
    /// Feel sliders and number inputs, rebuilt when the firmware's ranges change.
    pub controls: Vec<Control>,
    controls_for: Option<(Option<(rpc::pb::PointerInfo, Option<rpc::pb::PointerCurveInfo>)>, Option<rpc::pb::TouchGestureInfo>)>,
    pub controls_sync: bool,
    /// The selected row of the gesture screen and the selected direction on it.
    pub gesture_item: ext_model::GItem,
    pub gesture_dir: Option<ext_model::GDir>,
    /// The action slot whose action is being chosen (right pane).
    pub chooser: Option<u32>,
    pub chooser_search: Entity<InputState>,
    /// The corner row picked last (a click on a corner of the figure goes there).
    pub last_corner: ext_model::GItem,
    /// "数値で調整" is open (kept while the app runs).
    pub numbers_open: bool,
    /// The bounds of the pad figure, for its hit test.
    pub pad_cell: Rc<Cell<Bounds<Pixels>>>,
    /// The key whose legend and changes popovers are controlled.
    pub changes_open: bool,
    /// The user pressed 動作を再確認 since the last full read (needed before "acceleration is not used" is asserted).
    pub pointer_checks: u32,
    /// Unsent gesture edits, as a diff over the keyboard's current values. Kept through reads and
    /// saves of other features, counted by the unsaved state and sent by "保存".
    pub gesture_draft: ext_model::GestureDraft,
    /// Unsent cursor (pointer) edits, as a diff over the keyboard's current values.
    pub pointer_draft: ext_model::PointerDraft,
}

/// What the assignment picker (right pane) is choosing a value for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerTarget {
    /// The selected board key (the normal key-assignment flow).
    Key,
    ComboBinding,
    MacroStep(usize),
    /// A gesture action slot, on the layer chosen on the gesture screen.
    Gesture(u32),
}

/// The macro editor's working copy of one slot.
#[derive(Clone)]
pub struct MacroEdit {
    pub slot: u32,
    pub steps: Vec<rpc::pb::MacroStep>,
    pub original: Vec<rpc::pb::MacroStep>,
    pub selected: Option<usize>,
    /// The slot's steps are being read from the keyboard.
    pub loading: bool,
}

fn pointer_feel_value(p: &rpc::pb::PointerParams, feel: Feel) -> u32 {
    let ratio = |mul: u32, div: u32| (mul as u64 * 1000 / div.max(1) as u64) as u32;
    match feel {
        Feel::Pointer(f) => ext_model::pget(p, f),
        Feel::CursorSpeed => ratio(p.xy_mul, p.xy_div),
        Feel::ScrollSpeed => ratio(p.scroll_mul, p.scroll_div),
        Feel::Gesture(_) => 0,
    }
}

/// Which value a feel slider changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Feel {
    Gesture(ext_model::GField),
    Pointer(PField),
    /// Cursor speed (`xy_mul` / `xy_div`).
    CursorSpeed,
    /// Scroll speed (`scroll_mul` / `scroll_div`).
    ScrollSpeed,
}

/// A feel slider (0..=100) and, for plain fields, its number input.
pub struct Control {
    pub feel: Feel,
    pub spec: ext_model::FeelSpec,
    pub slider: Entity<SliderState>,
    pub input: Option<Entity<InputState>>,
}

impl Editor {
    /// Apply / save / discard need an idle, unlocked connection. Editing drafts does not.
    pub fn writable(&self) -> bool {
        self.write_block().is_none()
    }

    pub fn write_block(&self) -> Option<WriteBlock> {
        write_block(self.demo, &self.conn, self.busy)
    }

    pub fn catalog(&self) -> Option<&Catalog> {
        self.snapshot.as_ref().map(|s| &s.catalog)
    }

    pub fn layer_id(&self) -> Option<u32> {
        Some(self.snapshot.as_ref()?.keymap.layers.get(self.layer)?.id)
    }

    /// What the keyboard has on the selected key.
    pub fn current(&self) -> Option<Assignment> {
        self.snapshot.as_ref()?.assignment(self.layer, self.selected?)
    }

    pub fn staged_binding(&self, layer_id: u32, position: usize) -> Option<BehaviorBinding> {
        self.drafts.get(layer_id, position)
    }

    /// The key as it will be once drafts are applied: the staged draft if any, else the keyboard's value.
    pub fn effective(&self) -> Option<Assignment> {
        let snapshot = self.snapshot.as_ref()?;
        match self.staged_binding(self.layer_id()?, self.selected?) {
            Some(binding) => Some(decode(&snapshot.catalog, &binding)),
            None => self.current(),
        }
    }

    /// The picker's draft as an assignment, only when it differs from the effective one.
    pub fn pending(&self) -> Option<Assignment> {
        let draft = self.draft.as_ref()?;
        let assignment = draft.assignment(self.catalog()?)?;
        (Some(&assignment) != self.effective().as_ref()).then_some(assignment)
    }

    pub fn dangerous_drafts(&self) -> usize {
        let Some(catalog) = self.catalog() else { return 0 };
        self.drafts.items.iter().filter(|d| decode(catalog, &d.binding).is_dangerous()).count()
    }

    pub fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        if self.demo || self.busy.is_some() {
            return;
        }
        if !matches!(op, Op::Read) && self.conn != Conn::Ready {
            return;
        }
        if matches!(op, Op::Read) && self.id.is_empty() {
            self.conn = Conn::Disconnected("接続先が選ばれていません".into());
            self.choosing = true;
            self.scan_devices(cx);
            return;
        }
        self.busy = Some(match &op {
            Op::Read => Busy::Reading,
            Op::Ext(ExtOp::GetMacro(_) | ExtOp::RefreshPointer | ExtOp::RefreshGesture) => Busy::Reading,
            Op::Apply { .. } | Op::Ext(_) => Busy::Writing,
            Op::Save { .. } => Busy::Saving,
            Op::Discard { .. } => Busy::Discarding,
        });
        self.notice = None;
        cx.notify();
        let Some(worker) = self.worker.clone() else { return };
        let (reply, answer) = std::sync::mpsc::channel();
        let sent = worker.send(Job { op, id: self.id.clone(), reply }).is_ok();
        cx.spawn(async move |view, cx| {
            let result = if sent {
                cx.background_spawn(async move { answer.recv().unwrap_or_else(|_| Err(Failure::Comm("通信スレッドが停止しました".into()))) }).await
            } else {
                Err(Failure::Comm("通信スレッドが停止しました".into()))
            };
            _ = view.update(cx, |this, cx| {
                this.busy = None;
                // Sending, saving or re-reading changes what "the keyboard's value" is, so earlier draft states no longer apply.
                if !matches!(result, Ok(Done::Ext(_))) {
                    this.drafts_undo.clear();
                }
                match result {
                    Ok(Done::Full(snapshot, ext)) => {
                        settings::log(&format!("接続しました: {}（レイヤー {}・拡張 {}）", this.id, snapshot.keymap.layers.len(), match &ext { Ext::Ready(_) => "あり", Ext::Unsupported(_) => "なし", _ => "不明" }));
                        this.conn = Conn::Ready;
                        if !snapshot.dirty {
                            this.unsaved.clear();
                        }
                        this.layer = this.layer.min(snapshot.keymap.layers.len() - 1);
                        // Selection may point at a keymap position past the physical keys (a gesture
                        // action slot); keep anything the layers still have a binding for.
                        let binding_count = snapshot.binding_count();
                        this.selected = this.selected.filter(|&p| p < binding_count);
                        this.snapshot = Some(snapshot);
                        this.ext = ext;
                        this.reset_ext_edits();
                    }
                    Ok(Done::Tried { sent, done, failed }) => {
                        this.absorb_sent(&sent);
                        for result in done {
                            this.absorb_ext(result);
                        }
                        if let Some(failure) = failed {
                            let reason = this.set_failure(failure);
                            settings::log(&format!("送信に失敗: {reason}"));
                            this.notice = Some(format!("途中で送れなくなりました。残りは下書きのままです（{reason}）"));
                        }
                    }
                    Ok(Done::Applied { sent, failed }) => {
                        this.absorb_sent(&sent);
                        if let Some(failure) = failed {
                            let reason = this.set_failure(failure);
                            settings::log(&format!("適用に失敗: {reason}"));
                            this.notice = Some(format!(
                                "{}件を送りました。残り{}件は下書きのままです（{reason}）",
                                sent.len(),
                                this.drafts.len()
                            ));
                        }
                    }
                    Ok(Done::Saved { sent, dirty, ext, ext_error }) => {
                        this.absorb_sent(&sent);
                        if let Some(dirty) = dirty {
                            if let Some(snapshot) = this.snapshot.as_mut() {
                                snapshot.dirty = dirty;
                            }
                            this.unsaved.clear();
                        }
                        if let Some(ext) = ext {
                            this.ext = ext;
                            this.combo_edit = None;
                            this.macro_edit = None;
                            this.reset_ext_edits();
                            this.ext_msg = Some(("保存しました".into(), false));
                        }
                        if let Some(text) = ext_error {
                            this.notice = Some(format!("キー割り当ては保存しましたが、拡張機能の保存に失敗しました（{text}）"));
                            this.ext_msg = Some((text, true));
                        }
                    }
                    Ok(Done::Discarded { keymap, ext, ext_error }) => {
                        if let Some(keymap) = keymap {
                            if let Some(snapshot) = this.snapshot.as_mut() {
                                snapshot.keymap = keymap;
                                snapshot.dirty = false;
                            }
                            this.unsaved.clear();
                        }
                        if let Some(ext) = ext {
                            this.ext = ext;
                            this.reset_ext_edits();
                            this.ext_msg = Some(("保存した状態に戻しました".into(), false));
                        }
                        if let Some(text) = ext_error {
                            this.ext_msg = Some((text, true));
                        }
                    }
                    Ok(Done::Ext(done)) => this.absorb_ext(done),
                    Err(failure) => {
                        let reason = this.set_failure(failure);
                        settings::log(&format!("エラー: {reason}"));
                    }
                }
                this.reset_draft();
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------ connection target

    /// Scans for ZMK Studio keyboards off the UI thread.
    pub fn scan_devices(&mut self, cx: &mut Context<Self>) {
        if self.demo || self.devices == devices::DeviceState::Scanning {
            return;
        }
        self.devices = devices::DeviceState::Scanning;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx.background_spawn(async move { devices::scan() }).await;
            _ = view.update(cx, |this, cx| {
                this.devices = match result {
                    Ok(list) => {
                        settings::log(&format!("Bluetooth 検索: {} 台見つかりました", list.len()));
                        devices::DeviceState::Found(list)
                    }
                    Err(e) => {
                        settings::log(&format!("Bluetooth 検索に失敗: {e}"));
                        devices::DeviceState::Failed(e)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_device_picker(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            return;
        }
        self.choosing = true;
        self.scan_devices(cx);
        cx.notify();
    }

    /// Connects to the picked keyboard and remembers it for the next start.
    pub fn choose_device(&mut self, choice: devices::DeviceChoice, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let saved = settings::Settings { device_id: Some(choice.id.clone()), device_name: Some(choice.name.clone()) };
        match settings::save(&settings::settings_dir(), &saved) {
            Ok(()) => settings::log(&format!("接続先を保存: {} ({})", choice.id, choice.name)),
            Err(e) => {
                settings::log(&e);
                self.notice = Some(format!("接続先は使えますが、次回のために保存できませんでした（{e}）"));
            }
        }
        self.id = choice.id;
        self.device_name = choice.name;
        self.choosing = false;
        self.snapshot = None;
        self.ext = Ext::Unknown;
        self.conn = Conn::Loading;
        self.run(Op::Read, cx);
    }

    /// Applies an extension result to the local copy and refreshes whichever editor it concerns.
    fn absorb_ext(&mut self, done: ExtDone) {
        let Some(data) = self.ext.data_mut() else { return };
        let for_ui = done.clone();
        if let Some(text) = data.absorb(done) {
            if let Some(m) = self.macro_edit.as_mut() {
                m.loading = false;
            }
            settings::log(&format!("拡張機能の要求が拒否されました: {text}"));
            self.ext_msg = Some((text, true));
            return;
        }
        match for_ui {
            ExtDone::Combo { combo, .. } => {
                if self.combo_edit.as_ref().is_some_and(|e| e.slot == combo.slot) {
                    self.combo_edit = None;
                    self.combo_original = None;
                }
                self.ext_msg = Some((format!("同時押し {} を送りました。保存するまでは再起動で元に戻ります", combo.slot + 1), false));
            }
            ExtDone::MacroSteps { slot, steps } => {
                if let Some(m) = self.macro_edit.as_mut().filter(|m| m.slot == slot) {
                    m.steps = steps.clone();
                    m.original = steps;
                    m.loading = false;
                }
            }
            ExtDone::MacroWritten { slot, steps, .. } => {
                if let Some(m) = self.macro_edit.as_mut().filter(|m| m.slot == slot) {
                    m.steps = steps.clone();
                    m.original = steps;
                    m.selected = m.selected.filter(|i| *i < m.steps.len());
                }
                self.ext_msg = Some((format!("マクロ {} を送りました。保存するまでは再起動で元に戻ります", slot + 1), false));
            }
            ExtDone::PointerRefreshed(_) => {}
            ExtDone::Pointer { pointer, .. } => {
                if let Some(current) = pointer.current.as_ref() {
                    self.pointer_draft.prune(current);
                }
                self.pointer_edit = pointer.current.clone().map(|c| self.pointer_draft.apply(&c));
                self.controls_sync = true;
                self.ext_msg = Some(("カーソルの設定を送りました。保存するまでは再起動で元に戻ります".into(), false));
            }
            // The screen was re-read on opening: drafts stay on top of the fresh values.
            ExtDone::GestureRefreshed(gesture) => {
                if let Some(current) = gesture.current.as_ref() {
                    self.gesture_draft.prune(current);
                    self.gesture_edit = Some(self.gesture_draft.apply(current));
                    self.controls_sync = true;
                }
            }
            ExtDone::Gesture { gesture, .. } => {
                if let Some(current) = gesture.current.as_ref() {
                    self.gesture_draft.prune(current);
                }
                self.gesture_edit = gesture.current.clone().map(|c| self.gesture_draft.apply(&c));
                self.controls_sync = true;
                self.ext_msg = Some(("ジェスチャーの設定を送りました。保存するまでは再起動で元に戻ります".into(), false));
            }
            ExtDone::Reloaded(_) => {
                self.reset_ext_edits();
                self.ext_msg = Some(("キーボードの値を読み直しました".into(), false));
            }
            ExtDone::Rejected(_) => {}
        }
    }

    /// After a full read or a save / discard: editors start over from what the keyboard has.
    /// Unsent drafts are diffs over the keyboard's values, so they survive a read or a save of
    /// another feature: only entries that now equal the read values drop out.
    pub fn reset_ext_edits(&mut self) {
        if !self.combo_draft() {
            self.combo_edit = None;
            self.combo_original = None;
        }
        if !self.macro_draft() {
            self.macro_edit = None;
        }
        self.picker_target = PickerTarget::Key;
        let current_pointer = self.ext.data().and_then(|d| d.pointer.as_ref()).and_then(|p| p.current.clone());
        self.pointer_edit = current_pointer.as_ref().map(|c| {
            self.pointer_draft.prune(c);
            self.pointer_draft.apply(c)
        });
        self.pointer_checks = 0;
        let current_gesture = self.ext.data().and_then(|d| d.gesture.as_ref()).and_then(|g| g.current.clone());
        self.gesture_edit = current_gesture.as_ref().map(|c| {
            self.gesture_draft.prune(c);
            self.gesture_draft.apply(c)
        });
        self.controls_sync = true;
        self.undo_feel = None;
    }

    /// Recomputes the gesture draft from the edit copy and the keyboard's current values.
    fn sync_gesture_draft(&mut self) {
        if let (Some(edit), Some(current)) = (
            self.gesture_edit.as_ref(),
            self.ext.data().and_then(|d| d.gesture.as_ref()).and_then(|g| g.current.as_ref()),
        ) {
            self.gesture_draft = ext_model::GestureDraft::diff(edit, current);
        }
    }

    /// Recomputes the cursor draft from the edit copy and the keyboard's current values.
    fn sync_pointer_draft(&mut self) {
        if let (Some(edit), Some(current)) = (
            self.pointer_edit.as_ref(),
            self.ext.data().and_then(|d| d.pointer.as_ref()).and_then(|p| p.current.as_ref()),
        ) {
            self.pointer_draft = ext_model::PointerDraft::diff(edit, current);
        }
    }

    /// Unsent combo editor changes (the combo being edited differs from the listed one).
    pub fn combo_draft(&self) -> bool {
        self.combo_edit.as_ref().is_some_and(|e| e.to_combo().is_some() && ext_model::combo_changed(e, self.combo_original.as_ref()))
    }

    /// Unsent macro editor changes (the loaded steps differ from the edited steps).
    pub fn macro_draft(&self) -> bool {
        self.macro_edit.as_ref().is_some_and(|m| !m.loading && m.steps != m.original)
    }

    /// Unsent extension changes across every screen (toolbar 下書き count).
    pub fn ext_draft_count(&self) -> usize {
        self.gesture_draft.len()
            + self.pointer_draft.len()
            + usize::from(self.combo_draft())
            + usize::from(self.macro_draft())
    }

    /// The combo draft as a request body, when there is one.
    fn pending_combo(&self) -> Option<rpc::pb::Combo> {
        self.combo_draft().then(|| self.combo_edit.as_ref()?.to_combo()).flatten()
    }

    /// The macro draft as (slot, steps, chunk size), when there is one.
    fn pending_macro(&self) -> Option<(u32, Vec<rpc::pb::MacroStep>, u32)> {
        if !self.macro_draft() {
            return None;
        }
        let m = self.macro_edit.as_ref()?;
        let chunk_steps = self.ext.data().and_then(|d| d.macro_info()).map_or(6, |i| i.chunk_steps);
        Some((m.slot, m.steps.clone(), chunk_steps))
    }

    /// Records drafts that reached the keyboard: local snapshot updated key by key, no re-read.
    fn absorb_sent(&mut self, sent: &[DraftEdit]) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            for e in sent {
                if snapshot.set_binding(e.layer_id, e.position, e.binding) {
                    self.unsaved.insert((e.layer_id, e.position));
                }
            }
            if !sent.is_empty() {
                snapshot.dirty = true;
            }
        }
        self.drafts.retire(sent);
    }

    fn set_failure(&mut self, failure: Failure) -> String {
        match failure {
            Failure::NoDevice(reason) => {
                self.conn = Conn::Disconnected(reason.clone());
                reason
            }
            Failure::Locked => {
                self.conn = Conn::Locked;
                "キーボードがロックされています".into()
            }
            Failure::Comm(reason) => {
                self.conn = Conn::Failed(reason.clone());
                reason
            }
        }
    }

    pub fn reset_draft(&mut self) {
        if self.picker_target != PickerTarget::Key {
            return;
        }
        self.draft = self.effective().map(|a| Draft::from_assignment(&a));
        self.cursor = 0;
        self.cursor_on = false;
    }

    /// Mirrors the draft into the text inputs (they are the only editable view of args and amount).
    pub fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (args, amount) = match &self.draft {
            Some(d) => (d.args, d.amount),
            None => ([None; 2], None),
        };
        for (input, value) in self.args.iter().zip(args) {
            let text = value.map(|v| v.to_string()).unwrap_or_default();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        let text = amount.map(|v| v.to_string()).unwrap_or_default();
        self.amount.update(cx, |s, cx| s.set_value(text, window, cx));
    }

    pub fn select(&mut self, position: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = position;
        self.auto_key = None;
        self.notice = None;
        self.reset_draft();
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.sync_inputs(window, cx);
        self.scroll_list_to_chosen(cx);
        cx.notify();
    }

    pub fn scroll_list_to_chosen(&self, cx: &App) {
        let chosen = self.draft.as_ref().and_then(Draft::selected_key);
        if let Some(index) = chosen.and_then(|u| self.filtered(cx).iter().position(|e| e.usage == u)) {
            self.list_scroll.scroll_to_item(index, ScrollStrategy::Top);
        }
    }

    pub fn set_layer(&mut self, layer: usize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.snapshot.as_ref().map_or(0, |s| s.keymap.layers.len());
        if layer < count && layer != self.layer {
            self.layer = layer;
            let selected = self.selected;
            self.select(selected, window, cx);
        }
    }

    pub fn edit_draft(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Draft)) {
        self.edit_draft_with(false, cx, edit);
    }

    /// Edits the picker's draft and, once it is a complete assignment that differs from the key's, stages it right
    /// away (no button). `coalesce`: consecutive edits of the same key become one undo step (modifier toggles).
    pub fn edit_draft_with(&mut self, coalesce: bool, cx: &mut Context<Self>, edit: impl FnOnce(&mut Draft)) {
        if let Some(draft) = self.draft.as_mut() {
            edit(draft);
        }
        self.auto_stage(coalesce);
        cx.notify();
    }

    fn auto_stage(&mut self, coalesce: bool) {
        if self.picker_target != PickerTarget::Key {
            return;
        }
        let (Some(position), Some(layer_id), Some(snapshot), Some(assignment)) = (self.selected, self.layer_id(), self.snapshot.as_ref(), self.pending()) else { return };
        let Ok(binding) = assignment.to_binding(&snapshot.catalog) else { return };
        let on_device = snapshot.binding(self.layer, position);
        if !coalesce || self.auto_key != Some((layer_id, position)) {
            self.push_undo();
        }
        self.drafts.stage(layer_id, position, binding, on_device);
        self.auto_key = coalesce.then_some((layer_id, position));
        self.notice = None;
    }

    /// 「この下書きを取り消す」: the key goes back to the keyboard's value.
    pub fn discard_key_draft(&mut self, cx: &mut Context<Self>) {
        let (Some(layer_id), Some(position)) = (self.layer_id(), self.selected) else { return };
        if self.drafts.get(layer_id, position).is_some() {
            self.push_undo();
            self.drafts.remove(layer_id, position);
            self.notice = None;
            self.reset_draft();
            cx.notify();
        }
    }

    pub fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let available = self.catalog().is_some_and(|c| kind.available(c));
        if !available {
            return;
        }
        let custom_default = self.catalog().and_then(|c| c.customs().next().map(|b| b.id));
        // Only the tab changes: nothing is staged until the user picks or changes something inside it.
        if let Some(draft) = self.draft.as_mut() {
            draft.switch_kind(kind, custom_default);
        }
        cx.notify();
        self.cursor = 0;
        self.scroll_list_to_chosen(cx);
    }

    pub fn pick_key(&mut self, usage: zmk_studio_api::HidUsage, cx: &mut Context<Self>) {
        self.edit_draft(cx, |d| d.set_key(usage));
    }

    pub fn cancel_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_target = PickerTarget::Key;
        self.notice = None;
        self.reset_draft();
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.sync_inputs(window, cx);
        cx.notify();
    }

    // ------------------------------------------------------------ presets

    pub fn refresh_presets(&mut self) {
        self.presets = presets::list(&self.preset_dir);
    }

    fn preset_say(&mut self, message: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.preset_msg = Some((message.into(), error));
        cx.notify();
    }

    /// The name field's "保存" (or "名前を変更" while renaming).
    pub fn preset_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.preset_input.read(cx).value().trim().to_string();
        if presets::file_stem(&name).is_empty() {
            self.preset_say("名前を入力してください", true, cx);
            return;
        }
        if let Some(old) = self.preset_rename.clone() {
            if presets::file_stem(&old) != presets::file_stem(&name) && presets::exists(&self.preset_dir, &name) {
                self.preset_say(format!("「{name}」はすでにあります"), true, cx);
                return;
            }
            match presets::rename(&self.preset_dir, &old, &name) {
                Ok(()) => {
                    self.preset_rename = None;
                    self.preset_input.update(cx, |s, cx| s.set_value("", window, cx));
                    self.refresh_presets();
                    self.preset_say(format!("「{old}」を「{name}」に変更しました"), false, cx);
                }
                Err(e) => self.preset_say(e, true, cx),
            }
            return;
        }
        if self.snapshot.is_none() {
            self.preset_say("キーボードの配置を読み込んでから保存してください", true, cx);
            return;
        }
        if presets::exists(&self.preset_dir, &name) {
            let view = cx.entity();
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (view, name2) = (view.clone(), name.clone());
                dialog
                    .title("同じ名前のプリセットを上書きしますか？")
                    .description(format!("「{name}」はすでにあります。上書きすると元の内容は戻せません。"))
                    .show_cancel(true)
                    .ok_text("上書き")
                    .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                    .cancel_text("やめる")
                    .on_ok(move |_, _, cx| {
                        view.update(cx, |this, cx| this.preset_save_as(name2.clone(), cx));
                        true
                    })
            });
        } else {
            self.preset_save_as(name, cx);
        }
    }

    fn preset_save_as(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else { return };
        let keymap = snapshot.effective_keymap(&self.drafts, self.preset_include_drafts);
        let saved_at = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let layout = snapshot.layout();
        let preset = presets::capture(&name, &saved_at, &layout.name, &snapshot.catalog, &snapshot.layer_list(), &keymap, snapshot.physical_key_count());
        let with_drafts = self.preset_include_drafts && !self.drafts.is_empty();
        match presets::save(&self.preset_dir, &preset) {
            Ok(()) => {
                self.refresh_presets();
                self.preset_say(format!("「{name}」を保存しました（{}{}レイヤー・{}キー）", if with_drafts { "下書きを含む・" } else { "" }, preset.layers.len(), preset.key_count), false, cx);
            }
            Err(e) => self.preset_say(e, true, cx),
        }
    }

    pub fn preset_start_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.preset_input.update(cx, |s, cx| s.set_value(name.clone(), window, cx));
        self.preset_rename = Some(name);
        self.preset_msg = None;
        cx.notify();
    }

    pub fn preset_cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preset_rename = None;
        self.preset_input.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    pub fn preset_confirm_delete(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, name2) = (view.clone(), name.clone());
            dialog
                .title("プリセットを削除しますか？")
                .description(format!("「{name}」を削除します。元には戻せません。"))
                .show_cancel(true)
                .ok_text("削除")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .cancel_text("やめる")
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| match presets::delete(&this.preset_dir, &name2) {
                        Ok(()) => {
                            this.refresh_presets();
                            this.preset_say(format!("「{name2}」を削除しました"), false, cx);
                        }
                        Err(e) => this.preset_say(e, true, cx),
                    });
                    true
                })
        });
    }

    /// Loads a preset as drafts (nothing is sent to the keyboard). Asks first when drafts already exist.
    pub fn preset_load(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.is_none() {
            self.preset_say("キーボードの配置を読み込んでから、プリセットを読み込んでください", true, cx);
            return;
        }
        if self.drafts.is_empty() {
            self.preset_apply(&name, presets::LoadMode::Replace, cx);
            return;
        }
        let view = cx.entity();
        let count = self.drafts.len();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let button = |id: &'static str, label: &'static str, mode: Option<presets::LoadMode>| {
                let (view, name) = (view.clone(), name.clone());
                let b = Button::new(id).label(label);
                let b = if mode == Some(presets::LoadMode::Replace) { b.primary() } else { b };
                b.on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    if let Some(mode) = mode {
                        view.update(cx, |this, cx| this.preset_apply(&name, mode, cx));
                    }
                })
            };
            dialog
                .title("既存の下書きがあります")
                .description(format!("下書きが {count} 件あります。プリセット「{name}」をどう読み込みますか？\n置き換え: 既存の下書きを捨てる　統合: 既存の下書きを残し、プリセットのキーを上書きする"))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("pl-abort", "中止", None))
                        .child(button("pl-merge", "統合", Some(presets::LoadMode::Merge)))
                        .child(button("pl-replace", "置き換え", Some(presets::LoadMode::Replace))),
                )
        });
    }

    fn preset_apply(&mut self, name: &str, mode: presets::LoadMode, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else { return };
        let Some(preset) = self.presets.iter().filter_map(|l| l.preset.as_ref().ok()).find(|p| p.name == name).cloned() else {
            self.preset_say("プリセットが見つかりません", true, cx);
            return;
        };
        let plan = presets::plan_load(&preset, &snapshot.catalog, &snapshot.layer_list(), snapshot.layout().keys.len());
        let ids: Vec<u32> = snapshot.keymap.layers.iter().map(|l| l.id).collect();
        let device = |layer_id: u32, position: usize| ids.iter().position(|id| *id == layer_id).and_then(|i| snapshot.binding(i, position));
        let mut drafts = std::mem::take(&mut self.drafts);
        let changed = presets::apply_plan(&mut drafts, &plan, device, mode);
        self.drafts = drafts;
        self.reset_draft();
        let warn = plan.warnings.len();
        self.nav = Nav::Keys;
        self.notice = None;
        self.preset_msg = Some((format!("「{name}」から {changed} 件を下書きにしました{}", if warn > 0 { format!("（警告 {warn} 件）") } else { String::new() }), false));
        cx.notify();
    }

    /// Adds `binding` to the drafts for `position` on the current layer. Local only.
    pub fn stage(&mut self, position: usize, binding: BehaviorBinding, cx: &mut Context<Self>) {
        let (Some(layer_id), Some(snapshot)) = (self.layer_id(), self.snapshot.as_ref()) else { return };
        let on_device = snapshot.binding(self.layer, position);
        self.push_undo();
        self.drafts.stage(layer_id, position, binding, on_device);
        self.notice = None;
        if self.selected == Some(position) {
            self.reset_draft();
        }
        cx.notify();
    }

    /// The picker's "下書きに追加": stages the picked assignment on the selected key.
    pub fn apply(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_target != PickerTarget::Key {
            self.commit_picker(cx);
            return;
        }
        // Picks reach the drafts as they are made; this only reports an assignment the keyboard cannot take.
        if let (Some(snapshot), Some(assignment)) = (self.snapshot.as_ref(), self.pending())
            && let Err(message) = assignment.to_binding(&snapshot.catalog)
        {
            self.notice = Some(message);
            cx.notify();
        }
    }

    /// A palette tile or Space slot dropped on a key: stage it (local only).
    pub fn write_dropped(&mut self, binding: Result<BehaviorBinding, String>, cx: &mut Context<Self>) {
        let target = self.drop_target.take();
        let key_count = self.snapshot.as_ref().map_or(0, |s| s.layout().keys.len());
        match (plan_board_drop(target, key_count), binding) {
            (Ok(position), Ok(binding)) => self.stage(position, binding, cx),
            (Err(message), _) | (_, Err(message)) => {
                self.notice = Some(message);
                cx.notify();
            }
        }
    }

    pub fn add_to_space(&mut self, binding: BehaviorBinding, cx: &mut Context<Self>) {
        self.notice = match self.space.add(binding) {
            SpaceAdd::Added => None,
            SpaceAdd::Duplicate => Some("同じ割り当てがすでに仮置きにあります".into()),
            SpaceAdd::Full => Some(format!("仮置きは最大 {} 個までです", Space::MAX)),
        };
        cx.notify();
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let (Some(binding), Some(position)) = (self.copied, self.selected) {
            self.stage(position, binding, cx);
        }
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        if let (Some(snapshot), Some(position), Some(layer_id)) = (self.snapshot.as_ref(), self.selected, self.layer_id()) {
            // Copy what the key will be once drafts are applied.
            self.copied = self.staged_binding(layer_id, position).or_else(|| snapshot.binding(self.layer, position));
            cx.notify();
        }
    }

    /// A board key dropped on another board key: their assignments trade places (drafts only, same layer).
    pub fn swap_dropped(&mut self, from: usize, cx: &mut Context<Self>) {
        let to = self.drop_target.take();
        self.swap_from = None;
        let (Some(to), Some(layer_id), Some(snapshot)) = (to, self.layer_id(), self.snapshot.as_ref()) else { return };
        let (Some(a), Some(b)) = (snapshot.binding(self.layer, from), snapshot.binding(self.layer, to)) else { return };
        self.push_undo();
        if self.drafts.swap(layer_id, (from, a), (to, b)) {
            self.notice = None;
            self.reset_draft();
        } else {
            self.drafts_undo.pop();
        }
        cx.notify();
    }

    pub fn ext_unsaved(&self) -> u32 {
        self.ext.data().map_or(0, |d| d.unsaved)
    }

    pub fn confirm_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.snapshot.as_ref().is_some_and(|s| s.dirty);
        let mut ext_mask = self.ext_unsaved();
        let ext_drafts = self.ext_draft_count();
        if !dirty && self.drafts.is_empty() && ext_mask == 0 && ext_drafts == 0 {
            return;
        }
        if let Some(block) = self.write_block() {
            self.notice = Some(block.text().into());
            cx.notify();
            return;
        }
        let edits = self.drafts.items.clone();
        let keymap = dirty || !edits.is_empty();
        // Unsent extension drafts are sent first, then saved together with the other unsaved features.
        let (ext_edits, sent_mask) = self.pending_ext_ops();
        ext_mask |= sent_mask;
        let lines = ext_model::save_summary_with(edits.len(), dirty, ext_mask, ext_drafts);
        let text = format!("次をキーボードに保存します。\n{}\n保存すると再起動後も残り、保存後は取り消せません。", lines.iter().map(|l| format!("・{l}")).collect::<Vec<_>>().join("\n"));
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let edits = edits.clone();
            let ext_edits = ext_edits.clone();
            dialog
                .title("キーボードに保存しますか？")
                .description(text.clone())
                .show_cancel(true)
                .ok_text("保存")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Primary)
                .cancel_text("やめる")
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| this.run(Op::Save { edits: edits.clone(), keymap, ext_mask, ext_edits: ext_edits.clone() }, cx));
                    true
                })
        });
    }

    /// Discards changes already applied to the keyboard but not saved (keymap and extension features). Drafts are untouched.
    pub fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keymap = self.snapshot.as_ref().is_some_and(|s| s.dirty);
        let ext_mask = self.ext_unsaved();
        if !keymap && ext_mask == 0 {
            return;
        }
        if let Some(block) = self.write_block() {
            self.notice = Some(block.text().into());
            cx.notify();
            return;
        }
        let lines = ext_model::discard_summary(keymap, ext_mask);
        let text = format!("お試し中の変更を、最後に保存した状態へ戻します。\n{}", lines.iter().map(|l| format!("・{l}")).collect::<Vec<_>>().join("\n"));
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("保存した状態に戻しますか？")
                .description(text.clone())
                .show_cancel(true)
                .ok_text("戻す")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .cancel_text("やめる")
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| this.run(Op::Discard { keymap, ext_mask }, cx));
                    true
                })
        });
    }

    // ------------------------------------------------------------ firmware extension (combos / macros / touchpad)

    /// Sends one extension command. Refused with the specific reason when the keyboard cannot be written right now.
    pub fn ext_run(&mut self, op: ExtOp, cx: &mut Context<Self>) {
        if let Some(block) = self.write_block() {
            self.ext_msg = Some((block.text().into(), true));
            cx.notify();
            return;
        }
        if self.ext.data().is_none() {
            self.ext_msg = Some(("このファームは独自RPCに対応していません".into(), true));
            cx.notify();
            return;
        }
        self.ext_msg = None;
        self.run(Op::Ext(op), cx);
    }

    /// Per-screen save / discard of one feature (the toolbar's 保存 / 破棄 cover everything at once).
    pub fn ext_confirm_feature(&mut self, feature: u32, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = ext_model::feature_names(feature);
        if let Some(block) = self.write_block() {
            self.ext_msg = Some((block.text().into(), true));
            cx.notify();
            return;
        }
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let (title, text, ok) = if save {
                (format!("{name}をキーボードに保存しますか？"), format!("{name}の未保存の変更を保存します。保存すると再起動後も残り、取り消せません。"), "保存")
            } else {
                (format!("{name}を保存した状態に戻しますか？"), format!("{name}を最後に保存した状態へ戻します。"), "戻す")
            };
            dialog
                .title(title)
                .description(text)
                .show_cancel(true)
                .ok_text(ok)
                .ok_variant(if save { gpui_kit::component::button::ButtonVariant::Primary } else { gpui_kit::component::button::ButtonVariant::Danger })
                .cancel_text("やめる")
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| this.ext_run(if save { ExtOp::SaveFeature(feature) } else { ExtOp::DiscardFeature(feature) }, cx));
                    true
                })
        });
    }

    // ---- picker target

    /// Opens the assignment picker for a combo or a macro step, starting from its current binding.
    pub fn open_picker(&mut self, target: PickerTarget, binding: Option<&rpc::pb::Binding>, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_target = target;
        let assignment = binding.zip(self.catalog()).map(|(b, catalog)| decode(catalog, &BehaviorBinding { behavior_id: b.behavior_id as i32, param1: b.param1, param2: b.param2 }));
        self.draft = Some(assignment.as_ref().map(Draft::from_assignment).unwrap_or_else(|| Draft::new(Kind::Key)));
        self.cursor = 0;
        self.cursor_on = false;
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.sync_inputs(window, cx);
        self.scroll_list_to_chosen(cx);
        cx.notify();
    }

    /// The picker's "決定": the chosen assignment goes to the combo / macro step that asked for it.
    pub fn commit_picker(&mut self, cx: &mut Context<Self>) {
        let (Some(draft), Some(catalog)) = (self.draft.as_ref(), self.catalog()) else { return };
        let Some(assignment) = draft.assignment(catalog) else {
            self.ext_msg = Some(("割り当てを最後まで選んでください".into(), true));
            cx.notify();
            return;
        };
        let binding = match assignment.to_binding(catalog) {
            Ok(b) => rpc::pb::Binding { behavior_id: b.behavior_id as u32, param1: b.param1, param2: b.param2 },
            Err(message) => {
                self.ext_msg = Some((message, true));
                cx.notify();
                return;
            }
        };
        match self.picker_target {
            PickerTarget::ComboBinding => self.combo_edit_with(cx, |e| e.binding = Some(binding)),
            PickerTarget::MacroStep(i) => self.undoable(|this| {
                if let Some(step) = this.macro_edit.as_mut().and_then(|m| m.steps.get_mut(i)) {
                    step.binding = Some(binding);
                }
            }),
            PickerTarget::Gesture(slot) => {
                if let Some(position) = self.gesture_position(slot) {
                    self.stage(position, BehaviorBinding { behavior_id: binding.behavior_id as i32, param1: binding.param1, param2: binding.param2 }, cx);
                }
            }
            PickerTarget::Key => {}
        }
        self.picker_target = PickerTarget::Key;
        self.ext_msg = None;
        self.reset_draft();
        cx.notify();
    }

    // ---- combos

    /// Only one unsent combo (and one unsent macro) is held, so opening another must not drop it.
    fn keeps_draft(&mut self, draft: bool, what: &str, cx: &mut Context<Self>) -> bool {
        if draft {
            self.ext_msg = Some((format!("{what}に下書きがあります。先に［キーボードで試す］か［戻す］を使ってください"), true));
            cx.notify();
        }
        draft
    }

    pub fn combo_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keeps_draft(self.combo_draft(), "同時押し", cx) {
            return;
        }
        let Some(data) = self.ext.data() else { return };
        let (Some(info), Some(slot)) = (data.combo_info(), data.free_combo_slot()) else {
            self.ext_msg = Some(("これ以上追加できません。不要な同時押しを削除してください".into(), true));
            cx.notify();
            return;
        };
        let edit = ComboEdit::new(slot, info);
        self.combo_original = None;
        self.combo_edit = Some(edit);
        self.ext_msg = None;
        self.sync_combo_inputs(window, cx);
        cx.notify();
    }

    pub fn combo_open(&mut self, slot: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.combo_edit.as_ref().is_some_and(|e| e.slot == slot) || self.keeps_draft(self.combo_draft(), "同時押し", cx) {
            return;
        }
        let Some(combo) = self.ext.data().and_then(|d| d.combos.iter().find(|c| c.slot == slot)).cloned() else { return };
        if ext_model::has_flag(&combo, rpc::pb::ComboFlag::Protected) {
            self.ext_msg = Some(("この同時押しは Studio ロック解除に使うため、編集できません".into(), true));
            cx.notify();
            return;
        }
        self.combo_edit = Some(ComboEdit::from_combo(&combo));
        self.combo_original = Some(combo);
        self.ext_msg = None;
        self.sync_combo_inputs(window, cx);
        cx.notify();
    }

    pub fn combo_close(&mut self, cx: &mut Context<Self>) {
        self.combo_edit = None;
        self.combo_original = None;
        if self.picker_target == PickerTarget::ComboBinding {
            self.picker_target = PickerTarget::Key;
            self.reset_draft();
        }
        cx.notify();
    }

    fn sync_combo_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.combo_edit.as_ref() else { return };
        let (timeout, idle) = (edit.timeout_ms.to_string(), edit.prior_idle_ms.to_string());
        self.combo_timeout.update(cx, |s, cx| s.set_value(timeout, window, cx));
        self.combo_idle.update(cx, |s, cx| s.set_value(idle, window, cx));
    }

    pub fn combo_toggle_position(&mut self, position: u32, cx: &mut Context<Self>) {
        let max = self.ext.data().and_then(|d| d.combo_info()).map_or(6, |i| i.max_keys);
        self.undoable(|this| {
            if let Some(edit) = this.combo_edit.as_mut() {
                this.ext_msg = edit.toggle_position(position, max).err().map(|m| (m, true));
            }
        });
        cx.notify();
    }

    pub fn combo_edit_with(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ComboEdit)) {
        self.undoable(|this| {
            if let Some(edit) = this.combo_edit.as_mut() {
                change(edit);
            }
        });
        cx.notify();
    }

    pub fn combo_problems(&self) -> Vec<String> {
        match (self.combo_edit.as_ref(), self.ext.data()) {
            (Some(edit), Some(data)) => data.combo_info().map(|info| ext_model::validate_combo(edit, info, &data.combos)).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    // ---- macros

    pub fn macro_open(&mut self, slot: u32, cx: &mut Context<Self>) {
        if self.macro_edit.as_ref().is_some_and(|m| m.slot == slot) || self.keeps_draft(self.macro_draft(), "マクロ", cx) {
            return;
        }
        let Some(data) = self.ext.data() else { return };
        let steps_known = data.macro_steps.get(&slot).cloned();
        let has_steps = data.macros.iter().find(|m| m.slot == slot).is_some_and(|m| m.steps > 0);
        self.picker_target = PickerTarget::Key;
        self.ext_msg = None;
        match steps_known {
            Some(steps) => self.macro_edit = Some(MacroEdit { slot, original: steps.clone(), steps, selected: None, loading: false }),
            None if !has_steps || self.demo => self.macro_edit = Some(MacroEdit { slot, steps: Vec::new(), original: Vec::new(), selected: None, loading: false }),
            None => {
                self.macro_edit = Some(MacroEdit { slot, steps: Vec::new(), original: Vec::new(), selected: None, loading: true });
                self.ext_run(ExtOp::GetMacro(slot), cx);
            }
        }
        cx.notify();
    }

    pub fn macro_close(&mut self, cx: &mut Context<Self>) {
        self.macro_edit = None;
        if matches!(self.picker_target, PickerTarget::MacroStep(_)) {
            self.picker_target = PickerTarget::Key;
            self.reset_draft();
        }
        cx.notify();
    }

    pub fn macro_select(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.macro_edit.as_mut() {
            m.selected = index;
        }
        self.sync_step_inputs(window, cx);
        cx.notify();
    }

    pub fn sync_step_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.macro_edit.as_ref().and_then(|m| m.steps.get(m.selected?)).map(|s| (s.wait_ms.to_string(), s.tap_ms.to_string()));
        let (wait, tap) = values.unwrap_or_default();
        self.step_wait.update(cx, |s, cx| s.set_value(wait, window, cx));
        self.step_tap.update(cx, |s, cx| s.set_value(tap, window, cx));
    }

    pub fn macro_add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.ext.data().and_then(|d| d.macro_info()).cloned() else { return };
        let Some(m) = self.macro_edit.as_mut() else { return };
        if m.steps.len() as u32 >= info.max_steps {
            self.ext_msg = Some((format!("手順は最大 {} 個までです", info.max_steps), true));
            cx.notify();
            return;
        }
        self.push_undo();
        let Some(m) = self.macro_edit.as_mut() else { return };
        let at = ext_model::insert_step(&mut m.steps, m.selected, ext_model::default_step(&info));
        m.selected = Some(at);
        self.sync_step_inputs(window, cx);
        self.open_picker(PickerTarget::MacroStep(at), None, window, cx);
    }

    pub fn macro_edit_step(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut rpc::pb::MacroStep)) {
        self.undoable(|this| {
            if let Some(step) = this.macro_edit.as_mut().and_then(|m| m.steps.get_mut(m.selected?)) {
                change(step);
            }
        });
        cx.notify();
    }

    pub fn macro_move_step(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.undoable(|this| {
            if let Some(m) = this.macro_edit.as_mut()
                && let Some(i) = m.selected
            {
                m.selected = ext_model::move_step(&mut m.steps, i, delta).or(Some(i));
            }
        });
        cx.notify();
    }

    pub fn macro_remove_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.macro_edit.as_ref().is_some_and(|m| m.selected.is_some()) {
            self.push_undo();
        }
        if let Some(m) = self.macro_edit.as_mut()
            && let Some(i) = m.selected.filter(|i| *i < m.steps.len())
        {
            m.steps.remove(i);
            m.selected = (!m.steps.is_empty()).then(|| i.min(m.steps.len() - 1));
        }
        if matches!(self.picker_target, PickerTarget::MacroStep(_)) {
            self.picker_target = PickerTarget::Key;
            self.reset_draft();
        }
        self.sync_step_inputs(window, cx);
        cx.notify();
    }

    pub fn macro_problems(&self) -> Vec<String> {
        match (self.macro_edit.as_ref(), self.ext.data().and_then(|d| d.macro_info())) {
            (Some(m), Some(info)) => ext_model::validate_macro(&m.steps, info),
            _ => Vec::new(),
        }
    }

    // ---- gesture and cursor settings

    /// Creates the sliders when the firmware's ranges change and pushes the edited values into them after a
    /// reload. Called every frame; it does nothing when nothing changed.
    pub fn ensure_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pointer = self.ext.data().and_then(|d| d.pointer_info().cloned().map(|i| (i, d.curve_info().cloned())));
        let gesture = self.ext.data().and_then(|d| d.gesture_info().cloned());
        let wanted = (pointer, gesture);
        if self.controls_for.as_ref() != Some(&wanted) {
            self.controls.clear();
            let mut specs = Vec::new();
            if let Some(info) = &wanted.1 {
                let gspecs = ext_model::gesture_specs(info);
                specs.extend(gspecs.iter().filter_map(|s| Some((Feel::Gesture(s.field), ext_model::gesture_feel(s.field, &gspecs)?))));
            }
            if let Some((info, curve)) = &wanted.0 {
                let pspecs = ext_model::all_specs(info, curve.as_ref());
                for s in &pspecs {
                    specs.push((Feel::Pointer(s.field), ext_model::FeelSpec::new(s.min, s.max, ext_model::pointer_default(s.field), false)));
                }
                for (feel, mul, div) in [(Feel::CursorSpeed, PField::XyMul, PField::XyDiv), (Feel::ScrollSpeed, PField::ScrollMul, PField::ScrollDiv)] {
                    let find = |f: PField| pspecs.iter().find(|s| s.field == f);
                    if let (Some(m), Some(d)) = (find(mul), find(div)) {
                        let ratio = |a: i32, b: i32| (a.max(1) as i64 * 1000 / b.max(1) as i64) as i32;
                        specs.push((feel, ext_model::FeelSpec::new(ratio(m.min, d.max), ratio(m.max, d.min), ext_model::speed_default(mul, div), false)));
                    }
                }
            }
            for (feel, spec) in specs {
                let slider = cx.new(|_| SliderState::new().min(0.0).max(100.0).step(1.0).default_value(spec.standard_pos() as f32));
                cx.subscribe_in(&slider, window, move |this: &mut Editor, _, event: &SliderEvent, window, cx| {
                    let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                    this.set_feel(feel, ext_model::slider_raw(&spec, value.end() as f64), window, cx);
                })
                .detach();
                let input = matches!(feel, Feel::Gesture(_) | Feel::Pointer(_)).then(|| {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    cx.subscribe_in(&input, window, move |this: &mut Editor, input, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change)
                            && input.focus_handle(cx).is_focused(window)
                            && let Ok(v) = input.read(cx).value().trim().parse::<u32>()
                        {
                            this.set_feel(feel, v, window, cx);
                        }
                    })
                    .detach();
                    input
                });
                self.controls.push(Control { feel, spec, slider, input });
            }
            self.controls_for = Some(wanted);
            self.controls_sync = true;
        }
        if self.controls_sync {
            self.controls_sync = false;
            self.sync_controls(None, window, cx);
        }
    }

    /// Writes the edited values into the sliders and inputs. The control being dragged or typed in is left alone.
    fn sync_controls(&mut self, active: Option<Feel>, window: &mut Window, cx: &mut Context<Self>) {
        for c in &self.controls {
            let Some(raw) = self.feel_value(c.feel) else { continue };
            if Some(c.feel) != active {
                let pos = ext_model::slider_pos(&c.spec, raw) as f32;
                c.slider.update(cx, |s, cx| s.set_value(pos, window, cx));
            }
            if let Some(input) = c.input.as_ref().filter(|i| !i.focus_handle(cx).is_focused(window)) {
                input.update(cx, |s, cx| s.set_value(raw.to_string(), window, cx));
            }
        }
    }

    /// The edited value of a feel slider (speed ratios in thousandths).
    pub fn feel_value(&self, feel: Feel) -> Option<u32> {
        match feel {
            Feel::Gesture(f) => self.gesture_edit.as_ref().map(|p| ext_model::gget(p, f)),
            _ => self.pointer_edit.as_ref().map(|p| pointer_feel_value(p, feel)),
        }
    }

    /// The saved value of a feel slider.
    pub fn feel_saved(&self, feel: Feel) -> Option<u32> {
        let data = self.ext.data()?;
        match feel {
            Feel::Gesture(f) => data.gesture.as_ref()?.saved.as_ref().map(|p| ext_model::gget(p, f)),
            _ => data.pointer.as_ref()?.saved.as_ref().map(|p| pointer_feel_value(p, feel)),
        }
    }

    pub fn set_feel(&mut self, feel: Feel, value: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.feel_value(feel) == Some(value) {
            return;
        }
        if self.undo_feel != Some(feel) {
            self.push_undo();
            self.undo_feel = Some(feel);
        }
        match feel {
            Feel::Gesture(f) => {
                if let Some(p) = self.gesture_edit.as_mut() {
                    ext_model::gset(p, f, value);
                }
                self.sync_gesture_draft();
            }
            _ => {
                let pointer = self.controls_for.as_ref().and_then(|c| c.0.clone());
                if let (Some(p), Some((info, curve))) = (self.pointer_edit.as_mut(), pointer) {
                    let specs = ext_model::all_specs(&info, curve.as_ref());
                    let range = |f: PField| specs.iter().find(|s| s.field == f).map_or((1, 1), |s| (s.min, s.max));
                    match feel {
                        Feel::Pointer(f) => {
                            ext_model::pset(p, f, value);
                            ext_model::keep_order(p, f);
                        }
                        Feel::CursorSpeed => (p.xy_mul, p.xy_div) = ext_model::best_ratio(value as f64 / 1000.0, range(PField::XyMul), range(PField::XyDiv)),
                        Feel::ScrollSpeed => (p.scroll_mul, p.scroll_div) = ext_model::best_ratio(value as f64 / 1000.0, range(PField::ScrollMul), range(PField::ScrollDiv)),
                        Feel::Gesture(_) => {}
                    }
                }
                self.sync_pointer_draft();
            }
        }
        self.sync_controls(Some(feel), window, cx);
        cx.notify();
    }

    /// One switch of the gesture screen.
    pub fn edit_gesture(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut rpc::pb::TouchGestureParams)) {
        if self.gesture_edit.is_some() {
            self.push_undo();
        }
        if let Some(p) = self.gesture_edit.as_mut() {
            edit(p);
        }
        self.sync_gesture_draft();
        self.controls_sync = true;
        cx.notify();
    }

    /// One switch of the cursor screen.
    pub fn edit_pointer(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut rpc::pb::PointerParams)) {
        if self.pointer_edit.is_some() {
            self.push_undo();
        }
        if let Some(p) = self.pointer_edit.as_mut() {
            edit(p);
        }
        self.sync_pointer_draft();
        self.controls_sync = true;
        cx.notify();
    }

    pub fn gesture_problems(&self) -> Vec<(ext_model::GField, String)> {
        match (self.gesture_edit.as_ref(), self.ext.data().and_then(|d| d.gesture_info())) {
            (Some(edit), Some(info)) => ext_model::validate_gesture(edit, info),
            _ => Vec::new(),
        }
    }

    pub fn pointer_problems(&self) -> Vec<(PField, String)> {
        match (self.pointer_edit.as_ref(), self.ext.data()) {
            (Some(edit), Some(data)) => data.pointer_info().map(|info| ext_model::validate_pointer(edit, info, data.curve_info())).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// The keymap position of a gesture action slot.
    pub fn gesture_position(&self, slot: u32) -> Option<usize> {
        ext_model::gesture_slot_position(self.ext.data()?.gesture_info()?, slot)
    }

    pub fn custom_info(&self) -> Option<&BehaviorInfo> {
        let id = self.draft.as_ref()?.custom?;
        self.catalog()?.get(id)
    }

    pub fn custom_kinds(&self) -> [ParamKind; 2] {
        match self.custom_info() {
            Some(info) => [param_kind(&info.metadata, 0), param_kind(&info.metadata, 1)],
            None => [ParamKind::Unused, ParamKind::Unused],
        }
    }
}

/// The macOS menu bar: the app menu with 終了 ⌘Q, and 編集 so ⌘X/⌘C/⌘V/⌘A/⌘Z reach the text fields.
fn app_menus() -> Vec<Menu> {
    use gpui_kit::component::input::{Copy, Cut, Paste, SelectAll, Undo};
    vec![
        Menu::new("Toucan Studio").items([MenuItem::os_submenu("サービス", SystemMenuType::Services), MenuItem::separator(), MenuItem::action("Toucan Studio を終了", Quit)]),
        Menu::new("編集").items([
            MenuItem::os_action("取り消す", Undo, OsAction::Undo),
            MenuItem::separator(),
            MenuItem::os_action("カット", Cut, OsAction::Cut),
            MenuItem::os_action("コピー", Copy, OsAction::Copy),
            MenuItem::os_action("ペースト", Paste, OsAction::Paste),
            MenuItem::os_action("すべてを選択", SelectAll, OsAction::SelectAll),
        ]),
    ]
}

fn usage() -> ! {
    eprintln!("Usage: toucan-studio [<device-id>]   (引数なしなら、アプリ内で接続先を選ぶ)\n       toucan-studio --demo   (実機の配置とキーマップ相当のデータで表示。Bluetooth不使用・書き込み無効)\n       toucan-studio --demo-no-ext   (同上。独自RPC非対応ファームの見え方)");
    std::process::exit(2);
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let no_ext = arg == "--demo-no-ext";
    let demo = arg == "--demo" || no_ext;
    if arg.starts_with("--") && !demo {
        usage();
    }
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1320.), px(820.)), cx))),
            window_min_size: Some(size(px(1100.), px(700.))),
            ..gpui_kit::component::TitleBar::window_options()
        };
        let (window_handle, view) = open_window(options, cx, |window, cx| {
            let input = |cx: &mut App, window: &mut Window, placeholder: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let search = input(cx, window, "キーを検索（例: 4、enter、かな、F12）");
            let amount = input(cx, window, "移動量・スクロール量（数値）");
            let args = [input(cx, window, "数値"), input(cx, window, "数値")];
            let palette_search = input(cx, window, "キーを検索（例: 4、enter、かな）");
            let preset_input = input(cx, window, "プリセット名");
            let combo_timeout = input(cx, window, "ms");
            let combo_idle = input(cx, window, "-1 で無効");
            let step_wait = input(cx, window, "ms");
            let step_tap = input(cx, window, "ms");
            let chooser_search = input(cx, window, "動作を探す");
            let editor = cx.new(|cx| {
                cx.observe(&palette_search, |_, _, cx| cx.notify()).detach();
                cx.observe(&chooser_search, |_, _, cx| cx.notify()).detach();
                view::apply_theme(window, cx);
                cx.observe_window_appearance(window, |_, window, cx| view::apply_theme(window, cx)).detach();
                cx.subscribe_in(&search, window, |this: &mut Editor, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.cursor = 0;
                        this.cursor_on = false;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.enter(window, cx),
                    _ => {}
                })
                .detach();
                cx.subscribe_in(&amount, window, |this: &mut Editor, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().trim().parse::<i16>().ok().filter(|v| *v > 0);
                        this.edit_draft(cx, |d| d.amount = value);
                    }
                })
                .detach();
                for (i, input) in args.iter().enumerate() {
                    cx.subscribe_in(input, window, move |this: &mut Editor, input, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            let value = input.read(cx).value().trim().parse::<u32>().ok();
                            this.edit_draft(cx, |d| d.args[i] = value);
                        }
                    })
                    .detach();
                }
                cx.subscribe_in(&combo_timeout, window, |this: &mut Editor, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().trim().parse::<u32>().unwrap_or(0);
                        this.combo_edit_with(cx, |e| e.timeout_ms = value);
                    }
                })
                .detach();
                cx.subscribe_in(&combo_idle, window, |this: &mut Editor, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value();
                        let value = text.trim().parse::<i32>().unwrap_or(-1);
                        this.combo_edit_with(cx, |e| e.prior_idle_ms = value);
                    }
                })
                .detach();
                cx.subscribe_in(&step_wait, window, |this: &mut Editor, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().trim().parse::<u32>().unwrap_or(0);
                        this.macro_edit_step(cx, |s| s.wait_ms = value);
                    }
                })
                .detach();
                cx.subscribe_in(&step_tap, window, |this: &mut Editor, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().trim().parse::<u32>().unwrap_or(0);
                        this.macro_edit_step(cx, |s| s.tap_ms = value);
                    }
                })
                .detach();
                let mut editor = Editor {
                    id: String::new(),
                    device_name: String::new(),
                    choosing: false,
                    devices: devices::DeviceState::Idle,
                    demo,
                    conn: Conn::Loading,
                    busy: None,
                    snapshot: None,
                    nav: Nav::Keys,
                    layer: 0,
                    selected: None,
                    hover: None,
                    hover_shown: None,
                    draft: None,
                    unsaved: HashSet::new(),
                    copied: None,
                    drafts: Drafts::default(),
                    drafts_undo: Vec::new(),
                    auto_key: None,
                    undo_feel: None,
                    swap_from: None,
                    worker: (!demo).then(spawn_worker),
                    notice: None,
                    category: None,
                    cursor: 0,
                    cursor_on: false,
                    search,
                    amount,
                    args,
                    list_scroll: UniformListScrollHandle::new(),
                    palette_search,
                    palette_cat: None,
                    drop_target: None,
                    space: Space::default(),
                    preset_dir: presets::default_dir(),
                    presets: Vec::new(),
                    preset_input,
                    preset_include_drafts: true,
                    preset_rename: None,
                    preset_msg: None,
                    palette_cache: Default::default(),
                    perf: Default::default(),
                    perf_on: std::env::var_os("TOUCAN_PERF").is_some(),
                    board: Rc::new(Cell::new(Bounds::default())),
                    unit: Rc::new(Cell::new(48.0)),
                    focus: cx.focus_handle(),
                    ext: Ext::Unknown,
                    ext_msg: None,
                    picker_target: PickerTarget::Key,
                    combo_edit: None,
                    combo_original: None,
                    combo_timeout,
                    combo_idle,
                    combo_board: Rc::new(Cell::new(Bounds::default())),
                    combo_unit: Rc::new(Cell::new(30.0)),
                    macro_edit: None,
                    step_wait,
                    step_tap,
                    pointer_edit: None,
                    gesture_edit: None,
                    controls: Vec::new(),
                    controls_for: None,
                    controls_sync: false,
                    gesture_item: ext_model::GItem::Tap,
                    gesture_dir: None,
                    chooser: None,
                    chooser_search,
                    last_corner: ext_model::GItem::CornerTap,
                    numbers_open: false,
                    pad_cell: Rc::new(Cell::new(Bounds::default())),
                    changes_open: false,
                    pointer_checks: 0,
                    gesture_draft: ext_model::GestureDraft::default(),
                    pointer_draft: ext_model::PointerDraft::default(),
                };
                if demo {
                    editor.conn = Conn::Ready;
                    let snapshot = demo::snapshot(true);
                    editor.ext = if no_ext {
                        Ext::Unsupported("RPC_NOT_FOUND: このファームにはカスタム RPC がありません".into())
                    } else {
                        Ext::Ready(Box::new(ext_model::demo_ext(&snapshot.catalog)))
                    };
                    editor.reset_ext_edits();
                    editor.snapshot = Some(snapshot);
                    editor.unsaved.insert((0, 35));
                } else if !arg.is_empty() {
                    // An explicit device id behaves as before and is not saved.
                    editor.id = arg.clone();
                    settings::log(&format!("起動: 引数の接続先 {arg}"));
                    editor.run(Op::Read, cx);
                } else {
                    match settings::load(&settings::settings_dir()) {
                        Ok(saved) if saved.device_id.is_some() => {
                            editor.id = saved.device_id.unwrap_or_default();
                            editor.device_name = saved.device_name.unwrap_or_default();
                            settings::log(&format!("起動: 前回の接続先 {} ({})", editor.id, editor.device_name));
                            editor.run(Op::Read, cx);
                        }
                        other => {
                            if let Err(e) = other {
                                settings::log(&format!("設定を読めませんでした: {e}"));
                            }
                            settings::log("起動: 接続先が未設定のため Bluetooth を検索します");
                            editor.choosing = true;
                            editor.scan_devices(cx);
                        }
                    }
                }
                editor
            });
            let weak = editor.downgrade();
            let for_close = weak.clone();
            window.on_window_should_close(cx, move |window, cx| {
                let dirty = has_unsaved(&for_close, cx);
                if dirty {
                    confirm_discard(window, cx, |window, _| window.remove_window());
                }
                !dirty
            });
            editor
        })
        .expect("Failed to open Toucan Studio");
        let editor_for_quit = view.downgrade();
        // Deferred: the action runs while the window is being updated, and the dialog needs to update it too.
        cx.on_action(move |_: &Quit, cx| {
            let editor = editor_for_quit.clone();
            cx.defer(move |cx| request_quit(&window_handle, &editor, cx));
        });
        cx.bind_keys([KeyBinding::new(if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" }, Quit, None)]);
        cx.set_menus(app_menus());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::{Busy, Conn, WriteBlock, write_block};

    #[test]
    fn unsaved_changes_never_block_sending() {
        // The dirty flag is not an input of the gate at all; repeated applies only depend on the connection.
        assert_eq!(write_block(false, &Conn::Ready, None), None);
    }

    #[test]
    fn each_blocking_state_reports_its_own_reason() {
        assert_eq!(write_block(true, &Conn::Ready, None), Some(WriteBlock::Demo));
        assert_eq!(write_block(false, &Conn::Locked, None), Some(WriteBlock::Locked));
        assert_eq!(write_block(false, &Conn::Failed("x".into()), None), Some(WriteBlock::Failed));
        assert_eq!(write_block(false, &Conn::Disconnected("x".into()), None), Some(WriteBlock::NotConnected));
        assert_eq!(write_block(false, &Conn::Ready, Some(Busy::Writing)), Some(WriteBlock::Busy(Busy::Writing)));
    }
}
