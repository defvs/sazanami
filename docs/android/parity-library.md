# Library: Android parity with the desktop app

Every feature of the desktop Library (`crates/szn-app/qml`: LibraryTab, ResultsView, FilterPane, TrackTable, the
tiles, the context menus in Shell, ReleasePage, NotesPane, ArtistPage, UserPage) with its state in the Android app
(`android/app/src/main/kotlin/io/github/defvs/sazanami/library`). Status: **done**, **partial**, **missing**, or
**n/a** (not applicable, with why). Decisions taken on the way, with their reasons, follow the table.

## Features

### Shell and toolbar

| Desktop | Android | Status |
|---|---|---|
| Library tab, first tab | Library is the start tab | done |
| Back / Forward / Home buttons | System Back; selecting the Library tab again goes to its first screen | done (Forward n/a: Android has no forward history) |
| Search field, results follow typing (250 ms), Enter searches, Esc clears | Material 3 `AppBarWithSearch` field; results follow typing (the model debounces), the IME search key searches, the clear icon and Back clear | done |
| Ctrl+F / Ctrl+L focus the search; Down moves into results | — | n/a (no keyboard shortcuts on a phone; a hardware keyboard reaches the field by tapping it) |
| Filters toggle, icon highlighted while filtering | Filters icon with a badge dot while filtering (phone); a permanent filter column on wide screens | done |
| Sort drop-down + direction button (disabled on Relevance) | Sort icon opens a menu with the sorts as radio items and Ascending/Descending (disabled on Relevance) | done |
| More menu: Import…, Rescan library folders, Follow by link… | Library menu (shared `nav/LibraryMenu.kt`): Sync and Rescan are this area's lines; Import, Follow, groups are other areas' | done (Sync, Rescan) |
| File › Sync Now (F5), messages "No peers to sync with", "Synced with N peers, M new entries / nothing new" | Library menu › Sync; same words in a snackbar; a progress bar under the search while syncing | done |
| Rescan reloads the views | Rescan posts `/api/library/scan`, then every library screen reloads | done |
| Drag and drop a folder to import | — | n/a (Import is the downloads area's screen) |
| Status line (peers, rates, messages) | Snackbars for messages | partial (peer count and rates belong to the shell/status areas) |

### Results

| Desktop | Android | Status |
|---|---|---|
| Chips Users, Releases, Tracks, Artists; clicking the active chip goes back to all | Material 3 filter chips with the same toggle | done |
| Start / all view: Best matches, Users (1 row), Releases (2 rows), Tracks (6 rows), Artists (1 row), each with count and Show all | Same sections and order; Users and Artists as horizontal rows; Releases two grid rows; Tracks 4 rows on phones, 6 wider | done |
| Spinner, error in red, "Nothing found." (also when every class/type/format is unticked) | Same | done |
| Users / Releases / Artists chips: grid paged as you scroll | Lazy grid, pages of 60 read ahead of the scroll | done |
| Tracks chip: Play (loaded rows), Download… / Download N tracks…, ticks, tri-state All | Play button; long press starts picking: a bar with Cancel, tri-state All, Play, Download N tracks…; held tracks cannot be picked | done |
| Track table header click sorts | Sort menu only | n/a (no column headers in a phone list) |
| Track table columns (mark, cover, #, title, artist links, release link, year, length) | Track row: cover with mark, title, artist links · release link · year, length | done |
| Double-click / Enter plays from that row | Tap plays the list from that row | done |
| Right-click / Menu key: track menu | Long press: track menu (bottom sheet); in the Tracks chip and on releases on the network, long press picks instead (the menu's actions stay reachable through the row's links) | done |
| Release tile: cover, mark, dimmed when unsigned here, title, "artist · year", letter stand-in | Same | done |
| User tile: avatar or initials, group mark, monospace fingerprint name, class line | Same | done |
| Artist tile: 1/2/4 covers or initials, "12 releases" / "Appears on 3 releases" | Same | done |
| Mark tooltips ("Friends · Signed by you") | Long press on the mark shows the same words in a Material 3 plain tooltip (the prototype); TalkBack reads them | done |

### Filters

| Desktop | Android | Status |
|---|---|---|
| Show: the classes with swatches | Same, with swatches | done |
| From: Public, Here unsigned, each group | Same | done |
| Type: CD, Digital, Vinyl, Cassette | Same | done |
| Format: once known, "FLAC 16/44.1" | Same | done |
| Released: From / To year fields | Same | done |
| Reset | Same | done |
| Show and From kept across restarts | Same (app preferences) | done |

### Context menus

| Desktop | Android | Status |
|---|---|---|
| Release menu: Open, Play, Sign…/Edit…/Download… by class, Open artist, Open signer | Bottom sheet with the release at its top, same entries; several credited artists get one "Open <name>" each | done |
| — | Play next and Add to queue in the release and track menus | done (Android addition) |
| Track menu: Play, Play release, Download track…, Open release, Open artist | Same | done |
| "Could not open <title>" for Sign/Edit | Snackbar with the reason | done |

### Release page

| Desktop | Android | Status |
|---|---|---|
| Cover with mark, title, credit links, facts line, label line | Same | done |
| Signed line: by link, for group ("a private group"), day, N records, Log N %, AccurateRip | Same | done |
| Path line with Shared with / Not shared / Shared | Same | done |
| Reach warnings for your records | Same words, in an error-coloured box | done |
| Sign… (local) | Same, opens the review (`Route.Review`) through `/api/import {path}` | done |
| Download… (net), disabled while a download is live | Opens ui-dl's `Route.DownloadPage` | done |
| Edit… (own) | `/api/import {record}` then `Route.Review` | done |
| Share folder (no groups) / Share folder… (groups: With everyone, With <group>) | Button; with groups a bottom sheet "Share <folder>" with With everyone and each joined group; confirm dialogs | done |
| Play / Pause | Same, through the player (`LocalAppServices.current.player`); Pause while this release is loaded and playing | done |
| Open folder | — | n/a (node paths are not mapped to a file manager on Android) |
| More: Copy record ID, Add a note…, Show in Downloads, Stop sharing folder | Same, in the top bar's overflow menu | done |
| Download bar: bar, "Checking and writing files", "Paused · 42.0 %", "42.0 % · 1.23 MB/s" / waiting reason, Downloads link; reload when it ends | Same; polled every second while the page is visible | done |
| Tabs Tracks / Versions / Files / Notes, disabled when empty | Material 3 secondary tabs, same rules | done |
| Tracks tab: #, title, artist, length; multi-disc "1-01"; tickable when net | Disc headers ("Disc 2 · title") then numbered rows; long press picks when net | done |
| Versions tab: signer, signed day, For, type, log, AccurateRip, Audio; open other record / other release | List items: signer avatar and name, "day · For … · type", "Log N % · AccurateRip match", Shown / Same as shown / Other master; tap opens | done |
| Files tab: file, type, size; text files open the text window | Same; log/cue/playlist/other open ui-dl's `Route.Text` | done |
| Also on, More by <artist> with Show all | Horizontal rows of tiles; More by's Show all opens the artist | done |
| Routes Files / Versions / Notes | Open the release page on that tab | done |

### Notes

| Desktop | Android | Status |
|---|---|---|
| Notes: kind, by (link), date, note ("Title: X · text") | List items: "Kind · <author link>", the note, the date | done |
| "No notes." | Same | done |
| Suggested corrections: field (track), current, suggested, by | "Track 9: Title", "old → new", the author link | done |
| Add: kind, field (metadata), text with its placeholder, Add note (Preferred needs no text) | A composer pinned at the bottom of the Notes tab with the same parts | done |
| Retract (yours), "Retract this note?" | Tap or long press on a note you can retract, same question | done |
| Errors in red | Under the field | done |

### Artist page

| Desktop | Android | Status |
|---|---|---|
| Picture, name, facts "12 releases · on 3 other releases · 45 tracks, 3 h 2 min", Play | Same | done |
| Tracks: 5 rows, Show all (paged), Show fewer, ticks with Download N tracks… | Same, all tracks paged into the page's own list; long press picks | done |
| Releases, Appears on | Tile grids | done |
| Signed by | Row of user tiles | done |

### User page

| Desktop | Android | Status |
|---|---|---|
| Avatar, name (fingerprint in monospace without one), fingerprint in groups of four | Same | done |
| Class line: Your main identity / Your identity / Followed · priority N / Blocked / Trusted by <links> / Not followed | Same | done |
| Member of A, B (group icon); N records; quota "Feed …" with Near / Over the limit (not yours); about | Same | done |
| Edit profile (own) | Opens Settings' profile screen (`Route.SettingsProfile`) | done |
| Follow, Unfollow (confirm), Trust / Stop trusting, Block (confirm) / Unblock, Copy follow link | Same | done |
| — | Your own page: Share follow link in the top bar (Android share sheet), as the prototype has it | done (Android addition) |
| Releases (paged), Trusts (not blocked), Trusted by | Same | done |

### Layout

| Desktop | Android | Status |
|---|---|---|
| Filter pane beside the results; pages laid over the results | Phone: one screen at a time, filters in a bottom sheet. Wide screens: list and page side by side (Material 3 adaptive list-detail), the filters as a permanent column beside the list when it is wide enough | done |
| Act as another identity (`as=`) | — | n/a (the app acts as its main identity) |

## Decisions

- **Release Files / Versions / Notes routes** open the release page with that tab chosen, so the shared routes stay
  usable and one screen holds the release (the desktop has one page with tabs).
- **Versions of the same audio by another record** open `Route.Release("<id>?record=<record>")`, as the desktop
  does; the page reads `/api/release/<id>?record=<record>`. Another master opens its own release.
- **Credits in rows**: track and release rows of `GET /api/browse` (and the record page's tracks) now carry
  `credits`, the artists the node found in the credit, so Android shows artist links without splitting credits
  itself. The desktop splits them in QML; copying that splitter to Kotlin would have meant two copies to keep in
  step. SPEC §10 says so; the desktop is unchanged.
- **Tablet layout**: a list-detail layout (Material 3 adaptive, Navigation 3 scene strategy) only when the Library
  list itself is under the pages; library pages opened over another tab stay full screen there. A page opened from
  the list replaces the page beside it instead of stacking, so Back from the pair returns to the list. Back pops
  one page, as on a phone (`BackNavigationBehavior.PopLatest`): the adaptive default pops until the panes change,
  and the list beside a page and the list beside its empty pane look the same to it, so Back left the app. The empty
  detail pane shows a quiet library icon, no words.
- **Filters**: a bottom sheet on phones and beside a page, a permanent 260 dp column beside the list once the list
  is at least 600 dp wide (the desktop's side pane), with a badge on the filter icon while filtering in the sheet.
  The list is that wide in one-pane windows from about 700 dp (a tablet held upright); with a page beside it the
  list pane is about 400 dp, too narrow for both.
- **Links in track rows**: a row's title takes taps ahead of the links in the line below it. Compose widens each
  link's touch area to 48 dp, which covered the lower half of the title, so a tap on a title could open its artist
  instead of playing it.
- **Long press**: picks tracks where the desktop has ticks (the Tracks chip, releases on the network, the artist's
  tracks), opens the menu elsewhere. Picking is how Android lists select; a row's artist and release stay links.
- **Held tracks** cannot be picked, as the desktop hides their ticks.
- **Start sections**: Tracks shows 4 rows on phones (the prototype) and 6 wider (the desktop); Users and Artists
  are horizontal rows of what the start view loaded.
- **Back** in the Library list first ends picking, then leaves a chip for the all view, then clears the search,
  then leaves the app's tab as usual.
- **Confirmations** name the folder ("Stop sharing Music?"), not the full path: a phone dialog has no room for a
  long path and the prototype words them so; the path is on the page.
- **Your record for a group whose folder is not shared with that group** gets a "Share folder" button (the
  prototype), with "Share <folder> with <group>?", besides the desktop's warning.
- **Note composer** sits at the bottom of the Notes tab (the prototype), above the keyboard; Add a note… jumps to
  the tab and focuses it.
- **Retract** by tapping or long-pressing one of your notes, as a list has no selection to act on.
- **Corrections** show "Track 9: Title" (the desktop shows "TITLE (3)" from the track place): readable words.
- **Versions' "For"** shows when the node has groups or the record is a group's, as the desktop's column does.
- **AccurateRip** reads "AccurateRip match" / "AccurateRip no match" in a version's line, since there is no column
  header to say what "Match" means.
- **Copied**: the snackbar shows only below Android 13; newer Android shows its own clipboard confirmation.
- **Sync outcome and no peers** as snackbars (the desktop's status line).
- **Node not running**: the Library shows the node's state (starting, stopping, stopped with Start, failed with
  Start again) instead of an empty list.
- **Refreshing**: every library screen reads `/api/status` every 5 s while it is on screen and reloads in place
  when the catalog changes or after an action here (follow, share, sync, rescan); the list also refreshes every
  30 s (3 s while the node is still reading folders). Reloads keep the scroll and what is shown.
- **Edit profile** opens the profile screen on top of the user page, so Back returns to it; the desktop switches
  to the Settings tab.
- **Download of picked tracks** opens the release's download page until ui-dl's page takes a list of tracks
  (`TODO(ui-dl)` in `LibDownloads`).
- **Player**: every Play goes to the player's controller (`LocalAppServices.current.player`). Track rows become
  `PlayerTrack`s in `LibPlayer.kt`; tracks played from a release page carry that page's record (a version opened by
  `?record=`) and its held cover, so the node fetches the version shown and the player shows the large picture.
  Rows and the release page's Play read what is loaded from the player's state, changing only when the loaded track
  or play/pause changes.
- **Play next / Add to queue** in the release and track menus: the player offers them and the brief asks for
  enqueueing; the desktop has no queue actions in its menus. No snackbar after them: the queue in the player shows
  what was added, and a message for every tap would be noise.
- **Open folder** is not offered: the node's folder paths are not openable in an Android file manager.
- **Act-as** (the desktop's acting identity) is not offered: the app acts as its main identity everywhere.

## Open

- On a tablet (navigation rail) while something plays, an empty band the height of the taskbar sits between the
  Library and the mini player: the mini player pads itself for the taskbar, and the Library's scaffold pads for it
  too. The shell should consume the bottom inset above the mini player while it shows; the shell and player areas
  own it.
- A first follow from a fresh install needs a follow link: the Library menu's Follow by link… opens the settings
  area's screen, still a placeholder in this branch. The Library follows users it already sees through followed
  peers.
