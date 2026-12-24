[CmdletBinding()]
param([switch]$Run)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'Install Rust for Windows with the MSVC toolchain from https://rustup.rs and the Visual Studio C++ Build Tools / Windows SDK, then reopen PowerShell.'
    }
    cargo test --locked --lib
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
    cargo build --locked --release --bins --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    $binary = Join-Path $PWD 'target\x86_64-pc-windows-msvc\release\traffic-monitor-rs.exe'
    Write-Host "Built: $binary"
    if ($Run) { Start-Process -FilePath $binary }
} finally { Pop-Location }
