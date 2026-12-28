#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
BINARY_PATH="${1:-${ROOT_DIR}/target/dist/photrez}"
OUT_DIR="${2:-${ROOT_DIR}/dist-out}"

VERSION="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "${ROOT_DIR}/crates/photrez/Cargo.toml" | head -n 1)"
if [ -z "${VERSION}" ]; then
  echo "error: failed to parse version from crates/photrez/Cargo.toml" >&2
  exit 1
fi

if [ ! -f "${BINARY_PATH}" ]; then
  echo "error: missing Photrez binary at ${BINARY_PATH}" >&2
  exit 1
fi
BINARY_PATH="$(cd "$(dirname "${BINARY_PATH}")" && pwd)/$(basename "${BINARY_PATH}")"

for notice in LICENSE NOTICE THIRD_PARTY.md; do
  if [ ! -s "${ROOT_DIR}/${notice}" ]; then
    echo "error: missing or empty notice file: ${notice}" >&2
    exit 1
  fi
done

mkdir -p "${OUT_DIR}"
OUT_DIR="$(cd "${OUT_DIR}" && pwd)"
WORK_DIR="$(cd "$(mktemp -d)" && pwd -P)"
MOUNT_DIR=""
cleanup() {
  if [ -n "${MOUNT_DIR}" ]; then
    hdiutil detach "${MOUNT_DIR}" -quiet 2>/dev/null || true
  fi
  rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

APP_BUNDLE="${WORK_DIR}/Photrez.app"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

install -m 755 "${BINARY_PATH}" "${APP_BUNDLE}/Contents/MacOS/photrez"
cp "${ROOT_DIR}/crates/photrez/assets/icons/icon.icns" "${APP_BUNDLE}/Contents/Resources/icon.icns"
cp "${ROOT_DIR}/LICENSE" "${APP_BUNDLE}/Contents/Resources/LICENSE"
cp "${ROOT_DIR}/NOTICE" "${APP_BUNDLE}/Contents/Resources/NOTICE"
cp "${ROOT_DIR}/THIRD_PARTY.md" "${APP_BUNDLE}/Contents/Resources/THIRD_PARTY.md"

sed "s/@VERSION@/${VERSION}/g" "${SCRIPT_DIR}/Info.plist.in" > "${APP_BUNDLE}/Contents/Info.plist"
plutil -lint "${APP_BUNDLE}/Contents/Info.plist"

# Ad-hoc signing is required for Apple Silicon execution.
codesign --force --deep --sign - "${APP_BUNDLE}"
codesign --verify --deep --strict "${APP_BUNDLE}"

PORTABLE_TAR="${OUT_DIR}/Photrez-${VERSION}-macos-arm64-portable.tar.gz"
COPYFILE_DISABLE=1 tar -czf "${PORTABLE_TAR}" -C "${WORK_DIR}" Photrez.app

DMG_STAGE="${WORK_DIR}/dmg-stage"
mkdir -p "${DMG_STAGE}"
cp -R "${APP_BUNDLE}" "${DMG_STAGE}/Photrez.app"
ln -s /Applications "${DMG_STAGE}/Applications"

DMG_PATH="${OUT_DIR}/Photrez-${VERSION}-macos-arm64.dmg"
rm -f "${DMG_PATH}"
hdiutil create \
  -volname "Photrez ${VERSION}" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}"

# Smoke-check outputs (> 1 MB, archive contents, mounted DMG contents and signature).
for artifact in "${DMG_PATH}" "${PORTABLE_TAR}"; do
  size="$(stat -f%z "${artifact}")"
  if [ "${size}" -lt 1048576 ]; then
    echo "error: artifact too small (${size} bytes): ${artifact}" >&2
    exit 1
  fi
  echo "Built ${artifact} (${size} bytes)"
done

TAR_LIST="$(tar -tzf "${PORTABLE_TAR}")"
for expected in \
  "Photrez.app/Contents/MacOS/photrez" \
  "Photrez.app/Contents/Info.plist" \
  "Photrez.app/Contents/Resources/icon.icns" \
  "Photrez.app/Contents/Resources/LICENSE" \
  "Photrez.app/Contents/Resources/NOTICE" \
  "Photrez.app/Contents/Resources/THIRD_PARTY.md"; do
  if ! printf '%s\n' "${TAR_LIST}" | grep -Fxq "${expected}"; then
    echo "error: portable archive missing ${expected}" >&2
    exit 1
  fi
done

MOUNT_DIR="${WORK_DIR}/dmg-mount"
mkdir -p "${MOUNT_DIR}"
hdiutil attach "${DMG_PATH}" -readonly -nobrowse -mountpoint "${MOUNT_DIR}" -quiet
test -x "${MOUNT_DIR}/Photrez.app/Contents/MacOS/photrez"
test -L "${MOUNT_DIR}/Applications"
test -s "${MOUNT_DIR}/Photrez.app/Contents/Resources/LICENSE"
test -s "${MOUNT_DIR}/Photrez.app/Contents/Resources/NOTICE"
test -s "${MOUNT_DIR}/Photrez.app/Contents/Resources/THIRD_PARTY.md"
codesign --verify --deep --strict "${MOUNT_DIR}/Photrez.app"
hdiutil detach "${MOUNT_DIR}" -quiet
MOUNT_DIR=""
