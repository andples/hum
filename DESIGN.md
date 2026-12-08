# hum — design

Control Spotify without the Spotify app. You get global hotkeys, a command bar with
autocomplete, and an agent for anything that isn't a fixed command ("make a playlist of
every Kendrick studio album"). A local player daemon replaces the official app.

Working name. Rename freely.

## Pieces

```
 hotkeys / command bar / voice           (Mac: Swift menu-bar app; Linux: later)
            │  JSON lines over a Unix socket
            ▼
 hum daemon  ── fixed commands ──────────►  Spotify Web API  ──►  active device
 (Rust)      ── free text ──► agent ─────►  (same tools)         (spotifyd,
             ── hum mcp (stdio) for Claude Code / claude -p        phone, anything)
```

- **`hum` (Rust, this repo)** is one binary: CLI, daemon, MCP server and agent. It runs
  on macOS and Linux.
- **Player:** [spotifyd](https://github.com/Spotifyd/spotifyd), headless, run by launchd on
  macOS (`contrib/launchd`). It is a librespot-based Spotify Connect device, so hum drives it
  through the Web API like any other device. hum never plays audio itself. Chosen over
  spotify_player because hum only needs a backend, not a TUI.
  - **No track lists.** spotifyd 0.4.2 (librespot 0.8.0, the newest) refuses every play
    request given as `uris`, even one track: 403 "Restriction violated". Contexts (album,
    playlist) and shuffle work. One track always plays in its album from that track
    (`Core::play_track`, on every device, as Spotify's apps do; the album and then autoplay
    follow). A list is tried as `uris` until the first refusal, then goes into hum's private
    playlist "hum" (id in `<state>/list-playlist`): the first 100 before playback starts, the
    rest appended in the background.
    Switching to bare librespot wouldn't help; the fix would be in librespot-connect.
  - **Autoplay on** (`autoplay = true`): when a context ends, similar songs follow, as in
    Spotify's own apps. Music stops only when paused.
- **Takeover** (`spotify.take_over`, on by default): new playback (`play <x>`, the agent,
    skills) starts on `spotify.device`, even when the phone is the active device. Resume,
    pause, next and volume act on the active device. A `device <x>` or the agent's
    `transfer_playback` to another device keeps new playback there for two minutes.
  - **spotifyd can go deaf.** After sleep or a network change it may lose its Spotify session
    ("Error while connecting: Invalid state { WebSocket … }"), stay running and drop off the
    device list. When the device isn't listed, takeover runs `spotify.player_restart`
    (`launchctl kickstart -k …`) and waits up to 12 s for it. Measured: `play humble` 5.2 s
    with the restart.
  - **spotifyd drops out mid-session.** librespot doesn't rebuild its session when Spotify's
    server closes it: the buffered track plays out, the next track's audio key times out,
    it decodes junk and exits, and launchd restarts it with nothing playing (2026-12-08: 25
    closes, 13 crashes). The daemon reads `spotify.player_log` and, on those lines while hum
    plays, restarts the player and resumes at the same track and position (`watchdog.rs`).
  - **No audio cache.** spotifyd stores audio in `cache_path` itself, next to the login, and
    librespot's `max_cache_size` limiter evicts any file under it by access time. Once the
    cache filled (~1 GB), it deleted `credentials.json` and spotifyd crash-looped with "no
    credentials found" (2026-12-08, 3000+ restarts). `no_audio_cache = true` removes the limiter.
- **Walking away** (PROTOCOL.md, "Walking away"): when headphones disconnect, the Mac app
    pauses hum's player on the CoreAudio event (`headphones_left`), then `handoff` moves
    playback to `spotify.away_device` (the iPhone) if it's listed, or leaves it paused. The
    speakers are never resumed automatically: the app skips `device hum`/`play` after such a
    change, and the daemon refuses unrecorded resumes until the user issues a command. Lock
    and sleep hand off too when listed in `spotify.away_on` (default headphones and sleep).
    Verified live on 2026-12-08 through the daemon: hum playing → paused → moved to the iPhone
    (listed as "iPhone" while its Spotify app was in the background), and the follower's
    `play` refused. Not yet exercised with real AirPods, a lock or a lid close. What spotifyd
    does when its output device vanishes is still unverified; pausing first covers it.
- **Headphones connected to two devices** (Sony WH-1000XM6, 2026-12-08): opening Spotify
    on the iPhone takes the headphones' audio, even when the phone only shows "playing on
    hum". hum keeps playing into a Mac output that is silent, and macOS can't tell. Pausing,
    resuming and restarting spotifyd don't bring it back; closing the iPhone app does,
    within seconds. The phone also appears in the device list at that moment. Separately,
    reconnecting the phone to the headphones makes its Spotify take over playback; a new
    play from the Mac takes it back (verified, with sound).
- **Coming back** (`spotify.headphones`): an idle iPhone drops off Spotify's device list
    within ~30 s (measured 2026-12-08, Background App Refresh on), so walking away usually
    pauses rather than moves, and an earcup tap resumes on the phone. The headphones don't
    reconnect to the Mac by themselves either. So the Mac app connects them (IOBluetooth
    `openConnection`) while someone is at the Mac, and when they connect, `come_back` with
    reason "headphones" moves what Spotify plays on the phone to the Mac. Its menu bar icon is
    the headphones glyph while they're connected. The XM6 refuses the Mac while the phone
    streams to it and connects at once when the phone pauses (verified 2026-12-08), so hum
    pauses Spotify on the phone first (`make_room`). Disconnecting from the Mac's Bluetooth
    menu stops all this until they connect again.
- **Front ends:** a Mac menu-bar app (Swift) first. On Linux, Hyprland binds call
  `hum run …` until a front end exists.

## Two paths for input

1. **Fixed commands.** They are instant, deterministic and use no LLM:
   `toggle`, `next`, `vol 40`, `like`, `add to Gym`, `play spotify:track:…`. Autocomplete
   only ever suggests fixed commands. Search results come back as completions that carry
   a URI, so choosing "HUMBLE. — Kendrick Lamar" runs `play spotify:track:…`.
2. **The agent.** Anything that doesn't parse as a fixed command, or anything starting
   with `?`, goes to Claude with a set of Spotify tools. The daemon keeps the
   conversation for a few minutes, so follow-ups like "now add the deluxe tracks too"
   work.

**Follow-ups.** While a conversation is live (`agent.memory_minutes`), `play`, `queue` and
`like` with an argument made only of reference words (`it`, `the third one`, `number 3`,
`that again`) go to the agent, so they mean its last list. `play them changes` is still a
search: it has a word that isn't a reference. `commands::is_reference`.

Free text such as `play my top song of last year` is not a fixed command, because
`play <text>` only accepts a URI. It goes to the agent.

## Agent backends

| backend | auth | speed | cost |
|---|---|---|---|
| `api` (default) | Anthropic API key (`api_key_cmd` or env var) | fastest | API credit |
| `claude-cli` | the logged-in `claude` CLI (Max plan) | adds a few seconds of start-up | plan usage |

Both use the same tool set. `api` runs the loop in-process. `claude-cli` runs
`claude -p` with `hum mcp` attached as its only tool source.

The default model is `claude-haiku-5-5` at effort `low`, with Anthropic's advisor tool
backed by `claude-opus-5-5` (`agent.advisor`, `api` backend only). Most requests are a search
and a play, which Haiku handles for about a tenth of a cent. The advisor is consulted only by
skills marked `advisor: true` (owner's choice, 2026-12-08: it was 83% of the bill at about 2¢ a
consult). The skill's prompt asks for it, so the tools and system prompt never change. Opus as the main model cost about
2–3¢ per request, mostly from writing the ~4k-token tool prompt to the cache.

## Spotify constraints (Development Mode, Feb 2026 rules)

- You need your own developer app, and its owner needs Premium. The app allows at most
  5 users.
- Auth is OAuth PKCE (no client secret), with a loopback redirect
  `http://127.0.0.1:<port>/callback`.
- Removed endpoints: artist top tracks, batch `GET /tracks|albums|artists`, browse, other
  users' profiles and playlists.
- Playlist items moved to `/playlists/{id}/items`. Create is now `POST /me/playlists`.
  Save and like go through `PUT|DELETE /me/library?uris=`, which takes URIs, max 40.
- Search returns at most 10 results per page.
- Contents of playlists you don't own can't be read. Spotify's generated playlists
  (Wrapped "Top Songs 20xx", mixes) are therefore out of reach. "Top song of last year"
  means `me/top` with `long_term` (about one year).

## Layout

```
src/
  main.rs      CLI (clap)
  paths.rs     config/state/socket locations
  config.rs    ~/.config/hum/config.toml
  auth.rs      PKCE login, token storage + refresh
  spotify.rs   Web API client (only the endpoints we use)
  commands.rs  fixed-command grammar, execution, completion
  keys.rs      hotkey spec parsing + Hyprland export
  tools.rs     agent tool definitions + dispatch (shared by agent and MCP)
  agent.rs     Claude loop (api) and claude -p backend
  mcp.rs       stdio MCP server
  ipc.rs       socket protocol types + client
  daemon.rs    socket server, agent memory, caches
  player.rs    the poller that pushes player state to subscribers
  permit.rs    which destructive tools a run may use
  skills.rs    skill files, `run:` flags
```

## Milestones

- **M1 (this repo, done):** Rust core: CLI, daemon, protocol, fixed commands, completion,
  agent (both backends), MCP, hotkey config, Hyprland export.
- **M2 (done, `mac/`):** Mac menu-bar app: hotkeys, a Sol-style command bar with history,
  skills, param editors and usage, voice, utheme theming. In daily use against real Spotify
  (see the newest handoff).
- **M3:** Linux front end, using the Mac app as the baseline.
- Later ideas, not commitments: now-playing push events, lyrics, Homebrew/AUR packaging.
