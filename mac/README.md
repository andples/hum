# hum for macOS

A menu-bar app on top of `hum daemon`: global hotkeys, a command bar with autocomplete, and
dictation. It speaks [docs/PROTOCOL.md](../docs/PROTOCOL.md) and nothing else.

```
./build.sh             # build/Hum.app (universal; needs Xcode)
./build.sh --install   # copy to /Applications and relaunch
swift test             # HumKit unit tests
HUM_TEST_SOCKET=~/.local/state/hum/hum.sock swift test   # plus a test against the live daemon
```

The build signs with the first Apple Development or Developer ID identity in your keychain, or
the one in `HUM_SIGN_IDENTITY`. With neither it signs ad hoc, which works, but macOS asks for the
microphone and speech permissions again after every build.

## Behaviour

- **Daemon:** launchd owns it (`contrib/launchd/install.sh`). If `ping` fails at start-up the app
  runs `launchctl kickstart`, and without a LaunchAgent it starts `hum daemon` itself
  (`~/.cargo/bin/hum`, Homebrew, or PATH). One connection, replies matched by id, reconnects.
- **Hotkeys:** from the daemon's `keys` method (`platform: mac`). Carbon `RegisterEventHotKey`,
  so no Accessibility permission. Letters follow the active keyboard layout. Front-end actions:
  `:bar` toggles the command bar, `:voice` starts and stops dictation. The app re-reads keys when
  `config.toml` changes (it polls the file, through the dotfiles symlink) or from Reload Config.
- **Command bar:** typing sends `complete` (120 ms debounce). The first completion is selected
  unless it's the agent suggestion. ↑↓ move, Tab takes the selected text, Return runs the
  selection when it's complete or the typed text otherwise, Esc closes. Skills appear by name as you
  type (`play al…` → `play album`) with their inputs; `/` lists them all. The footer shows now playing. The
  daemon pushes it (`subscribe`) and reads it more often while the bar is open (`focus`).
- **Params:** Return on `vol` or `seek` opens a slider. ←→ (or ↑↓) adjust, speeding up while held;
  typing a number (or m:ss) sets it, a click or drag works too, Return sets it, Esc puts it back.
  Volume follows the slider live. `shuffle`, `repeat` and `device` open a list. The daemon
  describes each (`param` on the completion), so new ones need no app change.
- **Errors:** the short label from the daemon; Tab shows the full text.
- **History:** with nothing typed, the bar lists recent runs (`history`). ↑↓ select one and show
  its full reply and steps; Return runs it again; Tab puts it in the input.
- **Placement:** as Sol's `PanelManager`: 700 wide, centred, top edge 30% of the visible height
  above the middle, on the screen of the front window; AppKit's own panel animation on show
  and hide. Content that would run past the bottom of the screen scrolls.
- **Results:** a fixed command closes the bar and shows a toast near the bottom of the screen.
  An agent run (or skill) keeps the bar open with its steps, the full reply (scrolling when
  long) and its tokens and cost. `usage` shows its table in the bar. Hotkey results always use
  the toast.
- **Audio output:** spotifyd keeps the output device it started with. When the Mac's default
  output changes (headphones connect), the app restarts `com.andples.hum.spotifyd` (the
  LaunchAgent from `contrib/launchd/install.sh`; without it, nothing happens) and, if hum was
  playing, moves playback back to it. When headphones disconnect it pauses instead
  (docs/PROTOCOL.md, "Walking away").
- **Voice:** the voice key (⌃⌥V) starts dictation into the bar; the transcript appears as you
  speak. Return sends it, Esc cancels, and typing or the voice key again stops listening so the
  text can be edited first. Speech framework, on device when supported, with the user's
  language falling back to US English. Failures show in the bar (Tab for the full error), and
  each step is logged to `~/Library/Logs/hum-app.log` (`voice:` lines).
- **Menu bar:** an icon that changes with playback, pushed by the daemon. Click opens the bar;
  right-click has Reload Config, Settings and Quit.

## Theme

Settings → Theme: **utheme** (default), System, Dark or Light. With utheme, hum follows it live
through utheme's client protocol (the same `ThemeFollower` as Leap, Peek and Dockless) and
shows up in `utheme clients`. Without utheme installed it looks like Dark. The other choices
take an accent colour and a background opacity.

Palette roles: `background`, `foreground`, `muted`, `accent`, `selection_background`
(selected row), `red` (errors).

`HUM_SNAPSHOT=/some/dir build/Hum.app/Contents/MacOS/Hum` renders the bar with sample data to
PNGs and quits.
