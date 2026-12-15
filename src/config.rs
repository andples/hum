//! `~/.config/hum/config.toml`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::paths;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub spotify: SpotifyConfig,
    pub agent: AgentConfig,
    /// Hotkey → command. Shared by every platform.
    pub keys: BTreeMap<String, String>,
    /// Per-platform additions/overrides. An empty command removes a shared binding.
    pub keys_mac: BTreeMap<String, String>,
    pub keys_linux: BTreeMap<String, String>,
    /// First word → replacement text, e.g. `gym = "playlist spotify:playlist:…"`.
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpotifyConfig {
    pub client_id: String,
    pub redirect_port: u16,
    /// Device to wake when nothing is playing anywhere (substring of the device name).
    pub device: String,
    /// Step for `vol +` / `vol -` with no number.
    pub volume_step: u8,
    /// New playback (play <x>, the agent, skills) starts on `device`, even when another device
    /// (a phone) is active. Resume, pause, next and volume act on the active device.
    pub take_over: bool,
    /// Shell command that restarts the player for `device` when it isn't listed.
    pub player_restart: String,
    /// The player's log (e.g. spotifyd's launchd log). When it shows the player lost its
    /// Spotify session while playing, hum restarts it (`player_restart`) and resumes there.
    pub player_log: String,
    /// Where music goes when you walk away from the Mac (part of a device name, e.g. "iPhone").
    pub away_device: String,
    /// When headphones (Bluetooth, AirPlay) disconnect while hum plays: "pause" (never the
    /// speakers; hand over to `away_device` if it's there) or "follow" (restart on the new output).
    pub headphones_left: String,
    /// What counts as walking away: "headphones", "lock", "sleep".
    pub away_on: Vec<String>,
    /// On unlocking the Mac, move playback back from `away_device` to `device`.
    pub return_on_unlock: bool,
    /// Your Bluetooth headphones (part of the name, e.g. "WH-1000XM6"). The Mac app shows
    /// whether they're connected in the menu bar and, when they reconnect, brings back music
    /// that walking away moved to `away_device`.
    pub headphones: String,
    /// While you're using the Mac, keep trying to connect `headphones` when they're paired but
    /// not connected (they're with you, but stayed with the phone).
    pub reconnect_headphones: bool,
}

impl Default for SpotifyConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            redirect_port: 8898,
            device: String::new(),
            volume_step: 5,
            take_over: true,
            player_restart: String::new(),
            player_log: String::new(),
            away_device: String::new(),
            headphones_left: "pause".into(),
            away_on: vec!["headphones".into(), "sleep".into()],
            return_on_unlock: false,
            headphones: String::new(),
            reconnect_headphones: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    Api,
    ClaudeCli,
    Off,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub backend: Backend,
    pub model: String,
    pub effort: String,
    /// A stronger model the agent can consult on harder requests (Anthropic's advisor tool,
    /// `api` backend only). Empty turns it off.
    pub advisor: String,
    /// Shell command that prints the Anthropic API key (preferred: keeps secrets out of dotfiles).
    pub api_key_cmd: String,
    /// Env var holding the key, used when `api_key_cmd` is empty.
    pub api_key_env: String,
    /// Follow-up window: the daemon keeps the conversation this long after the last request.
    pub memory_minutes: u64,
    /// Path to the `claude` binary for the `claude-cli` backend.
    pub claude_path: String,
    /// Free text that isn't a fixed command goes to the agent (otherwise it's an error).
    pub fallback: bool,
    /// Extra instructions appended to the agent's system prompt.
    pub instructions: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            backend: Backend::Api,
            model: "claude-haiku-5-5".into(),
            effort: "low".into(),
            advisor: "claude-opus-5-5".into(),
            api_key_cmd: String::new(),
            api_key_env: "ANTHROPIC_API_KEY".into(),
            memory_minutes: 10,
            claude_path: "claude".into(),
            fallback: true,
            instructions: String::new(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Config> {
        let path = paths::config_file();
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config> {
        Ok(toml::from_str(text)?)
    }

    /// Bindings for this platform: shared `[keys]` plus `[keys_mac]` or `[keys_linux]`.
    pub fn effective_keys(&self, platform: Platform) -> BTreeMap<String, String> {
        let extra = match platform {
            Platform::Mac => &self.keys_mac,
            Platform::Linux => &self.keys_linux,
        };
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in self.keys.iter().chain(extra.iter()) {
            let k = crate::keys::normalize(k).unwrap_or_else(|_| k.clone());
            if v.trim().is_empty() {
                out.remove(&k);
            } else {
                out.insert(k, v.clone());
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Linux,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Linux
        }
    }
}

pub const TEMPLATE: &str = r#"# hum config. Lives in ~/.config/hum/config.toml on macOS and Linux.
# Reload a running daemon with `hum reload`.

[spotify]
# Your app's Client ID from https://developer.spotify.com/dashboard
# Redirect URI to register there: http://127.0.0.1:8898/callback
client_id = ""
redirect_port = 8898
# Device to wake when nothing is active (part of its name), e.g. spotifyd's device_name.
device = "hum"
volume_step = 5
# New playback (play <x>, the agent, skills) starts on `device`, even when your phone is playing.
take_over = true
# Restarts `device`'s player when it has dropped off the device list.
# macOS:  launchctl kickstart -k gui/$(id -u)/com.andples.hum.spotifyd
# Linux:  systemctl --user restart spotifyd
player_restart = ""
# The player's log: when it shows the player lost its Spotify session, restart it and resume.
player_log = ""
# Walking away: hand playback to this device (part of its name), e.g. "iPhone".
away_device = ""
# Headphones disconnect while hum plays: "pause" (never the speakers) or "follow".
headphones_left = "pause"
# What counts as walking away: "headphones", "lock", "sleep".
away_on = ["headphones", "sleep"]
return_on_unlock = false
# Bluetooth headphones (part of the name): menu bar indicator, reconnect, music back on return.
headphones = ""
reconnect_headphones = true

[agent]
# "api" (Anthropic API key), "claude-cli" (your logged-in `claude`), or "off"
backend = "api"
model = "claude-haiku-5-5"
effort = "low"
# Consulted only by skills with `advisor: true` (my taste, dj set, tour, discography). "" = off.
# For claude-haiku-5-5: claude-sonnet-5-5 or claude-opus-5-5.
advisor = "claude-opus-5-5"
# Command that prints the key. Keeps the secret out of this file.
# macOS:  security find-generic-password -s anthropic-api-key -w
# Linux:  pass show anthropic
api_key_cmd = ""
api_key_env = "ANTHROPIC_API_KEY"
memory_minutes = 10
claude_path = "claude"
fallback = true
instructions = ""

# Hotkey = command. Modifiers: cmd (= super on Linux), ctrl, alt (= opt), shift.
# Values starting with ":" are front-end actions (e.g. ":bar", ":voice").
[keys]
"ctrl+alt+space" = "toggle"
"ctrl+alt+right" = "next"
"ctrl+alt+left" = "prev"
"ctrl+alt+up" = "vol +"
"ctrl+alt+down" = "vol -"
"ctrl+alt+l" = "like"
"ctrl+alt+m" = ":bar"
# Dictate into the command bar (press again to stop).
"ctrl+alt+v" = ":voice"

[keys_mac]

[keys_linux]

[aliases]
# gym = "playlist spotify:playlist:37i9dQZF1DX76Wlfdnj7AP"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses() {
        let c = Config::parse(TEMPLATE).unwrap();
        assert_eq!(c.spotify.redirect_port, 8898);
        assert_eq!(c.agent.backend, Backend::Api);
        assert_eq!(c.keys.get("ctrl+alt+right").unwrap(), "next");
        assert_eq!(c.keys.get("ctrl+alt+v").unwrap(), ":voice");
    }

    #[test]
    fn empty_is_default() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.agent.model, "claude-haiku-5-5");
    }

    #[test]
    fn platform_overrides() {
        let c = Config::parse(
            r#"
[keys]
"cmd+alt+right" = "next"
"alt+cmd+l" = "like"
[keys_linux]
"cmd+alt+right" = ""
"super+shift+n" = "next"
"#,
        )
        .unwrap();
        let mac = c.effective_keys(Platform::Mac);
        assert_eq!(mac.len(), 2);
        assert!(mac.contains_key("cmd+alt+l"));
        let lin = c.effective_keys(Platform::Linux);
        assert!(!lin.contains_key("cmd+alt+right"));
        assert_eq!(lin.get("cmd+shift+n").unwrap(), "next");
    }

    #[test]
    fn unknown_field_rejected() {
        assert!(Config::parse("[spotify]\nclientid = \"x\"").is_err());
    }
}
