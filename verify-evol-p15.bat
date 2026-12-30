@echo off
setlocal

rem Evol P15 hardware verifier launcher. Zero dependencies: double-click as Administrator.
rem Runs scripts\windows-hw-verifier.ps1 and keeps the console open so the
rem PASS/WARN/FAIL table is always visible.

set "PS1=%~dp0scripts\windows-hw-verifier.ps1"

net session >nul 2>&1
if %errorlevel%==0 goto :run

echo [verify-evol-p15] Not running as Administrator.
echo [verify-evol-p15] Some checks (UEFI NVRAM, service stop) need elevation.
echo [verify-evol-p15] Requesting elevation via UAC prompt...

powershell -NoProfile -Command "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-NoExit','-File','%PS1%'"
if %errorlevel%==0 exit /b 0

echo [verify-evol-p15] Elevation declined; running unelevated instead.

:run
powershell -NoProfile -ExecutionPolicy Bypass -File "%PS1%" %*
echo.
pause
endlocal
