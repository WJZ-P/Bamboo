//! 下落的方块，官方 `FallingBlockEntity`。
//!
//! 这类实体不调 `baseTick`：重力、移动、方块效果都在 `tick` 里自己做，落地之后
//! 把方块放回去。放不回去、或者掉出世界时，`dropItem` 且 `entity_drops` 为真
//! 才 `spawnAtLocation`。
//!
//! These entities do not call `baseTick`. When the block cannot be placed back, or it
//! falls out of the world, `dropItem` spawns the block's item via `spawnAtLocation`,
//! but only while the `entity_drops` game rule is on.

use mc_bamboo_core::{BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{BlockAncestor, blocks, tags::block_tags};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    behaviour::common::is_free,
    context::PlaceContext,
    entity::{
        Entity, EntityKind, FallingBlock, KindPublic,
        ctx::{Command, EntityCtx, LandFacts, PlayerView},
        mob::{DamageKind, DamageSource},
        physics,
    },
    shape::Aabb,
    state::{BlockState, HORIZONTAL_FACING, WATERLOGGED},
    world::World,
};

/// `FallingBlockEntity.tick()`：算的部分只做物理和只读判定，落地后果交给一条命令。
///
/// 处理函数 `land_falling_block` 里有完整的 `&mut World`，所以 `canLand` 那几个
/// 需要 `&World` 的方块行为判定不用改签名，也不会出现在只读方块视图里。
pub(crate) fn tick_falling_block(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::FallingBlock(mut data) = me.kind.clone() else {
        return;
    };
    if data.state.is_air() {
        me.discard();
        return;
    }
    data.time += 1;
    me.apply_gravity();
    let movement = me.delta;
    me.move_entity(ctx, movement);
    // `move` 里的摔落伤害可能把铁砧摔裂或设上 `cancelDrop`。只取这两个字段：
    // `data.time` 是这一拍刚加过的，整份拷回来会让 100/600 刻超时永远不触发。
    if let EntityKind::FallingBlock(updated) = &me.kind {
        data.state = updated.state;
        data.cancel_drop = updated.cancel_drop;
    }
    let contacts = me.apply_effects_from_blocks(ctx.blocks());
    // 并行驱动到落地阶段才确认折跃门是否接纳本次触碰。
    // Parallel ticks resolve gateway admission when applying the contact commands.
    let gateway = contacts.touches_gateway();
    contacts.emit(me, ctx);
    if gateway || !crate::portal_travel::PortalState::idle(me.portal_cooldown, me.portal_process) {
        me.kind = EntityKind::FallingBlock(data);
        ctx.emit(Command::FinishFallingPortal, me);
    } else {
        finish_tick(me, data, ctx);
    }
}

pub(super) fn finish_portal(me: &mut Entity, world: &mut World) {
    use crate::portal_travel::PortalState;

    let EntityKind::FallingBlock(data) = me.kind.clone() else {
        return;
    };
    let can_use = me.vehicle.is_none() && !me.removed;
    let delay = super::mob::living::portal_delay(me);
    let entry = PortalState::run(&mut me.portal_cooldown, &mut me.portal_process, |state| {
        state.tick(can_use, 0, delay)
    });
    if let Some(entry) = entry {
        use mc_bamboo_core::DimId;
        let kind = me
            .portal_process
            .map(|process| process.kind)
            .unwrap_or_default();
        if let Some(to) = world.level().falling_portal_target(kind, &me.passengers) {
            super::ctx::apply(Command::portal_transit(Some(kind), entry), me, world);
            let from = world.level().dimension().dim;
            if from != to {
                world.end_tracking(me.id);
            }
            // forceTickAfterTeleportToDuplicate 只看两端维度，末地里的下界门也符合。
            // Either end of the trip can trigger duplication, including a nether portal in the End.
            if from != to && (from == DimId::End || to == DimId::End) {
                // 传送交接保留反弹和阻尼前的行。已离表的原身只执行这一刻剩下的落地或掉落。
                // Hand off the pre-bounce, pre-drag row. Only the detached original finishes this tick.
                let mut original = me.clone();
                original.removed = true;
                finish_tick(
                    &mut original,
                    data,
                    &mut super::ctx::PreciseCtx::new(world, me.id),
                );
            }
            return;
        }
    }
    finish_tick(me, data, &mut super::ctx::PreciseCtx::new(world, me.id));
}

fn finish_tick(me: &mut Entity, data: FallingBlock, ctx: &mut dyn EntityCtx) {
    let entity_drops = ctx.blocks().block_game_rules().entity_drops;
    let mut pos = me.block_position();
    let is_concrete = data.state.is_a(BlockAncestor::ConcretePowderBlock);
    let mut stuck_in_water = is_concrete && ctx.blocks().fluid_state(pos).is_water();
    if is_concrete && me.delta.length_sqr() > 1.0 {
        let context = me.collision_context();
        if let Some(hit) =
            ctx.blocks()
                .clip_collider_source_water(me.old_position, me.position, context)
            && ctx.blocks().fluid_state(hit.pos).is_water()
        {
            pos = hit.pos;
            stuck_in_water = true;
        }
    }
    let out_of_world = pos.y <= ctx.blocks().min_y() || pos.y > ctx.blocks().max_y();
    if !me.on_ground && !stuck_in_water && (data.time > 100 && out_of_world || data.time > 600) {
        // 超时先 `spawnAtLocation` 再 `discard`。`cancelDrop` 不参与这一支，
        // 这一支也不调用 `callOnBrokenAfterFall`。
        if data.drop_item && entity_drops {
            ctx.emit(
                Command::DropItem {
                    stack: ItemStack::new(data.state.block().item, 1),
                },
                me,
            );
        }
        me.discard();
    } else if me.on_ground || stuck_in_water {
        let current_state = ctx.blocks().block_state(pos);
        me.delta = me.delta.multiply(0.7, -0.5, 0.7);
        if !current_state.is(blocks::MOVING_PISTON) {
            ctx.emit(
                Command::LandFallingBlock {
                    data: data.clone(),
                    entity_drops,
                    land: LandFacts {
                        pos,
                        current_state,
                        is_concrete,
                        stuck_in_water,
                    },
                },
                me,
            );
        }
    }
    me.delta = me.delta.scale(physics::air_drag());
    // 官方 `tick()` 在 `tickFallingEntity` 返回真时才把 `data` 写回 `kind`：
    // `time` 已经加过，超时判定靠它跨 tick 累积；实体被丢掉时不写回。
    if !me.removed {
        me.kind = EntityKind::FallingBlock(data);
    }
    // 这个 tick 撞到过东西，同步时不能省掉精确位置。
    me.set_requires_precise_position(me.horizontal_collision || me.vertical_collision);
}

/// `LandFallingBlock` 的处理函数：整个落地流程，含读 `&World` 的放置判定和写方块。
pub(crate) fn land_falling_block(
    me: &mut Entity,
    data: FallingBlock,
    entity_drops: bool,
    land: LandFacts,
    world: &mut World,
) {
    let LandFacts {
        pos,
        current_state,
        is_concrete,
        stuck_in_water,
    } = land;
    let mut data = data;
    if data.cancel_drop {
        // `cancelDrop` 不放回方块，但 `callOnBrokenAfterFall` 仍然要走。
        let center = bounding_box_center(me);
        let state = data.state;
        me.discard();
        broken_after_discard(world, me.id, pos, state, center);
    } else if me.can_land(
        &data,
        current_state,
        is_concrete,
        stuck_in_water,
        world,
        pos,
    ) {
        let mut placed = data.state;
        if placed.has(WATERLOGGED) {
            // `FluidState.is(Fluids.WATER)` 只认水源，流动的水不算。
            if world
                .fluid_state(pos)
                .is(mc_bamboo_data::registries::fluid::WATER)
            {
                placed = placed.with(WATERLOGGED, true);
            }
        }
        // 世界方块事件（Paper 的 `EntityChangeBlockEvent`）拒绝落地时照 Paper：实体消失，
        // 走 `callOnBrokenAfterFall`（铁砧落地声这类），不放方块也不掉物品。
        //
        // A vetoed landing follows Paper: the entity vanishes and `callOnBrokenAfterFall`
        // runs, with neither the block nor a drop.
        if world.vetoes_entity_change(me.id, pos, placed) {
            let center = bounding_box_center(me);
            me.discard();
            crate::behaviour::misc::falling::on_broken_after_fall(world, pos, data.state, center);
            return;
        }
        if world.set_block_and_update(pos, placed) {
            // 两个包都读放置后的世界，onLand 还可能把混凝土粉末变成混凝土。
            // Both packets read back the placement before onLand can harden concrete powder.
            if !me.removed && world.level().has_tracking_players(me.id) {
                world.push_effect(crate::Effect::FallingBlockLanded {
                    entity: me.id,
                    pos,
                    state: world.block_state(pos),
                });
            }
            data.state = placed;
            let block_data = data.block_data.clone();
            me.kind = EntityKind::FallingBlock(data);
            me.discard();
            crate::behaviour::misc::falling::on_land(world, pos, placed, current_state);
            // `blockData != null && blockState.hasBlockEntity()`：方块实体在游戏层按存档
            // 编解码读写，合并交给它（`saveWithoutMetadata` → 顶层覆盖 → `loadWithComponents`）。
            // `blockData != null && blockState.hasBlockEntity()`: block entities are read and
            // written through the save codec in the game layer, which does the merge.
            if let Some(block_data) = block_data
                && placed.has_block_entity()
            {
                world.push_effect(crate::Effect::FallingBlockData {
                    pos,
                    data: block_data,
                });
            }
        } else if data.drop_item && entity_drops {
            // 放不回去：先丢掉实体，再 `callOnBrokenAfterFall`，再生成掉落。
            let center = bounding_box_center(me);
            let state = data.state;
            me.discard();
            broken_after_discard(world, me.id, pos, state, center);
            spawn_falling_drop(me, world, state);
        }
    } else {
        let center = bounding_box_center(me);
        let state = data.state;
        let drop_item = data.drop_item && entity_drops;
        me.discard();
        if drop_item {
            broken_after_discard(world, me.id, pos, state, center);
            spawn_falling_drop(me, world, state);
        }
    }
}

/// `callOnBrokenAfterFall` 的事件（如铁砧摔碎）发生在移除包之后。
/// Events from callOnBrokenAfterFall, such as a broken anvil, follow removal.
fn broken_after_discard(
    world: &mut World,
    id: i32,
    pos: BlockPos,
    state: BlockState,
    center: Vec3,
) {
    if world.level().has_tracking_players(id) {
        world.end_tracking(id);
    }
    crate::behaviour::misc::falling::on_broken_after_fall(world, pos, state, center);
}

/// `Entity.spawnAtLocation(level, block)`：用方块对应的物品，空气不生成也不取实体随机数。
fn spawn_falling_drop(me: &Entity, world: &mut World, state: BlockState) {
    world.drop_from_entity(me, me.position, ItemStack::new(state.block().item, 1));
}

impl Entity {
    /// `FallingBlockEntity.causeFallDamage`：先砸中盒子里的活体，再给铁砧掷那一颗
    /// 裂开的骰子。
    ///
    /// 伤害是 `min(floor(ceil(摔落 - 1) * 每格伤害), 上限)`，在 `float` 上乘。
    /// 被砸的是盒子相交、活着、不是创造 / 旁观玩家的活体
    /// （`NO_CREATIVE_OR_SPECTATOR.and(LIVING_ENTITY_STILL_ALIVE)`），生物按 uid 升序在前，
    /// 玩家在后；每一下都是一次完整的 `hurt`，精确驱动当场落地。
    ///
    /// 返回的永远是假：官方这个方法最后也是 `return false`，下落方块自己不受伤。
    ///
    /// `FallingBlockEntity.causeFallDamage`: hurt the living entities in the box first, then
    /// roll the one die that may crack an anvil.
    ///
    /// The damage is `min(floor(ceil(fall - 1) * per_distance), max)`, multiplied as `float`.
    /// Victims are living entities whose box intersects, alive, and not creative or
    /// spectator players (`NO_CREATIVE_OR_SPECTATOR.and(LIVING_ENTITY_STILL_ALIVE)`), mobs
    /// in ascending uid first, then players; each hit is a full `hurt`, applied on the
    /// spot by the precise driver.
    ///
    /// This always returns false: vanilla's method also ends with `return false`. A falling
    /// block does not hurt itself.
    pub(crate) fn falling_block_cause_fall_damage(
        &mut self,
        ctx: &mut dyn EntityCtx,
        mut data: FallingBlock,
        fall_distance: f64,
    ) -> bool {
        if !data.hurt_entities {
            return false;
        }
        let distance = mth::ceil(fall_distance - 1.0);
        if distance < 0 {
            return false;
        }
        // 官方这里是 `fallDistanceInt * fallDamagePerDistance`，在 `float` 上乘。
        let damage = mth::floor(f64::from(distance as f32 * data.fall_damage_per_distance))
            .min(data.fall_damage_max) as f32;
        self.hurt_entities_below(ctx, &data, damage);
        // 骰子只在既是铁砧、伤害又大于零的时候掷。
        // The roll happens only for an anvil whose fall damage is above zero.
        if data.state.is_tagged(block_tags::ANVIL)
            && damage > 0.0
            && self.random.next_float() < 0.05_f32 + distance as f32 * 0.05_f32
        {
            match anvil_damage(data.state) {
                Some(damaged) => data.state = damaged,
                // 已经是最破的铁砧：落地时方块直接消失。`cancelDrop` 仍会走 `onBrokenAfterFall`（1029）。
                // The anvil is already fully damaged: the block vanishes on landing.
                // `cancelDrop` still runs `onBrokenAfterFall` (1029).
                None => data.cancel_drop = true,
            }
        }
        self.kind = EntityKind::FallingBlock(data);
        false
    }

    /// `level.getEntities(this, getBoundingBox(), predicate).forEach(e -> e.hurt(source, damage))`。
    ///
    /// 伤害种类照 `Fallable.getFallDamageSource`：铁砧 `anvil`、滴水石锥和硫磺尖刺
    /// `fallingStalactite`，其余 `fallingBlock`。下落方块自己是直接实体和造成者，
    /// 击退方向从它这一刻的位置算。
    ///
    /// The damage kind follows `Fallable.getFallDamageSource`: `anvil` for anvils,
    /// `fallingStalactite` for pointed dripstone and sulfur spikes, `fallingBlock`
    /// otherwise. The falling block is both direct and causing entity, and knockback
    /// points away from where it is now.
    fn hurt_entities_below(&mut self, ctx: &mut dyn EntityCtx, data: &FallingBlock, damage: f32) {
        let source =
            DamageSource::falling_block(fall_damage_kind(data.state), self.id, self.position);
        let bounds = self.bounding_box();
        let mut mobs = Vec::new();
        ctx.for_each_other_in(bounds, &mut |other| {
            if !other.removed
                && let KindPublic::Mob(mob) = &other.kind
                && mob.health > 0.0
            {
                mobs.push(other.uid);
            }
        });
        let mut players = Vec::new();
        ctx.blocks().for_each_player(&mut |player| {
            if player.alive
                && !player.creative
                && !player.spectator
                && player_bounds(player).intersects(bounds)
            {
                players.push(player.uid);
            }
        });
        for target in mobs {
            ctx.emit(
                Command::HurtMob {
                    target,
                    source,
                    amount: damage,
                    on_hit: None,
                },
                self,
            );
        }
        for target in players {
            ctx.emit(
                Command::HurtPlayer {
                    target,
                    source,
                    amount: damage,
                },
                self,
            );
        }
    }

    /// 落地那一格能不能换成这个方块。
    ///
    /// 官方还要两个条件：这一格能被替换，而且放下去之后不会接着往下掉。
    fn can_land(
        &self,
        data: &FallingBlock,
        current_state: BlockState,
        is_concrete: bool,
        stuck_in_water: bool,
        world: &World,
        pos: BlockPos,
    ) -> bool {
        // `DirectionalPlaceContext`：空手，点的是这一格的上面。
        let ctx = PlaceContext::directional(world, pos, Direction::Up);
        let may_replace = current_state.can_be_replaced(&ctx, world);
        let would_continue_falling =
            is_free(world.block_state(pos.below())) && (!is_concrete || !stuck_in_water);
        may_replace && data.state.can_survive(world, pos) && !would_continue_falling
    }
}

/// `AABB.getCenter`。刷子方块的 2001 发在碰撞盒中心。
///
/// `AABB.getCenter`. A brushable block's 2001 is sent at the bounding-box centre.
fn bounding_box_center(entity: &Entity) -> Vec3 {
    let bounds = entity.bounding_box();
    Vec3::new(
        (bounds.min_x + bounds.max_x) * 0.5,
        (bounds.min_y + bounds.max_y) * 0.5,
        (bounds.min_z + bounds.max_z) * 0.5,
    )
}

/// `Fallable.getFallDamageSource`：`AnvilBlock` 和 `SpeleothemBlock` 覆写了它，
/// 别的方块用接口默认的 `fallingBlock`（不是 `Fallable` 的方块走同一个）。
///
/// `Fallable.getFallDamageSource`: `AnvilBlock` and `SpeleothemBlock` override it,
/// everything else uses the interface default `fallingBlock` (as do non-`Fallable` blocks).
fn fall_damage_kind(state: BlockState) -> DamageKind {
    if state.is_a(BlockAncestor::AnvilBlock) {
        DamageKind::FallingAnvil
    } else if state.is_a(BlockAncestor::SpeleothemBlock) {
        DamageKind::FallingStalactite
    } else {
        DamageKind::FallingBlock
    }
}

/// 玩家视图的 `Entity.getBoundingBox()`：宽高取自视图（随姿势变）。
///
/// A player's `getBoundingBox()`, with the width and height of the view (they follow the pose).
fn player_bounds(player: &PlayerView) -> Aabb {
    let half = f64::from(player.width) / 2.0;
    let feet = player.position;
    Aabb::new(
        feet.x - half,
        feet.y,
        feet.z - half,
        feet.x + half,
        feet.y + f64::from(player.height),
        feet.z + half,
    )
}

/// `AnvilBlock.damage`：铁砧裂一级，朝向不变。已经是最破的那种时返回 `None`。
fn anvil_damage(state: BlockState) -> Option<BlockState> {
    let facing = state.get(HORIZONTAL_FACING);
    if state.is(blocks::ANVIL) {
        Some(BlockState(blocks::CHIPPED_ANVIL).with(HORIZONTAL_FACING, facing))
    } else if state.is(blocks::CHIPPED_ANVIL) {
        Some(BlockState(blocks::DAMAGED_ANVIL).with(HORIZONTAL_FACING, facing))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;

    use crate::{BlockTicks, World, entity::EntityKind, state::BlockState, testing::TestLevel};

    const GROUND: BlockPos = BlockPos::new(0, 64, 0);

    /// 从 `start` 开始掉，直到世界里出现第一个物品实体或下落方块没了。
    ///
    /// Drops from `start` until the first ground item appears or the falling block is gone.
    fn fall_until_spawn(
        level: &mut TestLevel,
        start: BlockPos,
        state: u32,
        limit: usize,
    ) -> Vec<crate::entity::Entity> {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let id = world.spawn_falling_block(start, BlockState(state));
        // 官方的 `time > 100 && out_of_world || time > 600`：这里要测的是 600 刻那一支，
        // 所以把 `time` 直接设到边界前，让方块在没有地面可落的世界里继续掉。
        if start.y < 0 {
            world.with_entity_mut(id, &mut |entity| {
                if let EntityKind::FallingBlock(data) = &mut entity.kind {
                    data.time = 590;
                }
            });
        }
        for _ in 0..limit {
            world.tick_entities();
            let live = world.live_entities();
            if live.iter().any(|entity| entity.ground().is_some()) || world.entity_ids().is_empty()
            {
                return live;
            }
        }
        world.live_entities()
    }

    #[test]
    fn drop_veto_keeps_failed_sand_landing_empty() {
        use crate::entity::hooks::{self, testing};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, hooks::DROP_ITEM, true);
        level.set(GROUND, BlockState(blocks::STONE));
        level.set(BlockPos::new(0, 65, 0), BlockState(blocks::TORCH));
        let live = fall_until_spawn(&mut level, BlockPos::new(0, 66, 0), blocks::SAND, 8);
        assert!(live.is_empty());
        assert_eq!(
            testing::kinds(&sink),
            [mc_bamboo_data::registries::entity_type::FALLING_BLOCK]
        );
    }

    /// 落地放不回去时，只有 `entity_drops` 开着才 `spawnAtLocation`。
    ///
    /// Only an enabled `entity_drops` rule spawns the item when landing fails.
    #[test]
    fn a_failed_landing_drops_only_when_entity_drops_is_on() {
        for enabled in [true, false] {
            let mut level = TestLevel::new();
            level.rules.entity_drops = enabled;
            level.set(GROUND, BlockState(blocks::STONE));
            // 火把占着落点，沙子不能替换它。
            level.set(BlockPos::new(0, 65, 0), BlockState(blocks::TORCH));
            let live = fall_until_spawn(&mut level, BlockPos::new(0, 66, 0), blocks::SAND, 8);
            let items: Vec<_> = live.iter().filter_map(|entity| entity.ground()).collect();
            assert_eq!(items.len(), usize::from(enabled), "entity_drops={enabled}");
            if enabled {
                assert_eq!(items[0].stack, ItemStack::new(items::SAND, 1));
                assert_eq!(items[0].pickup_delay, 10);
            }
        }
    }

    /// 一只不动的牛站在 `GROUND` 上面，铁砧从 `drop_y` 掉下来砸它。返回牛最后的血量和
    /// 它记下的 `lastHurtByMob`。
    ///
    /// A still cow stands on `GROUND` and an anvil drops onto it from `drop_y`. Returns the
    /// cow's final health and its `lastHurtByMob`.
    fn anvil_on_cow(drop_y: i32, helmet: bool, hurts: bool) -> (f32, Option<i32>, i32) {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let mut level = TestLevel::new();
        level.set(GROUND, BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cow = crate::entity::Entity::cow(Vec3::new(0.7, 65.0, 0.6));
        if let Some(mob) = cow.kind.mob_mut() {
            mob.no_ai = true;
            if helmet {
                mob.equipment
                    .set(EquipmentSlot::Head, ItemStack::new(items::STONE, 1));
            }
        }
        let cow = world.spawn_entity(cow);
        let anvil =
            world.spawn_falling_block(BlockPos::new(0, drop_y, 0), BlockState(blocks::ANVIL));
        if hurts {
            world.with_entity_mut(anvil, &mut |entity| entity.set_hurts_entities(2.0, 40));
        }
        for _ in 0..40 {
            world.tick_entities();
            if world.entity(anvil).is_none() {
                break;
            }
        }
        let cow = world.entity(cow).expect("the cow survives");
        let mob = cow.kind.mob().expect("a mob");
        (mob.health, mob.last_hurt_by_mob, mob.hurt_time)
    }

    /// `causeFallDamage` 砸中盒子相交的活体，下落方块不是活体，不记仇。
    ///
    /// `causeFallDamage` hurts the living entity whose box intersects; a falling block is
    /// not living and leaves no grudge.
    #[test]
    fn a_falling_anvil_hurts_the_mob_below() {
        let (health, grudge, hurt_time) = anvil_on_cow(68, false, true);
        assert!(health < 10.0, "health {health}");
        assert!(health > 0.0, "health {health}");
        assert_eq!(grudge, None);
        assert!(hurt_time > 0);
        let (untouched, _, _) = anvil_on_cow(68, false, false);
        assert_eq!(untouched, 10.0, "no setHurtsEntities, no damage");
    }

    /// `DAMAGES_HELMET`：头上有任何东西，伤害乘 0.75。
    ///
    /// `DAMAGES_HELMET`: anything on the head scales the damage by 0.75.
    #[test]
    fn something_on_the_head_takes_a_quarter_off() {
        let (bare, _, _) = anvil_on_cow(68, false, true);
        let (covered, _, _) = anvil_on_cow(68, true, true);
        assert_eq!((10.0 - bare) * 0.75, 10.0 - covered);
    }

    /// 超过 600 刻时按同一条规则生成掉落物，不调用 `onBrokenAfterFall`。
    ///
    /// The 600-tick timeout spawns the item under the same rule, without `onBrokenAfterFall`.
    #[test]
    fn a_timeout_drops_only_when_entity_drops_is_on() {
        for enabled in [true, false] {
            let mut level = TestLevel::new();
            level.rules.entity_drops = enabled;
            // 世界底部又没有地面时，方块一路掉到 `min_y` 以下；`time > 100` 之后
            // 的那一支和 `time > 600` 共用同一段 `spawnAtLocation` + `discard`。
            let live = fall_until_spawn(&mut level, BlockPos::new(0, -50, 0), blocks::SAND, 620);
            eprintln!(
                "enabled={enabled} live={:?}",
                live.iter()
                    .map(|e| (e.id, e.position.y, e.ground().map(|g| g.stack.clone())))
                    .collect::<Vec<_>>()
            );
            let items: Vec<_> = live.iter().filter_map(|entity| entity.ground()).collect();
            assert_eq!(items.len(), usize::from(enabled), "entity_drops={enabled}");
            if enabled {
                assert_eq!(items[0].stack, ItemStack::new(items::SAND, 1));
            }
        }
    }

    /// 沙子掉进一根岩浆柱：`LavaFluid.entityInside` 让它 `lavaIgnite`（300 刻火）再 `lavaHurt`，
    /// `FallingBlockEntity.hurtServer` 照 `isInvulnerableToBase` `markHurt`；`Invulnerable` 的照样
    /// 着火，但不 `markHurt`。返回（有没有 `markHurt` 过，最后的火刻数）。改坏确认：下落方块不看
    /// 岩浆时两样都没有，这条失败。
    ///
    /// Sand drops into a lava column: `LavaFluid.entityInside` runs `lavaIgnite` (300 fire ticks)
    /// and then `lavaHurt`, and `FallingBlockEntity.hurtServer` marks hurt per
    /// `isInvulnerableToBase`; an `Invulnerable` one still catches fire but never marks hurt.
    /// Returns (whether it ever marked hurt, the last fire ticks).
    fn sand_through_lava(invulnerable: bool) -> (bool, i32) {
        let mut level = TestLevel::new();
        level.set(GROUND, BlockState(blocks::STONE));
        for y in 65..=75 {
            level.set(BlockPos::new(0, y, 0), BlockState(blocks::LAVA));
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_falling_block(BlockPos::new(0, 80, 0), BlockState(blocks::SAND));
        world.with_entity_mut(id, &mut |entity| {
            if let EntityKind::FallingBlock(data) = &mut entity.kind {
                data.invulnerable = invulnerable;
            }
        });
        let mut marked = false;
        let mut fire = 0;
        for _ in 0..30 {
            let before = world.entity(id).map(|entity| entity.outside_sync.hurt);
            world.tick_entities();
            let Some(entity) = world.entity(id) else {
                break;
            };
            marked |= Some(entity.outside_sync.hurt) != before;
            fire = entity.remaining_fire_ticks;
        }
        (marked, fire)
    }

    #[test]
    fn lava_sets_a_falling_block_alight_and_marks_it_hurt_unless_invulnerable() {
        assert_eq!(sand_through_lava(false), (true, 300));
        assert_eq!(sand_through_lava(true), (false, 300));
    }

    /// `FallingBlockEntity.hurtServer` 走 `isInvulnerableToBase`：`Invulnerable` 时只有创造模式
    /// 玩家和 `#bypasses_invulnerability` 的伤害让它 `markHurt`；`hurtServer` 总是返回假。
    ///
    /// `FallingBlockEntity.hurtServer` goes through `isInvulnerableToBase`: when `Invulnerable`,
    /// only creative players and `#bypasses_invulnerability` damage make it mark hurt;
    /// `hurtServer` always returns false.
    #[test]
    fn an_invulnerable_falling_block_marks_hurt_only_for_creative_or_bypassing_damage() {
        use crate::entity::mob::{DamageKind, DamageSource};
        use mc_bamboo_core::Vec3;
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let cases = [
            (false, DamageSource::environment(DamageKind::Generic), true),
            (true, DamageSource::environment(DamageKind::Generic), false),
            (
                true,
                DamageSource::player(99, Vec3::default(), false),
                false,
            ),
            (true, DamageSource::player(99, Vec3::default(), true), true),
            (
                true,
                DamageSource::environment(DamageKind::OutOfWorld),
                true,
            ),
        ];
        for (invulnerable, source, marks) in cases {
            let id = world.spawn_falling_block(BlockPos::new(0, 80, 0), BlockState(blocks::SAND));
            world.with_entity_mut(id, &mut |entity| {
                if let EntityKind::FallingBlock(data) = &mut entity.kind {
                    data.invulnerable = invulnerable;
                }
            });
            let before = world.entity(id).map(|entity| entity.outside_sync.hurt);
            assert!(!world.hurt_mob(id, source, 1.0));
            let after = world.entity(id).map(|entity| entity.outside_sync.hurt);
            assert_eq!(
                before != after,
                marks,
                "invulnerable={invulnerable} {source:?}"
            );
        }
    }
}
