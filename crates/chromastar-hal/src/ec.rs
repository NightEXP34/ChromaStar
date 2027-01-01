use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::board::{BoardGateStatus, BoardProfile, FanQuirks, MuxNvramSpec};
use crate::error::HalError;
use crate::protocol::AcpiArg;
use crate::transport::AcpiBridgeTransport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerProfile {
    Silent = 0,
    PowerSaving = 1,
    Performance = 2,
    Balanced = 3,
}

impl PowerProfile {
    pub fn as_code(self) -> u8 {
        self as u8
    }
}

impl FromStr for PowerProfile {
    type Err = HalError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "silent" | "quiet" => Ok(PowerProfile::Silent),
            "powersaving" | "power_saving" | "power saving" => Ok(PowerProfile::PowerSaving),
            "performance" => Ok(PowerProfile::Performance),
            "balanced" | "entertainment" => Ok(PowerProfile::Balanced),
            other => Err(HalError::InvalidArgument(format!(
                "unknown power profile '{}'",
                other
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanMode {
    Auto = 0,
    Max = 1,
    Silent = 3,
    MaxQ = 5,
    Custom = 6,
}

impl FanMode {
    pub fn as_code(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RgbEffect {
    Random,
    Dance,
    Tempo,
    Flash,
    Wave,
    Cycle,
    Breath,
}

impl RgbEffect {
    pub fn command_dword(self) -> u32 {
        match self {
            RgbEffect::Random => 0x7000_0000,
            RgbEffect::Dance => 0x8000_0000,
            RgbEffect::Tempo => 0x9000_0000,
            RgbEffect::Flash => 0xA000_0000,
            RgbEffect::Wave => 0xB000_0000,
            RgbEffect::Cycle => 0x3301_0000,
            RgbEffect::Breath => 0x1000_A000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MuxMode {
    DgpuOnly = 2,
    MsHybrid = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanTelemetry {
    pub rpm: u16,
    pub duty_percent: u8,
    pub temp_c: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub cpu: FanTelemetry,
    pub gpu1: FanTelemetry,
    pub gpu2: FanTelemetry,
    pub sys: FanTelemetry,
    pub cpu_temp_filtered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurveState {
    pub active: bool,
    pub thermal_handoff_active: bool,
    pub consecutive_errors: u8,
}

pub fn clamp_curve_duty(requested: u8, quirks: &FanQuirks) -> u8 {
    if requested < quirks.min_duty_percent {
        quirks.min_duty_percent
    } else if requested > 100 {
        100
    } else {
        requested
    }
}

pub fn sanitize_manual_duty(requested: u8, quirks: &FanQuirks) -> u8 {
    if requested >= quirks.clamp_low_band_min && requested <= quirks.clamp_low_band_max {
        quirks.min_duty_percent
    } else if requested > 100 {
        100
    } else {
        requested
    }
}

/// Clevo EC tach divisor: RPM = DIVISOR / raw_tach, rounded.
pub const CLEVO_FAN_RPM_DIVISOR: u32 = 2_156_220;

pub fn raw_tach_to_rpm(raw: u16) -> u16 {
    if raw == 0 {
        return 0;
    }
    let rpm = (CLEVO_FAN_RPM_DIVISOR + raw as u32 / 2) / raw as u32;
    rpm.min(u16::MAX as u32) as u16
}

pub fn raw_duty_to_percent(raw: u8) -> u8 {
    (((raw as u16) * 100 + 127) / 255) as u8
}

pub fn parse_telemetry_package(
    buf: &[u8],
    quirks: &FanQuirks,
    fallback_cpu_pkg_temp_c: Option<u8>,
) -> Result<TelemetrySnapshot, HalError> {
    if buf.len() < 0x29 {
        return Err(HalError::Protocol(
            "telemetry package shorter than 0x29 bytes".into(),
        ));
    }
    let cpu_temp_raw = buf[0x12];
    let (cpu_temp, filtered) = if cpu_temp_raw == quirks.resume_glitch_temp_c {
        (fallback_cpu_pkg_temp_c.unwrap_or(0), true)
    } else {
        (cpu_temp_raw, false)
    };
    Ok(TelemetrySnapshot {
        cpu: FanTelemetry {
            rpm: raw_tach_to_rpm(u16::from_be_bytes([buf[2], buf[3]])),
            duty_percent: raw_duty_to_percent(buf[0x10]),
            temp_c: cpu_temp,
        },
        gpu1: FanTelemetry {
            rpm: raw_tach_to_rpm(u16::from_be_bytes([buf[4], buf[5]])),
            duty_percent: raw_duty_to_percent(buf[0x13]),
            temp_c: buf[0x15],
        },
        gpu2: FanTelemetry {
            rpm: raw_tach_to_rpm(u16::from_be_bytes([buf[6], buf[7]])),
            duty_percent: raw_duty_to_percent(buf[0x16]),
            temp_c: buf[0x18],
        },
        sys: FanTelemetry {
            rpm: raw_tach_to_rpm(u16::from_be_bytes([buf[0x24], buf[0x25]])),
            duty_percent: raw_duty_to_percent(buf[0x26]),
            temp_c: buf[0x28],
        },
        cpu_temp_filtered: filtered,
    })
}

pub fn validate_and_patch_mux_nvram(
    setup_var: &[u8],
    mode: MuxMode,
    battery_percent: u8,
    spec: &MuxNvramSpec,
) -> Result<Vec<u8>, HalError> {
    if battery_percent < spec.min_battery_percent {
        return Err(HalError::BatteryTooLow(battery_percent, spec.min_battery_percent));
    }
    if setup_var.len() != spec.expected_size as usize {
        return Err(HalError::NvramValidation(format!(
            "Setup variable is {} bytes, expected {}",
            setup_var.len(),
            spec.expected_size
        )));
    }
    if spec.offset as usize >= setup_var.len() {
        return Err(HalError::NvramValidation(format!(
            "mux offset {} outside {}-byte setup variable",
            spec.offset,
            setup_var.len()
        )));
    }
    let cur = setup_var[spec.offset as usize];
    if cur != spec.mshybrid_value && cur != spec.dgpu_value {
        return Err(HalError::NvramValidation(format!(
            "byte at offset {} is 0x{:02X}, expected 0x{:02X} or 0x{:02X}",
            spec.offset, cur, spec.mshybrid_value, spec.dgpu_value
        )));
    }
    let mut patched = setup_var.to_vec();
    patched[spec.offset as usize] = mode as u8;
    Ok(patched)
}

pub struct ClevoEc<T: AcpiBridgeTransport> {
    transport: T,
    profile: BoardProfile,
    gate: BoardGateStatus,
    fan_curve_active: bool,
    fan_override: bool,
    thermal_handoff: bool,
    consecutive_errors: u8,
    last_power_profile: Option<PowerProfile>,
}

impl<T: AcpiBridgeTransport> ClevoEc<T> {
    pub fn new(transport: T, profile: BoardProfile, gate: BoardGateStatus) -> Self {
        Self {
            transport,
            profile,
            gate,
            fan_curve_active: false,
            fan_override: false,
            thermal_handoff: false,
            consecutive_errors: 0,
            last_power_profile: None,
        }
    }

    pub fn gate(&self) -> BoardGateStatus {
        self.gate.clone()
    }

    pub fn fan_curve_state(&self) -> FanCurveState {
        FanCurveState {
            active: self.fan_curve_active,
            thermal_handoff_active: self.thermal_handoff,
            consecutive_errors: self.consecutive_errors,
        }
    }

    pub fn last_power_profile(&self) -> Option<PowerProfile> {
        self.last_power_profile
    }

    fn require_verified(&self) -> Result<(), HalError> {
        if self.gate != BoardGateStatus::Verified {
            return Err(HalError::BoardGated(self.profile.id.clone()));
        }
        Ok(())
    }

    pub fn quirks(&self) -> &FanQuirks {
        &self.profile.fan_quirks
    }

    pub fn board_id(&self) -> &str {
        &self.profile.id
    }

    pub fn board_name(&self) -> &str {
        &self.profile.display_name
    }

    pub fn profile(&self) -> &BoardProfile {
        &self.profile
    }

    pub fn set_fan_curve_active(&mut self, active: bool) {
        self.fan_curve_active = active;
    }

    pub fn set_fan_override(&mut self, allow: bool) {
        self.fan_override = allow;
    }

    pub fn fan_override(&self) -> bool {
        self.fan_override
    }

    pub fn record_io_success(&mut self) {
        self.consecutive_errors = 0;
    }

    fn send_set_wmi(&mut self, command: u32, sub: u8, val: u8) -> Result<(), HalError> {
        let payload = [val, 0u8, 0u8, sub];
        self.transport.dsm_call(command, &payload)?;
        Ok(())
    }

    pub fn read_telemetry(&mut self, fallback_cpu_pkg_temp_c: Option<u8>) -> Result<TelemetrySnapshot, HalError> {
        let args = self.transport.dsm_call(0x0C, &[])?;
        let buf = match args.first() {
            Some(AcpiArg::Buffer(b)) => b.clone(),
            _ => return Err(HalError::Protocol("0x0C returned no buffer".into())),
        };
        parse_telemetry_package(&buf, self.quirks(), fallback_cpu_pkg_temp_c)
    }

    pub fn set_power_profile(&mut self, p: PowerProfile) -> Result<(), HalError> {
        self.require_verified()?;
        self.send_set_wmi(0x79, 0x19, p.as_code())?;
        self.last_power_profile = Some(p);
        // Safety Rule 1: high-power profiles must not leave a custom curve in place.
        if matches!(p, PowerProfile::Performance | PowerProfile::Balanced)
            && !self.fan_curve_active
            && !self.fan_override
        {
            self.set_fan_mode(FanMode::Auto)?;
        }
        Ok(())
    }

    pub fn set_fan_mode(&mut self, mode: FanMode) -> Result<(), HalError> {
        self.require_verified()?;
        self.send_set_wmi(0x79, 0x01, mode.as_code())?;
        Ok(())
    }

    pub fn restore_fan_auto(&mut self) -> Result<(), HalError> {
        self.require_verified()?;
        self.send_set_wmi(0x79, 0x01, FanMode::Auto.as_code())?;
        self.fan_curve_active = false;
        Ok(())
    }

    pub fn set_fan_offset(&mut self, offset: u8) -> Result<(), HalError> {
        self.require_verified()?;
        self.send_set_wmi(0x79, 0x0E, offset)?;
        Ok(())
    }

    pub fn evaluate_thermal_safety(&mut self, temp_c: u8) -> Result<bool, HalError> {
        let q = self.quirks();
        if temp_c > q.thermal_handoff_c {
            self.thermal_handoff = true;
            self.set_fan_mode(FanMode::Auto)?;
            return Ok(true);
        }
        if self.thermal_handoff && temp_c < q.thermal_resume_c {
            self.thermal_handoff = false;
        }
        Ok(false)
    }

    pub fn record_io_failure(&mut self) -> Result<bool, HalError> {
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        if self.consecutive_errors >= self.quirks().max_consecutive_errors {
            self.thermal_handoff = true;
            self.set_fan_mode(FanMode::Auto)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn set_flexi_charger(&mut self, enable: bool, start_pct: u8, stop_pct: u8) -> Result<(), HalError> {
        self.require_verified()?;
        if !(start_pct < stop_pct && stop_pct <= 100) {
            return Err(HalError::InvalidArgument(format!(
                "flexicharger bounds invalid: start {} stop {}",
                start_pct, stop_pct
            )));
        }
        let mut buf = [0u8; 256];
        buf[0] = 0x1F;
        buf[1] = enable as u8;
        buf[2] = start_pct;
        buf[3] = stop_pct;
        self.transport.dsm_call(0x04, &buf)?;
        Ok(())
    }

    pub fn set_keyboard_settings(
        &mut self,
        fn_lock: bool,
        win_key_disable: bool,
        win_fn_swap: bool,
    ) -> Result<(), HalError> {
        self.require_verified()?;
        let mut buf = [0u8; 256];
        buf[0] = 0x19;
        buf[1] = if fn_lock { 1 } else { 2 };
        buf[2] = if win_key_disable { 2 } else { 1 };
        buf[3] = if win_fn_swap { 1 } else { 2 };
        self.transport.dsm_call(0x04, &buf)?;
        self.transport
            .write_app_settings(1, 0x24, &[buf[1], buf[2], buf[3]])?;
        Ok(())
    }

    pub fn set_rgb_brightness(&mut self, brightness: u8) -> Result<(), HalError> {
        self.require_verified()?;
        let val = (0xF400_0000u32 | brightness as u32).to_le_bytes();
        self.transport.dsm_call(0x67, &val)?;
        Ok(())
    }

    pub fn set_rgb_effect(&mut self, effect: RgbEffect) -> Result<(), HalError> {
        self.require_verified()?;
        let val = effect.command_dword().to_le_bytes();
        self.transport.dsm_call(0x67, &val)?;
        Ok(())
    }

    pub fn set_rgb_color(&mut self, r: u8, g: u8, b: u8) -> Result<(), HalError> {
        self.require_verified()?;
        // Clevo 0x67 byte order: G low, R mid, B high, 0xF0 zone-all header.
        let val = (0xF000_0000u32 | ((b as u32) << 16) | ((r as u32) << 8) | (g as u32)).to_le_bytes();
        self.transport.dsm_call(0x67, &val)?;
        Ok(())
    }

    pub fn set_kb_sleep_timer(&mut self, seconds: u8) -> Result<(), HalError> {
        self.require_verified()?;
        let val = (0x1800_0000u32 | ((seconds as u32) << 8)).to_le_bytes();
        self.transport.dsm_call(0x79, &val)?;
        Ok(())
    }

    pub fn set_white_kb_brightness(&mut self, level: u8) -> Result<(), HalError> {
        self.require_verified()?;
        let val = (level as u32).to_le_bytes();
        self.transport.dsm_call(0x27, &val)?;
        Ok(())
    }

    pub fn set_anti_dust(&mut self, enable: bool) -> Result<(), HalError> {
        self.require_verified()?;
        let payload = [if enable { 1 } else { 0 }, 0, 0, 0x29];
        self.transport.dsm_call(0x79, &payload)?;
        Ok(())
    }

    pub fn set_gpu_mux_dchu(&mut self, mode: MuxMode) -> Result<(), HalError> {
        self.require_verified()?;
        let mut buf = [0u8; 256];
        buf[0] = 0x16;
        buf[1] = mode as u8;
        self.transport.dsm_call(0x04, &buf)?;
        Ok(())
    }
}

impl<T: AcpiBridgeTransport> Drop for ClevoEc<T> {
    fn drop(&mut self) {
        // Safety Rule 3: never leave a custom curve running after ChromaStar exits.
        if self.gate == BoardGateStatus::Verified && self.fan_curve_active {
            let _ = self.transport.dsm_call(0x79, &[0u8, 0u8, 0u8, 0x01]);
        }
    }
}
#[cfg(test)]
mod tests;
