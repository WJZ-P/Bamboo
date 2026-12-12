//! 独立服调试订阅。 / Dedicated server debug subscriptions.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use mc_bamboo_blocks::{
    behaviour::machines::beehive_entity::{self, BeehiveEntity},
    game_event::registry::{DebugEvent as Recorded, ListenerRef},
    state::LEVEL_HONEY,
};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    codec::{write_block_pos, write_bool, write_f64, write_varint},
    packet::play::{
        DebugBlockValue, DebugChunkValue, DebugEntityValue, DebugEvent, DebugSample,
        DebugSubscription as Channel, DebugSubscriptions, DebugUpdate,
    },
};

use crate::{inbound::PlayerId, links::Links, region::Region};

mod entities;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TickTimes {
    pub(crate) full: Duration,
    pub(crate) busy: Duration,
}

impl TickTimes {
    fn sample(self) -> DebugSample {
        // 主控在两刻之间只等待节拍，没有独立的任务队列。
        // The master only paces between ticks, with no separate scheduled task queue.
        let full = self.full.as_nanos().min(i64::MAX as u128) as i64;
        let busy = self.busy.as_nanos().min(full as u128) as i64;
        DebugSample([full, busy, 0, full - busy])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Block(BlockPos),
    Chunk(ChunkPos),
    Entity(i32),
}

impl Target {
    fn tracked(self, region: &Region, id: PlayerId) -> bool {
        match self {
            Self::Block(pos) => region.players[&id].chunks.is_chunk_tracked(pos.chunk()),
            Self::Chunk(pos) => region.players[&id].chunks.is_chunk_tracked(pos),
            Self::Entity(entity) => region
                .entity_tracking
                .tracking_players(entity)
                .any(|p| p == id),
        }
    }

    fn send(self, links: &mut Links, id: PlayerId, channel: Channel, value: Option<&[u8]>) {
        let update = DebugUpdate(channel, value);
        match self {
            Self::Block(pos) => links.send(id, &DebugBlockValue(pos, update)),
            Self::Chunk(pos) => links.send(id, &DebugChunkValue(pos, update)),
            Self::Entity(entity) => links.send(id, &DebugEntityValue(entity, update)),
        }
    }
}

#[derive(Default)]
pub(crate) struct Values {
    values: HashMap<(Channel, Target), Vec<u8>>,
}

impl Values {
    fn add(&mut self, channel: Channel, target: Target, value: Vec<u8>) {
        self.values.insert((channel, target), value);
    }
}

pub(crate) fn activate(region: &mut Region, channels: DebugSubscriptions) {
    if channels.is_empty() {
        region.game_event_listeners.debug = None;
        return;
    }
    let debug = region
        .game_event_listeners
        .debug
        .get_or_insert_with(Default::default);
    debug.paths = channels.contains(Channel::EntityPaths);
    debug.neighbors = channels.contains(Channel::NeighborUpdates);
    debug.game = channels.contains(Channel::GameEvents);
    debug.listeners = channels.contains(Channel::GameEventListeners);
    debug.intersections = channels.contains(Channel::EntityBlockIntersections);
}

pub(crate) fn synchronize(region: &mut Region) {
    let Some(mut events) = region.game_event_listeners.debug.take() else {
        return;
    };
    let subscribers: Vec<_> = region
        .players
        .iter()
        .filter_map(|(&id, player)| {
            (player.is_op && !player.debug_subscriptions.is_empty())
                .then_some((id, player.debug_subscriptions))
        })
        .collect();
    for (id, channels) in subscribers {
        if channels.contains(Channel::TickTime) {
            region.links.send(id, &region.global.tick_sample.sample());
        }
        let mut current = Values::default();
        chunks(region, id, channels, &mut current);
        entities::collect(region, id, channels, &mut current);
        let mut last = region
            .players
            .get_mut(&id)
            .and_then(|p| p.debug_values.take())
            .unwrap_or_default();
        for (&(channel, target), bytes) in &current.values {
            if last.values.get(&(channel, target)) != Some(bytes) {
                target.send(&mut region.links, id, channel, Some(bytes));
            }
        }
        for &(channel, target) in last.values.keys() {
            if channels.contains(channel)
                && !current.values.contains_key(&(channel, target))
                && target.tracked(region, id)
            {
                target.send(&mut region.links, id, channel, None);
            }
        }
        *last = current;
        if let Some(player) = region.players.get_mut(&id) {
            player.debug_values = Some(last);
        }
        for &event in &events.pending {
            send_event(region, id, channels, event);
        }
    }
    events.pending.clear();
    region.game_event_listeners.debug = Some(events);
}

fn send_event(region: &mut Region, id: PlayerId, channels: DebugSubscriptions, event: Recorded) {
    let mut bytes = Vec::new();
    let (channel, target) = match event {
        Recorded::Neighbor(pos) => {
            write_block_pos(&mut bytes, pos);
            (Channel::NeighborUpdates, Target::Block(pos))
        }
        Recorded::Game(event, source) => {
            write_varint(&mut bytes, i32::from(event.id()));
            for coord in [source.x, source.y, source.z] {
                write_f64(&mut bytes, coord);
            }
            (
                Channel::GameEvents,
                Target::Block(BlockPos::containing(source)),
            )
        }
        Recorded::Intersection(pos, kind) => {
            bytes.push(kind);
            (Channel::EntityBlockIntersections, Target::Block(pos))
        }
        Recorded::Listener(listener) => {
            let (target, radius) = match listener {
                ListenerRef::BlockEntity(pos) => (
                    Target::Block(pos),
                    region
                        .block_entities
                        .find_dyn(pos)
                        .and_then(|be| be.listener_radius()),
                ),
                ListenerRef::Entity(uid) => (
                    Target::Entity(uid),
                    region
                        .entities
                        .get(uid)
                        .and_then(|e| Some(e.kind.mob()?.entity_listener.as_ref()?.radius)),
                ),
            };
            let Some(radius) = radius else { return };
            write_varint(&mut bytes, radius);
            (Channel::GameEventListeners, target)
        }
    };
    if channels.contains(channel) && target.tracked(region, id) {
        if matches!(channel, Channel::NeighborUpdates | Channel::GameEvents) {
            region.links.send(id, &DebugEvent(channel, &bytes));
        } else {
            target.send(&mut region.links, id, channel, Some(&bytes));
        }
    }
}

fn chunks(region: &mut Region, id: PlayerId, channels: DebugSubscriptions, current: &mut Values) {
    use Channel::*;
    let tracker = &region.players[&id].chunks;
    if channels.contains(BeeHives) {
        let mut hives = Vec::new();
        region.block_entities.visit(|pos, be| {
            if tracker.is_chunk_tracked(pos.chunk())
                && let Some(hive) = be.as_any().downcast_ref::<BeehiveEntity>()
            {
                hives.push((pos, hive.occupant_count()));
            }
        });
        if !hives.is_empty() {
            let (mut level, ticks) = region.block_level();
            let world = mc_bamboo_blocks::World::new(&mut level, ticks);
            for (pos, bees) in hives {
                let state = world.block_state(pos);
                let mut bytes = Vec::new();
                write_varint(&mut bytes, state.block_id() as i32);
                write_varint(&mut bytes, bees as i32);
                write_varint(&mut bytes, state.try_get(LEVEL_HONEY).unwrap_or_default());
                write_bool(&mut bytes, beehive_entity::is_sedated(&world, pos));
                current.add(BeeHives, Target::Block(pos), bytes);
            }
        }
    }
    if ![Raids, Structures, Pois, VillageSections]
        .into_iter()
        .any(|c| channels.contains(c))
    {
        return;
    }
    let tracker = &region.players[&id].chunks;
    let Some(view) = tracker.view() else { return };
    let mut villages = HashSet::new();
    for chunk in view.chunks().filter(|&pos| !tracker.is_pending(pos)) {
        if channels.contains(Raids) {
            let centers = region
                .raids
                .raids
                .values()
                .map(|raid| raid.center)
                .filter(|p| p.chunk() == chunk);
            let mut bytes = Vec::new();
            write_varint(&mut bytes, centers.clone().count() as i32);
            for pos in centers {
                write_block_pos(&mut bytes, pos);
            }
            current.add(Raids, Target::Chunk(chunk), bytes);
        }
        if channels.contains(Structures)
            && region.chunks.is_loaded(chunk)
            && let Some(tag) = &region.chunks.chunk(chunk).archive().structures
            && let Some(bytes) = structures(tag)
        {
            current.add(Structures, Target::Chunk(chunk), bytes);
        }
        if channels.contains(Pois) || channels.contains(VillageSections) {
            for (y, section) in region.poi.column_sections(chunk) {
                if channels.contains(Pois) {
                    for poi in section.records() {
                        let mut bytes = Vec::new();
                        write_block_pos(&mut bytes, poi.pos);
                        write_varint(&mut bytes, i32::from(poi.kind));
                        write_varint(&mut bytes, poi.free_tickets);
                        current.add(Pois, Target::Block(poi.pos), bytes);
                    }
                }
                if channels.contains(VillageSections) && section.records().next().is_some() {
                    for x in chunk.x - 1..=chunk.x + 1 {
                        for z in chunk.z - 1..=chunk.z + 1 {
                            for sy in y - 1..=y + 1 {
                                villages.insert(BlockPos::new(
                                    (x << 4) + 8,
                                    (sy << 4) + 8,
                                    (z << 4) + 8,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    for pos in villages {
        if region.poi.is_close_to_village(pos, 1) {
            current.add(VillageSections, Target::Block(pos), Vec::new());
        }
    }
}

fn structures(tag: &Tag) -> Option<Vec<u8>> {
    let Tag::Compound(fields) = tag else {
        return None;
    };
    let (_, Tag::Compound(starts)) = fields.iter().find(|(name, _)| name == "starts")? else {
        return None;
    };
    let mut boxes = Vec::new();
    for (name, _) in starts {
        let key = if name.contains(':') {
            name.clone()
        } else {
            format!("minecraft:{name}")
        };
        if let Some(start) = crate::worldgen_structures::start_boxes_from_tag(tag, &key) {
            boxes.push((
                crate::structure_spawn::whole_box(&key, start.union),
                start.pieces,
            ));
        }
    }
    if boxes.is_empty() {
        return None;
    }
    let mut bytes = Vec::new();
    write_varint(&mut bytes, boxes.len() as i32);
    for (outer, pieces) in boxes {
        write_box(&mut bytes, outer);
        write_varint(&mut bytes, pieces.len() as i32);
        for (index, piece) in pieces.into_iter().enumerate() {
            write_box(&mut bytes, piece);
            write_bool(&mut bytes, index == 0);
        }
    }
    Some(bytes)
}

fn write_box(bytes: &mut Vec<u8>, [x, y, z, x2, y2, z2]: [i32; 6]) {
    write_block_pos(bytes, BlockPos::new(x, y, z));
    write_block_pos(bytes, BlockPos::new(x2, y2, z2));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::tests::{Client, Frame, Harness};
    use mc_bamboo_blocks::{
        BlockState, World, entity::Entity, game_event::GameEvent, world::UPDATE_ALL,
    };
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, packets::play::clientbound::*, poi::poi_type_id};
    use mc_bamboo_protocol::packet::play::PlayRequest;

    fn request(server: &Harness, client: &Client, ids: &[u8]) {
        let mut payload = vec![23, ids.len() as u8];
        payload.extend_from_slice(ids);
        server.request(client, PlayRequest::decode(&payload).unwrap());
    }

    fn debug(client: &Client) -> Vec<Frame> {
        client
            .take_frames()
            .into_iter()
            .filter(|f| (26..=30).contains(&f.id))
            .collect()
    }

    fn op(server: &mut Harness, client: &Client, enabled: bool) {
        server.region().players.get_mut(&client.id).unwrap().is_op = enabled;
    }

    #[test]
    fn debug_op_gate_rechecks_retained_requests_and_replaces_the_set() {
        let mut server = Harness::new_loaded(2);
        let client = server.join_and_settle("Kitten");
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.permission_level = 4;
        player.is_op = false;
        request(&server, &client, &[0, 11, 0]);
        server.tick();
        assert!(debug(&client).is_empty());
        assert!(server.region().game_event_listeners.debug.is_none());
        op(&mut server, &client, true);
        server.tick();
        let packets = debug(&client);
        assert_eq!(packets.iter().filter(|p| p.id == DEBUG_SAMPLE).count(), 1);
        assert!(
            packets
                .iter()
                .any(|p| p.id == DEBUG_CHUNK_VALUE && p.body == [0, 0, 0, 0, 0, 0, 0, 0, 11, 1, 0])
        );
        server.tick();
        assert_eq!(
            debug(&client).iter().map(|p| p.id).collect::<Vec<_>>(),
            [DEBUG_SAMPLE]
        );
        op(&mut server, &client, false);
        server.tick();
        assert!(debug(&client).is_empty());
        op(&mut server, &client, true);
        server.tick();
        assert!(debug(&client).iter().any(|p| p.id == DEBUG_CHUNK_VALUE));
        request(&server, &client, &[]);
        server.tick();
        assert!(debug(&client).is_empty());
        assert!(server.region().game_event_listeners.debug.is_none());
        assert!(server.player(&client).debug_values.is_none());
        let sample = TickTimes {
            full: Duration::from_nanos(50),
            busy: Duration::from_nanos(8),
        }
        .sample();
        assert_eq!(sample.0, [50, 8, 0, 42]);
    }

    #[test]
    fn debug_brains_breezes_and_bees_only_reach_entity_trackers() {
        use mc_bamboo_blocks::entity::mob::MobType;
        let mut server = Harness::new_loaded(2);
        let client = server.join_and_settle("Kitten");
        op(&mut server, &client, true);
        request(&server, &client, &[1, 2, 3]);
        let mut spawn =
            |kind, x| server.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, -60., 4.5)));
        let bee = spawn(MobType::Bee, 3.5);
        let villager = spawn(MobType::Villager, 5.5);
        let breeze = spawn(MobType::Breeze, 9.5);
        let far = spawn(MobType::Bee, 150.5);
        server.tick();
        let packets = debug(&client);
        let read = |uid, channel| {
            packets.iter().find_map(|p| {
                if p.id != DEBUG_ENTITY_VALUE {
                    return None;
                }
                let mut r = mc_bamboo_protocol::codec::Reader::new(&p.body);
                (r.varint() == Ok(uid) && r.varint() == Ok(channel) && r.bool() == Ok(true))
                    .then_some(r)
            })
        };
        assert!(read(far, 1).is_none());
        let mut bee_data = read(bee, 1).unwrap();
        assert_eq!(bee_data.bool(), Ok(false));
        assert_eq!(bee_data.bool(), Ok(false));
        assert_eq!(bee_data.varint(), Ok(0));
        assert_eq!(bee_data.varint(), Ok(0));
        let mut brain = read(villager, 2).unwrap();
        assert!(!brain.string(255).unwrap().is_empty());
        assert_eq!(brain.string(255).unwrap(), "minecraft:none");
        assert_eq!(brain.i32(), Ok(0));
        assert_eq!(brain.f32(), Ok(20.));
        assert_eq!(brain.f32(), Ok(20.));
        assert_eq!(brain.string(255).unwrap(), "");
        assert_eq!(brain.bool(), Ok(false));
        assert_eq!(brain.i32(), Ok(-1));
        let mut breeze_data = read(breeze, 3).unwrap();
        assert_eq!(breeze_data.bool(), Ok(false));
        assert_eq!(breeze_data.bool(), Ok(false));
    }

    #[test]
    fn debug_values_follow_tracking_and_remove_pois() {
        let mut server = Harness::new_loaded(2);
        let client = server.join_and_settle("Kitten");
        let other = server.join_and_settle("Other");
        op(&mut server, &client, true);
        op(&mut server, &other, true);
        request(
            &server,
            &client,
            &[1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 13, 14, 15],
        );
        server.tick();
        client.discard_frames();
        let cow = server.spawn_entity(Entity::cow(Vec3::new(4.5, -60., 4.5)));
        let hive = BlockPos::new(2, -60, 2);
        let sensor = hive.offset(2, 0, 0);
        let poi = hive.offset(4, 0, 0);
        let home = poi_type_id("home").unwrap();
        {
            let (mut level, ticks) = server.region().block_level();
            let mut world = World::new(&mut level, ticks);
            world.game_event_at_block(GameEvent::BlockDeactivate, hive, None, None);
            assert!(world.set_block(hive, BlockState(blocks::BEEHIVE), UPDATE_ALL));
            assert!(world.set_block(sensor, BlockState(blocks::SCULK_SENSOR), UPDATE_ALL));
            world.game_event_at_block(GameEvent::BlockActivate, hive, None, None);
            let _ = world.drain_effects();
        }
        assert!(server.region().poi.add(poi, home));
        server.tick();
        let packets = debug(&client);
        assert!(debug(&other).is_empty());
        let has_block = |pos: BlockPos, channel: u8| {
            packets.iter().any(|p| {
                p.id == DEBUG_BLOCK_VALUE
                    && p.body[..8] == pos.pack().to_be_bytes()
                    && p.body[8..10] == [channel, 1]
            })
        };
        assert!(has_block(hive, 7));
        assert!(has_block(sensor, 13));
        assert!(has_block(poi, 8));
        assert!(
            packets
                .iter()
                .any(|p| p.id == DEBUG_BLOCK_VALUE && p.body[8..] == [6, 1, 2])
        );
        assert!(packets.iter().any(|p| p.id == DEBUG_ENTITY_VALUE && {
            let mut r = mc_bamboo_protocol::codec::Reader::new(&p.body);
            r.varint() == Ok(cow)
                && r.varint() == Ok(4)
                && r.bool() == Ok(true)
                && r.varint().unwrap() > 0
        }));
        assert!(packets.iter().any(|p| p.id == DEBUG_EVENT
            && p.body[0] == 14
            && p.body[1..] == hive.above().pack().to_be_bytes()));
        let event = |e: GameEvent| {
            packets
                .iter()
                .any(|p| p.id == DEBUG_EVENT && p.body[..2] == [15, e.id()] && p.body.len() == 26)
        };
        assert!(event(GameEvent::BlockActivate));
        assert!(!event(GameEvent::BlockDeactivate));
        assert_eq!(
            server
                .region()
                .poi
                .take(|ty| ty == home, |_, p| p == poi, poi, 1),
            Some(poi)
        );
        server.tick();
        let packets = debug(&client);
        assert!(packets.iter().any(|p| p.id == DEBUG_BLOCK_VALUE
            && p.body[..8] == poi.pack().to_be_bytes()
            && p.body[8..10] == [8, 1]
            && p.body.last() == Some(&0)));
        let village = BlockPos::new(8, -56, 8);
        assert!(packets.iter().any(|p| p.id == DEBUG_BLOCK_VALUE
            && p.body[..8] == village.pack().to_be_bytes()
            && p.body[8..] == [10, 1]));
        assert!(server.region().poi.remove(poi));
        server.tick();
        let packets = debug(&client);
        assert!(packets.iter().any(|p| p.id == DEBUG_BLOCK_VALUE
            && p.body[..8] == village.pack().to_be_bytes()
            && p.body[8..] == [10, 0]));
        assert!(packets.iter().any(|p| p.id == DEBUG_BLOCK_VALUE
            && p.body[..8] == poi.pack().to_be_bytes()
            && p.body[8..] == [8, 0]));
        assert!(
            !packets
                .iter()
                .any(|p| p.id == DEBUG_BLOCK_VALUE && p.body[8] == 7)
        );
    }
}

#[cfg(test)]
#[test]
fn debug_structure_highlights_only_the_first_piece() {
    use mc_bamboo_worldgen::structure::{BoundingBox, SavePiece, SaveStart, structures_tag};
    let piece = |x| SavePiece {
        id: "minecraft:msroom".into(),
        bb: BoundingBox {
            min_x: x,
            min_y: 60,
            min_z: 0,
            max_x: x + 3,
            max_y: 66,
            max_z: 5,
        },
        orientation: -1,
        gen_depth: 0,
        extras: vec![],
    };
    let start = SaveStart {
        structure: "minecraft:mineshaft".into(),
        chunk_x: 0,
        chunk_z: 0,
        references: 0,
        children: vec![piece(0), piece(4)],
    };
    let tag = structures_tag(
        &[(start.structure.clone(), start)].into(),
        &Default::default(),
    );
    let bytes = structures(&tag).unwrap();
    let mut reader = mc_bamboo_protocol::codec::Reader::new(&bytes);
    assert_eq!(reader.varint(), Ok(1));
    assert_eq!(reader.block_pos(), Ok(BlockPos::new(0, 60, 0)));
    assert_eq!(reader.block_pos(), Ok(BlockPos::new(7, 66, 5)));
    assert_eq!(reader.varint(), Ok(2));
    for x in [0, 4] {
        assert_eq!(reader.block_pos(), Ok(BlockPos::new(x, 60, 0)));
        assert_eq!(reader.block_pos(), Ok(BlockPos::new(x + 3, 66, 5)));
        assert_eq!(reader.bool(), Ok(x == 0));
    }
}
