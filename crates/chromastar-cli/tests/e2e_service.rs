use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use chromastar_hal::board::{BoardGateStatus, BoardProfile};
use chromastar_hal::ec::ClevoEc;
use chromastar_hal::transport::MockTransport;
use chromastar_svc::engine::ServiceEngine;
use chromastar_svc::http::start_http_server;
use chromastar_svc::state::StateStore;

fn setup() -> (Arc<ServiceEngine<MockTransport>>, chromastar_svc::http::HttpServerHandle) {
    let dir = std::env::temp_dir().join(format!(
        "chromastar-cli-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = StateStore::new(&dir);
    let profile = BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json")).unwrap();
    let ec = ClevoEc::new(MockTransport::new(), profile, BoardGateStatus::Verified);
    let engine = Arc::new(ServiceEngine::new(ec, store));
    let handle = start_http_server(0, Arc::clone(&engine)).unwrap();
    (engine, handle)
}

fn run_cli(addr: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_chromastar-cli"))
        .arg("--service")
        .arg(addr)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn e2e_service_roundtrip() {
    let (engine, mut handle) = setup();
    let addr = handle.addr().to_string();

    let (code, _) = run_cli(&addr, &["health"]);
    assert_eq!(code, 0, "health should exit 0");

    let (code, out) = run_cli(&addr, &["--json", "status"]);
    assert_eq!(code, 0);
    assert!(out.contains("colorful-evol-p15"), "status missing board id: {}", out);

    let (code, out) = run_cli(&addr, &["--json", "telemetry"]);
    assert_eq!(code, 0);
    assert!(out.contains("cpu"), "telemetry missing cpu: {}", out);
    assert!(out.contains("gpu1"), "telemetry missing gpu1: {}", out);

    let (code, _) = run_cli(&addr, &["profile", "performance"]);
    assert_eq!(code, 0, "profile performance should exit 0");

    let (code, _) = run_cli(&addr, &["curve", "default"]);
    assert_eq!(code, 0, "curve default should exit 0");

    let (code, _) = run_cli(&addr, &["snapshot", "save", "gaming"]);
    assert_eq!(code, 0, "snapshot save should exit 0");

    let (code, out) = run_cli(&addr, &["snapshot", "list"]);
    assert_eq!(code, 0, "snapshot list should exit 0");
    assert!(out.contains("gaming"), "snapshot list missing gaming: {}", out);

    let (code, _) = run_cli(&addr, &["snapshot", "apply", "gaming"]);
    assert_eq!(code, 0, "snapshot apply should exit 0");

    let (code, _) = run_cli(&addr, &["power", "suspend"]);
    assert_eq!(code, 0, "power suspend should exit 0");

    let (code, _) = run_cli(&addr, &["power", "resume"]);
    assert_eq!(code, 0, "power resume should exit 0");

    let (code, _) = run_cli(&addr, &["log"]);
    assert_eq!(code, 0, "log should exit 0");

    handle.stop();
    engine.shutdown();
}