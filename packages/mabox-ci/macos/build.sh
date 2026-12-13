#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="${SCRIPT_DIR}/build"
APP_NAME="Mabox Runner"
BUNDLE_ID="ai.openma.mabox-runner"
VERSION="${MABOX_RUNNER_VERSION:-0.1.0}"
INSTALL_APP=0
BUILD_DMG=0

for arg in "$@"; do
  case "$arg" in
    --install) INSTALL_APP=1 ;;
    --dmg) BUILD_DMG=1 ;;
    --out-dir=*) OUT_DIR="${arg#*=}" ;;
    *)
      echo "Unknown option: $arg" >&2
      echo "Usage: $0 [--install] [--dmg] [--out-dir=PATH]" >&2
      exit 1
      ;;
  esac
done

APP_BUNDLE="${OUT_DIR}/${APP_NAME}.app"
CONTENTS="${APP_BUNDLE}/Contents"
MACOS_DIR="${CONTENTS}/MacOS"
RESOURCES_DIR="${CONTENTS}/Resources"

rm -rf "${APP_BUNDLE}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

echo "[mabox-runner] Compiling SwiftUI menu bar binary (arm64, macOS 14+)..."
swiftc \
  -O \
  -target arm64-apple-macos14.0 \
  -framework AppKit \
  -framework SwiftUI \
  -framework ServiceManagement \
  "${SCRIPT_DIR}/Sources/RunnerModels.swift" \
  "${SCRIPT_DIR}/Sources/RunnerSupervisor.swift" \
  "${SCRIPT_DIR}/Sources/MaboxRunnerApp.swift" \
  -o "${MACOS_DIR}/MaboxRunner"

echo "[mabox-runner] Generating AppIcon.icns..."
ICONSET_DIR="${OUT_DIR}/AppIcon.iconset"
rm -rf "${ICONSET_DIR}"
swift "${SCRIPT_DIR}/Sources/GenerateIcon.swift" "${ICONSET_DIR}"
iconutil -c icns "${ICONSET_DIR}" -o "${RESOURCES_DIR}/AppIcon.icns"
rm -rf "${ICONSET_DIR}"

cat > "${CONTENTS}/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>MaboxRunner</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

SIGN_IDENTITY="${MAC_SIGN_IDENTITY:--}"
SIGN_KEYCHAIN="${MAC_SIGN_KEYCHAIN:-}"
echo "[mabox-runner] Signing ${APP_BUNDLE} (identity: ${SIGN_IDENTITY})..."
if [[ "${SIGN_IDENTITY}" == "-" ]]; then
  /usr/bin/codesign --force --deep --sign - "${APP_BUNDLE}"
else
  sign_args=(--force --deep --options runtime --timestamp --sign "${SIGN_IDENTITY}")
  if [[ -n "${SIGN_KEYCHAIN}" ]]; then
    sign_args+=(--keychain "${SIGN_KEYCHAIN}")
  fi
  /usr/bin/codesign "${sign_args[@]}" "${APP_BUNDLE}"
fi
/usr/bin/codesign --verify --deep --strict "${APP_BUNDLE}"

echo "[mabox-runner] Built ${APP_BUNDLE}"

if [[ "${BUILD_DMG}" == "1" ]]; then
  DMG_PATH="${OUT_DIR}/Mabox-Runner-${VERSION}-arm64.dmg"
  DMG_STAGE="${OUT_DIR}/dmg-stage"
  rm -rf "${DMG_STAGE}" "${DMG_PATH}"
  mkdir -p "${DMG_STAGE}"
  cp -R "${APP_BUNDLE}" "${DMG_STAGE}/"
  ln -s /Applications "${DMG_STAGE}/Applications"
  hdiutil create -volname "${APP_NAME}" -srcfolder "${DMG_STAGE}" -ov -format UDZO "${DMG_PATH}"
  rm -rf "${DMG_STAGE}"
  echo "[mabox-runner] Packaged ${DMG_PATH}"
fi

if [[ "${INSTALL_APP}" == "1" ]]; then
  DEST="/Applications/${APP_NAME}.app"
  echo "[mabox-runner] Installing to ${DEST}..."
  rm -rf "${DEST}"
  cp -R "${APP_BUNDLE}" "${DEST}"
  xattr -dr com.apple.quarantine "${DEST}" 2>/dev/null || true
  echo "[mabox-runner] Installed ${DEST}"
fi
