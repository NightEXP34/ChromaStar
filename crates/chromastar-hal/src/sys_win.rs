use crate::board::{MuxNvramSpec, SmbiosInfo};
use crate::error::HalError;

pub fn parse_smbios_raw_table(raw: &[u8]) -> Result<SmbiosInfo, HalError> {
    if raw.len() < 8 {
        return Err(HalError::Protocol("RawSMBIOSData header too short".into()));
    }
    let length = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    if raw.len() < 8 + length {
        return Err(HalError::Protocol("RawSMBIOSData length field exceeds buffer".into()));
    }
    let table = &raw[8..8 + length];

    let mut info = SmbiosInfo::default();
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let r#type = table[pos];
        let formatted_len = table[pos + 1] as usize;
        if formatted_len < 4 {
            break;
        }
        let str_base = pos + formatted_len;
        let read_string = |idx: u8| -> String {
            if idx == 0 {
                return String::new();
            }
            let mut p = str_base;
            let mut cur = 1u8;
            while p < table.len() {
                if cur == idx {
                    let end = table[p..]
                        .iter()
                        .position(|&b| b == 0)
                        .map(|i| p + i)
                        .unwrap_or(table.len());
                    return String::from_utf8_lossy(&table[p..end]).into_owned();
                }
                let end = table[p..]
                    .iter()
                    .position(|&b| b == 0)
                    .map(|i| p + i)
                    .unwrap_or(table.len());
                p = end + 1;
                cur += 1;
            }
            String::new()
        };
        match r#type {
            0 => {
                if formatted_len > 4 {
                    info.bios_vendor = read_string(table[pos + 4]);
                }
            }
            1 => {
                if formatted_len > 5 {
                    info.system_product = read_string(table[pos + 5]);
                }
            }
            2 => {
                if formatted_len > 5 {
                    info.baseboard_product = read_string(table[pos + 5]);
                }
            }
            _ => {}
        }
        if r#type == 127 {
            break;
        }
        let mut sp = str_base;
        if sp >= table.len() || table[sp] == 0 {
            pos = sp + 2;
        } else {
            loop {
                let end = table[sp..]
                    .iter()
                    .position(|&b| b == 0)
                    .map(|i| sp + i)
                    .unwrap_or(table.len());
                sp = end + 1;
                if sp >= table.len() || table[sp] == 0 {
                    break;
                }
            }
            pos = sp + 1;
        }
        if pos + 4 > table.len() {
            break;
        }
        // Skip any padding bytes to align to next structure
        while pos + 4 <= table.len() && table[pos] == 0 && table[pos + 1] == 0 {
            pos += 1;
        }
    }
    Ok(info)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PowerSettingsSummary {
    pub active_scheme_guid: String,
    pub turbo_boost_supported: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GpuTelemetry {
    pub available: bool,
    pub d3cold_suspended: bool,
    pub name: Option<String>,
    pub temp_c: Option<u32>,
    pub utilization_pct: Option<u32>,
    pub power_mw: Option<u32>,
    pub source: String,
}

#[cfg(not(windows))]
pub fn read_windows_smbios() -> Result<SmbiosInfo, HalError> {
    Err(HalError::DeviceNotFound(
        "SMBIOS raw table read requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn read_battery_percent() -> Result<u8, HalError> {
    Err(HalError::DeviceNotFound(
        "battery status read requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn read_uefi_setup_variable(_spec: &MuxNvramSpec) -> Result<Vec<u8>, HalError> {
    Err(HalError::DeviceNotFound(
        "UEFI variable read requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn write_uefi_setup_variable(
    _spec: &MuxNvramSpec,
    _data: &[u8],
    _battery_percent: u8,
) -> Result<(), HalError> {
    Err(HalError::DeviceNotFound(
        "UEFI variable write requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn set_cpu_turbo_boost_mode(_ac: bool, _mode: u32) -> Result<(), HalError> {
    Err(HalError::DeviceNotFound(
        "power scheme writes require Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn set_epp(_ac: bool, _percent: u32) -> Result<(), HalError> {
    Err(HalError::DeviceNotFound(
        "power scheme writes require Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn read_power_settings_summary() -> Result<PowerSettingsSummary, HalError> {
    Err(HalError::DeviceNotFound(
        "power settings read requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn read_gpu_telemetry() -> GpuTelemetry {
    GpuTelemetry {
        available: false,
        d3cold_suspended: false,
        name: None,
        temp_c: None,
        utilization_pct: None,
        power_mw: None,
        source: "unavailable".into(),
    }
}
#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;

    const RSMB: u32 = 0x5253_4D42; // 'RSMB'

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemFirmwareTable(provider: u32, table: u32, buffer: *mut c_void, size: u32) -> u32;
        fn GetSystemPowerStatus(status: *mut SYSTEM_POWER_STATUS) -> i32;
        fn GetFirmwareEnvironmentVariableW(
            name: *const u16,
            guid: *const u16,
            buffer: *mut c_void,
            size: u32,
        ) -> u32;
        fn SetFirmwareEnvironmentVariableW(
            name: *const u16,
            guid: *const u16,
            buffer: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(handle: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut i64) -> i32;
        fn AdjustTokenPrivileges(
            token: *mut c_void,
            disable_all: i32,
            state: *const TOKEN_PRIVILEGES,
            len: u32,
            prev: *mut c_void,
            prev_len: u32,
        ) -> i32;
    }

    #[link(name = "powrprof")]
    extern "system" {
        fn PowerGetActiveScheme(root: *mut c_void, scheme: *mut *mut u32) -> u32;
        fn PowerWriteACValueIndex(
            root: *mut c_void,
            scheme: *const u32,
            subgroup: *const u32,
            setting: *const u32,
            value: *const u32,
        ) -> u32;
        fn PowerWriteDCValueIndex(
            root: *mut c_void,
            scheme: *const u32,
            subgroup: *const u32,
            setting: *const u32,
            value: *const u32,
        ) -> u32;
        fn PowerSetActiveScheme(root: *mut c_void, scheme: *const u32) -> u32;
    }

    #[repr(C)]
    struct SYSTEM_POWER_STATUS {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        battery_time_remaining: u32,
        battery_full_charge_capacity: u32,
        battery_charge_capacity: u32,
        battery_discharge_rate: u32,
        reserved: u32,
    }

    #[repr(C)]
    struct TOKEN_PRIVILEGES {
        count: u32,
        luid: i64,
        attributes: u32,
    }

    fn enable_se_system_environment() {
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(-1isize as *mut c_void, 0x0028, &mut token) == 0 {
                return;
            }
            let name: Vec<u16> = "SeSystemEnvironmentPrivilege".encode_utf16().chain([0]).collect();
            let mut luid: i64 = 0;
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) == 0 {
                return;
            }
            let tp = TOKEN_PRIVILEGES {
                count: 1,
                luid,
                attributes: 2,
            };
            AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), 0);
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn read_windows_smbios() -> Result<SmbiosInfo, HalError> {
        let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
        if size == 0 {
            return Err(HalError::DeviceNotFound("GetSystemFirmwareTable size query failed".into()));
        }
        let mut buf = vec![0u8; size as usize];
        let read = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr() as *mut c_void, size) };
        if read == 0 {
            return Err(HalError::DeviceNotFound("GetSystemFirmwareTable read failed".into()));
        }
        parse_smbios_raw_table(&buf)
    }

    pub fn read_battery_percent() -> Result<u8, HalError> {
        let mut status = SYSTEM_POWER_STATUS {
            ac_line_status: 0,
            battery_flag: 0,
            battery_life_percent: 0,
            battery_time_remaining: 0,
            battery_full_charge_capacity: 0,
            battery_charge_capacity: 0,
            battery_discharge_rate: 0,
            reserved: 0,
        };
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        if ok == 0 {
            return Err(HalError::DeviceNotFound("GetSystemPowerStatus failed".into()));
        }
        if status.battery_flag & 0x80 != 0 {
            return Err(HalError::DeviceNotFound("battery status unknown".into()));
        }
        Ok(status.battery_life_percent)
    }

    pub fn read_uefi_setup_variable(spec: &MuxNvramSpec) -> Result<Vec<u8>, HalError> {
        enable_se_system_environment();
        let name = wide(&spec.variable_name);
        let guid = wide(&spec.guid);
        let size = unsafe {
            GetFirmwareEnvironmentVariableW(name.as_ptr(), guid.as_ptr(), std::ptr::null_mut(), 0)
        };
        if size == 0 {
            return Err(HalError::DeviceNotFound("Setup variable size query failed".into()));
        }
        let mut buf = vec![0u8; size as usize];
        let read = unsafe {
            GetFirmwareEnvironmentVariableW(
                name.as_ptr(),
                guid.as_ptr(),
                buf.as_mut_ptr() as *mut c_void,
                size,
            )
        };
        if read == 0 {
            return Err(HalError::DeviceNotFound("Setup variable read failed".into()));
        }
        Ok(buf)
    }

    pub fn write_uefi_setup_variable(
        spec: &MuxNvramSpec,
        data: &[u8],
        battery_percent: u8,
    ) -> Result<(), HalError> {
        let mode = match data.get(spec.offset as usize) {
            Some(&v) if v == spec.mshybrid_value => crate::ec::MuxMode::MsHybrid,
            Some(&v) if v == spec.dgpu_value => crate::ec::MuxMode::DgpuOnly,
            _ => return Err(HalError::NvramValidation("unknown MUX value at offset".into())),
        };
        let patched = crate::ec::validate_and_patch_mux_nvram(data, mode, battery_percent, spec)?;
        enable_se_system_environment();
        let name = wide(&spec.variable_name);
        let guid = wide(&spec.guid);
        let ok = unsafe {
            SetFirmwareEnvironmentVariableW(
                name.as_ptr(),
                guid.as_ptr(),
                patched.as_ptr() as *const c_void,
                patched.len() as u32,
            )
        };
        if ok == 0 {
            return Err(HalError::NvramValidation("SetFirmwareEnvironmentVariableW failed".into()));
        }
        let read_back = read_uefi_setup_variable(spec)?;
        if read_back != patched {
            return Err(HalError::NvramValidation("Setup variable read-back mismatch".into()));
        }
        Ok(())
    }

    // SUB_PROCESSOR {54533251-82be-4824-96c1-47b60b740d00}, first DWORD of the GUID.
    const SUB_PROCESSOR: u32 = 0x5453_3251;
    // PERFBOOSTMODE {be337238-...}, first DWORD.
    const PERFBOOSTMODE: u32 = 0xBE33_7238;
    // PERFEPP {36687f9e-...}, first DWORD.
    const PERFEPP: u32 = 0x3668_7F9E;

    fn with_scheme<T>(f: impl FnOnce(*mut u32) -> Result<T, HalError>) -> Result<T, HalError> {
        let mut scheme: *mut u32 = std::ptr::null_mut();
        let res = unsafe { PowerGetActiveScheme(std::ptr::null_mut(), &mut scheme) };
        if res != 0 || scheme.is_null() {
            return Err(HalError::DeviceNotFound(format!(
                "PowerGetActiveScheme failed: {}",
                res
            )));
        }
        f(scheme)
    }

    fn write_value(ac: bool, scheme: *const u32, setting: u32, value: u32) -> Result<(), HalError> {
        let res = unsafe {
            if ac {
                PowerWriteACValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &SUB_PROCESSOR,
                    &setting,
                    &value,
                )
            } else {
                PowerWriteDCValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &SUB_PROCESSOR,
                    &setting,
                    &value,
                )
            }
        };
        if res != 0 {
            return Err(HalError::DeviceNotFound(format!(
                "PowerWrite{}ValueIndex failed: {}",
                if ac { "AC" } else { "DC" },
                res
            )));
        }
        Ok(())
    }

    pub fn set_cpu_turbo_boost_mode(ac: bool, mode: u32) -> Result<(), HalError> {
        with_scheme(|scheme| {
            write_value(ac, scheme, PERFBOOSTMODE, mode)?;
            let res = unsafe { PowerSetActiveScheme(std::ptr::null_mut(), scheme) };
            if res != 0 {
                return Err(HalError::DeviceNotFound(format!(
                    "PowerSetActiveScheme failed: {}",
                    res
                )));
            }
            Ok(())
        })
    }

    pub fn set_epp(ac: bool, percent: u32) -> Result<(), HalError> {
        with_scheme(|scheme| {
            write_value(ac, scheme, PERFEPP, percent)?;
            let res = unsafe { PowerSetActiveScheme(std::ptr::null_mut(), scheme) };
            if res != 0 {
                return Err(HalError::DeviceNotFound(format!(
                    "PowerSetActiveScheme failed: {}",
                    res
                )));
            }
            Ok(())
        })
    }

    pub fn read_power_settings_summary() -> Result<PowerSettingsSummary, HalError> {
        Err(HalError::DeviceNotFound(
            "power settings summary not implemented on this build".into(),
        ))
    }

    pub fn read_gpu_telemetry() -> GpuTelemetry {
        GpuTelemetry {
            available: false,
            d3cold_suspended: false,
            name: None,
            temp_c: None,
            utilization_pct: None,
            power_mw: None,
            source: "nvml-not-linked".into(),
        }
    }
}

#[cfg(windows)]
pub use win::{
    read_battery_percent, read_gpu_telemetry, read_power_settings_summary, read_uefi_setup_variable,
    read_windows_smbios, set_cpu_turbo_boost_mode, set_epp, write_uefi_setup_variable,
};
