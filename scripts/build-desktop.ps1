$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TmpDir = Join-Path $RepoRoot "target\tmp"
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
$env:TMP = $TmpDir
$env:TEMP = $TmpDir

$ExtraPaths = @(
    (Join-Path $env:USERPROFILE ".cargo\bin"),
    $(if ($env:MINGW_BIN) { $env:MINGW_BIN }),
    (Join-Path $env:USERPROFILE "sdk\winlibs\mingw64\bin")
) | Where-Object { $_ -and (Test-Path $_) }

if ($ExtraPaths.Count -gt 0) {
    $env:PATH = ($ExtraPaths -join ";") + ";" + $env:PATH
}

Set-Location $RepoRoot

Write-Host "[1/2] Building frontend (pnpm run build)..."
pnpm run build
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$RunningProc = Get-Process -Name "dsh-bot-desktop" -ErrorAction SilentlyContinue
if ($RunningProc) {
    Write-Host ""
    Write-Host "检测到 DSH Bot 正在运行（PID: $(($RunningProc.Id) -join ', ')），请先从系统托盘右键退出 DSH Bot 后再重新构建。" -ForegroundColor Yellow
    exit 1
}

Write-Host "[2/2] Building Release desktop binary (custom-protocol)..."
cargo build --release --manifest-path src-tauri/Cargo.toml --features custom-protocol
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$ExePath = Join-Path $RepoRoot "target\release\dsh-bot-desktop.exe"
$DllPath = Join-Path $RepoRoot "target\release\WebView2Loader.dll"

if (-not (Test-Path $ExePath)) {
    throw "Expected binary not found: $ExePath"
}
if (-not (Test-Path $DllPath)) {
    throw "Expected runtime DLL not found: $DllPath"
}

Write-Host ""
Write-Host "Build complete:"
Get-Item $ExePath, $DllPath | Select-Object FullName, Length, LastWriteTime | Format-Table -AutoSize
