@echo off
setlocal
cd /d "%~dp0.."
if not exist "dist\TrafficMonitorRustSensorBridge.exe" (
  echo Missing: dist\TrafficMonitorRustSensorBridge.exe
  echo Build with build-release.bat first.
  pause
  exit /b 1
)
echo Testing real READ protocol for 9950X3D CPU temperature...
echo Expected response: OK^|80.75^|-  ^(temperature will vary^)
(echo READ) | "dist\TrafficMonitorRustSensorBridge.exe" --cpu
echo.
echo Read-only probe complete. No logs or temporary result files were saved.
pause
