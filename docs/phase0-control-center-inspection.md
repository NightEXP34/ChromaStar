# Phase 0: Control Center 3.0 Static Inspection

Package inspected: `04_ControlCenter_7.022.zip` (Colorful official Control Center 3.0), InstallShield v24 CAB, 392 files, ~232 MB. All findings below are from static analysis of the package contents.

## Full Rust Stack Verdict

No hard blocker. Every copy of `InsydeDCHU.dll` in the package is a native x64 (AMD64) C/C++ PE32+ DLL with zero CLR/.NET references and zero COM registration. It exports 5-6 plain C functions:

- `GetDCHU_Data_Integer`
- `GetDCHU_Data_Buffer`
- `SetDCHU_Data`
- `SetDCHU_DataEx`
- `ReadAppSettings`
- `WriteAppSettings`

## Major Finding: Direct `AcpiBridge.sys` IOCTL Access (Zero Proprietary DLL Needed)

Disassembling `InsydeDCHU.dll` (2.5-11.5 MB, mostly static MFC bloat) shows it never talks to the EC directly. It only discovers the WHQL-signed `AcpiBridge.sys` (device `ACPI\CLV0001`, driver `AcpiBridge.inf`, `DriverVer = 05/21/2024,1.0.0.8`, provider `Insyde`) via `CM_Get_Device_Interface_ListW` using Device Interface GUID `{86994c74-ad43-4812-b7e7-0c420b5c5fd7}`, opens it with:

```
CreateFileW(path, GENERIC_READ|GENERIC_WRITE, FILE_SHARE_READ|FILE_SHARE_WRITE,
            NULL, OPEN_EXISTING, 0x40000080, NULL)
```

and sends two `DeviceIoControl` IOCTLs.

### IOCTL `0x00322400`: ACPI `_DSM` evaluation

`CTL_CODE(FILE_DEVICE_ACPI=0x32, 0x900, METHOD_BUFFERED, FILE_ANY_ACCESS)`.

Input buffer, `0x420` = 1056 bytes:

| Offset | Field |
|---|---|
| `+0x00` | GUID `{93f224e4-fbdc-4bbf-add6-db71bdc0afad}` |
| `+0x10` | u32 `0` |
| `+0x14` | u32 `0x4D53445F` (`"_DSM"`) |
| `+0x18` | u32 `command` |
| `+0x1C` | u16 `0x0104` |
| `+0x1E` | u32 `0x01000002` (`ACPI_METHOD_ARGUMENT` type=2 buffer, len=256) |
| `+0x22` | `[u8; 256]` payload, zero-padded |

Output buffer, `0x40C` = 1036 bytes: standard `ACPI_EVAL_OUTPUT_BUFFER` (`+0x08` u32 `Count`, then an array of `ACPI_METHOD_ARGUMENT { u16 Type, u16 DataLength, u8 Data[max(4, DataLength)] }`; type `0` = integer, type `2` = buffer).

### IOCTL `0x0032240C`: 4 KB driver `AppSettings` buffer

`CTL_CODE(FILE_DEVICE_ACPI=0x32, 0x903, METHOD_BUFFERED, FILE_ANY_ACCESS)`. Backs `ReadAppSettings` / `WriteAppSettings`. The C# `InsydeDriver` wrapper biases page/offset by `+0x100` in some apps; the DLL itself computes `(page << 8) + offset` with a `<= 0x1000` guard. Write input is `0x1008` bytes: `[u32 1, u16 offset, u16 len, data]`.

ChromaStar will talk directly to `AcpiBridge.sys` via `windows-rs` with no proprietary `InsydeDCHU.dll` dependency. The `InsydeDCHU.dll` C ABI stays documented as an optional fallback.

## OEM Driver vs Service Separation

Keep installed:

- `AcpiBridge`: `AcpiBridge.sys`, `ACPI\CLV0001`, kernel driver, StartType=3 (demand-start).

Stop/disable at install:

- `CCDCHUService`: `DCHUService.exe`, DisplayName `"Control Center Hotkey Service"`, `ACPI\CLV0002`, .NET x64 service installed by `AcpiBridge1.Inf`.
- The 8 UWP AppX packages: `CC30`, `FanSpeedSetting`, `Keyboard`, `BatteryUtility`, `EnergySave`, `CPU_OC`, `GPUOverclocking`, `FnKey`.

Reason: prevent EC write conflicts between the OEM stack and ChromaStar.

## Verified DCHU Command Map (Extracted from OEM .NET CIL)

- `0x0C` (12, `GetWMIPackage`): fan speed/duty/temp telemetry, 256-byte buffer. CPU RPM `(b[2]<<8)|b[3]`, duty `b[0x10]`, temp `b[0x12]`; GPU1 RPM `(b[4]<<8)|b[5]`, duty `b[0x13]`, temp `b[0x15]`; GPU2 RPM `(b[6]<<8)|b[7]`, duty `b[0x16]`, temp `b[0x18]`; Sys RPM `(b[0x24]<<8)|b[0x25]`, duty `b[0x26]`, temp `b[0x28]`.
- `0x0D` (13, `GetWMIPackage`) / `0x0E` (14, `SetWMIPackage`): fan curve info read / custom fan curve write (`T2/D2/T3/D3` plus big-endian `R12/R23/R34` slopes).
- `0x11` (17, `GetWMIPackage`): capabilities / custom ID / charge limits (`WMI17`).
- `0x12` (18, `GetDCHU_Data_Buffer`): read-only BIOS OC/power defaults (`WMI18`: PL1/PL2/PLTime/VR/core ratios). Live PL1/PL2 tuning in OEM `CPUOC2.0.exe` relied on `IntelOverclockingSDK.dll` + `XtuCommon.dll`, confirming DCHU does not expose arbitrary user-mode RAPL writes.
- `0x79` (121, `SetWMI(cmd, sub, val)` -> 4-byte LE buffer with `buf[3]=sub`):
  - `sub=0x19`: power/situational mode (`0`=Quiet/Silent, `1`=Power Saving, `2`=Performance, `3`=Entertainment/Balanced; matches Evol P15 verified EC codes 0..3).
  - `sub=0x01`: fan mode (`0`=Auto, `1`=Max, `3`=Silent, `5`=MaxQ, `6`=Custom).
  - `sub=0x0E`: fan speed offset. `sub=0x29` (`val=1`): anti-dust mode. `sub=0x22` (`val=1`): reset WMI13 defaults. `sub=0x18`: KB sleep timer trigger. `sub=0x1E`: KB boot effect override.
- `0x04` (4, `SetWMIPackageEx(0x04, buf[256], out[256])`):
  - `buf[0]=0x16`: GPU MUX switch (`buf[1]=mode`); verify on Evol P15 alongside UEFI NVRAM `Setup` offset 430.
  - `buf[0]=0x19`: keyboard settings (`buf[1]` FnLock `1=on/2=off`, `buf[2]` WinKeyDisable `2=on/1=off`, `buf[3]` WinFnSwap `1=on/2=off`).
  - `buf[0]=0x1F`: battery FlexiCharger (`buf[1]` enable `1/0`, `buf[2]` start %, `buf[3]` stop %).
  - `buf[0]=0x28` / `0x29`: read / write native EC Fan1/Fan2 tables.
- `0x76` (118, `SetWMI`): `sub=0x07` battery FlexiDischarge; `sub=0x01` UpdateSystemTime.
- `0x67` (103, `SetWMI`): keyboard RGB brightness (`0xF4000000 | val`), color, LED on/off, effects (`0x70000000` Random, `0x80000000` Dance, `0x90000000` Tempo, `0xA0000000` Flash, `0xB0000000` Wave, `0x33010000` Cycle, Breath).
- `0x27` (39, `SetWMI`): single-color/white keyboard brightness (`0`=off).

## Remaining Live-Machine Phase 0 Checks (Evol P15 on Windows)

Run `scripts/probe-evol-p15.ps1` (read-only; elevation optional for the UEFI NVRAM read). It performs:

1. SMBIOS dump: `Win32_ComputerSystem`, `Win32_BaseBoard`, `Win32_BIOS` for exact `SystemProductName`, `BaseBoardProduct`, and BIOS vendor/version for `boards/evol-p15.json`.
2. PnP devices matching `ACPI\CLV*`: `AcpiBridge` status and driver version; service status of `AcpiBridge` and `CCDCHUService`.
3. `root\WMI` classes matching `*CLEVO*`.
4. Presence of `nvml.dll` (System32 / NVSMI), `nvidia-smi.exe`, current `powercfg /getactivescheme`, and Processor Performance Boost Mode GUID `be337238-0d82-4146-a960-4f3749d470c7`.
5. Optional read-only UEFI `Setup` variable probe via inline C# P/Invoke (`GetFirmwareEnvironmentVariableW` with `SeSystemEnvironmentPrivilege` when elevated), printing byte length (expect 1204) and the byte at offset 430 (`0x03`=MSHybrid, `0x02`=dGPU).

Results print to stdout and save to `phase0-probe-report.txt`.

## Live Windows Evol P15 Probe Results (2026-12-30)

Confirmed on a real `COLORFUL P15 23`, BIOS `1.07.03RCOLO2`:

- `CCDCHUService` is actively running by default and MUST be stopped/disabled by the ChromaStar installer.
- Zero `root\WMI` `*CLEVO*` classes exist on Windows. The Evol P15 is strictly pure DCHU (`AcpiBridge.sys`), validating direct IOCTL `0x00322400`/`0x0032240C` as the primary path.
- `nvml.dll` confirmed at `C:\WINDOWS\System32\nvml.dll`; GPU confirmed `NVIDIA GeForce RTX 4060 Laptop GPU` (driver `621.40`).
- The active Windows power scheme (`3577f47c-5c23-4c10-a786-5f74da31c259`, `Cool`) hides `PERFBOOSTMODE` and `PERFEPP` from `powercfg /q`; `powercfg /qh` or direct `powrprof.dll` `PowerWriteACValueIndex`/`PowerWriteDCValueIndex` is required.

### Verified Hardware Verifier Results (PASS 8, WARN 2, FAIL 0)

- Direct `AcpiBridge.sys` IOCTL (`\\?\ACPI#CLV0001#1#{86994c74-ad43-4812-b7e7-0c420b5c5fd7}`) succeeded on all 8 read-only calls (`0x0C`, `0x0D`, `0x11`, `0x12`, `0x5A`, `0x60`, `0x7A`, `AppSettings` pages 0–1) with zero `InsydeDCHU.dll` dependency.
- `0x0C` (`FANINFO2`) verified real encoding: big-endian tach pairs at `+0x02/+0x04/+0x06/+0x24` are raw EC counts converted via `round(2156220 / raw)` (observed `0x01F5` -> 4304 RPM CPU, `0x0202` -> 4195 RPM GPU1), and duty bytes at `+0x10/+0x13/+0x16/+0x26` are 0–255 PWM converted via `round(raw * 100 / 255)` (observed `0x8B` = 139 -> 55%), cross-confirmed by `0x0D` default curves (`0x4C..0xFF`).
- `0x0D[0x0F]` confirmed keyboard reported type `0x26` (38).
- Display mode enumeration confirmed (`1920x1080@100`) and WebView2 Runtime registered (`WOW6432Node`).
- UEFI NVRAM `Setup` variable on BIOS `1.07.03RCOLO2` is 1200 bytes (not 1204) with `byte@430 = 0x00` (not `0x02`/`0x03`). NVRAM MUX writes therefore remain safely blocked by both size and current-byte validation until the BIOS-specific offset is verified or DCHU `0x04 sub=0x16` is confirmed.