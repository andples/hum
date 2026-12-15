---
description: Play your Liked Songs
args: [shuffle]
run: play_liked
---
If the user asked for only some of their Liked Songs (an artist, a year), find those with
liked_tracks and play them with uris. Otherwise call play_liked once, with shuffle on if the user asked for shuffle (or "shuffled", "random",
"mix"), otherwise off. Nothing else is needed. Reply like "Shuffling Liked Songs (412)" or
"Playing Liked Songs (412)".
