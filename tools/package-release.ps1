<#
.SYNOPSIS
    Builds GvG Cooldown Tracker as a single standalone Windows executable.
.DESCRIPTION
    Produces dist\gvg-tracker.exe (with embedded default profile & templates)
    and dist\SHA256SUMS.txt ready for direct execution or GitHub Releases upload.
#>
[CmdletBinding()]
param(
    [string]$Toolchain = "",
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$ClientDir = Join-Path $RepoRoot "client"
$DistDir = Join-Path $RepoRoot "dist"

# Auto-detect GNU toolchain when MSVC link.exe is unavailable locally.
if (-not $Toolchain) {
    $hasLink = Get-Command link.exe -ErrorAction SilentlyContinue
    if (-not $hasLink -and (Test-Path "C:\msys64\mingw64\bin")) {
        $env:PATH = "C:\msys64\mingw64\bin;" + $env:PATH
        $Toolchain = "+stable-x86_64-pc-windows-gnu"
    }
}

$cargoArgs = @()
if ($Toolchain) { $cargoArgs += $Toolchain }

Push-Location $ClientDir
try {
    if (-not $SkipTests) {
        Write-Host "Running clippy and unit tests..."
        & cargo @cargoArgs clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        & cargo @cargoArgs test --lib
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "Building standalone release binary..."
    & cargo @cargoArgs build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

$exeSrc = Join-Path $ClientDir "target\release\gvg-tracker.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc"
}

if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$exeDst = Join-Path $DistDir "gvg-tracker.exe"
Copy-Item $exeSrc $exeDst -Force

$exeHash = (Get-FileHash $exeDst -Algorithm SHA256).Hash.ToLowerInvariant()
$sumsPath = Join-Path $DistDir "SHA256SUMS.txt"
[System.IO.File]::WriteAllText($sumsPath, "$exeHash  gvg-tracker.exe`n", [System.Text.ASCIIEncoding]::new())

$sizeMb = [Math]::Round((Get-Item $exeDst).Length / 1MB, 2)
Write-Host ""
Write-Host "Built standalone release executable:"
Write-Host "  EXE : $exeDst ($sizeMb MB)"
Write-Host "  SHA : $sumsPath"
Get-Content $sumsPath
