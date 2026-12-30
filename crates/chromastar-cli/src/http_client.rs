use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anyhow::{bail, Context, Result};

const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub struct ServiceClient {
    host_port: String,
}

impl ServiceClient {
    pub fn new(addr: &str) -> Self {
        let host_port = addr
            .trim()
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .to_string();
        Self { host_port }
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        send_csrf: bool,
    ) -> Result<(u16, String)> {
        let mut stream = TcpStream::connect(&self.host_port)
            .with_context(|| format!("connecting to chromastar-svc at {}", self.host_port))?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;

        let mut req = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            method, path, self.host_port
        );
        if send_csrf {
            req.push_str("X-ChromaStar: 1\r\n");
        }
        match body {
            Some(b) => {
                req.push_str("Content-Type: application/json\r\n");
                req.push_str(&format!("Content-Length: {}\r\n\r\n", b.len()));
                req.push_str(b);
            }
            None => req.push_str("\r\n"),
        }
        stream
            .write_all(req.as_bytes())
            .context("writing request to chromastar-svc")?;
        stream.flush()?;

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .context("reading response from chromastar-svc")?;

        let head_end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + 4)
            .ok_or_else(|| anyhow::anyhow!("malformed HTTP response (no header terminator)"))?;
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let status_line = head
            .lines()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty HTTP response"))?;
        let code: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("bad status line: {}", status_line))?;
        let body = String::from_utf8_lossy(&raw[head_end..]).into_owned();
        Ok((code, body))
    }

    fn expect_2xx(&self, method: &str, path: &str, body: Option<&str>) -> Result<String> {
        let (code, body) = self.request(method, path, body, true)?;
        if !(200..300).contains(&code) {
            bail!("{} {} failed: HTTP {} {}", method, path, code, body);
        }
        Ok(body)
    }

    pub fn get(&self, path: &str) -> Result<String> {
        self.expect_2xx("GET", path, None)
    }

    pub fn post_json(&self, path: &str, value: &serde_json::Value) -> Result<String> {
        let body = serde_json::to_string(value)?;
        self.expect_2xx("POST", path, Some(&body))
    }

    pub fn delete(&self, path: &str) -> Result<String> {
        self.expect_2xx("DELETE", path, None)
    }
}