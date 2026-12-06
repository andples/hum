//! Skills: prompts with named inputs, kept as Markdown files in `<config>/skills/`.
//!
//! ```text
//! ---
//! description: Play an album
//! args: (album) [repeat] [shuffle]
//! ---
//! Play the album the user names, from its first track. ...
//! ```
//!
//! `/play_album to pimp a butterfly shuffle` sends the body, the input list and the typed
//! text to the agent, which maps the text onto the inputs. `(x)` is required, `[x]` optional.
//! Files are read on every use, so edits apply without a reload.

use anyhow::{Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::paths;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Param {
    pub name: String,
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The input list as written, e.g. `(album) [repeat] [shuffle]`.
    pub args: String,
    pub params: Vec<Param>,
    #[serde(skip)]
    pub body: String,
}

pub fn dir() -> PathBuf {
    paths::config_dir().join("skills")
}

/// Every skill, sorted by name. A file that doesn't parse is skipped.
pub fn all() -> Vec<Skill> {
    all_in(&dir())
}

pub fn all_in(dir: &Path) -> Vec<Skill> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<Skill> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_str()?.to_string();
            parse(&name, &std::fs::read_to_string(&p).ok()?)
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn find(name: &str) -> Option<Skill> {
    all().into_iter().find(|s| s.name.eq_ignore_ascii_case(name))
}

/// Skill names are file names: letters, digits, `_` and `-`.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn parse(name: &str, text: &str) -> Option<Skill> {
    if !valid_name(name) {
        return None;
    }
    let (mut description, mut args, mut body) = (String::new(), String::new(), text);
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        let end = rest.find("\n---")?;
        for line in rest[..end].lines() {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim().trim_matches('"').to_string();
                match k.trim() {
                    "description" => description = v,
                    "args" => args = v,
                    _ => {}
                }
            }
        }
        body = rest[end + 4..].trim_start_matches(['-']);
    }
    Some(Skill { name: name.to_string(), description, params: params(&args), args, body: body.trim().to_string() })
}

/// `(album) [repeat] [shuffle]` → album (required), repeat, shuffle (optional).
pub fn params(args: &str) -> Vec<Param> {
    let mut out = Vec::new();
    let mut chars = args.chars().peekable();
    while let Some(c) = chars.next() {
        let (close, optional) = match c {
            '(' => (')', false),
            '[' => (']', true),
            _ => continue,
        };
        let name: String = chars.by_ref().take_while(|&x| x != close).collect();
        let name = name.trim().to_string();
        if !name.is_empty() {
            out.push(Param { name, optional });
        }
    }
    out
}

/// `/name rest` → (name, rest).
pub fn split(input: &str) -> Option<(&str, &str)> {
    let s = input.trim().strip_prefix('/')?;
    let (name, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    Some((name, rest.trim()))
}

/// The agent prompt for a skill run.
pub fn prompt(skill: &Skill, typed: &str) -> Result<String> {
    if typed.is_empty()
        && let Some(p) = skill.params.iter().find(|p| !p.optional)
    {
        bail!("/{} needs ({})", skill.name, p.name);
    }
    let mut s = format!("The user ran the skill /{}.\n\n{}\n", skill.name, skill.body.replace("{{input}}", typed));
    if !skill.params.is_empty() {
        s.push_str(&format!(
            "\nInputs, in order ((x) required, [x] optional): {}\nWhat the user typed after /{}: \"{}\"\n\
             Map that text onto the inputs. An optional input that isn't mentioned is off or unset.\n",
            skill.args, skill.name, typed
        ));
    } else if !typed.is_empty() {
        s.push_str(&format!("\nThe user added: \"{typed}\"\n"));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALBUM: &str = "---\ndescription: Play an album\nargs: (album) [repeat] [shuffle]\n---\nPlay {{input}} from the start.\n";

    #[test]
    fn parses_frontmatter_and_params() {
        let s = parse("play_album", ALBUM).unwrap();
        assert_eq!(s.description, "Play an album");
        assert_eq!(s.body, "Play {{input}} from the start.");
        assert_eq!(
            s.params,
            vec![
                Param { name: "album".into(), optional: false },
                Param { name: "repeat".into(), optional: true },
                Param { name: "shuffle".into(), optional: true },
            ]
        );
    }

    #[test]
    fn no_frontmatter_is_all_body() {
        let s = parse("vibe", "Play something calm.").unwrap();
        assert!(s.params.is_empty());
        assert_eq!(s.body, "Play something calm.");
        assert!(parse("bad name", "x").is_none());
    }

    #[test]
    fn prompt_needs_required_input() {
        let s = parse("play_album", ALBUM).unwrap();
        assert!(prompt(&s, "").is_err());
        let p = prompt(&s, "damn shuffle").unwrap();
        assert!(p.contains("Play damn shuffle from the start."));
        assert!(p.contains("\"damn shuffle\""));
        assert!(p.contains("(album) [repeat] [shuffle]"));
    }

    #[test]
    fn splits_input() {
        assert_eq!(split("/play_album  to pimp a butterfly "), Some(("play_album", "to pimp a butterfly")));
        assert_eq!(split("/vibe"), Some(("vibe", "")));
        assert_eq!(split("play"), None);
    }

    #[test]
    fn reads_a_folder() {
        let d = std::env::temp_dir().join(format!("hum-skills-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("play_album.md"), ALBUM).unwrap();
        std::fs::write(d.join("notes.txt"), "ignored").unwrap();
        let all = all_in(&d);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "play_album");
    }
}
