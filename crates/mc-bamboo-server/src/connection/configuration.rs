//! Configuration 状态：进入世界之前同步注册表和标签，推送服务器资源包。
//!
//! The configuration state: sync registries and tags before entering the world, and
//! push the server resource pack.

use mc_bamboo_data::registries::KNOWN_PACKS;
use mc_bamboo_protocol::{
    frame::append_frame,
    packet::{
        configuration::{
            ConfigurationDisconnect, ConfigurationKeepAlive, ConfigurationRequest,
            ResourcePackAction,
        },
        play::ClientInformation,
    },
    text::Component,
};
use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::{
    Connection, ConnectionError, PrePlayClock, REQUIRED_PACK_DECLINED, play::KeepAliveState,
};
use crate::server::Shared;

/// 配置走到哪一步了（官方 `ServerConfigurationPacketListenerImpl` 的任务队列）。
///
/// How far configuration has got (the task queue of vanilla
/// `ServerConfigurationPacketListenerImpl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// `SynchronizeRegistriesTask`：等客户端报已知数据包。
    ///
    /// `SynchronizeRegistriesTask`: waiting for the client's known packs.
    KnownPacks,
    /// `ServerCodeOfConductConfigurationTask`：行为准则已经发出，等玩家同意。
    ///
    /// `ServerCodeOfConductConfigurationTask`: the code of conduct is out, waiting for the
    /// player to accept it.
    CodeOfConduct,
    /// `ServerResourcePackConfigurationTask`：等资源包的最终回应。
    ///
    /// `ServerResourcePackConfigurationTask`: waiting for the final pack answer.
    ResourcePack,
    /// `JoinWorldTask`：结束配置已经发出，等客户端确认。
    ///
    /// `JoinWorldTask`: the finish notice is out, waiting for the client's ack.
    Finishing,
}

/// 读循环里发生的事：心跳到点，或者读到一帧。
///
/// What happened in the read loop: a keep-alive tick or a frame.
enum Event {
    Tick,
    Frame(Option<bytes::Bytes>),
}

/// 品牌最多留多少个字符，只给插件看。 / How much of the brand is kept, for plugins only.
const BRAND_CHARS: usize = 256;

/// 走完 Configuration，返回客户端的设置和品牌。客户端没发时是默认值，和官方相同。
pub(super) async fn serve(
    connection: &mut Connection,
    shared: &Shared,
    clock: &PrePlayClock,
) -> Result<(ClientInformation, String), ConnectionError> {
    connection
        .write(&shared.responses.configuration_start)
        .await?;

    let mut client = ClientInformation::default();
    let mut brand = String::new();
    let mut stage = Stage::KnownPacks;
    let mut keep_alive = KeepAliveState::default();
    let mut waiting_on_heartbeat = false;
    let period = shared.config.keep_alive_interval;
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        // 发出终止包后，客户端已换到下一套协议，不能再发配置心跳。
        // The terminal packet switches the client protocol. Stop sending configuration heartbeats.
        let event = if stage != Stage::Finishing {
            tokio::select! {
                _ = ticks.tick() => Event::Tick,
                frame = connection.next_frame() => Event::Frame(frame?),
            }
        } else {
            Event::Frame(connection.next_frame().await?)
        };
        let payload = match event {
            Event::Tick => {
                // 官方 `keepConnectionAlive`：上一个心跳还没回就是超时。
                // Vanilla `keepConnectionAlive`: an unanswered previous keep-alive is a timeout.
                let Some(id) = keep_alive.challenge(Instant::now()) else {
                    disconnect(connection, "disconnect.timeout").await?;
                    return Err(ConnectionError::KeepAliveTimeout);
                };
                let mut frame = Vec::new();
                append_frame(&mut frame, &ConfigurationKeepAlive { id })?;
                connection.write(&frame).await?;
                if stage == Stage::KnownPacks && !waiting_on_heartbeat {
                    clock.pause();
                    waiting_on_heartbeat = true;
                }
                continue;
            }
            Event::Frame(Some(payload)) => payload,
            Event::Frame(None) => return Err(ConnectionError::ClosedBeforeJoining),
        };
        match ConfigurationRequest::decode(&payload)? {
            ConfigurationRequest::SelectKnownPacks(_) if stage != Stage::KnownPacks => {
                return Err(ConnectionError::UnexpectedPacket);
            }
            ConfigurationRequest::SelectKnownPacks(packs) => {
                if waiting_on_heartbeat {
                    clock.resume();
                }
                // 注册表在打开世界时才冻结：等世界宣布就绪，再取它的帧。
                // Registries freeze when the world opens: wait for the world before taking its frames.
                if let Some(ready) = shared.configuration_ready.get() {
                    ready.cancelled().await;
                }
                let confirmed = knows_official_packs(&packs);
                let registries = match shared.inbox.configuration_registries() {
                    Some(world) => match connection.compression {
                        Some(threshold) => world.compressed(confirmed, |frames| {
                            mc_bamboo_protocol::compression::encode_frames(frames, threshold)
                        })?,
                        None => world.frames(confirmed),
                    },
                    None => shared
                        .responses
                        .core_registry_reply(confirmed, connection.compression)?,
                };
                connection.write_wire(registries).await?;
                let tags = shared.inbox.configuration_tags();
                connection.write_shared(tags.configuration()).await?;
                connection.configuration_tags = Some(tags);
                // 官方 `addOptionalTasks`：行为准则在资源包之前，玩家同意了才往下走。
                // Vanilla `addOptionalTasks`: the code of conduct comes before the pack and
                // the rest waits for the player's consent.
                if let Some(frame) = shared.responses.code_of_conduct(&client.language) {
                    connection.write(frame).await?;
                    stage = Stage::CodeOfConduct;
                    clock.pause();
                } else {
                    stage = after_tags(connection, shared, clock).await?;
                }
            }
            // 官方 `handleAcceptCodeOfConduct` 结束行为准则任务，不在这一步时就是非法的。
            // Vanilla `handleAcceptCodeOfConduct` finishes the code of conduct task, which is
            // illegal at any other step.
            ConfigurationRequest::AcceptCodeOfConduct => {
                if stage != Stage::CodeOfConduct {
                    return Err(ConnectionError::UnexpectedPacket);
                }
                clock.resume();
                stage = after_tags(connection, shared, clock).await?;
            }
            ConfigurationRequest::ClientInformation(information) => client = information,
            // 官方 `ServerCommonPacketListenerImpl.handleResourcePackResponse`：拒绝了必需的
            // 资源包就断开；`ServerConfigurationPacketListenerImpl` 再在最终回应时结束资源包
            // 任务，不在这一步时就是非法的。
            // Vanilla `ServerCommonPacketListenerImpl.handleResourcePackResponse`:
            // declining a required pack disconnects; `ServerConfigurationPacketListenerImpl`
            // then finishes the pack task on a final answer, which is illegal at any
            // other step.
            ConfigurationRequest::ResourcePack { action, .. } => {
                if action == ResourcePackAction::Declined
                    && shared
                        .config
                        .resource_pack
                        .as_ref()
                        .is_some_and(|pack| pack.required)
                {
                    disconnect(connection, REQUIRED_PACK_DECLINED).await?;
                    return Err(ConnectionError::ResourcePackDeclined);
                }
                if action.is_terminal() {
                    if stage != Stage::ResourcePack {
                        return Err(ConnectionError::UnexpectedPacket);
                    }
                    connection
                        .write(&shared.responses.finish_configuration)
                        .await?;
                    clock.resume();
                    stage = Stage::Finishing;
                }
            }
            // 官方 `handleKeepAlive`：只认正在等的那个；对不上就是超时。
            // Vanilla `handleKeepAlive`: only the pending id counts; anything else times out.
            ConfigurationRequest::KeepAlive(id) => {
                if keep_alive.answer(id, Instant::now()).is_none() {
                    disconnect(connection, "disconnect.timeout").await?;
                    return Err(ConnectionError::KeepAliveTimeout);
                }
            }
            ConfigurationRequest::FinishConfiguration if stage == Stage::Finishing => {
                return Ok((client, brand));
            }
            ConfigurationRequest::FinishConfiguration => {
                return Err(ConnectionError::UnexpectedPacket);
            }
            ConfigurationRequest::CookieResponse => return Err(ConnectionError::UnexpectedQuery),
            ConfigurationRequest::Brand(name) => {
                brand = name.chars().take(BRAND_CHARS).collect();
            }
            ConfigurationRequest::Other(_) => {}
            ConfigurationRequest::CustomClickAction(action) => super::custom_click_action(action),
        }
    }
}

/// 标签和行为准则之后：发资源包推送（等回应）或结束配置，返回下一步。
///
/// After the tags and the code of conduct: send the pack push (and wait for the answer) or
/// the finish notice, and return the next step.
async fn after_tags(
    connection: &mut Connection,
    shared: &Shared,
    clock: &PrePlayClock,
) -> Result<Stage, ConnectionError> {
    connection.write(&shared.responses.after_tags).await?;
    if shared.config.resource_pack.is_some() {
        clock.pause();
        Ok(Stage::ResourcePack)
    } else {
        Ok(Stage::Finishing)
    }
}

/// 用翻译键在配置阶段断开。
///
/// Disconnect in configuration with a translation key.
pub(super) async fn disconnect(
    connection: &mut Connection,
    key: &str,
) -> Result<(), ConnectionError> {
    let reason = Component::translate(key, []);
    let mut frame = Vec::new();
    append_frame(&mut frame, &ConfigurationDisconnect { reason: &reason })?;
    connection.write(&frame).await?;
    Ok(())
}

fn knows_official_packs(packs: &[(&str, &str, &str)]) -> bool {
    packs.len() == KNOWN_PACKS.len()
        && packs.iter().zip(KNOWN_PACKS).all(|(client, official)| {
            *client == (official.namespace, official.id, official.version)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_exactly_the_official_packs() {
        assert!(knows_official_packs(&[(
            "minecraft",
            "core",
            mc_bamboo_protocol::GAME_VERSION
        )]));

        assert!(!knows_official_packs(&[]));
        assert!(!knows_official_packs(&[("minecraft", "core", "1.0")]));
    }
}
