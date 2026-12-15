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
← {"id": 1, "ok": false, "error": "Agent request failed (400)", "detail": "Anthropic API 400: …"}
```

- `id` is any JSON value. It is echoed back, so use unique ids per connection.
- Requests on one connection run **concurrently**, and replies can arrive out of order.
  Match them by `id`. This lets a slow agent `run` and fast `complete` calls share one
  connection.
- `error` is a short label, safe to show as-is ("Nothing playing", "Agent request failed
  (400)", "Spotify refused (403)"). When the full text differs, it's in `detail`; show it on
  request. `src/errors.rs` makes the labels. History records the label as `message` and the
  full text as `detail`.
- Keep one connection open for the app's lifetime and reconnect if it drops, e.g. after a
  daemon restart.
- Every request gets exactly one reply, even if the daemon fails internally on it (then an
  error reply).

## Methods

| method | params | result |
|---|---|---|
| `ping` | — | `{"version": "0.1.0", "spotify_requests": n}` (requests to Spotify since start) |
| `run` | `{"input": str}` | `Outcome` |
| `ask` | `{"input": str}` | `Outcome` (always the agent) |
| `complete` | `{"input": str}` | `{"items": [Completion]}` |
| `status` | — | `State` or `null` |
| `devices` | — | `[Device]` |
| `playlists` | — | `[Playlist]` (cached 5 min) |
| `keys` | `{"platform": "mac"\|"linux"}` (optional) | `{"bindings": {spec: command}}` |
| `config` | — | the whole config as JSON |
| `reload` | — | `{"reloaded": true}`. Re-reads config.toml (`spotify.client_id` too) |
| `reset` | — | `{"reset": true}`. Forgets the agent conversation |
| `skills` | — | `[Skill]` |
| `history` | `{"limit": n}` (optional, default 50) | `[HistoryEntry]`, newest first |
| `subscribe` | — | never completes; `state` events (below) until the connection closes |
| `focus` | `{"open": bool}` | `{"focus": bool}`. A bar opened or closed: read every 2 s while open |
| `headphones_left` | — | `{"hum_active": bool, "was_playing": bool}`. Pauses hum's player if it was playing and locks the speakers |
| `handoff` | `{"reason": "headphones"\|"lock"\|"sleep", "was_playing": bool}` | `{"action": "moved"\|"paused"\|"none", "message": str}` |
| `come_back` | `{"reason": "unlock"\|"headphones"}` | `{"action": "moved"\|"none", "message": str}` |
| `make_room` | — | `{"paused": bool}`. Pauses the phone so the headphones accept the Mac |
| `give_back_room` | — | `{"resumed": bool}`. Resumes the phone after `make_room` didn't help |

### `run`

This is the main entry point for hotkeys, the command bar and voice transcripts. Params:
`{"input": "…"}`, plus `"record": false` to keep the run out of history (a live volume
slider sends one per step). Routing:

1. A leading alias word is expanded from `[aliases]`.
2. Input that starts with a skill's name runs that skill (below): `play album damn shuffle`.
   The longest matching name wins, and a skill wins over a fixed command with the same first
   words. A leading `/` is allowed (`/play_album …`, `/usage`); `/` followed by something that
   is neither a skill nor a fixed command is an error.
3. `?text` or `ask text` goes to the agent.
4. A fixed command is executed directly, with no LLM. See the grammar below.
5. Anything else goes to the agent when `agent.fallback = true` (the default).

`Outcome`:

```json
{"kind": "command" | "agent" | "report", "message": "Volume 45", "data": <optional>}
```

For `command`, `message` is one short line, meant to be shown briefly, e.g. as a HUD or toast.
`report` (from `usage`) is a multi-line table meant for a monospaced font. `data` is present
for `status` (a `State`), `devices`, `usage` (the totals, see Usage) and agent runs
(`{"usage": {"tokens": 8285, "cost": 0.022}}`, cost in USD).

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
  "run": true,
  "param": <optional, see Params>
}
```

- When the user accepts a completion, replace the whole input with `replace`.
- When `run` is true, `replace` is a complete command and can run immediately. When it's
  false (e.g. the verb `play `), the user keeps typing.
- If nothing matches a non-empty input, there's a single `kind: "agent"` item whose
  `replace` is `? <input>`.
- An input starting with `?` gets no completions.
- Skills whose name starts with the input come first (`kind: "skill"`, `detail` is the input
  list), except when the input is exactly a verb (`play`), which stays first so Return still
  runs it. `/` lists every skill, then the verbs.
- Once a skill's whole name is typed, that skill alone comes back as a hint: `replace` is the
  input and `run` is true (false while a required input is still missing).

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

To follow the player, use `subscribe` (below) instead of polling `status`. The daemon reuses a
state it read in the last 1.5 s, except within 3 s of a player command (state is read fresh then, since Spotify reports changes late). `devices` is always fresh.

## Pushed player state

`subscribe` streams the player state, so front ends don't poll:

```json
{"id": 7, "event": {"type": "state", "state": State}}
```

`state` is the same `State` as `status` (or `null` when nothing is active), with `progress_s`
brought up to the moment it's sent; extrapolate from there while `is_playing`. The first event
comes once the daemon has read the player (well under a second), then one per change: track,
play/pause, device, volume, shuffle, repeat, or a seek. The request never completes; the
stream ends when the connection closes. Use a connection for it that you keep open.

The daemon polls only while something is subscribed: every 2 s while a bar is open (`focus`
`{"open": true}`, cleared by `{"open": false}` or after 5 minutes), otherwise every 15 s while
playing (just after the track should end, if sooner) and every 60 s while paused. A command
through the daemon makes it read again about 0.6 s later and once more 2.5 s after that, so
changes made with hum arrive in about a second. Changes made on another device can be one
interval late.

## Walking away

The front end detects that the user left and tells the daemon. Config: `spotify.away_device`,
`spotify.headphones_left` (`"pause"` default, or `"follow"`), `spotify.away_on`
(`["headphones", "sleep"]` default; `"lock"` too), `spotify.return_on_unlock` (default false).

- **Headphones left** (the default output was Bluetooth or AirPlay and changed, with
  `headphones_left = "pause"`): call `headphones_left` at once, then `handoff` with
  `reason: "headphones"` and its `was_playing` (only when `away_on` has `"headphones"`). Never send `device <hum>` or `play` after it.
- **Lock / sleep** (when in `away_on`): `handoff` with that reason.
- **`handoff`:** does nothing unless hum's player is active and playing (or `was_playing`).
  Then, if `away_device` is listed, transfers there playing (queue, context and position
  kept): `"Moved to iPhone"`. Otherwise pauses: `"Paused: headphones disconnected"` or
  `"Paused: iPhone not available"`. `message` is for a toast; empty means say nothing.
- **Speaker lock.** `headphones_left` and `handoff` lock the speakers while hum is active. Until
  the user issues a recorded command, `run` with `"record": false` and input `play` or
  `toggle` is refused (answered with a `command` Outcome "Not resumed: headphones disconnected",
  and nothing plays). Any recorded `run` or `ask` unlocks.
- **`come_back`** with `reason`: `"unlock"` (only with `return_on_unlock`): if `away_device`
  is playing, moves it to hum's player. `"headphones"` (`spotify.headphones` connected to the
  Mac again, after the player restarted on them): the same, whatever is playing there.
  Replies `{action: "moved"|"none", message}`.
- **Headphones** (`spotify.headphones`, part of the Bluetooth name; `reconnect_headphones`,
  default true): the Mac app shows them connected or not in its menu bar icon, and while
  someone is at the Mac (unlocked, input in the last minute) connects them every 30 s when
  they're paired but not connected, starting a minute after they dropped. A disconnect with
  input in the 5 s before it was on purpose: no reconnecting until they connect again, or the
  Mac is unlocked or wakes.
- **`make_room`** / **`give_back_room`**: the headphones refuse the Mac while the phone streams
  to them. When a reconnect fails, the app calls `make_room` (at most every 5 minutes): if
  Spotify is playing on `away_device`, it's paused (`{paused: true}`) and
  the app tries once more. Connected: `come_back` `"headphones"` continues it on hum (a pause
  from `make_room` in the last 2 minutes counts as playing). Refused again: `give_back_room`
  resumes the phone.

## Skills

Markdown files in `~/.config/hum/skills/` (`$HUM_CONFIG_DIR/skills`). The file name is the
skill's name with `_` and `-` read as spaces: `play_album.md` is `play album`. They're read on
every use, so no reload is needed. Examples are in `contrib/skills/`.

```markdown
---
description: Play an album
args: (album) [repeat] [shuffle]
---
Find the album the user names and play it from the first track. ...
```

`run: <built-in>` (`play_liked`, `play_album`, `play_artist`, `like_song`) runs code instead
of the agent and replies like a fixed command; when it can't tell what was meant, the skill
goes to the agent. `allow: [remove, unlike, public, create]` lets a skill run by name use those
destructive tools (docs/SKILLS.md). Otherwise `play album damn shuffle` sends the body, the
input list and the typed text to the agent, which maps the text onto the inputs. `(x)` is required, `[x]` optional. `{{input}}` in the
body is replaced with the typed text. A skill with a required input fails without text.

`Skill`:

```json
{"name": "play album", "file": "play_album", "description": "Play an album", "args": "(album) [repeat] [shuffle]",
 "params": [{"name": "album", "optional": false}, {"name": "repeat", "optional": true}],
 "run": "play_album"}
```

`run` and `allow` (a list) appear only when the skill has them.

## History

Every `run` and `ask` is recorded in `~/.local/state/hum/history.jsonl` (the last 500).

`HistoryEntry`:

```json
{"at": 1765000000, "input": "play album damn shuffle", "kind": "command|agent|report|error",
 "message": "Playing DAMN. …", "tools": ["search “DAMN.”", "play"],
 "usage": {"tokens": 14210, "cost": 0.031}}
```

`tools` are the `detail`s of the agent's progress events. `usage` is there for agent runs.

## Usage

Each agent model call is appended to `~/.local/state/hum/usage.jsonl` with its model, token
counts (`input`, `output`, `cache_write`, `cache_read`) and cost. The `api` backend prices
calls from a built-in table of list prices (cache writes at 1.25× input); unknown models
count tokens at no cost. `claude-cli` calls use the CLI's `total_cost_usd`.

The `usage` command returns `kind: "report"`, a table as `message`, and as `data`:

```json
{"totals": [{"window": "24h", "cost": 0.02, "input": 8243, "output": 48, "tokens": 8291, "calls": 2}, …],
 "models": [{"model": "claude-opus-5-5", …}]}
```

Windows are `24h`, `7d`, `30d` and `all`; `models` covers the last 30 days. `input` counts
cached tokens too.

## Fixed-command grammar

| input | does |
|---|---|
| `toggle` / `pp` | play/pause |
| `play` / `resume` | resume |
| `pause` / `stop` | pause |
| `next` / `skip` / `n` | next track |
| `prev` / `back` / `p` | previous track |
| `like` / `unlike` | save or remove the current track in Liked Songs (`like this song`, `like it` too) |
| `like <song>` | like a song by name (the clear best track match; unclear goes to the agent; `like them` with no agent list to refer to is an error, "like what?") |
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
| `usage` / `cost` / `tokens` | agent token use and cost (a `report`) |

Bare `vol` and `seek` report the current value (`data: {"value": 40}`). `queue`, `playlist`,
`device` and `add` without an argument fail with "<verb> needs …" rather than going to the
agent.

`play <name>` and `queue <name>` search and play Spotify's clear top match (your own
playlist with that exact name, then the top artist, album or track whose name is exactly
what was typed, else a track or album containing every typed word). With no clear match the
input goes to the agent. A playlist or device name that matches nothing also goes to the
agent. One that matches several fails with `which one: A, B`.

### Params

Verb completions for `vol`, `seek`, `shuffle`, `repeat` and `device` carry `param`, so a front
end can edit the argument in place instead of having it typed:

```json
{"type": "range", "title": "Volume", "min": 0, "max": 100, "step": 1, "value": 40,
 "command": "vol {}", "live": true}
{"type": "range", "title": "Seek", "min": 0, "max": 185, "step": 1, "value": 83,
 "format": "time", "command": "seek {}", "live": false}
{"type": "choice", "title": "Repeat", "current": 0,
 "options": [{"label": "Off", "command": "repeat off"}, …]}
```

- A range runs `command` with `{}` replaced by the integer value. With `live`, send it while
  adjusting (with `"record": false`), then once more without it on confirm. `format: "time"`
  means show and read `m:ss`.
- A choice runs the chosen option's `command`. `current` is the index of the present value,
  or null.
- `param` is absent when the value can't be known: `seek` with nothing playing, `vol` on a
  device without volume control, `device` with no devices.

The Mac app opens the editor on Return: a slider with arrow-key acceleration and typed values,
or a list.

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
  dictation. The front end decides which actions exist.
- When `config.toml` changes, call `reload`, then re-fetch `keys`.
