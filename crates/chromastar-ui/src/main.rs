#![cfg_attr(windows, windows_subsystem = "windows")]

use clap::Parser;

use chromastar_ui::{display, tray_state, win_host};

#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[derive(Parser, Debug)]
#[command(name = "chromastar-ui", about = "ChromaStar tray + Edge WebView2 host")]
struct Cli {
    #[arg(long, default_value = "127.0.0.1:17420")]
    service: String,

    #[arg(long)]
    start_minimized: bool,

    #[arg(long)]
    list_displays: bool,

    #[arg(long)]
    privacy_status: bool,

    #[arg(long)]
    smoke_test: bool,
}

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let wants_cli = std::env::args().skip(1).any(|a| {
            matches!(
                a.as_str(),
                "--list-displays" | "--privacy-status" | "--smoke-test" | "--help" | "-h" | "--version" | "-V"
            )
        });
        if wants_cli {
            attach_parent_console();
        }
    }

    let cli = Cli::parse();

    if cli.list_displays {
        let state = display::list_display_state()?;
        println!("{}", serde_json::to_string_pretty(&state)?);
        return Ok(());
    }

    if cli.privacy_status {
        let status = chromastar_hal::privacy::read_privacy_status();
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }

    if cli.smoke_test {
        let health = tray_state::service_get(&cli.service, "/health")?;
        println!("health: {}", health.trim());
        let mut controller = tray_state::TrayController::new();
        controller.last_cpu_temp = Some(52);
        controller.last_gpu_temp = Some(46);
        controller.last_profile = Some(chromastar_hal::ec::PowerProfile::Balanced);
        println!("tooltip: {}", controller.format_tooltip());
        let state = display::list_display_state()?;
        println!(
            "displays: {} modes, current: {:?}",
            state.modes.len(),
            state.current
        );
        return Ok(());
    }

    win_host::run_tray_host(&cli.service, cli.start_minimized)
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::Parser;

    #[test]
    fn parses_default_flags() {
        let cli = Cli::try_parse_from(["chromastar-ui"]).unwrap();
        assert_eq!(cli.service, "127.0.0.1:17420");
        assert!(!cli.start_minimized);
        assert!(!cli.list_displays);
        assert!(!cli.privacy_status);
        assert!(!cli.smoke_test);
    }

    #[test]
    fn parses_all_flags() {
        let cli = Cli::try_parse_from([
            "chromastar-ui",
            "--service",
            "127.0.0.1:9999",
            "--start-minimized",
            "--list-displays",
        ])
        .unwrap();
        assert_eq!(cli.service, "127.0.0.1:9999");
        assert!(cli.start_minimized);
        assert!(cli.list_displays);
    }
}