//! 扔出的鸡蛋，官方 `ThrownEgg`（`ThrowableItemProjectile` → `ThrowableProjectile` →
//! `Projectile`）。飞行每刻先重力后阻力，再沿速度找方块和实体命中；命中时打目标 0 点
//! `thrown` 伤害，按鸡蛋自己的随机源 1/8 孵小鸡（其中 1/32 孵四只），广播实体事件 3 后消失。
//!
//! A thrown egg, vanilla `ThrownEgg`. Each tick applies gravity then drag, looks for
//! block and entity hits along the velocity, and on impact deals 0 `thrown` damage,
//! hatches chicks with the egg's own random (1/8, and 1/32 of those hatch four), then
//! broadcasts entity event 3 and disappears.

use mc_bamboo_core::{Aabb, Vec3, mth};
use mc_bamboo_data::{registries::data_component_type as kinds, sounds};
use mc_bamboo_protocol::components::{ComponentValue, defaults};
use mc_bamboo_protocol::item::ItemStack;

use super::ctx::{BlockView, Command, EntityCtx};
use super::mob::{DamageKind, DamageSource, MobType};
use super::{Entity, EntityKind, EntityUid, KindPublic};
use crate::World;

/// `ThrowableItemProjectile` 的具体种类。
///
/// 鸡蛋、雪球、末影珍珠和附魔之瓶共用这里的飞行、同步和存档结构，只有 `onHit*`
/// 的效果不同；以后那几种也接到这里，不再各起一套。
///
/// The concrete kind of a vanilla `ThrowableItemProjectile`. Eggs, snowballs,
/// ender pearls and experience bottles share this flight, sync and archive
/// structure; only `onHit*` differs. Future throwables plug in here too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThrowableKind {
    #[default]
    Egg,
    Snowball,
    /// `ThrownEnderpearl`：飞行共用这里，命中改成传送主人。
    ///
    /// `ThrownEnderpearl`: shared flight, teleport the owner on impact.
    EnderPearl,
    /// `ThrownExperienceBottle`：重力 0.07，命中时撒经验球。
    ///
    /// `ThrownExperienceBottle`: gravity 0.07, scatters experience orbs on impact.
    ExperienceBottle,
}

impl ThrowableKind {
    /// `add_entity` / 存档里的官方实体类型 ID。
    pub const fn entity_type(self) -> i32 {
        match self {
            Self::Egg => mc_bamboo_data::registries::entity_type::EGG,
            Self::Snowball => mc_bamboo_data::registries::entity_type::SNOWBALL,
            Self::EnderPearl => mc_bamboo_data::registries::entity_type::ENDER_PEARL,
            Self::ExperienceBottle => mc_bamboo_data::registries::entity_type::EXPERIENCE_BOTTLE,
        }
    }

    /// `getDefaultItem()`：读不到 `Item` 时给对应种类的默认物品。
    ///
    /// `getDefaultItem()`: the default item when `Item` cannot be read.
    pub const fn default_item(self) -> i32 {
        match self {
            Self::Egg => mc_bamboo_data::items::EGG,
            Self::Snowball => mc_bamboo_data::items::SNOWBALL,
            Self::EnderPearl => mc_bamboo_data::items::ENDER_PEARL,
            Self::ExperienceBottle => mc_bamboo_data::items::EXPERIENCE_BOTTLE,
        }
    }

    /// `getDefaultGravity()`：`ThrowableItemProjectile` 是 0.03，附魔之瓶覆写成 0.07。
    ///
    /// `getDefaultGravity()`: 0.03 for `ThrowableItemProjectile`, 0.07 for experience bottles.
    pub const fn gravity(self) -> f64 {
        match self {
            Self::ExperienceBottle => 0.07,
            Self::Egg | Self::Snowball | Self::EnderPearl => 0.03,
        }
    }
}

/// `ThrownEgg` 自己的字段，加上 `Projectile` 里的主人和标志。
///
/// 结构对应官方 `ThrowableItemProjectile`；`kind` 选 `onHit*` 的具体子类。
/// 鸡蛋原来的行为在 [`ThrowableKind::Egg`] 下逐位不变。
///
/// The `ThrownEgg` fields plus the owner and flags from `Projectile`.
/// The structure models vanilla `ThrowableItemProjectile`; `kind` picks the
/// `onHit*` subclass. Eggs keep their exact old behaviour under
/// [`ThrowableKind::Egg`].
#[derive(Debug, Clone, PartialEq)]
pub struct ThrownEgg {
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    ticket_timer: i32,
    /// `DATA_ITEM_STACK`：`setItem` 存的是数量为 1 的拷贝。
    ///
    /// `DATA_ITEM_STACK`: `setItem` stores a copy with count 1.
    pub item: ItemStack,
    pub kind: ThrowableKind,
    pub x_rot: f32,
    pub no_gravity: bool,
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// 投射物独立保存的破坏谓词。 / The projectile's own saved break predicate.
    pub can_break: Option<Box<mc_bamboo_protocol::components::ComponentValue>>,
    pub(crate) needs_sync: bool,
    sync_velocity: bool,
    /// 这一刻命中后广播了实体事件 3（碎蛋粒子），等同步层取走。
    ///
    /// Entity event 3 (the shell particles) was broadcast on impact this tick.
    cracked: bool,
    /// `Entity.invulnerable`，见 [`super::arrow::Arrow::invulnerable`]。
    /// `Entity.invulnerable`, see [`super::arrow::Arrow::invulnerable`].
    pub invulnerable: bool,
}

impl ThrownEgg {
    /// `ThrowableItemProjectile.setItem(stack)`。鸡蛋是缺省种类。
    pub fn new(stack: &ItemStack) -> Self {
        Self::with_kind(stack, ThrowableKind::Egg)
    }

    /// 按投掷物子类构造；`EggShot::projectile` 决定是哪一种。
    pub fn with_kind(stack: &ItemStack, kind: ThrowableKind) -> Self {
        Self {
            owner: None,
            owner_uuid: None,
            ticket_timer: 0,
            item: crate::container::copy_with_count(stack, 1),
            kind,
            x_rot: 0.0,
            no_gravity: false,
            left_owner: false,
            has_been_shot: false,
            can_break: None,
            needs_sync: false,
            sync_velocity: false,
            cracked: false,
            invulnerable: false,
        }
    }

    /// 命中后广播过实体事件 3，还没被同步层取走。
    ///
    /// Entity event 3 was broadcast on impact and not yet taken.
    pub(crate) const fn is_cracked(&self) -> bool {
        self.cracked
    }

    pub(crate) fn public(&self, remaining_fire_ticks: i32) -> EggPublic {
        EggPublic {
            owner: self.owner,
            x_rot: self.x_rot,
            item: self.item.clone(),
            kind: self.kind,
            on_fire: remaining_fire_ticks > 0,
            no_gravity: self.no_gravity,
            needs_sync: self.needs_sync,
            sync_velocity: self.sync_velocity,
        }
    }
}

/// 珍珠的登记、续票和移除只在状态变化时交给主控。
/// Report registration, ticket refresh and removal to the master on change.
#[derive(Debug, Clone, Copy)]
pub enum PearlEvent {
    /// 加入维度；保留未开始模拟的珍珠。 / Entered the dimension.
    Register {
        uid: EntityUid,
        owner: [u8; 16],
        chunk: mc_bamboo_core::ChunkPos,
    },
    /// 珍珠飞行后续票。 / Refresh after a simulation tick.
    Ticket {
        uid: EntityUid,
        owner: [u8; 16],
        chunk: mc_bamboo_core::ChunkPos,
    },
    /// 主人死亡且本维度的规则要求移除。 / The owner's death rule discards a remote pearl.
    OwnerDied { uid: EntityUid, owner: [u8; 16] },
    /// 离开实体表。 / Left the entity table.
    Remove(EntityUid),
    /// 珍珠成功传送后在目的地挂门票。 / Place a portal ticket after teleporting.
    PortalTicket(mc_bamboo_core::ChunkPos),
    /// 离开末地前核对在线主人的片尾标记。 / Check the online owner's credits before leaving the End.
    EndReturn { uid: EntityUid, owner: [u8; 16] },
    /// 同岛已完成的传送，由主控把声音发到整个维度。
    /// A local landing whose sound still needs to reach the rest of the dimension.
    Landed { owner: EntityUid, position: Vec3 },
    /// 转给主人所在岛的命中。 / A landing routed to the owner's island.
    Impact {
        owner: [u8; 16],
        landing: PearlLanding,
    },
}

/// 同岛传送时在原载具位置补发下车事件和坐垫声。
/// Dismount event and cushion sound to dispatch at the former vehicle after a local teleport.
#[derive(Default)]
pub struct PearlTeleport {
    /// 载具原位置，未骑乘时为空。 / Former vehicle position, absent when unmounted.
    pub dismounted_at: Option<Vec3>,
    /// 是否播放坐垫起身声。 / Whether to play the cushion get-up sound.
    pub cushion_sound: bool,
}

/// 玩家珍珠命中时由珍珠确定的数据。 / Impact data sampled on the pearl's island.
#[derive(Debug, Clone, Copy)]
pub struct PearlLanding {
    /// 命中前的位置。 / Position before impact.
    pub position: Vec3,
    /// 珍珠自身的传送门冷却。 / Whether the pearl is on portal cooldown.
    pub portal_cooldown: bool,
    /// 珍珠随机源和本维度规则允许生成末影螨。 / The pearl roll and dimension rules allow an endermite.
    pub endermite: bool,
}

impl ThrownEgg {
    /// 过维度后新珍珠的计时器从零开始。 / A dimension replacement starts a fresh timer.
    pub fn reset_pearl_timer(&mut self) {
        self.ticket_timer = 0;
    }

    /// 原地读实体标签保留未序列化的计时器。 / Reloading an existing entity preserves its unsaved timer.
    pub fn keep_pearl_timer(&mut self, previous: &Self) {
        self.ticket_timer = previous.ticket_timer;
    }

    fn ticket_due(&mut self, crossed_chunk: bool) -> bool {
        self.ticket_timer -= 1;
        if self.ticket_timer <= 0 || crossed_chunk {
            self.ticket_timer = 39;
            true
        } else {
            false
        }
    }
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, PartialEq)]
pub struct EggPublic {
    pub owner: Option<EntityUid>,
    pub x_rot: f32,
    pub item: ItemStack,
    /// `ThrowableItemProjectile` 的子类。
    pub kind: ThrowableKind,
    pub on_fire: bool,
    pub no_gravity: bool,
    pub needs_sync: bool,
    pub sync_velocity: bool,
}

/// 一次扔蛋的输入：玩家 `EggItem.use` 和发射器 `ProjectileDispenseBehavior` 共用。
///
/// One throw's inputs, shared by the player's `EggItem.use` and the dispenser's
/// `ProjectileDispenseBehavior`.
#[derive(Debug, Clone, PartialEq)]
pub struct EggShot {
    pub position: Vec3,
    pub direction: Vec3,
    pub power: f32,
    pub uncertainty: f32,
    /// `ThrowableItemProjectile` 的子类；缺省鸡蛋。
    pub projectile: ThrowableKind,
    /// `shootFromRotation` 叠加的射手已知位移；发射器为 `None`。
    ///
    /// The shooter's known movement added by `shootFromRotation`; `None` for a dispenser.
    pub source_movement: Option<Vec3>,
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    pub item: ItemStack,
}

impl Entity {
    /// `new ThrownEgg(level, x, y, z, stack)` 加上主人。
    ///
    /// `new ThrownEgg(level, x, y, z, stack)` plus the owner.
    pub fn thrown_egg(shot: &EggShot) -> Self {
        let mut egg = ThrownEgg::with_kind(&shot.item, shot.projectile);
        egg.owner = shot.owner;
        egg.owner_uuid = shot.owner_uuid;
        Self::new(EntityKind::Egg(Box::new(egg)), shot.position)
    }

    /// `Projectile.shoot`，再按 `shootFromRotation` 加上射手的已知位移。
    ///
    /// `Projectile.shoot`, then the shooter's known movement as `shootFromRotation` adds it.
    pub fn shoot_egg(&mut self, shot: &EggShot) {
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
        let EntityKind::Egg(egg) = &mut self.kind else {
            return;
        };
        self.delta = movement;
        egg.needs_sync = true;
        let (yaw, pitch) = rotation(movement);
        self.y_rot = yaw;
        egg.x_rot = pitch;
        if let Some(source) = shot.source_movement {
            self.delta = self.delta.add(source);
        }
    }
}

impl World<'_> {
    /// 生成一枚扔出的蛋：先分配 ID 和种子（构造函数的 UUID 取数），再按 `shoot` 取散布。
    ///
    /// Spawns one thrown egg: the id and seed first (the constructor's UUID draw), then
    /// the spread of `shoot`.
    pub fn spawn_egg_shot(&mut self, shot: &EggShot) -> i32 {
        let mut entity = self.prepare_entity(Entity::thrown_egg(shot));
        entity.shoot_egg(shot);
        self.add_prepared_entity(entity)
    }
}

/// `Projectile.shoot` / `updateRotation` 的目标朝向。反编译出来的 `180.0F / (float) PI`
/// 是编译期折叠好的 float 常量 `57.295776F`，所以是 double 乘这个常量再截成 float。
///
/// The target angles of `Projectile.shoot` / `updateRotation`. The decompiled
/// `180.0F / (float) PI` is the folded float constant `57.295776F`, so the double is
/// multiplied by that constant and then narrowed.
pub(super) fn rotation(movement: Vec3) -> (f32, f32) {
    let horizontal = (movement.x * movement.x + movement.z * movement.z).sqrt();
    let degrees = |radians: f64| (radians * f64::from(180.0_f32 / std::f32::consts::PI)) as f32;
    (
        degrees(mth::atan2(movement.x, movement.z)),
        degrees(mth::atan2(movement.y, horizontal)),
    )
}

/// `Projectile.lerpRotation`。
pub(super) fn lerp_rotation(from: f32, to: f32) -> f32 {
    let mut from = from;
    while to - from < -180.0 {
        from -= 360.0;
    }
    while to - from >= 180.0 {
        from += 360.0;
    }
    from + 0.2 * (to - from)
}

/// 一次命中。`location` 是 `HitResult.getLocation()`。
///
/// One hit; `location` is `HitResult.getLocation()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EggHit {
    target: EggTarget,
    location: Vec3,
    /// 方块命中时的 `BlockHitResult`（含世界边界）。
    ///
    /// The `BlockHitResult` of a block hit (the world border included).
    block: Option<crate::context::BlockHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EggTarget {
    /// 方块或世界边界（鸡蛋不在边界上反弹，照样 `onHit`）。
    ///
    /// A block or the world border (eggs do not bounce off the border).
    Block,
    /// 生物、末影水晶、潜影弹或下落方块：都走 `World::hurt_mob`。
    ///
    /// A mob, an end crystal, a shulker bullet or a falling block: all go through
    /// `World::hurt_mob`.
    Mob(EntityUid),
    Cushion(EntityUid),
    Hanging(EntityUid),
    /// 船和矿车：`VehicleEntity.hurtServer`，0 点也晃。
    ///
    /// Boats and minecarts: `VehicleEntity.hurtServer`, which rocks them even at 0 damage.
    Vehicle(EntityUid),
    Player(EntityUid),
    /// 点燃的 TNT：`isPickable` 为真，但 `PrimedTnt.hurtServer` 什么都不做。
    ///
    /// Primed TNT: pickable, but `PrimedTnt.hurtServer` does nothing.
    Other(EntityUid),
}

/// `ThrowableProjectile.handleFirstTickBubbleColumn`：第一刻对碰撞箱里的每格气泡柱调
/// `entityInside`（`isPrecise` 为真）。`findBlocksIn` 按区块 x、区块 z、段 y 走，段内按 y、z、x。
///
/// `ThrowableProjectile.handleFirstTickBubbleColumn`: on the first tick call `entityInside`
/// (precise) for every bubble-column cell in the bounding box, in `findBlocksIn` order: chunk x,
/// chunk z, section y, then y, z, x inside a section.
pub(super) fn first_tick_bubble_columns(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let bounds = me.bounding_box();
    let min =
        mc_bamboo_core::BlockPos::containing(Vec3::new(bounds.min_x, bounds.min_y, bounds.min_z));
    let max =
        mc_bamboo_core::BlockPos::containing(Vec3::new(bounds.max_x, bounds.max_y, bounds.max_z));
    let view = ctx.blocks();
    let mut columns = Vec::new();
    for chunk_x in min.x >> 4..=max.x >> 4 {
        for chunk_z in min.z >> 4..=max.z >> 4 {
            for section_y in min.y >> 4..=max.y >> 4 {
                for y in (section_y << 4).max(min.y)..=((section_y << 4) + 15).min(max.y) {
                    for z in (chunk_z << 4).max(min.z)..=((chunk_z << 4) + 15).min(max.z) {
                        for x in (chunk_x << 4).max(min.x)..=((chunk_x << 4) + 15).min(max.x) {
                            let pos = mc_bamboo_core::BlockPos::new(x, y, z);
                            let state = view.block_state(pos);
                            if state.is(mc_bamboo_data::blocks::BUBBLE_COLUMN) {
                                columns.push((pos, state.get(crate::state::DRAG)));
                            }
                        }
                    }
                }
            }
        }
    }
    for (pos, down) in columns {
        if me.bubble_column_inside(ctx.blocks(), pos, down) {
            ctx.emit(Command::BubbleColumnParticles { pos }, me);
        }
    }
}

/// `ThrowableProjectile.tick`，在 `commonTick` 之后。
///
/// `ThrowableProjectile.tick`, after `commonTick`.
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    if !matches!(me.kind, EntityKind::Egg(_)) {
        return;
    }
    if me.first_tick {
        first_tick_bubble_columns(me, ctx);
    }
    let blocks = ctx.blocks();
    let EntityKind::Egg(egg) = &mut me.kind else {
        return;
    };
    egg.needs_sync = false;
    egg.sync_velocity = false;
    if !egg.no_gravity {
        me.delta = me.delta.add(Vec3::new(0.0, -egg.kind.gravity(), 0.0));
    }
    let inertia = if me.in_water { 0.8_f32 } else { 0.99_f32 };
    me.delta = me.delta.scale(f64::from(inertia));
    let owner = egg.owner.or_else(|| {
        egg.owner_uuid
            .and_then(|uuid| super::arrow::resolve_owner(ctx, uuid))
    });
    let left_owner = egg.left_owner;
    if let EntityKind::Egg(egg) = &mut me.kind {
        egg.owner = owner;
    }
    let hit = find_hit(me, ctx, owner, left_owner).filter(|h| {
        !super::hooks::rejects_hit(me, || {
            (
                match h.target {
                    EggTarget::Mob(uid)
                    | EggTarget::Player(uid)
                    | EggTarget::Other(uid)
                    | EggTarget::Vehicle(uid)
                    | EggTarget::Cushion(uid)
                    | EggTarget::Hanging(uid) => Some(uid),
                    EggTarget::Block => None,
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
    let first_shot = matches!(&me.kind, EntityKind::Egg(egg) if !egg.has_been_shot);
    check_left_owner(me, ctx, owner);
    triggers.emit(me, ctx);
    let splash = base_tick(me, ctx.blocks());
    if first_shot {
        super::throwable_hit::shoot_event(me, ctx, owner);
    }
    // `super.tick()` 的 `baseTick`：溅水在 `applyEffectsFromBlocks` 的灭火声和
    // `PROJECTILE_SHOOT` 之后。
    // `super.tick()`'s `baseTick`: the splash follows `applyEffectsFromBlocks`'s extinguish
    // sound and `PROJECTILE_SHOOT`.
    if let Some(splash) = splash {
        me.play_splash(ctx, splash);
    }
    if let Some(hit) = hit
        && !me.removed
    {
        ctx.emit(Command::EggImpact { hit }, me);
    }
    if !me.removed
        && let EntityKind::Egg(egg) = &mut me.kind
        && egg.kind == ThrowableKind::EnderPearl
        && let Some(owner) = egg.owner_uuid
    {
        let chunk = mc_bamboo_core::ChunkPos::containing(me.position.x, me.position.z);
        let old = mc_bamboo_core::ChunkPos::containing(me.old_position.x, me.old_position.z);
        if egg.ticket_due(old != chunk) {
            ctx.emit(Command::PearlTicket { owner, chunk }, me);
        }
    }
}

/// `Projectile.updateRotation`：从当前朝向往速度方向插值五分之一。
///
/// `Projectile.updateRotation`: one fifth of the way towards the velocity.
fn update_rotation(me: &mut Entity) {
    let (yaw, pitch) = rotation(me.delta);
    let EntityKind::Egg(egg) = &mut me.kind else {
        return;
    };
    egg.x_rot = lerp_rotation(egg.x_rot, pitch);
    me.y_rot = lerp_rotation(me.y_rot, yaw);
}

/// `ProjectileUtil.getHitResultOnMoveVector`：方块裁剪（含世界边界）之后，在缩短的线段上
/// 找最近的实体；有实体就取实体。
///
/// `ProjectileUtil.getHitResultOnMoveVector`: clip blocks (and the world border), then
/// find the nearest entity on the shortened segment, which wins when present.
fn find_hit(
    me: &Entity,
    ctx: &dyn EntityCtx,
    owner: Option<EntityUid>,
    left_owner: bool,
) -> Option<EggHit> {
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
    // `canHitEntity`: targets in the owner's riding tree are skipped until the egg leaves.
    let tree = super::arrow::OwnerTree::new(ctx, owner, left_owner);
    let mut consider = |bb: Aabb, target: EggTarget| {
        if let Some(location) = super::arrow::clip_entity(bb.inflated(margin), from, end) {
            let distance = from.distance_to_sqr(location);
            if distance < nearest {
                nearest = distance;
                best = Some(EggHit {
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
        match &other.kind {
            _ if other.is_redirectable_projectile() => consider(bb, EggTarget::Mob(other.uid)),
            KindPublic::Mob(mob) if mob.health > 0.0 => {
                consider(bb, EggTarget::Mob(other.uid));
            }
            // 末影水晶和潜影弹 `isPickable` 为真；打中时和生物一样走 `World::hurt_mob`，那边
            // 转给 `end_crystal::hurt`（0 点也炸）或 `shulker_bullet::hurt`（0 点也碎）。
            // End crystals and shulker bullets are pickable; a hit goes through
            // `World::hurt_mob`, which hands it to `end_crystal::hurt` (even 0 damage explodes
            // it) or `shulker_bullet::hurt` (even 0 damage breaks it).
            KindPublic::EndCrystal(_) | KindPublic::ShulkerBullet(_) => {
                consider(bb, EggTarget::Mob(other.uid));
            }
            KindPublic::Cushion(_) => consider(bb, EggTarget::Cushion(other.uid)),
            KindPublic::Painting(_) | KindPublic::ItemFrame(_) | KindPublic::LeashKnot { .. } => {
                consider(bb, EggTarget::Hanging(other.uid));
            }
            KindPublic::Boat(_) | KindPublic::Minecart(_) => {
                consider(bb, EggTarget::Vehicle(other.uid));
            }
            // 下落方块的 `hurtServer` 会 `markHurt`（0 点也算），交给 `World::hurt_mob`。
            // A falling block's `hurtServer` marks hurt (even at 0 damage); `World::hurt_mob`
            // handles it.
            KindPublic::FallingBlock { .. } => consider(bb, EggTarget::Mob(other.uid)),
            KindPublic::Tnt { .. } => consider(bb, EggTarget::Other(other.uid)),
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
            consider(bb, EggTarget::Player(player.uid));
        }
    });
    best.or_else(|| {
        block.map(|hit| EggHit {
            target: EggTarget::Block,
            location: hit.location,
            block: Some(hit),
        })
    })
}

/// `Projectile.checkLeftOwner`：见 [`super::arrow::check_left_owner`]。
///
/// `Projectile.checkLeftOwner`; see [`super::arrow::check_left_owner`].
fn check_left_owner(me: &mut Entity, ctx: &dyn EntityCtx, owner: Option<EntityUid>) {
    let EntityKind::Egg(egg) = &me.kind else {
        return;
    };
    let left = super::arrow::check_left_owner(me, ctx, owner, egg.left_owner);
    if let EntityKind::Egg(egg) = &mut me.kind {
        egg.left_owner = left;
    }
}

/// `Projectile.tick` 的其余部分和 `Entity.baseTick`：流体、着火、掉出世界。
///
/// The rest of `Projectile.tick` and `Entity.baseTick`: fluids, fire and the void.
#[must_use]
fn base_tick(me: &mut Entity, blocks: &dyn BlockView) -> Option<super::mob::motion::Splash> {
    let (scan, splash) = me.update_fluid_interaction(blocks);
    let in_lava = scan.lava > 0.0;
    // 着火伤害让 `Projectile.markHurt`，下一次同步要发速度。
    // The burning pulse calls `Projectile.markHurt`, so velocity is synced.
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
    if let EntityKind::Egg(egg) = &mut me.kind {
        egg.has_been_shot = true;
        egg.sync_velocity = sync_velocity;
    }
    splash
}

/// `ThrowableItemProjectile.onHit`：鸡蛋先打 0 点伤害再按自己的随机源孵小鸡；
/// 雪球对烈焰人一类打 3 点、其余打 0 点，不取随机数。两者都广播事件 3 后消失。
///
/// `ThrowableItemProjectile.onHit`: eggs deal 0 damage then roll for chicks;
/// snowballs deal 3 to blaze-like mobs and 0 otherwise without a random draw.
/// Both broadcast entity event 3 and disappear.
pub(super) fn impact(me: &mut Entity, world: &mut World<'_>, hit: EggHit) {
    // `hitTargetOrDeflectSelf`：目标是会弹回投射物的生物（旋风人）时先弹回，不造成
    // 伤害、继续飞行；`EggImpact` 命令在这刻 tick 末尾处理，随机源状态与官方一致。
    if let EggTarget::Mob(uid) = hit.target
        && super::arrow::deflect_off_target(me, world, uid)
    {
        return;
    }
    if let EggTarget::Mob(uid) = hit.target {
        super::throwable_hit::redirect(me, world, uid);
    }
    let kind = match &me.kind {
        EntityKind::Egg(egg) => egg.kind,
        _ => ThrowableKind::Egg,
    };
    if kind == ThrowableKind::Snowball {
        hurt_target(me, world, hit.target, true);
        land(me, world, hit);
        if let EntityKind::Egg(egg) = &mut me.kind {
            egg.cracked = true;
        }
        me.removed = true;
        return;
    }
    if kind == ThrowableKind::EnderPearl {
        ender_pearl_impact(me, world, hit);
        me.removed = true;
        return;
    }
    if kind == ThrowableKind::ExperienceBottle {
        experience_bottle_impact(me, world, hit);
        me.removed = true;
        return;
    }
    hurt_target(me, world, hit.target, false);
    land(me, world, hit);
    if me.random.next_int_bounded(8) == 0 {
        let count = if me.random.next_int_bounded(32) == 0 {
            4
        } else {
            1
        };
        for _ in 0..count {
            if !hatch(me, world) {
                break;
            }
        }
    }
    if let EntityKind::Egg(egg) = &mut me.kind {
        egg.cracked = true;
    }
    me.removed = true;
}

/// `Projectile.onHit` 里 `onHitEntity` 之后的部分：方块命中走 `onHitBlock`（→
/// `BlockState.onProjectileHit`），然后两条分支都发 `PROJECTILE_LAND`。
///
/// The part of `Projectile.onHit` after `onHitEntity`: a block hit runs `onHitBlock`
/// (→ `BlockState.onProjectileHit`), then both branches post `PROJECTILE_LAND`.
fn land(me: &Entity, world: &mut World<'_>, hit: EggHit) {
    let owner = match &me.kind {
        EntityKind::Egg(egg) => egg.owner,
        _ => None,
    };
    match hit.block {
        Some(block) => {
            super::throwable_hit::hit_block(me, world, block, owner);
            super::throwable_hit::land_on_block(me, world, block, owner);
        }
        None => super::throwable_hit::land_on_entity(me, world, hit.location, owner),
    }
}

/// `ThrownEnderpearl.onHitEntity` / `onHit`：先给被打中的实体 0 点 `thrown` 伤害，
/// 再按珍珠自己的随机源取 32 组传送门粒子的数（`Level.addParticle` 在服务端不发包，
/// 但取数照发生），然后传送主人、造成 5 点 `ender_pearl` 伤害、发传送声。
///
/// 落点是 `oldPosition()`（`commonTick` 记下的命中前位置），不是 `HitResult.getLocation()`。
/// 主人是玩家时保留朝向（`Relative.ROTATION`）；玩家下线 / 死亡 / 睡觉时
/// 不传送，直接消失。5% 刷末影螨要求 `nextFloat() < 0.05`、两条刷怪游戏规则都为真
/// 且难度不是和平，末影螨 `snapTo` 到主人当时的位置与朝向。
///
/// `ThrownEnderpearl.onHitEntity` / `onHit`: deal 0 `thrown` damage to the struck
/// entity, draw the 32 portal-particle samples from the pearl's own random
/// (`Level.addParticle` sends no packet on a server but still consumes them),
/// then teleport the owner, deal 5 `ender_pearl` damage and play the teleport sound.
/// The destination is `oldPosition()`, not `HitResult.getLocation()`.
fn ender_pearl_impact(me: &mut Entity, world: &mut World<'_>, hit: EggHit) {
    // `onHitEntity`：官方在 `Projectile.onHit` 里先调它，再进 `onHit`。
    // `onHitEntity`: `Projectile.onHit` calls it before `onHit`.
    hurt_target(me, world, hit.target, false);
    land(me, world, hit);
    // 32 个 PORTAL 粒子：每个取 `nextDouble()` 抬 y、两个 `nextGaussian()` 当 x/z 偏移。
    // 26.3 的 `Level.addParticle` 在服务端是空实现，没有粒子包，但随机数照取。
    // 32 PORTAL particles: one `nextDouble()` for y and two `nextGaussian()`s
    // for x/z each. `Level.addParticle` is a no-op on a server, so no packet.
    for _ in 0..32 {
        let _ = me.random.next_double();
        let _ = me.random.next_gaussian();
        let _ = me.random.next_gaussian();
    }
    let EntityKind::Egg(pearl) = &me.kind else {
        return;
    };
    // 主人按 UUID 找（官方 `findOwnerIncludingDeadPlayer` 连死了的玩家也找得到）。
    // Look the owner up by UUID, including dead players as vanilla does.
    if let Some(owner) = pearl.owner_uuid
        && world.level().routes_pearl_impacts()
    {
        let rules = world.block_game_rules();
        let landing = PearlLanding {
            position: me.old_position,
            portal_cooldown: me.portal_cooldown > 0,
            endermite: me.random.next_float() < 0.05
                && rules.spawn_mobs
                && rules.spawn_monsters
                && world.difficulty_id() != 0,
        };
        // 后一枚投射物的碰撞查询要看到传送后的位置。跨岛和需要完整区域的命中仍交回。
        // Later projectiles must query the new position. Remote hits and callbacks still use the router.
        if let Some(player) = pearl.owner.and_then(|uid| world.level().player_view(uid))
            && player.uuid == Some(owner)
            && world.try_teleport_player(player.uid, landing.position, landing.portal_cooldown)
        {
            if landing.endermite {
                spawn_endermite(world, player.position, player.yaw, player.pitch);
            }
            world.hurt_player_from_mob(
                player.uid,
                DamageSource::environment(DamageKind::EnderPearl),
                5.0,
                None,
            );
            world.level_mut().pearl_event(PearlEvent::Landed {
                owner: player.uid,
                position: landing.position,
            });
            return;
        }
        world
            .level_mut()
            .pearl_event(PearlEvent::Impact { owner, landing });
        return;
    }
    let views = world.player_views();
    let owner = pearl
        .owner
        .and_then(|uid| views.iter().find(|view| view.uid == uid))
        .or_else(|| {
            pearl
                .owner_uuid
                .and_then(|uuid| views.iter().find(|view| view.uuid == Some(uuid)))
        })
        .copied();
    let Some(owner) = owner else {
        return;
    };
    if !owner.alive || world.player_sleeping(owner.uid) {
        return;
    }
    let landing = me.old_position;
    // 5% 末影螨：先取 `nextFloat()`，再判刷怪规则和难度。
    // 5% endermite: draw `nextFloat()` first, then check spawn rules / difficulty.
    let rules = world.block_game_rules();
    if me.random.next_float() < 0.05
        && rules.spawn_mobs
        && rules.spawn_monsters
        && world.difficulty_id() != 0
    {
        spawn_endermite(world, owner.position, owner.yaw, owner.pitch);
    }
    world.teleport_player(owner.uid, landing);
    world.hurt_player_from_mob(
        owner.uid,
        DamageSource::environment(DamageKind::EnderPearl),
        5.0,
        None,
    );
    let Vec3 { x, y, z } = landing;
    world.push_effect(crate::Effect::Sound {
        sound: i32::from(sounds::sound_event("minecraft:entity.player.teleport")),
        source: sounds::PLAYERS,
        x,
        y,
        z,
        volume: 1.0,
        pitch: 1.0,
        except_initiator: false,
        seed: None,
    });
}

/// `EntityTypes.ENDERMITE.create(level, TRIGGERED)` + `snapTo(owner.x/y/z, yRot, xRot)`。
///
/// `EntityTypes.ENDERMITE.create(level, TRIGGERED)` then `snapTo` the owner's
/// position and facing.
/// 在珍珠维度用主人传送前的位置与朝向生成末影螨。
/// Spawn in the pearl's dimension at the owner's pre-teleport position and facing.
pub fn spawn_endermite(world: &mut World<'_>, position: Vec3, yaw: f32, pitch: f32) {
    let mut mite = world.prepare_entity(Entity::by_mob_type(MobType::Endermite, position));
    mite.with_mob(|entity, mob| {
        entity.y_rot = yaw;
        mob.y_rot_o = yaw;
        mob.x_rot = pitch;
        mob.x_rot_o = pitch;
    });
    mite.old_position = position;
    world.add_prepared_entity(mite);
}

/// `ThrownExperienceBottle.onHit`：`super.onHit`（不覆写 `onHitEntity`，方块命中走
/// `onProjectileHit`，都发 `PROJECTILE_LAND`），再在瓶子所在格发 2002（颜色 -13083194）和
/// 不静音时的 1053，按瓶子自己的随机源取 `3 + nextInt(5) + nextInt(5)` 点经验，从命中点
/// 朝方块面法线（打中实体时朝速度反方向）撒经验球。不广播实体事件 3。
///
/// `ThrownExperienceBottle.onHit`: `super.onHit` (no `onHitEntity` override; a block hit
/// runs `onProjectileHit`; both post `PROJECTILE_LAND`), then level events 2002 (colour
/// -13083194) and, unless silent, 1053 at the bottle's cell, draw `3 + nextInt(5) +
/// nextInt(5)` experience from the bottle's own random and scatter orbs from the hit point
/// along the face normal (against the velocity for an entity hit). No entity event 3.
fn experience_bottle_impact(me: &mut Entity, world: &mut World<'_>, hit: EggHit) {
    land(me, world, hit);
    let pos = me.block_position();
    world.level_event(2002, pos, -13_083_194);
    world.level_event(1053, pos, 0);
    let amount = 3 + me.random.next_int_bounded(5) + me.random.next_int_bounded(5);
    let direction = match hit.block {
        Some(block) => {
            let (x, y, z) = block.face.normal();
            Vec3::new(f64::from(x), f64::from(y), f64::from(z))
        }
        None => me.delta.scale(-1.0),
    };
    use super::hooks::{self, EntityEvent, Subject};
    let hooks = world.level().entity_hooks();
    if hooks.mask & hooks::BOTTLE != 0
        && hooks.notify(
            Subject::of(me, me.kind.entity_type()),
            EntityEvent::Bottle(amount),
        )
    {
        return;
    }
    super::orb::award_with_direction(world, hit.location, direction, amount);
}

/// 鸡蛋、雪球和末影珍珠的实体命中都走 thrown 伤害；只有雪球打烈焰人时伤害为 3。
///
/// Eggs, snowballs and pearls deal thrown damage. Only snowballs hitting a blaze deal 3.
fn hurt_target(me: &Entity, world: &mut World<'_>, target: EggTarget, snowball: bool) {
    match target {
        EggTarget::Mob(uid) => {
            let blaze = snowball && world.level().entity_public(uid).is_some_and(|public|
                matches!(&public.kind, KindPublic::Mob(mob) if mob.mob_type == MobType::Blaze));
            world.hurt_mob(uid, damage_source(me, world), if blaze { 3.0 } else { 0.0 });
        }
        EggTarget::Player(uid) => {
            let source = damage_source(me, world);
            let owner = source
                .attacker
                .and_then(|id| world.level().entity_public(id));
            world.hurt_player_from_mob(uid, source, 0.0, owner.as_ref());
        }
        EggTarget::Cushion(uid) => {
            let source = damage_source(me, world);
            if let Some(player) = source.attacker.filter(|_| source.attacker_is_player)
                && (!source.attacker_may_build
                    || !world
                        .entity(uid)
                        .is_some_and(|c| world.player_may_interact(player, c.block_position())))
            {
                return;
            }
            world.hurt_hanging(
                uid,
                super::hanging::HangingHurt::from_damage_kind(
                    DamageKind::Thrown,
                    source.creative_player,
                    source.scale_when_non_player,
                )
                .with_source(source.attacker),
            );
        }
        EggTarget::Hanging(uid) => {
            let source = damage_source(me, world);
            world.hurt_hanging(
                uid,
                super::hanging::HangingHurt::from_damage_kind(
                    DamageKind::Thrown,
                    source.creative_player,
                    source.scale_when_non_player,
                )
                .with_source(source.attacker),
            );
        }
        EggTarget::Vehicle(uid) => {
            let source = damage_source(me, world);
            super::throwable_hit::hurt_vehicle(me, world, uid, &source, 0.0);
        }
        EggTarget::Block | EggTarget::Other(_) => {}
    }
}

/// `damageSources().thrown(this, getOwner())`：没有主人时造成者为空，直接实体是蛋。
///
/// `damageSources().thrown(this, getOwner())`: no cause without an owner; the egg is
/// the direct entity.
fn damage_source(me: &Entity, world: &World<'_>) -> DamageSource {
    let EntityKind::Egg(egg) = &me.kind else {
        return DamageSource::environment(DamageKind::Thrown);
    };
    let owner_mob = egg.owner.and_then(|uid| world.level().entity_public(uid));
    let mut owner_player = None;
    if let Some(uid) = egg.owner {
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
        projectile_motion: Some(me.delta),
        attacker_uuid: egg.owner_uuid,
        attacker_may_build: owner_player.is_none_or(|p| matches!(p.game_mode, 0 | 1)),
        scale_when_non_player: owner_mob
            .as_ref()
            .is_some_and(|owner| matches!(owner.kind, KindPublic::Mob(_))),
        ..DamageSource::environment(DamageKind::Thrown)
    }
}

/// 孵一只小鸡：`EntityType.CHICKEN.create`、`setAge(-24000)`、`snapTo` 到蛋的位置和
/// 朝向、按蛋的 `chicken/variant` 组件定花纹，再 `fudgePositionAfterSizeChange`。
/// 找不到空位时返回假，调用方停止孵剩下的。
///
/// Hatch one chick: create, `setAge(-24000)`, `snapTo` the egg's position and yaw,
/// take the variant from the egg's `chicken/variant` component, then fudge the
/// position. False when no free spot exists, which stops the remaining chicks.
fn hatch(me: &Entity, world: &mut World<'_>) -> bool {
    let EntityKind::Egg(egg) = &me.kind else {
        return false;
    };
    let variant = item_variant(&egg.item);
    let yaw = me.y_rot;
    let mut chick = world.prepare_entity(Entity::by_mob_type(MobType::Chicken, me.position));
    chick.with_mob(|entity, mob| {
        super::mob::living::set_age(entity, mob, -24000);
        // `snapTo` 只改 yRot / xRot 和旧值；构造时的 yHeadRot 保留，身体朝向仍是 0。
        // `snapTo` sets yRot / xRot and their old values; the constructor's head yaw stays.
        entity.y_rot = yaw;
        mob.y_rot_o = yaw;
        mob.x_rot = 0.0;
        mob.x_rot_o = 0.0;
        if let Some(variant) = variant {
            mob.variant = variant;
        }
    });
    chick.old_position = me.position;
    let Some(position) = super::resize::fudge_position(world, &chick, (0.0, 0.0)) else {
        return false;
    };
    chick.position = position;
    world.add_prepared_entity_with_reason(chick, super::hooks::SpawnReason::HatchedEgg) >= 0
}

/// 蛋上的 `minecraft:chicken/variant` 组件（含物品默认值）。
///
/// The egg's `minecraft:chicken/variant` component, item defaults included.
fn item_variant(stack: &ItemStack) -> Option<i32> {
    let patch = stack.patch();
    let Some(ComponentValue::ChickenVariant(id)) =
        defaults::resolve(stack.item, &patch, kinds::CHICKEN_VARIANT)
    else {
        return None;
    };
    super::mob::farm_variant::coat_name_exists(MobType::Chicken, *id).then_some(*id)
}

/// 取走这一刻的碎蛋事件。
///
/// Take this tick's shell-crack event.
pub(crate) fn take_cracked(egg: &mut ThrownEgg) -> bool {
    std::mem::take(&mut egg.cracked)
}

#[cfg(test)]
mod tests;

#[test]
fn landing_veto_keeps_bottle_effects_without_orbs() {
    use crate::entity::hooks::{BOTTLE, testing};
    let mut level = crate::testing::TestLevel::new();
    let sink = testing::listen(&mut level, BOTTLE, true);
    let mut ticks = crate::BlockTicks::default();
    let mut world = World::new(&mut level, &mut ticks);
    let shot = EggShot {
        position: Vec3::default(),
        direction: Vec3::new(0., -1., 0.),
        power: 1.,
        uncertainty: 0.,
        projectile: ThrowableKind::ExperienceBottle,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(mc_bamboo_data::items::EXPERIENCE_BOTTLE, 1),
    };
    let mut bottle = Entity::thrown_egg(&shot);
    impact(
        &mut bottle,
        &mut world,
        EggHit {
            target: EggTarget::Block,
            location: Vec3::default(),
            block: None,
        },
    );
    assert!(bottle.removed);
    assert_eq!(testing::seen(&sink), ["bottle"]);
    assert!(world.entity_ids().is_empty());
    let events: Vec<_> = world
        .drain_effects()
        .iter()
        .filter_map(|e| {
            if let crate::Effect::LevelEvent { event, .. } = e {
                Some(*event)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(events, [2002, 1053]);
}
