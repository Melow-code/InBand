#!/bin/sh
# Installs the Homebrew formula of a release from local files, for a throwaway machine (CI) only.
#
# usage: tests/brew.sh <release directory> <version>
set -eu

RELEASE=$(CDPATH='' cd -- "$1" && pwd)
VERSION=$2
ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
die() {
  echo "FAILED: $*" >&2
  exit 1
}

export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1
INBAND_BASE_URL="file://$RELEASE" \
  sh "$ROOT/packaging/render.sh" "$RELEASE" "$WORK/out" test/InBand "v$VERSION" "$VERSION"
brew tap-new --no-git inband/test
cp "$WORK/out/homebrew/inband.rb" "$(brew --repository inband/test)/Formula/"
brew style inband/test/inband
brew install inband/test/inband
brew test inband/test/inband
INBAND="$(brew --prefix)/bin/inband"
[ "$("$INBAND" --version)" = "inband $VERSION" ] || die "wrong version"

# The hooks name the stable link, never the Cellar path.
REAL_HOME=$HOME
export HOME="$WORK/home"
unset XDG_CONFIG_HOME CLAUDE_CONFIG_DIR CODEX_HOME INBAND_HOME || true
mkdir -p "$HOME/.claude"
"$INBAND" install --no-service
grep -q "$INBAND hook claude" "$HOME/.claude/settings.json" || die "the hook does not run $INBAND"
if grep -q Cellar "$HOME/.claude/settings.json"; then die "the hook names the Cellar"; fi
"$INBAND" uninstall --purge
export HOME="$REAL_HOME"
brew uninstall inband
brew untap inband/test
[ ! -e "$INBAND" ] || die "the binary is still there"
echo "brew: OK"
