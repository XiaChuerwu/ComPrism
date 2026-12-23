#!/usr/bin/env pwsh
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

Push-Location $RepoRoot
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        if (Test-Path $PortableToolchainScript) {
            Write-Host "Loading portable Rust/MSVC toolchain from $PortableToolchainScript..." -ForegroundColor Yellow
            . $PortableToolchainScript
        } else {
            throw "cargo not found in PATH and portable toolchain script missing at $PortableToolchainScript."
        }
    }

    Invoke-Step -Label 'UI Typecheck (npm --prefix ui run typecheck)' -Command {
        npm --prefix ui run typecheck
    }

    Invoke-Step -Label 'UI Production Build (npm --prefix ui run build)' -Command {
        npm --prefix ui run build
    }

    Invoke-Step -Label 'Rust Format Check (cargo fmt --all -- --check)' -Command {
        cargo fmt --all -- --check
    }

    Invoke-Step -Label 'Rust Clippy Check (cargo clippy --workspace --all-targets -- -D warnings)' -Command {
        cargo clippy --workspace --all-targets -- -D warnings
    }

    Invoke-Step -Label 'Rust Test Suite (cargo test --workspace)' -Command {
        cargo test --workspace
    }

    Write-Host "`nAll ComPrism checks passed." -ForegroundColor Green
} finally {
    Pop-Location
}
