# Handoff: the next changes, built (2026-12-08)

Follows `2026-12-07-next-changes.md`. Sections 1–5 are built, plus three things the owner
asked for. Section 6 is waiting on the owner.

## Asked for by the owner
- **The 400s** ("Invalid `signature` in `thinking` block … bound to a different conversation").
  - **Cause:** `agent::compact` rewrites the follow-up memory: it stubs long tool results and
    drops old requests. A thinking block is signed against everything before it.
  - **Fix:**
    - When compaction changes anything, every thinking block is stripped too. Removing all
      of them is allowed.
    - Each result is stubbed once, so the history is append-only in between.
    - If the API still refuses, the run retries once without thinking instead of forgetting
      the conversation.
  - **Verified:** a list → "play the third one" → "which was number 5?" round trip.
- **Takeover** (`spotify.take_over`, default on): new playback (`play <x>`, the agent, skills)
  starts on `spotify.device` even when the phone is active.
  - **Stays on the active device:** resume, pause, next and volume.
  - **Explicit moves win:** a `device <x>` or the agent's `transfer_playback` to another
    device keeps new playback there for 2 minutes.
  - **Root cause of the owner's report:** spotifyd had lost its Spotify session overnight
    (WebSocket error), stayed running, and wasn't a device. Takeover now runs
    `spotify.player_restart` (a launchctl kickstart) when the device is missing.
  - **Measured:** 5.2 s with that restart, 1.8 s warm from another device.
- **`like song [song]`** (`run: like_song`) and plain `like <song>`. Bare `like` is unchanged.

## Handoff sections
1. **Walk away:**
   - **Daemon methods:** `headphones_left`, `handoff`, `come_back`.
   - **Speaker lock:** unrecorded `play`/`toggle` are refused until a recorded command.
   - **Mac app:** pauses on the CoreAudio event when the old output was Bluetooth or AirPlay,
     then hands off. Lock/sleep go through `away_on`. The restart after headphones leave
     never sends `device`/`play`.
   - **Tests:** `Away` decisions in HumKit (`swift test`); `away_action` and the guard in
     Rust.
   - **Live (daemon only):** hum playing → paused → moved to the iPhone, and the automatic
     play refused.
   - **Config:** `away_device = "iPhone"`. The phone was listed as "iPhone" while its
     Spotify app was in the background.
2. **`run:` built-ins:** `play_liked`, `play_album`, `play_artist`, `like_song`. No model
   call and no `usage.jsonl` rows.
   - **Measured through the daemon:** `play album` 1.5–1.6 s, `play artist` 1.4 s,
     `like <song>` 0.7 s.
   - **`play_artist`** is now "the artist, shuffled". The old 25-song career mix is
     `artist_career.md`.
   - **Per call:** Spotify answers in 350–650 ms from NZ, so 1.5 s is about the floor (search
     ‖ devices, play, shuffle ‖ repeat).
3. **Follow-ups:** `commands::is_reference`. Only arguments made entirely of reference words.
4. **Destructive gate:** `src/permit.rs`.
   - **Skills:** `allow: [remove]` on `clean_up` and `on_repeat`.
   - **Consent:** "yes" grants what the last run was refused.
   - **MCP:** gated unless `HUM_MCP_DESTRUCTIVE=1`. The claude-cli backend passes the user's
     words in `HUM_MCP_SAID`.
   - **Not done:** the agent-level injection test with a fake API. The permit has unit tests
     with an injected track name.
5. **Pushed state:** `src/player.rs`, the `subscribe` and `focus` methods. The app's two
   polls are gone. `ping` reports `spotify_requests`; `HUM_DEBUG_SPOTIFY=1` logs each request.
   - **Measured:** 3 reads in 40 s while playing (one subscriber), 1 per minute paused.
   - **Not done:** optimistic patching. A command pokes a read 0.6 s later instead, so
     changes arrive in about 1.2 s.

Also: agent runs give up after 10 minutes. A resume on an already-playing iPhone (403
"Restriction violated") counts as success.

## Verified live after review fixes
- The owner's scenario: another device playing → `surprise me` → plays on `hum`, and the
  follow-up remembers the pick. No 400, no retry needed.
- `handoff` pause branch with `away_device` not listed: "Paused: headphones disconnected",
  then the automatic `play` refused. Config restored to `away_device = "iPhone"`.
- **The iPhone drops off the device list** some minutes after its Spotify app goes to the
  background. At 10:44 it was gone, half an hour after it was listed. So with the phone
  idle, walking away pauses instead of moving. Measuring how long it stays listed is still
  open.

## Not verified live
- Real AirPods leaving, screen lock, lid close. Read `~/Library/Logs/hum-app.log`: the
  `audio output:` and `away (…)` lines carry ms timings.
- The bar's `focus` (no synthetic keys). Ask the owner to open the bar while
  `HUM_DEBUG_SPOTIFY` logging is on, or count `spotify_requests`.
- What spotifyd does when its output device vanishes.
- The claude-cli backend with the permit env vars.

## Waiting on the owner
- **§6 advisor policy:** (a) off by default, on per skill; (b) on with `max_uses: 1`;
  (c) Sonnet as the advisor.
- **`"lock"` in `away_on`**, and **`return_on_unlock`** (both off).

## Incidents (2026-12-08)
- `pkill -f "hum daemon" -n` killed the owner's other Claude Code sessions. BSD pkill reads
  `-n` after the pattern as a second pattern, and matched every `login --noprofile`.
  - **Rule:** kill only by a saved PID.
  - **Also restarted:** spotifyd, the daemon, and Fastmail/Spotify/Claude helpers.
- `hum unlike`, used to undo a test like, unliked the current track (Wesley's Theory)
  instead. Re-saving a liked song moves it to the top of Liked Songs.
  - **Rule:** library tests need a `library check` first and an undo by URI.

## Still open from the audit
A shared search cache for `complete` and `run`; prewarm at start; voice setup off the main
thread; `fields=` on playlist reads; a token-refresh lock across processes; `reload` doesn't
change the Spotify client id; search ranking for "humble".
