//! Playing (SPEC §10, Playing): a track as a WAV file read by byte ranges, and how much of it is ready.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use szn_model::PcmId;

use super::{ApiError, App, R, blocking};
use crate::play::{Chunk, MAX_LEN};

/// How long a read waits for the first byte of a track that is arriving.
const WAIT: Duration = Duration::from_secs(5);
/// How often it looks.
const POLL: Duration = Duration::from_millis(100);

/// The routes.
pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/play/{pcm_id}", get(read)).route("/api/play/{pcm_id}/state", get(state))
}

fn pcm(text: &str) -> Result<PcmId, ApiError> {
    text.parse().map_err(|_| ApiError(StatusCode::BAD_REQUEST, format!("{text}: not a track ID")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    #[serde(default)]
    offset: u64,
    len: Option<u64>,
}

async fn read(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    Query(q): Query<Range>,
) -> Result<Response, ApiError> {
    let pcm = pcm(&id)?;
    let len = q.len.unwrap_or(MAX_LEN);
    let until = Instant::now() + WAIT;
    loop {
        let (node, net) = (app.node.clone(), app.net.clone());
        let chunk = blocking(move || node.player.read(&node, net.as_deref(), &pcm, q.offset, len)).await?;
        match chunk {
            Chunk::Bytes(b, size) => {
                let range = format!("bytes {}-{}/{size}", q.offset, q.offset + b.len() as u64 - 1);
                return Ok(([(header::CONTENT_TYPE, "audio/wav".to_owned()), (header::CONTENT_RANGE, range)], b)
                    .into_response());
            }
            Chunk::Past(size) => {
                return Err(ApiError(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    format!("offset {} is past the end of the file ({size} bytes)", q.offset),
                ));
            }
            Chunk::Unknown => {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("track {id} is neither held here nor being previewed"),
                ));
            }
            Chunk::Failed(e) => {
                return Err(ApiError(StatusCode::BAD_GATEWAY, format!("fetching the track failed: {e}")));
            }
            Chunk::NotYet if Instant::now() >= until => return Ok(StatusCode::NO_CONTENT.into_response()),
            Chunk::NotYet => tokio::time::sleep(POLL).await,
        }
    }
}

async fn state(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let pcm = pcm(&id)?;
    let (node, net) = (app.node.clone(), app.net.clone());
    Ok(Json(blocking(move || node.player.state(&node, net.as_deref(), &pcm)).await?))
}
