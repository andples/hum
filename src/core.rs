//! Shared state and request routing, used by the daemon and by the CLI when no daemon runs.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OnceCell, RwLock};

use crate::agent;
use crate::auth::Auth;
use crate::commands::{self, Cmd, Outcome, Resolved};
use crate::config::{Backend, Config};
use crate::history::History;
use crate::skills;
use crate::paths;
use crate::spotify::{self, Spotify};
use crate::usage::{self, Tally};

/// Liked Songs played at most: each 50 is one request.
const LIKED_MAX: usize = 1000;

/// Progress callback for long requests (agent tool calls).
pub type Events<'a> = &'a (dyn Fn(Value) + Send + Sync);

pub struct Core {
    pub cfg: RwLock<Config>,
    /// Shared so background work (appending to hum's playlist) can outlive a request.
    pub sp: std::sync::Arc<Spotify>,
    playlists: Mutex<Option<(Instant, Vec<Value>)>>,
    me: OnceCell<String>,
    convo: Mutex<Convo>,
    /// Last volume hum set, and when. Spotify reports a new volume a second or two late, so
    /// quick `vol +` presses step from this instead; the lock also runs them one at a time.
    pub volume: Mutex<Option<(Instant, i64)>>,
    pub history: History,
    pub usage: usage::Log,
    /// For the Anthropic API: one client, so connections and TLS are reused between runs.
    pub anthropic: reqwest::Client,
    /// The API key from `agent.api_key_cmd`, kept after the first run (cleared on reload and 401).
    pub api_key: Mutex<Option<String>>,
    /// The player refused a list of tracks once (spotifyd always does): go straight to a context.
    lists_refused: std::sync::atomic::AtomicBool,
    /// Liked Songs URIs with the total and newest URI they were read at, reused while those match.
    liked: Mutex<Option<(u64, String, Vec<String>)>>,
    /// Set when headphones left or playback was handed off: automatic resumes (the Mac app's
    /// unrecorded `play`) are refused until the user issues any recorded command.
    pub speakers_locked: std::sync::atomic::AtomicBool,
    /// When `make_room` paused the phone so the headphones would accept the Mac.
    room_made: Mutex<Option<Instant>>,
    /// Player state pushed to front ends (`subscribe`).
    pub hub: crate::player::Hub,
    /// The user stopped, moved or replaced playback, or walked away: a player recovery in
    /// progress must not resume (`recover_player` clears it when it starts).
    pub recovery_off: std::sync::atomic::AtomicBool,
    /// Destructive kinds the last agent run was refused: a "yes" next permits these.
    consent: Mutex<Vec<crate::permit::Kind>>,
    /// Bumped by every list play: a background append stops when a newer list replaces its own.
    list_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Held while hum's playlist is written, so an append in flight can't land in a newer list.
    list_lock: std::sync::Arc<Mutex<()>>,
    /// Appends still running; a process about to exit waits for them (`finish`).
    background: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

#[derive(Default)]
struct Convo {
    messages: Vec<Value>,
    last: Option<Instant>,
}

const PLAYLIST_TTL: Duration = Duration::from_secs(300);
/// How long hum trusts its own last volume over what Spotify reports.
pub const VOLUME_MEMORY: Duration = Duration::from_secs(3);

impl Core {
    pub fn new(cfg: Config) -> Result<Core> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("hum/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()?;
        let auth = Auth::new(cfg.spotify.client_id.clone(), paths::token_file(), http.clone());
        let sp = std::sync::Arc::new(Spotify::new(http, auth, cfg.spotify.device.clone()));
        sp.configure(&cfg.spotify);
        Ok(Core {
            cfg: RwLock::new(cfg),
            sp,
            playlists: Mutex::new(None),
            me: OnceCell::new(),
            convo: Mutex::new(Convo::default()),
            anthropic: reqwest::Client::builder().timeout(Duration::from_secs(300)).build()?,
            api_key: Mutex::new(None),
            lists_refused: std::sync::atomic::AtomicBool::new(false),
            liked: Mutex::new(None),
            list_gen: Default::default(),
            list_lock: Default::default(),
            background: Default::default(),
            consent: Mutex::new(Vec::new()),
            speakers_locked: Default::default(),
            room_made: Default::default(),
            hub: Default::default(),
            recovery_off: Default::default(),
            volume: Mutex::new(None),
            history: History::default(),
            usage: usage::Log::default(),
        })
    }

    pub async fn reload(&self) -> Result<()> {
        let cfg = Config::load()?;
        self.sp.configure(&cfg.spotify);
        *self.cfg.write().await = cfg;
        *self.api_key.lock().await = None;
        Ok(())
    }

    pub async fn me_id(&self) -> Result<String> {
        self.me
            .get_or_try_init(|| async {
                // An empty id would be cached for the daemon's life: fail instead.
                let me = self.sp.me().await?;
                me["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| anyhow!("Spotify didn't say who you are"))
            })
            .await
            .cloned()
    }

    /// The user's playlists (slim), cached for five minutes.
    pub async fn playlists(&self) -> Result<Vec<Value>> {
        let mut c = self.playlists.lock().await;
        if let Some((at, v)) = c.as_ref()
            && at.elapsed() < PLAYLIST_TTL
        {
            return Ok(v.clone());
        }
        let v: Vec<Value> = self.sp.my_playlists().await?.iter().filter(|p| p.is_object()).map(spotify::slim_playlist).collect();
        *c = Some((Instant::now(), v.clone()));
        Ok(v)
    }

    pub async fn invalidate_playlists(&self) {
        *self.playlists.lock().await = None;
    }

    /// Plays one track in its album from that track, as Spotify's apps do, so the album and then
    /// autoplay follow. `album` saves a lookup when the caller has it. Episodes play alone.
    pub async fn play_track(&self, uri: &str, album: Option<&str>) -> Result<()> {
        if spotify::uri_kind(uri) == Some("episode") {
            return self.sp.play(None, Some(vec![uri.to_string()]), None).await;
        }
        let album = match album {
            Some(a) => Some(a.to_string()),
            None => self.sp.track(uri).await?["album"]["uri"].as_str().map(str::to_string),
        };
        if let Some(a) = album {
            match self.sp.play(Some(&a), None, Some(json!({"uri": uri}))).await {
                // A player that refuses the album (or the offset) still gets the track.
                Err(e) if spotify::is_restricted(&e) || spotify::is_bad_request(&e) => {}
                other => return other,
            }
        }
        self.play_tracks(vec![uri.to_string()], None).await
    }

    /// Plays tracks as a list. A player that refuses lists (spotifyd) gets hum's own playlist
    /// instead: the first 100 before playback starts, the rest appended in the background.
    pub async fn play_tracks(&self, uris: Vec<String>, offset: Option<String>) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let generation = self.list_gen.fetch_add(1, Relaxed) + 1;
        let at = |u: &Option<String>| u.as_ref().map(|u| json!({"uri": u}));
        if !self.lists_refused.load(Relaxed) {
            match self.sp.play(None, Some(uris.clone()), at(&offset)).await {
                Err(e) if spotify::is_restricted(&e) && !uris.is_empty() => self.lists_refused.store(true, Relaxed),
                other => return other,
            }
        }
        let (head, rest) = uris.split_at(uris.len().min(100));
        // An offset beyond the first 100 needs the whole list in place before playing.
        let whole = offset.as_ref().is_some_and(|u| !head.contains(u));
        let id = self.fill_list_playlist(if whole { &uris } else { head }).await?;
        let offset = at(&offset).unwrap_or(json!({"position": 0}));
        self.sp.play(Some(&format!("spotify:playlist:{id}")), None, Some(offset)).await?;
        if !whole && !rest.is_empty() {
            let (sp, gen_now, rest) = (self.sp.clone(), self.list_gen.clone(), rest.to_vec());
            let lock = self.list_lock.clone();
            let task = tokio::spawn(async move {
                for chunk in rest.chunks(100) {
                    let _writing = lock.lock().await;
                    if gen_now.load(Relaxed) != generation {
                        return; // a newer list replaced this one
                    }
                    if let Err(e) = sp.playlist_add(&id, chunk).await {
                        eprintln!("appending to hum's playlist: {e:#}");
                        return;
                    }
                }
            });
            let mut tasks = self.background.lock().unwrap();
            tasks.retain(|t| !t.is_finished());
            tasks.push(task);
        }
        Ok(())
    }

    /// Waits for background work. A CLI run without a daemon and `hum mcp` call this before
    /// they exit: otherwise a long list would stop at its first 100 tracks.
    pub async fn finish(&self) {
        let tasks = std::mem::take(&mut *self.background.lock().unwrap());
        for t in tasks {
            let _ = t.await;
        }
    }

    /// Puts `uris` in hum's private playlist (id kept in the state dir) and returns its id.
    /// The playlist is made again only when Spotify says the old one is gone or not the user's.
    async fn fill_list_playlist(&self, uris: &[String]) -> Result<String> {
        let _writing = self.list_lock.lock().await;
        let file = paths::state_dir().join("list-playlist");
        if let Ok(id) = std::fs::read_to_string(&file) {
            let id = id.trim().to_string();
            match self.sp.playlist_replace(&id, uris).await {
                Ok(()) => return Ok(id),
                Err(e) if spotify::is_gone(&e) => {}
                Err(e) => return Err(e),
            }
        }
        let p = self
            .sp
            .create_playlist("hum", "What hum is playing as a list of tracks. hum replaces it each time.", false)
            .await?;
        let id = p["id"].as_str().ok_or_else(|| anyhow!("new playlist has no id"))?.to_string();
        paths::write_private(&file, id.as_bytes())?;
        self.invalidate_playlists().await;
        self.sp.playlist_replace(&id, uris).await?;
        Ok(id)
    }

    /// Liked Songs URIs, newest first (up to `LIKED_MAX`). One small request checks the cached
    /// list: it's reused while the total and the newest song are unchanged.
    async fn liked_uris(&self) -> Result<Vec<String>> {
        let (total, head) = self.sp.liked_head().await?;
        if let Some((t, h, uris)) = self.liked.lock().await.as_ref()
            && *t == total
            && *h == head
        {
            return Ok(uris.clone());
        }
        let uris: Vec<String> = self
            .sp
            .saved_tracks_all(LIKED_MAX)
            .await?
            .iter()
            .filter_map(|i| i["track"]["uri"].as_str().filter(|u| u.starts_with("spotify:track:")).map(str::to_string))
            .collect();
        *self.liked.lock().await = Some((total, head, uris.clone()));
        Ok(uris)
    }

    /// Plays Liked Songs (up to `LIKED_MAX`, newest first), fetched here so the list never
    /// reaches the agent. Returns how many.
    pub async fn play_liked(&self, shuffle: bool) -> Result<usize> {
        let mut uris = self.liked_uris().await?;
        if uris.is_empty() {
            bail!("no Liked Songs");
        }
        if shuffle {
            use rand::seq::SliceRandom;
            uris.shuffle(&mut rand::rng());
        }
        self.play_tracks(uris.clone(), None).await?;
        // Loading a new context resets shuffle on spotifyd; set it after, retrying once.
        if self.sp.shuffle(shuffle).await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            self.sp.shuffle(shuffle).await?;
        }
        Ok(uris.len())
    }

    /// Routes input: alias → skill → fixed command → agent.
    pub async fn run(&self, input: &str, events: Events<'_>) -> Result<Outcome> {
        let (input, fallback, backend) = {
            let cfg = self.cfg.read().await;
            (commands::expand_alias(input, &cfg.aliases), cfg.agent.fallback, cfg.agent.backend)
        };
        if input.is_empty() {
            bail!("empty command");
        }
        let to_agent = |q: String| async move {
            if backend == Backend::Off {
                bail!("agent is off (agent.backend = \"off\")");
            }
            self.ask(&q, events).await
        };
        if let Some((skill, typed)) = skills::find(&input) {
            if !skill.run.is_empty()
                && let Some(done) = self.run_builtin(&skill.run, typed).await?
            {
                return Ok(done);
            }
            if backend == Backend::Off {
                bail!("agent is off (agent.backend = \"off\")");
            }
            // The permit sees what the user typed, never the skill's body.
            return self.ask_as(&skills::prompt(&skill, typed)?, &input, &skill.allow, events).await;
        }
        // `/usage`, `/next`: a leading slash is allowed on fixed commands too.
        let slashed = input.starts_with('/');
        let input = input.trim_start_matches('/').trim().to_string();
        let parsed = commands::parse(&input);
        if slashed && parsed.is_none() {
            bail!("no skill or command /{input}");
        }
        // Right after an agent reply, "play the third one" means its list, not an album.
        if let Some(Cmd::PlaySearch(q) | Cmd::QueueSearch(q) | Cmd::LikeSearch(q)) = &parsed
            && commands::is_reference(q)
            && self.convo_live().await
        {
            return to_agent(input.clone()).await;
        }
        // "like them" with no list to mean: a search would like some song called Them. A bare
        // number can be a title.
        if let Some(Cmd::LikeSearch(q)) = &parsed
            && commands::is_reference(q)
            && q.parse::<u32>().is_err()
        {
            bail!("like what?");
        }
        match parsed {
            Some(Cmd::Ask(q)) if q.is_empty() => bail!("ask what?"),
            Some(Cmd::Ask(q)) => to_agent(q).await,
            Some(Cmd::PlaySearch(q)) | Some(Cmd::QueueSearch(q)) if !q.is_empty() => {
                let tracks_only = input.to_lowercase().starts_with("queue");
                match self.search_match(&q, tracks_only).await? {
                    Some((v, kind)) => {
                        let uri = v["uri"].as_str().unwrap_or_default().to_string();
                        let label = commands::match_label(&v);
                        if tracks_only {
                            self.sp.queue_add(&uri).await?;
                            Ok(Outcome::cmd(format!("Queued {label}")))
                        } else {
                            if kind == "track" {
                                self.play_track(&uri, v["album"]["uri"].as_str()).await?;
                            } else {
                                commands::play_uri(self, &uri).await?;
                            }
                            let what = if kind == "track" { String::new() } else { format!(" ({kind})") };
                            Ok(Outcome::cmd(format!("Playing {label}{what}")))
                        }
                    }
                    None if fallback => to_agent(input.clone()).await,
                    None => bail!("no clear match for '{q}'"),
                }
            }
            Some(Cmd::LikeSearch(q)) => match self.run_builtin("like_song", &q).await? {
                Some(done) => Ok(done),
                None if fallback => to_agent(input.clone()).await,
                None => bail!("no clear match for '{q}'"),
            },
            Some(cmd) => {
                let Some(arg) = commands::needs_resolution(&cmd) else {
                    return commands::execute(self, cmd).await;
                };
                let items = self.candidates(&cmd).await?;
                match commands::pick(&items, arg) {
                    Resolved::One(target) => commands::execute_resolved(self, &cmd, &target).await,
                    Resolved::Many(names) => bail!("which one: {}", names.join(", ")),
                    Resolved::None if fallback && !commands::is_uri_arg(arg) => to_agent(input.clone()).await,
                    Resolved::None => bail!("no match for '{arg}'"),
                }
            }
            None if fallback => to_agent(input.clone()).await,
            None => bail!("unknown command: {input}"),
        }
    }

    /// A skill's `run:` built-in: no model call. None when it can't tell what was meant (the
    /// skill then goes to the agent as usual).
    pub async fn run_builtin(&self, name: &str, typed: &str) -> Result<Option<Outcome>> {
        let t = skills::flags(typed);
        let repeat_mode = if t.repeat { "context" } else { "off" };
        Ok(Some(match name {
            // "play liked songs by drake" isn't all of them.
            "play_liked" if !commands::is_all_liked(&t.query) => return Ok(None),
            "play_liked" => {
                let n = self.play_liked(t.shuffle).await?;
                Outcome::cmd(format!("{} Liked Songs ({n})", if t.shuffle { "Shuffling" } else { "Playing" }))
            }
            "play_album" | "play_artist" if t.query.is_empty() => return Ok(None),
            "play_album" => {
                // The device list (for takeover) loads while the search runs.
                let (res, _) = tokio::join!(self.sp.search(&t.query, "album", 5, 0), self.sp.devices());
                let res = res?;
                let Some(a) = commands::choose_album(&res, &t.query) else { return Ok(None) };
                let uri = a["uri"].as_str().unwrap_or_default();
                self.sp.play(Some(uri), None, Some(json!({"position": 0}))).await?;
                self.after_load(t.shuffle, Some(repeat_mode)).await?;
                let what = if t.shuffle { " shuffled" } else if t.repeat { " on repeat" } else { "" };
                Outcome::cmd(format!("Playing {}{what}", commands::match_label(&a)))
            }
            "play_artist" => {
                let (res, _) = tokio::join!(self.sp.search(typed, "artist", 5, 0), self.sp.devices());
                // The whole text first ("little mix"), then without flags ("kid cudi shuffle").
                let found = match commands::choose_artist(&res?, typed) {
                    None if t.query != typed => commands::choose_artist(&self.sp.search(&t.query, "artist", 5, 0).await?, &t.query),
                    found => found,
                };
                let Some(a) = found else { return Ok(None) };
                self.sp.play(a["uri"].as_str(), None, None).await?;
                // An artist plays shuffled unless the user asked for something else.
                self.after_load(true, None).await?;
                Outcome::cmd(format!("Shuffling {}", a["name"].as_str().unwrap_or("?")))
            }
            "like_song" => {
                // No flags here: "on repeat" is a title.
                let typed = typed.trim();
                if typed.is_empty() || commands::is_current(&typed.to_lowercase()) {
                    return commands::execute(self, Cmd::Like).await.map(Some);
                }
                let res = self.sp.search(typed, "track", 5, 0).await?;
                let Some((v, _)) = commands::best_match(&res, &[], typed, true) else { return Ok(None) };
                let uri = v["uri"].as_str().unwrap_or_default().to_string();
                self.sp.library_save(&[uri]).await?;
                Outcome::cmd(format!("Liked {}", commands::track_label(&v)))
            }
            other => bail!("unknown built-in run: {other}"),
        }))
    }

    /// Loading a context resets shuffle on spotifyd: set shuffle (and repeat) after, retrying once.
    async fn after_load(&self, shuffle: bool, repeat: Option<&str>) -> Result<()> {
        let (s, r) = tokio::join!(self.sp.shuffle(shuffle), async {
            match repeat {
                Some(m) => self.sp.repeat(m).await,
                None => Ok(()),
            }
        });
        if s.is_err() {
            tokio::time::sleep(Duration::from_millis(600)).await;
            self.sp.shuffle(shuffle).await?;
        }
        r
    }

    /// The clear best search result for `play <q>` / `queue <q>`, if there is one.
    pub async fn search_match(&self, q: &str, tracks_only: bool) -> Result<Option<(Value, &'static str)>> {
        let types = if tracks_only { "track" } else { "track,artist,album" };
        let (res, mine) = tokio::join!(self.sp.search(q, types, 5, 0), async {
            if tracks_only { vec![] } else { self.playlists().await.unwrap_or_default() }
        });
        let res = res?;
        Ok(commands::best_match(&res, &mine, q, tracks_only))
    }

    async fn candidates(&self, cmd: &Cmd) -> Result<Vec<Value>> {
        Ok(match cmd {
            Cmd::Device(_) => self.sp.devices().await?,
            Cmd::Playlist(_) => self.playlists().await?,
            _ => {
                let me = self.me_id().await?;
                self.playlists()
                    .await?
                    .into_iter()
                    .filter(|p| p["owner_id"] == me.as_str() || p["collaborative"] == true)
                    .collect()
            }
        })
    }

    /// An agent conversation is running or ended within `agent.memory_minutes`.
    pub async fn convo_live(&self) -> bool {
        let memory = Duration::from_secs(self.cfg.read().await.agent.memory_minutes * 60);
        match self.convo.try_lock() {
            Ok(c) => c.last.is_some_and(|t| t.elapsed() <= memory) && !c.messages.is_empty(),
            Err(_) => true, // a run is in progress
        }
    }

    /// Sends text to the agent, keeping a short follow-up memory.
    pub async fn ask(&self, input: &str, events: Events<'_>) -> Result<Outcome> {
        self.ask_as(input, input, &[], events).await
    }

    /// `input` goes to the model; `said` (what the user typed) and `allow` (the skill's) decide
    /// which destructive tools the run may use.
    pub async fn ask_as(&self, input: &str, said: &str, allow: &[String], events: Events<'_>) -> Result<Outcome> {
        let mut permit = crate::permit::Permit::new(said, allow);
        if said != input {
            permit = permit.in_skill(); // `input` is a skill's prompt built from `said`
        }
        {
            let mut consent = self.consent.lock().await;
            if crate::permit::is_yes(said) && self.convo_live().await {
                permit = permit.granting(&consent);
            }
            consent.clear();
        }
        let result = self.ask_permitted(input, said, allow, &permit, events).await;
        *self.consent.lock().await = permit.refused();
        result
    }

    async fn ask_permitted(&self, input: &str, said: &str, allow: &[String], permit: &crate::permit::Permit, events: Events<'_>) -> Result<Outcome> {
        let (memory, backend) = {
            let cfg = self.cfg.read().await;
            (Duration::from_secs(cfg.agent.memory_minutes * 60), cfg.agent.backend)
        };
        let mut spent = Tally::default();
        let done = |reply: String, spent: &Tally| Outcome { kind: "agent", message: reply, data: json!({"usage": spent.json()}) };
        match backend {
            Backend::Off => bail!("agent is off (agent.backend = \"off\")"),
            Backend::ClaudeCli => {
                // `hum mcp` makes its own permit and doesn't know this is a skill run.
                let allow = permit.allow_for_child(allow);
                let reply = tokio::time::timeout(agent::RUN_LIMIT, agent::run_claude_cli(self, input, said, &allow, events, &mut spent))
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("the agent took more than {} minutes", agent::RUN_LIMIT.as_secs() / 60)))?;
                return Ok(done(reply, &spent));
            }
            _ => {}
        }
        // Before the lock: a key command that hangs mustn't hold up every later request.
        let key = agent::api_key(self).await?;
        let mut convo = self.convo.lock().await;
        if convo.last.is_none_or(|t| t.elapsed() > memory) {
            convo.messages.clear();
        }
        agent::compact(&mut convo.messages);
        let before = convo.messages.len();
        let mut result = tokio::time::timeout(agent::RUN_LIMIT, agent::run_api(self, &key, &mut convo.messages, input, permit, events, &mut spent))
            .await
            .unwrap_or_else(|_| Err(anyhow!("the agent took more than {} minutes", agent::RUN_LIMIT.as_secs() / 60)));
        // The history was edited under a signed thinking block (it shouldn't be any more, but
        // this keeps the memory if it happens): drop the thinking and try once more. Only when
        // nothing ran yet, so no tool is called twice.
        if let Err(e) = &result
            && agent::is_thinking_mismatch(e)
            && convo.messages.len() == before + 1
        {
            eprintln!("agent: {e:#}; retrying without earlier thinking");
            convo.messages.truncate(before);
            agent::strip_thinking(&mut convo.messages);
            result = tokio::time::timeout(agent::RUN_LIMIT, agent::run_api(self, &key, &mut convo.messages, input, permit, events, &mut spent))
                .await
                .unwrap_or_else(|_| Err(anyhow!("the agent took more than {} minutes", agent::RUN_LIMIT.as_secs() / 60)));
        }
        match result {
            Ok(reply) => {
                convo.last = Some(Instant::now());
                Ok(done(reply, &spent))
            }
            Err(e) => {
                // Drop the half-finished turn so the next request starts from a valid history.
                // A 400 means the history itself was refused: start over.
                if agent::is_bad_request(&e) {
                    convo.messages.clear();
                } else {
                    convo.messages.truncate(before);
                }
                Err(e)
            }
        }
    }

    // ---- walking away ----

    /// Fresh player state: (hum's player is active, it's playing).
    async fn hum_playing(&self) -> Result<(bool, bool, Option<Value>)> {
        self.sp.player_changed();
        let st = self.sp.state().await?;
        let want = self.cfg.read().await.spotify.device.to_lowercase();
        let active = st.as_ref().is_some_and(|s| {
            !want.is_empty() && s["device"]["name"].as_str().unwrap_or("").to_lowercase().contains(&want)
        });
        let playing = st.as_ref().is_some_and(|s| s["is_playing"] == true);
        Ok((active, playing, st))
    }

    /// Headphones disconnected: pause hum's player straight away if it was playing, and lock
    /// the speakers. Returns whether it was playing (for `handoff`).
    pub async fn headphones_left(&self) -> Result<Value> {
        use std::sync::atomic::Ordering::Relaxed;
        self.recovery_off.store(true, Relaxed);
        let (active, playing, _) = self.hum_playing().await?;
        if active {
            self.speakers_locked.store(true, Relaxed);
        }
        if active && playing {
            self.sp.pause().await?;
        }
        Ok(json!({"hum_active": active, "was_playing": active && playing}))
    }

    /// The user walked away (`reason`: headphones, lock, sleep): move hum's playback to
    /// `spotify.away_device` if it's listed, otherwise pause it. Never resumes on hum.
    pub async fn handoff(&self, reason: &str, was_playing: bool) -> Result<Value> {
        use std::sync::atomic::Ordering::Relaxed;
        self.recovery_off.store(true, Relaxed);
        let away = self.cfg.read().await.spotify.away_device.clone();
        let (active, playing, _) = self.hum_playing().await?;
        let devices = if active && !away.is_empty() { self.sp.devices().await.unwrap_or_default() } else { vec![] };
        let target = devices.iter().find(|d| d["name"].as_str().unwrap_or("").to_lowercase().contains(&away.to_lowercase()) && !away.is_empty());
        let action = away_action(active, playing || was_playing, target.is_some());
        if active {
            self.speakers_locked.store(true, Relaxed);
        }
        let message = match action {
            Away::Nothing => String::new(),
            Away::Move => {
                let d = target.unwrap();
                if let Err(e) = self.sp.transfer(d["id"].as_str().unwrap_or_default(), true).await {
                    // It dropped off since it was listed: don't play on to an empty room.
                    eprintln!("handoff: {e:#}; pausing instead");
                    if playing {
                        self.sp.pause().await?;
                    }
                    let message = format!("Paused: {away} not available");
                    self.history.add(&format!("handoff ({reason})"), "command", &message, vec![], Value::Null);
                    return Ok(json!({"action": Away::Pause.name(), "message": message}));
                }
                format!("Moved to {}", d["name"].as_str().unwrap_or(&away))
            }
            Away::Pause => {
                if playing {
                    self.sp.pause().await?;
                }
                match reason {
                    "headphones" => "Paused: headphones disconnected".to_string(),
                    _ if away.is_empty() => "Paused".to_string(),
                    _ => format!("Paused: {away} not available"),
                }
            }
        };
        if !message.is_empty() {
            self.history.add(&format!("handoff ({reason})"), "command", &message, vec![], Value::Null);
        }
        Ok(json!({"action": action.name(), "message": message}))
    }

    /// Back at the Mac. `reason` "unlock" (`spotify.return_on_unlock`): if `away_device` is
    /// playing, move it to hum. "headphones" (they connected to the Mac, which happens while
    /// someone is at it): the same, and a pause from `make_room` counts as playing.
    pub async fn come_back(&self, reason: &str) -> Result<Value> {
        let none = || Ok(json!({"action": "none", "message": ""}));
        let (away, want) = {
            let c = self.cfg.read().await;
            (c.spotify.away_device.to_lowercase(), c.spotify.device.to_lowercase())
        };
        if away.is_empty() || want.is_empty() {
            return none();
        }
        self.sp.player_changed();
        let st = self.sp.state().await?;
        let Some(st) = st else { return none() };
        let on_away = st["device"]["name"].as_str().unwrap_or("").to_lowercase().contains(&away);
        // Paused by `make_room` a moment ago counts as playing there.
        let room = self.room_made.lock().await.is_some_and(|t| t.elapsed() < ROOM_FOR);
        if !on_away || !(st["is_playing"] == true || (reason == "headphones" && room)) {
            return none();
        }
        let hum = self.sp.devices().await?.into_iter().find(|d| d["name"].as_str().unwrap_or("").to_lowercase().contains(&want));
        let Some(hum) = hum else {
            // Nowhere to bring it: the phone carries on rather than staying paused.
            if room {
                self.give_back_room().await?;
            }
            return none();
        };
        self.sp.transfer(hum["id"].as_str().unwrap_or_default(), true).await?;
        self.speakers_locked.store(false, std::sync::atomic::Ordering::Relaxed);
        *self.room_made.lock().await = None;
        let message = format!("Back on {}", hum["name"].as_str().unwrap_or("hum"));
        self.history.add(&format!("come back ({reason})"), "command", &message, vec![], Value::Null);
        Ok(json!({"action": "moved", "message": message}))
    }

    /// The player lost its Spotify session (`watchdog`): if it was playing, restart it and
    /// play on from the same track and position. Paused or another device: nothing.
    pub async fn recover_player(&self, why: &str) -> Result<String> {
        use std::sync::atomic::Ordering::Relaxed;
        self.recovery_off.store(false, Relaxed);
        let (active, playing, st) = self.hum_playing().await?;
        let Some(st) = st.filter(|_| active && playing) else {
            return Ok("not playing on hum; nothing to do".into());
        };
        let context = st["context"]["uri"].as_str().unwrap_or("").to_string();
        let track = st["item"]["uri"].as_str().unwrap_or("").to_string();
        let position = st["progress_ms"].as_u64().unwrap_or(0);
        let t0 = Instant::now();
        let Some(dev) = self.sp.restart_player().await? else {
            bail!("player didn't come back after the restart");
        };
        // The restart takes seconds, and hum isn't the active device meanwhile.
        if self.recovery_off.load(Relaxed) {
            return Ok("player restarted; not resuming (stopped or walked away meanwhile)".into());
        }
        self.sp.resume_at(dev["id"].as_str().unwrap_or_default(), &context, &track, position).await?;
        self.hub.poke();
        let name = st["item"]["name"].as_str().unwrap_or("track");
        let message = format!("Player reconnected, resumed {name} ({:.1} s)", t0.elapsed().as_secs_f64());
        self.history.add(&format!("watchdog ({why})"), "command", &message, vec![], Value::Null);
        Ok(message)
    }

    /// The headphones refuse a second connection while the phone streams to them (WH-1000XM6,
    /// verified 2026-12-08). If Spotify is playing on the phone, pause it so the Mac can
    /// connect; `come_back` then continues it on hum, or `give_back_room` resumes it.
    pub async fn make_room(&self) -> Result<Value> {
        let away = self.cfg.read().await.spotify.away_device.to_lowercase();
        let no = || Ok(json!({"paused": false}));
        if away.is_empty() {
            return no();
        }
        self.sp.player_changed();
        let Some(st) = self.sp.state().await? else { return no() };
        let on_away = st["is_playing"] == true && st["device"]["name"].as_str().unwrap_or("").to_lowercase().contains(&away);
        if !on_away {
            return no();
        }
        self.sp.pause().await?;
        *self.room_made.lock().await = Some(Instant::now());
        Ok(json!({"paused": true}))
    }

    /// The Mac still couldn't connect after `make_room`: resume the phone where it was.
    pub async fn give_back_room(&self) -> Result<Value> {
        let made = self.room_made.lock().await.take();
        if !made.is_some_and(|t| t.elapsed() < ROOM_FOR) {
            return Ok(json!({"resumed": false}));
        }
        self.sp.player_changed();
        // Only the phone: if playback has moved to hum since, a resume would start the speakers.
        let away = self.cfg.read().await.spotify.away_device.to_lowercase();
        let paused = self.sp.state().await?.is_some_and(|s| {
            s["is_playing"] != true && !away.is_empty() && s["device"]["name"].as_str().unwrap_or("").to_lowercase().contains(&away)
        });
        if paused {
            self.sp.play(None, None, None).await?;
        }
        Ok(json!({"resumed": paused}))
    }

    pub async fn reset(&self) {
        *self.convo.lock().await = Convo::default();
    }
}

/// How long a `make_room` pause waits for the headphones to connect to the Mac.
const ROOM_FOR: Duration = Duration::from_secs(120);

/// What walking away does.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Away {
    Nothing,
    /// Transfer to the away device, playing.
    Move,
    /// Pause hum's player (nothing to hand over to).
    Pause,
}

impl Away {
    pub fn name(self) -> &'static str {
        match self {
            Away::Nothing => "none",
            Away::Move => "moved",
            Away::Pause => "paused",
        }
    }
}

/// hum's player active and playing (or it was, before `headphones_left` paused it): hand over
/// if the away device is listed, else pause. Anything else is none of hum's business.
pub fn away_action(hum_active: bool, playing: bool, away_listed: bool) -> Away {
    match (hum_active && playing, away_listed) {
        (false, _) => Away::Nothing,
        (true, true) => Away::Move,
        (true, false) => Away::Pause,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn away_decisions() {
        assert_eq!(away_action(true, true, true), Away::Move);
        assert_eq!(away_action(true, true, false), Away::Pause);
        assert_eq!(away_action(true, false, true), Away::Nothing);
        assert_eq!(away_action(false, true, true), Away::Nothing);
        assert_eq!(away_action(false, false, false), Away::Nothing);
    }
}
