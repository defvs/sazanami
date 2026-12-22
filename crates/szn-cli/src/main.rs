//! The `szn` command: sets up a node (`szn init`, `szn device`), runs it (`szn daemon`), and drives a running daemon
//! through its local API (every other command). `--json` prints the API's answers as they are.

#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]

mod clean;
mod import;
mod keycmd;
mod out;

/// The static Linux build (musl) allocates with mimalloc: musl's own allocator is slow with many threads.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use szn_daemon::client::{Client, query};

/// Share your music library peer to peer, by audio hash, with signed provenance records.
#[derive(Parser)]
#[command(name = "szn", version)]
struct Cli {
    /// The node's data folder [default: $XDG_DATA_HOME/sazanami; macOS: ~/Library/Application Support/sazanami;
    /// Windows: %LOCALAPPDATA%\sazanami; with a file named `portable` beside szn: the `data` folder beside it].
    #[arg(long, global = true, env = "SZN_DATA_DIR", value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// The settings file [default: config.toml in --data-dir or a portable install's data folder, else
    /// $XDG_CONFIG_HOME/sazanami/config.toml; macOS: ~/Library/Application Support/sazanami/config.toml; Windows:
    /// %APPDATA%\sazanami\config.toml].
    #[arg(long, global = true, env = "SZN_CONFIG", value_name = "FILE")]
    config: Option<PathBuf>,
    /// Print the daemon's answers as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up this node: a new identity (root key, to move offline, and its 24 recovery words) and this computer's
    /// device key; or an existing identity, from its root key file or its words.
    Init {
        /// Encrypt the root key file with a passphrase (asked, or $SZN_PASSPHRASE).
        #[arg(long)]
        passphrase: bool,
        /// Join an existing identity: this computer becomes one more device of the root key in FILE.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["passphrase", "root_key_out", "recover"])]
        root_key: Option<PathBuf>,
        /// Restore the root key from its 24 words (asked, or read from standard input), write it to --root-key-out
        /// and set this node up with it.
        #[arg(long)]
        recover: bool,
        /// Where to write the root key [default: ~/sazanami-root.key].
        #[arg(long, value_name = "FILE")]
        root_key_out: Option<PathBuf>,
        /// A label for this device (public).
        #[arg(long)]
        label: Option<String>,
        /// With --recover or --root-key: restore this backup file into the new node (checked whole first).
        #[arg(long, value_name = "FILE")]
        backup: Option<PathBuf>,
        /// With --backup: revoke the device key of the install that made the backup, keeping what it signed.
        #[arg(long, requires = "backup")]
        revoke_old: bool,
    },
    /// The identities of this node: list, new, join, and the recovery words of a root key file.
    #[command(subcommand)]
    Identity(IdentityCmd),
    /// Devices of an identity: list, add or revoke (add and revoke need the root key file).
    #[command(subcommand)]
    Device(DeviceCmd),
    /// Backups of this node: save one, restore one, the automatic copies.
    #[command(subcommand)]
    Backup(BackupCmd),
    /// Run the node.
    Daemon {
        /// The API's address [default: 127.0.0.1:7740]. Anything but a loopback address lets other computers reach it.
        #[arg(long, value_name = "ADDR")]
        listen: Option<SocketAddr>,
    },
    /// Stop the running daemon.
    Stop,
    /// Library folders.
    #[command(subcommand)]
    Library(LibraryCmd),
    /// Review a release folder or ZIP, then sign a release record.
    Import(import::ImportArgs),
    /// The records of a file (or a file inside a ZIP: ARCHIVE.zip/member/path), with log checks.
    Whois {
        /// The file.
        file: PathBuf,
        /// A member of the ZIP given as FILE.
        #[arg(long)]
        member: Option<String>,
        /// Do not ask peers, mirrors or TOC providers.
        #[arg(long)]
        no_lookup: bool,
    },
    /// Search titles and artists.
    Search {
        /// Words.
        #[arg(required = true)]
        text: Vec<String>,
        /// Most results.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// A release: its group, versions, records, ranking reasons, notes and "also on".
    Show {
        /// A release record, version or track ID (8+ hex characters).
        id: String,
    },
    /// The log of a record with its check results.
    Log {
        /// The record.
        entry: String,
        /// Only this disc.
        #[arg(long)]
        disc: Option<u32>,
    },
    /// One entry as stored.
    Entry {
        /// The entry ID.
        id: String,
    },
    /// Download a release and rebuild its files.
    Get(GetArgs),
    /// Downloads with progress; `downloads cancel <id>`.
    Downloads {
        #[command(subcommand)]
        cmd: Option<DownloadsCmd>,
    },
    /// Follow a key (a follow link or szn1… key).
    Follow {
        /// Link or key.
        key: String,
        /// Its feed limit: a size (2G, 500M), or double.
        #[arg(long, value_name = "SIZE")]
        limit: Option<String>,
    },
    /// The feed limit of a followed or trusted key; with a size (2G, 500M), double or default, sets it.
    Limit {
        /// Link or key.
        key: String,
        /// A size, double or default.
        limit: Option<String>,
    },
    /// Stop following a key. Unless it stays trusted, its feed goes, but for the releases downloaded or held.
    Unfollow {
        /// Key.
        key: String,
    },
    /// Followed, trusted and blocked keys; `--order` sets the priority of followed keys.
    Following {
        /// Followed keys in priority order (those not named keep their order after them).
        #[arg(long, num_args = 1..)]
        order: Vec<String>,
    },
    /// Your profile; `profile set --name --about --avatar`.
    Profile {
        #[command(subcommand)]
        cmd: Option<ProfileCmd>,
        /// Another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY", global = true)]
        as_: Option<String>,
    },
    /// Your follow link.
    Link {
        /// Another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
    /// Trust a key (one level: their releases count for you).
    Trust(RegisterArgs),
    /// Take back a trust.
    Untrust(RegisterArgs),
    /// Block a key.
    Block(RegisterArgs),
    /// Take back a block.
    Unblock(RegisterArgs),
    /// Publish a note on a release, version, track or TOC.
    Note {
        /// What the note is about (an ID; toc:<hex> for a TOC).
        target: String,
        /// The kind.
        kind: NoteKindArg,
        /// Free text.
        #[arg(long)]
        text: Option<String>,
        /// A metadata field (Vorbis comment name), repeatable: --field ALBUM="Title".
        #[arg(long = "field", value_name = "NAME=VALUE")]
        fields: Vec<String>,
        /// The other release (same_release).
        #[arg(long)]
        other: Option<String>,
        /// Sign as another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
        /// Sign the note for this private group (its ID or name); members only see it.
        #[arg(long, value_name = "GROUP")]
        group: Option<String>,
    },
    /// Retract one of your entries.
    Retract {
        /// The entry.
        entry: String,
        /// Sign as another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
    /// Serve orphan lookups for every feed held, and announce the mirror key.
    Mirror {
        /// on or off.
        state: OnOff,
    },
    /// The download folder; with a folder, makes it the download folder (written to the settings file).
    DownloadDir {
        /// The new download folder.
        dir: Option<PathBuf>,
    },
    /// The node's state.
    Status,
    /// Connected peers; `peers connect <multiaddr>` dials one.
    Peers {
        #[command(subcommand)]
        cmd: Option<PeersCmd>,
    },
    /// Sync feeds with connected peers now.
    Sync,
    /// Private groups: create, invite, join, members, leave.
    #[command(subcommand)]
    Group(GroupCmd),
}

#[derive(Subcommand)]
enum GroupCmd {
    /// The groups of this node.
    List,
    /// Found a group: you invite its members, who share records and audio with the group only.
    Create {
        /// Its name.
        name: String,
        /// Found it as another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
    /// A group: members, invites, its node.
    Show {
        /// The group: its ID (8+ hex characters) or name.
        group: String,
    },
    /// Make an invite link for one person (works once, for 7 days).
    Invite {
        /// The group.
        group: String,
        /// Who it is for (shown to the group).
        #[arg(long)]
        name: Option<String>,
    },
    /// Cancel an open invite.
    Cancel {
        /// The group.
        group: String,
        /// The invite's ID (8+ hex characters).
        invite: String,
    },
    /// Join a group with an invite link.
    Join {
        /// The link (sazanami://join/…).
        link: String,
        /// Join as another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
    /// Remove a member (they keep what they have).
    Remove {
        /// The group.
        group: String,
        /// The member: key, fingerprint or name.
        member: String,
    },
    /// Leave a group (its folder and files stay).
    Leave {
        /// The group.
        group: String,
    },
    /// Move the group's folder, where its downloads go.
    Folder {
        /// The group.
        group: String,
        /// The new folder.
        dir: PathBuf,
    },
    /// Sync with the group's members now.
    Sync {
        /// The group.
        group: String,
    },
}

#[derive(Subcommand)]
enum IdentityCmd {
    /// The identities of this node and whether each can sign.
    List,
    /// Make a new identity on this node (a group, say): its root key file, its 24 recovery words and a device key.
    New {
        /// Encrypt the root key file with a passphrase (asked, or $SZN_PASSPHRASE).
        #[arg(long)]
        passphrase: bool,
        /// Where to write the root key [default: ~/sazanami-<fingerprint>.key].
        #[arg(long, value_name = "FILE")]
        root_key_out: Option<PathBuf>,
        /// A label for this device (public).
        #[arg(long)]
        label: Option<String>,
    },
    /// Add an identity made elsewhere to this node, with a new device key. Without its root key, it prints the
    /// device key to send to whoever holds the root key (szn device add); with it, the device is added at once.
    Join {
        /// The identity's szn1… key or follow link.
        #[arg(required_unless_present_any = ["root_key", "recover"])]
        key: Option<String>,
        /// The identity's root key file: add the device at once.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["recover", "passphrase", "root_key_out"])]
        root_key: Option<PathBuf>,
        /// Restore the root key from its 24 words (asked, or read from standard input), write it to --root-key-out
        /// and add the device at once.
        #[arg(long)]
        recover: bool,
        /// With --recover: where to write the root key [default: ~/sazanami-<fingerprint>.key].
        #[arg(long, value_name = "FILE", requires = "recover")]
        root_key_out: Option<PathBuf>,
        /// With --recover: encrypt the root key file with a passphrase.
        #[arg(long, requires = "recover")]
        passphrase: bool,
        /// A label for this device (public).
        #[arg(long)]
        label: Option<String>,
    },
    /// Print the 24 recovery words of a root key file.
    Words {
        /// The root key file.
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum BackupCmd {
    /// Write a backup file of this node (encrypted to its identity; it holds no private key).
    Save {
        /// The file to write.
        file: PathBuf,
        /// Leave out the small files that go with the records (logs, cues, tags, covers).
        #[arg(long)]
        no_blobs: bool,
    },
    /// Restore a backup file into the running node: what it holds is added, nothing is removed. Opening it takes the
    /// root key: its 24 words (asked, or read from standard input) or --root-key.
    Restore {
        /// The backup file.
        file: PathBuf,
        /// The root key file, instead of the words.
        #[arg(long, value_name = "FILE")]
        root_key: Option<PathBuf>,
        /// Also set the backup's settings.
        #[arg(long)]
        settings: bool,
        /// Also add the backup's library folders that exist here, with their sharing.
        #[arg(long)]
        folders: bool,
        /// Revoke the device key of the install that made the backup, keeping what it signed.
        #[arg(long)]
        revoke_old: bool,
    },
    /// The automatic copies: their settings and the last one made.
    Status,
}

#[derive(Subcommand)]
enum DeviceCmd {
    /// An identity's devices.
    List {
        /// Another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
    /// Authorise a device key (szd1…) made by `szn init` or `szn identity join` elsewhere.
    Add {
        /// The device key.
        key: String,
        /// The root key file.
        #[arg(long, value_name = "FILE")]
        root_key: PathBuf,
        /// A label.
        #[arg(long)]
        label: Option<String>,
        /// Do not ask before adding.
        #[arg(long, short)]
        yes: bool,
    },
    /// Revoke a device: its entries become invalid except those kept.
    Revoke {
        /// The device key.
        key: String,
        /// The root key file.
        #[arg(long, value_name = "FILE")]
        root_key: PathBuf,
        /// Entries of the device that stay valid.
        #[arg(long, num_args = 1..)]
        keep: Vec<String>,
        /// Keep every entry the device signed so far (as this node holds them).
        #[arg(long, conflicts_with = "keep")]
        keep_all: bool,
    },
    /// The entries a device signed (for --keep).
    Entries {
        /// The device key.
        key: String,
        /// Another identity of this node (szn identity list).
        #[arg(long = "as", value_name = "IDENTITY")]
        as_: Option<String>,
    },
}

#[derive(Subcommand)]
enum LibraryCmd {
    /// Add a folder, or change whether a library folder is shared.
    Add {
        /// The folder.
        dir: PathBuf,
        /// Serve its audio and files to peers.
        #[arg(long, conflicts_with = "no_share")]
        share: bool,
        /// Keep it to yourself (used for identification only).
        #[arg(long)]
        no_share: bool,
        /// Share it with this group (ID, prefix or name; repeat for several): exactly these groups.
        #[arg(long = "group", value_name = "GROUP", conflicts_with = "no_groups")]
        groups: Vec<String>,
        /// Share it with no group.
        #[arg(long)]
        no_groups: bool,
        /// Do not scan it now.
        #[arg(long)]
        no_scan: bool,
    },
    /// Library folders.
    List,
    /// Remove a folder (its files stay where they are).
    Remove {
        /// The folder.
        dir: PathBuf,
    },
    /// Scan one folder or all, and wait.
    Scan {
        /// The folder (or a path inside one).
        dir: Option<PathBuf>,
    },
    /// Folders with their counts and scan state.
    Status,
}

#[derive(Args)]
struct GetArgs {
    /// A version, a release record or a track ID, then more track IDs: with track IDs, only those tracks.
    #[arg(required = true, value_name = "TARGET")]
    targets: Vec<String>,
    /// Only this track, by number: N (disc 1) or DISC.N. Repeatable.
    #[arg(long = "track", value_name = "N")]
    track: Vec<String>,
    /// The record to rebuild from [default: the top-ranked one].
    #[arg(long)]
    record: Option<String>,
    /// The output folder [default: the download folder].
    #[arg(long, value_name = "DIR")]
    to: Option<PathBuf>,
    /// Write the release as one ZIP, as it was published (it takes no name template or choice of files).
    #[arg(long)]
    zip: bool,
    /// Each track's path below the output folder, without the extension, e.g. '%artist% - %album%/%tracknum%.
    /// %track%' ([...] is left out when a placeholder in it is empty); '' for the original names [default: the
    /// download_name setting].
    #[arg(long, value_name = "TEMPLATE")]
    name: Option<String>,
    /// Extras to write: log, cue, playlist, cover, scan, booklet, other (comma-separated), all, or auto (all when
    /// the tracks land in a folder of their own) [default: the download_extras setting].
    #[arg(long, value_name = "KINDS", conflicts_with = "no_extras")]
    extras: Option<String>,
    /// No extras: the tracks only.
    #[arg(long)]
    no_extras: bool,
    /// Leave out the extras whose release path matches, e.g. 'Scans/*' or '*.m3u'. Repeatable.
    #[arg(long, value_name = "GLOB")]
    skip: Vec<String>,
    /// Embed the release's cover in each track that has no cover of its own.
    #[arg(long, conflicts_with = "no_embed_cover")]
    embed_cover: bool,
    /// Do not embed the cover (overrides the download_embed_cover setting).
    #[arg(long)]
    no_embed_cover: bool,
    /// Track files or a disc image with a cue.
    #[arg(long, value_enum)]
    layout: Option<Layout>,
    /// Apply the metadata corrections of followed keys to the tags.
    #[arg(long)]
    apply_corrections: bool,
    /// Replace files that exist with other bytes.
    #[arg(long)]
    replace: bool,
    /// Wait until the download ends.
    #[arg(long)]
    wait: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Layout {
    Tracks,
    Image,
}

#[derive(Subcommand)]
enum DownloadsCmd {
    /// Cancel a download (its pieces and partial files are deleted).
    Cancel {
        /// The download.
        id: String,
    },
    /// Wait until a download ends.
    Wait {
        /// The download.
        id: String,
    },
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// Publish a new profile.
    Set {
        /// Display name.
        #[arg(long)]
        name: Option<String>,
        /// About text ("" removes it).
        #[arg(long)]
        about: Option<String>,
        /// A JPEG or PNG of at most 256 KiB ("" removes it).
        #[arg(long, value_name = "FILE")]
        avatar: Option<PathBuf>,
    },
}

#[derive(Args)]
struct RegisterArgs {
    /// The key (follow link or szn1…).
    key: String,
    /// Why (published with the entry).
    #[arg(long)]
    reason: Option<String>,
    /// Sign as another identity of this node (szn identity list).
    #[arg(long = "as", value_name = "IDENTITY")]
    as_: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum NoteKindArg {
    Preferred,
    BadRip,
    Metadata,
    SameRelease,
    Comment,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
enum PeersCmd {
    /// Dial a peer by multiaddr.
    Connect {
        /// The address (/ip4/…/tcp/…/p2p/…).
        addr: String,
    },
}

/// What every command needs.
struct Ctx {
    data_dir: PathBuf,
    data_given: bool,
    config: Option<PathBuf>,
    json: bool,
}

impl Ctx {
    fn client(&self) -> Result<Client> {
        Client::for_data_dir(&self.data_dir)
    }

    /// The settings file the daemon of this data folder reads.
    fn config_file(&self) -> Option<PathBuf> {
        self.config
            .clone()
            .or_else(|| szn_daemon::config::config_path(self.data_given.then_some(self.data_dir.as_path())))
    }

    /// Prints an answer: JSON as the API gave it, or the text `human` makes (from peer text cleaned for a
    /// terminal, [`clean`]).
    fn print(&self, v: &Value, human: impl FnOnce(&Value)) {
        if self.json {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        } else {
            human(&clean::out(v));
        }
    }
}

fn main() {
    // `szn … | head`: stop quietly when the reader goes away.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let p = info.payload();
        let msg = p.downcast_ref::<String>().map(String::as_str).or_else(|| p.downcast_ref::<&str>().copied());
        if msg.is_some_and(|m| m.contains("Broken pipe")) {
            std::process::exit(141);
        }
        default_hook(info);
    }));
    let cli = Cli::parse();
    let data_given = cli.data_dir.is_some();
    let data_dir = match cli.data_dir.clone().or_else(szn_daemon::config::default_data_dir) {
        Some(d) => absolute(&d),
        None => {
            eprintln!("szn: no data folder; give --data-dir");
            std::process::exit(2);
        }
    };
    let ctx = Ctx { data_dir, data_given, config: cli.config.clone(), json: cli.json };
    if let Err(e) = run(&ctx, cli.cmd) {
        eprintln!("szn: {}", clean::err_text(&format!("{e:#}")));
        std::process::exit(1);
    }
}

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn run(ctx: &Ctx, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Init { passphrase, root_key, recover, root_key_out, label, backup, revoke_old } => keycmd::init(
            ctx,
            keycmd::InitArgs {
                with_passphrase: passphrase,
                root_key,
                recover,
                root_key_out,
                label,
                backup,
                revoke_old,
            },
        ),
        Cmd::Identity(c) => keycmd::identity(ctx, c),
        Cmd::Device(c) => keycmd::device(ctx, c),
        Cmd::Backup(c) => keycmd::backup(ctx, c),
        Cmd::Daemon { listen } => daemon(ctx, listen),
        Cmd::Stop => {
            let v = ctx.client()?.post("/api/shutdown", &json!({}))?;
            ctx.print(&v, |_| println!("Stopping."));
            Ok(())
        }
        Cmd::Library(c) => library(ctx, c),
        Cmd::Import(a) => import::run(ctx, a),
        Cmd::Whois { file, member, no_lookup } => {
            let (file, member) = split_zip_path(&file, member)?;
            let v =
                ctx.client()?.post("/api/whois", &json!({ "path": file, "member": member, "lookup": !no_lookup }))?;
            ctx.print(&v, out::whois);
            Ok(())
        }
        Cmd::Search { text, limit } => {
            let q = text.join(" ");
            let v = ctx.client()?.get(&format!("/api/search?q={}&limit={limit}", query(&q)))?;
            ctx.print(&v, out::search);
            Ok(())
        }
        Cmd::Show { id } => {
            let v = ctx.client()?.get(&format!("/api/show/{}", query(&id)))?;
            ctx.print(&v, out::show);
            Ok(())
        }
        Cmd::Log { entry, disc } => {
            let d = disc.map(|d| format!("?disc={d}")).unwrap_or_default();
            let v = ctx.client()?.get(&format!("/api/log/{}{d}", query(&entry)))?;
            ctx.print(&v, out::log);
            Ok(())
        }
        Cmd::Entry { id } => {
            let v = ctx.client()?.get(&format!("/api/entries/{}", query(&id)))?;
            ctx.print(&v, |v| println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()));
            Ok(())
        }
        Cmd::Get(a) => get(ctx, a),
        Cmd::Downloads { cmd } => downloads(ctx, cmd),
        Cmd::Follow { key, limit } => {
            let mut body = json!({ "key": key });
            if let Some(l) = limit {
                body["limit"] = json!(l);
            }
            let v = ctx.client()?.post("/api/follow", &body)?;
            ctx.print(&v, |v| println!("Following {}", v["following"].as_str().unwrap_or_default()));
            Ok(())
        }
        Cmd::Limit { key, limit } => {
            let c = ctx.client()?;
            let v = match limit {
                Some(l) => c.post("/api/limit", &json!({ "key": key, "limit": l }))?,
                None => c.get(&format!("/api/key/{}", query(&key)))?,
            };
            ctx.print(&v, out::limit);
            Ok(())
        }
        Cmd::Unfollow { key } => {
            let v = ctx.client()?.post("/api/unfollow", &json!({ "key": key }))?;
            ctx.print(&v, |v| println!("No longer following {}", v["unfollowed"].as_str().unwrap_or_default()));
            Ok(())
        }
        Cmd::Following { order } => {
            let c = ctx.client()?;
            let v = if order.is_empty() {
                c.get("/api/follows")?
            } else {
                c.post("/api/follows/order", &json!({ "keys": order }))?
            };
            ctx.print(&v, out::following);
            Ok(())
        }
        Cmd::Profile { cmd, as_ } => profile(ctx, cmd, as_),
        Cmd::Link { as_ } => {
            let v = ctx.client()?.get(&format!("/api/link{}", as_query(&as_)))?;
            ctx.print(&v, |v| {
                println!("{}", v["link"].as_str().unwrap_or_default());
                eprintln!("Key {}  ({})", v["key"].as_str().unwrap_or_default(), v["fp"].as_str().unwrap_or_default());
            });
            Ok(())
        }
        Cmd::Trust(a) => register(ctx, "trust", a),
        Cmd::Untrust(a) => register(ctx, "untrust", a),
        Cmd::Block(a) => register(ctx, "block", a),
        Cmd::Unblock(a) => register(ctx, "unblock", a),
        Cmd::Note { target, kind, text, fields, other, as_, group } => {
            let kind = match kind {
                NoteKindArg::Preferred => "preferred",
                NoteKindArg::BadRip => "bad_rip",
                NoteKindArg::Metadata => "metadata",
                NoteKindArg::SameRelease => "same_release",
                NoteKindArg::Comment => "comment",
            };
            let fields = pairs(&fields)?;
            let v = ctx.client()?.post(
                "/api/note",
                &json!({ "target": target, "kind": kind, "text": text, "fields": fields, "other": other, "as": as_,
                         "group": group }),
            )?;
            ctx.print(&v, |v| println!("Note {}", v["entry"].as_str().unwrap_or_default()));
            Ok(())
        }
        Cmd::Retract { entry, as_ } => {
            let v = ctx.client()?.post("/api/retract", &json!({ "entry": entry, "as": as_ }))?;
            ctx.print(&v, |v| println!("Retract {}", v["entry"].as_str().unwrap_or_default()));
            Ok(())
        }
        Cmd::Mirror { state } => {
            let v = ctx.client()?.post("/api/mirror", &json!({ "on": matches!(state, OnOff::On) }))?;
            ctx.print(&v, |v| println!("Mirror mode {}", if v["mirror"] == true { "on" } else { "off" }));
            Ok(())
        }
        Cmd::DownloadDir { dir } => {
            let c = ctx.client()?;
            let v = match dir {
                Some(d) => c.post("/api/settings", &json!({ "download_dir": std::path::absolute(&d)? }))?,
                None => json!({ "download_dir": c.get("/api/status")?["download_dir"] }),
            };
            ctx.print(&v, |v| println!("{}", v["download_dir"].as_str().unwrap_or_default()));
            Ok(())
        }
        Cmd::Status => {
            let v = ctx.client()?.get("/api/status")?;
            ctx.print(&v, out::status);
            Ok(())
        }
        Cmd::Peers { cmd } => {
            let c = ctx.client()?;
            let v = match cmd {
                None => c.get("/api/peers")?,
                Some(PeersCmd::Connect { addr }) => c.post("/api/peers/connect", &json!({ "addr": addr }))?,
            };
            ctx.print(&v, out::peers);
            Ok(())
        }
        Cmd::Sync => {
            let v = ctx.client()?.post("/api/sync", &json!({}))?;
            ctx.print(&v, out::sync);
            Ok(())
        }
        Cmd::Group(c) => group(ctx, c),
    }
}

/// `szn group …`.
fn group(ctx: &Ctx, cmd: GroupCmd) -> Result<()> {
    let c = ctx.client()?;
    let at = |g: &str, rest: &str| format!("/api/groups/{}{rest}", query(g));
    match cmd {
        GroupCmd::List => ctx.print(&c.get("/api/groups")?, out::groups),
        GroupCmd::Create { name, as_ } => {
            ctx.print(&c.post("/api/groups", &json!({ "name": name, "as": as_ }))?, out::group_summary)
        }
        GroupCmd::Show { group } => ctx.print(&c.get(&at(&group, ""))?, out::group_show),
        GroupCmd::Invite { group, name } => {
            ctx.print(&c.post(&at(&group, "/invite"), &json!({ "name": name }))?, out::group_invite)
        }
        GroupCmd::Cancel { group, invite } => {
            let path = at(&group, &format!("/invites/{}/cancel", query(&invite)));
            ctx.print(&c.post(&path, &json!({}))?, out::group_invite)
        }
        GroupCmd::Join { link, as_ } => {
            ctx.print(&c.post("/api/groups/join", &json!({ "link": link, "as": as_ }))?, out::group_summary)
        }
        GroupCmd::Remove { group, member } => {
            ctx.print(&c.post(&at(&group, "/remove"), &json!({ "key": member }))?, out::group_member)
        }
        GroupCmd::Leave { group } => ctx
            .print(&c.post(&at(&group, "/leave"), &json!({}))?, |v| println!("Left the group {}.", out::s(&v["left"]))),
        GroupCmd::Folder { group, dir } => {
            let v = c.post(&at(&group, "/folder"), &json!({ "path": absolute(&dir) }))?;
            ctx.print(&v, out::group_summary)
        }
        GroupCmd::Sync { group } => ctx.print(&c.post(&at(&group, "/sync"), &json!({}))?, out::group_sync),
    }
    Ok(())
}

/// `?as=…` for a GET of the API, or nothing.
fn as_query(as_: &Option<String>) -> String {
    as_.as_deref().map(|a| format!("?as={}", query(a))).unwrap_or_default()
}

/// `NAME=VALUE` pairs.
fn pairs(list: &[String]) -> Result<std::collections::BTreeMap<String, String>> {
    list.iter()
        .map(|s| match s.split_once('=') {
            Some((k, v)) => Ok((k.trim().to_owned(), v.to_owned())),
            None => bail!("{s}: expected NAME=VALUE"),
        })
        .collect()
}

/// `dir/archive.zip/member/path` → (`dir/archive.zip`, `member/path`), when the path does not exist as given.
fn split_zip_path(file: &Path, member: Option<String>) -> Result<(PathBuf, Option<String>)> {
    if member.is_some() || file.exists() {
        return Ok((absolute(file), member));
    }
    let mut zip = PathBuf::new();
    let mut parts = file.components();
    for c in parts.by_ref() {
        zip.push(c);
        if zip.is_file() {
            let rest: PathBuf = parts.collect();
            if rest.as_os_str().is_empty() {
                break;
            }
            // Member names have `/` separators (on Windows too).
            let member = szn_sys::path::rel_string(&rest).unwrap_or_else(|| rest.to_string_lossy().into_owned());
            return Ok((absolute(&zip), Some(member)));
        }
    }
    bail!("{}: no such file", file.display())
}

fn daemon(ctx: &Ctx, listen: Option<SocketAddr>) -> Result<()> {
    let config = ctx.config_file();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SZN_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(szn_sys::term::stderr_colours())
        .init();
    let opts = szn_daemon::run::Options {
        data_dir: ctx.data_dir.clone(),
        config,
        listen,
        embedded: None,
        system_backup: None,
        backup_every: None,
    };
    szn_daemon::run::run(opts, szn_daemon::net::starter())
}

/// The node's groups (`GET /api/groups`), to name those library folders are shared with; null when no folder is.
fn group_names(c: &Client, v: &Value) -> Result<Value> {
    let any = |f: &Value| f["groups"].as_array().is_some_and(|g| !g.is_empty());
    let shared = any(v) || v["folders"].as_array().into_iter().flatten().any(any);
    if shared { c.get("/api/groups") } else { Ok(Value::Null) }
}

fn library(ctx: &Ctx, cmd: LibraryCmd) -> Result<()> {
    let c = ctx.client()?;
    match cmd {
        LibraryCmd::Add { dir, share, no_share, groups, no_groups, no_scan } => {
            let groups = (no_groups || !groups.is_empty()).then_some(groups);
            if !share && !no_share && groups.is_none() {
                bail!("say who may download from this folder: --share or --no-share, and --group or --no-groups");
            }
            let mut body = json!({ "path": absolute(&dir), "scan": !no_scan });
            if share || no_share {
                body["shared"] = json!(share);
            }
            if let Some(g) = groups {
                body["groups"] = json!(g);
            }
            let v = c.post("/api/library/add", &body)?;
            let groups = group_names(&c, &v)?;
            ctx.print(&v, |v| out::library_added(v, &groups));
        }
        LibraryCmd::List | LibraryCmd::Status => {
            let v = c.get("/api/library")?;
            let groups = group_names(&c, &v)?;
            ctx.print(&v, |v| out::library(v, &groups));
        }
        LibraryCmd::Remove { dir } => {
            let v = c.post("/api/library/remove", &json!({ "path": absolute(&dir) }))?;
            ctx.print(&v, |_| println!("Removed {}", dir.display()));
        }
        LibraryCmd::Scan { dir } => {
            let v = c.post("/api/library/scan", &json!({ "path": dir.as_deref().map(absolute) }))?;
            let groups = group_names(&c, &v)?;
            ctx.print(&v, |v| {
                for e in v["reports"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|r| r["errors"].as_array().into_iter().flatten())
                {
                    println!("  ! {}", e.as_str().unwrap_or_default());
                }
                out::library(v, &groups);
            });
        }
    }
    Ok(())
}

fn get(ctx: &Ctx, a: GetArgs) -> Result<()> {
    let c = ctx.client()?;
    let extras = if a.no_extras { Some("none".to_string()) } else { a.extras };
    let embed_cover = if a.embed_cover {
        Some(true)
    } else if a.no_embed_cover {
        Some(false)
    } else {
        None
    };
    let mut tracks: Vec<String> = a.targets[1..].to_vec();
    tracks.extend(a.track);
    let body = json!({
        "target": a.targets[0], "tracks": tracks, "record": a.record, "to": a.to.as_deref().map(absolute),
        "zip": a.zip, "name": a.name, "extras": extras, "skip": a.skip, "embed_cover": embed_cover,
        "layout": a.layout.map(|l| match l { Layout::Tracks => "tracks", Layout::Image => "image" }),
        "apply_corrections": a.apply_corrections, "replace": a.replace,
    });
    let v = c.post("/api/get", &body)?;
    if !a.wait {
        ctx.print(&v, out::download_started);
        return Ok(());
    }
    let id = v["id"].as_u64().context("no download ID")?.to_string();
    if !ctx.json {
        out::download_started(&clean::out(&v));
    }
    wait_download(ctx, &c, &id)
}

fn wait_download(ctx: &Ctx, c: &Client, id: &str) -> Result<()> {
    let mut last = String::new();
    loop {
        let all = c.get("/api/downloads")?;
        let d = all["downloads"]
            .as_array()
            .and_then(|l| l.iter().find(|d| d["id"].as_u64().is_some_and(|x| x.to_string() == id)))
            .cloned()
            .with_context(|| format!("no download {id}"))?;
        let state = d["state"].as_str().unwrap_or_default().to_owned();
        if !ctx.json {
            let line = out::download_line(&clean::err(&d));
            if line != last {
                eprintln!("{line}");
                last = line;
            }
        }
        match state.as_str() {
            "done" => {
                ctx.print(&d, |d| {
                    println!("Done: {}", d["output"].as_str().unwrap_or_default());
                    let count = |k: &str| d[k].as_array().map_or(0, Vec::len);
                    if count("unchanged") > 0 {
                        println!("  {} files written, {} already there", count("written"), count("unchanged"));
                    }
                    for m in d["missing"].as_array().into_iter().flatten() {
                        println!("  missing: {}", m.as_str().unwrap_or_default());
                    }
                    for n in d["notes"].as_array().into_iter().flatten() {
                        println!("  note: {}", n.as_str().unwrap_or_default());
                    }
                });
                return Ok(());
            }
            "failed" | "cancelled" => {
                ctx.print(&d, |_| {});
                bail!("download {state}: {}", d["error"].as_str().unwrap_or_default());
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(500)),
        }
    }
}

fn downloads(ctx: &Ctx, cmd: Option<DownloadsCmd>) -> Result<()> {
    let c = ctx.client()?;
    match cmd {
        None => {
            let v = c.get("/api/downloads")?;
            ctx.print(&v, out::downloads);
        }
        Some(DownloadsCmd::Cancel { id }) => {
            let v = c.post(&format!("/api/downloads/{}/cancel", query(&id)), &json!({}))?;
            ctx.print(&v, |_| println!("Cancelled {id}"));
        }
        Some(DownloadsCmd::Wait { id }) => wait_download(ctx, &c, &id)?,
    }
    Ok(())
}

fn profile(ctx: &Ctx, cmd: Option<ProfileCmd>, as_: Option<String>) -> Result<()> {
    let c = ctx.client()?;
    match cmd {
        None => {
            let v = c.get(&format!("/api/profile{}", as_query(&as_)))?;
            ctx.print(&v, |v| {
                if v.is_null() {
                    println!("No profile; set one with szn profile set --name <name>");
                } else {
                    println!("{}", v["name"].as_str().unwrap_or_default());
                    if let Some(a) = v["about"].as_str() {
                        println!("{a}");
                    }
                    if let Some(a) = v["avatar"].as_str() {
                        println!("avatar {a}");
                    }
                }
            });
        }
        Some(ProfileCmd::Set { name, about, avatar }) => {
            let avatar = match avatar {
                Some(p) if p.as_os_str().is_empty() => Some(String::new()),
                // The daemon reads the file itself (SPEC §10 `POST /api/profile`), so it gets the full path.
                Some(p) => Some(
                    szn_sys::path::canonical(&p)
                        .with_context(|| format!("{}", p.display()))?
                        .to_string_lossy()
                        .into_owned(),
                ),
                None => None,
            };
            let v = c.post("/api/profile", &json!({ "name": name, "about": about, "avatar": avatar, "as": as_ }))?;
            ctx.print(&v, |v| println!("Profile {}", v["entry"].as_str().unwrap_or_default()));
        }
    }
    Ok(())
}

fn register(ctx: &Ctx, what: &str, a: RegisterArgs) -> Result<()> {
    let v = ctx.client()?.post(&format!("/api/{what}"), &json!({ "key": a.key, "text": a.reason, "as": a.as_ }))?;
    ctx.print(&v, |v| println!("{} {}", what, v["entry"].as_str().unwrap_or_default()));
    Ok(())
}
