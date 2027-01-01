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

/// Classifies the active GPU MUX topology from present Display-class PnP IDs.
pub fn classify_mux_from_display_ids(ids: &[String]) -> Option<crate::ec::MuxMode> {
    let mut has_nvidia = false;
    let mut has_igpu = false;
    for id in ids {
        let up = id.to_ascii_uppercase();
        if up.contains("VEN_10DE") {
            has_nvidia = true;
        }
        if up.contains("VEN_8086") || up.contains("VEN_1002") {
            has_igpu = true;
        }
    }
    if has_nvidia && has_igpu {
        Some(crate::ec::MuxMode::MsHybrid)
    } else if has_nvidia {
        Some(crate::ec::MuxMode::DgpuOnly)
    } else {
        None
    }
}

/// Parses `PD_MostRecentPowerState` (offset +4, u32) from `CM_POWER_DATA`.
/// `PowerDeviceD0=1`, `D1=2`, `D2=3`, `D3=4`. Returns `Some(true)` when in D3.
pub fn parse_d3_from_power_data(buf: &[u8]) -> Option<bool> {
    if buf.len() < 8 {
        return None;
    }
    let state = u32::from_le_bytes(buf[4..8].try_into().unwrap());
    if state == 0 {
        None
    } else {
        Some(state >= 4)
    }
}

#[cfg(not(windows))]
pub fn detect_gpu_mux_mode() -> Option<crate::ec::MuxMode> {
    None
}

#[cfg(not(windows))]
pub fn is_nvidia_dgpu_in_d3() -> bool {
    false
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

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    fn format_guid(g: &Guid) -> String {
        format!(
            "{{{:08x}-{:04x}-{:04x}-{:04x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
            g.data1,
            g.data2,
            g.data3,
            u16::from_be_bytes([g.data4[0], g.data4[1]]),
            g.data4[2],
            g.data4[3],
            g.data4[4],
            g.data4[5],
            g.data4[6],
            g.data4[7]
        )
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemFirmwareTable(provider: u32, table: u32, buffer: *mut c_void, size: u32) -> u32;
        fn GetSystemPowerStatus(status: *mut SYSTEM_POWER_STATUS) -> i32;
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetLastError() -> u32;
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
        fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut Luid) -> i32;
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
        fn PowerGetActiveScheme(root: *mut c_void, scheme: *mut *mut Guid) -> u32;
        fn PowerReadACValueIndex(
            root: *mut c_void,
            scheme: *const Guid,
            subgroup: *const Guid,
            setting: *const Guid,
            value: *mut u32,
        ) -> u32;
        fn PowerWriteACValueIndex(
            root: *mut c_void,
            scheme: *const Guid,
            subgroup: *const Guid,
            setting: *const Guid,
            value: u32,
        ) -> u32;
        fn PowerWriteDCValueIndex(
            root: *mut c_void,
            scheme: *const Guid,
            subgroup: *const Guid,
            setting: *const Guid,
            value: u32,
        ) -> u32;
        fn PowerSetActiveScheme(root: *mut c_void, scheme: *const Guid) -> u32;
    }

    #[repr(C)]
    struct SYSTEM_POWER_STATUS {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    struct TOKEN_PRIVILEGES {
        count: u32,
        luid: Luid,
        attributes: u32,
    }

    fn enable_se_system_environment() {
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(-1isize as *mut c_void, 0x0028, &mut token) == 0 {
                return;
            }
            let name: Vec<u16> = "SeSystemEnvironmentPrivilege".encode_utf16().chain([0]).collect();
            let mut luid = Luid {
                low_part: 0,
                high_part: 0,
            };
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0 {
                let tp = TOKEN_PRIVILEGES {
                    count: 1,
                    luid,
                    attributes: 2,
                };
                AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), 0);
            }
            CloseHandle(token);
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
            system_status_flag: 0,
            battery_life_time: 0,
            battery_full_life_time: 0,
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
        let cap = (spec.expected_size as usize).max(4096);
        let mut buf = vec![0u8; cap];
        let read = unsafe {
            GetFirmwareEnvironmentVariableW(
                name.as_ptr(),
                guid.as_ptr(),
                buf.as_mut_ptr() as *mut c_void,
                cap as u32,
            )
        };
        if read == 0 {
            let err = unsafe { GetLastError() };
            return Err(HalError::DeviceNotFound(format!(
                "Setup variable read failed (err {})",
                err
            )));
        }
        buf.truncate(read as usize);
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
            let err = unsafe { GetLastError() };
            return Err(HalError::NvramValidation(format!(
                "SetFirmwareEnvironmentVariableW failed (err {})",
                err
            )));
        }
        let read_back = read_uefi_setup_variable(spec)?;
        if read_back != patched {
            return Err(HalError::NvramValidation("Setup variable read-back mismatch".into()));
        }
        Ok(())
    }

    const SUB_PROCESSOR: Guid = Guid {
        data1: 0x5453_3251,
        data2: 0x82be,
        data3: 0x4824,
        data4: [0x96, 0xc1, 0x47, 0xb6, 0x0b, 0x74, 0x0d, 0x00],
    };
    const PERFBOOSTMODE: Guid = Guid {
        data1: 0xBE33_7238,
        data2: 0x0d82,
        data3: 0x4146,
        data4: [0xa9, 0x60, 0x4f, 0x37, 0x49, 0xd4, 0x70, 0xc7],
    };
    const PERFEPP: Guid = Guid {
        data1: 0x3668_7f9e,
        data2: 0xe3a5,
        data3: 0x4dbf,
        data4: [0xb1, 0xdc, 0x15, 0xeb, 0x38, 0x1c, 0x68, 0x63],
    };

    fn with_scheme<T>(f: impl FnOnce(*mut Guid) -> Result<T, HalError>) -> Result<T, HalError> {
        let mut scheme: *mut Guid = std::ptr::null_mut();
        let res = unsafe { PowerGetActiveScheme(std::ptr::null_mut(), &mut scheme) };
        if res != 0 || scheme.is_null() {
            return Err(HalError::DeviceNotFound(format!(
                "PowerGetActiveScheme failed: {}",
                res
            )));
        }
        let out = f(scheme);
        unsafe {
            LocalFree(scheme as *mut c_void);
        }
        out
    }

    fn write_value(ac: bool, scheme: *const Guid, setting: &Guid, value: u32) -> Result<(), HalError> {
        let res = unsafe {
            if ac {
                PowerWriteACValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &SUB_PROCESSOR,
                    setting,
                    value,
                )
            } else {
                PowerWriteDCValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &SUB_PROCESSOR,
                    setting,
                    value,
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
            write_value(ac, scheme, &PERFBOOSTMODE, mode)?;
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
            write_value(ac, scheme, &PERFEPP, percent)?;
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
        with_scheme(|scheme| {
            let active_scheme_guid = format_guid(unsafe { &*scheme });
            let mut val: u32 = 0;
            let turbo_boost_supported = unsafe {
                PowerReadACValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &SUB_PROCESSOR,
                    &PERFBOOSTMODE,
                    &mut val,
                ) == 0
            };
            Ok(PowerSettingsSummary {
                active_scheme_guid,
                turbo_boost_supported,
            })
        })
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DevPropKey {
        fmtid: Guid,
        pid: u32,
    }

    const CM_GETIDLIST_FILTER_PRESENT: u32 = 0x0000_0100;
    const CM_GETIDLIST_FILTER_CLASS: u32 = 0x0000_0200;
    const DISPLAY_CLASS_GUID: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
    const DEVPKEY_DEVICE_POWER_DATA: DevPropKey = DevPropKey {
        fmtid: Guid {
            data1: 0xa45c_254e,
            data2: 0xdf1c,
            data3: 0x4efd,
            data4: [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
        },
        pid: 32,
    };

    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Get_Device_ID_List_SizeW(
            pul_len: *mut u32,
            psz_filter: *const u16,
            ul_flags: u32,
        ) -> i32;
        fn CM_Get_Device_ID_ListW(
            psz_filter: *const u16,
            buffer: *mut u16,
            buffer_len: u32,
            ul_flags: u32,
        ) -> i32;
        fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> i32;
        fn CM_Get_DevNode_PropertyW(
            dn_dev_inst: u32,
            property_key: *const DevPropKey,
            property_type: *mut u32,
            property_buffer: *mut u8,
            property_buffer_size: *mut u32,
            ul_flags: u32,
        ) -> i32;
    }

    fn list_present_display_device_ids() -> Vec<String> {
        let filter = wide(DISPLAY_CLASS_GUID);
        let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
        let mut len: u32 = 0;
        let rc = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), flags) };
        if rc != 0 || len == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        let rc = unsafe { CM_Get_Device_ID_ListW(filter.as_ptr(), buf.as_mut_ptr(), len, flags) };
        if rc != 0 {
            return Vec::new();
        }
        let mut ids = Vec::new();
        let mut pos = 0usize;
        while pos < buf.len() {
            let end = buf[pos..]
                .iter()
                .position(|&c| c == 0)
                .map(|i| pos + i)
                .unwrap_or(buf.len());
            if end == pos {
                break;
            }
            ids.push(String::from_utf16_lossy(&buf[pos..end]));
            pos = end + 1;
        }
        ids
    }

    pub fn detect_gpu_mux_mode() -> Option<crate::ec::MuxMode> {
        let ids = list_present_display_device_ids();
        classify_mux_from_display_ids(&ids)
    }

    pub fn is_nvidia_dgpu_in_d3() -> bool {
        let ids = list_present_display_device_ids();
        let Some(nv_id) = ids.into_iter().find(|id| id.to_ascii_uppercase().contains("VEN_10DE")) else {
            return false;
        };
        let wide_id = wide(&nv_id);
        let mut dev_inst: u32 = 0;
        if unsafe { CM_Locate_DevNodeW(&mut dev_inst, wide_id.as_ptr(), 0) } != 0 {
            return false;
        }
        let mut prop_type: u32 = 0;
        let mut buf = [0u8; 64];
        let mut size = buf.len() as u32;
        let rc = unsafe {
            CM_Get_DevNode_PropertyW(
                dev_inst,
                &DEVPKEY_DEVICE_POWER_DATA,
                &mut prop_type,
                buf.as_mut_ptr(),
                &mut size,
                0,
            )
        };
        if rc != 0 {
            return false;
        }
        parse_d3_from_power_data(&buf[..(size as usize).min(buf.len())]).unwrap_or(false)
    }

    static NVML: std::sync::OnceLock<std::sync::Mutex<Option<crate::nvml::NvmlMonitor>>> =
        std::sync::OnceLock::new();

    pub fn read_gpu_telemetry() -> GpuTelemetry {
        let d3 = is_nvidia_dgpu_in_d3();
        if d3 {
            if let Some(slot) = NVML.get() {
                if let Ok(guard) = slot.lock() {
                    if let Some(m) = guard.as_ref() {
                        return m.poll(true);
                    }
                }
            }
            return GpuTelemetry {
                available: true,
                d3cold_suspended: true,
                name: None,
                temp_c: None,
                utilization_pct: None,
                power_mw: None,
                source: "d3cold-skip".into(),
            };
        }
        let slot = NVML.get_or_init(|| std::sync::Mutex::new(crate::nvml::NvmlMonitor::new().ok()));
        match slot.lock() {
            Ok(guard) => match guard.as_ref() {
                Some(m) => m.poll(false),
                None => GpuTelemetry {
                    available: false,
                    d3cold_suspended: false,
                    name: None,
                    temp_c: None,
                    utilization_pct: None,
                    power_mw: None,
                    source: "nvml-unavailable".into(),
                },
            },
            Err(_) => GpuTelemetry {
                available: false,
                d3cold_suspended: false,
                name: None,
                temp_c: None,
                utilization_pct: None,
                power_mw: None,
                source: "nvml-unavailable".into(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn struct_with_strings(r#type: u8, strings: &[&str]) -> Vec<u8> {
        // formatted_len includes the 4-byte header; vendor is at +4 for type 0, product at +5 for types 1/2.
        let formatted_len: u8 = if r#type == 0 { 5 } else { 6 };
        let mut out = vec![r#type, formatted_len, 0, 0];
        if r#type != 0 {
            out.push(0); // +4 manufacturer idx
        }
        out.push(if strings.is_empty() { 0 } else { 1 }); // +4 (type 0) or +5 (types 1/2)
        if strings.is_empty() {
            out.extend_from_slice(&[0, 0]);
        } else {
            for s in strings {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    fn raw_table(structs: &[Vec<u8>]) -> Vec<u8> {
        let mut table = Vec::new();
        for s in structs {
            table.extend_from_slice(s);
        }
        let mut raw = b"RSMB".to_vec();
        raw.extend_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(&table);
        raw
    }

    #[test]
    fn parses_synthetic_dmtf_table() {
        let raw = raw_table(&[
            struct_with_strings(0, &["INSYDE Corp."]),
            struct_with_strings(1, &["P15 23"]),
            struct_with_strings(2, &["P15 23"]),
            struct_with_strings(127, &[]),
        ]);
        let info = parse_smbios_raw_table(&raw).unwrap();
        assert_eq!(info.bios_vendor, "INSYDE Corp.");
        assert_eq!(info.system_product, "P15 23");
        assert_eq!(info.baseboard_product, "P15 23");
    }

    #[test]
    fn rejects_short_header() {
        assert!(parse_smbios_raw_table(&[0x52, 0x53, 0x4D, 0x42, 0x01]).is_err());
    }

    #[test]
    fn rejects_truncated_table() {
        let raw = raw_table(&[struct_with_strings(0, &["INSYDE Corp."])]);
        let truncated = &raw[..raw.len() - 4];
        assert!(parse_smbios_raw_table(truncated).is_err());
    }

    #[test]
    fn classifies_mux_topology_from_display_ids() {
        let hybrid = vec![
            r"PCI\VEN_8086&DEV_A7A8&SUBSYS_26A11558".to_string(),
            r"PCI\VEN_10DE&DEV_28A0&SUBSYS_26A11558".to_string(),
        ];
        assert_eq!(classify_mux_from_display_ids(&hybrid), Some(crate::ec::MuxMode::MsHybrid));
        let dgpu = vec![r"PCI\VEN_10DE&DEV_28A0&SUBSYS_26A11558".to_string()];
        assert_eq!(classify_mux_from_display_ids(&dgpu), Some(crate::ec::MuxMode::DgpuOnly));
        let igpu_only = vec![r"PCI\VEN_8086&DEV_A7A8".to_string()];
        assert_eq!(classify_mux_from_display_ids(&igpu_only), None);
    }

    #[test]
    fn parses_d3_from_cm_power_data() {
        let mut d0 = [0u8; 56];
        d0[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(parse_d3_from_power_data(&d0), Some(false));
        let mut d3 = [0u8; 56];
        d3[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(parse_d3_from_power_data(&d3), Some(true));
        assert_eq!(parse_d3_from_power_data(&[0u8; 4]), None);
    }
}

#[cfg(windows)]
pub use win::{
    detect_gpu_mux_mode, is_nvidia_dgpu_in_d3, read_battery_percent, read_gpu_telemetry,
    read_power_settings_summary, read_uefi_setup_variable, read_windows_smbios,
    set_cpu_turbo_boost_mode, set_epp, write_uefi_setup_variable,
};
