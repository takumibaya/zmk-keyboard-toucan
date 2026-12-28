//! Presets: the whole keymap saved under a name and loaded back as drafts.
//!
//! behavior ids are assigned at run time and can change with the firmware, so a preset stores each
//! assignment as the behavior's display name (plus its role) and params; layer parameters are stored by
//! name and order, never by id. Loading resolves them against the connected keyboard's catalog.

use crate::model::{Catalog, DraftEdit, Drafts};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use zmk_studio_api::proto::zmk::keymap::BehaviorBinding;
use zmk_studio_api::{typed_params, BehaviorParam};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq)]
pub enum PParam {
    Raw(u32),
    Layer { name: String, index: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PKey {
    pub behavior: String,
    pub role: Option<String>,
    pub p1: PParam,
    pub p2: PParam,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PLayer {
    pub name: String,
    pub keys: Vec<PKey>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub saved_at: String,
    pub layout_name: String,
    pub key_count: usize,
    pub layers: Vec<PLayer>,
}

// ---------------------------------------------------------------- capture

fn encode_param(param: BehaviorParam, raw: u32, layers: &[(u32, String)]) -> PParam {
    match param {
        BehaviorParam::LayerId(id) => match layers.iter().position(|(lid, _)| *lid == id) {
            Some(index) => PParam::Layer {
                name: layers[index].1.clone(),
                index,
            },
            None => PParam::Raw(raw),
        },
        _ => PParam::Raw(raw),
    }
}

/// `keymap`: bindings per layer, in layer order (device values with or without drafts applied by the caller).
/// `key_count`: physical keys of the connected layout (42 on the Toucan). Protocol 5 layers may carry more
/// bindings than physical keys (the gesture action slots after them); presets keep covering the physical
/// keys only, because the v1 format stores each layer as a positional array with no explicit positions.
pub fn capture(
    name: &str,
    saved_at: &str,
    layout_name: &str,
    catalog: &Catalog,
    layers: &[(u32, String)],
    keymap: &[Vec<BehaviorBinding>],
    key_count: usize,
) -> Preset {
    let key = |b: &BehaviorBinding| match catalog.get(b.behavior_id) {
        Some(info) => {
            let (a, c) = typed_params(&info.metadata, b.param1, b.param2);
            PKey {
                behavior: info.name.clone(),
                role: info.role.map(|r| r.label().to_string()),
                p1: encode_param(a, b.param1, layers),
                p2: encode_param(c, b.param2, layers),
            }
        }
        None => PKey {
            behavior: format!("#{}", b.behavior_id),
            role: None,
            p1: PParam::Raw(b.param1),
            p2: PParam::Raw(b.param2),
        },
    };
    Preset {
        name: name.to_string(),
        saved_at: saved_at.to_string(),
        layout_name: layout_name.to_string(),
        key_count,
        layers: layers
            .iter()
            .zip(keymap)
            .map(|((_, lname), keys)| PLayer {
                name: lname.clone(),
                keys: keys.iter().take(key_count).map(key).collect(),
            })
            .collect(),
    }
}

// ---------------------------------------------------------------- JSON

fn param_json(p: &PParam) -> Value {
    match p {
        PParam::Raw(v) => json!(v),
        PParam::Layer { name, index } => json!({ "layer": name, "index": index }),
    }
}

fn param_from(v: &Value) -> Result<PParam, String> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n)
            .map(PParam::Raw)
            .map_err(|_| "param が範囲外です".to_string());
    }
    let name = v
        .get("layer")
        .and_then(Value::as_str)
        .ok_or("param の形式が不正です")?;
    let index = v
        .get("index")
        .and_then(Value::as_u64)
        .ok_or("layer の index がありません")? as usize;
    Ok(PParam::Layer {
        name: name.to_string(),
        index,
    })
}

impl Preset {
    pub fn to_json(&self) -> String {
        let layers: Vec<Value> = self
            .layers
            .iter()
            .map(|l| {
                let keys: Vec<Value> = l
                    .keys
                    .iter()
                    .map(|k| json!({ "behavior": k.behavior, "role": k.role, "p1": param_json(&k.p1), "p2": param_json(&k.p2) }))
                    .collect();
                json!({ "name": l.name, "keys": keys })
            })
            .collect();
        serde_json::to_string_pretty(&json!({
            "version": VERSION,
            "name": self.name,
            "saved_at": self.saved_at,
            "layout": { "name": self.layout_name, "key_count": self.key_count },
            "layers": layers,
        }))
        .expect("preset is serializable")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("JSON を読めません: {e}"))?;
        let version = v
            .get("version")
            .and_then(Value::as_u64)
            .ok_or("version がありません")?;
        if version != VERSION as u64 {
            return Err(format!(
                "未対応の形式バージョンです（{version}。このアプリは {VERSION}）"
            ));
        }
        let text_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let layout = v.get("layout").ok_or("layout がありません")?;
        let mut layers = Vec::new();
        for l in v
            .get("layers")
            .and_then(Value::as_array)
            .ok_or("layers がありません")?
        {
            let mut keys = Vec::new();
            for k in l
                .get("keys")
                .and_then(Value::as_array)
                .ok_or("keys がありません")?
            {
                keys.push(PKey {
                    behavior: text_of(k, "behavior").ok_or("behavior がありません")?,
                    role: text_of(k, "role"),
                    p1: param_from(k.get("p1").ok_or("p1 がありません")?)?,
                    p2: param_from(k.get("p2").ok_or("p2 がありません")?)?,
                });
            }
            layers.push(PLayer {
                name: text_of(l, "name").ok_or("レイヤー名がありません")?,
                keys,
            });
        }
        Ok(Self {
            name: text_of(&v, "name").ok_or("name がありません")?,
            saved_at: text_of(&v, "saved_at").unwrap_or_default(),
            layout_name: text_of(layout, "name").unwrap_or_default(),
            key_count: layout
                .get("key_count")
                .and_then(Value::as_u64)
                .ok_or("key_count がありません")? as usize,
            layers,
        })
    }
}

// ---------------------------------------------------------------- resolve and plan

fn resolve_param(p: &PParam, layers: &[(u32, String)]) -> Result<u32, String> {
    match p {
        PParam::Raw(v) => Ok(*v),
        PParam::Layer { name, index } => layers
            .iter()
            .find(|(_, n)| n == name)
            .or_else(|| layers.get(*index))
            .map(|(id, _)| *id)
            .ok_or_else(|| format!("レイヤー「{name}」が見つかりません")),
    }
}

/// Resolves a stored assignment against the connected keyboard's behavior catalog.
pub fn resolve_key(
    key: &PKey,
    catalog: &Catalog,
    layers: &[(u32, String)],
) -> Result<BehaviorBinding, String> {
    let info = catalog
        .behaviors
        .iter()
        .find(|b| b.name == key.behavior)
        .or_else(|| {
            key.role.as_ref().and_then(|r| {
                catalog
                    .behaviors
                    .iter()
                    .find(|b| b.role.is_some_and(|br| br.label() == r))
            })
        })
        .ok_or_else(|| format!("動作「{}」がこのキーボードにありません", key.behavior))?;
    Ok(BehaviorBinding {
        behavior_id: info.id,
        param1: resolve_param(&key.p1, layers)?,
        param2: resolve_param(&key.p2, layers)?,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    KeyCountMismatch {
        preset: usize,
        current: usize,
    },
    LayerMissing {
        name: String,
    },
    LayerRenamed {
        index: usize,
        preset: String,
        current: String,
    },
    LayerKeyCount {
        name: String,
        preset: usize,
        current: usize,
    },
    Unresolved {
        layer: String,
        position: usize,
        reason: String,
    },
}

impl Warning {
    pub fn text(&self) -> String {
        match self {
            Self::KeyCountMismatch { preset, current } => format!("キー数が一致しません（プリセット {preset} / このキーボード {current}）。読み込めません"),
            Self::LayerMissing { name } => format!("レイヤー「{name}」はこのキーボードにないため飛ばします"),
            Self::LayerRenamed { index, preset, current } => format!("レイヤー {index} の名前が違います（{preset} → {current}）。並び順で読み込みます"),
            Self::LayerKeyCount { name, preset, current } => format!("レイヤー「{name}」のキー数が一致しません（{preset} / {current}）。飛ばします"),
            Self::Unresolved { layer, position, reason } => format!("{layer} のキー {}: {reason}。飛ばします", position + 1),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadPlan {
    /// Every key that resolved, as an edit for the current keyboard (equal-to-device ones included).
    pub targets: Vec<DraftEdit>,
    pub warnings: Vec<Warning>,
}

pub fn plan_load(
    preset: &Preset,
    catalog: &Catalog,
    layers: &[(u32, String)],
    key_count: usize,
) -> LoadPlan {
    let mut plan = LoadPlan::default();
    if preset.key_count != key_count {
        plan.warnings.push(Warning::KeyCountMismatch {
            preset: preset.key_count,
            current: key_count,
        });
        return plan;
    }
    for (i, layer) in preset.layers.iter().enumerate() {
        let Some((layer_id, current_name)) = layers.get(i) else {
            plan.warnings.push(Warning::LayerMissing {
                name: layer.name.clone(),
            });
            continue;
        };
        if &layer.name != current_name {
            plan.warnings.push(Warning::LayerRenamed {
                index: i,
                preset: layer.name.clone(),
                current: current_name.clone(),
            });
        }
        if layer.keys.len() != key_count {
            plan.warnings.push(Warning::LayerKeyCount {
                name: layer.name.clone(),
                preset: layer.keys.len(),
                current: key_count,
            });
            continue;
        }
        for (position, key) in layer.keys.iter().enumerate() {
            match resolve_key(key, catalog, layers) {
                Ok(binding) => plan.targets.push(DraftEdit {
                    layer_id: *layer_id,
                    position,
                    binding,
                }),
                Err(reason) => plan.warnings.push(Warning::Unresolved {
                    layer: layer.name.clone(),
                    position,
                    reason,
                }),
            }
        }
    }
    plan
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadMode {
    /// Existing drafts are dropped first.
    Replace,
    /// Existing drafts stay; the preset overrides the keys it covers.
    Merge,
}

/// Turns the plan into drafts: only keys that differ from the keyboard's current value end up staged.
/// Replace starts from no drafts; Merge keeps existing drafts except on keys where the preset differs from the keyboard.
/// Returns how many of the preset's keys are now drafts.
pub fn apply_plan(
    drafts: &mut Drafts,
    plan: &LoadPlan,
    device: impl Fn(u32, usize) -> Option<BehaviorBinding>,
    mode: LoadMode,
) -> usize {
    if mode == LoadMode::Replace {
        drafts.clear();
    }
    for t in &plan.targets {
        let on_device = device(t.layer_id, t.position);
        // Merge only adds what differs from the keyboard, so drafts on keys the preset leaves alone survive.
        if mode == LoadMode::Replace || on_device != Some(t.binding) {
            drafts.stage(t.layer_id, t.position, t.binding, on_device);
        }
    }
    plan.targets
        .iter()
        .filter(|t| drafts.get(t.layer_id, t.position) == Some(t.binding))
        .count()
}

// ---------------------------------------------------------------- storage

/// `~/Library/Application Support/Toucan Studio/presets` on macOS, `$XDG_DATA_HOME/toucan-studio/presets` elsewhere.
/// `TOUCAN_PRESET_DIR` overrides both.
pub fn default_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TOUCAN_PRESET_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Toucan Studio/presets")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("toucan-studio/presets")
    }
}

pub fn file_stem(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned.trim_matches('.').to_string()
}

fn path_of(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let stem = file_stem(name);
    if stem.is_empty() {
        return Err("名前を入力してください".into());
    }
    Ok(dir.join(format!("{stem}.json")))
}

pub fn exists(dir: &Path, name: &str) -> bool {
    path_of(dir, name).is_ok_and(|p| p.exists())
}

pub fn save(dir: &Path, preset: &Preset) -> Result<(), String> {
    let path = path_of(dir, &preset.name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("保存先を作れません: {e}"))?;
    std::fs::write(&path, preset.to_json()).map_err(|e| format!("保存できません: {e}"))
}

pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    std::fs::remove_file(path_of(dir, name)?).map_err(|e| format!("削除できません: {e}"))
}

pub fn rename(dir: &Path, old: &str, new: &str) -> Result<(), String> {
    let (from, to) = (path_of(dir, old)?, path_of(dir, new)?);
    if from != to && to.exists() {
        return Err(format!("「{new}」はすでにあります"));
    }
    let mut preset =
        Preset::from_json(&std::fs::read_to_string(&from).map_err(|e| e.to_string())?)?;
    preset.name = new.trim().to_string();
    save(dir, &preset)?;
    if from != to {
        std::fs::remove_file(from).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub struct Listed {
    pub file: String,
    pub preset: Result<Preset, String>,
}

/// Every `*.json` in the folder (unreadable ones are listed with their error), by name.
pub fn list(dir: &Path) -> Vec<Listed> {
    let mut out: Vec<Listed> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| {
            let preset = std::fs::read_to_string(e.path())
                .map_err(|e| e.to_string())
                .and_then(|t| Preset::from_json(&t));
            Listed {
                file: e.file_name().to_string_lossy().into_owned(),
                preset,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |l: &Listed| {
            l.preset
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_else(|_| l.file.clone())
        };
        key(a).cmp(&key(b))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, model::decode};
    use zmk_studio_api::BehaviorRole;

    fn setup() -> (crate::model::Snapshot, Vec<Vec<BehaviorBinding>>) {
        let snap = demo::snapshot(false);
        let keymap = snap
            .keymap
            .layers
            .iter()
            .map(|l| l.bindings.clone())
            .collect();
        (snap, keymap)
    }

    fn capture_demo(snap: &crate::model::Snapshot, keymap: &[Vec<BehaviorBinding>]) -> Preset {
        capture(
            "試し",
            "2026-11-24 22:00",
            "Default Layout",
            &snap.catalog,
            &snap.layer_list(),
            keymap,
            snap.physical_key_count(),
        )
    }

    #[test]
    fn capture_json_resolve_round_trips_the_whole_keymap() {
        let (snap, keymap) = setup();
        let preset = Preset::from_json(&capture_demo(&snap, &keymap).to_json()).unwrap();
        assert_eq!(
            (
                preset.key_count,
                preset.layers.len(),
                preset.layout_name.as_str()
            ),
            (42, 10, "Default Layout")
        );
        let plan = plan_load(&preset, &snap.catalog, &snap.layer_list(), 42);
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        assert_eq!(plan.targets.len(), 420);
        for t in &plan.targets {
            assert_eq!(
                snap.binding(t.layer_id as usize, t.position),
                Some(t.binding),
                "layer {} key {}",
                t.layer_id,
                t.position
            );
        }
    }

    #[test]
    fn layer_parameters_are_stored_by_name_not_id() {
        let (snap, keymap) = setup();
        let preset = capture_demo(&snap, &keymap);
        // BASE key 12 is `&mo SET` (layer id 7).
        let key = &preset.layers[0].keys[12];
        assert_eq!(key.behavior, "Momentary Layer");
        assert_eq!(
            key.p1,
            PParam::Layer {
                name: "SET".into(),
                index: 7
            }
        );
        assert!(preset.to_json().contains("\"layer\": \"SET\""));
    }

    #[test]
    fn resolution_survives_reshuffled_behavior_ids_and_reordered_layers() {
        let (snap, keymap) = setup();
        let preset = capture_demo(&snap, &keymap);
        // New firmware: behavior ids shifted by 100, SET and NAV swapped places (ids follow the new order).
        let mut catalog = snap.catalog.clone();
        for b in &mut catalog.behaviors {
            b.id += 100;
        }
        let mut layers = snap.layer_list();
        layers.swap(3, 7);
        let layers: Vec<(u32, String)> = layers
            .into_iter()
            .enumerate()
            .map(|(i, (_, n))| (i as u32, n))
            .collect();
        let plan = plan_load(&preset, &catalog, &layers, 42);
        // Layers 3 and 7 are renamed relative to the preset: warned, applied by order.
        assert_eq!(
            plan.warnings
                .iter()
                .filter(|w| matches!(w, Warning::LayerRenamed { .. }))
                .count(),
            2
        );
        let mo = plan
            .targets
            .iter()
            .find(|t| t.layer_id == 0 && t.position == 12)
            .unwrap();
        assert_eq!(
            mo.binding.behavior_id,
            catalog.by_role(BehaviorRole::MomentaryLayer).unwrap().id
        );
        // `SET` is now layer id 3, found by name.
        assert_eq!(mo.binding.param1, 3);
    }

    #[test]
    fn unresolvable_behaviors_and_layers_are_warned_and_skipped() {
        let (snap, keymap) = setup();
        let preset = capture_demo(&snap, &keymap);
        let mut catalog = snap.catalog.clone();
        catalog.behaviors.retain(|b| b.name != "homerow_mods");
        let plan = plan_load(&preset, &catalog, &snap.layer_list(), 42);
        let skipped = plan
            .warnings
            .iter()
            .filter(|w| matches!(w, Warning::Unresolved { .. }))
            .count();
        assert!(skipped > 0);
        assert_eq!(plan.targets.len() + skipped, 420);
        assert!(plan.warnings[0].text().contains("homerow_mods"));
        // Fewer layers on the keyboard: the extra preset layers are skipped with a warning.
        let few: Vec<_> = snap.layer_list().into_iter().take(4).collect();
        let plan = plan_load(&preset, &snap.catalog, &few, 42);
        assert_eq!(
            plan.warnings
                .iter()
                .filter(|w| matches!(w, Warning::LayerMissing { .. }))
                .count(),
            6
        );
        // Keys whose layer parameter points at a missing layer (`&mo SET`) are skipped too.
        let unresolved = plan
            .warnings
            .iter()
            .filter(|w| matches!(w, Warning::Unresolved { .. }))
            .count();
        assert!(unresolved > 0);
        assert_eq!(plan.targets.len() + unresolved, 4 * 42);
    }

    #[test]
    fn key_count_mismatch_loads_nothing() {
        let (snap, keymap) = setup();
        let preset = capture_demo(&snap, &keymap);
        let plan = plan_load(&preset, &snap.catalog, &snap.layer_list(), 36);
        assert!(plan.targets.is_empty());
        assert_eq!(
            plan.warnings,
            vec![Warning::KeyCountMismatch {
                preset: 42,
                current: 36
            }]
        );
    }

    #[test]
    fn only_keys_that_differ_from_the_keyboard_become_drafts() {
        let (snap, keymap) = setup();
        let mut changed = keymap.clone();
        let z = crate::model::key_binding(
            &snap.catalog,
            zmk_studio_api::HidUsage::from(zmk_studio_api::Keycode::Z),
        )
        .unwrap();
        changed[0][1] = z; // key 2 on BASE
        changed[2][5] = z;
        let preset = capture_demo(&snap, &changed);
        let plan = plan_load(&preset, &snap.catalog, &snap.layer_list(), 42);
        let device = |layer: u32, pos: usize| snap.binding(layer as usize, pos);
        let mut drafts = Drafts::default();
        let n = apply_plan(&mut drafts, &plan, device, LoadMode::Replace);
        assert_eq!(n, 2);
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts.get(0, 1), Some(z));
        assert_eq!(
            decode(&snap.catalog, &drafts.get(2, 5).unwrap())
                .cap(&snap.layer_list())
                .main,
            "Z"
        );
    }

    #[test]
    fn replace_drops_old_drafts_and_merge_keeps_them() {
        let (snap, keymap) = setup();
        let z = crate::model::key_binding(
            &snap.catalog,
            zmk_studio_api::HidUsage::from(zmk_studio_api::Keycode::Z),
        )
        .unwrap();
        let mut changed = keymap.clone();
        changed[0][1] = z;
        let plan = plan_load(
            &capture_demo(&snap, &changed),
            &snap.catalog,
            &snap.layer_list(),
            42,
        );
        let device = |layer: u32, pos: usize| snap.binding(layer as usize, pos);
        let other = DraftEdit {
            layer_id: 1,
            position: 3,
            binding: z,
        };
        let mut replace = Drafts { items: vec![other] };
        apply_plan(&mut replace, &plan, device, LoadMode::Replace);
        assert_eq!(replace.items.len(), 1);
        assert_eq!(replace.get(1, 3), None);
        let mut merge = Drafts { items: vec![other] };
        apply_plan(&mut merge, &plan, device, LoadMode::Merge);
        assert_eq!(merge.len(), 2);
        assert_eq!(merge.get(1, 3), Some(z));
        // Merge leaves a draft alone when the preset agrees with the keyboard on that key; Replace drops it.
        let draft = DraftEdit {
            layer_id: 0,
            position: 2,
            binding: z,
        };
        let mut keep = Drafts { items: vec![draft] };
        apply_plan(&mut keep, &plan, device, LoadMode::Merge);
        assert_eq!(keep.get(0, 2), Some(z));
        let mut gone = Drafts { items: vec![draft] };
        apply_plan(&mut gone, &plan, device, LoadMode::Replace);
        assert_eq!(gone.get(0, 2), None);
    }

    #[test]
    fn presets_cover_only_the_42_physical_keys_of_a_75_binding_keymap() {
        let (snap, keymap) = setup();
        assert_eq!(keymap[0].len(), 75);
        let preset = capture_demo(&snap, &keymap);
        assert_eq!(preset.key_count, 42);
        assert!(preset.layers.iter().all(|l| l.keys.len() == 42));
        let plan = plan_load(
            &preset,
            &snap.catalog,
            &snap.layer_list(),
            snap.physical_key_count(),
        );
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        assert_eq!(plan.targets.len(), 420);
        assert!(plan.targets.iter().all(|t| t.position < 42));
        assert_eq!(plan.targets.iter().map(|t| t.position).max(), Some(41));
    }

    #[test]
    fn version_is_checked() {
        let (snap, keymap) = setup();
        let json = capture_demo(&snap, &keymap).to_json();
        assert!(json.contains("\"version\": 1"));
        let bumped = json.replacen("\"version\": 1", "\"version\": 2", 1);
        assert!(Preset::from_json(&bumped)
            .unwrap_err()
            .contains("バージョン"));
        assert!(Preset::from_json("{}").is_err());
        assert!(Preset::from_json("nope").is_err());
    }

    #[test]
    fn storage_saves_lists_overwrites_renames_and_deletes() {
        let dir = std::env::temp_dir().join(format!("toucan-presets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (snap, keymap) = setup();
        let mut a = capture_demo(&snap, &keymap);
        a.name = "配置A".into();
        assert!(!exists(&dir, "配置A"));
        save(&dir, &a).unwrap();
        assert!(exists(&dir, "配置A"));
        let mut b = a.clone();
        b.name = "B/危険:名".into();
        save(&dir, &b).unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        let listed = list(&dir);
        assert_eq!(listed.len(), 3);
        assert!(listed.iter().any(|l| l.preset.is_err()));
        assert_eq!(
            listed
                .iter()
                .filter(|l| l.preset.as_ref().is_ok_and(|p| p.name == "配置A"))
                .count(),
            1
        );
        assert!(rename(&dir, "配置A", "B/危険:名")
            .unwrap_err()
            .contains("すでに"));
        rename(&dir, "配置A", "配置C").unwrap();
        assert!(!exists(&dir, "配置A") && exists(&dir, "配置C"));
        assert_eq!(
            Preset::from_json(&std::fs::read_to_string(dir.join("配置C.json")).unwrap())
                .unwrap()
                .name,
            "配置C"
        );
        delete(&dir, "配置C").unwrap();
        assert!(!exists(&dir, "配置C"));
        assert!(save(
            &dir,
            &Preset {
                name: "  ".into(),
                ..a
            }
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
