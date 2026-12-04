//! The library routes (SPEC §10, Library browsing): `GET /api/browse`, `GET /api/release/{id}`, `GET /api/artist`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};

use super::{App, R, blocking};
use crate::catalog::{self, pages, query};

pub(super) async fn browse(State(app): State<Arc<App>>, Query(q): Query<query::BrowseQuery>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let c = catalog::get(&node)?;
            query::browse(&node, &c, &q)
        })
        .await?,
    ))
}

pub(super) async fn release(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    Query(q): Query<pages::ReleaseQuery>,
) -> R {
    let node = app.node.clone();
    let net = app.net.clone();
    Ok(Json(
        blocking(move || {
            let c = catalog::get(&node)?;
            // The release's running download, when the network runs.
            let downloads = net.map(|n| n.downloads());
            pages::release(&node, &c, &id, &q, downloads)
        })
        .await?,
    ))
}

pub(super) async fn artist(State(app): State<Arc<App>>, Query(q): Query<pages::ArtistQuery>) -> R {
    let node = app.node.clone();
    Ok(Json(
        blocking(move || {
            let c = catalog::get(&node)?;
            pages::artist(&node, &c, &q)
        })
        .await?,
    ))
}
