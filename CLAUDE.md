# hum

Spotify control: a Rust core (CLI, daemon, agent, MCP) plus native front ends.

- Start here: `DESIGN.md`, then the newest file in `docs/handoffs/`.
- The front-end contract is `docs/PROTOCOL.md`. Keep it in sync with `src/daemon.rs` and
  `src/commands.rs`.
- The core must keep building on macOS and Linux.
- Before committing, run `cargo test && cargo clippy --all-targets`.
- Spotify Web API: Development Mode rules from Feb 2026. Read DESIGN.md before adding
  endpoints, because many old ones are gone.
- Never commit tokens or API keys. Tokens live in `~/.local/state/hum`.
- Commit after each working step.
