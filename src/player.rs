//! The daemon owns player state and pushes it: one poller, however many front ends. With no
//! subscriber it doesn't poll at all (`status` still reads on demand).
//!
//! Rate: every 2 s while a bar is open (`focus`), else up to 15 s while playing (sooner when
//! the track is about to end), 60 s while paused. A command through the daemon pokes it to
//! read again shortly after, and once more when Spotify has caught up.

use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};

use crate::core::Core;
use crate::spotify::slim_state;

const FAST: Duration = Duration::from_secs(2);
const PLAYING: Duration = Duration::from_secs(15);
const PAUSED: Duration = Duration::from_secs(60);
/// A bar that never says it closed (the app crashed) stops counting after this.
const FOCUS_MAX: Duration = Duration::from_secs(300);
/// After a poke: Spotify reports a change a moment late.
const POKE_DELAY: Duration = Duration::from_millis(600);
const SETTLE_AGAIN: Duration = Duration::from_millis(2500);

#[derive(Clone, Debug)]
pub struct Snapshot {
    /// `slim_state`, or null when nothing is active.
    pub state: Value,
    pub at: Instant,
}

pub struct Hub {
    tx: watch::Sender<Snapshot>,
    subscribers: AtomicUsize,
    focus_until: std::sync::Mutex<Option<Instant>>,
    poke: Notify,
    /// A first read has been published (until then a subscriber gets nothing, not a null).
    pub ready: std::sync::atomic::AtomicBool,
}

impl Default for Hub {
    fn default() -> Self {
        let (tx, _) = watch::channel(Snapshot { state: Value::Null, at: Instant::now() });
        Hub { tx, subscribers: AtomicUsize::new(0), focus_until: Default::default(), poke: Notify::new(), ready: Default::default() }
    }
}

/// Counts a subscriber while it lives.
pub struct Subscription<'a> {
    hub: &'a Hub,
    pub rx: watch::Receiver<Snapshot>,
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        self.hub.subscribers.fetch_sub(1, Relaxed);
    }
}

impl Hub {
    pub fn subscribe(&self) -> Subscription<'_> {
        self.subscribers.fetch_add(1, Relaxed);
        self.poke();
        Subscription { hub: self, rx: self.tx.subscribe() }
    }

    /// Something probably changed: read soon.
    pub fn poke(&self) {
        self.poke.notify_one();
    }

    /// A bar opened (`true`) or closed.
    pub fn focus(&self, open: bool) {
        *self.focus_until.lock().unwrap() = open.then(|| Instant::now() + FOCUS_MAX);
        if open {
            self.poke();
        }
    }

    fn focused(&self) -> bool {
        self.focus_until.lock().unwrap().is_some_and(|t| Instant::now() < t)
    }

    /// Publishes a fresh read if it differs from the last one in more than the clock.
    fn publish(&self, state: Value) {
        let now = Instant::now();
        let last = self.tx.borrow().clone();
        if !self.ready.swap(true, Relaxed) || changed(&last.state, &state, now.duration_since(last.at)) {
            self.tx.send_replace(Snapshot { state, at: now });
        }
    }
}

/// The event a subscriber gets: the state with its progress brought up to now.
pub fn event(s: &Snapshot) -> Value {
    let mut state = s.state.clone();
    if state["is_playing"] == true
        && let Some(p) = state["progress_s"].as_u64()
    {
        let dur = state["item"]["duration_s"].as_u64().unwrap_or(u64::MAX);
        state["progress_s"] = json!((p + s.at.elapsed().as_secs()).min(dur));
    }
    json!({"type": "state", "state": state})
}

/// Different in anything but progress, or progress off from where the clock puts it (a seek).
pub fn changed(old: &Value, new: &Value, elapsed: Duration) -> bool {
    let strip = |v: &Value| {
        let mut v = v.clone();
        if let Some(o) = v.as_object_mut() {
            o.remove("progress_s");
        }
        v
    };
    if strip(old) != strip(new) {
        return true;
    }
    let (Some(a), Some(b)) = (old["progress_s"].as_i64(), new["progress_s"].as_i64()) else { return false };
    let expected = if new["is_playing"] == true { a + elapsed.as_secs() as i64 } else { a };
    (b - expected).abs() > 3
}

/// How long until the next read.
pub fn next_read(focused: bool, state: &Value) -> Duration {
    if focused {
        return FAST;
    }
    if state["is_playing"] != true {
        return PAUSED;
    }
    let left = match (state["item"]["duration_s"].as_u64(), state["progress_s"].as_u64()) {
        (Some(d), Some(p)) => Duration::from_secs(d.saturating_sub(p)) + Duration::from_millis(700),
        _ => PLAYING,
    };
    left.clamp(Duration::from_secs(1), PLAYING)
}

/// How long to wait after a failed read. Asking again soon doesn't help when nobody is logged
/// in, and keeps a rate limit going.
fn retry_after_error(e: &str) -> Duration {
    if e.contains("rate limit") || e.contains("hum login") { PAUSED } else { Duration::from_secs(10) }
}

/// The poller. Runs for the daemon's life.
pub async fn run(core: Arc<Core>) {
    let hub = &core.hub;
    let mut settle_again = false;
    let mut last_error = String::new();
    loop {
        if hub.subscribers.load(Relaxed) == 0 {
            hub.poke.notified().await;
            continue;
        }
        let state = match core.sp.state().await {
            Ok(s) => {
                last_error.clear();
                s.map(|s| slim_state(&s)).unwrap_or(Value::Null)
            }
            Err(e) => {
                let e = format!("{e:#}");
                // Once, not every few seconds for as long as it lasts.
                if e != last_error {
                    eprintln!("player poll: {e}");
                }
                let wait = retry_after_error(&e);
                last_error = e;
                tokio::time::sleep(wait).await;
                continue;
            }
        };
        let mut wait = next_read(hub.focused(), &state);
        hub.publish(state);
        if std::mem::take(&mut settle_again) {
            wait = wait.min(SETTLE_AGAIN);
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = hub.poke.notified() => {
                tokio::time::sleep(POKE_DELAY).await;
                settle_again = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(playing: bool, progress: u64, duration: u64) -> Value {
        json!({"is_playing": playing, "progress_s": progress, "item": {"uri": "u", "duration_s": duration}})
    }

    #[test]
    fn read_schedule() {
        assert_eq!(next_read(true, &st(false, 0, 200)), FAST);
        assert_eq!(next_read(false, &st(false, 10, 200)), PAUSED);
        assert_eq!(next_read(false, &Value::Null), PAUSED);
        assert_eq!(next_read(false, &st(true, 10, 200)), PLAYING);
        // Four seconds left: read just after the track changes.
        assert_eq!(next_read(false, &st(true, 196, 200)), Duration::from_millis(4700));
        assert_eq!(next_read(false, &st(true, 200, 200)), Duration::from_secs(1));
    }

    #[test]
    fn errors_that_last_are_retried_slowly() {
        assert_eq!(retry_after_error("Spotify rate limit: retry in 3600s"), PAUSED);
        assert_eq!(retry_after_error("not logged in to Spotify: run `hum login`"), PAUSED);
        assert_eq!(retry_after_error("error sending request"), Duration::from_secs(10));
    }

    #[test]
    fn change_detection() {
        let ten = Duration::from_secs(10);
        assert!(!changed(&st(true, 10, 200), &st(true, 20, 200), ten), "the clock moving isn't a change");
        assert!(changed(&st(true, 10, 200), &st(true, 90, 200), ten), "a seek is");
        assert!(changed(&st(true, 10, 200), &st(false, 20, 200), ten), "a pause is");
        assert!(!changed(&st(false, 10, 200), &st(false, 10, 200), ten));
        assert!(changed(&Value::Null, &st(true, 0, 200), ten));
    }

    #[test]
    fn events_extrapolate_progress() {
        let s = Snapshot { state: st(true, 10, 200), at: Instant::now() - Duration::from_secs(5) };
        assert_eq!(event(&s)["state"]["progress_s"], 15);
        let paused = Snapshot { state: st(false, 10, 200), at: Instant::now() - Duration::from_secs(5) };
        assert_eq!(event(&paused)["state"]["progress_s"], 10);
        let end = Snapshot { state: st(true, 198, 200), at: Instant::now() - Duration::from_secs(5) };
        assert_eq!(event(&end)["state"]["progress_s"], 200);
    }
}
