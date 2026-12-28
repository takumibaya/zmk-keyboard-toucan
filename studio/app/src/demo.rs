//! Data for `--demo`: the real Toucan physical layout and keymap, with a behavior catalog
//! shaped like the firmware's. Nothing here touches Bluetooth.

use crate::model::{Catalog, LayerList, Snapshot};
use zmk_studio_api::proto::zmk::behaviors::{
    behavior_parameter_value_description::ValueType, BehaviorBindingParametersSet,
    BehaviorParameterHidUsage, BehaviorParameterLayerId, BehaviorParameterValueDescription as Desc,
    BehaviorParameterValueDescriptionRange as Range, GetBehaviorDetailsResponse,
};
use zmk_studio_api::proto::zmk::keymap::{
    BehaviorBinding, KeyPhysicalAttrs, Keymap, Layer, PhysicalLayout, PhysicalLayouts,
};
use zmk_studio_api::{encode_pointing_coords, BehaviorRole, HidUsage};

fn desc(name: &str, value_type: ValueType) -> Desc {
    Desc {
        name: name.into(),
        value_type: Some(value_type),
    }
}

fn hid() -> Desc {
    desc(
        "Key",
        ValueType::HidUsage(BehaviorParameterHidUsage {
            keyboard_max: 0xFFFF,
            consumer_max: 0xFFFF,
        }),
    )
}

fn layer() -> Desc {
    desc("Layer", ValueType::LayerId(BehaviorParameterLayerId {}))
}

fn constant(name: &str, value: u32) -> Desc {
    desc(name, ValueType::Constant(value))
}

fn set(param1: Vec<Desc>, param2: Vec<Desc>) -> BehaviorBindingParametersSet {
    BehaviorBindingParametersSet { param1, param2 }
}

fn behavior(
    id: u32,
    name: &str,
    metadata: Vec<BehaviorBindingParametersSet>,
) -> GetBehaviorDetailsResponse {
    GetBehaviorDetailsResponse {
        id,
        display_name: name.into(),
        metadata,
    }
}

/// A catalog like the Toucan firmware reports (no backlight / underglow / external power).
pub fn catalog() -> Catalog {
    let bt_profile = || vec![desc("Profile", ValueType::Range(Range { min: 0, max: 4 }))];
    let details = vec![
        behavior(1, "Key Press", vec![set(vec![hid()], vec![])]),
        behavior(2, "Key Toggle", vec![set(vec![hid()], vec![])]),
        behavior(3, "Sticky Key", vec![set(vec![hid()], vec![])]),
        behavior(4, "Layer-Tap", vec![set(vec![layer()], vec![hid()])]),
        behavior(5, "Mod-Tap", vec![set(vec![hid()], vec![hid()])]),
        behavior(6, "Sticky Layer", vec![set(vec![layer()], vec![])]),
        behavior(7, "Momentary Layer", vec![set(vec![layer()], vec![])]),
        behavior(8, "Toggle Layer", vec![set(vec![layer()], vec![])]),
        behavior(9, "To Layer", vec![set(vec![layer()], vec![])]),
        behavior(10, "Transparent", vec![]),
        behavior(11, "None", vec![]),
        behavior(
            12,
            "Bluetooth",
            vec![
                set(vec![constant("Clear", 0)], vec![]),
                set(vec![constant("Next", 1)], vec![]),
                set(vec![constant("Previous", 2)], vec![]),
                set(vec![constant("Select", 3)], bt_profile()),
                set(vec![constant("Clear All", 4)], vec![]),
                set(vec![constant("Disconnect", 5)], bt_profile()),
            ],
        ),
        behavior(
            13,
            "Output Selection",
            vec![set(
                vec![
                    constant("Toggle", 0),
                    constant("USB", 1),
                    constant("BLE", 2),
                ],
                vec![],
            )],
        ),
        behavior(
            14,
            "Mouse Key Press",
            vec![set(
                vec![
                    constant("Left", 1),
                    constant("Right", 2),
                    constant("Middle", 4),
                    constant("Button 4", 8),
                    constant("Button 5", 16),
                ],
                vec![],
            )],
        ),
        behavior(
            15,
            "mouse_move",
            vec![set(
                vec![desc(
                    "Move",
                    ValueType::Range(Range {
                        min: i32::MIN,
                        max: i32::MAX,
                    }),
                )],
                vec![],
            )],
        ),
        behavior(
            16,
            "mouse_scroll",
            vec![set(
                vec![desc(
                    "Scroll",
                    ValueType::Range(Range {
                        min: i32::MIN,
                        max: i32::MAX,
                    }),
                )],
                vec![],
            )],
        ),
        behavior(17, "Caps Word", vec![]),
        behavior(18, "Key Repeat", vec![]),
        behavior(19, "Grave/Escape", vec![]),
        behavior(20, "Reset", vec![]),
        behavior(21, "Bootloader", vec![]),
        behavior(22, "z_so_off", vec![]),
        behavior(23, "Studio Unlock", vec![]),
        behavior(24, "homerow_mods", vec![set(vec![hid()], vec![hid()])]),
        behavior(25, "tap_dance_ctrl", vec![]),
        // The firmware's runtime macro: &rtm <slot 0..7>.
        behavior(
            26,
            "rtm",
            vec![set(
                vec![desc("Slot", ValueType::Range(Range { min: 0, max: 7 }))],
                vec![],
            )],
        ),
        // The firmware's touch gesture switch: &tgs <0 toggle | 1 on | 2 off>.
        behavior(
            27,
            "tgs",
            vec![set(
                vec![desc("Mode", ValueType::Range(Range { min: 0, max: 2 }))],
                vec![],
            )],
        ),
    ];
    let mut catalog = Catalog::from_details(details);
    catalog.rtm = Some(26);
    catalog.tgs = Some(27);
    catalog
}

pub fn layers() -> LayerList {
    DEMO_ROWS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (i as u32, name.to_string()))
        .collect()
}

pub fn usage_of(expr: &str) -> u32 {
    parse_key(expr).map(|u| u.to_hid_usage()).unwrap_or(0)
}

fn parse_key(expr: &str) -> Option<HidUsage> {
    const WRAPPERS: [(&str, u8); 8] = [
        ("LC", 0x01),
        ("LS", 0x02),
        ("LA", 0x04),
        ("LG", 0x08),
        ("RC", 0x10),
        ("RS", 0x20),
        ("RA", 0x40),
        ("RG", 0x80),
    ];
    for (name, bit) in WRAPPERS {
        if let Some(inner) = expr
            .strip_prefix(name)
            .and_then(|r| r.strip_prefix('('))
            .and_then(|r| r.strip_suffix(')'))
        {
            let inner = parse_key(inner)?;
            return Some(HidUsage::from_parts(
                inner.page(),
                inner.id(),
                inner.modifiers() | bit,
            ));
        }
    }
    let alias = match expr {
        "LEFT_COMMAND" => "LEFT_GUI",
        "RIGHT_COMMAND" => "RIGHT_GUI",
        "LESS_THAN" => "LT",
        "GREATER_THAN" => "GT",
        "PRINTSCREEN" => "PRINTSCREEN",
        other => other,
    };
    crate::keys::keycode_from_name(alias).map(HidUsage::from)
}

/// Parses one layer written like `config/toucan.keymap` into bindings. Unknown tokens become `&none`.
pub fn parse_layer(catalog: &Catalog, layers: &LayerList, row: &str) -> Vec<BehaviorBinding> {
    let id = |role: BehaviorRole| catalog.by_role(role).map(|b| b.id).unwrap_or(0);
    let custom = |name: &str| {
        catalog
            .customs()
            .find(|b| b.name == name)
            .map(|b| b.id)
            .unwrap_or(0)
    };
    let layer_id = |name: &str| {
        layers
            .iter()
            .find(|(_, n)| {
                n == name
                    || (name == "APL_FAST" && n == "APLF")
                    || (name == "CTRL_FAST" && n == "CTLF")
            })
            .map(|(i, _)| *i)
            .unwrap_or(0)
    };
    let usage = |expr: &str| parse_key(expr).map(|u| u.to_hid_usage()).unwrap_or(0);
    let make = |behavior_id: i32, param1: u32, param2: u32| BehaviorBinding {
        behavior_id,
        param1,
        param2,
    };
    row.split('&')
        .filter(|t| !t.trim().is_empty())
        .map(|token| {
            let parts: Vec<&str> = token.split_whitespace().collect();
            let arg = |i: usize| parts.get(i).copied().unwrap_or("");
            let pointing = |expr: &str| {
                let n: i16 = expr
                    .rsplit_once('(')
                    .and_then(|(_, v)| v.strip_suffix(')'))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                if expr.starts_with("MOVE_X") {
                    encode_pointing_coords(n, 0)
                } else {
                    encode_pointing_coords(0, n)
                }
            };
            match parts[0] {
                "kp" => make(id(BehaviorRole::KeyPress), usage(arg(1)), 0),
                "trans" => make(id(BehaviorRole::Transparent), 0, 0),
                "mo" => make(id(BehaviorRole::MomentaryLayer), layer_id(arg(1)), 0),
                "tog" => make(id(BehaviorRole::ToggleLayer), layer_id(arg(1)), 0),
                "to" => make(id(BehaviorRole::ToLayer), layer_id(arg(1)), 0),
                "sl" => make(id(BehaviorRole::StickyLayer), layer_id(arg(1)), 0),
                "lt" => make(id(BehaviorRole::LayerTap), layer_id(arg(1)), usage(arg(2))),
                "mt" => make(id(BehaviorRole::ModTap), usage(arg(1)), usage(arg(2))),
                "hm" => make(custom("homerow_mods"), usage(arg(1)), usage(arg(2))),
                "td_ctrl" => make(custom("tap_dance_ctrl"), 0, 0),
                "bt" => {
                    let (p1, p2) = match arg(1) {
                        "BT_CLR" => (0, 0),
                        "BT_NXT" => (1, 0),
                        "BT_PRV" => (2, 0),
                        "BT_CLR_ALL" => (4, 0),
                        _ => (3, 0),
                    };
                    make(id(BehaviorRole::Bluetooth), p1, p2)
                }
                "bootloader" => make(id(BehaviorRole::Bootloader), 0, 0),
                "mkp" => make(
                    id(BehaviorRole::MouseKeyPress),
                    match arg(1) {
                        "LCLK" => 1,
                        "RCLK" => 2,
                        _ => 4,
                    },
                    0,
                ),
                "mmv" => make(id(BehaviorRole::MouseMove), pointing(arg(1)), 0),
                "msc" => make(id(BehaviorRole::MouseScroll), pointing(arg(1)), 0),
                _ => make(id(BehaviorRole::None), 0, 0),
            }
        })
        .collect()
}

/// The real Toucan `default_layout` (boards/shields/toucan/toucan.dtsi), 1/100 key units.
pub fn physical_layout() -> PhysicalLayout {
    const KEYS: [(i32, i32, i32, i32, i32); 42] = [
        (0, 37, 0, 0, 0),
        (100, 37, 0, 0, 0),
        (200, 12, 0, 0, 0),
        (300, 0, 0, 0, 0),
        (400, 12, 0, 0, 0),
        (500, 24, 0, 0, 0),
        (800, 24, 0, 0, 0),
        (900, 12, 0, 0, 0),
        (1000, 0, 0, 0, 0),
        (1100, 12, 0, 0, 0),
        (1200, 37, 0, 0, 0),
        (1300, 37, 0, 0, 0),
        (0, 137, 0, 0, 0),
        (100, 137, 0, 0, 0),
        (200, 112, 0, 0, 0),
        (300, 100, 0, 0, 0),
        (400, 112, 0, 0, 0),
        (500, 124, 0, 0, 0),
        (800, 124, 0, 0, 0),
        (900, 112, 0, 0, 0),
        (1000, 100, 0, 0, 0),
        (1100, 112, 0, 0, 0),
        (1200, 137, 0, 0, 0),
        (1300, 137, 0, 0, 0),
        (0, 237, 0, 0, 0),
        (100, 237, 0, 0, 0),
        (200, 212, 0, 0, 0),
        (300, 200, 0, 0, 0),
        (400, 212, 0, 0, 0),
        (500, 224, 0, 0, 0),
        (800, 224, 0, 0, 0),
        (900, 212, 0, 0, 0),
        (1000, 200, 0, 0, 0),
        (1100, 212, 0, 0, 0),
        (1200, 237, 0, 0, 0),
        (1300, 237, 0, 0, 0),
        (350, 312, 0, 0, 0),
        (450, 312, 1200, 450, 412),
        (548, 328, 2400, 548, 433),
        (752, 328, -2400, 852, 433),
        (850, 312, -1200, 950, 412),
        (950, 312, 0, 0, 0),
    ];
    PhysicalLayout {
        name: "Default Layout".into(),
        keys: KEYS
            .iter()
            .map(|&(x, y, r, rx, ry)| KeyPhysicalAttrs {
                width: 100,
                height: 100,
                x,
                y,
                r,
                rx,
                ry,
            })
            .collect(),
    }
}

pub fn snapshot(dirty: bool) -> Snapshot {
    let catalog = catalog();
    let names = layers();
    // Protocol 5 firmware: after the 42 physical keys, each layer carries the 33 gesture action slots.
    let gesture = parse_layer(&catalog, &names, GESTURE_ROW);
    let transparent = parse_layer(&catalog, &names, &"&trans ".repeat(gesture.len()));
    let layers = DEMO_ROWS
        .iter()
        .enumerate()
        .map(|(i, (name, row))| Layer {
            id: i as u32,
            name: name.to_string(),
            bindings: parse_layer(&catalog, &names, row)
                .into_iter()
                .chain(if i == 0 { &gesture } else { &transparent }.iter().copied())
                .collect(),
        })
        .collect();
    Snapshot {
        keymap: Keymap {
            layers,
            available_layers: 0,
            max_layer_name_length: 8,
        },
        layouts: PhysicalLayouts {
            active_layout_index: 0,
            layouts: vec![physical_layout()],
        },
        dirty,
        catalog,
        loaded_at: crate::now_hhmm(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_gestures_are_the_keymap_defaults() {
        let keymap = include_str!("../../../config/toucan.keymap");
        let define = |name: &str| {
            keymap
                .lines()
                .find_map(|l| {
                    l.strip_prefix("#define ")?
                        .strip_prefix(name)?
                        .strip_prefix(char::is_whitespace)
                })
                .unwrap_or_else(|| panic!("{name}"))
                .trim()
        };
        let row = define("GESTURE_BASE")
            .split_whitespace()
            .map(define)
            .collect::<Vec<_>>()
            .join(" ");
        let (catalog, names) = (catalog(), layers());
        assert_eq!(
            parse_layer(&catalog, &names, GESTURE_ROW),
            parse_layer(&catalog, &names, &row)
        );
        for binding in parse_layer(&catalog, &names, &row) {
            let assignment = crate::model::decode(&catalog, &binding);
            let unset = assignment == crate::model::Assignment::NoKey;
            assert!(
                unset || crate::actions::action_of(&assignment).is_some(),
                "{assignment:?} has no action name"
            );
        }
    }
    use crate::model::{decode, Assignment};

    #[test]
    fn every_real_key_in_the_demo_keymap_resolves() {
        let snapshot = snapshot(false);
        let unresolved: Vec<_> = snapshot
            .keymap
            .layers
            .iter()
            .flat_map(|l| l.bindings.iter().map(move |b| (l.name.clone(), *b)))
            .filter(|(_, b)| {
                let a = decode(&snapshot.catalog, b);
                // Only deliberate &none keys may have no usage; any other zero param means a name failed to parse.
                matches!(a, Assignment::Key(u) if u.id() == 0)
                    || matches!(a, Assignment::Unknown { .. })
            })
            .collect();
        assert!(unresolved.is_empty(), "{unresolved:?}");
        for layer in &snapshot.keymap.layers {
            assert_eq!(layer.bindings.len(), 42 + 33, "{}", layer.name);
        }
    }

    #[test]
    fn every_key_name_in_the_demo_keymap_parses() {
        let mut bad = std::collections::BTreeSet::new();
        for (_, row) in DEMO_ROWS {
            for token in row.split('&').filter(|t| t.trim().starts_with("kp ")) {
                let expr = token.split_whitespace().nth(1).unwrap();
                if parse_key(expr).is_none() {
                    bad.insert(expr.to_string());
                }
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn real_adjust_layer_holds_ctrl_option_r() {
        let snapshot = snapshot(false);
        let a = snapshot.assignment(6, 1).unwrap();
        assert_eq!(a.cap(&snapshot.layer_list()).main, "⌃⌥R");
    }
}

/// BASE's bindings of the 33 gesture action slots (keymap positions 42..74), in `enum tcn_gesture_slot`
/// order: the defaults of `config/toucan.keymap`. Every other layer is transparent there.
pub const GESTURE_ROW: &str = "&mkp LCLK &mkp RCLK &mkp MCLK &kp LG(EQUAL) &mkp RCLK &kp LC(RIGHT) &kp LC(UP) &kp LC(DOWN) &kp LC(LEFT) &kp LG(MINUS) &kp LG(EQUAL) &kp C_VOL_UP &kp C_VOL_DN &kp LG(LBKT) &kp LG(RBKT) &kp LG(C) &kp LG(V) &none &none &none &none &kp LC(LS(TAB)) &kp LC(TAB) &kp LG(LBKT) &kp LG(RBKT) &kp C_BRI_UP &kp C_BRI_DN &kp C_VOL_UP &kp C_VOL_DN &kp LC(LS(TAB)) &kp LC(TAB) &kp LG(RBKT) &kp LG(LBKT)";

pub const DEMO_ROWS: [(&str, &str); 10] = [
    ("BASE", "&trans  &kp Q  &kp L  &kp U  &kp COMMA  &kp PERIOD  &kp F  &kp W  &kp R  &kp Y  &kp P  &trans  &mo SET  &kp E  &hm LCTRL I  &hm LEFT_ALT A  &hm LEFT_SHIFT O  &hm LEFT_GUI MINUS  &hm LEFT_GUI K  &hm RSHIFT T  &hm RIGHT_ALT N  &hm RCTRL S  &kp H  &mo SET  &trans  &kp Z  &kp X  &kp C  &kp V  &kp SEMICOLON  &kp G  &kp D  &kp M  &kp J  &kp B  &trans  &td_ctrl  &lt NAV BACKSPACE  &hm LEFT_COMMAND SPACE  &hm RIGHT_COMMAND ENTER  &lt NUM TAB  &td_ctrl"),
    ("QWRT", "&kp TAB  &kp Q  &kp W  &kp E  &kp R  &kp T  &kp Y  &kp U  &kp I  &kp O  &kp P  &kp BSPC  &kp LCTRL  &kp A  &hm LCTRL S  &hm LALT D  &hm LSHIFT F  &hm LEFT_GUI G  &hm RIGHT_GUI H  &hm RSHIFT J  &hm RALT K  &hm RCTRL L  &kp SEMI  &kp SQT  &kp LSHFT  &kp Z  &kp X  &kp C  &kp V  &kp B  &kp N  &kp M  &kp COMMA  &kp DOT  &kp FSLH  &kp ESC  &td_ctrl  &lt NAV BACKSPACE  &hm LEFT_COMMAND SPACE  &hm RIGHT_COMMAND ENTER  &lt NUM TAB  &td_ctrl"),
    ("NUM", "&trans  &trans  &kp LESS_THAN  &kp EQUAL  &kp GREATER_THAN  &kp CARET  &kp COMMA  &kp NUMBER_1  &kp NUMBER_2  &kp NUMBER_3  &trans  &kp ESCAPE  &trans  &kp SLASH  &hm RCTRL ASTERISK  &hm RALT MINUS  &hm RSHIFT PLUS  &hm RIGHT_GUI PIPE  &hm LEFT_GUI TILDE  &hm LCTRL NUMBER_4  &hm LALT NUMBER_5  &hm LSHIFT NUMBER_6  &kp NUMBER_0  &trans  &trans  &kp SEMICOLON  &kp COLON  &kp QUESTION  &kp EXCLAMATION  &kp UNDERSCORE  &kp BACKSLASH  &kp NUMBER_7  &kp NUMBER_8  &kp NUMBER_9  &kp DOLLAR  &trans  &trans  &lt ADJ DELETE  &trans  &trans  &trans  &none"),
    ("NAV", "&kp HOME  &kp PG_UP  &kp CAPS  &kp UP_ARROW  &kp ESCAPE  &kp LG(EQUAL)  &kp AT_SIGN  &kp LEFT_BRACKET  &kp GRAVE  &kp RIGHT_BRACKET  &none  &kp TAB  &kp END  &kp PAGE_DOWN  &kp LEFT_ARROW  &kp DOWN  &kp RIGHT  &hm RIGHT_GUI LG(MINUS)  &hm LEFT_GUI AMPERSAND  &hm LCTRL LEFT_PARENTHESIS  &hm LEFT_ALT SQT  &hm LSHIFT RIGHT_PARENTHESIS  &kp HASH  &kp LCTRL  &none  &none  &none  &kp GLOBE  &kp PLUS  &kp UNDER  &kp PERCENT  &kp LEFT_BRACE  &kp DOUBLE_QUOTES  &kp RIGHT_BRACE  &kp INT_YEN  &kp LSHFT  &none  &trans  &trans  &trans  &lt ADJ TAB  &trans"),
    ("APL", "&trans  &trans  &kp LG(LEFT_BRACKET)  &kp LEFT_GUI  &kp LG(RIGHT_BRACKET)  &msc MOVE_Y(20)  &msc MOVE_Y(20)  &kp LG(LEFT_BRACKET)  &kp LG(RIGHT_BRACKET)  &none  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(-20)  &mkp MCLK  &none  &none  &trans  &trans  &trans  &trans  &msc MOVE_X(-5)  &mkp MCLK  &msc MOVE_X(5)  &msc MOVE_Y(-20)  &msc MOVE_X(-5)  &msc MOVE_X(5)  &none  &none  &trans  &trans  &none  &mkp RCLK  &mkp LCLK  &mkp LCLK  &mkp RCLK  &none"),
    ("CTRL", "&trans  &trans  &kp LG(LEFT_BRACKET)  &kp LEFT_GUI  &kp LG(RIGHT_BRACKET)  &msc MOVE_Y(20)  &msc MOVE_Y(20)  &kp LG(LEFT_BRACKET)  &mmv MOVE_Y(-1200)  &kp LG(RIGHT_BRACKET)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(-20)  &msc MOVE_Y(-20)  &mmv MOVE_X(-1200)  &mmv MOVE_Y(1200)  &mmv MOVE_X(1200)  &trans  &trans  &trans  &trans  &msc MOVE_X(-15)  &kp LEFT_GUI  &msc MOVE_X(15)  &mkp MCLK  &mkp LCLK  &msc MOVE_X(-15)  &mkp MCLK  &msc MOVE_X(15)  &trans  &trans  &td_ctrl  &mkp RCLK  &mkp LCLK  &mkp LCLK  &mkp RCLK  &td_ctrl"),
    ("ADJ", "&kp LC(UP_ARROW)  &kp LA(LC(R))  &kp LA(LC(Q))  &kp LA(LC(W))  &kp LC(LA(E))  &kp LA(LC(LEFT_ARROW))  &trans  &kp F1  &kp F2  &kp F3  &kp F10  &kp C_BRI_UP  &kp LC(DOWN_ARROW)  &kp LA(LC(F))  &kp LA(LC(A))  &kp LA(LC(S))  &kp LA(LC(D))  &kp LC(LA(RIGHT))  &trans  &kp F4  &kp F5  &kp F6  &kp F11  &kp C_BRI_DN  &trans  &none  &kp LA(LC(Z))  &kp LA(LC(X))  &kp LC(LA(C))  &kp LA(LC(V))  &trans  &kp F7  &kp F8  &kp F9  &kp F12  &trans  &none  &kp LC(LA(C))  &none  &none  &trans  &trans"),
    ("SET", "&bt BT_CLR  &bt BT_CLR_ALL  &none  &none  &none  &bootloader  &bootloader  &none  &none  &none  &bt BT_PRV  &bt BT_NXT  &none  &bootloader  &kp LCTRL  &kp LEFT_ALT  &kp LEFT_SHIFT  &kp LEFT_GUI  &kp PRINTSCREEN  &kp LG(LS(NUMBER_2))  &kp LG(LS(NUMBER_3))  &kp LG(LS(NUMBER_4))  &bootloader  &none  &none  &none  &none  &none  &none  &none  &none  &kp C_BRI_DN  &kp C_BRI_DN  &none  &none  &none  &bootloader  &kp C_BRI_DEC  &kp C_BRI_UP  &kp C_VOLUME_DOWN  &kp C_VOLUME_UP  &kp K_MUTE"),
    ("APLF", "&trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(80)  &msc MOVE_Y(80)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(-80)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_X(-112)  &trans  &msc MOVE_X(112)  &msc MOVE_Y(-80)  &msc MOVE_X(-112)  &msc MOVE_X(112)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans"),
    ("CTLF", "&trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(80)  &msc MOVE_Y(80)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_Y(-80)  &msc MOVE_Y(-80)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &msc MOVE_X(-112)  &trans  &msc MOVE_X(112)  &trans  &trans  &msc MOVE_X(-112)  &trans  &msc MOVE_X(112)  &trans  &trans  &trans  &trans  &trans  &trans  &trans  &trans"),
];
