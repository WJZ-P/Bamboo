//! 地图同步原来的写法，只给测试对照：每个展示框、每名玩家从头做一遍，每个展示框发布一次。
//!
//! The straightforward map sync, for comparison in tests only: everything is
//! redone for every player of every frame, with one publish per frame.

use std::cell::Cell;

use super::*;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// 这条线程上改用原来的写法跑 `f`。 / Run `f` with the straightforward sync on this thread.
fn with_reference<T>(f: impl FnOnce() -> T) -> T {
    let outer = ENABLED.replace(true);
    let result = f();
    ENABLED.set(outer);
    result
}

pub(super) fn enabled() -> bool {
    ENABLED.get()
}

fn player_holds_map(player: &crate::player::Player, map_id: i32) -> bool {
    player
        .inventory
        .slots
        .iter()
        .skip(5)
        .any(|stack| is_map_item(stack.item) && stack_map_id(stack) == Some(map_id))
}

pub(super) fn apply_framed_map_tick(
    global: &mut Global,
    region: &mut Region,
    effect: FramedMapTickEffect,
) {
    for frame in &effect.frames {
        apply_frame(global, region, &effect, frame);
    }
}

fn apply_frame(
    global: &mut Global,
    region: &mut Region,
    effect: &FramedMapTickEffect,
    frame: &FramedMap,
) {
    if effect.island_players.is_empty() || global.maps().get(frame.map_id).is_none() {
        return;
    }
    let mut outgoing = Vec::new();
    {
        let online_ids: BTreeSet<PlayerId> = effect
            .island_players
            .iter()
            .copied()
            .filter(|id| region.players.contains_key(id))
            .collect();
        let retain_online = |player: PlayerId, global_online: &BTreeSet<PlayerId>| {
            online_ids.contains(&player) || global_online.contains(&player)
        };
        let all_online: BTreeSet<PlayerId> = region
            .players
            .keys()
            .copied()
            .filter(|&id| global.is_online(id))
            .collect();
        // 先收集当前仍在线的全服玩家集合（避免借用冲突）：单岛 / 裸 Region 单测里
        // `roster` 可能为空，所以与 `region.players` 并集判定在线。
        let mut live_holders: BTreeSet<PlayerId> = all_online;
        if let Some(existing) = global.maps().get(frame.map_id) {
            for h in &existing.carried_by {
                if global.is_online(h.player) {
                    live_holders.insert(h.player);
                }
            }
        }
        let Some(data) = global.maps_mut().get_mut(frame.map_id) else {
            return;
        };
        for &pid in &effect.island_players {
            let Some(player) = region.players.get(&pid) else {
                continue;
            };
            data.ensure_holding_player(player.id);
            if !player_holds_map(player, frame.map_id) {
                data.remove_decoration(&player.name);
            }
            // `frame != null` 时官方 `tickCarriedBy` 只清掉已离开世界的持有者，不踢非持有观察者。
            data.carried_by
                .retain(|h| retain_online(h.player, &live_holders));
            data.set_frame_marker(
                frame.pos,
                frame.rotation,
                frame.entity_id,
                Some(effect.game_time),
            );
            if let Some(decorations) = &frame.decorations {
                data.add_stack_decorations(decorations, effect.game_time);
            }
            if let Some(update) = data.get_update_packet(frame.map_id, player.id) {
                outgoing.push((player.id, update));
            }
        }
    }
    for (player, update) in &outgoing {
        let packet = update.as_packet();
        region.links.send(*player, &packet);
    }
    global.publish(region);
}

pub(super) fn apply_map_tick(global: &mut Global, region: &mut Region, effect: MapTickEffect) {
    let mut carriers: BTreeMap<i32, BTreeSet<PlayerId>> = BTreeMap::new();
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            carriers.entry(map_id).or_default().insert(p.id);
        }
    }

    // 1. 核销该岛已加载区块里消失的展示框标记。
    for (map_id, pos, entity_id) in effect.stale_frames {
        if let Some(data) = global.maps_mut().get_mut(map_id) {
            data.removed_from_frame(pos, entity_id);
        }
    }

    // 2. 刷新本岛玩家标记与手持采样步数 / 颜色增量。
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            if let Some(data) = global.maps_mut().get_mut(map_id) {
                data.tick_carried_by_player(
                    p.id,
                    &p.name,
                    p.x,
                    p.z,
                    p.yaw,
                    effect.game_time,
                    effect.dimension,
                );
            }
        }
        for (map_id, decorations) in &p.decorations {
            if let Some(data) = global.maps_mut().get_mut(*map_id) {
                data.add_stack_decorations(decorations, effect.game_time);
            }
        }
    }
    for &(player, map_id, step) in &effect.step_updates {
        if let Some(data) = global.maps_mut().get_mut(map_id) {
            data.holding_player_mut(player).step = step;
        }
    }
    for delta in &effect.color_updates {
        if let Some(data) = global.maps_mut().get_mut(delta.map_id)
            && !data.locked
        {
            for &(x, y, color) in &delta.pixels {
                data.update_color(usize::from(x), usize::from(y), color);
            }
        }
    }
    for (map_id, expected) in effect.stale_banners {
        if let Some(data) = global.maps_mut().get_mut(map_id)
            && !data.locked
        {
            let id = expected.id();
            if data.banner_markers.get(&id) == Some(&expected) {
                data.banner_markers.remove(&id);
                data.remove_decoration(&id);
                data.dirty = true;
            }
        }
    }

    // 3. 清理本岛不再持有地图的玩家（以及已离线玩家），绝不碰其他岛上仍在线的玩家。
    //    先只读筛出真的需要清理的地图，避免对无关地图做写时复制。
    let to_clean: Vec<i32> = global
        .maps()
        .maps
        .iter()
        .filter_map(|(&map_id, data)| {
            let map_carriers = carriers.get(&map_id);
            let needs_clean = data.carried_by.iter().any(|h| {
                let local = effect.island_players.contains_key(&h.player);
                if local {
                    !map_carriers.is_some_and(|c| c.contains(&h.player))
                } else {
                    !global.is_online(h.player)
                }
            }) || data.decorations.iter().any(|(k, _)| {
                effect
                    .island_players
                    .iter()
                    .any(|(pid, name)| name == k && !map_carriers.is_some_and(|c| c.contains(pid)))
            });
            needs_clean.then_some(map_id)
        })
        .collect();

    let no_carriers = BTreeSet::new();
    for map_id in to_clean {
        let map_carriers = carriers.get(&map_id).unwrap_or(&no_carriers);
        let framed_here = effect.framed_map_ids.contains(&map_id);
        let remote_online: BTreeSet<PlayerId> = global
            .maps()
            .get(map_id)
            .map(|data| {
                data.carried_by
                    .iter()
                    .map(|h| h.player)
                    .filter(|&pid| {
                        !effect.island_players.contains_key(&pid) && global.is_online(pid)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(data) = global.maps_mut().get_mut(map_id) else {
            continue;
        };
        if map_carriers.is_empty() && framed_here {
            data.carried_by.retain(|h| {
                effect.island_players.contains_key(&h.player) || remote_online.contains(&h.player)
            });
            for name in effect.island_players.values() {
                data.remove_decoration(name);
            }
        } else {
            let mut removed_local = Vec::new();
            data.carried_by.retain(|h| {
                if effect.island_players.contains_key(&h.player) {
                    if map_carriers.contains(&h.player) {
                        true
                    } else {
                        removed_local.push(h.player);
                        false
                    }
                } else {
                    remote_online.contains(&h.player)
                }
            });
            for pid in removed_local {
                if let Some(name) = effect.island_players.get(&pid) {
                    data.remove_decoration(name);
                }
            }
        }
    }

    // 4. 给本岛每名持有地图的玩家取一份脏补丁 / 标记包并发出（`ServerPlayer.synchronizeSpecialItemUpdates`）。
    let mut targets: BTreeSet<(PlayerId, i32)> = BTreeSet::new();
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            targets.insert((p.id, map_id));
        }
    }
    let mut outgoing = Vec::new();
    for (player, map_id) in targets {
        if let Some(data) = global.maps_mut().get_mut(map_id)
            && let Some(update) = data.get_update_packet(map_id, player)
        {
            outgoing.push((player, update));
        }
    }
    for (player, update) in &outgoing {
        let packet = update.as_packet();
        region.links.send(*player, &packet);
    }
    global.publish(region);
}

mod tests {
    use mc_bamboo_blocks::entity::{Entity, EntityKind};
    use mc_bamboo_core::Vec3;

    use super::*;
    use crate::{
        global_port::PortMode,
        world::tests::{Client, Frame, Harness, client_requesting},
    };

    const MAPS: i32 = 12;
    const FLOOR: i32 = -60;

    /// 同一串动作各走一遍的随机数。 / Random numbers replayed for both runs.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, limit: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % u64::from(limit)) as u32
        }
    }

    /// 自带标记的藏宝图：图内、图外、和玩家同名的各一个。
    ///
    /// A map stack with its own markers: one inside, one outside, one named
    /// like a player.
    fn treasure_map(map_id: i32) -> ItemStack {
        let marker = |x: f64| {
            Tag::Compound(vec![
                ("type".to_owned(), Tag::String("minecraft:red_x".into())),
                ("x".to_owned(), Tag::Double(x)),
                ("z".to_owned(), Tag::Double(4.0)),
                ("rotation".to_owned(), Tag::Float(180.0)),
            ])
        };
        let mut stack = make_filled_map(map_id);
        let mut patch = ComponentPatch::from_opaque(&stack).unwrap();
        patch.put(
            kinds::MAP_DECORATIONS,
            PatchEntry::Set(ComponentValue::MapDecorations(Tag::Compound(vec![
                ("+".to_owned(), marker(3.0)),
                ("far".to_owned(), marker(9000.0)),
                ("bot1".to_owned(), marker(-20.0)),
            ]))),
        );
        (stack.added, stack.removed) = patch.to_opaque();
        stack
    }

    struct Run {
        server: Harness,
        clients: Vec<Option<Client>>,
        frames: Vec<i32>,
        joined: usize,
    }

    impl Run {
        fn new(queued: bool) -> Self {
            let mut server = Harness::new_with_island_threads(3, true, 0);
            server.world.master.port_mode = if queued {
                PortMode::Queued
            } else {
                PortMode::Direct
            };
            let maps = server.world.master.global.maps_mut();
            for id in 0..MAPS {
                // 一半的图盖着展示框所在的地方，一半在很远的地方（展示框标记画不进去）；
                // 有的不跟踪位置，有的锁住了。
                // Half cover the frames, half are far away (their frame markers fall
                // outside); some do not track positions, some are locked.
                let x = if id % 2 == 0 { 0.0 } else { 5000.0 };
                let data = MapItemSavedData::create_fresh(
                    x,
                    0.0,
                    (id % 3) as i8,
                    id % 5 != 4,
                    id % 7 == 6,
                    "minecraft:overworld",
                );
                let data = if id % 4 == 3 { data.locked() } else { data };
                maps.insert(id, data);
            }
            maps.index = MapIndex::new(MAPS - 1);
            server.world.publish_global();
            Self {
                server,
                clients: Vec::new(),
                frames: Vec::new(),
                joined: 0,
            }
        }

        fn item(rng: &mut Rng) -> ItemStack {
            let id = rng.below(MAPS as u32) as i32;
            match rng.below(6) {
                0 => treasure_map(id),
                1 => ItemStack::empty(),
                _ => make_filled_map(id),
            }
        }

        fn act(&mut self, rng: &mut Rng) {
            let who = rng.below(self.clients.len().max(1) as u32) as usize;
            let client = self.clients.get(who).cloned().flatten();
            match rng.below(12) {
                0 | 1 if self.frames.len() < 40 => {
                    let n = self.frames.len() as i32;
                    let pos = BlockPos::new(n % 10, FLOOR + n / 10, -3);
                    self.server.set_block(pos.offset(0, 0, -1), blocks::STONE);
                    let mut frame = Entity::item_frame(pos, Direction::South, n % 3 == 0);
                    if let EntityKind::ItemFrame(frame) = &mut frame.kind {
                        frame.item = Self::item(rng);
                    }
                    self.frames.push(self.server.spawn_entity(frame));
                }
                2 if !self.frames.is_empty() => {
                    let uid = self.frames[rng.below(self.frames.len() as u32) as usize];
                    let item = Self::item(rng);
                    self.server.region().entities.with_mut(uid, |entity| {
                        if let EntityKind::ItemFrame(frame) = &mut entity.kind {
                            frame.item = item;
                        }
                    });
                }
                3 | 4 => {
                    let slot = [36, 37, 45, 12][rng.below(4) as usize];
                    let item = Self::item(rng);
                    if let Some(client) = client {
                        let region = self.server.region();
                        if let Some(player) = region.players.get_mut(&client.id) {
                            player.inventory.slots[slot] = item;
                        }
                    }
                }
                5 | 6 => {
                    let to = Vec3::new(
                        f64::from(rng.below(24)) - 8.0,
                        f64::from(FLOOR),
                        f64::from(rng.below(16)),
                    );
                    if let Some(client) = client {
                        self.server.move_to_position(&client, to);
                    }
                }
                7 if self.joined < 9 => {
                    let name = format!("bot{}", self.joined);
                    self.joined += 1;
                    let client = self.server.join_with(&name, client_requesting(3));
                    self.server.confirm_teleport(&client);
                    self.server.load_player(&client);
                    self.clients.push(Some(client));
                }
                8 if self.joined > 6 => {
                    if let Some(client) = self.clients.get_mut(who).and_then(Option::take) {
                        self.server.leave(&client);
                    }
                }
                9 => {
                    let (id, x, y) = (
                        rng.below(MAPS as u32) as i32,
                        rng.below(128) as usize,
                        rng.below(128) as usize,
                    );
                    let global = &mut self.server.world.master.global;
                    global
                        .maps_mut()
                        .get_mut(id)
                        .unwrap()
                        .update_color(x, y, rng.below(200) as u8);
                    self.server.world.publish_global();
                }
                10 => {
                    // 已经不在线、却还登记着的人。 / Someone registered but no longer online.
                    let id = rng.below(MAPS as u32) as i32;
                    let ghost = PlayerId(900 + rng.below(3) as i32);
                    let global = &mut self.server.world.master.global;
                    let data = global.maps_mut().get_mut(id).unwrap();
                    data.ensure_holding_player(ghost);
                    self.server.world.publish_global();
                }
                _ => {}
            }
        }

        fn received(&self) -> Vec<Vec<Frame>> {
            self.clients
                .iter()
                .flatten()
                .map(Client::take_frames)
                .collect()
        }

        fn maps(&self) -> &MapStore {
            self.server.world.master.global.maps()
        }
    }

    /// 合并处理和逐个展示框、逐名玩家从头做一遍，每一刻每名玩家收到的字节和每张图的状态都相同。
    ///
    /// Handling a tick's frames together gives every player the same bytes on
    /// every tick, and every map the same state, as redoing everything per
    /// frame and player.
    #[test]
    fn framed_maps_reach_everyone_as_if_redone_per_frame_and_player() {
        let mut map_packets = 0;
        for seed in 0..4 {
            let queued = seed % 2 == 0;
            let mut new = Run::new(queued);
            let mut old = Run::new(queued);
            let (mut a, mut b) = (Rng(seed), Rng(seed));
            for tick in 0..300 {
                for _ in 0..3 {
                    new.act(&mut a);
                    with_reference(|| old.act(&mut b));
                }
                new.server.tick();
                with_reference(|| old.server.tick());
                let (seen, expected) = (new.received(), old.received());
                map_packets += expected
                    .iter()
                    .flatten()
                    .filter(|frame| {
                        frame.id == mc_bamboo_data::packets::play::clientbound::MAP_ITEM_DATA
                    })
                    .count();
                assert_eq!(seen, expected, "seed {seed} tick {tick}");
                for ((id, new), (_, old)) in new.maps().maps.iter().zip(&old.maps().maps) {
                    assert_eq!(new.carried_by, old.carried_by, "map {id} tick {tick}");
                    assert_eq!(new.decorations, old.decorations, "map {id} tick {tick}");
                    assert_eq!(new.frame_markers, old.frame_markers, "map {id} tick {tick}");
                    assert_eq!(
                        (new.tracked_decoration_count, new.dirty),
                        (old.tracked_decoration_count, old.dirty),
                        "map {id} tick {tick}"
                    );
                    assert!(new.colors == old.colors, "map {id} tick {tick}");
                }
            }
        }
        assert!(map_packets > 1000, "只比到 {map_packets} 个地图包");
    }

    /// 没人动的画墙：每刻同步不再复制任何一张图的像素，也不改没到点的图。
    ///
    /// A quiet map wall: syncing copies no pixels and leaves maps that are not due alone.
    #[test]
    fn a_quiet_map_wall_copies_no_pixels() {
        let mut run = Run::new(true);
        let client = run.server.join_and_settle("bot");
        run.clients.push(Some(client));
        for n in 0..MAPS {
            let pos = BlockPos::new(n, FLOOR, -3);
            run.server.set_block(pos.offset(0, 0, -1), blocks::STONE);
            let mut frame = Entity::item_frame(pos, Direction::South, false);
            if let EntityKind::ItemFrame(frame) = &mut frame.kind {
                frame.item = make_filled_map(n);
            }
            run.server.spawn_entity(frame);
        }
        for _ in 0..12 {
            run.server.tick();
        }
        let before = run.maps().clone();
        let mut kept = 0;
        for _ in 0..20 {
            let last = run.maps().clone();
            run.server.tick();
            kept += last
                .maps
                .iter()
                .zip(&run.maps().maps)
                .filter(|((_, old), (_, new))| Arc::ptr_eq(old, new))
                .count();
        }
        for (old, new) in before.maps.values().zip(run.maps().maps.values()) {
            assert!(Arc::ptr_eq(&old.colors.0, &new.colors.0));
        }
        // 20 刻里每张图到点两次，另外最多有两刻要重新标脏。
        // Each map is due twice in 20 ticks, plus at most two ticks marking it dirty again.
        assert!(kept >= 16 * MAPS as usize, "{kept}");
    }
}
