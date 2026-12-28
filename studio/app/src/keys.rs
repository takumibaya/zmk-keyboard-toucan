//! Key catalog, captions and search. Pure functions only (no GPUI, no device I/O).

use std::collections::HashMap;
use std::sync::LazyLock;
use zmk_studio_api::{HidUsage, Keycode, HID_USAGE_KEYBOARD};

pub const HID_USAGE_CONSUMER: u16 = 0x0C;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Letter,
    Digit,
    Symbol,
    Edit,
    Modifier,
    Function,
    Media,
    Japanese,
    Keypad,
    Other,
}

impl Category {
    /// Filter chips in the order the design lists them (すべて is `None` in the UI).
    pub const FILTERS: [(Category, &'static str); 10] = [
        (Category::Letter, "文字"),
        (Category::Digit, "数字"),
        (Category::Symbol, "記号"),
        (Category::Edit, "編集・移動"),
        (Category::Modifier, "修飾"),
        (Category::Function, "ファンクション"),
        (Category::Media, "メディア・明るさ"),
        (Category::Japanese, "日本語入力"),
        (Category::Keypad, "テンキー"),
        (Category::Other, "その他"),
    ];
}

#[derive(Clone, Debug)]
pub struct KeyEntry {
    pub usage: HidUsage,
    /// Short keycap text.
    pub cap: String,
    /// Japanese display name.
    pub ja: String,
    /// ZMK name (as reported by the API crate).
    pub zmk: String,
    pub category: Category,
}

/// Modifier toggles in macOS order ⌃⌥⇧⌘: (left bit, glyph, English name).
pub const MODIFIERS: [(u8, &str, &str); 4] = [
    (0x01, "⌃", "Control"),
    (0x04, "⌥", "Option"),
    (0x02, "⇧", "Shift"),
    (0x08, "⌘", "Command"),
];

/// Moves left-hand modifier bits to their right-hand counterparts.
pub fn to_right(mask: u8) -> u8 {
    (mask & 0x0F) << 4
}

/// Glyphs for a modifier mask in ⌃⌥⇧⌘ order; right-hand modifiers get a leading 右.
pub fn mods_glyphs(mask: u8) -> String {
    let right_only = mask & 0xF0 != 0 && mask & 0x0F == 0;
    let mut out = String::new();
    if right_only {
        out.push('右');
    }
    for (bit, glyph, _) in MODIFIERS {
        let (left, right) = (mask & bit != 0, mask & (bit << 4) != 0);
        if left || (right && right_only) || (left && right) {
            out.push_str(glyph);
        } else if right {
            out.push('右');
            out.push_str(glyph);
        }
    }
    out
}

/// "Control + 右 Shift" style names in ⌃⌥⇧⌘ order.
pub fn mods_names(mask: u8) -> String {
    let mut names = Vec::new();
    for (bit, _, name) in MODIFIERS {
        if mask & bit != 0 {
            names.push(name.to_string());
        }
        if mask & (bit << 4) != 0 {
            names.push(format!("右 {name}"));
        }
    }
    names.join(" + ")
}

fn modifier_key_name(id: u16) -> String {
    let (_, _, name) = MODIFIERS
        .iter()
        .copied()
        .find(|(bit, _, _)| *bit == 1 << ((id - 0xE0) % 4))
        .unwrap();
    if id >= 0xE4 {
        format!("右 {name}")
    } else {
        format!("左 {name}")
    }
}

const SHIFTED: [(u16, &str, &str); 21] = [
    (0x1E, "!", "感嘆符"),
    (0x1F, "@", "アットマーク"),
    (0x20, "#", "シャープ"),
    (0x21, "$", "ドル記号"),
    (0x22, "%", "パーセント"),
    (0x23, "^", "キャレット"),
    (0x24, "&", "アンパサンド"),
    (0x25, "*", "アスタリスク"),
    (0x26, "(", "左丸括弧"),
    (0x27, ")", "右丸括弧"),
    (0x2D, "_", "アンダースコア"),
    (0x2E, "+", "プラス"),
    (0x2F, "{", "左波括弧"),
    (0x30, "}", "右波括弧"),
    (0x31, "|", "パイプ"),
    (0x33, ":", "コロン"),
    (0x34, "\"", "ダブルクォート"),
    (0x35, "~", "チルダ"),
    (0x36, "<", "小なり"),
    (0x37, ">", "大なり"),
    (0x38, "?", "クエスチョン"),
];

/// A keyboard-page key that is exactly Shift + a base key and has its own symbol (`$` = Shift+4).
fn shifted_symbol(usage: HidUsage) -> Option<(&'static str, &'static str)> {
    if usage.page() != HID_USAGE_KEYBOARD || usage.modifiers() != 0x02 {
        return None;
    }
    SHIFTED
        .iter()
        .find(|(id, _, _)| *id == usage.id())
        .map(|(_, sym, ja)| (*sym, *ja))
}

fn base_cap(usage: HidUsage) -> String {
    let id = usage.id();
    if usage.page() == HID_USAGE_CONSUMER {
        return match id {
            0x6F => "☀+",
            0x70 => "☀−",
            0xE9 => "Vol+",
            0xEA => "Vol−",
            0xE2 => "Mute",
            0xCD => "⏯",
            0xB5 => "⏭",
            0xB6 => "⏮",
            0xB7 => "⏹",
            0xB8 => "⏏",
            0xB3 => "⏩",
            0xB4 => "⏪",
            0x29D => "🌐",
            _ => return short_name(usage),
        }
        .into();
    }
    if usage.page() != HID_USAGE_KEYBOARD {
        return short_name(usage);
    }
    match id {
        0x04..=0x1D => ((b'A' + (id - 4) as u8) as char).to_string(),
        0x1E..=0x26 => ((b'1' + (id - 0x1E) as u8) as char).to_string(),
        0x27 => "0".into(),
        0x28 => "↩".into(),
        0x29 => "esc".into(),
        0x2A => "⌫".into(),
        0x2B => "⇥".into(),
        0x2C => "space".into(),
        0x2D => "-".into(),
        0x2E => "=".into(),
        0x2F => "[".into(),
        0x30 => "]".into(),
        0x31 => "\\".into(),
        0x32 | 0x64 => "#".into(),
        0x33 => ";".into(),
        0x34 => "'".into(),
        0x35 => "`".into(),
        0x36 => ",".into(),
        0x37 => ".".into(),
        0x38 => "/".into(),
        0x39 => "⇪".into(),
        0x3A..=0x45 => format!("F{}", id - 0x39),
        0x68..=0x73 => format!("F{}", id - 0x68 + 13),
        0x46 => "PrtSc".into(),
        0x47 => "ScrLk".into(),
        0x48 => "Pause".into(),
        0x49 => "Ins".into(),
        0x4A => "↖".into(),
        0x4B => "⇞".into(),
        0x4C => "⌦".into(),
        0x4D => "↘".into(),
        0x4E => "⇟".into(),
        0x4F => "→".into(),
        0x50 => "←".into(),
        0x51 => "↓".into(),
        0x52 => "↑".into(),
        0x53 => "NumLk".into(),
        0x54 => "KP/".into(),
        0x55 => "KP*".into(),
        0x56 => "KP-".into(),
        0x57 => "KP+".into(),
        0x58 => "KP↩".into(),
        0x59..=0x61 => format!("KP{}", id - 0x58),
        0x62 => "KP0".into(),
        0x63 => "KP.".into(),
        0x65 => "App".into(),
        0x7F => "Mute".into(),
        0x80 => "Vol+".into(),
        0x81 => "Vol−".into(),
        0x87 => "ろ".into(),
        0x89 => "¥".into(),
        0x8A => "変換".into(),
        0x8B => "無変換".into(),
        0x90 => "かな".into(),
        0x91 => "英数".into(),
        0xE0..=0xE7 => {
            let glyph = MODIFIERS
                .iter()
                .find(|(bit, _, _)| *bit == 1 << ((id - 0xE0) % 4))
                .unwrap()
                .1;
            if id >= 0xE4 {
                format!("右{glyph}")
            } else {
                glyph.to_string()
            }
        }
        _ => short_name(usage),
    }
}

fn short_name(usage: HidUsage) -> String {
    match usage.known_base_keycode() {
        Some(code) => code.to_name().to_string(),
        None => format!("0x{:X}", usage.id()),
    }
}

/// Short keycap text for a key usage including modifiers, e.g. `⌃⌥R`, `$`, `右⌘`.
pub fn key_cap(usage: HidUsage) -> String {
    if let Some((symbol, _)) = shifted_symbol(usage) {
        return symbol.into();
    }
    let mods = usage.modifiers();
    if mods == 0 {
        return base_cap(usage);
    }
    let base = if usage.id() == 0 {
        String::new()
    } else {
        base_cap(usage.base())
    };
    format!("{}{}", mods_glyphs(mods), base)
}

fn digit_ja(id: u16) -> String {
    let digit = if id == 0x27 { 0 } else { id - 0x1E + 1 };
    let symbol = SHIFTED
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, s, _)| *s)
        .unwrap_or("");
    format!("{digit} と {symbol}")
}

fn base_ja(usage: HidUsage) -> String {
    let id = usage.id();
    if usage.page() == HID_USAGE_CONSUMER {
        return match id {
            0x6F => "明るさ +",
            0x70 => "明るさ −",
            0xE9 => "音量 +",
            0xEA => "音量 −",
            0xE2 => "ミュート",
            0xCD => "再生 / 一時停止",
            0xB5 => "次の曲",
            0xB6 => "前の曲",
            0xB7 => "停止",
            0xB8 => "取り出し",
            0x29D => "Globe（地球儀キー）",
            _ => return short_name(usage),
        }
        .into();
    }
    if usage.page() != HID_USAGE_KEYBOARD {
        return short_name(usage);
    }
    match id {
        0x04..=0x1D => ((b'A' + (id - 4) as u8) as char).to_string(),
        0x1E..=0x27 => digit_ja(id),
        0x28 => "Enter（Return）".into(),
        0x29 => "Escape".into(),
        0x2A => "Backspace（後退）".into(),
        0x2B => "Tab".into(),
        0x2C => "Space".into(),
        0x2D => "ハイフン -".into(),
        0x2E => "イコール =".into(),
        0x2F => "左角括弧 [".into(),
        0x30 => "右角括弧 ]".into(),
        0x31 => "バックスラッシュ \\".into(),
        0x32 | 0x64 => "非US # / \\".into(),
        0x33 => "セミコロン ;".into(),
        0x34 => "アポストロフィ '".into(),
        0x35 => "グレイヴ `".into(),
        0x36 => "カンマ ,".into(),
        0x37 => "ピリオド .".into(),
        0x38 => "スラッシュ /".into(),
        0x39 => "Caps Lock".into(),
        0x3A..=0x45 => format!("ファンクション {}", id - 0x39),
        0x68..=0x73 => format!("ファンクション {}", id - 0x68 + 13),
        0x46 => "Print Screen".into(),
        0x47 => "Scroll Lock".into(),
        0x48 => "Pause".into(),
        0x49 => "Insert".into(),
        0x4A => "Home".into(),
        0x4B => "Page Up".into(),
        0x4C => "Delete（前方削除）".into(),
        0x4D => "End".into(),
        0x4E => "Page Down".into(),
        0x4F => "右矢印".into(),
        0x50 => "左矢印".into(),
        0x51 => "下矢印".into(),
        0x52 => "上矢印".into(),
        0x53 => "テンキー Num Lock".into(),
        0x54 => "テンキー /".into(),
        0x55 => "テンキー *".into(),
        0x56 => "テンキー -".into(),
        0x57 => "テンキー +".into(),
        0x58 => "テンキー Enter".into(),
        0x59..=0x61 => format!("テンキー {}", id - 0x58),
        0x62 => "テンキー 0".into(),
        0x63 => "テンキー .".into(),
        0x65 => "アプリケーション（メニュー）".into(),
        0x7A => "元に戻す（Undo）".into(),
        0x7B => "カット".into(),
        0x7C => "コピー".into(),
        0x7D => "ペースト".into(),
        0x7F => "ミュート".into(),
        0x80 => "音量 +".into(),
        0x81 => "音量 −".into(),
        0x87 => "ろ（JIS の _）".into(),
        0x89 => "¥（円記号）".into(),
        0x8A => "変換".into(),
        0x8B => "無変換".into(),
        0x90 => "かな（LANG1）".into(),
        0x91 => "英数（LANG2）".into(),
        0xE0..=0xE7 => modifier_key_name(id),
        _ => short_name(usage),
    }
}

/// Full name for the inspector and tooltips: `Shift + Command + 4`, `左 Option`, `A`.
pub fn key_name(usage: HidUsage) -> String {
    if let Some((_, ja)) = shifted_symbol(usage) {
        return format!("{ja}（⇧{}）", base_cap(usage.base()));
    }
    let mods = usage.modifiers();
    if mods == 0 {
        return base_ja(usage);
    }
    if usage.id() == 0 {
        return mods_names(mods);
    }
    format!("{} + {}", mods_names(mods), base_ja(usage.base()))
}

/// The English name of a modifier key ("Left Command"), which search accepts beside the shown one.
fn english_name(usage: HidUsage) -> String {
    if usage.page() == HID_USAGE_KEYBOARD && (0xE0..=0xE7).contains(&usage.id()) {
        modifier_key_name(usage.id()).replace('左', "Left").replace('右', "Right")
    } else {
        String::new()
    }
}

fn category_of(usage: HidUsage) -> Category {
    let id = usage.id();
    if shifted_symbol(usage).is_some() {
        return Category::Symbol;
    }
    if usage.page() == HID_USAGE_CONSUMER {
        return match id {
            0x29D => Category::Japanese,
            0xB0..=0xBC | 0xCD | 0xE2 | 0xE9 | 0xEA | 0x6F | 0x70 | 0x72..=0x75 => Category::Media,
            _ => Category::Other,
        };
    }
    if usage.page() != HID_USAGE_KEYBOARD {
        return Category::Other;
    }
    match id {
        0x04..=0x1D => Category::Letter,
        0x1E..=0x27 => Category::Digit,
        0x2D..=0x38 | 0x64 => Category::Symbol,
        0x28..=0x2C | 0x39 | 0x46..=0x52 | 0x65 | 0x7A..=0x7D => Category::Edit,
        0xE0..=0xE7 => Category::Modifier,
        0x3A..=0x45 | 0x68..=0x73 => Category::Function,
        0x53..=0x63 | 0x67 | 0x85 | 0xB6 | 0xB7 | 0xD8 => Category::Keypad,
        0x7F..=0x81 | 0xE8..=0xEF => Category::Media,
        0x87..=0x98 => Category::Japanese,
        _ => Category::Other,
    }
}

pub fn entry(usage: HidUsage) -> KeyEntry {
    KeyEntry {
        usage,
        cap: key_cap(usage),
        ja: match shifted_symbol(usage) {
            Some((_, ja)) => format!("{ja}（⇧{}）", base_cap(usage.base())),
            None => base_ja(usage),
        },
        zmk: usage.known_keycode().map(|code| format!("{code:?}")).unwrap_or_else(|| usage.to_string()),
        category: category_of(usage),
    }
}

static IDENTS: LazyLock<HashMap<String, Keycode>> = LazyLock::new(|| {
    Keycode::all_keyboard().iter().chain(Keycode::all_consumer()).map(|code| (format!("{code:?}"), *code)).collect()
});

/// Resolves ZMK names as written in keymaps (`NUMBER_4`, `LEFT_ALT`) and the API's short aliases (`N4`, `ENTER`).
pub fn keycode_from_name(name: &str) -> Option<Keycode> {
    IDENTS.get(name).copied().or_else(|| Keycode::from_name(name))
}

static CATALOG: LazyLock<Vec<KeyEntry>> = LazyLock::new(|| {
    Keycode::all_keyboard()
        .iter()
        .chain(Keycode::all_consumer())
        .map(|code| HidUsage::from_encoded(code.to_hid_usage()))
        .filter(|usage| usage.modifiers() == 0 || shifted_symbol(*usage).is_some())
        .map(entry)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|e| ((e.category as u8, e.usage.page(), e.usage.id(), e.usage.modifiers()), e))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect()
});

/// Every key the picker can offer: all keyboard and consumer keycodes the API knows.
pub fn catalog() -> &'static [KeyEntry] {
    &CATALOG
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Filters the catalog by category and a free-text query (display name, Japanese name, ZMK name, alias).
pub fn search(query: &str, category: Option<Category>) -> Vec<&'static KeyEntry> {
    let query = query.trim();
    let needle = normalize(query);
    let alias = (!query.is_empty())
        .then(|| keycode_from_name(&query.to_ascii_uppercase()).map(|c| HidUsage::from_encoded(c.to_hid_usage())))
        .flatten();
    let exact = |entry: &KeyEntry| !needle.is_empty() && (Some(entry.usage) == alias || normalize(&entry.zmk) == needle || normalize(&entry.cap) == needle);
    let mut hits: Vec<_> = catalog()
        .iter()
        // "すべて" leaves the rarely used rest to "その他"; a search still finds it.
        .filter(|entry| category.map_or(!needle.is_empty() || entry.category != Category::Other, |c| entry.category == c))
        .filter(|entry| needle.is_empty() || exact(entry) || normalize(&entry.ja).contains(&needle) || normalize(&entry.zmk).contains(&needle) || normalize(&english_name(entry.usage)).contains(&needle))
        .collect();
    // Exact name/alias hits first so ⏎ picks what was typed.
    hits.sort_by_key(|entry| !exact(entry));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use zmk_studio_api::{MOD_LALT, MOD_LCTL, MOD_LGUI, MOD_LSFT, MOD_RGUI, MOD_RSFT};

    fn kc(code: Keycode) -> HidUsage {
        HidUsage::from(code)
    }

    #[test]
    fn ctrl_option_r_is_written_in_macos_order() {
        let usage = HidUsage::from_parts(HID_USAGE_KEYBOARD, 0x15, MOD_LCTL | MOD_LALT);
        assert_eq!(key_cap(usage), "⌃⌥R");
        assert_eq!(key_name(usage), "Control + Option + R");
        // Order does not depend on how the bits were combined.
        let usage = HidUsage::from_parts(
            HID_USAGE_KEYBOARD,
            0x15,
            MOD_LGUI | MOD_LSFT | MOD_LCTL | MOD_LALT,
        );
        assert_eq!(key_cap(usage), "⌃⌥⇧⌘R");
    }

    #[test]
    fn shortcut_with_digit_and_right_modifiers() {
        assert_eq!(
            key_cap(HidUsage::from_parts(7, 0x21, MOD_LGUI | MOD_LSFT)),
            "⇧⌘4"
        );
        assert_eq!(key_cap(HidUsage::from_parts(7, 0x21, MOD_RGUI)), "右⌘4");
        assert_eq!(
            key_cap(HidUsage::from_parts(7, 0x21, MOD_RGUI | MOD_RSFT)),
            "右⇧⌘4"
        );
        assert_eq!(
            key_cap(HidUsage::from_parts(7, 0x21, MOD_LCTL | MOD_RGUI)),
            "⌃右⌘4"
        );
    }

    #[test]
    fn modifier_keys_and_names() {
        assert_eq!(key_cap(kc(Keycode::LEFT_ALT)), "⌥");
        assert_eq!(key_cap(kc(Keycode::RIGHT_COMMAND)), "右⌘");
        assert_eq!(key_name(kc(Keycode::LEFT_ALT)), "左 Option");
        assert_eq!(key_name(kc(Keycode::RIGHT_COMMAND)), "右 Command");
        // The English names still find them.
        for (query, code) in [("Left Command", Keycode::LEFT_COMMAND), ("right shift", Keycode::RIGHT_SHIFT)] {
            assert!(search(query, None).iter().any(|e| e.usage == kc(code)), "{query}");
        }
        assert_eq!(mods_glyphs(to_right(0x0F)), "右⌃⌥⇧⌘");
    }

    #[test]
    fn named_keys_follow_the_caption_rules() {
        assert_eq!(key_cap(kc(Keycode::A)), "A");
        assert_eq!(key_cap(kc(Keycode::NUMBER_4)), "4");
        assert_eq!(key_cap(kc(Keycode::BACKSPACE)), "⌫");
        assert_eq!(key_cap(kc(Keycode::SPACE)), "space");
        assert_eq!(key_cap(kc(Keycode::RETURN)), "↩");
        assert_eq!(key_cap(kc(Keycode::F12)), "F12");
        assert_eq!(key_cap(kc(Keycode::C_AC_NEXT_KEYBOARD_LAYOUT_SELECT)), "🌐");
        assert_eq!(key_cap(kc(Keycode::LANG_HANJA)), "英数");
        assert_eq!(key_cap(kc(Keycode::DOLLAR)), "$");
        assert_eq!(key_cap(kc(Keycode::C_BRIGHTNESS_INC)), "☀+");
    }

    #[test]
    fn palette_filter_combines_category_and_query() {
        let digits = search("", Some(Category::Digit));
        assert_eq!(digits.len(), 10);
        let only_4 = search("4", Some(Category::Digit));
        assert_eq!(only_4.len(), 1);
        assert_eq!(only_4[0].cap, "4");
        assert!(search("zzzz", None).is_empty());
        assert!(search("f1", Some(Category::Function)).iter().all(|e| e.category == Category::Function));
    }

    #[test]
    fn search_matches_names_aliases_and_categories() {
        let hits = search("4", None);
        let names: Vec<_> = hits.iter().map(|e| e.ja.as_str()).collect();
        assert!(names.contains(&"4 と $"));
        assert!(names.contains(&"ファンクション 4"));
        assert!(names.contains(&"テンキー 4"));
        assert!(hits.iter().any(|e| e.usage == kc(Keycode::DOLLAR)));
        assert_eq!(search("enter", None)[0].usage, kc(Keycode::RETURN));
        assert!(search("かな", None)
            .iter()
            .any(|e| e.usage == kc(Keycode::LANG_HANGEUL)));
        assert!(search("", Some(Category::Digit)).len() == 10);
        assert!(search("", Some(Category::Modifier)).len() == 8);
        // ZMK alias that is not the canonical name.
        assert_eq!(search("RET", None)[0].usage, kc(Keycode::RETURN));
    }
}
