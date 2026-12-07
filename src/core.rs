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
    pub sp: Spotify,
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
        let sp = Spotify::new(http, auth, cfg.spotify.device.clone());
        Ok(Core {
            cfg: RwLock::new(cfg),
            sp,
            playlists: Mutex::new(None),
            me: OnceCell::new(),
            convo: Mutex::new(Convo::default()),
            anthropic: reqwest::Client::builder().timeout(Duration::from_secs(300)).build()?,
            api_key: Mutex::new(None),
            volume: Mutex::new(None),
            history: History::default(),
            usage: usage::Log::default(),
        })
    }

    pub async fn reload(&self) -> Result<()> {
        let cfg = Config::load()?;
        *self.sp.preferred_device.write().unwrap() = cfg.spotify.device.clone();
        *self.cfg.write().await = cfg;
        *self.api_key.lock().await = None;
        Ok(())
    }

    pub async fn me_id(&self) -> Result<String> {
        self.me
            .get_or_try_init(|| async {
                Ok::<_, anyhow::Error>(self.sp.me().await?["id"].as_str().unwrap_or_default().to_string())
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

    /// Plays tracks as a list. A player that refuses lists (spotifyd) gets a context instead:
    /// one track plays in its album from that track; more go into hum's own playlist.
    /// Either way, when they run out the player carries on (autoplay).
    pub async fn play_tracks(&self, uris: Vec<String>, offset: Option<String>) -> Result<()> {
        let at = |u: &Option<String>| u.as_ref().map(|u| json!({"uri": u}));
        match self.sp.play(None, Some(uris.clone()), at(&offset)).await {
            Err(e) if spotify::is_restricted(&e) && !uris.is_empty() => {}
            other => return other,
        }
        if uris.len() == 1 {
            let album = self.sp.track(&uris[0]).await?["album"]["uri"].as_str().map(str::to_string);
            if let Some(album) = album {
                return self.sp.play(Some(&album), None, Some(json!({"uri": uris[0]}))).await;
            }
        }
        // Start on the first 100, then append the rest while it plays.
        let id = self.list_playlist().await?;
        let (head, rest) = uris.split_at(uris.len().min(100));
        let offset = match offset {
            Some(u) if !head.contains(&u) => {
                self.sp.playlist_replace(&id, &uris).await?;
                return self.sp.play(Some(&format!("spotify:playlist:{id}")), None, Some(json!({"uri": u}))).await;
            }
            o => at(&o).unwrap_or(json!({"position": 0})),
        };
        self.sp.playlist_replace(&id, head).await?;
        self.sp.play(Some(&format!("spotify:playlist:{id}")), None, Some(offset)).await?;
        self.sp.playlist_add(&id, rest).await
    }

    /// hum's private playlist for playing lists of tracks, kept by id in the state dir.
    /// Made again if it was deleted or isn't the user's.
    async fn list_playlist(&self) -> Result<String> {
        let file = paths::state_dir().join("list-playlist");
        if let Ok(id) = std::fs::read_to_string(&file) {
            let id = id.trim().to_string();
            if let Ok(p) = self.sp.playlist(&id).await
                && p["owner"]["id"].as_str() == Some(self.me_id().await?.as_str())
            {
                return Ok(id);
            }
        }
        let p = self
            .sp
            .create_playlist("hum", "What hum is playing as a list of tracks. hum replaces it each time.", false)
            .await?;
        let id = p["id"].as_str().ok_or_else(|| anyhow!("new playlist has no id"))?.to_string();
        std::fs::create_dir_all(paths::state_dir())?;
        std::fs::write(&file, &id)?;
        self.invalidate_playlists().await;
        Ok(id)
    }

    /// Plays Liked Songs (up to `LIKED_MAX`, newest first), fetched here so the list never
    /// reaches the agent. Returns how many.
    pub async fn play_liked(&self, shuffle: bool) -> Result<usize> {
        let mut uris: Vec<String> = self
            .sp
            .saved_tracks_all(LIKED_MAX)
            .await?
            .iter()
            .filter_map(|i| i["track"]["uri"].as_str().map(str::to_string))
            .collect();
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
            return to_agent(skills::prompt(&skill, typed)?).await;
        }
        // `/usage`, `/next`: a leading slash is allowed on fixed commands too.
        let slashed = input.starts_with('/');
        let input = input.trim_start_matches('/').trim().to_string();
        let parsed = commands::parse(&input);
        if slashed && parsed.is_none() {
            bail!("no skill or command /{input}");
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
                            commands::play_uri(self, &uri).await?;
                            let what = if kind == "track" { String::new() } else { format!(" ({kind})") };
                            Ok(Outcome::cmd(format!("Playing {label}{what}")))
                        }
                    }
                    None if fallback => to_agent(input.clone()).await,
                    None => bail!("no clear match for '{q}'"),
                }
            }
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

    /// The clear best search result for `play <q>` / `queue <q>`, if there is one.
    pub async fn search_match(&self, q: &str, tracks_only: bool) -> Result<Option<(Value, &'static str)>> {
        let types = if tracks_only { "track" } else { "track,artist,album" };
        let res = self.sp.search(q, types, 5, 0).await?;
        let mine = if tracks_only { vec![] } else { self.playlists().await.unwrap_or_default() };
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

    /// Sends text to the agent, keeping a short follow-up memory.
    pub async fn ask(&self, input: &str, events: Events<'_>) -> Result<Outcome> {
        let (memory, backend) = {
            let cfg = self.cfg.read().await;
            (Duration::from_secs(cfg.agent.memory_minutes * 60), cfg.agent.backend)
        };
        let mut spent = Tally::default();
        let done = |reply: String, spent: &Tally| Outcome { kind: "agent", message: reply, data: json!({"usage": spent.json()}) };
        match backend {
            Backend::Off => bail!("agent is off (agent.backend = \"off\")"),
            Backend::ClaudeCli => {
                let reply = agent::run_claude_cli(self, input, events, &mut spent).await?;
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
        match agent::run_api(self, &key, &mut convo.messages, input, events, &mut spent).await {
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

    pub async fn reset(&self) {
        *self.convo.lock().await = Convo::default();
    }
}
