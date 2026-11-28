#!/bin/sh
# Writes the Homebrew formula and the winget manifests of a release.
#
# usage: packaging/render.sh <release directory> <output directory> <owner/repo> <tag> <version>
#
# The release directory has SHA256SUMS. INBAND_BASE_URL replaces the URL of the release files, for
# the tests.
set -eu

[ $# -eq 5 ] || { echo "usage: $0 <release directory> <output directory> <owner/repo> <tag> <version>" >&2; exit 2; }
RELEASE=$1
OUT=$2
REPO=$3
TAG=$4
VERSION=$5
OWNER=${REPO%%/*}
PACKAGE="$OWNER.InBand"
BASE_URL=${INBAND_BASE_URL:-"https://github.com/$REPO/releases/download/$TAG"}
HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

# Prints the SHA-256 of the release file $1.
sum() {
  value=$(awk -v f="$1" '$2 == f { print $1; exit }' "$RELEASE/SHA256SUMS")
  [ -n "$value" ] || { echo "render.sh: $1 is not listed in SHA256SUMS" >&2; exit 1; }
  echo "$value"
}

arm_macos=$(sum inband-aarch64-macos.tar.gz)
intel_macos=$(sum inband-x86_64-macos.tar.gz)
arm_linux=$(sum inband-aarch64-linux.tar.gz)
intel_linux=$(sum inband-x86_64-linux.tar.gz)
setup=$(sum InBand-Setup.exe)

render() {
  sed -e "s|@REPO@|$REPO|g" -e "s|@OWNER@|$OWNER|g" -e "s|@PACKAGE@|$PACKAGE|g" \
    -e "s|@TAG@|$TAG|g" -e "s|@VERSION@|$VERSION|g" -e "s|@BASE_URL@|$BASE_URL|g" \
    -e "s|@SHA256_AARCH64_MACOS@|$arm_macos|g" -e "s|@SHA256_X86_64_MACOS@|$intel_macos|g" \
    -e "s|@SHA256_AARCH64_LINUX@|$arm_linux|g" -e "s|@SHA256_X86_64_LINUX@|$intel_linux|g" \
    -e "s|@SHA256_SETUP@|$setup|g" "$1" >"$2"
  if grep -n '@[A-Z0-9_]*@' "$2"; then
    echo "render.sh: $2 has a placeholder" >&2
    exit 1
  fi
}

mkdir -p "$OUT/homebrew" "$OUT/winget"
render "$HERE/homebrew/inband.rb.in" "$OUT/homebrew/inband.rb"
render "$HERE/winget/version.yaml.in" "$OUT/winget/$PACKAGE.yaml"
render "$HERE/winget/installer.yaml.in" "$OUT/winget/$PACKAGE.installer.yaml"
render "$HERE/winget/locale.en-US.yaml.in" "$OUT/winget/$PACKAGE.locale.en-US.yaml"
