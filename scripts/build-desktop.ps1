param(
    [ValidateSet("release", "debug", "test")]
    [string]$Mode = "release"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

$tmpDir = Join-Path $RepoRoot "target\build-tmp"
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
$env:TEMP = $tmpDir
$env:TMP = $tmpDir

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
$mingwBin = Join-Path $env:USERPROFILE "sdk\winlibs\mingw64\bin"
$w64Bin = Join-Path $env:USERPROFILE ".tools\w64devkit\bin"
foreach ($p in @($w64Bin, $mingwBin, $cargoBin)) {
    if ((Test-Path $p) -and ($env:PATH -notlike "*$p*")) {
        $env:PATH = "$p;$env:PATH"
    }
}

if ($Mode -eq "test") {
    Write-Host "[ChaoBot] Running workspace tests..." -ForegroundColor Cyan
    cargo test --workspace --lib
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Push-Location (Join-Path $RepoRoot "desktop")
    try {
        npm run typecheck
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally {
        Pop-Location
    }
    Write-Host "[ChaoBot] All tests and typechecks passed." -ForegroundColor Green
    exit 0
}

Write-Host "[ChaoBot] Building desktop frontend (desktop/dist)..." -ForegroundColor Cyan
Push-Location (Join-Path $RepoRoot "desktop")
try {
    npm run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

$outDir = Join-Path $RepoRoot "release"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

if ($Mode -eq "release") {
    Write-Host "[ChaoBot] Building stripped release binary..." -ForegroundColor Cyan
    cargo build --release -p chaobot-desktop --features tauri/custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $src = Join-Path $RepoRoot "target\release\chaobot-desktop.exe"
    $dllSrc = Join-Path $RepoRoot "target\release\WebView2Loader.dll"
    $dst = Join-Path $outDir "ChaoBot.exe"
} else {
    Write-Host "[ChaoBot] Building debug binary..." -ForegroundColor Cyan
    cargo build -p chaobot-desktop --features tauri/custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $src = Join-Path $RepoRoot "target\debug\chaobot-desktop.exe"
    $dllSrc = Join-Path $RepoRoot "target\debug\WebView2Loader.dll"
    $dst = Join-Path $outDir "ChaoBot-debug.exe"
}

Copy-Item -Force $src $dst
if (Test-Path $dllSrc) {
    Copy-Item -Force $dllSrc (Join-Path $outDir "WebView2Loader.dll")
}
$info = Get-Item $dst
$mb = [math]::Round($info.Length / 1MB, 2)
Write-Host "[ChaoBot] Built: $($info.FullName) ($mb MB, $($info.LastWriteTime))" -ForegroundColor Green
