//! 实体运动和碰撞，官方 `Entity` 里和移动、落地、方块效果有关的那部分。
//!
//! 下落的方块和点燃的 TNT 走 `maxUpStep == 0` 的那条路。上台阶在 `sweep_movement` 里，
//! 只有玩家把台阶高度传进来时才发生。实体之间仍然不挡路；世界边界按官方
//! `Entity.collectCollidersIgnoringWorldBorder` 在实体离边界够近时加进碰撞体。
//!
//! Falling blocks and primed TNT take the `maxUpStep == 0` path. Step-up lives in
//! `sweep_movement` and runs only when a caller passes a step height. Entities still
//! do not block each other; the world border joins the colliders, as in vanilla
//! `Entity.collectCollidersIgnoringWorldBorder`, when the source is close enough.
//!
//! 方块碰撞按官方的 `VoxelShape.collide` 扫掠。官方的形状是体素网格，每个格子是一个
//! 体素；形状表里一个盒子就是一个格子，所以那条沿体素走的循环退化成逐盒子的判定，
//! 结果和官方逐位相同。

use std::cmp::Ordering;

use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{
    BlockAncestor, blocks,
    tags::{block_tags, fluid_tags},
};

use crate::{
    WorldBorder,
    behaviour::entity_inside,
    entity::{
        Entity, EntityKind, Movement, axis_component,
        ctx::{BlockView, Command, EntityCtx},
        inside_effects::{InsideEffect, StepCollector},
        landing, with_axis,
    },
    portal_travel::{PortalKind, PortalState},
    shape::{self, Aabb, BooleanOp, CollisionContext, EntityContext},
    state::BlockState,
    world,
};

/// `getDefaultGravity()`：下落方块和 TNT 都用默认重力。
const GRAVITY: f64 = 0.04;

/// 一次 `Entity.move` 走完（没被移除）时，`applyMovementEmissionAndPlaySound` 要的东西：
/// 碰撞后的位移和 `getOnPosLegacy()` 那格。
///
/// What `applyMovementEmissionAndPlaySound` needs after one `Entity.move` that did not remove
/// the entity: the collided movement and the `getOnPosLegacy()` cell.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moved {
    /// 碰撞后的位移。 / The movement after collisions.
    pub movement: Vec3,
    /// `getOnPosLegacy()`。
    pub legacy_pos: BlockPos,
    /// `getOnPosLegacy()` 那格的状态。 / The state at `getOnPosLegacy()`.
    pub legacy_state: BlockState,
}

/// [`Entity::movement_emission`] 的结果：要发的事件，以及 `MovementEmission.ALL` 还要放的声音。
///
/// The result of [`Entity::movement_emission`]: the event to post, and which sounds an
/// `MovementEmission.ALL` entity also plays.
pub(crate) struct MovementEmission {
    /// `STEP` / `SWIM` 和 `GameEvent.Context` 里的方块状态。
    /// `STEP` / `SWIM` and the context block state.
    pub event: Option<(crate::game_event::GameEvent, Option<BlockState>)>,
    /// `getOnPosLegacy()` 那格踩上了：`walkingStepSound` 用那格的状态。
    /// The `getOnPosLegacy()` cell took the step; `walkingStepSound` uses its state.
    pub legacy_step: bool,
    /// 走到了水里那一支：`waterSwimSound`。 / Fell through to the water branch: `waterSwimSound`.
    pub swam: bool,
}

/// `getAirDrag()`：`0.98F`，这里保存的是那个 float 变成 double 之后的值。
pub(crate) fn air_drag() -> f64 {
    f64::from(0.98_f32)
}

/// `Mth.equal`：两个 double 差得足够小就算相等。官方写的是 `1.0E-5F`。
fn nearly_equal(first: f64, second: f64) -> bool {
    (second - first).abs() < f64::from(1.0e-5_f32)
}

/// Java 的 `!(left > right)`。NaN 的比较是假，取反之后是真，不能写成 `<=`。
///
/// Java's `!(left > right)`. A NaN comparison is false, so the negation is true; `<=` is not.
fn java_not_gt<T: PartialOrd>(left: T, right: T) -> bool {
    left.partial_cmp(&right) != Some(Ordering::Greater)
}

/// Java 的 `!(left <= right)`。NaN 时为真。
///
/// Java's `!(left <= right)`. True when either side is NaN.
fn java_not_le<T: PartialOrd>(left: T, right: T) -> bool {
    !matches!(
        left.partial_cmp(&right),
        Some(Ordering::Less | Ordering::Equal)
    )
}

/// `AxisCycle.FORWARD.cycle(axis)`：X 转到 Y，Y 转到 Z，Z 转到 X。
fn forward(axis: Axis) -> Axis {
    match axis {
        Axis::X => Axis::Y,
        Axis::Y => Axis::Z,
        Axis::Z => Axis::X,
    }
}

/// `AxisCycle.BACKWARD.cycle(axis)`：X 转到 Z，Y 转到 X，Z 转到 Y。
fn backward(axis: Axis) -> Axis {
    match axis {
        Axis::X => Axis::Z,
        Axis::Y => Axis::X,
        Axis::Z => Axis::Y,
    }
}

/// `Direction.Axis.choose(x, y, z)`。
fn pick(axis: Axis, values: (i32, i32, i32)) -> i32 {
    match axis {
        Axis::X => values.0,
        Axis::Y => values.1,
        Axis::Z => values.2,
    }
}

/// 官方 `Entity.getOnPos(offset)`：有撑着的方块时用它的 X/Z（偏移不超过 `1e-5` 时就是它），
/// 篱笆（偏移不超过 0.5 时）、墙、栅栏门算自己的位置；没有时取脚下 `offset` 格。
/// 玩家没有存 `mainSupportingBlockPos`，命令谓词按同一条规则现算。
///
/// Vanilla `Entity.getOnPos(offset)`: with a supporting block use its X/Z (the block
/// itself for offsets up to `1e-5`); fences (offsets up to 0.5), walls and fence gates
/// count as their own position; otherwise the cell `offset` below the feet. Players do
/// not store `mainSupportingBlockPos`, so command predicates compute it with this rule.
pub fn on_pos(
    position: Vec3,
    supporting: Option<BlockPos>,
    offset: f32,
    block_at: impl FnOnce(BlockPos) -> BlockState,
) -> BlockPos {
    if let Some(main) = supporting {
        if java_not_gt(offset, 1.0e-5_f32) {
            return main;
        }
        let below = block_at(main);
        let drops_down = (java_not_le(offset, 0.5_f32) || !below.is_tagged(block_tags::FENCES))
            && !below.is_tagged(block_tags::WALLS)
            && !below.is_a(BlockAncestor::FenceGateBlock);
        return if drops_down {
            BlockPos::new(main.x, mth::floor(position.y - f64::from(offset)), main.z)
        } else {
            main
        };
    }
    BlockPos::new(
        mth::floor(position.x),
        mth::floor(position.y - f64::from(offset)),
        mth::floor(position.z),
    )
}

impl Entity {
    /// `makeBoundingBox(position)`：实体在某个位置的碰撞盒。
    pub fn make_bounding_box_at(&self, position: Vec3) -> Aabb {
        if let Some(super::BoxOverride::Shulker(direction, peek)) = self.box_override {
            return super::mob::shulker::progress_aabb(1.0, direction, peek, position);
        }
        let (width, height) = self.dimensions;
        let half = f64::from(width / 2.0);
        let height = f64::from(height);
        Aabb::new(
            position.x - half,
            position.y,
            position.z - half,
            position.x + half,
            position.y + height,
            position.z + half,
        )
    }

    /// `CollisionContext.of(entity)`。
    pub(crate) fn collision_context(&self) -> CollisionContext {
        CollisionContext::Entity(EntityContext {
            fall_distance: self.fall_distance,
            bottom: self.position.y,
            falling_block: self.kind.is_falling_block(),
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        })
    }

    /// 生物的 `CollisionContext.of(entity)`：生物在 tick 里是拆出来的，
    /// 要单独带上能不能在细雪上走、能不能站在岩浆上。
    ///
    /// `CollisionContext.of(entity)` for a mob. The mob is detached while it
    /// ticks, so whether it walks on powder snow is passed in separately.
    pub(crate) fn mob_collision_context(&self, mob: &super::mob::Mob) -> CollisionContext {
        match self.collision_context() {
            CollisionContext::Entity(mut context) => {
                context.powder_snow_walkable = mob.walks_on_powder_snow();
                context.stands_on_lava = mob.mob_type == super::mob::MobType::Strider;
                CollisionContext::Entity(context)
            }
            other => other,
        }
    }

    /// `applyGravity`：每 tick 往速度里加一份重力。这两个实体都没有 `noGravity`。
    pub(crate) fn apply_gravity(&mut self) {
        self.delta = self.delta.add(Vec3::new(0.0, -GRAVITY, 0.0));
    }

    /// `setRequiresPrecisePosition`。
    pub(crate) fn set_requires_precise_position(&mut self, requires: bool) {
        self.requires_precise_position = requires;
    }

    /// `Entity.move`：先按轴解算碰撞，再落地判定、摔落伤害、反弹，最后按方块速度系数收尾。
    pub(crate) fn move_entity(&mut self, ctx: &mut dyn EntityCtx, movement: Vec3) -> Option<Moved> {
        // 船和潜影贝是硬碰撞体，掉落物、经验球、浮漂、烟花这些会落在上面或被挡住。船自己的
        // `canCollideWith` 是 `canVehicleCollide`，还会被可推动的实体挡住。
        // Boats and shulkers are hard colliders: items, orbs, hooks, fireworks and the like
        // land on them or stop against them. A boat's own `canCollideWith` is
        // `canVehicleCollide`, so pushable entities stop it as well.
        let colliders = if matches!(self.kind, EntityKind::Boat(_)) {
            super::mob::shulker::boat_movement_colliders(self, ctx, movement)
        } else {
            super::mob::shulker::movement_colliders(
                ctx,
                self.id,
                self.vehicle,
                false,
                self.bounding_box(),
                movement,
            )
        };
        self.move_entity_with_colliders(ctx, movement, &colliders)
    }

    /// [`Self::move_entity`]，碰撞体由调用方收好。返回值见 [`Moved`]。
    ///
    /// [`Self::move_entity`] with the colliders gathered by the caller; see [`Moved`].
    pub(super) fn move_entity_with_colliders(
        &mut self,
        ctx: &mut dyn EntityCtx,
        movement: Vec3,
        colliders: &[Aabb],
    ) -> Option<Moved> {
        self.move_nonliving(ctx, movement, colliders, false)
    }

    fn move_nonliving(
        &mut self,
        ctx: &mut dyn EntityCtx,
        movement: Vec3,
        colliders: &[Aabb],
        client_controls: bool,
    ) -> Option<Moved> {
        let world = ctx.blocks();
        let mut delta = movement;
        if self.stuck_speed_multiplier.length_sqr() > 1.0e-7 {
            delta = delta.multiply(
                self.stuck_speed_multiplier.x,
                self.stuck_speed_multiplier.y,
                self.stuck_speed_multiplier.z,
            );
            self.stuck_speed_multiplier = Vec3::default();
            self.delta = Vec3::default();
        }
        // `maybeBackOffFromEdge` 只有生物会改位移，这两个实体原样返回。
        let movement = self.collide(world, delta, colliders);
        let movement_length = movement.length_sqr();
        if movement_length > 1.0e-7 || delta.length_sqr() - movement_length < 1.0e-7 {
            if self.fall_distance != 0.0 && movement_length >= 1.0 {
                let check_distance = movement.length().min(8.0);
                let check_to = self
                    .position
                    .add(movement.normalize().scale(check_distance));
                if world.clip_fall_damage_resetting(self.position, check_to) {
                    self.reset_fall_distance();
                }
            }
            let from = self.position;
            let to = from.add(movement);
            self.movement_this_tick.push(Movement {
                from,
                to,
                original: Some(delta),
            });
            self.position = to;
        }
        let x_collision = !nearly_equal(delta.x, movement.x);
        let z_collision = !nearly_equal(delta.z, movement.z);
        self.horizontal_collision = x_collision || z_collision;
        let moved_vertically = delta.y.abs() > 0.0;
        if !client_controls || moved_vertically {
            self.vertical_collision = delta.y != movement.y;
            self.vertical_collision_below = self.vertical_collision && delta.y < 0.0;
            let on_ground = self.vertical_collision_below;
            let horizontal_collision = self.horizontal_collision;
            self.set_on_ground_with_movement(world, on_ground, horizontal_collision, movement);
        }
        // `minorHorizontalCollision` 只影响脚步声，不在范围里。
        let effect_pos = self.on_pos(world, 0.2);
        let effect_state = world.block_state(effect_pos);
        if !client_controls {
            self.check_fall_damage(ctx, movement.y, effect_state);
        }
        if self.removed {
            return None;
        }
        if !client_controls
            && (moved_vertically && self.vertical_collision || self.horizontal_collision)
        {
            self.restitute_movement_after_collisions(
                ctx,
                effect_state,
                x_collision,
                z_collision,
                movement,
            );
        }
        let moved = Moved {
            movement,
            legacy_pos: effect_pos,
            legacy_state: effect_state,
        };
        // `applyMovementEmissionAndPlaySound`：船和矿车是 `EVENTS`，烟花是 `ALL`，这里的其余种类
        // 是 `NONE`。活塞、潜影盒、潜影贝推的载具也走这里；矿车自己一刻里的移动在
        // `minecart::move_minecart` 里发（那时 `kind` 暂时换掉了）。
        // `applyMovementEmissionAndPlaySound`: boats and minecarts are `EVENTS`, fireworks `ALL`,
        // and the other kinds reaching this are `NONE`. Vehicles pushed by pistons, shulker boxes
        // or shulkers come through here too; the cart's own tick emits in
        // `minecart::move_minecart`, where `kind` is swapped out.
        match self.kind {
            EntityKind::Boat(_) => super::boat::emit_movement(self, ctx, &moved),
            EntityKind::Minecart(_) => super::minecart::emit_movement_in_kind(self, ctx, &moved),
            EntityKind::FireworkRocket(_) => {
                super::firework_rocket::emit_movement(self, ctx, &moved);
            }
            _ => {}
        }
        let factor = f64::from(self.block_speed_factor(ctx.blocks()));
        self.delta = self.delta.multiply(factor, 1.0, factor);
        Some(moved)
    }

    /// `Entity.applyMovementEmissionAndPlaySound` 只发事件（`MovementEmission.EVENTS`）的
    /// 那部分，见 [`Self::movement_emission`]。返回要发的事件和 `GameEvent.Context` 里的方块状态。
    ///
    /// The event-only part (`MovementEmission.EVENTS`) of
    /// `Entity.applyMovementEmissionAndPlaySound`; see [`Self::movement_emission`]. Returns the
    /// event and the context block state.
    pub(crate) fn movement_events(
        &self,
        view: &dyn BlockView,
        step: (&mut f32, &mut f32),
        on_rails: bool,
        moved: &Moved,
    ) -> Option<(crate::game_event::GameEvent, Option<BlockState>)> {
        self.movement_emission(view, step, on_rails, moved).event
    }

    /// `Entity.applyMovementEmissionAndPlaySound`（非生物）：按位移累加 `moveDist`，跨过
    /// `nextStep` 时看 `vibrationAndSoundEffectsFromBlock` 走 `STEP` 还是 `SWIM`。
    /// `isCrouching()` / `isSwimming()` 对非生物恒为假。`processFlappingMovement` 只有会扑翅膀的
    /// 生物才有动作，这里不管。
    ///
    /// `Entity.applyMovementEmissionAndPlaySound` for non-living entities: accumulate `moveDist`
    /// along the movement and, past `nextStep`, let `vibrationAndSoundEffectsFromBlock` pick
    /// `STEP` or `SWIM`. `isCrouching()` / `isSwimming()` are always false here, and
    /// `processFlappingMovement` only acts for flapping mobs.
    pub(crate) fn movement_emission(
        &self,
        view: &dyn BlockView,
        step: (&mut f32, &mut f32),
        on_rails: bool,
        moved: &Moved,
    ) -> MovementEmission {
        use crate::game_event::GameEvent;
        let none = MovementEmission {
            event: None,
            legacy_step: false,
            swam: false,
        };
        let (move_dist, next_step) = step;
        let on_pos = self.on_pos(view, 1.0e-5);
        let on_state = view.block_state(on_pos);
        let climbable = |state: BlockState| {
            state.is_tagged(block_tags::CLIMBABLE) || state.is(blocks::POWDER_SNOW)
        };
        let movement = moved.movement;
        let distance = if climbable(on_state) {
            movement.length()
        } else {
            (movement.x * movement.x + movement.z * movement.z).sqrt()
        };
        *move_dist += (distance * f64::from(0.6_f32)) as f32;
        if *move_dist <= *next_step || on_state.is_air() {
            return none;
        }
        // `vibrationAndSoundEffectsFromBlock`：先看 `getOnPosLegacy()` 那格，只有和
        // `getOnPos()` 是同一格时它才发事件；不同格时由 `getOnPos()` 那格发。
        // `vibrationAndSoundEffectsFromBlock`: the `getOnPosLegacy()` cell is checked first and
        // only posts the event when it is the `getOnPos()` cell; otherwise that cell posts it.
        let steps =
            |state: BlockState| !state.is_air() && (self.on_ground || climbable(state) || on_rails);
        let legacy = steps(moved.legacy_state);
        let (stepped, event) = if on_pos == moved.legacy_pos {
            (legacy, legacy.then_some(moved.legacy_state))
        } else {
            let support = steps(on_state);
            (legacy || support, support.then_some(on_state))
        };
        let next = (*move_dist as i32).wrapping_add(1) as f32;
        if stepped {
            *next_step = next;
            MovementEmission {
                event: event.map(|state| (GameEvent::Step, Some(state))),
                legacy_step: legacy,
                swam: false,
            }
        } else if self.in_water {
            *next_step = next;
            MovementEmission {
                event: Some((GameEvent::Swim, None)),
                legacy_step: false,
                swam: true,
            }
        } else {
            none
        }
    }

    /// 发 [`Self::movement_events`] 选出的事件，来源是自己、位置是 `position()`。
    ///
    /// Post the event [`Self::movement_events`] picked, from this entity at `position()`.
    pub(crate) fn emit_movement_event(
        &mut self,
        ctx: &mut dyn EntityCtx,
        event: Option<(crate::game_event::GameEvent, Option<BlockState>)>,
    ) {
        let Some((event, affected_state)) = event else {
            return;
        };
        let position = self.position;
        let source = self.id;
        ctx.emit(
            Command::GameEvent {
                event,
                position,
                context: crate::game_event::dispatch::EventContext {
                    source_entity: Some(source),
                    affected_state,
                    ..Default::default()
                },
            },
            self,
        );
    }

    /// 撤销最近一次被校验拉回的移动记录。 / Removes the last rejected movement recording.
    pub fn remove_latest_movement_recording(&mut self) {
        self.movement_this_tick.pop();
    }

    /// 客户端载具先移动并发声。摔落判定等移动校验通过后再做。
    /// Sweeps a client-driven vehicle and emits movement before packet validation.
    pub fn move_client_vehicle(
        &mut self,
        ctx: &mut dyn EntityCtx,
        movement: Vec3,
        colliders: &[Aabb],
    ) {
        if self
            .with_mob(|me, mob| {
                super::mob::motion::move_living_with(me, mob, ctx, movement, Some(colliders))
            })
            .is_none()
        {
            self.move_nonliving(ctx, movement, colliders, true);
        }
    }

    /// `doCheckFallDamage` 使用包里被接受的落点、位移和着地标志。
    /// Checks a vehicle fall at the accepted packet position with the reported ground flag.
    pub fn check_client_vehicle_fall(
        &mut self,
        ctx: &mut dyn EntityCtx,
        delta: Vec3,
        grounded: bool,
    ) {
        self.set_on_ground_with_movement(ctx.blocks(), grounded, self.horizontal_collision, delta);
        let pos = self.on_pos(ctx.blocks(), 0.2);
        let state = ctx.blocks().block_state(pos);
        if self
            .with_mob(|me, mob| {
                super::mob::motion::check_fall_damage(me, mob, ctx, delta.y, state, pos)
            })
            .is_none()
            && let super::EntityKind::Boat(boat) = &mut self.kind
        {
            boat.last_yd = self.delta.y;
            if self.vehicle.is_none() {
                if grounded {
                    self.reset_fall_distance();
                } else if delta.y < 0.0
                    && !ctx
                        .blocks()
                        .fluid_state(self.block_position().below())
                        .is_tagged(mc_bamboo_data::tags::fluid_tags::WATER)
                {
                    self.fall_distance -= f64::from(delta.y as f32);
                }
            }
        }
    }

    /// `Entity.collide`：把位移按轴拆开，撞到方块就停在方块前面。
    ///
    /// 这两个实体的 `maxUpStep` 是 0，所以不上台阶。玩家走 [`sweep_movement`]。
    ///
    /// `Entity.collide`. These entities have `maxUpStep` 0, so they do not step up.
    /// Players use [`sweep_movement`].
    fn collide(&self, world: &dyn BlockView, movement: Vec3, colliders: &[Aabb]) -> Vec3 {
        let context = self.collision_context();
        sweep_movement_with_colliders(
            movement,
            self.bounding_box(),
            0.0,
            self.on_ground,
            |bounds, out| world.append_block_colliders(bounds, context, out),
            (&world.world_border(), colliders),
        )
    }

    /// `setOnGroundWithMovement`。
    fn set_on_ground_with_movement(
        &mut self,
        world: &dyn BlockView,
        on_ground: bool,
        horizontal_collision: bool,
        movement: Vec3,
    ) {
        self.on_ground = on_ground;
        self.horizontal_collision = horizontal_collision;
        self.check_supporting_block(world, on_ground, Some(movement));
    }

    /// `Entity.checkSupportingBlock`：脚下这一小片里哪个方块撑着实体。
    ///
    /// 站着不动时用整块实体盒子，被推着走时把这片区域往回挪，看挪之前的位置。
    pub(crate) fn check_supporting_block(
        &mut self,
        world: &dyn BlockView,
        on_ground: bool,
        movement: Option<Vec3>,
    ) {
        if on_ground {
            let bounds = self.bounding_box();
            let test_area = super::landing::support_slice(bounds);
            let context = self.collision_context();
            let mut supporting = world.find_supporting_block(self.position, test_area, context);
            if supporting.is_some() || self.on_ground_no_blocks {
                self.main_supporting_block = supporting;
            } else if let Some(movement) = movement {
                let moved = test_area.moved(-movement.x, 0.0, -movement.z);
                supporting = world.find_supporting_block(self.position, moved, context);
                self.main_supporting_block = supporting;
            }
            self.on_ground_no_blocks = supporting.is_none();
        } else {
            self.on_ground_no_blocks = false;
            self.main_supporting_block = None;
        }
    }

    /// `getOnPos(offset)`：脚下往下找 `offset` 格落在哪一块。
    ///
    /// 有撑着的方块时优先用它；篱笆、墙、栅栏门在低的偏移下也算自己的位置。
    pub(crate) fn on_pos(&self, world: &dyn BlockView, offset: f32) -> BlockPos {
        on_pos(self.position, self.main_supporting_block, offset, |pos| {
            world.block_state(pos)
        })
    }

    /// `getBlockSpeedFactor`：当前方块的速度系数，是 1 时看脚下那一格。
    pub(crate) fn block_speed_factor(&self, world: &dyn BlockView) -> f32 {
        let state = world.block_state(self.block_position());
        let here = state.block().speed_factor;
        if !state.is(blocks::WATER) && !state.is(blocks::BUBBLE_COLUMN) && here == 1.0 {
            world
                .block_state(self.on_pos(world, 0.500001))
                .block()
                .speed_factor
        } else {
            here
        }
    }

    /// `Entity.checkFallDamage` 和船专用的 `AbstractBoat.checkFallDamage`。
    fn check_fall_damage(&mut self, ctx: &mut dyn EntityCtx, ya: f64, state: BlockState) {
        if matches!(self.kind, EntityKind::Boat(_)) {
            if self.vehicle.is_some() {
                return;
            }
            if self.on_ground {
                self.reset_fall_distance();
            } else if ya < 0.0
                && !ctx
                    .blocks()
                    .fluid_state(self.block_position().below())
                    .is_tagged(fluid_tags::WATER)
            {
                self.fall_distance -= f64::from(ya as f32);
            }
            return;
        }
        if !self.is_in_water() && ya < 0.0 {
            self.fall_distance -= f64::from(ya as f32);
        }
        if !self.on_ground {
            return;
        }
        if self.fall_distance > 0.0 {
            if state.is(blocks::FARMLAND) {
                // 随机判定在 `instanceof LivingEntity` 前面。
                // The random draw precedes the `instanceof LivingEntity` test.
                ctx.blocks().level_random_float();
            } else if state.is(blocks::HONEY_BLOCK) {
                use mc_bamboo_data::sounds;
                let source = match self.kind {
                    EntityKind::Item(_) | EntityKind::ExperienceOrb(_) => sounds::AMBIENT,
                    _ => sounds::NEUTRAL,
                };
                ctx.emit(Command::LandOnHoney { source }, self);
            }
            if let Some((distance, _, _)) = landing::fall_damage(state, self.fall_distance, false) {
                self.cause_fall_damage(ctx, distance);
            }
            landing::hit_ground(self, ctx, state);
        }
        self.reset_fall_distance();
    }

    /// `resetFallDistance`。
    pub(crate) fn reset_fall_distance(&mut self) {
        self.fall_distance = 0.0;
    }

    /// `restituteMovementAfterCollisions`：撞上弹力方块时反弹。
    ///
    /// `isSuppressingBounce()` 和 `getEntityBounciness()` 对这两个实体恒为 false 和 0，
    /// 只有脚下方块的 `getBounceRestitution()` 会起作用。
    fn restitute_movement_after_collisions(
        &mut self,
        ctx: &mut dyn EntityCtx,
        effect_state: BlockState,
        x_collision: bool,
        z_collision: bool,
        movement: Vec3,
    ) {
        let mut restitution = 0.0_f64;
        let current = self.delta;
        let mut after = current;
        if x_collision {
            after = with_axis(after, Axis::X, -current.x * restitution);
        }
        if z_collision {
            after = with_axis(after, Axis::Z, -current.z * restitution);
        }
        if self.vertical_collision {
            if self.vertical_collision_below {
                restitution = if java_not_le(-current.y, GRAVITY)
                    && !effect_state.is_tagged(block_tags::SUPPRESSES_BOUNCE)
                {
                    // `getBlockBounciness`：非生物只拿方块的八成。
                    let bounciness = effect_state.block().bounce_restitution * 0.8_f32;
                    restitution.max(f64::from(bounciness))
                } else {
                    0.0
                };
            }
            let (gravity_compensation, effective_drag) = if restitution > 0.0 {
                let portion = movement.y / current.y;
                (portion * GRAVITY, mth::lerp(portion, 1.0, air_drag()))
            } else {
                (0.0, 1.0)
            };
            after = with_axis(
                after,
                Axis::Y,
                (gravity_compensation - current.y) * effective_drag * restitution,
            );
        }
        if restitution > 0.0 {
            let plays_shelf_sound = !matches!(self.kind, EntityKind::Item(_) | EntityKind::Tnt(_));
            landing::bounce(self, ctx, effect_state, plays_shelf_sound);
        }
        self.delta = after;
    }

    /// `makeStuckInBlock`：蜘蛛网和细雪把接下来这个 tick 的位移压扁。
    fn make_stuck_in_block(&mut self, multiplier: Vec3) {
        self.reset_fall_distance();
        self.stuck_speed_multiplier = multiplier;
    }

    /// `applyEffectsFromBlocks()`：把这一 tick 的移动整理成段，再看穿过了哪些方块。
    ///
    /// 碰到的压力板和绊线要写世界，交回给调用方紧接着发出去，见 [`InsideTriggers`]。
    pub(crate) fn apply_effects_from_blocks(&mut self, world: &dyn BlockView) -> InsideTriggers {
        if self.removed {
            return InsideTriggers::default();
        }
        self.final_movements.clear();
        self.final_movements.append(&mut self.movement_this_tick);
        if self.final_movements.is_empty() {
            self.final_movements.push(Movement {
                from: self.old_position,
                to: self.position,
                original: None,
            });
        } else if let Some(last) = self.final_movements.last() {
            // 官方写的是 `9.9999994E-11F`，那个 float 变成 double 之后才是这个数。
            if last.to.distance_to_sqr(self.position) > f64::from(9.9999994e-11_f32) {
                let from = last.to;
                let to = self.position;
                self.final_movements.push(Movement {
                    from,
                    to,
                    original: None,
                });
            }
        }
        // `Entity.applyEffectsFromBlocks`：`onGround` 时以 `getOnPosLegacy`（offset 0.2）
        // 调 `Block.stepOn`。非生物实体里只需要处理未激活的幽匿 / 校频幽匿感测体和幽匿尖啸体。
        let step_on = self.step_on_underfoot(world);
        let movements = std::mem::take(&mut self.final_movements);
        let mut triggers = self.check_inside_blocks(world, &movements);
        triggers.step_on = step_on;
        self.final_movements = movements;
        triggers
    }

    /// 脚下（`getOnPosLegacy`）那一格是未激活的幽匿 / 校频幽匿感测体，或者幽匿尖啸体。
    ///
    /// The `getOnPosLegacy` cell when it holds an inactive sculk or calibrated sculk sensor,
    /// or a sculk shrieker.
    fn step_on_underfoot(&self, world: &dyn BlockView) -> Option<(BlockPos, BlockState)> {
        if !self.on_ground {
            return None;
        }
        let pos = self.on_pos(world, 0.2);
        let state = world.block_state(pos);
        let sensor = (state.is(blocks::SCULK_SENSOR) || state.is(blocks::CALIBRATED_SCULK_SENSOR))
            && state.get(crate::state::SCULK_SENSOR_PHASE)
                == crate::state::SculkSensorPhase::Inactive;
        (sensor || state.is(blocks::SCULK_SHRIEKER)).then_some((pos, state))
    }

    /// 旧矿车每次走格只访问当前位置，并耗掉本次移动记录。
    /// Old minecarts consume the movement log and visit only the current position.
    pub(super) fn stationary_cart_effects(&mut self, ctx: &mut dyn EntityCtx) -> bool {
        self.movement_this_tick.clear();
        let mut triggers = self.apply_effects_along(ctx.blocks(), self.position);
        triggers.step_on = self.step_on_underfoot(ctx.blocks());
        triggers.emit_contact(self, ctx)
    }

    /// 弹射物逐段调用 `applyEffectsFromBlocks(from, to)`，不重走已处理的位移。
    ///
    /// Apply projectile block effects for just this segment, without replaying earlier movement.
    pub(crate) fn apply_effects_along(
        &mut self,
        world: &dyn BlockView,
        from: Vec3,
    ) -> InsideTriggers {
        self.check_inside_blocks(
            world,
            &[Movement {
                from,
                to: self.position,
                original: None,
            }],
        )
    }

    /// `checkInsideBlocks`：按轴把每段移动拆开，逐个方块看实体有没有穿过去。
    fn check_inside_blocks(
        &mut self,
        world: &dyn BlockView,
        movements: &[Movement],
    ) -> InsideTriggers {
        let mut triggers = InsideTriggers::default();
        if world.debug_intersections() {
            triggers.debug = Some(Vec::new());
        }
        if self.removed {
            return triggers;
        }
        let mut visited: Vec<BlockPos> = Vec::new();
        for movement in movements {
            let mut pos = movement.from;
            let delta = movement.to.subtract(movement.from);
            let mut max_iterations = 16;
            match movement.original {
                Some(original) if delta.length_sqr() > 0.0 => {
                    for axis in Direction::axis_step_order(original) {
                        let axis_move = axis_component(delta, axis);
                        if axis_move != 0.0 {
                            let to = offset_along(pos, axis, axis_move);
                            max_iterations -= self.check_inside_between(
                                world,
                                pos,
                                to,
                                (&mut visited, &mut triggers),
                                max_iterations,
                            );
                            pos = to;
                        }
                    }
                }
                _ => {
                    max_iterations -= self.check_inside_between(
                        world,
                        movement.from,
                        movement.to,
                        (&mut visited, &mut triggers),
                        16,
                    );
                }
            }
            if max_iterations <= 0 {
                self.check_inside_between(
                    world,
                    movement.to,
                    movement.to,
                    (&mut visited, &mut triggers),
                    1,
                );
            }
        }
        triggers
    }

    /// `checkInsideBlocks(from, to, ...)`：一段直线移动，返回访问道的最后一个迭代号。
    fn check_inside_between(
        &mut self,
        world: &dyn BlockView,
        from: Vec3,
        to: Vec3,
        (visited, triggers): (&mut Vec<BlockPos>, &mut InsideTriggers),
        max_iterations: i32,
    ) -> i32 {
        let deflated = self
            .make_bounding_box_at(to)
            .deflate(1.0e-5, 1.0e-5, 1.0e-5);
        // `isPrecise` = 这一段长过一格，或格子和终点的盒子相交。
        // `isPrecise` = a move longer than a block, or a cell touching the box at the end.
        let long_move =
            from.distance_to_sqr(to) > 0.999_990_000_000_252_6 * 0.999_990_000_000_252_6;
        let boat = matches!(self.kind, EntityKind::Boat(_));
        let fire_contact = has_fire_contact(&self.kind);
        let mut iterations = 0;
        let mut visit = |pos: BlockPos, iteration: i32| -> bool {
            if self.removed || iteration >= max_iterations {
                return false;
            }
            iterations = iteration;
            let state = world.block_state(pos);
            if state.is_air() {
                if let Some(events) = &mut triggers.debug {
                    events.push(crate::game_event::registry::DebugEvent::intersection(
                        pos, false, false,
                    ));
                }
                return true;
            }
            let inside_boxes = shape::entity_inside_boxes(state, pos, self.entity_context());
            let inside_block = shape::is_unit_cube(&inside_boxes)
                || self.collided_with_shape_moving_from(from, to, &world_boxes(&inside_boxes, pos));
            // `collidedWithFluid`：只算岩浆（`LavaFluid.entityInside` 的 `lavaHurt`）；
            // 岩浆格的进入形状是整格，所以去重和方块那一半共用。
            // `collidedWithFluid`, for lava only (`LavaFluid.entityInside`'s `lavaHurt`); a lava
            // cell's inside shape is the full block, so dedup is shared with the block half.
            if let Some(events) = &mut triggers.debug {
                let fluid = !state.fluid().is_empty()
                    && super::item::fluid_box(world, pos, state.fluid()).is_some_and(|bounds| {
                        self.collided_with_shape_moving_from(from, to, &[bounds])
                    });
                events.push(crate::game_event::registry::DebugEvent::intersection(
                    pos,
                    inside_block,
                    fluid,
                ));
            }
            let first_visit = inside_block && !visited.contains(&pos);
            if first_visit
                && fire_contact
                && state.fluid().is_lava()
                && super::item::fluid_box(world, pos, state.fluid())
                    .is_some_and(|bounds| self.collided_with_shape_moving_from(from, to, &[bounds]))
            {
                triggers.contact_kind = ContactKind::FireDamage;
                triggers.contact.advance_step(iteration);
                triggers.contact.apply(InsideEffect::ClearFreeze);
                triggers.contact.apply(InsideEffect::LavaIgnite);
                triggers.contact.run_after(
                    InsideEffect::LavaIgnite,
                    Contact::Hurt(super::mob::DamageKind::Lava, 4),
                );
            }
            if first_visit {
                visited.push(pos);
                if fire_contact {
                    if state.is_a(BlockAncestor::BaseFireBlock) {
                        triggers.contact_kind = ContactKind::FireDamage;
                        triggers.contact.advance_step(iteration);
                        triggers.contact.apply(InsideEffect::ClearFreeze);
                        triggers.contact.apply(InsideEffect::FireIgnite);
                        triggers.contact.run_after(
                            InsideEffect::FireIgnite,
                            Contact::Hurt(
                                super::mob::DamageKind::InFire,
                                if state.is(blocks::SOUL_FIRE) { 2 } else { 1 },
                            ),
                        );
                    } else if state.is(blocks::POWDER_SNOW) {
                        triggers.contact.advance_step(iteration);
                        triggers
                            .contact
                            .run_before(InsideEffect::Extinguish, Contact::Snow(pos));
                        triggers.contact.apply(InsideEffect::Extinguish);
                    } else if state.is_a(BlockAncestor::LayeredCauldronBlock) {
                        triggers.contact.advance_step(iteration);
                        triggers
                            .contact
                            .run_before(InsideEffect::Extinguish, Contact::Cauldron(pos, state));
                        triggers.contact.apply(InsideEffect::Extinguish);
                    }
                    if state.fluid().is_water() {
                        triggers.contact.advance_step(iteration);
                        // 同一步里水可能先被访问、火后被访问。等到灭火时再查水面高度。
                        // A water cell may precede fire within the step. Check its surface at extinguish time.
                        triggers
                            .contact
                            .run_after(InsideEffect::Extinguish, Contact::Water(pos, from, to));
                    }
                }
                if state.is(blocks::POWDER_SNOW) && !matches!(self.kind, EntityKind::Mob(_)) {
                    if triggers.contact_kind == ContactKind::None {
                        triggers.contact_kind = ContactKind::Freeze;
                    }
                    triggers.contact.advance_step(iteration);
                    triggers.contact.apply(InsideEffect::Freeze);
                    let mut known = self.delta;
                    if boat
                        && let Some(&rider) = self.passengers.first()
                        && rider < super::FIRST_ENTITY_ID
                        && let Some(player) = world.player_by_uid(rider)
                    {
                        known = player.combat.known_movement;
                    }
                    if matches!(self.kind, EntityKind::Minecart(_))
                        && (known.x.is_nan() || known.y.is_nan() || known.z.is_nan())
                    {
                        known = Vec3::default();
                    }
                    if let Some(flake) = super::powder_snow::snowflake(
                        known,
                        (self.position.x, self.position.z),
                        pos,
                        || world.level_random_boolean(),
                        || world.level_random_float(),
                    ) {
                        triggers.snowflakes.push(flake);
                    }
                }
                if self.block_inside(state, pos) {
                    triggers.honey_slides += 1;
                }
                // 先记下来：矿车走到这里时 `kind` 被临时换走了，放回之后再 `setAsInsidePortal`。
                // `EndPortalBlock.entityInside` 的片尾那一支只给玩家，别的实体一律计时。
                // Noted for later: a minecart's `kind` is swapped out here and
                // `setAsInsidePortal` runs once it is back.
                if let Some(kind) = PortalKind::of(state) {
                    triggers.portals.push((pos, kind));
                }
                if entity_inside::writes_world(state)
                    || (state.is(blocks::FROGSPAWN) && self.kind.is_falling_block())
                    || (state.is(blocks::LILY_PAD) && boat)
                {
                    triggers.cells.push((pos, state));
                }
                if state.is(blocks::CACTUS)
                    && matches!(
                        self.kind,
                        EntityKind::Item(_) | EntityKind::ExperienceOrb(_)
                    )
                {
                    triggers.cactus_hits += 1;
                }
                // `BubbleColumnBlock.entityInside` 只在 `isPrecise` 时起作用。船的覆写要用船
                // 自己的状态，记下来交给船；别的实体当场改速度，粒子和世界随机数交给调用方。
                // `BubbleColumnBlock.entityInside` acts only when `isPrecise`. Boats get the
                // cells back for their own override; other entities change speed here and
                // leave the particles and level-random draws to the caller.
                if state.is(blocks::BUBBLE_COLUMN)
                    && (long_move || deflated.intersects(block_box(pos)))
                {
                    let down = state.get(crate::state::DRAG);
                    if boat {
                        triggers.bubble_columns.push((pos, down));
                    } else if self.bubble_column_inside(world, pos, down) {
                        triggers.bubble_particles.push(pos);
                    }
                }
            }
            // `LayeredCauldronBlock.entityInside`：`runBefore(EXTINGUISH, 着火且 mayInteract 时
            // 锅降一层)`，再 `EXTINGUISH`（`clearFire`）。任何实体都这样，不只是箭和蛋；没着火时
            // 两步都不改什么，先看着火刻数，不着火的实体不多查方块。`isOnFire()` 的防火那一半和
            // `mayInteract` 在调用方看（矿车走格子时 `kind` 被临时换走了）。降锅要写世界，交给调用方。
            // `LayeredCauldronBlock.entityInside`: `runBefore(EXTINGUISH, lower the cauldron
            // while burning and allowed)`, then `EXTINGUISH` (`clearFire`). Every entity does
            // this, not only arrows and eggs; without fire neither step changes anything, so the
            // fire ticks come first and entities not burning read nothing more. The fire-immune
            // half of `isOnFire()` and `mayInteract` are checked by the caller (a minecart's
            // `kind` is swapped out during the walk). Lowering writes the world, so the caller
            // does it.
            if !fire_contact
                && self.remaining_fire_ticks > 0
                && inside_block
                && first_visit
                && state.is_a(BlockAncestor::LayeredCauldronBlock)
            {
                triggers.cauldron_fires.push((pos, state));
                self.remaining_fire_ticks = 0;
            }
            true
        };
        for_each_block_intersected_between(from, to, deflated, &mut visit);
        iterations
    }

    /// `collidedWithFluid` 落在水上：这一段移动扫过这格水的流体形状，`WaterFluid.entityInside`
    /// 就排一次 `EXTINGUISH`。
    ///
    /// `collidedWithFluid` for water: when this move sweeps through the cell's water shape,
    /// `WaterFluid.entityInside` queues one `EXTINGUISH`.
    fn touches_water(&self, world: &dyn BlockView, pos: BlockPos, from: Vec3, to: Vec3) -> bool {
        let fluid = world.fluid_state(pos);
        if !fluid.is_tagged(fluid_tags::WATER) {
            return false;
        }
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let height = f64::from(world.fluid_height(fluid, pos));
        let fluid_box = Aabb::new(x, y, z, x + 1.0, y + height, z + 1.0);
        self.collided_with_shape_moving_from(from, to, &[fluid_box])
    }

    /// `entityInside` 里只改实体自己的部分：蜘蛛网和细雪的减速，贴着蜂蜜块侧面的滑落
    /// （`doSlideMovement`）。压力板和绊线另外交回去。返回这一格有没有让实体滑下来，
    /// `maybeDoSlideEffects` 由 [`InsideTriggers::emit`] 接着做。
    ///
    /// The parts of `entityInside` that only touch the entity: cobweb and powder snow slowdown
    /// and the slide down the side of a honey block (`doSlideMovement`). Pressure plates and
    /// tripwires go back separately. Returns whether this cell made the entity slide;
    /// [`InsideTriggers::emit`] does `maybeDoSlideEffects` afterwards.
    pub(super) fn block_inside(&mut self, state: BlockState, pos: BlockPos) -> bool {
        if let Some(multiplier) = stuck_multiplier(state) {
            self.make_stuck_in_block(multiplier);
        } else if state.is(blocks::HONEY_BLOCK)
            && super::honey_slide::is_sliding_down(
                pos,
                self.on_ground,
                self.position,
                self.delta.y,
                self.dimensions.0,
            )
        {
            self.delta = super::honey_slide::slide_delta(self.delta);
            self.reset_fall_distance();
            return true;
        }
        false
    }

    /// `canUsePortal(false)` 通过后才让传送门登记计时。
    ///
    /// Apply the portal contact only if `canUsePortal(false)` passes.
    fn enter_portal(
        &mut self,
        pos: BlockPos,
        kind: PortalKind,
        enter_gateway: impl FnOnce(crate::portal_travel::DelayKind) -> bool,
    ) {
        if !self.kind.portal_ignores_riding() && (self.vehicle.is_some() || self.removed) {
            return;
        }
        let Some(delay) = self.kind.portal_delay() else {
            return;
        };
        let delay = if self.kind.is_falling_block() {
            super::mob::living::portal_delay(self)
        } else {
            delay
        };
        if kind != PortalKind::EndGateway || enter_gateway(delay) {
            PortalState::run(
                &mut self.portal_cooldown,
                &mut self.portal_process,
                |state| {
                    state.set_inside_portal(kind, pos, delay);
                },
            );
        }
    }

    /// `CollisionContext.of(entity)`，给 `checkInsideBlocks` 用。
    fn entity_context(&self) -> EntityContext {
        EntityContext {
            fall_distance: self.fall_distance,
            bottom: self.position.y,
            falling_block: self.kind.is_falling_block(),
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        }
    }

    /// `collidedWithShapeMovingFrom`：从 `from` 移到 `to` 时实体盒子有没有碰到这些形状。
    fn collided_with_shape_moving_from(&self, from: Vec3, to: Vec3, aabbs: &[Aabb]) -> bool {
        let bounds = self.make_bounding_box_at(from);
        bounds.collided_along_vector(to.subtract(from), aabbs)
    }
}

fn has_fire_contact(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Item(_)
            | EntityKind::Tnt(_)
            | EntityKind::EndCrystal(_)
            | EntityKind::Arrow(_)
            | EntityKind::Egg(_)
            | EntityKind::SplashPotion(_)
            | EntityKind::FallingBlock(_)
            | EntityKind::ExperienceOrb(_)
            | EntityKind::Boat(_)
            | EntityKind::Minecart(_)
            | EntityKind::FireworkRocket(_)
            | EntityKind::FishingHook(_)
            | EntityKind::ShulkerBullet(_)
            | EntityKind::SmallFireball(_)
            | EntityKind::LargeFireball(_)
            | EntityKind::DragonFireball(_)
            | EntityKind::WitherSkull(_)
            | EntityKind::WindCharge(_)
    )
}

#[derive(Debug, Clone, Copy)]
enum Contact {
    Effect(InsideEffect),
    Hurt(super::mob::DamageKind, u8),
    Snow(BlockPos),
    Cauldron(BlockPos, BlockState),
    Water(BlockPos, Vec3, Vec3),
}

impl From<InsideEffect> for Contact {
    fn from(effect: InsideEffect) -> Self {
        Self::Effect(effect)
    }
}

/// `checkInsideBlocks` 碰到的、`entityInside` 要写世界的格子（压力板、绊线），按访问顺序，
/// 带着访问时读到的状态。
///
/// 通用实体的 `checkInsideBlocks` 只拿得到只读的方块视图，所以先记下来，调用方在
/// `applyEffectsFromBlocks` 之后紧接着发出去。和官方逐格当场调用的差别只在于：同一次
/// 移动里前一格的连锁改了后一格时，后一格用的仍是访问时的状态。
///
/// Cells whose `entityInside` writes the world (pressure plates, tripwires), in visit order with
/// the state read at the visit. Plain entities only see a read-only view while they walk the
/// cells, so callers send these right after `applyEffectsFromBlocks`.
#[must_use = "压力板和绊线要由调用方发出去"]
#[derive(Debug, Default)]
pub(crate) struct InsideTriggers {
    debug: Option<Vec<crate::game_event::registry::DebugEvent>>,
    contact: StepCollector<Contact>,
    contact_kind: ContactKind,
    cells: Vec<(BlockPos, BlockState)>,
    portals: Vec<(BlockPos, PortalKind)>,
    /// `stepOn` 要处理的那一格：未激活的感测体或尖啸体。
    /// The cell `stepOn` acts on: an inactive sensor or a shrieker.
    step_on: Option<(BlockPos, BlockState)>,
    /// 船穿过的气泡柱格子和它们的 `DRAG_DOWN`，按访问顺序。
    /// Bubble-column cells a boat went through, with their `DRAG_DOWN`, in visit order.
    bubble_columns: Vec<(BlockPos, bool)>,
    /// 别的实体 `onAboveBubbleColumn` 要发粒子的格子，按访问顺序。
    /// Cells where another entity's `onAboveBubbleColumn` sends particles, in visit order.
    bubble_particles: Vec<BlockPos>,
    snowflakes: Vec<super::powder_snow::Snowflake>,
    /// 着火的实体进了分层炼药锅：不防火、`mayInteract` 也过了就让锅降一层，带访问时的状态。
    /// Layered cauldrons a burning entity entered: each is lowered one level when the entity
    /// is not fire immune and `mayInteract` allows, with the state read at the visit.
    cauldron_fires: Vec<(BlockPos, BlockState)>,
    /// 贴着蜂蜜块侧面滑下来的次数（每格一次）：矿车、TNT 和船各跑一次 `maybeDoSlideEffects`。
    /// Slides down the side of a honey block (one per cell): minecarts, TNT and boats run
    /// `maybeDoSlideEffects` once for each.
    honey_slides: u8,
    /// 仙人掌直接伤害先于收集器里的点火和灭火。
    /// Cactus damage precedes the queued ignition and extinguishing effects.
    cactus_hits: u32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ContactKind {
    #[default]
    None,
    Freeze,
    FireDamage,
}

impl InsideTriggers {
    pub(super) fn touches_gateway(&self) -> bool {
        self.portals
            .iter()
            .any(|(_, kind)| *kind == PortalKind::EndGateway)
    }

    /// 船需要先装回局部状态才能处理火焰伤害。
    /// A boat must restore its local state before applying fire damage.
    pub(super) fn has_fire_damage(&self) -> bool {
        self.contact_kind == ContactKind::FireDamage
    }

    fn finish_fire_contact(&mut self, me: &mut Entity, ctx: &mut dyn EntityCtx) -> bool {
        let fire_before = me.remaining_fire_ticks;
        let was_freezing = me.ticks_frozen > 0;
        let immune = fire_immune(me);
        let can_burn = !immune && !matches!(me.kind, EntityKind::WitherSkull(_));
        let mut killed = false;
        if self.contact.has_steps() {
            self.contact.flush_step();
        }
        for action in self.contact.take_actions() {
            match action {
                Contact::Effect(InsideEffect::Freeze) => {
                    if !mc_bamboo_data::in_tag(
                        "minecraft:entity_type",
                        "minecraft:freeze_immune_entity_types",
                        me.kind.entity_type(),
                    ) {
                        me.ticks_frozen = me.ticks_frozen.wrapping_add(1).min(140);
                    }
                }
                Contact::Effect(InsideEffect::ClearFreeze) => me.ticks_frozen = 0,
                Contact::Effect(InsideEffect::FireIgnite) if !immune => {
                    if me.remaining_fire_ticks < 0 {
                        me.remaining_fire_ticks += 1;
                    }
                    if me.remaining_fire_ticks >= 0
                        && !super::hooks::rejects_combust(
                            me,
                            me.kind.entity_type(),
                            super::hooks::CombustCause::Fire,
                            160,
                        )
                    {
                        me.remaining_fire_ticks = me.remaining_fire_ticks.max(160);
                    }
                }
                Contact::Effect(InsideEffect::LavaIgnite)
                    if !immune
                        && !super::hooks::rejects_combust(
                            me,
                            me.kind.entity_type(),
                            super::hooks::CombustCause::Lava,
                            300,
                        ) =>
                {
                    me.remaining_fire_ticks = me.remaining_fire_ticks.max(300);
                }
                Contact::Hurt(kind, amount) if !immune => {
                    match &me.kind {
                        EntityKind::Boat(_) | EntityKind::Minecart(_) => {
                            killed = super::ctx::vehicle_environment_hit(
                                me,
                                ctx,
                                kind,
                                f32::from(amount),
                            );
                        }
                        EntityKind::Item(_) => me.item_contact_hurt(ctx, kind, f32::from(amount)),
                        EntityKind::ExperienceOrb(_) => {
                            if super::orb::hurt(
                                me,
                                f32::from(amount),
                                false,
                                &super::mob::DamageSource::environment(kind),
                            ) && kind == super::mob::DamageKind::Lava
                            {
                                super::ctx::lava_hurt_sound(me, ctx);
                            }
                        }
                        EntityKind::ShulkerBullet(bullet) => {
                            ctx.emit(
                                Command::HurtShulkerBullet {
                                    pos: me.position,
                                    silent: bullet.silent,
                                },
                                me,
                            );
                            me.discard();
                            if kind == super::mob::DamageKind::Lava {
                                super::ctx::lava_hurt_sound(me, ctx);
                            }
                        }
                        EntityKind::SmallFireball(_)
                        | EntityKind::LargeFireball(_)
                        | EntityKind::WindCharge(_)
                        | EntityKind::WitherSkull(_)
                        | EntityKind::DragonFireball(_) => {}
                        _ if !me.kind.projectile_invulnerable()
                            && !matches!(&me.kind, EntityKind::FallingBlock(data) if data.invulnerable) =>
                        {
                            me.mark_hurt_sync()
                        }
                        _ => {}
                    }
                    if killed || me.removed {
                        break;
                    }
                }
                Contact::Snow(pos)
                    if me.remaining_fire_ticks > 0
                        && can_burn
                        && ctx.blocks().block_game_rules().mob_griefing =>
                {
                    ctx.emit(Command::MeltPowderSnow { pos }, me);
                }
                Contact::Cauldron(pos, state) if me.remaining_fire_ticks > 0 && can_burn => {
                    ctx.emit(
                        Command::EntityCauldronOnFire {
                            pos,
                            state,
                            owner: projectile_owner(me),
                        },
                        me,
                    );
                }
                Contact::Water(pos, from, to)
                    if me.remaining_fire_ticks > 0
                        && me.touches_water(ctx.blocks(), pos, from, to) =>
                {
                    me.remaining_fire_ticks = 0;
                }
                Contact::Effect(InsideEffect::Extinguish) => {
                    me.remaining_fire_ticks = me.remaining_fire_ticks.min(0);
                }
                _ => {}
            }
        }
        if me.remaining_fire_ticks > 0 && super::minecart::in_rain(me, ctx.blocks()) {
            me.remaining_fire_ticks = 0;
        }
        if (can_burn && fire_before > 0 && me.remaining_fire_ticks <= 0)
            || (was_freezing && me.ticks_frozen <= 0)
        {
            let pitch = 1.6 + (me.random.next_float() - me.random.next_float()) * 0.4;
            ctx.emit(Command::ProjectileExtinguished { pitch }, me);
        }
        if (!can_burn || me.remaining_fire_ticks <= 0) && me.remaining_fire_ticks <= fire_before {
            me.remaining_fire_ticks = 0;
        }
        killed
    }

    /// 取走船穿过的气泡柱格子，由船自己按官方顺序处理。
    ///
    /// Take the bubble-column cells a boat went through; the boat handles them in order.
    pub(crate) fn take_bubble_columns(&mut self) -> Vec<(BlockPos, bool)> {
        std::mem::take(&mut self.bubble_columns)
    }

    /// 用 `ctx` 发出去。矿车要在 `kind` 放回之后调用。
    ///
    /// Send through `ctx`. A minecart calls this after its `kind` is back.
    pub(crate) fn emit(self, me: &mut Entity, ctx: &mut dyn EntityCtx) {
        self.emit_contact(me, ctx);
    }

    pub(super) fn emit_contact(mut self, me: &mut Entity, ctx: &mut dyn EntityCtx) -> bool {
        if let Some(events) = self.debug.take() {
            for event in events {
                ctx.emit(Command::DebugIntersection(event), me);
            }
        }
        if let Some((pos, state)) = self.step_on {
            if !state.is(blocks::SCULK_SHRIEKER) {
                ctx.emit(Command::StepOnSculkSensor { pos }, me);
            } else if let Some(player) = shrieker_player(me, ctx) {
                ctx.emit(Command::StepOnSculkShrieker { pos, player }, me);
            }
        }
        if self.honey_slides > 0
            && let Some(source) = honey_slide_sound(me)
        {
            for _ in 0..self.honey_slides {
                ctx.emit(Command::HoneySlideEffects { source }, me);
            }
        }
        for flake in self.snowflakes.drain(..) {
            ctx.emit(Command::Snowflake(flake), me);
        }
        for pos in self.bubble_particles.drain(..) {
            ctx.emit(Command::BubbleColumnParticles { pos }, me);
        }
        for (pos, kind) in self.portals.drain(..) {
            me.enter_portal(pos, kind, |delay| ctx.enter_end_gateway(pos, delay));
        }
        if !self.cauldron_fires.is_empty() && !fire_immune(me) {
            let owner = projectile_owner(me);
            for (pos, state) in self.cauldron_fires.drain(..) {
                ctx.emit(Command::EntityCauldronOnFire { pos, state, owner }, me);
            }
        }
        if !self.cells.is_empty() {
            let entity = entity_inside::InsideEntity::of_entity(me);
            ctx.emit(
                Command::EntityInsideBlocks {
                    cells: std::mem::take(&mut self.cells),
                    entity,
                },
                me,
            );
        }
        for _ in 0..self.cactus_hits {
            if me.removed {
                break;
            }
            match me.kind {
                EntityKind::Item(_) => {
                    me.item_contact_hurt(ctx, super::mob::DamageKind::Cactus, 1.0)
                }
                EntityKind::ExperienceOrb(_) => {
                    super::orb::hurt(
                        me,
                        1.0,
                        false,
                        &super::mob::DamageSource::environment(super::mob::DamageKind::Cactus),
                    );
                }
                _ => {}
            }
        }
        (self.contact_kind != ContactKind::None
            || (me.remaining_fire_ticks != 0 && has_fire_contact(&me.kind)))
            && !me.removed
            && self.finish_fire_contact(me, ctx)
    }

    /// 已经在落地阶段、手里有 `World` 时直接执行。
    ///
    /// Run directly when the caller already holds the `World`.
    pub(crate) fn apply(self, me: &mut Entity, world: &mut world::World) {
        let mut ctx = super::ctx::PreciseCtx::new(world, me.id);
        self.emit(me, &mut ctx);
    }
}

/// `HoneyBlock.doesEntityDoHoneyBlockSlideEffects` 里的非活体（矿车、TNT 和船）给出滑落声的音源
/// （`Entity.getSoundSource()` 都是 `NEUTRAL`，静音的给空）；别的实体不跑 `maybeDoSlideEffects`。
///
/// For the non-living entities of `HoneyBlock.doesEntityDoHoneyBlockSlideEffects` (minecarts,
/// TNT and boats), the slide sound's source (`Entity.getSoundSource()` is `NEUTRAL` for all of
/// them, none when silent); other entities skip `maybeDoSlideEffects`.
fn honey_slide_sound(me: &Entity) -> Option<Option<mc_bamboo_data::sounds::SoundSource>> {
    let silent = match &me.kind {
        EntityKind::Tnt(_) => false,
        EntityKind::Minecart(cart) => cart.silent,
        EntityKind::Boat(boat) => boat.silent,
        _ => return None,
    };
    Some((!silent).then_some(mc_bamboo_data::sounds::NEUTRAL))
}

/// `Projectile.getOwner()`：弹射物记着的主人；别的实体没有，`mayInteract` 按
/// `Entity.mayInteract` 恒真算（[`cauldron_on_fire`] 里没有主人就过）。
///
/// `Projectile.getOwner()`: the owner a projectile remembers; other entities have none and
/// `Entity.mayInteract` is always true for them (no owner passes in [`cauldron_on_fire`]).
/// `SculkShriekerBlockEntity.tryGetPlayer` 在非生物实体上的几支：船的控制者（第一位乘客是
/// 玩家）、射弹的主人、掉落物的扔出者（`ItemEntity.getOwner`），都要是这一维度里的玩家。
///
/// The non-living branches of `SculkShriekerBlockEntity.tryGetPlayer`: a boat's controller
/// (a player as first passenger), a projectile's owner and an item's thrower
/// (`ItemEntity.getOwner`), each a player in this dimension.
fn shrieker_player(me: &Entity, ctx: &dyn EntityCtx) -> Option<super::EntityUid> {
    let here = |uid: super::EntityUid| uid < super::FIRST_ENTITY_ID && ctx.player(uid).is_some();
    match &me.kind {
        EntityKind::Boat(_) => me.passengers.first().copied().filter(|&uid| here(uid)),
        EntityKind::Item(item) => {
            let thrower = item.thrower?;
            let mut found = None;
            ctx.blocks().for_each_player(&mut |player| {
                if found.is_none() && player.uuid == Some(thrower) {
                    found = Some(player.uid);
                }
            });
            found
        }
        _ => projectile_owner(me).filter(|&uid| here(uid)),
    }
}

pub(super) fn projectile_owner(me: &Entity) -> Option<super::EntityUid> {
    match &me.kind {
        EntityKind::Arrow(arrow) => arrow.owner,
        EntityKind::Egg(egg) => egg.owner,
        EntityKind::SplashPotion(potion) => potion.owner,
        EntityKind::SmallFireball(_) | EntityKind::LargeFireball(_) => {
            super::small_fireball::core(&me.kind).and_then(|core| core.owner)
        }
        EntityKind::WindCharge(charge) => charge.owner,
        EntityKind::WitherSkull(skull) => skull.owner,
        EntityKind::DragonFireball(fireball) => fireball.owner,
        EntityKind::ShulkerBullet(bullet) => bullet.owner,
        EntityKind::FireworkRocket(rocket) => rocket.owner,
        EntityKind::FishingHook(hook) => hook.owner,
        EntityKind::LlamaSpit(spit) => spit.owner,
        _ => None,
    }
}

/// `Entity.isOnFire()` 的 `!fireImmune()` 那一半：类型本身防火（TNT 等），物品看物品本身
/// （`ItemEntity.fireImmune`）。
///
/// The `!fireImmune()` half of `Entity.isOnFire()`: fire-immune types (TNT and others), and
/// for an item the stack itself (`ItemEntity.fireImmune`).
fn fire_immune(me: &Entity) -> bool {
    match &me.kind {
        EntityKind::Item(_) => me.item_fire_immune(),
        kind => crate::state::fire_immune_entity_type(kind.entity_type()),
    }
}

/// `LayeredCauldronBlock.entityInside` 排在 `EXTINGUISH` 之前的那一步：着火的实体 `mayInteract`
/// 过了才让锅降一层（细雪锅先换成水锅）。弹射物按 `Projectile.mayInteract` 看主人，别的实体
/// 没有主人，恒过。
///
/// The step `LayeredCauldronBlock.entityInside` queues before `EXTINGUISH`: the cauldron is
/// lowered (a powder snow one becomes water first) only when the burning entity's
/// `mayInteract` allows. A projectile asks `Projectile.mayInteract` about its owner; other
/// entities have no owner and always pass.
pub(crate) fn cauldron_on_fire(
    world: &mut world::World,
    entity: super::EntityUid,
    pos: BlockPos,
    state: BlockState,
    owner: Option<super::EntityUid>,
) {
    if crate::behaviour::misc::projectile_hit::projectile_may_interact(world, owner, pos) {
        crate::behaviour::misc::handle_entity_on_fire_inside(world, entity, pos, state);
    }
}

/// 一段移动，给 `checkInsideBlocks` 用。
///
/// One movement segment for `checkInsideBlocks`.
#[derive(Debug, Clone, Copy)]
pub struct TravelSegment {
    pub from: Vec3,
    pub to: Vec3,
    /// `Entity.Movement.original`。没有时整段走直线。
    ///
    /// `Entity.Movement.original`. Absent means the segment is one straight line.
    pub original: Option<Vec3>,
}

/// `Entity.collide`，带 `maxUpStep`。`max_up_step` 为 0 时和下落方块用的那条路相同。
///
/// 没有实体碰撞，玩家之间互不阻挡。世界边界按 `collectCollidersIgnoringWorldBorder`
/// 的条件加进碰撞体：`source` 取碰撞盒的水平中心。
///
/// `Entity.collide` with `maxUpStep`. A zero step height matches the falling-block path.
///
/// There are no entity collisions and players do not block each other. The world border
/// joins the colliders under `collectCollidersIgnoringWorldBorder`'s condition; the
/// source is the horizontal centre of the bounding box.
pub fn sweep_movement(
    movement: Vec3,
    bounds: Aabb,
    max_up_step: f32,
    on_ground: bool,
    context: CollisionContext,
    mut blocks: world::CollisionBlocks<
        impl FnMut(BlockPos) -> BlockState,
        impl FnMut(BlockPos) -> Option<Vec<Aabb>>,
        impl FnMut(BlockPos) -> Option<Aabb>,
    >,
    border: &WorldBorder,
) -> Vec3 {
    sweep_movement_with_colliders(
        movement,
        bounds,
        max_up_step,
        on_ground,
        |area, out| {
            world::visit_block_collisions(area, context, &mut blocks, |_, shapes| {
                out.extend_from_slice(shapes);
            });
        },
        (border, &[]),
    )
}

pub(in crate::entity) fn sweep_movement_with_colliders(
    movement: Vec3,
    bounds: Aabb,
    max_up_step: f32,
    on_ground: bool,
    mut append_blocks: impl FnMut(Aabb, &mut Vec<Aabb>),
    obstacles: (&WorldBorder, &[Aabb]),
) -> Vec3 {
    let (border, entities) = obstacles;
    let (source_x, source_z) = centre(bounds);
    let movement_step = collide_bounding_box(
        movement,
        bounds,
        &mut append_blocks,
        obstacles,
        source_x,
        source_z,
    );
    let x_collision = movement.x != movement_step.x;
    let y_collision = movement.y != movement_step.y;
    let z_collision = movement.z != movement_step.z;
    let landed = y_collision && movement.y < 0.0;
    if max_up_step > 0.0 && (landed || on_ground) && (x_collision || z_collision) {
        let grounded = if landed {
            bounds.moved(0.0, movement_step.y, 0.0)
        } else {
            bounds
        };
        let mut step_box =
            grounded.expanded_towards(movement.x, f64::from(max_up_step), movement.z);
        if !landed {
            step_box = step_box.expanded_towards(0.0, -f64::from(1.0e-5_f32), 0.0);
        }
        let mut colliders = Vec::new();
        append_blocks(step_box, &mut colliders);
        colliders.extend_from_slice(entities);
        colliders.extend(border.collision_colliders(source_x, source_z, step_box));
        let skip = movement_step.y as f32;
        for height in step_heights(grounded.min_y, &colliders, max_up_step, skip) {
            let stepped = collide_with_shapes(
                Vec3::new(movement.x, f64::from(height), movement.z),
                grounded,
                &colliders,
            );
            if horizontal_distance_sqr(stepped) > horizontal_distance_sqr(movement_step) {
                let down = bounds.min_y - grounded.min_y;
                return Vec3::new(stepped.x, stepped.y - down, stepped.z);
            }
        }
    }
    movement_step
}

/// 官方 `Entity.collideWithShapes` 只带世界边界形状时的结果。
/// `world-border-oracle` 用它和 `Shapes.collide` 对拍四堵墙的表示；游戏逻辑走
/// [`sweep_movement`]，那里还带上方块碰撞。
///
/// Vanilla `Entity.collideWithShapes` with only the world-border shape.
/// `world-border-oracle` compares it with `Shapes.collide` to validate the four-wall
/// representation; gameplay uses [`sweep_movement`], which also adds block collisions.
pub fn collide_border_only(movement: Vec3, bounds: Aabb, border: &WorldBorder) -> Vec3 {
    let boxes = border.collision_shape();
    collide_with_shapes(movement, bounds, &boxes)
}

/// `CollisionGetter.noBlockCollision`。不算实体和世界边界。
///
/// `CollisionGetter.noBlockCollision`. Entities and the world border are not included.
pub fn no_block_collision(
    bounds: Aabb,
    context: CollisionContext,
    blocks: world::CollisionBlocks<
        impl FnMut(BlockPos) -> BlockState,
        impl FnMut(BlockPos) -> Option<Vec<Aabb>>,
        impl FnMut(BlockPos) -> Option<Aabb>,
    >,
) -> bool {
    world::collect_block_collisions(bounds, context, blocks).is_empty()
}

/// `CollisionGetter.findSupportingBlock`，只读方块事实版：给没有 `World` 的只读视图
/// （命令谓词算玩家的 `getOnPos`）用，挑法和 [`World::find_supporting_block`] 相同。
///
/// `CollisionGetter.findSupportingBlock` over read-only block facts, for views without a
/// `World` (command predicates computing a player's `getOnPos`); the choice is the same
/// as [`World::find_supporting_block`].
///
/// [`World::find_supporting_block`]: crate::World::find_supporting_block
pub fn find_supporting_block(
    position: Vec3,
    bounds: Aabb,
    context: CollisionContext,
    blocks: world::CollisionBlocks<
        impl FnMut(BlockPos) -> BlockState,
        impl FnMut(BlockPos) -> Option<Vec<Aabb>>,
        impl FnMut(BlockPos) -> Option<Aabb>,
    >,
) -> Option<BlockPos> {
    world::select_support(position, |visit| {
        world::visit_block_collisions(bounds, context, blocks, |pos, _| visit(pos));
    })
}

/// `ServerGamePacketListenerImpl.isEntityCollidingWithAnythingNew` 的方块部分。
///
/// 预移动上下文的 `placement` 必须是 true。实体碰撞没有接上。
///
/// The block half of `isEntityCollidingWithAnythingNew`.
///
/// The pre-move context must have `placement` set. Entity collisions are not included.
pub fn overlaps_new_blocks(
    old_box: Aabb,
    current_box: Aabb,
    current: Vec3,
    target: Vec3,
    pre_move: CollisionContext,
    blocks: world::CollisionBlocks<
        impl FnMut(BlockPos) -> BlockState,
        impl FnMut(BlockPos) -> Option<Vec<Aabb>>,
        impl FnMut(BlockPos) -> Option<Aabb>,
    >,
) -> bool {
    let new_box = current_box.moved(
        target.x - current.x,
        target.y - current.y,
        target.z - current.z,
    );
    let shrink = f64::from(1.0e-5_f32);
    let new_deflated = new_box.deflate(shrink, shrink, shrink);
    let old_deflated = old_box.deflate(shrink, shrink, shrink);
    for (_, boxes) in world::collect_block_collisions(new_deflated, pre_move, blocks) {
        if !shape::join_is_not_empty(&boxes, &[old_deflated], BooleanOp::And) {
            return true;
        }
    }
    false
}

/// `ServerGamePacketListenerImpl.noBlocksAround`。
///
/// `ServerGamePacketListenerImpl.noBlocksAround`.
pub fn enclosed_in_air(bounds: Aabb, mut block_at: impl FnMut(BlockPos) -> BlockState) -> bool {
    let area = bounds
        .inflate(0.0625, 0.0625, 0.0625)
        .expanded_towards(0.0, -0.55, 0.0);
    let from = BlockPos::containing(Vec3::new(area.min_x, area.min_y, area.min_z));
    let to = BlockPos::containing(Vec3::new(area.max_x, area.max_y, area.max_z));
    let mut y = from.y;
    while y <= to.y {
        let mut z = from.z;
        while z <= to.z {
            let mut x = from.x;
            while x <= to.x {
                if !block_at(BlockPos::new(x, y, z)).is_air() {
                    return false;
                }
                x += 1;
            }
            z += 1;
        }
        y += 1;
    }
    true
}

/// `checkInsideBlocks` 的一次访问：实体在这一格的方块里或者碰到这一格的流体，每格一次。
///
/// The one `checkInsideBlocks` visit of a cell the entity is inside of, by block or by fluid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsideVisit {
    pub pos: BlockPos,
    /// 访问时读到的状态。 / The state read at the visit.
    pub state: BlockState,
    /// `forEachBlockIntersectedBetween` 的迭代号，`StepBasedCollector.advanceStep` 按它分组。
    ///
    /// The `forEachBlockIntersectedBetween` iteration `StepBasedCollector.advanceStep` groups by.
    pub step: i32,
    /// 在方块的 `getEntityInsideCollisionShape` 里，要跑方块的 `entityInside`。气泡柱只在
    /// `isPrecise` 时起作用，不精确的那次访问照样占掉这一格，但这里是假。
    ///
    /// Inside the block's `getEntityInsideCollisionShape`, so the block's `entityInside` runs.
    /// A bubble column only acts when `isPrecise`; an imprecise visit still takes the cell but
    /// is false here.
    pub block: bool,
    /// `collidedWithFluid`：碰到这一格流体的 AABB，要跑流体的 `entityInside`。
    ///
    /// `collidedWithFluid`: the fluid's AABB is hit, so the fluid's `entityInside` runs.
    pub fluid: bool,
}

/// 一段移动最多检查的步数，另补终点。 / Maximum steps checked per move, plus the endpoint.
pub const INSIDE_VISIT_STEPS_PER_MOVE: usize = 16;

/// `checkInsideBlocks` 的全部访问，按访问顺序，每格一次。玩家的 `applyEffectsFromBlocks`
/// 用它：调用方逐格分发方块和流体的 `entityInside`，按 [`InsideVisit::step`] 推进收集器。
///
/// Every `checkInsideBlocks` visit, in order, once per cell. The player's
/// `applyEffectsFromBlocks` dispatches the block and fluid `entityInside` per visit and
/// advances its collector by [`InsideVisit::step`].
pub fn inside_visits(
    segments: &[TravelSegment],
    box_at: impl FnMut(Vec3) -> Aabb,
    context: EntityContext,
    block_at: impl FnMut(BlockPos) -> BlockState,
) -> Vec<InsideVisit> {
    inside_visits_observed(segments, box_at, context, block_at, |_, _, _| {})
}

/// 观察每次检查，包括没有触发方块效果的空气格。
/// Observe every check, including air cells that have no block effects.
pub fn inside_visits_observed(
    segments: &[TravelSegment],
    mut box_at: impl FnMut(Vec3) -> Aabb,
    context: EntityContext,
    mut block_at: impl FnMut(BlockPos) -> BlockState,
    mut observe: impl FnMut(BlockPos, bool, bool),
) -> Vec<InsideVisit> {
    let mut visits = Vec::new();
    for segment in segments {
        let mut pos = segment.from;
        let delta = segment.to.subtract(segment.from);
        let mut max_iterations = INSIDE_VISIT_STEPS_PER_MOVE as i32;
        match segment.original {
            Some(original) if delta.length_sqr() > 0.0 => {
                for axis in Direction::axis_step_order(original) {
                    let axis_move = axis_component(delta, axis);
                    if axis_move != 0.0 {
                        let to = offset_along(pos, axis, axis_move);
                        max_iterations -= inside_between(
                            pos,
                            to,
                            &mut box_at,
                            context,
                            &mut block_at,
                            (&mut visits, &mut observe),
                            max_iterations,
                        );
                        pos = to;
                    }
                }
            }
            _ => {
                max_iterations -= inside_between(
                    segment.from,
                    segment.to,
                    &mut box_at,
                    context,
                    &mut block_at,
                    (&mut visits, &mut observe),
                    max_iterations,
                );
            }
        }
        if max_iterations <= 0 {
            inside_between(
                segment.to,
                segment.to,
                &mut box_at,
                context,
                &mut block_at,
                (&mut visits, &mut observe),
                1,
            );
        }
    }
    visits
}

/// `FluidState.getAABB`：上面一格是同一种流体时满格，否则是自己的高度；没有流体是 `None`。
///
/// `FluidState.getAABB`: a full cell under the same fluid, its own height otherwise; `None`
/// without fluid.
fn fluid_aabb(
    state: BlockState,
    pos: BlockPos,
    block_at: &mut impl FnMut(BlockPos) -> BlockState,
) -> Option<Aabb> {
    let fluid = state.fluid();
    let kind = crate::fluid::Fluid::of(fluid)?;
    let height = if kind.is_same(block_at(pos.above()).fluid()) {
        1.0
    } else {
        fluid.own_height()
    };
    Some(Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y) + f64::from(height),
        f64::from(pos.z + 1),
    ))
}

/// `checkInsideBlocks(from, to, collector, visited, max)`：这一段的访问记进 `visits`
/// （它也是官方的 `visitedBlocks`），返回用掉的迭代数。
///
/// One segment's visits go into `visits` (also vanilla's `visitedBlocks`); returns the
/// iterations used.
fn inside_between(
    from: Vec3,
    to: Vec3,
    box_at: &mut impl FnMut(Vec3) -> Aabb,
    context: EntityContext,
    block_at: &mut impl FnMut(BlockPos) -> BlockState,
    (visits, observe): (&mut Vec<InsideVisit>, &mut impl FnMut(BlockPos, bool, bool)),
    max_iterations: i32,
) -> i32 {
    let deflated = box_at(to).deflate(1.0e-5, 1.0e-5, 1.0e-5);
    let long_move = from.distance_to_sqr(to) > 0.999_990_000_000_252_6 * 0.999_990_000_000_252_6;
    let mut iterations = 0;
    let mut visit = |pos: BlockPos, iteration: i32| -> bool {
        if iteration >= max_iterations {
            return false;
        }
        iterations = iteration;
        let state = block_at(pos);
        if state.is_air() {
            observe(pos, false, false);
            return true;
        }
        let inside_boxes = shape::entity_inside_boxes(state, pos, context);
        let bounds = box_at(from);
        let movement = to.subtract(from);
        let inside_block = shape::is_unit_cube(&inside_boxes)
            || bounds.collided_along_vector(movement, &world_boxes(&inside_boxes, pos));
        let inside_fluid = !state.fluid().is_empty()
            && fluid_aabb(state, pos, block_at)
                .is_some_and(|fluid| bounds.collided_along_vector(movement, &[fluid]));
        observe(pos, inside_block, inside_fluid);
        if !(inside_block || inside_fluid) || visits.iter().any(|seen| seen.pos == pos) {
            return true;
        }
        let imprecise_bubble =
            state.is(blocks::BUBBLE_COLUMN) && !long_move && !deflated.intersects(block_box(pos));
        visits.push(InsideVisit {
            pos,
            state,
            step: iteration,
            block: inside_block && !imprecise_bubble,
            fluid: inside_fluid,
        });
        true
    };
    for_each_block_intersected_between(from, to, deflated, &mut visit);
    // 官方返回最后一次的迭代号加一。 / Vanilla returns the last iteration plus one.
    iterations + 1
}

/// 蜘蛛网和细雪 `entityInside` 里 `makeStuckInBlock` 的乘数。
///
/// The `makeStuckInBlock` multiplier from a cobweb's or powder snow's `entityInside`.
pub fn stuck_multiplier(state: BlockState) -> Option<Vec3> {
    if state.is_a(BlockAncestor::WebBlock) {
        Some(Vec3::new(0.25, f64::from(0.05_f32), 0.25))
    } else if state.is_a(BlockAncestor::PowderSnowBlock) {
        Some(Vec3::new(f64::from(0.9_f32), 1.5, f64::from(0.9_f32)))
    } else {
        None
    }
}

fn collide_bounding_box(
    movement: Vec3,
    bounds: Aabb,
    append_blocks: &mut impl FnMut(Aabb, &mut Vec<Aabb>),
    (border, entities): (&WorldBorder, &[Aabb]),
    source_x: f64,
    source_z: f64,
) -> Vec3 {
    if movement.length_sqr() == 0.0 {
        return movement;
    }
    let target = bounds.expanded_towards(movement.x, movement.y, movement.z);
    let mut boxes = entities.to_vec();
    append_blocks(target, &mut boxes);
    boxes.extend(border.collision_colliders(source_x, source_z, target));
    collide_with_shapes(movement, bounds, &boxes)
}

/// 实体碰撞盒的水平中心，也就是 `Entity.getX()` / `getZ()`。
///
/// The horizontal centre of an entity box, i.e. `Entity.getX()` / `getZ()`.
fn centre(bounds: Aabb) -> (f64, f64) {
    (
        (bounds.min_x + bounds.max_x) / 2.0,
        (bounds.min_z + bounds.max_z) / 2.0,
    )
}

fn collide_with_shapes(movement: Vec3, bounds: Aabb, boxes: &[Aabb]) -> Vec3 {
    if boxes.is_empty() {
        return movement;
    }
    let mut resolved = Vec3::default();
    for axis in Direction::axis_step_order(movement) {
        let axis_movement = axis_component(movement, axis);
        if axis_movement == 0.0 {
            continue;
        }
        let moved = bounds.moved(resolved.x, resolved.y, resolved.z);
        let distance = collide_axis(axis, moved, boxes, axis_movement);
        resolved = with_axis(resolved, axis, distance);
    }
    resolved
}

fn horizontal_distance_sqr(movement: Vec3) -> f64 {
    movement.x * movement.x + movement.z * movement.z
}

/// `Entity.collectCandidateStepUpHeights`。
fn step_heights(ground_min_y: f64, boxes: &[Aabb], max_step: f32, skip: f32) -> Vec<f32> {
    let mut heights = Vec::new();
    for shape in boxes {
        for coord in [shape.min_y, shape.max_y] {
            let relative = (coord - ground_min_y) as f32;
            if relative < 0.0 || relative == skip {
                continue;
            }
            if relative > max_step {
                break;
            }
            if !heights.contains(&relative) {
                heights.push(relative);
            }
        }
    }
    heights.sort_by(f32::total_cmp);
    heights
}

/// `Vec3.pos.relative(axis.getPositive(), distance)`。
pub(crate) fn offset_along(pos: Vec3, axis: Axis, distance: f64) -> Vec3 {
    let (x, y, z) = axis.positive().normal();
    pos.add(Vec3::new(
        f64::from(x) * distance,
        f64::from(y) * distance,
        f64::from(z) * distance,
    ))
}

/// `new AABB(pos)`：一整格。 / `new AABB(pos)`: one whole block.
fn block_box(pos: BlockPos) -> Aabb {
    let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0)
}

/// 形状表里的盒子是相对方块的，挪到世界坐标。
pub(crate) fn world_boxes(boxes: &[Aabb], pos: BlockPos) -> Vec<Aabb> {
    shape::moved(boxes, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z))
}

/// [`collide_axis`] 给别的模块用：沿一根轴对一组世界坐标的盒子扫掠。
pub(crate) fn collide_along(axis: Axis, moving: Aabb, boxes: &[Aabb], distance: f64) -> f64 {
    collide_axis(axis, moving, boxes, distance)
}

/// `Shapes.collide`：沿一根轴扫掠，返回实际能走的距离。
///
/// 每次换形状前都要再看一眼距离是不是已经归零，官方就是这么写的。
fn collide_axis(axis: Axis, moving: Aabb, boxes: &[Aabb], mut distance: f64) -> f64 {
    for &shape in boxes {
        if distance.abs() < 1.0e-7 {
            return 0.0;
        }
        distance = collide_box(axis, moving, shape, distance);
    }
    distance
}

/// `VoxelShape.collide`：形状只有一个体素时，按轴扫掠就是两根轴看重叠、一根轴算距离。
fn collide_box(axis: Axis, moving: Aabb, shape: Aabb, mut distance: f64) -> f64 {
    if distance.abs() < 1.0e-7 {
        return 0.0;
    }
    let other_b = forward(axis);
    let other_c = backward(axis);
    let max_a = moving.max(axis);
    let min_a = moving.min(axis);
    let a_max = find_index(shape, axis, max_a - 1.0e-7);
    let a_min = find_index(shape, axis, min_a + 1.0e-7);
    let b_min = 0.max(find_index(shape, other_b, moving.min(other_b) + 1.0e-7));
    let b_max = 1.min(find_index(shape, other_b, moving.max(other_b) - 1.0e-7) + 1);
    let c_min = 0.max(find_index(shape, other_c, moving.min(other_c) + 1.0e-7));
    let c_max = 1.min(find_index(shape, other_c, moving.max(other_c) - 1.0e-7) + 1);
    let overlaps = b_min < b_max && c_min < c_max;
    if distance > 0.0 {
        if a_max < 0 && overlaps {
            let new_distance = shape.min(axis) - max_a;
            if new_distance >= -1.0e-7 {
                distance = distance.min(new_distance);
            }
        }
    } else if distance < 0.0 && a_min > 0 && overlaps {
        let new_distance = shape.max(axis) - min_a;
        if new_distance <= 1.0e-7 {
            distance = distance.max(new_distance);
        }
    }
    distance
}

/// `VoxelShape.findIndex`：坐标落在形状的第几个格子里。一个盒子的形状只有一格。
fn find_index(shape: Aabb, axis: Axis, value: f64) -> i32 {
    let index = if value < shape.min(axis) {
        0
    } else if value < shape.max(axis) {
        1
    } else {
        2
    };
    index - 1
}

/// `BlockGetter.forEachBlockIntersectedBetween`：沿实体盒子最远的角扫过所有碰到的方块。
///
/// `visit` 返回 `false` 时提前结束，整个函数也返回 `false`。
pub(crate) fn for_each_block_intersected_between(
    from: Vec3,
    to: Vec3,
    aabb_at_target: Aabb,
    visit: &mut impl FnMut(BlockPos, i32) -> bool,
) -> bool {
    let travel = to.subtract(from);
    let small = f64::from(1.0e-5_f32);
    if travel.length_sqr() < small * small {
        for pos in between_closed(aabb_at_target) {
            if !visit(pos, 0) {
                return false;
            }
        }
        return true;
    }
    let mut visited = Visited::default();
    let behind = aabb_at_target.moved(-travel.x, -travel.y, -travel.z);
    for pos in between_corners_in_direction_box(behind, travel) {
        if !visit(pos, 0) {
            return false;
        }
        visited.note(pos);
    }
    let Some(iterations) = add_collisions_along_travel(&mut visited, travel, aabb_at_target, visit)
    else {
        return false;
    };
    for pos in between_corners_in_direction_box(aabb_at_target, travel) {
        if visited.insert(pos) && !visit(pos, iterations + 1) {
            return false;
        }
    }
    true
}

/// 扫过的格子。平常就几格，逐个比最快；大史莱姆一次几十万格，得换成散列。
/// Cells already swept. Usually a handful, where a linear check is fastest; a huge slime covers
/// hundreds of thousands and needs hashing.
#[derive(Default)]
struct Visited {
    few: Vec<BlockPos>,
    many: Option<std::collections::HashSet<BlockPos>>,
}

impl Visited {
    const FEW: usize = 64;

    /// 记下一格，早先记没记过都行。 / Record a cell, whether or not it was seen.
    #[inline]
    fn note(&mut self, pos: BlockPos) {
        if self.few.len() < Self::FEW {
            self.few.push(pos);
        } else {
            self.insert_many(pos);
        }
    }

    /// 头一次来是真。 / True the first time.
    #[inline]
    fn insert(&mut self, pos: BlockPos) -> bool {
        if self.few.contains(&pos) {
            return false;
        }
        if self.few.len() < Self::FEW {
            self.few.push(pos);
            return true;
        }
        self.insert_many(pos)
    }

    #[cold]
    fn insert_many(&mut self, pos: BlockPos) -> bool {
        self.many.get_or_insert_default().insert(pos)
    }
}

/// `BlockGetter.addCollisionsAlongTravel`：从最远的角沿移动方向走格子，碰到就整块记下。
fn add_collisions_along_travel(
    visited: &mut Visited,
    delta_move: Vec3,
    aabb_at_target: Aabb,
    visit: &mut impl FnMut(BlockPos, i32) -> bool,
) -> Option<i32> {
    let size_x = aabb_at_target.size(Axis::X);
    let size_y = aabb_at_target.size(Axis::Y);
    let size_z = aabb_at_target.size(Axis::Z);
    let corner = furthest_corner(delta_move);
    let center = aabb_at_target.center();
    let to_corner = Vec3::new(
        center.x + size_x * 0.5 * f64::from(corner.0),
        center.y + size_y * 0.5 * f64::from(corner.1),
        center.z + size_z * 0.5 * f64::from(corner.2),
    );
    let from_corner = to_corner.subtract(delta_move);
    let mut x = mth::floor(from_corner.x);
    let mut y = mth::floor(from_corner.y);
    let mut z = mth::floor(from_corner.z);
    let sign_x = mth::sign(delta_move.x);
    let sign_y = mth::sign(delta_move.y);
    let sign_z = mth::sign(delta_move.z);
    let t_delta_x = if sign_x == 0 {
        f64::MAX
    } else {
        f64::from(sign_x) / delta_move.x
    };
    let t_delta_y = if sign_y == 0 {
        f64::MAX
    } else {
        f64::from(sign_y) / delta_move.y
    };
    let t_delta_z = if sign_z == 0 {
        f64::MAX
    } else {
        f64::from(sign_z) / delta_move.z
    };
    let mut t_x = t_delta_x
        * if sign_x > 0 {
            1.0 - mth::frac(from_corner.x)
        } else {
            mth::frac(from_corner.x)
        };
    let mut t_y = t_delta_y
        * if sign_y > 0 {
            1.0 - mth::frac(from_corner.y)
        } else {
            mth::frac(from_corner.y)
        };
    let mut t_z = t_delta_z
        * if sign_z > 0 {
            1.0 - mth::frac(from_corner.z)
        } else {
            mth::frac(from_corner.z)
        };
    let mut iterations = 0;
    while t_x <= 1.0 || t_y <= 1.0 || t_z <= 1.0 {
        if t_x < t_y {
            if t_x < t_z {
                x += sign_x;
                t_x += t_delta_x;
            } else {
                z += sign_z;
                t_z += t_delta_z;
            }
        } else if t_y < t_z {
            y += sign_y;
            t_y += t_delta_y;
        } else {
            z += sign_z;
            t_z += t_delta_z;
        }
        let min = Vec3::new(x as f64, y as f64, z as f64);
        let max = Vec3::new(x as f64 + 1.0, y as f64 + 1.0, z as f64 + 1.0);
        let Some(hit) = clip_box(from_corner, to_corner, min, max) else {
            continue;
        };
        iterations += 1;
        let edge = f64::from(1.0e-5_f32);
        let hit_x = mth::clamp(hit.x, x as f64 + edge, x as f64 + 1.0 - edge);
        let hit_y = mth::clamp(hit.y, y as f64 + edge, y as f64 + 1.0 - edge);
        let hit_z = mth::clamp(hit.z, z as f64 + edge, z as f64 + 1.0 - edge);
        let opposite = BlockPos::new(
            mth::floor(hit_x - size_x * f64::from(corner.0)),
            mth::floor(hit_y - size_y * f64::from(corner.1)),
            mth::floor(hit_z - size_z * f64::from(corner.2)),
        );
        for pos in between_corners_in_direction(BlockPos::new(x, y, z), opposite, delta_move) {
            if visited.insert(pos) && !visit(pos, iterations) {
                return None;
            }
        }
    }
    Some(iterations)
}

/// `BlockGetter.getFurthestCorner`：盒子朝移动方向最远的那个角。
fn furthest_corner(direction: Vec3) -> (i32, i32, i32) {
    let x_dot = direction.x.abs();
    let y_dot = direction.y.abs();
    let z_dot = direction.z.abs();
    let x_sign = if direction.x >= 0.0 { 1 } else { -1 };
    let y_sign = if direction.y >= 0.0 { 1 } else { -1 };
    let z_sign = if direction.z >= 0.0 { 1 } else { -1 };
    if x_dot <= y_dot && x_dot <= z_dot {
        (-x_sign, -z_sign, y_sign)
    } else if y_dot <= z_dot {
        (z_sign, -y_sign, -x_sign)
    } else {
        (-y_sign, x_sign, -z_sign)
    }
}

/// `AABB.clip(from, to, min, max)`：线段进盒子的那个点，进不去时是 `None`。
///
/// 官方的 `getDirection` 按 X、Y、Z 的顺序看六个面，取最靠前的交点。
fn clip_box(from: Vec3, to: Vec3, min: Vec3, max: Vec3) -> Option<Vec3> {
    let delta = to.subtract(from);
    let mut scale = 1.0_f64;
    let mut hit = false;
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let da = axis_component(delta, axis);
        if da > 1.0e-7 {
            hit |= clip_face(&mut scale, from, delta, axis, min, max, true);
        } else if da < -1.0e-7 {
            hit |= clip_face(&mut scale, from, delta, axis, min, max, false);
        }
    }
    if hit {
        Some(from.add(delta.scale(scale)))
    } else {
        None
    }
}

/// `AABB.clipPoint`：射线打到某根轴的一个面上时，参数是不是比之前那个更靠前。
fn clip_face(
    scale: &mut f64,
    from: Vec3,
    delta: Vec3,
    axis: Axis,
    min: Vec3,
    max: Vec3,
    positive: bool,
) -> bool {
    let other_b = forward(axis);
    let other_c = backward(axis);
    let plane = if positive {
        axis_component(min, axis)
    } else {
        axis_component(max, axis)
    };
    let da = axis_component(delta, axis);
    let s = (plane - axis_component(from, axis)) / da;
    let pb = axis_component(from, other_b) + s * axis_component(delta, other_b);
    let pc = axis_component(from, other_c) + s * axis_component(delta, other_c);
    if 0.0 < s
        && s < *scale
        && axis_component(min, other_b) - 1.0e-7 < pb
        && pb < axis_component(max, other_b) + 1.0e-7
        && axis_component(min, other_c) - 1.0e-7 < pc
        && pc < axis_component(max, other_c) + 1.0e-7
    {
        *scale = s;
        true
    } else {
        false
    }
}

/// `BlockPos.betweenClosed(AABB)`。访问顺序只影响同一个方块被访问几次，没有副作用。
fn between_closed(bounds: Aabb) -> impl Iterator<Item = BlockPos> {
    let min_x = mth::floor(bounds.min_x);
    let min_y = mth::floor(bounds.min_y);
    let min_z = mth::floor(bounds.min_z);
    let max_x = mth::floor(bounds.max_x);
    let max_y = mth::floor(bounds.max_y);
    let max_z = mth::floor(bounds.max_z);
    (min_z..=max_z).flat_map(move |z| {
        (min_y..=max_y).flat_map(move |y| (min_x..=max_x).map(move |x| BlockPos::new(x, y, z)))
    })
}

/// `BlockPos.betweenCornersInDirection(AABB, direction)`。
fn between_corners_in_direction_box(
    bounds: Aabb,
    direction: Vec3,
) -> impl Iterator<Item = BlockPos> {
    let first = BlockPos::new(
        mth::floor(bounds.min_x),
        mth::floor(bounds.min_y),
        mth::floor(bounds.min_z),
    );
    let second = BlockPos::new(
        mth::floor(bounds.max_x),
        mth::floor(bounds.max_y),
        mth::floor(bounds.max_z),
    );
    between_corners_in_direction(first, second, direction)
}

/// `BlockPos.betweenCornersInDirection`：按 `axisStepOrder` 的顺序走一个盒子里的所有方块。
fn between_corners_in_direction(
    first: BlockPos,
    second: BlockPos,
    direction: Vec3,
) -> impl Iterator<Item = BlockPos> {
    let min = BlockPos::new(
        first.x.min(second.x),
        first.y.min(second.y),
        first.z.min(second.z),
    );
    let max = BlockPos::new(
        first.x.max(second.x),
        first.y.max(second.y),
        first.z.max(second.z),
    );
    let diff = (max.x - min.x, max.y - min.y, max.z - min.z);
    let start = BlockPos::new(
        if direction.x >= 0.0 { min.x } else { max.x },
        if direction.y >= 0.0 { min.y } else { max.y },
        if direction.z >= 0.0 { min.z } else { max.z },
    );
    let axes = Direction::axis_step_order(direction);
    let steps = axes.map(|axis| {
        let step = if axis_component(direction, axis) >= 0.0 {
            axis.positive()
        } else {
            axis.negative()
        };
        step.normal()
    });
    let limits = axes.map(|axis| pick(axis, diff));
    let mut done = false;
    let (mut first_index, mut second_index, mut third_index) = (0_i32, 0_i32, 0_i32);
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let pos = BlockPos::new(
            start.x
                + steps[0].0 * first_index
                + steps[1].0 * second_index
                + steps[2].0 * third_index,
            start.y
                + steps[0].1 * first_index
                + steps[1].1 * second_index
                + steps[2].1 * third_index,
            start.z
                + steps[0].2 * first_index
                + steps[1].2 * second_index
                + steps[2].2 * third_index,
        );
        if third_index < limits[2] {
            third_index += 1;
        } else if second_index < limits[1] {
            second_index += 1;
            third_index = 0;
        } else if first_index < limits[0] {
            first_index += 1;
            third_index = 0;
            second_index = 0;
        } else {
            done = true;
        }
        Some(pos)
    })
}

#[cfg(test)]
mod step_tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::state::BlockState;

    fn player_box(x: f64) -> Aabb {
        Aabb::new(x - 0.3, 0.0, -0.3, x + 0.3, 1.8, 0.3)
    }

    fn context() -> CollisionContext {
        CollisionContext::Entity(EntityContext {
            fall_distance: 0.0,
            bottom: 0.0,
            falling_block: false,
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        })
    }

    fn no_pistons(_pos: BlockPos) -> Option<Vec<Aabb>> {
        None
    }

    fn no_shulkers(_pos: BlockPos) -> Option<Aabb> {
        None
    }

    #[test]
    fn streamed_floor_contacts_stop_motion_and_break_support_ties() {
        let blocks = || world::CollisionBlocks {
            block_at: |pos: BlockPos| {
                BlockState(if pos.y < 0 {
                    mc_bamboo_data::blocks::STONE
                } else {
                    mc_bamboo_data::blocks::AIR
                })
            },
            piston_at: no_pistons,
            shulker_at: no_shulkers,
        };
        let movement = sweep_movement(
            Vec3::new(0.125, -0.08, 0.0),
            Aabb::new(-0.3, 0.0, -0.3, 0.3, 1.8, 0.3),
            0.6,
            true,
            CollisionContext::Empty,
            blocks(),
            &WorldBorder::default(),
        );
        assert_eq!(movement, Vec3::new(0.125, 0.0, 0.0));
        assert_eq!(
            find_supporting_block(
                Vec3::default(),
                Aabb::new(-0.3, -1.0e-6, -0.3, 0.3, 0.0, 0.3),
                CollisionContext::Empty,
                blocks()
            ),
            Some(BlockPos::new(0, -1, 0))
        );
    }

    /// 半砖能迈上去，整块和零台阶高度都不能。
    ///
    /// A slab can be stepped onto. A full block, and a zero step height, cannot.
    #[test]
    fn a_step_climbs_a_slab_and_stops_at_a_full_block() {
        let slab = BlockState(blocks::STONE_SLAB);
        let stone = BlockState(blocks::STONE);
        let air = BlockState(blocks::AIR);
        let movement = Vec3::new(0.5, 0.0, 0.0);
        let bounds = player_box(0.6);
        let at = |state: BlockState| {
            move |pos: BlockPos| {
                if pos == BlockPos::new(1, 0, 0) {
                    state
                } else {
                    air
                }
            }
        };
        let default_border = WorldBorder::default();
        let climbed = sweep_movement(
            movement,
            bounds,
            0.6,
            true,
            context(),
            world::CollisionBlocks {
                block_at: at(slab),
                piston_at: no_pistons,
                shulker_at: no_shulkers,
            },
            &default_border,
        );
        let blocked = sweep_movement(
            movement,
            bounds,
            0.6,
            true,
            context(),
            world::CollisionBlocks {
                block_at: at(stone),
                piston_at: no_pistons,
                shulker_at: no_shulkers,
            },
            &default_border,
        );
        let no_step = sweep_movement(
            movement,
            bounds,
            0.0,
            true,
            context(),
            world::CollisionBlocks {
                block_at: at(slab),
                piston_at: no_pistons,
                shulker_at: no_shulkers,
            },
            &default_border,
        );
        assert!(climbed.y > 0.4, "{climbed:?}");
        assert!(climbed.x > blocked.x, "slab {climbed:?} block {blocked:?}");
        assert_eq!(blocked.y, 0.0);
        assert_eq!(no_step.y, 0.0);
        assert!(no_step.x < climbed.x);
    }
}
