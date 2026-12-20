//! Downloads in detail, pausing and resuming them, uploads, transfer rates and track previews (SPEC §10, Downloads,
//! Uploads, Playing): the routes, and what they ask of the network layer ([`NetTransfers`]).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{PcmId, TrackShape};
use szn_net::dstore::DownloadStore;

use super::{App, R, blocking, net};
use crate::config::Config;

/// What the transfer routes ask of the network layer (part of [`super::NetApi`]).
pub trait NetTransfers {
    /// One download job with its peers, files and pieces (`GET /api/downloads/{id}`).
    fn job(&self, id: &str) -> anyhow::Result<Value>;
    /// Pauses a running download.
    fn pause(&self, id: &str) -> anyhow::Result<Value>;
    /// Resumes a paused download.
    fn resume(&self, id: &str) -> anyhow::Result<Value>;
    /// Drops the finished jobs: `{cleared}`.
    fn clear(&self) -> anyhow::Result<Value>;
    /// What peers fetch from this node (`GET /api/uploads`).
    fn uploads(&self) -> Value;
    /// `down_rate`, `up_rate` and `jobs` counts for `GET /api/status`.
    fn rates(&self) -> Value;
    /// Settings changed (`POST /api/settings`): the network uses those it can at once.
    fn settings_changed(&self, old: &Config, new: &Config);
    /// Starts a preview (`POST /api/preview`).
    fn preview(&self, req: PreviewRequest) -> anyhow::Result<Value>;
    /// Removes every preview.
    fn preview_stop(&self) -> Value;
    /// A track not held in the library that a preview or a download fetches, marking a preview of it read.
    fn arriving(&self, pcm: &PcmId) -> Option<Arriving>;
}

/// A track a preview or a download fetches.
pub struct Arriving {
    /// The download store its pieces go to.
    pub store: Arc<DownloadStore>,
    /// Its shape, once a download of it has started.
    pub shape: Option<TrackShape>,
    /// Why its preview, or every download fetching it, failed.
    pub failed: Option<String>,
}

/// `POST /api/preview`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    /// The tracks, in the order they are fetched.
    pub pcm_ids: Vec<String>,
    /// The record they are listened from (its version is looked up for peers; default: a record holding them).
    pub record: Option<String>,
    /// Remove the previews already there first.
    #[serde(default)]
    pub replace: bool,
}

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/downloads/{id}", get(job))
        .route("/api/downloads/{id}/pause", post(pause))
        .route("/api/downloads/{id}/resume", post(resume))
        .route("/api/downloads/clear", post(clear))
        .route("/api/uploads", get(uploads))
        .route("/api/preview", post(preview))
        .route("/api/preview/stop", post(preview_stop))
}

async fn job(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.job(&id)).await?))
}

async fn pause(State(app): State<Arc<App>>, Path(id): Path<String>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.pause(&id)).await?))
}

async fn resume(State(app): State<Arc<App>>, Path(id): Path<String>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.resume(&id)).await?))
}

async fn clear(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.clear()).await?))
}

async fn uploads(State(app): State<Arc<App>>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || Ok(n.uploads())).await?))
}

async fn preview(State(app): State<Arc<App>>, Json(b): Json<PreviewRequest>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.preview(b)).await?))
}

async fn preview_stop(State(app): State<Arc<App>>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || Ok(n.preview_stop())).await?))
}

/// Adds `down_rate`, `up_rate` and `jobs` to the answer of `GET /api/status` (zeros without a network).
pub async fn add_rates(app: &App, v: &mut Value) -> Result<(), super::ApiError> {
    let r = match app.net.clone() {
        Some(n) => blocking(move || Ok(n.rates())).await?,
        None => json!({
            "down_rate": 0, "up_rate": 0,
            "jobs": { "running": 0, "paused": 0, "done": 0, "failed": 0, "cancelled": 0, "uploading": 0 },
        }),
    };
    for k in ["down_rate", "up_rate", "jobs"] {
        v[k] = r[k].clone();
    }
    Ok(())
}
