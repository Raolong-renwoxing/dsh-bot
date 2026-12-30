param([switch]$Offline, [switch]$Test, [switch]$Candidate)

$ErrorActionPreference = 'Stop'
$previousTarget = $env:CARGO_TARGET_DIR
$previousShaders = $env:GPUI_SHADERS_DIR
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $root = (Get-Location).Path
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    $target = (rustc -vV | Select-String '^host: ').Line.Substring(6)
    if ($target -ne 'x86_64-pc-windows-gnu') { throw "This build recipe uses Windows GNU x64. Current target is $target" }
    $env:CARGO_TARGET_DIR = Join-Path $root 'target/c2'
    $metadata = cargo metadata @options --filter-platform $target --format-version 1 --manifest-path desktop/native/Cargo.toml
    if ($LASTEXITCODE) { throw 'Cannot resolve GPUI renderer' }
    $renderer = ($metadata | ConvertFrom-Json).packages | Where-Object {
        $_.name -eq 'gpui_renderer_d3d11' -and $_.version -eq '0.3.0'
    }
    if (!$renderer) { throw 'Update the shader recipe before changing GPUI versions' }
    $source = Join-Path (Split-Path $renderer.manifest_path -Parent) 'src/shaders.hlsl'
    $env:GPUI_SHADERS_DIR = Join-Path $root 'target/c2/shaders'
    New-Item -ItemType Directory -Force -Path $env:GPUI_SHADERS_DIR | Out-Null
    gcc -O2 -municode desktop/native/shaders.c -o "$env:GPUI_SHADERS_DIR/build.exe" -ld3dcompiler_47
    if ($LASTEXITCODE) { throw 'Shader helper build failed' }
    Push-Location $env:GPUI_SHADERS_DIR
    try {
        ./build.exe $source
        if ($LASTEXITCODE) { throw 'D3D shader compilation failed' }
    } finally { Pop-Location }
    # Keep the registry and Cargo.lock intact. Cargo paths overrides require
    # the exact same dependencies as the published crate.
    $relative = 'target/c2/gpui_renderer_d3d11'
    $local = Join-Path $root $relative
    $upstream = Split-Path $renderer.manifest_path -Parent
    New-Item -ItemType Directory -Force -Path $local | Out-Null
    foreach ($item in @('Cargo.toml', 'build.rs', 'LICENSE-APACHE', 'src')) {
        Copy-Item -LiteralPath (Join-Path $upstream $item) -Destination $local -Recurse -Force
    }
    git -c core.autocrlf=false apply --directory=$relative --ignore-space-change desktop/native/gpui-0.3.0.patch
    if ($LASTEXITCODE) { throw 'GPUI 0.3.0 renderer patch failed' }
    $quoted = ConvertTo-Json -Compress $local.Replace('\','/')
    # Windows PowerShell 5.1 strips embedded quotes when passing arguments
    # to native commands; pre-escape them so cargo receives valid TOML.
    if ($PSVersionTable.PSVersion.Major -lt 7) { $quoted = $quoted.Replace('"','\"') }
    $paths = 'paths=[' + $quoted + ']'
    cargo build --release @options --config $paths --manifest-path desktop/native/Cargo.toml
    if ($LASTEXITCODE) { throw 'ChaoBot build failed' }
    if ($Test) {
        cargo test --release @options --config $paths --manifest-path desktop/native/Cargo.toml
        if ($LASTEXITCODE) { throw 'GPUI tests failed' }
        cargo test --release @options --manifest-path desktop/quick/Cargo.toml --target-dir target/c2-quick
        if ($LASTEXITCODE) { throw 'Quick input tests failed' }
    }
    $destination = if ($Candidate) { 'target/candidate' } else { 'target' }
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    $out = Join-Path $root "$destination/ChaoBot.exe"
    Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR/release/chaobot-native.exe" -Destination $out
    Get-Item -LiteralPath $out | Select-Object FullName,Length
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:GPUI_SHADERS_DIR = $previousShaders
    Pop-Location
}
