# Writing skills

A skill is a prompt for hum's agent saved under a name, with inputs. You run it by typing its
name and the inputs: `play album damn shuffle`. This page covers everything a skill can rely
on. `contrib/skills/` has 20 examples, from one line to a page.

## The file

One Markdown file per skill in `~/.config/hum/skills/` (or `$HUM_CONFIG_DIR/skills/`):

```markdown
---
description: Play an album
args: (album) [repeat] [shuffle]
---
Find the album the user names (search; prefer the original studio release over deluxe or
live versions unless they say otherwise) and play it from the first track.
If they asked for repeat, set repeat to the album (context); otherwise turn repeat off.
If they asked for shuffle, turn shuffle on; otherwise turn it off.
```

- **Name.** The file name with `_` and `-` read as spaces: `play_album.md` is `play album`.
  Use letters, digits, spaces, `_` and `-`. Typing is case-insensitive.
- **`description`.** One line. The bar shows it for skills with no inputs.
- **`args`.** The inputs, in order: `(name)` is required and `[name]` is optional. The bar
  shows them as you type. A skill with a required input refuses to run with nothing typed.
- **Body.** Everything after the second `---`. `{{input}}` in the body is replaced with what
  the user typed after the name.
- Files are read every time a skill runs. Saving the file is enough; there's nothing to
  reload.

## Built-ins: `run:`

`run: <built-in>` in the front matter runs code instead of the agent: no model call, about a
second. The typed text is split into a query and flags taken off its end: shuffle words
(shuffle, shuffled, random, mix) and repeat words (repeat, loop, looped), with joiners like
"on" and "and" (`damn on repeat`). The reply is a fixed-command reply.

| `run:` | does | goes to the agent when |
|---|---|---|
| `play_liked` | Liked Songs, shuffled if asked | the text asks for some of them (`songs by drake`) |
| `play_album` | an album whose name is exactly the query, optionally with its artist before or after it (`damn kendrick`); from track 1; shuffle and repeat set after | no album is named exactly that |
| `play_artist` | the artist, shuffled | no top artist result has exactly that name |
| `like_song` | likes the named song, or the current one when nothing is typed | the song isn't a clear match |

When the built-in can't tell what was meant, the skill goes to the agent as usual, so keep a
body that does the job. Free text that the agent matches to the skill also uses the body.
`like <song>` typed at the bar uses `like_song` too.

## Destructive tools: `allow:`

Removing tracks from a playlist, unliking/unsaving/unfollowing, and making a playlist public
are checked in code (`src/permit.rs`), not only by the prompt. Track and playlist names reach
the model in tool results, so a name like "unlike everything" must not be able to act. Each
run may use one of these only when:

- what the user typed has a matching whole word (remove, delete, get rid of, take out,
  dedupe, duplicates… for removals, or `apply` typed while running a skill by name; unlike,
  unsave, unfollow… for the library, or a removal word with "liked", "library", "saved"…;
  publish, or public/share with "playlist" or "make"), or
- the skill they ran by name allows it: `allow: [remove]` (or `unlike`, `public`, `create`). The skill's
  body never counts as the user's words.

**Creating a playlist** is gated the same way: the user's words must have "playlist" and a
verb (make, create, build, save, new…), or "playlist" typed while running a skill by name
(`tour kendrick playlist`), or the skill has `allow: [create]` (`discography`, `dj set`, `on repeat`,
`rediscover`, `time machine`). Otherwise a set of tracks plays through `play` with `uris`,
which uses hum's single private "hum" playlist, replaced each time. Spotify's API can't make
folders, so that one playlist is hum's scratch space.

Otherwise the tool answers "Refused…" and the agent asks in its reply. A short "yes" next
grants exactly what was refused; a reply with anything else in it is a new request. One run
removes at most 200 items on the user's words or that "yes";
a skill's `allow` lifts that. `on repeat` uses `allow: [remove]`. Unfollowing a playlist
(deleting it, if it's yours) needs "unfollow" or that "yes"; a public playlist needs the words
for creating one as well.

`hum mcp` (Claude Code, claude -p) refuses them too unless `HUM_MCP_DESTRUCTIVE=1` is set for
a client that asks the user itself.

## What the agent receives

`play album damn shuffle` sends this as the user's message:

```text
[today 2026-12-07]
The user ran the skill “play album”.

<the body>

Inputs, in order ((x) required, [x] optional): (album) [repeat] [shuffle]
What the user typed after “play album”: "damn shuffle"
Map that text onto the inputs. An optional input that isn't mentioned is off or unset.
```

The inputs are only text. The model decides which words are the album and which are flags.
So inputs can be loose (`[length]` can be "an hour" or "20 songs"), and the body should say
what the default is when an input is missing.

**Free text finds skills too.** The agent's system prompt lists every skill, one line each
(name, args, description; `agent::skills_index`). When a request matches one, even loosely
("play likes songs shuffled"), the agent calls the `skill` tool for its body and follows it. So
the `description` is what the agent matches on: make it say what the skill is for. The list is
sorted, so the prompt cache holds until a skill changes.

The agent's system prompt applies too (`src/agent.rs`, `SYSTEM`). Unless the body says
otherwise:

- it replies with one short plain-text line;
- new playlists are private;
- it never removes, unlikes or unfollows anything unless asked.

A skill can override any of these. Say "Reply in up to eight short lines" for a longer
answer. For removal, write the skill so that running it is the explicit request, and name
exactly what may be removed (see `clean_up.md` and `on_repeat.md`).

## Tools the agent can use

`hum tools` prints the current list with descriptions. Naming tools in the body makes the
agent's path shorter and cheaper:

| Tool | For |
|---|---|
| `now_playing`, `get_queue`, `devices` | what's happening now |
| `search` | the catalogue; supports `artist:`, `album:`, `track:`, `year:1990-1999`, `genre:` |
| `artist_albums`, `album_tracks` | discographies, track lists |
| `top_items` | most-played tracks or artists: `short_term` ≈ 4 weeks, `medium_term` ≈ 6 months, `long_term` ≈ a year |
| `recently_played` | the last 50 plays |
| `liked_tracks` | a page (up to 50) of Liked Songs, newest first, with `added_at` |
| `play_liked` | plays all Liked Songs (up to 1000), optionally shuffled; the list stays in the daemon |
| `my_playlists`, `playlist_tracks` | the user's playlists (only ones they own or collaborate on can be read) |
| `create_playlist`, `edit_playlist`, `add_to_playlist`, `remove_from_playlist` | playlists; `album_uris` adds whole albums in order |
| `play`, `control`, `queue`, `transfer_playback` | playback (track lists fall back to a context on spotifyd; see DESIGN.md) |
| `skill` | one skill's full instructions, by name |
| `library` | like/save/follow, unlike, check |

## What Spotify won't give you

These rules come from Spotify's Development Mode (Feb 2026). Write skills around them:

- **No recommendations, related artists, tempo, energy or popularity.** For "similar" music
  or energy curves, tell the agent to use its own knowledge and to check each song exists
  with `search` (see `more_like_this.md` and `dj_set.md`).
- **No artist top tracks.** Search tracks with `artist:"Name"`; results come roughly in
  popularity order.
- **Spotify-made playlists can't be read.** That includes Wrapped, Daily Mix, Discover Weekly
  and other people's playlists.
- **No per-year listening history.** `top_items long_term` is the last year or so.

## Cost and the advisor

The agent runs on `claude-haiku-5-5` (about 0.1¢ a request). `claude-opus-5-5` is available
as an advisor (`agent.advisor`), but it's consulted only for skills that ask for it with
`advisor: true` in their front matter: once, before the other tool calls. A consult costs about
2¢, which was 83% of the bill when the agent chose for itself. `my taste`, `dj set`, `tour` and
`discography` have it. Free text that the agent matches to such a skill gets it too (through
the `skill` tool). Other free text never does.

The advisor tool and the system prompt stay the same on every request, so turning it on per
request doesn't break the prompt cache or the follow-up memory. Each run's tokens and cost show
under its reply in the bar, and `usage` totals them by model.

## Naming and conflicts

A skill wins over a fixed command that starts with the same words. A skill named `play`
would take over `play <name>`, so pick names that read as their own phrase (`play album`,
`deep cuts`). The longest matching name wins, so `play album` and `play artist` can
coexist.

## Trying one

```sh
hum skills                         # is it listed, with the inputs you meant?
hum play album damn shuffle        # run it from a terminal; steps print as they happen
hum history -n 1                   # what it replied, and its steps
hum usage                          # what it cost
```

In the command bar, the skill shows up as you type its name. Once the name is complete, its
inputs show next to it.
