# Phase 0 live-machine probe for Evol P15. Read-only: no writes, no mutations.
# Run on Windows; elevation is optional (only the UEFI NVRAM probe benefits).
# Outputs a summary to stdout and saves phase0-probe-report.txt.

$ErrorActionPreference = 'Continue'
$ReportPath = Join-Path (Get-Location) 'phase0-probe-report.txt'
$Lines = New-Object System.Collections.Generic.List[string]

function Emit {
    param([string]$Text)
    Write-Host $Text
    $Lines.Add($Text)
}

Emit "=== ChromaStar Phase 0 Probe (Evol P15) ==="
Emit ("Timestamp: " + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
Emit ("Elevated: " + $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))
Emit ""

Emit "--- SMBIOS ---"
try {
    $cs = Get-CimInstance Win32_ComputerSystem
    Emit ("SystemProductName: " + $cs.Model)
    Emit ("Manufacturer: " + $cs.Manufacturer)
    $bb = Get-CimInstance Win32_BaseBoard
    Emit ("BaseBoardProduct: " + $bb.Product)
    Emit ("BaseBoardManufacturer: " + $bb.Manufacturer)
    $bios = Get-CimInstance Win32_BIOS
    Emit ("BIOSVendor: " + $bios.Manufacturer)
    Emit ("BIOSVersion: " + $bios.SMBIOSBIOSVersion)
    Emit ("BIOSReleaseDate: " + $bios.ReleaseDate)
} catch {
    Emit ("SMBIOS probe failed: " + $_.Exception.Message)
}
Emit ""

Emit "--- ACPI\CLV* PnP devices ---"
try {
    $clv = Get-PnpDevice | Where-Object { $_.InstanceId -like 'ACPI\CLV*' }
    if (-not $clv) {
        Emit "No ACPI\CLV* devices found."
    }
    foreach ($d in $clv) {
        Emit ("Device: " + $d.InstanceId + " | FriendlyName: " + $d.FriendlyName + " | Status: " + $d.Status)
        $drv = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_DriverVersion' -ErrorAction SilentlyContinue
        if ($drv) { Emit ("  DriverVersion: " + $drv.Data) }
        $inf = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue
        if ($inf) { Emit ("  DriverInf: " + $inf.Data) }
    }
} catch {
    Emit ("PnP probe failed: " + $_.Exception.Message)
}
Emit ""

Emit "--- Services ---"
foreach ($svc in @('AcpiBridge', 'CCDCHUService')) {
    try {
        $s = Get-Service -Name $svc -ErrorAction Stop
        Emit ($svc + ": Status=" + $s.Status + " StartType=" + $s.StartType)
    } catch {
        Emit ($svc + ": not found (" + $_.Exception.Message + ")")
    }
}
Emit ""

Emit "--- root\WMI classes matching *CLEVO* ---"
try {
    $classes = Get-CimClass -Namespace root\WMI -ClassName *CLEVO* -ErrorAction Stop
    if (-not $classes) { Emit "No *CLEVO* classes in root\WMI." }
    foreach ($c in $classes) { Emit ("Class: " + $c.CimClassName) }
} catch {
    Emit ("root\WMI probe failed: " + $_.Exception.Message)
}
Emit ""

Emit "--- NVIDIA presence ---"
$nvmlPaths = @(
    "$env:SystemRoot\System32\nvml.dll",
    "$env:SystemRoot\System32\NVSMI\nvml.dll"
)
foreach ($p in $nvmlPaths) {
    Emit ("nvml.dll " + $p + ": " + (Test-Path $p))
}
$smi = Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue
if ($smi) { Emit ("nvidia-smi.exe: " + $smi.Source) } else { Emit "nvidia-smi.exe: not on PATH" }
Emit ""

Emit "--- Power scheme ---"
try {
    $scheme = powercfg /getactivescheme
    Emit ("ActiveScheme: " + ($scheme -join ' '))
} catch {
    Emit ("powercfg probe failed: " + $_.Exception.Message)
}
$boostGuid = 'be337238-0d82-4146-a960-4f3749d470c7'
try {
    $boost = powercfg /query $boostGuid
    Emit ("BoostModeQuery (" + $boostGuid + "):")
    foreach ($line in $boost) { Emit ("  " + $line.Trim()) }
} catch {
    Emit ("Boost mode query failed: " + $_.Exception.Message)
}
Emit ""

Emit "--- UEFI Setup variable probe (read-only) ---"
try {
    Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class NvramProbe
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
            tp.Attributes = 2; // SE_PRIVILEGE_ENABLED
            return AdjustTokenPrivileges(token, false, ref tp, 0, IntPtr.Zero, 0);
        }
        finally
        {
            CloseHandle(token);
        }
    }
}
'@
    [NvramProbe]::EnableSeSystemEnvironmentPrivilege() | Out-Null
    $setupGuid = '{a04a27f4-df00-4d42-b552-39511302113d}'
    $cap = 4096
    $buf = [Runtime.InteropServices.Marshal]::AllocHGlobal($cap)
    try {
        $read = [NvramProbe]::GetFirmwareEnvironmentVariableW('Setup', $setupGuid, $buf, [uint32]$cap)
        if ($read -eq 0) {
            Emit ("Setup variable read failed (err " + [Runtime.InteropServices.Marshal]::GetLastWin32Error() + "). Elevation may be required.")
        } else {
            Emit ("Setup variable byte length: " + $read + " (expect 1204)")
            if ($read -gt 430) {
                $b430 = [Runtime.InteropServices.Marshal]::ReadByte($buf, 430)
                Emit ("Byte at offset 430: 0x{0:X2} (0x03=MSHybrid, 0x02=dGPU)" -f $b430)
            }
        }
    } finally {
        [Runtime.InteropServices.Marshal]::FreeHGlobal($buf)
    }
} catch {
    Emit ("UEFI probe failed: " + $_.Exception.Message)
}
Emit ""

Emit "=== End of probe ==="
Set-Content -Path $ReportPath -Value $Lines -Encoding UTF8
Write-Host ("Report saved to " + $ReportPath)