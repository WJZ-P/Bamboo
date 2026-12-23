//! Status 状态：回应服务器列表请求和延迟测量。

use mc_bamboo_protocol::{
    frame::append_frame,
    packet::{
        handshake::Handshake,
        status::{PongResponse, StatusRequest},
    },
};

use super::{Connection, ConnectionError, listing};
use crate::server::Shared;

pub(super) async fn serve(
    connection: &mut Connection,
    shared: &Shared,
    handshake: &Handshake<'_>,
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
                    let asker = listing::Asker::new(handshake, &connection.peer_ip);
                    match net
                        .response(
                            "ServerListPing",
                            std::time::Duration::from_millis(150),
                            move |hooks, lease| listing::edit(original, asker, hooks, lease),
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
