//! Binding model: behavior catalog, decoded assignments, captions, and the picker draft.
//! No GPUI and no device I/O here, so everything is unit-testable.

use crate::keys;
use zmk_studio_api::proto::zmk::behaviors::{
    BehaviorBindingParametersSet, GetBehaviorDetailsResponse, behavior_parameter_value_description::ValueType,
};
use zmk_studio_api::proto::zmk::keymap::{BehaviorBinding, Keymap, PhysicalLayout, PhysicalLayouts};
use zmk_studio_api::{
    BacklightCommand, Behavior, BehaviorParam, BehaviorRole, BluetoothCommand, ExternalPowerCommand, HidUsage,
    MouseButton, OutputSelection, UnderglowCommand, decode_pointing_coords, role_from_display_name, typed_params,
};

pub type LayerList = Vec<(u32, String)>;

pub fn layer_name(layers: &[(u32, String)], id: u32) -> String {
    layers
        .iter()
        .find(|(layer_id, _)| *layer_id == id)
        .map(|(_, name)| if name.is_empty() { format!("L{id}") } else { name.clone() })
        .unwrap_or_else(|| format!("L{id}"))
}

// ---------------------------------------------------------------- catalog

#[derive(Clone, Debug)]
pub struct BehaviorInfo {
    pub id: i32,
    pub name: String,
    pub role: Option<BehaviorRole>,
    pub metadata: Vec<BehaviorBindingParametersSet>,
}

/// Every behavior the keyboard reports, fetched once per connection.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub behaviors: Vec<BehaviorInfo>,
    /// Local id of the firmware's `&rtm` (runtime macro) behavior, known once the extension info was read.
    pub rtm: Option<i32>,
    /// Local id of the firmware's `&tgs` (touch gesture on/off) behavior, known once the gesture info was read.
    pub tgs: Option<i32>,
}

impl Catalog {
    pub fn from_details(details: Vec<GetBehaviorDetailsResponse>) -> Self {
        Self {
            behaviors: details
                .into_iter()
                .map(|d| BehaviorInfo {
                    id: d.id as i32,
                    role: role_from_display_name(&d.display_name),
                    name: d.display_name,
                    metadata: d.metadata,
                })
                .collect(),
            rtm: None,
            tgs: None,
        }
    }

    pub fn get(&self, id: i32) -> Option<&BehaviorInfo> {
        self.behaviors.iter().find(|b| b.id == id)
    }

    pub fn by_role(&self, role: BehaviorRole) -> Option<&BehaviorInfo> {
        self.behaviors.iter().find(|b| b.role == Some(role))
    }

    pub fn has(&self, role: BehaviorRole) -> bool {
        self.by_role(role).is_some()
    }

    /// Behaviors that are not one of ZMK's built-in roles (hold-taps, tap-dances, macros…).
    pub fn customs(&self) -> impl Iterator<Item = &BehaviorInfo> {
        self.behaviors.iter().filter(|b| b.role.is_none() && Some(b.id) != self.rtm && Some(b.id) != self.tgs)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Unused,
    Keycode,
    Layer,
    Range { min: i32, max: i32 },
    Choices(Vec<(String, u32)>),
}

/// How the input for parameter `position` (0 or 1) should look, from every parameter set the device published.
pub fn param_kind(metadata: &[BehaviorBindingParametersSet], position: usize) -> ParamKind {
    let values: Vec<_> = metadata
        .iter()
        .flat_map(|set| if position == 0 { &set.param1 } else { &set.param2 })
        .filter_map(|d| d.value_type.as_ref().map(|t| (d.name.clone(), t)))
        .collect();
    if values.iter().any(|(_, t)| matches!(t, ValueType::HidUsage(_))) {
        return ParamKind::Keycode;
    }
    if values.iter().any(|(_, t)| matches!(t, ValueType::LayerId(_))) {
        return ParamKind::Layer;
    }
    let mut choices: Vec<(String, u32)> = Vec::new();
    for (name, t) in &values {
        if let ValueType::Constant(c) = t
            && !choices.iter().any(|(_, v)| v == c)
        {
            choices.push((if name.is_empty() { c.to_string() } else { name.clone() }, *c));
        }
    }
    if let Some((_, ValueType::Range(r))) = values.iter().find(|(_, t)| matches!(t, ValueType::Range(_))) {
        return ParamKind::Range { min: r.min, max: r.max };
    }
    if !choices.is_empty() {
        return ParamKind::Choices(choices);
    }
    ParamKind::Unused
}

// ---------------------------------------------------------------- assignment

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerAction {
    Momentary,
    Toggle,
    To,
    Sticky,
    Tap,
}

impl LayerAction {
    pub const ALL: [LayerAction; 5] =
        [LayerAction::Momentary, LayerAction::Toggle, LayerAction::To, LayerAction::Sticky, LayerAction::Tap];

    pub fn role(self) -> BehaviorRole {
        match self {
            Self::Momentary => BehaviorRole::MomentaryLayer,
            Self::Toggle => BehaviorRole::ToggleLayer,
            Self::To => BehaviorRole::ToLayer,
            Self::Sticky => BehaviorRole::StickyLayer,
            Self::Tap => BehaviorRole::LayerTap,
        }
    }

    /// Short verb shown under the layer name on a keycap.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Momentary => "押す間",
            Self::Toggle => "切替",
            Self::To => "移動",
            Self::Sticky => "1回",
            Self::Tap => "長押し",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Momentary => "押している間だけ（mo）",
            Self::Toggle => "切り替え（tog）",
            Self::To => "そのレイヤーへ移動（to）",
            Self::Sticky => "次の1打だけ（sl）",
            Self::Tap => "長押しでレイヤー・タップでキー（lt）",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Assignment {
    Key(HidUsage),
    KeyToggle(HidUsage),
    StickyKey(HidUsage),
    Layer(LayerAction, u32),
    LayerTap(u32, HidUsage),
    ModTap(HidUsage, HidUsage),
    /// Any built-in role that has no key/layer parameter (Bluetooth, mouse, system…).
    Special(Behavior),
    Transparent,
    NoKey,
    Custom { id: i32, name: String, p1: BehaviorParam, p2: BehaviorParam },
    /// `&rtm <slot>`: runs a macro stored on the keyboard.
    Macro(u32),
    /// `&tgs <mode>`: touch gestures 0 = toggle, 1 = on, 2 = off.
    Gesture(u32),
    Unknown { id: i32, p1: u32, p2: u32 },
}

fn special_from(role: BehaviorRole, p1: u32, p2: u32) -> Option<Behavior> {
    Some(match role {
        BehaviorRole::Bluetooth => Behavior::Bluetooth(BluetoothCommand::from_raw(p1, p2)),
        BehaviorRole::ExternalPower => Behavior::ExternalPower(ExternalPowerCommand::from_raw(p1)),
        BehaviorRole::OutputSelection => Behavior::OutputSelection(OutputSelection::from_raw(p1)),
        BehaviorRole::Backlight => Behavior::Backlight(BacklightCommand::from_raw(p1, p2)),
        BehaviorRole::Underglow => Behavior::Underglow(UnderglowCommand::from_raw(p1, p2)),
        BehaviorRole::MouseKeyPress => Behavior::MouseKeyPress(MouseButton::from_raw(p1)),
        BehaviorRole::MouseMove => {
            let (x, y) = decode_pointing_coords(p1);
            Behavior::MouseMove { x, y }
        }
        BehaviorRole::MouseScroll => {
            let (x, y) = decode_pointing_coords(p1);
            Behavior::MouseScroll { x, y }
        }
        BehaviorRole::CapsWord => Behavior::CapsWord,
        BehaviorRole::KeyRepeat => Behavior::KeyRepeat,
        BehaviorRole::Reset => Behavior::Reset,
        BehaviorRole::Bootloader => Behavior::Bootloader,
        BehaviorRole::SoftOff => Behavior::SoftOff,
        BehaviorRole::StudioUnlock => Behavior::StudioUnlock,
        BehaviorRole::GraveEscape => Behavior::GraveEscape,
        _ => return None,
    })
}

pub fn decode(catalog: &Catalog, binding: &BehaviorBinding) -> Assignment {
    let (p1, p2) = (binding.param1, binding.param2);
    let Some(info) = catalog.get(binding.behavior_id) else {
        return if binding.behavior_id == 0 {
            Assignment::NoKey
        } else {
            Assignment::Unknown { id: binding.behavior_id, p1, p2 }
        };
    };
    let usage = HidUsage::from_encoded;
    match info.role {
        Some(BehaviorRole::KeyPress) => Assignment::Key(usage(p1)),
        Some(BehaviorRole::KeyToggle) => Assignment::KeyToggle(usage(p1)),
        Some(BehaviorRole::StickyKey) => Assignment::StickyKey(usage(p1)),
        Some(BehaviorRole::MomentaryLayer) => Assignment::Layer(LayerAction::Momentary, p1),
        Some(BehaviorRole::ToggleLayer) => Assignment::Layer(LayerAction::Toggle, p1),
        Some(BehaviorRole::ToLayer) => Assignment::Layer(LayerAction::To, p1),
        Some(BehaviorRole::StickyLayer) => Assignment::Layer(LayerAction::Sticky, p1),
        Some(BehaviorRole::LayerTap) => Assignment::LayerTap(p1, usage(p2)),
        Some(BehaviorRole::ModTap) => Assignment::ModTap(usage(p1), usage(p2)),
        Some(BehaviorRole::Transparent) => Assignment::Transparent,
        Some(BehaviorRole::None) => Assignment::NoKey,
        Some(role) => match special_from(role, p1, p2) {
            Some(behavior) => Assignment::Special(behavior),
            None => Assignment::Unknown { id: binding.behavior_id, p1, p2 },
        },
        None if Some(info.id) == catalog.rtm => Assignment::Macro(p1),
        None if Some(info.id) == catalog.tgs => Assignment::Gesture(p1),
        None => {
            let (a, b) = typed_params(&info.metadata, p1, p2);
            Assignment::Custom { id: binding.behavior_id, name: info.name.clone(), p1: a, p2: b }
        }
    }
}

impl Assignment {
    pub fn to_binding(&self, catalog: &Catalog) -> Result<BehaviorBinding, String> {
        let by_role = |role: BehaviorRole| {
            catalog.by_role(role).map(|b| b.id).ok_or_else(|| format!("このキーボードには「{}」の動作がありません", behavior_name(role.label())))
        };
        let make = |id: i32, param1: u32, param2: u32| BehaviorBinding { behavior_id: id, param1, param2 };
        Ok(match self {
            Self::Key(u) => make(by_role(BehaviorRole::KeyPress)?, u.to_hid_usage(), 0),
            Self::KeyToggle(u) => make(by_role(BehaviorRole::KeyToggle)?, u.to_hid_usage(), 0),
            Self::StickyKey(u) => make(by_role(BehaviorRole::StickyKey)?, u.to_hid_usage(), 0),
            Self::Layer(action, layer) => make(by_role(action.role())?, *layer, 0),
            Self::LayerTap(layer, tap) => make(by_role(BehaviorRole::LayerTap)?, *layer, tap.to_hid_usage()),
            Self::ModTap(hold, tap) => make(by_role(BehaviorRole::ModTap)?, hold.to_hid_usage(), tap.to_hid_usage()),
            Self::Special(behavior) => {
                let role = behavior.role().ok_or("この動作は割り当てられません")?;
                let (p1, p2) = behavior.raw_params();
                make(by_role(role)?, p1, p2)
            }
            Self::Transparent => make(by_role(BehaviorRole::Transparent)?, 0, 0),
            Self::NoKey => make(by_role(BehaviorRole::None)?, 0, 0),
            Self::Custom { id, p1, p2, .. } => make(*id, p1.to_raw(), p2.to_raw()),
            Self::Macro(slot) => make(catalog.rtm.ok_or("このキーボードにはマクロの動作（&rtm）がありません")?, *slot, 0),
            Self::Gesture(mode) => make(catalog.tgs.ok_or("このキーボードにはタッチジェスチャーの動作（&tgs）がありません")?, *mode, 0),
            Self::Unknown { id, p1, p2 } => make(*id, *p1, *p2),
        })
    }

    /// Bootloader, reset, soft off and "clear all Bluetooth profiles".
    pub fn is_dangerous(&self) -> bool {
        matches!(
            self,
            Self::Special(Behavior::Bluetooth(BluetoothCommand::ClearAll) | Behavior::Bootloader | Behavior::Reset | Behavior::SoftOff)
        )
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Key(u) if u.modifiers() != 0 && !is_symbol(*u) => Kind::Shortcut,
            Self::Key(_) => Kind::Key,
            Self::Layer(..) | Self::LayerTap(..) => Kind::Layer,
            Self::ModTap(..) => Kind::ModTap,
            Self::KeyToggle(_) | Self::StickyKey(_) | Self::Special(_) => Kind::Special,
            Self::Transparent | Self::NoKey => Kind::Transparency,
            Self::Macro(_) => Kind::Macro,
            Self::Gesture(_) => Kind::Gesture,
            Self::Custom { .. } | Self::Unknown { .. } => Kind::Custom,
        }
    }
}

fn is_symbol(usage: HidUsage) -> bool {
    usage.modifiers() == 0x02 && keys::key_cap(usage).chars().count() == 1 && !keys::key_cap(usage).chars().all(char::is_alphanumeric)
}

// ---------------------------------------------------------------- caption

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CapStyle {
    #[default]
    Normal,
    Layer,
    Muted,
    UserDef,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Cap {
    pub main: String,
    pub sub: Option<String>,
    pub style: CapStyle,
    /// Sub text is a layer name (purple, small).
    pub sub_is_layer: bool,
}

impl Cap {
    fn plain(main: impl Into<String>) -> Self {
        Self { main: main.into(), ..Self::default() }
    }

    fn two(main: impl Into<String>, sub: impl Into<String>) -> Self {
        Self { main: main.into(), sub: Some(sub.into()), ..Self::default() }
    }
}

/// Short keycap text for a user-defined behavior name: the last token (`tap_dance_ctrl` -> `ctrl`) when it
/// fits in 6 characters, else the initials of the first two tokens. The full name stays in the inspector.
pub fn short_user_name(name: &str) -> String {
    if name.chars().count() <= 6 {
        return name.to_string();
    }
    let tokens: Vec<&str> = name.split(['_', '-', ' ']).filter(|t| !t.is_empty()).collect();
    match tokens.as_slice() {
        [.., last] if tokens.len() > 1 && last.chars().count() <= 6 => last.to_string(),
        [a, b, ..] => format!("{}{}", a.chars().next().unwrap(), b.chars().next().unwrap()).to_uppercase(),
        _ => format!("{}…", name.chars().take(5).collect::<String>()),
    }
}

/// Cuts text to `max` characters with a trailing "…".
pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    format!("{}…", text.chars().take(max - 1).collect::<String>())
}

fn pointing_dir(x: i16, y: i16, up_is_negative: bool) -> &'static str {
    if x.abs() >= y.abs() && x != 0 {
        if x > 0 { "→" } else { "←" }
    } else if (y < 0) == up_is_negative {
        "↑"
    } else {
        "↓"
    }
}

/// The display name of a behavior, from the name the keyboard (or the API's role label) sends.
/// Names this app does not know are shown as received.
pub fn behavior_name(name: &str) -> &str {
    match name {
        "Key Press" => "キー入力",
        "Key Toggle" => "キーの押しっぱなし切り替え",
        "Mod-Tap" => "長押し＋タップ",
        "Layer-Tap" => "長押しでレイヤー",
        "Momentary Layer" => "押している間だけレイヤー",
        "Toggle Layer" => "レイヤーの切り替え",
        "To Layer" => "レイヤーへ移動",
        "Sticky Layer" => "次の1キーだけレイヤー",
        "Sticky Key" => "次の1キーだけ修飾",
        "Transparent" => "下のレイヤーと同じ",
        "None" => "なし",
        "Mouse Key" | "Mouse Key Press" => "マウスボタン",
        "Mouse Move" | "mouse_move" => "ポインタ移動",
        "Mouse Scroll" | "mouse_scroll" => "スクロール",
        "Studio Unlock" => "Studio ロック解除",
        "Bluetooth" => "Bluetooth",
        "External Power" => "外部電源",
        "Output Selection" => "出力先",
        "Backlight" => "バックライト",
        "Underglow" => "底面ライト",
        "Caps Word" => "単語だけ大文字",
        "Key Repeat" => "直前のキーを繰り返す",
        "Reset" => "再起動",
        "Bootloader" => "ブートローダー",
        "Soft Off" | "z_so_off" => "電源オフ",
        "Grave Escape" | "Grave/Escape" => "Esc と `",
        other => other,
    }
}

/// (cap text, Japanese list label) for built-in behaviors without a key/layer parameter.
pub fn special_text(behavior: &Behavior) -> (String, String) {
    use Behavior as B;
    let (cap, ja): (String, String) = match behavior {
        B::Bluetooth(cmd) => match cmd {
            BluetoothCommand::Clear => ("BT消去".into(), "現在のプロファイルを消去".into()),
            BluetoothCommand::Next => ("BT▸".into(), "次のプロファイルへ".into()),
            BluetoothCommand::Prev => ("BT◂".into(), "前のプロファイルへ".into()),
            BluetoothCommand::Select(n) => (format!("BT{n}"), format!("プロファイル {n} を選択")),
            BluetoothCommand::ClearAll => ("BT全消".into(), "すべてのプロファイルを消去".into()),
            BluetoothCommand::Disconnect(n) => (format!("BT切{n}"), format!("プロファイル {n} を切断")),
            BluetoothCommand::Other { command, value } => ("BT?".into(), format!("Bluetooth コマンド {command}/{value}")),
        },
        B::OutputSelection(out) => match out {
            OutputSelection::Toggle => ("OUT⇄".into(), "出力先を切り替え（USB / BLE）".into()),
            OutputSelection::Usb => ("USB".into(), "USB に出力".into()),
            OutputSelection::Ble => ("BLE".into(), "Bluetooth に出力".into()),
            OutputSelection::None => ("OUT×".into(), "出力しない".into()),
            OutputSelection::Other(n) => ("OUT?".into(), format!("出力先 {n}")),
        },
        B::ExternalPower(cmd) => match cmd {
            ExternalPowerCommand::Off => ("EP−".into(), "外部電源をオフ".into()),
            ExternalPowerCommand::On => ("EP+".into(), "外部電源をオン".into()),
            ExternalPowerCommand::Toggle => ("EP⇄".into(), "外部電源を切り替え".into()),
            ExternalPowerCommand::Other(n) => ("EP?".into(), format!("外部電源 {n}")),
        },
        B::Backlight(cmd) => match cmd {
            BacklightCommand::On => ("BL on".into(), "バックライト オン".into()),
            BacklightCommand::Off => ("BL off".into(), "バックライト オフ".into()),
            BacklightCommand::Toggle => ("BL⇄".into(), "バックライト 切替".into()),
            BacklightCommand::Inc => ("BL+".into(), "バックライト 明るく".into()),
            BacklightCommand::Dec => ("BL−".into(), "バックライト 暗く".into()),
            BacklightCommand::Cycle => ("BL↻".into(), "バックライト 明るさを巡回".into()),
            BacklightCommand::Set(_) => ("BL=".into(), "バックライト 明るさ指定".into()),
            BacklightCommand::Other { .. } => ("BL?".into(), "バックライト（その他）".into()),
        },
        B::Underglow(cmd) => {
            let (c, j) = match cmd {
                UnderglowCommand::Toggle => ("RGB⇄", "アンダーグロー 切替"),
                UnderglowCommand::On => ("RGB on", "アンダーグロー オン"),
                UnderglowCommand::Off => ("RGB off", "アンダーグロー オフ"),
                UnderglowCommand::HueInc => ("Hue+", "色相 +"),
                UnderglowCommand::HueDec => ("Hue−", "色相 −"),
                UnderglowCommand::SatInc => ("Sat+", "彩度 +"),
                UnderglowCommand::SatDec => ("Sat−", "彩度 −"),
                UnderglowCommand::BrightInc => ("Bri+", "明るさ +"),
                UnderglowCommand::BrightDec => ("Bri−", "明るさ −"),
                UnderglowCommand::SpeedInc => ("Spd+", "速さ +"),
                UnderglowCommand::SpeedDec => ("Spd−", "速さ −"),
                UnderglowCommand::EffectInc => ("Fx+", "効果 次へ"),
                UnderglowCommand::EffectDec => ("Fx−", "効果 前へ"),
                UnderglowCommand::EffectSet => ("Fx", "効果を指定"),
                UnderglowCommand::Color => ("Color", "色を指定"),
                UnderglowCommand::Other { .. } => ("RGB?", "アンダーグロー（その他）"),
            };
            (c.into(), j.into())
        }
        B::MouseKeyPress(btn) => match btn {
            MouseButton::Left => ("LClk".into(), "マウス 左クリック".into()),
            MouseButton::Right => ("RClk".into(), "マウス 右クリック".into()),
            MouseButton::Middle => ("MClk".into(), "マウス 中クリック".into()),
            MouseButton::Button4 => ("Btn4".into(), "マウス ボタン4".into()),
            MouseButton::Button5 => ("Btn5".into(), "マウス ボタン5".into()),
            MouseButton::Other(n) => ("Btn?".into(), format!("マウス ボタン {n}")),
        },
        B::MouseMove { x, y } => {
            let d = pointing_dir(*x, *y, true);
            (format!("Mv{d}"), format!("ポインタ移動 {}", direction_ja(d)))
        }
        B::MouseScroll { x, y } => {
            let d = pointing_dir(*x, *y, false);
            (format!("Sc{d}"), format!("スクロール {}", direction_ja(d)))
        }
        B::CapsWord => ("CapsW".into(), "Caps Word".into()),
        B::KeyRepeat => ("Rep".into(), "キーリピート".into()),
        B::GraveEscape => ("`esc".into(), "Grave Escape".into()),
        B::Reset => ("RESET".into(), "リセット".into()),
        B::Bootloader => ("BOOT".into(), "ブートローダー".into()),
        B::SoftOff => ("OFF".into(), "ソフトオフ（電源オフ）".into()),
        B::StudioUnlock => ("解除".into(), "Studio ロック解除".into()),
        other => ("?".into(), format!("{other:?}")),
    };
    (cap, ja)
}

fn direction_ja(d: &str) -> &'static str {
    match d {
        "↑" => "上",
        "↓" => "下",
        "←" => "左",
        _ => "右",
    }
}

impl Assignment {
    pub fn cap(&self, layers: &[(u32, String)]) -> Cap {
        let key = |u: HidUsage| keys::key_cap(u);
        match self {
            Self::Key(u) => Cap::plain(key(*u)),
            Self::KeyToggle(u) => Cap::two(key(*u), "切替"),
            Self::StickyKey(u) => Cap::two(key(*u), "1回"),
            Self::Layer(action, id) => Cap { main: layer_name(layers, *id), sub: Some(action.verb().into()), style: CapStyle::Layer, sub_is_layer: false },
            Self::LayerTap(id, tap) => Cap { main: key(*tap), sub: Some(layer_name(layers, *id)), sub_is_layer: true, ..Cap::default() },
            Self::ModTap(hold, tap) => Cap::two(key(*tap), key(*hold)),
            Self::Special(behavior) => Cap::plain(special_text(behavior).0),
            Self::Transparent => Cap { main: "▽".into(), style: CapStyle::Muted, ..Cap::default() },
            Self::NoKey => Cap { main: "—".into(), style: CapStyle::Muted, ..Cap::default() },
            Self::Unknown { .. } => Cap { main: "?".into(), style: CapStyle::Muted, ..Cap::default() },
            Self::Macro(slot) => Cap { main: format!("M{}", slot + 1), sub: Some("マクロ".into()), ..Cap::default() },
            Self::Gesture(mode) => Cap { main: format!("TG{}", gesture_mode_short(*mode)), sub: Some("タッチ".into()), ..Cap::default() },
            Self::Custom { name, p1, p2, .. } => match (p1, p2) {
                (BehaviorParam::Keycode(hold), BehaviorParam::Keycode(tap)) => Cap::two(key(*tap), key(*hold)),
                (BehaviorParam::LayerId(id), BehaviorParam::Keycode(tap)) => {
                    Cap { main: key(*tap), sub: Some(layer_name(layers, *id)), sub_is_layer: true, ..Cap::default() }
                }
                (BehaviorParam::Keycode(k), BehaviorParam::Unused) | (BehaviorParam::Unused, BehaviorParam::Keycode(k)) => Cap::plain(key(*k)),
                (BehaviorParam::LayerId(id), _) | (_, BehaviorParam::LayerId(id)) => {
                    Cap { main: layer_name(layers, *id), style: CapStyle::Layer, ..Cap::default() }
                }
                _ => {
                    Cap { main: short_user_name(name), sub: None, style: CapStyle::UserDef, sub_is_layer: false }
                }
            },
        }
    }
}

// ---------------------------------------------------------------- staged edits (local drafts)

/// One staged edit: a binding to write to a key, not yet sent to the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DraftEdit {
    pub layer_id: u32,
    pub position: usize,
    pub binding: BehaviorBinding,
}

/// Local edits waiting to be applied. Any number can be staged; editing a key again overwrites its entry.
/// Staging never touches the keyboard, so it works in any connection state.
#[derive(Clone, Debug, Default)]
pub struct Drafts {
    pub items: Vec<DraftEdit>,
}

impl Drafts {
    pub fn get(&self, layer_id: u32, position: usize) -> Option<BehaviorBinding> {
        self.items.iter().find(|d| d.layer_id == layer_id && d.position == position).map(|d| d.binding)
    }

    /// Stages `binding` for the key. When it equals what the keyboard already has, the key has nothing to apply,
    /// so any earlier draft for it is dropped instead.
    pub fn stage(&mut self, layer_id: u32, position: usize, binding: BehaviorBinding, on_device: Option<BehaviorBinding>) {
        self.items.retain(|d| !(d.layer_id == layer_id && d.position == position));
        if on_device != Some(binding) {
            self.items.push(DraftEdit { layer_id, position, binding });
        }
    }

    /// Swaps the assignments of two keys on one layer (a staged draft counts, else the keyboard's value) and stages both.
    /// A key that ends up equal to the keyboard's value drops out of the drafts. Returns false when nothing changed
    /// (same key, or both keys already hold the same assignment).
    pub fn swap(&mut self, layer_id: u32, a: (usize, BehaviorBinding), b: (usize, BehaviorBinding)) -> bool {
        let ((pos_a, device_a), (pos_b, device_b)) = (a, b);
        if pos_a == pos_b {
            return false;
        }
        let now_a = self.get(layer_id, pos_a).unwrap_or(device_a);
        let now_b = self.get(layer_id, pos_b).unwrap_or(device_b);
        if now_a == now_b {
            return false;
        }
        self.stage(layer_id, pos_a, now_b, Some(device_a));
        self.stage(layer_id, pos_b, now_a, Some(device_b));
        true
    }

    pub fn remove(&mut self, layer_id: u32, position: usize) -> bool {
        let before = self.items.len();
        self.items.retain(|d| !(d.layer_id == layer_id && d.position == position));
        before != self.items.len()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Forgets drafts that were sent. A key edited again while the send was in flight keeps its newer draft.
    pub fn retire(&mut self, sent: &[DraftEdit]) {
        self.items.retain(|d| !sent.contains(d));
    }
}

/// Sends edits in order and stops at the first failure. Returns what was sent and the failure, if any.
/// The edits that were not sent are exactly `edits[sent.len()..]`.
pub fn send_all<E>(edits: &[DraftEdit], mut send: impl FnMut(&DraftEdit) -> Result<(), E>) -> (Vec<DraftEdit>, Option<E>) {
    let mut sent = Vec::new();
    for edit in edits {
        match send(edit) {
            Ok(()) => sent.push(*edit),
            Err(error) => return (sent, Some(error)),
        }
    }
    (sent, None)
}

// ---------------------------------------------------------------- drag and drop, Space

/// A key tile dragged from the palette.
#[derive(Clone, Debug)]
pub struct DragKey {
    pub usage: HidUsage,
    pub cap: Cap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragSource {
    Board(usize),
    Slot(usize),
}

/// A whole binding dragged from a board key or a Space slot. `binding` is `None` when the drag
/// started on empty board area (nothing to carry).
#[derive(Clone, Debug)]
pub struct DragBinding {
    pub binding: Option<BehaviorBinding>,
    pub cap: Cap,
    pub source: DragSource,
}

/// The key a drop lands on, if any.
pub fn plan_board_drop(target: Option<usize>, key_count: usize) -> Result<usize, String> {
    match target {
        Some(position) if position < key_count => Ok(position),
        _ => Err("キーボード図のキーの上にドロップしてください".to_string()),
    }
}

/// `&kp <key>` for a palette tile dropped on a key.
pub fn key_binding(catalog: &Catalog, usage: HidUsage) -> Result<BehaviorBinding, String> {
    Assignment::Key(usage).to_binding(catalog)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceAdd {
    Added,
    Duplicate,
    Full,
}

/// Scratch slots for bindings, kept in memory only. Bindings are stored raw (behavior id + params),
/// so user-defined, mod-tap and layer bindings are carried unchanged.
#[derive(Clone, Debug, Default)]
pub struct Space {
    pub slots: Vec<BehaviorBinding>,
}

impl Space {
    pub const MAX: usize = 30;

    pub fn add(&mut self, binding: BehaviorBinding) -> SpaceAdd {
        if self.slots.contains(&binding) {
            return SpaceAdd::Duplicate;
        }
        if self.slots.len() >= Self::MAX {
            return SpaceAdd::Full;
        }
        self.slots.push(binding);
        SpaceAdd::Added
    }

    pub fn remove(&mut self, index: usize) -> Option<BehaviorBinding> {
        (index < self.slots.len()).then(|| self.slots.remove(index))
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

// ---------------------------------------------------------------- palette tiles

/// Tile widths in px for 1u / 1.5u / 2u (gap 6px between tiles). Height is always 44px (room for two lines).
pub const TILE_WIDTHS: [f32; 3] = [44.0, 66.0, 94.0];

#[derive(Clone, Debug, PartialEq)]
pub struct TileLayout {
    pub width: f32,
    pub size: f32,
    pub lines: Vec<String>,
}

pub fn tile_text_width_pub(text: &str, size: f32) -> f32 {
    tile_text_width(text, size)
}

/// Conservative width of semibold tile text (capitals are wider than the 0.6em used elsewhere).
fn tile_text_width(text: &str, size: f32) -> f32 {
    text.chars().map(|c| if c.is_ascii() { size * 0.72 } else { size }).sum()
}

/// Greedy wrap at `_` and spaces into at most `max_lines` lines of `avail` px; `None` when it cannot fit.
fn wrap_label(label: &str, avail: f32, size: f32, max_lines: usize) -> Option<Vec<String>> {
    let mut tokens: Vec<String> = Vec::new();
    let mut token = String::new();
    for c in label.chars() {
        token.push(c);
        if c == '_' || c == ' ' {
            tokens.push(std::mem::take(&mut token));
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    let (mut lines, mut line) = (Vec::new(), String::new());
    for t in tokens {
        if tile_text_width(t.trim_end(), size) > avail {
            return None;
        }
        if tile_text_width(format!("{line}{t}").trim_end(), size) <= avail {
            line.push_str(&t);
        } else {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
            line = t;
        }
    }
    lines.push(line.trim_end().to_string());
    (lines.len() <= max_lines).then_some(lines)
}

/// Keeps the tile at 1u and wraps the label over up to two lines (dropping the font one step if needed);
/// only labels that still do not fit widen to 1.5u, then 2u; what is left over is cut with "…".
pub fn layout_tile(label: &str) -> TileLayout {
    for &width in &TILE_WIDTHS {
        for size in [13.0, 11.0] {
            if let Some(lines) = wrap_label(label, width - 10.0, size, 2) {
                return TileLayout { width, size, lines };
            }
        }
    }
    let (width, size) = (TILE_WIDTHS[2], 11.0);
    let mut lines = vec![String::new(), String::new()];
    let mut chars = label.chars().peekable();
    for (n, line) in lines.iter_mut().enumerate() {
        while let Some(&c) = chars.peek() {
            let reserve = if n == 1 { "…" } else { "" };
            if tile_text_width(&format!("{line}{c}{reserve}"), size) > width - 10.0 {
                break;
            }
            line.push(c);
            chars.next();
        }
    }
    if chars.peek().is_some() {
        lines[1].push('…');
    }
    TileLayout { width, size, lines }
}

/// Splits tiles into rows that fit `avail` px (greedy). Every row holds at least one tile.
pub fn pack_rows(widths: &[f32], avail: f32, gap: f32) -> Vec<std::ops::Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut used) = (0, 0.0_f32);
    for (i, w) in widths.iter().enumerate() {
        let w = w.min(avail);
        let needed = if i == start { w } else { used + gap + w };
        if i > start && needed > avail {
            rows.push(start..i);
            start = i;
            used = w;
        } else {
            used = needed;
        }
    }
    if start < widths.len() {
        rows.push(start..widths.len());
    }
    rows
}

// ---------------------------------------------------------------- caption fitting

fn glyph_width(c: char, size: f32) -> f32 {
    match c {
        c if c.is_ascii() => size * 0.6,
        '\u{2190}'..='\u{23FF}' => size * 0.75,
        _ => size,
    }
}

pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().map(|c| glyph_width(c, size)).sum()
}

/// Fits keycap text into `width`: normal size, else one step smaller, else cut with "…" (design §3.3).
pub fn fit_caption(text: &str, width: f32, size: f32, smaller: f32) -> (String, f32) {
    if text_width(text, size) <= width {
        return (text.to_string(), size);
    }
    if text_width(text, smaller) <= width {
        return (text.to_string(), smaller);
    }
    let mut out = String::new();
    for c in text.chars() {
        if text_width(&format!("{out}{c}…"), smaller) > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    (out, smaller)
}

// ---------------------------------------------------------------- description

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    pub kind: String,
    pub behavior: String,
    pub params: Vec<(String, String)>,
}

fn param_text(param: &BehaviorParam, layers: &[(u32, String)]) -> Option<String> {
    match param {
        BehaviorParam::Unused => None,
        BehaviorParam::Keycode(u) => Some(keys::key_name(*u)),
        BehaviorParam::LayerId(id) => Some(layer_name(layers, *id)),
        BehaviorParam::Number(n) => Some(n.to_string()),
    }
}

impl Assignment {
    pub fn describe(&self, layers: &[(u32, String)]) -> Description {
        let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
        let (kind, behavior, params): (&str, String, Vec<(String, String)>) = match self {
            Self::Key(u) => (
                if self.kind() == Kind::Shortcut { "ショートカット" } else { "キー" },
                behavior_name("Key Press").into(),
                pair("キー", &keys::key_name(*u)),
            ),
            Self::KeyToggle(u) => ("マウス・接続", behavior_name("Key Toggle").into(), pair("キー", &keys::key_name(*u))),
            Self::StickyKey(u) => ("マウス・接続", behavior_name("Sticky Key").into(), pair("キー", &keys::key_name(*u))),
            Self::Layer(action, id) => ("レイヤー", behavior_name(action.role().label()).into(), pair("レイヤー", &layer_name(layers, *id))),
            Self::LayerTap(id, tap) => (
                "レイヤー",
                behavior_name("Layer-Tap").into(),
                vec![("長押し".into(), layer_name(layers, *id)), ("タップ".into(), keys::key_name(*tap))],
            ),
            Self::ModTap(hold, tap) => (
                "長押し＋タップ",
                behavior_name("Mod-Tap").into(),
                vec![("長押し".into(), keys::key_name(*hold)), ("タップ".into(), keys::key_name(*tap))],
            ),
            Self::Special(b) => {
                let name = b.role().map(|r| behavior_name(r.label()).to_string()).unwrap_or_default();
                let text = special_text(b).1;
                // "Studio ロック解除" says it all: no second line with the same words.
                let params = if text == name { Vec::new() } else { pair("内容", &text) };
                ("マウス・接続", name, params)
            }
            Self::Transparent => (behavior_name("Transparent"), behavior_name("Transparent").into(), pair("説明", "下のレイヤーの割り当てを使う")),
            Self::NoKey => ("なし", "なし".into(), pair("説明", "何もしない")),
            Self::Macro(slot) => ("マクロ", "マクロ（&rtm）".into(), pair("番号", &(slot + 1).to_string())),
            Self::Gesture(mode) => ("タッチジェスチャー", "タッチジェスチャーのオン・オフ（&tgs）".into(), pair("動作", gesture_mode_name(*mode))),
            Self::Custom { name, p1, p2, .. } => {
                let both_keys = matches!((p1, p2), (BehaviorParam::Keycode(_), BehaviorParam::Keycode(_)));
                let labels = if both_keys { ["長押し", "タップ"] } else { ["引数1", "引数2"] };
                let params = [p1, p2]
                    .iter()
                    .zip(labels)
                    .filter_map(|(p, label)| param_text(p, layers).map(|t| (label.to_string(), t)))
                    .collect();
                ("キーボード独自", behavior_name(name).to_string(), params)
            }
            Self::Unknown { id, p1, p2 } => (
                "不明",
                format!("behavior {id}"),
                vec![("param1".into(), format!("0x{p1:08X}")), ("param2".into(), format!("0x{p2:08X}"))],
            ),
        };
        Description { kind: kind.into(), behavior, params }
    }

    /// One-line full name for tooltips and the status bar.
    pub fn summary(&self, layers: &[(u32, String)]) -> String {
        let d = self.describe(layers);
        match self {
            Self::Key(u) => keys::key_name(*u),
            Self::Transparent => behavior_name("Transparent").into(),
            Self::NoKey => "なし（何もしない）".into(),
            Self::Layer(action, id) => {
                let layer = layer_name(layers, *id);
                match action {
                    LayerAction::Momentary => format!("押している間だけ {layer}"),
                    LayerAction::Toggle => format!("{layer} の切り替え"),
                    LayerAction::To => format!("{layer} へ移動"),
                    LayerAction::Sticky => format!("次の1キーだけ {layer}"),
                    LayerAction::Tap => format!("長押しで {layer}"),
                }
            }
            Self::Special(b) => special_text(b).1,
            Self::Macro(slot) => format!("マクロ {}", slot + 1),
            _ if d.params.is_empty() => d.behavior,
            _ => format!("{} — {}", d.behavior, d.params.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(" / ")),
        }
    }
}

// ---------------------------------------------------------------- snapshot

/// Everything read from the keyboard in one connection.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub keymap: Keymap,
    pub layouts: PhysicalLayouts,
    pub dirty: bool,
    pub catalog: Catalog,
    pub loaded_at: String,
}

/// Checks the keymap layers against the physical layout and returns how many bindings each layer has.
/// Protocol 5 layers carry extra bindings after the physical keys (the gesture action slots), so a layer
/// is valid when it has at least `physical_keys` bindings and every layer has the same count.
pub fn validate_keymap(keymap: &Keymap, physical_keys: usize) -> Result<usize, String> {
    let Some(first) = keymap.layers.first() else {
        return Err("レイヤーがありません".to_string());
    };
    let count = first.bindings.len();
    if count < physical_keys {
        return Err(format!("レイヤーの割り当て数（{count}）が物理キー数（{physical_keys}）より少ないです"));
    }
    if let Some(layer) = keymap.layers.iter().find(|l| l.bindings.len() != count) {
        return Err(format!("レイヤー「{}」の割り当て数（{}）が他のレイヤー（{count}）と一致しません", layer.name, layer.bindings.len()));
    }
    Ok(count)
}

impl Snapshot {
    pub fn layout(&self) -> &PhysicalLayout {
        &self.layouts.layouts[self.layouts.active_layout_index as usize]
    }

    /// Number of physical keys drawn on the board (42 on the Toucan).
    pub fn physical_key_count(&self) -> usize {
        self.layout().keys.len()
    }

    /// How many bindings each layer carries: the physical keys plus, on protocol 5 firmware, the
    /// gesture action slots after them.
    pub fn binding_count(&self) -> usize {
        self.keymap.layers.first().map_or(0, |l| l.bindings.len())
    }

    pub fn layer_list(&self) -> LayerList {
        self.keymap.layers.iter().map(|l| (l.id, l.name.clone())).collect()
    }

    /// Bindings of every layer in layer order, optionally with the staged drafts laid over the keyboard's values.
    pub fn effective_keymap(&self, drafts: &Drafts, include_drafts: bool) -> Vec<Vec<BehaviorBinding>> {
        self.keymap
            .layers
            .iter()
            .map(|layer| {
                layer
                    .bindings
                    .iter()
                    .enumerate()
                    .map(|(position, b)| if include_drafts { drafts.get(layer.id, position).unwrap_or(*b) } else { *b })
                    .collect()
            })
            .collect()
    }

    /// Applies a successful write locally (no re-read). Returns false when the layer or position is unknown.
    pub fn set_binding(&mut self, layer_id: u32, position: usize, binding: BehaviorBinding) -> bool {
        match self.keymap.layers.iter_mut().find(|l| l.id == layer_id).and_then(|l| l.bindings.get_mut(position)) {
            Some(slot) => {
                *slot = binding;
                true
            }
            None => false,
        }
    }

    pub fn binding(&self, layer: usize, position: usize) -> Option<BehaviorBinding> {
        self.keymap.layers.get(layer)?.bindings.get(position).copied()
    }

    pub fn assignment(&self, layer: usize, position: usize) -> Option<Assignment> {
        self.binding(layer, position).map(|b| decode(&self.catalog, &b))
    }
}

/// Full-text lines for the hover tooltip on a board key: header, the full name, and for a staged draft
/// "下書き: new ← 現在: old". A plain key also lists its ZMK name.
pub fn key_tooltip(position: usize, key_count: usize, layer: &str, device: &Assignment, staged: Option<&Assignment>, layers: &[(u32, String)]) -> Vec<String> {
    let mut header = format!("キー {}", position + 1);
    if let Some(place) = position_description(position, key_count) {
        header.push_str(&format!(" · {place}"));
    }
    header.push_str(&format!(" · {layer}"));
    let mut lines = vec![header];
    match staged {
        Some(new) => {
            lines.push(format!("下書き: {} ← 現在: {}", new.summary(layers), device.summary(layers)));
            if let Assignment::Key(u) = new {
                lines.push(keys::entry(*u).zmk);
            }
        }
        None => {
            lines.push(device.summary(layers));
            if let Assignment::Key(u) = device {
                lines.push(keys::entry(*u).zmk);
            }
        }
    }
    lines
}

// ---------------------------------------------------------------- positions

/// "左手・上段・外側" style description. Only the 42-key Toucan layout has names; others get none.
pub fn position_description(index: usize, key_count: usize) -> Option<String> {
    if key_count != 42 || index >= 42 {
        return None;
    }
    if index >= 36 {
        return Some(["左親指・外", "左親指・中", "左親指・内", "右親指・内", "右親指・中", "右親指・外"][index - 36].into());
    }
    let (row, col) = (index / 12, index % 12);
    let (side, n) = if col < 6 { ("左手", col) } else { ("右手", 11 - col) };
    let column = match n {
        0 => "外側".to_string(),
        5 => "内側".to_string(),
        n => format!("{}列目", n + 1),
    };
    Some(format!("{side}・{}・{column}", ["上段", "中段", "下段"][row]))
}

// ---------------------------------------------------------------- draft

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Key,
    Shortcut,
    Layer,
    ModTap,
    Special,
    Transparency,
    Macro,
    Gesture,
    Custom,
}

/// "切" / "入" / "" for the `&tgs` parameter.
pub fn gesture_mode_short(mode: u32) -> &'static str {
    match mode {
        1 => "入",
        2 => "切",
        _ => "",
    }
}

pub fn gesture_mode_name(mode: u32) -> &'static str {
    match mode {
        1 => "オンにする",
        2 => "オフにする",
        _ => "オン・オフを切り替える",
    }
}

impl Kind {
    pub const ALL: [(Kind, &'static str); 9] = [
        (Kind::Key, "キー"),
        (Kind::Shortcut, "ショートカット"),
        (Kind::Layer, "レイヤー"),
        (Kind::ModTap, "長押し＋タップ"),
        (Kind::Special, "マウス・接続"),
        (Kind::Transparency, "なし・下と同じ"),
        (Kind::Macro, "マクロ"),
        (Kind::Gesture, "タッチ"),
        (Kind::Custom, "キーボード独自"),
    ];

    pub fn available(self, catalog: &Catalog) -> bool {
        match self {
            Self::Key | Self::Shortcut => catalog.has(BehaviorRole::KeyPress),
            Self::Layer => LayerAction::ALL.iter().any(|a| catalog.has(a.role())),
            Self::ModTap => catalog.has(BehaviorRole::ModTap),
            Self::Special => !special_items(catalog).is_empty(),
            Self::Transparency => catalog.has(BehaviorRole::Transparent) || catalog.has(BehaviorRole::None),
            Self::Macro => catalog.rtm.is_some(),
            Self::Gesture => catalog.tgs.is_some(),
            Self::Custom => catalog.customs().next().is_some(),
        }
    }
}

/// Which input of the draft the key list currently fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Main,
    Arg1,
    Arg2,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Special {
    Fixed(Behavior),
    StickyKey,
    KeyToggle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpecialItem {
    pub group: &'static str,
    pub label: String,
    pub cap: String,
    pub special: Special,
    pub danger: bool,
}

/// Special behaviors this keyboard supports, grouped as the design lists them.
pub fn special_items(catalog: &Catalog) -> Vec<SpecialItem> {
    const GROUPS: [(&str, &[BehaviorRole]); 6] = [
        ("Bluetooth", &[BehaviorRole::Bluetooth]),
        ("出力先", &[BehaviorRole::OutputSelection]),
        ("マウス", &[BehaviorRole::MouseKeyPress, BehaviorRole::MouseMove, BehaviorRole::MouseScroll]),
        ("入力補助", &[BehaviorRole::CapsWord, BehaviorRole::KeyRepeat, BehaviorRole::GraveEscape, BehaviorRole::StickyKey, BehaviorRole::KeyToggle]),
        ("システム", &[BehaviorRole::Bootloader, BehaviorRole::Reset, BehaviorRole::SoftOff, BehaviorRole::StudioUnlock]),
        ("電源・照明", &[BehaviorRole::ExternalPower, BehaviorRole::Backlight, BehaviorRole::Underglow]),
    ];
    let mut items = Vec::new();
    for (group, roles) in GROUPS {
        for &role in roles {
            let Some(info) = catalog.by_role(role) else { continue };
            match role {
                BehaviorRole::StickyKey | BehaviorRole::KeyToggle => items.push(SpecialItem {
                    group,
                    label: if role == BehaviorRole::StickyKey { "次の1キーだけ修飾（次の1打まで押したままにする）".into() } else { "押しっぱなし切り替え（押すたびに押す／離す）".into() },
                    cap: "キー".into(),
                    special: if role == BehaviorRole::StickyKey { Special::StickyKey } else { Special::KeyToggle },
                    danger: false,
                }),
                _ => {
                    for behavior in role.standard_candidates() {
                        let movement = matches!(role, BehaviorRole::MouseMove | BehaviorRole::MouseScroll);
                        if !movement && !behavior.matches_metadata(&info.metadata) {
                            continue;
                        }
                        // Backlight::Set takes a value the picker does not offer.
                        if matches!(behavior, Behavior::Backlight(BacklightCommand::Set(_))) {
                            continue;
                        }
                        let danger = matches!(
                            behavior,
                            Behavior::Bluetooth(BluetoothCommand::ClearAll) | Behavior::Bootloader | Behavior::Reset | Behavior::SoftOff
                        );
                        let (cap, label) = special_text(&behavior);
                        items.push(SpecialItem { group, label, cap, special: Special::Fixed(behavior), danger });
                    }
                }
            }
        }
    }
    items
}

/// Default pointer step when the user has not typed an amount.
pub const DEFAULT_MOVE_AMOUNT: i16 = 600;
pub const DEFAULT_SCROLL_AMOUNT: i16 = 20;

fn scaled(behavior: &Behavior, amount: i16) -> Behavior {
    match behavior {
        Behavior::MouseMove { x, y } => Behavior::MouseMove { x: x.signum() * amount, y: y.signum() * amount },
        Behavior::MouseScroll { x, y } => Behavior::MouseScroll { x: x.signum() * amount, y: y.signum() * amount },
        other => other.clone(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub kind: Kind,
    pub slot: Slot,
    /// Key for Key/Shortcut/Sticky/Toggle (base usage; Key kind may carry Shift for symbols like `$`).
    pub key: Option<HidUsage>,
    /// Left-hand modifier bits (⌃ 0x01, ⇧ 0x02, ⌥ 0x04, ⌘ 0x08) for Shortcut, or the single hold modifier for Mod-Tap.
    pub mods: u8,
    pub right: bool,
    pub layer_action: LayerAction,
    pub layer: Option<u32>,
    /// Tap key for Layer-Tap and Mod-Tap.
    pub tap: Option<HidUsage>,
    pub special: Option<Special>,
    pub amount: Option<i16>,
    pub transparent: bool,
    pub custom: Option<i32>,
    pub args: [Option<u32>; 2],
    /// Macro slot for `&rtm`.
    pub macro_slot: Option<u32>,
    /// `&tgs` mode: 0 toggle, 1 on, 2 off.
    pub gesture_mode: Option<u32>,
}

impl Draft {
    /// Shows another tab with whatever the draft already holds for it. Never a change of the key by itself.
    pub fn switch_kind(&mut self, kind: Kind, custom_default: Option<i32>) {
        // Shortcut with no modifiers yet would collapse back to Key; keep one so the tab stays selected.
        if kind == Kind::Shortcut && self.mods == 0 {
            self.mods = 0x08;
        }
        self.kind = kind;
        self.slot = Slot::Main;
        if kind == Kind::Custom && self.custom.is_none() {
            self.custom = custom_default;
        }
    }

    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            slot: Slot::Main,
            key: None,
            mods: 0,
            right: false,
            layer_action: LayerAction::Momentary,
            layer: None,
            tap: None,
            special: None,
            amount: None,
            transparent: true,
            custom: None,
            args: [None; 2],
            macro_slot: None,
            gesture_mode: None,
        }
    }

    /// Starts a draft from what the key currently does, so the picker opens on its kind.
    pub fn from_assignment(assignment: &Assignment) -> Self {
        let mut draft = Self::new(assignment.kind());
        match assignment {
            Assignment::Key(u) => {
                if draft.kind == Kind::Shortcut {
                    let mods = u.modifiers();
                    draft.right = mods & 0xF0 != 0 && mods & 0x0F == 0;
                    draft.mods = if draft.right { mods >> 4 } else { mods & 0x0F };
                    draft.key = Some(u.base());
                } else {
                    draft.key = Some(*u);
                }
            }
            Assignment::KeyToggle(u) => {
                draft.key = Some(*u);
                draft.special = Some(Special::KeyToggle);
            }
            Assignment::StickyKey(u) => {
                draft.key = Some(*u);
                draft.special = Some(Special::StickyKey);
            }
            Assignment::Layer(action, id) => {
                draft.layer_action = *action;
                draft.layer = Some(*id);
            }
            Assignment::LayerTap(id, tap) => {
                draft.layer_action = LayerAction::Tap;
                draft.layer = Some(*id);
                draft.tap = Some(*tap);
            }
            Assignment::ModTap(hold, tap) => {
                let mask = hold.modifier_mask();
                draft.right = mask & 0xF0 != 0;
                draft.mods = if draft.right { mask >> 4 } else { mask & 0x0F };
                draft.tap = Some(*tap);
            }
            Assignment::Special(b) => draft.special = Some(Special::Fixed(b.clone())),
            Assignment::Transparent => draft.transparent = true,
            Assignment::NoKey => draft.transparent = false,
            Assignment::Custom { id, p1, p2, .. } => {
                draft.custom = Some(*id);
                draft.args = [Some(p1.to_raw()), Some(p2.to_raw())];
            }
            Assignment::Macro(slot) => draft.macro_slot = Some(*slot),
            Assignment::Gesture(mode) => draft.gesture_mode = Some(*mode),
            Assignment::Unknown { .. } => {}
        }
        draft
    }

    /// The assignment this draft describes, or `None` while a required input is still empty.
    pub fn assignment(&self, catalog: &Catalog) -> Option<Assignment> {
        match self.kind {
            Kind::Key => self.key.map(Assignment::Key),
            Kind::Shortcut => {
                let key = self.key?;
                let mask = if self.right { keys::to_right(self.mods) } else { self.mods & 0x0F };
                Some(Assignment::Key(HidUsage::from_parts(key.page(), key.id(), key.modifiers() | mask)))
            }
            Kind::Layer => {
                let layer = self.layer?;
                if self.layer_action == LayerAction::Tap {
                    Some(Assignment::LayerTap(layer, self.tap?))
                } else {
                    Some(Assignment::Layer(self.layer_action, layer))
                }
            }
            Kind::ModTap => {
                if self.mods.count_ones() != 1 {
                    return None;
                }
                let mask = if self.right { keys::to_right(self.mods) } else { self.mods & 0x0F };
                Some(Assignment::ModTap(HidUsage::from_modifier_mask(mask), self.tap?))
            }
            Kind::Special => match self.special.as_ref()? {
                Special::Fixed(b) => {
                    let amount = self.amount.unwrap_or(match b {
                        Behavior::MouseScroll { .. } => DEFAULT_SCROLL_AMOUNT,
                        _ => DEFAULT_MOVE_AMOUNT,
                    });
                    Some(Assignment::Special(scaled(b, amount)))
                }
                Special::StickyKey => self.key.map(Assignment::StickyKey),
                Special::KeyToggle => self.key.map(Assignment::KeyToggle),
            },
            Kind::Transparency => Some(if self.transparent { Assignment::Transparent } else { Assignment::NoKey }),
            Kind::Macro => self.macro_slot.map(Assignment::Macro),
            Kind::Gesture => self.gesture_mode.map(Assignment::Gesture),
            Kind::Custom => {
                let info = catalog.get(self.custom?)?;
                let mut params = [BehaviorParam::Unused; 2];
                for position in 0..2 {
                    let kind = param_kind(&info.metadata, position);
                    if kind == ParamKind::Unused {
                        continue;
                    }
                    let raw = self.args[position]?;
                    params[position] = match kind {
                        ParamKind::Keycode => BehaviorParam::Keycode(HidUsage::from_encoded(raw)),
                        ParamKind::Layer => BehaviorParam::LayerId(raw),
                        _ => BehaviorParam::Number(raw),
                    };
                }
                Some(Assignment::Custom { id: info.id, name: info.name.clone(), p1: params[0], p2: params[1] })
            }
        }
    }

    /// Where a key chosen in the list goes for this draft, if the kind uses the key list at all.
    pub fn uses_key_list(&self, catalog: &Catalog) -> bool {
        match self.kind {
            Kind::Key | Kind::Shortcut | Kind::ModTap => true,
            Kind::Layer => self.layer_action == LayerAction::Tap,
            Kind::Special => matches!(self.special, Some(Special::StickyKey | Special::KeyToggle)),
            Kind::Custom => self.custom.and_then(|id| catalog.get(id)).is_some_and(|info| {
                (0..2).any(|p| param_kind(&info.metadata, p) == ParamKind::Keycode)
            }),
            Kind::Transparency | Kind::Macro | Kind::Gesture => false,
        }
    }

    pub fn selected_key(&self) -> Option<HidUsage> {
        match self.kind {
            Kind::Key | Kind::Shortcut | Kind::Special => self.key,
            Kind::Layer | Kind::ModTap => self.tap,
            Kind::Custom => match self.slot {
                Slot::Arg2 => self.args[1],
                _ => self.args[0],
            }
            .map(HidUsage::from_encoded),
            Kind::Transparency | Kind::Macro | Kind::Gesture => None,
        }
    }

    pub fn set_key(&mut self, usage: HidUsage) {
        match self.kind {
            Kind::Key | Kind::Shortcut | Kind::Special => self.key = Some(usage),
            Kind::Layer | Kind::ModTap => self.tap = Some(usage),
            Kind::Custom => self.args[if self.slot == Slot::Arg2 { 1 } else { 0 }] = Some(usage.to_hid_usage()),
            Kind::Transparency | Kind::Macro | Kind::Gesture => {}
        }
    }

    /// Toggling modifiers on the Shortcut tab; clearing them all falls back to the plain Key tab (design §2.4).
    pub fn toggle_modifier(&mut self, bit: u8) {
        match self.kind {
            Kind::ModTap => self.mods = if self.mods == bit { 0 } else { bit },
            _ => {
                self.mods ^= bit;
                if self.kind == Kind::Shortcut && self.mods == 0 {
                    self.kind = Kind::Key;
                }
            }
        }
    }

    pub fn dangerous(&self) -> bool {
        matches!(
            self.special,
            Some(Special::Fixed(Behavior::Bluetooth(BluetoothCommand::ClearAll) | Behavior::Bootloader | Behavior::Reset | Behavior::SoftOff))
        ) && self.kind == Kind::Special
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use zmk_studio_api::{Keycode, MOD_LALT, MOD_LCTL};

    fn layers() -> LayerList {
        demo::layers()
    }

    fn id(role: BehaviorRole) -> i32 {
        demo::catalog().by_role(role).unwrap().id
    }

    #[test]
    fn real_mt_lshift_a_round_trips_and_is_labelled() {
        let catalog = demo::catalog();
        let binding = BehaviorBinding {
            behavior_id: id(BehaviorRole::ModTap),
            param1: 0x0007_00E1,
            param2: 0x0007_0004,
        };
        let a = decode(&catalog, &binding);
        assert_eq!(a, Assignment::ModTap(HidUsage::from(Keycode::LEFT_SHIFT), HidUsage::from(Keycode::A)));
        assert_eq!(a.cap(&layers()), Cap { main: "A".into(), sub: Some("⇧".into()), style: CapStyle::Normal, sub_is_layer: false });
        assert_eq!(a.to_binding(&catalog).unwrap(), binding);
        assert_eq!(a.summary(&layers()), "長押し＋タップ — 長押し 左 Shift / タップ A");

        let mut draft = Draft::from_assignment(&a);
        assert_eq!(draft.kind, Kind::ModTap);
        assert_eq!((draft.mods, draft.right), (0x02, false));
        assert_eq!(draft.assignment(&catalog).unwrap(), a);
        draft.right = true;
        assert_eq!(draft.assignment(&catalog).unwrap().cap(&layers()).sub.as_deref(), Some("右⇧"));
    }

    #[test]
    fn ctrl_option_r_shortcut_builds_the_encoded_usage() {
        let catalog = demo::catalog();
        let mut draft = Draft::new(Kind::Shortcut);
        draft.set_key(HidUsage::from(Keycode::R));
        draft.toggle_modifier(0x01);
        draft.toggle_modifier(0x04);
        let a = draft.assignment(&catalog).unwrap();
        assert_eq!(a.cap(&layers()).main, "⌃⌥R");
        let binding = a.to_binding(&catalog).unwrap();
        assert_eq!(binding.behavior_id, id(BehaviorRole::KeyPress));
        assert_eq!(binding.param1, HidUsage::from_parts(7, 0x15, MOD_LCTL | MOD_LALT).to_hid_usage());
        assert_eq!(binding.param1, 0x0507_0015);
        assert_eq!(decode(&catalog, &binding).kind(), Kind::Shortcut);
        // Removing every modifier falls back to the plain key kind.
        draft.toggle_modifier(0x01);
        draft.toggle_modifier(0x04);
        assert_eq!(draft.kind, Kind::Key);
    }

    #[test]
    fn shifted_symbol_stays_a_plain_key() {
        let a = Assignment::Key(HidUsage::from(Keycode::DOLLAR));
        assert_eq!(a.kind(), Kind::Key);
        assert_eq!(a.cap(&layers()).main, "$");
    }

    #[test]
    fn layer_assignments_use_layer_id_not_index() {
        let catalog = demo::catalog();
        let mut draft = Draft::new(Kind::Layer);
        draft.layer = Some(3);
        draft.layer_action = LayerAction::Toggle;
        let b = draft.assignment(&catalog).unwrap().to_binding(&catalog).unwrap();
        assert_eq!((b.behavior_id, b.param1, b.param2), (id(BehaviorRole::ToggleLayer), 3, 0));
        let cap = draft.assignment(&catalog).unwrap().cap(&layers());
        assert_eq!((cap.main.as_str(), cap.sub.as_deref(), cap.style), ("NAV", Some("切替"), CapStyle::Layer));

        draft.layer_action = LayerAction::Tap;
        assert!(draft.assignment(&catalog).is_none(), "lt needs a tap key");
        draft.tap = Some(HidUsage::from(Keycode::BACKSPACE));
        let b = draft.assignment(&catalog).unwrap().to_binding(&catalog).unwrap();
        assert_eq!((b.behavior_id, b.param1, b.param2), (id(BehaviorRole::LayerTap), 3, 0x0007_002A));
        let cap = draft.assignment(&catalog).unwrap().cap(&layers());
        assert_eq!((cap.main.as_str(), cap.sub.as_deref(), cap.sub_is_layer), ("⌫", Some("NAV"), true));
    }

    #[test]
    fn roles_missing_on_the_device_are_unavailable() {
        let mut catalog = demo::catalog();
        catalog.behaviors.retain(|b| b.role != Some(BehaviorRole::ModTap) && b.role != Some(BehaviorRole::Bootloader));
        assert!(!Kind::ModTap.available(&catalog));
        assert!(Kind::Key.available(&catalog));
        assert!(special_items(&catalog).iter().all(|i| i.special != Special::Fixed(Behavior::Bootloader)));
        let err = Assignment::ModTap(HidUsage::from(Keycode::LEFT_SHIFT), HidUsage::from(Keycode::A)).to_binding(&catalog).unwrap_err();
        assert!(err.contains("長押し＋タップ"));
    }

    #[test]
    fn behaviors_outside_the_array_are_still_assignable() {
        // &mo is not used by any key of this keymap in the demo catalog's `used` set, yet it is in the catalog.
        let catalog = demo::catalog();
        assert!(catalog.by_role(BehaviorRole::ToLayer).is_some());
        assert!(catalog.by_role(BehaviorRole::StickyLayer).is_some());
    }

    #[test]
    fn user_defined_homerow_mods_read_hold_and_tap_from_metadata() {
        let catalog = demo::catalog();
        let hm = catalog.customs().find(|b| b.name == "homerow_mods").unwrap();
        let binding = BehaviorBinding { behavior_id: hm.id, param1: 0x0007_00E2, param2: 0x0007_0004 };
        let a = decode(&catalog, &binding);
        let cap = a.cap(&layers());
        assert_eq!((cap.main.as_str(), cap.sub.as_deref()), ("A", Some("⌥")));
        assert_eq!(a.summary(&layers()), "homerow_mods — 長押し 左 Option / タップ A");
        let draft = Draft::from_assignment(&a);
        assert_eq!(draft.kind, Kind::Custom);
        assert_eq!(draft.assignment(&catalog).unwrap().to_binding(&catalog).unwrap(), binding);
        assert_eq!(param_kind(&hm.metadata, 0), ParamKind::Keycode);

        let mut incomplete = Draft::new(Kind::Custom);
        incomplete.custom = Some(hm.id);
        assert!(incomplete.assignment(&catalog).is_none());
        incomplete.slot = Slot::Arg2;
        incomplete.set_key(HidUsage::from(Keycode::A));
        incomplete.slot = Slot::Arg1;
        incomplete.set_key(HidUsage::from(Keycode::LEFT_ALT));
        assert_eq!(incomplete.assignment(&catalog).unwrap().to_binding(&catalog).unwrap(), binding);
    }

    #[test]
    fn param_less_user_defined_behaviors_show_their_name() {
        let catalog = demo::catalog();
        let td = catalog.customs().find(|b| b.name == "tap_dance_ctrl").unwrap();
        let a = decode(&catalog, &BehaviorBinding { behavior_id: td.id, param1: 0, param2: 0 });
        let cap = a.cap(&layers());
        assert_eq!((cap.main.as_str(), cap.sub.as_deref(), cap.style), ("ctrl", None, CapStyle::UserDef));
        assert_eq!(short_user_name("homerow_mods"), "mods");
        assert_eq!(short_user_name("macro"), "macro");
        assert_eq!(short_user_name("very_long_name_here"), "here");
        assert_eq!(short_user_name("alpha_bravocharlie"), "AB");
        assert_eq!(truncate_chars("abcdefgh", 6), "abcde…");
    }

    #[test]
    fn special_labels_and_defaults() {
        let catalog = demo::catalog();
        let items = special_items(&catalog);
        assert!(items.iter().any(|i| i.cap == "BT▸" && i.group == "Bluetooth"));
        assert!(items.iter().any(|i| i.cap == "BOOT" && i.danger));
        assert!(items.iter().any(|i| i.cap == "LClk"));
        let mut draft = Draft::new(Kind::Special);
        draft.special = Some(Special::Fixed(Behavior::MouseMove { x: 0, y: -1 }));
        let a = draft.assignment(&catalog).unwrap();
        assert_eq!(a, Assignment::Special(Behavior::MouseMove { x: 0, y: -DEFAULT_MOVE_AMOUNT }));
        assert_eq!(a.cap(&layers()).main, "Mv↑");
        draft.amount = Some(1200);
        assert_eq!(draft.assignment(&catalog).unwrap(), Assignment::Special(Behavior::MouseMove { x: 0, y: -1200 }));
        // Round-trips through the wire encoding the keymap uses (&mmv MOVE_Y(-1200)).
        let b = draft.assignment(&catalog).unwrap().to_binding(&catalog).unwrap();
        assert_eq!(decode(&catalog, &b), Assignment::Special(Behavior::MouseMove { x: 0, y: -1200 }));
        assert_eq!(Assignment::Special(Behavior::MouseScroll { x: 0, y: 20 }).cap(&layers()).main, "Sc↑");
    }

    #[test]
    fn position_names_follow_the_design() {
        assert_eq!(position_description(0, 42).unwrap(), "左手・上段・外側");
        assert_eq!(position_description(5, 42).unwrap(), "左手・上段・内側");
        assert_eq!(position_description(10, 42).unwrap(), "右手・上段・2列目");
        assert_eq!(position_description(11, 42).unwrap(), "右手・上段・外側");
        assert_eq!(position_description(30, 42).unwrap(), "右手・下段・内側");
        assert_eq!(position_description(38, 42).unwrap(), "左親指・内");
        assert_eq!(position_description(41, 42).unwrap(), "右親指・外");
        assert_eq!(position_description(3, 36), None);
    }

    #[test]
    fn captions_shrink_one_step_then_truncate() {
        assert_eq!(fit_caption("A", 38.0, 13.0, 11.0), ("A".into(), 13.0));
        assert_eq!(fit_caption("⇧⌘4", 38.0, 13.0, 11.0), ("⇧⌘4".into(), 13.0));
        assert_eq!(fit_caption("PrtSc", 38.0, 13.0, 11.0), ("PrtSc".into(), 11.0));
        let (text, size) = fit_caption("⌃⌥⇧⌘R", 38.0, 13.0, 11.0);
        assert_eq!(size, 11.0);
        assert!(text.ends_with('…') && text.chars().count() < 5);
    }

    #[test]
    fn switching_tabs_keeps_what_the_key_has_and_adds_nothing_by_itself() {
        let catalog = crate::demo::catalog();
        // A plain key "Q": the Key tab shows it; other tabs start empty, so there is nothing to stage from them.
        let mut d = Draft::from_assignment(&Assignment::Key(HidUsage::from_encoded(0x07_0014)));
        let shown = d.assignment(&catalog);
        assert!(shown.is_some());
        d.switch_kind(Kind::Layer, None);
        assert_eq!(d.assignment(&catalog), None, "no layer picked: nothing to stage");
        d.switch_kind(Kind::Shortcut, None);
        assert_eq!(d.assignment(&catalog).is_some(), true, "Q with the default modifier is only previewed");
        assert_eq!(d.mods, 0x08);
        d.switch_kind(Kind::Key, None);
        d.mods = 0;
        assert_eq!(d.assignment(&catalog), shown, "back on the Key tab the key's own value shows again");
        // The Transparency tab on a key that is not transparent only previews (the footer compares with the key).
        d.switch_kind(Kind::Transparency, None);
        assert_eq!(d.assignment(&catalog), Some(Assignment::Transparent));
    }

    #[test]
    fn a_pick_only_reaches_the_drafts_once_every_needed_input_is_there() {
        let catalog = crate::demo::catalog();
        let mut layer = Draft::new(Kind::Layer);
        assert_eq!(layer.assignment(&catalog), None, "no layer chosen yet");
        let mut mod_tap = Draft::new(Kind::ModTap);
        assert_eq!(mod_tap.assignment(&catalog), None);
        mod_tap.toggle_modifier(0x01);
        assert_eq!(mod_tap.assignment(&catalog), None, "the tap key is still missing");
        mod_tap.set_key(HidUsage::from_encoded(0x07_0004));
        assert!(mod_tap.assignment(&catalog).is_some());
        let mut shortcut = Draft::new(Kind::Shortcut);
        shortcut.mods = 0x08;
        assert_eq!(shortcut.assignment(&catalog), None, "a shortcut needs its key");
        layer.layer = Some(1);
        assert!(layer.assignment(&catalog).is_some());
    }

    #[test]
    fn the_gesture_switch_key_round_trips_and_reads_in_japanese() {
        let catalog = crate::demo::catalog();
        for mode in 0..3 {
            let a = Assignment::Gesture(mode);
            let binding = a.to_binding(&catalog).unwrap();
            assert_eq!((binding.behavior_id, binding.param1), (27, mode));
            assert_eq!(decode(&catalog, &binding), a);
            assert_eq!(a.kind(), Kind::Gesture);
        }
        assert!(Kind::Gesture.available(&catalog));
        assert!(!Kind::Gesture.available(&Catalog::default()));
        assert_eq!(Assignment::Gesture(1).cap(&LayerList::default()).main, "TG入");
        assert_eq!(gesture_mode_name(0), "オン・オフを切り替える");
        // It is not offered as a plain custom behavior.
        assert!(catalog.customs().all(|b| Some(b.id) != catalog.tgs));
    }

    #[test]
    fn board_drop_needs_a_key_under_the_pointer() {
        assert_eq!(plan_board_drop(Some(38), 42), Ok(38));
        assert!(plan_board_drop(None, 42).is_err());
        assert!(plan_board_drop(Some(42), 42).is_err());
    }

    fn edit(layer_id: u32, position: usize, p1: u32) -> DraftEdit {
        DraftEdit { layer_id, position, binding: BehaviorBinding { behavior_id: 1, param1: p1, param2: 0 } }
    }

    fn kp(p1: u32) -> BehaviorBinding {
        BehaviorBinding { behavior_id: 1, param1: p1, param2: 0 }
    }

    #[test]
    fn swapping_two_keys_without_drafts_stages_both() {
        let mut d = Drafts::default();
        assert!(d.swap(0, (3, kp(10)), (7, kp(20))));
        assert_eq!((d.get(0, 3), d.get(0, 7)), (Some(kp(20)), Some(kp(10))));
        assert_eq!(d.len(), 2);
    }

    #[test]
    fn swapping_uses_staged_values_and_swapping_back_clears_the_drafts() {
        let mut d = Drafts::default();
        d.stage(0, 3, kp(99), Some(kp(10)));
        // Key 3 holds the draft 99 now; key 7 has the keyboard's 20.
        assert!(d.swap(0, (3, kp(10)), (7, kp(20))));
        assert_eq!((d.get(0, 3), d.get(0, 7)), (Some(kp(20)), Some(kp(99))));
        // Swapping again restores key 3's draft and key 7's device value (so key 7 leaves the drafts).
        assert!(d.swap(0, (3, kp(10)), (7, kp(20))));
        assert_eq!((d.get(0, 3), d.get(0, 7)), (Some(kp(99)), None));
        // The pure swap-and-swap-back from a clean state leaves nothing staged.
        let mut clean = Drafts::default();
        clean.swap(1, (0, kp(1)), (1, kp(2)));
        clean.swap(1, (0, kp(1)), (1, kp(2)));
        assert!(clean.is_empty());
    }

    #[test]
    fn swapping_a_key_with_itself_or_an_equal_key_does_nothing() {
        let mut d = Drafts::default();
        assert!(!d.swap(0, (3, kp(10)), (3, kp(10))));
        assert!(!d.swap(0, (3, kp(10)), (4, kp(10))));
        assert!(d.is_empty());
        // Swaps are per layer: another layer's draft on the same positions is untouched.
        d.stage(2, 3, kp(55), Some(kp(10)));
        assert!(d.swap(0, (3, kp(10)), (4, kp(20))));
        assert_eq!(d.get(2, 3), Some(kp(55)));
    }

    #[test]
    fn drafts_stack_overwrite_and_cancel_without_any_connection() {
        let mut d = Drafts::default();
        let dev = |p1| Some(BehaviorBinding { behavior_id: 1, param1: p1, param2: 0 });
        d.stage(0, 1, edit(0, 1, 10).binding, dev(5));
        d.stage(0, 2, edit(0, 2, 11).binding, dev(5));
        d.stage(3, 1, edit(3, 1, 12).binding, dev(5));
        assert_eq!(d.len(), 3);
        // Re-editing the same key overwrites (still one entry for it).
        d.stage(0, 1, edit(0, 1, 20).binding, dev(5));
        assert_eq!(d.len(), 3);
        assert_eq!(d.get(0, 1), Some(edit(0, 1, 20).binding));
        // Setting a key back to what the keyboard has leaves nothing to apply.
        d.stage(0, 2, edit(0, 2, 5).binding, dev(5));
        assert_eq!(d.get(0, 2), None);
        assert!(d.remove(3, 1));
        assert!(!d.remove(3, 1));
        d.clear();
        assert!(d.is_empty());
    }

    #[test]
    fn a_failed_apply_reports_what_was_sent_and_what_remains() {
        let edits = [edit(0, 0, 1), edit(0, 1, 2), edit(0, 2, 3), edit(0, 3, 4)];
        let mut calls = 0;
        let (sent, failure) = send_all(&edits, |_| {
            calls += 1;
            if calls == 3 { Err("timeout") } else { Ok(()) }
        });
        assert_eq!(sent, edits[..2].to_vec());
        assert_eq!(failure, Some("timeout"));
        assert_eq!(calls, 3, "stops at the first failure");
        let mut drafts = Drafts { items: edits.to_vec() };
        drafts.retire(&sent);
        assert_eq!(drafts.items, edits[2..].to_vec());

        let (all, none) = send_all(&edits, |_| Ok::<(), ()>(()));
        assert_eq!((all.len(), none), (4, None));
    }

    #[test]
    fn retire_keeps_a_draft_edited_while_the_send_was_in_flight() {
        let sent = [edit(0, 1, 10)];
        let mut d = Drafts { items: vec![edit(0, 1, 99), edit(0, 2, 11)] };
        d.retire(&sent);
        assert_eq!(d.items, vec![edit(0, 1, 99), edit(0, 2, 11)]);
        d.retire(&[edit(0, 2, 11)]);
        assert_eq!(d.items, vec![edit(0, 1, 99)]);
    }

    #[test]
    fn dropping_a_palette_key_writes_kp() {
        let catalog = demo::catalog();
        let b = key_binding(&catalog, HidUsage::from(Keycode::A)).unwrap();
        assert_eq!((b.behavior_id, b.param1, b.param2), (id(BehaviorRole::KeyPress), 0x0007_0004, 0));
    }

    #[test]
    fn space_keeps_bindings_raw_and_limits_slots() {
        let catalog = demo::catalog();
        let hm = catalog.customs().find(|b| b.name == "homerow_mods").unwrap().id;
        let mt = BehaviorBinding { behavior_id: id(BehaviorRole::ModTap), param1: 0x0007_00E1, param2: 0x0007_0004 };
        let custom = BehaviorBinding { behavior_id: hm, param1: 0x0007_00E2, param2: 0x0007_0004 };
        let mut space = Space::default();
        assert_eq!(space.add(mt), SpaceAdd::Added);
        assert_eq!(space.add(custom), SpaceAdd::Added);
        assert_eq!(space.add(mt), SpaceAdd::Duplicate);
        assert_eq!(space.slots, vec![mt, custom]);
        assert_eq!(space.remove(0), Some(mt));
        assert_eq!(space.remove(5), None);
        assert_eq!(space.slots, vec![custom]);
        // A slot can be written repeatedly: reading it does not consume it.
        assert_eq!(space.slots[0], custom);
        space.clear();
        assert!(space.slots.is_empty());
        for n in 0..Space::MAX + 2 {
            let b = BehaviorBinding { behavior_id: 1, param1: n as u32, param2: 0 };
            let r = space.add(b);
            assert_eq!(r == SpaceAdd::Full, n >= Space::MAX);
        }
    }

    #[test]
    fn local_update_after_a_write_replaces_only_that_key() {
        let mut snap = demo::snapshot(false);
        let before = snap.keymap.clone();
        let b = key_binding(&snap.catalog, HidUsage::from(Keycode::Z)).unwrap();
        assert!(snap.set_binding(3, 7, b));
        assert_eq!(snap.binding(3, 7), Some(b));
        let changed: Vec<_> = (0..snap.keymap.layers.len())
            .flat_map(|l| (0..42).map(move |p| (l, p)))
            .filter(|&(l, p)| snap.binding(l, p) != before.layers[l].bindings.get(p).copied())
            .collect();
        assert_eq!(changed, vec![(3, 7)]);
        // Writing again (still unsaved) works the same way.
        let b2 = key_binding(&snap.catalog, HidUsage::from(Keycode::Y)).unwrap();
        assert!(snap.set_binding(3, 7, b2));
        assert!(!snap.set_binding(99, 0, b2));
    }

    #[test]
    fn tiles_wrap_to_two_lines_before_they_widen() {
        let one = layout_tile("A");
        assert_eq!((one.width, one.lines.clone()), (44.0, vec!["A".to_string()]));
        assert_eq!(layout_tile("F24").width, 44.0);
        assert_eq!(layout_tile("KP/").width, 44.0);
        // Breaks at the underscore.
        let eq = layout_tile("KP_EQUAL");
        assert_eq!((eq.width, eq.lines), (66.0, vec!["KP_".to_string(), "EQUAL".to_string()]));
        let lang = layout_tile("LANG_9");
        assert!(lang.width <= 66.0 && lang.lines.len() <= 2);
        // Every layout stays inside its tile.
        for label in ["INTERNATIONAL_2", "LANGUAGE_3", "INT_KPJPCOMMA", "KP_LEFT_PARENTHESIS", "C_AC_DESKTOP_SHOW_ALL_APPLICATIONS", "PrtSc", "NumLk"] {
            let l = layout_tile(label);
            assert!(l.lines.len() <= 2, "{label}");
            for line in &l.lines {
                assert!(tile_text_width(line, l.size) <= l.width - 10.0 + 0.01, "{label}: {line}");
            }
        }
        let long = layout_tile("C_AC_DESKTOP_SHOW_ALL_APPLICATIONS");
        assert_eq!(long.width, 94.0);
        assert!(long.lines.last().unwrap().ends_with('…'));
    }

    #[test]
    fn rows_are_packed_by_width_and_never_empty() {
        let w = [44.0, 44.0, 94.0, 44.0, 144.0, 44.0];
        // avail 150: [44 44] (94) | [94 44] (144) | [144] | [44]
        assert_eq!(pack_rows(&w, 150.0, 6.0), vec![0..2, 2..4, 4..5, 5..6]);
        // A tile wider than the row still gets its own row.
        assert_eq!(pack_rows(&[144.0, 44.0], 100.0, 6.0), vec![0..1, 1..2]);
        assert!(pack_rows(&[], 100.0, 6.0).is_empty());
        let all: usize = pack_rows(&w, 300.0, 6.0).iter().map(|r| r.len()).sum();
        assert_eq!(all, w.len());
    }

    #[test]
    fn key_tooltip_gives_full_text_per_kind_and_the_draft_pair() {
        let layers = layers();
        let mt = Assignment::ModTap(HidUsage::from(Keycode::LEFT_SHIFT), HidUsage::from(Keycode::A));
        let t = key_tooltip(15, 42, "BASE", &mt, None, &layers);
        assert_eq!(t[0], "キー 16 · 左手・中段・4列目 · BASE");
        assert_eq!(t[1], "長押し＋タップ — 長押し 左 Shift / タップ A");
        let key = Assignment::Key(HidUsage::from(Keycode::A));
        assert_eq!(key_tooltip(1, 42, "BASE", &key, None, &layers)[2], "A");
        let lt = Assignment::LayerTap(3, HidUsage::from(Keycode::BACKSPACE));
        assert!(key_tooltip(37, 42, "BASE", &lt, None, &layers)[1].contains("長押し NAV"));
        assert_eq!(key_tooltip(0, 42, "BASE", &Assignment::Transparent, None, &layers)[1], "下のレイヤーと同じ");
        let draft = key_tooltip(0, 42, "BASE", &Assignment::Transparent, Some(&key), &layers);
        assert!(draft[1].starts_with("下書き: A ← 現在: 下のレイヤーと同じ"));
        let r = key_tooltip(38, 42, "BASE", &key, None, &layers);
        assert!(r[0].contains("左親指・内"));
    }

    #[test]
    fn transparency_and_none() {
        let catalog = demo::catalog();
        let mut d = Draft::new(Kind::Transparency);
        assert_eq!(d.assignment(&catalog).unwrap().cap(&layers()).main, "▽");
        d.transparent = false;
        assert_eq!(d.assignment(&catalog).unwrap().cap(&layers()).main, "—");
    }

    #[test]
    fn param_kinds_from_metadata() {
        let catalog = demo::catalog();
        let lt = catalog.by_role(BehaviorRole::LayerTap).unwrap();
        assert_eq!(param_kind(&lt.metadata, 0), ParamKind::Layer);
        assert_eq!(param_kind(&lt.metadata, 1), ParamKind::Keycode);
        let none = catalog.by_role(BehaviorRole::Transparent).unwrap();
        assert_eq!(param_kind(&none.metadata, 0), ParamKind::Unused);
    }

    #[test]
    fn layers_carry_gesture_action_slots_after_the_physical_keys() {
        let snap = demo::snapshot(false);
        assert_eq!(snap.physical_key_count(), 42);
        assert_eq!(snap.binding_count(), 75);
        assert_eq!(validate_keymap(&snap.keymap, 42), Ok(75));
        // Protocol 4 keymaps (42 bindings) are still valid.
        let mut old = snap.keymap.clone();
        for layer in &mut old.layers {
            layer.bindings.truncate(42);
        }
        assert_eq!(validate_keymap(&old, 42), Ok(42));
        // Fewer bindings than physical keys, or layers of different lengths, are refused.
        let mut short = snap.keymap.clone();
        short.layers[0].bindings.truncate(41);
        assert!(validate_keymap(&short, 42).is_err());
        let mut uneven = snap.keymap.clone();
        uneven.layers[1].bindings.pop();
        assert!(validate_keymap(&uneven, 42).is_err());
        let mut empty = snap.keymap.clone();
        empty.layers.clear();
        assert!(validate_keymap(&empty, 42).is_err());
        // The board still uses the 42 physical keys for names.
        assert_eq!(position_description(41, snap.physical_key_count()).unwrap(), "右親指・外");
    }

    #[test]
    fn gesture_bindings_use_the_draft_apply_and_undo_path_per_layer() {
        let mut snap = demo::snapshot(false);
        let layer_id = snap.keymap.layers[0].id;
        let pos = 42 + 4; // the long-press action slot (ESCAPE in the demo keymap)
        let old = snap.binding(0, pos).unwrap();
        let new = key_binding(&snap.catalog, HidUsage::from(Keycode::Z)).unwrap();
        let mut drafts = Drafts::default();
        drafts.stage(layer_id, pos, new, Some(old));
        assert_eq!(drafts.get(layer_id, pos), Some(new));
        assert_eq!(drafts.len(), 1);
        // The effective keymap lays the draft over the keyboard's value; the snapshot is untouched until apply.
        assert_eq!(snap.effective_keymap(&drafts, true)[0][pos], new);
        assert_eq!(snap.effective_keymap(&drafts, false)[0][pos], old);
        assert_eq!(snap.binding(0, pos), Some(old));
        // Apply: send_all writes the binding at the gesture position, then retire drops the draft.
        let (sent, failed) = send_all(&drafts.items, |e| {
            if snap.set_binding(e.layer_id, e.position, e.binding) { Ok(()) } else { Err("missing") }
        });
        assert!(failed.is_none());
        assert_eq!(sent.len(), 1);
        assert_eq!(snap.binding(0, pos), Some(new));
        drafts.retire(&sent);
        assert!(drafts.is_empty());
        // Swap works between two gesture action slots on the same layer.
        let mut swap = Drafts::default();
        let a = snap.binding(0, 42).unwrap();
        let b = snap.binding(0, 45).unwrap();
        assert_ne!(a, b);
        assert!(swap.swap(layer_id, (42, a), (45, b)));
        assert_eq!(swap.get(layer_id, 42), Some(b));
        assert_eq!(swap.get(layer_id, 45), Some(a));
        // Staging the device value again clears the draft.
        drafts.stage(layer_id, pos, new, Some(new));
        assert!(drafts.is_empty());
    }
}

#[cfg(test)]
mod behavior_name_tests {
    use super::{behavior_name, Assignment};

    #[test]
    fn behavior_names_are_japanese_and_unknown_ones_are_kept() {
        for role in [zmk_studio_api::BehaviorRole::KeyPress, zmk_studio_api::BehaviorRole::ToLayer, zmk_studio_api::BehaviorRole::StudioUnlock] {
            assert_ne!(behavior_name(role.label()), role.label());
        }
        assert_eq!(behavior_name("homerow_mods"), "homerow_mods");
        let layers = vec![(0, "BASE".to_string())];
        assert_eq!(Assignment::Layer(super::LayerAction::To, 0).summary(&layers), "BASE へ移動");
        let unlock = Assignment::Special(zmk_studio_api::Behavior::StudioUnlock);
        assert_eq!(unlock.summary(&layers), "Studio ロック解除");
        assert!(unlock.describe(&layers).params.is_empty());
    }
}
