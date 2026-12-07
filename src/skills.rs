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
//! A skill is named after its file with `_` and `-` read as spaces: `play_album.md` is
//! `play album`. Typing `play album to pimp a butterfly shuffle` (or `/play_album …`) sends the
//! body, the input list and the typed text to the agent, which maps the text onto the inputs.
//! `(x)` is required, `[x]` optional. A skill wins over a fixed command with the same first words.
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
    /// Words, as typed: `play album`.
    pub name: String,
    /// The file stem: `play_album`.
    pub file: String,
    pub description: String,
    /// The input list as written, e.g. `(album) [repeat] [shuffle]`.
    pub args: String,
    pub params: Vec<Param>,
    /// A built-in that runs instead of the agent (`run: play_album`). The body is still the
    /// agent's instructions when the built-in can't decide, and when free text finds the skill.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub run: String,
    /// Destructive actions this skill may take without the user saying so (`allow: [remove]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// The agent consults the advisor (a stronger model) on this skill (`advisor: true`).
    /// Nothing else does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub advisor: bool,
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

/// Skill file stems: letters, digits, spaces, `_` and `-`.
fn valid_name(name: &str) -> bool {
    name.chars().any(|c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
}

/// `play_album` → `play album`.
pub fn words(stem: &str) -> String {
    stem.split(['_', '-', ' ']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// Input folded for matching: no leading `/`, ASCII lower case, `_`/`-` as spaces. Byte offsets
/// line up with `input.trim().trim_start_matches('/')`.
pub fn fold(input: &str) -> String {
    input.trim().trim_start_matches('/').to_ascii_lowercase().replace(['_', '-'], " ")
}

/// The skill the input starts with (longest name wins) and the rest of the text.
pub fn matching(input: &str, skills: Vec<Skill>) -> Option<(Skill, &str)> {
    let raw = input.trim().trim_start_matches('/');
    let folded = fold(input);
    let mut skills = skills;
    skills.sort_by_key(|s| std::cmp::Reverse(s.name.len()));
    skills.into_iter().find_map(|s| {
        let n = s.name.len();
        let hit = folded == s.name || (folded.starts_with(&s.name) && folded.as_bytes().get(n) == Some(&b' '));
        hit.then(|| (s, raw[n..].trim()))
    })
}

pub fn find(input: &str) -> Option<(Skill, &str)> {
    matching(input, all())
}

pub fn parse(file: &str, text: &str) -> Option<Skill> {
    if !valid_name(file) {
        return None;
    }
    let (mut description, mut args, mut body) = (String::new(), String::new(), text);
    let (mut run, mut allow, mut advisor) = (String::new(), Vec::new(), false);
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        let end = rest.find("\n---")?;
        for line in rest[..end].lines() {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim().trim_matches('"').to_string();
                match k.trim() {
                    "description" => description = v,
                    "args" => args = v,
                    "run" => run = v,
                    "allow" => allow = list(&v),
                    "advisor" => advisor = v == "true",
                    _ => {}
                }
            }
        }
        body = rest[end + 4..].trim_start_matches(['-']);
    }
    Some(Skill { name: words(file), file: file.to_string(), description, params: params(&args), args, run, allow, advisor, body: body.trim().to_string() })
}

/// `[remove, unlike]` or `remove, unlike` → ["remove", "unlike"].
fn list(v: &str) -> Vec<String> {
    v.trim_matches(['[', ']'])
        .split(',')
        .map(|w| w.trim().trim_matches(['"', '\'']).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

const SHUFFLE_WORDS: &[&str] = &["shuffle", "shuffled", "random", "mix"];
const REPEAT_WORDS: &[&str] = &["repeat", "loop", "looped"];
/// Left behind once a flag is taken off the end: "damn on repeat", "damn and shuffle".
const JOINERS: &[&str] = &["on", "and", "with", "in", "then", "&"];

/// What a built-in needs from the typed text: the query, and the flags at its end.
#[derive(Debug, PartialEq, Default)]
pub struct Typed {
    pub query: String,
    pub shuffle: bool,
    pub repeat: bool,
}

/// Takes shuffle/repeat words off the end of the text. Only the end, so "Random Access
/// Memories" keeps its first word.
pub fn flags(text: &str) -> Typed {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let mut t = Typed::default();
    while let Some(w) = words.last() {
        let l = w.to_lowercase();
        let l = l.trim_matches(|c: char| !c.is_alphanumeric());
        if SHUFFLE_WORDS.contains(&l) {
            t.shuffle = true;
        } else if REPEAT_WORDS.contains(&l) {
            t.repeat = true;
        } else if (t.shuffle || t.repeat) && JOINERS.contains(&l) {
        } else {
            break;
        }
        words.pop();
    }
    t.query = words.join(" ");
    t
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

/// The agent prompt for a skill run.
pub fn prompt(skill: &Skill, typed: &str) -> Result<String> {
    if typed.is_empty()
        && let Some(p) = skill.params.iter().find(|p| !p.optional)
    {
        bail!("{} needs ({})", skill.name, p.name);
    }
    let mut s = format!("The user ran the skill “{}”.\n\n{}\n", skill.name, skill.body.replace("{{input}}", typed));
    if skill.advisor {
        s.push_str(&format!("\n{}\n", crate::agent::ADVISOR_ASK));
    }
    if !skill.params.is_empty() {
        s.push_str(&format!(
            "\nInputs, in order ((x) required, [x] optional): {}\nWhat the user typed after “{}”: \"{}\"\n\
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
        assert!(parse("bad/name", "x").is_none());
        assert_eq!(parse("Deep cuts", "x").unwrap().name, "deep cuts");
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
    fn matches_plain_words() {
        let all = || vec![parse("play_album", ALBUM).unwrap(), parse("play", "x").unwrap(), parse("whats-this", "x").unwrap()];
        let m = |i: &str| matching(i, all()).map(|(s, rest)| (s.file, rest.to_string()));
        assert_eq!(m("play album  to pimp a butterfly "), Some(("play_album".into(), "to pimp a butterfly".into())));
        assert_eq!(m("Play Album DAMN."), Some(("play_album".into(), "DAMN.".into())));
        assert_eq!(m("/play_album jay-z"), Some(("play_album".into(), "jay-z".into())));
        assert_eq!(m("play albums"), Some(("play".into(), "albums".into())));
        assert_eq!(m("whats this"), Some(("whats-this".into(), "".into())));
        assert_eq!(m("next"), None);
        assert_eq!(m("playlist gym"), None);
    }

    #[test]
    fn run_and_allow_keys() {
        let s = parse("clean_up", "---\nrun: play_album\nallow: [remove, Unlike]\n---\nbody").unwrap();
        assert_eq!(s.run, "play_album");
        assert_eq!(s.allow, vec!["remove", "unlike"]);
        assert!(parse("x", "body").unwrap().allow.is_empty());
    }

    #[test]
    fn advisor_only_when_asked() {
        let on = parse("my_taste", "---\nadvisor: true\n---\nLook.").unwrap();
        assert!(on.advisor);
        assert!(prompt(&on, "").unwrap().contains(crate::agent::ADVISOR_ASK));
        let off = parse("about_this", "---\ndescription: x\n---\nLook.").unwrap();
        assert!(!off.advisor);
        assert!(!prompt(&off, "").unwrap().contains("advisor"));
    }

    #[test]
    fn flag_words() {
        let t = |q: &str, s: bool, r: bool| Typed { query: q.into(), shuffle: s, repeat: r };
        assert_eq!(flags("damn shuffle"), t("damn", true, false));
        assert_eq!(flags("to pimp a butterfly on repeat"), t("to pimp a butterfly", false, true));
        assert_eq!(flags("damn shuffled and looped"), t("damn", true, true));
        assert_eq!(flags("Random Access Memories"), t("Random Access Memories", false, false));
        assert_eq!(flags("shuffle"), t("", true, false));
        assert_eq!(flags("in rainbows"), t("in rainbows", false, false));
        assert_eq!(flags(""), t("", false, false));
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
        assert_eq!(all[0].name, "play album");
    }
}
