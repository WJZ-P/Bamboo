//! 合并及下落方块落地时分别采集实体阶段和紧随其后的跟踪同步发给同一观察者的全部包。
//! 也可按完整岛刻记录移动、距离判定与拾取。
//! Record immediate and subsequent tracking packets or a whole island tick for one viewer.

use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::entity::{Entity, EntityKind, EntityStore, FIRST_ENTITY_ID};
use mc_bamboo_data::items;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

#[cfg(test)]
mod churn;
mod nether;
mod removal;
mod samples;
pub use nether::{NetherSand, replay_nether_sand};
pub use removal::{replay_pearl_logout, replay_removal};

use super::*;
use crate::{inbound::PlayerSink, interaction, outgoing::Outgoing};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Capture {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

impl Capture {
    fn take(&self, region: &mut Region) -> Vec<Vec<u8>> {
        use mc_bamboo_protocol::frame::{MAX_FRAME_LEN, find_frame};
        region.links.flush();
        let bytes = std::mem::take(&mut *self.0.lock().unwrap());
        let mut rest = bytes.as_slice();
        let mut packets = Vec::new();
        while !rest.is_empty() {
            let frame = find_frame(rest, MAX_FRAME_LEN).unwrap().unwrap();
            let end = frame.header_len + frame.payload_len;
            packets.push(rest[frame.header_len..end].to_vec());
            rest = &rest[end..];
        }
        packets
    }
}

fn scene() -> (Region, Capture) {
    let mut region = Region::new(2, 20, false);
    region.entities = EntityStore::with_next_id(FIRST_ENTITY_ID);
    let id = PlayerId(1);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    region.insert_player(Player::new(
        id,
        Uuid::from_u128(1),
        "Viewer".into(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(14.5, -60.0, 0.5),
    ));
    region.set_player_view_for_test(id, ChunkPos::new(0, 0), 2);
    (region, capture)
}

/// 这一刻直接发出的包、下一次同步包和两堆剩余数量，-1 表示已离表。
/// Direct packets, next sync packets and remaining counts, with -1 for an absent row.
#[derive(Debug)]
pub struct MergeStep {
    /// 实体阶段发出的包。 / Packets from the entity phase.
    pub immediate: Vec<Vec<u8>>,
    /// 随后跟踪同步的包。 / Packets from the subsequent tracking pass.
    pub sync: Vec<Vec<u8>>,
    /// 按编号升序的数量。 / Counts in ascending id order.
    pub counts: [i32; 2],
}

/// 第 2 刻由大编号实体发起合并。经验球的编号差必须是 40 的倍数。
/// The higher id merges on tick two. Orb ids must differ by a multiple of 40.
pub fn replay(orb: bool, threads: usize) -> Vec<MergeStep> {
    let (mut region, capture) = scene();
    let ids = [1, 2].map(|count| {
        let at = Vec3::new(2.5, -60.0, 0.5);
        let mut entity = if orb {
            if count == 2 {
                region.entities.ids_handle().allocate_many(39);
            }
            Entity::experience_orb(at, 7)
        } else {
            Entity::ground_item(at, ItemStack::new(items::GRAVEL, count))
        };
        entity.on_ground = true;
        entity.tick_count = match (orb, count) {
            (true, 1) => 1,
            (true, _) => 19,
            (false, 1) => 0,
            (false, _) => 38,
        };
        region.entities.spawn_row(entity.split())
    });
    sync(&mut region);
    capture.take(&mut region);
    let mut steps = Vec::new();
    for _ in 0..4 {
        interaction::run_entity_ticks(threads, &mut region, None);
        let immediate = capture.take(&mut region);
        let counts = ids.map(|id| match region.entities.get(id).map(|e| e.kind) {
            Some(EntityKind::ExperienceOrb(orb)) => orb.count,
            Some(EntityKind::Item(item)) => item.stack.count,
            _ => -1,
        });
        sync(&mut region);
        steps.push(MergeStep {
            immediate,
            sync: capture.take(&mut region),
            counts,
        });
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    steps
}

/// 沙子恰好落在地面上，收集本刻及随后同步发给原跟踪者的全部包。
/// Collect the original viewer's entire tick and following sync as sand lands.
pub fn replay_landing(threads: usize) -> Vec<Vec<u8>> {
    let (mut region, capture) = scene();
    let block = Entity::falling_block(
        BlockPos::new(2, -60, 0),
        BlockState(mc_bamboo_data::blocks::SAND),
    );
    region.entities.spawn_row(block.split());
    sync(&mut region);
    capture.take(&mut region);
    interaction::run_entity_ticks(threads, &mut region, None);
    let packets = capture.take(&mut region);
    sync(&mut region);
    assert!(capture.take(&mut region).is_empty());
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    packets
}

/// 同步点之间只改变位置或乘客。船的第 3 步是新观察者收到的三个配对包组。
/// Change only positions or riders between syncs. Boat step three pairs all three entities to a new viewer.
pub fn replay_tracking_stream(name: &str) -> Vec<Vec<Vec<u8>>> {
    if matches!(name, "transfer_rider_first" | "transfer_vehicle_first") {
        return samples::ridden_transfer(name == "transfer_rider_first");
    }
    if matches!(name, "vehicle_only" | "passenger_only") {
        return samples::passenger_range(name == "vehicle_only");
    }
    if name.starts_with("attributes_") {
        return samples::attributes(name);
    }
    use mc_bamboo_blocks::{World, entity::hooks::RideReason};
    use mc_bamboo_data::{blocks, registries::entity_type};

    let (mut region, capture) = scene();
    let pos = BlockPos::new(2, -28, 0);
    let at = Vec3::new(2.5, -28.0, 0.5);
    let item = |kind| Entity::ground_item(at, ItemStack::new(kind, 1));
    let mut rows = vec![match name {
        "sand" => Entity::falling_block(pos, BlockState(blocks::SAND)),
        "tnt" => Entity::primed_tnt(at, 0.0),
        "boat" => Entity::boat(entity_type::OAK_BOAT, at),
        _ => item(items::GRAVEL),
    }];
    let boat = name == "boat";
    if boat {
        rows.extend([item(items::STONE), item(items::GRAVEL)]);
    }
    let ids: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(i, mut row)| {
            row.set_uuid(((FIRST_ENTITY_ID + i as i32) as u128).to_be_bytes());
            row.position = at;
            row.delta = Vec3::default();
            region.entities.spawn_row(row.split())
        })
        .collect();
    sync(&mut region);
    capture.take(&mut region);
    let mut steps = Vec::new();
    for step in 1..=if boat { 6 } else { 40 } {
        if boat {
            match step {
                1 | 2 => {
                    let (mut level, ticks) = region.block_level();
                    assert!(World::new(&mut level, ticks).start_riding_with_limit(
                        ids[3 - step],
                        ids[0],
                        2
                    ));
                }
                3 => {
                    let snapshots = ids
                        .iter()
                        .map(|&id| Snapshot::of(region.entities.public_at(id).unwrap()))
                        .collect::<Vec<_>>();
                    let index = PassengerIndex::of(&snapshots);
                    steps.push(
                        snapshots
                            .iter()
                            .flat_map(|s| {
                                region.entity_tracking.tracked[&s.id].pairing_packets_in(s, &index)
                            })
                            .collect(),
                    );
                    continue;
                }
                4 | 5 => crate::riding::entity_remove_vehicle(
                    &mut region,
                    ids[6 - step],
                    RideReason::Voluntary,
                ),
                _ => {}
            }
        } else if step == 20 || step == 40 {
            region
                .entities
                .with_mut(ids[0], |e| {
                    e.position.y = if step == 20 { -29.0 } else { -39.0 }
                })
                .unwrap();
        }
        sync(&mut region);
        steps.push(capture.take(&mut region));
    }
    steps
}

/// 同一推动面撞到两个展示框，记录方块实体阶段的移除次序。
/// Capture the removal order of two frames struck by one moving face during the block entity phase.
pub fn replay_piston_removals(threads: usize, reentered: bool) -> Vec<Vec<u8>> {
    use mc_bamboo_blocks::{PistonMoving, World, state::FACING};
    use mc_bamboo_data::{blocks, packets::play::clientbound};

    let (mut region, capture) = scene();
    let pos = BlockPos::new(2, -59, 0);
    let state = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::East);
    region.chunks.set_block(pos, state.0);
    let (mut level, ticks) = region.block_level();
    World::new(&mut level, ticks).set_block_entity(Box::new(PistonMoving::from_facts(
        pos,
        BlockState(blocks::STONE),
        Direction::East.id() as u8,
        true,
        false,
        0,
        0,
    )));
    let ids = [false, false].map(|glowing| {
        region
            .entities
            .spawn_row(Entity::item_frame(pos, Direction::East, glowing).split())
    });
    if reentered {
        for dx in [32.0, -32.0] {
            region
                .entities
                .with_mut(ids[0], |e| e.position.x += dx)
                .unwrap();
        }
    }
    sync(&mut region);
    capture.take(&mut region);
    region.advance_tick();
    interaction::run_entity_ticks(threads, &mut region, None);
    assert!(ids.iter().all(|&id| region.entity_tracking.has_viewers(id)));
    interaction::run_block_entity_ticks(&mut region);
    assert!(
        ids.iter()
            .all(|&id| region.entities.public_at(id).is_none())
    );
    let mut packets = capture.take(&mut region);
    // 破坏声和掉落物的配对不属于原展示框的跟踪流。
    // Breaking sounds and pairing of new drops are outside the original frames' tracking streams.
    packets.retain(|p| p[0] == clientbound::REMOVE_ENTITIES as u8);
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    packets
}

/// 穿过末地门并在同一刻落地，记录原处方块、发往末地的沙子数和原观察者收到的包。
/// Sweep through an end portal onto stone. Return the landing state, outgoing sand count and source packets.
pub fn replay_falling_portal(threads: usize) -> (u32, usize, Vec<Vec<u8>>) {
    use mc_bamboo_data::blocks;

    let (mut region, capture) = scene();
    let pos = BlockPos::new(2, -60, 0);
    region.chunks.set_block(pos.below(), blocks::STONE);
    region.chunks.set_block(pos.above(), blocks::END_PORTAL);
    let mut sand = Entity::falling_block(pos.offset(0, 3, 0), BlockState(blocks::SAND));
    sand.delta.y = -3.0;
    let id = region.entities.spawn_row(sand.split());
    sync(&mut region);
    assert!(!capture.take(&mut region).is_empty());
    interaction::run_entity_ticks(threads, &mut region, None);
    assert!(region.entities.public_at(id).is_none());
    let packets = capture.take(&mut region);
    sync(&mut region);
    assert!(capture.take(&mut region).is_empty());
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    let copies = region.dimension_departures.iter()
        .filter(|trip| trip.to == mc_bamboo_core::DimId::End)
        .flat_map(|trip| &trip.rows)
        .filter(|row| row.public.uid == id && !row.public.removed &&
            matches!(&row.public.kind, KindPublic::FallingBlock { state, .. } if state.is(blocks::SAND)))
        .count();
    (region.chunks.block(pos).unwrap(), copies, packets)
}

/// 从入站到刷出队列的一刻。 / One tick from inbound to flushing the queue.
#[derive(Debug, PartialEq, Eq)]
pub struct BoundaryStep {
    /// 入站时目标脚底的 Y 坐标原始位，目标已移除时为零。
    /// Raw feet Y at inbound, zero once the target is gone.
    pub y: i64,
    /// 空手攻击的距离检查。 / Empty-hand attack reach check.
    pub reach: bool,
    /// 观察者收到的目标实体包。 / Target entity packets at the observer.
    pub packets: Vec<Vec<u8>>,
}

/// 在配对后的同一个刻边界开始，按正式岛驱动顺序记录一个自由落体或延迟拾取场景。
/// Start at a paired tick boundary and capture a free fall or delayed pickup in live phase order.
pub fn replay_boundaries(name: &str, threads: usize, ticks: usize) -> Vec<BoundaryStep> {
    use mc_bamboo_data::packets::play::clientbound as packet;
    use mc_bamboo_protocol::codec::Reader;

    let (mut region, capture) = scene();
    let id = PlayerId(2);
    region.insert_player(Player::new(
        id,
        Uuid::from_u128(2),
        "Picker".into(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(2.5, -60.0, 0.5),
    ));
    let entity = if name == "range" {
        Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::ArmorStand,
            Vec3::new(2.5, -28.0, 0.5),
        )
    } else if name == "sand" {
        Entity::falling_block(
            BlockPos::new(2, -28, 0),
            BlockState(mc_bamboo_data::blocks::SAND),
        )
    } else {
        let mut item = Entity::ground_item(
            Vec3::new(2.5, if name == "delay" { -60.0 } else { -28.0 }, 0.5),
            ItemStack::new(items::GRAVEL, 1),
        );
        if name == "delay"
            && let EntityKind::Item(data) = &mut item.kind
        {
            data.pickup_delay = 2;
        }
        item
    };
    let target = region.entities.spawn_row(entity.split());
    sync(&mut region);
    capture.take(&mut region);
    let mut island = crate::island::Island::new(0, region, Default::default());
    island.entity_threads = threads;
    let mut steps = Vec::new();
    for _ in 0..ticks {
        let region = &island.region;
        let (y, reach) = region.entities.public_at(target).map_or((0, false), |row| {
            (
                row.position.y.to_bits() as i64,
                name == "range"
                    && crate::player_attack::check_reach(&region.players[&id], row.bounding_box()),
            )
        });
        crate::world::replay_island_tick(&mut island);
        let mut packets = capture.take(&mut island.region);
        // 完整岛刻还会同步玩家、时间、区块。只比本题唯一的非玩家实体。
        // A whole tick also sends players, time and chunks. Keep the sole non-player target.
        packets.retain(|bytes| {
            let mut input = Reader::new(bytes);
            match input.varint().unwrap() {
                packet::REMOVE_ENTITIES => {
                    let count = input.varint().unwrap();
                    (0..count).any(|_| input.varint().unwrap() == target)
                }
                packet::ADD_ENTITY
                | packet::ENTITY_POSITION_SYNC
                | packet::MOVE_ENTITY_POS
                | packet::MOVE_ENTITY_POS_ROT
                | packet::MOVE_ENTITY_ROT
                | packet::ROTATE_HEAD
                | packet::SET_ENTITY_DATA
                | packet::SET_ENTITY_MOTION
                | packet::SET_PASSENGERS
                | packet::TAKE_ITEM_ENTITY
                | packet::TELEPORT_ENTITY
                | packet::UPDATE_ATTRIBUTES => input.varint().unwrap() == target,
                _ => false,
            }
        });
        steps.push(BoundaryStep { y, reach, packets });
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shulker_lid_pushes_players_outward_only() {
        use mc_bamboo_blocks::entity::mob::{MobType, shulker::physical_peek};
        for threads in [0, 2] {
            let (mut region, _) = scene();
            let start = Vec3::new(1.5, -59.0, 0.5);
            for (id, mode) in [(2, GameMode::Survival), (3, GameMode::Spectator)] {
                region.insert_player(Player::new(
                    PlayerId(id),
                    Uuid::from_u128(id as u128),
                    format!("Rider{id}"),
                    mode,
                    ClientInformation::default(),
                    start,
                ));
            }
            let mut shell = Entity::by_mob_type(MobType::Shulker, Vec3::new(1.5, -60.0, 0.5));
            shell.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.shulker.peek = 100;
            });
            let uid = region.entities.spawn_row(shell.split());
            let mut peek = 0.0_f32;
            let mut expected = start.y;
            for tick in 0..40 {
                if tick == 20 {
                    region
                        .entities
                        .with_mut(uid, |e| e.with_mob(|_, mob| mob.shulker.peek = 0));
                }
                if tick < 20 {
                    let old = peek;
                    peek = (peek + 0.05).min(1.0);
                    expected += f64::from(physical_peek(peek) - physical_peek(old));
                }
                interaction::run_entity_ticks(threads, &mut region, None);
                assert_eq!(region.players[&PlayerId(3)].position(), start);
                assert_eq!(
                    region.players[&PlayerId(2)].position().y,
                    expected,
                    "{threads} {tick}"
                );
            }
            interaction::release_local_entity_pool();
        }
    }

    #[test]
    fn default_interpolation_uses_linear_relative_and_absolute_paths() {
        let relative = packet_body(&MoveEntityPos {
            entity_id: FIRST_ENTITY_ID,
            delta: VecDelta::Linear(PositionDelta {
                x: 0,
                y: -4096,
                z: 0,
            }),
            on_ground: false,
        });
        let absolute = packet_body(&EntityPositionSync {
            entity_id: FIRST_ENTITY_ID,
            path: PositionPath::Linear(Vec3::new(2.5, -39.0, 0.5)),
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
        });
        for name in ["item", "sand", "tnt"] {
            let packets = replay_tracking_stream(name);
            assert_eq!(packets[19], std::slice::from_ref(&relative), "{name}");
            assert_eq!(packets[39], std::slice::from_ref(&absolute), "{name}");
            assert_eq!(packets.iter().map(Vec::len).sum::<usize>(), 2);
        }
    }

    #[test]
    fn new_observer_gets_the_ordered_list_with_the_boat_and_each_passenger() {
        let packets = replay_tracking_stream("boat");
        let vehicle = FIRST_ENTITY_ID;
        let first = vehicle + 2;
        let second = vehicle + 1;
        let list = |passengers: &[i32]| {
            packet_body(&SetPassengers {
                vehicle,
                passengers,
            })
        };
        assert_eq!(packets[0], [list(&[first])]);
        let both = list(&[first, second]);
        assert_eq!(packets[1], std::slice::from_ref(&both));
        assert_eq!(packets[2].len(), 8);
        for index in [1, 4, 7] {
            assert_eq!(packets[2][index], both);
        }
        assert_eq!(packets[3], [list(&[second])]);
        assert_eq!(packets[4], [list(&[])]);
        assert!(packets[5].is_empty());
    }

    #[test]
    fn piston_removes_both_frames_during_the_push() {
        let removals = [FIRST_ENTITY_ID, FIRST_ENTITY_ID + 1]
            .map(|id| packet_body(&RemoveEntities { entity_ids: &[id] }));
        for threads in [0, 2] {
            assert_eq!(replay_piston_removals(threads, false), removals);
            let [first, second] = &removals;
            assert_eq!(
                replay_piston_removals(threads, true),
                [second.clone(), first.clone()]
            );
        }
    }

    #[test]
    fn falling_portal_keeps_source_landing_and_removes_once_with_both_drivers() {
        let result = replay_falling_portal(0);
        assert_eq!(result, replay_falling_portal(2));
        assert_eq!(result.0, mc_bamboo_data::blocks::SAND);
        let removal = packet_body(&RemoveEntities {
            entity_ids: &[FIRST_ENTITY_ID],
        });
        assert_eq!(result.1, 1);
        assert_eq!(result.2, [removal]);
    }

    #[test]
    fn falling_portal_keeps_the_pre_drag_copy_for_drops_and_return_trips() {
        use mc_bamboo_core::DimId;
        use mc_bamboo_data::blocks;
        for threads in [0, 2] {
            for (dim, air, cooldown) in [
                (DimId::Overworld, false, false),
                (DimId::Overworld, true, false),
                (DimId::End, false, false),
                (DimId::Overworld, false, true),
            ] {
                let (mut region, capture) = scene();
                region.dim = dim;
                region.facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
                let pos = BlockPos::new(2, -60, 0);
                if air {
                    region.chunks.set_block(pos.below(), blocks::AIR);
                } else {
                    region.chunks.set_block(pos, blocks::TORCH);
                }
                region.chunks.set_block(pos.above(), blocks::END_PORTAL);
                let mut sand = Entity::falling_block(pos.offset(0, 3, 0), BlockState(blocks::SAND));
                sand.delta.y = -3.0;
                sand.portal_cooldown = i32::from(cooldown);
                let id = region.entities.spawn_row(sand.split());
                sync(&mut region);
                capture.take(&mut region);
                interaction::run_entity_ticks(threads, &mut region, None);
                assert_eq!(
                    capture.take(&mut region),
                    [packet_body(&RemoveEntities { entity_ids: &[id] })]
                );
                assert_eq!(region.entities.iter().filter(|e| matches!(&e.kind, EntityKind::Item(i) if i.stack.item == items::SAND)).count(), usize::from(!air));
                assert_eq!(region.dimension_departures.len(), usize::from(!cooldown));
                if let Some(trip) = region.dimension_departures.pop() {
                    assert_eq!(
                        trip.to,
                        if dim == DimId::End {
                            DimId::Overworld
                        } else {
                            DimId::End
                        }
                    );
                    let copy = trip.rows.into_iter().next().unwrap().into_entity();
                    assert_eq!(copy.id, id);
                    assert_eq!(copy.portal_cooldown, 300);
                    assert!(
                        matches!(copy.kind, EntityKind::FallingBlock(data) if data.time == 1 && data.state.is(blocks::SAND))
                    );
                    assert_eq!(copy.delta.y, if air { -3.04 } else { 0.0 });
                }
            }
            if threads != 0 {
                interaction::release_local_entity_pool();
            }
        }
    }

    #[test]
    fn tick_boundaries_cover_motion_reach_and_pickup_with_both_drivers() {
        use mc_bamboo_data::packets::play::clientbound as packet;

        for (name, ticks) in [("range", 29), ("sand", 45), ("pickup", 45), ("delay", 4)] {
            let steps = replay_boundaries(name, 0, ticks);
            assert_eq!(steps, replay_boundaries(name, 2, ticks), "{name}");
            assert_eq!(steps.len(), ticks);
            if name == "range" {
                assert!(steps[..28].iter().all(|step| !step.reach));
                assert!(steps[28].reach);
                let speed = packet_body(&UpdateAttributes {
                    entity_id: FIRST_ENTITY_ID,
                    attributes: &[AttributeSnapshot {
                        attribute: mc_bamboo_data::registries::attribute::MOVEMENT_SPEED,
                        base: 0.7,
                        modifiers: &[],
                    }],
                });
                assert_eq!(steps[2].packets.last(), Some(&speed));
                assert_eq!(
                    steps
                        .iter()
                        .flat_map(|step| &step.packets)
                        .filter(|p| **p == speed)
                        .count(),
                    1
                );
            }
            if name == "sand" {
                assert_ne!(steps[19].y, steps[20].y);
                assert_eq!(steps[19].packets[1][0], packet::MOVE_ENTITY_POS as u8);
                assert_eq!(steps[39].packets[1][0], packet::ENTITY_POSITION_SYNC as u8);
            }
            if matches!(name, "pickup" | "delay") {
                let take = steps
                    .iter()
                    .filter(|s| {
                        s.packets
                            .first()
                            .is_some_and(|p| p[0] == packet::TAKE_ITEM_ENTITY as u8)
                    })
                    .collect::<Vec<_>>();
                assert_eq!(take.len(), 1);
                assert_eq!(take[0].packets[1][0], packet::REMOVE_ENTITIES as u8);
            }
        }
    }

    #[test]
    fn landing_updates_only_viewers_before_discard_and_anvil_event() {
        use mc_bamboo_data::blocks;
        use mc_bamboo_protocol::packet::play::LevelEvent;

        let pos = BlockPos::new(2, -60, 0);
        let removal = packet_body(&RemoveEntities {
            entity_ids: &[FIRST_ENTITY_ID],
        });
        for threads in [0, 2] {
            for (state, paired, cancelled) in [
                (blocks::ANVIL, true, false),
                (blocks::ANVIL, true, true),
                (blocks::SAND, false, false),
                (blocks::SAND, true, true),
                (blocks::WHITE_CONCRETE_POWDER, true, false),
            ] {
                let (mut region, capture) = scene();
                let mut entity = Entity::falling_block(pos, BlockState(state));
                if let EntityKind::FallingBlock(data) = &mut entity.kind {
                    data.cancel_drop = cancelled;
                }
                if state == blocks::WHITE_CONCRETE_POWDER {
                    region.chunks.set_block(pos, blocks::WATER);
                }
                region.entities.spawn_row(entity.split());
                if paired {
                    sync(&mut region);
                    assert!(!capture.take(&mut region).is_empty());
                }
                interaction::run_entity_ticks(threads, &mut region, None);
                let mut expected = Vec::new();
                if paired && !cancelled {
                    let update = BlockUpdate {
                        pos,
                        state: state as i32,
                    };
                    expected.push(packet_body(&update));
                    expected.push(packet_body(&AddTransientBlock(update)));
                }
                if paired {
                    expected.push(removal.clone());
                }
                if state == blocks::ANVIL {
                    expected.push(packet_body(&LevelEvent {
                        event: if cancelled { 1029 } else { 1031 },
                        pos,
                        data: 0,
                        global: false,
                    }));
                }
                assert_eq!(
                    capture.take(&mut region),
                    expected,
                    "threads={threads} state={state}"
                );
                sync(&mut region);
                assert!(capture.take(&mut region).is_empty());
                if state == blocks::WHITE_CONCRETE_POWDER {
                    assert_eq!(region.chunks.block(pos), Some(blocks::WHITE_CONCRETE));
                }
            }
            if threads != 0 {
                interaction::release_local_entity_pool();
            }
        }
    }

    #[test]
    fn merge_removes_an_already_ticked_item_before_sync_in_both_drivers() {
        for threads in [0, 2] {
            let steps = replay(false, threads);
            assert_eq!(steps[0].counts, [1, 2]);
            assert_eq!(steps[1].counts, [-1, 3]);
            assert_eq!(
                steps[1].immediate,
                [packet_body(&RemoveEntities {
                    entity_ids: &[FIRST_ENTITY_ID],
                })],
                "threads={threads}"
            );
            assert_eq!(
                steps[1].sync,
                [
                    packet_body(&SetEntityMotion {
                        entity_id: FIRST_ENTITY_ID + 1,
                        movement: Vec3::new(0.0, -0.04, 0.0),
                    }),
                    packet_body(&SetEntityData {
                        entity_id: FIRST_ENTITY_ID + 1,
                        items: &[EntityData::Item(ItemStack::new(items::GRAVEL, 3))],
                    })
                ]
            );
            for step in &steps[2..] {
                assert!(step.immediate.is_empty() && step.sync.is_empty());
            }
        }
    }

    #[test]
    fn pickup_ends_each_pairing_after_its_take_before_the_next_pickup() {
        let (mut region, capture) = scene();
        let at = Vec3::new(2.5, -60.0, 0.5);
        region.insert_player(Player::new(
            PlayerId(2),
            Uuid::from_u128(2),
            "Picker".into(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        let item = region
            .entities
            .spawn_row(Entity::ground_item(at, ItemStack::new(items::GRAVEL, 3)).split());
        let orb = region
            .entities
            .spawn_row(Entity::experience_orb(at, 1).split());
        sync(&mut region);
        capture.take(&mut region);
        crate::drops::pickup_before_entities(&mut region);
        assert_eq!(
            capture.take(&mut region),
            [
                packet_body(&TakeItemEntity {
                    item_id: item,
                    player_id: 2,
                    amount: 3
                }),
                packet_body(&RemoveEntities {
                    entity_ids: &[item]
                }),
                packet_body(&TakeItemEntity {
                    item_id: orb,
                    player_id: 2,
                    amount: 1
                }),
                packet_body(&RemoveEntities { entity_ids: &[orb] }),
            ]
        );
        sync(&mut region);
        assert!(capture.take(&mut region).is_empty());
    }

    #[test]
    fn mob_pickup_broadcasts_take_before_removal_in_both_drivers() {
        use mc_bamboo_blocks::entity::mob::MobType;
        for threads in [0, 2] {
            let (mut region, capture) = scene();
            let at = Vec3::new(2.5, -60.0, 0.5);
            let item = region
                .entities
                .spawn_row(Entity::ground_item(at, ItemStack::new(items::IRON_INGOT, 3)).split());
            let taker = region
                .entities
                .spawn_row(Entity::by_mob_type(MobType::Dolphin, at).split());
            sync(&mut region);
            capture.take(&mut region);
            interaction::run_entity_ticks(threads, &mut region, None);
            assert_eq!(
                capture.take(&mut region),
                [
                    packet_body(&TakeItemEntity {
                        item_id: item,
                        player_id: taker,
                        amount: 3,
                    }),
                    packet_body(&RemoveEntities {
                        entity_ids: &[item]
                    }),
                ],
                "threads={threads}"
            );
            assert!(region.entities.get(item).is_none());
            if threads != 0 {
                interaction::release_local_entity_pool();
            }
        }
    }

    #[test]
    fn a_discard_before_pairing_leaves_no_tracking_entry() {
        let (mut region, capture) = scene();
        let id = region
            .entities
            .spawn(Entity::experience_orb(Vec3::new(2.5, -60.0, 0.5), 1));
        region.entities.with_mut(id, Entity::discard);
        sync(&mut region);
        assert!(!region.entity_tracking.tracked.contains_key(&id));
        assert!(capture.take(&mut region).is_empty());
    }

    #[test]
    fn discard_preserves_preceding_events_and_departure_order() {
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource, MobEvent};
        use mc_bamboo_protocol::packet::play::EntityEvent;
        let (mut region, capture) = scene();
        let at = Vec3::new(2.5, -60.0, 0.5);
        let orb = region
            .entities
            .spawn_row(Entity::experience_orb(at, 1).split());
        let victim = region.entities.spawn_row(Entity::cow(at).split());
        sync(&mut region);
        capture.take(&mut region);
        let effects = {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.with_listed_entity_mut(victim, &mut |entity| {
                entity.kind.mob_mut().unwrap().events.push(MobEvent::Death);
                entity.discard();
            });
            assert!(world.hurt_mob(orb, DamageSource::environment(DamageKind::Generic), 10.0));
            assert!(world.entity(orb).is_none());
            world.into_effects()
        };
        interaction::send_effects(&mut region, None, &effects);
        assert_eq!(
            capture.take(&mut region),
            [
                packet_body(&EntityEvent {
                    entity_id: victim,
                    event: 3
                }),
                packet_body(&RemoveEntities {
                    entity_ids: &[victim]
                }),
                packet_body(&RemoveEntities { entity_ids: &[orb] }),
            ]
        );
        sync(&mut region);
        assert!(capture.take(&mut region).is_empty());
    }
}
