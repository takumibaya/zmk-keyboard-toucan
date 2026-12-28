//! The named actions a gesture can be given (spec §4.5). The same names are used wherever an assignment
//! of one of them is shown.

use crate::keys::keycode_from_name;
use crate::model::{Assignment, Catalog};
use zmk_studio_api::{Behavior, HidUsage, MouseButton};

const CTRL: u8 = 0x01;
const SHIFT: u8 = 0x02;
const GUI: u8 = 0x08;

#[derive(Clone, Copy, Debug)]
enum What {
    Click(MouseButton),
    /// ZMK key name and modifier bits.
    Key(&'static str, u8),
    Nothing,
    BelowLayer,
}

#[derive(Debug)]
pub struct Action {
    pub group: &'static str,
    pub name: &'static str,
    /// Shortcut glyphs shown beside the name ("" for none).
    pub keys: &'static str,
    what: What,
}

const fn a(group: &'static str, name: &'static str, keys: &'static str, what: What) -> Action {
    Action {
        group,
        name,
        keys,
        what,
    }
}

pub static ACTIONS: [Action; 27] = [
    a("クリック", "クリック", "", What::Click(MouseButton::Left)),
    a(
        "クリック",
        "右クリック",
        "",
        What::Click(MouseButton::Right),
    ),
    a(
        "クリック",
        "中クリック",
        "",
        What::Click(MouseButton::Middle),
    ),
    a(
        "画面の切り替え",
        "左のデスクトップへ",
        "⌃←",
        What::Key("LEFT_ARROW", CTRL),
    ),
    a(
        "画面の切り替え",
        "右のデスクトップへ",
        "⌃→",
        What::Key("RIGHT_ARROW", CTRL),
    ),
    a(
        "画面の切り替え",
        "すべてのウインドウ",
        "⌃↑",
        What::Key("UP_ARROW", CTRL),
    ),
    a(
        "画面の切り替え",
        "このアプリのウインドウ",
        "⌃↓",
        What::Key("DOWN_ARROW", CTRL),
    ),
    a("ページとタブ", "戻る", "⌘[", What::Key("LEFT_BRACKET", GUI)),
    a(
        "ページとタブ",
        "進む",
        "⌘]",
        What::Key("RIGHT_BRACKET", GUI),
    ),
    a(
        "ページとタブ",
        "前のタブ",
        "⌃⇧⇥",
        What::Key("TAB", CTRL | SHIFT),
    ),
    a("ページとタブ", "次のタブ", "⌃⇥", What::Key("TAB", CTRL)),
    a("ページとタブ", "タブを閉じる", "⌘W", What::Key("W", GUI)),
    a("拡大と編集", "拡大", "⌘=", What::Key("EQUAL", GUI)),
    a("拡大と編集", "縮小", "⌘−", What::Key("MINUS", GUI)),
    a("拡大と編集", "コピー", "⌘C", What::Key("C", GUI)),
    a("拡大と編集", "ペースト", "⌘V", What::Key("V", GUI)),
    a("拡大と編集", "取り消す", "⌘Z", What::Key("Z", GUI)),
    a(
        "音と明るさ",
        "音量を上げる",
        "",
        What::Key("C_VOLUME_UP", 0),
    ),
    a(
        "音と明るさ",
        "音量を下げる",
        "",
        What::Key("C_VOLUME_DOWN", 0),
    ),
    a("音と明るさ", "消音", "", What::Key("C_MUTE", 0)),
    a(
        "音と明るさ",
        "画面を明るく",
        "",
        What::Key("C_BRIGHTNESS_INC", 0),
    ),
    a(
        "音と明るさ",
        "画面を暗く",
        "",
        What::Key("C_BRIGHTNESS_DEC", 0),
    ),
    a("再生", "再生・一時停止", "", What::Key("C_PLAY_PAUSE", 0)),
    a("再生", "次の曲", "", What::Key("C_NEXT", 0)),
    a("再生", "前の曲", "", What::Key("C_PREVIOUS", 0)),
    a("その他", "何もしない", "", What::Nothing),
    a("その他", "下のレイヤーと同じ", "", What::BelowLayer),
];

impl Action {
    pub fn assignment(&self) -> Option<Assignment> {
        Some(match self.what {
            What::Click(button) => Assignment::Special(Behavior::MouseKeyPress(button)),
            What::Key(name, mods) => {
                let usage = HidUsage::from_encoded(keycode_from_name(name)?.to_hid_usage());
                Assignment::Key(HidUsage::from_parts(usage.page(), usage.id(), mods))
            }
            What::Nothing => Assignment::NoKey,
            What::BelowLayer => Assignment::Transparent,
        })
    }

    /// Whether this is "下のレイヤーと同じ", which the lowest layer cannot use.
    pub fn is_below_layer(&self) -> bool {
        matches!(self.what, What::BelowLayer)
    }
}

/// The actions this keyboard can be given.
pub fn available<'a>(catalog: &'a Catalog) -> impl Iterator<Item = &'static Action> + 'a {
    ACTIONS.iter().filter(|a| {
        a.assignment()
            .is_some_and(|x| x.to_binding(catalog).is_ok())
    })
}

pub fn action_of(assignment: &Assignment) -> Option<&'static Action> {
    ACTIONS
        .iter()
        .find(|a| a.assignment().as_ref() == Some(assignment))
}

/// The name of an assignment on the gesture screen: the action's name, else its full summary.
pub fn display_name(assignment: &Assignment, layers: &[(u32, String)]) -> String {
    action_of(assignment).map_or_else(|| assignment.summary(layers), |a| a.name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_action_resolves_and_is_told_apart() {
        for (i, action) in ACTIONS.iter().enumerate() {
            let assignment = action
                .assignment()
                .unwrap_or_else(|| panic!("{} has no key", action.name));
            assert!(
                std::ptr::eq(action_of(&assignment).unwrap(), &ACTIONS[i]),
                "{} is ambiguous",
                action.name
            );
        }
    }
}
