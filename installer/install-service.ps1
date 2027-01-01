#Requires -RunAsAdministrator
<#
ChromaStar installer.
Installs the ChromaStarSvc Windows service, copies binaries and assets,
disables the conflicting OEM CCDCHUService, and registers the UI logon task.
#>
[CmdletBinding()]
param(
    [string]$InstallDir = "$env:ProgramFiles\ChromaStar",
    [switch]$KeepOemService
)

$ErrorActionPreference = 'Stop'

$ServiceName = 'ChromaStarSvc'
$OemServiceName = 'CCDCHUService'
$TaskName = 'ChromaStarUI'
$DataDir = Join-Path $env:ProgramData 'ChromaStar'
$SrcDir = Split-Path -Parent $PSScriptRoot

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}
if (-not (Test-Admin)) {
    throw 'Administrator elevation required. Re-run from an elevated PowerShell.'
}

# WHQL driver check: AcpiBridge (ACPI\CLV0001) must be present. Never disable it.
$driver = Get-CimInstance Win32_SystemDriver -Filter "Name='AcpiBridge'" -ErrorAction SilentlyContinue
if (-not $driver) {
    throw 'WHQL driver AcpiBridge (ACPI\CLV0001) is not installed. Install the driver package first.'
}
Write-Host "AcpiBridge driver found: State=$($driver.State), StartMode=$($driver.StartMode)"

# OEM conflict: CCDCHUService (ACPI\CLV0002) also writes the EC. Disable it unless asked to keep.
if (-not $KeepOemService) {
    $oem = Get-Service -Name $OemServiceName -ErrorAction SilentlyContinue
    if ($oem) {
        if ($oem.Status -ne 'Stopped') {
            Stop-Service -Name $OemServiceName -Force
        }
        Set-Service -Name $OemServiceName -StartupType Disabled
        Write-Host "OEM service $OemServiceName stopped and disabled."
    } else {
        Write-Warning "OEM service $OemServiceName not found; nothing to disable."
    }
    # Remove known OEM Control Center / hotkey AppX packages (never touches AcpiBridge.sys).
    $oemPackages = Get-AppxPackage -AllUsers -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match 'CLEVOCO\.FnhotkeysandOSD|ControlCenter30|FanSpeedSetting' }
    foreach ($pkg in $oemPackages) {
        try {
            Remove-AppxPackage -Package $pkg.PackageFullName -AllUsers -ErrorAction Stop
            Write-Host "Removed OEM AppX: $($pkg.PackageFullName)"
        } catch {
            Write-Warning "Could not remove OEM AppX $($pkg.PackageFullName): $($_.Exception.Message)"
        }
    }
} else {
    Write-Warning '-KeepOemService given: CCDCHUService left as-is. EC write conflicts are possible.'
}

# Copy payload.
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
foreach ($exe in 'chromastar-svc.exe', 'chromastar-ui.exe', 'chromastar-cli.exe') {
    $src = Join-Path $SrcDir $exe
    if (-not (Test-Path $src)) {
        $src = Join-Path $SrcDir (Join-Path 'target\release' $exe)
    }
    if (-not (Test-Path $src)) {
        throw "Missing binary $exe (checked $SrcDir and $SrcDir\target\release). Build with 'cargo build --release --workspace' or extract a release bundle first."
    }
    Copy-Item $src $InstallDir -Force
}
foreach ($folder in 'boards', 'web') {
    $dstFolder = Join-Path $InstallDir $folder
    if (Test-Path $dstFolder) {
        Remove-Item -Recurse -Force $dstFolder
    }
    Copy-Item (Join-Path $SrcDir $folder) $dstFolder -Recurse -Force
}

# Service registration (New-Service defaults to LocalSystem on PowerShell 5.1).
$binPath = '"{0}\chromastar-svc.exe" --board "{0}\boards\evol-p15.json" --web-dir "{0}\web"' -f $InstallDir
if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    & sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 2
}
New-Service -Name $ServiceName -BinaryPathName $binPath `
    -DisplayName 'ChromaStar Service' -Description 'ChromaStar EC control service' `
    -StartupType Automatic
& sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/10000 | Out-Null
Start-Service -Name $ServiceName
Write-Host "Service $ServiceName installed and started."

# UI logon task (runs unprivileged at interactive logon, including on battery and with no timeout).
$action = New-ScheduledTaskAction -Execute "$InstallDir\chromastar-ui.exe" `
    -Argument '--start-minimized'
$trigger = New-ScheduledTaskTrigger -AtLogOn
$principal = New-ScheduledTaskPrincipal -GroupId 'BUILTIN\Users' -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger `
    -Principal $principal -Settings $settings -Force | Out-Null
Write-Host "Scheduled task $TaskName registered for interactive logon."

Write-Host "ChromaStar installed to $InstallDir"
