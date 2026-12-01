//! Finding the keyboard over Bluetooth: scan, normalise ids, order the choices.

use zmk_studio_api::transport::{BleDeviceInfo, BleDiscoveryMode, discover_platform_ble_devices};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceChoice {
    /// The id `connect()` accepts (on macOS the plain UUID, without the JSON quotes the discovery returns).
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceState {
    Idle,
    Scanning,
    Found(Vec<DeviceChoice>),
    Failed(String),
}

/// macOS discovery returns the id as a JSON string (`"\"…\""`); everywhere else it is plain.
pub fn normalize_id(raw: &str, macos: bool) -> String {
    if macos && raw.starts_with('"') {
        return serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.to_string());
    }
    raw.to_string()
}

/// Names the user can pick from: de-duplicated by id, "Toucan" first, then by name.
pub fn choices(infos: Vec<BleDeviceInfo>, macos: bool) -> Vec<DeviceChoice> {
    let mut out: Vec<DeviceChoice> = Vec::new();
    for info in infos {
        let id = normalize_id(&info.device_id, macos);
        if out.iter().any(|c| c.id == id) {
            continue;
        }
        let name = info.local_name.filter(|n| !n.is_empty()).unwrap_or_else(|| "（名前なし）".to_string());
        out.push(DeviceChoice { id, name });
    }
    order(&mut out);
    out
}

fn order(list: &mut [DeviceChoice]) {
    list.sort_by_key(|c| (!c.name.to_lowercase().contains("toucan"), c.name.clone()));
}

/// Blocking Bluetooth scan for ZMK Studio devices. Run it off the UI thread.
///
/// `TOUCAN_FAKE_DEVICES="Toucan=id1;Other=id2"` replaces the scan with that list (for screenshots and tests without Bluetooth).
pub fn scan() -> Result<Vec<DeviceChoice>, String> {
    if let Ok(fake) = std::env::var("TOUCAN_FAKE_DEVICES") {
        return Ok(parse_fake(&fake));
    }
    discover_platform_ble_devices(BleDiscoveryMode::Any).map(|infos| choices(infos, cfg!(target_os = "macos"))).map_err(|e| e.to_string())
}

fn parse_fake(text: &str) -> Vec<DeviceChoice> {
    let mut list: Vec<DeviceChoice> = text.split(';').filter_map(|item| item.split_once('=')).map(|(name, id)| DeviceChoice { id: id.trim().to_string(), name: name.trim().to_string() }).collect();
    order(&mut list);
    list
}

/// What to check when nothing is found (shown on the picker screen).
pub const HELP: [&str; 3] = [
    "Mac の「システム設定 › Bluetooth」で Toucan を選んで接続（ペアリング）してください。",
    "「システム設定 › プライバシーとセキュリティ › Bluetooth」で Toucan Studio を許可してください（初回起動時の許可ダイアログで「許可しない」を選んだ場合）。",
    "キーボードの電源が入っていて、Studio が有効なファームであることを確認してから［再検索］を押してください。",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str, name: Option<&str>) -> BleDeviceInfo {
        BleDeviceInfo { device_id: id.into(), local_name: name.map(str::to_string) }
    }

    #[test]
    fn macos_ids_lose_their_json_quotes_and_other_ids_stay() {
        assert_eq!(normalize_id("\"d2c58a84-df1c-ba21-113b-2cbb0c223351\"", true), "d2c58a84-df1c-ba21-113b-2cbb0c223351");
        assert_eq!(normalize_id("d2c58a84", true), "d2c58a84");
        assert_eq!(normalize_id("AA:BB:CC:DD:EE:FF", false), "AA:BB:CC:DD:EE:FF");
        assert_eq!(normalize_id("\"quoted\"", false), "\"quoted\"");
    }

    #[test]
    fn the_fake_device_list_parses() {
        assert_eq!(parse_fake("Other = d-e;Toucan=abc"), vec![DeviceChoice { id: "abc".into(), name: "Toucan".into() }, DeviceChoice { id: "d-e".into(), name: "Other".into() }]);
        assert!(parse_fake("").is_empty());
    }

    #[test]
    fn choices_are_unique_named_and_put_toucan_first() {
        let list = choices(
            vec![info("\"b\"", Some("Zeta Board")), info("\"a\"", Some("Toucan")), info("\"b\"", Some("Zeta Board")), info("\"c\"", None), info("\"d\"", Some("alpha"))],
            true,
        );
        // "Toucan" first, then plain string order (ASCII before the full-width placeholder).
        assert_eq!(list.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["a", "b", "d", "c"]);
        assert_eq!(list[0].name, "Toucan");
        assert_eq!(list.iter().find(|c| c.id == "c").unwrap().name, "（名前なし）");
    }
}
