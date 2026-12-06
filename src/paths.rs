//! Where hum keeps things. Same layout on macOS and Linux so the config can live in dotfiles.

use std::path::PathBuf;

fn home() -> PathBuf {
    dirs::home_dir().expect("no home directory")
}

/// `$HUM_CONFIG_DIR`, else `~/.config/hum` (also on macOS, on purpose).
pub fn config_dir() -> PathBuf {
    if let Ok(d) = std::env::var("HUM_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x).join("hum"),
        _ => home().join(".config").join("hum"),
    }
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

/// `$HUM_STATE_DIR`, else `~/.local/state/hum`. Holds the token file. Not for dotfiles.
pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("HUM_STATE_DIR") {
        return PathBuf::from(d);
    }
    match std::env::var("XDG_STATE_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x).join("hum"),
        _ => home().join(".local").join("state").join("hum"),
    }
}

pub fn token_file() -> PathBuf {
    state_dir().join("spotify-token.json")
}

/// `$HUM_SOCKET`, else `$XDG_RUNTIME_DIR/hum.sock`, else `<state>/hum.sock`.
pub fn socket() -> PathBuf {
    if let Ok(s) = std::env::var("HUM_SOCKET") {
        return PathBuf::from(s);
    }
    match std::env::var("XDG_RUNTIME_DIR") {
        Ok(x) if !x.is_empty() => PathBuf::from(x).join("hum.sock"),
        _ => state_dir().join("hum.sock"),
    }
}
