<#
.SYNOPSIS
    Builds optimized standalone Khora release binaries and bundles them into dist\.
.DESCRIPTION
    Compiles all workspace binaries in release mode (opt-level=3, thin LTO, strip=true),
    copies khorad.exe, khora-node.exe, khora-adapter.exe, and khora-cli.exe to dist\,
    and prints a binary size summary table.
#>

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$ReleaseDir = Join-Path $RepoRoot "target\release"
$DistDir = Join-Path $RepoRoot "dist"
$Binaries = @(
    "khorad.exe",
    "khora-node.exe",
    "khora-adapter.exe",
    "khora-cli.exe"
)

Write-Host "=== Khora Release Build ===" -ForegroundColor Cyan

Push-Location $RepoRoot
try {
    & cargo build --release --workspace --bins
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release --workspace --bins failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

if (-not (Test-Path $DistDir)) {
    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
}

$Rows = New-Object System.Collections.Generic.List[object]

foreach ($bin in $Binaries) {
    $src = Join-Path $ReleaseDir $bin
    if (-not (Test-Path $src)) {
        throw "Expected release binary not found: $src"
    }
    $dst = Join-Path $DistDir $bin
    Copy-Item -Path $src -Destination $dst -Force
    $item = Get-Item -Path $dst
    $sizeMb = [Math]::Round($item.Length / 1MB, 2)
    $Rows.Add([PSCustomObject]@{
        Binary  = $bin
        SizeMB  = "{0:N2} MB" -f $sizeMb
        Bytes   = $item.Length
        Path    = $dst
    })
}

Write-Host ""
Write-Host "Release binaries staged in: $DistDir" -ForegroundColor Green
$Rows | Format-Table -Property Binary, SizeMB, Bytes -AutoSize | Out-String | Write-Host
exit 0
