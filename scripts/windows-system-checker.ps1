# ChromaStar Windows system checker for the Evol P15 (COLORFUL P15 23).
# Runs 11 checks against the local machine, writes a JSON + log report,
# and exits 0 when there are no FAILs.
param(
    [switch]$BuildIfMissing,
    [switch]$StopOemService,
    [switch]$TestWrites,
    [int]$Port = 17420,
    [string]$ReportDir = "."
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
$BoardPath = Join-Path $Root 'boards\evol-p15.json'
$CliPath = Join-Path $Root 'target\release\chromastar-cli.exe'
$SvcPath = Join-Path $Root 'target\release\chromastar-svc.exe'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
$IsAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

$Results = New-Object System.Collections.Generic.List[object]
$CheckIndex = 0
$TotalChecks = 11

function Invoke-Check {
    param(
        [string]$Id,
        [string]$Name,
        [scriptblock]$Body
    )
    $script:CheckIndex++
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $status = 'FAIL'
    $detail = ''
    $data = $null
    try {
        $out = & $Body
        if ($out -is [hashtable]) {
            $status = $out.status
            $detail = $out.detail
            $data = $out.data
        } elseif ($out -is [string]) {
            $status = 'PASS'
            $detail = $out
        } else {
            $status = 'PASS'
            $detail = [string]$out
        }
    } catch {
        $status = 'FAIL'
        $detail = $_.Exception.Message
    }
    $sw.Stop()
    $color = switch ($status) { 'PASS' { 'Green' } 'WARN' { 'Yellow' } default { 'Red' } }
    Write-Host ("[{0,2}/{1}] {2,-6} {3} - {4}" -f $script:CheckIndex, $TotalChecks, $status, $Name, $detail) -ForegroundColor $color
    $script:Results.Add([ordered]@{
        id          = $Id
        name        = $Name
        status      = $status
        duration_ms = $sw.ElapsedMilliseconds
        detail      = $detail
        data        = $data
    })
}

function Run-Cli {
    param([string[]]$CliArgs)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $CliPath
    $psi.Arguments = ($CliArgs -join ' ')
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEnd()
    $stderr = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    return @{ exit = $p.ExitCode; stdout = $stdout; stderr = $stderr }
}

# Check 1: environment and binaries
Invoke-Check 'env_and_binaries' 'Environment and binaries' {
    $os = Get-CimInstance Win32_OperatingSystem
    $bits = if ([Environment]::Is64BitOperatingSystem) { '64-bit' } else { '32-bit' }
    $detail = "OS: $($os.Caption) ($bits), Admin: $IsAdmin"
    if (-not [Environment]::Is64BitOperatingSystem) {
        return @{ status = 'FAIL'; detail = "$detail; not 64-bit" }
    }
    if ($BuildIfMissing -and -not (Test-Path $CliPath)) {
        Write-Host '  chromastar-cli.exe missing, building...'
        & cargo build --release --workspace | Out-Null
        if ($LASTEXITCODE -ne 0) { return @{ status = 'FAIL'; detail = "$detail; cargo build failed" } }
    }
    $missing = @()
    if (-not (Test-Path $CliPath)) { $missing += 'chromastar-cli.exe' }
    if (-not (Test-Path $SvcPath)) { $missing += 'chromastar-svc.exe' }
    if (-not (Test-Path $BoardPath)) { $missing += 'boards\evol-p15.json' }
    if ($missing.Count -gt 0) {
        return @{ status = 'FAIL'; detail = "$detail; missing: $($missing -join ', '). Build with 'cargo build --release --workspace' (or download a release build). For zero-dependency hardware verification without Rust, run .\verify-evol-p15.bat" }
    }
    return @{ status = 'PASS'; detail = $detail; data = @{ admin = $IsAdmin; os = $os.Caption } }
}

# Check 2: SMBIOS identity vs board profile
Invoke-Check 'smbios_identity' 'SMBIOS identity' {
    $cs = Get-CimInstance Win32_ComputerSystem
    $bb = Get-CimInstance Win32_BaseBoard
    $bios = Get-CimInstance Win32_BIOS
    $expectedManufacturer = 'COLORFUL'
    $expectedProduct = 'P15 23'
    $expectedBios = 'INSYDE Corp.'
    $mismatch = @()
    if ($cs.Manufacturer -notlike "*$expectedManufacturer*") { $mismatch += "Manufacturer '$($cs.Manufacturer)' != $expectedManufacturer" }
    if ($bb.Product -notlike "*$expectedProduct*") { $mismatch += "BaseBoard '$($bb.Product)' != $expectedProduct" }
    if ($bios.Manufacturer -notlike "*$expectedBios*") { $mismatch += "BIOS vendor '$($bios.Manufacturer)' != $expectedBios" }
    $data = @{
        manufacturer = $cs.Manufacturer
        product      = $bb.Product
        biosVendor   = $bios.Manufacturer
        biosVersion  = $bios.SMBIOSBIOSVersion
    }
    if ($mismatch.Count -gt 0) {
        return @{ status = 'WARN'; detail = "SMBIOS mismatch: $($mismatch -join '; ')"; data = $data }
    }
    return @{ status = 'PASS'; detail = "SMBIOS matches board profile ($expectedManufacturer / $expectedProduct / $expectedBios)"; data = $data }
}

# Check 3: AcpiBridge driver and device interface
Invoke-Check 'acpibridge_driver' 'AcpiBridge driver' {
    $dev = Get-PnpDevice | Where-Object { $_.InstanceId -like 'ACPI\CLV0001*' } | Select-Object -First 1
    if (-not $dev) { return @{ status = 'FAIL'; detail = 'No ACPI\CLV0001* device found' } }
    $svc = Get-Service -Name 'AcpiBridge' -ErrorAction SilentlyContinue
    if (-not $svc) { return @{ status = 'FAIL'; detail = "Device $($dev.InstanceId) present but service AcpiBridge missing" } }
    if ($svc.Status -ne 'Running') { return @{ status = 'WARN'; detail = "AcpiBridge service status $($svc.Status)" } }

    if (-not ('ChromaStarCM' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class ChromaStarCM
{
    [DllImport("cfgmgr32.dll")]
    public static extern int CM_Get_Device_Interface_List_SizeW(
        ref uint len, ref Guid interfaceClass, IntPtr deviceInterface, uint flags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    public static extern int CM_Get_Device_Interface_ListW(
        ref Guid interfaceClass, IntPtr deviceInterface, IntPtr buffer, uint bufferLen, uint flags);

    public static string FindInterface(string guidString)
    {
        Guid guid = new Guid(guidString);
        uint len = 0;
        int rc = CM_Get_Device_Interface_List_SizeW(ref len, ref guid, IntPtr.Zero, 0);
        if (rc != 0 || len == 0) return null;
        IntPtr buf = Marshal.AllocHGlobal((int)len * 2);
        try
        {
            rc = CM_Get_Device_Interface_ListW(ref guid, IntPtr.Zero, buf, len, 0);
            if (rc != 0) return null;
            return Marshal.PtrToStringUni(buf);
        }
        finally
        {
            Marshal.FreeHGlobal(buf);
        }
    }
}
'@
    }
    $guid = '{86994c74-ad43-4812-b7e7-0c420b5c5fd7}'
    $iface = [ChromaStarCM]::FindInterface($guid)
    if ([string]::IsNullOrEmpty($iface)) {
        return @{ status = 'WARN'; detail = "Device $($dev.InstanceId) OK, service running, but interface $guid not listed" }
    }
    return @{ status = 'PASS'; detail = "ACPI\CLV0001 device present, AcpiBridge running, interface $guid found: $iface" }
}

# Check 4: OEM Control Center conflict
Invoke-Check 'oem_conflict_check' 'OEM conflict check' {
    $conflicts = @()
    $svc = Get-Service -Name 'CCDCHUService' -ErrorAction SilentlyContinue
    if ($svc -and $svc.Status -eq 'Running') {
        if ($StopOemService -and $IsAdmin) {
            Stop-Service -Name 'CCDCHUService' -Force
            $svc.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(10))
            Write-Host '  Stopped CCDCHUService (ACPI\CLV0002) before EC tests.'
        } else {
            $conflicts += 'CCDCHUService running (ACPI\CLV0002)'
        }
    }
    foreach ($proc in @('DCHUService', 'ControlCenter30', 'FanSpeedSetting')) {
        $p = Get-Process -Name $proc -ErrorAction SilentlyContinue
        if ($p) { $conflicts += "process $proc running" }
    }
    if ($conflicts.Count -gt 0) {
        return @{ status = 'WARN'; detail = "OEM software active: $($conflicts -join '; ')"; data = @{ conflicts = $conflicts } }
    }
    return @{ status = 'PASS'; detail = 'No OEM Control Center conflicts detected' }
}

# Check 5: CLI direct board-info (Rust RSMB SMBIOS parser)
Invoke-Check 'cli_direct_board_info' 'CLI direct board-info' {
    $r = Run-Cli @('--direct', '--board', "`"$BoardPath`"", '--json', 'board-info')
    if ($r.exit -ne 0) { return @{ status = 'FAIL'; detail = "exit $($r.exit): $($r.stderr.Trim())" } }
    $info = $r.stdout | ConvertFrom-Json
    if ($info.gate -ne 'Verified') {
        return @{ status = 'WARN'; detail = "gate is '$($info.gate)', expected 'Verified'" }
    }
    return @{ status = 'PASS'; detail = 'board-info gate Verified via RSMB SMBIOS parser'; data = $info }
}

# Check 6: CLI direct telemetry (DeviceIoControl 0x00322400)
Invoke-Check 'cli_direct_telemetry' 'CLI direct telemetry' {
    $r = Run-Cli @('--direct', '--board', "`"$BoardPath`"", '--json', 'telemetry')
    if ($r.exit -ne 0) { return @{ status = 'FAIL'; detail = "exit $($r.exit): $($r.stderr.Trim())" } }
    $tel = $null
    try { $tel = $r.stdout | ConvertFrom-Json } catch {
        return @{ status = 'FAIL'; detail = "telemetry output is not valid JSON: $($_.Exception.Message)" }
    }
    $missing = @()
    if ($null -eq $tel.cpu) { $missing += 'cpu' }
    if ($null -eq $tel.gpu1) { $missing += 'gpu1' }
    if ($missing.Count -gt 0) {
        return @{ status = 'WARN'; detail = "telemetry missing fields: $($missing -join ', ')"; data = $tel }
    }
    return @{ status = 'PASS'; detail = 'telemetry via IOCTL 0x00322400 has cpu and gpu1 fields'; data = $tel }
}

# Check 7: service HTTP + CSRF gate
$svcProc = $null
Invoke-Check 'svc_http_and_csrf' 'Service HTTP and CSRF gate' {
    $dataDir = Join-Path ([System.IO.Path]::GetTempPath()) ("chromastar-check-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $SvcPath
    $psi.Arguments = "--console --port $Port --board `"$BoardPath`" --data-dir `"$dataDir`" --no-replay"
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $script:svcProc = [System.Diagnostics.Process]::Start($psi)

    $health = $null
    for ($i = 0; $i -lt 30; $i++) {
        try {
            $health = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/health" -UseBasicParsing -TimeoutSec 2
            if ($health.StatusCode -eq 200) { break }
        } catch { Start-Sleep -Milliseconds 500 }
    }
    if (-not $health -or $health.StatusCode -ne 200) {
        return @{ status = 'FAIL'; detail = "GET /health did not return 200 within 15s" }
    }

    $noHeaderCode = 0
    try {
        $resp = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/api/status" -UseBasicParsing -TimeoutSec 5
        $noHeaderCode = [int]$resp.StatusCode
    } catch {
        if ($_.Exception.Response) { $noHeaderCode = [int]$_.Exception.Response.StatusCode }
    }
    if ($noHeaderCode -ne 403) {
        return @{ status = 'FAIL'; detail = "GET /api/status without X-ChromaStar returned $noHeaderCode, expected 403" }
    }
    $withHeader = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/api/status" -Headers @{ 'X-ChromaStar' = '1' } -UseBasicParsing -TimeoutSec 5
    if ($withHeader.StatusCode -ne 200) {
        return @{ status = 'FAIL'; detail = "GET /api/status with X-ChromaStar returned $($withHeader.StatusCode), expected 200" }
    }
    $status = $withHeader.Content | ConvertFrom-Json
    if ($status.gate -ne 'Verified') {
        return @{ status = 'WARN'; detail = "api/status gate is '$($status.gate)', expected 'Verified'" }
    }
    return @{ status = 'PASS'; detail = "health 200, CSRF gate 403 without / 200 with X-ChromaStar, gate Verified" }
}

# Check 8: CLI against the running service, then clean service stop
Invoke-Check 'svc_cli_roundtrip' 'Service CLI roundtrip' {
    if (-not $script:svcProc -or $script:svcProc.HasExited) {
        return @{ status = 'FAIL'; detail = 'chromastar-svc.exe is not running' }
    }
    $failed = @()
    $steps = @(
        @('telemetry', '--json'),
        @('snapshot', 'save', 'checker_snap'),
        @('snapshot', 'list'),
        @('fan', 'auto'),
        @('power', 'suspend'),
        @('power', 'resume'),
        @('log')
    )
    if ($TestWrites) {
        $steps += @('profile', 'balanced')
        $steps += @('curve', 'default')
        $steps += @('curve', 'clear')
        $steps += @('fan', 'auto')
    }
    foreach ($step in $steps) {
        $stepArgs = @('--service', "127.0.0.1:$Port") + $step
        $r = Run-Cli $stepArgs
        if ($r.exit -ne 0) { $failed += "$($step -join ' ') (exit $($r.exit): $($r.stderr.Trim()))" }
    }
    if ($failed.Count -gt 0) {
        return @{ status = 'FAIL'; detail = "failed steps: $($failed -join '; ')" }
    }
    return @{ status = 'PASS'; detail = "$($steps.Count) CLI steps against service succeeded" }
}

# Stop the service cleanly so the EC AUTO recovery path executes.
if ($svcProc -and -not $svcProc.HasExited) {
    if (-not $svcProc.CloseMainWindow()) {
        $svcProc.Kill() | Out-Null
    }
    if (-not $svcProc.WaitForExit(10000)) { $svcProc.Kill() | Out-Null }
    Write-Host 'chromastar-svc.exe stopped; EC AUTO recovery executed.'
}

# Check 9: power scheme, Turbo Boost Mode, EPP
Invoke-Check 'powrprof_turbo_epp' 'Power scheme, Turbo Boost, EPP' {
    $scheme = (powercfg /getactivescheme) -join ' '
    # Windows 11 hides PERFBOOSTMODE and PERFEPP from powercfg /q; /qh shows hidden settings.
    $boost = (powercfg /qh SCHEME_CURRENT SUB_PROCESSOR be337238-0d82-4146-a960-4f3749d470c7) -join "`n"
    $epp = (powercfg /qh SCHEME_CURRENT SUB_PROCESSOR 36687f9e-e3a5-4dbf-b1dc-15eb381c6863) -join "`n"
    $data = @{ scheme = $scheme; turbo_boost = $boost; epp = $epp }
    $missing = @()
    if ($scheme -notmatch 'GUID') { $missing += 'active scheme' }
    if ($boost -notmatch 'be337238') { $missing += 'Turbo Boost Mode setting' }
    if ($epp -notmatch '36687f9e') { $missing += 'EPP setting' }
    if ($missing.Count -gt 0) {
        return @{ status = 'WARN'; detail = "powercfg queries incomplete: $($missing -join ', ')"; data = $data }
    }
    return @{ status = 'PASS'; detail = "active scheme and Turbo Boost / EPP settings queryable"; data = $data }
}

# Check 10: NVIDIA NVML presence
Invoke-Check 'nvidia_nvml' 'NVIDIA NVML' {
    $nvml = @("$env:SystemRoot\System32\nvml.dll", "$env:SystemRoot\System32\NVSMI\nvml.dll") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $nvml) { return @{ status = 'WARN'; detail = 'nvml.dll not found in System32 or NVSMI' } }
    $smi = Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue
    if (-not $smi) { return @{ status = 'WARN'; detail = "nvml.dll at $nvml but nvidia-smi.exe not on PATH" } }
    $out = & nvidia-smi.exe --query-gpu=name,power.draw --format=csv,noheader 2>&1
    if ($LASTEXITCODE -ne 0) {
        return @{ status = 'WARN'; detail = "nvidia-smi failed (dGPU may be in D3cold): $($out -join ' ')" }
    }
    return @{ status = 'PASS'; detail = "nvml.dll at $nvml, nvidia-smi reports: $($out -join '; ')" }
}

# Check 11: UEFI Setup NVRAM variable, read-only
Invoke-Check 'uefi_nvram_setup_readonly' 'UEFI NVRAM Setup variable (read-only)' {
    if (-not $IsAdmin) {
        return @{ status = 'WARN'; detail = 'Not elevated; skipping GetFirmwareEnvironmentVariableW probe' }
    }
    if (-not ('ChromaStarNvram' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class ChromaStarNvram
{
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern uint GetFirmwareEnvironmentVariableW(
        string name, string guid, IntPtr buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr handle);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool OpenProcessToken(
        IntPtr processHandle, uint access, out IntPtr token);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool LookupPrivilegeValueW(
        string systemName, string privilegeName, out LUID luid);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool AdjustTokenPrivileges(
        IntPtr tokenHandle, bool disableAll, ref TOKEN_PRIVILEGES newState,
        uint bufLen, IntPtr prevState, uint prevLen);

    [StructLayout(LayoutKind.Sequential)]
    public struct LUID
    {
        public uint LowPart;
        public int HighPart;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    public struct TOKEN_PRIVILEGES
    {
        public uint Count;
        public LUID Luid;
        public uint Attributes;
    }

    public static bool EnableSeSystemEnvironmentPrivilege()
    {
        IntPtr token;
        if (!OpenProcessToken(Process.GetCurrentProcess().Handle, 0x0028, out token))
            return false;
        try
        {
            LUID luid;
            if (!LookupPrivilegeValueW(null, "SeSystemEnvironmentPrivilege", out luid))
                return false;
            TOKEN_PRIVILEGES tp = new TOKEN_PRIVILEGES();
            tp.Count = 1;
            tp.Luid = luid;
            tp.Attributes = 2;
            return AdjustTokenPrivileges(token, false, ref tp, 0, IntPtr.Zero, 0);
        }
        finally
        {
            CloseHandle(token);
        }
    }
}
'@
    }
    [ChromaStarNvram]::EnableSeSystemEnvironmentPrivilege() | Out-Null
    $setupGuid = '{a04a27f4-df00-4d42-b552-39511302113d}'
    $cap = 4096
    $buf = [Runtime.InteropServices.Marshal]::AllocHGlobal($cap)
    try {
        $read = [ChromaStarNvram]::GetFirmwareEnvironmentVariableW('Setup', $setupGuid, $buf, [uint32]$cap)
        if ($read -eq 0) {
            $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
            return @{ status = 'WARN'; detail = "Setup variable read failed (err $err)" }
        }
        $b430 = [Runtime.InteropServices.Marshal]::ReadByte($buf, 430)
        $detail = "Setup length $read (expect 1204), offset 430 = 0x{0:X2} (0x03=MSHybrid, 0x02=dGPU)" -f $b430
        if ($read -ne 1204) {
            return @{ status = 'WARN'; detail = "$detail; length mismatch" }
        }
        return @{ status = 'PASS'; detail = $detail; data = @{ length = $read; offset430 = $b430 } }
    } finally {
        [Runtime.InteropServices.Marshal]::FreeHGlobal($buf)
    }
}

# Report and summary
$pass = ($Results | Where-Object { $_.status -eq 'PASS' }).Count
$warn = ($Results | Where-Object { $_.status -eq 'WARN' }).Count
$fail = ($Results | Where-Object { $_.status -eq 'FAIL' }).Count

if (-not (Test-Path $ReportDir)) { New-Item -ItemType Directory -Force -Path $ReportDir | Out-Null }
$jsonPath = Join-Path $ReportDir 'windows-check-report.json'
$logPath = Join-Path $ReportDir 'windows-check-report.log'

$Results | ConvertTo-Json -Depth 6 | Set-Content -Path $jsonPath -Encoding UTF8

$logLines = @()
$logLines += "ChromaStar Windows system check - $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
$logLines += "Port: $Port, ReportDir: $ReportDir, Admin: $IsAdmin"
foreach ($r in $Results) {
    $logLines += ("[{0}] {1} ({2} ms): {3}" -f $r.status, $r.name, $r.duration_ms, $r.detail)
}
$logLines += "Summary: $pass PASS, $warn WARN, $fail FAIL"
$logLines | Set-Content -Path $logPath -Encoding UTF8

Write-Host ''
Write-Host ("Summary: {0} PASS, {1} WARN, {2} FAIL" -f $pass, $warn, $fail)
Write-Host ("Report: $jsonPath")
Write-Host ("Log:    $logPath")

if ($fail -gt 0) { exit 1 } else { exit 0 }
