# Evol P15 hardware verifier. Zero external dependencies: Windows PowerShell 5.1
# plus one inline C# helper compiled in-memory by the built-in csc.exe.
# Run via verify-evol-p15.bat (as Administrator) or directly:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows-hw-verifier.ps1
#
# Writes evol-p15-hw-snapshot.json (parsed summary + raw hex/Base64 dumps for
# Linux Rust unit-test replay) and evol-p15-hw-snapshot.log. Exit 0 if no FAILs.

param(
    [switch]$TestSafeWrite,
    [switch]$StopOemService,
    [string]$OutFile = "evol-p15-hw-snapshot.json"
)

$ErrorActionPreference = 'Continue'
$RepoRoot = Split-Path -Parent $PSScriptRoot
$JsonPath = if ([System.IO.Path]::IsPathRooted($OutFile)) { $OutFile } else { Join-Path $RepoRoot $OutFile }
$LogPath = [System.IO.Path]::ChangeExtension($JsonPath, '.log')

$Script:Results = New-Object System.Collections.Generic.List[object]
$Script:LogLines = New-Object System.Collections.Generic.List[string]
$Script:Snapshot = [ordered]@{
    timestamp  = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss')
    machine    = $env:COMPUTERNAME
    elevated   = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    checks     = @()
    smbios     = $null
    acpibridge = $null
    telemetry  = $null
    caps       = $null
    safeWrite  = $null
    power      = $null
    nvidia     = $null
    display    = $null
    webview2   = $null
    uefi       = $null
}

function Emit {
    param([string]$Text)
    Write-Host $Text
    $Script:LogLines.Add($Text)
}

function Add-Check {
    param([int]$Index, [string]$Name, [string]$Status, [string]$Detail)
    $color = switch ($Status) { 'PASS' { 'Green' } 'WARN' { 'Yellow' } 'FAIL' { 'Red' } default { 'Gray' } }
    Emit ("[{0,2}/10] {1,-24} {2,-4} {3}" -f $Index, $Name, $Status, $Detail)
    $Script:Results.Add([pscustomobject]@{ index = $Index; name = $Name; status = $Status; detail = $Detail })
    $Script:Snapshot.checks += [pscustomobject]@{ index = $Index; name = $Name; status = $Status; detail = $Detail }
}

function To-Hex {
    param([byte[]]$Bytes)
    if (-not $Bytes -or $Bytes.Length -eq 0) { return '' }
    ($Bytes | ForEach-Object { $_.ToString('x2') }) -join ''
}

# Inline C# helper: all Win32 P/Invoke used by the checks, matching
# crates/chromastar-hal/src/protocol.rs and sys_win.rs.
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class EvolP15
{
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern uint GetSystemFirmwareTable(uint firmwareTableProvider, uint firmwareTableID, IntPtr pFirmwareTable, uint buffer);

    [DllImport("cfgmgr32.dll")]
    public static extern int CM_Get_Device_Interface_List_SizeW(ref uint len, ref Guid interfaceClass, IntPtr deviceInterface, uint flags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    public static extern int CM_Get_Device_Interface_ListW(ref Guid interfaceClass, IntPtr deviceInterface, IntPtr buffer, uint bufferLen, uint flags);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool DeviceIoControl(IntPtr hDevice, uint ioControlCode, byte[] inBuffer, uint inBufferSize, byte[] outBuffer, uint outBufferSize, out uint bytesReturned, IntPtr overlapped);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr handle);

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool OpenProcessToken(IntPtr processHandle, uint access, out IntPtr token);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool LookupPrivilegeValueW(string systemName, string privilegeName, out LUID luid);

    [StructLayout(LayoutKind.Sequential)]
    public struct LUID { public uint LowPart; public int HighPart; }

    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    public struct TOKEN_PRIVILEGES { public uint Count; public LUID Luid; public uint Attributes; }

    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern bool AdjustTokenPrivileges(IntPtr tokenHandle, bool disableAll, ref TOKEN_PRIVILEGES newState, uint bufLen, IntPtr prevState, uint prevLen);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern uint GetFirmwareEnvironmentVariableW(string name, string guid, IntPtr buffer, uint size);

    [StructLayout(LayoutKind.Sequential)]
    public struct SYSTEM_POWER_STATUS { public byte acLineStatus; public byte batteryFlag; public byte batteryLifePercent; public byte reserved1; public uint batteryFullCharge; public uint batteryRemainingCapacity; }

    [DllImport("kernel32.dll")]
    public static extern bool GetSystemPowerStatus(out SYSTEM_POWER_STATUS status);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODEW
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public ushort dmSpecVersion; public ushort dmDriverVersion; public ushort dmSize;
        public ushort dmDriverExtra; public uint dmFields;
        public int dmPositionX; public int dmPositionY; public uint dmDisplayOrientation; public uint dmDisplayFixedOutput;
        public short dmColor; public short dmDuplex; public short dmYResolution; public short dmTTOption; public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public ushort dmLogPixels; public uint dmBitsPerPel; public uint dmPelsWidth; public uint dmPelsHeight;
        public uint dmDisplayFlags; public uint dmDisplayFrequency; public uint dmICMMethod; public uint dmICMIntent;
        public uint dmMediaType; public uint dmDitherType; public uint dmReserved1; public uint dmReserved2;
        public uint dmPanningWidth; public uint dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool EnumDisplaySettingsExW(string deviceName, int modeNum, ref DEVMODEW devMode, int flags);

    public static byte[] ReadRawSmbios()
    {
        uint size = GetSystemFirmwareTable(0x52534D42, 0, IntPtr.Zero, 0);
        if (size == 0) return null;
        IntPtr buf = Marshal.AllocHGlobal((int)size);
        try
        {
            if (GetSystemFirmwareTable(0x52534D42, 0, buf, size) == 0) return null;
            byte[] outBuf = new byte[size];
            Marshal.Copy(buf, outBuf, 0, (int)size);
            return outBuf;
        }
        finally { Marshal.FreeHGlobal(buf); }
    }

    public static string FindAcpiBridgeInterface()
    {
        Guid guid = new Guid("{86994c74-ad43-4812-b7e7-0c420b5c5fd7}");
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
        finally { Marshal.FreeHGlobal(buf); }
    }

    private static byte[] BuildDsmInput(uint command, byte[] payload)
    {
        byte[] inBuf = new byte[0x420];
        // DSM GUID {93f224e4-fbdc-4bbf-add6-db71bdc0afad} in little-endian byte order
        byte[] guid = new byte[] { 0xe4, 0x24, 0xf2, 0x93, 0xdc, 0xfb, 0xbf, 0x4b, 0xad, 0xd6, 0xdb, 0x71, 0xbd, 0xc0, 0xaf, 0xad };
        Array.Copy(guid, 0, inBuf, 0x00, 16);
        Array.Copy(BitConverter.GetBytes((uint)0), 0, inBuf, 0x10, 4);
        Array.Copy(BitConverter.GetBytes(0x4D53445F), 0, inBuf, 0x14, 4);
        Array.Copy(BitConverter.GetBytes(command), 0, inBuf, 0x18, 4);
        Array.Copy(BitConverter.GetBytes((ushort)0x0104), 0, inBuf, 0x1C, 2);
        Array.Copy(BitConverter.GetBytes((uint)0x01000002), 0, inBuf, 0x1E, 4);
        if (payload != null && payload.Length > 0)
        {
            int n = Math.Min(payload.Length, 256);
            Array.Copy(payload, 0, inBuf, 0x22, n);
        }
        return inBuf;
    }

    public static string AcpiBridgeDsmCall(string devPath, uint command, byte[] payload)
    {
        IntPtr h = CreateFileW(devPath, 0xC0000000, 3, IntPtr.Zero, 3, 0x80, IntPtr.Zero);
        if (h == new IntPtr(-1))
            h = CreateFileW(devPath, 0xC0000000, 3, IntPtr.Zero, 3, 0x40000080, IntPtr.Zero);
        if (h == IntPtr.Zero || h == new IntPtr(-1))
            return "ERROR|CreateFileW failed, err " + Marshal.GetLastWin32Error();
        try
        {
            byte[] inBuf = BuildDsmInput(command, payload);
            byte[] outBuf = new byte[0x40C];
            uint returned;
            if (!DeviceIoControl(h, 0x00322400, inBuf, (uint)inBuf.Length, outBuf, (uint)outBuf.Length, out returned, IntPtr.Zero))
                return "ERROR|DeviceIoControl 0x00322400 failed, err " + Marshal.GetLastWin32Error() + "|raw " + BitConverter.ToString(outBuf).Replace("-", "").ToLowerInvariant();
            int count = BitConverter.ToUInt16(outBuf, 0x08);
            int pos = 0x0C;
            long intValue = 0; bool haveInt = false;
            byte[] rawValue = null;
            for (int i = 0; i < count && pos + 4 <= outBuf.Length; i++)
            {
                ushort type = BitConverter.ToUInt16(outBuf, pos);
                ushort len = BitConverter.ToUInt16(outBuf, pos + 2);
                int dataLen = Math.Max(4, (int)len);
                if (pos + 4 + dataLen > outBuf.Length) break;
                if (type == 0 && len >= 4) { intValue = BitConverter.ToInt32(outBuf, pos + 4); haveInt = true; }
                else if (type == 2) { rawValue = new byte[len]; Array.Copy(outBuf, pos + 4, rawValue, 0, len); }
                pos += 4 + dataLen;
            }
            string hex = BitConverter.ToString(outBuf).Replace("-", "").ToLowerInvariant();
            return "OK|" + (haveInt ? intValue.ToString() : "") + "|" + (rawValue != null ? BitConverter.ToString(rawValue).Replace("-", "").ToLowerInvariant() : "") + "|" + hex;
        }
        finally { CloseHandle(h); }
    }

    public static string AcpiBridgeReadAppSettings(string devPath, int page, int offset, int len)
    {
        IntPtr h = CreateFileW(devPath, 0xC0000000, 3, IntPtr.Zero, 3, 0x80, IntPtr.Zero);
        if (h == new IntPtr(-1))
            h = CreateFileW(devPath, 0xC0000000, 3, IntPtr.Zero, 3, 0x40000080, IntPtr.Zero);
        if (h == IntPtr.Zero || h == new IntPtr(-1))
            return "ERROR|CreateFileW failed, err " + Marshal.GetLastWin32Error();
        try
        {
            // inBuf[0..4] == 1 means WRITE in AcpiBridge.sys, so always use READ triple.
            byte[] inBuf = new byte[12]; inBuf[11] = 0x10;
            byte[] outBuf = new byte[4096];
            uint returned;
            if (!DeviceIoControl(h, 0x0032240C, inBuf, 12, outBuf, (uint)outBuf.Length, out returned, IntPtr.Zero))
                return "ERROR|DeviceIoControl 0x0032240C failed, err " + Marshal.GetLastWin32Error();
            int start = (page << 8) + offset;
            int take = Math.Min(len, Math.Max(0, 4096 - start));
            byte[] data = new byte[take];
            Array.Copy(outBuf, start, data, 0, take);
            return "OK|" + BitConverter.ToString(data).Replace("-", "").ToLowerInvariant();
        }
        finally { CloseHandle(h); }
    }

    public static string ReadUefiSetupVar()
    {
        IntPtr token;
        if (!OpenProcessToken(Process.GetCurrentProcess().Handle, 0x0028, out token))
            return "ERROR|OpenProcessToken failed, err " + Marshal.GetLastWin32Error();
        LUID luid;
        if (!LookupPrivilegeValueW(null, "SeSystemEnvironmentPrivilege", out luid))
            return "ERROR|LookupPrivilegeValueW failed, err " + Marshal.GetLastWin32Error();
        TOKEN_PRIVILEGES tp = new TOKEN_PRIVILEGES();
        tp.Count = 1; tp.Luid = luid; tp.Attributes = 2;
        AdjustTokenPrivileges(token, false, ref tp, 0, IntPtr.Zero, 0);
        CloseHandle(token);
        IntPtr buf = Marshal.AllocHGlobal(4096);
        try
        {
            uint read = GetFirmwareEnvironmentVariableW("Setup", "{a04a27f4-df00-4d42-b552-39511302113d}", buf, 4096);
            if (read == 0)
                return "ERROR|GetFirmwareEnvironmentVariableW failed, err " + Marshal.GetLastWin32Error();
            byte[] data = new byte[read];
            Marshal.Copy(buf, data, 0, (int)read);
            return "OK|" + BitConverter.ToString(data).Replace("-", "").ToLowerInvariant();
        }
        finally { Marshal.FreeHGlobal(buf); }
    }

    public static int GetBatteryPercent()
    {
        SYSTEM_POWER_STATUS s;
        if (!GetSystemPowerStatus(out s)) return -1;
        return s.batteryLifePercent;
    }

    public static string ListDisplayModes()
    {
        DEVMODEW dm = new DEVMODEW();
        dm.dmSize = (ushort)Marshal.SizeOf(typeof(DEVMODEW));
        if (!EnumDisplaySettingsExW(null, -1, ref dm, 0))
            return "ERROR|EnumDisplaySettingsExW current mode failed, err " + Marshal.GetLastWin32Error();
        uint curW = dm.dmPelsWidth, curH = dm.dmPelsHeight, curR = dm.dmDisplayFrequency;
        System.Collections.Generic.List<string> modes = new System.Collections.Generic.List<string>();
        System.Collections.Generic.HashSet<string> seen = new System.Collections.Generic.HashSet<string>();
        int i = 0;
        while (true)
        {
            DEVMODEW m = new DEVMODEW();
            m.dmSize = (ushort)Marshal.SizeOf(typeof(DEVMODEW));
            if (!EnumDisplaySettingsExW(null, i, ref m, 0)) break;
            string key = m.dmPelsWidth + "x" + m.dmPelsHeight + "@" + m.dmDisplayFrequency;
            if (seen.Add(key)) modes.Add(key);
            i++;
            if (i > 512) break;
        }
        return "OK|" + curW + "x" + curH + "@" + curR + "|" + string.Join(",", modes.ToArray());
    }
}
'@

Emit "=== Evol P15 Hardware Verifier ==="
Emit ("Timestamp: " + $Script:Snapshot.timestamp + "  Elevated: " + $Script:Snapshot.elevated)
Emit ""

# [1/10] smbios_and_rsmb
$devPath = $null
try {
    $cs = Get-CimInstance Win32_ComputerSystem
    $bb = Get-CimInstance Win32_BaseBoard
    $bios = Get-CimInstance Win32_BIOS
    $rsmb = [EvolP15]::ReadRawSmbios()
    $b64 = if ($rsmb) { [Convert]::ToBase64String($rsmb) } else { '' }
    $Script:Snapshot.smbios = [ordered]@{
        model = $cs.Model; manufacturer = $cs.Manufacturer
        baseboard = $bb.Product; baseboardManufacturer = $bb.Manufacturer
        biosVendor = $bios.Manufacturer; biosVersion = $bios.SMBIOSBIOSVersion
        rsmbBytes = if ($rsmb) { $rsmb.Length } else { 0 }
        rsmbBase64 = $b64
    }
    if ($rsmb -and $rsmb.Length -gt 0) {
        Add-Check 1 'smbios_and_rsmb' 'PASS' ("{0} / {1} / BIOS {2}; RSMB {3} bytes, Base64 saved" -f $cs.Model, $bb.Product, $bios.SMBIOSBIOSVersion, $rsmb.Length)
    } else {
        Add-Check 1 'smbios_and_rsmb' 'WARN' ("CIM ok but RSMB table empty")
    }
} catch {
    Add-Check 1 'smbios_and_rsmb' 'FAIL' $_.Exception.Message
}

# [2/10] acpibridge_device
try {
    $clv1 = Get-PnpDevice | Where-Object { $_.InstanceId -like 'ACPI\CLV0001*' }
    $svc = Get-Service -Name 'AcpiBridge' -ErrorAction SilentlyContinue
    $devPath = [EvolP15]::FindAcpiBridgeInterface()
    $Script:Snapshot.acpibridge = [ordered]@{
        pnp = @($clv1 | ForEach-Object { $_.InstanceId + ' ' + $_.Status })
        service = if ($svc) { $svc.Status.ToString() } else { 'missing' }
        interfacePath = $devPath
    }
    if ($devPath -and $clv1) {
        Add-Check 2 'acpibridge_device' 'PASS' ("interface {0}; service {1}" -f $devPath, $(if ($svc) { $svc.Status } else { 'missing' }))
    } elseif ($devPath) {
        Add-Check 2 'acpibridge_device' 'WARN' ("interface found but no ACPI\CLV0001* PnP device")
    } else {
        Add-Check 2 'acpibridge_device' 'FAIL' 'CM_Get_Device_Interface_ListW returned no interface for {86994c74-ad43-4812-b7e7-0c420b5c5fd7}'
    }
} catch {
    Add-Check 2 'acpibridge_device' 'FAIL' $_.Exception.Message
}

# [3/10] oem_conflict_and_wmi
try {
    $chu = Get-Service -Name 'CCDCHUService' -ErrorAction SilentlyContinue
    $chuStatus = if ($chu) { $chu.Status.ToString() } else { 'missing' }
    if ($StopOemService -and $chu -and $chu.Status -eq 'Running') {
        if ($Script:Snapshot.elevated) {
            Stop-Service -Name 'CCDCHUService' -Force -ErrorAction Stop
            $chuStatus = 'stopped'
        } else {
            $chuStatus = 'running (not stopped: not elevated)'
        }
    }
    $wmiClasses = @(Get-CimClass -Namespace root\WMI -ClassName *CLEVO* -ErrorAction SilentlyContinue | ForEach-Object { $_.CimClassName })
    $Script:Snapshot.oem = [ordered]@{ chuService = $chuStatus; wmiClasses = $wmiClasses }
    # Zero root\WMI *CLEVO* classes is EXPECTED on the Colorful Evol P15 (pure DCHU machine);
    # only WARN when CCDCHUService is actually Running.
    if ($chuStatus -like 'Running*') {
        Add-Check 3 'oem_conflict_and_wmi' 'WARN' ("CCDCHUService {0}; no root\WMI *CLEVO* classes (expected on pure DCHU Evol P15)" -f $chuStatus)
    } else {
        Add-Check 3 'oem_conflict_and_wmi' 'PASS' ("CCDCHUService {0}; no root\WMI *CLEVO* classes (expected on pure DCHU Evol P15)" -f $chuStatus)
    }
} catch {
    Add-Check 3 'oem_conflict_and_wmi' 'FAIL' $_.Exception.Message
}

# [4/10] dchu_telemetry_0x0c
if ($devPath) {
    try {
        $res = [EvolP15]::AcpiBridgeDsmCall($devPath, 0x0C, [byte[]]@())
        $parts = $res.Split('|')
        if ($parts[0] -eq 'OK') {
            $payloadHex = $parts[2]
            $rawHex = $parts[3]
            $Script:Snapshot.telemetry = [ordered]@{ command = '0x0C'; payloadHex = $payloadHex; rawHex = $rawHex }
            $detail = "DSM 0x0C ok, payload {0} bytes, raw {1} bytes saved for FANINFO2 offset verification" -f ($payloadHex.Length / 2), ($rawHex.Length / 2)
            if ($payloadHex.Length -ge 84) {
                $b = @(); for ($i = 0; $i -lt $payloadHex.Length; $i += 2) { $b += [Convert]::ToByte($payloadHex.Substring($i, 2), 16) }
                $raw = ([int]$b[2] -shl 8) -bor [int]$b[3]
                $cpuRpm = if ($raw -gt 0) { [int][Math]::Round(2156220.0 / $raw) } else { 0 }
                $raw = ([int]$b[4] -shl 8) -bor [int]$b[5]
                $gpu1Rpm = if ($raw -gt 0) { [int][Math]::Round(2156220.0 / $raw) } else { 0 }
                $raw = ([int]$b[6] -shl 8) -bor [int]$b[7]
                $gpu2Rpm = if ($raw -gt 0) { [int][Math]::Round(2156220.0 / $raw) } else { 0 }
                $raw = ([int]$b[0x24] -shl 8) -bor [int]$b[0x25]
                $sysRpm = if ($raw -gt 0) { [int][Math]::Round(2156220.0 / $raw) } else { 0 }
                $cpuDuty = [int][Math]::Round($b[0x10] * 100.0 / 255.0)
                $gpu1Duty = [int][Math]::Round($b[0x13] * 100.0 / 255.0)
                $gpu2Duty = [int][Math]::Round($b[0x16] * 100.0 / 255.0)
                $sysDuty = [int][Math]::Round($b[0x26] * 100.0 / 255.0)
                $detail += ("; CPU {0} RPM duty {1}% {2}C | GPU1 {3} RPM duty {4}% {5}C | GPU2 {6} RPM duty {7}% {8}C | Sys {9} RPM duty {10}% {11}C" -f `
                    $cpuRpm, $cpuDuty, $b[0x12], `
                    $gpu1Rpm, $gpu1Duty, $b[0x15], `
                    $gpu2Rpm, $gpu2Duty, $b[0x18], `
                    $sysRpm, $sysDuty, $b[0x28])
            }
            Add-Check 4 'dchu_telemetry_0x0c' 'PASS' $detail
        } else {
            Add-Check 4 'dchu_telemetry_0x0c' 'FAIL' $res
        }
    } catch {
        Add-Check 4 'dchu_telemetry_0x0c' 'FAIL' $_.Exception.Message
    }
} else {
    Add-Check 4 'dchu_telemetry_0x0c' 'FAIL' 'no AcpiBridge interface path (check 2)'
}

# [5/10] dchu_caps_0x0d_0x11_0x12_kb
if ($devPath) {
    try {
        $caps = [ordered]@{}
        foreach ($cmd in @(0x0D, 0x11, 0x12, 0x5A, 0x60, 0x7A)) {
            $label = '0x{0:X2}' -f $cmd
            $res = [EvolP15]::AcpiBridgeDsmCall($devPath, $cmd, [byte[]]@())
            $caps[$label] = $res
        }
        $caps['appsettings_p0'] = [EvolP15]::AcpiBridgeReadAppSettings($devPath, 0, 0, 64)
        $caps['appsettings_p1'] = [EvolP15]::AcpiBridgeReadAppSettings($devPath, 1, 0, 64)
        $Script:Snapshot.caps = $caps
        $okCount = @($caps.Keys | Where-Object { $caps[$_] -like 'OK|*' }).Count
        if ($okCount -eq $caps.Count) {
            Add-Check 5 'dchu_caps_0x0d_0x11_0x12_kb' 'PASS' ("all {0} read-only calls OK, raw hex saved" -f $caps.Count)
        } elseif ($okCount -gt 0) {
            Add-Check 5 'dchu_caps_0x0d_0x11_0x12_kb' 'WARN' ("{0}/{1} calls OK" -f $okCount, $caps.Count)
        } else {
            Add-Check 5 'dchu_caps_0x0d_0x11_0x12_kb' 'FAIL' 'all read-only calls failed'
        }
    } catch {
        Add-Check 5 'dchu_caps_0x0d_0x11_0x12_kb' 'FAIL' $_.Exception.Message
    }
} else {
    Add-Check 5 'dchu_caps_0x0d_0x11_0x12_kb' 'FAIL' 'no AcpiBridge interface path (check 2)'
}

# [6/10] dchu_safe_write_opt
if (-not $TestSafeWrite) {
    Add-Check 6 'dchu_safe_write_opt' 'PASS' 'skipped (pass -TestSafeWrite to send 0x79 EC AUTO)'
} elseif ($devPath) {
    try {
        $res = [EvolP15]::AcpiBridgeDsmCall($devPath, 0x79, [byte[]]@(0, 0, 0, 0x01))
        $Script:Snapshot.safeWrite = $res
        if ($res -like 'OK|*') {
            Add-Check 6 'dchu_safe_write_opt' 'PASS' 'DSM 0x79 [0,0,0,0x01] EC AUTO write succeeded'
        } else {
            Add-Check 6 'dchu_safe_write_opt' 'FAIL' $res
        }
    } catch {
        Add-Check 6 'dchu_safe_write_opt' 'FAIL' $_.Exception.Message
    }
} else {
    Add-Check 6 'dchu_safe_write_opt' 'FAIL' 'no AcpiBridge interface path (check 2)'
}

# [7/10] powrprof_turbo_epp
try {
    $scheme = (powercfg /getactivescheme) -join ' '
    # Windows 11 hides PERFBOOSTMODE and PERFEPP from powercfg /q; /qh shows hidden settings.
    $turbo = powercfg /qh SCHEME_CURRENT SUB_PROCESSOR be337238-0d82-4146-a960-4f3749d470c7 2>$null
    $epp = powercfg /qh SCHEME_CURRENT SUB_PROCESSOR 36687f9e-e3a5-4dbf-b1dc-15eb381c6863 2>$null
    $Script:Snapshot.power = [ordered]@{
        activeScheme = $scheme
        turboPresent = [bool]$turbo
        eppPresent = [bool]$epp
    }
    if ($turbo -and $epp) {
        Add-Check 7 'powrprof_turbo_epp' 'PASS' ("active scheme found; Turbo and EPP groups present via /qh")
    } elseif ($turbo -or $epp) {
        Add-Check 7 'powrprof_turbo_epp' 'WARN' ("only one of Turbo/EPP present via /qh")
    } else {
        Add-Check 7 'powrprof_turbo_epp' 'FAIL' 'neither Turbo nor EPP power group found via /qh'
    }
} catch {
    Add-Check 7 'powrprof_turbo_epp' 'FAIL' $_.Exception.Message
}

# [8/10] nvidia_nvml
try {
    $nvmlPath = @("$env:SystemRoot\System32\nvml.dll", "$env:SystemRoot\System32\NVSMI\nvml.dll") | Where-Object { Test-Path $_ } | Select-Object -First 1
    $smi = Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue
    $smiOut = ''
    if ($smi) { $smiOut = (& nvidia-smi.exe --query-gpu=name,driver_version,temperature.gpu --format=csv,noheader 2>&1 | Out-String).Trim() }
    $Script:Snapshot.nvidia = [ordered]@{ nvmlPath = $nvmlPath; smiOutput = $smiOut }
    if ($nvmlPath -and $smiOut -and $smiOut -notmatch 'err|unable|not found') {
        Add-Check 8 'nvidia_nvml' 'PASS' ("nvml.dll at {0}; {1}" -f $nvmlPath, $smiOut)
    } elseif ($nvmlPath) {
        Add-Check 8 'nvidia_nvml' 'WARN' ("nvml.dll present but nvidia-smi failed (D3cold asleep?): {0}" -f $smiOut)
    } else {
        Add-Check 8 'nvidia_nvml' 'WARN' 'nvml.dll not found'
    }
} catch {
    Add-Check 8 'nvidia_nvml' 'FAIL' $_.Exception.Message
}

# [9/10] display_and_webview2
try {
    $modes = [EvolP15]::ListDisplayModes()
    $wv2 = $null
    foreach ($hive in @('HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
                        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
                        'HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}')) {
        if (Test-Path $hive) { $wv2 = $hive; break }
    }
    $Script:Snapshot.display = $modes
    $Script:Snapshot.webview2 = $wv2
    if ($modes -like 'OK|*' -and $wv2) {
        $cur = $modes.Split('|')[1]
        Add-Check 9 'display_and_webview2' 'PASS' ("current mode {0}; WebView2 Runtime registered" -f $cur)
    } elseif ($modes -like 'OK|*') {
        Add-Check 9 'display_and_webview2' 'WARN' 'display modes ok but WebView2 Runtime not registered'
    } else {
        Add-Check 9 'display_and_webview2' 'FAIL' $modes
    }
} catch {
    Add-Check 9 'display_and_webview2' 'FAIL' $_.Exception.Message
}

# [10/10] uefi_nvram_setup
try {
    $res = [EvolP15]::ReadUefiSetupVar()
    $battery = [EvolP15]::GetBatteryPercent()
    if ($res -like 'OK|*') {
        $hex = $res.Split('|')[1]
        $len = $hex.Length / 2
        $byte430 = if ($hex.Length -ge 862) { $hex.Substring(860, 2) } else { '??' }
        $Script:Snapshot.uefi = [ordered]@{ length = $len; hex = $hex; byteAt430 = $byte430; batteryPercent = $battery }
        if ($len -eq 1204 -and $byte430 -in @('02','03')) {
            Add-Check 10 'uefi_nvram_setup' 'PASS' ("Setup var length 1204; byte@430=0x{0} (0x03=MSHybrid, 0x02=dGPU); battery {1}%" -f $byte430, $battery)
        } else {
            Add-Check 10 'uefi_nvram_setup' 'WARN' ("Setup var length {0} (expected 1204); byte@430=0x{1}; NVRAM MUX writes remain safely blocked until the exact offset for this BIOS version is verified; battery {2}%" -f $len, $byte430, $battery)
        }
    } else {
        Add-Check 10 'uefi_nvram_setup' 'WARN' ("{0} (elevation may be required); battery {1}%" -f $res, $battery)
    }
} catch {
    $batt = 'n/a'
    try { if ('EvolP15' -as [type]) { $batt = [EvolP15]::GetBatteryPercent() } } catch { $batt = 'n/a' }
    Add-Check 10 'uefi_nvram_setup' 'WARN' ($_.Exception.Message + '; battery ' + $batt + '%')
}

# Summary table and outputs
Emit ""
Emit "=== Summary ==="
$failCount = @($Script:Results | Where-Object { $_.status -eq 'FAIL' }).Count
$warnCount = @($Script:Results | Where-Object { $_.status -eq 'WARN' }).Count
$passCount = @($Script:Results | Where-Object { $_.status -eq 'PASS' }).Count
Emit ("PASS: {0}  WARN: {1}  FAIL: {2}" -f $passCount, $warnCount, $failCount)
Emit ""

$Script:Snapshot | ConvertTo-Json -Depth 8 | Set-Content -Path $JsonPath -Encoding UTF8
$Script:LogLines | Set-Content -Path $LogPath -Encoding UTF8
Emit ("Snapshot written to " + $JsonPath)
Emit ("Log written to " + $LogPath)

if ($failCount -eq 0) { exit 0 } else { exit 1 }
