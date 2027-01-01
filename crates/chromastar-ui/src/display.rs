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
    #[serde(default)]
    pub dpi_percent: Option<u32>,
    #[serde(default)]
    pub dpi_options: Vec<u32>,
}

/// Standard Windows DisplayConfig DPI percentage table indexed from the
/// recommended scale offset.
pub const DPI_SCALE_VALUES: &[u32] = &[100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Decodes relative DisplayConfig DPI offsets into `(current_dpi, valid_options)`.
pub fn decode_dpi_scale(min_rel: i32, cur_rel: i32, max_rel: i32) -> (Option<u32>, Vec<u32>) {
    let rec_idx = -min_rel;
    if rec_idx < 0 || rec_idx as usize >= DPI_SCALE_VALUES.len() {
        return (None, Vec::new());
    }
    let cur_idx = rec_idx + cur_rel;
    let current = if cur_idx >= 0 && (cur_idx as usize) < DPI_SCALE_VALUES.len() {
        Some(DPI_SCALE_VALUES[cur_idx as usize])
    } else {
        None
    };
    let mut options = Vec::new();
    let max_idx = (rec_idx + max_rel).min(DPI_SCALE_VALUES.len() as i32 - 1);
    for idx in 0..=max_idx {
        if idx >= 0 {
            options.push(DPI_SCALE_VALUES[idx as usize]);
        }
    }
    (current, options)
}

/// Encodes a target DPI percentage back to a DisplayConfig relative offset.
pub fn encode_dpi_relative(target_dpi: u32, min_rel: i32, max_rel: i32) -> anyhow::Result<i32> {
    let Some(target_idx) = DPI_SCALE_VALUES.iter().position(|&v| v == target_dpi) else {
        anyhow::bail!("unsupported DPI scaling {}%", target_dpi);
    };
    let rec_idx = -min_rel;
    let rel = target_idx as i32 - rec_idx;
    if rel < min_rel || rel > max_rel {
        anyhow::bail!(
            "DPI scaling {}% is outside supported range for this display",
            target_dpi
        );
    }
    Ok(rel)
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
        dm_device_name: [u16; 32],
        dm_spec_version: u16,
        dm_driver_version: u16,
        dm_size: u16,
        dm_driver_extra: u16,
        dm_fields: u32,
        dm_position_x: i32,
        dm_position_y: i32,
        dm_display_orientation: u32,
        dm_display_fixed_output: u32,
        dm_color: i16,
        dm_duplex: i16,
        dm_y_resolution: i16,
        dm_tt_option: i16,
        dm_collate: i16,
        dm_form_name: [u16; 32],
        dm_log_pixels: u16,
        dm_bits_per_pel: u32,
        dm_pels_width: u32,
        dm_pels_height: u32,
        dm_display_flags: u32,
        dm_display_frequency: u32,
        dm_icm_method: u32,
        dm_icm_intent: u32,
        dm_media_type: u32,
        dm_dither_type: u32,
        dm_reserved1: u32,
        dm_reserved2: u32,
        dm_panning_width: u32,
        dm_panning_height: u32,
    }

    const CDS_TEST: u32 = 0x00000002;
    const CDS_UPDATEREGISTRY: u32 = 0x00000001;
    const ENUM_CURRENT_SETTINGS: u32 = 0xFFFFFFFF;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    struct DisplayConfigDeviceInfoHeader {
        info_type: i32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    struct DisplayConfigSourceDpiScaleGet {
        header: DisplayConfigDeviceInfoHeader,
        min_scale_rel: i32,
        cur_scale_rel: i32,
        max_scale_rel: i32,
    }

    #[repr(C)]
    struct DisplayConfigSourceDpiScaleSet {
        header: DisplayConfigDeviceInfoHeader,
        scale_rel: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigPathSourceInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigPathTargetInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        output_technology: u32,
        rotation: u32,
        scaling: u32,
        refresh_num: u32,
        refresh_den: u32,
        scan_line_ordering: u32,
        target_available: i32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigPathInfo {
        source_info: DisplayConfigPathSourceInfo,
        target_info: DisplayConfigPathTargetInfo,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DisplayConfigModeInfo {
        info_type: u32,
        id: u32,
        adapter_id: Luid,
        data: [u8; 48],
    }

    const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
    const DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE: i32 = -3;
    const DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE: i32 = -4;

    #[link(name = "user32")]
    extern "system" {
        fn EnumDisplaySettingsExW(device_name: *const u16, mode_num: u32, dev_mode: *mut DevModeW, flags: u32) -> i32;
        fn ChangeDisplaySettingsExW(device_name: *const u16, dev_mode: *mut DevModeW, hwnd: *mut c_void, flags: u32, lParam: *mut c_void) -> i32;
        fn GetDisplayConfigBufferSizes(flags: u32, num_paths: *mut u32, num_modes: *mut u32) -> i32;
        fn QueryDisplayConfig(
            flags: u32,
            num_paths: *mut u32,
            paths: *mut DisplayConfigPathInfo,
            num_modes: *mut u32,
            modes: *mut DisplayConfigModeInfo,
            current_topology: *mut c_void,
        ) -> i32;
        fn DisplayConfigGetDeviceInfo(packet: *mut DisplayConfigSourceDpiScaleGet) -> i32;
        fn DisplayConfigSetDeviceInfo(packet: *mut DisplayConfigSourceDpiScaleSet) -> i32;
    }

    fn primary_source_id() -> anyhow::Result<(Luid, u32)> {
        let mut num_paths: u32 = 0;
        let mut num_modes: u32 = 0;
        let rc = unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes) };
        if rc != 0 || num_paths == 0 {
            anyhow::bail!("GetDisplayConfigBufferSizes failed (code {})", rc);
        }
        let mut paths: Vec<DisplayConfigPathInfo> = vec![unsafe { std::mem::zeroed() }; num_paths as usize];
        let mut modes: Vec<DisplayConfigModeInfo> = vec![unsafe { std::mem::zeroed() }; num_modes as usize];
        let rc = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if rc != 0 || num_paths == 0 {
            anyhow::bail!("QueryDisplayConfig failed (code {})", rc);
        }
        Ok((paths[0].source_info.adapter_id, paths[0].source_info.id))
    }

    fn get_dpi_packet(adapter_id: Luid, id: u32) -> anyhow::Result<DisplayConfigSourceDpiScaleGet> {
        let mut pkt = DisplayConfigSourceDpiScaleGet {
            header: DisplayConfigDeviceInfoHeader {
                info_type: DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE,
                size: std::mem::size_of::<DisplayConfigSourceDpiScaleGet>() as u32,
                adapter_id,
                id,
            },
            min_scale_rel: 0,
            cur_scale_rel: 0,
            max_scale_rel: 0,
        };
        let rc = unsafe { DisplayConfigGetDeviceInfo(&mut pkt) };
        if rc != 0 {
            anyhow::bail!("DisplayConfigGetDeviceInfo(DPI) failed (code {})", rc);
        }
        Ok(pkt)
    }

    pub fn read_dpi_scale() -> (Option<u32>, Vec<u32>) {
        let Ok((adapter_id, id)) = primary_source_id() else {
            return (None, Vec::new());
        };
        let Ok(pkt) = get_dpi_packet(adapter_id, id) else {
            return (None, Vec::new());
        };
        super::decode_dpi_scale(pkt.min_scale_rel, pkt.cur_scale_rel, pkt.max_scale_rel)
    }

    pub fn apply_dpi_scale(dpi_percent: u32) -> anyhow::Result<()> {
        let (adapter_id, id) = primary_source_id()?;
        let cur = get_dpi_packet(adapter_id, id)?;
        let scale_rel = super::encode_dpi_relative(dpi_percent, cur.min_scale_rel, cur.max_scale_rel)?;
        let mut set_pkt = DisplayConfigSourceDpiScaleSet {
            header: DisplayConfigDeviceInfoHeader {
                info_type: DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE,
                size: std::mem::size_of::<DisplayConfigSourceDpiScaleSet>() as u32,
                adapter_id,
                id,
            },
            scale_rel,
        };
        let rc = unsafe { DisplayConfigSetDeviceInfo(&mut set_pkt) };
        if rc != 0 {
            anyhow::bail!("DisplayConfigSetDeviceInfo(DPI) failed (code {})", rc);
        }
        Ok(())
    }

    fn init_dev_mode() -> DevModeW {
        unsafe { std::mem::zeroed() }
    }

    fn fill_mode(dm: &mut DevModeW, width: u32, height: u32, refresh_hz: u32) {
        dm.dm_pels_width = width;
        dm.dm_pels_height = height;
        dm.dm_display_frequency = refresh_hz;
        dm.dm_fields = 0x0008_0000 | 0x0010_0000 | 0x0040_0000;
    }

    pub fn list_display_state() -> anyhow::Result<super::DisplayState> {
        let mut current = None;
        let mut dm = init_dev_mode();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
        if unsafe { EnumDisplaySettingsExW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm, 0) } != 0 {
            current = Some(DisplayMode {
                width: dm.dm_pels_width,
                height: dm.dm_pels_height,
                refresh_hz: dm.dm_display_frequency,
                bits_per_pixel: dm.dm_bits_per_pel,
            });
        }
        let mut modes = Vec::new();
        let mut index = 0u32;
        loop {
            let mut dm = init_dev_mode();
            dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
            if unsafe { EnumDisplaySettingsExW(std::ptr::null(), index, &mut dm, 0) } == 0 {
                break;
            }
            modes.push(DisplayMode {
                width: dm.dm_pels_width,
                height: dm.dm_pels_height,
                refresh_hz: dm.dm_display_frequency,
                bits_per_pixel: dm.dm_bits_per_pel,
            });
            index += 1;
        }
        let (dpi_percent, dpi_options) = read_dpi_scale();
        Ok(super::DisplayState {
            current,
            modes: super::deduplicate_and_sort_modes(modes),
            dpi_percent,
            dpi_options,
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
        dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
        fill_mode(&mut dm, width, height, refresh_hz);
        let test = unsafe { ChangeDisplaySettingsExW(std::ptr::null(), &mut dm, std::ptr::null_mut(), CDS_TEST, std::ptr::null_mut()) };
        if test != 0 {
            anyhow::bail!("CDS_TEST rejected {}x{}@{}Hz (code {})", width, height, refresh_hz, test);
        }
        let applied = unsafe { ChangeDisplaySettingsExW(std::ptr::null(), &mut dm, std::ptr::null_mut(), CDS_UPDATEREGISTRY, std::ptr::null_mut()) };
        if applied != 0 {
            anyhow::bail!("ChangeDisplaySettingsExW failed with code {}", applied);
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use win32::{apply_display_mode, apply_dpi_scale, list_display_state};

#[cfg(not(windows))]
pub fn list_display_state() -> anyhow::Result<DisplayState> {
    Ok(DisplayState {
        current: None,
        modes: Vec::new(),
        dpi_percent: None,
        dpi_options: Vec::new(),
    })
}

#[cfg(not(windows))]
pub fn apply_dpi_scale(dpi_percent: u32) -> anyhow::Result<()> {
    anyhow::bail!("DPI scaling control is Windows-only (requested {}%)", dpi_percent)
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

    #[test]
    fn dpi_scale_decode_and_encode() {
        let (cur, opts) = decode_dpi_scale(0, 0, 3);
        assert_eq!(cur, Some(100));
        assert_eq!(opts, vec![100, 125, 150, 175]);
        assert_eq!(encode_dpi_relative(125, 0, 3).unwrap(), 1);
        assert!(encode_dpi_relative(250, 0, 3).is_err());

        let (cur2, opts2) = decode_dpi_scale(-1, 0, 2);
        assert_eq!(cur2, Some(125));
        assert_eq!(opts2, vec![100, 125, 150, 175]);
        assert_eq!(encode_dpi_relative(100, -1, 2).unwrap(), -1);
    }
}