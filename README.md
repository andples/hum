# hum

Control Spotify without the Spotify app: hotkeys, a command bar with autocomplete, and a
Claude agent for anything else. Examples: "play my top song of last year", or "make a
playlist of every Kendrick Lamar studio album".

Status: the Rust core (CLI, daemon, agent, MCP) works on macOS and Linux. The Mac menu-bar
app is in [`mac/`](mac/). See [DESIGN.md](DESIGN.md).

## Setup

1. **Spotify app.** Create one at <https://developer.spotify.com/dashboard>:
   - Redirect URI: `http://127.0.0.1:8898/callback`
   - API: Web API
   - Your account needs Premium (a Development Mode requirement).
2. **Player.** [spotifyd](https://github.com/Spotifyd/spotifyd), a headless Spotify Connect
   device. hum controls it through the Web API, so any other Connect device (phone, speaker,
   the Spotify app) works too.
   ```
   brew install spotifyd              # Linux: pacman -S spotifyd
   ```
   On macOS, `contrib/launchd/install.sh` (step 3) writes its config and runs it. Then log it in:
   ```
   spotifyd authenticate --config-path ~/.config/spotifyd/spotifyd.conf
   ```
3. **hum.**
   ```
   cargo install --path .
   hum init                           # writes ~/.config/hum/config.toml
   $EDITOR ~/.config/hum/config.toml  # client_id, device, agent key command
   hum login
   contrib/launchd/install.sh         # macOS: hum daemon + spotifyd as LaunchAgents
   ```
   Without a service, `hum daemon &` works too.
4. **Mac app.** `mac/build.sh --install` builds `Hum.app` into /Applications. See
   [mac/README.md](mac/README.md).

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

## Skills

Prompts with named inputs, in `~/.config/hum/skills/`. The file name is the skill's name,
with `_` read as a space (`play_album.md` is `play album`):

```markdown
---
description: Play an album
args: (album) [repeat] [shuffle]
---
Find the album the user names and play it from the first track. If they asked for repeat,
repeat the album; if they asked for shuffle, shuffle it.
```

Type `play album damn shuffle` in the command bar, or `hum play album damn shuffle`. `(x)`
is required, `[x]` optional; the agent maps what you type onto them. A skill wins over a fixed
command with the same first words. `contrib/skills/` has 17 to copy, from `about this` to
`dj set` and `clean up`. `hum skills` lists them, `hum history` shows recent runs. How to write one, what the agent
receives and which tools it has: [docs/SKILLS.md](docs/SKILLS.md).

## Usage

`usage` (in the bar, or `hum usage`) shows the agent's cost and tokens for the last day, week,
month and all time. Every agent reply in the bar also shows its own tokens and cost.

## Agent

- `backend = "api"`: needs an Anthropic API key. Use `api_key_cmd` so the key stays out of
  your dotfiles.
- `backend = "claude-cli"`: uses your logged-in `claude` CLI (Max plan). It takes a few
  extra seconds per request and has no follow-up memory.
- The default model is `claude-haiku-5-5` at effort `low`, with `advisor =
  "claude-opus-5-5"`: on harder requests (building playlists, picks by taste) Haiku consults
  Opus once before starting. A simple request costs about a tenth of a cent; one with advice
  a few cents. `advisor = ""` turns it off; `claude-sonnet-5-5` is a cheaper advisor.

`hum mcp` also exposes the same tools to Claude Code:

```
claude mcp add hum -- hum mcp
```

## Hotkeys

They live in `[keys]` in the config, shared across machines, with per-OS overrides in
`[keys_mac]` / `[keys_linux]`.

- On macOS the menu-bar app reads them. `:bar` opens the command bar, `:voice` is hold to talk.
- On Linux, generate Hyprland binds and source them from `hyprland.conf`:
  ```
  hum keys --hyprland > ~/.config/hypr/hum.conf
  ```

## macOS services

```
contrib/launchd/install.sh              # hum daemon + spotifyd
contrib/launchd/install.sh --no-player  # hum daemon only
contrib/launchd/install.sh --uninstall
```

Logs: `~/Library/Logs/hum.log`, `~/Library/Logs/spotifyd.log`.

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
