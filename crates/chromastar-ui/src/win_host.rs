//! Native Windows tray host using raw user32.dll + shell32.dll bindings.
//! On Open, spawns `msedge.exe --app=<url>`; Close-to-Tray kills the Edge
//! process so the WebView2 memory is fully released while the tray stays.

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::process::Child;
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::tray_state::{TrayAction, TrayController, WindowLifecycle};

    const WM_TRAYICON: u32 = 0x8001;
    const WM_DESTROY: u32 = 0x0002;
    const WM_COMMAND: u32 = 0x0111;
    const WM_TIMER: u32 = 0x0113;
    const WM_LBUTTONUP: usize = 0x0202;
    const WM_RBUTTONUP: usize = 0x0205;
    const WM_USER_TRAY_CLICK: u32 = 0x8002;
    const WM_USER_READD_TRAY: u32 = 0x8003;
    const NIM_ADD: u32 = 0;
    const NIM_MODIFY: u32 = 1;
    const NIM_DELETE: u32 = 2;
    const NIF_MESSAGE: u32 = 1;
    const NIF_ICON: u32 = 2;
    const NIF_TIP: u32 = 4;
    const MF_STRING: u32 = 0;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const IDI_APPLICATION: *const u16 = 32512usize as *const u16;
    const POLL_TIMER_ID: usize = 1;
    const POLL_INTERVAL_MS: u32 = 5000;

    static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

    const ID_TOGGLE: u32 = 101;
    const ID_SILENT: u32 = 102;
    const ID_POWERSAVING: u32 = 103;
    const ID_BALANCED: u32 = 104;
    const ID_PERFORMANCE: u32 = 105;
    const ID_FAN_AUTO: u32 = 106;
    const ID_QUIT: u32 = 107;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    /// Exact Vista+ `NOTIFYICONDATAW` layout (976 bytes on x64).
    /// Windows `Shell_NotifyIconW` strictly rejects unknown `cbSize` values.
    #[repr(C)]
    pub(super) struct NotifyIconDataW {
        cb_size: u32,
        hwnd: *mut c_void,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: *mut c_void,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: *mut c_void,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(cls: *const WNDCLASSEXW) -> u16;
        fn CreateWindowExW(
            ex: u32, name: *const u16, title: *const u16, style: u32,
            x: i32, y: i32, w: i32, h: i32,
            parent: *mut c_void, menu: *mut c_void, instance: *mut c_void, param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn CreatePopupMenu() -> *mut c_void;
        fn AppendMenuW(menu: *mut c_void, flags: u32, id: usize, text: *const u16) -> i32;
        fn TrackPopupMenu(
            menu: *mut c_void, flags: u32, x: i32, y: i32, n_reserved: i32,
            hwnd: *mut c_void, lparam: *mut c_void,
        ) -> i32;
        fn DestroyMenu(menu: *mut c_void) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn GetCursorPos(pos: *mut Point) -> i32;
        fn GetMessageW(msg: *mut WinMsg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const WinMsg) -> i32;
        fn DispatchMessageW(msg: *const WinMsg) -> isize;
        fn LoadIconW(instance: *mut c_void, icon_name: *const u16) -> *mut c_void;
        fn RegisterWindowMessageW(msg_name: *const u16) -> u32;
        fn CreateIconFromResourceEx(
            presbits: *const u8,
            dw_res_size: u32,
            f_icon: i32,
            dw_ver: u32,
            cx_desired: i32,
            cy_desired: i32,
            flags: u32,
        ) -> *mut c_void;
        fn DestroyIcon(h_icon: *mut c_void) -> i32;
        fn SetTimer(
            hwnd: *mut c_void,
            id_event: usize,
            elapse_ms: u32,
            timer_func: *const c_void,
        ) -> usize;
        fn KillTimer(hwnd: *mut c_void, id_event: usize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(msg: u32, data: *const NotifyIconDataW) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    #[repr(C)]
    struct WNDCLASSEXW {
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

    #[repr(C)]
    struct WinMsg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct EdgeChild(Option<Child>);

    impl Drop for EdgeChild {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    pub struct WinTrayHost {
        controller: TrayController,
        service: String,
        ui_bridge_port: Option<u16>,
        edge: EdgeChild,
    }

    impl WinTrayHost {
        pub fn new(service: &str) -> Self {
            Self {
                controller: TrayController::new(),
                service: service.to_string(),
                ui_bridge_port: None,
                edge: EdgeChild(None),
            }
        }

        fn app_url(&self) -> String {
            match self.ui_bridge_port {
                Some(port) => format!("http://{}/?ui=127.0.0.1:{}", self.service, port),
                None => format!("http://{}/", self.service),
            }
        }

        fn resolve_edge_exe() -> String {
            for var in ["ProgramFiles(x86)", "ProgramFiles"] {
                if let Ok(root) = std::env::var(var) {
                    let candidate = format!(r"{}\Microsoft\Edge\Application\msedge.exe", root);
                    if std::path::Path::new(&candidate).exists() {
                        return candidate;
                    }
                }
            }
            "msedge.exe".to_string()
        }

        fn sync_edge_state(&mut self) {
            if let Some(child) = self.edge.0.as_mut() {
                if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                    self.edge.0 = None;
                    self.controller.window = WindowLifecycle::DestroyedIdle;
                }
            } else if self.controller.window == WindowLifecycle::OpenActive {
                self.controller.window = WindowLifecycle::DestroyedIdle;
            }
        }

        fn open_edge(&mut self) {
            self.sync_edge_state();
            if self.edge.0.is_some() {
                return;
            }
            let profile = std::env::var("LOCALAPPDATA")
                .map(|d| format!("{}\\ChromaStar\\WebViewProfile", d))
                .unwrap_or_else(|_| ".".to_string());
            let url = self.app_url();
            let edge = Self::resolve_edge_exe();
            match std::process::Command::new(&edge)
                .args([
                    format!("--app={}", url),
                    "--window-size=1180,780".to_string(),
                    format!("--user-data-dir={}", profile),
                ])
                .spawn()
            {
                Ok(child) => self.edge.0 = Some(child),
                Err(e) => eprintln!("failed to spawn {}: {}", edge, e),
            }
        }

        fn close_edge(&mut self) {
            self.edge.0 = None;
        }

        fn refresh_status(&mut self) {
            let Ok(body) = crate::tray_state::service_get(&self.service, "/api/status") else {
                return;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&body) else {
                return;
            };
            if let Some(t) = val.get("last_telemetry") {
                if let Some(cpu) = t.get("cpu") {
                    if let Some(temp) = cpu.get("temp_c").and_then(|v| v.as_u64()) {
                        self.controller.last_cpu_temp = Some(temp.min(255) as u8);
                    }
                    if let Some(rpm) = cpu.get("rpm").and_then(|v| v.as_u64()) {
                        self.controller.last_cpu_rpm = Some(rpm.min(u16::MAX as u64) as u16);
                    }
                }
                if let Some(gpu) = t.get("gpu1") {
                    if let Some(temp) = gpu.get("temp_c").and_then(|v| v.as_u64()) {
                        self.controller.last_gpu_temp = Some(temp.min(255) as u8);
                    }
                }
            }
            if let Some(p) = val.get("power_profile").and_then(|v| v.as_str()) {
                use chromastar_hal::ec::PowerProfile;
                self.controller.last_profile = match p {
                    "Silent" => Some(PowerProfile::Silent),
                    "PowerSaving" => Some(PowerProfile::PowerSaving),
                    "Balanced" => Some(PowerProfile::Balanced),
                    "Performance" => Some(PowerProfile::Performance),
                    _ => self.controller.last_profile,
                };
            }
        }

        fn apply_action(&mut self, action: TrayAction) {
            match action {
                TrayAction::OpenWindow => {
                    self.sync_edge_state();
                    self.controller.handle_action(action);
                    if self.controller.window == WindowLifecycle::OpenActive {
                        self.open_edge();
                    }
                }
                TrayAction::ToggleWindow => {
                    self.sync_edge_state();
                    self.controller.handle_action(action);
                    if self.controller.window == WindowLifecycle::OpenActive {
                        self.open_edge();
                    } else {
                        self.close_edge();
                    }
                }
                TrayAction::CloseToTray => {
                    self.controller.handle_action(action);
                    self.close_edge();
                }
                TrayAction::SetProfile(p) => {
                    self.controller.handle_action(action);
                    let _ = crate::tray_state::service_post(
                        &self.service,
                        "/api/profile",
                        &format!("{{\"profile\":\"{}\"}}", profile_slug(p)),
                    );
                }
                TrayAction::RestoreFanAuto => {
                    self.controller.handle_action(action);
                    let _ = crate::tray_state::service_post(
                        &self.service,
                        "/api/fan/mode",
                        r#"{"mode":"auto"}"#,
                    );
                }
                TrayAction::Quit => {}
            }
        }

        fn show_menu(&self, hwnd: *mut c_void) {
            unsafe {
                let menu = CreatePopupMenu();
                AppendMenuW(menu, MF_STRING, ID_TOGGLE as usize, wide("Open ChromaStar UI").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                AppendMenuW(menu, MF_STRING, ID_SILENT as usize, wide("Silent").as_ptr());
                AppendMenuW(menu, MF_STRING, ID_POWERSAVING as usize, wide("Power Saving").as_ptr());
                AppendMenuW(menu, MF_STRING, ID_BALANCED as usize, wide("Balanced").as_ptr());
                AppendMenuW(menu, MF_STRING, ID_PERFORMANCE as usize, wide("Performance").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                AppendMenuW(menu, MF_STRING, ID_FAN_AUTO as usize, wide("Restore EC AUTO").as_ptr());
                AppendMenuW(menu, MF_STRING, ID_QUIT as usize, wide("Quit").as_ptr());
                let mut pos = Point { x: 0, y: 0 };
                GetCursorPos(&mut pos);
                SetForegroundWindow(hwnd);
                TrackPopupMenu(menu, TPM_RIGHTBUTTON, pos.x, pos.y, 0, hwnd, std::ptr::null_mut());
                DestroyMenu(menu);
            }
        }

        pub fn run(&mut self, start_minimized: bool) -> anyhow::Result<()> {
            let mut bridge = crate::ui_bridge::start_ui_bridge(17421).ok();
            self.ui_bridge_port = bridge.as_ref().map(|b| b.addr().port());
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let class_name = wide("ChromaStarTrayWindow");
                let cls = WNDCLASSEXW {
                    cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: wnd_proc as *const () as isize,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: instance,
                    h_icon: std::ptr::null_mut(),
                    h_cursor: std::ptr::null_mut(),
                    h_br_bg: std::ptr::null_mut(),
                    menu_name: std::ptr::null(),
                    class_name: class_name.as_ptr(),
                    h_icon_sm: std::ptr::null_mut(),
                };
                RegisterClassExW(&cls);
                TASKBAR_CREATED_MSG
                    .store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
                let hwnd = CreateWindowExW(
                    0, class_name.as_ptr(), wide("ChromaStar Tray").as_ptr(), 0,
                    0, 0, 0, 0,
                    std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null_mut(),
                );
                if hwnd.is_null() {
                    anyhow::bail!("CreateWindowExW failed");
                }
                let custom_icon = create_star_icon();
                let h_icon = if !custom_icon.is_null() {
                    custom_icon
                } else {
                    LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
                };
                self.refresh_status();
                let mut nid: NotifyIconDataW = std::mem::zeroed();
                nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
                nid.hwnd = hwnd;
                nid.u_id = 1;
                nid.u_flags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
                nid.u_callback_message = WM_TRAYICON;
                nid.h_icon = h_icon;
                write_tip(&mut nid, &self.controller);
                for attempt in 0..5 {
                    if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                        break;
                    }
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                }
                SetTimer(hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, std::ptr::null());

                if !start_minimized {
                    self.apply_action(TrayAction::OpenWindow);
                }

                loop {
                    let mut msg: WinMsg = std::mem::zeroed();
                    let ret = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                    if ret <= 0 {
                        break;
                    }
                    match msg.message {
                        WM_USER_READD_TRAY => {
                            Shell_NotifyIconW(NIM_ADD, &nid);
                        }
                        WM_TIMER => {
                            if msg.wparam == POLL_TIMER_ID {
                                self.sync_edge_state();
                                self.refresh_status();
                                update_tip(&mut nid, &self.controller);
                            }
                        }
                        WM_USER_TRAY_CLICK => {
                            if msg.wparam == WM_RBUTTONUP {
                                self.show_menu(hwnd);
                            } else if msg.wparam == WM_LBUTTONUP {
                                self.apply_action(TrayAction::ToggleWindow);
                                update_tip(&mut nid, &self.controller);
                            }
                        }
                        WM_COMMAND => {
                            let id = (msg.wparam & 0xFFFF) as u32;
                            let action = match id {
                                ID_TOGGLE => Some(TrayAction::ToggleWindow),
                                ID_SILENT => Some(TrayAction::SetProfile(chromastar_hal::ec::PowerProfile::Silent)),
                                ID_POWERSAVING => Some(TrayAction::SetProfile(chromastar_hal::ec::PowerProfile::PowerSaving)),
                                ID_BALANCED => Some(TrayAction::SetProfile(chromastar_hal::ec::PowerProfile::Balanced)),
                                ID_PERFORMANCE => Some(TrayAction::SetProfile(chromastar_hal::ec::PowerProfile::Performance)),
                                ID_FAN_AUTO => Some(TrayAction::RestoreFanAuto),
                                ID_QUIT => Some(TrayAction::Quit),
                                _ => None,
                            };
                            if let Some(action) = action {
                                let quit = action == TrayAction::Quit;
                                self.apply_action(action);
                                update_tip(&mut nid, &self.controller);
                                if quit {
                                    KillTimer(hwnd, POLL_TIMER_ID);
                                    Shell_NotifyIconW(NIM_DELETE, &nid);
                                    DestroyWindow(hwnd);
                                    break;
                                }
                            }
                        }
                        WM_DESTROY => {
                            KillTimer(hwnd, POLL_TIMER_ID);
                            Shell_NotifyIconW(NIM_DELETE, &nid);
                            break;
                        }
                        _ => {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                KillTimer(hwnd, POLL_TIMER_ID);
                if !custom_icon.is_null() {
                    DestroyIcon(custom_icon);
                }
            }
            if let Some(mut b) = bridge.take() {
                b.stop();
            }
            Ok(())
        }
    }

    fn profile_slug(p: chromastar_hal::ec::PowerProfile) -> &'static str {
        use chromastar_hal::ec::PowerProfile;
        match p {
            PowerProfile::Silent => "silent",
            PowerProfile::PowerSaving => "powersave",
            PowerProfile::Balanced => "balanced",
            PowerProfile::Performance => "performance",
        }
    }

    fn write_tip(nid: &mut NotifyIconDataW, controller: &TrayController) {
        nid.sz_tip = [0; 128];
        let tip = wide(&controller.format_tooltip());
        for (slot, ch) in nid.sz_tip.iter_mut().zip(tip.iter()) {
            *slot = *ch;
        }
    }

    fn update_tip(nid: &mut NotifyIconDataW, controller: &TrayController) {
        write_tip(nid, controller);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, nid) };
    }

    /// Generates a 32x32 RGBA ChromaStar star icon in memory as a DIB resource
    /// so the tray icon needs no external `.ico` file.
    fn create_star_icon() -> *mut c_void {
        const SIZE: usize = 32;
        let mut buf = Vec::with_capacity(40 + SIZE * SIZE * 4 + SIZE * (SIZE / 8));
        // BITMAPINFOHEADER (40 bytes)
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&(SIZE as i32).to_le_bytes());
        buf.extend_from_slice(&((SIZE * 2) as i32).to_le_bytes()); // doubled for AND mask
        buf.extend_from_slice(&1u16.to_le_bytes()); // planes
        buf.extend_from_slice(&32u16.to_le_bytes()); // bpp
        buf.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        buf.extend_from_slice(&0u32.to_le_bytes()); // size image
        buf.extend_from_slice(&0i32.to_le_bytes()); // xppm
        buf.extend_from_slice(&0i32.to_le_bytes()); // yppm
        buf.extend_from_slice(&0u32.to_le_bytes()); // clr used
        buf.extend_from_slice(&0u32.to_le_bytes()); // clr important

        let cx = 15.5f32;
        let cy = 15.5f32;
        let outer = 11.2f32;
        let inner = 4.6f32;

        // Precompute 10 vertices of the 5-point star.
        let mut verts = [(0.0f32, 0.0f32); 10];
        for (i, v) in verts.iter_mut().enumerate() {
            let angle = (i as f32 * 36.0 - 90.0).to_radians();
            let r = if i % 2 == 0 { outer } else { inner };
            *v = (cx + r * angle.cos(), cy + r * angle.sin());
        }

        let in_star = |px: f32, py: f32| -> bool {
            let mut inside = false;
            let mut j = verts.len() - 1;
            for i in 0..verts.len() {
                let (xi, yi) = verts[i];
                let (xj, yj) = verts[j];
                let intersect = ((yi > py) != (yj > py))
                    && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
                if intersect {
                    inside = !inside;
                }
                j = i;
            }
            inside
        };

        // Bottom-up BGRA pixels.
        for row in (0..SIZE).rev() {
            for col in 0..SIZE {
                // Rounded-square dark badge mask with soft corners.
                let dx = (col as f32 - cx).abs();
                let dy = (row as f32 - cy).abs();
                let qx = (dx - 9.5).max(0.0);
                let qy = (dy - 9.5).max(0.0);
                let corner_dist = (qx * qx + qy * qy).sqrt();
                let in_badge = corner_dist <= 5.5;
                let on_border = in_badge && corner_dist >= 4.4;

                if !in_badge {
                    buf.extend_from_slice(&[0, 0, 0, 0]);
                    continue;
                }

                // 4-sample check for smoother star edges.
                let mut hits = 0u8;
                for (ox, oy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    if in_star(col as f32 + ox - 0.5, row as f32 + oy - 0.5) {
                        hits += 1;
                    }
                }

                let t = ((col as f32 + row as f32) / (2.0 * (SIZE - 1) as f32)).clamp(0.0, 1.0);
                let sr = (0x45 as f32 + (0xC3 - 0x45) as f32 * t) as u8;
                let sg = (0xD6 as f32 + (0x6B - 0xD6) as f32 * t) as u8;
                let sb = (0xC8 as f32 + (0xFF - 0xC8) as f32 * t) as u8;

                if hits > 0 {
                    let frac = hits as f32 / 4.0;
                    let r = (0x0F as f32 + (sr as f32 - 0x0F as f32) * frac) as u8;
                    let g = (0x14 as f32 + (sg as f32 - 0x14 as f32) * frac) as u8;
                    let b = (0x22 as f32 + (sb as f32 - 0x22 as f32) * frac) as u8;
                    buf.extend_from_slice(&[b, g, r, 255]);
                } else if on_border {
                    buf.extend_from_slice(&[sb, sg, sr, 200]);
                } else {
                    buf.extend_from_slice(&[0x22, 0x14, 0x0F, 245]);
                }
            }
        }

        // Zero AND mask (alpha channel handles transparency).
        buf.resize(buf.len() + SIZE * (SIZE / 8), 0);

        unsafe {
            CreateIconFromResourceEx(
                buf.as_ptr(),
                buf.len() as u32,
                1,
                0x0003_0000,
                SIZE as i32,
                SIZE as i32,
                0,
            )
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
        let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
        if msg == WM_TRAYICON {
            PostMessageW(hwnd, WM_USER_TRAY_CLICK, lparam as usize, 0);
        } else if taskbar_created != 0 && msg == taskbar_created {
            PostMessageW(hwnd, WM_USER_READD_TRAY, 0, 0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[cfg(all(test, target_pointer_width = "64"))]
    #[test]
    fn notify_icon_data_size_matches_vista_x64() {
        assert_eq!(std::mem::size_of::<NotifyIconDataW>(), 976);
    }
}

#[cfg(windows)]
pub fn run_tray_host(service: &str, start_minimized: bool) -> anyhow::Result<()> {
    native::WinTrayHost::new(service).run(start_minimized)
}

#[cfg(not(windows))]
pub fn run_tray_host(service: &str, _start_minimized: bool) -> anyhow::Result<()> {
    println!(
        "native tray host runs on Windows only; UI would open at http://{}/",
        service
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn stub_runs_cleanly_off_windows() {
        if cfg!(not(windows)) {
            assert!(super::run_tray_host("127.0.0.1:17420", true).is_ok());
        }
    }
}