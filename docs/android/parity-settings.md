# Parity: first start and Settings (ui-set)

The desktop's first start (`Setup.qml`, `IdentitySetup.qml`, `ConnectView.qml`), Settings tab (`SettingsTab.qml`,
`FoldersPane.qml`, `FollowPane.qml`, `IdentityPane.qml`, `NodePane.qml`), `AddIdentityWindow.qml` and
`RevokeWindow.qml`, against the Android app (`android/app/src/main/kotlin/io/github/defvs/sazanami/setup` and
`settings`). Groups are in [parity-groups.md](parity-groups.md). Status: done, partial, missing, or not applicable.

## First start

| Desktop | Android | Status |
|---|---|---|
| Identity choice: "Your identity", New identity / I already have one | `Route.SetupStart` | done |
| New identity: root key file (save dialog), passphrase and Again, Back / Create | `Route.SetupNew`: the system's save dialog (`ACTION_CREATE_DOCUMENT`, `sazanami-root.key`, Documents first) | done |
| Recovery words, 24 numbered, "Keep a copy of it offline" | `Route.SetupWords`: 2 columns filled top to bottom | done |
| I already have one: Recovery words or Root key file, passphrase when the file has one | `Route.SetupHave`: segmented switch; the file's passphrase field shows only for an encrypted file | done |
| Restore from words writes the root key file | the file is optional on the phone (see Decisions) | done |
| Starting the node, error, Try again | `Route.SetupNode` | done |
| Restore a backup (skippable), right after the identity came back from its words or root key file | `Route.SetupRestore` (backup's step): the file Android's backup brought back, or one picked, with its size and when it was made (the root key the words or file gave opens it at once; see docs/android/platform.md, Backups) | done |
| After a restore, only the steps whose content did not come back: the name step when the profile has no name or the download folder is not on this computer, Follow when nobody is followed, the music folder when no library folder came back (those not on this computer listed to pick again, each with Browse…) | the same (`SetupSteps`); Permissions always (this device's); the download folder, when it is to pick again, and every library folder (a grant cannot come back) are listed on the music step to pick again, each with Choose… | done |
| Name and download folder, Skip / Continue | `Route.SetupName`: name and picture (Photo Picker), folder through the folder picker | done |
| (none) | `Route.SetupPermissions` (platform's step) | n/a here |
| Follow someone: field, Follow, "Following" names (those followed already, in order), Skip becomes Continue | `Route.SetupFollow` | done |
| Your music folder: path, "Share <path>?", Share / Don't share, Skip | `Route.SetupMusic`: folder picker | done |
| Your rips, then one review per rip | `Route.SetupRips` (ui-dl's step) | n/a here |
| No Back after the identity step | Back does nothing on the words, node and name steps | done |

## Settings index

| Desktop | Android | Status |
|---|---|---|
| Section list: Library folders, Following and trusts, Groups (only with a group), Identity, Node and app | Settings tab: the same rows with a line each (counts, the main identity's name), plus Background and battery (platform) | done |
| Backup section | a Backup row ("Last copy <time>" once a copy was made) opening `Route.SettingsBackup` (backup) | done |
| Library menu "Follow by link…" opens Following with the field focused | `Route.FollowLink(link)`: the Following pane, field prefilled and focused | done |

## Library folders

| Desktop | Android | Status |
|---|---|---|
| Add folder…: path, Choose…, Share it / Share with (Everyone, groups, Nobody), Add | "Add folder…" row: a dialog with the folder picker and the same share choice | done |
| Table: folder (+ " (downloads)"), shared, tracks, size, scanned / "Scanning N %" | one row per folder with the same facts and a progress bar; refreshed every 2 s | done |
| Shared check box, or "Shared with" menu (Everyone, groups, Nobody) | row menu (⋮): a sheet with Shared with (check rows), Rescan, Remove | done |
| "Share <path> with everyone?" when it had groups only | same question | done |
| Rescan | in the row's sheet | done |
| Remove, "Remove <path> from the library?" | in the row's sheet, same question; the folder grant is given back unless another folder needs it | done |
| Scanning: Watch the folders for changes, Rescan every N min (0: Never) | Rescan every, under the list; no Watch switch (see Decisions) | differs |
| A folder that went away (offline) | a folder no grant covers shows "No access to this folder" and Allow access…, which opens the picker there and rescans once the folder is picked | done |

## Following and trusts

| Desktop | Android | Status |
|---|---|---|
| Field "Follow link or key", Follow / Trust / Block, the refusal under it | same; Go on the keyboard follows | done |
| Followed: #, avatar, name (link), records, feed (quota or "Blocked by NAT"), limit | rows with handle, place, avatar, name, "N records · Feed … · Raised limit" or "Blocked by NAT"; a tap opens the user page | done |
| Up / Down | the row's sheet, and drag by the handle (long press) | done |
| Raise limit, Default limit (raised only), Unfollow with "Unfollow <name>?" | the row's sheet | done |
| Trusted: name, Trusted by (You, local names, 16 chars + "…"), feed; Follow, Stop trusting, Block with "Block <name>?" | rows and their sheet | done |
| Blocked: name, Blocked by, key (24 chars + "…"); Unblock when the identity acted as blocks it | rows with Unblock | done |
| Refreshed every 5 s | same | done |
| Trusts and blocks of the identity acted as | "Act as" in the top bar when the node has several active identities | done |

## Identity

| Desktop | Android | Status |
|---|---|---|
| Add an identity… | button at the top; full-screen steps (`AddIdentitySteps`) | done |
| Identities table: avatar, name, fingerprint, Main / Waiting to join / Revoked, records | one row each (records from `/api/key`); a tap shows that identity below | done |
| Follow link with Copy | the link with Copy and Share… | done |
| Profile: name, about, picture (Choose…, Remove), Save / Revert | a Profile row opens `ProfileOf(key)`: picture (Photo Picker), name, about, Revert / Save | done |
| Devices: device ("This device", label, "Unnamed"), fingerprint, added, Revoked; Revoke | one row per device, Revoke on the others | done |

## Add an identity

| Desktop | Android | Status |
|---|---|---|
| Choice: "Add an identity", "Another identity on this node, a group for example." | same | done |
| New identity, words; or from words or root key file | the first start's forms, through the node's FFI (`addNewIdentity`, `addIdentityFromWords`, `addIdentityFromKeyFile`) | done |
| Name step: Identity fact, name (prefilled), Skip / Save (changed names only) | same | done |

## Revoke a device

| Desktop | Android | Status |
|---|---|---|
| "Revoke <label>?" ("device <8 fp chars>" without a label) | dialog with the same title | done |
| Root key file (prefilled with a found `~/sazanami-root*.key`), Choose… | Choose… opens the system's file picker; nothing to prefill from (see Decisions) | done |
| Passphrase for an encrypted file only, Cancel / Revoke | same; the node signs the revoke through the FFI (`revokeDevice`) | done |

## Backup

| Desktop | Android | Status |
|---|---|---|
| Save a backup… (file dialog) | the system's save dialog (`ACTION_CREATE_DOCUMENT`, `sazanami-backup-<time>.szbackup`, Documents first); the file's name and size under the row | done |
| Automatic copy: on/off, folder (Choose…), how many to keep, the last copy's time | Automatic copy (a switch, off until a folder is chosen), Folder (Choose…: the folder picker; choosing one turns the copy on), Copies kept, Last copy (time, size, the error) | done |
| (none) | Android's backup: Last copy (time, size, "Without the small files", the error) | n/a on the desktop |
| Restore a backup…: the file, the words or the root key file, what it holds, Settings / Library folders / Revoke the old install (off), the report | the system's open dialog, then a full-screen page: Backup file, Recovery words or Root key file, then Made and the counts with the three checkboxes (settings and folders counted in their labels), then the report | done |
| The report: what came back, each setting by its name on the Settings page (Settings, Not set with why, Takes effect after a restart), folders not on this machine listed | Made, Follows, Limits, Groups, Entries (with the invalid and refused when there are any), Settings, Not set and Takes effect after a restart (with Restart) by the same names (one table in the node, `szn_daemon::backup::names`); every library folder listed by its old name with Choose… (a grant cannot come back), and the download folder and the automatic copy's folder when the backup's is not found here; the list stays under Last restore on the Backup page while the app runs | done |

## Node and app

| Desktop | Android | Status |
|---|---|---|
| Downloads: Folder (Choose…), Share what is downloaded, Name template with placeholders, Extras, Embed cover, Apply suggested corrections, Keep free | same keys; the folder through the folder picker; the template's placeholders as chips | done |
| Network: Port (0 Any; "From the listen addresses"), mDNS, UPnP, Hole punching, Relay, Upload slots, Upload limit, API address | same | done |
| Keep sharing when the window is closed | the Background and battery row (platform's page) | done |
| Feeds and caches: Sync every, Announces, Announce every, DHT records, Track, Outboard and Entry caches, AccurateRip | same | done |
| Addresses: Listen, External, Bootstrap peers, API host names, Serve the DHT before reachability is confirmed | same (comma-separated, monospace) | done |
| Import: Write tag fixes into my files | same | done |
| Import: ffmpeg, ffprobe | (none) | n/a: the phone's node has no external tools |
| Appearance: Colours System / Light / Dark | same, and "Colours from the wallpaper" (dynamic colour, Android 12+) | done |
| "Takes effect after a restart." beside a changed key | the same line under the row with a Restart button (the platform's `RestartNote`) | done |
| Closing the window: Keep sharing or Quit | the platform's Background and battery page | n/a here |

## Decisions

- **Root key operations on the phone.** The desktop runs `szn identity new|join` and `szn device revoke`. The phone
  has no `szn`, so that logic moved into `szn_daemon::rootkey` (used by the CLI and the app's native library alike)
  and the app calls it through new FFI methods. The root key file comes from the system's picker as a file
  descriptor; the words and passphrase never go into a route, saved state or a log. SPEC §10 says so.
- **Root key file when restoring from words.** On the desktop it is always written. On the phone, saving it is
  optional (the words already restore it, and a phone is a poor place to keep it); the passphrase fields show only
  once a file is chosen.
- **Words kept in memory only.** Between the new identity's form and the words screen, the words live in the
  process (`SetupMemory`, or the add-identity screen's memory). If Android kills the app in between, the words screen
  says they are gone and the root key file still restores the identity.
- **No Back after the identity exists.** The words, node and name steps ignore Back, as the desktop has no Back there.
- **Links during the first start** are dropped (the navigator's `reveal` does nothing while in setup).
- **Pictures.** The node takes an avatar path to a JPEG or PNG of at most 256 KiB. A picked photo is scaled to at
  most 512 px and saved as a JPEG of at most 256 KiB in the app's cache, then its path is sent.
- **Profile on its own page.** The desktop shows the profile inline in the Identity pane; on a phone the pane would
  be long, so a Profile row opens the profile page.
- **Groups always in the index.** The desktop lists Groups only once the node has one (File → New Group… is always
  there). The phone has no File menu, so Groups is always listed (the Library menu has New group and Join group too).
- **Act as.** The desktop acts as the identity chosen app-wide. The phone shows "Act as" only where it matters
  here: Following and trusts, New group, Join a group, and only with more than one active identity.
- **Drag to reorder.** No reorder library is in the build; the followed list is a plain column with a drag handle
  (long press), the new order sent with `POST /api/follows/order` on drop. Up and Down stay in the row's sheet.
- **Revoke's file.** The desktop prefills a `~/sazanami-root*.key` it finds; the phone cannot look through storage,
  so the picker opens empty.
- **Name step's fingerprint** is shown grouped, as everywhere else on the phone (the desktop shows it ungrouped
  there only).
- **ffmpeg and ffprobe** are not shown: the phone's node has no external tools.
- **Restart.** "Takes effect after a restart." has a Restart button beside it: the platform's `RestartNote`, which
  restarts the node in place and keeps background sharing and downloads going.
- **Paths as the phone shows them.** The desktop shows full paths. On the phone, a path in the app's own storage
  shows as "App storage" and a path on shared storage shows from its top (`Music/Sazanami`, not
  `/storage/emulated/0/Music/Sazanami`): the full forms are long and mean nothing to a phone user. The node still
  gets the full path.
- **Name step's folder** shows the folder the node downloads to now, so the user sees where downloads go before
  choosing another; the node is only told when the choice differs.
- **Initials** come from the name, else from the key, as the desktop's `Fmt.initials` (not from the grouped
  fingerprint, which gave letters such as "8G").
- **Unnamed rows show the fingerprint once.** The desktop leaves an unnamed identity's name cell empty beside its
  Fingerprint column; a phone row has no columns, so an unnamed identity (or group member) takes the grouped
  fingerprint as its title and drops the second fingerprint line.
- **Selected identity's avatar** switches to primary colours: the default initials circle is the same colour as the
  selected row and vanished on it.
- **A restored identity's lost devices.** The Devices list comes from the device and revoke entries the node holds; an
  identity restored on a cleared phone knows only this device until the old ones arrive from a follower's copy of
  its feed, so a lost device cannot be revoked before then. The desktop behaves the same.
- **Follow step before the profile syncs.** A user followed during the first start shows their fingerprint until
  their profile arrives, as on the desktop.
- **Folder grants.** Every folder picker (library folder, download folder, a group's folder, the first start's music
  and download folders) goes through the storage package: `Pickers.folder`, then `FolderGrants.accept`, whose
  device path goes to the node; a removed library folder's grant is released unless another node folder needs it.
  The root key file pickers are the package's `Pickers.saveKeyFile` and `Pickers.keyFile`.
- **Profile picture through the Photo Picker, not `Picked.file`.** The picture is decoded, scaled down and written as
  a JPEG under 256 KB into the app's cache, whose path goes to the node: phone photos are often HEIC or several MB,
  and the node takes JPEG and PNG only. The Photo Picker needs no permission and is the system's way to pick a photo.
- **No "Watch the folders for changes".** Nothing can watch below a folder grant; the app rescans quickly each time it
  comes to the foreground (the storage package's Rescans), so a switch would promise what the phone cannot do.
- **Access lost.** A library folder or the download folder on shared storage or an SD card that no grant covers says
  "No access to this folder" (the desktop shows such a folder as offline); Allow access… (Choose… for the download
  folder) opens the picker there. Picking another folder than the one asked says which to pick, as only the asked
  folder (or one above it) gives the node its files back. A download folder without access used to stop the node at
  start ("The node stopped", with nowhere to pick the folder, since Settings needs the node); the node now starts
  with it offline (SPEC §10), and Node and app offers Choose… under it.
- **A library folder added inside another.** The first start adds the download folder (Music, say) and then the music
  folder (Music/Albums): the outer folder had already indexed the files below the inner one, its later scans skipped
  them, and the rows stayed, so the Library showed every release twice. The fix is in the node, shared with the
  desktop: a scan drops what its index holds below a library folder inside it (SPEC §10).
- **Backups.** The restore step at the first start applies the settings, the library folders and the app's
  preferences (the node is new) and asks only Revoke the old install (off); from Settings, Settings and Library
  folders are a checkbox each (off), and the app's preferences come back with the settings. The words typed at the
  first start open the backup too (the root key stays in the native library until the step ends). Every library
  folder is picked again (a folder grant cannot come back); its sharing and groups follow the folder picked, and the
  copies' folder picked again brings the automatic copy back on or off as it was; the first start's music step lists
  them to pick again, and the steps whose content came back (name, follows) are left out, as on the desktop. A file
  of another identity is refused when it is picked, before any key is asked. Details: docs/android/platform.md,
  Backups.
