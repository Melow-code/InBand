#!/bin/sh
# Installs InBand: gets the inband binary, then runs `inband install`, which installs the daemon
# and connects Claude Code, Codex and OpenCode.
#
# Run from an InBand checkout with cargo, it builds the binary from that checkout. Run any other
# way (piped from curl, or from a checkout without cargo), it downloads the binary of the latest
# release and checks its SHA-256. It never builds the project of the current directory.
set -eu

REPO="Melow-code/InBand"
# The directory the release files are downloaded from. The tests point it at local files.
BASE_URL=${INBAND_BASE_URL:-"https://github.com/$REPO/releases/latest/download"}
# HTTPS only, redirects included.
case "$BASE_URL" in
  file://*) PROTOCOL='=file' ;;
  *) PROTOCOL='=https' ;;
esac

usage() {
  cat <<'EOF'
usage: ./install.sh [--client] [--no-service]
       curl -fsSL https://github.com/Melow-code/InBand/releases/latest/download/install.sh | sh -s -- [options]

Installs InBand: gets the inband binary, then runs `inband install`, which sets up the
daemon and connects Claude Code, Codex and OpenCode. Safe to run again; it migrates a v1 install.

  --client      this machine runs agents only; the daemon runs on another machine
  --no-service  do not install the daemon as a user service

Run from an InBand checkout with cargo, it builds inband from that checkout. Otherwise it
downloads the binary of the latest release (Linux or macOS, x86_64 or ARM64) and checks
its SHA-256.
EOF
}

die() {
  echo "install.sh: $*" >&2
  exit 1
}

# Prints the directory of this script when it is a file in an InBand checkout, else nothing.
# Piped from curl, $0 is the shell (`sh`, `/bin/sh`, `-bash`...), not this file.
checkout_dir() {
  case "$0" in
    install.sh | */install.sh) ;;
    *) return 0 ;;
  esac
  [ -f "$0" ] || return 0
  dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd) || return 0
  [ -f "$dir/Cargo.toml" ] || return 0
  grep -q '^name = "inband"$' "$dir/Cargo.toml" || return 0
  echo "$dir"
}

# The name of the release archive for this machine.
release_archive() {
  os=$(uname -s)
  machine=$(uname -m)
  case "$machine" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "no release binary for the $machine processor: install Rust (https://rustup.rs) and run ./install.sh from a clone of https://github.com/$REPO" ;;
  esac
  case "$os" in
    Linux) echo "inband-$arch-linux.tar.gz" ;;
    Darwin) echo "inband-$arch-macos.tar.gz" ;;
    *) die "no release binary for $os: install Rust (https://rustup.rs) and run ./install.sh from a clone of https://github.com/$REPO" ;;
  esac
}

# Prints the SHA-256 of the file $1.
sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    die "sha256sum or shasum is required to check the download"
  fi
}

# Downloads the URL $2 into the file $1.
fetch() {
  curl --proto "$PROTOCOL" --tlsv1.2 -fsSL -o "$1" "$2" || die "cannot download $2"
}

# Downloads the archive $2 of the latest release into the directory $1, checks its SHA-256 and
# extracts it there. SHA256SUMS comes from the same release as the archive: it detects a corrupt
# download, not a release that another person changed. `gh attestation verify <archive> --repo
# Melow-code/InBand` checks that the release workflow of the project built the archive.
download() {
  dir=$1
  archive=$2
  command -v curl >/dev/null 2>&1 || die "curl is required to download inband"
  echo "== Downloading $archive"
  fetch "$dir/$archive" "$BASE_URL/$archive"
  fetch "$dir/SHA256SUMS" "$BASE_URL/SHA256SUMS"
  expected=$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1; exit }' "$dir/SHA256SUMS")
  [ -n "$expected" ] || die "$archive is not listed in SHA256SUMS"
  actual=$(sha256 "$dir/$archive")
  [ "$actual" = "$expected" ] || die "checksum mismatch for $archive: expected $expected, got $actual"
  tar -xzf "$dir/$archive" -C "$dir" || die "cannot extract $archive"
  [ -f "$dir/inband" ] || die "$archive has no inband binary"
  "$dir/inband" --version >/dev/null || die "cannot run $dir/inband. If that directory does not permit programs (noexec), set TMPDIR to another one"
}

main() {
  case "${1:-}" in
    -h | --help) usage; exit 0 ;;
  esac

  ROOT=$(checkout_dir)
  if [ -n "$ROOT" ] && command -v cargo >/dev/null 2>&1; then
    echo "== Building inband from $ROOT"
    (cd "$ROOT" && cargo build --release --locked) || die "cargo build failed"
    BIN="$ROOT/target/release/inband"
  else
    [ -n "$ROOT" ] && echo "== cargo not found: downloading the release binary instead"
    ARCHIVE=$(release_archive)
    TMP=$(mktemp -d) || die "cannot create a temporary directory"
    trap 'rm -rf "$TMP"' EXIT
    trap 'exit 1' HUP INT TERM
    download "$TMP" "$ARCHIVE"
    BIN="$TMP/inband"
  fi

  "$BIN" install "$@"
}

# The last line: a download that stops before it runs nothing.
main "$@"
