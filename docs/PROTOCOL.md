# hum socket protocol

Front ends talk to `hum daemon` over a Unix socket using newline-delimited JSON (one object per
line, UTF-8).

## Socket path

The daemon and CLI pick the first of these that is set:

1. `$HUM_SOCKET`
2. `$XDG_RUNTIME_DIR/hum.sock`
3. `~/.local/state/hum/hum.sock` (also honours `$HUM_STATE_DIR` / `$XDG_STATE_HOME`)

On macOS `$XDG_RUNTIME_DIR` is normally unset, so the path is `~/.local/state/hum/hum.sock`. A
front end should use the same rules. Alternatively it can start the daemon with `HUM_SOCKET`
set and use that path. Socket paths must be under about 100 bytes.

The socket is mode 0600. Only one daemon can run per socket: a second `hum daemon` exits with
an error.

## Messages

```
→ {"id": 1, "method": "run", "params": {"input": "next"}}
← {"id": 1, "event": {...}}                    zero or more, only for agent work
← {"id": 1, "ok": true, "result": {...}}       exactly one, last
← {"id": 1, "ok": false, "error": "nothing is playing"}
```

- `id` is any JSON value. It is echoed back, so use unique ids per connection.
- Requests on one connection run **concurrently**, and replies can arrive out of order.
  Match them by `id`. This lets a slow agent `run` and fast `complete` calls share one
  connection.
- `error` is a short, human-readable string, safe to show as-is.
- Keep one connection open for the app's lifetime and reconnect if it drops, e.g. after a
  daemon restart.

## Methods

| method | params | result |
|---|---|---|
| `ping` | — | `{"version": "0.1.0"}` |
| `run` | `{"input": str}` | `Outcome` |
| `ask` | `{"input": str}` | `Outcome` (always the agent) |
| `complete` | `{"input": str}` | `{"items": [Completion]}` |
| `status` | — | `State` or `null` |
| `devices` | — | `[Device]` |
| `playlists` | — | `[Playlist]` (cached 5 min) |
| `keys` | `{"platform": "mac"\|"linux"}` (optional) | `{"bindings": {spec: command}}` |
| `config` | — | the whole config as JSON |
| `reload` | — | `{"reloaded": true}`. Re-reads config.toml |
| `reset` | — | `{"reset": true}`. Forgets the agent conversation |
| `skills` | — | `[Skill]` |
| `history` | `{"limit": n}` (optional, default 50) | `[HistoryEntry]`, newest first |

### `run`

This is the main entry point for hotkeys, the command bar and voice transcripts. Routing:

1. A leading alias word is expanded from `[aliases]`.
2. `/name text` runs a skill (below). An unknown name is an error.
3. `?text` or `ask text` goes to the agent.
4. A fixed command is executed directly, with no LLM. See the grammar below.
5. Anything else goes to the agent when `agent.fallback = true` (the default).

`Outcome`:

```json
{"kind": "command" | "agent", "message": "Volume 45", "data": <optional>}
```

`message` is one short line, meant to be shown briefly, e.g. as a HUD or toast. `data` is
present for `status` (a `State`) and `devices`.

Agent runs can take seconds. While they run, the daemon sends progress events:

```json
{"id": 4, "event": {"type": "tool", "name": "artist_albums", "detail": "artist albums"}}
```

Within the follow-up window (`agent.memory_minutes`, default 10) the agent remembers the
conversation, so "now shuffle it" works. `reset` clears it. Only one agent run happens at a
time; others wait. Fixed commands never wait for the agent.

### `complete`

Call this on every keystroke (debounce about 100–150 ms). Verb, option and playlist
completions are local and fast. `play …` and `queue …` with two or more characters hit
Spotify search.

`Completion`:

```json
{
  "label": "HUMBLE.",
  "detail": "Kendrick Lamar",
  "kind": "verb|track|album|artist|playlist|device|option|alias|agent|skill",
  "replace": "play spotify:track:7KXjTSCq5nL1LoYtL7XAwS",
  "run": true
}
```

- When the user accepts a completion, replace the whole input with `replace`.
- When `run` is true, `replace` is a complete command and can run immediately. When it's
  false (e.g. the verb `play `), the user keeps typing.
- If nothing matches a non-empty input, there's a single `kind: "agent"` item whose
  `replace` is `? <input>`.
- An input starting with `?` gets no completions.
- `/na` lists matching skills (`detail` is the input list). Once there's a space, the one
  matching skill comes back as a hint with `replace` equal to the input and `run: true`.

`replace` contains URIs, which aren't pretty. Show `label` / `detail` in the UI. Submitting
the raw typed text works too, and the agent handles it.

### `status`

`State`:

```json
{
  "is_playing": true,
  "progress_s": 83,
  "shuffle": false,
  "repeat": "off",
  "device": {"id": "…", "name": "spotify-player", "type": "Computer", "active": true, "volume": 60},
  "context": "spotify:playlist:…",
  "item": {"uri": "spotify:track:…", "name": "HUMBLE.", "artists": "Kendrick Lamar",
           "album": "DAMN.", "album_uri": "spotify:album:…", "duration_s": 177, …}
}
```

There is no push channel yet. Poll `status` while the UI is visible, roughly every 1–3 s.

## Skills

Markdown files in `~/.config/hum/skills/` (`$HUM_CONFIG_DIR/skills`); the file name is the
skill name. They're read on every use, so no reload is needed.

```markdown
---
description: Play an album
args: (album) [repeat] [shuffle]
---
Find the album the user names and play it from the first track. ...
```

`/play_album damn shuffle` sends the body, the input list and the typed text to the agent,
which maps the text onto the inputs. `(x)` is required, `[x]` optional. `{{input}}` in the
body is replaced with the typed text. A skill with a required input fails without text.

`Skill`:

```json
{"name": "play_album", "description": "Play an album", "args": "(album) [repeat] [shuffle]",
 "params": [{"name": "album", "optional": false}, {"name": "repeat", "optional": true}]}
```

## History

Every `run` and `ask` is recorded in `~/.local/state/hum/history.jsonl` (the last 500).

`HistoryEntry`:

```json
{"at": 1765000000, "input": "/play_album damn shuffle", "kind": "command|agent|error",
 "message": "Playing DAMN. …", "tools": ["search “DAMN.”", "play"]}
```

`tools` are the `detail`s of the agent's progress events.

## Fixed-command grammar

| input | does |
|---|---|
| `toggle` / `pp` | play/pause |
| `play` / `resume` | resume |
| `pause` / `stop` | pause |
| `next` / `skip` / `n` | next track |
| `prev` / `back` / `p` | previous track |
| `like` / `unlike` | save or remove the current track in Liked Songs |
| `shuffle [on\|off]` | toggle or set |
| `repeat [off\|context\|track]` | cycle or set (`one`, `all` also work) |
| `vol N` / `vol +N` / `vol -N` / `vol +` / `vol -` / `mute` | volume. Bare `+`/`-` uses `spotify.volume_step` |
| `seek 90` / `seek 1:30` / `seek +15` / `seek -` | seek. Bare `+`/`-` = 10 s |
| `play <uri or open.spotify.com URL>` | track → that track, otherwise play the context |
| `queue <track uri>` | add to queue |
| `playlist <name or uri>` | play one of your playlists (fuzzy name) |
| `add to <playlist>` / `remove from <playlist>` | current track into or out of your playlist |
| `device <name>` | move playback |
| `devices`, `status` / `now` | info |

`play <free text>` is not a fixed command, so it goes to the agent. A playlist or device
name that matches nothing also goes to the agent. One that matches several fails with
`which one: A, B`.

When nothing is playing anywhere, player commands wake the device named in
`spotify.device` first.

## Hotkeys

`keys` returns the bindings for a platform: `[keys]` merged with `[keys_mac]` or
`[keys_linux]`.

- Spec format is lowercase `mods+key`. Modifiers are in the order `cmd`, `ctrl`, `alt`,
  `shift`, e.g. `cmd+alt+right`. `cmd` means Super on Linux.
- Keys are names like `a`, `1`, `f5`, `space`, `left`, `right`, `up`, `down`, `return`,
  `escape`, `tab`. Map unknown names to an error in the UI and don't crash.
- Values are command strings passed to `run`. Values starting with `:` are front-end actions
  that the daemon never sees, e.g. `:bar` to open the command bar or `:voice` for
  push-to-talk. The front end decides which actions exist.
- When `config.toml` changes, call `reload`, then re-fetch `keys`.
