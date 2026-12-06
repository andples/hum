//! Socket protocol (docs/PROTOCOL.md): newline-delimited JSON over a Unix socket.
//!
//! request   {"id": 1, "method": "run", "params": {"input": "next"}}
//! event     {"id": 1, "event": {...}}            zero or more, before the reply
//! reply     {"id": 1, "ok": true, "result": ...} or {"id": 1, "ok": false, "error": "..."}

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::paths;

pub async fn connect() -> Option<UnixStream> {
    UnixStream::connect(paths::socket()).await.ok()
}

/// Sends one request on a fresh connection and waits for its reply.
pub async fn request(mut stream: UnixStream, method: &str, params: Value, on_event: impl Fn(&Value)) -> Result<Value> {
    let req = json!({"id": 1, "method": method, "params": params});
    stream.write_all(format!("{req}\n").as_bytes()).await?;
    let (r, _w) = stream.split();
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&line)?;
        if let Some(ev) = v.get("event") {
            on_event(ev);
            continue;
        }
        if v["ok"] == true {
            return Ok(v["result"].clone());
        }
        // The full text, when the daemon sent one; the CLI prints its own summary.
        let text = v["detail"].as_str().or(v["error"].as_str()).unwrap_or("daemon error");
        bail!("{text}");
    }
    Err(anyhow!("daemon closed the connection"))
}
