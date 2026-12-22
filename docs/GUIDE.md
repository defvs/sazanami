# How Sazanami works

Sazanami shares music between people's computers. It knows a track by its sound, not by its file, so a renamed,
retagged or re-encoded copy still matches. People sign the releases they rip or buy, and you choose whose signatures
you go by.

## Glossary

- **Identity**: you on the network. A key, written `szn1…`, with a name and a picture. Names are not unique, so the
  app also shows a fingerprint of the key.
- **Root key**: the master key of your identity, kept in a file. Your computers don't need it day to day, so keep it
  offline.
- **Recovery words**: the root key written as 24 words. They bring your identity back if the file is lost. Whoever
  has them can sign as you.
- **Node**: Sazanami running on a computer. It indexes your music, talks to other nodes, downloads and serves. One
  identity can run on several nodes.
- **Release**: an album as one person ripped or bought it: its tracks, plus its log, cue, cover, scans and tags.
  Releases of the same album are grouped together.
- **Sign**: publish a record of a release under your identity: what it is, which audio it holds, how it was ripped.
  Signing uploads no music.
- **Share**: let others download the music in one of your folders.
- **Follow**: see the releases someone signs, and go by their trusts, blocks and notes.
- **Trust**: vouch for someone. The people who follow you then see what that person signs too.
- **Block**: hide someone, even when a person you follow trusts them.
- **Curator**: anyone people follow. There is no special account: every identity can be one.
- **Note**: a signed remark on a release: a comment, "preferred version", "bad rip", corrections to its tags, or
  "same release as" another one.
- **Peer**: another node yours is connected to.

## Who you see

![You follow Mika and Odile. Mika trusts Ren and Sami, Odile trusts Tove. Ren trusts Ugo, whose release is not
shown.](guide/who-you-see.svg)

You see the releases signed by the people you follow, and by the people they trust. Here you follow Mika and Odile,
so you see their releases and those of Ren, Sami and Tove. Untick **From trusted users** in the Library's filters to
hide Ren, Sami and Tove and the releases only they signed.

Trust reaches one step only. Ren trusts Ugo, but you don't follow Ren, so Ugo's releases stay out of your library.
Follow Ren and they appear.

Blocks work the same way: when someone you follow blocks a person, you don't see that person either, unless you
follow them yourself.

## Where downloads come from

![Your download takes pieces from Sami, who signed the release, from Kael and Pia, whom you don't follow, and from
Jun, who downloaded it earlier. You pass pieces on to the next downloader.](guide/where-downloads-come-from.svg)

Following decides what you see, not where the music comes from. A download takes pieces from every node that serves
the release: the person who signed it, people you have never heard of, and people who downloaded it before you. Each
piece is checked against the signed record, so no one can slip you different audio.

What you download is served again as soon as each piece arrives. A new release spreads without its ripper sending
every copy.

## As a downloading user

**Your identity.** Every node has one; the app makes it at the first start. Write the recovery words down and keep
them offline. Lose them and the root key file, and the identity is gone for good.

**Follow curators.** Ask for their follow link (`sazanami://follow/szn1…`) or their key. Follow people whose rips and
judgement you rely on: through them you also see the people they trust. Keep the people you follow in order: when two
of them disagree about corrections or the best version, the higher one wins.

**Picking a version.** An album often has several releases: a CD rip, a store download, a reissue. They are ordered
like this:

1. A "bad rip" note from someone you follow sends a release to the bottom; a "preferred" note sends it to the top.
2. Verified rips: AccurateRip agrees, or the rip log scores 100.
3. Releases signed by more of the people you see.
4. The better rip log.

Signatures from strangers count for nothing in this order, since anyone can make as many identities as they like.

**Listening first.** A track that is only on the network plays without a download: its pieces are fetched as it
plays and deleted a couple of minutes after it stops.

**Corrections.** Curators can sign corrections to a release's tags. Downloads keep the tags as they were signed
unless you choose to apply the corrections.

**Blocking.** A block overrides a trust. If someone you follow trusts a person you don't want, block that person. A
block from someone you follow overrides the other curators' trusts in the same way, unless you follow the blocked
person yourself.

**What others can see.** Your profile is public. Peers see your node's IP address and what it downloads and serves,
as with BitTorrent. Your follows are not published, but your node announces whose records it keeps, so they can be
worked out.

## As a sharing user or curator

Sharing and signing are two separate things.

**Sharing.** Add your music folders to your library and choose which ones to share. A shared folder serves every
release in it that is signed by you or by someone you see. You don't have to sign music someone else already signed
to share it, and music nobody signed can't be found by anyone. Your node serves only while it runs: closing the app
stops it, unless "Keep sharing when the window is closed" is on in Settings.

**Signing.** A record holds the release's details (title, artist, date, label, catalog number), each track by its
sound, and every other file: log, cue, cover, scans, playlists, with the original tags and folder layout. A download
rebuilds the release as you published it.

Before you sign, you see every file, with user names and e-mail addresses highlighted: rip logs often hold a Windows
user name, and store downloads can hold buyer details. Drop the files you don't want public, and fix the details and the
tags. Tag fixes go into the record, and into your files too while "Write tag fixes into my files" is on in Settings (it
is by default); the sound in your files is checked to stay the same.

What you sign is public and goes to everyone who follows you. You can replace a record with a corrected one, or
retract it, and nodes hide the old one when they get the update. Still, treat anything you sign as public for good.

**Curating.** Post your follow link where your community will find it. Trust the people whose rips you vouch for:
the people who follow you then see their releases. Block people who sign junk or fakes. Notes guide the people who
follow you: mark a release "preferred" or "bad rip", sign corrections to its tags, or link two releases of the same
album that Sazanami can't match on its own (a CD rip and a store download of the same album rarely have identical
audio).

## Teams and groups

One identity can run on several computers, and one computer can hold several identities.

**Your own computers.** Each computer has its own key under your identity, approved with the root key. If a
computer is lost or stolen, revoke its key with the root key: anything it signs afterwards is rejected everywhere.

**A shared identity.** A rip group, a label or a circle of friends can sign as one identity:

- One person, the founder, creates it and keeps its root key.
- Each member's node joins the identity and gets its own key. The founder approves it after comparing its fingerprint
  with the member another way, in person or by phone.
- Members then sign as the group as well as themselves. On a node with several identities, you choose which one
  signs. Others can tell that identities on the same node share it.
- To remove a member, the founder revokes their key. Members never hold the root key, so they can't come back on
  their own.

Losing the root key and its recovery words loses the identity: the people who follow it have to follow a new one.

## Private groups

A group shares releases among its members only, beside the public network.

- In the app, File → New Group… makes one. Its founder invites each person with a link of their own, which works
  once, within a week; they paste it into File → Join Group…. Only the founder invites and removes members;
  members see each other's names.
- A group's releases show in your library with the public ones, marked with two people. The filter pane's From box
  shows the public network, a group, or both.
- In Settings → Library folders, each folder is shared with everyone, with some of your groups, or with nobody.
  When you sign a release, you sign it for everyone or for one group. Releases you download from a group go to that
  group's own folder, shared with that group alone.
- Nothing of a group goes to the public network: people outside it can't see its releases or fetch its files.

## Backups

Your recovery words bring your identity back, and other nodes send back the releases you signed that they hold.
A backup brings back the rest: whom you follow and in what order, your limits, your private groups and the invites
you sent, your library folders and how they are shared, your settings, and your other identities.

- Settings → Backup → Save a backup… writes one file. The automatic copy writes one into a folder you pick, every day
  and after changes, and keeps the last few. On Android, Android's own backup also takes it.
- The file is locked to your identity: only your recovery words or root key file open it. It holds no key and no
  music. Keep it private all the same: it holds your group invites.
- On a new computer or phone, give your words first, then the backup; the setup then asks only for what the backup
  did not bring back. In a running Sazanami, Settings → Backup → Restore a backup… adds what it holds; nothing you
  have is removed.
- If the old computer is gone for good, tick the box that revokes it: it can no longer sign as you, and what it
  signed stays valid.
- Folders that are not on the new computer are listed; on Android you pick each folder again.
- From the command line: `szn backup save <file>`, `szn backup restore <file>`, or `szn init --recover --backup
  <file>` on a new computer.
