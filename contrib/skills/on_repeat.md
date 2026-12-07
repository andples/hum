---
description: Refresh a playlist of what you've played most this month
args: [count]
allow: [remove, create]
---
Keep a private playlist named "hum · On Repeat" in sync with the user's most-played tracks of
the last four weeks (top_items tracks short_term). Use [count] tracks, default 30, most played
first.

If the playlist exists, the user is asking to refresh it: remove the tracks that no longer
belong, then add the new ones. Only touch this one playlist. If it doesn't exist, create it.
Set its description to "Updated <today's date>".

Reply with how many tracks came in and went out, e.g. "On Repeat: 6 in, 6 out".
