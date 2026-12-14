//! `mob-oracle` 的袭击逐刻回放：用正式的 [`crate::raid::tick`] 驱动一份
//! `Region`，每刻导出一份和官方 `Raids` / `Raid` 字段对齐的快照。场景夹具
//! 在 Java 侧，见 `tools/mc-bamboo-vanilla/java/MobOracle.java`。
//!
//! Raid tick-by-tick replay for `mob-oracle`: runs the production
//! [`crate::raid::tick`] over a `Region` and exports a snapshot aligned with
//! the official `Raids` / `Raid` fields each tick. The Java-side fixture lives
//! in `tools/mc-bamboo-vanilla/java/MobOracle.java`.

use crate::chunk_codec::{ChunkCodec, InlineCodec, PackedChunk};
use mc_bamboo_blocks::entity::raid::{RaidStatus, Raids};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::registries::mob_effect;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{inbound::PlayerId, player::Player, region::Region, world_state::Difficulty};

/// 一个回放场景的初始条件。
///
/// Initial conditions of one replay scene.
#[derive(Debug, Clone)]
pub struct ReplayRaidScene {
    pub difficulty: i32,
    pub omen_level: i32,
    pub raids_rule: bool,
    pub seed: i64,
    pub ticks: i32,
    pub spawn_x: i32,
    pub spawn_y: i32,
    pub spawn_z: i32,
    pub victory: bool,
    /// 逐人记录号角的听众坐标。
    pub listeners: Vec<[f64; 3]>,
    /// 首领栏观众每刻的位置和生命值。
    /// Boss bar viewer position and health each tick.
    pub viewer: Vec<[f64; 4]>,
    /// 由玩家身上的不祥之兆触发，并在真实平地上选择波次位置。
    pub flow: bool,
    /// 第一波冷却时使暂存位置失去实体模拟资格。
    /// Invalidate the cached position during the first countdown.
    pub refind: bool,
    /// 首波后失去最后一个村庄兴趣点。
    pub loss: bool,
    /// 第二波前读回维度袭击存档。
    pub reload: bool,
    /// 带存活队员的分区块读回，指定队长所在区块的加载刻。
    pub return_tick: Option<i32>,
    /// 读回两个实体区块之前重建整个袭击表。
    pub restart: bool,
    /// 起始已刷波数（`raid_wave7_hard` 设为 6，测困难第 7 波骑手）；0 表示首波开始。
    pub start_wave: i32,
    /// 起始波间冷却覆盖；空表示用默认 300 刻。
    pub start_cooldown: Option<i32>,
}

/// 一名袭击者的比较行：实体类型 ID、x*2、y、z*2、载具实体类型 ID（未骑乘为 -1）。
///
/// One spawned raider's comparison row: entity type id, x*2, y, z*2, vehicle type id (-1 if none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayRaidSpawn {
    pub entity_type: i32,
    pub x2: i32,
    pub y: i32,
    pub z2: i32,
    pub vehicle_type: i32,
    /// 是否登记为本波队长。
    pub leader: bool,
    /// 队长标志、头槽物品、是否完整匹配灾厄旗帜、掉落概率位型。
    /// Patrol flag, head item, full ominous banner match and drop chance bits.
    pub head: [i32; 4],
}

/// 官方 `Raid` / `Raids` 的逐刻快照，字段名和 Java 侧 `raidStateJson` 对齐。
///
/// Per-tick snapshot of official `Raid` / `Raids`, with field names matching
/// the Java side's `raidStateJson`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRaidState {
    pub started: bool,
    pub active: bool,
    pub ticks_active: i64,
    pub raid_omen_level: i32,
    pub groups_spawned: i32,
    pub cooldown_ticks: i32,
    pub post_raid_ticks: i32,
    pub total_health_bits: i32,
    pub group_count: i32,
    pub status: &'static str,
    pub center_x: i32,
    pub center_y: i32,
    pub center_z: i32,
    pub raiders_alive: i32,
    pub heroes: i32,
    pub next_id: i32,
    pub raid_tick: i32,
    pub map_size: i32,
}

/// 一刻的回放结果。
///
/// One tick of replay output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRaidStep {
    pub state: ReplayRaidState,
    pub spawned: Vec<ReplayRaidSpawn>,
    /// 本刻结束时缓存的波次生成位置。
    /// Cached wave position at the end of the tick.
    pub spot: Option<i64>,
    /// 村庄英雄效果的持续时间和等级。
    pub hero: (i32, i32),
    /// 逐个听众收到的声音包，含包 ID。
    pub sounds: Vec<Vec<Vec<u8>>>,
    /// 首领栏观众的成员资格和逐包内容。
    /// Boss bar viewer membership and individual packets.
    pub viewer: Option<(bool, Vec<Vec<u8>>)>,
    /// 带存活队员的读回场景同时比较完整名册和首领栏。
    pub roster: Option<ReplayRaidRoster>,
}

/// 玩家效果阶段和袭击阶段的逐刻结果。
#[derive(Default)]
pub struct ReplayRaidRun {
    /// 是否实际建表。
    pub created: bool,
    /// 不祥之兆时长、袭击之兆时长和等级、触发位置、袭击表长度。
    pub omens: Vec<[i64; 5]>,
    /// 袭击表和生成事件。
    pub steps: Vec<ReplayRaidStep>,
}

fn status_name(status: RaidStatus) -> &'static str {
    match status {
        RaidStatus::Ongoing => "ONGOING",
        RaidStatus::Victory => "VICTORY",
        RaidStatus::Loss => "LOSS",
        RaidStatus::Stopped => "STOPPED",
    }
}

fn snapshot(raids: &Raids, id: i32, omen_level: i32) -> ReplayRaidState {
    let Some(raid) = raids.raids.get(&id) else {
        return ReplayRaidState {
            started: false,
            active: true,
            ticks_active: 0,
            raid_omen_level: omen_level,
            groups_spawned: 0,
            cooldown_ticks: 300,
            post_raid_ticks: 0,
            total_health_bits: 0,
            group_count: 0,
            status: "ONGOING",
            center_x: 0,
            center_y: 0,
            center_z: 0,
            raiders_alive: 0,
            heroes: 0,
            next_id: raids.next_id.get(),
            raid_tick: raids.tick,
            map_size: 0,
        };
    };
    ReplayRaidState {
        started: raid.started,
        active: raid.active,
        ticks_active: raid.ticks_active,
        raid_omen_level: raid.raid_omen_level,
        groups_spawned: raid.groups_spawned,
        cooldown_ticks: raid.cooldown_ticks,
        post_raid_ticks: raid.post_raid_ticks,
        total_health_bits: raid.total_health.to_bits() as i32,
        group_count: raid.group_count,
        status: status_name(raid.status),
        center_x: raid.center.x,
        center_y: raid.center.y,
        center_z: raid.center.z,
        raiders_alive: raid.total_raiders(),
        heroes: raid.heroes_of_the_village.len() as i32,
        next_id: raids.next_id.get(),
        raid_tick: raids.tick,
        map_size: raids.raids.len() as i32,
    }
}

/// 重载时的首领栏和存活队员明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRaidRoster {
    /// 类型、波次、队长登记、旗手标记、位置、血量、卸载标记和袭击归属。
    pub members: Vec<[i64; 8]>,
    /// 完整的首领栏添加包，含包 ID。
    pub bar: Vec<u8>,
    /// 首领栏是否可见。
    pub visible: bool,
    /// 玩家是否在观众中。
    pub watching: bool,
}

fn roster_snapshot(
    region: &Region,
    raid_id: i32,
    player: PlayerId,
    unloaded: &[(i32, [i64; 8])],
) -> ReplayRaidRoster {
    let raid = &region.raids.raids[&raid_id];
    let mut members = Vec::new();
    for (&wave, group) in &raid.raiders {
        for &uid in group {
            let mut row = if let Some(entity) = region.entities.get(uid) {
                let mob = entity.kind.mob().expect("raid member");
                [
                    i64::from(mob.mob_type.entity_type()),
                    i64::from(mob.raider.wave),
                    0,
                    i64::from(mob.raider.patrol_leader),
                    BlockPos::containing(entity.position).pack(),
                    i64::from(mob.health.to_bits()),
                    i64::from(entity.removed),
                    i64::from(mob.raider.raid_id == Some(raid_id)),
                ]
            } else {
                let mut previous = unloaded
                    .iter()
                    .find(|(old, _)| *old == uid)
                    .expect("unloaded raid member")
                    .1;
                previous[6] = 1;
                previous
            };
            row[2] = i64::from(raid.leaders.get(&wave) == Some(&uid));
            members.push(row);
        }
    }
    let bytes = super::add_frame(raid);
    let bounds =
        mc_bamboo_protocol::frame::find_frame(&bytes, mc_bamboo_protocol::frame::MAX_FRAME_LEN)
            .expect("valid boss bar")
            .expect("complete boss bar");
    ReplayRaidRoster {
        members,
        bar: bytes[bounds.header_len..].to_vec(),
        visible: raid.boss_visible,
        watching: raid.boss_players.contains(&player.0),
    }
}

fn surviving_pair(region: &mut Region, raid_id: i32) {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    let raid = region.raids.raids.get_mut(&raid_id).unwrap();
    raid.ticks_active = 19;
    raid.boss_uuid = 1u128.to_be_bytes();
    for (kind, x, health) in [
        (MobType::Pillager, -16.5, 12.0),
        (MobType::Vindicator, 16.5, 24.0),
    ] {
        let captain = kind == MobType::Pillager;
        let mut member = Entity::by_mob_type(kind, Vec3::new(x, -61.0, 0.5));
        member.with_mob(|_, mob| {
            mob.health = health;
            mob.raider.raid_id = Some(raid_id);
            mob.raider.wave = 2;
            mob.raider.can_join_raid = true;
            mob.raider.patrol_leader = captain;
        });
        let uid = region.entities.spawn(member);
        raid.add_wave_mob(2, uid, health, true);
        if captain {
            raid.leaders.insert(2, uid);
        }
    }
    raid.boss_progress = raid.bossbar_progress(raid.total_health);
}

fn unload(region: &mut Region, pos: ChunkPos) -> PackedChunk {
    region.chunks.finish_light_updates();
    let columns = region
        .reclaim_columns(&[pos].into_iter().collect())
        .expect("ready to unload");
    InlineCodec
        .encode(pos, &columns[&pos])
        .expect("encode raider column")
}

fn load(region: &mut Region, pos: ChunkPos, saved: &PackedChunk) {
    let decoded = InlineCodec
        .decode(pos, saved)
        .expect("decode raider column");
    region
        .deliver_column(pos, decoded.column)
        .expect("ready to load");
}

/// 跑一个场景，逐刻返回状态快照和这一刻刷出的袭击者。
///
/// Runs one scene, returning the state snapshot and raiders spawned each tick.
pub fn replay_raid(scene: &ReplayRaidScene) -> ReplayRaidRun {
    let mut region = Region::new(2, 20, false);
    let mut global = crate::global::Global::default();
    global.state_mut().difficulty = match scene.difficulty {
        1 => Difficulty::Easy,
        3 => Difficulty::Hard,
        _ => Difficulty::Normal,
    };
    let raids_index = mc_bamboo_data::gamerules::find("minecraft:raids").unwrap();
    global.rules_mut().set_saved(
        raids_index,
        crate::gamerules::Stored::Bool(scene.raids_rule),
    );
    global.publish(&mut region);
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u64_pair(1, 2),
        "RaidOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, -60.0, 0.5),
    );
    region.insert_player(player);
    let mut listeners = Vec::new();
    for (index, &[x, y, z]) in scene.listeners.iter().enumerate() {
        let target = PlayerId(index as i32 + 1);
        if target != id {
            region.insert_player(Player::new(
                target,
                Uuid::from_u64_pair(1, index as u64 + 2),
                format!("Listener{index}"),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(x, y, z),
            ));
        }
        let capture = crate::replay_players::Capture::default();
        region.links.add(target, Box::new(capture.clone()));
        listeners.push(capture);
    }
    let bell = BlockPos::new(0, -62, 0);
    let meeting = mc_bamboo_data::poi::poi_type_id("meeting").unwrap();
    region.poi.add(bell, meeting);
    let _ = region.poi.take(|_| true, |_, _| true, bell, 8);

    let mut out = ReplayRaidRun::default();
    let spawn_at = BlockPos::new(scene.spawn_x, scene.spawn_y, scene.spawn_z);
    let rng_state = (scene.seed as u64 ^ 0x5DEE_CE66D) & ((1u64 << 48) - 1);
    let raid_id = if scene.flow {
        let mut flat = mc_bamboo_world::chunk::Chunk::empty(0);
        for x in 0..16 {
            for z in 0..16 {
                flat.set_block(x, -63, z, mc_bamboo_data::blocks::GRASS_BLOCK);
            }
        }
        region.chunks = mc_bamboo_world::store::ChunkStore::new(flat);
        region.chunks.set_block(bell, mc_bamboo_data::blocks::BELL);
        crate::player_effects::give(
            &mut region,
            id,
            super::EffectInstance::with_amplifier(
                mob_effect::BAD_OMEN,
                120000,
                scene.omen_level - 1,
            ),
        );
        for _ in 0..=600 {
            crate::player_effects::tick(&mut region);
            let player = &region.players[&id];
            let effect = player.effects.get(mob_effect::RAID_OMEN);
            out.omens.push([
                player
                    .effects
                    .get(mob_effect::BAD_OMEN)
                    .map_or(0, |e| i64::from(e.duration)),
                effect.map_or(-1, |e| i64::from(e.duration)),
                effect.map_or(-1, |e| i64::from(e.amplifier)),
                player.raid_omen_position.map_or(-1, BlockPos::pack),
                region.raids.raids.len() as i64,
            ]);
        }
        let Some((&key, raid)) = region.raids.raids.iter_mut().next() else {
            return out;
        };
        raid.rng_state = rng_state;
        key
    } else {
        if !scene.raids_rule {
            out.created =
                super::create_or_extend_raid(&mut region, id, bell, scene.omen_level - 1).is_some();
            return out;
        }
        let key = region.raids.unique_id();
        let mut raid = mc_bamboo_blocks::entity::raid::Raid::new(bell, scene.difficulty);
        raid.rng_state = rng_state;
        raid.raid_omen_level = scene.omen_level;
        raid.started = scene.victory || scene.start_wave > 0;
        raid.groups_spawned = if scene.victory {
            raid.group_count
        } else {
            scene.start_wave
        };
        if let Some(cd) = scene.start_cooldown {
            raid.cooldown_ticks = cd;
        }
        region.raids.raids.insert(key, raid);
        key
    };

    out.created = region.raids.raids.contains_key(&raid_id);
    let west = ChunkPos::new(-2, 0);
    let east = ChunkPos::new(1, 0);
    let mut saved = None;
    let mut unloaded = Vec::new();
    if scene.return_tick.is_some() {
        surviving_pair(&mut region, raid_id);
    }
    let viewer = (!scene.viewer.is_empty()).then(|| {
        region.raids.raids.get_mut(&raid_id).unwrap().boss_uuid = 1u128.to_be_bytes();
        let capture = crate::replay_players::Capture::default();
        region.links.add(id, Box::new(capture.clone()));
        capture
    });
    let mut last_wave = Vec::new();
    for tick in 0..scene.ticks {
        if let Some(&[x, y, z, health]) = scene.viewer.get(tick as usize) {
            let player = region.players.get_mut(&id).unwrap();
            player.set_position(&mut region.player_grid, Vec3::new(x, y, z));
            player.dead = health <= 0.;
        }
        if let Some(return_tick) = scene.return_tick {
            if tick == 1 {
                let snapshot = roster_snapshot(&region, raid_id, id, &[]);
                unloaded.extend(
                    region.raids.raids[&raid_id]
                        .raiders
                        .values()
                        .flatten()
                        .copied()
                        .zip(snapshot.members),
                );
                saved = Some(unload(&mut region, west));
                if scene.restart {
                    let other = unload(&mut region, east);
                    let tag =
                        crate::save_data::raids_tag(&[(0, std::mem::take(&mut region.raids))]);
                    region.raids = Raids::from_tag(&tag);
                    let raid = region.raids.raids.get_mut(&raid_id).unwrap();
                    raid.rng_state = rng_state;
                    raid.boss_uuid = 2u128.to_be_bytes();
                    load(&mut region, east, &other);
                }
            }
            if tick == return_tick {
                load(&mut region, west, saved.as_ref().unwrap());
            }
            if scene.loss && tick == 26 {
                region.poi.release(bell);
            } else if !scene.loss && tick >= 26 {
                let killer = *region.players[&id].uuid.as_bytes();
                let members = region.raids.raids[&raid_id]
                    .raiders
                    .values()
                    .flatten()
                    .copied()
                    .collect::<Vec<_>>();
                for uid in members {
                    super::raider_died(&mut region, uid, Some(killer));
                }
            }
        }
        if scene.refind && tick == 1 {
            use mc_bamboo_world::director::Desired;
            region.tick_levels = crate::tick_levels::TickLevels::new(true);
            region.tick_levels.deliver(
                (-9..=9).flat_map(|x| {
                    (-9..=9).map(move |z| (ChunkPos::new(x, z), Desired::new(31, 31)))
                }),
            );
            region.raids.raids.get_mut(&raid_id).unwrap().wave_spawn_pos =
                Some(BlockPos::new(256, -62, 4));
        }
        if !scene.flow {
            if let Some(raid) = region.raids.raids.get_mut(&raid_id) {
                raid.wave_spawn_pos = Some(spawn_at);
            }
        } else if scene.loss && tick == 300 {
            region.poi.release(bell);
        } else if !scene.loss {
            let killer = *region.players[&id].uuid.as_bytes();
            for uid in last_wave.drain(..) {
                super::raider_died(&mut region, uid, Some(killer));
            }
        }
        if scene.reload && tick == 301 {
            let saved = crate::save_data::raids_tag(&[(0, std::mem::take(&mut region.raids))]);
            region.raids = Raids::from_tag(&saved);
            if let Some(raid) = region.raids.raids.get_mut(&raid_id) {
                raid.rng_state = rng_state;
            }
        }
        let before: std::collections::BTreeSet<i32> = region
            .entities
            .iter_public()
            .map(|public| public.uid)
            .collect();
        crate::raid::tick(&mut region);
        let mut spawned = Vec::new();
        for public in region.entities.iter_public() {
            if before.contains(&public.uid) {
                continue;
            }
            if let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind {
                let vehicle_type = public
                    .vehicle
                    .and_then(|v| region.entities.public_at(v))
                    .and_then(|vp| match &vp.kind {
                        mc_bamboo_blocks::entity::KindPublic::Mob(vm) => {
                            Some(vm.mob_type.entity_type())
                        }
                        _ => None,
                    })
                    .unwrap_or(-1);
                last_wave.push(public.uid);
                let entity = region.entities.get(public.uid).unwrap();
                let member = entity.kind.mob().unwrap();
                let head = mc_bamboo_protocol::packet::play::EquipmentSlot::Head;
                let item = member.equipment.get(head);
                spawned.push(ReplayRaidSpawn {
                    head: [
                        i32::from(member.raider.patrol_leader),
                        item.item,
                        i32::from(
                            item.matches(&mc_bamboo_blocks::entity::mob::raider::ominous_banner()),
                        ),
                        member.equipment.drop_chance(head).to_bits() as i32,
                    ],
                    leader: region.raids.raids.get(&raid_id).is_some_and(|raid| {
                        raid.leaders.get(&raid.groups_spawned) == Some(&public.uid)
                    }),
                    entity_type: mob.mob_type.entity_type(),
                    x2: (public.position.x * 2.0) as i32,
                    y: public.position.y as i32,
                    z2: (public.position.z * 2.0) as i32,
                    vehicle_type,
                });
            }
        }
        if !listeners.is_empty() || viewer.is_some() {
            region.links.flush();
        }
        let sounds = listeners
            .iter()
            .map(|listener| {
                listener
                    .take_packets()
                    .into_iter()
                    .filter(|packet| {
                        mc_bamboo_protocol::codec::Reader::new(packet).varint().ok()
                            == Some(mc_bamboo_data::packets::play::clientbound::SOUND)
                    })
                    .collect()
            })
            .collect();
        let hero = region.players[&id]
            .effects
            .get(mob_effect::HERO_OF_THE_VILLAGE);
        out.steps.push(ReplayRaidStep {
            viewer: viewer.as_ref().map(|capture| {
                let packets = capture
                    .take_packets()
                    .into_iter()
                    .filter(|packet| {
                        mc_bamboo_protocol::codec::Reader::new(packet).varint().ok()
                            == Some(mc_bamboo_data::packets::play::clientbound::BOSS_EVENT)
                    })
                    .collect();
                (
                    region.raids.raids[&raid_id].boss_players.contains(&id.0),
                    packets,
                )
            }),
            roster: scene
                .return_tick
                .map(|_| roster_snapshot(&region, raid_id, id, &unloaded)),
            sounds,
            hero: hero.map_or((0, -1), |e| (e.duration, e.amplifier)),
            spot: region
                .raids
                .raids
                .get(&raid_id)
                .and_then(|r| r.wave_spawn_pos)
                .map(BlockPos::pack),
            state: snapshot(&region.raids, raid_id, scene.omen_level),
            spawned,
        });
    }
    out
}
