use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use chromastar_hal::ec::{FanMode, MuxMode, PowerProfile, RgbEffect};
use chromastar_hal::fan_curve::FanCurve;
use chromastar_hal::transport::AcpiBridgeTransport;

use crate::engine::ServiceEngine;
use crate::state::{AppSettings, CustomPowerProfile};

const CSRF_HEADER: &str = "x-chromastar";
const MAX_REQUEST_BYTES: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct HttpServerHandle {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    joiner: Option<JoinHandle<()>>,
}

impl HttpServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(h) = self.joiner.take() {
            let _ = h.join();
        }
    }
}

impl Drop for HttpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_http_server<T: AcpiBridgeTransport + 'static>(
    port: u16,
    engine: Arc<ServiceEngine<T>>,
) -> std::io::Result<HttpServerHandle> {
    start_http_server_with_web(port, engine, None)
}

pub fn start_http_server_with_web<T: AcpiBridgeTransport + 'static>(
    port: u16,
    engine: Arc<ServiceEngine<T>>,
    web_dir: Option<PathBuf>,
) -> std::io::Result<HttpServerHandle> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&shutdown);
    let joiner = std::thread::Builder::new()
        .name("chromastar-http".into())
        .spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
                        stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
                        let eng = Arc::clone(&engine);
                        let web = web_dir.clone();
                        std::thread::spawn(move || {
                            let _ = handle_connection(stream, &eng, web.as_deref());
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(POLL_INTERVAL);
                    }
                    Err(_) => break,
                }
            }
        })?;
    Ok(HttpServerHandle { addr, shutdown, joiner: Some(joiner) })
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<Request> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            if buf.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed",
                ));
            }
            break buf.len();
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_REQUEST_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request too large",
            ));
        }
        if let Some(pos) = find_head_end(&buf) {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "empty request")
    })?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let path = parts.next().unwrap_or("/").to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim().to_string();
            if k == "content-length" {
                content_length = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
        if body.len() > MAX_REQUEST_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request too large",
            ));
        }
    }
    body.truncate(content_length.min(body.len()));
    Ok(Request { method, path, headers, body })
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

#[derive(serde::Deserialize)]
struct PartialAppSettings {
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    skin: Option<String>,
    #[serde(default)]
    allow_fan_override: Option<bool>,
}

fn err_json(msg: &str) -> String {
    format!(r#"{{"ok":false,"error":"{}"}}"#, msg.replace('"', "'"))
}

fn content_type_for(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

fn serve_static(stream: &mut TcpStream, dir: &Path, method: &str, path: &str) {
    if method != "GET" {
        respond(stream, "405 Method Not Allowed", &err_json("static files are GET only"));
        return;
    }
    if path.contains("..") || path.contains('\\') || path.contains('\0') {
        respond(stream, "400 Bad Request", &err_json("invalid path"));
        return;
    }
    let clean = path.split('?').next().unwrap_or("/");
    let rel = if clean == "/" { "index.html" } else { &clean[1..] };
    let file = dir.join(rel);
    match std::fs::read(&file) {
        Ok(data) => {
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                content_type_for(rel),
                data.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&data);
            let _ = stream.flush();
        }
        Err(_) => respond(stream, "404 Not Found", &err_json("not found")),
    }
}
fn handle_connection<T: AcpiBridgeTransport + 'static>(
    mut stream: TcpStream,
    engine: &Arc<ServiceEngine<T>>,
    web_dir: Option<&Path>,
) -> std::io::Result<()> {
    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };
    if req.method == "GET" && req.path == "/health" {
        respond(&mut stream, "200 OK", r#"{"ok":true,"service":"chromastar-svc"}"#);
        return Ok(());
    }
    if let Some(dir) = web_dir {
        if !req.path.starts_with("/api/") && req.path != "/health" {
            serve_static(&mut stream, dir, &req.method, &req.path);
            return Ok(());
        }
    }
    if !req.path.starts_with("/api/") {
        respond(&mut stream, "404 Not Found", &err_json("not found"));
        return Ok(());
    }
    let csrf = req.header(CSRF_HEADER).unwrap_or("").trim();
    if csrf.is_empty() {
        respond(
            &mut stream,
            "403 Forbidden",
            r#"{"ok":false,"error":"missing required X-ChromaStar CSRF header"}"#,
        );
        return Ok(());
    }
    let body_str = String::from_utf8_lossy(&req.body).into_owned();
    let parsed: serde_json::Value = if body_str.trim().is_empty() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(&body_str).unwrap_or(serde_json::Value::Null)
    };
    let (status, body) = route(engine, &req.method, &req.path, &parsed);
    respond(&mut stream, status, &body);
    Ok(())
}

fn route<T: AcpiBridgeTransport + 'static>(
    engine: &Arc<ServiceEngine<T>>,
    method: &str,
    path: &str,
    body: &serde_json::Value,
) -> (&'static str, String) {
    match (method, path) {
        ("GET", "/api/status") => ("200 OK", json(&engine.status())),
        ("GET", "/api/telemetry") => match engine.telemetry() {
            Ok(t) => ("200 OK", json(&t)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("GET", "/api/state") => ("200 OK", json(&engine.state_snapshot())),
        ("GET", "/api/log") => ("200 OK", json(&engine.action_log())),
        ("GET", "/api/snapshots") => match engine.list_snapshots() {
            Ok(list) => ("200 OK", json(&list)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/profile") => {
            let name = body.get("profile").and_then(|v| v.as_str()).unwrap_or("");
            let profile = match name {
                "silent" => PowerProfile::Silent,
                "powersave" | "powersaving" => PowerProfile::PowerSaving,
                "performance" => PowerProfile::Performance,
                "balanced" => PowerProfile::Balanced,
                _ => {
                    return (
                        "400 Bad Request",
                        err_json("profile must be silent|powersave|powersaving|performance|balanced"),
                    )
                }
            };
            match engine.set_power_profile(profile) {
                Ok(fan_auto) => (
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"profile":"{}","fan_auto_triggered":{}}}"#,
                        name, fan_auto
                    ),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/fan/mode") => {
            let name = body.get("mode").and_then(|v| v.as_str()).unwrap_or("");
            let mode = match name {
                "auto" => FanMode::Auto,
                "max" => FanMode::Max,
                "silent" => FanMode::Silent,
                "maxq" => FanMode::MaxQ,
                "custom" => FanMode::Custom,
                _ => {
                    return (
                        "400 Bad Request",
                        err_json("mode must be auto|max|silent|maxq|custom"),
                    )
                }
            };
            match engine.set_fan_mode(mode) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"mode":"{}"}}"#, name)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/fan/offset") => {
            let offset = match body.get("offset").and_then(|v| v.as_u64()) {
                Some(v) if v <= 255 => v as u8,
                _ => return ("400 Bad Request", err_json("offset must be a u8")),
            };
            match engine.set_fan_offset(offset) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"offset":{}}}"#, offset)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/fan/curve") => {
            let curve: FanCurve = match serde_json::from_value(body.clone()) {
                Ok(c) => c,
                Err(e) => return ("400 Bad Request", err_json(&e.to_string())),
            };
            match engine.apply_fan_curve(curve) {
                Ok(()) => ("200 OK", r#"{"ok":true}"#.into()),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("DELETE", "/api/fan/curve") => match engine.clear_fan_curve() {
            Ok(()) => ("200 OK", r#"{"ok":true}"#.into()),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/fan/auto") => match engine.clear_fan_curve() {
            Ok(()) => ("200 OK", r#"{"ok":true,"mode":"auto"}"#.into()),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/charger") => {
            let enable = body.get("enable").and_then(|v| v.as_bool()).unwrap_or(false);
            let start = body.get("start").and_then(|v| v.as_u64()).unwrap_or(0);
            let stop = body.get("stop").and_then(|v| v.as_u64()).unwrap_or(100);
            if start > 255 || stop > 255 {
                return ("400 Bad Request", err_json("start/stop must be u8"));
            }
            match engine.set_charger(enable, start as u8, stop as u8) {
                Ok(()) => (
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"enable":{},"start":{},"stop":{}}}"#,
                        enable, start, stop
                    ),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/keyboard") => {
            let fn_lock = body.get("fn_lock").and_then(|v| v.as_bool()).unwrap_or(false);
            let win_disable =
                body.get("win_key_disable").and_then(|v| v.as_bool()).unwrap_or(false);
            let win_fn_swap =
                body.get("win_fn_swap").and_then(|v| v.as_bool()).unwrap_or(false);
            match engine.set_keyboard(fn_lock, win_disable, win_fn_swap) {
                Ok(()) => (
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"fn_lock":{},"win_key_disable":{},"win_fn_swap":{}}}"#,
                        fn_lock, win_disable, win_fn_swap
                    ),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/rgb") => {
            if let Some(b) = body.get("brightness").and_then(|v| v.as_u64()) {
                if b > 255 {
                    return ("400 Bad Request", err_json("brightness must be u8"));
                }
                if let Err(e) = engine.set_rgb_brightness(b as u8) {
                    return ("500 Internal Server Error", err_json(&e.to_string()));
                }
            }
            if let Some(name) = body.get("effect").and_then(|v| v.as_str()) {
                let effect = match name {
                    "random" => RgbEffect::Random,
                    "dance" => RgbEffect::Dance,
                    "tempo" => RgbEffect::Tempo,
                    "flash" => RgbEffect::Flash,
                    "wave" => RgbEffect::Wave,
                    "cycle" => RgbEffect::Cycle,
                    "breath" => RgbEffect::Breath,
                    _ => return ("400 Bad Request", err_json("unknown rgb effect")),
                };
                if let Err(e) = engine.set_rgb_effect(effect) {
                    return ("500 Internal Server Error", err_json(&e.to_string()));
                }
            }
            ("200 OK", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/mux") => {
            let name = body.get("mode").and_then(|v| v.as_str()).unwrap_or("");
            let mode = match name {
                "dgpu" => MuxMode::DgpuOnly,
                "mshybrid" => MuxMode::MsHybrid,
                _ => return ("400 Bad Request", err_json("mode must be dgpu|mshybrid")),
            };
            match engine.set_mux_dchu(mode) {
                Ok(()) => (
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"mode":"{}","pending":"{}","reboot_required":true}}"#,
                        name, name
                    ),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/snapshots") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.save_snapshot(name) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"name":"{}"}}"#, name)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/snapshots/apply") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.apply_snapshot(name) {
                Ok(applied) => (
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"name":"{}","applied":{}}}"#,
                        name,
                        json(&applied)
                    ),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/board") => ("200 OK", json(&engine.board_profile())),
        ("GET", "/api/settings") => match engine.settings() {
            Ok(s) => ("200 OK", json(&s)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/settings") => {
            let partial: PartialAppSettings = match serde_json::from_value(body.clone()) {
                Ok(s) => s,
                Err(e) => return ("400 Bad Request", err_json(&e.to_string())),
            };
            let current = match engine.settings() {
                Ok(s) => s,
                Err(e) => return ("500 Internal Server Error", err_json(&e.to_string())),
            };
            let merged = AppSettings {
                port: partial.port.unwrap_or(current.port),
                theme: partial.theme.unwrap_or(current.theme),
                skin: partial.skin.unwrap_or(current.skin),
                allow_fan_override: partial.allow_fan_override.unwrap_or(current.allow_fan_override),
            };
            match engine.update_settings(merged) {
                Ok(()) => ("200 OK", r#"{"ok":true}"#.into()),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("DELETE", "/api/snapshots") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.delete_snapshot(name) {
                Ok(list) => (
                    "200 OK",
                    format!(r#"{{"ok":true,"snapshots":{}}}"#, json(&list)),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/gpu") => ("200 OK", json(&engine.gpu_telemetry())),
        ("GET", "/api/fancurves") => match engine.list_curves() {
            Ok(list) => ("200 OK", json(&list)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/fancurves") => {
            let curve: FanCurve = match serde_json::from_value(body.clone()) {
                Ok(c) => c,
                Err(e) => return ("400 Bad Request", err_json(&e.to_string())),
            };
            match engine.save_curve(curve) {
                Ok(list) => ("200 OK", format!(r#"{{"ok":true,"curves":{}}}"#, json(&list))),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/fancurves/load") | ("POST", "/api/fancurves/load") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.load_curve(name) {
                Ok(curve) => (
                    "200 OK",
                    format!(r#"{{"ok":true,"curve":{}}}"#, json(&curve)),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/profiles/custom") => match engine.list_custom_profiles() {
            Ok(list) => ("200 OK", json(&list)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/profiles/custom") => {
            let profile: CustomPowerProfile = match serde_json::from_value(body.clone()) {
                Ok(p) => p,
                Err(e) => return ("400 Bad Request", err_json(&e.to_string())),
            };
            match engine.save_custom_profile(profile) {
                Ok(list) => ("200 OK", json(&list)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("DELETE", "/api/profiles/custom") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.delete_custom_profile(name) {
                Ok(list) => ("200 OK", json(&list)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/profiles/custom/apply") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() {
                return ("400 Bad Request", err_json("name required"));
            }
            match engine.apply_custom_profile(name) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"name":"{}"}}"#, name)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/power/turbo") => {
            let ac = body.get("ac").and_then(|v| v.as_bool()).unwrap_or(false);
            let mode = match body.get("mode").and_then(|v| v.as_u64()) {
                Some(v) => v as u32,
                None => return ("400 Bad Request", err_json("mode must be u32")),
            };
            match engine.set_turbo_boost(ac, mode) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"ac":{},"mode":{}}}"#, ac, mode)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/power/epp") => {
            let ac = body.get("ac").and_then(|v| v.as_bool()).unwrap_or(false);
            let percent = match body.get("percent").and_then(|v| v.as_u64()) {
                Some(v) => v as u32,
                None => return ("400 Bad Request", err_json("percent must be u32")),
            };
            match engine.set_epp(ac, percent) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"ac":{},"percent":{}}}"#, ac, percent)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/rgb/color") => {
            let r = body.get("r").and_then(|v| v.as_u64()).unwrap_or(255) as u8;
            let g = body.get("g").and_then(|v| v.as_u64()).unwrap_or(255) as u8;
            let b = body.get("b").and_then(|v| v.as_u64()).unwrap_or(255) as u8;
            match engine.set_rgb_color(r, g, b) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"r":{},"g":{},"b":{}}}"#, r, g, b)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/keyboard/sleep") => {
            let seconds = match body.get("seconds").and_then(|v| v.as_u64()) {
                Some(v) if v <= 255 => v as u8,
                _ => return ("400 Bad Request", err_json("seconds must be a u8")),
            };
            match engine.set_kb_sleep_timer(seconds) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"seconds":{}}}"#, seconds)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/fan/antidust") => {
            let enable = body.get("enable").and_then(|v| v.as_bool()).unwrap_or(false);
            match engine.set_anti_dust(enable) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"enable":{}}}"#, enable)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/mux/status") => ("200 OK", json(&engine.mux_nvram_status())),
        ("GET", "/api/privacy") => ("200 OK", json(&engine.privacy_status())),
        ("POST", "/api/privacy/webcam") => {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return ("400 Bad Request", err_json("enabled must be a bool"));
            };
            match engine.set_webcam_enabled(enabled) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"enabled":{}}}"#, enabled)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/privacy/mic") => {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return ("400 Bad Request", err_json("enabled must be a bool"));
            };
            match engine.set_mic_enabled(enabled) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"enabled":{}}}"#, enabled)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/mux/nvram") => {
            let name = body.get("mode").and_then(|v| v.as_str()).unwrap_or("");
            let mode = match name {
                "dgpu" => MuxMode::DgpuOnly,
                "mshybrid" => MuxMode::MsHybrid,
                _ => return ("400 Bad Request", err_json("mode must be dgpu|mshybrid")),
            };
            match engine.set_mux_nvram(mode) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"mode":"{}"}}"#, name)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/power/suspend") => {
            engine.suspend();
            ("200 OK", r#"{"ok":true,"action":"suspend"}"#.into())
        }
        ("POST", "/api/power/resume") => {
            engine.resume();
            ("200 OK", r#"{"ok":true,"action":"resume"}"#.into())
        }
        _ => ("404 Not Found", err_json("not found")),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StateStore;
    use chromastar_hal::board::{BoardGateStatus, BoardProfile};
    use chromastar_hal::ec::ClevoEc;
    use chromastar_hal::transport::MockTransport;
    use std::io::BufRead;
    use std::net::TcpStream;
    use std::path::Path;

    fn engine(tag: &str) -> Arc<ServiceEngine<MockTransport>> {
        let dir = std::env::temp_dir().join(format!(
            "chromastar-svc-http-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = StateStore::new(&dir);
        let profile =
            BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json")).unwrap();
        let ec = ClevoEc::new(MockTransport::new(), profile, BoardGateStatus::Verified);
        Arc::new(ServiceEngine::new(ec, store))
    }

    fn request(addr: SocketAddr, raw: &str) -> (String, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut reader = std::io::BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length: ") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            std::io::Read::read_exact(&mut reader, &mut body).unwrap();
        }
        (
            status.trim_end().to_string(),
            String::from_utf8_lossy(&body).into_owned(),
        )
    }

    fn get(addr: SocketAddr, path: &str, csrf: bool) -> (String, String) {
        let header = if csrf { "X-ChromaStar: 1\r\n" } else { "" };
        request(
            addr,
            &format!("GET {} HTTP/1.1\r\nHost: localhost\r\n{}Connection: close\r\n\r\n", path, header),
        )
    }

    fn post(addr: SocketAddr, path: &str, body: &str, csrf: bool) -> (String, String) {
        let header = if csrf { "X-ChromaStar: 1\r\n" } else { "" };
        request(
            addr,
            &format!(
                "POST {} HTTP/1.1\r\nHost: localhost\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                path,
                header,
                body.len(),
                body
            ),
        )
    }

    fn delete(addr: SocketAddr, path: &str, body: &str, csrf: bool) -> (String, String) {
        let header = if csrf { "X-ChromaStar: 1\r\n" } else { "" };
        request(
            addr,
            &format!(
                "DELETE {} HTTP/1.1\r\nHost: localhost\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                path,
                header,
                body.len(),
                body
            ),
        )
    }

    #[test]
    fn health_needs_no_csrf_and_api_routes_do() {
        let eng = engine("health");
        let mut handle = start_http_server(0, Arc::clone(&eng)).unwrap();
        let addr = handle.addr();

        let (status, body) = get(addr, "/health", false);
        assert!(status.starts_with("HTTP/1.1 200"));
        assert_eq!(body, r#"{"ok":true,"service":"chromastar-svc"}"#);

        let (status, body) = get(addr, "/api/status", false);
        assert!(status.starts_with("HTTP/1.1 403"));
        assert!(body.contains("missing required X-ChromaStar CSRF header"));

        let (status, _) = post(addr, "/api/profile", r#"{"profile":"performance"}"#, false);
        assert!(status.starts_with("HTTP/1.1 403"));

        handle.stop();
    }

    #[test]
    fn api_routes_work_with_csrf_header() {
        let eng = engine("routes");
        let mut handle = start_http_server(0, Arc::clone(&eng)).unwrap();
        let addr = handle.addr();

        let (status, body) = get(addr, "/api/telemetry", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/profile", r#"{"profile":"performance"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains(r#""fan_auto_triggered":true"#), "{}", body);

        let (status, body) =
            post(addr, "/api/charger", r#"{"enable":true,"start":40,"stop":80}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/power/suspend", "", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/power/resume", "", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/snapshots", r#"{"name":"snap1"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/snapshots/apply", r#"{"name":"snap1"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(addr, "/api/settings", r#"{"skin":"chromastar"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        let (_status, body) = get(addr, "/api/settings", true);
        assert!(body.contains(r#""skin":"chromastar""#), "{}", body);

        let (status, body) = delete(addr, "/api/snapshots", r#"{"name":"snap1"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains(r#""ok":true"#), "{}", body);
        let (status, body) = get(addr, "/api/snapshots", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert_eq!(body, "[]", "{}", body);

        let (status, body) = get(addr, "/api/log", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.starts_with('['));

        handle.stop();
    }

    #[test]
    fn phase4_endpoints_and_static_web() {
        let eng = engine("phase4");
        let web = std::env::temp_dir().join(format!(
            "chromastar-svc-web-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), b"<html>hi</html>").unwrap();
        let mut handle = start_http_server_with_web(0, Arc::clone(&eng), Some(web.clone())).unwrap();
        let addr = handle.addr();

        let (status, body) = get(addr, "/api/board", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains(r#""id":"colorful-evol-p15""#), "{}", body);

        let (status, body) = get(addr, "/api/gpu", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = get(addr, "/api/mux/status", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains(r#""dchu_supported":true"#), "{}", body);

        let (status, body) = get(addr, "/api/privacy", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains(r#""webcam_available""#), "{}", body);
        assert!(body.contains(r#""mic_available""#), "{}", body);

        let (status, body) = get(addr, "/api/settings", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        let (status, body) =
            post(addr, "/api/settings", r#"{"port":17420,"theme":"light","allow_fan_override":true}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        let (_status, body) = get(addr, "/api/settings", true);
        assert!(body.contains(r#""theme":"light""#), "{}", body);

        let (status, body) = post(addr, "/api/rgb/color", r#"{"r":1,"g":2,"b":3}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = post(
            addr,
            "/api/profiles/custom",
            r#"{"name":"gaming","ec_profile":"Performance","turbo_mode":null,"epp":null,"fan_mode":null}"#,
            true,
        );
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        let (status, body) = get(addr, "/api/profiles/custom", true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert!(body.contains("gaming"), "{}", body);
        let (status, body) = delete(addr, "/api/profiles/custom", r#"{"name":"gaming"}"#, true);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);

        let (status, body) = get(addr, "/", false);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert_eq!(body, "<html>hi</html>");

        let (status, body) = get(addr, "/?ui=127.0.0.1:17421", false);
        assert!(status.starts_with("HTTP/1.1 200"), "{}", body);
        assert_eq!(body, "<html>hi</html>");

        let (status, body) = get(addr, "/../secret", false);
        assert!(status.starts_with("HTTP/1.1 400"), "{}", body);

        handle.stop();
        let _ = std::fs::remove_dir_all(&web);
    }
}