# F-Droid

`io.github.defvs.sazanami.yml` is the app's recipe for fdroiddata (gitlab.com/fdroid/fdroiddata), F-Droid's list of
apps. F-Droid builds each release from source, checks that its build is the same app as the signed APK on the GitHub
release (docs/ANDROID.md, "Reproducible builds"), and then publishes the GitHub APK, with our signature. So an F-Droid
install and a GitHub install update each other. The store listing (title, descriptions, icon, changelogs) is read
from `fastlane/metadata/android/` at the release's tag.

## Each release

- Change `version` and `[workspace.metadata.android] version-code` in `Cargo.toml` together, in the last commit
  before the release (docs/ANDROID.md, "Version codes"); the Android build fails when they do not agree.
- Add `fastlane/metadata/android/en-US/changelogs/<code + 1>.txt` and `<code + 2>.txt` (the two ABIs' version codes):
  a few short lines for the user.
- Tag `v<version>` on `main`: the release workflow publishes `sazanami-v<version>-arm64-android.apk` and
  `sazanami-v<version>-x86_64-android.apk`, the names the recipe's `binary:` lines download.

F-Droid's update checker reads new `vX.Y.Z` tags (prerelease tags such as `v0.6.0-rc1` are skipped), takes the version
and its code from `Cargo.toml` at the tag, and adds two builds to the recipe on its own. Its build server builds them
within a few days. If a build differs from the GitHub APK, F-Droid publishes nothing for that version and its build log
says so; `tools/android/repro-check.sh` on the release's tag shows the same check locally.

## Submitting (once)

The first version F-Droid can build is the first release made with this recipe's rules (pinned tools, a version code
in `Cargo.toml`); 0.4.0 cannot be, as it was built with other tools and a time-based version code. The recipe names
0.5.0: change `versionName`, `versionCode`, `CurrentVersion` and `CurrentVersionCode` if that release has another
version.

F-Droid's inclusion policy asks for an app maintained in public for at least six months (the repository's history
starts on 2026-12-01); before that, the merge request has to say why an exception applies, or wait.

1. On GitLab, fork fdroiddata (the fork must be public) and copy the recipe to `metadata/io.github.defvs.sazanami.yml`,
   with `commit:` set to the full hash of the release tag's commit (fdroiddata asks for a hash, not a tag).
2. Check it, in fdroiddata's folder with fdroidserver installed (or let the merge request's pipeline do it):
   `fdroid lint io.github.defvs.sazanami`, `fdroid rewritemeta io.github.defvs.sazanami` (must change nothing), and
   `fdroid build -v -l io.github.defvs.sazanami`.
3. Open a merge request titled "New app: Sazanami", with fdroiddata's template filled in. It asks for: what the app
   does and why it was written, with a few screenshots; that the author agrees (the owner is the author); that the
   listing is in the source (`fastlane/`); reproducible builds (done: `binary:` and `AllowedAPKSigningKeys`) and ABI
   splits (done); auto-updates from tags (done). Reviewers also ask why the app needs its permissions: it is a
   peer-to-peer node that keeps sharing in the background (local network and multicast, foreground services, start at
   boot, notifications, asking to be left out of battery optimisation).
4. The pipeline builds both APKs in F-Droid's container and compares each with the GitHub release's APK. Reviewers
   usually ask about what the scanner reports and about the network services the app talks to (below), and may ask to
   change the recipe (for instance to install Rust another way); keep `docs/fdroid/` in step with what is merged.

Screenshots (fastlane `images/phoneScreenshots/`, and for the merge request): the Library with a few releases, a
release page with its signer and rip log score, the player, Downloads with a download in progress, and the setup's
first screen. They need synthetic music and peers, never real libraries.

## Anti-features

F-Droid labels apps that rely on services or code it does not consider free. What the app does that a reviewer may
ask about:

- AccurateRip: the node asks the AccurateRip database (accuraterip.com, a closed service) about CD rips, to check them,
  unless the user turns off "Check logs against AccurateRip" in Settings. F-Droid usually marks such apps
  `NonFreeNet`. The recipe has no `AntiFeatures:` entry yet: adding `NonFreeNet` (with a one-line reason) or turning
  the lookups off by default is the owner's choice.
- The node finds its first peers through the owner's bootstrap node (free software, the same `szn` daemon). On a phone
  whose DNS servers cannot be read, names are resolved through Cloudflare's public DNS. Neither is usually flagged.
- Libraries: all from Maven Central and Google's Maven repository, no Google Play services or Firebase. JNA's AAR
  carries its own prebuilt native library (LGPL-2.1 or Apache-2.0); other F-Droid apps ship it too, but a reviewer may
  ask about it. The Rust crates are under free licences (MIT, Apache-2.0, BSD, ISC, MPL-2.0, Unicode, Zlib, CC0;
  `webpki-roots` under CDLA-Permissive-2.0, Mozilla's list of root certificates).
