//! 拴绳逐刻对拍：官方的 `Leashable.tickLeash` 和 Bamboo 的 `leash::tick_leash` 逐位比。
//!
//! 每个场景一头牛、一个玩家，可选一个栅栏 + 拴绳结。玩家逐刻走远时弹性拉扯、
//! 超距断绳；也有剪绳 / 解回 / 拆栅栏的场景。每刻比牛的位置、速度、四个朝向、
//! 随机源、绳的状态（是否拴着、牵引者种类、角动量）和掉落物数量。
//!
//! Tick-by-tick leash replay: compare vanilla `Leashable.tickLeash` with Bamboo's
//! `leash::tick_leash` bit for bit. One cow, one player, optionally a fence knot.
//! Covers elastic pull, snap, shear, untie and knot break.

use super::*;
use mc_bamboo_blocks::entity::{
    KindPublic,
    mob::{
        MobType,
        leash::{self, LeashData, LeashDelayed},
    },
};

/// 动作发生刻（各场景一致）。
const ACTION_TICK: usize = 10;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeashCase {
    name: String,
    first_id: i32,
    player_id: i32,
    cow_seed: i64,
    /// 牛的起点 `[x,y,z]`（f64 位）。
    cow: [i64; 3],
    /// 玩家起点 `[x,y,z]`（f64 位）。
    player_start: [i64; 3],
    /// 方块 `[x,y,z,stateId]`（地面 + 可选栅栏）。
    blocks: Vec<[i32; 4]>,
    /// 拴绳结的栅栏格（无则 null）。
    #[serde(default)]
    knot_pos: Option<[i32; 3]>,
    /// 起步牵引者：0 无 / 1 玩家 / 2 拴绳结。
    #[serde(default)]
    start_leash: i32,
    /// 每刻玩家 `[x,y,z,dx,dy,dz]`（f64 位）；第 0 刻不用。
    player_motion: Vec<[i64; 6]>,
    /// 轨迹里的速度是客户端已知位移时，玩家的物理速度保持零。
    /// With reported movement, the player's physics velocity stays zero.
    #[serde(default)]
    reported_movement: bool,
    frames: Vec<LeashFrame>,
}

#[derive(Debug, Deserialize, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
struct LeashFrame {
    /// 牛 `[x,y,z,dx,dy,dz]`（f64 位）。
    cow: [i64; 6],
    /// 牛 `[yRot,xRot,yHeadRot,yBodyRot]`（f32 位）。
    rot: [i32; 4],
    ground: bool,
    seed: i64,
    /// `[leashed, mayLeashed, holderKind, angularMomentumBits]`。
    /// holderKind：0 无 / 1 玩家 / 2 拴绳结。
    leash: [i64; 4],
    /// 这一刻世界里的拴绳掉落物数量。
    items: i32,
    /// 拴绳结是否还在（没有结的场景恒 false）。
    #[serde(default)]
    knot_alive: bool,
    /// 正在跑的目标类名（空格分隔），开 AI 的场景逐刻比。
    #[serde(default)]
    goals: String,
    /// 导航路径 `[nextNodeIndex, x,y,z, ...]`，开 AI 的场景逐刻比。
    #[serde(default)]
    path: Option<Vec<i32>>,
}

fn v3(bits: &[i64]) -> Vec3 {
    Vec3::new(
        f64::from_bits(bits[0] as u64),
        f64::from_bits(bits[1] as u64),
        f64::from_bits(bits[2] as u64),
    )
}

fn player_view(uid: i32, position: Vec3) -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        uid,
        uuid: Some(((1_u128 << 64) | 2).to_be_bytes()),
        position,
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator: false,
        creative: false,
        game_mode: 0,
        mining_fatigue: None,
        sneaking: false,
        sprinting: false,
        swimming: false,
        flying: false,
        invisible: false,
        explosion_knockback_resistance: 0.0,
        armor_cover: 0.0,
        main_hand: 0,
        off_hand: 0,
        team: None,
        yaw: 0.0,
        pitch: 0.0,
        combat: Default::default(),
        effects: Default::default(),
        shoulder_left: None,
        shoulder_right: None,
    }
}

impl LeashCase {
    fn level(&self) -> MobLevel {
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                bright_outside: true,
                monsters_burn: true,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: vec![player_view(self.player_id, v3(&self.player_start))],
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        }
    }

    /// 建牛（id = firstId），可选建拴绳结，设起步牵引状态。返回拴绳结 uid（-1 无）。
    fn setup(&self, world: &mut World<'_>, break_test: Option<&str>) -> i32 {
        let cow_pos = v3(&self.cow);
        let cow_id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, cow_pos));
        world.with_entity_mut(cow_id, &mut |e| {
            e.random = JavaRandom::new(self.cow_seed);
            e.y_rot = 0.0;
            e.old_position = cow_pos;
            e.set_uuid(1_u128.to_be_bytes());
            if let Some(mob) = e.kind.mob_mut() {
                mob.x_rot = 0.0;
                mob.y_rot_o = 0.0;
                mob.x_rot_o = 0.0;
                mob.y_head_rot = 0.0;
                mob.y_body_rot = 0.0;
                // `leash_ai_*` 开 AI，逐刻比牛跟着牵引者走的导航 / 目标 / 随机源；
                // 其余场景沿用 NoAI 只比拴绳物理。和 Java 的 `setNoAi(!ai)` 一致。
                mob.no_ai = !self.name.starts_with("leash_ai_");
                if self.start_leash == 1 && break_test != Some("leash_attach") {
                    mob.leash = Some(LeashData::new(
                        self.player_id,
                        LeashDelayed::Entity(((1_u128 << 64) | 2).to_be_bytes()),
                    ));
                }
            }
        });
        let mut knot_uid = -1;
        if let Some(p) = self.knot_pos {
            let kp = BlockPos::new(p[0], p[1], p[2]);
            knot_uid = world.spawn_entity(Entity::leash_knot(kp));
            if self.start_leash == 2 && break_test != Some("leash_attach") {
                world.with_entity_mut(cow_id, &mut |e| {
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.leash = Some(LeashData::new(knot_uid, LeashDelayed::Knot(kp)));
                    }
                });
            }
        }
        knot_uid
    }
}

impl Report {
    pub(super) fn replay_leash(&mut self, case: &LeashCase) {
        self.cases += 1;
        let break_test = self.break_test.clone();
        // 第 4 处改坏确认：命中 `leash_nav` 时让 `closeRangeLeashBehaviour` 不调导航，
        // 开 AI 的牛就不自己跟着牵引者走，逐刻对拍应报不一致。跑完重置，避免串场。
        mc_bamboo_blocks::entity::mob::leash::set_oracle_skip_leash_nav(
            break_test.as_deref() == Some("leash_nav"),
        );
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let knot_uid = case.setup(
            &mut World::new(&mut level, &mut ticks),
            break_test.as_deref(),
        );
        // 起步状态由 setup 直接写字段，清掉同步/生成事件，避免干扰。
        let _ = level.entities.take_mob_events();
        let _ = level.entities.take_spawn_snapshots();

        for (tick, expected) in case.frames.iter().enumerate() {
            if tick != 0 {
                let m = &case.player_motion[tick];
                // 改坏确认：玩家不走远 / 玩家速度清零。
                match break_test.as_deref() {
                    Some("leash_motion") => {
                        level.players[0].position = v3(&case.player_start);
                        level.players[0].delta = Vec3::default();
                    }
                    Some("leash_holder") => {
                        level.players[0].position = v3(&case.player_start);
                        level.players[0].delta = v3(&m[3..6]);
                    }
                    _ => {
                        level.players[0].position = v3(&m[0..3]);
                        level.players[0].delta = v3(&m[3..6]);
                    }
                }
                if case.reported_movement {
                    let player = &mut level.players[0];
                    player.combat.known_movement = std::mem::take(&mut player.delta);
                }
                // 拆栅栏场景：动作刻移除栅栏方块。
                if case.name == "leash_fence_break"
                    && tick == ACTION_TICK
                    && let Some(p) = case.knot_pos
                {
                    level.blocks.remove(&BlockPos::new(p[0], p[1], p[2]));
                }
                ticks.set_time(1000 + tick as i64);
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    if tick == ACTION_TICK {
                        match case.name.as_str() {
                            "leash_player_shear" => {
                                // 官方 `cow.dropLeash()`：清数据、断链、掉一根 LEAD。
                                let mut drop = None;
                                world.with_entity_mut(case.first_id, &mut |e| {
                                    e.with_mob(|me, mob| {
                                        drop = leash::begin_drop_leash(me, mob);
                                    });
                                });
                                if let Some(drop) = drop {
                                    leash::finish_drop_leash(&mut world, drop);
                                }
                            }
                            "leash_fence_untie" => {
                                // 官方 `setLeashedTo(player)` 内部对旧 holder（结）调
                                // `notifyLeasheeRemoved`：结上没有别的生物了就消失。
                                let mut old = None;
                                world.with_entity_mut(case.first_id, &mut |e| {
                                    if let Some(mob) = e.kind.mob_mut() {
                                        old = leash::set_leashed_to(
                                            mob,
                                            case.player_id,
                                            LeashDelayed::Entity(
                                                ((1_u128 << 64) | 2).to_be_bytes(),
                                            ),
                                        );
                                    }
                                });
                                if let Some(old) = old {
                                    mc_bamboo_blocks::entity::leash_knot::notify_leashee_removed(
                                        &mut world, old,
                                    );
                                }
                            }
                            "leash_fence_break" if knot_uid >= 0 => {
                                // 和官方一致：结先消失，牛这一刻 tickLeash 看到牵引者
                                // 已 removed → dropLeash。
                                world.with_entity_mut(knot_uid, &mut |e| e.discard());
                            }
                            _ => {}
                        }
                    }
                    world.tick_entities();
                    world.drain_effects();
                }
            }
            let _ = level.entities.take_mob_events();

            let label = format!("{} tick {tick}", case.name);
            let Some(cow) = level.entities.get(case.first_id) else {
                self.mismatch(format!("{label}: cow missing in bamboo"));
                continue;
            };
            let Some(mob) = cow.kind.mob() else {
                self.mismatch(format!("{label}: cow has no mob data"));
                continue;
            };
            let ours = LeashFrame {
                cow: [
                    cow.position.x.to_bits() as i64,
                    cow.position.y.to_bits() as i64,
                    cow.position.z.to_bits() as i64,
                    cow.delta.x.to_bits() as i64,
                    cow.delta.y.to_bits() as i64,
                    cow.delta.z.to_bits() as i64,
                ],
                rot: [
                    cow.y_rot.to_bits() as i32,
                    mob.x_rot.to_bits() as i32,
                    mob.y_head_rot.to_bits() as i32,
                    mob.y_body_rot.to_bits() as i32,
                ],
                ground: cow.on_ground,
                seed: cow.random.state(),
                leash: match &mob.leash {
                    None => [0, 0, 0, 0],
                    Some(data) => [
                        i64::from(data.holder.is_some()),
                        1,
                        if data.holder.is_some() {
                            match data.attachment {
                                LeashDelayed::Entity(_) => 1,
                                LeashDelayed::Knot(_) => 2,
                            }
                        } else {
                            0
                        },
                        data.angular_momentum.to_bits() as i64,
                    ],
                },
                items: level
                    .entities
                    .ids()
                    .iter()
                    .filter(|&&id| {
                        level
                            .entities
                            .public_at(id)
                            .is_some_and(|p| matches!(p.kind, KindPublic::Item { .. }))
                    })
                    .count() as i32,
                knot_alive: knot_uid >= 0
                    && level
                        .entities
                        .public_at(knot_uid)
                        .is_some_and(|p| !p.removed),
                goals: mob.goals.running_names_of(mob).join(" "),
                path: super::shown_path(&level, &cow, mob),
            };
            if &ours != expected {
                self.mismatch(format!(
                    "{label}: official {expected:?}\n         bamboo  {ours:?}"
                ));
            }
            self.steps += 1;
        }
        // 诊断（`MOB_ORACLE_DUMP`）：官方侧牛的位置跨度、有导航路径 / 运行目标的刻数，
        // 用来确认开 AI 的场景真的测到了「牛跟着走 / 导航 / 目标」，而不是两边都静止。
        if std::env::var_os("MOB_ORACLE_DUMP").is_some() {
            let xs: Vec<f64> = case
                .frames
                .iter()
                .map(|f| f64::from_bits(f.cow[0] as u64))
                .collect();
            let (min, max) = xs
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| {
                    (a.min(x), b.max(x))
                });
            let paths = case.frames.iter().filter(|f| f.path.is_some()).count();
            let goals = case.frames.iter().filter(|f| !f.goals.is_empty()).count();
            eprintln!(
                "{}: official x {:.3}..{:.3} (span {:.3}), path {} ticks, goals {} ticks",
                case.name,
                min,
                max,
                max - min,
                paths,
                goals
            );
        }
        println!(
            "{}: {} ticks, knot {knot_uid}",
            case.name,
            case.frames.len()
        );
    }

    pub(super) fn replay_leash_event(&mut self, case: &LeashEventCase) {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            entity::mob::interact::MobInteractRequest,
            state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
        };
        use mc_bamboo_core::Hand;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let fence = BlockPos::new(case.fence[0], case.fence[1], case.fence[2]);
        let sensor = BlockPos::new(case.sensor[0], case.sensor[1], case.sensor[2]);
        let player_id = 1025;
        let player_uuid = ((1_u128 << 64) | 2).to_be_bytes();
        let mut pview = player_view(player_id, Vec3::new(2.5, 64.0, 0.5));
        if case.name == "leash_event_mob_transfer" {
            pview.sneaking = true;
        }
        let mut level = MobLevel {
            raid: None,
            blocks: case
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(1),
            players: vec![pview],
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        };
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (cow1, cow2, knot);
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_entity(create_block_entity(sensor, false));
            cow1 = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.5, 64.0, 0.5)));
            world.with_entity_mut(cow1, &mut |e| {
                e.set_uuid(1_u128.to_be_bytes());
                if let Some(mob) = e.kind.mob_mut() {
                    mob.no_ai = true;
                }
            });
            knot = if matches!(
                case.name.as_str(),
                "leash_event_knot_tie" | "leash_event_knot_untie" | "leash_event_knot_shear"
            ) {
                Some(world.spawn_entity(Entity::leash_knot(fence)))
            } else {
                None
            };
            cow2 = if case.name == "leash_event_mob_transfer" {
                let id = world
                    .spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(3.5, 64.0, 0.5)));
                world.with_entity_mut(id, &mut |e| {
                    e.set_uuid(2_u128.to_be_bytes());
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                    }
                });
                Some(id)
            } else {
                None
            };
            match case.name.as_str() {
                "leash_event_bind_fence"
                | "leash_event_knot_tie"
                | "leash_event_mob_transfer"
                | "leash_event_mob_untie" => {
                    world.with_entity_mut(cow1, &mut |e| {
                        if let Some(mob) = e.kind.mob_mut() {
                            mob.leash =
                                Some(LeashData::new(player_id, LeashDelayed::Entity(player_uuid)));
                        }
                    });
                }
                "leash_event_knot_untie" | "leash_event_knot_shear" => {
                    let knot_id = knot.expect("knot created");
                    world.with_entity_mut(cow1, &mut |e| {
                        if let Some(mob) = e.kind.mob_mut() {
                            mob.leash = Some(LeashData::new(knot_id, LeashDelayed::Knot(fence)));
                        }
                    });
                }
                _ => {}
            }
        }
        level.game_event_listeners.observed = Some(Vec::new());
        {
            let mut world = World::new(&mut level, &mut ticks);
            match case.name.as_str() {
                "leash_event_bind_fence" => {
                    mc_bamboo_blocks::entity::leash_knot::bind_player_mobs(
                        &mut world, player_id, fence,
                    );
                }
                "leash_event_knot_tie" | "leash_event_knot_untie" => {
                    world.interact_knot(
                        knot.expect("knot"),
                        player_id,
                        player_uuid,
                        &ItemStack::empty(),
                        Hand::Main,
                        false,
                    );
                }
                "leash_event_knot_shear" => {
                    world.interact_knot(
                        knot.expect("knot"),
                        player_id,
                        player_uuid,
                        &ItemStack::new(items::SHEARS, 1),
                        Hand::Main,
                        false,
                    );
                }
                "leash_event_mob_transfer" => {
                    let req = MobInteractRequest {
                        player_uid: player_id,
                        player_uuid,
                        hand: Hand::Main,
                        held: ItemStack::empty(),
                        other_item: mc_bamboo_data::items::AIR,
                        creative: false,
                        position: Vec3::new(2.5, 64.0, 0.5),
                        player_height: 1.8,
                        sneaking: true,
                        difficulty: 2,
                        spectator: false,
                        hit_pos: None,
                    };
                    world.interact_mob(cow2.expect("cow2"), &req);
                }
                "leash_event_mob_untie" => {
                    let req = MobInteractRequest {
                        player_uid: player_id,
                        player_uuid,
                        hand: Hand::Main,
                        held: ItemStack::empty(),
                        other_item: mc_bamboo_data::items::AIR,
                        creative: false,
                        position: Vec3::new(2.5, 64.0, 0.5),
                        player_height: 1.8,
                        sneaking: false,
                        difficulty: 2,
                        spectator: false,
                        hit_pos: None,
                    };
                    world.interact_mob(cow1, &req);
                }
                _ => {}
            }
            world.drain_effects();
        }
        let ours_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            .collect();
        if ours_events != case.events {
            self.mismatch(format!(
                "{} events: official {:?}, bamboo {ours_events:?}",
                case.name, case.events
            ));
        }
        self.steps += 1;
        for (i, expected) in case.sensor_frames.iter().enumerate() {
            let now = 1001 + i as i64;
            ticks.set_time(now);
            let _ = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
            let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, &mut ticks);
            let world = World::new(&mut level, &mut ticks);
            let state = world.block_state(sensor);
            let phase = match state.get(SCULK_SENSOR_PHASE) {
                SculkSensorPhase::Inactive => 0,
                SculkSensorPhase::Active => 1,
                SculkSensorPhase::Cooldown => 2,
            };
            let power = state.get(POWER);
            let freq = world
                .block_entity::<SculkSensorEntity>(sensor)
                .map(|entity| entity.last_frequency())
                .unwrap_or(0);
            let ours = [phase, power, freq];
            if ours != *expected {
                self.mismatch(format!(
                    "{} sensor tick {}: official {expected:?}, bamboo {ours:?}",
                    case.name,
                    i + 1
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} sensor ticks", case.name, case.sensor_frames.len());
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeashEventCase {
    name: String,
    blocks: Vec<[i32; 4]>,
    fence: [i32; 3],
    sensor: [i32; 3],
    events: Vec<String>,
    sensor_frames: Vec<[i32; 3]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AttachedDestroyCase {
    name: String,
    blocks: Vec<[i32; 4]>,
    sensor: [i32; 3],
    target_alive: bool,
    cow_leashed: bool,
    drops: Vec<i32>,
    sounds: Vec<i32>,
    events: Vec<String>,
    sensor_frames: Vec<[i32; 3]>,
}

impl Report {
    /// 拴绳结与悬挂实体摧毁对拍：复现玩家左键 / TNT 爆炸，比对目标存活、拴绳状态、
    /// 掉落物、音效、游戏事件与幽匿感测体 12 刻读数。
    ///
    /// Leash-knot and hanging-entity destruction replay: reproduces player attack or TNT
    /// explosion and compares target survival, leash state, drops, sounds, game events
    /// and 12 ticks of sculk sensor readings.
    pub(super) fn replay_attached_destroy(&mut self, case: &AttachedDestroyCase) {
        use mc_bamboo_blocks::{
            Effect,
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            entity::{
                Entity, EntityKind,
                hanging::HangingHurt,
                mob::leash::{LeashData, LeashDelayed},
            },
            state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
        };
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        // `_invulnerable`：目标带 `Invulnerable`，其余照去掉后缀的那一题。
        // `_invulnerable`: the target carries `Invulnerable`; the rest follows the case without
        // the suffix.
        let base = case.name.strip_suffix("_invulnerable");
        let invulnerable = base.is_some();
        let base = base.unwrap_or(&case.name);
        let is_knot = base.starts_with("attached_destroy_knot_");
        let is_painting = base.starts_with("attached_destroy_painting_");
        let is_tnt = base.ends_with("_tnt");
        let creative = base.ends_with("_creative");
        let anchor = BlockPos::new(4, 64, 0);
        let sensor = BlockPos::new(case.sensor[0], case.sensor[1], case.sensor[2]);
        let player_id = 1025;
        let mut pview = player_view(
            player_id,
            Vec3::new(3.0, 64.0, if is_knot { 0.5 } else { 2.0 }),
        );
        pview.creative = creative;
        pview.game_mode = if creative { 1 } else { 0 };
        let mut level = MobLevel {
            raid: None,
            blocks: case
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(1),
            players: vec![pview],
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        };
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (target_uid, cow_uid);
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_entity(create_block_entity(sensor, false));
            if is_knot {
                let knot_uid = world.spawn_entity(Entity::leash_knot(anchor));
                let cow = world.spawn_entity(Entity::by_mob_type(
                    MobType::Cow,
                    Vec3::new(4.5, 64.0, if is_tnt { -6.5 } else { -2.5 }),
                ));
                world.with_entity_mut(cow, &mut |e| {
                    e.set_uuid(1_u128.to_be_bytes());
                    if let Some(mob) = e.kind.mob_mut() {
                        mob.no_ai = true;
                        mob.leash = Some(LeashData::new(knot_uid, LeashDelayed::Knot(anchor)));
                    }
                });
                target_uid = knot_uid;
                cow_uid = Some(cow);
            } else if is_painting {
                let mut painting = Entity::painting(
                    BlockPos::new(4, 64, 1),
                    Direction::South,
                    mc_bamboo_data::painting::DEFAULT_VARIANT,
                );
                if let EntityKind::Painting(p) = &mut painting.kind {
                    p.invulnerable = invulnerable;
                }
                target_uid = world.spawn_entity(painting);
                cow_uid = None;
            } else {
                let mut frame =
                    Entity::item_frame(BlockPos::new(4, 64, 1), Direction::South, false);
                if let EntityKind::ItemFrame(f) = &mut frame.kind {
                    f.invulnerable = invulnerable;
                    if base.starts_with("attached_destroy_item_frame_pop")
                        || base == "attached_destroy_item_frame_tnt"
                    {
                        f.item = ItemStack::new(items::DIAMOND, 1);
                    }
                }
                target_uid = world.spawn_entity(frame);
                cow_uid = None;
            }
        }

        level.game_event_listeners.observed = Some(Vec::new());
        let ours_target_alive;
        let mut ours_sounds = Vec::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            if is_tnt {
                let tnt_pos = if is_knot {
                    Vec3::new(4.5, 64.0, 2.0)
                } else {
                    Vec3::new(3.5, 64.0, 2.5)
                };
                let tnt_uid = world.spawn_entity(Entity::primed_tnt(tnt_pos, 0.0));
                let source = Box::new(world.entity(tnt_uid).expect("tnt").split().public);
                world.remove_entity(tnt_uid);
                let blast_center = Vec3::new(
                    tnt_pos.x,
                    tnt_pos.y + f64::from(0.98_f32) * 0.0625,
                    tnt_pos.z,
                );
                world.explode_tnt(blast_center, 4.0, source, None);
            } else {
                let _ = world.hurt_hanging(
                    target_uid,
                    HangingHurt::player(creative).with_source(Some(player_id)),
                );
            }
            ours_target_alive = world
                .level()
                .entities_table()
                .public_at(target_uid)
                .is_some_and(|p| !p.removed);
            if cow_uid.is_some() {
                world.tick_entities();
            }
            for eff in world.drain_effects() {
                if let Effect::Sound { sound, .. } = eff {
                    ours_sounds.push(sound);
                }
            }
        }

        if ours_target_alive != case.target_alive {
            self.mismatch(format!(
                "{} targetAlive: official {}, bamboo {ours_target_alive}",
                case.name, case.target_alive
            ));
        }
        self.steps += 1;

        let ours_cow_leashed = cow_uid.is_some_and(|uid| {
            level
                .entities
                .get(uid)
                .is_some_and(|e| e.kind.mob().is_some_and(|mob| mob.leash.is_some()))
        });
        if ours_cow_leashed != case.cow_leashed {
            self.mismatch(format!(
                "{} cowLeashed: official {}, bamboo {ours_cow_leashed}",
                case.name, case.cow_leashed
            ));
        }
        self.steps += 1;

        let mut ours_drops: Vec<i32> = World::new(&mut level, &mut ticks)
            .live_entities()
            .into_iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Item(item) => {
                    if is_tnt && is_knot && item.stack.item == items::OAK_FENCE {
                        None
                    } else {
                        Some(item.stack.item)
                    }
                }
                _ => None,
            })
            .collect();
        ours_drops.sort_unstable();
        if ours_drops != case.drops {
            self.mismatch(format!(
                "{} drops: official {:?}, bamboo {ours_drops:?}",
                case.name, case.drops
            ));
        }
        self.steps += 1;

        if ours_sounds != case.sounds {
            self.mismatch(format!(
                "{} sounds: official {:?}, bamboo {ours_sounds:?}",
                case.name, case.sounds
            ));
        }
        self.steps += 1;

        let ours_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            .collect();
        if ours_events != case.events {
            self.mismatch(format!(
                "{} events: official {:?}, bamboo {ours_events:?}",
                case.name, case.events
            ));
        }
        self.steps += 1;

        for (i, expected) in case.sensor_frames.iter().enumerate() {
            let now = 1001 + i as i64;
            ticks.set_time(now);
            let _ = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
            let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, &mut ticks);
            let world = World::new(&mut level, &mut ticks);
            let state = world.block_state(sensor);
            let phase = match state.get(SCULK_SENSOR_PHASE) {
                SculkSensorPhase::Inactive => 0,
                SculkSensorPhase::Active => 1,
                SculkSensorPhase::Cooldown => 2,
            };
            let power = state.get(POWER);
            let freq = world
                .block_entity::<SculkSensorEntity>(sensor)
                .map(|entity| entity.last_frequency())
                .unwrap_or(0);
            let ours = [phase, power, freq];
            if ours != *expected {
                self.mismatch(format!(
                    "{} sensor tick {}: official {expected:?}, bamboo {ours:?}",
                    case.name,
                    i + 1
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} sensor ticks", case.name, case.sensor_frames.len());
    }
}
