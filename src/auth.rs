//! Spotify OAuth (Authorization Code + PKCE, no client secret) and token storage.

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

pub const SCOPES: &[&str] = &[
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "user-read-recently-played",
    "user-top-read",
    "user-library-read",
    "user-library-modify",
    "user-follow-modify",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
];

const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
    #[serde(default)]
    pub scope: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    #[serde(default)]
    scope: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub struct Auth {
    client_id: std::sync::RwLock<String>,
    path: PathBuf,
    http: reqwest::Client,
    cached: Mutex<Option<Tokens>>,
}

impl Auth {
    pub fn new(client_id: String, path: PathBuf, http: reqwest::Client) -> Self {
        Self {
            client_id: std::sync::RwLock::new(client_id),
            path,
            http,
            cached: Mutex::new(None),
        }
    }

    /// After a config reload: a daemon started before `client_id` was set can then refresh.
    pub fn set_client_id(&self, id: &str) {
        *self.client_id.write().unwrap() = id.to_string();
    }

    fn client_id(&self) -> String {
        self.client_id.read().unwrap().clone()
    }

    fn read_file(&self) -> Option<Tokens> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_file(&self, t: &Tokens) -> Result<()> {
        Ok(crate::paths::write_private(&self.path, &serde_json::to_vec_pretty(t)?)?)
    }

    /// A valid access token, refreshing if it expires within a minute.
    /// `force` refreshes regardless (after a 401).
    pub async fn access_token(&self, force: bool) -> Result<String> {
        let mut cached = self.cached.lock().await;
        let fresh = |t: &Tokens| t.expires_at > now() + 60;
        if !force && let Some(t) = cached.as_ref().filter(|t| fresh(t)) {
            return Ok(t.access_token.clone());
        }
        // Another process (CLI vs daemon) may have refreshed and rotated the refresh token.
        let on_disk = self
            .read_file()
            .ok_or_else(|| anyhow!("not logged in to Spotify: run `hum login`"))?;
        let stale_access = cached.as_ref().map(|t| t.access_token.clone());
        if fresh(&on_disk) && (!force || stale_access.as_deref() != Some(&on_disk.access_token)) {
            let tok = on_disk.access_token.clone();
            *cached = Some(on_disk);
            return Ok(tok);
        }
        let t = self.refresh(&on_disk).await?;
        let tok = t.access_token.clone();
        *cached = Some(t);
        Ok(tok)
    }

    async fn refresh(&self, old: &Tokens) -> Result<Tokens> {
        let client_id = self.client_id();
        if client_id.is_empty() {
            bail!("spotify.client_id is not set in the config");
        }
        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", old.refresh_token.as_str()),
                ("client_id", client_id.as_str()),
            ])
            .send()
            .await?;
        if resp.status().is_server_error() || resp.status().as_u16() == 429 {
            bail!("Spotify {}: couldn't refresh the login; try again", resp.status().as_u16());
        }
        if !resp.status().is_success() {
            // Refresh tokens rotate: another hum process (CLI, `hum mcp`) may have just used
            // this one and saved its replacement.
            if let Some(t) = self.read_file().filter(|t| t.refresh_token != old.refresh_token && t.expires_at > now() + 60) {
                return Ok(t);
            }
            let body = resp.text().await.unwrap_or_default();
            bail!("Spotify token refresh failed ({body}); run `hum login` again");
        }
        let r: TokenResponse = resp.json().await?;
        let t = Tokens {
            access_token: r.access_token,
            refresh_token: r.refresh_token.unwrap_or_else(|| old.refresh_token.clone()),
            expires_at: now() + r.expires_in,
            scope: if r.scope.is_empty() { old.scope.clone() } else { r.scope },
        };
        self.write_file(&t)?;
        Ok(t)
    }

    /// Interactive browser login. Blocks until the redirect arrives.
    pub async fn login(&self, port: u16) -> Result<()> {
        let client_id = self.client_id();
        if client_id.is_empty() {
            bail!(
                "set spotify.client_id in {} first (create an app at https://developer.spotify.com/dashboard)",
                crate::paths::config_file().display()
            );
        }
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let mut raw = [0u8; 48];
        rand::rng().fill_bytes(&mut raw);
        let verifier = URL_SAFE_NO_PAD.encode(raw);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut st = [0u8; 12];
        rand::rng().fill_bytes(&mut st);
        let state = URL_SAFE_NO_PAD.encode(st);

        let mut url = url::Url::parse(AUTHORIZE_URL)?;
        url.query_pairs_mut()
            .append_pair("client_id", &client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect)
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge)
            .append_pair("state", &state)
            .append_pair("scope", &SCOPES.join(" "));

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("binding 127.0.0.1:{port}"))?;
        eprintln!("Opening Spotify login. If no browser opens, visit:\n\n{url}\n");
        open_browser(url.as_str());

        let code = loop {
            let (mut sock, _) = listener.accept().await?;
            let mut buf = vec![0u8; 8192];
            // A browser's preconnect sends nothing: don't let it block the real callback.
            let Ok(Ok(n)) = tokio::time::timeout(std::time::Duration::from_secs(3), sock.read(&mut buf)).await else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let Some(target) = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
            else {
                continue;
            };
            let Ok(u) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
                continue;
            };
            if u.path() != "/callback" {
                respond(&mut sock, 404, "not found").await;
                continue;
            }
            let q: std::collections::HashMap<_, _> = u.query_pairs().into_owned().collect();
            if q.get("state") != Some(&state) {
                // Not our login (a stale tab, another page): ignore it and keep waiting.
                respond(&mut sock, 400, "hum: this link is from another login; use the newest one").await;
                continue;
            }
            if let Some(e) = q.get("error") {
                respond(&mut sock, 400, &format!("hum: login failed ({e})")).await;
                bail!("Spotify login failed: {e}");
            }
            match q.get("code") {
                Some(c) => {
                    respond(&mut sock, 200, "hum: logged in. You can close this tab.").await;
                    break c.clone();
                }
                None => respond(&mut sock, 400, "hum: no code").await,
            }
        };

        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", redirect.as_str()),
                ("client_id", client_id.as_str()),
                ("code_verifier", verifier.as_str()),
            ])
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("token exchange failed: {}", resp.text().await.unwrap_or_default());
        }
        let r: TokenResponse = resp.json().await?;
        let t = Tokens {
            access_token: r.access_token,
            refresh_token: r
                .refresh_token
                .ok_or_else(|| anyhow!("Spotify returned no refresh token"))?,
            expires_at: now() + r.expires_in,
            scope: r.scope,
        };
        self.write_file(&t)?;
        *self.cached.lock().await = Some(t);
        Ok(())
    }
}

async fn respond(sock: &mut tokio::net::TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Error" };
    let msg = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = sock.write_all(msg.as_bytes()).await;
}

fn open_browser(url: &str) {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(cmd)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}
