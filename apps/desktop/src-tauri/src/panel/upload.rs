//! 从浏览器上传一个插件包。边收边写进 `plugins/.incoming/`，收完查一遍，装不装由用户再点一次。
//! 断开、超时、太大的，收到一半的文件马上删掉。
//!
//! A plugin package uploaded from the browser. It is written to `plugins/.incoming/` as it arrives
//! and then checked; the user decides whether to install it. What was received of one that breaks
//! off, stalls or is too large is deleted at once.

use std::{sync::Arc, time::Duration};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, header},
    response::Response,
};
use futures_util::StreamExt;
use tokio::{io::AsyncWriteExt, sync::Semaphore, time::timeout};

use crate::{
    Panel, gzip,
    plugins::{DraftView, MAX_BYTES, Package, said},
    refused,
    text::{Answer, Text, text},
};

/// 同时最多收这么多个。 / How many are received at once.
static UPLOADS: Semaphore = Semaphore::const_new(2);
/// 这么久一个字节都没来就算断了。 / No byte for this long means that it broke off.
const STALLED: Duration = Duration::from_secs(30);

pub async fn plugin(State(panel): State<Arc<Panel>>, headers: HeaderMap, body: Body) -> Response {
    let received = receive(&panel, &headers, body).await;
    match received.map(|draft| gzip::json(gzip::accepted(&headers), &draft)) {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => refused(error.to_string().into()),
        Err(error) => refused(error),
    }
}

async fn receive(panel: &Panel, headers: &HeaderMap, body: Body) -> Answer<DraftView> {
    let size = headers.get(header::CONTENT_LENGTH);
    let size = size.and_then(|size| size.to_str().ok()?.parse::<u64>().ok());
    if size.is_some_and(|size| size > MAX_BYTES) {
        return Err(too_large());
    }
    let name = headers.get("x-file-name");
    let name = name.and_then(|name| name.to_str().ok()).unwrap_or_default();
    if let Some(why) = wrong_kind(name) {
        return Err(why);
    }
    let _one = UPLOADS.try_acquire().map_err(|_| {
        text!(
            "已经有两个包在上传了，等传完再来。",
            "Two packages are being uploaded already. Wait for them to finish."
        )
    })?;
    let mut closing = panel.closing.subscribe();
    let leaving = || text!("面板正在退出", "The panel is closing");
    if *closing.borrow_and_update() {
        return Err(leaving());
    }
    let cx = panel.context();
    let directory = cx.backend.server.plugins_directory(cx.host).await?;
    let package = Package::expect(directory).await?;
    let failed = |error: std::io::Error| said(error.into());
    let mut file = tokio::fs::File::create_new(&package.path)
        .await
        .map_err(failed)?;
    let mut body = body.into_data_stream();
    let mut bytes = 0;
    loop {
        let next = tokio::select! {
            next = timeout(STALLED, body.next()) => next,
            _ = closing.changed() => return Err(leaving()),
        };
        let broken = || {
            text!(
                "上传中断了，没有收全。再传一次。",
                "The upload broke off before all of it arrived. Try again."
            )
        };
        let Some(piece) = next.map_err(|_| broken())? else {
            break;
        };
        let piece = piece.map_err(|_| broken())?;
        bytes += piece.len() as u64;
        if bytes > MAX_BYTES {
            return Err(too_large());
        }
        file.write_all(&piece).await.map_err(failed)?;
    }
    file.flush().await.map_err(failed)?;
    drop(file.into_std().await);
    let (token, draft) = cx.backend.plugins.look(package).await?;
    Ok(DraftView::new(token, draft))
}

fn too_large() -> Text {
    let most = MAX_BYTES >> 20;
    text!(
        "这个文件太大了，插件包最大 {most} MB。",
        "This file is too large; a plugin package is {most} MB at most."
    )
}

/// 一看文件名就知道不对的，不用等它传完。`name` 是百分号编码的。
/// Told from the name alone, without waiting for the upload. `name` is percent-encoded.
fn wrong_kind(name: &str) -> Option<Text> {
    let kind = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match kind.as_str() {
        "jar" => Some(text!(
            "这是 Bukkit / Paper 的插件，Bamboo 装不了。",
            "This is a Bukkit / Paper plugin, which Bamboo cannot run."
        )),
        "wasm" => Some(text!(
            "组件插件还不能从这里装。装好 wasm_host 以后，把它放进 plugins/wasm_host/plugins/。",
            "Component plugins cannot be installed from here yet. With wasm_host installed, put \
             it into plugins/wasm_host/plugins/."
        )),
        "so" | "dll" | "dylib" => Some(text!(
            "这只是一个动态库，要和 plugin.toml 一起打成 zip 再装。",
            "This is only a library. Pack it into a zip together with its plugin.toml first."
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_files_are_refused_by_name() {
        for name in ["EssentialsX-2.21.JAR", "a.wasm", "lib%E6%88%91.so"] {
            assert!(wrong_kind(name).is_some(), "{name}");
        }
        for name in ["shop.zip", "shop", ""] {
            assert!(wrong_kind(name).is_none(), "{name}");
        }
    }
}
