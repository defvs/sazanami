# Android: the platform layer

How the node behaves on a phone and how the app keeps it running: networking in Rust, the foreground service, jobs,
notifications, permissions and battery. The exact formats are in SPEC.md (§8, §10); this file says what was decided
and why.

## Phone networking

### QUIC on Android 17 kernels

Some Android 17 kernels refuse a `sendmsg` that carries the ECN control message with `EIO`, where others say
`EINVAL`. quinn-udp 0.5 falls back to sending without it only on `EINVAL`, so QUIC sent nothing and every QUIC
connection failed silently (TCP still worked). quinn fixed it in quinn-udp 0.6.2, but quinn 0.11 (and so libp2p-quic
0.14) needs quinn-udp 0.5.

- `vendor/quinn-udp` is quinn-udp 0.5.16 with the one-line fix (`EIO` as well as `EINVAL` turns the fallback on),
  used through `[patch.crates-io]` in the workspace `Cargo.toml`.
- Drop the copy when libp2p-quic moves to quinn 0.12 / quinn-udp 0.6.2 or later.
- The same first `EIO` also turns off segmentation offload (GSO) for the socket: quinn-udp does that on any `EIO`
  or `EINVAL` and logs "`libc::sendmsg` failed with Input/output error; halting segmentation offload" once. Left as
  it is: without GSO each datagram is its own `sendmsg`, about 1,500 calls a second at 2 MB/s, which a phone does
  not notice. At most the first batch of datagrams is dropped, and QUIC sends it again.

### QUIC connection migration

libp2p-quic 0.14 turns QUIC connection migration off on the server side. A phone that moves between Wi-Fi and mobile
data, or whose carrier NAT rebinds its port, then loses every connection it accepted.

- `vendor/libp2p-quic` is libp2p-quic 0.14.0 with a `server_migration` field on its `Config`.
- Every node accepts migration (`NodeConfig::quic_migration`, on for desktop nodes too): it costs nothing, and a
  desktop node is what a phone is connected to when it moves.

### Timers

Every keep-alive and probe wakes the phone's radio, which then stays in high power for several seconds. A phone uses
longer timers (`szn_net::Timers::phone`):

| Timer | Desktop | Phone |
|---|---|---|
| QUIC keep-alive | 5 s | 25 s |
| QUIC idle timeout | 10 s | 60 s (under the 65 s median carrier NAT timeout) |
| Ping | 15 s | 2 min |
| Identify | 5 min | 30 min, pushed at once when the listen addresses change |
| Kademlia bootstrap | 5 min | 30 min, and after a network change |
| AutoNAT probe | 5 s | 60 s |
| Announce tick | 60 s | 5 min (`announce_tick_secs`) |

### The phone profile

The setting `net_profile` (`desktop` or `phone`, restart) picks the timers above and these defaults. The Android
build defaults to `phone`; the desktop app and the CLI to `desktop`.

- A DHT client always (never answers DHT queries for others, even with a public IPv6 address).
- No AutoNAT server and no relay server, whatever `relay_server` says for the public node. Group nodes serve as relays
  for their members only when `relay_server` is on.
- mDNS and UPnP off by default (they stay restart settings, as on the desktop; the prototype shows the restart note).

### Switches the app flips while the node runs

The app reports the device's default network with `POST /api/network` (SPEC §10) on every change; the daemon derives
three switches and applies them to the public node and every group node at once, with no restart:

| Switch | Off when |
|---|---|
| Serving (pieces, files, announces, relay reservations) | on a phone before its first report; with no network; with Data Saver on; on a metered network while `wifi_only` is on |
| Downloads | held on a metered network while `wifi_only` is on, until the user allows them (`metered_downloads`, kept until the node stops). A held download shows `waiting: metered` |
| Local network (mDNS, UPnP, dials to LAN addresses) | without the local network permission (Android 17); on mobile data; with no network |

- The local network switch gates dials in the transport, so addresses learned from identify or the DHT cannot reach
  the LAN either. Turning it off closes the open LAN connections; mDNS and UPnP stop (UPnP removes its mappings first,
  within 10 s).
- Serving off answers `busy` to piece, file and `Have` requests, stops announcing and drops relay reservations.
- `wifi_only` (on by default, live) is the "serve and download only on Wi-Fi" setting. Off: the phone serves and
  downloads on mobile data too (still not with Data Saver).
- On a metered network the sync loop waits `metered_sync_interval_secs` (15 min by default, live) instead of
  `sync_interval_secs`.
- A desktop node gets no report and keeps every switch on.

### Network changes

A report whose opaque `network` name differs from the last one means the device moved. Each node then starts over
on the new network at once instead of waiting for its timers:

- forgets the external addresses it learned (keeps configured ones), the AutoNAT verdicts and candidates;
- drops its relay reservations (and their cooldowns) and takes new ones;
- closes relayed and TCP connections (QUIC ones migrate);
- recreates mDNS and UPnP;
- redials the bootstrap peers and runs a Kademlia bootstrap;
- wakes the sync loop.

The app debounces the system's callbacks (2 s) so a flapping network makes one report.

### Left as they are

- Addresses: candidates come from identify and are advertised only once AutoNAT confirms them, so carrier NAT
  (100.64/10), CLAT (192.0.0.0/29) and link-local addresses are not advertised without extra filtering.
- Proposal for the owner: a desktop node keeps sending a QUIC keep-alive every 5 s on each connection, which also
  wakes a connected phone's radio. Desktop nodes could use 15 s keep-alive and 30 s idle for peers that look like
  phones (or for everyone). Not changed: it changes how fast desktops notice dead peers.
- Found, not changed (it is the node's, not the phone's): an `upload_rate` under about 8.7 kB/s serves no full piece.
  The rate holds an answer back for its whole length (1 MiB at 8 kB/s: 131 s) and then sends it at once, so it
  leaves after the asker's 120 s timeout, every time; the asker drops the node after three rounds. Answers that wait
  behind another (up to `PACE_BACKLOG_MAX`, 30 s) need about 11.7 kB/s. Seen with the phone at 8,000 B/s: the
  downloader got one short last piece (382 kB) in 14 minutes, then nothing. Proposal: send a paced answer in parts
  as the rate allows, or answer `busy` when it cannot arrive in time, and give the setting a floor of 16 kB/s
  meanwhile.


## The app's platform layer

Kotlin package `io.github.defvs.sazanami.platform`; one instance, `AppServices.platform` (`Platform`), installed by
the Application.

### When the node runs

One process. `NodeKeeper` keeps the node running while something holds it, and stops it 5 s after the last hold goes
(a quick return to the app does not restart it):

| Hold | Taken by | While |
|---|---|---|
| `visible` | the process lifecycle | an activity is started |
| `sharing` | `NodeService` | background sharing runs |
| `downloads` | the transfer watcher | a download is running or rebuilding |
| `downloads-job` | `DownloadJobService` / `DownloadService` | the job or service carrying downloads runs |
| `sync` | `SyncJobService` | a periodic sync round |
| `playback` | the player (`platform.keeper.hold(Hold.PLAYBACK)`) | playing |

What keeps the process when the app is out of sight:

- **Background sharing** (off by default; Settings › Background and battery, the Permissions step, the first-Back
  offer): `NodeService`, a foreground service of type `specialUse` (subtype: peer-to-peer sharing of the user's
  library). Started when the user turns it on, each time the app comes to the foreground with it on, and at boot or
  after an update (`BootReceiver`); `START_STICKY`. Its notification is the node's: "Node running", "4 peers · ↓ 1.23
  MB/s · ↑ 310 kB/s" (or why it does not share: no network, mobile data with Wi-Fi only, Data Saver), and Quit.
- **Downloads**: on Android 14 and later one user-initiated data transfer job (`DownloadJobService`, id 1,
  persisted, any network); on 13 and below a `dataSync` foreground service (`DownloadService`). Started while the app
  is visible as soon as a download runs (the system refuses both from the background), whether or not background
  sharing is on; each ends 10 s after no download runs. A job stopped by the system (network lost, pressure) asks to
  be run again while downloads remain.
- **Sync with background sharing off**: `SyncJobService`, periodic every 4 h (flex 1 h), unmetered network while
  "Share and download on Wi-Fi only" is on, battery not low, persisted. It starts the node, waits 20 s for peers,
  posts `/api/sync`, waits for the round (at most 8 min) and lets the node stop. With sharing on it only asks for a
  round.

Quit (the node's notification, the Library menu, the first-Back offer) closes the app's activities, stops
`NodeService`, the downloads job or service and the node, and removes the node's and the running downloads'
notifications (finished downloads' stay). Background sharing stays on as a setting: it starts again the next time the
app opens.

### Notifications

Channels: `node` "Sharing" (low, no badge), `downloads` "Downloads" (low, no badge), `downloads_done` "Finished
downloads" (default). Ids: 1 the node's, 2 the downloads' group summary (the downloads job's or service's own
notification), then two per download (running, ended).

- One notification per running, rebuilding or paused download, in one group: title, "42.0 % · 1.23 MB/s · 2 min 6 s"
  (or "63.5 % · No peer online", "Paused · 42.0 %"), progress, Pause or Resume, Cancel. Updated with each poll of the
  node's API (2 s with the screen on or the app visible, 5 s while bytes move with the screen off, 10 s otherwise).
- A notification is posted again only when what it shows changed (or it no longer shows), and posts are 300 ms
  apart: Android drops an app's updates past 5 a second (four downloads, their summary and the node's made 6 posts
  per poll, and over a hundred were dropped in a few minutes), and each repost collapsed a notification the user had
  opened.
- Cancel opens the app on Downloads and asks "Cancel the download of …?" first.
- Resume works in place while background sharing runs; otherwise it opens the app (which starts the node and the
  downloads job: the system refuses both from the background).
- A download seen running in this process gets "Done · 196 MB" or "Failed: …" when it ends; tapping opens its page.
- The notifications permission (Android 13+) is asked in the Permissions step and from Background and battery; once
  refused twice (the system then stops asking), Allow opens the app's notification settings.

### Network and permissions

- `NetworkMonitor` reports the default network to the node (`POST /api/network`, 2 s after the last change, at once
  at each node start), and Data Saver and the local network permission. It holds Wi-Fi's multicast lock only while
  mDNS can run (Wi-Fi, the local network allowed, the `mdns` setting on).
- The local network permission (`ACCESS_LOCAL_NETWORK`) applies on Android 17 with targetSdk 37. Without it the node
  dials no LAN address and runs no mDNS or UPnP (`lan` off); the Permissions step and Background and battery say
  "Not allowed · peers on this network are not found". Android 17's question for it reads "Allow Sazanami to find,
  connect to, and determine the relative position of nearby devices?" (the nearby devices group).
- Downloads held on mobile data (`waiting` `metered`), and a track that plays from peers while they are held (its
  preview is a download too): while the app is open it asks "Use mobile data?", again for a new download or track
  or on another network. Wait for Wi-Fi leaves them held (the player says "Waiting for Wi-Fi"); This time sets
  `metered_downloads` for the app session (sent again with each report, so a node restarted while the app was away
  keeps it; Quit and turning "Wi-Fi only" on end it); Always turns `wifi_only` off.
- Battery optimization: the app asks directly (`ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`): GitHub and F-Droid
  builds only, where it is allowed. "Turn off" in the Permissions step and Background and battery; while background
  sharing is on and optimization is on, the row says "Android may stop sharing in the background".
- Wake locks: none while idle. While bytes move with the app out of sight, a partial wake lock taken a minute at a
  time, at most 90 min per 24 h (Android vitals flag more than 2 h).

### Screens and components for other areas

- `PermissionsStep(onDone)`: the first start's Permissions step (`Route.SetupPermissions`; in the setup flow it goes
  on to `Route.SetupFollow`). A node set up without it (today: every node, as the setup screens are placeholders)
  gets it once when the tabs show; there Back counts as Skip.
- `BackgroundSettings(nav)`: Settings › Background and battery (`Route.SettingsBackground`).
- `PlatformOverlays(navigator)`: in AppShell, over the tabs: the Permissions step gate, the first-Back offer, the
  Cancel question, the mobile data question.
- `RestartButton(modifier, onRestarted)`, `RestartNote(modifier, onRestarted)` ("Takes effect after a restart." and
  Restart), `RestartSettingSwitch(key, label)` (a boolean restart setting with the note when pending);
  `platform.restart()` underneath. Settings › Node and app (ui-set) puts `RestartNote` under each setting in
  `pending` of `GET /api/settings`.
- `platform.keeper.hold(Hold.PLAYBACK)` / `release` (player), `platform.quit()`, `platform.network.view` (the node's
  network answer), `platform.transfers.state` (peers, rates, downloads), `platform.permissions`.
- Debug builds (intent extras of the launcher activity, outcomes in logcat under `szn-platform`; behind
  `BuildConfig.DEBUG`, so R8 drops them from release builds): `--es szn.plat restart` opens a screen with the local
  network restart settings and Restart; `--es szn.plat.call '<METHOD> <path>'` (with `--es szn.plat.body '<json>'`)
  calls the node's API once it runs and logs the answer.

### Decisions

- One process, not a separate `:node` process: the node is in-process (UniFFI), and Android 17's memory limit is per
  app anyway.
- The downloads job runs whether or not background sharing is on (one rule; it costs a second notification only
  while downloads run, and that notification is the downloads' group summary anyway).
- The sync job runs every 4 h, on Wi-Fi when Wi-Fi only is on, with the battery not low.
- Background sharing restarts at boot and after an app update when it is on.
- Quit does not turn background sharing off.
- The first-Back offer: once, only while background sharing is off; dismissing it counts as shown.
- The Permissions step is optional (Skip and Continue both go on; each row acts at once).
- Rates in notifications are SI with three significant digits, like the desktop app.
- The Kotlin bindings are generated with `java_8_compatible` (`crates/szn-mobile/uniffi.toml`): by default they call
  `Reference.reachabilityFence`, which Android has from 9 (API 28) on, and the app closed as it started the node on
  8.0 and 8.1. With it, objects are kept alive by a volatile write and freed by JNA's cleaner on every version.

### Backups

Kotlin package `io.github.defvs.sazanami.backup`; one instance, `AppServices.backup` (`Backups`), made before the node
first starts. SPEC §10, Backups, has the file and the restore rules.

- **The copy for Android's backup**: `filesDir/backup/sazanami.szbackup`, given to the node as its system backup file
  (`NodeController.setSystemBackup`, `Options::system_backup`). The node rewrites it on the automatic copies'
  schedule (a minute after a change that matters settles, and daily), whether or not the copy into a folder is on,
  without the small blobs when the whole file is over 25,000,000 bytes (Android's quota per app is 25 MB). Settings ›
  Backup shows its time and size, "Without the small files" and its error.
- **The backup rules** (`backup_rules.xml` for Android 8 to 11, `data_extraction_rules.xml` for cloud backup and
  device transfer on 12 and newer) include that file only. The node's folder (keys, database) stays in
  `noBackupFilesDir`, which Android's backup never takes; the app's preferences and the queue stay out too (the
  preferences travel inside the backup file). No Google Play services: the system's backup transport takes the file
  (Google's backup, Seedvault, a phone-to-phone transfer).
- **Brought back**: Android puts the file back at install, before the app first runs. When the app starts with no
  node and the file there, `Backups` copies it to `noBackupFilesDir/brought-back/` and gives the node no system
  backup file until the restore step is done: the file in `filesDir` stays as it came back, so Android's backup
  keeps it meanwhile (a new node's own copy, nearly empty, would replace it). After the node's first start
  (`SetupNode`), the restore step (`Route.SetupRestore`) comes when the root key is in hand (the identity came back
  from its words or root key file) or the file is the new node's identity's; a file of another identity is dropped.
  The step offers it as "Android's backup" with its size and, the root key being in hand, when it was made (the file
  is opened at once); Browse… picks another file. Skip or a restore deletes the copy aside, and the node writes its
  own copy for Android's backup from its next start; so does an app start with the node set up (the app was stopped
  during the step, which does not come again).
- **The automatic copy into a folder**: the folder comes from the folder picker with a persisted grant, as library
  folders do (`FolderGrants`); `backup_dir` is its device path, and choosing it turns `backup_auto` on. The node
  writes into it through `szn_sys::vfs`, as into a library folder's tree (a temporary file, then a rename, each
  copy under its own name), so no app code runs for it: copies are made whenever the node runs (the app in sight,
  background sharing, the sync job). Choosing another folder gives the old one's grant back unless a library folder
  or the download folder needs it; removing a library folder keeps a grant that the copies' folder needs.
- **Save a backup…**: the system's save dialog (Documents first, `sazanami-backup-<time>.szbackup`);
  `NodeController.backupSave` writes the node's whole file (`GET /api/backup/file`) into it. **Restore a backup…**: the
  system's open dialog, then the restore page.
- **A restore** goes in steps through `NodeController` (crates/szn-mobile, backup.rs): `backupLoad` (the file, read
  whole; refused at once when it is another identity's: the root key's in hand, else the running node's),
  `backupOpenHeld` / `backupOpenWords` / `backupOpenKeyFile` (opens and checks the whole file; what it holds,
  counted), `backupRestore(settings, folders, revokeOld)` (the report, JSON), `backupForget`. The root key, the file
  and its opened contents stay in the native library between the steps and are wiped after the restore, on Skip or
  Cancel, and when an identity is set up again; Kotlin holds the words only in the words field. The first start's
  words or key file (`restoreFromWords`, `restoreFromKeyFile`) leave the root key in hand for the restore step, so the
  user gives them once.
- **What comes back**: at the first start the settings, the library folders and the app's preferences (the node is
  new), with Revoke the old install offered (off); from Settings, Settings and Library folders are a checkbox each
  (off; the app's preferences go with Settings), and Revoke the old install (off). A folder grant cannot come back,
  so the report lists every library folder of the backup by its old name with Choose…; the folder picked is added
  with the old one's sharing and groups (`POST /api/library/add`). The download folder and the automatic copy's
  folder, when the backup's is not found here, are listed there too; picking one sets it, and the copies' folder
  also brings back the backup's on or off for the automatic copy (`POST /api/settings`). The report names each
  setting as the Settings pages do (Settings, Not set with why, Takes effect after a restart with Restart), from the
  node's table shared with the desktop app (`szn_daemon::backup::names`, through `backupSettingName`,
  `backupNotSetWhy` and `backupSystemName`). The report stays on the Backup page (Last restore) while the app runs.
- **The first start after a restore** (`SetupSteps`, kept in `Backups.setupSteps` while the setup runs): the name
  step is left out when the profile came back with a name, Follow when follows came back, the music step when
  library folders came back and none is to pick again; Permissions always shows (this device's). With folders to
  pick again (every library folder on a phone, and the download folder or the copies' folder when not found), the
  music step lists them (the report's list, Choose… each), then Continue or Skip ends the setup (the rips in them
  were signed before). A step that shows shows what is there (the name, the follows in order).
- **Pickers stop the node**: a picker covers the app, so the node stops 5 s later (as when the app leaves the
  screen). What comes after a pick, and the Backup page's polls, wait up to a minute for the node to run again.
- **The app's preferences** (`prefs.android` in the file): `theme` (`system`, `light`, `dark`), `dynamic`, and
  `library {hidden, sources_off}` (the Library's kept filters); not the queue. Sent with `POST /api/backup/prefs`
  whenever they change while the node runs (and once each time the app starts), applied after a restore.

### Checked

On emulators (Android 17 / API 37, Android 16 / API 36, Android 8.0 / API 26) with the debug build, against two
desktop nodes on the host: one to download from, one downloading from the phone.

- The Permissions step on API 36 and 37, every path (each Allow, Skip, Continue, Back). On 37 the local network
  question, refused (`lan` off, the rows say so) and allowed. Skip and Continue sat under a 3-button navigation bar;
  fixed.
- Background sharing on: the node's notification with live peers and rates, its service of type `specialUse`;
  started again at boot and after an app update. The battery row and the direct request. Quit stops the node, the
  service and the notifications, and keeps the setting. Restart has the node back in about 0.4 s and clears the note.
- Doze (API 37: screen off, unplugged, `dumpsys deviceidle force-idle`, battery optimization off, background sharing
  on): in 30 minutes of deep idle the phone served a desktop node 21.2 MB, two releases with every piece from the
  phone, at its 12.5 kB/s upload limit (11.4 kB/s on average). The app used 34 s of CPU and 1 min 50 s of partial
  wake locks (1 min 38 s its own, the rest the system's for notification posts), and no multicast lock (mDNS off).
  The emulator does not suspend its CPU in Doze, so this shows the app is let through (no network cut, no service
  stopped), not what the radio costs.
- Background off: leaving the app stopped the node 5.6 s later. A forced sync job started it, waited for peers, ran a
  round and let it stop (41 s, then 5 s). The first-Back offer showed at the first Back from the Library root, Quit
  closed the app and stopped the node, and the next Back left without it.
- Downloads (API 37): one went on after leaving the app, in the user-initiated data transfer job, with Pause, Resume
  (opens the app with background sharing off), Cancel (asks in the app), the done notification, and the mobile data
  question. On Android 8.0 (API 26) the same in the `dataSync` service, which ended 10 s after the last download,
  with Pause and Resume in place from the notification while background sharing ran.
- Android 8.0 (API 26): the app closed at start until the bindings change (Decisions); since, the Permissions step
  (Notifications "Allowed", no local network row), background sharing's service (service types start with Android
  10), the battery request, Quit from the node's notification, the node stopping after leaving with sharing off, and
  a forced sync job.
- Notifications: with four downloads, Android dropped 103 updates ("Shedding notify") in a few minutes before posts
  were deduplicated and spaced, none in 90 s after.
- Tests: 32 unit tests (Robolectric, on SDK 36: Robolectric has no SDK 37 yet), 6 instrumented tests on API 26, 36
  and 37 (`connectedDebugAndroidTest`); lint clean.
- Backups (API 36 and 26, the local backup transport, `bmgr`): Android's backup took the manifest and
  `f/backup/sazanami.szbackup` only, through `backup_rules.xml` on API 26 and `data_extraction_rules.xml` on API 36,
  there as a device transfer too (`backup_local_transport_parameters is_device_transfer=true`); uninstalled and
  installed again, the file came back before the first start, was offered by the restore step after the words or the
  root key file, stayed as it came back while the step waited, and restored follows (order kept), limits, a group with
  its folder in app storage, settings, the theme, and the folders to pick again (library, copies' folder); the node
  wrote its own copy from its next start. Save a backup… to Download and Documents, Restore a backup… from Settings
  with the words and with the root key file, the automatic copy into a picked folder, a desktop backup
  (`szn backup save`) restored at the first start, and a phone's restored by `szn init --recover --backup`. Not
  checked: Google's backup or Seedvault (no Play services on these images) and a transfer between two devices.
- Not checked: Android 8.1 to 15 (API 27 to 35); a real phone, its radio and its Doze.
- On the shared test host under heavy load (load average over 100), QUIC between the emulator and the host's nodes
  stalled while TCP kept going; the checks used TCP. Not seen without that load.
