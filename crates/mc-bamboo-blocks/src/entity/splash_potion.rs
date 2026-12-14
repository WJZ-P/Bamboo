//! 扔出的喷溅药水，官方 `AbstractThrownPotion` → `ThrownSplashPotion`。飞行和鸡蛋同一条
//! `ThrowableProjectile` 物理，只是重力是 0.05；命中时把药水的效果按距离衰减分给周围的
//! 生物和玩家，广播 2002 / 2007 号世界事件后消失。
//!
//! A thrown splash potion, vanilla `AbstractThrownPotion` → `ThrownSplashPotion`. The
//! flight is the same `ThrowableProjectile` physics as an egg with gravity 0.05. On impact
//! the potion's effects are handed to nearby mobs and players with distance falloff, then
//! level event 2002 or 2007 plays and the potion disappears.

use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::registries::mob_effect;
use mc_bamboo_protocol::item::ItemStack;

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    ctx::{BlockView, Command, EntityCtx},
    mob::{DamageKind, DamageSource, effects::EffectInstance},
};
use crate::{Effect, World};

/// `AbstractThrownPotion.SPLASH_RANGE`。
///
/// `AbstractThrownPotion.SPLASH_RANGE`.
pub const SPLASH_RANGE: f64 = 4.0;

/// `AbstractThrownPotion.getDefaultGravity()`。
///
/// `AbstractThrownPotion.getDefaultGravity()`.
const GRAVITY: f64 = 0.05;

/// `AbstractThrownPotion` 的两个子类。
///
/// The two `AbstractThrownPotion` subclasses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PotionVariant {
    /// `ThrownSplashPotion`。
    #[default]
    Splash,
    /// `ThrownLingeringPotion`：落地留一朵区域效果云。
    ///
    /// `ThrownLingeringPotion`: leaves an area effect cloud.
    Lingering,
}

impl PotionVariant {
    /// 扔的是哪种瓶子：滞留药水生成 `ThrownLingeringPotion`，其余是喷溅。
    ///
    /// Which bottle was thrown: a lingering potion makes `ThrownLingeringPotion`.
    pub const fn of_item(item: i32) -> Self {
        if item == mc_bamboo_data::items::LINGERING_POTION {
            Self::Lingering
        } else {
            Self::Splash
        }
    }

    /// 官方实体类型 ID。
    ///
    /// The vanilla entity type id.
    pub const fn entity_type(self) -> i32 {
        match self {
            Self::Splash => mc_bamboo_data::registries::entity_type::SPLASH_POTION,
            Self::Lingering => mc_bamboo_data::registries::entity_type::LINGERING_POTION,
        }
    }

    /// `getDefaultItem()`。
    pub const fn default_item(self) -> i32 {
        match self {
            Self::Splash => mc_bamboo_data::items::SPLASH_POTION,
            Self::Lingering => mc_bamboo_data::items::LINGERING_POTION,
        }
    }
}

/// 喷溅 / 滞留药水自己的字段，和 `ThrownEgg` 一样，只多了药水物品本身。
///
/// The thrown potion fields; like `ThrownEgg` plus the potion item.
#[derive(Debug, Clone, PartialEq)]
pub struct SplashPotion {
    /// 喷溅还是滞留。
    ///
    /// Splash or lingering.
    pub variant: PotionVariant,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    pub item: ItemStack,
    pub x_rot: f32,
    pub no_gravity: bool,
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// 投射物独立保存的破坏谓词。 / The projectile's own saved break predicate.
    pub can_break: Option<Box<mc_bamboo_protocol::components::ComponentValue>>,
    pub(crate) needs_sync: bool,
    sync_velocity: bool,
    /// `Entity.invulnerable`，见 [`super::arrow::Arrow::invulnerable`]。
    /// `Entity.invulnerable`, see [`super::arrow::Arrow::invulnerable`].
    pub invulnerable: bool,
}

impl SplashPotion {
    /// `ThrowableItemProjectile.setItem(stack)`；种类按瓶子定。
    ///
    /// `ThrowableItemProjectile.setItem(stack)`; the variant follows the bottle.
    pub fn new(stack: &ItemStack) -> Self {
        Self {
            variant: PotionVariant::of_item(stack.item),
            owner: None,
            owner_uuid: None,
            item: crate::container::copy_with_count(stack, 1),
            x_rot: 0.0,
            no_gravity: false,
            left_owner: false,
            has_been_shot: false,
            can_break: None,
            needs_sync: false,
            sync_velocity: false,
            invulnerable: false,
        }
    }

    pub(crate) fn public(&self, remaining_fire_ticks: i32) -> SplashPotionPublic {
        SplashPotionPublic {
            variant: self.variant,
            owner: self.owner,
            x_rot: self.x_rot,
            item: self.item.clone(),
            on_fire: remaining_fire_ticks > 0,
            no_gravity: self.no_gravity,
            needs_sync: self.needs_sync,
            sync_velocity: self.sync_velocity,
        }
    }
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, PartialEq)]
pub struct SplashPotionPublic {
    pub variant: PotionVariant,
    pub owner: Option<EntityUid>,
    pub x_rot: f32,
    pub item: ItemStack,
    pub on_fire: bool,
    pub no_gravity: bool,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次投掷的输入：`Projectile.spawnProjectileUsingShoot` 的参数。
///
/// One throw's inputs: the arguments of `Projectile.spawnProjectileUsingShoot`.
#[derive(Debug, Clone, PartialEq)]
pub struct SplashShot {
    pub position: Vec3,
    pub direction: Vec3,
    pub power: f32,
    pub uncertainty: f32,
    pub source_movement: Option<Vec3>,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    pub item: ItemStack,
}

impl Entity {
    /// `new ThrownSplashPotion(level, owner, stack)` 加上主人。
    ///
    /// `new ThrownSplashPotion(level, owner, stack)` plus the owner.
    pub fn thrown_splash_potion(shot: &SplashShot) -> Self {
        let mut potion = SplashPotion::new(&shot.item);
        potion.owner = shot.owner;
        potion.owner_uuid = shot.owner_uuid;
        Self::new(EntityKind::SplashPotion(Box::new(potion)), shot.position)
    }

    /// `Projectile.shoot`。
    ///
    /// `Projectile.shoot`.
    pub fn shoot_splash_potion(&mut self, shot: &SplashShot) {
        let spread = 0.0172275 * f64::from(shot.uncertainty);
        let movement = shot
            .direction
            .normalize()
            .add(Vec3::new(
                self.random.triangle(0.0, spread),
                self.random.triangle(0.0, spread),
                self.random.triangle(0.0, spread),
            ))
            .scale(f64::from(shot.power));
        let EntityKind::SplashPotion(potion) = &mut self.kind else {
            return;
        };
        self.delta = movement;
        potion.needs_sync = true;
        let (yaw, pitch) = super::thrown_egg::rotation(movement);
        self.y_rot = yaw;
        potion.x_rot = pitch;
        if let Some(source) = shot.source_movement {
            self.delta = self.delta.add(source);
        }
    }
}

impl World<'_> {
    /// 生成一瓶扔出的药水：先分配 ID 和种子，再按 `shoot` 取散布。
    ///
    /// Spawns one thrown potion: the id and seed first, then the spread of `shoot`.
    pub fn spawn_splash_shot(&mut self, shot: &SplashShot) -> i32 {
        let mut entity = self.prepare_entity(Entity::thrown_splash_potion(shot));
        entity.shoot_splash_potion(shot);
        self.add_prepared_entity(entity)
    }
}

/// `ThrowableProjectile.tick`，在 `commonTick` 之后。
///
/// `ThrowableProjectile.tick`, after `commonTick`.
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    if !matches!(me.kind, EntityKind::SplashPotion(_)) {
        return;
    }
    if me.first_tick {
        super::thrown_egg::first_tick_bubble_columns(me, ctx);
    }
    let blocks = ctx.blocks();
    let EntityKind::SplashPotion(potion) = &mut me.kind else {
        return;
    };
    potion.needs_sync = false;
    potion.sync_velocity = false;
    if !potion.no_gravity {
        me.delta = me.delta.add(Vec3::new(0.0, -GRAVITY, 0.0));
    }
    let inertia = if me.in_water { 0.8_f32 } else { 0.99_f32 };
    me.delta = me.delta.scale(f64::from(inertia));
    let owner = potion.owner.or_else(|| {
        potion
            .owner_uuid
            .and_then(|uuid| super::arrow::resolve_owner(ctx, uuid))
    });
    let left_owner = potion.left_owner;
    if let EntityKind::SplashPotion(potion) = &mut me.kind {
        potion.owner = owner;
    }
    let hit = find_hit(me, ctx, owner, left_owner).filter(|h| {
        !super::hooks::rejects_hit(me, || {
            (
                match h.target {
                    SplashTarget::Mob(uid)
                    | SplashTarget::Player(uid)
                    | SplashTarget::Other(uid) => Some(uid),
                    SplashTarget::Block => None,
                },
                h.block,
                h.location,
            )
        })
    });
    me.position = hit.map_or_else(|| me.position.add(me.delta), |hit| hit.location);
    update_rotation(me);
    let triggers = me.apply_effects_along(blocks, me.old_position);
    // `super.tick()`（`Projectile.tick`）第一刻发 `PROJECTILE_SHOOT`；`hasBeenShot` 在
    // `base_tick` 里置上，所以先记下来。
    // `super.tick()` (`Projectile.tick`) emits `PROJECTILE_SHOOT` on the first tick;
    // `base_tick` sets `hasBeenShot`, so read it first.
    let first_shot = matches!(&me.kind, EntityKind::SplashPotion(potion) if !potion.has_been_shot);
    check_left_owner(me, ctx, owner);
    triggers.emit(me, ctx);
    let splash = base_tick(me, ctx.blocks());
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    // `super.tick()` 的 `baseTick`：溅水在 `PROJECTILE_SHOOT` 之后。
    // `super.tick()`'s `baseTick`: the splash follows `PROJECTILE_SHOOT`.
    if let Some(splash) = splash {
        me.play_splash(ctx, splash);
    }
    if let Some(hit) = hit
        && !me.removed
    {
        ctx.emit(Command::SplashPotionImpact { hit }, me);
    }
}

/// `Projectile.updateRotation`。
///
/// `Projectile.updateRotation`.
fn update_rotation(me: &mut Entity) {
    let (yaw, pitch) = super::thrown_egg::rotation(me.delta);
    let EntityKind::SplashPotion(potion) = &mut me.kind else {
        return;
    };
    potion.x_rot = super::thrown_egg::lerp_rotation(potion.x_rot, pitch);
    me.y_rot = super::thrown_egg::lerp_rotation(me.y_rot, yaw);
}

/// 一次命中。和鸡蛋的 `EggHit` 一样，只是这个类型由 `ctx` 的命令带走。
///
/// One hit, as for eggs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplashHit {
    target: SplashTarget,
    location: Vec3,
    /// 方块命中时的 `BlockHitResult`（含世界边界）。
    ///
    /// The `BlockHitResult` of a block hit (the world border included).
    block: Option<crate::context::BlockHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplashTarget {
    Block,
    Mob(EntityUid),
    Player(EntityUid),
    /// 非活体：依附实体、载具、TNT、下落方块等。
    ///
    /// Non-living targets: block-attached entities, vehicles, primed TNT, falling blocks, ...
    Other(EntityUid),
}

/// `ProjectileUtil.getHitResultOnMoveVector`。
///
/// `ProjectileUtil.getHitResultOnMoveVector`.
fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<SplashHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let block = super::arrow::clip_including_border(
        blocks,
        from,
        from.add(me.delta),
        me.collision_context(),
    );
    let end = block.map_or_else(|| from.add(me.delta), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(me.delta.x, me.delta.y, me.delta.z)
        .inflated(1.0);
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut nearest = f64::MAX;
    let mut best = None;
    // `canHitEntity`：没离开主人之前不打和主人同一棵骑乘树上的目标。
    // `canHitEntity`: targets in the owner's riding tree are skipped until the potion leaves.
    let tree = super::arrow::OwnerTree::new(ctx, owner, left_owner);
    let mut consider = |bb: Aabb, target: SplashTarget| {
        if let Some(location) = super::arrow::clip_entity(bb.inflated(margin), from, end) {
            let distance = from.distance_to_sqr(location);
            if distance < nearest {
                nearest = distance;
                best = Some(SplashHit {
                    target,
                    location,
                    block: None,
                });
            }
        }
    };
    ctx.for_each_other_in(area, &mut |other| {
        let bb = other.bounding_box();
        if other.removed || !bb.intersects(area) || tree.excludes(ctx, other.uid, other.vehicle) {
            return;
        }
        // `Projectile.canHitEntity` → `canBeHitByProjectile()`。`AbstractThrownPotion` 不覆写
        // `onHitEntity`：非活体（依附实体、载具、TNT 等）只是碎在那儿，滞留云落在它脚下。
        // `Projectile.canHitEntity` → `canBeHitByProjectile()`. `AbstractThrownPotion` does not
        // override `onHitEntity`: a non-living target only breaks the potion, and a lingering
        // cloud lands at its feet.
        match &other.kind {
            KindPublic::Mob(mob) if mob.health > 0.0 => {
                consider(bb, SplashTarget::Mob(other.uid));
            }
            _ if other.is_nonliving_projectile_target() => {
                consider(bb, SplashTarget::Other(other.uid));
            }
            _ => {}
        }
    });
    blocks.for_each_player(&mut |player| {
        let bb = super::arrow::player_box(player);
        if player.alive
            && !player.spectator
            && bb.intersects(area)
            && !tree.excludes(ctx, player.uid, player.combat.vehicle)
        {
            consider(bb, SplashTarget::Player(player.uid));
        }
    });
    best.or_else(|| {
        block.map(|hit| SplashHit {
            target: SplashTarget::Block,
            location: hit.location,
            block: Some(hit),
        })
    })
}

/// `Projectile.checkLeftOwner`。
///
/// `Projectile.checkLeftOwner`.
fn check_left_owner(me: &mut Entity, ctx: &dyn EntityCtx, owner: Option<EntityUid>) {
    let EntityKind::SplashPotion(potion) = &me.kind else {
        return;
    };
    let left = super::arrow::check_left_owner(me, ctx, owner, potion.left_owner);
    if let EntityKind::SplashPotion(potion) = &mut me.kind {
        potion.left_owner = left;
    }
}

/// `Projectile.tick` 的其余部分和 `Entity.baseTick`。
///
/// The rest of `Projectile.tick` and `Entity.baseTick`.
#[must_use]
fn base_tick(me: &mut Entity, blocks: &dyn BlockView) -> Option<super::mob::motion::Splash> {
    let (scan, splash) = me.update_fluid_interaction(blocks);
    let in_lava = scan.lava > 0.0;
    let sync_velocity = me.remaining_fire_ticks > 0
        && me.remaining_fire_ticks % 20 == 0
        && !in_lava
        && !me.kind.projectile_invulnerable();
    if me.remaining_fire_ticks > 0 {
        me.remaining_fire_ticks -= 1;
    }
    if me.position.y < f64::from(blocks.min_y() - 64) {
        me.removed = true;
    }
    me.first_tick = false;
    if let EntityKind::SplashPotion(potion) = &mut me.kind {
        potion.has_been_shot = true;
        potion.sync_velocity = sync_velocity;
    }
    splash
}

/// `AbstractThrownPotion.onHit`：`super.onHit`（方块命中走 `onProjectileHit`，水瓶再浇灭
/// 命中格周围的火），`affectEntitiesAround`（水瓶伤水敏感生物、灭火、给美西螈补水），
/// 有效果时 `onHitAsPotion`（喷溅按距离分效果，滞留留一朵云），再按有没有瞬间效果选
/// 2007 / 2002 和 1054 / 1053 号世界事件，最后消失。官方 `AbstractThrownPotion` 不覆写
/// `onHitEntity`，命中实体时不打额外的 0 点投掷伤害。
///
/// `AbstractThrownPotion.onHit`: `super.onHit` (a block hit runs `onProjectileHit` and water
/// douses fire around the struck cell), `affectEntitiesAround` (water hurts water-sensitive
/// mobs, puts out fire and rehydrates axolotls), `onHitAsPotion` when there are effects
/// (splash hands them out by distance, lingering leaves a cloud), level events 2007/1054 or
/// 2002/1053 depending on instant effects, then discard. Vanilla `AbstractThrownPotion` does
/// not override `onHitEntity`, so there is no extra 0-damage hit.
pub(super) fn impact(me: &mut Entity, world: &mut World<'_>, hit: SplashHit) {
    // `hitTargetOrDeflectSelf`：目标是会弹回投射物的生物（旋风人）时先弹回，不造成
    // 伤害、继续飞行；`SplashPotionImpact` 命令在这刻 tick 末尾处理，随机源状态一致。
    if let SplashTarget::Mob(uid) = hit.target
        && super::arrow::deflect_off_target(me, world, uid)
    {
        return;
    }
    if let SplashTarget::Other(uid) = hit.target {
        super::throwable_hit::redirect(me, world, uid);
    }
    let EntityKind::SplashPotion(potion) = &me.kind else {
        return;
    };
    let owner = potion.owner;
    let variant = potion.variant;
    let stack = potion.item.clone();
    let base = base_potion(&stack);
    use super::hooks::{self, EntityEvent, Subject};
    let hooks = world.level().entity_hooks();
    let bit = match variant {
        PotionVariant::Splash => hooks::SPLASH,
        PotionVariant::Lingering => hooks::LINGERING,
    };
    let refused = hooks.mask & bit != 0
        && hooks.notify(
            Subject::of(me, me.kind.entity_type()),
            match variant {
                PotionVariant::Splash => EntityEvent::Splash(owner, base.unwrap_or(-1)),
                PotionVariant::Lingering => EntityEvent::Lingering(owner, base.unwrap_or(-1)),
            },
        );
    // `super.onHit`：方块命中先 `Projectile.onHitBlock`（→ `onProjectileHit`），再是
    // `AbstractThrownPotion.onHitBlock` 的浇火；两条分支最后都发 `PROJECTILE_LAND`。
    // `super.onHit`: a block hit runs `Projectile.onHitBlock` (→ `onProjectileHit`), then the
    // dousing of `AbstractThrownPotion.onHitBlock`; both branches end with `PROJECTILE_LAND`.
    match hit.block {
        Some(block) => {
            super::throwable_hit::hit_block(me, world, block, owner);
            if !refused && potion_in_tag(base, "minecraft:douses_fire") {
                let relative = block.pos.relative(block.face);
                douse_fire(me, world, relative, owner);
                douse_fire(me, world, relative.relative(block.face.opposite()), owner);
                for direction in mc_bamboo_core::Direction::HORIZONTAL {
                    douse_fire(me, world, relative.relative(direction), owner);
                }
            }
            super::throwable_hit::land_on_block(me, world, block, owner);
        }
        None => super::throwable_hit::land_on_entity(me, world, hit.location, owner),
    }
    if !refused {
        affect_entities_around(me, world, base);
    }
    let (effects, duration_scale) = super::arrow::potion_raw_effects_and_scale(&stack);
    let instant = super::arrow::potion_has_instant(&stack);
    let color = super::arrow::potion_contents_color(&stack);
    let silent = false;
    if !refused && !effects.is_empty() {
        match variant {
            PotionVariant::Splash => {
                let box_now = me.bounding_box();
                let dx = hit.location.x - me.position.x;
                let dy = hit.location.y - me.position.y;
                let dz = hit.location.z - me.position.z;
                let moved = Aabb::new(
                    box_now.min_x + dx,
                    box_now.min_y + dy,
                    box_now.min_z + dz,
                    box_now.max_x + dx,
                    box_now.max_y + dy,
                    box_now.max_z + dz,
                );
                apply_splash(me, world, moved, &effects, duration_scale);
            }
            PotionVariant::Lingering => spawn_lingering_cloud(me, world, hit, &stack, owner),
        }
    }
    let pos = me.block_position();
    world.push_effect(Effect::LevelEvent {
        event: if instant { 2007 } else { 2002 },
        pos,
        data: color,
        except_initiator: false,
    });
    if !silent {
        world.push_effect(Effect::LevelEvent {
            event: if instant { 1054 } else { 1053 },
            pos,
            data: 0,
            except_initiator: false,
        });
    }
    me.removed = true;
}

/// 物品 `potion_contents` 里的基础药水（含物品默认值）。
///
/// The base potion in the item's `potion_contents`, item defaults included.
fn base_potion(stack: &ItemStack) -> Option<i32> {
    use mc_bamboo_protocol::components::{ComponentValue, defaults};

    let patch = stack.patch();
    match defaults::resolve(
        stack.item,
        &patch,
        mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
    ) {
        Some(ComponentValue::PotionContents { potion, .. }) => *potion,
        _ => None,
    }
}

/// `PotionContents.is(tag)`：有基础药水且它在这个药水标签里。
///
/// `PotionContents.is(tag)`: a base potion that is in this potion tag.
fn potion_in_tag(potion: Option<i32>, tag: &str) -> bool {
    potion.is_some_and(|id| mc_bamboo_data::in_tag("minecraft:potion", tag, id))
}

/// `AbstractThrownPotion.douseFire`：火方块直接破坏（不掉落，药水是破坏者）；点着的蜡烛 /
/// 蜡烛蛋糕 `extinguish(null, ...)`；点着的营火发 1009、以主人为源 `CampfireBlock.douse`
/// （`BLOCK_CHANGE`），再熄掉。
///
/// `AbstractThrownPotion.douseFire`: a fire block is destroyed without drops (the potion
/// breaks it); a lit candle or candle cake goes through `extinguish(null, ...)`; a lit
/// campfire gets level event 1009, `CampfireBlock.douse` with the owner as source
/// (`BLOCK_CHANGE`), then is put out.
fn douse_fire(me: &Entity, world: &mut World<'_>, pos: BlockPos, owner: Option<EntityUid>) {
    use crate::state::LIT;
    use mc_bamboo_data::tags::block_tags;

    let state = world.block_state(pos);
    // 世界方块事件（Paper 的 `EntityChangeBlockEvent`，实体是药水）拒绝时这一格不灭。
    // A vetoed change (Paper's `EntityChangeBlockEvent`, the potion as entity) keeps this cell.
    let doused = |world: &World<'_>, proposed: crate::BlockState| {
        !world.vetoes_entity_change(me.id, pos, proposed)
    };
    if state.is_tagged(block_tags::FIRE) {
        if doused(world, world.fluid_state(pos).legacy_block()) {
            world.destroy_block_by(pos, false, 512, Some(me));
        }
    } else if crate::behaviour::misc::candle::is_lit(state) {
        if doused(world, state.with(LIT, false)) {
            crate::behaviour::misc::candle::extinguish(state, world, pos, None);
        }
    } else if state.has(LIT)
        && state.is_tagged(block_tags::CAMPFIRES)
        && state.get(LIT)
        && doused(world, state.with(LIT, false))
    {
        world.level_event(1009, pos, 0);
        let is_player =
            owner.is_some_and(|uid| world.player_views().iter().any(|player| player.uid == uid));
        world.game_event(
            crate::game_event::GameEvent::BlockChange,
            crate::world::block_center_public(pos),
            crate::game_event::dispatch::EventContext {
                source_entity: owner,
                source_player: owner.filter(|_| is_player),
                ..Default::default()
            },
        );
        world.set_block_and_update(pos, state.with(LIT, false));
    }
}

/// `AbstractThrownPotion.affectEntitiesAround`：水瓶对碰撞盒外扩 (4, 2, 4) 里水敏感或着火的
/// 活体，在距离平方小于 16 时打 1 点 `indirectMagic`（水敏感的）、灭火（着火且活着的）；
/// 再给盒子里的美西螈补水。
///
/// `AbstractThrownPotion.affectEntitiesAround`: water hits water-sensitive or burning living
/// entities in the box inflated by (4, 2, 4) within squared distance 16 with one point of
/// `indirectMagic` (sensitive ones) and puts out the burning living ones; then axolotls in
/// the box are rehydrated.
fn affect_entities_around(me: &Entity, world: &mut World<'_>, potion: Option<i32>) {
    let hurts = potion_in_tag(potion, "minecraft:hurts_water_sensitive_entities");
    let extinguishes = potion_in_tag(potion, "minecraft:extinguishes_entities");
    let area = me.bounding_box().inflate(4.0, 2.0, 4.0);
    if hurts || extinguishes {
        // `getEntitiesOfClass(LivingEntity, area, WATER_SENSITIVE_OR_ON_FIRE)`：先收齐名单。
        // `getEntitiesOfClass(LivingEntity, area, WATER_SENSITIVE_OR_ON_FIRE)`: list first.
        let mut mobs = Vec::new();
        world
            .level()
            .for_each_entity_in_section_order(area, &mut |other| {
                if let KindPublic::Mob(mob) = &other.kind
                    && !other.removed
                {
                    mobs.push((other.uid, other.position, mob.mob_type));
                }
            });
        let mut list = Vec::new();
        for (uid, position, mob_type) in mobs {
            // `isOnFire()`：防火的恒假，烈焰人看蓄力位。
            // `isOnFire()`: never for fire-immune types, the charge bit for blazes.
            let on_fire = world.entity(uid).is_some_and(|entity| {
                entity.kind.mob().is_some_and(|mob| {
                    super::mob::living::is_on_fire(entity.remaining_fire_ticks, mob)
                })
            });
            if mob_type.is_sensitive_to_water() || on_fire {
                list.push((uid, position, mob_type));
            }
        }
        let mut players = Vec::new();
        world.level().for_each_player(&mut |player| {
            if super::arrow::player_box(player).intersects(area) {
                players.push((player.uid, player.position));
            }
        });
        let source = indirect_magic_source(me, world);
        for (uid, position, mob_type) in list {
            if me.position.distance_to_sqr(position) >= SPLASH_RANGE * SPLASH_RANGE {
                continue;
            }
            if hurts && mob_type.is_sensitive_to_water() {
                world.hurt_mob(uid, source, 1.0);
            }
            if extinguishes {
                extinguish_mob(world, uid);
            }
        }
        // 玩家不水敏感；着火、活着才由游戏层灭火。
        // Players are not water-sensitive; the game layer puts out a burning, living one.
        if extinguishes {
            for (uid, position) in players {
                if me.position.distance_to_sqr(position) < SPLASH_RANGE * SPLASH_RANGE {
                    world.push_effect(Effect::ExtinguishPlayer { target: uid });
                }
            }
        }
    }
    if potion_in_tag(potion, "minecraft:rehydrates_axolotls") {
        let mut axolotls = Vec::new();
        world
            .level()
            .for_each_entity_in_section_order(area, &mut |other| {
                if let KindPublic::Mob(mob) = &other.kind
                    && mob.mob_type == super::mob::MobType::Axolotl
                    && !other.removed
                {
                    axolotls.push(other.uid);
                }
            });
        for uid in axolotls {
            world.with_entity_mut(uid, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    // `Axolotl.rehydrate`：`min(airSupply + 1800, 6000)`。
                    mob.air_supply = (mob.air_supply + 1800).min(mob.mob_type.max_air_supply());
                }
            });
        }
    }
}

/// `LivingEntity.extinguishFire`（着火、活着才做）：用生物自己的随机源取音高放灭火声，
/// 然后 `clearFire`。
///
/// `LivingEntity.extinguishFire` on a burning, living mob: the extinguish sound with a
/// pitch from the mob's own random, then `clearFire`.
fn extinguish_mob(world: &mut World<'_>, uid: EntityUid) {
    let mut sound = None;
    world.with_entity_mut(uid, &mut |entity| {
        let Some(mob) = entity.kind.mob() else {
            return;
        };
        let alive = mob.health > 0.0 && !entity.removed;
        if !alive || !super::mob::living::is_on_fire(entity.remaining_fire_ticks, mob) {
            return;
        }
        let hostile = mob.mob_type.sound_is_hostile();
        let pitch = 1.6 + (entity.random.next_float() - entity.random.next_float()) * 0.4;
        sound = Some((entity.position, hostile, pitch));
        entity.remaining_fire_ticks = entity.remaining_fire_ticks.min(0);
    });
    if let Some((position, hostile, pitch)) = sound {
        world.play_sound(
            position,
            mc_bamboo_data::sounds::sound_event("minecraft:entity.generic.extinguish_fire"),
            if hostile {
                mc_bamboo_data::sounds::HOSTILE
            } else {
                mc_bamboo_data::sounds::NEUTRAL
            },
            0.7,
            pitch,
            false,
        );
    }
}

/// `ThrownLingeringPotion.onHitAsPotion`：打中实体时云放在被打的实体脚下，否则放在药水
/// 位置；主人是活体才记。
///
/// `ThrownLingeringPotion.onHitAsPotion`: the cloud sits at the struck entity's feet, or at
/// the potion otherwise; the owner is kept only when living.
fn spawn_lingering_cloud(
    me: &Entity,
    world: &mut World<'_>,
    hit: SplashHit,
    stack: &ItemStack,
    owner: Option<EntityUid>,
) {
    let position = match hit.target {
        SplashTarget::Mob(uid) | SplashTarget::Other(uid) => world
            .level()
            .entity_public(uid)
            .map_or(me.position, |public| public.position),
        SplashTarget::Player(uid) => world
            .player_views()
            .iter()
            .find(|player| player.uid == uid)
            .map_or(me.position, |player| player.position),
        SplashTarget::Block => me.position,
    };
    let owner_uuid = match &me.kind {
        EntityKind::SplashPotion(potion) => potion.owner_uuid,
        _ => None,
    };
    let living_owner = super::throwable_hit::owner_is_living(world, owner);
    let (cloud, name) = super::area_effect_cloud::lingering_with_name(
        stack,
        owner.filter(|_| living_owner),
        owner_uuid.filter(|_| living_owner),
    );
    let mut entity = super::area_effect_cloud::entity(position, cloud);
    entity.set_custom_name(name);
    world.spawn_entity(entity);
}

/// `DamageSources.indirectMagic(this, getOwner())`：击退方向用 `position`（`AbstractThrownPotion`
/// 覆写 `calculateHorizontalHurtKnockbackDirection` 为目标位置减药水位置，不取速度向量）。
///
/// `DamageSources.indirectMagic(this, getOwner())`: knockback uses `position` (matching
/// `AbstractThrownPotion.calculateHorizontalHurtKnockbackDirection`, not projectile motion).
fn indirect_magic_source(me: &Entity, world: &World<'_>) -> DamageSource {
    let EntityKind::SplashPotion(potion) = &me.kind else {
        return DamageSource::environment(DamageKind::IndirectMagic);
    };
    let owner_mob = potion
        .owner
        .and_then(|uid| world.level().entity_public(uid));
    let mut owner_player = None;
    if let Some(uid) = potion.owner {
        world.level().for_each_player(&mut |player| {
            if player.uid == uid {
                owner_player = Some(*player);
            }
        });
    }
    DamageSource {
        attacker: owner_mob
            .as_ref()
            .map(|owner| owner.uid)
            .or(owner_player.map(|player| player.uid)),
        direct: Some(me.id),
        attacker_is_player: owner_player.is_some(),
        creative_player: owner_player.is_some_and(|player| player.creative),
        position: Some(me.position),
        projectile_motion: None,
        attacker_uuid: potion.owner_uuid,
        attacker_may_build: true,
        scale_when_non_player: owner_mob
            .as_ref()
            .is_some_and(|owner| matches!(owner.kind, KindPublic::Mob(_))),
        thrown_potion: Some(potion_in_tag(
            base_potion(&potion.item),
            "minecraft:hurts_water_sensitive_entities",
        )),
        ..DamageSource::environment(DamageKind::IndirectMagic)
    }
}

/// `ThrownSplashPotion.onHitAsPotion`：把药水效果按距离分给周围生物和玩家。
///
/// `ThrownSplashPotion.onHitAsPotion`: hand the potion effects to nearby mobs and players
/// with distance falloff.
fn apply_splash(
    me: &Entity,
    world: &mut World<'_>,
    potion_box: Aabb,
    effects: &[EffectInstance],
    duration_scale: f32,
) {
    let area = Aabb::new(
        potion_box.min_x - 4.0,
        potion_box.min_y - 2.0,
        potion_box.min_z - 4.0,
        potion_box.max_x + 4.0,
        potion_box.max_y + 2.0,
        potion_box.max_z + 4.0,
    );
    // `ProjectileUtil.computeMargin(this)`：`clamp((tickCount - 2) / 20.0F, 0.0F, 0.3F)`。
    //
    // `ProjectileUtil.computeMargin(this)`: `clamp((tickCount - 2) / 20.0F, 0.0F, 0.3F)`.
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut mobs = Vec::new();
    world.level().for_each_entity_in(area, &mut |other| {
        if let KindPublic::Mob(mob) = &other.kind
            && !other.removed
            && mob.health > 0.0
        {
            mobs.push((
                other.uid,
                other.bounding_box(),
                mob.mob_type.is_inverted_heal_and_harm(),
            ));
        }
    });
    let mut players = Vec::new();
    world.level().for_each_player(&mut |player| {
        let bounds = super::arrow::player_box(player);
        if player.alive && !player.spectator && bounds.intersects(area) {
            players.push((player.uid, bounds));
        }
    });
    if mobs.is_empty() && players.is_empty() {
        return;
    }
    let source = indirect_magic_source(me, world);
    let owner = source
        .attacker
        .and_then(|uid| world.level().entity_public(uid));
    // `ThrownSplashPotion.onHitAsPotion`：`addEffect(..., getEffectSource())`。
    let effect_source = super::mob::effects::EffectSource::owned(
        me,
        match &me.kind {
            EntityKind::SplashPotion(potion) => potion.owner,
            _ => None,
        },
    );
    for (uid, bounds, inverted) in mobs {
        if let Some(scale) = splash_scale(potion_box, bounds, margin) {
            for effect in effects {
                apply_to_mob(world, uid, inverted, effect, scale, duration_scale, source);
            }
        }
    }
    for (uid, bounds) in players {
        if let Some(scale) = splash_scale(potion_box, bounds, margin) {
            for effect in effects {
                apply_to_player(
                    world,
                    uid,
                    effect,
                    (scale, duration_scale),
                    source,
                    owner.as_ref(),
                    effect_source,
                );
            }
        }
    }
}

/// `potionAabb.distanceToSqr(entity.getBoundingBox().inflate(margin)) < 16` 时的
/// `1.0 - sqrt(dist) / 4.0`。
///
/// `1.0 - sqrt(dist) / 4.0` when the squared distance is below sixteen.
fn splash_scale(potion_box: Aabb, bounds: Aabb, margin: f64) -> Option<f64> {
    let bounds = bounds.inflated(margin);
    let axis = |min_a: f64, max_a: f64, min_b: f64, max_b: f64| {
        (min_a - max_b).max(min_b - max_a).max(0.0)
    };
    let dx = axis(
        potion_box.min_x,
        potion_box.max_x,
        bounds.min_x,
        bounds.max_x,
    );
    let dy = axis(
        potion_box.min_y,
        potion_box.max_y,
        bounds.min_y,
        bounds.max_y,
    );
    let dz = axis(
        potion_box.min_z,
        potion_box.max_z,
        bounds.min_z,
        bounds.max_z,
    );
    let distance = dx * dx + dy * dy + dz * dz;
    (distance < SPLASH_RANGE * SPLASH_RANGE).then(|| 1.0 - distance.sqrt() / SPLASH_RANGE)
}

/// `ThrownSplashPotion.onHitAsPotion` 的生物分支：`HealOrHarmMobEffect.applyInstantaneousEffect`
/// 按 `(int)(scale * base + 0.5)` 取整并反转亡灵，其余效果按 `scale * duration * durationScale + 0.5`
/// 截断，20 刻以内（`endsWithin(20)`）不挂。
///
/// The mob branch of `ThrownSplashPotion.onHitAsPotion`: `HealOrHarmMobEffect` rounds
/// `(int)(scale * base + 0.5)` and inverts undead; other effects scale duration with
/// `scale * duration * durationScale + 0.5` and skip durations within twenty ticks.
pub(super) fn apply_to_mob(
    world: &mut World<'_>,
    uid: EntityUid,
    inverted: bool,
    effect: &EffectInstance,
    scale: f64,
    duration_scale: f32,
    source: DamageSource,
) {
    if effect.effect == mob_effect::INSTANT_HEALTH || effect.effect == mob_effect::INSTANT_DAMAGE {
        let is_harm = effect.effect == mob_effect::INSTANT_DAMAGE;
        if is_harm == inverted {
            let amount = (scale * f64::from(4i32 << effect.amplifier) + 0.5) as i32 as f32;
            world.with_entity_mut(uid, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut()
                    && mob.health > 0.0
                {
                    let max = mob
                        .attributes
                        .value(mc_bamboo_data::registries::attribute::MAX_HEALTH)
                        as f32;
                    mob.health = (mob.health + amount).min(max);
                }
            });
        } else {
            let amount = (scale * f64::from(6i32 << effect.amplifier) + 0.5) as i32 as f32;
            world.hurt_mob(uid, source, amount);
        }
        return;
    }
    let duration = scaled_splash_duration(effect, scale, duration_scale);
    if !effect.is_infinite() && duration <= 20 {
        return;
    }
    let instance = EffectInstance::with_flags(
        effect.effect,
        duration,
        effect.amplifier,
        effect.ambient,
        effect.visible,
    );
    world.give_mob_effect(uid, instance);
}

/// 玩家身上的同一套结算：瞬时治疗走 `heal_player`，瞬时伤害按 `indirectMagic` 走
/// `hurt_player_from_mob`，其余效果按距离缩放后挂上。
///
/// The same resolution for players: instant health heals by the scaled integer amount,
/// instant damage hurts with `indirectMagic`, and non-instant effects scale duration.
pub(super) fn apply_to_player(
    world: &mut World<'_>,
    uid: EntityUid,
    effect: &EffectInstance,
    (scale, duration_scale): (f64, f32),
    source: DamageSource,
    owner: Option<&super::EntityPublic>,
    effect_source: super::mob::effects::EffectSource,
) {
    if effect.effect == mob_effect::INSTANT_HEALTH {
        let amount = (scale * f64::from(4i32 << effect.amplifier) + 0.5) as i32 as f32;
        world.heal_player(uid, amount);
        return;
    }
    if effect.effect == mob_effect::INSTANT_DAMAGE {
        let amount = (scale * f64::from(6i32 << effect.amplifier) + 0.5) as i32 as f32;
        world.hurt_player_from_mob(uid, source, amount, owner);
        return;
    }
    let duration = scaled_splash_duration(effect, scale, duration_scale);
    if !effect.is_infinite() && duration <= 20 {
        return;
    }
    world.give_player_effect_from(
        uid,
        EffectInstance::with_flags(
            effect.effect,
            duration,
            effect.amplifier,
            effect.ambient,
            effect.visible,
        ),
        Some(effect_source),
    );
}

/// `MobEffectInstance.mapDuration(d -> (int)(scale * d * durationScale + 0.5))`。
///
/// `MobEffectInstance.mapDuration(d -> (int)(scale * d * durationScale + 0.5))`.
fn scaled_splash_duration(effect: &EffectInstance, scale: f64, duration_scale: f32) -> i32 {
    if effect.is_infinite() {
        crate::entity::mob::effects::INFINITE
    } else {
        (scale * f64::from(effect.duration) * f64::from(duration_scale) + 0.5) as i32
    }
}
