//! Local HTTP bridge running inside the interactive user-session `chromastar-ui`
//! process. Exposes Display (refresh rate + DPI scaling) and user-session Privacy
//! (Core Audio mic mute + webcam ConsentStore) endpoints to the web UI with
//! `X-ChromaStar` CSRF protection and CORS headers for `http://127.0.0.1:17420`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::display;

const CSRF_HEADER: &str = "x-chromastar";
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

pub struct UiBridgeHandle {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    joiner: Option<JoinHandle<()>>,
}

impl UiBridgeHandle {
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

impl Drop for UiBridgeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_ui_bridge(preferred_port: u16) -> std::io::Result<UiBridgeHandle> {
    let listener = TcpListener::bind(("127.0.0.1", preferred_port))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&shutdown);
    let joiner = std::thread::Builder::new()
        .name("chromastar-ui-bridge".into())
        .spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
                        stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
                        std::thread::spawn(move || {
                            let _ = handle_connection(stream);
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(POLL_INTERVAL);
                    }
                    Err(_) => break,
                }
            }
        })?;
    Ok(UiBridgeHandle {
        addr,
        shutdown,
        joiner: Some(joiner),
    })
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Content-Type, X-ChromaStar\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn err_json(msg: &str) -> String {
    format!(r#"{{"ok":false,"error":"{}"}}"#, msg.replace('"', "'"))
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

fn handle_connection(mut stream: TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let head_end = loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(());
            }
            break buf.len();
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_REQUEST_BYTES {
            return Ok(());
        }
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let Some(request_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let path = parts.next().unwrap_or("/").split('?').next().unwrap_or("/");
    let mut content_length = 0usize;
    let mut csrf = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vt = v.trim();
            if kl == "content-length" {
                content_length = vt.parse().unwrap_or(0);
            } else if kl == CSRF_HEADER {
                csrf = vt.to_string();
            }
        }
    }
    if method == "OPTIONS" {
        respond(&mut stream, "204 No Content", "");
        return Ok(());
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
        if body.len() > MAX_REQUEST_BYTES {
            return Ok(());
        }
    }
    body.truncate(content_length.min(body.len()));

    if method == "GET" && path == "/api/ui/health" {
        respond(&mut stream, "200 OK", r#"{"ok":true,"role":"chromastar-ui"}"#);
        return Ok(());
    }
    if !path.starts_with("/api/ui/") {
        respond(&mut stream, "404 Not Found", &err_json("not found"));
        return Ok(());
    }
    if csrf.trim().is_empty() {
        respond(
            &mut stream,
            "403 Forbidden",
            r#"{"ok":false,"error":"missing required X-ChromaStar CSRF header"}"#,
        );
        return Ok(());
    }
    let body_str = String::from_utf8_lossy(&body);
    let parsed: serde_json::Value = if body_str.trim().is_empty() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(&body_str).unwrap_or(serde_json::Value::Null)
    };

    let (status, resp_body) = route(&method, path, &parsed);
    respond(&mut stream, status, &resp_body);
    Ok(())
}

fn route(method: &str, path: &str, body: &serde_json::Value) -> (&'static str, String) {
    match (method, path) {
        ("GET", "/api/ui/display") => match display::list_display_state() {
            Ok(s) => ("200 OK", json(&s)),
            Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
        },
        ("POST", "/api/ui/display/mode") => {
            let Some(hz) = body.get("refresh_hz").and_then(|v| v.as_u64()).map(|v| v as u32) else {
                return ("400 Bad Request", err_json("refresh_hz must be a u32"));
            };
            let current = display::list_display_state().ok().and_then(|s| s.current);
            let width = body
                .get("width")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .or_else(|| current.as_ref().map(|c| c.width));
            let height = body
                .get("height")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .or_else(|| current.as_ref().map(|c| c.height));
            let (Some(w), Some(h)) = (width, height) else {
                return ("400 Bad Request", err_json("unable to determine display resolution"));
            };
            match display::apply_display_mode(w, h, hz) {
                Ok(()) => (
                    "200 OK",
                    format!(r#"{{"ok":true,"width":{},"height":{},"refresh_hz":{}}}"#, w, h, hz),
                ),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/ui/display/dpi") => {
            let Some(dpi) = body.get("dpi_percent").and_then(|v| v.as_u64()).map(|v| v as u32)
            else {
                return ("400 Bad Request", err_json("dpi_percent must be a u32"));
            };
            match display::apply_dpi_scale(dpi) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"dpi_percent":{}}}"#, dpi)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("GET", "/api/ui/privacy") => ("200 OK", json(&chromastar_hal::privacy::read_privacy_status())),
        ("POST", "/api/ui/privacy/mic") => {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return ("400 Bad Request", err_json("enabled must be a bool"));
            };
            match chromastar_hal::privacy::set_mic_enabled(enabled) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"enabled":{}}}"#, enabled)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        ("POST", "/api/ui/privacy/webcam") => {
            let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) else {
                return ("400 Bad Request", err_json("enabled must be a bool"));
            };
            match chromastar_hal::privacy::set_webcam_enabled(enabled) {
                Ok(()) => ("200 OK", format!(r#"{{"ok":true,"enabled":{}}}"#, enabled)),
                Err(e) => ("500 Internal Server Error", err_json(&e.to_string())),
            }
        }
        _ => ("404 Not Found", err_json("not found")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(addr: SocketAddr, raw: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn bridge_health_cors_csrf_and_reads() {
        let mut h = start_ui_bridge(0).unwrap();
        let addr = h.addr();

        let health = send(addr, "GET /api/ui/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        assert!(health.starts_with("HTTP/1.1 200"));
        assert!(health.contains(r#""role":"chromastar-ui""#));

        let opt = send(addr, "OPTIONS /api/ui/display HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        assert!(opt.starts_with("HTTP/1.1 204"));
        assert!(opt.contains("Access-Control-Allow-Headers: Content-Type, X-ChromaStar"));

        let unauth = send(addr, "GET /api/ui/display HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        assert!(unauth.starts_with("HTTP/1.1 403"));

        let disp = send(addr, "GET /api/ui/display HTTP/1.1\r\nHost: localhost\r\nX-ChromaStar: 1\r\nConnection: close\r\n\r\n");
        assert!(disp.starts_with("HTTP/1.1 200"));
        assert!(disp.contains(r#""modes""#));

        let priv_resp = send(addr, "GET /api/ui/privacy HTTP/1.1\r\nHost: localhost\r\nX-ChromaStar: 1\r\nConnection: close\r\n\r\n");
        assert!(priv_resp.starts_with("HTTP/1.1 200"));
        assert!(priv_resp.contains(r#""webcam_available""#));

        h.stop();
    }
}
