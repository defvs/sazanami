//! Private groups (SPEC §13, Local API): `/api/groups…`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::GroupId;

use super::{App, NetApi, R, blocking, net};
use crate::private_groups as pg;
use crate::state::Node;

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/groups", get(list).post(create))
        .route("/api/groups/join", post(join))
        .route("/api/groups/{id}", get(show))
        .route("/api/groups/{id}/invite", post(invite))
        .route("/api/groups/{id}/invites/{invite}/cancel", post(cancel))
        .route("/api/groups/{id}/remove", post(remove))
        .route("/api/groups/{id}/leave", post(leave))
        .route("/api/groups/{id}/folder", post(folder))
        .route("/api/groups/{id}/sync", post(sync))
}

fn view(net: &Option<Arc<dyn NetApi>>, id: &GroupId) -> Option<pg::GroupNetView> {
    net.as_ref().and_then(|n| n.group_view(id))
}

/// Starts a group's node when the network runs; a failure is logged (the group is recorded and starts with the
/// daemon).
fn start(net: &Option<Arc<dyn NetApi>>, id: &GroupId) {
    if let Some(n) = net
        && let Err(e) = n.group_start(id)
    {
        tracing::warn!("group {}: starting its node: {e:#}", id.to_hex());
    }
}

/// The summaries of the node's groups (`GET /api/status` adds them too).
pub fn summaries(node: &Node, net: &Option<Arc<dyn NetApi>>) -> anyhow::Result<Vec<Value>> {
    node.store.private_groups()?.iter().map(|g| pg::summary(node, g, view(net, &g.id).as_ref())).collect()
}

async fn list(State(app): State<Arc<App>>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    Ok(Json(blocking(move || Ok(json!({ "groups": summaries(&node, &net)? }))).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: String,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

async fn create(State(app): State<Arc<App>>, Json(b): Json<CreateBody>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let id = pg::create(&node, &b.name, b.as_.as_deref())?;
        start(&net, &id);
        let g = pg::resolve(&node, &id.to_hex())?;
        pg::summary(&node, &g, view(&net, &id).as_ref())
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinBody {
    link: String,
    #[serde(default, rename = "as")]
    as_: Option<String>,
}

async fn join(State(app): State<Arc<App>>, Json(b): Json<JoinBody>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let id = pg::join(&node, &b.link, b.as_.as_deref())?;
        start(&net, &id);
        let g = pg::resolve(&node, &id.to_hex())?;
        pg::summary(&node, &g, view(&net, &id).as_ref())
    })
    .await?;
    Ok(Json(v))
}

async fn show(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        pg::show(&node, &g, view(&net, &g.id).as_ref())
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InviteBody {
    #[serde(default)]
    name: Option<String>,
}

async fn invite(State(app): State<Arc<App>>, Path(id): Path<String>, Json(b): Json<InviteBody>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        pg::invite(&node, &g, b.name.as_deref(), view(&net, &g.id).as_ref())
    })
    .await?;
    Ok(Json(v))
}

async fn cancel(State(app): State<Arc<App>>, Path((id, invite)): Path<(String, String)>, Json(_): Json<Value>) -> R {
    let node = app.node.clone();
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        pg::cancel(&node, &g, &invite)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBody {
    key: String,
}

async fn remove(State(app): State<Arc<App>>, Path(id): Path<String>, Json(b): Json<KeyBody>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        let members = node.store.group_members(&g.id)?;
        let online = pg::online(&g, &members, view(&net, &g.id).as_ref());
        let v = pg::remove(&node, &g, &b.key, &online)?;
        if let Some(n) = &net {
            n.group_changed(&g.id);
        }
        Ok(v)
    })
    .await?;
    Ok(Json(v))
}

async fn leave(State(app): State<Arc<App>>, Path(id): Path<String>, Json(_): Json<Value>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        if g.is_founder() {
            anyhow::bail!("the founder cannot leave {}", g.name);
        }
        if let Some(n) = &net {
            n.group_stop(&g.id);
        }
        pg::leave(&node, &g)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderBody {
    path: PathBuf,
}

async fn folder(State(app): State<Arc<App>>, Path(id): Path<String>, Json(b): Json<FolderBody>) -> R {
    let (node, net) = (app.node.clone(), app.net.clone());
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        pg::set_folder(&node, &g, &b.path)?;
        let g = pg::resolve(&node, &g.id.to_hex())?;
        pg::summary(&node, &g, view(&net, &g.id).as_ref())
    })
    .await?;
    Ok(Json(v))
}

async fn sync(State(app): State<Arc<App>>, Path(id): Path<String>, Json(_): Json<Value>) -> R {
    let n = net(&app)?;
    let node = app.node.clone();
    let v = blocking(move || {
        let g = pg::resolve(&node, &id)?;
        let r = n.group_sync(&g.id)?;
        Ok(json!({ "peers": r["peers"], "stored": r["stored"] }))
    })
    .await?;
    Ok(Json(v))
}
