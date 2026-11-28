#!/bin/sh
# Installs and uninstalls InBand for real. For a throwaway machine (CI) only: it changes the
# launchd agents, the Run key and the Path of the user.
#
# usage: tests/uninstall.sh <inband binary>
set -eu

BIN=$1
ROOT=$(mktemp -d)
WORK=$(mktemp -d)
trap 'rm -rf "$ROOT" "$WORK"' EXIT
die() {
  echo "FAILED: $*" >&2
  exit 1
}

mkdir -p "$ROOT/.claude" "$ROOT/.codex" "$ROOT/.config/opencode" "$ROOT/local"
printf '{"model": "opus", "n": 1.50}' >"$ROOT/.claude/settings.json"
printf '{\r\n\t"hooks": { "Stop": [] }\r\n}' >"$ROOT/.codex/hooks.json"
printf '# mine\nmodel = "o4"\n' >"$ROOT/.codex/config.toml"
cp -R "$ROOT" "$WORK/before"

export HOME="$ROOT"
unset XDG_CONFIG_HOME CLAUDE_CONFIG_DIR CODEX_HOME INBAND_HOME || true
FLAGS=
case $(uname -s) in
  MINGW* | MSYS* | CYGWIN*)
    HOME=$(cygpath -w "$ROOT")
    LOCALAPPDATA=$(cygpath -w "$ROOT/local")
    # inband, Claude Code and Codex read USERPROFILE, not HOME.
    USERPROFILE=$HOME
    export HOME LOCALAPPDATA USERPROFILE
    INSTALLED="$ROOT/local/Programs/inband/inband.exe"
    ;;
  Linux)
    # Not a service: the user manager of the machine does not read this home.
    FLAGS=--no-service
    INSTALLED="$ROOT/.local/bin/inband"
    ;;
  *) INSTALLED="$ROOT/.local/bin/inband" ;;
esac

"$BIN" install $FLAGS
[ -x "$INSTALLED" ] || die "no installed binary"
# The daemon runs while the uninstall starts.
"$INSTALLED" start
sleep 2

case $(uname -s) in
  MINGW* | MSYS* | CYGWIN*)
    # A shim that runs holds the binary: a clear failure, then a retry works.
    sleep 120 | "$INSTALLED" shim --codex >"$WORK/shim" 2>&1 &
    holder=$!
    sleep 3
    powershell -NoProfile -Command 'Get-Process inband | Format-List Id, Path'
    cat "$WORK/shim"
    if "$INSTALLED" uninstall --purge >"$WORK/log" 2>&1; then
      cat "$WORK/log"
      die "the binary was in use"
    fi
    cat "$WORK/log"
    grep -q 'in use by process' "$WORK/log" || die "no clear message"
    powershell -NoProfile -Command "Get-Process inband | Stop-Process -Force"
    kill "$holder" 2>/dev/null || true
    ;;
esac
"$INSTALLED" uninstall --purge

# On Windows, the binary goes after the end of the command.
for _ in $(seq 30); do
  [ -e "$INSTALLED" ] || break
  sleep 1
done
[ ! -e "$INSTALLED" ] || die "the binary is still there"
for file in .claude/settings.json .codex/hooks.json .codex/config.toml; do
  cmp "$ROOT/$file" "$WORK/before/$file" || die "$file is not as before"
done
# Claude Code keeps its own .claude.json and backups.
left=$(find "$ROOT" -type f | grep -v -e '/settings.json$' -e '/hooks.json$' -e '/config.toml$' -e '/.claude.json' || true)
[ -z "$left" ] || die "files stay: $left"
case $(uname -s) in
  MINGW* | MSYS* | CYGWIN*)
    powershell -NoProfile -Command '
      $run = Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
      if ($run.inband) { "Run key stays"; exit 1 }
      if ([Environment]::GetEnvironmentVariable("Path", "User") -match "Programs.inband") { "Path stays"; exit 1 }
      if (Get-Process inband -ErrorAction SilentlyContinue) { "daemon stays"; exit 1 }' ||
      die "Windows settings stay"
    ;;
  Darwin)
    if launchctl print "gui/$(id -u)/cc.melow.inband" >/dev/null 2>&1; then die "the agent stays"; fi
    ;;
esac
if [ "$(uname -s)" != Darwin ] && command -v pgrep >/dev/null 2>&1; then
  if pgrep -f "$INSTALLED daemon" >/dev/null; then die "the daemon stays"; fi
fi
"$BIN" uninstall --purge
echo "uninstall: OK"
