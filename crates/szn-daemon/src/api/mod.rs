//! The local HTTP API (SPEC §10, Local API): JSON over HTTP on 127.0.0.1, the routes the `szn` CLI and the app
//! use. Errors are `{"error": message}` with a 4xx status.

pub mod auth;
mod backup;
mod groups;
mod headers;
mod library;
pub mod network;
pub mod play;
pub mod prefs;
mod review;
pub mod transfers;

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{BlobStore, SignedEntry};

use crate::state::Node;
use crate::{actions, imports, resolve, show, whois};

/// What the routes share.
pub struct App {
    /// The node.
    pub node: Arc<Node>,
    /// Access checks.
    pub auth: auth::Auth,
    /// The API's address, once bound.
    pub addr: std::sync::OnceLock<std::net::SocketAddr>,
    /// Network-dependent operations (absent in tests without a network).
    pub net: Option<Arc<dyn NetApi>>,
    /// Asks the daemon to stop.
    pub stop: tokio::sync::Notify,
    /// The backup copy kept for the system's own backup (the Android app).
    pub system_backup: Option<crate::backup::auto::System>,
}

/// What the API asks of the network layer.
pub trait NetApi: Send + Sync + transfers::NetTransfers + network::NetNetwork {
    /// Network status (peer ID, addresses, peers, announces, serving).
    fn status(&self) -> Value;
    /// The followed or replicated authors whose feed holders answer only through a relay (SPEC §8).
    fn relay_only(&self) -> std::collections::HashSet<szn_model::PublicKey>;
    /// Connected peers.
    fn peers(&self) -> Value;
    /// Dials an address.
    fn connect(&self, addr: &str) -> anyhow::Result<Value>;
    /// Syncs feeds with connected peers now.
    fn sync(&self) -> anyhow::Result<Value>;
    /// Looks up records of tracks: connected peers, then mirrors, then TOC providers (SPEC §8 orphan lookups).
    fn lookup(&self, pcm_ids: &[szn_model::PcmId]) -> Value;
    /// Fetches release files (covers, scans) from connected peers into the node's store, waiting at most `wait`.
    fn fetch(&self, release: &szn_model::Release, blobs: Vec<(szn_model::BlobHash, u64)>, wait: std::time::Duration);
    /// Starts a download.
    fn get(&self, req: GetRequest) -> anyhow::Result<Value>;
    /// Downloads with progress.
    fn downloads(&self) -> Value;
    /// Cancels a download.
    fn cancel(&self, id: &str) -> anyhow::Result<Value>;
    /// Mirror mode changed.
    fn mirror_changed(&self, on: bool);
    /// An entry was published or followed keys changed: announce and sync soon.
    fn changed(&self);
    /// Starts the node of a private group the node founded or joins (or wakes it).
    fn group_start(&self, id: &szn_model::GroupId) -> anyhow::Result<()>;
    /// Stops a group's node (the node left the group).
    fn group_stop(&self, id: &szn_model::GroupId);
    /// An entry was signed for a group: its node syncs soon.
    fn group_changed(&self, id: &szn_model::GroupId);
    /// A group node's addresses and connections, when it runs.
    fn group_view(&self, id: &szn_model::GroupId) -> Option<crate::private_groups::GroupNetView>;
    /// A round of a group's node now: admissions and feed sync.
    fn group_sync(&self, id: &szn_model::GroupId) -> anyhow::Result<Value>;
    /// Stops the network (the daemon is stopping).
    fn shutdown(&self);
}

/// `szn get`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetRequest {
    /// A version, a release entry or a track.
    pub target: String,
    /// More tracks to download: track IDs, or numbers (`N` on disc 1, `D.N`). With none and a version or release
    /// target, every track.
    #[serde(default)]
    pub tracks: Vec<String>,
    /// The record to rebuild from (default: the top-ranked one).
    pub record: Option<String>,
    /// Output folder (default: the download dir).
    pub to: Option<std::path::PathBuf>,
    /// Write the release as one ZIP, as published (default: a folder).
    pub zip: Option<bool>,
    /// The name template (default: the `download_name` setting; empty: the original layout).
    pub name: Option<String>,
    /// Which extras: `auto`, `none`, `all` or kinds (default: the `download_extras` setting).
    pub extras: Option<String>,
    /// Extras to leave out, by release path.
    #[serde(default)]
    pub skip: Vec<String>,
    /// Embed the release's cover in tracks without one (default: the `download_embed_cover` setting).
    pub embed_cover: Option<bool>,
    /// `tracks` (default) or `image`.
    pub layout: Option<String>,
    /// Apply followed keys' metadata corrections.
    #[serde(default)]
    pub apply_corrections: bool,
    /// Replace files that exist with other bytes.
    #[serde(default)]
    pub replace: bool,
}

/// An API error: a status and a message.
pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}

type R = Result<Json<Value>, ApiError>;

/// Runs blocking work (store, decoding) off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("task failed: {e}")))?
        .map_err(ApiError::from)
}

fn net(app: &App) -> Result<Arc<dyn NetApi>, ApiError> {
    app.net.clone().ok_or_else(|| ApiError(StatusCode::SERVICE_UNAVAILABLE, "the network is not running".into()))
}

/// The router with every route and the access checks.
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/shutdown", post(shutdown))
        .route("/api/peers", get(peers))
        .route("/api/peers/connect", post(connect))
        .route("/api/sync", post(sync))
        .route("/api/library", get(library))
        .route("/api/library/add", post(library_add))
        .route("/api/library/remove", post(library_remove))
        .route("/api/library/scan", post(library_scan))
        .route("/api/import", get(import_list).post(import_start))
        .route("/api/import/candidates", get(import_candidates))
        .route("/api/import/{id}", get(import_view))
        .route("/api/import/{id}/edit", post(import_edit))
        .route("/api/import/{id}/sign", post(import_sign))
        .route("/api/import/{id}/discard", post(import_discard))
        .route("/api/import/{id}/tags", get(review::tags).post(review::set_tags))
        .route("/api/whois", post(whois_route))
        .route("/api/search", get(search))
        .route("/api/show/{id}", get(show_route))
        .route("/api/log/{id}", get(log_route))
        .route("/api/entries", post(submit))
        .route("/api/entries/{id}", get(entry))
        .route("/api/blobs", post(blob_put))
        .route("/api/blobs/{hash}", get(blob_get))
        .route("/api/image/{hash}", get(image_get))
        .route("/api/text/{hash}", get(text_get))
        .route("/api/releases", get(releases))
        // Library browsing.
        .route("/api/browse", get(library::browse))
        .route("/api/release/{id}", get(library::release))
        .route("/api/artist", get(library::artist))
        .route("/api/files/fetch", post(files_fetch))
        .route("/api/lookup", post(lookup))
        .route("/api/get", post(get_route))
        .route("/api/downloads", get(downloads))
        .route("/api/downloads/{id}/cancel", post(cancel))
        .route("/api/follows", get(follows))
        .route("/api/follow", post(follow))
        .route("/api/limit", post(limit))
        .route("/api/unfollow", post(unfollow))
        .route("/api/follows/order", post(order))
        .route("/api/profile", get(profile).post(profile_set))
        .route("/api/link", get(link))
        .route("/api/key/{key}", get(key_info))
        .route("/api/trust", post(trust))
        .route("/api/untrust", post(untrust))
        .route("/api/block", post(block))
        .route("/api/unblock", post(unblock))
        .route("/api/note", post(note))
        .route("/api/retract", post(retract))
        .route("/api/mirror", post(mirror))
        .route("/api/devices", get(devices))
        .route("/api/identities", get(identities).post(identity_add))
        .route("/api/devices/{key}/entries", get(device_entries))
        .merge(groups::routes())
        .merge(backup::routes())
        .merge(prefs::routes())
        .merge(transfers::routes())
        .merge(play::routes())
        .merge(network::routes())
        .layer(axum::middleware::from_fn(json_errors))
        .layer(axum::middleware::from_fn_with_state(app.clone(), auth::check))
        .layer(axum::middleware::from_fn(headers::headers))
        .with_state(app)
}

/// Answers every refusal under `/api/` as `{"error": …}`, as the routes' own errors are: axum's (a body that is not
/// what the route takes, a bad ID in the path, an unknown route) come as plain text. A body that does not fit the
/// route is a 400, as other bad requests are.
async fn json_errors(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let api = req.uri().path().starts_with("/api/");
    let res = next.run(req).await;
    let status = res.status();
    let json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !api || json || !(status.is_client_error() || status.is_server_error()) {
        return res;
    }
    let (parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024).await.unwrap_or_default();
    let mut msg = String::from_utf8_lossy(&bytes).trim().to_owned();
    if msg.is_empty() {
        msg = match status {
            StatusCode::NOT_FOUND => "no such route".to_owned(),
            StatusCode::METHOD_NOT_ALLOWED => "this route does not take this method".to_owned(),
            s => s.canonical_reason().unwrap_or("refused").to_lowercase(),
        };
    }
    let status = if status == StatusCode::UNPROCESSABLE_ENTITY { StatusCode::BAD_REQUEST } else { status };
    let mut out = (status, Json(json!({ "error": msg }))).into_response();
    for (k, v) in &parts.headers {
        if k != header::CONTENT_TYPE && k != header::CONTENT_LENGTH {
            out.headers_mut().append(k.clone(), v.clone());
        }
    }
    out
}

async fn shutdown(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    app.stop.notify_one();
    Ok(Json(json!({ "stopping": true })))
}

async fn status(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    let net = app.net.clone();
    let mut v = blocking(move || {
        let groups: Vec<Value> = groups::summaries(&node, &net)?
            .into_iter()
            .map(|g| json!({ "id": g["id"], "name": g["name"], "role": g["role"], "state": g["state"], "online": g["online"] }))
            .collect();
        let (blobs, blob_bytes) = node.store.stored_blobs()?;
        let (cache_entries, cache_bytes) = node.store.cache_usage()?;
        let roots = node.store.roots()?;
        let warnings = actions::quota_warnings(&node, &node.store.replicated()?)?;
        Ok(json!({
            "identity": node.identity_text(),
            "fp": node.identity_fp(),
            "name": show::name_of(&node, &node.identity),
            "device": node.device_of(&node.identity).map(|d| crate::views::device_text(&d)),
            "identities": node.locals().len(),
            "data_dir": node.paths.data,
            "download_dir": node.download_dir(),
            "download_name": node.settings().download_name,
            "download_extras": node.settings().download_extras,
            "download_embed_cover": node.settings().download_embed_cover,
            "mirror": node.store.mirror()?,
            "library_folders": roots.len(),
            "own_entries": node.store.entries_of(&node.identity, None)?.len(),
            "stored_blobs": blobs, "stored_blob_bytes": blob_bytes,
            "cache_entries": cache_entries, "cache_bytes": cache_bytes,
            "quota_warnings": warnings,
            "catalog": crate::catalog::version(&node)?,
            "groups": groups,
        }))
    })
    .await?;
    v["api"] = json!(app.addr.get());
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    if let Some(n) = app.net.clone() {
        v["net"] = blocking(move || Ok(n.status())).await?;
    }
    transfers::add_rates(&app, &mut v).await?;
    Ok(Json(v))
}

async fn peers(State(app): State<Arc<App>>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || Ok(n.peers())).await?))
}

#[derive(Deserialize)]
struct AddrBody {
    addr: String,
}

async fn connect(State(app): State<Arc<App>>, Json(b): Json<AddrBody>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.connect(&b.addr)).await?))
}

async fn sync(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.sync()).await?))
}

async fn library(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::librarian::status(&node)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryAdd {
    path: std::path::PathBuf,
    /// Shared publicly; absent: a library folder stays as it is, a new one is shared unless `groups` is given.
    shared: Option<bool>,
    #[serde(default = "yes")]
    scan: bool,
    /// The groups to share the folder with (IDs, prefixes or names; `[]`: none); left as they are when absent.
    groups: Option<Vec<String>>,
}

fn yes() -> bool {
    true
}

async fn library_add(State(app): State<Arc<App>>, Json(b): Json<LibraryAdd>) -> R {
    let node = app.node.clone();
    let v = blocking(move || {
        let groups = match &b.groups {
            Some(texts) => Some(
                texts
                    .iter()
                    .map(|t| crate::private_groups::resolve(&node, t).map(|g| g.id))
                    .collect::<anyhow::Result<Vec<_>>>()?,
            ),
            None => None,
        };
        let v = crate::librarian::add_to(&node, &b.path, b.shared, groups.as_deref(), b.scan)?;
        // The download folder's sharing is a setting too (SPEC §10), kept for the next start.
        if let (Some(path), Some(shared)) = (v["path"].as_str(), v["shared"].as_bool()) {
            crate::settings::download_dir_shared_set(&node, std::path::Path::new(path), shared)?;
        }
        anyhow::Ok(v)
    })
    .await?;
    // A folder whose sharing changed has its files indexed already: announce them (or stop) soon.
    if v["added"] == false
        && v["changed"] == true
        && let Some(n) = &app.net
    {
        n.changed();
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathBody {
    path: Option<std::path::PathBuf>,
}

async fn library_remove(State(app): State<Arc<App>>, Json(b): Json<PathBody>) -> R {
    let node = app.node.clone();
    let path = b.path.ok_or_else(|| anyhow::anyhow!("which folder?"))?;
    Ok(Json(blocking(move || crate::librarian::remove(&node, &path)).await?))
}

/// `POST /api/library/scan`.
#[derive(Debug, Default, Deserialize)]
struct ScanBody {
    path: Option<std::path::PathBuf>,
    /// Folders that held no folder and kept their modification time are not listed again (SPEC §10, User folders).
    #[serde(default)]
    quick: bool,
}

async fn library_scan(State(app): State<Arc<App>>, Json(b): Json<ScanBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::librarian::scan(&node, b.path.as_deref(), b.quick)).await?))
}

async fn import_list(State(app): State<Arc<App>>) -> R {
    Ok(Json(app.node.imports.list()))
}

async fn import_start(State(app): State<Arc<App>>, Json(b): Json<imports::ImportRequest>) -> R {
    let node = app.node.clone();
    let id = blocking(move || imports::Imports::start(&node, b)).await?;
    Ok(Json(json!({ "id": id })))
}

async fn import_candidates(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::librarian::candidates(&node)).await?))
}

async fn import_view(State(app): State<Arc<App>>, Path(id): Path<u64>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || node.imports.view(&node, id)).await?))
}

async fn import_edit(State(app): State<Arc<App>>, Path(id): Path<u64>, Json(e): Json<imports::Edit>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || node.imports.edit(&node, id, &e)).await?))
}

/// The identity a request acts as (`--as`); the main one when absent.
#[derive(Debug, Default, Deserialize)]
struct AsBody {
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

/// `POST /api/import/{id}/sign`.
#[derive(Debug, Default, Deserialize)]
struct SignBody {
    #[serde(default, rename = "as")]
    as_: Option<String>,
    /// The private group to sign the record for (SPEC §13).
    #[serde(default)]
    group: Option<String>,
}

async fn import_sign(State(app): State<Arc<App>>, Path(id): Path<u64>, Json(b): Json<SignBody>) -> R {
    let node = app.node.clone();
    let v = blocking(move || imports::Imports::sign(&node, id, b.as_.as_deref(), b.group.as_deref())).await?;
    changed_in(&app, v["group"]["id"].as_str());
    Ok(Json(v))
}

/// Tells the network a new entry was signed: the group's node for a group entry (its members sync it), else the
/// public node.
fn changed_in(app: &App, group: Option<&str>) {
    let Some(n) = &app.net else { return };
    match group.and_then(|g| g.parse::<szn_model::GroupId>().ok()) {
        Some(g) => n.group_changed(&g),
        None => n.changed(),
    }
}

async fn import_discard(State(app): State<Arc<App>>, Path(id): Path<u64>, Json(_): Json<Value>) -> R {
    app.node.imports.discard(id)?;
    Ok(Json(json!({ "discarded": id })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WhoisBody {
    path: std::path::PathBuf,
    member: Option<String>,
    #[serde(default = "yes")]
    lookup: bool,
}

async fn whois_route(State(app): State<Arc<App>>, Json(b): Json<WhoisBody>) -> R {
    let node = app.node.clone();
    let n = if b.lookup { app.net.clone() } else { None };
    Ok(Json(
        blocking(move || {
            let file = whois::file_ref(&b.path, b.member.as_deref())?;
            let lookup = |p: &[szn_model::PcmId]| match &n {
                Some(n) => n.lookup(p),
                None => Value::Null,
            };
            whois::whois(&node, &file, &lookup)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
}

async fn search(State(app): State<Arc<App>>, Query(q): Query<SearchQuery>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::search(&node, &q.q, q.limit.unwrap_or(50))).await?))
}

async fn show_route(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || show::show(&node, &id)).await?))
}

#[derive(Deserialize)]
struct DiscQuery {
    disc: Option<u32>,
}

async fn log_route(State(app): State<Arc<App>>, Path(id): Path<String>, Query(q): Query<DiscQuery>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let record = show::record_for(&node, &id)?;
            whois::log(&node, &record, q.disc)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
struct WireBody {
    wire: String,
}

async fn submit(State(app): State<Arc<App>>, Json(b): Json<WireBody>) -> R {
    let node = app.node.clone();
    let v = blocking(move || {
        let bytes = hex::decode(b.wire.trim()).map_err(|_| anyhow::anyhow!("wire is not hex"))?;
        let e = SignedEntry::from_wire(&bytes).map_err(|e| anyhow::anyhow!("not an entry: {e:?}"))?;
        let (id, out) = node.submit(&e)?;
        Ok(json!({ "id": id.to_hex(), "outcome": format!("{out:?}") }))
    })
    .await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(v))
}

async fn entry(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::entry(&node, &id)).await?))
}

#[derive(Deserialize)]
struct HexBody {
    hex: String,
}

async fn blob_put(State(app): State<Arc<App>>, Json(b): Json<HexBody>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let bytes = hex::decode(b.hex.trim()).map_err(|_| anyhow::anyhow!("not hex"))?;
            Ok(json!({ "hash": node.store.put(&bytes)?.to_hex() }))
        })
        .await?,
    ))
}

async fn blob_get(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Result<Response, ApiError> {
    let node = app.node.clone();
    let bytes = blocking(move || {
        let h = match resolve::resolve(&node, &format!("blob:{hash}"))? {
            szn_store::Resolved::Blob(h) => h,
            _ => anyhow::bail!("not a blob"),
        };
        node.blobs.get(&h)?.ok_or_else(|| anyhow::anyhow!("blob not held"))
    })
    .await?;
    Ok(match headers::image_type(&bytes) {
        Some(mime) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        None => {
            ([(header::CONTENT_TYPE, "application/octet-stream"), (header::CONTENT_DISPOSITION, "attachment")], bytes)
                .into_response()
        }
    })
}

fn blob_hash(node: &Node, text: &str) -> anyhow::Result<szn_model::BlobHash> {
    match resolve::resolve(node, &format!("blob:{text}"))? {
        szn_store::Resolved::Blob(h) => Ok(h),
        _ => anyhow::bail!("not a blob"),
    }
}

/// A release picture for the page: a JPEG or PNG the node holds (stored, or in a library folder, shared or not),
/// with its type; anything else is refused (415), SVG included.
async fn image_get(State(app): State<Arc<App>>, Path(hash): Path<String>) -> Result<Response, ApiError> {
    let node = app.node.clone();
    let bytes = blocking(move || {
        let h = blob_hash(&node, &hash)?;
        Ok(node.blobs.local_get(&h)?)
    })
    .await?
    .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "not held".into()))?;
    let mime = headers::image_type(&bytes)
        .ok_or_else(|| ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, "not a JPEG or PNG".into()))?;
    Ok(([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=31536000, immutable")], bytes)
        .into_response())
}

/// Text files the page shows (cues, playlists, notes files): decoded as imports decode them, at most 2 MiB.
async fn text_get(State(app): State<Arc<App>>, Path(hash): Path<String>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let h = blob_hash(&node, &hash)?;
            let size = node.blobs.local_size(&h)?.ok_or_else(|| anyhow::anyhow!("not held"))?;
            if size > TEXT_MAX {
                anyhow::bail!("{size} bytes: too large to show");
            }
            let bytes = node.blobs.local_get(&h)?.ok_or_else(|| anyhow::anyhow!("not held"))?;
            let d = szn_rip::text::decode_prefer_sjis(&bytes);
            Ok(json!({ "text": d.text, "size": size, "lossy": d.lossy }))
        })
        .await?,
    ))
}

/// The largest text file `GET /api/text` shows.
const TEXT_MAX: u64 = 2 << 20;

async fn releases(State(app): State<Arc<App>>, Query(q): Query<crate::browse::ReleasesQuery>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::browse::releases(&node, &q)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchBody {
    record: String,
    /// Release paths; default: the covers and scans.
    #[serde(default)]
    paths: Vec<String>,
}

/// How long `POST /api/files/fetch` waits for the files.
const FETCH_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Fetches release files the node does not hold (covers and scans, or the paths given) from connected peers, waiting
/// up to 30 s; answers which are held then.
async fn files_fetch(State(app): State<Arc<App>>, Json(b): Json<FetchBody>) -> R {
    let n = net(&app)?;
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let id = show::record_for(&node, &b.record)?;
            let (_, _, r) =
                show::release(&node, &id)?.ok_or_else(|| anyhow::anyhow!("{} is not a release", b.record))?;
            let wanted = |f: &&szn_model::ReleaseFile| match &f.path {
                Some(p) if !b.paths.is_empty() => b.paths.contains(p),
                Some(_) => matches!(f.role, szn_model::FileRole::Cover | szn_model::FileRole::Scan),
                None => false,
            };
            let missing: Vec<_> = r
                .files
                .iter()
                .filter(wanted)
                .filter(|f| !crate::browse::held(&node, &f.blob))
                .map(|f| (f.blob, f.size))
                .collect();
            if !missing.is_empty() {
                n.fetch(&r, missing, FETCH_WAIT);
            }
            let files: Vec<Value> = r
                .files
                .iter()
                .filter(wanted)
                .map(
                    |f| json!({ "path": f.path, "blob": f.blob.to_hex(), "held": crate::browse::held(&node, &f.blob) }),
                )
                .collect();
            Ok(json!({ "files": files }))
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookupBody {
    pcm_ids: Vec<String>,
}

/// An orphan lookup (SPEC §8) of tracks, then the visible records holding any of them.
async fn lookup(State(app): State<Arc<App>>, Json(b): Json<LookupBody>) -> R {
    let n = net(&app)?;
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let ids = b
                .pcm_ids
                .iter()
                .map(|p| {
                    let a: [u8; 32] = hex::decode(p).ok().and_then(|v| v.try_into().ok()).ok_or_else(|| {
                        anyhow::anyhow!("{p}: a track ID is 64 hex characters")
                    })?;
                    Ok(szn_model::PcmId(a))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let looked = n.lookup(&ids);
            let t = node.store.trust_sets()?;
            let mut seen = std::collections::HashSet::new();
            let mut records = Vec::new();
            for p in &ids {
                for id in node.store.records_with_track(p)? {
                    if !seen.insert(id) || !node.store.is_visible(&id)? {
                        continue;
                    }
                    let Some((a, _, r)) = show::release(&node, &id)? else { continue };
                    if t.class(&a) == szn_store::AuthorClass::Blocked {
                        continue;
                    }
                    records.push(json!({
                        "entry": id.to_hex(), "version": szn_model::version_id(&r).to_hex(), "title": r.title,
                        "artist": r.artist, "author": show::author(&node, &a, &t), "thumb": crate::browse::thumb(&node, &r),
                    }));
                }
            }
            Ok(json!({ "lookup": looked, "records": records }))
        })
        .await?,
    ))
}

async fn get_route(State(app): State<Arc<App>>, Json(b): Json<GetRequest>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.get(b)).await?))
}

async fn downloads(State(app): State<Arc<App>>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || Ok(n.downloads())).await?))
}

async fn cancel(State(app): State<Arc<App>>, Path(id): Path<String>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.cancel(&id)).await?))
}

async fn follows(State(app): State<Arc<App>>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    let relay_only = app.net.as_ref().map(|n| n.relay_only()).unwrap_or_default();
    Ok(Json(blocking(move || actions::following(&node, q.as_.as_deref(), &relay_only)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBody {
    key: String,
    text: Option<String>,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitBody {
    key: String,
    /// Bytes, a size text, `double` or `default`.
    limit: Option<Value>,
}

async fn follow(State(app): State<Arc<App>>, Json(b): Json<LimitBody>) -> R {
    let node = app.node.clone();
    let k = blocking(move || actions::follow(&node, &b.key, b.limit.as_ref())).await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(json!({ "following": crate::views::root_text(&k) })))
}

async fn limit(State(app): State<Arc<App>>, Json(b): Json<LimitBody>) -> R {
    let node = app.node.clone();
    let Some(l) = b.limit else { return Err(ApiError(StatusCode::BAD_REQUEST, "no limit given".into())) };
    let v = blocking(move || actions::set_limit(&node, &b.key, &l)).await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(v))
}

async fn unfollow(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    let node = app.node.clone();
    let k = blocking(move || actions::unfollow(&node, &b.key)).await?;
    if let Some(n) = &app.net {
        // The next round's authors.
        n.changed();
    }
    Ok(Json(json!({ "unfollowed": crate::views::root_text(&k) })))
}

#[derive(Deserialize)]
struct KeysBody {
    keys: Vec<String>,
}

async fn order(State(app): State<Arc<App>>, Json(b): Json<KeysBody>) -> R {
    let node = app.node.clone();
    blocking(move || actions::order(&node, &b.keys)).await?;
    follows(State(app), Query(AsBody::default())).await
}

async fn profile(State(app): State<Arc<App>>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let identity = node.resolve_as(q.as_.as_deref())?;
            Ok(match node.store.profile(&identity)? {
                Some((id, p)) => json!({ "entry": id.to_hex(), "name": p.name, "about": p.about,
                                         "avatar": p.avatar.map(|a| a.to_hex()) }),
                None => Value::Null,
            })
        })
        .await?,
    ))
}

async fn profile_set(State(app): State<Arc<App>>, Json(b): Json<actions::ProfileRequest>) -> R {
    let node = app.node.clone();
    let id = blocking(move || actions::set_profile(&node, &b)).await?;
    published(&app, id)
}

fn published(app: &App, id: szn_model::EntryId) -> R {
    published_in(app, id, None)
}

/// [`published`] for an entry that may be of a private group: `group` in the answer is `{id, name}`, or null.
fn published_in(app: &App, id: szn_model::EntryId, group: Option<szn_model::GroupId>) -> R {
    changed_in(app, group.map(|g| g.to_hex()).as_deref());
    Ok(Json(json!({ "entry": id.to_hex(), "group": crate::private_groups::group_ref(&app.node, group.as_ref()) })))
}

async fn key_info(State(app): State<Arc<App>>, Path(key): Path<String>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::key_info(&node, &key, q.as_.as_deref())).await?))
}

async fn link(State(app): State<Arc<App>>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::link(&node, q.as_.as_deref())).await?))
}

async fn register(app: Arc<App>, what: &'static str, b: KeyBody) -> R {
    let node = app.node.clone();
    let id = blocking(move || actions::register(&node, what, &b.key, b.text, b.as_.as_deref())).await?;
    published(&app, id)
}

async fn trust(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    register(app, "trust", b).await
}

async fn untrust(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    register(app, "untrust", b).await
}

async fn block(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    register(app, "block", b).await
}

async fn unblock(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    register(app, "unblock", b).await
}

async fn note(State(app): State<Arc<App>>, Json(b): Json<actions::NoteRequest>) -> R {
    let node = app.node.clone();
    let (id, group) = blocking(move || actions::note(&node, &b)).await?;
    published_in(&app, id, group)
}

#[derive(Deserialize)]
struct EntryBody {
    entry: String,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

async fn retract(State(app): State<Arc<App>>, Json(b): Json<EntryBody>) -> R {
    let node = app.node.clone();
    let (id, group) = blocking(move || actions::retract(&node, &b.entry, b.as_.as_deref())).await?;
    published_in(&app, id, group)
}

#[derive(Deserialize)]
struct OnBody {
    on: bool,
}

async fn mirror(State(app): State<Arc<App>>, Json(b): Json<OnBody>) -> R {
    let node = app.node.clone();
    let on = b.on;
    blocking(move || Ok(node.store.set_mirror(on)?)).await?;
    if let Some(n) = &app.net {
        n.mirror_changed(on);
    }
    Ok(Json(json!({ "mirror": on })))
}

async fn devices(State(app): State<Arc<App>>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::devices(&node, q.as_.as_deref())).await?))
}

async fn device_entries(State(app): State<Arc<App>>, Path(key): Path<String>, Query(q): Query<AsBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::device_entries(&node, &key, q.as_.as_deref())).await?))
}

async fn identities(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::identities(&node)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityAdd {
    key: String,
}

async fn identity_add(State(app): State<Arc<App>>, Json(b): Json<IdentityAdd>) -> R {
    let node = app.node.clone();
    let v = blocking(move || actions::add_identity(&node, &b.key)).await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(v))
}
