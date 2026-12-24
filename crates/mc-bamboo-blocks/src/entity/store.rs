//! 一个 region 里的全部实体，公开和私有数据分开存。
//!
//! 见 `docs/world-model-design.md` 4.3：并行算的阶段里每个任务只读整个 `public`、
//! 只写自己那一行 `state`，所以两半不能放在同一个结构体里。这里的行槽保持下标稳定，
//! `take` / `put` 都是 O(1)，并行阶段另外把三个平行数组摊开，见 [`EntityStore::snapshot`]。
//!
//! All entities in a region, with public and private halves stored apart. See the world-model
//! design, section 4.3. Row slots keep their indices stable; [`EntityStore::snapshot`] lays
//! out three parallel arrays for the parallel driver.

use super::identity::Claim;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering},
    },
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::entity_types;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{shape::Aabb, state::BlockState, ticks::Busy};

use super::{
    ENTITY_RANDOM_SEED, Entity, EntityKind, FIRST_ENTITY_ID, FallingBlock, GroundItem, JavaRandom,
    Movement, PrimedTnt,
};

/// 发给客户端的实体 ID，也是实体之间互相引用的键。
pub type EntityUid = i32;

/// 按运行时编号保存实体附带的持久复合标签。空表无需堆分配。
/// Persistent compounds keyed by runtime entity ID. An empty table has no allocation.
pub type EntityPersistentData = BTreeMap<EntityUid, Vec<(String, Tag)>>;

/// 非玩家实体的网络 ID 分配器，所有拿着同一个句柄的实体表共用一个计数器。
///
/// 每个世界一个（`docs/island-implementation-plan.md` 第 6 节第 2 步）：以后一个世界
/// 拆成多个岛、每个岛一张 [`EntityStore`]，号也不会撞。不用进程级静态量，免得同一进程里
/// 并行跑的测试互相影响。克隆得到的是同一个计数器的另一个句柄。
/// 只有一张表在分配时，号的序列和原来表内自带的计数器逐个相同：从 [`FIRST_ENTITY_ID`]
/// 起，每次加一。
///
/// Network-id allocator for non-player entities; every store holding the same
/// handle shares one counter. One per world, so that islands with separate
/// stores never collide. Not a process-wide static, so tests running in
/// parallel in one process stay independent. Cloning yields another handle to
/// the same counter. With a single store allocating, the sequence is exactly
/// the old per-store counter: from [`FIRST_ENTITY_ID`], one at a time.
#[derive(Debug, Clone)]
pub struct EntityIds {
    counter: Arc<EntityCounters>,
    dimensions: Arc<[OnceLock<Box<super::identity::UuidIndex>>; DimId::COUNT]>,
}

type HandoffEntities = BTreeSet<([u8; 16], EntityUid)>;

#[derive(Debug)]
struct EntityCounters {
    uid: AtomicI32,
    store_seed: AtomicI64,
    handoffs: OnceLock<Mutex<HandoffEntities>>,
}

impl Default for EntityIds {
    fn default() -> Self {
        Self::starting_at(FIRST_ENTITY_ID)
    }
}

impl EntityIds {
    fn identities(&self, dim: DimId) -> &super::identity::UuidIndex {
        self.dimensions[dim.index()].get_or_init(Default::default)
    }

    /// 启用活区块盒的实体查询。 / Enable UUID lookups for entities moving in live chunk boxes.
    pub fn track_entity_handoffs(&self) {
        self.counter.handoffs.get_or_init(Default::default);
    }

    /// UUID 当前是否正在区块盒里移交。 / Does a live chunk box currently hold this UUID?
    pub fn entity_in_handoff(&self, uuid: &[u8; 16]) -> bool {
        self.counter.handoffs.get().is_some_and(|handoffs| {
            handoffs
                .lock()
                .unwrap()
                .range((*uuid, i32::MIN)..=(*uuid, i32::MAX))
                .next()
                .is_some()
        })
    }

    fn update_handoffs(&self, rows: &[EntityRow], adding: bool) {
        if rows.is_empty() {
            return;
        }
        let Some(handoffs) = self.counter.handoffs.get() else {
            return;
        };
        let mut handoffs = handoffs.lock().unwrap();
        for row in rows {
            let key = (row.public.uuid, row.public.uid);
            if adding {
                handoffs.insert(key);
            } else {
                handoffs.remove(&key);
            }
        }
    }

    /// 按维度查找已登记的编号，包括暂未交回的岛和移交中的实体。
    /// Look up a dimension claim, including away islands and entities in transit.
    pub fn registered_uid(&self, dim: DimId, uuid: &[u8; 16]) -> Option<EntityUid> {
        self.dimensions[dim.index()].get()?.get(uuid)
    }

    /// 为进维度的玩家占用身份；返回须先在其归属岛移除的非玩家实体。
    /// Reserve an arriving player's identity, or return the non-player to discard on its island first.
    pub fn claim_player(
        &self,
        dimension: DimId,
        uuid: [u8; 16],
        uid: EntityUid,
    ) -> Result<(), EntityUid> {
        self.identities(dimension).claim_player(uuid, uid)
    }

    /// 从 [`FIRST_ENTITY_ID`] 开始的新计数器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从 `next` 开始的新计数器。oracle 的假世界用它对齐官方的 `getNextEntityId`。
    ///
    /// A fresh counter starting at `next`; oracle worlds use it to line up with
    /// the official `getNextEntityId`.
    pub fn starting_at(next: EntityUid) -> Self {
        Self {
            counter: Arc::new(EntityCounters {
                uid: AtomicI32::new(next),
                store_seed: AtomicI64::new(ENTITY_RANDOM_SEED),
                handoffs: OnceLock::new(),
            }),
            dimensions: Default::default(),
        }
    }

    /// 取一个号。分配的先后由调用方的顺序决定（现在都在串行路径上）。
    ///
    /// Take one id. The order is the callers' order (all serial today).
    pub fn allocate(&self) -> EntityUid {
        self.counter.uid.fetch_add(1, Ordering::Relaxed)
    }

    /// 连取 `count` 个号，返回第一个。末影龙连自己带八个分体占 9 个（分体的 `Entity`
    /// 构造各取一个号，客户端按 `id + i + 1` 给分体编号）。
    ///
    /// Take `count` consecutive ids and return the first. An ender dragon takes
    /// nine: one for itself and one per part, which the client numbers
    /// `id + i + 1`.
    pub fn allocate_many(&self, count: i32) -> EntityUid {
        self.counter.uid.fetch_add(count, Ordering::Relaxed)
    }

    /// 下一个会分配出去的号，不消耗。
    ///
    /// The id the next allocation will return, without taking it.
    pub fn peek(&self) -> EntityUid {
        self.counter.uid.load(Ordering::Relaxed)
    }

    /// 两个句柄是不是同一个计数器。
    ///
    /// Whether two handles share one counter.
    pub fn same_counter(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.counter, &other.counter)
    }
}

/// 一个实体占几个网络编号：末影龙 [`super::mob::ender_dragon::NETWORK_IDS`]，别的 1。
///
/// How many network ids an entity takes: nine for an ender dragon, else one.
fn network_ids(ender_dragon: bool) -> i32 {
    if ender_dragon {
        super::mob::ender_dragon::NETWORK_IDS
    } else {
        1
    }
}

/// 空间索引每段有多少格，和区块段一致。
const SECTION_SIZE: i32 = 16;

/// 别人能读到的部分：别的实体的逻辑、方块逻辑、追踪同步会读的字段。
#[derive(Debug, Clone, PartialEq)]
pub struct EntityPublic {
    /// 其余实体的基类自定义名。 / Base custom name for other entity kinds.
    pub base_name: Option<Box<mc_bamboo_nbt::Tag>>,
    /// 实体的持久身份。 / Persistent entity identity.
    pub uuid: [u8; 16],
    /// 载具的有序乘客。 / The riders in boarding order.
    pub passengers: crate::entity::riding::Passengers,
    pub uid: EntityUid,
    pub kind: KindPublic,
    pub position: Vec3,
    pub delta: Vec3,
    /// 最近两次基础 tick 之间的位移。 / Displacement between the latest base ticks.
    pub known_speed: Vec3,
    pub on_ground: bool,
    pub yaw: f32,
    pub removed: bool,
    pub precise: bool,
    /// `Entity.syncPosition`，用于追踪器的发送时机。
    /// `Entity.syncPosition` controls the tracking update schedule.
    pub sync_position: bool,
    /// 别人发起的 `push` / `markHurt` 计数，追踪器比上次看到的值。
    ///
    /// Counters of `push` / `markHurt` raised by others; the tracker compares them with the
    /// values it saw last.
    pub outside_sync: super::OutsideSync,

    /// 最近一次 baseTick 发布的着火标志。
    /// Burning flag published by the latest base tick.
    pub shared_burning: bool,
    /// 共用方块接触路径上的非活体冻结值。
    /// Non-living frozen ticks in the shared block-contact path.
    pub ticks_frozen: i32,
    /// `Entity.vehicle`：这一刻开始时骑着的载具；别的实体只看得到这份快照。
    ///
    /// `Entity.vehicle` at the start of this tick; other entities only see this
    /// snapshot of the riding relation.
    pub vehicle: Option<EntityUid>,
    /// `Entity.boardingCooldown`，每刻 `baseTick` 减一；不存档。
    ///
    /// `Entity.boardingCooldown`, decremented in `baseTick` every tick; not saved.
    pub boarding_cooldown: i32,
}

/// 种类里别人读得到的部分，其余字段在 [`KindState`]。
#[derive(Debug, Clone, PartialEq)]
pub enum KindPublic {
    FallingBlock {
        state: BlockState,
        start_pos: BlockPos,
    },
    Tnt {
        fuse: i32,
    },
    Item {
        in_water: bool,
        stack: ItemStack,
        pickup_delay: i32,
        age: i32,
        health: i32,
        target: Option<[u8; 16]>,
        /// `Entity.isSilent`：同步 `DATA_SILENT`，存档写 `Silent`。
        /// `Entity.isSilent`: synced as `DATA_SILENT` and saved as `Silent`.
        silent: bool,
    },
    /// 经验球：同步只需要 `Value`。
    ExperienceOrb {
        value: i32,
    },
    /// 拴绳结：同步只需要它的位置（`add_entity` 的 data 是 0）；`invulnerable` 给矛和伤害判断读。
    ///
    /// A leash knot: syncing only needs its position (`add_entity` data 0); spears and
    /// damage read `invulnerable`.
    LeashKnot {
        pos: BlockPos,
        invulnerable: bool,
    },
    /// 画：位置、朝向和变体 ID。
    ///
    /// A painting: attachment pos, facing direction and variant id.
    Painting(super::hanging::PaintingPublic),
    /// 物品展示框 / 荧光物品展示框：位置、朝向、物品、旋转档位、隐身和固定标记。
    ///
    /// An item frame or glow item frame.
    ItemFrame(super::hanging::ItemFramePublic),
    /// 闪电：客户端要 `seed`、`life` 和闪光次数。
    ///
    /// A lightning bolt: the client reads its seed, life and remaining flashes.
    LightningBolt(super::lightning::LightningBolt),
    /// 唤魔者尖牙：没有额外同步数据（位置 / 朝向在 `EntityPublic`）。
    ///
    /// Evoker fangs: no extra synced data (position / rotation live on `EntityPublic`).
    EvokerFangs,
    /// 不祥物品生成器：客户端要同步的 `DATA_ITEM`。
    ///
    /// An ominous item spawner: the synced `DATA_ITEM`.
    OminousItemSpawner(ItemStack),
    /// 风弹：同步要的主人、种类和俯仰角。
    WindCharge(super::wind_charge::WindChargePublic),
    /// 凋灵之首：同步要的主人、危险标志和俯仰角。
    ///
    /// A wither skull: the synced owner, dangerous flag and pitch.
    WitherSkull(super::wither_skull::WitherSkullPublic),
    /// 龙息弹：射手和朝向。
    ///
    /// A dragon fireball: owner and facing.
    DragonFireball(super::dragon_fireball::DragonFireballPublic),
    /// 潜影弹：同步要的主人、俯仰角和 `needsSync`。
    ///
    /// A shulker bullet: the synced owner, pitch and `needsSync`.
    ShulkerBullet(super::shulker_bullet::ShulkerBulletPublic),
    /// 烟花火箭：同步要的主人、俯仰角和物品堆。
    FireworkRocket(super::firework_rocket::FireworkRocketPublic),
    /// 钓鱼浮漂：同步要的主人、俯仰角、被钩实体与咬钩标记。
    FishingHook(super::fishing_hook::FishingHookPublic),
    /// 末影之眼：同步要的 `DATA_ITEM_STACK`。
    ///
    /// An eye of ender: the synced `DATA_ITEM_STACK`.
    EyeOfEnder(super::eye_of_ender::EyeOfEnderPublic),
    /// 末影水晶：同步要的光束目标、底座，存档和龙战要的无敌。
    ///
    /// An end crystal: the synced beam target and base, plus the
    /// invulnerability that saving and the dragon fight read.
    EndCrystal(super::end_crystal::EndCrystalPublic),
    /// 生物：血量、朝向、年龄这些别的实体和同步要读的。
    Mob(Box<super::mob::MobPublic>),
    /// 船：木种 / 乘客名单和同步数据。
    Boat(Box<super::boat::BoatPublic>),
    Arrow(super::arrow::ArrowPublic),
    /// 羊驼的口水：同步要的主人和俯仰角。
    ///
    /// Llama spit: the owner and pitch the sync layer needs.
    LlamaSpit(super::spit::LlamaSpitPublic),
    /// 扔出的鸡蛋：同步要它的物品、主人和俯仰角。
    ///
    /// A thrown egg: the sync layer reads its item, owner and pitch.
    Egg(Box<super::thrown_egg::EggPublic>),
    /// 扔出的喷溅药水。
    ///
    /// A thrown splash potion.
    SplashPotion(Box<super::splash_potion::SplashPotionPublic>),
    /// 区域效果云：同步要的半径、等待标志和粒子。
    ///
    /// An area effect cloud: the synced radius, waiting flag and particle.
    AreaEffectCloud(Box<super::area_effect_cloud::AreaEffectCloudPublic>),
    /// 小火球：同步要的主人、物品、俯仰角和着火标志。
    ///
    /// A small fireball: the synced owner, item, pitch and burning flag.
    SmallFireball(Box<super::small_fireball::SmallFireballPublic>),
    /// 大火球：同步要的和小火球一样（主人、物品、俯仰角、着火标志）。
    ///
    /// A large fireball: synced like the small one (owner, item, pitch, burning flag).
    LargeFireball(Box<super::small_fireball::SmallFireballPublic>),
    /// 矿车：种类、乘客名单和同步数据。
    ///
    /// A minecart: its kind, passenger list and synced data.
    Minecart(Box<super::minecart::MinecartPublic>),
    /// 展示实体、交互实体和标记：和私有那一半共用同一份 `Arc`。
    ///
    /// Displays, interactions and markers, sharing one `Arc` with the private half.
    Decor(Arc<super::decor::Decor>),
    /// 坐垫：位置、颜色、乘客和公共字段。
    ///
    /// A cushion: attachment cell, colour, passengers and the common fields.
    Cushion(Box<super::cushion::CushionPublic>),
}

impl KindPublic {
    /// 注册表 ID，发 `add_entity` 包时用。
    pub fn entity_type(&self) -> i32 {
        match self {
            Self::FallingBlock { .. } => mc_bamboo_data::registries::entity_type::FALLING_BLOCK,
            Self::Tnt { .. } => mc_bamboo_data::registries::entity_type::TNT,
            Self::Item { .. } => mc_bamboo_data::registries::entity_type::ITEM,
            Self::ExperienceOrb { .. } => mc_bamboo_data::registries::entity_type::EXPERIENCE_ORB,
            Self::LeashKnot { .. } => mc_bamboo_data::registries::entity_type::LEASH_KNOT,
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
            Self::EvokerFangs => mc_bamboo_data::registries::entity_type::EVOKER_FANGS,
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
        if let Self::LeashKnot { .. } = self {
            return (0.375, 0.5);
        }
        if let Self::AreaEffectCloud(cloud) = self {
            return (cloud.radius * 2.0, super::area_effect_cloud::HEIGHT);
        }
        let facts = &entity_types::FACTS[self.entity_type() as usize];
        (facts.width, facts.height)
    }

    pub const fn is_falling_block(&self) -> bool {
        matches!(self, Self::FallingBlock { .. })
    }

    /// 这个公开种类的生物类型；不是生物时是 `None`。
    pub const fn mob_type(&self) -> Option<super::mob::MobType> {
        match self {
            Self::Mob(mob) => Some(mob.mob_type),
            _ => None,
        }
    }

    /// 村民的紧凑公开状态；不是村民时是 `None`。
    ///
    /// Compact public villager state; `None` for anything other than a villager.
    pub fn villager(&self) -> Option<&super::mob::villager::VillagerPublic> {
        match self {
            Self::Mob(mob) => mob.villager.as_deref(),
            _ => None,
        }
    }

    /// 按类型的子索引用这个 ID；和注册表 ID 一致，以后加生物不用改索引结构。
    ///
    /// Key for the per-type sub-index; matches the registry id so future mobs
    /// need no structural change.
    pub fn type_index(&self) -> usize {
        self.entity_type() as usize
    }
}

/// 硬碰撞体索引收哪些实体：船、活着的潜影贝和活着的快乐恶魂，也就是官方
/// `Entity.canBeCollidedWith(entity)` 可能为真的实体。快乐恶魂真挡不挡看静止计时和
/// 背没背东西，乘客名单会在表外改，所以索引只按「活着」收它，真正判断用
/// [`can_be_collided_with`]。矿车用默认的 false，不在这里。
///
/// The entities the hard-collider index holds: boats, living shulkers and living happy ghasts,
/// that is the entities whose vanilla `Entity.canBeCollidedWith(entity)` may be true. Whether a
/// happy ghast really blocks depends on its still timeout and its passengers, and the passenger
/// list changes outside the table, so the index takes it while alive and
/// [`can_be_collided_with`] makes the real call. Minecarts keep the default false and are not
/// listed.
pub fn is_hard_colliding(public: &EntityPublic) -> bool {
    match &public.kind {
        KindPublic::Boat(_) => true,
        KindPublic::Mob(mob) => {
            matches!(
                mob.mob_type,
                super::mob::MobType::Shulker | super::mob::MobType::HappyGhast
            ) && !public.removed
                && mob.is_alive()
        }
        _ => false,
    }
}

/// 服务端的 `other.canBeCollidedWith(mover)`：船恒为真；潜影贝是 `isAlive()`；快乐恶魂
/// 要成年、活着，再要么背着东西而且移动的一方也是快乐恶魂，要么在静止计时里
/// （`isOnStillTimeout`）。`mover_is_happy_ghast` 在来源为空（`noCollision(null, box)`）时
/// 传假。头顶玩家那一支只在客户端走。
///
/// The server's `other.canBeCollidedWith(mover)`: always true for boats; `isAlive()` for
/// shulkers; for happy ghasts, adult and alive, and then either carrying something while the
/// mover is a happy ghast too, or on the still timeout (`isOnStillTimeout`). Pass false for
/// `mover_is_happy_ghast` with a null source (`noCollision(null, box)`). The branch for a player
/// above runs on the client only.
pub fn can_be_collided_with(public: &EntityPublic, mover_is_happy_ghast: bool) -> bool {
    match &public.kind {
        KindPublic::Boat(_) => true,
        KindPublic::Mob(mob) => match mob.mob_type {
            super::mob::MobType::Shulker => !public.removed && mob.is_alive(),
            super::mob::MobType::HappyGhast => {
                !mob.baby
                    && !public.removed
                    && mob.is_alive()
                    && ((mover_is_happy_ghast && !public.passengers.is_empty())
                        || mob.happy_ghast_stays_still)
            }
            _ => false,
        },
        _ => false,
    }
}

impl Default for KindState {
    fn default() -> Self {
        Self::Tnt {
            used_portal: false,
            owner: None,
            owner_uuid: None,
            invulnerable: false,
        }
    }
}

/// 实体种类的私有状态。 / Private per-kind entity state.
#[derive(Debug, Clone, PartialEq)]
pub enum KindState {
    FallingBlock(FallingBlockState),
    Tnt {
        used_portal: bool,
        owner: Option<EntityUid>,
        owner_uuid: Option<[u8; 16]>,
        /// `Entity.invulnerable`，见 [`super::PrimedTnt::invulnerable`]。
        /// `Entity.invulnerable`, see [`super::PrimedTnt::invulnerable`].
        invulnerable: bool,
    },
    Item(ItemState),
    /// 经验球自己的字段（年龄、健康、数量、跟随的玩家）。
    ExperienceOrb(super::ExperienceOrb),
    /// 拴绳结的全部状态；公开的那一半就是它本身。
    LeashKnot(super::LeashKnot),
    /// 画的全部状态。
    Painting(Box<super::hanging::Painting>),
    /// 物品展示框 / 荧光物品展示框的全部状态。
    ItemFrame(Box<super::hanging::ItemFrame>),
    /// 闪电的全部状态，公开的那一半就是它本身。
    LightningBolt(super::lightning::LightningBolt),
    /// 唤魔者尖牙的全部状态。
    EvokerFangs(Box<super::evoker_fangs::EvokerFangs>),
    /// 不祥物品生成器的全部状态。
    OminousItemSpawner(Box<super::ominous_item_spawner::OminousItemSpawner>),
    /// 风弹的全部状态。
    WindCharge(Box<super::wind_charge::WindCharge>),
    /// 凋灵之首的全部状态。
    ///
    /// The full wither-skull state.
    WitherSkull(Box<super::wither_skull::WitherSkull>),
    /// 龙息弹的全部状态。
    DragonFireball(Box<super::dragon_fireball::DragonFireball>),
    /// 潜影弹的全部状态。
    ///
    /// The full shulker-bullet state.
    ShulkerBullet(Box<super::shulker_bullet::ShulkerBullet>),
    /// 烟花火箭的全部状态。
    FireworkRocket(Box<super::firework_rocket::FireworkRocket>),
    /// 钓鱼浮漂的全部状态。
    FishingHook(Box<super::fishing_hook::FishingHook>),
    /// 末影之眼的全部状态。
    EyeOfEnder(Box<super::eye_of_ender::EyeOfEnder>),
    /// 末影水晶的全部状态。
    ///
    /// The full end-crystal state.
    EndCrystal(Box<super::end_crystal::EndCrystal>),
    /// 生物的全部状态。公开的那一半在 [`KindPublic::Mob`] 里另有一份拷贝。
    Mob(Box<super::mob::Mob>),
    /// 船的全部状态。公开的那一半在 [`KindPublic::Boat`] 里另有一份拷贝。
    Boat(Box<super::boat::Boat>),
    Arrow(Box<super::arrow::Arrow>),
    LlamaSpit(Box<super::spit::LlamaSpit>),
    Egg(Box<super::thrown_egg::ThrownEgg>),
    SplashPotion(Box<super::splash_potion::SplashPotion>),
    /// 区域效果云的全部状态。
    ///
    /// The full area-effect-cloud state.
    AreaEffectCloud(Box<super::area_effect_cloud::AreaEffectCloud>),
    /// 小火球的全部状态。
    ///
    /// The full small-fireball state.
    SmallFireball(Box<super::small_fireball::SmallFireball>),
    /// 大火球的全部状态。
    ///
    /// The full large-fireball state.
    LargeFireball(Box<super::large_fireball::LargeFireball>),
    /// 矿车的全部状态。
    ///
    /// The full state of a minecart.
    Minecart(Box<super::minecart::Minecart>),
    /// 装饰实体：和公开那一半共用同一份 `Arc`。
    ///
    /// A decor entity, sharing one `Arc` with the public half.
    Decor(Arc<super::decor::Decor>),
    /// 坐垫的全部状态。
    ///
    /// The full state of a cushion.
    Cushion(Box<super::cushion::Cushion>),
}

/// `FallingBlockEntity` 里别人不读的字段。
#[derive(Debug, Clone, PartialEq)]
pub struct FallingBlockState {
    pub time: i32,
    pub drop_item: bool,
    pub cancel_drop: bool,
    pub hurt_entities: bool,
    pub fall_damage_per_distance: f32,
    pub fall_damage_max: i32,
    /// `blockData`（`TileEntityData`）。
    pub block_data: Option<Box<mc_bamboo_nbt::Tag>>,
    /// `Entity.invulnerable`，见 [`super::FallingBlock::invulnerable`]。
    /// `Entity.invulnerable`, see [`super::FallingBlock::invulnerable`].
    pub invulnerable: bool,
}

/// `ItemEntity` 里别人不读的字段。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemState {
    /// 存档的永久无敌标志。
    /// Permanent invulnerability from entity data.
    pub invulnerable: bool,
    pub bob_offs: f32,
    pub roll_velocity: bool,
    pub invulnerable_time: i32,
    /// 掉落物扔出者的 UUID。
    /// UUID of the entity that threw the item.
    pub thrower: Option<[u8; 16]>,
}

/// 只有自己读写的部分。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntityState {
    /// 旧档缺少 UUID 时，在接收岛取得实体随机源后补齐。
    /// A legacy row missing its UUID draws it on the receiving island.
    pub uuid_assigned: bool,
    pub kind: KindState,
    pub old_position: Vec3,
    /// 上一次基础 tick 的位置。 / Position at the previous base tick.
    pub last_known_position: Vec3,
    pub tick_count: i32,
    /// 最近一次攻击的活体目标和攻击者自己的刻数。
    /// The last living victim and the attacker's tick count at impact.
    pub last_hurt_mob: Option<(EntityUid, i32)>,
    pub fall_distance: f64,
    pub horizontal_collision: bool,
    pub vertical_collision: bool,
    pub vertical_collision_below: bool,
    pub on_ground_no_blocks: bool,
    pub main_supporting_block: Option<BlockPos>,
    /// 物品上一次物理刻判定的穿墙状态。
    /// The no-physics flag from the last item tick.
    pub item_no_physics: bool,
    /// 活塞给这行用过的位移。
    /// Piston displacement consumed by this entity.
    pub piston_deltas: Option<Box<super::piston::PistonDeltas>>,
    pub in_water: bool,
    pub first_tick: bool,
    pub remaining_fire_ticks: i32,
    pub stuck_speed_multiplier: Vec3,
    pub movement_this_tick: Vec<Movement>,
    pub final_movements: Vec<Movement>,
    pub random: JavaRandom,
    /// 非生物实体的 `Entity.tags`，见 [`super::Entity::tags`]。
    ///
    /// `Entity.tags` of a non-mob entity, see [`super::Entity::tags`].
    pub tags: Vec<String>,
    /// 标签集合扩容后保留的桶数。Bucket count retained after tag set growth.
    pub tag_capacity: mc_bamboo_protocol::components::java_hash::TagCapacity,
    /// 非生物实体的 `Entity.portalCooldown`，见 [`super::Entity::portal_cooldown`]。
    ///
    /// `Entity.portalCooldown` of a non-mob entity.
    pub portal_cooldown: i32,
    /// `Entity.portalProcess`。
    pub portal_process: Option<crate::portal_travel::PortalProcess>,
}

/// 一行的两半。取出、放回和命令落地都用这个值。
#[derive(Debug, Clone, PartialEq)]
pub struct EntityRow {
    pub public: EntityPublic,
    pub state: EntityState,
}

impl EntityPublic {
    fn bat_box_y(&self) -> Option<f64> {
        if let KindPublic::Mob(mob) = &self.kind
            && let Some(y) = mob.bat_box_y
            && self.position.y == super::mob::bat::hanging_y(y, self.kind.dimensions().1)
        {
            return Some(y);
        }
        None
    }

    /// `Entity.getBoundingBox()`。悬挂实体走自己的 `calculateBoundingBox`。
    pub fn bounding_box(&self) -> Aabb {
        match &self.kind {
            KindPublic::Painting(p) => p.bounding_box(),
            KindPublic::ItemFrame(f) => f.bounding_box(),
            KindPublic::Mob(mob) if mob.mob_type == super::mob::MobType::Shulker => {
                let (direction, peek) = mob.shulker.box_override();
                super::mob::shulker::progress_aabb(1.0, direction, peek, self.position)
            }
            _ => {
                let (width, height) = self.kind.dimensions();
                let y = self.bat_box_y().unwrap_or(self.position.y);
                let half = f64::from(width / 2.0);
                Aabb::new(
                    self.position.x - half,
                    y,
                    self.position.z - half,
                    self.position.x + half,
                    y + f64::from(height),
                    self.position.z + half,
                )
            }
        }
    }

    /// `blockPosition()`。
    pub fn block_position(&self) -> BlockPos {
        BlockPos::containing(self.position)
    }

    /// 这一刻的 tick 什么都不会改的装饰实体：展示实体、交互实体和标记的服务端 `tick`
    /// 是空的（展示实体只在骑乘时查载具），不跑 `baseTick`；没骑东西、没有待发的位置
    /// 同步时，`tickCount` 和上一刻位置这两处官方会动的字段也没人读。
    ///
    /// A decor entity whose tick changes nothing: the server `tick` of displays,
    /// interactions and markers is empty (displays only check a vehicle) and skips
    /// `baseTick`; when not riding and without a pending position sync, the
    /// `tickCount` and previous position vanilla would touch are read by nobody.
    pub fn is_idle_decor(&self) -> bool {
        matches!(self.kind, KindPublic::Decor(_))
            && self.vehicle.is_none()
            && !self.sync_position
            && !self.precise
            && !self.removed
    }

    pub fn chunk_position(&self) -> ChunkPos {
        ChunkPos::containing(self.position.x, self.position.z)
    }

    /// 是不是末影龙（占 9 个网络编号）。
    ///
    /// Whether this is an ender dragon (nine network ids).
    pub fn is_ender_dragon(&self) -> bool {
        matches!(&self.kind, KindPublic::Mob(mob) if mob.mob_type == super::mob::MobType::EnderDragon)
    }

    /// 投射物可将该目标改向，对应 `#redirectable_projectile`。
    /// Whether a projectile hit can redirect this target.
    pub fn is_redirectable_projectile(&self) -> bool {
        matches!(
            self.kind,
            KindPublic::LargeFireball(_) | KindPublic::WindCharge(_)
        )
    }

    /// 非活体里 `canBeHitByProjectile()`（`isAlive() && isPickable()`）为真的：依附实体、
    /// 载具、末影水晶、潜影弹、点燃的 TNT、下落方块和可改向的投射物。交互实体把
    /// `canBeHitByProjectile` 覆写成假，生物由调用方按血量另判。
    ///
    /// Non-living entities for which `canBeHitByProjectile()` (`isAlive() && isPickable()`)
    /// holds: block-attached entities, vehicles, end crystals, shulker bullets, primed TNT,
    /// falling blocks and redirectable projectiles. Interactions override it to false; callers
    /// judge mobs by health.
    pub fn is_nonliving_projectile_target(&self) -> bool {
        !self.removed
            && (matches!(
                self.kind,
                KindPublic::FallingBlock { .. }
                    | KindPublic::Tnt { .. }
                    | KindPublic::LeashKnot { .. }
                    | KindPublic::Painting(_)
                    | KindPublic::ItemFrame(_)
                    | KindPublic::ShulkerBullet(_)
                    | KindPublic::Minecart(_)
                    | KindPublic::Boat(_)
                    | KindPublic::EndCrystal(_)
                    | KindPublic::Cushion(_)
            ) || self.is_redirectable_projectile())
    }

    /// `AbstractHurtingProjectile.canHitEntity` 的非活体那一半：[`Self::is_nonliving_projectile_target`]
    /// 再去掉 `noPhysics` 的潜影弹。
    ///
    /// The non-living half of `AbstractHurtingProjectile.canHitEntity`:
    /// [`Self::is_nonliving_projectile_target`] minus the `noPhysics` shulker bullet.
    pub fn is_nonliving_hurting_projectile_target(&self) -> bool {
        self.is_nonliving_projectile_target() && !matches!(self.kind, KindPublic::ShulkerBullet(_))
    }

    /// 实体仍在世界中，且覆写了官方的 `isPickable`。
    /// Whether this entity is still present and implements the vanilla pickable override.
    pub fn is_pickable(&self) -> bool {
        if self.removed {
            return false;
        }
        matches!(
            self.kind,
            KindPublic::FallingBlock { .. }
                | KindPublic::Tnt { .. }
                | KindPublic::LeashKnot { .. }
                | KindPublic::Painting(_)
                | KindPublic::ItemFrame(_)
                | KindPublic::ShulkerBullet(_)
                | KindPublic::Minecart(_)
                | KindPublic::Boat(_)
                | KindPublic::EndCrystal(_)
                | KindPublic::Cushion(_)
        ) || self.is_redirectable_projectile()
            || matches!(&self.kind, KindPublic::Decor(decor) if decor.is_pickable())
            || matches!(
                // `EnderDragon.isPickable()` 假：打中的是分体（第 2 期）。
                // `EnderDragon.isPickable()` is false: its parts are hit (phase 2).
                &self.kind,
                KindPublic::Mob(mob) if mob.mob_type != super::mob::MobType::EnderDragon
            )
    }
}

impl EntityRow {
    /// `Entity.entityTags()`：生物的在 `Mob` 里，别的实体在 [`EntityState::tags`]。
    ///
    /// `Entity.entityTags()`: a mob's live in its `Mob`, other entities' in
    /// [`EntityState::tags`].
    pub fn tags(&self) -> &[String] {
        match &self.state.kind {
            KindState::Mob(mob) => &mob.tags,
            _ => &self.state.tags,
        }
    }

    /// 借读这一行的眼睛高度，和 [`Entity::eye_height`] 相同。
    ///
    /// Borrowed eye height matching [`Entity::eye_height`].
    pub(crate) fn eye_height(&self) -> f32 {
        if let KindState::Mob(mob) = &self.state.kind {
            return mob.eye_height;
        }
        let dims = self.public.kind.dimensions();
        let facts = usize::try_from(self.public.kind.entity_type())
            .ok()
            .and_then(|index| mc_bamboo_data::entity_types::FACTS.get(index));
        match facts {
            Some(facts) if (facts.width, facts.height) == dims => facts.eye_height,
            _ => dims.1 * 0.85_f32,
        }
    }

    /// 借读这一行的碰撞上下文，和 [`Entity::collision_context`] 相同。
    ///
    /// Borrowed collision context matching [`Entity::collision_context`].
    pub(crate) fn collision_context(&self) -> crate::shape::CollisionContext {
        crate::shape::CollisionContext::Entity(crate::shape::EntityContext {
            fall_distance: self.state.fall_distance,
            bottom: self.public.position.y,
            falling_block: self.public.kind.is_falling_block(),
            descending: false,
            placement: false,
            powder_snow_walkable: false,
            stands_on_lava: false,
        })
    }

    /// 把一行拼成串行阶段用的完整快照。
    pub fn into_entity(self) -> Entity {
        self.into_entity_reusing().0
    }

    /// 把一行拼成完整快照，同时保留可就地复用的 `Box<MobPublic>`，避免下次 `split` 重分配。
    ///
    /// Reassemble a full entity while retaining a reusable `Box<MobPublic>` for
    /// in-place refresh on the next `split`.
    pub(crate) fn into_entity_reusing(self) -> (Entity, Option<Box<super::mob::MobPublic>>) {
        let EntityRow { public, state } = self;
        let mut reusable_mob = None;
        let bat_box = public.bat_box_y().map(super::BoxOverride::Bat);
        let kind = match (public.kind, state.kind) {
            (KindPublic::FallingBlock { state, start_pos }, KindState::FallingBlock(private)) => {
                EntityKind::FallingBlock(FallingBlock {
                    state,
                    start_pos,
                    time: private.time,
                    drop_item: private.drop_item,
                    cancel_drop: private.cancel_drop,
                    hurt_entities: private.hurt_entities,
                    fall_damage_per_distance: private.fall_damage_per_distance,
                    fall_damage_max: private.fall_damage_max,
                    block_data: private.block_data,
                    invulnerable: private.invulnerable,
                })
            }
            (
                KindPublic::Tnt { fuse },
                KindState::Tnt {
                    used_portal,
                    owner,
                    owner_uuid,
                    invulnerable,
                },
            ) => EntityKind::Tnt(PrimedTnt {
                used_portal,
                fuse,
                owner,
                owner_uuid,
                invulnerable,
            }),
            (
                KindPublic::Item {
                    stack,
                    pickup_delay,
                    age,
                    health,
                    target,
                    silent,
                    ..
                },
                KindState::Item(private),
            ) => EntityKind::Item(GroundItem {
                stack,
                age,
                pickup_delay,
                health,
                bob_offs: private.bob_offs,
                roll_velocity: private.roll_velocity,
                thrower: private.thrower,
                target,
                item_destroy_pending: false,
                invulnerable: private.invulnerable,
                invulnerable_time: private.invulnerable_time,
                silent,
            }),
            (KindPublic::ExperienceOrb { value }, KindState::ExperienceOrb(mut orb)) => {
                orb.value = value;
                EntityKind::ExperienceOrb(orb)
            }
            (KindPublic::LeashKnot { .. }, KindState::LeashKnot(knot)) => {
                EntityKind::LeashKnot(knot)
            }
            (KindPublic::Painting(_), KindState::Painting(painting)) => {
                EntityKind::Painting(painting)
            }
            (KindPublic::ItemFrame(_), KindState::ItemFrame(frame)) => EntityKind::ItemFrame(frame),
            (KindPublic::Arrow(_), KindState::Arrow(arrow)) => EntityKind::Arrow(arrow),
            (KindPublic::LlamaSpit(_), KindState::LlamaSpit(spit)) => EntityKind::LlamaSpit(spit),
            (KindPublic::Egg(_), KindState::Egg(egg)) => EntityKind::Egg(egg),
            (KindPublic::SplashPotion(_), KindState::SplashPotion(potion)) => {
                EntityKind::SplashPotion(potion)
            }
            (KindPublic::AreaEffectCloud(_), KindState::AreaEffectCloud(cloud)) => {
                EntityKind::AreaEffectCloud(cloud)
            }
            (KindPublic::SmallFireball(_), KindState::SmallFireball(fireball)) => {
                EntityKind::SmallFireball(fireball)
            }
            (KindPublic::LargeFireball(_), KindState::LargeFireball(fireball)) => {
                EntityKind::LargeFireball(fireball)
            }
            (KindPublic::LightningBolt(_), KindState::LightningBolt(bolt)) => {
                EntityKind::LightningBolt(Box::new(bolt))
            }
            (KindPublic::EvokerFangs, KindState::EvokerFangs(fangs)) => {
                EntityKind::EvokerFangs(fangs)
            }
            (KindPublic::OminousItemSpawner(_), KindState::OminousItemSpawner(spawner)) => {
                EntityKind::OminousItemSpawner(spawner)
            }
            (KindPublic::WindCharge(_), KindState::WindCharge(charge)) => {
                EntityKind::WindCharge(charge)
            }
            (KindPublic::WitherSkull(_), KindState::WitherSkull(skull)) => {
                EntityKind::WitherSkull(skull)
            }
            (KindPublic::DragonFireball(_), KindState::DragonFireball(fireball)) => {
                EntityKind::DragonFireball(fireball)
            }
            (KindPublic::ShulkerBullet(_), KindState::ShulkerBullet(bullet)) => {
                EntityKind::ShulkerBullet(bullet)
            }
            (KindPublic::FireworkRocket(_), KindState::FireworkRocket(firework)) => {
                EntityKind::FireworkRocket(firework)
            }
            (KindPublic::FishingHook(_), KindState::FishingHook(hook)) => {
                EntityKind::FishingHook(hook)
            }
            (KindPublic::EyeOfEnder(_), KindState::EyeOfEnder(eye)) => EntityKind::EyeOfEnder(eye),
            (KindPublic::EndCrystal(_), KindState::EndCrystal(crystal)) => {
                EntityKind::EndCrystal(crystal)
            }
            (KindPublic::Mob(mob_public), KindState::Mob(mut mob)) => {
                mob.in_block_state = mob_public
                    .in_block_state
                    .get()
                    .map(|&state| (BlockPos::containing(public.position), state));
                reusable_mob = Some(mob_public);
                EntityKind::Mob(mob)
            }
            (KindPublic::Minecart(_), KindState::Minecart(cart)) => EntityKind::Minecart(cart),
            (KindPublic::Boat(_), KindState::Boat(boat)) => EntityKind::Boat(boat),
            (KindPublic::Decor(_), KindState::Decor(decor)) => EntityKind::Decor(decor),
            (KindPublic::Cushion(_), KindState::Cushion(cushion)) => EntityKind::Cushion(cushion),
            // 两半永远成对生成，配对错了是内部错误而不是客户端输入。
            _ => unreachable!("mismatched public and private entity halves"),
        };
        let dimensions = kind.dimensions();
        let box_override = bat_box.or_else(|| kind.box_override());
        let experience_consumed = kind.mob().is_some_and(|mob| mob.skip_drop_experience);
        let entity = Entity {
            id: public.uid,
            uuid: public.uuid,
            passengers: public.passengers,
            uuid_assigned: state.uuid_assigned,
            uuid_reserved: false,
            kind,
            dimensions,
            box_override,
            position: public.position,
            delta: public.delta,
            old_position: state.old_position,
            known_speed: public.known_speed,
            last_known_position: state.last_known_position,
            on_ground: public.on_ground,
            horizontal_collision: state.horizontal_collision,
            vertical_collision: state.vertical_collision,
            vertical_collision_below: state.vertical_collision_below,
            fall_distance: state.fall_distance,
            tick_count: state.tick_count,
            last_hurt_mob: state.last_hurt_mob,
            main_supporting_block: state.main_supporting_block,
            item_no_physics: state.item_no_physics,
            piston_deltas: state.piston_deltas,
            on_ground_no_blocks: state.on_ground_no_blocks,
            in_water: state.in_water,
            removed: public.removed,
            removal_reason: super::hooks::RemoveReason::Other,
            experience_consumed,
            stuck_speed_multiplier: state.stuck_speed_multiplier,
            movement_this_tick: state.movement_this_tick,
            final_movements: state.final_movements,
            requires_precise_position: public.precise,
            sync_position: public.sync_position,
            outside_sync: public.outside_sync,
            shared_burning: public.shared_burning,
            ticks_frozen: public.ticks_frozen,
            random: state.random,
            y_rot: public.yaw,
            first_tick: state.first_tick,
            remaining_fire_ticks: state.remaining_fire_ticks,
            vehicle: public.vehicle,
            boarding_cooldown: public.boarding_cooldown,
            tags: state.tags,
            tag_capacity: state.tag_capacity,
            base_name: public.base_name,
            portal_cooldown: state.portal_cooldown,
            portal_process: state.portal_process,
        };
        (entity, reusable_mob)
    }
}

impl Entity {
    /// 从只读公开引用和移出的私有状态拼出完整快照：不克隆 `Box<MobPublic>` 等衍生数据。
    ///
    /// Reassemble a full entity from a read-only `&EntityPublic` and owned
    /// `EntityState`, avoiding cloning derived buffers such as `Box<MobPublic>`.
    pub(crate) fn from_public_ref_and_state(public: &EntityPublic, state: EntityState) -> Self {
        let bat_box = public.bat_box_y().map(super::BoxOverride::Bat);
        let kind = match (&public.kind, state.kind) {
            (KindPublic::FallingBlock { state, start_pos }, KindState::FallingBlock(private)) => {
                EntityKind::FallingBlock(FallingBlock {
                    state: *state,
                    start_pos: *start_pos,
                    time: private.time,
                    drop_item: private.drop_item,
                    cancel_drop: private.cancel_drop,
                    hurt_entities: private.hurt_entities,
                    fall_damage_per_distance: private.fall_damage_per_distance,
                    fall_damage_max: private.fall_damage_max,
                    block_data: private.block_data,
                    invulnerable: private.invulnerable,
                })
            }
            (
                KindPublic::Tnt { fuse },
                KindState::Tnt {
                    used_portal,
                    owner,
                    owner_uuid,
                    invulnerable,
                },
            ) => EntityKind::Tnt(PrimedTnt {
                used_portal,
                fuse: *fuse,
                owner,
                owner_uuid,
                invulnerable,
            }),
            (
                KindPublic::Item {
                    stack,
                    pickup_delay,
                    age,
                    health,
                    target,
                    silent,
                    ..
                },
                KindState::Item(private),
            ) => EntityKind::Item(GroundItem {
                stack: stack.clone(),
                age: *age,
                pickup_delay: *pickup_delay,
                health: *health,
                bob_offs: private.bob_offs,
                roll_velocity: private.roll_velocity,
                thrower: private.thrower,
                target: *target,
                item_destroy_pending: false,
                invulnerable: private.invulnerable,
                invulnerable_time: private.invulnerable_time,
                silent: *silent,
            }),
            (KindPublic::ExperienceOrb { value }, KindState::ExperienceOrb(mut orb)) => {
                orb.value = *value;
                EntityKind::ExperienceOrb(orb)
            }
            (KindPublic::LeashKnot { .. }, KindState::LeashKnot(knot)) => {
                EntityKind::LeashKnot(knot)
            }
            (KindPublic::Painting(_), KindState::Painting(painting)) => {
                EntityKind::Painting(painting)
            }
            (KindPublic::ItemFrame(_), KindState::ItemFrame(frame)) => EntityKind::ItemFrame(frame),
            (KindPublic::Arrow(_), KindState::Arrow(arrow)) => EntityKind::Arrow(arrow),
            (KindPublic::LlamaSpit(_), KindState::LlamaSpit(spit)) => EntityKind::LlamaSpit(spit),
            (KindPublic::Egg(_), KindState::Egg(egg)) => EntityKind::Egg(egg),
            (KindPublic::SplashPotion(_), KindState::SplashPotion(potion)) => {
                EntityKind::SplashPotion(potion)
            }
            (KindPublic::AreaEffectCloud(_), KindState::AreaEffectCloud(cloud)) => {
                EntityKind::AreaEffectCloud(cloud)
            }
            (KindPublic::SmallFireball(_), KindState::SmallFireball(fireball)) => {
                EntityKind::SmallFireball(fireball)
            }
            (KindPublic::LargeFireball(_), KindState::LargeFireball(fireball)) => {
                EntityKind::LargeFireball(fireball)
            }
            (KindPublic::LightningBolt(_), KindState::LightningBolt(bolt)) => {
                EntityKind::LightningBolt(Box::new(bolt))
            }
            (KindPublic::EvokerFangs, KindState::EvokerFangs(fangs)) => {
                EntityKind::EvokerFangs(fangs)
            }
            (KindPublic::OminousItemSpawner(_), KindState::OminousItemSpawner(spawner)) => {
                EntityKind::OminousItemSpawner(spawner)
            }
            (KindPublic::WindCharge(_), KindState::WindCharge(charge)) => {
                EntityKind::WindCharge(charge)
            }
            (KindPublic::WitherSkull(_), KindState::WitherSkull(skull)) => {
                EntityKind::WitherSkull(skull)
            }
            (KindPublic::DragonFireball(_), KindState::DragonFireball(fireball)) => {
                EntityKind::DragonFireball(fireball)
            }
            (KindPublic::ShulkerBullet(_), KindState::ShulkerBullet(bullet)) => {
                EntityKind::ShulkerBullet(bullet)
            }
            (KindPublic::FireworkRocket(_), KindState::FireworkRocket(firework)) => {
                EntityKind::FireworkRocket(firework)
            }
            (KindPublic::FishingHook(_), KindState::FishingHook(hook)) => {
                EntityKind::FishingHook(hook)
            }
            (KindPublic::EyeOfEnder(_), KindState::EyeOfEnder(eye)) => EntityKind::EyeOfEnder(eye),
            (KindPublic::EndCrystal(_), KindState::EndCrystal(crystal)) => {
                EntityKind::EndCrystal(crystal)
            }
            (KindPublic::Mob(snapshot), KindState::Mob(mut mob)) => {
                mob.in_block_state = snapshot
                    .in_block_state
                    .get()
                    .map(|&state| (BlockPos::containing(public.position), state));
                EntityKind::Mob(mob)
            }
            (KindPublic::Minecart(_), KindState::Minecart(cart)) => EntityKind::Minecart(cart),
            (KindPublic::Boat(_), KindState::Boat(boat)) => EntityKind::Boat(boat),
            (KindPublic::Decor(_), KindState::Decor(decor)) => EntityKind::Decor(decor),
            (KindPublic::Cushion(_), KindState::Cushion(cushion)) => EntityKind::Cushion(cushion),
            _ => unreachable!("mismatched public and private entity halves"),
        };
        let dimensions = kind.dimensions();
        let box_override = bat_box.or_else(|| kind.box_override());
        let experience_consumed = kind.mob().is_some_and(|mob| mob.skip_drop_experience);
        Entity {
            id: public.uid,
            uuid: public.uuid,
            passengers: public.passengers.clone(),
            uuid_assigned: state.uuid_assigned,
            uuid_reserved: false,
            kind,
            dimensions,
            box_override,
            position: public.position,
            delta: public.delta,
            old_position: state.old_position,
            known_speed: public.known_speed,
            last_known_position: state.last_known_position,
            on_ground: public.on_ground,
            horizontal_collision: state.horizontal_collision,
            vertical_collision: state.vertical_collision,
            vertical_collision_below: state.vertical_collision_below,
            fall_distance: state.fall_distance,
            tick_count: state.tick_count,
            last_hurt_mob: state.last_hurt_mob,
            main_supporting_block: state.main_supporting_block,
            item_no_physics: state.item_no_physics,
            piston_deltas: state.piston_deltas,
            on_ground_no_blocks: state.on_ground_no_blocks,
            in_water: state.in_water,
            removed: public.removed,
            removal_reason: super::hooks::RemoveReason::Other,
            experience_consumed,
            stuck_speed_multiplier: state.stuck_speed_multiplier,
            movement_this_tick: state.movement_this_tick,
            final_movements: state.final_movements,
            requires_precise_position: public.precise,
            sync_position: public.sync_position,
            outside_sync: public.outside_sync,
            shared_burning: public.shared_burning,
            ticks_frozen: public.ticks_frozen,
            random: state.random,
            y_rot: public.yaw,
            first_tick: state.first_tick,
            remaining_fire_ticks: state.remaining_fire_ticks,
            vehicle: public.vehicle,
            boarding_cooldown: public.boarding_cooldown,
            tags: state.tags,
            tag_capacity: state.tag_capacity,
            base_name: public.base_name.clone(),
            portal_cooldown: state.portal_cooldown,
            portal_process: state.portal_process,
        }
    }

    /// 把完整快照拆成一行两半。
    pub fn split(self) -> EntityRow {
        self.split_reusing(None)
    }

    /// 把完整快照拆成一行两半；提供上一份 `Box<MobPublic>` 时原地刷新，不再重新分配。
    ///
    /// Split a full entity into its row halves, refreshing `prev_mob` in place
    /// when supplied to avoid reallocating `Box<MobPublic>` and its tables.
    pub(crate) fn split_reusing(self, prev_mob: Option<Box<super::mob::MobPublic>>) -> EntityRow {
        let (public_kind, state_kind) = match self.kind {
            EntityKind::FallingBlock(data) => (
                KindPublic::FallingBlock {
                    state: data.state,
                    start_pos: data.start_pos,
                },
                KindState::FallingBlock(FallingBlockState {
                    time: data.time,
                    drop_item: data.drop_item,
                    cancel_drop: data.cancel_drop,
                    hurt_entities: data.hurt_entities,
                    fall_damage_per_distance: data.fall_damage_per_distance,
                    fall_damage_max: data.fall_damage_max,
                    block_data: data.block_data,
                    invulnerable: data.invulnerable,
                }),
            ),
            EntityKind::Tnt(data) => (
                KindPublic::Tnt { fuse: data.fuse },
                KindState::Tnt {
                    used_portal: data.used_portal,
                    owner: data.owner,
                    owner_uuid: data.owner_uuid,
                    invulnerable: data.invulnerable,
                },
            ),
            EntityKind::Item(data) => (
                KindPublic::Item {
                    in_water: self.in_water,
                    stack: data.stack,
                    pickup_delay: data.pickup_delay,
                    age: data.age,
                    health: data.health,
                    target: data.target,
                    silent: data.silent,
                },
                KindState::Item(ItemState {
                    bob_offs: data.bob_offs,
                    roll_velocity: data.roll_velocity,
                    invulnerable: data.invulnerable,
                    invulnerable_time: data.invulnerable_time,
                    thrower: data.thrower,
                }),
            ),
            EntityKind::ExperienceOrb(orb) => (
                KindPublic::ExperienceOrb { value: orb.value },
                KindState::ExperienceOrb(orb),
            ),
            EntityKind::LeashKnot(knot) => (
                KindPublic::LeashKnot {
                    pos: knot.pos,
                    invulnerable: knot.invulnerable,
                },
                KindState::LeashKnot(knot),
            ),
            EntityKind::Painting(painting) => (
                KindPublic::Painting(painting.public()),
                KindState::Painting(painting),
            ),
            EntityKind::ItemFrame(frame) => (
                KindPublic::ItemFrame(frame.public()),
                KindState::ItemFrame(frame),
            ),
            EntityKind::Arrow(arrow) => (
                KindPublic::Arrow(arrow.public(self.remaining_fire_ticks)),
                KindState::Arrow(arrow),
            ),
            EntityKind::LlamaSpit(spit) => (
                KindPublic::LlamaSpit(spit.public()),
                KindState::LlamaSpit(spit),
            ),
            EntityKind::Egg(egg) => (
                KindPublic::Egg(Box::new(egg.public(self.remaining_fire_ticks))),
                KindState::Egg(egg),
            ),
            EntityKind::SplashPotion(potion) => (
                KindPublic::SplashPotion(Box::new(potion.public(self.remaining_fire_ticks))),
                KindState::SplashPotion(potion),
            ),
            EntityKind::AreaEffectCloud(cloud) => (
                KindPublic::AreaEffectCloud(Box::new(cloud.public())),
                KindState::AreaEffectCloud(cloud),
            ),
            EntityKind::SmallFireball(fireball) => (
                KindPublic::SmallFireball(Box::new(fireball.public())),
                KindState::SmallFireball(fireball),
            ),
            EntityKind::LargeFireball(fireball) => (
                KindPublic::LargeFireball(Box::new(fireball.core.public())),
                KindState::LargeFireball(fireball),
            ),
            EntityKind::LightningBolt(bolt) => (
                KindPublic::LightningBolt((*bolt).clone()),
                KindState::LightningBolt(*bolt),
            ),
            EntityKind::EvokerFangs(fangs) => {
                (KindPublic::EvokerFangs, KindState::EvokerFangs(fangs))
            }
            EntityKind::OminousItemSpawner(spawner) => (
                KindPublic::OminousItemSpawner(spawner.item.clone()),
                KindState::OminousItemSpawner(spawner),
            ),
            EntityKind::WindCharge(charge) => (
                KindPublic::WindCharge(charge.public(self.remaining_fire_ticks)),
                KindState::WindCharge(charge),
            ),
            EntityKind::WitherSkull(skull) => (
                KindPublic::WitherSkull(skull.public()),
                KindState::WitherSkull(skull),
            ),
            EntityKind::DragonFireball(fireball) => (
                KindPublic::DragonFireball(fireball.public()),
                KindState::DragonFireball(fireball),
            ),
            EntityKind::ShulkerBullet(bullet) => (
                KindPublic::ShulkerBullet(bullet.public()),
                KindState::ShulkerBullet(bullet),
            ),
            EntityKind::FireworkRocket(firework) => (
                KindPublic::FireworkRocket(firework.public()),
                KindState::FireworkRocket(firework),
            ),
            EntityKind::FishingHook(hook) => (
                KindPublic::FishingHook(hook.public()),
                KindState::FishingHook(hook),
            ),
            EntityKind::EyeOfEnder(eye) => (
                KindPublic::EyeOfEnder(eye.public()),
                KindState::EyeOfEnder(eye),
            ),
            EntityKind::EndCrystal(crystal) => (
                KindPublic::EndCrystal(crystal.public()),
                KindState::EndCrystal(crystal),
            ),
            EntityKind::Mob(mob) => {
                let mut public = match prev_mob {
                    Some(mut reused) => {
                        reused.refresh_from(&mob, self.in_water, &self.passengers);
                        reused
                    }
                    None => Box::new(super::mob::MobPublic::of(
                        &mob,
                        self.in_water,
                        &self.passengers,
                    )),
                };
                if let Some((pos, state)) = mob.in_block_state
                    && pos == BlockPos::containing(self.position)
                {
                    let _ = public.in_block_state.set(state);
                }
                // `isInLava()` 在第一刻恒假。
                // `isInLava()` is always false on the first tick.
                public.in_lava &= !self.first_tick;
                public.bat_box_y = match self.box_override {
                    Some(super::BoxOverride::Bat(y))
                        if self.position.y == super::mob::bat::hanging_y(y, self.dimensions.1) =>
                    {
                        Some(y)
                    }
                    _ => None,
                };
                public.tick_count = self.tick_count;
                public.last_hurt_mob = self.last_hurt_mob;
                (KindPublic::Mob(public), KindState::Mob(mob))
            }
            EntityKind::Minecart(cart) => (
                KindPublic::Minecart(Box::new(super::minecart::MinecartPublic::of(&cart))),
                KindState::Minecart(cart),
            ),
            EntityKind::Boat(boat) => (
                KindPublic::Boat(Box::new(super::boat::BoatPublic::of(&boat))),
                KindState::Boat(boat),
            ),
            // 只复制引用：装饰实体没被改过时，公开那一半和上一刻是同一份。
            // Only the reference is copied: an unchanged decor entity publishes the
            // same data as last tick.
            EntityKind::Decor(decor) => (
                KindPublic::Decor(Arc::clone(&decor)),
                KindState::Decor(decor),
            ),
            EntityKind::Cushion(cushion) => (
                KindPublic::Cushion(Box::new(cushion.public())),
                KindState::Cushion(cushion),
            ),
        };
        EntityRow {
            public: EntityPublic {
                base_name: self.base_name,
                uid: self.id,
                uuid: self.uuid,
                passengers: self.passengers,
                kind: public_kind,
                position: self.position,
                delta: self.delta,
                known_speed: self.known_speed,
                on_ground: self.on_ground,
                yaw: self.y_rot,
                removed: self.removed,
                precise: self.requires_precise_position,
                sync_position: self.sync_position,
                outside_sync: self.outside_sync,
                shared_burning: self.shared_burning,
                ticks_frozen: self.ticks_frozen,
                vehicle: self.vehicle,
                boarding_cooldown: self.boarding_cooldown,
            },
            state: EntityState {
                kind: state_kind,
                uuid_assigned: self.uuid_assigned,
                old_position: self.old_position,
                last_known_position: self.last_known_position,
                tick_count: self.tick_count,
                last_hurt_mob: self.last_hurt_mob,
                fall_distance: self.fall_distance,
                horizontal_collision: self.horizontal_collision,
                vertical_collision: self.vertical_collision,
                vertical_collision_below: self.vertical_collision_below,
                on_ground_no_blocks: self.on_ground_no_blocks,
                main_supporting_block: self.main_supporting_block,
                item_no_physics: self.item_no_physics,
                piston_deltas: self.piston_deltas,
                in_water: self.in_water,
                first_tick: self.first_tick,
                remaining_fire_ticks: self.remaining_fire_ticks,
                stuck_speed_multiplier: self.stuck_speed_multiplier,
                movement_this_tick: self.movement_this_tick,
                final_movements: self.final_movements,
                random: self.random,
                tags: self.tags,
                tag_capacity: self.tag_capacity,
                portal_cooldown: self.portal_cooldown,
                portal_process: self.portal_process,
            },
        }
    }
}

/// 一个区块里的全部实体，按 uid 排序。字段不公开，只能整体搬走和放回。
#[derive(Debug, Default)]
pub struct ChunkEntities {
    registration: Option<(EntityIds, DimId)>,
    rows: Vec<EntityRow>,
    /// 读盘时不认识的实体类型（官方世界里的生物等），整条原样保留、写回。
    /// 它们不进 `EntityStore`，不参与逻辑，也不发给客户端。
    preserved: Vec<Tag>,
    persistent_data: EntityPersistentData,
    /// 刚从存档解出来：uid 只是占位、随机源还没有种子。放进表时按行的先后重新取号、
    /// 从这个岛的种子源取种子。在岛之间整盒搬运的盒子没有这个标记，原样放回。
    ///
    /// Freshly decoded from disk: uids are placeholders and the random sources are
    /// unseeded. Inserting takes new ids and seeds in row order. Boxes moved live
    /// between islands lack the flag and go back unchanged.
    from_disk: bool,
    generated_start: Option<usize>,
}

impl Clone for ChunkEntities {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows.clone(),
            preserved: self.preserved.clone(),
            persistent_data: self.persistent_data.clone(),
            from_disk: self.from_disk,
            generated_start: self.generated_start,
            registration: None,
        }
    }
}

impl Drop for ChunkEntities {
    fn drop(&mut self) {
        // 活盒重新交付时转交登记；盒子最终卸载才释放。
        // A live transfer carries its claims until redelivery or final unload.
        self.release_on_unload();
    }
}

impl ChunkEntities {
    /// 卸载结束维度占用；同维度活盒移交保留它。
    /// Release the dimension claims on unload. A live same-dimension handoff retains them.
    pub fn release_on_unload(&mut self) {
        if let Some((ids, dim)) = self.registration.take() {
            ids.update_handoffs(&self.rows, false);
            let index = ids.identities(dim);
            for row in &self.rows {
                index.release(row.public.uuid, row.public.uid);
            }
        }
    }
}

impl ChunkEntities {
    /// 盒子里有没有实体。`is_pristine` 用它判断盒子能不能丢掉。
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.preserved.is_empty()
    }

    /// 建模的三种实体，按 uid 排序。
    pub fn rows(&self) -> &[EntityRow] {
        &self.rows
    }

    /// 在实体首次入表前补全读档字段。
    ///
    /// Finish loading entity fields before first publication.
    pub fn rows_mut(&mut self) -> &mut [EntityRow] {
        &mut self.rows
    }

    /// 生成期新行排在读档行之后，首度交付时在岛线程检查生成。
    /// Newly generated rows follow decoded rows and are admitted on their island.
    pub fn append_generated(&mut self, rows: Vec<EntityRow>) {
        if !rows.is_empty() {
            self.generated_start.get_or_insert(self.rows.len());
            self.rows.extend(rows);
            self.from_disk = true;
        }
    }

    /// 重新生成的区块接回它自己存着的实体：存着的排在前面，生成的照旧算新生成。
    /// A regenerated chunk takes back its saved entities: they come first, and the generated
    /// ones still count as newly generated.
    pub fn adopt_saved(&mut self, mut saved: Self) {
        saved.append_generated(std::mem::take(&mut self.rows));
        saved.preserved.append(&mut self.preserved);
        *self = saved;
    }

    /// 原样保留的实体条目。
    pub fn preserved(&self) -> &[Tag] {
        &self.preserved
    }

    /// 刚从存档读出来，而且有实体带着插件数据。 / Just read from a save, with plugin data on some entity.
    pub fn arrives_with_data(&self) -> bool {
        self.from_disk && !self.persistent_data.is_empty()
    }

    /// 盒中各实体的持久数据。 / Persistent data traveling with the boxed rows.
    pub fn persistent_data(&self) -> &EntityPersistentData {
        &self.persistent_data
    }

    /// 装入按读档占位号索引的数据。 / Attach data indexed by the decoded placeholder IDs.
    pub fn with_persistent_data(mut self, data: EntityPersistentData) -> Self {
        self.persistent_data = data;
        self
    }

    /// 从实体行和保留条目建盒子，存档解码时用：放进表时重新取号、取种子。
    ///
    /// Build a box from decoded rows and preserved entries. Inserting it assigns
    /// fresh ids and seeds.
    pub fn from_parts(rows: Vec<EntityRow>, preserved: Vec<Tag>) -> Self {
        Self {
            rows,
            preserved,
            persistent_data: EntityPersistentData::new(),
            from_disk: true,
            generated_start: None,
            registration: None,
        }
    }
}

/// tick 期间被拿走的行记着原槽位和可就地复用的 `MobPublic` 缓冲。
///
/// A row checked out during a tick: remembers its original slot and any
/// reusable `MobPublic` buffer for in-place refresh on `put`.
#[derive(Debug, Clone)]
struct TakenSlot {
    row: usize,
    section: i64,
    chunk: ChunkPos,
    type_index: usize,
    uuid: [u8; 16],
    mob_public: Option<Box<super::mob::MobPublic>>,
    /// 所在段有方块实体关注时，取出那一刻的碰撞箱和物品堆。
    /// The box and stack at checkout when a block entity watches its sections.
    watch: Option<WatchFacts>,
}

/// 一行的公开数据里方块实体休眠关心的部分：碰撞箱和物品堆。
/// The parts of a row that sleeping block entities watch: its box and item stack.
type WatchFacts = (Aabb, Option<ItemStack>);

/// 带着玩家乘客离表的载具，离表那一刻的样子。官方 `Entity.setRemoved` 当场让乘客
/// `stopRiding`，`ServerPlayer.removeVehicle` 给每名玩家发载具身上效果的
/// `remove_mob_effect` 和载具的 `set_passengers`；Bamboo 的游戏层稍后才让玩家下车，载具已经
/// 不在表里，就读这一份。
///
/// A vehicle that left the table with player passengers, as it was when it left. Vanilla
/// `Entity.setRemoved` stops the passengers riding at once, and `ServerPlayer.removeVehicle`
/// sends each player a `remove_mob_effect` per effect on the vehicle and the vehicle's
/// `set_passengers`; Bamboo's game layer dismounts the players later, when the vehicle is no
/// longer in the table, so it reads this record instead.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DepartedVehicle {
    /// 离表前的脚底高度，用于乘客下车落位。
    /// Feet height at removal for the passenger's dismount.
    pub y: f64,
    /// 那时载具身上的效果（`getActiveEffects()` 的顺序）。杀死和丢弃（`KILLED` /
    /// `DISCARDED`）在 `LivingEntity.remove` 里先 `triggerOnDeathMobEffects` 清空效果，
    /// 再 `setRemoved`，所以只有卸载才留着。
    ///
    /// The effects on the vehicle then (`getActiveEffects()` order). Killing and discarding
    /// (`KILLED` / `DISCARDED`) clear them in `LivingEntity.remove` through
    /// `triggerOnDeathMobEffects` before `setRemoved`, so only unloading keeps them.
    pub effects: Vec<i32>,
    /// 离表时的乘客名单（上车顺序）。官方按这个顺序让乘客下车，第 `k` 名收到的名单是它后面
    /// 的那些。
    ///
    /// The passenger list on leaving (boarding order). Vanilla stops them in this order, so
    /// passenger `k` is sent the ones after it.
    pub passengers: Vec<EntityUid>,
}

/// [`EntityStore::with_mut`] 里当场离表的那一行在回调之前登记的样子：各索引里按这些摘。
///
/// What the indices recorded for a row that leaves the table inside
/// [`EntityStore::with_mut`], as of before the callback.
struct Departure {
    uid: EntityUid,
    uuid: [u8; 16],
    chunk: ChunkPos,
    type_index: usize,
    sections: ((i32, i32, i32), (i32, i32, i32)),
    /// 有方块实体在关注时，这一行原来的碰撞箱。
    /// The row's old box when block entities are watching.
    watched_box: Option<Aabb>,
}

/// 整行换成 `new` 以后要不要换工作站戳（[`EntityStore::job_site_stamp`]）：`new` 是持有
/// 工作站的活村民，并且 `old` 不是，或者两者的工作站、职业不同。
///
/// Whether replacing a row by `new` renews the job-site stamp
/// ([`EntityStore::job_site_stamp`]): `new` is a live villager holding a job site and
/// `old` is not, or their job sites or professions differ.
fn job_holder_changed(old: Option<&EntityPublic>, new: &EntityPublic) -> bool {
    fn holder(public: &EntityPublic) -> Option<&super::mob::villager::VillagerPublic> {
        match &public.kind {
            KindPublic::Mob(mob) if mob.holds_job_site() => mob.villager.as_deref(),
            _ => None,
        }
    }
    let Some(now) = holder(new) else {
        return false;
    };
    old.and_then(holder)
        .is_none_or(|before| before.job_site != now.job_site || before.profession != now.profession)
}

/// 刚由 [`Entity::split_reusing`] 生成或刷新的公开数据要不要换工作站戳：生物那一半记着
/// 这次刷新的结论。
///
/// Whether public data just built or refreshed by [`Entity::split_reusing`] renews the
/// job-site stamp: the mob half carries the verdict of that refresh.
fn refreshed_job_holder_changed(public: &EntityPublic) -> bool {
    matches!(&public.kind, KindPublic::Mob(mob) if mob.job_holder_changed.0)
}

/// 名单里有没有玩家（玩家 ID 都小于 [`FIRST_ENTITY_ID`]）。
/// Whether the list holds a player (player ids are all below [`FIRST_ENTITY_ID`]).
fn has_player(passengers: &[EntityUid]) -> bool {
    passengers.iter().any(|&uid| uid < FIRST_ENTITY_ID)
}

/// 空间索引的段坐标哈希：三个 `i32` 混合成 64 位，不用默认的 SipHash。
///
/// Fast non-cryptographic hasher for 3D section coordinates `(i32, i32, i32)`.
#[derive(Debug, Clone, Default)]
struct SectionHasherBuilder;

struct SectionHasher(u64);

impl std::hash::BuildHasher for SectionHasherBuilder {
    type Hasher = SectionHasher;

    fn build_hasher(&self) -> SectionHasher {
        SectionHasher(0)
    }
}

impl std::hash::Hasher for SectionHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(byte);
        }
    }

    #[inline]
    fn write_i32(&mut self, value: i32) {
        self.0 = self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ u64::from(value as u32).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    }
}

/// 空间索引一个 16³ 段里的行号集合：8 个以内内联存放，超过再溢到 `Vec`。
///
/// Row set for one 16³ spatial section: up to 8 rows inline, spilling to a
/// `Vec` beyond that.
#[derive(Debug, Clone)]
enum SectionRows {
    Inline { len: u8, items: [usize; 8] },
    Heap { rows: Vec<usize>, types: u64 },
}

impl Default for SectionRows {
    fn default() -> Self {
        Self::Inline {
            len: 0,
            items: [0; 8],
        }
    }
}

impl SectionRows {
    #[inline]
    fn as_slice(&self) -> &[usize] {
        match self {
            Self::Inline { len, items } => &items[..usize::from(*len)],
            Self::Heap { rows, .. } => rows.as_slice(),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.as_slice().len()
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    // 只用来证明某类型不在段里。碰撞和离场留下的位只会多查，命中仍要逐行核实。
    // Only prove absence. Collisions and stale bits after removal just cause an extra scan.
    fn type_bit(kind: i32) -> u64 {
        1u64.wrapping_shl(kind as u32)
    }

    fn candidates(&self, filter: Option<&[i32]>) -> &[usize] {
        if let (Self::Heap { types, .. }, Some(kinds)) = (self, filter)
            && kinds.iter().all(|&kind| types & Self::type_bit(kind) == 0)
        {
            return &[];
        }
        self.as_slice()
    }

    fn insert(&mut self, row: usize, boxes: &[RowBox]) {
        match self {
            Self::Inline { len, items } => {
                let count = usize::from(*len);
                if items[..count].contains(&row) {
                    return;
                }
                if count < items.len() {
                    items[count] = row;
                    *len += 1;
                } else {
                    let mut heap = Vec::with_capacity(16);
                    heap.extend_from_slice(items);
                    heap.push(row);
                    let types = heap
                        .iter()
                        .fold(0, |mask, &i| mask | Self::type_bit(boxes[i].entity_type));
                    *self = Self::Heap { rows: heap, types };
                }
            }
            Self::Heap { rows, types } => {
                *types |= Self::type_bit(boxes[row].entity_type);
                if !rows.contains(&row) {
                    rows.push(row);
                }
            }
        }
    }

    fn remove(&mut self, row: usize) {
        match self {
            Self::Inline { len, items } => {
                let count = usize::from(*len);
                if let Some(pos) = items[..count].iter().position(|&item| item == row) {
                    let last = count - 1;
                    items[pos] = items[last];
                    *len = last as u8;
                }
            }
            Self::Heap { rows, .. } => {
                if let Some(pos) = rows.iter().position(|&item| item == row) {
                    rows.swap_remove(pos);
                }
            }
        }
    }
}

/// 两个碰撞箱逐位相同（`NaN` 也按位比）。
///
/// Two boxes are bit-identical (`NaN` compared by bits too).
fn same_box(a: &Aabb, b: &Aabb) -> bool {
    [a.min_x, a.min_y, a.min_z, a.max_x, a.max_y, a.max_z]
        .iter()
        .zip([b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z])
        .all(|(x, y)| x.to_bits() == y.to_bits())
}

/// 一行在范围查询里要用的几项，见 `EntityStore::boxes`。
///
/// The few fields of a row that range queries filter on, see `EntityStore::boxes`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowBox {
    // 玩家和非玩家共用入段次序。岛拆合保留次序，借出再放回不算进段。
    // Players and other entities share entry order across island splits and row checkouts.
    section_order: u64,
    pub(crate) bounds: Aabb,
    pub(crate) uid: EntityUid,
    pub(crate) entity_type: i32,
}

impl RowBox {
    const EMPTY: Self = Self {
        section_order: 0,
        bounds: Aabb::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
        uid: EntityUid::MIN,
        entity_type: -1,
    };

    fn of(public: &EntityPublic, bounds: Aabb, section_order: u64) -> Self {
        Self {
            section_order,
            bounds,
            uid: public.uid,
            entity_type: public.kind.entity_type(),
        }
    }

    /// 和 `public` 现在的值逐位相同。 / Bit-identical to `public`'s current values.
    fn matches(&self, public: &EntityPublic) -> bool {
        same_box(&self.bounds, &public.bounding_box())
            && self.uid == public.uid
            && self.entity_type == public.kind.entity_type()
    }

    /// 范围查询的筛选：碰撞箱和 `area` 相交，类型在 `types` 里（不限时不看）。
    ///
    /// The range-query filter: the box meets `area` and the type is in `types`
    /// (any type when unrestricted).
    #[inline]
    pub(crate) fn passes(&self, area: Aabb, types: Option<&[i32]>) -> bool {
        self.bounds.intersects(area) && types.is_none_or(|types| types.contains(&self.entity_type))
    }

    /// 实体在覆盖的每个段都有一行索引。每轴只取查询起点和实体起点中较大的段，
    /// 其余段的命中无需写进候选缓冲。段的遍历顺序不影响结果。
    ///
    /// Each axis starts at the later of the query and box sections. Collect the row
    /// only there, independent of the order in which the grid is visited.
    #[inline]
    pub(crate) fn first_overlap(&self, first: (i32, i32, i32), here: (i32, i32, i32)) -> bool {
        let starts = |low, section, min| {
            low == section || min >= f64::from(section) * f64::from(SECTION_SIZE)
        };
        starts(first.0, here.0, self.bounds.min_x)
            && starts(first.1, here.1, self.bounds.min_y)
            && starts(first.2, here.2, self.bounds.min_z)
    }

    /// 同 [`Self::first_overlap`]，给大到只登记了一部分段的实体，见 [`indexed_range`]。
    /// As [`Self::first_overlap`] for an entity so big that only part of it is indexed, see
    /// [`indexed_range`].
    #[cold]
    fn first_indexed(&self, first: (i32, i32, i32), here: (i32, i32, i32)) -> bool {
        let (low, _) = indexed_range(&self.bounds);
        here.0 == low.0.max(first.0) && here.1 == low.1.max(first.1) && here.2 == low.2.max(first.2)
    }
}

/// 范围查询只暂存通过筛选的行，按 uid 或所在段排序。
///
/// Keep only matches, ordered by uid or by home section.
#[derive(Default)]
pub(crate) struct QueryScratch {
    pub(crate) found: Vec<(EntityUid, usize)>,
    pub(crate) homed: Vec<(i64, EntityUid, usize)>,
}

thread_local! {
    /// 每条线程留一份候选缓冲，查询用完放回；回调里嵌套的查询拿到的是一份新的空缓冲。
    ///
    /// One scratch per thread, handed back after each query; a query nested inside a
    /// visit callback gets a fresh empty one.
    static QUERY_SCRATCH: std::cell::Cell<Option<Box<QueryScratch>>> =
        const { std::cell::Cell::new(None) };
}

/// 借这条线程的候选缓冲跑一次查询。
///
/// Run one query with this thread's scratch buffers.
pub(crate) fn with_query_scratch<R>(query: impl FnOnce(&mut QueryScratch) -> R) -> R {
    let mut scratch = QUERY_SCRATCH
        .try_with(std::cell::Cell::take)
        .ok()
        .flatten()
        .unwrap_or_default();
    scratch.found.clear();
    scratch.homed.clear();
    let result = query(&mut scratch);
    let _ = QUERY_SCRATCH.try_with(|slot| slot.set(Some(scratch)));
    result
}

/// 按 uid 升序访问候选，`visit` 返回真的够 `limit` 个就停。
///
/// 只要前几个时不必整表排序：每轮从剩下的候选里选出 uid 最小的一批（第一批 `limit` 个，
/// 之后每轮翻倍）排好走一遍，够数就停。uid 各不相同，访问顺序和整表排序逐项相同；
/// `limit` 不小于候选数时就是一次整表排序。
///
/// Visit candidates in ascending uid order, stopping once `visit` has returned true
/// `limit` times. When only the first few are needed, each round selects and sorts the
/// smallest uids left (`limit` first, doubling every round) instead of sorting the
/// whole list. Uids are distinct, so the visit order equals a full sort item for item;
/// a `limit` no smaller than the candidate count is a single full sort.
pub(crate) fn visit_in_uid_order(
    found: &mut [(EntityUid, usize)],
    limit: usize,
    mut visit: impl FnMut(usize) -> bool,
) {
    let mut taken = 0;
    let mut start = 0;
    let mut batch = limit.max(1);
    while taken < limit && start < found.len() {
        let rest = &mut found[start..];
        let take = if batch < rest.len() {
            rest.select_nth_unstable_by_key(batch - 1, |&(uid, _)| uid);
            batch
        } else {
            rest.len()
        };
        rest[..take].sort_unstable_by_key(|&(uid, _)| uid);
        for &(_, row) in &rest[..take] {
            if taken >= limit {
                return;
            }
            if visit(row) {
                taken += 1;
            }
        }
        start += take;
        batch = batch.saturating_mul(2);
    }
}

/// 单体转化或一次分裂产生的新队员。 / New team members from a conversion or split.
#[derive(Debug, Clone)]
pub struct TeamConversion {
    /// 原实体 UUID。 / Source entity UUID.
    pub source: [u8; 16],
    /// 同次转化的目标 UUID。 / Target UUIDs in creation order.
    pub targets: Vec<[u8; 16]>,
    /// 原实体留在队里（附魔召唤的 `join_team`），不是转化。
    /// The source stays on its team (an enchantment summon's `join_team`), not a conversion.
    pub keep_source: bool,
}

/// 每个槽位占一位的集合。首次记入时才扩容，随后复用。
/// One bit per row. Grow on first use and retain storage between ticks.
#[derive(Clone, Debug, Default)]
struct RowBits {
    words: Vec<u64>,
    count: usize,
}

impl RowBits {
    #[inline(always)]
    fn set(&mut self, row: usize, on: bool) {
        if !on {
            self.remove(row);
            return;
        }
        let index = row / 64;
        if index >= self.words.len() {
            self.words.resize(index + 1, 0);
        }
        let mask = 1 << (row % 64);
        let word = &mut self.words[index];
        self.count += usize::from(*word & mask == 0);
        *word |= mask;
    }

    fn remove(&mut self, row: usize) {
        let mask = 1 << (row % 64);
        if let Some(word) = self.words.get_mut(row / 64)
            && *word & mask != 0
        {
            self.count -= 1;
            *word &= !mask;
        }
    }

    fn contains(&self, row: usize) -> bool {
        self.words
            .get(row / 64)
            .is_some_and(|word| word & (1 << (row % 64)) != 0)
    }

    fn next(&self, from: usize) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        let mut i = from / 64;
        let mut bits = *self.words.get(i)? & (u64::MAX << (from % 64));
        while bits == 0 {
            i += 1;
            bits = *self.words.get(i)?;
        }
        Some(i * 64 + bits.trailing_zeros() as usize)
    }
}

fn is_navigating(entry: &EntityRow) -> bool {
    matches!(&entry.state.kind, KindState::Mob(mob)
        if !mob.navigation.is_done() && !mob.navigation.has_delayed_recomputation)
}

/// 一个 region 的实体表。
///
/// 行槽的下标稳定，`take` / `put` O(1)；`index` 是 uid 到行号的映射，`grid` 是 16³ 段的行号索引。
/// 新生成的实体当场入表、对所有查询可见；两种驱动都在一刻开头拍好 tick 名单，所以它们
/// 这一刻不会被 tick，和官方 `addFreshEntity` 加进 `EntityTickList`（`forEach` 遍历的是
/// 开头那一份）一样。
///
/// A freshly spawned entity enters the table at once and every query sees it.
/// Both drivers take their tick list at the start of the tick, so it does not tick
/// this time, as with vanilla `addFreshEntity` adding to the `EntityTickList` that
/// `forEach` iterates as it was at the start.
#[derive(Debug)]
pub struct EntityStore {
    /// 所有者只在真实世界安装回调。 / The owner binds callbacks only on live worlds.
    pub hooks: super::hooks::EntityHooks,
    slots: Vec<Option<EntityRow>>,
    /// 每一行的碰撞箱（`EntityPublic::bounding_box`）、uid 和注册表实体类型，和 `slots`
    /// 同长同下标。活行的这一项总是等于那一行现在的值：行只在登记空间索引的那几处换内容，
    /// 那几处本来就要算碰撞箱，顺手记下。范围查询只按它筛，不必去碰那一大行、重算尺寸。
    /// 借出时保留之前的范围，查询到访问时再看行在不在。
    ///
    /// Each row's collision box (`EntityPublic::bounding_box`), uid and registry entity
    /// type, parallel to `slots`. For a live row it always equals that row's current
    /// values: rows only change where the spatial index is updated, which computes the
    /// box anyway. Range queries filter on it alone instead of touching the large row.
    /// Keep the old range during checkout. Queries check the slot when visiting.
    boxes: Vec<RowBox>,
    /// 登记过大到只登记了一部分段的实体，见 [`indexed_range`]；登记过就一直是真。
    /// Whether an entity too big to be indexed whole was ever added, see [`indexed_range`].
    oversized: bool,
    /// 正在跟随路径的行。 / Rows following a path.
    navigating: RowBits,
    /// 至少有一个标签的行。标签在那一大行里，`tag=` 选择器先按这里筛。只在行进表、离表和被
    /// 改动（[`Self::with_mut`]）时更新，实体自己的一刻不改标签。
    ///
    /// Rows with at least one tag. Tags live in the large row, so a `tag=` selector filters
    /// on this first. Updated when a row arrives, leaves or is edited ([`Self::with_mut`]);
    /// an entity's own tick never changes its tags.
    tagged: RowBits,
    /// 包含借出行的预留位置。仅槽位有值的行对查询可见。
    /// Includes reserved positions. Only occupied slots are visible to queries.
    index: BTreeMap<EntityUid, usize>,
    // uid 的低位只给出行号提示。碰撞、取出、复用时以活行的 uid 为准，
    // 找不到仍查有序索引。提示不参与枚举，也不随每次取出和放回改写。
    // Low uid bits give only a hint. Check the live uid after collisions,
    // checkout or reuse, falling back to the ordered index. Never enumerate
    // the hints or rewrite them on every checkout and return.
    row_hints: Vec<u32>,
    /// tick 期间被拿出去的行记着原来的槽位和可复用公开缓冲，`put` 放回同一个槽位。
    /// 每个实体每刻进出一次，用保留容量的哈希表。要按 uid 顺序时先排序。
    /// Every entity enters and leaves once per tick, so the table keeps its
    /// capacity. Sort by uid where the order matters.
    taken: HashMap<EntityUid, TakenSlot, SectionHasherBuilder>,
    track_score_removals: bool,
    /// 待交回主控的珍珠事件。 / Pearl events awaiting hand-back.
    pub pearl_events: Vec<super::thrown_egg::PearlEvent>,
    destroyed_holders: Vec<[u8; 16]>,
    team_conversions: Vec<TeamConversion>,
    pending_forgiveness: Vec<(EntityUid, super::mob::neutral::PlayerDeath)>,
    free: Vec<usize>,
    grid: HashMap<(i32, i32, i32), SectionRows, SectionHasherBuilder>,
    /// 按区块和类型的两个有序集合在 tick 借出期间保留原键。读者跳过 taken，
    /// 归还时只改变化的键，离表时才删除。拆岛和整柱搬移都要求 taken 为空。
    ///
    /// Both ordered sets retain the old keys during a tick checkout. Readers skip
    /// taken ids. Update changed keys on return and erase departures. Chunk moves
    /// and splits require an empty checkout table.
    by_chunk: HashMap<ChunkPos, BTreeSet<EntityUid>>,
    /// 按注册表实体类型的子索引：类型 ID → uid 升序的行号集合。
    by_type: BTreeMap<usize, BTreeSet<EntityUid>>,
    /// 硬碰撞实体的 uid 集合，现在恒为空。
    hard_colliding: BTreeSet<EntityUid>,
    /// 共享的 ID 分配器句柄；表里不再有自己的计数器。
    /// Handle to the shared id allocator; the store has no counter of its own.
    ids: EntityIds,
    dimension: DimId,
    /// 这个岛的实体种子源：每个实体生成（或读盘放进来）时从这里取一个 `nextLong` 当
    /// 自己随机源的种子，见 [`Self::next_entity_seed`]。官方实体的随机源不带种子，
    /// 所以种子从哪来不影响和官方一致；放在实体表上，拆合时跟着表走，取过的种子
    /// 留在实体身上。和网络 ID 无关：多个岛交替取号也不改变谁拿到哪个种子。
    ///
    /// The island's entity seed source. Every entity spawned (or loaded from disk)
    /// takes one `nextLong` from it as the seed of its own random. Vanilla entity
    /// randoms are unseeded, so the source does not affect vanilla parity. It lives
    /// on the table and splits and merges with it; a drawn seed stays on its entity.
    /// Independent of network ids, so islands interleaving id allocation do not
    /// change which entity gets which seed.
    seeds: JavaRandom,
    ticking: bool,
    /// 读盘时不认识的实体类型，按区块原样保留。
    preserved: Vec<Tag>,
    persistent_data: EntityPersistentData,
    /// 睡着的方块实体关注的 16³ 段。空表时实体写入完全不额外做事。
    watched_sections: HashSet<(i32, i32, i32)>,
    /// 位置或堆变了的实体的新包围盒，交给方块实体表精确判定。
    wake_events: Vec<Aabb>,
    /// 刚进世界的实体的公开数据，供同步层按官方 `ChunkMap.addEntity` 的时机建
    /// `ServerEntity`。`sync` 每刻取走一次。
    ///
    /// Public data for entities that just joined the world, so the sync layer
    /// can create its tracking state at vanilla `ChunkMap.addEntity` timing.
    spawn_snapshots: Vec<EntityPublic>,
    /// 这一刻被丢弃的生物身上还没发出去的事件（例如死亡动画结束的 `Poof`）。
    /// 实体行已经离表，`take_mob_events` 从这里补上，顺序按 uid。每条记着生物离场时
    /// 所在的区块：行已经不在了，岛拆分时只能靠它知道这条事件该跟哪一边走。
    ///
    /// Events left on mobs discarded this tick (e.g. the `Poof` at the end of
    /// the death animation). Their rows are gone; `take_mob_events` appends
    /// these in uid order. Each entry keeps the chunk the mob was in when it
    /// left: with the row gone, an island split has nothing else to tell
    /// which side the events belong to.
    departed_mob_events: BTreeMap<EntityUid, (ChunkPos, Vec<super::mob::MobEvent>)>,
    /// `Entity.setRemoved` / `ejectPassengers` 甩下来的玩家乘客。方块层没有玩家行，
    /// 游戏层在自己的阶段取走并按官方 `Avatar.removeVehicle` 找落点。
    /// 拆岛时跟着玩家走（[`Self::hand_over_ejected`]），rebase 不碰，absorb 并进来。
    ///
    /// Player passengers ejected by `Entity.setRemoved` / `ejectPassengers`. The
    /// block layer has no player rows; the game layer drains these in its own
    /// phase and applies vanilla `Avatar.removeVehicle` landing. A split hands
    /// them over with the players ([`Self::hand_over_ejected`]) and a merge joins them.
    ejected_player_passengers: BTreeSet<EntityUid>,
    /// 带着玩家乘客离表的载具（[`DepartedVehicle`]），按载具 uid 记。游戏层处理完被甩的玩家后
    /// 清空；拆岛、合岛和 [`Self::ejected_player_passengers`] 一样。
    ///
    /// Vehicles that left with player passengers ([`DepartedVehicle`]), by vehicle uid. The
    /// game layer clears them once the ejected players are handled; splits and merges treat
    /// them like [`Self::ejected_player_passengers`].
    departed_vehicles: BTreeMap<EntityUid, DepartedVehicle>,
    /// 对拍用：开着时，当场离表的实体按离场那一刻的样子记在这里，见
    /// [`Self::log_departures`]。平时是 `None`，离场路径只多一次判断。
    ///
    /// For oracles: while on, entities that leave the table at once are recorded
    /// as they were when they left, see [`Self::log_departures`]. `None` normally,
    /// costing the departure path one check.
    departure_log: Option<Vec<Entity>>,
    /// 三档降频的限量唤醒令牌桶（每岛一份）。缺省按刻号 0 的满桶起。
    wake_tokens: super::mob::throttle::WakeTokens,
    /// 独立寻路阶段（开关，缺省关）的每岛状态：挂起请求、下一刻交付、失败冷却。
    /// 缺省精确模式下恒为空，不进存档、不同步客户端。
    pathfinding: super::mob::pathfinding::PhaseState,
    /// 工作站戳，见 [`Self::job_site_stamp`]。
    job_stamp: JobSiteStamp,
}

/// 工作站戳的取值。全进程不重复，所以两张表、或者一张表前后两个状态不会碰巧同值。
/// 只用来让缓存失效，不参与任何结果，调试输出里不带数值。
///
/// A job-site stamp value, unique in the process so that two tables, or two states of
/// one table, never share one by accident. It only invalidates caches and never feeds
/// a result; debug output omits the number.
#[derive(Clone, Copy)]
struct JobSiteStamp(u64);

impl JobSiteStamp {
    fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl std::fmt::Debug for JobSiteStamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JobSiteStamp")
    }
}

impl Clone for EntityStore {
    fn clone(&self) -> Self {
        // 整表克隆是独立的模拟快照，只有拆岛时才共享身份登记。
        // A cloned simulation owns its claims. Island splits explicitly share them.
        let ids = EntityIds {
            counter: self.ids.counter.clone(),
            dimensions: Arc::new(std::array::from_fn(|index| {
                self.ids.dimensions[index].clone()
            })),
        };
        Self {
            hooks: Default::default(),
            slots: self.slots.clone(),
            boxes: self.boxes.clone(),
            oversized: self.oversized,
            navigating: self.navigating.clone(),
            tagged: self.tagged.clone(),
            index: self.index.clone(),
            row_hints: self.row_hints.clone(),
            taken: self.taken.clone(),
            track_score_removals: self.track_score_removals,
            pearl_events: self.pearl_events.clone(),
            destroyed_holders: self.destroyed_holders.clone(),
            team_conversions: self.team_conversions.clone(),
            pending_forgiveness: self.pending_forgiveness.clone(),
            free: self.free.clone(),
            grid: self.grid.clone(),
            by_chunk: self.by_chunk.clone(),
            by_type: self.by_type.clone(),
            hard_colliding: self.hard_colliding.clone(),
            ids,
            dimension: self.dimension,
            seeds: self.seeds,
            ticking: self.ticking,
            preserved: self.preserved.clone(),
            persistent_data: self.persistent_data.clone(),
            watched_sections: self.watched_sections.clone(),
            wake_events: self.wake_events.clone(),
            spawn_snapshots: self.spawn_snapshots.clone(),
            departed_mob_events: self.departed_mob_events.clone(),
            ejected_player_passengers: self.ejected_player_passengers.clone(),
            departed_vehicles: self.departed_vehicles.clone(),
            departure_log: self.departure_log.clone(),
            wake_tokens: self.wake_tokens,
            pathfinding: self.pathfinding.clone(),
            job_stamp: JobSiteStamp::fresh(),
        }
    }
}

impl Default for EntityStore {
    fn default() -> Self {
        Self::with_ids(EntityIds::default())
    }
}

impl EntityStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 换掉种子源。对拍的假世界用它和官方那边的种子序列对齐。
    ///
    /// Replace the seed source; oracle worlds use it to line up with the
    /// official side's seed sequence.
    pub fn set_entity_seeds(&mut self, seed: i64) {
        self.seeds = JavaRandom::new(seed);
    }

    /// 种子源现在的样子（连同内部状态）。主控把全部岛临时拼成一个时存下每个岛的种子源，
    /// 拆回去时原样换上（[`Self::set_entity_seed_source`]）。
    ///
    /// The seed source as it is now, state included. When the master
    /// temporarily joins every island into one it keeps each island's source
    /// and puts it back unchanged afterwards ([`Self::set_entity_seed_source`]).
    pub const fn entity_seed_source(&self) -> JavaRandom {
        self.seeds
    }

    /// 换上一个存下来的种子源（接着它原来的状态往下取）。
    ///
    /// Install a saved seed source, continuing from its state.
    pub fn set_entity_seed_source(&mut self, source: JavaRandom) {
        self.seeds = source;
    }

    /// 取下一个实体种子：新实体的随机源是 `JavaRandom::new(这个数)`。
    ///
    /// The next entity seed: a new entity's random is `JavaRandom::new(seed)`.
    pub fn next_entity_seed(&mut self) -> i64 {
        self.seeds.next_long()
    }

    /// 种子源现在的状态，拆合核对和测试用。
    ///
    /// The seed source's current state, for split checks and tests.
    pub const fn entity_seed_state(&self) -> i64 {
        self.seeds.state()
    }

    /// 独立寻路阶段的状态（每岛一份）。
    pub fn pathfinding(&self) -> &super::mob::pathfinding::PhaseState {
        &self.pathfinding
    }

    pub fn pathfinding_mut(&mut self) -> &mut super::mob::pathfinding::PhaseState {
        &mut self.pathfinding
    }

    /// 收走这一刻挂起的寻路请求，交给阶段统一算。按（uid, 序号）升序。
    ///
    /// Collect the path requests suspended this tick and hand them to the phase;
    /// ascending (uid, serial).
    pub fn take_path_requests(&mut self, now: i64) -> Vec<super::mob::pathfinding::Pending> {
        let mut out = Vec::new();
        for row in self.slots.iter_mut().flatten() {
            let KindState::Mob(mob) = &mut row.state.kind else {
                continue;
            };
            let Some(request) = mob.navigation.pending_request.take() else {
                continue;
            };
            // 挂起请求属于它那份导航的 owner，而不是恰好存下这行的 uid。控制载具的
            // 骑手借载具导航发请求：`NavMob.owner_uid` 是载具，结果也要按载具 uid 记账、
            // 挂回载具的导航，下一刻骑手再借到它。普通生物 owner_uid 就等于本行 uid。
            //
            // The pending request belongs to the owner of its navigation, not
            // necessarily the row that happens to hold it. A controlling rider
            // borrows the vehicle's navigation, so `NavMob.owner_uid` is the
            // vehicle: account and deliver by that uid. For an ordinary mob the
            // two are equal.
            let uid = request.nav.owner_uid;
            out.push(super::mob::pathfinding::Pending::new(
                uid,
                request,
                now,
                mob.target.is_some(),
                mob.target.unwrap_or(-1),
            ));
        }
        out.sort_by_key(|pending| (pending.uid, pending.local_serial));
        out
    }

    /// 把上一刻算好的结果挂到各生物的导航上；下一刻 `tick_mob` 开头统一处理。
    ///
    /// Attach last tick's outcomes to their mobs' navigation; `tick_mob` applies
    /// them at the start of the next tick.
    pub fn begin_path_tick(&mut self) {
        let outcomes = self.pathfinding.take_deliveries();
        if outcomes.is_empty() {
            return;
        }
        for outcome in outcomes {
            let Some(&row) = self.index.get(&outcome.uid) else {
                continue;
            };
            let Some(entry) = self.slots[row].as_mut() else {
                continue;
            };
            let KindState::Mob(mob) = &mut entry.state.kind else {
                continue;
            };
            mob.navigation.replay = Some(outcome.replay());
        }
    }

    /// 从指定的实体 ID 开始分配（自己一个新计数器）。oracle 的假世界用这个对齐官方的
    /// `getNextEntityId`。
    ///
    /// Allocate from `next_id` on a fresh counter of its own; oracle worlds use
    /// this to line up with the official `getNextEntityId`.
    pub fn with_next_id(next_id: EntityUid) -> Self {
        Self::with_ids(EntityIds::starting_at(next_id))
    }

    /// 用世界共享的分配器建一张空表。
    ///
    /// An empty store drawing ids from the world's shared allocator.
    pub fn with_ids(ids: EntityIds) -> Self {
        let seed = ids
            .counter
            .store_seed
            .fetch_add(0x61c8_8646_80b5_83eb, Ordering::Relaxed);
        Self {
            hooks: Default::default(),
            slots: Vec::new(),
            boxes: Vec::new(),
            oversized: false,
            navigating: RowBits::default(),
            tagged: RowBits::default(),
            index: BTreeMap::new(),
            row_hints: Vec::new(),
            taken: HashMap::default(),
            track_score_removals: false,
            pearl_events: Vec::new(),
            destroyed_holders: Vec::new(),
            team_conversions: Vec::new(),
            pending_forgiveness: Vec::new(),
            free: Vec::new(),
            grid: HashMap::with_hasher(SectionHasherBuilder),
            by_chunk: HashMap::new(),
            by_type: BTreeMap::new(),
            hard_colliding: BTreeSet::new(),
            ids,
            dimension: DimId::Overworld,
            seeds: JavaRandom::new(seed),
            ticking: false,
            preserved: Vec::new(),
            persistent_data: EntityPersistentData::new(),
            watched_sections: HashSet::new(),
            wake_events: Vec::new(),
            spawn_snapshots: Vec::new(),
            departed_mob_events: BTreeMap::new(),
            ejected_player_passengers: BTreeSet::new(),
            departed_vehicles: BTreeMap::new(),
            departure_log: None,
            wake_tokens: super::mob::throttle::WakeTokens::full(
                0,
                super::mob::throttle::Config::OFF,
            ),
            pathfinding: super::mob::pathfinding::PhaseState::default(),
            job_stamp: JobSiteStamp::fresh(),
        }
    }

    /// 工作站戳：表里任何一行变成「持有工作站的活村民」，或者这样的一行换了工作站、职业时
    /// 换一个新值；别的改动不换。两次读到同一个值，说明这期间一直在表里的实体没有谁从
    /// 「不是某个工作站的竞争者」变成「是」。`PoiCompetitorScan` 靠它跳过重复的逐个读取。
    ///
    /// 换戳的地方：取出放回、整行修改和并行发布这三处原地刷新公开数据时按刷新前后比较；
    /// 整行替换时拿新旧两行比较；新行入表（生成、读盘、岛的拆合、跨维度）时只要是持有者就换。
    /// 其余原地改行的地方（降频、展示框、乘客表、速度）不碰职业、工作站、血量和类型。
    ///
    /// The job-site stamp gets a new value whenever a row becomes a live villager
    /// holding a job site, or such a row changes its job site or profession, and stays
    /// on any other edit. Reading the same value twice means no entity that stayed in
    /// the table went from not competing for some job site to competing for it.
    /// `PoiCompetitorScan` uses it to skip reading everybody again.
    ///
    /// It is renewed where public data is refreshed in place (checkout and return,
    /// whole-row edits, parallel publishing) by comparing before and after, on whole-row
    /// replacement by comparing both rows, and on every arriving row that is a holder
    /// (spawns, loads, island splits and merges, dimension changes). The other in-place
    /// edits (throttling, item frames, passenger lists, velocity) never touch the
    /// profession, job site, health or type.
    pub fn job_site_stamp(&self) -> u64 {
        self.job_stamp.0
    }

    fn renew_job_site_stamp(&mut self) {
        self.job_stamp = JobSiteStamp::fresh();
    }

    /// 这张表取号用的分配器句柄。
    ///
    /// The allocator handle this store draws ids from.
    pub fn ids_handle(&self) -> &EntityIds {
        &self.ids
    }

    /// 测量专用，在刷完事件的刻边界核对索引，返回槽数、空闲数和维度 UUID 登记数。
    /// At a drained tick boundary check indices and report slots, free slots and dimension claims.
    #[cfg(feature = "oracle-samples")]
    pub fn retained_slots(&self) -> (usize, usize, usize) {
        assert!(self.sub_index_matches());
        assert_eq!(self.slots.iter().flatten().count(), self.index.len());
        assert_eq!(self.slots.len(), self.free.len() + self.index.len());
        assert!(self.taken.is_empty());
        assert!(self.spawn_snapshots.is_empty() && self.departed_mob_events.is_empty());
        assert!(self.ejected_player_passengers.is_empty() && self.departed_vehicles.is_empty());
        assert!(
            self.ids
                .counter
                .handoffs
                .get()
                .is_none_or(|h| h.lock().unwrap().is_empty())
        );
        if self.index.is_empty() {
            assert!(self.grid.is_empty() && self.persistent_data.is_empty());
        }
        (
            self.slots.len(),
            self.free.len(),
            self.ids.identities(self.dimension).len(),
        )
    }

    pub fn len(&self) -> usize {
        self.index.len() - self.taken.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 读盘时不认识的实体类型，按区块原样保留。给每刻的内容指纹用（补 9）。
    /// Unknown entity types kept verbatim from disk, used by the per-tick content fingerprint (item 9).
    pub fn preserved(&self) -> &[Tag] {
        &self.preserved
    }

    /// 按 uid 升序的所有 ID，也就是生成的先后。
    pub fn ids(&self) -> Vec<EntityUid> {
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
        self.index
            .keys()
            .copied()
            .filter(|uid| !self.taken.contains_key(uid))
            .collect()
    }

    /// 已经在 tick 列表里的实体，组装成完整快照。正在 tick 的那一个不在里面。
    pub fn get(&self, uid: EntityUid) -> Option<Entity> {
        let row = *self.index.get(&uid)?;
        Some(self.slots[row].as_ref()?.clone().into_entity())
    }

    /// 只读公开数据。正在 tick 的那一个读不到。
    pub fn public_at(&self, uid: EntityUid) -> Option<&EntityPublic> {
        if let Some(row) = self.hinted_row(uid) {
            return Some(&self.slots[row].as_ref()?.public);
        }
        let row = *self.index.get(&uid)?;
        Some(&self.slots[row].as_ref()?.public)
    }

    #[inline]
    fn hinted_row(&self, uid: EntityUid) -> Option<usize> {
        let key = uid as usize & self.row_hints.len().wrapping_sub(1);
        let row = *self.row_hints.get(key)? as usize;
        (self.row_at(row)?.public.uid == uid).then_some(row)
    }

    pub(crate) fn spawn_was_accepted(&self, uid: EntityUid) -> bool {
        self.spawn_snapshots
            .binary_search_by_key(&uid, |snapshot| snapshot.uid)
            .is_ok()
    }

    /// 零克隆查询实体游戏事件监听者的脚下 / 眼睛区段，给 `sync_entity_listeners` 用。
    ///
    /// Zero-clone lookup of an entity game-event listener's feet / eye sections for
    /// `sync_entity_listeners`.
    pub(crate) fn entity_listener_section(
        &self,
        uid: EntityUid,
    ) -> Option<crate::game_event::registry::ListenerSections> {
        let row = *self.index.get(&uid)?;
        let entry = self.slots.get(row)?.as_ref()?;
        Self::row_listener_section(entry)
    }

    /// 零克隆列出表里所有带游戏事件监听者的实体及其脚下 / 眼睛区段（按 uid 升序）。
    ///
    /// Zero-clone list of all entities carrying a game-event listener with their feet /
    /// eye sections, in ascending uid order.
    pub(crate) fn collect_entity_listener_sections(
        &self,
        out: &mut Vec<(EntityUid, crate::game_event::registry::ListenerSections)>,
    ) {
        for (&uid, &row) in &self.index {
            if let Some(entry) = self.slots.get(row).and_then(Option::as_ref)
                && let Some(section) = Self::row_listener_section(entry)
            {
                out.push((uid, section));
            }
        }
    }

    fn row_listener_section(
        entry: &EntityRow,
    ) -> Option<crate::game_event::registry::ListenerSections> {
        let KindState::Mob(mob) = &entry.state.kind else {
            return None;
        };
        mob.entity_listener.as_ref()?;
        Some(crate::game_event::dispatch::listener_sections(
            entry.public.position,
            mob.eye_height,
        ))
    }

    /// 改一行：原地移出、交给回调、再复用旧公开缓冲拆回两半，不克隆整行。
    ///
    /// 回调把实体标成 removed（`discard` / `kill` 之类）时，这一行当场离表，和官方
    /// `Entity.setRemoved` 一样：查询、按 uid / UUID 找都当场找不到，这一刻也不会再 tick；
    /// 离场事件和计分板记录留给同步层，骑乘和商队关系当场断开，UUID 和槽位当场释放。
    ///
    /// Mutate one row in place: move out, run the callback, split back while
    /// reusing the previous `MobPublic` buffer, without cloning the row.
    ///
    /// When the callback marks the entity removed (`discard`, `kill` and the like)
    /// the row leaves the table at once, like vanilla `Entity.setRemoved`: queries
    /// and uid / UUID lookups stop finding it and it does not tick again this tick.
    /// Its departing events and scoreboard record are kept for the sync layer,
    /// riding and caravan links are cut, and the UUID and slot are released.
    pub fn with_mut<R>(&mut self, uid: EntityUid, f: impl FnOnce(&mut Entity) -> R) -> Option<R> {
        self.edit(uid, |entity, _| f(entity))
    }

    /// 原位重读实体数据。`Entity.load` 保留骑乘关系与冷却，展示实体的外部移动计数也保留。
    /// `tags` 是读入数据里的 `Tags`：原地加载先清空标签集合再按原顺序加回，保留已经扩大的桶表。
    /// 返回是否要在载入位置发出方块生物变大产生的溅水事件。
    /// Reload in place, retaining riding links, boarding cooldown and external display movement.
    /// `tags` is the loaded data's `Tags`: loading in place clears the tag set and adds them
    /// back in their order, keeping the enlarged table. Return whether resizing a cube
    /// requires a splash event at the loaded position.
    pub fn reload(&mut self, uid: EntityUid, row: EntityRow, tags: Option<&Tag>) -> bool {
        let (mut rebuilt, fresh) = row.into_entity_reusing();
        let splash = self.edit(uid, |live, cache| {
            rebuilt.id = uid;
            rebuilt.vehicle = live.vehicle;
            rebuilt.boarding_cooldown = live.boarding_cooldown;
            rebuilt.passengers = std::mem::take(&mut live.passengers);
            if let EntityKind::Decor(before) = &live.kind
                && let Some(after) = rebuilt.decor_mut()
            {
                after.push_generation = before.push_generation;
            }
            let mut capacity = std::mem::take(&mut live.tag_capacity);
            capacity.observe(live.tags());
            *rebuilt.tags_mut() = capacity.read(tags);
            rebuilt.tag_capacity = capacity;
            // 代数只在同一份表内有意义。重读后复用新行自带的公开快照。
            // Generations are local to a table. Reuse the snapshot from the reloaded row.
            *cache = fresh;
            let splash = super::mob::slime::restore_live_resize(live, &mut rebuilt);
            *live = rebuilt;
            splash
        });
        if let Some(row) = self.public_at(uid) {
            self.ids
                .identities(self.dimension)
                .update(&row.uuid, Claim::row(row));
        }
        splash.unwrap_or(false)
    }

    fn edit<R>(
        &mut self,
        uid: EntityUid,
        f: impl FnOnce(&mut Entity, &mut Option<Box<super::mob::MobPublic>>) -> R,
    ) -> Option<R> {
        let row = *self.index.get(&uid)?;
        let entry = self.slots[row].take()?;
        let old_chunk = entry.public.chunk_position();
        let old_y = entry.public.position.y.floor() as i32 >> 4;
        let old_type = entry.public.kind.type_index();
        let old_hard = is_hard_colliding(&entry.public);
        let old_sections = indexed_range(&self.cached_box(row, &entry.public));
        let old_watch =
            (!self.watched_sections.is_empty()).then(|| Self::watch_facts(&entry.public));
        let old_uuid = entry.public.uuid;
        let (mut entity, mut mob_public) = entry.into_entity_reusing();
        let result = if self.hooks.mask & super::hooks::TARGET != 0 {
            self.hooks.scope(|| {
                let _actor = super::hooks::bind_actor(&entity, entity.kind.entity_type());
                f(&mut entity, &mut mob_public)
            })
        } else {
            f(&mut entity, &mut mob_public)
        };
        if entity.removed {
            self.depart_in_place(
                row,
                &entity,
                Departure {
                    uid,
                    uuid: old_uuid,
                    chunk: old_chunk,
                    type_index: old_type,
                    sections: old_sections,
                    watched_box: old_watch.map(|(bounds, _)| bounds),
                },
            );
            return Some(result);
        }
        self.follow_identity_change(old_uuid, mob_public.as_deref(), &mut entity);
        let new = entity.split_reusing(mob_public);
        if refreshed_job_holder_changed(&new.public) {
            self.renew_job_site_stamp();
        }
        let new_chunk = new.public.chunk_position();
        if old_chunk != new_chunk {
            self.chunk_index_remove(uid, old_chunk);
            self.chunk_index_add(uid, new_chunk);
        }
        let new_type = new.public.kind.type_index();
        let new_hard = is_hard_colliding(&new.public);
        if old_type != new_type || old_hard != new_hard {
            self.type_index_remove(uid, old_type);
            self.hard_colliding.remove(&uid);
            self.index_sub(uid, &new.public);
        }
        if let Some(before) = old_watch {
            let now = Self::watch_facts(&new.public);
            if before != now {
                self.note_entity_change(now.0);
            }
        }
        let order = if old_chunk != new_chunk || old_y != new.public.position.y.floor() as i32 >> 4
        {
            next_section_order()
        } else {
            self.boxes[row].section_order
        };
        self.update_grid(row, &new.public, Some(old_sections), order);
        self.record_bits(row, &new);
        self.slots[row] = Some(new);
        Some(result)
    }

    /// 只在活物状态或 UUID 改变时写维度登记表。UUID 冲突时保留旧值。
    /// Update the dimension registry only on eligibility or UUID changes, retaining the old UUID on conflict.
    fn follow_identity_change(
        &self,
        old: [u8; 16],
        prior: Option<&super::mob::MobPublic>,
        entity: &mut Entity,
    ) {
        if entity.uuid == old {
            if let Some(before) = prior
                && let Some(after) = entity.kind.mob()
                && (before.is_alive() != (after.health > 0.0)
                    || before.invulnerable != after.invulnerable
                    || before.mob_type != after.mob_type)
            {
                self.ids
                    .identities(self.dimension)
                    .update(&old, Claim::entity(entity));
            }
            return;
        }
        if self.registered_uid(&old) != Some(entity.id) {
            return;
        }
        self.release_uuid(old, entity.id);
        if !self.claim_entity(entity) {
            entity.set_uuid(old);
            self.claim_entity(entity);
        }
    }

    /// 同 [`EntityStore::with_mut`]，但回调是 `dyn`，给 `&mut dyn Level` 用。
    pub fn with_mut_dyn(&mut self, uid: EntityUid, f: &mut dyn FnMut(&mut Entity)) -> bool {
        self.with_mut(uid, f).is_some()
    }

    /// 完整快照的只读遍历，按 uid 升序。
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.index.values().filter_map(|&row| {
            self.slots[row]
                .as_ref()
                .map(|entry| entry.clone().into_entity())
        })
    }

    /// 按 uid 访问同步基准，再把生物的待发速度标记交给追踪器。首次跟踪也能看到本刻的标记。
    /// Visit each baseline in uid order before publishing pending velocity marks, including
    /// those on newly tracked mobs.
    pub fn publish_tracking_changes(&mut self, mut baseline: impl FnMut(&EntityPublic)) {
        for &slot in self.index.values() {
            let Some(row) = self.slots[slot].as_mut() else {
                continue;
            };
            baseline(&row.public);
            if let KindState::Mob(mob) = &mut row.state.kind {
                let flags = &mut row.public.outside_sync;
                if std::mem::take(&mut mob.knockback_sync) {
                    flags.pushed = flags.pushed.wrapping_add(1);
                }
                if std::mem::take(&mut mob.hurt_marked) {
                    flags.hurt = flags.hurt.wrapping_add(1);
                }
            }
        }
    }

    /// 按 uid 升序遍历公开数据。
    pub fn iter_public(&self) -> impl Iterator<Item = &EntityPublic> + '_ {
        self.index
            .values()
            .filter_map(|&row| self.slots[row].as_ref().map(|entry| &entry.public))
    }

    /// uid 到行号。`ids()` 已经按 uid 升序，所以这个映射也是升序。
    pub fn row_of(&self, uid: EntityUid) -> Option<usize> {
        let row = *self.index.get(&uid)?;
        self.slots[row].as_ref().map(|_| row)
    }
    /// 一个类型里全部实体的 uid，按 uid 升序；遍历顺序和 `ids()` 一致。
    ///
    /// Uids of all entities of one registry type, in ascending order: the same
    /// iteration order as `ids()`.
    pub fn uids_of_type(&self, entity_type: i32) -> impl Iterator<Item = EntityUid> + '_ {
        let key = usize::try_from(entity_type).unwrap_or(usize::MAX);
        self.by_type
            .get(&key)
            .into_iter()
            .flat_map(BTreeSet::iter)
            .filter(|uid| !self.taken.contains_key(*uid))
            .copied()
    }

    /// 一个类型的实体有几个，算上正在 tick 的那一个。
    /// How many entities of one type, including the one being ticked.
    pub fn count_of_type(&self, entity_type: i32) -> usize {
        usize::try_from(entity_type)
            .ok()
            .and_then(|key| self.by_type.get(&key))
            .map_or(0, BTreeSet::len)
    }

    /// 按类型筛选的空间范围查询：只取 `types` 里那几种注册表实体类型，顺序仍是
    /// uid 升序。候选数远小于全量扫描时（例如守卫者塔里全是守卫者）省掉逐个访问。
    ///
    /// Type-filtered spatial query: visit only the given registry entity types, still
    /// in ascending uid order. Avoids touching every candidate when they mostly
    /// do not match (e.g. a guardian tower full of guardians).
    pub fn for_each_of_types_in(
        &self,
        area: Aabb,
        types: &[i32],
        visit: &mut dyn FnMut(&EntityPublic),
    ) {
        self.visit_matching_in(area, usize::MAX, Some(types), &mut |public| {
            visit(public);
            true
        });
    }

    /// 硬碰撞体索引里的 uid（船、活着的潜影贝和快乐恶魂，见 [`is_hard_colliding`]），按 uid
    /// 升序。
    ///
    /// Uids in the hard-collider index (boats, living shulkers and happy ghasts; see
    /// [`is_hard_colliding`]), in ascending order.
    pub fn hard_colliding_uids(&self) -> impl Iterator<Item = EntityUid> + '_ {
        self.hard_colliding.iter().copied()
    }

    /// 表里有没有硬碰撞实体。没有时实体移动不用查别人的碰撞箱。
    ///
    /// Whether the table holds any hard collider. Without one, entity movement
    /// skips the collider query entirely.
    pub fn has_hard_colliders(&self) -> bool {
        !self.hard_colliding.is_empty()
    }

    /// 这两个子索引是不是和主表一致；调试构建和单测用它守住 O(1) 的取放路径。
    /// 直接核对已有集合的包含关系和总元素数，不在热路径上重新分配三张表。
    ///
    /// Whether the sub-indices match the main table. Checks membership and element
    /// counts in place without allocating fresh maps.
    fn sub_index_matches(&self) -> bool {
        if self.by_type.values().any(BTreeSet::is_empty)
            || self.by_chunk.values().any(BTreeSet::is_empty)
        {
            return false;
        }
        let mut live = 0usize;
        let mut hard = 0usize;
        if self.boxes.len() != self.slots.len() {
            return false;
        }
        for (row, entry) in self.slots.iter().enumerate() {
            if let Some(entry) = entry
                && (!self.boxes[row].matches(&entry.public)
                    || self.tagged.contains(row) == entry.tags().is_empty())
            {
                return false;
            }
        }
        for (&uid, &row) in &self.index {
            let Some(entry) = self.slots.get(row).and_then(Option::as_ref) else {
                continue;
            };
            live += 1;
            if !self
                .by_type
                .get(&entry.public.kind.type_index())
                .is_some_and(|uids| uids.contains(&uid))
            {
                return false;
            }
            if !self
                .by_chunk
                .get(&entry.public.chunk_position())
                .is_some_and(|uids| uids.contains(&uid))
            {
                return false;
            }
            if is_hard_colliding(&entry.public) {
                hard += 1;
                if !self.hard_colliding.contains(&uid) {
                    return false;
                }
            }
        }
        for (&uid, slot) in &self.taken {
            if self.index.get(&uid) != Some(&slot.row)
                || !self.slots.get(slot.row).is_some_and(Option::is_none)
                || !self
                    .by_type
                    .get(&slot.type_index)
                    .is_some_and(|ids| ids.contains(&uid))
                || !self
                    .by_chunk
                    .get(&slot.chunk)
                    .is_some_and(|ids| ids.contains(&uid))
            {
                return false;
            }
        }
        let indexed = live + self.taken.len();
        let type_total: usize = self.by_type.values().map(BTreeSet::len).sum();
        let chunk_total: usize = self.by_chunk.values().map(BTreeSet::len).sum();
        self.index.len() == indexed
            && type_total == indexed
            && chunk_total == indexed
            && self.hard_colliding.len() == hard
    }

    /// 只给改坏确认用：从按区块的子索引里漏掉一个实体。
    ///
    /// Break-it checks only: drop one entity from the chunk sub-index.
    #[doc(hidden)]
    pub fn forget_chunk_index_for_test(&mut self, uid: EntityUid) {
        for uids in self.by_chunk.values_mut() {
            uids.remove(&uid);
        }
    }

    /// 按区块的子索引里记一笔 / 去掉一笔。
    fn chunk_index_add(&mut self, uid: EntityUid, chunk: ChunkPos) {
        self.by_chunk.entry(chunk).or_default().insert(uid);
    }

    fn chunk_index_remove(&mut self, uid: EntityUid, chunk: ChunkPos) {
        if let Some(uids) = self.by_chunk.get_mut(&chunk) {
            uids.remove(&uid);
            if uids.is_empty() {
                self.by_chunk.remove(&chunk);
            }
        }
    }

    /// 位置落在这个区块里的实体，uid 升序，不包含碰撞箱跨过来的邻居。
    /// Residents in ascending id order, excluding neighbors overlapping the chunk.
    /// 借出中的行（tick 中被取出）仍记在区块索引里，这里跳过。
    /// Rows checked out for their tick stay in the chunk index and are skipped here.
    pub fn chunk_members(&self, chunk: ChunkPos) -> impl Iterator<Item = EntityUid> + '_ {
        self.by_chunk
            .get(&chunk)
            .into_iter()
            .flatten()
            .copied()
            .filter(|uid| !self.taken.contains_key(uid))
    }

    fn uids_in_chunk(&self, chunk: ChunkPos) -> Vec<EntityUid> {
        self.chunk_members(chunk).collect()
    }

    /// 空间索引里覆盖 `area` 的行号，按行号升序（行号来自 uid 升序的槽位分配，
    /// 但回收槽位后不一定等价于 uid 升序，调用方要按 uid 排序）。只取 `area` 的段盒子
    /// 里的段；盒子外的段里的实体碰撞盒和 `area` 不相交（实体登记在它碰撞盒盖到的每一段，
    /// 相交就一定有一段在盒子里），调用方按碰撞盒过滤之后结果不变。
    ///
    /// Rows in the sections covering `area`, ascending by row. Only sections
    /// inside the section box of `area` are read: an entity is registered in
    /// every section its box touches, so one that intersects `area` always has
    /// a section inside the box, and the callers' box filter gives the same
    /// result.
    pub fn grid_rows_in(&self, area: Aabb) -> Vec<usize> {
        let (first, last) = section_range(&area);
        let mut rows = Vec::new();
        self.for_each_grid_section_in(first, last, &mut |_, set| {
            rows.extend_from_slice(set);
        });
        rows.sort_unstable();
        rows.dedup();
        if !self.taken.is_empty() {
            rows.retain(|&row| self.slots[row].is_some());
        }
        rows
    }

    /// 空间索引里落在段盒子 `first..=last`（三个轴都是闭区间）里的段。
    /// 盒子体积不大于登记段数时直接按坐标查哈希表，极大查询盒则扫整表并按盒子过滤。
    ///
    /// Visits indexed sections inside the inclusive section box `first..=last`:
    /// direct hash lookups when box volume does not exceed the grid size, or a
    /// filtered grid scan for huge boxes.
    fn for_each_grid_section_in(
        &self,
        first: (i32, i32, i32),
        last: (i32, i32, i32),
        visit: &mut GridSectionVisit<'_>,
    ) {
        if first.0 > last.0 || first.1 > last.1 || first.2 > last.2 {
            return;
        }
        let dx = i64::from(last.0) - i64::from(first.0) + 1;
        let dy = i64::from(last.1) - i64::from(first.1) + 1;
        let dz = i64::from(last.2) - i64::from(first.2) + 1;
        let volume = dx.saturating_mul(dy).saturating_mul(dz);
        if volume > self.grid.len() as i64 {
            for (key, rows) in &self.grid {
                if in_section_box(*key, first, last) {
                    let slice = rows.as_slice();
                    note_grid_rows_read(slice.len());
                    visit(key, slice);
                }
            }
            return;
        }
        for x in first.0..=last.0 {
            for y in first.1..=last.1 {
                for z in first.2..=last.2 {
                    let key = (x, y, z);
                    if let Some(rows) = self.grid.get(&key) {
                        let slice = rows.as_slice();
                        note_grid_rows_read(slice.len());
                        visit(&key, slice);
                    }
                }
            }
        }
    }

    /// 没有候选路径时，方块更新也无需比较碰撞形状。
    /// Skip collider comparisons when no path is eligible.
    pub fn has_navigators(&self) -> bool {
        self.navigating.count != 0
    }

    fn record_bits(&mut self, row: usize, entry: &EntityRow) {
        self.navigating.set(row, is_navigating(entry));
        self.tagged.set(row, !entry.tags().is_empty());
    }

    /// 实体算完自己的一刻写回。它的一刻不改标签，标签那一位不用看。
    /// An entity returns from its own tick, which never changes tags: that bit stays as it is.
    fn record_tick(&mut self, row: usize, entry: &EntityRow) {
        self.navigating.set(row, is_navigating(entry));
        debug_assert_eq!(
            self.tagged.contains(row),
            !entry.tags().is_empty(),
            "实体自己的一刻不改标签"
        );
    }

    fn clear_bits(&mut self, row: usize) {
        self.navigating.remove(row);
        self.tagged.remove(row);
    }

    /// 至少有一个标签的实体有几个。 / How many entities have at least one tag.
    pub fn tagged_count(&self) -> usize {
        self.tagged.count
    }

    /// 至少有一个标签的实体，可以限定类型，按 uid 升序。`visit` 返回假就停。
    ///
    /// Entities with at least one tag, optionally of one type, in ascending uid order. Stops
    /// when `visit` returns false.
    pub fn for_each_tagged(
        &self,
        entity_type: Option<i32>,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        with_query_scratch(|scratch| {
            let mut next = 0;
            while let Some(row) = self.tagged.next(next) {
                let recorded = &self.boxes[row];
                if entity_type.is_none_or(|ty| recorded.entity_type == ty) {
                    scratch.found.push((recorded.uid, row));
                }
                next = row + 1;
            }
            scratch.found.sort_unstable();
            for &(_, row) in &scratch.found {
                if let Some(entry) = self.row_at(row)
                    && !visit(&entry.public)
                {
                    return;
                }
            }
        });
    }

    /// 只借出需要重算的行。导航不改变位置或类型，保留所有空间索引。
    /// Lend only an affected row. Navigation changes neither position nor type, so keep all spatial indices.
    pub(crate) fn take_next_navigator(
        &mut self,
        from: usize,
        changed: BlockPos,
    ) -> Option<(usize, EntityRow)> {
        let mut next = from;
        while let Some(index) = self.navigating.next(next) {
            if let Some(row) = self.row_at(index)
                && let KindState::Mob(mob) = &row.state.kind
                && mob
                    .navigation
                    .should_recompute_path(row.public.position, changed)
            {
                return Some((index, self.slots[index].take()?));
            }
            next = index + 1;
        }
        None
    }

    /// 归还仅更新了导航的行。
    /// Return a row with only its navigation updated.
    pub(crate) fn restore_navigator(&mut self, index: usize, row: EntityRow) {
        debug_assert!(self.slots[index].is_none() && self.boxes[index].matches(&row.public));
        self.navigating.set(index, is_navigating(&row));
        self.slots[index] = Some(row);
    }

    /// 只读一行。给并行算阶段的引用快照用：这里不克隆，也不搬走行。
    pub fn row_at(&self, row: usize) -> Option<&EntityRow> {
        self.slots.get(row)?.as_ref()
    }

    /// 把这一行的私有状态移出来，算阶段独占它；别的实体只读 `public`。
    pub fn take_state(&mut self, row: usize) -> Option<EntityState> {
        Some(std::mem::take(
            &mut self.slots.get_mut(row)?.as_mut()?.state,
        ))
    }

    /// 算阶段开始时按 uid 升序列出 (uid, 行号)，同时把各行的私有状态移出来。
    pub fn take_states_for_tick(&mut self) -> (Vec<EntityUid>, Vec<usize>, Vec<EntityState>) {
        let (uids, rows) = self.tick_rows();
        let states = rows
            .iter()
            .map(|&row| self.take_state(row).expect("indexed row is live"))
            .collect();
        (uids, rows, states)
    }

    /// 按实体所在段遍历相交的碰撞盒，每个实体访问一次。
    /// Visit each intersecting entity once, in home section order.
    pub fn for_each_in_section_order(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.for_each_row_by_home_section(area, None, &mut |row| visit(&row.public));
    }

    /// 官方 `Level.getEntities(EntityTypeTest, AABB, ...)`（`getEntitiesOfClass` 也走它）
    /// 的结果和顺序：碰撞箱和 `area` 相交、类型在 `types` 里（`None` 不限），而且**所在段**
    /// （`blockPosition()` 那一段）落在官方扫的段范围里的实体，每个只访问一次，整行借给
    /// `visit`，不克隆。
    ///
    /// 官方 `EntitySectionStorage.forEachAccessibleNonEmptySection` 每个实体只登记在所在段：
    /// 段范围是 `area` 的 x / z 各外扩 2 格、y 往下 4 格往上 0 格（碰撞箱伸出这个范围的
    /// 特大实体会漏掉，官方也漏）；外层段 x 升序，同一个 x 里按 `SectionPos.asLong` 升序
    /// （负的 z / y 排在正的后面），合起来就是有符号打包键升序。段内是实体进段的先后，
    /// 这里用 uid 升序近似。候选从空间索引里取
    /// （实体登记在碰撞箱盖到的每一段，相交的一定在 `area` 的段盒子里），只读过了碰撞箱
    /// 筛选的那几行。
    ///
    /// The result and order of vanilla `Level.getEntities(EntityTypeTest, AABB, ...)`
    /// (which `getEntitiesOfClass` uses): entities whose box meets `area`, whose type is
    /// in `types` (any when `None`) and whose **home section** (the one holding
    /// `blockPosition()`) lies in the section range vanilla scans, each visited once
    /// with the whole row borrowed, nothing cloned.
    ///
    /// Vanilla `EntitySectionStorage.forEachAccessibleNonEmptySection` keeps each entity
    /// in its home section only. The range widens `area` by 2 blocks on x / z, 4 blocks
    /// down and 0 up (an oversized entity whose box reaches in from further away is
    /// missed, as in vanilla); sections go by x ascending, then by `SectionPos.asLong`
    /// within one x (negative z / y after positive), which together is ascending signed
    /// packed key. Within a section vanilla keeps the order entities entered it; here
    /// ascending uid approximates insertion order. Candidates
    /// come from the spatial index (an entity is registered in every section its box
    /// touches, so one meeting `area` is in the section box of `area`), and only rows
    /// that pass the box filter are read.
    pub fn for_each_row_by_home_section(
        &self,
        area: Aabb,
        types: Option<&[i32]>,
        visit: &mut dyn FnMut(&EntityRow),
    ) {
        let (first, last) = section_range(&area);
        if first.0 > last.0 || first.1 > last.1 || first.2 > last.2 {
            return;
        }
        // `SectionPos.posToSectionCoord(double)` = `Mth.floor(value) >> 4`。
        let coord = |value: f64| mc_bamboo_core::mth::floor(value) >> 4;
        let low = (
            coord(area.min_x - 2.0),
            coord(area.min_y - 4.0),
            coord(area.min_z - 2.0),
        );
        let high = (
            coord(area.max_x + 2.0),
            coord(area.max_y + 0.0),
            coord(area.max_z + 2.0),
        );
        with_query_scratch(|scratch| {
            self.for_each_grid_section_in(first, last, &mut |&key, slice| {
                for &row in slice {
                    let recorded = &self.boxes[row];
                    if !recorded.passes(area, types) || !self.first_hit(recorded, first, key) {
                        continue;
                    }
                    let Some(entry) = self.slots.get(row).and_then(Option::as_ref) else {
                        continue;
                    };
                    let block = entry.public.block_position();
                    let home = (block.x >> 4, block.y >> 4, block.z >> 4);
                    if in_section_box(home, low, high) {
                        scratch.homed.push((section_key(home), recorded.uid, row));
                    }
                }
            });
            scratch.homed.sort_unstable();
            for &(_, _, row) in &scratch.homed {
                if let Some(entry) = self.slots.get(row).and_then(Option::as_ref) {
                    visit(entry);
                }
            }
        });
    }

    fn collect_matches(
        &self,
        first: (i32, i32, i32),
        last: (i32, i32, i32),
        area: Aabb,
        types: Option<&[i32]>,
        found: &mut Vec<(EntityUid, usize)>,
    ) {
        // 只按记着的碰撞箱、uid 和类型筛，不碰那一大行；行在不在（tick 中被拿出去的
        // 不算）到访问时再看，不在的跳过、不算数，访问序列和先筛掉它完全相同。
        // Filter on the recorded box, uid and type alone without touching the large
        // row; whether the row is present (a row taken out for its tick is not) is
        // checked when visiting, where an absent row is skipped and not counted,
        // leaving the visit sequence exactly as if it had been filtered out here.
        let mut consider = |row: usize, key| {
            let recorded = &self.boxes[row];
            if recorded.passes(area, types) && self.first_hit(recorded, first, key) {
                found.push((recorded.uid, row));
            }
        };
        if first == last {
            if let Some(rows) = self.grid.get(&first) {
                let slice = rows.candidates(types);
                note_grid_rows_read(slice.len());
                for &row in slice {
                    consider(row, first);
                }
            }
        } else {
            self.for_each_grid_section_in(first, last, &mut |&key, slice| {
                for &row in slice {
                    consider(row, key);
                }
            });
        }
    }

    /// 空间索引：和 `area` 相交的实体公开数据，按 uid 升序。
    pub fn for_each_in(&self, area: Aabb, visit: &mut dyn FnMut(&EntityPublic)) {
        self.for_each_in_limited(area, usize::MAX, &mut |public| {
            visit(public);
            true
        });
    }

    /// 同 [`Self::for_each_in`]，但 `visit` 返回 `true` 才算一个「够数的」结果：
    /// 收集到 `limit` 个就停止枚举。挤压上限下推到这里，塔场景不必把几百个
    /// 候选全排一遍；不合适的实体（掉落物、不可推挤的生物）不占额度。
    ///
    /// Like [`Self::for_each_in`], but only `true` returns count towards
    /// `limit`; enumeration stops at `limit`. A non-matching entity does not
    /// consume the push budget.
    pub fn for_each_in_limited(
        &self,
        area: Aabb,
        limit: usize,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        self.visit_matching_in(area, limit, None, visit);
    }

    /// 单段直接查表，跨段只暂存首次命中的行，复用线程缓冲。按 uid 升序访问。
    ///
    /// Look up a single section directly. For larger queries, collect each hit once
    /// in thread-local scratch and visit in ascending uid order.
    fn visit_matching_in(
        &self,
        area: Aabb,
        limit: usize,
        types: Option<&[i32]>,
        visit: &mut dyn FnMut(&EntityPublic) -> bool,
    ) {
        let (first, last) = section_range(&area);
        if first.0 > last.0 || first.1 > last.1 || first.2 > last.2 {
            return;
        }
        with_query_scratch(|scratch| {
            self.collect_matches(first, last, area, types, &mut scratch.found);
            visit_in_uid_order(&mut scratch.found, limit, |row| {
                self.slots
                    .get(row)
                    .and_then(Option::as_ref)
                    .is_some_and(|entry| visit(&entry.public))
            });
        });
    }

    /// 把 `take_states_for_tick` 借出去的私有状态原样还回去，公开数据不动。
    /// 测试里临时造一份只读快照时用。
    #[cfg(test)]
    pub(crate) fn restore_states(&mut self, rows: &[usize], state: Vec<EntityState>) {
        debug_assert_eq!(rows.len(), state.len());
        for (&row, state) in rows.iter().zip(state) {
            if let Some(slot) = self.slots.get_mut(row).and_then(Option::as_mut) {
                slot.state = state;
            }
        }
    }

    /// 一批发布结束：debug 构建核对子索引。
    ///
    /// End of a publish batch: debug builds check the sub-indices.
    pub(crate) fn end_publish(&self) {
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
    }

    /// 把算阶段得到的一个完整实体发布回它的槽位，原地复用槽位里上一刻的
    /// `Box<MobPublic>`，只在区块 / 类型 / 空间段真的变化时更新索引。一批里每行
    /// 只发布一次，整批结束时调 [`Self::end_publish`]。
    ///
    /// 行号来自这一刻的 [`Self::take_states_for_tick`]：取的时候按 `index` 列出，
    /// 发布之前表的索引没动过，所以槽位里旧的那一行一定在、它的 uid 在 `index` 里
    /// 指的就是这一行（debug 构建核对），不用再查一遍 `index`。旧行原地读出要比较的
    /// 几项、取出可复用的生物公开缓冲，不整行搬出来；新行写进槽位时旧行就地析构。
    ///
    /// Publish one computed entity back into its slot, reusing the slot's previous
    /// `Box<MobPublic>` in place and updating indices only on change. Each row is
    /// published at most once per batch, followed by [`Self::end_publish`].
    ///
    /// Rows come from this tick's [`Self::take_states_for_tick`], listed from `index`
    /// with no index change since, so the old row is present and its uid maps to this
    /// row (checked in debug builds) without another `index` lookup. The old row is
    /// read and its mob buffer taken in place rather than moving the whole row out;
    /// it is dropped where it lies when the new row is written.
    pub(crate) fn publish_entity(
        &mut self,
        row: usize,
        mut entity: Entity,
        orders: &mut SectionOrders,
    ) {
        // 和 `put` 一样：算阶段换了身份时登记表跟着换；没换时只比一次。
        // As in `put`: a changed identity moves the registry claim; an unchanged one
        // costs one comparison.
        if let Some(entry) = self.slots[row].as_ref() {
            let old = match &entry.public.kind {
                KindPublic::Mob(mob) => Some(mob.as_ref()),
                _ => None,
            };
            self.follow_identity_change(entry.public.uuid, old, &mut entity);
        }
        let watching = !self.watched_sections.is_empty();
        let recorded = self.boxes[row];
        let entry = self.slots[row]
            .as_mut()
            .expect("发布的行取自这一刻的 tick 名单，槽位里有旧行");
        let uid = entry.public.uid;
        debug_assert_eq!(self.index.get(&uid), Some(&row), "发布的行要在 index 里");
        debug_assert!(
            recorded.matches(&entry.public),
            "第 {row} 行记着的碰撞箱、uid 或类型和现在的不一样"
        );
        let old_chunk = entry.public.chunk_position();
        let old_y = entry.public.position.y.floor() as i32 >> 4;
        let old_type = entry.public.kind.type_index();
        let old_hard = is_hard_colliding(&entry.public);
        let old_sections = indexed_range(&recorded.bounds);
        let old_watch = watching.then(|| Self::watch_facts(&entry.public));
        // 只把可复用的生物缓冲换出来；占位的值随旧行一起析构，谁也读不到。
        // Swap out only the reusable mob buffer; the placeholder is dropped with the
        // old row and never read.
        let prev_mob = if matches!(entry.public.kind, KindPublic::Mob(_)) {
            match std::mem::replace(&mut entry.public.kind, KindPublic::Tnt { fuse: 0 }) {
                KindPublic::Mob(mob) => Some(mob),
                _ => None,
            }
        } else {
            None
        };
        let new = entity.split_reusing(prev_mob);
        if refreshed_job_holder_changed(&new.public) {
            self.renew_job_site_stamp();
        }
        let new_chunk = new.public.chunk_position();
        if old_chunk != new_chunk {
            self.chunk_index_remove(uid, old_chunk);
            self.chunk_index_add(uid, new_chunk);
        }
        let new_type = new.public.kind.type_index();
        let new_hard = is_hard_colliding(&new.public);
        if old_type != new_type || old_hard != new_hard {
            self.type_index_remove(uid, old_type);
            self.hard_colliding.remove(&uid);
            self.index_sub(uid, &new.public);
        }
        if watching {
            let now = Self::watch_facts(&new.public);
            if old_watch.as_ref() != Some(&now) {
                self.note_entity_change(now.0);
            }
        }
        let order = if old_chunk != new_chunk || old_y != new.public.position.y.floor() as i32 >> 4
        {
            orders.take()
        } else {
            self.boxes[row].section_order
        };
        self.update_grid(row, &new.public, Some(old_sections), order);
        self.record_tick(row, &new);
        self.slots[row] = Some(new);
    }

    /// 并行落地分桶的轻量写回：直接改一行里的速度与同步标记，不动空间或区块索引。
    ///
    /// Lightweight write-back for bucketed parallel commit: updates velocity and
    /// sync flags directly on a slot without touching spatial or chunk indices.
    pub(crate) fn apply_target_delta(
        &mut self,
        row: usize,
        delta: Vec3,
        needs_sync: bool,
        hurt_marked: bool,
    ) {
        let Some(entry) = self.slots.get_mut(row).and_then(Option::as_mut) else {
            return;
        };
        entry.public.delta = delta;
        if needs_sync {
            if let KindPublic::Mob(mob) = &mut entry.public.kind {
                mob.needs_sync = true;
            }
            if let KindState::Mob(mob) = &mut entry.state.kind {
                mob.needs_sync = true;
            }
        }
        if hurt_marked && let KindState::Mob(mob) = &mut entry.state.kind {
            mob.hurt_marked = true;
        }
    }

    /// 爆炸推一下点燃的 TNT 或下落的方块：只改速度和两个外来同步计数，这两种实体的公开数据、
    /// 碰撞箱和各张索引都不看它们，所以不用把整行取出来再放回去。别的种类返回 `false`，
    /// 什么都不做。
    ///
    /// A blast pushing primed TNT or a falling block: only the velocity and the
    /// two outside sync counters change, and for these kinds no public data, box
    /// or index depends on them, so the row stays in place. Returns `false` and
    /// does nothing for any other kind.
    pub(crate) fn push_in_place(
        &mut self,
        uid: EntityUid,
        push: Option<Vec3>,
        hurt_sync: bool,
    ) -> bool {
        let Some(entry) = self
            .index
            .get(&uid)
            .and_then(|&row| self.slots[row].as_mut())
        else {
            return false;
        };
        let public = &mut entry.public;
        if public.removed
            || !matches!(
                public.kind,
                KindPublic::Tnt { .. } | KindPublic::FallingBlock { .. }
            )
        {
            return false;
        }
        let sync = &mut public.outside_sync;
        if hurt_sync {
            sync.hurt = sync.hurt.wrapping_add(1);
        }
        if let Some(push) = push {
            public.delta = public.delta.add(push);
            sync.pushed = sync.pushed.wrapping_add(1);
        }
        true
    }

    /// 发布算阶段得到的公开和私有数据：只动位置变了的行，不重建整张表。
    ///
    /// `rows` 是算阶段那一份 uid 升序名单对应的行号；`commands` 之外的移除由调用方用
    /// `remove` 处理，因为算阶段就 `discard` 的实体不该留在表里。
    pub fn publish_rows(
        &mut self,
        rows: &[usize],
        public: Vec<EntityPublic>,
        state: Vec<EntityState>,
    ) {
        debug_assert_eq!(rows.len(), public.len());
        debug_assert_eq!(rows.len(), state.len());
        let mut orders = SectionOrders::new(rows.len());
        for ((row, public), state) in rows.iter().copied().zip(public).zip(state) {
            if let Some(old) = self.slots[row].as_ref()
                && Claim::row(&old.public) != Claim::row(&public)
            {
                self.ids
                    .identities(self.dimension)
                    .update(&public.uuid, Claim::row(&public));
            }
            self.replace_row(row, EntityRow { public, state }, &mut orders);
        }
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
    }

    /// `addFreshEntity`：分配 ID 放进世界。tick 期间生成的实体下一 tick 才动。
    pub fn spawn(&mut self, entity: Entity) -> EntityUid {
        let entity = self.prepare(entity);
        self.add(entity)
    }

    /// 官方实体构造函数里的那一半：分配 ID、从种子源取种子、取构造时的随机数（物品的
    /// 朝向和初速度、生物的 UUID 和朝向）。还不放进表；`/summon` 之类要在构造和
    /// `addFreshEntity` 之间读 NBT、`finalizeSpawn`，或者放不进去（UUID 重复）。
    ///
    /// The constructor half: allocate the id, draw the seed and the constructor
    /// draws. The entity is not in the table yet; `/summon` loads NBT and runs
    /// `finalizeSpawn` in between, and may fail to add it.
    pub fn prepare(&mut self, mut entity: Entity) -> Entity {
        entity.id = self.ids.allocate_many(network_ids(
            matches!(&entity.kind, super::EntityKind::Mob(mob) if mob.mob_type == super::mob::MobType::EnderDragon),
        ));
        entity.random = JavaRandom::new(self.next_entity_seed());
        let drawn = super::mob::insecure_uuid(&mut entity.random);
        entity.set_uuid(if entity.uuid_assigned {
            entity.uuid
        } else {
            drawn
        });
        // 物品的朝向和初速度用刚设好的实体随机源，不能用 `level.random`。
        entity.finish_item_random();
        super::orb::finish_spawn(&mut entity, Vec3::default());
        entity.finish_mob_random();
        if let super::EntityKind::Mob(mob) = &mut entity.kind
            && mob.mob_type == super::mob::MobType::Wither
        {
            // `WitherBoss.<init>`：`bossEvent` 的 UUID 用
            // `Mth.createInsecureUUID(random)`，排在 Entity 构造取数之后。
            // `WitherBoss.<init>`: the `bossEvent` UUID comes from
            // `Mth.createInsecureUUID(random)`, after the Entity draws.
            mob.wither.boss_uuid = super::mob::insecure_uuid(&mut entity.random);
        }
        super::end_crystal::finish_spawn(&mut entity);
        if matches!(entity.kind, super::EntityKind::LightningBolt(_)) {
            super::lightning::finish_spawn(&mut entity);
        }
        entity
    }

    /// `addFreshEntity` 的另一半：把 [`Self::prepare`] 过的实体放进表。
    ///
    /// The other half of `addFreshEntity`: put a prepared entity in the table.
    pub fn add(&mut self, entity: Entity) -> EntityUid {
        self.add_with_reason(entity, super::hooks::SpawnReason::Other)
    }

    /// 将已准备的行加入世界；回调拒绝时返回 -1。 / Admit a prepared row, returning -1 for an owner veto.
    pub fn add_with_reason(
        &mut self,
        entity: Entity,
        reason: super::hooks::SpawnReason,
    ) -> EntityUid {
        use super::hooks::{EntityEvent, SPAWN, SpawnReason, Subject};
        if self.hooks.mask & super::hooks::BREED != 0 && !entity.removed {
            let parents = match reason {
                SpawnReason::Breeding | SpawnReason::HatchedEgg => Some(None),
                SpawnReason::Offspring(parent, partner) => Some(Some((parent, partner))),
                _ => None,
            };
            if let Some(parents) = parents
                && self.hooks.notify(
                    Subject::of(&entity, entity.kind.entity_type()),
                    EntityEvent::Breed(parents),
                )
            {
                return -1;
            }
        }
        if self.hooks.mask & SPAWN != 0 && !entity.removed && !entity.uuid_reserved {
            let kind = entity.kind.entity_type();
            let reason = match (&entity.kind, reason) {
                (EntityKind::Item(_) | EntityKind::ExperienceOrb(_), SpawnReason::Other) => {
                    SpawnReason::Drop
                }
                (
                    EntityKind::Arrow(_)
                    | EntityKind::Egg(_)
                    | EntityKind::FireworkRocket(_)
                    | EntityKind::SmallFireball(_)
                    | EntityKind::LargeFireball(_)
                    | EntityKind::ShulkerBullet(_)
                    | EntityKind::WindCharge(_)
                    | EntityKind::FishingHook(_)
                    | EntityKind::DragonFireball(_)
                    | EntityKind::WitherSkull(_)
                    | EntityKind::LlamaSpit(_)
                    | EntityKind::SplashPotion(_),
                    SpawnReason::Other,
                ) => SpawnReason::Projectile,
                _ => reason,
            };
            if self
                .hooks
                .notify(Subject::of(&entity, kind), EntityEvent::Spawn(reason))
            {
                return -1;
            }
        }
        let uid = entity.id;
        if !entity.removed && (entity.uuid_reserved || self.claim_entity(&entity)) {
            self.queue_spawn(entity.split(), next_section_order());
        }
        uid
    }

    fn queue_spawn(&mut self, row: EntityRow, order: u64) {
        let uid = row.public.uid;
        // 正常生成顺序即编号顺序，同步阶段可直接接走整段快照。
        // Ordinary spawns arrive in ID order so tracking can take the entire buffer.
        let snapshot = row.public.clone();
        if self
            .spawn_snapshots
            .last()
            .is_none_or(|last| last.uid < uid)
        {
            self.spawn_snapshots.push(snapshot);
        } else {
            match self
                .spawn_snapshots
                .binary_search_by_key(&uid, |entry| entry.uid)
            {
                Ok(index) => self.spawn_snapshots[index] = snapshot,
                Err(index) => self.spawn_snapshots.insert(index, snapshot),
            }
        }
        self.insert_row(row, order);
    }

    /// 本岛已发布、可见的非玩家实体。本刻已取出的行仍占用身份。
    /// A published visible non-player entity on this island. Taken rows retain their claims.
    pub fn uid_by_uuid(&self, uuid: &[u8; 16]) -> Option<EntityUid> {
        let uid = self.registered_uid(uuid)?;
        self.public_at(uid).filter(|e| !e.removed).map(|e| e.uid)
    }

    /// 此维度占用身份的编号，包含玩家、本刻取出的和移交中的实体。调用方须检查本岛可见性。
    /// Dimension claim, including players, taken entities and live transfers. Check local visibility before use.
    pub fn registered_uid(&self, uuid: &[u8; 16]) -> Option<EntityUid> {
        self.ids.registered_uid(self.dimension, uuid)
    }

    /// Only consult shared identity claims. Never follow a remote row or load its chunk.
    pub fn registered_elsewhere(&self, uuid: &[u8; 16]) -> bool {
        DimId::ALL
            .into_iter()
            .any(|dim| dim != self.dimension && self.ids.registered_uid(dim, uuid).is_some())
            || self.ids.entity_in_handoff(uuid)
    }

    /// 为加入此维度的实体登记 UUID。
    /// Claim a UUID for an entity entering this dimension.
    pub fn claim_uuid(&self, uuid: [u8; 16], uid: EntityUid) -> bool {
        self.ids
            .identities(self.dimension)
            .claim(uuid, Claim::plain(uid))
    }

    pub(in crate::entity) fn claim_entity(&self, entity: &Entity) -> bool {
        self.ids
            .identities(self.dimension)
            .claim(entity.uuid, Claim::entity(entity))
    }

    fn claim_row(&self, row: &EntityPublic) -> bool {
        self.ids
            .identities(self.dimension)
            .claim(row.uuid, Claim::row(row))
    }

    /// 只在玩家上线、换模式、死亡和重生时更新跨岛可攻击性。
    /// Refresh remote player eligibility at admission, game mode changes, death and respawn.
    pub fn update_player_target(&self, uuid: &[u8; 16], uid: EntityUid, attackable: bool) {
        self.ids
            .identities(self.dimension)
            .player(uuid, uid, attackable);
    }

    /// 生成时在本维度优先解析 UUID。首次命中的不是活物时也停止查找。
    /// Resolve a fresh spawn's reference locally first. A non-living match also ends the search.
    pub(crate) fn spawn_anger_target(
        &self,
        uuid: &[u8; 16],
    ) -> Option<super::mob::neutral::LoadedTarget> {
        std::iter::once(self.dimension.index())
            .chain((0..DimId::COUNT).filter(|&index| index != self.dimension.index()))
            .find_map(|index| self.ids.dimensions[index].get()?.lookup(uuid))
            .and_then(Claim::living)
    }

    /// 实体离开维度时释放自己的 UUID。
    /// Release the matching claim when an entity leaves the dimension.
    pub fn release_uuid(&self, uuid: [u8; 16], uid: EntityUid) {
        self.ids.identities(self.dimension).release(uuid, uid);
    }

    pub(in crate::entity) fn claim_tree(&self, members: Vec<([u8; 16], Option<Claim>)>) -> bool {
        self.ids.identities(self.dimension).claim_tree(members)
    }

    /// 空岛换维度后使用目标维度的登记表。
    /// Select the target dimension's registry when relabelling an empty island.
    pub fn set_dimension(&mut self, dimension: DimId) {
        self.dimension = dimension;
    }

    /// 读档仇恨引用按 UUID 找实体的唯一入口：走维度登记表，可见范围同
    /// [`Self::uid_by_uuid`]（本岛已发布、未移除），只认活物。玩家由调用方另查。
    ///
    /// The single UUID lookup for persistent anger references: through the dimension
    /// registry with the visibility of [`Self::uid_by_uuid`] (published here, not removed),
    /// living entities only. Callers look players up themselves.
    pub fn loaded_anger_target(
        &self,
        uuid: &[u8; 16],
    ) -> Option<super::mob::neutral::LoadedTarget> {
        let uid = self.uid_by_uuid(uuid)?;
        self.public_at(uid)
            .and_then(super::mob::neutral::LoadedTarget::mob)
    }

    /// 包含本刻取出的行的 UUID 占用检查。
    /// Test for an occupied UUID, including rows taken out this tick.
    pub fn has_mob_uuid(&self, uuid: &[u8; 16]) -> bool {
        self.ids.registered_uid(self.dimension, uuid).is_some()
    }

    fn finish_read_anger(row: &mut EntityRow) {
        if matches!(&row.state.kind, KindState::Mob(mob) if mob.anger_read.is_some()) {
            let mut entity = row.clone().into_entity();
            entity.with_mob(super::mob::neutral::finish_read);
            *row = entity.split();
        }
    }

    /// 从 [`EntityRow`] 直接生成，给命令落地时串行分配 ID 用。
    pub fn spawn_row(&mut self, mut row: EntityRow) -> EntityUid {
        let uid = self
            .ids
            .allocate_many(network_ids(row.public.is_ender_dragon()));
        row.public.uid = uid;
        let mut row = self.seed_loaded_row(row);
        Self::finish_read_anger(&mut row);
        row.public.removed = false;
        if self.claim_row(&row.public) {
            self.queue_spawn(row, next_section_order());
        }
        uid
    }

    /// 回读后恢复实体的随机源，缺少 UUID 时沿用构造器抽到的值。
    /// Restore the entity random source after decoding and retain the constructor UUID when absent.
    pub fn seed_loaded_row(&mut self, mut row: EntityRow) -> EntityRow {
        row.state.random = JavaRandom::new(self.next_entity_seed());
        let drawn = super::mob::insecure_uuid(&mut row.state.random);
        if !row.state.uuid_assigned {
            row.public.uuid = drawn;
            row.state.uuid_assigned = true;
        }
        row
    }

    fn register_pearl(&mut self, row: &EntityRow) {
        if let KindState::Egg(egg) = &row.state.kind
            && egg.kind == super::thrown_egg::ThrowableKind::EnderPearl
            && let Some(owner) = egg.owner_uuid
        {
            self.pearl_events
                .push(super::thrown_egg::PearlEvent::Register {
                    uid: row.public.uid,
                    owner,
                    chunk: row.public.chunk_position(),
                });
        }
    }

    fn insert_row(&mut self, row: EntityRow, order: u64) {
        self.register_pearl(&row);
        if !self.watched_sections.is_empty() {
            self.note_entity_change(row.public.bounding_box());
        }
        self.insert_row_quietly(row, order);
    }

    /// 放进一行，不报告位置事件：岛的拆合只是换了张表，实体没有出现也没有动。
    fn insert_row_quietly(&mut self, row: EntityRow, order: u64) {
        let row_index = self.allocate_slot();
        self.index_sub(row.public.uid, &row.public);
        self.remember_row(row.public.uid, row_index);
        self.index.insert(row.public.uid, row_index);
        self.chunk_index_add(row.public.uid, row.public.chunk_position());
        self.update_grid(row_index, &row.public, None, order);
        self.record_bits(row_index, &row);
        if job_holder_changed(None, &row.public) {
            self.renew_job_site_stamp();
        }
        self.slots[row_index] = Some(row);
    }

    fn remember_row(&mut self, uid: EntityUid, row: usize) {
        let size = self.slots.len();
        if size < 32 {
            return;
        }
        if size > self.row_hints.len() {
            let buckets = size.next_power_of_two();
            self.row_hints.resize(buckets, u32::MAX);
            for (&id, &index) in &self.index {
                self.row_hints[id as usize & (buckets - 1)] = index as u32;
            }
        }
        let mask = self.row_hints.len() - 1;
        let key = uid as usize & mask;
        let hint = self.row_hints[key] as usize;
        // 不让短命的掉落物挤走仍命中的常驻实体。
        // Keep a live resident when short-lived drops collide with it.
        if self
            .row_at(hint)
            .is_none_or(|r| r.public.uid as usize & mask != key)
        {
            self.row_hints[key] = row as u32;
        }
    }

    fn allocate_slot(&mut self) -> usize {
        if let Some(free) = self.free.pop() {
            return free;
        }
        self.slots.push(None);
        self.boxes.push(RowBox::EMPTY);
        self.slots.len() - 1
    }

    /// 活行记着的碰撞箱。调试构建里核对它和现算的一样。
    ///
    /// The recorded box of a live row; debug builds check it against a fresh one.
    #[inline]
    fn cached_box(&self, row: usize, public: &EntityPublic) -> Aabb {
        let recorded = self.boxes[row];
        debug_assert!(
            recorded.matches(public),
            "第 {row} 行记着的碰撞箱、uid 或类型和现在的不一样"
        );
        recorded.bounds
    }

    /// 当前所在段的入段序号。 / Entry order within the current section.
    pub fn section_order(&self, uid: EntityUid) -> u64 {
        self.index
            .get(&uid)
            .map_or(0, |&row| self.boxes[row].section_order)
    }

    /// 范围查询用：这一行记着的碰撞箱、uid 和类型。只对活行有意义，调用方访问时再核对槽位。
    ///
    /// For range queries: the recorded box, uid and type of this row. Only meaningful
    /// for live rows; callers check the slot when visiting.
    #[inline]
    pub(crate) fn row_box(&self, row: usize) -> &RowBox {
        &self.boxes[row]
    }

    /// 跨段查询里 `here` 是不是这一行头一个被看到的段。没登记过大得离谱的实体时不用管它们。
    /// Whether `here` is the first section of a query to show this row. Huge entities only count
    /// once one was indexed.
    #[inline]
    pub(crate) fn first_hit(
        &self,
        recorded: &RowBox,
        first: (i32, i32, i32),
        here: (i32, i32, i32),
    ) -> bool {
        recorded.first_overlap(first, here)
            || (self.oversized && recorded.first_indexed(first, here))
    }

    /// 先记下行的碰撞箱、类型和入段序号，再登记空间索引：段里的类型位读的是这一项。
    /// Record the row's box, type and entry order before indexing: section type bits read it.
    fn update_grid(
        &mut self,
        row: usize,
        public: &EntityPublic,
        previous: Option<SectionRange>,
        order: u64,
    ) {
        let bounds = public.bounding_box();
        let sections = indexed_range(&bounds);
        let old_type = self.boxes[row].entity_type;
        self.boxes[row] = RowBox::of(public, bounds, order);
        if previous != Some(sections) {
            self.oversized |= sections != section_range(&bounds);
            if let Some(old) = previous {
                self.grid_remove_range(row, old);
            }
            self.grid_insert_range(row, sections);
        } else if old_type != self.boxes[row].entity_type {
            // 同段转化也要补新类型的位。 / Record the new type even for a conversion in place.
            self.grid_insert_range(row, sections);
        }
    }

    fn grid_insert_range(&mut self, row: usize, (first, last): SectionRange) {
        for x in first.0..=last.0 {
            for y in first.1..=last.1 {
                for z in first.2..=last.2 {
                    self.grid
                        .entry((x, y, z))
                        .or_default()
                        .insert(row, &self.boxes);
                }
            }
        }
    }

    fn grid_remove(&mut self, row: usize, public: &EntityPublic) {
        self.grid_remove_range(row, indexed_range(&self.cached_box(row, public)));
    }

    fn grid_remove_range(&mut self, row: usize, (first, last): SectionRange) {
        for x in first.0..=last.0 {
            for y in first.1..=last.1 {
                for z in first.2..=last.2 {
                    let key = (x, y, z);
                    if let Some(rows) = self.grid.get_mut(&key) {
                        rows.remove(row);
                        if rows.is_empty() {
                            self.grid.remove(&key);
                        }
                    }
                }
            }
        }
    }

    /// 从 tick 列表里拿掉。正在 tick 的实体只标记 `discard`，由 tick 循环丢掉。
    /// `Entity.setRemoved` 还会把仍在表里的实体乘客摘下来（这里只清载具名单，
    /// 乘客自己的 `vehicle` 由驱动的 `rideTick` 在下一刻清）。
    ///
    /// Removes an entity from the tick list. Vanilla `setRemoved` also drops its
    /// entity passengers; clear the vehicle's list here, and the driver clears
    /// each passenger's `vehicle` link on its next `rideTick`.
    fn clear_passenger_vehicle(&mut self, passenger: EntityUid, vehicle: EntityUid) {
        let Some(row) = self.index.get(&passenger).copied() else {
            return;
        };
        if let Some(entry) = self
            .slots
            .get_mut(row)
            .and_then(Option::as_mut)
            .filter(|entry| entry.public.vehicle == Some(vehicle))
        {
            entry.public.vehicle = None;
            entry.public.boarding_cooldown = 60;
        }
    }

    #[cold]
    fn departing_rides(
        &self,
        subject: super::hooks::Subject,
        vehicle: Option<EntityUid>,
        passengers: &super::riding::Passengers,
    ) {
        use super::hooks::{EntityEvent, RideReason};
        let uid = subject.uid;
        if let Some(v) = vehicle {
            self.hooks.notify(
                subject,
                EntityEvent::Ride(uid, v, false, RideReason::PassengerRemoved),
            );
        }
        for &r in passengers.iter() {
            if r >= FIRST_ENTITY_ID && self.public_at(r).is_some_and(|p| p.vehicle == Some(uid)) {
                self.hooks.notify(
                    subject,
                    EntityEvent::Ride(r, uid, false, RideReason::VehicleRemoved),
                );
            }
        }
    }

    /// 保留转化当时的一组子代。 / Record the group of offspring from one conversion.
    pub(crate) fn record_team_conversion(&mut self, source: [u8; 16], targets: Vec<[u8; 16]>) {
        if self.track_score_removals {
            self.team_conversions.push(TeamConversion {
                source,
                targets,
                keep_source: false,
            });
        }
    }

    /// 附魔 `summon_entity` 的 `join_team`：`target` 加进 `source` 所在的队伍，`source` 留在队里。
    ///
    /// Enchantment `summon_entity`'s `join_team`: `target` joins the team of `source`, which stays.
    pub(crate) fn record_team_join(&mut self, source: [u8; 16], target: [u8; 16]) {
        if self.track_score_removals {
            self.team_conversions.push(TeamConversion {
                source,
                targets: vec![target],
                keep_source: true,
            });
        }
    }

    /// 取走本刻待移交的队伍成员。 / Drain pending team transfers in conversion order.
    pub fn take_team_conversions(&mut self) -> Vec<TeamConversion> {
        std::mem::take(&mut self.team_conversions)
    }

    /// 计分板有目标或队伍成员时记录销毁。 / Track destruction while the scoreboard has holders or objectives.
    pub fn track_score_removals(&mut self, enabled: bool) {
        self.track_score_removals = enabled;
    }

    /// 取出待清分和退队的持有者。 / Take destroyed score holders awaiting cleanup.
    pub fn take_destroyed_holders(&mut self) -> Vec<[u8; 16]> {
        std::mem::take(&mut self.destroyed_holders)
    }

    /// 实体被丢弃或杀死，通知计分板。 / Discard or kill an entity and notify the scoreboard.
    pub fn remove(&mut self, uid: EntityUid) {
        self.remove_with_reason(uid, super::hooks::RemoveReason::Other)
    }
    /// 永久移除，卸载和移交另走原路径。 / Destroy a row with its cause.
    pub fn remove_with_reason(&mut self, uid: EntityUid, reason: super::hooks::RemoveReason) {
        if self.hooks.mask & super::hooks::REMOVE != 0
            && let Some(e) = self.public_at(uid)
        {
            self.hooks.notify(
                super::hooks::Subject::published(e),
                super::hooks::EntityEvent::Remove(reason),
            );
        }
        self.remove_without_notification(uid);
    }

    pub(crate) fn remove_without_notification(&mut self, uid: EntityUid) {
        if self.track_score_removals
            && let Some(public) = self.public_at(uid)
        {
            self.destroyed_holders.push(public.uuid);
        }
        self.leave(uid, true);
    }

    /// 卸载保留计分板和队伍。 / Unloading preserves scores and team membership.
    pub fn unload(&mut self, uid: EntityUid) {
        self.leave(uid, false);
    }

    /// 一行离表：`destroyed` 是杀死或丢弃（`LivingEntity.remove` 先清掉效果），否则是卸载。
    ///
    /// A row leaves the table: `destroyed` for killing or discarding (`LivingEntity.remove`
    /// clears the effects first), unloading otherwise.
    fn leave(&mut self, uid: EntityUid, destroyed: bool) {
        if self.hooks.mask & super::hooks::RIDE != 0
            && let Some(row) = self.public_at(uid)
        {
            self.departing_rides(
                super::hooks::Subject::published(row),
                row.vehicle,
                &row.passengers,
            );
        }
        self.persistent_data.remove(&uid);
        if self.taken.contains_key(&uid) {
            return;
        }
        let Some(row) = self.index.remove(&uid) else {
            return;
        };
        self.unindex_sub(uid, row);
        // 就地读出要用的几个字段、就地析构：整行有五百多字节，大量掉落物和经验球
        // 被移除时，把行搬出来再层层返回比登记表本身贵得多。
        // Read the few needed fields and drop the row where it lies: a row is over five
        // hundred bytes, and moving it out through several returns costs far more than
        // the registry itself when items and orbs are removed in bulk.
        let bounds = self.boxes[row].bounds;
        let Some(entry) = self.slots[row].as_mut() else {
            return;
        };
        debug_assert!(
            same_box(&bounds, &entry.public.bounding_box()),
            "第 {row} 行记着的碰撞箱和现算的不一样"
        );
        let uuid = entry.public.uuid;
        let vehicle = entry.public.vehicle;
        let vehicle_y = entry.public.position.y;
        let passengers = std::mem::take(&mut entry.public.passengers);
        let caravan = match &entry.public.kind {
            KindPublic::Mob(mob) => mob.equine.map(|e| e.caravan),
            _ => None,
        };
        let effects = match &entry.public.kind {
            KindPublic::Mob(mob) if !destroyed && has_player(&passengers) => mob
                .status_effects
                .iter()
                .map(|instance| instance.effect)
                .collect(),
            _ => Vec::new(),
        };
        if matches!(&entry.public.kind, KindPublic::Egg(egg) if egg.kind == super::thrown_egg::ThrowableKind::EnderPearl)
        {
            self.pearl_events
                .push(super::thrown_egg::PearlEvent::Remove(uid));
        }
        let chunk = entry.public.chunk_position();
        let sections = indexed_range(&bounds);
        self.slots[row] = None;
        self.chunk_index_remove(uid, chunk);
        self.grid_remove_range(row, sections);
        self.free.push(row);
        self.release_uuid(uuid, uid);
        self.cut_departed_links(uid, vehicle_y, vehicle, &passengers, caravan, effects);
    }

    /// [`Self::with_mut`] 的回调把实体标成 removed：这一行当场离表。行已经从槽位里
    /// 拿出来了，各索引里还登记着回调之前的位置和类型，按这些摘掉。冷路径，不内联，
    /// 免得把 `with_mut` 的常用路径撑大。
    ///
    /// The callback of [`Self::with_mut`] marked the entity removed: the row leaves
    /// the table at once. It is already out of its slot and the indices still hold
    /// the position and type from before the callback, so those are what get
    /// removed. Cold and out of line so the common path of `with_mut` stays small.
    #[cold]
    #[inline(never)]
    fn depart_in_place(&mut self, row: usize, entity: &Entity, departure: Departure) {
        let Departure {
            uid,
            uuid,
            chunk,
            type_index,
            sections,
            watched_box,
        } = departure;
        if self.hooks.mask & super::hooks::RIDE != 0 {
            self.departing_rides(
                super::hooks::Subject::of(entity, entity.kind.entity_type()),
                entity.vehicle,
                &entity.passengers,
            );
        }
        self.keep_departed_events(entity);
        self.persistent_data.remove(&uid);
        self.index.remove(&uid);
        self.type_index_remove(uid, type_index);
        self.hard_colliding.remove(&uid);
        self.clear_bits(row);
        self.chunk_index_remove(uid, chunk);
        self.grid_remove_range(row, sections);
        self.free.push(row);
        // 回调里改过 UUID 也不会登记过去（那一步在离场判断之后），登记表里仍是旧值。
        // A UUID changed in the callback was never moved in the registry (that
        // step comes after the departure check), so the old one is released.
        self.release_uuid(uuid, uid);
        // 睡着的方块实体可能在等这个实体变化：照它原来的位置报一次。
        // A sleeping block entity may be waiting on this entity: report its old box.
        if let Some(bounds) = watched_box {
            self.note_entity_change(bounds);
        }
        let caravan = entity
            .kind
            .mob()
            .and_then(|mob| mob.equine.as_ref())
            .map(|equine| equine.caravan);
        self.cut_departed_links(
            uid,
            entity.position.y,
            entity.vehicle,
            &entity.passengers,
            caravan,
            Vec::new(),
        );
        if let Some(log) = &mut self.departure_log {
            log.push(entity.clone());
        }
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
    }

    /// 取出来（[`Self::take`]）的行没放回来就离场了：当场还掉槽位、释放 UUID，有方块
    /// 实体关注时照它取出前的位置报一次变化。离场事件、骑乘关系由调用方先处理
    /// （`World::depart_taken_entity`）。不在借出名单里时只记离场日志。
    ///
    /// A row checked out with [`Self::take`] left without being put back: release
    /// its slot and UUID now and, when block entities are watching, report its box
    /// from before the take. Departing events and riding links are the caller's
    /// (`World::depart_taken_entity`). A row not checked out is only logged.
    pub fn depart_taken(&mut self, entity: &Entity) {
        let uid = entity.id;
        self.persistent_data.remove(&uid);
        if let Some(mut slot) = self.taken.remove(&uid) {
            if let Some((bounds, _)) = slot.watch.take() {
                self.note_entity_change(bounds);
            }
            self.release_taken(uid, slot);
        }
        if let Some(log) = &mut self.departure_log {
            log.push(entity.clone());
        }
    }

    /// 对拍用：打开或关上离场日志。打开时清空旧的；关上时把这段时间当场离表的实体
    /// （离场那一刻的样子，按离场先后）交出来。
    ///
    /// For oracles: switch the departure log on or off. Switching on clears it;
    /// switching off hands over the entities that left the table at once in the
    /// meantime, as they were when they left, in departure order.
    pub fn log_departures(&mut self, on: bool) -> Vec<Entity> {
        let old = std::mem::replace(&mut self.departure_log, on.then(Vec::new));
        old.unwrap_or_default()
    }

    /// 离场日志里这个实体的那一条（取走）。日志没开或者没有这一条时是 `None`。
    ///
    /// Take this entity's entry from the departure log; `None` when the log is
    /// off or has no such entry.
    pub fn take_logged_departure(&mut self, uid: EntityUid) -> Option<Entity> {
        let log = self.departure_log.as_mut()?;
        let at = log.iter().position(|entity| entity.id == uid)?;
        Some(log.remove(at))
    }

    /// `Entity.setRemoved` 当场断开的关系：商队前后两头、自己的载具、自己的乘客。
    /// 离场的行已经不在表里了。有玩家乘客时按 [`DepartedVehicle`] 记下载具离表时的样子，
    /// `effects` 是那时还在的效果。
    ///
    /// The links vanilla `Entity.setRemoved` cuts at once: both caravan
    /// neighbours, the entity's own vehicle and its passengers. The departing row
    /// is already out of the table. With player passengers the vehicle is recorded as a
    /// [`DepartedVehicle`], `effects` being the effects still on it.
    fn cut_departed_links(
        &mut self,
        uid: EntityUid,
        y: f64,
        vehicle: Option<EntityUid>,
        passengers: &crate::entity::riding::Passengers,
        caravan: Option<super::mob::equine::caravan::Links>,
        effects: Vec<i32>,
    ) {
        if let Some(links) = caravan {
            for (other, is_head) in [(links.head, true), (links.tail, false)] {
                if let Some(other) = other {
                    self.with_mut(other, |entity| {
                        if let Some(e) = entity.kind.mob_mut().and_then(|mob| mob.equine.as_mut()) {
                            let reverse = if is_head {
                                &mut e.caravan.tail
                            } else {
                                &mut e.caravan.head
                            };
                            if *reverse == Some(uid) {
                                *reverse = None;
                            }
                        }
                    });
                }
            }
        }
        // `Entity.setRemoved`：`reason.shouldDestroy()` 时先 `this.stopRiding()`，
        // 再 `getPassengers().forEach(stopRiding)`。两边都当刻断，不等下一次 tick 的
        // `tickPassenger` 补；被移除的实体已经离表，不重新落位。
        //
        // Vanilla `Entity.setRemoved` detaches the entity from its own vehicle and
        // ejects its passengers immediately, without a dismount reposition.
        if let Some(vehicle) = vehicle {
            self.detach_passenger(vehicle, uid);
        }
        if has_player(passengers) {
            self.note_departed_vehicle(
                uid,
                DepartedVehicle {
                    y,
                    effects,
                    passengers: passengers.to_vec(),
                },
            );
        }
        for &passenger in passengers.iter() {
            if passenger < FIRST_ENTITY_ID {
                // `Avatar.removeVehicle` 的一半由游戏层做；这里只记下是谁要下车。
                self.enqueue_ejected_player(passenger);
                continue;
            }
            self.clear_passenger_vehicle(passenger, uid);
        }
    }

    /// 记下 `Entity.setRemoved` / `ejectPassengers` 甩下来的玩家乘客，等游戏层
    /// 在自己的阶段统一 `stopRiding`（官方 `Avatar.removeVehicle` 的落点）。
    ///
    /// Queue a player passenger ejected by `Entity.setRemoved` /
    /// `ejectPassengers`; the game layer applies `stopRiding` in its own phase.
    pub fn enqueue_ejected_player(&mut self, player: EntityUid) {
        if player < FIRST_ENTITY_ID {
            self.ejected_player_passengers.insert(player);
        }
    }

    /// 取走待下车的玩家乘客（uid 升序）。一次卸下，不会重复下车。
    ///
    /// Drain the pending player dismounts in ascending uid order, once each.
    pub fn take_ejected_players(&mut self) -> Vec<EntityUid> {
        std::mem::take(&mut self.ejected_player_passengers)
            .into_iter()
            .collect()
    }

    /// 拆岛：被甩下来还没落地的玩家里，`goes` 认的那些连同他们的载具离表时的记录交给
    /// `other`。两边都有乘客的载具各留一份。
    ///
    /// On an island split, hand `other` the ejected players `goes` names along with the
    /// records of their departed vehicles; a vehicle with riders on both sides is kept twice.
    pub fn hand_over_ejected(&mut self, other: &mut Self, goes: impl Fn(EntityUid) -> bool) {
        other.ejected_player_passengers.extend(
            self.ejected_player_passengers
                .extract_if(.., |uid| goes(*uid)),
        );
        self.departed_vehicles.retain(|&uid, departed| {
            let players = || {
                departed
                    .passengers
                    .iter()
                    .copied()
                    .filter(|&passenger| passenger < FIRST_ENTITY_ID)
            };
            if players().any(&goes) {
                other.departed_vehicles.insert(uid, departed.clone());
            }
            !players().all(&goes)
        });
    }

    /// 记下一辆带着玩家乘客离表的载具，见 [`DepartedVehicle`]。
    ///
    /// Record a vehicle that left with player passengers, see [`DepartedVehicle`].
    pub fn note_departed_vehicle(&mut self, uid: EntityUid, departed: DepartedVehicle) {
        self.departed_vehicles.insert(uid, departed);
    }

    /// 已经离表的载具 `uid` 离表时的样子；没有记过（不在离表前带着玩家乘客）时是 `None`。
    ///
    /// The departed vehicle `uid` as it left; `None` unless it left with player passengers.
    pub fn departed_vehicle(&self, uid: EntityUid) -> Option<&DepartedVehicle> {
        self.departed_vehicles.get(&uid)
    }

    /// 游戏层让被甩的玩家都下了车，忘掉记着的离表载具。
    ///
    /// The game layer has dismounted the ejected players; forget the departed vehicles.
    pub fn clear_departed_vehicles(&mut self) {
        if !self.departed_vehicles.is_empty() {
            self.departed_vehicles.clear();
        }
    }

    /// 岛之间搬一整棵骑乘树：按 uid 取出完整一行并保留 uid 与两半状态。
    /// 与 [`Self::remove`] 不同，这里不改任何 `vehicle` / `passengers` 链接，
    /// 因为整棵树会一起插进目标表。取不到的 uid 返回 `None`。
    ///
    /// Move a whole riding tree between islands: take a full row by uid,
    /// keeping its uid and both halves. Unlike [`Self::remove`] this does not
    /// touch any riding links, since the whole tree is inserted together.
    pub fn take_row(&mut self, uid: EntityUid) -> Option<super::EntityRow> {
        if self.taken.contains_key(&uid) {
            return None;
        }
        let row = self.index.remove(&uid)?;
        self.unindex_sub(uid, row);
        let entry = self.slots[row].take()?;
        self.chunk_index_remove(uid, entry.public.chunk_position());
        self.grid_remove(row, &entry.public);
        self.free.push(row);
        Some(entry)
    }

    /// [`Self::take_row`] 的另一半：原样插入一张新表，不分配新 ID、不取新种子。
    pub fn insert_row_preserving(&mut self, row: super::EntityRow) {
        self.insert_row_quietly(row, next_section_order());
    }

    /// 离开维度时取出实体并释放身份。 / Remove an entity and release its dimension claim.
    pub fn take_row_leaving_dimension(&mut self, uid: EntityUid) -> Option<EntityRow> {
        let row = self.take_row(uid)?;
        self.release_uuid(row.public.uuid, uid);
        Some(row)
    }

    /// 移入另一维度时登记现有身份和编号。 / Admit an existing identity into another dimension.
    pub fn admit_row(&mut self, row: EntityRow) -> bool {
        if self.claim_row(&row.public) {
            self.insert_row_preserving(row);
            true
        } else {
            false
        }
    }

    /// 从载具的乘客名单里摘掉一个编号。 / Detach a rider from the vehicle.
    fn detach_passenger(&mut self, vehicle: EntityUid, passenger: EntityUid) {
        let Some(row) = self.index.get(&vehicle).copied() else {
            return;
        };
        let Some(entry) = self.slots.get_mut(row).and_then(Option::as_mut) else {
            return;
        };
        entry.public.passengers.remove_uid(passenger);
    }

    /// tick 期间取出一行。取出的行不在表里，别的实体读不到它，和现在的 `take` 一致；
    /// 生物的 `Box<MobPublic>` 留在 `taken` 里，等 `put` 时原地刷新复用。
    pub fn take(&mut self, uid: EntityUid) -> Option<Entity> {
        let (row, entry, watch) = self.take_tick_row(uid)?;
        let chunk = entry.public.chunk_position();
        let type_index = entry.public.kind.type_index();
        let (entity, mob_public) = entry.into_entity_reusing();
        self.taken.insert(
            uid,
            TakenSlot {
                row,
                chunk,
                type_index,
                uuid: entity.uuid,
                section: home_section_key(entity.position),
                mob_public,
                watch,
            },
        );
        Some(entity)
    }

    /// 转换命令已持有完整原实体，只摘下表中留给它的槽。保留 UUID 和骑乘关系供串行落地。
    /// The conversion owns the computed entity. Reserve its old slot and links until serial commit.
    pub(crate) fn take_computed_conversion(&mut self, uid: EntityUid) -> Option<ChunkPos> {
        let (row, entry, watch) = self.take_tick_row(uid)?;
        let chunk = entry.public.chunk_position();
        let type_index = entry.public.kind.type_index();
        let mob_public = match entry.public.kind {
            KindPublic::Mob(mob) => Some(mob),
            _ => None,
        };
        self.taken.insert(
            uid,
            TakenSlot {
                row,
                chunk,
                type_index,
                uuid: entry.public.uuid,
                section: home_section_key(entry.public.position),
                mob_public,
                watch,
            },
        );
        Some(chunk)
    }

    fn take_tick_row(&mut self, uid: EntityUid) -> Option<(usize, EntityRow, Option<WatchFacts>)> {
        let row = self
            .hinted_row(uid)
            .or_else(|| self.index.get(&uid).copied())?;
        let entry = self.slots[row].take()?;
        self.hard_colliding.remove(&uid);
        // 借出时留着段登记，范围查询到访问前还要核实槽位。归还时才比较覆盖的段。
        // Keep the section keys while checked out. Queries check the slot before
        // visiting and the return path compares the old and new section ranges.
        // 只记旧状态；站住的实体不该在每刻 tick 里把自己的漏斗吵醒。
        let watch = (!self.watched_sections.is_empty()).then(|| Self::watch_facts(&entry.public));
        Some((row, entry, watch))
    }

    /// 为精确驱动正在 tick 的攻击者保留玩家死亡通知。
    /// Retain a death notification for an attacker checked out by the precise driver.
    pub fn notify_active_attacker(
        &mut self,
        uid: EntityUid,
        death: super::mob::neutral::PlayerDeath,
    ) {
        if self.taken.contains_key(&uid) {
            self.pending_forgiveness.push((uid, death));
        }
    }

    /// 放回 tick 过的行，占回原来的槽位并原地刷新保留下来的公开数据缓冲。
    pub fn put(&mut self, mut entity: Entity) {
        let uid = entity.id;
        if !self.pending_forgiveness.is_empty() {
            self.pending_forgiveness.retain(|(attacker, death)| {
                if *attacker != uid {
                    return true;
                }
                entity.with_mob(|me, mob| death.forgive(me, mob));
                false
            });
        }
        let (row, mob_public, previous, watch, section) = match self.taken.remove(&uid) {
            Some(slot) => {
                // 取出期间（对拍夹具的整行修改）换了身份时，登记表跟着换。
                // A changed identity while taken (an oracle fixture's whole-row edit)
                // moves the registry claim.
                self.follow_identity_change(slot.uuid, slot.mob_public.as_deref(), &mut entity);
                (
                    slot.row,
                    slot.mob_public,
                    Some((slot.chunk, slot.type_index)),
                    slot.watch,
                    Some(slot.section),
                )
            }
            None => {
                let row = self.allocate_slot();
                self.remember_row(uid, row);
                (row, None, None, None, None)
            }
        };
        let split = entity.split_reusing(mob_public);
        if refreshed_job_holder_changed(&split.public) {
            self.renew_job_site_stamp();
        }
        if let Some(before) = watch {
            let after = Self::watch_facts(&split.public);
            if before != after {
                self.note_entity_change(after.0);
            }
        }
        let chunk = split.public.chunk_position();
        let type_index = split.public.kind.type_index();
        if let Some((old_chunk, old_type)) = previous {
            if chunk != old_chunk {
                self.chunk_index_remove(uid, old_chunk);
                self.chunk_index_add(uid, chunk);
            }
            if type_index != old_type {
                self.type_index_remove(uid, old_type);
                self.by_type.entry(type_index).or_default().insert(uid);
            }
            if is_hard_colliding(&split.public) {
                self.hard_colliding.insert(uid);
            }
        } else {
            self.index_sub(uid, &split.public);
            self.chunk_index_add(uid, chunk);
            self.index.insert(uid, row);
            self.record_bits(row, &split);
        }
        let previous_bounds = previous.map(|_| self.boxes[row].bounds);
        // 入段序号只在换了所在段（或第一次入表）时重取。
        // Take a fresh entry order only on a section change (or the first entry).
        let order = if section == Some(home_section_key(split.public.position)) {
            self.boxes[row].section_order
        } else {
            next_section_order()
        };
        self.install_row(row, split, previous_bounds, order);
    }

    fn replace_row(&mut self, row: usize, new: EntityRow, orders: &mut SectionOrders) {
        let old = self.slots[row].take();
        // 这一行在主索引里（uid 指向的就是这一行）。行和 uid 一一对应，所以和「有没有哪个
        // uid 指向这一行」是一回事，只是不用扫整张索引。
        // This row is indexed (its uid points at it). Rows and uids are one to
        // one, so this equals "some uid points at this row" without a scan.
        let indexed = old
            .as_ref()
            .map(|entry| entry.public.uid)
            .filter(|uid| self.index.get(uid) == Some(&row));
        if let (Some(uid), Some(old)) = (indexed, old.as_ref()) {
            let (from, to) = (old.public.chunk_position(), new.public.chunk_position());
            if from != to {
                self.chunk_index_remove(uid, from);
                self.chunk_index_add(uid, to);
            }
        }
        if let Some(uid) = indexed {
            let same_kind = old.as_ref().is_some_and(|entry| {
                entry.public.kind.type_index() == new.public.kind.type_index()
                    && is_hard_colliding(&entry.public) == is_hard_colliding(&new.public)
            });
            if !same_kind {
                self.by_type
                    .get_mut(&old.as_ref().expect("刚才有值").public.kind.type_index())
                    .expect("类型索引和主表一致")
                    .remove(&uid);
                self.hard_colliding.remove(&uid);
                self.index_sub(uid, &new.public);
            }
        }
        if !self.watched_sections.is_empty() {
            let now = Self::watch_facts(&new.public);
            let before = old.as_ref().map(|old| Self::watch_facts(&old.public));
            if before.as_ref() != Some(&now) {
                self.note_entity_change(now.0);
            }
        }
        let previous_bounds = old.as_ref().map(|old| self.cached_box(row, &old.public));
        if job_holder_changed(old.as_ref().map(|old| &old.public), &new.public) {
            self.renew_job_site_stamp();
        }
        let section = old.as_ref().map(|e| home_section_key(e.public.position));
        let order = if section == Some(home_section_key(new.public.position)) {
            self.boxes[row].section_order
        } else {
            orders.take()
        };
        self.install_row(row, new, previous_bounds, order);
    }

    fn install_row(
        &mut self,
        row: usize,
        new: EntityRow,
        previous_bounds: Option<Aabb>,
        order: u64,
    ) {
        self.update_grid(
            row,
            &new.public,
            previous_bounds.as_ref().map(indexed_range),
            order,
        );
        self.record_tick(row, &new);
        self.slots[row] = Some(new);
    }

    fn index_sub(&mut self, uid: EntityUid, public: &EntityPublic) {
        self.by_type
            .entry(public.kind.type_index())
            .or_default()
            .insert(uid);
        if is_hard_colliding(public) {
            self.hard_colliding.insert(uid);
        }
    }

    fn unindex_sub(&mut self, uid: EntityUid, row: usize) {
        self.clear_bits(row);
        if let Some(entry) = &self.slots[row] {
            let key = entry.public.kind.type_index();
            self.type_index_remove(uid, key);
        } else {
            // 行已经取走时类型未知；全套取出/放回路径都会在放回时重新登记。
            for uids in self.by_type.values_mut() {
                uids.remove(&uid);
            }
            self.by_type.retain(|_, uids| !uids.is_empty());
        }
        self.hard_colliding.remove(&uid);
    }

    fn type_index_remove(&mut self, uid: EntityUid, key: usize) {
        if let Some(uids) = self.by_type.get_mut(&key) {
            uids.remove(&uid);
            if uids.is_empty() {
                self.by_type.remove(&key);
            }
        }
    }

    fn release_taken(&mut self, uid: EntityUid, slot: TakenSlot) {
        self.index.remove(&uid);
        self.chunk_index_remove(uid, slot.chunk);
        self.type_index_remove(uid, slot.type_index);
        self.release_uuid(slot.uuid, uid);
        self.grid_remove_range(slot.row, indexed_range(&self.boxes[slot.row].bounds));
        self.clear_bits(slot.row);
        self.free.push(slot.row);
    }

    /// 同步关注段集合。方块实体表里的登记变了才调，空集合时以后每次写入只多一个分支。
    pub fn set_watched_sections(&mut self, sections: HashSet<(i32, i32, i32)>) {
        self.watched_sections = sections;
    }

    /// 实体在配对前被玩家身份替换时，取消待发送的首次快照。
    /// Cancel pending pairing when a player replaces an entity before its first tracking update.
    pub fn cancel_spawn_snapshot(&mut self, uid: EntityUid) {
        if let Ok(index) = self
            .spawn_snapshots
            .binary_search_by_key(&uid, |entry| entry.uid)
        {
            self.spawn_snapshots.remove(index);
        }
    }

    /// 实体声音需要在常规同步之前配对新声源。
    /// Look up a new sound source for pairing before the normal tracking pass.
    pub fn spawn_snapshot(&self, uid: EntityUid) -> Option<&EntityPublic> {
        let index = self
            .spawn_snapshots
            .binary_search_by_key(&uid, |entry| entry.uid)
            .ok()?;
        self.spawn_snapshots.get(index)
    }

    /// 刚进世界、同步层还没给它们建跟踪状态的实体，按 uid 升序。
    ///
    /// Entities new to the world that the sync layer has not set up tracking for yet, by
    /// ascending uid.
    pub fn new_entities(&self) -> impl Iterator<Item = EntityUid> + '_ {
        self.spawn_snapshots.iter().map(|snapshot| snapshot.uid)
    }

    /// 取走这一刻刚进世界的实体快照（uid 升序），同步层用它建跟踪状态。
    ///
    /// Take this tick's spawn snapshots in uid order for the sync layer.
    pub fn take_spawn_snapshots(&mut self) -> Vec<EntityPublic> {
        std::mem::take(&mut self.spawn_snapshots)
    }

    /// 取走这一刻攒下的实体位置事件，按生成顺序。
    pub fn take_wake_events(&mut self) -> Vec<Aabb> {
        std::mem::take(&mut self.wake_events)
    }

    /// 取走这一刻生物的实体事件（受伤、死亡、音效），按 uid 升序、实体内按发生顺序。
    /// 发包方每刻调用一次，事件不会跨刻累积。
    ///
    /// Take this tick's mob events (damage, death, sound) in uid order and event
    /// order within each entity. The sender calls this once per tick.
    pub fn take_mob_events(&mut self) -> Vec<(EntityUid, Vec<super::mob::MobEvent>)> {
        let mut out = Vec::new();
        let take = |row: &mut EntityRow| -> Option<(EntityUid, Vec<super::mob::MobEvent>)> {
            match &mut row.state.kind {
                super::KindState::Boat(boat) => (!boat.events.is_empty())
                    .then(|| (row.public.uid, std::mem::take(&mut boat.events))),
                super::KindState::Mob(mob) => (!mob.events.is_empty())
                    .then(|| (row.public.uid, std::mem::take(&mut mob.events))),
                // 药水箭褪色的 `broadcastEntityEvent(this, 0)` 走同一条事件通道。
                // A tipped arrow's fading `broadcastEntityEvent(this, 0)` shares this channel.
                super::KindState::Arrow(arrow) => {
                    super::arrow::take_potion_puff(arrow).then(|| {
                        (
                            row.public.uid,
                            vec![super::mob::MobEvent::EntityEvent { event: 0 }],
                        )
                    })
                }
                super::KindState::Egg(egg) => super::thrown_egg::take_cracked(egg).then(|| {
                    (
                        row.public.uid,
                        vec![super::mob::MobEvent::EntityEvent { event: 3 }],
                    )
                }),
                // `EvokerFangs.tick`：第一次生效时广播 4 号实体事件（尖牙动画）。
                // `EvokerFangs.tick`: broadcast entity event 4 the first time it activates.
                super::KindState::EvokerFangs(fangs) => {
                    if fangs.pending_spike_event {
                        fangs.pending_spike_event = false;
                        Some((
                            row.public.uid,
                            vec![super::mob::MobEvent::EntityEvent { event: 4 }],
                        ))
                    } else {
                        None
                    }
                }
                super::KindState::FishingHook(hook) => {
                    if hook.pending_pull_event {
                        hook.pending_pull_event = false;
                        Some((
                            row.public.uid,
                            vec![super::mob::MobEvent::EntityEvent { event: 31 }],
                        ))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };
        for &row in self.index.values() {
            if let Some(entry) = self.slots[row].as_mut()
                && let Some(events) = take(entry)
            {
                out.push(events);
            }
        }
        out.extend(
            std::mem::take(&mut self.departed_mob_events)
                .into_iter()
                .map(|(uid, (_, events))| (uid, events)),
        );
        out
    }

    /// 有离场事件时必须保留观察者，直到最后一包发完。
    /// Keep the viewers until the last event has been delivered.
    pub fn has_departed_events(&self, uid: EntityUid) -> bool {
        self.departed_mob_events.contains_key(&uid)
    }

    /// 实体阶段要先发该实体的最后一批事件，再向同一批观察者发移除包。
    /// Deliver the entity's final events to its viewers before the removal packet.
    pub fn take_departed_events(&mut self, uid: EntityUid) -> Option<Vec<super::mob::MobEvent>> {
        self.departed_mob_events
            .remove(&uid)
            .map(|(_, events)| events)
    }

    /// 通知持岛者借出的行已经永久离场。 / Notify the owner of a detached row's final removal.
    #[inline]
    pub fn notify_removed(&self, entity: &Entity) {
        if self.hooks.mask & super::hooks::REMOVE != 0 {
            self.report_departure(entity);
        }
    }

    #[cold]
    fn report_departure(&self, entity: &Entity) {
        self.hooks.notify(
            super::hooks::Subject::of(entity, entity.kind.entity_type()),
            super::hooks::EntityEvent::Remove(super::hooks::removal_reason(entity)),
        );
    }

    /// 实体这一拍被丢弃时，把它身上攒下的事件留给同步层。
    ///
    /// Keep a discarded entity's pending events for the sync layer.
    pub fn keep_departed_events(&mut self, entity: &Entity) {
        if entity.removed {
            self.notify_removed(entity);
        }
        if entity.removed
            && matches!(&entity.kind, EntityKind::Egg(egg) if egg.kind == super::thrown_egg::ThrowableKind::EnderPearl)
        {
            self.pearl_events
                .push(super::thrown_egg::PearlEvent::Remove(entity.id));
        }
        if self.track_score_removals && entity.removed {
            self.destroyed_holders.push(entity.uuid);
        }
        self.keep_departed_packets(entity);
    }

    /// 并行计算后已从表里销毁的行只补事件，不再通知一次销毁。
    /// Rows destroyed at publication still carry packets, but have already notified removal.
    pub(crate) fn keep_departed_packets(&mut self, entity: &Entity) {
        // 鸡蛋命中的那一刻就消失；`broadcastEntityEvent(this, 3)` 跟死亡事件走同一条路。
        // An egg vanishes on its impact tick; event 3 takes the same path as death events.
        if let EntityKind::Egg(egg) = &entity.kind
            && egg.is_cracked()
        {
            self.departed_mob_events.insert(
                entity.id,
                (
                    ChunkPos::containing(entity.position.x, entity.position.z),
                    vec![super::mob::MobEvent::EntityEvent { event: 3 }],
                ),
            );
        }
        // 烟花爆炸那一刻消失；`broadcastEntityEvent(this, 17)` 跟死亡事件走同一条路。
        // A firework vanishes when it explodes; event 17 takes the same path as death events.
        if let EntityKind::FireworkRocket(firework) = &entity.kind
            && firework.exploded
        {
            self.departed_mob_events.insert(
                entity.id,
                (
                    ChunkPos::containing(entity.position.x, entity.position.z),
                    vec![super::mob::MobEvent::EntityEvent { event: 17 }],
                ),
            );
        }
        // 浮漂收竿拉拽实体那一刻立刻消失；`broadcastEntityEvent(this, 31)` 走同一条路。
        // A fishing hook vanishes when retrieving a hooked entity; event 31 shares this path.
        if let EntityKind::FishingHook(hook) = &entity.kind
            && hook.pending_pull_event
        {
            self.departed_mob_events.insert(
                entity.id,
                (
                    ChunkPos::containing(entity.position.x, entity.position.z),
                    vec![super::mob::MobEvent::EntityEvent { event: 31 }],
                ),
            );
        }
        if let Some(mob) = entity.kind.mob()
            && !mob.events.is_empty()
        {
            self.departed_mob_events.insert(
                entity.id,
                (
                    ChunkPos::containing(entity.position.x, entity.position.z),
                    mob.events.clone(),
                ),
            );
        }
    }

    /// 这个包围盒摸到的段里有没有人关注；顺带把「变化」记进事件表。
    /// 没有关注时直接返回，实体移动的热路径不受影响。
    fn note_entity_change(&mut self, area: Aabb) {
        if self.watched_sections.is_empty() {
            return;
        }
        let (first, last) = section_range(&area);
        for x in first.0..=last.0 {
            for y in first.1..=last.1 {
                for z in first.2..=last.2 {
                    if self.watched_sections.contains(&(x, y, z)) {
                        self.wake_events.push(area);
                        return;
                    }
                }
            }
        }
    }

    /// 一行的公开数据里，方块实体休眠关心的部分：位置和物品堆。
    fn watch_facts(public: &EntityPublic) -> WatchFacts {
        let stack = match &public.kind {
            KindPublic::Item { stack, .. } => Some(stack.clone()),
            _ => None,
        };
        (public.bounding_box(), stack)
    }

    /// 岛合并时把各实体记着的绝对时刻平移 `delta`。生物身上的受伤时刻、
    /// 导航的卡住检查和重算时刻，以及降频的三个时刻都要跟着走。
    /// tick 中被拿走的行不在表里，合并只在两刻之间发生，所以不会漏。
    pub fn rebase(&mut self, delta: i64) {
        for row in self.slots.iter_mut().flatten() {
            if let Some(used) = &mut row.state.piston_deltas {
                used.rebase(delta);
            }
            match &mut row.state.kind {
                KindState::Mob(mob) => mob.rebase(delta),
                KindState::Minecart(cart) => {
                    if let Some(command) = &mut cart.command_block
                        && command.last_execution != -1
                    {
                        command.last_execution = command.last_execution.saturating_add(delta);
                    }
                }
                _ => {}
            }
        }
        self.wake_tokens.rebase(delta);
        self.pathfinding.rebase(delta);
    }

    /// 三档降频的限量唤醒令牌桶。
    pub fn wake_tokens(&self) -> super::mob::throttle::WakeTokens {
        self.wake_tokens
    }

    /// 一刻开头推进令牌桶之后把状态写回来。
    pub fn set_wake_tokens(&mut self, tokens: super::mob::throttle::WakeTokens) {
        self.wake_tokens = tokens;
    }

    /// 只对一行做一次可变借用，给 [`super::mob::throttle::plans_for_tick`] 用：
    /// 不改槽位、不动任何子索引，公开的 uid 和位置都不变。
    pub fn with_throttle_row_mut(
        &mut self,
        row: usize,
        f: &mut dyn FnMut(&mut EntityPublic, &mut EntityState),
    ) {
        if let Some(slot) = self.slots.get_mut(row).and_then(Option::as_mut) {
            f(&mut slot.public, &mut slot.state);
        }
    }

    pub fn begin_tick(&mut self) {
        self.ticking = true;
    }

    /// tick 结束时回收还借在外面的槽位。精确模式 `World::tick_entities` 把实体 `take`
    /// 出去，tick 中自己丢弃的实体不再 `put` 回来，
    /// 不收回的话 `taken` 里会永久留着一行、`slots[row]` 也一直是空的，让
    /// `ready_to_move_chunks` 永远为假、区块收回全卡在 "not ready"。这里统一把这些行从
    /// `taken` 摘掉并放回 `free`。新生成的实体当场就入表了，这里不用再并。
    ///
    /// Release the slots still checked out at the end of the tick. The precise
    /// driver takes an entity out; one that discarded itself is never put back
    /// so its reserved index entry and empty slot
    /// would leak forever, leaving `ready_to_move_chunks` permanently false and
    /// stalling every chunk reclaim. Return those rows to `free` so they can be
    /// reused. Fresh entities entered the table when they spawned; nothing to merge.
    pub fn end_tick(&mut self) {
        self.ticking = false;
        // 这一拍被 `discard` 的实体不会 `put` 回来，旧位置快照随借出记录一起丢掉。
        // 槽位按 uid 升序交还，和有序表时一样。
        // Rows discarded this tick never come back. Drop their checkout records,
        // old boxes included, releasing the slots in ascending uid order as before.
        if !self.taken.is_empty() {
            let mut left: Vec<(EntityUid, TakenSlot)> = self.taken.drain().collect();
            left.sort_unstable_by_key(|&(uid, _)| uid);
            for (uid, slot) in left {
                self.persistent_data.remove(&uid);
                self.release_taken(uid, slot);
            }
        }
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
    }

    /// `tick_rows()` 名单里坐在载具上的实体和它那棵骑乘树的根，给的都是名单里的下标，
    /// 按乘客升序。没有载具、载具已离表、或链条绕回自己的不在里面。降频计划用它让一棵树
    /// 用同一档。
    ///
    /// The riders in a `tick_rows()` list with the root of their riding tree, both as list
    /// indices, ascending by rider. An entity with no vehicle, a missing vehicle or a chain
    /// back to itself is not listed. The throttle plans use it to give one tree one tier.
    pub fn riding_roots(&self, uids: &[EntityUid], rows: &[usize]) -> Vec<(usize, usize)> {
        debug_assert!(uids.is_sorted());
        let vehicle_of = |index: usize| {
            let entry = self.slots.get(rows[index])?.as_ref()?;
            uids.binary_search(&entry.public.vehicle?).ok()
        };
        let mut out = Vec::new();
        for index in 0..uids.len() {
            let Some(mut current) = vehicle_of(index) else {
                continue;
            };
            let mut seen = BTreeSet::from([current]);
            while current != index
                && let Some(next) = vehicle_of(current)
            {
                current = next;
                // 链条绕回自己：坏数据不 panic，整棵树按当前节点算根。
                if !seen.insert(next) {
                    break;
                }
            }
            if current != index {
                out.push((index, current));
            }
        }
        out
    }

    /// 精确驱动按 uid 升序取名单。行号只是提示，使用前要核对 uid，不能提前读本刻的状态。
    /// The exact driver takes ordered uids with row hints. Verify the uid at use and read live state.
    pub(crate) fn exact_tick_list(&self) -> (Vec<(EntityUid, u32)>, BTreeSet<ChunkPos>) {
        let mut entries = Vec::with_capacity(self.len());
        let mut chunks = BTreeSet::new();
        for &row in self.index.values() {
            let Some(entry) = self.slots[row].as_ref() else {
                continue;
            };
            let public = &entry.public;
            if public.is_idle_decor() {
                chunks.insert(public.chunk_position());
            } else {
                // 与 uid 合为 8 字节。即使行号截断也只会回退到按 uid 查找。
                // Keep the pair at eight bytes. A truncated hint falls back to uid lookup.
                entries.push((public.uid, row as u32));
            }
        }
        (entries, chunks)
    }

    /// 并行算阶段的只读名单：uid 升序的 ID 和对应的槽位行号。
    /// 公开数据和空间索引直接引用表本身，不再复制一份。
    pub fn tick_rows(&self) -> (Vec<EntityUid>, Vec<usize>) {
        let (mut uids, mut rows) = (
            Vec::with_capacity(self.index.len()),
            Vec::with_capacity(self.index.len()),
        );
        for (&uid, &row) in &self.index {
            // 静止的装饰实体这一刻的 tick 什么都不改，不进名单：几千个全息字不用逐个取出放回。
            // An idle decor entity's tick changes nothing, so it stays off the list:
            // thousands of holograms are never taken out and put back.
            if self
                .slots
                .get(row)
                .and_then(Option::as_ref)
                .is_none_or(|slot| slot.public.is_idle_decor())
            {
                continue;
            }
            uids.push(uid);
            rows.push(row);
        }
        (uids, rows)
    }

    /// 不进 tick 名单的静止装饰实体所在的区块（去重，升序）。两种驱动都把它们标成
    /// 「实体变了」，和 tick 过的实体一样等下一轮实体存盘。
    ///
    /// The chunks of idle decor entities left off the tick list (deduplicated,
    /// ascending). Both drivers mark them like ticked entities, so their entity
    /// files join the next save round.
    pub fn idle_decor_chunks(&self) -> Vec<ChunkPos> {
        let mut chunks = BTreeSet::new();
        for slot in self.slots.iter().flatten() {
            if slot.public.is_idle_decor() {
                chunks.insert(slot.public.chunk_position());
            }
        }
        chunks.into_iter().collect()
    }

    /// 只读的一个空间索引格子。算阶段的范围查询只访问覆盖到的那几个格子。
    /// 原始候选包含借出的行，访问前按行号核实槽位。
    /// Raw candidates include checked-out rows. Check the slot before visiting.
    pub fn grid_section(&self, key: (i32, i32, i32)) -> Option<&[usize]> {
        self.grid.get(&key).map(SectionRows::as_slice)
    }

    /// 现在能不能按区块搬实体：不在 tick 中途，也没有被 `take` 借走的实体。
    ///
    /// 和 [`BlockTicks::ready_to_move_chunks`](crate::BlockTicks::ready_to_move_chunks)
    /// 一样，调用方在 `take_chunk` 之前先问，好让整批区块要么都搬、要么都不搬。
    pub fn ready_to_move_chunks(&self) -> bool {
        !self.ticking && self.taken.is_empty()
    }

    /// 把 `chunk` 里的实体装进盒子搬走。只在 tick 边界调用，tick 中途返回 [`Busy`]。
    pub fn take_chunk(&mut self, chunk: ChunkPos) -> Result<ChunkEntities, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        let taken = self.uids_in_chunk(chunk);
        let mut rows = Vec::with_capacity(taken.len());
        for uid in taken {
            let row = self.index.remove(&uid).expect("just indexed");
            self.unindex_sub(uid, row);
            self.taken.remove(&uid);
            let entry = self.slots[row].take().expect("indexed row is live");
            self.chunk_index_remove(uid, chunk);
            self.grid_remove(row, &entry.public);
            self.free.push(row);
            rows.push(entry);
        }
        rows.sort_by_key(|entry| entry.public.uid);
        let persistent_data = self.take_persistent_data(rows.iter().map(|row| row.public.uid));
        self.ids.update_handoffs(&rows, true);
        Ok(ChunkEntities {
            rows,
            preserved: self.take_preserved(chunk),
            persistent_data,
            from_disk: false,
            generated_start: None,
            registration: Some((self.ids.clone(), self.dimension)),
        })
    }

    /// 取走这一批实体的持久数据，交给迁移或卸载的所有者。
    /// Move persistent data alongside a batch of transferred or unloaded rows.
    pub fn take_persistent_data(
        &mut self,
        uids: impl IntoIterator<Item = EntityUid>,
    ) -> EntityPersistentData {
        if self.persistent_data.is_empty() {
            return EntityPersistentData::new();
        }
        uids.into_iter()
            .filter_map(|uid| self.persistent_data.remove(&uid).map(|data| (uid, data)))
            .collect()
    }

    /// 本岛实体的存档附加数据。 / Persistent compounds owned by this store.
    pub fn persistent_data(&self) -> &EntityPersistentData {
        &self.persistent_data
    }

    /// 修改本岛持有的复合标签。 / Modify the compounds owned by this store.
    pub fn persistent_data_mut(&mut self) -> &mut EntityPersistentData {
        &mut self.persistent_data
    }

    /// 只读快照：直接复制这一区块的实体行和保留条目，原表分毫不动（补 11）。
    /// 不要求 tick 边界，也不要求没有实体被借走——存档只编内容，不搬运行态。
    /// Read-only snapshot: copy this chunk's entity rows and preserved entries
    /// without requiring a tick boundary. Saving encodes content, never moves
    /// the live tables.
    pub fn snapshot_chunk(&self, chunk: ChunkPos) -> Option<ChunkEntities> {
        let rows: Vec<EntityRow> = self
            .uids_in_chunk(chunk)
            .into_iter()
            .filter_map(|uid| self.slots[*self.index.get(&uid)?].as_ref())
            .cloned()
            .collect();
        let preserved = self
            .preserved
            .iter()
            .filter(|tag| {
                let [x, _, z] = crate::archive::tag::vec3(tag, "Pos", [0.0; 3]);
                chunk == ChunkPos::new(x.floor() as i32 >> 4, z.floor() as i32 >> 4)
            })
            .cloned()
            .collect();
        let mut persistent_data = EntityPersistentData::new();
        if !self.persistent_data.is_empty() {
            for row in &rows {
                if let Some(data) = self.persistent_data.get(&row.public.uid) {
                    persistent_data.insert(row.public.uid, data.clone());
                }
            }
        }
        Some(ChunkEntities {
            persistent_data,
            rows,
            preserved,
            from_disk: false,
            generated_start: None,
            registration: None,
        })
    }

    /// 岛拆分（岛的实施计划 3.3「实体表整批搬」）：把位置落在 `chunks` 里的实体整批搬进
    /// 一张新表，只扫一遍主表，和要搬几个区块无关。两边都按 uid 保序；搬过去的行在新表
    /// 里重新分配行号（行号只是槽位，外面看不见）。ID 分配器是同一个，不重新取号。
    /// 不认识的保留条目按 `Pos` 分；关注段集合两边各抄一份（多出来的段只会多报一次
    /// 位置事件，方块实体表按真实的关注盒再筛）；还没交出去的位置事件按盒子所在区块分。
    /// 只在 tick 边界调用，tick 中途返回 [`Busy`]。
    ///
    /// Island split (island plan 3.3): move every entity whose position lies in
    /// `chunks` into a new store in one pass over the table, independent of the
    /// number of chunks. Both sides keep uid order; moved rows get new slots in
    /// the new store. The id allocator is shared, nothing is re-allocated.
    /// Preserved entries split by `Pos`; watched sections are copied to both
    /// sides (a superset only reports extra events that the block-entity table
    /// filters); undelivered wake events split by chunk. Tick boundary only.
    pub fn split_off(&mut self, chunks: &BTreeSet<ChunkPos>, seeds: i64) -> Result<Self, Busy> {
        self.split_chunks::<false>(chunks, seeds)
    }

    /// 命令借岛归还时，按根载具的区块拆骑乘组。刚挂上的乘客要等骑乘刻才移到座位。
    ///
    /// When returning borrowed islands, split riding groups by the root vehicle's
    /// chunk. A newly mounted passenger has not ticked into its seat yet.
    pub fn split_off_following_vehicles(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        seeds: i64,
    ) -> Result<Self, Busy> {
        self.split_chunks::<true>(chunks, seeds)
    }

    fn split_chunks<const FOLLOW_VEHICLES: bool>(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        seeds: i64,
    ) -> Result<Self, Busy> {
        if !self.ready_to_move_chunks() {
            return Err(Busy);
        }
        debug_assert!(self.sub_index_matches(), "实体子索引和主表不一致");
        // 按区块的子索引只看要搬的区块；按 uid 升序，和按主表顺序筛出来的一样。
        // The chunk sub-index visits only the moved chunks; sorted by uid, the
        // same as filtering the main table in order.
        let mut moved: Vec<EntityUid> = chunks
            .iter()
            .filter_map(|chunk| self.by_chunk.get(chunk))
            .flatten()
            .copied()
            .collect();
        if FOLLOW_VEHICLES {
            moved.retain(|&uid| {
                self.public_at(uid)
                    .and_then(|entity| entity.vehicle)
                    .is_none_or(|vehicle| !self.index.contains_key(&vehicle))
            });
        }
        moved.sort_unstable();
        // 载具和乘客必须去同一个岛：从选出的实体沿 `vehicle` 和 `Passengers`
        // 两边补全整组。
        // Vehicles and riders must stay on one island: close the set over both
        // `vehicle` and `Passengers` links.
        if !moved.is_empty() {
            let mut neighbours: BTreeMap<EntityUid, Vec<EntityUid>> = BTreeMap::new();
            let mut link = |a: EntityUid, b: EntityUid| {
                if a != b && self.index.contains_key(&a) && self.index.contains_key(&b) {
                    neighbours.entry(a).or_default().push(b);
                    neighbours.entry(b).or_default().push(a);
                }
            };
            for (&uid, &row) in &self.index {
                let Some(entry) = self.slots[row].as_ref() else {
                    continue;
                };
                if let Some(vehicle) = entry.public.vehicle {
                    link(vehicle, uid);
                }
                {
                    for &passenger in entry.public.passengers.iter() {
                        if passenger >= FIRST_ENTITY_ID {
                            link(uid, passenger);
                        }
                    }
                }
            }
            let mut seen: BTreeSet<EntityUid> = moved.iter().copied().collect();
            let mut stack = moved.clone();
            while let Some(uid) = stack.pop() {
                if let Some(list) = neighbours.get(&uid) {
                    for &next in list {
                        if seen.insert(next) {
                            moved.push(next);
                            stack.push(next);
                        }
                    }
                }
            }
            moved.sort_unstable();
        }
        // 新岛的种子源由调用方给（岛这一层按世界种子、起源 section 和建岛时刻派生，
        // 计划 3.3「岛的随机源」），不掺原岛种子源的状态；原岛的不动（拆了马上合回来
        // 逐位相同）。
        // The caller supplies the new island's seed source (derived by the island
        // layer from the world seed, origin section and creation time, plan 3.3),
        // without the old source's state; the old source is untouched.
        let seeds = JavaRandom::new(seeds);
        let mut out = Self {
            track_score_removals: self.track_score_removals,
            ids: self.ids.clone(),
            dimension: self.dimension,
            seeds,
            watched_sections: self.watched_sections.clone(),
            // 拆岛时两边都从满桶开始：令牌数只由刻号和类别决定，和生物数无关。
            wake_tokens: self.wake_tokens.split_full(),
            ..Self::default()
        };
        // 还没交给同步层的生成快照跟着实体走：同步层在实体所在的岛上按它建跟踪状态。
        // 实体已经不在表里的快照按快照里的位置分。
        // Spawn snapshots not yet handed to the sync layer follow their entity,
        // whose island builds the tracking state from them; snapshots of
        // entities no longer in the table split by their own position.
        out.spawn_snapshots
            .extend(self.spawn_snapshots.extract_if(.., |public| {
                if self.index.contains_key(&public.uid) {
                    moved.binary_search(&public.uid).is_ok()
                } else {
                    chunks.contains(&public.chunk_position())
                }
            }));
        // 被丢弃生物留下的事件按生物离场时所在的区块分：它的行已经离表，`moved` 里
        // 不会有它的 uid（原来按 uid 分，结果是永远留在原岛）。看着它的玩家和那个区块在
        // 同一边（视野不跨岛），同步层在那一边把事件发给他们。
        // Events left by discarded mobs split by the chunk the mob was in when
        // it left: its row is gone, so its uid is never among `moved` (splitting
        // by uid left the events behind every time). The players watching it
        // are on the same side as that chunk (no view spans islands), and that
        // side's sync layer sends the events to them.
        let going: Vec<EntityUid> = self
            .departed_mob_events
            .iter()
            .filter(|(_, (chunk, _))| chunks.contains(chunk))
            .map(|(&uid, _)| uid)
            .collect();
        for uid in going {
            let entry = self.departed_mob_events.remove(&uid).expect("刚看过");
            out.departed_mob_events.insert(uid, entry);
        }
        for &uid in &moved {
            let row = self.index.remove(&uid).expect("just indexed");
            self.unindex_sub(uid, row);
            let entry = self.slots[row].take().expect("indexed row is live");
            self.chunk_index_remove(uid, entry.public.chunk_position());
            self.grid_remove(row, &entry.public);
            self.free.push(row);
            out.insert_row_quietly(entry, self.boxes[row].section_order);
        }
        // 寻路阶段里属于搬走生物的请求、结果和失败计数跟着走。
        let moved_set: BTreeSet<EntityUid> = moved.iter().copied().collect();
        if !self.persistent_data.is_empty() {
            out.persistent_data.extend(
                self.persistent_data
                    .extract_if(.., |uid, _| moved_set.contains(uid)),
            );
        }
        out.pathfinding = self.pathfinding.split_by(&moved_set);
        let (moved, kept): (Vec<Tag>, Vec<Tag>) = std::mem::take(&mut self.preserved)
            .into_iter()
            .partition(|tag| chunks.contains(&preserved_chunk(tag)));
        self.preserved = kept;
        out.preserved = moved;
        let (moved, kept): (Vec<Aabb>, Vec<Aabb>) = std::mem::take(&mut self.wake_events)
            .into_iter()
            .partition(|area| {
                chunks.contains(&ChunkPos::new(
                    (area.min_x.floor() as i32) >> 4,
                    (area.min_z.floor() as i32) >> 4,
                ))
            });
        self.wake_events = kept;
        out.wake_events = moved;
        // 不变量：拆完以后两张表之间不能再有骑乘引用。
        #[cfg(debug_assertions)]
        {
            self.debug_assert_no_links_to(&out);
            out.debug_assert_no_links_to(self);
        }
        Ok(out)
    }

    /// 调试断言：本表里的实体没有引用 `other` 里的实体（双向）。只查两边都还在表里的
    /// uid，已经删掉的悬空引用不算跨岛。
    ///
    /// Debug assertion that no entity here links to an entity in `other`, in
    /// either direction. Only live ids on both sides count; dangling links to
    /// removed entities are not cross-island references.
    #[cfg(debug_assertions)]
    fn debug_assert_no_links_to(&self, other: &Self) {
        for (&uid, &row) in &self.index {
            let Some(entry) = self.slots[row].as_ref() else {
                continue;
            };
            if let Some(vehicle) = entry.public.vehicle {
                debug_assert!(
                    !other.index.contains_key(&vehicle),
                    "rider {uid} and its vehicle {vehicle} ended up on different islands"
                );
            }
            {
                for &passenger in entry.public.passengers.iter() {
                    if passenger >= FIRST_ENTITY_ID {
                        debug_assert!(
                            !other.index.contains_key(&passenger),
                            "vehicle {uid} and its passenger {passenger} ended up on different islands"
                        );
                    }
                }
            }
        }
    }

    /// 岛合并：[`Self::split_off`] 的逆操作。另一张表的实体按 uid 升序放进来，行号
    /// 重新分配；两张表必须共用同一个 ID 分配器。只在 tick 边界调用。
    ///
    /// Island merge: the inverse of [`Self::split_off`]. The other table's rows
    /// go in by ascending uid with new slots; both tables share one allocator.
    pub fn absorb(&mut self, mut other: Self) {
        debug_assert!(self.ready_to_move_chunks() && other.ready_to_move_chunks());
        debug_assert!(
            self.ids.same_counter(&other.ids),
            "合并的两张实体表必须共用一个 ID 分配器"
        );
        let rows: Vec<usize> = other.index.values().copied().collect();
        for row in rows {
            let entry = other.slots[row].take().expect("indexed row is live");
            debug_assert!(!self.index.contains_key(&entry.public.uid), "实体 ID 重复");
            self.insert_row_quietly(entry, other.boxes[row].section_order);
        }
        self.pearl_events.append(&mut other.pearl_events);
        self.destroyed_holders.append(&mut other.destroyed_holders);
        self.team_conversions.append(&mut other.team_conversions);
        self.preserved.append(&mut other.preserved);
        self.persistent_data.append(&mut other.persistent_data);
        self.watched_sections.extend(other.watched_sections);
        // 合并：两个岛的刻号已经对齐，按类别取两份里剩余令牌较多的那份。
        self.wake_tokens.absorb(other.wake_tokens);
        self.pathfinding.absorb(other.pathfinding);
        self.wake_events.append(&mut other.wake_events);
        for (uid, entry) in std::mem::take(&mut other.departed_mob_events) {
            let previous = self.departed_mob_events.insert(uid, entry);
            debug_assert!(previous.is_none(), "离场生物事件的实体 ID 重复");
        }
        self.append_spawn_snapshots(&mut other.spawn_snapshots);
        self.ejected_player_passengers
            .extend(std::mem::take(&mut other.ejected_player_passengers));
        self.departed_vehicles.append(&mut other.departed_vehicles);
    }

    /// 还没交给同步层的生成快照：实体 ID 和快照所在的区块，uid 升序。拆合核对用。
    ///
    /// Spawn snapshots not yet handed to the sync layer, as uid and the
    /// snapshot's chunk in ascending uid order; for split checks.
    pub fn spawn_snapshot_positions(&self) -> impl Iterator<Item = (EntityUid, ChunkPos)> + '_ {
        self.spawn_snapshots
            .iter()
            .map(|public| (public.uid, public.chunk_position()))
    }

    /// 离场生物留下、还没交给同步层的事件：实体 ID 和生物离场时所在的区块，uid 升序。
    /// 拆合核对用。
    ///
    /// Events left by departed mobs and not yet handed to the sync layer, as
    /// uid and the chunk the mob left from, in ascending uid order; for split
    /// checks.
    pub fn departed_event_positions(&self) -> impl Iterator<Item = (EntityUid, ChunkPos)> + '_ {
        self.departed_mob_events
            .iter()
            .map(|(&uid, (chunk, _))| (uid, *chunk))
    }

    /// 改坏确认专用：把 `other` 的离场生物事件全部挪回自己（模拟拆分时漏搬这一类）。
    ///
    /// Break-it checks only: move all of `other`'s departed-mob events back
    /// here, simulating a split that leaves this class behind.
    #[doc(hidden)]
    pub fn reclaim_departed_events(&mut self, other: &mut Self) {
        self.departed_mob_events
            .append(&mut std::mem::take(&mut other.departed_mob_events));
    }

    /// 测试专用：直接放一条离场生物的事件（平时这张表只在实体阶段到同步阶段之间有
    /// 东西，tick 边界上是空的；拆合的测试要它在拆分那一刻不空）。
    ///
    /// Test only: add one departed-mob entry directly (the table normally
    /// holds entries only between the entity phase and the sync phase and is
    /// empty at a tick boundary; split tests need it non-empty at the split).
    #[doc(hidden)]
    pub fn keep_departed_events_at(
        &mut self,
        uid: EntityUid,
        chunk: ChunkPos,
        events: Vec<super::mob::MobEvent>,
    ) {
        self.departed_mob_events.insert(uid, (chunk, events));
    }

    /// 改坏确认专用：把 `other` 的生成快照全部挪回自己（模拟拆分时漏搬这一类）。
    ///
    /// Break-it checks only: move all of `other`'s spawn snapshots back here,
    /// simulating a split that leaves this class behind.
    #[doc(hidden)]
    pub fn reclaim_spawn_snapshots(&mut self, other: &mut Self) {
        self.append_spawn_snapshots(&mut other.spawn_snapshots);
    }

    fn append_spawn_snapshots(&mut self, other: &mut Vec<EntityPublic>) {
        if other.is_empty() {
            return;
        }
        if self.spawn_snapshots.is_empty() {
            std::mem::swap(&mut self.spawn_snapshots, other);
            return;
        }
        let ordered = self.spawn_snapshots.last().unwrap().uid < other[0].uid;
        self.spawn_snapshots.append(other);
        if !ordered {
            self.spawn_snapshots.sort_by_key(|entry| entry.uid);
            self.spawn_snapshots.dedup_by(|later, earlier| {
                if later.uid == earlier.uid {
                    std::mem::swap(later, earlier);
                    true
                } else {
                    false
                }
            });
        }
    }

    /// 恢复玩家载具树及每个乘客的持久复合标签。 / Restore a vehicle tree and its compounds.
    pub fn spawn_saved_tree_with_data(
        &mut self,
        rows: Vec<EntityRow>,
        data: EntityPersistentData,
    ) -> Vec<EntityUid> {
        let mut orders = SectionOrders::new(rows.len());
        self.load_rows(rows, true, None, data)
            .into_iter()
            .map(|row| {
                let uid = row.public.uid;
                self.queue_spawn(row, orders.take());
                uid
            })
            .collect()
    }

    /// 放置模板时加入新实体树。 / Admit a newly placed template tree and its riders.
    pub fn insert_template_tree(&mut self, rows: Vec<EntityRow>) {
        self.insert_template_tree_with_data(rows, EntityPersistentData::new());
    }

    /// 同 [`Self::insert_template_tree`]，带上各成员的持久复合标签。
    /// As [`Self::insert_template_tree`], with each member's persistent compound.
    pub fn insert_template_tree_with_data(
        &mut self,
        rows: Vec<EntityRow>,
        data: EntityPersistentData,
    ) {
        use super::hooks::{SPAWN, SpawnReason};
        if self.hooks.mask & SPAWN == 0 {
            let entities = ChunkEntities::from_parts(rows, Vec::new()).with_persistent_data(data);
            self.insert_chunk(entities);
            return;
        }
        let mut orders = SectionOrders::new(rows.len());
        for row in self.load_rows(rows, true, Some((0, SpawnReason::Command)), data) {
            self.insert_row(row, orders.take());
        }
    }

    fn load_rows(
        &mut self,
        rows: Vec<EntityRow>,
        require_parent: bool,
        reason: Option<(usize, super::hooks::SpawnReason)>,
        persistent_data: EntityPersistentData,
    ) -> Vec<EntityRow> {
        let mut fresh = BTreeMap::new();
        let mut accepted = Vec::with_capacity(rows.len());
        for (index, mut row) in rows.into_iter().enumerate() {
            let spawn = reason.filter(|(first, _)| index >= *first);
            if (require_parent || spawn.is_some())
                && row
                    .public
                    .vehicle
                    .is_some_and(|parent| !fresh.contains_key(&parent))
            {
                continue;
            }
            let uid = self
                .ids
                .allocate_many(network_ids(row.public.is_ender_dragon()));
            let old = row.public.uid;
            row.public.uid = uid;
            let row = self.seed_loaded_row(row);
            if let Some((_, reason)) = spawn
                && self.hooks.notify(
                    super::hooks::Subject::published(&row.public),
                    super::hooks::EntityEvent::Spawn(reason),
                )
            {
                continue;
            }
            if self.claim_row(&row.public) {
                fresh.insert(old, uid);
                accepted.push(row);
            }
        }
        for (old, data) in persistent_data {
            if let Some(&uid) = fresh.get(&old) {
                self.persistent_data.insert(uid, data);
            }
        }
        for row in &mut accepted {
            Self::finish_read_anger(row);
            relink_riding(row, &fresh);
        }
        accepted
    }

    /// 把盒子里的实体放回表里。调用方保证表里已经没有这个区块的实体。
    /// 不认识的实体类型不进表，只在 `take_chunk` 时原样带回盒子。
    /// 刚读盘的盒子按行的先后重新取号、取种子（[`ChunkEntities::from_parts`]）。
    ///
    /// Put a box back. Unknown types stay out of the table. A freshly decoded box
    /// takes new ids and seeds in row order.
    ///
    /// 返回刚读盘、带着 `RaidId` 的袭击者：调用方照官方
    /// `Raider.readAdditionalSaveData` 把它们登记回各自的袭击。在岛之间搬的活盒子
    /// 返回空表（名册里的号没变）。
    ///
    /// Returns the raiders just read from disk that carry a `RaidId`, so the
    /// caller can enter them in their raids again like vanilla
    /// `Raider.readAdditionalSaveData`. A live box moved between islands returns
    /// none (the rosters' ids are unchanged).
    pub fn insert_chunk(&mut self, mut entities: ChunkEntities) -> Vec<LoadedRaider> {
        let mut raiders = Vec::new();
        let transfer = entities.registration.take();
        if let Some((ids, _)) = &transfer {
            ids.update_handoffs(&entities.rows, false);
        }
        let same_dimension = transfer.as_ref().is_some_and(|(ids, dim)| {
            Arc::ptr_eq(&ids.dimensions, &self.ids.dimensions) && *dim == self.dimension
        });
        let mut rows = std::mem::take(&mut entities.rows);
        if entities.from_disk {
            let spawn = if self.hooks.mask & super::hooks::SPAWN != 0 {
                entities
                    .generated_start
                    .map(|i| (i, super::hooks::SpawnReason::Natural))
            } else {
                None
            };
            rows = self.load_rows(
                rows,
                false,
                spawn,
                std::mem::take(&mut entities.persistent_data),
            );
            raiders.extend(rows.iter().filter_map(LoadedRaider::of));
        }
        let mut orders = SectionOrders::new(rows.len());
        for row in rows {
            if !entities.from_disk && !same_dimension {
                if let Some((ids, dim)) = &transfer {
                    ids.identities(*dim)
                        .release(row.public.uuid, row.public.uid);
                }
                if !self.claim_row(&row.public) {
                    entities.persistent_data.remove(&row.public.uid);
                    continue;
                }
            }
            self.insert_row(row, orders.take());
        }
        self.persistent_data.append(&mut entities.persistent_data);
        self.preserved.append(&mut entities.preserved);
        raiders
    }

    /// 按区块把保留条目分给盒子。`Pos` 不合法或缺失的条目留在原表，
    /// 下一次仍会写回，不会丢数据。
    fn take_preserved(&mut self, chunk: ChunkPos) -> Vec<Tag> {
        let (taken, kept) = std::mem::take(&mut self.preserved)
            .into_iter()
            .partition(|tag| {
                let x = crate::archive::tag::vec3(tag, "Pos", [0.0; 3])[0];
                let z = crate::archive::tag::vec3(tag, "Pos", [0.0; 3])[2];
                chunk == ChunkPos::new(x.floor() as i32 >> 4, z.floor() as i32 >> 4)
            });
        self.preserved = kept;
        taken
    }
}

/// 一名刚读盘的袭击者和它存档里的袭击关系（`RaidId`、`Wave`、`PatrolLeader`）。
///
/// A raider just read from disk with its saved raid link (`RaidId`, `Wave`,
/// `PatrolLeader`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedRaider {
    pub uid: EntityUid,
    pub raid_id: i32,
    pub wave: i32,
    pub patrol_leader: bool,
}

impl LoadedRaider {
    fn of(row: &EntityRow) -> Option<Self> {
        let KindState::Mob(mob) = &row.state.kind else {
            return None;
        };
        Some(Self {
            uid: row.public.uid,
            raid_id: mob.raider.raid_id?,
            wave: mob.raider.wave,
            patrol_leader: mob.raider.patrol_leader,
        })
    }
}

/// 读盘的行重新取号以后，把它的 `vehicle` 和有序乘客名单从占位号
/// 换成新号。表里查不到的号指向这个盒子以外，按没有处理。
///
/// After rows read from disk take fresh ids, rewrite a row's `vehicle` and its
/// passenger list from placeholders to the fresh
/// ids. An id missing from the map points outside this box and is dropped.
fn relink_riding(row: &mut EntityRow, fresh: &BTreeMap<EntityUid, EntityUid>) {
    row.public.vehicle = row.public.vehicle.and_then(|uid| fresh.get(&uid).copied());
    if !row.public.passengers.is_empty() {
        let ids: Vec<_> = row
            .public
            .passengers
            .iter()
            .filter_map(|p| fresh.get(p).copied())
            .collect();
        row.public.passengers = ids.into();
    }
}

/// 保留条目所在的区块，按它的 `Pos`；缺失时按原点算，和 [`EntityStore::take_chunk`] 一致。
fn preserved_chunk(tag: &Tag) -> ChunkPos {
    let [x, _, z] = crate::archive::tag::vec3(tag, "Pos", [0.0; 3]);
    ChunkPos::new(x.floor() as i32 >> 4, z.floor() as i32 >> 4)
}

type SectionRange = ((i32, i32, i32), (i32, i32, i32));

/// [`EntityStore::for_each_grid_section_in`] 的访问回调：段键和这一段登记的行。
///
/// The visitor of [`EntityStore::for_each_grid_section_in`]: a section key and its rows.
type GridSectionVisit<'a> = dyn FnMut(&(i32, i32, i32), &[usize]) + 'a;

/// 段 `key` 在段盒子 `first..=last` 里（三个轴都是闭区间）。
fn in_section_box(key: (i32, i32, i32), first: (i32, i32, i32), last: (i32, i32, i32)) -> bool {
    (first.0..=last.0).contains(&key.0)
        && (first.1..=last.1).contains(&key.1)
        && (first.2..=last.2).contains(&key.2)
}

#[cfg(test)]
thread_local! {
    /// 测试专用：这条线程上空间索引一共取出了多少行（同一实体登记在几段就算几次）。
    ///
    /// Test only: how many rows this thread has taken out of the spatial index
    /// (an entity registered in several sections counts once per section).
    static GRID_ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 记下空间索引取出了几行；只有测试构建计数。
///
/// Count rows taken out of the spatial index; only test builds count.
#[inline]
fn note_grid_rows_read(count: usize) {
    #[cfg(test)]
    GRID_ROWS_READ.with(|read| read.set(read.get() + count));
    #[cfg(not(test))]
    let _ = count;
}

/// 与玩家共享的入段序号。只在加入或跨段时取号，不占用实体编号。
/// Allocate a shared order only on admission or a section change, without consuming entity ids.
pub fn next_section_order() -> u64 {
    SECTION_ORDER.fetch_add(1, Ordering::Relaxed)
}

static SECTION_ORDER: AtomicU64 = AtomicU64::new(1);

/// 一批发布或读入独占本岛，不会夹入玩家移动。首次有实体进段时才取一段连续序号，
/// 余号不跨批保留，否则下次发布可能排在两批之间进来的玩家前面。
/// Publication and load batches own the island exclusively. Reserve consecutive numbers
/// on first entry and leave unused ones behind so later player moves stay in order.
pub(crate) struct SectionOrders {
    next: u64,
    left: u64,
    count: u64,
}

impl SectionOrders {
    pub(crate) fn new(rows: usize) -> Self {
        Self {
            next: 0,
            left: 0,
            count: rows.clamp(1, 65536) as u64,
        }
    }

    fn take(&mut self) -> u64 {
        if self.left == 0 {
            self.next = SECTION_ORDER.fetch_add(self.count, Ordering::Relaxed);
            self.left = self.count;
        }
        let order = self.next;
        self.left -= 1;
        self.next = self.next.wrapping_add(1);
        order
    }
}

/// 实体脚下方块所在段的排序键。 / The section order key of the entity's feet.
pub fn home_section_key(position: Vec3) -> i64 {
    let block = BlockPos::containing(position);
    section_key((block.x >> 4, block.y >> 4, block.z >> 4))
}

/// `SectionPos.asLong(x, y, z)`：`x << 42 | z << 20 | y`（各轴按官方位宽掩码）。
pub(crate) fn section_key((x, y, z): (i32, i32, i32)) -> i64 {
    ((i64::from(x) & 0x3F_FFFF) << 42)
        | ((i64::from(z) & 0x3F_FFFF) << 20)
        | (i64::from(y) & 0xF_FFFF)
}

pub(crate) fn section_range(area: &Aabb) -> ((i32, i32, i32), (i32, i32, i32)) {
    (
        (
            (area.min_x.floor() as i32).div_euclid(SECTION_SIZE),
            (area.min_y.floor() as i32).div_euclid(SECTION_SIZE),
            (area.min_z.floor() as i32).div_euclid(SECTION_SIZE),
        ),
        (
            (area.max_x.floor() as i32).div_euclid(SECTION_SIZE),
            (area.max_y.floor() as i32).div_euclid(SECTION_SIZE),
            (area.max_z.floor() as i32).div_euclid(SECTION_SIZE),
        ),
    )
}

/// 每根轴上往两边最多登记几段，盖得住体型属性放到最大的任何生物（巨人高 192 格）。
///
/// Sections indexed to each side per axis, enough for any mob at the largest scale (a giant is
/// 192 blocks tall).
const INDEX_REACH: i32 = 12;

/// 实体登记进空间索引的段：碰撞箱盖到的，太大的只取脚下周围那些。交互实体的宽高没有上限，
/// 照着登记一条命令就能吃光内存；官方也只在实体所在段附近找得到它
/// （`EntitySectionStorage.forEachAccessibleNonEmptySection`）。
///
/// The sections an entity is indexed in: those its box covers, or only the ones around its feet
/// when it is huge. An interaction's size is unbounded, so indexing all of it lets one command
/// exhaust memory; vanilla likewise finds an entity only near its home section
/// (`EntitySectionStorage.forEachAccessibleNonEmptySection`).
#[inline]
fn indexed_range(bounds: &Aabb) -> SectionRange {
    let (first, last) = section_range(bounds);
    // 每个实体每刻要算几遍，三根轴合成一次比较：都不到 16 段，或起来也不到。
    // Worked out several times per entity and tick, so one comparison covers all three axes: when
    // each is under 16 sections, so are their bits together.
    let spans = (last.0 - first.0) | (last.1 - first.1) | (last.2 - first.2);
    if (0..16).contains(&spans) {
        (first, last)
    } else {
        clamped_range((first, last))
    }
}

#[cold]
fn clamped_range((mut first, mut last): SectionRange) -> SectionRange {
    let around = |low: &mut i32, high: &mut i32| {
        if *high - *low > INDEX_REACH * 2 {
            let middle = *low + (*high - *low) / 2;
            (*low, *high) = (middle - INDEX_REACH, middle + INDEX_REACH);
        }
    };
    around(&mut first.0, &mut last.0);
    around(&mut first.2, &mut last.2);
    last.1 = last.1.min(first.1 + INDEX_REACH * 2);
    (first, last)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::state::BlockState;

    #[test]
    fn is_pickable_follows_the_vanilla_overrides() {
        use mc_bamboo_data::registries::entity_type as ids;
        let mut store = EntityStore::new();
        let at = Vec3::new(0.5, 64.0, 0.5);
        // `Entity.isPickable()` 默认假；船、下落方块、TNT 覆写为真。
        for entity in [
            Entity::boat(ids::OAK_BOAT, at),
            Entity::boat(ids::OAK_CHEST_BOAT, at),
            Entity::falling_block(BlockPos::new(0, 64, 0), BlockState(blocks::STONE)),
            Entity::primed_tnt(at, 0.0),
        ] {
            let uid = store.spawn(entity);
            assert!(store.public_at(uid).unwrap().is_pickable());
        }
        // 掉落物、经验球继承基类默认，不可被选取。
        for entity in [
            Entity::ground_item(at, ItemStack::new(1, 1)),
            Entity::experience_orb(at, 1),
        ] {
            let uid = store.spawn(entity);
            assert!(!store.public_at(uid).unwrap().is_pickable());
        }
    }

    #[test]
    fn a_row_survives_a_split_and_join_round_trip() {
        for entity in [
            Entity::falling_block(BlockPos::new(1, 2, 3), BlockState(blocks::STONE)),
            Entity::primed_tnt(Vec3::new(0.5, 64.0, 0.5), 0.25),
            Entity::ground_item(Vec3::new(0.5, 64.0, 0.5), ItemStack::new(7, 3)),
        ] {
            let mut original = entity;
            original.id = 42;
            original.position = Vec3::new(1.25, 70.5, -3.75);
            original.delta = Vec3::new(0.1, -0.2, 0.3);
            original.tick_count = 17;
            original.remaining_fire_ticks = 5;
            assert_eq!(original.clone().split().into_entity(), original);
        }
    }

    #[test]
    fn piston_publication_reserves_once_and_leaves_unused_orders_behind() {
        let mut store = EntityStore::new();
        let ids = [0.5, 1.5, 2.5].map(|x| store.spawn(item_at(x)));
        let publish = |store: &mut EntityStore, id, x, orders: &mut SectionOrders| {
            let mut entity = store.get(id).unwrap();
            entity.position.x = x;
            store.publish_entity(store.index[&id], entity, orders);
        };
        let mut batch = SectionOrders::new(ids.len());
        publish(&mut store, ids[0], 0.75, &mut batch);
        assert_eq!(batch.left, 0);
        publish(&mut store, ids[1], 17.5, &mut batch);
        let elsewhere = next_section_order();
        publish(&mut store, ids[2], 18.5, &mut batch);
        assert_eq!(store.section_order(ids[2]), store.section_order(ids[1]) + 1);
        assert!(store.section_order(ids[2]) < elsewhere);
        assert_eq!(batch.left, 1);
        let player = next_section_order();
        publish(&mut store, ids[0], 16.5, &mut SectionOrders::new(3));
        assert!(store.section_order(ids[0]) > player);
    }

    #[test]
    fn piston_section_order_only_changes_on_entry_and_survives_island_transfer() {
        let mut store = EntityStore::new();
        let at = Vec3::new(0.1, 64.0, 0.5);
        let [a, b] =
            [1, 2].map(|count| store.spawn(Entity::ground_item(at, ItemStack::new(1, count))));
        let first = store.section_order(a);
        assert!(first < store.section_order(b));
        store.with_mut(a, |e| e.position.x = 0.5);
        let entity = store.take(a).unwrap();
        store.put(entity);
        assert_eq!(store.section_order(a), first);

        for y in [63.999, 64.0] {
            let mut entity = store.take(a).unwrap();
            entity.position.y = y;
            store.put(entity);
        }
        assert!(store.section_order(b) < store.section_order(a));
        for x in [-0.1, 0.1] {
            let mut entity = store.get(b).unwrap();
            entity.position.x = x;
            store.publish_entity(store.index[&b], entity, &mut SectionOrders::new(1));
        }
        assert!(store.section_order(a) < store.section_order(b));
        for z in [16.0, 0.5] {
            store.with_mut(a, |e| e.position.z = z);
        }
        let order = [store.section_order(a), store.section_order(b)];
        assert!(order[0] > order[1]);
        let split = store
            .split_off(&BTreeSet::from([ChunkPos::new(0, 0)]), 7)
            .unwrap();
        assert_eq!([split.section_order(a), split.section_order(b)], order);
        store.absorb(split);
        assert_eq!([store.section_order(a), store.section_order(b)], order);
        assert_eq!(store.ids(), [a, b]);
    }

    #[test]
    fn ids_and_queries_follow_uid_order() {
        let mut store = EntityStore::new();
        let first = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let second = store.spawn(Entity::ground_item(
            Vec3::new(0.6, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        assert_eq!(store.ids(), [first, second]);
        let mut seen = Vec::new();
        store.for_each_in(Aabb::new(0.0, 63.0, 0.0, 2.0, 66.0, 2.0), &mut |public| {
            seen.push(public.uid)
        });
        assert_eq!(seen, [first, second]);
    }

    #[test]
    fn a_query_finds_an_entity_whose_box_spans_a_section_boundary() {
        let mut store = EntityStore::new();
        // 原点在 (15.9, 64, 0.5)，物品盒子跨 x=16 的段界。
        let uid = store.spawn(Entity::ground_item(
            Vec3::new(15.9, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        store.with_mut(uid, |entity| entity.position.x = 16.1);
        let mut seen = Vec::new();
        store.for_each_in(Aabb::new(15.5, 63.0, 0.0, 16.5, 66.0, 2.0), &mut |public| {
            seen.push(public.uid)
        });
        assert_eq!(seen, [uid]);
    }

    #[test]
    fn push_candidates_reuse_the_feet_block_until_the_entity_changes_cell() {
        use std::cell::Cell;
        let mut store = EntityStore::new();
        let uid = store.spawn(Entity::cow(Vec3::new(0.5, 64.0, 0.5)));
        let reads = Cell::new(0);
        let pushable = |store: &EntityStore, ticking| {
            let public = store.public_at(uid).unwrap();
            let KindPublic::Mob(mob) = &public.kind else {
                unreachable!()
            };
            mob.pushable_at(
                public.block_position(),
                false,
                || ticking,
                |pos| {
                    reads.set(reads.get() + 1);
                    if pos.x == 0 {
                        BlockState(mc_bamboo_data::blocks::VINE)
                    } else {
                        BlockState::AIR
                    }
                },
            )
        };
        assert!(!pushable(&store, false));
        assert_eq!(reads.get(), 0);
        for _ in 0..10 {
            assert!(!pushable(&store, true));
        }
        store.with_mut(uid, |entity| entity.position.x = 0.9);
        assert!(!pushable(&store, true));
        assert_eq!(reads.get(), 1);
        store.with_mut(uid, |entity| entity.position.x = 1.1);
        assert!(pushable(&store, true));
        assert_eq!(reads.get(), 2);
    }

    fn home_section_uids(store: &EntityStore, area: Aabb, types: Option<&[i32]>) -> Vec<EntityUid> {
        let mut seen = Vec::new();
        store.for_each_row_by_home_section(area, types, &mut |row| seen.push(row.public.uid));
        seen
    }

    /// 官方的段顺序：段 x 升序；同一个 x 里按 `SectionPos.asLong` 升序，负的 z、负的 y
    /// 排在正的后面；同一段里按 uid。和 uid 顺序明显不同。
    ///
    /// Vanilla section order: section x ascending, then `SectionPos.asLong` within one x
    /// (negative z and negative y after positive), uid within a section. Clearly not
    /// uid order.
    #[test]
    fn home_section_order_follows_the_vanilla_section_walk() {
        let mut store = EntityStore::new();
        let item =
            |x: f64, y: f64, z: f64| Entity::ground_item(Vec3::new(x, y, z), ItemStack::new(1, 1));
        let a = store.spawn(item(20.5, 64.0, 0.5)); // 段 (1, 4, 0)
        let c = store.spawn(item(5.5, 64.0, -3.5)); // 段 (0, 4, -1)
        let g = store.spawn(item(6.5, 64.0, 3.5)); // 段 (0, 4, 0)
        let d = store.spawn(item(5.5, 64.0, 3.5)); // 段 (0, 4, 0)
        let f = store.spawn(item(5.5, -3.0, 3.5)); // 段 (0, -1, 0)
        let e = store.spawn(item(5.5, 60.0, 3.5)); // 段 (0, 3, 0)
        let b = store.spawn(item(-3.5, 64.0, 0.5)); // 段 (-1, 4, 0)
        let area = Aabb::new(-8.0, -8.0, -8.0, 24.0, 72.0, 8.0);
        assert_eq!(home_section_uids(&store, area, None), [b, e, g, d, f, c, a]);
        let mut by_uid = Vec::new();
        store.for_each_in(area, &mut |public| by_uid.push(public.uid));
        assert_eq!(by_uid, [a, c, g, d, f, e, b]);
    }

    /// 跨段的实体只访问一次；所在段在官方段范围外的特大实体（脚底比查询盒低 4 格以上的
    /// 巨人）碰撞箱再相交也不访问；类型筛选照常。
    ///
    /// An entity spanning sections is visited once; an oversized entity whose home
    /// section is outside the vanilla range (a giant whose feet are more than 4 blocks
    /// below the query box) is skipped even though its box meets the area; the type
    /// filter applies as usual.
    #[test]
    fn home_section_query_visits_each_entity_once_within_the_vanilla_range() {
        let mut store = EntityStore::new();
        let straddling = store.spawn(Entity::ground_item(
            Vec3::new(15.95, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let area = Aabb::new(15.5, 63.0, 0.0, 16.5, 66.0, 2.0);
        assert_eq!(home_section_uids(&store, area, None), [straddling]);

        let giant = store.spawn(Entity::by_mob_type(
            super::super::mob::MobType::Giant,
            Vec3::new(0.5, 9.0, 0.5),
        ));
        // 碰撞箱 y 9..21。查询盒 y 20..21：官方从段 y = floor(16) >> 4 = 1 起扫，巨人在段 0。
        // Box y 9..21. Query y 20..21: vanilla scans from section y floor(16) >> 4 = 1,
        // the giant lives in section 0.
        let high = Aabb::new(0.0, 20.0, 0.0, 1.0, 21.0, 1.0);
        let mut in_box = Vec::new();
        store.for_each_in(high, &mut |public| in_box.push(public.uid));
        assert_eq!(in_box, [giant]);
        assert!(home_section_uids(&store, high, None).is_empty());
        // 查询盒 y 13..14：段范围从 floor(9) >> 4 = 0 起，巨人在里面。
        // Query y 13..14: the range starts at floor(9) >> 4 = 0 and holds the giant.
        let low = Aabb::new(0.0, 13.0, 0.0, 1.0, 14.0, 1.0);
        assert_eq!(home_section_uids(&store, low, None), [giant]);
        let items = [mc_bamboo_data::registries::entity_type::ITEM];
        assert!(home_section_uids(&store, low, Some(&items)).is_empty());

        // 另一个巨人站在段 x = 1（x 14.7..18.3）；查询盒 x 到 15.5 为止，段 x = 0，
        // 官方外扩 2 格到 floor(17.5) >> 4 = 1，所以扫得到它。
        // Another giant stands in section x = 1 (x 14.7..18.3); the query box ends at
        // x 15.5, section 0, and the 2-block margin reaches floor(17.5) >> 4 = 1.
        let east = store.spawn(Entity::by_mob_type(
            super::super::mob::MobType::Giant,
            Vec3::new(16.5, 40.0, 0.5),
        ));
        let west_of_it = Aabb::new(0.0, 41.0, 0.0, 15.5, 42.0, 1.0);
        assert_eq!(home_section_uids(&store, west_of_it, None), [east]);
    }

    #[test]
    fn public_lookup_checks_reused_rows_and_colliding_hints() {
        let mut store = EntityStore::new();
        let item = || Entity::ground_item(Vec3::new(0.5, 64.0, 0.5), ItemStack::new(1, 1));
        let ids: Vec<_> = (0..64).map(|_| store.spawn(item())).collect();
        let first = ids[0];
        let removed = ids[1];
        assert_eq!(store.row_hints.len(), 64);
        let held = store.take(first).unwrap();
        assert!(store.public_at(first).is_none());
        store.put(held);
        store.take_row(removed).unwrap();
        let next = store.spawn(item());
        assert_eq!(next - first, 64);
        assert_eq!(store.public_at(first).unwrap().uid, first);
        assert_eq!(store.public_at(next).unwrap().uid, next);
        assert!(store.public_at(removed).is_none());
        for uid in [i32::MIN, -1, i32::MAX] {
            assert!(store.public_at(uid).is_none());
        }
        for &uid in &ids[2..] {
            assert_eq!(store.public_at(uid).unwrap().uid, uid);
        }
    }

    #[test]
    fn borrowed_ids_are_hidden_from_every_tick_list_and_second_removal() {
        let mut store = EntityStore::new();
        let ids: Vec<_> = (0..40)
            .map(|_| store.spawn(Entity::cow(Vec3::default())))
            .collect();
        store.begin_tick();
        let mut borrowed = Vec::new();
        for &uid in &ids {
            borrowed.push(store.take(uid).unwrap());
            assert!(store.take(uid).is_none());
            assert!(store.row_of(uid).is_none());
            assert!(store.take_row(uid).is_none());
            store.remove(uid);
            assert_eq!(store.len(), ids.len() - borrowed.len());
            assert_eq!(store.ids(), ids[borrowed.len()..]);
            assert_eq!(store.tick_rows().0, ids[borrowed.len()..]);
        }
        assert!(store.is_empty());
        for entity in borrowed.into_iter().rev().skip(1) {
            store.put(entity);
        }
        store.end_tick();
        assert_eq!(store.ids(), ids[..39]);
        assert!(store.row_of(ids[39]).is_none());
    }

    #[test]
    fn checked_out_grid_rows_do_not_consume_limits_or_survive_departure() {
        let mut store = EntityStore::new();
        let at = Vec3::new(15.9, 65.0, 0.5);
        let first = store.spawn(Entity::cow(at));
        let next = store.spawn(Entity::cow(at));
        let area = Aabb::new(15.0, 64.0, 0.0, 17.0, 68.0, 1.0);
        store.begin_tick();
        let mut moved = store.take(first).unwrap();
        let mut found = Vec::new();
        store.for_each_in_limited(area, 1, &mut |e| {
            found.push(e.uid);
            true
        });
        assert_eq!(found, [next]);
        assert_eq!(store.grid_rows_in(area).len(), 1);
        moved.position.x = -33.0;
        store.put(moved);
        let away = store.public_at(first).unwrap().bounding_box();
        assert_eq!(store.grid_rows_in(away).len(), 1);
        let departed = store.take(next).unwrap();
        store.depart_taken(&departed);
        assert!(store.grid_rows_in(area).is_empty());
        store.take(first).unwrap();
        store.end_tick();
        store.spawn(Entity::cow(Vec3::new(80.0, 64.0, 0.0)));
        assert!(store.grid_rows_in(area).is_empty());
        assert!(store.grid_rows_in(away).is_empty());
    }

    #[test]
    fn a_taken_row_is_invisible_until_it_is_put_back() {
        let mut store = EntityStore::new();
        let uid = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let entity = store.take(uid).unwrap();
        assert!(store.public_at(uid).is_none());
        store.put(entity);
        assert_eq!(store.public_at(uid).map(|public| public.uid), Some(uid));
    }

    /// 精确模式里被 `discard` 的实体 `take` 出去后不再 `put` 回来；`end_tick`
    /// 必须把这些借用行回收，否则 `taken` 永远非空、`ready_to_move_chunks`
    /// 永远为假，所有区块收回都会卡在 "not ready"。
    ///
    /// In the precise driver a discarded entity is taken out and never put back;
    /// `end_tick` must release those borrowed rows or `ready_to_move_chunks`
    /// stays false forever and every chunk reclaim stalls.
    #[test]
    fn discarded_entities_do_not_leave_borrowed_rows_at_tick_end() {
        let mut store = EntityStore::new();
        let kept = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let discarded = store.spawn(Entity::ground_item(
            Vec3::new(40.5, 64.0, 40.5),
            ItemStack::new(2, 1),
        ));
        assert!(store.ready_to_move_chunks());

        store.begin_tick();
        let alive = store.take(kept).unwrap();
        let gone = store.take(discarded).unwrap();
        assert!(!store.ready_to_move_chunks(), "借出去的实体还没放回");
        store.put(alive);
        // 这一拍被 discard：既不 put 也不 remove，和 World::tick_entities 一致。
        // Discarded this tick: neither put back nor removed, like World::tick_entities.
        drop(gone);
        store.end_tick();

        assert!(
            store.ready_to_move_chunks(),
            "被丢弃的实体不能让 ready_to_move_chunks 永远为假"
        );
        assert!(store.public_at(discarded).is_none(), "丢弃的实体不在表里");
        assert_eq!(store.public_at(kept).map(|public| public.uid), Some(kept));
    }

    /// 这一刻被丢弃的行在刻末按 uid 升序交还槽位，和取出的先后无关；之后生成的实体从
    /// 最后交还的槽位开始复用。
    ///
    /// Rows discarded during a tick release their slots in ascending uid order at the
    /// end of the tick, whatever order they were checked out in. Later spawns reuse
    /// the slot released last first.
    #[test]
    fn discarded_rows_release_their_slots_in_uid_order() {
        let mut store = EntityStore::new();
        let item = |index: i32| {
            Entity::ground_item(
                Vec3::new(f64::from(index) + 0.5, 64.0, 0.5),
                ItemStack::new(1, 1),
            )
        };
        let uids: Vec<EntityUid> = (0..48).map(|index| store.spawn(item(index))).collect();
        let rows: Vec<usize> = uids.iter().map(|&uid| store.row_of(uid).unwrap()).collect();
        store.begin_tick();
        // 打乱取出的先后，其中三个放回。
        // Check out in a scrambled order and return three of them.
        let mut returned = Vec::new();
        for step in 0..48 {
            let index = (step * 29 + 7) % 48;
            let entity = store.take(uids[index]).unwrap();
            if index % 16 == 5 {
                returned.push(index);
                store.put(entity);
            }
        }
        store.end_tick();
        assert_eq!(store.len(), returned.len());
        let expected: Vec<usize> = (0..48)
            .rev()
            .filter(|index| !returned.contains(index))
            .map(|index| rows[index])
            .collect();
        let reused: Vec<usize> = expected
            .iter()
            .map(|_| {
                let uid = store.spawn(item(100));
                store.row_of(uid).unwrap()
            })
            .collect();
        assert_eq!(reused, expected);
    }

    /// 有方块实体关注的段里，取出再放回的实体只在碰撞箱或物品堆变了时报一次位置事件，
    /// 报的是新碰撞箱；取出后离场的报取出时的旧碰撞箱。没人关注时什么都不报。
    ///
    /// In a watched section a checked-out entity reports one wake event on return only
    /// when its box or stack changed, with the new box. One that departs while checked
    /// out reports the box it had at checkout. Nothing is reported with no watcher.
    #[test]
    fn checked_out_rows_wake_watchers_only_when_they_change() {
        let mut store = EntityStore::new();
        let still = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 4),
        ));
        let mover = store.spawn(Entity::ground_item(
            Vec3::new(2.5, 64.0, 0.5),
            ItemStack::new(1, 4),
        ));
        let shrinking = store.spawn(Entity::ground_item(
            Vec3::new(4.5, 64.0, 0.5),
            ItemStack::new(1, 4),
        ));
        let leaving = store.spawn(Entity::ground_item(
            Vec3::new(6.5, 64.0, 0.5),
            ItemStack::new(1, 4),
        ));
        let cycle = |store: &mut EntityStore| {
            store.begin_tick();
            let entity = store.take(still).unwrap();
            store.put(entity);
            let unchanged = store.take_wake_events();
            let mut entity = store.take(mover).unwrap();
            entity.position.x += 0.25;
            let moved_box = entity.bounding_box();
            store.put(entity);
            let moved = store.take_wake_events();
            let mut entity = store.take(shrinking).unwrap();
            let EntityKind::Item(item) = &mut entity.kind else {
                unreachable!()
            };
            item.stack.count -= 1;
            let shrunk_box = entity.bounding_box();
            store.put(entity);
            let shrunk = store.take_wake_events();
            store.end_tick();
            (unchanged, (moved, moved_box), (shrunk, shrunk_box))
        };
        let (unchanged, (moved, _), (shrunk, _)) = cycle(&mut store);
        assert!(unchanged.is_empty() && moved.is_empty() && shrunk.is_empty());

        store.set_watched_sections(HashSet::from([(0, 4, 0)]));
        let (unchanged, (moved, moved_box), (shrunk, shrunk_box)) = cycle(&mut store);
        assert!(unchanged.is_empty(), "没变的实体不吵醒方块实体");
        assert_eq!(moved, [moved_box]);
        assert_eq!(shrunk, [shrunk_box]);

        store.begin_tick();
        let mut entity = store.take(leaving).unwrap();
        let old_box = entity.bounding_box();
        entity.position.x += 0.25;
        entity.discard();
        store.depart_taken(&entity);
        assert_eq!(store.take_wake_events(), [old_box]);
        store.end_tick();
        assert!(store.take_wake_events().is_empty());
        assert!(store.sub_index_matches());
    }

    /// 工作站戳只在某一行成为持有工作站的活村民，或者这样的一行换了工作站、职业时换；
    /// 整行修改、取出放回、并行发布、整行替换和新行入表都照这个规则。别的改动、别的实体
    /// 和丢掉工作站都不换。克隆出来的表和新表各有各的值。
    ///
    /// The job-site stamp renews only when a row becomes a live villager holding a job
    /// site, or such a row changes its job site or profession. Whole-row edits, checkout
    /// and return, parallel publishing, row replacement and arriving rows all follow
    /// that rule. Other edits, other entities and losing the job site keep it. A cloned
    /// table and a new table get values of their own.
    #[test]
    fn the_job_site_stamp_renews_only_when_a_job_holder_appears_or_changes() {
        use crate::entity::mob::{
            MobType,
            brain::memory::{MemoryType, MemoryValue},
        };
        use mc_bamboo_protocol::components::value::GlobalPos;

        fn set_job(entity: &mut Entity, x: Option<i32>) {
            let value = x.map(|x| {
                MemoryValue::GlobalPos(GlobalPos {
                    dimension: "minecraft:overworld".to_owned(),
                    pos: BlockPos::new(x, 64, 0),
                })
            });
            entity.with_mob(|_, mob| {
                let brain = mob.brain.as_mut().expect("村民有大脑");
                brain.memories.set_or_erase(MemoryType::JobSite, value);
            });
        }
        fn villager(x: f64, job: Option<i32>) -> Entity {
            let mut entity = Entity::by_mob_type(MobType::Villager, Vec3::new(x, 64.0, 0.5));
            set_job(&mut entity, job);
            entity
        }
        /// 做一步，核对戳换没换。 / Run one step and check whether the stamp renewed.
        #[track_caller]
        fn step<R>(
            store: &mut EntityStore,
            renews: bool,
            what: &str,
            run: impl FnOnce(&mut EntityStore) -> R,
        ) -> R {
            let before = store.job_site_stamp();
            let result = run(store);
            assert_eq!(store.job_site_stamp() != before, renews, "{what}");
            result
        }

        let mut store = EntityStore::new();
        assert_ne!(store.job_site_stamp(), EntityStore::new().job_site_stamp());
        assert_ne!(store.job_site_stamp(), store.clone().job_site_stamp());

        let idle = step(
            &mut store,
            false,
            "没有工作站的村民入表",
            |store| store.spawn(villager(0.5, None)),
        );
        let cow = step(&mut store, false, "牛入表", |store| {
            store.spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(2.5, 64.0, 0.5)))
        });
        let worker = step(&mut store, true, "有工作站的村民入表", |store| {
            store.spawn(villager(4.5, Some(1)))
        });

        // 整行修改。 / Whole-row edits.
        step(
            &mut store,
            false,
            "没有工作站的村民挪位置",
            |store| {
                store.with_mut(idle, |entity| entity.position.x += 0.25);
            },
        );
        step(&mut store, false, "牛挪位置", |store| {
            store.with_mut(cow, |entity| entity.position.x += 0.25);
        });
        step(&mut store, true, "记下工作站", |store| {
            store.with_mut(idle, |entity| set_job(entity, Some(2)));
        });
        step(&mut store, false, "持有者挪位置", |store| {
            store.with_mut(idle, |entity| entity.position.x += 0.25);
        });
        step(&mut store, false, "原样再记一遍", |store| {
            store.with_mut(idle, |entity| set_job(entity, Some(2)));
        });
        step(&mut store, true, "换工作站", |store| {
            store.with_mut(idle, |entity| set_job(entity, Some(3)));
        });
        step(&mut store, true, "换职业", |store| {
            store.with_mut(idle, |entity| {
                entity.with_mob(|_, mob| mob.villager.profession += 1);
            });
        });
        step(&mut store, false, "只涨经验", |store| {
            store.with_mut(idle, |entity| {
                entity.with_mob(|_, mob| mob.villager.xp += 5);
            });
        });
        step(&mut store, false, "血量归零", |store| {
            store.with_mut(idle, |entity| {
                entity.with_mob(|_, mob| mob.health = 0.0);
            });
        });
        step(&mut store, true, "血量恢复", |store| {
            store.with_mut(idle, |entity| {
                entity.with_mob(|_, mob| mob.health = 20.0);
            });
        });
        step(&mut store, false, "丢掉工作站", |store| {
            store.with_mut(idle, |entity| set_job(entity, None));
        });

        // 取出放回。 / Checkout and return.
        store.begin_tick();
        step(&mut store, false, "原样取出放回", |store| {
            let entity = store.take(worker).unwrap();
            store.put(entity);
        });
        step(&mut store, true, "取出期间换工作站", |store| {
            let mut entity = store.take(worker).unwrap();
            set_job(&mut entity, Some(5));
            store.put(entity);
        });
        step(&mut store, false, "取出期间丢掉工作站", |store| {
            let mut entity = store.take(worker).unwrap();
            set_job(&mut entity, None);
            store.put(entity);
        });
        step(&mut store, true, "取出期间记下工作站", |store| {
            let mut entity = store.take(worker).unwrap();
            set_job(&mut entity, Some(5));
            store.put(entity);
        });
        store.end_tick();

        // 并行发布。 / Parallel publishing.
        let row = store.row_of(worker).unwrap();
        step(&mut store, false, "原样发布", |store| {
            let entity = store.get(worker).unwrap();
            store.publish_entity(row, entity, &mut SectionOrders::new(1));
        });
        step(&mut store, true, "发布时换了工作站", |store| {
            let mut entity = store.get(worker).unwrap();
            set_job(&mut entity, Some(6));
            store.publish_entity(row, entity, &mut SectionOrders::new(1));
        });
        step(&mut store, false, "原样整行替换", |store| {
            let entry = store.get(worker).unwrap().split();
            store.publish_rows(&[row], vec![entry.public], vec![entry.state]);
        });
        step(&mut store, true, "整行替换时换了工作站", |store| {
            let mut entity = store.get(worker).unwrap();
            set_job(&mut entity, Some(7));
            let entry = entity.split();
            store.publish_rows(&[row], vec![entry.public], vec![entry.state]);
        });

        // 整行离表再入表。 / A row leaving and arriving again.
        step(&mut store, true, "持有者再入表", |store| {
            let entry = store.take_row(worker).unwrap();
            store.insert_row_preserving(entry);
        });
        step(&mut store, false, "牛再入表", |store| {
            let entry = store.take_row(cow).unwrap();
            store.insert_row_preserving(entry);
        });
        assert!(store.sub_index_matches());
    }

    /// 一刻中途生成的实体当场入表：按位置、按 uid、按 UUID 都找得到，也改得到，和官方
    /// `addFreshEntity` 一样。一刻开头拍好的 tick 名单里没有它，这一刻不 tick。
    ///
    /// An entity spawned mid-tick enters the table at once: found by box, uid and
    /// UUID and editable, like vanilla `addFreshEntity`. The tick list taken at
    /// the start of the tick does not have it, so it does not tick this time.
    #[test]
    fn an_entity_spawned_mid_tick_is_visible_at_once() {
        let mut store = EntityStore::new();
        let old = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        store.begin_tick();
        let (listed, _) = store.tick_rows();
        let uid = store.spawn(Entity::ground_item(
            Vec3::new(1.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let uuid = store.public_at(uid).expect("生成当场入表").uuid;
        let mut seen = Vec::new();
        store.for_each_in(Aabb::new(-2.0, 60.0, -2.0, 3.0, 70.0, 3.0), &mut |public| {
            seen.push(public.uid)
        });
        assert_eq!(seen, [old, uid], "范围查询当场看得见");
        assert_eq!(store.uid_by_uuid(&uuid), Some(uid));
        assert_eq!(store.with_mut(uid, |entity| entity.id), Some(uid));
        assert_eq!(listed, [old], "开头拍好的名单里没有它");
        assert!(!store.ready_to_move_chunks(), "tick 中途照旧不能搬区块");
        store.end_tick();
        assert_eq!(store.ids(), [old, uid]);
        assert!(store.ready_to_move_chunks());
        assert!(store.sub_index_matches());
    }

    #[test]
    fn exact_tick_list_matches_rows_and_idle_decor_chunks() {
        use mc_bamboo_data::registries::entity_type;

        let mut store = EntityStore::new();
        let at = Vec3::new(17.0, 64.0, 0.0);
        let cow = store.spawn(Entity::cow(at));
        for x in [17.0, -1.0, 17.5] {
            store.spawn(Entity::decor(entity_type::MARKER, Vec3::new(x, 64.0, 0.0)).unwrap());
        }
        let rider = store.spawn(Entity::decor(entity_type::TEXT_DISPLAY, at).unwrap());
        store.with_mut(rider, |entity| entity.vehicle = Some(cow));
        store.begin_tick();
        let (entries, chunks) = store.exact_tick_list();
        let uids: Vec<_> = entries.iter().map(|&(uid, _)| uid).collect();
        assert_eq!(
            entries
                .iter()
                .map(|&(_, row)| row as usize)
                .collect::<Vec<_>>(),
            store.tick_rows().1
        );
        assert_eq!(uids, [cow, rider]);
        assert_eq!(uids, store.tick_rows().0);
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks.into_iter().collect::<Vec<_>>(),
            store.idle_decor_chunks()
        );
        let taken = store.take(cow).unwrap();
        assert_eq!(
            store.exact_tick_list().0,
            [(rider, store.row_of(rider).unwrap() as u32)]
        );
        store.put(taken);
        store.end_tick();
    }

    #[test]
    fn a_snapshot_publishes_back_unchanged() {
        let mut store = EntityStore::new();
        let first = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let second = store.spawn(Entity::falling_block(
            BlockPos::new(1, 64, 1),
            BlockState(blocks::SAND),
        ));
        let before: Vec<_> = store.iter().collect();
        let (uids, rows) = store.tick_rows();
        assert_eq!(uids, [first, second]);
        let mut public: Vec<_> = rows
            .iter()
            .map(|&row| store.row_at(row).unwrap().public.clone())
            .collect();
        let state: Vec<_> = rows
            .iter()
            .map(|&row| store.row_at(row).unwrap().state.clone())
            .collect();
        public[0].position.x += 1.0;
        store.publish_rows(&rows, public, state);
        let after: Vec<_> = store.iter().collect();
        assert_eq!(store.ids(), [first, second]);
        assert_ne!(before, after);
        assert_eq!(after[0].position.x, 1.5);
    }

    #[test]
    fn a_chunk_moves_out_and_back_at_tick_boundaries() {
        let mut store = EntityStore::new();
        let here = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let elsewhere = store.spawn(Entity::ground_item(
            Vec3::new(40.5, 64.0, 0.5),
            ItemStack::new(2, 1),
        ));
        let boxed = store.take_chunk(ChunkPos::new(0, 0)).unwrap();
        assert_eq!(store.ids(), [elsewhere]);
        store.insert_chunk(boxed);
        assert_eq!(store.ids(), [here, elsewhere]);
        store.begin_tick();
        assert!(store.take_chunk(ChunkPos::new(0, 0)).is_err());
        store.end_tick();
    }

    /// 离场生物留下的事件在岛拆分时按生物离场的区块分，合并时并回来；取走时仍按 uid
    /// 升序。它的行已经不在表里，按「搬走的 uid」分的话永远留在原岛。
    ///
    /// Events left by departed mobs split by the chunk the mob left from and
    /// merge back; they still come out in uid order. The row is gone, so
    /// splitting by moved uids would always leave them behind.
    #[test]
    fn departed_mob_events_split_by_the_chunk_the_mob_left_from() {
        use crate::entity::mob::MobEvent;

        let mut store = EntityStore::default();
        let (here, there) = (ChunkPos::new(0, 0), ChunkPos::new(40, 0));
        store.keep_departed_events_at(9, here, vec![MobEvent::Death]);
        store.keep_departed_events_at(5, there, vec![MobEvent::Poof]);
        store.keep_departed_events_at(7, there, vec![MobEvent::Hearts]);
        let mut far = store
            .split_off(&BTreeSet::from([there]), 1)
            .expect("tick 边界上可以拆");
        let positions = |store: &EntityStore| -> Vec<(EntityUid, ChunkPos)> {
            store.departed_event_positions().collect()
        };
        assert_eq!(positions(&store), [(9, here)]);
        assert_eq!(positions(&far), [(5, there), (7, there)]);
        let taken: Vec<EntityUid> = far
            .take_mob_events()
            .into_iter()
            .map(|(uid, _)| uid)
            .collect();
        assert_eq!(taken, [5, 7]);
        far.keep_departed_events_at(5, there, vec![MobEvent::Poof]);
        store.absorb(far);
        assert_eq!(positions(&store), [(5, there), (9, here)]);
    }

    /// 参照 `BlockEntities::take_chunk`：盒子能跨线程搬，实体按 uid 排序，
    /// 不认识的实体类型按区块原样保留，随盒子取出放入，不进实体表。
    #[test]
    fn unknown_entity_entries_follow_the_chunk_box() {
        use mc_bamboo_nbt::Tag;

        let mut store = EntityStore::new();
        let known = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let cow = Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:cow".to_owned())),
            (
                "Pos".to_owned(),
                Tag::List(vec![Tag::Double(2.5), Tag::Double(64.0), Tag::Double(3.5)]),
            ),
            ("Health".to_owned(), Tag::Float(10.0)),
        ]);
        let alien = Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:alien".to_owned())),
            (
                "Pos".to_owned(),
                Tag::List(vec![Tag::Double(40.5), Tag::Double(64.0), Tag::Double(3.5)]),
            ),
        ]);
        store.insert_chunk(ChunkEntities::from_parts(
            Vec::new(),
            vec![cow.clone(), alien.clone()],
        ));
        assert_eq!(store.ids(), [known]);
        assert!(!store.is_empty());

        let boxed = store.take_chunk(ChunkPos::new(0, 0)).unwrap();
        assert_eq!(boxed.preserved(), std::slice::from_ref(&cow));
        let moved = std::thread::spawn(move || boxed).join().unwrap();
        assert!(!moved.is_empty());
        store.insert_chunk(moved);
        let other = store.take_chunk(ChunkPos::new(2, 0)).unwrap();
        assert_eq!(other.preserved(), &[alien]);
    }

    /// tick 中途一律 Busy，别的区块的实体不受影响。
    #[test]
    fn chunk_boxes_move_whole_chunks_at_tick_boundaries() {
        fn assert_send<T: Send>() {}
        assert_send::<ChunkEntities>();

        let mut store = EntityStore::new();
        let first = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 64.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let second = store.spawn(Entity::falling_block(
            BlockPos::new(1, 70, 1),
            BlockState(blocks::SAND),
        ));
        let third = store.spawn(Entity::ground_item(
            Vec3::new(40.5, 64.0, 0.5),
            ItemStack::new(2, 1),
        ));
        let fourth = store.spawn(Entity::ground_item(
            Vec3::new(-0.5, 64.0, 0.5),
            ItemStack::new(3, 1),
        ));

        // 同一区块的两件按 uid 升序装盒，别的区块原地不动。
        let boxed = store.take_chunk(ChunkPos::new(0, 0)).unwrap();
        assert_eq!(store.ids(), [third, fourth]);
        let moved = std::thread::spawn(move || boxed).join().unwrap();
        store.insert_chunk(moved);
        assert_eq!(store.ids(), [first, second, third, fourth]);
        assert_eq!(
            store.public_at(second).map(|public| public.position.y),
            Some(70.0)
        );

        // tick 中途和有行被拿出去时都拒绝搬。
        store.begin_tick();
        assert!(store.take_chunk(ChunkPos::new(0, 0)).is_err());
        store.end_tick();
        let taken = store.take(first).unwrap();
        assert!(store.take_chunk(ChunkPos::new(0, 0)).is_err());
        store.put(taken);
        assert!(store.take_chunk(ChunkPos::new(0, 0)).is_ok());
    }

    use mc_bamboo_data::blocks;
    #[test]
    fn checked_out_ids_stay_hidden_until_return_or_departure() {
        use mc_bamboo_data::registries::entity_type;
        let mut store = EntityStore::new();
        let at = Vec3::new(0.5, 64.0, 0.5);
        let first = store.spawn(Entity::cow(at));
        let middle = store.spawn(Entity::cow(at));
        let last = store.spawn(Entity::cow(at));
        let home = ChunkPos::new(0, 0);
        let away = ChunkPos::new(-1, 0);
        store.begin_tick();
        let mut moved = store.take(middle).unwrap();
        let departed = store.take(first).unwrap();
        assert_eq!(
            store.uids_of_type(entity_type::COW).collect::<Vec<_>>(),
            [last]
        );
        assert_eq!(store.uids_in_chunk(home), [last]);
        assert!(store.sub_index_matches());
        moved.position.x = -0.5;
        moved.kind = Entity::zombie(at).kind;
        store.put(moved);
        store.depart_taken(&departed);
        assert_eq!(store.uids_in_chunk(home), [last]);
        assert_eq!(store.uids_in_chunk(away), [middle]);
        assert_eq!(
            store.uids_of_type(entity_type::ZOMBIE).collect::<Vec<_>>(),
            [middle]
        );
        assert_eq!(
            store.uids_of_type(entity_type::COW).collect::<Vec<_>>(),
            [last]
        );
        store.take(last).unwrap();
        store.end_tick();
        assert!(store.uids_in_chunk(home).is_empty());
        assert!(store.uids_of_type(entity_type::COW).next().is_none());
        assert!(store.sub_index_matches());
    }

    /// 按类型 / 硬碰撞的子索引：取放、移除、整区块搬进搬出都跟主表一致，
    /// 遍历顺序仍是 uid 升序。
    #[test]
    fn sub_indexes_follow_every_take_and_put_path() {
        use mc_bamboo_data::registries::entity_type;

        let mut store = EntityStore::new();
        let falling = store.spawn(Entity::falling_block(
            BlockPos::new(0, 70, 0),
            BlockState(blocks::STONE),
        ));
        let item = store.spawn(Entity::ground_item(
            Vec3::new(0.5, 70.0, 0.5),
            ItemStack::new(1, 1),
        ));
        let tnt = store.spawn(Entity::primed_tnt(Vec3::new(0.5, 70.0, 0.5), 0.25));
        assert!(store.sub_index_matches());
        assert_eq!(
            store
                .uids_of_type(entity_type::FALLING_BLOCK)
                .collect::<Vec<_>>(),
            [falling]
        );
        assert_eq!(
            store.uids_of_type(entity_type::ITEM).collect::<Vec<_>>(),
            [item]
        );
        assert_eq!(
            store.uids_of_type(entity_type::TNT).collect::<Vec<_>>(),
            [tnt]
        );
        assert!(store.hard_colliding_uids().next().is_none());

        // 精确驱动取出来再放回，索引和 uid 顺序不变。
        let taken = store.take(item).expect("物品在表里");
        assert!(store.uids_of_type(entity_type::ITEM).next().is_none());
        assert!(store.sub_index_matches());
        store.put(taken);
        assert_eq!(store.ids(), [falling, item, tnt]);
        assert!(store.sub_index_matches());

        // 移除、区块搬走和搬回也都同步。
        store.remove(tnt);
        assert!(store.uids_of_type(entity_type::TNT).next().is_none());
        assert!(store.sub_index_matches());
        let boxed = store.take_chunk(ChunkPos::new(0, 0)).expect("静止");
        assert!(store.uids_of_type(entity_type::ITEM).next().is_none());
        assert!(store.sub_index_matches());
        store.insert_chunk(boxed);
        assert_eq!(store.ids(), [falling, item]);
        assert!(store.sub_index_matches());

        // 改坏确认：故意漏掉一次登记，断言会抓到不一致。
        store
            .by_type
            .get_mut(&(entity_type::ITEM as usize))
            .unwrap()
            .remove(&item);
        assert!(!store.sub_index_matches());
    }

    /// 带标签的行跟着实体走：入表、改标签、取出再放回、并行发布、整行替换、离表、整柱搬走
    /// 搬回、拆岛合岛。
    ///
    /// The tagged rows follow the entities: arrival, a tag change, checkout and return, a
    /// parallel publish, a row replacement, departure, chunk moves and island splits.
    #[test]
    fn tagged_rows_follow_every_write() {
        use mc_bamboo_data::registries::entity_type;

        fn tagged(store: &EntityStore, entity_type: Option<i32>) -> Vec<EntityUid> {
            assert!(store.sub_index_matches());
            let mut uids = Vec::new();
            store.for_each_tagged(entity_type, &mut |public| {
                uids.push(public.uid);
                true
            });
            uids
        }
        let at = Vec3::new(0.5, 70.0, 0.5);
        let name = || "a".to_owned();
        let mut store = EntityStore::new();
        let item = store.spawn(Entity::ground_item(at, ItemStack::new(1, 1)));
        let cow = store.spawn(Entity::cow(at));
        let mut born = Entity::cow(at);
        born.tags_mut().push(name());
        let born = store.spawn(born);
        assert_eq!(tagged(&store, None), [born]);
        for uid in [cow, item] {
            store.with_mut(uid, |entity| entity.tags_mut().push(name()));
        }
        assert_eq!(tagged(&store, None), [item, cow, born]);
        assert_eq!(tagged(&store, Some(entity_type::COW)), [cow, born]);
        assert_eq!(store.count_of_type(entity_type::COW), 2);
        let mut first = Vec::new();
        store.for_each_tagged(None, &mut |public| {
            first.push(public.uid);
            false
        });
        assert_eq!(first, [item], "说停就停");

        store.begin_tick();
        let taken = store.take(cow).unwrap();
        assert_eq!(tagged(&store, None), [item, born], "取出去的那一个不在");
        store.put(taken);
        store.end_tick();
        let row = store.row_of(cow).unwrap();
        let computed = store.get(cow).unwrap();
        store.publish_entity(row, computed, &mut SectionOrders::new(1));
        let replaced = store.get(cow).unwrap().split();
        store.publish_rows(&[row], vec![replaced.public], vec![replaced.state]);
        assert_eq!(tagged(&store, None), [item, cow, born]);
        store.with_mut(cow, |entity| entity.tags_mut().clear());
        assert_eq!(tagged(&store, None), [item, born]);

        let chunk = store.take_chunk(ChunkPos::new(0, 0)).expect("静止");
        assert_eq!(store.tagged_count(), 0);
        assert!(tagged(&store, None).is_empty());
        store.insert_chunk(chunk);
        assert_eq!(tagged(&store, None), [item, born]);
        let island = store
            .split_off(&BTreeSet::from([ChunkPos::new(0, 0)]), 7)
            .expect("静止");
        assert_eq!(store.tagged_count(), 0);
        assert!(tagged(&store, None).is_empty());
        assert_eq!(tagged(&island, None), [item, born]);
        store.absorb(island);
        assert_eq!(tagged(&store, None), [item, born]);

        // 空出来的低槽位给后来的用，仍按 uid 排。 / A later entity reusing a low row still sorts by uid.
        store.remove(item);
        let mut late = Entity::cow(at);
        late.tags_mut().push(name());
        let late = store.spawn(late);
        assert!(store.row_of(late) < store.row_of(born));
        assert_eq!(tagged(&store, None), [born, late]);
        for uid in [born, late] {
            store.with_mut(uid, |entity| entity.removed = true);
        }
        assert_eq!(store.tagged_count(), 0);
        store.spawn(Entity::cow(at));
        assert!(tagged(&store, None).is_empty());
    }

    /// 载具和乘客按组拆：种子只命中载具或只命中乘客的区块时整组一起走，拆完两边
    /// 都没有跨岛的骑乘引用。
    ///
    /// Vehicles and riders split as one group: a seed that only covers the
    /// vehicle's or only the rider's chunk still moves both.
    #[test]
    fn a_rider_and_its_vehicle_are_split_as_one_group() {
        use crate::entity::mob::MobType;

        for seed_chunk in [ChunkPos::new(0, 0), ChunkPos::new(2, 0)] {
            let mut store = EntityStore::new();
            let chicken = store.spawn(Entity::by_mob_type(
                MobType::Chicken,
                Vec3::new(0.5, 64.0, 0.5),
            ));
            let zombie = store.spawn(Entity::by_mob_type(
                MobType::Zombie,
                Vec3::new(40.5, 64.0, 0.5),
            ));
            store.with_mut(chicken, |entity| {
                entity.passengers.push(zombie);
            });
            store.with_mut(zombie, |entity| entity.vehicle = Some(chicken));
            let island = store
                .split_off(&BTreeSet::from([seed_chunk]), 7)
                .expect("静止");
            let mut ids = island.ids();
            ids.sort_unstable();
            assert_eq!(ids, vec![chicken, zombie], "seed {seed_chunk:?}");
            assert!(store.ids().is_empty(), "seed {seed_chunk:?}");
            store.absorb(island);
            assert_eq!(store.ids(), vec![chicken, zombie]);
            let row = store.get(zombie).expect("合并回来了");
            assert_eq!(row.vehicle, Some(chicken));
        }
    }

    #[test]
    fn uuid_admission_covers_fresh_spawns_transfers_unload_and_disk_duplicates() {
        let mut a = EntityStore::new();
        let mut b = a.split_off(&BTreeSet::new(), 17).unwrap();
        let mut entity = block_at(1.0);
        entity.set_uuid([0; 16]);
        a.begin_tick();
        let uid = a.spawn(entity.clone());
        // tick 中途生成的实体当场入表，按 UUID 当场找得到。
        // A mid-tick spawn enters the table at once and is found by UUID.
        assert_eq!(a.uid_by_uuid(&entity.uuid), Some(uid));
        b.spawn(entity.clone());
        assert!(b.is_empty());
        a.end_tick();
        assert_eq!(a.uid_by_uuid(&entity.uuid), Some(uid));
        let chunk = ChunkPos::new(0, 0);
        let live = a.take_chunk(chunk).unwrap();
        b.insert_chunk(ChunkEntities::from_parts(
            vec![entity.clone().split()],
            vec![],
        ));
        assert!(b.is_empty());
        b.insert_chunk(live);
        assert_eq!(b.uid_by_uuid(&entity.uuid), Some(uid));
        drop(b.take_chunk(chunk).unwrap());
        a.insert_chunk(ChunkEntities::from_parts(
            vec![entity.clone().split(), entity.split()],
            vec![],
        ));
        let new_uid = a.uid_by_uuid(&[0; 16]).unwrap();
        assert_ne!(new_uid, uid);
        assert_eq!(a.len(), 1);
        a.begin_tick();
        let _discarded = a.take(new_uid).unwrap();
        assert_eq!(a.uid_by_uuid(&[0; 16]), None);
        assert!(a.has_mob_uuid(&[0; 16]));
        a.end_tick();
        assert!(!a.has_mob_uuid(&[0; 16]));
    }

    /// 夹具整行修改或取放之间改了公共 UUID 时，存档读的那份和登记表都跟着走；
    /// 改成已被占用的值时换回原值。
    ///
    /// A fixture changing the common UUID in a whole-row edit or between take and put
    /// moves the registry claim with it; switching to a taken value restores the old
    /// identity.
    #[test]
    fn uuid_edits_move_the_registry_claim() {
        let mut store = EntityStore::new();
        let mut cow = Entity::cow(Vec3::new(0.5, 64.0, 0.5));
        cow.set_uuid([3; 16]);
        let first = store.spawn(cow);
        assert_eq!(store.public_at(first).unwrap().uuid, [3; 16]);
        assert_eq!(store.uid_by_uuid(&[3; 16]), Some(first));

        store.with_mut(first, |entity| entity.set_uuid([4; 16]));
        assert_eq!(store.public_at(first).unwrap().uuid, [4; 16]);
        assert_eq!(store.uid_by_uuid(&[3; 16]), None);
        assert!(!store.has_mob_uuid(&[3; 16]));
        assert_eq!(store.uid_by_uuid(&[4; 16]), Some(first));

        let mut other = Entity::cow(Vec3::new(2.5, 64.0, 0.5));
        other.set_uuid([5; 16]);
        let second = store.spawn(other);
        store.with_mut(first, |entity| entity.set_uuid([5; 16]));
        assert_eq!(store.uid_by_uuid(&[5; 16]), Some(second));
        assert_eq!(store.uid_by_uuid(&[4; 16]), Some(first));
        assert_eq!(store.get(first).unwrap().uuid, [4; 16]);

        // 取出改身份再放回：登记表跟着换；撞到已有登记时换回原值。
        // Take, change the identity and put back: the claim follows, or the old
        // identity returns when the new one is taken.
        store.begin_tick();
        let mut taken = store.take(first).unwrap();
        taken.set_uuid([8; 16]);
        store.put(taken);
        assert_eq!(store.public_at(first).unwrap().uuid, [8; 16]);
        assert_eq!(store.registered_uid(&[8; 16]), Some(first));
        assert_eq!(store.registered_uid(&[4; 16]), None);
        let mut taken = store.take(first).unwrap();
        taken.set_uuid([5; 16]);
        store.put(taken);
        assert_eq!(store.public_at(first).unwrap().uuid, [8; 16]);
        assert_eq!(store.registered_uid(&[5; 16]), Some(second));
        store.end_tick();

        store.begin_tick();
        let mut fresh = Entity::cow(Vec3::new(4.5, 64.0, 0.5));
        fresh.set_uuid([6; 16]);
        let third = store.spawn(fresh);
        assert!(
            store
                .with_mut(third, |entity| entity.set_uuid([7; 16]))
                .is_some()
        );
        store.end_tick();
        assert_eq!(store.uid_by_uuid(&[7; 16]), Some(third));
        assert!(!store.has_mob_uuid(&[6; 16]));

        // 并行驱动发布算好的整行时同样跟着换。
        // Publishing a computed row for the parallel driver follows the change as well.
        let row = store.row_of(third).unwrap();
        let mut computed = store.get(third).unwrap();
        computed.set_uuid([10; 16]);
        store.publish_entity(row, computed, &mut SectionOrders::new(1));
        store.end_publish();
        assert_eq!(store.uid_by_uuid(&[10; 16]), Some(third));
        assert_eq!(store.registered_uid(&[7; 16]), None);
    }

    fn item_at(x: f64) -> Entity {
        Entity::ground_item(Vec3::new(x, 64.0, 0.5), ItemStack::new(1, 1))
    }

    #[test]
    fn persistent_data_follows_chunk_reload_and_uid_reassignment() {
        use crate::archive::entity::{read_entity_tree_with_data, write_entity_tree_with_data};
        let chunk = ChunkPos::new(0, 0);
        let mut source = EntityStore::new();
        let uid = source.spawn(item_at(0.5));
        let values = vec![("example:item".into(), Tag::Int(7))];
        source.persistent_data_mut().insert(uid, values.clone());
        let snapshot = source.snapshot_chunk(chunk).unwrap();
        let unloaded = source.take_chunk(chunk).unwrap();
        assert_eq!(snapshot.persistent_data(), unloaded.persistent_data());
        assert!(source.persistent_data().is_empty());
        let saved =
            write_entity_tree_with_data(&unloaded.rows()[0], &|_| None, unloaded.persistent_data())
                .unwrap();
        assert_eq!(
            crate::archive::field(&saved, "BukkitValues"),
            Some(&Tag::Compound(values.clone()))
        );
        drop(unloaded);
        let mut recovered = EntityPersistentData::new();
        let rows = read_entity_tree_with_data(&saved, &mut 0, &mut recovered)
            .unwrap()
            .unwrap();
        source
            .insert_chunk(ChunkEntities::from_parts(rows, vec![]).with_persistent_data(recovered));
        let restored = source.ids()[0];
        assert_ne!(restored, uid);
        assert_eq!(
            source.persistent_data(),
            &BTreeMap::from([(restored, values)])
        );
    }

    #[test]
    fn persistent_data_is_partitioned_and_reunited_with_islands() {
        let mut store = EntityStore::new();
        let left = store.spawn(item_at(0.5));
        let right = store.spawn(item_at(40.5));
        store.spawn(item_at(41.5));
        for uid in [left, right] {
            store
                .persistent_data_mut()
                .insert(uid, vec![("example:number".into(), Tag::Int(uid))]);
        }
        let before = store.persistent_data().clone();
        let other = store
            .split_off(&BTreeSet::from([ChunkPos::new(2, 0)]), 7)
            .unwrap();
        assert_eq!(
            other.persistent_data().keys().copied().collect::<Vec<_>>(),
            [right]
        );
        assert_eq!(
            store.persistent_data().keys().copied().collect::<Vec<_>>(),
            [left]
        );
        store.absorb(other);
        assert_eq!(store.persistent_data(), &before);
    }

    #[test]
    fn persistent_data_is_freed_when_entities_leave_permanently() {
        let mut store = EntityStore::new();
        let values = vec![("example:kills".into(), Tag::Int(4))];
        for path in 0..4 {
            let uid = store.spawn(item_at(0.5));
            store.persistent_data_mut().insert(uid, values.clone());
            match path {
                0 => store.remove_with_reason(uid, super::super::hooks::RemoveReason::Death),
                1 => {
                    store.with_mut(uid, |entity| entity.discard());
                }
                2 => {
                    let entity = store.take(uid).unwrap();
                    store.depart_taken(&entity);
                }
                _ => {
                    store.begin_tick();
                    store.take(uid).unwrap();
                    store.end_tick();
                }
            }
            assert!(store.persistent_data().is_empty());
        }
    }

    /// 下落方块构造只抽取通用 UUID。 / Falling blocks only draw the base UUID during construction.
    fn block_at(x: f64) -> Entity {
        let mut entity = Entity::falling_block(BlockPos::new(0, 64, 0), BlockState(blocks::SAND));
        entity.position = Vec3::new(x, 64.0, 0.5);
        entity
    }

    /// 读盘的骑乘树（船 + 乘客）放进一张已经分配过号的表：两边重新取号以后，
    /// 乘客的 `vehicle` 和载具的乘客名单必须跟着换成新号。官方
    /// `EntityType.loadEntityRecursive` 读回的是对象引用，不存在号对不上的情况。
    ///
    /// A riding tree read from disk (boat plus passenger) goes into a store that
    /// has already handed out ids: after both rows take fresh ids, the rider's
    /// `vehicle` and the vehicle's passenger list must follow. Vanilla
    /// `EntityType.loadEntityRecursive` links objects, so it cannot go stale.
    #[test]
    fn a_riding_tree_from_disk_keeps_its_links_after_renumbering() {
        use mc_bamboo_data::registries::entity_type as ids;
        let mut store = EntityStore::new();
        // 表里先有别的实体，占位号和真正的号从此对不上。
        // Other entities come first, so placeholders and real ids differ.
        for x in [0.5, 1.5, 2.5] {
            store.spawn(block_at(x));
        }
        let mut boat = Entity::boat(ids::OAK_BOAT, Vec3::new(20.5, 64.0, 0.5));
        boat.id = FIRST_ENTITY_ID;
        let mut cow =
            Entity::by_mob_type(crate::entity::mob::MobType::Cow, Vec3::new(20.5, 64.0, 0.5));
        cow.id = FIRST_ENTITY_ID + 1;
        cow.vehicle = Some(boat.id);
        crate::entity::riding::add_passenger(&mut boat.passengers, cow.id, false);
        let before: Vec<EntityUid> = store.ids();
        store.insert_chunk(ChunkEntities::from_parts(
            vec![boat.split(), cow.split()],
            Vec::new(),
        ));
        let fresh: Vec<EntityUid> = store
            .ids()
            .into_iter()
            .filter(|uid| !before.contains(uid))
            .collect();
        let (boat_uid, cow_uid) = (fresh[0], fresh[1]);
        assert_ne!(boat_uid, FIRST_ENTITY_ID, "the tree must be renumbered");
        let rider = store.get(cow_uid).unwrap();
        assert_eq!(
            rider.vehicle,
            Some(boat_uid),
            "the rider follows its vehicle"
        );
        let vehicle = store.get(boat_uid).unwrap();
        let EntityKind::Boat(_) = &vehicle.kind else {
            panic!("the root is a boat");
        };
        assert_eq!(
            vehicle.passengers.as_slice(),
            [cow_uid],
            "the boat lists its rider"
        );
    }

    /// 一张表单独分配时，号的序列和原来表内自带的计数器逐个相同：从
    /// `FIRST_ENTITY_ID` 起每次加一，`spawn` / `spawn_row` / tick 期间生成的都一样。
    ///
    /// A single store allocates exactly like the old per-store counter: from
    /// `FIRST_ENTITY_ID`, one at a time, through `spawn`, `spawn_row` and spawns
    /// during a tick.
    #[test]
    fn a_single_store_allocates_the_same_sequence_as_before() {
        let mut store = EntityStore::new();
        let mut got = vec![store.spawn(item_at(0.5))];
        got.push(store.spawn_row(item_at(1.5).split()));
        store.begin_tick();
        got.push(store.spawn(item_at(2.5)));
        got.push(store.spawn_row(item_at(3.5).split()));
        store.end_tick();
        got.push(store.spawn(item_at(4.5)));
        let expected: Vec<EntityUid> = (0..5).map(|n| FIRST_ENTITY_ID + n).collect();
        assert_eq!(got, expected);
        assert_eq!(store.ids(), expected);
        assert_eq!(store.ids_handle().peek(), FIRST_ENTITY_ID + 5);
    }

    /// 对拍入口：`with_next_id` 从给定的号起，各自一个新计数器。
    ///
    /// Oracle entry: `with_next_id` starts at the given id on a fresh counter.
    #[test]
    fn with_next_id_starts_its_own_counter() {
        let mut first = EntityStore::with_next_id(100);
        let mut second = EntityStore::with_next_id(100);
        assert_eq!(first.spawn(item_at(0.5)), 100);
        assert_eq!(first.spawn(item_at(1.5)), 101);
        assert_eq!(second.spawn(item_at(0.5)), 100);
        assert!(!first.ids_handle().same_counter(second.ids_handle()));
    }

    /// 两张表共用一个分配器、交替分配时不撞号，合起来正好是一段连续的号。
    ///
    /// Two stores sharing one allocator never collide when they alternate,
    /// and together they cover one contiguous run of ids.
    /// 岛的整批拆合：按区块分走、两边按 uid 保序、子索引和空间查询都对；共用分配器，
    /// 拆开以后两边新生成的实体不撞号；合回来和从没拆过逐项相同。
    #[test]
    fn an_island_split_moves_whole_chunks_and_merges_back() {
        let ids = EntityIds::new();
        let mut store = EntityStore::with_ids(ids.clone());
        // 两个区块交错生成。
        for step in 0..6 {
            let x = if step % 2 == 0 {
                1.5 + f64::from(step)
            } else {
                40.5 + f64::from(step)
            };
            store.spawn(item_at(x));
        }
        let before: Vec<Entity> = store.iter().collect();
        let wanted: BTreeSet<ChunkPos> = [ChunkPos::new(2, 0)].into_iter().collect();
        let seed_state = store.entity_seed_state();
        let mut island = store.split_off(&wanted, 0x1234).unwrap();
        // 拆分不动原岛的种子源；新岛的种子源就是调用方给的那一条，不掺原岛的状态。
        assert_eq!(store.entity_seed_state(), seed_state);
        assert_eq!(island.entity_seed_state(), JavaRandom::new(0x1234).state());
        assert!(store.sub_index_matches() && island.sub_index_matches());
        let rest: Vec<i32> = store.ids();
        let moved: Vec<i32> = island.ids();
        assert_eq!(rest.len() + moved.len(), before.len());
        assert!(
            moved
                .iter()
                .all(|&uid| island.get(uid).unwrap().position.x > 32.0)
        );
        assert!(rest.windows(2).all(|pair| pair[0] < pair[1]));
        let area = Aabb::new(32.0, -100.0, -10.0, 64.0, 400.0, 10.0);
        let mut found = Vec::new();
        island.for_each_in(area, &mut |public| found.push(public.uid));
        assert_eq!(found, moved);
        let mut none = Vec::new();
        store.for_each_in(area, &mut |public| none.push(public.uid));
        assert!(none.is_empty());

        // 两边各生成一个：共用分配器，不撞号。
        let left = store.spawn(item_at(3.5));
        let right = island.spawn(item_at(45.5));
        assert_ne!(left, right);
        store.remove(left);
        island.remove(right);

        store.absorb(island);
        assert!(store.sub_index_matches());
        let after: Vec<Entity> = store.iter().collect();
        assert_eq!(after, before);
    }

    #[test]
    fn two_stores_sharing_an_allocator_never_collide() {
        let ids = EntityIds::new();
        let mut left = EntityStore::with_ids(ids.clone());
        let mut right = EntityStore::with_ids(ids.clone());
        let mut seed = 0x5EED_u64;
        let mut all = Vec::new();
        for n in 0..400 {
            // 一个简单的线性同余数决定这一次在哪张表、走哪条路径。
            // A small LCG picks the store and the path for each allocation.
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let store = if seed >> 63 == 0 {
                &mut left
            } else {
                &mut right
            };
            if n % 50 == 0 {
                if store.ticking {
                    store.end_tick();
                } else {
                    store.begin_tick();
                }
            }
            let x = f64::from(n) + 0.5;
            let uid = if (seed >> 62) & 1 == 0 {
                store.spawn(item_at(x))
            } else {
                store.spawn_row(item_at(x).split())
            };
            all.push(uid);
        }
        if left.ticking {
            left.end_tick();
        }
        if right.ticking {
            right.end_tick();
        }
        let left_ids: BTreeSet<EntityUid> = left.ids().into_iter().collect();
        let right_ids: BTreeSet<EntityUid> = right.ids().into_iter().collect();
        assert!(left_ids.is_disjoint(&right_ids));
        assert_eq!(left_ids.len() + right_ids.len(), all.len());
        assert!(!left_ids.is_empty() && !right_ids.is_empty());
        let expected: Vec<EntityUid> = (0..400).map(|n| FIRST_ENTITY_ID + n).collect();
        assert_eq!(all, expected);
        assert_eq!(ids.peek(), FIRST_ENTITY_ID + 400);
        assert!(left.ids_handle().same_counter(&ids));
        // 克隆一张表得到的是同一个计数器的句柄。
        // Cloning a store keeps a handle to the same counter.
        assert!(left.clone().ids_handle().same_counter(right.ids_handle()));
    }

    /// 实体随机源的种子只由它在自己岛上出现的先后决定：另一个岛插进来取了多少个网络
    /// ID，都不改变这个岛上第 k 个实体拿到的种子。改坏确认：换回按网络 ID 派生时这条
    /// 测试会失败（两种取号次序下的种子不同）。
    ///
    /// An entity's seed depends only on its order of appearance on its island:
    /// another island taking ids in between does not change the k-th seed.
    #[test]
    fn entity_seeds_do_not_depend_on_network_ids() {
        let seeds_of = |interleave: bool| {
            let ids = EntityIds::new();
            let mut mine = EntityStore::with_ids(ids.clone());
            let mut other = EntityStore::with_ids(ids);
            let mut seeds = Vec::new();
            for n in 0..20 {
                if interleave && n % 3 == 0 {
                    other.spawn(block_at(100.5));
                }
                let uid = mine.spawn(block_at(f64::from(n) + 0.5));
                seeds.push((uid, mine.get(uid).unwrap().random));
            }
            seeds
        };
        let alone = seeds_of(false);
        let shared = seeds_of(true);
        assert_ne!(
            alone.iter().map(|(uid, _)| *uid).collect::<Vec<_>>(),
            shared.iter().map(|(uid, _)| *uid).collect::<Vec<_>>(),
            "交替取号时网络 ID 应该不同"
        );
        assert_eq!(
            alone.iter().map(|(_, random)| *random).collect::<Vec<_>>(),
            shared.iter().map(|(_, random)| *random).collect::<Vec<_>>(),
        );
        // 第 k 个实体的种子就是种子源的第 k 个 `nextLong`。
        let mut source = JavaRandom::new(ENTITY_RANDOM_SEED);
        for (_, random) in &alone {
            let mut expected = JavaRandom::new(source.next_long());
            super::super::mob::insecure_uuid(&mut expected);
            assert_eq!(*random, expected);
        }
    }

    /// 刚读盘的盒子放进表时按行的先后重新取号、取种子（两个盒子的占位 uid 相同也不撞）；
    /// 在岛之间整盒搬的盒子原样放回，号和随机源都不变。
    ///
    /// A freshly decoded box takes new ids and seeds in row order (two boxes with
    /// the same placeholder uids do not collide); a live box keeps both.
    #[test]
    fn disk_boxes_take_fresh_ids_and_seeds_and_live_boxes_keep_theirs() {
        let mut store = EntityStore::new();
        let first = store.spawn(block_at(0.5));
        let placeholder = |x: f64| {
            let mut row = block_at(x).split();
            row.public.uid = FIRST_ENTITY_ID;
            row.state.random = JavaRandom::default();
            row
        };
        store.insert_chunk(ChunkEntities::from_parts(
            vec![placeholder(16.5)],
            Vec::new(),
        ));
        store.insert_chunk(ChunkEntities::from_parts(
            vec![placeholder(32.5)],
            Vec::new(),
        ));
        assert_eq!(store.ids(), [first, first + 1, first + 2]);
        let mut source = JavaRandom::new(ENTITY_RANDOM_SEED);
        for uid in store.ids() {
            let mut expected = JavaRandom::new(source.next_long());
            let uuid = super::super::mob::insecure_uuid(&mut expected);
            let entity = store.get(uid).unwrap();
            assert_eq!(entity.uuid, uuid);
            assert_eq!(entity.random, expected);
        }
        let before: Vec<Entity> = store.iter().collect();
        let state = store.entity_seed_state();
        let moved = store.take_chunk(ChunkPos::new(1, 0)).unwrap();
        store.insert_chunk(moved);
        assert_eq!(store.iter().collect::<Vec<_>>(), before);
        assert_eq!(store.entity_seed_state(), state, "整盒搬运不取种子");
    }
}

#[cfg(test)]
mod riding_remove_tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::entity::mob::MobEvent;

    fn item_at(x: f64) -> Entity {
        Entity::ground_item(Vec3::new(x, 64.0, 0.5), ItemStack::new(1, 1))
    }

    fn pair() -> (EntityStore, EntityUid, EntityUid) {
        let mut store = EntityStore::new();
        let vehicle = store.spawn(Entity::cow(Vec3::new(0.5, 64.0, 0.5)));
        let passenger = store.spawn(Entity::cow(Vec3::new(0.5, 64.0, 0.5)));
        store.with_mut_dyn(passenger, &mut |entity| {
            entity.vehicle = Some(vehicle);
        });
        store.with_mut_dyn(vehicle, &mut |entity| {
            entity.passengers.push(passenger);
        });
        (store, vehicle, passenger)
    }

    #[test]
    fn removing_a_passenger_clears_the_vehicle_list_at_once() {
        let (mut store, vehicle, passenger) = pair();
        assert_eq!(
            store.get(vehicle).unwrap().passengers.as_slice(),
            [passenger]
        );
        store.remove(passenger);
        // `Entity.setRemoved` 当场 `this.stopRiding()`：不能留一个悬空的乘客 uid
        // 等下一次 `tickPassenger` 去摘。
        let vehicle_entity = store.get(vehicle).expect("vehicle stays");
        assert!(vehicle_entity.passengers.is_empty());
        assert!(match &store.public_at(vehicle).unwrap().kind {
            KindPublic::Mob(_) => store.public_at(vehicle).unwrap().passengers.is_empty(),
            _ => true,
        });
    }

    /// `with_mut` 的回调丢掉实体时，这一行当场离表（官方 `Entity.setRemoved`）：范围
    /// 查询、按 uid / UUID 找都找不到，UUID 当场释放，计分板记录和离场事件留下，骑乘
    /// 关系两头当场断开，有方块实体关注时报一次位置事件，子索引和主表一致。改坏确认：
    /// 去掉 `with_mut` 里的离场分支，行带着 removed 放回表，这条失败。
    ///
    /// A discard inside the `with_mut` callback takes the row out of the table at
    /// once (vanilla `Entity.setRemoved`): range queries and uid / UUID lookups
    /// stop finding it, its UUID is released, its scoreboard record and departing
    /// events are kept, both sides of a riding link are cut, a watched section
    /// gets a wake event, and the sub-indices match the table.
    #[test]
    fn a_discard_inside_with_mut_leaves_the_table_at_once() {
        let (mut store, vehicle, passenger) = pair();
        store.track_score_removals(true);
        let item = store.spawn(item_at(0.5));
        let item_uuid = store.public_at(item).unwrap().uuid;
        let mut sections = HashSet::new();
        sections.insert((0, 4, 0));
        store.set_watched_sections(sections);
        let _ = store.take_wake_events();
        let area = Aabb::new(-2.0, 60.0, -2.0, 3.0, 70.0, 3.0);
        let seen = |store: &EntityStore| {
            let mut seen = Vec::new();
            store.for_each_in(area, &mut |public| seen.push(public.uid));
            seen
        };
        assert_eq!(seen(&store), [vehicle, passenger, item]);

        store.begin_tick();
        assert_eq!(store.with_mut(item, |entity| entity.discard()), Some(()));
        assert!(store.public_at(item).is_none(), "丢掉的那一行当场离表");
        assert_eq!(seen(&store), [vehicle, passenger]);
        assert_eq!(store.uid_by_uuid(&item_uuid), None);
        assert_eq!(store.registered_uid(&item_uuid), None, "UUID 当场释放");
        assert_eq!(store.take_destroyed_holders(), [item_uuid]);
        assert!(!store.take_wake_events().is_empty(), "关注的段收到位置事件");
        assert_eq!(store.with_mut(item, |_| ()), None, "离表以后再也改不到");

        // 乘客在回调里攒下一条事件后被丢掉：载具的乘客表当场摘掉它，事件留给同步层。
        // A passenger discarded after queueing an event: off the vehicle's list at
        // once, its event kept for the sync layer.
        store.with_mut(passenger, |entity| {
            entity.with_mob(|_, mob| mob.events.push(MobEvent::Poof));
            entity.discard();
        });
        assert!(store.get(vehicle).unwrap().passengers.is_empty());
        assert!(store.public_at(vehicle).unwrap().passengers.is_empty());
        store.end_tick();
        assert_eq!(store.take_mob_events(), [(passenger, vec![MobEvent::Poof])]);
        assert_eq!(store.ids(), [vehicle]);
        assert!(store.ready_to_move_chunks());
        assert!(store.sub_index_matches());

        // 载具被丢掉：乘客当场下车，拿 60 刻冷却。
        // A discarded vehicle ejects its passenger at once with a 60-tick cooldown.
        let (mut store, vehicle, passenger) = pair();
        store.with_mut(vehicle, |entity| entity.discard());
        let rider = store.get(passenger).expect("乘客还在");
        assert_eq!(rider.vehicle, None);
        assert_eq!(rider.boarding_cooldown, 60);
        assert!(store.sub_index_matches());
    }

    #[test]
    fn removing_a_vehicle_ejects_its_passenger_at_once() {
        let (mut store, vehicle, passenger) = pair();
        store.remove(vehicle);
        let rider = store.get(passenger).expect("passenger stays");
        assert_eq!(rider.vehicle, None);
        assert_eq!(rider.boarding_cooldown, 60);
    }

    /// 玩家和生物乘客从同一份名单里被甩下来：生物当场断关系，玩家只进待下车
    /// 队列，由游戏层按 `getDismountLocationForPassenger` 落位。
    #[test]
    fn removing_a_vehicle_ejects_player_and_mob_passengers_together() {
        let (mut store, vehicle, rider) = pair();
        let player = 7;
        store.with_mut(vehicle, |entity| {
            entity.with_mob(|me, _| {
                assert!(super::super::riding::add_passenger(
                    &mut me.passengers,
                    player,
                    true
                ));
            })
        });
        assert_eq!(
            match &store.public_at(vehicle).unwrap().kind {
                KindPublic::Mob(_) => store.public_at(vehicle).unwrap().passengers.to_vec(),
                _ => Vec::new(),
            },
            [player, rider]
        );
        store.remove(vehicle);
        assert_eq!(store.take_ejected_players(), vec![player]);
        assert!(store.take_ejected_players().is_empty(), "一次卸下");
        let passenger = store.get(rider).expect("mob passenger stays");
        assert_eq!(passenger.vehicle, None);
        assert_eq!(passenger.boarding_cooldown, 60);
    }
}

/// 方案 2 的对照：空间索引按三维段盒子取段，和以前按字典序区间取的做法逐项比较。
///
/// Plan 2 cross-checks: the section-box reads against the old lexicographic range.
#[cfg(test)]
mod grid_box_tests {
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;

    /// 以前的取法：字典序区间 `first..=last` 里的全部行，和这次取了多少行。
    fn lexicographic_rows(store: &EntityStore, area: Aabb) -> (Vec<usize>, usize) {
        let (first, last) = section_range(&area);
        let mut rows = Vec::new();
        let mut read = 0;
        for (_, set) in store
            .grid
            .iter()
            .filter(|&(&key, _)| key >= first && key <= last)
        {
            read += set.len();
            rows.extend_from_slice(set.as_slice());
        }
        rows.sort_unstable();
        rows.dedup();
        (rows, read)
    }

    /// 以前 `for_each_in` / `for_each_of_types_in` 的结果：按碰撞盒（和类型）过滤、按 uid 排。
    fn lexicographic_query(store: &EntityStore, area: Aabb, types: Option<&[i32]>) -> Vec<i32> {
        let mut found: Vec<i32> = lexicographic_rows(store, area)
            .0
            .into_iter()
            .filter_map(|row| store.slots.get(row)?.as_ref())
            .filter(|entry| {
                entry.public.bounding_box().intersects(area)
                    && types.is_none_or(|types| types.contains(&entry.public.kind.entity_type()))
            })
            .map(|entry| entry.public.uid)
            .collect();
        found.sort_unstable();
        found
    }

    /// 逐实体全表筛选并排序，独立于空间索引。
    /// Scan and sort the full table independently of the spatial index.
    fn section_order_reference(store: &EntityStore, area: Aabb) -> Vec<i32> {
        let scan = Aabb::new(
            area.min_x - 2.0,
            area.min_y - 4.0,
            area.min_z - 2.0,
            area.max_x + 2.0,
            area.max_y,
            area.max_z + 2.0,
        );
        let (low, high) = section_range(&scan);
        let mut found = Vec::new();
        for entry in store.slots.iter().flatten() {
            if entry.public.bounding_box().intersects(area) {
                let pos = entry.public.block_position();
                let home = (
                    pos.x.div_euclid(16),
                    pos.y.div_euclid(16),
                    pos.z.div_euclid(16),
                );
                if in_section_box(home, low, high) {
                    found.push((section_key(home), entry.public.uid));
                }
            }
        }
        found.sort_unstable();
        found.into_iter().map(|(_, uid)| uid).collect()
    }

    #[test]
    fn dense_section_type_filter_follows_replacements_and_reused_rows() {
        use mc_bamboo_data::registries::entity_type as ids;
        let mut store = EntityStore::new();
        let at = Vec3::new(8.0, 65.0, 8.0);
        let area = Aabb::new(7.0, 64.0, 7.0, 9.0, 70.0, 9.0);
        let first = store.spawn(Entity::cow(at));
        for _ in 0..8 {
            store.spawn(Entity::cow(at));
        }
        let query = |store: &EntityStore, types: &[i32]| {
            let mut got = Vec::new();
            store.for_each_of_types_in(area, types, &mut |e| got.push(e.uid));
            got
        };
        assert_eq!(
            rows_read(|| assert!(query(&store, &[ids::MINECART]).is_empty())),
            0
        );
        assert!(query(&store, &[ids::COW + 64]).is_empty());
        let mut entity = store.take(first).unwrap();
        entity.kind = Entity::zombie(at).kind;
        store.put(entity);
        assert_eq!(query(&store, &[ids::ZOMBIE]), [first]);
        let item = store.spawn(Entity::ground_item(at, ItemStack::new(1, 1)));
        assert_eq!(query(&store, &[ids::ITEM, ids::ZOMBIE]), [first, item]);
        store.remove(item);
        let orb = store.spawn(Entity::experience_orb(at, 1));
        assert_eq!(query(&store, &[ids::ITEM, ids::EXPERIENCE_ORB]), [orb]);
        assert_eq!(query(&store, &[ids::COW]).len(), 8);
    }

    fn rows_read(read: impl FnOnce()) -> usize {
        GRID_ROWS_READ.with(|count| count.set(0));
        read();
        GRID_ROWS_READ.with(std::cell::Cell::get)
    }

    /// 方案 2：空间索引按三维段盒子取段。2000 头牛摊在 400 × 400 格、站在 y = 63（碰撞盒
    /// 跨 y = 64 的段界），再加几个跨段的物品，用一大批随机查询盒比较：
    /// `for_each_in`、`for_each_of_types_in` 和以前按字典序区间取的结果逐项相同，
    /// 按段访问的顺序和次数与逐实体全表筛选逐项相同，`grid_rows_in` 取出的行数大幅下降。
    ///
    /// Check the section walk against a full entity scan and count rows read by the grid.
    #[test]
    fn box_scans_match_the_lexicographic_range_and_read_fewer_rows() {
        use mc_bamboo_data::registries::entity_type as ids;
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut store = EntityStore::new();
        for _ in 0..2000 {
            let x = next() * 400.0 - 200.0;
            let z = next() * 400.0 - 200.0;
            store.spawn(Entity::cow(Vec3::new(x, 63.0, z)));
        }
        for x in [-16.1, 15.9, 31.95, 47.8] {
            store.spawn(Entity::ground_item(
                Vec3::new(x, 63.9, -0.1),
                ItemStack::new(1, 1),
            ));
        }

        let mut areas = Vec::new();
        for _ in 0..3000 {
            let (x, z) = (next() * 420.0 - 210.0, next() * 420.0 - 210.0);
            let y = 60.0 + next() * 8.0;
            let half = [0.3, 1.0, 2.5, 8.0, 16.0, 40.0][(next() * 6.0) as usize];
            let tall = [0.5, 1.0, 4.0][(next() * 3.0) as usize];
            areas.push(Aabb::new(
                x - half,
                y - tall,
                z - half,
                x + half,
                y + tall,
                z + half,
            ));
        }
        // 盖住整个世界的查询盒：列数比段还多，走「整段字典序区间再筛」那条路。
        areas.push(Aabb::new(-1.0e6, -64.0, -1.0e6, 1.0e6, 320.0, 1.0e6));
        areas.push(Aabb::new(-1.0e6, 62.5, -3.0, 1.0e6, 64.5, 3.0));

        let (mut old_read, mut new_read, mut found, mut overlapping_rows) = (0, 0, 0, 0);
        for &area in &areas {
            let (_, read) = lexicographic_rows(&store, area);
            old_read += read;
            let mut unique_rows = 0;
            let raw_rows = rows_read(|| unique_rows = store.grid_rows_in(area).len());
            new_read += raw_rows;
            overlapping_rows += raw_rows - unique_rows;

            let mut seen = Vec::new();
            store.for_each_in(area, &mut |public| seen.push(public.uid));
            assert_eq!(seen, lexicographic_query(&store, area, None), "{area:?}");
            found += seen.len();

            let types = [ids::ITEM];
            let mut seen = Vec::new();
            store.for_each_of_types_in(area, &types, &mut |public| seen.push(public.uid));
            assert_eq!(
                seen,
                lexicographic_query(&store, area, Some(&types)),
                "{area:?}"
            );

            let mut seen = Vec::new();
            store.for_each_in_section_order(area, &mut |public| seen.push(public.uid));
            assert_eq!(seen, section_order_reference(&store, area), "{area:?}");
        }
        println!(
            "rows read: lexicographic {old_read}, box {new_read}; {found} hits; \
             {overlapping_rows} repeated row references"
        );
        assert!(found > 0);
        assert!(
            new_read * 3 < old_read,
            "box {new_read} vs lexicographic {old_read}"
        );
        assert!(overlapping_rows > 0, "这批查询要碰到跨段重复登记的实体");
    }

    /// 参考写法：整表按 uid 排好，逐个访问，`visit` 返回真的够 `limit` 个就停。
    fn visit_sorted_reference(
        found: &[(EntityUid, usize)],
        limit: usize,
        mut visit: impl FnMut(usize) -> bool,
    ) {
        let mut sorted = found.to_vec();
        sorted.sort_unstable_by_key(|&(uid, _)| uid);
        let mut taken = 0;
        for (_, row) in sorted {
            if taken >= limit {
                break;
            }
            if visit(row) {
                taken += 1;
            }
        }
    }

    /// 逐轮选取的按 uid 访问和整表排序逐项相同：候选数 0–300、上限从 0 到不设、
    /// `visit` 拒掉一部分（全收、全拒、随机三成、只收大 uid）。比较访问到的行号序列。
    /// 改坏确认：第一轮后不翻倍而是直接从剩下的里随便取，或者忘了排每一批，都会失败。
    ///
    /// Selecting in rounds visits exactly what a full sort visits: 0–300 candidates,
    /// limits from 0 to unlimited, and `visit` rejecting none, all, a random 30% or
    /// all small uids. Compares the visited row sequences.
    #[test]
    fn visiting_in_uid_order_by_rounds_matches_a_full_sort() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let mut checked = 0;
        for _ in 0..4000 {
            let len = next(300) as usize;
            let mut uids: Vec<EntityUid> = (0..len as EntityUid * 3).collect();
            for i in (1..uids.len()).rev() {
                uids.swap(i, next(i as u64 + 1) as usize);
            }
            let found: Vec<(EntityUid, usize)> = uids[..len]
                .iter()
                .enumerate()
                .map(|(row, &uid)| (uid, row * 7 + 1))
                .collect();
            let limit = match next(6) {
                0 => 0,
                1 => 1,
                2 => next(12) as usize,
                3 => len.saturating_sub(next(3) as usize),
                4 => len + next(4) as usize,
                _ => usize::MAX,
            };
            let rule = next(4);
            let accept = |row: usize| match rule {
                0 => true,
                1 => false,
                2 => (row * 2_654_435_761) % 10 < 3,
                _ => found
                    .iter()
                    .any(|&(uid, r)| r == row && uid >= len as EntityUid),
            };
            let mut expected = Vec::new();
            visit_sorted_reference(&found, limit, |row| {
                expected.push(row);
                accept(row)
            });
            let mut seen = Vec::new();
            let mut work = found.clone();
            visit_in_uid_order(&mut work, limit, |row| {
                seen.push(row);
                accept(row)
            });
            assert_eq!(seen, expected, "len {len} limit {limit} rule {rule}");
            checked += expected.len();
        }
        assert!(checked > 10_000);
    }

    /// 大得离谱的实体只登记脚下周围，在附近照样找得到、只找到一次，挪走删掉以后不剩。
    ///
    /// An absurdly large entity is indexed around its feet only; it is still found there, once,
    /// and leaves nothing behind when moved and removed.
    #[test]
    fn a_huge_entity_stays_cheap_to_index() {
        use crate::entity::decor::{DecorKind, InteractionData};
        let mut store = EntityStore::new();
        let mut entity = Entity::decor(
            mc_bamboo_data::registries::entity_type::INTERACTION,
            Vec3::new(8.0, 64.0, 8.0),
        )
        .unwrap();
        entity.decor_mut().unwrap().kind = DecorKind::Interaction(InteractionData {
            width: 1e9,
            height: 1e9,
            ..InteractionData::default()
        });
        let uid = store.spawn(entity);
        assert!(store.grid.len() <= 25 * 25 * 25);
        for at in [Vec3::new(8.0, 64.0, 8.0), Vec3::new(-700.0, 10.0, 90.0)] {
            store.with_mut(uid, |e| e.position = at);
            for half in [0.5, 20.0, 5000.0] {
                let area = Aabb::new(
                    at.x - half,
                    at.y - half,
                    at.z - half,
                    at.x + half,
                    at.y + half,
                    at.z + half,
                );
                let mut found = Vec::new();
                store.for_each_in(area, &mut |e| found.push(e.uid));
                store.for_each_in_section_order(area, &mut |e| found.push(e.uid));
                assert_eq!(found, [uid, uid], "{at:?} {half}");
            }
        }
        store.remove(uid);
        assert!(store.grid.is_empty());
    }

    #[test]
    fn first_overlap_selects_one_section_even_on_negative_and_exact_boundaries() {
        let row = RowBox {
            bounds: Aabb::new(-16.01, -16.0, 0.0, 32.0, 16.0, 32.0),
            ..RowBox::EMPTY
        };
        let (min, max) = section_range(&row.bounds);
        for first in [(-3, -2, -1), (-1, -1, 1), (0, 1, 2), (2, 1, 2)] {
            let mut hits = Vec::new();
            for x in min.0.max(first.0)..=max.0 {
                for y in min.1.max(first.1)..=max.1 {
                    for z in min.2.max(first.2)..=max.2 {
                        if row.first_overlap(first, (x, y, z)) {
                            hits.push((x, y, z));
                        }
                    }
                }
            }
            assert_eq!(hits, [(first.0.max(-2), first.1.max(-1), first.2.max(0))]);
        }
    }

    /// 实体表的限量查询（推挤用）和「全取、按 uid 排、够数就停」逐项相同：几百头牛挤在
    /// 几格里，混着掉落物，`visit` 只收牛，上限 0–40 或不设，查询盒有小有大、有跨段。
    /// 每次查询前后都有实体挪动（含跨段），核对记下的碰撞箱跟着更新。
    ///
    /// The table's limited query (used by pushing) equals "take all, sort by uid, stop
    /// at the limit": hundreds of cows packed into a few blocks mixed with items,
    /// `visit` accepting cows only, limits 0–40 or none, small to section-spanning
    /// boxes, with entities moving (across sections too) between queries.
    #[test]
    fn limited_queries_match_a_sorted_full_scan_while_entities_move() {
        use mc_bamboo_data::registries::entity_type as ids;
        let mut seed = 0x51_7cc1_b727_220a_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut store = EntityStore::new();
        let mut uids = Vec::new();
        for index in 0..400 {
            let position = Vec3::new(next() * 3.0, 62.0 + next() * 4.0, next() * 3.0);
            uids.push(if index % 5 == 0 {
                store.spawn(Entity::ground_item(position, ItemStack::new(1, 1)))
            } else {
                store.spawn(Entity::cow(position))
            });
        }
        for round in 0..600 {
            let uid = uids[(next() * uids.len() as f64) as usize];
            store.with_mut(uid, |entity| {
                entity.position = Vec3::new(next() * 3.0, 62.0 + next() * 4.0, next() * 3.0);
            });
            let (x, y, z) = (next() * 3.0, 62.0 + next() * 4.0, next() * 3.0);
            let half = [0.3, 0.9, 2.0, 20.0][round % 4];
            let area = Aabb::new(x - half, y - half, z - half, x + half, y + half, z + half);
            let limit = if round % 7 == 0 {
                usize::MAX
            } else {
                (next() * 41.0) as usize
            };
            let is_cow = |public: &EntityPublic| public.kind.entity_type() == ids::COW;
            let mut expected = Vec::new();
            let mut taken = 0;
            for found in lexicographic_query(&store, area, None) {
                if taken >= limit {
                    break;
                }
                expected.push(found);
                if is_cow(store.public_at(found).expect("查到的实体在表里")) {
                    taken += 1;
                }
            }
            let mut seen = Vec::new();
            store.for_each_in_limited(area, limit, &mut |public| {
                seen.push(public.uid);
                is_cow(public)
            });
            assert_eq!(seen, expected, "round {round} limit {limit} {area:?}");
        }
        assert!(store.sub_index_matches());
    }
}
