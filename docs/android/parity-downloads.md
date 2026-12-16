# Downloads, Import and Review: Android parity with the desktop app

Every feature of the desktop's downloads and import areas (`crates/szn-app/qml`: DownloadsTab, JobFacts, PiecesMap,
DownloadWindow, TemplateField, ImportWindow, ReviewWindow, ImportReview, TextWindow, TextView, and the setup's rips
step in Setup) with its state in the Android app (`android/app/src/main/kotlin/io/github/defvs/sazanami/downloads`
and `.../review`). Status: **done**, **partial**, **missing**, or **n/a** (not applicable, with why). Decisions taken
on the way, with their reasons, follow the tables.

## Features

### Downloads tab (DownloadsTab)

| Desktop | Android | Status |
|---|---|---|
| One list of every download job, orphaned download and upload, refreshed every second | Same rows (`Transfers.kt`, the rules of `transfers.rs`), polled every second while the tab is on screen | done |
| State filters with counts: All, Downloading, Paused, Done, Failed, Cancelled, Uploading | Filter chips with counts, in one scrolling row | done |
| Columns: name, size, progress bar and %, state, down and up rates, ETA, peers, added | Two-line row: title, then state or waiting reason, %, rates, ETA; a progress bar; size and peers on the right | done |
| Click a column to sort, again to reverse | "Sort by" menu (Added, Name, Size, Progress, State, Down, Up) with the direction | done |
| Rows without a value sort last either way; ties newest first | Same (`Transfers.view`) | done |
| Selection (click, Ctrl/Shift-click) | Long press starts selecting; taps add or remove; a contextual bar with the count, Select all, Close | done |
| Toolbar: Resume, Pause, Cancel (selection), Open folder, Clear finished | Contextual bar on a selection: Resume, Pause, Cancel; the top bar's menu: Clear finished | done |
| Cancel asks first ("Cancel this download?", "Cancel N downloads?") | Same, in an AlertDialog | done |
| Row menu: Resume, Pause, Cancel, Open folder, Open release | Row's ⋮ opens a bottom sheet with the same lines | done |
| Open folder: the system file manager on the output | Opens the folder in the Files app when it is on shared storage; a message when no app can open it | partial (folders inside the app's own storage cannot be opened by other apps) |
| Waiting reasons (no peers, not held, busy, not answering; group variants) | Same words, from `Fmt.waiting` | done |
| Empty list | Blank list, as the desktop | done |
| Node offline | "Not connected" line instead of the list | done |
| Double-click a row: details pane | Tap a row: the job screen | done |

### Job details (the details pane: General, Peers, Files, Pieces)

| Desktop | Android | Status |
|---|---|---|
| General: release, artist, state, size, done, speed, ETA, uploaded, peers, pieces, added, started, completed, saved to, template, extras, cover, ZIP, group, error, missing files (JobFacts) | Same facts in a two-column list; Pause, Resume, Cancel and Open folder buttons on the screen | done |
| Peers: key or name, address, pieces given, rates | List of peers with name or short key, pieces given and rates | done |
| Files: path, size, held or missing; the top folder all share dropped | Same; the shared top folder is the list's heading | done |
| Pieces map: one cell per piece, held/missing colours, count | A Canvas grid of the pieces with the count line, in the theme's primary and surface colours | done |
| Upload's details: peers | Same (General and Peers) | done |
| Orphaned download | Shown from the list; no actions (as the desktop) | done |

### Download window (DownloadWindow, TemplateField)

| Desktop | Android | Status |
|---|---|---|
| Heading "Download <title>" with the release's artist, size and track count | Full-screen page: cover, "Download <title>", artist line | done |
| Save to: folder field and Choose… | Read-only field and Choose…, the system folder picker | done (through the interim storage stand-in, see below) |
| A group's release: no folder choice, "Shared with <group> only" | Same | done |
| Name template with placeholder buttons, Original layout hint | Monospace field; placeholder chips insert at the cursor; empty means the original layout | done |
| Example of the first file's name, error when the template is refused | Same (`POST /api/name`, 250 ms after the last key); the node's error without its list of placeholders | done |
| Extras: All, None, Some (with kinds), Auto | Drop-down menu; Some shows filter chips for the kinds | done |
| Embed cover | Checkbox | done |
| Apply suggested corrections, with the corrections table | Checkbox and the corrections listed in a card | done |
| One ZIP, as published (puts the template aside, ticks all tracks) | Same; only for one release, as the desktop | done |
| Tracks: tick which tracks to download; "Download N tracks" | Track list with checkboxes; the footer counts the tracks and size | done |
| Several releases' tracks at once (from the Tracks results) | `Route.DownloadTracks`: one request per release, errors named by release | done |
| Cancel, Download; errors shown in the window | Close/Cancel, Download; errors in the bottom bar | done |

### Import (ImportWindow)

| Desktop | Android | Status |
|---|---|---|
| Import… opens a folder browser (up, list, path field); a folder or a ZIP is opened | The Library menu's Import opens a sheet with Folder and ZIP file; each opens the system picker | done |
| Drag and drop a folder onto the window | — | n/a (no drag and drop between apps on a phone) |
| The import opens its review window | The sheet becomes the review screen | done |
| Errors opening the folder | "Could not import <name>" dialog with the node's message | done |

### Review (ReviewWindow)

| Desktop | Android | Status |
|---|---|---|
| Reading state while the node reads the files ("Reading the files…") | Same, with a progress line; the import is polled every 700 ms | done |
| Head: cover, title, artist, facts (kind, tracks, length, format), "Signed by" in Edit, path | Same | done |
| Failure text when the import failed | Same | done |
| Findings: problems first, then "N things to check" (highlights, de-duplicated) with Show/Hide, then notes | Same order and grouping, in a scrolling card | done |
| A finding's file and line open the text at that line, or the file in the Files tab | Same; texts open full screen with the line marked | done |
| Tabs Release, Files, Tags | Same, Material tabs | done |
| Release fields (title, artist, date, label, catalog, event, folder, comment, store, URL) sent as typed | Same fields; sent 700 ms after the last key and before signing | done |
| Files: role, size, warnings; View text files; Drop/Keep a file | Same | done |
| Dropped files kept in the list, marked | Same | done |
| Tags tab: one row per audio file, number, title, artist, edited and unwritable marks | Same; a row opens the tag editor | done |
| Tag editor: name/value rows, Add tag, remove, Set on all tracks, unwritable reason, errors | Separate screen with the same parts | done |
| Blocked import: Sign disabled, the blocking findings shown | Same | done |
| Signed state (Edit of a signed release: "Sign replacement") | Same | done |
| Share box: share or add the folder (for everyone or for the group), with the other files count | Same texts and the same `POST /api/library/add` body (`shareOffer`) | done |
| "Others cannot download this release" warning when the folder is not shared | Same | done |
| Sign as <identity> for <everyone or a group>; defaults (the folder's single group) | Two drop-downs with the same defaults | done |
| Signing for everyone a folder shared with groups only asks first | Same question | done |
| Discard (when nothing else holds the import), Cancel, Sign | Same buttons and rules | done |
| "Signed X." / "Signed a replacement record for X." and files that keep their old tags | A toast with the same words | done |
| Text window (TextWindow, TextView): path, release, the text in monospace, lossy note, line marked, error | Full-screen text: title, artist · title, monospace text without wrapping, horizontal and vertical scroll, lossy note, line marked, selectable | done |
| A release's file not held here is fetched from peers to read it | Same (`/api/files/fetch`), "Not found on the network." otherwise | done |

### Setup: your rips (Setup, ImportReview)

| Desktop | Android | Status |
|---|---|---|
| Waits for the library folders' first scan | Same, with the scan's progress | done |
| Lists the rips found (logs, cue sheets, tracks), looks each up on the network | Same, one lookup at a time; already known rips say who signed them | done |
| Skip, Sign the ticked rips, Continue | Same | done |
| One review per rip: findings, files (View/Drop), tracks, release fields with Edit | Same, in the setup's page style; Skip discards, Sign signs, then the next rip | done |

### Not in this area

| Desktop | Where on Android |
|---|---|
| Download progress in the system tray | plat's notification (reads `GET /api/downloads`; no hook needed here) |
| Download settings defaults (folder, template, extras) | ui-set's Settings; the page reads `/api/settings` for its defaults |
| Release page download bar, "Show in Downloads" | ui-lib |

## Decisions

- **Import is a sheet over the screen it is opened from.** The mockup shows Import as a sheet with two choices; the
  route is a Navigation 3 dialog entry holding a Material `ModalBottomSheet`, so the Library stays visible behind it
  and Back closes it. Once the import starts, the review replaces the sheet in the back stack, so Back from the
  review returns to where Import was opened.
- **The system pickers replace the desktop's folder browser.** Android apps cannot list shared storage freely; the
  Storage Access Framework's pickers are what users know.
- **Interim storage (`DlStorage`, marked `TODO(vfs)`).** Until vfs's storage package is merged, a picked folder or
  ZIP is copied into the app's cache and imported from there, and download folders are kept as granted tree URIs
  mapped to paths on shared storage. Reviews show cache copies by their name only. Once vfs lands, the copy goes
  away and the node reads the picked place directly.
- **The sign message is a toast.** The app has no shell-wide snackbar host, and the Library's snackbar belongs to
  ui-lib; a toast survives the review screen closing. A shell-level snackbar host would be better (open issue).
- **The tag editor is its own screen.** On a phone the desktop's side-by-side list and editor do not fit; the
  editor saves to the node as typed (600 ms after the last key and before leaving), and the review reloads the tags
  when it comes back.
- **Texts open full screen**, with the finding's line marked and scrolled to, in the review and in the setup alike:
  logs and cue sheets need the whole width.
- **The setup takes rips from every library folder.** The route carries no music folder; every library folder was
  just added by the setup anyway.
- **The download page, review and texts are full screen** (no navigation bar or mini player): they are tasks with
  their own Close or Back and a bottom action bar.
- **Sort becomes a menu, selection is by long press, the row menu is a bottom sheet**: a list has no column headers,
  right-click or modifier keys on a phone.
- **No QML logic moved into the daemon.** The review's rules (share offer, default group, sign body, things to check)
  and the transfers list are small and only the UIs use them; they are written again in Kotlin with unit tests
  (`ReviewHelpersTest`, `TransfersTest`, `DlFormatTest`). SPEC §10 is unchanged.
- **A job route takes a row key or a bare id** (`d:12`, `o:9`, `u:ab` or `12`), so other areas can link a job by its
  id.

## Notes for other areas

- ui-lib: `Route.Text(blob, name, release = <version>, path = <file path>)` lets the text screen fetch a file the
  phone does not hold; the release page now passes only the blob and name.
- ui-lib: picked tracks can open `Route.DownloadPage(release, pcmIds)` for one release or `Route.DownloadTracks(picks)`
  for several (the `TODO(ui-dl)` in `LibDownloads`).
- plat: the notification can poll `GET /api/downloads` and reuse `TransferRow` (pure) for progress and states.
