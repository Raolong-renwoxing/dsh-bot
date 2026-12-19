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
pnpm exec tauri dev
exit $LASTEXITCODE
