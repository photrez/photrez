#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 <tag> <title-out-path> <body-out-path>" >&2
  exit 1
fi

TAG="$1"
TITLE_OUT="$2"
BODY_OUT="$3"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
VERSION="${TAG#v}"

PREV_TAG="$(git -C "${ROOT_DIR}" tag --list 'v*' --sort=-v:refname | awk -v cur="${TAG}" '$0 != cur && $0 !~ /-/ { print; exit }')"
if [ -z "${PREV_TAG}" ]; then
  PREV_TAG="v0.1.0"
fi

CURATED="${SCRIPT_DIR}/release-notes/${TAG}.md"
if [ -f "${CURATED}" ]; then
  CUSTOM_TITLE="$(sed -n '1s/^<!-- title: \(.*\) -->$/\1/p' "${CURATED}")"
  if [ -n "${CUSTOM_TITLE}" ]; then
    printf '%s\n' "${CUSTOM_TITLE}" > "${TITLE_OUT}"
    TAIL_START=2
  else
    printf 'Photrez %s\n' "${TAG}" > "${TITLE_OUT}"
    TAIL_START=1
  fi
  tail -n "+${TAIL_START}" "${CURATED}" \
    | sed -e "s/@VERSION@/${VERSION}/g" -e "s/@TAG@/${TAG}/g" -e "s/@PREV_TAG@/${PREV_TAG}/g" \
    > "${BODY_OUT}"
else
  printf 'Photrez %s\n' "${TAG}" > "${TITLE_OUT}"
  SECTION="$(awk -v ver="${VERSION}" '
    $0 ~ "^## \\[" ver "\\]" { found=1; next }
    found && /^## \[/ { exit }
    found { print }
  ' "${ROOT_DIR}/CHANGELOG.md" | grep -vE 'measure-frames|measure-input' || true)"

  {
    if [ -n "${SECTION}" ]; then
      printf '%s\n\n' "${SECTION}"
    else
      printf 'Native desktop release of Photrez %s for Windows, macOS, and Linux.\n\n' "${VERSION}"
    fi
    cat <<EOF
## Downloads

| Platform | Recommended Installer | Portable Archive |
| --- | --- | --- |
| **Windows 10/11 (x64)** | \`Photrez-${VERSION}-x64-setup.exe\` | \`Photrez-${VERSION}-windows-x64-portable.zip\` |
| **macOS 12+ (Apple Silicon)** | \`Photrez-${VERSION}-macos-arm64.dmg\` | \`Photrez-${VERSION}-macos-arm64-portable.tar.gz\` |
| **Linux (x86_64)** | \`Photrez-${VERSION}-linux-amd64.deb\`<br>\`Photrez-${VERSION}-linux-x86_64.rpm\`<br>\`Photrez-${VERSION}-linux-x86_64.AppImage\` | \`Photrez-${VERSION}-linux-x64-portable.tar.xz\` |

Verify downloaded files against \`SHA256SUMS\` before running:

\`\`\`sh
sha256sum -c SHA256SUMS
\`\`\`

**Full Changelog**: https://github.com/photrez/photrez/compare/${PREV_TAG}...${TAG} · [CHANGELOG.md](https://github.com/photrez/photrez/blob/${TAG}/CHANGELOG.md)
EOF
  } > "${BODY_OUT}"
fi

test -s "${TITLE_OUT}"
test -s "${BODY_OUT}"
