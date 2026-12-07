---
description: A playlist of every studio album, oldest first
args: (artist) [deluxe] [singles] [play]
advisor: true
allow: [create]
---
Make a private playlist named "<Artist> — Discography" with every studio album by the artist,
oldest first, each album complete and in track order (use album_uris).

- Follow the usual studio-album rules: one edition per album, no live albums, compilations,
  remix albums or soundtracks. With [deluxe], prefer the deluxe edition where there is one.
- With [singles], add non-album singles after the album they followed, by release date.
- If the user already has a playlist with that exact name, add only what's missing to it
  instead of making a second one.
- With [play], play the playlist from the start.

Reply with the playlist name, album count and track count.
