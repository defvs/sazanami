# The Android app

A native Android app (Kotlin, Jetpack Compose, Material 3) with the node inside it. The node is the same
`szn-daemon` the desktop app and `szn` run; the app's screens talk to it only through the local API (SPEC §10), as
the desktop app does.

## Architecture

```
android/app (Kotlin)                               crates/szn-mobile (Rust, libszn_mobile.so)
  screens (Compose) ─ SznApi ─ NodeTransport ─────► SznNode.request ─ signed HTTP ─► szn-daemon API (loopback)
  NodeController ─────────── lifecycle calls ─────► SznNode: create/restore identity, start, stop, state
  NativeContext.init (JNI, once) ─────────────────► ndk-context (system DNS servers for the node)
```

- **Native library** (`crates/szn-mobile`): a cdylib with Kotlin bindings made by UniFFI (proc-macros, no UDL).
  `SznNode` is one node data folder: it sets an identity up (new, from recovery words, from a root key file), runs
  `szn daemon` on a thread of the library (`run::run` with `Options.embedded`), stops and restarts it, and reports
  its state to a listener. `request` sends one API request, signed with the API token; the token and the root key
  stay in Rust (the recovery words come out once, to be shown). Panics are caught at the FFI edge (UniFFI) and on the node's thread (state
  `Failed`); logs go to logcat (tag `szn`) and to `daemon.log` in the data folder.
- **Bindings** are generated at build time into `app/build/generated/uniffi/<variant>/kotlin`, package
  `io.github.defvs.sazanami.ffi` (`SznNode`, `NodeState`, `ApiAnswer`, `SznException`, `checkRecoveryWords`, ...).
  Only the `api` package uses them directly, plus the setup screens for identity calls through `NodeController`.
- **Kotlin** (`android/app/src/main/kotlin/io/github/defvs/sazanami/`), one package per area:

  | Package | Owner | What |
  |---|---|---|
  | `core` | found | `SznApplication` (starts the node), `MainActivity`, `AppServices`, `NativeContext` |
  | `nav` | found | routes, tabs, `Navigator`, `AppShell`, the Library menu, placeholders, `NavRequests` |
  | `theme` | found | `SazanamiTheme`, the fallback colour schemes, `ThemePrefs` |
  | `api` | found | `SznApi`, `ApiResult`, `NodeController`, `NodeStatus`, the image fetcher |
  | `storage` | vfs | folder grants (SAF) |
  | `platform` | plat | services, jobs, notifications, permissions, battery |
  | `player` | player | Media3 service, queue, mini player, player screens |
  | `library` | ui-lib | the Library tab and release, artist and user pages |
  | `downloads`, `review` | ui-dl | the Downloads tab, the download page, Import, the review, the text viewer |
  | `setup`, `settings`, `groups` | ui-set | first start (but Permissions), Settings (but Background), groups |
  | `backup` | backup | Settings, Backup; a restore; the first start's restore step; the copy for Android's backup |

### The node in the app

- `SznApplication.onCreate` loads the library, makes `AppServices` (one `NodeController` for the process) and starts
  the node each time the app comes to the foreground (`ProcessLifecycleOwner` onStart). It does not stop the node in
  the background: whether it keeps running there (a foreground service, jobs) is the platform area's call, through
  `NodeController.start()`/`stop()`/`restart()`, which a service can call too.
- The node's data folder is `noBackupFilesDir/node`, which Android's backup never takes. Android's backup and device
  transfer take one file: the backup file (SPEC §10, Backups) that the node keeps current in
  `filesDir/backup/sazanami.szbackup`, encrypted to the identity (`allowBackup="true"`, `backup_rules.xml` for
  Android 8 to 11, `data_extraction_rules.xml` for 12 and newer, each including only that file). See
  docs/android/platform.md, Backups.
- `NodeController.state` is a `StateFlow<NodeState>`: `NoNode` (no identity: the app shows setup), `Stopped`,
  `Starting`, `Running(api)`, `Stopping`, `Failed(message)`.
- The API has no event stream (SPEC §10), so screens poll the routes they show while they are visible
  (`LaunchedEffect` + `delay`, or `repeatOnLifecycle(STARTED)`), every few seconds at most.

### Calling the API

```kotlin
val api = LocalAppServices.current.api            // or AppServices.of(context).api outside Compose

when (val r = api.status()) {                      // ApiResult<NodeStatus>
    is ApiResult.Ok -> r.value.net?.connected
    is ApiResult.Refused -> r.status to r.message  // the node answered with an error ({"error": ...})
    is ApiResult.NotRunning, is ApiResult.Unreachable, is ApiResult.BadAnswer, is ApiResult.BadRequest -> r.message
}
api.get<MyAnswer>("/api/releases?q=x")             // GET, JSON decoded with kotlinx.serialization
api.post<MyAnswer>("/api/sync")                    // POST {}
api.post<MyAnswer, MyBody>("/api/profile", body)   // POST with a @Serializable body
api.bytes("/api/blobs/<id>", limit = 1L shl 20)    // raw bytes (non-2xx: Refused)
api.raw("GET", path)                               // the answer as it came, status and headers included
```

- Calls are `suspend` and run on `Dispatchers.IO`; they never throw for API failures (`getOrThrow()` does, on
  purpose). Answer types are `@Serializable` data classes in the caller's package; unknown fields are ignored, so add
  only the fields you read. Put a type used by several areas in `api`.
- Pictures: `AsyncImage(model = ApiImage(hash), ...)` (Coil 3). The app's image loader fetches them through the same
  signed client (JPEG and PNG, at most 64 MB, as `/api/image` serves).
- Setting an identity up is not an API call: `NodeController.createIdentity(pfd, passphrase)`,
  `restoreFromWords(words, pfd?, passphrase)`, `restoreFromKeyFile(pfd, passphrase)`, where `pfd` is the
  `ParcelFileDescriptor` of the document the user picked (`ACTION_CREATE_DOCUMENT` to write the root key file,
  `ACTION_OPEN_DOCUMENT` to read it). The descriptor is detached and the native library closes it. The recovery
  words come back once in `NewIdentity.words`: show them, never log them, never put them in a route.
  `checkRecoveryWords(words)` and `rootKeyFileLocked(fd)` (package `ffi`) check input before that.

### Navigation

Navigation 3, one back stack per tab plus one for first start. The shell (`nav/AppShell.kt`) shows:

- first start (`Route.SetupStart` and the steps after it) while the node has no identity, and until the last setup
  step calls `navigator.finishSetup()`;
- else the adaptive navigation suite (`NavigationSuiteScaffold`: a bar on phones, a rail on tablets) with the tabs
  Library, Downloads and Settings, the current tab's stack, and the mini player under it. Routes marked `fullScreen`
  (the player, setup) hide the bar and the mini player.

Back leaves the current tab's stack, then goes to Library, then leaves the app. Selecting the current tab again goes
back to its root.

Routes (`nav/Routes.kt`), each a `@Serializable` class in `Route`, grouped by owner:

| Owner | Routes |
|---|---|
| tabs | `Library`, `Downloads`, `Settings` |
| ui-lib | `Release(id)`, `ReleaseFiles(id)`, `ReleaseVersions(id)`, `ReleaseNotes(id)`, `Artist(name)`, `User(key)` |
| player | `Player` (full screen) |
| ui-dl | `DownloadJob(id)`, `DownloadPage(release)`, `Import`, `Review(id)`, `Text(hash, name)`, `SetupRips` |
| ui-set | `SetupStart`, `SetupNew`, `SetupWords`, `SetupHave`, `SetupNode`, `SetupName`, `SetupFollow`, `SetupMusic`, `SettingsFolders`, `SettingsFollows`, `SettingsIdentity`, `SettingsProfile`, `SettingsAddIdentity`, `SettingsRevoke`, `SettingsNode`, `FollowLink(link)`, `Groups`, `Group(id)`, `GroupNew`, `GroupJoin(link)`, `GroupInvite(id)` |
| plat | `SetupPermissions`, `SettingsBackground` |
| backup | `SettingsBackup`, `SetupRestore` (full screen, between `SetupNode` and `SetupName`) |

Moving between screens:

```kotlin
val nav = LocalNavigator.current
nav.navigate(Route.Release(id))      // push on the current tab (a tab root switches tab instead)
nav.reveal(Route.DownloadJob(id))    // switch to the route's home tab, then push (from anywhere)
nav.back(); nav.replace(route); nav.popTo(route); nav.selectTab(Tab.Downloads)
AppServices.of(context).navRequests.open(route)   // from outside Compose (notifications, intents, services)
```

A route's `home` is the tab it belongs to (for `reveal`); without one it opens on the current tab.

### Adding a screen

1. If the route is new, add it to `Route` in `nav/Routes.kt`, in your section (append only).
2. Register its content in your area's `*Entries.kt` (`library/LibraryEntries.kt`, `downloads/DownloadsEntries.kt`,
   ...): replace the placeholder `entry<Route.X> { PlaceholderScreen(...) }` with your screen. Each area's entries
   function is already called from `nav/AppEntries.kt`.
3. The screen is a `@Composable` that takes the route; get the navigator from `LocalNavigator.current`, the API
   from `LocalAppServices.current.api`, and per-screen state from a `viewModel()` (each entry has its own
   `ViewModelStore`, cleared when the entry leaves the stack).

Library menu entries (the overflow menu on the Library tab) are in `nav/LibraryMenu.kt`, one line per entry, each
marked with its owner: Import (ui-dl), Sync now and Rescan (ui-lib), Follow by link, New group and Join group
(ui-set), Quit (plat).

### Shared files

`nav/Routes.kt`, `nav/AppEntries.kt`, `nav/LibraryMenu.kt`, `res/values/strings.xml`, `AndroidManifest.xml`,
`app/build.gradle.kts` and `gradle/libs.versions.toml` are shared. Add your lines in your own section; don't
rename, move or reorder what is there, so that merges stay clean. A new dependency goes into the version catalog
with its version there. Strings: one `strings.xml` per area is fine (`res/values/strings_<area>.xml`).

## Building

Needs the Android SDK (platform 37.2 to compile against, build-tools, an NDK), a JDK 17 or newer, Rust through rustup
with the targets `aarch64-linux-android` and `x86_64-linux-android`, and cargo-ndk. Release builds need the exact
versions in `android/toolchain.properties` (Rust 1.100.1, cargo-ndk 4.1.2, NDK 30.0.16248370, build-tools 36.1.0,
JDK 21) and fail with others (`-PsznUnpinned=true` builds anyway, with a warning, and the APK is not reproducible);
`tools/android/build.sh release` installs that Rust through rustup when it is missing, and finds the NDK in
`$ANDROID_HOME/ndk/<version>`. Debug builds take whatever is installed.

```sh
export ANDROID_HOME=<sdk>
cargo install cargo-ndk --locked --version 4.1.2
tools/android/build.sh debug      # x86_64 only (emulator); app/build/outputs/apk/debug/app-debug.apk
tools/android/build.sh release    # arm64-v8a and x86_64, one APK per ABI (and a universal one), 16 KB alignment checked
tools/android/repro-check.sh      # this commit's release build against the GitHub release's APKs
cd android && ./gradlew lint test # lint and JVM unit tests
```

The Gradle build runs cargo-ndk (`cargoNdk<Variant>`), then the bindings generator (`uniffiBindgen<Variant>`,
`crates/szn-mobile-bindgen`), then the Kotlin build. Other ABIs: `-PsznAbis=arm64-v8a,x86_64`. Release builds are
signed when `SZN_KEYSTORE`, `SZN_KEYSTORE_PASSWORD`, `SZN_KEY_ALIAS` and `SZN_KEY_PASSWORD` are set. The version code
comes from `Cargo.toml` and `-PsznBuildNumber` (0 without it; "Version codes", below).

The nightly and release builds (`.github/workflows/build.yml`, job `android`) sign both APKs with the release key, from
the secrets of the GitHub environment `android-release`, and check them against its certificate (SHA-256
`4bd5df23…b806b603`). A release (a `v*` tag, which must match the version in `Cargo.toml`) builds with build number 0;
nightlies and CI pass `tools/android/build-number.sh`, so that each nightly installs over the one before. Every update
must be signed with that key: losing it means users have to uninstall to update. `ci.yml`'s own Android job builds the
release APKs unsigned, for the alignment and R8 checks.
To try an unsigned release build (R8 on) on an emulator, sign it with any throwaway key (`keytool -genkeypair`, then
`apksigner sign`); it installs next to the debug build, under the application ID without `.debug`.

### Version codes

`Cargo.toml` holds the version code of each version (`[workspace.metadata.android] version-code`), next to the
version, so that F-Droid can read it at a tag. Change both together, in the last commit before a release; the build
checks that they agree:

- a version X.Y.Z has the code X·10⁸ + Y·10⁶ + Z·10⁴ (0.4.0: 4,000,000; 1.12.3: 112,030,000);
- a prerelease X.Y.Z-anything has a multiple of 1,000 between 1,000 and 9,000 below X.Y.Z's code, rising with each
  prerelease (0.5.0-rc1: 4,991,000, then 4,992,000), so that the release installs over it.

An APK's code is that code + 10 × the build number + the ABI's digit (arm64-v8a 1, x86_64 2; 0 for an APK of all
ABIs). Releases, and F-Droid's builds, use build number 0: 0.5.0 is 5,000,001 (arm64) and 5,000,002 (x86_64). A
nightly's build number is the count of commits on dev's first-parent line since the commit that last changed
`version-code` (at most 999, 99 for a prerelease), so each nightly is above the one before and the release of its
version, and below the next version.

| Installed | Updates to |
|---|---|
| 0.4.0 from GitHub (504,970) or a nightly before this scheme (about 505,000 to 510,000) | any later nightly (4,000,0n1 and up) and every later release, from GitHub or F-Droid |
| a release X.Y.Z, from GitHub or F-Droid (same APK, same signature) | the nightlies after it, and the next release |
| a nightly of X.Y.Z | later nightlies and the next release (X.Y.Z's own release is below it: the nightly is the newer code) |

F-Droid gives the two ABIs different codes and installs the one for the phone; a phone that took the arm64 APK keeps
taking arm64 APKs.

### Reproducible builds

A release APK is reproducible: built from the same commit, with the tools of `android/toolchain.properties`, on any
machine, in any folder, by any user, it has the same bytes, signature apart. F-Droid relies on this to publish our
signed APK (docs/fdroid/README.md). What made builds differ, and what the build does about it:

| What differed | What the build does |
|---|---|
| Rust (CI took the latest stable), cargo-ndk, the NDK, build-tools and the JDK, each a different compiler or packager | Pinned in `android/toolchain.properties`, read by CI, `tools/android/build.sh` and the F-Droid recipe; a release build checks each version (`RustTask` in `android/app/build.gradle.kts`) and runs rustup's pinned toolchain whatever the default |
| Paths in the native library (panic and log locations name the workspace, Cargo's registry and the target folder) | `--remap-path-prefix` maps them to `/szn`, `/szn/target` and `/cargo`, given to rustc by a wrapper (`tools/android/rustc-remap.sh`). Through `RUSTFLAGS`, they would land in Cargo's file names, and fat LTO links the crates in the order of those names: two folders gave two layouts of the same code. The standard library's paths are already `/rustc/<commit>/` (rustup's minimal profile, without the sources) |
| Flags from the environment (`RUSTFLAGS`, `CFLAGS`, `CARGO_PROFILE_*`, wrappers; the SDK stack's `CC_*` variables) | A release build removes them before it runs cargo-ndk |
| The creation time of the files that the `age` crate embeds (its translations, through rust-embed), that is when Cargo unpacked the crate on that machine | rust-embed's `deterministic-timestamps` feature (`Cargo.toml`) writes 0 instead |
| R8, which shrinks the Kotlin code: the version that AGP 9.5.3 brings (9.5.29, and 9.5.39 too) made one of two slightly different outputs at random, with any number of threads (a parameter typed as a class or as its interface); keeping that method as it was only moved the difference to another | R8 9.6.3 (`r8` in `android/gradle/libs.versions.toml`), put ahead of AGP on the build script's classpath (`android/build.gradle.kts`), so that its classes and its database of Android APIs are the ones used (AGP's `android.r8.versionOverride` setting swaps the classes only, and R8 then cannot read AGP's older database); the build stops if it finds another R8. Checked with R8's own determinism check (`-Dcom.android.tools.r8.checkdeterminism`) over thirteen runs. The release workflow and `repro-check.sh` build without Gradle's cache, so that no output of an older build stands in |
| Each ABI's manifest: AGP copies the main manifest into the APK of the build's main output and writes the others again, a blank line apart (the binary manifest keeps line numbers), and which ABI was the main output depended on the ABIs built | A universal APK (all ABIs, the version code's digit 0, never published) is the main output, so that an ABI's APK is the same whether F-Droid builds that ABI alone or CI builds both |
| Native libraries of the Java dependencies (JNA, androidx): AGP strips them only when it finds an NDK, so with or without one installed | Kept as they are (`keepDebugSymbols`), as in 0.4.0 |
| `META-INF/version-control-info.textproto`: the Git commit, absent from a source tarball | Off (`vcsInfo`) |
| The dependency info block that AGP signs into the APK (F-Droid asks for it off) | Off (`dependenciesInfo`) |
| The version code was the commit's time in minutes | From `Cargo.toml` and the build number ("Version codes") |
| The bindings were generated from the first library a folder walk found | From the libraries in sorted order; the build fails if two ABIs' libraries give different bindings |
| ABI splits named every ABI, also those not built | Only the ABIs built (`-PsznAbis`), so F-Droid can build one per run |

Cargo's `Cargo.lock` (`--locked`), the Gradle version catalog, the Gradle wrapper's checksum, the baseline profile
and the zip writer were already deterministic: two builds in different environments gave the same bytes once the
above was done.

To check a release: `tools/android/repro-check.sh` builds the current commit unsigned and compares it with the GitHub
release's APKs of the version in `Cargo.toml` (`apksigcopier compare`, F-Droid's own check), or with APKs given as
arguments (a nightly's need `-PsznBuildNumber=<its number>`). It prints `OK` for each APK that is this build plus a
signature.

F-Droid (docs/fdroid/) builds each release tag in its own container, with one build per ABI, downloads the GitHub
release's APK of that ABI, and copies our signature onto its own build. If the signature verifies, the two are the
same app, and F-Droid publishes our APK; if not, it publishes nothing for that version.

## Running

```sh
tools/android/emulator.sh create myavd                # an API 36 x86_64 AVD (ANDROID_AVD_HOME if set)
tools/android/emulator.sh start myavd 5560            # headless, waits for boot; or `run` in the foreground
ANDROID_SERIAL=emulator-5560 SZN_FRESH=1 tools/android/install-launch.sh
ANDROID_SERIAL=emulator-5560 tools/android/install-launch.sh -- --es szn.newIdentity Name
tools/android/emulator.sh stop 5560
```

The debug build (application ID `io.github.defvs.sazanami.debug`, installable next to a release) takes these intent
extras, for tests and screenshots; release builds ignore them:

| Extra | What |
|---|---|
| `szn.newIdentity <name>` | a new identity without a passphrase (root key file in the app's files), node started, name set |
| `szn.connect <multiaddr>` | connect to a peer (`/ip4/10.0.2.2/udp/<port>/quic-v1/p2p/<id>` reaches a node on the host) |
| `szn.theme system\|light\|dark`, `szn.dynamic true\|false` | the theme and dynamic colour |
| `szn.tab library\|downloads\|settings` | open a tab |

Tests: `./gradlew test` (JVM, Robolectric where Android is needed), `./gradlew connectedDebugAndroidTest` (on a
device: a fresh identity, the node starts, `/api/status` answers), and the Rust tests (`cargo test -p szn-mobile`).

## Decisions

| Decision | Why |
|---|---|
| The node runs in the app's process, on a thread of the native library | One process to keep alive, no binary to extract and exec (Android forbids exec from app data on 10+), and the app can stop and restart it directly. |
| UniFFI 0.33 with proc-macros; bindings generated at build time, not committed | The Rust side is the source of truth; no UDL to keep in sync; no generated code in reviews. |
| JNA (the AAR) | UniFFI's Kotlin bindings call through JNA. The one plain JNI entry is `NativeContext.init`, because JNA calls carry no JNI environment and `ndk-context` needs the app's context and the JVM. |
| Requests are signed in Rust; Kotlin never sees the token | The token is the API's only key; keeping it in the library means no Kotlin code, log or crash report can leak it. Answers without the daemon's proof are refused, as for the desktop app. |
| The API listens on an ephemeral loopback port | A release and a debug build (or a `szn` in Termux) never fight over 7740. |
| Polling instead of events | SPEC §10 has no event stream; adding one is a format change for all clients. Screens poll only while visible. |
| Node started on each foreground, not stopped in the background | The app shows live data; background policy (service, jobs, battery) belongs to the platform area. |
| Data in `noBackupFilesDir`; Android's backup takes the backup file only | The node's device key is per device: the node's folder restored onto another phone would make two devices with one key. The backup file holds no key, is encrypted to the identity, and brings back what the words alone do not (follows, groups, folders, settings); a restore makes a new device. No Google Play services (no Block Store): Google's backup and Seedvault both take it. |
| Navigation 3, a back stack per tab | Tabs keep their place, as in the desktop app; Navigation 3 keeps stacks as plain lists the app owns, so `reveal` and setup are simple list operations, and routes are typed `@Serializable` classes. |
| One `Route` interface with nested classes | One file lists every destination; `fullScreen` and `home` let the shell hide the bar and route `reveal` without a table elsewhere. |
| `NavigationSuiteScaffold` | Material's adaptive bar/rail choice by window size, no layout code of our own. |
| Dynamic colour by default on Android 12+, with a switch | Material You; the switch is for people who want the app's own blue. |
| Fallback scheme: Material tonal spot (2021) from the logo's blue `#5299CC` | Below Android 12 (and with dynamic colour off) the app looks like a Material You app in its own colour, generated, not hand-picked. |
| Theme choice in `SharedPreferences` | Read synchronously at start, so the first frame has the right theme; one value pair needs no DataStore. |
| `singleTask` activity | One activity for the whole app; links and share intents reach the running one through `onNewIntent`. |
| Debug build ID suffix `.debug`, debug hooks only in `src/debug` | Debug and release install side by side; no test hook can be triggered on a release build. |
| Rust profile `android-debug`: opt-level 1, dependencies 2, debug info stripped | At opt-level 0 the library was 93 MB and the node slow on the emulator; this keeps builds fast and the node usable. |
| Rust profile `android-release`: fat LTO, one codegen unit, debug info stripped, symbols kept | Smallest library; symbol names stay for panic backtraces in logcat. |
| ABIs: arm64-v8a and x86_64; one APK per ABI for release | arm64 covers the phones the node can run on; 32-bit-only phones (mostly Android Go, 1-2 GB of memory) are too small for it. x86_64 for emulators and Chromebooks. Split APKs keep downloads small (no Play bundle). |
| 16 KB page alignment checked on release APKs | Android 15+ devices may use 16 KB pages, and a misaligned library does not load there. |
| minSdk 26, targetSdk 36, compileSdk 37.2 | As planned: Android 8 covers nearly every phone in use; target 36. Compose, Material 3, core and Coil only compile against 37.1 or later; compiling against a newer API changes nothing at run time. |
| Release builds minified (R8), with JNA and the bindings kept | Size; JNA works by reflection. |
| Release signing from the environment, unsigned otherwise | No key in the repository. The key is in a GitHub environment; `build.yml`'s callers pass it with `secrets: inherit` (a called workflow sees no environment secret without it). |
| Version name from the workspace's `Cargo.toml` | One version for the desktop app, `szn` and the Android app. |
| Version code in `Cargo.toml` (`version-code`), plus a build number and an ABI digit | F-Droid has to know each version's code from the source at its tag, and lists one code per ABI APK; nightlies still install over each other and over the release they follow ("Version codes"). |
| F-Droid publishes our signed APK (a reproducible build), not one signed with its own key | One signature everywhere: users move between the GitHub release, the nightly and F-Droid without reinstalling. |
| Release tools pinned in `android/toolchain.properties` and checked by the build | Another Rust, NDK or JDK gives other bytes, and F-Droid then publishes nothing. One file, read by CI, `tools/android/build.sh` and the F-Droid recipe, so they cannot drift apart. |
| `ApiResult` instead of exceptions | Every caller has to handle "node not running" and "refused" (with the node's message); a sealed type makes the compiler check it. |
| kotlinx.serialization, unknown fields ignored | The API adds fields over time; a screen declares only what it reads. |
| Coil 3 with an API fetcher | Pictures come from the signed API, not a URL Coil could fetch itself. |
| Lint's dependency-version and target-SDK checks off | They would fail CI each time a library releases; versions move in the catalog on purpose. The target SDK moves by decision (above), not by lint. |
| System bars follow the app's theme, not the system's | With the theme set to dark on a light system (or the reverse), the bar icons would be drawn for the wrong background: dark icons on a dark app, or light ones on a light app. |
| Failed node: a retry on the Library screen | A node that stops on its own (a port taken, a full disk) needs a way back without force-stopping the app; the screen that shows the node's state carries it until a settings page does. |
| targetSdk 37 (from 36; platform) | The owner's plan: 37 once the local network permission is handled. Android 17 enforces `ACCESS_LOCAL_NETWORK` only for apps that target 37; the app asks for it (the Permissions step, Background and battery) and works without it, minus peers on the same network (docs/android/platform.md). |

## The player

`player/`: a Media3 `MediaLibraryService` (`PlaybackService`) holds an ExoPlayer and the media session, so playback
goes on with the app's screens gone and the system (notification, lock screen, Bluetooth, headsets) controls it.
The screens reach it through `LocalAppServices.current.player`, a `PlayerController` (`PlayerController.kt`, which
documents each call): `play(tracks, startIndex)`, `playRelease(id, pcmId)`, `playNext`, `addToQueue`, and `state` /
`progress` as `StateFlow`s. Track rows from the API decode straight into `PlayerTrack`. The interface only grows:
members are added, never renamed or removed.

Each queue item's URI is `szn://play/<pcm_id>`; `PlayDataSource` reads it from `/api/play` through the signed API
client, in windows (256 KiB, then 1 MiB), waiting through 204 answers while the track arrives. The service asks the
node for the tracks not held (`POST /api/preview`, the run of the current release in play order, as the desktop
does) and polls `/api/play/{id}/state` for the arrived part. The mini player (`MiniPlayer.kt`) sits in the shell's
slot; the full player is `Route.Player` (`PlayerScreen.kt`, the queue in `PlayerQueue.kt`). What the desktop player
does and how each feature stands here: [android/parity-player.md](android/parity-player.md).

Debug extras (debug builds, as the table above):

| Extra | What |
|---|---|
| `szn.play <release>[/<pcm_id>]` | plays a release (its id, or `q:<words>` for the first release a search finds), from a track |
| `szn.playNext <release>`, `szn.addToQueue <release>` | its tracks after the current one, or at the end |
| `szn.player <command>` | `toggle`, `pause`, `resume`, `next`, `previous`, `stop`, `open`, `state`, `seek:<ms>`, `skip:<i>`, `shuffle:on\|off`, `repeat:off\|all\|one`; the state goes to logcat (`szn-debug`) |
| `szn.follow <key>` | follows a key, to see another test node's releases |

| Decision | Why |
|---|---|
| Media3 (ExoPlayer, `MediaLibraryService`), not a player of our own | The session, notification, lock screen, Bluetooth and headset buttons, audio focus and "becoming noisy" come with it and follow each Android version's rules; the desktop engine (symphonia + cpal) would need all of that written again. |
| No Rust change: the stream goes through `SznApi.raw` | `/api/play` already serves ranges of a WAV file; the signed client gives the bytes, and the token stays in Rust. |
| The WAV extractor alone, float output | The node only ever sends WAV (16-bit PCM or 24-bit extensible); one extractor means no sniffing of other formats. Float output keeps 24-bit tracks whole instead of cutting them to 16 bits. |
| Windows of 256 KiB, then 1 MiB, of the 4 MiB the API allows | The first sound comes after a small read; larger reads after that keep the number of signed calls low (a 40 MB track in about 40). |
| A track the node does not know is asked for again once (a preview), then "No peer has this track." after 10 s; an unreachable node is given up after 30 s | Previews expire; asking again covers a queue resumed later. The desktop shows the same words. |
| Preview requests replace the previous one | As on the desktop: a node fetches what is about to play, not every track ever queued. |
| Shuffle with an order of our own (`QueueShuffleOrder`) | ExoPlayer's default shuffle puts added tracks at random places: "Play next" would not play next. Here added tracks go right after the track they follow in play order (Play next: after the current one; Add to queue: at the end of the play order), and turning shuffle on keeps the current track first. |
| The queue is shown in play order; dragging is off while shuffled | What the list shows is what plays next. Reordering a shuffled order would need a second order to keep. |
| No volume slider | The system's media volume is the volume on Android; a second one in the app would make a quiet track hard to explain. |
| The controller connects to the session only while the app is on screen (or a command waits) | A bound controller keeps the service alive; once the app is away, the service alone decides (it stays while playing, goes when paused and dismissed). |
| Media3's default connection rules: the system and apps holding the media-control permission (notification, lock screen, Bluetooth, Wear, Auto) control playback, other apps only read what plays; items added through the session must carry a track (no plain URIs); the library root is empty | Any app able to queue things would be able to make the node fetch from the network. The empty library keeps browsers (Auto) from listing the user's music until that is designed. |
| The last queue in a file of `noBackupFilesDir`, its place in preferences | The system's resume (Bluetooth play after a restart, the media resume card) needs the queue without the app's screens; written off the main thread and only when it changed. |
| Notification channel `playback` ("Playback"), notification 7301, the app's waves as the small icon | One channel the user can silence on its own; a fixed ID that no other area uses. |
| The player route closes itself when the queue empties | A full-screen player of nothing is a dead end. |
| Open release / Open artist close the player first | The player is full screen; the page opens in the tab below it, and Back from it goes where it would without the player. |
| The artist link opens the first credited name ("A feat. B": A) | As the desktop menus do; the credit line splits the same way (`credits()`). |
| Download track… opens the release's download page | `Route.DownloadPage` takes a release only; the track is chosen there until the route takes one. |
| The full player and the notification show the full-size cover; while it is not on the node, the release's thumbnail, and the cover is fetched (`POST /api/files/fetch`, the cover row only) | `/api/image` serves held pictures only, and a browsed release usually has only its thumbnail on the node: at 256 px it is blurry across a phone's width. The fetch is one small file, asked once per release per run. |
| Shuffle and repeat are toggle buttons with a tonal circle when on; repeat one shows its own icon | The Material 3 way to show a mode that is on, read by TalkBack as on or off. |
| On tablets (navigation rail) the mini player pads itself for the system bar below it | The rail does not take the bottom inset as the navigation bar does on phones. While the mini player shows, the shell has the content above it consume that inset, so no screen pads for it twice. |
| Playback holds the node (`Hold.PLAYBACK`) while it plays, waits for data, or is held back by a call, and for 1 minute after a pause; ended, stopped or failed, it lets go at once. The node then stops 5 s later (the keeper's grace) unless something else holds it | Tracks come through the node, with background sharing on or off. After the node stops, play starts it again and the buffered audio (up to about 50 s) plays meanwhile, but the next tracks wait for the node to find its peers again; on an emulator, a peer known only from a manual connect was not found again and the next track failed with "No peer has this track." once the buffer ran out. The minute covers the usual short pause (a word with someone, a doorbell) with the peers still connected, and Media3 keeps a paused session in the foreground for 10 minutes, so the process is there for it. Longer pauses let the node go, as background sharing is off. |
| The service no longer starts the node itself | A service created only to fill the system's resume card would have started a node that nothing stops. Play (from the app, a headset, the resume card) takes the hold, and that starts the node. |
| Quit pauses playback and ends the service (`pauseAllPlayersAndStopSelf`), which removes its notification; the queue and its place are kept for the system's resume | Quit stops the node, which every track comes through: music going on until its buffer runs out would end in an error. A headset's play after Quit plays again and holds the node. |

## Storage

`storage/`: the user's folders through the Storage Access Framework, never all-files access. The user picks a folder
(`Pickers.folder`), `AppServices.folders` (`FolderGrants`) checks it, keeps the grant and mounts it in the node's
`szn_sys::vfs`, and the screens send the grant's `path` to the API as on the desktop; a ZIP, a key file or a picture
picked alone goes through `Picked`. At start the app mounts every kept grant before the node starts, and it asks for
a quick rescan each time it comes to the foreground (nothing can watch below a grant). The API, the flows, the debug
extras (`szn.pickFolder`, `szn.accept`, `szn.pickZip`, `szn.grants`, `szn.scan`, `szn.get`, `szn.post`) and the
decisions: [android/storage.md](android/storage.md); the desktop features and how each stands here:
[android/parity-storage.md](android/parity-storage.md).
