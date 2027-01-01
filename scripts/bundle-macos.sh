#!/bin/bash
set -euo pipefail

cd -- "$(dirname -- "$0")/.."
binary=${1:-target/release/leo-code}
contents="target/Leo Code.app/Contents"

if [[ ! -f "$binary" ]]; then
    printf 'Missing %s. Run cargo build --release first.\n' "$binary" >&2
    exit 1
fi

version=$(awk -F '"' '
    /^\[package\]$/ { in_package = 1; next }
    /^\[/ { in_package = 0 }
    in_package && /^[[:space:]]*version[[:space:]]*=/ { print $2; exit }
' Cargo.toml)
if [[ -z "$version" ]]; then
    printf 'Could not read the package version from Cargo.toml.\n' >&2
    exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
iconset="$tmp/leo.iconset"
png=assets/icon.png
mkdir "$iconset"

for size in 16 32 128 256 512; do
    retina=$((size * 2))
    sips -z "$size" "$size" "$png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$retina" "$retina" "$png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$tmp/leo.icns"

mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$binary" "$contents/MacOS/leo-code"
if [[ -f target/leo-tailnet ]]; then
    install -m 755 target/leo-tailnet "$contents/MacOS/leo-tailnet"
    install -m 644 target/leo-tailnet.LICENSES "$contents/Resources/leo-tailnet-LICENSES"
fi
install -m 644 vendor/pele/LICENSE "$contents/Resources/pele-LICENSE"
install -m 644 "$tmp/leo.icns" "$contents/Resources/leo.icns"
cat > "$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Leo Code</string>
    <key>CFBundleDisplayName</key>
    <string>Leo Code</string>
    <key>CFBundleIdentifier</key>
    <string>dev.leo.code</string>
    <key>CFBundleExecutable</key>
    <string>leo-code</string>
    <key>CFBundleIconFile</key>
    <string>leo</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>NSAppTransportSecurity</key>
    <dict>
        <key>NSAllowsLocalNetworking</key>
        <true/>
    </dict>
</dict>
</plist>
EOF
