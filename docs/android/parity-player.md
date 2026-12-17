# Player: desktop and Android

Every feature of the desktop player (`crates/szn-app/qml/Player.qml`, `MiniPlayer.qml`, the media keys in
`Shell.qml`, the engine in `src/audio/`) and where it stands in the Android app (`android/app/.../player/`).
Done: works the same way. Differs: works, another way (the reason is given). Missing: not there.

| Desktop | Android | Status |
|---|---|---|
| Play a list of tracks from one of them (track tables, Play on a release, an artist, results) | `player.play(tracks, startIndex)`; the screens that call it belong to their areas | Done |
| Play a release from one of its tracks (release menu Play, track menu Play release); "No tracks." for an empty one | `player.playRelease(id, pcmId)`; the message shows in a snackbar above the mini player | Done |
| Tracks not held are fetched first: `POST /api/preview` with the run of not-held tracks of the same release from the current one, `replace`, the release's record (none for `local-` releases) | The same request, made by the playback service for the current track and kept up to date as the queue (or its shuffled order) changes; a track the node does not know when it is opened (a preview that expired) is asked for again, and "No peer has this track." after 10 s | Done |
| Plays while the track arrives; "Buffering" while it waits | The stream waits for bytes not arrived yet (204 answers) and ExoPlayer shows buffering; "Buffering" in the mini player and under the seek bar ("Waiting for Wi-Fi" for a track from peers while downloads are held on mobile data, after the "Use mobile data?" question, docs/android/platform.md) | Done |
| Seek anywhere, also past what has arrived (waits for it) | Same; the slider follows the finger, the position jumps on release | Done |
| What has arrived, drawn under the position | The arrived part drawn on the seek bar's track (`/api/play/{id}/state`, polled each second while it arrives) | Done |
| Next track without a gap when it is held (`preload`) | ExoPlayer loads the next item ahead and plays gaplessly, held or arriving | Done |
| Previous: back to the start after 3 s, or on the first track | Same | Done |
| Next: only when there is one | Same; with repeat all, it wraps | Done |
| Play/pause; Play after the end or a failure starts the track again | Same (`toggle`) | Done |
| Stop (queue emptied) | Clear queue, in the queue | Done |
| Failure shown in the bar (the node's words, or the engine's) | In the mini player's second line and under the track in the player; the node's words when it gave some ("No peer has this track."), else "This track's audio cannot be read." / "This track cannot be played." | Done |
| "No sound output" when no device plays | "No sound output." when the audio output fails; Android always routes somewhere (speaker), and choosing the output is the system's | Differs |
| Volume slider, kept across starts | The system's media volume (the volume keys, the output switcher); no slider in the app | Differs: an in-app slider would sit under the system's and confuse which one is low |
| Media keys: play/pause, next, previous | Media session: headset buttons, Bluetooth, the notification, the lock screen, a watch | Done |
| Mini player: cover, title, artist, previous/play/next, position and duration, slider, Buffering, error, volume | Mini player: cover, title, artist (or Buffering, or the error), previous/play/next, a thin position line; tapping it opens the full player, which has the slider, the times and the links. The full player slides up over the screens (they stay in place under it) and back down; dragged down it closes, dragged up it opens the queue | Differs: a phone row has no room for a slider; this is the Material music-app layout |
| Cover: the release's thumbnail in the bar | The thumbnail in the mini player and the queue; the full-size cover in the player and the notification (fetched from a peer when only the thumbnail is on the node, the thumbnail shown meanwhile) | Done |
| Cover and title open the release | Release and artist links in the full player, and Open release / Open artist in its menu | Differs |
| Track menu: Download track… (the track chosen) | Player menu: Download track…, for a track not here; opens the release's download page, where the track is chosen by hand (the route takes no track yet) | Differs (open: needs a track argument on `Route.DownloadPage`) |
| Release page shows whether this release plays, and toggles it | `state.current?.release?.id` and `state.playing` give it to the release page (its area's work) | Interface done |
| Queue not shown, not editable | Queue sheet (phone) or side panel (tablet): tap to play, remove, drag to reorder | Android only |
| — | Play next, Add to queue (`playNext`, `addToQueue`) | Android only |
| — | Shuffle, repeat (off, all, one), kept across starts | Android only |
| — | Notification and lock screen controls, with the cover | Android only |
| — | Playback goes on after leaving the app (Back, Home, screen off) | Android only |
| — | Audio focus (pauses for a call, ducks for a navigation voice) and pausing when headphones are unplugged | Android only |
| — | The last queue comes back for the system's resume (Bluetooth play while the app is closed, the media resume card) | Android only |
| — | Landscape and tablet layouts (the queue beside the player at 840 dp and wider) | Android only |

Formats: the node serves every track as WAV (SPEC §10, `/api/play`): 16-bit (`WAVE_FORMAT_PCM`) or 24-bit
(`WAVE_FORMAT_EXTENSIBLE`), mono or stereo, at the source's rate, whatever the file (FLAC, WAV, AIFF, WavPack, ...).
The app plays that stream only, with ExoPlayer's WAV extractor and float output (24-bit kept whole). Checked on an
emulator (Android 16): 16-bit and 24-bit at 44.1 kHz (24-bit reaches the mixer as float), 16-bit mono at 22.05 kHz,
16-bit at 48 kHz, 24-bit at 96 kHz and 192 kHz, each played through, skipped to and sought in.
