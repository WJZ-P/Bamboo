//! 从浏览器上传一个插件包。先放进临时目录查一遍，装不装由用户再点一次。
//! A plugin package uploaded from the browser. It is checked in a temporary place first; the user
//! decides whether to install it.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    response::{IntoResponse, Response},
};

use crate::{Panel, refused, text::not_yet};

/// 插件包最大这么多。 / The largest accepted package.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

pub async fn plugin(State(_): State<Arc<Panel>>, _body: Body) -> Response {
    match not_yet::<()>() {
        Ok(()) => ().into_response(),
        Err(error) => refused(error),
    }
}
