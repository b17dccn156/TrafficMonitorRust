@echo off
setlocal
cd /d "%~dp0.."
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0probe-cpu-sensors.ps1"
if errorlevel 1 (
    echo Sensor probe failed; see error above.
    pause
    exit /b 1
)
pause
endlocal
