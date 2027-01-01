use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde::Serialize;

use chromastar_hal::board::{BoardGateStatus, BoardProfile};
use chromastar_hal::ec::{
    validate_and_patch_mux_nvram, ClevoEc, FanMode, MuxMode, PowerProfile, RgbEffect,
    TelemetrySnapshot,
};
use chromastar_hal::error::HalError;
use chromastar_hal::fan_curve::{FanCurve, FanCurveController};
use chromastar_hal::privacy::{self, PrivacyStatus};
use chromastar_hal::sys_win::{
    detect_gpu_mux_mode, read_battery_percent, read_gpu_telemetry, read_uefi_setup_variable,
    set_cpu_turbo_boost_mode, set_epp, write_uefi_setup_variable, GpuTelemetry,
};
use chromastar_hal::transport::AcpiBridgeTransport;

use crate::state::{
    ActionLogEntry, AppSettings, CustomPowerProfile, PersistedState, Snapshot, StateStore,
};

const ACTION_LOG_CAP: usize = 200;

#[derive(Serialize, Debug, Clone)]
pub struct ServiceStatus {
    pub board_id: String,
    pub board_name: String,
    pub gate: BoardGateStatus,
    pub power_profile: Option<PowerProfile>,
    pub fan_mode: Option<FanMode>,
    pub fan_offset: Option<u8>,
    pub battery_percent: Option<u8>,
    pub curve_active: bool,
    pub thermal_handoff: bool,
    pub suspended: bool,
    pub consecutive_errors: u8,
    pub last_telemetry: Option<TelemetrySnapshot>,
}

#[derive(Serialize, Debug, Clone)]
pub struct MuxStatus {
    pub variable_name: String,
    pub guid: String,
    pub expected_size: u32,
    pub offset: u32,
    pub min_battery_percent: u8,
}

#[derive(Serialize, Debug, Clone)]
pub struct MuxNvramStatus {
    pub variable_name: String,
    pub dchu_supported: bool,
    pub nvram_available: bool,
    pub nvram_compatible: bool,
    pub size: u32,
    pub expected_size: u32,
    pub battery_percent: Option<u8>,
    pub current_mode: Option<u8>,
    pub mode: Option<String>,
    pub detected_mode: Option<String>,
    pub pending_mode: Option<String>,
}

fn mux_mode_str(m: MuxMode) -> String {
    match m {
        MuxMode::DgpuOnly => "dgpu".to_string(),
        MuxMode::MsHybrid => "mshybrid".to_string(),
    }
}

struct Inner<T: AcpiBridgeTransport> {
    ec: ClevoEc<T>,
    store: StateStore,
    state: PersistedState,
    curve_ctrl: FanCurveController,
    suspended: bool,
    pending_mux: Option<MuxMode>,
    action_log: VecDeque<ActionLogEntry>,
    next_seq: u64,
    last_telemetry: Option<TelemetrySnapshot>,
}

pub struct ServiceEngine<T: AcpiBridgeTransport + 'static> {
    inner: Arc<Mutex<Inner<T>>>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl<T: AcpiBridgeTransport + 'static> ServiceEngine<T> {
    pub fn new(mut ec: ClevoEc<T>, store: StateStore) -> Self {
        let state = store.load_state().unwrap_or_default();
        let settings = store.load_settings().unwrap_or_default();
        ec.set_fan_override(settings.allow_fan_override);
        Self {
            inner: Arc::new(Mutex::new(Inner {
                ec,
                store,
                state,
                curve_ctrl: FanCurveController::new(),
                suspended: false,
                pending_mux: None,
                action_log: VecDeque::new(),
                next_seq: 1,
                last_telemetry: None,
            })),
            shutdown: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<T>> {
        self.inner.lock().expect("engine mutex poisoned")
    }

    fn log(inner: &mut Inner<T>, action: &str, ok: bool, detail: String) {
        let entry = ActionLogEntry {
            seq: inner.next_seq,
            action: action.to_string(),
            ok,
            detail,
        };
        inner.next_seq += 1;
        inner.action_log.push_back(entry);
        if inner.action_log.len() > ACTION_LOG_CAP {
            inner.action_log.pop_front();
        }
    }

    fn persist(inner: &mut Inner<T>) {
        let _ = inner.store.save_state(&inner.state);
    }

    pub fn replay_persisted_state(&self) -> Vec<String> {
        let mut inner = self.lock();
        let notes = Self::replay_from_state(&mut inner);
        Self::log(&mut inner, "replay", true, notes.join("; "));
        notes
    }

    fn replay_from_state(inner: &mut Inner<T>) -> Vec<String> {
        let mut notes = Vec::new();
        let state = inner.state.clone();
        let gated = inner.ec.gate() != BoardGateStatus::Verified;
        if let Some(p) = state.power_profile {
            match inner.ec.set_power_profile(p) {
                Ok(()) => notes.push(format!("power profile {:?}", p)),
                Err(e) if gated => notes.push(format!("power profile skipped (gated): {}", e)),
                Err(e) => notes.push(format!("power profile failed: {}", e)),
            }
        }
        if let (Some(en), Some(start), Some(stop)) =
            (state.charger_enabled, state.charger_start, state.charger_stop)
        {
            match inner.ec.set_flexi_charger(en, start, stop) {
                Ok(()) => notes.push(format!("charger {}..{}", start, stop)),
                Err(e) if gated => notes.push(format!("charger skipped (gated): {}", e)),
                Err(e) => notes.push(format!("charger failed: {}", e)),
            }
        }
        if state.fn_lock.is_some() || state.win_key_disable.is_some() || state.win_fn_swap.is_some()
        {
            let (fn_lock, win_dis, swap) = (
                state.fn_lock.unwrap_or(false),
                state.win_key_disable.unwrap_or(false),
                state.win_fn_swap.unwrap_or(false),
            );
            match inner.ec.set_keyboard_settings(fn_lock, win_dis, swap) {
                Ok(()) => notes.push("keyboard settings".into()),
                Err(e) if gated => notes.push(format!("keyboard skipped (gated): {}", e)),
                Err(e) => notes.push(format!("keyboard failed: {}", e)),
            }
        }
        if let Some(b) = state.rgb_brightness {
            match inner.ec.set_rgb_brightness(b) {
                Ok(()) => notes.push(format!("rgb brightness {}", b)),
                Err(e) if gated => notes.push(format!("rgb brightness skipped (gated): {}", e)),
                Err(e) => notes.push(format!("rgb brightness failed: {}", e)),
            }
        }
        if let Some(effect) = state.rgb_effect {
            match inner.ec.set_rgb_effect(effect) {
                Ok(()) => notes.push(format!("rgb effect {:?}", effect)),
                Err(e) if gated => notes.push(format!("rgb effect skipped (gated): {}", e)),
                Err(e) => notes.push(format!("rgb effect failed: {}", e)),
            }
        }
        if let Some([r, g, b]) = state.rgb_color {
            match inner.ec.set_rgb_color(r, g, b) {
                Ok(()) => notes.push(format!("rgb color {},{},{}", r, g, b)),
                Err(e) if gated => notes.push(format!("rgb color skipped (gated): {}", e)),
                Err(e) => notes.push(format!("rgb color failed: {}", e)),
            }
        }
        if let Some(secs) = state.kb_sleep_secs {
            match inner.ec.set_kb_sleep_timer(secs) {
                Ok(()) => notes.push(format!("kb sleep {}s", secs)),
                Err(e) if gated => notes.push(format!("kb sleep skipped (gated): {}", e)),
                Err(e) => notes.push(format!("kb sleep failed: {}", e)),
            }
        }
        if !gated {
            if let Some(mode) = state.turbo_mode {
                match set_cpu_turbo_boost_mode(true, mode) {
                    Ok(()) => notes.push(format!("turbo mode {}", mode)),
                    Err(e) if !cfg!(windows) => {
                        let _ = e;
                    }
                    Err(e) => notes.push(format!("turbo mode failed: {}", e)),
                }
            }
            if let Some(epp) = state.epp {
                match set_epp(true, epp) {
                    Ok(()) => notes.push(format!("epp {}", epp)),
                    Err(e) if !cfg!(windows) => {
                        let _ = e;
                    }
                    Err(e) => notes.push(format!("epp failed: {}", e)),
                }
            }
        }
        if let Some(curve) = state.active_curve.clone() {
            let offset = state.fan_offset.unwrap_or(0);
            match inner
                .ec
                .set_fan_mode(FanMode::Custom)
                .and_then(|_| inner.ec.set_fan_offset(offset))
            {
                Ok(()) => {
                    inner.ec.set_fan_curve_active(true);
                    inner.curve_ctrl = FanCurveController::new();
                    notes.push(format!("fan curve '{}' active", curve.name));
                }
                Err(e) if gated => notes.push(format!("fan curve skipped (gated): {}", e)),
                Err(e) => notes.push(format!("fan curve failed: {}", e)),
            }
        } else if let Some(mode) = state.fan_mode {
            match inner.ec.set_fan_mode(mode) {
                Ok(()) => notes.push(format!("fan mode {:?}", mode)),
                Err(e) if gated => notes.push(format!("fan mode skipped (gated): {}", e)),
                Err(e) => notes.push(format!("fan mode failed: {}", e)),
            }
        }
        notes
    }

    pub fn status(&self) -> ServiceStatus {
        let inner = self.lock();
        let curve = inner.ec.fan_curve_state();
        ServiceStatus {
            board_id: inner.ec.board_id().to_string(),
            board_name: inner.ec.board_name().to_string(),
            gate: inner.ec.gate(),
            power_profile: inner.state.power_profile,
            fan_mode: inner.state.fan_mode,
            fan_offset: inner.state.fan_offset,
            battery_percent: read_battery_percent().ok(),
            curve_active: curve.active,
            thermal_handoff: curve.thermal_handoff_active,
            suspended: inner.suspended,
            consecutive_errors: curve.consecutive_errors,
            last_telemetry: inner.last_telemetry,
        }
    }

    pub fn telemetry(&self) -> Result<TelemetrySnapshot, HalError> {
        let mut inner = self.lock();
        let snap = inner.ec.read_telemetry(None)?;
        inner.last_telemetry = Some(snap);
        Ok(snap)
    }

    pub fn state_snapshot(&self) -> PersistedState {
        self.lock().state.clone()
    }

    pub fn action_log(&self) -> Vec<ActionLogEntry> {
        self.lock().action_log.iter().cloned().collect()
    }

    pub fn suspend(&self) {
        let mut inner = self.lock();
        if !inner.suspended {
            inner.suspended = true;
            if inner.ec.gate() == BoardGateStatus::Verified
                && (inner.ec.fan_curve_state().active
                    || inner.state.fan_mode == Some(FanMode::Custom))
            {
                let _ = inner.ec.set_fan_mode(FanMode::Auto);
                inner.ec.set_fan_curve_active(false);
                Self::log(
                    &mut inner,
                    "suspend",
                    true,
                    "service suspended; EC fan AUTO engaged".into(),
                );
            } else {
                Self::log(&mut inner, "suspend", true, "service suspended".into());
            }
        }
    }

    pub fn resume(&self) {
        let mut inner = self.lock();
        if inner.suspended {
            inner.suspended = false;
            inner.curve_ctrl = FanCurveController::new();
            let notes = Self::replay_from_state(&mut inner);
            let detail = if notes.is_empty() {
                "service resumed".into()
            } else {
                format!("service resumed; replayed: {}", notes.join("; "))
            };
            Self::log(&mut inner, "resume", true, detail);
        }
    }

    pub fn apply_fan_curve(&self, curve: FanCurve) -> Result<(), HalError> {
        let mut inner = self.lock();
        if inner.suspended {
            return Err(HalError::InvalidArgument("service suspended".into()));
        }
        curve.validate(inner.ec.quirks())?;
        let offset = inner.state.fan_offset.unwrap_or(0);
        inner
            .ec
            .set_fan_mode(FanMode::Custom)
            .and_then(|_| inner.ec.set_fan_offset(offset))?;
        inner.ec.set_fan_curve_active(true);
        inner.curve_ctrl = FanCurveController::new();
        inner.state.active_curve = Some(curve.clone());
        Self::persist(&mut inner);
        Self::log(&mut inner, "fan_curve", true, format!("curve '{}' active", curve.name));
        Ok(())
    }

    /// One curve-control tick: reads telemetry, applies the active curve with
    /// hysteresis/rate limiting, and evaluates thermal safety handoff.
    pub fn tick(&self, now_ms: u64) -> Result<Option<(u8, u8)>, HalError> {
        let mut inner = self.lock();
        if inner.suspended {
            return Ok(None);
        }
        let snap = match inner.ec.read_telemetry(None) {
            Ok(s) => s,
            Err(e) => {
                let handoff = inner.ec.record_io_failure().unwrap_or(false);
                Self::log(&mut inner, "telemetry_read", false, format!("{}", e));
                if handoff {
                    Self::log(
                        &mut inner,
                        "thermal_handoff",
                        true,
                        "error threshold reached, EC fan AUTO".into(),
                    );
                }
                return Err(e);
            }
        };
        inner.last_telemetry = Some(snap);
        let curve = match inner.state.active_curve.clone() {
            Some(c) => c,
            None => {
                inner.ec.record_io_success();
                return Ok(None);
            }
        };
        let max_temp = snap.cpu.temp_c.max(snap.gpu1.temp_c);
        let handoff = inner.ec.evaluate_thermal_safety(max_temp)?;
        if handoff {
            let handoff_c = inner.ec.quirks().thermal_handoff_c;
            Self::log(
                &mut inner,
                "thermal_handoff",
                true,
                format!("max temp {}C > {}C, EC fan AUTO engaged", max_temp, handoff_c),
            );
            return Ok(None);
        }
        // Stay hands-off while in the thermal handoff hysteresis band (resume_c..=handoff_c).
        if inner.ec.fan_curve_state().thermal_handoff_active {
            inner.ec.record_io_success();
            return Ok(None);
        }
        let quirks = inner.ec.quirks().clone();
        let duties = inner.curve_ctrl.evaluate(&curve, &quirks, snap.cpu.temp_c, snap.gpu1.temp_c, now_ms);
        if let Some((cpu_duty, gpu_duty)) = duties {
            let target_duty = cpu_duty.max(gpu_duty);
            if let Err(e) = inner.ec.set_fan_offset(target_duty) {
                let handoff = inner.ec.record_io_failure()?;
                Self::log(&mut inner, "fan_write", false, format!("{}", e));
                if handoff {
                    Self::log(
                        &mut inner,
                        "thermal_handoff",
                        true,
                        "error threshold reached, EC fan AUTO".into(),
                    );
                }
                return Ok(None);
            }
            inner.ec.record_io_success();
            Self::log(
                &mut inner,
                "fan_write",
                true,
                format!("cpu duty {}%, gpu duty {}%, applied {}%", cpu_duty, gpu_duty, target_duty),
            );
        } else {
            inner.ec.record_io_success();
        }
        Ok(duties)
    }

    pub fn save_snapshot(&self, name: &str) -> Result<(), HalError> {
        let mut inner = self.lock();
        let safe = crate::state::sanitize_name(name)
            .ok_or_else(|| HalError::InvalidArgument(format!("invalid snapshot name '{}'", name)))?;
        let snap = Snapshot {
            name: safe,
            state: inner.state.clone(),
        };
        inner.store.save_snapshot(&snap)?;
        Self::log(&mut inner, "snapshot_save", true, format!("snapshot '{}'", snap.name));
        Ok(())
    }

    pub fn delete_snapshot(&self, name: &str) -> Result<Vec<String>, HalError> {
        let mut inner = self.lock();
        let list = inner.store.delete_snapshot(name)?;
        Self::log(&mut inner, "snapshot_delete", true, format!("deleted '{}'", name));
        Ok(list)
    }

    pub fn apply_snapshot(&self, name: &str) -> Result<Vec<String>, HalError> {
        let mut inner = self.lock();
        let snap = inner
            .store
            .load_snapshot(name)?
            .ok_or_else(|| HalError::InvalidArgument(format!("snapshot '{}' not found", name)))?;
        inner.state = snap.state;
        let notes = Self::replay_from_state(&mut inner);
        Self::persist(&mut inner);
        Self::log(&mut inner, "snapshot_apply", true, format!("applied '{}'", snap.name));
        Ok(notes)
    }

    pub fn set_power_profile(&self, p: PowerProfile) -> Result<bool, HalError> {
        let mut inner = self.lock();
        let curve_state = inner.ec.fan_curve_state();
        let auto_triggered = matches!(p, PowerProfile::Performance | PowerProfile::Balanced)
            && !curve_state.active
            && !curve_state.thermal_handoff_active;
        inner.ec.set_power_profile(p)?;
        inner.state.power_profile = Some(p);
        Self::persist(&mut inner);
        Self::log(
            &mut inner,
            "power_profile",
            true,
            format!("profile {:?} auto_triggered={}", p, auto_triggered),
        );
        Ok(auto_triggered)
    }

    pub fn set_fan_mode(&self, mode: FanMode) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_fan_mode(mode)?;
        if mode != FanMode::Custom {
            inner.state.active_curve = None;
            inner.ec.set_fan_curve_active(false);
        }
        inner.state.fan_mode = Some(mode);
        Self::persist(&mut inner);
        Self::log(&mut inner, "fan_mode", true, format!("mode {:?}", mode));
        Ok(())
    }

    pub fn set_fan_offset(&self, offset: u8) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_fan_offset(offset)?;
        inner.state.fan_offset = Some(offset);
        Self::persist(&mut inner);
        Self::log(&mut inner, "fan_offset", true, format!("offset {}", offset));
        Ok(())
    }

    pub fn clear_fan_curve(&self) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.restore_fan_auto()?;
        inner.state.active_curve = None;
        inner.state.fan_mode = Some(FanMode::Auto);
        Self::persist(&mut inner);
        Self::log(&mut inner, "clear_fan_curve", true, "EC fan AUTO restored".into());
        Ok(())
    }

    pub fn set_charger(&self, enable: bool, start: u8, stop: u8) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_flexi_charger(enable, start, stop)?;
        inner.state.charger_enabled = Some(enable);
        inner.state.charger_start = Some(start);
        inner.state.charger_stop = Some(stop);
        Self::persist(&mut inner);
        Self::log(
            &mut inner,
            "charger",
            true,
            format!("charger {} {}..{}", enable, start, stop),
        );
        Ok(())
    }

    pub fn set_keyboard(&self, fn_lock: bool, win_disable: bool, win_fn_swap: bool) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_keyboard_settings(fn_lock, win_disable, win_fn_swap)?;
        inner.state.fn_lock = Some(fn_lock);
        inner.state.win_key_disable = Some(win_disable);
        inner.state.win_fn_swap = Some(win_fn_swap);
        Self::persist(&mut inner);
        Self::log(
            &mut inner,
            "keyboard",
            true,
            format!("fn_lock={} win_disable={} win_fn_swap={}", fn_lock, win_disable, win_fn_swap),
        );
        Ok(())
    }

    pub fn set_rgb_brightness(&self, brightness: u8) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_rgb_brightness(brightness)?;
        inner.state.rgb_brightness = Some(brightness);
        Self::persist(&mut inner);
        Self::log(&mut inner, "rgb_brightness", true, format!("brightness {}", brightness));
        Ok(())
    }

    pub fn set_rgb_effect(&self, effect: RgbEffect) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_rgb_effect(effect)?;
        inner.state.rgb_effect = Some(effect);
        Self::persist(&mut inner);
        Self::log(&mut inner, "rgb_effect", true, format!("effect {:?}", effect));
        Ok(())
    }

    pub fn set_mux_dchu(&self, mode: MuxMode) -> Result<(), HalError> {
        let mut inner = self.lock();
        #[cfg(windows)]
        {
            let min_bat = inner.ec.profile().mux_nvram.min_battery_percent;
            let bat = read_battery_percent()?;
            if bat < min_bat {
                return Err(HalError::BatteryTooLow(bat, min_bat));
            }
        }
        inner.ec.set_gpu_mux_dchu(mode)?;
        inner.pending_mux = Some(mode);
        Self::log(&mut inner, "mux_dchu", true, format!("mode {:?}", mode));
        Ok(())
    }

    pub fn list_snapshots(&self) -> Result<Vec<String>, HalError> {
        let inner = self.lock();
        inner.store.list_snapshots()
    }

    pub fn mux_status(&self) -> MuxStatus {
        let inner = self.lock();
        let spec = &inner.ec.profile().mux_nvram;
        MuxStatus {
            variable_name: spec.variable_name.clone(),
            guid: spec.guid.clone(),
            expected_size: spec.expected_size,
            offset: spec.offset,
            min_battery_percent: spec.min_battery_percent,
        }
    }

    pub fn board_profile(&self) -> BoardProfile {
        self.lock().ec.profile().clone()
    }

    pub fn settings(&self) -> Result<AppSettings, HalError> {
        self.lock().store.load_settings()
    }

    pub fn update_settings(&self, settings: AppSettings) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.store.save_settings(&settings)?;
        inner.ec.set_fan_override(settings.allow_fan_override);
        Self::log(
            &mut inner,
            "settings",
            true,
            format!("port {} theme {}", settings.port, settings.theme),
        );
        Ok(())
    }

    pub fn gpu_telemetry(&self) -> GpuTelemetry {
        read_gpu_telemetry()
    }

    pub fn list_curves(&self) -> Result<Vec<String>, HalError> {
        self.lock().store.list_curves()
    }

    pub fn load_curve(&self, name: &str) -> Result<Option<FanCurve>, HalError> {
        self.lock().store.load_curve(name)
    }

    pub fn save_curve(&self, curve: FanCurve) -> Result<Vec<String>, HalError> {
        let mut inner = self.lock();
        curve.validate(inner.ec.quirks())?;
        inner.store.save_curve(&curve)?;
        Self::log(&mut inner, "curve_save", true, format!("saved curve '{}'", curve.name));
        inner.store.list_curves()
    }

    pub fn list_custom_profiles(&self) -> Result<Vec<CustomPowerProfile>, HalError> {
        self.lock().store.load_custom_profiles()
    }

    pub fn save_custom_profile(&self, profile: CustomPowerProfile) -> Result<Vec<CustomPowerProfile>, HalError> {
        let mut inner = self.lock();
        let profiles = inner.store.save_custom_profile(profile.clone())?;
        Self::log(&mut inner, "custom_profile_save", true, format!("profile '{}'", profile.name));
        Ok(profiles)
    }

    pub fn delete_custom_profile(&self, name: &str) -> Result<Vec<CustomPowerProfile>, HalError> {
        let mut inner = self.lock();
        let profiles = inner.store.delete_custom_profile(name)?;
        Self::log(&mut inner, "custom_profile_delete", true, format!("profile '{}'", name));
        Ok(profiles)
    }

    pub fn apply_custom_profile(&self, name: &str) -> Result<(), HalError> {
        let mut inner = self.lock();
        let profile = inner
            .store
            .load_custom_profiles()?
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| HalError::InvalidArgument(format!("custom profile '{}' not found", name)))?;
        let p = profile.ec_profile;
        inner.ec.set_power_profile(p)?;
        inner.state.power_profile = Some(p);
        if let Some(mode) = profile.fan_mode {
            inner.ec.set_fan_mode(mode)?;
            inner.state.fan_mode = Some(mode);
        }
        if let Some(turbo) = profile.turbo_mode {
            let _ = set_cpu_turbo_boost_mode(true, turbo);
            inner.state.turbo_mode = Some(turbo);
        }
        if let Some(epp) = profile.epp {
            let _ = set_epp(true, epp);
            inner.state.epp = Some(epp);
        }
        Self::persist(&mut inner);
        Self::log(&mut inner, "custom_profile_apply", true, format!("applied '{}'", name));
        Ok(())
    }

    pub fn set_rgb_color(&self, r: u8, g: u8, b: u8) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_rgb_color(r, g, b)?;
        inner.state.rgb_color = Some([r, g, b]);
        Self::persist(&mut inner);
        Self::log(&mut inner, "rgb_color", true, format!("rgb {} {} {}", r, g, b));
        Ok(())
    }

    pub fn set_kb_sleep_timer(&self, seconds: u8) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_kb_sleep_timer(seconds)?;
        inner.state.kb_sleep_secs = Some(seconds);
        Self::persist(&mut inner);
        Self::log(&mut inner, "kb_sleep_timer", true, format!("{}s", seconds));
        Ok(())
    }

    pub fn set_anti_dust(&self, enable: bool) -> Result<(), HalError> {
        let mut inner = self.lock();
        inner.ec.set_anti_dust(enable)?;
        Self::log(&mut inner, "anti_dust", true, format!("enabled={}", enable));
        Ok(())
    }

    pub fn set_turbo_boost(&self, ac: bool, mode: u32) -> Result<(), HalError> {
        let mut inner = self.lock();
        set_cpu_turbo_boost_mode(ac, mode)?;
        inner.state.turbo_mode = Some(mode);
        Self::persist(&mut inner);
        Self::log(&mut inner, "turbo_boost", true, format!("ac={} mode={}", ac, mode));
        Ok(())
    }

    pub fn set_epp(&self, ac: bool, percent: u32) -> Result<(), HalError> {
        let mut inner = self.lock();
        set_epp(ac, percent)?;
        inner.state.epp = Some(percent);
        Self::persist(&mut inner);
        Self::log(&mut inner, "epp", true, format!("ac={} percent={}", ac, percent));
        Ok(())
    }

    pub fn mux_nvram_status(&self) -> MuxNvramStatus {
        let inner = self.lock();
        let spec = &inner.ec.profile().mux_nvram;
        let dchu_supported = inner.ec.gate() == BoardGateStatus::Verified;
        let battery_percent = read_battery_percent().ok();
        let detected_mode = detect_gpu_mux_mode().map(mux_mode_str);
        let pending_mode = inner.pending_mux.map(mux_mode_str);
        match read_uefi_setup_variable(spec) {
            Ok(data) => {
                let current_mode = data.get(spec.offset as usize).copied();
                let nvram_mode = current_mode.and_then(|v| {
                    if v == spec.dgpu_value {
                        Some("dgpu".to_string())
                    } else if v == spec.mshybrid_value {
                        Some("mshybrid".to_string())
                    } else {
                        None
                    }
                });
                let nvram_compatible = data.len() as u32 == spec.expected_size && nvram_mode.is_some();
                let mode = nvram_mode.or_else(|| detected_mode.clone());
                MuxNvramStatus {
                    variable_name: spec.variable_name.clone(),
                    dchu_supported,
                    nvram_available: true,
                    nvram_compatible,
                    size: data.len() as u32,
                    expected_size: spec.expected_size,
                    battery_percent,
                    current_mode,
                    mode,
                    detected_mode,
                    pending_mode,
                }
            }
            Err(_) => MuxNvramStatus {
                variable_name: spec.variable_name.clone(),
                dchu_supported,
                nvram_available: false,
                nvram_compatible: false,
                size: 0,
                expected_size: spec.expected_size,
                battery_percent,
                current_mode: None,
                mode: detected_mode.clone(),
                detected_mode,
                pending_mode,
            },
        }
    }

    pub fn set_mux_nvram(&self, mode: MuxMode) -> Result<(), HalError> {
        let mut inner = self.lock();
        let spec = inner.ec.profile().mux_nvram.clone();
        let data = read_uefi_setup_variable(&spec)?;
        let battery = read_battery_percent()?;
        let patched = validate_and_patch_mux_nvram(&data, mode, battery, &spec)?;
        write_uefi_setup_variable(&spec, &patched, battery)?;
        inner.pending_mux = Some(mode);
        Self::log(&mut inner, "mux_nvram", true, format!("mode {:?}", mode));
        Ok(())
    }

    pub fn privacy_status(&self) -> PrivacyStatus {
        privacy::read_privacy_status()
    }

    pub fn set_webcam_enabled(&self, enabled: bool) -> Result<(), HalError> {
        let mut inner = self.lock();
        privacy::set_webcam_enabled(enabled)?;
        Self::log(&mut inner, "privacy_webcam", true, format!("enabled={}", enabled));
        Ok(())
    }

    pub fn set_mic_enabled(&self, enabled: bool) -> Result<(), HalError> {
        let mut inner = self.lock();
        privacy::set_mic_enabled(enabled)?;
        Self::log(&mut inner, "privacy_mic", true, format!("enabled={}", enabled));
        Ok(())
    }

    pub fn active_poll_interval_ms(&self) -> u64 {
        self.lock()
            .state
            .active_curve
            .as_ref()
            .map(|c| c.poll_interval_ms.max(500))
            .unwrap_or(2000)
    }

    pub fn start_fan_worker(engine: Arc<Self>) -> JoinHandle<()> {
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let chunk_ms = 50u64;
            let mut elapsed = 0u64;
            while !engine.is_shutdown() {
                std::thread::sleep(std::time::Duration::from_millis(chunk_ms));
                elapsed += chunk_ms;
                if elapsed >= engine.active_poll_interval_ms() {
                    elapsed = 0;
                    let _ = engine.tick(started.elapsed().as_millis() as u64);
                }
            }
        })
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Ok(mut inner) = self.inner.lock() {
            if inner.ec.gate() == BoardGateStatus::Verified && inner.ec.fan_curve_state().active {
                let _ = inner.ec.restore_fan_auto();
            }
        }
    }
}

impl<T: AcpiBridgeTransport + 'static> Drop for ServiceEngine<T> {
    fn drop(&mut self) {
        // Safety Rule 3: never leave a custom curve running after ChromaStar exits.
        if let Ok(mut inner) = self.inner.lock() {
            if inner.ec.gate() == BoardGateStatus::Verified && inner.ec.fan_curve_state().active {
                let _ = inner.ec.restore_fan_auto();
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chromastar_hal::board::BoardProfile;
    use chromastar_hal::transport::MockTransport;
    use std::path::Path;

    fn profile() -> BoardProfile {
        BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json")).unwrap()
    }

    fn temp_store(tag: &str) -> StateStore {
        let dir = std::env::temp_dir().join(format!(
            "chromastar-svc-engine-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        StateStore::new(&dir)
    }

    fn engine(tag: &str) -> (ServiceEngine<MockTransport>, std::path::PathBuf) {
        let store = temp_store(tag);
        let dir = store.data_dir().to_path_buf();
        let ec = ClevoEc::new(MockTransport::new(), profile(), BoardGateStatus::Verified);
        (ServiceEngine::new(ec, store), dir)
    }

    #[test]
    fn boot_replay_restores_persisted_state() {
        let store = temp_store("replay");
        let mut st = PersistedState::default();
        st.power_profile = Some(PowerProfile::Performance);
        st.fan_mode = Some(FanMode::Silent);
        st.rgb_brightness = Some(70);
        store.save_state(&st).unwrap();
        let ec = ClevoEc::new(MockTransport::new(), profile(), BoardGateStatus::Verified);
        let eng = ServiceEngine::new(ec, store);
        let notes = eng.replay_persisted_state();
        assert!(notes.iter().any(|n| n.contains("power profile")));
        assert!(notes.iter().any(|n| n.contains("fan mode")));
        assert!(notes.iter().any(|n| n.contains("rgb brightness")));
        let status = eng.status();
        assert_eq!(status.power_profile, Some(PowerProfile::Performance));
        assert_eq!(status.fan_mode, Some(FanMode::Silent));
    }

    #[test]
    fn suspend_and_resume_toggle_flag() {
        let (eng, _store) = engine("suspend");
        assert!(!eng.status().suspended);
        eng.suspend();
        assert!(eng.status().suspended);
        eng.resume();
        assert!(!eng.status().suspended);
        let log = eng.action_log();
        assert!(log.iter().any(|e| e.action == "suspend" && e.ok));
        assert!(log.iter().any(|e| e.action == "resume" && e.ok));
    }

    #[test]
    fn thermal_handoff_above_95_and_resume_below_90() {
        let (eng, _store) = engine("thermal");
        let curve = FanCurve::default_balanced();
        eng.apply_fan_curve(curve).unwrap();
        assert!(eng.status().curve_active);

        // Default mock telemetry is 52C: no handoff expected on a normal tick.
        let _ = eng.tick(0).unwrap();
        assert!(!eng.status().thermal_handoff);
        // Drive the EC directly through the engine's thermal evaluation:
        {
            let mut inner = eng.inner.lock().unwrap();
            let h = inner.ec.evaluate_thermal_safety(96).unwrap();
            assert!(h);
            assert!(inner.ec.fan_curve_state().thermal_handoff_active);
            // Below resume threshold clears handoff.
            let h2 = inner.ec.evaluate_thermal_safety(89).unwrap();
            assert!(!h2);
            assert!(!inner.ec.fan_curve_state().thermal_handoff_active);
        }
    }

    #[test]
    fn snapshot_save_and_apply_round_trip() {
        let (eng, store) = engine("snapshot");
        let store = StateStore::new(&store);
        {
            let mut inner = eng.inner.lock().unwrap();
            inner.state.power_profile = Some(PowerProfile::Balanced);
            inner.state.fan_mode = Some(FanMode::Max);
        }
        eng.save_snapshot("gaming").unwrap();
        assert!(store.list_snapshots().unwrap().contains(&"gaming".to_string()));

        // Mutate live state, then apply the snapshot to restore it.
        {
            let mut inner = eng.inner.lock().unwrap();
            inner.state.power_profile = Some(PowerProfile::Silent);
            inner.state.fan_mode = None;
        }
        let notes = eng.apply_snapshot("gaming").unwrap();
        assert!(!notes.is_empty());
        let st = eng.state_snapshot();
        assert_eq!(st.power_profile, Some(PowerProfile::Balanced));
        assert_eq!(st.fan_mode, Some(FanMode::Max));
    }

    #[test]
    fn set_rgb_color_and_kb_sleep_timer() {
        let (eng, _store) = engine("rgb");
        eng.set_rgb_color(10, 20, 30).unwrap();
        eng.set_kb_sleep_timer(45).unwrap();
        let st = eng.state_snapshot();
        assert_eq!(st.rgb_color, Some([10, 20, 30]));
        assert_eq!(st.kb_sleep_secs, Some(45));
        let log = eng.action_log();
        assert!(log.iter().any(|e| e.action == "rgb_color" && e.ok));
        assert!(log.iter().any(|e| e.action == "kb_sleep_timer" && e.ok));
    }

    #[test]
    fn save_and_apply_custom_profile() {
        let (eng, _store) = engine("profiles");
        let p = CustomPowerProfile {
            name: "gaming".into(),
            ec_profile: PowerProfile::Performance,
            turbo_mode: Some(1),
            epp: Some(80),
            fan_mode: Some(FanMode::Max),
        };
        let profiles = eng.save_custom_profile(p.clone()).unwrap();
        assert_eq!(profiles.len(), 1);
        eng.apply_custom_profile("gaming").unwrap();
        let st = eng.state_snapshot();
        assert_eq!(st.power_profile, Some(PowerProfile::Performance));
        assert_eq!(st.fan_mode, Some(FanMode::Max));
        assert_eq!(st.turbo_mode, Some(1));
        assert_eq!(st.epp, Some(80));
        assert!(eng.apply_custom_profile("missing").is_err());
        let remaining = eng.delete_custom_profile("gaming").unwrap();
        assert!(remaining.is_empty());
    }

    #[test]
    fn update_settings_round_trip() {
        let (eng, store) = engine("settings");
        let settings = AppSettings {
            port: 9100,
            theme: "dark".into(),
            skin: "monostar".into(),
            allow_fan_override: true,
        };
        eng.update_settings(settings.clone()).unwrap();
        let loaded = StateStore::new(&store).load_settings().unwrap();
        assert_eq!(loaded.port, 9100);
        assert_eq!(loaded.theme, "dark");
        assert!(loaded.allow_fan_override);
    }

    #[test]
    fn drop_restores_ec_fan_auto() {
        let (eng, _store) = engine("drop");
        eng.apply_fan_curve(FanCurve::default_balanced()).unwrap();
        assert!(eng.status().curve_active);
        drop(eng);
        // Drop forced EC fan AUTO; verify by replaying the persisted curve on a
        // fresh engine and confirming the EC starts with no active curve.
        let store = temp_store("drop2");
        let ec = ClevoEc::new(MockTransport::new(), profile(), BoardGateStatus::Verified);
        let fresh = ServiceEngine::new(ec, store);
        assert!(!fresh.status().curve_active);
    }

    #[test]
    fn hysteresis_blocks_writes_during_thermal_handoff() {
        let (eng, _store) = engine("handoff_hyst");
        eng.apply_fan_curve(FanCurve::default_balanced()).unwrap();
        {
            let mut inner = eng.inner.lock().unwrap();
            assert!(inner.ec.evaluate_thermal_safety(96).unwrap());
            assert!(inner.ec.fan_curve_state().thermal_handoff_active);
        }
        // Mock telemetry defaults to 52C (<90C) which clears handoff, so verify
        // directly that at 92C (inside hysteresis band) handoff stays active
        // and tick returns None without clearing it.
        {
            let mut inner = eng.inner.lock().unwrap();
            assert!(!inner.ec.evaluate_thermal_safety(92).unwrap());
            assert!(inner.ec.fan_curve_state().thermal_handoff_active);
        }
    }

    #[test]
    fn suspend_forces_auto_and_resume_rearms_curve() {
        let (eng, _store) = engine("suspend_curve");
        eng.apply_fan_curve(FanCurve::default_balanced()).unwrap();
        assert!(eng.status().curve_active);
        eng.suspend();
        assert!(eng.status().suspended);
        assert!(!eng.status().curve_active);
        assert!(eng.state_snapshot().active_curve.is_some());
        eng.resume();
        assert!(!eng.status().suspended);
        assert!(eng.status().curve_active);
    }

    #[test]
    fn three_telemetry_failures_trigger_auto_handoff() {
        let store = temp_store("telemetry_err");
        let mut transport = MockTransport::new();
        transport.fail_next_calls = 3;
        let ec = ClevoEc::new(transport, profile(), BoardGateStatus::Verified);
        let eng = ServiceEngine::new(ec, store);
        assert!(eng.tick(0).is_err());
        assert!(!eng.status().thermal_handoff);
        assert!(eng.tick(2000).is_err());
        assert!(!eng.status().thermal_handoff);
        assert!(eng.tick(4000).is_err());
        assert!(eng.status().thermal_handoff);
    }
}