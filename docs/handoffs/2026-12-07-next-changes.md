# Handoff: the next changes (agreed direction, 2026-12-07)

Follows `2026-12-07-mac-app-in-use.md`, which has the current state and the audit. This file
lists the changes the owner wants built next. Each section gives the goal, a design,
the files involved, the risks and how to test it. Build them in the order below. Commit after
each working step. Keep `docs/PROTOCOL.md` in sync with `src/daemon.rs` and `src/commands.rs`.

**Not in scope:** cancelling agent runs. The owner wants to start a command and walk away,
so Esc must keep a run going (as it does now). Don't add cancel without asking.

**Owner rules for this work:**
- **Testing against real Spotify may interrupt their music.** That's fine, including on
  their iPhone.
- **No synthetic text keystrokes.** A synthetic ⌃⌥M is the most that's acceptable, and only
  when asked.
- **Labels and numbers.** No explanatory micro-copy.

---

## 1. Walk away, keep listening on the phone

**Goal:** the owner leaves the Mac and the music carries on from their iPhone, without
touching anything. Coming back shouldn't fight them.

**Current behaviour, which is wrong for this.** `mac/Sources/Hum/AudioOutput.swift` runs
when the Mac's default output changes. AirPods walking out of range is such a change, and
the follower then:
1. restarts spotifyd;
2. moves playback back to `hum`, now on the Mac's speakers;
3. resumes it.

So walking away with AirPods sends the music to the empty room.

**Design.** The Mac app detects "away" and asks the daemon to hand playback over.

- **Away signals, checked in this order:**
  - **The headphones left.** The default output stops being a Bluetooth or AirPlay device
    while hum's player is the active device and playing. Read the transport type of the
    old device (`kAudioDevicePropertyTransportType`: Bluetooth, BluetoothLE, AirPlay), and
    remember it before the change.
  - **The screen locked:** the `com.apple.screenIsLocked` distributed notification.
  - **The Mac is going to sleep:** `NSWorkspace.willSleepNotification`. Act synchronously
    and quickly; there are only a few seconds.
- **What happens:**
  - The app sends a new daemon method, `handoff` (below).
  - It does not restart the player or resume on the speakers for a "headphones left"
    change.
  - For other output changes, the existing restart stays.
- **Daemon `handoff`** (`src/commands.rs` + `src/daemon.rs` + PROTOCOL.md):
  - Look up the configured away device: `spotify.away_device = "iPhone"` in `config.toml`.
    Match by substring, like `spotify.device`.
  - If hum's player isn't the active device, or isn't playing, do nothing.
  - If the away device is listed, transfer with `play: true`. Transfer keeps the queue,
    the context and the position.
  - If it isn't listed, pause hum's player so the room goes quiet, and record "paused:
    iPhone not available".
  - Return what happened, for a toast.
- **Coming back:** the default is to do nothing, because Spotify on the phone shows
  "playing on iPhone" and the owner can pull it back. Optionally, `spotify.return_on_unlock
  = true`: on `com.apple.screenIsUnlocked`, if the phone is playing, transfer back to `hum`.
  Ask the owner before turning this on.

**Safety setting: never fall back to the speakers.** The owner asked for this explicitly.
It is separate from the walk-away feature and stays on even if walk-away is off.

`spotify.headphones_left = "pause"`. This is the default; the other value, `"follow"`,
keeps today's behaviour.
- **A guarantee, not a best effort:** when headphones leave, music must not start or
  continue on the Mac's speakers. If playback can't be passed to the phone, it stays
  paused.
- **Pause first, then try the phone.** This runs on the CoreAudio change itself, not after
  the 1.5 s settle in `AudioOutputFollower.changed()`:
  1. Read the old device's transport type. If it was Bluetooth, BluetoothLE or AirPlay
     (headphones or a speaker that went away), and hum's player is the active device, send
     `pause` straight away.
  2. Only then call `handoff`.
  3. `handoff` transfers to the away device with `play: true` only if that device is
     listed, and leaves everything paused otherwise.
  4. No step may resume on `hum`.
- **No automatic resume on the speakers:**
  - The follower's restart path must not send `device hum` or `play` after a "headphones
    left" change.
  - Today it does both when `playing` was true. That's the bug to remove.
  - It may still restart spotifyd, so the player is ready for the next output, but paused.
- **A daemon-side guard as well, in case the app misses the event** (the app crashed, or
  the daemon is driven from elsewhere):
  - The daemon keeps a `speakers_locked` flag, set by `handoff` or a new
    `headphones_left` method.
  - While it's set, the daemon refuses automatic resumes on hum's player: `play` with no
    arguments sent by the app with `"record": false`, and the follower's calls.
  - Any command the user issues clears it: a typed `play`, a hotkey, or a new
    `play <x>`. The user choosing to play on the speakers is fine; only automatic playback
    is blocked.
- **spotifyd's own behaviour when its output device disappears is unverified.** It may
  stop, error, or carry on through the new default output. Pausing on the event covers all
  three. Confirm it live and note the result in DESIGN.md.
- **Toast:** "Paused: headphones disconnected", or "Moved to iPhone".

**Test:**
- Unit-test the decision table:
  - **Old output:** Bluetooth or AirPlay / built-in.
  - **Player state:** hum active and playing / not.
  - **Phone:** listed / not.
  - **Setting:** pause / follow.
- Unit-test the daemon guard: an automatic resume is refused; a user `play` clears the flag.
- **Live:** play on `hum` through AirPods.
  - Phone off or not listed: put the AirPods in their case. Expected: paused, silence from
    the Mac, and the toast.
  - Phone listed: repeat. Expected: playback continues on the phone.
  - Read the millisecond log for the time from the CoreAudio event to the pause request.

**Risks and unknowns (test first):**
- **Is the iPhone listed when idle?** On 2026-12-07 it was listed while playing. iOS Spotify
  drops off the device list some time after it goes to the background. That's why the
  fallback pauses instead of blasting the speakers.
  - Measure how long it stays listed with the phone locked: run `hum devices` every minute.
  - If it drops quickly, the honest UX is a pause plus a phone notification (Spotify's own
    "Playing on hum" bar lets the owner tap to take it over).
- **Screen lock without leaving** (e.g. a long read on another screen) would move the
  music. Make each trigger a setting: `away_on = ["headphones", "lock", "sleep"]`.
  Default to `["headphones", "sleep"]` and ask the owner about lock.
- **Moving AirPods to the phone isn't up to hum.** When they reconnect to the iPhone, iOS
  routes the phone's audio to them, which is what's wanted.

**Test:**
- Unit-test the daemon's choice: `away_device` listed / not listed, hum active / not
  active, playing / paused.
- Live with the owner:
  - Play on `hum` with AirPods, walk out of range: music continues on the phone.
  - Lock the Mac.
  - Close the lid.
- Read `~/Library/Logs/hum-app.log`, which has millisecond timestamps now.

---

## 2. Deterministic routes: no model call for the common plays

**Goal:** `play liked [shuffle]`, `play album <x> [shuffle|repeat]` and
`play artist <x>` answer in about a second. They take 2–3 s of model time now (two Haiku
calls).

**Design:**
- **New skill front-matter key `run:`.** It names a built-in instead of sending the body to
  the agent: `run: play_liked`, `run: play_album`, `run: play_artist`. Parsed in
  `src/skills.rs`, executed in `src/core.rs` before `to_agent`.
- **Flags from the typed words:**
  - **Shuffle words:** shuffle, shuffled, random, mix.
  - **Repeat words:** repeat, loop.
  - **The rest** is the query.
  - Put the word lists in one place with tests.
- **`play_album`:**
  - Search `type=album`, limit 5. Prefer an exact name match; among exact matches, prefer
    the artist the user named.
  - Then play the album context, setting shuffle and repeat afterwards (spotifyd resets
    shuffle on load).
  - **No clear match:** fall back to the agent with the skill body. That keeps today's
    quality for "the deluxe one".
- **`play_artist`:** the artist context, with shuffle on by default.
- **`play_liked`:** call `Core::play_liked` directly.
- **Reply:** a fixed-command `Outcome` (`kind: "command"`), so the bar closes and toasts as
  for `next`.
- **Free text still works:** "play likes songs shuffled" goes to the agent, which calls the
  same tool through the skill index.

**Files:** `src/skills.rs`, `src/core.rs`, `src/commands.rs` (shared search/match helpers),
`contrib/skills/play_liked.md`, `play_album.md`, `play_artist.md`, `docs/SKILLS.md` (document
`run:`).

**Risk:** loose phrasing is understood less well. Mitigated by falling back to the agent
when the match isn't clear (as `best_match` does for `play <name>`).

**Test:**
- Unit tests for flag parsing and album choice.
- Live: time each with `/usr/bin/time -p hum play album damn shuffle`. Target is under 1.5 s.
- Check `usage.jsonl` gains no rows.

---

## 3. Follow-ups go to the agent while a conversation is live

**Goal:** right after an agent reply, "play the third one", "add those to a playlist" and
"no, the other one" reach the agent. On 2026-12-07, "play the third one" played the album
*The Third One* instead.

**Design (in `Core::run`, `src/core.rs`):**
- **While a conversation is live** (`convo.last` within `memory_minutes`), check fixed
  `play`/`queue` searches and unparsed input for references first:
  - ordinals: first … tenth, 1st…, "number 3", "#3";
  - pronouns: it, that, those, them, these, "the other";
  - "the same", "again", "instead".
- **On a match**, send it to the agent; otherwise route as today.
- **Plain commands** (`next`, `vol 30`, …) never go to the agent.
- **No live conversation** means routing as today.

**Risk:** a real title such as "Them Changes" while a conversation is live. Only treat it as
a reference when `best_match` has no exact match for the whole text, or when the reference
word is the whole argument ("play it", "play the third one" with an ordinal).

**Test:**
- Unit tests over a table of inputs × live / not live.
- Live: "list my 10 most recently liked songs", then "play the third one" should play track 3.

---

## 4. Destructive tools need the user's own words

**Goal:** text from Spotify can't make the agent delete or publish things. Track, album and
playlist names, and public playlist names, all reach the model in tool results. Today the
only guard is one system-prompt line, on Haiku at low effort.

**Design (`src/tools.rs`, `src/agent.rs`, `src/core.rs`):**
- **A per-run `Permit`**, passed to `tools::call`.
- **Destructive calls** are `remove_from_playlist`, `library` with
  remove/unlike/unfollow, and `edit_playlist` with `public: true`. Each needs one of:
  - the user's own input contains a matching verb (remove, delete, unlike, unfollow, clear,
    clean, public, share);
  - the skill being run has `allow: [remove, unlike, public]` in its front matter.
    `clean_up.md` and `on_repeat.md` need it.
- **Otherwise the tool returns `is_error`:** "needs the user's say-so; ask them". The agent
  then asks in its reply.
- **A cap per run** (e.g. 200 removals) unless the skill allows more.
- **MCP (`hum mcp`):** the client (Claude Code) has its own permission prompts. Gate the
  same way by default and allow it with an env var.

**Risk:** friction when the user says it in other words ("get rid of"). Add those words,
and keep the error message short so the agent asks.

**Test:**
- Unit tests for the permit.
- An agent test with a fake tool result containing an instruction to unlike everything.
  The call must be refused.

---

## 5. The daemon owns player state and pushes it

**Goal:** no polling from front ends. The Mac app polls `status` every 10 s and the open
bar every 2 s, about 8,600 Spotify calls a day with the bar closed. `status`, the bar's
params and `toggle`/`like`/`vol` then answer at once.

**Design:**
- **One poller in the daemon:**
  - **Rate:** about every 2 s while a client is subscribed and the bar is open; every 15 s
    while playing; every 60 s while paused.
  - **Change detection:** a track change needs no faster poll; use the remaining time of
    the track (`duration − progress`) to schedule the next read.
  - **Hum's own commands** patch the state at once (optimistically), then confirm on the
    next read.
- **Progress** is extrapolated between reads.
- **New method `subscribe`:** the daemon sends `{"event": {"type": "state", ...}}` on that
  request id whenever the state changes. The request never completes.
  - **PROTOCOL.md** needs: the event shape, and that the stream ends when the connection
    closes.
  - **Linux front end (M3)** uses the same mechanism.
- **Mac app:** replace both timers with one subscription. The bar shows the pushed state at
  once when it opens.

**Risk:**
- State changed on another device is up to one poll interval late.
- `like` and `toggle` must act on fresh state: keep the 3 s settle rule, and read fresh if
  the cached track could have ended (`progress + elapsed ≥ duration`).

**Test:**
- Unit tests for the scheduling arithmetic.
- Live: count Spotify calls for 10 minutes. Add a debug counter in `Spotify::req` with
  method, path, status and ms; it is also wanted for audit item "timing data".

---

## 6. Advisor policy

**Goal:** the advisor (Opus) is about 3.5¢ per consult and nearly the whole Anthropic bill.
Haiku runs cost about 0.1¢.

**Design (the owner hasn't chosen; offer these):**
- **(a) Off by default, on per skill:** `advisor: true` in `my_taste.md`, `dj_set.md`,
  `tour.md`, `discography.md`.
  - Free text gets no advisor unless it asks for a playlist of more than about 30 tracks.
  - Detect that in the system prompt or a cheap keyword check.
- **(b) Keep it on, stricter note, `max_uses: 1`.**
- **(c) Sonnet as the advisor** (`claude-sonnet-5-5`), about half the price.

Whichever is chosen:
- `usage` should show advisor spend separately; it already prices per model.
- Two system-prompt variants split the prompt cache. That's fine on Haiku.

**Test:** run `my taste` and `about this` both ways. Compare `usage.jsonl` and the replies.

---

## Also open (smaller, from the audit)

- Timing in history and usage rows, and the Spotify request counter.
- A shared search cache for `complete` and `run`, so Return after typing costs no search.
- Prewarm at daemon start: token, `/me`, playlists.
- Voice setup off the main thread before the bar draws.
- `fields=` on playlist reads.
- An overall timeout on an agent run.
- A token-refresh lock across processes.
- `reload` doesn't change the Spotify client id.
- Search ranking: "humble" now prefers SAINt JHN's album *Humble* over Kendrick's track.
