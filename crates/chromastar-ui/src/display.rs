use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub bits_per_pixel: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DisplayState {
    pub current: Option<DisplayMode>,
    pub modes: Vec<DisplayMode>,
}

/// Keeps unique (width, height, refresh_hz) entries, preferring the highest
/// bits-per-pixel for each key, sorted descending by width, height, refresh.
pub fn deduplicate_and_sort_modes(raw: Vec<DisplayMode>) -> Vec<DisplayMode> {
    let mut best: Vec<DisplayMode> = Vec::new();
    for mode in raw {
        match best.iter_mut().find(|m| {
            m.width == mode.width && m.height == mode.height && m.refresh_hz == mode.refresh_hz
        }) {
            Some(existing) => {
                if mode.bits_per_pixel > existing.bits_per_pixel {
                    *existing = mode;
                }
            }
            None => best.push(mode),
        }
    }
    best.sort_by(|a, b| {
        b.width
            .cmp(&a.width)
            .then(b.height.cmp(&a.height))
            .then(b.refresh_hz.cmp(&a.refresh_hz))
    });
    best
}

/// Rejects modes the panel does not report as available.
pub fn validate_display_mode(mode: &DisplayMode, available: &[DisplayMode]) -> anyhow::Result<()> {
    if available.is_empty() {
        anyhow::bail!("no display modes available to validate against");
    }
    if available
        .iter()
        .any(|m| m.width == mode.width && m.height == mode.height && m.refresh_hz == mode.refresh_hz)
    {
        Ok(())
    } else {
        anyhow::bail!(
            "unsupported mode {}x{}@{}Hz",
            mode.width,
            mode.height,
            mode.refresh_hz
        )
    }
}

#[cfg(windows)]
mod win32 {
    use super::DisplayMode;
    use std::ffi::c_void;

    #[repr(C)]
    struct DevModeW {
        dm_size: u32,
        dm_driver1: [u16; 32],
        dm_driver2: [u16; 32],
        dm_key: u32,
        dm_display_name: *mut u16,
        dm_display_device_name: *mut u16,
        dm_display_frequency: u32,
        dm_position_x: u32,
        dm_position_y: u32,
        dm_display_width: u32,
        dm_display_height: u32,
        dm_display_flags: u32,
        dm_display_orientation: u32,
        dm_display_flex: u32,
        dm_reserved1: u32,
        dm_reserved2: u32,
        dm_raster_op: u32,
        dm_reserved3: u32,
        dm_plane: u32,
        dm_bpp: u16,
        dm_bits: u16,
        dm_pelscan: u32,
        dm_pelscan_mask: u32,
        dm_colormask: u32,
        dm_colormask_red: u32,
        dm_colormask_green: u32,
        dm_colormask_blue: u32,
        dm_colormask_reserved: u32,
        dm_device_keys: u32,
        dm_uv_offset: u32,
        dm_gamma_size: u32,
        dm_gamma1: *mut u32,
        dm_gamma2: *mut u32,
        dm_flags: u32,
        dm_video_memory: u32,
        dm_device_type: u32,
        dm_type: u32,
        dm_reserved: [u32; 4],
        dm_size_first: u32,
        dm_size_second: u32,
    }

    const CDS_TEST: u32 = 0x00000002;
    const CDS_UPDATEREGISTRY: u32 = 0x00000001;
    const ENUM_CURRENT_SETTINGS: u32 = 0xFFFFFFFF;

    extern "system" {
        fn EnumDisplaySettingsExW(device_name: *const u16, mode_num: u32, dev_mode: *mut DevModeW, flags: u32) -> i32;
        fn ChangeDisplaySettingsExW(device_name: *const u16, dev_mode: *mut DevModeW, hwnd: *mut c_void, flags: u32, lParam: *mut c_void) -> i32;
    }

    fn init_dev_mode() -> DevModeW {
        unsafe { std::mem::zeroed() }
    }

    fn fill_mode(dm: &mut DevModeW, width: u32, height: u32, refresh_hz: u32) {
        dm.dm_display_width = width;
        dm.dm_display_height = height;
        dm.dm_display_frequency = refresh_hz;
        dm.dm_pelscan = height;
    }

    pub fn list_display_state() -> anyhow::Result<super::DisplayState> {
        let mut current = None;
        let mut dm = init_dev_mode();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u32;
        if unsafe { EnumDisplaySettingsExW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm, 0) } != 0 {
            current = Some(DisplayMode {
                width: dm.dm_display_width,
                height: dm.dm_display_height,
                refresh_hz: dm.dm_display_frequency,
                bits_per_pixel: dm.dm_bpp as u32,
            });
        }
        let mut modes = Vec::new();
        let mut index = 0u32;
        loop {
            let mut dm = init_dev_mode();
            dm.dm_size = std::mem::size_of::<DevModeW>() as u32;
            if unsafe { EnumDisplaySettingsExW(std::ptr::null(), index, &mut dm, 0) } == 0 {
                break;
            }
            modes.push(DisplayMode {
                width: dm.dm_display_width,
                height: dm.dm_display_height,
                refresh_hz: dm.dm_display_frequency,
                bits_per_pixel: dm.dm_bpp as u32,
            });
            index += 1;
        }
        Ok(super::DisplayState {
            current,
            modes: super::deduplicate_and_sort_modes(modes),
        })
    }

    pub fn apply_display_mode(width: u32, height: u32, refresh_hz: u32) -> anyhow::Result<()> {
        let state = list_display_state()?;
        let target = DisplayMode {
            width,
            height,
            refresh_hz,
            bits_per_pixel: 32,
        };
        super::validate_display_mode(&target, &state.modes)?;
        let mut dm = init_dev_mode();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u32;
        fill_mode(&mut dm, width, height, refresh_hz);
        let test = unsafe { ChangeDisplaySettingsExW(std::ptr::null(), &mut dm, std::ptr::mut_null(), CDS_TEST, std::ptr::mut_null()) };
        if test != 0 {
            anyhow::bail!("CDS_TEST rejected {}x{}@{}Hz (code {})", width, height, refresh_hz, test);
        }
        let applied = unsafe { ChangeDisplaySettingsExW(std::ptr::null(), &mut dm, std::ptr::mut_null(), CDS_UPDATEREGISTRY, std::ptr::mut_null()) };
        if applied != 0 {
            anyhow::bail!("ChangeDisplaySettingsExW failed with code {}", applied);
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use win32::{apply_display_mode, list_display_state};

#[cfg(not(windows))]
pub fn list_display_state() -> anyhow::Result<DisplayState> {
    Ok(DisplayState {
        current: None,
        modes: Vec::new(),
    })
}

#[cfg(not(windows))]
pub fn apply_display_mode(width: u32, height: u32, refresh_hz: u32) -> anyhow::Result<()> {
    anyhow::bail!(
        "display control is Windows-only (requested {}x{}@{}Hz)",
        width,
        height,
        refresh_hz
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: u32, h: u32, hz: u32, bpp: u32) -> DisplayMode {
        DisplayMode { width: w, height: h, refresh_hz: hz, bits_per_pixel: bpp }
    }

    #[test]
    fn dedupe_keeps_highest_bpp_and_sorts_descending() {
        let raw = vec![
            mode(1920, 1080, 60, 32),
            mode(1920, 1080, 144, 24),
            mode(1920, 1080, 144, 32),
            mode(2560, 1440, 165, 32),
            mode(1280, 720, 60, 16),
        ];
        let out = deduplicate_and_sort_modes(raw);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], mode(2560, 1440, 165, 32));
        assert_eq!(out[1], mode(1920, 1080, 144, 32));
        assert_eq!(out[2], mode(1920, 1080, 60, 32));
        assert_eq!(out[3], mode(1280, 720, 60, 16));
    }

    #[test]
    fn validate_accepts_supported_mode() {
        let available = vec![mode(1920, 1080, 144, 32), mode(1920, 1080, 60, 32)];
        assert!(validate_display_mode(&mode(1920, 1080, 144, 32), &available).is_ok());
    }

    #[test]
    fn validate_rejects_invalid_refresh() {
        let available = vec![mode(1920, 1080, 144, 32)];
        assert!(validate_display_mode(&mode(1920, 1080, 999, 32), &available).is_err());
    }

    #[test]
    fn validate_rejects_when_no_modes_available() {
        assert!(validate_display_mode(&mode(1, 1, 60, 32), &[]).is_err());
    }
}