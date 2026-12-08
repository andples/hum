//! Where hum keeps things. Same layout on macOS and Linux so the config can live in dotfiles.

use std::path::PathBuf;

fn home() -> PathBuf {
    dirs::home_dir().expect("no home directory")
}

/// A leading `~/` is the home directory (for paths in the config).
pub fn expand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest).to_string_lossy().into_owned(),
        None => p.to_string(),
    }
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

/// Appends one line in a single write (no torn lines when two processes append), creating
/// the file private (0600) and its folder private (0700).
pub fn append_line(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(format!("{line}\n").as_bytes())
}

/// Creates a folder (and parents) readable only by the user, when it doesn't exist yet.
pub fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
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
