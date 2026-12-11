//! 实体实际加入、受伤和离场时由世界所有者裁定。 / Admission and lifecycle decisions at the owning world.
use super::{Entity, EntityPublic, EntityUid, mob::DamageSource};
use mc_bamboo_core::Vec3;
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
#[derive(Clone, Copy)]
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
}
/// 方块层和持岛调用者之间的检查边界。 / Decision boundary between block logic and its island owner.
pub trait BlockHooks: Send + Sync {
    /// 返回 true 表示拒绝可取消的操作。 / True vetoes a cancellable action.
    fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool;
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
    pub mask: u16,
    /// 所属岛已登记的世界方块事件位，见 [`crate::block_hooks`]。
    /// World block change bits subscribed on the owning island.
    pub blocks: u16,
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
pub const SPAWN: u16 = 1;
/// 离场通知。 / Removal notification.
pub const REMOVE: u16 = 2;
/// 伤害检查。 / Damage check.
pub const HURT: u16 = 4;
/// 死亡通知。 / Death notification.
pub const DEATH: u16 = 8;
/// 驯服检查 / Taming decision.
pub const TAME: u16 = 16;
/// 出生检查 / Offspring admission.
pub const BREED: u16 = 32;
/// 弹射物命中检查 / Projectile contact.
pub const HIT: u16 = 64;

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
    detached(
        Subject::of(e, e.kind.entity_type()),
        EntityEvent::ProjectileHit(
            target,
            block.map_or_else(|| mc_bamboo_core::BlockPos::containing(location), |b| b.pos),
            block.map(|b| b.face),
        ),
    )
}

/// 攻击目标改变 / Attack target change.
pub const TARGET: u16 = 128;
/// 骑乘关系检查 / Riding transition.
pub const RIDE: u16 = 256;

thread_local! {
    static ACTOR: Cell<Option<Subject>> = const {Cell::new(None)};
    static ACTIVE_MASK:Cell<u16>=const { Cell::new(0) };
    static ACTIVE:RefCell<Option<Arc<dyn BlockHooks>>>=const { RefCell::new(None) };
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
    pub fn new(mask: u16, sink: Arc<dyn BlockHooks>) -> Self {
        Self {
            mask,
            blocks: 0,
            sink: Some(sink),
        }
    }
    /// 同时登记世界方块事件位。 / Also subscribe world block change bits.
    pub fn with_blocks(mut self, blocks: u16) -> Self {
        self.blocks = blocks;
        self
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
    #[cold]
    pub(crate) fn notify(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| s.entity_event(subject, event))
    }
    /// 持岛线程临时借出实体行，嵌套返回时恢复原岛。 / Bind detached rows to the island for this call.
    pub fn scope<R>(&self, run: impl FnOnce() -> R) -> R {
        struct Reset(u16, Option<Arc<dyn BlockHooks>>);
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
pub(crate) fn active(bit: u16) -> bool {
    ACTIVE_MASK.get() & bit != 0
}
#[cold]
#[inline(never)]
pub(crate) fn detached(subject: Subject, event: EntityEvent<'_>) -> bool {
    let sink = ACTIVE.with_borrow(Clone::clone);
    sink.is_some_and(|s| s.entity_event(subject, event))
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
        && detached(
            Subject::of(e, e.kind.entity_type()),
            EntityEvent::Hurt(source, amount),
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
