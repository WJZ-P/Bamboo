//! `isPushable()` 各种覆写的推挤对拍：石地板上不跑 AI 的生物和船，按 ID 顺序只 tick 场景点名的实体，
//! 逐刻比每个实体的位置和速度。
//! - `push_override_player`：玩家推一头牛，第 2 刻冻结；
//! - `push_override_player_cramming` / `_few`：24 / 23 头牛围着玩家，24 头时抽中的那一刻掉血；
//! - `push_override_mannequin`：牛和人偶互相推（人偶没有覆写，能推也能被推）；
//! - `push_override_parrot_ladder`：梯子里的鹦鹉和牛（`Parrot.isPushable` 恒真，爬梯子照样被自己的
//!   推挤推开）；
//! - `push_override_ridden_horse` / `_ridden_pig`：牛推驮着蝙蝠的马 / 猪（马 `!isVehicle()` 不进名单，
//!   猪进名单但 `Entity.push` 不推载具）；
//! - `push_override_warden_emerging` / `_creaking_frozen`：牛推正在钻出的监守者、不能动的嘎枝；
//! - `push_override_boat_ridden`：空船推驮着蝙蝠的船（有乘客的船不被推）。
//!
//! 官方一侧见 `MobOracle.playPushOverride`。
//!
//! Pushing replays for the `isPushable()` overrides: no-AI mobs and boats on a stone floor; only
//! the entities a scene names tick, in id order, and every entity's position and velocity are
//! compared per tick.
//! - `push_override_player`: a player pushes a cow, frozen in tick 2;
//! - `push_override_player_cramming` / `_few`: 24 or 23 cows around a player, who is hurt by the
//!   24 in the tick the draw comes up;
//! - `push_override_mannequin`: a cow and a mannequin push each other (mannequins override
//!   nothing, so they push and get pushed);
//! - `push_override_parrot_ladder`: a parrot in a ladder next to a cow (`Parrot.isPushable` is
//!   always true, so its own push still moves it while climbing);
//! - `push_override_ridden_horse` / `_ridden_pig`: a cow pushes a horse or pig carrying a bat
//!   (the horse's `!isVehicle()` keeps it off the list; the pig is listed but `Entity.push` leaves
//!   vehicles alone);
//! - `push_override_warden_emerging` / `_creaking_frozen`: a cow pushes an emerging warden and a
//!   creaking that cannot move;
//! - `push_override_boat_ridden`: an empty boat pushes a boat carrying a bat (boats with
//!   passengers are not pushed).
//!
//! The official side is `MobOracle.playPushOverride`.

use mc_bamboo_blocks::{
    BlockTicks, World,
    entity::{Entity, EntityKind, JavaRandom, mob::MobType, mob::warden::WardenPose},
};
use mc_bamboo_data::{blocks, registries::entity_type as ids};

use super::*;

const FIRST_ID: i32 = 1 << 24;
const START_TIME: i64 = 1000;
const TICKS: i64 = 4;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PushOverrideCase {
    name: String,
    /// 每个实体的种类名，按 ID 顺序。 / Each entity's kind name, in id order.
    kinds: Vec<String>,
    /// 开场位置（原始位）。 / Starting positions (raw bits).
    start: Vec<[i64; 3]>,
    /// 这一场 tick 的实体下标。 / The indices of the entities this scene ticks.
    ticked: Vec<usize>,
    /// `[乘客, 载具]` 下标。 / `[passenger, vehicle]` indices.
    rider: Option<[usize; 2]>,
    /// `刻:下标:x,y,z:dx,dy,dz`，原始位；有玩家时每刻末尾一条 `刻:player:血量,无敌刻,受伤刻`。
    ///
    /// `tick:index:x,y,z:dx,dy,dz` in raw bits; with a player, each tick ends with
    /// `tick:player:health,invulnerable ticks,hurt ticks`.
    frames: Vec<String>,
}

fn frame(tick: i64, index: usize, entity: &Entity) -> String {
    let p = entity.position;
    let d = entity.delta;
    format!(
        "{tick}:{index}:{},{},{}:{},{},{}",
        p.x.to_bits() as i64,
        p.y.to_bits() as i64,
        p.z.to_bits() as i64,
        d.x.to_bits() as i64,
        d.y.to_bits() as i64,
        d.z.to_bits() as i64,
    )
}

impl Report {
    pub(super) fn replay_push_override(&mut self, case: &PushOverrideCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let mut level = super::arrow_deflect::projectile_level(FIRST_ID);
        level.facts.difficulty = 2;
        level.blocks.clear();
        for x in -4..=4 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        if name.ends_with("_candidate_vine") {
            level
                .blocks
                .insert(BlockPos::new(0, 64, 0), BlockState(blocks::VINE));
        }
        if name.ends_with("_candidate_chunk") {
            level.facts.non_ticking_chunk = Some(mc_bamboo_core::ChunkPos::new(-1, 0));
        }
        if name.ends_with("_candidate_player_ladder") {
            level.players = vec![super::attached_followups::oracle_player_view(
                1,
                Vec3::new(0.5, 64.0, 0.5),
                false,
            )];
        }
        if name.ends_with("_ladder") {
            level
                .blocks
                .insert(BlockPos::new(0, 64, 0), BlockState(blocks::LADDER));
        }
        let mut pushers = name.starts_with("push_override_player").then(|| {
            mc_bamboo_game::ReplayPlayers::new(
                2,
                &[mc_bamboo_game::ReplayPlayerSetup {
                    id: 1,
                    uuid: (1 << 64) | 2,
                    name: "Oracle0".to_owned(),
                    position: Vec3::new(0.5, 64.0, 0.5),
                    health: 20.0,
                    seed: 1,
                    creative: false,
                }],
            )
        });
        if let Some(players) = &pushers {
            level.players = players.views();
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(START_TIME);
        let mut uids = Vec::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for (index, (kind, start)) in case.kinds.iter().zip(&case.start).enumerate() {
                let at = Vec3::new(
                    f64::from_bits(start[0] as u64),
                    f64::from_bits(start[1] as u64),
                    f64::from_bits(start[2] as u64),
                );
                let mob_type = match kind.as_str() {
                    "cow" => Some(MobType::Cow),
                    "mannequin" => Some(MobType::Mannequin),
                    "parrot" => Some(MobType::Parrot),
                    "horse" => Some(MobType::Horse),
                    "pig" => Some(MobType::Pig),
                    "bat" => Some(MobType::Bat),
                    "warden" => Some(MobType::Warden),
                    "creaking" => Some(MobType::Creaking),
                    "boat" => None,
                    _ => {
                        self.mismatch(format!("{name}: unknown kind {kind}"));
                        return;
                    }
                };
                let entity = match mob_type {
                    Some(mob_type) => Entity::by_mob_type(mob_type, at),
                    None => Entity::boat(ids::OAK_BOAT, at),
                };
                let uid = world.spawn_entity(entity);
                world.with_entity_mut(uid, &mut |entity| {
                    entity.position = at;
                    entity.old_position = at;
                    entity.delta = Vec3::default();
                    entity.y_rot = 0.0;
                    entity.random = JavaRandom::new(7 + index as i64);
                    if let EntityKind::Mob(mob) = &mut entity.kind {
                        mob.y_head_rot = 0.0;
                        mob.y_body_rot = 0.0;
                        // 人偶不是 `Mob`，官方不设 `NoAI`；Bamboo 的人偶本来就记成没有 AI。
                        // Mannequins are not `Mob`s and get no `NoAI` officially; Bamboo already
                        // records them as AI-less.
                        if mob.mob_type != MobType::Mannequin {
                            mob.no_ai = true;
                        }
                        match mob.mob_type {
                            MobType::Warden => mob.warden.pose = WardenPose::Emerging,
                            MobType::Creaking => mob.creaking.can_move = false,
                            _ => {}
                        }
                    }
                });
                uids.push(uid);
            }
            if let Some([passenger, vehicle]) = case.rider {
                let (passenger, vehicle) = (uids[passenger], uids[vehicle]);
                world.with_entity_mut(vehicle, &mut |entity| entity.passengers.push(passenger));
                world.with_entity_mut(passenger, &mut |entity| entity.vehicle = Some(vehicle));
            }
            let _ = world.drain_effects();
        }
        let _ = level.entities.take_mob_events();
        let mut frames = Vec::new();
        for tick in 1..=TICKS {
            ticks.set_time(START_TIME + tick);
            {
                let mut world = World::new(&mut level, &mut ticks);
                for &index in &case.ticked {
                    let uid = uids[index];
                    if (pushers.is_none() || tick != 2)
                        && world.entity(uid).is_some_and(|entity| !entity.removed)
                    {
                        let _ = world.tick_one_entity_kept(uid);
                    }
                }
                let _ = world.drain_effects();
            }
            if let Some(pushers) = &mut pushers {
                pushers.push_nearby_mobs(&mut level.entities, tick != 2);
            }
            let _ = level.entities.take_mob_events();
            for (index, &uid) in uids.iter().enumerate() {
                match level.entities.get(uid) {
                    Some(entity) => frames.push(frame(tick, index, &entity)),
                    None => frames.push(format!("{tick}:{index}:gone")),
                }
            }
            if let Some(pushers) = &pushers {
                let [health, cooldown, hurt_time, ..] = pushers.state(1);
                frames.push(format!("{tick}:player:{health},{cooldown},{hurt_time}"));
            }
        }
        for (index, (official, bamboo)) in case.frames.iter().zip(&frames).enumerate() {
            if official != bamboo {
                self.mismatch(format!(
                    "{name} frame {index}: official {official}, bamboo {bamboo}"
                ));
            }
        }
        if case.frames.len() != frames.len() {
            self.mismatch(format!(
                "{name}: official {} frames, bamboo {}",
                case.frames.len(),
                frames.len()
            ));
        }
    }
}
