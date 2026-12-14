//! 传感器：官方 `Sensor` 的扫描节奏（每 `scanRate` 刻一次，起始延迟随机）和 Bamboo
//! 用到的几种具体传感器，以及读别的活体（玩家或生物）的公共查询。
//!
//! Sensors: vanilla `Sensor` scheduling (every `scanRate` ticks after a random start
//! delay), the concrete sensors Bamboo uses, and the shared lookups of other living
//! entities (players or mobs).

use std::sync::Arc;

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{blocks, registries::attribute, villager as villager_data};
use mc_bamboo_protocol::components::value::GlobalPos;

use super::{
    super::{MobPublic as KindPublicMob, MobType, goals, living},
    behavior::Cx,
    memory::{MemoryType, MemoryValue, NearestVisible},
};
use crate::entity::{EntityUid, KindPublic, ctx::Command};

/// Bamboo 建模的传感器种类。
///
/// The sensor types Bamboo models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorKind {
    /// `NearestLivingEntitySensor`。
    NearestLivingEntities,
    /// `HurtBySensor`。
    HurtBy,
    /// `TemptingSensor.forAnimal()`。
    FoodTemptations,
    /// `AdultSensor`。
    NearestAdult,
    /// `SensorType.NEAREST_ADULT_ANY_TYPE`：`AdultSensorAnyType`，不限同种。
    ///
    /// `SensorType.NEAREST_ADULT_ANY_TYPE`: `AdultSensorAnyType`, any species.
    NearestAdultAnyType,
    /// `MobSensor(5, Armadillo::isScaredBy, Armadillo::canStayRolledUp, DANGER_DETECTED_RECENTLY, 80)`。
    ArmadilloScareDetected,
    /// `PlayerSensor`。
    NearestPlayers,
    /// `NearestItemSensor`。
    NearestItems,
    /// `FrogAttackablesSensor`（`NearestVisibleLivingEntitySensor` 子类）。
    ///
    /// `FrogAttackablesSensor` (a `NearestVisibleLivingEntitySensor` subclass).
    FrogAttackables,
    /// `TemptingSensor(FrogAi.getTemptations())`，即 `SensorType.FROG_TEMPTATIONS`。
    ///
    /// `TemptingSensor(FrogAi.getTemptations())`, i.e. `SensorType.FROG_TEMPTATIONS`.
    FrogTemptations,
    /// `IsInWaterSensor`。
    ///
    /// `IsInWaterSensor`.
    IsInWater,
    /// `AxolotlAttackablesSensor`（`NearestVisibleLivingEntitySensor` 子类）。
    ///
    /// `AxolotlAttackablesSensor` (a `NearestVisibleLivingEntitySensor` subclass).
    AxolotlAttackables,
    /// `NearestBedSensor`（仅幼年村民扫描 48 格内最近的床 POI）。
    ///
    /// `NearestBedSensor` (scans for the nearest bed POI within 48 blocks for baby villagers).
    NearestBed,
    /// `VillagerHostilesSensor`（`NearestVisibleLivingEntitySensor` 子类，按 11 种敌对距离表筛选）。
    ///
    /// `VillagerHostilesSensor` (`NearestVisibleLivingEntitySensor` subclass using the 11-entry distance table).
    VillagerHostiles,
    /// `VillagerBabiesSensor`（从 `NEAREST_VISIBLE_LIVING_ENTITIES` 筛选可见幼年村民）。
    ///
    /// `VillagerBabiesSensor` (collects visible baby villagers from `NEAREST_VISIBLE_LIVING_ENTITIES`).
    VillagerBabies,
    /// `SecondaryPoiSensor`（40 刻扫描，农民在 9×5×9 范围找耕地）。
    ///
    /// `SecondaryPoiSensor` (40-tick scan; farmers collect nearby farmland in a 9×5×9 box).
    SecondaryPois,
    /// `SensorType.NAUTILUS_TEMPTATIONS`：`TemptingSensor(NautilusAi.getTemptations())`。
    ///
    /// `SensorType.NAUTILUS_TEMPTATIONS`: `TemptingSensor(NautilusAi.getTemptations())`.
    NautilusTemptations,
    /// `GolemSensor`（200 刻扫描，附近有铁傀儡时写 `GOLEM_DETECTED_RECENTLY`，TTL 599）。
    ///
    /// `GolemSensor` (200-tick scan; writes `GOLEM_DETECTED_RECENTLY` with TTL 599 if an iron golem is nearby).
    GolemDetected,
    /// `BreezeAttackEntitySensor`：从附近的活体里挑可攻击的玩家 / 铁傀儡。
    BreezeAttackEntities,
    /// `SensorType.WARDEN_ENTITY_SENSOR`：`NearestLivingEntitySensor` 的子类，
    /// 从 `NEAREST_LIVING_ENTITIES` 里按玩家 / 非玩家选 `NEAREST_ATTACKABLE`。
    ///
    /// `SensorType.WARDEN_ENTITY_SENSOR`: a `NearestLivingEntitySensor` subclass that
    /// picks `NEAREST_ATTACKABLE` (player first, then other mobs).
    WardenEntitySensor,
    /// `SensorType.HOGLIN_SPECIFIC_SENSOR`：最近的驱避物、看得见的成年猪灵 / 疣猪兽。
    ///
    /// `SensorType.HOGLIN_SPECIFIC_SENSOR`: the nearest repellent and the visible adult
    /// piglins / hoglins.
    HoglinSpecific,
    /// `PiglinSpecificSensor`：宿敌、僵尸化、疣猪兽、没穿金甲的玩家、拿着喜欢的东西的玩家、
    /// 成年猪灵、驱赶方块。
    ///
    /// `PiglinSpecificSensor`: nemesis, zombified, hoglins, players without gold, players
    /// holding loved items, adult piglins and repellent blocks.
    PiglinSpecific,
    /// `PiglinBruteSpecificSensor`：宿敌和附近的成年猪灵。
    ///
    /// `PiglinBruteSpecificSensor`: the nemesis and nearby adult piglins.
    PiglinBruteSpecific,
}

impl SensorKind {
    /// `Sensor.scanRate`。
    ///
    /// `Sensor.scanRate`.
    pub const fn scan_rate(self) -> i32 {
        match self {
            Self::ArmadilloScareDetected => 5,
            Self::SecondaryPois => 40,
            Self::GolemDetected => 200,
            _ => 20,
        }
    }

    /// `Sensor.requires()`：构造大脑时要登记的记忆。
    ///
    /// `Sensor.requires()`: the memories registered when the brain is built.
    pub fn requires(self) -> &'static [MemoryType] {
        match self {
            Self::NearestLivingEntities => &[
                MemoryType::NearestLivingEntities,
                MemoryType::NearestVisibleLivingEntities,
            ],
            Self::HurtBy => &[MemoryType::HurtBy, MemoryType::HurtByEntity],
            Self::FoodTemptations => &[MemoryType::TemptingPlayer],
            Self::NearestAdult | Self::NearestAdultAnyType => &[
                MemoryType::NearestVisibleAdult,
                MemoryType::NearestVisibleLivingEntities,
            ],
            Self::ArmadilloScareDetected => &[MemoryType::NearestLivingEntities],
            Self::NearestPlayers => &[
                MemoryType::NearestPlayers,
                MemoryType::NearestVisiblePlayer,
                MemoryType::NearestVisibleAttackablePlayer,
                MemoryType::NearestVisibleAttackablePlayers,
            ],
            Self::NearestItems => &[MemoryType::NearestVisibleWantedItem],
            // `FrogAttackablesSensor.requires()` = 视线表 + `NEAREST_ATTACKABLE`
            // + `UNREACHABLE_TONGUE_TARGETS`（`Sets.union(super.requires(), ...)`）。
            //
            // `FrogAttackablesSensor.requires()` = the visible-entity table +
            // `NEAREST_ATTACKABLE` + `UNREACHABLE_TONGUE_TARGETS`.
            Self::FrogAttackables => &[
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestAttackable,
                MemoryType::UnreachableTongueTargets,
            ],
            Self::FrogTemptations | Self::NautilusTemptations => &[MemoryType::TemptingPlayer],
            Self::IsInWater => &[MemoryType::IsInWater],
            // `AxolotlAttackablesSensor.requires()` = 视线表 + `NEAREST_ATTACKABLE`
            // + `HAS_HUNTING_COOLDOWN`。
            //
            // `AxolotlAttackablesSensor.requires()` = the visible-entity table +
            // `NEAREST_ATTACKABLE` + `HAS_HUNTING_COOLDOWN`.
            Self::AxolotlAttackables => &[
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestAttackable,
                MemoryType::HuntingCooldown,
            ],
            Self::NearestBed => &[MemoryType::NearestBed],
            Self::VillagerHostiles => &[
                MemoryType::NearestHostile,
                MemoryType::NearestVisibleLivingEntities,
            ],
            Self::VillagerBabies => &[MemoryType::VisibleVillagerBabies],
            Self::SecondaryPois => &[MemoryType::SecondaryJobSite],
            Self::GolemDetected => &[
                MemoryType::NearestLivingEntities,
                MemoryType::GolemDetectedRecently,
            ],
            Self::BreezeAttackEntities => &[MemoryType::NearestAttackable],
            // `WardenEntitySensor.requires()` = 视线表 + `NEAREST_ATTACKABLE`。
            // `WardenEntitySensor.requires()`: the visible-entity table plus
            // `NEAREST_ATTACKABLE`.
            Self::WardenEntitySensor => &[
                MemoryType::NearestLivingEntities,
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestAttackable,
            ],
            // `HoglinSpecificSensor.requires()` 的顺序。
            // The order of `HoglinSpecificSensor.requires()`.
            Self::HoglinSpecific => &[
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestRepellent,
                MemoryType::NearestVisibleAdultPiglin,
                MemoryType::NearestVisibleAdultHoglins,
                MemoryType::VisibleAdultPiglinCount,
                MemoryType::VisibleAdultHoglinCount,
            ],
            // `PiglinSpecificSensor.requires()` 的 12 项（`NEAREST_VISIBLE_ZOMBIFIED` 不在里面）。
            // The 12 entries of `PiglinSpecificSensor.requires()` (not
            // `NEAREST_VISIBLE_ZOMBIFIED`).
            Self::PiglinSpecific => &[
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestLivingEntities,
                MemoryType::NearestVisibleNemesis,
                MemoryType::NearestTargetablePlayerNotWearingGold,
                MemoryType::NearestPlayerHoldingWantedItem,
                MemoryType::NearestVisibleHuntableHoglin,
                MemoryType::NearestVisibleBabyHoglin,
                MemoryType::NearestVisibleAdultPiglins,
                MemoryType::NearbyAdultPiglins,
                MemoryType::VisibleAdultPiglinCount,
                MemoryType::VisibleAdultHoglinCount,
                MemoryType::NearestRepellent,
            ],
            Self::PiglinBruteSpecific => &[
                MemoryType::NearestVisibleLivingEntities,
                MemoryType::NearestVisibleNemesis,
                MemoryType::NearbyAdultPiglins,
            ],
        }
    }

    /// 官方传感器类的简单类名，对拍时和 Java 的 `getSimpleName()` 一致。
    ///
    /// The vanilla sensor class's simple name, matching Java's `getSimpleName()`.
    pub const fn class_name(self) -> &'static str {
        match self {
            Self::NearestLivingEntities => "NearestLivingEntitySensor",
            Self::HurtBy => "HurtBySensor",
            Self::FoodTemptations | Self::FrogTemptations | Self::NautilusTemptations => {
                "TemptingSensor"
            }
            Self::NearestAdult => "AdultSensor",
            Self::NearestAdultAnyType => "AdultSensorAnyType",
            Self::ArmadilloScareDetected => "MobSensor",
            Self::NearestPlayers => "PlayerSensor",
            Self::NearestItems => "NearestItemSensor",
            Self::FrogAttackables => "FrogAttackablesSensor",
            Self::IsInWater => "IsInWaterSensor",
            Self::AxolotlAttackables => "AxolotlAttackablesSensor",
            Self::NearestBed => "NearestBedSensor",
            Self::VillagerHostiles => "VillagerHostilesSensor",
            Self::VillagerBabies => "VillagerBabiesSensor",
            Self::SecondaryPois => "SecondaryPoiSensor",
            Self::GolemDetected => "GolemSensor",
            Self::BreezeAttackEntities => "BreezeAttackEntitySensor",
            Self::WardenEntitySensor => "WardenEntitySensor",
            Self::HoglinSpecific => "HoglinSpecificSensor",
            Self::PiglinSpecific => "PiglinSpecificSensor",
            Self::PiglinBruteSpecific => "PiglinBruteSpecificSensor",
        }
    }
}

/// 一个传感器：种类和下次扫描的倒计时。
///
/// One sensor: its type and the countdown to its next scan.
#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    pub kind: SensorKind,
    pub time_to_tick: i64,
}

impl Sensor {
    pub fn new(kind: SensorKind) -> Self {
        Self {
            kind,
            time_to_tick: 0,
        }
    }

    /// `Sensor.tick`：倒计时按 `gap` 推进（降频跳刻时传入经过刻数，精确档为 1），
    /// 到 0 或以下就重置成 `scanRate` 并扫描一次。
    ///
    /// `Sensor.tick`: advance the countdown by `gap` (1 in precise mode, elapsed ticks
    /// when throttled); when it reaches 0 or below, reset to `scanRate` and scan once.
    pub(super) fn tick_by(&mut self, cx: &mut Cx, gap: i64) {
        self.time_to_tick -= gap.max(1);
        if self.time_to_tick > 0 {
            return;
        }
        self.time_to_tick = i64::from(self.kind.scan_rate());
        crate::entity::mob::timing::record_sensor_scan!();
        match self.kind {
            SensorKind::NearestLivingEntities => sense_nearest_living(cx),
            SensorKind::HurtBy => sense_hurt_by(cx),
            SensorKind::FoodTemptations => sense_temptations(cx),
            SensorKind::NearestAdult => sense_nearest_adult(cx),
            // `AdultSensorAnyType` 不限种类，但仍要求成年且看得见。
            // `AdultSensorAnyType` accepts any visible adult.
            SensorKind::NearestAdultAnyType => sense_nearest_adult_any_type(cx),
            SensorKind::ArmadilloScareDetected => {
                super::super::armadillo::sense_scare(cx);
            }
            SensorKind::NearestPlayers => sense_players(cx),
            SensorKind::NearestItems => sense_items(cx),
            SensorKind::FrogAttackables => super::super::frog::sense_attackables(cx),
            // `FROG_TEMPTATIONS` 和 `TemptingSensor.forAnimal()` 同形：青蛙的
            // `isFood` 就是 `#frog_food`，`goals::nearest_tempting_player` 走同一张表。
            //
            // `FROG_TEMPTATIONS` has the same shape as `TemptingSensor.forAnimal()`:
            // the frog's `isFood` is `#frog_food`, the same table this lookup uses.
            SensorKind::FrogTemptations => sense_temptations(cx),
            // `NAUTILUS_TEMPTATIONS` 用 `#nautilus_food`，走同一条搜索。
            // `NAUTILUS_TEMPTATIONS` uses `#nautilus_food` through the same lookup.
            SensorKind::NautilusTemptations => sense_temptations(cx),
            SensorKind::IsInWater => super::super::frog::sense_is_in_water(cx),
            SensorKind::AxolotlAttackables => super::super::axolotl::sense_attackables(cx),
            SensorKind::NearestBed => sense_nearest_bed(cx),
            SensorKind::VillagerHostiles => sense_villager_hostiles(cx),
            SensorKind::VillagerBabies => sense_villager_babies(cx),
            SensorKind::SecondaryPois => sense_secondary_pois(cx),
            SensorKind::GolemDetected => sense_golem_detected(cx),
            SensorKind::BreezeAttackEntities => {
                super::super::breeze::sense_attackables(cx);
            }
            SensorKind::WardenEntitySensor => super::super::warden_ai::warden_entity_sensor(cx),
            SensorKind::HoglinSpecific => super::super::hoglin_ai::sense_specific(cx),
            SensorKind::PiglinSpecific => super::super::piglin_ai::sense_piglin_specific(cx),
            SensorKind::PiglinBruteSpecific => super::super::piglin_ai::sense_brute_specific(cx),
        }
    }
}

/// 读到的一个活体（玩家或生物）在这一刻的样子。
///
/// One living entity (player or mob) as seen right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LivingView {
    pub uid: EntityUid,
    pub player: bool,
    pub mob_type: Option<MobType>,
    pub position: Vec3,
    pub eye_height: f32,
    /// `yHeadRot`：旋风人 `randomPointBehindTarget` 读目标朝向算落点。
    ///
    /// `yHeadRot`, read by the breeze's `randomPointBehindTarget` to place the jump.
    pub y_head_rot: f32,
    pub bounding_box: Aabb,
    /// `isAlive()`：没被移除且血量大于 0。
    ///
    /// `isAlive()`: not removed and health above 0.
    pub alive: bool,
    /// 目标上次流体更新时的水接触，包含只浸到碰撞箱边缘的情形。
    /// Water contact at the last fluid update, including partial immersion.
    pub in_water: bool,
    /// `LivingEntity.isInvulnerable()`：NBT 的 `Invulnerable` 标志。
    ///
    /// `LivingEntity.isInvulnerable()`: the NBT `Invulnerable` flag.
    pub invulnerable: bool,
    pub spectator: bool,
    /// 创造模式的玩家（`canBeSeenAsEnemy` 为假）。
    ///
    /// A creative player, for whom `canBeSeenAsEnemy` is false.
    pub creative: bool,
    pub sprinting: bool,
    /// 玩家是否正在骑乘。 / Whether the player is a passenger.
    pub riding_player: bool,
    pub baby: bool,
    pub in_love: bool,
    /// 骆驼配对还要求满血且双方均未乘骑或载人。
    /// Mating camels also need full health and cannot be riding or carrying riders.
    pub can_parent_equine: bool,
    pub panicking: bool,
    /// 生物对当前观察者的可见度，玩家这里先记潜行和隐身。
    ///
    /// Visibility to the observer for mobs. For players this holds sneaking and invisibility.
    pub visibility: f64,
    /// 村民的 `Villager.canBreed()`；别的实体恒假。
    ///
    /// A villager's `Villager.canBreed()`; false for anything else.
    pub villager_breedable: bool,
}

impl LivingView {
    pub(crate) fn visibility_percent(
        &self,
        blocks: &dyn crate::entity::ctx::BlockView,
        observer: i32,
    ) -> f64 {
        if self.player {
            super::super::equipment::player_visibility(blocks, self.uid, self.visibility, observer)
        } else {
            self.visibility
        }
    }

    fn eye_position(&self) -> Vec3 {
        self.position
            .add(Vec3::new(0.0, f64::from(self.eye_height), 0.0))
    }
}

/// 按 uid 读一个活体。先借用实体表：命中就一定是生物，省掉为了「是不是玩家」而
/// 遍历全部玩家；没命中才去玩家名单里找。自己读不到（tick 期间被取出来了）。
///
/// Reads a living entity by uid. It borrows the entity table first — a hit is
/// definitely a mob, so it avoids scanning every player just to decide whether the
/// entity is a player; only a miss falls back to the player list. The mob itself is
/// not visible (it is taken out while ticking).
pub fn living(cx: &Cx, uid: EntityUid) -> Option<LivingView> {
    living_in(&*cx.ctx, uid, Some(cx.mob.mob_type.entity_type()))
}

/// [`living`] 的不借大脑版本：受伤路径里大脑不在 tick 中，直接拿上下文读。
///
/// [`living`] without the brain context, for the hurt path where no brain tick is running.
pub fn living_in(
    ctx: &dyn crate::entity::ctx::EntityCtx,
    uid: EntityUid,
    observer: Option<i32>,
) -> Option<LivingView> {
    let mut mob = None;
    ctx.with_other(uid, &mut |public| {
        if let KindPublic::Mob(m) = &public.kind {
            mob = Some(mob_view(
                public.uid,
                public.position,
                public.yaw,
                public.removed,
                public.vehicle.is_some(),
                m,
                observer,
            ));
        }
    });
    if mob.is_some() {
        return mob;
    }
    let mut found = None;
    ctx.blocks().for_each_player(&mut |player| {
        if player.uid == uid {
            found = Some(player_view(player));
        }
    });
    found
}

pub(crate) fn player_view(player: &crate::entity::ctx::PlayerView) -> LivingView {
    // `Player` 的碰撞箱：站着 0.6×1.8，潜行 0.6×1.5。尺寸是 float，
    // `EntityDimensions.makeBoundingBox` 先在 float 上取半宽再加到 double 坐标上。
    // The player box: 0.6 by 1.8 standing, 0.6 by 1.5 crouching. The sizes are floats;
    // `EntityDimensions.makeBoundingBox` halves the width in float before widening.
    let half = f64::from(0.6_f32 / 2.0);
    let height = f64::from(if player.sneaking { 1.5_f32 } else { 1.8_f32 });
    LivingView {
        uid: player.uid,
        player: true,
        mob_type: None,
        position: player.position,
        eye_height: player.eye_height,
        y_head_rot: player.yaw,
        bounding_box: Aabb::new(
            player.position.x - half,
            player.position.y,
            player.position.z - half,
            player.position.x + half,
            player.position.y + height,
            player.position.z + half,
        ),
        alive: player.alive,
        in_water: player.combat.in_water,
        spectator: player.spectator,
        invulnerable: false,
        creative: player.creative,
        sprinting: player.sprinting,
        riding_player: player.combat.vehicle.is_some(),
        baby: false,
        in_love: false,
        can_parent_equine: false,
        panicking: false,
        visibility: player.base_visibility_percent(),
        villager_breedable: false,
    }
}

fn mob_view(
    uid: EntityUid,
    position: Vec3,
    yaw: f32,
    removed: bool,
    passenger: bool,
    mob: &KindPublicMob,
    observer: Option<i32>,
) -> LivingView {
    let (width, height) = mob.dimensions();
    let half = f64::from(width) / 2.0;
    // `getEyeHeight()` 跟着当前尺寸变：骆驼坐下（2.275 → 0.845）、潜影贝张开
    // （0.5 × (1 + 张开量)）、史莱姆大小、山羊长跳姿势等。看它的生物的
    // `LookControl` 读的是这个实时眼高，不能用按种类算出来的静态值。
    // `getEyeHeight()` follows the current dimensions: a sitting camel
    // (2.275 → 0.845), an open shulker (0.5 × (1 + peek)), slime sizes, a
    // long-jumping goat. A watching mob's `LookControl` reads that live eye
    // height, not a static per-species value.
    let eye_height = mob.eye_height;
    LivingView {
        uid,
        player: false,
        mob_type: Some(mob.mob_type),
        position,
        eye_height,
        y_head_rot: yaw,
        bounding_box: Aabb::new(
            position.x - half,
            position.y,
            position.z - half,
            position.x + half,
            position.y + f64::from(height),
            position.z + half,
        ),
        alive: !removed && mob.is_alive(),
        in_water: mob.in_water,
        spectator: false,
        invulnerable: mob.invulnerable,
        creative: false,
        sprinting: false,
        riding_player: false,
        baby: mob.baby,
        in_love: mob.in_love > 0,
        can_parent_equine: mob.can_parent_equine && !passenger,
        panicking: mob.panicking,
        visibility: mob.visibility_percent(observer),
        villager_breedable: mob.villager.as_deref().is_some_and(|v| v.breedable),
    }
}

/// `Sensor.isEntityTargetable` 用的 `TARGET_CONDITIONS`（非战斗、看视线、测隐身，
/// 距离是跟随距离）。已经记为攻击目标时跳过可见度修正。官方那个距离是全局静态的、
/// 跟着最后一个扫描的生物变；
/// 这里用自己的跟随距离。
///
/// The `TARGET_CONDITIONS` behind `Sensor.isEntityTargetable` (non-combat, line of
/// sight, visibility modifiers, follow range). The current attack target ignores the modifiers.
/// Vanilla keeps that range in a global static
/// updated by whichever mob scanned last; Bamboo uses the mob's own follow range.
fn is_entity_targetable(cx: &mut Cx, view: &LivingView) -> bool {
    let current_target = cx.memories.entity(MemoryType::AttackTarget) == Some(view.uid);
    is_entity_targetable_in(cx.me, cx.mob, cx.ctx.blocks(), view, current_target)
}

/// [`is_entity_targetable`] 不经过大脑上下文的版本：世界层（比如 `angerNearbyPiglins`）
/// 在大脑 tick 之外问视线缓存时用。
///
/// [`is_entity_targetable`] without a brain context, for world-level callers (such as
/// `angerNearbyPiglins`) querying the visibility cache outside a brain tick.
pub(crate) fn is_entity_targetable_in(
    me: &crate::entity::Entity,
    mob: &mut super::super::Mob,
    blocks: &dyn crate::entity::ctx::BlockView,
    view: &LivingView,
    current_target: bool,
) -> bool {
    if view.uid == me.id || !view.alive || view.spectator {
        return false;
    }
    let range = mob.attributes.value(attribute::FOLLOW_RANGE);
    if range > 0.0 {
        let visibility = if current_target {
            1.0
        } else {
            view.visibility_percent(blocks, mob.mob_type.entity_type())
        };
        let limit = mth::java_max(range * visibility, 2.0);
        if me.position.distance_to_sqr(view.position) > limit * limit {
            return false;
        }
    }
    living::has_line_of_sight(me, mob, blocks, view.uid, view.eye_position())
}

/// `NearestVisibleLivingEntities` 的视线缓存：第一次问到某个实体时才测。
///
/// The `NearestVisibleLivingEntities` visibility cache: tested on first query.
fn visible_at(cx: &mut Cx, index: usize, view: &LivingView) -> bool {
    if let Some(MemoryValue::Visible(visible)) =
        cx.memories.get(MemoryType::NearestVisibleLivingEntities)
        && let Some(Some(cached)) = visible.visible.get(index)
    {
        return *cached;
    }
    let result = is_entity_targetable(cx, view);
    if let Some(MemoryValue::Visible(visible)) = cx
        .memories
        .get_mut(MemoryType::NearestVisibleLivingEntities)
        && let Some(slot) = visible.visible.get_mut(index)
    {
        *slot = Some(result);
    }
    result
}

fn visible_list(cx: &Cx) -> Option<Arc<[EntityUid]>> {
    match cx.memories.get(MemoryType::NearestVisibleLivingEntities) {
        Some(MemoryValue::Visible(visible)) => Some(Arc::clone(&visible.entities)),
        _ => None,
    }
}

/// `NearestVisibleLivingEntities.contains(entity)`。
///
/// `NearestVisibleLivingEntities.contains(entity)`.
pub fn visible_contains(cx: &mut Cx, uid: EntityUid) -> bool {
    let Some(list) = visible_list(cx) else {
        return false;
    };
    let Some(index) = list.iter().position(|&other| other == uid) else {
        return false;
    };
    let Some(view) = living(cx, uid) else {
        return false;
    };
    visible_at(cx, index, &view)
}

/// `NearestVisibleLivingEntities.findClosest(filter)`：先过滤再测视线，按距离顺序。
///
/// `NearestVisibleLivingEntities.findClosest(filter)`: filter first, then the
/// visibility test, in distance order.
pub fn find_closest_visible(
    cx: &mut Cx,
    filter: &mut dyn FnMut(&LivingView) -> bool,
) -> Option<EntityUid> {
    let list = visible_list(cx)?;
    for (index, uid) in list.iter().copied().enumerate() {
        let Some(view) = living(cx, uid) else {
            continue;
        };
        if filter(&view) && visible_at(cx, index, &view) {
            return Some(uid);
        }
    }
    None
}

/// 只用传感器保存的种类排除不匹配的目标。转化会分配新 UID，位置、年龄、乘客等仍查当前值。
/// Only reject kinds from the sensor snapshot. Conversions get new uids. Check live position, age and riders.
pub(in crate::entity::mob) fn closest_visible_of_kind(
    cx: &mut Cx,
    accepts: impl Fn(Option<MobType>) -> bool,
    filter: impl Fn(&LivingView, &crate::entity::Entity) -> bool,
) -> Option<EntityUid> {
    let mut next = 0;
    loop {
        let MemoryValue::Visible(visible) =
            cx.memories.get(MemoryType::NearestVisibleLivingEntities)?
        else {
            return None;
        };
        let (index, view) =
            visible
                .entities
                .iter()
                .enumerate()
                .skip(next)
                .find_map(|(i, &uid)| {
                    if visible.mob_types.get(i).is_some_and(|&kind| !accepts(kind)) {
                        return None;
                    }
                    let view = living(cx, uid)?;
                    (accepts(view.mob_type) && filter(&view, cx.me)).then_some((i, view))
                })?;
        if visible_at(cx, index, &view) {
            return Some(view.uid);
        }
        next = index + 1;
    }
}

/// `NearestVisibleLivingEntities.findAll(filter)`：按距离顺序，先过滤再测视线，返回全部
/// 通过的活体。
///
/// `NearestVisibleLivingEntities.findAll(filter)`: in distance order, filter first and then
/// test visibility; returns every entity that passes.
pub fn find_all_visible(
    cx: &mut Cx,
    filter: &mut dyn FnMut(&LivingView) -> bool,
) -> Vec<LivingView> {
    let Some(list) = visible_list(cx) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (index, uid) in list.iter().copied().enumerate() {
        let Some(view) = living(cx, uid) else {
            continue;
        };
        if filter(&view) && visible_at(cx, index, &view) {
            out.push(view);
        }
    }
    out
}

/// [`find_all_visible`] 的不借大脑版本：死亡路径（`Villager.tellWitnessesThatIWasMurdered`）
/// 里大脑没在 tick，直接用生物自己的记忆和视线缓存。
///
/// [`find_all_visible`] outside a brain tick: the death path
/// (`Villager.tellWitnessesThatIWasMurdered`) reads the mob's own memories and visibility
/// cache directly.
pub(crate) fn find_all_visible_in(
    me: &crate::entity::Entity,
    mob: &mut super::super::Mob,
    ctx: &dyn crate::entity::ctx::EntityCtx,
    filter: &mut dyn FnMut(&LivingView) -> bool,
) -> Vec<LivingView> {
    let Some(mut brain) = mob.brain.take() else {
        return Vec::new();
    };
    let list = match brain.memories.get(MemoryType::NearestVisibleLivingEntities) {
        Some(MemoryValue::Visible(visible)) => Some(Arc::clone(&visible.entities)),
        _ => None,
    };
    let mut out = Vec::new();
    if let Some(list) = list {
        for (index, uid) in list.iter().copied().enumerate() {
            let Some(view) = living_in(ctx, uid, Some(mob.mob_type.entity_type())) else {
                continue;
            };
            if !filter(&view) {
                continue;
            }
            let cached = match brain.memories.get(MemoryType::NearestVisibleLivingEntities) {
                Some(MemoryValue::Visible(visible)) => {
                    visible.visible.get(index).copied().flatten()
                }
                _ => None,
            };
            let visible = match cached {
                Some(cached) => cached,
                None => {
                    let current_target =
                        brain.memories.entity(MemoryType::AttackTarget) == Some(uid);
                    let result =
                        is_entity_targetable_in(me, mob, ctx.blocks(), &view, current_target);
                    if let Some(MemoryValue::Visible(visible)) = brain
                        .memories
                        .get_mut(MemoryType::NearestVisibleLivingEntities)
                        && let Some(slot) = visible.visible.get_mut(index)
                    {
                        *slot = Some(result);
                    }
                    result
                }
            };
            if visible {
                out.push(view);
            }
        }
    }
    mob.brain = Some(brain);
    out
}

/// 改另一只生物的记忆（`AnimalMakeLove` 给伴侣设目标）：精确模式当场落地。
///
/// Writes another mob's memory (`AnimalMakeLove` setting the partner's targets);
/// applied at once in precise mode.
pub fn set_partner_memory(
    cx: &mut Cx,
    target: EntityUid,
    memory: MemoryType,
    value: Option<MemoryValue>,
) {
    cx.ctx.emit(
        Command::SetBrainMemory {
            target,
            memory,
            value,
        },
        cx.me,
    );
}

/// `NearestLivingEntitySensor.doTick`：跟随距离方盒里活着的活体，按距离排好。
/// 玩家排在生物前面（只影响等距时的先后）。
///
/// `NearestLivingEntitySensor.doTick`: living entities in the follow-range box, by
/// distance. Players come before mobs (only matters for equal distances).
pub(crate) fn sense_nearest_living(cx: &mut Cx) {
    let range = cx.mob.attributes.value(attribute::FOLLOW_RANGE);
    let area = cx.me.bounding_box().inflate(range, range, range);
    let me = cx.me.id;
    // 每项连实体种类一起记下来：玩家为 None，生物为其 mob_type，供按类型预筛。
    // Each entry also carries its mob type (None for players) for type prefiltering.
    let mut found: Vec<(f64, EntityUid, Option<MobType>)> = Vec::new();
    let position = cx.me.position;
    cx.ctx.blocks().for_each_player(&mut |player| {
        let view = player_view(player);
        if view.alive && view.bounding_box.intersects(area) {
            found.push((position.distance_to_sqr(view.position), view.uid, None));
        }
    });
    cx.ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(mob) = &other.kind else {
            return;
        };
        if other.uid != me && !other.removed && mob.is_alive() {
            found.push((
                position.distance_to_sqr(other.position),
                other.uid,
                Some(mob.mob_type),
            ));
        }
    });
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ids = Vec::with_capacity(found.len());
    let mut mob_types = Vec::with_capacity(found.len());
    for (_, uid, mob_type) in found {
        ids.push(uid);
        mob_types.push(mob_type);
    }
    // 两条记忆共用同一份实体表：一次分配，不再整表克隆一遍。
    // Both memories share one uid list: one allocation, no second full clone.
    let list: Arc<[EntityUid]> = ids.into();
    cx.memories.set(
        MemoryType::NearestLivingEntities,
        MemoryValue::Entities(Arc::clone(&list)),
    );
    cx.memories.set(
        MemoryType::NearestVisibleLivingEntities,
        MemoryValue::Visible(NearestVisible::new(list, mob_types)),
    );
}

/// `HurtBySensor.doTick`。
///
/// `HurtBySensor.doTick`.
fn sense_hurt_by(cx: &mut Cx) {
    match living::last_damage_source(cx.mob, cx.time) {
        Some(source) => {
            cx.memories
                .set(MemoryType::HurtBy, MemoryValue::Damage(source.remembered()));
            if let Some(attacker) = source.attacker
                && living(cx, attacker).is_some()
            {
                cx.memories
                    .set(MemoryType::HurtByEntity, MemoryValue::Entity(attacker));
            }
        }
        None => cx.memories.erase(MemoryType::HurtBy),
    }
    if let Some(attacker) = cx.memories.entity(MemoryType::HurtByEntity)
        && !living(cx, attacker).is_some_and(|view| view.alive)
    {
        cx.memories.erase(MemoryType::HurtByEntity);
    }
}

/// `TemptingSensor.doTick`：拿着食物的最近玩家（不看视线）。
///
/// `TemptingSensor.doTick`: the nearest player holding food (no line of sight).
fn sense_temptations(cx: &mut Cx) {
    match goals::nearest_tempting_player(cx.me, cx.mob, cx.ctx, false) {
        Some(player) => cx
            .memories
            .set(MemoryType::TemptingPlayer, MemoryValue::Entity(player)),
        None => cx.memories.erase(MemoryType::TemptingPlayer),
    }
}

/// `AdultSensor.doTick`：看得见的最近同种成年个体。
///
/// `AdultSensor.doTick`: the nearest visible adult of the same type.
fn sense_nearest_adult(cx: &mut Cx) {
    if !cx.memories.has(MemoryType::NearestVisibleLivingEntities) {
        return;
    }
    let kind = cx.mob.mob_type;
    let adult = find_closest_visible(cx, &mut |view| view.mob_type == Some(kind) && !view.baby);
    cx.memories.set_or_erase(
        MemoryType::NearestVisibleAdult,
        adult.map(MemoryValue::Entity),
    );
}

/// `AdultSensorAnyType.doTick`：看得见的最近成年 `#followable_friendly_mobs`。
/// 它不限种类，但玩家不在这个标签里。
///
/// `AdultSensorAnyType.doTick`: the nearest visible adult in
/// `#followable_friendly_mobs`, regardless of species; players are not in that tag.
fn sense_nearest_adult_any_type(cx: &mut Cx) {
    if !cx.memories.has(MemoryType::NearestVisibleLivingEntities) {
        return;
    }
    let adult = find_closest_visible(cx, &mut |view| {
        !view.baby
            && view
                .mob_type
                .is_some_and(|kind| kind.in_entity_tag("minecraft:followable_friendly_mobs"))
    });
    cx.memories.set_or_erase(
        MemoryType::NearestVisibleAdult,
        adult.map(MemoryValue::Entity),
    );
}

/// `PlayerSensor.doTick`：跟随距离内的非旁观玩家按距离排好，再依次筛出看得见的和
/// 能当敌人的。
///
/// `PlayerSensor.doTick`: non-spectator players within the follow range by distance, then
/// the visible ones and the attackable ones.
fn sense_players(cx: &mut Cx) {
    let range = cx.mob.attributes.value(attribute::FOLLOW_RANGE);
    let position = cx.me.position;
    let ally = if cx.mob.mob_type == MobType::Allay {
        cx.memories.uuid(MemoryType::LikedPlayer)
    } else if cx.mob.tame.is_tame() {
        cx.mob.tame.owner
    } else {
        None
    };
    let mut ally_uid = None;
    let mut players: Vec<LivingView> = Vec::new();
    cx.ctx.blocks().for_each_player(&mut |player| {
        if ally.is_some() && ally == player.uuid {
            ally_uid = Some(player.uid);
        }
        let view = player_view(player);
        if !view.spectator && position.distance_to_sqr(view.position) < range * range {
            players.push(view);
        }
    });
    players.sort_by(|a, b| {
        position
            .distance_to_sqr(a.position)
            .total_cmp(&position.distance_to_sqr(b.position))
    });
    let ids =
        |list: &[LivingView]| -> Arc<[EntityUid]> { list.iter().map(|view| view.uid).collect() };
    cx.memories.set(
        MemoryType::NearestPlayers,
        MemoryValue::Entities(ids(&players)),
    );
    players.retain(|view| is_entity_targetable(cx, view));
    cx.memories.set_or_erase(
        MemoryType::NearestVisiblePlayer,
        players.first().map(|view| MemoryValue::Entity(view.uid)),
    );
    // `isEntityAttackable`：`forCombat` 多一条 `canAttack`——和平难度不打玩家，创造玩家
    // 不算敌人——还有一条 `!isAlliedTo`。悦灵把喜欢的玩家当盟友
    // （`Allay.considersEntityAsAlly` → `isLikedPlayer`），所以也要排除。
    // `isEntityAttackable`: `forCombat` adds `canAttack` — no players on peaceful,
    // creative players are not enemies — and `!isAlliedTo`. The allay treats its
    // liked player as an ally (`Allay.considersEntityAsAlly` → `isLikedPlayer`), so
    // that player is excluded too.
    let peaceful = cx.ctx.blocks().difficulty() == 0;
    players.retain(|view| !peaceful && !view.creative && Some(view.uid) != ally_uid);
    cx.memories.set(
        MemoryType::NearestVisibleAttackablePlayers,
        MemoryValue::Entities(ids(&players)),
    );
    cx.memories.set_or_erase(
        MemoryType::NearestVisibleAttackablePlayer,
        players.first().map(|view| MemoryValue::Entity(view.uid)),
    );
}

/// `EntityTypes.ITEM` 的眼高。
///
/// The eye height of `EntityTypes.ITEM`.
const ITEM_EYE_HEIGHT: f32 = 0.2125;

/// `NearestItemSensor.doTick`：32×16×32 里的掉落物按距离排好，取第一个想捡
/// （`Mob.wantsToPickUp` 缺省恒真）、32 格内、看得见的（官方过滤链是
/// `wantsToPickUp`、`closerThan(32)`、`LivingEntity.hasLineOfSight`）。
///
/// `NearestItemSensor.doTick`: dropped items within 32×16×32 by distance; the first that
/// is wanted (`Mob.wantsToPickUp` defaults to true), within 32 blocks and in sight (the
/// vanilla filter chain is `wantsToPickUp`, `closerThan(32)`, `hasLineOfSight`).
fn sense_items(cx: &mut Cx) {
    let area = cx.me.bounding_box().inflate(32.0, 16.0, 32.0);
    let position = cx.me.position;
    let is_villager = cx.mob.mob_type == MobType::Villager;
    let is_allay = cx.mob.mob_type == MobType::Allay;
    let is_piglin = super::super::piglin::is_piglin(cx.mob.mob_type);
    let rules = cx.ctx.blocks().block_game_rules();
    let mut items: Vec<(f64, EntityUid, Vec3)> = Vec::new();
    cx.ctx.for_each_other_in(area, &mut |other| {
        if other.removed {
            return;
        }
        if let KindPublic::Item { stack, .. } = &other.kind {
            if is_villager && !cx.mob.villager.wants_to_pick_up(stack) {
                return;
            }
            // `Allay.wantsToPickUp` 用主手那一份当模板，只捡同种物品。
            if is_allay && !super::super::allay::wants_to_pick_up(cx.mob, stack, &rules) {
                return;
            }
            // `Piglin.wantsToPickUp` / `PiglinBrute.wantsToPickUp`。
            if is_piglin
                && !super::super::piglin_ai::wants_to_pick_up(
                    cx.mob,
                    Some(&*cx.memories),
                    stack,
                    rules.mob_griefing,
                )
            {
                return;
            }
            items.push((
                position.distance_to_sqr(other.position),
                other.uid,
                other.position,
            ));
        }
    });
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let eye = Vec3::new(position.x, living::eye_y(cx.me, cx.mob), position.z);
    let found = items.into_iter().find(|&(distance, _, at)| {
        if distance >= 32.0 * 32.0 {
            return false;
        }
        // `LivingEntity.hasLineOfSight(Entity)`：不走 `Sensing` 的缓存。
        // `LivingEntity.hasLineOfSight(Entity)`, which bypasses the `Sensing` cache.
        let to = Vec3::new(at.x, at.y + f64::from(ITEM_EYE_HEIGHT), at.z);
        to.distance_to_sqr(eye).sqrt() <= 128.0
            && cx
                .ctx
                .blocks()
                .clip_collider(eye, to, cx.me.mob_collision_context(cx.mob))
                .is_none()
    });
    cx.memories.set_or_erase(
        MemoryType::NearestVisibleWantedItem,
        found.map(|(_, uid, pos)| MemoryValue::WantedItem { uid, pos }),
    );
}

/// 官方 `VillagerHostilesSensor.ACCEPTABLE_DISTANCE_FROM_HOSTILES` 完整 11 项表。
///
/// The full 11-entry `VillagerHostilesSensor.ACCEPTABLE_DISTANCE_FROM_HOSTILES` table.
pub const ACCEPTABLE_DISTANCE_FROM_HOSTILES: [(&str, f32); 11] = [
    ("minecraft:drowned", 8.0),
    ("minecraft:evoker", 12.0),
    ("minecraft:husk", 8.0),
    ("minecraft:illusioner", 12.0),
    ("minecraft:pillager", 15.0),
    ("minecraft:ravager", 12.0),
    ("minecraft:vex", 8.0),
    ("minecraft:vindicator", 10.0),
    ("minecraft:zoglin", 10.0),
    ("minecraft:zombie", 8.0),
    ("minecraft:zombie_villager", 8.0),
];

/// 按已建模的 [`MobType`] 查 `ACCEPTABLE_DISTANCE_FROM_HOSTILES`，不在表里返回 `None`。
///
/// Looks up a modelled [`MobType`] in `ACCEPTABLE_DISTANCE_FROM_HOSTILES`, returning
/// `None` if it is not a villager hostile.
pub const fn villager_hostile_distance(mob_type: MobType) -> Option<f32> {
    match mob_type {
        MobType::Drowned | MobType::Husk | MobType::Zombie => Some(8.0),
        MobType::Pillager => Some(15.0),
        MobType::Zoglin => Some(10.0),
        _ => None,
    }
}

/// `NearestBedSensor.doTick`：只对幼年村民生效，先从世界随机源抽 `nextInt(20)` 记刷新时刻，
/// 再在 48 格内用 `batchCache`（5 个一组、40 刻过期）收集 `HOME` POI 并走
/// `AcquirePoi.findPathToPois` 一次多目标 A\* 寻路。
///
/// `NearestBedSensor.doTick`: baby villagers only; draws `level.random.nextInt(20)` for
/// the batch timeout, collects up to 5 uncached `HOME` POIs within 48 blocks, and runs
/// `AcquirePoi.findPathToPois` (multi-target A\*).
fn sense_nearest_bed(cx: &mut Cx) {
    if !cx.mob.is_baby() {
        return;
    }
    let last_update = cx.time + i64::from(cx.level_next_int(20));
    let cache = cx
        .mob
        .villager
        .nearest_bed_cache
        .get_or_insert_with(|| Box::new(super::super::villager::NearestBedCache::default()));
    cache.tried_count = 0;
    cache.last_update = last_update;

    const OCCUPANCY_ANY: u8 = 2;
    let home_mask = super::super::villager::poi_name_mask("minecraft:home");
    if home_mask == 0 {
        return;
    }
    let origin = cx.me.block_position();
    let all = cx
        .ctx
        .blocks()
        .poi_in_range(origin, 48, home_mask, OCCUPANCY_ANY);
    let mut candidates: Vec<(u8, BlockPos)> = Vec::new();
    for (kind, pos) in all {
        let cache = cx
            .mob
            .villager
            .nearest_bed_cache
            .as_mut()
            .expect("刚初始化");
        if cache.batch_cache.contains_key(&pos) {
            continue;
        }
        cache.tried_count += 1;
        if cache.tried_count >= 5 {
            continue;
        }
        cache.batch_cache.insert(pos, last_update + 40);
        candidates.push((kind, pos));
    }
    let path = super::super::villager_ai::find_path_to_pois(cx, &candidates);
    if let Some(path) = path
        && path.reached
    {
        let target = path.target;
        if cx.ctx.blocks().poi_type_at(target).is_some() {
            cx.memories
                .set(MemoryType::NearestBed, MemoryValue::BlockPos(target));
        }
    } else if let Some(cache) = cx.mob.villager.nearest_bed_cache.as_mut()
        && cache.tried_count < 5
    {
        cache
            .batch_cache
            .retain(|_, &mut expire| expire >= last_update);
    }
}

/// `VillagerHostilesSensor.doTick`（`NearestVisibleLivingEntitySensor` 子类）：
/// 找最近的可见敌对生物，距离判定 `target.distanceToSqr(self) <= (r * r) as f64`。
///
/// `VillagerHostilesSensor.doTick` (`NearestVisibleLivingEntitySensor` subclass):
/// finds the nearest visible hostile within `ACCEPTABLE_DISTANCE_FROM_HOSTILES`.
fn sense_villager_hostiles(cx: &mut Cx) {
    let has_hostile = match cx.memories.get(MemoryType::NearestVisibleLivingEntities) {
        Some(MemoryValue::Visible(visible)) => visible.has_hostile_type,
        _ => {
            cx.memories.erase(MemoryType::NearestHostile);
            return;
        }
    };
    if !has_hostile {
        cx.memories.erase(MemoryType::NearestHostile);
        return;
    }
    let self_pos = cx.me.position;
    let found = find_closest_visible(cx, &mut |view| {
        let Some(limit) = view.mob_type.and_then(villager_hostile_distance) else {
            return false;
        };
        view.position.distance_to_sqr(self_pos) <= f64::from(limit * limit)
    });
    cx.memories
        .set_or_erase(MemoryType::NearestHostile, found.map(MemoryValue::Entity));
}

/// `VillagerBabiesSensor.doTick`：从可见活体列表里收集所有幼年村民，空表则清空记忆。
///
/// `VillagerBabiesSensor.doTick`: collects every visible baby villager from
/// `NEAREST_VISIBLE_LIVING_ENTITIES`; an empty list clears the memory.
fn sense_villager_babies(cx: &mut Cx) {
    let candidates = match cx.memories.get(MemoryType::NearestVisibleLivingEntities) {
        Some(MemoryValue::Visible(visible)) => {
            visible.prefilter(|ty| ty == Some(MobType::Villager))
        }
        _ => Vec::new(),
    };
    let mut babies = Vec::new();
    for (index, uid) in candidates {
        let Some(view) = living(cx, uid) else {
            continue;
        };
        if view.baby && visible_at(cx, index, &view) {
            babies.push(uid);
        }
    }
    cx.memories.set(
        MemoryType::VisibleVillagerBabies,
        MemoryValue::Entities(babies.into()),
    );
}

/// `SecondaryPoiSensor.doTick`（扫描间隔 40 刻）：非农民的 `secondary_poi` 为空，直接清空；
/// 农民按官方 `x∈[-4..4], y∈[-2..2], z∈[-4..4]` 顺序收集 `farmland`。
///
/// `SecondaryPoiSensor.doTick` (40-tick scan): non-farmers have an empty `secondary_poi`
/// set and immediately erase; farmers scan `x∈[-4..4], y∈[-2..2], z∈[-4..4]` for farmland.
fn sense_secondary_pois(cx: &mut Cx) {
    let secondary = villager_data::profession(cx.mob.villager.profession)
        .map_or(&[][..], |entry| entry.secondary_poi);
    if secondary.is_empty() {
        cx.memories.erase(MemoryType::SecondaryJobSite);
        return;
    }
    let origin = cx.me.block_position();
    let blocks_view = cx.ctx.blocks();
    let dimension = blocks_view.dimension().key;
    let only_farmland = secondary == ["minecraft:farmland"];
    let mut found = Vec::new();
    for dx in -4..=4 {
        for dy in -2..=2 {
            for dz in -4..=4 {
                let pos = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                let state = blocks_view.block_state(pos);
                let matches = if only_farmland {
                    state.is(blocks::FARMLAND)
                } else {
                    let block_name = state.block().name;
                    secondary.contains(&block_name)
                };
                if matches {
                    found.push(GlobalPos {
                        dimension: dimension.to_owned(),
                        pos,
                    });
                }
            }
        }
    }
    if found.is_empty() {
        cx.memories.erase(MemoryType::SecondaryJobSite);
    } else {
        cx.memories.set(
            MemoryType::SecondaryJobSite,
            MemoryValue::GlobalPosList(found),
        );
    }
}

/// `GolemSensor.doTick`（扫描间隔 200 刻）：`NEAREST_LIVING_ENTITIES` 里有铁傀儡就记
/// `GOLEM_DETECTED_RECENTLY = true`（TTL 599）；没发现时不主动擦除，等 TTL 自然过期。
///
/// `GolemSensor.doTick` (200-tick scan): if `NEAREST_LIVING_ENTITIES` contains an iron
/// golem, writes `GOLEM_DETECTED_RECENTLY = true` with TTL 599; does not erase otherwise.
fn sense_golem_detected(cx: &mut Cx) {
    if let Some(MemoryValue::Visible(visible)) =
        cx.memories.get(MemoryType::NearestVisibleLivingEntities)
    {
        if visible.has_type(|ty| ty == Some(MobType::IronGolem)) {
            cx.memories.set_with_ttl(
                MemoryType::GolemDetectedRecently,
                MemoryValue::Bool(true),
                599,
            );
        }
        return;
    }
    let Some(list) = cx.memories.entities(MemoryType::NearestLivingEntities) else {
        return;
    };
    let ids: Vec<EntityUid> = list.to_vec();
    let has_golem = ids
        .into_iter()
        .any(|uid| living(cx, uid).is_some_and(|view| view.mob_type == Some(MobType::IronGolem)));
    if has_golem {
        cx.memories.set_with_ttl(
            MemoryType::GolemDetectedRecently,
            MemoryValue::Bool(true),
            599,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_filter_keeps_live_checks_and_original_visibility_indices() {
        use super::super::{ActivityState, Brain};
        use crate::{
            BlockTicks, World,
            entity::{Entity, ctx::PreciseCtx, mob::Mob},
            testing::TestLevel,
        };

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let at = Vec3::new(0.5, 64.0, 0.5);
        let mut me = Entity::by_mob_type(MobType::Villager, at);
        let mut mob = Mob::new(MobType::Villager);
        let cow = world.spawn_entity(Entity::cow(at));
        let hidden = world.spawn_entity(Entity::zombie(at));
        let far = world.spawn_entity(Entity::zombie(Vec3::new(24.0, 64.0, 0.5)));
        let near = world.spawn_entity(Entity::zombie(at));
        let mut visible = NearestVisible::new(
            [cow, hidden, far, near].into(),
            vec![
                Some(MobType::Cow),
                Some(MobType::Zombie),
                Some(MobType::Zombie),
                Some(MobType::Zombie),
            ],
        );
        visible.visible = vec![None, Some(false), Some(true), Some(true)];
        let mut brain = Brain::new(&[SensorKind::NearestLivingEntities], vec![]);
        let kind = MemoryType::NearestVisibleLivingEntities;
        brain
            .memories
            .set(kind, MemoryValue::Visible(visible.clone()));
        let mut ctx = PreciseCtx::new(&mut world, me.id);
        let mut cx = Cx {
            me: &mut me,
            mob: &mut mob,
            ctx: &mut ctx,
            time: 0,
            refresh_requested: false,
            memories: &mut brain.memories,
            activity: ActivityState {
                template: &brain.template,
                active: &mut brain.active,
                start_bucket: &mut brain.start_bucket,
                default_activity: &mut brain.default_activity,
                schedule: &mut brain.schedule,
                last_schedule_update: &mut brain.last_schedule_update,
                switched: false,
            },
        };
        let expected = find_closest_visible(&mut cx, &mut |v| {
            v.mob_type == Some(MobType::Zombie) && v.position.x < 4.0
        });
        assert_eq!(expected, Some(near));
        let actual = closest_visible_of_kind(
            &mut cx,
            |ty| ty == Some(MobType::Zombie),
            |v, _| v.position.x < 4.0,
        );
        assert_eq!(actual, expected);
        assert_eq!(cx.memories.get(kind), Some(&MemoryValue::Visible(visible)));
    }

    /// 5 个村民传感器的扫描间隔、类名、必需记忆和敌对距离表与官方字节码逐条一致。
    #[test]
    fn villager_sensors_metadata_and_hostile_table_match_vanilla() {
        assert_eq!(SensorKind::NearestBed.scan_rate(), 20);
        assert_eq!(SensorKind::NearestBed.class_name(), "NearestBedSensor");
        assert_eq!(SensorKind::NearestBed.requires(), &[MemoryType::NearestBed]);

        assert_eq!(SensorKind::VillagerHostiles.scan_rate(), 20);
        assert_eq!(
            SensorKind::VillagerHostiles.class_name(),
            "VillagerHostilesSensor"
        );
        assert_eq!(
            SensorKind::VillagerHostiles.requires(),
            &[
                MemoryType::NearestHostile,
                MemoryType::NearestVisibleLivingEntities
            ]
        );

        assert_eq!(SensorKind::VillagerBabies.scan_rate(), 20);
        assert_eq!(
            SensorKind::VillagerBabies.class_name(),
            "VillagerBabiesSensor"
        );
        assert_eq!(
            SensorKind::VillagerBabies.requires(),
            &[MemoryType::VisibleVillagerBabies]
        );

        assert_eq!(SensorKind::SecondaryPois.scan_rate(), 40);
        assert_eq!(SensorKind::SecondaryPois.class_name(), "SecondaryPoiSensor");
        assert_eq!(
            SensorKind::SecondaryPois.requires(),
            &[MemoryType::SecondaryJobSite]
        );

        assert_eq!(SensorKind::GolemDetected.scan_rate(), 200);
        assert_eq!(SensorKind::GolemDetected.class_name(), "GolemSensor");
        assert_eq!(
            SensorKind::GolemDetected.requires(),
            &[
                MemoryType::NearestLivingEntities,
                MemoryType::GolemDetectedRecently
            ]
        );

        assert_eq!(ACCEPTABLE_DISTANCE_FROM_HOSTILES.len(), 11);
        assert_eq!(villager_hostile_distance(MobType::Zombie), Some(8.0));
        assert_eq!(villager_hostile_distance(MobType::Husk), Some(8.0));
        assert_eq!(villager_hostile_distance(MobType::Drowned), Some(8.0));
        assert_eq!(villager_hostile_distance(MobType::Pillager), Some(15.0));
        assert_eq!(villager_hostile_distance(MobType::Creeper), None);
        assert_eq!(villager_hostile_distance(MobType::Cow), None);
    }
}
