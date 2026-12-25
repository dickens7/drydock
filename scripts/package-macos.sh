#!/usr/bin/env bash
# Run on a native macOS host with Xcode and the Rust toolchain installed.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "Packaging requires macOS" >&2; exit 1; }
arch=$(uname -m)
case "$arch" in
    arm64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) echo "Unsupported Mac architecture $arch" >&2; exit 1 ;;
esac
[[ "$arch" == "${DRYDOCK_ARCH:-$arch}" ]] || { echo "Runner architecture mismatch" >&2; exit 1; }
export MACOSX_DEPLOYMENT_TARGET=12.0
version="${DRYDOCK_VERSION:-}"
if [[ -z "$version" ]]; then
    pkg=$(cargo pkgid --locked -p drydock-mac)
    version="${pkg##*[@#]}"
fi
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid version" >&2; exit 1; }
build="${GITHUB_RUN_NUMBER:-1}"
[[ "$build" =~ ^[0-9]+$ ]] || exit 1

# Only build the two Mac entry points and their shared dependencies.
cargo build --locked --release --target "$target" -p drydock-mac -p freesyncd
bin="${CARGO_TARGET_DIR:-target}/$target/release"
name="drydock-macos-$arch"
out="$PWD/target/packages/macos-$arch"
mkdir -p "$out"
work=$(mktemp -d "$PWD/target/pkg-mac.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/root/Drydock.app"
contents="$app/Contents"
res="$contents/Resources"
plist="$contents/Info.plist"
mkdir -p "$contents/MacOS" "$res" "$work/Drydock.iconset"
install -m 755 "$bin/drydock-mac" "$contents/MacOS/Drydock"
install -m 755 "$bin/freesyncd" "$contents/MacOS/freesyncd"
cp packaging/macos/Info.plist "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "$build" "$plist"
plutil -lint "$plist"
cp assets/drydock-256.png "$res/Drydock.png"
cp LICENSE README.md docs/FREESYNC.md "$res/"
cp vendor/freesync/LICENSE "$res/LICENSE-FreeSync.txt"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        suffix=""
        if [[ "$scale" == 2 ]]; then suffix=@2x; fi
        pixels=$((size * scale))
        sips -z "$pixels" "$pixels" "$res/Drydock.png" \
            --out "$work/Drydock.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done
iconutil -c icns "$work/Drydock.iconset" -o "$res/Drydock.icns"

# Sign nested code first. Local ad-hoc signatures require no account credentials.
for program in Drydock freesyncd; do
    lipo "$contents/MacOS/$program" -verify_arch "$arch"
done
codesign --force --sign - --timestamp=none --identifier com.dickens7.drydock.freesyncd "$contents/MacOS/freesyncd"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict --verbose=2 "$app"

# Install in /Applications even if Finder has indexed another copy elsewhere.
pkgbuild --analyze --root "$work/root" "$work/components.plist"
/usr/libexec/PlistBuddy -c 'Set :0:BundleIsRelocatable false' "$work/components.plist"
pkgbuild --root "$work/root" --component-plist "$work/components.plist" \
    --identifier com.dickens7.drydock.pkg --install-location /Applications \
    --version "$version" "$work/$name.pkg"
pkgutil --expand-full "$work/$name.pkg" "$work/expanded"
for program in Drydock freesyncd; do
    cmp "$contents/MacOS/$program" "$work/expanded/Payload/Drydock.app/Contents/MacOS/$program"
done

# Add the drag-to-Applications link only after the installer was built.
ln -s /Applications "$work/root/Applications"
hdiutil create -volname "Drydock" -srcfolder "$work/root" -format UDZO "$work/$name.dmg"
hdiutil verify "$work/$name.dmg"
mv -f "$work/$name.pkg" "$work/$name.dmg" "$out/"
cd "$out"
shasum -a 256 "$name.pkg" "$name.dmg" > "$name.sha256"
shasum -a 256 -c "$name.sha256"
echo "Verified packages under $out"
