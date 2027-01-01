use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use chromastar_hal::board::{BoardGateStatus, BoardProfile, SmbiosInfo};
use chromastar_hal::ec::{ClevoEc, FanMode, PowerProfile, RgbEffect};
use chromastar_hal::transport::{AcpiBridgeTransport, MockTransport};

mod http_client;

#[derive(Parser)]
#[command(name = "chromastar-cli", about = "ChromaStar control for Colorful/Clevo DCHU laptops")]
struct Cli {
    /// Path to the board profile JSON.
    #[arg(long, global = true, default_value = "boards/evol-p15.json")]
    board: PathBuf,

    /// Use the in-memory mock transport instead of the real EC.
    #[arg(long, global = true)]
    mock: bool,

    /// Machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,

    /// Address of the chromastar-svc HTTP service.
    #[arg(long, global = true, default_value = "127.0.0.1:17420")]
    service: String,

    /// Talk to the EC directly instead of going through chromastar-svc.
    #[arg(long, global = true)]
    direct: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print board profile metadata and gate status.
    BoardInfo,
    /// Read EC telemetry (0x0C).
    Telemetry,
    /// Set the power profile (0x79 sub 0x19).
    Profile {
        profile: PowerProfileArg,
    },
    /// Fan control: mode or speed offset.
    Fan {
        #[command(subcommand)]
        action: FanAction,
    },
    /// Configure FlexiCharger (0x04 sub 0x1F).
    Charger {
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        enable: bool,
        #[arg(long, default_value_t = 60)]
        start: u8,
        #[arg(long, default_value_t = 80)]
        stop: u8,
    },
    /// Configure keyboard settings (0x04 sub 0x19 + AppSettings).
    Keyboard {
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        fn_lock: bool,
        #[arg(long, default_value_t = false)]
        win_disable: bool,
        #[arg(long, default_value_t = false)]
        win_fn_swap: bool,
    },
    /// Configure keyboard backlight sleep timer in seconds (0 = never).
    KeyboardSleep { seconds: u8 },
    /// Keyboard RGB brightness, color, or effect (0x67).
    Rgb {
        #[command(subcommand)]
        action: RgbAction,
    },
    /// GPU MUX switch status or mode (DCHU 0x04 sub 0x16; reboot required).
    Mux {
        #[command(subcommand)]
        action: MuxAction,
    },
    /// Webcam and microphone privacy controls.
    Privacy {
        #[command(subcommand)]
        action: PrivacyAction,
    },
    /// Enable or disable fan anti-dust mode (0x79 sub 0x29).
    Antidust {
        #[arg(action = clap::ArgAction::Set)]
        enable: bool,
    },
    /// Set Windows CPU Turbo Boost Mode (powrprof.dll).
    Turbo {
        mode: u32,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        ac: bool,
    },
    /// Set Windows Energy Performance Preference 0..100 (powrprof.dll).
    Epp {
        percent: u32,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        ac: bool,
    },
    /// Query service health (GET /health).
    Health,
    /// Query service status (GET /api/status).
    Status,
    /// Show the service action log (GET /api/log).
    Log,
    /// Manage the fan curve via the service.
    Curve {
        #[command(subcommand)]
        action: CurveAction,
    },
    /// Manage fan curve snapshots via the service.
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },
    /// Suspend or resume the service control loop.
    Power {
        #[command(subcommand)]
        action: PowerAction,
    },
}

#[derive(Subcommand)]
enum CurveAction {
    /// Apply the default balanced curve.
    Default,
    /// Clear the active curve.
    Clear,
}

#[derive(Subcommand)]
enum SnapshotAction {
    /// List saved snapshots.
    List,
    /// Save the current state under a name.
    Save { name: String },
    /// Apply a saved snapshot.
    Apply { name: String },
}

#[derive(Subcommand)]
enum PowerAction {
    /// Suspend the service control loop.
    Suspend,
    /// Resume the service control loop.
    Resume,
}

#[derive(Subcommand)]
enum FanAction {
    Auto,
    Max,
    Silent,
    Maxq,
    Offset { n: u8 },
}

#[derive(Subcommand)]
enum RgbAction {
    Brightness { value: u8 },
    Color { r: u8, g: u8, b: u8 },
    Effect { effect: RgbEffectArg },
}

#[derive(Subcommand)]
enum MuxAction {
    Status,
    Dgpu,
    Mshybrid,
}

#[derive(Subcommand)]
enum PrivacyAction {
    Status,
    Webcam {
        #[arg(action = clap::ArgAction::Set)]
        enable: bool,
    },
    Mic {
        #[arg(action = clap::ArgAction::Set)]
        enable: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum PowerProfileArg {
    Silent,
    Powersave,
    Performance,
    Balanced,
}

impl From<PowerProfileArg> for PowerProfile {
    fn from(a: PowerProfileArg) -> Self {
        match a {
            PowerProfileArg::Silent => PowerProfile::Silent,
            PowerProfileArg::Powersave => PowerProfile::PowerSaving,
            PowerProfileArg::Performance => PowerProfile::Performance,
            PowerProfileArg::Balanced => PowerProfile::Balanced,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum RgbEffectArg {
    Random,
    Dance,
    Tempo,
    Flash,
    Wave,
    Cycle,
    Breath,
}

impl From<RgbEffectArg> for RgbEffect {
    fn from(a: RgbEffectArg) -> Self {
        match a {
            RgbEffectArg::Random => RgbEffect::Random,
            RgbEffectArg::Dance => RgbEffect::Dance,
            RgbEffectArg::Tempo => RgbEffect::Tempo,
            RgbEffectArg::Flash => RgbEffect::Flash,
            RgbEffectArg::Wave => RgbEffect::Wave,
            RgbEffectArg::Cycle => RgbEffect::Cycle,
            RgbEffectArg::Breath => RgbEffect::Breath,
        }
    }
}

fn open_transport(mock: bool) -> Result<Box<dyn AcpiBridgeTransport>> {
    if mock {
        return Ok(Box::new(MockTransport::new()));
    }
    #[cfg(windows)]
    {
        use chromastar_hal::transport::WindowsAcpiBridgeTransport;
        Ok(Box::new(WindowsAcpiBridgeTransport::open()?))
    }
    #[cfg(not(windows))]
    {
        bail!("no EC transport on this platform: run on Windows or pass --mock")
    }
}

fn gate_for(profile: &BoardProfile, mock: bool) -> BoardGateStatus {
    if mock {
        // Mock mode bypasses the SMBIOS gate so the CLI is usable anywhere.
        return BoardGateStatus::Verified;
    }
    #[cfg(windows)]
    let info = chromastar_hal::sys_win::read_windows_smbios().unwrap_or_default();
    #[cfg(not(windows))]
    let info = SmbiosInfo::default();
    profile.gate_status(&info)
}

fn run_service(cli: &Cli) -> Result<()> {
    let client = http_client::ServiceClient::new(&cli.service);
    match &cli.command {
        Command::Health => {
            let body = client.request("GET", "/health", None, false).map(|(_, b)| b)?;
            println!("{}", body);
        }
        Command::Status => {
            let body = client.get("/api/status")?;
            println!("{}", body);
        }
        Command::Log => {
            let body = client.get("/api/log")?;
            println!("{}", body);
        }
        Command::Curve { action } => match action {
            CurveAction::Default => {
                let curve = chromastar_hal::fan_curve::FanCurve::default_balanced();
                let value = serde_json::to_value(&curve)?;
                let body = client.post_json("/api/fan/curve", &value)?;
                println!("{}", body);
            }
            CurveAction::Clear => {
                let body = client.delete("/api/fan/curve")?;
                println!("{}", body);
            }
        },
        Command::Snapshot { action } => match action {
            SnapshotAction::List => {
                let body = client.get("/api/snapshots")?;
                println!("{}", body);
            }
            SnapshotAction::Save { name } => {
                let body = client.post_json("/api/snapshots", &serde_json::json!({ "name": name }))?;
                println!("{}", body);
            }
            SnapshotAction::Apply { name } => {
                let body =
                    client.post_json("/api/snapshots/apply", &serde_json::json!({ "name": name }))?;
                println!("{}", body);
            }
        },
        Command::Power { action } => {
            let path = match action {
                PowerAction::Suspend => "/api/power/suspend",
                PowerAction::Resume => "/api/power/resume",
            };
            let body = client.post_json(path, &serde_json::json!({}))?;
            println!("{}", body);
        }
        Command::Telemetry => {
            let body = client.get("/api/telemetry")?;
            println!("{}", body);
        }
        Command::Profile { profile } => {
            let name = match profile {
                PowerProfileArg::Silent => "silent",
                PowerProfileArg::Powersave => "powersave",
                PowerProfileArg::Performance => "performance",
                PowerProfileArg::Balanced => "balanced",
            };
            let body = client.post_json("/api/profile", &serde_json::json!({ "profile": name }))?;
            println!("{}", body);
        }
        Command::Fan { action } => {
            let body = match action {
                FanAction::Auto => client.post_json("/api/fan/mode", &serde_json::json!({ "mode": "auto" }))?,
                FanAction::Max => client.post_json("/api/fan/mode", &serde_json::json!({ "mode": "max" }))?,
                FanAction::Silent => client.post_json("/api/fan/mode", &serde_json::json!({ "mode": "silent" }))?,
                FanAction::Maxq => client.post_json("/api/fan/mode", &serde_json::json!({ "mode": "maxq" }))?,
                FanAction::Offset { n } => {
                    client.post_json("/api/fan/offset", &serde_json::json!({ "offset": n }))?
                }
            };
            println!("{}", body);
        }
        Command::Charger { enable, start, stop } => {
            let body = client.post_json(
                "/api/charger",
                &serde_json::json!({ "enable": enable, "start": start, "stop": stop }),
            )?;
            println!("{}", body);
        }
        Command::Keyboard { fn_lock, win_disable, win_fn_swap } => {
            let body = client.post_json(
                "/api/keyboard",
                &serde_json::json!({
                    "fn_lock": fn_lock,
                    "win_key_disable": win_disable,
                    "win_fn_swap": win_fn_swap,
                }),
            )?;
            println!("{}", body);
        }
        Command::KeyboardSleep { seconds } => {
            let body = client.post_json(
                "/api/keyboard/sleep",
                &serde_json::json!({ "seconds": seconds }),
            )?;
            println!("{}", body);
        }
        Command::Rgb { action } => {
            let body = match action {
                RgbAction::Brightness { value } => {
                    client.post_json("/api/rgb", &serde_json::json!({ "brightness": value }))?
                }
                RgbAction::Color { r, g, b } => client.post_json(
                    "/api/rgb/color",
                    &serde_json::json!({ "r": r, "g": g, "b": b }),
                )?,
                RgbAction::Effect { effect } => {
                    let name = match effect {
                        RgbEffectArg::Random => "random",
                        RgbEffectArg::Dance => "dance",
                        RgbEffectArg::Tempo => "tempo",
                        RgbEffectArg::Flash => "flash",
                        RgbEffectArg::Wave => "wave",
                        RgbEffectArg::Cycle => "cycle",
                        RgbEffectArg::Breath => "breath",
                    };
                    client.post_json("/api/rgb", &serde_json::json!({ "effect": name }))?
                }
            };
            println!("{}", body);
        }
        Command::Mux { action } => {
            let body = match action {
                MuxAction::Status => client.get("/api/mux/status")?,
                MuxAction::Dgpu => {
                    client.post_json("/api/mux", &serde_json::json!({ "mode": "dgpu" }))?
                }
                MuxAction::Mshybrid => {
                    client.post_json("/api/mux", &serde_json::json!({ "mode": "mshybrid" }))?
                }
            };
            println!("{}", body);
        }
        Command::Privacy { action } => {
            let body = match action {
                PrivacyAction::Status => client.get("/api/privacy")?,
                PrivacyAction::Webcam { enable } => client.post_json(
                    "/api/privacy/webcam",
                    &serde_json::json!({ "enabled": enable }),
                )?,
                PrivacyAction::Mic { enable } => client.post_json(
                    "/api/privacy/mic",
                    &serde_json::json!({ "enabled": enable }),
                )?,
            };
            println!("{}", body);
        }
        Command::Antidust { enable } => {
            let body =
                client.post_json("/api/fan/antidust", &serde_json::json!({ "enable": enable }))?;
            println!("{}", body);
        }
        Command::Turbo { mode, ac } => {
            let body = client.post_json(
                "/api/power/turbo",
                &serde_json::json!({ "ac": ac, "mode": mode }),
            )?;
            println!("{}", body);
        }
        Command::Epp { percent, ac } => {
            let body = client.post_json(
                "/api/power/epp",
                &serde_json::json!({ "ac": ac, "percent": percent }),
            )?;
            println!("{}", body);
        }
        Command::BoardInfo => {
            let body = client.get("/api/status")?;
            println!("{}", body);
        }
    }
    Ok(())
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if !cli.direct && !cli.mock {
        return run_service(&cli);
    }
    let board = BoardProfile::load_from_path(&cli.board)
        .with_context(|| format!("loading board profile {}", cli.board.display()))?;
    let gate = gate_for(&board, cli.mock);
    let mut ec = ClevoEc::new(open_transport(cli.mock)?, board.clone(), gate.clone());

    match cli.command {
        Command::Health
        | Command::Status
        | Command::Log
        | Command::Curve { .. }
        | Command::Snapshot { .. }
        | Command::Power { .. } => {
            bail!("this subcommand requires chromastar-svc (omit --direct and --mock)")
        }
        Command::BoardInfo => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "id": board.id,
                        "display_name": board.display_name,
                        "verified": board.verified,
                        "gate": format!("{:?}", gate),
                    })
                );
            } else {
                println!("id: {}", board.id);
                println!("display_name: {}", board.display_name);
                println!("verified: {}", board.verified);
                println!("gate: {:?}", gate);
            }
        }
        Command::Telemetry => {
            let snap = ec.read_telemetry(None)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "cpu": { "rpm": snap.cpu.rpm, "duty_percent": snap.cpu.duty_percent, "temp_c": snap.cpu.temp_c },
                        "gpu1": { "rpm": snap.gpu1.rpm, "duty_percent": snap.gpu1.duty_percent, "temp_c": snap.gpu1.temp_c },
                        "gpu2": { "rpm": snap.gpu2.rpm, "duty_percent": snap.gpu2.duty_percent, "temp_c": snap.gpu2.temp_c },
                        "sys": { "rpm": snap.sys.rpm, "duty_percent": snap.sys.duty_percent, "temp_c": snap.sys.temp_c },
                        "cpu_temp_filtered": snap.cpu_temp_filtered,
                    })
                );
            } else {
                println!("CPU : {:>5} RPM  {:>3}%  {:>3} C", snap.cpu.rpm, snap.cpu.duty_percent, snap.cpu.temp_c);
                println!("GPU1: {:>5} RPM  {:>3}%  {:>3} C", snap.gpu1.rpm, snap.gpu1.duty_percent, snap.gpu1.temp_c);
                println!("GPU2: {:>5} RPM  {:>3}%  {:>3} C", snap.gpu2.rpm, snap.gpu2.duty_percent, snap.gpu2.temp_c);
                println!("Sys : {:>5} RPM  {:>3}%  {:>3} C", snap.sys.rpm, snap.sys.duty_percent, snap.sys.temp_c);
            }
        }
        Command::Profile { profile } => {
            let p: PowerProfile = profile.into();
            let before = ec.fan_curve_state();
            ec.set_power_profile(p)?;
            let auto_forced = !before.active
                && matches!(p, PowerProfile::Performance | PowerProfile::Balanced);
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({ "profile": format!("{:?}", p), "ec_auto_forced": auto_forced })
                );
            } else {
                println!("profile set to {:?}", p);
                println!("EC AUTO fan safety rule triggered: {}", auto_forced);
            }
        }
        Command::Fan { action } => match action {
            FanAction::Auto => ec.set_fan_mode(FanMode::Auto)?,
            FanAction::Max => ec.set_fan_mode(FanMode::Max)?,
            FanAction::Silent => ec.set_fan_mode(FanMode::Silent)?,
            FanAction::Maxq => ec.set_fan_mode(FanMode::MaxQ)?,
            FanAction::Offset { n } => ec.set_fan_offset(n)?,
        },
        Command::Charger { enable, start, stop } => {
            ec.set_flexi_charger(enable, start, stop)?;
            println!("FlexiCharger enable={} start={} stop={}", enable, start, stop);
        }
        Command::Keyboard { fn_lock, win_disable, win_fn_swap } => {
            ec.set_keyboard_settings(fn_lock, win_disable, win_fn_swap)?;
            println!(
                "keyboard fn_lock={} win_disable={} win_fn_swap={}",
                fn_lock, win_disable, win_fn_swap
            );
        }
        Command::KeyboardSleep { seconds } => {
            ec.set_kb_sleep_timer(seconds)?;
            println!("keyboard sleep timer {}s", seconds);
        }
        Command::Rgb { action } => match action {
            RgbAction::Brightness { value } => ec.set_rgb_brightness(value)?,
            RgbAction::Color { r, g, b } => ec.set_rgb_color(r, g, b)?,
            RgbAction::Effect { effect } => ec.set_rgb_effect(effect.into())?,
        },
        Command::Mux { action } => match action {
            MuxAction::Status => {
                #[cfg(windows)]
                let detected = chromastar_hal::sys_win::detect_gpu_mux_mode()
                    .map(|m| format!("{:?}", m))
                    .unwrap_or_else(|| "Unknown".into());
                #[cfg(not(windows))]
                let detected = "Unknown".to_string();
                println!("detected_mux: {}", detected);
            }
            MuxAction::Dgpu => {
                ec.set_gpu_mux_dchu(chromastar_hal::ec::MuxMode::DgpuOnly)?;
                println!("MUX set to DgpuOnly via DCHU (reboot required)");
            }
            MuxAction::Mshybrid => {
                ec.set_gpu_mux_dchu(chromastar_hal::ec::MuxMode::MsHybrid)?;
                println!("MUX set to MsHybrid via DCHU (reboot required)");
            }
        },
        Command::Privacy { action } => match action {
            PrivacyAction::Status => {
                let s = chromastar_hal::privacy::read_privacy_status();
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            PrivacyAction::Webcam { enable } => {
                chromastar_hal::privacy::set_webcam_enabled(enable)?;
                println!("webcam enabled={}", enable);
            }
            PrivacyAction::Mic { enable } => {
                chromastar_hal::privacy::set_mic_enabled(enable)?;
                println!("mic enabled={}", enable);
            }
        },
        Command::Antidust { enable } => {
            ec.set_anti_dust(enable)?;
            println!("anti-dust enable={}", enable);
        }
        Command::Turbo { mode, ac } => {
            #[cfg(windows)]
            chromastar_hal::sys_win::set_cpu_turbo_boost_mode(ac, mode)?;
            #[cfg(not(windows))]
            bail!("turbo boost requires Windows (ac={} mode={})", ac, mode);
            #[cfg(windows)]
            println!("turbo boost ac={} mode={}", ac, mode);
        }
        Command::Epp { percent, ac } => {
            #[cfg(windows)]
            chromastar_hal::sys_win::set_epp(ac, percent)?;
            #[cfg(not(windows))]
            bail!("EPP requires Windows (ac={} percent={})", ac, percent);
            #[cfg(windows)]
            println!("EPP ac={} percent={}", ac, percent);
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {:#}", e);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_telemetry_json() {
        let cli = Cli::try_parse_from(["chromastar-cli", "telemetry", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Command::Telemetry));
    }

    #[test]
    fn parses_profile_performance() {
        let cli = Cli::try_parse_from(["chromastar-cli", "profile", "performance"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Profile { profile: PowerProfileArg::Performance }
        ));
    }

    #[test]
    fn parses_charger_with_bounds() {
        let cli =
            Cli::try_parse_from(["chromastar-cli", "charger", "--enable", "true", "--start", "50", "--stop", "80"])
                .unwrap();
        match cli.command {
            Command::Charger { enable, start, stop } => {
                assert!(enable);
                assert_eq!(start, 50);
                assert_eq!(stop, 80);
            }
            _ => panic!("wrong subcommand"),
        }
    }
}