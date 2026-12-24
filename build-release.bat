@echo off
setlocal
cd /d "%~dp0"
if "%~1"=="" (
    echo Usage: build-release.bat "C:\Path\To\Working\TrafficMonitor"
    echo.
    echo Pass the directory containing LibreHardwareMonitorLib.dll from your
    echo working original TrafficMonitor installation. This is required for
    echo direct CPU sensor access, with no HWiNFO or local web server.
    pause
    exit /b 2
)
echo [1/3] Running Rust tests...
cargo test --locked --lib
if errorlevel 1 goto failure
echo [2/3] Building Rust release...
cargo build --release --locked
if errorlevel 1 goto failure
if not exist dist mkdir dist
copy /Y "target\release\traffic-monitor-rs.exe" "dist\TrafficMonitorRust.exe" >nul
if errorlevel 1 goto failure
echo [3/3] Building direct LibreHardwareMonitor sensor helper...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\build-sensor-bridge.ps1" -TrafficMonitorDir "%~1" -OutputDir "%~dp0dist"
if errorlevel 1 goto failure
if not exist "dist\TrafficMonitorRustSensorService.exe" goto failure
echo.
echo Build complete. Keep the files in dist together.
echo The main program is dist\TrafficMonitorRust.exe.
echo CPU temperature reads LibreHardwareMonitorLib.dll directly.
echo When CPU temperature is enabled, Windows may show one UAC prompt for the sensor service.
echo Do not launch TrafficMonitorRustSensorBridge.exe manually.
echo No monitoring logs are written. Sensor readings use localhost memory IPC.
pause
exit /b 0
:failure
echo.
echo BUILD FAILED. Inspect the above errors.
pause
exit /b 1
