#!/bin/sh
# Tests install.sh without network and without touching the real HOME: fake uname, cargo and
# release files (served with file://), and a fake inband binary that logs its arguments.
# Usage: sh tests/install_sh.sh
set -eu

SCRIPT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)/install.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
trap 'exit 1' HUP INT TERM

FAILS=0
fail() {
  echo "FAIL: $*" >&2
  FAILS=$((FAILS + 1))
}

LOG="$WORK/log"
export HOME="$WORK/home" TMPDIR="$WORK/tmp" LOG
mkdir -p "$HOME" "$TMPDIR"

# Tools: one directory with a fake uname and cargo, one with the fake uname only.
WITH_CARGO="$WORK/with-cargo"
NO_CARGO="$WORK/no-cargo"
mkdir -p "$WITH_CARGO" "$NO_CARGO"
for d in "$WITH_CARGO" "$NO_CARGO"; do
  cat >"$d/uname" <<'U'
#!/bin/sh
case "$1" in -s) echo "$FAKE_OS" ;; -m) echo "$FAKE_MACHINE" ;; esac
U
  chmod +x "$d/uname"
done
cat >"$WITH_CARGO/cargo" <<'C'
#!/bin/sh
echo "cargo $* in $PWD" >>"$LOG"
mkdir -p target/release
printf '#!/bin/sh\necho "built-inband $*" >>"$LOG"\n' >target/release/inband
chmod +x target/release/inband
C
chmod +x "$WITH_CARGO/cargo"
SYS_PATH="/usr/bin:/bin:/usr/sbin:/sbin"
if PATH="$SYS_PATH" command -v cargo >/dev/null 2>&1; then
  echo "a real cargo is in $SYS_PATH: the test cannot hide it" >&2
  exit 1
fi

# Release files: one archive per platform, each with a fake inband.
REL="$WORK/release"
mkdir -p "$REL/bin"
printf '#!/bin/sh\necho "release-inband $*" >>"$LOG"\n' >"$REL/bin/inband"
chmod +x "$REL/bin/inband"
for name in x86_64-linux aarch64-linux x86_64-macos aarch64-macos; do
  tar -czf "$REL/inband-$name.tar.gz" -C "$REL/bin" inband
done
(cd "$REL" && for f in inband-*.tar.gz; do
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$f"; else shasum -a 256 "$f"; fi
done >SHA256SUMS)
export INBAND_BASE_URL="file://$REL"

# An InBand checkout, an unrelated Rust project, and a copy of install.sh in that project.
CHECKOUT="$WORK/InBand"
OTHER="$WORK/other"
mkdir -p "$CHECKOUT" "$OTHER"
cp "$SCRIPT" "$CHECKOUT/install.sh"
printf '[package]\nname = "inband"\nversion = "2.0.0"\n' >"$CHECKOUT/Cargo.toml"
printf '[package]\nname = "other"\nversion = "0.1.0"\n' >"$OTHER/Cargo.toml"
cp "$SCRIPT" "$OTHER/install.sh"
# A file named like the shell: piped from `sh`, $0 = sh must not read as a script path.
touch "$OTHER/sh"

# run NAME TOOLS OS MACHINE DIR COMMAND...: runs COMMAND in DIR; output in $WORK/out.
run() {
  name=$1 tools=$2
  FAKE_OS=$3 FAKE_MACHINE=$4
  export FAKE_OS FAKE_MACHINE
  dir=$5
  shift 5
  : >"$LOG"
  status=0
  (cd "$dir" && PATH="$tools:$SYS_PATH" "$@") >"$WORK/out" 2>&1 || status=$?
  if [ -n "$(ls -A "$TMPDIR")" ]; then
    fail "$name: temporary files left in TMPDIR"
    rm -rf "${TMPDIR:?}"/*
  fi
}

expect_log() {
  grep -qF -- "$2" "$LOG" || { fail "$1: log has no '$2'"; sed 's/^/  | /' "$LOG" "$WORK/out" >&2; }
}
expect_no_cargo() {
  if grep -q '^cargo' "$LOG"; then fail "$1: cargo ran"; fi
}
expect_ok() {
  [ "$status" -eq 0 ] || { fail "$1: exit $status"; sed 's/^/  | /' "$WORK/out" >&2; }
}
expect_error() {
  [ "$status" -ne 0 ] || fail "$1: exit 0, expected an error"
  grep -qF -- "$2" "$WORK/out" || { fail "$1: no '$2' in the output"; sed 's/^/  | /' "$WORK/out" >&2; }
}

t="checkout with cargo builds it"
run "$t" "$WITH_CARGO" Linux x86_64 "$WORK" sh "$CHECKOUT/install.sh" --client
expect_ok "$t"
expect_log "$t" "cargo build --release --locked in $CHECKOUT"
expect_log "$t" "built-inband install --client"

t="checkout run as ./install.sh"
run "$t" "$WITH_CARGO" Linux x86_64 "$CHECKOUT" sh ./install.sh
expect_ok "$t"
expect_log "$t" "built-inband install"

t="piped in a checkout downloads"
run "$t" "$WITH_CARGO" Linux x86_64 "$CHECKOUT" sh -c 'sh <install.sh'
expect_ok "$t"
expect_no_cargo "$t"
expect_log "$t" "release-inband install"

t="piped with arguments"
run "$t" "$WITH_CARGO" Linux x86_64 "$OTHER" sh -c 'cat install.sh | sh -s -- --no-service'
expect_ok "$t"
expect_no_cargo "$t"
expect_log "$t" "release-inband install --no-service"

t="piped next to a file named sh"
run "$t" "$WITH_CARGO" Linux x86_64 "$OTHER" sh -c 'sh -s <install.sh'
expect_ok "$t"
expect_no_cargo "$t"

t="install.sh in another Rust project downloads"
run "$t" "$WITH_CARGO" Linux x86_64 "$OTHER" sh ./install.sh
expect_ok "$t"
expect_no_cargo "$t"
expect_log "$t" "release-inband install"

t="checkout without cargo downloads"
run "$t" "$NO_CARGO" Linux x86_64 "$WORK" sh "$CHECKOUT/install.sh"
expect_ok "$t"
expect_log "$t" "release-inband install"

for case in "Linux aarch64 aarch64-linux" "Linux arm64 aarch64-linux" \
  "Darwin arm64 aarch64-macos" "Darwin x86_64 x86_64-macos"; do
  set -- $case
  t="archive name on $1 $2"
  run "$t" "$NO_CARGO" "$1" "$2" "$OTHER" sh -c 'sh <install.sh'
  expect_ok "$t"
  grep -qF "Downloading inband-$3.tar.gz" "$WORK/out" || fail "$t: not inband-$3.tar.gz"
done

t="unsupported system"
run "$t" "$NO_CARGO" FreeBSD amd64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "no release binary for FreeBSD"

t="unsupported processor"
run "$t" "$NO_CARGO" Linux riscv64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "no release binary for the riscv64 processor"

t="checksum mismatch"
cp "$REL/SHA256SUMS" "$WORK/sums"
awk '{ print "0000000000000000000000000000000000000000000000000000000000000000  " $2 }' "$WORK/sums" >"$REL/SHA256SUMS"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "checksum mismatch for inband-x86_64-linux.tar.gz"
[ ! -s "$LOG" ] || fail "$t: inband ran"
cp "$WORK/sums" "$REL/SHA256SUMS"

t="archive missing from SHA256SUMS"
grep -v x86_64-linux "$WORK/sums" >"$REL/SHA256SUMS"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "is not listed in SHA256SUMS"
cp "$WORK/sums" "$REL/SHA256SUMS"

t="download failure"
INBAND_BASE_URL="file://$WORK/nowhere"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "cannot download"
INBAND_BASE_URL="file://$REL"

t="plain http is refused"
INBAND_BASE_URL="http://127.0.0.1:9/release"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "cannot download"
grep -qiE 'protocol.*(disabled|not supported)' "$WORK/out" || { fail "$t: curl tried it"; cat "$WORK/out" >&2; }
INBAND_BASE_URL="file://$REL"

t="a script that is cut runs nothing"
lines=$(wc -l <"$SCRIPT")
head -n "$((lines - 1))" "$SCRIPT" >"$OTHER/cut.sh"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <cut.sh'
expect_ok "$t"
[ ! -s "$LOG" ] || fail "$t: inband ran"

t="a binary that cannot run"
mkdir "$WORK/broken"
printf '#!/nowhere/sh\n' >"$WORK/broken/inband"
chmod +x "$WORK/broken/inband"
tar -czf "$WORK/broken/inband-x86_64-linux.tar.gz" -C "$WORK/broken" inband
(cd "$WORK/broken" && if command -v sha256sum >/dev/null 2>&1; then
  sha256sum inband-x86_64-linux.tar.gz
else shasum -a 256 inband-x86_64-linux.tar.gz; fi >SHA256SUMS)
INBAND_BASE_URL="file://$WORK/broken"
run "$t" "$NO_CARGO" Linux x86_64 "$OTHER" sh -c 'sh <install.sh'
expect_error "$t" "set TMPDIR"
INBAND_BASE_URL="file://$REL"

if [ "$FAILS" -ne 0 ]; then
  echo "$FAILS failure(s)" >&2
  exit 1
fi
echo "install.sh: all tests passed"
