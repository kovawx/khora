<#
.SYNOPSIS
    End-to-end real-process smoke test for compiled Khora binaries.
.DESCRIPTION
    Boots real khorad.exe, khora-adapter.exe, and khora-cli.exe against an ephemeral
    localhost port and temp SQLite database, verifying:
      1. khorad startup via KHORA_CONFIG_PATH + GET /v1/spec
      2. khora-adapter live WS registration -> lifecycle_state = 2 (Idle)
      3. khora-cli mem list -> valid JSON response with cards array
      4. khora-cli spaces create --space-id sp_dynamic ... -> dynamic space created
      5. khora-cli nodes offboard --node-id n_smoke_adapter --policy 0 -> lifecycle_state = 6
      6. Restart khorad.exe against the same SQLite DB -> verify n_smoke_adapter stays lifecycle_state = 6
         and sp_dynamic persists across restart
    Always terminates spawned processes and cleans up temp files in a finally block.
#>
param(
    [string]$BinDir = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

if ([string]::IsNullOrWhiteSpace($BinDir)) {
    $DistCandidate = Join-Path $RepoRoot "dist"
    $DebugCandidate = Join-Path $RepoRoot "target\debug"
    if (Test-Path (Join-Path $DistCandidate "khorad.exe")) {
        $BinDir = $DistCandidate
    } elseif (Test-Path (Join-Path $DebugCandidate "khorad.exe")) {
        $BinDir = $DebugCandidate
    } else {
        throw "Could not locate compiled binaries in '$DistCandidate' or '$DebugCandidate'. Run scripts\build-release.ps1 or cargo build first."
    }
} else {
    $BinDir = (Resolve-Path $BinDir).Path
}

$KhoradExe = Join-Path $BinDir "khorad.exe"
$AdapterExe = Join-Path $BinDir "khora-adapter.exe"
$CliExe = Join-Path $BinDir "khora-cli.exe"

foreach ($exe in @($KhoradExe, $AdapterExe, $CliExe)) {
    if (-not (Test-Path $exe)) {
        throw "Missing required binary: $exe"
    }
}

Write-Host "=== Khora Local Real-Process Smoke Test ===" -ForegroundColor Cyan
Write-Host "BinDir: $BinDir"

# 1. Pick a free localhost TCP port
$TcpListener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$TcpListener.Start()
$Port = ([System.Net.IPEndPoint]$TcpListener.LocalEndpoint).Port
$TcpListener.Stop()

$HubUrl = "http://127.0.0.1:$Port"
$HubWsUrl = "ws://127.0.0.1:$Port/v1/ws/node"
$AdminToken = "smoke-admin-token"
$NodeToken = "smoke-node-token"
$NodeId = "n_smoke_adapter"

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("khora-smoke-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

$DbPath = Join-Path $TempDir "smoke.sqlite3"
$ConfigPath = Join-Path $TempDir "hub.json"
$KhoradOutLog = Join-Path $TempDir "khorad.stdout.log"
$KhoradErrLog = Join-Path $TempDir "khorad.stderr.log"
$KhoradRestartOutLog = Join-Path $TempDir "khorad-restart.stdout.log"
$KhoradRestartErrLog = Join-Path $TempDir "khorad-restart.stderr.log"
$AdapterOutLog = Join-Path $TempDir "adapter.stdout.log"
$AdapterErrLog = Join-Path $TempDir "adapter.stderr.log"

$HubConfig = @{
    bind_addr   = "127.0.0.1:$Port"
    db_path     = $DbPath
    mdns_enable = $false
    tokens      = @(
        @{
            token = $AdminToken
            role  = 0
        },
        @{
            token   = $NodeToken
            role    = 1
            node_id = $NodeId
        }
    )
    nodes       = @(
        @{
            node_id         = $NodeId
            meta_version    = 1
            lifecycle_state = 1
            reason_code     = 0
            feature_flags   = 8
            contract        = @{
                cap_codes               = @(1001)
                effective_ctx_tokens    = 32000
                protocol_caps           = 7
                allowed_tools           = @("demo.echo")
                approval_required_tools = @()
                idle_sleep_sec          = 900
                token_budget_daily      = 200000
            }
            empirical       = @{
                tasks_total       = 0
                tasks_ok          = 0
                schema_retry_rate = 0.0
                avg_latency_ms    = 0
            }
            core_payload    = @{
                essence = ""
                samples = @()
            }
            metrics         = @{}
            metric_rules    = @()
        }
    )
    spaces      = @(
        @{
            space_id              = "sp_smoke"
            space_type            = 1
            gov_policy            = 1
            member_ids            = @($NodeId)
            shared_mem_scope_id   = "mem_sp_smoke"
            stage_hint            = $null
            max_turns             = 0
            token_budget_cap      = 0
            on_close_archive_mode = 0
        }
    )
    tools       = @(
        @{
            tool_id = "demo.echo"
            schema  = @{
                type       = "object"
                properties = @{
                    input = @{
                        type = "string"
                    }
                }
                required   = @("input")
            }
        }
    )
}

$ConfigJson = $HubConfig | ConvertTo-Json -Depth 10
[System.IO.File]::WriteAllText($ConfigPath, $ConfigJson, [System.Text.UTF8Encoding]::new($false))

function Start-ProcessWithEnv {
    param(
        [string]$FilePath,
        [hashtable]$EnvVars,
        [string]$StdOutPath,
        [string]$StdErrPath
    )
    $saved = @{}
    foreach ($k in $EnvVars.Keys) {
        $saved[$k] = [System.Environment]::GetEnvironmentVariable($k, "Process")
        [System.Environment]::SetEnvironmentVariable($k, [string]$EnvVars[$k], "Process")
    }
    try {
        return Start-Process -FilePath $FilePath -NoNewWindow -PassThru `
            -RedirectStandardOutput $StdOutPath -RedirectStandardError $StdErrPath
    } finally {
        foreach ($k in $saved.Keys) {
            [System.Environment]::SetEnvironmentVariable($k, $saved[$k], "Process")
        }
    }
}

function Invoke-KhoraCli {
    param([string[]]$CliArgs)
    $raw = & $CliExe @CliArgs
    $code = $LASTEXITCODE
    return @{
        ExitCode = $code
        Output   = ($raw -join "`n").Trim()
    }
}

$KhoradProc = $null
$AdapterProc = $null

try {
    # 2. Start khorad with KHORA_CONFIG_PATH
    $KhoradProc = Start-ProcessWithEnv -FilePath $KhoradExe -EnvVars @{
        KHORA_CONFIG_PATH = $ConfigPath
        KHORA_BIND        = ""
        KHORA_DB_PATH     = ""
        KHORA_MDNS_ENABLE = ""
    } -StdOutPath $KhoradOutLog -StdErrPath $KhoradErrLog

    $SpecReady = $false
    $SpecObj = $null
    for ($i = 0; $i -lt 50; $i++) {
        if ($KhoradProc.HasExited) {
            throw "khorad.exe exited prematurely with code $($KhoradProc.ExitCode)"
        }
        $res = Invoke-KhoraCli @("--hub-url", $HubUrl, "spec")
        if ($res.ExitCode -eq 0 -and -not [string]::IsNullOrWhiteSpace($res.Output)) {
            $SpecObj = $res.Output | ConvertFrom-Json
            if ($SpecObj.v -eq 1) {
                $SpecReady = $true
                break
            }
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $SpecReady) {
        throw "Timed out waiting for khorad GET /v1/spec on $HubUrl"
    }
    Write-Host "[PASS] khorad online at $HubUrl (protocol v=$($SpecObj.v))" -ForegroundColor Green

    # 3. Start khora-adapter connecting to ws://127.0.0.1:<port>/v1/ws/node
    $AdapterProc = Start-ProcessWithEnv -FilePath $AdapterExe -EnvVars @{
        KHORA_HUB_WS_URL   = $HubWsUrl
        KHORA_NODE_ID      = $NodeId
        KHORA_TOKEN        = $NodeToken
        KHORA_BACKEND_CMD  = "cmd"
        KHORA_BACKEND_ARGS = "/C echo smoke_ok"
    } -StdOutPath $AdapterOutLog -StdErrPath $AdapterErrLog

    # 4. Poll nodes list until n_smoke_adapter reaches lifecycle_state = 2 (Idle)
    $NodeOnline = $false
    for ($i = 0; $i -lt 50; $i++) {
        if ($AdapterProc.HasExited) {
            throw "khora-adapter.exe exited prematurely with code $($AdapterProc.ExitCode)"
        }
        $res = Invoke-KhoraCli @("--hub-url", $HubUrl, "--token", $AdminToken, "nodes", "list")
        if ($res.ExitCode -eq 0 -and -not [string]::IsNullOrWhiteSpace($res.Output)) {
            $nodes = @($res.Output | ConvertFrom-Json)
            $match = $nodes | Where-Object { $_.node_id -eq $NodeId -and $_.lifecycle_state -eq 2 }
            if ($match) {
                $NodeOnline = $true
                break
            }
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $NodeOnline) {
        throw "Timed out waiting for '$NodeId' to reach lifecycle_state=2"
    }
    Write-Host "[PASS] khora-adapter registered live ($NodeId lifecycle_state=2)" -ForegroundColor Green

    # 5a. Verify mem list returns valid JSON with cards array
    $memRes = Invoke-KhoraCli @("--hub-url", $HubUrl, "--token", $AdminToken, "mem", "list")
    if ($memRes.ExitCode -ne 0) {
        throw "khora-cli mem list failed (exit=$($memRes.ExitCode)): $($memRes.Output)"
    }
    $memJson = $memRes.Output | ConvertFrom-Json
    if ($memJson -is [System.Array]) {
        $cardsCount = $memJson.Count
    } elseif ($null -ne $memJson.PSObject.Properties["cards"]) {
        $cardsCount = @($memJson.cards).Count
    } else {
        throw "Unexpected mem list JSON payload: $($memRes.Output)"
    }
    Write-Host "[PASS] khora-cli mem list verified (cards=$cardsCount)" -ForegroundColor Green

    # 5b. Create a dynamic space via khora-cli spaces create
    $spRes = Invoke-KhoraCli @(
        "--hub-url", $HubUrl,
        "--token", $AdminToken,
        "spaces", "create",
        "--space-id", "sp_dynamic",
        "--space-type", "1",
        "--gov-policy", "1"
    )
    if ($spRes.ExitCode -ne 0) {
        throw "khora-cli spaces create failed (exit=$($spRes.ExitCode)): $($spRes.Output)"
    }
    $spJson = $spRes.Output | ConvertFrom-Json
    if ($spJson.space_id -ne "sp_dynamic" -or $spJson.space_type -ne 1) {
        throw "Unexpected spaces create response: $($spRes.Output)"
    }
    Write-Host "[PASS] khora-cli spaces create verified (space_id=$($spJson.space_id))" -ForegroundColor Green

    # 5c. Verify nodes offboard transitions node to lifecycle_state = 6
    $offRes = Invoke-KhoraCli @(
        "--hub-url", $HubUrl,
        "--token", $AdminToken,
        "nodes", "offboard",
        "--node-id", $NodeId,
        "--policy", "0"
    )
    if ($offRes.ExitCode -ne 0) {
        throw "khora-cli nodes offboard failed (exit=$($offRes.ExitCode)): $($offRes.Output)"
    }
    $offJson = $offRes.Output | ConvertFrom-Json
    if ($offJson.node_id -ne $NodeId -or $offJson.lifecycle_state -ne 6 -or $offJson.status_code -ne 0) {
        throw "Unexpected offboard response: $($offRes.Output)"
    }
    Write-Host "[PASS] khora-cli nodes offboard verified ($NodeId lifecycle_state=$($offJson.lifecycle_state), status_code=$($offJson.status_code))" -ForegroundColor Green

    # 6. Restart khorad.exe against the same SQLite DB and verify persistence
    foreach ($proc in @($AdapterProc, $KhoradProc)) {
        if ($null -ne $proc -and -not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            $proc.WaitForExit(3000) | Out-Null
        }
    }
    $AdapterProc = $null
    $KhoradProc = $null
    Start-Sleep -Milliseconds 150

    $KhoradProc = Start-ProcessWithEnv -FilePath $KhoradExe -EnvVars @{
        KHORA_CONFIG_PATH = $ConfigPath
        KHORA_BIND        = ""
        KHORA_DB_PATH     = ""
        KHORA_MDNS_ENABLE = ""
    } -StdOutPath $KhoradRestartOutLog -StdErrPath $KhoradRestartErrLog

    $RestartReady = $false
    for ($i = 0; $i -lt 50; $i++) {
        if ($KhoradProc.HasExited) {
            throw "restarted khorad.exe exited prematurely with code $($KhoradProc.ExitCode)"
        }
        $res = Invoke-KhoraCli @("--hub-url", $HubUrl, "spec")
        if ($res.ExitCode -eq 0 -and -not [string]::IsNullOrWhiteSpace($res.Output)) {
            $spec2 = $res.Output | ConvertFrom-Json
            if ($spec2.v -eq 1) {
                $RestartReady = $true
                break
            }
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $RestartReady) {
        throw "Timed out waiting for restarted khorad GET /v1/spec on $HubUrl"
    }

    $nodesAfterRes = Invoke-KhoraCli @("--hub-url", $HubUrl, "--token", $AdminToken, "nodes", "list")
    if ($nodesAfterRes.ExitCode -ne 0) {
        throw "khora-cli nodes list after restart failed: $($nodesAfterRes.Output)"
    }
    $nodesAfter = @($nodesAfterRes.Output | ConvertFrom-Json)
    $offboardedMatch = $nodesAfter | Where-Object { $_.node_id -eq $NodeId -and $_.lifecycle_state -eq 6 }
    if (-not $offboardedMatch) {
        throw "Expected '$NodeId' to remain lifecycle_state=6 after restart, got: $($nodesAfterRes.Output)"
    }
    Write-Host "[PASS] restart persistence verified ($NodeId remains lifecycle_state=6)" -ForegroundColor Green

    $joinRes = Invoke-RestMethod -Method Post `
        -Uri "$HubUrl/v1/spaces/sp_dynamic/members/n_smoke_verify" `
        -Headers @{ Authorization = "Bearer $AdminToken" }
    if ($joinRes.space_id -ne "sp_dynamic" -or $joinRes.status_code -ne 0) {
        throw "Expected dynamic space sp_dynamic to persist across restart, got: $($joinRes | ConvertTo-Json -Compress)"
    }
    Write-Host "[PASS] restart persistence verified (sp_dynamic persisted across khorad restart)" -ForegroundColor Green

    Write-Host ""
    Write-Host "All real-process Khora smoke checks PASSED." -ForegroundColor Green
    exit 0
} catch {
    Write-Host "[FAIL] $($_.Exception.Message)" -ForegroundColor Red
    foreach ($logPair in @(
        @("khorad.stdout", $KhoradOutLog),
        @("khorad.stderr", $KhoradErrLog),
        @("khorad-restart.stdout", $KhoradRestartOutLog),
        @("khorad-restart.stderr", $KhoradRestartErrLog),
        @("adapter.stdout", $AdapterOutLog),
        @("adapter.stderr", $AdapterErrLog)
    )) {
        if (Test-Path $logPair[1]) {
            $txt = Get-Content -Path $logPair[1] -Raw -ErrorAction SilentlyContinue
            if (-not [string]::IsNullOrWhiteSpace($txt)) {
                Write-Host "--- $($logPair[0]) ---" -ForegroundColor Yellow
                Write-Host $txt
            }
        }
    }
    exit 1
} finally {
    foreach ($proc in @($AdapterProc, $KhoradProc)) {
        if ($null -ne $proc) {
            try {
                if (-not $proc.HasExited) {
                    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                    $proc.WaitForExit(3000) | Out-Null
                }
            } catch {}
        }
    }
    if (Test-Path $TempDir) {
        for ($r = 0; $r -lt 5; $r++) {
            try {
                Remove-Item -Path $TempDir -Recurse -Force -ErrorAction Stop
                break
            } catch {
                Start-Sleep -Milliseconds 100
            }
        }
    }
}
