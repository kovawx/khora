<#
.SYNOPSIS
    Khora Mechanical Verification Gate (Inverse Trust Pyramid - Level 2/3)
.DESCRIPTION
    Enforces repository invariants mechanically so rules do not rely on prose alone:
    1. AGENTS.md <= 100 lines (anti-bloat)
    2. .khora/memory/NOW.md <= 45 lines (short working memory hygiene)
    3. .khora/rules/*.md <= 120 lines each (progressive disclosure)
    4. Zero CJK/display string literals in Rust production code (crates/*/src/**/*.rs)
    5. khora-proto dependency purity (no tokio/axum/rusqlite/sqlx/reqwest)
    6. Rust workspace fmt + clippy (-D warnings) + test (once Cargo.toml exists)
#>

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$Failures = New-Object System.Collections.Generic.List[string]

function Add-Failure([string]$Msg) {
    $Failures.Add($Msg)
    Write-Host "[FAIL] $Msg" -ForegroundColor Red
}

function Pass([string]$Msg) {
    Write-Host "[PASS] $Msg" -ForegroundColor Green
}

Write-Host "=== Khora Mechanical Verification Gate ===" -ForegroundColor Cyan

# 1. AGENTS.md line cap (<= 100)
$AgentsPath = Join-Path $RepoRoot "AGENTS.md"
if (-not (Test-Path $AgentsPath)) {
    Add-Failure "Missing root AGENTS.md"
} else {
    $AgentsLines = (Get-Content -Path $AgentsPath -Encoding UTF8).Count
    if ($AgentsLines -gt 100) {
        Add-Failure "AGENTS.md has $AgentsLines lines (limit: 100). Move details to .khora/rules/ or mechanical checks."
    } else {
        Pass "AGENTS.md line count: $AgentsLines / 100"
    }
}

# 2. Short memory NOW.md line cap (<= 45)
$NowPath = Join-Path $RepoRoot ".khora\memory\NOW.md"
if (-not (Test-Path $NowPath)) {
    Add-Failure "Missing .khora/memory/NOW.md"
} else {
    $NowLines = (Get-Content -Path $NowPath -Encoding UTF8).Count
    if ($NowLines -gt 45) {
        Add-Failure ".khora/memory/NOW.md has $NowLines lines (limit: 45). Compress working memory."
    } else {
        Pass ".khora/memory/NOW.md line count: $NowLines / 45"
    }
}

# 3. Modular rules cap (<= 120 lines each)
$RulesDir = Join-Path $RepoRoot ".khora\rules"
if (Test-Path $RulesDir) {
    $RuleFiles = Get-ChildItem -Path $RulesDir -Filter "*.md" -File
    foreach ($rf in $RuleFiles) {
        $cnt = (Get-Content -Path $rf.FullName -Encoding UTF8).Count
        if ($cnt -gt 120) {
            Add-Failure "$($rf.Name) has $cnt lines (limit: 120). Split or convert to mechanical check."
        } else {
            Pass "Rule $($rf.Name): $cnt / 120 lines"
        }
    }
}

# 3b. Private docs/ isolation & README leak guard
$GitIgnorePath = Join-Path $RepoRoot ".gitignore"
if (-not (Test-Path $GitIgnorePath)) {
    Add-Failure "Missing .gitignore (must ignore /docs/)"
} else {
    $giContent = Get-Content -Path $GitIgnorePath -Raw -Encoding UTF8
    if ($giContent -notmatch "(?m)^\s*/?docs/?\s*$") {
        Add-Failure ".gitignore does not ignore /docs/"
    } else {
        Pass ".gitignore ignores /docs/"
    }
}

$ReadmePath = Join-Path $RepoRoot "README.md"
if (Test-Path $ReadmePath) {
    $readmeContent = Get-Content -Path $ReadmePath -Raw -Encoding UTF8
    if ($readmeContent -match "(?i)\bdocs/|ARCHITECTURE_SPEC|WIRE_PROTOCOL") {
        Add-Failure "README.md leaks private docs/ references"
    } else {
        Pass "README.md has zero private docs/ leaks"
    }
}

if (Test-Path (Join-Path $RepoRoot ".git")) {
    Push-Location $RepoRoot
    try {
        $trackedDocs = & git ls-files docs
        if ($trackedDocs) {
            Add-Failure "git tracks forbidden files under docs/: $($trackedDocs -join ', ')"
        } else {
            Pass "git tracks zero files under docs/"
        }
    } finally {
        Pop-Location
    }
}

# 4. Zero-Presentation-String check in crates/*/src/**/*.rs (string literals must not contain CJK display text)
$CratesDir = Join-Path $RepoRoot "crates"
if (Test-Path $CratesDir) {
    $RsFiles = Get-ChildItem -Path $CratesDir -Filter "*.rs" -Recurse -File | Where-Object { $_.FullName -match '\\src\\' }
    $CjkStringHits = 0
    foreach ($rs in $RsFiles) {
        $lineNum = 0
        foreach ($line in (Get-Content -Path $rs.FullName -Encoding UTF8)) {
            $lineNum++
            $trimmed = $line.Trim()
            if ($trimmed.StartsWith("//")) { continue }
            # Strip trailing line comment roughly before checking quoted strings
            $codePart = ($line -split '//')[0]
            if ($codePart -match '"[^"]*[\u4e00-\u9fff][^"]*"') {
                Add-Failure "Display/CJK string literal in $($rs.Name):$lineNum -> violates Zero-Presentation-String invariant"
                $CjkStringHits++
            }
        }
    }
    if ($CjkStringHits -eq 0) {
        Pass "Zero CJK display string literals in Rust src files ($($RsFiles.Count) files scanned)"
    }
}

# 5. khora-proto dependency purity & supply-chain policy check
$ProtoToml = Join-Path $RepoRoot "crates\khora-proto\Cargo.toml"
if (Test-Path $ProtoToml) {
    $protoContent = Get-Content -Path $ProtoToml -Raw -Encoding UTF8
    $forbidden = @("tokio", "axum", "rusqlite", "sqlx", "reqwest", "rmcp", "tracing", "sha2")
    $badDeps = @()
    foreach ($dep in $forbidden) {
        if ($protoContent -match "(?m)^\s*$dep\s*=") {
            $badDeps += $dep
        }
    }
    if ($badDeps.Count -gt 0) {
        Add-Failure "khora-proto contains forbidden runtime dependencies: $($badDeps -join ', ')"
    } else {
        Pass "khora-proto dependency purity verified"
    }
}

$DenyToml = Join-Path $RepoRoot "deny.toml"
if (-not (Test-Path $DenyToml)) {
    Add-Failure "Missing root deny.toml supply-chain policy"
} else {
    Pass "deny.toml supply-chain policy present"
}

# 6. Rust workspace verification (auto-activates once Cargo.toml exists)
$RootCargo = Join-Path $RepoRoot "Cargo.toml"
if (Test-Path $RootCargo) {
    Push-Location $RepoRoot
    try {
        Write-Host "Running cargo fmt --all -- --check ..."
        & cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { Add-Failure "cargo fmt check failed" } else { Pass "cargo fmt" }

        Write-Host "Running cargo clippy --workspace --all-targets -- -D warnings ..."
        & cargo clippy --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { Add-Failure "cargo clippy failed" } else { Pass "cargo clippy" }

        Write-Host "Running cargo test --workspace ..."
        & cargo test --workspace
        if ($LASTEXITCODE -ne 0) { Add-Failure "cargo test failed" } else { Pass "cargo test" }
    } finally {
        Pop-Location
    }
} else {
    Write-Host "[SKIP] Cargo.toml not initialized yet (Phase 0 governance mode)" -ForegroundColor Yellow
}

Write-Host ""
if ($Failures.Count -gt 0) {
    Write-Host "Verification FAILED with $($Failures.Count) issue(s)." -ForegroundColor Red
    exit 1
} else {
    Write-Host "All Khora mechanical checks PASSED." -ForegroundColor Green
    exit 0
}
