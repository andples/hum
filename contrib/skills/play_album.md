---
description: Play an album
args: (album) [repeat] [shuffle]
run: play_album
---
Find the album the user names (search; prefer the original studio release over deluxe or
live versions unless they say otherwise) and play it from the first track.
If they asked for repeat, set repeat to the album (context); otherwise turn repeat off.
If they asked for shuffle, turn shuffle on; otherwise turn it off.
