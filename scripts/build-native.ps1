param([switch]$Offline, [switch]$ChatOnly, [switch]$Test)

$ErrorActionPreference = 'Stop'
$previousTarget = $env:CARGO_TARGET_DIR
$previousShaders = $env:GPUI_SHADERS_DIR
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $root = (Get-Location).Path
    $env:CARGO_TARGET_DIR = Join-Path $root 'target'
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    $target = (rustc -vV | Select-String '^host: ').Line.Substring(6)
    if ($target -ne 'x86_64-pc-windows-gnu') { throw "This build recipe uses Windows GNU x64. Current target is $target" }
    if (!$ChatOnly) {
        cargo build --release @options -p chaobot-desktop --bin chaobot-desktop
        if ($LASTEXITCODE) { throw 'Resident build failed' }

        $env:CARGO_TARGET_DIR = Join-Path $root 'target/c2-quick'
        cargo build --release @options --manifest-path desktop/quick/Cargo.toml
        if ($LASTEXITCODE) { throw 'Quick input build failed' }
    }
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
    if ($LASTEXITCODE) { throw 'GPUI build failed' }
    if ($Test) {
        cargo test @options --config $paths --manifest-path desktop/native/Cargo.toml
        if ($LASTEXITCODE) { throw 'GPUI tests failed' }
    }
    if ($ChatOnly) {
        Get-Item "$env:CARGO_TARGET_DIR/release/chaobot-native.exe" | Select-Object FullName,Length
        return
    }
    $out = Join-Path $root 'target/native-bundle'
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    Copy-Item -LiteralPath target/release/chaobot-desktop.exe -Destination "$out/ChaoBot.exe"
    Copy-Item -LiteralPath target/c2-quick/release/chaobot-quick.exe,target/c2/release/chaobot-native.exe -Destination $out
    Copy-Item -LiteralPath "$local/LICENSE-APACHE" -Destination "$out/GPUI-LICENSE-APACHE.txt"
    Copy-Item -LiteralPath LICENSE-APACHE,LICENSE-MIT,NOTICE,desktop/native/README.md,desktop/native/assets/LUCIDE-LICENSE.txt -Destination $out
    Get-ChildItem -LiteralPath $out | Select-Object Name,Length
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:GPUI_SHADERS_DIR = $previousShaders
    Pop-Location
}
