use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use chromastar_hal::ec::PowerProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowLifecycle {
    DestroyedIdle,
    OpenActive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    OpenWindow,
    CloseToTray,
    SetProfile(PowerProfile),
    RestoreFanAuto,
    Quit,
}

pub struct TrayController {
    pub window: WindowLifecycle,
    pub last_profile: Option<PowerProfile>,
    pub last_cpu_temp: Option<u8>,
    pub last_gpu_temp: Option<u8>,
    pub last_cpu_rpm: Option<u16>,
}

impl TrayController {
    pub fn new() -> Self {
        Self {
            window: WindowLifecycle::DestroyedIdle,
            last_profile: None,
            last_cpu_temp: None,
            last_gpu_temp: None,
            last_cpu_rpm: None,
        }
    }

    /// Returns a status message for the action, or None when nothing to report.
    pub fn handle_action(&mut self, action: TrayAction) -> Option<&'static str> {
        match action {
            TrayAction::ToggleWindow => {
                self.window = match self.window {
                    WindowLifecycle::DestroyedIdle => WindowLifecycle::OpenActive,
                    WindowLifecycle::OpenActive => WindowLifecycle::DestroyedIdle,
                };
                None
            }
            TrayAction::OpenWindow => {
                self.window = WindowLifecycle::OpenActive;
                None
            }
            TrayAction::CloseToTray => {
                if self.window == WindowLifecycle::OpenActive {
                    self.window = WindowLifecycle::DestroyedIdle;
                    Some("window closed to tray")
                } else {
                    Some("window already closed")
                }
            }
            TrayAction::SetProfile(p) => {
                self.last_profile = Some(p);
                None
            }
            TrayAction::RestoreFanAuto => {
                None
            }
            TrayAction::Quit => Some("quit"),
        }
    }

    pub fn format_tooltip(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(t) = self.last_cpu_temp {
            let mut s = format!("CPU {}°C", t);
            if let Some(rpm) = self.last_cpu_rpm {
                s.push_str(&format!(" ({} RPM)", rpm));
            }
            parts.push(s);
        }
        if let Some(t) = self.last_gpu_temp {
            parts.push(format!("GPU {}°C", t));
        }
        if let Some(p) = self.last_profile {
            parts.push(profile_label(p).to_string());
        }
        let mut tip = String::from("ChromaStar");
        if !parts.is_empty() {
            tip.push_str(" · ");
            tip.push_str(&parts.join(" · "));
        }
        if tip.chars().count() > 127 {
            tip = tip.chars().take(127).collect();
        }
        tip
    }
}

fn profile_label(p: PowerProfile) -> &'static str {
    match p {
        PowerProfile::Silent => "Silent",
        PowerProfile::PowerSaving => "Power Saving",
        PowerProfile::Balanced => "Balanced",
        PowerProfile::Performance => "Performance",
    }
}

fn request(addr: &str, method: &str, path: &str, body: Option<&str>) -> anyhow::Result<String> {
    let mut stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_millis(1500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(1500)))?;
    let body = body.unwrap_or("");
    let req = if body.is_empty() {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nX-ChromaStar: 1\r\nConnection: close\r\n\r\n",
            method, path, addr
        )
    } else {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nX-ChromaStar: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method,
            path,
            addr,
            body.len(),
            body
        )
    };
    stream.write_all(req.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, resp_body) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
    let code: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    if !(200..300).contains(&code) {
        let err_msg = serde_json::from_str::<serde_json::Value>(resp_body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("HTTP {} on {} {}", code, method, path));
        anyhow::bail!("{}", err_msg);
    }
    Ok(resp_body.to_string())
}

pub fn service_post(addr: &str, path: &str, body: &str) -> anyhow::Result<String> {
    request(addr, "POST", path, Some(body))
}

pub fn service_get(addr: &str, path: &str) -> anyhow::Result<String> {
    request(addr, "GET", path, None)
}

pub fn service_delete(addr: &str, path: &str) -> anyhow::Result<String> {
    request(addr, "DELETE", path, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_to_tray_destroys_window() {
        let mut c = TrayController::new();
        assert_eq!(c.window, WindowLifecycle::DestroyedIdle);
        c.handle_action(TrayAction::OpenWindow);
        assert_eq!(c.window, WindowLifecycle::OpenActive);
        let msg = c.handle_action(TrayAction::CloseToTray);
        assert_eq!(c.window, WindowLifecycle::DestroyedIdle);
        assert!(msg.is_some());
    }

    #[test]
    fn toggle_flips_lifecycle() {
        let mut c = TrayController::new();
        c.handle_action(TrayAction::ToggleWindow);
        assert_eq!(c.window, WindowLifecycle::OpenActive);
        c.handle_action(TrayAction::ToggleWindow);
        assert_eq!(c.window, WindowLifecycle::DestroyedIdle);
    }

    #[test]
    fn tooltip_stays_under_127_chars() {
        let mut c = TrayController::new();
        c.last_cpu_temp = Some(52);
        c.last_cpu_rpm = Some(2400);
        c.last_gpu_temp = Some(46);
        c.last_profile = Some(PowerProfile::Balanced);
        let tip = c.format_tooltip();
        assert_eq!(tip, "ChromaStar · CPU 52°C (2400 RPM) · GPU 46°C · Balanced");
        assert!(tip.chars().count() <= 127);
    }

    #[test]
    fn tooltip_truncates_long_input() {
        let mut c = TrayController::new();
        c.last_cpu_temp = Some(255);
        c.last_profile = Some(PowerProfile::Performance);
        for _ in 0..200 {
            c.last_cpu_rpm = Some(65535);
        }
        assert!(c.format_tooltip().chars().count() <= 127);
    }
}