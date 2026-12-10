//! 地上的物品，官方 `ItemEntity`。
//!
//! 构造时的朝向和初速度取实体自己的随机源，不取 `level.random`。调用方如果随后
//! 盖掉速度，那两次 `nextDouble` 仍然要先取掉。重力、摩擦、流体上浮和每 4 tick
//! 跳过移动都按官方的顺序。
//!
//! A ground item, vanilla `ItemEntity`.
//!
//! Facing and the initial velocity come from the entity's own random source, not
//! `level.random`. Callers that overwrite the velocity still draw those two doubles first.

use std::collections::BTreeMap;

use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{
    BlockAncestor, blocks,
    registries::{self, fluid},
    tags::block_tags,
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, cursor::HolderSet, defaults},
    item::ItemStack,
};

use crate::{
    entity::{
        Entity, EntityKind, EntityUid, GroundItem,
        ctx::{BlockView, Command, EntityCtx},
        mob::motion::Splash,
    },
    fluid::Fluid,
    shape::Aabb,
    state::{BlockState, FluidState, SupportType},
    world::World,
};

/// `ItemEntity.LIFETIME`。
const LIFETIME: i32 = 6000;
/// `ItemEntity.INFINITE_PICKUP_DELAY`。
const INFINITE_PICKUP_DELAY: i32 = 32767;
/// `ItemEntity.INFINITE_LIFETIME`。
const INFINITE_LIFETIME: i32 = -32768;
/// `ItemEntity.DEFAULT_HEALTH`。
const DEFAULT_HEALTH: i32 = 5;
/// `ItemEntity` 的默认重力。
const GRAVITY: f64 = 0.04;
/// `Entity.getAirDrag` 的默认值。
const AIR_DRAG: f32 = 0.98;
/// 着地且几乎不动时，`(tickCount + id) % 4 != 0` 的那一拍不移动。
const REST_TICKS: i32 = 4;
/// 水平速度平方不超过这个数才算“几乎不动”。官方写的是 `1.0E-5F`。
const REST_SPEED: f64 = 1.0e-5_f32 as f64;
/// `merge` 写死的上限，不是物品自己的最大堆叠数。
const MERGE_LIMIT: i32 = 64;
/// `ServerExplosion.StackCollector.tryMerge` 传给 `ItemEntity.merge` 的上限。
///
/// The cap `ServerExplosion.StackCollector.tryMerge` passes to `ItemEntity.merge`.
const EXPLOSION_MERGE_LIMIT: i32 = 16;
/// 物品宽高都是 0.25，`popResource` 用高度的一半。
const HALF_ITEM_HEIGHT: f64 = 0.125;
/// `Containers.dropItemStack` 里三个 `triangle` 的展开宽度，官方的字面量。
const DROP_SPREAD: f64 = 0.11485000171139836;
/// 火和灵魂火的伤害。`FireBlock` 是 1，`SoulFireBlock` 是 2。
const FIRE_DAMAGE: f32 = 1.0;
const SOUL_FIRE_DAMAGE: f32 = 2.0;
/// `lavaHurt` 的伤害。
const LAVA_DAMAGE: f32 = 4.0;
/// `CactusBlock.entityInside` 的伤害。
const CACTUS_DAMAGE: f32 = 1.0;
/// 岩浆里点燃 15 秒，火里点燃 8 秒。
const LAVA_FIRE_SECONDS: f32 = 15.0;
const FIRE_SECONDS: f32 = 8.0;

/// 这一拍流体扫描的结果。高度是流体顶面减去实体盒子底，和 `getFluidHeight` 一样。
///
/// One fluid scan; heights are the fluid top minus the box bottom, like `getFluidHeight`.
pub(crate) struct FluidScan {
    pub(crate) water: f64,
    pub(crate) lava: f64,
}

impl GroundItem {
    /// 还没取构造随机数。`roll_velocity` 为真时构造函数还会取两次水平速度。
    ///
    /// Random draws have not happened yet. When `roll_velocity` is set, the constructor
    /// also draws the two horizontal speeds.
    pub fn new(stack: ItemStack, roll_velocity: bool) -> Self {
        Self {
            stack,
            age: 0,
            pickup_delay: 0,
            health: DEFAULT_HEALTH,
            bob_offs: 0.0,
            roll_velocity,
            target: None,
            thrower: None,
            item_destroy_pending: false,
            invulnerable_time: 0,
            silent: false,
        }
    }

    /// `setDefaultPickUpDelay`。
    pub fn set_default_pickup_delay(&mut self) {
        self.pickup_delay = 10;
    }

    /// `setPickUpDelay`。
    pub fn set_pickup_delay(&mut self, delay: i32) {
        self.pickup_delay = delay;
    }
}

impl Entity {
    /// 位置构造函数：`new ItemEntity(level, x, y, z, stack)`。
    ///
    /// 速度的两次 `nextDouble` 在 [`Entities::spawn`](super::Entities::spawn) 分配 ID、
    /// 重设随机源之后才取。
    ///
    /// The two velocity `nextDouble`s are drawn in [`Entities::spawn`](super::Entities::spawn),
    /// after the id is assigned and the random source is reseeded.
    pub fn ground_item(position: Vec3, stack: ItemStack) -> Self {
        Self::new(EntityKind::Item(GroundItem::new(stack, true)), position)
    }

    /// 带速度的构造函数：`new ItemEntity(level, x, y, z, stack, dx, dy, dz)`。
    ///
    /// 不取速度随机数，朝向和 `bobOffs` 仍然取。
    ///
    /// Does not draw the velocity. Facing and `bobOffs` are still drawn.
    pub fn ground_item_with_delta(position: Vec3, stack: ItemStack, delta: Vec3) -> Self {
        let mut entity = Self::new(EntityKind::Item(GroundItem::new(stack, false)), position);
        entity.delta = delta;
        entity
    }

    /// 生物扔出的物品保留扔出者，供拾取进度使用。
    /// Keep the throwing mob's UUID for pickup criteria.
    pub(crate) fn thrown_item(
        position: Vec3,
        stack: ItemStack,
        delta: Vec3,
        thrower: [u8; 16],
    ) -> Self {
        let mut entity = Self::ground_item_with_delta(position, stack, delta);
        if let Some(ground) = entity.ground_mut() {
            ground.thrower = Some(thrower);
        }
        entity
    }

    /// 实体随机源已经按 ID 设好之后，补上构造函数里的取数。
    ///
    /// Draws the constructor's random values once the entity random source has been seeded from the id.
    pub(crate) fn finish_item_random(&mut self) {
        let EntityKind::Item(item) = &self.kind else {
            return;
        };
        let roll_velocity = item.roll_velocity;
        // `bobOffs = nextFloat() * (float)(Math.PI * 2)`，然后 `setYRot(nextFloat() * 360)`。
        // `bobOffs = nextFloat() * (float)(Math.PI * 2)`, then `setYRot(nextFloat() * 360)`.
        let full_turn = (std::f64::consts::PI * 2.0) as f32;
        let bob = self.random.next_float() * full_turn;
        self.y_rot = self.random.next_float() * 360.0;
        if roll_velocity {
            let dx = self.random.next_double() * 0.2 - 0.1;
            let dz = self.random.next_double() * 0.2 - 0.1;
            self.delta = Vec3::new(dx, 0.2, dz);
        }
        if let EntityKind::Item(item) = &mut self.kind {
            item.bob_offs = bob;
        }
    }

    pub fn ground(&self) -> Option<&GroundItem> {
        match &self.kind {
            EntityKind::Item(item) => Some(item),
            _ => None,
        }
    }

    pub fn ground_mut(&mut self) -> Option<&mut GroundItem> {
        match &mut self.kind {
            EntityKind::Item(item) => Some(item),
            _ => None,
        }
    }

    /// `ItemEntity.tick`。调用方已经跑过 `commonTick`（记下旧位置、`tickCount++`）。
    ///
    /// 只读的方块判定走 `blocks`；合并和漏斗吸取走 `ctx.emit`，处理函数直接改自己。
    pub(crate) fn tick_item(me: &mut Entity, ctx: &mut dyn EntityCtx) {
        let empty = me.ground().is_some_and(|item| item.stack.is_empty());
        if empty {
            me.discard();
            return;
        }
        let (scan, fire_hurt, splash) = Self::item_base_tick(me, ctx.blocks());
        // `baseTick` 先 `updateFluidInteraction`（溅水声和 `SPLASH`），再算着火。
        // `baseTick` runs `updateFluidInteraction` (the splash sound and `SPLASH`) before the fire.
        if let Some(splash) = splash {
            me.play_splash(ctx, splash);
        }
        // `baseTick` 里着火掉血时 `hurtServer` 发的 `ENTITY_DAMAGE`，排在 `onDestroyed` 之前。
        // The `ENTITY_DAMAGE` that `hurtServer` posts for burning in `baseTick`, before
        // `onDestroyed`.
        if fire_hurt {
            me.emit_item_damage_event(ctx);
        }
        if me.ground().is_some_and(|item| item.item_destroy_pending) {
            me.item_destroyed(ctx);
        }
        // 这一拍里被岩浆或火丢掉之后，官方仍会把摩擦、年龄和第二次流体扫描做完。
        if let Some(item) = me.ground_mut()
            && item.pickup_delay > 0
            && item.pickup_delay != INFINITE_PICKUP_DELAY
        {
            item.pickup_delay -= 1;
        }
        // 官方在移动前把 `xo/yo/zo` 改成当前位置，盖掉 `commonTick` 记下的旧位置。
        me.old_position = me.position;
        let in_water = me.in_water && scan.water > f64::from(0.1_f32);
        let in_lava = scan.lava > f64::from(0.1_f32);
        if in_water {
            me.set_fluid_movement(f64::from(0.99_f32));
        } else if in_lava {
            me.set_fluid_movement(f64::from(0.95_f32));
        } else {
            // 官方是 `add(0, -g, 0)`：水平分量加 0，把撞墙留下的 `-x * 0 = -0` 变回 `+0`。
            // Vanilla's `add(0, -g, 0)` adds zero horizontally, turning the `-x * 0 = -0` a wall
            // hit leaves back into `+0`.
            me.delta = me.delta.add(Vec3::new(0.0, -GRAVITY, 0.0));
        }

        let no_physics = !block_space_free(ctx.blocks(), me, me.bounding_box().deflated(1.0e-7));
        me.item_no_physics = no_physics;
        if no_physics {
            me.move_towards_closest_space(ctx.blocks());
        }
        let horizontal = me.delta.x * me.delta.x + me.delta.z * me.delta.z;
        let resting = me.on_ground
            && horizontal <= REST_SPEED
            && (me.tick_count + me.id).rem_euclid(REST_TICKS) != 0;
        if resting {
            if !no_physics {
                Self::item_block_effects(me, ctx);
            }
        } else {
            let movement = me.delta;
            if no_physics {
                // `Entity.move` 的 `noPhysics` 分支：直接挪位置、清四个碰撞标志，不做碰撞。
                // The `noPhysics` branch of `Entity.move`: move straight through and clear
                // the four collision flags.
                me.position = me.position.add(movement);
                me.horizontal_collision = false;
                me.vertical_collision = false;
                me.vertical_collision_below = false;
            } else {
                me.move_entity(ctx, movement);
            }
            if !no_physics {
                Self::item_block_effects(me, ctx);
            }
            let mut ground = AIR_DRAG;
            if me.on_ground {
                let below = ctx.blocks().block_state(me.on_pos(ctx.blocks(), 0.999999));
                ground *= friction(below);
            }
            me.delta = me
                .delta
                .multiply(f64::from(ground), f64::from(AIR_DRAG), f64::from(ground));
            if me.on_ground && me.delta.y < 0.0 {
                me.delta.y *= -0.5;
            }
        }
        Self::merge_with_neighbours(me, ctx);
        if let Some(item) = me.ground_mut()
            && item.age != INFINITE_LIFETIME
        {
            item.age += 1;
        }
        // 移动之后再扫一次流体：溅水和水流推力都在这里。
        // The fluid scan again after moving: the splash and the current push.
        let (_, splash) = me.update_fluid_interaction(ctx.blocks());
        if let Some(splash) = splash {
            me.play_splash(ctx, splash);
        }
        let expired = me.ground().is_some_and(|item| item.age >= LIFETIME);
        if expired {
            me.discard();
        }
    }

    /// `baseTick` 里物品会碰到的那一段：流体、着火、掉出世界。
    ///
    /// The part of `baseTick` an item actually reaches: fluid, fire, and falling out of the world.
    ///
    /// 第二个返回值是着火掉血有没有打中（`hurtServer` 返回真），调用方据此发 `ENTITY_DAMAGE`。
    ///
    /// The second value tells whether burning hurt the item (`hurtServer` returned true); the
    /// caller posts `ENTITY_DAMAGE` for it.
    fn item_base_tick(me: &mut Entity, world: &dyn BlockView) -> (FluidScan, bool, Option<Splash>) {
        let first = me.first_tick;
        let mut fire_hurt = false;
        let (scan, splash) = me.update_fluid_interaction(world);
        if me.remaining_fire_ticks > 0 {
            if me.item_fire_immune() {
                me.remaining_fire_ticks = 0;
            } else {
                let in_lava = !first && scan.lava > 0.0;
                if me.remaining_fire_ticks % 20 == 0 && !in_lava {
                    fire_hurt = me.hurt_item(DamageKind::OnFire, 1.0, false);
                }
                if !me.removed {
                    me.remaining_fire_ticks -= 1;
                }
            }
        }
        if me.removed {
            return (scan, fire_hurt, splash);
        }
        if !first && scan.lava > 0.0 {
            me.fall_distance *= 0.5;
        }
        if me.position.y < f64::from(world.min_y() - 64) {
            me.discard();
        }
        me.shared_burning = me.remaining_fire_ticks > 0;
        me.first_tick = false;
        (scan, fire_hurt, splash)
    }

    /// `Entity.applyEffectsFromBlocks` 对掉落物的整段：先记下进来时着没着火和火刻数，再扫格子、
    /// 跑仙人掌 / 火 / 岩浆，之后才是水和细雪排下的 `EXTINGUISH`（细雪先看要不要烧掉），
    /// `isInRain()` 也 `clearFire`；进来时着火、出去不着了就放灭火声（AMBIENT，不看 `Silent`，
    /// 实体随机数两次 `nextFloat`）；最后不着火且火刻数没涨就设成 `-getFireImmuneTicks()`（0）。
    /// 不着火时不查雨。
    ///
    /// The whole of `Entity.applyEffectsFromBlocks` for an item: note whether it burns and its
    /// fire ticks, scan the cells, run the cactus / fire / lava hazards, then the `EXTINGUISH`
    /// that water and powder snow queued (powder snow may melt first), and `isInRain()` clears
    /// the fire too. Burning on entry and not after plays the extinguish sound (AMBIENT, ignoring
    /// `Silent`, two `nextFloat` from the entity random). Last, an item not burning whose fire
    /// ticks did not grow gets `-getFireImmuneTicks()` (0). Rain is only read while burning.
    fn item_block_effects(me: &mut Entity, ctx: &mut dyn EntityCtx) {
        let was_on_fire = me.item_on_fire();
        let fire_before = me.remaining_fire_ticks;
        let mut triggers = me.apply_effects_from_blocks(ctx.blocks());
        let extinguish = triggers.take_item_extinguish();
        triggers.emit(me, ctx);
        Self::item_hazards(me, ctx);
        // `EXTINGUISH` 排在火和岩浆（连同它们的受伤）之后；烧没了就不再往下跑。之前的
        // `runBefore`：还着火、`mobGriefing` 开着就烧掉进过的细雪（物品的 `mayInteract` 恒真）。
        // `EXTINGUISH` comes after fire and lava with their hurts, and not at all once the item
        // burnt up. Its `runBefore` first melts the powder snow entered while the item still burns
        // and `mobGriefing` is on (an item's `mayInteract` is always true).
        if let Some(powder_snow) = extinguish
            && !me.removed
        {
            if me.item_on_fire() && ctx.blocks().block_game_rules().mob_griefing {
                for pos in powder_snow {
                    ctx.emit(Command::MeltPowderSnow { pos }, me);
                }
            }
            me.remaining_fire_ticks = me.remaining_fire_ticks.min(0);
        }
        if me.remaining_fire_ticks > 0 && super::minecart::in_rain(me, ctx.blocks()) {
            me.remaining_fire_ticks = 0;
        }
        let on_fire = me.item_on_fire();
        if was_on_fire && !on_fire {
            let pitch = 1.6 + (me.random.next_float() - me.random.next_float()) * 0.4;
            ctx.emit(
                Command::PlaySound {
                    sound: mc_bamboo_data::sounds::sound_event(
                        "minecraft:entity.generic.extinguish_fire",
                    ),
                    source: mc_bamboo_data::sounds::AMBIENT,
                    position: me.position,
                    volume: 0.7,
                    pitch,
                },
                me,
            );
        }
        if !on_fire && me.remaining_fire_ticks <= fire_before {
            me.remaining_fire_ticks = 0;
        }
    }

    /// `ItemEntity` 的 `isOnFire()`（服务端）：扛不住火且火刻数大于 0。
    ///
    /// `isOnFire()` for an item on the server: not fire-immune and fire ticks above 0.
    fn item_on_fire(&self) -> bool {
        self.remaining_fire_ticks > 0 && !self.item_fire_immune()
    }

    /// `setFluidMovement`。`y < 0.06F` 的比较发生在 float 上。
    ///
    /// `setFluidMovement`. The `y < 0.06F` test happens on a float.
    fn set_fluid_movement(&mut self, multiplier: f64) {
        let y = self.delta.y;
        // `5.0E-4F` 先按 float 取值，再加到 double 的 y 上。
        // `5.0E-4F` is a float, then added to the double y.
        let lift = if (y as f32) < 0.06 {
            f64::from(5.0e-4_f32)
        } else {
            0.0
        };
        self.delta = Vec3::new(
            self.delta.x * multiplier,
            y + lift,
            self.delta.z * multiplier,
        );
    }

    /// `moveTowardsClosestSpace`。卡在实心方块里时朝最近的空面推一把，并取一次 `nextFloat`。
    ///
    /// `moveTowardsClosestSpace`. A nudge toward the nearest open face, plus one `nextFloat`.
    fn move_towards_closest_space(&mut self, world: &dyn BlockView) {
        let y = (self.bounding_box().min_y + self.bounding_box().max_y) / 2.0;
        let pos = BlockPos::containing(Vec3::new(self.position.x, y, self.position.z));
        let delta = Vec3::new(
            self.position.x - f64::from(pos.x),
            y - f64::from(pos.y),
            self.position.z - f64::from(pos.z),
        );
        let order = [
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
            Direction::Up,
        ];
        let mut closest = Direction::Up;
        let mut closest_distance = f64::MAX;
        for direction in order {
            let neighbor = pos.relative(direction);
            if world.block_state(neighbor).is_collision_shape_full_block() {
                continue;
            }
            let component = match direction.axis() {
                Axis::X => delta.x,
                Axis::Y => delta.y,
                Axis::Z => delta.z,
            };
            let oriented = if direction.is_positive() {
                1.0 - component
            } else {
                component
            };
            if oriented < closest_distance {
                closest_distance = oriented;
                closest = direction;
            }
        }
        let speed = self.random.next_float() * 0.2 + 0.1;
        let step = if closest.is_positive() { 1.0 } else { -1.0 };
        let scaled = self.delta.scale(0.75);
        let pushed = f64::from(step * speed);
        self.delta = match closest.axis() {
            Axis::X => Vec3::new(pushed, scaled.y, scaled.z),
            Axis::Y => Vec3::new(scaled.x, pushed, scaled.z),
            Axis::Z => Vec3::new(scaled.x, scaled.y, pushed),
        };
    }

    /// 到了合并周期时收集周围候选，发一条 `MergeWithNeighbours`。
    ///
    /// 候选按 uid 升序，处理函数落地时重新读双方的当前状态再判定。
    fn merge_with_neighbours(me: &mut Entity, ctx: &mut dyn EntityCtx) {
        if !me.is_mergable() {
            return;
        }
        let moved = mth::floor(me.old_position.x) != mth::floor(me.position.x)
            || mth::floor(me.old_position.y) != mth::floor(me.position.y)
            || mth::floor(me.old_position.z) != mth::floor(me.position.z);
        let rate = if moved { 2 } else { 40 };
        if me.tick_count % rate != 0 {
            return;
        }
        let area = me.bounding_box().inflate(0.5, 0.0, 0.5);
        let mut others = Vec::new();
        // 只枚举掉落物；判定借 `with_other` 读同一行，不再整份克隆公开数据。
        // 候选集合、顺序（uid 升序）和按 uid 回查的口径都和以前逐个相同。
        // Enumerate items only and judge them on the borrowed row through `with_other`
        // instead of cloning the public data. Same candidates, same ascending uid order
        // and the same look-up-by-uid rule as before.
        ctx.for_each_other_of_types_in(
            area,
            &[mc_bamboo_data::registries::entity_type::ITEM],
            &mut |other| {
                let uid = other.uid;
                let mut mergeable = false;
                if uid != me.id {
                    ctx.with_other(uid, &mut |other| {
                        mergeable = !other.removed
                            && matches!(other.kind, crate::entity::KindPublic::Item { .. });
                    });
                }
                if mergeable {
                    others.push(uid);
                }
            },
        );
        if !others.is_empty() {
            ctx.emit(Command::MergeWithNeighbours { others }, me);
        }
    }

    fn is_mergable(&self) -> bool {
        let Some(item) = self.ground() else {
            return false;
        };
        !self.removed
            && item.pickup_delay != INFINITE_PICKUP_DELAY
            && item.age != INFINITE_LIFETIME
            && item.age < LIFETIME
            && item.stack.count < item.stack.max_stack_size()
    }

    /// `MergeWithNeighbours` 的处理函数：逐个跑 `tryToMerge`，落地时重新读双方当前状态。
    pub(crate) fn apply_merge_with_neighbours(
        me: &mut Entity,
        others: &[EntityUid],
        world: &mut World,
    ) {
        for &other_id in others {
            if me.removed || !me.is_mergable() {
                break;
            }
            Self::try_merge(me, other_id, world);
        }
    }

    /// `tryToMerge`。数量少的并进数量多的；一样多时并进对方。
    fn try_merge(me: &mut Entity, other_id: EntityUid, world: &mut World) {
        let Some(other) = world.entity(other_id) else {
            return;
        };
        if other.removed || !other.is_mergable() {
            return;
        }
        let (Some(mine), Some(theirs)) = (me.ground(), other.ground()) else {
            return;
        };
        if mine.target != theirs.target || !stacks_can_merge(&mine.stack, &theirs.stack) {
            return;
        }
        let merge_into_other = theirs.stack.count >= mine.stack.count;
        if merge_into_other {
            let mut to_stack = theirs.stack.clone();
            let mut from_stack = mine.stack.clone();
            let to_delay = theirs.pickup_delay;
            let to_age = theirs.age;
            let from_delay = mine.pickup_delay;
            let from_age = mine.age;
            merge_stacks(&mut to_stack, &mut from_stack);
            let delay = to_delay.max(from_delay);
            let age = to_age.min(from_age);
            world.with_entity_mut(other_id, &mut |other| {
                if let Some(other) = other.ground_mut() {
                    other.stack = to_stack.clone();
                    other.pickup_delay = delay;
                    other.age = age;
                }
            });
            if let Some(mine) = me.ground_mut() {
                mine.stack = from_stack.clone();
                if from_stack.is_empty() {
                    me.discard();
                }
            }
        } else {
            let mut to_stack = mine.stack.clone();
            let mut from_stack = theirs.stack.clone();
            let delay = mine.pickup_delay.max(theirs.pickup_delay);
            let age = mine.age.min(theirs.age);
            merge_stacks(&mut to_stack, &mut from_stack);
            if let Some(mine) = me.ground_mut() {
                mine.stack = to_stack;
                mine.pickup_delay = delay;
                mine.age = age;
            }
            let empty = from_stack.is_empty();
            world.with_entity_mut(other_id, &mut |other| {
                if let Some(item) = other.ground_mut() {
                    item.stack = from_stack.clone();
                }
                if empty {
                    other.discard();
                }
            });
        }
    }

    /// 仙人掌、火和岩浆。`noPhysics` 时官方的 `isAffectedByBlocks` 为假，这里也不做。
    ///
    /// Cactus, fire, and lava. Vanilla skips these while `noPhysics` is set.
    fn item_hazards(me: &mut Entity, ctx: &mut dyn EntityCtx) {
        if me.removed {
            return;
        }
        if me.ground().is_some_and(|item| item.item_destroy_pending) {
            me.item_destroyed(ctx);
            return;
        }
        let bounds = me.bounding_box().deflated(1.0e-5);
        let min = BlockPos::new(
            mth::floor(bounds.min_x),
            mth::floor(bounds.min_y),
            mth::floor(bounds.min_z),
        );
        let max = BlockPos::new(
            mth::floor(bounds.max_x),
            mth::floor(bounds.max_y),
            mth::floor(bounds.max_z),
        );
        let mut lava = false;
        let mut fires: Vec<(BlockPos, f32)> = Vec::new();
        let mut cactus = false;
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    let pos = BlockPos::new(x, y, z);
                    let state = ctx.blocks().block_state(pos);
                    if state.is(blocks::CACTUS) {
                        cactus = true;
                    } else if state.is(blocks::SOUL_FIRE) {
                        fires.push((pos, SOUL_FIRE_DAMAGE));
                    } else if state.is(blocks::FIRE) || state.is_a(BlockAncestor::BaseFireBlock) {
                        fires.push((pos, FIRE_DAMAGE));
                    }
                    let fluid_state = state.fluid();
                    if fluid_state.is_tagged(mc_bamboo_data::tags::fluid_tags::LAVA)
                        && fluid_box(ctx.blocks(), pos, fluid_state)
                            .is_some_and(|fluid| bounds.intersects(fluid))
                    {
                        lava = true;
                    }
                }
            }
        }
        if lava {
            me.lava_hurt(ctx);
        }
        if me.removed {
            return;
        }
        for (_, damage) in fires {
            me.fire_ignite();
            if me.removed {
                return;
            }
            me.item_hurt_in_tick(ctx, DamageKind::InFire, damage);
            if me.removed {
                return;
            }
        }
        if cactus {
            me.item_hurt_in_tick(ctx, DamageKind::Cactus, CACTUS_DAMAGE);
        }
        // 漏斗不存在时整段 `entityInside` 什么也不会做。精确和并行两种模式用同一个
        // 只读判定，所以两种模式都不发这条命令，落地阶段省掉一次全格扫描。
        // 这里用和 `suck_touching_item` 完全相同的未缩进包围盒与 y 下界。
        let (hopper_min, hopper_max) = crate::hopper::hopper_cells_touched(me.bounding_box());
        if !me.removed && ctx.blocks().any_hopper_in(hopper_min, hopper_max) {
            ctx.emit(Command::SuckIntoHopper, me);
        }
    }

    /// `Entity.thunderHit`（`ItemEntity` 不覆写）：着火刻数加一，正好变成 0 时点着 8 秒，
    /// 再受 5 点闪电伤害（血量 5，挨一下就碎，除非还在临时无敌里）。
    ///
    /// `Entity.thunderHit` (not overridden by `ItemEntity`): one more fire tick,
    /// eight seconds of fire when that lands on 0, then 5 lightning damage (an
    /// item has 5 health, so it breaks unless temporarily invulnerable).
    ///
    /// 返回闪电伤害有没有打中；打中时调用方发 `ENTITY_DAMAGE`（闪电伤害没有来源实体）。
    ///
    /// Returns whether the lightning damage hit; the caller then posts `ENTITY_DAMAGE`
    /// (lightning damage has no source entity).
    pub(crate) fn thunder_hit_item(&mut self) -> bool {
        self.remaining_fire_ticks = self.remaining_fire_ticks.wrapping_add(1);
        if self.remaining_fire_ticks == 0 {
            self.ignite_for_seconds(8.0);
        }
        self.hurt_item(DamageKind::LightningBolt, 5.0, false)
    }

    /// `BaseFireBlock.fireIgnite`。物品不是 `ServerPlayer`，不会额外取 `level.random`。
    ///
    /// `BaseFireBlock.fireIgnite`. An item is not a `ServerPlayer`, so this draws no `level.random`.
    fn fire_ignite(&mut self) {
        if self.item_fire_immune() {
            return;
        }
        if self.remaining_fire_ticks < 0 {
            self.remaining_fire_ticks += 1;
        }
        if self.remaining_fire_ticks >= 0 {
            self.ignite_for_seconds(FIRE_SECONDS);
        }
    }

    /// `Entity.lavaIgnite` 然后 `lavaHurt`。
    ///
    /// `Entity.lavaIgnite` followed by `lavaHurt`.
    fn lava_hurt(&mut self, ctx: &mut dyn EntityCtx) {
        if self.item_fire_immune() {
            return;
        }
        self.ignite_for_seconds(LAVA_FIRE_SECONDS);
        let hurt = self.item_hurt_in_tick(ctx, DamageKind::Lava, LAVA_DAMAGE);
        let (health, silent) = self
            .ground()
            .map_or((0, false), |item| (item.health, item.silent));
        // `ItemEntity.shouldPlayLavaHurtSound`：烧没了或者每 10 刻一次；静音的物品连音高的随机数
        // 都不取。声音在物品此刻的位置，音源是 `ItemEntity.getSoundSource()` 的 `AMBIENT`。
        // `ItemEntity.shouldPlayLavaHurtSound`: when burnt up or every 10 ticks; a silent item
        // does not even draw the pitch. The sound plays at the item's current position on
        // `ItemEntity.getSoundSource()`'s `AMBIENT`.
        if hurt && (health <= 0 || self.tick_count % 10 == 0) && !silent {
            let pitch = 2.0 + self.random.next_float() * 0.4;
            ctx.emit(
                Command::PlaySound {
                    sound: mc_bamboo_data::sounds::sound_event("minecraft:entity.generic.burn"),
                    source: mc_bamboo_data::sounds::AMBIENT,
                    position: self.position,
                    volume: 0.4,
                    pitch,
                },
                self,
            );
        }
    }

    fn ignite_for_seconds(&mut self, seconds: f32) {
        let ticks = mth::floor(f64::from(seconds * 20.0));
        if self.remaining_fire_ticks < ticks {
            self.remaining_fire_ticks = ticks;
        }
    }

    /// `ItemEntity.hurtServer` 里改自己的那部分：`griefing_blocked` 是
    /// `!mobGriefing && source.getEntity() instanceof Mob`，为真时直接返回假；挨到伤害时
    /// `markHurt`（速度同步一次）、扣血，归零时记下 `onDestroyed` 并 `discard`。
    /// `gameEvent(ENTITY_DAMAGE, source.getEntity())` 由调用方在返回真之后发，
    /// 见 [`Self::item_hurt_in_tick`] 和 [`blast_item`]。
    ///
    /// The self-contained part of `ItemEntity.hurtServer`: `griefing_blocked` is
    /// `!mobGriefing && source.getEntity() instanceof Mob` and returns false at once; a hit
    /// marks hurt (one velocity sync), lowers the health and, at zero, records `onDestroyed`
    /// and discards. The caller posts `gameEvent(ENTITY_DAMAGE, source.getEntity())` after a
    /// true result; see [`Self::item_hurt_in_tick`] and [`blast_item`].
    fn hurt_item(&mut self, kind: DamageKind, damage: f32, griefing_blocked: bool) -> bool {
        let Some(item) = self.ground() else {
            return false;
        };
        if item.invulnerable_time > 0 || griefing_blocked || !can_be_hurt_by(&item.stack, kind) {
            return false;
        }
        self.mark_hurt_sync();
        let health = self.ground().map_or(0, |item| item.health);
        // `(int)(health - damage)`：先按 float 相减，再向零截断。
        // `(int)(health - damage)`: subtract as float, then truncate toward zero.
        let next = (health as f32 - damage) as i32;
        if let Some(item) = self.ground_mut() {
            item.health = next;
            if next <= 0 {
                item.item_destroy_pending = true;
                self.discard();
            }
        }
        true
    }

    /// 物品自己一刻里的受伤（着火、火、仙人掌、岩浆）：[`Self::hurt_item`] 之后在原位发
    /// 没有来源实体的 `ENTITY_DAMAGE`，血量归零时当场 `onDestroyed`（容器内容物原地掉出）。
    /// 返回是否挨到了伤害。
    ///
    /// A hurt inside the item's own tick (burning, fire, cactus, lava): after
    /// [`Self::hurt_item`], post a sourceless `ENTITY_DAMAGE` at the item and, at zero health,
    /// run `onDestroyed` at once (container contents spill in place). Returns whether it hit.
    fn item_hurt_in_tick(
        &mut self,
        ctx: &mut dyn EntityCtx,
        kind: DamageKind,
        damage: f32,
    ) -> bool {
        if !self.hurt_item(kind, damage, false) {
            return false;
        }
        self.emit_item_damage_event(ctx);
        if self.ground().is_some_and(|item| item.item_destroy_pending) {
            self.item_destroyed(ctx);
        }
        true
    }

    /// `ItemEntity.hurtServer` 的 `gameEvent(ENTITY_DAMAGE, source.getEntity())`：自己一刻里的
    /// 伤害都没有来源实体，位置是物品现在的位置。
    ///
    /// The `gameEvent(ENTITY_DAMAGE, source.getEntity())` of `ItemEntity.hurtServer`; hurts in
    /// the item's own tick have no source entity, at the item's current position.
    fn emit_item_damage_event(&mut self, ctx: &mut dyn EntityCtx) {
        ctx.emit(
            Command::GameEvent {
                event: crate::game_event::GameEvent::EntityDamage,
                position: self.position,
                context: crate::game_event::dispatch::EventContext::default(),
            },
            self,
        );
    }

    /// `ItemEntity.hurtServer` 血量归零时的 `ItemStack.onDestroyed`：
    /// 先把物品上容器组件里的内容物原地掉出来，再清空组件，最后 `discard()`。
    /// 摔进虚空走 `Entity.onBelowWorld` 的纯 `discard()`，不会经过这里。
    ///
    /// `ItemStack.onDestroyed` on the fatal damage path: spawn the carried
    /// contents in place, clear the component and discard. Falling out of the
    /// world only discards, so it does not reach this helper.
    pub(crate) fn item_destroyed(&mut self, ctx: &mut dyn EntityCtx) {
        let mut cleared = self
            .ground()
            .map(|item| item.stack.clone())
            .unwrap_or_else(mc_bamboo_protocol::item::ItemStack::empty);
        let (position, dropped) = (self.position, container_destroyed_contents(&mut cleared));
        if let Some(item) = self.ground_mut() {
            item.stack = cleared;
            item.item_destroy_pending = false;
        }
        for stack in dropped {
            ctx.emit(Command::DropItemAtPosition { stack, position }, self);
        }
        self.discard();
    }

    /// `ItemEntity.fireImmune`：物品扛得住 `inFire`，或者实体类型本身免疫（物品不是）。
    ///
    /// `ItemEntity.fireImmune`: the stack resists `inFire`. The item entity type itself is not immune.
    pub(super) fn item_fire_immune(&self) -> bool {
        self.ground()
            .is_some_and(|item| !can_be_hurt_by(&item.stack, DamageKind::InFire))
    }

    /// `Entity.updateFluidInteraction`（`isPushedByFluid()` 为真）：扫流体，碰到水时清摔落距离，
    /// 刚进水且不是第一刻时 `doWaterSplashEffect`（此时速度还没加水流；这些实体都没有控制者，
    /// 音量按自己的速度），记 `wasTouchingWater`，再加水流和岩浆流。溅水的声音和 `SPLASH`
    /// 交给调用方，见 [`Entity::play_splash`]。
    ///
    /// `Entity.updateFluidInteraction` with `isPushedByFluid()` true: scan the fluids, reset
    /// the fall distance in water, run `doWaterSplashEffect` on entering water past the first
    /// tick (before any current is added; none of these entities has a controller, so the
    /// volume follows their own speed), record `wasTouchingWater`, then add the water and lava
    /// currents. The caller plays the splash sound and posts `SPLASH`, see
    /// [`Entity::play_splash`].
    pub(crate) fn update_fluid_interaction(
        &mut self,
        world: &dyn BlockView,
    ) -> (FluidScan, Option<Splash>) {
        let was_touching = self.in_water;
        let scan = scan_fluid(world, self);
        let mut splash = None;
        if scan.heights.water > 0.0 {
            self.fall_distance = 0.0;
            if !was_touching && !self.first_tick {
                splash = Some(super::mob::motion::splash(self, None));
            }
        }
        self.in_water = scan.heights.water > 0.0;
        if scan.heights.water > 0.0 {
            apply_current(self, &scan.water_flow, 0.014);
        }
        if scan.heights.lava > 0.0 {
            apply_current(self, &scan.lava_flow, lava_current_scale(world.dimension()));
        }
        (scan.heights, splash)
    }

    /// 溅水声（`getSoundSource()`：掉落物 AMBIENT，潜影弹 HOSTILE，其余 NEUTRAL；静音的不放）
    /// 和 `SPLASH`。
    ///
    /// The splash sound (`getSoundSource()`: AMBIENT for items, HOSTILE for shulker bullets,
    /// NEUTRAL otherwise; skipped when silent) and `SPLASH`.
    pub(crate) fn play_splash(&mut self, ctx: &mut dyn EntityCtx, splash: Splash) {
        use mc_bamboo_data::sounds;
        let (source, silent) = match &self.kind {
            EntityKind::Item(item) => (sounds::AMBIENT, item.silent),
            EntityKind::ShulkerBullet(_) => (sounds::HOSTILE, false),
            EntityKind::FireworkRocket(firework) => (sounds::NEUTRAL, firework.silent),
            EntityKind::Minecart(cart) => (sounds::NEUTRAL, cart.silent),
            EntityKind::Boat(boat) => (sounds::NEUTRAL, boat.silent),
            _ => (sounds::NEUTRAL, false),
        };
        splash.play(self, ctx, source, silent);
    }

    /// 弹射物的 `baseTick` 流体一段：扫流体、溅水（声音和 `SPLASH` 当场发），返回碰没碰到岩浆。
    ///
    /// The fluid part of a projectile's `baseTick`: scan, splash (sound and `SPLASH` posted on
    /// the spot), and whether lava was touched.
    pub(crate) fn update_projectile_fluid(&mut self, ctx: &mut dyn EntityCtx) -> bool {
        let (scan, splash) = self.update_fluid_interaction(ctx.blocks());
        if let Some(splash) = splash {
            self.play_splash(ctx, splash);
        }
        scan.lava > 0.0
    }
}

/// `Entity.updateFluidHeightAndDoFluidPushing` 里岩浆流推实体的系数：`fast_lava` 的维度
/// （下界）是 0.007，别处是 0.0023333333333333335。
///
/// The lava current scale of `Entity.updateFluidHeightAndDoFluidPushing`: 0.007 where
/// `fast_lava` holds (the Nether), 0.0023333333333333335 elsewhere.
pub(crate) const fn lava_current_scale(
    dimension: &mc_bamboo_data::dimension::DimensionFacts,
) -> f64 {
    if dimension.attributes.fast_lava {
        0.007
    } else {
        0.002_333_333_333_333_333_5
    }
}

struct FluidDetail {
    heights: FluidScan,
    water_flow: Vec3,
    lava_flow: Vec3,
}

/// 伤害种类，对应物品能不能被这一种 `DamageType` 打掉。
///
/// Which `DamageType` is being applied, for `ItemStack.canBeHurtBy`.
#[derive(Clone, Copy)]
enum DamageKind {
    InFire,
    OnFire,
    Lava,
    Cactus,
    LightningBolt,
    Explosion,
}

impl DamageKind {
    fn name(self) -> &'static str {
        match self {
            Self::InFire => "minecraft:in_fire",
            Self::OnFire => "minecraft:on_fire",
            Self::Lava => "minecraft:lava",
            Self::LightningBolt => "minecraft:lightning_bolt",
            Self::Cactus => "minecraft:cactus",
            Self::Explosion => "minecraft:explosion",
        }
    }
}

/// `ItemStack.canBeHurtBy`：带 `damage_resistant` 且类型集合包含这个伤害时不受伤。
///
/// `ItemStack.canBeHurtBy`: a `damage_resistant` set that contains the damage type blocks it.
fn can_be_hurt_by(stack: &ItemStack, kind: DamageKind) -> bool {
    can_be_hurt_by_type(stack, kind.name())
}

/// 同 [`can_be_hurt_by`]，伤害类型按 `minecraft:damage_type` 的名字给。
///
/// Same as [`can_be_hurt_by`], with the damage type given by its `minecraft:damage_type`
/// name.
pub(crate) fn can_be_hurt_by_type(stack: &ItemStack, damage_type: &str) -> bool {
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return true;
    };
    let Some(ComponentValue::DamageResistant(set)) = defaults::resolve(
        stack.item,
        &patch,
        registries::data_component_type::DAMAGE_RESISTANT,
    ) else {
        return true;
    };
    !holder_contains(set, damage_type_id(damage_type))
}

fn holder_contains(set: &HolderSet, id: i32) -> bool {
    match set {
        HolderSet::Ids(ids) => ids.contains(&id),
        HolderSet::Tag(name) => {
            let name = name.trim_start_matches('#');
            mc_bamboo_data::in_tag("minecraft:damage_type", name, id)
        }
    }
}

fn damage_type_id(name: &str) -> i32 {
    mc_bamboo_data::damage_type_id(name).unwrap_or(0)
}

/// `BundleItem.onDestroyed` / `BlockItem.onDestroyed`：容器物品被伤害打掉时，
/// 把 `bundle_contents` / `container` 里的内容物一件件原样掉出来。
///
/// `BundleItem.onDestroyed` and `BlockItem.onDestroyed`: return the contents
/// carried by a destroyed container item, one stack per entry.
pub fn container_destroyed_contents(
    stack: &mut mc_bamboo_protocol::item::ItemStack,
) -> Vec<mc_bamboo_protocol::item::ItemStack> {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};
    use mc_bamboo_protocol::components::{
        ComponentPatch, ComponentValue, bundle, stack::ItemStackTemplate,
    };
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return Vec::new();
    };
    let templates: Vec<ItemStackTemplate> = match patch.get(kinds::BUNDLE_CONTENTS) {
        Some(ComponentValue::BundleContents(items)) => items.clone(),
        _ => match patch.get(kinds::CONTAINER) {
            Some(ComponentValue::Container(slots)) => slots.iter().flatten().cloned().collect(),
            _ => Vec::new(),
        },
    };
    let mut dropped = Vec::new();
    for template in templates {
        let (added, removed) = template.components.to_opaque();
        let item = mc_bamboo_protocol::item::ItemStack {
            item: template.item,
            count: template.count,
            added,
            removed,
            bundle_selected: None,
        };
        if !item.is_empty() && item.item != items::AIR {
            dropped.push(item);
        }
    }
    if !dropped.is_empty() || patch.get(kinds::BUNDLE_CONTENTS).is_some() {
        let _ = bundle::clear_contents_if_container(stack);
    }
    dropped
}

pub(crate) fn friction(state: BlockState) -> f32 {
    if state.is(blocks::ICE) || state.is(blocks::PACKED_ICE) || state.is(blocks::FROSTED_ICE) {
        0.98
    } else if state.is(blocks::BLUE_ICE) {
        0.989
    } else if state.is(blocks::SLIME_BLOCK) {
        0.8
    } else {
        0.6
    }
}

fn block_space_free(world: &dyn BlockView, entity: &Entity, bounds: Aabb) -> bool {
    world
        .block_collisions(bounds, entity.collision_context())
        .is_empty()
}

/// `areMergable`：加起来不超过对方的最大堆叠，而且物品和组件都相同。
///
/// `areMergable`: the combined count fits in the other stack, and the item plus components match.
fn stacks_can_merge(this_stack: &ItemStack, other_stack: &ItemStack) -> bool {
    if other_stack.count + this_stack.count > other_stack.max_stack_size() {
        return false;
    }
    this_stack.is_same_item_same_components(other_stack)
}

/// `ItemEntity.merge`。上限是 64，多出来的留在 `from`。
///
/// `ItemEntity.merge`. The cap is 64; anything past it stays on `from`.
fn merge_stacks(to_stack: &mut ItemStack, from_stack: &mut ItemStack) {
    move_into(to_stack, from_stack, MERGE_LIMIT);
}

/// `ItemEntity.merge`，上限是爆炸收集堆的 16。合并不了时两边都不动。
///
/// `ItemEntity.merge` with the explosion collector's cap of 16. Nothing moves when the stacks
/// cannot merge.
pub(crate) fn merge_explosion(to_stack: &mut ItemStack, from_stack: &mut ItemStack) {
    if !stacks_can_merge(to_stack, from_stack) {
        return;
    }
    move_into(to_stack, from_stack, EXPLOSION_MERGE_LIMIT);
}

fn move_into(to_stack: &mut ItemStack, from_stack: &mut ItemStack, limit: i32) {
    let room = (to_stack.max_stack_size().min(limit) - to_stack.count).max(0);
    let moved = room.min(from_stack.count);
    if moved == 0 {
        return;
    }
    to_stack.count += moved;
    from_stack.count -= moved;
    if from_stack.count <= 0 {
        *from_stack = ItemStack::empty();
    }
}

fn scan_fluid(world: &dyn BlockView, entity: &Entity) -> FluidDetail {
    let empty = FluidDetail {
        heights: FluidScan {
            water: 0.0,
            lava: 0.0,
        },
        water_flow: Vec3::default(),
        lava_flow: Vec3::default(),
    };
    let Some(bounds) = fluid_interaction_box(entity) else {
        return empty;
    };
    let x0 = mth::floor(bounds.min_x);
    let y0 = mth::floor(bounds.min_y);
    let z0 = mth::floor(bounds.min_z);
    let x1 = mth::ceil(bounds.max_x) - 1;
    let y1 = mth::ceil(bounds.max_y) - 1;
    let z1 = mth::ceil(bounds.max_z) - 1;
    if !fluid_area_loaded(world, x0 - 1, y0, z0 - 1, x1 + 1, y1, z1 + 1) {
        return empty;
    }
    let entity_y = entity.bounding_box().min_y;
    let mut heights: BTreeMap<i32, f64> = BTreeMap::new();
    let mut water_flow = Vec3::default();
    let mut lava_flow = Vec3::default();
    let mut water_current_height = 0.0_f64;
    let mut lava_current_height = 0.0_f64;
    let mut water_count = 0;
    let mut lava_count = 0;
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let fluid = world.fluid_state(pos);
                if fluid.is_empty() {
                    continue;
                }
                let top = f64::from(pos.y) + f64::from(world.fluid_height(fluid, pos));
                if top < bounds.min_y {
                    continue;
                }
                let kind = fluid.fluid();
                let submerged = top - entity_y;
                let tracker = heights.entry(kind).or_insert(0.0);
                *tracker = tracker.max(submerged);
                let tracker_height = *tracker;
                let flow = flow_vector(world, pos, fluid);
                if fluid.is_tagged(mc_bamboo_data::tags::fluid_tags::WATER) {
                    water_current_height = water_current_height.max(tracker_height);
                    let scaled = scale_flow(flow, water_current_height);
                    water_flow = water_flow.add(scaled);
                    water_count += 1;
                } else if fluid.is_tagged(mc_bamboo_data::tags::fluid_tags::LAVA) {
                    lava_current_height = lava_current_height.max(tracker_height);
                    let scaled = scale_flow(flow, lava_current_height);
                    lava_flow = lava_flow.add(scaled);
                    lava_count += 1;
                }
            }
        }
    }
    let water = tag_height(&heights, true);
    let lava = tag_height(&heights, false);
    FluidDetail {
        heights: FluidScan { water, lava },
        water_flow: if water_count == 0 {
            Vec3::default()
        } else {
            water_flow
        },
        lava_flow: if lava_count == 0 {
            Vec3::default()
        } else {
            lava_flow
        },
    }
}

fn tag_height(heights: &BTreeMap<i32, f64>, water: bool) -> f64 {
    heights
        .iter()
        .filter(|(kind, _)| {
            let state_is_water = **kind == fluid::WATER || **kind == fluid::FLOWING_WATER;
            if water {
                state_is_water
            } else {
                !state_is_water && **kind != fluid::EMPTY
            }
        })
        .map(|(_, height)| *height)
        .fold(0.0, f64::max)
}

fn scale_flow(flow: Vec3, height: f64) -> Vec3 {
    if height < 0.4 {
        flow.scale(height)
    } else {
        flow
    }
}

pub(crate) fn apply_current(entity: &mut Entity, accumulated: &Vec3, scale: f64) {
    if accumulated.length_sqr() < f64::from(1.0e-5_f32) {
        return;
    }
    let mut impulse = accumulated.normalize().scale(scale);
    let slow = entity.delta.x.abs() < 0.003 && entity.delta.z.abs() < 0.003;
    if slow && impulse.length() < 0.0045000000000000005 {
        impulse = impulse.normalize().scale(0.0045000000000000005);
    }
    entity.delta = entity.delta.add(impulse);
}

fn fluid_interaction_box(entity: &Entity) -> Option<Aabb> {
    Some(entity.bounding_box().deflated(0.001))
}

fn fluid_area_loaded(
    world: &dyn BlockView,
    x0: i32,
    y0: i32,
    z0: i32,
    x1: i32,
    y1: i32,
    z1: i32,
) -> bool {
    let mut x = x0;
    while x <= x1 {
        let mut z = z0;
        while z <= z1 {
            if !world.is_loaded(BlockPos::new(x, y0, z))
                || !world.is_loaded(BlockPos::new(x, y1, z))
            {
                return false;
            }
            z += 16;
        }
        x += 16;
    }
    true
}

/// `FlowingFluid.getFlow`。
///
/// `FlowingFluid.getFlow`.
pub(crate) fn flow_vector(world: &dyn BlockView, pos: BlockPos, fluid: FluidState) -> Vec3 {
    let Some(kind) = Fluid::of(fluid) else {
        return Vec3::default();
    };
    let own = fluid.own_height();
    let mut flow_x = 0.0;
    let mut flow_z = 0.0;
    for direction in Direction::HORIZONTAL {
        let neighbor = pos.relative(direction);
        let neighbour_fluid = world.fluid_state(neighbor);
        if !affects_flow(kind, neighbour_fluid) {
            continue;
        }
        let mut neighbor_height = neighbour_fluid.own_height();
        let mut distance = 0.0_f32;
        if neighbor_height == 0.0 {
            if !world
                .block_state(neighbor)
                .is_tagged(block_tags::BLOCKS_FLUID_FLOW)
            {
                let below = neighbor.below();
                let below_fluid = world.fluid_state(below);
                if affects_flow(kind, below_fluid) {
                    neighbor_height = below_fluid.own_height();
                    if neighbor_height > 0.0 {
                        distance = own - (neighbor_height - 0.8888889);
                    }
                }
            }
        } else if neighbor_height > 0.0 {
            distance = own - neighbor_height;
        }
        if distance != 0.0 {
            let (step_x, _, step_z) = direction.normal();
            flow_x += f64::from(step_x) * f64::from(distance);
            flow_z += f64::from(step_z) * f64::from(distance);
        }
    }
    let mut flow = Vec3::new(flow_x, 0.0, flow_z);
    if fluid.is_falling() {
        for direction in Direction::HORIZONTAL {
            let neighbor = pos.relative(direction);
            if solid_face(world, kind, neighbor, direction)
                || solid_face(world, kind, neighbor.above(), direction)
            {
                flow = flow.normalize().add(Vec3::new(0.0, -6.0, 0.0));
                break;
            }
        }
    }
    flow.normalize()
}

fn affects_flow(kind: Fluid, neighbour: FluidState) -> bool {
    neighbour.is_empty() || Fluid::of(neighbour) == Some(kind)
}

fn solid_face(world: &dyn BlockView, kind: Fluid, pos: BlockPos, direction: Direction) -> bool {
    if Fluid::of(world.fluid_state(pos)) == Some(kind) {
        return false;
    }
    if direction == Direction::Up {
        return true;
    }
    let state = world.block_state(pos);
    if state.is_a(BlockAncestor::IceBlock) {
        return false;
    }
    world.is_face_sturdy(pos, direction, SupportType::Full)
}

pub(crate) fn fluid_box(world: &dyn BlockView, pos: BlockPos, fluid: FluidState) -> Option<Aabb> {
    if fluid.is_empty() {
        return None;
    }
    let height = f64::from(world.fluid_height(fluid, pos));
    if height <= 0.0 {
        return None;
    }
    Some(Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y) + height,
        f64::from(pos.z + 1),
    ))
}

impl World<'_> {
    /// `Block.popResource`。位置的三次 `nextDouble` 无条件取，然后才看 `BLOCK_DROPS`
    /// 和物品是不是空的：私有 `popResource(level, supplier, stack)` 只在
    /// `ServerLevel && !stack.isEmpty() && gameRules.get(BLOCK_DROPS)` 时调 `supplier.get()`，
    /// 也就是物品实体的构造（速度两个 `nextDouble`）、拾取延迟和 `addFreshEntity`。
    ///
    /// `Block.popResource`. Three position `nextDouble`s are always drawn. The private
    /// `popResource(level, supplier, stack)` only calls `supplier.get()` (the ItemEntity
    /// constructor, its two velocity doubles, pickup delay and `addFreshEntity`) when
    /// `ServerLevel && !stack.isEmpty() && gameRules.get(BLOCK_DROPS)`.
    pub fn pop_resource(&mut self, pos: BlockPos, stack: ItemStack) {
        let x = f64::from(pos.x) + 0.5 + self.random().mth_next_double(-0.25, 0.25);
        let y =
            f64::from(pos.y) + 0.5 + self.random().mth_next_double(-0.25, 0.25) - HALF_ITEM_HEIGHT;
        let z = f64::from(pos.z) + 0.5 + self.random().mth_next_double(-0.25, 0.25);
        if self.block_game_rules().block_drops {
            self.spawn_dropped_item(Vec3::new(x, y, z), stack, true, 10);
        }
    }

    /// `Block.popResourceFromFace`。位置和速度的随机数都无条件按面取，
    /// 但只有 `BLOCK_DROPS` 为真且物品非空时才生成实体。
    ///
    /// `Block.popResourceFromFace`. All position and velocity draws happen for the face,
    /// but the entity only spawns when `BLOCK_DROPS` is on and the stack is non-empty.
    pub fn pop_resource_from_face(&mut self, pos: BlockPos, face: Direction, stack: ItemStack) {
        let (step_x, step_y, step_z) = face.normal();
        let random_x = if step_x == 0 {
            Some(self.random().mth_next_double(-0.25, 0.25))
        } else {
            None
        };
        let random_y = if step_y == 0 {
            Some(self.random().mth_next_double(-0.25, 0.25))
        } else {
            None
        };
        let random_z = if step_z == 0 {
            Some(self.random().mth_next_double(-0.25, 0.25))
        } else {
            None
        };
        let delta_x = if step_x == 0 {
            self.random().mth_next_double(-0.1, 0.1)
        } else {
            f64::from(step_x) * 0.1
        };
        let delta_y = if step_y == 0 {
            self.random().mth_next_double(0.0, 0.1)
        } else {
            f64::from(step_y) * 0.1 + 0.1
        };
        let delta_z = if step_z == 0 {
            self.random().mth_next_double(-0.1, 0.1)
        } else {
            f64::from(step_z) * 0.1
        };
        let x = f64::from(pos.x)
            + 0.5
            + random_x.unwrap_or(f64::from(step_x) * (0.5 + HALF_ITEM_HEIGHT));
        let y = f64::from(pos.y)
            + 0.5
            + random_y.unwrap_or(f64::from(step_y) * (0.5 + HALF_ITEM_HEIGHT))
            - HALF_ITEM_HEIGHT;
        let z = f64::from(pos.z)
            + 0.5
            + random_z.unwrap_or(f64::from(step_z) * (0.5 + HALF_ITEM_HEIGHT));
        if self.block_game_rules().block_drops {
            let id = self.spawn_dropped_item(Vec3::new(x, y, z), stack, false, 10);
            self.with_entity_mut(id, &mut |entity| {
                entity.delta = Vec3::new(delta_x, delta_y, delta_z);
            });
        }
    }

    /// `Containers.dropItemStack`。空堆只取掉落点的三个 double。
    ///
    /// `Containers.dropItemStack`. An empty stack only draws the three doubles for the drop point.
    pub fn drop_container_stack(&mut self, x: f64, y: f64, z: f64, mut stack: ItemStack) {
        let width = 0.25_f64;
        let center = 1.0 - width;
        let half = width / 2.0;
        let xo = x.floor() + self.random().next_double() * center + half;
        let yo = y.floor() + self.random().next_double() * center;
        let zo = z.floor() + self.random().next_double() * center + half;
        while !stack.is_empty() {
            let amount = (self.random().next_int(21) + 10).min(stack.count);
            let piece = split_stack(&mut stack, amount);
            let id = self.spawn_dropped_item(Vec3::new(xo, yo, zo), piece, true, 0);
            let delta = Vec3::new(
                self.random().triangle(0.0, DROP_SPREAD),
                self.random().triangle(0.2, DROP_SPREAD),
                self.random().triangle(0.0, DROP_SPREAD),
            );
            self.with_entity_mut(id, &mut |entity| entity.delta = delta);
        }
    }

    /// `DefaultDispenseItemBehavior.spawnItem`，速度随机数由调用方提前取好。
    ///
    /// 官方先算好落点，再取一个 `nextDouble` 和三个 `triangle` 的六个 double，
    /// 然后才 `addFreshEntity`。分两步是为了让注册行为保持原来的取数顺序，
    /// 物品实体仍按这个速度生成。
    ///
    /// `DefaultDispenseItemBehavior.spawnItem` with velocity draws already taken by the caller.
    ///
    /// Vanilla computes the spawn point, draws one `nextDouble` and the six doubles of three
    /// `triangle`s, and only then calls `addFreshEntity`. Splitting the draws from the spawn
    /// keeps the official order for behaviours that draw them without creating an entity.
    pub fn spawn_dispensed_item_with_velocity(
        &mut self,
        stack: ItemStack,
        direction: Direction,
        position: Vec3,
        velocity: Vec3,
    ) {
        if stack.is_empty() {
            return;
        }
        let mut spawn = position;
        spawn.y -= if direction.axis() == Axis::Y {
            0.125
        } else {
            0.15625
        };
        let id = self.spawn_dropped_item(spawn, stack, true, 0);
        self.with_entity_mut(id, &mut |entity| entity.delta = velocity);
    }

    /// `Entity.spawnAtLocation`：用物品自己的随机速度，拾取延迟 10。
    ///
    /// `Entity.spawnAtLocation`: the new item's own random velocity, pickup delay 10.
    pub fn spawn_at_location(&mut self, position: Vec3, stack: ItemStack) -> Option<i32> {
        if stack.is_empty() {
            return None;
        }
        Some(self.spawn_dropped_item(position, stack, true, 10))
    }

    /// `new ItemEntity(level, x, y, z, stack)` 加 `setPickUpDelay(delay)`：
    /// 速度照常随机，位置不偏移。`delay` 为 0 时就是构造后的默认值（哞菇剪下来的蘑菇）。
    ///
    /// `new ItemEntity(level, x, y, z, stack)` with `setPickUpDelay(delay)`:
    /// random velocity, no position offset. A delay of 0 is the constructor default
    /// (sheared mooshroom mushrooms).
    pub(crate) fn spawn_item_with_delay(
        &mut self,
        position: Vec3,
        stack: ItemStack,
        pickup_delay: i32,
    ) -> Option<i32> {
        if stack.is_empty() {
            return None;
        }
        Some(self.spawn_dropped_item(position, stack, true, pickup_delay))
    }

    fn spawn_dropped_item(
        &mut self,
        position: Vec3,
        stack: ItemStack,
        roll_velocity: bool,
        pickup_delay: i32,
    ) -> i32 {
        if stack.is_empty() {
            return 0;
        }
        let entity = if roll_velocity {
            Entity::ground_item(position, stack)
        } else {
            Entity::ground_item_with_delta(position, stack, Vec3::default())
        };
        let id = self.spawn_entity(entity);
        if pickup_delay != 0 {
            self.with_entity_mut(id, &mut |entity| {
                if let Some(item) = entity.ground_mut() {
                    item.set_pickup_delay(pickup_delay);
                }
            });
        }
        id
    }
}

/// 爆炸打物品：`amount` 有值时先走 `ItemEntity.hurtServer` 的全部（[`Entity::hurt_item`]
/// 打中后在物品原位发 `ENTITY_DAMAGE`，来源是伤害的 `getEntity()` 即 `cause`；血量归零时
/// 容器内容物原地掉出，`onDestroyed`），再照 `push(Vec3)` 加上 `push`（还在世界里时）。
/// 两步都只改这一个物品，合在一次借出里做，免得同一行取出放回两次。
/// `griefing_blocked` 见 [`Entity::hurt_item`]。
///
/// A blast against an item: with an `amount`, all of `ItemEntity.hurtServer` first (after
/// [`Entity::hurt_item`] hits, post `ENTITY_DAMAGE` at the item with the damage's
/// `getEntity()` (`cause`) as the source, and spill container contents in place at zero
/// health, `onDestroyed`), then `push(Vec3)` adds `push` while it is still in the world.
/// Both touch only this item, so they share one borrow instead of taking the row out twice.
/// See [`Entity::hurt_item`] for `griefing_blocked`.
pub(crate) fn blast_item(
    world: &mut World,
    uid: crate::entity::EntityUid,
    amount: Option<f32>,
    griefing_blocked: bool,
    cause: Option<crate::entity::EntityUid>,
    push: Option<Vec3>,
) {
    let mut hit_at = None;
    let mut spilled = Vec::new();
    world.with_entity_mut(uid, &mut |entity| {
        if let Some(amount) = amount
            && entity.hurt_item(DamageKind::Explosion, amount, griefing_blocked)
        {
            hit_at = Some(entity.position);
            if let Some(item) = entity.ground_mut()
                && item.item_destroy_pending
            {
                item.item_destroy_pending = false;
                spilled = container_destroyed_contents(&mut item.stack);
            }
        }
        if let Some(push) = push
            && !entity.removed
        {
            entity.delta = entity.delta.add(push);
            entity.mark_pushed();
        }
    });
    let Some(position) = hit_at else {
        return;
    };
    world.game_event_with_entity(
        crate::game_event::GameEvent::EntityDamage,
        position,
        cause,
        None,
    );
    for stack in spilled {
        if !stack.is_empty() {
            world.spawn_entity(Entity::ground_item(position, stack));
        }
    }
}

/// [`seen_percent_of`]：从盒子里取样，看有几条线没被方块挡住（`ServerExplosion.getSeenPercent`）。
///
/// `ServerExplosion.getSeenPercent`: sample a box and count rays that miss blocks.
pub(crate) fn seen_percent_of(
    world: &dyn BlockView,
    center: Vec3,
    bounds: Aabb,
    context: crate::shape::CollisionContext,
) -> f32 {
    let span_x = bounds.max_x - bounds.min_x;
    let span_y = bounds.max_y - bounds.min_y;
    let span_z = bounds.max_z - bounds.min_z;
    let xs = 1.0 / (span_x * 2.0 + 1.0);
    let ys = 1.0 / (span_y * 2.0 + 1.0);
    let zs = 1.0 / (span_z * 2.0 + 1.0);
    if xs < 0.0 || ys < 0.0 || zs < 0.0 {
        return 0.0;
    }
    let x_offset = (1.0 - (1.0 / xs).floor() * xs) / 2.0;
    let z_offset = (1.0 - (1.0 / zs).floor() * zs) / 2.0;
    let mut hits = 0;
    let mut count = 0;
    let mut xx = 0.0;
    while xx <= 1.0 {
        let mut yy = 0.0;
        while yy <= 1.0 {
            let mut zz = 0.0;
            while zz <= 1.0 {
                let x = mth::lerp(xx, bounds.min_x, bounds.max_x);
                let y = mth::lerp(yy, bounds.min_y, bounds.max_y);
                let z = mth::lerp(zz, bounds.min_z, bounds.max_z);
                let from = Vec3::new(x + x_offset, y, z + z_offset);
                if world.clip_collider(from, center, context).is_none() {
                    hits += 1;
                }
                count += 1;
                zz += zs;
            }
            yy += ys;
        }
        xx += xs;
    }
    if count == 0 {
        0.0
    } else {
        hits as f32 / count as f32
    }
}

fn split_stack(stack: &mut ItemStack, amount: i32) -> ItemStack {
    let taken = amount.min(stack.count).max(0);
    let mut piece = stack.clone();
    piece.count = taken;
    stack.count -= taken;
    if stack.count <= 0 {
        *stack = ItemStack::empty();
    }
    piece
}

/// 玩家捡起时用。延迟没到、或者指定了别人，就捡不起来。
///
/// Used when a player tries to pick the item up. A delay, or another owner's id, refuses it.
pub fn can_pick_up(entity: &Entity, player: &[u8; 16]) -> bool {
    let Some(item) = entity.ground() else {
        return false;
    };
    if entity.removed || item.pickup_delay != 0 || item.stack.is_empty() {
        return false;
    }
    item.target.is_none_or(|target| target == *player)
}

/// 捡起之后把剩下的数量写回去。空了就丢掉实体。返回这次动画用的原始数量。
///
/// Writes the leftover count back after a pickup. An empty stack discards the entity.
pub fn take_stack(entity: &mut Entity, stack: ItemStack) -> i32 {
    let original = entity.ground().map(|item| item.stack.count).unwrap_or(0);
    if let Some(item) = entity.ground_mut() {
        if stack.is_empty() {
            // 官方先 `setCount(0)`，空了再 `setCount(orgCount)`，物品种类不变。
            // Vanilla `setCount(0)`s, then `setCount(orgCount)` on the same stack. The item stays.
            item.stack.count = original;
            entity.discard();
        } else {
            item.stack = stack;
        }
    }
    original
}

/// 玩家丢出时盖掉构造速度。构造函数的两次 double 已经在 `spawn` 里取过了。
///
/// Overwrites the constructor velocity after a player throw. Those two doubles were already drawn in `spawn`.
pub fn set_throw_velocity(entity: &mut Entity, delta: Vec3) {
    entity.delta = delta;
    if let Some(item) = entity.ground_mut() {
        item.set_pickup_delay(40);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    use crate::{BlockTicks, LegacyRandom, testing::TestLevel, world::World};

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    /// `Block.popResource`：三次位置 double 无条件取，规则为假时不生成实体。
    #[test]
    fn block_drops_off_still_draws_the_position_offsets() {
        let mut level = TestLevel::new();
        level.rules.block_drops = false;
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.pop_resource(POS, ItemStack::new(items::STONE, 1));
        assert!(world.entity_ids().is_empty());
        assert_eq!(
            world.random().seed(),
            seed_after(|random| {
                for _ in 0..3 {
                    random.next_double();
                }
            })
        );
    }

    /// `BLOCK_DROPS` 为真时生成实体；实体的两次速度 double 用自己的随机源，不动 `level.random`。
    #[test]
    fn block_drops_on_spawns_the_item() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.pop_resource(POS, ItemStack::new(items::STONE, 1));
        assert_eq!(world.entity_ids().len(), 1);
        assert_eq!(
            world.random().seed(),
            seed_after(|random| {
                for _ in 0..3 {
                    random.next_double();
                }
            })
        );
    }

    /// `popResourceFromFace` 的位置与速度随机数按面取，规则为假时只取数不生成实体。
    #[test]
    fn block_drops_off_still_draws_the_face_offsets() {
        use mc_bamboo_core::Direction;

        let mut level = TestLevel::new();
        level.rules.block_drops = false;
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.pop_resource_from_face(POS, Direction::Up, ItemStack::new(items::STONE, 1));
        assert!(world.entity_ids().is_empty());
        // 上面：X/Z 的位置、Y/Z 的速度各两次 `nextDouble`，X 的速度是常量 0。
        assert_eq!(
            world.random().seed(),
            seed_after(|random| {
                for _ in 0..4 {
                    random.next_double();
                }
            })
        );
    }

    #[test]
    fn block_drops_on_spawns_the_face_item() {
        use mc_bamboo_core::Direction;

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.pop_resource_from_face(POS, Direction::Up, ItemStack::new(items::STONE, 1));
        assert_eq!(world.entity_ids().len(), 1);
        assert_eq!(
            world.random().seed(),
            seed_after(|random| {
                for _ in 0..4 {
                    random.next_double();
                }
            })
        );
    }

    /// 侧面：`step_x != 0` 让 X 的位置和速度都不取随机数，Y/Z 的位置和速度都取。
    #[test]
    fn a_horizontal_face_draws_its_own_offsets() {
        use mc_bamboo_core::Direction;

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.pop_resource_from_face(POS, Direction::East, ItemStack::new(items::STONE, 1));
        assert_eq!(world.entity_ids().len(), 1);
        // Y、Z 的位置两次，Y、Z 的速度两次，合计四次。
        assert_eq!(
            world.random().seed(),
            seed_after(|random| {
                for _ in 0..4 {
                    random.next_double();
                }
            })
        );
    }

    /// `ItemEntity.hurtServer` 对岩浆一类自己一刻里的伤害也发 `ENTITY_DAMAGE`：没有来源实体，
    /// 在物品原位。血量 5 挨 4 点剩 1，物品还在。
    ///
    /// `ItemEntity.hurtServer` posts `ENTITY_DAMAGE` for hurts inside the item's own tick such
    /// as lava too: no source entity, at the item. Five health minus four leaves one.
    #[test]
    fn lava_hurt_posts_entity_damage_at_the_item() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::blocks;

        use crate::{entity::Entity, game_event::GameEvent, state::BlockState};

        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::LAVA));
        level.enable_game_event_log();
        let mut ticks = BlockTicks::new();
        let after = {
            let mut world = World::new(&mut level, &mut ticks);
            let id = world.spawn_entity(Entity::ground_item_with_delta(
                Vec3::new(0.5, 64.0, 0.5),
                ItemStack::new(items::STONE, 1),
                Vec3::default(),
            ));
            world.tick_entities();
            world.entity(id).expect("one hit leaves the item alive")
        };
        let damage: Vec<_> = level
            .take_game_event_log()
            .into_iter()
            .filter(|(event, _, _)| *event == GameEvent::EntityDamage)
            .map(|(_, at, context)| (at, context.source_entity))
            .collect();
        assert_eq!(damage, [(after.position, None)]);
        assert_eq!(after.ground().map(|item| item.health), Some(1));
    }

    fn seed_after(draws: impl FnOnce(&LegacyRandom)) -> i64 {
        let random = LegacyRandom::new(0);
        draws(&random);
        random.seed()
    }

    /// `ItemEntity.hurtServer` 在火、仙人掌、闪电和爆炸受伤时发 `ENTITY_DAMAGE`，
    /// 免疫的物品（下界合金抗火）不发。
    ///
    /// `ItemEntity.hurtServer` emits `ENTITY_DAMAGE` for fire, cactus, lightning and
    /// explosion damage, and nothing when the stack is immune (e.g. netherite in fire).
    #[test]
    fn item_damage_emits_entity_damage_unless_immune() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::blocks;

        use crate::{
            BlockState, LevelTables,
            entity::{Entity, explosion::blast_entities_for_test},
            game_event::GameEvent,
        };

        let mut level = TestLevel::new();
        level.game_event_listeners_mut().unwrap().observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        // 仙人掌方块顶面的普通物品受伤发 `ENTITY_DAMAGE`（仙人掌碰撞箱顶面在 1 + 15/16）。
        level.set(BlockPos::new(0, 0, 0), BlockState(blocks::STONE));
        level.set(BlockPos::new(0, 1, 0), BlockState(blocks::CACTUS));
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut entity = Entity::ground_item_with_delta(
                Vec3::new(0.5, 1.94, 0.5),
                ItemStack::new(items::STONE, 1),
                Vec3::default(),
            );
            entity.on_ground = true;
            world.spawn_entity(entity);
            world.tick_entities();
        }
        let observed = std::mem::take(
            level
                .game_event_listeners_mut()
                .unwrap()
                .observed
                .as_mut()
                .unwrap(),
        );
        assert!(
            observed
                .iter()
                .any(|(e, _, ctx)| *e == GameEvent::EntityDamage && ctx.source_entity.is_none()),
            "cactus should emit ENTITY_DAMAGE: {observed:?}"
        );

        // 下界合金锭在火里免疫，不发 `ENTITY_DAMAGE`。
        let mut level = TestLevel::new();
        level.game_event_listeners_mut().unwrap().observed = Some(Vec::new());
        level.set(BlockPos::new(0, 0, 0), BlockState(blocks::STONE));
        level.set(BlockPos::new(0, 1, 0), BlockState(blocks::FIRE));
        {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::ground_item_with_delta(
                Vec3::new(0.5, 1.0, 0.5),
                ItemStack::new(items::NETHERITE_INGOT, 1),
                Vec3::default(),
            );
            world.spawn_entity(entity);
            world.tick_entities();
        }
        let observed = std::mem::take(
            level
                .game_event_listeners_mut()
                .unwrap()
                .observed
                .as_mut()
                .unwrap(),
        );
        assert!(
            !observed
                .iter()
                .any(|(e, _, _)| *e == GameEvent::EntityDamage),
            "fire-immune item must not emit ENTITY_DAMAGE: {observed:?}"
        );

        // 普通物品在火里发 `ENTITY_DAMAGE`。
        {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::ground_item_with_delta(
                Vec3::new(0.5, 1.0, 0.5),
                ItemStack::new(items::STONE, 1),
                Vec3::default(),
            );
            world.spawn_entity(entity);
            world.tick_entities();
        }
        let observed = std::mem::take(
            level
                .game_event_listeners_mut()
                .unwrap()
                .observed
                .as_mut()
                .unwrap(),
        );
        assert!(
            observed
                .iter()
                .any(|(e, _, ctx)| *e == GameEvent::EntityDamage && ctx.source_entity.is_none()),
            "fire should emit ENTITY_DAMAGE: {observed:?}"
        );

        // 爆炸伤到普通物品发 `ENTITY_DAMAGE`。
        {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = Entity::ground_item_with_delta(
                Vec3::new(3.5, 1.0, 0.5),
                ItemStack::new(items::STONE, 1),
                Vec3::default(),
            );
            world.spawn_entity(entity);
            blast_entities_for_test(&mut world, Vec3::new(3.5, 1.0, 0.5), 4.0, false, true);
        }
        let observed = std::mem::take(
            level
                .game_event_listeners_mut()
                .unwrap()
                .observed
                .as_mut()
                .unwrap(),
        );
        assert!(
            observed
                .iter()
                .any(|(e, _, ctx)| *e == GameEvent::EntityDamage && ctx.source_entity.is_none()),
            "explosion should emit ENTITY_DAMAGE on item: {observed:?}"
        );
    }
}
