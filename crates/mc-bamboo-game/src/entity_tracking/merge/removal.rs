//! 同一观察者看到的移除和紧随的同步。 / Removal and ensuing updates for one viewer.

use super::*;
use crate::{command, entity_sync, global::Global, riding};
use mc_bamboo_blocks::entity::{
    mob::{MobType, leash},
    thrown_egg::{ThrowableKind, ThrownEgg},
};
use mc_bamboo_data::registries::entity_type;

const PLAYER: PlayerId = PlayerId(2);
const ROOT: i32 = FIRST_ENTITY_ID;

fn kill(region: &mut Region, kind: &str) {
    command::console::on_console_command_in(
        &mut Global::default(),
        &mut command::CommandWorld::single(region),
        &format!("kill @e[type={kind}]"),
    );
}

fn setup(region: &mut Region, name: &str) {
    let at = Vec3::new(2.5, -60.0, 0.5);
    if matches!(name, "pickup" | "logout") {
        region.insert_player(Player::new(
            PLAYER,
            Uuid::from_u128(2),
            "Picker".into(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
    }
    let item = Entity::ground_item(at, ItemStack::new(items::GRAVEL, 3));
    let mut cow = Entity::cow(at);
    cow.with_mob(|_, mob| mob.no_ai = true);
    let boat = Entity::boat(entity_type::OAK_BOAT, at);
    let rows = match name {
        "kill_item" => vec![item],
        "death" => vec![cow],
        "despawn_far" | "peaceful" => vec![Entity::by_mob_type(MobType::Creeper, at)],
        "pickup" => vec![item, Entity::experience_orb(at, 1)],
        "kill_mount" | "kill_rider" | "chunk" | "chunk_reentry" => vec![boat, item],
        "logout" => {
            let pearl = ThrownEgg::with_kind(
                &ItemStack::new(items::ENDER_PEARL, 1),
                ThrowableKind::EnderPearl,
            );
            vec![
                boat,
                item,
                Entity::new(EntityKind::Egg(Box::new(pearl)), at),
            ]
        }
        "leash" | "leash_no_drop" => vec![item, cow],
        _ => panic!("unknown removal scene {name}"),
    };
    for mut entity in rows {
        entity.on_ground = true;
        entity.delta = Vec3::default();
        region.entities.spawn_row(entity.split());
    }
    if matches!(
        name,
        "kill_mount" | "kill_rider" | "chunk" | "chunk_reentry" | "logout"
    ) {
        let (mut level, ticks) = region.block_level();
        assert!(mc_bamboo_blocks::World::new(&mut level, ticks).start_riding(ROOT + 1, ROOT));
    }
    if name == "logout" {
        assert!(riding::reattach_passenger(region, PLAYER, ROOT));
        crate::ender_pearl::register(region, PLAYER, ROOT + 2);
        entity_sync::sync_entities(region);
        assert!(
            region.players[&PLAYER]
                .sync
                .seen_by()
                .contains(&PlayerId(1))
        );
    }
    if name == "chunk_reentry" {
        region.entities.with_mut(ROOT, |row| {
            let EntityKind::Boat(boat) = &mut row.kind else {
                unreachable!()
            };
            boat.leash = Some(leash::LeashData::new(
                1,
                leash::LeashDelayed::Entity(1u128.to_be_bytes()),
            ));
        });
    }
    if name.starts_with("leash") {
        region.global.block_rules.entity_drops = name == "leash";
        let holder = region.entities.public_at(ROOT).unwrap().uuid;
        region.entities.with_mut(ROOT + 1, |e| {
            e.with_mob(|_, mob| {
                mob.leash = Some(leash::LeashData::new(
                    ROOT,
                    leash::LeashDelayed::Entity(holder),
                ));
            })
        });
    }
}

fn unload(region: &mut Region, reentry: bool) {
    use crate::region::chunk_content;
    if reentry {
        for y in [-43.0, -60.0] {
            region
                .entities
                .with_mut(ROOT, |row| row.position.y = y)
                .unwrap();
        }
    }
    let pos = ChunkPos::new(0, 0);
    region.chunks.finish_light_updates();
    let column = region
        .reclaim_columns(&[pos].into_iter().collect())
        .unwrap()
        .remove(&pos)
        .unwrap();
    let saved = chunk_content::encode(&column, pos).unwrap();
    let read = chunk_content::decode(pos, &saved.chunk, saved.entities.as_ref())
        .unwrap()
        .column;
    let rows = read.entities().rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(&*rows[0].public.passengers, &[rows[1].public.uid]);
    assert_eq!(rows[1].public.vehicle, Some(rows[0].public.uid));
    let mc_bamboo_blocks::entity::KindState::Boat(boat) = &rows[0].state.kind else {
        unreachable!()
    };
    assert_eq!(
        boat.leash,
        reentry
            .then(|| leash::LeashData::from_disk(leash::LeashDelayed::Entity(1u128.to_be_bytes())))
    );
}

fn flush_events(region: &mut Region) {
    super::super::flush_mob_events(
        &mut crate::global_port::GlobalPort::Direct(&mut Global::default()),
        region,
    );
}

fn leash_transfer(name: &str, threads: usize) -> Vec<Vec<Vec<u8>>> {
    use crate::dimension_change::{self, DimensionTransition, TransitTarget};
    use mc_bamboo_core::DimId;
    let (mut source, capture) = scene();
    let at = Vec3::new(2.5, -60.0, 0.5);
    let holder = || {
        Player::new(
            PLAYER,
            Uuid::from_u128(2),
            "Holder".into(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(4.5, -60.0, 0.5),
        )
    };
    source.insert_player(holder());
    let data = Some(leash::LeashData::new(
        2,
        leash::LeashDelayed::Entity(2_u128.to_be_bytes()),
    ));
    let mut row = if name == "transfer_cow" {
        Entity::cow(at)
    } else {
        Entity::boat(entity_type::OAK_BOAT, at)
    };
    row.set_uuid((ROOT as u128).to_be_bytes());
    row.tick_count = 200;
    if let EntityKind::Boat(boat) = &mut row.kind {
        boat.leash = data;
    } else {
        row.with_mob(|_, mob| mob.leash = data);
    }
    source.entities.spawn_row(row.split());
    sync(&mut source);
    capture.take(&mut source);
    assert!(dimension_change::send_entity(
        &mut source,
        ROOT,
        DimId::End,
        TransitTarget::Exact(DimensionTransition::absolute(at, 0.0, 0.0))
    ));
    let mut steps = vec![capture.take(&mut source)];
    let trip = source.dimension_departures.pop().unwrap();
    let (mut end, capture) = scene();
    end.entities = EntityStore::with_ids(source.entities.ids_handle().clone());
    end.entities.set_dimension(trip.to);
    end.dim = trip.to;
    end.facts = mc_bamboo_data::dimension::DimensionFacts::of(trip.to);
    dimension_change::arrive_entities(
        &mut end,
        trip.rows,
        trip.persistent_data,
        at,
        0.0,
        0.0,
        true,
    );
    let snapshot = Snapshot::of(end.entities.public_at(ROOT).unwrap());
    steps.push(TrackedEntity::new(&snapshot).pairing_packets(&snapshot));
    sync(&mut end);
    capture.take(&mut end);
    for arrived in [false, true] {
        if arrived {
            end.insert_player(holder());
        }
        interaction::run_entity_ticks(threads, &mut end, None);
        flush_events(&mut end);
        steps.push(capture.take(&mut end));
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    steps
}

/// 两种驱动共用同一观察者，逐步采集移除、连带事件和下一次跟踪包。
/// Collect removals, related events and the next tracking pass from either driver.
pub fn replay_removal(name: &str, threads: usize) -> Vec<Vec<Vec<u8>>> {
    if matches!(name, "transfer_cow" | "transfer_boat") {
        return leash_transfer(name, threads);
    }
    let (mut region, capture) = scene();
    setup(&mut region, name);
    sync(&mut region);
    assert!(!capture.take(&mut region).is_empty());
    let mut steps = Vec::new();
    let tick = |region: &mut Region| {
        interaction::run_entity_ticks(threads, region, None);
    };
    match name {
        "kill_item" | "kill_rider" => kill(&mut region, "item"),
        "kill_mount" => kill(&mut region, "oak_boat"),
        "death" => {
            region.entities.with_mut(ROOT, |e| {
                e.with_mob(|_, mob| {
                    mob.health = 0.0;
                    mob.dead = true;
                    mob.death_time = 19;
                })
            });
            tick(&mut region);
        }
        "peaceful" | "despawn_far" => {
            if name == "peaceful" {
                region.global.difficulty = crate::world_state::Difficulty::Peaceful;
            } else {
                region
                    .players
                    .get_mut(&PlayerId(1))
                    .unwrap()
                    .set_position(&mut region.player_grid, Vec3::new(131.5, -60.0, 0.5));
            }
            tick(&mut region);
        }
        "pickup" => crate::drops::pickup_before_entities(&mut region),
        "leash" | "leash_no_drop" => {
            kill(&mut region, "item");
            steps.push(capture.take(&mut region));
            tick(&mut region);
            assert_eq!(
                region
                    .entities
                    .iter_public()
                    .filter(|row| {
                        matches!(&row.kind, mc_bamboo_blocks::entity::KindPublic::Item { stack, .. } if stack.item == items::LEAD)
                    })
                    .count(),
                usize::from(name == "leash")
            );
            flush_events(&mut region);
        }
        "logout" => {
            use mc_bamboo_blocks::archive::tag::field;
            let saved = riding::root_vehicle_save(&region, PLAYER).unwrap();
            let root = field(&saved, "Entity").unwrap();
            assert!(field(root, "Passengers").is_some());
            riding::unload_player_vehicle(&mut region, PLAYER);
            crate::ender_pearl::remove_on_leave(&mut region, PLAYER);
            entity_sync::on_leave(&mut region, PLAYER);
            region.remove_player(PLAYER);
        }
        "chunk" | "chunk_reentry" => {
            unload(&mut region, name == "chunk_reentry");
            steps.push(capture.take(&mut region));
        }
        _ => unreachable!(),
    }
    steps.push(capture.take(&mut region));
    if name.starts_with("leash") {
        flush_events(&mut region);
    } else {
        sync(&mut region);
    }
    steps.push(capture.take(&mut region));
    if !matches!(
        name,
        "death" | "peaceful" | "despawn_far" | "leash" | "leash_no_drop"
    ) {
        // 命令和卸载发生在驱动外，再过一轮确认两种驱动都不会重复移除。
        // Commands and unloads happen outside the driver. Check the next pass for duplicates.
        tick(&mut region);
        sync(&mut region);
        use mc_bamboo_data::packets::play::clientbound;
        use mc_bamboo_protocol::codec::Reader;
        assert!(
            capture
                .take(&mut region)
                .iter()
                .all(|body| Reader::new(body).varint().unwrap() != clientbound::REMOVE_ENTITIES)
        );
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    steps
}

/// 登记和注销用带符号的编号表示。返回存盘 UUID 的低位及离线、下一刻各自的包。
/// Signed ids encode registration and deregistration. Collect the saved UUID
/// suffixes and the packets on logout and on the following tick.
pub fn replay_pearl_logout(operations: &[i32], threads: usize) -> (Vec<i32>, Vec<Vec<Vec<u8>>>) {
    use crate::ender_pearl;
    let (mut region, capture) = scene();
    let at = Vec3::new(2.5, -60.0, 0.5);
    region.insert_player(Player::new(
        PLAYER,
        Uuid::from_u128(2),
        "Thrower".into(),
        GameMode::Survival,
        ClientInformation::default(),
        at,
    ));
    for &op in operations {
        if op < 0 {
            ender_pearl::unregister(&mut region, 2u128.to_be_bytes(), -op);
        } else {
            ender_pearl::register(&mut region, PLAYER, op);
        }
    }
    let mut ids = region.players[&PLAYER].ender_pearls.to_vec();
    ids.sort_unstable();
    for uid in ids {
        let ids = region.entities.ids_handle();
        assert!(uid >= ids.peek());
        ids.allocate_many(uid - ids.peek());
        let shot = ThrownEgg::with_kind(
            &ItemStack::new(items::ENDER_PEARL, 1),
            ThrowableKind::EnderPearl,
        );
        let mut entity = Entity::new(EntityKind::Egg(Box::new(shot)), at);
        entity.set_uuid((uid as u128).to_be_bytes());
        assert_eq!(region.entities.spawn_row(entity.split()), uid);
    }
    sync(&mut region);
    assert!(!capture.take(&mut region).is_empty());
    crate::world::World::logout_pearls_in_scene(&mut region, PLAYER);
    let saved = crate::player_save::runtime_player_data(&region.players[&PLAYER])
        .ender_pearls
        .iter()
        .map(|tag| {
            let pearl = ender_pearl::read_tag(tag).unwrap();
            u128::from_be_bytes(pearl.row.public.uuid) as i32
        })
        .collect();
    let immediate = capture.take(&mut region);
    assert!(region.players[&PLAYER].ender_pearls.is_empty());
    assert_eq!(region.entities.iter_public().count(), 0);
    interaction::run_entity_ticks(threads, &mut region, None);
    sync(&mut region);
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    (saved, vec![immediate, capture.take(&mut region)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_protocol::packet::play::{EntityEvent, SetEntityLink};

    fn remove(id: i32) -> Vec<u8> {
        packet_body(&RemoveEntities { entity_ids: &[id] })
    }

    #[test]
    fn death_and_command_removals_precede_the_next_sync() {
        for threads in [0, 2] {
            for name in ["kill_item", "peaceful", "despawn_far", "kill_mount"] {
                assert_eq!(
                    replay_removal(name, threads),
                    [vec![remove(ROOT)], vec![]],
                    "{name} {threads}"
                );
            }
            let poof = packet_body(&EntityEvent {
                entity_id: ROOT,
                event: 60,
            });
            assert_eq!(
                replay_removal("death", threads),
                [vec![poof, remove(ROOT)], vec![]]
            );
            let empty = packet_body(&SetPassengers {
                vehicle: ROOT,
                passengers: &[],
            });
            assert_eq!(
                replay_removal("kill_rider", threads),
                [vec![remove(ROOT + 1)], vec![empty]]
            );
        }
    }

    #[test]
    fn saving_and_unpairing_pearls_share_bucket_and_chain_order() {
        let ops = [
            ROOT + 15,
            ROOT + 16,
            ROOT + 17,
            ROOT + 1,
            ROOT + 33,
            ROOT + 1,
            -(ROOT + 17),
            ROOT + 17,
            ROOT + 65536,
        ];
        let expected = [16, 1, 33, 17, 65536, 15].map(|delta| ROOT + delta);
        for threads in [0, 2] {
            let (tags, packets) = replay_pearl_logout(&ops, threads);
            assert_eq!(tags, expected);
            assert_eq!(packets, [expected.map(remove).to_vec(), Vec::new()]);
        }
    }

    #[test]
    fn leaving_world_unpairs_the_saved_tree_and_pearl_before_the_player() {
        use crate::world::tests::Harness;
        use mc_bamboo_data::packets::play::clientbound;
        use mc_bamboo_protocol::codec::Reader;

        for threads in [0, 2] {
            let mut server = Harness::new(2);
            server.set_entity_threads(threads);
            let viewer = server.join_and_settle("Observer");
            let rider = server.join_and_settle("Rider");
            let at = server.player(&rider).position();
            let boat = server.spawn_entity(Entity::boat(entity_type::OAK_BOAT, at));
            let child =
                server.spawn_entity(Entity::ground_item(at, ItemStack::new(items::GRAVEL, 3)));
            let mut shot = ThrownEgg::with_kind(
                &ItemStack::new(items::ENDER_PEARL, 1),
                ThrowableKind::EnderPearl,
            );
            shot.owner = Some(rider.id.0);
            shot.owner_uuid = Some(*rider.uuid.as_bytes());
            let pearl = server.spawn_entity(Entity::new(EntityKind::Egg(Box::new(shot)), at));
            let region = server.region();
            crate::ender_pearl::register(region, rider.id, pearl);
            {
                let (mut level, ticks) = region.block_level();
                assert!(mc_bamboo_blocks::World::new(&mut level, ticks).start_riding(child, boat));
            }
            assert!(riding::reattach_passenger(region, rider.id, boat));
            sync(region);
            region.links.flush();
            viewer.take_frames();
            server.leave(&rider);
            server.tick();
            let ids: Vec<_> = viewer
                .take_frames()
                .into_iter()
                .filter(|f| f.id == clientbound::REMOVE_ENTITIES)
                .map(|frame| {
                    let mut reader = Reader::new(&frame.body);
                    assert_eq!(reader.varint().unwrap(), 1);
                    reader.varint().unwrap()
                })
                .collect();
            assert_eq!(ids, [child, boat, pearl, rider.id.0]);
        }
    }

    #[test]
    fn unloading_unpairs_in_section_or_passenger_order() {
        for threads in [0, 2] {
            assert_eq!(
                replay_removal("chunk", threads),
                [vec![remove(ROOT), remove(ROOT + 1)], vec![], vec![]]
            );
            assert_eq!(
                replay_removal("chunk_reentry", threads),
                [vec![remove(ROOT + 1), remove(ROOT)], vec![], vec![]]
            );
            assert_eq!(
                replay_removal("logout", threads),
                [
                    vec![
                        remove(ROOT + 1),
                        remove(ROOT),
                        remove(ROOT + 2),
                        remove(PLAYER.0)
                    ],
                    vec![]
                ]
            );
        }
    }

    #[test]
    fn changed_dimension_reconnects_at_leash_tick_and_destroyed_holder_drops_lead() {
        for threads in [0, 2] {
            let unlink = packet_body(&SetEntityLink {
                source_id: ROOT + 1,
                dest_id: 0,
            });
            for name in ["leash", "leash_no_drop"] {
                assert_eq!(
                    replay_removal(name, threads),
                    [vec![remove(ROOT)], vec![unlink.clone()], vec![]]
                );
            }
            for name in ["transfer_boat", "transfer_cow"] {
                let steps = replay_removal(name, threads);
                let link = packet_body(&SetEntityLink {
                    source_id: ROOT,
                    dest_id: 2,
                });
                assert_eq!(steps[0], [remove(ROOT)]);
                assert!(!steps[1].contains(&link));
                assert!(steps[2].is_empty());
                assert_eq!(steps[3], [link]);
            }
        }
    }
}
