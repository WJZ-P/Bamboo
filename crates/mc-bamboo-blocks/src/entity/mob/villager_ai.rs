//! 村民的大脑：官方 `Villager.BRAIN_PROVIDER` 与 `VillagerGoalPackages` 的 11 个包。
//!
//! 模板按「幼年 / 成年默认 / 成年农民」三份 `OnceLock<Arc<BrainTemplate>>` 缓存共享；
//! 农民的 `WORK` 包里 `WorkAtComposter`、`HarvestFarmland`（权重 2）和 `UseBonemeal`
//! （权重 4）与其余职业（`WorkAtPoi`、权重 5 和 7）不同，所以拆出单独模板。
//!
//! 挂载全部 11 个包的结构表（优先级、活动、类名、入口条件、退出清理记忆）和 9 个传感器；
//! 核心移动、恐慌、冷静、日程切换、袭击、POI、职业、睡觉、繁殖、交易、开门、展示交易物、
//! 送礼、小孩玩耍和分食物都按官方行为类实现。
//!
//! Villager brain: vanilla `Villager.BRAIN_PROVIDER` and the 11 packages of
//! `VillagerGoalPackages`. Three cached `BrainTemplate`s cover baby, default adult and
//! farmer adult villagers. The complete structure table and 9 sensors are mounted, and
//! movement, panic, calm-down, schedule, raid, POI, profession, sleep, breeding, trading,
//! doors, showing trades, gifts, child play and food sharing follow the vanilla classes.

use std::collections::BTreeMap;

use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::{
    blocks, items,
    spawning::MobCategory,
    tags::{block_tags, item_tags},
    villager as facts,
};
use mc_bamboo_protocol::{
    components::value::GlobalPos, item::ItemStack, packet::play::EquipmentSlot,
};

use super::{
    Mob, MobEvent, MobType,
    brain::{
        Activity, ActivityData, ActivitySchedule, Brain, BrainTemplate, TemplateCache,
        behavior::{Class, Cx, Gate, Kind, MoveToTargetSink, Speed},
        behaviors, current_position,
        memory::{
            MemoryStatus::{self, Registered, ValueAbsent, ValuePresent},
            MemoryType::{self, *},
            MemoryValue, PositionTracker, WalkTarget,
        },
        sensor::{self, LivingView, SensorKind},
        template_cache,
    },
    goals, living,
    navigation::find_surface_position,
    path::{self, EvaluatorFlags, Malus, Path, PathMob, PathRequest},
    villager::{self, VillagerInventory},
};
use crate::{
    behaviour::{
        common::{block_by_id, default_state, item_of},
        plants::{is_crop_block, is_crop_max_age},
    },
    entity::{
        Entity, EntityPublic, EntityUid, JavaRandom, KindPublic,
        ctx::{BlockView, Command, EntityCtx},
    },
    shape::CollisionContext,
    state::{OCCUPIED, item_is_tagged},
};

/// `Villager.SPEED_MODIFIER`。
const SPEED_MODIFIER: f32 = 0.5;

#[cfg(feature = "oracle-samples")]
thread_local! {
    /// `mob-oracle` 的 `--break-self-test` 改坏确认；0 表示不破坏，1 破坏袭击触发闸门
    /// 的 `absent(WALK_TARGET)`，2 破坏庆祝烟花颜色。
    static RAID_TAMPER: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 由 `mob-oracle` 按 `--break-self-test` 设置，其他驱动不调用；只在 `oracle-samples`
/// feature 下编译进库里。
///
/// Set by `mob-oracle` from `--break-self-test`; no other driver calls this. Compiled
/// only under the `oracle-samples` feature.
#[cfg(feature = "oracle-samples")]
pub fn set_raid_tamper(name: &str) {
    let tamper = match name {
        "villager_raid_gate" => 1,
        "villager_raid_firework" => 2,
        _ => 0,
    };
    RAID_TAMPER.with(|cell| cell.set(tamper));
}

#[cfg(feature = "oracle-samples")]
fn raid_tamper() -> u8 {
    RAID_TAMPER.with(|cell| cell.get())
}

#[cfg(not(feature = "oracle-samples"))]
const fn raid_tamper() -> u8 {
    0
}

#[cfg(feature = "oracle-samples")]
thread_local! {
    /// 村民生活场景的 `--break-self-test` 改坏确认：0 不破坏；1 睡觉窗口改成 50 刻；
    /// 2 转移八卦少减 1；3 不关门；4 幼崽不给床；5 铁傀儡的声望门槛改成 -1000；
    /// 6 举交易物时不生成交易表；7 村民以外的生物不开门；8 蹦床冷却改成 4 刻；
    /// 9 玩捉人总追第一个小孩。
    static LIFE_TAMPER: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 由 `mob-oracle` 按 `--break-self-test` 设置村民生活场景的改坏开关；只在
/// `oracle-samples` feature 下编译进库里。
///
/// Set by `mob-oracle` from `--break-self-test` for the villager-life scenes; compiled
/// only under the `oracle-samples` feature.
#[cfg(feature = "oracle-samples")]
pub fn set_life_tamper(name: &str) {
    let tamper = match name {
        "villager_life_golem_window" => 1,
        "villager_life_gossip_decay" => 2,
        "villager_life_door_keep" => 3,
        "villager_life_no_bed" => 4,
        "villager_life_defend" => 5,
        "villager_life_trades_lazy" => 6,
        "villager_life_others_door" => 7,
        "villager_life_jump_cooldown" => 8,
        "villager_life_tag_first" => 9,
        _ => 0,
    };
    LIFE_TAMPER.with(|cell| cell.set(tamper));
}

#[cfg(feature = "oracle-samples")]
pub(crate) fn life_tamper() -> u8 {
    LIFE_TAMPER.with(|cell| cell.get())
}

#[cfg(not(feature = "oracle-samples"))]
pub(crate) const fn life_tamper() -> u8 {
    0
}

/// 官方 `FireworkExplosion.Shape.BURST` 的 ID（`SMALL_BALL=0..BURST=4`）。
const FIREWORK_SHAPE_BURST: i32 = 4;

/// `Villager.BRAIN_PROVIDER` 的 9 个传感器，严格按官方登记顺序。
///
/// The 9 sensors of `Villager.BRAIN_PROVIDER`, in exact vanilla registration order.
pub const VILLAGER_SENSORS: [SensorKind; 9] = [
    SensorKind::NearestLivingEntities,
    SensorKind::NearestPlayers,
    SensorKind::NearestItems,
    SensorKind::NearestBed,
    SensorKind::HurtBy,
    SensorKind::VillagerHostiles,
    SensorKind::VillagerBabies,
    SensorKind::SecondaryPois,
    SensorKind::GolemDetected,
];

static ADULT_DEFAULT_TEMPLATE: TemplateCache = template_cache();
static ADULT_FARMER_TEMPLATE: TemplateCache = template_cache();
static BABY_TEMPLATE: TemplateCache = template_cache();

/// `SetEntityLookTarget` 的目标过滤器。
///
/// Target filter for `SetEntityLookTarget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookFilter {
    Mob(MobType),
    Player,
    Category(MobCategory),
}

impl LookFilter {
    fn closest(
        self,
        cx: &mut Cx,
        filter: impl Fn(&LivingView, &Entity) -> bool,
    ) -> Option<EntityUid> {
        sensor::closest_visible_of_kind(
            cx,
            |ty| match self {
                Self::Mob(kind) => ty == Some(kind),
                Self::Player => ty.is_none(),
                Self::Category(category) => ty.is_some_and(|kind| kind.mob_category() == category),
            },
            filter,
        )
    }
}

/// `AcquirePoi` 三个实例的槽位种类。
///
/// Slot kind for the three `AcquirePoi` instances in `getCorePackage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoiAcquireSlot {
    JobSite,
    Home,
    MeetingPoint,
}

impl PoiAcquireSlot {
    const fn only_if_adult(self) -> bool {
        matches!(self, Self::JobSite | Self::MeetingPoint)
    }

    const fn required(self) -> &'static [(MemoryType, MemoryStatus)] {
        match self {
            Self::JobSite => &[(JobSite, ValueAbsent), (PotentialJobSite, ValueAbsent)],
            Self::Home => &[(Home, ValueAbsent)],
            Self::MeetingPoint => &[(MeetingPoint, ValueAbsent)],
        }
    }

    const fn acquiring_memory(self) -> MemoryType {
        match self {
            Self::JobSite => PotentialJobSite,
            Self::Home => Home,
            Self::MeetingPoint => MeetingPoint,
        }
    }

    const fn event_id(self) -> Option<u8> {
        match self {
            Self::JobSite => None,
            Self::Home | Self::MeetingPoint => Some(14),
        }
    }

    fn type_mask(self, profession: i32) -> u32 {
        match self {
            Self::JobSite => villager::acquirable_job_site_mask(profession),
            Self::Home => villager::poi_name_mask("minecraft:home"),
            Self::MeetingPoint => villager::poi_name_mask("minecraft:meeting"),
        }
    }

    fn valid_poi(self, blocks: &dyn BlockView, pos: BlockPos) -> bool {
        match self {
            Self::Home => validate_bed_poi(blocks, pos),
            Self::JobSite | Self::MeetingPoint => true,
        }
    }
}

/// `AcquirePoi$JitteredLinearRetry`：失败候选的抖动线性退避。
///
/// `AcquirePoi$JitteredLinearRetry`: jittered linear backoff for unreachable candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitteredLinearRetry {
    previous_attempt: i64,
    next_scheduled_attempt: i64,
    current_delay: i32,
}

impl JitteredLinearRetry {
    fn new(now: i64, random_40: i32) -> Self {
        let mut retry = Self {
            previous_attempt: 0,
            next_scheduled_attempt: 0,
            current_delay: 0,
        };
        retry.mark_attempt(now, random_40);
        retry
    }

    fn mark_attempt(&mut self, now: i64, random_40: i32) {
        self.previous_attempt = now;
        let next = self.current_delay + random_40 + 40;
        self.current_delay = next.min(400);
        self.next_scheduled_attempt = now + i64::from(self.current_delay);
    }

    const fn is_still_valid(&self, now: i64) -> bool {
        now - self.previous_attempt < 400
    }

    const fn should_retry(&self, now: i64) -> bool {
        now >= self.next_scheduled_attempt
    }
}

/// `AcquirePoi` 运行态（装箱存放，保持 `Node` 136 字节不增长）。
///
/// Boxed runtime state for `AcquirePoi` (keeps `Node` at 136 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcquirePoiState {
    pub slot: PoiAcquireSlot,
    pub next_scheduled_start: i64,
    pub retry_cache: BTreeMap<BlockPos, JitteredLinearRetry>,
}

impl AcquirePoiState {
    fn new(slot: PoiAcquireSlot) -> Self {
        Self {
            slot,
            next_scheduled_start: 0,
            retry_cache: BTreeMap::new(),
        }
    }
}

/// `HarvestFarmland` 运行态（装箱存放，保持 `Node` 136 字节不增长）。
///
/// Boxed runtime state for `HarvestFarmland` (keeps `Node` at 136 bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarvestFarmlandState {
    pub above_farmland: Option<BlockPos>,
    pub next_ok_start: i64,
    pub time_worked: i32,
    pub valid_farmland: Vec<BlockPos>,
}

/// `UseBonemeal` 运行态（装箱存放，保持 `Node` 136 字节不增长）。
///
/// Boxed runtime state for `UseBonemeal` (keeps `Node` at 136 bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UseBonemealState {
    pub next_work_cycle: i64,
    pub last_session: i64,
    pub time_worked: i32,
    pub crop_pos: Option<BlockPos>,
}

/// `ValidateNearbyPoi` 的四种槽位。
///
/// The four `ValidateNearbyPoi` slots across core / rest / meet packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidatePoiSlot {
    JobSite,
    PotentialJobSite,
    Home,
    MeetingPoint,
}

impl ValidatePoiSlot {
    const fn memory(self) -> MemoryType {
        match self {
            Self::JobSite => JobSite,
            Self::PotentialJobSite => PotentialJobSite,
            Self::Home => Home,
            Self::MeetingPoint => MeetingPoint,
        }
    }

    const fn required(self) -> &'static [(MemoryType, MemoryStatus)] {
        match self {
            Self::JobSite => REQ_JOB_PRESENT,
            Self::PotentialJobSite => REQ_POTENTIAL_JOB_PRESENT,
            Self::Home => REQ_HOME_PRESENT,
            Self::MeetingPoint => REQ_MEETING_PRESENT,
        }
    }

    fn type_mask(self, profession: i32) -> u32 {
        match self {
            Self::JobSite => villager::held_job_site_mask(profession),
            Self::PotentialJobSite => villager::acquirable_job_site_mask(profession),
            Self::Home => villager::poi_name_mask("minecraft:home"),
            Self::MeetingPoint => villager::poi_name_mask("minecraft:meeting"),
        }
    }
}

const REQ_DOOR: &[(MemoryType, MemoryStatus)] = &[
    (Path, ValuePresent),
    (DoorsToClose, Registered),
    (NearestLivingEntities, Registered),
];
const REQ_JOB_PRESENT: &[(MemoryType, MemoryStatus)] = &[(JobSite, ValuePresent)];
const REQ_POTENTIAL_JOB_PRESENT: &[(MemoryType, MemoryStatus)] =
    &[(PotentialJobSite, ValuePresent)];
const REQ_HOME_PRESENT: &[(MemoryType, MemoryStatus)] = &[(Home, ValuePresent)];
const REQ_MEETING_PRESENT: &[(MemoryType, MemoryStatus)] = &[(MeetingPoint, ValuePresent)];
const REQ_POI_COMPETITOR: &[(MemoryType, MemoryStatus)] = &[
    (JobSite, ValuePresent),
    (NearestLivingEntities, ValuePresent),
];
const REQ_TRADING_SINK: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (LookTarget, Registered)];
const REQ_WANTED_ITEM: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, ValueAbsent),
    (LookTarget, Registered),
    (NearestVisibleWantedItem, ValuePresent),
    (ItemPickupCooldownTicks, Registered),
];
const REQ_YIELD_JOB: &[(MemoryType, MemoryStatus)] = &[
    (PotentialJobSite, ValuePresent),
    (JobSite, ValueAbsent),
    (NearestLivingEntities, ValuePresent),
    (WalkTarget, Registered),
    (LookTarget, Registered),
];
const REQ_ASSIGN_PROF: &[(MemoryType, MemoryStatus)] =
    &[(PotentialJobSite, ValuePresent), (JobSite, Registered)];
const REQ_RESET_PROF: &[(MemoryType, MemoryStatus)] = &[(JobSite, ValueAbsent)];
const REQ_WORK_AT_POI: &[(MemoryType, MemoryStatus)] =
    &[(JobSite, ValuePresent), (LookTarget, Registered)];
const REQ_STROLL_JOB: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (JobSite, ValuePresent)];
const REQ_STROLL_MEETING: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (MeetingPoint, ValuePresent)];
const REQ_STROLL_SECONDARY: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, Registered),
    (SecondaryJobSite, ValuePresent),
    (JobSite, ValuePresent),
];
const REQ_HARVEST_FARMLAND: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, ValueAbsent),
    (WalkTarget, ValueAbsent),
    (SecondaryJobSite, ValuePresent),
];
const REQ_USE_BONEMEAL: &[(MemoryType, MemoryStatus)] =
    &[(LookTarget, ValueAbsent), (WalkTarget, ValueAbsent)];
const REQ_INTERACTION_PRESENT: &[(MemoryType, MemoryStatus)] = &[(InteractionTarget, ValuePresent)];
const REQ_LOOK_INTERACT: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, Registered),
    (InteractionTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_WALK_FROM_JOB: &[(MemoryType, MemoryStatus)] = &[
    (CantReachWalkTargetSince, Registered),
    (WalkTarget, ValueAbsent),
    (JobSite, ValuePresent),
];
const REQ_WALK_FROM_HOME: &[(MemoryType, MemoryStatus)] = &[
    (CantReachWalkTargetSince, Registered),
    (WalkTarget, ValueAbsent),
    (Home, ValuePresent),
];
const REQ_WALK_FROM_MEETING: &[(MemoryType, MemoryStatus)] = &[
    (CantReachWalkTargetSince, Registered),
    (WalkTarget, ValueAbsent),
    (MeetingPoint, ValuePresent),
];
const REQ_GIVE_GIFT: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, Registered),
    (LookTarget, Registered),
    (InteractionTarget, Registered),
    (NearestVisiblePlayer, ValuePresent),
];
const REQ_PLAY_TAG: &[(MemoryType, MemoryStatus)] = &[
    (VisibleVillagerBabies, ValuePresent),
    (WalkTarget, ValueAbsent),
    (LookTarget, Registered),
    (InteractionTarget, Registered),
];
const REQ_INTERACT_TARGET: &[(MemoryType, MemoryStatus)] = &[
    (InteractionTarget, Registered),
    (LookTarget, Registered),
    (WalkTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_INTERACT_BREED: &[(MemoryType, MemoryStatus)] = &[
    (BreedTarget, Registered),
    (LookTarget, Registered),
    (WalkTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_JUMP_ON_BED: &[(MemoryType, MemoryStatus)] =
    &[(NearestBed, ValuePresent), (WalkTarget, ValueAbsent)];
const REQ_SLEEP_IN_BED: &[(MemoryType, MemoryStatus)] = &[
    (Home, ValuePresent),
    (LastWoken, Registered),
    (LastSlept, Registered),
    (WalkTarget, Registered),
    (CantReachWalkTargetSince, Registered),
];
const REQ_CLOSEST_HOME: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, ValueAbsent), (Home, ValueAbsent)];
const REQ_WALK_ABSENT: &[(MemoryType, MemoryStatus)] = &[(WalkTarget, ValueAbsent)];
const REQ_TRADE_VILLAGER: &[(MemoryType, MemoryStatus)] = &[
    (InteractionTarget, ValuePresent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_MAKE_LOVE: &[(MemoryType, MemoryStatus)] = &[
    (BreedTarget, ValuePresent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_LOCATE_HIDING: &[(MemoryType, MemoryStatus)] = &[
    (WalkTarget, ValueAbsent),
    (Home, Registered),
    (HidingPlace, Registered),
    (Path, Registered),
    (LookTarget, Registered),
    (BreedTarget, Registered),
    (InteractionTarget, Registered),
];
const REQ_SET_HIDDEN: &[(MemoryType, MemoryStatus)] =
    &[(HidingPlace, ValuePresent), (HeardBellTime, ValuePresent)];

/// `MEET` 优先级 2 的 `TriggerGate(StrollAroundPoi, SocializeAtBell)` 状态。
///
/// State for the `MEET` priority-2 `TriggerGate(StrollAroundPoi, SocializeAtBell)`.
#[derive(Debug, Clone, PartialEq)]
pub struct MeetGateState {
    pub stroll_next_ok: i64,
    /// 触发闸门的洗牌随机源，`seed_shuffles` 按官方注册顺序播种。
    ///
    /// The trigger gate's shuffle random, seeded by `seed_shuffles` in the official order.
    pub random: JavaRandom,
    /// `ShufflingList` 当前的表项顺序；官方每次 `shuffle()` 就地排序，顺序跨 tick 保留。
    ///
    /// The `ShufflingList`'s current entry order; vanilla's `shuffle()` sorts in place,
    /// so the order persists across ticks.
    pub order: [usize; 2],
}

/// `PRE_RAID` 优先级 0 的 `TriggerGate.triggerOneShuffled([SetWalkTargetFromBlockMemory,
/// VillageBoundRandomStroll])` 状态。
///
/// State for `PRE_RAID`'s priority-0 `TriggerGate.triggerOneShuffled([SetWalkTargetFromBlockMemory,
/// VillageBoundRandomStroll])`.
#[derive(Debug, Clone, PartialEq)]
pub struct PreRaidGateState {
    pub speed: f32,
    /// 触发闸门的洗牌随机源，`seed_shuffles` 按官方注册顺序播种。
    ///
    /// The trigger gate's shuffle random, seeded by `seed_shuffles` in the official order.
    pub random: JavaRandom,
    /// `ShufflingList` 当前的表项顺序；官方每次 `shuffle()` 就地排序，顺序跨 tick 保留。
    ///
    /// The `ShufflingList`'s current entry order; vanilla's `shuffle()` sorts in place,
    /// so the order persists across ticks.
    pub order: [usize; 2],
}

/// `RAID` 优先级 0 的 `RaidCelebrateTriggerGate`（`sequence(triggerIf, triggerOneShuffled(
/// [MoveToSkySeeingSpot, VillageBoundRandomStroll]))`）状态。
///
/// State for `RAID`'s priority-0 `RaidCelebrateTriggerGate` (`sequence(triggerIf,
/// triggerOneShuffled([MoveToSkySeeingSpot, VillageBoundRandomStroll]))`).
#[derive(Debug, Clone, PartialEq)]
pub struct RaidCelebrateGateState {
    pub speed: f32,
    /// 触发闸门的洗牌随机源，`seed_shuffles` 按官方注册顺序播种。
    ///
    /// The trigger gate's shuffle random, seeded by `seed_shuffles` in the official order.
    pub random: JavaRandom,
    /// `ShufflingList` 当前的表项顺序；官方每次 `shuffle()` 就地排序，顺序跨 tick 保留。
    ///
    /// The `ShufflingList`'s current entry order; vanilla's `shuffle()` sorts in place,
    /// so the order persists across ticks.
    pub order: [usize; 2],
}

/// `SetClosestHomeAsWalkTarget` 的重试缓存（装箱以保持 `Node` 紧凑）。
///
/// Boxed retry cache for `SetClosestHomeAsWalkTarget`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosestHomeState {
    pub speed: f32,
    pub last_update: i64,
    pub batch_cache: Vec<(BlockPos, i64)>,
}

/// `TradeWithVillager` 运行态：`figureOutWhatIAmWillingToTrade` 算出的物品集合。
///
/// `TradeWithVillager` runtime state: the item set from `figureOutWhatIAmWillingToTrade`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TradeWithVillagerState {
    /// 物品注册名（`VillagerProfession.requestedItems` 里的写法）。
    pub trades: Vec<&'static str>,
}

/// `InteractWithDoor` 的两个闭包变量：上次看过的路径节点和冷却。
///
/// The two captured variables of `InteractWithDoor`: the last checked path node and the
/// cooldown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DoorState {
    pub last_checked_node: Option<BlockPos>,
    pub remaining_cooldown: i32,
}

/// `ShowTradesToPlayer` 运行态。
///
/// `ShowTradesToPlayer` runtime state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShowTradesState {
    /// `playerItemStack`：上次看到的玩家主手物品（官方的 `null` 是 `None`）。
    pub player_item: Option<i32>,
    pub display_items: Vec<ItemStack>,
    pub cycle_counter: i32,
    pub display_index: usize,
    pub look_time: i32,
}

/// `JumpOnBed` 运行态：目标床、走到床的剩余时间、剩余蹦跳次数和两次蹦跳之间的冷却。
///
/// `JumpOnBed` runtime state: the target bed, time left to reach it, jumps left and the
/// cooldown between jumps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JumpOnBedState {
    pub speed: f32,
    pub target_bed: Option<BlockPos>,
    pub remaining_time_to_reach_bed: i32,
    pub remaining_jumps: i32,
    pub remaining_cooldown_until_next_jump: i32,
}

/// `GiveGiftToHero` 运行态。
///
/// `GiveGiftToHero` runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GiftState {
    pub time_until_next_gift: i32,
    pub gift_given_during_this_run: bool,
    pub time_since_start: i64,
}

impl Default for GiftState {
    fn default() -> Self {
        Self {
            time_until_next_gift: 600,
            gift_given_during_this_run: false,
            time_since_start: 0,
        }
    }
}

/// 村民专属行为。
///
/// Villager-specific behaviours.
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    /// `VillagerPanicTrigger`：`Behavior(60, 60)`，受伤或身边有敌对时切到 `PANIC`。
    PanicTrigger,
    /// `VillagerCalmDown`：`OneShot`，无伤害、无敌对且攻击者超出 6 格时清伤害记忆并回日程。
    CalmDown,
    /// `UpdateActivityFromSchedule`：`OneShot`，按 20 刻节流刷新日程活动。
    UpdateActivityFromSchedule,
    /// `LookAndFollowTradingPlayerSink`：`Behavior(MAX, MAX)`，交易中的村民停下看着玩家。
    LookAndFollowTradingPlayerSink { speed: f32 },
    /// `SetWalkTargetAwayFrom.entity(memory, speed, desiredDist, checkNoWalkTarget)`。
    WalkAwayFromEntity {
        memory: MemoryType,
        speed: f32,
        desired_distance: i32,
        check_no_walk_target: bool,
    },
    /// `VillageBoundRandomStroll.create(speed, maxXZ, maxY)`。
    VillageBoundRandomStroll { speed: f32, max_xz: i32, max_y: i32 },
    /// `GoToClosestVillage.create(speed, closeEnough)`。
    GoToClosestVillage { speed: f32, close_enough: i32 },
    /// `SetRaidStatus`：`OneShot`，每刻抽 `level.random.nextInt(20)`，保持世界随机序列对齐。
    SetRaidStatus,
    /// `RingBell`：`OneShot`，每刻抽 `level.random.nextFloat()`，> 0.95 且钟在 3 格内时敲钟。
    RingBell,
    /// `ResetRaidStatus`：`OneShot`，每刻抽 `level.random.nextInt(20)`，命中且袭击
    /// 已停 / 判负 / 不在时回 IDLE。
    ResetRaidStatus,
    /// `CelebrateVillagersSurvivedRaid(600, 600)`：袭击胜利后的庆祝，放烟花、播庆祝声。
    CelebrateVillagersSurvivedRaid,
    /// `RaidLocateHidingPlace`：`LocateHidingPlace.create(24, speed, 1)` 带「袭击进行中」
    /// 的前置条件。
    RaidLocateHidingPlace {
        radius: i32,
        speed: f32,
        close_enough: i32,
    },
    /// `RaidCelebrateTriggerGate`：袭击胜利后 `triggerOneShuffled([MoveToSkySeeingSpot,
    /// VillageBoundRandomStroll])`。
    RaidCelebrateTriggerGate(Box<RaidCelebrateGateState>),
    /// `SetEntityLookTarget.create(filter, maxDist)`。
    SetEntityLookTarget { filter: LookFilter, max_dist: f32 },
    /// `InteractWith.of(type, maxDist, INTERACTION_TARGET, speed, closeEnough)`：`OneShot`。
    InteractWith {
        kind: MobType,
        max_dist: i32,
        speed: f32,
        close_enough: i32,
    },
    /// `WakeUp`：`OneShot`，非 `REST` 活动时叫醒正在睡觉的村民。
    WakeUp,
    /// `ReactToBell`：`OneShot`，听到钟声且无袭击时切到 `HIDE`。
    ReactToBell,
    /// `SetWalkTargetFromBlockMemory.create(memory, speed, closeEnough, tooFar, tooLong)`。
    WalkTargetFromBlockMemory {
        memory: MemoryType,
        speed: f32,
        close_enough: u16,
        too_far_distance: u16,
        too_long_unreachable: u16,
    },
    /// `MEET` 优先级 2 的 `TriggerGate(StrollAroundPoi, SocializeAtBell)`。
    MeetTriggerGate(Box<MeetGateState>),
    /// `PRE_RAID` 优先级 0 的 `TriggerGate.triggerOneShuffled([SetWalkTargetFromBlockMemory,
    /// VillageBoundRandomStroll])`：`OneShot`，走向钟（集合点）或在村里闲逛。
    PreRaidTriggerGate(Box<PreRaidGateState>),
    /// `SleepInBed`：`Behavior(60, 60)` 且 `timedOut` 恒假，在床上入睡直到活动不再是 `REST`。
    SleepInBed { next_ok_start_time: i64 },
    /// `SetClosestHomeAsWalkTarget`：`OneShot`，无 `HOME` 记忆时找最近 5 张床并走去。
    SetClosestHomeAsWalkTarget(Box<ClosestHomeState>),
    /// `InsideBrownianWalk`：`OneShot`，看不到天空时在 3×3×3 范围内随机走一格。
    InsideBrownianWalk { speed: f32 },
    /// `LocateHidingPlace.create(radius, speed, closeEnough)`：`OneShot`，找藏身床位并走去。
    LocateHidingPlace {
        radius: i32,
        speed: f32,
        close_enough: i32,
    },
    /// `SetHiddenState.create(stayHiddenSeconds, closeEnough)`：`OneShot`，藏身计时与钟声超时退出 `HIDE`。
    SetHiddenState {
        stay_hidden_ticks: i32,
        close_enough_dist: i32,
        ticks_hidden: i32,
    },
    /// `AcquirePoi`：最近 5 候选 + 一次多目标 A\* + 失败按候选建 `JitteredLinearRetry`。
    AcquirePoi(Box<AcquirePoiState>),
    /// `GoToPotentialJobSite`：`Behavior(1200, 1200)`，走向潜在工作站，停止时若未认领则归还票。
    GoToPotentialJobSite { speed: f32 },
    /// `AssignProfessionFromJobSite`：`OneShot`，2 格内认领工作站、发事件 14、设职业并重建大脑。
    AssignProfessionFromJobSite,
    /// `ValidateNearbyPoi`：`OneShot`，16 格内校验 POI 仍有效且床未被他人占用。
    ValidateNearbyPoi(ValidatePoiSlot),
    /// `YieldJobSite`：`OneShot`，无业村民把潜在工作站让给附近已有对应职业的同伴。
    YieldJobSite { speed: f32 },
    /// `ResetProfession`：`OneShot`，失去工作站且无经验、1 级时变回无业并重建大脑。
    ResetProfession,
    /// `PoiCompetitorScan`：`OneShot`，多个同职业村民共享同一工作站时高经验者胜出。
    PoiCompetitorScan,
    /// `GoToWantedItem.create(speed, false, maxDist)`：`OneShot`，走向 4 格内想捡的掉落物。
    GoToWantedItem { speed: f32, max_dist: i32 },
    /// `WorkAtPoi` / `WorkAtComposter`：`Behavior(60, 60)`，300 刻冷却、1/2 概率、1.73 格内工作。
    WorkAtPoi { is_composter: bool, last_check: i64 },
    /// `StrollAroundPoi.create(memory, speed, maxDist)`：`OneShot`，在 POI 周围 8×6 闲逛（180 刻冷却）。
    StrollAroundPoi {
        memory: MemoryType,
        speed: f32,
        max_dist: i32,
        next_ok_start: i64,
    },
    /// `StrollToPoi.create(memory, speed, closeEnough, maxDist)`：`OneShot`，走向 POI（80 刻冷却）。
    StrollToPoi {
        memory: MemoryType,
        speed: f32,
        close_enough: i32,
        max_dist: i32,
        next_ok_start: i64,
    },
    /// `StrollToPoiList.create(listMemory, speed, closeEnough, maxDist, primaryMemory)`：`OneShot`，
    /// 随机选一处副 POI（耕地）走去（100 刻冷却）。
    StrollToPoiList {
        list_memory: MemoryType,
        primary_memory: MemoryType,
        speed: f32,
        close_enough: i32,
        max_dist: i32,
        next_ok_start: i64,
    },
    /// `HarvestFarmland`：`Behavior(60, 60)`，农民收割成熟作物并播种。
    HarvestFarmland(Box<HarvestFarmlandState>),
    /// `UseBonemeal`：`Behavior(60, 60)`，农民对未成熟作物施骨粉。
    UseBonemeal(Box<UseBonemealState>),
    /// `InteractWith.of(VILLAGER, 8, Villager::canBreed, AgeableMob::canBreed, BREED_TARGET,
    /// speed, 2)`：`OneShot`，找看得见的、能繁殖的村民当伴侣。
    InteractWithBreed { speed: f32 },
    /// `VillagerMakeLove`：`Behavior(350, 350)`，凑近、到点吃饭找床生孩子。
    MakeLove { birth_timestamp: i64 },
    /// `TradeWithVillager`：`Behavior(60, 60)`，凑近传八卦、分食物和职业物品。
    TradeWithVillager(Box<TradeWithVillagerState>),
    /// `InteractWithDoor.create()`：`OneShot`，开路径上的门、关走过的门。
    InteractWithDoor(Box<DoorState>),
    /// `ShowTradesToPlayer(400, 1600)`：举起玩家手里东西能换到的物品。
    ShowTradesToPlayer(Box<ShowTradesState>),
    /// `SetLookAndInteract.create(PLAYER, 4)`：`OneShot`，4 格内看得见的玩家当交互对象。
    SetLookAndInteractPlayer,
    /// `GiveGiftToHero(100)`：给村庄英雄扔礼物。
    GiveGiftToHero(Box<GiftState>),
    /// `PlayTagWithOtherKids.create()`：`OneShot`，小孩互相追着玩。
    PlayTagWithOtherKids,
    /// `JumpOnBed(speed)`：`Behavior(60, 60)`，`timedOut` 恒假；小孩走到床上蹦几下。
    JumpOnBed(Box<JumpOnBedState>),
}

const REQ_CALM_DOWN: &[(MemoryType, MemoryStatus)] = &[
    (HurtBy, Registered),
    (HurtByEntity, Registered),
    (NearestHostile, Registered),
];
const REQ_AWAY_HOSTILE: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (NearestHostile, ValuePresent)];
const REQ_AWAY_HURT_BY: &[(MemoryType, MemoryStatus)] =
    &[(WalkTarget, Registered), (HurtByEntity, ValuePresent)];
const REQ_LOOK_ENTITY: &[(MemoryType, MemoryStatus)] = &[
    (LookTarget, ValueAbsent),
    (NearestVisibleLivingEntities, ValuePresent),
];
const REQ_HEARD_BELL: &[(MemoryType, MemoryStatus)] = &[(HeardBellTime, ValuePresent)];

impl Behavior {
    pub(crate) fn class(&self) -> Class {
        match self {
            Self::PanicTrigger
            | Self::WorkAtPoi { .. }
            | Self::HarvestFarmland(_)
            | Self::UseBonemeal(_)
            | Self::SleepInBed { .. } => Class::Timed { min: 60, max: 60 },
            Self::GoToPotentialJobSite { .. } => Class::Timed {
                min: 1200,
                max: 1200,
            },
            Self::LookAndFollowTradingPlayerSink { .. } => Class::Timed {
                min: i32::MAX,
                max: i32::MAX,
            },
            Self::CelebrateVillagersSurvivedRaid => Class::Timed { min: 600, max: 600 },
            Self::MakeLove { .. } => Class::Timed { min: 350, max: 350 },
            Self::TradeWithVillager(_) => Class::Timed { min: 60, max: 60 },
            Self::ShowTradesToPlayer(_) => Class::Timed {
                min: 400,
                max: 1600,
            },
            Self::GiveGiftToHero(_) => Class::Timed { min: 100, max: 100 },
            Self::JumpOnBed(_) => Class::Timed { min: 60, max: 60 },
            _ => Class::OneShot,
        }
    }

    pub(crate) fn required(&self) -> &[(MemoryType, MemoryStatus)] {
        match self {
            Self::PanicTrigger
            | Self::UpdateActivityFromSchedule
            | Self::SetRaidStatus
            | Self::WakeUp
            | Self::ResetRaidStatus
            | Self::CelebrateVillagersSurvivedRaid
            | Self::RaidCelebrateTriggerGate(_)
            | Self::MeetTriggerGate(_)
            | Self::PreRaidTriggerGate(_) => &[],
            Self::SleepInBed { .. } => REQ_SLEEP_IN_BED,
            Self::SetClosestHomeAsWalkTarget(_) => REQ_CLOSEST_HOME,
            Self::InsideBrownianWalk { .. } => REQ_WALK_ABSENT,
            Self::LocateHidingPlace { .. } | Self::RaidLocateHidingPlace { .. } => {
                REQ_LOCATE_HIDING
            }
            Self::RingBell => REQ_MEETING_PRESENT,
            Self::SetHiddenState { .. } => REQ_SET_HIDDEN,
            Self::CalmDown => REQ_CALM_DOWN,
            Self::WalkAwayFromEntity { memory, .. } => match memory {
                NearestHostile => REQ_AWAY_HOSTILE,
                _ => REQ_AWAY_HURT_BY,
            },
            Self::VillageBoundRandomStroll { .. } | Self::GoToClosestVillage { .. } => {
                REQ_WALK_ABSENT
            }
            Self::SetEntityLookTarget { .. } => REQ_LOOK_ENTITY,
            Self::InteractWith { .. } => REQ_INTERACT_TARGET,
            Self::ReactToBell => REQ_HEARD_BELL,
            Self::WalkTargetFromBlockMemory { memory, .. } => match memory {
                JobSite => REQ_WALK_FROM_JOB,
                Home => REQ_WALK_FROM_HOME,
                _ => REQ_WALK_FROM_MEETING,
            },
            Self::AcquirePoi(state) => state.slot.required(),
            Self::GoToPotentialJobSite { .. } => REQ_POTENTIAL_JOB_PRESENT,
            Self::AssignProfessionFromJobSite => REQ_ASSIGN_PROF,
            Self::ValidateNearbyPoi(slot) => slot.required(),
            Self::YieldJobSite { .. } => REQ_YIELD_JOB,
            Self::ResetProfession => REQ_RESET_PROF,
            Self::PoiCompetitorScan => REQ_POI_COMPETITOR,
            Self::GoToWantedItem { .. } => REQ_WANTED_ITEM,
            Self::WorkAtPoi { .. } => REQ_WORK_AT_POI,
            Self::StrollAroundPoi { memory, .. } | Self::StrollToPoi { memory, .. } => match memory
            {
                JobSite => REQ_STROLL_JOB,
                _ => REQ_STROLL_MEETING,
            },
            Self::StrollToPoiList { .. } => REQ_STROLL_SECONDARY,
            Self::HarvestFarmland(_) => REQ_HARVEST_FARMLAND,
            Self::UseBonemeal(_) => REQ_USE_BONEMEAL,
            Self::LookAndFollowTradingPlayerSink { .. } => REQ_TRADING_SINK,
            Self::InteractWithBreed { .. } => REQ_INTERACT_BREED,
            Self::MakeLove { .. } => REQ_MAKE_LOVE,
            Self::TradeWithVillager(_) => REQ_TRADE_VILLAGER,
            Self::InteractWithDoor(_) => REQ_DOOR,
            Self::ShowTradesToPlayer(_) => REQ_INTERACTION_PRESENT,
            Self::SetLookAndInteractPlayer => REQ_LOOK_INTERACT,
            Self::GiveGiftToHero(_) => REQ_GIVE_GIFT,
            Self::PlayTagWithOtherKids => REQ_PLAY_TAG,
            Self::JumpOnBed(_) => REQ_JUMP_ON_BED,
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::PanicTrigger => "VillagerPanicTrigger",
            Self::GoToPotentialJobSite { .. } => "GoToPotentialJobSite",
            Self::WorkAtPoi {
                is_composter: true, ..
            } => "WorkAtComposter",
            Self::WorkAtPoi {
                is_composter: false,
                ..
            } => "WorkAtPoi",
            Self::HarvestFarmland(_) => "HarvestFarmland",
            Self::UseBonemeal(_) => "UseBonemeal",
            Self::SleepInBed { .. } => "SleepInBed",
            Self::LookAndFollowTradingPlayerSink { .. } => "LookAndFollowTradingPlayerSink",
            Self::CelebrateVillagersSurvivedRaid => "CelebrateVillagersSurvivedRaid",
            Self::MakeLove { .. } => "VillagerMakeLove",
            Self::TradeWithVillager(_) => "TradeWithVillager",
            Self::ShowTradesToPlayer(_) => "ShowTradesToPlayer",
            Self::GiveGiftToHero(_) => "GiveGiftToHero",
            Self::JumpOnBed(_) => "JumpOnBed",
            _ => "OneShot",
        }
    }

    pub(crate) fn extra_start(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::PanicTrigger => true,
            Self::LookAndFollowTradingPlayerSink { .. } => trading_sink_can_use(cx),
            Self::GoToPotentialJobSite { .. } => matches!(
                cx.active_non_core_activity(),
                None | Some(Activity::Idle | Activity::Work | Activity::Play)
            ),
            Self::WorkAtPoi { last_check, .. } => {
                if cx.time - *last_check < 300 {
                    return false;
                }
                if cx.level_next_int(2) != 0 {
                    return false;
                }
                *last_check = cx.time;
                cx.memories.global_pos(JobSite).is_some_and(|gp| {
                    gp.dimension == cx.dimension_key()
                        && closer_to_center_than(gp.pos, cx.me.position, 1.73)
                })
            }
            Self::HarvestFarmland(state) => harvest_extra_start(state, cx),
            Self::UseBonemeal(state) => bonemeal_extra_start(state, cx),
            Self::SleepInBed { .. } => sleep_extra_start(cx),
            Self::CelebrateVillagersSurvivedRaid => celebrate_can_use(cx),
            Self::MakeLove { .. } => is_breeding_possible(cx),
            Self::TradeWithVillager(_) => target_is_valid_villager(cx, InteractionTarget).is_some(),
            Self::ShowTradesToPlayer(_) => show_trades_can_use(cx),
            Self::JumpOnBed(_) => cx.mob.is_baby() && near_bed(cx),
            Self::GiveGiftToHero(state) => {
                if nearest_targetable_hero(cx).is_none() {
                    return false;
                }
                if state.time_until_next_gift > 0 {
                    state.time_until_next_gift -= 1;
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn start(&mut self, cx: &mut Cx) {
        match self {
            Self::LookAndFollowTradingPlayerSink { speed } => follow_trading_player(cx, *speed),
            Self::PanicTrigger => {
                if is_hurt(cx) || has_hostile(cx) {
                    if !cx.is_active(Activity::Panic) {
                        cx.memories.erase(Path);
                        cx.memories.erase(WalkTarget);
                        cx.memories.erase(LookTarget);
                        cx.memories.erase(BreedTarget);
                        cx.memories.erase(InteractionTarget);
                    }
                    cx.set_active_activity_if_possible(Activity::Panic);
                }
            }
            Self::WorkAtPoi { is_composter, .. } => {
                cx.memories.set(LastWorkedAtPoi, MemoryValue::Long(cx.time));
                if let Some(gp) = cx.memories.global_pos(JobSite).cloned() {
                    cx.memories.set(
                        LookTarget,
                        MemoryValue::Look(PositionTracker::at_block(gp.pos)),
                    );
                }
                if let Some(sound) = villager::work_sound(cx.mob.villager.profession) {
                    living::make_sound(cx.me, cx.mob, sound);
                }
                if *is_composter {
                    use_composter_workstation(cx);
                }
                // `Villager.shouldRestock(ServerLevel)` 的 `day` 来自 OVERWORLD_DAY
                // 时间线的周期数（`clockTicks / 24000`），与 game_time 不是同一个时钟。
                // `Villager.shouldRestock(ServerLevel)`'s `day` is the OVERWORLD_DAY
                // timeline period count (`clockTicks / 24000`), a different clock from
                // game_time.
                let day = cx.ctx.blocks().clock_ticks() / 24_000;
                let trading = villager::trading_price(&cx.mob.villager, cx.ctx.blocks());
                // 交易中补货会 `updateSpecialPrices`，交易界面要重发交易表；不在交易时不复制。
                // A restock while trading runs `updateSpecialPrices` and the screen needs the
                // offers again; nothing is copied when not trading.
                // `shouldRestock` 里读交易表的两处都是 `getOffers()`：还没生成就当场生成。
                // Both offer reads inside `shouldRestock` are `getOffers()`, which
                // generates missing offers on the spot.
                if cx.mob.villager.offers.is_none()
                    && cx.mob.villager.restock_reads_offers(cx.time, day)
                {
                    villager::ensure_offers(cx.me, cx.mob, cx.ctx);
                }
                let before = trading.map(|_| cx.mob.villager.offers.clone());
                if cx.mob.villager.should_restock(cx.time, day, trading) {
                    cx.mob.villager.restock(cx.time, trading);
                }
                if before.is_some_and(|before| before != cx.mob.villager.offers) {
                    villager::notify_offers_changed(cx.mob);
                }
            }
            Self::HarvestFarmland(state) => {
                if cx.time > state.next_ok_start
                    && let Some(pos) = state.above_farmland
                {
                    cx.memories.set(
                        LookTarget,
                        MemoryValue::Look(PositionTracker::at_block(pos)),
                    );
                    cx.memories.set(
                        WalkTarget,
                        MemoryValue::Walk(WalkTarget {
                            target: PositionTracker::at_block(pos),
                            speed: 0.5,
                            close_enough: 1,
                        }),
                    );
                }
            }
            Self::UseBonemeal(state) => {
                set_bonemeal_crop_target(state.crop_pos, cx);
                // `setItemSlot(MAINHAND, 骨粉)`：骨粉没有 `equippable`，`onEquipItem` 发 `UNEQUIP`。
                // `setItemSlot(MAINHAND, bone meal)`: no `equippable`, so `onEquipItem` emits `UNEQUIP`.
                set_main_hand(cx, ItemStack::new(items::BONE_MEAL, 1));
                state.next_work_cycle = cx.time;
                state.time_worked = 0;
            }
            Self::MakeLove { birth_timestamp } => make_love_start(birth_timestamp, cx),
            Self::TradeWithVillager(state) => trade_with_villager_start(state, cx),
            Self::ShowTradesToPlayer(state) => {
                show_trades_look_at_target(cx);
                state.cycle_counter = 0;
                state.display_index = 0;
                state.look_time = 40;
            }
            Self::JumpOnBed(state) => jump_on_bed_start(state, cx),
            Self::GiveGiftToHero(state) => {
                state.gift_given_during_this_run = false;
                state.time_since_start = cx.time;
                if let Some(hero) = nearest_targetable_hero(cx) {
                    cx.memories
                        .set(InteractionTarget, MemoryValue::Entity(hero));
                    look_at_entity(cx, hero);
                }
            }
            Self::SleepInBed { next_ok_start_time } => {
                if cx.time > *next_ok_start_time
                    && let Some(gp) = cx.memories.global_pos(Home).cloned()
                {
                    if villager::start_sleeping(cx.me, cx.mob, cx.ctx, gp.pos) {
                        cx.memories.set(LastSlept, MemoryValue::Long(cx.time));
                    }
                    cx.memories.erase(WalkTarget);
                    cx.memories.erase(CantReachWalkTargetSince);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn can_still_use(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::LookAndFollowTradingPlayerSink { .. } => trading_sink_can_use(cx),
            Self::PanicTrigger => is_hurt(cx) || has_hostile(cx),
            Self::GoToPotentialJobSite { .. } => cx.memories.has(PotentialJobSite),
            Self::WorkAtPoi { .. } => cx.memories.global_pos(JobSite).is_some_and(|gp| {
                gp.dimension == cx.dimension_key()
                    && closer_to_center_than(gp.pos, cx.me.position, 1.73)
            }),
            Self::HarvestFarmland(state) => state.time_worked < 200,
            Self::UseBonemeal(state) => state.time_worked < 80 && state.crop_pos.is_some(),
            Self::SleepInBed { .. } => cx.memories.global_pos(Home).is_some_and(|gp| {
                cx.is_active(Activity::Rest)
                    && cx.me.position.y > f64::from(gp.pos.y) + 0.4
                    && closer_to_center_than(gp.pos, cx.me.position, 1.14)
            }),
            Self::CelebrateVillagersSurvivedRaid => celebrate_can_continue(cx),
            Self::MakeLove { birth_timestamp } => {
                cx.time <= *birth_timestamp && is_breeding_possible(cx)
            }
            Self::TradeWithVillager(_) => target_is_valid_villager(cx, InteractionTarget).is_some(),
            Self::ShowTradesToPlayer(state) => {
                show_trades_can_use(cx) && state.look_time > 0 && cx.memories.has(InteractionTarget)
            }
            Self::GiveGiftToHero(state) => {
                nearest_targetable_hero(cx).is_some() && !state.gift_given_during_this_run
            }
            Self::JumpOnBed(state) => jump_on_bed_can_still_use(state, cx),
            _ => false,
        }
    }

    pub(crate) fn tick(&mut self, cx: &mut Cx) {
        match self {
            Self::LookAndFollowTradingPlayerSink { speed } => follow_trading_player(cx, *speed),
            Self::PanicTrigger => {
                // `VillagerPanicTrigger.tick`：`gameTime % 100 == 0` 时 `spawnGolemIfNeeded(3)`。
                // `VillagerPanicTrigger.tick`: `spawnGolemIfNeeded(3)` when `gameTime % 100 == 0`.
                if cx.time % 100 == 0 {
                    spawn_golem_if_needed(cx, 3);
                }
            }
            Self::MakeLove { birth_timestamp } => make_love_tick(*birth_timestamp, cx),
            Self::TradeWithVillager(state) => trade_with_villager_tick(state, cx),
            Self::ShowTradesToPlayer(state) => show_trades_tick(state, cx),
            Self::GiveGiftToHero(state) => gift_tick(state, cx),
            Self::JumpOnBed(state) => jump_on_bed_tick(state, cx),
            Self::GoToPotentialJobSite { speed } => {
                if let Some(gp) = cx.memories.global_pos(PotentialJobSite).cloned() {
                    set_walk_and_look_target_block(cx, gp.pos, *speed, 1);
                }
            }
            Self::HarvestFarmland(state) => harvest_tick(state, cx),
            Self::UseBonemeal(state) => bonemeal_tick(state, cx),
            Self::CelebrateVillagersSurvivedRaid => celebrate_tick(cx),
            _ => {}
        }
    }

    pub(crate) fn stop(&mut self, cx: &mut Cx) {
        match self {
            Self::LookAndFollowTradingPlayerSink { .. } => {
                cx.memories.erase(WalkTarget);
                cx.memories.erase(LookTarget);
            }
            Self::GoToPotentialJobSite { .. } => {
                if let Some(gp) = cx.memories.global_pos(PotentialJobSite) {
                    villager::release_remembered_poi(cx.me, cx.ctx, gp, u32::MAX);
                }
                cx.memories.erase(PotentialJobSite);
            }
            Self::HarvestFarmland(state) => {
                cx.memories.erase(LookTarget);
                cx.memories.erase(WalkTarget);
                state.time_worked = 0;
                state.next_ok_start = cx.time + 40;
            }
            Self::UseBonemeal(state) => {
                set_main_hand(cx, ItemStack::empty());
                state.last_session = i64::from(cx.me.tick_count);
            }
            Self::SleepInBed { next_ok_start_time } if cx.mob.villager.sleeping => {
                villager::stop_sleeping(cx.me, cx.mob, Some(cx.memories), cx.ctx);
                *next_ok_start_time = cx.time + 40;
            }
            Self::CelebrateVillagersSurvivedRaid => {
                cx.update_activity_from_schedule();
            }
            Self::MakeLove { .. } => cx.memories.erase(BreedTarget),
            Self::TradeWithVillager(_) => cx.memories.erase(InteractionTarget),
            Self::ShowTradesToPlayer(state) => {
                cx.memories.erase(InteractionTarget);
                clear_held_item(cx);
                state.player_item = None;
            }
            Self::JumpOnBed(state) => {
                state.target_bed = None;
                state.remaining_time_to_reach_bed = 0;
                state.remaining_jumps = 0;
                state.remaining_cooldown_until_next_jump = 0;
            }
            Self::GiveGiftToHero(state) => {
                state.time_until_next_gift = 600 + cx.level_next_int(6001);
                cx.memories.erase(InteractionTarget);
                cx.memories.erase(WalkTarget);
                cx.memories.erase(LookTarget);
            }
            _ => {}
        }
    }

    pub(crate) fn trigger(&mut self, cx: &mut Cx) -> bool {
        match self {
            Self::UpdateActivityFromSchedule => {
                cx.update_activity_from_schedule();
                true
            }
            Self::CalmDown => {
                let self_pos = cx.me.position;
                let hurt_entity_close = cx
                    .memories
                    .entity(HurtByEntity)
                    .and_then(|uid| sensor::living(cx, uid))
                    .is_some_and(|view| view.position.distance_to_sqr(self_pos) <= 36.0);
                let stay_panicked =
                    cx.memories.has(HurtBy) || cx.memories.has(NearestHostile) || hurt_entity_close;
                if !stay_panicked {
                    cx.memories.erase(HurtBy);
                    cx.memories.erase(HurtByEntity);
                    cx.update_activity_from_schedule();
                }
                true
            }
            Self::WalkAwayFromEntity {
                memory,
                speed,
                desired_distance,
                check_no_walk_target,
            } => {
                let walk = cx.memories.walk_target();
                if walk.is_some() && !*check_no_walk_target {
                    return false;
                }
                let Some(uid) = cx.memories.entity(*memory) else {
                    return false;
                };
                let Some(view) = sensor::living(cx, uid) else {
                    return false;
                };
                let pos = cx.me.position;
                let target_pos = view.position;
                let limit = f64::from(*desired_distance);
                if pos.distance_to_sqr(target_pos) >= limit * limit {
                    return false;
                }
                if let Some(existing) = walk
                    && existing.speed == *speed
                    && let Some(existing_pos) = current_position(cx, existing.target)
                {
                    let to_walk = existing_pos.subtract(pos);
                    let to_threat = target_pos.subtract(pos);
                    let dot =
                        to_walk.x * to_threat.x + to_walk.y * to_threat.y + to_walk.z * to_threat.z;
                    if dot < 0.0 {
                        return false;
                    }
                }
                for _ in 0..10 {
                    if let Some(away) = goals::land_random_pos_away(
                        cx.me,
                        cx.mob,
                        cx.ctx.blocks(),
                        16,
                        7,
                        target_pos,
                    ) {
                        cx.memories.set(
                            WalkTarget,
                            MemoryValue::Walk(WalkTarget::to_point(away, *speed, 0)),
                        );
                        break;
                    }
                }
                true
            }
            Self::VillageBoundRandomStroll {
                speed,
                max_xz,
                max_y,
            } => trigger_village_bound_random_stroll(*speed, *max_xz, *max_y, cx),
            Self::GoToClosestVillage {
                speed,
                close_enough,
            } => {
                let block_pos = cx.me.block_position();
                let blocks = cx.ctx.blocks();
                if blocks.poi_is_close_to_village(block_pos, 1) {
                    return false;
                }
                let current_dist = blocks.poi_sections_to_village(block_pos);
                let mut best: Option<Vec3> = None;
                for _ in 0..5 {
                    let candidate =
                        goals::land_random_pos_weighted(cx.me, cx.mob, blocks, 15, 7, |pos| {
                            -f64::from(blocks.poi_sections_to_village(pos))
                        });
                    let Some(candidate) = candidate else {
                        continue;
                    };
                    let dist = blocks.poi_sections_to_village(BlockPos::containing(candidate));
                    if dist < current_dist {
                        best = Some(candidate);
                        break;
                    } else if dist == current_dist {
                        best = Some(candidate);
                    }
                }
                if let Some(target) = best {
                    cx.memories.set(
                        WalkTarget,
                        MemoryValue::Walk(WalkTarget::to_point(target, *speed, *close_enough)),
                    );
                }
                true
            }
            Self::SetRaidStatus => {
                // `SetRaidStatus`：每刻抽 `level.random.nextInt(20)` 保持世界随机序列
                // 对齐；命中时按 `ServerLevel.getRaidAt(pos)` 切 PRE_RAID / RAID。
                //
                // `SetRaidStatus`: draw `level.random.nextInt(20)` every tick to keep the
                // level RNG in step; on a hit, switch to PRE_RAID / RAID per
                // `ServerLevel.getRaidAt(pos)`.
                if cx.level_next_int(20) != 0 {
                    return false;
                }
                let pos = BlockPos::containing(cx.me.position);
                if let Some(raid) = cx.ctx.blocks().raid_at(pos) {
                    let activity = if !raid.has_first_wave_spawned || raid.is_between_waves {
                        Activity::PreRaid
                    } else {
                        Activity::Raid
                    };
                    cx.set_default_activity(activity);
                    cx.set_active_activity_if_possible(activity);
                }
                true
            }
            Self::RingBell => {
                // `RingBell`：每刻先抽 `level.random.nextFloat()`（不管距离和钟都取数），
                // 大于 0.95 且 MEETING_POINT 在 3 格内且那一格是钟才敲。
                //
                // `RingBell`: draw `level.random.nextFloat()` every tick, then ring only
                // past 0.95 when the meeting point is within 3 blocks and holds a bell.
                if cx.ctx.blocks().level_random_float() <= 0.95 {
                    return true;
                }
                let Some(gp) = cx.memories.global_pos(MeetingPoint).cloned() else {
                    return true;
                };
                if gp.dimension != cx.dimension_key()
                    || !closer_to_center_than(gp.pos, cx.me.position, 3.0)
                {
                    return true;
                }
                if cx.ctx.blocks().block_state(gp.pos).is(blocks::BELL) {
                    cx.ctx.emit(Command::RingBell { pos: gp.pos }, cx.me);
                }
                true
            }
            Self::ResetRaidStatus => {
                // `ResetRaidStatus`：每刻抽 `level.random.nextInt(20)`，命中且袭击
                // 不在 / 已停 / 判负时回 IDLE 并按日程刷新。
                //
                // `ResetRaidStatus`: draw `nextInt(20)`; on a hit, reset to IDLE when
                // the raid is absent, stopped or lost.
                if cx.level_next_int(20) != 0 {
                    return false;
                }
                let pos = BlockPos::containing(cx.me.position);
                let gone = cx
                    .ctx
                    .blocks()
                    .raid_at(pos)
                    .is_none_or(|raid| raid.is_stopped || raid.is_loss);
                if gone {
                    cx.set_default_activity(Activity::Idle);
                    cx.update_activity_from_schedule();
                }
                true
            }
            Self::RaidLocateHidingPlace {
                radius,
                speed,
                close_enough,
            } => {
                // `LocateHidingPlace` 带「袭击进行中」的前置：只在袭击活跃且未定胜负时躲。
                let pos = BlockPos::containing(cx.me.position);
                let active = cx
                    .ctx
                    .blocks()
                    .raid_at(pos)
                    .is_some_and(|raid| raid.active && !raid.is_victory && !raid.is_loss);
                if !active {
                    return false;
                }
                trigger_locate_hiding_place(*radius, *speed, *close_enough, cx)
            }
            Self::RaidCelebrateTriggerGate(state) => trigger_raid_celebrate_gate(state, cx),
            Self::SetEntityLookTarget { filter, max_dist } => {
                let max_sqr = f64::from(*max_dist * *max_dist);
                let self_pos = cx.me.position;
                let target = filter.closest(cx, |view, me| {
                    view.position.distance_to_sqr(self_pos) <= max_sqr
                        && !me.passengers.contains(&view.uid)
                });
                let Some(uid) = target else {
                    return false;
                };
                cx.memories.set(
                    LookTarget,
                    MemoryValue::Look(PositionTracker::Entity {
                        uid,
                        track_eye: true,
                        target_eye: false,
                    }),
                );
                true
            }
            Self::InteractWith {
                kind,
                max_dist,
                speed,
                close_enough,
            } => {
                let kind = *kind;
                // 官方先用 contains 判断是否有可见的该类型实体，没有就不触发。
                if LookFilter::Mob(kind).closest(cx, |_, _| true).is_none() {
                    return false;
                }
                let max_sqr = f64::from(*max_dist * *max_dist);
                let self_pos = cx.me.position;
                let target = LookFilter::Mob(kind).closest(cx, |view, _| {
                    view.position.distance_to_sqr(self_pos) <= max_sqr
                });
                if let Some(uid) = target {
                    cx.memories.set(InteractionTarget, MemoryValue::Entity(uid));
                    cx.memories.set(
                        LookTarget,
                        MemoryValue::Look(PositionTracker::Entity {
                            uid,
                            track_eye: true,
                            target_eye: false,
                        }),
                    );
                    cx.memories.set(
                        WalkTarget,
                        MemoryValue::Walk(WalkTarget {
                            target: PositionTracker::Entity {
                                uid,
                                track_eye: false,
                                target_eye: false,
                            },
                            speed: *speed,
                            close_enough: *close_enough,
                        }),
                    );
                }
                true
            }
            Self::WakeUp => {
                if cx.is_active(Activity::Rest) || !cx.mob.villager.sleeping {
                    return false;
                }
                villager::stop_sleeping(cx.me, cx.mob, Some(cx.memories), cx.ctx);
                true
            }
            Self::ReactToBell => {
                // 官方 `ReactToBell`：有活跃袭击时不切 HIDE（钟声由 PRE_RAID 的
                // `RingBell` 处理）；只在平时听到钟声才躲。
                //
                // Official `ReactToBell`: an active raid suppresses the HIDE switch
                // (PRE_RAID's `RingBell` handles bells); only hide outside raids.
                let pos = BlockPos::containing(cx.me.position);
                if cx.ctx.blocks().raid_at(pos).is_none() {
                    cx.set_active_activity_if_possible(Activity::Hide);
                }
                true
            }
            Self::WalkTargetFromBlockMemory {
                memory,
                speed,
                close_enough,
                too_far_distance,
                too_long_unreachable,
            } => trigger_walk_target_from_block_memory(
                *memory,
                *speed,
                *close_enough,
                *too_far_distance,
                *too_long_unreachable,
                cx,
            ),
            Self::PreRaidTriggerGate(state) => trigger_pre_raid_gate(state, cx),
            Self::MeetTriggerGate(state) => trigger_meet_gate(state, cx),
            Self::SetClosestHomeAsWalkTarget(state) => trigger_closest_home(state, cx),
            Self::InsideBrownianWalk { speed } => trigger_inside_brownian_walk(*speed, cx),
            Self::LocateHidingPlace {
                radius,
                speed,
                close_enough,
            } => trigger_locate_hiding_place(*radius, *speed, *close_enough, cx),
            Self::SetHiddenState {
                stay_hidden_ticks,
                close_enough_dist,
                ticks_hidden,
            } => trigger_set_hidden_state(*stay_hidden_ticks, *close_enough_dist, ticks_hidden, cx),
            Self::AcquirePoi(state) => trigger_acquire_poi(state, cx),
            Self::AssignProfessionFromJobSite => trigger_assign_profession(cx),
            Self::ValidateNearbyPoi(slot) => trigger_validate_nearby_poi(*slot, cx),
            Self::YieldJobSite { speed } => trigger_yield_job_site(*speed, cx),
            Self::ResetProfession => trigger_reset_profession(cx),
            Self::PoiCompetitorScan => trigger_poi_competitor_scan(cx),
            Self::GoToWantedItem { speed, max_dist } => {
                trigger_go_to_wanted_item(*speed, *max_dist, cx)
            }
            Self::StrollAroundPoi {
                memory,
                speed,
                max_dist,
                next_ok_start,
            } => trigger_stroll_around_poi(*memory, *speed, *max_dist, next_ok_start, cx),
            Self::StrollToPoi {
                memory,
                speed,
                close_enough,
                max_dist,
                next_ok_start,
            } => {
                trigger_stroll_to_poi(*memory, *speed, *close_enough, *max_dist, next_ok_start, cx)
            }
            Self::StrollToPoiList {
                list_memory,
                primary_memory,
                speed,
                close_enough,
                max_dist,
                next_ok_start,
            } => trigger_stroll_to_poi_list(
                *list_memory,
                *primary_memory,
                *speed,
                *close_enough,
                *max_dist,
                next_ok_start,
                cx,
            ),
            Self::InteractWithBreed { speed } => trigger_interact_with_breed(*speed, cx),
            Self::InteractWithDoor(state) => trigger_interact_with_door(state, cx),
            Self::PlayTagWithOtherKids => trigger_play_tag(cx),
            Self::SetLookAndInteractPlayer => trigger_set_look_and_interact_player(cx),
            Self::PanicTrigger
            | Self::GoToPotentialJobSite { .. }
            | Self::WorkAtPoi { .. }
            | Self::HarvestFarmland(_)
            | Self::UseBonemeal(_)
            | Self::SleepInBed { .. }
            | Self::LookAndFollowTradingPlayerSink { .. }
            | Self::CelebrateVillagersSurvivedRaid
            | Self::MakeLove { .. }
            | Self::TradeWithVillager(_)
            | Self::ShowTradesToPlayer(_)
            | Self::GiveGiftToHero(_)
            | Self::JumpOnBed(_) => false,
        }
    }
}

fn trigger_go_to_wanted_item(speed: f32, max_dist: i32, cx: &mut Cx) -> bool {
    if cx.memories.has(ItemPickupCooldownTicks) || !cx.mob.can_pick_up_loot {
        return false;
    }
    // 官方记忆里持有 ItemEntity 对象本体；被捡走后它只是 isRemoved，位置和距离仍可读。
    // Vanilla holds the ItemEntity object itself: after pickup it is merely removed,
    // while position and distance remain readable.
    let Some((item_uid, remembered_pos)) = cx.memories.wanted_item() else {
        return false;
    };
    let mut item_pos = remembered_pos;
    let mut in_world = false;
    cx.ctx.with_other(item_uid, &mut |public| {
        if !public.removed {
            item_pos = public.position;
            in_world = true;
        }
    });
    let max_d = f64::from(max_dist);
    if item_pos.distance_to_sqr(cx.me.position) >= max_d * max_d {
        return false;
    }
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Item {
            uid: item_uid,
            pos: item_pos,
            track_eye: true,
            target_eye: false,
        }),
    );
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::Item {
                uid: item_uid,
                pos: item_pos,
                track_eye: false,
                target_eye: false,
            },
            speed,
            close_enough: 0,
        }),
    );
    let _ = in_world;
    true
}

pub(super) fn trigger_stroll_around_poi(
    memory: MemoryType,
    speed: f32,
    max_dist: i32,
    next_ok_start: &mut i64,
    cx: &mut Cx,
) -> bool {
    let Some(gp) = cx.memories.global_pos(memory) else {
        return false;
    };
    if gp.dimension != cx.dimension_key()
        || !closer_to_center_than(gp.pos, cx.me.position, f64::from(max_dist))
    {
        return false;
    }
    if cx.time <= *next_ok_start {
        return true;
    }
    let pos = goals::land_random_pos(cx.me, cx.mob, cx.ctx.blocks(), 8, 6);
    cx.memories.set_or_erase(
        WalkTarget,
        pos.map(|at| MemoryValue::Walk(WalkTarget::to_point(at, speed, 1))),
    );
    *next_ok_start = cx.time + 180;
    true
}

pub(super) fn trigger_stroll_to_poi(
    memory: MemoryType,
    speed: f32,
    close_enough: i32,
    max_dist: i32,
    next_ok_start: &mut i64,
    cx: &mut Cx,
) -> bool {
    let Some(gp) = cx.memories.global_pos(memory).cloned() else {
        return false;
    };
    if gp.dimension != cx.dimension_key()
        || !closer_to_center_than(gp.pos, cx.me.position, f64::from(max_dist))
    {
        return false;
    }
    if cx.time <= *next_ok_start {
        return true;
    }
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::at_block(gp.pos),
            speed,
            close_enough,
        }),
    );
    *next_ok_start = cx.time + 80;
    true
}

fn trigger_stroll_to_poi_list(
    list_memory: MemoryType,
    primary_memory: MemoryType,
    speed: f32,
    close_enough: i32,
    max_dist: i32,
    next_ok_start: &mut i64,
    cx: &mut Cx,
) -> bool {
    let list_len = match cx.memories.get(list_memory) {
        Some(MemoryValue::GlobalPosList(list)) => list.len(),
        _ => 0,
    };
    if list_len == 0 {
        return false;
    }
    let idx = cx.level_next_int(list_len as i32) as usize;
    let picked = match cx.memories.get(list_memory) {
        Some(MemoryValue::GlobalPosList(list)) => list.get(idx).cloned(),
        _ => None,
    };
    let Some(picked) = picked else {
        return false;
    };
    let Some(primary) = cx.memories.global_pos(primary_memory).cloned() else {
        return false;
    };
    if picked.dimension != cx.dimension_key()
        || !closer_to_center_than(primary.pos, cx.me.position, f64::from(max_dist))
    {
        return false;
    }
    if cx.time > *next_ok_start {
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::at_block(picked.pos),
                speed,
                close_enough,
            }),
        );
        *next_ok_start = cx.time + 100;
    }
    true
}

/// `WorkAtComposter.useWorkstation`：磨面包 + 堆肥。
fn use_composter_workstation(cx: &mut Cx) {
    let Some(gp) = cx.memories.global_pos(JobSite).cloned() else {
        return;
    };
    if !cx.ctx.blocks().block_state(gp.pos).is(blocks::COMPOSTER) {
        return;
    }
    // `makeBread`
    if cx.mob.villager.inventory.count_item(items::BREAD) <= 36 {
        let wheat = cx.mob.villager.inventory.count_item(items::WHEAT);
        let loaves = (wheat / 3).min(3);
        if loaves > 0 {
            let _ = cx
                .mob
                .villager
                .inventory
                .remove_item_type(items::WHEAT, loaves * 3);
            let leftover = cx
                .mob
                .villager
                .inventory
                .add_item(ItemStack::new(items::BREAD, loaves));
            if !leftover.is_empty() {
                let drop_pos =
                    Vec3::new(cx.me.position.x, cx.me.position.y + 0.5, cx.me.position.z);
                cx.ctx.emit(
                    Command::DropAtLocation {
                        pos: drop_pos,
                        stack: leftover,
                    },
                    cx.me,
                );
            }
        }
    }
    // `compostItems`
    compost_items_at_workstation(gp.pos, cx);
}

fn compost_items_at_workstation(pos: BlockPos, cx: &mut Cx) {
    use crate::behaviour::misc::{COMPOST_MAX_LEVEL, COMPOST_READY, roll_compost_layers};
    use crate::level::{CompostAttempt, CompostInput, CompostSource};
    use crate::state::LEVEL_COMPOSTER;

    const COMPOSTABLE_ITEMS: [i32; 2] = [items::WHEAT_SEEDS, items::BEETROOT_SEEDS];
    let mut initial_state = cx.ctx.blocks().block_state(pos);
    if !initial_state.is_a(mc_bamboo_data::BlockAncestor::ComposterBlock) {
        return;
    }
    if initial_state.get(LEVEL_COMPOSTER) == COMPOST_READY {
        cx.ctx.emit(Command::VillagerCompostExtract { pos }, cx.me);
        initial_state = initial_state.with(LEVEL_COMPOSTER, 0);
    }
    let initial_level = initial_state.get(LEVEL_COMPOSTER);
    let mut level = initial_level;
    let mut remaining = 20_i32;
    let mut seen = [0_i32; 2];
    for slot_idx in (0..villager::VillagerInventory::SIZE).rev() {
        if remaining <= 0 {
            break;
        }
        let stack = cx.mob.villager.inventory.get(slot_idx);
        let Some(kind_idx) = COMPOSTABLE_ITEMS.iter().position(|&id| id == stack.item) else {
            continue;
        };
        let count = stack.count;
        let total = seen[kind_idx] + count;
        seen[kind_idx] = total;
        let to_insert = (total - 10).min(remaining).min(count);
        if to_insert <= 0 {
            continue;
        }
        remaining -= to_insert;
        let Some(layers) = CompostInput::of(stack.item, Some(&stack)) else {
            continue;
        };
        for _ in 0..to_insert {
            if level < COMPOST_MAX_LEVEL {
                let attempt = CompostAttempt {
                    pos,
                    state: initial_state.with(LEVEL_COMPOSTER, level),
                    source: Some(CompostSource::Villager(cx.me.position)),
                    input: &layers,
                };
                let added = cx
                    .ctx
                    .blocks()
                    .compost_layers(attempt, None)
                    .unwrap_or_else(|| {
                        roll_compost_layers(&layers, level, |b| cx.level_next_int(b))
                    });
                if added > 0 {
                    level = level.wrapping_add(added).clamp(0, COMPOST_MAX_LEVEL);
                }
                cx.mob.villager.inventory.shrink_slot(slot_idx, 1);
            }
            if level == COMPOST_MAX_LEVEL {
                cx.ctx.emit(
                    Command::VillagerCompostFinish {
                        pos,
                        level,
                        success: level != initial_level,
                    },
                    cx.me,
                );
                return;
            }
        }
    }
    cx.ctx.emit(
        Command::VillagerCompostFinish {
            pos,
            level,
            success: level != initial_level,
        },
        cx.me,
    );
}

fn harvest_valid_pos(blocks: &dyn BlockView, pos: BlockPos) -> bool {
    let state = blocks.block_state(pos);
    let below = blocks.block_state(pos.below());
    is_crop_max_age(state) || (state.is_air() && below.is(blocks::FARMLAND))
}

fn pick_valid_farmland(state: &HarvestFarmlandState, cx: &mut Cx) -> Option<BlockPos> {
    if state.valid_farmland.is_empty() {
        None
    } else {
        let idx = cx.level_next_int(state.valid_farmland.len() as i32) as usize;
        state.valid_farmland.get(idx).copied()
    }
}

fn harvest_extra_start(state: &mut HarvestFarmlandState, cx: &mut Cx) -> bool {
    if !cx.ctx.blocks().block_game_rules().mob_griefing {
        return false;
    }
    if cx.mob.villager.profession != facts::profession_id("minecraft:farmer").unwrap_or(-1) {
        return false;
    }
    state.valid_farmland.clear();
    let pos = cx.me.position;
    let blocks = cx.ctx.blocks();
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let target = BlockPos::containing(Vec3::new(
                    pos.x + f64::from(dx),
                    pos.y + f64::from(dy),
                    pos.z + f64::from(dz),
                ));
                if harvest_valid_pos(blocks, target) {
                    state.valid_farmland.push(target);
                }
            }
        }
    }
    state.above_farmland = pick_valid_farmland(state, cx);
    state.above_farmland.is_some()
}

fn harvest_tick(state: &mut HarvestFarmlandState, cx: &mut Cx) {
    if let Some(target) = state.above_farmland
        && !closer_to_center_than(target, cx.me.position, 1.0)
    {
        return;
    }
    if let Some(target) = state.above_farmland
        && cx.time > state.next_ok_start
    {
        let block_state = cx.ctx.blocks().block_state(target);
        let below_state = cx.ctx.blocks().block_state(target.below());
        if is_crop_max_age(block_state) {
            cx.ctx.emit(
                Command::DestroyBlock {
                    pos: target,
                    drop: true,
                },
                cx.me,
            );
        }
        if block_state.is_air()
            && below_state.is(blocks::FARMLAND)
            && cx.mob.villager.inventory.has_farm_seeds()
        {
            for slot_idx in 0..VillagerInventory::SIZE {
                let stack = cx.mob.villager.inventory.get(slot_idx);
                if stack.is_empty()
                    || !item_is_tagged(stack.item, item_tags::VILLAGER_PLANTABLE_SEEDS)
                {
                    continue;
                }
                let Some(block_id) = item_of(stack.item).and_then(|info| info.block) else {
                    continue;
                };
                let planted = default_state(block_by_id(block_id));
                cx.ctx.emit(
                    Command::PlantCrop {
                        pos: target,
                        state: planted,
                    },
                    cx.me,
                );
                cx.mob.villager.inventory.shrink_slot(slot_idx, 1);
                break;
            }
        }
        if is_crop_block(block_state) && !is_crop_max_age(block_state) {
            state.valid_farmland.retain(|&p| p != target);
            state.above_farmland = pick_valid_farmland(state, cx);
            if let Some(next) = state.above_farmland {
                state.next_ok_start = cx.time + 20;
                cx.memories.set(
                    WalkTarget,
                    MemoryValue::Walk(WalkTarget {
                        target: PositionTracker::at_block(next),
                        speed: 0.5,
                        close_enough: 1,
                    }),
                );
                cx.memories.set(
                    LookTarget,
                    MemoryValue::Look(PositionTracker::at_block(next)),
                );
            }
        }
    }
    state.time_worked += 1;
}

/// `setItemSlot(MAINHAND, stack)`：走 `onEquipItem`（换了东西才发事件，首刻不发）。
///
/// `setItemSlot(MAINHAND, stack)` through `onEquipItem` (an event only when the stack
/// changes, none on the first tick).
fn set_main_hand(cx: &mut Cx, stack: ItemStack) {
    let old = cx.mob.equipment.get(EquipmentSlot::MainHand).clone();
    living::on_equip_item(cx.me, cx.mob, cx.ctx, EquipmentSlot::MainHand, &old, &stack);
    cx.mob.equipment.set(EquipmentSlot::MainHand, stack);
}

fn bonemeal_valid_pos(blocks: &dyn BlockView, pos: BlockPos) -> bool {
    let state = blocks.block_state(pos);
    is_crop_block(state) && !is_crop_max_age(state)
}

fn pick_bonemeal_target(cx: &mut Cx) -> Option<BlockPos> {
    let base = cx.me.block_position();
    let mut picked = None;
    let mut seen = 0_i32;
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let pos = base.offset(dx, dy, dz);
                if bonemeal_valid_pos(cx.ctx.blocks(), pos) {
                    seen += 1;
                    if cx.level_next_int(seen) == 0 {
                        picked = Some(pos);
                    }
                }
            }
        }
    }
    picked
}

fn set_bonemeal_crop_target(crop_pos: Option<BlockPos>, cx: &mut Cx) {
    let Some(pos) = crop_pos else {
        return;
    };
    let tracker = PositionTracker::at_block(pos);
    cx.memories.set(LookTarget, MemoryValue::Look(tracker));
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: tracker,
            speed: 0.5,
            close_enough: 1,
        }),
    );
}

fn bonemeal_extra_start(state: &mut UseBonemealState, cx: &mut Cx) -> bool {
    let tick = i64::from(cx.me.tick_count);
    if tick % 10 != 0 || (state.last_session != 0 && state.last_session + 160 > tick) {
        return false;
    }
    if cx.mob.villager.inventory.count_item(items::BONE_MEAL) <= 0 {
        return false;
    }
    state.crop_pos = pick_bonemeal_target(cx);
    state.crop_pos.is_some()
}

fn bonemeal_tick(state: &mut UseBonemealState, cx: &mut Cx) {
    let Some(pos) = state.crop_pos else {
        return;
    };
    if cx.time < state.next_work_cycle || !closer_to_center_than(pos, cx.me.position, 1.0) {
        return;
    }
    let bonemeal_slot = (0..VillagerInventory::SIZE).find(|&i| {
        let s = cx.mob.villager.inventory.get(i);
        !s.is_empty() && s.item == items::BONE_MEAL
    });
    if let Some(slot_idx) = bonemeal_slot
        && bonemeal_valid_pos(cx.ctx.blocks(), pos)
    {
        cx.mob.villager.inventory.shrink_slot(slot_idx, 1);
        let slot = slot_idx;
        cx.ctx.emit(Command::GrowCrop { pos, slot }, cx.me);
        state.crop_pos = pick_bonemeal_target(cx);
        set_bonemeal_crop_target(state.crop_pos, cx);
        state.next_work_cycle = cx.time + 40;
    }
    state.time_worked += 1;
}

/// `AcquirePoi.findPathToPois`：把候选 `(PoiType, BlockPos)` 集合交给一次多目标 A\* 寻路。
///
/// `AcquirePoi.findPathToPois`: runs one multi-target A\* search across all candidate POIs.
pub(crate) fn find_path_to_pois(cx: &mut Cx, candidates: &[(u8, BlockPos)]) -> Option<Path> {
    if candidates.is_empty() {
        return None;
    }
    let mut reach = 1_i32;
    let mut positions: Vec<BlockPos> = Vec::with_capacity(candidates.len());
    for &(kind, pos) in candidates {
        reach = reach.max(villager::poi_valid_range(kind));
        if !positions.contains(&pos) {
            positions.push(pos);
        }
    }
    let blocks = cx.ctx.blocks();
    let nav = living::nav_mob(cx.me, cx.mob, blocks);
    cx.mob
        .navigation
        .create_path_to_targets(blocks, &nav, &positions, reach)
}

fn validate_bed_poi(blocks: &dyn BlockView, pos: BlockPos) -> bool {
    let state = blocks.block_state(pos);
    state.is_tagged(block_tags::VILLAGERS_CAN_SLEEP_ON_BED) && !state.get(OCCUPIED)
}

fn set_walk_and_look_target_block(cx: &mut Cx, pos: BlockPos, speed: f32, close_enough: i32) {
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::at_block(pos),
            speed,
            close_enough,
        }),
    );
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::at_block(pos)),
    );
}

fn closer_to_center_than(block: BlockPos, pos: Vec3, radius: f64) -> bool {
    let dx = f64::from(block.x) + 0.5 - pos.x;
    let dy = f64::from(block.y) + 0.5 - pos.y;
    let dz = f64::from(block.z) + 0.5 - pos.z;
    dx * dx + dy * dy + dz * dz < radius * radius
}

fn block_dist_sqr(a: BlockPos, b: BlockPos) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    let dz = i64::from(a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

fn sleep_extra_start(cx: &Cx) -> bool {
    if cx.me.vehicle.is_some() {
        return false;
    }
    let Some(gp) = cx.memories.global_pos(Home) else {
        return false;
    };
    if gp.dimension != cx.dimension_key() {
        return false;
    }
    if let Some(last_woken) = cx.memories.long(LastWoken) {
        let diff = cx.time - last_woken;
        if diff > 0 && diff < 100 {
            return false;
        }
    }
    let state = cx.ctx.blocks().block_state(gp.pos);
    closer_to_center_than(gp.pos, cx.me.position, 2.0)
        && state.is_tagged(block_tags::VILLAGERS_CAN_SLEEP_ON_BED)
        && !state.get(OCCUPIED)
}

fn trigger_closest_home(state: &mut ClosestHomeState, cx: &mut Cx) -> bool {
    if cx.time - state.last_update < 20 {
        return false;
    }
    let Some(home_kind) = mc_bamboo_data::poi::poi_type_id("home") else {
        return false;
    };
    let origin = cx.me.block_position();
    let Some(closest) = cx
        .ctx
        .blocks()
        .poi_find_closest(origin, 48, home_kind, 2, &|_| true)
    else {
        return false;
    };
    if dist_sqr_block(closest, origin) <= 4.0 {
        return false;
    }
    state.last_update = cx.time + i64::from(cx.level_next_int(20));
    let mut tried = 0_i32;
    let home_mask = 1_u32 << home_kind;
    let mut targets = Vec::new();
    for (kind, pos) in cx.ctx.blocks().poi_in_range(origin, 48, home_mask, 2) {
        if state.batch_cache.iter().any(|(cached, _)| *cached == pos) {
            continue;
        }
        tried += 1;
        if tried >= 5 {
            continue;
        }
        state.batch_cache.push((pos, state.last_update + 40));
        targets.push((kind, pos));
    }
    if let Some(path) = find_path_to_pois(cx, &targets)
        && path.reached
        && cx.ctx.blocks().poi_type_at(path.target).is_some()
    {
        let target = path.target;
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::at_block(target),
                speed: state.speed,
                close_enough: 1,
            }),
        );
    } else if tried < 5 {
        let cutoff = state.last_update;
        state.batch_cache.retain(|(_, expiry)| *expiry >= cutoff);
    }
    true
}

fn trigger_inside_brownian_walk(speed: f32, cx: &mut Cx) -> bool {
    let origin = cx.me.block_position();
    if cx.ctx.blocks().can_see_sky(origin) {
        return false;
    }
    let mut candidates = Vec::with_capacity(27);
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                candidates.push(BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz));
            }
        }
    }
    // `Collections.shuffle` 用独立随机源，避免污染实体或世界的随机序列。
    let mut rng = crate::entity::JavaRandom::new(cx.time ^ i64::from(cx.me.id));
    for i in (1..candidates.len()).rev() {
        let j = rng.next_int_bounded((i + 1) as i32) as usize;
        candidates.swap(i, j);
    }
    let blocks = cx.ctx.blocks();
    let entity_box = cx.me.bounding_box();
    let no_collision = {
        let min_x = mc_bamboo_core::mth::floor(entity_box.min_x - 1.0e-7) - 1;
        let max_x = mc_bamboo_core::mth::floor(entity_box.max_x + 1.0e-7) + 1;
        let min_y = mc_bamboo_core::mth::floor(entity_box.min_y - 1.0e-7) - 1;
        let max_y = mc_bamboo_core::mth::floor(entity_box.max_y + 1.0e-7) + 1;
        let min_z = mc_bamboo_core::mth::floor(entity_box.min_z - 1.0e-7) - 1;
        let max_z = mc_bamboo_core::mth::floor(entity_box.max_z + 1.0e-7) + 1;
        let ctx_c = crate::shape::CollisionContext::Empty;
        let mut hit = false;
        'outer: for x in min_x..=max_x {
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    let p = BlockPos::new(x, y, z);
                    let st = blocks.block_state(p);
                    if st.is_air() {
                        continue;
                    }
                    for b in crate::shape::collision_boxes(st, p, ctx_c).iter() {
                        if b.moved(f64::from(x), f64::from(y), f64::from(z))
                            .intersects(entity_box)
                        {
                            hit = true;
                            break 'outer;
                        }
                    }
                }
            }
        }
        !hit
    };
    if no_collision {
        for pos in candidates {
            if !blocks.can_see_sky(pos)
                && blocks.is_loaded(pos)
                && !crate::shape::collision_boxes(
                    blocks.block_state(pos.below()),
                    pos.below(),
                    crate::shape::CollisionContext::Empty,
                )
                .is_empty()
            {
                cx.memories.set(
                    WalkTarget,
                    MemoryValue::Walk(WalkTarget {
                        target: PositionTracker::at_block(pos),
                        speed,
                        close_enough: 0,
                    }),
                );
                break;
            }
        }
    }
    true
}

fn trigger_meet_gate(state: &mut MeetGateState, cx: &mut Cx) -> bool {
    // 两个行为都只要求 WALK_TARGET 已注册。有目标也能改道，闲逛冷却中仍算触发。
    // Both behaviors require a registered walk target. They may redirect a walk,
    // and strolling on cooldown still counts as a successful trigger.
    let socialize_first = shuffle_first(&mut state.order, &mut state.random, [2, 2]) == 1;
    if socialize_first && trigger_socialize_at_bell(cx) {
        return true;
    }
    let strolled = trigger_stroll_around_poi(MeetingPoint, 0.4, 40, &mut state.stroll_next_ok, cx);
    if !socialize_first && !strolled {
        trigger_socialize_at_bell(cx);
    }
    true
}

/// `SetWalkTargetFromBlockMemory.create(memory, speed, closeEnough, tooFar, tooLong)`：
/// 走向记忆里的方块；太远时往那个方向随机挑一格，走不通太久则放弃并释放 POI。
///
/// `SetWalkTargetFromBlockMemory.create(memory, speed, closeEnough, tooFar, tooLong)`:
/// walk to the remembered block; when too far pick a random point towards it, and on a
/// long stall give up and release the POI.
fn trigger_walk_target_from_block_memory(
    memory: MemoryType,
    speed: f32,
    close_enough: u16,
    too_far_distance: u16,
    too_long_unreachable: u16,
    cx: &mut Cx,
) -> bool {
    let Some(MemoryValue::GlobalPos(global_pos)) = cx.memories.get(memory).cloned() else {
        return false;
    };
    let cant_reach = match cx.memories.get(CantReachWalkTargetSince) {
        Some(MemoryValue::Long(since)) => Some(*since),
        _ => None,
    };
    let wrong_dim = global_pos.dimension != cx.dimension_key();
    let timed_out = cant_reach
        .is_some_and(|since| cx.time.saturating_sub(since) > i64::from(too_long_unreachable));
    if wrong_dim || timed_out {
        villager::release_poi_from_memories(
            cx.me,
            cx.mob.villager.profession,
            cx.memories,
            cx.ctx,
            memory,
        );
        cx.memories.erase(memory);
        cx.memories
            .set(CantReachWalkTargetSince, MemoryValue::Long(cx.time));
        return true;
    }
    let mob_pos = cx.me.block_position();
    let dist = manhattan(global_pos.pos, mob_pos);
    let too_far = i32::from(too_far_distance);
    let close = i32::from(close_enough);
    if dist > too_far {
        let towards = Vec3::new(
            f64::from(global_pos.pos.x) + 0.5,
            f64::from(global_pos.pos.y),
            f64::from(global_pos.pos.z) + 0.5,
        );
        let blocks = cx.ctx.blocks();
        let mut picked: Option<Vec3> = None;
        let mut tries = 0;
        while picked.is_none_or(|p| manhattan(BlockPos::containing(p), mob_pos) > too_far) {
            picked = goals::default_random_pos_towards(
                cx.me,
                cx.mob,
                blocks,
                15,
                7,
                towards,
                std::f32::consts::FRAC_PI_2,
            );
            tries += 1;
            if tries == 1000 {
                villager::release_poi_from_memories(
                    cx.me,
                    cx.mob.villager.profession,
                    cx.memories,
                    cx.ctx,
                    memory,
                );
                cx.memories.erase(memory);
                cx.memories
                    .set(CantReachWalkTargetSince, MemoryValue::Long(cx.time));
                return true;
            }
        }
        if let Some(target) = picked {
            cx.memories.set(
                WalkTarget,
                MemoryValue::Walk(WalkTarget::to_point(target, speed, close)),
            );
        }
    } else if dist > close {
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::at_block(global_pos.pos),
                speed,
                close_enough: close,
            }),
        );
    }
    true
}

/// `PreRaidTriggerGate`：`TriggerGate.triggerOneShuffled` 按权重洗牌，先命中（成功设下
/// 步行目标）的那个停止。每个触发先查自己的记忆条件（`tryTrigger`）：两个触发
/// （`VillageBoundRandomStroll` / `SetWalkTargetFromBlockMemory`）都要求 `WALK_TARGET`
/// 缺席，后者还要求 `MEETING_POINT` 在场；不满足就跳过到下一个。
///
/// `PreRaidTriggerGate`: `TriggerGate.triggerOneShuffled` shuffles by weight and stops at
/// the first trigger that fires (sets a walk target). Each trigger checks its own memory
/// condition first (`tryTrigger`): both (`VillageBoundRandomStroll` and
/// `SetWalkTargetFromBlockMemory`) need `WALK_TARGET` absent, and the latter also needs
/// `MEETING_POINT` present; a failed condition skips to the next trigger.
fn trigger_pre_raid_gate(state: &mut PreRaidGateState, cx: &mut Cx) -> bool {
    let speed = state.speed * 1.5;
    // SetWalkTargetFromBlockMemory 权重 6，VillageBoundRandomStroll 权重 2。
    let stroll_first = shuffle_first(&mut state.order, &mut state.random, [6, 2]) == 1;
    // 两个触发都要求 `WALK_TARGET` 缺席；已有步行目标时两个都不触发，闸门空转。
    // `--break-self-test villager_raid_gate` 改坏：跳过这个前置，有步行目标也照触发。
    if cx.memories.has(WalkTarget) && raid_tamper() != 1 {
        return true;
    }
    // 洗牌先出 `VillageBoundRandomStroll`，或 `SetWalkTargetFromBlockMemory` 因记忆条件
    // 没触发时，落到闲逛。
    if stroll_first || !trigger_walk_target_from_block_memory(MeetingPoint, speed, 2, 150, 200, cx)
    {
        let _ = trigger_village_bound_random_stroll(speed, 10, 7, cx);
    }
    true
}

/// `ShufflingList.shuffle` 对两个触发的结果：每个触发取一次 `nextFloat`，权重
/// `-pow(r, 1.0f/weight)`（float 除法，与 `Gate::shuffle` 一致），升序稳定排序后返回
/// 排在前面的下标。官方 `shuffle()` 就地排序，下一次取数按上一次排好的顺序进行，
/// 所以 `order` 要跨 tick 保留。
///
/// The `ShufflingList.shuffle` order of two triggers: one `nextFloat` each, key
/// `-pow(r, 1.0f/weight)` (float division, like `Gate::shuffle`), stable ascending sort;
/// returns the index that sorts first. Vanilla sorts in place, so the next shuffle draws
/// in the previous sorted order and `order` must persist across ticks.
fn shuffle_first(order: &mut [usize; 2], random: &mut JavaRandom, weights: [i32; 2]) -> usize {
    let mut keys = [0.0_f64; 2];
    for &idx in order.iter() {
        let r = f64::from(random.next_float());
        keys[idx] = if weights[idx] == 1 {
            -r
        } else {
            -r.powf(f64::from(1.0_f32 / weights[idx] as f32))
        };
    }
    order.sort_by(|&a, &b| keys[a].total_cmp(&keys[b]));
    order[0]
}

/// `RaidCelebrateTriggerGate`：`sequence(triggerIf(raidExistsAndNotVictory),
/// triggerOneShuffled([MoveToSkySeeingSpot w5, VillageBoundRandomStroll w2]))`。袭击胜利时
/// 按权重洗牌，先命中的那个设下步行目标。
///
/// `RaidCelebrateTriggerGate`: `sequence(triggerIf(raidExistsAndNotVictory),
/// triggerOneShuffled([MoveToSkySeeingSpot w5, VillageBoundRandomStroll w2]))`; on a victory
/// shuffle by weight and stop at the first trigger that fires.
fn trigger_raid_celebrate_gate(state: &mut RaidCelebrateGateState, cx: &mut Cx) -> bool {
    let victory = cx
        .ctx
        .blocks()
        .raid_at(cx.me.block_position())
        .is_some_and(|raid| raid.is_victory);
    if !victory {
        return false;
    }
    // MoveToSkySeeingSpot 权重 5，VillageBoundRandomStroll 权重 2。官方前者用 `speed`、
    // 后者用 `speed * 1.1`。两个触发都要求 `WALK_TARGET` 缺席。
    let stroll_speed = state.speed * 1.1;
    let stroll_first = shuffle_first(&mut state.order, &mut state.random, [5, 2]) == 1;
    if cx.memories.has(WalkTarget) {
        return true;
    }
    // 洗牌先出 `VillageBoundRandomStroll`，或 `MoveToSkySeeingSpot` 没触发时，落到闲逛。
    if stroll_first || !trigger_move_to_sky_seeing_spot(state.speed, cx) {
        let _ = trigger_village_bound_random_stroll(stroll_speed, 10, 7, cx);
    }
    true
}

/// `MoveToSkySeeingSpot.create(speed)`：已经看得见天就不动；否则最多试 10 个随机偏移，
/// 找头顶无方块的位置设步行目标。候选取数照 `getOutdoorPosition`（实体的随机源）。
///
/// `MoveToSkySeeingSpot.create(speed)`: stay put when the sky is already visible; otherwise
/// try up to ten random offsets for a position with no blocks above and set a walk target.
/// The candidate draws follow `getOutdoorPosition` (the entity's random).
fn trigger_move_to_sky_seeing_spot(speed: f32, cx: &mut Cx) -> bool {
    let base = cx.me.block_position();
    if cx.ctx.blocks().can_see_sky(base) {
        return false;
    }
    let mut target: Option<Vec3> = None;
    for _ in 0..10 {
        let candidate = BlockPos::new(
            base.x + cx.me.random.next_int_bounded(20) - 10,
            base.y + cx.me.random.next_int_bounded(6) - 3,
            base.z + cx.me.random.next_int_bounded(20) - 10,
        );
        if has_no_blocks_above_at(cx, candidate) {
            target = Some(Vec3::new(
                f64::from(candidate.x) + 0.5,
                f64::from(candidate.y),
                f64::from(candidate.z) + 0.5,
            ));
            break;
        }
    }
    if let Some(at) = target {
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget::to_point(at, speed, 0)),
        );
    }
    true
}

fn trigger_socialize_at_bell(cx: &mut Cx) -> bool {
    if !cx.memories.has(MeetingPoint)
        || !cx.memories.has(NearestVisibleLivingEntities)
        || cx.memories.has(InteractionTarget)
    {
        return false;
    }
    let Some(gp) = cx.memories.global_pos(MeetingPoint) else {
        return false;
    };
    if cx.level_next_int(100) != 0 {
        return false;
    }
    if gp.dimension != cx.dimension_key() || !closer_to_center_than(gp.pos, cx.me.position, 4.0) {
        return false;
    }
    let has_villager = LookFilter::Mob(MobType::Villager)
        .closest(cx, |_, _| true)
        .is_some();
    if !has_villager {
        return false;
    }
    let self_pos = cx.me.position;
    let target_uid = LookFilter::Mob(MobType::Villager).closest(cx, |view, _| {
        view.position.distance_to_sqr(self_pos) <= 32.0
    });
    if let Some(uid) = target_uid {
        cx.memories.set(InteractionTarget, MemoryValue::Entity(uid));
        cx.memories.set(
            LookTarget,
            MemoryValue::Look(PositionTracker::Entity {
                uid,
                track_eye: true,
                target_eye: false,
            }),
        );
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::Entity {
                    uid,
                    track_eye: false,
                    target_eye: false,
                },
                speed: 0.3,
                close_enough: 1,
            }),
        );
    }
    true
}

fn trigger_village_bound_random_stroll(speed: f32, max_xz: i32, max_y: i32, cx: &mut Cx) -> bool {
    let block_pos = cx.me.block_position();
    let blocks = cx.ctx.blocks();
    let pos = if blocks.poi_is_close_to_village(block_pos, 1) {
        goals::land_random_pos(cx.me, cx.mob, blocks, max_xz, max_y)
    } else {
        let current = section_of(block_pos);
        let closest = find_section_closest_to_village(blocks, current, 2);
        if closest != current {
            let center = section_center(closest);
            let towards = Vec3::new(
                f64::from(center.x) + 0.5,
                f64::from(center.y),
                f64::from(center.z) + 0.5,
            );
            goals::default_random_pos_towards(
                cx.me,
                cx.mob,
                blocks,
                max_xz,
                max_y,
                towards,
                std::f32::consts::FRAC_PI_2,
            )
        } else {
            goals::land_random_pos(cx.me, cx.mob, blocks, max_xz, max_y)
        }
    };
    cx.memories.set_or_erase(
        WalkTarget,
        pos.map(|at| MemoryValue::Walk(WalkTarget::to_point(at, speed, 0))),
    );
    true
}

fn trigger_locate_hiding_place(radius: i32, speed: f32, close_enough: i32, cx: &mut Cx) -> bool {
    let origin = cx.me.block_position();
    let home_mask = villager::poi_name_mask("home");
    let found = cx
        .ctx
        .blocks()
        .poi_in_range(origin, close_enough + 1, home_mask, 2)
        .into_iter()
        .next()
        .map(|(_, pos)| pos)
        .filter(|&pos| closer_to_center_than(pos, cx.me.position, f64::from(close_enough)))
        .or_else(|| {
            let mut list: Vec<BlockPos> = cx
                .ctx
                .blocks()
                .poi_in_range(origin, radius, home_mask, 2)
                .into_iter()
                .map(|(_, pos)| pos)
                .collect();
            if list.is_empty() {
                return None;
            }
            for i in (1..list.len()).rev() {
                let j = cx.me.random.next_int_bounded((i + 1) as i32) as usize;
                list.swap(i, j);
            }
            Some(list[0])
        })
        .or_else(|| cx.memories.global_pos(Home).map(|gp| gp.pos));

    if let Some(pos) = found {
        cx.memories.erase(Path);
        cx.memories.erase(LookTarget);
        cx.memories.erase(BreedTarget);
        cx.memories.erase(InteractionTarget);
        cx.memories.set(
            HidingPlace,
            MemoryValue::GlobalPos(GlobalPos {
                dimension: cx.dimension_key().to_owned(),
                pos,
            }),
        );
        if !closer_to_center_than(pos, cx.me.position, f64::from(close_enough)) {
            cx.memories.set(
                WalkTarget,
                MemoryValue::Walk(WalkTarget {
                    target: PositionTracker::at_block(pos),
                    speed,
                    close_enough,
                }),
            );
        }
    }
    true
}

fn trigger_set_hidden_state(
    stay_hidden_ticks: i32,
    close_enough_dist: i32,
    ticks_hidden: &mut i32,
    cx: &mut Cx,
) -> bool {
    let Some(heard) = cx.memories.long(HeardBellTime) else {
        return false;
    };
    let bell_timed_out = heard + 300 <= cx.time;
    if *ticks_hidden > stay_hidden_ticks || bell_timed_out {
        cx.memories.erase(HeardBellTime);
        cx.memories.erase(HidingPlace);
        cx.update_activity_from_schedule();
        *ticks_hidden = 0;
        return true;
    }
    if let Some(gp) = cx.memories.global_pos(HidingPlace)
        && dist_sqr_block(gp.pos, cx.me.block_position())
            < f64::from(close_enough_dist * close_enough_dist)
    {
        *ticks_hidden += 1;
    }
    true
}

fn dist_sqr_block(a: BlockPos, b: BlockPos) -> f64 {
    let dx = f64::from(a.x - b.x);
    let dy = f64::from(a.y - b.y);
    let dz = f64::from(a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

/// `MoveToSkySeeingSpot.hasNoBlocksAbove`：看得见天，且 MOTION_BLOCKING 高度图
/// 不超过村民的脚。
///
/// `MoveToSkySeeingSpot.hasNoBlocksAbove`: open sky and the MOTION_BLOCKING
/// heightmap does not rise above the villager's feet.
fn has_no_blocks_above(cx: &Cx) -> bool {
    has_no_blocks_above_at(cx, cx.me.block_position())
}

/// 对某个候选方块做 `hasNoBlocksAbove`（`MoveToSkySeeingSpot.getOutdoorPosition` 用）。
///
/// `hasNoBlocksAbove` for a candidate block (`MoveToSkySeeingSpot.getOutdoorPosition`).
fn has_no_blocks_above_at(cx: &Cx, pos: BlockPos) -> bool {
    let view = cx.ctx.blocks();
    view.can_see_sky(pos) && f64::from(view.motion_blocking_y(pos)) <= cx.me.position.y
}

/// `CelebrateVillagersSurvivedRaid.checkExtraStartConditions`：袭击胜利且头顶无方块。
fn celebrate_can_use(cx: &mut Cx) -> bool {
    cx.ctx
        .blocks()
        .raid_at(cx.me.block_position())
        .is_some_and(|raid| raid.is_victory && has_no_blocks_above(cx))
}

/// `CelebrateVillagersSurvivedRaid.canStillUse`：袭击还在、还没停。
fn celebrate_can_continue(cx: &mut Cx) -> bool {
    cx.ctx
        .blocks()
        .raid_at(cx.me.block_position())
        .is_some_and(|raid| !raid.is_stopped)
}

/// `CelebrateVillagersSurvivedRaid.getFirework`：构造一枚带 `FIREWORKS` 组件的
/// `firework_rocket` 物品（BURST 形状、单色、无淡出、无拖尾无闪烁、指定飞行时长）。
///
/// `CelebrateVillagersSurvivedRaid.getFirework`: build a `firework_rocket` stack with
/// a `FIREWORKS` component (BURST shape, single colour, no fade/trail/twinkle, given
/// flight duration).
fn build_celebration_firework(color: i32, flight: i32) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, value::FireworkExplosion},
        item::ItemStack,
    };

    let mut patch = ComponentPatch::default();
    patch.put(
        kinds::FIREWORKS,
        PatchEntry::Set(ComponentValue::Fireworks {
            flight_duration: i32::from(flight as i8),
            explosions: vec![FireworkExplosion {
                shape: FIREWORK_SHAPE_BURST,
                colors: vec![color],
                fade_colors: Vec::new(),
                has_trail: false,
                has_twinkle: false,
            }],
        }),
    );
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item: items::FIREWORK_ROCKET,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// `CelebrateVillagersSurvivedRaid.tick`：每刻 `nextInt(100)==0` 播庆祝声，
/// `nextInt(200)==0` 且头顶无方块时生成一枚烟花火箭（BURST、随机颜色、0..3 飞行时长），
/// 记录一条 `Firework` 效果并生成真的烟花实体。
fn celebrate_tick(cx: &mut Cx) {
    if cx.me.random.next_int_bounded(100) == 0 {
        living::make_sound(cx.me, cx.mob, "minecraft:entity.villager.celebrate");
    }
    if cx.me.random.next_int_bounded(200) == 0 && has_no_blocks_above(cx) {
        // `Util.getRandom(DyeColor.values(), random)`（`nextInt(16)`）+ `nextInt(3)` 飞行时长。
        let dye = mc_bamboo_core::sign::DyeColor::from_id(cx.me.random.next_int_bounded(16));
        let flight = cx.me.random.next_int_bounded(3);
        // `--break-self-test villager_raid_firework` 改坏：颜色固定成黑色。
        let color = if raid_tamper() == 2 {
            mc_bamboo_core::sign::DyeColor::Black.firework_color()
        } else {
            dye.firework_color()
        };
        let item = build_celebration_firework(color, flight);
        let position = Vec3::new(
            cx.me.position.x,
            living::eye_y(cx.me, cx.mob),
            cx.me.position.z,
        );
        let owner = cx.me.id;
        cx.ctx.emit(
            Command::SpawnFirework {
                position,
                item,
                owner,
            },
            cx.me,
        );
    }
}

fn trigger_acquire_poi(state: &mut AcquirePoiState, cx: &mut Cx) -> bool {
    let slot = state.slot;
    if slot.only_if_adult() && cx.mob.is_baby() {
        return false;
    }
    if state.next_scheduled_start == 0 {
        state.next_scheduled_start = cx.time + i64::from(cx.level_next_int(20));
        return false;
    }
    if cx.time < state.next_scheduled_start {
        return false;
    }
    state.next_scheduled_start = cx.time + 20 + i64::from(cx.level_next_int(20));

    let now = cx.time;
    state
        .retry_cache
        .retain(|_, retry| retry.is_still_valid(now));

    let type_mask = slot.type_mask(cx.mob.villager.profession);
    if type_mask == 0 {
        return true;
    }

    const OCCUPANCY_HAS_SPACE: u8 = 0;
    let origin = cx.me.block_position();
    let in_range = cx
        .ctx
        .blocks()
        .poi_in_range(origin, 48, type_mask, OCCUPANCY_HAS_SPACE);

    // 精确复刻 `findAllClosestFirstWithType(..., retryFilter, origin, 48, HAS_SPACE).limit(5).filter(validPoi)`：
    // `retryFilter` 作用在排序之前，到期条目会立刻调用 `markAttempt` 抽一次 `level.random.nextInt(40)`。
    let mut filtered: Vec<(u8, BlockPos)> = Vec::new();
    for (kind, pos) in in_range {
        let pass = match state.retry_cache.get_mut(&pos) {
            None => true,
            Some(retry) => {
                if !retry.should_retry(now) {
                    false
                } else {
                    let r = cx.level_next_int(40);
                    retry.mark_attempt(now, r);
                    true
                }
            }
        };
        if pass {
            filtered.push((kind, pos));
        }
    }
    filtered.sort_by_key(|&(_, pos)| block_dist_sqr(origin, pos));
    filtered.truncate(5);
    let candidates: Vec<(u8, BlockPos)> = filtered
        .into_iter()
        .filter(|&(_, pos)| slot.valid_poi(cx.ctx.blocks(), pos))
        .collect();

    let path = find_path_to_pois(cx, &candidates);
    if let Some(path) = path
        && path.reached
    {
        let target = path.target;
        if cx.ctx.blocks().poi_type_at(target).is_some() {
            cx.ctx.emit(
                Command::PoiTake {
                    pos: target,
                    type_mask,
                    memory: slot.acquiring_memory(),
                    event: slot.event_id(),
                },
                cx.me,
            );
            cx.memories.set(
                slot.acquiring_memory(),
                MemoryValue::GlobalPos(GlobalPos {
                    dimension: cx.dimension_key().to_owned(),
                    pos: target,
                }),
            );
            if let Some(event) = slot.event_id() {
                cx.mob.events.push(MobEvent::EntityEvent { event });
            }
            state.retry_cache.clear();
        }
    } else {
        for &(_, pos) in &candidates {
            if let std::collections::btree_map::Entry::Vacant(slot) = state.retry_cache.entry(pos) {
                let r = cx.level_next_int(40);
                slot.insert(JitteredLinearRetry::new(now, r));
            }
        }
    }
    true
}

#[inline]
fn refuses_career(me: &crate::entity::Entity, previous: i32, proposed: i32) -> bool {
    use crate::entity::hooks::{self, EntityEvent, Subject};
    hooks::active(hooks::CAREER)
        && hooks::detached(
            Subject::of(me, super::MobType::Villager.entity_type()),
            EntityEvent::Career(previous, proposed),
        )
}

fn trigger_assign_profession(cx: &mut Cx) -> bool {
    let Some(gp) = cx.memories.global_pos(PotentialJobSite).cloned() else {
        return false;
    };
    if !closer_to_center_than(gp.pos, cx.me.position, 2.0) {
        return false;
    }
    let none_id = facts::profession_id(facts::NONE_PROFESSION).unwrap_or(0);
    let next = if cx.mob.villager.profession == none_id && gp.dimension == cx.dimension_key() {
        cx.ctx
            .blocks()
            .poi_type_at(gp.pos)
            .and_then(villager::profession_for_poi)
    } else {
        None
    };
    if let Some(prof) = next
        && refuses_career(cx.me, none_id, prof)
    {
        return false;
    }
    cx.memories.erase(PotentialJobSite);
    cx.memories.set(JobSite, MemoryValue::GlobalPos(gp));
    cx.mob.events.push(MobEvent::EntityEvent { event: 14 });
    if let Some(prof) = next {
        cx.mob.villager.set_profession(prof);
        cx.request_brain_refresh();
    }
    true
}

fn trigger_validate_nearby_poi(slot: ValidatePoiSlot, cx: &mut Cx) -> bool {
    let mem = slot.memory();
    let Some(gp) = cx.memories.global_pos(mem).cloned() else {
        return false;
    };
    if gp.dimension != cx.dimension_key() || !closer_to_center_than(gp.pos, cx.me.position, 16.0) {
        return false;
    }
    let mask = slot.type_mask(cx.mob.villager.profession);
    let exists = cx
        .ctx
        .blocks()
        .poi_type_at(gp.pos)
        .is_some_and(|kind| (mask & (1_u32 << kind)) != 0);
    if !exists {
        cx.memories.erase(mem);
    } else if bed_is_occupied_by_other(cx.ctx.blocks(), gp.pos, cx.mob.villager.sleeping) {
        cx.memories.erase(mem);
        if !bed_is_occupied_by_villager(cx, gp.pos) {
            cx.ctx.emit(Command::PoiRelease { pos: gp.pos }, cx.me);
        }
    }
    true
}

fn bed_is_occupied_by_other(blocks: &dyn BlockView, pos: BlockPos, self_sleeping: bool) -> bool {
    let state = blocks.block_state(pos);
    state.is_tagged(block_tags::VILLAGERS_CAN_SLEEP_ON_BED) && state.get(OCCUPIED) && !self_sleeping
}

fn bed_is_occupied_by_villager(cx: &Cx, pos: BlockPos) -> bool {
    let area = Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 1),
        f64::from(pos.z + 1),
    );
    let mut found = false;
    cx.ctx.for_each_other_in(area, &mut |other| {
        if found || other.removed {
            return;
        }
        if let KindPublic::Mob(mob) = &other.kind
            && mob.mob_type == MobType::Villager
            && mob.is_alive()
        {
            found = true;
        }
    });
    found
}

fn job_candidate(other: &EntityPublic) -> Option<(&villager::VillagerPublic, bool)> {
    let KindPublic::Mob(mob) = &other.kind else {
        return None;
    };
    if other.removed || mob.mob_type != MobType::Villager || !mob.is_alive() {
        return None;
    }
    Some((mob.villager.as_deref()?, mob.baby))
}

fn trigger_yield_job_site(speed: f32, cx: &mut Cx) -> bool {
    if cx.mob.is_baby() {
        return false;
    }
    let none_id = facts::profession_id(facts::NONE_PROFESSION).unwrap_or(0);
    if cx.mob.villager.profession != none_id {
        return false;
    }
    let Some(gp) = cx.memories.global_pos(PotentialJobSite) else {
        return false;
    };
    let pos = gp.pos;
    let Some(poi_kind) = cx.ctx.blocks().poi_type_at(pos) else {
        return true;
    };
    let Some(living_ids) = cx.memories.entities(NearestLivingEntities) else {
        return true;
    };
    let valid_range = villager::poi_valid_range(poi_kind);
    let mut chosen: Option<(EntityUid, bool)> = None;
    for &uid in living_ids {
        if uid == cx.me.id {
            continue;
        }
        cx.ctx.with_other(uid, &mut |other| {
            let Some((vp, baby)) = job_candidate(other) else {
                return;
            };
            if vp.potential_job_site.is_some()
                || villager::held_job_site_mask(vp.profession) & (1_u32 << poi_kind) == 0
            {
                return;
            }
            let wants = match &vp.job_site {
                None => can_other_villager_reach(cx.ctx.blocks(), other, baby, pos, valid_range),
                Some(existing) => existing.pos == pos,
            };
            if wants {
                chosen = Some((uid, vp.job_site.is_none()));
            }
        });
        if chosen.is_some() {
            break;
        }
    }
    if let Some((target_uid, had_no_job_site)) = chosen {
        cx.memories.erase(WalkTarget);
        cx.memories.erase(LookTarget);
        cx.memories.erase(PotentialJobSite);
        if had_no_job_site {
            sensor::set_partner_memory(
                cx,
                target_uid,
                WalkTarget,
                Some(MemoryValue::Walk(WalkTarget {
                    target: PositionTracker::at_block(pos),
                    speed,
                    close_enough: 1,
                })),
            );
            sensor::set_partner_memory(
                cx,
                target_uid,
                LookTarget,
                Some(MemoryValue::Look(PositionTracker::at_block(pos))),
            );
            sensor::set_partner_memory(
                cx,
                target_uid,
                PotentialJobSite,
                Some(MemoryValue::GlobalPos(GlobalPos {
                    dimension: cx.dimension_key().to_owned(),
                    pos,
                })),
            );
        }
    }
    true
}

/// 替附近另一只村民评估 `YieldJobSite.canReachPos`（`GroundPathNavigation.createPath(pos, validRange)`）。
fn can_other_villager_reach(
    blocks: &dyn BlockView,
    other: &EntityPublic,
    baby: bool,
    pos: BlockPos,
    reach: i32,
) -> bool {
    if !blocks.is_loaded(pos) || other.position.y < f64::from(blocks.min_y()) {
        return false;
    }
    let in_liquid = blocks.fluid_state(other.block_position()).is_water()
        || blocks.fluid_state(other.block_position()).is_lava();
    if !other.on_ground && !in_liquid {
        return false;
    }
    let surface = find_surface_position(blocks, pos);
    let (width, height, _) = MobType::Villager.dimensions(baby);
    let flags = EvaluatorFlags {
        can_pass_doors: true,
        can_open_doors: true,
        can_float: true,
        ..EvaluatorFlags::default()
    };
    let request = PathRequest {
        fly_start: None,
        mob: PathMob {
            position: other.position,
            on_ground: other.on_ground,
            in_floatable_fluid: in_liquid,
            in_water: blocks.fluid_state(other.block_position()).is_water(),
            width,
            height,
            max_up_step: 0.6,
            max_fall_distance: 3,
            malus: Malus::default(),
            context: CollisionContext::Empty,
        },
        flags,
        target: surface,
        max_distance_from_start: 48.0,
        reach_range: reach,
        max_visited_nodes: 48 * 16,
        max_visited_nodes_multiplier: 1.0,
    };
    path::find_path(blocks, &request).is_some_and(|p| p.reached)
}

fn trigger_reset_profession(cx: &mut Cx) -> bool {
    let none_id = facts::profession_id(facts::NONE_PROFESSION).unwrap_or(0);
    let nitwit_id = facts::profession_id("minecraft:nitwit").unwrap_or(-1);
    let prof = cx.mob.villager.profession;
    if prof != none_id && prof != nitwit_id && cx.mob.villager.xp == 0 && cx.mob.villager.level <= 1
    {
        if refuses_career(cx.me, prof, none_id) {
            return false;
        }
        cx.mob.villager.set_profession(none_id);
        cx.request_brain_refresh();
        true
    } else {
        false
    }
}

#[cfg(test)]
thread_local! {
    /// 测试用：关掉竞争扫描的备忘，得到每刻都逐个重读的对照结果。
    /// Tests only: turn the competitor scan memo off for a reference run that reads
    /// everybody every tick.
    static COMPETITOR_SCAN_MEMO_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 测试用：靠备忘跳过的扫描次数。 / Tests only: scans skipped through the memo.
    static COMPETITOR_SCAN_SKIPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// 测试用：扫描读不到名单里的任何实体，就像它们正被取出或不在并行的这一刻名单里。
    /// Tests only: the scan can read nobody on the list, as if every entity were
    /// checked out or missing from the parallel tick list.
    static COMPETITOR_SCAN_BLIND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn trigger_poi_competitor_scan(cx: &mut Cx) -> bool {
    let Some(site) = cx.memories.global_pos(JobSite) else {
        return false;
    };
    let Some(poi_kind) = cx.ctx.blocks().poi_type_at(site.pos) else {
        return true;
    };
    let Some(MemoryValue::Entities(living_ids)) = cx.memories.get(NearestLivingEntities) else {
        return true;
    };
    // 上一次在同样的名单、工作站和实体表状态下谁也没找到：结果不会变，不用再逐个读。
    // The last scan found nobody with this list, job site and table state, so the
    // outcome cannot differ and nobody needs reading again.
    let stamp = cx.ctx.job_site_stamp();
    #[cfg(test)]
    let stamp = stamp.filter(|_| !COMPETITOR_SCAN_MEMO_OFF.get());
    if let (Some(stamp), Some(seen)) = (stamp, cx.mob.villager.competitor_scan.0.as_deref())
        && seen.stamp == stamp
        && seen.me == cx.me.id
        && seen.poi_kind == poi_kind
        && seen.site.pos == site.pos
        && seen.site.dimension == site.dimension
        && (std::sync::Arc::ptr_eq(&seen.living, living_ids) || seen.living == *living_ids)
    {
        #[cfg(test)]
        COMPETITOR_SCAN_SKIPS.set(COMPETITOR_SCAN_SKIPS.get() + 1);
        return true;
    }
    let gp = site.clone();
    // 名单本身共享。每次只借读当前竞争者，借用结束后立刻清除败方记忆。
    // Share the list and borrow one candidate at a time. Erase the loser's
    // memory immediately after releasing that borrow.
    let ids = std::sync::Arc::clone(living_ids);
    let mut winner_uid = cx.me.id;
    let mut winner_xp = cx.mob.villager.xp;
    // 名单里的实体（玩家不在实体表里，不算）是不是个个读得到、又没有一个是竞争者。
    // Whether every listed entity (players are not in the table and do not count)
    // could be read and none of them competes.
    let mut nobody = true;
    for &uid in ids.iter() {
        if uid == cx.me.id {
            continue;
        }
        let mut experience = None;
        #[cfg(test)]
        let blind = COMPETITOR_SCAN_BLIND.get();
        #[cfg(not(test))]
        let blind = false;
        let found = !blind
            && cx.ctx.with_other(uid, &mut |other| {
                if let Some((vp, _)) = job_candidate(other)
                    && vp.job_site.as_ref() == Some(&gp)
                    && villager::held_job_site_mask(vp.profession) & (1_u32 << poi_kind) != 0
                {
                    experience = Some(vp.experience);
                }
            });
        nobody &= experience.is_none() && (found || uid < crate::entity::FIRST_ENTITY_ID);
        let Some(experience) = experience else {
            continue;
        };
        // `PoiCompetitorScan.selectWinner(winner, other)`：严格大于胜出，否则后者胜出。
        if winner_xp > experience {
            sensor::set_partner_memory(cx, uid, JobSite, None);
        } else {
            if winner_uid == cx.me.id {
                cx.memories.erase(JobSite);
            } else {
                sensor::set_partner_memory(cx, winner_uid, JobSite, None);
            }
            winner_uid = uid;
            winner_xp = experience;
        }
    }
    cx.mob.villager.competitor_scan.0 = match stamp {
        Some(stamp) if nobody => Some(Box::new(villager::CompetitorScanSeen {
            me: cx.me.id,
            living: ids,
            site: gp,
            poi_kind,
            stamp,
        })),
        _ => None,
    };
    true
}

fn is_hurt(cx: &Cx) -> bool {
    cx.memories.has(HurtBy)
}

fn has_hostile(cx: &Cx) -> bool {
    cx.memories.has(NearestHostile)
}

fn manhattan(a: BlockPos, b: BlockPos) -> i32 {
    (a.x - b.x).abs() + (a.y - b.y).abs() + (a.z - b.z).abs()
}

fn section_of(pos: BlockPos) -> (i32, i32, i32) {
    (pos.x >> 4, pos.y >> 4, pos.z >> 4)
}

fn section_center((sx, sy, sz): (i32, i32, i32)) -> BlockPos {
    BlockPos::new((sx << 4) + 8, (sy << 4) + 8, (sz << 4) + 8)
}

/// `BehaviorUtils.findSectionClosestToVillage`：按 `SectionPos.cube`（`Cursor3D` 的
/// `z -> y -> x` 序）找比当前更靠近村庄、距离最小的区段；没有更近的就返回当前区段。
///
/// `BehaviorUtils.findSectionClosestToVillage`: walks `SectionPos.cube` in `Cursor3D`
/// order (`z -> y -> x`) for the section strictly closer to a village with minimum
/// distance, or returns the starting section.
fn find_section_closest_to_village(
    blocks: &dyn BlockView,
    origin: (i32, i32, i32),
    radius: i32,
) -> (i32, i32, i32) {
    let mut best_dist = blocks.poi_sections_to_village(section_center(origin));
    let mut best = origin;
    let (ox, oy, oz) = origin;
    for sz in (oz - radius)..=(oz + radius) {
        for sy in (oy - radius)..=(oy + radius) {
            for sx in (ox - radius)..=(ox + radius) {
                let candidate = (sx, sy, sz);
                let dist = blocks.poi_sections_to_village(section_center(candidate));
                if dist < best_dist {
                    best_dist = dist;
                    best = candidate;
                }
            }
        }
    }
    best
}

/// `LookAndFollowTradingPlayerSink.checkExtraStartConditions` / `canStillUse`：
/// 活着、有交易玩家、不在水里、没刚受伤、且离玩家不超过 4 格（距离平方 <= 16）。
///
/// `LookAndFollowTradingPlayerSink.checkExtraStartConditions` / `canStillUse`: alive, has a
/// trading player, not in water, not recently hurt, and within 4 blocks (squared <= 16) of
/// the player.
fn trading_sink_can_use(cx: &Cx) -> bool {
    let Some(uid) = cx.mob.villager.trading_player() else {
        return false;
    };
    if cx.me.removed || cx.mob.health <= 0.0 || cx.me.is_in_water() || cx.mob.hurt_time > 0 {
        return false;
    }
    let mut player_pos = None;
    cx.ctx.blocks().for_each_player(&mut |player| {
        if player.uid == uid {
            player_pos = Some(player.position);
        }
    });
    player_pos.is_some_and(|pos| cx.me.position.distance_to_sqr(pos) <= 16.0)
}

/// `LookAndFollowTradingPlayerSink.followPlayer`：把 WALK_TARGET / LOOK_TARGET 指到交易玩家。
///
/// `LookAndFollowTradingPlayerSink.followPlayer`: points WALK_TARGET / LOOK_TARGET at the
/// trading player.
fn follow_trading_player(cx: &mut Cx, speed: f32) {
    let Some(uid) = cx.mob.villager.trading_player() else {
        return;
    };
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::Entity {
                uid,
                track_eye: false,
                target_eye: false,
            },
            speed,
            close_enough: 2,
        }),
    );
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Entity {
            uid,
            track_eye: true,
            target_eye: false,
        }),
    );
}

// ---- 繁殖：`InteractWith`（BREED_TARGET）与 `VillagerMakeLove` ----
// ---- Breeding: `InteractWith` (BREED_TARGET) and `VillagerMakeLove` ----

/// 对另一只村民发一条 [`Command::VillagerOther`]（精确驱动当场落地）。
fn other_op(cx: &mut Cx, target: EntityUid, op: villager::OtherOp) {
    cx.ctx.emit(Command::VillagerOther { target, op }, cx.me);
}

/// 另一只村民的公开状态里要用的几项。
///
/// The few public fields of another villager this file reads.
struct OtherVillager {
    kind: i32,
    profession: i32,
    wants_more_food: bool,
    last_gossip_time: i64,
    gossips: Option<std::sync::Arc<super::gossip::Gossips>>,
}

fn other_villager(cx: &Cx, uid: EntityUid) -> Option<OtherVillager> {
    let mut out = None;
    cx.ctx.with_other(uid, &mut |public| {
        if let KindPublic::Mob(mob) = &public.kind
            && let Some(villager) = mob.villager.as_deref()
        {
            out = Some(OtherVillager {
                kind: mob.villager_kind,
                profession: villager.profession,
                wants_more_food: villager.wants_more_food,
                last_gossip_time: villager.last_gossip_time,
                gossips: villager.gossips.clone(),
            });
        }
    });
    out
}

/// `BehaviorUtils.targetIsValid(brain, memory, VILLAGER)`：记忆里的实体是村民、活着、看得见。
fn target_is_valid_villager(cx: &mut Cx, memory: MemoryType) -> Option<sensor::LivingView> {
    let uid = cx.memories.entity(memory)?;
    let view = sensor::living(cx, uid)?;
    (view.mob_type == Some(MobType::Villager) && view.alive && sensor::visible_contains(cx, uid))
        .then_some(view)
}

/// `VillagerMakeLove.isBreedingPossible`：伴侣是有效的村民，双方都 `canBreed`。
fn is_breeding_possible(cx: &mut Cx) -> bool {
    let Some(view) = target_is_valid_villager(cx, BreedTarget) else {
        return false;
    };
    cx.mob.villager.can_breed(cx.mob.age) && view.villager_breedable
}

/// `InteractWith.of(VILLAGER, 8, Villager::canBreed, AgeableMob::canBreed, BREED_TARGET,
/// speed, 2)` 的触发：自己能繁殖、看得见能繁殖的村民，8 格内最近的那只记成伴侣并走过去。
fn trigger_interact_with_breed(speed: f32, cx: &mut Cx) -> bool {
    if !cx.mob.villager.can_breed(cx.mob.age) {
        return false;
    }
    let villagers = LookFilter::Mob(MobType::Villager);
    if villagers
        .closest(cx, |view, _| view.villager_breedable)
        .is_none()
    {
        return false;
    }
    let self_pos = cx.me.position;
    let target = villagers.closest(cx, |view, _| {
        view.position.distance_to_sqr(self_pos) <= 64.0 && view.villager_breedable
    });
    if let Some(uid) = target {
        cx.memories.set(BreedTarget, MemoryValue::Entity(uid));
        cx.memories.set(
            LookTarget,
            MemoryValue::Look(PositionTracker::Entity {
                uid,
                track_eye: true,
                target_eye: false,
            }),
        );
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::Entity {
                    uid,
                    track_eye: false,
                    target_eye: false,
                },
                speed,
                close_enough: 2,
            }),
        );
    }
    true
}

/// `VillagerMakeLove.start`：互相盯着走近，双方实体事件 18，出生时刻
/// `now + 275 + random.nextInt(50)`（自己的随机源）。
fn make_love_start(birth_timestamp: &mut i64, cx: &mut Cx) {
    let Some(partner) = cx.memories.entity(BreedTarget) else {
        return;
    };
    behaviors::lock_gaze_and_walk_to_each_other(cx, partner, 0.5, 2);
    other_op(cx, partner, villager::OtherOp::EntityEvent(18));
    cx.mob.events.push(MobEvent::EntityEvent { event: 18 });
    let delay = 275 + cx.me.random.next_int_bounded(50);
    *birth_timestamp = cx.time + i64::from(delay);
}

/// `VillagerMakeLove.tick`：离得够近（距离平方不超过 5）才互相盯着；到点双方吃饭再找床生，
/// 没到点 1/35 冒爱心。
fn make_love_tick(birth_timestamp: i64, cx: &mut Cx) {
    let Some(partner) = cx.memories.entity(BreedTarget) else {
        return;
    };
    let Some(view) = sensor::living(cx, partner) else {
        return;
    };
    if cx.me.position.distance_to_sqr(view.position) > 5.0 {
        return;
    }
    behaviors::lock_gaze_and_walk_to_each_other(cx, partner, 0.5, 2);
    if cx.time >= birth_timestamp {
        cx.mob.villager.eat_and_digest_food();
        other_op(cx, partner, villager::OtherOp::EatAndDigestFood);
        try_to_give_birth(partner, cx);
    } else if cx.me.random.next_int_bounded(35) == 0 {
        other_op(cx, partner, villager::OtherOp::EntityEvent(12));
        cx.mob.events.push(MobEvent::EntityEvent { event: 12 });
    }
}

/// `VillagerMakeLove.tryToGiveBirth`：抢一张空床；抢不到双方冒愤怒粒子（事件 13），
/// 抢到就 `breed`（`getBreedOffspring` 的品种掷签、自己 `setAge(6000)`），伴侣和幼崽交给命令。
fn try_to_give_birth(partner: EntityUid, cx: &mut Cx) {
    let Some(bed) = take_vacant_bed(cx) else {
        other_op(cx, partner, villager::OtherOp::EntityEvent(13));
        cx.mob.events.push(MobEvent::EntityEvent { event: 13 });
        return;
    };
    // `Villager.getBreedOffspring`：自己的随机源 `nextDouble()`。
    let roll = cx.me.random.next_double();
    let kind = if roll < 0.5 {
        villager::OffspringType::Biome(cx.me.block_position())
    } else if roll < 0.75 {
        villager::OffspringType::Fixed(cx.mob.villager.kind)
    } else {
        villager::OffspringType::Fixed(
            other_villager(cx, partner).map_or(cx.mob.villager.kind, |other| other.kind),
        )
    };
    living::set_age(cx.me, cx.mob, 6000);
    let birth = villager::Birth {
        partner,
        kind,
        position: cx.me.position,
        bed,
    };
    cx.ctx.emit(Command::VillagerBirth(Box::new(birth)), cx.me);
}

/// `VillagerMakeLove.takeVacantBed`：`PoiManager.take(HOME, canReach, blockPosition, 48)`，
/// `getInRange` 的遍历序里第一张自己寻路能到（`createPath(pos, validRange).canReach()`）的空床。
fn take_vacant_bed(cx: &mut Cx) -> Option<BlockPos> {
    const OCCUPANCY_HAS_SPACE: u8 = 0;
    let home_mask = villager::poi_name_mask("home");
    if home_mask == 0 {
        return None;
    }
    let origin = cx.me.block_position();
    let candidates = cx
        .ctx
        .blocks()
        .poi_in_range(origin, 48, home_mask, OCCUPANCY_HAS_SPACE);
    for (kind, pos) in candidates {
        let reach = villager::poi_valid_range(kind);
        let blocks = cx.ctx.blocks();
        let nav = living::nav_mob(cx.me, cx.mob, blocks);
        let reachable = cx
            .mob
            .navigation
            .create_path_now(blocks, &nav, pos, reach)
            .is_some_and(|path| path.reached);
        if reachable {
            // 落地 [`Command::VillagerBirth`] 时才扣这张床的票，扣不到就按没床处理。
            // The bed's ticket is taken when [`Command::VillagerBirth`] lands; a failed take
            // counts as no bed.
            return Some(pos);
        }
    }
    None
}

// ---- 八卦：`TradeWithVillager` 与 `Villager.gossip` ----
// ---- Gossip: `TradeWithVillager` and `Villager.gossip` ----

/// `TradeWithVillager.figureOutWhatIAmWillingToTrade(self, other)`：对方职业要的、自己职业
/// 不要的物品。
fn willing_to_trade(own: i32, other: i32) -> Vec<&'static str> {
    let own_items = facts::profession(own).map_or(&[][..], |entry| entry.requested_items);
    facts::profession(other)
        .map_or(&[][..], |entry| entry.requested_items)
        .iter()
        .copied()
        .filter(|item| !own_items.contains(item))
        .collect()
}

fn trade_with_villager_start(state: &mut TradeWithVillagerState, cx: &mut Cx) {
    let Some(partner) = cx.memories.entity(InteractionTarget) else {
        return;
    };
    behaviors::lock_gaze_and_walk_to_each_other(cx, partner, 0.5, 2);
    let other_profession = other_villager(cx, partner).map_or(0, |other| other.profession);
    state.trades = willing_to_trade(cx.mob.villager.profession, other_profession);
}

/// `TradeWithVillager.tick`：距离平方不超过 5 才互相盯着、`gossip`，再按存粮 / 小麦 /
/// 职业物品 `throwHalfStack` 给对方。
fn trade_with_villager_tick(state: &mut TradeWithVillagerState, cx: &mut Cx) {
    let Some(partner) = cx.memories.entity(InteractionTarget) else {
        return;
    };
    let Some(view) = sensor::living(cx, partner) else {
        return;
    };
    if cx.me.position.distance_to_sqr(view.position) > 5.0 {
        return;
    }
    behaviors::lock_gaze_and_walk_to_each_other(cx, partner, 0.5, 2);
    let time = cx.time;
    gossip_with(partner, time, cx);
    let is_farmer = is_farmer_profession(cx.mob.villager.profession);
    let partner_wants_food = other_villager(cx, partner).is_some_and(|other| other.wants_more_food);
    if cx.mob.villager.has_excess_food() && (is_farmer || partner_wants_food) {
        throw_half_stack(cx, view.position, &|stack| {
            villager::villager_food_nutrition(stack.item) > 0
        });
    }
    if is_farmer && cx.mob.villager.inventory.count_item(items::WHEAT) > 64 / 2 {
        throw_half_stack(cx, view.position, &|stack| stack.item == items::WHEAT);
    }
    if !state.trades.is_empty() {
        let trades = &state.trades;
        let wanted = |stack: &ItemStack| {
            !stack.is_empty() && item_of(stack.item).is_some_and(|info| trades.contains(&info.name))
        };
        let has_any =
            (0..VillagerInventory::SIZE).any(|slot| wanted(&cx.mob.villager.inventory.get(slot)));
        if has_any {
            throw_half_stack(cx, view.position, &wanted);
        }
    }
}

/// `TradeWithVillager.throwHalfStack`：第一格符合的东西，超过半组扔一半，否则超过 24
/// 扔掉多出的部分；都不够也停在这一格（扔 0 个）。
fn throw_half_stack(cx: &mut Cx, target: Vec3, wanted: &dyn Fn(&ItemStack) -> bool) {
    for slot in 0..VillagerInventory::SIZE {
        let stack = cx.mob.villager.inventory.get(slot);
        if stack.is_empty() || !wanted(&stack) {
            continue;
        }
        let max = crate::container::item_max(&stack);
        let count = if stack.count > max / 2 {
            stack.count / 2
        } else if stack.count > 24 {
            stack.count - 24
        } else {
            continue;
        };
        if count <= 0 {
            return;
        }
        let mut thrown = stack.clone();
        thrown.count = count;
        cx.mob.villager.inventory.shrink_slot(slot, count);
        throw_item(cx, thrown, target);
        return;
    }
}

/// `BehaviorUtils.throwItem(entity, stack, target)`：从眼睛下方 0.3 格扔出，速度是朝
/// 目标的单位向量乘 0.3（float 转 double）。
fn throw_item(cx: &mut Cx, stack: ItemStack, target: Vec3) {
    let eye_y = living::eye_y(cx.me, cx.mob);
    let origin = Vec3::new(
        cx.me.position.x,
        eye_y - f64::from(0.3_f32),
        cx.me.position.z,
    );
    let speed = f64::from(0.3_f32);
    let delta = target
        .subtract(cx.me.position)
        .normalize()
        .multiply(speed, speed, speed);
    cx.ctx.emit(
        Command::ThrowItem {
            thrower: cx.me.uuid,
            stack,
            position: origin,
            delta,
        },
        cx.me,
    );
}

/// `Villager.gossip(level, other, time)`：双方 1200 刻内都没八卦过，才从对方抽 10 次转过来，
/// 双方记时刻，`spawnGolemIfNeeded(5)`，转到了东西且在交易就重算价格。
fn gossip_with(partner: EntityUid, time: i64, cx: &mut Cx) {
    let Some(OtherVillager {
        last_gossip_time: other_last,
        gossips: other_gossips,
        ..
    }) = other_villager(cx, partner)
    else {
        return;
    };
    let mine = cx.mob.villager.last_gossip_time;
    let recent = |last: i64| time >= last && time < last + 1200;
    if recent(mine) || recent(other_last) {
        return;
    }
    let transferred = match other_gossips.as_deref() {
        Some(other) if !other.is_empty() => {
            cx.mob
                .villager
                .gossips_mut()
                .transfer_from(other, &mut cx.me.random, 10)
        }
        _ => 0,
    };
    cx.mob.villager.last_gossip_time = time;
    other_op(cx, partner, villager::OtherOp::SetLastGossipTime(time));
    spawn_golem_if_needed(cx, 5);
    if transferred > 0 {
        villager::update_special_prices_for_trading(cx.mob, cx.ctx.blocks());
    }
}

// ---- 召唤铁傀儡：`Villager.spawnGolemIfNeeded` 与 `SpawnUtil.trySpawnMob` ----
// ---- Golem summoning: `Villager.spawnGolemIfNeeded` and `SpawnUtil.trySpawnMob` ----

/// `Villager.wantsToSpawnGolem(time)`：24000 刻内睡过觉、最近没看到铁傀儡。
fn wants_to_spawn_golem(cx: &Cx, time: i64) -> bool {
    // `--break-self-test villager_life_golem_window` 改坏：窗口缩成 50 刻。
    let window = if life_tamper() == 1 {
        50
    } else {
        villager::GOLEM_SLEEP_WINDOW
    };
    cx.memories
        .long(LastSlept)
        .is_some_and(|slept| time - slept < window)
        && !cx.memories.has(GolemDetectedRecently)
}

/// `Villager.spawnGolemIfNeeded(level, time, required)`：碰撞箱外扩 10 格内想召唤的村民
/// （含自己）凑够 `required` 只，就照 `SpawnUtil.trySpawnMob` 找点放一只铁傀儡；成了就给
/// 范围内全部村民 `GolemSensor.golemDetected`。
fn spawn_golem_if_needed(cx: &mut Cx, required: usize) {
    let time = cx.ctx.blocks().game_time();
    if !wants_to_spawn_golem(cx, time) {
        return;
    }
    let area = cx.me.bounding_box().inflate(10.0, 10.0, 10.0);
    let mut villagers: Vec<EntityUid> = Vec::new();
    let mut voters: Vec<EntityUid> = Vec::new();
    cx.ctx.for_each_other_in(area, &mut |other| {
        if other.removed {
            return;
        }
        if let KindPublic::Mob(mob) = &other.kind
            && mob.mob_type == MobType::Villager
        {
            villagers.push(other.uid);
            if mob
                .villager
                .as_deref()
                .is_some_and(|villager| villager.wants_to_spawn_golem(time))
            {
                voters.push(other.uid);
            }
        }
    });
    if (1 + voters.len()).min(5) < required {
        return;
    }
    let Some(mut golem) = try_spawn_golem(cx) else {
        return;
    };
    // 落地召出铁傀儡后逐个告知 `villagers`（`GolemSensor.golemDetected`），并按票数复核。
    // The landing tells `villagers` one by one after the golem appears
    // (`GolemSensor.golemDetected`) and rechecks the votes.
    golem.voters = voters;
    golem.required = required;
    golem.nearby = villagers;
    cx.ctx
        .emit(Command::SpawnSummonedGolem(Box::new(golem)), cx.me);
    cx.memories.set_with_ttl(
        GolemDetectedRecently,
        MemoryValue::Bool(true),
        villager::GOLEM_DETECTED_TTL,
    );
}

/// `SpawnUtil.trySpawnMob(IRON_GOLEM, MOB_SUMMONED, level, blockPosition, 10, 8, 6,
/// LEGACY_IRON_GOLEM, false)`：10 次，每次世界随机源取水平 ±8，抬 6 格往下找落点；
/// `EntityType.create` 的朝向和 `Mob.finalizeSpawn` 的随机数照取，过了
/// `IronGolem.checkSpawnObstruction` 才算成。
fn try_spawn_golem(cx: &Cx) -> Option<villager::SummonedGolem> {
    let blocks = cx.ctx.blocks();
    let origin = cx.me.block_position();
    let border = blocks.world_border();
    for _ in 0..10 {
        let dx = blocks.level_random_int(17) - 8;
        let dz = blocks.level_random_int(17) - 8;
        let mut pos = BlockPos::new(origin.x + dx, origin.y + 6, origin.z + dz);
        if !border.is_within_bounds_pos(pos) {
            continue;
        }
        if !legacy_golem_spawn_position(blocks, &mut pos) {
            continue;
        }
        let yaw = mc_bamboo_core::mth::wrap_degrees(blocks.level_random_float() * 360.0);
        let first = blocks.level_random_double();
        let follow_range_bonus =
            0.0 + super::spawn::FOLLOW_RANGE_SPREAD * (first - blocks.level_random_double());
        let left_handed = blocks.level_random_float() < 0.05;
        let position = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        if golem_spawn_obstruction_clear(cx, pos, position) {
            return Some(villager::SummonedGolem {
                position,
                yaw,
                follow_range_bonus,
                left_handed,
                voters: Vec::new(),
                required: 0,
                nearby: Vec::new(),
            });
        }
    }
    None
}

/// `SpawnUtil.moveToPossibleSpawnPosition(level, 6, pos, LEGACY_IRON_GOLEM)`：从抬高的位置
/// 往下 13 格，找「下面那格能站、上面那格是空气或液体」的地方，落在上面那格。
fn legacy_golem_spawn_position(blocks: &dyn BlockView, pos: &mut BlockPos) -> bool {
    let mut above_state = blocks.block_state(*pos);
    for _ in 0..13 {
        *pos = pos.below();
        let state = blocks.block_state(*pos);
        if legacy_iron_golem_can_spawn_on(state, above_state) {
            *pos = pos.above();
            return true;
        }
        above_state = state;
    }
    false
}

/// `SpawnUtil.Strategy.LEGACY_IRON_GOLEM`。
fn legacy_iron_golem_can_spawn_on(below: crate::BlockState, above: crate::BlockState) -> bool {
    use mc_bamboo_data::BlockAncestor;
    let excluded = below.is(blocks::COBWEB)
        || below.is(blocks::CACTUS)
        || below.is(blocks::GLASS_PANE)
        || below.is_a(BlockAncestor::StainedGlassPaneBlock)
        || below.is_a(BlockAncestor::StainedGlassBlock)
        || below.is_a(BlockAncestor::LeavesBlock)
        || below.is(blocks::CONDUIT)
        || below.is(blocks::ICE)
        || below.is(blocks::TNT)
        || below.is(blocks::GLOWSTONE)
        || below.is(blocks::BEACON)
        || below.is(blocks::SEA_LANTERN)
        || below.is(blocks::FROSTED_ICE)
        || below.is(blocks::TINTED_GLASS)
        || below.is(blocks::GLASS);
    if excluded {
        return false;
    }
    (above.is_air() || above.is_liquid()) && (below.is_solid() || below.is(blocks::POWDER_SNOW))
}

/// `IronGolem.checkSpawnObstruction`：脚下能站，头上两格是合法的空生成格（带流体判定），
/// 脚这格也是（不看流体），碰撞箱里没有挡路的实体（包括正在召唤的这只村民）。
fn golem_spawn_obstruction_clear(cx: &Cx, pos: BlockPos, position: Vec3) -> bool {
    let blocks = cx.ctx.blocks();
    let below = blocks.block_state(pos.below());
    if !crate::shape::is_face_full(
        mc_bamboo_data::collision_shape(below.0),
        mc_bamboo_core::Direction::Up,
    ) {
        return false;
    }
    for dy in 1..3 {
        let at = pos.offset(0, dy, 0);
        if !golem_valid_empty_block(blocks.block_state(at), blocks.fluid_state(at).is_empty()) {
            return false;
        }
    }
    if !golem_valid_empty_block(blocks.block_state(pos), true) {
        return false;
    }
    let (width, height, _) = super::iron_golem::dimensions();
    let half = f64::from(width) / 2.0;
    let area = Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + f64::from(height),
        position.z + half,
    );
    if !cx.me.removed && cx.me.bounding_box().intersects(area) {
        return false;
    }
    let mut blocked = false;
    cx.ctx.for_each_other_in(area, &mut |other| {
        blocked |= !other.removed && super::natural::blocks_building(&other.kind);
    });
    if blocked {
        return false;
    }
    blocks.for_each_player(&mut |player| {
        if !player.spectator && player.alive && player_box(player).intersects(area) {
            blocked = true;
        }
    });
    !blocked
}

fn player_box(player: &crate::entity::ctx::PlayerView) -> Aabb {
    let half = f64::from(player.width) / 2.0;
    Aabb::new(
        player.position.x - half,
        player.position.y,
        player.position.z - half,
        player.position.x + half,
        player.position.y + f64::from(player.height),
        player.position.z + half,
    )
}

/// `NaturalSpawner.isValidEmptySpawnBlock(..., IRON_GOLEM)`；`fluid_empty` 为真时不查流体
/// （脚这格官方传的是 `Fluids.EMPTY`）。
fn golem_valid_empty_block(state: crate::BlockState, fluid_empty: bool) -> bool {
    if state.is_air() {
        return true;
    }
    !state.is_collision_shape_full_block()
        && !state.is_signal_source()
        && fluid_empty
        && !state.is_tagged(block_tags::PREVENT_MOB_SPAWNING_INSIDE)
        && !super::natural::is_block_dangerous(false, state)
}

// ---- 开关门：`InteractWithDoor` ----
// ---- Doors: `InteractWithDoor` ----

/// `InteractWithDoor.create()`：猪灵、猪灵蛮兵和铜傀儡的核心活动也用这一个。
///
/// `InteractWithDoor.create()`: the piglin, piglin brute and copper golem core activities
/// use this one too.
pub(in crate::entity::mob) fn interact_with_door() -> Kind {
    Kind::Villager(Behavior::InteractWithDoor(Box::default()))
}

/// 门方块且在 `#mob_interactable_doors` 里。
fn is_mob_interactable_door(state: crate::BlockState) -> bool {
    state.is_tagged(block_tags::MOB_INTERACTABLE_DOORS)
        && state.is_a(mc_bamboo_data::BlockAncestor::DoorBlock)
}

/// `InteractWithDoor` 的触发：路径开始了且没走完；下一个节点没变时每刻都看，变了要等
/// 冷却走完；把上一个 / 下一个节点上的关着的门打开并记下，再关掉记过的、已经走过的门。
fn trigger_interact_with_door(state: &mut DoorState, cx: &mut Cx) -> bool {
    // `--break-self-test villager_life_others_door` 改坏：只有村民开门。
    if life_tamper() == 7 && cx.mob.mob_type != MobType::Villager {
        return false;
    }
    let Some(path) = cx.mob.navigation.path.as_ref() else {
        return false;
    };
    if path.next_node_index == 0 || path.is_done() {
        return false;
    }
    let next = path.next_node_pos();
    let prev = path.nodes[path.next_index() - 1].pos();
    if state.last_checked_node == Some(next) {
        state.remaining_cooldown = 20;
    } else {
        state.remaining_cooldown -= 1;
        if state.remaining_cooldown > 0 {
            return false;
        }
    }
    state.last_checked_node = Some(next);
    // 官方的集合是记忆里那个 `HashSet` 本身：已有就原地增删（删空了记忆仍在），
    // 没有时才 `set` 一个新的。这里先取出来，改完再原地放回。
    // Vanilla mutates the remembered `HashSet` in place (an emptied set stays
    // remembered) and only `set`s a fresh one when there is none.
    let mut doors: Option<Vec<GlobalPos>> = match cx.memories.get_mut(DoorsToClose) {
        Some(MemoryValue::GlobalPosList(list)) => Some(std::mem::take(list)),
        _ => None,
    };
    let remembered = doors.is_some();
    let dimension = cx.dimension_key();
    for pos in [prev, next] {
        let block = cx.ctx.blocks().block_state(pos);
        if !is_mob_interactable_door(block) {
            continue;
        }
        if !block.get(crate::state::OPEN) {
            cx.ctx.emit(Command::SetDoorOpen { pos, open: true }, cx.me);
        }
        let entry = GlobalPos {
            dimension: dimension.to_owned(),
            pos,
        };
        let list = doors.get_or_insert_with(Vec::new);
        if !list.contains(&entry) {
            list.push(entry);
        }
    }
    if let Some(mut list) = doors {
        close_doors_passed_through(cx, prev, next, &mut list);
        match cx.memories.get_mut(DoorsToClose) {
            Some(MemoryValue::GlobalPosList(slot)) if remembered => *slot = list,
            _ => cx
                .memories
                .set(DoorsToClose, MemoryValue::GlobalPosList(list)),
        }
    }
    true
}

/// `InteractWithDoor.closeDoorsThatIHaveOpenedOrPassedThrough`：脚下 / 前方那两扇不动；
/// 太远（不在 3 格内）、不是门、已经关了、或者有同种生物正要穿过的，从名单里删掉不关；
/// 其余关上再删。
fn close_doors_passed_through(
    cx: &mut Cx,
    prev: BlockPos,
    next: BlockPos,
    doors: &mut Vec<GlobalPos>,
) {
    let nearby: Vec<EntityUid> = cx
        .memories
        .entities(NearestLivingEntities)
        .map(|list| list.to_vec())
        .unwrap_or_default();
    let dimension = cx.dimension_key();
    let mut index = 0;
    while index < doors.len() {
        let entry = &doors[index];
        let pos = entry.pos;
        if pos == prev || pos == next {
            index += 1;
            continue;
        }
        let too_far =
            entry.dimension != dimension || !closer_to_center_than(pos, cx.me.position, 3.0);
        if too_far {
            doors.remove(index);
            continue;
        }
        let block = cx.ctx.blocks().block_state(pos);
        if !is_mob_interactable_door(block) || !block.get(crate::state::OPEN) {
            doors.remove(index);
            continue;
        }
        if other_mobs_coming_through_door(cx, pos, &nearby) {
            doors.remove(index);
            continue;
        }
        // `--break-self-test villager_life_door_keep` 改坏：记着的门不关。
        if life_tamper() != 3 {
            cx.ctx
                .emit(Command::SetDoorOpen { pos, open: false }, cx.me);
        }
        doors.remove(index);
    }
}

/// `InteractWithDoor.areOtherMobsComingThroughDoor`：附近同种（`getType()` 相同）、离门
/// 2 格内、路径的上一个或下一个节点就是这扇门。村民、猪灵、猪灵蛮兵和铜傀儡共用。
///
/// `InteractWithDoor.areOtherMobsComingThroughDoor`: a nearby mob of the same type within
/// 2 blocks whose previous or next path node is this door. Shared by villagers, piglins,
/// piglin brutes and copper golems.
fn other_mobs_coming_through_door(cx: &Cx, pos: BlockPos, nearby: &[EntityUid]) -> bool {
    let own_type = cx.mob.mob_type;
    let mut coming = false;
    for &uid in nearby {
        cx.ctx.with_other(uid, &mut |public| {
            if let KindPublic::Mob(mob) = &public.kind
                && mob.mob_type == own_type
                && closer_to_center_than(pos, public.position, 2.0)
                && let Some((prev, next)) = mob.door_path
                && (prev == pos || next == pos)
            {
                coming = true;
            }
        });
        if coming {
            return true;
        }
    }
    false
}

// ---- 看玩家：`SetLookAndInteract`、`ShowTradesToPlayer` ----
// ---- Players: `SetLookAndInteract`, `ShowTradesToPlayer` ----

/// `SetLookAndInteract.create(PLAYER, 4)`：4 格内（距离平方不超过 16）看得见的玩家记成
/// 交互对象并看着它。
fn trigger_set_look_and_interact_player(cx: &mut Cx) -> bool {
    let self_pos = cx.me.position;
    let Some(uid) = LookFilter::Player.closest(cx, |view, _| {
        view.position.distance_to_sqr(self_pos) <= 16.0
    }) else {
        return false;
    };
    cx.memories.set(InteractionTarget, MemoryValue::Entity(uid));
    look_at_entity(cx, uid);
    true
}

/// `BehaviorUtils.lookAtEntity`：`LOOK_TARGET = EntityTracker(entity, true)`。
fn look_at_entity(cx: &mut Cx, uid: EntityUid) {
    cx.memories.set(
        LookTarget,
        MemoryValue::Look(PositionTracker::Entity {
            uid,
            track_eye: true,
            target_eye: false,
        }),
    );
}

/// `ShowTradesToPlayer.checkExtraStartConditions`：交互对象是活着的玩家、自己活着、成年、
/// 距离平方不超过 17。
fn show_trades_can_use(cx: &mut Cx) -> bool {
    let Some(uid) = cx.memories.entity(InteractionTarget) else {
        return false;
    };
    let Some(view) = sensor::living(cx, uid) else {
        return false;
    };
    view.player
        && living::is_alive(cx.me, cx.mob)
        && view.alive
        && !cx.mob.is_baby()
        && cx.me.position.distance_to_sqr(view.position) <= 17.0
}

/// `ShowTradesToPlayer.lookAtTarget`：看着交互对象，返回它。
fn show_trades_look_at_target(cx: &mut Cx) -> Option<EntityUid> {
    let uid = cx.memories.entity(InteractionTarget)?;
    look_at_entity(cx, uid);
    Some(uid)
}

/// `ShowTradesToPlayer.tick`：玩家换了手里的东西就重算能换到的交易结果并举起第一件，
/// 多件时每 40 刻轮换；没有可举的就放下手、看的时间压到 40；每刻减一。
fn show_trades_tick(state: &mut ShowTradesState, cx: &mut Cx) {
    let target = show_trades_look_at_target(cx);
    let held = target
        .and_then(|uid| cx.ctx.blocks().player_by_uid(uid))
        .map_or(0, |player| player.main_hand);
    let mut changed = false;
    if state.player_item != Some(held) {
        state.player_item = Some(held);
        changed = true;
        state.display_items.clear();
    }
    if changed && held != 0 {
        // `updateDisplayItems` 走 `getOffers()`：交易表还没生成就当场生成，和之后打开交易
        // 界面看到的是同一份。并行驱动要到提交阶段才生成，下一刻当作玩家换了东西重算。
        // `updateDisplayItems` goes through `getOffers()`: missing offers are generated
        // here and are the same ones the trading screen shows later. The parallel driver
        // only generates at commit, so the next tick recomputes as if the item changed.
        // `--break-self-test villager_life_trades_lazy` 改坏：不生成交易表。
        if life_tamper() != 6 && !villager::ensure_offers(cx.me, cx.mob, cx.ctx) {
            state.player_item = None;
        }
        if let Some(offers) = cx.mob.villager.offers.as_ref() {
            for offer in offers {
                let matches_cost = offer.base_cost_a.item == held
                    || offer.cost_b.as_ref().is_some_and(|cost| cost.item == held);
                if offer.uses < offer.max_uses && matches_cost {
                    state.display_items.push(offer.result.clone());
                }
            }
        }
        if let Some(first) = state.display_items.first().cloned() {
            state.look_time = 900;
            display_as_held_item(cx, first);
        }
    }
    if state.display_items.is_empty() {
        clear_held_item(cx);
        state.look_time = state.look_time.min(40);
    } else if state.display_items.len() >= 2 {
        state.cycle_counter += 1;
        if state.cycle_counter >= 40 {
            state.display_index += 1;
            state.cycle_counter = 0;
            if state.display_index > state.display_items.len() - 1 {
                state.display_index = 0;
            }
            let shown = state.display_items[state.display_index].clone();
            display_as_held_item(cx, shown);
        }
    }
    state.look_time -= 1;
}

/// `ShowTradesToPlayer.displayAsHeldItem`：主手拿着，掉落概率 0。
fn display_as_held_item(cx: &mut Cx, stack: ItemStack) {
    // `setItemSlot` 的 `onEquipItem`：换了东西就发 `EQUIP` / `UNEQUIP`。
    // `onEquipItem` of `setItemSlot`: `EQUIP` / `UNEQUIP` when the stack changes.
    let old = cx.mob.equipment.get(EquipmentSlot::MainHand).clone();
    living::equip_event(cx.me, cx.ctx, &old, &stack);
    cx.mob.equipment.set(EquipmentSlot::MainHand, stack);
    cx.mob
        .equipment
        .set_drop_chance(EquipmentSlot::MainHand, 0.0);
}

/// `ShowTradesToPlayer.clearHeldItem`：主手放空，掉落概率回到 0.085。
fn clear_held_item(cx: &mut Cx) {
    let old = cx.mob.equipment.get(EquipmentSlot::MainHand).clone();
    living::equip_event(cx.me, cx.ctx, &old, &ItemStack::empty());
    cx.mob
        .equipment
        .set(EquipmentSlot::MainHand, ItemStack::empty());
    cx.mob
        .equipment
        .set_drop_chance(EquipmentSlot::MainHand, 0.085);
}

// ---- 小孩玩耍：`PlayTagWithOtherKids`、`JumpOnBed` ----
// ---- Kids playing: `PlayTagWithOtherKids`, `JumpOnBed` ----

/// 别的村民小孩此刻的 `INTERACTION_TARGET`（`whoAreYouChasing`）。
fn kid_chasing(cx: &Cx, kid: EntityUid) -> Option<EntityUid> {
    let mut target = None;
    cx.ctx.with_other(kid, &mut |public| {
        if let KindPublic::Mob(mob) = &public.kind
            && let Some(villager) = mob.villager.as_deref()
        {
            target = villager.interaction_target;
        }
    });
    target
}

/// `PlayTagWithOtherKids`：`chaseKid` 记下追谁、看着它、以 0.6 的速度追到 1 格内。
fn chase_kid(cx: &mut Cx, kid: EntityUid) {
    cx.memories.set(InteractionTarget, MemoryValue::Entity(kid));
    look_at_entity(cx, kid);
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget::to_entity(kid, 0.6, 1)),
    );
}

/// `PlayTagWithOtherKids.create()` 的触发：世界随机 `nextInt(10) == 0` 才玩。有小孩在追
/// 自己就往村子里随便跑（`LandRandomPos.getPos(20, 8)` 最多试 10 次，要落在村庄里）；
/// 否则追被追的人最少（1 到 5 个）的那个；都没人被追就追看得见的第一个小孩。
///
/// The `PlayTagWithOtherKids.create()` trigger: play only on a world `nextInt(10) == 0`.
/// With a kid chasing this one, run somewhere in the village (`LandRandomPos.getPos(20,
/// 8)`, up to 10 tries that must land in a village); otherwise chase the kid with the
/// fewest (1 to 5) chasers, or else the first visible kid.
fn trigger_play_tag(cx: &mut Cx) -> bool {
    if cx.level_next_int(10) != 0 {
        return false;
    }
    let kids: Vec<EntityUid> = cx
        .memories
        .entities(VisibleVillagerBabies)
        .map(<[EntityUid]>::to_vec)
        .unwrap_or_default();
    let me = cx.me.id;
    // `--break-self-test villager_life_tag_first` 改坏：不看谁在追谁，总追第一个。
    if life_tamper() == 9 {
        if let Some(&kid) = kids.first() {
            chase_kid(cx, kid);
        }
        return true;
    }
    if kids.iter().any(|&kid| kid_chasing(cx, kid) == Some(me)) {
        for _ in 0..10 {
            let blocks = cx.ctx.blocks();
            let Some(pos) = goals::land_random_pos(cx.me, cx.mob, blocks, 20, 8) else {
                continue;
            };
            if blocks.poi_is_close_to_village(BlockPos::containing(pos), 1) {
                cx.memories.set(
                    WalkTarget,
                    MemoryValue::Walk(WalkTarget::to_point(pos, 0.6, 0)),
                );
                break;
            }
        }
        return true;
    }
    // `checkHowManyChasersEachFriendHas` 是 `HashMap`，按追的人数稳定排序后取第一个 1..=5
    // 的；人数相同时官方按身份哈希顺序，这里按第一次出现的先后。
    // `checkHowManyChasersEachFriendHas` is a `HashMap`; the first entry with 1..=5 chasers
    // after a stable sort by count wins. Ties follow identity-hash order in vanilla and
    // first appearance here.
    let mut chased: Vec<(EntityUid, i32)> = Vec::new();
    for &kid in &kids {
        if let Some(target) = kid_chasing(cx, kid) {
            match chased.iter_mut().find(|(uid, _)| *uid == target) {
                Some((_, count)) => *count += 1,
                None => chased.push((target, 1)),
            }
        }
    }
    chased.sort_by_key(|&(_, count)| count);
    if let Some(&(target, _)) = chased.iter().find(|(_, count)| (1..=5).contains(count)) {
        chase_kid(cx, target);
        return true;
    }
    if let Some(&kid) = kids.first() {
        chase_kid(cx, kid);
    }
    true
}

/// `JumpOnBed.isJumpable`：`#villager_babies_can_jump_on_bed`。
fn is_jumpable(cx: &Cx, pos: BlockPos) -> bool {
    cx.ctx
        .blocks()
        .block_state(pos)
        .is_tagged(block_tags::VILLAGER_BABIES_CAN_JUMP_ON_BED)
}

/// `JumpOnBed.onOrOverBed`：脚下这格或下面那格能蹦。
fn on_or_over_bed(cx: &Cx) -> bool {
    let pos = cx.me.block_position();
    is_jumpable(cx, pos) || is_jumpable(cx, pos.below())
}

/// `JumpOnBed.nearBed`：在床上（或床上方），或者记着一张最近的床。
fn near_bed(cx: &Cx) -> bool {
    on_or_over_bed(cx) || cx.memories.block_pos(NearestBed).is_some()
}

/// `JumpOnBed.start`：有最近的床就记下来，100 刻内走到，蹦 `3 + nextInt(4)` 次（世界随机），
/// 朝床走去。
fn jump_on_bed_start(state: &mut JumpOnBedState, cx: &mut Cx) {
    let Some(bed) = cx.memories.block_pos(NearestBed) else {
        return;
    };
    state.target_bed = Some(bed);
    state.remaining_time_to_reach_bed = 100;
    state.remaining_jumps = 3 + cx.level_next_int(4);
    state.remaining_cooldown_until_next_jump = 0;
    cx.memories.set(
        WalkTarget,
        MemoryValue::Walk(WalkTarget {
            target: PositionTracker::at_block(bed),
            speed: state.speed,
            close_enough: 0,
        }),
    );
}

/// `JumpOnBed.canStillUse`：还是小孩、床还在、没走累也没蹦累。
fn jump_on_bed_can_still_use(state: &JumpOnBedState, cx: &mut Cx) -> bool {
    let Some(bed) = state.target_bed else {
        return false;
    };
    if !cx.mob.is_baby() || !is_jumpable(cx, bed) {
        return false;
    }
    let on_bed = on_or_over_bed(cx);
    let tired_of_walking = !on_bed && state.remaining_time_to_reach_bed <= 0;
    let tired_of_jumping = on_bed && state.remaining_jumps <= 0;
    !tired_of_walking && !tired_of_jumping
}

/// `JumpOnBed.tick`：没到床上就数走路时间；冷却中就数冷却；站在床面上就蹦一下，冷却 5 刻。
fn jump_on_bed_tick(state: &mut JumpOnBedState, cx: &mut Cx) {
    if !on_or_over_bed(cx) {
        state.remaining_time_to_reach_bed -= 1;
        return;
    }
    if state.remaining_cooldown_until_next_jump > 0 {
        state.remaining_cooldown_until_next_jump -= 1;
        return;
    }
    if is_jumpable(cx, cx.me.block_position()) {
        cx.mob.jump.jump = true;
        state.remaining_jumps -= 1;
        // `--break-self-test villager_life_jump_cooldown` 改坏：冷却 4 刻。
        state.remaining_cooldown_until_next_jump = if life_tamper() == 8 { 4 } else { 5 };
    }
}

// ---- 送礼：`GiveGiftToHero` ----
// ---- Gifts: `GiveGiftToHero` ----

/// `GiveGiftToHero.getNearestTargetableHero`：`NEAREST_VISIBLE_PLAYER` 身上有村庄英雄效果。
fn nearest_targetable_hero(cx: &Cx) -> Option<EntityUid> {
    let uid = cx.memories.entity(NearestVisiblePlayer)?;
    cx.ctx
        .blocks()
        .player_by_uid(uid)
        .filter(|player| player.effects.hero_of_the_village.is_some())
        .map(|_| uid)
}

/// `GiveGiftToHero.tick`：看着英雄；方块距离 5 格内且开始超过 20 刻就扔礼物，否则走过去。
fn gift_tick(state: &mut GiftState, cx: &mut Cx) {
    let Some(hero) = nearest_targetable_hero(cx) else {
        return;
    };
    look_at_entity(cx, hero);
    let Some(player) = cx.ctx.blocks().player_by_uid(hero) else {
        return;
    };
    let own = cx.me.block_position();
    let theirs = BlockPos::containing(player.position);
    if block_dist_sqr(own, theirs) < 25 {
        if cx.time - state.time_since_start > 20 {
            let table = gift_loot_table(cx.mob);
            let request = super::EntityLootRequest::new(table, cx.me, cx.mob, None);
            let eye_y = living::eye_y(cx.me, cx.mob);
            cx.ctx.emit(
                Command::VillagerGift {
                    thrower: cx.me.uuid,
                    request,
                    position: cx.me.position,
                    eye_y,
                    target: player.position,
                },
                cx.me,
            );
            state.gift_given_during_this_run = true;
        }
    } else {
        cx.memories.set(
            WalkTarget,
            MemoryValue::Walk(WalkTarget {
                target: PositionTracker::Entity {
                    uid: hero,
                    track_eye: true,
                    target_eye: false,
                },
                speed: 0.5,
                close_enough: 5,
            }),
        );
    }
}

/// `GiveGiftToHero.getLootTableToThrow`：幼年给 `baby_gift`，13 种有工作站的职业各给一张，
/// 其余（无业、傻子）给 `unemployed_gift`。
fn gift_loot_table(mob: &super::Mob) -> &'static str {
    if mob.is_baby() {
        return "minecraft:gameplay/hero_of_the_village/baby_gift";
    }
    let name = facts::profession(mob.villager.profession).map_or("", |entry| entry.name);
    match name {
        "minecraft:armorer" => "minecraft:gameplay/hero_of_the_village/armorer_gift",
        "minecraft:butcher" => "minecraft:gameplay/hero_of_the_village/butcher_gift",
        "minecraft:cartographer" => "minecraft:gameplay/hero_of_the_village/cartographer_gift",
        "minecraft:cleric" => "minecraft:gameplay/hero_of_the_village/cleric_gift",
        "minecraft:farmer" => "minecraft:gameplay/hero_of_the_village/farmer_gift",
        "minecraft:fisherman" => "minecraft:gameplay/hero_of_the_village/fisherman_gift",
        "minecraft:fletcher" => "minecraft:gameplay/hero_of_the_village/fletcher_gift",
        "minecraft:leatherworker" => "minecraft:gameplay/hero_of_the_village/leatherworker_gift",
        "minecraft:librarian" => "minecraft:gameplay/hero_of_the_village/librarian_gift",
        "minecraft:mason" => "minecraft:gameplay/hero_of_the_village/mason_gift",
        "minecraft:shepherd" => "minecraft:gameplay/hero_of_the_village/shepherd_gift",
        "minecraft:toolsmith" => "minecraft:gameplay/hero_of_the_village/toolsmith_gift",
        "minecraft:weaponsmith" => "minecraft:gameplay/hero_of_the_village/weaponsmith_gift",
        _ => "minecraft:gameplay/hero_of_the_village/unemployed_gift",
    }
}

fn interact_with(kind: MobType, speed: f32) -> Kind {
    Kind::Villager(Behavior::InteractWith {
        kind,
        max_dist: 8,
        speed,
        close_enough: 2,
    })
}

fn show_trades() -> Kind {
    Kind::Villager(Behavior::ShowTradesToPlayer(Box::default()))
}

fn give_gift() -> Kind {
    Kind::Villager(Behavior::GiveGiftToHero(Box::default()))
}

fn jump_on_bed(speed: f32) -> Kind {
    Kind::Villager(Behavior::JumpOnBed(Box::new(JumpOnBedState {
        speed,
        ..JumpOnBedState::default()
    })))
}

fn trade_with_villager() -> Kind {
    Kind::Villager(Behavior::TradeWithVillager(Box::default()))
}

fn look_target(filter: LookFilter, max_dist: f32) -> Kind {
    Kind::Villager(Behavior::SetEntityLookTarget { filter, max_dist })
}

fn full_look_behavior() -> (i32, Kind) {
    (
        5,
        Kind::Gate(Box::new(Gate::run_one(
            Vec::new(),
            vec![
                (look_target(LookFilter::Mob(MobType::Cat), 8.0), 8),
                (look_target(LookFilter::Mob(MobType::Villager), 8.0), 2),
                (look_target(LookFilter::Player, 8.0), 2),
                (
                    look_target(LookFilter::Category(MobCategory::Creature), 8.0),
                    1,
                ),
                (
                    look_target(LookFilter::Category(MobCategory::WaterCreature), 8.0),
                    1,
                ),
                (
                    look_target(LookFilter::Category(MobCategory::Axolotls), 8.0),
                    1,
                ),
                (
                    look_target(
                        LookFilter::Category(MobCategory::UndergroundWaterCreature),
                        8.0,
                    ),
                    1,
                ),
                (
                    look_target(LookFilter::Category(MobCategory::WaterAmbient), 8.0),
                    1,
                ),
                (
                    look_target(LookFilter::Category(MobCategory::Monster), 8.0),
                    1,
                ),
                (Kind::DoNothing { min: 30, max: 60 }, 2),
            ],
        ))),
    )
}

fn minimal_look_behavior() -> (i32, Kind) {
    (
        5,
        Kind::Gate(Box::new(Gate::run_one(
            Vec::new(),
            vec![
                (look_target(LookFilter::Mob(MobType::Villager), 8.0), 2),
                (look_target(LookFilter::Player, 8.0), 2),
                (Kind::DoNothing { min: 30, max: 60 }, 8),
            ],
        ))),
    )
}

fn core_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Core,
        vec![
            (0, Kind::Swim { chance: 0.8 }),
            (
                0,
                Kind::Villager(Behavior::InteractWithDoor(Box::default())),
            ),
            (0, Kind::LookAtTargetSink { min: 45, max: 90 }),
            (0, Kind::Villager(Behavior::PanicTrigger)),
            (0, Kind::Villager(Behavior::WakeUp)),
            (0, Kind::Villager(Behavior::ReactToBell)),
            (0, Kind::Villager(Behavior::SetRaidStatus)),
            (
                0,
                Kind::Villager(Behavior::ValidateNearbyPoi(ValidatePoiSlot::JobSite)),
            ),
            (
                0,
                Kind::Villager(Behavior::ValidateNearbyPoi(
                    ValidatePoiSlot::PotentialJobSite,
                )),
            ),
            (1, Kind::MoveToTargetSink(MoveToTargetSink::new(false))),
            (2, Kind::Villager(Behavior::PoiCompetitorScan)),
            (
                3,
                Kind::Villager(Behavior::LookAndFollowTradingPlayerSink { speed }),
            ),
            (
                5,
                Kind::Villager(Behavior::GoToWantedItem { speed, max_dist: 4 }),
            ),
            (
                6,
                Kind::Villager(Behavior::AcquirePoi(Box::new(AcquirePoiState::new(
                    PoiAcquireSlot::JobSite,
                )))),
            ),
            (7, Kind::Villager(Behavior::GoToPotentialJobSite { speed })),
            (8, Kind::Villager(Behavior::YieldJobSite { speed })),
            (
                10,
                Kind::Villager(Behavior::AcquirePoi(Box::new(AcquirePoiState::new(
                    PoiAcquireSlot::Home,
                )))),
            ),
            (
                10,
                Kind::Villager(Behavior::AcquirePoi(Box::new(AcquirePoiState::new(
                    PoiAcquireSlot::MeetingPoint,
                )))),
            ),
            (10, Kind::Villager(Behavior::AssignProfessionFromJobSite)),
            (10, Kind::Villager(Behavior::ResetProfession)),
        ],
    )
}

fn work_package(is_farmer: bool, speed: f32) -> ActivityData {
    let work_at_poi = Kind::Villager(Behavior::WorkAtPoi {
        is_composter: is_farmer,
        last_check: 0,
    });
    let harvest_weight = if is_farmer { 2 } else { 5 };
    let bonemeal_weight = if is_farmer { 4 } else { 7 };
    ActivityData::with_priorities(
        Activity::Work,
        vec![
            minimal_look_behavior(),
            (
                5,
                Kind::Gate(Box::new(Gate::run_one(
                    Vec::new(),
                    vec![
                        (work_at_poi, 7),
                        (
                            Kind::Villager(Behavior::StrollAroundPoi {
                                memory: JobSite,
                                speed: 0.4,
                                max_dist: 4,
                                next_ok_start: 0,
                            }),
                            2,
                        ),
                        (
                            Kind::Villager(Behavior::StrollToPoi {
                                memory: JobSite,
                                speed: 0.4,
                                close_enough: 1,
                                max_dist: 10,
                                next_ok_start: 0,
                            }),
                            5,
                        ),
                        (
                            Kind::Villager(Behavior::StrollToPoiList {
                                list_memory: SecondaryJobSite,
                                primary_memory: JobSite,
                                speed,
                                close_enough: 1,
                                max_dist: 6,
                                next_ok_start: 0,
                            }),
                            5,
                        ),
                        (
                            Kind::Villager(Behavior::HarvestFarmland(Box::default())),
                            harvest_weight,
                        ),
                        (
                            Kind::Villager(Behavior::UseBonemeal(Box::default())),
                            bonemeal_weight,
                        ),
                    ],
                ))),
            ),
            (10, show_trades()),
            (10, Kind::Villager(Behavior::SetLookAndInteractPlayer)),
            (
                2,
                Kind::Villager(Behavior::WalkTargetFromBlockMemory {
                    memory: JobSite,
                    speed,
                    close_enough: 9,
                    too_far_distance: 100,
                    too_long_unreachable: 1200,
                }),
            ),
            (3, give_gift()),
            (99, Kind::Villager(Behavior::UpdateActivityFromSchedule)),
        ],
    )
    .when(vec![(JobSite, ValuePresent)])
}

fn play_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Play,
        vec![
            (
                0,
                Kind::MoveToTargetSink(MoveToTargetSink::with_duration(80, 120, false)),
            ),
            full_look_behavior(),
            (5, Kind::Villager(Behavior::PlayTagWithOtherKids)),
            (
                5,
                Kind::Gate(Box::new(Gate::run_one(
                    vec![(VisibleVillagerBabies, ValueAbsent)],
                    vec![
                        (interact_with(MobType::Villager, speed), 2),
                        (interact_with(MobType::Cat, speed), 1),
                        (
                            Kind::Villager(Behavior::VillageBoundRandomStroll {
                                speed,
                                max_xz: 10,
                                max_y: 7,
                            }),
                            1,
                        ),
                        (
                            Kind::WalkTargetFromLook {
                                speed: Speed::fixed(speed),
                                close_enough: 2,
                            },
                            1,
                        ),
                        (jump_on_bed(speed), 2),
                        (Kind::DoNothing { min: 20, max: 40 }, 2),
                    ],
                ))),
            ),
            (99, Kind::Villager(Behavior::UpdateActivityFromSchedule)),
        ],
    )
}

fn rest_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Rest,
        vec![
            (
                2,
                Kind::Villager(Behavior::WalkTargetFromBlockMemory {
                    memory: Home,
                    speed,
                    close_enough: 1,
                    too_far_distance: 150,
                    too_long_unreachable: 1200,
                }),
            ),
            (
                3,
                Kind::Villager(Behavior::ValidateNearbyPoi(ValidatePoiSlot::Home)),
            ),
            (
                3,
                Kind::Villager(Behavior::SleepInBed {
                    next_ok_start_time: 0,
                }),
            ),
            (
                5,
                Kind::Gate(Box::new(Gate::run_one(
                    vec![(Home, ValueAbsent)],
                    vec![
                        (
                            Kind::Villager(Behavior::SetClosestHomeAsWalkTarget(Box::new(
                                ClosestHomeState {
                                    speed,
                                    last_update: 0,
                                    batch_cache: Vec::new(),
                                },
                            ))),
                            1,
                        ),
                        (Kind::Villager(Behavior::InsideBrownianWalk { speed }), 4),
                        (
                            Kind::Villager(Behavior::GoToClosestVillage {
                                speed,
                                close_enough: 4,
                            }),
                            2,
                        ),
                        (Kind::DoNothing { min: 20, max: 40 }, 2),
                    ],
                ))),
            ),
            minimal_look_behavior(),
            (99, Kind::Villager(Behavior::UpdateActivityFromSchedule)),
        ],
    )
}

fn meet_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Meet,
        vec![
            (
                2,
                Kind::Villager(Behavior::MeetTriggerGate(Box::new(MeetGateState {
                    stroll_next_ok: 0,
                    random: JavaRandom::new(0),
                    order: [0, 1],
                }))),
            ),
            (10, show_trades()),
            (10, Kind::Villager(Behavior::SetLookAndInteractPlayer)),
            (
                2,
                Kind::Villager(Behavior::WalkTargetFromBlockMemory {
                    memory: MeetingPoint,
                    speed,
                    close_enough: 6,
                    too_far_distance: 100,
                    too_long_unreachable: 200,
                }),
            ),
            (3, give_gift()),
            (
                3,
                Kind::Villager(Behavior::ValidateNearbyPoi(ValidatePoiSlot::MeetingPoint)),
            ),
            (
                3,
                Kind::Gate(Box::new(Gate::ordered_run_one(
                    Vec::new(),
                    vec![InteractionTarget],
                    vec![(trade_with_villager(), 1)],
                ))),
            ),
            full_look_behavior(),
            (99, Kind::Villager(Behavior::UpdateActivityFromSchedule)),
        ],
    )
    .when(vec![(MeetingPoint, ValuePresent)])
}

fn idle_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Idle,
        vec![
            (
                2,
                Kind::Gate(Box::new(Gate::run_one(
                    Vec::new(),
                    vec![
                        (interact_with(MobType::Villager, speed), 2),
                        (Kind::Villager(Behavior::InteractWithBreed { speed }), 1),
                        (interact_with(MobType::Cat, speed), 1),
                        (
                            Kind::Villager(Behavior::VillageBoundRandomStroll {
                                speed,
                                max_xz: 10,
                                max_y: 7,
                            }),
                            1,
                        ),
                        (
                            Kind::WalkTargetFromLook {
                                speed: Speed::fixed(speed),
                                close_enough: 2,
                            },
                            1,
                        ),
                        (jump_on_bed(speed), 1),
                        (Kind::DoNothing { min: 30, max: 60 }, 1),
                    ],
                ))),
            ),
            (3, give_gift()),
            (3, Kind::Villager(Behavior::SetLookAndInteractPlayer)),
            (3, show_trades()),
            (
                3,
                Kind::Gate(Box::new(Gate::ordered_run_one(
                    Vec::new(),
                    vec![InteractionTarget],
                    vec![(trade_with_villager(), 1)],
                ))),
            ),
            (
                3,
                Kind::Gate(Box::new(Gate::ordered_run_one(
                    Vec::new(),
                    vec![BreedTarget],
                    vec![(Kind::Villager(Behavior::MakeLove { birth_timestamp: 0 }), 1)],
                ))),
            ),
            full_look_behavior(),
            (99, Kind::Villager(Behavior::UpdateActivityFromSchedule)),
        ],
    )
}

fn panic_package(speed: f32) -> ActivityData {
    let panic_speed = speed * 1.5;
    ActivityData::with_priorities(
        Activity::Panic,
        vec![
            (0, Kind::Villager(Behavior::CalmDown)),
            (
                1,
                Kind::Villager(Behavior::WalkAwayFromEntity {
                    memory: NearestHostile,
                    speed: panic_speed,
                    desired_distance: 6,
                    check_no_walk_target: false,
                }),
            ),
            (
                1,
                Kind::Villager(Behavior::WalkAwayFromEntity {
                    memory: HurtByEntity,
                    speed: panic_speed,
                    desired_distance: 6,
                    check_no_walk_target: false,
                }),
            ),
            (
                3,
                Kind::Villager(Behavior::VillageBoundRandomStroll {
                    speed: panic_speed,
                    max_xz: 2,
                    max_y: 2,
                }),
            ),
            minimal_look_behavior(),
        ],
    )
}

fn pre_raid_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::PreRaid,
        vec![
            (0, Kind::Villager(Behavior::RingBell)),
            (
                0,
                Kind::Villager(Behavior::PreRaidTriggerGate(Box::new(PreRaidGateState {
                    speed,
                    random: JavaRandom::new(0),
                    order: [0, 1],
                }))),
            ),
            minimal_look_behavior(),
            (99, Kind::Villager(Behavior::ResetRaidStatus)),
        ],
    )
}

fn raid_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Raid,
        vec![
            (
                0,
                Kind::Villager(Behavior::RaidCelebrateTriggerGate(Box::new(
                    RaidCelebrateGateState {
                        speed,
                        random: JavaRandom::new(0),
                        order: [0, 1],
                    },
                ))),
            ),
            (0, Kind::Villager(Behavior::CelebrateVillagersSurvivedRaid)),
            (
                2,
                Kind::Villager(Behavior::RaidLocateHidingPlace {
                    radius: 24,
                    speed: speed * 1.4,
                    close_enough: 1,
                }),
            ),
            minimal_look_behavior(),
            (99, Kind::Villager(Behavior::ResetRaidStatus)),
        ],
    )
}

fn hide_package(speed: f32) -> ActivityData {
    ActivityData::with_priorities(
        Activity::Hide,
        vec![
            (
                0,
                Kind::Villager(Behavior::SetHiddenState {
                    stay_hidden_ticks: 15 * 20,
                    close_enough_dist: 3,
                    ticks_hidden: 0,
                }),
            ),
            (
                1,
                Kind::Villager(Behavior::LocateHidingPlace {
                    radius: 32,
                    speed: speed * 1.25,
                    close_enough: 2,
                }),
            ),
            minimal_look_behavior(),
        ],
    )
}

fn build_template(baby: bool, is_farmer: bool) -> BrainTemplate {
    let mut activities = Vec::with_capacity(9);
    if baby {
        activities.push(play_package(SPEED_MODIFIER));
    } else {
        activities.push(work_package(is_farmer, SPEED_MODIFIER));
    }
    activities.push(core_package(SPEED_MODIFIER));
    activities.push(meet_package(SPEED_MODIFIER));
    activities.push(rest_package(SPEED_MODIFIER));
    activities.push(idle_package(SPEED_MODIFIER));
    activities.push(panic_package(SPEED_MODIFIER));
    activities.push(pre_raid_package(SPEED_MODIFIER));
    activities.push(raid_package(SPEED_MODIFIER));
    activities.push(hide_package(SPEED_MODIFIER));
    BrainTemplate::new(&VILLAGER_SENSORS, activities)
}

fn is_farmer_profession(profession: i32) -> bool {
    facts::profession(profession).is_some_and(|entry| entry.name == "minecraft:farmer")
}

/// 构造村民大脑并绑上日程（`Villager` 或 `BabyVillager`）；传感器的随机起始延迟由调用方抽。
///
/// Builds a villager brain with its schedule attached (`Villager` or `BabyVillager`);
/// callers draw sensor start delays from the mob's random.
pub fn brain(baby: bool, profession: i32) -> Brain {
    let mut brain = if baby {
        Brain::cached(&BABY_TEMPLATE, || build_template(true, false))
    } else if is_farmer_profession(profession) {
        Brain::cached(&ADULT_FARMER_TEMPLATE, || build_template(false, true))
    } else {
        Brain::cached(&ADULT_DEFAULT_TEMPLATE, || build_template(false, false))
    };
    brain.set_schedule(Some(if baby {
        ActivitySchedule::BabyVillager
    } else {
        ActivitySchedule::Villager
    }));
    brain
}

/// `Villager.registerBrainGoals`：设置日程并立即按当前世界时钟更新一次活动。
///
/// `Villager.registerBrainGoals`: sets the schedule and immediately updates the active
/// activity from the current world clock.
pub fn register_brain_goals(mob: &mut Mob, blocks: &dyn BlockView, game_time: i64) {
    let schedule = if mob.is_baby() {
        ActivitySchedule::BabyVillager
    } else {
        ActivitySchedule::Villager
    };
    if let Some(brain) = mob.brain.as_mut() {
        brain.set_schedule(Some(schedule));
        brain.update_activity_from_schedule(blocks, game_time);
    }
}

/// `Villager.refreshBrain(ServerLevel)`：`stopAll` → `pack` → 按当前年龄和职业重建大脑 →
/// 拷贝可序列化记忆、播种闸门并抽 9 个传感器延迟 → `registerBrainGoals`。
///
/// `Villager.refreshBrain(ServerLevel)`: `stopAll` → `pack` → rebuild for current age
/// and profession → restore serialisable memories, seed gates and draw 9 sensor delays →
/// `registerBrainGoals`.
pub fn refresh_brain(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let old = mob.brain.take();
    if let Some(mut old_brain) = old {
        old_brain.stop_all(me, mob, ctx);
        let mut fresh = brain(mob.is_baby(), mob.villager.profession);
        fresh.seed_shuffles(me.random.state());
        fresh.randomly_delay_start(&mut me.random);
        fresh.copy_packed_memories_from(&old_brain);
        mob.brain = Some(Box::new(fresh));
    } else {
        let mut fresh = brain(mob.is_baby(), mob.villager.profession);
        fresh.seed_shuffles(me.random.state());
        fresh.randomly_delay_start(&mut me.random);
        mob.brain = Some(Box::new(fresh));
    }
    let time = ctx.blocks().game_time();
    register_brain_goals(mob, ctx.blocks(), time);
}

/// 离线（无 `EntityCtx`）版本的 `refreshBrain`，给 NBT 读档和无上下文的年龄边界切换用。
///
/// Offline (no `EntityCtx`) `refreshBrain`, for NBT loading and context-free age transitions.
pub fn refresh_brain_offline(me: &mut Entity, mob: &mut Mob) {
    let old = mob.brain.take();
    let mut fresh = brain(mob.is_baby(), mob.villager.profession);
    fresh.seed_shuffles(me.random.state());
    fresh.randomly_delay_start(&mut me.random);
    if let Some(old_brain) = old {
        fresh.copy_packed_memories_from(&old_brain);
    }
    mob.brain = Some(Box::new(fresh));
}

/// 判据（对照 Purpur `Villager.canTravelFrom` / `canTravelTo`）：
/// 检查村民脚部所在格的东、西、北、南四个水平邻格。任一邻格可水平进入（脚部格与成年村民的
/// 头部格都不是阻挡型 `PathType`，且下方 3 格内有可落脚方块或水）即视为未受困；
/// 四个水平邻格全部不可通行时判为被困（例如 1×1 石墙加工作站的交易隔间）。
///
/// Stuck criterion (matching Purpur `Villager.canTravelFrom` / `canTravelTo`):
/// checks the four horizontal neighbours (E/W/N/S) of the villager's feet block. If any
/// neighbour can be stepped into horizontally (passable `PathType` at feet and, for adults,
/// head, with solid footing or water within 3 blocks down), the villager is free; otherwise
/// all four neighbours are impassable and the villager is stuck (e.g. a 1×1 trading stall).
pub fn is_villager_stuck(me: &Entity, mob: &Mob, blocks: &dyn BlockView) -> bool {
    let feet = BlockPos::containing(Vec3::new(
        me.position.x,
        me.position.y + 0.0625,
        me.position.z,
    ));
    let adult = !mob.is_baby();
    const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    !DIRS
        .into_iter()
        .any(|(dx, dz)| can_step_into_neighbor(blocks, feet.offset(dx, 0, dz), adult))
}

fn can_step_into_neighbor(blocks: &dyn BlockView, pos: BlockPos, adult: bool) -> bool {
    use super::path;
    use mc_bamboo_data::PathType;

    let passable = |pt: PathType| {
        matches!(
            pt,
            PathType::Open
                | PathType::Walkable
                | PathType::WalkableDoor
                | PathType::DoorOpen
                | PathType::DoorWoodClosed
                | PathType::Rail
                | PathType::Water
                | PathType::WaterBorder
                | PathType::Trapdoor
                | PathType::OnTopOfTrapdoor
        )
    };
    if !passable(path::state_path_type(blocks.block_state(pos))) {
        return false;
    }
    if adult && !passable(path::state_path_type(blocks.block_state(pos.above()))) {
        return false;
    }
    // 下方 3 格内有可落脚方块或水即可（避免把悬空 1×1 柱子 / 岩浆沟误判成未受困）。
    // Require safe footing or water within 3 blocks down (so a 1×1 pillar over a pit/lava counts as stuck).
    for dy in 1..=3 {
        let below = path::state_path_type(blocks.block_state(pos.offset(0, -dy, 0)));
        if matches!(
            below,
            PathType::Lava | PathType::Fire | PathType::Damaging | PathType::DamageCautious
        ) {
            return false;
        }
        if below != PathType::Open {
            return true;
        }
    }
    false
}

/// `Villager.customServerAiStep`：推进大脑（支持三档降频、被困村民降频与睡觉村民降频，
/// 跳过刻由 `Brain::tick_by(gap)` 补齐），随后判袭击里冒不冒汗。
///
/// `Villager.customServerAiStep`: ticks the brain (supporting three-tier, stuck-villager
/// lobotomize, and sleeping-villager throttling via `Brain::tick_by(gap)`), then decides
/// whether a raid makes it sweat.
pub(super) fn custom_server_ai_step(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    decision_gap: i64,
) {
    let blocks = ctx.blocks();
    let rules = blocks.block_game_rules();
    let now = blocks.game_time();

    let lobotomize_on = rules.villager_lobotomize;
    let sleep_interval = i64::from(rules.villager_sleep_brain_interval.max(0));

    let effective_gap = if !lobotomize_on && sleep_interval <= 1 {
        // 精确模式快速路径：两项村民降频开关都关着，与官方逐位一致。
        // Exact-mode fast path: both villager throttling switches are off.
        mob.throttle.villager_last_brain = now;
        Some(decision_gap.max(1))
    } else {
        let general_exempt = super::throttle::villager_throttle_exempt(mob, now);
        let hostile_near = mob
            .brain
            .as_deref()
            .is_some_and(|brain| brain.memories.has(NearestHostile));
        let hurt_now = mob.hurt_time > 0
            || (mob.last_damage_source.is_some()
                && now.saturating_sub(mob.last_damage_stamp) <= 40)
            || mob
                .brain
                .as_deref()
                .is_some_and(|brain| brain.memories.has(HurtBy));

        let mut target_interval: i64 = 1;

        // 睡觉村民降频：钟声 / 敌对生物 / 恐慌（及交易、袭击、隐藏）豁免。
        if sleep_interval > 1 && mob.villager.sleeping && !general_exempt && !hostile_near {
            target_interval = target_interval.max(sleep_interval);
        }

        // 被困村民降频（照 Purpur lobotomize）：被打 / 敌对生物 / 恐慌 / 交易 / 钟声立刻回每刻。
        if lobotomize_on {
            let interval = i64::from(rules.villager_lobotomize_interval.max(1));
            let eligible = !general_exempt
                && !hurt_now
                && !hostile_near
                && (!rules.villager_lobotomize_wait_trade_lock || mob.villager.xp > 0);
            if !eligible {
                mob.throttle.villager_lobotomized = false;
                mob.throttle.villager_lobotomize_checked = i64::MIN;
            } else {
                let recheck = mob.throttle.villager_lobotomize_checked == i64::MIN
                    || now.saturating_sub(mob.throttle.villager_lobotomize_checked) >= interval;
                if recheck {
                    mob.throttle.villager_lobotomized = is_villager_stuck(me, mob, blocks);
                    mob.throttle.villager_lobotomize_checked = now;
                }
                if mob.throttle.villager_lobotomized {
                    target_interval = target_interval.max(interval);
                }
            }
        } else {
            mob.throttle.villager_lobotomized = false;
            mob.throttle.villager_lobotomize_checked = i64::MIN;
        }

        let last = mob.throttle.villager_last_brain;
        let run_now = if target_interval <= 1 || last == i64::MIN {
            true
        } else {
            let elapsed = now.saturating_sub(last);
            let phase = super::throttle::decision_phase(now, me.id);
            elapsed >= target_interval || phase.rem_euclid(target_interval) == 0
        };
        if run_now {
            let gap = if last == i64::MIN {
                decision_gap.max(1)
            } else {
                now.saturating_sub(last).max(decision_gap).max(1)
            };
            mob.throttle.villager_last_brain = now;
            Some(gap)
        } else {
            None
        }
    };

    if let Some(gap) = effective_gap {
        super::brain::Brain::tick_attached(me, mob, ctx, gap);
        // 袭击进行中的村民偶尔冒汗（实体事件 42）。
        // A villager in an active raid sweats now and then (entity event 42).
        if !mob.no_ai
            && me.random.next_int_bounded(100) == 0
            && ctx
                .blocks()
                .raid_at(me.block_position())
                .is_some_and(|raid| raid.active && !raid.is_over)
        {
            mob.events.push(MobEvent::EntityEvent { event: 42 });
        }
    }

    // `Villager.customServerAiStep`：上一笔交易的玩家记一条 `TRADE` 声望、冒开心粒子
    // （实体事件 14）再清掉；交易表为空却仍在交易时按官方 `stopTrading()`。
    // `Villager.customServerAiStep`: the last traded player gets a `TRADE` reputation event
    // and happy particles (entity event 14), then is cleared; an empty offer list while
    // trading triggers the official `stopTrading()`.
    if let Some(player) = mob.villager.last_traded_player.take() {
        if let Some(uuid) = ctx
            .blocks()
            .player_by_uid(player)
            .and_then(|view| view.uuid)
        {
            villager::on_reputation_event_from(
                mob,
                ctx.blocks(),
                villager::ReputationEvent::Trade,
                uuid,
            );
        }
        mob.events.push(MobEvent::EntityEvent { event: 14 });
    }
    let offers_empty = mob
        .villager
        .offers
        .as_ref()
        .is_none_or(|offers| offers.is_empty());
    if offers_empty && mob.villager.is_trading() {
        mob.villager.stop_trading();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
    use mc_bamboo_protocol::components::value::GlobalPos;

    /// 袭击进行中的村民约每 100 刻冒一次汗，平时和袭击结束后不冒。
    ///
    /// A villager sweats about once every 100 ticks of an active raid, and not otherwise.
    #[test]
    fn villagers_sweat_only_during_a_raid() {
        let sweats = |raid| {
            let mut level = TestLevel::new();
            level.raid = raid;
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
            let mut mob = Mob::new(MobType::Villager);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            for _ in 0..2000 {
                custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            }
            mob.events
                .iter()
                .filter(|event| matches!(event, MobEvent::EntityEvent { event: 42 }))
                .count()
        };
        let raid = super::super::goals::tests::active_raid(1);
        assert!((5..=50).contains(&sweats(Some(raid))));
        assert_eq!(sweats(None), 0);
        let over = crate::entity::raid::RaidView {
            is_over: true,
            ..raid
        };
        assert_eq!(sweats(Some(over)), 0);
    }

    /// 成年默认、成年农民、幼年三种模板的传感器表、活动表与进入条件和官方一致。
    #[test]
    fn villager_ticks_keep_the_brain_allocation_and_advance_memory() {
        let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let mut mob = Mob::new(MobType::Villager);
        let brain = mob.brain.as_deref_mut().unwrap();
        brain
            .memories
            .set_with_ttl(GolemDetectedRecently, MemoryValue::Bool(true), 10);
        let address = std::ptr::from_ref(brain);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut ctx = PreciseCtx::new(&mut world, me.id);
        custom_server_ai_step(&mut me, &mut mob, &mut ctx, 3);
        let brain = mob.brain.as_deref().unwrap();
        assert!(std::ptr::eq(address, brain));
        assert_eq!(brain.memories.time_until_expiry(GolemDetectedRecently), 7);
    }

    #[test]
    fn villager_brain_templates_match_vanilla_structure() {
        let adult = brain(false, 0);
        let farmer = brain(false, facts::profession_id("minecraft:farmer").unwrap());
        let baby = brain(true, 0);

        // 9 个传感器严格按登记顺序。
        let sensor_names: Vec<&str> = adult
            .sensor_table()
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        assert_eq!(
            sensor_names,
            vec![
                "NearestLivingEntitySensor",
                "PlayerSensor",
                "NearestItemSensor",
                "NearestBedSensor",
                "HurtBySensor",
                "VillagerHostilesSensor",
                "VillagerBabiesSensor",
                "SecondaryPoiSensor",
                "GolemSensor",
            ]
        );

        // 成年有 WORK，没有 PLAY；幼年有 PLAY，没有 WORK。
        assert!(adult.table_activities().contains(&Activity::Work));
        assert!(!adult.table_activities().contains(&Activity::Play));
        assert!(baby.table_activities().contains(&Activity::Play));
        assert!(!baby.table_activities().contains(&Activity::Work));

        // 农民用 WorkAtComposter，其余成年职业用 WorkAtPoi。
        assert!(
            farmer
                .behavior_table()
                .iter()
                .any(|(_, act, name)| *act == "work" && name.contains("WorkAtComposter"))
        );
        assert!(
            adult
                .behavior_table()
                .iter()
                .any(|(_, act, name)| *act == "work" && name.contains("WorkAtPoi"))
        );

        // 活动进入条件：成年 WORK 要 JOB_SITE，MEET 要 MEETING_POINT；幼年只有 MEET。
        assert_eq!(
            adult.requirement_table(),
            vec![
                ("work", vec![("job_site", "value_present")]),
                ("meet", vec![("meeting_point", "value_present")]),
            ]
        );
        assert_eq!(
            baby.requirement_table(),
            vec![("meet", vec![("meeting_point", "value_present")])]
        );
        assert_eq!(adult.schedule(), Some(ActivitySchedule::Villager));
        assert_eq!(baby.schedule(), Some(ActivitySchedule::BabyVillager));
    }

    /// `refresh_brain` 保留可序列化记忆（如 `HOME`、`LAST_SLEPT`），丢弃不可序列化记忆
    /// （如 `HURT_BY`、`WALK_TARGET`），并按新年龄切换日程。
    #[test]
    fn refresh_brain_preserves_serializable_memories_only() {
        let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let mut mob = Mob::new(MobType::Villager);
        let home = GlobalPos {
            dimension: "minecraft:overworld".to_owned(),
            pos: BlockPos::new(1, 64, 2),
        };
        {
            let brain = mob.brain.as_mut().expect("villager has brain");
            brain
                .memories
                .set(Home, MemoryValue::GlobalPos(home.clone()));
            brain.memories.set(LastSlept, MemoryValue::Long(500));
            brain.memories.set(WalkTarget, MemoryValue::Unit);
        }

        mob.age = -24_000;
        let mut level = TestLevel::new();
        level.clock_ticks = 3000; // 幼年 PLAY 窗口
        let mut ticks = BlockTicks::new();
        ticks.set_time(50);
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            refresh_brain(&mut me, &mut mob, &mut ctx);
        }

        let brain = mob.brain.as_ref().expect("villager still has brain");
        assert_eq!(brain.schedule(), Some(ActivitySchedule::BabyVillager));
        assert_eq!(brain.active_names(), vec!["core", "play"]);
        assert_eq!(brain.memories.global_pos(Home), Some(&home));
        assert_eq!(brain.memories.long(LastSlept), Some(500));
        assert!(!brain.memories.has(WalkTarget));
    }

    /// 受伤触发 `VillagerPanicTrigger` 立即切到 `PANIC` 并清理旧移动/注视记忆；
    /// 伤害消失后 `VillagerCalmDown` 切回日程活动。
    #[test]
    fn profession_veto_filters_assignment_and_loss() {
        use crate::entity::{
            Entity,
            hooks::{CAREER, testing},
        };
        let mut level = crate::testing::TestLevel::new();
        let sink = testing::listen(&mut level, CAREER, true);
        let mut ticks = crate::BlockTicks::new();
        let world = crate::World::new(&mut level, &mut ticks);
        let entity = Entity::by_mob_type(
            crate::entity::mob::MobType::Villager,
            mc_bamboo_core::Vec3::default(),
        );
        world.level().entity_hooks().scope(|| {
            assert!(refuses_career(&entity, 0, 1));
            assert!(refuses_career(&entity, 1, 0));
        });
        assert_eq!(testing::seen(&sink), ["career", "career"]);
    }

    #[test]
    fn panic_trigger_and_calm_down_switch_activities() {
        let mut level = TestLevel::new();
        level.clock_ticks = 500; // 成年 IDLE 窗口
        let mut ticks = BlockTicks::new();
        ticks.set_time(100);
        let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let mut mob = Mob::new(MobType::Villager);
        {
            let world = World::new(&mut level, &mut ticks);
            register_brain_goals(&mut mob, &world, 100);
        }
        assert_eq!(
            mob.brain.as_ref().unwrap().active_names(),
            vec!["core", "idle"]
        );

        // 记录最近受伤（`HurtBySensor` 写入 `HurtBy`）并放一个旧的 `LookTarget`。
        mob.last_damage_source = Some(super::super::DamageSource::environment(
            super::super::DamageKind::Generic,
        ));
        mob.last_damage_stamp = 100;
        mob.brain.as_mut().unwrap().memories.set(
            LookTarget,
            MemoryValue::Look(PositionTracker::at_block(BlockPos::new(5, 64, 5))),
        );
        ticks.set_time(101);
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
        }
        let brain = mob.brain.as_ref().unwrap();
        assert_eq!(brain.active_names(), vec!["core", "panic"]);
        assert!(!brain.memories.has(LookTarget));

        // 伤害过期（>40 刻）且 `HurtBySensor` 再次扫描后擦除 `HurtBy`，`VillagerCalmDown` 切回 `IDLE`。
        for step in 1..=25 {
            ticks.set_time(140 + step);
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
        }
        assert_eq!(
            mob.brain.as_ref().unwrap().active_names(),
            vec!["core", "idle"]
        );
    }

    /// 被困判据：1×1 石墙 + 工作站隔间判被困，空地 / 木门 / 5×5 房间不困，
    /// 1 格净空成年困、幼年不困，四面深坑判被困。
    #[test]
    fn stuck_villager_detection_matches_four_neighbor_criterion() {
        use crate::BlockState;
        use mc_bamboo_data::blocks;

        let mut level = TestLevel::new();
        for x in -8..=8 {
            for z in -8..=8 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        let mut ticks = BlockTicks::new();
        let adult_me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let adult_mob = Mob::new(MobType::Villager);
        let mut baby_mob = Mob::new(MobType::Villager);
        baby_mob.age = -24_000;

        // 空地：不困。
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(!is_villager_stuck(&adult_me, &adult_mob, &world));
        }

        // 1×1 交易隔间：三面两格高石墙 + 前面工作站（木桶）。
        for y in 64..66 {
            level.set(BlockPos::new(-1, y, 0), BlockState(blocks::STONE));
            level.set(BlockPos::new(1, y, 0), BlockState(blocks::STONE));
            level.set(BlockPos::new(0, y, -1), BlockState(blocks::STONE));
        }
        level.set(BlockPos::new(0, 64, 1), BlockState(blocks::BARREL));
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(is_villager_stuck(&adult_me, &adult_mob, &world));
        }

        // 把工作站换成橡木门：村民会开门，不算被困。
        level.set(BlockPos::new(0, 64, 1), BlockState(blocks::OAK_DOOR));
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(!is_villager_stuck(&adult_me, &adult_mob, &world));
        }

        // 把前面留 1 格高矮缝（y=64 空气，y=65 石头）：成年被困，幼年不困。
        level.set(BlockPos::new(0, 64, 1), BlockState(blocks::AIR));
        level.set(BlockPos::new(0, 65, 1), BlockState(blocks::STONE));
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(is_villager_stuck(&adult_me, &adult_mob, &world));
            assert!(!is_villager_stuck(&adult_me, &baby_mob, &world));
        }

        // 四面 4 格深坑的 1×1 孤柱：判被困。
        level.set(BlockPos::new(0, 65, 1), BlockState(blocks::AIR));
        let pillar_me = Entity::by_mob_type(MobType::Villager, Vec3::new(6.5, 64.0, 6.5));
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            level.set(BlockPos::new(6 + dx, 63, 6 + dz), BlockState(blocks::AIR));
        }
        {
            let world = World::new(&mut level, &mut ticks);
            assert!(is_villager_stuck(&pillar_me, &adult_mob, &world));
        }
    }

    /// 被困村民降频：`wait_trade_lock` 守门、按 `interval` 跳刻走 `Brain::tick_by(gap)`，
    /// 受伤 / 遇敌 / 恐慌 / 交易 / 钟声时立刻回到每刻运行。
    #[test]
    fn lobotomize_throttles_stuck_villager_and_wakes_immediately_on_danger() {
        use crate::BlockState;
        use mc_bamboo_data::blocks;

        let mut level = TestLevel::new();
        for x in -4..=4 {
            for z in -4..=4 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        for y in 64..66 {
            level.set(BlockPos::new(-1, y, 0), BlockState(blocks::STONE));
            level.set(BlockPos::new(1, y, 0), BlockState(blocks::STONE));
            level.set(BlockPos::new(0, y, -1), BlockState(blocks::STONE));
        }
        level.set(BlockPos::new(0, 64, 1), BlockState(blocks::LECTERN));
        level.rules.villager_lobotomize = true;
        level.rules.villager_lobotomize_interval = 20;
        level.rules.villager_lobotomize_wait_trade_lock = true;

        let mut ticks = BlockTicks::new();
        let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let mut mob = Mob::new(MobType::Villager);

        // xp == 0 且 wait_trade_lock == true：不降频，每刻都跑大脑。
        for t in 1..=5 {
            ticks.set_time(t);
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            assert_eq!(mob.throttle.villager_last_brain, t);
            assert!(!mob.throttle.villager_lobotomized);
        }

        // 交易锁定（xp > 0）后进入被困降频：20 刻内只跑 1–2 次大脑，且带 TTL 的记忆在醒来时按 gap 扣减。
        mob.villager.xp = 1;
        mob.brain.as_mut().unwrap().memories.set_with_ttl(
            GolemDetectedRecently,
            MemoryValue::Bool(true),
            100,
        );
        let mut brain_runs = 0;
        for t in 6..=45 {
            ticks.set_time(t);
            let prev = mob.throttle.villager_last_brain;
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            if mob.throttle.villager_last_brain != prev {
                brain_runs += 1;
            }
        }
        assert!(mob.throttle.villager_lobotomized);
        assert!(
            brain_runs <= 3,
            "expected <= 3 brain ticks across 40 ticks at interval=20, got {brain_runs}"
        );
        // 过期记忆已按跳过刻数推进（不会停留在 97+）。
        let ttl = mob
            .brain
            .as_ref()
            .unwrap()
            .memories
            .time_until_expiry(GolemDetectedRecently);
        assert!(ttl <= 70, "expected TTL to advance by gap, got {ttl}");

        // 被打时立刻回到每刻运行。
        mob.hurt_time = 10;
        for t in 46..=49 {
            ticks.set_time(t);
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            assert_eq!(mob.throttle.villager_last_brain, t);
            assert!(!mob.throttle.villager_lobotomized);
        }
        mob.hurt_time = 0;

        // 身边有敌对生物时立刻回到每刻运行。
        mob.brain
            .as_mut()
            .unwrap()
            .memories
            .set(NearestHostile, MemoryValue::Entity(99));
        ticks.set_time(50);
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
        }
        assert_eq!(mob.throttle.villager_last_brain, 50);
        assert!(!mob.throttle.villager_lobotomized);
    }

    /// 睡觉村民降频：睡着时每 N 刻跑大脑；听到钟声、敌对生物或恐慌时豁免，立刻回每刻。
    #[test]
    fn sleeping_villager_throttles_and_exempts_bell_hostile_panic() {
        let mut level = TestLevel::new();
        level.rules.villager_sleep_brain_interval = 5;
        let mut ticks = BlockTicks::new();
        let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 64.0, 0.5));
        let mut mob = Mob::new(MobType::Villager);
        mob.villager.sleeping = true;
        // 把活动切到 REST，避免 `WakeUp` 立刻叫醒。
        mob.brain
            .as_mut()
            .unwrap()
            .set_active_activity_if_possible(Activity::Rest);

        let mut runs = 0;
        for t in 1..=20 {
            ticks.set_time(t);
            let prev = mob.throttle.villager_last_brain;
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            if mob.throttle.villager_last_brain != prev {
                runs += 1;
            }
        }
        assert!(
            (4..=6).contains(&runs),
            "expected ~4-5 brain runs in 20 ticks at interval=5, got {runs}"
        );

        // 钟声有效期内豁免：每刻都跑。
        mob.brain
            .as_mut()
            .unwrap()
            .memories
            .set(HeardBellTime, MemoryValue::Long(20));
        for t in 21..=25 {
            ticks.set_time(t);
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            custom_server_ai_step(&mut me, &mut mob, &mut ctx, 1);
            assert_eq!(mob.throttle.villager_last_brain, t);
        }
    }

    /// 三档降频里的村民豁免：PANIC / RAID / PRE_RAID / HIDE、正在交易、HEARD_BELL_TIME 300 刻内。
    #[test]
    fn three_tier_throttle_exempts_villager_emergencies_trading_and_bell() {
        use super::super::throttle;

        let mut mob = Mob::new(MobType::Villager);
        assert!(!throttle::exempt(&mob, 1000, true, false, 0));

        // 正在交易。
        mob.villager.set_trading_player(Some(7));
        assert!(throttle::exempt(&mob, 1000, true, false, 0));
        mob.villager.stop_trading();

        // 四种紧急活动。
        for act in [
            Activity::Panic,
            Activity::Raid,
            Activity::PreRaid,
            Activity::Hide,
        ] {
            mob.brain
                .as_mut()
                .unwrap()
                .set_active_activity_if_possible(act);
            assert!(
                throttle::exempt(&mob, 1000, true, false, 0),
                "{act:?} must exempt villager from throttling"
            );
        }
        mob.brain
            .as_mut()
            .unwrap()
            .set_active_activity_if_possible(Activity::Idle);
        assert!(!throttle::exempt(&mob, 1000, true, false, 0));

        // HEARD_BELL_TIME：300 刻内豁免，超过 300 刻不再豁免。
        mob.brain
            .as_mut()
            .unwrap()
            .memories
            .set(HeardBellTime, MemoryValue::Long(1000));
        assert!(throttle::exempt(&mob, 1000, true, false, 0));
        assert!(throttle::exempt(&mob, 1299, true, false, 0));
        assert!(!throttle::exempt(&mob, 1300, true, false, 0));
    }

    const FIRST_DESK: BlockPos = BlockPos::new(2, 64, 2);
    const SECOND_DESK: BlockPos = BlockPos::new(-3, 64, 2);

    /// 让村民当上讲台 `desk` 的图书管理员，经验 `xp`。
    /// Make the villager the librarian of the lectern at `desk` with `xp` experience.
    fn take_lectern(entity: &mut Entity, desk: BlockPos, xp: i32) {
        take_job(entity, "minecraft:librarian", desk, xp);
    }

    /// 让村民以职业 `profession` 记住工作站 `desk`，经验 `xp`。
    /// Make the villager remember `desk` as its job site with `profession` and `xp`.
    fn take_job(entity: &mut Entity, profession: &str, desk: BlockPos, xp: i32) {
        let profession = facts::profession_id(profession).unwrap();
        entity.with_mob(|_, mob| {
            mob.villager.profession = profession;
            mob.villager.xp = xp;
            mob.brain.as_mut().unwrap().memories.set(
                JobSite,
                MemoryValue::GlobalPos(GlobalPos {
                    dimension: "minecraft:overworld".to_owned(),
                    pos: desk,
                }),
            );
        });
    }

    fn villager_at(x: f64, z: f64, job: Option<(BlockPos, i32)>) -> Entity {
        let mut entity = Entity::by_mob_type(MobType::Villager, Vec3::new(x, 64.0, z));
        if let Some((desk, xp)) = job {
            take_lectern(&mut entity, desk, xp);
        }
        entity
    }

    /// 在两块讲台旁边（原点附近）和 x = 60 一带各铺一片石头地面，跑 `ticks` 刻。每刻开头
    /// 先调 `step(刻, 世界)` 摆场景，交回每一刻全部实体的样子、每一刻还记着工作站的实体，
    /// 和靠备忘跳过的扫描次数。`memo` 为假时关掉备忘，每次扫描都逐个重读。
    ///
    /// Run `ticks` ticks on stone floors around the two lecterns near the origin and
    /// around x = 60, calling `step(tick, world)` first on every tick. Returns every
    /// entity on every tick, the entities remembering a job site on every tick, and the
    /// scans skipped through the memo. With `memo` false every scan reads everybody.
    fn run_competitor_scans(
        memo: bool,
        ticks: i64,
        step: &mut dyn FnMut(i64, &mut World),
    ) -> (Vec<String>, Vec<Vec<EntityUid>>, usize) {
        use crate::BlockState;
        use mc_bamboo_data::blocks;

        COMPETITOR_SCAN_MEMO_OFF.set(!memo);
        COMPETITOR_SCAN_SKIPS.set(0);
        let mut level = TestLevel::new();
        for x in -8..=8 {
            for z in -8..=8 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        for x in 56..=64 {
            for z in -4..=4 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        level.set(FIRST_DESK, BlockState(blocks::LECTERN));
        level.set(SECOND_DESK, BlockState(blocks::LECTERN));
        let mut block_ticks = BlockTicks::new();
        let mut frames = Vec::new();
        let mut holders = Vec::new();
        for tick in 0..ticks {
            block_ticks.set_time(tick + 1);
            let mut world = World::new(&mut level, &mut block_ticks);
            step(tick, &mut world);
            world.tick_entities();
            let table = world.level().entities_table();
            frames.push(format!("{:?}", table.iter().collect::<Vec<_>>()));
            holders.push(
                table
                    .iter_public()
                    .filter(|public| matches!(&public.kind, KindPublic::Mob(mob) if mob.holds_job_site()))
                    .map(|public| public.uid)
                    .collect(),
            );
        }
        COMPETITOR_SCAN_MEMO_OFF.set(false);
        COMPETITOR_SCAN_BLIND.set(false);
        (frames, holders, COMPETITOR_SCAN_SKIPS.get())
    }

    /// 每一刻开头改世界的一步。 / A step that changes the world at the start of each tick.
    type Step = Box<dyn FnMut(i64, &mut World)>;

    /// 开着和关着备忘各跑一遍 `scenario`，每一刻全部实体逐字段相同，备忘至少跳过
    /// `min_skips` 次扫描；交回关着备忘那一遍的结果。
    ///
    /// Run `scenario` with and without the memo, check that every entity matches on
    /// every tick and that the memo skipped at least `min_skips` scans, and return the
    /// run without the memo.
    fn memo_matches_reference(
        what: &str,
        ticks: i64,
        min_skips: usize,
        scenario: &dyn Fn() -> Step,
    ) -> (Vec<String>, Vec<Vec<EntityUid>>) {
        let (expected, expected_holders, reference_skips) =
            run_competitor_scans(false, ticks, &mut *scenario());
        let (frames, holders, skips) = run_competitor_scans(true, ticks, &mut *scenario());
        assert_eq!(reference_skips, 0, "{what}");
        assert!(skips >= min_skips, "{what}：备忘只跳过了 {skips} 次扫描");
        for (tick, (frame, expected)) in frames.iter().zip(&expected).enumerate() {
            assert!(frame == expected, "{what}：第 {tick} 刻的实体不同");
        }
        assert_eq!(holders, expected_holders, "{what}");
        (expected, expected_holders)
    }

    /// 工作站竞争扫描的备忘只省掉逐个读取：同一个场景开着和关着备忘各跑一遍，每一刻
    /// 全部实体逐字段相同。场景里有一开始就抢同一个讲台的两名图书管理员、中途被写进
    /// 同一个工作站且经验相同的第三名（这时先扫描的那个输，所以漏掉一次扫描结果就不同）、
    /// 中途死掉的和中途生成的村民，还有一名在名单范围外记着同一个讲台、中途被挪到跟前的
    /// 村民。
    ///
    /// The competitor scan memo only saves the per-entity reads: the same scenario run
    /// with and without it has identical entities on every tick. It has two librarians
    /// claiming one lectern from the start, a third written onto a held job site midway
    /// with equal experience (the first to scan then loses, so one missed scan changes
    /// the outcome), a villager dying midway, one spawned midway, and one remembering
    /// the same lectern from outside the list range that is moved next to it midway.
    #[test]
    fn competitor_scan_memo_matches_reading_everybody_every_tick() {
        for (written_at, moved_at) in [(38, 72), (41, 77), (44, 82), (47, 87)] {
            let scenario = || -> Step {
                let mut late = 0;
                let mut doomed = 0;
                let mut distant = 0;
                Box::new(move |tick, world| {
                    if tick == 0 {
                        world.spawn_entity(villager_at(0.5, 0.5, Some((FIRST_DESK, 10))));
                        world.spawn_entity(villager_at(4.5, 0.5, Some((FIRST_DESK, 5))));
                        world.spawn_entity(villager_at(-1.5, 4.5, Some((SECOND_DESK, 7))));
                        world.spawn_entity(villager_at(-5.5, -2.5, None));
                        late = world.spawn_entity(villager_at(-4.5, 5.5, None));
                        doomed = world.spawn_entity(villager_at(5.5, 5.5, None));
                        distant =
                            world.spawn_entity(villager_at(60.5, 0.5, Some((FIRST_DESK, 20))));
                    }
                    if tick == moved_at {
                        world.with_entity_mut(distant, &mut |entity| {
                            entity.position = Vec3::new(3.5, 64.0, -3.5);
                        });
                    }
                    if tick == written_at {
                        world.with_entity_mut(late, &mut |entity| {
                            take_lectern(entity, SECOND_DESK, 7);
                        });
                    }
                    if tick == 55 {
                        world.with_entity_mut(doomed, &mut |entity| {
                            entity.with_mob(|_, mob| mob.health = 0.0);
                        });
                    }
                    if tick == 60 {
                        world.spawn_entity(villager_at(1.5, -4.5, Some((FIRST_DESK, 10))));
                    }
                })
            };
            let what = format!("第 {written_at} 刻写入工作站");
            let (expected, _) = memo_matches_reference(&what, 110, 60, &scenario);
            // 写进同一个工作站的两名村民里，先扫描的那个丢了工作站。
            // Of the two villagers on one job site, the first to scan lost it.
            assert_ne!(
                expected[written_at as usize - 1],
                expected[written_at as usize]
            );
        }
    }

    /// 实体表的工作站戳不变时，备忘也不能盖过这三种变化：一名记着同一个讲台、经验更高的
    /// 村民走进名单（挪位置不换戳；两边原来各有一头牛，备忘记的是非空名单）；名单里的
    /// 竞争者之前读不到（被取出或不在并行的这一刻名单里），现在读得到了；工作站的方块换成
    /// 另一种兴趣点（一名农民和一名盔甲匠都远远记着讲台的位置，讲台换成堆肥桶以后农民才算
    /// 竞争者）。三种情况下经验低的那名都要在下一次扫描时丢掉工作站。
    ///
    /// With the table's job-site stamp unchanged the memo must still not hide three
    /// changes: a more experienced villager remembering the same lectern walking into
    /// the list (moving keeps the stamp; a cow on each side keeps both remembered lists
    /// non-empty), a competitor on the list that could not be read before (checked out
    /// or missing from the parallel tick list) becoming readable, and the job-site block
    /// turning into another point of interest (a farmer and an armorer both remember the
    /// lectern's position from afar, and the farmer competes only once it is a
    /// composter). Each time the less experienced one loses the job site at its next
    /// scan.
    #[test]
    fn competitor_scan_memo_rescans_a_new_list_and_unread_competitors() {
        use crate::BlockState;
        use mc_bamboo_data::blocks;

        type Scenario = dyn Fn() -> Step;
        for changed_at in [30, 45, 61] {
            let walk_in = move || -> Step {
                let mut senior = 0;
                Box::new(move |tick, world| {
                    if tick == 0 {
                        world.spawn_entity(villager_at(0.5, 0.5, Some((FIRST_DESK, 10))));
                        senior = world.spawn_entity(villager_at(60.5, 0.5, Some((FIRST_DESK, 20))));
                        for x in [-3.5, 62.5] {
                            world.spawn_entity(Entity::by_mob_type(
                                MobType::Cow,
                                Vec3::new(x, 64.0, -2.5),
                            ));
                        }
                    }
                    if tick == changed_at {
                        world.with_entity_mut(senior, &mut |entity| {
                            entity.position = Vec3::new(3.5, 64.0, -3.5);
                        });
                    }
                })
            };
            let unread = move || -> Step {
                Box::new(move |tick, world| {
                    if tick == 0 {
                        world.spawn_entity(villager_at(0.5, 0.5, Some((FIRST_DESK, 10))));
                        world.spawn_entity(villager_at(4.5, 0.5, Some((FIRST_DESK, 20))));
                    }
                    COMPETITOR_SCAN_BLIND.set(tick < changed_at);
                })
            };
            let rebuilt = move || -> Step {
                Box::new(move |tick, world| {
                    if tick == 0 {
                        let mut farmer = villager_at(60.5, 0.5, None);
                        take_job(&mut farmer, "minecraft:farmer", FIRST_DESK, 10);
                        world.spawn_entity(farmer);
                        let mut armorer = villager_at(62.5, 0.5, None);
                        take_job(&mut armorer, "minecraft:armorer", FIRST_DESK, 20);
                        world.spawn_entity(armorer);
                    }
                    if tick == changed_at {
                        world.set_block(
                            FIRST_DESK,
                            BlockState(blocks::COMPOSTER),
                            crate::world::UPDATE_ALL,
                        );
                    }
                })
            };
            let scenarios: [(&str, &Scenario); 3] = [
                ("走进名单", &walk_in),
                ("之前读不到", &unread),
                ("换了兴趣点", &rebuilt),
            ];
            for (what, scenario) in scenarios {
                let what = format!("{what}，第 {changed_at} 刻");
                let (_, holders) = memo_matches_reference(&what, changed_at + 40, 1, scenario);
                // 变化之前两名都记着工作站，之后只剩经验高的那名。
                // Both keep the job site until the change, then only the senior one does.
                let first = holders[0].clone();
                assert_eq!(first.len(), 2, "{what}");
                assert_eq!(holders[changed_at as usize - 1], first, "{what}");
                assert_eq!(holders.last().unwrap(), &first[1..], "{what}");
            }
        }
    }

    /// `CelebrateVillagersSurvivedRaid.getFirework` 构造出的烟花物品组件往返不丢字段。
    #[test]
    fn celebration_firework_carries_burst_component() {
        use mc_bamboo_core::sign::DyeColor;
        use mc_bamboo_data::{items, registries::data_component_type as kinds};
        use mc_bamboo_protocol::components::{ComponentValue, value::FireworkExplosion};

        let orange = DyeColor::Orange.firework_color();
        let stack = build_celebration_firework(orange, 2);
        assert_eq!(stack.item, items::FIREWORK_ROCKET);
        assert_eq!(stack.count, 1);
        let patch = stack.patch();
        assert_eq!(
            patch.get(kinds::FIREWORKS),
            Some(&ComponentValue::Fireworks {
                flight_duration: 2,
                explosions: vec![FireworkExplosion {
                    shape: FIREWORK_SHAPE_BURST,
                    colors: vec![orange],
                    fade_colors: Vec::new(),
                    has_trail: false,
                    has_twinkle: false,
                }],
            })
        );
    }
}
