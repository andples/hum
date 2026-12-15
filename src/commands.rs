//! Fixed commands: grammar, execution and autocomplete. No LLM on this path.

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};

use crate::core::Core;
use crate::spotify::{self, is_uri, slim_state, slim_track, to_uri};

#[derive(Debug, Clone, PartialEq)]
pub enum Adj {
    Abs(i64),
    Rel(i64),
    /// Bare `+` / `-`: one configured step up (1) or down (-1).
    Step(i8),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Toggle,
    Resume,
    Pause,
    Next,
    Prev,
    Like,
    Unlike,
    Shuffle(Option<bool>),
    /// None cycles off → context → track → off.
    Repeat(Option<&'static str>),
    Volume(Adj),
    Seek(Adj),
    PlayUri(String),
    /// `play kid cudi`: search, and play the clear best match. No clear match goes to the agent.
    PlaySearch(String),
    Queue(String),
    QueueSearch(String),
    /// `like humble`: like a named song (the `like_song` built-in).
    LikeSearch(String),
    /// Playlist name or URI.
    Playlist(String),
    AddTo(String),
    RemoveFrom(String),
    Device(String),
    Devices,
    Status,
    Usage,
    /// Bare `vol` / `seek`: report the current value.
    Show(&'static str),
    /// A verb typed without the argument it needs: `playlist`, `queue`, `device`.
    Needs(&'static str, &'static str),
    Ask(String),
}

/// Verb table for completion: (verb, takes argument, short description).
pub const VERBS: &[(&str, bool, &str)] = &[
    ("toggle", false, "play/pause"),
    ("play", true, "resume, or play a search result"),
    ("pause", false, ""),
    ("next", false, ""),
    ("prev", false, ""),
    ("like", false, "save current track"),
    ("unlike", false, "remove current track"),
    ("queue", true, "queue a search result"),
    ("playlist", true, "play one of your playlists"),
    ("add to", true, "add current track to a playlist"),
    ("remove from", true, "remove current track from a playlist"),
    ("shuffle", true, "on / off"),
    ("repeat", true, "off / context / track"),
    ("vol", true, "0–100, +N, -N"),
    ("seek", true, "seconds, m:ss, +N, -N"),
    ("device", true, "move playback"),
    ("devices", false, ""),
    ("status", false, ""),
    ("usage", false, "agent tokens and cost"),
];

fn parse_adj(s: &str, allow_time: bool) -> Option<Adj> {
    let s = s.trim();
    // Bounded here, so the volume and seek arithmetic later can't overflow.
    let num = |t: &str| -> Option<i64> {
        let n = if allow_time && let Some((m, sec)) = t.split_once(':') {
            m.parse::<i64>().ok()?.checked_mul(60)?.checked_add(sec.parse::<i64>().ok()?)?
        } else {
            t.parse().ok()?
        };
        (n.abs() <= 10_000_000).then_some(n)
    };
    if let Some(r) = s.strip_prefix('+') {
        return Some(if r.is_empty() { Adj::Step(1) } else { Adj::Rel(num(r)?) });
    }
    if let Some(r) = s.strip_prefix('-') {
        return Some(if r.is_empty() { Adj::Step(-1) } else { Adj::Rel(-num(r)?) });
    }
    num(s).map(Adj::Abs)
}

/// Replaces a leading alias word with its expansion.
pub fn expand_alias(input: &str, aliases: &std::collections::BTreeMap<String, String>) -> String {
    let t = input.trim();
    let (first, rest) = t.split_once(' ').unwrap_or((t, ""));
    match aliases.get(&first.to_lowercase()) {
        Some(exp) if rest.is_empty() => exp.clone(),
        Some(exp) => format!("{exp} {rest}"),
        None => t.to_string(),
    }
}

/// `None` = not a fixed command (goes to the agent).
pub fn parse(input: &str) -> Option<Cmd> {
    let t = input.trim();
    if let Some(q) = t.strip_prefix('?') {
        return Some(Cmd::Ask(q.trim().to_string()));
    }
    // Split the original text: lowercasing can change byte lengths (`ẞ` → `ß`).
    let (verb_raw, arg) = match t.split_once(char::is_whitespace) {
        Some((v, a)) => (v, a.trim()),
        None => (t, ""),
    };
    let lower = verb_raw.to_lowercase();
    let verb = lower.as_str();
    let arg_l = arg.to_lowercase();
    Some(match (verb, arg_l.as_str()) {
        ("ask", a) if !a.is_empty() => Cmd::Ask(arg.to_string()),
        ("toggle" | "pp" | "playpause", "") => Cmd::Toggle,
        ("play" | "resume", "") => Cmd::Resume,
        ("pause" | "stop", "") => Cmd::Pause,
        ("next" | "skip" | "n", "") => Cmd::Next,
        ("prev" | "previous" | "back" | "p", "") => Cmd::Prev,
        ("like" | "save" | "heart", "") => Cmd::Like,
        ("unlike" | "unsave" | "unheart", "") => Cmd::Unlike,
        ("like" | "heart", a) if is_current(a) => Cmd::Like,
        ("like" | "heart", _) => Cmd::LikeSearch(arg.to_string()),
        ("shuffle", "") => Cmd::Shuffle(None),
        ("shuffle", "on" | "true" | "yes") => Cmd::Shuffle(Some(true)),
        ("shuffle", "off" | "false" | "no") => Cmd::Shuffle(Some(false)),
        ("repeat", "") => Cmd::Repeat(None),
        ("repeat", "off" | "none" | "no") => Cmd::Repeat(Some("off")),
        ("repeat", "track" | "one" | "song") => Cmd::Repeat(Some("track")),
        ("repeat", "context" | "all" | "on" | "playlist" | "album") => Cmd::Repeat(Some("context")),
        ("vol" | "volume", "") => Cmd::Show("volume"),
        ("seek", "") => Cmd::Show("position"),
        ("queue", "") => Cmd::Needs("queue", "a song"),
        ("playlist", "") => Cmd::Needs("playlist", "a name"),
        ("device", "") => Cmd::Needs("device", "a name"),
        ("add" | "remove", "") => Cmd::Needs("add to / remove from", "a playlist"),
        ("vol" | "volume", a) => Cmd::Volume(parse_adj(a, false)?),
        ("mute", "") => Cmd::Volume(Adj::Abs(0)),
        ("seek", a) if !a.is_empty() => Cmd::Seek(parse_adj(a, true)?),
        ("play", _) => match to_uri(arg) {
            Some(u) => Cmd::PlayUri(u),
            None => Cmd::PlaySearch(arg.to_string()),
        },
        ("queue", _) => match to_uri(arg) {
            Some(u) => Cmd::Queue(Some(u).filter(|u| spotify::uri_kind(u) == Some("track"))?),
            None => Cmd::QueueSearch(arg.to_string()),
        },
        ("playlist", a) if !a.is_empty() => Cmd::Playlist(arg.to_string()),
        ("add", _) => Cmd::AddTo(strip_word(arg, "to")?.to_string()),
        ("remove", _) => Cmd::RemoveFrom(strip_word(arg, "from")?.to_string()),
        ("device", a) if !a.is_empty() => Cmd::Device(arg.to_string()),
        ("devices", "") => Cmd::Devices,
        ("status" | "now" | "np", "") => Cmd::Status,
        ("usage" | "cost" | "tokens", "") => Cmd::Usage,
        _ => return None,
    })
}

fn strip_word<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let (w, rest) = s.split_once(char::is_whitespace)?;
    (w.eq_ignore_ascii_case(word) && !rest.trim().is_empty()).then(|| rest.trim())
}

#[derive(Debug, Serialize)]
pub struct Outcome {
    /// "command", "agent", or "report" (a fixed command whose message is a multi-line table).
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl Outcome {
    pub fn cmd(message: impl Into<String>) -> Self {
        Self { kind: "command", message: message.into(), data: Value::Null }
    }
}

pub fn track_label(t: &Value) -> String {
    let name = t["name"].as_str().unwrap_or("?");
    let artists: Vec<&str> = t["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
    if artists.is_empty() { name.to_string() } else { format!("{name} — {}", artists.join(", ")) }
}

/// What `run` decided about a playlist/device argument.
pub enum Resolved {
    One(Value),
    /// Nothing matched: hand the whole input to the agent.
    None,
    Many(Vec<String>),
}

pub async fn execute(core: &Core, cmd: Cmd) -> Result<Outcome> {
    let sp = &core.sp;
    Ok(match cmd {
        Cmd::Toggle => match sp.state().await? {
            Some(s) if s["is_playing"].as_bool() == Some(true) => {
                sp.pause().await?;
                Outcome::cmd("Paused")
            }
            _ => {
                sp.play(None, None, None).await?;
                Outcome::cmd("Playing")
            }
        },
        Cmd::Resume => {
            match sp.play(None, None, None).await {
                // Some players (iOS) refuse a resume while already playing.
                Err(e) if spotify::is_restricted(&e) && sp.state().await.ok().flatten().is_some_and(|s| s["is_playing"] == true) => {}
                other => other?,
            }
            Outcome::cmd("Playing")
        }
        Cmd::Pause => {
            sp.pause().await?;
            Outcome::cmd("Paused")
        }
        Cmd::Next => {
            sp.next().await?;
            Outcome::cmd("Next")
        }
        Cmd::Prev => {
            sp.previous().await?;
            Outcome::cmd("Previous")
        }
        Cmd::Like | Cmd::Unlike => {
            let t = current_track(core).await?;
            let uri = t["uri"].as_str().ok_or_else(|| anyhow!("current item has no URI"))?.to_string();
            if cmd == Cmd::Like {
                sp.library_save(&[uri]).await?;
                Outcome::cmd(format!("Liked {}", track_label(&t)))
            } else {
                sp.library_remove(&[uri]).await?;
                Outcome::cmd(format!("Unliked {}", track_label(&t)))
            }
        }
        Cmd::Shuffle(on) => {
            let on = match on {
                Some(b) => b,
                None => !state_or_err(core).await?["shuffle_state"].as_bool().unwrap_or(false),
            };
            sp.shuffle(on).await?;
            Outcome::cmd(if on { "Shuffle on" } else { "Shuffle off" })
        }
        Cmd::Repeat(mode) => {
            let mode = match mode {
                Some(m) => m,
                None => match state_or_err(core).await?["repeat_state"].as_str() {
                    Some("off") => "context",
                    Some("context") => "track",
                    _ => "off",
                },
            };
            sp.repeat(mode).await?;
            Outcome::cmd(format!("Repeat {mode}"))
        }
        Cmd::Volume(adj) => {
            let mut last = core.volume.lock().await;
            let recent = last.filter(|(at, _)| at.elapsed() < crate::core::VOLUME_MEMORY).map(|(_, v)| v);
            let target = match adj {
                Adj::Abs(v) => v,
                Adj::Rel(_) | Adj::Step(_) => {
                    let cur = match recent {
                        Some(v) => v,
                        None => {
                            let s = state_or_err(core).await?;
                            s["device"]["volume_percent"]
                                .as_i64()
                                .ok_or_else(|| anyhow!("this device has no volume control"))?
                        }
                    };
                    let step = core.cfg.read().await.spotify.volume_step as i64;
                    cur + match adj {
                        Adj::Step(dir) => step * dir as i64,
                        Adj::Rel(d) => d,
                        Adj::Abs(_) => unreachable!(),
                    }
                }
            };
            let target = target.clamp(0, 100) as u8;
            sp.volume(target).await?;
            *last = Some((std::time::Instant::now(), target as i64));
            Outcome::cmd(format!("Volume {target}"))
        }
        Cmd::Seek(adj) => {
            let secs = match adj {
                Adj::Abs(v) => v,
                Adj::Rel(_) | Adj::Step(_) => {
                    let s = state_or_err(core).await?;
                    let d = match adj {
                        Adj::Step(dir) => 10 * dir as i64,
                        Adj::Rel(d) => d,
                        Adj::Abs(_) => unreachable!(),
                    };
                    s["progress_ms"].as_i64().unwrap_or(0) / 1000 + d
                }
            }
            .max(0) as u64;
            sp.seek(secs * 1000).await?;
            Outcome::cmd(format!("Seek {}:{:02}", secs / 60, secs % 60))
        }
        Cmd::PlayUri(uri) => {
            let label = play_uri(core, &uri).await?;
            Outcome::cmd(format!("Playing {label}"))
        }
        Cmd::Queue(uri) => {
            sp.queue_add(&uri).await?;
            let t = sp.track(&uri).await.unwrap_or(Value::Null);
            Outcome::cmd(format!("Queued {}", if t.is_null() { uri } else { track_label(&t) }))
        }
        Cmd::Playlist(_) | Cmd::AddTo(_) | Cmd::RemoveFrom(_) | Cmd::Device(_) | Cmd::PlaySearch(_) | Cmd::QueueSearch(_) | Cmd::LikeSearch(_) => {
            bail!("unresolved argument (internal)")
        }
        Cmd::Devices => {
            let d: Vec<Value> = sp.devices().await?.iter().map(spotify::slim_device).collect();
            let names: Vec<String> = d
                .iter()
                .map(|x| format!("{}{}", x["name"].as_str().unwrap_or("?"), if x["active"] == true { " *" } else { "" }))
                .collect();
            Outcome { kind: "command", message: if names.is_empty() { "No devices".into() } else { names.join(", ") }, data: json!(d) }
        }
        Cmd::Status => match sp.state().await? {
            Some(s) if s["item"].is_object() => {
                let icon = if s["is_playing"] == true { "▶" } else { "⏸" };
                Outcome { kind: "command", message: format!("{icon} {}", track_label(&s["item"])), data: slim_state(&s) }
            }
            _ => Outcome::cmd("Nothing playing"),
        },
        Cmd::Show(what) => {
            let st = state_or_err(core).await?;
            if what == "volume" {
                let v = st["device"]["volume_percent"].as_i64().ok_or_else(|| anyhow!("this device has no volume control"))?;
                Outcome { kind: "command", message: format!("Volume {v}"), data: json!({"value": v}) }
            } else {
                let p = st["progress_ms"].as_i64().unwrap_or(0) / 1000;
                Outcome { kind: "command", message: format!("At {}:{:02}", p / 60, p % 60), data: json!({"value": p}) }
            }
        }
        Cmd::Needs(verb, what) => bail!("{verb} needs {what}"),
        Cmd::Usage => {
            let s = core.usage.summary();
            Outcome { kind: "report", message: crate::usage::report(&s), data: s }
        }
        Cmd::Ask(_) => bail!("agent command reached fixed executor (internal)"),
    })
}

/// Executes a command whose argument resolved to a playlist or device.
pub async fn execute_resolved(core: &Core, cmd: &Cmd, target: &Value) -> Result<Outcome> {
    let sp = &core.sp;
    let name = target["name"].as_str().unwrap_or("?");
    let uri = target["uri"].as_str().unwrap_or_default().to_string();
    Ok(match cmd {
        Cmd::Playlist(_) => {
            sp.play(Some(&uri), None, None).await?;
            Outcome::cmd(format!("Playing {name}"))
        }
        Cmd::AddTo(_) => {
            let t = current_track(core).await?;
            let turi = t["uri"].as_str().ok_or_else(|| anyhow!("no current track"))?.to_string();
            sp.playlist_add(&uri, &[turi]).await?;
            core.invalidate_playlists().await;
            Outcome::cmd(format!("Added {} to {name}", track_label(&t)))
        }
        Cmd::RemoveFrom(_) => {
            let t = current_track(core).await?;
            let turi = t["uri"].as_str().ok_or_else(|| anyhow!("no current track"))?.to_string();
            sp.playlist_remove(&uri, &[turi]).await?;
            core.invalidate_playlists().await;
            Outcome::cmd(format!("Removed {} from {name}", track_label(&t)))
        }
        Cmd::Device(_) => {
            let id = target["id"].as_str().ok_or_else(|| anyhow!("device has no id"))?;
            let playing = sp.state().await?.is_some_and(|s| s["is_playing"] == true);
            sp.transfer(id, playing).await?;
            Outcome::cmd(format!("Moved to {name}"))
        }
        _ => bail!("not a resolvable command"),
    })
}

async fn state_or_err(core: &Core) -> Result<Value> {
    match core.sp.state().await? {
        Some(s) => Ok(s),
        None => {
            core.sp.wake_device().await?;
            core.sp.state().await?.ok_or_else(|| anyhow!("nothing is playing"))
        }
    }
}

async fn current_track(core: &Core) -> Result<Value> {
    let s = core.sp.state().await?.ok_or_else(|| anyhow!("nothing is playing"))?;
    if !s["item"].is_object() {
        bail!("nothing is playing");
    }
    Ok(s["item"].clone())
}

/// Plays any URI the right way: tracks as a one-item list, everything else as a context.
pub async fn play_uri(core: &Core, uri: &str) -> Result<String> {
    let sp = &core.sp;
    match spotify::uri_kind(uri) {
        Some("track") => {
            // One lookup gives both the album to play in and the label.
            let t = sp.track(uri).await?;
            core.play_track(uri, t["album"]["uri"].as_str()).await?;
            Ok(track_label(&t))
        }
        Some("episode") => {
            core.play_track(uri, None).await?;
            Ok(uri.to_string())
        }
        Some(_) => {
            sp.play(Some(uri), None, None).await?;
            Ok(uri.to_string())
        }
        None => bail!("not a Spotify URI: {uri}"),
    }
}

// ---- follow-ups ----

const ORDINALS: &[&str] = &[
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "last",
];
/// Words a reference to an earlier reply can be made of. An argument made only of these
/// ("it", "the third one", "number 3", "that again", "the other one") points back; one with any
/// other word ("them changes") is a title.
const REFERENCE_WORDS: &[&str] = &[
    "it", "that", "those", "them", "these", "this", "the", "other", "one", "ones", "same", "again", "instead",
    "song", "songs", "track", "tracks", "album", "albums", "number", "no", "on", "list", "from", "of", "please",
];

/// "this song", "it", "the current track": what's playing, not a title to search for.
pub fn is_current(a: &str) -> bool {
    let words: Vec<&str> = a.split_whitespace().collect();
    !words.is_empty() && words.iter().all(|w| ["this", "it", "that", "current", "song", "track", "one", "the", "playing", "now"].contains(w))
}

/// What follows `play liked` still means all Liked Songs ("songs"), not some of them.
pub fn is_all_liked(q: &str) -> bool {
    norm(q).split(' ').all(|w| ["", "songs", "song", "tracks", "music", "all", "my", "of", "them", "please"].contains(&w))
}

/// `play <q>` / `queue <q>` / `like <q>` refers back to the agent's last reply.
pub fn is_reference(q: &str) -> bool {
    let words: Vec<String> = q.split_whitespace().map(|w| w.to_lowercase().trim_matches(|c: char| ",.!?".contains(c)).to_string()).collect();
    let ordinal = |w: &str| {
        ORDINALS.contains(&w)
            || w.strip_prefix('#').is_some_and(|n| n.parse::<u32>().is_ok())
            || w.parse::<u32>().is_ok_and(|n| n <= 50)
            || ["st", "nd", "rd", "th"].iter().any(|s| w.strip_suffix(s).is_some_and(|n| n.parse::<u32>().is_ok()))
    };
    let pointer = |w: &str| ordinal(w) || ["it", "that", "those", "them", "these", "other", "same", "again", "instead"].contains(&w);
    !words.is_empty() && words.iter().all(|w| ordinal(w) || REFERENCE_WORDS.contains(&w.as_str())) && words.iter().any(|w| pointer(w))
}

// ---- matching ----

/// Lower case, punctuation dropped: `DAMN.` → `damn`, `m.A.A.d` → `maad`.
fn norm(s: &str) -> String {
    let t: String = s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every query word starts a word of `hay`.
fn all_words(hay: &str, q: &str) -> bool {
    let words: Vec<&str> = hay.split(' ').collect();
    !q.is_empty() && q.split(' ').all(|w| words.iter().any(|h| h.starts_with(w)))
}

/// The search result `play <q>` should play without asking the agent: a name that is exactly
/// what was typed (your own playlists first, then Spotify's top artist, album or track, in
/// that order), else a track or album whose name and artist contain every typed word.
/// `res` is a search response; `mine` the user's playlists (slim). Returns (item, kind).
pub fn best_match(res: &Value, mine: &[Value], q: &str, tracks_only: bool) -> Option<(Value, &'static str)> {
    let q = norm(q);
    if q.is_empty() {
        return None;
    }
    let items = |key: &str| res[key]["items"].as_array().cloned().unwrap_or_default().into_iter().filter(|v| v.is_object());
    let name = |v: &Value| norm(v["name"].as_str().unwrap_or(""));
    let with_artists = |v: &Value| {
        let a: Vec<&str> = v["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        norm(&format!("{} {}", v["name"].as_str().unwrap_or(""), a.join(" ")))
    };
    let order: &[(&str, &'static str)] =
        if tracks_only { &[("tracks", "track")] } else { &[("artists", "artist"), ("albums", "album"), ("tracks", "track")] };
    if !tracks_only && let Some(p) = mine.iter().find(|p| name(p) == q) {
        return Some((p.clone(), "playlist"));
    }
    // Only Spotify's top result of each type: "humble" has a lesser-known album called
    // Humble, but its top album is DAMN., and its top track HUMBLE. is the exact match.
    for (key, kind) in order {
        if let Some(v) = items(key).take(1).find(|v| name(v) == q) {
            return Some((v, kind));
        }
    }
    let loose: &[(&str, &'static str)] = if tracks_only { &[("tracks", "track")] } else { &[("tracks", "track"), ("albums", "album")] };
    for (key, kind) in loose {
        if let Some(v) = items(key).take(5).find(|v| all_words(&with_artists(v), &q)) {
            return Some((v, kind));
        }
    }
    None
}

fn artist_names(v: &Value) -> String {
    let a: Vec<&str> = v["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
    norm(&a.join(" "))
}

/// The album `play album <q>` means, from an album search, or None when it isn't clear.
/// `q` is the album's name, optionally with its artist before or after it ("damn kendrick",
/// "kendrick damn", "damn by kendrick lamar"). Exact names first, in Spotify's order; among
/// them, one by the artist the user named.
pub fn choose_album(res: &Value, q: &str) -> Option<Value> {
    let q = norm(q);
    if q.is_empty() {
        return None;
    }
    let albums: Vec<Value> = res["albums"]["items"].as_array().into_iter().flatten().filter(|v| v.is_object()).cloned().collect();
    let name = |v: &Value| norm(v["name"].as_str().unwrap_or(""));
    // The words that aren't the album's name must all name its artist.
    let by_artist = |v: &Value| {
        let n = name(v);
        let rest = if let Some(r) = q.strip_prefix(&n) {
            r
        } else if let Some(r) = q.strip_suffix(&n) {
            r
        } else {
            return false;
        };
        let rest = rest.trim();
        let rest = rest.strip_prefix("by ").unwrap_or(rest).trim();
        !rest.is_empty() && all_words(&artist_names(v), rest)
    };
    albums
        .iter()
        .find(|v| by_artist(v))
        .or_else(|| albums.iter().find(|v| name(v) == q))
        .cloned()
}

/// The artist `play artist <q>` means: Spotify's top artist results whose name is exactly
/// what was typed. None when it isn't clear.
pub fn choose_artist(res: &Value, q: &str) -> Option<Value> {
    let q = norm(q);
    res["artists"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .take(5)
        .find(|v| !q.is_empty() && norm(v["name"].as_str().unwrap_or("")) == q)
        .cloned()
}

/// "HUMBLE. — Kendrick Lamar", "Kid Cudi", "DAMN. — Kendrick Lamar".
pub fn match_label(v: &Value) -> String {
    if v["artists"].is_array() { track_label(v) } else { v["name"].as_str().unwrap_or("?").to_string() }
}

/// Higher is better. None = no match.
pub fn score(name: &str, q: &str) -> Option<u32> {
    let n = name.to_lowercase();
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return Some(1);
    }
    if n == q {
        return Some(100);
    }
    if n.starts_with(&q) {
        return Some(80);
    }
    if n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
        return Some(60);
    }
    if n.contains(&q) {
        return Some(40);
    }
    // subsequence
    let mut it = n.chars();
    q.chars().all(|c| it.any(|x| x == c)).then_some(10)
}

/// Picks one item by URI or name. Ties at the top score are ambiguous.
pub fn pick(items: &[Value], q: &str) -> Resolved {
    if let Some(uri) = to_uri(q) {
        return match items.iter().find(|i| i["uri"] == uri.as_str()) {
            Some(i) => Resolved::One(i.clone()),
            None => Resolved::One(json!({"uri": uri, "name": uri})),
        };
    }
    let mut scored: Vec<(u32, &Value)> = items
        .iter()
        .filter_map(|i| score(i["name"].as_str().unwrap_or(""), q).filter(|s| *s >= 40).map(|s| (s, i)))
        .collect();
    scored.sort_by_key(|x| std::cmp::Reverse(x.0));
    match scored.as_slice() {
        [] => Resolved::None,
        [(_, one)] => Resolved::One((*one).clone()),
        [(a, one), (b, _), ..] if a > b => Resolved::One((*one).clone()),
        many => Resolved::Many(
            many.iter()
                .take_while(|(s, _)| *s == many[0].0)
                .map(|(_, v)| v["name"].as_str().unwrap_or("?").to_string())
                .collect(),
        ),
    }
}

// ---- completion ----

#[derive(Debug, Serialize, Clone)]
pub struct Completion {
    /// What to show.
    pub label: String,
    /// Secondary text (artist, kind, description).
    pub detail: String,
    /// verb | track | album | artist | playlist | device | option | alias | agent | skill
    pub kind: &'static str,
    /// Full input text after accepting this completion.
    pub replace: String,
    /// True when `replace` is a complete command worth running straight away.
    pub run: bool,
    /// The verb's argument, for an editor in the front end (see PROTOCOL.md, Params).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<Value>,
}

pub async fn complete(core: &Core, input: &str) -> Result<Vec<Completion>> {
    let raw = input.trim_start();
    if raw.starts_with('?') {
        return Ok(vec![]);
    }
    let skills = crate::skills::all();
    // A skill's name is typed in full: its inputs, as a hint.
    if let Some((s, typed)) = crate::skills::matching(raw, skills.clone()) {
        let bare = typed.is_empty() && raw.trim_end() == raw && !s.params.is_empty();
        return Ok(vec![Completion {
            label: s.name.clone(),
            detail: if s.args.is_empty() { s.description.clone() } else { s.args.clone() },
            kind: "skill",
            replace: if bare { format!("{} ", raw.trim()) } else { raw.trim().to_string() },
            run: !bare, param: None
        }]);
    }
    // Skills whose name starts with what's typed come first; `/` lists them all.
    let folded = crate::skills::fold(raw);
    let mut lead: Vec<Completion> = if raw.starts_with('/') || !folded.trim().is_empty() {
        skills.into_iter().filter(|s| s.name.starts_with(folded.as_str())).map(skill_row).collect()
    } else {
        vec![]
    };
    let mut rest = complete_fixed(core, raw.trim_start_matches('/')).await?;
    if !lead.is_empty() {
        rest.retain(|c| c.kind != "agent");
    }
    // `play` typed in full stays first, so Return still runs it.
    let typed = folded.trim();
    if rest.first().is_some_and(|c| c.label == typed) {
        rest.append(&mut lead);
        return Ok(rest);
    }
    lead.append(&mut rest);
    Ok(lead)
}

fn skill_row(s: crate::skills::Skill) -> Completion {
    let takes = !s.params.is_empty();
    Completion {
        label: s.name.clone(),
        detail: if takes { s.args.clone() } else { s.description.clone() },
        kind: "skill",
        replace: if takes { format!("{} ", s.name) } else { s.name.clone() },
        run: !takes, param: None
    }
}

async fn complete_fixed(core: &Core, raw: &str) -> Result<Vec<Completion>> {
    let lower = raw.to_lowercase();
    let mut out = Vec::new();

    // Still typing the verb.
    let typing_verb = !lower.contains(' ')
        || VERBS.iter().any(|(v, _, _)| v.contains(' ') && v.starts_with(lower.as_str()) && lower.len() <= v.len());
    if typing_verb {
        let q = lower.trim_end();
        for (v, takes, d) in VERBS {
            if v.starts_with(q) {
                out.push(Completion {
                    label: v.to_string(),
                    detail: d.to_string(),
                    kind: "verb",
                    replace: if *takes { format!("{v} ") } else { v.to_string() },
                    run: !takes, param: None
                });
            }
        }
        {
            let cfg = core.cfg.read().await;
            for (a, exp) in &cfg.aliases {
                if a.starts_with(q) {
                    out.push(Completion { label: a.clone(), detail: exp.clone(), kind: "alias", replace: a.clone(), run: true , param: None});
                }
            }
        } // config lock released before the network calls below
        if !out.is_empty() || q.is_empty() {
            attach_params(core, &mut out).await;
            return Ok(out);
        }
    }

    let (verb, arg) = split_verb(raw);
    let arg_trim = arg.trim();
    match verb.as_str() {
        "play" | "queue" if arg_trim.chars().count() >= 2 && to_uri(arg_trim).is_none() => {
            let tracks_only = verb == "queue";
            if !tracks_only {
                for p in core.playlists().await.unwrap_or_default() {
                    if score(p["name"].as_str().unwrap_or(""), arg_trim).is_some_and(|s| s >= 60) {
                        out.push(item(&verb, &p, "playlist", "your playlist"));
                    }
                }
                out.truncate(3);
            }
            let types = if tracks_only { "track" } else { "track,artist,album,playlist" };
            let res = core.sp.search(arg_trim, types, if tracks_only { 8 } else { 4 }, 0).await?;
            for (key, kind) in [("tracks", "track"), ("artists", "artist"), ("albums", "album"), ("playlists", "playlist")] {
                for v in res[key]["items"].as_array().into_iter().flatten().filter(|v| v.is_object()) {
                    let detail = match kind {
                        "track" => slim_track(v)["artists"].as_str().unwrap_or("").to_string(),
                        "album" => format!("album · {}", spotify::slim_album(v)["artists"].as_str().unwrap_or("")),
                        "playlist" => format!("playlist · {}", v["owner"]["display_name"].as_str().unwrap_or("")),
                        _ => "artist".to_string(),
                    };
                    out.push(item(&verb, v, kind, &detail));
                }
            }
            // What Return would play goes first.
            let mine = if tracks_only { vec![] } else { core.playlists().await.unwrap_or_default() };
            if let Some((best, _)) = best_match(&res, &mine, arg_trim, tracks_only) {
                let target = format!("{verb} {}", best["uri"].as_str().unwrap_or(""));
                if let Some(i) = out.iter().position(|c| c.replace == target) {
                    let c = out.remove(i);
                    out.insert(0, c);
                }
            } else {
                // No clear match: Return asks the agent, as `run` would.
                out.insert(0, Completion {
                    label: raw.trim().to_string(),
                    detail: "ask".into(),
                    kind: "agent",
                    replace: format!("? {}", raw.trim()),
                    run: true, param: None
                });
            }
        }
        "playlist" | "add to" | "remove from" => {
            let mine_only = verb != "playlist";
            let me = core.me_id().await.unwrap_or_default();
            let mut ps: Vec<(u32, Value)> = core
                .playlists()
                .await?
                .into_iter()
                .filter(|p| !mine_only || p["owner_id"] == me.as_str() || p["collaborative"] == true)
                .filter_map(|p| score(p["name"].as_str().unwrap_or(""), arg_trim).map(|s| (s, p)))
                .collect();
            ps.sort_by_key(|x| std::cmp::Reverse(x.0));
            for (_, p) in ps.into_iter().take(12) {
                let n = p["tracks"].as_u64().map(|n| format!("{n} tracks")).unwrap_or_default();
                out.push(item(&verb, &p, "playlist", &n));
            }
        }
        "device" => {
            for d in core.sp.devices().await? {
                let name = d["name"].as_str().unwrap_or("?");
                if score(name, arg_trim).is_some() {
                    out.push(Completion {
                        label: name.into(),
                        detail: d["type"].as_str().unwrap_or("").into(),
                        kind: "device",
                        replace: format!("device {name}"),
                        run: true, param: None
                    });
                }
            }
        }
        "shuffle" | "repeat" | "vol" | "volume" => {
            let opts: &[&str] = match verb.as_str() {
                "shuffle" => &["on", "off"],
                "repeat" => &["off", "context", "track"],
                _ => &["+", "-", "0", "25", "50", "75", "100"],
            };
            for o in opts.iter().filter(|o| o.starts_with(arg_trim)) {
                out.push(Completion { label: o.to_string(), detail: String::new(), kind: "option", replace: format!("{verb} {o}"), run: true , param: None});
            }
        }
        _ => {}
    }
    if out.is_empty() && !raw.trim().is_empty() && parse(raw).is_none() {
        out.push(Completion {
            label: raw.trim().to_string(),
            detail: "ask".into(),
            kind: "agent",
            replace: format!("? {}", raw.trim()),
            run: true, param: None
        });
    }
    Ok(out)
}

/// Verbs whose argument the front end can edit in place.
const PARAM_VERBS: &[&str] = &["vol", "seek", "shuffle", "repeat", "device"];

/// Fills `param` on verb rows for `vol`, `seek`, `shuffle`, `repeat` and `device`, from the
/// player's current state. One Spotify call, and only when such a row is there.
async fn attach_params(core: &Core, out: &mut [Completion]) {
    if !out.iter().any(|c| c.kind == "verb" && PARAM_VERBS.contains(&c.label.as_str())) {
        return;
    }
    let want_devices = out.iter().any(|c| c.label == "device");
    let (st, devices) = tokio::join!(core.sp.state(), async {
        if want_devices { core.sp.devices().await.unwrap_or_default() } else { vec![] }
    });
    let st = st.ok().flatten().unwrap_or(Value::Null);
    for c in out.iter_mut().filter(|c| c.kind == "verb") {
        c.param = param_for(&c.label, &st, &devices);
    }
}

/// The `param` for a verb, given the raw player state and device list. Pure, for tests.
pub fn param_for(verb: &str, st: &Value, devices: &[Value]) -> Option<Value> {
    let choice = |title: &str, opts: &[(&str, &str)], current: Option<usize>| {
        let options: Vec<Value> = opts.iter().map(|(l, c)| json!({"label": l, "command": c})).collect();
        Some(json!({"type": "choice", "title": title, "options": options, "current": current}))
    };
    match verb {
        "vol" => {
            let v = st["device"]["volume_percent"].as_i64();
            if st.is_object() && v.is_none() {
                return None; // this device has no volume control
            }
            Some(json!({"type": "range", "title": "Volume", "min": 0, "max": 100, "step": 1,
                "value": v.unwrap_or(50), "command": "vol {}", "live": true}))
        }
        "seek" => {
            let d = st["item"]["duration_ms"].as_i64()? / 1000;
            let p = st["progress_ms"].as_i64().unwrap_or(0) / 1000;
            Some(json!({"type": "range", "title": "Seek", "min": 0, "max": d, "step": 1, "value": p,
                "format": "time", "command": "seek {}", "live": false}))
        }
        "shuffle" => {
            let cur = st["shuffle_state"].as_bool().map(|on| if on { 0 } else { 1 });
            choice("Shuffle", &[("On", "shuffle on"), ("Off", "shuffle off")], cur)
        }
        "repeat" => {
            let cur = match st["repeat_state"].as_str() {
                Some("off") => Some(0),
                Some("context") => Some(1),
                Some("track") => Some(2),
                _ => None,
            };
            choice("Repeat", &[("Off", "repeat off"), ("Album or playlist", "repeat context"), ("Track", "repeat track")], cur)
        }
        "device" => {
            if devices.is_empty() {
                return None;
            }
            let opts: Vec<(String, String)> = devices
                .iter()
                .filter_map(|d| d["name"].as_str())
                .map(|n| (n.to_string(), format!("device {n}")))
                .collect();
            let cur = devices.iter().position(|d| d["is_active"] == true);
            let borrowed: Vec<(&str, &str)> = opts.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            choice("Device", &borrowed, cur)
        }
        _ => None,
    }
}

fn item(verb: &str, v: &Value, kind: &'static str, detail: &str) -> Completion {
    Completion {
        label: v["name"].as_str().unwrap_or("?").to_string(),
        detail: detail.to_string(),
        kind,
        replace: format!("{verb} {}", v["uri"].as_str().unwrap_or("")),
        run: true, param: None
    }
}

/// Splits off a one- or two-word verb ("add to", "remove from").
fn split_verb(raw: &str) -> (String, &str) {
    let lower = raw.to_lowercase();
    for two in ["add to ", "remove from "] {
        if lower.starts_with(two) {
            return (two.trim_end().to_string(), &raw[two.len()..]);
        }
    }
    match raw.split_once(char::is_whitespace) {
        Some((v, rest)) => (v.to_lowercase(), rest),
        None => (lower, ""),
    }
}

pub fn needs_resolution(cmd: &Cmd) -> Option<&str> {
    match cmd {
        Cmd::Playlist(a) | Cmd::AddTo(a) | Cmd::RemoveFrom(a) | Cmd::Device(a) => Some(a),
        _ => None,
    }
}

pub fn is_uri_arg(a: &str) -> bool {
    is_uri(a) || to_uri(a).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_numbers_are_refused_not_overflowed() {
        assert!(parse_adj("+9223372036854775807", true).is_none());
        assert!(parse_adj("99999999999999999:00", true).is_none());
        assert!(matches!(parse_adj("+5", false), Some(Adj::Rel(5))));
    }

    #[test]
    fn parse_survives_case_changes_in_length() {
        // Lowercasing changes these strings' byte lengths; slicing by the lowercase verb panicked.
        for input in ["ẞ x", "K é", "İ play", "PLAY Humble"] {
            let _ = parse(input);
        }
        assert!(matches!(parse("PLAY Humble"), Some(Cmd::PlaySearch(q)) if q == "Humble"));
    }
    use std::collections::BTreeMap;

    #[test]
    fn grammar() {
        assert_eq!(parse("next"), Some(Cmd::Next));
        assert_eq!(parse("  Play "), Some(Cmd::Resume));
        assert_eq!(parse("vol 40"), Some(Cmd::Volume(Adj::Abs(40))));
        assert_eq!(parse("vol +"), Some(Cmd::Volume(Adj::Step(1))));
        assert_eq!(parse("vol -"), Some(Cmd::Volume(Adj::Step(-1))));
        assert_eq!(parse("vol -10"), Some(Cmd::Volume(Adj::Rel(-10))));
        assert_eq!(parse("seek 1:30"), Some(Cmd::Seek(Adj::Abs(90))));
        assert_eq!(parse("seek +15"), Some(Cmd::Seek(Adj::Rel(15))));
        assert_eq!(parse("shuffle off"), Some(Cmd::Shuffle(Some(false))));
        assert_eq!(parse("repeat one"), Some(Cmd::Repeat(Some("track"))));
        assert_eq!(parse("play spotify:album:x"), Some(Cmd::PlayUri("spotify:album:x".into())));
        assert_eq!(parse("like"), Some(Cmd::Like));
        assert_eq!(parse("like HUMBLE kendrick"), Some(Cmd::LikeSearch("HUMBLE kendrick".into())));
        for current in ["like this song", "like it", "like this", "Like the current track", "heart this one"] {
            assert_eq!(parse(current), Some(Cmd::Like), "{current}");
        }
        assert_eq!(
            parse("play https://open.spotify.com/track/abc?si=1"),
            Some(Cmd::PlayUri("spotify:track:abc".into()))
        );
        assert_eq!(parse("queue spotify:track:t"), Some(Cmd::Queue("spotify:track:t".into())));
        assert_eq!(parse("queue spotify:album:t"), None);
        assert_eq!(parse("add to Gym Mix"), Some(Cmd::AddTo("Gym Mix".into())));
        assert_eq!(parse("remove from Gym"), Some(Cmd::RemoveFrom("Gym".into())));
        assert_eq!(parse("? make me a playlist"), Some(Cmd::Ask("make me a playlist".into())));
        assert_eq!(parse("ask what is this"), Some(Cmd::Ask("what is this".into())));
    }

    #[test]
    fn free_text_is_not_a_command() {
        assert_eq!(parse("play my top song of last year"), Some(Cmd::PlaySearch("my top song of last year".into())));
        assert_eq!(parse("find kendrick's discography"), None);
        assert_eq!(parse("vol loud"), None);
        assert_eq!(parse("vol"), Some(Cmd::Show("volume")));
        assert_eq!(parse("queue"), Some(Cmd::Needs("queue", "a song")));
        assert_eq!(parse("add"), Some(Cmd::Needs("add to / remove from", "a playlist")));
    }

    #[test]
    fn aliases() {
        let mut a = BTreeMap::new();
        a.insert("gym".to_string(), "playlist spotify:playlist:g".to_string());
        a.insert("loud".to_string(), "vol".to_string());
        assert_eq!(expand_alias("gym", &a), "playlist spotify:playlist:g");
        assert_eq!(expand_alias("Loud 90", &a), "vol 90");
        assert_eq!(expand_alias("next", &a), "next");
    }

    #[test]
    fn scoring_and_pick() {
        assert!(score("Gym Mix", "gym").unwrap() > score("Big Gym", "gym").unwrap());
        assert_eq!(score("Chill", "xyz"), None);
        let items = vec![
            json!({"name": "Gym", "uri": "spotify:playlist:1"}),
            json!({"name": "Gym Mix", "uri": "spotify:playlist:2"}),
            json!({"name": "Late Night", "uri": "spotify:playlist:3"}),
            json!({"name": "Night Drive", "uri": "spotify:playlist:4"}),
            json!({"name": "Night Run", "uri": "spotify:playlist:5"}),
        ];
        assert!(matches!(pick(&items, "gym"), Resolved::One(v) if v["uri"] == "spotify:playlist:1"));
        assert!(matches!(pick(&items, "late"), Resolved::One(v) if v["uri"] == "spotify:playlist:3"));
        assert!(matches!(pick(&items, "drive"), Resolved::One(v) if v["uri"] == "spotify:playlist:4"));
        assert!(matches!(pick(&items, "night"), Resolved::Many(v) if v.len() == 2));
        assert!(matches!(pick(&items, "zzz"), Resolved::None));
        assert!(matches!(pick(&items, "spotify:playlist:9"), Resolved::One(v) if v["uri"] == "spotify:playlist:9"));
    }

    #[test]
    fn best_matches() {
        let res = json!({
            "artists": {"items": [{"name": "Kid Cudi", "uri": "a1"}, {"name": "Kid Cudi Tribute", "uri": "a2"}]},
            "albums": {"items": [{"name": "DAMN.", "uri": "al1", "artists": [{"name": "Kendrick Lamar"}]}]},
            "tracks": {"items": [
                {"name": "Pursuit of Happiness", "uri": "t1", "artists": [{"name": "Kid Cudi"}]},
                {"name": "HUMBLE.", "uri": "t2", "artists": [{"name": "Kendrick Lamar"}]}
            ]},
            "playlists": {"items": []}
        });
        let mine = vec![json!({"name": "Gym", "uri": "p1"})];
        let other = json!({"albums": {"items": [{"name": "Ok", "uri": "x"}, {"name": "Humble", "uri": "al2", "artists": []}]},
            "tracks": {"items": [{"name": "HUMBLE.", "uri": "t2", "artists": [{"name": "Kendrick Lamar"}]}]}});
        assert_eq!(best_match(&other, &[], "humble", false).map(|(v, _)| v["uri"].clone()), Some(json!("t2")));
        let uri = |q: &str, t: bool| best_match(&res, &mine, q, t).map(|(v, k)| format!("{k} {}", v["uri"].as_str().unwrap()));
        assert_eq!(uri("kid cudi", false).as_deref(), Some("artist a1"));
        assert_eq!(uri("Damn", false).as_deref(), Some("album al1"));
        assert_eq!(uri("humble kendrick", false).as_deref(), Some("track t2"));
        assert_eq!(uri("pursuit cudi", true).as_deref(), Some("track t1"));
        assert_eq!(uri("gym", false).as_deref(), Some("playlist p1"));
        assert_eq!(uri("my top song of last year", false), None);
    }

    #[test]
    fn references() {
        for q in ["it", "the third one", "number 3", "#3", "3rd", "that again", "the other one", "those", "them instead", "the last one", "track 7 from that list"] {
            assert!(is_reference(q), "{q}");
        }
        for q in ["them changes", "the third man", "humble", "one", "this is america", "kid cudi", "", "the song"] {
            assert!(!is_reference(q), "{q}");
        }
    }

    #[test]
    fn all_liked_songs_or_some() {
        for q in ["", "songs", "Songs please"] {
            assert!(is_all_liked(q), "{q}");
        }
        for q in ["songs by drake", "songs from 2019"] {
            assert!(!is_all_liked(q), "{q}");
        }
    }

    #[test]
    fn album_choice() {
        let a = |name: &str, artist: &str| json!({"name": name, "uri": format!("spotify:album:{name}{artist}"), "artists": [{"name": artist}]});
        let res = json!({"albums": {"items": [a("Humble", "SAINt JHN"), a("DAMN.", "Kendrick Lamar"), a("DAMN. COLLECTORS EDITION.", "Kendrick Lamar")]}});
        let pick = |q: &str| choose_album(&res, q).map(|v| v["uri"].as_str().unwrap().to_string());
        assert_eq!(pick("damn").as_deref(), Some("spotify:album:DAMN.Kendrick Lamar"));
        assert_eq!(pick("damn kendrick").as_deref(), Some("spotify:album:DAMN.Kendrick Lamar"));
        assert_eq!(pick("kendrick lamar damn").as_deref(), Some("spotify:album:DAMN.Kendrick Lamar"));
        assert_eq!(pick("damn by kendrick").as_deref(), Some("spotify:album:DAMN.Kendrick Lamar"));
        assert_eq!(pick("damn drake"), None);
        assert_eq!(pick("the deluxe one"), None);
        assert_eq!(pick(""), None);
        let two = json!({"albums": {"items": [a("Greatest Hits", "Queen"), a("Greatest Hits", "2Pac")]}});
        assert_eq!(choose_album(&two, "greatest hits 2pac").unwrap()["artists"][0]["name"], "2Pac");
        assert_eq!(choose_album(&two, "greatest hits").unwrap()["artists"][0]["name"], "Queen");
    }

    #[test]
    fn artist_choice() {
        let res = json!({"artists": {"items": [{"name": "Kid Cudi", "uri": "spotify:artist:k"}, {"name": "KidCudi", "uri": "x"}]}});
        assert_eq!(choose_artist(&res, "kid cudi").unwrap()["uri"], "spotify:artist:k");
        assert!(choose_artist(&res, "cudi").is_none());
    }

    #[test]
    fn params() {
        let st = json!({"device": {"volume_percent": 40}, "progress_ms": 61_000, "item": {"duration_ms": 180_000},
            "shuffle_state": true, "repeat_state": "track"});
        let v = param_for("vol", &st, &[]).unwrap();
        assert_eq!((v["type"].as_str(), v["value"].as_i64(), v["live"].as_bool()), (Some("range"), Some(40), Some(true)));
        let s = param_for("seek", &st, &[]).unwrap();
        assert_eq!((s["max"].as_i64(), s["value"].as_i64()), (Some(180), Some(61)));
        assert_eq!(param_for("shuffle", &st, &[]).unwrap()["current"], 0);
        assert_eq!(param_for("repeat", &st, &[]).unwrap()["options"][2]["command"], "repeat track");
        let d = vec![json!({"name": "hum", "is_active": false}), json!({"name": "iPhone", "is_active": true})];
        assert_eq!(param_for("device", &st, &d).unwrap()["current"], 1);
        assert!(param_for("seek", &Value::Null, &[]).is_none());
        assert!(param_for("vol", &json!({"device": {}}), &[]).is_none());
    }

    #[test]
    fn verbs() {
        assert_eq!(split_verb("add to gym"), ("add to".to_string(), "gym"));
        assert_eq!(split_verb("play hum"), ("play".to_string(), "hum"));
    }
}

