# Handoff: Mac app built, not yet run against Spotify (2026-12-06)

Follows `2026-12-06-mac-app.md`. The app is in `mac/` (see `mac/README.md`).

## Decisions made with the owner
- Daemon: launchd owns it (`contrib/launchd/install.sh`). The app kickstarts it, or starts
  `hum daemon` itself when there is no LaunchAgent.
- Binary: the app uses `~/.cargo/bin/hum`; it is not bundled.
- Player: spotifyd (headless), not spotify_player. Device name `hum`.
- Command bar: centred floating panel. Menu bar: icon only; click opens the bar.
- Hotkeys: `ctrl+alt+…` (AeroSpace owns `alt+letter`, `cmd+alt+space` is Finder search).
  `ctrl+alt+v` is hold to talk.
- Agent: both backends stay; the owner uses `api` with the key in the keychain
  (`anthropic-api-key`).
- Theme: follows utheme live by default (same ThemeFollower as Leap/Peek/Dockless), with
  System/Dark/Light, accent and opacity in Settings for people without utheme.
- No explanatory micro-copy anywhere: labels and numbers only.

## Verified on the Mac
- Swift unit tests, plus a client test against the live daemon (`HUM_TEST_SOCKET`).
- All 8 hotkeys register; ⌘⌥M opens the bar and it takes focus.
- `utheme clients` lists hum following the current theme.
- Bar rendering in the dark fallback and a utheme palette (`HUM_SNAPSHOT`).

## Not verified
- Anything that needs Spotify: the owner hasn't created the Spotify app, run `hum login` or
  `spotifyd authenticate` yet. The first-run checklist in the previous handoff still applies.
- Voice (needs the microphone/speech prompts approved by hand).
- The agent with either backend on this Mac (no API key in the keychain yet).
- That spotifyd keeps its login in `~/.cache/spotifyd/credentials.json`, which is the file
  `install.sh` checks before loading the player.
- Focus fix: the bar now activates hum and hands focus back on close. Before the fix, a
  synthetic-keystroke test showed the panel losing key status and the typed text landing in
  the terminal. Retest by hand, not with synthetic keystrokes.

## Open
- Whether `config.toml` and the LaunchAgents should move into the owner's dotfiles (a `hum`
  package). Ask first; that repo has its own rules and other sessions working in it.
- The template's ctrl+alt keys and `device = "hum"` also apply on Linux.
