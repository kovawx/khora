<#
.SYNOPSIS
    Example launcher bridging native Codex CLI (`codex exec --json`) into Khora via khora-adapter.exe.
#>
param(
    [string]$HubWsUrl = "ws://127.0.0.1:18790/v1/ws/node",
    [string]$NodeId = "n_codex_1",
    [string]$Token = "replace-codex-1-token",
    [string]$AdapterExe = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($AdapterExe)) {
    $AdapterExe = Join-Path $RepoRoot "dist\khora-adapter.exe"
}
if (-not (Test-Path $AdapterExe)) {
    throw "Missing adapter binary: $AdapterExe. Run scripts\build-release.ps1 first."
}

$env:KHORA_HUB_WS_URL     = $HubWsUrl
$env:KHORA_NODE_ID        = $NodeId
$env:KHORA_TOKEN          = $Token
$env:KHORA_BACKEND_CMD    = "codex"
$env:KHORA_BACKEND_ARGS   = '["exec","--json"]'
$env:KHORA_BACKEND_FORMAT = "codex_jsonl"
$env:KHORA_AUTO_RECONNECT = "1"

& $AdapterExe
exit $LASTEXITCODE
