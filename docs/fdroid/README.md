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
0.5.0: change `versionName`, `versionCode`, `commit`, `CurrentVersion` and `CurrentVersionCode` if that release has
another version.

1. On GitLab, fork fdroiddata and copy the recipe to `metadata/io.github.defvs.sazanami.yml`.
2. Check it, in fdroiddata's folder with fdroidserver installed (or let the merge request's pipeline do it):
   `fdroid lint io.github.defvs.sazanami`, `fdroid rewritemeta io.github.defvs.sazanami` (must change nothing), and
   `fdroid build -v -l io.github.defvs.sazanami`.
3. Open a merge request with the "App inclusion" template. It asks for: the app's source and licence (MIT), that the
   app's author agrees (the owner is the author), the anti-features (below), and a short reason for each permission
   that stands out (the app is a peer-to-peer node: network, local network, foreground service, notifications,
   battery optimisation, media files). The pipeline then builds the app in F-Droid's container and compares it with
   the GitHub APKs.
4. Reviewers usually ask about anything the scanner reports and about network services the app talks to. They may
   ask to change the recipe (for instance to install Rust another way); keep `docs/fdroid/` in step with what is
   merged.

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
  carries its own prebuilt native library (LGPL-2.1 or Apache-2.0), which F-Droid accepts. The Rust crates are under
  free licences (MIT, Apache-2.0, BSD, ISC, MPL-2.0, Unicode, Zlib, CC0; `webpki-roots` under CDLA-Permissive-2.0,
  Mozilla's list of root certificates).
