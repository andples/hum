mod agent;
mod auth;
mod commands;
mod config;
mod core;
mod daemon;
mod errors;
mod history;
mod ipc;
mod keys;
mod mcp;
mod paths;
mod permit;
mod player;
mod skills;
mod spotify;
mod tools;
mod usage;
mod watchdog;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::config::{Config, Platform};
use crate::core::Core;

/// Spotify from the keyboard. `hum next`, `hum vol 40`, `hum "? kendrick studio albums playlist"`.
#[derive(Parser)]
#[command(version, about, allow_external_subcommands = true)]
struct Cli {
    /// Print JSON results.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a starter config to ~/.config/hum/config.toml.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Log in to Spotify in the browser.
    Login,
    /// Run the background daemon (socket server).
    Daemon,
    /// Run a command or free text (free text goes to the agent).
    Run { input: Vec<String> },
    /// Send text straight to the agent.
    Ask { input: Vec<String> },
    /// Autocomplete suggestions for partial input.
    Complete { input: Vec<String> },
    /// What's playing.
    Status,
    /// Spotify Connect devices.
    Devices,
    /// Your playlists.
    Playlists,
    /// Hotkey bindings for this platform.
    Keys {
        /// Print Hyprland bind lines.
        #[arg(long)]
        hyprland: bool,
        #[arg(long, value_parser = ["mac", "linux"])]
        platform: Option<String>,
    },
    /// Show the config (or its path).
    Config {
        #[arg(long)]
        path: bool,
    },
    /// Make a running daemon re-read its config.
    Reload,
    /// Forget the agent's follow-up conversation.
    Reset,
    /// Your skills (`/name` prompts in ~/.config/hum/skills).
    Skills,
    /// The agent's tools (names and descriptions), for writing skills.
    Tools,
    /// Recent commands and what came back.
    History {
        #[arg(short = 'n', default_value_t = 20)]
        limit: usize,
    },
    /// MCP server on stdio (for Claude Code / `claude -p`).
    Mcp,
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = real_main(cli).await {
        let full = format!("{e:#}");
        let label = errors::summary(&full);
        if label == full {
            eprintln!("hum: {full}");
        } else {
            eprintln!("hum: {label}\n  {full}");
        }
        std::process::exit(1);
    }
}

async fn real_main(cli: Cli) -> Result<()> {
    let json_out = cli.json;
    let Some(cmd) = cli.cmd else {
        return call(json_out, "status", json!({})).await;
    };
    match cmd {
        Cmd::Init { force } => {
            let path = paths::config_file();
            if path.exists() && !force {
                bail!("{} exists (use --force to overwrite)", path.display());
            }
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, config::TEMPLATE)?;
            println!("{}", path.display());
            Ok(())
        }
        Cmd::Login => {
            let core = Core::new(Config::load()?)?;
            let port = core.cfg.read().await.spotify.redirect_port;
            core.sp.auth.login(port).await?;
            let me = core.sp.me().await?;
            println!("Logged in as {}", me["display_name"].as_str().or(me["id"].as_str()).unwrap_or("?"));
            Ok(())
        }
        Cmd::Daemon => {
            let core = Arc::new(Core::new(Config::load()?)?);
            daemon::serve(core).await
        }
        Cmd::Mcp => {
            let core = Core::new(Config::load()?)?;
            mcp::serve(&core).await
        }
        Cmd::Run { input } | Cmd::External(input) => call(json_out, "run", json!({"input": input.join(" ")})).await,
        Cmd::Ask { input } => call(json_out, "ask", json!({"input": input.join(" ")})).await,
        Cmd::Complete { input } => call(json_out, "complete", json!({"input": input.join(" ")})).await,
        Cmd::Status => call(json_out, "status", json!({})).await,
        Cmd::Devices => call(json_out, "devices", json!({})).await,
        Cmd::Playlists => call(json_out, "playlists", json!({})).await,
        Cmd::Reload => call(json_out, "reload", json!({})).await,
        Cmd::Reset => call(json_out, "reset", json!({})).await,
        Cmd::Skills => call(json_out, "skills", json!({})).await,
        Cmd::Tools => {
            for t in tools::definitions() {
                println!("{:<22}{}", t["name"].as_str().unwrap_or(""), t["description"].as_str().unwrap_or(""));
            }
            Ok(())
        }
        Cmd::History { limit } => call(json_out, "history", json!({"limit": limit})).await,
        Cmd::Config { path } => {
            if path {
                println!("{}", paths::config_file().display());
            } else {
                println!("{}", toml::to_string_pretty(&Config::load()?)?);
            }
            Ok(())
        }
        Cmd::Keys { hyprland, platform } => {
            let platform = match platform.as_deref() {
                Some("mac") => Platform::Mac,
                Some("linux") => Platform::Linux,
                _ => Platform::current(),
            };
            let bindings = Config::load()?.effective_keys(platform);
            if hyprland {
                let exe = std::env::current_exe()?.display().to_string();
                print!("{}", keys::hyprland(&bindings, &exe));
            } else if json_out {
                println!("{}", serde_json::to_string_pretty(&bindings)?);
            } else {
                for (k, v) in bindings {
                    println!("{k:<20} {v}");
                }
            }
            Ok(())
        }
    }
}

/// Runs a protocol method through the daemon when one is listening, otherwise in-process.
async fn call(json_out: bool, method: &str, params: Value) -> Result<()> {
    let print_event = |ev: &Value| {
        if !json_out && let Some(d) = ev["detail"].as_str() {
            eprintln!("· {d}");
        }
    };
    let result = match ipc::connect().await {
        Some(stream) => ipc::request(stream, method, params, print_event).await?,
        None => {
            if matches!(method, "reload" | "reset") {
                bail!("no daemon running");
            }
            let core = Core::new(Config::load()?)?;
            let events = |ev: Value| print_event(&ev);
            let result = daemon::dispatch(&core, method, &params, &events).await;
            core.finish().await;
            result?
        }
    };
    if json_out {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    print_human(method, &result);
    Ok(())
}

fn print_human(method: &str, r: &Value) {
    match method {
        "run" | "ask" => println!("{}", r["message"].as_str().unwrap_or("")),
        "complete" => {
            for c in r["items"].as_array().into_iter().flatten() {
                println!(
                    "{:<40} {:<30} {}",
                    c["label"].as_str().unwrap_or(""),
                    c["detail"].as_str().unwrap_or(""),
                    c["replace"].as_str().unwrap_or("")
                );
            }
        }
        "status" => {
            if r.is_null() || r["item"].is_null() {
                println!("Nothing playing");
            } else {
                let icon = if r["is_playing"] == true { "▶" } else { "⏸" };
                println!(
                    "{icon} {} — {}  [{}]",
                    r["item"]["name"].as_str().unwrap_or("?"),
                    r["item"]["artists"].as_str().unwrap_or("?"),
                    r["device"]["name"].as_str().unwrap_or("?")
                );
            }
        }
        "devices" => {
            for d in r.as_array().into_iter().flatten() {
                let star = if d["active"] == true { "*" } else { " " };
                println!("{star} {:<30} {}", d["name"].as_str().unwrap_or("?"), d["type"].as_str().unwrap_or(""));
            }
        }
        "playlists" => {
            for p in r.as_array().into_iter().flatten() {
                println!("{:<40} {}", p["name"].as_str().unwrap_or("?"), p["uri"].as_str().unwrap_or(""));
            }
        }
        "skills" => {
            for k in r.as_array().into_iter().flatten() {
                println!(
                    "/{:<20} {:<32} {}",
                    k["name"].as_str().unwrap_or(""),
                    k["args"].as_str().unwrap_or(""),
                    k["description"].as_str().unwrap_or("")
                );
            }
        }
        "history" => {
            for e in r.as_array().into_iter().flatten().rev() {
                let mark = match e["kind"].as_str() {
                    Some("error") => "✗",
                    Some("agent") => "✦",
                    _ => "·",
                };
                println!("{mark} {:<40} {}", e["input"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or(""));
            }
        }
        "reload" => println!("Reloaded"),
        "reset" => println!("Reset"),
        _ => println!("{r}"),
    }
}
