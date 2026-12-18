param(
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $RepoRoot
try {
    if (-not $SkipCargoBuild) {
        Write-Host "==> Building release binary (masuzu-player.exe)..."
        cargo build --release --bin masuzu-player
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    $iscc = @(
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1

    if (-not $iscc) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install via: winget install JRSoftware.InnoSetup"
    }

    Write-Host "==> Compiling installer with $iscc ..."
    & $iscc (Join-Path $PSScriptRoot "MasuzuPlayer.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC compilation failed" }

    $out = Join-Path $RepoRoot "dist\MasuzuPlayer-Setup-1.0.0.exe"
    $info = Get-Item $out
    Write-Host ("==> Ready: {0} ({1:N2} MB)" -f $info.FullName, ($info.Length / 1MB))
} finally {
    Pop-Location
}
