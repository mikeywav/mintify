# Builds mintify.exe and the installer (dist\Mintify-Setup-x.y.z.exe).
# Installs Inno Setup through winget if it's missing.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

Write-Host "==> Building Mintify (release)..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# where cargo puts the exe (can be outside the project via .cargo\config.toml)
$targetDir = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$exeDir = Join-Path $targetDir "release"

function Find-ISCC {
    $paths = @(
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )
    return $paths | Where-Object { Test-Path $_ } | Select-Object -First 1
}

$iscc = Find-ISCC
if (-not $iscc) {
    Write-Host "==> Inno Setup not found, installing..." -ForegroundColor Cyan
    winget install -e --id JRSoftware.InnoSetup --accept-source-agreements --accept-package-agreements
    $iscc = Find-ISCC
    if (-not $iscc) { throw "Inno Setup not found. Install it from https://jrsoftware.org/isdl.php" }
}

Write-Host "==> Building installer..." -ForegroundColor Cyan
& $iscc "/DExeDir=$exeDir" (Join-Path $PSScriptRoot "mintify.iss")
if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed" }

$out = Get-ChildItem (Join-Path (Get-Location) "dist") -Filter "Mintify-Setup-*.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Write-Host ""
Write-Host "Done: $($out.FullName)" -ForegroundColor Green
