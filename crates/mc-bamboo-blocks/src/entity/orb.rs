//! 经验球，官方 `ExperienceOrb`。
//!
//! 构造时的位置偏移、重力 / 阻力、朝玩家加速、岩浆里的随机位移、每隔 20 刻合并
//! 同值球、6000 刻消失都按官方字节码的顺序。玩家碰到球之后的拾取入口是
//! [`pick_up`]：它只管实体这一侧的 `count` 和消失，经验修补、加经验、发包在
//! 游戏层（`Player.takeXpDelay` 是玩家状态）。
//!
//! The experience orb, vanilla `ExperienceOrb`. Constructor offset, gravity and
//! drag, player attraction, lava movement, 20-tick merging and the 6000-tick
//! lifetime follow the official bytecode. [`pick_up`] is the entity-side half
//! of `playerTouch`: it decrements `count` and discards the orb; item repair,
//! experience and packets live in the game layer, which owns player state.

use mc_bamboo_core::{Axis, BlockPos, Vec3};
use mc_bamboo_data::tags::fluid_tags;

use super::{
    Entity, EntityKind, EntityUid,
    ctx::{BlockView, Command, EntityCtx},
    item::friction,
};
/// `LIFETIME`。
const LIFETIME: i32 = 6000;
/// `ExperienceOrb.getDefaultGravity()`：0.03，不是 `Entity` 的 0.04。
///
/// `ExperienceOrb.getDefaultGravity()`: 0.03, not the `Entity` default of 0.04.
const GRAVITY: f64 = 0.03;
/// `getAirDrag()` 的 `0.98F`。
const AIR_DRAG: f32 = 0.98;
/// `MAX_FOLLOW_DIST` 是 8；官方还用 64 判断已跟随的玩家有没有走远。
const FOLLOW_RANGE: f64 = 8.0;
const FOLLOW_RANGE_SQR: f64 = 64.0;
/// 岩浆里那两个 `0.2F` 差值的字面量，`0.2F` 转 double 之后的值。
const LAVA_Y: f64 = 0.200_000_002_980_232_24;

/// `ExperienceOrb.getExperienceValue`。
pub fn experience_value(amount: i32) -> i32 {
    [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3]
        .into_iter()
        .find(|&value| amount >= value)
        .unwrap_or(1)
}

/// 构造函数的取数和位置偏移，见 `ExperienceOrb(Level, Vec3, Vec3, int)`。
///
/// `motion` 是朝哪个方向推开新生球的向量；官方的 `award` 传 `Vec3.ZERO`，
/// `awardWithDirection` 才传非零值。
///
/// The constructor's draws and positional offset. Vanilla's `award` passes
/// `Vec3.ZERO`; only `awardWithDirection` passes a non-zero `motion`.
pub fn finish_spawn(me: &mut Entity, motion: Vec3) {
    let EntityKind::ExperienceOrb(_) = &me.kind else {
        return;
    };
    me.y_rot = me.random.next_float() * 360.0;
    let mut velocity = Vec3::new(
        (me.random.next_double() * 0.2 - 0.1) * 2.0,
        me.random.next_double() * 0.2 * 2.0,
        (me.random.next_double() * 0.2 - 0.1) * 2.0,
    );
    let dot = motion.x * velocity.x + motion.y * velocity.y + motion.z * velocity.z;
    if motion.length_sqr() > 0.0 && dot < 0.0 {
        velocity = velocity.scale(-1.0);
    }
    let box_ = me.bounding_box();
    let size = (box_.size(Axis::X) + box_.size(Axis::Y) + box_.size(Axis::Z)) / 3.0;
    me.position = me.position.add(motion.normalize().scale(size * 0.5));
    me.old_position = me.position;
    me.delta = velocity;
}

/// `ExperienceOrb.award`：`awardWithDirection(level, pos, Vec3.ZERO, amount)`。
///
/// `ExperienceOrb.award`: `awardWithDirection(level, pos, Vec3.ZERO, amount)`.
pub fn award(world: &mut crate::world::World, position: Vec3, amount: i32) {
    award_with_direction(world, position, Vec3::default(), amount);
}

/// `ExperienceOrb.awardWithDirection`：按 [`experience_value`] 一颗颗拆，每颗先
/// `tryMergeToExisting`（取一次 `level.random.nextInt(40)`，并进 1×1×1 盒子里 ID 余数对得上、
/// 同值、没被移除的第一颗旧球），并不进去才构造新球：实体自己的四个随机数，速度和 `direction`
/// 反向时翻过来，位置沿 `direction` 推出半个尺寸，卡在方块里时 `unstuckIfPossible`。
///
/// `ExperienceOrb.awardWithDirection`: split by [`experience_value`]; each orb first tries
/// `tryMergeToExisting` (one `level.random.nextInt(40)`, merging into the first live orb of
/// the same value in a 1×1×1 box whose id matches modulo 40), and only otherwise builds a
/// new orb: four draws from its own random, the velocity flipped against `direction`, the
/// position pushed half a size along it and `unstuckIfPossible` when inside blocks.
pub fn award_with_direction(
    world: &mut crate::world::World,
    position: Vec3,
    direction: Vec3,
    amount: i32,
) {
    let mut left = amount;
    let mut splits = 0;
    // 这一次刚生成的球当场入表，后面拆出来的球和官方一样能并进去。
    // Orbs spawned by this call enter the table at once, so later ones can merge
    // into them as in vanilla.
    while left > 0 {
        let value = experience_value(left);
        left -= value;
        let orb = try_merge_to_existing(world, position, value).unwrap_or_else(|| {
            let orb = construct(world, position, direction, value);
            world.add_prepared_entity(orb)
        });
        splits += 1;
        // 只有插件给得出这么多。剩下的面额都一样，一次并进最后这颗，不再逐颗查。
        // Only plugins hand out this much. The rest has one value, so it joins the last orb at
        // once instead of being searched for one by one.
        if splits == SPLIT_LIMIT {
            let same = left / value;
            left -= same * value;
            add_count(world, orb, same);
        }
    }
}

/// 一次最多逐颗拆这么多，约 250 万经验。 / Orbs split one by one per award, about 2.5 million experience.
const SPLIT_LIMIT: i32 = 1000;

fn add_count(world: &mut crate::world::World, uid: EntityUid, more: i32) {
    world.with_entity_mut(uid, &mut |entity| {
        if let EntityKind::ExperienceOrb(orb) = &mut entity.kind {
            orb.count = orb.count.saturating_add(more);
            orb.age = 0;
        }
    });
}

/// `level.addFreshEntity(new ExperienceOrb(level, x, y, z, value))`：繁殖、钓鱼和村民交易
/// 直接构造一颗给定值的球，不拆分、不取 `level.random`、不并进旧球。
///
/// `level.addFreshEntity(new ExperienceOrb(level, x, y, z, value))`: breeding, fishing and
/// villager trades build a single orb of the given value directly, without splitting,
/// drawing from `level.random` or merging into an existing orb.
pub fn spawn(world: &mut crate::world::World, position: Vec3, value: i32) -> EntityUid {
    let orb = construct(world, position, Vec3::default(), value);
    world.add_prepared_entity(orb)
}

/// 构造函数 `ExperienceOrb(Level, Vec3, Vec3, int)`：实体自己的四个随机数（[`finish_spawn`]），
/// 速度和 `direction` 反向时翻过来，位置沿 `direction` 推出半个尺寸，`noCollision` 不成立时
/// `unstuckIfPossible`。还没放进世界。
///
/// The `ExperienceOrb(Level, Vec3, Vec3, int)` constructor: the entity's own four draws
/// ([`finish_spawn`]), the velocity flipped against `direction`, the position pushed half a
/// size along it and `unstuckIfPossible` when `noCollision` fails. Not added to the world yet.
fn construct(
    world: &mut crate::world::World,
    position: Vec3,
    direction: Vec3,
    value: i32,
) -> Entity {
    let mut orb = world.prepare_entity(Entity::experience_orb(position, value));
    push_along(&mut orb, direction);
    if !world
        .block_collisions(orb.bounding_box(), orb.collision_context())
        .is_empty()
    {
        unstuck_if_possible(&mut orb, &*world);
    }
    orb
}

/// `ExperienceOrb.tryMergeToExisting`，返回并进的那颗。 / Returns the orb merged into.
fn try_merge_to_existing(
    world: &mut crate::world::World,
    position: Vec3,
    value: i32,
) -> Option<EntityUid> {
    let area = mc_bamboo_core::Aabb::new(
        position.x - 0.5,
        position.y - 0.5,
        position.z - 0.5,
        position.x + 0.5,
        position.y + 0.5,
        position.z + 0.5,
    );
    let roll = world.random().next_int(40);
    // `canMerge(orb, roll, value)`：Java 的 `%` 余数跟被除数同号，但只比是不是 0。
    // `canMerge(orb, roll, value)`: only whether the remainder is zero matters.
    let matches = |uid: EntityUid, orb_value: i32, removed: bool| {
        !removed && (uid - roll) % 40 == 0 && orb_value == value
    };
    let mut target = None;
    world
        .level()
        .for_each_entity_in_section_order(area, &mut |other| {
            if target.is_none()
                && let super::KindPublic::ExperienceOrb { value: orb_value } = other.kind
                && matches(other.uid, orb_value, other.removed)
            {
                target = Some(other.uid);
            }
        });
    if let Some(uid) = target {
        add_count(world, uid, 1);
    }
    target
}

/// 构造函数里跟 `motion` 有关的那一段，在 [`finish_spawn`]（`Vec3.ZERO`）之后补上：速度和
/// `motion` 反向时翻转，位置沿 `motion` 推出半个包围盒平均边长。
///
/// The `motion` part of the constructor, applied after [`finish_spawn`] with `Vec3.ZERO`:
/// flip the velocity when it points against `motion` and push the position half the mean
/// box size along it.
fn push_along(me: &mut Entity, motion: Vec3) {
    if motion.length_sqr() <= 0.0 {
        return;
    }
    let velocity = me.delta;
    let dot = motion.x * velocity.x + motion.y * velocity.y + motion.z * velocity.z;
    if dot < 0.0 {
        me.delta = velocity.scale(-1.0);
    }
    let box_ = me.bounding_box();
    let size = (box_.size(Axis::X) + box_.size(Axis::Y) + box_.size(Axis::Z)) / 3.0;
    me.position = me.position.add(motion.normalize().scale(size * 0.5));
    me.old_position = me.position;
}

/// `ExperienceOrb.unstuckIfPossible(size)`：以碰撞盒中心为首选点，在边长 `size` 的盒子里
/// `findFreePosition`，找得到就挪过去。
///
/// `ExperienceOrb.unstuckIfPossible(size)`: `findFreePosition` within a cube of side `size`
/// around the box centre and move there when found.
fn unstuck_if_possible(me: &mut Entity, view: &dyn BlockView) {
    let box_ = me.bounding_box();
    let size = (box_.size(Axis::X) + box_.size(Axis::Y) + box_.size(Axis::Z)) / 3.0;
    let (width, height) = me.dimensions;
    let center = me
        .position
        .add(Vec3::new(0.0, f64::from(height) / 2.0, 0.0));
    let allowed = mc_bamboo_core::Aabb::new(
        center.x - size / 2.0,
        center.y - size / 2.0,
        center.z - size / 2.0,
        center.x + size / 2.0,
        center.y + size / 2.0,
        center.z + size / 2.0,
    );
    let sizes = [f64::from(width), f64::from(height), f64::from(width)];
    if let Some(free) =
        super::resize::find_free_position(view, me.collision_context(), allowed, center, sizes)
    {
        me.position = free.add(Vec3::new(0.0, -f64::from(height) / 2.0, 0.0));
        me.old_position = me.position;
    }
}

/// 官方 `ExperienceOrb.awardWithDirection` 的拆分：每颗球先取一次
/// `level.random.nextInt(40)`（`tryMergeToExisting`），再按 [`experience_value`] 减掉这一颗的值。
/// 对拍用它重放取数顺序，不必真的生成实体。
///
/// The split inside official `ExperienceOrb.awardWithDirection`: each orb
/// draws one `level.random.nextInt(40)` before its value is subtracted.
/// Oracles replay the draw order without spawning entities.
pub fn award_values<R: crate::random::RandomSource + ?Sized>(random: &R, amount: i32) -> Vec<i32> {
    let mut left = amount;
    let mut values = Vec::new();
    while left > 0 {
        let value = experience_value(left);
        left -= value;
        let _ = random.next_int(40);
        values.push(value);
    }
    values
}

/// 经验球挨打时同步速度，再扣除整型生命值。
/// Mark velocity for sync before reducing an orb's integer health.
pub(crate) fn hurt(
    me: &mut Entity,
    amount: f32,
    bypass: bool,
    source: &super::mob::DamageSource,
) -> bool {
    if super::hooks::rejects_damage(me, source, amount) {
        return false;
    }
    apply_damage(me, amount, bypass)
}

fn apply_damage(me: &mut Entity, amount: f32, bypass: bool) -> bool {
    let EntityKind::ExperienceOrb(orb) = &mut me.kind else {
        return false;
    };
    if me.removed || (orb.invulnerable && !bypass) {
        return false;
    }
    orb.health = (orb.health as f32 - amount) as i32;
    me.removed |= orb.health <= 0;
    me.mark_hurt_sync();
    true
}

/// `ExperienceOrb.tick()`。
pub(crate) fn tick_orb(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::ExperienceOrb(_) = &me.kind else {
        return;
    };
    let (fluid, splash) = me.update_fluid_interaction(ctx.blocks());
    if let Some(splash) = splash {
        me.play_splash(ctx, splash);
    }
    if me.remaining_fire_ticks > 0 {
        if me.remaining_fire_ticks % 20 == 0
            && (me.first_tick || fluid.lava == 0.0)
            && !super::hooks::rejects_environmental_damage(me, super::mob::DamageKind::OnFire, 1.0)
        {
            apply_damage(me, 1.0, false);
        }
        me.remaining_fire_ticks -= 1;
    }
    me.shared_burning = me.remaining_fire_ticks > 0;
    me.first_tick = false;
    // 玩家和合并候选都从上下文抄出来，后面借用只读方块视图时不再碰 `ctx`。
    // Copy players and merge candidates out of the context before the block view is borrowed.
    let mut players = Vec::new();
    ctx.blocks()
        .for_each_player(&mut |player| players.push(*player));
    let merge = if me.tick_count % 20 == 1 {
        let area = me.bounding_box().inflate(0.5, 0.5, 0.5);
        let mut others = Vec::new();
        ctx.for_each_other_uid_in(area, &mut |uid| {
            if (uid - me.id).rem_euclid(40) == 0 {
                others.push(uid);
            }
        });
        others
    } else {
        Vec::new()
    };
    let view = ctx.blocks();
    let collides = !view
        .block_collisions(me.bounding_box(), me.collision_context())
        .is_empty();
    if eye_in_water(me, view) {
        set_underwater_movement(me);
    } else if !collides {
        me.delta = me.delta.add(Vec3::new(0.0, -GRAVITY, 0.0));
    }
    if view
        .fluid_state(me.block_position())
        .is_tagged(fluid_tags::LAVA)
    {
        // 两个 `nextFloat` 之差乘 `0.2F`，y 是固定的 `0.2F` 转 double。
        let x = f64::from((me.random.next_float() - me.random.next_float()) * 0.2_f32);
        let z = f64::from((me.random.next_float() - me.random.next_float()) * 0.2_f32);
        me.delta = Vec3::new(x, LAVA_Y, z);
    }
    follow_nearby_player(me, &players);
    // 没跟着玩家、这一刻开头就卡在方块里、照现在的速度走下去还会撞上时，
    // `moveTowardsClosestSpace(getX(), 盒子中线, getZ())` 朝最近的空面推一把。
    // Not following a player, stuck in blocks at the start of the tick and still colliding
    // along the current velocity: `moveTowardsClosestSpace(getX(), box middle, getZ())`
    // nudges it toward the nearest open face.
    if collides && matches!(&me.kind, EntityKind::ExperienceOrb(orb) if orb.following.is_none()) {
        let view = ctx.blocks();
        let ahead = me.bounding_box().moved(me.delta.x, me.delta.y, me.delta.z);
        if !view
            .block_collisions(ahead, me.collision_context())
            .is_empty()
        {
            me.move_towards_closest_space(view);
        }
    }
    let before_y = me.delta.y;
    let movement = me.delta;
    me.move_entity(ctx, movement);
    me.apply_effects_from_blocks(ctx.blocks()).emit(me, ctx);
    let view = ctx.blocks();
    let mut drag = AIR_DRAG;
    if me.on_ground {
        // `getBlockPosBelowThatAffectsMyMovement` 用 0.999999F 的偏移。
        let below = view.block_state(me.on_pos(view, 0.999999));
        drag *= friction(below);
    }
    me.delta = me.delta.scale(f64::from(drag));
    // 官方的条件是 `beforeY >= -getGravity()` 时不弹；这里只处理弹的那一支。
    if me.vertical_collision_below && before_y < -GRAVITY {
        me.delta = Vec3::new(me.delta.x, -before_y * 0.4, me.delta.z);
    }
    let EntityKind::ExperienceOrb(orb) = &mut me.kind else {
        return;
    };
    orb.age += 1;
    let value = orb.value;
    if orb.age >= LIFETIME {
        me.discard_with_reason(crate::entity::hooks::RemoveReason::Despawn);
    }
    if !merge.is_empty() {
        ctx.emit(
            Command::MergeExperienceOrbs {
                others: merge,
                value,
            },
            me,
        );
    }
}

/// `isEyeInFluid(WATER)`：眼睛那一点的流体。
fn eye_in_water(me: &Entity, view: &dyn BlockView) -> bool {
    let eye = me.position.y + f64::from(me.dimensions.1) * 0.85;
    let pos = BlockPos::containing(Vec3::new(me.position.x, eye, me.position.z));
    let fluid = view.fluid_state(pos);
    fluid.is_tagged(fluid_tags::WATER) && !fluid.is_empty()
}

/// `setUnderwaterMovement()`。
fn set_underwater_movement(me: &mut Entity) {
    let y = me.delta.y;
    let lift = if (y as f32) < 0.06 {
        f64::from(5.0e-4_f32)
    } else {
        0.0
    };
    me.delta = Vec3::new(me.delta.x * 0.99, y + lift, me.delta.z * 0.99);
}

/// `followNearbyPlayer()`：8 格内找最近的非旁观者玩家，按距离加权加速过去。
fn follow_nearby_player(me: &mut Entity, players: &[super::ctx::PlayerView]) {
    let EntityKind::ExperienceOrb(orb) = &me.kind else {
        return;
    };
    let mut following = orb.following;
    if let Some(uid) = following {
        let still = players.iter().any(|player| {
            player.uid == uid
                && !player.spectator
                && player.position.distance_to_sqr(me.position) <= FOLLOW_RANGE_SQR
        });
        if !still {
            following = None;
        }
    }
    if following.is_none() {
        let mut best = f64::MAX;
        for player in players {
            if player.spectator || !player.alive {
                continue;
            }
            let distance = player.position.distance_to_sqr(me.position);
            if distance < best && distance <= FOLLOW_RANGE_SQR {
                best = distance;
                following = Some(player.uid);
            }
        }
    }
    if let Some(uid) = following {
        for player in players {
            if player.uid != uid {
                continue;
            }
            let direction = Vec3::new(
                player.position.x - me.position.x,
                player.position.y + f64::from(player.eye_height) / 2.0 - me.position.y,
                player.position.z - me.position.z,
            );
            let strength = 1.0 - direction.length_sqr().sqrt() / FOLLOW_RANGE;
            me.delta = me
                .delta
                .add(direction.normalize().scale(strength * strength * 0.1));
            break;
        }
    }
    if let EntityKind::ExperienceOrb(orb) = &mut me.kind {
        orb.following = following;
    }
}

/// 落地阶段的合并：把同值候选的 `count` 加进来，对方消失。
pub(crate) fn apply_merge(
    me: &mut Entity,
    others: &[EntityUid],
    value: i32,
    world: &mut crate::world::World,
) {
    let EntityKind::ExperienceOrb(orb) = &mut me.kind else {
        return;
    };
    if orb.value != value {
        return;
    }
    for &uid in others {
        if uid == me.id {
            continue;
        }
        let Some(other) = world.entity(uid) else {
            continue;
        };
        let EntityKind::ExperienceOrb(other_orb) = &other.kind else {
            continue;
        };
        if other.removed || other_orb.value != value {
            continue;
        }
        orb.count += other_orb.count;
        orb.age = orb.age.min(other_orb.age);
        world.remove_entity_with_reason(uid, super::hooks::RemoveReason::Merge);
    }
}

/// `ExperienceOrb.playerTouch` 的实体侧：取走一颗 `count`，返回这一颗的经验值。
/// 计数归零时打上 `discard` 标记；调用方负责 `take_item_entity`、经验修补和加经验。
/// 冷却、`take`、修补都发生在这一侧之前，所以这里不改别的字段。
///
/// The entity side of `ExperienceOrb.playerTouch`: consumes one `count` and
/// returns that orb's value, discarding the entity when the count reaches zero.
/// The caller handles `take_item_entity`, mending and experience; the pickup
/// cooldown and `take` happen before this call.
pub fn pick_up(me: &mut Entity) -> Option<i32> {
    let EntityKind::ExperienceOrb(orb) = &mut me.kind else {
        return None;
    };
    let value = orb.value;
    orb.count -= 1;
    if orb.count == 0 {
        me.discard();
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::blocks;

    use crate::{BlockState, BlockTicks, World, entity::Entity, testing::TestLevel};

    /// 一刻之后的经验球：`stone` 为真时它所在那一格和四周都是石头，只有上面空着。
    ///
    /// The orb after one tick; with `stone` its block and the four sides are stone, only the
    /// block above is open.
    fn ticked(stone: bool) -> (Entity, Entity) {
        let mut level = TestLevel::new();
        if stone {
            for (dx, dz) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                level.set(BlockPos::new(dx, 64, dz), BlockState(blocks::STONE));
            }
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let orb = Entity::experience_orb(Vec3::new(0.5, 64.2, 0.5), 3);
        let uid = world.spawn_entity(orb);
        world.with_entity_mut(uid, &mut |orb| orb.delta = Vec3::default());
        let before = world.entity(uid).expect("经验球在");
        world.tick_one_entity_kept(uid);
        (before, world.entity(uid).expect("经验球还在"))
    }

    /// `ExperienceOrb.tick`：开头就卡在石头里、没跟着玩家、照速度走还会撞上时
    /// `moveTowardsClosestSpace` 取一个 `nextFloat`，朝唯一的空面（上）推
    /// `0.1 + 0.2 × nextFloat`，卡住时不加重力；空地里的球不取这个数。
    ///
    /// `ExperienceOrb.tick`: stuck in stone from the start, following nobody and still
    /// colliding along its velocity, `moveTowardsClosestSpace` draws one `nextFloat` and pushes
    /// `0.1 + 0.2 × nextFloat` toward the only open face (up), with no gravity while stuck; an
    /// orb in open air draws nothing.
    #[test]
    fn a_stuck_orb_moves_towards_the_closest_space() {
        let (before, after) = ticked(true);
        let mut random = before.random;
        let speed = random.next_float() * 0.2 + 0.1;
        assert_eq!(after.random, random);
        assert_eq!((after.delta.x, after.delta.z), (0.0, 0.0));
        let expected = f64::from(speed) * f64::from(0.98_f32);
        assert!((after.delta.y - expected).abs() < 1e-12, "{after:?}");

        let (before, after) = ticked(false);
        assert_eq!(after.random, before.random);
    }

    /// 插件能给到 `i32::MAX`：一点不少，也不逐颗拆几十万次。
    ///
    /// Plugins may award up to `i32::MAX`: nothing is lost, and it is not split hundreds of
    /// thousands of times.
    #[test]
    fn a_huge_award_keeps_its_total_in_few_steps() {
        for amount in [1, 2477, 2_500_000, i32::MAX] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let rolls = world.random().clone();
            super::award(&mut world, Vec3::new(0.5, 64.2, 0.5), amount);
            let ids = world.entity_ids();
            assert!(ids.len() <= 50, "{amount}: {} orbs", ids.len());
            let total: i64 = ids
                .into_iter()
                .map(|id| match &world.entity(id).unwrap().kind {
                    crate::entity::EntityKind::ExperienceOrb(orb) => {
                        i64::from(orb.value) * i64::from(orb.count)
                    }
                    _ => panic!("only orbs"),
                })
                .sum();
            assert_eq!(total, i64::from(amount));
            let mut steps = 0;
            while rolls.seed() != world.random().seed() {
                rolls.next_int(40);
                steps += 1;
                assert!(steps < 1100, "{amount}");
            }
        }
    }
}
