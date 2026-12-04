//! Settings and the name template's example (SPEC §10, Settings): `GET/POST /api/settings`, `POST /api/name`.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{App, GetRequest, R, blocking};
use crate::net::jobs;

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/settings", get(settings).post(settings_set)).route("/api/name", post(name))
}

async fn settings(State(app): State<Arc<App>>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::settings::view(&node)).await?))
}

async fn settings_set(State(app): State<Arc<App>>, Json(b): Json<Value>) -> R {
    let node = app.node.clone();
    let (old, new) = blocking(move || crate::settings::change(&node, &b)).await?;
    if let Some(n) = app.net.clone() {
        blocking(move || {
            n.settings_changed(&old, &new);
            Ok(())
        })
        .await?;
    }
    let node = app.node.clone();
    Ok(Json(blocking(move || crate::settings::view(&node)).await?))
}

/// `POST /api/name`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameRequest {
    /// The name template (empty: the original layout).
    #[serde(default)]
    template: String,
    /// What would be downloaded, as `get` takes it.
    target: String,
    /// The tracks chosen, as `get` takes them.
    #[serde(default)]
    tracks: Vec<String>,
    /// The record, as `get` takes it.
    record: Option<String>,
    /// A ZIP instead of a folder.
    #[serde(default)]
    zip: bool,
}

async fn name(State(app): State<Arc<App>>, Json(b): Json<NameRequest>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let req = GetRequest {
                target: b.target,
                tracks: b.tracks,
                record: b.record,
                to: None,
                zip: Some(b.zip),
                name: Some(b.template),
                extras: None,
                skip: Vec::new(),
                embed_cover: None,
                layout: None,
                apply_corrections: false,
                replace: false,
            };
            let (job, release) = jobs::prepare(&node, &req)?;
            let record = job.record.parse().map_err(|_| anyhow::anyhow!("bad record ID"))?;
            let tags = jobs::load_tags(&*node.store, &release)?;
            let planned = jobs::options(&node, &job, &record, &release)
                .and_then(|o| Ok(szn_audio::rebuild::plan_files(&release, tags.as_ref(), &o)?));
            Ok(match planned {
                Ok(p) => {
                    let example = if job.zip {
                        Some(p.folder.clone())
                    } else {
                        p.files.iter().find(|f| !f.tracks.is_empty()).map(|f| f.path.clone())
                    };
                    json!({ "example": example, "folder": p.folder, "error": null })
                }
                Err(e) => json!({ "example": null, "folder": null, "error": format!("{e:#}") }),
            })
        })
        .await?,
    ))
}
