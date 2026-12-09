# Handoff: what hum is, where it stands (2026-12-10)

For someone picking hum up cold. Read this, then `DESIGN.md` (decisions and measured facts),
then `docs/PROTOCOL.md` (the front-end contract). Earlier handoffs are history.

## What it is
Spotify control without using Spotify's own apps: global hotkeys, a command bar with
autocomplete, voice, and a Claude agent for anything that isn't a fixed command ("play every
Kendrick studio album in order"). One owner, one Mac (plus a Linux build that must keep
compiling), an iPhone, and Sony WH-1000XM6 headphones connected to both.

## Pieces
```
 Hum.app (Swift menu bar)  ──JSON lines, Unix socket──►  hum daemon (Rust)  ──Web API──►  Spotify
   hotkeys, bar, voice,                                    fixed commands,                     │
   audio output follower,                                  agent, skills,                      ▼
   headphones watcher                                      pushed state, watchdog       spotifyd ("hum")
                                                                                        or any Connect device
```
- **`hum` (Rust, `src/`)**: one binary. CLI, daemon, MCP server (`hum mcp`), and the agent.
  - `core.rs`: everything a request can do; walking away (`headphones_left`, `handoff`,
    `come_back`, `make_room`, `give_back_room`); `recover_player`.
  - `commands.rs`: the fixed-command grammar (`play`, `vol 40`, `like`, `device`, …).
  - `agent.rs`: the Anthropic API loop (or the `claude` CLI backend), follow-up memory,
    advisor, compaction.
  - `spotify.rs`: Web API client, takeover, player restart, `resume_at`.
  - `skills.rs`: Markdown skills in `~/.config/hum/skills/` (`contrib/skills/` has examples).
  - `permit.rs`: destructive tools (remove, unlike, public, create playlist) need the user's
    own words or the skill's `allow:`.
  - `player.rs`: the daemon polls player state only while someone subscribes, and pushes it.
  - `watchdog.rs`: reads spotifyd's log and recovers it when it loses its session.
  - `daemon.rs`: socket, method dispatch, speaker lock.
- **Hum.app (`mac/`)**: `AppDelegate` (menu bar icon, subscribe), `CommandBar`, `Voice`,
  `Hotkeys`, `AudioOutput.swift` (restarts spotifyd on a new output, walking away),
  `Headphones.swift` (indicator and reconnect). Pure decisions are in `HumKit` and tested.
- **Player**: spotifyd 0.4.2 (librespot 0.8.0), run by launchd as
  `com.andples.hum.spotifyd`, logging to `~/Library/Logs/spotifyd.log`.
- **Services**: `com.andples.hum` (the daemon, log `~/Library/Logs/hum.log`) and the app.
  The app's own log is `~/Library/Logs/hum-app.log` (ms timings on audio and headphone
  events).

## Working on it
- `cargo test && cargo clippy --all-targets` before every commit; `cd mac && swift test`.
- Install: `cargo install --path .`, then
  `launchctl kickstart -k gui/$(id -u)/com.andples.hum`. The app: `mac/build.sh --install`.
- Talk to the daemon directly: `hum status`, `hum devices`, `hum config`, or one JSON line on
  `~/.local/state/hum/hum.sock` (`{"id":1,"method":"come_back","params":{"reason":"headphones"}}`).
- History of what ran: `~/.local/state/hum/history.jsonl`. Agent cost: `usage.jsonl` there.
- Commit after each working step. No session links in commit messages.

## Rules learned the hard way
- **Kill only by saved PID.** `pkill -f "hum daemon" -n` killed the owner's other Claude
  sessions (BSD pkill reads `-n` after the pattern as a pattern).
- **Library tests:** check state first, undo by URI. `hum unlike` unliked the wrong track.
- **The API key** is in the keychain (`anthropic-api-key`). Never read it.
- **No synthetic keystrokes** beyond a ⌃⌥M when asked.
- **tmux:** private sockets only (`tmux -L name`).
- Testing against real Spotify may interrupt the owner's music; that's fine.

## What works (verified live)
- Fixed commands, autocomplete, the agent with follow-ups ("play the third one"), skills with
  `run:` built-ins (~1.5 s, no model call), the destructive-tool gate, pushed state.
- **Takeover**: new playback starts on hum's player even if the phone was active, restarting
  spotifyd when it has dropped off the device list.
- **Walking away**: headphones leaving pauses within ~200 ms, then moves to the iPhone if
  it's listed, else stays paused. Never resumes on the speakers.
- **Headphones indicator**: the menu bar icon is a headphones glyph while the XM6 is
  connected to the Mac (else the note, or a waveform while playing).
- **Reconnect**: while someone uses the Mac, the app connects the headphones every 30 s.
  Verified: refused while the phone streams, connected at once when it paused.
- **Coming back**: on reconnect, whatever Spotify plays on the phone moves to the Mac.
  Verified once ("Back on hum", 2026-12-09).

## Built, not yet seen working
- **`make_room`**: when the reconnect is refused, pause Spotify on the phone, connect, carry
  on on the Mac; resume the phone if still refused.
- **Watchdog recovery**: on "Connection to server closed" (or an audio key timeout / decoder
  error) while hum plays: restart spotifyd, resume at the same track and position. It has
  fired, but only while hum wasn't playing ("nothing to do"), during a network outage.

## Problems and their causes
| Problem | Cause | State |
|---|---|---|
| Music stops at random | librespot doesn't rebuild a session the server closed; next track's key times out, it crashes | Watchdog (unproven) |
| Player logged out, 3000+ crash loops (2026-12-08) | spotifyd's `max_cache_size` limiter evicts any file in `cache_path`, `credentials.json` included | Fixed: `no_audio_cache = true` |
| Two songs at once (2026-12-10) | Spotify Mac app, cut off by a network outage, kept playing locally while hum took over | Paused it; owner to quit the app or ask for a guard |
| iPhone takes the headphones' audio, even untouched | The iPhone Spotify app | Not fixable from the Mac |
| iPhone missing from the device list | Spotify drops an idle phone within ~30 s | Walk-away pauses instead of moving |
| Mac can't reclaim the headphones | XM6 refuses a second connection while the phone streams | `make_room` |
| Track lists refused (403) | spotifyd/librespot-connect | Lists go through a private "hum" playlist |
| Player deaf after sleep / output change | spotifyd | Restarts (`player_restart`, the app's output follower) |

## Decision waiting on the owner
Most of the table is spotifyd. Option on the table: **use the Spotify Mac app as hum's player**
(running, windowless, driven through the Web API like spotifyd). Spotify maintains it, so it
reconnects, follows the audio output, and plays track lists. It would let the spotifyd
workarounds go (restarts, the private playlist, the watchdog). Against: it must be running
(a few hundred MB) and DESIGN.md's original line is "a local player daemon replaces the
official app". The owner is frustrated with the reliability; this is the biggest lever left.
Rewriting the player from scratch was discussed and rejected: there's no official streaming
API, so it would mean another reverse-engineered librespot with the same failures.

Smaller open items:
- Guard against the Mac app playing alongside hum, or just quit it.
- ~1 GB of unused cached audio in `~/.cache/spotifyd` (keep `oauth/` and `zeroconf/`);
  the owner hasn't said to delete it.
- `"lock"` in `away_on` and `return_on_unlock` are off.
- From the audit: a shared search cache, prewarm at start, voice setup off the main thread,
  `fields=` on playlist reads, a token-refresh lock across processes, `reload` ignoring a
  new client id, search ranking for "humble".

## The owner's config (relevant parts)
`~/.config/hum/config.toml`, `[spotify]`: `device = "hum"`, `take_over = true`,
`player_restart` (launchctl kickstart of spotifyd), `player_log =
"~/Library/Logs/spotifyd.log"`, `away_device = "iPhone"`, `headphones_left = "pause"`,
`away_on = ["headphones", "sleep"]`, `headphones = "WH-1000XM6"`, `reconnect_headphones =
true`. `[agent]`: `api` backend, Haiku 5.5, Opus 5.5 as advisor (only for skills with
`advisor: true`, one consult). spotifyd: `~/.config/spotifyd/spotifyd.conf`.

The owner prefers labels and numbers to explanatory UI text, no popups or sounds for
status, and agents that never create playlists without being asked.
