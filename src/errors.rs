//! Short labels for errors. Front ends show the label and keep the full text one key away;
//! the daemon sends both (`error` and `detail`).

/// A short label for an error's full text (`format!("{e:#}")`). Short messages pass through.
pub fn summary(full: &str) -> String {
    let t = full.trim();
    let l = t.to_lowercase();
    let code = |prefix: &str| -> Option<u16> {
        let i = l.find(prefix)? + prefix.len();
        l[i..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
    };
    if let Some(c) = code("anthropic api ") {
        return match c {
            401 | 403 => "Agent key rejected".into(),
            429 => "Agent rate limited".into(),
            500..=599 => "Agent unavailable".into(),
            _ => format!("Agent request failed ({c})"),
        };
    }
    if l.contains("calling the anthropic api") || l.contains("reading the anthropic api") {
        return "Agent unreachable".into();
    }
    if l.contains("api_key_cmd") || l.contains("no anthropic api key") {
        return "No agent key".into();
    }
    if l.contains("model declined") {
        return "Agent declined".into();
    }
    if l.contains("gave up after") {
        return "Agent gave up".into();
    }
    if l.contains("claude exited") || l.starts_with("claude:") || l.contains("agent.claude_path") {
        return "Claude CLI failed".into();
    }
    if l.contains("not logged in to spotify") || l.contains("token refresh failed") || l.contains("client_id is not set") || l.contains("set spotify.client_id") {
        return "Spotify login needed".into();
    }
    if l.contains("spotify rate limit") {
        return "Spotify rate limited".into();
    }
    if l.contains("no spotify devices online") {
        return "No Spotify device".into();
    }
    if l.starts_with("nothing is playing") {
        return "Nothing playing".into();
    }
    if let Some(c) = code("spotify ") {
        return match c {
            401 => "Spotify login needed".into(),
            403 => "Spotify refused (403)".into(),
            404 => "Spotify: not found".into(),
            _ => format!("Spotify error ({c})"),
        };
    }
    if l.contains("error sending request") || l.contains("dns error") || l.contains("connection refused") || l.contains("timed out") {
        return "Offline".into();
    }
    // Already short and single-line: keep it.
    let first = t.lines().next().unwrap_or("");
    if first.chars().count() <= 48 {
        return first.to_string();
    }
    match first.split_once(": ") {
        Some((head, _)) if head.chars().count() <= 40 => head.to_string(),
        _ => first.chars().take(45).collect::<String>() + "…",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(
            summary("Anthropic API 400: tools.20.advisor_20260301.max_tokens: Input should be greater than or equal to 1024"),
            "Agent request failed (400)"
        );
        assert_eq!(summary("Anthropic API 529: Overloaded"), "Agent unavailable");
        assert_eq!(summary("calling the Anthropic API: error sending request for url"), "Agent unreachable");
        assert_eq!(summary("Spotify 403: Player command failed: Restriction violated"), "Spotify refused (403)");
        assert_eq!(summary("nothing is playing; pick a device with `device <name>` (hum, iPhone)"), "Nothing playing");
        assert_eq!(summary("no match for 'jazz'"), "no match for 'jazz'");
        assert_eq!(
            summary("something long: with a very long explanation that goes on and on and on"),
            "something long"
        );
    }
}
