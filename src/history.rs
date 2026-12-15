//! What was run and what came back, newest last, in `<state>/history.jsonl`.
//! Shared by the daemon and the CLI; the app shows it in the command bar.

use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths;

const KEEP: usize = 500;

pub struct History {
    path: PathBuf,
    entries: Mutex<Option<Vec<Value>>>,
}

impl Default for History {
    fn default() -> Self {
        Self::at(paths::state_dir().join("history.jsonl"))
    }
}

impl History {
    pub fn at(path: PathBuf) -> Self {
        History { path, entries: Mutex::new(None) }
    }

    fn load(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let lines = text.lines().count();
        let mut v: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if v.len() > KEEP {
            v.drain(..v.len() - KEEP);
        }
        // Grown past twice the limit (a daemon that restarts often never compacts): trim it now.
        if lines > KEEP * 2 {
            self.rewrite(&v);
        }
        v
    }

    fn rewrite(&self, entries: &[Value]) {
        let body: String = entries.iter().map(|e| format!("{e}\n")).collect();
        let _ = paths::write_private(&self.path, body.as_bytes());
    }

    /// Records one run. `kind` is command | agent | error; `tools` are the agent's steps.
    /// `extra` is merged in: the agent run's `{"usage": …}`, or an error's `{"detail": …}`.
    pub fn add(&self, input: &str, kind: &str, message: &str, tools: Vec<String>, extra: Value) {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut e = json!({"at": at, "input": input, "kind": kind, "message": message, "tools": tools});
        if let Some(o) = extra.as_object() {
            for (k, v) in o {
                e[k] = v.clone();
            }
        }
        let mut g = self.entries.lock().unwrap();
        let entries = g.get_or_insert_with(|| self.load());
        entries.push(e.clone());
        let rewrite = entries.len() > KEEP * 2;
        if rewrite {
            entries.drain(..entries.len() - KEEP);
        }
        if rewrite {
            let snapshot = entries.clone();
            self.rewrite(&snapshot);
        } else {
            let _ = crate::paths::append_line(&self.path, &e.to_string());
        }
    }

    /// Newest first.
    pub fn recent(&self, limit: usize) -> Vec<Value> {
        let mut g = self.entries.lock().unwrap();
        let entries = g.get_or_insert_with(|| self.load());
        entries.iter().rev().take(limit).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_and_reads_back_newest_first() {
        let p = std::env::temp_dir().join(format!("hum-history-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let h = History::at(p.clone());
        h.add("next", "command", "Next", vec![], Value::Null);
        h.add("make a playlist", "agent", "Done", vec!["search".into()], json!({"usage": {"tokens": 5, "cost": 0.01}}));
        let again = History::at(p.clone()).recent(10);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(again.len(), 2);
        assert_eq!(again[0]["input"], "make a playlist");
        assert_eq!(again[0]["tools"][0], "search");
        assert_eq!(again[1]["kind"], "command");
    }

    #[cfg(unix)]
    #[test]
    fn stays_private_after_a_trim() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("hum-history-trim-{}.jsonl", std::process::id()));
        std::fs::write(&p, "{\"input\":\"x\"}\n".repeat(KEEP * 2 + 1)).unwrap();
        assert_eq!(History::at(p.clone()).recent(KEEP * 3).len(), KEEP);
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        let lines = std::fs::read_to_string(&p).unwrap().lines().count();
        std::fs::remove_file(&p).unwrap();
        assert_eq!((mode, lines), (0o600, KEEP));
    }
}
