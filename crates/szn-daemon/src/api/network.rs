//! The network a phone is on (SPEC §10, Network): `GET/POST /api/network`. The app reports the device's default
//! network and the local network permission; the daemon answers what the nodes do there ([`crate::net::phone`]).

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use super::{App, R, blocking, net};
use crate::net::phone::ReportChange;

/// What the network routes ask of the network layer (part of [`super::NetApi`]).
pub trait NetNetwork {
    /// `GET /api/network`.
    fn network(&self) -> Value;
    /// `POST /api/network`: takes the report and sets the nodes' switches; answers as `GET`.
    fn set_network(&self, change: ReportChange) -> anyhow::Result<Value>;
}

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/network", get(view).post(report))
}

async fn view(State(app): State<Arc<App>>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || Ok(n.network())).await?))
}

async fn report(State(app): State<Arc<App>>, Json(b): Json<ReportChange>) -> R {
    let n = net(&app)?;
    Ok(Json(blocking(move || n.set_network(b)).await?))
}
