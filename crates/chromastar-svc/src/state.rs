use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use chromastar_hal::ec::{FanMode, PowerProfile, RgbEffect};
use chromastar_hal::error::HalError;
use chromastar_hal::fan_curve::FanCurve;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(default)]
pub struct AppSettings {
    pub port: u16,
    pub theme: String,
    #[serde(default = "default_skin")]
    pub skin: String,
    pub allow_fan_override: bool,
}

fn default_skin() -> String {
    "monostar".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            port: 17420,
            theme: "dark".into(),
            skin: "monostar".to_string(),
            allow_fan_override: false,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct PersistedState {
    pub power_profile: Option<PowerProfile>,
    pub fan_mode: Option<FanMode>,
    pub fan_offset: Option<u8>,
    pub active_curve: Option<FanCurve>,
    pub charger_enabled: Option<bool>,
    pub charger_start: Option<u8>,
    pub charger_stop: Option<u8>,
    pub fn_lock: Option<bool>,
    pub win_key_disable: Option<bool>,
    pub win_fn_swap: Option<bool>,
    pub rgb_brightness: Option<u8>,
    pub rgb_effect: Option<RgbEffect>,
    #[serde(default)]
    pub turbo_mode: Option<u32>,
    #[serde(default)]
    pub epp: Option<u32>,
    #[serde(default)]
    pub rgb_color: Option<[u8; 3]>,
    #[serde(default)]
    pub kb_sleep_secs: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomPowerProfile {
    pub name: String,
    pub ec_profile: PowerProfile,
    pub turbo_mode: Option<u32>,
    pub epp: Option<u32>,
    pub fan_mode: Option<FanMode>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Snapshot {
    pub name: String,
    pub state: PersistedState,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ActionLogEntry {
    pub seq: u64,
    pub action: String,
    pub ok: bool,
    pub detail: String,
}

pub fn sanitize_name(name: &str) -> Option<String> {
    if name.is_empty() || name.len() > 64 {
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(name.to_string())
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(root) = std::env::var("ProgramData") {
            return PathBuf::from(root).join("ChromaStar");
        }
    }
    PathBuf::from("./chromastar-data")
}

pub struct StateStore {
    data_dir: PathBuf,
}

impl StateStore {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn ensure_dirs(&self) -> Result<(), HalError> {
        fs::create_dir_all(self.data_dir.join("fancurves"))?;
        fs::create_dir_all(self.data_dir.join("snapshots"))?;
        Ok(())
    }

    fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), HalError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, HalError> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(HalError::Io(e)),
        }
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }
    pub fn state_path(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }
    pub fn curve_path(&self, name: &str) -> Result<PathBuf, HalError> {
        let safe = sanitize_name(name)
            .ok_or_else(|| HalError::InvalidArgument(format!("invalid curve name '{}'", name)))?;
        Ok(self.data_dir.join("fancurves").join(format!("{}.json", safe)))
    }
    pub fn snapshot_path(&self, name: &str) -> Result<PathBuf, HalError> {
        let safe = sanitize_name(name)
            .ok_or_else(|| HalError::InvalidArgument(format!("invalid snapshot name '{}'", name)))?;
        Ok(self
            .data_dir
            .join("snapshots")
            .join(format!("{}.json", safe)))
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), HalError> {
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(settings)?;
        Self::atomic_write(&self.settings_path(), &bytes)
    }

    pub fn load_settings(&self) -> Result<AppSettings, HalError> {
        Ok(Self::read_json(&self.settings_path())?.unwrap_or_default())
    }

    pub fn save_state(&self, state: &PersistedState) -> Result<(), HalError> {
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(state)?;
        Self::atomic_write(&self.state_path(), &bytes)
    }

    pub fn load_state(&self) -> Result<PersistedState, HalError> {
        Ok(Self::read_json(&self.state_path())?.unwrap_or_default())
    }

    pub fn save_curve(&self, curve: &FanCurve) -> Result<(), HalError> {
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(curve)?;
        Self::atomic_write(&self.curve_path(&curve.name)?, &bytes)
    }

    pub fn load_curve(&self, name: &str) -> Result<Option<FanCurve>, HalError> {
        Self::read_json(&self.curve_path(name)?)
    }

    pub fn save_snapshot(&self, snap: &Snapshot) -> Result<(), HalError> {
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(snap)?;
        Self::atomic_write(&self.snapshot_path(&snap.name)?, &bytes)
    }

    pub fn load_snapshot(&self, name: &str) -> Result<Option<Snapshot>, HalError> {
        Self::read_json(&self.snapshot_path(name)?)
    }

    pub fn delete_snapshot(&self, name: &str) -> Result<Vec<String>, HalError> {
        let path = self.snapshot_path(name)?;
        if path.exists() {
            fs::remove_file(&path)?;
        }
        self.list_snapshots()
    }

    pub fn profiles_path(&self) -> PathBuf {
        self.data_dir.join("profiles.json")
    }

    pub fn load_custom_profiles(&self) -> Result<Vec<CustomPowerProfile>, HalError> {
        Ok(Self::read_json(&self.profiles_path())?.unwrap_or_default())
    }

    pub fn save_custom_profile(&self, profile: CustomPowerProfile) -> Result<Vec<CustomPowerProfile>, HalError> {
        let safe = sanitize_name(&profile.name)
            .ok_or_else(|| HalError::InvalidArgument(format!("invalid profile name '{}'", profile.name)))?;
        let mut profile = profile;
        profile.name = safe;
        let mut profiles = self.load_custom_profiles()?;
        match profiles.iter().position(|p| p.name == profile.name) {
            Some(idx) => profiles[idx] = profile,
            None => profiles.push(profile),
        }
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(&profiles)?;
        Self::atomic_write(&self.profiles_path(), &bytes)?;
        Ok(profiles)
    }

    pub fn delete_custom_profile(&self, name: &str) -> Result<Vec<CustomPowerProfile>, HalError> {
        let mut profiles = self.load_custom_profiles()?;
        profiles.retain(|p| p.name != name);
        self.ensure_dirs()?;
        let bytes = serde_json::to_vec_pretty(&profiles)?;
        Self::atomic_write(&self.profiles_path(), &bytes)?;
        Ok(profiles)
    }

    pub fn list_curves(&self) -> Result<Vec<String>, HalError> {
        let dir = self.data_dir.join("fancurves");
        let mut out = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            out.push(stem.to_string());
                        }
                    }
                }
                out.sort();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(HalError::Io(e)),
        }
        Ok(out)
    }

    pub fn list_snapshots(&self) -> Result<Vec<String>, HalError> {
        let dir = self.data_dir.join("snapshots");
        let mut out = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            out.push(stem.to_string());
                        }
                    }
                }
                out.sort();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(HalError::Io(e)),
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> StateStore {
        let dir = std::env::temp_dir().join(format!("chromastar-svc-state-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        StateStore::new(&dir)
    }

    #[test]
    fn settings_round_trip() {
        let store = temp_store("settings");
        let s = AppSettings {
            port: 9999,
            theme: "light".into(),
            skin: "chromastar".into(),
            allow_fan_override: true,
        };
        store.save_settings(&s).unwrap();
        assert_eq!(store.load_settings().unwrap().port, 9999);
        assert_eq!(store.load_settings().unwrap().theme, "light");
    }

    #[test]
    fn state_round_trip() {
        let store = temp_store("state");
        let mut st = PersistedState::default();
        st.power_profile = Some(PowerProfile::Performance);
        st.fan_mode = Some(FanMode::Custom);
        st.active_curve = Some(FanCurve::default_balanced());
        st.rgb_brightness = Some(80);
        store.save_state(&st).unwrap();
        let loaded = store.load_state().unwrap();
        assert_eq!(loaded.power_profile, Some(PowerProfile::Performance));
        assert_eq!(loaded.fan_mode, Some(FanMode::Custom));
        assert!(loaded.active_curve.is_some());
        assert_eq!(loaded.rgb_brightness, Some(80));
    }

    #[test]
    fn snapshot_listing_and_round_trip() {
        let store = temp_store("snap");
        let snap = Snapshot {
            name: "gaming".into(),
            state: PersistedState {
                power_profile: Some(PowerProfile::Balanced),
                ..Default::default()
            },
        };
        store.save_snapshot(&snap).unwrap();
        let mut names = store.list_snapshots().unwrap();
        names.push("other".into());
        names.sort();
        assert_eq!(store.list_snapshots().unwrap(), vec!["gaming".to_string()]);
        let loaded = store.load_snapshot("gaming").unwrap().unwrap();
        assert_eq!(loaded.state.power_profile, Some(PowerProfile::Balanced));
    }

    #[test]
    fn default_skin_is_monostar_and_delete_snapshot_removes_file() {
        assert_eq!(AppSettings::default().skin, "monostar");
        let store = temp_store("delete_snap");
        let snap = Snapshot {
            name: "todelete".into(),
            state: PersistedState::default(),
        };
        store.save_snapshot(&snap).unwrap();
        assert_eq!(store.list_snapshots().unwrap(), vec!["todelete".to_string()]);
        let remaining = store.delete_snapshot("todelete").unwrap();
        assert!(remaining.is_empty());
        assert!(!store.snapshot_path("todelete").unwrap().exists());
        // Deleting a missing snapshot is a no-op, not an error.
        assert!(store.delete_snapshot("todelete").unwrap().is_empty());
    }

    #[test]
    fn path_traversal_rejected() {
        let store = temp_store("traversal");
        assert!(store.curve_path("../evil").is_err());
        assert!(store.snapshot_path("../evil").is_err());
        assert!(store.snapshot_path("a/b").is_err());
        assert!(store.snapshot_path("").is_err());
        assert!(store.curve_path("good_name-1").is_ok());
    }

    #[test]
    fn custom_profiles_crud() {
        let store = temp_store("profiles");
        assert!(store.load_custom_profiles().unwrap().is_empty());
        let p = CustomPowerProfile {
            name: "gaming".into(),
            ec_profile: PowerProfile::Performance,
            turbo_mode: Some(1),
            epp: Some(80),
            fan_mode: Some(FanMode::Max),
        };
        let profiles = store.save_custom_profile(p.clone()).unwrap();
        assert_eq!(profiles.len(), 1);
        // Upsert by name replaces instead of duplicating.
        let mut updated = p.clone();
        updated.epp = Some(100);
        let profiles = store.save_custom_profile(updated.clone()).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].epp, Some(100));
        // Invalid names are rejected.
        assert!(store.save_custom_profile(CustomPowerProfile { name: "bad name!".into(), ..p.clone() }).is_err());
        let loaded = store.load_custom_profiles().unwrap();
        assert_eq!(loaded, vec![updated]);
        let remaining = store.delete_custom_profile("gaming").unwrap();
        assert!(remaining.is_empty());
        assert!(store.load_custom_profiles().unwrap().is_empty());
    }

    #[test]
    fn list_curves_returns_sorted_stems() {
        let store = temp_store("curves");
        assert!(store.list_curves().unwrap().is_empty());
        store.save_curve(&FanCurve::default_balanced()).unwrap();
        let mut extra = FanCurve::default_balanced();
        extra.name = "alpha".into();
        store.save_curve(&extra).unwrap();
        assert_eq!(store.list_curves().unwrap(), vec!["alpha".to_string(), "balanced".to_string()]);
    }

    #[test]
    fn default_data_dir_is_absolute_or_relative() {
        let dir = default_data_dir();
        assert!(!dir.as_os_str().is_empty());
    }
}