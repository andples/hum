//! Spotify tools for the agent. One definition list, used by the API loop and the MCP server.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::HashSet;

use crate::commands;
use crate::core::Core;
use crate::spotify::{self, slim_album, slim_artist, slim_device, slim_playlist, slim_state, slim_track, to_uri};

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "input_schema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }
    })
}

fn uris_schema(desc: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": desc})
}

/// Anthropic tool definitions (`input_schema`). MCP renames the key to `inputSchema`.
pub fn definitions() -> Vec<Value> {
    vec![
        tool("now_playing", "Current playback: track, device, shuffle/repeat, progress. Null if nothing is active.", json!({}), &[]),
        tool(
            "search",
            "Search the Spotify catalogue. Spotify returns at most 10 per type per call; use offset for more. Supports field filters in the query: artist:, album:, track:, year:1990-1999, genre:.",
            json!({
                "query": {"type": "string"},
                "types": {"type": "array", "items": {"type": "string", "enum": ["track", "album", "artist", "playlist"]}, "description": "Default [track]."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 10},
                "offset": {"type": "integer", "minimum": 0}
            }),
            &["query"],
        ),
        tool(
            "artist_albums",
            "All releases by an artist (every page), newest first. Includes album_type and total_tracks. Duplicate editions (deluxe, explicit/clean, remaster) appear as separate albums.",
            json!({
                "artist": {"type": "string", "description": "Artist URI or id."},
                "groups": {"type": "array", "items": {"type": "string", "enum": ["album", "single", "appears_on", "compilation"]}, "description": "Default [album]."}
            }),
            &["artist"],
        ),
        tool(
            "album_tracks",
            "An album's details and full track list in order.",
            json!({"album": {"type": "string", "description": "Album URI or id."}}),
            &["album"],
        ),
        tool(
            "top_items",
            "The user's most-played tracks or artists. time_range: short_term ≈ last 4 weeks, medium_term ≈ last 6 months, long_term ≈ last year. There is no per-calendar-year data.",
            json!({
                "kind": {"type": "string", "enum": ["tracks", "artists"]},
                "time_range": {"type": "string", "enum": ["short_term", "medium_term", "long_term"]},
                "limit": {"type": "integer", "minimum": 1, "maximum": 50}
            }),
            &["kind", "time_range"],
        ),
        tool("recently_played", "Tracks the user played recently, newest first.", json!({"limit": {"type": "integer", "minimum": 1, "maximum": 50}}), &[]),
        tool(
            "liked_tracks",
            "A page of the user's Liked Songs, most recently liked first, with added_at. To play Liked Songs use play_liked instead.",
            json!({"limit": {"type": "integer", "minimum": 1, "maximum": 50}, "offset": {"type": "integer", "minimum": 0}}),
            &[],
        ),
        tool("my_playlists", "The user's playlists (owned and followed). `mine` marks ones the user owns or collaborates on; only those can be read or edited.", json!({}), &[]),
        tool(
            "playlist_tracks",
            "Tracks in a playlist the user owns or collaborates on. Other playlists (including Spotify-made ones like Wrapped, Daily Mix, Discover Weekly) cannot be read.",
            json!({"playlist": {"type": "string", "description": "Playlist URI or id."}, "limit": {"type": "integer", "minimum": 1, "maximum": 2000}}),
            &["playlist"],
        ),
        tool(
            "create_playlist",
            "Create a playlist and optionally fill it. album_uris are expanded to their tracks in album order and appended after uris.",
            json!({
                "name": {"type": "string"},
                "description": {"type": "string"},
                "public": {"type": "boolean", "description": "Default false."},
                "uris": uris_schema("Track URIs, in order."),
                "album_uris": uris_schema("Album URIs whose tracks to add, in order.")
            }),
            &["name"],
        ),
        tool(
            "edit_playlist",
            "Rename a playlist the user owns, change its description, or make it public or private. Returns the playlist as Spotify now reports it.",
            json!({
                "playlist": {"type": "string", "description": "Playlist URI or id."},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "public": {"type": "boolean"}
            }),
            &["playlist"],
        ),
        tool(
            "add_to_playlist",
            "Append tracks and/or whole albums to a playlist the user owns or collaborates on. Skips tracks already in it unless allow_duplicates.",
            json!({
                "playlist": {"type": "string"},
                "uris": uris_schema("Track URIs."),
                "album_uris": uris_schema("Album URIs whose tracks to add, in order."),
                "allow_duplicates": {"type": "boolean"}
            }),
            &["playlist"],
        ),
        tool(
            "remove_from_playlist",
            "Remove tracks (every occurrence) from a playlist the user owns. Only when the user explicitly asked to remove.",
            json!({"playlist": {"type": "string"}, "uris": uris_schema("Track URIs.")}),
            &["playlist", "uris"],
        ),
        tool(
            "play",
            "Start playback. Give either uris (tracks, played as a list) or context_uri (album, playlist or artist). offset_uri starts at a track inside the context. With nothing, resumes.",
            json!({
                "uris": uris_schema("Track URIs."),
                "context_uri": {"type": "string"},
                "offset_uri": {"type": "string"},
                "shuffle": {"type": "boolean", "description": "Set shuffle before starting."}
            }),
            &[],
        ),
        tool(
            "play_liked",
            "Play the user's Liked Songs (all of them, newest first, or shuffled). Fetches them itself and returns only the count.",
            json!({"shuffle": {"type": "boolean"}}),
            &[],
        ),
        tool(
            "skill",
            "The full instructions of one of the user's skills (listed in the system prompt). Follow them.",
            json!({"name": {"type": "string"}}),
            &["name"],
        ),
        tool(
            "control",
            "Playback control. value: volume percent for `volume`, seconds for `seek`.",
            json!({
                "action": {"type": "string", "enum": ["pause", "resume", "next", "previous", "shuffle_on", "shuffle_off", "repeat_off", "repeat_track", "repeat_context", "volume", "seek"]},
                "value": {"type": "integer"}
            }),
            &["action"],
        ),
        tool("queue", "Add tracks to the play queue, in order.", json!({"uris": uris_schema("Track URIs.")}), &["uris"]),
        tool("get_queue", "What's playing and the next tracks in the queue.", json!({}), &[]),
        tool("devices", "Spotify Connect devices that are online.", json!({}), &[]),
        tool(
            "transfer_playback",
            "Move playback to a device.",
            json!({"device": {"type": "string", "description": "Device id or name."}, "play": {"type": "boolean"}}),
            &["device"],
        ),
        tool(
            "library",
            "Liked Songs / saved albums / followed artists and playlists. save = like/save/follow, remove = unlike/unsave/unfollow (only when asked), check = which are saved.",
            json!({"action": {"type": "string", "enum": ["save", "remove", "check"]}, "uris": uris_schema("Track, album, artist or playlist URIs.")}),
            &["action", "uris"],
        ),
    ]
}

/// One-line human summary of a tool call, for progress display.
pub fn describe(name: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| input[k].as_array().map(|a| a.len()).unwrap_or(0);
    match name {
        "search" => format!("search “{}”", s("query")),
        "artist_albums" => "artist albums".into(),
        "album_tracks" => "album tracks".into(),
        "top_items" => format!("top {} ({})", s("kind"), s("time_range").replace("_term", "")),
        "create_playlist" => format!("create “{}”", s("name")),
        "add_to_playlist" => format!("add {} tracks, {} albums", n("uris"), n("album_uris")),
        "remove_from_playlist" => format!("remove {} tracks", n("uris")),
        "control" => s("action").replace('_', " "),
        "library" => format!("{} {}", s("action"), n("uris")),
        _ => name.replace('_', " "),
    }
}

fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .map(|s| to_uri(s).unwrap_or_else(|| s.to_string()))
        .collect()
}

fn list_of(v: &Value, key: &str, default: &str) -> String {
    let xs: Vec<&str> = v[key].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    if xs.is_empty() { default.to_string() } else { xs.join(",") }
}

async fn expand_albums(core: &Core, albums: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for a in albums {
        for t in core.sp.album_tracks(a).await? {
            if let Some(u) = t["uri"].as_str() {
                out.push(u.to_string());
            }
        }
    }
    Ok(out)
}

/// Runs a tool. Errors become `is_error` tool results, so the model can recover.
pub async fn call(core: &Core, name: &str, input: &Value, permit: &crate::permit::Permit) -> Result<Value> {
    permit.check(name, input).map_err(|e| anyhow!(e))?;
    let sp = &core.sp;
    let ok = || Ok(json!({"ok": true}));
    match name {
        "now_playing" => Ok(sp.state().await?.map(|s| slim_state(&s)).unwrap_or(Value::Null)),
        "search" => {
            let types = list_of(input, "types", "track");
            let r = sp
                .search(
                    input["query"].as_str().ok_or_else(|| anyhow!("query required"))?,
                    &types,
                    input["limit"].as_u64().unwrap_or(10) as u32,
                    input["offset"].as_u64().unwrap_or(0) as u32,
                )
                .await?;
            let mut out = serde_json::Map::new();
            for (key, f) in [
                ("tracks", slim_track as fn(&Value) -> Value),
                ("albums", slim_album),
                ("artists", slim_artist),
                ("playlists", slim_playlist),
            ] {
                if r[key].is_object() {
                    let items: Vec<Value> = arr(&r[key]["items"]).iter().filter(|v| v.is_object()).map(f).collect();
                    out.insert(key.into(), json!({"total": r[key]["total"], "items": items}));
                }
            }
            Ok(Value::Object(out))
        }
        "artist_albums" => {
            let artist = input["artist"].as_str().ok_or_else(|| anyhow!("artist required"))?;
            let groups = list_of(input, "groups", "album");
            let albums = sp.artist_albums(artist, &groups, 300).await?;
            Ok(json!(albums.iter().map(slim_album).collect::<Vec<_>>()))
        }
        "album_tracks" => {
            let id = input["album"].as_str().ok_or_else(|| anyhow!("album required"))?;
            let album = sp.album(id).await?;
            let tracks = sp.album_tracks(id).await?;
            let mut a = slim_album(&album);
            a["tracks"] = json!(tracks.iter().map(slim_track).collect::<Vec<_>>());
            Ok(a)
        }
        "top_items" => {
            let kind = input["kind"].as_str().unwrap_or("tracks");
            let items = sp
                .top(kind, input["time_range"].as_str().unwrap_or("medium_term"), input["limit"].as_u64().unwrap_or(20) as usize)
                .await?;
            let f = if kind == "artists" { slim_artist } else { slim_track };
            Ok(json!(items.iter().map(f).collect::<Vec<_>>()))
        }
        "recently_played" => {
            let items = sp.recently_played(input["limit"].as_u64().unwrap_or(20) as u32).await?;
            Ok(json!(items
                .iter()
                .map(|i| {
                    let mut t = slim_track(&i["track"]);
                    t["played_at"] = i["played_at"].clone();
                    t
                })
                .collect::<Vec<_>>()))
        }
        "liked_tracks" => {
            let items = sp
                .saved_tracks(input["limit"].as_u64().unwrap_or(50) as usize, input["offset"].as_u64().unwrap_or(0) as usize)
                .await?;
            Ok(json!(items
                .iter()
                .map(|i| {
                    let mut t = slim_track(&i["track"]);
                    t["added_at"] = i["added_at"].clone();
                    t
                })
                .collect::<Vec<_>>()))
        }
        "my_playlists" => {
            let me = core.me_id().await?;
            core.invalidate_playlists().await;
            let ps = core.playlists().await?;
            Ok(json!(ps
                .into_iter()
                .map(|mut p| {
                    p["mine"] = json!(p["owner_id"] == me.as_str() || p["collaborative"] == true);
                    p
                })
                .collect::<Vec<_>>()))
        }
        "playlist_tracks" => {
            let id = input["playlist"].as_str().ok_or_else(|| anyhow!("playlist required"))?;
            let items = sp.playlist_items(id, input["limit"].as_u64().unwrap_or(500) as usize).await?;
            Ok(json!(items
                .iter()
                .map(spotify::playlist_item_track)
                .filter(|t| t.is_object())
                .map(slim_track)
                .collect::<Vec<_>>()))
        }
        "create_playlist" => {
            let name = input["name"].as_str().ok_or_else(|| anyhow!("name required"))?;
            // Albums first: a bad album URI then fails before an empty playlist is left behind.
            let mut uris = strings(&input["uris"]);
            uris.extend(expand_albums(core, &strings(&input["album_uris"])).await?);
            let p = sp
                .create_playlist(name, input["description"].as_str().unwrap_or(""), input["public"].as_bool().unwrap_or(false))
                .await?;
            let uri = p["uri"].as_str().ok_or_else(|| anyhow!("created playlist has no uri"))?.to_string();
            sp.playlist_add(&uri, &uris).await?;
            core.invalidate_playlists().await;
            Ok(json!({"uri": uri, "name": name, "tracks_added": uris.len()}))
        }
        "edit_playlist" => {
            let id = input["playlist"].as_str().ok_or_else(|| anyhow!("playlist required"))?;
            sp.update_playlist(id, input["name"].as_str(), input["description"].as_str(), input["public"].as_bool())
                .await?;
            core.invalidate_playlists().await;
            Ok(spotify::slim_playlist(&sp.playlist(id).await?))
        }
        "add_to_playlist" => {
            let pl = input["playlist"].as_str().ok_or_else(|| anyhow!("playlist required"))?;
            let mut uris = strings(&input["uris"]);
            uris.extend(expand_albums(core, &strings(&input["album_uris"])).await?);
            let mut skipped = 0;
            if !input["allow_duplicates"].as_bool().unwrap_or(false) {
                let mut seen: HashSet<String> = sp
                    .playlist_items(pl, 10_000)
                    .await?
                    .iter()
                    .filter_map(|i| spotify::playlist_item_track(i)["uri"].as_str().map(String::from))
                    .collect();
                let before = uris.len();
                uris.retain(|u| seen.insert(u.clone()));
                skipped = before - uris.len();
            }
            sp.playlist_add(pl, &uris).await?;
            core.invalidate_playlists().await;
            Ok(json!({"added": uris.len(), "skipped_duplicates": skipped}))
        }
        "remove_from_playlist" => {
            let pl = input["playlist"].as_str().ok_or_else(|| anyhow!("playlist required"))?;
            let uris = strings(&input["uris"]);
            sp.playlist_remove(pl, &uris).await?;
            core.invalidate_playlists().await;
            Ok(json!({"removed": uris.len()}))
        }
        "play" => {
            let uris = strings(&input["uris"]);
            let ctx = input["context_uri"].as_str().map(|s| to_uri(s).unwrap_or_else(|| s.to_string()));
            let offset = input["offset_uri"].as_str().map(|u| json!({"uri": to_uri(u).unwrap_or_else(|| u.to_string())}));
            if uris.is_empty() && ctx.is_none() {
                sp.play(None, None, None).await?;
            } else if let Some(ctx) = ctx {
                // A context wins; Spotify refuses a request with both.
                sp.play(Some(&ctx), None, offset).await?;
            } else if uris.len() == 1 {
                core.play_track(&uris[0], None).await?;
            } else {
                core.play_tracks(uris, input["offset_uri"].as_str().map(|u| to_uri(u).unwrap_or_else(|| u.to_string()))).await?;
            }
            // After play: loading a new context resets shuffle on some players (spotifyd).
            if let Some(on) = input["shuffle"].as_bool()
                && sp.shuffle(on).await.is_err()
            {
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                sp.shuffle(on).await?;
            }
            ok()
        }
        "play_liked" => {
            let n = core.play_liked(input["shuffle"].as_bool().unwrap_or(false)).await?;
            Ok(json!({"tracks": n}))
        }
        "skill" => {
            let name = input["name"].as_str().unwrap_or("");
            let s = crate::skills::all()
                .into_iter()
                .find(|s| s.name.eq_ignore_ascii_case(name) || s.file.eq_ignore_ascii_case(name))
                .ok_or_else(|| anyhow!("no skill “{name}”"))?;
            let instructions = if s.advisor { format!("{}\n\n{}", s.body, crate::agent::ADVISOR_ASK) } else { s.body };
            Ok(json!({"name": s.name, "args": s.args, "instructions": instructions}))
        }
        "control" => {
            let v = input["value"].as_i64();
            match input["action"].as_str().unwrap_or("") {
                "pause" => sp.pause().await?,
                "resume" => sp.play(None, None, None).await?,
                "next" => sp.next().await?,
                "previous" => sp.previous().await?,
                "shuffle_on" => sp.shuffle(true).await?,
                "shuffle_off" => sp.shuffle(false).await?,
                "repeat_off" => sp.repeat("off").await?,
                "repeat_track" => sp.repeat("track").await?,
                "repeat_context" => sp.repeat("context").await?,
                "volume" => sp.volume(v.ok_or_else(|| anyhow!("value required"))?.clamp(0, 100) as u8).await?,
                "seek" => sp.seek((v.ok_or_else(|| anyhow!("value required"))?.clamp(0, 86_400) as u64) * 1000).await?,
                other => bail!("unknown action {other}"),
            }
            ok()
        }
        "queue" => {
            let uris = strings(&input["uris"]);
            for u in &uris {
                sp.queue_add(u).await?;
            }
            Ok(json!({"queued": uris.len()}))
        }
        "get_queue" => {
            let q = sp.queue().await?;
            Ok(json!({
                "current": if q["currently_playing"].is_object() { slim_track(&q["currently_playing"]) } else { Value::Null },
                "next": arr(&q["queue"]).iter().take(20).map(slim_track).collect::<Vec<_>>(),
            }))
        }
        "devices" => Ok(json!(sp.devices().await?.iter().map(slim_device).collect::<Vec<_>>())),
        "transfer_playback" => {
            let want = input["device"].as_str().ok_or_else(|| anyhow!("device required"))?;
            let devices = sp.devices().await?;
            let target = match devices.iter().find(|d| d["id"] == want) {
                Some(d) => d.clone(),
                None => match commands::pick(&devices, want) {
                    commands::Resolved::One(d) => d,
                    commands::Resolved::Many(names) => bail!("ambiguous device: {}", names.join(", ")),
                    commands::Resolved::None => bail!("no device matching '{want}'"),
                },
            };
            let id = target["id"].as_str().ok_or_else(|| anyhow!("device has no id"))?.to_string();
            sp.transfer(&id, input["play"].as_bool().unwrap_or(true)).await?;
            ok()
        }
        "library" => {
            let uris = strings(&input["uris"]);
            match input["action"].as_str().unwrap_or("") {
                "save" => sp.library_save(&uris).await?,
                "remove" => sp.library_remove(&uris).await?,
                "check" => {
                    let flags = sp.library_contains(&uris).await?;
                    return Ok(json!(uris.iter().zip(flags).map(|(u, f)| json!({"uri": u, "saved": f})).collect::<Vec<_>>()));
                }
                other => bail!("unknown action {other}"),
            }
            ok()
        }
        other => bail!("unknown tool {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_are_well_formed() {
        let defs = definitions();
        let mut names = HashSet::new();
        for d in &defs {
            let name = d["name"].as_str().unwrap();
            assert!(names.insert(name.to_string()), "duplicate {name}");
            assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            assert!(!d["description"].as_str().unwrap().is_empty());
            let props = d["input_schema"]["properties"].as_object().unwrap();
            for r in d["input_schema"]["required"].as_array().unwrap() {
                assert!(props.contains_key(r.as_str().unwrap()), "{name}: required {r} not in properties");
            }
        }
        assert!(defs.len() >= 15);
    }

    #[test]
    fn uri_lists_accept_urls() {
        let v = json!(["https://open.spotify.com/track/abc", "spotify:track:def"]);
        assert_eq!(strings(&v), vec!["spotify:track:abc", "spotify:track:def"]);
    }
}
