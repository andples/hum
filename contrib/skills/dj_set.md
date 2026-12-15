---
description: A sequenced set with an energy arc
args: (style) [length] [shape]
advisor: true
allow: [create]
---
Build a playlist that plays like a DJ set in the given style. Aim for [length], default
90 minutes.

The [shape] is the energy curve. Default: warm up, build, peak around two thirds of the way
through, then come down. Other shapes the user might ask for: "flat" (steady), "build"
(keeps rising), "sunset" (starts high, ends calm).

Spotify no longer exposes tempo or energy, so sequence from what you know about each song:
- Move between neighbouring tempos and feels; no sudden jumps except at the peak.
- Never the same artist twice in a row, and at most three songs by any one artist.
- Mix the user's own favourites (top_items tracks, Liked Songs) with songs they don't know,
  roughly one in three their own.
- Check every song exists with search before adding it.

Make it private, named "<Style> set — <today's date>", and play it from the start with
shuffle off. Reply with the name, the track count and the running time.
