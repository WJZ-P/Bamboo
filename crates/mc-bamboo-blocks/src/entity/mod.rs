//! 实体：世界线程拥有、按 ID 引用的下落方块、点燃的 TNT 和地上的物品。
//!
//! 实体只有一个线程碰得到（见 `docs/folia.md`），所以这里没有锁，也没有引用：
//! [`Entities`] 按 ID 存在世界里，别的代码只拿到 ID。实体在计划刻和随机刻之后 tick。
//! 官方实体在方块实体之前，这里方块实体已经在计划刻里跑完了。
//!
//! Entities are owned by the world thread and referenced by id, with no locks.
//! Falling blocks, primed TNT, and ground items live here.
//! They tick after scheduled ticks and random ticks. Vanilla ticks entities before
//! block entities; those already ran inside the scheduled-tick step.

pub mod area_effect_cloud;
pub mod arrow;
pub mod boat;
pub mod bubble_column;
pub mod ctx;
pub mod cushion;
mod death_drops;
pub mod decor;
pub mod dragon_fireball;
pub mod end_crystal;
pub mod evoker_fangs;
pub mod eye_of_ender;
pub mod firework_rocket;
pub mod fishing_hook;
pub mod hanging;
pub mod honey_slide;
pub mod hooks;
mod identity;
pub mod inside_effects;
pub mod landing;
pub mod large_fireball;
pub mod leash_knot;
pub mod lightning;
pub mod minecart;
pub mod mob;
pub mod ominous_item_spawner;
pub mod parallel;
pub mod raid;
pub mod random;
pub mod riding;
pub mod shoulder;
pub mod shulker_bullet;
pub mod small_fireball;
pub mod spit;
pub mod splash_potion;
pub mod store;
mod throwable_hit;
pub mod thrown_egg;
pub mod view;
pub mod weapon;
pub mod wind_charge;
pub mod wither_skull;

pub(crate) mod explosion;
mod falling;
pub mod item;
pub(crate) mod orb;
mod physics;
pub mod piston;
pub mod post_attack;
pub mod powder_snow;
pub(crate) mod resize;
pub use resize::removed_vehicle_landing;
#[cfg(test)]
mod scan_bench;
mod tnt;

use mc_bamboo_core::{Axis, BlockPos, Vec3};
use mc_bamboo_data::entity_types;
use mc_bamboo_protocol::item::ItemStack;

use crate::{shape::Aabb, state::BlockState};

pub(crate) use item::merge_explosion;
pub use item::{can_pick_up, set_throw_velocity, take_stack};
pub use mob::villager::VillagerPublic;
pub use orb::{award, award_values, experience_value, pick_up, spawn as spawn_experience_orb};
pub(crate) use physics::collide_along;
pub use physics::{
    INSIDE_VISIT_STEPS_PER_MOVE, InsideVisit, TravelSegment, collide_border_only, enclosed_in_air,
    find_supporting_block, inside_visits, inside_visits_observed, no_block_collision, on_pos,
    overlaps_new_blocks, stuck_multiplier, sweep_movement,
};
pub use random::{EntityRandom, JavaRandom};
pub use store::{
    ChunkEntities, DepartedVehicle, EntityIds, EntityPersistentData, EntityPublic, EntityRow,
    EntityState, EntityStore, EntityUid, FallingBlockState, ItemState, KindPublic, KindState,
    LoadedRaider,
};

/// 世界实体 ID 从这个数开始，玩家 ID 从 1 开始，两边不会撞上。
pub const FIRST_ENTITY_ID: i32 = 1 << 24;

/// 官方 `Entity.getWeaponItem`：生物是主手，箭是射出它的武器，三叉戟是它自己；没有就是 `None`。
/// Official `Entity.getWeaponItem`: a mob's main hand, the weapon that fired an arrow, a trident
/// itself; `None` without one.
pub(crate) fn weapon_of(entity: &Entity) -> Option<mc_bamboo_protocol::item::ItemStack> {
    match &entity.kind {
        EntityKind::Mob(mob) => mob_weapon(mob),
        EntityKind::Arrow(arrow) => arrow_weapon(arrow),
        _ => None,
    }
}

fn mob_weapon(mob: &mob::Mob) -> Option<mc_bamboo_protocol::item::ItemStack> {
    let held = mob
        .equipment
        .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand);
    (!held.is_empty()).then(|| held.clone())
}

fn arrow_weapon(arrow: &arrow::Arrow) -> Option<mc_bamboo_protocol::item::ItemStack> {
    if arrow.variant.is_trident() {
        return Some(arrow.pickup_item.clone());
    }
    arrow.weapon.clone()
}

/// 同 [`weapon_of`]，读表里的一行。 / As [`weapon_of`], from a table row.
pub fn row_weapon(row: &EntityRow) -> Option<mc_bamboo_protocol::item::ItemStack> {
    match &row.state.kind {
        KindState::Mob(mob) => mob_weapon(mob),
        KindState::Arrow(arrow) => arrow_weapon(arrow),
        _ => None,
    }
}

/// 岛的实体种子源的初始种子（[`EntityStore`] 的缺省值）。每个实体生成或读盘放进岛时
/// 从种子源取一个 `nextLong` 当自己随机源的种子。官方实体的随机源是不带种子的
/// `RandomSource.create()`，种子不可复现；这里让它只由岛上实体出现的先后决定，
/// 和网络 ID 无关，测试才比得了。
///
/// The initial seed of an island's entity seed source (the [`EntityStore`]
/// default). Each entity draws one `nextLong` from it on spawn or when loaded.
/// Vanilla uses unseeded randoms; here only the order of appearance on the island
/// matters, independent of network ids.
pub const ENTITY_RANDOM_SEED: i64 = 0x0DDB_1A5E_5BAD_5EED;

/// 下落的方块，对应 `FallingBlockEntity`。
#[derive(Debug, Clone, PartialEq)]
pub struct FallingBlock {
    pub state: BlockState,
    /// `DATA_START_POS`：从哪一格掉下来的，客户端用它决定破坏粒子。
    pub start_pos: BlockPos,
    /// `time`：落了多少 tick，超过 100 或者 600 会被丢掉。
    pub time: i32,
    /// `dropItem`。为假时超时和放不回去都不生成物品。
    ///
    /// `dropItem`. When false, a timeout or a failed landing spawns nothing.
    pub drop_item: bool,
    /// `cancelDrop`：落地时不放回方块。官方仍会 `callOnBrokenAfterFall`。
    ///
    /// `cancelDrop`: the block is not placed. Vanilla still calls `callOnBrokenAfterFall`.
    pub cancel_drop: bool,
    /// `hurtEntities`、`fallDamagePerDistance`、`fallDamageMax`：落地时砸下面的活体，
    /// 铁砧也靠它决定要不要裂开。
    ///
    /// `hurtEntities`, `fallDamagePerDistance`, `fallDamageMax`: the living entities below
    /// are hurt on landing, and an anvil reads them before rolling to crack.
    pub hurt_entities: bool,
    pub fall_damage_per_distance: f32,
    pub fall_damage_max: i32,
    /// `blockData`（存档键 `TileEntityData`）：落地放下方块后浅合并进新方块实体。
    /// 只来自 NBT（`/summon`、读盘），`FallingBlockEntity.fall` 不取方块实体。
    ///
    /// `blockData` (save key `TileEntityData`): shallow-merged into the new block entity
    /// after landing. It only comes from NBT (`/summon`, loading); `fall` never captures
    /// a block entity.
    pub block_data: Option<Box<mc_bamboo_nbt::Tag>>,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：`hurtServer` 的 `isInvulnerableToBase`
    /// 挡掉非创造模式玩家、不绕过无敌的伤害（连 `markHurt` 都没有），长矛也穿过去
    /// （`isInvulnerableToPiercingWeapon`）。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): `isInvulnerableToBase` in `hurtServer`
    /// turns away damage that is neither from a creative player nor bypassing invulnerability
    /// (not even `markHurt`), and spears pass through (`isInvulnerableToPiercingWeapon`).
    pub invulnerable: bool,
}

impl FallingBlock {
    pub const fn new(state: BlockState, start_pos: BlockPos) -> Self {
        Self {
            state,
            start_pos,
            time: 0,
            drop_item: true,
            cancel_drop: false,
            hurt_entities: false,
            fall_damage_per_distance: 0.0,
            fall_damage_max: 40,
            block_data: None,
            invulnerable: false,
        }
    }

    /// `setHurtsEntities`。
    pub fn set_hurts_entities(&mut self, damage_per_distance: f32, damage_max: i32) {
        self.hurt_entities = true;
        self.fall_damage_per_distance = damage_per_distance;
        self.fall_damage_max = damage_max;
    }

    /// `disableDrop`。
    pub const fn disable_drop(&mut self) {
        self.cancel_drop = true;
    }
}

/// 拴绳结，对应 `LeashFenceKnotEntity`：挂在栅栏上的一格位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeashKnot {
    /// `BlockAttachedEntity.pos`：挂着的栅栏那一格。
    pub pos: BlockPos,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：为真时 `hurtServer` 只认创造模式玩家和
    /// `#bypasses_invulnerability` 的伤害。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): when set, `hurtServer` only accepts
    /// creative players and `#bypasses_invulnerability` damage.
    pub invulnerable: bool,
}

/// 点燃的 TNT，对应 `PrimedTnt`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimedTnt {
    /// 传送后爆炸不影响下界传送门，不随存档保留。
    /// After teleportation the blast ignores nether portals. This flag is transient.
    pub used_portal: bool,
    /// `fuse`，默认 80 tick。
    pub fuse: i32,
    /// 点燃者在当前维度的编号缓存。 / Cached runtime ID of the igniter.
    pub owner: Option<EntityUid>,
    /// 存档的点燃者身份。 / Persistent reference to the igniter.
    pub owner_uuid: Option<[u8; 16]>,
    /// `Entity.invulnerable`（存档 `Invulnerable`）：`PrimedTnt.hurtServer` 恒假，只有长矛
    /// 看它（`isInvulnerableToPiercingWeapon`）。
    ///
    /// `Entity.invulnerable` (saved as `Invulnerable`): `PrimedTnt.hurtServer` is always false,
    /// so only spears read it (`isInvulnerableToPiercingWeapon`).
    pub invulnerable: bool,
}

impl PrimedTnt {
    pub const DEFAULT_FUSE: i32 = 80;

    pub const fn new() -> Self {
        Self {
            fuse: Self::DEFAULT_FUSE,
            used_portal: false,
            owner: None,
            owner_uuid: None,
            invulnerable: false,
        }
    }
}

impl Default for PrimedTnt {
    fn default() -> Self {
        Self::new()
    }
}

/// 地上的物品，对应 `ItemEntity`。字段在 [`item`] 里读写。
///
/// A ground item, vanilla `ItemEntity`. [`item`] reads and writes the fields.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundItem {
    /// 存档的永久无敌标志。
    /// Permanent invulnerability from entity data.
    pub invulnerable: bool,
    pub stack: ItemStack,
    /// `age`。到 6000 消失，`-32768` 表示无限。
    ///
    /// `age`. The item vanishes at 6000. `-32768` means infinite.
    pub age: i32,
    /// `pickupDelay`。`32767` 表示永远捡不起来。
    ///
    /// `pickupDelay`. `32767` means the item can never be picked up.
    pub pickup_delay: i32,
    /// `health`，默认 5。
    pub health: i32,
    /// `bobOffs`。只在构造时取一次，不同步。
    ///
    /// `bobOffs`. Drawn once in the constructor and never synced.
    pub bob_offs: f32,
    /// 三参数构造要取速度，四参数构造不取。
    ///
    /// The position constructor draws a velocity. The delta constructor does not.
    pub(crate) roll_velocity: bool,
    /// `target`。只有这个 UUID 能捡。没有成就系统，丢出时可以先空着。
    ///
    /// `target`. Only this UUID can pick the item up.
    pub target: Option<[u8; 16]>,
    /// `thrower`：玩家亲手扔出（`createItemStackToDrop(.., thrownFromHand)`）时记下的扔出者，
    /// 生物捡起时 `onItemPickup` 按它触发 `THROWN_ITEM_PICKED_UP_BY_ENTITY`。
    ///
    /// `thrower`: who threw it by hand (`createItemStackToDrop(.., thrownFromHand)`); a mob
    /// picking it up runs `onItemPickup`, which awards `THROWN_ITEM_PICKED_UP_BY_ENTITY` to
    /// this player.
    pub thrower: Option<[u8; 16]>,
    /// 血量归零：下一处带上下文的驱动要跑 `ItemStack.onDestroyed` 再丢弃。
    ///
    /// Fatal damage: the next driver with a context runs `ItemStack.onDestroyed`.
    pub(crate) item_destroy_pending: bool,
    /// `Entity.invulnerableTime`：大于 0 时挡住不绕过无敌的伤害，`commonTick` 每刻减一，
    /// 存档写 `invulnerable_time`。闪电劈碎坐垫时掉落物拿 20。
    ///
    /// `Entity.invulnerableTime`: while positive it blocks damage that does not
    /// bypass invulnerability; `commonTick` counts it down and saves write
    /// `invulnerable_time`. A cushion broken by lightning gives its drop 20.
    pub invulnerable_time: i32,
    /// `Entity.isSilent`（`DATA_SILENT`）：静音的物品不播岩浆烧灼声，存档写 `Silent`。
    ///
    /// `Entity.isSilent` (`DATA_SILENT`): a silent item skips the lava burn sound and
    /// saves `Silent`.
    pub silent: bool,
}

/// 经验球，对应 `ExperienceOrb`。字段在 [`orb`] 里读写。
///
/// An experience orb, vanilla `ExperienceOrb`. [`orb`] holds its behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExperienceOrb {
    /// 静音实体跳过受伤声。
    /// Silent entities skip their hurt sounds.
    pub silent: bool,
    /// 存档的永久无敌标志。
    /// Permanent invulnerability from entity data.
    pub invulnerable: bool,
    /// `age`：到 6000 刻消失。
    pub age: i32,
    /// `health`，默认 5。
    pub health: i32,
    /// 同步的 `Value`，决定这一球值多少经验。
    pub value: i32,
    /// `count`：合并进来的球数。
    pub count: i32,
    /// 正在跟随的玩家；存档不写，读盘时为空。
    pub following: Option<EntityUid>,
}

impl ExperienceOrb {
    pub const DEFAULT_HEALTH: i32 = 5;
    pub const DEFAULT_VALUE: i32 = 0;
    pub const DEFAULT_COUNT: i32 = 1;

    pub const fn new(value: i32) -> Self {
        Self {
            invulnerable: false,
            silent: false,
            age: 0,
            health: Self::DEFAULT_HEALTH,
            value,
            count: Self::DEFAULT_COUNT,
            following: None,
        }
    }
}

/// 实体类型。物品堆不能 `Copy`，所以这个枚举也不再 `Copy`。
///
/// An item stack is not `Copy`, so neither is this enum.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityKind {
    FallingBlock(FallingBlock),
    Tnt(PrimedTnt),
    Item(GroundItem),
    ExperienceOrb(ExperienceOrb),
    /// 拴绳结，`LeashFenceKnotEntity`。
    ///
    /// A fence leash knot.
    LeashKnot(LeashKnot),
    /// 画，`Painting`。
    ///
    /// A painting, vanilla `Painting`.
    Painting(Box<hanging::Painting>),
    /// 物品展示框 / 荧光物品展示框，`ItemFrame` / `GlowItemFrame`。
    ///
    /// An item frame or glow item frame, vanilla `ItemFrame` / `GlowItemFrame`.
    ItemFrame(Box<hanging::ItemFrame>),
    Arrow(Box<arrow::Arrow>),
    /// 羊驼的口水。
    ///
    /// A llama's spit.
    LlamaSpit(Box<spit::LlamaSpit>),
    /// 扔出的鸡蛋。
    ///
    /// A thrown egg.
    Egg(Box<thrown_egg::ThrownEgg>),
    /// 扔出的喷溅药水。
    ///
    /// A thrown splash potion.
    SplashPotion(Box<splash_potion::SplashPotion>),
    /// 区域效果云，`AreaEffectCloud`。
    ///
    /// An area effect cloud, vanilla `AreaEffectCloud`.
    AreaEffectCloud(Box<area_effect_cloud::AreaEffectCloud>),
    /// 小火球，`SmallFireball`。
    ///
    /// A small fireball, vanilla `SmallFireball`.
    SmallFireball(Box<small_fireball::SmallFireball>),
    /// 大火球，`LargeFireball`（实体类型 `minecraft:fireball`）。
    ///
    /// A large fireball, vanilla `LargeFireball` (entity type `minecraft:fireball`).
    LargeFireball(Box<large_fireball::LargeFireball>),
    /// 闪电，`LightningBolt`。
    ///
    /// A lightning bolt, vanilla `LightningBolt`.
    LightningBolt(Box<lightning::LightningBolt>),
    /// 唤魔者尖牙，`EvokerFangs`。
    ///
    /// Evoker fangs, vanilla `EvokerFangs`.
    EvokerFangs(Box<evoker_fangs::EvokerFangs>),
    /// 不祥物品生成器，`OminousItemSpawner`。
    ///
    /// An ominous item spawner, vanilla `OminousItemSpawner`.
    OminousItemSpawner(Box<ominous_item_spawner::OminousItemSpawner>),
    /// 风弹，`WindCharge` / `BreezeWindCharge`。
    ///
    /// A wind charge, vanilla `WindCharge` / `BreezeWindCharge`.
    WindCharge(Box<wind_charge::WindCharge>),
    /// 凋灵之首，`WitherSkull`（普通 / 蓝色危险）。
    ///
    /// A wither skull, vanilla `WitherSkull` (normal / dangerous).
    WitherSkull(Box<wither_skull::WitherSkull>),
    /// 龙息弹，`DragonFireball`。
    ///
    /// A dragon fireball, vanilla `DragonFireball`.
    DragonFireball(Box<dragon_fireball::DragonFireball>),
    /// 潜影弹，`ShulkerBullet`。
    ///
    /// A shulker bullet, vanilla `ShulkerBullet`.
    ShulkerBullet(Box<shulker_bullet::ShulkerBullet>),
    /// 烟花火箭，`FireworkRocketEntity`。
    ///
    /// A firework rocket, vanilla `FireworkRocketEntity`.
    FireworkRocket(Box<firework_rocket::FireworkRocket>),
    /// 钓鱼浮漂，`FishingHook`。
    ///
    /// A fishing bobber, vanilla `FishingHook`.
    FishingHook(Box<fishing_hook::FishingHook>),
    /// 末影之眼，`EyeOfEnder`。
    ///
    /// An eye of ender, vanilla `EyeOfEnder`.
    EyeOfEnder(Box<eye_of_ender::EyeOfEnder>),
    /// 末影水晶，`EndCrystal`。
    ///
    /// An end crystal, vanilla `EndCrystal`.
    EndCrystal(Box<end_crystal::EndCrystal>),
    /// 生物。状态很大，装箱存。
    ///
    /// A mob. Its state is large, so it is boxed.
    Mob(Box<mob::Mob>),
    /// 矿车，`AbstractMinecart` 的各个子类。
    ///
    /// A minecart, one of the `AbstractMinecart` subclasses.
    Minecart(Box<minecart::Minecart>),
    /// 船 / 竹筏 / 运输船，对应 `AbstractBoat`。不是生物，也没有 `Mob` 状态。
    ///
    /// A boat / raft / chest boat, vanilla `AbstractBoat`. Not a mob; it has no
    /// `Mob` state of its own.
    Boat(Box<boat::Boat>),
    /// 展示实体、交互实体和标记，见 [`decor`]。数据放在 `Arc` 里，两半共用。
    ///
    /// Displays, interactions and markers, see [`decor`]. The data sits in an
    /// `Arc` shared by both row halves.
    Decor(std::sync::Arc<decor::Decor>),
    /// 坐垫，`Cushion`。
    ///
    /// A cushion, vanilla `Cushion`.
    Cushion(Box<cushion::Cushion>),
}

impl EntityKind {
    /// 已接入对应传送门的非生物实体在 `getDimensionChangingDelay` 上属于哪一类；没接的、
    /// `canUsePortal` 恒假的（鱼钩）是 `None`（碰到门不计时）。
    ///
    /// The `getDimensionChangingDelay` class of a non-mob entity wired to this
    /// portal; `None` for the ones not wired and for those whose
    /// `canUsePortal` is always false (fishing hooks).
    pub(crate) fn portal_delay(&self) -> Option<crate::portal_travel::DelayKind> {
        use crate::portal_travel::DelayKind;
        let generic = DelayKind::Other {
            first_passenger_is_player: false,
        };
        match self {
            Self::Item(_) | Self::FallingBlock(_) | Self::Tnt(_) | Self::ExperienceOrb(_) => {
                Some(generic)
            }
            Self::Minecart(_) | Self::Boat(_) => Some(DelayKind::Vehicle),
            Self::Arrow(_)
            | Self::LlamaSpit(_)
            | Self::Egg(_)
            | Self::SplashPotion(_)
            | Self::SmallFireball(_)
            | Self::LargeFireball(_)
            | Self::WindCharge(_)
            | Self::WitherSkull(_)
            | Self::DragonFireball(_)
            | Self::ShulkerBullet(_)
            | Self::FireworkRocket(_) => Some(DelayKind::Projectile),
            _ => None,
        }
    }

    /// `ThrowableProjectile.canUsePortal`：扔出的物品（鸡蛋、雪球、珍珠、药水……）恒为真，
    /// 不看骑乘。
    ///
    /// `ThrowableProjectile.canUsePortal` is always true for thrown items,
    /// riding or not.
    pub(crate) fn portal_ignores_riding(&self) -> bool {
        matches!(self, Self::Egg(_) | Self::SplashPotion(_))
    }

    /// 走 `Projectile.hurtServer` 的投射物（箭、口水、扔出的物品、药水、烟花）的
    /// `Entity.invulnerable`；别的种类是假。浮漂不存档，恒假。
    ///
    /// `Entity.invulnerable` of the projectiles taking `Projectile.hurtServer` (arrows, spit,
    /// thrown items, potions and fireworks); false for other kinds. Hooks are never saved.
    pub(crate) fn projectile_invulnerable(&self) -> bool {
        match self {
            Self::Arrow(arrow) => arrow.invulnerable,
            Self::LlamaSpit(spit) => spit.invulnerable,
            Self::Egg(egg) => egg.invulnerable,
            Self::SplashPotion(potion) => potion.invulnerable,
            Self::FireworkRocket(rocket) => rocket.invulnerable,
            _ => false,
        }
    }

    /// 注册表 ID，发 `add_entity` 包时用。
    pub fn entity_type(&self) -> i32 {
        match self {
            Self::FallingBlock(_) => mc_bamboo_data::registries::entity_type::FALLING_BLOCK,
            Self::Tnt(_) => mc_bamboo_data::registries::entity_type::TNT,
            Self::Item(_) => mc_bamboo_data::registries::entity_type::ITEM,
            Self::ExperienceOrb(_) => mc_bamboo_data::registries::entity_type::EXPERIENCE_ORB,
            Self::LeashKnot(_) => mc_bamboo_data::registries::entity_type::LEASH_KNOT,
            Self::Painting(_) => mc_bamboo_data::registries::entity_type::PAINTING,
            Self::ItemFrame(frame) => frame.entity_type(),
            Self::Arrow(arrow) => arrow.variant.entity_type(),
            Self::LlamaSpit(_) => mc_bamboo_data::registries::entity_type::LLAMA_SPIT,
            Self::Egg(egg) => egg.kind.entity_type(),
            Self::SplashPotion(potion) => potion.variant.entity_type(),
            Self::AreaEffectCloud(_) => mc_bamboo_data::registries::entity_type::AREA_EFFECT_CLOUD,
            Self::SmallFireball(_) => mc_bamboo_data::registries::entity_type::SMALL_FIREBALL,
            Self::LargeFireball(_) => mc_bamboo_data::registries::entity_type::FIREBALL,
            Self::LightningBolt(_) => mc_bamboo_data::registries::entity_type::LIGHTNING_BOLT,
            Self::EvokerFangs(_) => mc_bamboo_data::registries::entity_type::EVOKER_FANGS,
            Self::OminousItemSpawner(_) => {
                mc_bamboo_data::registries::entity_type::OMINOUS_ITEM_SPAWNER
            }
            Self::WindCharge(charge) => charge.variant.entity_type(),
            Self::WitherSkull(_) => mc_bamboo_data::registries::entity_type::WITHER_SKULL,
            Self::DragonFireball(_) => mc_bamboo_data::registries::entity_type::DRAGON_FIREBALL,
            Self::ShulkerBullet(_) => mc_bamboo_data::registries::entity_type::SHULKER_BULLET,
            Self::FireworkRocket(_) => mc_bamboo_data::registries::entity_type::FIREWORK_ROCKET,
            Self::FishingHook(_) => mc_bamboo_data::registries::entity_type::FISHING_BOBBER,
            Self::EyeOfEnder(_) => mc_bamboo_data::registries::entity_type::EYE_OF_ENDER,
            Self::EndCrystal(_) => mc_bamboo_data::registries::entity_type::END_CRYSTAL,
            Self::Mob(mob) => mob.mob_type.entity_type(),
            Self::Minecart(cart) => cart.entity_type,
            Self::Boat(boat) => boat.entity_type,
            Self::Decor(decor) => decor.entity_type(),
            Self::Cushion(_) => mc_bamboo_data::registries::entity_type::CUSHION,
        }
    }

    /// `EntityDimensions`。
    pub fn dimensions(&self) -> (f32, f32) {
        if let Self::Mob(mob) = self {
            return mob.dimensions();
        }
        if let Self::Decor(decor) = self {
            return decor.dimensions();
        }
        if let Self::LeashKnot(_) = self {
            return (0.375, 0.5);
        }
        if let Self::AreaEffectCloud(cloud) = self {
            return cloud.dimensions();
        }
        let facts = &entity_types::FACTS[self.entity_type() as usize];
        (facts.width, facts.height)
    }

    /// 不按尺寸算碰撞箱的种类：潜影贝的（张开方向，物理开合量）。
    ///
    /// Kinds whose box is not the dimensions box: the shulker's (opening
    /// direction, physical peek).
    pub fn box_override(&self) -> Option<BoxOverride> {
        match self {
            Self::Mob(mob) if mob.mob_type == mob::MobType::Shulker => {
                let (direction, peek) = mob.shulker.box_override();
                Some(BoxOverride::Shulker(direction, peek))
            }
            _ => None,
        }
    }

    pub fn mob(&self) -> Option<&mob::Mob> {
        match self {
            Self::Mob(mob) => Some(mob),
            _ => None,
        }
    }

    pub fn mob_mut(&mut self) -> Option<&mut mob::Mob> {
        match self {
            Self::Mob(mob) => Some(mob),
            _ => None,
        }
    }

    pub const fn is_falling_block(&self) -> bool {
        matches!(self, Self::FallingBlock(_))
    }
}

/// 一次移动，官方的 `Entity.Movement`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Movement {
    pub from: Vec3,
    pub to: Vec3,
    /// `axisDependentOriginalMovement`：`move` 记下的原始位移，按轴拆开检查时用。
    pub original: Option<Vec3>,
}

/// 实体自己的 tick 之外记下的同步请求：官方 `Entity.needsSync`（`push`）和 `syncVelocity`
/// （`markHurt`）的计数版。官方的两个布尔只在 `ServerEntity.sendChanges` 里清掉；Bamboo 不少
/// 种类在自己的 tick 开头清同名字段，爆炸这类别人发起的推动和受伤要是写进那些字段，排在后面
/// tick 的实体会先把它抹掉。计数只增不减，追踪器记着上次看到的值，变了就当这一刻置过标志。
///
/// Sync requests raised outside the entity's own tick: counting versions of vanilla
/// `Entity.needsSync` (`push`) and `syncVelocity` (`markHurt`). Vanilla clears the two flags
/// only in `ServerEntity.sendChanges`, while many Bamboo kinds clear their per-kind fields at
/// the start of their own tick, so a push or hurt from someone else (an explosion) written
/// there would be wiped by an entity that ticks later. The counters only grow; the tracker
/// remembers the last values it saw and treats a change as the flag being set this tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutsideSync {
    /// `Entity.push` 的次数（官方置 `needsSync`）。
    ///
    /// Number of `Entity.push` calls (vanilla sets `needsSync`).
    pub pushed: u16,
    /// `Entity.markHurt` 的次数（官方置 `syncVelocity`）。
    ///
    /// Number of `Entity.markHurt` calls (vanilla sets `syncVelocity`).
    pub hurt: u16,
}

/// 与按当前坐标和尺寸构造的盒子不同的碰撞箱。
/// Collision boxes that differ from the current position and dimensions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BoxOverride {
    /// 张开方向和物理开合量。 / Opening direction and physical peek.
    Shulker(mc_bamboo_core::Direction, f32),
    /// 倒挂前的盒底。 / Bottom of the box before hanging.
    Bat(f64),
}

/// 一个实体。
///
/// 官方 `Entity` 里和这两种实体有关的字段都在这里。方向、乘客、载具、火这些没有。
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    /// 实体的持久身份。 / Persistent entity identity.
    pub uuid: [u8; 16],
    /// 载具的有序乘客。 / The riders in boarding order.
    pub passengers: crate::entity::riding::Passengers,
    pub(crate) uuid_assigned: bool,
    pub(crate) uuid_reserved: bool,
    pub id: i32,
    pub kind: EntityKind,
    /// `Entity.dimensions` 的（宽，高）。生物长大时会变，所以存在实体上，不从 `kind` 推。
    ///
    /// The (width, height) of `Entity.dimensions`; stored because mobs change size.
    pub dimensions: (f32, f32),
    /// 实体刻中种类数据暂时拆出时仍要读到的碰撞箱。
    /// Collision shape while the kind is detached during a tick.
    pub box_override: Option<BoxOverride>,
    pub position: Vec3,
    pub delta: Vec3,
    /// 上一 tick 的位置，官方的 `xo`、`yo`、`zo`。
    pub old_position: Vec3,
    /// 上两次 baseTick 之间的位移，动能武器按它算相对速度。 / Displacement between base ticks used for kinetic hits.
    pub known_speed: Vec3,
    pub(crate) last_known_position: Vec3,
    pub on_ground: bool,
    pub horizontal_collision: bool,
    pub vertical_collision: bool,
    pub vertical_collision_below: bool,
    /// `fallDistance`。官方是 `double`，每次只把这一格的位移截成 `float` 再加进来。
    pub fall_distance: f64,
    /// `tickCount`。
    pub tick_count: i32,
    /// 最近一次攻击的活体目标和攻击者自己的刻数。
    /// The last living victim and the attacker's tick count at impact.
    pub last_hurt_mob: Option<(EntityUid, i32)>,
    /// `mainSupportingBlockPos`。
    pub main_supporting_block: Option<BlockPos>,
    pub(crate) item_no_physics: bool,
    pub(crate) piston_deltas: Option<Box<piston::PistonDeltas>>,
    /// `onGroundNoBlocks`。
    pub on_ground_no_blocks: bool,
    /// `wasTouchingWater`。
    pub in_water: bool,
    /// `isRemoved()`。
    pub removed: bool,
    /// 实体真正离场时报告。 / Cause reported when the row leaves.
    pub removal_reason: hooks::RemoveReason,
    /// `LivingEntity.skipDropExperience` 的实体壳镜像：供 `with_mob` 期间 `me.kind`
    /// 临时移出时由催发体与 `AwardDeathExperience` 直接读写，退出 `with_mob` 后回写 `Mob`。
    ///
    /// Shell mirror of `LivingEntity.skipDropExperience` so catalyst delivery and
    /// `AwardDeathExperience` can read/set it while `with_mob` has moved `me.kind` out;
    /// synced back into `Mob` when `with_mob` returns.
    pub(crate) experience_consumed: bool,
    /// `stuckSpeedMultiplier`：蜘蛛网、细雪压扁位移用的。
    pub(crate) stuck_speed_multiplier: Vec3,
    /// `movementThisTick`：这一 tick 里 `move` 记下的移动。
    pub(crate) movement_this_tick: Vec<Movement>,
    /// `finalMovementsThisTick`。
    pub(crate) final_movements: Vec<Movement>,
    /// `requiresPrecisePosition`：这个 tick 撞到过东西，同步时不能偷懒。
    pub(crate) requires_precise_position: bool,
    /// `Entity.syncPosition` 在反弹后让追踪器立即运行同步周期。
    /// `Entity.syncPosition` schedules a tracking update immediately after a bounce.
    pub(crate) sync_position: bool,
    /// 别人发起的 `push` / `markHurt`，见 [`OutsideSync`]。
    ///
    /// `push` / `markHurt` raised by others; see [`OutsideSync`].
    pub(crate) outside_sync: OutsideSync,

    /// 最近一次 baseTick 发布的着火标志。
    /// Burning flag published by the latest base tick.
    pub(crate) shared_burning: bool,
    /// 共用方块接触路径上的非活体冻结值。
    /// Non-living frozen ticks in the shared block-contact path.
    pub(crate) ticks_frozen: i32,
    /// 这个实体自己的随机源，官方的 `this.random`。
    pub random: JavaRandom,
    /// `yRot`。物品构造时取一次，配对时发给客户端。
    ///
    /// `yRot`. An item draws it once in the constructor and sends it when pairing.
    pub y_rot: f32,
    /// `firstTick`。物品的 `baseTick` 用它判断岩浆和溅水。
    ///
    /// `firstTick`. An item's `baseTick` uses it for lava and the splash.
    pub first_tick: bool,
    /// `remainingFireTicks`。
    pub remaining_fire_ticks: i32,
    /// `Entity.vehicle`：骑着的载具。玩家乘客不进实体表，所以只记实体乘客。
    ///
    /// `Entity.vehicle`: the ridden vehicle. Player passengers are not in the
    /// entity table, so only entity passengers are tracked here.
    pub vehicle: Option<EntityUid>,
    /// `Entity.boardingCooldown`：下车后 60 刻内不能再上。
    ///
    /// `Entity.boardingCooldown`: 60 ticks after dismounting before another mount.
    pub boarding_cooldown: i32,
    /// `Entity.tags`（`/tag` 和选择器 `tag=`），按官方 `HashSet` 的遍历顺序存。生物的标签在
    /// [`mob::Mob::tags`] 里，这一份只给别的实体用；读写都走 [`Entity::tags`] /
    /// [`Entity::tags_mut`]。
    ///
    /// `Entity.tags` (`/tag` and the `tag=` selector), kept in the official `HashSet`
    /// iteration order. A mob's tags live in [`mob::Mob::tags`]; this copy serves the
    /// other entities. Go through [`Entity::tags`] / [`Entity::tags_mut`].
    pub tags: Vec<String>,
    /// 标签集合扩容后保留的桶数。Bucket count retained after tag set growth.
    pub tag_capacity: mc_bamboo_protocol::components::java_hash::TagCapacity,
    /// 其余实体的基类自定义名。 / Base custom name for other entity kinds.
    pub base_name: Option<Box<mc_bamboo_nbt::Tag>>,
    /// `Entity.portalCooldown`，生物的在 [`mob::Mob::portal_cooldown`] 里，这一份只给别的实体用。
    ///
    /// `Entity.portalCooldown`; a mob's lives in [`mob::Mob::portal_cooldown`],
    /// this copy serves the other entities.
    pub portal_cooldown: i32,
    /// `Entity.portalProcess`：站在传送门里的计时。
    ///
    /// `Entity.portalProcess`: the timer of standing in a portal.
    pub portal_process: Option<crate::portal_travel::PortalProcess>,
}

impl Entity {
    /// 新建一个实体。ID 在 [`Entities::spawn`] 里分配。
    pub fn new(kind: EntityKind, position: Vec3) -> Self {
        let dimensions = kind.dimensions();
        let box_override = kind.box_override();
        Self {
            id: 0,
            uuid: [0; 16],
            passengers: Default::default(),
            uuid_assigned: false,
            uuid_reserved: false,
            kind,
            dimensions,
            box_override,
            position,
            delta: Vec3::default(),
            old_position: position,
            known_speed: Vec3::default(),
            last_known_position: position,
            on_ground: false,
            horizontal_collision: false,
            vertical_collision: false,
            vertical_collision_below: false,
            fall_distance: 0.0,
            tick_count: 0,
            last_hurt_mob: None,
            main_supporting_block: None,
            item_no_physics: false,
            piston_deltas: None,
            on_ground_no_blocks: false,
            in_water: false,
            removed: false,
            removal_reason: hooks::RemoveReason::Other,
            experience_consumed: false,
            stuck_speed_multiplier: Vec3::default(),
            movement_this_tick: Vec::new(),
            final_movements: Vec::new(),
            requires_precise_position: false,
            sync_position: false,
            outside_sync: OutsideSync::default(),
            shared_burning: false,
            ticks_frozen: 0,
            random: JavaRandom::new(ENTITY_RANDOM_SEED),
            y_rot: 0.0,
            first_tick: true,
            remaining_fire_ticks: 0,
            vehicle: None,
            boarding_cooldown: 0,
            tags: Vec::new(),
            tag_capacity: Default::default(),
            base_name: None,
            portal_cooldown: 0,
            portal_process: None,
        }
    }

    /// `Entity.push(Vec3)` 的同步那一半：官方置 `needsSync`，这里把计数加一。
    ///
    /// The sync half of `Entity.push(Vec3)`: vanilla sets `needsSync`; this bumps the counter.
    pub(crate) fn mark_pushed(&mut self) {
        self.outside_sync.pushed = self.outside_sync.pushed.wrapping_add(1);
    }

    /// `Entity.markHurt` 的同步那一半：官方置 `syncVelocity`，这里把计数加一。
    ///
    /// The sync half of `Entity.markHurt`: vanilla sets `syncVelocity`; this bumps the counter.
    pub(crate) fn mark_hurt_sync(&mut self) {
        self.outside_sync.hurt = self.outside_sync.hurt.wrapping_add(1);
    }

    /// 基类火刻倒数和共享标志；普通弹射物的周期性伤害设置速度同步。
    /// Base fire countdown and shared flag. Fire damage marks ordinary projectiles for velocity sync.
    pub(super) fn tick_base_fire(&mut self, lava: bool) {
        if self.remaining_fire_ticks > 0 {
            if crate::state::fire_immune_entity_type(self.kind.entity_type()) {
                self.remaining_fire_ticks = 0;
            } else {
                if matches!(
                    self.kind,
                    EntityKind::FishingHook(_) | EntityKind::LlamaSpit(_)
                ) && self.remaining_fire_ticks % 20 == 0
                    && (self.first_tick || !lava)
                    && !self.kind.projectile_invulnerable()
                {
                    self.mark_hurt_sync();
                }
                self.remaining_fire_ticks -= 1;
            }
        }
        self.shared_burning = self.remaining_fire_ticks > 0;
        self.first_tick = false;
    }

    /// 设置构造或读档取得的 UUID。种类代码没有自己的副本，一律读 [`Self::uuid`]。
    /// Install a constructed or loaded UUID. Kind code keeps no copy and reads [`Self::uuid`].
    pub fn set_uuid(&mut self, uuid: [u8; 16]) {
        self.uuid = uuid;
        self.uuid_assigned = true;
    }

    /// `Entity.entityTags()`：生物读 [`mob::Mob::tags`]，别的实体读自己的一份。
    ///
    /// `Entity.entityTags()`: a mob reads [`mob::Mob::tags`]; other entities their own copy.
    pub fn tags(&self) -> &[String] {
        match &self.kind {
            EntityKind::Mob(mob) => &mob.tags,
            _ => &self.tags,
        }
    }

    /// [`Entity::tags`] 的可变版本。
    ///
    /// The mutable form of [`Entity::tags`].
    pub fn tags_mut(&mut self) -> &mut Vec<String> {
        match &mut self.kind {
            EntityKind::Mob(mob) => &mut mob.tags,
            _ => &mut self.tags,
        }
    }

    /// 实体基类或类别持有的自定义名。 / Read the entity's custom name.
    pub fn custom_name(&self) -> Option<&mc_bamboo_nbt::Tag> {
        match &self.kind {
            EntityKind::Mob(v) => v.custom_name.as_ref(),
            EntityKind::Boat(v) => v.custom_name.as_ref(),
            EntityKind::Minecart(v) => v.custom_name.as_ref(),
            EntityKind::Painting(v) => v.custom_name.as_ref(),
            EntityKind::ItemFrame(v) => v.custom_name.as_ref(),
            EntityKind::Decor(v) => v.base.custom_name.as_ref(),
            EntityKind::Cushion(v) => v.base.custom_name.as_ref(),
            _ => self.base_name.as_deref(),
        }
    }
    /// 写入或清除自定义名。 / Set or clear the entity's custom name.
    pub fn set_custom_name(&mut self, name: Option<mc_bamboo_nbt::Tag>) {
        match &mut self.kind {
            EntityKind::Mob(v) => v.custom_name = name,
            EntityKind::Boat(v) => v.custom_name = name,
            EntityKind::Minecart(v) => v.custom_name = name,
            EntityKind::Painting(v) => v.custom_name = name,
            EntityKind::ItemFrame(v) => v.custom_name = name,
            EntityKind::Decor(v) => std::sync::Arc::make_mut(v).base.custom_name = name,
            EntityKind::Cushion(v) => v.base.custom_name = name,
            _ => self.base_name = name.map(Box::new),
        }
    }
    /// 更新速度并通知观察者。 / Update motion and synchronize it to watchers.
    pub fn set_velocity(&mut self, velocity: Vec3) {
        self.delta = velocity;
        self.mark_hurt_sync();
    }
    /// 下落方块，位置是方块的中心、底部。
    pub fn falling_block(pos: BlockPos, state: BlockState) -> Self {
        let position = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        Self::new(
            EntityKind::FallingBlock(FallingBlock::new(state, pos)),
            position,
        )
    }

    /// 点燃的 TNT，位置是方块的底心。`angle` 是 `level.getRandom().nextDouble()`，
    /// 调用方负责取数，这样和方块逻辑共用同一个随机源。
    ///
    /// `angle` is `level.getRandom().nextDouble()`. The caller draws it so block logic
    /// and the entity share one random source.
    pub fn primed_tnt(position: Vec3, angle: f64) -> Self {
        let mut entity = Self::new(EntityKind::Tnt(PrimedTnt::new()), position);
        // `(float) (Math.PI * 2)`，官方先算成 `float` 再乘。
        // Official casts `Math.PI * 2` to `float` before multiplying.
        let full_turn = f64::from((std::f64::consts::PI * 2.0) as f32);
        let rotation = angle * full_turn;
        entity.delta = Vec3::new(
            -rotation.sin() * 0.02,
            f64::from(0.2_f32),
            -rotation.cos() * 0.02,
        );
        entity
    }

    /// `getDimensions` 对应的碰撞盒；悬挂实体走自己的 `calculateBoundingBox`。
    pub fn bounding_box(&self) -> Aabb {
        match &self.kind {
            EntityKind::Painting(p) => p.bounding_box(),
            EntityKind::ItemFrame(f) => f.bounding_box(),
            _ => {
                let mut feet = self.position;
                if let Some(BoxOverride::Bat(y)) = self.box_override
                    && feet.y == mob::bat::hanging_y(y, self.dimensions.1)
                {
                    feet.y = y;
                }
                self.make_bounding_box_at(feet)
            }
        }
    }

    /// `blockPosition()`。
    pub fn block_position(&self) -> BlockPos {
        BlockPos::containing(self.position)
    }

    /// `getY(progress)`。
    pub fn y_at(&self, progress: f64) -> f64 {
        self.position.y + f64::from(self.dimensions.1) * progress
    }

    /// 非生物实体的 `handlePortal`（`baseTick` 里下车冷却之后）：计时到了就发
    /// [`ctx::Command::portal_transit`]，由游戏层送去另一个维度。
    ///
    /// `handlePortal` of a non-mob entity (in `baseTick`, after the boarding
    /// cooldown): when the timer fires, emit
    /// [`ctx::Command::portal_transit`] for the game layer to send the
    /// entity to the other dimension.
    pub(crate) fn handle_portal(
        &mut self,
        ctx: &mut dyn ctx::EntityCtx,
        delay: crate::portal_travel::DelayKind,
    ) -> bool {
        if crate::portal_travel::PortalState::idle(self.portal_cooldown, self.portal_process) {
            return false;
        }
        let can_use =
            self.kind.portal_ignores_riding() || (self.vehicle.is_none() && !self.removed);
        let entry = crate::portal_travel::PortalState::run(
            &mut self.portal_cooldown,
            &mut self.portal_process,
            |state| state.tick(can_use, 0, delay),
        );
        if let Some(entry) = entry {
            let kind = self.portal_process.map(|process| process.kind);
            ctx.emit(ctx::Command::portal_transit(kind, entry), self);
            return true;
        }
        false
    }

    /// 同维度传送到新的坐标，保留速度和朝向。
    ///
    /// Teleport within a dimension, preserving velocity and rotation.
    pub fn teleport_preserving_motion(&mut self, position: Vec3) {
        self.position = position;
        self.old_position = position;
        self.sync_position = true;
    }

    /// `commonTick()`：`ServerLevel.tickNonPassenger` 在 `tick()` 之前调它。
    ///
    /// Advances the shared timers before the entity-specific tick.
    pub(crate) fn common_tick(&mut self) {
        if let Some(item) = self.ground_mut()
            && item.invulnerable_time > 0
        {
            item.invulnerable_time -= 1;
        }
        self.old_position = self.position;
        self.tick_count += 1;
        if self.boarding_cooldown > 0 {
            self.boarding_cooldown -= 1;
        }
    }

    /// 这个 tick 的 `tick()`。逻辑只看得到上下文接口，见 [`ctx`]。
    pub(crate) fn tick(&mut self, ctx: &mut dyn ctx::EntityCtx) {
        self.tick_until_command::<false>(ctx);
    }

    pub(crate) fn tick_until_command<const STOP: bool>(
        &mut self,
        ctx: &mut dyn ctx::EntityCtx,
    ) -> Option<minecart::PausedCart> {
        self.sync_position = false;
        let plan = ctx.throttle_plan();
        // 休眠档每刻只推进计时器，不跑物理、不取随机数。全速 / 降频档和官方
        // 逐刻路径完全相同；降频只收窄 `living::server_ai_step` 里的决策段。
        if plan.tier.is_sleep() && !plan.no_active_move {
            if matches!(self.kind, EntityKind::Mob(_)) {
                let mut kind = std::mem::replace(&mut self.kind, EntityKind::Tnt(PrimedTnt::new()));
                if let EntityKind::Mob(mob) = &mut kind {
                    mob::throttle::sleep_mob_timers(self, mob);
                }
                self.kind = kind;
            } else {
                mob::throttle::sleep_other_timers(self);
            }
            return None;
        }
        self.known_speed = if self.tick_count == 0 {
            Vec3::default()
        } else {
            self.position.subtract(self.last_known_position)
        };
        self.last_known_position = self.position;
        // 生物在 `commonTick` 之前还要跑 `checkDespawn`，整段自己管。
        // Mobs run `checkDespawn` before `commonTick`, so they handle the whole tick.
        if matches!(self.kind, EntityKind::Mob(_)) {
            mob::living::tick(self, ctx, plan);
            return None;
        }
        self.common_tick();
        // `Entity.baseTick` / 载具自己的 `tick` 里的 `handlePortal`。
        // 触发传送时官方在 `baseTick` 当场拷贝实体到目标维度，不再以原维度的本刻移动改写新实体。
        // `handlePortal` from `Entity.baseTick` or the vehicles' own `tick`.
        // On transit vanilla copies the entity inside `baseTick`, so stop here
        // instead of advancing source-dimension physics first.
        if !self.kind.is_falling_block()
            && let Some(delay) = self.kind.portal_delay()
            && self.handle_portal(ctx, delay)
        {
            return None;
        }
        match &self.kind {
            EntityKind::FallingBlock(_) => falling::tick_falling_block(self, ctx),
            &EntityKind::Tnt(data) => tnt::tick_tnt(self, data, ctx),
            EntityKind::Item(_) => Entity::tick_item(self, ctx),
            EntityKind::ExperienceOrb(_) => orb::tick_orb(self, ctx),
            EntityKind::Arrow(_) => arrow::tick(self, ctx),
            EntityKind::LlamaSpit(_) => spit::tick(self, ctx),
            EntityKind::Egg(_) => thrown_egg::tick(self, ctx),
            EntityKind::SplashPotion(_) => splash_potion::tick(self, ctx),
            EntityKind::AreaEffectCloud(_) => area_effect_cloud::tick(self, ctx),
            EntityKind::SmallFireball(_) | EntityKind::LargeFireball(_) => {
                small_fireball::tick(self, ctx);
            }
            EntityKind::LightningBolt(_) => lightning::tick(self, ctx),
            EntityKind::EvokerFangs(_) => evoker_fangs::tick(self, ctx),
            EntityKind::OminousItemSpawner(_) => {
                ominous_item_spawner::tick(self, ctx);
            }
            EntityKind::WindCharge(_) => wind_charge::tick(self, ctx),
            EntityKind::WitherSkull(_) => wither_skull::tick(self, ctx),
            EntityKind::DragonFireball(_) => dragon_fireball::tick(self, ctx),
            EntityKind::ShulkerBullet(_) => shulker_bullet::tick(self, ctx),
            EntityKind::FireworkRocket(_) => firework_rocket::tick(self, ctx),
            EntityKind::FishingHook(_) => fishing_hook::tick(self, ctx),
            EntityKind::EyeOfEnder(_) => eye_of_ender::tick(self, ctx),
            EntityKind::EndCrystal(_) => end_crystal::tick(self, ctx),
            EntityKind::LeashKnot(_) => leash_knot::tick(self, ctx),
            EntityKind::Decor(_) => decor::tick(self),
            EntityKind::Cushion(_) => cushion::tick(self, ctx),
            EntityKind::Boat(_) => boat::tick(self, ctx),
            EntityKind::Painting(_) => hanging::tick_painting(self, ctx),
            EntityKind::ItemFrame(_) => hanging::tick_item_frame(self, ctx),
            EntityKind::Mob(_) => {}
            EntityKind::Minecart(_) => return minecart::tick::<STOP>(self, ctx),
        }
        None
    }

    /// `new ExperienceOrb(level, pos, Vec3.ZERO, value)`：构造时的朝向和初速度
    /// 由 [`orb::finish_spawn`] 在实体拿到种子之后取。
    ///
    /// Vanilla's orb constructor. [`orb::finish_spawn`] draws its facing and
    /// initial velocity once the entity has its seed.
    pub fn experience_orb(position: Vec3, value: i32) -> Self {
        Self::new(
            EntityKind::ExperienceOrb(ExperienceOrb::new(value)),
            position,
        )
    }

    /// `EntityType.COW.create`：构造函数链。UUID 和朝向的随机数在
    /// [`EntityStore::spawn`] 设好随机源以后取，见 [`Entity::finish_mob_random`]。
    pub fn cow(position: Vec3) -> Self {
        Self::mob_of(mob::MobType::Cow, position)
    }

    /// `EntityType.ZOMBIE.create`。
    pub fn zombie(position: Vec3) -> Self {
        Self::mob_of(mob::MobType::Zombie, position)
    }

    /// `EntityType.HUSK.create`。
    pub fn husk(position: Vec3) -> Self {
        Self::mob_of(mob::MobType::Husk, position)
    }

    /// `AbstractMinecart.createMinecart` 生成的一辆矿车。
    ///
    /// A minecart as created by `AbstractMinecart.createMinecart`.
    pub fn minecart(kind: minecart::MinecartKind, position: Vec3) -> Self {
        Self::new(
            EntityKind::Minecart(Box::new(minecart::Minecart::new(kind))),
            position,
        )
    }

    /// 船 / 竹筏 / 运输船，`EntityType.create`。木种、筏和运输由 `entity_type` 决定。
    ///
    /// A boat / raft / chest boat, vanilla `EntityType.create`. The wood, raft
    /// and chest variants are all chosen by `entity_type`.
    pub fn boat(entity_type: i32, position: Vec3) -> Self {
        Self::new(
            EntityKind::Boat(Box::new(boat::Boat::new(entity_type))),
            position,
        )
    }

    /// 按注册表类型构造生物；未知类型返回 `None`，调用方按命令失败处理。
    pub fn by_mob_type(kind: mob::MobType, position: Vec3) -> Self {
        let mut entity = Self::new(EntityKind::Mob(Box::new(mob::Mob::new(kind))), position);
        // `Panda` 构造函数：成年时打开捡物。
        // The `Panda` constructor enables loot pickup for adults.
        // `Villager` 构造函数无条件打开捡物。
        if matches!(kind, mob::MobType::Panda | mob::MobType::Villager)
            && let Some(mob) = entity.kind.mob_mut()
        {
            mob.can_pick_up_loot = true;
        }
        entity
    }

    /// 载具放置时应用 `EntityType.appendComponentsConfig` 的自定义名。
    ///
    /// Apply the custom name from the placed vehicle stack.
    pub(crate) fn apply_vehicle_stack_name(&mut self, stack: &ItemStack) {
        self.custom_name_from_stack(stack);
    }

    /// `Entity.applyComponentsFromItemStack`：读物品解析后的 `CUSTOM_NAME`，
    /// 显式补丁或移除都盖过物品默认组件。
    ///
    /// `Entity.applyComponentsFromItemStack`: read the resolved `CUSTOM_NAME`,
    /// where an explicit patch or removal overrides the item's defaults.
    pub(crate) fn custom_name_from_stack(&mut self, stack: &ItemStack) {
        let patch = stack.patch();
        let name = match mc_bamboo_protocol::components::defaults::resolve(
            stack.item,
            &patch,
            mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
        ) {
            Some(mc_bamboo_protocol::components::ComponentValue::CustomName(name)) => {
                Some(name.tag().clone())
            }
            _ => None,
        };
        let destination = match &mut self.kind {
            EntityKind::Boat(boat) => &mut boat.custom_name,
            EntityKind::Minecart(cart) => &mut cart.custom_name,
            _ => return,
        };
        *destination = name;
    }

    fn mob_of(kind: mob::MobType, position: Vec3) -> Self {
        Self::by_mob_type(kind, position)
    }

    /// 构造函数里的随机数：`Entity` 的 UUID 两个 `nextLong`，`LivingEntity` 的
    /// `yRot = nextFloat() * 6.2831855F`（弧度当角度用，官方就是这样）。
    pub fn finish_mob_random(&mut self) {
        let EntityKind::Mob(mob) = &mut self.kind else {
            return;
        };
        self.y_rot = self.random.next_float() * 6.283_185_5;
        mob.y_head_rot = self.y_rot;
        if mob.mob_type == mob::MobType::ZombieVillager {
            // `ZombieVillager.defineSynchedData` 在 `Entity` 构造函数里跑，
            // 随机职业的 `nextInt(size)` 比 LivingEntity 的朝向更早。
            //
            // `ZombieVillager.defineSynchedData` runs in the `Entity` constructor;
            // the random profession's `nextInt(size)` precedes the facing draw.
            mob::zombie_villager::configure_new(mob, &mut self.random);
        }
        if mob.mob_type == mob::MobType::Rabbit {
            // 兔子构造时抽取一次头部闲置动画延迟；只在客户端使用其结果。
            // The rabbit constructor draws a head-idle delay used only by the client.
            let _ = self.random.next_int_bounded(40);
        }
        if mob.mob_type == mob::MobType::Fox {
            // `Mob` 构造函数里 `registerGoals` 建 `SleepGoal`，字段初始化取一次倒计时。
            // `registerGoals` in the `Mob` constructor draws the `SleepGoal` countdown.
            let countdown = mob::fox::sleep_countdown(&mut self.random);
            mob::fox::set_sleep_countdown(mob, countdown);
        }
        if mob::fish::is_schooling(mob.mob_type) {
            mob::fish::init_flock(mob, &mut self.random);
        }
        if mob.mob_type == mob::MobType::Chicken {
            // `Chicken` 构造函数最后的 `eggTime = nextInt(6000) + 6000`。
            // The `Chicken` constructor's trailing `eggTime = nextInt(6000) + 6000`.
            mob.egg_time = self.random.next_int_bounded(6000) + 6000;
        }
        if mob.mob_type.is_cube_mob() {
            mob.cube.move_y_rot = mob::slime::constructor_move_y_rot(self.y_rot);
        }
        if mob.mob_type == mob::MobType::Bee {
            // `Mob.<init>` 调 `Bee.registerGoals`：`ValidateHiveGoal` 与 `ValidateFlowerGoal`
            // 各抽一次 `Mth.nextInt(random, 20, 40)`；随后 `Bee.<init>` 字段初始化抽
            // `Mth.nextInt(random, 20, 60)`。
            // `Mob.<init>` calls `Bee.registerGoals` (`ValidateHiveGoal` and
            // `ValidateFlowerGoal` each draw `Mth.nextInt(random, 20, 40)`), followed by
            // `Bee.<init>` drawing `Mth.nextInt(random, 20, 60)`.
            mob::bee_goals::init_validate_cooldowns(mob, &mut self.random);
            mob.bee.remaining_cooldown_before_locating_new_flower =
                self.random.next_int_bounded(41) + 20;
        }
        if let Some(brain) = mob.brain.as_mut() {
            // `LivingEntity` 构造函数最后的 `makeBrain`：每个传感器一次 `nextInt(scanRate)`。
            // The `makeBrain` at the end of the `LivingEntity` constructor: one
            // `nextInt(scanRate)` per sensor.
            brain.seed_shuffles(self.random.state());
            brain.randomly_delay_start(&mut self.random);
        }
        if mob.mob_type == mob::MobType::CopperGolem {
            // `CopperGolem` 构造函数：`brain.setMemory(TRANSPORT_ITEMS_COOLDOWN_TICKS,
            // random.nextInt(60, 100))`，在传感器延迟之后取一次随机数。
            //
            // The `CopperGolem` constructor sets the transport cooldown from one
            // `nextInt(60, 100)` draw after the sensor delays.
            use mob::brain::memory::{MemoryType, MemoryValue};
            let cooldown = self.random.next_int_bounded(
                mob::copper_golem::SPAWN_COOLDOWN_MAX - mob::copper_golem::SPAWN_COOLDOWN_MIN,
            ) + mob::copper_golem::SPAWN_COOLDOWN_MIN;
            if let Some(brain) = mob.brain.as_mut() {
                brain.memories.set(
                    MemoryType::TransportItemsCooldownTicks,
                    MemoryValue::Int(cooldown),
                );
            }
        }
        if mob.mob_type == mob::MobType::Armadillo {
            // `Armadillo` 构造函数最后的 `scuteTime = pickNextScuteDropTime()`。
            // The `Armadillo` constructor's trailing `scuteTime = pickNextScuteDropTime()`.
            mob.armadillo.scute_time = self.random.next_int_bounded(6000) + 6000;
        }
        if mob::squid::is_squid(mob.mob_type) {
            // `Squid` 构造函数最后的 `tentacleSpeed`，取一次 `nextFloat`。
            // The `Squid` constructor's trailing `tentacleSpeed`, one `nextFloat`.
            mob.squid.tentacle_speed = mob::squid::roll_tentacle_speed(&mut self.random);
        }
        if mob::guardian::is_guardian(mob.mob_type) {
            // `Guardian` 构造函数：`clientSideTailAnimation = random.nextFloat()`，
            // `clientSideTailAnimationO` 紧跟着取同一个值。会影响实体随机源的起点。
            // The `Guardian` constructor: `clientSideTailAnimation = random.nextFloat()`,
            // with `clientSideTailAnimationO` set to the same value. This advances the
            // entity's random source.
            mob.guardian.tail_animation = self.random.next_float();
            mob.guardian.tail_animation_o = mob.guardian.tail_animation;
        }
    }

    /// 对生物跑一段逻辑；不是生物时返回 `None`。
    pub fn with_mob<R>(&mut self, f: impl FnOnce(&mut Entity, &mut mob::Mob) -> R) -> Option<R> {
        mob::living::with_mob(self, f)
    }

    /// 同时访问实体和其牵引状态。 / Borrows the entity and its leashable state together.
    pub fn with_leashable<R>(
        &mut self,
        f: impl FnOnce(&mut Entity, &mut dyn mob::leash::Leashable) -> R,
    ) -> Option<R> {
        let mut kind = std::mem::replace(
            &mut self.kind,
            EntityKind::Tnt(PrimedTnt {
                fuse: 0,
                ..PrimedTnt::new()
            }),
        );
        let result = match &mut kind {
            EntityKind::Boat(boat) => Some(f(self, boat.as_mut())),
            EntityKind::Mob(mob) => {
                let _actor = hooks::active(
                    hooks::TARGET | hooks::POTION | hooks::DROP_ITEM | hooks::REPLENISH,
                )
                .then(|| hooks::bind_actor(self, mob.mob_type.entity_type()));
                Some(f(self, mob.as_mut()))
            }
            _ => None,
        };
        self.kind = kind;
        result
    }

    /// `isInWater()`。
    pub const fn is_in_water(&self) -> bool {
        self.in_water
    }

    /// `Entity.getEyeHeight()`：生物按自己的 `eyeHeight`；其余实体用实体类型的
    /// `EntityDimensions.eyeHeight`（生成器从官方 `EntityType.Builder.eyeHeight` 导出，
    /// 比如 TNT 是 0.15、箭是 0.13、船等于高度）。尺寸被改过（和类型的默认尺寸不同）时
    /// 按 `EntityDimensions.scalable` 的默认 `height * 0.85`。
    ///
    /// `Entity.getEyeHeight()`: mobs use their own `eyeHeight`; every other entity uses
    /// its type's `EntityDimensions.eyeHeight`, exported from the official
    /// `EntityType.Builder.eyeHeight` (0.15 for TNT, 0.13 for arrows, the full height for
    /// boats). Dimensions changed away from the type's default fall back to the
    /// `EntityDimensions.scalable` default `height * 0.85`.
    pub fn eye_height(&self) -> f32 {
        if let EntityKind::Mob(mob) = &self.kind {
            return mob.eye_height;
        }
        let facts = usize::try_from(self.kind.entity_type())
            .ok()
            .and_then(|index| mc_bamboo_data::entity_types::FACTS.get(index));
        match facts {
            Some(facts) if (facts.width, facts.height) == self.dimensions => facts.eye_height,
            _ => self.dimensions.1 * 0.85_f32,
        }
    }

    /// `getRequiresPrecisePosition()`：上一 tick 撞到过东西，同步时必须发精确位置。
    pub const fn requires_precise_position(&self) -> bool {
        self.requires_precise_position
    }

    /// `FallingBlockEntity.setHurtsEntities`。`FallingBlock.falling(entity)` 钩子用它。
    pub fn set_hurts_entities(&mut self, damage_per_distance: f32, damage_max: i32) {
        if let EntityKind::FallingBlock(data) = &mut self.kind {
            data.set_hurts_entities(damage_per_distance, damage_max);
        }
    }

    /// `FallingBlockEntity.disableDrop`。刷子方块掉下去时不留掉落物。
    pub fn disable_drop(&mut self) {
        if let EntityKind::FallingBlock(data) = &mut self.kind {
            data.disable_drop();
        }
    }

    /// `PrimedTnt.setFuse`。连锁点燃的引信比默认的短。
    pub fn set_fuse(&mut self, fuse: i32) {
        if let EntityKind::Tnt(data) = &mut self.kind {
            data.fuse = fuse;
        }
    }

    /// `PrimedTnt.setOwner`：记下点燃它的活体（玩家）。
    pub fn set_tnt_owner(&mut self, owner: EntityUid, uuid: Option<[u8; 16]>) {
        if let EntityKind::Tnt(data) = &mut self.kind {
            data.owner = Some(owner);
            data.owner_uuid = uuid;
        }
    }

    /// `discard()`。
    pub const fn discard_with_reason(&mut self, reason: hooks::RemoveReason) {
        self.removal_reason = reason;
        self.discard();
    }
    /// 标记实体离场。 / Mark the entity removed.
    pub const fn discard(&mut self) {
        self.removed = true;
    }

    /// `causeFallDamage`。这两个实体都不受伤，但下落方块会覆写它：砸下面的实体，
    /// 铁砧摔下来可能裂开。TNT 用的是基类实现，它只扣实体自己的血，这里没有生命值，
    /// 所以直接跳过。
    ///
    /// `causeFallDamage`. Neither entity takes damage itself, but a falling block overrides
    /// it to hurt the entities below and to crack an anvil. TNT keeps the base version,
    /// which only hurts the entity itself; it has no health here, so it is skipped.
    pub(crate) fn cause_fall_damage(
        &mut self,
        ctx: &mut dyn ctx::EntityCtx,
        fall_distance: f64,
    ) -> bool {
        let EntityKind::FallingBlock(data) = &self.kind else {
            return false;
        };
        let data = data.clone();
        self.falling_block_cause_fall_damage(ctx, data, fall_distance)
    }
}

/// 一个世界里的全部实体。公开和私有数据分开存，见 [`store`]。
///
/// 和官方的 `EntityTickList` 一样：tick 期间新生成的实体进 `pending`，下一 tick 才开始 tick。
pub type Entities = EntityStore;

/// `Mth.floor` 的轴向分量。碰撞计算里到处都是。
pub(crate) fn axis_component(vector: Vec3, axis: Axis) -> f64 {
    match axis {
        Axis::X => vector.x,
        Axis::Y => vector.y,
        Axis::Z => vector.z,
    }
}

/// 把轴向分量换掉，官方的 `Vec3.with(axis, value)`。
pub(crate) fn with_axis(vector: Vec3, axis: Axis, value: f64) -> Vec3 {
    match axis {
        Axis::X => Vec3::new(value, vector.y, vector.z),
        Axis::Y => Vec3::new(vector.x, value, vector.z),
        Axis::Z => Vec3::new(vector.x, vector.y, value),
    }
}
