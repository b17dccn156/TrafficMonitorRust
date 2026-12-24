param(
    [string]$DistDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'dist')
)
$ErrorActionPreference = 'Stop'
$dist = [System.IO.Path]::GetFullPath($DistDir)
$helper = Join-Path $dist 'TrafficMonitorRustSensorBridge.exe'
$dll = Join-Path $dist 'LibreHardwareMonitorLib.dll'
if (!(Test-Path -LiteralPath $helper -PathType Leaf)) {
    throw "Missing $helper. Run build-release.bat with your ORIGINAL TrafficMonitor folder first. cargo build alone does NOT install CPU sensor support."
}
if (!(Test-Path -LiteralPath $dll -PathType Leaf)) {
    throw "Missing $dll. Run build-release.bat to copy the original LibreHardwareMonitor DLL and its dependencies."
}
Write-Host 'Scanning CPU and motherboard sensors through LibreHardwareMonitorLib.dll...'
Write-Host 'Tip: run this PowerShell as Administrator if CPU sensors are unavailable.'
Write-Host ('Library: ' + $dll)
$lines = @(& $helper --cpu --scan 2>&1 | ForEach-Object { $_.ToString() })
foreach ($line in $lines) { Write-Host $line }
Write-Host 'Read-only sensor probe completed. No log file was saved.'
if (!($lines | Where-Object { $_ -match '^SELECTED\|.*\|[-\d]' -and $_ -notmatch '^SELECTED\|[-]\|[-]$' })) {
    Write-Warning 'No valid CPU temperature was selected. Look at SENSOR and WARN records above.'
    Write-Warning 'If original TrafficMonitor reads CPU temperature, compare Administrator rights, DLL versions, and installed drivers.'
}
