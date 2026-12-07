//! 试炼的四个状态效果：`WeavingMobEffect`、`WindChargedMobEffect`、`OozingMobEffect` 的
//! `onMobRemoved`（被杀死移除时）和 `InfestedMobEffect` 的 `onMobHurt`（受伤时）。
//!
//! 取数和查方块的那一半是纯函数，生物（实体刻里发命令）和玩家（游戏层直接落地）共用；
//! 落地的那一半（放蜘蛛网、风爆、生史莱姆、生蠹虫）只依赖 [`Level`] / [`World`]。
//!
//! The four trial effects: `onMobRemoved` (on a KILLED removal) of `WeavingMobEffect`,
//! `WindChargedMobEffect` and `OozingMobEffect`, and `onMobHurt` of `InfestedMobEffect`.
//!
//! The drawing and block-reading half is pure and shared by mobs (commands from the entity
//! tick) and players (applied directly by the game layer); the applying half (cobwebs, the
//! wind burst, slimes, silverfish) only needs a [`Level`] / [`World`].

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, registries::entity_type, registries::mob_effect};

use super::{Mob, MobType};
use crate::{
    ExplosionStyle, World,
    entity::{
        Entity, JavaRandom,
        ctx::{BlockView, Command, EntityCtx},
    },
    level::Level,
    shape::Aabb,
    state::{BlockState, SupportType},
};

/// `WeavingMobEffect` 的 `BlockPos.randomInCube(random, 15, pos, 1)`：最多看 15 个随机格。
///
/// `BlockPos.randomInCube(random, 15, pos, 1)` of `WeavingMobEffect`: at most 15 random cells.
const WEAVING_TRIES: usize = 15;

/// `OozingMobEffect` 的 `spawnedCount`：`random -> 2`，不取随机数。
///
/// `OozingMobEffect`'s `spawnedCount`: `random -> 2`, no draw.
const OOZING_SLIMES: i32 = 2;

/// `InfestedMobEffect` 的 `chanceToSpawn`。
///
/// `InfestedMobEffect`'s `chanceToSpawn`.
const INFESTED_CHANCE: f32 = 0.1;

/// 一只要生出来的蠹虫：`(x, y + bbHeight / 2, z)` 和已经算好的初速度。
///
/// A silverfish to spawn: `(x, y + bbHeight / 2, z)` and its precomputed velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SilverfishSpawn {
    pub position: Vec3,
    pub delta: Vec3,
}

/// 生物发出的落地命令（[`Command::TrialEffect`]）。
///
/// The landing commands a mob emits ([`Command::TrialEffect`]).
#[derive(Debug, Clone, PartialEq)]
pub enum TrialEffectCommand {
    /// 编织：按给定顺序放蜘蛛网。 / Weaving: place cobwebs in the given order.
    Cobwebs(Vec<BlockPos>),
    /// 盘旋：在 `center` 起一次半径 `radius` 的风爆。 / Wind charged: a wind burst.
    WindBurst { center: Vec3, radius: f32 },
    /// 渗浆：在 `position` 生 `count` 只 2 号史莱姆。 / Oozing: `count` size-2 slimes.
    Slimes { position: Vec3, count: i32 },
    /// 寄生：生一只蠹虫。 / Infested: one silverfish.
    Silverfish(SilverfishSpawn),
}

/// `WeavingMobEffect.spawnCobwebsRandomlyAround` 的选格：上限 `randomBetweenInclusive(2, 3)`，
/// 然后最多 15 个 `randomInCube(..., 1)` 的随机格（每格依次取 x、y、z 三个 `nextInt(3)`，
/// 用到哪一格才取到哪一格）；格子可替换、下面一格顶面坚固就收下，收够上限就停。返回的顺序是
/// 官方 `HashSet<BlockPos>` 的迭代顺序（放网和等级事件按这个顺序）。
///
/// The cell choice of `WeavingMobEffect.spawnCobwebsRandomlyAround`: a cap of
/// `randomBetweenInclusive(2, 3)`, then up to 15 `randomInCube(..., 1)` cells (three
/// `nextInt(3)` for x, y and z, drawn lazily per cell); a replaceable cell over a sturdy top
/// face is kept, stopping at the cap. The order returned is the iteration order of the
/// official `HashSet<BlockPos>` (cobwebs and level events follow it).
pub fn weaving_positions(
    view: &dyn BlockView,
    origin: BlockPos,
    random: &mut JavaRandom,
) -> Vec<BlockPos> {
    let max = 2 + random.next_int_bounded(2);
    let mut chosen: Vec<BlockPos> = Vec::with_capacity(3);
    for _ in 0..WEAVING_TRIES {
        let x = origin.x - 1 + random.next_int_bounded(3);
        let y = origin.y - 1 + random.next_int_bounded(3);
        let z = origin.z - 1 + random.next_int_bounded(3);
        let pos = BlockPos::new(x, y, z);
        if chosen.contains(&pos) {
            continue;
        }
        if view.block_state(pos).is_replaceable()
            && view.is_face_sturdy(pos.below(), Direction::Up, SupportType::Full)
        {
            chosen.push(pos);
            if chosen.len() >= max as usize {
                break;
            }
        }
    }
    java_hash_set_order(&mut chosen);
    chosen
}

/// 至多三个元素的 `HashSet<BlockPos>` 的迭代顺序：初始 16 个桶、不会扩容也不会树化；
/// 桶号是 `h ^ (h >>> 16)` 的低 4 位（`h = Vec3i.hashCode() = (y + z*31)*31 + x`），
/// 桶内按插入顺序。稳定排序保住桶内的插入顺序。
///
/// The iteration order of a `HashSet<BlockPos>` holding at most three elements: 16 buckets
/// with no resize or treeify; the bucket is the low four bits of `h ^ (h >>> 16)` (with
/// `h = Vec3i.hashCode() = (y + z*31)*31 + x`), insertion order within a bucket, which the
/// stable sort keeps.
fn java_hash_set_order(positions: &mut [BlockPos]) {
    let bucket = |pos: &BlockPos| {
        let hash = pos
            .y
            .wrapping_add(pos.z.wrapping_mul(31))
            .wrapping_mul(31)
            .wrapping_add(pos.x);
        (hash ^ ((hash as u32) >> 16) as i32) & 15
    };
    positions.sort_by_key(bucket);
}

/// `WindChargedMobEffect.onMobRemoved`：中心是 `(x, y + bbHeight / 2, z)`，半径
/// `3 + nextFloat() * 2`（实体随机源）。
///
/// `WindChargedMobEffect.onMobRemoved`: centred on `(x, y + bbHeight / 2, z)` with radius
/// `3 + nextFloat() * 2` from the entity random.
pub fn wind_charged_burst(position: Vec3, height: f32, random: &mut JavaRandom) -> (Vec3, f32) {
    let center = Vec3::new(position.x, position.y + f64::from(height / 2.0), position.z);
    (center, 3.0 + random.next_float() * 2.0)
}

/// `OozingMobEffect.numberOfSlimesToSpawn(maxEntityCramming, NearbySlimes.closeTo(entity), 2)`：
/// 挤压上限小于 1 时生 2 只；否则 `clamp(maxCramming - 附近史莱姆数, 0, 2)`，附近的数最多数到
/// 挤压上限为止（`nearby(limit)`）。
///
/// `OozingMobEffect.numberOfSlimesToSpawn(maxEntityCramming, NearbySlimes.closeTo(entity), 2)`:
/// two when the cramming cap is below one, else `clamp(maxCramming - nearby, 0, 2)` where the
/// nearby count stops at the cap (`nearby(limit)`).
pub fn oozing_count(max_cramming: i32, nearby: impl FnOnce(i32) -> i32) -> i32 {
    if max_cramming < 1 {
        return OOZING_SLIMES;
    }
    max_cramming
        .wrapping_sub(nearby(max_cramming))
        .clamp(0, OOZING_SLIMES)
}

/// `NearbySlimes.closeTo(entity)`：包围盒外扩 2 格里别的史莱姆（只算 `slime` 这一种），数到
/// `limit` 只为止。
///
/// `NearbySlimes.closeTo(entity)`: other slimes (the `slime` type only) in the bounding box
/// inflated by 2, counted up to `limit`.
pub fn nearby_slimes(ctx: &dyn EntityCtx, bounds: Aabb, limit: i32) -> i32 {
    let mut count = 0;
    ctx.for_each_other_of_types_in(bounds.inflated(2.0), &[entity_type::SLIME], &mut |other| {
        if !other.removed && count < limit {
            count += 1;
        }
    });
    count
}

/// `InfestedMobEffect.onMobHurt`：实体随机源 `nextFloat() <= 0.1` 才生，只数
/// `randomBetweenInclusive(1, 2)`；每只的初速度是 `getLookAngle()` 转成 `Vector3f` 乘 0.3、
/// y 再乘 1.5，绕 y 轴转 `randomBetween(-π/2, π/2)`（JOML 单精度）。位置是
/// `(x, y + bbHeight / 2, z)`。世界随机源的朝向在落地时才取。
///
/// `InfestedMobEffect.onMobHurt`: spawns only when the entity random's `nextFloat() <= 0.1`,
/// `randomBetweenInclusive(1, 2)` of them; each velocity is `getLookAngle()` as a `Vector3f`
/// times 0.3 with y times 1.5, rotated about y by `randomBetween(-π/2, π/2)` (JOML single
/// precision). The position is `(x, y + bbHeight / 2, z)`. The level-random facing is drawn
/// when the spawn lands.
pub fn infested_spawns(
    random: &mut JavaRandom,
    position: Vec3,
    height: f32,
    look: Vec3,
) -> Vec<SilverfishSpawn> {
    if random.next_float() > INFESTED_CHANCE {
        return Vec::new();
    }
    let count = 1 + random.next_int_bounded(2);
    let at = Vec3::new(position.x, position.y + f64::from(height) / 2.0, position.z);
    let (min, max) = (-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    (0..count)
        .map(|_| {
            let angle = random.next_float() * (max - min) + min;
            let x = look.x as f32 * 0.3;
            let y = look.y as f32 * 0.3 * 1.5;
            let z = look.z as f32 * 0.3;
            let sin = super::crossbow::joml_sin(angle);
            let cos = super::crossbow::joml_cos_from_sin(sin, angle);
            SilverfishSpawn {
                position: at,
                delta: Vec3::new(
                    f64::from(x * cos + z * sin),
                    f64::from(y),
                    f64::from(-x * sin + z * cos),
                ),
            }
        })
        .collect()
}

/// `LivingEntity.triggerOnDeathMobEffects(level, KILLED)` 在生物身上：`tickDeath` 第 20 刻
/// `remove(KILLED)` 时按效果 ID 顺序跑三种死亡回调（官方是 `HashMap` 顺序），各自发落地命令。
/// 编织在生物身上还要 `mob_griefing`。效果表之后跟着实体一起丢掉，不用清。
///
/// `LivingEntity.triggerOnDeathMobEffects(level, KILLED)` on a mob: when `tickDeath`
/// removes it as KILLED at tick 20, the three death callbacks run in effect-id order
/// (vanilla uses `HashMap` order), each emitting its landing command. Weaving on a mob also
/// needs `mob_griefing`. The effect map goes away with the entity, so it is not cleared.
pub(crate) fn on_mob_removed(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.effects.is_empty() {
        return;
    }
    let effects: Vec<i32> = mob.effects.iter().map(|effect| effect.effect).collect();
    for effect in effects {
        let command = match effect {
            mob_effect::WEAVING => {
                if !ctx.blocks().block_game_rules().mob_griefing {
                    continue;
                }
                let origin = me.block_position();
                let positions = weaving_positions(ctx.blocks(), origin, &mut me.random);
                TrialEffectCommand::Cobwebs(positions)
            }
            mob_effect::WIND_CHARGED => {
                let (center, radius) =
                    wind_charged_burst(me.position, me.dimensions.1, &mut me.random);
                TrialEffectCommand::WindBurst { center, radius }
            }
            mob_effect::OOZING => {
                let cramming = ctx.blocks().block_game_rules().max_entity_cramming;
                let bounds = me.bounding_box();
                let count = oozing_count(cramming, |limit| nearby_slimes(&*ctx, bounds, limit));
                TrialEffectCommand::Slimes {
                    position: Vec3::new(me.position.x, me.position.y + 0.5, me.position.z),
                    count,
                }
            }
            _ => continue,
        };
        ctx.emit(Command::TrialEffect(command), me);
    }
}

/// `LivingEntity.hurtServer` 末尾对每个效果的 `onMobHurt`（只有寄生有内容），在生物身上：
/// 每只蠹虫发一条落地命令。
///
/// `onMobHurt` of every effect at the end of `LivingEntity.hurtServer` (only infested does
/// anything), on a mob: one landing command per silverfish.
pub(crate) fn on_mob_hurt(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if !mob.effects.has(mob_effect::INFESTED) {
        return;
    }
    let look = Vec3::view_vector(me.y_rot, mob.x_rot);
    for spawn in infested_spawns(&mut me.random, me.position, me.dimensions.1, look) {
        ctx.emit(
            Command::TrialEffect(TrialEffectCommand::Silverfish(spawn)),
            me,
        );
    }
}

/// [`Command::TrialEffect`] 的落地。`me` 是发出命令的生物（风爆的来源实体）。
///
/// Lands [`Command::TrialEffect`]. `me` is the emitting mob (the wind burst's source).
pub(crate) fn apply(me: &Entity, world: &mut World, command: TrialEffectCommand) {
    match command {
        TrialEffectCommand::Cobwebs(positions) => place_cobwebs(world, &positions),
        TrialEffectCommand::WindBurst { center, radius } => {
            let silent = me.kind.mob().is_some_and(|mob| mob.silent);
            wind_burst(
                world,
                me.id,
                me.kind.entity_type(),
                center,
                radius,
                !silent,
                me.in_water,
            )
        }
        TrialEffectCommand::Slimes { position, count } => {
            for _ in 0..count {
                spawn_slime(world, position);
            }
        }
        TrialEffectCommand::Silverfish(spawn) => spawn_silverfish(world.level_mut(), &spawn),
    }
}

/// 编织的落地：每格 `setBlockAndUpdate(COBWEB)`，再发 3018 号等级事件（数据 0）。
///
/// Weaving's landing: `setBlockAndUpdate(COBWEB)` then level event 3018 (data 0) per cell.
pub fn place_cobwebs(world: &mut World, positions: &[BlockPos]) {
    for &pos in positions {
        world.set_block_and_update(pos, BlockState(blocks::COBWEB));
        world.level_event(3018, pos, 0);
    }
}

/// 盘旋的落地：`ServerLevel.explode(entity, null, AbstractWindCharge.EXPLOSION_DAMAGE_CALCULATOR,
/// ..., TRIGGER, GUST_EMITTER_SMALL, GUST_EMITTER_LARGE, ..., BREEZE_WIND_CHARGE_BURST)`：和风弹
/// 同一种不伤实体、按曝光击退（倍率 1）的触发型爆炸，粒子和音效同旋风人风弹；来源实体不是
/// 旋风人风弹，所以总能触发方块。`play_sound` 是 `!entity.isSilent()`。
///
/// Wind charged's landing: `ServerLevel.explode(entity, null,
/// AbstractWindCharge.EXPLOSION_DAMAGE_CALCULATOR, ..., TRIGGER, GUST_EMITTER_SMALL,
/// GUST_EMITTER_LARGE, ..., BREEZE_WIND_CHARGE_BURST)`, the same harmless, exposure-scaled
/// (multiplier 1) trigger explosion as a wind charge with the breeze charge's particles and
/// sound; the source is not a breeze wind charge, so blocks are always triggered.
/// `play_sound` is `!entity.isSilent()`.
///
/// 来源是活体，`getIndirectSourceEntity()` 就是它自己；它不是风弹，方块类实体跟着
/// `mobGriefing` 挨这次爆炸，`in_water` 是它在不在水里（依附实体不理会水里来源）。
///
/// The source is living, so `getIndirectSourceEntity()` is the source itself; it is not a
/// wind charge, so block-like entities are hit under `mobGriefing`, and `in_water` says
/// whether it is in water (attached entities ignore a source in water).
pub fn wind_burst(
    world: &mut World,
    source: i32,
    source_type: i32,
    center: Vec3,
    radius: f32,
    play_sound: bool,
    in_water: bool,
) {
    world.explode_wind_charge_from(
        center,
        radius,
        1.0,
        crate::entity::explosion::WindSource {
            uid: source,
            entity_type: source_type,
            indirect: Some(source),
            in_water,
        },
        true,
        ExplosionStyle::BreezeWindCharge,
        play_sound,
    );
}

/// 渗浆的落地（`spawnSlimeOffspring`）：`EntityTypes.SLIME.create(TRIGGERED)`、`setSize(2, true)`、
/// `snapTo(x, y, z, level.random.nextFloat() * 360, 0)`、`addFreshEntity`。
///
/// Oozing's landing (`spawnSlimeOffspring`): `EntityTypes.SLIME.create(TRIGGERED)`,
/// `setSize(2, true)`, `snapTo(x, y, z, level.random.nextFloat() * 360, 0)`, `addFreshEntity`.
pub fn spawn_slime(world: &mut World, position: Vec3) {
    let mut entity = world.prepare_entity(Entity::by_mob_type(MobType::Slime, position));
    entity.with_mob(|me, mob| super::slime::set_size(me, mob, 2, true));
    let y_rot = world.random().next_float() * 360.0;
    super::spawn::snap_to(&mut entity, position, y_rot, 0.0);
    world.add_prepared_entity(entity);
}

/// 寄生的落地（`spawnSilverfish` 的后半）：`EntityTypes.SILVERFISH.create(TRIGGERED)`、
/// `snapTo(x, y, z, level.random.nextFloat() * 360, 0)`、`setDeltaMovement`、`addFreshEntity`，
/// 最后蠹虫自己 `playSound(SILVERFISH_HURT)`。只用 [`Level`]，玩家受伤链路在拆开的借用里也能调。
///
/// Infested's landing (the tail of `spawnSilverfish`): `EntityTypes.SILVERFISH.create(TRIGGERED)`,
/// `snapTo(x, y, z, level.random.nextFloat() * 360, 0)`, `setDeltaMovement`, `addFreshEntity`,
/// then the silverfish's own `playSound(SILVERFISH_HURT)`. Only needs a [`Level`], so the player
/// hurt path can call it from its split borrows.
pub fn spawn_silverfish(level: &mut dyn Level, spawn: &SilverfishSpawn) {
    let mut entity = level.prepare_entity(Entity::by_mob_type(MobType::Silverfish, spawn.position));
    let y_rot = level.random().source().next_float() * 360.0;
    super::spawn::snap_to(&mut entity, spawn.position, y_rot, 0.0);
    entity.delta = spawn.delta;
    entity.with_mob(|me, mob| {
        super::living::play_sound(me, mob, "minecraft:entity.silverfish.hurt", 1.0, 1.0);
    });
    let section = crate::game_event::dispatch::entity_listener_section(&entity);
    let uid = level.add_prepared_entity(entity);
    if let Some((chunk, y)) = section
        && let Some(table) = level.game_event_listeners_mut()
    {
        table.sync_entity(uid, chunk, y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 挤压上限：附近已有的史莱姆把名额吃掉，最多 2 只；上限小于 1 时不看附近直接 2 只。
    /// The cramming cap: nearby slimes eat into the quota, two at most; below one the nearby
    /// count is not even taken and two spawn.
    #[test]
    fn oozing_count_respects_the_cramming_cap() {
        assert_eq!(oozing_count(24, |_| 0), 2);
        assert_eq!(oozing_count(24, |_| 23), 1);
        assert_eq!(oozing_count(24, |limit| limit), 0);
        assert_eq!(oozing_count(0, |_| unreachable!()), 2);
        assert_eq!(oozing_count(1, |_| 0), 1);
    }

    /// 寄生的概率门：第一次 `nextFloat` 大于 0.1 就什么都不取了；生的时候按 `1 + nextInt(2)` 只，
    /// 初速度水平长度是视线的 0.3 倍、竖直 0.45 倍。
    /// The infested gate: a first `nextFloat` above 0.1 draws nothing more; otherwise
    /// `1 + nextInt(2)` spawn, with horizontal speed 0.3 of the look and vertical 0.45.
    #[test]
    fn infested_rolls_its_chance_first() {
        let look = Vec3::view_vector(0.0, 0.0);
        // 种子 1 的第一个 nextFloat 是 0.7308782。 / Seed 1's first nextFloat is 0.7308782.
        let mut random = JavaRandom::new(1);
        assert!(infested_spawns(&mut random, Vec3::default(), 1.95, look).is_empty());
        let mut expected = JavaRandom::new(1);
        expected.next_float();
        assert_eq!(random.state(), expected.state());
        // 相邻的小种子第一个 `nextFloat` 几乎一样，按大步长找。
        // Small neighbouring seeds share nearly the same first `nextFloat`; stride widely.
        let mut step = 0_i64;
        let spawns = loop {
            let mut random = JavaRandom::new(step.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64));
            let spawns = infested_spawns(&mut random, Vec3::new(0.5, 64.0, 0.5), 1.95, look);
            if !spawns.is_empty() {
                break spawns;
            }
            step += 1;
        };
        assert!((1..=2).contains(&spawns.len()));
        for spawn in &spawns {
            assert_eq!(
                spawn.position,
                Vec3::new(0.5, 64.0 + 1.95_f32 as f64 / 2.0, 0.5)
            );
            let horizontal = spawn.delta.x.hypot(spawn.delta.z);
            assert!((horizontal - 0.3).abs() < 1.0e-6, "{spawn:?}");
            assert_eq!(spawn.delta.y, 0.0);
        }
    }
}
