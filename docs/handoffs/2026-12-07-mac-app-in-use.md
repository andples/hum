# Handoff: the Mac app is in daily use (2026-12-07)

Follows `2026-12-06-mac-app-built.md`. Everything in that file's "Not verified" list that
needs Spotify has since been done with the owner. This file is the current state.

## Running on the owner's Mac
- `com.andples.hum` (daemon) and `com.andples.hum.spotifyd` (player, device `hum`) are
  launchd agents that start at login (`RunAtLoad`, `KeepAlive`).
- `/Applications/Hum.app` is built and installed by `mac/build.sh --install`, signed with the
  owner's Apple Development identity. Launch at login is a toggle in its Settings.
- `~/.cargo/bin/hum` is installed by `cargo install --path .`. After a Rust change, also run
  `launchctl kickstart -k gui/$(id -u)/com.andples.hum`.
- Config: `~/.config/hum/config.toml`. Skills: `~/.config/hum/skills/` (copies of
  `contrib/skills/`). State: `~/.local/state/hum/` (tokens, `history.jsonl`, `usage.jsonl`).
- The API key is in the keychain item `anthropic-api-key`, read by `agent.api_key_cmd`.
  Don't read it, even to check its length; the permission classifier refused that before.

## Decisions since the last handoff (with the owner)
- **Command bar on ⌃⌥M.** ⌃⌥P belongs to upomo.
- **The bar copies Sol** (`~/code/personal-programming/sol`, the owner's fork):
  - **Panel** (`macos/sol-macOS/views/Panel.swift`): titled, non-activating, AppKit's default
    show/hide animation.
  - **Placement** (`managers/PanelManager.swift`): 700 wide, centred, top edge 30% of the
    visible height above the middle, on the screen of the front window.
  - **Look:** a bare input with no icon, a selection pill in the accent colour, and a footer of
    action labels with keycaps.
  - **Colours** still come from utheme.
- **Skills by plain name.** `play_album.md` is typed as `play album`. A skill wins over a
  fixed command with the same first words. A leading `/` is still accepted.
- **Agent:**
  - `claude-haiku-5-5` at effort `low`, with Anthropic's advisor tool backed by
    `claude-opus-5-5`. The system prompt says when to consult it.
  - The owner chose this after seeing Opus cost about 2–3¢ per simple request.
  - The advisor's `max_tokens` must be at least 1024; a lower value fails every request.
- **`play <name>` / `queue <name>` don't use the agent.** They take Spotify's clear top match
  (`commands::best_match`). Only unclear text goes to the agent.
- **Errors** show a short label (`src/errors.rs`); the full text is behind Tab in the bar.
- **Params like Claude Code:** Return on `vol`/`seek` opens a slider (arrow acceleration,
  typed values). `shuffle`/`repeat`/`device` open a list. The daemon describes each one as
  `param` on the completion.
- **`usage`** reports agent cost per window and model. Each agent reply shows its own cost.
- **Audio output.** spotifyd keeps the output device it started with, so the app restarts it
  when the Mac's default output changes, then moves playback back to it.
- **Voice is press, not hold.** ⌃⌥V starts dictation into the bar and the transcript fills
  the input live.
  - Return sends it.
  - Typing, or ⌃⌥V again, stops listening and keeps the text to edit.
  - Esc cancels.
  - The recognizer uses the user's language (en-NZ), falling back to en-US, on device when
    supported.

## Verified
- Against real Spotify:
  - login, search completions, playlists with counts;
  - like/unlike, add to / remove from a playlist;
  - waking the device, volume, next;
  - a 90-track discography playlist made by the agent.
- Skills run end to end (`play album damn shuffle`, `about this`, `my taste`). The advisor is
  consulted on `my taste` and not on `about this`.
- Usage pricing reads `usage.iterations` and prices each by its model (the advisor's
  iteration names its model).
- `cargo test` (32) and `swift test` (13) pass; clippy is clean.
- The owner uses the bar daily and reports it working.
- Voice works end to end for the owner (2026-12-07), after they turned on Dictation.

## Not verified by an agent (no synthetic typing; see below)
- Keyboard handling in the live bar: the slider and list editors, Tab for error details.
  Only snapshot renders (`HUM_SNAPSHOT=dir`) and unit tests check them.
- Restarting the player on an output change: the code path is written, but the trigger was
  never exercised (switching outputs would interrupt the owner's audio).
- The claude-cli backend under launchd.

## Voice: what went wrong, for next time
- **Crash on the voice key.** `MainActor.assumeIsolated` inside the Carbon hotkey callback
  crashed in the executor check, probably while the permission prompts were up. Hotkey
  events now go through `DispatchQueue.main.async`. Don't put `assumeIsolated` back there.
- **Background callbacks.** The audio tap and the recognizer call back on their own threads.
  They're built in `nonisolated` static functions so the closures carry no main-actor
  isolation.
- **"Nothing comes through."** The cause was `kLSRErrorDomain 201: Siri and Dictation are
  disabled`. Apple's recognizer refuses every app unless Dictation is on in System Settings →
  Keyboard, and nothing in hum can change that.
  - The bar now shows "Dictation is off" for it, with the full error behind Tab.
  - Every voice step is logged as `voice:` lines in `~/Library/Logs/hum-app.log`:
    authorization, recognizer locale, input format, buffer count and peak after one second,
    and errors. Read those first.
- **AirPods microphone.** The input was 16 kHz mono. Using the AirPods mic switches them to
  call mode, so music sounds worse while listening. hum uses the system's default input; the
  owner can pick the MacBook microphone in Control Centre.

## Later on 2026-12-07
- **Esc doesn't stop a run.** The daemon never cancelled it; the bar now sends progress and
  the result to the toast when it closes, and reopening shows the run. Not exercised live by an
  agent (no synthetic typing): ask the owner.
- **"Mic in use" wasn't hum.** CoreAudio's process list (`kAudioHardwarePropertyProcessObjectList`,
  `kAudioProcessPropertyIsRunningInput`) showed System Settings' Sound pane capturing (its input
  meter). Voice now makes a fresh `AVAudioEngine` per dictation anyway. Use that check first if
  it comes back.
- **⌃⌥←/→ clashed with Sol's window snapping.** Sol's window shortcuts are blanked in
  `~/.config/sol/config.json`, now the `sol` package in the dotfiles (copied, not linked: Sol
  writes the file atomically).
- **spotifyd refuses track lists** (403 "Restriction violated", any `uris`, even one). See
  DESIGN.md: `Core::play_tracks` falls back to the album or hum's private "hum" playlist.
  spotifyd 0.4.2 already embeds librespot 0.8.0; switching to bare librespot wouldn't help.
  The owner is open to forking if spotifyd keeps causing trouble.
- **Autoplay is on** in spotifyd's config: verified, an album's end went on to similar songs.
- **Liked Songs:** the `play liked [shuffle]` skill calls `play_liked`. About 0.08¢ and 11k
  tokens a run (the agent alone used 156k–610k before). Music starts about 7 s after the
  request; most of it is the agent (2–3 s) and reading 1000 tracks. A cached liked list
  would make it faster.
- **Skills reach free text:** the system prompt lists them and the agent calls `skill(name)`.
  The claude-cli backend doesn't get the list.

## Audit (2026-12-07, evening)
Three read-only reviews (Rust security, Rust speed and cost, Swift app), then fixes in
commits c1b618e..ea09ffc. Measured after:
- `play humble` 1.8 s and `play <track uri>` 0.8 s end to end.
- `play_liked` 4.5 s cold, 2.0 s warm (was 8 s); music starts before it returns.

Open (proposed to the owner, not done):
- **Deterministic routes:** `play liked` and `play album`/`play artist` with no model call
  (a `run:` skill key or fixed commands). That's the 2–3 s left on those.
- **Destructive-tool gate in code** (prompt injection from playlist/track names). It needs a
  per-skill allow flag for `clean up` and `on repeat`.
- **Daemon-owned player state, pushed to front ends** (protocol change). It would replace the
  app's polling.
- **Advisor policy.** It's ~3.5¢ a consult and the whole bill: off by default, opt in per skill?
- **`cancel` for agent runs** (Esc could offer it).
- **Token refresh lock across processes** (flock).
- **Search ranking:** Spotify's top album for "humble" is now SAINt JHN's *Humble*, so the
  exact-name rule prefers it over Kendrick's track.
- **Follow-ups go to fixed commands:** "play the third one" right after an agent list played
  the album *The Third One*. While a conversation is live, references like that should go to
  the agent.
- **The app's 10 s status poll** is ~8,600 Spotify calls a day; push state (above) or slow
  it when paused.
- **Voice start** runs `AVAudioEngine` setup on the main thread before the bar draws.
- **`fields=`** on playlist reads; no overall timeout on an agent run.
- **Smaller items:** timing in history/usage rows; a shared search cache for `complete` and
  `run`; prewarm at daemon start; `reload` doesn't change the Spotify client id; Hyprland
  export doesn't quote the binary path.

## Rules learned the hard way
- **Crash reports** are in `~/Library/Logs/DiagnosticReports/Hum-*.ips`. They're JSON after
  the first line; read the faulting thread's frames.
- **Never send synthetic text keystrokes.** Early tests typed into the owner's terminal. A
  synthetic ⌃⌥M is the most that's acceptable, and only when asked.
- **Screen capture:** works only if the owner has granted Screen Recording to the terminal.
- **The owner prefers labels and numbers, no explanatory micro-copy,** and the look of their
  other apps (Sol, Leap, Peek, Dockless).

## Open
- Whether `config.toml`, the skills and the LaunchAgents move into the owner's dotfiles as a
  `hum` package. Ask first.
- An AeroSpace floating rule for `hum` is in `~/dotfiles/aerospace/.config/aerospace/aerospace.toml`,
  uncommitted. That repo has other sessions' uncommitted work.
- A one-hour prompt cache would make sporadic agent use cheaper. It's not done; the owner
  hasn't decided.
- The bar's height follows its content; Sol's is fixed. The owner hasn't asked for fixed.
- M3: the Linux front end, against the same protocol.
