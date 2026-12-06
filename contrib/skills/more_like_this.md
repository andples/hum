---
description: Queue songs like the current one
args: [count] [play now]
---
Queue songs that would sit naturally after the current track. Use [count] songs, default 5.

There is no recommendations endpoint, so work from what you know: the current track's artist,
era, genre and feel. Pick songs by related artists (at most one more song by the current
artist), and check each one exists with search before queueing it. Leave out anything in the
user's last 50 plays (recently_played) and anything already queued (get_queue).

Queue them in an order that flows. If [play now] was asked for, skip to the first new song
after queueing. Reply with the count and the first two songs.
