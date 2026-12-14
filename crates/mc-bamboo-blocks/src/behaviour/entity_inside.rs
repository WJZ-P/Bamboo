//! 会写世界的 `entityInside`：压力板（`BasePressurePlateBlock`）、绊线（`TripWireBlock`）、
//! 能被箭按下的按钮（`ButtonBlock`）和被压倒的大型垂滴叶（`BigDripleafBlock`）。
//!
//! 官方在 `Entity.checkInsideBlocks` 里逐格当场调用 `entityInside`。蜘蛛网、细雪、甜浆果丛
//! 这些只改实体自己的效果留在三条实体路径里（通用实体、生物、玩家）；这里的几种要改方块、
//! 排计划刻、数范围里的实体，所以三条路径都把触发它们的实体描述成 [`InsideEntity`] 交过来。
//!
//! Block `entityInside` overrides that write the world: pressure plates, tripwires, buttons
//! and big dripleaves. The three entity paths (plain entities, mobs, players) hand the touching
//! entity over as an [`InsideEntity`]; effects that only change the entity itself stay on those
//! paths.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::BlockAncestor;

use crate::{
    entity::{
        Entity, EntityKind, EntityUid, KindPublic,
        mob::{Mob, MobType},
    },
    game_event::dispatch::EventContext,
    shape::Aabb,
    state::BlockState,
    world::World,
};

/// 触发 `entityInside` 的那个实体。正在 tick 的实体已经离开实体表（玩家在玩家表里），
/// 数范围里的实体时按 `uid` 去掉表里的那一份，再单独把它算进去。
///
/// The entity whose `entityInside` runs. A ticking entity is out of the entity table, so the
/// counts skip its `uid` in the tables and add it from here instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InsideEntity {
    pub uid: EntityUid,
    /// `getBoundingBox()`，移动之后的位置。
    pub bounds: Aabb,
    /// `position().y`，移动之后的位置。大型垂滴叶的 `canEntityTilt` 读它。
    ///
    /// `position().y` after the move, read by the big dripleaf's `canEntityTilt`.
    pub y: f64,
    /// `onGround()`，移动之后的值。
    ///
    /// `onGround()` after the move.
    pub on_ground: bool,
    /// `instanceof LivingEntity`：石质压力板只认它。
    pub living: bool,
    /// `isIgnoringBlockTriggers()`。
    pub ignores_triggers: bool,
    /// `instanceof AbstractArrow`（箭、光灵箭、三叉戟）：木按钮只认它。
    ///
    /// `instanceof AbstractArrow` (arrows, spectral arrows, tridents): wooden buttons only
    /// count these.
    pub arrow: bool,
    /// 下落方块接触蛙卵时将其破坏。 A falling block crushes frogspawn on contact.
    pub falling_block: bool,
    /// `instanceof AbstractBoat`：船压碎睡莲。 / A boat crushes lily pads.
    pub boat: bool,
    /// 压力板 `gameEvent(entity, ...)` 的 `GameEvent.Context.of(entity)`。
    pub context: EventContext,
}

impl InsideEntity {
    /// 生物之外的实体。矿车在 tick 时 `kind` 被临时换掉，调用方要在放回之后再取。
    ///
    /// Anything but a mob. A minecart's `kind` is swapped out while it ticks, so callers take
    /// this after putting it back.
    pub fn of_entity(me: &Entity) -> Self {
        if let EntityKind::Mob(mob) = &me.kind {
            return Self::of_mob(me, mob);
        }
        let dampens = match &me.kind {
            EntityKind::Item(item) => item_dampens_vibrations(item.stack.item),
            _ => false,
        };
        Self {
            uid: me.id,
            bounds: me.bounding_box(),
            y: me.position.y,
            on_ground: me.on_ground,
            living: false,
            // `Display` / `Interaction` / `Marker.isIgnoringBlockTriggers()` 恒真。
            // Displays, interactions and markers always ignore block triggers.
            ignores_triggers: matches!(
                me.kind,
                EntityKind::OminousItemSpawner(_) | EntityKind::Decor(_)
            ),
            arrow: matches!(me.kind, EntityKind::Arrow(_)),
            falling_block: me.kind.is_falling_block(),
            boat: matches!(me.kind, EntityKind::Boat(_)),
            context: EventContext {
                source_entity: Some(me.id),
                dampens_vibrations: dampens,
                ..Default::default()
            },
        }
    }

    /// 生物：tick 期间 `me.kind` 是占位的，种类从取出来的 `mob` 读。
    ///
    /// A mob: `me.kind` is a placeholder while it ticks, so the kind comes from `mob`.
    pub fn of_mob(me: &Entity, mob: &Mob) -> Self {
        Self {
            uid: me.id,
            bounds: me.bounding_box(),
            y: me.position.y,
            on_ground: me.on_ground,
            living: true,
            ignores_triggers: mob_ignores_block_triggers(mob.mob_type, mob.armor_stand.is_marker()),
            arrow: false,
            falling_block: false,
            boat: false,
            context: EventContext {
                source_entity: Some(me.id),
                // `Warden.dampensVibrations()` 恒真。
                dampens_vibrations: matches!(mob.mob_type, MobType::Warden),
                ..Default::default()
            },
        }
    }
}

/// 物品实体的 `dampensVibrations()`：物品在 `#dampens_vibrations` 里。
fn item_dampens_vibrations(item: i32) -> bool {
    crate::state::item_is_tagged(item, mc_bamboo_data::tags::item_tags::DAMPENS_VIBRATIONS)
}

/// 生物的 `isIgnoringBlockTriggers()`：蝙蝠恒真，盔甲架看 `isMarker()`。
const fn mob_ignores_block_triggers(mob_type: MobType, marker: bool) -> bool {
    matches!(mob_type, MobType::Bat) || (matches!(mob_type, MobType::ArmorStand) && marker)
}

/// 数实体时每个候选的两条事实。
///
/// The two facts each counted candidate carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub living: bool,
    pub ignores_triggers: bool,
}

fn public_candidate(kind: &KindPublic) -> Candidate {
    match kind {
        KindPublic::Mob(mob) => Candidate {
            living: true,
            ignores_triggers: mob_ignores_block_triggers(mob.mob_type, mob.armor_stand.is_marker()),
        },
        KindPublic::OminousItemSpawner(_) | KindPublic::Decor(_) => Candidate {
            living: false,
            ignores_triggers: true,
        },
        _ => Candidate {
            living: false,
            ignores_triggers: false,
        },
    }
}

/// `Level.getEntities(null, area, NO_SPECTATORS)` 里满足 `keep` 的个数。
///
/// 实体表、玩家表和正在 tick 的那个实体各算一次；两张表里和它同 `uid` 的不算。
/// 末影龙的分体不在主世界，不管。
///
/// How many of `Level.getEntities(null, area, NO_SPECTATORS)` pass `keep`. The entity table,
/// the players and the ticking entity are each counted; table rows with its `uid` are skipped.
pub(crate) fn count_entities(
    world: &World,
    area: Aabb,
    ticking: Option<&InsideEntity>,
    keep: impl Fn(Candidate, EntityUid) -> bool,
) -> usize {
    let skip = ticking.map(|entity| entity.uid);
    let mut count = 0;
    world.level().for_each_entity_in(area, &mut |public| {
        if Some(public.uid) != skip
            && !public.removed
            && public.bounding_box().intersects(area)
            && keep(public_candidate(&public.kind), public.uid)
        {
            count += 1;
        }
    });
    world.level().for_each_player(&mut |player| {
        if Some(player.uid) == skip || player.spectator {
            return;
        }
        let half = f64::from(player.width) / 2.0;
        let bounds = Aabb::new(
            player.position.x - half,
            player.position.y,
            player.position.z - half,
            player.position.x + half,
            player.position.y + f64::from(player.height),
            player.position.z + half,
        );
        let candidate = Candidate {
            living: true,
            ignores_triggers: false,
        };
        if bounds.intersects(area) && keep(candidate, player.uid) {
            count += 1;
        }
    });
    if let Some(entity) = ticking {
        let candidate = Candidate {
            living: entity.living,
            ignores_triggers: entity.ignores_triggers,
        };
        if entity.bounds.intersects(area) && keep(candidate, entity.uid) {
            count += 1;
        }
    }
    count
}

/// 这个状态的 `entityInside` 会不会写世界。实体路径只为这些格子交出 [`InsideEntity`]。
///
/// Whether this state's `entityInside` writes the world; entity paths only report these cells.
pub fn writes_world(state: BlockState) -> bool {
    state.is_a(BlockAncestor::BasePressurePlateBlock)
        || state.is_a(BlockAncestor::TripWireBlock)
        || state.is_a(BlockAncestor::ButtonBlock)
        || state.is(mc_bamboo_data::blocks::BIG_DRIPLEAF)
}

/// `state.entityInside(level, pos, entity, ...)` 写世界的那部分。`state` 是
/// `checkInsideBlocks` 访问这一格时读到的状态。
///
/// 执行时重读这一格：官方是访问时当场调用，读到的就是当前状态；并行驱动把命令攒到落地阶段，
/// 前面的命令可能已经拆掉或改过这一格，换了方块就不再执行，同一种方块用当前状态。
///
/// The world-writing part of `state.entityInside`; `state` is what `checkInsideBlocks` read.
/// The cell is read again here: vanilla calls it on the spot, while the parallel driver may
/// apply it after other commands changed the cell, so a different block is skipped.
pub fn entity_inside(world: &mut World, pos: BlockPos, state: BlockState, entity: &InsideEntity) {
    let current = world.block_state(pos);
    if !current.is_same_block(state) {
        return;
    }
    let state = current;
    if state.is_a(BlockAncestor::BasePressurePlateBlock) {
        super::attached::pressure_plate::entity_inside(state, world, pos, entity);
    } else if state.is_a(BlockAncestor::TripWireBlock) {
        super::machines::tripwire::entity_inside(state, world, pos, entity);
    } else if state.is_a(BlockAncestor::ButtonBlock) {
        super::attached::button_entity_inside(state, world, pos, entity);
    } else if state.is(mc_bamboo_data::blocks::BIG_DRIPLEAF) {
        super::plants::big_dripleaf_entity_inside(state, world, pos, entity);
    } else if entity.falling_block
        && state.is(mc_bamboo_data::blocks::FROGSPAWN)
        && !world.vetoes_entity_change(entity.uid, pos, world.fluid_state(pos).legacy_block())
    {
        // 世界方块事件拒绝时蛙卵留着。 / A vetoed change keeps the frogspawn.
        world.destroy_block(pos, false, crate::world::UPDATE_LIMIT);
    }
}

/// 方块中心，`gameEvent(entity, event, pos)` 的位置。
pub(crate) fn center(pos: BlockPos) -> Vec3 {
    crate::world::block_center_public(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 落地时这一格已经不是压力板了（并行驱动里前面的命令拆了它）：什么也不写。
    #[test]
    fn a_cell_that_changed_block_is_left_alone() {
        use mc_bamboo_data::blocks;

        use crate::{BlockTicks, testing::TestLevel};

        let pos = BlockPos::new(0, 64, 0);
        let mut level = TestLevel::new();
        level.set(pos.below(), BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        let entity = InsideEntity {
            uid: 7,
            bounds: Aabb::new(0.2, 64.0, 0.2, 0.8, 65.8, 0.8),
            y: 64.0,
            on_ground: true,
            living: true,
            ignores_triggers: false,
            arrow: false,
            falling_block: false,
            boat: false,
            context: EventContext::default(),
        };
        let mut world = World::new(&mut level, &mut ticks);
        entity_inside(
            &mut world,
            pos,
            BlockState(blocks::OAK_PRESSURE_PLATE),
            &entity,
        );
        assert!(world.block_state(pos).is_air());
        drop(world);
        level.set(pos, BlockState(blocks::OAK_PRESSURE_PLATE));
        let mut world = World::new(&mut level, &mut ticks);
        entity_inside(
            &mut world,
            pos,
            BlockState(blocks::OAK_PRESSURE_PLATE),
            &entity,
        );
        assert!(world.block_state(pos).get(crate::state::POWERED));
    }

    #[test]
    fn bats_and_marker_stands_ignore_block_triggers() {
        assert!(mob_ignores_block_triggers(MobType::Bat, false));
        assert!(mob_ignores_block_triggers(MobType::ArmorStand, true));
        assert!(!mob_ignores_block_triggers(MobType::ArmorStand, false));
        assert!(!mob_ignores_block_triggers(MobType::Pig, true));
    }
}
