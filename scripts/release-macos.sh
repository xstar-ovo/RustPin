#!/usr/bin/env bash
# 本机构建 macOS arm64 产物并上传到已存在的 GitHub Release（绕过 GitHub Actions runner 排队）。
# 用法：bash scripts/release-macos.sh <tag> [dev|release]
set -euo pipefail

TAG="${1:?用法: bash scripts/release-macos.sh <tag> [dev|release]}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# 与 release.yml 一致：带 `-` 的标签走预览通道
if [[ "$TAG" == *-* ]]; then
    DEFAULT_CHANNEL="dev"
else
    DEFAULT_CHANNEL="release"
fi
CHANNEL="${2:-$DEFAULT_CHANNEL}"

export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --locked --target aarch64-apple-darwin -p rustshot-app
bash scripts/package-macos.sh "$CHANNEL"

if [[ "$CHANNEL" == "dev" ]]; then
    DMG_NAME="RustShot-dev-macos-arm64.dmg"
else
    DMG_NAME="RustShot-macos-arm64.dmg"
fi

if ! gh release view "$TAG" >/dev/null 2>&1; then
    echo "GitHub Release $TAG 不存在，请先创建草稿或正式 Release 后重试" >&2
    exit 1
fi

gh release upload "$TAG" \
    "dist/$DMG_NAME" \
    "dist/$DMG_NAME.sha256" \
    "dist/rustshot-macos-arm64" \
    "dist/rustshot-macos-arm64.sha256" \
    --clobber

echo "已上传 macOS arm64 产物到 Release $TAG"
