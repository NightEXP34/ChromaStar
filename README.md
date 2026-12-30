# ChromaStar

Standalone MIT-licensed control center for Colorful Evol P15 (`COLORFUL P15 23`, BIOS `1.07.03RCOLO2`) and other Clevo/Insyde DCHU laptops, written in Rust. It replaces the ~232 MB OEM Control Center 3.0 with ~1.5-2 MB native binaries that talk directly to the WHQL-signed `AcpiBridge.sys` driver (`ACPI\CLV0001`, IOCTLs `0x00322400` / `0x0032240C`). No unsigned drivers are loaded (`WinRing0` rejected), and no proprietary OEM DLLs are redistributed.

## Architecture

- `chromastar-hal`: hardware abstraction over the ACPI bridge driver.
- `chromastar-svc`: LocalSystem service exposing a `127.0.0.1:17420` HTTP JSON API with `X-ChromaStar` CSRF protection. Runs the 2s fan curve engine, boot replay, sleep/resume hooks, and the EC AUTO watchdog.
- `chromastar-ui`: unprivileged user-session tray app hosting an Edge WebView2/App window plus Win32 display controls.
- `chromastar-cli`: command-line client for the service API.
- `web/`: static 7-view UI with Dark/Light themes and a `Ctrl+K` command palette.

## Evol P15 Safety Invariants

- EC AUTO enabled on profile 2/3.
- 25% fan floor.
- Handoff to AUTO above 95°C, resume below 90°C.
- 3-error recovery.
- Crash and suspend recovery back to AUTO.
- SMBIOS board gating.
- 1204-byte NVRAM MUX check plus battery >= 10%.

## Building, Testing, and Windows Verification

Offline Linux/Windows tests:

```
cargo test --workspace
```

Release build:

```
cargo build --release --workspace
```

Zero-Rust Windows hardware verification: double-click `verify-evol-p15.bat`, which writes `evol-p15-hw-snapshot.json`.

Full Windows system checker (requires built `.exe`s):

```
scripts\windows-system-checker.ps1
```

Service installation (disables `CCDCHUService`, keeps `AcpiBridge.sys`):

```
installer\install-service.ps1
```

Automated Windows MSVC `.exe` builds run via `.github/workflows/windows-release.yml`.

## Multi-Model Board Profiles

Board profiles live in `boards/`.

## Attribution

- `bhusann/cctl`
- `bhusann/cctl-gui`
- `arbitrary-string/clevo-control-panel`

## License

MIT. See `LICENSE`.
