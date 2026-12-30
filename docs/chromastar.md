# ChromaStar: Architecture Plan and Development Roadmap

## 1. Overview and Project Scope

ChromaStar is a new, standalone, MIT-licensed Windows 10/11 laptop control center, built first for the Colorful Evol P15. The Evol P15 ships on a Clevo/Insyde H2O OEM chassis in two common configurations: Intel Core i7-13620H with RTX 4060 Mobile at 100W, and Intel Core i5-12500H with RTX 4050 Mobile at 100W. ChromaStar replaces the heavy OEM Control Center software, in the same role that G-Helper plays for ASUS machines and Lenovo Legion Toolkit plays for Lenovo.

ChromaStar is not a fork of `cctl` or `cctl-gui`. Those projects are a Linux-only, single-translation-unit C codebase that talks to the EC through `/dev/tuxedo_io`, direct EC port I/O (`0x62`/`0x66`), and Linux `sysfs`. ChromaStar carries forward the verified hardware knowledge, the safety invariants, and the web UI patterns from `cctl-gui` and `bhusann/cctl`, but implements a native Windows architecture: a privileged service, a user-session tray host, and a static web UI rendered in Edge WebView2.

The design is modular around board profiles under `boards/`. Each profile pins SMBIOS identifiers, EC profile codes, fan quirks, and keyboard layout for one verified machine. Contributors can add other Clevo DCHU OEM rebrands (Axioo Pongo, Gigabyte G5/G6, Sager, Hasee, XMG, Dream Machines) by adding a profile file, without touching Evol P15 behavior. A profile that has not been verified on real hardware stays in a read-only or gated mode.

## 2. System Architecture: Split Service + Tray/WebView2 Host

The system splits into three processes.

### 2.1 Privileged Background Service (`chromastar-svc`)

`chromastar-svc` runs as a Windows service under `LocalSystem`. It owns all hardware I/O:

- EC access through `InsydeDCHU.dll` and the signed vendor `AcpiBridge` driver (`ACPI\CLV0001`), with EC profile codes, fan control, keyboard RGB, Fn Lock, battery charge thresholds, and the webcam switch.
- Power management through `powrprof.dll`: turbo, governor/power plan, EPP.
- GPU telemetry and clock locks through NVML (`nvml.dll`).
- UEFI NVRAM access for the GPU MUX switch via `GetFirmwareEnvironmentVariableW` / `SetFirmwareEnvironmentVariableW`.
- Boot-time config replay from `state.json`.
- The active fan curve control loop, running on a fixed tick (default 2 seconds) with hysteresis and write-rate limiting.
- The keyboard effects worker, which streams RGB frames to the EC without blocking the fan loop.
- Sleep/resume hooks via `SERVICE_CONTROL_POWEREVENT`, restoring EC AUTO before suspend and re-applying curves and settings on wake.
- Crash-safe EC fan AUTO recovery: a watchdog plus service stop handlers guarantee the EC never stays in manual fan mode after ChromaStar exits or dies.

The service exposes a local JSON API on `127.0.0.1` over HTTP. Every request must carry the custom CSRF header `X-ChromaStar`, which blocks cross-origin form posts and drive-by web pages from mutating hardware state. A named pipe transport (`\\.\pipe\ChromaStar`) is available as an alternative for local clients that prefer it. The JSON API contract mirrors the `cctl-gui` endpoint shapes, which keeps the UI port cheap: the same fetch calls work against either backend.

### 2.2 User-Session Tray and Edge WebView2 Host (`chromastar-ui`)

`chromastar-ui` runs unprivileged in the interactive user session, so there are no repeated UAC prompts for normal use. It also owns the interactive-session Win32 display controls (`EnumDisplaySettingsEx`, `ChangeDisplaySettingsEx`, `DisplayConfigSetDeviceInfo`), because Windows display mode changes must run in the user desktop session rather than in Session 0 where `LocalSystem` lives.

`chromastar-ui` uses `wry`, `tao`, and `tray-icon` directly rather than full Tauri v2. This keeps idle RAM, binary size, and the dependency surface minimal while giving full control over destroying and recreating the WebView2 instance on close-to-tray, and direct access to the Win32 display APIs via `windows-rs`.

Responsibilities:

- System tray menu with quick power profile switching, a live temp/fan readout, and a window toggle.
- An embedded Microsoft Edge WebView2 runtime (preinstalled on Windows 10 and 11) rendering the static web UI adapted from `cctl-gui`: 7 views (Dashboard, Performance, Cooling, Keyboard, Power & Display, Graphics, Snapshots), dark/light themes, a `Ctrl+K` command palette, and a transparent command/action log showing every request the UI sent and every response the service returned.
- Close-to-tray behavior that destroys or suspends the WebView2 instance, keeping idle RAM usage minimal.

### 2.3 Optional CLI Client (`chromastar-cli`)

`chromastar-cli` is a thin command-line client that talks to `chromastar-svc` over the same JSON API. It supports scripting, hotkey binding (for example, a keyboard shortcut that runs `chromastar-cli profile silent`), `--json` telemetry output for monitoring tools, and troubleshooting when the tray UI is not running.

### 2.4 Architecture Diagram

```
+--------------------------- Interactive User Session ---------------------------+
|                                                                                |
|  +--------------------------- chromastar-ui (unprivileged) -----------------+   |
|  |  System tray: profile switch, temp/fan readout, window toggle           |   |
|  |  Edge WebView2 host: static web UI (7 views, themes, Ctrl+K palette)    |   |
|  |  Win32 Display: EnumDisplaySettingsEx / ChangeDisplaySettingsEx /       |   |
|  |                 DisplayConfigSetDeviceInfo (user session only)          |   |
|  +---------------------+-------------------------------+-------------------+   |
|                        | HTTP 127.0.0.1 + X-ChromaStar | named pipe        |   |
|  +---------------------+-------------------------------+-------------------+   |
|  |  chromastar-cli (optional): scripting, hotkeys, --json telemetry        |   |
|  +---------------------------------------------------------------------------+   |
+==============================+===============================+===================+
                               |                               |
+==============================v===============================v===================+
|  chromastar-svc (Windows service, LocalSystem)                                   |
|                                                                                  |
|  EC I/O: InsydeDCHU.dll + AcpiBridge (ACPI\CLV0001), root\WMI fallback           |
|  Power: powrprof.dll (turbo, plan, EPP)                                          |
|  GPU:   NVML (nvml.dll), nvidia-smi.exe fallback, D3cold-aware polling           |
|  UEFI:  Get/SetFirmwareEnvironmentVariableW (Setup variable, MUX switch)         |
|  Loops: fan curve engine, keyboard effects worker, boot replay, sleep/resume     |
|  Safety: EC AUTO recovery on stop/crash/suspend                                  |
+----------------------------------------------------------------------------------+
```

## 3. Technology Stack Decision

| Criterion | Option A: Full Rust (`windows-rs` + `wry`/`tao`/`tray-icon`) | Option B: C# / .NET 8 + Microsoft.Web.WebView2 |
|---|---|---|
| Idle RAM/CPU | Very low, comparable to ClevoDCHU | Moderate, .NET runtime overhead |
| Deployment | Native single-binary service and tray host | Self-contained publish or shared runtime |
| FFI safety | Safe bindings to `InsydeDCHU.dll` and `nvml.dll` via windows-rs | `DllImport` with manual marshalling |
| Windows APIs | windows-rs covers services, WMI, NVRAM, powrprof | First-class ServiceBase, COM, WMI ergonomics |
| Precedent | ClevoDCHU, G-Helper-adjacent Rust tools | G-Helper, CustomClevoController |
| WebView2 | wry wraps Edge WebView2 | Microsoft.Web.WebView2 first-party control |

Option A (Full Rust) is the locked primary stack. It maximizes consumer performance: minimal idle RAM and CPU like `ClevoDCHU`, tiny native binaries, zero .NET runtime dependency, instant CLI startup, and deterministic RAII safety for EC and NVRAM access. Option B (C# / .NET 8) is kept strictly as an explicit contingency fallback, used only if Phase 0 probing uncovers an insurmountable FFI/COM/managed blocker in `InsydeDCHU.dll`.

## 4. Windows Hardware Abstraction Layer (HAL) Mapping

| Linux `cctl-gui` subsystem | Windows API | Execution context / privilege | Fallback |
|---|---|---|---|
| EC profiles, fans, keyboard RGB, Fn Lock, battery charge thresholds, webcam switch | `InsydeDCHU.dll` + signed vendor `AcpiBridge` (`ACPI\CLV0001`) | `chromastar-svc`, LocalSystem | Legacy `root\WMI` (`CLEVO_GET` / `CLEVO_SET`) |
| CPU Turbo | `powrprof.dll` Processor Performance Boost Mode | `chromastar-svc`, LocalSystem | None; report unsupported |
| Governor / Power Plan | `PowerWriteACValueIndex`, `PowerWriteDCValueIndex`, `PowerSetActiveScheme` | `chromastar-svc`, LocalSystem | None |
| EPP | `PowerWriteACValueIndex` / `PowerWriteDCValueIndex` (Energy Performance Preference) | `chromastar-svc`, LocalSystem | None |
| RAPL PL1/PL2, TCC Offset | No user-mode equivalent on Windows (no `/sys/class/powercap`, no `/dev/cpu/0/msr`) | Phase 0 investigation | EC profiles, `InsydeDCHU`, or Intel DTT/IPF if they expose safe PL1/PL2 without unsigned MSR drivers |
| NVIDIA GPU telemetry, clock locks | NVML (`nvml.dll`), D3cold-aware polling | `chromastar-svc`, LocalSystem | `nvidia-smi.exe` |
| GPU MUX switch | `GetFirmwareEnvironmentVariableW` / `SetFirmwareEnvironmentVariableW` with `SeSystemEnvironmentPrivilege` | `chromastar-svc`, LocalSystem | None; NVRAM write is the only path |
| Display refresh rate, DPI scaling | `EnumDisplaySettingsEx` / `ChangeDisplaySettingsEx`, `DisplayConfigSetDeviceInfo` | `chromastar-ui`, user session | None; improves on Linux `cctl`, where Wayland lacked `xrandr` support |
| Privacy switches (webcam / internal mic) | `InsydeDCHU`/EC hardware switch | `chromastar-svc`, LocalSystem | Windows SetupAPI / Core Audio (`IAudioEndpointVolume`) |
| Suspend / resume | `SERVICE_CONTROL_POWEREVENT` (`PBT_APMSUSPEND` / `PBT_APMRESUMEAUTOMATIC`) | `chromastar-svc`, LocalSystem | None |

Notes on the mapping:

- Unsigned or vulnerable kernel drivers such as `WinRing0` are rejected outright. Secure Boot, HVCI/Memory Integrity, Windows Defender, and game anti-cheat all stay intact because every EC path uses either the vendor-signed `AcpiBridge` or the OEM `InsydeDCHU.dll`.
- RAPL on Windows has no user-mode write path. Phase 0 documents whether EC profiles, `InsydeDCHU`, or Intel DTT/IPF expose safe PL1/PL2 controls without an unsigned MSR driver. If none do, PL1/PL2 controls are marked unsupported on Windows and the EC profile codes carry the power behavior instead.
- NVML polling is D3cold-aware: when the dGPU is idle and powered down, the poller skips NVML calls so an idle dGPU is never woken unnecessarily.
- The MUX switch writes the Insyde H2O UEFI NVRAM variable `Setup` (GUID `{a04a27f4-df00-4d42-b552-39511302113d}`) with a strict 1204-byte size check, patching offset `430` (`0x03` = MSHybrid, `0x02` = dGPU only). A battery >= 10% safety guard blocks the write on low battery. The change applies on next reboot.

## 5. Verified Hardware Baseline and Safety Invariants (Colorful Evol P15)

EC profile codes verified on the Evol P15:

| Code | Name | PROCHOT | Power limits |
|---|---|---|---|
| 0 | Silent | 90 C | 15/30W |
| 1 | Powersave | 85 C | 15/30W |
| 2 | High performance / Max | 98 C | 90/115W CPU + 100W GPU |
| 3 | Standard / Balanced / CPUPerf | 87 C | 45/115W |

EC profile readback limitation: the firmware does not expose direct EC profile reads. The service tracks the last written profile in runtime state and marks the profile unknown on fresh boot until a profile is applied or replayed from `state.json`.

Fan quirks verified on the Evol P15:

- GPU fan duty must be read from `FANINFO2`. Reading `FANINFO1` sticks near 15% and is wrong.
- Duties from 13% to 24% clamp to 25%, and duties below 13% stop the fans. Curves therefore enforce a 25% minimum floor.
- Post-resume CPU sensor glitches of `1 C` are filtered by falling back to the CPU package temperature.

Keyboard quirk: the EC reports keyboard type `0x26`, which maps to 1-zone RGB (`0x06`).

Safety rules, enforced by `chromastar-svc`:

1. Applying EC code `2` or `3`, or enabling Turbo under EC `2`/`3`, forces fans to EC AUTO unless an active fan curve owns fan control or the user explicitly requested an override.
2. Active fan curve thermal handoff: strictly above 95 C, or after 3 consecutive sensor read or fan write failures, the service immediately restores EC AUTO. The curve resumes only below 90 C.
3. Service stop, unhandled crash, or system suspend always restores EC AUTO.
4. Board-profile gating: risky operations (UEFI NVRAM MUX writes, EC profile codes, manual fan curves) stay locked unless the machine matches a verified SMBIOS board profile (`SystemProductName`, `BaseBoardProduct`, BIOS vendor).

## 6. Proposed Repository Structure and Local State Layout

```
chromastar/
  docs/                  architecture and board profile documentation
  crates/
    chromastar-svc/      Windows service: HAL, fan engine, JSON API, NVRAM
    chromastar-ui/       tray host, WebView2 window, Win32 display controls
    chromastar-hal/      EC, powrprof, NVML, NVRAM bindings and safety logic
    chromastar-cli/      command-line client
  web/                   static web UI (7 views, themes, command palette)
  boards/                board profile files (evol-p15.json, pongo.json, ...)
  installer/             WiX/MSI packaging, service install scripts
  tests/                 integration tests against a live machine and mocks
```

Windows persistence paths under `%ProgramData%\ChromaStar\`:

- `settings.json`: global app settings (theme, launch behavior, API port, override flags).
- `state.json`: last applied hardware config for boot-time replay (profile, turbo, fan mode, active curve, keyboard state).
- `profiles.json`: user-defined custom power profiles.
- `fancurves/*.json`: saved fan curve definitions.
- `snapshots/*.json`: saved full-configuration snapshots.
- `logs/`: rotating service and UI logs.

## 7. Phased Development Roadmap

### Phase 0: Windows Hardware Discovery and Probing

Run on a real Colorful Evol P15 before any code is locked:

- Enumerate WMI classes with `Get-CimClass -Namespace root\WMI` and check for `CLEVO_GET` / `CLEVO_SET`.
- Check the ACPI device with `Get-PnpDevice | Where-Object InstanceId -like 'ACPI\CLV0001*'` and verify the signed `AcpiBridge` driver.
- Dump `InsydeDCHU.dll` exports from Colorful's official Control Center (`dumpbin /exports` or `pefile`) and document signatures and calling conventions.
- Read-only UEFI `Setup` variable probe via elevated `GetFirmwareEnvironmentVariableW`, confirming the 1204-byte size and offset `430` (`0x03`/`0x02`).
- Verify NVML (`nvml.dll`, D3cold behavior) and `powrprof` (`powercfg /q`).
- Confirm no hard blocker against the Full Rust stack (verify `InsydeDCHU.dll` architecture x64 vs x86, native exports vs managed/COM, and calling conventions; fall back to C# only if blocked).

### Phase 1: Core HAL and CLI Prototype

Implement `chromastar-hal` with EC read/write, fan control, powrprof power controls, and NVML telemetry. Build `chromastar-cli` against the JSON API. Acceptance: CLI can read temps, set EC profiles, and set fan duty on the Evol P15 with AUTO recovery verified.

### Phase 2: Windows Service and Fan Curve Engine

Package the HAL as `chromastar-svc` running as LocalSystem. Implement the fan curve engine, boot-time replay from `state.json`, sleep/resume hooks, and the crash-safe AUTO recovery watchdog. Acceptance: fans survive service kill, suspend/resume, and 95 C handoff without manual intervention.

### Phase 3: Edge WebView2 Tray Host and UI Port

Build `chromastar-ui` with the tray menu and WebView2 host. Port the `cctl-gui` web UI: 7 views, dark/light themes, `Ctrl+K` command palette, command/action log. Acceptance: full UI parity with `cctl-gui` features that map to Windows, idle RAM under the agreed budget after close-to-tray suspension.

### Phase 4: Advanced Controls and Snapshots

Add keyboard RGB effects, battery charge thresholds, privacy switches, MUX switch with NVRAM write and reboot prompt, custom power profiles (`profiles.json`), fan curve editor (`fancurves/*.json`), and snapshots (`snapshots/*.json`). Acceptance: every advanced control round-trips through the service and survives reboot replay.

### Phase 5: Multi-Model Board Profiles, Packaging, and Release

Add board profiles for Axioo Pongo, Gigabyte G5/G6, Sager, Hasee, XMG, and Dream Machines with per-model verification checklists. Build the MSI installer with service registration, sign binaries, write user docs, and cut the first release. Acceptance: installer works on clean Windows 10 and 11, unverified boards stay gated, Evol P15 behavior unchanged.

## 8. Risks, Constraints, and Licensing

Proprietary dependency policy: vendor binaries are never committed into git. `InsydeDCHU.dll` and `AcpiBridge.sys` are detected at runtime from the installed OEM driver/DLL, or the user is guided to install or extract them from Colorful's official driver package.

Open-source licensing and attribution: ChromaStar is MIT licensed. Credit goes to `bhusann/cctl`, `cctl-gui`, and `arbitrary-string/clevo-control-panel`. Licenses (MIT vs GPL) of external Windows Clevo references (`Svito4/ClevoDCHU`, `AlberttFrgk/CustomClevoController`) are verified before any logic is reused.

Technical risks and mitigations:

| Risk | Impact | Mitigation |
|---|---|---|
| BIOS updates change the UEFI `Setup` layout | MUX write corrupts NVRAM or misses offset 430 | Strict 1204-byte size check, offset validation, read-back verify, board-profile gating per BIOS version |
| Defender/HVCI/anti-cheat vs unsigned drivers | Driver blocked, EC access fails | No unsigned drivers; vendor `AcpiBridge` and `InsydeDCHU.dll` only; `root\WMI` fallback |
| RAPL write limits on Windows 11 | PL1/PL2 controls unavailable | Phase 0 investigation of EC profiles, `InsydeDCHU`, Intel DTT/IPF; document unsupported state if no safe path exists |
| Conflicting OEM Control Center services | Double EC writes, fan fights | Detect and stop or disable the OEM service at install; single-writer rule in the service |
| EC profile readback limitation | Profile unknown after reboot | Track last written state in runtime state, replay from `state.json`, mark unknown until applied |