#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=13.0
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
export CARGO_TARGET_DIR="$PWD/target/macos"
version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' desktop/resident/Cargo.toml | head -1)"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
if [[ "${GITHUB_REF_TYPE:-}" == tag && "$GITHUB_REF_NAME" != "v$version" ]]; then
    echo "Release tag does not match ChaoBot $version" >&2
    exit 1
fi

mkdir -p "$CARGO_TARGET_DIR"
stage="$(mktemp -d "$CARGO_TARGET_DIR/stage.XXXXXX")"
app="$stage/ChaoBot.app"
bin="$app/Contents/MacOS"
resources="$app/Contents/Resources"
mkdir -p "$bin" "$resources"
sed "s/VERSION_PLACEHOLDER/$version/g" desktop/macos/Info.plist > "$app/Contents/Info.plist"
cp LICENSE-APACHE LICENSE-MIT NOTICE "$resources/"

# Produce both slices on the same macOS runner, including the Rust engine.
for arch in arm64 x86_64; do
    xcrun swiftc -swift-version 5 -parse-as-library -O -sdk "$SDKROOT" \
        -target "$arch-apple-macosx$MACOSX_DEPLOYMENT_TARGET" \
        desktop/macos/*.swift -o "$stage/ChaoBot-$arch"
done
cargo build --locked --release -p chaobot-desktop --no-default-features --features headless \
    --bin chaobot-core --target aarch64-apple-darwin --target x86_64-apple-darwin
lipo -create "$stage/ChaoBot-arm64" "$stage/ChaoBot-x86_64" -output "$bin/ChaoBot"
lipo -create "$CARGO_TARGET_DIR"/{aarch64,x86_64}-apple-darwin/release/chaobot-core \
    -output "$bin/chaobot-core"

# Use the same icon as the Windows build. App packaging also works on
# versions of ImageIO without an ICO decoder.
if sips -s format png desktop/resident/icon.ico --out "$stage/icon.png" >/dev/null; then
    mkdir "$stage/AppIcon.iconset"
    for points in 16 32 128 256 512; do
        for scale in 1 2; do
            pixels=$(( points * scale ))
            suffix=""
            if [[ "$scale" == 2 ]]; then suffix="@2x"; fi
            sips -z "$pixels" "$pixels" "$stage/icon.png" \
                --out "$stage/AppIcon.iconset/icon_${points}x${points}$suffix.png" >/dev/null
        done
    done
    iconutil -c icns "$stage/AppIcon.iconset" -o "$resources/AppIcon.icns"
    plutil -insert CFBundleIconFile -string AppIcon "$app/Contents/Info.plist"
fi

plutil -lint "$app/Contents/Info.plist"
for binary in "$bin/ChaoBot" "$bin/chaobot-core"; do
    lipo "$binary" -verify_arch arm64 x86_64
    chmod +x "$binary"
done
codesign --force --sign - --identifier dev.chaobot.core "$bin/chaobot-core"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
"$bin/chaobot-core" --help
ditto -c -k --keepParent "$app" target/ChaoBot-macOS-universal.zip
