//! 下载一份备份。地址里的凭据是 `reveal_backup` 发的，只能用一次。
//! Downloads of a backup. The ticket in the address comes from `reveal_backup` and works once.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};

use crate::Panel;

pub async fn backup(State(_): State<Arc<Panel>>, Path(_ticket): Path<String>) -> Response {
    StatusCode::NOT_FOUND.into_response()
}
