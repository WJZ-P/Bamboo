//! 命令方块矿车的编辑与激活，执行共用世界的命令树。
//! Command minecart editing and activation through the shared command dispatcher.

use mc_bamboo_blocks::entity::{EntityKind, EntityUid, minecart::CommandActivation};
use mc_bamboo_protocol::text::Component;

use crate::{
    base_command_block::{self, Owner},
    command::{self, source},
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 命令来源按矿车实体显示名字。 / The command source uses the cart's display name.
pub(crate) fn display_name(region: &Region, id: PlayerId) -> Component {
    region
        .entities
        .public_at(id.0)
        .and_then(|public| crate::vehicle_display_name::of(&region.global.scoreboard, public))
        .unwrap_or_else(|| Component::translate("entity.minecraft.command_block_minecart", []))
}

pub(crate) fn on_set(
    region: &mut Region,
    player: PlayerId,
    uid: EntityUid,
    command: String,
    track_output: bool,
) {
    let Some(player_data) = region.players.get(&player) else {
        return;
    };
    if !crate::command_block::player_can_use(player_data) {
        let message = Component::translate("advMode.notAllowed", []);
        crate::chat::send_system_message(region, player, &message, false);
        return;
    }
    let enabled = region.global.command_blocks_work;
    let updated = region.entities.with_mut(uid, |entity| {
        let EntityKind::Minecart(cart) = &mut entity.kind else {
            return false;
        };
        let Some(base) = &mut cart.command_block else {
            return false;
        };
        if entity.removed {
            return false;
        }
        base.set_command(command.clone());
        base.track_output = track_output;
        if !track_output {
            base.last_output = None;
        }
        if enabled {
            base.update_synced_data();
        }
        true
    });
    if updated != Some(true) {
        return;
    }
    if let Some(entity) = region.entities.public_at(uid) {
        region.dirty.mark_entities(entity.chunk_position());
    }
    if !command.is_empty() {
        let key = if enabled {
            "advMode.setCommand.success"
        } else {
            "advMode.setCommand.disabled"
        };
        let message = Component::translate(key, [command.into()]);
        crate::chat::send_system_message(region, player, &message, false);
    }
}

pub(crate) fn perform(global: &mut Global, region: &mut Region, activation: CommandActivation) {
    let enabled = region.global.command_blocks_work;
    if let Some(entity) = region.entities.public_at(activation.entity) {
        region.dirty.mark_entities(entity.chunk_position());
    }
    let Some((line, track_output)) = region
        .entities
        .with_mut(activation.entity, |entity| {
            let EntityKind::Minecart(cart) = &mut entity.kind else {
                return None;
            };
            let base = cart.command_block.as_mut()?;
            if entity.removed || base.last_execution == activation.game_time {
                return None;
            }
            if base_command_block::is_searge(&base.command) {
                base.last_output = Some(Component::text("#itzlipofutzli"));
                base.success_count = 1;
                return None;
            }
            base.success_count = 0;
            if !enabled || base.command.is_empty() {
                base.last_execution = if base.update_last_execution {
                    activation.game_time
                } else {
                    -1
                };
                return None;
            }
            base.last_output = None;
            Some((base.command.clone(), base.track_output))
        })
        .flatten()
    else {
        return;
    };
    let id = PlayerId(activation.entity);
    let source = source::Source {
        position: activation.position,
        yaw: activation.yaw,
        pitch: activation.pitch,
        anchor: mc_bamboo_command::EntityAnchor::Feet,
        eye_height: 0.0,
        entity: Some(source::Entity::World(activation.entity)),
        island_bound: true,
        dim: None,
    };
    let output = base_command_block::capture(id, Owner::Minecart, track_output, source, || {
        command::run_prefixed(
            &mut GlobalPort::Direct(global),
            &mut command::CommandWorld::single(region),
            id,
            &line,
        );
    });
    region.entities.with_mut(activation.entity, |entity| {
        if let EntityKind::Minecart(cart) = &mut entity.kind
            && let Some(base) = &mut cart.command_block
        {
            finish_output(base, output);
            base.last_execution = if base.update_last_execution {
                activation.game_time
            } else {
                -1
            };
        }
    });
    global.publish(region);
}

pub(crate) fn finish_output(
    base: &mut mc_bamboo_blocks::entity::minecart::CommandBlock,
    output: base_command_block::Captured,
) {
    base.success_count = base.success_count.wrapping_add(output.successes);
    if let Some(last) = output.last {
        base.last_output = Some(last);
        base.update_synced_data();
    }
}

#[cfg(feature = "oracle-samples")]
pub use oracle::{CommandMinecartSample, replay_command_minecart};
#[cfg(feature = "oracle-samples")]
mod oracle;
