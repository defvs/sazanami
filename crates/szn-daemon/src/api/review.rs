//! The import review's tag editing (SPEC §10, §12): `GET/POST /api/import/{id}/tags`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};

use super::{App, R, blocking};
use crate::tagfix::TagsRequest;

/// The tags of every audio file of an import, with whether they can be written into each file.
pub(super) async fn tags(State(app): State<Arc<App>>, Path(id): Path<u64>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || node.imports.tags(&node, id)).await?))
}

/// Sets the tags wanted (`files`: the whole list per file; `all`: one tag on every file); answers as `GET`.
pub(super) async fn set_tags(State(app): State<Arc<App>>, Path(id): Path<u64>, Json(b): Json<TagsRequest>) -> R {
    let node = app.node.clone();
    Ok(Json(blocking(move || node.imports.set_tags(&node, id, &b)).await?))
}
