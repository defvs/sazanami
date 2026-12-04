# Sazanami

Peer-to-peer music sharing. Sazanami knows a track by its sound, not by its file, so renamed, retagged or converted
files are still shared.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/overview-dark.svg">
  <img src="docs/readme/overview-light.svg" width="880" alt="Top: Nao, Kael, Pia and Jun hold the same track as four different files: downloaded, renamed and retagged, converted to WavPack, kept in a ZIP. It is the same sound, so your download takes pieces from all four. Right: you follow Mika and Odile, Mika trusts Sami and Odile trusts Tove. You see the releases all four of them sign, and the one you are downloading is Sami's.">
</picture>

- File names, folders, tags and formats don't matter: arrange your library as you like, or keep releases in their
  ZIPs.
- A download takes pieces from everyone who has the same music, whatever their files look like.
- A release comes with its rip log, cue, cover and scans, as its ripper published it.
- You see the releases signed by the people you follow, and by the people they trust.
- No server, no tracker, no account.

## How it works

1. Add your music folders and choose which ones to share.
2. Follow people whose rips you rely on: a ripper, a label, a circle of friends.
3. Search and download. What you download is shared on as it arrives.
4. Sign what you rip or buy, so the people who follow you see it.

More in [the guide](docs/GUIDE.md). Design: [docs/DESIGN.md](docs/DESIGN.md).

## Get it

From the [releases](https://github.com/defvs/sazanami/releases) (and a nightly build):

- **Windows**: the installer (`…-windows-setup.exe`), or the portable zip, which keeps everything in its folder and
  runs from a USB stick.
  Windows SmartScreen warns because it is not signed: More info, Run anyway.
- **macOS** (Apple silicon): the `.dmg`. macOS blocks it the first time because it is not signed: System Settings,
  Privacy & Security, Open Anyway.
- **Linux**: the AppImage, for most distributions.
- **Command line only**: `szn` for Linux (any distribution) or Windows.

WavPack, APE, TAK and TTA files need ffmpeg. More in [the app's notes](crates/szn-app/README.md).

MIT licence.
