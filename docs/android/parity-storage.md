# Storage: desktop and Android

Every desktop feature that reads or writes the user's folders and files (`FoldersPane.qml`, `NodePane.qml`,
`Setup.qml`, `DownloadWindow.qml`, `GroupsPane.qml`, `ImportWindow.qml`, `IdentitySetup.qml`, `RevokeWindow.qml`,
`IdentityPane.qml`, and the node's file access through `szn_sys::vfs`) and where it stands in the Android app
(`android/app/.../storage/`, [storage.md](storage.md)). The screens belong to their areas; this file covers the
storage side they call. Done: works the same way. Differs: works, another way (the reason is given). Missing: not
there.

| Desktop | Android | Status |
|---|---|---|
| Add a library folder: a path typed or chosen (Add folder…), then `POST /api/library/add` | `Pickers.folder` → `FolderGrants.accept` → the same request with the grant's `path`; no typed paths (the app may only use folders the user picked) | Differs |
| Remove a library folder (`POST /api/library/remove`) | The same request, then `FolderGrants.release(path)` unless another of the node's folders is below it | Done |
| Rescan a folder, and a full rescan every `rescan_minutes` | The same requests and the same timer; listing goes through the provider (3,023 files in 253 folders: 2.2 s with nothing changed) | Done |
| Watch the folders for changes (`watch`) | Nothing can watch below a grant: a quick scan each time the app comes to the foreground (0.17 s for the same library); a file changed in place waits for the full scan | Differs |
| Folders on any mounted disk, network shares included | The device's own volumes only (shared storage, SD cards, USB drives); cloud drives, other apps' folders and the top of a volume are refused with a message (decisions 2 and 3) | Differs |
| A folder that went away (a drive unplugged) | `FolderGrants.lost(...)` lists the node's folders no grant covers; picking the folder again mounts it | Done |
| Download folder (`download_dir`): at first start and in the settings, Choose… | `Pickers.folder` opened at `initialUri("<shared storage>/Music")` → `accept` → `POST /api/settings`; until one is picked, downloads go inside the app (SPEC, Settings) | Done |
| A download's own folder (Save to… in the download window) | `Pickers.folder` → `accept`, then the grant's `path` as the download's folder; checked with an SD card folder | Done |
| A group's folder (moving it) | `Pickers.folder` → `accept`, then the group request with the grant's `path` (not tried on the emulator) | Done |
| Free space checked before a download starts | `statvfs` of the folder's path, else a probe file; a download that does not fit is refused before anything is written | Done |
| Tags fixed in the files in place (a rename over the file) | A journaled swap (the provider cannot rename over a file), finished or undone at the next mount; no `.szn-*` files left | Done |
| Import a ZIP: an in-app browser of folders and ZIPs | The system's file picker (`Pickers.zip`) → `Picked.zip`, mounted read only while the app runs | Differs |
| Import a folder | Granted like a library folder | Differs |
| Root key file: save one (identity setup), open one (setup, revoke) | `Pickers.saveKeyFile` and `Pickers.keyFile`, opened in `Documents/`; `Picked.open` hands the descriptor to the node | Done |
| Profile picture: a JPEG or PNG file | `OpenDocument` → `Picked.file`, the path for `avatar` | Done |
| WavPack, APE, TAK and TTA read through ffmpeg | Not read: apps cannot run programs (decision 9); downloads of them still arrive as FLAC | Missing |
| Open folder (a download, a release): the file manager at the folder | Not there yet: opening a folder in the Files app needs the document's URI, which comes from the grant that covers it (`FolderGrants.covering(path)`) | Missing |
