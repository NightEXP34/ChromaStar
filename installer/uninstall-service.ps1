#Requires -RunAsAdministrator
<#
ChromaStar uninstaller.
Removes the service, UI process, and scheduled task. Optionally purges
%ProgramData%\ChromaStar and restores the OEM CCDCHUService.
Never removes the WHQL AcpiBridge.sys driver.
#>
[CmdletBinding()]
param(
    [switch]$PurgeData,
    [switch]$ReEnableOemService
)

$ErrorActionPreference = 'Stop'

$ServiceName = 'ChromaStarSvc'
$OemServiceName = 'CCDCHUService'
$TaskName = 'ChromaStarUI'
$DataDir = Join-Path $env:ProgramData 'ChromaStar'

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}
if (-not (Test-Admin)) {
    throw 'Administrator elevation required. Re-run from an elevated PowerShell.'
}

$svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($svc) {
    if ($svc.Status -ne 'Stopped') {
        Stop-Service -Name $ServiceName -Force
    }
    & sc.exe delete $ServiceName | Out-Null
    Write-Host "Service $ServiceName removed."
}

Get-Process -Name 'chromastar-ui' -ErrorAction SilentlyContinue | Stop-Process -Force

if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Host "Scheduled task $TaskName removed."
}

if ($PurgeData) {
    if (Test-Path $DataDir) {
        Remove-Item -Recurse -Force $DataDir
        Write-Host "Removed $DataDir"
    }
}

if ($ReEnableOemService) {
    $oem = Get-Service -Name $OemServiceName -ErrorAction SilentlyContinue
    if ($oem) {
        Set-Service -Name $OemServiceName -StartupType Automatic
        Start-Service -Name $OemServiceName -ErrorAction SilentlyContinue
        Write-Host "OEM service $OemServiceName restored to Automatic."
    } else {
        Write-Warning "OEM service $OemServiceName not found."
    }
}

Write-Host 'ChromaStar uninstalled. WHQL driver AcpiBridge.sys left in place.'
