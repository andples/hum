#!/bin/sh
# Runs `hum daemon` (and spotifyd, as the player) as LaunchAgents, so they start at login
# and restart if they exit. launchd needs absolute paths, so the plists are written, not linked.
#
#   contrib/launchd/install.sh              hum + spotifyd
#   contrib/launchd/install.sh --no-player  hum only
#   contrib/launchd/install.sh --uninstall  remove both
set -eu

here=$(cd "$(dirname "$0")" && pwd)
agents="$HOME/Library/LaunchAgents"
logs="$HOME/Library/Logs"
uid=$(id -u)
path="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"

player=1
case "${1:-}" in
  --no-player) player=0 ;;
  --uninstall)
    for l in com.andples.hum com.andples.hum.spotifyd; do
      launchctl bootout "gui/$uid/$l" 2>/dev/null || true
      rm -f "$agents/$l.plist"
    done
    echo "removed"
    exit 0 ;;
  "") ;;
  *) echo "usage: $0 [--no-player|--uninstall]" >&2; exit 2 ;;
esac

# $1 label, $2 log name, rest: program arguments
agent() {
  label=$1; log=$2; shift 2
  args=""
  for a in "$@"; do args="$args<string>$a</string>"; done
  plist="$agents/$label.plist"
  tmp="${TMPDIR:-/tmp}/$label.$$"
  cat > "$tmp" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key>
  <array>$args</array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>$path</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>5</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>$logs/$log.log</string>
  <key>StandardErrorPath</key><string>$logs/$log.log</string>
</dict>
</plist>
PLIST
  mkdir -p "$agents" "$logs"
  if cmp -s "$tmp" "$plist"; then
    rm -f "$tmp"
    echo "$label: up to date"
  else
    mv "$tmp" "$plist"
    launchctl bootout "gui/$uid/$label" 2>/dev/null || true
    echo "$label: written"
  fi
  launchctl bootstrap "gui/$uid" "$plist" 2>/dev/null || launchctl kickstart -k "gui/$uid/$label"
}

hum=$(PATH="$path" command -v hum) || { echo "hum not found: cargo install --path ." >&2; exit 1; }
agent com.andples.hum hum "$hum" daemon

if [ "$player" = 1 ]; then
  spotifyd=$(PATH="$path" command -v spotifyd) || { echo "spotifyd not found: brew install spotifyd" >&2; exit 1; }
  conf="$HOME/.config/spotifyd/spotifyd.conf"
  if [ ! -e "$conf" ]; then
    mkdir -p "$(dirname "$conf")"
    sed "s#~/#$HOME/#" "$here/spotifyd.conf" > "$conf"
    echo "wrote $conf"
  fi
  # Without a login spotifyd exits at once, and KeepAlive would restart it forever.
  if [ -f "$HOME/.cache/spotifyd/oauth/credentials.json" ]; then
    agent com.andples.hum.spotifyd spotifyd "$spotifyd" --no-daemon --config-path "$conf"
  else
    echo "spotifyd: not logged in. Run: spotifyd authenticate --config-path $conf"
    echo "          then run this script again"
  fi
fi
