//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0), tools only.
//! Used by the `claude-cli` backend, and usable from Claude Code: `claude mcp add hum -- hum mcp`.

use anyhow::Result;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::core::Core;
use crate::tools;

const PROTOCOL: &str = "2025-06-18";

pub async fn serve(core: &Core) -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(core, &msg).await,
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
        };
        if let Some(r) = reply {
            out.write_all(format!("{r}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

/// One JSON-RPC message in, at most one reply out (notifications get none).
pub async fn handle(core: &Core, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let params = &msg["params"];
    let result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => Ok(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "hum", "version": env!("CARGO_PKG_VERSION")},
            "instructions": crate::agent::SYSTEM,
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::definitions().into_iter().map(|mut t| {
            let schema = t["input_schema"].take();
            let o = t.as_object_mut().unwrap();
            o.remove("input_schema");
            o.insert("inputSchema".into(), schema);
            t
        }).collect::<Vec<_>>()})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let args = if params["arguments"].is_object() { params["arguments"].clone() } else { json!({}) };
            Ok(match tools::call(core, name, &args).await {
                Ok(v) => json!({"content": [{"type": "text", "text": v.to_string()}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true}),
            })
        }
        m => Err(json!({"code": -32601, "message": format!("method not found: {m}")})),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[tokio::test]
    async fn protocol() {
        let core = Core::new(Config::default()).unwrap();
        let init = handle(&core, &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).await.unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(handle(&core, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await.is_none());
        let list = handle(&core, &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).await.unwrap();
        let t0 = &list["result"]["tools"][0];
        assert!(t0["inputSchema"].is_object());
        assert!(t0.get("input_schema").is_none());
        let bad = handle(&core, &json!({"jsonrpc":"2.0","id":3,"method":"nope"})).await.unwrap();
        assert_eq!(bad["error"]["code"], -32601);
        let unknown = handle(&core, &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"zzz"}})).await.unwrap();
        assert_eq!(unknown["result"]["isError"], true);
    }
}
