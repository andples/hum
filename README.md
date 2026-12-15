# hum

Agentic Spotify controller with a keyboard-focussed command bar.

- An agent that handles anything you can describe, such as "make a playlist of every Kendrick Lamar studio album"
- Prompts are saved as skills that can be run by name
- Global hotkeys for play, skip, volume and like
- Voice control

The menu bar app is for macOS. The `hum` command and its background service also run on Linux.

## Requirements

- Spotify Premium
- Rust, and Xcode for the Mac app (macOS 14 or later)
- An Anthropic API key or a logged-in `claude` CLI, if you want to use the agent

## Install

These steps are for macOS.

1. Create an app in the [Spotify developer dashboard](https://developer.spotify.com/dashboard).
   Choose the Web API, and set the redirect URI to `http://127.0.0.1:8898/callback`.
2. Install [spotifyd](https://github.com/Spotifyd/spotifyd), which plays the music, and then hum
   from a clone of this repo:
   ```sh
   brew install spotifyd
   cargo install --path .
   hum init
   ```
3. Put your app's client ID in `~/.config/hum/config.toml`, then log in and start the services:
   ```sh
   hum login
   contrib/launchd/install.sh
   spotifyd authenticate --config-path ~/.config/spotifyd/spotifyd.conf
   contrib/launchd/install.sh   # again, now that spotifyd is logged in
   ```
4. Build the menu bar app into `/Applications`:
   ```sh
   mac/build.sh --install
   ```

On Linux, do the same without the Mac app. `contrib/systemd/hum.service` runs hum, and
`hum keys --hyprland` prints your hotkeys as Hyprland binds.

hum makes a private playlist called "hum" in your account, which it overwrites when it needs to play
a list of songs.

### Known problem with spotifyd

spotifyd sometimes loses its connection to Spotify and the music stops. hum can restart it and
carry on from the same place if you set these under `[spotify]`:

```toml
player_restart = "launchctl kickstart -k gui/$(id -u)/com.andples.hum.spotifyd"
player_log = "~/Library/Logs/spotifyd.log"
```

This doesn't always work. hum can control any Spotify Connect device, so you can also set `device`
to the name of a speaker or a computer running the Spotify app.

## Hotkeys

| Key | Action |
|---|---|
| `⌃⌥M` | command bar |
| `⌃⌥V` | voice |
| `⌃⌥Space` | play or pause |
| `⌃⌥←` `⌃⌥→` | previous and next track |
| `⌃⌥↑` `⌃⌥↓` | volume |
| `⌃⌥L` | like the current track |

These can be changed in the `[keys]` section of the config.

## Commands

The same commands work in the command bar and in the terminal, for example `hum vol 40`.

| Command | Action |
|---|---|
| `play <name>` / `queue <name>` | play or queue a track, album or artist |
| `playlist <name>` | play one of your playlists |
| `add to <playlist>` | add the current track to a playlist |
| `like` / `unlike` | the current track |
| `vol 40` / `seek 1:30` | volume and position |
| `shuffle` / `repeat` | turn on or off |
| `device <name>` | move the music to another device |
| `usage` | what the agent has cost |

Anything else you type goes to the agent.

## Agent

The agent uses the Anthropic API by default, and your requests are sent there. To keep your key in
the macOS keychain, run `security add-generic-password -s anthropic-api-key -a "$USER" -w` and set
this in the config:

```toml
[agent]
api_key_cmd = "security find-generic-password -s anthropic-api-key -w"
```

Set `backend = "claude-cli"` to use your logged-in `claude` CLI instead, or `"off"` to turn the
agent off. The default model is Claude Haiku 5.5, and a simple request costs about a tenth of a
cent.

The agent only removes tracks, unlikes songs or makes a playlist public if you ask for it, or if
you run a skill that allows it.

`hum mcp` makes the same tools available to Claude Code, except that it can't create playlists or
remove anything unless you set `HUM_MCP_DESTRUCTIVE=1`:

```sh
claude mcp add hum -- hum mcp
```

## Skills

A skill is a Markdown file in `~/.config/hum/skills/`. This one is run by typing
`play album damn shuffle`:

```markdown
---
description: Play an album
args: (album) [repeat] [shuffle]
---
Find the album the user names and play it from the first track.
```

There are 20 examples in `contrib/skills/` that you can copy into that folder, and
[docs/SKILLS.md](docs/SKILLS.md) explains how to write your own.

## Development

```sh
cargo test
cd mac && swift test
```

hum is a Rust daemon with a Swift menu bar app, which talk over a Unix socket.
[DESIGN.md](DESIGN.md) explains how it works, and [docs/PROTOCOL.md](docs/PROTOCOL.md) describes
the protocol.

## License

MIT

*The theme can be customised with [utheme](https://github.com/andples/utheme).*
