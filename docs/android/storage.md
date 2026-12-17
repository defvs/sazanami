# Android: the user's folders

How the Android app reaches the user's folders (library folders, the download folder, group folders, import
sources), for whoever writes a screen that picks or shows one. SPEC §10 ("User folders") is the contract; this page
is the API and the decisions behind it.

## The model

- The app never asks for access to all files. The user picks each folder with the system's folder picker (the
  Storage Access Framework); the app keeps a read and write grant for it across restarts.
- The node keeps real device paths, as on the desktop: `/storage/emulated/0/Music/Sazanami`,
  `/storage/1A2B-3C4D/Music` for an SD card. The API takes and gives paths, never URIs.
- In Rust, every file call on a user folder goes through `szn_sys::vfs`. Each granted folder is mounted there under
  its device path with the SAF backend, which turns the path into the provider's document ID and makes the call
  through the Kotlin class `storage.SafBridge`. Shared storage (`/storage`) is fenced: a path there that no grant
  covers reads as missing, so a folder whose grant is gone is offline with its index kept.
- A folder inside a granted one needs no grant of its own (group folders inside the download folder, the album
  folders a download writes).

## Start of the app

`SznApplication.onCreate` does this, in this order, before the node starts:

1. `NativeContext.load(context)` (loads the native library).
2. `SafBridge.install(context)`.
3. `AppServices.folders.installAll()`: mounts every granted folder; a grant whose folder cannot be reached (deleted
   or renamed by another app, SD card out) comes back as `FolderGrant.State.Lost`. A swap that could not be finished
   is in `problems` (show it once).
4. Start the node (at the first `onStart`).

At each return to the foreground, `Rescans.foreground` installs the grants again (an SD card put back is `Ok`
again, a folder deleted is `Lost`) and asks for a quick scan (Rescans, below).

## API (package `io.github.defvs.sazanami.storage`)

### `FolderGrants` (`AppServices.folders`)

| Member | What |
|---|---|
| `grants: StateFlow<List<FolderGrant>>` | the granted folders: `uri`, `path`, `state` (`Ok`, `Lost`) |
| `installAll(): List<FolderGrant>` | at start (above) |
| `accept(uri): Result<FolderGrant>` | after the folder picker: checks, keeps the grant, mounts it; send `path` to the API |
| `release(path)` | gives a grant back (the folder is no longer the node's) |
| `covering(path): FolderGrant?` | the working grant that holds a path |
| `lost(nodeFolders): List<String>` | the node's folders (from `GET /api/library` and the `download_dir` setting) that no working grant covers: show them as needing access, with a button that opens the picker there |
| `initialUri(path): Uri?` | where the picker opens for a path (`EXTRA_INITIAL_URI`) |
| `problems: List<String>` | swaps cut short that could not be finished at the last `installAll` |

`accept` fails with a `GrantRefused` whose message is for the user:

| Error | When |
|---|---|
| `GrantRefused.OtherProvider` | a folder of another app: a cloud drive, a network share |
| `GrantRefused.VolumeRoot` | the top of a volume (the picker already refuses those of shared storage and SD cards, and the top `Download` folder; this catches USB drives) |
| `GrantRefused.NoVolume` | a volume not mounted now |
| `GrantRefused.NotKept` | the system did not keep the grant (it keeps 512 per app) |
| `GrantRefused.Unusable` | the node cannot use the folder |

### `Pickers` (activity result contracts)

| Contract | Input | Then |
|---|---|---|
| `Pickers.folder` | `Uri?` where to open (`initialUri`) | `FolderGrants.accept(uri)` |
| `Pickers.zip` | `Pickers.ZIP_TYPES` | `Picked.zip(context, uri)`: the path for `POST /api/import` |
| `ActivityResultContracts.OpenDocument()` | MIME types (`image/jpeg`, `image/png` for a picture) | `Picked.file(context, uri)`: the path for an API field that takes a file to read (`avatar`) |
| `Pickers.keyFile` | MIME types (`arrayOf("*" + "/" + "*")`) | `Picked.open(context, uri, "r")`, the descriptor to the node |
| `Pickers.saveKeyFile` | the file name | `Picked.open(context, uri, "w")`, the descriptor to the node |

The key file pickers open in shared storage's `Documents/`, not `Download/` (other apps read `Download/`). A ZIP
picked alone is mounted read only at `/szn-picked/<random>/<its name>` for as long as the app runs: the import reads
it, but nothing can be written beside it (tag fixes written into the files need its folder granted). `Picked.file`
installs any other document picked alone the same way.

### Flows

- **Add a library folder**: `Pickers.folder` → `accept` → `POST /api/library/add {path}`.
- **Download folder** (first start and Settings): `Pickers.folder` opened at `initialUri("<shared storage>/Music")`;
  the user makes `Sazanami` in the picker if they want it → `accept` → `POST /api/settings {download_dir}`.
- **Removing a library folder**: `POST /api/library/remove {path}`, then `release(path)` unless another of the node's
  folders is below it.
- **A lost folder**: `lost(...)` lists it; the button opens `Pickers.folder` at `initialUri(path)`; `accept` mounts
  it again and the next scan finds it.
- **Import a folder**: grant it like a library folder. **Import a ZIP**: `Pickers.zip` → `Picked.zip`.

## Rescans

Nothing tells the app of changes below a granted folder, so nothing is watched (`watch` does not apply):

- When the app comes to the foreground: `POST /api/library/scan {"quick": true}`. A quick scan lists the folders
  that hold other folders, and the others only when their modification time changed since the last scan; the
  others keep their index. A file changed in place (its tags edited by another app, no file added or removed beside
  it) waits for the next full scan.
- A full scan every `rescan_minutes` while the node runs, and after what the node writes itself (downloads, tag
  fixes), as on the desktop.

## Debug builds

`StorageDebugHooks` takes test commands as intent extras of the launcher activity (`adb shell am start -n
io.github.defvs.sazanami.debug/io.github.defvs.sazanami.core.MainActivity --es <extra> <value>`), outcomes in
logcat (tag `szn-debug`):

- `szn.pickFolder` `library|download|grant`: the folder picker (opened at the device path `szn.at` when given),
  then the folder is added as a library folder and scanned, made the download folder, or only granted; a refusal
  shows its message.
- `szn.accept` `<tree URI>`: a folder as if the picker had returned it, only granted: the refusals of folders the
  emulator's picker cannot offer (another app's, a USB drive's root).
- `szn.pickZip` `import`: the file picker for a ZIP, then `POST /api/import` with its path.
- `szn.grants` `log`: the grants and their states.
- `szn.scan` `quick|full`: a scan of every library folder, its report and time logged.
- `szn.get` `<route>`, or `szn.post` `<route>` with `szn.body` `<JSON object>`: one API request, its answer logged
  (following a desktop node, downloads and settings, before their screens exist).

## Decisions (made here, for the owner to see)

1. **No grant list of our own.** The system's persisted URI permissions are the list (`getPersistedUriPermissions`);
   no `android_tree` setting. A node folder no grant covers is "lost", whatever the cause.
2. **Local volumes only.** Only the device's storage provider (`com.android.externalstorage.documents`): shared
   storage, SD cards, USB drives. Cloud drives and other apps' folders are refused with a message (no real file
   handles, no moves, writes through descriptors lost on some).
3. **No volume roots.** The top of a volume is refused, USB drives included, so that a grant never covers a whole
   drive.
4. **Paths from document IDs.** `primary:Music` is `<shared storage>/Music`, `<UUID>:Music` is
   `/storage/<UUID>/Music`, `home:` is `<shared storage>/Documents`. ExternalStorageProvider's IDs are paths since
   Android 4.4; nothing else is relied on.
5. **Replacing a file is a journaled swap** (SPEC §10): the provider cannot rename over a file. The journal is in
   the data folder (`tmp/swaps/`); a swap cut short is finished or undone when the folder is next mounted.
6. **Every name the provider makes is checked.** It picks `name (1)` instead of failing; what came out under
   another name is deleted (or renamed back) and the step fails.
7. **Free space** comes from `statvfs` of the folder's path when the app may read it, else from a probe file made in
   the folder and deleted.
8. **A ZIP picked alone is read only** (above), and lasts until the app is closed: an import must finish in that
   time, as it would if the user unplugged the drive on the desktop.
9. **WavPack, APE, TAK and TTA** are not read on Android: they need ffmpeg, a program, and Android does not let
   apps run programs from their data. Downloads of them still arrive as FLAC.
10. **Quick rescans at the foreground** (above) instead of watching.

## Limits

- The picker cannot pick the root of shared storage or of an SD card, nor `Download/` itself or `Android/`. Music
  kept loose there must be in a subfolder (`Download/Music`).
- Shared storage and SD cards ignore case: two names that differ only by case are one file.
- A name on the disk that is not UTF-8 cannot be named through the provider: skipped, and the scan says so.
- FAT SD cards hold files up to 4 GiB.
- Listing goes through the provider (one query per folder). On the emulator (x86_64, 4 cores, a busy host), a
  library of 3,023 files in 253 folders: the first scan, which reads and decodes every track, 49 s; a full scan with
  nothing changed 2.2 s; a quick scan 0.17 s.
