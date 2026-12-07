---
description: Find duplicates in a playlist, and remove them if asked
args: (playlist) [apply]
allow: [remove]
---
Check one of the user's own playlists (my_playlists, then playlist_tracks) for:
- the same track added more than once (same URI);
- the same song in different versions (same title and main artist; ignore case and
  " - Remastered" style suffixes), e.g. the single and the album version.

Without [apply], change nothing. Reply with the counts, then one line per duplicate group,
e.g. "HUMBLE. — Kendrick Lamar ×2".

With [apply], the user is asking you to remove duplicates from this playlist:
- Same song in different versions: keep the album version (or the earliest added), remove the
  others.
- Same URI added twice: removing a URI removes every copy, so remove it and add it back once
  (it moves to the end of the playlist; say so).
Reply with what was removed.
