//! Status 状态：回应服务器列表请求和延迟测量。

use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, append_frame, find_frame},
    packet::status::{PongResponse, StatusRequest, StatusResponse},
};

use super::{Connection, ConnectionError};
use crate::server::Shared;

pub(super) async fn serve(
    connection: &mut Connection,
    shared: &Shared,
) -> Result<(), ConnectionError> {
    let mut status_sent = false;
    while let Some(payload) = connection.next_frame().await? {
        match StatusRequest::decode(&payload)? {
            StatusRequest::Status if status_sent => {
                return Err(ConnectionError::RepeatedStatusRequest);
            }
            StatusRequest::Status => {
                let cached = shared.status_frame();
                let frame = if let Some(net) = shared.network_plugins.get()
                    && net.listens(mc_bamboo_plugin::abi::SERVER_LIST_PING)
                    && net.ready.is_cancelled()
                {
                    let original = cached.clone();
                    match net
                        .response(
                            "ServerListPing",
                            std::time::Duration::from_millis(150),
                            move |hooks, lease| edit_listing(original, hooks, lease),
                        )
                        .await
                    {
                        Some(Some(frame)) => frame,
                        Some(None) => return Ok(()),
                        None => cached,
                    }
                } else {
                    cached
                };
                connection.write(&frame).await?;
                status_sent = true;
            }
            StatusRequest::Ping(payload) => {
                let mut pong = Vec::new();
                append_frame(&mut pong, &PongResponse { payload })?;
                connection.write(&pong).await?;
                return Ok(());
            }
        }
    }
    Ok(())
}

fn valid_listing(text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    v["motd"].is_string()
        && v["online"]
            .as_i64()
            .is_some_and(|v| (0..=i64::from(i32::MAX)).contains(&v))
        && v["sample"].as_array().is_some_and(|samples| {
            samples.iter().all(|p| {
                p["name"].is_string()
                    && p["id"]
                        .as_str()
                        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
            })
        })
}

fn edit_listing(
    frame: std::sync::Arc<[u8]>,
    hooks: &mc_bamboo_plugin::HookTable,
    lease: &mc_bamboo_plugin::Lease,
) -> Option<std::sync::Arc<[u8]>> {
    let decode = || {
        let bounds = find_frame(&frame, MAX_FRAME_LEN).ok()??;
        let mut reader = Reader::new(&frame[bounds.header_len..]);
        reader.varint().ok()?;
        serde_json::from_str::<serde_json::Value>(reader.string(32767).ok()?).ok()
    };
    let Some(mut status) = decode() else {
        return Some(frame);
    };
    let listing = serde_json::json!({
        "motd": status["description"]["text"],
        "online": status["players"]["online"],
        "sample": status["players"].get("sample").cloned().unwrap_or_else(|| serde_json::json!([]))
    })
    .to_string();
    let updated = hooks.server_list(listing.clone(), valid_listing, lease)?;
    if updated == listing {
        return Some(frame);
    }
    let Ok(mut fields) = serde_json::from_str::<serde_json::Value>(&updated) else {
        return Some(frame);
    };
    status["description"]["text"] = fields["motd"].take();
    let players = &mut status["players"];
    players["online"] = fields["online"].take();
    if fields["sample"].as_array().is_some_and(Vec::is_empty) {
        if let Some(obj) = players.as_object_mut() {
            obj.remove("sample");
        }
    } else {
        players["sample"] = fields["sample"].take();
    }
    let json = status.to_string();
    let mut output = Vec::new();
    if json.encode_utf16().count() > 32767
        || append_frame(&mut output, &StatusResponse { json: &json }).is_err()
    {
        return Some(frame);
    }
    Some(output.into())
}
