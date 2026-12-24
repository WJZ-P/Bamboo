//! 坐垫，官方 26.3 的 `Cushion`（`BlockAttachedEntity` 子类）和 `CushionItem`。
//!
//! 坐垫放在方块顶上，每 100 刻查一次还站不站得住（`hasAnchorBelow` 且没被窒息方块盖住），
//! 站不住就掉成物品；玩家右键坐上去，挨打、遭雷劈、碰到火都掉。存档只多 `block_pos` 和
//! `color`，同步只多 `DATA_COLOR`（index 8）。
//!
//! Cushions, vanilla 26.3 `Cushion` (a `BlockAttachedEntity`) and `CushionItem`.
//! A cushion sits on top of a block and every 100 ticks checks it still has an
//! anchor below and is not buried in suffocating blocks; otherwise it drops as
//! an item. Players sit on it; hits, lightning and fire break it.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{
    items,
    registries::entity_type,
    sounds,
    tags::{block_tags, fluid_tags},
};

use crate::{
    shape::{Aabb, BooleanOp, CollisionContext},
    state::BlockState,
};

use super::{
    Entity, EntityKind, EntityUid,
    ctx::{BlockView, Command, EntityCtx},
    decor::EntityBase,
    hanging::{HangingDrop, HangingDropKind, HangingHurt},
    mob::{DamageKind, DamageSource},
};

/// `DyeColor` 的存档名，按 ID 排（白色 0 到黑色 15）。
///
/// The `DyeColor` save names by id (white 0 to black 15).
pub const DYE_COLOR_NAMES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// `EntityTypes.CUSHION` 的尺寸。
pub const WIDTH: f32 = 1.0;
pub const HEIGHT: f32 = 0.25;
/// `BlockAttachedEntity.CHECK_INTERVAL`。
const CHECK_INTERVAL: i32 = 100;
/// `hasAnchorBelow` / `isAnchorBuried` 的薄层厚度。
const ANCHOR_SLAB: f64 = 0.015_625;
/// `hasAnchorBelow` 往下多扫的距离。
const ANCHOR_SCAN: f64 = -0.125;

/// 坐垫实体。
///
/// A cushion entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Cushion {
    pub base: EntityBase,
    /// `BlockAttachedEntity.pos`：`setPos` 时取 `BlockPos.containing(位置)`。
    ///
    /// `BlockAttachedEntity.pos`: `BlockPos.containing(position)` on `setPos`.
    pub pos: BlockPos,
    /// `DATA_COLOR`：`DyeColor` 的 ID，缺省白色 0。
    pub color: u8,
    /// `BlockAttachedEntity.ticksSinceLastCheck`。
    pub ticks_since_last_check: i32,
    /// `Entity.needsSync`：`setPos` 置真。
    pub needs_sync: bool,
}

/// 坐垫里别人读得到的部分：碰撞箱、同步、乘客和存档要用的字段。
///
/// The readable half of a cushion for bounds, sync, riding and saving.
#[derive(Debug, Clone, PartialEq)]
pub struct CushionPublic {
    pub base: EntityBase,
    pub pos: BlockPos,
    pub color: u8,
    pub needs_sync: bool,
}

impl Cushion {
    pub fn new(pos: BlockPos) -> Self {
        Self {
            base: EntityBase::default(),
            pos,
            color: 0,
            ticks_since_last_check: 0,
            needs_sync: true,
        }
    }

    pub fn public(&self) -> CushionPublic {
        CushionPublic {
            base: self.base.clone(),
            pos: self.pos,
            color: self.color,
            needs_sync: self.needs_sync,
        }
    }
}

/// 颜色对应的坐垫物品（`Items.CUSHION.pick(color)`）。
///
/// The cushion item of a colour (`Items.CUSHION.pick(color)`).
pub const fn item_of(color: u8) -> i32 {
    items::WHITE_CUSHION + (color & 15) as i32
}

/// 坐垫物品对应的颜色；不是坐垫时是 `None`。
///
/// The colour of a cushion item; `None` for other items.
pub const fn color_of_item(item: i32) -> Option<u8> {
    if item >= items::WHITE_CUSHION && item <= items::BLACK_CUSHION {
        Some((item - items::WHITE_CUSHION) as u8)
    } else {
        None
    }
}

/// 颜色对应的羊毛方块默认状态（`Blocks.WOOL.pick(color)`），碎裂粒子用。
///
/// The wool block of a colour (`Blocks.WOOL.pick(color)`), for break particles.
pub fn wool_of(color: u8) -> BlockState {
    BlockState(mc_bamboo_data::blocks::WHITE_WOOL + u32::from(color & 15))
}

/// `EntityDimensions.makeBoundingBox(position)`：底面中心在 `position`。
///
/// `EntityDimensions.makeBoundingBox(position)` with the bottom centre at `position`.
pub fn bounding_box(position: Vec3) -> Aabb {
    let half = f64::from(WIDTH / 2.0);
    Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + f64::from(HEIGHT),
        position.z + half,
    )
}

/// `AABB.nextDeflated()`：每一边往里收一个最小浮点步长。
///
/// `AABB.nextDeflated()`: every side moved inwards by one ulp.
fn next_deflated(bounds: Aabb) -> Aabb {
    Aabb::new(
        bounds.min_x.next_up(),
        bounds.min_y.next_up(),
        bounds.min_z.next_up(),
        bounds.max_x.next_down(),
        bounds.max_y.next_down(),
        bounds.max_z.next_down(),
    )
}

/// `Level.findBlocksIn(AABB)` 的格子范围：两个角各取 `BlockPos.containing`。
///
/// The cells of `Level.findBlocksIn(AABB)`: `BlockPos.containing` of both corners.
fn cells_in(bounds: Aabb) -> impl Iterator<Item = BlockPos> {
    let min = BlockPos::containing(Vec3::new(bounds.min_x, bounds.min_y, bounds.min_z));
    let max = BlockPos::containing(Vec3::new(bounds.max_x, bounds.max_y, bounds.max_z));
    (min.y..=max.y).flat_map(move |y| {
        (min.z..=max.z).flat_map(move |z| (min.x..=max.x).map(move |x| BlockPos::new(x, y, z)))
    })
}

/// `Cushion.hasAnchorBelow`：底面往下 1/64 的薄层里，有没有方块的外形包围盒碰到它
/// （扫描范围再往下 0.125）。
///
/// `Cushion.hasAnchorBelow`: whether any block's outline bounds touch the 1/64
/// slab under the bottom face (scanning a further 0.125 down).
fn has_anchor_below(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    let anchor = Aabb::new(
        bounds.min_x,
        bounds.min_y - ANCHOR_SLAB,
        bounds.min_z,
        bounds.max_x.next_down(),
        bounds.min_y,
        bounds.max_z.next_down(),
    );
    let scan = anchor.expanded_towards(0.0, ANCHOR_SCAN, 0.0);
    cells_in(scan).any(|pos| {
        let shape = crate::shape::outline_boxes(blocks.block_state(pos), pos);
        let Some(first) = shape.first() else {
            return false;
        };
        // `VoxelShape.bounds()`：形状所有小盒的外接盒。
        // `VoxelShape.bounds()`: the box around all of the shape's boxes.
        let outer = shape.iter().skip(1).fold(*first, |acc, part| {
            Aabb::new(
                acc.min_x.min(part.min_x),
                acc.min_y.min(part.min_y),
                acc.min_z.min(part.min_z),
                acc.max_x.max(part.max_x),
                acc.max_y.max(part.max_y),
                acc.max_z.max(part.max_z),
            )
        });
        // `bounds().move(pos)`：外形是相对这一格的。
        // `bounds().move(pos)`: the outline is relative to the cell.
        outer
            .moved(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z))
            .intersects(anchor)
    })
}

/// `Cushion.isCoveredBySuffocatingBlocks`：收一步后的碰撞箱碰到的每一格都是窒息方块。
///
/// `Cushion.isCoveredBySuffocatingBlocks`: every cell under the deflated box
/// suffocates.
fn is_covered_by_suffocating_blocks(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    cells_in(next_deflated(bounds)).all(|pos| blocks.block_state(pos).is_suffocating())
}

/// `Cushion.isAnchorBuried`：底面那 1/64 的薄层整个被方块的碰撞形状填满。
///
/// `Cushion.isAnchorBuried`: the bottom 1/64 slab is completely filled by block
/// collision shapes.
fn is_anchor_buried(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    let slab = next_deflated(Aabb::new(
        bounds.min_x,
        bounds.min_y,
        bounds.min_z,
        bounds.max_x,
        bounds.min_y + ANCHOR_SLAB,
        bounds.max_z,
    ));
    let mut left = vec![slab];
    for (_, boxes) in blocks.block_collisions(slab, CollisionContext::Empty) {
        left = crate::shape::join_boxes(&left, &boxes, BooleanOp::OnlyFirst);
        if left.is_empty() {
            return true;
        }
    }
    false
}

/// `Cushion.wouldSurviveAt`。
pub fn would_survive_at(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    has_anchor_below(blocks, bounds) && !is_covered_by_suffocating_blocks(blocks, bounds)
}

/// `Cushion.canBePlacedAt`。
pub fn can_be_placed_at(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    would_survive_at(blocks, bounds) && !is_anchor_buried(blocks, bounds)
}

/// `Cushion.destroyIfInFire` 的判定：收一步后的碰撞箱里有 `#fire` 方块。
///
/// The `Cushion.destroyIfInFire` test: a `#fire` block inside the deflated box.
pub fn in_fire(blocks: &dyn BlockView, bounds: Aabb) -> bool {
    cells_in(next_deflated(bounds)).any(|pos| blocks.block_state(pos).is_tagged(block_tags::FIRE))
}

impl Entity {
    /// 一个坐垫实体（`EntityType.create` 再 `setPos`）：`pos` 取所在的格。
    ///
    /// A cushion (`EntityType.create` then `setPos`); `pos` is the containing cell.
    pub fn cushion(position: Vec3, color: u8) -> Self {
        let mut cushion = Cushion::new(BlockPos::containing(position));
        cushion.color = color & 15;
        Self::new(EntityKind::Cushion(Box::new(cushion)), position)
    }
}

/// 坐垫碎掉（`dropItem`）时要的数据：在串行阶段播音效、发粒子、掉物品。
///
/// What a breaking cushion (`dropItem`) needs, applied in the serial phase.
#[derive(Debug, Clone, PartialEq)]
pub struct CushionDrop {
    pub color: u8,
    pub custom_name: Option<mc_bamboo_nbt::Tag>,
    /// 实体自己的 `Silent`：静音时不播音效。
    pub silent: bool,
    /// 打碎它的是创造模式玩家：不掉物品。
    pub creative_breaker: bool,
    /// `dropItem` 的来源实体是闪电：掉落物拿 20 刻 `invulnerableTime`，免得被同一道闪电接着劈碎。
    ///
    /// The `dropItem` cause is a lightning bolt: the drop gets 20 ticks of
    /// `invulnerableTime`, so the same bolt does not destroy it next tick.
    pub lightning: bool,
    /// 岩浆打碎的：`lavaHurt` 在 `hurtServer` 成功后接着放烧灼声，这是它的音高。
    ///
    /// Broken by lava: `lavaHurt` plays the burn sound after `hurtServer`
    /// succeeds, at this pitch.
    pub burn_pitch: Option<f32>,
}

impl CushionDrop {
    fn of(cushion: &Cushion) -> Self {
        Self {
            color: cushion.color,
            custom_name: cushion.base.custom_name.clone(),
            silent: cushion.base.silent,
            creative_breaker: false,
            lightning: false,
            burn_pitch: None,
        }
    }
}

/// `BlockAttachedEntity.tick` 的服务端部分（`Cushion` 的版本）。
///
/// The server side of `BlockAttachedEntity.tick` for a cushion.
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    // `Entity.checkBelowWorld`：`getY() < minY - 64` 时 `onBelowWorld` 直接移除。
    // `Entity.checkBelowWorld`: below `minY - 64` the entity is discarded.
    if me.position.y < f64::from(ctx.blocks().min_y() - 64) {
        me.discard();
        return;
    }
    let EntityKind::Cushion(cushion) = &mut me.kind else {
        return;
    };
    if me.tick_count > 1 {
        cushion.needs_sync = false;
    }
    // 官方是 `ticksSinceLastCheck++ >= 100`：比较自增前的值。
    // Vanilla compares the value before the increment.
    let old = cushion.ticks_since_last_check;
    cushion.ticks_since_last_check += 1;
    if old < CHECK_INTERVAL {
        return;
    }
    cushion.ticks_since_last_check = 0;
    let bounds = bounding_box(me.position);
    if fluid_inside(me, ctx) {
        return;
    }
    // `tickAtCheckInterval`：碰到火就 `hurtServer(inFire, 1)`。
    // `tickAtCheckInterval`: touching fire runs `hurtServer(inFire, 1)`.
    if matches!(&me.kind, EntityKind::Cushion(c) if !c.base.invulnerable)
        && in_fire(ctx.blocks(), bounds)
        && !super::hooks::rejects_environmental_damage(me, DamageKind::InFire, 1.0)
    {
        break_from_tick(me, ctx, None, true);
        return;
    }
    if me.removed || would_survive_at(ctx.blocks(), bounds) {
        return;
    }
    // 站不住：`discard()` 再 `dropItem(level, null)`。
    // No longer supported: `discard()` then `dropItem(level, null)`.
    break_from_tick(me, ctx, None, false);
}

/// 只检测坐垫所在格的流体，按流体效果的顺序熄火或灼伤。
///
/// Only the fluid in the cushion's own cell applies its contact effects.
fn fluid_inside(me: &mut Entity, ctx: &mut dyn EntityCtx) -> bool {
    let pos = BlockPos::containing(me.position);
    let fluid = ctx.blocks().fluid_state(pos);
    let Some(fluid_box) = super::item::fluid_box(ctx.blocks(), pos, fluid) else {
        return false;
    };
    if !bounding_box(me.position).collided_along_vector(Vec3::default(), &[fluid_box]) {
        return false;
    }
    let lava = fluid.is_tagged(fluid_tags::LAVA);
    let ignite = lava
        && !super::hooks::rejects_combust(
            me,
            me.kind.entity_type(),
            super::hooks::CombustCause::Lava,
            300,
        );
    let EntityKind::Cushion(cushion) = &mut me.kind else {
        return false;
    };
    if lava {
        if ignite {
            cushion.base.ticks_frozen = 0;
            me.remaining_fire_ticks = me.remaining_fire_ticks.max(300);
        }
        // `BlockAttachedEntity.hurtServer`：`Invulnerable` 挡住岩浆；没有来源实体，两道玩家门
        // 和 `mobGriefing` 都不管。
        // `BlockAttachedEntity.hurtServer`: `Invulnerable` blocks lava; there is no
        // cause entity, so neither player gate nor `mobGriefing` applies.
        let silent = cushion.base.silent;
        if cushion.base.invulnerable
            || me.removed
            || super::hooks::rejects_environmental_damage(me, DamageKind::Lava, 4.0)
        {
            return false;
        }
        let burn_pitch = (!silent).then(|| 2.0 + me.random.next_float() * 0.4);
        break_from_tick(me, ctx, burn_pitch, true);
        return true;
    }
    if me.remaining_fire_ticks > 0 {
        // 熄火声由世界直接播放，静音坐垫也听得到。
        // The level plays this sound directly, including for silent cushions.
        let pitch = 1.6 + (me.random.next_float() - me.random.next_float()) * 0.4;
        ctx.emit(Command::ProjectileExtinguished { pitch }, me);
    }
    me.remaining_fire_ticks = me.remaining_fire_ticks.min(0);
    false
}

/// tick 里的移除加掉落：发一条命令，串行阶段落地。
///
/// Removal and drop from inside the tick, landed in the serial phase.
pub(crate) fn break_from_tick(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    burn_pitch: Option<f32>,
    killed: bool,
) {
    let EntityKind::Cushion(cushion) = &me.kind else {
        return;
    };
    let drop = HangingDrop {
        kind: HangingDropKind::Cushion(CushionDrop {
            burn_pitch,
            ..CushionDrop::of(cushion)
        }),
        position: me.position,
        pos: cushion.pos,
        direction: mc_bamboo_core::Direction::Up,
        custom_name: None,
        killed,
    };
    me.discard();
    ctx.emit(Command::DropHanging(drop), me);
}

/// `Cushion.dropItem`：碎裂音效、羊毛粒子；`entityDrops` 关着或创造模式玩家打碎时不掉。
///
/// `Cushion.dropItem`: the break sound and wool particles; nothing drops when
/// `entityDrops` is off or a creative player broke it.
pub(crate) fn apply_drop(
    world: &mut crate::world::World,
    source: Option<super::hooks::Subject>,
    position: Vec3,
    drop: CushionDrop,
) {
    if !drop.silent {
        world.play_sound(
            position,
            sounds::sound_event("minecraft:entity.cushion.break"),
            sounds::NEUTRAL,
            1.0,
            1.0,
            false,
        );
    }
    // `showBreakingParticles`：`getY(2/3)` 处 10 个羊毛方块粒子，散布宽 / 4、高 / 4。
    // `showBreakingParticles`: ten wool block particles at `getY(2/3)`.
    world.push_effect(crate::Effect::BlockParticles {
        particle: mc_bamboo_data::registries::particle_type::BLOCK,
        state: wool_of(drop.color),
        position: Vec3::new(
            position.x,
            position.y + f64::from(HEIGHT) * 0.666_666_666_666_666_6,
            position.z,
        ),
        offset: Vec3::new(
            f64::from(WIDTH / 4.0),
            f64::from(HEIGHT / 4.0),
            f64::from(WIDTH / 4.0),
        ),
        speed: 0.05,
        count: 10,
    });
    if world.block_game_rules().entity_drops && !drop.creative_breaker {
        let stack =
            super::hanging::item_with_custom_name(item_of(drop.color), drop.custom_name.as_ref());
        let spawned = world.drop_from_snapshot(source, position, stack);
        // 闪电来源：`setInvulnerableTime(20)`，同一道闪电后面几刻劈不碎它。
        // A lightning cause: `setInvulnerableTime(20)`, so the same bolt's later
        // ticks cannot destroy it.
        if let Some(uid) = spawned.filter(|_| drop.lightning) {
            world.with_entity_mut(uid, &mut |item| {
                if let EntityKind::Item(ground) = &mut item.kind {
                    ground.invulnerable_time = 20;
                }
            });
        }
    }
    if let Some(pitch) = drop.burn_pitch {
        world.play_sound(
            position,
            sounds::sound_event("minecraft:entity.generic.burn"),
            sounds::NEUTRAL,
            0.4,
            pitch,
            false,
        );
    }
}

/// `Cushion.hurtServer` 接 `BlockAttachedEntity.hurtServer` 的落地：`kill` + `dropItem`。玩家的
/// 两道门由调用方先判，无敌、`mobGriefing` 和插件事件由 [`super::hanging::hurt`] 先判。
///
/// The landing of `Cushion.hurtServer` and `BlockAttachedEntity.hurtServer`: `kill` and
/// `dropItem`. The caller checks the two player gates, and [`super::hanging::hurt`] the
/// invulnerability, `mobGriefing` and the plugin event.
pub(crate) fn hurt(
    world: &mut crate::world::World,
    entity: &mut Entity,
    source: HangingHurt,
) -> bool {
    let EntityKind::Cushion(cushion) = &entity.kind else {
        return false;
    };
    let drop = CushionDrop {
        creative_breaker: source.creative_player,
        ..CushionDrop::of(cushion)
    };
    let position = entity.position;
    let uid = entity.id;
    super::hanging::remove_killed(world, entity);
    super::hanging::emit_entity_die(world, position, uid, source.source_entity);
    let origin = world.drop_source(|| super::hooks::drop_subject(entity));
    apply_drop(world, origin, position, drop);
    true
}

/// 闪电直接打碎坐垫，非零推动也会打碎，只有前者保护掉落物。两样都不经过 `hurtServer`，挡得住的
/// 只有插件。
///
/// Lightning and nonzero pushes both break the seat. Lightning also protects its drop. Neither
/// goes through `hurtServer`, so only a plugin can stop them.
pub(crate) fn break_and_drop(world: &mut crate::world::World, uid: EntityUid, source: HangingHurt) {
    let Some(mut entity) = world.take_entity_for_hanging(uid) else {
        return;
    };
    let drop = match &entity.kind {
        EntityKind::Cushion(cushion)
            if !entity.removed && !super::hanging::vetoed(world, &entity, &source) =>
        {
            Some(CushionDrop {
                lightning: source.told.kind == DamageKind::LightningBolt,
                ..CushionDrop::of(cushion)
            })
        }
        _ => None,
    };
    let position = entity.position;
    if drop.is_some() {
        entity.discard();
    }
    let source = world.drop_source(|| super::hooks::drop_subject(&entity));
    world.put_entity_for_hanging(entity);
    if let Some(drop) = drop {
        world.remove_entity(uid);
        super::hanging::emit_entity_die(world, position, uid, None);
        apply_drop(world, source, position, drop);
    }
}

/// `Cushion.destroyIfInFire`：放下的那一刻也查一次。
///
/// `Cushion.destroyIfInFire`, also checked right after placement.
pub(crate) fn destroy_if_in_fire(world: &mut crate::world::World, uid: EntityUid) {
    let Some(position) = world.entity(uid).map(|entity| entity.position) else {
        return;
    };
    if !in_fire(&*world, bounding_box(position)) {
        return;
    }
    // `hurtServer(damageSources().inFire(), 1)`。
    let fire = DamageSource::environment(DamageKind::InFire);
    let _ = super::hanging::hurt(world, uid, HangingHurt::new(&fire, 1.0));
}

/// 坐垫在实体类型表里的 ID。
pub const ENTITY_TYPE: i32 = entity_type::CUSHION;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{BlockTicks, Effect, World, testing::TestLevel};
    use mc_bamboo_data::blocks;

    fn lightning() -> HangingHurt {
        HangingHurt::new(&DamageSource::environment(DamageKind::LightningBolt), 5.0)
    }

    #[test]
    fn cushion_fluid_contact_and_fire_sounds() {
        let position = Vec3::new(0.5, 64.0, 0.5);
        for (block, silent, invulnerable, breaks, expected_sounds, fire) in [
            (
                blocks::LAVA,
                false,
                false,
                true,
                vec!["entity.cushion.break", "entity.generic.burn"],
                0,
            ),
            (blocks::LAVA, true, false, true, vec![], 0),
            (blocks::LAVA, false, true, false, vec![], 300),
            (
                blocks::WATER,
                true,
                false,
                false,
                vec!["entity.generic.extinguish_fire"],
                0,
            ),
            (
                blocks::FIRE,
                false,
                false,
                true,
                vec!["entity.cushion.break"],
                0,
            ),
            (blocks::FIRE, false, true, false, vec![], 10),
        ] {
            let mut level = TestLevel::new();
            level.set(
                BlockPos::new(0, 63, 0),
                BlockState(blocks::STONE).default_state(),
            );
            level.set(
                BlockPos::containing(position),
                BlockState(block).default_state(),
            );
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let mut cushion = Entity::cushion(position, 4);
            let EntityKind::Cushion(data) = &mut cushion.kind else {
                unreachable!()
            };
            data.base.silent = silent;
            data.base.invulnerable = invulnerable;
            data.base.ticks_frozen = 80;
            data.ticks_since_last_check = CHECK_INTERVAL;
            cushion.remaining_fire_ticks = 10;
            let uid = world.spawn_entity(cushion);
            world.tick_entities();
            let entity = world.entity(uid).filter(|e| !e.removed);
            assert_eq!(entity.is_none(), breaks);
            if let Some(entity) = entity {
                assert_eq!(entity.remaining_fire_ticks, fire);
                if block == blocks::LAVA {
                    assert!(
                        matches!(entity.kind, EntityKind::Cushion(c) if c.base.ticks_frozen == 0)
                    );
                }
            }
            let heard: Vec<_> = world
                .into_effects()
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Sound { sound, .. } => Some(sound),
                    _ => None,
                })
                .collect();
            assert_eq!(
                heard,
                expected_sounds
                    .iter()
                    .map(|name| i32::from(sounds::sound_event(&format!("minecraft:{name}"))))
                    .collect::<Vec<_>>()
            );
        }
    }

    /// 岩浆、火、闪电都先问，拒绝了坐垫还在。
    ///
    /// Lava, fire and lightning ask first, and a refusal keeps the cushion.
    #[test]
    fn a_refused_burn_or_bolt_keeps_the_cushion() {
        use crate::entity::hooks::{self, testing};
        for block in [blocks::LAVA, blocks::FIRE, blocks::AIR] {
            let mut level = TestLevel::new();
            let sink = testing::listen(&mut level, hooks::HURT, true);
            level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
            level.set(BlockPos::new(0, 64, 0), BlockState(block).default_state());
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let mut cushion = Entity::cushion(Vec3::new(0.5, 64.0, 0.5), 4);
            let EntityKind::Cushion(data) = &mut cushion.kind else {
                unreachable!()
            };
            data.ticks_since_last_check = CHECK_INTERVAL;
            let uid = world.spawn_entity(cushion);
            let hooks = world.level().entity_hooks().clone();
            match block {
                blocks::AIR => break_and_drop(&mut world, uid, lightning()),
                blocks::FIRE => {
                    destroy_if_in_fire(&mut world, uid);
                    hooks.scope(|| world.tick_entities());
                }
                _ => hooks.scope(|| world.tick_entities()),
            }
            let left: Vec<_> = world.live_entities().iter().map(|e| e.id).collect();
            assert_eq!(left, [uid], "{block}");
            let asked = if block == blocks::FIRE { 2 } else { 1 };
            assert_eq!(testing::seen(&sink), vec!["hurt"; asked], "{block}");
        }
    }

    #[test]
    fn drop_veto_keeps_cushion_identity_after_lightning_breaks_it() {
        use crate::entity::hooks::{self, testing};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, hooks::DROP_ITEM, true);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let seat = Entity::cushion(Vec3::new(0.5, 64., 0.5), 14);
        let kind = seat.kind.entity_type();
        let uid = world.spawn_entity(seat);
        break_and_drop(&mut world, uid, lightning());
        assert!(world.live_entities().is_empty());
        assert_eq!(testing::kinds(&sink), [kind]);
    }

    #[test]
    fn lightning_drop_survives_until_the_twentieth_tick() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let uid = world.spawn_entity(Entity::cushion(Vec3::new(0.5, 64.0, 0.5), 14));
        break_and_drop(&mut world, uid, lightning());
        let item = world
            .live_entities()
            .into_iter()
            .find(|e| e.ground().is_some())
            .unwrap();
        let saved = crate::archive::write_entity(&item.clone().split()).unwrap();
        let loaded = crate::archive::read_entity(&saved, item.id)
            .unwrap()
            .unwrap()
            .into_entity();
        assert_eq!(loaded.ground().unwrap().invulnerable_time, 20);
        for left in (0..20).rev() {
            world.tick_entities();
            assert!(world.with_listed_entity_mut(item.id, &mut |entity| {
                assert_eq!(entity.ground().unwrap().invulnerable_time, left);
                entity.thunder_hit_item(17);
                assert_eq!(entity.removed, left == 0);
            }));
        }
    }

    #[test]
    fn items_and_colours_line_up() {
        assert_eq!(item_of(0), items::WHITE_CUSHION);
        assert_eq!(item_of(15), items::BLACK_CUSHION);
        assert_eq!(color_of_item(items::RED_CUSHION), Some(14));
        assert_eq!(color_of_item(items::STONE), None);
        assert_eq!(DYE_COLOR_NAMES[14], "red");
    }

    #[test]
    fn bounding_box_is_one_by_a_quarter() {
        let bounds = bounding_box(Vec3::new(0.5, 64.0, 0.5));
        assert_eq!(bounds, Aabb::new(0.0, 64.0, 0.0, 1.0, 64.25, 1.0));
    }
}
