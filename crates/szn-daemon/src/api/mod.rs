//! The local HTTP API (SPEC §10, Local API): JSON over HTTP on 127.0.0.1, the routes the `szn` CLI and the web UI
//! use. Errors are `{"error": message}` with a 4xx status.

pub mod auth;

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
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
}

/// What the API asks of the network layer.
pub trait NetApi: Send + Sync {
    /// Network status (peer ID, addresses, peers, announces, serving).
    fn status(&self) -> Value;
    /// Connected peers.
    fn peers(&self) -> Value;
    /// Dials an address.
    fn connect(&self, addr: &str) -> anyhow::Result<Value>;
    /// Syncs feeds with connected peers now.
    fn sync(&self) -> anyhow::Result<Value>;
    /// Looks up records of tracks: connected peers, then mirrors, then TOC providers (SPEC §8 orphan lookups).
    fn lookup(&self, pcm_ids: &[szn_model::PcmId]) -> Value;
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
        .route("/", get(index))
        .route("/login", get(login))
        .route("/api/status", get(status))
        .route("/api/ui/login", post(login_code))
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
        .route("/api/whois", post(whois_route))
        .route("/api/search", get(search))
        .route("/api/show/{id}", get(show_route))
        .route("/api/log/{id}", get(log_route))
        .route("/api/entries", post(submit))
        .route("/api/entries/{id}", get(entry))
        .route("/api/blobs", post(blob_put))
        .route("/api/blobs/{hash}", get(blob_get))
        .route("/api/get", post(get_route))
        .route("/api/downloads", get(downloads))
        .route("/api/downloads/{id}/cancel", post(cancel))
        .route("/api/follows", get(follows))
        .route("/api/follow", post(follow))
        .route("/api/unfollow", post(unfollow))
        .route("/api/follows/order", post(order))
        .route("/api/profile", get(profile).post(profile_set))
        .route("/api/link", get(link))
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
        .layer(axum::middleware::from_fn(json_errors))
        .layer(axum::middleware::from_fn_with_state(app.clone(), auth::check))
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

async fn index(State(app): State<Arc<App>>) -> Html<String> {
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>Sazanami</title><h1>Sazanami</h1><p>Node {}</p>\
         <p>The web interface is not built yet. Use the <code>szn</code> command.</p>",
        app.node.identity_fp()
    ))
}

#[derive(Deserialize)]
struct LoginQuery {
    t: String,
}

async fn login(State(app): State<Arc<App>>, Query(q): Query<LoginQuery>) -> Response {
    match app.auth.login(&q.t) {
        Some(s) => (
            [(header::SET_COOKIE, format!("{}={s}; HttpOnly; SameSite=Strict; Path=/", auth::COOKIE))],
            Redirect::to("/"),
        )
            .into_response(),
        None => (StatusCode::FORBIDDEN, "This login link was used already or has expired. Run szn ui for a new one.")
            .into_response(),
    }
}

async fn login_code(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    let code = app.auth.new_code()?;
    let addr = app.addr.get().copied().ok_or_else(|| anyhow::anyhow!("not listening"))?;
    let host = if addr.ip().is_unspecified() || addr.ip().is_loopback() {
        format!("127.0.0.1:{}", addr.port())
    } else {
        addr.to_string()
    };
    Ok(Json(json!({ "url": format!("http://{host}/login?t={code}") })))
}

async fn shutdown(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    app.stop.notify_one();
    Ok(Json(json!({ "stopping": true })))
}

async fn status(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    let mut v = blocking(move || {
        let (blobs, blob_bytes) = node.store.stored_blobs()?;
        let (cache_entries, cache_bytes) = node.store.cache_usage()?;
        let roots = node.store.roots()?;
        let over: Vec<Value> = node
            .store
            .replicated()?
            .iter()
            .filter(|q| q.full())
            .map(|q| json!({ "key": crate::views::root_text(&q.author), "entries": q.entries, "blob_bytes": q.blob_bytes }))
            .collect();
        Ok(json!({
            "identity": node.identity_text(),
            "fp": node.identity_fp(),
            "name": show::name_of(&node, &node.identity),
            "device": node.device_of(&node.identity).map(|d| crate::views::device_text(&d)),
            "identities": node.locals().len(),
            "data_dir": node.paths.data,
            "download_dir": node.config.download_dir(&node.paths.data),
            "mirror": node.store.mirror()?,
            "library_folders": roots.len(),
            "own_entries": node.store.entries_of(&node.identity, None)?.len(),
            "stored_blobs": blobs, "stored_blob_bytes": blob_bytes,
            "cache_entries": cache_entries, "cache_bytes": cache_bytes,
            "over_quota": over,
        }))
    })
    .await?;
    v["api"] = json!(app.addr.get());
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    if let Some(n) = app.net.clone() {
        v["net"] = blocking(move || Ok(n.status())).await?;
    }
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
    #[serde(default = "yes")]
    shared: bool,
    #[serde(default = "yes")]
    scan: bool,
}

fn yes() -> bool {
    true
}

async fn library_add(State(app): State<Arc<App>>, Json(b): Json<LibraryAdd>) -> R {
    let node = app.node.clone();
    let v = blocking(move || crate::librarian::add(&node, &b.path, b.shared, b.scan)).await?;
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

async fn library_scan(State(app): State<Arc<App>>, Json(b): Json<PathBody>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::librarian::scan(&node, b.path.as_deref())).await?))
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

async fn import_sign(State(app): State<Arc<App>>, Path(id): Path<u64>, Json(b): Json<AsBody>) -> R {
    let node = app.node.clone();
    let v = blocking(move || imports::Imports::sign(&node, id, b.as_.as_deref())).await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(v))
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
    let mime = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else {
        "application/octet-stream"
    };
    Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response())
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

async fn follows(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || actions::following(&node)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBody {
    key: String,
    text: Option<String>,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

async fn follow(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    let node = app.node.clone();
    let k = blocking(move || actions::follow(&node, &b.key)).await?;
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(json!({ "following": crate::views::root_text(&k) })))
}

async fn unfollow(State(app): State<Arc<App>>, Json(b): Json<KeyBody>) -> R {
    let node = app.node.clone();
    let k = blocking(move || actions::unfollow(&node, &b.key)).await?;
    Ok(Json(json!({ "unfollowed": crate::views::root_text(&k) })))
}

#[derive(Deserialize)]
struct KeysBody {
    keys: Vec<String>,
}

async fn order(State(app): State<Arc<App>>, Json(b): Json<KeysBody>) -> R {
    let node = app.node.clone();
    blocking(move || actions::order(&node, &b.keys)).await?;
    follows(State(app)).await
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
    if let Some(n) = &app.net {
        n.changed();
    }
    Ok(Json(json!({ "entry": id.to_hex() })))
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
    let id = blocking(move || actions::note(&node, &b)).await?;
    published(&app, id)
}

#[derive(Deserialize)]
struct EntryBody {
    entry: String,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

async fn retract(State(app): State<Arc<App>>, Json(b): Json<EntryBody>) -> R {
    let node = app.node.clone();
    let id = blocking(move || actions::retract(&node, &b.entry, b.as_.as_deref())).await?;
    published(&app, id)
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
