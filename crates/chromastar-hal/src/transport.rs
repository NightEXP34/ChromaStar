use crate::error::HalError;
use crate::protocol::{AcpiArg, APP_SETTINGS_SIZE};

pub trait AcpiBridgeTransport: Send {
    fn dsm_call(&mut self, command: u32, payload: &[u8]) -> Result<Vec<AcpiArg>, HalError>;
    fn read_app_settings(&mut self, page: u16, offset: u16, len: usize) -> Result<Vec<u8>, HalError>;
    fn write_app_settings(&mut self, page: u16, offset: u16, data: &[u8]) -> Result<(), HalError>;
}

impl<T: AcpiBridgeTransport + ?Sized> AcpiBridgeTransport for Box<T> {
    fn dsm_call(&mut self, command: u32, payload: &[u8]) -> Result<Vec<AcpiArg>, HalError> {
        (**self).dsm_call(command, payload)
    }
    fn read_app_settings(&mut self, page: u16, offset: u16, len: usize) -> Result<Vec<u8>, HalError> {
        (**self).read_app_settings(page, offset, len)
    }
    fn write_app_settings(&mut self, page: u16, offset: u16, data: &[u8]) -> Result<(), HalError> {
        (**self).write_app_settings(page, offset, data)
    }
}

fn settings_bounds(page: u16, offset: u16, len: usize) -> Result<(), HalError> {
    let total = (page as usize) << 8 | offset as usize;
    if total + len > APP_SETTINGS_SIZE {
        return Err(HalError::InvalidArgument(format!(
            "app settings access out of bounds: page {} offset {} len {}",
            page, offset, len
        )));
    }
    Ok(())
}

/// In-memory transport for tests and CLI `--mock` mode.
pub struct MockTransport {
    recorded: Vec<(u32, Vec<u8>)>,
    pub app_settings: [u8; APP_SETTINGS_SIZE],
    pub next_responses: std::collections::VecDeque<Vec<AcpiArg>>,
    pub fail_next_calls: usize,
}

impl MockTransport {
    pub fn new() -> Self {
        Self {
            recorded: Vec::new(),
            app_settings: [0u8; APP_SETTINGS_SIZE],
            next_responses: std::collections::VecDeque::new(),
            fail_next_calls: 0,
        }
    }

    pub fn recorded_calls(&self) -> &[(u32, Vec<u8>)] {
        &self.recorded
    }

    /// Default realistic 0x0C telemetry: CPU 2400 RPM / 35% / 52 C,
    /// GPU1 2100 RPM / 30% / 46 C.
    fn default_telemetry_package() -> Vec<u8> {
        let mut buf = vec![0u8; 256];
        buf[2] = 0x09;
        buf[3] = 0x60; // 2400 RPM
        buf[0x10] = 35;
        buf[0x12] = 52;
        buf[4] = 0x08;
        buf[5] = 0x34; // 2100 RPM
        buf[0x13] = 30;
        buf[0x15] = 46;
        buf
    }
}

impl Default for MockTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl AcpiBridgeTransport for MockTransport {
    fn dsm_call(&mut self, command: u32, payload: &[u8]) -> Result<Vec<AcpiArg>, HalError> {
        self.recorded.push((command, payload.to_vec()));
        if self.fail_next_calls > 0 {
            self.fail_next_calls -= 1;
            return Err(HalError::Protocol("mock: injected failure".into()));
        }
        if let Some(resp) = self.next_responses.pop_front() {
            return Ok(resp);
        }
        if command == 0x0C {
            return Ok(vec![AcpiArg::Buffer(Self::default_telemetry_package())]);
        }
        Ok(Vec::new())
    }

    fn read_app_settings(&mut self, page: u16, offset: u16, len: usize) -> Result<Vec<u8>, HalError> {
        settings_bounds(page, offset, len)?;
        let start = (page as usize) << 8 | offset as usize;
        Ok(self.app_settings[start..start + len].to_vec())
    }

    fn write_app_settings(&mut self, page: u16, offset: u16, data: &[u8]) -> Result<(), HalError> {
        settings_bounds(page, offset, data.len())?;
        let start = (page as usize) << 8 | offset as usize;
        self.app_settings[start..start + data.len()].copy_from_slice(data);
        Ok(())
    }
}
#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;

    #[link(name = "cfgmgr32")]
    extern "system" {
        pub fn CM_Get_Device_Interface_List_SizeW(
            len: *mut u32,
            interface_class: *const u16,
            device_info: *mut c_void,
            flags: u32,
        ) -> i32;
        pub fn CM_Get_Device_Interface_ListW(
            interface_class: *const u16,
            device_info: *mut c_void,
            buffer: *mut u16,
            buffer_len: u32,
            flags: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security_attributes: *mut c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: *mut c_void,
        ) -> *mut c_void;
        pub fn DeviceIoControl(
            handle: *mut c_void,
            io_control_code: u32,
            in_buffer: *mut c_void,
            in_buffer_size: u32,
            out_buffer: *mut c_void,
            out_buffer_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
        pub fn GetLastError() -> u32;
    }
}

#[cfg(windows)]
pub struct WindowsAcpiBridgeTransport {
    handle: *mut std::ffi::c_void,
}

#[cfg(windows)]
fn guid_to_wide(guid: &[u8; 16]) -> [u16; 16] {
    // Windows GUID string layout: first three fields little-endian, rest big-endian.
    let mut out = [0u16; 16];
    out[0] = u16::from_le_bytes([guid[0], guid[1]]);
    out[1] = u16::from_le_bytes([guid[2], guid[3]]);
    out[2] = u16::from_le_bytes([guid[4], guid[5]]);
    out[3] = u16::from_le_bytes([guid[6], guid[7]]);
    out[4] = u16::from_be_bytes([guid[8], guid[9]]);
    out[5] = u16::from_be_bytes([guid[10], guid[11]]);
    out[6] = u16::from_be_bytes([guid[12], guid[13]]);
    out[7] = u16::from_be_bytes([guid[14], guid[15]]);
    out
}

#[cfg(windows)]
impl WindowsAcpiBridgeTransport {
    pub fn open() -> Result<Self, HalError> {
        use win32::*;
        let guid = guid_to_wide(&ACPI_BRIDGE_INTERFACE_GUID_BYTES);
        let mut len: u32 = 0;
        let res = unsafe {
            CM_Get_Device_Interface_List_SizeW(&mut len, guid.as_ptr(), std::ptr::null_mut(), 0)
        };
        if res != 0 {
            return Err(HalError::DeviceNotFound(format!(
                "CM_Get_Device_Interface_List_SizeW failed: {}",
                res
            )));
        }
        let mut buf = vec![0u16; len as usize];
        let res = unsafe {
            CM_Get_Device_Interface_ListW(guid.as_ptr(), std::ptr::null_mut(), buf.as_mut_ptr(), len, 0)
        };
        if res != 0 {
            return Err(HalError::DeviceNotFound(format!(
                "CM_Get_Device_Interface_ListW failed: {}",
                res
            )));
        }
        let mut pos = 0usize;
        while pos + 1 < buf.len() {
            let end = buf[pos..].iter().position(|&c| c == 0).map(|i| pos + i).unwrap_or(buf.len());
            if end > pos {
                let path: Vec<u16> = buf[pos..end].to_vec();
                let handle = unsafe {
                    CreateFileW(
                        path.as_ptr(),
                        0xC000_0000, // GENERIC_READ | GENERIC_WRITE
                        3,           // FILE_SHARE_READ | FILE_SHARE_WRITE
                        std::ptr::null_mut(),
                        3,           // OPEN_EXISTING
                        0x4000_0080,
                        std::ptr::null_mut(),
                    )
                };
                if handle != std::ptr::null_mut() && handle != usize::MAX as *mut std::ffi::c_void {
                    return Ok(Self { handle });
                }
            }
            pos = end + 1;
        }
        Err(HalError::DeviceNotFound(
            "no AcpiBridge device interface path could be opened".into(),
        ))
    }

    fn ioctl(&mut self, code: u32, in_buf: &[u8], out_len: u32) -> Result<Vec<u8>, HalError> {
        let mut out = vec![0u8; out_len as usize];
        let mut returned: u32 = 0;
        let ok = unsafe {
            win32::DeviceIoControl(
                self.handle,
                code,
                in_buf.as_ptr() as *mut std::ffi::c_void,
                in_buf.len() as u32,
                out.as_mut_ptr() as *mut std::ffi::c_void,
                out_len,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(HalError::Protocol(format!(
                "DeviceIoControl(0x{:08X}) failed: err {}",
                code,
                unsafe { win32::GetLastError() }
            )));
        }
        out.truncate(returned as usize);
        Ok(out)
    }
}

#[cfg(windows)]
impl AcpiBridgeTransport for WindowsAcpiBridgeTransport {
    fn dsm_call(&mut self, command: u32, payload: &[u8]) -> Result<Vec<AcpiArg>, HalError> {
        let input = protocol::build_dsm_input(command, payload)?;
        let out = self.ioctl(IOCTL_ACPI_DSM, &input, DSM_OUTPUT_SIZE as u32)?;
        protocol::parse_acpi_eval_output(&out)
    }

    fn read_app_settings(&mut self, page: u16, offset: u16, len: usize) -> Result<Vec<u8>, HalError> {
        let input = protocol::build_app_settings_read_in();
        let _ = (page, offset);
        let out = self.ioctl(IOCTL_APP_SETTINGS, &input, APP_SETTINGS_SIZE as u32)?;
        if out.len() < len {
            return Err(HalError::Protocol("app settings read returned short buffer".into()));
        }
        Ok(out[..len].to_vec())
    }

    fn write_app_settings(&mut self, page: u16, offset: u16, data: &[u8]) -> Result<(), HalError> {
        let input = protocol::build_app_settings_write_in(page, offset, data)?;
        self.ioctl(IOCTL_APP_SETTINGS, &input, 0)?;
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for WindowsAcpiBridgeTransport {
    fn drop(&mut self) {
        unsafe {
            win32::CloseHandle(self.handle);
        }
    }
}
