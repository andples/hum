//! Spotify Web API client: only the endpoints hum uses, written against the
//! Development Mode rules from February 2026 (see DESIGN.md).

use anyhow::{Result, anyhow, bail};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::time::Duration;

use crate::auth::Auth;

const API: &str = "https://api.spotify.com/v1";

pub struct Spotify {
    http: reqwest::Client,
    pub auth: Auth,
    base: String,
    /// Substring of the device name to wake when nothing is active.
    pub preferred_device: std::sync::RwLock<String>,
    /// New playback (a context or tracks) starts on the preferred device, taking it over from
    /// whatever is active (`spotify.take_over`).
    pub take_over: std::sync::atomic::AtomicBool,
    /// Shell command that restarts the preferred device's player when it isn't listed
    /// (`spotify.player_restart`). Empty: never restart.
    pub player_restart: std::sync::RwLock<String>,
    /// When playback was last moved to a device on request (`device <x>`, the agent's
    /// transfer). New playback stays there for `EXPLICIT_DEVICE` instead of being taken over.
    explicit_transfer: std::sync::Mutex<Option<std::time::Instant>>,
    /// Player state and devices, briefly: a command right after a poll or a completion reuses
    /// them. Every player command clears both.
    state_cache: std::sync::Mutex<Option<(std::time::Instant, Option<Value>)>>,
    devices_cache: std::sync::Mutex<Option<(std::time::Instant, Vec<Value>)>>,
    /// Spotify reports a change a second or two late: no caching until then, so `next` then
    /// `like` never reuses the old track.
    settle_until: std::sync::Mutex<Option<std::time::Instant>>,
    /// Requests sent since start (`ping` reports it). `HUM_DEBUG_SPOTIFY=1` logs each one with
    /// method, path, status and milliseconds.
    pub requests: std::sync::atomic::AtomicU64,
    debug: bool,
}

/// How long a fetched player state is reused.
const STATE_TTL: Duration = Duration::from_millis(1500);
const DEVICES_TTL: Duration = Duration::from_secs(3);
/// After a player command, state is read fresh for this long.
const SETTLE: Duration = Duration::from_secs(3);
/// After a requested transfer, new playback stays on that device this long.
const EXPLICIT_DEVICE: Duration = Duration::from_secs(120);
/// How long to wait for a restarted player to show up in the device list.
const PLAYER_START: Duration = Duration::from_secs(12);

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub reason: String,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Spotify {}: {}", self.status, self.message)
    }
}
impl std::error::Error for ApiError {}

pub fn is_no_device(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>()
        .is_some_and(|a| a.status == 404 && (a.reason == "NO_ACTIVE_DEVICE" || a.message.contains("device")))
}

/// The player refused the command. spotifyd (librespot 0.8) refuses every `uris` list this way,
/// even one track, while contexts (album, playlist) play.
pub fn is_restricted(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 403 && a.message.contains("Restriction violated"))
}

/// The thing asked for doesn't exist (any more) or isn't the user's to change.
pub fn is_gone(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 404 || a.status == 403)
}

/// Spotify refused the request itself (a bad offset, an album that can't play).
pub fn is_bad_request(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 400)
}

pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 404)
}

type Query<'a> = &'a [(&'a str, String)];

impl Spotify {
    pub fn new(http: reqwest::Client, auth: Auth, preferred_device: String) -> Self {
        let base = std::env::var("HUM_SPOTIFY_API").unwrap_or_else(|_| API.to_string());
        Self {
            http,
            auth,
            base,
            preferred_device: std::sync::RwLock::new(preferred_device),
            take_over: std::sync::atomic::AtomicBool::new(false),
            player_restart: std::sync::RwLock::new(String::new()),
            explicit_transfer: std::sync::Mutex::new(None),
            state_cache: std::sync::Mutex::new(None),
            devices_cache: std::sync::Mutex::new(None),
            settle_until: std::sync::Mutex::new(None),
            requests: Default::default(),
            debug: std::env::var_os("HUM_DEBUG_SPOTIFY").is_some(),
        }
    }

    pub fn configure(&self, c: &crate::config::SpotifyConfig) {
        *self.preferred_device.write().unwrap() = c.device.clone();
        *self.player_restart.write().unwrap() = c.player_restart.clone();
        self.auth.set_client_id(&c.client_id);
        self.take_over.store(c.take_over, std::sync::atomic::Ordering::Relaxed);
    }

    /// Forget the cached player state and devices (after anything that changes them).
    pub fn player_changed(&self) {
        *self.state_cache.lock().unwrap() = None;
        *self.devices_cache.lock().unwrap() = None;
        *self.settle_until.lock().unwrap() = Some(std::time::Instant::now() + SETTLE);
    }

    /// One request. Retries once on 401 (refresh), once on 429 (Retry-After ≤ 10 s) and once on 5xx
    /// (not POST).
    pub async fn req(&self, method: Method, path: &str, query: Query<'_>, body: Option<Value>) -> Result<Option<Value>> {
        // Paths carry ids from the model and MCP clients: no `..` (or `%2e%2e`), `?` or `#` smuggled in, and
        // `next` links must stay on the API (they get the bearer token).
        let url = if path.starts_with("http") {
            if !path.strip_prefix(&self.base).is_some_and(|rest| rest.starts_with(['/', '?'])) {
                bail!("refusing a link outside the Spotify API: {path}");
            }
            path.to_string()
        } else {
            if path.contains("..") || path.contains(['?', '#', '%', '\\']) {
                bail!("bad Spotify path: {path}");
            }
            format!("{}{}", self.base, path)
        };
        let mut force = false;
        let mut waited = false;
        let mut retried_5xx = false;
        loop {
            let token = self.auth.access_token(force).await?;
            let mut rb = self.http.request(method.clone(), &url).bearer_auth(&token).query(query);
            rb = match &body {
                Some(b) => rb.json(b),
                // Spotify wants Content-Length on body-less PUT/POST.
                None if method == Method::PUT || method == Method::POST => rb.header("content-length", "0"),
                None => rb,
            };
            let started = std::time::Instant::now();
            self.requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let resp = rb.send().await?;
            let status = resp.status();
            if self.debug {
                let p = url.strip_prefix(&self.base).unwrap_or(&url);
                eprintln!("spotify {method} {} {} {}ms", p.split('?').next().unwrap_or(p), status.as_u16(), started.elapsed().as_millis());
            }
            if status == StatusCode::UNAUTHORIZED && !force {
                force = true;
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS && !waited {
                let secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(1);
                if secs > 10 {
                    bail!("Spotify rate limit: retry in {secs}s");
                }
                tokio::time::sleep(Duration::from_secs(secs)).await;
                waited = true;
                continue;
            }
            // Spotify's gateway has brief outages ("503 no healthy upstream"). Retry once, except
            // POST: appending twice would add tracks twice.
            if status.is_server_error() && !retried_5xx && method != Method::POST {
                retried_5xx = true;
                tokio::time::sleep(Duration::from_millis(400)).await;
                continue;
            }
            let text = resp.text().await?;
            if !status.is_success() {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let err = &v["error"];
                return Err(ApiError {
                    status: status.as_u16(),
                    reason: err["reason"].as_str().unwrap_or_default().to_string(),
                    message: err["message"]
                        .as_str()
                        .or(err.as_str())
                        .unwrap_or(if text.is_empty() { status.canonical_reason().unwrap_or("error") } else { &text })
                        .to_string(),
                }
                .into());
            }
            if text.trim().is_empty() {
                return Ok(None);
            }
            // Some player endpoints answer 200 with a non-JSON body (a snapshot id string).
            return Ok(Some(serde_json::from_str(&text).unwrap_or(Value::String(text))));
        }
    }

    async fn get(&self, path: &str, query: Query<'_>) -> Result<Value> {
        Ok(self.req(Method::GET, path, query, None).await?.unwrap_or(Value::Null))
    }

    /// Follows `next` links until `max` items or the end.
    async fn paged(&self, path: &str, query: Query<'_>, max: usize) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut page = self.get(path, query).await?;
        loop {
            // Search responses nest the paging object one level down; callers pass that path.
            let items = page["items"].as_array().cloned().unwrap_or_default();
            out.extend(items);
            if out.len() >= max {
                out.truncate(max);
                break;
            }
            match page["next"].as_str() {
                Some(next) => page = self.get(next, &[]).await?,
                None => break,
            }
        }
        Ok(out)
    }

    // ---- player ----

    /// Runs a player call; on "no active device" transfers to the preferred device and retries.
    async fn player(&self, method: Method, path: &str, query: Query<'_>, body: Option<Value>) -> Result<()> {
        self.player_changed();
        match self.req(method.clone(), path, query, body.clone()).await {
            Ok(_) => Ok(()),
            Err(e) if is_no_device(&e) => {
                let id = self.wake_device().await?;
                let mut q: Vec<(&str, String)> = query.to_vec();
                if !q.iter().any(|(k, _)| *k == "device_id") {
                    q.push(("device_id", id));
                }
                self.req(method, path, &q, body).await.map(|_| ())
            }
            Err(e) => Err(e),
        }
    }

    /// Transfers playback (paused) to the preferred device, or the only device. Returns its id.
    pub async fn wake_device(&self) -> Result<String> {
        self.player_changed();
        let mut devices = self.devices().await?;
        let want = self.preferred_device.read().unwrap().to_lowercase();
        // The preferred player may have dropped off the list (spotifyd after sleep): restart it.
        if !want.is_empty()
            && !devices.iter().any(|d| d["name"].as_str().unwrap_or("").to_lowercase().contains(&want))
            && let Ok(Some(d)) = self.restart_player().await
        {
            devices.push(d);
        }
        let pick = devices
            .iter()
            .find(|d| !want.is_empty() && d["name"].as_str().unwrap_or("").to_lowercase().contains(&want))
            .or_else(|| if devices.len() == 1 { devices.first() } else { None })
            .ok_or_else(|| {
                if devices.is_empty() {
                    anyhow!("no Spotify devices online; start hum's player (spotifyd) or open Spotify somewhere")
                } else {
                    let names: Vec<&str> = devices.iter().filter_map(|d| d["name"].as_str()).collect();
                    anyhow!("nothing is playing; pick a device with `device <name>` ({})", names.join(", "))
                }
            })?;
        let id = pick["id"].as_str().ok_or_else(|| anyhow!("device has no id"))?.to_string();
        self.move_to(&id, false).await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(id)
    }

    /// The preferred device, if it's listed. Fresh when `fresh` (devices change under us).
    async fn preferred(&self, fresh: bool) -> Result<Option<Value>> {
        let want = self.preferred_device.read().unwrap().to_lowercase();
        if want.is_empty() {
            return Ok(None);
        }
        if fresh {
            *self.devices_cache.lock().unwrap() = None;
        }
        Ok(self.devices().await?.into_iter().find(|d| d["name"].as_str().unwrap_or("").to_lowercase().contains(&want)))
    }

    /// Runs `spotify.player_restart` and waits for the preferred device to be listed.
    /// spotifyd can lose its Spotify session (after sleep or a network change) and stay running
    /// without being a device; a restart brings it back.
    pub async fn restart_player(&self) -> Result<Option<Value>> {
        let cmd = self.player_restart.read().unwrap().clone();
        if cmd.trim().is_empty() {
            return Ok(None);
        }
        let run = tokio::process::Command::new("sh").arg("-c").arg(&cmd).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
        match tokio::time::timeout(Duration::from_secs(15), run).await {
            Ok(Ok(o)) if o.status.success() => {}
            Ok(Ok(o)) => bail!("spotify.player_restart failed: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Ok(Err(e)) => bail!("spotify.player_restart: {e}"),
            Err(_) => bail!("spotify.player_restart took more than 15 s"),
        }
        let until = std::time::Instant::now() + PLAYER_START;
        while std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Some(d) = self.preferred(true).await? {
                return Ok(Some(d));
            }
        }
        Ok(None)
    }

    /// The device new playback should go to, when that isn't the active one: the preferred
    /// device (restarting its player if it has dropped off the list). None: play where it is.
    async fn take_over_target(&self) -> Option<String> {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.take_over.load(Relaxed) {
            return None;
        }
        if self.explicit_transfer.lock().unwrap().is_some_and(|t| t.elapsed() < EXPLICIT_DEVICE) {
            return None;
        }
        let dev = match self.preferred(false).await {
            Ok(Some(d)) => Some(d),
            Ok(None) => match self.restart_player().await {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("take over: {e:#}");
                    None
                }
            },
            Err(_) => None,
        }?;
        if dev["is_active"] == true {
            return None;
        }
        dev["id"].as_str().map(str::to_string)
    }

    /// Player state, reused for `STATE_TTL`.
    pub async fn state(&self) -> Result<Option<Value>> {
        let settling = self.settle_until.lock().unwrap().is_some_and(|t| std::time::Instant::now() < t);
        if !settling
            && let Some((at, v)) = self.state_cache.lock().unwrap().clone()
            && at.elapsed() < STATE_TTL
        {
            return Ok(v);
        }
        let v = self.req(Method::GET, "/me/player", &[("additional_types", "track,episode".into())], None).await?;
        if !settling {
            *self.state_cache.lock().unwrap() = Some((std::time::Instant::now(), v.clone()));
        }
        Ok(v)
    }

    /// Devices, reused for `DEVICES_TTL`.
    pub async fn devices(&self) -> Result<Vec<Value>> {
        if let Some((at, v)) = self.devices_cache.lock().unwrap().clone()
            && at.elapsed() < DEVICES_TTL
        {
            return Ok(v);
        }
        let v = self.get("/me/player/devices", &[]).await?["devices"].as_array().cloned().unwrap_or_default();
        *self.devices_cache.lock().unwrap() = Some((std::time::Instant::now(), v.clone()));
        Ok(v)
    }

    /// Moves playback to a device on request: new playback then stays there for a while.
    pub async fn transfer(&self, device_id: &str, play: bool) -> Result<()> {
        let preferred = self.preferred(false).await.ok().flatten().is_some_and(|d| d["id"] == device_id);
        *self.explicit_transfer.lock().unwrap() = (!preferred).then(std::time::Instant::now);
        self.move_to(device_id, play).await
    }

    async fn move_to(&self, device_id: &str, play: bool) -> Result<()> {
        self.player_changed();
        self.req(Method::PUT, "/me/player", &[], Some(json!({"device_ids": [device_id], "play": play}))).await.map(|_| ())
    }

    /// Resume, or play `uris` (tracks) / `context` (album, playlist, artist).
    pub async fn play(&self, context: Option<&str>, uris: Option<Vec<String>>, offset: Option<Value>) -> Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(c) = context {
            body.insert("context_uri".into(), json!(c));
        }
        if let Some(u) = uris {
            body.insert("uris".into(), json!(u));
        }
        if let Some(o) = offset {
            body.insert("offset".into(), o);
        }
        let body = if body.is_empty() { None } else { Some(Value::Object(body)) };
        // New playback (not a resume) starts on this computer's player.
        if body.is_some()
            && let Some(id) = self.take_over_target().await
        {
            let q = [("device_id", id.clone())];
            match self.player(Method::PUT, "/me/player/play", &q, body.clone()).await {
                Ok(()) => return Ok(()),
                // What was asked for is bad or gone: moving first would only stop the music
                // that's playing on the other device.
                Err(e) if is_restricted(&e) || is_bad_request(&e) || (is_not_found(&e) && !is_no_device(&e)) => return Err(e),
                // Some players only accept commands once active: move there, then play.
                Err(e) => {
                    eprintln!("take over with device_id: {e:#}; transferring first");
                    self.move_to(&id, false).await?;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            }
        }
        self.player(Method::PUT, "/me/player/play", &[], body).await
    }

    /// Plays `track` at `position_ms` on `device_id`, in `context` when there is one (spotifyd
    /// refuses lists, so no context means transferring, which keeps Spotify's own state).
    pub async fn resume_at(&self, device_id: &str, context: &str, track: &str, position_ms: u64) -> Result<()> {
        if !context.is_empty() && !track.is_empty() {
            let body = json!({"context_uri": context, "offset": {"uri": track}, "position_ms": position_ms});
            let q = [("device_id", device_id.to_string())];
            match self.player(Method::PUT, "/me/player/play", &q, Some(body)).await {
                Ok(()) => return Ok(()),
                Err(e) => eprintln!("resume at position: {e:#}; transferring instead"),
            }
        }
        self.move_to(device_id, true).await
    }

    pub async fn pause(&self) -> Result<()> {
        self.player(Method::PUT, "/me/player/pause", &[], None).await
    }
    pub async fn next(&self) -> Result<()> {
        self.player(Method::POST, "/me/player/next", &[], None).await
    }
    pub async fn previous(&self) -> Result<()> {
        self.player(Method::POST, "/me/player/previous", &[], None).await
    }
    pub async fn seek(&self, ms: u64) -> Result<()> {
        self.player(Method::PUT, "/me/player/seek", &[("position_ms", ms.to_string())], None).await
    }
    pub async fn volume(&self, pct: u8) -> Result<()> {
        self.player(Method::PUT, "/me/player/volume", &[("volume_percent", pct.min(100).to_string())], None).await
    }
    pub async fn shuffle(&self, on: bool) -> Result<()> {
        self.player(Method::PUT, "/me/player/shuffle", &[("state", on.to_string())], None).await
    }
    /// `track`, `context` or `off`.
    pub async fn repeat(&self, mode: &str) -> Result<()> {
        self.player(Method::PUT, "/me/player/repeat", &[("state", mode.into())], None).await
    }
    pub async fn queue_add(&self, uri: &str) -> Result<()> {
        self.player(Method::POST, "/me/player/queue", &[("uri", uri.into())], None).await
    }
    pub async fn queue(&self) -> Result<Value> {
        self.get("/me/player/queue", &[]).await
    }
    pub async fn recently_played(&self, limit: u32) -> Result<Vec<Value>> {
        let v = self.get("/me/player/recently-played", &[("limit", limit.clamp(1, 50).to_string())]).await?;
        Ok(v["items"].as_array().cloned().unwrap_or_default())
    }

    // ---- catalogue ----

    /// `types`: comma list of track,album,artist,playlist. Spotify caps `limit` at 10.
    pub async fn search(&self, q: &str, types: &str, limit: u32, offset: u32) -> Result<Value> {
        self.get(
            "/search",
            &[
                ("q", q.into()),
                ("type", types.into()),
                ("limit", limit.clamp(1, 10).to_string()),
                ("offset", offset.to_string()),
            ],
        )
        .await
    }

    /// `groups`: album,single,appears_on,compilation.
    pub async fn artist_albums(&self, id: &str, groups: &str, max: usize) -> Result<Vec<Value>> {
        self.paged(
            &format!("/artists/{}/albums", id_of(id)),
            &[("include_groups", groups.into()), ("limit", "50".into())],
            max,
        )
        .await
    }

    pub async fn album(&self, id: &str) -> Result<Value> {
        self.get(&format!("/albums/{}", id_of(id)), &[]).await
    }

    pub async fn album_tracks(&self, id: &str) -> Result<Vec<Value>> {
        self.paged(&format!("/albums/{}/tracks", id_of(id)), &[("limit", "50".into())], 1000).await
    }

    pub async fn track(&self, id: &str) -> Result<Value> {
        self.get(&format!("/tracks/{}", id_of(id)), &[]).await
    }

    // ---- user ----

    pub async fn me(&self) -> Result<Value> {
        self.get("/me", &[]).await
    }

    /// `kind`: tracks|artists. `range`: short_term (~4 weeks), medium_term (~6 months), long_term (~1 year).
    pub async fn top(&self, kind: &str, range: &str, limit: usize) -> Result<Vec<Value>> {
        self.paged(
            &format!("/me/top/{kind}"),
            &[("time_range", range.into()), ("limit", limit.clamp(1, 50).to_string())],
            limit,
        )
        .await
    }

    pub async fn saved_tracks(&self, limit: usize, offset: usize) -> Result<Vec<Value>> {
        self.paged(
            "/me/tracks",
            &[("limit", limit.clamp(1, 50).to_string()), ("offset", offset.to_string())],
            limit,
        )
        .await
    }

    /// How many Liked Songs there are and the newest one's URI: one small request.
    pub async fn liked_head(&self) -> Result<(u64, String)> {
        let v = self.get("/me/tracks", &[("limit", "1".into())]).await?;
        Ok((v["total"].as_u64().unwrap_or(0), v["items"][0]["track"]["uri"].as_str().unwrap_or_default().to_string()))
    }

    /// Up to `max` Liked Songs, newest first. After the first page (which gives the total) the
    /// pages are read ten at a time.
    pub async fn saved_tracks_all(&self, max: usize) -> Result<Vec<Value>> {
        let page = |offset: Option<usize>| async move {
            match offset {
                Some(o) => self.get("/me/tracks", &[("limit", "50".into()), ("offset", o.to_string())]).await.map(Some),
                None => Ok(None),
            }
        };
        let first = page(Some(0)).await?.unwrap_or_default();
        let total = (first["total"].as_u64().unwrap_or(0) as usize).min(max);
        let mut out = first["items"].as_array().cloned().unwrap_or_default();
        let offsets: Vec<usize> = (50..total).step_by(50).collect();
        for c in offsets.chunks(10) {
            let at = |i: usize| page(c.get(i).copied());
            let (a, b, d, e, f, g, h, i, j, k) = tokio::join!(at(0), at(1), at(2), at(3), at(4), at(5), at(6), at(7), at(8), at(9));
            for p in [a?, b?, d?, e?, f?, g?, h?, i?, j?, k?].into_iter().flatten() {
                out.extend(p["items"].as_array().cloned().unwrap_or_default());
            }
        }
        out.truncate(max);
        Ok(out)
    }

    pub async fn my_playlists(&self) -> Result<Vec<Value>> {
        self.paged("/me/playlists", &[("limit", "50".into())], 2000).await
    }

    /// Only works for playlists the user owns or collaborates on (Development Mode rule).
    pub async fn playlist_items(&self, id: &str, max: usize) -> Result<Vec<Value>> {
        self.paged(&format!("/playlists/{}/items", id_of(id)), &[("limit", "50".into())], max).await
    }

    pub async fn create_playlist(&self, name: &str, description: &str, public: bool) -> Result<Value> {
        self.req(
            Method::POST,
            "/me/playlists",
            &[],
            Some(json!({"name": name, "description": description, "public": public})),
        )
        .await?
        .ok_or_else(|| anyhow!("empty create-playlist response"))
    }

    /// Change a playlist's name, description or visibility (fields left None are unchanged).
    pub async fn update_playlist(
        &self,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        public: Option<bool>,
    ) -> Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(n) = name {
            body.insert("name".into(), json!(n));
        }
        if let Some(d) = description {
            body.insert("description".into(), json!(d));
        }
        if let Some(p) = public {
            body.insert("public".into(), json!(p));
        }
        if body.is_empty() {
            return Ok(());
        }
        self.req(Method::PUT, &format!("/playlists/{}", id_of(id)), &[], Some(Value::Object(body)))
            .await?;
        Ok(())
    }

    /// One playlist's summary fields, read fresh (not from the playlists cache).
    pub async fn playlist(&self, id: &str) -> Result<Value> {
        self.get(&format!("/playlists/{}", id_of(id)), &[("fields", "uri,name,public,collaborative,owner,items(total),tracks(total)".into())])
            .await
    }

    /// Appends in batches of 100, preserving order.
    pub async fn playlist_add(&self, id: &str, uris: &[String]) -> Result<()> {
        for chunk in uris.chunks(100) {
            self.req(Method::POST, &format!("/playlists/{}/items", id_of(id)), &[], Some(json!({"uris": chunk})))
                .await?;
        }
        Ok(())
    }

    /// Replaces every item: the first 100 in one call, the rest appended.
    pub async fn playlist_replace(&self, id: &str, uris: &[String]) -> Result<()> {
        let first = &uris[..uris.len().min(100)];
        self.req(Method::PUT, &format!("/playlists/{}/items", id_of(id)), &[], Some(json!({"uris": first}))).await?;
        if uris.len() > 100 {
            self.playlist_add(id, &uris[100..]).await?;
        }
        Ok(())
    }

    pub async fn playlist_remove(&self, id: &str, uris: &[String]) -> Result<()> {
        for chunk in uris.chunks(100) {
            let items: Vec<Value> = chunk.iter().map(|u| json!({"uri": u})).collect();
            self.req(Method::DELETE, &format!("/playlists/{}/items", id_of(id)), &[], Some(json!({"items": items})))
                .await?;
        }
        Ok(())
    }

    /// Like/save: tracks, albums, playlists, artists (follow). Batches of 40.
    pub async fn library_save(&self, uris: &[String]) -> Result<()> {
        for chunk in uris.chunks(40) {
            self.req(Method::PUT, "/me/library", &[("uris", chunk.join(","))], None).await?;
        }
        Ok(())
    }

    pub async fn library_remove(&self, uris: &[String]) -> Result<()> {
        for chunk in uris.chunks(40) {
            self.req(Method::DELETE, "/me/library", &[("uris", chunk.join(","))], None).await?;
        }
        Ok(())
    }

    pub async fn library_contains(&self, uris: &[String]) -> Result<Vec<bool>> {
        let mut out = Vec::new();
        for chunk in uris.chunks(40) {
            let v = self.get("/me/library/contains", &[("uris", chunk.join(","))]).await?;
            out.extend(v.as_array().into_iter().flatten().map(|b| b.as_bool().unwrap_or(false)));
        }
        Ok(out)
    }
}

/// Accepts an id, a `spotify:kind:id` URI or an open.spotify.com URL.
pub fn id_of(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("https://open.spotify.com/") {
        let tail = rest.rsplit('/').next().unwrap_or(rest);
        return tail.split('?').next().unwrap_or(tail);
    }
    s.rsplit(':').next().unwrap_or(s)
}

/// `spotify:track:…` → `track`.
pub fn uri_kind(uri: &str) -> Option<&str> {
    let mut p = uri.split(':');
    (p.next() == Some("spotify")).then(|| p.next()).flatten()
}

pub fn is_uri(s: &str) -> bool {
    matches!(uri_kind(s), Some("track" | "album" | "artist" | "playlist" | "episode" | "show")) && s.split(':').count() == 3
}

/// Turns an open.spotify.com URL into a URI; leaves URIs alone.
pub fn to_uri(s: &str) -> Option<String> {
    let s = s.trim();
    if is_uri(s) {
        return Some(s.to_string());
    }
    let rest = s.strip_prefix("https://open.spotify.com/")?;
    let mut parts = rest.split('/').filter(|p| !p.starts_with("intl-"));
    let kind = parts.next()?;
    let id = parts.next()?.split('?').next()?;
    let uri = format!("spotify:{kind}:{id}");
    is_uri(&uri).then_some(uri)
}

// ---- slim views: small JSON for the agent, completions and front ends ----

fn artists(v: &Value) -> String {
    v["artists"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

pub fn slim_track(t: &Value) -> Value {
    let mut o = json!({
        "uri": t["uri"],
        "name": t["name"],
        "artists": artists(t),
        "duration_s": t["duration_ms"].as_u64().map(|ms| ms / 1000),
    });
    if t["album"].is_object() {
        o["album"] = t["album"]["name"].clone();
        o["album_uri"] = t["album"]["uri"].clone();
        o["release_date"] = t["album"]["release_date"].clone();
    }
    if let Some(n) = t["track_number"].as_u64() {
        o["track_number"] = json!(n);
        o["disc_number"] = t["disc_number"].clone();
    }
    if t["explicit"].as_bool() == Some(true) {
        o["explicit"] = json!(true);
    }
    o
}

pub fn slim_album(a: &Value) -> Value {
    json!({
        "uri": a["uri"],
        "name": a["name"],
        "artists": artists(a),
        "album_type": a["album_type"],
        "release_date": a["release_date"],
        "total_tracks": a["total_tracks"],
    })
}

pub fn slim_artist(a: &Value) -> Value {
    json!({ "uri": a["uri"], "name": a["name"], "genres": a["genres"] })
}

pub fn slim_playlist(p: &Value) -> Value {
    // Feb 2026 renamed `tracks` to `items`; accept both.
    let count = p["items"]["total"].as_u64().or_else(|| p["tracks"]["total"].as_u64());
    json!({
        "uri": p["uri"],
        "name": p["name"],
        "owner": p["owner"]["display_name"].as_str().or(p["owner"]["id"].as_str()),
        "owner_id": p["owner"]["id"],
        "tracks": count,
        "collaborative": p["collaborative"],
        "public": p["public"],
    })
}

pub fn slim_device(d: &Value) -> Value {
    json!({
        "id": d["id"],
        "name": d["name"],
        "type": d["type"],
        "active": d["is_active"],
        "volume": d["volume_percent"],
    })
}

/// Playlist item: the track lives under `item` (new) or `track` (old).
pub fn playlist_item_track(it: &Value) -> &Value {
    if it["item"].is_object() { &it["item"] } else { &it["track"] }
}

pub fn slim_state(s: &Value) -> Value {
    let item = &s["item"];
    json!({
        "is_playing": s["is_playing"],
        "progress_s": s["progress_ms"].as_u64().map(|ms| ms / 1000),
        "shuffle": s["shuffle_state"],
        "repeat": s["repeat_state"],
        "device": slim_device(&s["device"]),
        "context": s["context"]["uri"],
        "item": if item.is_object() { slim_track(item) } else { Value::Null },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn links_and_ids_stay_on_the_api() {
        // No token file: anything that got past the checks would fail as "not logged in".
        let http = reqwest::Client::new();
        let auth = Auth::new(String::new(), std::env::temp_dir().join("hum-no-such-token.json"), http.clone());
        let mut sp = Spotify::new(http, auth, String::new());
        sp.base = API.into();
        let why = async |path: &str| sp.get(path, &[]).await.unwrap_err().to_string();
        assert!(why("https://api.spotify.com/v1.evil.invalid/x").await.starts_with("refusing a link"));
        assert!(why("https://evil.invalid/v1/me").await.starts_with("refusing a link"));
        for id in ["../me", "%2e%2e/me", "x?y=1", "x#y"] {
            assert!(why(&format!("/albums/{id}")).await.starts_with("bad Spotify path"), "{id}");
        }
        assert!(why("https://api.spotify.com/v1/me/tracks?offset=50").await.starts_with("not logged in"));
    }

    #[test]
    fn restriction_is_recognised() {
        let e = |status, message: &str| anyhow::Error::new(ApiError { status, reason: "UNKNOWN".into(), message: message.into() });
        assert!(is_restricted(&e(403, "Player command failed: Restriction violated")));
        assert!(!is_restricted(&e(403, "Premium required")));
        assert!(!is_restricted(&e(404, "Restriction violated")));
    }

    #[test]
    fn ids_and_uris() {
        assert_eq!(id_of("spotify:track:abc"), "abc");
        assert_eq!(id_of("abc"), "abc");
        assert_eq!(id_of("https://open.spotify.com/album/xyz?si=1"), "xyz");
        assert_eq!(to_uri("https://open.spotify.com/intl-de/track/xyz?si=1").as_deref(), Some("spotify:track:xyz"));
        assert_eq!(to_uri("spotify:playlist:p1").as_deref(), Some("spotify:playlist:p1"));
        assert!(to_uri("humble").is_none());
        assert!(!is_uri("spotify:track"));
        assert!(!is_uri("spotify:user:x:playlist:y"));
        assert_eq!(uri_kind("spotify:album:x"), Some("album"));
    }

    #[test]
    fn slim_playlist_both_shapes() {
        let new = json!({"uri":"u","name":"n","owner":{"id":"me"},"items":{"total":3}});
        let old = json!({"uri":"u","name":"n","owner":{"id":"me","display_name":"Me"},"tracks":{"total":4}});
        assert_eq!(slim_playlist(&new)["tracks"], 3);
        assert_eq!(slim_playlist(&old)["tracks"], 4);
        assert_eq!(slim_playlist(&old)["owner"], "Me");
    }

    #[test]
    fn slim_track_fields() {
        let t = json!({"uri":"spotify:track:1","name":"HUMBLE.","duration_ms":177000,
            "artists":[{"name":"Kendrick Lamar"}],"album":{"name":"DAMN.","uri":"spotify:album:a","release_date":"2017-04-14"},
            "track_number":8,"disc_number":1,"explicit":true});
        let s = slim_track(&t);
        assert_eq!(s["artists"], "Kendrick Lamar");
        assert_eq!(s["duration_s"], 177);
        assert_eq!(s["album"], "DAMN.");
        assert_eq!(s["explicit"], true);
    }
}
