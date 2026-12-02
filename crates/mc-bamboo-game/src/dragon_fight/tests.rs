//! 龙战状态机的单测：假世界（[`Fake`]）实现 [`FightLevel`]。
//!
//! 覆盖：`init` 洗折跃门、存档 codec、血条的加人减人、`DRAGON` 票、`isArenaLoaded` 只查一行、
//! `scanState`（新世界放未激活的出口门、生成龙）、`findExitPortal` 认得出口门、
//! `setDragonKilled`（激活出口门、折跃门、龙蛋、血条）、水晶计数和重置。

use std::collections::{HashMap, HashSet};

use mc_bamboo_blocks::LegacyRandom;
use mc_bamboo_data::blocks;

use super::*;

/// 假世界：方块表、加载情况、玩家、水晶、龙，记下所有写入。
#[derive(Default)]
struct Fake {
    blocks: HashMap<BlockPos, BlockState>,
    unloaded: HashSet<ChunkPos>,
    not_ticking: HashSet<ChunkPos>,
    players: Vec<(PlayerId, Vec3, bool)>,
    /// (UUID, 碰撞箱, 无敌, 光束目标)
    crystals: Vec<([u8; 16], Aabb, bool, Option<BlockPos>)>,
    dragons: Vec<[u8; 16]>,
    created: Vec<(Vec3, f32)>,
    discarded: Vec<[u8; 16]>,
    random: Option<LegacyRandom>,
    tickets: Vec<bool>,
    writes: Vec<(BlockPos, BlockState)>,
    destroyed: Vec<BlockPos>,
    events: Vec<(i32, BlockPos, i32)>,
    sent: Vec<(PlayerId, Vec<u8>)>,
}

impl Fake {
    fn new() -> Self {
        Self {
            random: Some(LegacyRandom::new(5)),
            ..Self::default()
        }
    }

    fn set(&mut self, pos: BlockPos, state: BlockState) {
        if state.is_air() {
            self.blocks.remove(&pos);
        } else {
            self.blocks.insert(pos, state);
        }
    }

    /// 发给 `player` 的血条包的动作号（UUID 之后那个 VarInt）。
    fn actions(&self, player: PlayerId) -> Vec<u8> {
        self.sent
            .iter()
            .filter(|(to, _)| *to == player)
            .map(|(_, frame)| {
                // 帧长（1 字节）、包号（1 字节）、UUID（16 字节）、动作。
                frame[2 + 16]
            })
            .collect()
    }
}

impl FightLevel for Fake {
    fn min_y(&self) -> i32 {
        0
    }

    fn block_state(&self, pos: BlockPos) -> Option<BlockState> {
        if self.unloaded.contains(&pos.chunk()) {
            return None;
        }
        if !(0..256).contains(&pos.y) {
            return Some(BlockState(blocks::VOID_AIR));
        }
        Some(
            self.blocks
                .get(&pos)
                .copied()
                .unwrap_or(BlockState(blocks::AIR)),
        )
    }

    fn heightmap_y(&self, kind: HeightmapKind, x: i32, z: i32) -> i32 {
        (0..256)
            .rev()
            .find(|&y| {
                self.blocks
                    .get(&BlockPos::new(x, y, z))
                    .is_some_and(|state| kind.is_opaque(state.0))
            })
            .map_or(0, |y| y + 1)
    }

    fn end_portal_block_entities(&self, chunk: ChunkPos) -> Vec<BlockPos> {
        if self.unloaded.contains(&chunk) {
            return Vec::new();
        }
        let mut found: Vec<BlockPos> = self
            .blocks
            .iter()
            .filter(|(pos, state)| {
                pos.chunk() == chunk
                    && (state.is(blocks::END_PORTAL) || state.is(blocks::END_GATEWAY))
            })
            .map(|(pos, _)| *pos)
            .collect();
        found.sort_by_key(|pos| (pos.y, pos.z, pos.x));
        found
    }

    fn chunk_block_ticking(&self, chunk: ChunkPos) -> bool {
        !self.unloaded.contains(&chunk) && !self.not_ticking.contains(&chunk)
    }

    fn entities_loaded(&self, chunk: ChunkPos) -> bool {
        !self.unloaded.contains(&chunk)
    }

    fn players(&self) -> Vec<(PlayerId, Vec3, bool)> {
        self.players.clone()
    }

    fn crystals_in(&self, area: Aabb) -> i32 {
        self.crystals
            .iter()
            .filter(|(_, bounds, _, _)| bounds.intersects(area))
            .count() as i32
    }

    fn reset_crystals_in(&mut self, area: Aabb) {
        for (_, bounds, invulnerable, beam) in &mut self.crystals {
            if bounds.intersects(area) {
                *invulnerable = false;
                *beam = None;
            }
        }
    }

    fn crystal_alive(&self, uuid: [u8; 16]) -> bool {
        self.crystals.iter().any(|(id, _, _, _)| *id == uuid)
    }

    fn dragons(&self) -> Vec<[u8; 16]> {
        self.dragons.clone()
    }

    fn discard_dragon(&mut self, uuid: [u8; 16]) {
        self.dragons.retain(|id| *id != uuid);
        self.discarded.push(uuid);
    }

    fn create_dragon(
        &mut self,
        position: Vec3,
        yaw: f32,
        _origin: BlockPos,
        _fight: mc_bamboo_blocks::entity::mob::ender_dragon::FightView,
    ) -> Option<[u8; 16]> {
        self.created.push((position, yaw));
        let uuid = [self.created.len() as u8; 16];
        self.dragons.push(uuid);
        Some(uuid)
    }

    fn random_float(&mut self) -> f32 {
        self.random.as_ref().expect("随机源").next_float()
    }

    fn set_dragon_ticket(&mut self, add: bool) {
        self.tickets.push(add);
    }

    fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) {
        self.writes.push((pos, state));
        self.set(pos, state);
    }

    fn destroy_block(&mut self, pos: BlockPos) {
        self.destroyed.push(pos);
        self.set(pos, BlockState(blocks::AIR));
    }

    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.events.push((event, pos, data));
    }

    fn send(&mut self, player: PlayerId, frame: &[u8]) {
        self.sent.push((player, frame.to_vec()));
    }
}

/// 末地石地面：(-12..12, 0..60, -12..12) 都是末地石，顶面在 60。
fn ground(level: &mut Fake) {
    for x in -12..12 {
        for z in -12..12 {
            for y in 50..60 {
                level.set(BlockPos::new(x, y, z), BlockState(blocks::END_STONE));
            }
        }
    }
}

const ADD: u8 = 0;
const REMOVE: u8 = 1;
const PROGRESS: u8 = 2;

/// `init`：`gateways` 是 0..20 的一个排列，只取决于种子，标脏。
#[test]
fn init_shuffles_the_gateways_with_the_seed() {
    let fight = DragonFight::create(42, [1; 16]);
    let mut sorted = fight.gateways.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..20).collect::<Vec<_>>());
    assert!(fight.dirty);
    assert_eq!(DragonFight::create(42, [2; 16]).gateways, fight.gateways);
    assert_ne!(DragonFight::create(43, [1; 16]).gateways, fight.gateways);
    // `Util.shuffle` 和 `java.util.Collections.shuffle` 的方向相反（从尾到头、`nextInt(i)`）：
    // 种子 0 的头两个数手算。
    let random = LegacyRandom::new(0);
    let mut expected: Vec<i32> = (0..20).collect();
    for size in (2..=20).rev() {
        let swap = random.next_int(size) as usize;
        expected.swap(size as usize - 1, swap);
    }
    assert_eq!(DragonFight::create(0, [0; 16]).gateways, expected);
}

/// codec：总是写的四个键、有才写的键、空表不写；读回来一样；坏的重生阶段整份读不出来，坏的
/// UUID 和出口位置当作没有。
#[test]
fn the_codec_round_trips() {
    let fresh = DragonFight::create(7, [0; 16]);
    let tag = fresh.to_tag();
    let Tag::Compound(entries) = &tag else {
        panic!("不是复合标签");
    };
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "needs_state_scanning",
            "dragon_killed",
            "previously_killed",
            "respawn_time",
            "gateways"
        ]
    );
    let mut fight = DragonFight::create(7, [0; 16]);
    fight.needs_state_scanning = false;
    fight.dragon_killed = true;
    fight.previously_killed = true;
    fight.respawn_stage = Some(RespawnStage::SummoningPillars);
    fight.respawn_time = 33;
    fight.dragon_uuid = Some([9; 16]);
    fight.exit_portal_location = Some(BlockPos::new(0, 62, 0));
    fight.gateways = vec![3, 1, 4];
    fight.respawn_crystals = vec![[5; 16], [6; 16]];
    let back = DragonFight::from_tag(&fight.to_tag(), 7, [0; 16]).expect("读得回来");
    assert_eq!(back.to_tag(), fight.to_tag());
    assert_eq!(back.gateways, vec![3, 1, 4]);
    assert_eq!(back.respawn_stage, Some(RespawnStage::SummoningPillars));
    assert!(!back.dirty, "读回来没有变化，gateways 不空");

    // 空复合标签：全部缺省，`init` 补洗折跃门。
    let empty = DragonFight::from_tag(&Tag::Compound(Vec::new()), 7, [0; 16]).unwrap();
    assert!(empty.needs_state_scanning);
    assert_eq!(empty.gateways, fresh.gateways);

    let with = |key: &str, value: Tag| Tag::Compound(vec![(key.to_owned(), value)]);
    assert!(
        DragonFight::from_tag(
            &with("respawn_stage", Tag::String("nope".into())),
            7,
            [0; 16]
        )
        .is_none()
    );
    let lenient =
        DragonFight::from_tag(&with("dragon_uuid", Tag::IntArray(vec![1, 2])), 7, [0; 16])
            .expect("宽松字段读不懂只当没有");
    assert_eq!(lenient.dragon_uuid, None);
    let lenient = DragonFight::from_tag(
        &with("exit_portal_location", Tag::String("x".into())),
        7,
        [0; 16],
    )
    .unwrap();
    assert_eq!(lenient.exit_portal_location, None);
}

/// 没有玩家：撤票、不扫描；192 格内的活玩家第一刻就进血条（初值 21），挂票。
#[test]
fn the_bar_follows_players_within_range() {
    let mut level = Fake::new();
    ground(&mut level);
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert_eq!(level.tickets, vec![false]);
    assert!(fight.needs_state_scanning, "没有玩家时不扫描");

    let near = PlayerId(1);
    let far = PlayerId(2);
    let dead = PlayerId(3);
    level.players = vec![
        (near, Vec3::new(100.0, 49.0, 0.0), true),
        (far, Vec3::new(0.0, 128.0, 192.5), true),
        (dead, Vec3::new(1.0, 60.0, 1.0), false),
    ];
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert_eq!(level.actions(near), vec![ADD]);
    assert!(level.actions(far).is_empty());
    assert!(level.actions(dead).is_empty());
    assert_eq!(level.tickets.last(), Some(&true));
    assert!(fight.ticket);
    // 走远了：下一次扫描（20 刻后）发 remove。
    level.players[0].1 = Vec3::new(500.0, 60.0, 0.0);
    for _ in 0..19 {
        fight.tick(&mut level);
    }
    assert_eq!(level.actions(near), vec![ADD], "还没到扫描的时候");
    fight.tick(&mut level);
    assert_eq!(level.actions(near), vec![ADD, REMOVE]);
    fight.tick(&mut level);
    assert_eq!(level.tickets.last(), Some(&false));
}

/// 新世界第一次扫描：没有出口门 → 放未激活的出口门；没有龙 → `dragonKilled` 先置真再因为没杀过
/// 改回假；然后 `findOrCreateDragon` 生成一条，朝向取世界随机源。
#[test]
fn the_first_scan_builds_the_podium_and_a_dragon() {
    let mut level = Fake::new();
    ground(&mut level);
    level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert!(!fight.needs_state_scanning);
    assert!(!fight.previously_killed);
    assert!(!fight.dragon_killed);
    // 地面顶在 60：`MOTION_BLOCKING_NO_LEAVES` 高度 60，往下一格 59 不是基岩。
    assert_eq!(fight.exit_portal_location, Some(BlockPos::new(0, 59, 0)));
    let center = BlockPos::new(0, 59, 0);
    assert!(level.block_state(center).unwrap().is(blocks::BEDROCK));
    assert!(
        level.block_state(center.offset(1, 0, 0)).unwrap().is_air(),
        "未激活：门那一层是空气"
    );
    assert!(level.destroyed.is_empty(), "未激活的出口门不掉落");
    let expected_yaw = LegacyRandom::new(5).next_float() * 360.0;
    assert_eq!(
        level.created,
        vec![(Vec3::new(0.0, 128.0, 0.0), expected_yaw)]
    );
    assert_eq!(fight.dragon_uuid, Some([1; 16]));
    // 出口门图样认得出来，位置就是中心。
    let mut probe = fight.clone();
    probe.exit_portal_location = None;
    assert_eq!(probe.find_exit_portal(&level), Some(center));
    // 再过 1200 刻没见龙：龙还在，取它的 UUID，不再生成。
    for _ in 0..1200 {
        fight.tick(&mut level);
    }
    assert_eq!(level.created.len(), 1);
}

/// 已经有激活出口门（任何末地传送门方块实体）的世界：`previouslyKilled` 置真，有龙就认下这条龙。
/// 没有出口门却有龙：把龙丢掉。
#[test]
fn a_scan_reads_the_portal_and_the_dragons() {
    let mut level = Fake::new();
    ground(&mut level);
    podium::place(&mut level, BlockPos::new(0, 60, 0), true);
    level.dragons = vec![[8; 16]];
    level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert!(fight.previously_killed);
    assert!(!fight.dragon_killed);
    assert_eq!(fight.dragon_uuid, Some([8; 16]));
    assert!(level.discarded.is_empty());

    let mut level = Fake::new();
    ground(&mut level);
    level.dragons = vec![[8; 16]];
    level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert_eq!(level.discarded, vec![[8; 16]], "没有门的世界里的龙被丢掉");
    assert!(!fight.previously_killed);
    // 丢掉以后同一刻 `findOrCreateDragon` 重新生成一条。
    assert_eq!(level.created.len(), 1);
}

/// `isArenaLoaded`：只看 z = cz + 8 那一行是否到了方块 tick，再看中心 3×3 的实体；别的行不管。
#[test]
fn the_arena_check_only_reads_one_row() {
    let mut level = Fake::new();
    ground(&mut level);
    level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
    level.not_ticking.insert(ChunkPos::new(3, -8));
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert!(!fight.needs_state_scanning, "z = -8 那一行不查");

    let mut level = Fake::new();
    ground(&mut level);
    level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
    level.not_ticking.insert(ChunkPos::new(-8, 8));
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    assert!(fight.needs_state_scanning, "z = 8 那一行没好就不扫描");
    assert_eq!(level.tickets, vec![true], "票照挂");
}

/// `setDragonKilled`：血条进度 0、隐藏（remove）；激活出口门（中间放末地传送门，原来的方块先掉落）；
/// 生成折跃门（3000 世界事件）；第一次杀龙放龙蛋。别的龙的 UUID 不算。
#[test]
fn killing_the_dragon_opens_the_portal() {
    let mut level = Fake::new();
    ground(&mut level);
    let player = PlayerId(1);
    level.players = vec![(player, Vec3::new(0.0, 70.0, 0.0), true)];
    let mut fight = DragonFight::create(1, [3; 16]);
    fight.tick(&mut level);
    let dragon = fight.dragon_uuid.expect("生成了龙");
    let gateway = *fight.gateways.last().unwrap();
    fight.set_dragon_killed(&mut level, [0xEE; 16]);
    assert!(!fight.dragon_killed, "别的龙不算");
    level.sent.clear();
    fight.set_dragon_killed(&mut level, dragon);
    assert!(fight.dragon_killed && fight.previously_killed);
    assert_eq!(level.actions(player), vec![PROGRESS, REMOVE]);
    let center = fight.exit_portal_location.unwrap();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 2), (2, 1)] {
        assert!(
            level
                .block_state(center.offset(dx, 0, dz))
                .unwrap()
                .is(blocks::END_PORTAL),
            "({dx}, {dz}) 是末地传送门"
        );
    }
    assert!(!level.destroyed.is_empty(), "激活时原来的方块先掉落");
    let gateway_pos = gateway_position(gateway);
    assert_eq!(level.events, vec![(GATEWAY_SPAWN_EVENT, gateway_pos, 0)]);
    assert!(
        level
            .block_state(gateway_pos)
            .unwrap()
            .is(blocks::END_GATEWAY)
    );
    assert_eq!(fight.gateways.len(), 19);
    // 龙蛋在出口门柱子顶上（`MOTION_BLOCKING` 高度）。
    assert!(
        level
            .block_state(center.offset(0, 4, 0))
            .unwrap()
            .is(blocks::DRAGON_EGG)
    );
    // 之后 `tick` 把血条设成不可见（已经是了，不再发包）。
    level.sent.clear();
    fight.tick(&mut level);
    assert!(level.actions(player).is_empty());
}

/// 二十个折跃门的位置：半径 96 的圆上，y = 75，彼此不同。
#[test]
fn gateway_positions_lie_on_the_circle() {
    let positions: Vec<BlockPos> = (0..20).map(gateway_position).collect();
    for pos in &positions {
        assert_eq!(pos.y, GATEWAY_Y);
        let distance = f64::from(pos.x * pos.x + pos.z * pos.z).sqrt();
        assert!((94.0..=97.5).contains(&distance), "{pos:?}");
    }
    let unique: HashSet<_> = positions.iter().copied().collect();
    assert_eq!(unique.len(), 20);
    assert_eq!(positions[0], BlockPos::new(96, 75, 0));
    // sin(-π) 是一个很小的负数：乘 96 再向下取整得 -1。
    assert_eq!(positions[10], BlockPos::new(-96, 75, -1));
}

/// 水晶计数：只数柱子顶上方柱里的；`resetSpikeCrystals` 去掉它们的无敌和光束。
#[test]
fn crystals_are_counted_on_the_spikes() {
    let mut level = Fake::new();
    let spikes = mc_bamboo_worldgen::feature::end_spike::spikes_for_seed(9);
    for spike in &spikes[..3] {
        let x = f64::from(spike.center_x) + 0.5;
        let z = f64::from(spike.center_z) + 0.5;
        let y = f64::from(spike.height) + 1.0;
        level.crystals.push((
            [spike.center_x as u8; 16],
            Aabb::new(x - 1.0, y, z - 1.0, x + 1.0, y + 2.0, z + 1.0),
            true,
            Some(BlockPos::new(0, 128, 0)),
        ));
    }
    // 圆心附近的一颗不在任何柱子上。
    level.crystals.push((
        [0xAA; 16],
        Aabb::new(0.0, 70.0, 0.0, 2.0, 72.0, 2.0),
        true,
        None,
    ));
    let mut fight = DragonFight::create(9, [3; 16]);
    fight.update_crystal_count(&level);
    assert_eq!(fight.alive_crystals(), 3);
    fight.reset_spike_crystals(&mut level);
    assert!(
        level.crystals[..3]
            .iter()
            .all(|(_, _, invulnerable, beam)| !invulnerable && beam.is_none())
    );
    assert!(level.crystals[3].2, "不在柱子上的不动");
}

/// 重生到一半的存档：重生水晶都没了 → 中止（重置柱顶水晶、激活出口门）；还在 → 这一期也中止。
#[test]
fn a_saved_respawn_is_aborted() {
    for crystal_left in [false, true] {
        let mut level = Fake::new();
        ground(&mut level);
        level.players = vec![(PlayerId(1), Vec3::new(0.0, 70.0, 0.0), true)];
        if crystal_left {
            level.crystals.push((
                [4; 16],
                Aabb::new(0.0, 70.0, 0.0, 2.0, 72.0, 2.0),
                true,
                None,
            ));
        }
        let mut fight = DragonFight::create(1, [3; 16]);
        fight.needs_state_scanning = false;
        fight.dragon_killed = true;
        fight.previously_killed = true;
        fight.respawn_stage = Some(RespawnStage::Start);
        fight.respawn_crystals = vec![[4; 16]];
        fight.tick(&mut level);
        assert_eq!(fight.respawn_stage, None);
        assert_eq!(fight.respawn_time, 0);
        assert!(fight.exit_portal_location.is_some(), "出口门重新放了");
    }
}

/// 真区域里的 `createNewDragon`：表里多一条 `HOLDING_PATTERN` 的占位龙，站在 (0, 128, 0)，
/// UUID 记进龙战；再找一次就认这条，不再生成。
#[test]
fn a_region_fight_creates_a_placeholder_dragon() {
    use mc_bamboo_blocks::entity::{KindPublic, mob::ender_dragon};
    let mut region = crate::region::Region::new(2, 20, false);
    let mut fight = DragonFight::create(0, [1; 16]);
    fight.find_or_create_dragon(&mut region_level::RegionFightLevel {
        region: &mut region,
    });
    let uuid = fight.dragon_uuid.expect("记下了龙");
    let dragons: Vec<_> = region
        .entities
        .iter_public()
        .filter_map(|public| match &public.kind {
            KindPublic::Mob(mob) if mob.mob_type == ender_dragon_type() => {
                Some((public.position, mob.uuid, mob.dragon_phase))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        dragons,
        vec![(
            mc_bamboo_core::Vec3::new(0.0, 128.0, 0.0),
            uuid,
            ender_dragon::HOLDING_PATTERN
        )]
    );
    fight.dragon_uuid = None;
    fight.find_or_create_dragon(&mut region_level::RegionFightLevel {
        region: &mut region,
    });
    assert_eq!(fight.dragon_uuid, Some(uuid), "认表里已有的龙");
    let count = region
        .entities
        .iter_public()
        .filter(|public| matches!(&public.kind, KindPublic::Mob(mob) if mob.mob_type == ender_dragon_type()))
        .count();
    assert_eq!(count, 1, "没有再生成");
}

fn ender_dragon_type() -> mc_bamboo_blocks::entity::mob::MobType {
    mc_bamboo_blocks::entity::mob::MobType::EnderDragon
}
