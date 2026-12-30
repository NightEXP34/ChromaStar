use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::error::HalError;

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct SmbiosMatcher {
    pub system_product_patterns: Vec<String>,
    pub baseboard_patterns: Vec<String>,
    pub bios_vendor_patterns: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct EcProfileSpec {
    pub code: u8,
    pub name: String,
    pub prochot_c: u8,
    pub force_auto_fan_on_apply: bool,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct FanQuirks {
    pub gpu_fan_source: String,
    pub min_duty_percent: u8,
    pub clamp_low_band_min: u8,
    pub clamp_low_band_max: u8,
    pub resume_glitch_temp_c: u8,
    pub thermal_handoff_c: u8,
    pub thermal_resume_c: u8,
    pub max_consecutive_errors: u8,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct KeyboardSpec {
    pub reported_type: u8,
    pub mapped_type: u8,
    pub zones: u8,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct MuxNvramSpec {
    pub variable_name: String,
    pub guid: String,
    pub expected_size: u32,
    pub offset: u32,
    pub mshybrid_value: u8,
    pub dgpu_value: u8,
    pub min_battery_percent: u8,
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct BoardProfile {
    pub id: String,
    pub display_name: String,
    pub verified: bool,
    pub smbios: SmbiosMatcher,
    #[serde(default)]
    pub verified_bios_versions: Vec<String>,
    pub ec_profiles: Vec<EcProfileSpec>,
    pub fan_quirks: FanQuirks,
    pub keyboard: KeyboardSpec,
    pub mux_nvram: MuxNvramSpec,
}

#[derive(Debug, Clone, Default)]
pub struct SmbiosInfo {
    pub system_product: String,
    pub baseboard_product: String,
    pub bios_vendor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BoardGateStatus {
    Verified,
    ReadOnlyGated,
}

impl BoardProfile {
    pub fn from_json_str(s: &str) -> Result<Self, HalError> {
        Ok(serde_json::from_str(s)?)
    }

    pub fn load_from_path(path: &Path) -> Result<Self, HalError> {
        let text = fs::read_to_string(path)?;
        Self::from_json_str(&text)
    }

    pub fn matches_smbios(&self, info: &SmbiosInfo) -> bool {
        let product = info.system_product.to_uppercase();
        let vendor = info.bios_vendor.to_uppercase();
        self.smbios
            .system_product_patterns
            .iter()
            .any(|p| product.contains(&p.to_uppercase()))
            && self
                .smbios
                .bios_vendor_patterns
                .iter()
                .any(|p| vendor.contains(&p.to_uppercase()))
    }

    pub fn gate_status(&self, info: &SmbiosInfo) -> BoardGateStatus {
        if self.verified && self.matches_smbios(info) {
            BoardGateStatus::Verified
        } else {
            BoardGateStatus::ReadOnlyGated
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> BoardProfile {
        BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json")).unwrap()
    }

    fn matching_smbios() -> SmbiosInfo {
        SmbiosInfo {
            system_product: "P15 23".into(),
            baseboard_product: "P15 23".into(),
            bios_vendor: "INSYDE Corp.".into(),
        }
    }

    #[test]
    fn parses_evol_p15_profile() {
        let p = profile();
        assert_eq!(p.id, "colorful-evol-p15");
        assert!(p.verified);
        assert_eq!(p.ec_profiles.len(), 4);
        assert_eq!(p.ec_profiles[2].prochot_c, 98);
        assert!(p.ec_profiles[2].force_auto_fan_on_apply);
        assert_eq!(p.fan_quirks.min_duty_percent, 25);
        assert_eq!(p.keyboard.reported_type, 38);
        assert_eq!(p.keyboard.mapped_type, 6);
        assert_eq!(p.mux_nvram.offset, 430);
        assert_eq!(p.mux_nvram.expected_size, 1204);
    }

    #[test]
    fn verified_board_gates_verified() {
        let p = profile();
        assert!(p.matches_smbios(&matching_smbios()));
        assert_eq!(p.gate_status(&matching_smbios()), BoardGateStatus::Verified);
    }

    #[test]
    fn real_evol_p15_smbios_matches() {
        let p = profile();
        let info = SmbiosInfo {
            system_product: "P15 23".into(),
            baseboard_product: "P15 23".into(),
            bios_vendor: "INSYDE Corp.".into(),
        };
        assert!(p.matches_smbios(&info));
        assert_eq!(p.gate_status(&info), BoardGateStatus::Verified);
        assert_eq!(p.verified_bios_versions, vec!["1.07.03RCOLO2"]);
    }

    #[test]
    fn case_insensitive_match() {
        let p = profile();
        let info = SmbiosInfo {
            system_product: "evol p15".into(),
            baseboard_product: String::new(),
            bios_vendor: "insyde".into(),
        };
        assert!(p.matches_smbios(&info));
    }

    #[test]
    fn mismatched_smbios_gates_readonly() {
        let p = profile();
        let info = SmbiosInfo {
            system_product: "Other Laptop".into(),
            baseboard_product: String::new(),
            bios_vendor: "INSYDE".into(),
        };
        assert!(!p.matches_smbios(&info));
        assert_eq!(p.gate_status(&info), BoardGateStatus::ReadOnlyGated);
    }

    #[test]
    fn unverified_board_gates_readonly() {
        let mut p = profile();
        p.verified = false;
        assert_eq!(p.gate_status(&matching_smbios()), BoardGateStatus::ReadOnlyGated);
    }

    #[test]
    fn malformed_json_errors() {
        assert!(BoardProfile::from_json_str("{ not json").is_err());
    }

    #[test]
    fn all_shipped_board_profiles_parse_and_gate_safely() {
        let files = [
            ("../../boards/evol-p15.json", "colorful-evol-p15", true),
            ("../../boards/axioo-pongo.json", "axioo-pongo", false),
            ("../../boards/gigabyte-g5.json", "gigabyte-g5", false),
            ("../../boards/clevo-generic-dchu.json", "clevo-generic-dchu", false),
        ];
        for (path, expected_id, expected_verified) in files {
            let p = BoardProfile::load_from_path(Path::new(path))
                .unwrap_or_else(|e| panic!("failed to parse {path}: {e}"));
            assert_eq!(p.id, expected_id, "wrong id in {path}");
            assert_eq!(p.verified, expected_verified, "wrong verified flag in {path}");
            if !expected_verified {
                // Feed SMBIOS that matches the profile's own patterns; an
                // unverified profile must still gate to read-only.
                let info = SmbiosInfo {
                    system_product: p.smbios.system_product_patterns[0].clone(),
                    baseboard_product: p.smbios.baseboard_patterns[0].clone(),
                    bios_vendor: p.smbios.bios_vendor_patterns[0].clone(),
                };
                assert!(p.matches_smbios(&info), "{path} should match its own patterns");
                assert_eq!(
                    p.gate_status(&info),
                    BoardGateStatus::ReadOnlyGated,
                    "{path} must stay read-only gated while unverified"
                );
            }
        }
    }
}