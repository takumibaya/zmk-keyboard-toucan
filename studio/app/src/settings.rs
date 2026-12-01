//! App settings (the last connected keyboard) and the simple log file. Pure functions take explicit paths so they can
//! be tested; the `default_*` functions pick the per-OS location.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// `~/Library/Application Support/Toucan Studio` on macOS, `$XDG_DATA_HOME/toucan-studio` elsewhere.
pub fn support_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Toucan Studio")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("toucan-studio")
    }
}

/// Where settings.json lives (`TOUCAN_SETTINGS_DIR` overrides).
pub fn settings_dir() -> PathBuf {
    std::env::var_os("TOUCAN_SETTINGS_DIR").map(PathBuf::from).unwrap_or_else(support_dir)
}

/// `~/Library/Logs/Toucan Studio` on macOS, `$XDG_STATE_HOME/toucan-studio` elsewhere (`TOUCAN_LOG_DIR` overrides).
pub fn log_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TOUCAN_LOG_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(target_os = "macos") {
        home().join("Library/Logs/Toucan Studio")
    } else {
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("toucan-studio")
    }
}

// ---------------------------------------------------------------- settings.json

pub const SETTINGS_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// The keyboard to connect to at the next start.
    pub device_id: Option<String>,
    pub device_name: Option<String>,
}

impl Settings {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&json!({ "version": SETTINGS_VERSION, "device_id": self.device_id, "device_name": self.device_name })).expect("settings are serializable")
    }

    /// Unknown versions and broken files are an error (the caller falls back to defaults and logs it).
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("settings.json を読めません: {e}"))?;
        match v.get("version").and_then(Value::as_u64) {
            Some(n) if n == SETTINGS_VERSION as u64 => {}
            other => return Err(format!("未対応の設定ファイルの版です: {other:?}")),
        }
        let text_of = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        Ok(Self { device_id: text_of("device_id"), device_name: text_of("device_name") })
    }
}

pub fn load(dir: &Path) -> Result<Settings, String> {
    match std::fs::read_to_string(dir.join("settings.json")) {
        Ok(text) => Settings::from_json(&text),
        // No file yet is the normal first run.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("settings.json を読めません: {e}")),
    }
}

pub fn save(dir: &Path, settings: &Settings) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("設定の保存先を作れません: {e}"))?;
    std::fs::write(dir.join("settings.json"), settings.to_json()).map_err(|e| format!("設定を保存できません: {e}"))
}

// ---------------------------------------------------------------- log

const LOG_FILE: &str = "toucan-studio.log";
/// The log is moved aside to `.1` (replacing an older one) once it grows past this.
const LOG_LIMIT: u64 = 512 * 1024;

pub fn format_line(timestamp: &str, message: &str) -> String {
    format!("{timestamp} {}\n", message.replace('\n', " / "))
}

/// Appends one line, rotating the file when it is large. Logging never fails the app.
pub fn append_to(dir: &Path, timestamp: &str, message: &str) {
    use std::io::Write;
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let path = dir.join(LOG_FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
        _ = std::fs::rename(&path, dir.join(format!("{LOG_FILE}.1")));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        _ = file.write_all(format_line(timestamp, message).as_bytes());
    }
}

/// Writes to the log file (and stderr, which is only visible when started from a terminal).
pub fn log(message: &str) {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    eprintln!("{now} {message}");
    append_to(&log_dir(), &now, message);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("toucan-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn settings_round_trip_through_a_file() {
        let dir = temp("settings");
        assert_eq!(load(&dir).unwrap(), Settings::default(), "no file is a normal first run");
        let s = Settings { device_id: Some("d2c58a84-df1c-ba21-113b-2cbb0c223351".into()), device_name: Some("Toucan".into()) };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir).unwrap(), s);
        assert!(s.to_json().contains("\"version\": 1"));
        // A cleared choice is stored as null and reads back as none.
        save(&dir, &Settings::default()).unwrap();
        assert_eq!(load(&dir).unwrap(), Settings::default());
        _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_or_future_settings_are_errors_not_panics() {
        assert!(Settings::from_json("{").is_err());
        assert!(Settings::from_json("{}").is_err());
        assert!(Settings::from_json("{\"version\": 9}").unwrap_err().contains("未対応"));
        assert_eq!(Settings::from_json("{\"version\":1,\"device_id\":\"\"}").unwrap(), Settings::default());
    }

    #[test]
    fn log_lines_are_single_lines_and_the_file_rotates() {
        assert_eq!(format_line("2026-11-25 10:00:00", "a\nb"), "2026-11-25 10:00:00 a / b\n");
        let dir = temp("log");
        append_to(&dir, "t1", "接続しました");
        append_to(&dir, "t2", "失敗");
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "t1 接続しました\nt2 失敗\n");
        std::fs::write(dir.join(LOG_FILE), vec![b'x'; (LOG_LIMIT + 1) as usize]).unwrap();
        append_to(&dir, "t3", "新しい");
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "t3 新しい\n");
        assert_eq!(std::fs::metadata(dir.join(format!("{LOG_FILE}.1"))).unwrap().len(), LOG_LIMIT + 1);
        _ = std::fs::remove_dir_all(&dir);
    }
}
