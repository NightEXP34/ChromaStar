use serde::{Deserialize, Serialize};

use crate::error::HalError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrivacyStatus {
    pub webcam_enabled: Option<bool>,
    pub webcam_available: bool,
    pub mic_enabled: Option<bool>,
    pub mic_available: bool,
}

/// Parses a Windows CapabilityAccessManager ConsentStore `Value` string.
pub fn parse_consent_value(val: &str) -> Option<bool> {
    let trimmed = val.trim().trim_end_matches('\0');
    if trimmed.eq_ignore_ascii_case("Allow") {
        Some(true)
    } else if trimmed.eq_ignore_ascii_case("Deny") {
        Some(false)
    } else {
        None
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;

    const HKEY_CURRENT_USER: *mut c_void = 0x8000_0001usize as *mut c_void;
    const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;

    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const REG_OPTION_NON_VOLATILE: u32 = 0;

    const WEBCAM_KEY: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";
    const WEBCAM_NONPACKAGED_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged";

    const COINIT_MULTITHREADED: u32 = 0x0;
    const CLSCTX_ALL: u32 = 0x17;
    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    const E_CAPTURE: u32 = 1;
    const E_CONSOLE: u32 = 0;
    const E_COMMUNICATIONS: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    const IID_IAUDIO_ENDPOINT_VOLUME: Guid = Guid {
        data1: 0x5CDF_2C82,
        data2: 0x841E,
        data3: 0x4546,
        data4: [0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A],
    };

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: *mut c_void,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut *mut c_void,
        ) -> i32;
        fn RegCreateKeyExW(
            hkey: *mut c_void,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam_desired: u32,
            security_attributes: *const c_void,
            phk_result: *mut *mut c_void,
            disposition: *mut u32,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: *mut c_void,
            value_name: *const u16,
            reserved: *const u32,
            value_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: *mut c_void,
            value_name: *const u16,
            reserved: u32,
            value_type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(hkey: *mut c_void) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_read_string(root: *mut c_void, sub_key: &str, value_name: &str) -> Option<String> {
        unsafe {
            let mut hkey: *mut c_void = std::ptr::null_mut();
            let sub = wide(sub_key);
            if RegOpenKeyExW(root, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 || hkey.is_null() {
                return None;
            }
            let val_name = wide(value_name);
            let mut val_type: u32 = 0;
            let mut buf = [0u8; 256];
            let mut size = buf.len() as u32;
            let rc = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null(),
                &mut val_type,
                buf.as_mut_ptr(),
                &mut size,
            );
            RegCloseKey(hkey);
            if rc != 0 || val_type != REG_SZ || size < 2 {
                return None;
            }
            let u16_len = (size as usize) / 2;
            let mut words = Vec::with_capacity(u16_len);
            for i in 0..u16_len {
                words.push(u16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]));
            }
            let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
            Some(String::from_utf16_lossy(&words[..end]))
        }
    }

    fn reg_write_string(
        root: *mut c_void,
        sub_key: &str,
        value_name: &str,
        data: &str,
    ) -> Result<(), i32> {
        unsafe {
            let mut hkey: *mut c_void = std::ptr::null_mut();
            let sub = wide(sub_key);
            let rc = RegCreateKeyExW(
                root,
                sub.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            );
            if rc != 0 || hkey.is_null() {
                return Err(rc);
            }
            let val_name = wide(value_name);
            let encoded = wide(data);
            let bytes_len = (encoded.len() * 2) as u32;
            let wrc = RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                encoded.as_ptr() as *const u8,
                bytes_len,
            );
            RegCloseKey(hkey);
            if wrc != 0 {
                return Err(wrc);
            }
            Ok(())
        }
    }

    fn read_webcam_enabled() -> (Option<bool>, bool) {
        let hklm = reg_read_string(HKEY_LOCAL_MACHINE, WEBCAM_KEY, "Value")
            .and_then(|s| parse_consent_value(&s));
        let hkcu = reg_read_string(HKEY_CURRENT_USER, WEBCAM_KEY, "Value")
            .and_then(|s| parse_consent_value(&s));
        let enabled = match (hklm, hkcu) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), _) | (_, Some(true)) => Some(true),
            _ => None,
        };
        (enabled, enabled.is_some())
    }

    pub fn set_webcam_enabled(enabled: bool) -> Result<(), HalError> {
        let value = if enabled { "Allow" } else { "Deny" };
        let mut ok_count = 0usize;
        let mut last_err = 0i32;
        for (root, key) in [
            (HKEY_LOCAL_MACHINE, WEBCAM_KEY),
            (HKEY_LOCAL_MACHINE, WEBCAM_NONPACKAGED_KEY),
            (HKEY_CURRENT_USER, WEBCAM_KEY),
            (HKEY_CURRENT_USER, WEBCAM_NONPACKAGED_KEY),
        ] {
            match reg_write_string(root, key, "Value", value) {
                Ok(()) => ok_count += 1,
                Err(e) => last_err = e,
            }
        }
        if ok_count == 0 {
            return Err(HalError::DeviceNotFound(format!(
                "failed to update webcam consent registry (err {})",
                last_err
            )));
        }
        Ok(())
    }

    unsafe fn com_release(obj: *mut c_void) {
        if obj.is_null() {
            return;
        }
        let vtbl = *(obj as *mut *mut usize);
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        release(obj);
    }

    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Result<Self, i32> {
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self(true))
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self(false))
            } else {
                Err(hr)
            }
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    unsafe fn with_capture_endpoint_volume<T>(
        role: u32,
        f: impl FnOnce(*mut c_void) -> Result<T, i32>,
    ) -> Result<T, i32> {
        let mut enumerator: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_MM_DEVICE_ENUMERATOR,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enumerator,
        );
        if hr < 0 || enumerator.is_null() {
            return Err(hr);
        }

        let mut device: *mut c_void = std::ptr::null_mut();
        let enum_vtbl = *(enumerator as *mut *mut usize);
        let get_default: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*enum_vtbl.add(4));
        let hr = get_default(enumerator, E_CAPTURE, role, &mut device);
        com_release(enumerator);
        if hr < 0 || device.is_null() {
            return Err(hr);
        }

        let mut volume: *mut c_void = std::ptr::null_mut();
        let dev_vtbl = *(device as *mut *mut usize);
        let activate: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            u32,
            *const c_void,
            *mut *mut c_void,
        ) -> i32 = std::mem::transmute(*dev_vtbl.add(3));
        let hr = activate(
            device,
            &IID_IAUDIO_ENDPOINT_VOLUME,
            CLSCTX_ALL,
            std::ptr::null(),
            &mut volume,
        );
        com_release(device);
        if hr < 0 || volume.is_null() {
            return Err(hr);
        }

        let out = f(volume);
        com_release(volume);
        out
    }

    fn read_mic_enabled() -> (Option<bool>, bool) {
        let Ok(_com) = ComGuard::init() else {
            return (None, false);
        };
        let res = unsafe {
            with_capture_endpoint_volume(E_CONSOLE, |vol| {
                let vtbl = *(vol as *mut *mut usize);
                let get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
                    std::mem::transmute(*vtbl.add(15));
                let mut muted: i32 = 0;
                let hr = get_mute(vol, &mut muted);
                if hr < 0 {
                    Err(hr)
                } else {
                    Ok(muted == 0)
                }
            })
        };
        match res {
            Ok(enabled) => (Some(enabled), true),
            Err(_) => (None, false),
        }
    }

    pub fn set_mic_enabled(enabled: bool) -> Result<(), HalError> {
        let _com = ComGuard::init()
            .map_err(|hr| HalError::DeviceNotFound(format!("CoInitializeEx failed: 0x{:08X}", hr as u32)))?;
        let mute = if enabled { 0i32 } else { 1i32 };
        let res = unsafe {
            with_capture_endpoint_volume(E_CONSOLE, |vol| {
                let vtbl = *(vol as *mut *mut usize);
                let set_mute: unsafe extern "system" fn(*mut c_void, i32, *const c_void) -> i32 =
                    std::mem::transmute(*vtbl.add(14));
                let hr = set_mute(vol, mute, std::ptr::null());
                if hr < 0 { Err(hr) } else { Ok(()) }
            })
        };
        res.map_err(|hr| {
            HalError::DeviceNotFound(format!(
                "Core Audio SetMute failed on capture endpoint: 0x{:08X}",
                hr as u32
            ))
        })?;
        // Best-effort sync on communications capture endpoint.
        let _ = unsafe {
            with_capture_endpoint_volume(E_COMMUNICATIONS, |vol| {
                let vtbl = *(vol as *mut *mut usize);
                let set_mute: unsafe extern "system" fn(*mut c_void, i32, *const c_void) -> i32 =
                    std::mem::transmute(*vtbl.add(14));
                let hr = set_mute(vol, mute, std::ptr::null());
                if hr < 0 { Err(hr) } else { Ok(()) }
            })
        };
        Ok(())
    }

    pub fn read_privacy_status() -> PrivacyStatus {
        let (webcam_enabled, webcam_available) = read_webcam_enabled();
        let (mic_enabled, mic_available) = read_mic_enabled();
        PrivacyStatus {
            webcam_enabled,
            webcam_available,
            mic_enabled,
            mic_available,
        }
    }
}

#[cfg(windows)]
pub use win::{read_privacy_status, set_mic_enabled, set_webcam_enabled};

#[cfg(not(windows))]
pub fn read_privacy_status() -> PrivacyStatus {
    PrivacyStatus {
        webcam_enabled: None,
        webcam_available: false,
        mic_enabled: None,
        mic_available: false,
    }
}

#[cfg(not(windows))]
pub fn set_webcam_enabled(_enabled: bool) -> Result<(), HalError> {
    Err(HalError::DeviceNotFound(
        "webcam privacy control requires Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn set_mic_enabled(_enabled: bool) -> Result<(), HalError> {
    Err(HalError::DeviceNotFound(
        "microphone mute control requires Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_consent_values() {
        assert_eq!(parse_consent_value("Allow"), Some(true));
        assert_eq!(parse_consent_value("allow\0"), Some(true));
        assert_eq!(parse_consent_value("Deny"), Some(false));
        assert_eq!(parse_consent_value("DENY"), Some(false));
        assert_eq!(parse_consent_value("Unknown"), None);
    }

    #[test]
    fn privacy_status_serializes_cleanly() {
        let s = PrivacyStatus {
            webcam_enabled: Some(true),
            webcam_available: true,
            mic_enabled: Some(false),
            mic_available: true,
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["webcam_enabled"], true);
        assert_eq!(v["webcam_available"], true);
        assert_eq!(v["mic_enabled"], false);
        assert_eq!(v["mic_available"], true);
    }
}
