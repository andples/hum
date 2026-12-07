//! The agent: Claude with Spotify tools. Two backends:
//! - `api`: Messages API over raw HTTP (no official Rust SDK), loop runs here.
//! - `claude-cli`: `claude -p` with `hum mcp` as its only tool source (uses the CLI's login).

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::core::{Core, Events};
use crate::tools;
use crate::usage::Tally;

const API_VERSION: &str = "2026-10-21";
const MAX_STEPS: usize = 40;
const MAX_RESULT_CHARS: usize = 120_000;

pub const SYSTEM: &str = "\
You control the user's Spotify through tools. Requests come from a command bar or voice \
(voice transcripts can misspell names: search loosely). Do what was asked, then reply with one \
short plain-text line saying what happened, e.g. \"Playing HUMBLE. — Kendrick Lamar\" or \
\"Created “Kendrick Lamar — Studio Albums” (97 tracks)\". No preamble, no markdown.

How Spotify works here:
- Spotify-made playlists (Wrapped “Your Top Songs”, Daily Mix, Discover Weekly) and other people's \
playlist contents can't be read. For “top song(s) of last year” use top_items long_term (≈ the last \
12 months).
- There is no artist-top-tracks endpoint. For an artist's popular songs, search tracks with \
`artist:\"Name\"`; results come roughly in popularity order.
- Studio albums: artist_albums with groups [album], then drop live albums, compilations, remix and \
instrumental albums, soundtracks, and duplicate editions (clean/explicit, remaster, deluxe). Keep \
one edition per album, preferring the explicit standard one unless the user asks for deluxe. Check \
the album artist is the requested artist.
- Prefer album_uris over listing every track when adding whole albums.
- New playlists are private unless asked. Name them plainly.
- Don't remove, unlike or unfollow anything unless the request explicitly says so.
- If something is ambiguous, make the most likely choice and mention it in the reply. Ask a \
one-line question instead only when acting would clearly be wrong.
- If nothing is playing and playback is needed, play() wakes the user's default device.";

fn today() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86_400;
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

const ADVISOR_NOTE: &str = "\n\nYou have an advisor tool backed by a stronger model. Call it once, \
before your first other tool call, when the request needs judgment or many steps: building or \
editing a playlist, choosing music by taste or mood, sequencing, cleaning up. Don't call it for \
simple requests like playing, queueing or controlling one named thing.";

async fn system_prompt(core: &Core, advisor: bool) -> String {
    let extra = core.cfg.read().await.agent.instructions.clone();
    let mut base = if advisor { format!("{SYSTEM}{ADVISOR_NOTE}") } else { SYSTEM.to_string() };
    base.push_str(&skills_index(&crate::skills::all()));
    if extra.trim().is_empty() { base } else { format!("{base}\n\nUser preferences:\n{extra}") }
}

/// The user's skills, one line each, sorted (so the prompt cache holds until a skill changes).
pub fn skills_index(skills: &[crate::skills::Skill]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n\nThe user's skills: saved ways to do common requests. When a request matches one, even \
loosely or misspelled, call skill(name) first and follow its instructions instead of working it out \
yourself.",
    );
    for k in skills {
        s.push_str(&format!("\n- {}", k.name));
        if !k.args.is_empty() {
            s.push_str(&format!(" {}", k.args));
        }
        if !k.description.is_empty() {
            s.push_str(&format!(": {}", k.description));
        }
    }
    s
}

fn user_text(input: &str) -> String {
    format!("[today {}]\n{input}", today())
}

async fn api_key(core: &Core) -> Result<String> {
    let (cmd, env) = {
        let c = core.cfg.read().await;
        (c.agent.api_key_cmd.clone(), c.agent.api_key_env.clone())
    };
    if !cmd.trim().is_empty() {
        let out = tokio::process::Command::new("sh").arg("-c").arg(&cmd).output().await.context("running agent.api_key_cmd")?;
        if !out.status.success() {
            bail!("agent.api_key_cmd failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if key.is_empty() {
            bail!("agent.api_key_cmd printed nothing");
        }
        return Ok(key);
    }
    std::env::var(&env).map_err(|_| anyhow!("no Anthropic API key: set agent.api_key_cmd or ${env}"))
}

/// Models that accept server-side refusal fallbacks (`fallbacks: "default"`).
fn supports_fallbacks(model: &str) -> bool {
    matches!(model, "claude-opus-5-5" | "claude-opus-5" | "claude-fable-5-1" | "claude-sonnet-5-5")
}

/// Request body for one step. Pure, so it's testable.
pub fn request_body(model: &str, effort: &str, advisor: &str, system: &str, messages: &[Value]) -> Value {
    let mut tools = tools::definitions();
    if !advisor.is_empty() {
        tools.push(json!({
            "type": "advisor_20260301", "name": "advisor", "model": advisor,
            // Usually consulted once per request, so caching its prompt would only add the
            // write premium. Its reply is a plan, not prose: cap it.
            "max_uses": 2, "max_tokens": 1024
        }));
    }
    let mut body = json!({
        "model": model,
        "max_tokens": 16000,
        "system": [{"type": "text", "text": system}],
        "tools": tools,
        "messages": messages,
        "cache_control": {"type": "ephemeral"},
    });
    if !effort.is_empty() {
        body["output_config"] = json!({"effort": effort});
    }
    if supports_fallbacks(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Runs the tool loop. Appends to `messages` (append-only: thinking blocks are passed back unchanged).
/// Each model call is logged to the usage file; `spent` gets the run's total.
pub async fn run_api(core: &Core, messages: &mut Vec<Value>, input: &str, events: Events<'_>, spent: &mut Tally) -> Result<String> {
    let key = api_key(core).await?;
    let (model, effort, advisor) = {
        let c = core.cfg.read().await;
        (c.agent.model.clone(), c.agent.effort.clone(), c.agent.advisor.clone())
    };
    let system = system_prompt(core, !advisor.is_empty()).await;
    let mut betas = Vec::new();
    if supports_fallbacks(&model) {
        betas.push("server-side-fallback-2026-07-01");
    }
    if !advisor.is_empty() {
        betas.push("advisor-tool-2026-03-01");
    }
    let base = std::env::var("HUM_ANTHROPIC_BASE").unwrap_or_else(|_| "https://api.anthropic.com".into());
    let http = reqwest::Client::builder().timeout(Duration::from_secs(300)).build()?;

    messages.push(json!({"role": "user", "content": [{"type": "text", "text": user_text(input)}]}));
    for _ in 0..MAX_STEPS {
        let mut req = http
            .post(format!("{base}/v1/messages"))
            .header("x-api-key", &key)
            .header("anthropic-version", API_VERSION)
            .json(&request_body(&model, &effort, &advisor, &system, messages));
        if !betas.is_empty() {
            req = req.header("anthropic-beta", betas.join(","));
        }
        let resp = req.send().await.context("calling the Anthropic API")?;
        let status = resp.status();
        let v: Value = resp.json().await.context("reading the Anthropic API response")?;
        if v["usage"].is_object() {
            // A refusal fallback answers with another model; price what actually ran.
            let ran = v["model"].as_str().unwrap_or(&model);
            if std::env::var_os("HUM_DEBUG_USAGE").is_some() {
                eprintln!("usage {}", v["usage"]);
            }
            for (m, t) in Tally::from_response(ran, &v["usage"]) {
                core.usage.record("api", &m, &t);
                spent.add(&t);
            }
        }
        if !status.is_success() {
            let msg = v["error"]["message"].as_str().unwrap_or("unknown error");
            bail!("Anthropic API {}: {msg}", status.as_u16());
        }
        let content = v["content"].clone();
        let stop = v["stop_reason"].as_str().unwrap_or("").to_string();
        messages.push(json!({"role": "assistant", "content": content}));
        match stop.as_str() {
            "tool_use" => {
                let mut results = Vec::new();
                for block in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let name = block["name"].as_str().unwrap_or("");
                    let input = &block["input"];
                    events(json!({"type": "tool", "name": name, "detail": tools::describe(name, input)}));
                    let (text, is_error) = match tools::call(core, name, input).await {
                        Ok(out) => (truncate(serde_json::to_string(&out)?), false),
                        Err(e) => (format!("{e:#}"), true),
                    };
                    results.push(json!({"type": "tool_result", "tool_use_id": block["id"], "content": text, "is_error": is_error}));
                }
                messages.push(json!({"role": "user", "content": results}));
            }
            "pause_turn" => continue,
            "refusal" => bail!("the model declined this request"),
            _ => return Ok(final_text(&content)),
        }
    }
    bail!("gave up after {MAX_STEPS} steps")
}

fn truncate(mut s: String) -> String {
    if s.len() > MAX_RESULT_CHARS {
        let mut cut = MAX_RESULT_CHARS;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("…[truncated]");
    }
    s
}

pub fn final_text(content: &Value) -> String {
    let text: Vec<&str> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    let t = text.join("\n").trim().to_string();
    if t.is_empty() { "Done".into() } else { t }
}

/// `claude -p` with hum's MCP server. Single turn, no follow-up memory.
pub async fn run_claude_cli(core: &Core, input: &str, events: Events<'_>, spent: &mut Tally) -> Result<String> {
    let (claude, model) = {
        let c = core.cfg.read().await;
        (c.agent.claude_path.clone(), c.agent.model.clone())
    };
    let exe = std::env::current_exe()?;
    let mcp = json!({"mcpServers": {"hum": {"command": exe, "args": ["mcp"]}}}).to_string();
    let mut child = tokio::process::Command::new(&claude)
        .args(["-p", "--output-format", "stream-json", "--verbose"])
        .args(["--tools", ""])
        .args(["--strict-mcp-config", "--mcp-config", &mcp])
        .args(["--allowedTools", "mcp__hum"])
        .args(["--permission-mode", "dontAsk"])
        .arg("--no-session-persistence")
        .args(["--model", &model])
        .args(["--system-prompt", &system_prompt(core, false).await])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting `{claude}` (agent.claude_path)"))?;
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(user_text(input).as_bytes()).await?;
    }
    // Drain stderr concurrently so a chatty child can't block on a full pipe.
    let mut stderr = child.stderr.take().unwrap();
    let err_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut result: Option<(String, bool)> = None;
    while let Some(line) = lines.next_line().await? {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        match v["type"].as_str() {
            Some("assistant") => {
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let name = b["name"].as_str().unwrap_or("").trim_start_matches("mcp__hum__");
                    events(json!({"type": "tool", "name": name, "detail": tools::describe(name, &b["input"])}));
                }
            }
            Some("result") => {
                if v["usage"].is_object() {
                    let mut t = Tally::from_api(&model, &v["usage"]);
                    t.cost = v["total_cost_usd"].as_f64().unwrap_or(t.cost);
                    core.usage.record("claude-cli", &model, &t);
                    spent.add(&t);
                }
                result = Some((v["result"].as_str().unwrap_or("").to_string(), v["is_error"].as_bool().unwrap_or(false)));
            }
            _ => {}
        }
    }
    let status = child.wait().await?;
    match result {
        Some((text, false)) => Ok(if text.trim().is_empty() { "Done".into() } else { text.trim().to_string() }),
        Some((text, true)) => bail!("claude: {text}"),
        None => {
            let err = err_task.await.unwrap_or_default();
            bail!("claude exited ({status}) without a result: {}", err.trim())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_index_lists_name_args_description() {
        let k = crate::skills::parse("play_liked", "---\ndescription: Play your Liked Songs\nargs: [shuffle]\n---\nbody").unwrap();
        let s = skills_index(&[k]);
        assert!(s.contains("call skill(name)"));
        assert!(s.ends_with("\n- play liked [shuffle]: Play your Liked Songs"));
        assert!(!s.contains("body"));
        assert_eq!(skills_index(&[]), "");
    }

    #[test]
    fn date_format() {
        let d = today();
        assert_eq!(d.len(), 10);
        assert!(d.starts_with("20"));
    }

    #[test]
    fn body_shape() {
        let msgs = vec![json!({"role": "user", "content": "hi"})];
        let b = request_body("claude-opus-5-5", "low", "", "sys", &msgs);
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["fallbacks"], "default");
        assert!(b.get("thinking").is_none());
        assert!(b["tools"].as_array().unwrap().len() > 10);
        let h = request_body("claude-haiku-5-5", "", "claude-opus-5-5", "sys", &msgs);
        assert!(h.get("fallbacks").is_none());
        let last = h["tools"].as_array().unwrap().last().unwrap().clone();
        assert_eq!((last["name"].as_str(), last["model"].as_str()), (Some("advisor"), Some("claude-opus-5-5")));
        assert!(h.get("output_config").is_none());
    }

    #[test]
    fn text_extraction() {
        let c = json!([{"type": "thinking", "thinking": ""}, {"type": "text", "text": " Playing X "}]);
        assert_eq!(final_text(&c), "Playing X");
        assert_eq!(final_text(&json!([])), "Done");
    }
}
