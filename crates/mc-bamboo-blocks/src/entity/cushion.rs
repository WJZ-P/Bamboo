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
use mc_bamboo_data::{items, registries::entity_type, sounds, tags::block_tags};

use crate::{
    shape::{Aabb, BooleanOp, CollisionContext},
    state::BlockState,
};

use super::{
    Entity, EntityKind, EntityUid,
    ctx::{BlockView, Command, EntityCtx},
    decor::EntityBase,
    hanging::{HangingDrop, HangingDropKind, HangingHurt},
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
    /// 坐着的玩家（官方 `getPassengers()`，ID 小于 [`super::FIRST_ENTITY_ID`]）。
    ///
    /// The seated players (vanilla `getPassengers()`).
    pub passengers: Vec<EntityUid>,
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
    pub passengers: Vec<EntityUid>,
    pub needs_sync: bool,
}

impl Cushion {
    pub fn new(pos: BlockPos) -> Self {
        Self {
            base: EntityBase::default(),
            pos,
            color: 0,
            passengers: Vec::new(),
            ticks_since_last_check: 0,
            needs_sync: true,
        }
    }

    pub fn public(&self) -> CushionPublic {
        CushionPublic {
            base: self.base.clone(),
            pos: self.pos,
            color: self.color,
            passengers: self.passengers.clone(),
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
    // `tickAtCheckInterval`：碰到火就 `hurtServer(inFire, 1)`。
    // `tickAtCheckInterval`: touching fire runs `hurtServer(inFire, 1)`.
    if !me.removed && in_fire(ctx.blocks(), bounds) {
        break_from_tick(me, ctx);
        return;
    }
    if me.removed || would_survive_at(ctx.blocks(), bounds) {
        return;
    }
    // 站不住：`discard()` 再 `dropItem(level, null)`。
    // No longer supported: `discard()` then `dropItem(level, null)`.
    break_from_tick(me, ctx);
}

/// tick 里的移除加掉落：发一条命令，串行阶段落地。
///
/// Removal and drop from inside the tick, landed in the serial phase.
fn break_from_tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::Cushion(cushion) = &me.kind else {
        return;
    };
    let drop = HangingDrop {
        kind: HangingDropKind::Cushion(CushionDrop {
            color: cushion.color,
            custom_name: cushion.base.custom_name.clone(),
            silent: cushion.base.silent,
            creative_breaker: false,
        }),
        position: me.position,
        pos: cushion.pos,
        direction: mc_bamboo_core::Direction::Up,
        custom_name: None,
    };
    me.discard();
    ctx.emit(Command::DropHanging(drop), me);
}

/// `Cushion.dropItem`：碎裂音效、羊毛粒子；`entityDrops` 关着或创造模式玩家打碎时不掉。
///
/// `Cushion.dropItem`: the break sound and wool particles; nothing drops when
/// `entityDrops` is off or a creative player broke it.
pub(crate) fn apply_drop(world: &mut crate::world::World, position: Vec3, drop: CushionDrop) {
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
    if !world.block_game_rules().entity_drops || drop.creative_breaker {
        return;
    }
    // 闪电来源时官方给掉落物 20 刻 `invulnerableTime`；Bamboo 的闪电不伤地上的物品，
    // 这一步没有可见差别。
    // Lightning gives the drop 20 ticks of `invulnerableTime`; Bamboo's lightning
    // never hurts ground items, so it makes no visible difference.
    let stack =
        super::hanging::item_with_custom_name(item_of(drop.color), drop.custom_name.as_ref());
    let _ = world.spawn_at_location(position, stack);
}

/// `Cushion.hurtServer`（玩家的两道门由调用方先判）接 `BlockAttachedEntity.hurtServer`：
/// 无敌挡住；`mobGriefing` 关着时生物打不掉；没移除就 `kill` + `dropItem`。返回是否生效。
///
/// `Cushion.hurtServer` (the two player gates are checked by the caller) then
/// `BlockAttachedEntity.hurtServer`. Returns whether the hit took effect.
pub(crate) fn hurt(
    world: &mut crate::world::World,
    entity: &mut Entity,
    source: HangingHurt,
) -> bool {
    let EntityKind::Cushion(cushion) = &entity.kind else {
        return false;
    };
    // `isInvulnerableToBase`：`Invulnerable` 挡住一切非创造、不绕过无敌的来源。
    // `isInvulnerableToBase`: `Invulnerable` blocks everything but creative players
    // and sources that bypass invulnerability.
    if cushion.base.invulnerable && !source.bypasses_invulnerability && !source.creative_player {
        return false;
    }
    if !world.block_game_rules().mob_griefing && source.attacker_is_mob {
        return false;
    }
    let drop = CushionDrop {
        color: cushion.color,
        custom_name: cushion.base.custom_name.clone(),
        silent: cushion.base.silent,
        creative_breaker: source.creative_player,
    };
    let position = entity.position;
    entity.discard();
    apply_drop(world, position, drop);
    true
}

/// `Cushion.thunderHit`：没移除就 `kill` 再 `dropItem(闪电)`。
///
/// `Cushion.thunderHit`: when not removed, `kill` then `dropItem(lightning)`.
pub(crate) fn thunder_hit(world: &mut crate::world::World, uid: EntityUid) {
    let Some(mut entity) = world.take_entity_for_hanging(uid) else {
        return;
    };
    let drop = match &entity.kind {
        EntityKind::Cushion(cushion) if !entity.removed => Some(CushionDrop {
            color: cushion.color,
            custom_name: cushion.base.custom_name.clone(),
            silent: cushion.base.silent,
            creative_breaker: false,
        }),
        _ => None,
    };
    let position = entity.position;
    if drop.is_some() {
        entity.discard();
    }
    world.put_entity_for_hanging(entity);
    if let Some(drop) = drop {
        world.remove_entity(uid);
        apply_drop(world, position, drop);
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
    let _ = super::hanging::hurt(world, uid, HangingHurt::environment());
}

/// 坐垫在实体类型表里的 ID。
pub const ENTITY_TYPE: i32 = entity_type::CUSHION;

#[cfg(test)]
mod tests {
    use super::*;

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
