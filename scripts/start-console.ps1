<#
.SYNOPSIS
    Starts the decoupled Khora Web Console (Vite + React + TypeScript).
.DESCRIPTION
    Installs npm dependencies if node_modules/ is missing, checks whether a local khorad
    daemon is reachable on HubUrl, and launches the Vite dev server on http://127.0.0.1:5173.
#>
param(
    [string]$HubUrl = "http://127.0.0.1:18790",
    [string]$BindHost = "0.0.0.0",
    [int]$Port = 5173
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$ConsoleDir = Join-Path $RepoRoot "apps\khora-console"

if (-not (Test-Path $ConsoleDir)) {
    throw "Console directory not found: $ConsoleDir"
}

Write-Host "=== Khora Web Console Launcher ===" -ForegroundColor Cyan

# Probe khorad availability (non-blocking; Console supports interactive sandbox fallback)
try {
    $spec = Invoke-RestMethod -Uri "$($HubUrl.TrimEnd('/'))/v1/spec" -Method Get -TimeoutSec 2
    Write-Host "[OK] Local khorad detected at $HubUrl (proto v$($spec.v), mcp=$($spec.mcp_path))" -ForegroundColor Green
} catch {
    Write-Host "[INFO] Local khorad not detected at $HubUrl." -ForegroundColor Yellow
    Write-Host "       Console will boot in interactive Demo Sandbox mode." -ForegroundColor Yellow
    Write-Host "       To connect live later, start khorad (e.g. .\dist\khorad.exe) and switch to '直连引擎'." -ForegroundColor DarkGray
}

Push-Location $ConsoleDir
try {
    if (-not (Test-Path (Join-Path $ConsoleDir "node_modules"))) {
        Write-Host "Installing npm dependencies..." -ForegroundColor Cyan
        & npm install
        if ($LASTEXITCODE -ne 0) {
            throw "npm install failed with exit code $LASTEXITCODE"
        }
    }

    Write-Host "Starting Vite dev server at http://${BindHost}:$Port ..." -ForegroundColor Green
    & npm run dev -- --port $Port --host $BindHost
} finally {
    Pop-Location
}
