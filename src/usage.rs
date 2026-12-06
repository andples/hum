//! Agent token use and cost, one line per model call in `<state>/usage.jsonl`.
//! `usage` (a fixed command) sums it over the last day, week and month.

use serde::Serialize;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths;

/// Tokens from one or more model calls. `cost` is in USD.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Tally {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub cost: f64,
    pub calls: u64,
}

impl Tally {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }

    pub fn add(&mut self, o: &Tally) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
        self.cost += o.cost;
        self.calls += o.calls;
    }

    /// From a Messages API `usage` object.
    pub fn from_api(model: &str, u: &Value) -> Tally {
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let mut t = Tally {
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cost: 0.0,
            calls: 1,
        };
        t.cost = price(model).map(|p| p.cost(&t)).unwrap_or(0.0);
        t
    }

    /// Every model a response billed: with `usage.iterations` (the advisor, a refusal
    /// fallback), one tally per iteration, priced by the iteration's model; else the top level.
    pub fn from_response(model: &str, u: &Value) -> Vec<(String, Tally)> {
        match u["iterations"].as_array().filter(|a| !a.is_empty()) {
            Some(its) => its
                .iter()
                .map(|it| {
                    let m = it["model"].as_str().unwrap_or(model).to_string();
                    let t = Tally::from_api(&m, it);
                    (m, t)
                })
                .collect(),
            None => vec![(model.to_string(), Tally::from_api(model, u))],
        }
    }

    pub fn json(&self) -> Value {
        json!({"tokens": self.tokens(), "cost": (self.cost * 1e6).round() / 1e6})
    }
}

/// USD per million tokens.
#[derive(Debug, Clone, Copy)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
}

impl Price {
    fn cost(&self, t: &Tally) -> f64 {
        // Five-minute cache writes cost 1.25× input.
        (t.input as f64 * self.input
            + t.cache_write as f64 * self.input * 1.25
            + t.cache_read as f64 * self.cache_read
            + t.output as f64 * self.output)
            / 1e6
    }
}

/// Anthropic list prices (Nov 2026). Unknown models count tokens but no cost.
pub fn price(model: &str) -> Option<Price> {
    let p = |input, output, cache_read| Some(Price { input, output, cache_read });
    match model {
        "claude-opus-5-5" => p(4.0, 20.0, 0.20),
        "claude-sonnet-5-5" => p(2.0, 10.0, 0.10),
        "claude-haiku-5-5" => p(0.10, 0.50, 0.01),
        "claude-fable-5-2" | "claude-mythos-5-2" => p(8.0, 40.0, 0.20),
        "claude-fable-5-1" | "claude-mythos-5-1" | "claude-fable-5" => p(10.0, 50.0, 0.25),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6" => p(5.0, 25.0, 0.50),
        "claude-sonnet-5" => p(2.0, 10.0, 0.20),
        "claude-sonnet-4-6" => p(3.0, 15.0, 0.30),
        "claude-haiku-4-5" => p(1.0, 5.0, 0.10),
        _ => None,
    }
}

pub struct Log {
    path: PathBuf,
}

impl Default for Log {
    fn default() -> Self {
        Log { path: paths::state_dir().join("usage.jsonl") }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Log {
    /// Appends one call. `backend` is api or claude-cli.
    pub fn record(&self, backend: &str, model: &str, t: &Tally) {
        let line = json!({
            "at": now(), "backend": backend, "model": model,
            "input": t.input, "output": t.output, "cache_write": t.cache_write, "cache_read": t.cache_read,
            "cost": t.cost,
        });
        let _ = std::fs::create_dir_all(self.path.parent().unwrap());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "{line}");
        }
    }

    fn entries(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Totals for 24h, 7d, 30d and everything, plus a per-model split for 30 days.
    pub fn summary(&self) -> Value {
        summarize(&self.entries(), now())
    }
}

fn tally(e: &Value) -> Tally {
    let n = |k: &str| e[k].as_u64().unwrap_or(0);
    Tally {
        input: n("input"),
        output: n("output"),
        cache_write: n("cache_write"),
        cache_read: n("cache_read"),
        cost: e["cost"].as_f64().unwrap_or(0.0),
        calls: 1,
    }
}

pub fn summarize(entries: &[Value], now: u64) -> Value {
    let windows = [("24h", 86_400), ("7d", 7 * 86_400), ("30d", 30 * 86_400), ("all", u64::MAX)];
    let mut totals: Vec<Value> = Vec::new();
    for (label, secs) in windows {
        let mut t = Tally::default();
        for e in entries.iter().filter(|e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) < secs) {
            t.add(&tally(e));
        }
        totals.push(json!({"window": label, "tokens": t.tokens(), "input": t.input + t.cache_write + t.cache_read,
            "output": t.output, "cost": t.cost, "calls": t.calls}));
    }
    let mut models: std::collections::BTreeMap<String, Tally> = Default::default();
    for e in entries.iter().filter(|e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) < 30 * 86_400) {
        let key = match e["backend"].as_str() {
            Some("claude-cli") => format!("{} (claude)", e["model"].as_str().unwrap_or("?")),
            _ => e["model"].as_str().unwrap_or("?").to_string(),
        };
        models.entry(key).or_default().add(&tally(e));
    }
    let models: Vec<Value> = models
        .into_iter()
        .map(|(m, t)| {
            json!({"model": m, "tokens": t.tokens(), "input": t.input + t.cache_write + t.cache_read,
                "output": t.output, "cost": t.cost, "calls": t.calls})
        })
        .collect();
    json!({"totals": totals, "models": models})
}

/// `41.2k`, `1.3M`.
pub fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

pub fn dollars(c: f64) -> String {
    if c > 0.0 && c < 0.01 { "<$0.01".into() } else { format!("${c:.2}") }
}

/// The `usage` report: one table, a line per window, then a line per model over 30 days.
pub fn report(summary: &Value) -> String {
    let models = summary["models"].as_array().cloned().unwrap_or_default();
    let w = models.iter().filter(|_| models.len() > 1).map(|m| m["model"].as_str().unwrap_or("").len() + 6).max().unwrap_or(5);
    let row = |label: &str, t: &Value| {
        let n = |k: &str| t[k].as_u64().unwrap_or(0);
        format!(
            "{:<w$}{:>8}{:>8}{:>7}{:>7}",
            label,
            dollars(t["cost"].as_f64().unwrap_or(0.0)),
            short(n("input")),
            short(n("output")),
            n("calls")
        )
    };
    let mut lines = vec![format!("{:<w$}{:>8}{:>8}{:>7}{:>7}", "", "cost", "in", "out", "calls")];
    for t in summary["totals"].as_array().into_iter().flatten() {
        lines.push(row(t["window"].as_str().unwrap_or(""), t));
    }
    if models.len() > 1 {
        lines.push(String::new());
        for m in &models {
            lines.push(row(&format!("30d {}", m["model"].as_str().unwrap_or("?")), m));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_a_call() {
        let u = json!({"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 2000, "cache_read_input_tokens": 10000});
        let t = Tally::from_api("claude-opus-5-5", &u);
        // 1000×4 + 2000×5 + 10000×0.2 + 500×20 = 26000 per million
        assert!((t.cost - 0.026).abs() < 1e-9);
        assert_eq!(t.tokens(), 13_500);
        assert_eq!(Tally::from_api("some-new-model", &u).cost, 0.0);
    }

    #[test]
    fn iterations_are_priced_by_model() {
        let u = json!({"input_tokens": 1, "output_tokens": 1, "iterations": [
            {"type": "message", "input_tokens": 1000, "output_tokens": 100},
            {"type": "advisor_message", "model": "claude-opus-5-5", "input_tokens": 1000, "output_tokens": 100}
        ]});
        let r = Tally::from_response("claude-haiku-5-5", &u);
        assert_eq!(r.len(), 2);
        assert!((r[0].1.cost - 0.00015).abs() < 1e-12);
        assert!((r[1].1.cost - 0.006).abs() < 1e-12);
    }

    #[test]
    fn windows() {
        let now = 1_000_000_000;
        let e = |ago: u64, cost: f64| json!({"at": now - ago, "backend": "api", "model": "claude-opus-5-5", "input": 100, "output": 10, "cost": cost});
        let s = summarize(&[e(60, 0.5), e(3 * 86_400, 1.0), e(40 * 86_400, 2.0)], now);
        let cost = |i: usize| s["totals"][i]["cost"].as_f64().unwrap();
        assert_eq!((cost(0), cost(1), cost(2), cost(3)), (0.5, 1.5, 1.5, 3.5));
        assert_eq!(s["totals"][3]["calls"], 3);
        assert_eq!(s["models"][0]["calls"], 2);
        let r = report(&s);
        assert!(r.contains("24h") && r.contains("$1.50"));
    }
}
