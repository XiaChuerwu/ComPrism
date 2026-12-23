#!/usr/bin/env pwsh
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$IncludeNsis
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
$PortableToolchainScript = 'D:\software\rust-msvc-toolchain\use-rust-msvc.ps1'

function Invoke-Step {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Label,
        [Parameter(Mandatory = $true)]
        [scriptblock]$Command
    )

    Write-Host "`n==> $Label" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($Label) with exit code $LASTEXITCODE."
    }
}

function Get-WorkspaceVersion {
    param(
        [Parameter(Mandatory = $true)]
        [string]$CargoTomlPath
    )

    $inWorkspacePackage = $false
    foreach ($line in Get-Content -LiteralPath $CargoTomlPath -Encoding UTF8) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inWorkspacePackage = ($Matches[1].Trim() -eq 'workspace.package')
            continue
        }
        if ($inWorkspacePackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1].Trim()
        }
    }

    throw "Could not find [workspace.package] version in $CargoTomlPath."
}

function Write-Utf8NoBom {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,
        [Parameter(Mandatory = $true)]
        [string]$Content
    )

    $encoding = [System.Text.UTF8Encoding]::new($false)
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
}

Push-Location $RepoRoot
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        if (Test-Path -LiteralPath $PortableToolchainScript) {
            Write-Host "Loading portable Rust/MSVC toolchain from $PortableToolchainScript..." -ForegroundColor Yellow
            . $PortableToolchainScript
        } else {
            throw "cargo not found in PATH and portable toolchain script missing at $PortableToolchainScript."
        }
    }

    $CargoTomlPath = Join-Path $RepoRoot 'Cargo.toml'
    $Version = Get-WorkspaceVersion -CargoTomlPath $CargoTomlPath
    Write-Host "Packaging ComPrism v$Version (win-x64)..." -ForegroundColor Green

    if (-not $SkipBuild) {
        Invoke-Step -Label 'Build UI production bundle (npm --prefix ui run build)' -Command {
            npm --prefix ui run build
        }

        $UiDistDir = Join-Path $RepoRoot 'ui\dist'
        $SourcemapFiles = @(Get-ChildItem -LiteralPath $UiDistDir -Recurse -Filter '*.map' -File -ErrorAction SilentlyContinue)
        if ($SourcemapFiles.Count -gt 0) {
            throw "Unexpected sourcemap files found in ui/dist: $($SourcemapFiles.FullName -join ', ')"
        }

        Invoke-Step -Label 'Build Release CLI (cargo build --release -p comprism-cli)' -Command {
            cargo build --release -p comprism-cli
        }

        Invoke-Step -Label 'Build Release Desktop with embedded UI (cargo build --release -p comprism-desktop --features custom-protocol)' -Command {
            cargo build --release -p comprism-desktop --features custom-protocol
        }
    }

    $ReleaseDir = Join-Path $RepoRoot 'target\release'
    $DesktopBin = Join-Path $ReleaseDir 'comprism.exe'
    $CliBin = Join-Path $ReleaseDir 'cprism.exe'

    if (-not (Test-Path -LiteralPath $DesktopBin)) {
        throw "Missing release binary: $DesktopBin. Run without -SkipBuild first."
    }
    if (-not (Test-Path -LiteralPath $CliBin)) {
        throw "Missing release binary: $CliBin. Run without -SkipBuild first."
    }

    $DistRoot = Join-Path $RepoRoot 'target\release-dist'
    $PortableDir = Join-Path $DistRoot 'portable'

    if (Test-Path -LiteralPath $DistRoot) {
        Remove-Item -LiteralPath $DistRoot -Recurse -Force
    }
    New-Item -ItemType Directory -Path $PortableDir -Force | Out-Null

    Write-Host "`n==> Stage portable directory ($PortableDir)" -ForegroundColor Cyan
    Copy-Item -LiteralPath $DesktopBin -Destination (Join-Path $PortableDir 'ComPrism.exe') -Force
    Copy-Item -LiteralPath $CliBin -Destination (Join-Path $PortableDir 'cprism.exe') -Force

    $PortableFlagContent = @(
        '# ComPrism portable mode marker'
        '# While this file exists alongside ComPrism.exe, configuration is stored in'
        '# config.json in this same directory instead of %APPDATA%\ComPrism\config.json.'
        '# Remove this file (and any local config.json) to revert to %APPDATA% storage.'
        ''
    ) -join "`n"
    Write-Utf8NoBom -Path (Join-Path $PortableDir 'portable.flag') -Content $PortableFlagContent

    $PortableReadmeContent = @(
        "ComPrism v$Version (Windows x64 Portable)"
        "=========================================="
        ""
        "Quick Start"
        "-----------"
        "1. Double-click ComPrism.exe to launch the desktop gateway and system tray."
        "   Pass --minimized to start directly in the system tray with no window."
        "2. Add a serial board in the Dashboard, enable sharing, and connect SecureCRT"
        "   (Raw TCP or Telnet) to the board's local loopback TCP port (e.g. 127.0.0.1:4001)."
        ""
        "Portable Mode"
        "-------------"
        "Because portable.flag is present in this folder, ComPrism reads and writes"
        "config.json in this same directory without touching %APPDATA%\ComPrism."
        "Override at any time with the COMPRISM_CONFIG environment variable."
        ""
        "Local Loopback Endpoints (127.0.0.1 only)"
        "-----------------------------------------"
        "- HTTP REST API:       http://127.0.0.1:4000/api/v1/ports"
        "- MCP Streamable HTTP: http://127.0.0.1:4000/mcp"
        "- Health Check:        http://127.0.0.1:4000/health"
        ""
        "cprism CLI Examples"
        "-------------------"
        "  cprism list"
        "  cprism exec COM3 ""uname -a"""
        "  cprism exec COM3 ""printenv"" --mode raw_line --timeout 5000"
        "  cprism read COM3 -n 50"
        "  cprism key COM3 ctrl-c"
        "  cprism --mcp-stdio"
        ""
        "Set COMPRISM_ADDR or pass --addr http://127.0.0.1:<port> when using a custom API port."
        ""
    ) -join "`r`n"
    Write-Utf8NoBom -Path (Join-Path $PortableDir 'README.txt') -Content $PortableReadmeContent

    $PortableZipName = "ComPrism-v$Version-win-x64-portable.zip"
    $PortableZipPath = Join-Path $DistRoot $PortableZipName

    Write-Host "`n==> Create portable archive ($PortableZipPath)" -ForegroundColor Cyan
    Compress-Archive -Path (Join-Path $PortableDir '*') -DestinationPath $PortableZipPath -Force

    $Artifacts = [System.Collections.Generic.List[System.IO.FileInfo]]::new()
    $Artifacts.Add((Get-Item -LiteralPath $PortableZipPath))

    if ($IncludeNsis) {
        Invoke-Step -Label 'Build NSIS installer (npm --prefix ui run tauri -- build --bundles nsis)' -Command {
            npm --prefix ui run tauri -- build --bundles nsis
        }

        $NsisBundleDir = Join-Path $RepoRoot 'target\release\bundle\nsis'
        $NsisInstallers = @(Get-ChildItem -LiteralPath $NsisBundleDir -Filter '*-setup.exe' -File -ErrorAction SilentlyContinue)
        if ($NsisInstallers.Count -eq 0) {
            throw "No NSIS *-setup.exe installer found in $NsisBundleDir."
        }

        foreach ($installer in $NsisInstallers) {
            $destInstaller = Join-Path $DistRoot $installer.Name
            Copy-Item -LiteralPath $installer.FullName -Destination $destInstaller -Force
            $Artifacts.Add((Get-Item -LiteralPath $destInstaller))
        }
    }

    $SortedArtifacts = @($Artifacts | Sort-Object -Property Name)
    $ChecksumLines = [System.Collections.Generic.List[string]]::new()
    $SummaryRows = [System.Collections.Generic.List[psobject]]::new()

    foreach ($artifact in $SortedArtifacts) {
        $hash = (Get-FileHash -LiteralPath $artifact.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $ChecksumLines.Add("$hash  $($artifact.Name)")
        $SummaryRows.Add([pscustomobject]@{
            Name   = $artifact.Name
            Path   = $artifact.FullName
            Bytes  = $artifact.Length
            SizeMB = [math]::Round($artifact.Length / 1MB, 2)
            Sha256 = $hash
        })
    }

    $Sha256SumsPath = Join-Path $DistRoot 'SHA256SUMS.txt'
    Write-Utf8NoBom -Path $Sha256SumsPath -Content (($ChecksumLines -join "`n") + "`n")

    $StagedDesktop = Get-Item -LiteralPath (Join-Path $PortableDir 'ComPrism.exe')
    $StagedCli = Get-Item -LiteralPath (Join-Path $PortableDir 'cprism.exe')

    Write-Host "`n==> Staged Portable Binaries" -ForegroundColor Green
    Write-Host ("  ComPrism.exe : {0,10} bytes ({1:N2} MB)" -f $StagedDesktop.Length, ($StagedDesktop.Length / 1MB))
    Write-Host ("  cprism.exe   : {0,10} bytes ({1:N2} MB)" -f $StagedCli.Length, ($StagedCli.Length / 1MB))

    Write-Host "`n==> Release Artifacts ($DistRoot)" -ForegroundColor Green
    foreach ($row in $SummaryRows) {
        Write-Host ("  {0}" -f $row.Path)
        Write-Host ("    Size   : {0:N2} MB ({1} bytes)" -f $row.SizeMB, $row.Bytes)
        Write-Host ("    SHA256 : {0}" -f $row.Sha256)
    }
    Write-Host ("  {0}" -f $Sha256SumsPath)
} finally {
    Pop-Location
}
