# hum

Control Spotify without the Spotify app: hotkeys, a command bar with autocomplete, and a
Claude agent for anything else. Examples: "play my top song of last year", or "make a
playlist of every Kendrick Lamar studio album".

Status: the Rust core (CLI, daemon, agent, MCP) works on macOS and Linux. The Mac menu-bar
app is next. See [DESIGN.md](DESIGN.md).

## Setup

1. **Spotify app.** Create one at <https://developer.spotify.com/dashboard>:
   - Redirect URI: `http://127.0.0.1:8898/callback`
   - API: Web API
   - Your account needs Premium (a Development Mode requirement).
2. **Player.** Install [spotify_player](https://github.com/aome510/spotify-player) and run it
   as a daemon:
   ```
   brew install spotify_player        # or: cargo install spotify_player / pacman -S spotify-player
   spotify_player -d                  # first run: `spotify_player authenticate`
   ```
   Any other Spotify Connect device (phone, speaker) works too.
3. **hum.**
   ```
   cargo install --path .
   hum init                           # writes ~/.config/hum/config.toml
   $EDITOR ~/.config/hum/config.toml  # client_id, device, agent key command
   hum login
   hum daemon &                       # optional: keeps caches + agent memory, fast replies
   ```

## Use

```
hum                         # status
hum toggle | next | prev | like | vol 40 | vol + | seek 1:30 | shuffle on
hum playlist gym            # fuzzy-matches your playlists
hum add to gym              # current track
hum complete "play humb"    # what the command bar shows
hum "? play my top song of last year"
hum ask make a playlist of every kendrick studio album
```

Free text that isn't a command goes to the agent automatically.

## Agent

- `backend = "api"`: needs an Anthropic API key. Use `api_key_cmd` so the key stays out of
  your dotfiles.
- `backend = "claude-cli"`: uses your logged-in `claude` CLI (Max plan). It takes a few
  extra seconds per request and has no follow-up memory.
- The default model is `claude-opus-5-5` at effort `low`. Use `claude-haiku-5-5` for
  cheaper, faster replies.

`hum mcp` also exposes the same tools to Claude Code:

```
claude mcp add hum -- hum mcp
```

## Hotkeys

They live in `[keys]` in the config, shared across machines, with per-OS overrides in
`[keys_mac]` / `[keys_linux]`.

- On macOS the menu-bar app reads them.
- On Linux, generate Hyprland binds and source them from `hyprland.conf`:
  ```
  hum keys --hyprland > ~/.config/hypr/hum.conf
  ```

## Linux service

```
cp contrib/systemd/hum.service ~/.config/systemd/user/
systemctl --user enable --now hum
```

## Files

| path | what |
|---|---|
| `~/.config/hum/config.toml` | config, safe for dotfiles |
| `~/.local/state/hum/spotify-token.json` | Spotify tokens (0600), not for dotfiles |
| `$XDG_RUNTIME_DIR/hum.sock` or `~/.local/state/hum/hum.sock` | daemon socket |

Override these with `HUM_CONFIG_DIR`, `HUM_STATE_DIR` and `HUM_SOCKET`.

Protocol for front ends: [docs/PROTOCOL.md](docs/PROTOCOL.md).
