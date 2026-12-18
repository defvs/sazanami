//! Backups (SPEC §10, Backups): `GET /api/backup`, `GET /api/backup/file`, `POST /api/backup/save`,
//! `POST /api/backup/restore`, `POST /api/backup/prefs`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiError, App, R, blocking};
use crate::backup::{self, ApplyOptions, auto, format};

/// The largest body `POST /api/backup/restore` takes (the sealed backup in hex: 512 MiB of it).
const RESTORE_MAX: usize = 1 << 30;

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/backup", get(status))
        .route("/api/backup/file", get(file))
        .route("/api/backup/save", post(save))
        .route("/api/backup/restore", post(restore).layer(DefaultBodyLimit::max(RESTORE_MAX)))
        .route("/api/backup/prefs", post(prefs))
}

async fn status(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    let system = app.system_backup.clone();
    Ok(Json(blocking(move || auto::status(&node, system.as_ref())).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    /// With the small blobs (default true).
    blobs: Option<bool>,
}

/// The backup file of the node now, as bytes; its name in `Content-Disposition`.
async fn file(State(app): State<Arc<App>>, Query(q): Query<FileQuery>) -> Result<Response, ApiError> {
    let node = app.node.clone();
    let (bytes, b) = blocking(move || backup::make(&node, q.blobs.unwrap_or(true))).await?;
    let name = backup::file_name(b.made);
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    /// The file to write (absolute).
    path: PathBuf,
    /// With the small blobs (default true).
    blobs: Option<bool>,
}

async fn save(State(app): State<Arc<App>>, Json(b): Json<SaveBody>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            if !b.path.is_absolute() {
                anyhow::bail!("{}: give an absolute path", b.path.display());
            }
            let (bytes, made) = backup::make(&node, b.blobs.unwrap_or(true))?;
            backup::write_private(&b.path, &bytes)?;
            Ok(json!({ "path": b.path, "size": bytes.len(), "made": made.made, "blobs_left_out": made.blobs_left_out }))
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreBody {
    /// The backup's sealed contents in hex: the plaintext of its age file, which the client opened with the root key.
    sealed: String,
    /// Set the backup's settings.
    #[serde(default)]
    settings: bool,
    /// Add the backup's library folders that exist here.
    #[serde(default)]
    folders: bool,
}

/// Checks a backup's sealed contents whole, then puts them back ([`backup::apply`]) and starts the groups' nodes.
async fn restore(State(app): State<Arc<App>>, Json(q): Json<RestoreBody>) -> R {
    let node = app.node.clone();
    let applied = blocking(move || {
        let sealed = hex::decode(&q.sealed).map_err(|_| anyhow::anyhow!("sealed: not hex"))?;
        let (b, _) = format::unseal(&sealed, Some(&node.identity)).map_err(|e| anyhow::anyhow!("{e}"))?;
        backup::apply(&node, &b, &ApplyOptions { settings: q.settings, folders: q.folders })
    })
    .await?;
    if let Some(n) = app.net.clone() {
        let (start, settings) = (applied.start.clone(), applied.settings.clone());
        blocking(move || {
            if let Some((old, new)) = &settings {
                n.settings_changed(old, new);
            }
            for id in &start {
                if let Err(e) = n.group_start(id) {
                    tracing::warn!("group {}: starting its node: {e:#}", id.to_hex());
                }
            }
            n.changed();
            Ok(())
        })
        .await?;
    }
    Ok(Json(applied.report))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrefsBody {
    /// The app's system: `android`.
    platform: String,
    /// Its preferences, an object of text, whole numbers, true or false, lists and objects.
    prefs: Value,
}

async fn prefs(State(app): State<Arc<App>>, Json(b): Json<PrefsBody>) -> R {
    let node = app.node.clone();
    blocking(move || backup::set_prefs(&node, &b.platform, &b.prefs)).await?;
    Ok(Json(json!({ "saved": true })))
}
