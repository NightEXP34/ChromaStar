//! Pure Win32 double-buffered GDI dark popup panel (G-Helper style).
//! Zero browser, zero WebView2, zero external crate dependencies, 0% dGPU wake.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelTab {
    Home = 0,
    Fan = 1,
    RgbKb = 2,
    Display = 3,
    GpuPower = 4,
}

pub const DEFAULT_CURVE: [(u8, u8); 5] = [(45, 25), (60, 40), (75, 65), (85, 85), (92, 100)];

#[derive(Debug, Clone)]
pub struct PanelModel {
    pub tab: PanelTab,
    pub online: bool,
    pub board_name: String,
    pub verified: bool,
    pub battery_pct: Option<u8>,

    pub cpu_temp: u8,
    pub cpu_rpm: u16,
    pub cpu_duty: u8,
    pub gpu_temp: u8,
    pub gpu_rpm: u16,
    pub gpu_duty: u8,

    pub nvml_available: bool,
    pub gpu_d3cold: bool,
    pub gpu_name: String,
    pub gpu_nvml_temp: Option<u32>,
    pub gpu_util: Option<u32>,
    pub gpu_power_w: Option<f32>,

    pub power_profile: String,
    pub fan_mode: String,
    pub curve_active: bool,
    pub thermal_handoff: bool,
    pub antidust: bool,
    pub fan_offset: i32,

    pub curve_target_cpu: bool,
    pub cpu_curve: [(u8, u8); 5],
    pub gpu_curve: [(u8, u8); 5],

    pub rgb_color: [u8; 3],
    pub rgb_brightness: u8,
    pub rgb_effect: String,
    pub kb_sleep_secs: u8,
    pub fn_lock: bool,
    pub win_disable: bool,
    pub win_fn_swap: bool,

    pub charger_enabled: bool,
    pub charger_start: u8,
    pub charger_stop: u8,

    pub display_res: String,
    pub display_hz: u32,
    pub hz_options: Vec<u32>,
    pub dpi_percent: u32,
    pub dpi_options: Vec<u32>,

    pub webcam_enabled: bool,
    pub webcam_available: bool,
    pub mic_enabled: bool,
    pub mic_available: bool,

    pub dchu_mux_supported: bool,
    pub detected_mux: Option<String>,
    pub pending_mux: Option<String>,
    pub nvram_info: String,

    pub turbo_mode: u32,
    pub epp: u32,

    pub snapshots: Vec<String>,
    pub toast: String,
    pub toast_error: bool,
}

impl Default for PanelModel {
    fn default() -> Self {
        Self {
            tab: PanelTab::Home,
            online: false,
            board_name: "Evol P15".into(),
            verified: false,
            battery_pct: None,
            cpu_temp: 0,
            cpu_rpm: 0,
            cpu_duty: 0,
            gpu_temp: 0,
            gpu_rpm: 0,
            gpu_duty: 0,
            nvml_available: false,
            gpu_d3cold: false,
            gpu_name: "RTX 4060".into(),
            gpu_nvml_temp: None,
            gpu_util: None,
            gpu_power_w: None,
            power_profile: "balanced".into(),
            fan_mode: "auto".into(),
            curve_active: false,
            thermal_handoff: false,
            antidust: false,
            fan_offset: 0,
            curve_target_cpu: true,
            cpu_curve: DEFAULT_CURVE,
            gpu_curve: DEFAULT_CURVE,
            rgb_color: [0x45, 0xB4, 0xFF],
            rgb_brightness: 80,
            rgb_effect: "breath".into(),
            kb_sleep_secs: 180,
            fn_lock: false,
            win_disable: false,
            win_fn_swap: false,
            charger_enabled: false,
            charger_start: 60,
            charger_stop: 80,
            display_res: String::new(),
            display_hz: 100,
            hz_options: vec![60, 100],
            dpi_percent: 100,
            dpi_options: vec![100, 125, 150, 175],
            webcam_enabled: true,
            webcam_available: false,
            mic_enabled: true,
            mic_available: false,
            dchu_mux_supported: false,
            detected_mux: None,
            pending_mux: None,
            nvram_info: String::new(),
            turbo_mode: 2,
            epp: 50,
            snapshots: Vec::new(),
            toast: String::new(),
            toast_error: false,
        }
    }
}

pub fn norm_slug(s: &str) -> String {
    match s {
        "Silent" => "silent".into(),
        "PowerSaving" => "powersave".into(),
        "Balanced" => "balanced".into(),
        "Performance" => "performance".into(),
        "Auto" => "auto".into(),
        "Max" => "max".into(),
        "MaxQ" => "maxq".into(),
        "Custom" => "custom".into(),
        "DgpuOnly" => "dgpu".into(),
        "MsHybrid" => "mshybrid".into(),
        other => other.to_ascii_lowercase(),
    }
}

pub fn clamp_slider(x: i32, left: i32, width: i32, min: i32, max: i32) -> i32 {
    if width <= 0 || max <= min {
        return min;
    }
    let ratio = ((x - left) as f32 / width as f32).clamp(0.0, 1.0);
    (min as f32 + ratio * (max - min) as f32).round() as i32
}

/// Converts pointer coordinates inside a fan-curve plot rect to `(temp_c, duty_pct)`
/// enforcing the Evol P15 30..=100°C and 25..=100% safety bounds.
pub fn curve_point_from_pos(x: i32, y: i32, left: i32, top: i32, width: i32, height: i32) -> (u8, u8) {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let tx = ((x - left) as f32 / w).clamp(0.0, 1.0);
    let ty = (1.0 - (y - top) as f32 / h).clamp(0.0, 1.0);
    let temp = (30.0 + tx * 70.0).round().clamp(30.0, 100.0) as u8;
    let duty = (ty * 100.0).round().clamp(25.0, 100.0) as u8;
    (temp, duty)
}

pub fn sort_curve_points(pts: &mut [(u8, u8); 5]) {
    pts.sort_by_key(|p| p.0);
    // Ensure strictly increasing temperatures required by FanCurve::validate.
    for i in 1..pts.len() {
        if pts[i].0 <= pts[i - 1].0 {
            pts[i].0 = (pts[i - 1].0 + 1).min(100);
        }
    }
    // If clamped at 100 from the right, pull earlier points back cleanly.
    for i in (0..pts.len() - 1).rev() {
        if pts[i].0 >= pts[i + 1].0 {
            pts[i].0 = pts[i + 1].0.saturating_sub(1).max(30);
        }
    }
}

impl PanelModel {
    pub fn hydrate_status_json(&mut self, v: &Value) {
        self.online = true;
        if let Some(name) = v.get("board_name").and_then(|x| x.as_str()) {
            self.board_name = name.to_string();
        }
        self.verified = v.get("gate").and_then(|x| x.as_str()) == Some("Verified");
        if let Some(p) = v.get("power_profile").and_then(|x| x.as_str()) {
            self.power_profile = norm_slug(p);
        }
        if let Some(f) = v.get("fan_mode").and_then(|x| x.as_str()) {
            self.fan_mode = norm_slug(f);
        }
        if let Some(off) = v.get("fan_offset").and_then(|x| x.as_u64()) {
            let n = off as i32;
            self.fan_offset = if n > 127 { n - 256 } else { n };
        }
        self.battery_pct = v.get("battery_percent").and_then(|x| x.as_u64()).map(|n| n as u8);
        self.curve_active = v.get("curve_active").and_then(|x| x.as_bool()).unwrap_or(false);
        self.thermal_handoff = v.get("thermal_handoff").and_then(|x| x.as_bool()).unwrap_or(false);
        if let Some(t) = v.get("last_telemetry") {
            self.hydrate_telemetry_json(t);
        }
    }

    pub fn hydrate_telemetry_json(&mut self, v: &Value) {
        if let Some(c) = v.get("cpu") {
            self.cpu_temp = c.get("temp_c").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
            self.cpu_rpm = c.get("rpm").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            self.cpu_duty = c.get("duty_percent").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
        }
        if let Some(g) = v.get("gpu1") {
            self.gpu_temp = g.get("temp_c").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
            self.gpu_rpm = g.get("rpm").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            self.gpu_duty = g.get("duty_percent").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
        }
    }

    pub fn hydrate_state_json(&mut self, v: &Value) {
        if let Some(p) = v.get("power_profile").and_then(|x| x.as_str()) {
            self.power_profile = norm_slug(p);
        }
        if let Some(f) = v.get("fan_mode").and_then(|x| x.as_str()) {
            self.fan_mode = norm_slug(f);
        }
        if let Some(off) = v.get("fan_offset").and_then(|x| x.as_u64()) {
            let n = off as i32;
            self.fan_offset = if n > 127 { n - 256 } else { n };
        }
        if let Some(en) = v.get("charger_enabled").and_then(|x| x.as_bool()) {
            self.charger_enabled = en;
        }
        if let Some(s) = v.get("charger_start").and_then(|x| x.as_u64()) {
            self.charger_start = s as u8;
        }
        if let Some(s) = v.get("charger_stop").and_then(|x| x.as_u64()) {
            self.charger_stop = s as u8;
        }
        if let Some(b) = v.get("fn_lock").and_then(|x| x.as_bool()) {
            self.fn_lock = b;
        }
        if let Some(b) = v.get("win_key_disable").and_then(|x| x.as_bool()) {
            self.win_disable = b;
        }
        if let Some(b) = v.get("win_fn_swap").and_then(|x| x.as_bool()) {
            self.win_fn_swap = b;
        }
        if let Some(b) = v.get("rgb_brightness").and_then(|x| x.as_u64()) {
            self.rgb_brightness = ((b * 100 + 127) / 255).min(100) as u8;
        }
        if let Some(e) = v.get("rgb_effect").and_then(|x| x.as_str()) {
            self.rgb_effect = norm_slug(e);
        }
        if let Some(arr) = v.get("rgb_color").and_then(|x| x.as_array()) {
            if arr.len() >= 3 {
                self.rgb_color = [
                    arr[0].as_u64().unwrap_or(0) as u8,
                    arr[1].as_u64().unwrap_or(0) as u8,
                    arr[2].as_u64().unwrap_or(0) as u8,
                ];
            }
        }
        if let Some(s) = v.get("kb_sleep_secs").and_then(|x| x.as_u64()) {
            self.kb_sleep_secs = s as u8;
        }
        if let Some(t) = v.get("turbo_mode").and_then(|x| x.as_u64()) {
            self.turbo_mode = t as u32;
        }
        if let Some(e) = v.get("epp").and_then(|x| x.as_u64()) {
            self.epp = e as u32;
        }
        if let Some(curve) = v.get("active_curve") {
            if let Some(pts) = curve.get("cpu_points").and_then(|x| x.as_array()) {
                for (i, p) in pts.iter().take(5).enumerate() {
                    let t = p.get("temp_c").and_then(|x| x.as_u64()).unwrap_or(45) as u8;
                    let d = p.get("duty_percent").and_then(|x| x.as_u64()).unwrap_or(25) as u8;
                    self.cpu_curve[i] = (t, d.max(25));
                }
            }
            if let Some(pts) = curve.get("gpu_points").and_then(|x| x.as_array()) {
                for (i, p) in pts.iter().take(5).enumerate() {
                    let t = p.get("temp_c").and_then(|x| x.as_u64()).unwrap_or(45) as u8;
                    let d = p.get("duty_percent").and_then(|x| x.as_u64()).unwrap_or(25) as u8;
                    self.gpu_curve[i] = (t, d.max(25));
                }
            }
        }
    }

    pub fn hydrate_gpu_json(&mut self, v: &Value) {
        self.nvml_available = v.get("available").and_then(|x| x.as_bool()).unwrap_or(false);
        self.gpu_d3cold = v.get("d3cold_suspended").and_then(|x| x.as_bool()).unwrap_or(false);
        if let Some(n) = v.get("name").and_then(|x| x.as_str()) {
            self.gpu_name = n.replace("NVIDIA GeForce ", "");
        }
        self.gpu_nvml_temp = v.get("temp_c").and_then(|x| x.as_u64()).map(|n| n as u32);
        self.gpu_util = v.get("utilization_pct").and_then(|x| x.as_u64()).map(|n| n as u32);
        self.gpu_power_w = v.get("power_mw").and_then(|x| x.as_u64()).map(|n| n as f32 / 1000.0);
    }

    pub fn hydrate_mux_json(&mut self, v: &Value) {
        self.dchu_mux_supported = v.get("dchu_supported").and_then(|x| x.as_bool()).unwrap_or(false);
        self.detected_mux = v.get("detected_mode").and_then(|x| x.as_str()).map(norm_slug);
        self.pending_mux = v.get("pending_mode").and_then(|x| x.as_str()).map(norm_slug);
        if let Some(b) = v.get("battery_percent").and_then(|x| x.as_u64()) {
            self.battery_pct = Some(b as u8);
        }
        let avail = v.get("nvram_available").and_then(|x| x.as_bool()).unwrap_or(false);
        let compat = v.get("nvram_compatible").and_then(|x| x.as_bool()).unwrap_or(false);
        let sz = v.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
        self.nvram_info = if avail && !compat {
            format!("NVRAM Setup {}B (pakai DCHU 0x04/0x16)", sz)
        } else if avail {
            format!("NVRAM Setup {}B OK", sz)
        } else {
            "Jalur MUX: DCHU 0x04 sub=0x16".into()
        };
    }

    pub fn set_toast(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toast = msg.into();
        self.toast_error = is_error;
    }

    pub fn active_curve_json(&self) -> Value {
        let cpu: Vec<Value> = self
            .cpu_curve
            .iter()
            .map(|(t, d)| serde_json::json!({ "temp_c": t, "duty_percent": d }))
            .collect();
        let gpu: Vec<Value> = self
            .gpu_curve
            .iter()
            .map(|(t, d)| serde_json::json!({ "temp_c": t, "duty_percent": d }))
            .collect();
        serde_json::json!({
            "name": "custom",
            "cpu_points": cpu,
            "gpu_points": gpu,
            "hysteresis_c": 3,
            "poll_interval_ms": 2000,
            "min_write_interval_ms": 1500
        })
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    use crate::display;
    use crate::tray_state::{service_delete, service_get, service_post};

    const LOGICAL_W: i32 = 460;
    const LOGICAL_H: i32 = 650;

    const WM_DESTROY: u32 = 0x0002;
    const WM_PAINT: u32 = 0x000F;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_SETICON: u32 = 0x0080;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_TIMER: u32 = 0x0113;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;

    const VK_ESCAPE: usize = 0x1B;
    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const WS_OVERLAPPED: u32 = 0x0000_0000;
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_SYSMENU: u32 = 0x0008_0000;
    const WS_MINIMIZEBOX: u32 = 0x0002_0000;
    const SPI_GETWORKAREA: u32 = 0x0030;
    const SRCCOPY: u32 = 0x00CC_0020;
    const PS_SOLID: i32 = 0;
    const TRANSPARENT: i32 = 1;
    const DT_CENTER: u32 = 0x0001;
    const DT_VCENTER: u32 = 0x0004;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_LEFT: u32 = 0x0000;
    const DT_RIGHT: u32 = 0x0002;
    const DT_END_ELLIPSIS: u32 = 0x8000;
    const MB_YESNO: u32 = 0x0000_0004;
    const MB_ICONQUESTION: u32 = 0x0000_0020;
    const IDYES: i32 = 6;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: i32 = 2;
    const PANEL_TIMER_ID: usize = 10;
    const PANEL_POLL_MS: u32 = 2000;

    const fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    const C_BG: u32 = rgb(13, 16, 27);
    const C_CARD: u32 = rgb(21, 26, 46);
    const C_SURF: u32 = rgb(30, 36, 61);
    const C_SURF_HOV: u32 = rgb(40, 48, 80);
    const C_BORDER: u32 = rgb(46, 54, 86);
    const C_TEXT: u32 = rgb(238, 240, 251);
    const C_MUTE: u32 = rgb(146, 154, 184);
    const C_ACC: u32 = rgb(85, 180, 255);
    const C_ACC_BG: u32 = rgb(24, 54, 88);
    const C_OK: u32 = rgb(90, 216, 166);
    const C_OK_BG: u32 = rgb(18, 56, 44);
    const C_WARN: u32 = rgb(245, 181, 86);
    const C_BAD: u32 = rgb(255, 107, 122);
    const C_BAD_BG: u32 = rgb(66, 22, 30);
    const C_GPU: u32 = rgb(195, 145, 255);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct PaintStruct {
        hdc: *mut c_void,
        f_erase: i32,
        rc_paint: Rect,
        f_restore: i32,
        f_inc_update: i32,
        rgb_reserved: [u8; 32],
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        h_br_bg: *mut c_void,
        menu_name: *const u16,
        class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attr: u32,
            val: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn CreateCompatibleBitmap(hdc: *mut c_void, cx: i32, cy: i32) -> *mut c_void;
        fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
        fn DeleteObject(obj: *mut c_void) -> i32;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn BitBlt(
            dst: *mut c_void, x: i32, y: i32, w: i32, h: i32,
            src: *mut c_void, sx: i32, sy: i32, rop: u32,
        ) -> i32;
        fn CreateSolidBrush(color: u32) -> *mut c_void;
        fn CreatePen(style: i32, width: i32, color: u32) -> *mut c_void;
        fn RoundRect(hdc: *mut c_void, l: i32, t: i32, r: i32, b: i32, rw: i32, rh: i32) -> i32;
        fn Rectangle(hdc: *mut c_void, l: i32, t: i32, r: i32, b: i32) -> i32;
        fn Ellipse(hdc: *mut c_void, l: i32, t: i32, r: i32, b: i32) -> i32;
        fn MoveToEx(hdc: *mut c_void, x: i32, y: i32, pt: *mut c_void) -> i32;
        fn LineTo(hdc: *mut c_void, x: i32, y: i32) -> i32;
        fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
        fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
        fn CreateFontW(
            h: i32, w: i32, esc: i32, ori: i32, weight: i32,
            italic: u32, underline: u32, strike: u32,
            charset: u32, out_prec: u32, clip_prec: u32,
            quality: u32, pitch: u32, face: *const u16,
        ) -> *mut c_void;
        fn GetStockObject(i: i32) -> *mut c_void;
        fn GetDeviceCaps(hdc: *mut c_void, index: i32) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(cls: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex: u32, name: *const u16, title: *const u16, style: u32,
            x: i32, y: i32, w: i32, h: i32,
            parent: *mut c_void, menu: *mut c_void, inst: *mut c_void, param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn InvalidateRect(hwnd: *mut c_void, rect: *const Rect, erase: i32) -> i32;
        fn BeginPaint(hwnd: *mut c_void, ps: *mut PaintStruct) -> *mut c_void;
        fn EndPaint(hwnd: *mut c_void, ps: *const PaintStruct) -> i32;
        fn FillRect(hdc: *mut c_void, rect: *const Rect, brush: *mut c_void) -> i32;
        fn DrawTextW(hdc: *mut c_void, text: *const u16, len: i32, rect: *mut Rect, fmt: u32) -> i32;
        fn SetTimer(hwnd: *mut c_void, id: usize, ms: u32, func: *const c_void) -> usize;
        fn KillTimer(hwnd: *mut c_void, id: usize) -> i32;
        fn SetCapture(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseCapture() -> i32;
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, win_ini: u32) -> i32;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn AdjustWindowRectEx(rect: *mut Rect, style: u32, menu: i32, ex: u32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void, after: *mut c_void, x: i32, y: i32, cx: i32, cy: i32, flags: u32,
        ) -> i32;
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn LoadCursorW(inst: *mut c_void, name: *const u16) -> *mut c_void;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rect_contains(r: &Rect, x: i32, y: i32) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Action {
        Tab(usize),
        Profile(&'static str),
        Fan(&'static str),
        ToggleTurbo,
        ToggleFnLock,
        ToggleWinOff,
        ToggleWinSwap,
        ToggleWebcam,
        ToggleMic,
        ToggleAntiDust,
        ToggleCharger,
        ChargerPreset(u8, u8),
        ApplyCharger,
        ClearCurve,
        ApplyCurve,
        DefaultCurve,
        CurveTargetCpu(bool),
        RgbSwatch([u8; 3]),
        RgbEffect(&'static str),
        KbSleep(u8),
        SetHz(u32),
        SetDpi(u32),
        Mux(&'static str),
        TurboMode(u32),
        SaveSnap,
        ApplySnap(String),
        SliderOffset,
        SliderRgbR,
        SliderRgbG,
        SliderRgbB,
        SliderBright,
        SliderChgStart,
        SliderChgStop,
        SliderEpp,
        CurvePt(usize),
    }

    #[derive(Clone)]
    struct Hit {
        id: usize,
        rect: Rect,
        action: Action,
    }

    struct Fonts {
        title: *mut c_void,
        big: *mut c_void,
        sec: *mut c_void,
        body: *mut c_void,
        small: *mut c_void,
    }

    impl Fonts {
        fn new(dpi: i32) -> Self {
            let face = wide("Segoe UI");
            let mk = |pt: i32, weight: i32| unsafe {
                CreateFontW(
                    -((pt * dpi + 36) / 72),
                    0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr(),
                )
            };
            Self {
                title: mk(14, 700),
                big: mk(18, 700),
                sec: mk(9, 700),
                body: mk(9, 400),
                small: mk(8, 400),
            }
        }
    }

    impl Drop for Fonts {
        fn drop(&mut self) {
            unsafe {
                for f in [self.title, self.big, self.sec, self.body, self.small] {
                    if !f.is_null() {
                        DeleteObject(f);
                    }
                }
            }
        }
    }

    struct PanelState {
        hwnd: *mut c_void,
        service: String,
        dpi: i32,
        model: PanelModel,
        hits: Vec<Hit>,
        hover_id: Option<usize>,
        drag: Option<(Action, Rect)>,
        curve_plot: Rect,
        fonts: Fonts,
    }

    unsafe impl Send for PanelState {}

    static PANEL: OnceLock<Mutex<Option<PanelState>>> = OnceLock::new();

    fn panel_slot() -> &'static Mutex<Option<PanelState>> {
        PANEL.get_or_init(|| Mutex::new(None))
    }

    fn sc(px: i32, dpi: i32) -> i32 {
        (px * dpi + 48) / 96
    }

    fn round_box(hdc: *mut c_void, r: &Rect, radius: i32, fill: u32, border: u32) {
        unsafe {
            let brush = CreateSolidBrush(fill);
            let pen = CreatePen(PS_SOLID, 1, border);
            let ob = SelectObject(hdc, brush);
            let op = SelectObject(hdc, pen);
            RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
            SelectObject(hdc, ob);
            SelectObject(hdc, op);
            DeleteObject(brush);
            DeleteObject(pen);
        }
    }

    fn draw_text(hdc: *mut c_void, font: *mut c_void, color: u32, text: &str, r: &Rect, fmt: u32) {
        unsafe {
            SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, color);
            let w = wide(text);
            let mut rc = *r;
            DrawTextW(hdc, w.as_ptr(), -1, &mut rc, fmt | DT_END_ELLIPSIS);
        }
    }

    fn draw_btn(
        hdc: *mut c_void,
        fonts: &Fonts,
        hits: &mut Vec<Hit>,
        hover: Option<usize>,
        r: Rect,
        label: &str,
        active: bool,
        accent: u32,
        action: Action,
    ) {
        let id = hits.len();
        let hovered = hover == Some(id);
        let fill = if active {
            if accent == C_BAD { C_BAD_BG } else if accent == C_OK { C_OK_BG } else { C_ACC_BG }
        } else if hovered {
            C_SURF_HOV
        } else {
            C_SURF
        };
        let border = if active { accent } else if hovered { C_ACC } else { C_BORDER };
        let tcolor = if active { C_TEXT } else { C_TEXT };
        round_box(hdc, &r, 8, fill, border);
        draw_text(
            hdc,
            fonts.body,
            tcolor,
            label,
            &r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        hits.push(Hit { id, rect: r, action });
    }

    fn draw_slider(
        hdc: *mut c_void,
        fonts: &Fonts,
        hits: &mut Vec<Hit>,
        dpi: i32,
        x: i32,
        y: i32,
        w: i32,
        label: &str,
        val_text: &str,
        frac: f32,
        color: u32,
        action: Action,
    ) {
        let lr = Rect { left: x, top: y, right: x + w - sc(64, dpi), bottom: y + sc(16, dpi) };
        let vr = Rect { left: x + w - sc(64, dpi), top: y, right: x + w, bottom: y + sc(16, dpi) };
        draw_text(hdc, fonts.small, C_MUTE, label, &lr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_text(hdc, fonts.small, C_TEXT, val_text, &vr, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);

        let track_y = y + sc(23, dpi);
        let track_h = sc(6, dpi);
        let track = Rect { left: x, top: track_y, right: x + w, bottom: track_y + track_h };
        round_box(hdc, &track, track_h, C_SURF, C_BORDER);
        let f = frac.clamp(0.0, 1.0);
        let fill_w = (w as f32 * f).round() as i32;
        if fill_w > 2 {
            let filled = Rect { left: x, top: track_y, right: x + fill_w, bottom: track_y + track_h };
            round_box(hdc, &filled, track_h, color, color);
        }
        let kx = x + fill_w;
        let ky = track_y + track_h / 2;
        let kr = sc(6, dpi);
        unsafe {
            let b = CreateSolidBrush(C_TEXT);
            let p = CreatePen(PS_SOLID, 1, color);
            let ob = SelectObject(hdc, b);
            let op = SelectObject(hdc, p);
            Ellipse(hdc, kx - kr, ky - kr, kx + kr, ky + kr);
            SelectObject(hdc, ob);
            SelectObject(hdc, op);
            DeleteObject(b);
            DeleteObject(p);
        }
        let id = hits.len();
        hits.push(Hit {
            id,
            rect: Rect { left: x, top: track_y - sc(8, dpi), right: x + w, bottom: track_y + track_h + sc(8, dpi) },
            action,
        });
    }

    fn draw_pill(hdc: *mut c_void, fonts: &Fonts, r: Rect, text: &str, fg: u32, bg: u32) {
        round_box(hdc, &r, r.bottom - r.top, bg, fg);
        draw_text(hdc, fonts.small, fg, text, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    fn render_panel(st: &mut PanelState, hdc: *mut c_void, cw: i32, ch: i32) {
        let dpi = st.dpi;
        let pad = sc(14, dpi);
        let gap = sc(8, dpi);
        let inner_w = cw - pad * 2;
        st.hits.clear();

        unsafe {
            let bg = CreateSolidBrush(C_BG);
            FillRect(hdc, &Rect { left: 0, top: 0, right: cw, bottom: ch }, bg);
            DeleteObject(bg);
        }

        // Top accent bar
        let bar = Rect { left: 0, top: 0, right: cw, bottom: sc(3, dpi) };
        unsafe {
            let ab = CreateSolidBrush(C_ACC);
            FillRect(hdc, &bar, ab);
            DeleteObject(ab);
        }

        // Header
        let mut y = sc(12, dpi);
        draw_text(
            hdc,
            st.fonts.title,
            C_TEXT,
            "★ ChromaStar",
            &Rect { left: pad, top: y, right: pad + sc(150, dpi), bottom: y + sc(24, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let px_right = cw - pad;
        let online_r = Rect { left: px_right - sc(56, dpi), top: y + sc(2, dpi), right: px_right, bottom: y + sc(22, dpi) };
        draw_pill(
            hdc,
            &st.fonts,
            online_r,
            if st.model.online { "Online" } else { "Offline" },
            if st.model.online { C_OK } else { C_BAD },
            if st.model.online { C_OK_BG } else { C_BAD_BG },
        );
        let bat_text = st.model.battery_pct.map(|b| format!("Bat {}%", b)).unwrap_or_else(|| "Bat --".into());
        let bat_r = Rect { left: online_r.left - sc(66, dpi), top: y + sc(2, dpi), right: online_r.left - sc(6, dpi), bottom: y + sc(22, dpi) };
        let bat_col = if st.model.battery_pct.unwrap_or(100) < 10 { C_BAD } else { C_MUTE };
        draw_pill(hdc, &st.fonts, bat_r, &bat_text, bat_col, C_CARD);
        let gate_r = Rect { left: bat_r.left - sc(64, dpi), top: y + sc(2, dpi), right: bat_r.left - sc(6, dpi), bottom: y + sc(22, dpi) };
        draw_pill(
            hdc,
            &st.fonts,
            gate_r,
            if st.model.verified { "Verified" } else { "Gated" },
            if st.model.verified { C_ACC } else { C_WARN },
            if st.model.verified { C_ACC_BG } else { C_CARD },
        );

        // CPU & GPU Telemetry cards
        y += sc(32, dpi);
        let card_h = sc(60, dpi);
        let half_w = (inner_w - gap) / 2;
        let cpu_r = Rect { left: pad, top: y, right: pad + half_w, bottom: y + card_h };
        let gpu_r = Rect { left: cpu_r.right + gap, top: y, right: cw - pad, bottom: y + card_h };
        round_box(hdc, &cpu_r, 10, C_CARD, C_BORDER);
        round_box(hdc, &gpu_r, 10, C_CARD, C_BORDER);

        draw_text(
            hdc, st.fonts.small, C_ACC, "CPU",
            &Rect { left: cpu_r.left + sc(10, dpi), top: cpu_r.top + sc(6, dpi), right: cpu_r.right - sc(10, dpi), bottom: cpu_r.top + sc(20, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            hdc, st.fonts.big, if st.model.cpu_temp >= 90 { C_BAD } else { C_TEXT },
            &if st.model.online { format!("{}°C", st.model.cpu_temp) } else { "--".into() },
            &Rect { left: cpu_r.left + sc(10, dpi), top: cpu_r.top + sc(20, dpi), right: cpu_r.left + sc(90, dpi), bottom: cpu_r.bottom - sc(8, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            hdc, st.fonts.small, C_MUTE,
            &format!("{} RPM\n{}% duty", st.model.cpu_rpm, st.model.cpu_duty),
            &Rect { left: cpu_r.left + sc(92, dpi), top: cpu_r.top + sc(24, dpi), right: cpu_r.right - sc(10, dpi), bottom: cpu_r.bottom - sc(6, dpi) },
            DT_RIGHT,
        );

        let gpu_label = if st.model.gpu_d3cold { "GPU (D3cold)" } else { "GPU" };
        draw_text(
            hdc, st.fonts.small, C_GPU, gpu_label,
            &Rect { left: gpu_r.left + sc(10, dpi), top: gpu_r.top + sc(6, dpi), right: gpu_r.right - sc(10, dpi), bottom: gpu_r.top + sc(20, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            hdc, st.fonts.big, if st.model.gpu_temp >= 90 { C_BAD } else { C_TEXT },
            &if st.model.online { format!("{}°C", st.model.gpu_temp) } else { "--".into() },
            &Rect { left: gpu_r.left + sc(10, dpi), top: gpu_r.top + sc(20, dpi), right: gpu_r.left + sc(90, dpi), bottom: gpu_r.bottom - sc(8, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            hdc, st.fonts.small, C_MUTE,
            &format!("{} RPM\n{}% duty", st.model.gpu_rpm, st.model.gpu_duty),
            &Rect { left: gpu_r.left + sc(92, dpi), top: gpu_r.top + sc(24, dpi), right: gpu_r.right - sc(10, dpi), bottom: gpu_r.bottom - sc(6, dpi) },
            DT_RIGHT,
        );

        // Tabs
        y += card_h + sc(10, dpi);
        let tab_h = sc(30, dpi);
        let tabs = ["Home", "Fan", "RGB & KB", "Display", "GPU & Pwr"];
        let tw = (inner_w - gap * 4) / 5;
        for (i, label) in tabs.iter().enumerate() {
            let tx = pad + i as i32 * (tw + gap);
            let tr = Rect { left: tx, top: y, right: if i == 4 { cw - pad } else { tx + tw }, bottom: y + tab_h };
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, tr, label, st.model.tab as usize == i, C_ACC, Action::Tab(i));
        }

        y += tab_h + sc(12, dpi);
        let content_bottom = ch - sc(38, dpi);

        // Tab body
        match st.model.tab {
            PanelTab::Home => render_home(st, hdc, pad, y, inner_w, gap),
            PanelTab::Fan => render_fan(st, hdc, pad, y, inner_w, gap),
            PanelTab::RgbKb => render_rgb(st, hdc, pad, y, inner_w, gap),
            PanelTab::Display => render_display(st, hdc, pad, y, inner_w, gap),
            PanelTab::GpuPower => render_gpu_power(st, hdc, pad, y, inner_w, gap),
        }

        // Toast bar
        let toast_r = Rect { left: pad, top: content_bottom + sc(4, dpi), right: cw - pad, bottom: ch - sc(8, dpi) };
        let (tbg, tfg, tmsg) = if st.model.toast.is_empty() {
            (C_CARD, C_MUTE, if st.model.thermal_handoff { "PERINGATAN: Thermal handoff aktif (EC AUTO)" } else { "Esc / X untuk sembunyikan ke tray" })
        } else if st.model.toast_error {
            (C_BAD_BG, C_BAD, st.model.toast.as_str())
        } else {
            (C_OK_BG, C_OK, st.model.toast.as_str())
        };
        round_box(hdc, &toast_r, 6, tbg, C_BORDER);
        draw_text(
            hdc,
            st.fonts.small,
            tfg,
            tmsg,
            &Rect { left: toast_r.left + sc(8, dpi), top: toast_r.top, right: toast_r.right - sc(8, dpi), bottom: toast_r.bottom },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    fn section_card(hdc: *mut c_void, fonts: &Fonts, dpi: i32, x: i32, y: i32, w: i32, h: i32, title: &str) -> Rect {
        let r = Rect { left: x, top: y, right: x + w, bottom: y + h };
        round_box(hdc, &r, 10, C_CARD, C_BORDER);
        draw_text(
            hdc, fonts.sec, C_MUTE, title,
            &Rect { left: x + sc(10, dpi), top: y + sc(6, dpi), right: x + w - sc(10, dpi), bottom: y + sc(22, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        r
    }

    fn render_home(st: &mut PanelState, hdc: *mut c_void, pad: i32, mut y: i32, w: i32, gap: i32) {
        let dpi = st.dpi;
        let cp = sc(10, dpi);
        let bh = sc(34, dpi);

        // Power Profile
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "POWER PROFILE (EC 0x79)");
        let profiles = [("Silent", "silent"), ("Power Save", "powersave"), ("Balanced", "balanced"), ("Perf", "performance")];
        let bw = (w - cp * 2 - gap * 3) / 4;
        for (i, (label, slug)) in profiles.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            let br = Rect { left: bx, top: y + sc(28, dpi), right: if i == 3 { pad + w - cp } else { bx + bw }, bottom: y + sc(28, dpi) + bh };
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, br, label, st.model.power_profile == *slug, C_ACC, Action::Profile(slug));
        }
        y += ch + sc(10, dpi);

        // Fan Mode
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "FAN MODE");
        let fans = [("Auto", "auto"), ("Max", "max"), ("Silent", "silent"), ("MaxQ", "maxq"), ("Custom", "custom")];
        let bw = (w - cp * 2 - gap * 4) / 5;
        for (i, (label, slug)) in fans.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            let br = Rect { left: bx, top: y + sc(28, dpi), right: if i == 4 { pad + w - cp } else { bx + bw }, bottom: y + sc(28, dpi) + bh };
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, br, label, st.model.fan_mode == *slug, C_ACC, Action::Fan(slug));
        }
        y += ch + sc(10, dpi);

        // Quick Toggles
        let ch = sc(116, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "QUICK TOGGLES");
        let bw = (w - cp * 2 - gap) / 2;
        let row1 = y + sc(28, dpi);
        let row2 = row1 + bh + gap;
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp, top: row1, right: pad + cp + bw, bottom: row1 + bh },
            if st.model.turbo_mode > 0 { "CPU Turbo: ON" } else { "CPU Turbo: OFF" }, st.model.turbo_mode > 0, C_ACC, Action::ToggleTurbo);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp + bw + gap, top: row1, right: pad + w - cp, bottom: row1 + bh },
            if st.model.fn_lock { "Fn Lock: ON" } else { "Fn Lock: OFF" }, st.model.fn_lock, C_ACC, Action::ToggleFnLock);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp, top: row2, right: pad + cp + bw, bottom: row2 + bh },
            if st.model.webcam_enabled { "Webcam: ON" } else { "Webcam: OFF" }, st.model.webcam_enabled, if st.model.webcam_enabled { C_OK } else { C_BAD }, Action::ToggleWebcam);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp + bw + gap, top: row2, right: pad + w - cp, bottom: row2 + bh },
            if st.model.mic_enabled { "Mic: ON" } else { "Mic: MUTED" }, st.model.mic_enabled, if st.model.mic_enabled { C_OK } else { C_BAD }, Action::ToggleMic);
        y += ch + sc(10, dpi);

        // FlexiCharger Quick
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, &format!("BATTERY LIMIT ({}-{}%)", st.model.charger_start, st.model.charger_stop));
        let bw = (w - cp * 2 - gap * 3) / 4;
        let ry = y + sc(28, dpi);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp, top: ry, right: pad + cp + bw, bottom: ry + bh },
            if st.model.charger_enabled { "ON" } else { "OFF" }, st.model.charger_enabled, C_OK, Action::ToggleCharger);
        for (i, (lbl, s, e)) in [("60-80%", 60u8, 80u8), ("50-80%", 50u8, 80u8), ("80-100%", 80u8, 100u8)].iter().enumerate() {
            let bx = pad + cp + (i as i32 + 1) * (bw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: ry, right: if i == 2 { pad + w - cp } else { bx + bw }, bottom: ry + bh },
                lbl, st.model.charger_start == *s && st.model.charger_stop == *e, C_ACC, Action::ChargerPreset(*s, *e));
        }
        y += ch + sc(10, dpi);

        // Restore EC AUTO button
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad, top: y, right: pad + w, bottom: y + sc(36, dpi) },
            "Restore EC Fan AUTO (Safety Reset)", st.model.fan_mode == "auto", C_OK, Action::ClearCurve);
    }

    fn render_fan(st: &mut PanelState, hdc: *mut c_void, pad: i32, mut y: i32, w: i32, gap: i32) {
        let dpi = st.dpi;
        let cp = sc(10, dpi);
        let bh = sc(30, dpi);

        // Mode & Anti-Dust
        let ch = sc(116, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "FAN CONTROL");
        let fans = [("Auto", "auto"), ("Max", "max"), ("Silent", "silent"), ("MaxQ", "maxq"), ("Custom", "custom")];
        let bw = (w - cp * 2 - gap * 4) / 5;
        for (i, (label, slug)) in fans.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: y + sc(28, dpi), right: if i == 4 { pad + w - cp } else { bx + bw }, bottom: y + sc(28, dpi) + bh },
                label, st.model.fan_mode == *slug, C_ACC, Action::Fan(slug));
        }
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: y + sc(66, dpi), right: pad + cp + sc(140, dpi), bottom: y + sc(66, dpi) + bh },
            if st.model.antidust { "Anti-Dust: ON" } else { "Anti-Dust: OFF" }, st.model.antidust, C_WARN, Action::ToggleAntiDust);
        let frac = (st.model.fan_offset + 20) as f32 / 40.0;
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp + sc(152, dpi), y + sc(64, dpi), w - cp * 2 - sc(152, dpi),
            "Fan Offset", &format!("{:+}%", st.model.fan_offset), frac, C_ACC, Action::SliderOffset);
        y += ch + sc(10, dpi);

        // Curve Graph
        let ch = sc(290, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "FAN CURVE (DRAG TITIK, FLOOR 25%)");
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + w - cp - sc(116, dpi), top: y + sc(4, dpi), right: pad + w - cp - sc(60, dpi), bottom: y + sc(24, dpi) },
            "CPU", st.model.curve_target_cpu, C_ACC, Action::CurveTargetCpu(true));
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + w - cp - sc(54, dpi), top: y + sc(4, dpi), right: pad + w - cp, bottom: y + sc(24, dpi) },
            "GPU", !st.model.curve_target_cpu, C_GPU, Action::CurveTargetCpu(false));

        let plot = Rect {
            left: pad + cp + sc(26, dpi),
            top: y + sc(34, dpi),
            right: pad + w - cp - sc(8, dpi),
            bottom: y + ch - sc(58, dpi),
        };
        st.curve_plot = plot;
        let pw = (plot.right - plot.left).max(1);
        let ph = (plot.bottom - plot.top).max(1);
        round_box(hdc, &plot, 4, C_BG, C_BORDER);

        // >95°C danger band
        let hx = plot.left + (pw as f32 * (95.0 - 30.0) / 70.0) as i32;
        unsafe {
            let db = CreateSolidBrush(C_BAD_BG);
            FillRect(hdc, &Rect { left: hx, top: plot.top + 1, right: plot.right - 1, bottom: plot.bottom - 1 }, db);
            DeleteObject(db);
        }

        // Grid lines
        unsafe {
            let gp = CreatePen(PS_SOLID, 1, C_BORDER);
            let op = SelectObject(hdc, gp);
            for d in [25, 50, 75, 100] {
                let gy = plot.bottom - (ph as f32 * d as f32 / 100.0) as i32;
                MoveToEx(hdc, plot.left, gy, std::ptr::null_mut());
                LineTo(hdc, plot.right, gy);
                draw_text(hdc, st.fonts.small, C_MUTE, &format!("{}%", d),
                    &Rect { left: pad + sc(2, dpi), top: gy - sc(7, dpi), right: plot.left - sc(4, dpi), bottom: gy + sc(7, dpi) },
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            }
            for t in [30, 50, 70, 90, 100] {
                let gx = plot.left + (pw as f32 * (t - 30) as f32 / 70.0) as i32;
                draw_text(hdc, st.fonts.small, C_MUTE, &format!("{}°", t),
                    &Rect { left: gx - sc(14, dpi), top: plot.bottom + sc(2, dpi), right: gx + sc(14, dpi), bottom: plot.bottom + sc(16, dpi) },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(hdc, op);
            DeleteObject(gp);
        }

        // Live temp marker
        let live_temp = if st.model.curve_target_cpu { st.model.cpu_temp } else { st.model.gpu_temp };
        let ltx = plot.left + (pw as f32 * ((live_temp as f32 - 30.0) / 70.0).clamp(0.0, 1.0)) as i32;
        unsafe {
            let lp = CreatePen(PS_SOLID, 1, C_OK);
            let op = SelectObject(hdc, lp);
            MoveToEx(hdc, ltx, plot.top, std::ptr::null_mut());
            LineTo(hdc, ltx, plot.bottom);
            SelectObject(hdc, op);
            DeleteObject(lp);
        }

        // Curve polyline & draggable nodes
        let pts = if st.model.curve_target_cpu { st.model.cpu_curve } else { st.model.gpu_curve };
        let ccol = if st.model.curve_target_cpu { C_ACC } else { C_GPU };
        let coords: Vec<(i32, i32)> = pts
            .iter()
            .map(|(t, d)| {
                (
                    plot.left + (pw as f32 * (*t as f32 - 30.0) / 70.0) as i32,
                    plot.bottom - (ph as f32 * *d as f32 / 100.0) as i32,
                )
            })
            .collect();
        unsafe {
            let cp_pen = CreatePen(PS_SOLID, 2, ccol);
            let op = SelectObject(hdc, cp_pen);
            for w2 in coords.windows(2) {
                MoveToEx(hdc, w2[0].0, w2[0].1, std::ptr::null_mut());
                LineTo(hdc, w2[1].0, w2[1].1);
            }
            SelectObject(hdc, op);
            DeleteObject(cp_pen);
        }
        let nr = sc(6, dpi);
        for (i, (px, py)) in coords.iter().enumerate() {
            unsafe {
                let nb = CreateSolidBrush(C_CARD);
                let np = CreatePen(PS_SOLID, 2, ccol);
                let ob = SelectObject(hdc, nb);
                let op = SelectObject(hdc, np);
                Ellipse(hdc, px - nr, py - nr, px + nr, py + nr);
                SelectObject(hdc, ob);
                SelectObject(hdc, op);
                DeleteObject(nb);
                DeleteObject(np);
            }
            let id = st.hits.len();
            st.hits.push(Hit {
                id,
                rect: Rect { left: px - nr - 4, top: py - nr - 4, right: px + nr + 4, bottom: py + nr + 4 },
                action: Action::CurvePt(i),
            });
        }

        // Action buttons
        let by = y + ch - sc(38, dpi);
        let bw = (w - cp * 2 - gap * 2) / 3;
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: by, right: pad + cp + bw, bottom: by + sc(28, dpi) },
            "Default", false, C_ACC, Action::DefaultCurve);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp + bw + gap, top: by, right: pad + cp + bw * 2 + gap, bottom: by + sc(28, dpi) },
            "Clear AUTO", false, C_OK, Action::ClearCurve);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp + (bw + gap) * 2, top: by, right: pad + w - cp, bottom: by + sc(28, dpi) },
            "Apply Curve", st.model.curve_active, C_ACC, Action::ApplyCurve);
    }

    fn render_rgb(st: &mut PanelState, hdc: *mut c_void, pad: i32, mut y: i32, w: i32, gap: i32) {
        let dpi = st.dpi;
        let cp = sc(10, dpi);

        // Color & Brightness
        let ch = sc(210, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "KEYBOARD RGB COLOR & BRIGHTNESS");
        let preview = Rect { left: pad + w - cp - sc(46, dpi), top: y + sc(6, dpi), right: pad + w - cp, bottom: y + sc(22, dpi) };
        let [r, g, b] = st.model.rgb_color;
        round_box(hdc, &preview, 4, rgb(r, g, b), C_BORDER);

        let swatches: [[u8; 3]; 8] = [
            [0x45, 0xB4, 0xFF], [0x10, 0xB9, 0x81], [0xF5, 0x9E, 0x0B], [0xDC, 0x14, 0x3C],
            [0x9B, 0x7B, 0xFF], [0xFF, 0x6F, 0xAE], [0x45, 0xD6, 0xC8], [0xFF, 0xFF, 0xFF],
        ];
        let sw = (w - cp * 2 - gap * 7) / 8;
        for (i, col) in swatches.iter().enumerate() {
            let sx = pad + cp + i as i32 * (sw + gap);
            let sr = Rect { left: sx, top: y + sc(28, dpi), right: if i == 7 { pad + w - cp } else { sx + sw }, bottom: y + sc(52, dpi) };
            let active = st.model.rgb_color == *col;
            round_box(hdc, &sr, 6, rgb(col[0], col[1], col[2]), if active { C_TEXT } else { C_BORDER });
            let id = st.hits.len();
            st.hits.push(Hit { id, rect: sr, action: Action::RgbSwatch(*col) });
        }
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(62, dpi), w - cp * 2,
            "Red", &r.to_string(), r as f32 / 255.0, rgb(255, 90, 90), Action::SliderRgbR);
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(98, dpi), w - cp * 2,
            "Green", &g.to_string(), g as f32 / 255.0, rgb(90, 220, 140), Action::SliderRgbG);
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(134, dpi), w - cp * 2,
            "Blue", &b.to_string(), b as f32 / 255.0, C_ACC, Action::SliderRgbB);
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(170, dpi), w - cp * 2,
            "Brightness", &format!("{}%", st.model.rgb_brightness), st.model.rgb_brightness as f32 / 100.0, C_TEXT, Action::SliderBright);
        y += ch + sc(10, dpi);

        // Effects
        let ch = sc(96, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "EFFECT");
        let effects = [("Breath", "breath"), ("Cycle", "cycle"), ("Wave", "wave"), ("Dance", "dance"), ("Tempo", "tempo"), ("Flash", "flash"), ("Random", "random")];
        let bw = (w - cp * 2 - gap * 3) / 4;
        for (i, (lbl, slug)) in effects.iter().enumerate() {
            let col = i % 4;
            let row = i / 4;
            let bx = pad + cp + col as i32 * (bw + gap);
            let by = y + sc(28, dpi) + row as i32 * sc(32, dpi);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: by, right: bx + bw, bottom: by + sc(26, dpi) },
                lbl, st.model.rgb_effect == *slug, C_ACC, Action::RgbEffect(slug));
        }
        y += ch + sc(10, dpi);

        // Sleep timer & Keys
        let ch = sc(104, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, &format!("SLEEP TIMER ({}s) & KEYS", st.model.kb_sleep_secs));
        let timers = [("Off", 0u8), ("30s", 30u8), ("60s", 60u8), ("180s", 180u8), ("255s", 255u8)];
        let bw = (w - cp * 2 - gap * 4) / 5;
        for (i, (lbl, sec)) in timers.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: y + sc(28, dpi), right: if i == 4 { pad + w - cp } else { bx + bw }, bottom: y + sc(54, dpi) },
                lbl, st.model.kb_sleep_secs == *sec, C_ACC, Action::KbSleep(*sec));
        }
        let kw = (w - cp * 2 - gap * 2) / 3;
        let ky = y + sc(64, dpi);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp, top: ky, right: pad + cp + kw, bottom: ky + sc(28, dpi) },
            if st.model.fn_lock { "Fn Lock: ON" } else { "Fn Lock: OFF" }, st.model.fn_lock, C_ACC, Action::ToggleFnLock);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp + kw + gap, top: ky, right: pad + cp + kw * 2 + gap, bottom: ky + sc(28, dpi) },
            if st.model.win_disable { "No Win: ON" } else { "No Win: OFF" }, st.model.win_disable, C_ACC, Action::ToggleWinOff);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id, Rect { left: pad + cp + (kw + gap) * 2, top: ky, right: pad + w - cp, bottom: ky + sc(28, dpi) },
            if st.model.win_fn_swap { "Swap: ON" } else { "Swap: OFF" }, st.model.win_fn_swap, C_ACC, Action::ToggleWinSwap);
    }

    fn render_display(st: &mut PanelState, hdc: *mut c_void, pad: i32, mut y: i32, w: i32, gap: i32) {
        let dpi = st.dpi;
        let cp = sc(10, dpi);
        let bh = sc(32, dpi);

        // Display Refresh Rate
        let ch = sc(78, dpi);
        let res_title = if st.model.display_res.is_empty() {
            "REFRESH RATE".to_string()
        } else {
            format!("REFRESH RATE ({})", st.model.display_res)
        };
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, &res_title);
        let opts = st.model.hz_options.clone();
        let n = opts.len().max(1);
        let bw = (w - cp * 2 - gap * (n as i32 - 1)) / n as i32;
        for (i, hz) in opts.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: y + sc(30, dpi), right: if i + 1 == n { pad + w - cp } else { bx + bw }, bottom: y + sc(30, dpi) + bh },
                &format!("{} Hz", hz), st.model.display_hz == *hz, C_ACC, Action::SetHz(*hz));
        }
        y += ch + sc(10, dpi);

        // Display Scaling
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "DISPLAY SCALING (DPI)");
        let dopts = st.model.dpi_options.clone();
        let dn = dopts.len().max(1);
        let dw = (w - cp * 2 - gap * (dn as i32 - 1)) / dn as i32;
        for (i, d) in dopts.iter().enumerate() {
            let bx = pad + cp + i as i32 * (dw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: y + sc(30, dpi), right: if i + 1 == dn { pad + w - cp } else { bx + dw }, bottom: y + sc(30, dpi) + bh },
                &format!("{}%", d), st.model.dpi_percent == *d, C_ACC, Action::SetDpi(*d));
        }
        y += ch + sc(10, dpi);

        // Privacy
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "PRIVACY (CONSENTSTORE + CORE AUDIO)");
        let hw = (w - cp * 2 - gap) / 2;
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: y + sc(30, dpi), right: pad + cp + hw, bottom: y + sc(30, dpi) + bh },
            if st.model.webcam_enabled { "Webcam: ALLOW" } else { "Webcam: BLOCKED" },
            st.model.webcam_enabled, if st.model.webcam_enabled { C_OK } else { C_BAD }, Action::ToggleWebcam);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp + hw + gap, top: y + sc(30, dpi), right: pad + w - cp, bottom: y + sc(30, dpi) + bh },
            if st.model.mic_enabled { "Mic: ACTIVE" } else { "Mic: MUTED" },
            st.model.mic_enabled, if st.model.mic_enabled { C_OK } else { C_BAD }, Action::ToggleMic);
        y += ch + sc(10, dpi);

        // FlexiCharger Full
        let ch = sc(146, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "FLEXICHARGER (BATTERY CARE)");
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: y + sc(28, dpi), right: pad + cp + sc(110, dpi), bottom: y + sc(56, dpi) },
            if st.model.charger_enabled { "Enabled" } else { "Disabled" }, st.model.charger_enabled, C_OK, Action::ToggleCharger);
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + w - cp - sc(110, dpi), top: y + sc(28, dpi), right: pad + w - cp, bottom: y + sc(56, dpi) },
            "Apply Limit", false, C_ACC, Action::ApplyCharger);
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(66, dpi), w - cp * 2,
            "Start charge below", &format!("{}%", st.model.charger_start), (st.model.charger_start.saturating_sub(40)) as f32 / 50.0, C_ACC, Action::SliderChgStart);
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(104, dpi), w - cp * 2,
            "Stop charge at", &format!("{}%", st.model.charger_stop), (st.model.charger_stop.saturating_sub(70)) as f32 / 30.0, C_OK, Action::SliderChgStop);
    }

    fn render_gpu_power(st: &mut PanelState, hdc: *mut c_void, pad: i32, mut y: i32, w: i32, gap: i32) {
        let dpi = st.dpi;
        let cp = sc(10, dpi);
        let bh = sc(32, dpi);

        // NVML Card
        let ch = sc(68, dpi);
        let gtitle = if st.model.gpu_d3cold {
            format!("{} (D3COLD SLEEP)", st.model.gpu_name)
        } else if st.model.nvml_available {
            format!("{} (ACTIVE)", st.model.gpu_name)
        } else {
            format!("{} (UNAVAILABLE)", st.model.gpu_name)
        };
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, &gtitle);
        let gline = if st.model.gpu_d3cold || !st.model.nvml_available {
            "Temp: --   |   Util: --   |   Power: --".to_string()
        } else {
            format!(
                "Temp: {}   |   Util: {}   |   Power: {}",
                st.model.gpu_nvml_temp.map(|v| format!("{}°C", v)).unwrap_or_else(|| "--".into()),
                st.model.gpu_util.map(|v| format!("{}%", v)).unwrap_or_else(|| "--".into()),
                st.model.gpu_power_w.map(|v| format!("{:.1} W", v)).unwrap_or_else(|| "--".into()),
            )
        };
        draw_text(hdc, st.fonts.body, C_TEXT, &gline,
            &Rect { left: pad + cp, top: y + sc(30, dpi), right: pad + w - cp, bottom: y + ch - sc(10, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        y += ch + sc(10, dpi);

        // GPU MUX Switch
        let ch = sc(100, dpi);
        let active_mux = st.model.detected_mux.as_deref().unwrap_or("mshybrid");
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "GPU MUX SWITCH (REBOOT REQUIRED)");
        let hw = (w - cp * 2 - gap) / 2;
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: y + sc(28, dpi), right: pad + cp + hw, bottom: y + sc(28, dpi) + bh },
            "MSHybrid (iGPU+dGPU)", active_mux == "mshybrid", C_OK, Action::Mux("mshybrid"));
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp + hw + gap, top: y + sc(28, dpi), right: pad + w - cp, bottom: y + sc(28, dpi) + bh },
            "dGPU Only (Direct)", active_mux == "dgpu", C_WARN, Action::Mux("dgpu"));
        let info = if let Some(ref p) = st.model.pending_mux {
            format!("Pending: {} (restart laptop untuk menerapkan)", p)
        } else {
            st.model.nvram_info.clone()
        };
        draw_text(hdc, st.fonts.small, if st.model.pending_mux.is_some() { C_WARN } else { C_MUTE }, &info,
            &Rect { left: pad + cp, top: y + sc(68, dpi), right: pad + w - cp, bottom: y + ch - sc(8, dpi) },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        y += ch + sc(10, dpi);

        // CPU Turbo & EPP
        let ch = sc(118, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "CPU TURBO BOOST & EPP");
        let modes = [("Off", 0u32), ("En", 1), ("Aggr", 2), ("Eff", 3), ("EffA", 4)];
        let bw = (w - cp * 2 - gap * 4) / 5;
        for (i, (lbl, m)) in modes.iter().enumerate() {
            let bx = pad + cp + i as i32 * (bw + gap);
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: bx, top: y + sc(28, dpi), right: if i == 4 { pad + w - cp } else { bx + bw }, bottom: y + sc(56, dpi) },
                lbl, st.model.turbo_mode == *m, C_ACC, Action::TurboMode(*m));
        }
        draw_slider(hdc, &st.fonts, &mut st.hits, dpi, pad + cp, y + sc(66, dpi), w - cp * 2,
            "EPP (0=Perf, 100=Hemat)", &st.model.epp.to_string(), st.model.epp as f32 / 100.0, C_ACC, Action::SliderEpp);
        y += ch + sc(10, dpi);

        // Snapshots
        let ch = sc(78, dpi);
        section_card(hdc, &st.fonts, dpi, pad, y, w, ch, "SNAPSHOTS");
        draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
            Rect { left: pad + cp, top: y + sc(30, dpi), right: pad + cp + sc(90, dpi), bottom: y + sc(30, dpi) + bh },
            "Save 'quick'", false, C_OK, Action::SaveSnap);
        let snaps = st.model.snapshots.clone();
        let mut sx = pad + cp + sc(98, dpi);
        for name in snaps.iter().take(3) {
            let sw = sc(86, dpi);
            if sx + sw > pad + w - cp { break; }
            draw_btn(hdc, &st.fonts, &mut st.hits, st.hover_id,
                Rect { left: sx, top: y + sc(30, dpi), right: sx + sw, bottom: y + sc(30, dpi) + bh },
                name, false, C_ACC, Action::ApplySnap(name.clone()));
            sx += sw + gap;
        }
    }

    fn refresh_all(st: &mut PanelState) {
        let addr = st.service.clone();
        match service_get(&addr, "/api/status") {
            Ok(body) => {
                if let Ok(v) = serde_json::from_str::<Value>(&body) {
                    st.model.hydrate_status_json(&v);
                }
            }
            Err(_) => {
                st.model.online = false;
            }
        }
        if st.model.online {
            if let Ok(b) = service_get(&addr, "/api/telemetry") {
                if let Ok(v) = serde_json::from_str::<Value>(&b) { st.model.hydrate_telemetry_json(&v); }
            }
            if let Ok(b) = service_get(&addr, "/api/state") {
                if let Ok(v) = serde_json::from_str::<Value>(&b) { st.model.hydrate_state_json(&v); }
            }
            if let Ok(b) = service_get(&addr, "/api/gpu") {
                if let Ok(v) = serde_json::from_str::<Value>(&b) { st.model.hydrate_gpu_json(&v); }
            }
            if let Ok(b) = service_get(&addr, "/api/mux/status") {
                if let Ok(v) = serde_json::from_str::<Value>(&b) { st.model.hydrate_mux_json(&v); }
            }
            if let Ok(b) = service_get(&addr, "/api/snapshots") {
                if let Ok(list) = serde_json::from_str::<Vec<String>>(&b) { st.model.snapshots = list; }
            }
        }
        if let Ok(ds) = display::list_display_state() {
            if let Some(cur) = ds.current {
                st.model.display_res = format!("{}x{}", cur.width, cur.height);
                st.model.display_hz = cur.refresh_hz;
                let mut hzs: Vec<u32> = ds.modes.iter()
                    .filter(|m| m.width == cur.width && m.height == cur.height)
                    .map(|m| m.refresh_hz)
                    .collect();
                hzs.sort();
                hzs.dedup();
                if !hzs.is_empty() { st.model.hz_options = hzs; }
            }
            if let Some(dpi) = ds.dpi_percent { st.model.dpi_percent = dpi; }
            if !ds.dpi_options.is_empty() { st.model.dpi_options = ds.dpi_options; }
        }
        let pr = chromastar_hal::privacy::read_privacy_status();
        st.model.webcam_available = pr.webcam_available;
        st.model.mic_available = pr.mic_available;
        if let Some(w) = pr.webcam_enabled { st.model.webcam_enabled = w; }
        if let Some(m) = pr.mic_enabled { st.model.mic_enabled = m; }
    }

    fn apply_result(m: &mut PanelModel, res: anyhow::Result<String>, ok_msg: &str) {
        match res {
            Ok(_) => m.set_toast(ok_msg, false),
            Err(e) => m.set_toast(e.to_string(), true),
        }
    }

    fn execute_action(st: &mut PanelState, action: Action) {
        let addr = st.service.clone();
        match action {
            Action::Tab(i) => {
                st.model.tab = match i {
                    1 => PanelTab::Fan,
                    2 => PanelTab::RgbKb,
                    3 => PanelTab::Display,
                    4 => PanelTab::GpuPower,
                    _ => PanelTab::Home,
                };
            }
            Action::Profile(p) => {
                let res = service_post(&addr, "/api/profile", &format!(r#"{{"profile":"{}"}}"#, p));
                if res.is_ok() {
                    st.model.power_profile = p.into();
                    if matches!(p, "performance" | "balanced") && !st.model.curve_active {
                        st.model.fan_mode = "auto".into();
                    }
                }
                apply_result(&mut st.model, res, &format!("Profile → {}", p));
            }
            Action::Fan(f) => {
                let res = if f == "auto" && st.model.curve_active {
                    service_delete(&addr, "/api/fan/curve")
                } else {
                    service_post(&addr, "/api/fan/mode", &format!(r#"{{"mode":"{}"}}"#, f))
                };
                if res.is_ok() {
                    st.model.fan_mode = f.into();
                    if f != "custom" { st.model.curve_active = false; }
                }
                apply_result(&mut st.model, res, &format!("Fan mode → {}", f));
            }
            Action::ToggleTurbo => {
                let next = if st.model.turbo_mode > 0 { 0 } else { 2 };
                let res = service_post(&addr, "/api/power/turbo", &format!(r#"{{"ac":true,"mode":{}}}"#, next));
                if res.is_ok() { st.model.turbo_mode = next; }
                apply_result(&mut st.model, res, &format!("CPU Turbo → {}", if next > 0 { "ON" } else { "OFF" }));
            }
            Action::ToggleFnLock => {
                let next = !st.model.fn_lock;
                let body = format!(r#"{{"fn_lock":{},"win_key_disable":{},"win_fn_swap":{}}}"#, next, st.model.win_disable, st.model.win_fn_swap);
                let res = service_post(&addr, "/api/keyboard", &body);
                if res.is_ok() { st.model.fn_lock = next; }
                apply_result(&mut st.model, res, &format!("Fn Lock → {}", if next { "ON" } else { "OFF" }));
            }
            Action::ToggleWinOff => {
                let next = !st.model.win_disable;
                let body = format!(r#"{{"fn_lock":{},"win_key_disable":{},"win_fn_swap":{}}}"#, st.model.fn_lock, next, st.model.win_fn_swap);
                let res = service_post(&addr, "/api/keyboard", &body);
                if res.is_ok() { st.model.win_disable = next; }
                apply_result(&mut st.model, res, &format!("Win Key Disable → {}", if next { "ON" } else { "OFF" }));
            }
            Action::ToggleWinSwap => {
                let next = !st.model.win_fn_swap;
                let body = format!(r#"{{"fn_lock":{},"win_key_disable":{},"win_fn_swap":{}}}"#, st.model.fn_lock, st.model.win_disable, next);
                let res = service_post(&addr, "/api/keyboard", &body);
                if res.is_ok() { st.model.win_fn_swap = next; }
                apply_result(&mut st.model, res, &format!("Swap Win/Fn → {}", if next { "ON" } else { "OFF" }));
            }
            Action::ToggleWebcam => {
                let next = !st.model.webcam_enabled;
                match chromastar_hal::privacy::set_webcam_enabled(next) {
                    Ok(()) => {
                        st.model.webcam_enabled = next;
                        st.model.set_toast(format!("Webcam → {}", if next { "ALLOW" } else { "BLOCKED" }), false);
                    }
                    Err(_) => {
                        let res = service_post(&addr, "/api/privacy/webcam", &format!(r#"{{"enabled":{}}}"#, next));
                        if res.is_ok() { st.model.webcam_enabled = next; }
                        apply_result(&mut st.model, res, &format!("Webcam → {}", if next { "ALLOW" } else { "BLOCKED" }));
                    }
                }
            }
            Action::ToggleMic => {
                let next = !st.model.mic_enabled;
                match chromastar_hal::privacy::set_mic_enabled(next) {
                    Ok(()) => {
                        st.model.mic_enabled = next;
                        st.model.set_toast(format!("Mic → {}", if next { "ACTIVE" } else { "MUTED" }), false);
                    }
                    Err(e) => st.model.set_toast(e.to_string(), true),
                }
            }
            Action::ToggleAntiDust => {
                let next = !st.model.antidust;
                let res = service_post(&addr, "/api/fan/antidust", &format!(r#"{{"enable":{}}}"#, next));
                if res.is_ok() { st.model.antidust = next; }
                apply_result(&mut st.model, res, &format!("Anti-Dust → {}", if next { "ON" } else { "OFF" }));
            }
            Action::ToggleCharger => {
                let next = !st.model.charger_enabled;
                let body = format!(r#"{{"enable":{},"start":{},"stop":{}}}"#, next, st.model.charger_start, st.model.charger_stop);
                let res = service_post(&addr, "/api/charger", &body);
                if res.is_ok() { st.model.charger_enabled = next; }
                apply_result(&mut st.model, res, &format!("FlexiCharger → {}", if next { "ON" } else { "OFF" }));
            }
            Action::ChargerPreset(s, e) => {
                let body = format!(r#"{{"enable":true,"start":{},"stop":{}}}"#, s, e);
                let res = service_post(&addr, "/api/charger", &body);
                if res.is_ok() {
                    st.model.charger_enabled = true;
                    st.model.charger_start = s;
                    st.model.charger_stop = e;
                }
                apply_result(&mut st.model, res, &format!("Battery limit → {}-{}%", s, e));
            }
            Action::ApplyCharger => {
                let s = st.model.charger_start.min(st.model.charger_stop.saturating_sub(5));
                let e = st.model.charger_stop.max(s + 5).min(100);
                let body = format!(r#"{{"enable":{},"start":{},"stop":{}}}"#, st.model.charger_enabled, s, e);
                let res = service_post(&addr, "/api/charger", &body);
                if res.is_ok() { st.model.charger_start = s; st.model.charger_stop = e; }
                apply_result(&mut st.model, res, &format!("Battery limit → {}-{}%", s, e));
            }
            Action::ClearCurve => {
                let res = service_delete(&addr, "/api/fan/curve");
                if res.is_ok() { st.model.curve_active = false; st.model.fan_mode = "auto".into(); }
                apply_result(&mut st.model, res, "EC Fan AUTO restored");
            }
            Action::ApplyCurve => {
                sort_curve_points(&mut st.model.cpu_curve);
                sort_curve_points(&mut st.model.gpu_curve);
                let payload = st.model.active_curve_json().to_string();
                let res = service_post(&addr, "/api/fan/curve", &payload);
                if res.is_ok() { st.model.curve_active = true; st.model.fan_mode = "custom".into(); }
                apply_result(&mut st.model, res, "Fan curve applied");
            }
            Action::DefaultCurve => {
                if st.model.curve_target_cpu { st.model.cpu_curve = DEFAULT_CURVE; } else { st.model.gpu_curve = DEFAULT_CURVE; }
                st.model.set_toast("Reset ke kurva default (klik Apply)", false);
            }
            Action::CurveTargetCpu(is_cpu) => st.model.curve_target_cpu = is_cpu,
            Action::RgbSwatch([r, g, b]) => {
                let res = service_post(&addr, "/api/rgb/color", &format!(r#"{{"r":{},"g":{},"b":{}}}"#, r, g, b));
                if res.is_ok() { st.model.rgb_color = [r, g, b]; }
                apply_result(&mut st.model, res, "RGB color updated");
            }
            Action::RgbEffect(eff) => {
                let res = service_post(&addr, "/api/rgb", &format!(r#"{{"effect":"{}"}}"#, eff));
                if res.is_ok() { st.model.rgb_effect = eff.into(); }
                apply_result(&mut st.model, res, &format!("RGB effect → {}", eff));
            }
            Action::KbSleep(sec) => {
                let res = service_post(&addr, "/api/keyboard/sleep", &format!(r#"{{"seconds":{}}}"#, sec));
                if res.is_ok() { st.model.kb_sleep_secs = sec; }
                apply_result(&mut st.model, res, &format!("KB sleep → {}s", sec));
            }
            Action::SetHz(hz) => {
                match display::list_display_state().and_then(|ds| {
                    let cur = ds.current.ok_or_else(|| anyhow::anyhow!("no active display"))?;
                    display::apply_display_mode(cur.width, cur.height, hz)
                }) {
                    Ok(()) => {
                        st.model.display_hz = hz;
                        st.model.set_toast(format!("Refresh rate → {} Hz", hz), false);
                    }
                    Err(e) => st.model.set_toast(e.to_string(), true),
                }
            }
            Action::SetDpi(dpi_pct) => match display::apply_dpi_scale(dpi_pct) {
                Ok(()) => {
                    st.model.dpi_percent = dpi_pct;
                    st.model.set_toast(format!("Scaling → {}%", dpi_pct), false);
                }
                Err(e) => st.model.set_toast(e.to_string(), true),
            },
            Action::Mux(_) => {} // handled outside lock for MessageBoxW
            Action::TurboMode(m) => {
                let res = service_post(&addr, "/api/power/turbo", &format!(r#"{{"ac":true,"mode":{}}}"#, m));
                if res.is_ok() { st.model.turbo_mode = m; }
                apply_result(&mut st.model, res, &format!("Turbo mode → {}", m));
            }
            Action::SaveSnap => {
                let res = service_post(&addr, "/api/snapshots", r#"{"name":"quick"}"#);
                if res.is_ok() && !st.model.snapshots.iter().any(|s| s == "quick") {
                    st.model.snapshots.push("quick".into());
                }
                apply_result(&mut st.model, res, "Snapshot 'quick' saved");
            }
            Action::ApplySnap(name) => {
                let res = service_post(&addr, "/api/snapshots/apply", &format!(r#"{{"name":"{}"}}"#, name));
                if res.is_ok() { refresh_all(st); }
                apply_result(&mut st.model, res, &format!("Snapshot '{}' applied", name));
            }
            _ => {}
        }
    }

    fn commit_drag(st: &mut PanelState, action: Action) {
        let addr = st.service.clone();
        match action {
            Action::SliderOffset => {
                let off = st.model.fan_offset;
                let u = if off < 0 { 256 + off } else { off };
                let res = service_post(&addr, "/api/fan/offset", &format!(r#"{{"offset":{}}}"#, u));
                apply_result(&mut st.model, res, &format!("Fan offset → {:+}%", off));
            }
            Action::SliderRgbR | Action::SliderRgbG | Action::SliderRgbB => {
                let [r, g, b] = st.model.rgb_color;
                let res = service_post(&addr, "/api/rgb/color", &format!(r#"{{"r":{},"g":{},"b":{}}}"#, r, g, b));
                apply_result(&mut st.model, res, "RGB color updated");
            }
            Action::SliderBright => {
                let br = st.model.rgb_brightness;
                let raw = ((br as u32) * 255 + 50) / 100;
                let res = service_post(&addr, "/api/rgb", &format!(r#"{{"brightness":{}}}"#, raw.min(255)));
                apply_result(&mut st.model, res, &format!("Brightness → {}%", br));
            }
            Action::SliderEpp => {
                let epp = st.model.epp;
                let res = service_post(&addr, "/api/power/epp", &format!(r#"{{"ac":true,"percent":{}}}"#, epp));
                apply_result(&mut st.model, res, &format!("EPP → {}", epp));
            }
            Action::CurvePt(_) => {
                if st.model.curve_target_cpu {
                    sort_curve_points(&mut st.model.cpu_curve);
                } else {
                    sort_curve_points(&mut st.model.gpu_curve);
                }
                st.model.set_toast("Kurva diubah (klik Apply Curve)", false);
            }
            _ => {}
        }
    }

    fn update_drag(st: &mut PanelState, action: &Action, rect: &Rect, x: i32, y: i32) {
        let w = rect.right - rect.left;
        match action {
            Action::SliderOffset => st.model.fan_offset = clamp_slider(x, rect.left, w, -20, 20),
            Action::SliderRgbR => st.model.rgb_color[0] = clamp_slider(x, rect.left, w, 0, 255) as u8,
            Action::SliderRgbG => st.model.rgb_color[1] = clamp_slider(x, rect.left, w, 0, 255) as u8,
            Action::SliderRgbB => st.model.rgb_color[2] = clamp_slider(x, rect.left, w, 0, 255) as u8,
            Action::SliderBright => st.model.rgb_brightness = clamp_slider(x, rect.left, w, 0, 100) as u8,
            Action::SliderChgStart => {
                let v = clamp_slider(x, rect.left, w, 40, 90) as u8;
                st.model.charger_start = v;
                if st.model.charger_stop <= v { st.model.charger_stop = (v + 5).min(100); }
            }
            Action::SliderChgStop => {
                let v = clamp_slider(x, rect.left, w, 70, 100) as u8;
                st.model.charger_stop = v;
                if st.model.charger_start >= v { st.model.charger_start = v.saturating_sub(5).max(40); }
            }
            Action::SliderEpp => st.model.epp = clamp_slider(x, rect.left, w, 0, 100) as u32,
            Action::CurvePt(i) => {
                let plot = st.curve_plot;
                let (t, d) = curve_point_from_pos(x, y, plot.left, plot.top, plot.right - plot.left, plot.bottom - plot.top);
                if st.model.curve_target_cpu {
                    st.model.cpu_curve[*i] = (t, d);
                } else {
                    st.model.gpu_curve[*i] = (t, d);
                }
            }
            _ => {}
        }
    }

    fn position_window(hwnd: *mut c_void, dpi: i32) {
        unsafe {
            let mut client = Rect { left: 0, top: 0, right: sc(LOGICAL_W, dpi), bottom: sc(LOGICAL_H, dpi) };
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            AdjustWindowRectEx(&mut client, style, 0, 0);
            let win_w = client.right - client.left;
            let win_h = client.bottom - client.top;
            let mut work = Rect { left: 0, top: 0, right: 1920, bottom: 1040 };
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut c_void, 0);
            let x = (work.right - win_w - sc(12, dpi)).max(work.left);
            let y = (work.bottom - win_h - sc(12, dpi)).max(work.top);
            SetWindowPos(hwnd, std::ptr::null_mut(), x, y, win_w, win_h, 0x0014); // SWP_NOZORDER | SWP_NOACTIVATE
        }
    }

    fn lo_i16(lparam: isize) -> i32 {
        (lparam as u16) as i16 as i32
    }
    fn hi_i16(lparam: isize) -> i32 {
        ((lparam >> 16) as u16) as i16 as i32
    }

    unsafe extern "system" fn panel_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        match msg {
            WM_ERASEBKGND => return 1,
            WM_CLOSE => {
                KillTimer(hwnd, PANEL_TIMER_ID);
                ShowWindow(hwnd, SW_HIDE);
                return 0;
            }
            WM_KEYDOWN => {
                if wparam == VK_ESCAPE {
                    KillTimer(hwnd, PANEL_TIMER_ID);
                    ShowWindow(hwnd, SW_HIDE);
                    return 0;
                }
            }
            WM_TIMER => {
                if wparam == PANEL_TIMER_ID && IsWindowVisible(hwnd) != 0 {
                    if let Ok(mut g) = panel_slot().lock() {
                        if let Some(st) = g.as_mut() {
                            refresh_all(st);
                        }
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            WM_PAINT => {
                let mut ps: PaintStruct = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let cw = (ps.rc_paint.right - ps.rc_paint.left).max(1);
                let ch = (ps.rc_paint.bottom - ps.rc_paint.top).max(1);
                let mem_dc = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, cw, ch);
                let old_bmp = SelectObject(mem_dc, bmp);
                if let Ok(mut g) = panel_slot().lock() {
                    if let Some(st) = g.as_mut() {
                        render_panel(st, mem_dc, cw, ch);
                    }
                }
                BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
                SelectObject(mem_dc, old_bmp);
                DeleteObject(bmp);
                DeleteDC(mem_dc);
                EndPaint(hwnd, &ps);
                return 0;
            }
            WM_MOUSEMOVE => {
                let x = lo_i16(lparam);
                let y = hi_i16(lparam);
                let mut redraw = false;
                if let Ok(mut g) = panel_slot().lock() {
                    if let Some(st) = g.as_mut() {
                        if let Some((act, rect)) = st.drag.clone() {
                            update_drag(st, &act, &rect, x, y);
                            redraw = true;
                        } else {
                            let new_hover = st.hits.iter().find(|h| rect_contains(&h.rect, x, y)).map(|h| h.id);
                            if new_hover != st.hover_id {
                                st.hover_id = new_hover;
                                redraw = true;
                            }
                        }
                    }
                }
                if redraw {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            WM_LBUTTONDOWN => {
                let x = lo_i16(lparam);
                let y = hi_i16(lparam);
                let mut mux_req: Option<(&'static str, String)> = None;
                let mut redraw = false;
                if let Ok(mut g) = panel_slot().lock() {
                    if let Some(st) = g.as_mut() {
                        if let Some(hit) = st.hits.iter().find(|h| rect_contains(&h.rect, x, y)).cloned() {
                            match hit.action {
                                Action::Mux(mode) => {
                                    mux_req = Some((mode, st.service.clone()));
                                }
                                Action::SliderOffset
                                | Action::SliderRgbR
                                | Action::SliderRgbG
                                | Action::SliderRgbB
                                | Action::SliderBright
                                | Action::SliderChgStart
                                | Action::SliderChgStop
                                | Action::SliderEpp
                                | Action::CurvePt(_) => {
                                    update_drag(st, &hit.action, &hit.rect, x, y);
                                    st.drag = Some((hit.action, hit.rect));
                                    SetCapture(hwnd);
                                    redraw = true;
                                }
                                act => {
                                    execute_action(st, act);
                                    redraw = true;
                                }
                            }
                        }
                    }
                }
                if let Some((mode, svc)) = mux_req {
                    let msg = if mode == "dgpu" {
                        "Pindah GPU MUX ke dGPU Only lewat DCHU (0x04 sub=0x16)?\nPerubahan aktif setelah restart laptop."
                    } else {
                        "Pindah GPU MUX ke MSHybrid lewat DCHU (0x04 sub=0x16)?\nPerubahan aktif setelah restart laptop."
                    };
                    if MessageBoxW(hwnd, wide(msg).as_ptr(), wide("ChromaStar — GPU MUX").as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES {
                        let res = service_post(&svc, "/api/mux", &format!(r#"{{"mode":"{}"}}"#, mode));
                        if let Ok(mut g) = panel_slot().lock() {
                            if let Some(st) = g.as_mut() {
                                if res.is_ok() { st.model.pending_mux = Some(mode.into()); }
                                apply_result(&mut st.model, res, &format!("MUX → {} (restart required)", mode));
                            }
                        }
                        redraw = true;
                    }
                }
                if redraw {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            WM_LBUTTONUP => {
                let mut redraw = false;
                if let Ok(mut g) = panel_slot().lock() {
                    if let Some(st) = g.as_mut() {
                        if let Some((act, _)) = st.drag.take() {
                            ReleaseCapture();
                            commit_drag(st, act);
                            redraw = true;
                        }
                    }
                }
                if redraw {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            WM_DESTROY => return 0,
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn init_panel(service: &str, h_icon: *mut c_void) {
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class_name = wide("ChromaStarNativePanel");
            let cls = WndClassExW {
                cb_size: std::mem::size_of::<WndClassExW>() as u32,
                style: 0,
                lpfn_wnd_proc: panel_wnd_proc as *const () as isize,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: instance,
                h_icon,
                h_cursor: LoadCursorW(std::ptr::null_mut(), 32512usize as *const u16),
                h_br_bg: GetStockObject(5),
                menu_name: std::ptr::null(),
                class_name: class_name.as_ptr(),
                h_icon_sm: h_icon,
            };
            RegisterClassExW(&cls);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let hdc = GetDC(std::ptr::null_mut());
            let dpi = if !hdc.is_null() {
                let d = GetDeviceCaps(hdc, 88);
                ReleaseDC(std::ptr::null_mut(), hdc);
                if d > 0 { d } else { 96 }
            } else {
                96
            };
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                wide("ChromaStar").as_ptr(),
                style,
                0, 0, sc(LOGICAL_W, dpi), sc(LOGICAL_H, dpi),
                std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return;
            }
            if !h_icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, 0, h_icon as isize);
                SendMessageW(hwnd, WM_SETICON, 1, h_icon as isize);
            }
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
            let corner: i32 = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const c_void, 4);
            position_window(hwnd, dpi);

            let mut guard = panel_slot().lock().expect("panel mutex poisoned");
            *guard = Some(PanelState {
                hwnd,
                service: service.to_string(),
                dpi,
                model: PanelModel::default(),
                hits: Vec::new(),
                hover_id: None,
                drag: None,
                curve_plot: Rect { left: 0, top: 0, right: 0, bottom: 0 },
                fonts: Fonts::new(dpi),
            });
        }
    }

    pub fn show_panel() {
        let hwnd = {
            let Ok(mut g) = panel_slot().lock() else { return };
            let Some(st) = g.as_mut() else { return };
            refresh_all(st);
            st.hwnd
        };
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            SetTimer(hwnd, PANEL_TIMER_ID, PANEL_POLL_MS, std::ptr::null());
        }
    }

    pub fn hide_panel() {
        let hwnd = {
            let Ok(g) = panel_slot().lock() else { return };
            let Some(st) = g.as_ref() else { return };
            st.hwnd
        };
        unsafe {
            KillTimer(hwnd, PANEL_TIMER_ID);
            ShowWindow(hwnd, SW_HIDE);
        }
    }

    pub fn toggle_panel() -> bool {
        let hwnd = {
            let Ok(g) = panel_slot().lock() else { return false };
            let Some(st) = g.as_ref() else { return false };
            st.hwnd
        };
        if unsafe { IsWindowVisible(hwnd) } != 0 {
            hide_panel();
            false
        } else {
            show_panel();
            true
        }
    }

    pub fn destroy_panel() {
        let hwnd = {
            let Ok(mut g) = panel_slot().lock() else { return };
            g.take().map(|st| st.hwnd)
        };
        if let Some(h) = hwnd {
            unsafe {
                KillTimer(h, PANEL_TIMER_ID);
                DestroyWindow(h);
            }
        }
    }
}

#[cfg(windows)]
pub use native::{destroy_panel, hide_panel, init_panel, show_panel, toggle_panel};

#[cfg(not(windows))]
pub fn init_panel(_service: &str, _h_icon: *mut std::ffi::c_void) {}
#[cfg(not(windows))]
pub fn show_panel() {}
#[cfg(not(windows))]
pub fn hide_panel() {}
#[cfg(not(windows))]
pub fn toggle_panel() -> bool { false }
#[cfg(not(windows))]
pub fn destroy_panel() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hydrates_status_telemetry_mux_and_gpu() {
        let mut m = PanelModel::default();
        m.hydrate_status_json(&serde_json::json!({
            "board_name": "Colorful Evol P15",
            "gate": "Verified",
            "power_profile": "PowerSaving",
            "fan_mode": "Auto",
            "battery_percent": 74,
            "last_telemetry": {
                "cpu": { "temp_c": 61, "rpm": 2722, "duty_percent": 32 },
                "gpu1": { "temp_c": 48, "rpm": 2461, "duty_percent": 30 }
            }
        }));
        assert!(m.online);
        assert!(m.verified);
        assert_eq!(m.power_profile, "powersave");
        assert_eq!(m.fan_mode, "auto");
        assert_eq!(m.cpu_temp, 61);
        assert_eq!(m.gpu_rpm, 2461);

        m.hydrate_gpu_json(&serde_json::json!({
            "available": true,
            "d3cold_suspended": false,
            "name": "NVIDIA GeForce RTX 4060 Laptop GPU",
            "temp_c": 54,
            "utilization_pct": 20,
            "power_mw": 19410
        }));
        assert_eq!(m.gpu_name, "RTX 4060 Laptop GPU");
        assert_eq!(m.gpu_nvml_temp, Some(54));

        m.hydrate_mux_json(&serde_json::json!({
            "dchu_supported": true,
            "detected_mode": "mshybrid",
            "pending_mode": "dgpu",
            "nvram_available": true,
            "nvram_compatible": false,
            "size": 1200
        }));
        assert!(m.dchu_mux_supported);
        assert_eq!(m.detected_mux.as_deref(), Some("mshybrid"));
        assert_eq!(m.pending_mux.as_deref(), Some("dgpu"));
    }

    #[test]
    fn slider_and_curve_bounds_enforce_safety() {
        assert_eq!(clamp_slider(50, 100, 200, 0, 100), 0);
        assert_eq!(clamp_slider(200, 100, 200, 0, 100), 50);
        assert_eq!(clamp_slider(400, 100, 200, 0, 100), 100);

        assert_eq!(curve_point_from_pos(0, 500, 10, 10, 100, 100), (30, 25));
        assert_eq!(curve_point_from_pos(500, 0, 10, 10, 100, 100), (100, 100));

        let mut pts = [(60, 40), (60, 50), (45, 25), (90, 90), (80, 75)];
        sort_curve_points(&mut pts);
        for w in pts.windows(2) {
            assert!(w[0].0 < w[1].0);
        }
    }
}
