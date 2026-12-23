//! 实体实际加入、受伤和离场时由世界所有者裁定。 / Admission and lifecycle decisions at the owning world.
use super::mob::effects::EffectInstance;
use super::{Entity, EntityPublic, EntityUid, mob::DamageSource};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::item::ItemStack;
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

/// 生成来源。 / Origin of a fresh entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpawnReason {
    /// 其它来源 / Other source.
    #[default]
    Other,
    /// 自然生成 / Natural spawning.
    Natural,
    /// 刷怪笼 / Spawner.
    Spawner,
    /// 繁殖 / Breeding.
    Breeding,
    /// 有双亲的繁殖 / Breeding with known parents.
    Offspring(EntityUid, EntityUid),
    /// 投掷鸡蛋孵化 / Hatching a thrown egg.
    HatchedEgg,
    /// 刷怪蛋 / Spawn egg.
    SpawnEgg,
    /// 转换 / Conversion.
    Conversion,
    /// 召唤 / Summoned.
    Summon,
    /// 命令 / Command.
    Command,
    /// 掉落或经验 / Drop or experience.
    Drop,
    /// 投射物 / Projectile.
    Projectile,
}

/// 永久离场的原因。 / Reason for final removal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoveReason {
    /// 其它原因 / Other cause.
    #[default]
    Other,
    /// 死亡 / Death.
    Death,
    /// 自然消失 / Despawn.
    Despawn,
    /// 被收进桶 / Bucket capture.
    Bucket,
    /// 合并 / Merged.
    Merge,
    /// 转换 / Conversion.
    Conversion,
    /// 命令 / Command.
    Command,
}

/// 借出实体行时仍有效的身份。 / Identity available while an entity row is checked out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subject {
    /// 运行时编号 / Runtime ID.
    pub uid: EntityUid,
    /// 持久身份 / Persistent identity.
    pub uuid: [u8; 16],
    /// 注册类型 / Registry ID.
    pub kind: i32,
    /// 事件位置 / Position.
    pub position: Vec3,
}
impl Subject {
    /// 从持有中的行取身份，生物刻中其种类数据单独借出。 / Snapshot a row with its current kind.
    pub fn of(e: &Entity, kind: i32) -> Self {
        Self {
            uid: e.id,
            uuid: e.uuid,
            kind,
            position: e.position,
        }
    }
    /// 读取已发布的身份。 / Snapshot a published row.
    pub fn published(e: &EntityPublic) -> Self {
        Self {
            uid: e.uid,
            uuid: e.uuid,
            kind: e.kind.entity_type(),
            position: e.position,
        }
    }
}
/// 骑乘关系变化来源。 / Cause of a riding transition.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RideReason {
    /// 主动 / Voluntary.
    Voluntary,
    /// 载具移除 / Vehicle removed.
    VehicleRemoved,
    /// 乘客移除 / Passenger removed.
    PassengerRemoved,
    /// 换维度 / Dimension change.
    Dimension,
    /// 其它强制解绑 / Other forced change.
    Other,
}

/// 串行实体事件。 / Entity event on the owning thread.
pub enum EntityEvent<'a> {
    /// 加入之前 / Before admission.
    Spawn(SpawnReason),
    /// 实际离场 / Final departure.
    Remove(RemoveReason),
    /// 结算伤害之前 / Before settling damage.
    Hurt(&'a DamageSource, f32),
    /// 生物结算前可调伤害。 / Editable damage before living hit resolution.
    LivingHurt(&'a DamageSource, &'a std::cell::Cell<f32>),
    /// 驯服成功前 / Before assigning ownership.
    Tame(Option<EntityUid>, [u8; 16]),
    /// 准备好的幼体入表前 / Before admitting offspring.
    Breed(Option<(EntityUid, EntityUid)>),
    /// 射线命中 / Ray contact.
    ProjectileHit(
        Option<EntityUid>,
        mc_bamboo_core::BlockPos,
        Option<mc_bamboo_core::Direction>,
    ),
    /// 乘客、载具、上下车和来源 / Rider, vehicle, mounting and cause.
    Ride(EntityUid, EntityUid, bool, RideReason),
    /// 切换攻击目标 / Attack target transition.
    Target(Option<EntityUid>, Option<EntityUid>),
    /// 确认死亡 / Confirmed death.
    Death(&'a DamageSource),
    /// 扣完血之后 / After health was lost.
    Damaged(&'a DamageSource, Damaged),
    /// 爆炸开始之前：威力、是否放火 / Before an explosion starts: power and fire.
    ExplosionPrime(f32, bool),
    /// 生物捡起地上的物品之前：掉落物、地上那堆 / Before a mob picks up an item.
    Pickup(EntityUid, &'a ItemStack),
    /// 实体自己传送之前：落点 / Before an entity teleports itself: the landing.
    Teleport(Vec3),
    /// 状态效果变更 / Status effect transition.
    Potion(PotionChange<'a>),
    /// 抗性生效后的力度和目标速度，速度可改 / Effective strength and proposed velocity, editable.
    Knockback(f64, &'a Cell<Vec3>),
    /// 玩家取用弹药 / Player drawing ammunition.
    ReadyArrow(mc_bamboo_core::Hand, i32, i32, i32),
    /// 玩家将获得的新速度，可改 / Proposed player velocity, editable.
    Velocity(&'a Cell<Vec3>),
    /// 位置、原状态、拟生效状态和是否种入 / Position, old and new states, and whether planting.
    FlowerPot(mc_bamboo_core::BlockPos, u32, u32, bool),
    /// 实体掉落一堆物品 / An entity drops a stack.
    DropItem(&'a ItemStack),
    /// 滑翔切换 / Gliding transition.
    Glide(bool),
    /// 喷溅前，可取消 / Before splashing, cancellable.
    Splash(Option<EntityUid>, i32),
    /// 滞留药水破碎前，可取消 / Before a lingering splash, cancellable.
    Lingering(Option<EntityUid>, i32),
    /// 云施加效果前逐个询问，可取消 / Before cloud application per target, cancellable.
    Cloud(EntityUid, f32),
    /// 经验瓶撒经验前，可取消 / Before experience is awarded, cancellable.
    Bottle(i32),
    /// 烟花爆炸前，可取消 / Before firework explosion, cancellable.
    Firework(Option<EntityUid>),
    /// 给羊染色前，可取消 / Before dyeing wool, cancellable.
    Dye(Option<EntityUid>, i32, i32),
    /// 长毛前，可取消 / Before wool regrowth, cancellable.
    Regrow,
    /// 分裂前，可取消 / Before splitting, cancellable.
    Split(i32, i32),
    /// 雷击充能前，可取消 / Before lightning charges a creeper, cancellable.
    Charge(EntityUid),
    /// 雷击转化猪前，可取消 / Before lightning converts a pig, cancellable.
    Zap(EntityUid),
    /// 炽足兽冷热变化前，可取消 / Before strider temperature changes, cancellable.
    Temperature(bool),
    /// 蝙蝠切换休息前，可取消 / Before a bat toggles rest, cancellable.
    Rest(bool),
    /// 猪灵抛出交易物前，可取消 / Before barter rewards, cancellable.
    Barter(i32),
    /// 村民转职前，可取消 / Before changing profession, cancellable.
    Career(i32, i32),
    /// 商人获得交易前，可取消 / Before acquiring an offer, cancellable.
    Acquire(&'a mc_bamboo_protocol::merchant::MerchantOffer),
    /// 补货前，可取消 / Before replenishing an offer, cancellable.
    Replenish(&'a mc_bamboo_protocol::merchant::MerchantOffer),
    /// 骑马起跳前，可取消 / Before a mounted jump, cancellable.
    Jump(EntityUid, i32),
    /// 动物进入求爱前，可取消 / Before entering love mode, cancellable.
    Love(EntityUid),
    /// 释放法术前，可取消 / Before casting, cancellable.
    Spell(i32),
    /// 游泳切换 / Swimming transition.
    Swim(bool),
    /// 牵引关系失效 / Leash invalidated.
    Unleash(Option<EntityUid>, UnleashReason),
    /// 实体着火之前的原因、来源和刻数 / Cause, source and duration before ignition.
    Combust(CombustCause, Option<EntityUid>, i32),
    /// 浮漂刻里的钓鱼状态 / Fishing transition during the bobber tick.
    Fish(
        EntityUid,
        mc_bamboo_core::Hand,
        crate::block_hooks::FishState,
    ),
    /// 致命伤害后的死亡保护物品 / Death protection after lethal damage.
    Resurrect(Option<(mc_bamboo_core::Hand, i32)>),
    /// 掉落物到期 / Ground item reaching its lifetime.
    ItemDespawn(&'a ItemStack),
    /// 来源堆要并入的目标、来源物品、目标数量 / Destination, source stack and destination count.
    ItemMerge(EntityUid, &'a ItemStack, i32),
}

/// 一次伤害的结果。 / What one hit did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Damaged {
    /// 扣掉的血 / Health lost.
    pub dealt: f32,
    /// 吸收掉的 / Damage absorbed.
    pub absorbed: f32,
    /// 这一下打死了，不死图腾救下的不算 / This hit killed; a totem's save does not count.
    pub killed: bool,
}

impl Damaged {
    /// 前后的血量和吸收；什么都没少就是 `None`。
    /// From health and absorption before and after; `None` when neither dropped.
    pub fn between(before: (f32, f32), after: (f32, f32), killed: bool) -> Option<Self> {
        let dealt = (before.0 - after.0).max(0.0);
        let absorbed = (before.1 - after.1).max(0.0);
        (dealt > 0.0 || absorbed > 0.0).then_some(Self {
            dealt,
            absorbed,
            killed,
        })
    }
}

/// 需要时才取攻击用的物品。 / Fetches the attacking item only when asked.
pub type Weapon<'a> = &'a dyn Fn() -> Option<ItemStack>;

/// 着火的原因。 / Why an entity catches fire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombustCause {
    /// 阳光 / Sunlight.
    Sun,
    /// 火、灵魂火 / Fire or soul fire.
    Fire,
    /// 熔岩 / Lava.
    Lava,
    /// 着火的箭 / A burning arrow.
    Arrow,
    /// 火焰附加 / Fire Aspect.
    Enchantment,
    /// 小火球 / A small fireball.
    Fireball,
    /// 空手且着火的僵尸 / An unarmed burning zombie.
    Zombie,
    /// 雷击 / Lightning strike.
    Lightning,
    /// 火球自身持续燃烧 / A fireball sustaining its own flames.
    Projectile,
    /// 凋灵骷髅点燃新箭 / A wither skeleton igniting a new arrow.
    WitherSkeleton,
    /// 停栖中的末影龙点燃弹射物 / A sitting dragon igniting a projectile.
    Dragon,
}
/// 方块层和持岛调用者之间的检查边界。 / Decision boundary between block logic and its island owner.
pub trait BlockHooks: Send + Sync {
    /// 返回 true 表示拒绝可取消的操作。 / True vetoes a cancellable action.
    fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool;
    /// 同上，另外带着攻击用的物品，监听方问到才取。
    /// As above, with the attacking item, fetched only when a listener asks.
    fn attack_event(&self, subject: Subject, event: EntityEvent<'_>, _weapon: Weapon<'_>) -> bool {
        self.entity_event(subject, event)
    }
    /// 世界发起的方块变化，返回 true 表示拒绝；只在串行落地处调用。
    /// A world-driven block change; true vetoes it. Called only where writes are serial.
    fn block_change(
        &self,
        _world: &crate::world::World<'_>,
        _change: crate::block_hooks::BlockChange<'_>,
    ) -> bool {
        false
    }
}
/// 登记的事件位和所属岛回调。 / Frozen subscriptions and owner.
#[derive(Clone, Default)]
pub struct EntityHooks {
    /// 所属岛已登记的实体事件位。 / Entity events subscribed on the owning island.
    pub mask: u64,
    /// 所属岛已登记的世界方块事件位，见 [`crate::block_hooks`]。
    /// World block change bits subscribed on the owning island.
    pub(crate) blocks: crate::block_hooks::Mask,
    blocks_in_ticks: bool,
    sink: Option<Arc<dyn BlockHooks>>,
}
impl std::fmt::Debug for EntityHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("EntityHooks")
            .field(&self.mask)
            .field(&self.blocks)
            .finish()
    }
}
/// 生成检查。 / Admission check.
pub const SPAWN: u64 = 1;
/// 离场通知。 / Removal notification.
pub const REMOVE: u64 = 2;
/// 伤害检查。 / Damage check.
pub const HURT: u64 = 4;
/// 死亡通知。 / Death notification.
pub const DEATH: u64 = 8;
/// 驯服检查 / Taming decision.
pub const TAME: u64 = 16;
/// 出生检查 / Offspring admission.
pub const BREED: u64 = 32;
/// 弹射物命中检查 / Projectile contact.
pub const HIT: u64 = 64;

#[inline]
pub(super) fn rejects_hit(
    e: &Entity,
    hit: impl FnOnce() -> (Option<EntityUid>, Option<crate::BlockHit>, Vec3),
) -> bool {
    if !active(HIT) {
        return false;
    }
    let (target, block, location) = hit();
    projectile_hit(e, target, block, location)
}

#[cold]
pub(super) fn projectile_hit(
    e: &Entity,
    target: Option<EntityUid>,
    block: Option<crate::BlockHit>,
    location: Vec3,
) -> bool {
    detached_attack(
        Subject::of(e, e.kind.entity_type()),
        EntityEvent::ProjectileHit(
            target,
            block.map_or_else(|| mc_bamboo_core::BlockPos::containing(location), |b| b.pos),
            block.map(|b| b.face),
        ),
        &|| super::weapon_of(e),
    )
}

/// 攻击目标改变 / Attack target change.
pub const TARGET: u64 = 128;
/// 骑乘关系检查 / Riding transition.
pub const RIDE: u64 = 256;
/// 实体引发的爆炸开始检查 / Entity explosion start.
pub const PRIME: u64 = 512;
/// 生物捡物品检查 / Mob item pickup.
pub const PICKUP: u64 = 1024;
/// 实体自己传送检查 / Entity self-teleport.
pub const TELEPORT: u64 = 2048;
/// 实体着火检查 / Entity combustion.
pub const COMBUST: u64 = 4096;
/// 掉落物到期 / Ground item expiry.
pub const ITEM_DESPAWN: u64 = 1 << 13;
/// 掉落物合并 / Ground item merge.
pub const ITEM_MERGE: u64 = 1 << 14;
/// 浮漂刻里的钓鱼状态 / Fishing transitions during the bobber tick.
pub const FISH: u64 = 1 << 15;
/// 致命伤害后复生 / Resurrection after lethal damage.
pub const RESURRECT: u64 = 1 << 16;
/// 断绳 / Natural leash break.
pub const UNLEASH: u64 = 1 << 17;
/// 实体刻的断绳原因 / Cause of a leash break during a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnleashReason {
    /// 距离超限 / Beyond snap distance.
    Distance,
    /// 一端不可交互 / Either end is unavailable.
    Invalid,
    /// 牵引者恢复超时 / Holder restoration timed out.
    Timeout,
}

/// 玩家和生物的状态效果 / Player and mob status effects.
pub const POTION: u64 = 1 << 18;
/// 击退 / Knockback.
pub const KNOCKBACK: u64 = 1 << 19;
/// 实体掉落物品 / Entity drops.
pub const DROP_ITEM: u64 = 1 << 20;
/// 滑翔状态 / Gliding.
pub const GLIDE: u64 = 1 << 21;
/// 游泳状态 / Swimming.
pub const SWIM: u64 = 1 << 22;
/// 喷溅前，可取消 / Before splashing, cancellable.
pub const SPLASH: u64 = 1 << 23;
/// 滞留药水破碎前，可取消 / Before a lingering splash, cancellable.
pub const LINGERING: u64 = 1 << 24;
/// 云施加效果前逐个询问，可取消 / Before cloud application per target, cancellable.
pub const CLOUD: u64 = 1 << 25;
/// 经验瓶撒经验前，可取消 / Before experience is awarded, cancellable.
pub const BOTTLE: u64 = 1 << 26;
/// 烟花爆炸前，可取消 / Before firework explosion, cancellable.
pub const FIREWORK: u64 = 1 << 27;

/// 给羊染色前，可取消 / Before dyeing wool, cancellable.
pub const DYE: u64 = 1 << 28;
/// 长毛前，可取消 / Before wool regrowth, cancellable.
pub const REGROW: u64 = 1 << 29;
/// 分裂前，可取消 / Before splitting, cancellable.
pub const SPLIT: u64 = 1 << 30;
/// 雷击充能前，可取消 / Before lightning charges a creeper, cancellable.
pub const CHARGE: u64 = 1 << 31;
/// 雷击转化猪前，可取消 / Before lightning converts a pig, cancellable.
pub const ZAP: u64 = 1 << 32;
/// 炽足兽冷热变化前，可取消 / Before strider temperature changes, cancellable.
pub const TEMPERATURE: u64 = 1 << 33;
/// 蝙蝠切换休息前，可取消 / Before a bat toggles rest, cancellable.
pub const REST: u64 = 1 << 34;

/// 猪灵抛出交易物前，可取消 / Before barter rewards, cancellable.
pub const BARTER: u64 = 1 << 35;
/// 村民转职前，可取消 / Before changing profession, cancellable.
pub const CAREER: u64 = 1 << 36;
/// 商人获得交易前，可取消 / Before acquiring an offer, cancellable.
pub const ACQUIRE: u64 = 1 << 37;
/// 补货前，可取消 / Before replenishing an offer, cancellable.
pub const REPLENISH: u64 = 1 << 38;
/// 骑马起跳前，可取消 / Before a mounted jump, cancellable.
pub const JUMP: u64 = 1 << 39;
/// 动物进入求爱前，可取消 / Before entering love mode, cancellable.
pub const LOVE: u64 = 1 << 40;
/// 释放法术前，可取消 / Before casting, cancellable.
pub const SPELL: u64 = 1 << 41;
/// 玩家取用弹药 / Player drawing ammunition.
pub const READY_ARROW: u64 = 1 << 42;
/// 玩家速度变化 / Player velocity.
pub const VELOCITY: u64 = 1 << 43;

/// 扣完血的通知 / Notice after health was lost.
pub const DAMAGED: u64 = 1 << 44;
/// 死亡掉落先收齐再问 / Death drops are gathered and asked about first.
pub const DROPS: u64 = 1 << 45;
/// 有人听会带攻击物品的伤害事件 / A damage event that offers the attacking item is heard.
pub const WEAPON: u64 = 1 << 46;

/// 在实体私有行内可能同步询问的并行事件。 / Parallel decisions possible inside private rows.
pub const ORDERED_COMPUTE: u64 = HURT
    | DEATH
    | RESURRECT
    | POTION
    | KNOCKBACK
    | HIT
    | PRIME
    | COMBUST
    | SPLIT
    | TAME
    | UNLEASH
    | SWIM
    | CAREER
    | REPLENISH
    | PICKUP
    | ITEM_DESPAWN
    | FISH
    | TARGET
    | TELEPORT
    | DAMAGED
    // 计算时只看有没有人听，落地以后才问。 / Only tested during compute; asked at commit.
    | DROPS;

/// 命令落地时在持岛线程经线程绑定询问的并行事件。 / Parallel decisions asked through the bound scope while commands land.
pub const ORDERED_COMMIT: u64 = DROP_ITEM | ITEM_MERGE;

pub(crate) const DAMAGE_EVENTS: u64 = SPAWN
    | HURT
    | DEATH
    | TARGET
    | RESURRECT
    | COMBUST
    | POTION
    | KNOCKBACK
    | DROP_ITEM
    | REST
    | DAMAGED
    | DROPS;
/// 仅借用当前层和传入层，不复制隐藏链。 / Borrow the active and incoming layers without copying the chain.
pub enum PotionChange<'a> {
    /// 施加或合并 / Apply or merge.
    Apply(Option<&'a EffectInstance>, &'a EffectInstance),
    /// 单独移除 / Explicit removal.
    Remove(&'a EffectInstance),
    /// 批量清除 / Bulk removal.
    Clear(&'a EffectInstance),
    /// 自然结束 / Expiry.
    Expire(&'a EffectInstance),
    /// 提升隐藏层 / Promote a hidden layer.
    Restore(&'a EffectInstance, &'a EffectInstance),
}

// with_mob 可能临时移走 kind。 / with_mob can temporarily detach the kind.
#[cold]
pub(crate) fn drop_subject(e: &Entity) -> Subject {
    let kind = ACTOR
        .get()
        .filter(|a| a.uid == e.id)
        .map_or_else(|| e.kind.entity_type(), |a| a.kind);
    Subject::of(e, kind)
}

#[cold]
pub(crate) fn rejects_replenishment(offer: &mc_bamboo_protocol::merchant::MerchantOffer) -> bool {
    ACTOR
        .get()
        .is_some_and(|actor| detached(actor, EntityEvent::Replenish(offer)))
}

#[cold]
pub(crate) fn rejects_potion(change: PotionChange<'_>) -> bool {
    ACTOR
        .get()
        .is_some_and(|actor| actor.uid != 0 && detached(actor, EntityEvent::Potion(change)))
}

/// 在实体自身刻的点火检查点同步询问，返回真表示拒绝。
/// Ask at the ignition point in the entity tick. True rejects ignition.
#[inline]
pub(crate) fn rejects_combust(e: &Entity, kind: i32, cause: CombustCause, ticks: i32) -> bool {
    rejects_ignition(|| Subject::of(e, kind), cause, None, ticks)
}

#[inline]
pub(crate) fn rejects_ignition(
    subject: impl FnOnce() -> Subject,
    cause: CombustCause,
    source: Option<EntityUid>,
    ticks: i32,
) -> bool {
    active(COMBUST) && detached(subject(), EntityEvent::Combust(cause, source, ticks))
}

/// 非玩家实体在自己的刻里要传送到 `to` 之前问（Paper 的 `EntityTeleportEvent`），返回真
/// 表示拒绝，调用方照 Paper 当成这次没找到落点。`kind` 是实体类型。并行驱动在算阶段经绑定
/// 的请求槽同步询问持岛线程，没人听时只测一位。
///
/// Ask before a non-player entity teleports itself to `to` in its own tick; true refuses
/// and the caller treats it as no landing found, as in Paper. `kind` is the entity type.
/// The parallel driver asks the island thread through the bound request slot during
/// compute; unheard it costs one bit test.
#[inline]
pub(crate) fn rejects_teleport(e: &Entity, kind: i32, to: Vec3) -> bool {
    active(TELEPORT) && detached(Subject::of(e, kind), EntityEvent::Teleport(to))
}

/// 生物在自己的刻里要捡起地上的掉落物之前问（Paper 的 `EntityPickupItemEvent`），返回真
/// 表示拒绝、这一堆跳过。`kind` 是生物类型（在 `with_mob` 里 `e.kind` 是占位）。没人听时
/// 只测一位。并行驱动在算阶段按刻初快照里的那一堆问，落地时再按地上实际剩余结算。
///
/// Ask before a mob picks up a ground item in its own tick; true refuses and skips that
/// stack. `kind` is the mob type (`e.kind` is a placeholder inside `with_mob`). Unheard it
/// costs one bit test. The parallel driver asks during compute with the stack from the
/// tick-start snapshot and settles against what is left on the ground at commit.
#[inline]
pub(crate) fn rejects_pickup(e: &Entity, kind: i32, item: EntityUid, stack: &ItemStack) -> bool {
    active(PICKUP) && detached(Subject::of(e, kind), EntityEvent::Pickup(item, stack))
}

/// 在爆炸源决定起爆时询问。生物在 `with_mob` 内须传入真实类型。
/// Decide at the source. Supply the actual mob type inside `with_mob`.
#[inline]
pub(crate) fn rejects_explosion(e: &Entity, kind: i32, power: f32, fire: bool) -> bool {
    active(PRIME)
        && detached(
            Subject::of(e, kind),
            EntityEvent::ExplosionPrime(power, fire),
        )
}

thread_local! {
    static ACTOR: Cell<Option<Subject>> = const {Cell::new(None)};
    static ACTIVE_MASK:Cell<u64>=const { Cell::new(0) };
    static ACTIVE:RefCell<Option<Arc<dyn BlockHooks>>>=const { RefCell::new(None) };
    static LENT:RefCell<Option<(EntityUid, ItemStack)>>=const { RefCell::new(None) };
}

/// 出手的实体正被借出、表里查不到时，把它的物品挂在这条线程上，归还时恢复外层的。
/// While the attacker is checked out of the table its item hangs on this thread; the outer one
/// comes back when this drops.
pub(crate) struct LentWeapon(Option<(EntityUid, ItemStack)>);
impl Drop for LentWeapon {
    fn drop(&mut self) {
        LENT.set(self.0.take());
    }
}

/// 没人听时只测一位。 / One bit test when unheard.
#[inline]
pub(crate) fn lend_weapon(
    world: &crate::World<'_>,
    owner: EntityUid,
    weapon: impl FnOnce() -> Option<ItemStack>,
) -> Option<LentWeapon> {
    (world.level().entity_hooks().mask & WEAPON != 0)
        .then(|| LentWeapon(LENT.replace(weapon().map(|weapon| (owner, weapon)))))
}

/// 挂在这条线程上的、`owner` 的物品。 / The item of `owner` hanging on this thread.
pub fn lent_weapon(owner: EntityUid) -> Option<ItemStack> {
    LENT.with_borrow(|lent| {
        lent.as_ref()
            .filter(|(uid, _)| *uid == owner)
            .map(|(_, weapon)| weapon.clone())
    })
}
pub(crate) struct ActorGuard(Option<Subject>);
impl Drop for ActorGuard {
    fn drop(&mut self) {
        ACTOR.set(self.0);
    }
}

#[cold]
pub(crate) fn bind_actor(e: &Entity, kind: i32) -> ActorGuard {
    ActorGuard(ACTOR.replace(Some(Subject::of(e, kind))))
}

#[cold]
pub(crate) fn ride_detached(
    e: &Entity,
    kind: i32,
    rider: EntityUid,
    vehicle: EntityUid,
    mounting: bool,
    reason: RideReason,
) -> bool {
    detached(
        Subject::of(e, kind),
        EntityEvent::Ride(rider, vehicle, mounting, reason),
    ) && reason == RideReason::Voluntary
}
#[cold]
pub(crate) fn rejects_target(previous: Option<EntityUid>, proposed: Option<EntityUid>) -> bool {
    previous != proposed
        && ACTOR
            .get()
            .is_some_and(|actor| detached(actor, EntityEvent::Target(previous, proposed)))
}

impl EntityHooks {
    /// 玩家不在实体表内，绑定本次操作的主体，返回时恢复原主体。
    /// Bind the player outside the entity table and restore the previous actor on return.
    #[cold]
    pub fn player_effect_scope<R>(&self, subject: Subject, run: impl FnOnce() -> R) -> R {
        let _guard = ActorGuard(ACTOR.replace(Some(subject)));
        self.scope(run)
    }

    /// 收到点火请求时在持岛线程问一次。 / Check ignition on the owning island thread.
    #[inline]
    pub fn rejects_combust(
        &self,
        subject: impl FnOnce() -> Option<Subject>,
        cause: CombustCause,
        source: Option<EntityUid>,
        ticks: i32,
    ) -> bool {
        self.mask & COMBUST != 0
            && subject().is_some_and(|s| self.notify(s, EntityEvent::Combust(cause, source, ticks)))
    }

    /// 无死亡保护物品时默认拒绝复生。 / By default, refuse resurrection without protection.
    #[inline]
    pub fn rejects_resurrection(
        &self,
        subject: impl FnOnce() -> Subject,
        protection: Option<(mc_bamboo_core::Hand, i32)>,
    ) -> bool {
        if self.mask & RESURRECT == 0 {
            return protection.is_none();
        }
        self.notify(subject(), EntityEvent::Resurrect(protection))
    }

    /// 关系两端改变之前检查，强制解绑只通知。 / Decide before changing either end of a riding edge.
    #[inline]
    pub fn rejects_ride(
        &self,
        anchor: impl FnOnce() -> Subject,
        rider: EntityUid,
        vehicle: EntityUid,
        mounting: bool,
        reason: RideReason,
    ) -> bool {
        self.mask & RIDE != 0
            && self.notify(
                anchor(),
                EntityEvent::Ride(rider, vehicle, mounting, reason),
            )
            && reason == RideReason::Voluntary
    }
    /// 在所属岛安装回调。 / Bind the callbacks of the owner.
    pub fn new(mask: u64, sink: Arc<dyn BlockHooks>) -> Self {
        Self {
            mask,
            blocks: 0,
            blocks_in_ticks: false,
            sink: Some(sink),
        }
    }
    /// 同时登记世界方块事件位。 / Also subscribe world block change bits.
    pub fn with_blocks(mut self, blocks: crate::block_hooks::Mask) -> Self {
        self.blocks = blocks;
        self.blocks_in_ticks = blocks & !crate::block_hooks::PLAYER_ONLY != 0;
        self
    }

    /// 建立方块世界前按位检查登记。 / Test a subscription before building a block world.
    #[inline]
    pub const fn watches_block(&self, bits: crate::block_hooks::Mask) -> bool {
        self.blocks & bits != 0
    }

    /// 在登记时算好，避免每次缓存查询检查两个字。
    /// Computed at binding time to avoid scanning two words on every cache lookup.
    #[inline]
    pub const fn allows_redstone_cache(&self) -> bool {
        !self.blocks_in_ticks
    }
    /// 交给所属岛裁定一次方块变化。 / Let the owner decide a block change.
    #[cold]
    #[inline(never)]
    pub(crate) fn block_change(
        &self,
        world: &crate::world::World<'_>,
        change: crate::block_hooks::BlockChange<'_>,
    ) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| s.block_change(world, change))
    }
    /// 测过监听位后由岛线程询问，返回真表示取消。 / Ask on the owning island after checking the bit. True vetoes.
    #[cold]
    pub fn notify(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| s.entity_event(subject, event))
    }
    /// 同 [`Self::notify`]，带着攻击用的物品。 / As [`Self::notify`], with the attacking item.
    #[cold]
    pub fn notify_attack(
        &self,
        subject: Subject,
        event: EntityEvent<'_>,
        weapon: Weapon<'_>,
    ) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| s.attack_event(subject, event, weapon))
    }
    /// 只保留允许新增的交易，已有交易不重问。 / Filter newly generated offers only.
    #[cold]
    pub fn filter_offers(
        &self,
        subject: Subject,
        offers: &mut Vec<mc_bamboo_protocol::merchant::MerchantOffer>,
    ) {
        offers.retain(|offer| !self.notify(subject, EntityEvent::Acquire(offer)));
    }
    /// 持岛线程临时借出实体行，嵌套返回时恢复原岛。 / Bind detached rows to the island for this call.
    pub fn scope<R>(&self, run: impl FnOnce() -> R) -> R {
        struct Reset(u64, Option<Arc<dyn BlockHooks>>);
        impl Drop for Reset {
            fn drop(&mut self) {
                ACTIVE.set(self.1.take());
                ACTIVE_MASK.set(self.0);
            }
        }
        let _reset = Reset(
            ACTIVE_MASK.replace(self.mask),
            ACTIVE.replace(self.sink.clone()),
        );
        run()
    }
}
#[inline]
pub(crate) fn active(bit: u64) -> bool {
    ACTIVE_MASK.get() & bit != 0
}
#[cold]
#[inline(never)]
pub(crate) fn detached(subject: Subject, event: EntityEvent<'_>) -> bool {
    let sink = ACTIVE.with_borrow(Clone::clone);
    sink.is_some_and(|s| s.entity_event(subject, event))
}

#[cold]
#[inline(never)]
pub(crate) fn detached_attack(
    subject: Subject,
    event: EntityEvent<'_>,
    weapon: Weapon<'_>,
) -> bool {
    let sink = ACTIVE.with_borrow(Clone::clone);
    sink.is_some_and(|s| s.attack_event(subject, event, weapon))
}

#[inline]
pub(crate) fn rejects_taming(
    e: &Entity,
    mob: &super::mob::Mob,
    owner: Option<EntityUid>,
    uuid: [u8; 16],
) -> bool {
    active(TAME)
        && detached(
            Subject::of(e, mob.mob_type.entity_type()),
            EntityEvent::Tame(owner, uuid),
        )
}

#[inline]
pub(crate) fn rejects_damage(e: &Entity, source: &DamageSource, amount: f32) -> bool {
    active(HURT)
        && detached_attack(
            Subject::of(e, e.kind.entity_type()),
            EntityEvent::Hurt(source, amount),
            &|| lent_weapon(source.direct?),
        )
}

#[inline]
pub(crate) fn rejects_environmental_damage(
    e: &Entity,
    kind: super::mob::DamageKind,
    amount: f32,
) -> bool {
    active(HURT)
        && detached(
            Subject::of(e, e.kind.entity_type()),
            EntityEvent::Hurt(&DamageSource::environment(kind), amount),
        )
}

pub(crate) fn removal_reason(entity: &Entity) -> RemoveReason {
    if entity
        .kind
        .mob()
        .is_some_and(|mob| mob.is_dead_or_dying() || mob.dead)
    {
        RemoveReason::Death
    } else {
        entity.removal_reason
    }
}

/// 测试用的实体事件监听方。 / A test listener for entity events.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::level::LevelEntities;
    use std::sync::Mutex;

    type Ignition = (EntityUid, CombustCause, Option<EntityUid>, i32);

    /// 记下每个实体事件的名字，`refuse` 为真时全部拒绝。
    /// Records each entity event's name and refuses them all when `refuse` is set.
    #[derive(Default)]
    pub(crate) struct EntityVeto {
        pub(crate) refuse: bool,
        pub(crate) seen: Mutex<Vec<&'static str>>,
        pub(crate) kinds: Mutex<Vec<i32>>,
        pub(crate) ignitions: Mutex<Vec<Ignition>>,
    }

    impl BlockHooks for EntityVeto {
        fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
            self.kinds.lock().unwrap().push(subject.kind);
            let name = match event {
                EntityEvent::Spawn(_) => "spawn",
                EntityEvent::Remove(_) => "remove",
                EntityEvent::Hurt(..) | EntityEvent::LivingHurt(..) => "hurt",
                EntityEvent::Tame(..) => "tame",
                EntityEvent::Breed(_) => "breed",
                EntityEvent::ProjectileHit(..) => "projectile_hit",
                EntityEvent::Ride(..) => "ride",
                EntityEvent::Target(..) => "target",
                EntityEvent::Death(_) => "death",
                EntityEvent::Damaged(..) => "damaged",
                EntityEvent::ExplosionPrime(..) => "explosion_prime",
                EntityEvent::Pickup(..) => "pickup",
                EntityEvent::Potion(_) => "potion",
                EntityEvent::Teleport(_) => "teleport",
                EntityEvent::Knockback(..) => "knockback",
                EntityEvent::ReadyArrow(..) => "ready_arrow",
                EntityEvent::Velocity(..) => "velocity",
                EntityEvent::FlowerPot(..) => "flower_pot",
                EntityEvent::DropItem(..) => "drop_item",
                EntityEvent::Glide(..) => "glide",
                EntityEvent::Splash(..) => "splash",
                EntityEvent::Lingering(..) => "lingering",
                EntityEvent::Cloud(..) => "cloud",
                EntityEvent::Bottle(..) => "bottle",
                EntityEvent::Firework(..) => "firework",
                EntityEvent::Dye(..) => "dye",
                EntityEvent::Regrow => "regrow",
                EntityEvent::Split(..) => "split",
                EntityEvent::Charge(..) => "charge",
                EntityEvent::Zap(..) => "zap",
                EntityEvent::Temperature(..) => "temperature",
                EntityEvent::Rest(..) => "rest",
                EntityEvent::Barter(..) => "barter",
                EntityEvent::Career(..) => "career",
                EntityEvent::Acquire(..) => "acquire",
                EntityEvent::Replenish(..) => "replenish",
                EntityEvent::Jump(..) => "jump",
                EntityEvent::Love(..) => "love",
                EntityEvent::Spell(..) => "spell",
                EntityEvent::Swim(..) => "swim",
                EntityEvent::Unleash(..) => "unleash",
                EntityEvent::Combust(cause, source, ticks) => {
                    self.ignitions
                        .lock()
                        .unwrap()
                        .push((subject.uid, cause, source, ticks));
                    "combust"
                }
                EntityEvent::Fish(..) => "fish",
                EntityEvent::ItemDespawn(_) => "item_despawn",
                EntityEvent::ItemMerge(..) => "item_merge",
                EntityEvent::Resurrect(..) => "resurrect",
            };
            self.seen.lock().unwrap().push(name);
            self.refuse
        }
    }

    /// 给测试世界装上实体事件位和监听方。 / Install entity bits and a listener.
    pub(crate) fn listen(
        level: &mut crate::testing::TestLevel,
        mask: u64,
        refuse: bool,
    ) -> Arc<EntityVeto> {
        let sink = Arc::new(EntityVeto {
            refuse,
            ..EntityVeto::default()
        });
        level.entities_table_mut().hooks = EntityHooks::new(mask, sink.clone());
        sink
    }

    /// 已收到事件的主体类型。 / Subject entity types seen so far.
    pub(crate) fn kinds(sink: &EntityVeto) -> Vec<i32> {
        sink.kinds.lock().unwrap().clone()
    }

    /// 已收到的事件名。 / Event names seen so far.
    pub(crate) fn seen(sink: &EntityVeto) -> Vec<&'static str> {
        sink.seen.lock().unwrap().clone()
    }
}
