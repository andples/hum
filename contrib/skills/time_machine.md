---
description: A playlist from one year
args: (year) [length]
allow: [create]
---
Make a playlist of music released in the given year that this user in particular would enjoy.
Aim for [length], default about an hour.

1. From their Liked Songs (liked_tracks, up to 500), take songs whose album came out that year.
2. Fill the rest with that year's well-known songs in the styles they listen to: check their
   top artists (top_items artists long_term) and search with year:<year> plus genre: or
   artist: filters.
3. Roughly half and half where possible; their own songs first if there aren't enough of
   the year's big songs that fit.

Name it "<year>", make it private, mix the two kinds together and play it. Reply with the
name, the track count and how many came from their Liked Songs.
