//! Keeps hum's player playing. librespot (under spotifyd 0.4.2) doesn't rebuild its Spotify
//! session when the server closes it: the track in the buffer plays out, the next one's audio
//! key times out, it decodes junk and exits, and launchd starts it again with nothing playing
//! (spotifyd.log, 2026-12-08: 25 closes, 13 crashes). So the daemon reads the player's log
//! (`spotify.player_log`) and, on the first sign, restarts the player and resumes where it was.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::Core;

/// Log lines that mean the player's session is gone (or it's about to crash because of it).
const FAULTS: &[&str] = &[
    "Connection to server closed",
    "Audio key response timeout",
    "Unable to read audio file",
];
/// One recovery covers the lines that follow it (and the restart's own).
const COOLDOWN: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(1);

pub fn fault(line: &str) -> Option<&'static str> {
    FAULTS.iter().copied().find(|f| line.contains(f))
}

pub async fn run(core: Arc<Core>) {
    // Where in the log we've read to; starts at the end (old faults are history).
    let mut read: Option<(String, u64)> = None;
    let mut last: Option<Instant> = None;
    loop {
        tokio::time::sleep(TICK).await;
        let path = core.cfg.read().await.spotify.player_log.clone();
        let path = crate::paths::expand(&path);
        if path.is_empty() {
            read = None;
            continue;
        }
        let Ok(mut f) = std::fs::File::open(&path) else { continue };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let from = match &read {
            Some((p, at)) if *p == path && *at <= len => *at,
            Some((p, _)) if *p == path => 0, // truncated or rotated
            _ => len,
        };
        read = Some((path.clone(), len));
        if len == from || f.seek(SeekFrom::Start(from)).is_err() {
            continue;
        }
        let mut new = Vec::new();
        if f.take(len - from).read_to_end(&mut new).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&new);
        let Some(why) = text.lines().find_map(fault) else { continue };
        if last.is_some_and(|t| t.elapsed() < COOLDOWN) {
            continue;
        }
        last = Some(Instant::now());
        match core.recover_player(why).await {
            Ok(m) => eprintln!("watchdog: {why}: {m}"),
            Err(e) => eprintln!("watchdog: {why}: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faults() {
        assert_eq!(fault("\x1b[31mERROR\x1b[0m] Connection to server closed."), Some("Connection to server closed"));
        assert_eq!(fault("[ERROR] Audio key response timeout"), Some("Audio key response timeout"));
        assert!(fault("[ERROR] Unable to read audio file: Symphonia Decoder Error: end of stream").is_some());
        assert_eq!(fault("[WARN] skipping junk at 5382273 bytes"), None);
        assert_eq!(fault("[INFO] Loading <Lost Souls> with Spotify URI <spotify:track:1EM>"), None);
    }
}
