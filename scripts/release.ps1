<#
.SYNOPSIS
    Builds, validates, smoke-tests, and packages a Windows x64 release of controlexpert-com-mcp.

.DESCRIPTION
    Runs cargo fmt, clippy, and unit/integration tests, safely moves aside
    target\release\controlexpert-com-mcp.exe to *.old.exe if currently locked by a running
    MCP client, builds the release binary, runs scripts/smoke_mcp.py, and packages
    dist\controlexpert-com-mcp-<version>-win-x64.zip along with its .sha256 checksum.

.PARAMETER Version
    Version string for the output archive name. Defaults to the [package] version in Cargo.toml.

.PARAMETER SkipChecks
    Skip cargo fmt, cargo clippy, and cargo test.

.PARAMETER SkipSmoke
    Skip scripts/smoke_mcp.py after building the release binary.

.PARAMETER Python
    Python executable used to run scripts/smoke_mcp.py (default: python).
#>
[CmdletBinding()]
param(
    [string]$Version,
    [switch]$SkipChecks,
    [switch]$SkipSmoke,
    [string]$Python = 'python'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-Checked {
    param(
        [Parameter(Mandatory)][string]$Command,
        [Parameter()][string[]]$Arguments = @()
    )

    Write-Host "==> $Command $($Arguments -join ' ')" -ForegroundColor Cyan
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed with exit code ${LASTEXITCODE}: $Command $($Arguments -join ' ')"
    }
}

function Get-CrateVersion {
    param([Parameter(Mandatory)][string]$CargoTomlPath)

    $content = Get-Content -LiteralPath $CargoTomlPath -Raw
    if ($content -match '(?ms)^\[package\]\r?\n(?:(?!^\[).)*?^\s*version\s*=\s*"([^"]+)"') {
        return $Matches[1]
    }
    throw "Could not parse [package] version from $CargoTomlPath"
}

function Test-FileLocked {
    param([Parameter(Mandatory)][string]$Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }

    try {
        $stream = [System.IO.File]::Open(
            $Path,
            [System.IO.FileMode]::Open,
            [System.IO.FileAccess]::ReadWrite,
            [System.IO.FileShare]::None
        )
        $stream.Close()
        return $false
    } catch {
        return $true
    }
}

function Move-LockedBinaryIfNeeded {
    param([Parameter(Mandatory)][string]$ExePath)

    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
        return
    }

    $dir = Split-Path -Parent $ExePath
    $baseName = [System.IO.Path]::GetFileNameWithoutExtension($ExePath)

    # Opportunistically clean up unlocked stale *.old.exe files from earlier builds.
    Get-ChildItem -LiteralPath $dir -Filter "$baseName*.old.exe" -File -ErrorAction SilentlyContinue | ForEach-Object {
        try {
            Remove-Item -LiteralPath $_.FullName -Force -ErrorAction Stop
        } catch {
            # Still locked by an older process; leave it alone.
        }
    }

    if (-not (Test-FileLocked -Path $ExePath)) {
        return
    }

    $oldPath = Join-Path $dir "$baseName.old.exe"
    if (Test-Path -LiteralPath $oldPath -PathType Leaf) {
        try {
            Remove-Item -LiteralPath $oldPath -Force -ErrorAction Stop
        } catch {
            $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
            $oldPath = Join-Path $dir "$baseName.$stamp.old.exe"
        }
    }

    Write-Warning "Release binary is locked by a running process; renaming '$ExePath' -> '$oldPath'."
    Move-Item -LiteralPath $ExePath -Destination $oldPath -Force
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    if ([string]::IsNullOrWhiteSpace($Version)) {
        $Version = Get-CrateVersion -CargoTomlPath (Join-Path $repoRoot 'Cargo.toml')
    } else {
        $Version = $Version -replace '^v(?=\d)', ''
    }

    Write-Host "Building controlexpert-com-mcp release $Version" -ForegroundColor Green

    if (-not $SkipChecks) {
        Invoke-Checked -Command 'cargo' -Arguments @('fmt', '--all', '--', '--check')
        Invoke-Checked -Command 'cargo' -Arguments @('clippy', '--locked', '--all-targets', '--', '-D', 'warnings')
        Invoke-Checked -Command 'cargo' -Arguments @('test', '--locked', '--all-targets')
    }

    $targetRoot = if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        Join-Path $repoRoot 'target'
    } else {
        $env:CARGO_TARGET_DIR
    }
    $exeFullPath = Join-Path $targetRoot 'release\controlexpert-com-mcp.exe'
    Move-LockedBinaryIfNeeded -ExePath $exeFullPath

    Invoke-Checked -Command 'cargo' -Arguments @('build', '--release', '--locked')

    if (-not (Test-Path -LiteralPath $exeFullPath -PathType Leaf)) {
        throw "Expected release binary not found after build: $exeFullPath"
    }

    if (-not $SkipSmoke) {
        Invoke-Checked -Command $Python -Arguments @('scripts/smoke_mcp.py', '--exe', $exeFullPath)
    }

    $repoFiles = @(
        'README.md',
        'CHANGELOG.md',
        'LICENSE',
        'mcp.json',
        'codex-mcp.toml'
    )

    foreach ($file in $repoFiles) {
        $fullPath = Join-Path $repoRoot $file
        if (-not (Test-Path -LiteralPath $fullPath -PathType Leaf)) {
            throw "Required release artifact is missing: $file"
        }
    }

    $distDir = Join-Path $repoRoot 'dist'
    $stagingDir = Join-Path $distDir "_staging-$Version"
    New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null

    try {
        Copy-Item -LiteralPath $exeFullPath -Destination $stagingDir -Force
        foreach ($file in $repoFiles) {
            Copy-Item -LiteralPath (Join-Path $repoRoot $file) -Destination $stagingDir -Force
        }

        $zipName = "controlexpert-com-mcp-$Version-win-x64.zip"
        $zipPath = Join-Path $distDir $zipName
        $shaName = "$zipName.sha256"
        $shaPath = Join-Path $distDir $shaName

        if (Test-Path -LiteralPath $zipPath) {
            Remove-Item -LiteralPath $zipPath -Force
        }

        Write-Host "==> Packaging $zipPath" -ForegroundColor Cyan
        Compress-Archive -Path (Join-Path $stagingDir '*') -DestinationPath $zipPath -CompressionLevel Optimal -Force

        $hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($shaPath, "$hash  $zipName`n", $utf8NoBom)

        $sizeMb = [Math]::Round((Get-Item -LiteralPath $zipPath).Length / 1MB, 2)
        Write-Host ""
        Write-Host "Release package ready:" -ForegroundColor Green
        Write-Host "  Archive: $zipPath ($sizeMb MB)"
        Write-Host "  SHA-256: $hash  $zipName"
        Write-Host "  Digest:  $shaPath"
    } finally {
        if (Test-Path -LiteralPath $stagingDir) {
            Remove-Item -LiteralPath $stagingDir -Recurse -Force
        }
    }
} finally {
    Pop-Location
}
