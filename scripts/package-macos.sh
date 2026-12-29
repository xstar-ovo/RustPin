#!/usr/bin/env bash
# 将已编译的 macOS arm64 可执行文件打包为 RustShot.app 与 DMG 安装包。
# 用法：bash scripts/package-macos.sh [dev|release]
set -euo pipefail

CHANNEL="${1:-release}"
case "$CHANNEL" in
    dev | release) ;;
    *)
        echo "未知发布通道: $CHANNEL（可选 dev / release）" >&2
        exit 1
        ;;
esac

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="$(awk '
    /^\[workspace\.package\]/ { in_pkg = 1; next }
    /^\[/ { in_pkg = 0 }
    in_pkg && /^version[[:space:]]*=/ {
        gsub(/"/, "", $0)
        sub(/^version[[:space:]]*=[[:space:]]*/, "", $0)
        sub(/[[:space:]]+$/, "", $0)
        print
        exit
    }
' Cargo.toml)"
if [[ -z "$VERSION" ]]; then
    echo "无法从 Cargo.toml 读取 workspace 版本号" >&2
    exit 1
fi

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/aarch64-apple-darwin/release/rustshot"
if [[ ! -f "$BIN" ]]; then
    echo "未找到 macOS arm64 构建产物: $BIN" >&2
    exit 1
fi

ARCHS="$(lipo -archs "$BIN")"
if [[ " $ARCHS " != *" arm64 "* ]]; then
    echo "构建产物不是 arm64 架构: $ARCHS" >&2
    exit 1
fi

DIST="$ROOT/dist"
APP="$DIST/macos/RustShot.app"
CONTENTS="$APP/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RESOURCES_DIR="$CONTENTS/Resources"
ICONSET="$DIST/AppIcon.iconset"

rm -rf "$DIST/macos" "$ICONSET"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR" "$ICONSET"

# 1. 生成 .app Bundle 与 Info.plist
cp "$BIN" "$MACOS_DIR/rustshot"
chmod 755 "$MACOS_DIR/rustshot"
printf 'APPL????' > "$CONTENTS/PkgInfo"

cat > "$CONTENTS/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>RustShot</string>
    <key>CFBundleExecutable</key>
    <string>rustshot</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.xstar-ovo.rustshot</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>RustShot</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>RustShot 在录入音频或麦克风时访问音频输入设备。</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>RustShot 发送系统通知或打开系统设置时需要此权限。</string>
    <key>NSScreenCaptureUsageDescription</key>
    <string>RustShot 需要访问屏幕内容以完成截图、贴图与录屏。</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>NSHumanReadableCopyright</key>
    <string>Copyright © 2026 xstar-ovo. MIT License.</string>
</dict>
</plist>
EOF
plutil -lint "$CONTENTS/Info.plist" >/dev/null

# 2. 由 assets/icon.png 生成 macOS .icns 图标
for SIZE in 16 32 128 256 512; do
    DOUBLE=$((SIZE * 2))
    sips -z "$SIZE" "$SIZE" assets/icon.png --out "$ICONSET/icon_${SIZE}x${SIZE}.png" >/dev/null
    sips -z "$DOUBLE" "$DOUBLE" assets/icon.png --out "$ICONSET/icon_${SIZE}x${SIZE}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$RESOURCES_DIR/AppIcon.icns"
rm -rf "$ICONSET"

# 2.5 ad-hoc 签名：未签名 arm64 二进制在 quarantine 下会被 Gatekeeper 报“已损坏”
codesign --force --deep --sign - "$APP"

# 3. 生成 DMG 安装包（拖入 Applications 即安装）
if [[ "$CHANNEL" == "dev" ]]; then
    DMG_NAME="RustShot-dev-macos-arm64.dmg"
    VOLUME_NAME="RustShot Preview"
else
    DMG_NAME="RustShot-macos-arm64.dmg"
    VOLUME_NAME="RustShot"
fi

STAGE="$DIST/macos/dmg-root"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/RustShot.app"
ln -s /Applications "$STAGE/Applications"
rm -f "$DIST/$DMG_NAME" "$DIST/$DMG_NAME.sha256"
hdiutil create \
    -volname "$VOLUME_NAME" \
    -srcfolder "$STAGE" \
    -ov \
    -format UDZO \
    "$DIST/$DMG_NAME" >/dev/null

# 4. 同时导出应用内自动更新所需的裸可执行文件与校验文件
UPDATER_NAME="rustshot-macos-arm64"
cp "$BIN" "$DIST/$UPDATER_NAME"
chmod 755 "$DIST/$UPDATER_NAME"

(
    cd "$DIST"
    shasum -a 256 "$DMG_NAME" > "$DMG_NAME.sha256"
    shasum -a 256 "$UPDATER_NAME" > "$UPDATER_NAME.sha256"
)

echo "macOS arm64 打包完成 [$CHANNEL]"
echo "  App Bundle: dist/macos/RustShot.app (v$VERSION)"
echo "  DMG:        dist/$DMG_NAME"
echo "  在线更新:   dist/$UPDATER_NAME"
