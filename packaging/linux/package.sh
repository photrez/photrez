#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/../.." && pwd)"
BINARY_PATH="${1:-${ROOT_DIR}/target/dist/photrez}"
OUT_DIR="${2:-${ROOT_DIR}/dist-out}"

APPIMAGETOOL_VERSION="1.9.1"
APPIMAGETOOL_SHA256="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/${APPIMAGETOOL_VERSION}/appimagetool-x86_64.AppImage"

VERSION="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "${ROOT_DIR}/crates/photrez/Cargo.toml" | head -n 1)"
if [ -z "${VERSION}" ]; then
  echo "error: failed to parse version from crates/photrez/Cargo.toml" >&2
  exit 1
fi
RPM_VERSION="${VERSION//-/\~}"
DEB_VERSION="${VERSION//-/\~}"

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

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "${SCRIPT_DIR}/photrez.desktop"
fi

echo "Shared library linkage for ${BINARY_PATH}:"
ldd "${BINARY_PATH}"

mkdir -p "${OUT_DIR}"
OUT_DIR="$(cd "${OUT_DIR}" && pwd)"
WORK_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

# Shared freedesktop staging layout used by .deb, .rpm, and AppDir.
STAGE_ROOT="${WORK_DIR}/stage"
mkdir -p \
  "${STAGE_ROOT}/usr/bin" \
  "${STAGE_ROOT}/usr/share/applications" \
  "${STAGE_ROOT}/usr/share/mime/packages" \
  "${STAGE_ROOT}/usr/share/icons/hicolor/128x128/apps" \
  "${STAGE_ROOT}/usr/share/icons/hicolor/512x512/apps" \
  "${STAGE_ROOT}/usr/share/icons/hicolor/scalable/apps" \
  "${STAGE_ROOT}/usr/share/doc/photrez"

install -m 755 "${BINARY_PATH}" "${STAGE_ROOT}/usr/bin/photrez"
install -m 644 "${SCRIPT_DIR}/photrez.desktop" "${STAGE_ROOT}/usr/share/applications/photrez.desktop"
install -m 644 "${SCRIPT_DIR}/photrez.xml" "${STAGE_ROOT}/usr/share/mime/packages/photrez.xml"
install -m 644 "${ROOT_DIR}/crates/photrez/assets/icons/128x128.png" "${STAGE_ROOT}/usr/share/icons/hicolor/128x128/apps/photrez.png"
install -m 644 "${ROOT_DIR}/crates/photrez/assets/icons/icon.png" "${STAGE_ROOT}/usr/share/icons/hicolor/512x512/apps/photrez.png"
install -m 644 "${ROOT_DIR}/logo.svg" "${STAGE_ROOT}/usr/share/icons/hicolor/scalable/apps/photrez.svg"
install -m 644 "${ROOT_DIR}/LICENSE" "${STAGE_ROOT}/usr/share/doc/photrez/LICENSE"
install -m 644 "${ROOT_DIR}/NOTICE" "${STAGE_ROOT}/usr/share/doc/photrez/NOTICE"
install -m 644 "${ROOT_DIR}/THIRD_PARTY.md" "${STAGE_ROOT}/usr/share/doc/photrez/THIRD_PARTY.md"

# 1. Debian package (.deb) with computed ELF runtime dependencies.
SHLIB_DIR="${WORK_DIR}/shlib"
mkdir -p "${SHLIB_DIR}/debian"
cat > "${SHLIB_DIR}/debian/control" <<'EOF'
Source: photrez
Section: graphics
Priority: optional
Maintainer: Photrez contributors <https://github.com/photrez/photrez>

Package: photrez
Architecture: amd64
Description: Native layered image editor
EOF

DEB_DEPENDS="$(cd "${SHLIB_DIR}" && dpkg-shlibdeps -O "${STAGE_ROOT}/usr/bin/photrez" | sed -n 's/^shlibs:Depends=//p')"
if [ -z "${DEB_DEPENDS}" ]; then
  echo "error: dpkg-shlibdeps returned empty Depends" >&2
  exit 1
fi

DEB_ROOT="${WORK_DIR}/deb"
mkdir -p "${DEB_ROOT}/DEBIAN"
cp -a "${STAGE_ROOT}/usr" "${DEB_ROOT}/usr"
INSTALLED_KB="$(du -sk "${DEB_ROOT}/usr" | awk '{print $1}')"

cat > "${DEB_ROOT}/DEBIAN/control" <<EOF
Package: photrez
Version: ${DEB_VERSION}
Section: graphics
Priority: optional
Architecture: amd64
Installed-Size: ${INSTALLED_KB}
Depends: ${DEB_DEPENDS}
Recommends: libvulkan1 | libgl1
Maintainer: Photrez contributors <https://github.com/photrez/photrez>
Homepage: https://photrez.github.io
Description: Native layered image editor
 Local-first native image editor written in Rust with GPUI.
 Supports layered .ptz projects, raster images, shapes, text,
 blend modes, and multi-format save and export.
EOF

for hook in postinst postrm; do
  cat > "${DEB_ROOT}/DEBIAN/${hook}" <<'EOF'
#!/bin/sh
set -e
update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
update-mime-database /usr/share/mime >/dev/null 2>&1 || true
gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
EOF
  chmod 0755 "${DEB_ROOT}/DEBIAN/${hook}"
done

DEB_PATH="${OUT_DIR}/Photrez-${VERSION}-linux-amd64.deb"
dpkg-deb --root-owner-group --build "${DEB_ROOT}" "${DEB_PATH}"

# 2. RPM package (.rpm) built from the same freedesktop staging layout.
RPM_TOPDIR="${WORK_DIR}/rpmbuild"
mkdir -p "${RPM_TOPDIR}"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
rpmbuild \
  --define "_topdir ${RPM_TOPDIR}" \
  --define "photrez_version ${RPM_VERSION}" \
  --define "photrez_stage ${STAGE_ROOT}" \
  -bb "${SCRIPT_DIR}/photrez.spec"

BUILT_RPM="$(find "${RPM_TOPDIR}/RPMS/x86_64" -maxdepth 1 -name '*.rpm' | head -n 1)"
if [ -z "${BUILT_RPM}" ] || [ ! -f "${BUILT_RPM}" ]; then
  echo "error: rpmbuild did not produce an x86_64 RPM" >&2
  exit 1
fi
RPM_PATH="${OUT_DIR}/Photrez-${VERSION}-linux-x86_64.rpm"
cp "${BUILT_RPM}" "${RPM_PATH}"

# 3. AppImage built with pinned appimagetool and no bundled system libraries.
APPIMAGETOOL="${WORK_DIR}/appimagetool-x86_64.AppImage"
curl -fsSL --retry 3 "${APPIMAGETOOL_URL}" -o "${APPIMAGETOOL}"
echo "${APPIMAGETOOL_SHA256}  ${APPIMAGETOOL}" | sha256sum -c -
chmod +x "${APPIMAGETOOL}"

APPDIR="${WORK_DIR}/Photrez.AppDir"
mkdir -p "${APPDIR}"
cp -a "${STAGE_ROOT}/usr" "${APPDIR}/usr"
install -m 644 "${SCRIPT_DIR}/photrez.desktop" "${APPDIR}/photrez.desktop"
install -m 644 "${ROOT_DIR}/crates/photrez/assets/icons/icon.png" "${APPDIR}/photrez.png"
ln -s photrez.png "${APPDIR}/.DirIcon"

cat > "${APPDIR}/AppRun" <<'EOF'
#!/bin/sh
set -eu
HERE="$(CDPATH="" cd -- "$(dirname -- "$0")" && pwd)"
exec "${HERE}/usr/bin/photrez" "$@"
EOF
chmod 0755 "${APPDIR}/AppRun"

APPIMAGE_PATH="${OUT_DIR}/Photrez-${VERSION}-linux-x86_64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL}" --no-appstream "${APPDIR}" "${APPIMAGE_PATH}"
chmod +x "${APPIMAGE_PATH}"

# 4. Portable archive (.tar.xz).
PORTABLE_DIR="${WORK_DIR}/portable"
mkdir -p "${PORTABLE_DIR}"
install -m 755 "${BINARY_PATH}" "${PORTABLE_DIR}/photrez"
install -m 644 "${ROOT_DIR}/LICENSE" "${PORTABLE_DIR}/LICENSE"
install -m 644 "${ROOT_DIR}/NOTICE" "${PORTABLE_DIR}/NOTICE"
install -m 644 "${ROOT_DIR}/THIRD_PARTY.md" "${PORTABLE_DIR}/THIRD_PARTY.md"

TAR_PATH="${OUT_DIR}/Photrez-${VERSION}-linux-x64-portable.tar.xz"
tar -cJf "${TAR_PATH}" -C "${PORTABLE_DIR}" photrez LICENSE NOTICE THIRD_PARTY.md

# Smoke checks for all 4 Linux artifacts.
for artifact in "${DEB_PATH}" "${RPM_PATH}" "${APPIMAGE_PATH}" "${TAR_PATH}"; do
  size="$(stat -c%s "${artifact}")"
  if [ "${size}" -lt 1048576 ]; then
    echo "error: artifact too small (${size} bytes): ${artifact}" >&2
    exit 1
  fi
  echo "Built ${artifact} (${size} bytes)"
done

echo "--- .deb metadata ---"
dpkg-deb -I "${DEB_PATH}"
DEB_FILES="$(dpkg-deb -c "${DEB_PATH}")"
for expected in \
  "./usr/bin/photrez" \
  "./usr/share/applications/photrez.desktop" \
  "./usr/share/mime/packages/photrez.xml" \
  "./usr/share/icons/hicolor/128x128/apps/photrez.png" \
  "./usr/share/icons/hicolor/512x512/apps/photrez.png" \
  "./usr/share/icons/hicolor/scalable/apps/photrez.svg" \
  "./usr/share/doc/photrez/LICENSE" \
  "./usr/share/doc/photrez/NOTICE" \
  "./usr/share/doc/photrez/THIRD_PARTY.md"; do
  if ! printf '%s\n' "${DEB_FILES}" | grep -Fq "${expected}"; then
    echo "error: .deb missing ${expected}" >&2
    exit 1
  fi
done

echo "--- .rpm requires ---"
rpm -qpR "${RPM_PATH}"
RPM_FILES="$(rpm -qpl "${RPM_PATH}")"
for expected in \
  "/usr/bin/photrez" \
  "/usr/share/applications/photrez.desktop" \
  "/usr/share/mime/packages/photrez.xml" \
  "/usr/share/icons/hicolor/128x128/apps/photrez.png" \
  "/usr/share/icons/hicolor/512x512/apps/photrez.png" \
  "/usr/share/icons/hicolor/scalable/apps/photrez.svg" \
  "/usr/share/doc/photrez/LICENSE" \
  "/usr/share/doc/photrez/NOTICE" \
  "/usr/share/doc/photrez/THIRD_PARTY.md"; do
  if ! printf '%s\n' "${RPM_FILES}" | grep -Fxq "${expected}"; then
    echo "error: .rpm missing ${expected}" >&2
    exit 1
  fi
done

EXTRACT_DIR="${WORK_DIR}/appimage-extract"
mkdir -p "${EXTRACT_DIR}"
(
  cd "${EXTRACT_DIR}"
  APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGE_PATH}" --appimage-extract >/dev/null
)
test -x "${EXTRACT_DIR}/squashfs-root/AppRun"
test -x "${EXTRACT_DIR}/squashfs-root/usr/bin/photrez"
test -s "${EXTRACT_DIR}/squashfs-root/photrez.desktop"
test -s "${EXTRACT_DIR}/squashfs-root/usr/share/doc/photrez/LICENSE"
test -s "${EXTRACT_DIR}/squashfs-root/usr/share/doc/photrez/NOTICE"
test -s "${EXTRACT_DIR}/squashfs-root/usr/share/doc/photrez/THIRD_PARTY.md"

TAR_LIST="$(tar -tJf "${TAR_PATH}")"
for expected in photrez LICENSE NOTICE THIRD_PARTY.md; do
  if ! printf '%s\n' "${TAR_LIST}" | grep -Fxq "${expected}"; then
    echo "error: portable tar.xz missing ${expected}" >&2
    exit 1
  fi
done
