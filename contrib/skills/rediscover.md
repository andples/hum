---
description: Favourites you've stopped playing
args: [count] [play]
allow: [create]
---
Find songs the user loved and has drifted away from. Use [count] songs, default 25.

Candidates: their long-term top tracks (top_items tracks long_term, 50) and their Liked Songs
liked more than six months ago (liked_tracks, look at added_at). Drop anything in their
short-term or medium-term top tracks and anything in their last 50 plays. Prefer songs that
appear in both sources.

Make a private playlist named "Rediscover — <Month Year>" in an order that flows, not sorted
by source. With [play], play it. Reply with the name, the count and two of the songs.
