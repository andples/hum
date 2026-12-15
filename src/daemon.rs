//! `hum daemon`: serves the socket protocol. Requests on one connection run concurrently.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::commands;
use crate::config::Platform;
use crate::core::Core;
use crate::paths;
use crate::spotify::{slim_device, slim_state};

pub async fn serve(core: Arc<Core>) -> Result<()> {
    let path = paths::socket();
    if let Some(dir) = path.parent() {
        paths::create_private_dir(dir)?;
    }
    // Only ever remove a stale socket, never some other file at that path.
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if let Ok(m) = std::fs::symlink_metadata(&path)
            && !m.file_type().is_socket()
        {
            anyhow::bail!("{} exists and isn't a socket", path.display());
        }
    }
    if path.exists() {
        if UnixStream::connect(&path).await.is_ok() {
            bail!("a hum daemon is already running on {}", path.display());
        }
        std::fs::remove_file(&path)?;
    }
    // Private from the moment it exists: the umask covers the gap before the chmod.
    // SAFETY: umask only sets the process's file mode mask; nothing else is creating files yet.
    let mask = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(mask) };
    let listener = listener.with_context(|| format!("binding {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    eprintln!("hum daemon listening on {}", path.display());

    let cleanup = path.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = std::fs::remove_file(&cleanup);
        std::process::exit(0);
    });
    #[cfg(unix)]
    {
        let cleanup = path.clone();
        tokio::spawn(async move {
            if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                s.recv().await;
                let _ = std::fs::remove_file(&cleanup);
                std::process::exit(0);
            }
        });
    }

    tokio::spawn(crate::player::run(core.clone()));
    tokio::spawn(crate::watchdog::run(core.clone()));
    loop {
        let stream = match listener.accept().await {
            Ok((s, _)) => s,
            Err(e) => {
                // EMFILE and the like pass; don't let them end the daemon.
                eprintln!("accept: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        let core = core.clone();
        tokio::spawn(async move {
            if let Err(e) = connection(core, stream).await {
                eprintln!("connection error: {e:#}");
            }
        });
    }
}

async fn connection(core: Arc<Core>, stream: UnixStream) -> Result<()> {
    let (r, mut w) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            if w.write_all(format!("{v}\n").as_bytes()).await.is_err() {
                break;
            }
        }
    });
    // Tells this connection's subscriptions that it closed.
    let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send(json!({"id": null, "ok": false, "error": format!("bad JSON: {e}")}));
                continue;
            }
        };
        if req["method"] == "subscribe" {
            tokio::spawn(subscription(core.clone(), tx.clone(), req["id"].clone(), closed_rx.clone()));
            continue;
        }
        let core = core.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let id = req["id"].clone();
            let ev_tx = tx.clone();
            let ev_id = id.clone();
            let events = move |ev: Value| {
                let _ = ev_tx.send(json!({"id": ev_id, "event": ev}));
            };
            // Its own task, so a panic becomes an error reply instead of a request left hanging.
            let task = tokio::spawn(async move {
                let method = req["method"].as_str().unwrap_or("");
                dispatch(&core, method, &req["params"], &events).await
            });
            let result = task.await.unwrap_or_else(|e| Err(anyhow::anyhow!("hum crashed on this request: {e}")));
            let reply = match result {
                Ok(result) => json!({"id": id, "ok": true, "result": result}),
                Err(e) => {
                    // `error` is a short label; `detail` the full text, when they differ.
                    let full = format!("{e:#}");
                    let label = crate::errors::summary(&full);
                    if label == full {
                        json!({"id": id, "ok": false, "error": label})
                    } else {
                        json!({"id": id, "ok": false, "error": label, "detail": full})
                    }
                }
            };
            let _ = tx.send(reply);
        });
    }
    let _ = closed_tx.send(true);
    drop(tx);
    let _ = writer.await;
    Ok(())
}

/// `subscribe`: a `state` event now (once there is one) and on every change, until the
/// connection closes. The request never completes.
async fn subscription(core: Arc<Core>, tx: mpsc::UnboundedSender<Value>, id: Value, mut closed: tokio::sync::watch::Receiver<bool>) {
    let mut sub = core.hub.subscribe();
    loop {
        let snap = sub.rx.borrow_and_update().clone();
        if core.hub.ready.load(std::sync::atomic::Ordering::Relaxed)
            && tx.send(json!({"id": id, "event": crate::player::event(&snap)})).is_err()
        {
            return;
        }
        tokio::select! {
            r = sub.rx.changed() => if r.is_err() { return },
            _ = closed.changed() => return,
        }
    }
}

/// True when this request is an automatic resume to refuse. A recorded request unlocks.
fn speakers_guard(core: &Core, method: &str, input: &str, recorded: bool) -> Result<bool> {
    use std::sync::atomic::Ordering::Relaxed;
    if recorded {
        use commands::Cmd::*;
        if matches!(
            commands::parse(input),
            Some(Pause | Toggle | Device(_) | PlayUri(_) | PlaySearch(_) | Playlist(_))
        ) {
            core.recovery_off.store(true, Relaxed);
        }
        core.speakers_locked.store(false, Relaxed);
        return Ok(false);
    }
    let resume = method == "run" && matches!(commands::parse(input), Some(commands::Cmd::Resume | commands::Cmd::Toggle));
    Ok(resume && core.speakers_locked.load(Relaxed))
}

/// Every protocol method. Also used by the CLI without a daemon.
pub async fn dispatch(core: &Core, method: &str, params: &Value, events: &(dyn Fn(Value) + Send + Sync)) -> Result<Value> {
    let result = dispatch_inner(core, method, params, events).await;
    // Anything that may have changed the player: subscribers hear about it soon.
    if matches!(method, "run" | "ask" | "headphones_left" | "handoff" | "come_back" | "make_room" | "give_back_room") {
        core.hub.poke();
    }
    result
}

async fn dispatch_inner(core: &Core, method: &str, params: &Value, events: &(dyn Fn(Value) + Send + Sync)) -> Result<Value> {
    let input = || params["input"].as_str().unwrap_or("").to_string();
    Ok(match method {
        "focus" => {
            core.hub.focus(params["open"] == true);
            json!({"focus": params["open"] == true})
        }
        "subscribe" => bail!("subscribe needs the daemon"),
        "ping" => json!({
            "version": env!("CARGO_PKG_VERSION"),
            "spotify_requests": core.sp.requests.load(std::sync::atomic::Ordering::Relaxed),
        }),
        "run" | "ask" => {
            // Keep the agent's steps for the history.
            let tools = std::sync::Mutex::new(Vec::<String>::new());
            let record = |ev: Value| {
                if let Some(d) = ev["detail"].as_str() {
                    tools.lock().unwrap().push(d.to_string());
                }
                events(ev);
            };
            let text = input();
            // The speakers stay locked after headphones left: an automatic resume (the app's
            // unrecorded `play`) is refused; anything the user issues unlocks them.
            if speakers_guard(core, method, &text, params["record"] != false)? {
                return Ok(serde_json::to_value(commands::Outcome::cmd("Not resumed: headphones disconnected"))?);
            }
            let result = if method == "run" { core.run(&text, &record).await } else { core.ask(&text, &record).await };
            let tools = tools.into_inner().unwrap();
            // `"record": false`: a front end's live updates (a volume slider) stay out of history.
            if params["record"] == false {
                return Ok(serde_json::to_value(result?)?);
            }
            match result {
                Ok(o) => {
                    let extra = if o.data["usage"].is_null() { Value::Null } else { json!({"usage": o.data["usage"].clone()}) };
                    core.history.add(&text, o.kind, &o.message, tools, extra);
                    serde_json::to_value(o)?
                }
                Err(e) => {
                    let full = format!("{e:#}");
                    let label = crate::errors::summary(&full);
                    let detail = if label == full { Value::Null } else { json!({"detail": full}) };
                    core.history.add(&text, "error", &label, tools, detail);
                    return Err(e);
                }
            }
        }
        "headphones_left" => core.headphones_left().await?,
        "handoff" => core.handoff(params["reason"].as_str().unwrap_or("away"), params["was_playing"] == true).await?,
        "come_back" => core.come_back(params["reason"].as_str().unwrap_or("unlock")).await?,
        "make_room" => core.make_room().await?,
        "give_back_room" => core.give_back_room().await?,
        "skills" => json!(crate::skills::all()),
        "history" => json!(core.history.recent(params["limit"].as_u64().unwrap_or(50) as usize)),
        "complete" => json!({"items": commands::complete(core, &input()).await?}),
        "status" => core.sp.state().await?.map(|s| slim_state(&s)).unwrap_or(Value::Null),
        // Always fresh: the Mac app polls this to see a restarted player come back.
        "devices" => {
            core.sp.player_changed();
            json!(core.sp.devices().await?.iter().map(slim_device).collect::<Vec<_>>())
        }
        "playlists" => json!(core.playlists().await?),
        "keys" => {
            let platform = match params["platform"].as_str() {
                Some("mac") => Platform::Mac,
                Some("linux") => Platform::Linux,
                _ => Platform::current(),
            };
            json!({"bindings": core.cfg.read().await.effective_keys(platform)})
        }
        "config" => serde_json::to_value(&*core.cfg.read().await)?,
        "reload" => {
            core.reload().await?;
            json!({"reloaded": true})
        }
        "reset" => {
            core.reset().await;
            json!({"reset": true})
        }
        other => bail!("unknown method: {other}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn speakers_guard_refuses_automatic_resumes_until_the_user_acts() {
        let core = Core::new(crate::config::Config::default()).unwrap();
        assert!(!speakers_guard(&core, "run", "play", false).unwrap(), "not locked: allowed");
        core.speakers_locked.store(true, Relaxed);
        assert!(speakers_guard(&core, "run", "play", false).unwrap());
        assert!(speakers_guard(&core, "run", "toggle", false).unwrap());
        assert!(!speakers_guard(&core, "run", "vol 40", false).unwrap(), "the volume slider still works");
        assert!(!speakers_guard(&core, "run", "device hum", false).unwrap());
        assert!(core.speakers_locked.load(Relaxed), "unrecorded requests don't unlock");
        assert!(!speakers_guard(&core, "run", "play", true).unwrap(), "the user's play goes through");
        assert!(!core.speakers_locked.load(Relaxed));
    }
}
