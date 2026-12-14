//! 凋灵存档往返：官方 `WitherBoss.addAdditionalSaveData` / `readAdditionalSaveData`
//! 的 `Invul` 键（无敌刻数）以及通用键逐键对拍。
//!
//! Wither save parity: round-trip the `Invul` key (invulnerability ticks) of
//! vanilla `WitherBoss.addAdditionalSaveData` / `readAdditionalSaveData` plus
//! the common keys.

use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherSaveCase {
    invul: i32,
    nbt: String,
    reloaded: String,
}

const WITHER_SAVE_KEYS: &[&str] = &["Invul", "Health", "Pos", "Motion", "Rotation", "UUID"];

impl Report {
    pub(super) fn replay_wither_save(&mut self, case: &WitherSaveCase) {
        use mc_bamboo_blocks::entity::{
            Entity,
            mob::{MobType, nbt},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let label = format!("wither save Invul {}", case.invul);
        let official = match mc_bamboo_nbt::parse_snbt(&case.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: SNBT does not parse: {error:?}"));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&case.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: reloaded SNBT does not parse: {error:?}"));
                return;
            }
        };
        let mut entity = Entity::by_mob_type(MobType::Wither, Vec3::default());
        if let Err(error) = nbt::load_into(&mut entity, &official) {
            self.mismatch(format!("{label}: load failed: {error:?}"));
            return;
        }
        let ours = match nbt::write_mob(&entity.split()) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: save failed: {error:?}"));
                return;
            }
        };
        // 四处改坏确认：分别把生产代码算出的 `Invul` / `Health` / `Pos` / `Rotation`
        // 写坏，逐键比较都要报差异。
        // Four break checks: corrupt each of the production values `Invul`,
        // `Health`, `Pos` and `Rotation`; every key comparison must report a mismatch.
        let broken = self.break_test.clone();
        for key in WITHER_SAVE_KEYS {
            let expected =
                super::small_mob::save_field(&reloaded, key).map(super::small_mob::canonical_tag);
            let mut actual =
                super::small_mob::save_field(&ours, key).map(super::small_mob::canonical_tag);
            match (broken.as_deref(), *key) {
                (Some("wither_save_invul"), "Invul") => {
                    actual = Some(mc_bamboo_nbt::Tag::Int(case.invul.wrapping_add(1)));
                }
                (Some("wither_save_health"), "Health") => {
                    actual = Some(mc_bamboo_nbt::Tag::Float(0.0));
                }
                (Some("wither_save_pos"), "Pos") => actual = None,
                (Some("wither_save_rotation"), "Rotation") => actual = None,
                _ => {}
            }
            if expected != actual {
                self.mismatch(format!(
                    "{label} {key}: official {expected:?}, bamboo {actual:?}"
                ));
            }
        }
        println!("{label}: checked");
    }
}

/// 无敌期逐刻帧：`[invul, health, x, y, z, dx, dy, dz, yRot, xRot,
/// headX0, headX1, headY0, headY1, mobSeed, levelSeed]`（浮点是原始位）。
///
/// Invulnerability-phase frame: floats are raw bits.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherInvulCase {
    name: String,
    first_id: i32,
    invul: i32,
    pattern: Option<WitherPattern>,
    mob_seed: i64,
    level_seed: i64,
    cells: Vec<[i32; 5]>,
    events: Vec<[i32; 5]>,
    heads: Vec<[i32; 3]>,
    frames: Vec<[i64; 16]>,
}

#[derive(Debug, Deserialize)]
struct WitherPattern {
    difficulty: i32,
    /// 九格各自的 [x, y, z, 放置后, 检查后]。
    /// The nine cells [x, y, z, before and after the pattern check].
    cells: [[i32; 5]; 9],
    events: Vec<[i32; 5]>,
}

impl WitherPattern {
    fn place(
        &self,
        level: &mut MobLevel,
        ticks: &mut mc_bamboo_blocks::BlockTicks,
    ) -> Result<Option<i32>, String> {
        use mc_bamboo_blocks::{Actor, Effect, World};
        use mc_bamboo_core::Vec3;

        level.facts.difficulty = self.difficulty;
        for [x, y, z, state, _] in self.cells {
            level
                .blocks
                .insert(BlockPos::new(x, y, z), BlockState(state as u32));
        }
        let actor = Actor {
            uid: 0,
            uuid: [0; 16],
            position: Vec3::new(0.5, 64.0, 3.0),
            yaw: 180.0,
            head_yaw: 180.0,
            pitch: 0.0,
            secondary_use: false,
            main_hand: mc_bamboo_data::items::WITHER_SKELETON_SKULL,
            off_hand: mc_bamboo_data::items::AIR,
            eye_height: 1.62,
            block_interaction_range: 4.5,
            may_build: true,
            prevents_block_drops: false,
            can_use_game_master_blocks: false,
            text_filtering: false,
            respawn: None,
        };
        let mut world = World::new(level, ticks);
        let pos = BlockPos::new(0, 66, 0);
        world
            .block_state(pos)
            .set_placed_by(&mut world, pos, &actor);
        let events: Vec<_> = world
            .drain_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Destroyed { pos, state, .. } => {
                    Some([2001, pos.x, pos.y, pos.z, state.0 as i32])
                }
                Effect::LevelEvent {
                    event, pos, data, ..
                } => Some([event, pos.x, pos.y, pos.z, data]),
                _ => None,
            })
            .collect();
        if events != self.events {
            return Err(format!(
                "pattern events: official {:?}, bamboo {events:?}",
                self.events
            ));
        }
        for [x, y, z, _, after] in self.cells {
            let state = world.block_state(BlockPos::new(x, y, z));
            if state.0 != after as u32 {
                return Err(format!(
                    "pattern ({x},{y},{z}): official {after}, bamboo {state:?}"
                ));
            }
        }
        let ids = world.entity_ids();
        match ids.as_slice() {
            [] => Ok(None),
            [id] if world.entity(*id).is_some_and(|e| {
                e.kind.mob().is_some_and(|mob| {
                    mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Wither
                })
            }) =>
            {
                Ok(Some(*id))
            }
            _ => Err(format!("unexpected entities after pattern check: {ids:?}")),
        }
    }
}

impl WitherInvulCase {
    fn level(&self) -> MobLevel {
        let mut blocks = Vec::new();
        for x in -15..=15 {
            for z in -15..=15 {
                blocks.push((
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                ));
            }
        }
        MobLevel {
            raid: None,
            blocks: blocks.into_iter().collect(),
            random: LevelRandom::new(self.level_seed),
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            explosion_break: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
        }
    }
}

impl Report {
    /// 逐刻重放官方无敌期：Invul 递减、每 10 刻回血、头朝向和两种随机源。
    ///
    /// Replay the official invulnerability phase tick by tick.
    pub(super) fn replay_wither_invul(&mut self, case: &WitherInvulCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, JavaRandom, mob::MobType},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let before = self.mismatches.len();
        let broken = self.break_test.as_deref();
        if case.name == "wither_heads_player" && broken != Some("wither_player") {
            let game = mc_bamboo_game::ReplayPlayers::new(
                2,
                &[mc_bamboo_game::ReplayPlayerSetup {
                    id: case.first_id + 1,
                    uuid: 2,
                    name: "WitherTarget".into(),
                    position: Vec3::new(8.5, 64.0, 0.5),
                    health: 20.0,
                    seed: 3,
                    creative: false,
                }],
            );
            level.players = game.views();
            level.game = Some(game);
        }
        let id = if let Some(pattern) = &case.pattern {
            // 从放下最后一个头颅的方块回调开始（地面和墙上头颅都有）。
            // Start at the placement callback of the last skull (floor and wall skulls).
            let id = match pattern.place(&mut level, &mut ticks) {
                Ok(Some(id)) if !case.frames.is_empty() => id,
                Ok(None) if case.frames.is_empty() => {
                    println!("{}: rejected pattern", case.name);
                    return;
                }
                Ok(found) => {
                    self.mismatch(format!("{}: unexpected summon result {found:?}", case.name));
                    return;
                }
                Err(message) => {
                    self.mismatch(format!("{}: {message}", case.name));
                    return;
                }
            };
            let mut world = World::new(&mut level, &mut ticks);
            world.with_entity_mut(id, &mut |entity| {
                entity.random = JavaRandom::from_state(case.mob_seed);
                entity.set_uuid([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
            });
            id
        } else if case.cells.is_empty() {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::by_mob_type(MobType::Wither, Vec3::new(0.5, 64.0, 0.5));
            let id = world.spawn_entity(entity);
            world.with_entity_mut(id, &mut |entity| {
                entity.y_rot = 0.0;
                entity.old_position = Vec3::new(0.5, 64.0, 0.5);
                entity.random = JavaRandom::from_state(case.mob_seed);
                entity.with_mob(|me, mob| {
                    me.set_uuid([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                    mob.health = 100.0;
                    mob.x_rot = 0.0;
                    mob.wither.invulnerable_ticks = case.invul;
                });
            });
            id
        } else {
            if case.name.ends_with("_peaceful") {
                level.facts.difficulty = 0;
            }
            for &[x, y, z, initial, _] in &case.cells {
                level
                    .blocks
                    .insert(BlockPos::new(x, y, z), BlockState(initial as u32));
            }
            if broken == Some("wither_pattern") {
                level
                    .blocks
                    .insert(BlockPos::new(0, 64, 0), BlockState::AIR);
            }
            let mut world = World::new(&mut level, &mut ticks);
            let pos = BlockPos::new(0, 66, 0);
            let actor = hanging::actor_for(mc_bamboo_data::items::WITHER_SKELETON_SKULL);
            world
                .block_state(pos)
                .set_placed_by(&mut world, pos, &actor);
            for &[x, y, z, _, expected] in &case.cells {
                let pos = BlockPos::new(x, y, z);
                let state = world.block_state(pos).0 as i32;
                if state != expected {
                    self.mismatch(format!(
                        "{} {pos:?}: official {expected}, bamboo {state}",
                        case.name
                    ));
                }
            }
            let events: Vec<_> = world
                .drain_effects()
                .into_iter()
                .filter_map(|effect| match effect {
                    mc_bamboo_blocks::Effect::Destroyed { pos, state, .. } => {
                        Some([2001, pos.x, pos.y, pos.z, state.0 as i32])
                    }
                    _ => None,
                })
                .collect();
            if events != case.events {
                self.mismatch(format!(
                    "{} events: official {:?}, bamboo {events:?}",
                    case.name, case.events
                ));
            }
            world.with_entity_mut(case.first_id, &mut |entity| {
                entity.random = JavaRandom::from_state(case.mob_seed);
            });
            case.first_id
        };
        let spawned = level.entities.take_spawn_snapshots();
        if spawned.len() != usize::from(!case.frames.is_empty()) {
            self.mismatch(format!(
                "{} spawn count: official {}, bamboo {}",
                case.name,
                usize::from(!case.frames.is_empty()),
                spawned.len()
            ));
        }
        assert_eq!(case.frames.len(), case.heads.len());
        let broken = self.break_test.as_deref() == Some("wither_invul");
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                let _ = world.drain_effects();
            }
            let Some(entity) = level.entities.get(id) else {
                self.mismatch(format!("{} tick {tick}: wither missing", case.name));
                self.steps += 1;
                continue;
            };
            let mob = entity.kind.mob().expect("wither is a mob");
            if mob.wither.targets != case.heads[tick] {
                self.mismatch(format!(
                    "{} tick {tick} heads: official {:?}, bamboo {:?}",
                    case.name, case.heads[tick], mob.wither.targets
                ));
            }
            let mut ours = [
                i64::from(mob.wither.invulnerable_ticks),
                i64::from(mob.health.to_bits() as i32),
                entity.position.x.to_bits() as i64,
                entity.position.y.to_bits() as i64,
                entity.position.z.to_bits() as i64,
                entity.delta.x.to_bits() as i64,
                entity.delta.y.to_bits() as i64,
                entity.delta.z.to_bits() as i64,
                i64::from(entity.y_rot.to_bits() as i32),
                i64::from(mob.x_rot.to_bits() as i32),
                i64::from(mob.wither.x_rot_heads[0].to_bits() as i32),
                i64::from(mob.wither.x_rot_heads[1].to_bits() as i32),
                i64::from(mob.wither.y_rot_heads[0].to_bits() as i32),
                i64::from(mob.wither.y_rot_heads[1].to_bits() as i32),
                entity.random.state(),
                level.random.source().seed(),
            ];
            if broken {
                ours[0] += 1;
            }
            if &ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        self.label_break(
            before,
            &[
                ("wither_invul", "wither_invul"),
                ("wither_pattern", "wither_pattern_"),
                ("wither_player", "wither_heads_"),
            ],
            &case.name,
        );
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}

/// 无敌期结束爆炸场景的逐刻帧：16 个凋灵字段 + 事件表。
///
/// A frame of the explosion scene: 16 wither fields plus the event table.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherExplodeFrame {
    w: [i64; 16],
    ev: Vec<Vec<i64>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherExplodeCase {
    name: String,
    first_id: i32,
    invul: i32,
    mob_seed: i64,
    level_seed: i64,
    frames: Vec<WitherExplodeFrame>,
}

impl WitherExplodeCase {
    fn level(&self) -> MobLevel {
        // 基岩地板是 `#wither_immune`，爆炸不破坏方块，场景只验证触发与事件。
        // The bedrock floor is `#wither_immune`, so the blast destroys nothing.
        let mut blocks = Vec::new();
        for x in -15..=15 {
            for z in -15..=15 {
                blocks.push((
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::BEDROCK),
                ));
            }
        }
        MobLevel {
            raid: None,
            blocks: blocks.into_iter().collect(),
            random: LevelRandom::new(self.level_seed),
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            explosion_break: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
        }
    }
}

/// 把这一刻的 `Effect` 规范化成和 Java 侧一致的事件表（按字典序排序）。
///
/// Normalize this tick's `Effect`s into the same event table as the Java side.
fn normalize_effects(effects: Vec<mc_bamboo_blocks::Effect>) -> Vec<Vec<i64>> {
    use mc_bamboo_blocks::Effect;
    let mut out = Vec::new();
    for effect in effects {
        match effect {
            Effect::Explode { radius, .. } => {
                out.push(vec![1, i64::from(radius.to_bits())]);
            }
            Effect::GlobalLevelEvent { event, pos, data } => {
                out.push(vec![
                    2,
                    i64::from(event),
                    i64::from(pos.x),
                    i64::from(pos.y),
                    i64::from(pos.z),
                    i64::from(data),
                ]);
            }
            Effect::LevelEvent {
                event, pos, data, ..
            } => {
                out.push(vec![
                    3,
                    i64::from(event),
                    i64::from(pos.x),
                    i64::from(pos.y),
                    i64::from(pos.z),
                    i64::from(data),
                ]);
            }
            _ => {}
        }
    }
    out.sort();
    out
}

impl Report {
    /// 逐刻重放无敌期结束：Invul 递减、爆炸、1023 全服事件、两种随机源。
    ///
    /// Replay the end of the invulnerability phase: Invul decay, explosion,
    /// the global 1023 event, and both random sources.
    pub(super) fn replay_wither_explode(&mut self, case: &WitherExplodeCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, JavaRandom, mob::MobType},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let id = {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::by_mob_type(MobType::Wither, Vec3::new(0.5, 64.0, 0.5));
            let id = world.spawn_entity(entity);
            world.with_entity_mut(id, &mut |entity| {
                entity.y_rot = 0.0;
                entity.old_position = Vec3::new(0.5, 64.0, 0.5);
                entity.random = JavaRandom::from_state(case.mob_seed);
                entity.with_mob(|me, mob| {
                    me.set_uuid([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                    mob.health = 100.0;
                    mob.x_rot = 0.0;
                    mob.wither.invulnerable_ticks = case.invul;
                });
            });
            id
        };
        let _ = level.entities.take_spawn_snapshots();
        let broken = self.break_test.as_deref() == Some("wither_explode");
        for (tick, expected) in case.frames.iter().enumerate() {
            let mut ev = Vec::new();
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                ev = normalize_effects(world.drain_effects());
            }
            let Some(entity) = level.entities.get(id) else {
                self.mismatch(format!("{} tick {tick}: wither missing", case.name));
                self.steps += 1;
                continue;
            };
            if broken {
                // 改坏确认：把爆炸事件的半径位清零，只有爆炸那一刻会报差异。
                // Break check: zero the explosion radius bits; only the
                // explosion tick reports a mismatch.
                for event in &mut ev {
                    if event.first() == Some(&1) {
                        event[1] = 0;
                    }
                }
            }
            let mob = entity.kind.mob().expect("wither is a mob");
            let ours = [
                i64::from(mob.wither.invulnerable_ticks),
                i64::from(mob.health.to_bits() as i32),
                entity.position.x.to_bits() as i64,
                entity.position.y.to_bits() as i64,
                entity.position.z.to_bits() as i64,
                entity.delta.x.to_bits() as i64,
                entity.delta.y.to_bits() as i64,
                entity.delta.z.to_bits() as i64,
                i64::from(entity.y_rot.to_bits() as i32),
                i64::from(mob.x_rot.to_bits() as i32),
                i64::from(mob.wither.x_rot_heads[0].to_bits() as i32),
                i64::from(mob.wither.x_rot_heads[1].to_bits() as i32),
                i64::from(mob.wither.y_rot_heads[0].to_bits() as i32),
                i64::from(mob.wither.y_rot_heads[1].to_bits() as i32),
                entity.random.state(),
                level.random.source().seed(),
            ];
            if ours != expected.w || ev != expected.ev {
                self.mismatch(format!(
                    "{} tick {tick}: official w {:?} ev {:?}, bamboo w {:?} ev {:?}",
                    case.name, expected.w, expected.ev, ours, ev
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}

/// 凋灵之首命中牛的逐刻帧：`[x,y,z,dx,dy,dz,yRot,xRot,removed,cowHealth,
/// cowDx,cowDy,cowDz,levelSeed,witherDuration,witherAmplifier]`。
///
/// Frame of the wither-skull-hits-cow scene (raw float/double bits).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherSkullCase {
    name: String,
    first_id: i32,
    /// 被瞄准的牛。 / The cow aimed at.
    cow: [f64; 3],
    /// 骑在凋灵上的牛（原始位），没有就是 `null`。
    /// The cow riding the wither (raw bits), or `null`.
    rider: Option<[i64; 3]>,
    start: [f64; 3],
    direction: [f64; 3],
    frames: Vec<[i64; 16]>,
}

impl WitherSkullCase {
    fn level(&self) -> MobLevel {
        let mut blocks = Vec::new();
        for x in -4..=4 {
            for z in -4..=12 {
                blocks.push((
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::BEDROCK),
                ));
            }
        }
        MobLevel {
            raid: None,
            blocks: blocks.into_iter().collect(),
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            explosion_break: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
        }
    }
}

impl Report {
    /// 逐刻重放一枚凋灵之首命中牛：射弹轨迹、牛血量 / 击退、凋零效果、世界随机源。
    ///
    /// Replay a wither skull hitting a cow: projectile track, cow health /
    /// knockback, wither effect and the world random source.
    pub(super) fn replay_wither_skull(&mut self, case: &WitherSkullCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, mob::MobType, wither_skull::WitherSkullShot},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let broken = self.break_test.as_deref() == Some("wither_skull");
        let mut level = case.level();
        let before = self.mismatches.len();
        if case.name == "wither_skull_water" && self.break_test.as_deref() != Some("wither_water") {
            for y in 64..=67 {
                for z in 2..=5 {
                    level.blocks.insert(
                        BlockPos::new(0, y, z),
                        BlockState(mc_bamboo_data::blocks::WATER),
                    );
                }
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let start = Vec3::new(case.start[0], case.start[1], case.start[2]);
        let direction = Vec3::new(case.direction[0], case.direction[1], case.direction[2]);
        let (skull_id, cow_id) = {
            let mut world = World::new(&mut level, &mut ticks);
            // ID 和 Java 夹具一样：凋之首 firstId，凋灵 +1，牛 +2，骑在凋灵上的牛 +3。
            // Ids follow the Java fixture: skull firstId, wither +1, cow +2, rider +3.
            let skull_id = world.spawn_wither_skull_shot(&WitherSkullShot {
                position: start,
                direction,
                dangerous: false,
                owner: Some(case.first_id + 1),
                owner_uuid: None,
                // Java 夹具里 owner 凋灵 `snapTo(..., 0, 0)`，初始朝向是 (0, 0)。
                // The Java fixture's owner wither is spawned facing (0, 0).
                owner_y_rot: 0.0,
                owner_x_rot: 0.0,
            });
            let wither_id = world.spawn_entity(Entity::by_mob_type(
                MobType::Wither,
                Vec3::new(0.5, 64.0, 0.5),
            ));
            let cow_id = world.spawn_entity(Entity::by_mob_type(
                MobType::Cow,
                Vec3::new(case.cow[0], case.cow[1], case.cow[2]),
            ));
            if let Some(rider) = case.rider {
                let at = Vec3::new(
                    f64::from_bits(rider[0] as u64),
                    f64::from_bits(rider[1] as u64),
                    f64::from_bits(rider[2] as u64),
                );
                let rider_id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, at));
                world.with_entity_mut(rider_id, &mut |entity| {
                    entity.position = at;
                    entity.vehicle = Some(wither_id);
                });
                world.with_entity_mut(wither_id, &mut |entity| entity.passengers.push(rider_id));
            }
            (skull_id, cow_id)
        };
        let _ = level.entities.take_spawn_snapshots();
        let mut last_skull: Option<Entity> = None;
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                // 只 tick 射弹，牛作为命中目标留在名单里（不跑物理）。
                // Tick only the skull; the cow stays as a hit target.
                if let Some(kept) = world.tick_one_entity_kept(skull_id) {
                    last_skull = Some(kept);
                }
                let _ = world.drain_effects();
            }
            let entity = level.entities.get(skull_id).or(last_skull.clone());
            let (position, delta, yaw, pitch, removed) = match &entity {
                Some(entity) => {
                    let pitch = match &entity.kind {
                        EntityKind::WitherSkull(skull) => skull.pitch,
                        _ => 0.0,
                    };
                    (
                        entity.position,
                        entity.delta,
                        entity.y_rot,
                        pitch,
                        i64::from(entity.removed),
                    )
                }
                None => (Vec3::default(), Vec3::default(), 0.0, 0.0, 1),
            };
            let (cow_health, cow_delta, wither_duration, wither_amplifier) =
                match level.entities.get(cow_id) {
                    Some(cow) => {
                        let mob = cow.kind.mob().expect("cow is a mob");
                        let effect = mob
                            .effects
                            .get(mc_bamboo_data::registries::mob_effect::WITHER);
                        (
                            mob.health.to_bits() as i32 as i64,
                            cow.delta,
                            effect.map_or(0, |e| i64::from(e.duration)),
                            effect.map_or(0, |e| i64::from(e.amplifier)),
                        )
                    }
                    None => (0, Vec3::default(), 0, 0),
                };
            let mut ours = [
                position.x.to_bits() as i64,
                position.y.to_bits() as i64,
                position.z.to_bits() as i64,
                delta.x.to_bits() as i64,
                delta.y.to_bits() as i64,
                delta.z.to_bits() as i64,
                i64::from(yaw.to_bits() as i32),
                i64::from(pitch.to_bits() as i32),
                removed,
                cow_health,
                cow_delta.x.to_bits() as i64,
                cow_delta.y.to_bits() as i64,
                cow_delta.z.to_bits() as i64,
                level.random.source().seed(),
                wither_duration,
                wither_amplifier,
            ];
            if broken {
                // 改坏确认：把射弹 x 改一位，逐刻都报错。
                // Break check: shift the projectile x by one bit.
                ours[0] += 1;
            }
            if &ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        self.label_break(
            before,
            &[("wither_water", "wither_skull_water")],
            &case.name,
        );
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}

/// 半血凋灵弹箭的逐刻帧：`[x,y,z,dx,dy,dz,yRot,xRot,removed,witherHealth,
/// arrowSeed,levelSeed]`（浮点是原始位）。
///
/// Frame of the half-health wither deflecting an arrow (raw float/double bits).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherArrowCase {
    name: String,
    first_id: i32,
    frames: Vec<[i64; 12]>,
}

impl WitherArrowCase {
    fn level(&self) -> MobLevel {
        let mut blocks = Vec::new();
        for x in -4..=4 {
            for z in -4..=4 {
                blocks.push((
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                ));
            }
        }
        MobLevel {
            raid: None,
            blocks: blocks.into_iter().collect(),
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            explosion_break: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
        }
    }
}

impl Report {
    /// 逐刻重放半血凋灵把箭弹开：箭轨迹、凋灵血量（不减）、两种随机源。
    ///
    /// Replay a half-health wither deflecting an arrow: arrow track, wither
    /// health (unchanged) and both random sources.
    pub(super) fn replay_wither_arrow(&mut self, case: &WitherArrowCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, JavaRandom, mob::MobType},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let broken = self.break_test.as_deref() == Some("wither_arrow");
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let velocity = Vec3::new(0.8, 0.0, 0.0);
        let start = Vec3::new(0.5, 64.5, 0.5);
        let (arrow_id, wither_id) = {
            let mut world = World::new(&mut level, &mut ticks);
            let wither = Entity::by_mob_type(MobType::Wither, Vec3::new(3.5, 64.0, 0.5));
            let wither_id = world.spawn_entity(wither);
            // 半血（150 / 300）触发 `isPowered()` 的箭免疫。
            // Half health (150 / 300) triggers the arrow immunity of `isPowered()`.
            world.with_entity_mut(wither_id, &mut |entity| {
                entity.with_mob(|_, mob| mob.health = 150.0);
            });
            let mut arrow = Entity::arrow(start);
            arrow.delta = velocity;
            let arrow_id = world.spawn_entity(arrow);
            // 官方场景生成后把箭的随机源钉死成 `RandomSource.create(11)`。
            // The official fixture pins the arrow random after spawning.
            world.with_entity_mut(arrow_id, &mut |entity| {
                entity.random = JavaRandom::new(11);
                entity.y_rot = 0.0;
                if let EntityKind::Arrow(arrow) = &mut entity.kind {
                    arrow.pitch = 0.0;
                }
            });
            (arrow_id, wither_id)
        };
        let mut last_arrow: Option<Entity> = None;
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(kept) = world.tick_one_entity_kept(arrow_id) {
                    last_arrow = Some(kept);
                }
                let _ = world.drain_effects();
            }
            let entity = level.entities.get(arrow_id).or(last_arrow.clone());
            let (position, delta, yaw, pitch, removed, arrow_seed) = match &entity {
                Some(entity) => {
                    let pitch = match &entity.kind {
                        EntityKind::Arrow(arrow) => arrow.pitch,
                        _ => 0.0,
                    };
                    (
                        entity.position,
                        entity.delta,
                        entity.y_rot,
                        pitch,
                        i64::from(entity.removed),
                        entity.random.state(),
                    )
                }
                None => (Vec3::default(), Vec3::default(), 0.0, 0.0, 1, 0),
            };
            let wither_health = level
                .entities
                .get(wither_id)
                .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
                .map_or(0, |health| health.to_bits() as i32 as i64);
            let mut ours = [
                position.x.to_bits() as i64,
                position.y.to_bits() as i64,
                position.z.to_bits() as i64,
                delta.x.to_bits() as i64,
                delta.y.to_bits() as i64,
                delta.z.to_bits() as i64,
                i64::from(yaw.to_bits() as i32),
                i64::from(pitch.to_bits() as i32),
                removed,
                wither_health,
                arrow_seed,
                level.random.source().seed(),
            ];
            if broken {
                // 改坏确认：把箭的 dx 改一位。
                // Break check: shift the arrow's dx by one bit.
                ours[3] = ours[3].wrapping_add(1);
            }
            if &ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}

/// 凋灵破坏方块的逐刻帧：扫描区 36 格 `1=还在 / 0=空气` + 两种随机源。
///
/// Frame of the block-destruction scene: 36 scan cells (1=present, 0=air)
/// plus both random sources.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherDestroyFrame {
    b: Vec<i64>,
    mob_seed: i64,
    level_seed: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WitherDestroyCase {
    name: String,
    first_id: i32,
    mob_seed: i64,
    frames: Vec<WitherDestroyFrame>,
}

impl WitherDestroyCase {
    fn level(&self) -> MobLevel {
        let mut blocks = Vec::new();
        for x in -6..=6 {
            for z in -6..=6 {
                blocks.push((
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::BEDROCK),
                ));
            }
        }
        // 扫描区里远离凋灵身体的格子放 STONE；(0, *, 0) 留空。`wither_destroy_snow` 的最底
        // 一层是三层雪。
        // Stone fills the scan area away from the wither's column (0, *, 0); in
        // `wither_destroy_snow` the bottom layer is three snow layers.
        let snow = self.name.ends_with("_snow");
        for x in -1..=1 {
            for y in 64..=67 {
                for z in -1..=1 {
                    if x == 0 && z == 0 {
                        continue;
                    }
                    let state = if snow && y == 64 {
                        BlockState(mc_bamboo_data::blocks::SNOW)
                            .with(mc_bamboo_blocks::state::LAYERS, 3)
                    } else {
                        BlockState(mc_bamboo_data::blocks::STONE)
                    };
                    blocks.push((BlockPos::new(x, y, z), state));
                }
            }
        }
        MobLevel {
            raid: None,
            blocks: blocks.into_iter().collect(),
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            wrong_was_hurt: false,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
            explosion_break: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
        }
    }
}

impl Report {
    /// 逐刻重放 `destroyBlocksTick` 到点后扫包围盒破坏非 `#wither_immune` 方块。
    ///
    /// Replay the `destroyBlocksTick` sweep that breaks every non-`#wither_immune`
    /// block in the wither's bounding box.
    pub(super) fn replay_wither_destroy(&mut self, case: &WitherDestroyCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, JavaRandom, mob::MobType},
        };
        use mc_bamboo_core::Vec3;

        self.cases += 1;
        let broken = self.break_test.as_deref() == Some("wither_destroy");
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let id = {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::by_mob_type(MobType::Wither, Vec3::new(0.5, 64.0, 0.5));
            let id = world.spawn_entity(entity);
            world.with_entity_mut(id, &mut |entity| {
                entity.y_rot = 0.0;
                entity.old_position = Vec3::new(0.5, 64.0, 0.5);
                entity.random = JavaRandom::from_state(case.mob_seed);
                entity.with_mob(|_, mob| {
                    mob.health = 300.0;
                    mob.wither.destroy_blocks_tick = 20;
                });
            });
            id
        };
        let _ = level.entities.take_spawn_snapshots();
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                let _ = world.drain_effects();
            }
            let mut blocks = Vec::new();
            for x in -1..=1 {
                for y in 64..=67 {
                    for z in -1..=1 {
                        blocks.push(
                            level
                                .blocks
                                .get(&BlockPos::new(x, y, z))
                                .map_or(0, |state| i64::from(!state.is_air())),
                        );
                    }
                }
            }
            if broken {
                // 改坏确认：把第一格方块状态翻一位。
                // Break check: flip the first scan cell.
                blocks[0] ^= 1;
            }
            let mob_seed = level
                .entities
                .get(id)
                .map_or(0, |entity| entity.random.state());
            let level_seed = level.random.source().seed();
            if blocks != expected.b
                || mob_seed != expected.mob_seed
                || level_seed != expected.level_seed
            {
                self.mismatch(format!(
                    "{} tick {tick}: official b {:?} mobSeed {} levelSeed {}, bamboo b {:?} mobSeed {} levelSeed {}",
                    case.name,
                    expected.b,
                    expected.mob_seed,
                    expected.level_seed,
                    blocks,
                    mob_seed,
                    level_seed
                ));
            }
            self.steps += 1;
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
