use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::Parser;

use chromastar_hal::board::{BoardGateStatus, BoardProfile};
use chromastar_hal::ec::ClevoEc;
use chromastar_hal::transport::{AcpiBridgeTransport, MockTransport};

use chromastar_svc::engine::ServiceEngine;
use chromastar_svc::http::{start_http_server_with_web, HttpServerHandle};
use chromastar_svc::state::{default_data_dir, StateStore};
use chromastar_svc::win_service::{register_power_callbacks, run_windows_service};

#[cfg(windows)]
static CONSOLE_SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
mod console_ctrl {
    use super::CONSOLE_SHUTDOWN;
    use std::sync::atomic::Ordering;

    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    const CTRL_CLOSE_EVENT: u32 = 2;
    const CTRL_SHUTDOWN_EVENT: u32 = 6;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> i32 {
        match ctrl_type {
            CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT => {
                CONSOLE_SHUTDOWN.store(true, Ordering::SeqCst);
                1
            }
            _ => 0,
        }
    }

    pub fn install() {
        CONSOLE_SHUTDOWN.store(false, Ordering::SeqCst);
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 1);
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "chromastar-svc", about = "ChromaStar EC service")]
struct Cli {
    /// Run in foreground console mode instead of as a Windows Service.
    #[arg(long)]
    console: bool,

    /// Use MockTransport instead of the real Windows ACPI bridge transport.
    #[arg(long)]
    mock: bool,

    /// HTTP listen port.
    #[arg(long, default_value_t = 17420)]
    port: u16,

    /// Board profile JSON path.
    #[arg(long, default_value = "boards/evol-p15.json")]
    board: PathBuf,

    /// Data directory for state.json and snapshots.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Skip boot-time state.json replay.
    #[arg(long)]
    no_replay: bool,

    /// Auto-exit after N seconds (smoke tests, System Checker).
    #[arg(long)]
    run_seconds: Option<u64>,

    /// Directory to serve static web files from.
    #[arg(long)]
    web_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.console || !cfg!(windows) {
        run_console(cli)
    } else {
        run_as_service(cli)
    }
}

fn run_as_service(cli: Cli) -> anyhow::Result<()> {
    run_windows_service(Box::new(move |shutdown, _suspend, _resume| {
        if let Err(e) = run_console_inner(cli, Some(shutdown)) {
            eprintln!("chromastar-svc service run failed: {e}");
        }
    }))
}

fn run_console(cli: Cli) -> anyhow::Result<()> {
    run_console_inner(cli, None)
}

fn run_console_inner(cli: Cli, service_shutdown: Option<Arc<AtomicBool>>) -> anyhow::Result<()> {
    let profile = BoardProfile::load_from_path(&cli.board)
        .with_context(|| format!("failed to load board profile {}", cli.board.display()))?;

    let (transport, gate): (Box<dyn AcpiBridgeTransport>, BoardGateStatus) = if cli.mock {
        (Box::new(MockTransport::default()), BoardGateStatus::Verified)
    } else {
        #[cfg(windows)]
        {
            let smbios = chromastar_hal::sys_win::read_windows_smbios()?;
            let gate = profile.gate_status(&smbios);
            let t = chromastar_hal::transport::WindowsAcpiBridgeTransport::open()?;
            (Box::new(t), gate)
        }
        #[cfg(not(windows))]
        {
            anyhow::bail!(
                "SMBIOS gate requires Windows; run on Windows or pass --mock for local testing"
            );
        }
    };

    let data_dir = cli.data_dir.clone().unwrap_or_else(default_data_dir);
    let store = StateStore::new(data_dir);
    let ec = ClevoEc::new(transport, profile, gate.clone());
    let engine = Arc::new(ServiceEngine::new(ec, store));

    if service_shutdown.is_some() {
        let eng_s = Arc::clone(&engine);
        let eng_r = Arc::clone(&engine);
        register_power_callbacks(
            Box::new(move || eng_s.suspend()),
            Box::new(move || eng_r.resume()),
        );
    } else {
        #[cfg(windows)]
        console_ctrl::install();
    }

    if !cli.no_replay {
        for note in engine.replay_persisted_state() {
            println!("replay: {note}");
        }
    }

    let worker = ServiceEngine::start_fan_worker(Arc::clone(&engine));
    let mut http: HttpServerHandle =
        start_http_server_with_web(cli.port, Arc::clone(&engine), cli.web_dir.clone())
            .context("failed to bind HTTP port")?;

    println!(
        "chromastar-svc listening on http://127.0.0.1:{} | board={} | gate={:?}",
        http.addr().port(),
        engine.status().board_id,
        gate
    );

    let deadline = cli.run_seconds.map(|s| Instant::now() + Duration::from_secs(s));
    loop {
        if let Some(d) = deadline {
            if Instant::now() >= d {
                break;
            }
        }
        if let Some(flag) = &service_shutdown {
            if flag.load(Ordering::SeqCst) {
                break;
            }
        }
        #[cfg(windows)]
        if service_shutdown.is_none() && CONSOLE_SHUTDOWN.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    http.stop();
    engine.shutdown();
    let _ = worker.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chromastar_svc::win_service::SERVICE_NAME;
    use clap::Parser;

    #[test]
    fn cli_parses_flags() {
        let cli = Cli::try_parse_from([
            "chromastar-svc",
            "--console",
            "--mock",
            "--port",
            "18080",
            "--run-seconds",
            "1",
        ])
        .unwrap();
        assert!(cli.console);
        assert!(cli.mock);
        assert_eq!(cli.port, 18080);
        assert_eq!(cli.run_seconds, Some(1));
        assert_eq!(cli.board, PathBuf::from("boards/evol-p15.json"));
        assert!(cli.data_dir.is_none());
        assert!(!cli.no_replay);
    }

    #[test]
    fn cli_defaults() {
        let cli = Cli::try_parse_from(["chromastar-svc"]).unwrap();
        assert!(!cli.console);
        assert!(!cli.mock);
        assert_eq!(cli.port, 17420);
        assert_eq!(cli.board, PathBuf::from("boards/evol-p15.json"));
        assert!(cli.run_seconds.is_none());
    }

    #[test]
    fn service_name_is_exported() {
        assert_eq!(SERVICE_NAME, "ChromaStarSvc");
    }
}