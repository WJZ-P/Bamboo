//! 世界地图的瓦片。图片不走 JSON，单独一条路。 / Map tiles: images, so outside the JSON API.

use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

use crate::{
    Panel,
    api::map::{self, Tile},
    refused,
};

/// 一块 PNG；还没画好时是 204。 / A PNG, or 204 while it is still being drawn.
pub async fn tile(State(panel): State<Arc<Panel>>, Json(tile): Json<Tile>) -> Response {
    match map::tile(panel.context(), tile).await {
        Ok(Some(png)) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => refused(error),
    }
}
