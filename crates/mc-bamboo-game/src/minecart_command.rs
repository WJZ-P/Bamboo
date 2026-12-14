//! 命令方块矿车的编辑与激活，执行共用世界的命令树。
//! Command minecart editing and activation through the shared command dispatcher.

use mc_bamboo_blocks::entity::{EntityKind, EntityUid, minecart::CommandActivation};
use mc_bamboo_protocol::text::Component;

use crate::{
    base_command_block::{self, Owner},
    command::{self, source},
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

pub(crate) fn perform(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    activation: CommandActivation,
) {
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
            base.pending_run = 0;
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
        command::run_block_command(port, &mut command::CommandWorld::single(region), id, &line);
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
    if let GlobalPort::Direct(global) = port {
        global.publish(region);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{command::test_support::Scene, global_port::GlobalEffect};
    use mc_bamboo_blocks::{
        BlockState,
        entity::{
            Entity,
            minecart::{CommandBlock, MinecartKind},
        },
        state::POWERED,
    };
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::{blocks, registries::entity_type};

    fn ready_cart(region: &mut Region, line: &str) -> i32 {
        let rail = BlockPos::new(4, -60, 4);
        region.chunks.set_block(rail.below(), blocks::STONE);
        region.chunks.set_block(
            rail,
            BlockState(blocks::ACTIVATOR_RAIL).with(POWERED, true).0,
        );
        let mut cart = Entity::minecart(MinecartKind::CommandBlock, Vec3::new(4.5, -59.9375, 4.5));
        cart.tick_count = 3;
        let EntityKind::Minecart(state) = &mut cart.kind else {
            unreachable!()
        };
        state
            .command_block
            .as_mut()
            .unwrap()
            .set_command(line.to_owned());
        region.entities.spawn(cart)
    }

    fn activated(line: &str) -> (Scene, i32, Vec<GlobalEffect>) {
        let mut scene = Scene::new(&[("Op", 2)]);
        let region = &mut scene.region;
        let uid = ready_cart(region, line);
        region.advance_tick();
        let mut effects = Vec::new();
        assert!(crate::interaction::run_island_entities(
            &mut GlobalPort::Queued(&mut effects),
            2,
            region,
            None
        ));
        assert_eq!(region.entities.get(uid).unwrap().tick_count, 4);
        (scene, uid, effects)
    }

    fn command_block(scene: &Scene, uid: i32) -> CommandBlock {
        let EntityKind::Minecart(cart) = scene.region.entities.get(uid).unwrap().kind else {
            unreachable!()
        };
        cart.command_block.unwrap()
    }

    #[test]
    fn command_cart_pauses_pick_up_once_after_item_ticks() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;

        let mut scene = Scene::new(&[("Op", 2)]);
        let id = scene.id(0);
        let region = &mut scene.region;
        let cart = ready_cart(region, "setblock 6 -60 6 stone");
        let player = region.players.get_mut(&id).unwrap();
        player.take_xp_delay = 3;
        let stack = ItemStack::new(items::EMERALD, 1);
        let mut drop =
            Entity::ground_item_with_delta(player.position(), stack.clone(), Vec3::default());
        let EntityKind::Item(item) = &mut drop.kind else {
            unreachable!()
        };
        item.set_pickup_delay(1);
        region.entities.spawn(drop);
        region.advance_tick();
        crate::interaction::run_island_entities(
            &mut GlobalPort::Direct(&mut scene.global),
            0,
            region,
            None,
        );
        assert_eq!(command_block(&scene, cart).success_count, 1);
        let player = &scene.region.players[&id];
        assert_eq!(player.take_xp_delay, 2);
        assert!(player.inventory.slots.contains(&stack));
    }

    #[test]
    fn command_cart_on_a_vehicle_resumes_the_remaining_passengers_once() {
        let mut scene = Scene::new(&[("Op", 2)]);
        let region = &mut scene.region;
        let vehicle = region
            .entities
            .spawn(Entity::cow(Vec3::new(4.5, -60.0, 4.5)));
        let first = ready_cart(region, "setblock 6 -60 6 stone");
        let second = ready_cart(
            region,
            "execute if block 6 -60 6 stone run setblock 7 -60 6 gold_block",
        );
        let third = region
            .entities
            .spawn(Entity::cow(Vec3::new(4.5, -60.0, 4.5)));
        region.entities.with_mut(vehicle, |e| {
            e.passengers = vec![first, second, third].into()
        });
        for id in [first, second, third] {
            region.entities.with_mut(id, |e| e.vehicle = Some(vehicle));
        }
        region.advance_tick();
        crate::interaction::run_island_entities(
            &mut GlobalPort::Direct(&mut scene.global),
            0,
            region,
            None,
        );
        assert_eq!(
            region.chunks.block(BlockPos::new(7, -60, 6)),
            Some(blocks::GOLD_BLOCK)
        );
        for (id, n) in [(vehicle, 1), (first, 4), (second, 4), (third, 1)] {
            assert_eq!(region.entities.get(id).unwrap().tick_count, n);
        }
    }

    #[test]
    fn command_cart_runs_locally_and_keeps_summons_off_the_current_roster() {
        let (mut scene, uid, _) = activated("summon cow 8 -60 8");
        assert_eq!(command_block(&scene, uid).success_count, 1);
        let region = &mut scene.region;
        let cow = region
            .entities
            .uids_of_type(entity_type::COW)
            .next()
            .unwrap();
        assert_eq!(region.entities.get(cow).unwrap().tick_count, 0);
        region.advance_tick();
        crate::interaction::run_island_entities(
            &mut GlobalPort::Direct(&mut scene.global),
            0,
            region,
            None,
        );
        assert_eq!(region.entities.get(cow).unwrap().tick_count, 1);
        assert_eq!(region.entities.get(uid).unwrap().tick_count, 5);
    }

    #[test]
    fn command_cart_gets_queued_feedback_unless_edited() {
        for edit in [false, true] {
            let (mut scene, uid, effects) = activated("difficulty easy");
            let preview = command_block(&scene, uid);
            assert_eq!(preview.success_count, 0);
            let last = preview.last_output.unwrap();
            assert!(
                crate::command::test_support::describe(last.tag())
                    .contains("commands.difficulty.failure")
            );
            scene
                .global
                .set_difficulty(crate::world_state::Difficulty::Hard);
            if edit {
                let player = scene.id(0);
                on_set(
                    &mut scene.region,
                    player,
                    uid,
                    "say edited".to_owned(),
                    true,
                );
            }
            crate::global_port::apply_all(
                &mut scene.global,
                &mut command::CommandWorld::single(&mut scene.region),
                effects,
            );
            let base = command_block(&scene, uid);
            assert_eq!(base.success_count, i32::from(!edit));
            if edit {
                assert_eq!(base.command, "say edited");
                assert_eq!(base.last_output.unwrap().tag(), last.tag());
            } else {
                let last = base.last_output.unwrap();
                assert!(
                    crate::command::test_support::describe(last.tag())
                        .contains("commands.difficulty.success")
                );
            }
        }
    }
}
