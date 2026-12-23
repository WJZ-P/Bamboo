//! 目标：官方 `GoalSelector`、`WrappedGoal` 和牛注册的八个目标，外加 `RandomPos` 一族。
//!
//! 调度规则和官方逐条一致：满刻（`(tickCount + id) % 2 == 0` 或前两刻）先停、再按
//! 加入顺序尝试启动，标志位按 MOVE、LOOK、JUMP、TARGET 的顺序锁；非满刻只跑
//! 每刻都要更新的目标。随机数一律取实体自己的随机源，取数的先后和官方相同。
//!
//! Goals: vanilla `GoalSelector`, `WrappedGoal`, the eight cow goals and the `RandomPos`
//! family, with identical scheduling and random draw order.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{blocks, registries::particle_type, tags::fluid_tags};

use super::{Mob, leash, living, navigation::Navigation, path::static_path_type};
use crate::{
    entity::{
        Entity, EntityPublic, EntityUid, KindPublic,
        ctx::{BlockView, Command, EntityCtx, PlayerView},
    },
    shape::{self, CollisionContext},
    state::SupportType,
};

/// `Goal.Flag`，按枚举顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Move = 0,
    Look = 1,
    Jump = 2,
    Target = 3,
}

/// 玩家按骑乘条件判定，生物骑手才检查 NoAI 和骑手标签。
/// Players use the riding conditions. Only mob riders check NoAI and the rider tag.
pub(super) fn has_controlling_passenger(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    let Some(&first) = me.passengers.first() else {
        return false;
    };
    if first < crate::entity::FIRST_ENTITY_ID {
        return super::living::controlling_player(me, mob, ctx).is_some();
    }
    if mob.no_ai {
        return false;
    }
    let mut controls = false;
    ctx.with_other(first, &mut |public| {
        controls =
            matches!(&public.kind, KindPublic::Mob(rider) if rider.mob_type.can_control_vehicle());
    });
    controls
}

/// 一个目标和它自己的状态。
#[derive(Debug, Clone, PartialEq)]
pub enum Goal {
    Float,
    ClimbOnTopOfPowderSnow,
    SpearUse(super::spear::SpearUse),
    MoveThroughVillage(super::move_through_village::MoveThroughVillage),
    /// 新的玩家伤害触发全体玩家愤怒。 / A new hit by a player refreshes universal anger.
    ResetUniversalAnger {
        last: i32,
        alert_others: bool,
    },
    LlamaCaravan(super::equine::caravan::FollowCaravan),
    RabbitRaid(super::rabbit::RaidGarden),
    Avoid(super::avoid::AvoidEntity),
    /// 狐狸自己的目标。
    ///
    /// The fox's own goals.
    Fox(super::fox_goals::FoxGoal),
    /// 幻翼自己的目标。
    ///
    /// The phantom's own goals.
    Phantom(super::phantom::PhantomGoal),
    /// 潜影贝自己的目标（`ShulkerAttackGoal` / `ShulkerPeekGoal`）。
    ///
    /// The shulker's own goals (`ShulkerAttackGoal` / `ShulkerPeekGoal`).
    Shulker(super::shulker::ShulkerGoal),
    /// 可驯服动物共用的目标（坐下、跟随主人、保护主人）。
    ///
    /// The shared tamable-animal goals.
    Tame(super::tame::TameGoal),
    /// 狼自己的目标。
    ///
    /// The wolf's own goals.
    Wolf(super::wolf_goals::WolfGoal),
    /// 掠夺者一支的目标：巡逻、守阵、弩、看别的生物。
    ///
    /// The raider-branch goals: patrol, hold ground, crossbow and watching other mobs.
    Raider(super::raider::RaiderGoal),
    /// 唤魔者的施法与三个法术目标。
    ///
    /// The evoker's casting and three spell goals.
    Evoker(super::evoker::EvokerGoal),
    /// 恼鬼的冲锋、随机飞与复制主人目标。
    ///
    /// The vex's charge, random move and owner-target copying.
    Vex(super::vex::VexGoal),
    /// 烈焰人的 `BlazeAttackGoal`。
    ///
    /// The blaze's `BlazeAttackGoal`.
    Blaze(super::blaze::BlazeGoal),
    /// 恶魂的随机漂浮、看向和射火球目标。
    ///
    /// The ghast's random float, look and fireball goals.
    Ghast(super::ghast::GhastGoal),
    /// 幻术师的施法、分身与致盲目标。
    ///
    /// The illusioner's casting, mirror and blindness goals.
    Illusioner(super::illusioner::IllusionerGoal),
    /// 海豚自己的目标（呼吸、找水、引路、跃水、玩物品、跟船）。
    ///
    /// The dolphin's own goals (breathing, finding water, treasure leading, jumping,
    /// item play, following boats).
    Dolphin(super::dolphin_goals::DolphinGoal),
    /// 猫自己的目标。
    ///
    /// The cat's own goals.
    Cat(super::cat::CatGoal),
    /// 鹦鹉自己的目标。
    ///
    /// The parrot's own goals.
    Parrot(super::parrot::ParrotGoal),
    /// 蜜蜂自己的目标（官方 `Bee` 的内部子类）。
    Bee(super::bee_goals::BeeGoal),
    /// 炽足兽自己的目标（`Strider.StriderGoToLavaGoal`）。
    ///
    /// The strider's own goal (`Strider.StriderGoToLavaGoal`).
    Strider(super::strider::StriderGoal),
    /// `LeapAtTargetGoal`：离目标 2 到 4 格、站在地上时扑过去。
    ///
    /// `LeapAtTargetGoal`: leap at a target 2 to 4 blocks away.
    LeapAtTarget {
        yd: f32,
    },
    Panic {
        speed: f64,
        target: Vec3,
    },
    Breed {
        speed: f64,
        partner: Option<EntityUid>,
        love_time: i32,
    },
    Tempt {
        steering_item: bool,
        speed: f64,
        player: Option<EntityUid>,
        calm_down: i32,
        /// `TemptGoal.canScare` 的状态：豹猫 / 猫对未信任或未驯服的玩家受惊。
        ///
        /// State for `TemptGoal.canScare`: ocelots and cats are scared by sudden movement.
        scare: Option<TemptScare>,
    },
    /// `OcelotAttackGoal`：豹猫和猫按距离切换潜行 / 冲刺并每 20 刻扑击。
    ///
    /// `OcelotAttackGoal`: ocelots and cats switch crouch / sprint by distance and strike
    /// every 20 ticks.
    OcelotAttack {
        target: Option<EntityUid>,
        attack_time: i32,
    },
    FollowParent {
        speed: f64,
        parent: Option<EntityUid>,
        time_to_recalc_path: i32,
    },
    /// `WaterAvoidingRandomStrollGoal`；`probability` 取 [`PLAIN_STROLL`] 时是不避水的
    /// `RandomStrollGoal`，不抽那个 `nextFloat`。
    ///
    /// `WaterAvoidingRandomStrollGoal`; with `probability` set to [`PLAIN_STROLL`] it is the
    /// plain `RandomStrollGoal`, which skips that `nextFloat`.
    Stroll {
        speed: f64,
        interval: i32,
        probability: f32,
        wanted: Vec3,
        force_trigger: bool,
    },
    LookAtPlayer {
        look_distance: f32,
        probability: f32,
        look_at: Option<EntityUid>,
        look_time: i32,
    },
    /// `LookAtPlayerGoal(mob, <type>.class, distance, probability)`：按种类看最近的生物。
    /// `kind == None` 对应 `Mob.class`（任意生物，流浪商人用）；`Some(k)` 对应具体种类
    /// （守卫者用）。运行名仍是 `"LookAtPlayerGoal"`。
    ///
    /// `LookAtPlayerGoal(mob, <type>.class, distance, probability)`: watch the nearest
    /// mob of a given kind (`None` matches any `Mob`, used by wandering traders;
    /// `Some(k)` matches one kind, used by guardians). Its running name stays
    /// `"LookAtPlayerGoal"`.
    LookAtMob {
        kind: Option<super::MobType>,
        look_distance: f32,
        probability: f32,
        look_at: Option<EntityUid>,
        look_time: i32,
    },
    /// `TradeWithPlayerGoal`：正在交易且在地面、不在水里、没刚受伤且距离平方 <= 16 时
    /// 停下导航、锁住 `JUMP | MOVE`，停下时清掉 `trading_player`。
    ///
    /// `TradeWithPlayerGoal`: stop navigation and lock `JUMP | MOVE` while alive, on
    /// ground, out of water, not recently hurt and within 4 blocks of the trading
    /// player; clears `trading_player` on stop.
    TradeWithPlayer,
    /// `LookAtTradingPlayerGoal`：继承 `LookAtPlayerGoal(8.0)`，只在交易中启动且不抽
    /// 概率，盯着当前交易玩家。
    ///
    /// `LookAtTradingPlayerGoal`: extends `LookAtPlayerGoal(8.0)`, starts without a
    /// probability draw whenever trading and watches the trading player.
    LookAtTradingPlayer {
        look_distance: f32,
        look_at: Option<EntityUid>,
        look_time: i32,
    },
    /// `InteractGoal`：继承 `LookAtPlayerGoal`，把标志位扩展成 `LOOK | MOVE`。
    ///
    /// `InteractGoal`: extends `LookAtPlayerGoal` with `LOOK | MOVE` flags.
    Interact {
        look_distance: f32,
        probability: f32,
        look_at: Option<EntityUid>,
        look_time: i32,
    },
    /// `WanderingTrader.WanderToPositionGoal`：朝 `wanderTarget` 分段走（超过 10 格先
    /// 走 10 格），走到距离中心小于 `stop_distance` 停下并清空 `wanderTarget`。
    ///
    /// `WanderingTrader.WanderToPositionGoal`: walk towards `wanderTarget` in 10-block
    /// legs and clear `wanderTarget` on stop once within `stop_distance`.
    WanderToPosition {
        stop_distance: f64,
        speed: f64,
    },
    /// `Guardian.GuardianAttackGoal`：激光蓄力、元数据写入、实体事件 21 与两次伤害。
    /// `attackTime` 存在 [`super::guardian::GuardianState::attack_time`]。
    ///
    /// `Guardian.GuardianAttackGoal`: laser charge-up, metadata write, entity event 21
    /// and the two hits. `attackTime` lives in
    /// [`super::guardian::GuardianState::attack_time`].
    GuardianAttack,
    /// `MoveTowardsRestrictionGoal(1.0)`：不在家范围内时找落点走回家。
    ///
    /// `MoveTowardsRestrictionGoal(1.0)`: pick a spot towards the home while outside
    /// its restriction.
    MoveTowardsRestriction {
        speed: f64,
        wanted: Vec3,
    },
    RandomLookAround {
        rel_x: f64,
        rel_z: f64,
        look_time: i32,
    },
    /// 官方已注册、这一期还不建模的目标。保留优先级和标志位锁顺序；
    /// `canUse` 恒假、不取随机数，名字仍进对拍的 running names。
    Unavailable(&'static str),
    /// `SkeletonTrapGoal`：陷阱马在 10 格内有活玩家时触发一次。
    SkeletonTrap,
    /// `MoveTowardsTargetGoal`：朝当前目标用 `DefaultRandomPos.getPosTowards` 找落点。
    MoveTowardsTarget {
        speed: f64,
        within: f32,
        wanted: Vec3,
        target: Option<EntityUid>,
    },
    /// `GolemRandomStrollInVillageGoal`：没有村庄时退回 `LandRandomPos.getPos`。
    GolemStroll {
        speed: f64,
        interval: i32,
        wanted: Vec3,
        force_trigger: bool,
    },
    /// `MoveBackToVillageGoal`：没有村庄段时 `getPosition` 恒为 null。
    GolemBackToVillage {
        speed: f64,
        interval: i32,
        wanted: Vec3,
        force_trigger: bool,
    },
    /// `OfferFlowerGoal`：白天抽中 `nextInt(8000)` 后找 6 格内最近的村民 / 铜傀儡，举着虞美人
    /// 看它 400 刻；举满时对方是铜傀儡、触角空着就把花给它。
    ///
    /// `OfferFlowerGoal`: once a daytime `nextInt(8000)` hits, find the nearest villager /
    /// copper golem within 6 blocks and hold a poppy towards it for 400 ticks; a copper golem
    /// with a free antenna slot gets the flower when the full time is up.
    OfferFlower {
        tick: i32,
        entity: Option<EntityUid>,
    },
    /// `DefendVillageTargetGoal`：附近村民里有谁对附近的玩家声望不高于 -100，就去打那名
    /// 玩家。`potentialTarget` 官方从不清空，这里照留。
    ///
    /// `DefendVillageTargetGoal`: attack a nearby player whose reputation with a nearby
    /// villager is at most -100. Vanilla never clears `potentialTarget`, and neither does
    /// Bamboo.
    DefendVillageTarget {
        potential_target: Option<EntityUid>,
    },
    /// `ZombieAttackGoal` / `MeleeAttackGoal`：追着当前目标走并在 20 刻间隔挥手。
    MeleeAttack {
        speed: f64,
        ticks_until_next_attack: i32,
        ticks_until_path_recalc: i32,
        pathed_target: Vec3,
        raise_arm_ticks: i32,
        last_can_use_check: i64,
        /// `MeleeAttackGoal.canUse` 算出的路径，官方存在字段里由 `start()` 装入导航。
        start_path: Option<super::path::Path>,
        /// `followingTargetEvenIfNotSeen`：目标看不见也继续追，`canContinueToUse`
        /// 也不再看路径是否走完。
        ///
        /// `followingTargetEvenIfNotSeen`: keep chasing an unseen target and ignore a
        /// finished path.
        track_target: bool,
        /// 官方的类名，对拍用。
        ///
        /// The vanilla class name, for the oracle.
        class: &'static str,
    },
    /// `SwellGoal`：苦力怕靠近目标时把膨胀方向设成 1，看不见或离远了设回 -1。
    ///
    /// `SwellGoal`: sets the creeper's swell direction to 1 near its target and back to
    /// -1 when the target is far or out of sight.
    Swell {
        target: Option<EntityUid>,
    },
    EndermanGaze(super::enderman::GazeGoal),
    EndermanFreeze,
    EndermanBlock {
        place: bool,
    },
    Bow(super::skeleton::BowGoal),
    /// `HurtByTargetGoal`：记住上一次伤害的时间戳，把攻击者设成目标。
    HurtByTarget {
        timestamp: i32,
        /// `TargetGoal.unseenTicks`；只有北极熊按 `mustSee` 记（300 刻的记忆）。
        ///
        /// `TargetGoal.unseenTicks`; only polar bears track `mustSee` (a 300 tick memory).
        unseen_ticks: i32,
    },
    /// `NearestAttackableTargetGoal`：按 `TargetType` 选最近目标。
    NearestAttackableTarget {
        kind: TargetType,
        interval: i32,
        unseen_ticks: i32,
        found: Option<EntityUid>,
        /// `TargetGoal.mustSee`：只看得见的刻数记忆，不参与 `findTarget` 的视线判定。
        ///
        /// `TargetGoal.mustSee`: the unseen-tick memory in `canContinueToUse`; it does
        /// not affect the line-of-sight test in `findTarget`.
        must_see: bool,
        /// `Spider.SpiderTargetGoal` 的亮处闸门。
        ///
        /// The bright-light gate of `Spider.SpiderTargetGoal`.
        light_gate: bool,
    },
    /// `RestrictSunGoal`：白天且没有头盔时只打开导航的躲太阳标志。
    RestrictSun,
    /// `FleeSunGoal`：白天着火且看得见天时找个躲处。
    FleeSun {
        speed: f64,
        wanted: Vec3,
    },
    /// `BreakDoorGoal`：HARD 难度、开着 `canBreakDoors` 时逐刻推进 240 刻破坏进度。
    BreakDoor,
    /// `ZombieAttackTurtleEggGoal`（`RemoveBlockGoal` 一系）：倒计时、扫描、走过去踩蛋。
    TurtleEgg {
        speed: f64,
    },
    /// `RandomStandGoal`：马科偶尔扬蹄，`nextStand` 从 `-getAmbientStandInterval()` 往上数。
    ///
    /// `RandomStandGoal`: equines rear now and then; `nextStand` counts up from
    /// `-getAmbientStandInterval()`.
    RandomStand {
        next_stand: i32,
    },
    /// `RunAroundLikeCrazyGoal`：没驯服的马科被人骑着时朝 `wanted` 乱跑，偶尔抽签驯服。
    ///
    /// `RunAroundLikeCrazyGoal`: an untamed equine with a rider bolts towards
    /// `wanted` and now and then rolls to be tamed.
    RunAroundLikeCrazy {
        speed: f64,
        wanted: Vec3,
    },
    /// 羊驼的 `RangedAttackGoal(this, 1.25, 40, 20.0F)`：目标存在自己身上，
    /// 目标被目标表清掉以后还能凭「活着且路没走完」继续。
    ///
    /// The llama's `RangedAttackGoal(this, 1.25, 40, 20.0F)`. It keeps its own
    /// target, so it may continue after the target selector clears the mob's.
    RangedAttack {
        target: Option<EntityUid>,
        attack_time: i32,
        see_time: i32,
    },
    /// `Drowned.DrownedTridentAttackGoal`（`RangedAttackGoal(this, 1.0, 40, 10.0f)`）：
    /// 也是 `RangedAttackGoal` 的变体，额外要求主手是三叉戟。
    ///
    /// `Drowned.DrownedTridentAttackGoal` (`RangedAttackGoal(this, 1.0, 40, 10.0f)`):
    /// another `RangedAttackGoal` variant that additionally requires a trident
    /// in the main hand.
    DrownedTridentAttack {
        target: Option<EntityUid>,
        attack_time: i32,
        see_time: i32,
    },
    /// `Llama.LlamaHurtByTargetGoal`：`HurtByTargetGoal`，吐过口水就停。
    ///
    /// `Llama.LlamaHurtByTargetGoal`: a `HurtByTargetGoal` that stops after a spit.
    LlamaHurtByTarget {
        timestamp: i32,
        unseen_ticks: i32,
    },
    /// `TraderLlama.TraderLlamaDefendWanderingTraderGoal`：被拴在流浪商人身上时，
    /// 商人被谁打了就咬谁。`ownerLastHurtBy` 从牵引者的 `lastHurtByMob` 读。
    ///
    /// `TraderLlama.TraderLlamaDefendWanderingTraderGoal`: while leashed to a
    /// wandering trader, attack whoever hurt it. `ownerLastHurtBy` comes from the
    /// holder's `lastHurtByMob`.
    TraderLlamaDefendWanderingTrader {
        owner_last_hurt_by: Option<EntityUid>,
        timestamp: i32,
    },
    /// `UseItemGoal`：谓词命中时把主手换成消耗品并开始使用，喝完由
    /// `updatingUsingItem` 挂效果、`stop` 播喝完音效。流浪商人用它喝隐身药水 / 牛奶。
    ///
    /// `UseItemGoal`: swap the main hand to a consumable and start using it when the
    /// predicate matches; `updatingUsingItem` applies the effect and `stop` plays the
    /// finish sound. The wandering trader uses it for the invisibility potion / milk.
    UseItem {
        kind: UseItemKind,
    },
    /// `EatBlockGoal`：羊低头吃草的 40 刻（非每刻目标，折半成 20）。
    ///
    /// `EatBlockGoal`: the sheep's grazing animation (40 ticks, halved to 20).
    EatBlock {
        eat_tick: i32,
    },
    /// `AbstractCubeMob.CubeMobFloatGoal`：在液体里按 0.8 的概率跳，并要求以 1.2 倍速移动。
    ///
    /// `AbstractCubeMob.CubeMobFloatGoal`: jump with probability 0.8 while in liquid and ask
    /// for movement at 1.2 speed.
    CubeFloat,
    /// `AbstractCubeMob.CubeMobAttackGoal`：看向目标并朝它跳，300 刻（折半 150）后厌倦。
    ///
    /// `AbstractCubeMob.CubeMobAttackGoal`: face the target and hop at it, growing tired
    /// after 300 ticks (halved to 150).
    CubeAttack {
        grow_tired_timer: i32,
    },
    /// `AbstractCubeMob.CubeMobRandomDirectionGoal`：没有目标时隔一阵随机换个方向。
    ///
    /// `AbstractCubeMob.CubeMobRandomDirectionGoal`: pick a random heading now and then
    /// while there is no target.
    CubeRandomDirection {
        chosen_degrees: f32,
        next_randomize_time: i32,
    },
    /// `AbstractCubeMob.CubeMobKeepOnJumpingGoal`：一直要求移动。
    ///
    /// `AbstractCubeMob.CubeMobKeepOnJumpingGoal`: keep asking for movement.
    CubeKeepJumping,
    /// `SulfurCube.SulfurCubeTemptGoal`（`TemptGoal.ForNonPathfinders`）：玩家手上
    /// 拿着可吞物品时用它自己的移动控制走过去，不寻路。
    ///
    /// `SulfurCube.SulfurCubeTemptGoal` (`TemptGoal.ForNonPathfinders`): follow a
    /// player holding a swallowable item with the cube move control, no pathfinding.
    SulfurCubeTempt {
        player: Option<EntityUid>,
        calm_down: i32,
    },
    /// `SulfurCube.SulfurCubeSearchForItemsGoal`：找 8 格内最近的、可吞的掉落物。
    ///
    /// `SulfurCube.SulfurCubeSearchForItemsGoal`: find the nearest swallowable
    /// item entity within eight blocks.
    SulfurCubeSearchForItems {
        target: Option<EntityUid>,
    },
    /// `Drowned.DrownedGoToWaterGoal`：天亮时上岸的溺尸往回找水。
    ///
    /// `Drowned.DrownedGoToWaterGoal`: a drowned on land heads back to water in daylight.
    DrownedGoToWater {
        speed: f64,
        wanted: Vec3,
    },
    /// `Drowned.DrownedSwimUpGoal`：夜里在水下时朝海平面游。
    ///
    /// `Drowned.DrownedSwimUpGoal`: swim up towards sea level at night.
    DrownedSwimUp {
        speed: f64,
        stuck: bool,
    },
    /// `Drowned.DrownedGoToBeachGoal`（`MoveToBlockGoal`）：夜里泡在近海面水里时找岸边。
    ///
    /// `Drowned.DrownedGoToBeachGoal` (`MoveToBlockGoal`): at night, a drowned in water near
    /// the surface looks for a beach.
    DrownedGoToBeach {
        speed: f64,
        next_start_tick: i32,
        try_ticks: i32,
        max_stay_ticks: i32,
        block_pos: Option<BlockPos>,
        reached_target: bool,
    },
    /// `Silverfish.SilverfishWakeUpFriendsGoal`：受伤后倒数，然后扫虫蚀方块唤醒同伴。
    ///
    /// `Silverfish.SilverfishWakeUpFriendsGoal`: wake nearby infested blocks after a hit.
    SilverfishWakeFriends {
        look_for_friends: i32,
    },
    /// `Silverfish.SilverfishMergeWithStoneGoal`：`RandomStrollGoal(1.0, 10)` 的子类，
    /// 偶尔把旁边的宿主方块变成虫蚀方块并消失。
    ///
    /// `Silverfish.SilverfishMergeWithStoneGoal`: a `RandomStrollGoal(1.0, 10)` that
    /// occasionally turns a neighbouring host block into its infested state.
    SilverfishMergeWithStone {
        direction: mc_bamboo_core::Direction,
        do_merge: bool,
        speed: f64,
        interval: i32,
        wanted: Vec3,
        force_trigger: bool,
    },
    /// `HappyGhast.HappyGhastFloatGoal`：`FloatGoal` 加上「悬停超时不许用」。
    ///
    /// `HappyGhast.HappyGhastFloatGoal`: `FloatGoal` gated on the hover timeout.
    HappyGhastFloat,
    /// `TemptGoal.ForNonPathfinders`：成年快乐恶魂跟着拿诱惑物品的玩家飞。
    ///
    /// `TemptGoal.ForNonPathfinders`: an adult happy ghast follows a tempting player.
    HappyGhastTempt {
        player: Option<EntityUid>,
        calm_down: i32,
    },
    /// `Ghast.RandomFloatAroundGoal`：成年快乐恶魂在 16 格外挑一个随机飞行点。
    ///
    /// `Ghast.RandomFloatAroundGoal`: an adult picks a random flying spot.
    HappyGhastFloatAround {
        distance_to_blocks: i32,
    },
    /// `RandomStrollGoal`（不避水）：`DefaultRandomPos.getPos(mob, 10, 7)`。
    ///
    /// `RandomStrollGoal` (not water avoiding): `DefaultRandomPos.getPos(mob, 10, 7)`.
    RandomStroll {
        speed: f64,
        interval: i32,
        wanted: Vec3,
        force_trigger: bool,
    },
    /// `NearestHealableRaiderTargetGoal(this, Raider.class, true, selector)`：袭击进行中，
    /// 冷却过了、`nextBoolean` 抽中时，把跟随距离内看得见的最近一个别的袭击者（不是女巫）
    /// 设成目标，远程攻击扔治疗 / 再生药水；启动时冷却 `reducedTickDelay(200)`。
    ///
    /// `NearestHealableRaiderTargetGoal(this, Raider.class, true, selector)`: during an
    /// active raid, once the cooldown is over and `nextBoolean` hits, target the nearest
    /// other visible non-witch raider within the follow range so the ranged attack throws
    /// healing or regeneration; starting sets the cooldown to `reducedTickDelay(200)`.
    WitchHealRaiders {
        cooldown: i32,
        found: Option<EntityUid>,
        unseen_ticks: i32,
    },
    /// `RangedAttackGoal`：女巫每 60 刻投一瓶喷溅药水，射程 10 格。
    ///
    /// `RangedAttackGoal`: the witch throws a splash potion every 60 ticks within 10 blocks.
    WitchRangedAttack {
        target: Option<EntityUid>,
        attack_time: i32,
        see_time: i32,
    },
    /// `SnowGolem` 的 `RangedAttackGoal(1.25, 20, 10)`：每 20 刻朝目标扔一颗雪球。
    ///
    /// The snow golem's `RangedAttackGoal(1.25, 20, 10)`.
    SnowGolemRangedAttack {
        target: Option<EntityUid>,
        attack_time: i32,
        see_time: i32,
    },
    /// `PandaSitGoal`：拿着能吃的东西时坐下。
    ///
    /// `PandaSitGoal`: sit down while holding something edible.
    PandaSit,
    /// `PandaLieOnBackGoal`：懒惰熊猫仰面躺一会儿。
    ///
    /// `PandaLieOnBackGoal`: a lazy panda lies on its back for a while.
    PandaLieOnBack,
    /// `PandaSneezeGoal`：幼崽偶尔打个喷嚏。
    ///
    /// `PandaSneezeGoal`: a cub sneezes now and then.
    PandaSneeze,
    /// `PandaRollGoal`：幼崽或顽皮熊猫就地打滚。
    ///
    /// `PandaRollGoal`: a cub or a playful panda rolls on the spot.
    PandaRoll,
    /// `AvoidEntityGoal`：担心基因的熊猫躲开玩家或怪物。
    ///
    /// `AvoidEntityGoal`: a worried panda runs from players or monsters.
    AvoidEntity {
        target: AvoidTarget,
        max_dist: f32,
        walk_speed: f64,
        sprint_speed: f64,
        avoid: Option<EntityUid>,
        path: Option<super::path::Path>,
    },
    /// `Squid.SquidRandomMovementGoal`：只改鱿鱼的移动向量，不占标志位。
    ///
    /// `Squid.SquidRandomMovementGoal`: writes the squid movement vector, no flags.
    SquidRandomMovement,
    /// `Squid.SquidFleeGoal`：在水里远离最近打它的生物（每刻目标）。
    ///
    /// `Squid.SquidFleeGoal`: swim away from the last attacker (ticks every tick).
    SquidFlee {
        flee_ticks: i32,
    },
    /// `RandomSwimmingGoal`（鱼的 `FishSwimGoal`）：随机挑一个水里可寻路的点游过去。
    ///
    /// `RandomSwimmingGoal` (the fish `FishSwimGoal`): a random path-findable water spot.
    Swim {
        speed: f64,
        interval: i32,
        wanted: Vec3,
    },
    /// `Pufferfish.PufferfishPuffGoal`：附近有生物就鼓起来。
    ///
    /// `Pufferfish.PufferfishPuffGoal`: puff up when something is nearby.
    PufferfishPuff,
    /// `FollowFlockLeaderGoal`：成群的那几种鱼跟着领头的游。
    ///
    /// `FollowFlockLeaderGoal`: schooling fish follow a leader.
    FollowFlock {
        next_start: i32,
        time_to_recalc: i32,
    },
    /// `Turtle.TurtleLayEggGoal`：回到离家 9 格内，在沙子上产蛋。
    ///
    /// `Turtle.TurtleLayEggGoal`: lay an egg on sand within nine blocks of home.
    TurtleLayEgg {
        speed: f64,
    },
    /// `Turtle.TurtleGoHomeGoal`：往家方块走。
    ///
    /// `Turtle.TurtleGoHomeGoal`: swim or walk back to the home position.
    TurtleGoHome {
        speed: f64,
    },
    /// `Turtle.TurtleGoToWaterGoal`：在陆地上时往 24 格内的水走（`MoveToBlockGoal`）。
    ///
    /// `Turtle.TurtleGoToWaterGoal`: head for water within 24 blocks while on land.
    TurtleGoToWater {
        speed: f64,
    },
    /// `Turtle.TurtleTravelGoal`：在水里朝 512 格内的随机远点一段段游。
    ///
    /// `Turtle.TurtleTravelGoal`: swim leg by leg towards a random far point in water.
    TurtleTravel {
        speed: f64,
        stuck: bool,
    },
    /// `WitherBoss$WitherDoNothingGoal`：无敌期占住 MOVE/JUMP/LOOK 标志位。
    ///
    /// `WitherBoss$WitherDoNothingGoal`: locks MOVE/JUMP/LOOK during the invulnerability phase.
    WitherDoNothing,
    /// `WitherBoss` 的 `RangedAttackGoal(this, 1.0, 40, 20.0F)`：主头射击。
    ///
    /// The wither's `RangedAttackGoal(this, 1.0, 40, 20.0F)`: main-head shots.
    WitherRangedAttack {
        target: Option<EntityUid>,
        attack_time: i32,
        see_time: i32,
    },
    /// `WaterAvoidingRandomFlyingGoal(this, 1.0)`：没有目标时随机挑空中落点飞过去。
    ///
    /// `WaterAvoidingRandomFlyingGoal(this, 1.0)`: pick a random flying spot while idle.
    WitherRandomFlying {
        speed: f64,
        interval: i32,
        wanted: Vec3,
        force_trigger: bool,
    },
}

/// `TemptGoal.canScare` 记录的玩家上次位置与朝向。
///
/// The last player position and rotation remembered by `TemptGoal.canScare`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TemptScare {
    pub px: f64,
    pub py: f64,
    pub pz: f64,
    pub p_rot_x: f64,
    pub p_rot_y: f64,
}

/// [`Goal::AvoidEntity`] 躲的是哪一类。
///
/// What a [`Goal::AvoidEntity`] runs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvoidTarget {
    Player,
    Monster,
}

/// `NearestAttackableTargetGoal` 的目标类型。注册项、优先级和 `Target` 标志位和官方一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetType {
    Player,
    /// `AbstractVillager`：村民和流浪商人。
    ///
    /// `AbstractVillager`: villagers and wandering traders.
    Villager,
    /// `IronGolem`，僵尸 / 溺尸 / 蜘蛛 / 史莱姆 / 掠夺者的目标。
    ///
    /// `IronGolem`, the target of zombies, drowned, spiders, slimes and pillagers.
    IronGolem,
    /// `Drowned` 的美西螈目标。
    ///
    /// The drowned's axolotl target.
    Axolotl,
    /// 狐狸（北极熊的猎物）。
    ///
    /// Foxes (polar bear prey).
    Fox,
    /// `PolarBearAttackPlayersGoal`：身边有幼崽的成年北极熊找玩家，搜索和跟随距离减半。
    ///
    /// `PolarBearAttackPlayersGoal`: an adult polar bear with a cub nearby looks for
    /// players at half the follow distance.
    GuardedPlayer,
    /// 选择器是 `NeutralMob.isAngryAt` 的玩家目标。
    ///
    /// A player target whose selector is `NeutralMob.isAngryAt`.
    AngerPlayer,
    /// 狐狸的 `landTargetGoal`：鸡和兔子。
    ///
    /// The fox `landTargetGoal`: chickens and rabbits.
    FoxPrey,
    /// 狐狸的 `fishTargetGoal`：`AbstractFish` 里 `instanceof AbstractSchoolingFish` 的
    /// 三种（鳕鱼 / 鲑鱼 / 热带鱼），河豚不在其内。
    ///
    /// The fox `fishTargetGoal`: the `AbstractSchoolingFish` subset of `AbstractFish`
    /// (cod, salmon and tropical fish), excluding pufferfish.
    Fish,
    /// 羊驼的 `LlamaAttackWolfGoal`：没驯服的狼。
    ///
    /// The llama's `LlamaAttackWolfGoal`: untamed wolves.
    Wolf,
    /// 杀手兔搜索所有狼。 Killer bunnies target tamed and wild wolves.
    AnyWolf,
    /// 行商羊驼的 `NearestAttackableTargetGoal<Zombie>`，选择器排除僵尸猪灵。
    ///
    /// The trader llama's `NearestAttackableTargetGoal<Zombie>`, whose selector
    /// excludes zombified piglins.
    Zombie,
    /// 行商羊驼的 `NearestAttackableTargetGoal<AbstractIllager>`。
    /// Bamboo 只建模卫道士和掠夺者。
    ///
    /// The trader llama's `NearestAttackableTargetGoal<AbstractIllager>`.
    /// Bamboo models vindicators and pillagers only.
    Illager,
    /// 末影人的 `NearestAttackableTargetGoal<Endermite>`。
    ///
    /// The enderman's `NearestAttackableTargetGoal<Endermite>`.
    Endermite,
    /// 豹猫的 `NearestAttackableTargetGoal<Chicken>`。
    ///
    /// The ocelot's `NearestAttackableTargetGoal<Chicken>`.
    Chicken,
    /// `Turtle.BABY_ON_LAND_SELECTOR`（幼年且不在水里）。豹猫 / 猫、僵尸 / 溺尸、
    /// 狐狸的海龟目标用的是同一个选择器，各自的 `mustSee` 由注册点给出。
    ///
    /// `Turtle.BABY_ON_LAND_SELECTOR` (a baby out of water). Ocelots / cats, zombies /
    /// drowned and foxes share this selector; each registration supplies its own `mustSee`.
    BabyTurtleOnLand,
    /// 铁傀儡的敌对生物目标，选择器排除苦力怕。
    ///
    /// The iron golem's hostile-mob target; creepers are excluded.
    IronGolemPrey,
    /// 雪傀儡的敌对生物目标，选择器是 `instanceof Enemy`（包括苦力怕）。
    ///
    /// The snow golem's hostile-mob target: `instanceof Enemy` (creepers included).
    SnowGolemPrey,
    /// `Guardian.GuardianAttackSelector`：玩家 / 鱿鱼（含发光鱿鱼）/ 美西螈，
    /// 且到守卫者的距离平方 > 9。
    ///
    /// `Guardian.GuardianAttackSelector`: players, squid (including glow squid) and
    /// axolotls, at squared distance greater than 9 from the guardian.
    GuardianPrey,
    /// 凋灵的 `NearestAttackableTargetGoal<LivingEntity>`，选择器 `LIVING_ENTITY_SELECTOR`：
    /// 不打 `#wither_friends`（亡灵），只挑 `attackable()` 的活体（生物和玩家）。
    ///
    /// The wither's `NearestAttackableTargetGoal<LivingEntity>` with
    /// `LIVING_ENTITY_SELECTOR`: excludes `#wither_friends` (undead) and picks
    /// attackable living entities (mobs and players).
    WitherPrey,
    /// `Shulker.ShulkerDefenseAttackGoal`：有队伍时找 `instanceof Enemy` 的生物，搜索区
    /// 在贴面的轴上只放宽 4 格。
    ///
    /// `Shulker.ShulkerDefenseAttackGoal`: with a team, look for `instanceof Enemy`
    /// mobs; the search area only reaches 4 blocks along the attached face's axis.
    ShulkerDefense,
    /// 凋灵骷髅的 `NearestAttackableTargetGoal<AbstractPiglin>`：猪灵和猪灵蛮兵。
    ///
    /// The wither skeleton's `NearestAttackableTargetGoal<AbstractPiglin>`: piglins and
    /// piglin brutes.
    AbstractPiglin,
}

impl TargetType {
    // 目标类型一律在 `canUse` 里显式穷举；不要加回 `available()` 兜底，
    // 否则北极熊的 Fox 目标会落进玩家搜索，愤怒时间与世界随机源从第 1 刻起分叉。
    // Every target kind is matched explicitly in `canUse`; do not reintroduce an
    // `available()` fallback, or the polar bear's Fox target falls into the player
    // search and the anger time and world random source diverge from tick 1.
    /// `TargetGoal.getFollowDistance` 相对 `FOLLOW_RANGE` 的倍数。
    ///
    /// The `TargetGoal.getFollowDistance` factor on `FOLLOW_RANGE`.
    const fn follow_scale(self) -> f64 {
        match self {
            Self::GuardedPlayer => 0.5,
            Self::Wolf => 0.25,
            _ => 1.0,
        }
    }
}

/// `UseItemGoal` 的两条注册（流浪商人）：夜里喝隐身药水、白天喝牛奶。
///
/// The two `UseItemGoal` registrations of the wandering trader: the invisibility
/// potion at night and the milk by day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseItemKind {
    /// 夜里喝隐身药水。
    ///
    /// Drink an invisibility potion at night.
    Invisibility,
    /// 白天喝牛奶。
    ///
    /// Drink milk by day.
    Milk,
}

/// [`Goal::Stroll`] 的 `probability` 取这个值时表示不避水的 `RandomStrollGoal`。
///
/// The [`Goal::Stroll`] `probability` that marks the plain `RandomStrollGoal`.
pub(super) const PLAIN_STROLL: f32 = -1.0;

impl Goal {
    /// `MeleeAttackGoal(mob, speed, false)`；`raise_arms` 为真时是 `ZombieAttackGoal`。
    ///
    /// `MeleeAttackGoal(mob, speed, false)`, or `ZombieAttackGoal` with `raise_arms`.
    pub(super) fn melee(speed: f64, raise_arms: bool) -> Self {
        let class = if raise_arms {
            "ZombieAttackGoal"
        } else {
            "MeleeAttackGoal"
        };
        melee_attack(speed, false, class)
    }

    /// `Spider.SpiderAttackGoal`：`MeleeAttackGoal(mob, 1.0, true)` 加亮处放弃目标的检查。
    /// 亮处闸门在 `can_continue` 里按 `class == "SpiderAttackGoal"` 触发。
    ///
    /// `Spider.SpiderAttackGoal`: `MeleeAttackGoal(mob, 1.0, true)` plus the bright-light
    /// check, triggered in `can_continue` by `class == "SpiderAttackGoal"`.
    pub(super) fn spider_melee(speed: f64) -> Self {
        melee_attack(speed, true, "SpiderAttackGoal")
    }

    /// `Spider.SpiderTargetGoal`：`NearestAttackableTargetGoal(mob, type, true)`，
    /// 亮处直接不启动。
    ///
    /// `Spider.SpiderTargetGoal`: `NearestAttackableTargetGoal(mob, type, true)` that
    /// refuses to start in bright light.
    pub(super) fn spider_target(kind: TargetType) -> Self {
        Self::NearestAttackableTarget {
            kind,
            interval: reduced_tick_delay(10),
            unseen_ticks: 0,
            found: None,
            must_see: true,
            light_gate: true,
        }
    }

    /// `NearestAttackableTargetGoal(mob, type, true)`：缺省间隔 `reducedTickDelay(10)`。
    ///
    /// `NearestAttackableTargetGoal(mob, type, true)` with the default interval.
    pub(super) fn nearest_target(kind: TargetType) -> Self {
        Self::nearest_target_with_sight(kind, true)
    }

    /// `NearestAttackableTargetGoal(mob, type, false)`：缺省间隔，但不记视线丢失。
    ///
    /// `NearestAttackableTargetGoal(mob, type, false)` with the default interval and no
    /// unseen-tick memory.
    pub(super) fn nearest_target_without_sight(kind: TargetType) -> Self {
        Self::nearest_target_with_sight(kind, false)
    }

    fn nearest_target_with_sight(kind: TargetType, must_see: bool) -> Self {
        Self::NearestAttackableTarget {
            kind,
            interval: reduced_tick_delay(10),
            unseen_ticks: 0,
            found: None,
            must_see,
            light_gate: false,
        }
    }

    /// 构造函数里 `setFlags` 设的标志。
    pub const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::Float | Self::ClimbOnTopOfPowderSnow => &[Flag::Jump],
            Self::EndermanGaze(_) => &[Flag::Target],
            Self::EndermanFreeze => &[Flag::Jump, Flag::Move],
            Self::EndermanBlock { .. } => &[],
            Self::RabbitRaid(_) => &[Flag::Move, Flag::Jump],
            Self::Panic { .. }
            | Self::Stroll { .. }
            | Self::Swell { .. }
            | Self::Avoid(_)
            | Self::Swim { .. } => &[Flag::Move],
            Self::Fox(goal) => goal.flags(),
            Self::Phantom(goal) => goal.flags(),
            Self::Shulker(goal) => goal.flags(),
            Self::Tame(goal) => goal.flags(),
            Self::Wolf(goal) => goal.flags(),
            Self::Raider(goal) => goal.flags(),
            Self::Evoker(goal) => goal.flags(),
            Self::Vex(goal) => goal.flags(),
            Self::Blaze(goal) => goal.flags(),
            Self::Ghast(goal) => goal.flags(),
            Self::Illusioner(goal) => goal.flags(),
            Self::Dolphin(goal) => goal.flags(),
            Self::Cat(goal) => goal.flags(),
            Self::Strider(goal) => goal.flags(),
            Self::Parrot(goal) => goal.flags(),
            Self::Bee(goal) => goal.flags(),
            Self::Breed { .. }
            | Self::Tempt { .. }
            | Self::OcelotAttack { .. }
            | Self::RandomLookAround { .. } => &[Flag::Move, Flag::Look],
            Self::FollowParent { .. } => &[],
            Self::LookAtPlayer { .. }
            | Self::LookAtMob { .. }
            | Self::LookAtTradingPlayer { .. } => &[Flag::Look],
            Self::Interact { .. } => &[Flag::Look, Flag::Move],
            Self::TradeWithPlayer => &[Flag::Jump, Flag::Move],
            Self::WanderToPosition { .. } => &[Flag::Move],
            Self::SpearUse(_) | Self::GuardianAttack | Self::MoveTowardsRestriction { .. } => {
                &[Flag::Move, Flag::Look]
            }
            Self::ResetUniversalAnger { .. }
            | Self::Unavailable(_)
            | Self::RandomStand { .. }
            | Self::SkeletonTrap
            | Self::UseItem { .. } => &[],
            Self::DefendVillageTarget { .. } => &[Flag::Target],
            Self::MoveTowardsTarget { .. }
            | Self::GolemStroll { .. }
            | Self::GolemBackToVillage { .. } => &[Flag::Move],
            Self::OfferFlower { .. } => &[Flag::Move, Flag::Look],
            Self::MoveThroughVillage(_)
            | Self::LlamaCaravan(_)
            | Self::RunAroundLikeCrazy { .. } => &[Flag::Move],
            Self::MeleeAttack { .. }
            | Self::Bow(_)
            | Self::RangedAttack { .. }
            | Self::DrownedTridentAttack { .. } => &[Flag::Move, Flag::Look],
            Self::HurtByTarget { .. }
            | Self::NearestAttackableTarget { .. }
            | Self::LlamaHurtByTarget { .. }
            | Self::TraderLlamaDefendWanderingTrader { .. } => &[Flag::Target],
            Self::LeapAtTarget { .. } => &[Flag::Jump, Flag::Move],
            Self::RestrictSun => &[],
            Self::FleeSun { .. } | Self::TurtleEgg { .. } => &[Flag::Move],
            // `MoveToBlockGoal` 锁 MOVE + JUMP；`TurtleGoHomeGoal` 没设标志位。
            // `MoveToBlockGoal` locks MOVE and JUMP; `TurtleGoHomeGoal` sets none.
            Self::TurtleLayEgg { .. } | Self::TurtleGoToWater { .. } => &[Flag::Move, Flag::Jump],
            Self::TurtleGoHome { .. } | Self::TurtleTravel { .. } => &[],
            // `DoorInteractGoal` 的构造函数不设标志位。
            Self::BreakDoor => &[],
            Self::EatBlock { .. } => &[Flag::Move, Flag::Look, Flag::Jump],
            Self::CubeFloat
            | Self::CubeAttack { .. }
            | Self::CubeRandomDirection { .. }
            | Self::CubeKeepJumping => super::slime::flags(self),
            Self::SulfurCubeTempt { .. } | Self::SulfurCubeSearchForItems { .. } => &[Flag::Look],
            // `HappyGhastFloatGoal` 继承 `FloatGoal`（JUMP）；
            // `TemptGoal` 锁 MOVE|LOOK；`RandomFloatAroundGoal` 只锁 MOVE。
            // `HappyGhastFloatGoal` inherits `FloatGoal` (JUMP); `TemptGoal` locks
            // MOVE|LOOK; `RandomFloatAroundGoal` locks only MOVE.
            Self::HappyGhastFloat => &[Flag::Jump],
            Self::HappyGhastTempt { .. } => &[Flag::Move, Flag::Look],
            Self::HappyGhastFloatAround { .. } => &[Flag::Move],
            Self::DrownedGoToWater { .. }
            | Self::RandomStroll { .. }
            | Self::SilverfishMergeWithStone { .. } => &[Flag::Move],
            Self::SilverfishWakeFriends { .. } => &[],
            // `MoveToBlockGoal` 同时锁 MOVE 和 JUMP。
            //
            // `MoveToBlockGoal` locks MOVE and JUMP.
            Self::DrownedGoToBeach { .. } => &[Flag::Move, Flag::Jump],
            // `DrownedSwimUpGoal` 没有 `setFlags`：不锁任何标志。
            // `DrownedSwimUpGoal` never calls `setFlags`, so it locks nothing.
            Self::DrownedSwimUp { .. } => &[],
            Self::WitchHealRaiders { .. } => &[Flag::Target],
            Self::WitchRangedAttack { .. } | Self::SnowGolemRangedAttack { .. } => {
                &[Flag::Move, Flag::Look]
            }
            Self::PandaSit | Self::AvoidEntity { .. } => &[Flag::Move],
            Self::PandaRoll => &[Flag::Move, Flag::Look, Flag::Jump],
            Self::PandaLieOnBack | Self::PandaSneeze => &[],
            Self::SquidRandomMovement
            | Self::SquidFlee { .. }
            | Self::PufferfishPuff
            | Self::FollowFlock { .. } => &[],
            // `WitherDoNothingGoal` 锁 MOVE|JUMP|LOOK；`RangedAttackGoal` 锁 MOVE|LOOK；
            // `WaterAvoidingRandomFlyingGoal`（继承 RandomStrollGoal）只锁 MOVE。
            // `WitherDoNothingGoal` locks MOVE|JUMP|LOOK; `RangedAttackGoal` locks
            // MOVE|LOOK; `WaterAvoidingRandomFlyingGoal` locks MOVE only.
            Self::WitherDoNothing => &[Flag::Move, Flag::Look, Flag::Jump],
            Self::WitherRangedAttack { .. } => &[Flag::Move, Flag::Look],
            Self::WitherRandomFlying { .. } => &[Flag::Move],
        }
    }

    /// `requiresUpdateEveryTick`。
    pub const fn every_tick(&self) -> bool {
        if let Self::Fox(goal) = self {
            return goal.every_tick();
        }
        if let Self::Raider(goal) = self {
            return goal.every_tick();
        }
        if let Self::Evoker(goal) = self {
            return goal.every_tick();
        }
        if let Self::Vex(goal) = self {
            return goal.every_tick();
        }
        if let Self::Blaze(goal) = self {
            return goal.every_tick();
        }
        if let Self::Ghast(goal) = self {
            return goal.every_tick();
        }
        if let Self::Illusioner(goal) = self {
            return goal.every_tick();
        }
        if let Self::Cat(goal) = self {
            return goal.every_tick();
        }
        if let Self::Strider(goal) = self {
            return goal.every_tick();
        }
        if let Self::Parrot(goal) = self {
            return goal.every_tick();
        }
        if let Self::Bee(goal) = self {
            return goal.every_tick();
        }
        if let Self::Shulker(goal) = self {
            return goal.every_tick();
        }
        // 字节码逐个核过 `Goal.requiresUpdateEveryTick`：
        // Float/RandomLookAround/MeleeAttack/MoveToBlock/DoorInteract 为真，
        // LookAtPlayer/RandomStroll/LookAround 的其它目标为假。
        matches!(
            self,
            Self::Float
                | Self::HappyGhastFloat
                | Self::ClimbOnTopOfPowderSnow
                | Self::RabbitRaid(_)
                | Self::RandomLookAround { .. }
                | Self::MeleeAttack { .. }
                | Self::OcelotAttack { .. }
                | Self::Bow(_)
                | Self::TurtleEgg { .. }
                | Self::CubeFloat
                | Self::CubeAttack { .. }
                | Self::WitchRangedAttack { .. }
                | Self::SnowGolemRangedAttack { .. }
                | Self::DrownedGoToBeach { .. }
                | Self::Swell { .. }
                | Self::SquidFlee { .. }
                | Self::RandomStand { .. }
                | Self::RangedAttack { .. }
                | Self::GuardianAttack
                | Self::DrownedTridentAttack { .. }
                | Self::TurtleLayEgg { .. }
                | Self::TurtleGoToWater { .. }
                | Self::BreakDoor
                | Self::WitherRangedAttack { .. }
        )
    }

    /// `Goal.isInterruptable`：只有狐狸的扑跳不能被打断。
    ///
    /// `Goal.isInterruptable`: only the fox pounce refuses.
    pub const fn interruptable(&self) -> bool {
        match self {
            Self::Fox(goal) => goal.interruptable(),
            Self::Dolphin(goal) => goal.interruptable(),
            _ => true,
        }
    }

    /// 对拍和调试用的名字，官方的类名。
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Float => "FloatGoal",
            Self::EndermanGaze(_) => "EndermanLookForPlayerGoal",
            Self::EndermanFreeze => "EndermanFreezeWhenLookedAt",
            Self::EndermanBlock { place: true } => "EndermanLeaveBlockGoal",
            Self::EndermanBlock { place: false } => "EndermanTakeBlockGoal",
            Self::ClimbOnTopOfPowderSnow => "ClimbOnTopOfPowderSnowGoal",
            Self::RabbitRaid(_) => "RaidGardenGoal",
            Self::Avoid(_) => "AvoidEntityGoal",
            Self::Panic { .. } => "PanicGoal",
            Self::Breed { .. } => "BreedGoal",
            Self::Tempt { .. } => "TemptGoal",
            Self::OcelotAttack { .. } => "OcelotAttackGoal",
            Self::FollowParent { .. } => "FollowParentGoal",
            Self::Stroll { probability, .. } if *probability < 0.0 => "RandomStrollGoal",
            Self::Stroll { .. } => "WaterAvoidingRandomStrollGoal",
            Self::LookAtPlayer { .. } | Self::LookAtMob { .. } => "LookAtPlayerGoal",
            Self::TradeWithPlayer => "TradeWithPlayerGoal",
            Self::LookAtTradingPlayer { .. } => "LookAtTradingPlayerGoal",
            Self::Interact { .. } => "InteractGoal",
            Self::WanderToPosition { .. } => "WanderToPositionGoal",
            Self::GuardianAttack => "GuardianAttackGoal",
            Self::MoveTowardsRestriction { .. } => "MoveTowardsRestrictionGoal",
            Self::RandomLookAround { .. } => "RandomLookAroundGoal",
            Self::ResetUniversalAnger { .. } => "ResetUniversalAngerTargetGoal",
            Self::Unavailable(name) => name,
            Self::SkeletonTrap => "SkeletonTrapGoal",
            Self::MoveTowardsTarget { .. } => "MoveTowardsTargetGoal",
            Self::GolemStroll { .. } => "GolemRandomStrollInVillageGoal",
            Self::GolemBackToVillage { .. } => "MoveBackToVillageGoal",
            Self::OfferFlower { .. } => "OfferFlowerGoal",
            Self::DefendVillageTarget { .. } => "DefendVillageTargetGoal",
            Self::MeleeAttack { class, .. } => class,
            Self::Swell { .. } => "SwellGoal",
            Self::Fox(goal) => goal.name(),
            Self::Phantom(goal) => goal.name(),
            Self::Shulker(goal) => goal.name(),
            Self::Tame(goal) => goal.name(),
            Self::Wolf(goal) => goal.name(),
            Self::Raider(goal) => goal.name(),
            Self::Evoker(goal) => goal.name(),
            Self::Vex(goal) => goal.name(),
            Self::Blaze(goal) => goal.name(),
            Self::Ghast(goal) => goal.name(),
            Self::Illusioner(goal) => goal.name(),
            Self::Dolphin(goal) => goal.name(),
            Self::Cat(goal) => goal.name(),
            Self::Strider(goal) => goal.name(),
            Self::Parrot(goal) => goal.name(),
            Self::Bee(goal) => goal.name(),
            Self::LeapAtTarget { .. } => "LeapAtTargetGoal",
            Self::Bow(_) => "RangedBowAttackGoal",
            Self::HurtByTarget { .. } => "HurtByTargetGoal",
            Self::NearestAttackableTarget {
                kind: TargetType::Wolf,
                ..
            } => "LlamaAttackWolfGoal",
            Self::NearestAttackableTarget { .. } => "NearestAttackableTargetGoal",
            Self::RestrictSun => "RestrictSunGoal",
            Self::FleeSun { .. } => "FleeSunGoal",
            Self::BreakDoor => "BreakDoorGoal",
            Self::TurtleEgg { .. } => "ZombieAttackTurtleEggGoal",
            Self::RandomStand { .. } => "RandomStandGoal",
            Self::MoveThroughVillage(_) => "MoveThroughVillageGoal",
            Self::SpearUse(_) => "SpearUseGoal",
            Self::LlamaCaravan(_) => "LlamaFollowCaravanGoal",
            Self::RunAroundLikeCrazy { .. } => "RunAroundLikeCrazyGoal",
            Self::RangedAttack { .. } => "RangedAttackGoal",
            Self::DrownedTridentAttack { .. } => "DrownedTridentAttackGoal",
            Self::LlamaHurtByTarget { .. } => "LlamaHurtByTargetGoal",
            Self::TraderLlamaDefendWanderingTrader { .. } => "TraderLlamaDefendWanderingTraderGoal",
            Self::UseItem { .. } => "UseItemGoal",
            Self::EatBlock { .. } => "EatBlockGoal",
            Self::CubeFloat => "CubeMobFloatGoal",
            Self::CubeAttack { .. } => "CubeMobAttackGoal",
            Self::CubeRandomDirection { .. } => "CubeMobRandomDirectionGoal",
            Self::CubeKeepJumping => "CubeMobKeepOnJumpingGoal",
            Self::SulfurCubeTempt { .. } => "SulfurCubeTemptGoal",
            Self::SulfurCubeSearchForItems { .. } => "SulfurCubeSearchForItemsGoal",
            Self::HappyGhastFloat => "HappyGhastFloatGoal",
            Self::HappyGhastTempt { .. } => "ForNonPathfinders",
            Self::HappyGhastFloatAround { .. } => "RandomFloatAroundGoal",
            Self::DrownedGoToWater { .. } => "DrownedGoToWaterGoal",
            Self::DrownedSwimUp { .. } => "DrownedSwimUpGoal",
            Self::DrownedGoToBeach { .. } => "DrownedGoToBeachGoal",
            Self::RandomStroll { .. } => "RandomStrollGoal",
            Self::WitchHealRaiders { .. } => "NearestHealableRaiderTargetGoal",
            Self::SilverfishWakeFriends { .. } => "SilverfishWakeUpFriendsGoal",
            Self::SilverfishMergeWithStone { .. } => "SilverfishMergeWithStoneGoal",
            Self::WitchRangedAttack { .. } | Self::SnowGolemRangedAttack { .. } => {
                "RangedAttackGoal"
            }
            Self::PandaSit => "PandaSitGoal",
            Self::PandaLieOnBack => "PandaLieOnBackGoal",
            Self::PandaSneeze => "PandaSneezeGoal",
            Self::PandaRoll => "PandaRollGoal",
            Self::AvoidEntity { .. } => "PandaAvoidGoal",
            Self::SquidRandomMovement => "SquidRandomMovementGoal",
            Self::SquidFlee { .. } => "SquidFleeGoal",
            Self::Swim { .. } => "RandomSwimmingGoal",
            Self::PufferfishPuff => "PufferfishPuffGoal",
            Self::FollowFlock { .. } => "FollowFlockLeaderGoal",
            Self::TurtleLayEgg { .. } => "TurtleLayEggGoal",
            Self::TurtleGoHome { .. } => "TurtleGoHomeGoal",
            Self::TurtleGoToWater { .. } => "TurtleGoToWaterGoal",
            Self::TurtleTravel { .. } => "TurtleTravelGoal",
            Self::WitherDoNothing => "WitherDoNothingGoal",
            Self::WitherRangedAttack { .. } => "RangedAttackGoal",
            Self::WitherRandomFlying { .. } => "WaterAvoidingRandomFlyingGoal",
        }
    }

    /// 官方类名。熊猫的若干目标是内部子类，名字按种类换。
    ///
    /// The vanilla class name. Several panda goals are inner subclasses whose names
    /// depend on the mob kind.
    pub fn name_for(&self, mob_type: super::MobType) -> &'static str {
        use super::MobType;
        if mob_type == MobType::Shulker {
            return match self {
                Self::NearestAttackableTarget {
                    kind: TargetType::Player,
                    ..
                } => "ShulkerNearestAttackGoal",
                Self::NearestAttackableTarget {
                    kind: TargetType::ShulkerDefense,
                    ..
                } => "ShulkerDefenseAttackGoal",
                _ => self.name(),
            };
        }
        if mob_type == MobType::Panda {
            return match self {
                Self::Panic { .. } => "PandaPanicGoal",
                Self::Breed { .. } => "PandaBreedGoal",
                Self::MeleeAttack { .. } => "PandaAttackGoal",
                Self::LookAtPlayer { .. } => "PandaLookAtPlayerGoal",
                Self::HurtByTarget { .. } => "PandaHurtByTargetGoal",
                _ => self.name(),
            };
        }
        self.name()
    }
}

/// `WrappedGoal`。
#[derive(Debug, Clone, PartialEq)]
pub struct WrappedGoal {
    pub priority: i32,
    pub running: bool,
    pub goal: Goal,
}

/// `GoalSelector`。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GoalSelector {
    pub goals: Vec<WrappedGoal>,
    /// 官方 `Goal.setFlags` 的覆盖（按目标下标）；空表示用 `Goal::flags()`。
    /// 守卫者注册时把 `RandomStrollGoal` 的标志位从 MOVE 覆盖成 MOVE|LOOK，
    /// 这样不会改动其它生物的 `Stroll`。
    ///
    /// Overrides for vanilla `Goal.setFlags` (by goal index); empty means use
    /// `Goal::flags()`. Guardians override the `RandomStrollGoal` flags from MOVE
    /// to MOVE|LOOK without touching other mobs' `Stroll`.
    flag_overrides: Vec<Option<&'static [Flag]>>,
    locked: [Option<usize>; 4],
    disabled: [bool; 4],
}

impl GoalSelector {
    /// 官方 `Goal.setFlags(...)`：只覆盖这一个目标的标志位。
    ///
    /// Vanilla `Goal.setFlags(...)`: override the flags of this one goal.
    pub fn set_flags(&mut self, index: usize, flags: &'static [Flag]) {
        self.flag_overrides.resize(self.goals.len(), None);
        self.flag_overrides[index] = Some(flags);
    }

    /// 读一个目标真正生效的标志位。
    ///
    /// The flags that actually apply to a goal.
    pub(crate) fn flags(&self, index: usize) -> &'static [Flag] {
        self.flag_overrides
            .get(index)
            .and_then(|override_| *override_)
            .unwrap_or_else(|| self.goals[index].goal.flags())
    }

    /// 按 `(优先级, 目标)` 建一个选择器，调用顺序就是官方的 `addGoal` 顺序。
    ///
    /// Builds a selector from `(priority, goal)` pairs in vanilla `addGoal` order.
    pub(super) fn from_ordered_pairs(goals: Vec<(i32, Goal)>) -> Self {
        Self {
            goals: goals
                .into_iter()
                .map(|(priority, goal)| WrappedGoal {
                    priority,
                    running: false,
                    goal,
                })
                .collect(),
            ..Self::default()
        }
    }

    /// 按注册顺序给出目标的选择器，别的生物模块用它搭自己的表。
    ///
    /// A selector over goals in registration order, for the per-mob modules.
    pub(super) fn from_goals(goals: Vec<WrappedGoal>) -> Self {
        Self {
            goals,
            ..Self::default()
        }
    }

    /// `AbstractCow.registerGoals`。`FloatGoal` 的构造函数顺手打开导航的浮水。
    pub fn cow(navigation: &mut Navigation) -> Self {
        navigation.flags.can_float = true;
        let goals = vec![
            (0, Goal::Float),
            (
                1,
                Goal::Panic {
                    speed: 2.0,
                    target: Vec3::default(),
                },
            ),
            (
                2,
                Goal::Breed {
                    speed: 1.0,
                    partner: None,
                    love_time: 0,
                },
            ),
            (
                3,
                Goal::Tempt {
                    speed: 1.25,
                    steering_item: false,
                    player: None,
                    calm_down: 0,
                    scare: None,
                },
            ),
            (
                4,
                Goal::FollowParent {
                    speed: 1.25,
                    parent: None,
                    time_to_recalc_path: 0,
                },
            ),
            (
                5,
                Goal::Stroll {
                    speed: 1.0,
                    interval: 120,
                    probability: 0.001,
                    wanted: Vec3::default(),
                    force_trigger: false,
                },
            ),
            (
                6,
                Goal::LookAtPlayer {
                    look_distance: 6.0,
                    probability: 0.02,
                    look_at: None,
                    look_time: 0,
                },
            ),
            (
                7,
                Goal::RandomLookAround {
                    rel_x: 0.0,
                    rel_z: 0.0,
                    look_time: 0,
                },
            ),
        ];
        Self {
            goals: goals
                .into_iter()
                .map(|(priority, goal)| WrappedGoal {
                    priority,
                    running: false,
                    goal,
                })
                .collect(),
            ..Self::default()
        }
    }

    /// `Zombie.registerGoals` + `addBehaviourGoals`。
    /// `GoalSelector.availableGoals` 是 `ObjectLinkedOpenHashSet`：按 `addGoal`
    /// 的调用顺序迭代，不按优先级排。官方字节码里 `registerGoals` 先注册
    /// `(4, ZombieAttackTurtleEggGoal)`、`(8, LookAtPlayerGoal)`、
    /// `(8, RandomLookAroundGoal)`，随后 `addBehaviourGoals` 依次注册
    /// `(2, SpearUseGoal)`、`(3, ZombieAttackGoal)`、
    /// `(6, MoveThroughVillageGoal)`、`(7, WaterAvoidingRandomStrollGoal)`。
    /// 近战第一次启动前，LOOK 还没被锁住，两个看的目标先各取一次 `nextFloat`；
    /// 按优先级排序会让近战先锁 LOOK，随机源少两次取数。
    /// `BreakDoorGoal(1)` 只在 `setCanBreakDoors(true)` 时追加到末尾。
    pub fn zombie(_navigation: &mut Navigation) -> Self {
        let wrap = |priority, goal| WrappedGoal {
            priority,
            running: false,
            goal,
        };
        let turtle_egg = wrap(4, Goal::TurtleEgg { speed: 1.0 });
        let look = wrap(
            8,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        );
        let look_around = wrap(
            8,
            Goal::RandomLookAround {
                rel_x: 0.0,
                rel_z: 0.0,
                look_time: 0,
            },
        );
        let goals = vec![
            turtle_egg,
            look,
            look_around,
            wrap(2, Goal::SpearUse(Default::default())),
            wrap(3, melee_attack(1.0, false, "ZombieAttackGoal")),
            wrap(6, Goal::MoveThroughVillage(Default::default())),
            wrap(
                7,
                Goal::Stroll {
                    speed: 1.0,
                    interval: 120,
                    probability: 0.001,
                    wanted: Vec3::default(),
                    force_trigger: false,
                },
            ),
        ];
        Self {
            goals,
            ..Self::default()
        }
    }

    /// AbstractSkeleton.registerGoals：按注册顺序而非优先级排序。
    ///
    /// AbstractSkeleton.registerGoals uses insertion order, not sorted priority.
    pub(crate) fn skeleton() -> Self {
        Self {
            goals: [
                (2, Goal::RestrictSun),
                (
                    3,
                    Goal::FleeSun {
                        speed: 1.0,
                        wanted: Vec3::default(),
                    },
                ),
                (
                    3,
                    Goal::Avoid(super::avoid::AvoidEntity::new(
                        super::avoid::AvoidClass::Wolf,
                        6.0,
                        1.0,
                        1.2,
                    )),
                ),
                (
                    5,
                    Goal::Stroll {
                        speed: 1.0,
                        interval: 120,
                        probability: 0.001,
                        wanted: Vec3::default(),
                        force_trigger: false,
                    },
                ),
                (
                    6,
                    Goal::LookAtPlayer {
                        look_distance: 8.0,
                        probability: 0.02,
                        look_at: None,
                        look_time: 0,
                    },
                ),
                (
                    6,
                    Goal::RandomLookAround {
                        rel_x: 0.0,
                        rel_z: 0.0,
                        look_time: 0,
                    },
                ),
                (4, Self::skeleton_melee()),
            ]
            .into_iter()
            .map(|(priority, goal)| WrappedGoal {
                priority,
                goal,
                running: false,
            })
            .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn rebase_clock(&mut self, delta: i64) {
        for goal in &mut self.goals {
            match &mut goal.goal {
                Goal::MeleeAttack {
                    last_can_use_check, ..
                } => {
                    *last_can_use_check = last_can_use_check.saturating_add(delta);
                }
                Goal::Bee(
                    super::bee_goals::BeeGoal::ValidateHive {
                        last_validate_tick, ..
                    }
                    | super::bee_goals::BeeGoal::ValidateFlower {
                        last_validate_tick, ..
                    },
                ) if *last_validate_tick >= 0 => {
                    *last_validate_tick = last_validate_tick.saturating_add(delta);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn skeleton_targets() -> Self {
        let mut selector = Self::zombie_targets();
        selector.goals.remove(2);
        selector.goals[3].priority = 3;
        selector
    }

    fn skeleton_melee() -> Goal {
        melee_attack(1.2, false, "MeleeAttackGoal")
    }

    /// `setItemSlot` → `AbstractSkeleton.onEquipItem` → `reassessWeaponGoal`：近战和弓两个
    /// 目标都 `removeGoal`（正在跑的先 `stop`，放掉占着的标志位），再按手里有没有弓把对应的
    /// 那一个加回末尾（官方复用同一个目标对象，所以没换种类时目标内部状态留着）。每刻开头的
    /// [`Self::reassess_skeleton_weapon`] 只在弓的有无变了时才动；装备真被换掉（死亡掉落）时
    /// 走这里。
    ///
    /// `setItemSlot` → `AbstractSkeleton.onEquipItem` → `reassessWeaponGoal`: both the melee
    /// and bow goals are `removeGoal`-ed (a running one is stopped first, releasing its
    /// flags), then the one matching the hands is re-added at the end (vanilla reuses the
    /// same goal object, so an unchanged kind keeps its inner state). The per-tick
    /// [`Self::reassess_skeleton_weapon`] only acts when the bow appears or disappears; a real
    /// equipment change (a death drop) goes through here.
    pub(crate) fn reset_skeleton_weapon(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) {
        let Some(index) = self.goals.len().checked_sub(1) else {
            return;
        };
        self.stop(index, me, mob, ctx);
        for holder in &mut self.locked {
            if *holder == Some(index) {
                *holder = None;
            }
        }
        self.reassess_skeleton_weapon(me, mob, ctx);
    }

    pub(crate) fn reassess_skeleton_weapon(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) {
        let index = self.goals.len() - 1;
        let has_bow = super::skeleton::bow_slot(mob).is_some();
        if has_bow == matches!(self.goals[index].goal, Goal::Bow(_)) {
            return;
        }
        self.stop(index, me, mob, ctx);
        for holder in &mut self.locked {
            if *holder == Some(index) {
                *holder = None;
            }
        }
        self.goals[index].goal = if has_bow {
            Goal::Bow(super::skeleton::BowGoal::for_kind(
                mob.mob_type,
                ctx.blocks().difficulty(),
            ))
        } else {
            Self::skeleton_melee()
        };
    }

    /// `Zombie.addBehaviourGoals` 里的 `targetSelector`。四个目标的间隔都是
    /// `reducedTickDelay(10)`；村民目标 `mustSee=false`，其余为真。
    ///
    /// The `targetSelector` in `Zombie.addBehaviourGoals`. All four goals use
    /// `reducedTickDelay(10)`; the villager goal has `mustSee=false`, the others `true`.
    pub fn zombie_targets() -> Self {
        let wrap = |priority, goal| WrappedGoal {
            priority,
            running: false,
            goal,
        };
        Self {
            goals: vec![
                wrap(
                    1,
                    Goal::HurtByTarget {
                        timestamp: -1,
                        unseen_ticks: 0,
                    },
                ),
                wrap(2, Goal::nearest_target(TargetType::Player)),
                wrap(3, Goal::nearest_target_without_sight(TargetType::Villager)),
                wrap(3, Goal::nearest_target(TargetType::IronGolem)),
                // `Turtle.BABY_ON_LAND_SELECTOR`；`mustSee=true`。
                // `Turtle.BABY_ON_LAND_SELECTOR`, with `mustSee=true`.
                wrap(5, Goal::nearest_target(TargetType::BabyTurtleOnLand)),
            ],
            ..Self::default()
        }
    }

    /// `setCanBreakDoors(true)` 时官方在优先级 1 追加 `BreakDoorGoal`。
    /// `ObjectLinkedOpenHashSet` 的新元素排在末尾，移除后再加仍排在末尾。
    pub fn insert_break_door(&mut self) {
        if self
            .goals
            .iter()
            .any(|wrapped| matches!(wrapped.goal, Goal::BreakDoor))
        {
            return;
        }
        self.goals.push(WrappedGoal {
            priority: 1,
            running: false,
            goal: Goal::BreakDoor,
        });
    }

    /// `GoalSelector.removeAllGoals`：删掉匹配的目标，并同步清掉或平移 `locked` 下标。
    ///
    /// `GoalSelector.removeAllGoals`: drop matching goals and update `locked` indices.
    pub(super) fn remove_goals(&mut self, predicate: impl Fn(&Goal) -> bool) {
        let mut new_indices = Vec::with_capacity(self.goals.len());
        let mut next = 0usize;
        let mut kept = Vec::with_capacity(self.goals.len());
        for wrapped in self.goals.drain(..) {
            if predicate(&wrapped.goal) {
                new_indices.push(None);
            } else {
                new_indices.push(Some(next));
                next += 1;
                kept.push(wrapped);
            }
        }
        self.goals = kept;
        for slot in &mut self.locked {
            *slot = slot.and_then(|index| new_indices.get(index).copied().flatten());
        }
    }

    /// `GoalSelector.removeAllGoals(predicate)`：谓词恒真时清掉所有目标，
    /// 同时释放三面标志位锁。`SulfurCube.collectEquipmentChanges` 装上方块时用。
    pub fn clear_running(&mut self) {
        for wrapped in &mut self.goals {
            wrapped.running = false;
        }
        self.locked = [None; 4];
        self.goals.clear();
    }

    /// 对拍的改坏确认用：把目标按优先级排序（官方按注册顺序）。
    #[cfg(feature = "oracle-samples")]
    pub fn sort_by_priority_for_oracle(&mut self) {
        self.goals.sort_by_key(|wrapped| wrapped.priority);
    }

    /// 对拍的改坏确认用：去掉全部 `AvoidEntityGoal`（苦力怕就不怕猫了）。
    #[cfg(feature = "oracle-samples")]
    pub fn remove_avoid_goals_for_oracle(&mut self) {
        self.remove_goals(|goal| matches!(goal, Goal::Avoid(_)));
    }

    /// `setControlFlag`。
    pub fn set_control_flag(&mut self, flag: Flag, enabled: bool) {
        self.disabled[flag as usize] = !enabled;
    }

    /// 正在跑的目标的官方类名：兔子和狐狸的几个目标是子类，名字按生物种类换。
    ///
    /// The vanilla class names of the running goals; a few rabbit and fox goals
    /// are subclasses, renamed by mob type.
    pub fn running_class_names(&self, kind: super::MobType) -> Vec<&'static str> {
        self.running_names(kind)
            .into_iter()
            .map(|name| subclass_name(kind, name))
            .collect()
    }

    /// 正在跑的目标名，按加入顺序。对拍用。
    pub fn running_names(&self, mob_type: super::MobType) -> Vec<&'static str> {
        self.goals
            .iter()
            .filter(|wrapped| wrapped.running)
            .map(|wrapped| wrapped.goal.name_for(mob_type))
            .collect()
    }

    /// 正在跑的目标的官方类名：兔子和狐狸的几个目标是子类，名字按生物种类换。
    /// 别的目标自带 `class`（如溺尸的近战目标是 `Drowned.DrownedAttackGoal`）。
    ///
    /// The vanilla class names of the running goals: a few rabbit and fox goals are
    /// subclasses renamed by mob type; other goals carry their own `class` (the
    /// drowned's melee goal is `Drowned.DrownedAttackGoal`).
    pub fn running_names_of(&self, mob: &Mob) -> Vec<&'static str> {
        self.running_class_names(mob.mob_type)
    }

    pub fn is_panicking(&self) -> bool {
        self.goals
            .iter()
            .any(|wrapped| wrapped.running && matches!(wrapped.goal, Goal::Panic { .. }))
    }

    fn contains_disabled(&self, index: usize) -> bool {
        self.flags(index)
            .iter()
            .any(|flag| self.disabled[*flag as usize])
    }

    fn can_replace_all(&self, index: usize) -> bool {
        let priority = self.goals[index].priority;
        self.flags(index).iter().all(|flag| {
            // `NO_GOAL` 的优先级是 `Integer.MAX_VALUE`。
            // `WrappedGoal.canBeReplacedBy`：占着的目标可打断、而且优先级更低。
            // `WrappedGoal.canBeReplacedBy`: the holder is interruptable and lower priority.
            self.locked[*flag as usize].is_none_or(|holder| {
                self.goals[holder].goal.interruptable() && priority < self.goals[holder].priority
            })
        })
    }

    fn stop(&mut self, index: usize, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        if !self.goals[index].running {
            return;
        }
        self.goals[index].running = false;
        stop_goal(&mut self.goals[index].goal, me, mob, ctx);
    }

    /// `GoalSelector.tick`。
    pub fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        for index in 0..self.goals.len() {
            if self.goals[index].running
                && (self.contains_disabled(index)
                    || !can_continue(&mut self.goals[index].goal, me, mob, ctx))
            {
                self.stop(index, me, mob, ctx);
            }
        }
        for slot in &mut self.locked {
            if let Some(holder) = *slot
                && !self.goals[holder].running
            {
                *slot = None;
            }
        }
        for index in 0..self.goals.len() {
            if self.goals[index].running
                || self.contains_disabled(index)
                || !self.can_replace_all(index)
                || !can_use(&mut self.goals[index].goal, me, mob, ctx)
            {
                continue;
            }
            // `flags` 是 `&'static [Flag]`，不借用 self，循环里才能可变借用 self。
            // `flags` is `&'static [Flag]`, so the loop body may mutably borrow self.
            let flags = self.flags(index);
            for &flag in flags {
                if let Some(old) = self.locked[flag as usize] {
                    self.stop(old, me, mob, ctx);
                }
                self.locked[flag as usize] = Some(index);
            }
            self.goals[index].running = true;
            start_goal(&mut self.goals[index].goal, me, mob, ctx);
        }
        self.tick_running(true, me, mob, ctx);
    }

    /// `tickRunningGoals`。
    pub fn tick_running(
        &mut self,
        all: bool,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) {
        for wrapped in &mut self.goals {
            if wrapped.running && (all || wrapped.goal.every_tick()) {
                tick_goal(&mut wrapped.goal, me, mob, ctx);
            }
        }
    }
}

/// `MeleeAttackGoal(mob, speed, followingTargetEvenIfNotSeen)` 及其子类。
///
/// `MeleeAttackGoal(mob, speed, followingTargetEvenIfNotSeen)` and subclasses.
pub(super) const fn melee_attack(speed: f64, track_target: bool, class: &'static str) -> Goal {
    Goal::MeleeAttack {
        speed,
        ticks_until_next_attack: 0,
        ticks_until_path_recalc: 0,
        pathed_target: Vec3::new(0.0, 0.0, 0.0),
        raise_arm_ticks: 0,
        last_can_use_check: 0,
        start_path: None,
        track_target,
        class,
    }
}

/// 兔子和狐狸把几个通用目标包成内部子类；对拍按官方的子类名比较。
///
/// Rabbits and foxes wrap a few shared goals in inner subclasses; the oracle
/// compares the subclass names.
pub fn subclass_name(kind: super::MobType, name: &'static str) -> &'static str {
    use super::MobType::{Cat, Fox, Ocelot, Parrot, Rabbit, Tadpole, Turtle, Wolf};
    match (kind, name) {
        // `AbstractFish.FishSwimGoal`。
        (Tadpole, "RandomSwimmingGoal") => "FishSwimGoal",
        (kind, "RandomSwimmingGoal") if super::fish::is_fish(kind) => "FishSwimGoal",
        (Turtle, "PanicGoal") => "TurtlePanicGoal",
        (Turtle, "BreedGoal") => "TurtleBreedGoal",
        (Turtle, "RandomStrollGoal") => "TurtleRandomStrollGoal",
        (Wolf | Cat | Parrot, "PanicGoal") => "TamableAnimalPanicGoal",
        (Rabbit, "PanicGoal") => "RabbitPanicGoal",
        (Rabbit, "AvoidEntityGoal") => "RabbitAvoidEntityGoal",
        (Fox, "PanicGoal") => "FoxPanicGoal",
        (Fox, "BreedGoal") => "FoxBreedGoal",
        (Fox, "FollowParentGoal") => "FoxFollowParentGoal",
        (Fox, "LookAtPlayerGoal") => "FoxLookAtPlayerGoal",
        (Ocelot, "TemptGoal") => "OcelotTemptGoal",
        (Ocelot, "AvoidEntityGoal") => "OcelotAvoidEntityGoal",
        (Cat, "AvoidEntityGoal") => "CatAvoidEntityGoal",
        _ => name,
    }
}

/// `EatBlockGoal.canUse`：先 `nextInt(adjustedTickDelay(幼年 50 / 成年 1000))`，再看脚下能吃的植物或下面的草方块。
///
/// `EatBlockGoal.canUse`: one `nextInt` gate (50 for babies, 1000 for adults, halved), then an
/// edible plant at the feet or a grass block below.
fn eat_block_can_use(me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    let bound = adjusted_tick_delay(false, if mob.is_baby() { 50 } else { 1000 });
    if me.random.next_int_bounded(bound) != 0 {
        return false;
    }
    let pos = me.block_position();
    let view = ctx.blocks();
    view.block_state(pos)
        .is_tagged(mc_bamboo_data::tags::block_tags::EDIBLE_FOR_SHEEP)
        || view.block_state(pos.below()).is(blocks::GRASS_BLOCK)
}

/// `EatBlockGoal.tick`：倒计时到 `adjustedTickDelay(4)` 时吃。改方块交给命令，羊自己的 `ate` 当场做。
///
/// `EatBlockGoal.tick`: eat when the countdown hits `adjustedTickDelay(4)`. The block change is a
/// command; the sheep's own `ate` happens here.
fn eat_block_tick(eat_tick: &mut i32, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    *eat_tick = (*eat_tick - 1).max(0);
    if *eat_tick != adjusted_tick_delay(false, 4) {
        return;
    }
    let pos = me.block_position();
    let view = ctx.blocks();
    let griefing = view.block_game_rules().mob_griefing;
    let target = if view
        .block_state(pos)
        .is_tagged(mc_bamboo_data::tags::block_tags::EDIBLE_FOR_SHEEP)
    {
        Some((pos, false))
    } else if view.block_state(pos.below()).is(blocks::GRASS_BLOCK) {
        Some((pos.below(), true))
    } else {
        None
    };
    let Some((pos, grass_below)) = target else {
        return;
    };
    if griefing {
        ctx.emit(
            crate::entity::ctx::Command::EatBlock { pos, grass_below },
            me,
        );
    }
    // `Sheep.ate` → `Mob.ate`：先 `gameEvent(EAT)`，来源是自己、在自己的位置，再清剪毛和长大。
    // `Sheep.ate` → `Mob.ate`: `gameEvent(EAT)` from this sheep at its position first, then
    // the wool regrows and a lamb ages up.
    living::own_game_event(me, ctx, crate::game_event::GameEvent::Eat);
    super::sheep::ate(me, mob);
}

/// `SwellGoal.canUse`：已经在膨胀，或者目标活着且不到 3 格。
///
/// `SwellGoal.canUse`: already swelling, or a live target closer than 3 blocks.
fn swell_can_use(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    mob.creeper.swell_dir > 0
        || combat_target(me, mob, ctx)
            .is_some_and(|target| me.position.distance_to_sqr(target.position) < 9.0)
}

/// `SwellGoal.tick`：记住的目标没了、超过 7 格或看不见就收缩，否则膨胀。
/// 记住的目标按原始引用查（只看死活），不走 `getTarget()` 的可攻击过滤。
///
/// `SwellGoal.tick`: shrink when the remembered target is gone, beyond 7 blocks or out
/// of sight, otherwise swell. The remembered target is a raw reference (alive or not),
/// not filtered like `getTarget()`.
fn swell_tick(target: Option<EntityUid>, me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let seen = target
        .and_then(|uid| raw_target(ctx, uid))
        .is_some_and(|(uid, position, eye)| {
            me.position.distance_to_sqr(position) <= 49.0
                && living::has_line_of_sight(me, mob, ctx.blocks(), uid, eye)
        });
    mob.creeper.swell_dir = if seen { 1 } else { -1 };
}

/// 按 uid 找一个生物或玩家的位置和眼睛位置（不管死活，给 `OcelotAttackGoal.tick` 用）。
///
/// Position and eye position of a mob or player by uid regardless of alive state
/// (used by `OcelotAttackGoal.tick`).
pub(super) fn entity_look_target(
    ctx: &dyn EntityCtx,
    uid: EntityUid,
) -> Option<(EntityUid, Vec3, Vec3)> {
    if let Some(player) = player_by_uid(ctx.blocks(), uid) {
        return Some((uid, player.position, player.eye_position()));
    }
    let other = ctx.other(uid)?;
    let KindPublic::Mob(target) = &other.kind else {
        return None;
    };
    let (_, _, eye) = target.mob_type.dimensions(target.baby);
    let eye = Vec3::new(
        other.position.x,
        other.position.y + f64::from(eye),
        other.position.z,
    );
    Some((uid, other.position, eye))
}

/// 按 uid 找一个还活着的玩家或生物：（uid，位置，眼睛位置）。
///
/// A living player or mob by uid: (uid, position, eye position).
fn raw_target(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<(EntityUid, Vec3, Vec3)> {
    if let Some(player) = player_by_uid(ctx.blocks(), uid) {
        return player
            .alive
            .then(|| (uid, player.position, player.eye_position()));
    }
    let other = ctx.other(uid)?;
    let KindPublic::Mob(target) = &other.kind else {
        return None;
    };
    if !target.is_alive() {
        return None;
    }
    let (_, _, eye) = target.mob_type.dimensions(target.baby);
    let eye = Vec3::new(
        other.position.x,
        other.position.y + f64::from(eye),
        other.position.z,
    );
    Some((uid, other.position, eye))
}

/// `BlockPos.closerToCenterThan`：到方块中心（三个轴都加 0.5）的距离。
pub(crate) fn closer_to_center_than(pos: BlockPos, at: Vec3, distance: f64) -> bool {
    let dx = f64::from(pos.x) + 0.5 - at.x;
    let dy = f64::from(pos.y) + 0.5 - at.y;
    let dz = f64::from(pos.z) + 0.5 - at.z;
    dx * dx + dy * dy + dz * dz < distance * distance
}

/// `NearestAttackableTargetGoal<LivingEntity>` 的 `findTarget`（Johnny 彩蛋）：
/// 跟随距离内、看得见、能打的最近一个活体，玩家和生物一起排。
///
/// `NearestAttackableTargetGoal<LivingEntity>.findTarget` (the Johnny easter egg):
/// the nearest visible, attackable living entity within follow range, players and
/// mobs ranked together.
pub(crate) fn nearest_attackable_any(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
) -> Option<crate::entity::EntityUid> {
    if ctx.blocks().difficulty() == 0 {
        return None;
    }
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
    let area = me.bounding_box().inflate(range, range, range);
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let limit = mth::java_max(range, 2.0);
    let mut best = -1.0_f64;
    let mut found = None;
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed || other.uid == me.id {
            return;
        }
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        if !public.is_alive() {
            return;
        }
        if me.position.distance_to_sqr(other.position) > limit * limit {
            return;
        }
        let (_, _, target_eye_h) = public.mob_type.dimensions(public.baby);
        let target_eye = Vec3::new(
            other.position.x,
            other.position.y + f64::from(target_eye_h),
            other.position.z,
        );
        if !living::has_line_of_sight(me, mob, ctx.blocks(), other.uid, target_eye) {
            return;
        }
        let distance = other.position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(other.uid);
        }
    });
    let mut players = Vec::new();
    ctx.blocks()
        .for_each_player(&mut |player| players.push(*player));
    for player in players {
        if !targeting_test(me, mob, ctx.blocks(), &player, range, true, true) {
            continue;
        }
        let distance = player.position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(player.uid);
        }
    }
    found
}

/// `Goal.reducedTickDelay`。
pub(crate) const fn reduced_tick_delay(ticks: i32) -> i32 {
    mth::positive_ceil_div(ticks, 2)
}

/// `WitherBoss.LIVING_ENTITY_SELECTOR`：`!is(WITHER_FRIENDS) && attackable()`。
/// 生物和玩家一起按到眼睛位置的距离排名，选最近的。
///
/// `WitherBoss.LIVING_ENTITY_SELECTOR`: `!is(WITHER_FRIENDS) && attackable()`.
/// Mobs and players are ranked together by distance to the eye point.
fn nearest_wither_prey(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    let mob_uid = nearest_mob_target(me, mob, ctx, |kind| !super::wither::is_wither_friend(kind));
    let player_uid = nearest_attackable(me, mob, ctx, TargetType::WitherPrey);
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let distance = |uid| {
        target_view(ctx, uid).map_or(f64::INFINITY, |(target, _)| {
            target.position.distance_to_sqr(eye)
        })
    };
    match (mob_uid, player_uid) {
        (Some(mob), Some(player)) => {
            if distance(mob) <= distance(player) {
                Some(mob)
            } else {
                Some(player)
            }
        }
        (Some(mob), None) => Some(mob),
        (None, player) => player,
    }
}

/// `WaterAvoidingRandomFlyingGoal.canUse`：照 `RandomStrollGoal.canUse`，但 `getPosition()`
/// 走 `HoverRandomPos` / `AirAndWaterRandomPos`（视线方向找空中落点）。
///
/// `WaterAvoidingRandomFlyingGoal.canUse`: like `RandomStrollGoal.canUse`, but
/// `getPosition()` uses `HoverRandomPos` / `AirAndWaterRandomPos` for an air spot
/// along the view vector.
fn wither_flying_can_use(
    me: &mut Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    interval: i32,
    wanted: &mut Vec3,
    force_trigger: &mut bool,
) -> bool {
    if has_controlling_passenger(me, mob, ctx) {
        return false;
    }
    if !*force_trigger {
        if mob.no_action_time >= 100 {
            return false;
        }
        if me.random.next_int_bounded(reduced_tick_delay(interval)) != 0 {
            return false;
        }
    }
    // `mob.getViewVector(0)` 的 x/z：`xRot` 俯仰、`yRot` 偏航，全部 float 运算。
    // The x/z of `mob.getViewVector(0)`: `xRot` pitch and `yRot` yaw, all float math.
    let pitch = mob.x_rot * 0.017_453_292_f32;
    let yaw = -me.y_rot * 0.017_453_292_f32;
    let cos_pitch = mth::cos(f64::from(pitch));
    let x_dir = f64::from(mth::sin(f64::from(yaw)) * cos_pitch);
    let z_dir = f64::from(mth::cos(f64::from(yaw)) * cos_pitch);
    let view = ctx.blocks();
    let found = hover_random_pos(
        me,
        mob,
        view,
        8,
        7,
        x_dir,
        z_dir,
        std::f64::consts::FRAC_PI_2,
        3,
        1,
    )
    .or_else(|| {
        air_and_water_random_pos(
            me,
            mob,
            view,
            8,
            4,
            -2,
            x_dir,
            z_dir,
            std::f64::consts::FRAC_PI_2,
        )
    });
    match found {
        Some(pos) => {
            *wanted = pos;
            *force_trigger = false;
            true
        }
        None => false,
    }
}

/// `Goal.adjustedTickDelay`：`requiresUpdateEveryTick()` 为真时原样返回，
/// 为假时才折半。
const fn adjusted_tick_delay(every_tick: bool, ticks: i32) -> i32 {
    if every_tick {
        ticks
    } else {
        reduced_tick_delay(ticks)
    }
}

/// `Entity.getLightLevelDependentMagicValue()`：眼睛所在格的亮度换算成 0–1。
/// 主世界环境光为 0，最后一步线性插值等于原值。
///
/// `Entity.getLightLevelDependentMagicValue()` at the eye: 0–1 from the light level.
/// The overworld ambient light is 0, so the closing lerp is the identity.
fn light_dependent_magic(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> f32 {
    let view = ctx.blocks();
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let raw =
        view.max_local_raw_brightness(BlockPos::containing(eye), view.sky_darken()) as f32 / 15.0;
    raw / (4.0 - 3.0 * raw)
}

/// `Guardian.getAttackDuration()`，允许场景级改坏确认覆盖。
///
/// `Guardian.getAttackDuration()` with a scene-level break-self-test override.
fn guardian_attack_duration(mob: &Mob) -> i32 {
    if let Some(override_value) = guardian_attack_duration_override(mob) {
        override_value
    } else {
        super::guardian::attack_duration(mob.mob_type)
    }
}

#[cfg(feature = "oracle-samples")]
fn guardian_attack_duration_override(mob: &Mob) -> Option<i32> {
    (mob.guardian.attack_duration_override != 0).then_some(mob.guardian.attack_duration_override)
}

#[cfg(not(feature = "oracle-samples"))]
const fn guardian_attack_duration_override(_mob: &Mob) -> Option<i32> {
    None
}

fn can_use(goal: &mut Goal, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    match goal {
        Goal::SilverfishWakeFriends { look_for_friends } => *look_for_friends > 0,
        Goal::SilverfishMergeWithStone {
            direction,
            do_merge,
            interval,
            wanted,
            force_trigger,
            ..
        } => {
            *do_merge = false;
            if mob.target.is_some() || !mob.navigation.is_done() {
                return false;
            }
            if ctx.blocks().block_game_rules().mob_griefing
                && me.random.next_int_bounded(reduced_tick_delay(10)) == 0
            {
                *direction = match me.random.next_int_bounded(6) {
                    0 => mc_bamboo_core::Direction::Down,
                    1 => mc_bamboo_core::Direction::Up,
                    2 => mc_bamboo_core::Direction::North,
                    3 => mc_bamboo_core::Direction::South,
                    4 => mc_bamboo_core::Direction::West,
                    _ => mc_bamboo_core::Direction::East,
                };
                let base = BlockPos::containing(Vec3::new(
                    me.position.x,
                    me.position.y + 0.5,
                    me.position.z,
                ))
                .relative(*direction);
                if super::infested::is_compatible_host_block(ctx.blocks().block_state(base)) {
                    *do_merge = true;
                    return true;
                }
            }
            // `RandomStrollGoal.canUse` 的间隔是 10（不是折半后的 5）：
            // 官方向父类传的 10 在 `RandomStrollGoal` 内部又折半一次。
            if !*force_trigger
                && (mob.no_action_time >= 100
                    || me.random.next_int_bounded(reduced_tick_delay(*interval)) != 0)
            {
                return false;
            }
            let Some(found) = default_random_pos(me, mob, ctx.blocks(), 10, 7) else {
                return false;
            };
            *wanted = found;
            *force_trigger = false;
            true
        }
        Goal::Bow(_) => {
            super::skeleton::bow_slot(mob).is_some() && combat_target(me, mob, ctx).is_some()
        }
        Goal::Float => float_can_use(me, mob),
        // `HappyGhastFloatGoal.canUse` 多了悬停超时闸门。
        // `HappyGhastFloatGoal.canUse` adds the hover-timeout gate.
        Goal::HappyGhastFloat => super::happy_ghast::float_can_use(me, mob),
        Goal::HappyGhastTempt { player, calm_down } => {
            // `TemptGoal.canUse`：冷静期先减一，再找拿着诱惑物品的最近玩家。
            // `TemptGoal.canUse`: count down the calm-down timer, then find
            // the nearest player holding a tempting item.
            if *calm_down > 0 {
                *calm_down -= 1;
                return false;
            }
            let harnessed = super::happy_ghast::is_wearing_harness(mob);
            *player = nearest_player_holding_tag(
                me,
                mob,
                ctx,
                super::happy_ghast::tempt_item_tag(harnessed),
            );
            player.is_some()
        }
        Goal::HappyGhastFloatAround { .. } => {
            let mover = &mob.mover;
            if !mover.has_wanted() {
                return true;
            }
            let dx = mover.wanted_x - me.position.x;
            let dy = mover.wanted_y - me.position.y;
            let dz = mover.wanted_z - me.position.z;
            let d2 = dx * dx + dy * dy + dz * dz;
            d2 < 1.0 || d2 > 3600.0
        }
        Goal::EndermanGaze(goal) => goal.can_use(me, mob, ctx),
        Goal::EndermanFreeze => super::enderman::freeze_target(me, mob, ctx).is_some(),
        Goal::EndermanBlock { place } => {
            super::enderman::block_can_use(me, mob, ctx.blocks(), *place)
        }
        Goal::ClimbOnTopOfPowderSnow => can_climb_powder_snow(me, mob, ctx.blocks()),
        Goal::RabbitRaid(raid) => raid.can_use(me, mob, ctx.blocks()),
        // `RabbitAvoidEntityGoal`：杀手兔不躲；`OcelotAvoidEntityGoal`：信任的豹猫不躲；
        // `CatAvoidEntityGoal`：驯服的猫不躲。
        // `RabbitAvoidEntityGoal`: the killer bunny never flees; `OcelotAvoidEntityGoal`:
        // trusting ocelots never flee; `CatAvoidEntityGoal`: tamed cats never flee.
        Goal::Avoid(avoid) => {
            !super::rabbit::is_evil(mob)
                && !(mob.mob_type == super::MobType::Ocelot && mob.ocelot.trusting)
                && !(mob.mob_type == super::MobType::Cat && mob.tame.is_tame())
                && avoid.can_use(me, mob, ctx)
        }
        Goal::OcelotAttack { target, .. } => {
            let best = mob.target.filter(|&uid| raw_target(ctx, uid).is_some());
            if best.is_some() {
                *target = best;
            }
            best.is_some()
        }
        Goal::Fox(goal) => goal.can_use(me, mob, ctx),
        Goal::Phantom(goal) => goal.can_use(me, mob, ctx),
        Goal::Shulker(goal) => goal.can_use(me, mob, ctx),
        Goal::Tame(goal) => goal.can_use(me, mob, ctx),
        Goal::Wolf(goal) => goal.can_use(me, mob, ctx),
        Goal::Raider(goal) => goal.can_use(me, mob, ctx),
        Goal::Evoker(goal) => goal.can_use(me, mob, ctx),
        Goal::Vex(goal) => goal.can_use(me, mob, ctx),
        Goal::Blaze(goal) => goal.can_use(me, mob, ctx),
        Goal::Ghast(goal) => goal.can_use(me, mob, ctx),
        Goal::Illusioner(goal) => goal.can_use(me, mob, ctx),
        Goal::Dolphin(goal) => goal.can_use(me, mob, ctx),
        Goal::Cat(goal) => goal.can_use(me, mob, ctx),
        Goal::Strider(goal) => goal.can_use(me, mob, ctx),
        Goal::Parrot(goal) => goal.can_use(me, mob, ctx),
        Goal::Bee(goal) => goal.can_use(me, mob, ctx),
        Goal::LeapAtTarget { .. } => leap_can_use(me, mob, ctx),
        Goal::Panic { target, .. } => {
            // `FoxPanicGoal.shouldPanic`：保护中的狐狸不惊慌。
            // `FoxPanicGoal.shouldPanic`: a defending fox never panics.
            if super::fox::is_defending_fox(mob) || !should_panic(mob, ctx) {
                return false;
            }
            if mob.mob_type == super::MobType::Turtle {
                // `TurtlePanicGoal.canUse`：先找 7 格内的水，找不到再取随机点。
                // `TurtlePanicGoal.canUse`: look for water within seven blocks first.
                if let Some(water) = look_for_water(ctx.blocks(), me.block_position(), 7) {
                    *target = Vec3::new(f64::from(water.x), f64::from(water.y), f64::from(water.z));
                    return true;
                }
                return match default_random_pos(me, mob, ctx.blocks(), 5, 4) {
                    Some(found) => {
                        *target = found;
                        true
                    }
                    None => false,
                };
            }
            if living::is_on_fire(me.remaining_fire_ticks, mob)
                && let Some(water) = look_for_water(ctx.blocks(), me.block_position(), 5)
            {
                *target = Vec3::new(f64::from(water.x), f64::from(water.y), f64::from(water.z));
                return true;
            }
            match default_random_pos(me, mob, ctx.blocks(), 5, 4) {
                Some(found) => {
                    *target = found;
                    true
                }
                None => false,
            }
        }
        Goal::Breed { partner, .. } => {
            if mob.in_love <= 0 {
                return false;
            }
            // `Turtle.TurtleBreedGoal.canUse`：身上有蛋时不求爱。
            // `Turtle.TurtleBreedGoal.canUse`: no breeding while carrying an egg.
            if mob.mob_type == super::MobType::Turtle && !super::turtle::can_fall_in_love(mob) {
                return false;
            }
            *partner = free_partner(me, mob, ctx);
            if partner.is_none() {
                return false;
            }
            // `PandaBreedGoal.canUse`：不乐意时先记下来并在 30 秒内不再试；附近没有竹子就
            // 不繁殖，还要让「看玩家」目标盯着最近的玩家。
            // `PandaBreedGoal.canUse`: an unhappy panda refuses for 30 seconds; with no
            // bamboo nearby it gives up and points its look-at-player goal at the nearest one.
            if mob.mob_type == super::MobType::Panda && !super::panda::breed_can_use(me, mob, ctx) {
                *partner = None;
                return false;
            }
            true
        }
        Goal::Tempt {
            player,
            calm_down,
            steering_item,
            ..
        } => {
            if *calm_down > 0 {
                *calm_down -= 1;
                return false;
            }
            *player = nearest_tempting_player(me, mob, ctx, *steering_item);
            player.is_some()
        }
        Goal::FollowParent { parent, .. } => {
            if mob.age >= 0 || super::fox::is_defending_fox(mob) {
                return false;
            }
            let area = me.bounding_box().inflate(8.0, 4.0, 8.0);
            let mut best = None;
            let mut best_distance = f64::MAX;
            ctx.for_each_other_in(area, &mut |other| {
                let KindPublic::Mob(public) = &other.kind else {
                    return;
                };
                if public.mob_type != mob.mob_type || public.age < 0 {
                    return;
                }
                let distance = me.position.distance_to_sqr(other.position);
                if distance > best_distance {
                    return;
                }
                best_distance = distance;
                best = Some(other.uid);
            });
            if best.is_none() || best_distance < 9.0 {
                return false;
            }
            *parent = best;
            true
        }
        Goal::Stroll {
            interval,
            probability,
            wanted,
            force_trigger,
            ..
        } => {
            // `GuardianAttackGoal.stop` 的 `randomStrollGoal.trigger()`：标记转成
            // `force_trigger`，会一直保留到游走真的启动。
            // `randomStrollGoal.trigger()` from `GuardianAttackGoal.stop`: the flag
            // becomes `force_trigger` and stays until the stroll actually starts.
            if mob.guardian.stroll_triggered {
                *force_trigger = true;
                mob.guardian.stroll_triggered = false;
            }
            // `RandomStrollGoal.canUse` 的第一句：有控制乘客就当场返回，不抽随机数。
            // `RandomStrollGoal.canUse`: a controlling passenger returns early, no draw.
            if has_controlling_passenger(me, mob, ctx) {
                return false;
            }
            // `Turtle.TurtleRandomStrollGoal.canUse`：水里、回家途中、身上有蛋都不逛。
            // `Turtle.TurtleRandomStrollGoal.canUse`: no strolling in water, going home or
            // carrying an egg.
            if mob.mob_type == super::MobType::Turtle
                && (me.in_water || mob.turtle.going_home || mob.turtle.has_egg)
            {
                return false;
            }
            if !*force_trigger {
                if mob.no_action_time >= 100 {
                    return false;
                }
                // 官方 `RandomStrollGoal.canUse` 用 `nextInt(reducedTickDelay(interval))`；
                // 牛和僵尸都用 120，所以是 `nextInt(60)`。
                if me.random.next_int_bounded(reduced_tick_delay(*interval)) != 0 {
                    return false;
                }
            }
            let found = if *probability < 0.0 {
                // `RandomStrollGoal.getPosition`：不看水，也不抽那个 `nextFloat`。
                // `RandomStrollGoal.getPosition`: no water check and no `nextFloat`.
                default_random_pos(me, mob, ctx.blocks(), 10, 7)
            } else if me.in_water {
                land_random_pos(me, mob, ctx.blocks(), 15, 7)
                    .or_else(|| default_random_pos(me, mob, ctx.blocks(), 10, 7))
            } else if me.random.next_float() >= *probability {
                land_random_pos(me, mob, ctx.blocks(), 10, 7)
            } else {
                default_random_pos(me, mob, ctx.blocks(), 10, 7)
            };
            let Some(found) = found else {
                return false;
            };
            *wanted = found;
            *force_trigger = false;
            true
        }
        Goal::Swim {
            interval, wanted, ..
        } => {
            if super::fish::is_schooling(mob.mob_type) && super::fish::is_follower(mob, ctx) {
                return false;
            }
            if mob.no_action_time >= 100 {
                return false;
            }
            if me.random.next_int_bounded(reduced_tick_delay(*interval)) != 0 {
                return false;
            }
            let Some(found) = super::fish::random_swim_pos(me, mob, ctx.blocks()) else {
                return false;
            };
            *wanted = found;
            true
        }
        Goal::PufferfishPuff => super::fish::puff_can_use(me, ctx),
        Goal::FollowFlock { next_start, .. } => {
            super::fish::flock_can_use(next_start, me, mob, ctx)
        }
        Goal::LookAtPlayer {
            probability,
            look_distance,
            look_at,
            ..
        } => {
            if me.random.next_float() >= *probability {
                return false;
            }
            // `PandaLookAtPlayerGoal.canUse`：已有的目标不重找，繁殖目标塞进来的优先。
            // `PandaLookAtPlayerGoal.canUse`: an existing target is kept, and the breeding
            // goal's pick comes first.
            if mob.mob_type == super::MobType::Panda {
                if look_at.is_none() {
                    *look_at =
                        mob.panda.look_at_override.take().or_else(|| {
                            nearest_look_target(me, mob, ctx, f64::from(*look_distance))
                        });
                }
                return mob.panda_can_perform_action(ctx.blocks().is_thundering())
                    && look_at.is_some();
            }
            *look_at = nearest_look_target(me, mob, ctx, f64::from(*look_distance));
            // `FoxLookAtPlayerGoal`：趴倒或者感兴趣时不看人。
            // `FoxLookAtPlayerGoal`: no looking while faceplanted or interested.
            look_at.is_some() && !super::fox::blocks_look(mob)
        }
        Goal::LookAtMob {
            probability,
            look_distance,
            look_at,
            kind,
            ..
        } => {
            if me.random.next_float() >= *probability {
                return false;
            }
            // 官方 `canUse` 无条件按 `lookAtType` 找最近实体（中间给 `getTarget()`
            // 的赋值随后就被覆盖）。
            // Vanilla `canUse` always searches by `lookAtType`; the interim
            // `getTarget()` assignment is overwritten.
            *look_at = nearest_look_mob(me, mob, ctx, f64::from(*look_distance), *kind);
            look_at.is_some()
        }
        Goal::TradeWithPlayer => {
            living::is_alive(me, mob)
                && !me.in_water
                && me.on_ground
                && mob.hurt_time <= 0
                && mob.villager.trading_player.is_some_and(|uid| {
                    player_by_uid(ctx.blocks(), uid)
                        .is_some_and(|p| me.position.distance_to_sqr(p.position) <= 16.0)
                })
        }
        Goal::LookAtTradingPlayer { look_at, .. } => {
            if let Some(uid) = mob.villager.trading_player {
                *look_at = Some(uid);
                true
            } else {
                false
            }
        }
        Goal::Interact {
            probability,
            look_distance,
            look_at,
            ..
        } => {
            if me.random.next_float() >= *probability {
                return false;
            }
            *look_at = nearest_look_target(me, mob, ctx, f64::from(*look_distance));
            look_at.is_some()
        }
        Goal::WanderToPosition { stop_distance, .. } => mob
            .wandering_trader
            .wander_target
            .is_some_and(|target| !closer_to_center_than(target, me.position, *stop_distance)),
        Goal::GuardianAttack => {
            // `GuardianAttackGoal.canUse`：`getTarget() != null && isAlive()`。
            // `GuardianAttackGoal.canUse`: `getTarget() != null && isAlive()`.
            combat_target(me, mob, ctx).is_some()
        }
        Goal::MoveTowardsRestriction { wanted, .. } => {
            // `MoveTowardsRestrictionGoal.canUse`：`isWithinHome()` 时直接返回假；
            // 否则用 `DefaultRandomPos.getPosTowards(mob, 16, 7,
            // Vec3.atBottomCenterOf(getHomePosition()), PI/2)` 找落点。
            // `MoveTowardsRestrictionGoal.canUse`: false when inside the home;
            // otherwise pick a spot with `DefaultRandomPos.getPosTowards(..., PI/2)`.
            if within_home(mob, me.block_position()) {
                return false;
            }
            let Some((home, _)) = mob.home else {
                return false;
            };
            let towards = Vec3::new(
                f64::from(home.x) + 0.5,
                f64::from(home.y),
                f64::from(home.z) + 0.5,
            );
            let Some(pos) = default_random_pos_towards(
                me,
                mob,
                ctx.blocks(),
                16,
                7,
                towards,
                std::f64::consts::FRAC_PI_2 as f32,
            ) else {
                return false;
            };
            *wanted = pos;
            true
        }
        Goal::RandomLookAround { .. } => me.random.next_float() < 0.02,
        // `UseItemGoal.canUse`：流浪商人的两条谓词，互斥；不取随机数。
        // `UseItemGoal.canUse`: the wandering trader's two mutually exclusive
        // predicates; draws nothing.
        Goal::UseItem { kind } => {
            let bright = ctx.blocks().is_bright_outside();
            let invisible = mob.wandering_trader.invisible;
            match kind {
                UseItemKind::Invisibility => !bright && !invisible,
                UseItemKind::Milk => bright && invisible,
            }
        }
        Goal::ResetUniversalAnger { last, .. } => super::neutral::should_reset(mob, ctx, *last),
        Goal::SpearUse(g) => g.can_use(mob),
        Goal::MoveThroughVillage(g) => g.can_use(me, mob, ctx.blocks()),
        Goal::LlamaCaravan(goal) => goal.can_use(me, mob, ctx),
        Goal::Unavailable(_) => false,
        // `SkeletonTrapGoal.canUse`: `level.hasNearbyAlivePlayer(x, y, z, 10)`。
        Goal::SkeletonTrap => {
            mob.mob_type == super::MobType::SkeletonHorse
                && mob.skeleton_horse.as_ref().is_some_and(|state| state.trap)
                && super::skeleton_horse::trap_player_near(me.position, ctx.blocks())
        }
        Goal::MoveTowardsTarget {
            within,
            wanted,
            target,
            ..
        } => super::golem_goals::move_towards_can_use(me, mob, ctx, *within, wanted, target),
        Goal::GolemStroll {
            interval,
            wanted,
            force_trigger,
            ..
        } => super::golem_goals::stroll_can_use(
            me,
            mob,
            ctx,
            *interval,
            wanted,
            force_trigger,
            false,
        ),
        Goal::GolemBackToVillage {
            interval,
            wanted,
            force_trigger,
            ..
        } => {
            super::golem_goals::stroll_can_use(me, mob, ctx, *interval, wanted, force_trigger, true)
        }
        Goal::OfferFlower { entity, .. } => {
            super::golem_goals::offer_flower_can_use(me, mob, ctx, entity)
        }
        Goal::DefendVillageTarget { potential_target } => {
            super::golem_goals::defend_village_can_use(me, mob, ctx, potential_target)
        }
        Goal::Swell { .. } => swell_can_use(me, mob, ctx),
        Goal::RandomStand { next_stand } => {
            super::equine::random_stand_can_use(me, mob, next_stand)
        }
        Goal::RunAroundLikeCrazy { wanted, .. } => {
            super::equine::tame::can_use(me, mob, ctx, wanted)
        }
        Goal::MeleeAttack {
            last_can_use_check,
            start_path,
            ..
        } => {
            // `PandaAttackGoal.canUse`：先要求 `canPerformAction`。
            // `PandaAttackGoal.canUse`: `canPerformAction` comes first.
            if mob.mob_type == super::MobType::Panda
                && !mob.panda_can_perform_action(ctx.blocks().is_thundering())
            {
                return false;
            }
            // `FoxMeleeAttackGoal.canUse`：坐、睡、蹲、趴倒时先短路。
            // `FoxMeleeAttackGoal.canUse` short-circuits first.
            if super::fox::blocks_melee(mob) {
                return false;
            }
            // 官方 `lastCanUseCheck` 初值是 0：第一个满刻（1001）就允许，
            // 之后每 20 刻一次。Bamboo 之前给了一个很大的负数，语义等价，
            // 但 `gameTime - last` 用 long 减法，这里按官方改成初值 0。
            let now = ctx.blocks().game_time();
            // 独立寻路阶段：请求挂着 / 结果刚到时绕开 20 刻的门闸，下一刻就能接着取结果。
            let retrying = mob.navigation.awaiting() || mob.navigation.has_replay();
            if !retrying && now - *last_can_use_check < 20 {
                return false;
            }
            if !retrying {
                *last_can_use_check = now;
            }
            let Some(target) = combat_target(me, mob, ctx) else {
                return false;
            };
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation
                .set_next_action(super::pathfinding::Action::Inspect(
                    super::pathfinding::Use::MeleeStart,
                ));
            *start_path = mob.navigation.create_path(
                ctx.blocks(),
                nav.with_random(&mut me.random),
                BlockPos::containing(target.position),
                0,
            );
            let ok = start_path.is_some() || within_melee_range(me, mob, target, ctx);
            // 反击也能选中白天在岸上的玩家。先走父类的寻路和冷却，再检查目标。
            // Retaliation can select a dry player in daylight. Check after pathfinding and cooldown.
            if mob.mob_type == super::MobType::Drowned {
                ok && super::drowned::ok_target(
                    ctx,
                    Some((target.position, combat_target_in_water(ctx, &target))),
                )
            } else if mob.mob_type == super::MobType::Bee {
                ok && mob.anger.is_angry(now) && !mob.bee.has_stung()
            } else {
                ok
            }
        }
        Goal::HurtByTarget { timestamp, .. } => {
            let last = mob.last_hurt_by_mob;
            let stamp = mob.last_hurt_by_mob_timestamp;
            stamp != *timestamp
                && last.is_some_and(|uid| {
                    if ctx.blocks().block_game_rules().universal_anger
                        && player_by_uid(ctx.blocks(), uid).is_some()
                    {
                        return false;
                    }
                    if mob.mob_type.is_raider() {
                        // `new HurtByTargetGoal(this, Raider.class)`：女巫和掠夺者不报复自己或别的
                        // 袭击者。
                        //
                        // `new HurtByTargetGoal(this, Raider.class)`: witches and pillagers ignore
                        // themselves and other raiders.
                        uid != me.id
                            && !ctx.other(uid).is_some_and(|other| {
                                matches!(
                                    &other.kind,
                                    KindPublic::Mob(other_mob)
                                        if other_mob.mob_type.is_raider()
                                )
                            })
                            && target_by_uid(me, mob, ctx, uid).is_some()
                    } else if mob.mob_type == super::MobType::Shulker {
                        // `new HurtByTargetGoal(this, this.getClass())`：不报复别的潜影贝。
                        //
                        // `new HurtByTargetGoal(this, this.getClass())`: other shulkers are
                        // never retaliated against.
                        !ctx.other(uid).is_some_and(|other| {
                            matches!(
                                &other.kind,
                                KindPublic::Mob(other_mob)
                                    if other_mob.mob_type == super::MobType::Shulker
                            )
                        }) && target_by_uid(me, mob, ctx, uid).is_some()
                    } else {
                        !(mob.mob_type.uses_target_memory()
                            || mob.mob_type == super::MobType::PolarBear)
                            || target_by_uid(me, mob, ctx, uid).is_some()
                    }
                })
        }
        // `HurtByTargetGoal.canUse`：时间戳变了，并且 `canAttack(lastHurtByMob, HURT_BY_TARGETING)`。
        // `HurtByTargetGoal.canUse`: a new timestamp and an attackable last attacker.
        Goal::LlamaHurtByTarget { timestamp, .. } => {
            mob.last_hurt_by_mob_timestamp != *timestamp
                && mob
                    .last_hurt_by_mob
                    .is_some_and(|uid| target_by_uid(me, mob, ctx, uid).is_some())
        }
        // `TraderLlamaDefendWanderingTraderGoal.canUse`：没被拴在流浪商人身上、或
        // 商人没被打过、或时间戳没变、或攻击者打不了，都返回假；不取随机数。
        // `TraderLlamaDefendWanderingTraderGoal.canUse`: false unless leashed to a
        // wandering trader with a fresh, attackable attacker; draws nothing.
        Goal::TraderLlamaDefendWanderingTrader {
            owner_last_hurt_by,
            timestamp,
        } => {
            let mut holder = None;
            if let Some(uid) = leash::leash_holder(mob) {
                ctx.with_other(uid, &mut |public| {
                    if let KindPublic::Mob(holder_mob) = &public.kind
                        && holder_mob.mob_type == super::MobType::WanderingTrader
                    {
                        holder = Some((
                            holder_mob.last_hurt_by_mob,
                            holder_mob.last_hurt_by_mob_timestamp,
                        ));
                    }
                });
            }
            let Some((last_hurt_by, stamp)) = holder else {
                return false;
            };
            *owner_last_hurt_by = last_hurt_by;
            stamp != *timestamp
                && last_hurt_by
                    .and_then(|uid| target_by_uid(me, mob, ctx, uid))
                    .is_some_and(|target| {
                        within_home(mob, BlockPos::containing(target.position))
                            && living::has_line_of_sight(
                                me,
                                mob,
                                ctx.blocks(),
                                target.uid,
                                target.eye_position(),
                            )
                    })
        }
        // `RangedAttackGoal.canUse`：`getTarget()` 不为空且活着，记进自己的字段。
        // `RangedAttackGoal.canUse`: a living `getTarget()`, remembered in the goal.
        Goal::RangedAttack { target, .. } => {
            let alive = mob.target.filter(|&uid| alive_target(ctx, uid).is_some());
            if alive.is_some() {
                *target = alive;
            }
            alive.is_some()
        }
        // `WitherDoNothingGoal.canUse`：只在无敌期启动。
        // `WitherDoNothingGoal.canUse`: only during the invulnerability phase.
        Goal::WitherDoNothing => mob.wither.invulnerable_ticks > 0,
        // 凋灵的 `RangedAttackGoal.canUse`：和通用版一样记下活着的目标。
        // The wither's `RangedAttackGoal.canUse`: same living-target check.
        Goal::WitherRangedAttack { target, .. } => {
            let alive = mob.target.filter(|&uid| alive_target(ctx, uid).is_some());
            if alive.is_some() {
                *target = alive;
            }
            alive.is_some()
        }
        // `WaterAvoidingRandomFlyingGoal.canUse`。
        Goal::WitherRandomFlying {
            interval,
            wanted,
            force_trigger,
            ..
        } => wither_flying_can_use(me, mob, ctx, *interval, wanted, force_trigger),
        // `DrownedTridentAttackGoal.canUse`：先走 `RangedAttackGoal.canUse`，再要求
        // 主手是三叉戟。
        // `DrownedTridentAttackGoal.canUse`: `RangedAttackGoal.canUse` plus a
        // trident in the main hand.
        Goal::DrownedTridentAttack { target, .. } => {
            let alive = mob.target.filter(|&uid| alive_target(ctx, uid).is_some());
            if alive.is_some() {
                *target = alive;
            }
            alive.is_some()
                && mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
                    .item
                    == mc_bamboo_data::items::TRIDENT
        }
        Goal::NearestAttackableTarget {
            kind,
            interval,
            found,
            light_gate,
            ..
        } => {
            // `PolarBearAttackPlayersGoal.canUse`：幼崽在取数之前就返回。
            // `PolarBearAttackPlayersGoal.canUse`: a cub returns before any draw.
            if *kind == TargetType::GuardedPlayer && mob.is_baby() {
                return false;
            }
            // `SpiderTargetGoal.canUse`：亮处直接返回假，连 `nextInt` 都不取。
            // `SpiderTargetGoal.canUse`: bright light returns false before any draw.
            if *light_gate && light_dependent_magic(me, mob, ctx) >= 0.5 {
                return false;
            }
            // `ShulkerNearestAttackGoal.canUse`：和平难度在取数之前就返回。
            // `ShulkerNearestAttackGoal.canUse`: peaceful returns before any draw.
            if mob.mob_type == super::MobType::Shulker
                && *kind == TargetType::Player
                && ctx.blocks().difficulty() == 0
            {
                return false;
            }
            // `ShulkerDefenseAttackGoal.canUse`：没有队伍时在取数之前就返回。
            // `ShulkerDefenseAttackGoal.canUse`: no team returns before any draw.
            if *kind == TargetType::ShulkerDefense
                && living::mob_team(&me.uuid, mob, ctx.blocks()).is_none()
            {
                return false;
            }
            // `NearestAttackableWitchTargetGoal.canUse`：`canAttack` 为假时短路，不取数。
            // `NearestAttackableWitchTargetGoal.canUse` short-circuits on `canAttack`.
            if mob.mob_type == super::MobType::Witch
                && *kind == TargetType::Player
                && mob.witch.players_blocked
            {
                return false;
            }
            // 官方先按 `randomInterval` 取数，再按类型找目标。缺实体的目标
            // 虽跳过搜索，取数次数必须和官方一致，否则随机源会错开。
            if *interval > 0 && me.random.next_int_bounded(*interval) != 0 {
                return false;
            }
            *found = match kind {
                TargetType::FoxPrey => {
                    nearest_mob_target(me, mob, ctx, super::fox_goals::is_small_prey)
                }
                TargetType::AnyWolf => {
                    nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::Wolf)
                }
                TargetType::Wolf => nearest_wild_wolf_target(me, mob, ctx),
                // 行商羊驼的僵尸目标，选择器排除僵尸猪灵。
                // The trader llama's zombie target; the selector excludes zombified
                // piglins.
                TargetType::Zombie => nearest_mob_target(me, mob, ctx, |kind| {
                    kind.is_zombie() && kind != super::MobType::ZombifiedPiglin
                }),
                // 行商羊驼的 `AbstractIllager` 目标：掠夺者、卫道士、唤魔者、幻术师
                // （劫掠兽和女巫是 `Raider` 但不是 `AbstractIllager`）。
                // The trader llama's `AbstractIllager` target: pillagers, vindicators,
                // evokers and illusioners (ravagers and witches are raiders, not illagers).
                TargetType::Illager => nearest_mob_target(me, mob, ctx, |kind| {
                    matches!(
                        kind,
                        super::MobType::Vindicator
                            | super::MobType::Pillager
                            | super::MobType::Evoker
                            | super::MobType::Illusioner
                    )
                }),
                // `NearestAttackableTargetGoal<Fox>`：北极熊找狐狸，幼崽不打。
                // 不要把这个分支并回下面的玩家搜索：08:40 的回归就是 Fox 走了玩家分支，
                // 出生点玩家被设成目标，愤怒结束时间和世界随机源从第 1 刻起分叉。
                //
                // `NearestAttackableTargetGoal<Fox>`: a polar bear looks for foxes; cubs pass.
                // Never fold this arm back into the player search below: the 08:40 regression
                // was Fox taking the player branch, which targeted the spawn player and diverged
                // the anger end time and world random source from tick 1.
                TargetType::Fox => {
                    if mob.is_baby() {
                        None
                    } else {
                        nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::Fox)
                    }
                }
                TargetType::Chicken => {
                    nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::Chicken)
                }
                TargetType::IronGolemPrey => nearest_mob_target(me, mob, ctx, |kind| {
                    kind.is_enemy() && kind != super::MobType::Creeper
                }),
                TargetType::SnowGolemPrey => {
                    nearest_mob_target(me, mob, ctx, |kind| kind.is_enemy())
                }
                // `Enderman.NearestAttackableTargetGoal<Endermite>`：末影螨现在已建模。
                // `Enderman.NearestAttackableTargetGoal<Endermite>`: endermites now exist.
                TargetType::Endermite => {
                    nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::Endermite)
                }
                // `Turtle.BABY_ON_LAND_SELECTOR`：僵尸 / 溺尸 / 狐狸 / 豹猫 / 猫 / 野狼的
                // 海龟目标共用这一个选择器。
                // `Turtle.BABY_ON_LAND_SELECTOR`: shared by the turtle goals of zombies,
                // drowned, foxes, ocelots, cats and wolves.
                TargetType::BabyTurtleOnLand => {
                    nearest_mob_target_with(me, mob, ctx, baby_turtle_on_land)
                }
                // `AbstractVillager`：村民和流浪商人。
                // `AbstractVillager`: villagers and wandering traders.
                TargetType::Villager => {
                    let adults_only = mob.mob_type == super::MobType::Ravager;
                    nearest_mob_target_with(me, mob, ctx, |target| {
                        matches!(
                            target.mob_type,
                            super::MobType::Villager | super::MobType::WanderingTrader
                        ) && !(adults_only && target.baby)
                    })
                }
                TargetType::IronGolem => {
                    nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::IronGolem)
                }
                TargetType::Axolotl => {
                    nearest_mob_target(me, mob, ctx, |kind| kind == super::MobType::Axolotl)
                }
                // `AbstractSchoolingFish`：鳕鱼 / 鲑鱼 / 热带鱼，河豚不是成群鱼。
                // `AbstractSchoolingFish`: cod, salmon and tropical fish; pufferfish is not.
                TargetType::Fish => nearest_mob_target(me, mob, ctx, is_schooling_fish),
                // `Guardian.GuardianAttackSelector`：玩家 / 鱿鱼（含发光鱿鱼）/ 美西螈，
                // 且 `distanceToSqr(guardian) > 9`。
                // `Guardian.GuardianAttackSelector`: players, squid (glow squid included)
                // and axolotls with `distanceToSqr(guardian) > 9`.
                TargetType::GuardianPrey => nearest_guardian_target(me, mob, ctx),
                // `LIVING_ENTITY_SELECTOR`：不打亡灵，生物和玩家一起排名。
                // `LIVING_ENTITY_SELECTOR`: exclude undead, rank mobs and players together.
                TargetType::WitherPrey => nearest_wither_prey(me, mob, ctx),
                TargetType::ShulkerDefense => super::shulker::nearest_defense_target(me, mob, ctx),
                // `AbstractPiglin`：猪灵和猪灵蛮兵。
                // `AbstractPiglin`: piglins and piglin brutes.
                TargetType::AbstractPiglin => {
                    nearest_mob_target(me, mob, ctx, super::piglin::is_piglin)
                }
                TargetType::Player | TargetType::GuardedPlayer | TargetType::AngerPlayer => {
                    nearest_attackable(me, mob, ctx, *kind)
                }
            };
            // 找到了玩家，还要身边有幼崽才动手。
            // A player was found; a cub must be nearby as well.
            if *kind == TargetType::GuardedPlayer
                && found.is_some()
                && !super::polar_bear::cub_nearby(me, ctx)
            {
                return false;
            }
            found.is_some()
        }
        // `RestrictSunGoal.canUse`：白天、头上没东西、地面导航（僵尸恒是）。
        // 官方这里不看 `MONSTERS_BURN`。
        Goal::RestrictSun => {
            ctx.blocks().is_bright_outside()
                && mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
                    .is_empty()
        }
        Goal::FleeSun { wanted, .. } => {
            mob.target.is_none()
                && ctx.blocks().is_bright_outside()
                && living::is_on_fire(me.remaining_fire_ticks, mob)
                && ctx.blocks().can_see_sky(me.block_position())
                && mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
                    .is_empty()
                && flee_sun_target(me, mob, ctx).is_some_and(|at| {
                    *wanted = at;
                    true
                })
        }
        Goal::EatBlock { .. } => eat_block_can_use(me, mob, ctx),
        Goal::CubeFloat => living::is_in_liquid(me, mob),
        Goal::CubeAttack { .. } => combat_target(me, mob, ctx).is_some(),
        Goal::CubeRandomDirection { .. } => {
            combat_target(me, mob, ctx).is_none() && super::slime::can_pick_direction(me, mob)
        }
        // `CubeMobKeepOnJumpingGoal.canUse` 是 `!isPassenger()`。
        // `CubeMobKeepOnJumpingGoal.canUse` is `!isPassenger()`.
        Goal::CubeKeepJumping => me.vehicle.is_none(),
        Goal::SulfurCubeTempt { player, calm_down } => {
            if *calm_down > 0 {
                *calm_down -= 1;
                return false;
            }
            // `SulfurCubeTemptGoal` 的 predicate：幼年认 `#sulfur_cube_food`
            // (slime_ball)，成年认 `#sulfur_cube_swallowable`。
            let tag = if mob.age < 0 {
                mc_bamboo_data::tags::item_tags::SULFUR_CUBE_FOOD
            } else {
                mc_bamboo_data::tags::item_tags::SULFUR_CUBE_SWALLOWABLE
            };
            *player = nearest_player_holding_tag(me, mob, ctx, tag);
            player.is_some()
        }
        Goal::SulfurCubeSearchForItems { target } => {
            let state = &mob.sulfur_cube;
            if mob.age < 0 || state.pickup_timer > 0 {
                *target = None;
                return false;
            }
            let area = me.bounding_box().inflate(8.0, 8.0, 8.0);
            let mut best = f64::INFINITY;
            let mut found = None;
            ctx.for_each_other_in(area, &mut |other| {
                let crate::entity::KindPublic::Item {
                    stack,
                    pickup_delay,
                    health,
                    ..
                } = &other.kind
                else {
                    return;
                };
                if *pickup_delay > 0 || *health <= 0 || !super::sulfur_cube::is_swallowable(stack) {
                    return;
                }
                let distance = me.position.distance_to_sqr(other.position);
                if distance < best {
                    best = distance;
                    found = Some(other.uid);
                }
            });
            *target = found;
            found.is_some()
        }
        Goal::DrownedGoToWater { wanted, .. } => {
            // `DrownedGoToWaterGoal.canUse`：白天、不在水里、找得到水。
            // `DrownedGoToWaterGoal.canUse`: daylight, not in water and water found.
            if !ctx.blocks().is_bright_outside() || me.in_water {
                return false;
            }
            let Some(found) = water_pos(me, ctx.blocks()) else {
                return false;
            };
            *wanted = found;
            true
        }
        // `DrownedSwimUpGoal.canUse`：夜里、在水里、低于海平面 2 格。
        Goal::DrownedSwimUp { .. } => {
            !ctx.blocks().is_bright_outside()
                && me.in_water
                && me.position.y < f64::from(ctx.blocks().sea_level() - 2)
        }
        // `DrownedGoToBeachGoal.canUse`：先走 `MoveToBlockGoal.canUse`（倒计时、取
        // `nextInt(200)`、找岸边），再看天色、是否泡水和海平面。
        //
        // `DrownedGoToBeachGoal.canUse`: `MoveToBlockGoal.canUse` first (countdown,
        // `nextInt(200)`, search), then the sky, water and sea level checks.
        Goal::DrownedGoToBeach {
            next_start_tick,
            block_pos,
            ..
        } => {
            if *next_start_tick > 0 {
                *next_start_tick -= 1;
                return false;
            }
            *next_start_tick = reduced_tick_delay(200 + me.random.next_int_bounded(200));
            let Some(found) = find_beach_target(me, mob, ctx, 8, 2) else {
                return false;
            };
            *block_pos = Some(found);
            !ctx.blocks().is_bright_outside()
                && me.in_water
                && me.position.y >= f64::from(ctx.blocks().sea_level() - 3)
        }
        Goal::RandomStroll {
            interval,
            wanted,
            force_trigger,
            ..
        } => {
            if !*force_trigger {
                if mob.no_action_time >= 100 {
                    return false;
                }
                if me.random.next_int_bounded(reduced_tick_delay(*interval)) != 0 {
                    return false;
                }
            }
            let Some(found) = default_random_pos(me, mob, ctx.blocks(), 10, 7) else {
                return false;
            };
            *wanted = found;
            *force_trigger = false;
            true
        }
        // `NearestHealableRaiderTargetGoal.canUse`：冷却没过直接返回；再抽一个
        // `nextBoolean`，抽中且 `hasActiveRaid()` 才 `findTarget`。选择器是
        // `hasActiveRaid() && !target.is(WITCH)`，条件是 `forCombat` + 跟随距离 + 视线。
        // `NearestHealableRaiderTargetGoal.canUse`: return while cooling down, then draw
        // `nextBoolean`; only a hit with `hasActiveRaid()` runs `findTarget`, whose
        // selector is `hasActiveRaid() && !target.is(WITCH)` under combat conditions.
        Goal::WitchHealRaiders {
            cooldown, found, ..
        } => {
            if *cooldown > 0 || !me.random.next_boolean() {
                return false;
            }
            if !mob.raider.has_active_raid(ctx.blocks(), me.position) {
                return false;
            }
            *found = nearest_mob_target(me, mob, ctx, |kind| {
                kind.is_raider() && kind != super::MobType::Witch
            });
            found.is_some()
        }
        Goal::WitchRangedAttack { target, .. } | Goal::SnowGolemRangedAttack { target, .. } => {
            let alive = mob.target.filter(|&uid| alive_target(ctx, uid).is_some());
            if alive.is_some() {
                *target = alive;
            }
            alive.is_some()
        }
        Goal::SquidRandomMovement => true,
        Goal::SquidFlee { .. } => super::squid::flee_can_use(me, mob, ctx),
        // `BreakDoorGoal.canUse`：先 `DoorInteractGoal.canUse`（会写 `doorPos` / `hasDoor`），
        // 再看 `mobGriefing`、困难难度和门没开。
        Goal::BreakDoor => break_door_can_use(me, mob, ctx.blocks()),
        Goal::TurtleEgg { .. } => {
            // `RemoveBlockGoal.canUse` 覆写了 `MoveToBlockGoal`：
            // mobGriefing → 倒计时 → 先 `findNearestBlock()`，命中才设 10；
            // 未命中才取 `nextInt(200)` 设下次倒计时。
            if !ctx.blocks().block_game_rules().mob_griefing {
                return false;
            }
            if mob.turtle_egg_next_start_tick > 0 {
                mob.turtle_egg_next_start_tick -= 1;
                return false;
            }
            let egg = nearest_turtle_egg(me, ctx);
            mob.turtle_egg_pos = egg;
            if egg.is_some() {
                mob.turtle_egg_next_start_tick = reduced_tick_delay(20);
                true
            } else {
                mob.turtle_egg_next_start_tick =
                    reduced_tick_delay(200 + me.random.next_int_bounded(200));
                false
            }
        }
        Goal::PandaSit => super::panda::sit_can_use(me, mob, ctx),
        Goal::PandaLieOnBack => super::panda::lie_can_use(me, mob, ctx.blocks().is_thundering()),
        Goal::PandaSneeze => super::panda::sneeze_can_use(me, mob, ctx.blocks().is_thundering()),
        Goal::PandaRoll => super::panda::roll_can_use(me, mob, ctx),
        Goal::AvoidEntity {
            target,
            max_dist,
            walk_speed,
            sprint_speed,
            avoid,
            path,
        } => {
            // `PandaAvoidGoal.canUse`：先要求担心基因并做得了动作。
            // `PandaAvoidGoal.canUse`: the worried gene and a free action come first.
            if !mob.panda.is_worried()
                || !mob.panda_can_perform_action(ctx.blocks().is_thundering())
            {
                return false;
            }
            let found = nearest_avoidable(me, mob, ctx, *target, *max_dist);
            let Some((uid, at)) = found else {
                return false;
            };
            *avoid = Some(uid);
            // 独立寻路阶段：已经交付的结果按当时选定的点继续，不重抽随机数。
            let pos = match mob.navigation.replay_target() {
                Some(at) => Vec3::new(
                    f64::from(at.x) + 0.5,
                    f64::from(at.y),
                    f64::from(at.z) + 0.5,
                ),
                None => {
                    let Some(pos) = away_random_pos(me, mob, ctx.blocks(), 16, 7, at) else {
                        return false;
                    };
                    pos
                }
            };
            if at.distance_to_sqr(pos) < at.distance_to_sqr(me.position) {
                return false;
            }
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation
                .set_next_action(super::pathfinding::Action::Inspect(
                    super::pathfinding::Use::GoalPath,
                ));
            *path = mob
                .navigation
                .create_path(ctx.blocks(), &nav, BlockPos::containing(pos), 0);
            let _ = (walk_speed, sprint_speed);
            path.is_some()
        }
        Goal::TurtleLayEgg { .. } => super::turtle::lay_egg_can_use(me, mob, ctx),
        Goal::TurtleGoHome { .. } => super::turtle::go_home_can_use(me, mob),
        Goal::TurtleGoToWater { .. } => super::turtle::go_to_water_can_use(me, mob, ctx),
        Goal::TurtleTravel { .. } => super::turtle::travel_can_use(me, mob),
    }
}

fn can_continue(goal: &mut Goal, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    // 官方 `Mob.getTarget()` 走 `asValidTarget()`：创造 / 旁观 / 死亡玩家读成 null，
    // `TargetGoal.canContinueToUse` 回退 `targetMob` 也打不了 → 目标 goal 停止，
    // `TargetGoal.stop()` 里 `mob.setTarget(null)`。Bamboo 的 `combat_target` 只把
    // 这类目标读成 None，`mob.target` 字段却一直留着，逐刻对拍的 target 字段会分叉。
    // 对目标选择器统一在这里落下 `setTarget(null)`。
    //
    // Vanilla `Mob.getTarget()` applies `asValidTarget()`: creative/spectator/dead
    // players read as null, so the target goal stops and `TargetGoal.stop()` calls
    // `mob.setTarget(null)`. Bamboo's `combat_target` only reads such a target as
    // None while the raw `mob.target` field lingers. Clear it here for target goals.
    if matches!(goal, Goal::NearestAttackableTarget { .. })
        && let Some(uid) = mob.target
        && let Some(player) = player_by_uid(ctx.blocks(), uid)
        && (player.creative || player.spectator || !player.alive)
    {
        super::enderman::set_target(me, mob, None);
        return false;
    }

    match goal {
        // `Goal.canContinueToUse` 缺省是 `canUse()`：倒数到 0 就停。
        // `Goal.canContinueToUse` defaults to `canUse()`: stop at zero.
        Goal::SilverfishWakeFriends { look_for_friends } => *look_for_friends > 0,
        Goal::SilverfishMergeWithStone { do_merge, .. } => !*do_merge && !mob.navigation.is_done(),
        Goal::EndermanGaze(goal) => goal.can_continue(me, mob, ctx),
        Goal::EndermanFreeze => super::enderman::freeze_target(me, mob, ctx).is_some(),
        Goal::EndermanBlock { .. } => can_use(goal, me, mob, ctx),
        Goal::Bow(_) => {
            super::skeleton::bow_slot(mob).is_some()
                && (combat_target(me, mob, ctx).is_some() || !mob.navigation.is_done())
        }
        Goal::ClimbOnTopOfPowderSnow => can_climb_powder_snow(me, mob, ctx.blocks()),
        Goal::RabbitRaid(raid) => raid.can_continue(),
        Goal::Avoid(_) => {
            !(mob.mob_type == super::MobType::Ocelot && mob.ocelot.trusting)
                && !(mob.mob_type == super::MobType::Cat && mob.tame.is_tame())
                && super::avoid::AvoidEntity::can_continue(mob)
        }
        Goal::OcelotAttack { target, .. } => {
            let Some((_, pos, _)) = target.and_then(|uid| raw_target(ctx, uid)) else {
                return false;
            };
            if me.position.distance_to_sqr(pos) > 225.0 {
                return false;
            }
            !mob.navigation.is_done() || can_use(goal, me, mob, ctx)
        }
        Goal::Fox(goal) => goal.can_continue(me, mob, ctx),
        Goal::Phantom(goal) => goal.can_continue(me, mob, ctx),
        Goal::Shulker(goal) => goal.can_continue(me, mob, ctx),
        Goal::Tame(goal) => goal.can_continue(me, mob, ctx),
        Goal::Wolf(goal) => goal.can_continue(me, mob, ctx),
        Goal::Raider(goal) => goal.can_continue(me, mob, ctx),
        Goal::Evoker(goal) => goal.can_continue(me, mob, ctx),
        Goal::Vex(goal) => goal.can_continue(me, mob, ctx),
        Goal::Blaze(goal) => goal.can_use(me, mob, ctx),
        Goal::Ghast(goal) => goal.can_continue(me, mob, ctx),
        Goal::Illusioner(goal) => goal.can_continue(me, mob, ctx),
        Goal::Dolphin(goal) => goal.can_continue(me, mob, ctx),
        Goal::Cat(goal) => goal.can_continue(me, mob, ctx),
        Goal::Strider(goal) => goal.can_continue(me, mob, ctx),
        Goal::Parrot(goal) => goal.can_continue(me, mob, ctx),
        Goal::Bee(goal) => goal.can_continue(me, mob, ctx),
        Goal::LeapAtTarget { .. } => !me.on_ground,
        Goal::RandomStroll { .. } | Goal::DrownedGoToWater { .. } => !mob.navigation.is_done(),
        Goal::DrownedSwimUp { stuck, .. } => {
            !*stuck
                && !ctx.blocks().is_bright_outside()
                && me.in_water
                && me.position.y < f64::from(ctx.blocks().sea_level() - 2)
        }
        // `MoveToBlockGoal.canContinueToUse`：尝试次数没超限，目标格仍然合格。
        //
        // `MoveToBlockGoal.canContinueToUse`: within the try limits and the target still valid.
        Goal::DrownedGoToBeach {
            try_ticks,
            max_stay_ticks,
            block_pos,
            ..
        } => {
            *try_ticks >= -*max_stay_ticks
                && *try_ticks <= 1200
                && block_pos.is_some_and(|pos| beach_target_valid(ctx.blocks(), pos))
        }
        // `TargetGoal.canContinueToUse`（`mustSee`，`unseenMemoryTicks` 60）。远程攻击把
        // 治疗药水扔出去时 `setTarget(null)`，这里就结束。
        // `TargetGoal.canContinueToUse` with `mustSee` and 60 unseen memory ticks; it ends
        // once the ranged attack throws and clears the target.
        Goal::WitchHealRaiders { unseen_ticks, .. } => {
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 60)
        }
        // `RangedAttackGoal.canContinueToUse`：`canUse` 或目标还活着且导航没完。
        //
        // `RangedAttackGoal.canContinueToUse`: `canUse` or the stored target is alive while navigating.
        Goal::WitchRangedAttack { target, .. } | Goal::SnowGolemRangedAttack { target, .. } => {
            let stored = *target;
            can_use(goal, me, mob, ctx)
                || (stored.is_some_and(|uid| alive_target(ctx, uid).is_some())
                    && !mob.navigation.is_done())
        }
        Goal::Panic { .. } => {
            // `PandaPanicGoal.canContinueToUse`：坐下时停下导航。
            // `PandaPanicGoal.canContinueToUse`: sitting stops the navigation.
            if mob.mob_type == super::MobType::Panda && mob.panda.is_sitting() {
                mob.navigation.stop();
                return false;
            }
            !mob.navigation.is_done()
        }
        Goal::Stroll { .. } | Goal::Swim { .. } => !mob.navigation.is_done(),
        Goal::FollowFlock { .. } => super::fish::flock_can_continue(me, mob, ctx),
        Goal::Breed {
            partner, love_time, ..
        } => partner
            .and_then(|uid| ctx.other(uid))
            .is_some_and(|other| match &other.kind {
                KindPublic::Mob(public) => {
                    public.is_alive() && public.in_love > 0 && *love_time < 60 && !public.panicking
                }
                _ => false,
            }),
        Goal::Tempt { player, scare, .. } => {
            // `TemptGoal.canContinueToUse`：会受惊且距离 < 6 格时，玩家位移或转头超过阈值就惊跑。
            // `TemptGoal.canContinueToUse`: when scareable within 6 blocks, player movement
            // or rotation past the threshold stops the tempt.
            if let Some(scare) = scare.as_mut()
                && !(mob.mob_type == super::MobType::Ocelot && mob.ocelot.trusting)
            {
                let Some(found) = player.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                    return false;
                };
                if me.position.distance_to_sqr(found.position) < 36.0 {
                    let prev = Vec3::new(scare.px, scare.py, scare.pz);
                    if found.position.distance_to_sqr(prev) > 0.010_000_000_000_000_002 {
                        return false;
                    }
                    if (f64::from(found.pitch) - scare.p_rot_x).abs() > 5.0
                        || (f64::from(found.yaw) - scare.p_rot_y).abs() > 5.0
                    {
                        return false;
                    }
                } else {
                    scare.px = found.position.x;
                    scare.py = found.position.y;
                    scare.pz = found.position.z;
                }
                scare.p_rot_x = f64::from(found.pitch);
                scare.p_rot_y = f64::from(found.yaw);
            }
            can_use(goal, me, mob, ctx)
        }
        Goal::SquidRandomMovement | Goal::SquidFlee { .. } | Goal::PufferfishPuff => {
            can_use(goal, me, mob, ctx)
        }
        Goal::FollowParent { parent, .. } => {
            if mob.age >= 0 || super::fox::is_defending_fox(mob) {
                return false;
            }
            let Some(other) = parent.and_then(|uid| ctx.other(uid)) else {
                return false;
            };
            let alive = matches!(&other.kind, KindPublic::Mob(public) if public.is_alive());
            if !alive {
                return false;
            }
            let distance = me.position.distance_to_sqr(other.position);
            !(distance < 9.0 || distance > 256.0)
        }
        Goal::LookAtPlayer {
            look_distance,
            look_at,
            look_time,
            ..
        }
        | Goal::LookAtTradingPlayer {
            look_distance,
            look_at,
            look_time,
        }
        | Goal::Interact {
            look_distance,
            look_at,
            look_time,
            ..
        } => {
            let Some(player) = look_at.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                return false;
            };
            if !player.alive {
                return false;
            }
            let limit = f64::from(*look_distance * *look_distance);
            if me.position.distance_to_sqr(player.position) > limit {
                return false;
            }
            *look_time > 0 && !super::fox::blocks_look(mob)
        }
        Goal::LookAtMob {
            look_distance,
            look_at,
            look_time,
            ..
        } => {
            let Some((target, alive)) = look_at.and_then(|uid| target_view(ctx, uid)) else {
                return false;
            };
            if !alive {
                return false;
            }
            let limit = f64::from(*look_distance * *look_distance);
            me.position.distance_to_sqr(target.position) <= limit && *look_time > 0
        }
        Goal::GuardianAttack => {
            // `Goal.canContinueToUse()`（基类 = canUse） && (远古 || 目标距离平方 > 9)。
            // `Goal.canContinueToUse()` (base = canUse) && (elder || distSqr > 9).
            let Some(target) = combat_target(me, mob, ctx) else {
                return false;
            };
            mob.mob_type == super::MobType::ElderGuardian
                || me.position.distance_to_sqr(target.position)
                    > super::guardian::MIN_TARGET_DISTANCE_SQR
        }
        Goal::MoveTowardsRestriction { .. } => !mob.navigation.is_done(),
        Goal::RandomLookAround { look_time, .. } => *look_time >= 0,
        Goal::Float
        | Goal::HappyGhastFloat
        | Goal::HappyGhastTempt { .. }
        | Goal::TradeWithPlayer
        | Goal::WanderToPosition { .. }
        | Goal::Swell { .. }
        | Goal::CubeFloat
        | Goal::CubeRandomDirection { .. }
        | Goal::CubeKeepJumping
        | Goal::SulfurCubeTempt { .. }
        | Goal::SulfurCubeSearchForItems { .. } => can_use(goal, me, mob, ctx),
        // `RandomFloatAroundGoal.canContinueToUse` 恒假：挑完目标那一刻就结束。
        // `RandomFloatAroundGoal.canContinueToUse` is always false.
        Goal::HappyGhastFloatAround { .. } => false,
        Goal::CubeAttack { grow_tired_timer } => {
            if combat_target(me, mob, ctx).is_none() {
                return false;
            }
            *grow_tired_timer -= 1;
            *grow_tired_timer > 0
        }
        // `UseItemGoal.canContinueToUse`：`isUsingItem()`，饮水状态还没清就继续。
        // `UseItemGoal.canContinueToUse`: `isUsingItem()`; keep going while drinking.
        Goal::UseItem { .. } => !matches!(
            mob.wandering_trader.drink,
            super::wandering_trader::Drink::None
        ),
        // `TraderLlamaDefendWanderingTraderGoal` 不覆写 `canContinueToUse`，走
        // `TargetGoal` 基类：目标还打得着且在跟随距离内。
        // The defend goal keeps the base `TargetGoal.canContinueToUse`: a live,
        // attackable target within follow range.
        Goal::TraderLlamaDefendWanderingTrader { .. } => combat_target(me, mob, ctx)
            .is_some_and(|target| target_in_follow_range(me, mob, target)),
        Goal::Unavailable(_) | Goal::RandomStand { .. } | Goal::SkeletonTrap => false,
        // `TargetGoal.canContinueToUse`（`mustSee` 为假）：目标打得了且在跟随距离内。
        // `TargetGoal.canContinueToUse` (`mustSee` false): an attackable target within the
        // follow range.
        Goal::DefendVillageTarget { .. } => combat_target(me, mob, ctx)
            .is_some_and(|target| target_in_follow_range(me, mob, target)),
        Goal::MoveTowardsTarget { within, target, .. } => {
            super::golem_goals::move_towards_can_continue(me, mob, ctx, *within, *target)
        }
        Goal::GolemStroll { .. } | Goal::GolemBackToVillage { .. } => !mob.navigation.is_done(),
        Goal::OfferFlower { tick, .. } => *tick > 0,
        Goal::ResetUniversalAnger { last, .. } => super::neutral::should_reset(mob, ctx, *last),
        Goal::SpearUse(g) => g.can_continue(mob),
        Goal::MoveThroughVillage(g) => g.can_continue(me, mob),
        Goal::LlamaCaravan(goal) => goal.can_continue(me, mob, ctx),
        Goal::RunAroundLikeCrazy { .. } => super::equine::tame::can_continue(me, mob),
        Goal::MeleeAttack {
            track_target,
            class,
            ..
        } => {
            // `Spider.SpiderAttackGoal.canContinueToUse`：亮处每刻先取一次
            // `nextInt(100)`，命中 0 就清掉目标并停下，否则走 `super`。
            // `Spider.SpiderAttackGoal.canContinueToUse`: each bright tick draws
            // `nextInt(100)`; zero drops the target, anything else defers to `super`.
            if *class == "SpiderAttackGoal"
                && light_dependent_magic(me, mob, ctx) >= 0.5
                && me.random.next_int_bounded(100) == 0
            {
                super::enderman::set_target(me, mob, None);
                return false;
            }
            // 官方 `followingTargetEvenIfNotSeen=false`：目标活着且
            // `!navigation.isDone()` 才继续；路径走完就停。为真时只看目标在不在家附近。
            // With `followingTargetEvenIfNotSeen` the goal only checks the home range.
            let Some(target) = combat_target(me, mob, ctx) else {
                return false;
            };
            if mob.mob_type == super::MobType::Drowned
                && !super::drowned::ok_target(
                    ctx,
                    Some((target.position, combat_target_in_water(ctx, &target))),
                )
            {
                return false;
            }
            let ok = if *track_target {
                within_home(mob, BlockPos::containing(target.position))
            } else {
                !mob.navigation.is_done()
            };
            if mob.mob_type == super::MobType::Bee {
                ok && mob.anger.is_angry(ctx.blocks().game_time()) && !mob.bee.has_stung()
            } else {
                ok
            }
        }
        Goal::NearestAttackableTarget {
            unseen_ticks,
            kind,
            must_see: true,
            ..
        } if matches!(
            mob.mob_type,
            super::MobType::PolarBear | super::MobType::Rabbit
        ) =>
        {
            target_still_seen(me, mob, ctx, unseen_ticks, kind.follow_scale(), 60)
        }
        Goal::HurtByTarget { unseen_ticks, .. } if mob.mob_type == super::MobType::PolarBear => {
            // `HurtByTargetGoal.start` 把 `unseenMemoryTicks` 设成 300。`targetMob` 的回退
            // 没有建模：目标被清掉而原来的攻击者还打得了的情形在北极熊身上不会出现。
            // `HurtByTargetGoal.start` sets `unseenMemoryTicks` to 300. The `targetMob`
            // fallback is not modelled: a cleared target with a still attackable attacker
            // does not arise for polar bears.
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 300)
        }
        // 掠夺者的受伤反击记 300 刻，找玩家 / 铁傀儡记 60 刻；村民目标 `mustSee=false`，
        // 不记视线丢失。弩的目标 `stop()` 会 `setTarget(null)`，
        // `TargetGoal.canContinueToUse` 再从 `targetMob` 捡回来。
        // A pillager remembers hurt-by targets for 300 ticks and seen targets for 60; the
        // villager goal has `mustSee=false` and keeps no memory. The crossbow goal's
        // `stop()` clears the target and `TargetGoal.canContinueToUse` restores it from
        // `targetMob`.
        Goal::HurtByTarget { unseen_ticks, .. }
            if matches!(
                mob.mob_type,
                super::MobType::Pillager | super::MobType::Rabbit
            ) =>
        {
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 300)
        }
        Goal::NearestAttackableTarget {
            unseen_ticks,
            found,
            must_see,
            ..
        } if mob.mob_type == super::MobType::Pillager => {
            if mob.target.is_none() {
                mob.set_attack_target(*found);
            }
            if !*must_see {
                return combat_target(me, mob, ctx)
                    .is_some_and(|target| target_in_follow_range(me, mob, target));
            }
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 60)
        }
        Goal::NearestAttackableTarget {
            unseen_ticks,
            kind: TargetType::Player,
            must_see: true,
            ..
        } if matches!(
            mob.mob_type,
            super::MobType::Evoker | super::MobType::Illusioner
        ) =>
        {
            // `NearestAttackableTargetGoal(Player.class, true).setUnseenMemoryTicks(300)`：
            // 唤魔者 / 幻术师追玩家记 300 刻视线丢失。村民和铁傀儡目标都是
            // `mustSee=false`，不记视线丢失。
            //
            // `NearestAttackableTargetGoal(Player.class, true).setUnseenMemoryTicks(300)`:
            // evokers and illusioners remember an unseen player for 300 ticks. Their
            // villager and golem targets are `mustSee=false` and keep no memory.
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 300)
        }
        Goal::NearestAttackableTarget {
            unseen_ticks,
            must_see: true,
            ..
        } if mob.mob_type.uses_target_memory()
            || matches!(
                mob.mob_type,
                super::MobType::Vindicator | super::MobType::Ravager
            ) =>
        {
            let Some(target) = combat_target(me, mob, ctx) else {
                return false;
            };
            if !target_in_follow_range(me, mob, target) {
                return false;
            }
            if living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position()) {
                *unseen_ticks = 0;
            } else {
                *unseen_ticks += 1;
            }

            *unseen_ticks <= reduced_tick_delay(60)
        }
        Goal::RangedAttack { target, .. } | Goal::DrownedTridentAttack { target, .. } => {
            let stored = *target;
            can_use(goal, me, mob, ctx)
                || (stored.is_some_and(|uid| alive_target(ctx, uid).is_some())
                    && !mob.navigation.is_done())
        }
        // `WitherDoNothingGoal.canContinueToUse` = `canUse()`.
        Goal::WitherDoNothing => mob.wither.invulnerable_ticks > 0,
        // 凋灵 `RangedAttackGoal.canContinueToUse`：和通用版一样。
        // The wither's `RangedAttackGoal.canContinueToUse`: same as the generic one.
        Goal::WitherRangedAttack { target, .. } => {
            let stored = *target;
            can_use(goal, me, mob, ctx)
                || (stored.is_some_and(|uid| alive_target(ctx, uid).is_some())
                    && !mob.navigation.is_done())
        }
        // `WaterAvoidingRandomFlyingGoal.canContinueToUse`：路径没走完就继续。
        // `WaterAvoidingRandomFlyingGoal.canContinueToUse`: while the path is not done.
        Goal::WitherRandomFlying { .. } => !mob.navigation.is_done(),
        Goal::LlamaHurtByTarget { unseen_ticks, .. } => {
            if super::equine::take_did_spit(mob) {
                return false;
            }
            target_can_continue_seen(me, mob, ctx, unseen_ticks, reduced_tick_delay(300))
        }
        Goal::HurtByTarget { unseen_ticks, .. } if mob.mob_type.uses_target_memory() => {
            // `HurtByTargetGoal.start` 把 `unseenMemoryTicks` 设成 300，减半后 150 刻。
            target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 300)
        }
        Goal::HurtByTarget { .. } => {
            // `PandaHurtByTargetGoal.canContinueToUse`：吃到了竹子或咬过一口就停手。
            // `PandaHurtByTargetGoal.canContinueToUse`: stop after eating bamboo or biting.
            if mob.mob_type == super::MobType::Panda && (mob.panda.got_bamboo || mob.panda.did_bite)
            {
                mob.set_attack_target(None);
                return false;
            }
            // `TargetGoal.canContinueToUse`：`getTarget()` 把打不了的目标（死了、创造、
            // 旁观、和平难度）读成 null，回退到的 `targetMob` 是同一个玩家，同样打不了；
            // 打得了还要在跟随距离内。
            combat_target(me, mob, ctx)
                .is_some_and(|target| target_in_follow_range(me, mob, target))
        }
        Goal::NearestAttackableTarget { kind, .. } => {
            // `LlamaAttackWolfGoal.getFollowDistance` 是跟随距离的 0.25 倍。
            // `LlamaAttackWolfGoal.getFollowDistance` is 0.25× `FOLLOW_RANGE`.
            combat_target(me, mob, ctx).is_some_and(|target| {
                target_in_scaled_follow_range(me, mob, target, kind.follow_scale())
            })
        }
        Goal::RestrictSun => {
            ctx.blocks().is_bright_outside()
                && mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
                    .is_empty()
        }
        Goal::FleeSun { .. } => !mob.navigation.is_done(),
        // `BreakDoorGoal.canContinueToUse`：没到时间、门没开、离门中心不到 2 格、仍是困难。
        Goal::BreakDoor => break_door_can_continue(me, mob, ctx.blocks()),
        Goal::EatBlock { eat_tick } => *eat_tick > 0,
        Goal::TurtleEgg { .. } => {
            // `MoveToBlockGoal.canContinueToUse`：尝试刻数在
            // `[-maxStayTicks, 1200]` 内且目标方块仍然有效。
            mob.turtle_egg_try_ticks >= -mob.turtle_egg_max_stay
                && mob.turtle_egg_try_ticks <= 1200
                && mob
                    .turtle_egg_pos
                    .is_some_and(|pos| valid_turtle_egg_target(ctx.blocks(), pos))
        }
        Goal::PandaSit => super::panda::sit_can_continue(me, mob),
        Goal::PandaLieOnBack => super::panda::lie_can_continue(me, mob),
        Goal::PandaSneeze | Goal::PandaRoll => false,
        Goal::AvoidEntity { .. } => !mob.navigation.is_done(),
        Goal::TurtleLayEgg { .. } => super::turtle::lay_egg_can_continue(me, mob, ctx),
        Goal::TurtleGoHome { .. } => super::turtle::go_home_can_continue(me, mob),
        Goal::TurtleGoToWater { .. } => super::turtle::go_to_water_can_continue(me, mob, ctx),
        Goal::TurtleTravel { stuck, .. } => super::turtle::travel_can_continue(mob, *stuck),
    }
}

fn start_goal(goal: &mut Goal, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    match goal {
        Goal::SilverfishWakeFriends { .. } => {}
        Goal::SilverfishMergeWithStone {
            do_merge,
            direction,
            speed,
            wanted,
            ..
        } => {
            if !*do_merge {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
                return;
            }
            let base =
                BlockPos::containing(Vec3::new(me.position.x, me.position.y + 0.5, me.position.z))
                    .relative(*direction);
            let state = ctx.blocks().block_state(base);
            if super::infested::is_compatible_host_block(state) {
                ctx.emit(Command::SilverfishMerge { pos: base }, me);
            }
        }
        Goal::EndermanGaze(goal) => goal.start(mob),
        Goal::EndermanFreeze => mob.navigation.stop(),
        Goal::EndermanBlock { .. } => {}
        Goal::RabbitRaid(raid) => raid.start(me, mob, ctx.blocks()),
        Goal::ClimbOnTopOfPowderSnow => {}
        Goal::Avoid(avoid) => avoid.start(me, mob, ctx),
        Goal::Fox(goal) => goal.start(me, mob, ctx),
        Goal::Phantom(goal) => goal.start(me, mob, ctx),
        Goal::Shulker(goal) => goal.start(me, mob, ctx),
        Goal::Tame(goal) => goal.start(me, mob, ctx),
        Goal::Wolf(goal) => goal.start(me, mob, ctx),
        Goal::Raider(goal) => goal.start(me, mob, ctx),
        Goal::Evoker(goal) => goal.start(me, mob, ctx),
        Goal::Vex(goal) => goal.start(me, mob, ctx),
        Goal::Blaze(goal) => goal.start(),
        Goal::Ghast(goal) => goal.start(me, mob, ctx),
        Goal::Illusioner(goal) => goal.start(me, mob, ctx),
        Goal::Dolphin(goal) => goal.start(me, mob, ctx),
        Goal::Cat(goal) => goal.start(me, mob, ctx),
        Goal::Strider(goal) => goal.start(me, mob, ctx),
        Goal::Parrot(goal) => goal.start(me, mob, ctx),
        Goal::Bee(goal) => goal.start(me, mob, ctx),
        Goal::LeapAtTarget { yd } => leap_start(me, mob, ctx, *yd),
        Goal::Bow(_) => mob.aggressive = true,
        // `DrownedTridentAttackGoal.start`：`setAggressive(true)` + 主手开始使用物品。
        // `DrownedTridentAttackGoal.start`: `setAggressive(true)` and start using
        // the main-hand item.
        Goal::DrownedTridentAttack { .. } => {
            mob.aggressive = true;
            // `startUsingItem(MAIN_HAND)`：主手空着或已经在用就什么也不改，否则发
            // `ITEM_INTERACT_START`。
            // `startUsingItem(MAIN_HAND)` does nothing with an empty main hand or an item
            // already in use; otherwise it emits `ITEM_INTERACT_START`.
            if mob.using_item_flags & 1 == 0
                && !mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
                    .is_empty()
            {
                mob.using_item_flags |= 1;
                living::cause_use_vibration(
                    me,
                    ctx,
                    mob.equipment
                        .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand),
                    crate::game_event::GameEvent::ItemInteractStart,
                );
            }
        }
        Goal::Panic { speed, target, .. } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(
                ctx.blocks(),
                nav.with_random(&mut me.random),
                *target,
                *speed,
            );
        }
        Goal::FollowParent {
            time_to_recalc_path,
            ..
        } => {
            // `FoxFollowParentGoal.start`：先 `clearStates`。
            // `FoxFollowParentGoal.start` clears the fox states first.
            super::fox::clear_states_if_fox(mob);
            *time_to_recalc_path = 0;
        }
        Goal::Stroll { speed, wanted, .. } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(
                ctx.blocks(),
                nav.with_random(&mut me.random),
                *wanted,
                *speed,
            );
        }
        Goal::MoveTowardsTarget { speed, wanted, .. }
        | Goal::GolemStroll { speed, wanted, .. }
        | Goal::GolemBackToVillage { speed, wanted, .. } => {
            super::golem_goals::stroll_start(me, mob, ctx, *wanted, *speed)
        }
        Goal::OfferFlower { tick, .. } => {
            *tick = adjusted_tick_delay(false, 400);
            super::iron_golem::offer_flower(mob, true);
        }
        // `DefendVillageTargetGoal.start`：`setTarget(potentialTarget)`。
        Goal::DefendVillageTarget { potential_target } => {
            super::enderman::set_target(me, mob, *potential_target);
        }
        Goal::RandomStroll { speed, wanted, .. } | Goal::DrownedGoToWater { speed, wanted } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
        }
        // `DrownedSwimUpGoal.start` 打开「正在找陆地」。
        Goal::DrownedSwimUp { stuck, .. } => {
            mob.searching_for_land = true;
            *stuck = false;
        }
        // `DrownedGoToBeachGoal.start`：先关掉「正在找陆地」，再走 `MoveToBlockGoal.start`。
        //
        // `DrownedGoToBeachGoal.start`: clear "searching for land", then `MoveToBlockGoal.start`.
        Goal::DrownedGoToBeach {
            speed,
            try_ticks,
            max_stay_ticks,
            block_pos,
            ..
        } => {
            mob.searching_for_land = false;
            if let Some(pos) = *block_pos {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation.move_to(
                    ctx.blocks(),
                    &nav,
                    Vec3::new(
                        f64::from(pos.x) + 0.5,
                        f64::from(pos.y + 1),
                        f64::from(pos.z) + 0.5,
                    ),
                    *speed,
                );
            }
            *try_ticks = 0;
            let inner = me.random.next_int_bounded(1200);
            *max_stay_ticks = me.random.next_int_bounded(inner + 1200) + 1200;
        }
        Goal::WitchHealRaiders {
            cooldown,
            found,
            unseen_ticks,
        } => {
            *cooldown = reduced_tick_delay(200);
            super::enderman::set_target(me, mob, *found);
            *unseen_ticks = 0;
        }
        Goal::Swim { speed, wanted, .. } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
        }
        Goal::MoveTowardsRestriction { speed, wanted } => {
            // `MoveTowardsRestrictionGoal.start`：`navigation.moveTo(wanted, speed)`。
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
        }
        Goal::PufferfishPuff => super::fish::puff_start(mob),
        Goal::FollowFlock { time_to_recalc, .. } => *time_to_recalc = 0,
        Goal::LookAtPlayer { look_time, .. }
        | Goal::LookAtMob { look_time, .. }
        | Goal::LookAtTradingPlayer { look_time, .. }
        | Goal::Interact { look_time, .. } => {
            *look_time = reduced_tick_delay(40 + me.random.next_int_bounded(40));
        }
        Goal::TradeWithPlayer => mob.navigation.stop(),
        Goal::WanderToPosition { .. } => {}
        Goal::GuardianAttack => {
            // `GuardianAttackGoal.start`：`attackTime = -10`、停导航、看向目标、needsSync。
            // `GuardianAttackGoal.start`: `attackTime = -10`, stop navigation, look at the
            // target, needsSync.
            mob.guardian.attack_time = -10;
            mob.navigation.stop();
            if let Some(target) = combat_target(me, mob, ctx) {
                let eye = target.eye_position();
                mob.look.set_look_at(eye.x, eye.y, eye.z, 90.0, 90.0);
            }
            mob.needs_sync = true;
        }
        Goal::RandomLookAround {
            rel_x,
            rel_z,
            look_time,
        } => {
            let angle = std::f64::consts::TAU * me.random.next_double();
            *rel_x = angle.cos();
            *rel_z = angle.sin();
            *look_time = 20 + me.random.next_int_bounded(20);
        }
        Goal::Breed { partner, .. } => {
            // `FoxBreedGoal.start`：两只狐狸都 `clearStates`。
            // `FoxBreedGoal.start` clears the states of both foxes.
            if mob.mob_type == super::MobType::Fox
                && let Some(partner) = *partner
            {
                mob.fox.clear_states();
                ctx.emit(
                    crate::entity::ctx::Command::FoxClearStates { target: partner },
                    me,
                );
            }
        }
        Goal::Tempt { player, scare, .. } => {
            if let Some(scare) = scare.as_mut()
                && let Some(found) = player.and_then(|uid| player_by_uid(ctx.blocks(), uid))
            {
                scare.px = found.position.x;
                scare.py = found.position.y;
                scare.pz = found.position.z;
            }
        }
        // `UseItemGoal.start`：主手换成消耗品并 `startUsingItem`；这里把饮水状态设成
        // 对应的 `Drink`，`updatingUsingItem` 从下一刻起推进。
        // `UseItemGoal.start`: set the drinking state; `updatingUsingItem` advances it.
        Goal::SpearUse(g) => g.start(mob),
        Goal::MoveThroughVillage(g) => g.start(me, mob, ctx.blocks()),
        Goal::ResetUniversalAnger { last, alert_others } => {
            *last = mob.last_hurt_by_mob_timestamp;
            super::neutral::reset(me, mob, ctx, *alert_others);
        }
        Goal::UseItem { kind } => {
            super::wandering_trader::use_item_start(me, mob, ctx, *kind == UseItemKind::Milk);
        }
        Goal::HappyGhastTempt { .. } => {
            // `TemptGoal.start` 记录玩家的朝向 / 位置并置 `isRunning=true`；
            // 这里的每刻动作走 `tick_goal`。
            // `TemptGoal.start` records the player's facing and sets isRunning;
            // the per-tick work is in `tick_goal`.
        }
        Goal::HappyGhastFloatAround { distance_to_blocks } => {
            let at = super::happy_ghast::suitable_fly_to_position(
                me,
                mob,
                ctx.blocks(),
                *distance_to_blocks,
            );
            mob.mover.set_wanted_position(at.x, at.y, at.z, 1.0);
        }
        Goal::Float
        | Goal::HappyGhastFloat
        | Goal::OcelotAttack { .. }
        | Goal::LlamaCaravan(_)
        | Goal::Unavailable(_)
        | Goal::SkeletonTrap
        | Goal::CubeFloat
        | Goal::CubeRandomDirection { .. }
        | Goal::CubeKeepJumping
        | Goal::SulfurCubeTempt { .. }
        | Goal::SulfurCubeSearchForItems { .. }
        | Goal::WitchRangedAttack { .. }
        | Goal::SnowGolemRangedAttack { .. }
        | Goal::SquidRandomMovement => {}
        Goal::CubeAttack { grow_tired_timer } => *grow_tired_timer = reduced_tick_delay(300),
        Goal::Swell { target } => {
            // `SwellGoal.start`：停下导航，记住这一刻的目标。
            // `SwellGoal.start`: stop navigating and remember the current target.
            mob.navigation.stop();
            *target = combat_target(me, mob, ctx).map(|found| found.uid);
        }
        Goal::SquidFlee { flee_ticks } => *flee_ticks = 0,
        Goal::RandomStand { .. } => super::equine::random_stand_start(me, mob),
        Goal::RunAroundLikeCrazy { speed, wanted } => {
            super::equine::tame::start(me, mob, ctx, *wanted, *speed)
        }
        Goal::MeleeAttack {
            speed,
            ticks_until_next_attack,
            ticks_until_path_recalc,
            raise_arm_ticks,
            start_path,
            ..
        } => {
            // `FoxMeleeAttackGoal.start`：先取消感兴趣。
            // `FoxMeleeAttackGoal.start` clears the interested flag first.
            if mob.mob_type == super::MobType::Fox {
                mob.fox.set(super::fox::FLAG_INTERESTED, false);
            }
            if let Some(path) = start_path.take() {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_path(ctx.blocks(), &nav, Some(path), *speed);
            }
            *ticks_until_next_attack = 0;
            *ticks_until_path_recalc = 0;
            *raise_arm_ticks = 0;
            // 官方 `MeleeAttackGoal.start()` 显式置真；同一刻的
            // `ZombieAttackGoal.tick()` 会按抬手计时再覆盖。
            mob.aggressive = true;
        }
        Goal::HurtByTarget {
            timestamp,
            unseen_ticks,
        } => {
            *timestamp = mob.last_hurt_by_mob_timestamp;
            let had_target = combat_target(me, mob, ctx).is_some();
            super::zombified_piglin::before_set_target(me, mob, had_target, mob.last_hurt_by_mob);
            super::enderman::set_target(me, mob, mob.last_hurt_by_mob);
            *unseen_ticks = 0;
            // 僵尸一支的 `HurtByTargetGoal(...).setAlertOthers(...)`：叫同类（僵尸叫除了僵尸猪灵
            // 以外的僵尸子类，别的种类只叫自己）。
            // The zombie branch's `HurtByTargetGoal(...).setAlertOthers(...)`: alert kin (a
            // zombie alerts its subclasses except zombified piglins; others only themselves).
            if mob.mob_type.is_zombie() {
                super::zombified_piglin::hurt_by_alert_others(me, mob, ctx);
            }
            // `PolarBearHurtByTargetGoal.start`：幼崽叫来成年北极熊，自己当场 `stop()`。
            // `PolarBearHurtByTargetGoal.start`: a cub alerts the adults and stops at once.
            if mob.mob_type == super::MobType::PolarBear && mob.is_baby() {
                super::polar_bear::alert_adults(me, mob, ctx);
                mob.set_attack_target(None);
            }
            // `PandaHurtByTargetGoal` 带 `setAlertOthers()`，只叫好斗的熊猫。
            // `PandaHurtByTargetGoal` sets `setAlertOthers()`, calling aggressive pandas.
            if mob.mob_type == super::MobType::Panda {
                super::panda::alert_pandas(me, mob, ctx);
            }
            // 五个 illager 的 `HurtByTargetGoal(this, Raider.class).setAlertOthers(new Class[0])`：
            // 女巫没有 `setAlertOthers`，不叫同类。
            //
            // The five illagers' `HurtByTargetGoal(this, Raider.class).setAlertOthers(new
            // Class[0])`; witches do not call `setAlertOthers`, so they stay silent.
            // `Blaze` 的 `HurtByTargetGoal(this).setAlertOthers()` 同样叫同类。
            // `Blaze`'s `HurtByTargetGoal(this).setAlertOthers()` alerts the same kind too.
            if matches!(
                mob.mob_type,
                super::MobType::Pillager
                    | super::MobType::Vindicator
                    | super::MobType::Ravager
                    | super::MobType::Evoker
                    | super::MobType::Illusioner
                    | super::MobType::Blaze
            ) {
                super::raider::alert_same_kind(me, mob, ctx);
            }
            // `Shulker` 的 `HurtByTargetGoal(...).setAlertOthers()`：叫附近的潜影贝。
            // The shulker's `HurtByTargetGoal(...).setAlertOthers()` calls nearby shulkers.
            if matches!(
                mob.mob_type,
                super::MobType::Shulker | super::MobType::Rabbit
            ) {
                super::raider::alert_same_kind(me, mob, ctx);
            }
        }
        // `HurtByTargetGoal.start` 再 `TargetGoal.start`：`unseenTicks` 清零。
        // `HurtByTargetGoal.start`, then `TargetGoal.start` clears `unseenTicks`.
        Goal::LlamaHurtByTarget {
            timestamp,
            unseen_ticks,
        } => {
            *timestamp = mob.last_hurt_by_mob_timestamp;
            super::enderman::set_target(me, mob, mob.last_hurt_by_mob);
            *unseen_ticks = 0;
        }
        // `TraderLlamaDefendWanderingTraderGoal.start`：咬商人打过的那个，再从牵引者
        // 身上重读时间戳。
        // `TraderLlamaDefendWanderingTraderGoal.start`: target whoever hurt the trader
        // and re-read the timestamp from the holder.
        Goal::TraderLlamaDefendWanderingTrader {
            owner_last_hurt_by,
            timestamp,
        } => {
            super::enderman::set_target(me, mob, *owner_last_hurt_by);
            if let Some(uid) = leash::leash_holder(mob) {
                ctx.with_other(uid, &mut |public| {
                    if let KindPublic::Mob(holder) = &public.kind
                        && holder.mob_type == super::MobType::WanderingTrader
                    {
                        *timestamp = holder.last_hurt_by_mob_timestamp;
                    }
                });
            }
        }
        Goal::RangedAttack { .. } => {}
        Goal::WitherDoNothing | Goal::WitherRangedAttack { .. } => {}
        // `WaterAvoidingRandomFlyingGoal.start`：把选好的空中落点装进导航。
        // `WaterAvoidingRandomFlyingGoal.start`: move the navigation to the chosen air spot.
        Goal::WitherRandomFlying { speed, wanted, .. } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
        }
        Goal::NearestAttackableTarget {
            found,
            unseen_ticks,
            ..
        } => {
            let had_target = combat_target(me, mob, ctx).is_some();
            super::zombified_piglin::before_set_target(me, mob, had_target, *found);
            super::enderman::set_target(me, mob, *found);
            *unseen_ticks = 0;
        }
        Goal::RestrictSun => mob.navigation.avoid_sun = true,
        Goal::FleeSun { speed, wanted } => {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, *wanted, *speed);
        }
        // `DoorInteractGoal.start` 记下开门方向，`BreakDoorGoal.start` 清计时。
        Goal::BreakDoor => break_door_start(me, mob, ctx.blocks()),
        Goal::EatBlock { eat_tick } => {
            // `start`：倒计时、实体事件 10（低头动画）、停下导航。
            // `start`: the countdown, entity event 10 (head-down animation), stop navigation.
            *eat_tick = adjusted_tick_delay(false, 40);
            mob.events.push(super::MobEvent::EntityEvent { event: 10 });
            mob.navigation.stop();
        }
        Goal::TurtleEgg { speed } => {
            // `MoveToBlockGoal.start()`：先 `moveMobToBlock()`，再清 `tryTicks`，
            // 最后取 `maxStayTicks = 1200 + nextInt(1200 + nextInt(1200))`。
            if let Some(pos) = mob.turtle_egg_pos {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation.move_to(
                    ctx.blocks(),
                    &nav,
                    Vec3::new(
                        f64::from(pos.x) + 0.5,
                        f64::from(pos.y + 1),
                        f64::from(pos.z) + 0.5,
                    ),
                    *speed,
                );
            }
            mob.turtle_egg_try_ticks = 0;
            let inner = me.random.next_int_bounded(1200);
            mob.turtle_egg_max_stay = 1200 + me.random.next_int_bounded(1200 + inner);
            mob.turtle_egg_reached = false;
            mob.turtle_egg_ticks_since_reached = 0;
        }
        Goal::PandaSit => super::panda::sit_start(me, mob, ctx),
        Goal::PandaLieOnBack => super::panda::lie_start(me, mob),
        Goal::PandaSneeze => mob.panda.sneeze(true),
        Goal::PandaRoll => mob.panda.roll(true),
        Goal::AvoidEntity {
            path, walk_speed, ..
        } => {
            if let Some(path) = path.take() {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_path(ctx.blocks(), &nav, Some(path), *walk_speed);
            }
        }
        Goal::TurtleLayEgg { speed } => super::turtle::lay_egg_start(me, mob, ctx, *speed),
        Goal::TurtleGoHome { .. } => super::turtle::go_home_start(mob),
        Goal::TurtleGoToWater { speed } => super::turtle::go_to_water_start(me, mob, ctx, *speed),
        Goal::TurtleTravel { stuck, .. } => *stuck = super::turtle::travel_start(me, mob, ctx),
    }
}

fn stop_goal(goal: &mut Goal, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    match goal {
        Goal::ResetUniversalAnger { .. } => {}
        Goal::SpearUse(g) => g.stop(me, mob, ctx),
        Goal::MoveThroughVillage(g) => g.stop(me, mob),
        Goal::LlamaCaravan(goal) => goal.stop(me, mob, ctx),
        Goal::SilverfishWakeFriends { .. } => {}
        Goal::SilverfishMergeWithStone { .. } => mob.navigation.stop(),
        Goal::EndermanGaze(goal) => goal.stop(me, mob),
        Goal::EndermanFreeze | Goal::EndermanBlock { .. } => {}
        Goal::Bow(bow) => bow.stop(me, mob, ctx),
        Goal::Breed {
            partner, love_time, ..
        } => {
            *partner = None;
            *love_time = 0;
        }
        Goal::Tempt {
            player, calm_down, ..
        } => {
            *player = None;
            mob.navigation.stop();
            *calm_down = reduced_tick_delay(100);
        }
        Goal::OcelotAttack { target, .. } => {
            *target = None;
            mob.navigation.stop();
        }
        Goal::FollowParent { parent, .. } => *parent = None,
        Goal::Stroll { .. } | Goal::GolemStroll { .. } | Goal::GolemBackToVillage { .. } => {
            mob.navigation.stop()
        }
        Goal::MoveTowardsTarget { target, .. } => super::golem_goals::clear_target(target),
        Goal::OfferFlower { tick, entity } => {
            super::golem_goals::offer_flower_stop(me, mob, ctx, *tick, entity)
        }
        Goal::Avoid(avoid) => avoid.stop(),
        Goal::Fox(goal) => goal.stop_with_world(me, mob, ctx),
        Goal::Phantom(goal) => goal.stop(me, mob, ctx),
        Goal::Shulker(goal) => goal.stop(me, mob, ctx),
        Goal::Tame(goal) => goal.stop(mob),
        Goal::Wolf(goal) => goal.stop(mob),
        Goal::Raider(goal) => goal.stop(me, mob, ctx),
        Goal::Evoker(goal) => goal.stop(me, mob, ctx),
        Goal::Vex(goal) => goal.stop(me, mob, ctx),
        Goal::Blaze(goal) => goal.stop(mob),
        Goal::Ghast(goal) => goal.stop(mob),
        Goal::Illusioner(goal) => goal.stop(me, mob, ctx),
        Goal::Dolphin(goal) => goal.stop(me, mob, ctx),
        Goal::Cat(goal) => goal.stop(me, mob, ctx),
        Goal::Strider(_) => {}
        Goal::Parrot(goal) => goal.stop(mob),
        Goal::Bee(goal) => goal.stop(me, mob, ctx),
        Goal::LeapAtTarget { .. } => {}
        Goal::Swim { .. } => mob.navigation.stop(),
        // `MoveToBlockGoal` 没有覆写 `stop`：不停导航。
        // `MoveToBlockGoal` does not override `stop`, so the navigation keeps going.
        Goal::TurtleLayEgg { .. } | Goal::TurtleGoToWater { .. } => {}
        Goal::TurtleGoHome { .. } => super::turtle::go_home_stop(mob),
        Goal::TurtleTravel { .. } => mob.turtle.travel_pos = None,
        Goal::PufferfishPuff => super::fish::puff_stop(mob),
        Goal::FollowFlock { .. } => super::fish::flock_stop(mob, ctx, me),
        Goal::LookAtPlayer { look_at, .. }
        | Goal::LookAtMob { look_at, .. }
        | Goal::LookAtTradingPlayer { look_at, .. }
        | Goal::Interact { look_at, .. } => *look_at = None,
        Goal::TradeWithPlayer => mob.villager.set_trading_player(None),
        Goal::WanderToPosition { .. } => {
            mob.wandering_trader.wander_target = None;
            mob.navigation.stop();
        }
        Goal::GuardianAttack => {
            // `GuardianAttackGoal.stop`：清元数据、清目标、`randomStrollGoal.trigger()`。
            // `GuardianAttackGoal.stop`: clear metadata and target, trigger the stroll.
            mob.guardian.attack_target = 0;
            mob.set_attack_target(None);
            mob.guardian.stroll_triggered = true;
        }
        // `MoveTowardsRestrictionGoal` 不覆写 `stop`。
        // `MoveTowardsRestrictionGoal` does not override `stop`.
        Goal::MoveTowardsRestriction { .. } => {}
        Goal::Swell { target } => *target = None,
        Goal::Float
        | Goal::HappyGhastFloat
        | Goal::HappyGhastFloatAround { .. }
        | Goal::RabbitRaid(_)
        | Goal::ClimbOnTopOfPowderSnow
        | Goal::Panic { .. }
        | Goal::RandomLookAround { .. }
        | Goal::Unavailable(_)
        | Goal::SkeletonTrap
        | Goal::CubeFloat
        | Goal::CubeAttack { .. }
        | Goal::CubeRandomDirection { .. }
        | Goal::CubeKeepJumping
        | Goal::SulfurCubeSearchForItems { .. }
        | Goal::DrownedGoToWater { .. }
        | Goal::RandomStroll { .. }
        | Goal::RandomStand { .. }
        | Goal::RunAroundLikeCrazy { .. } => {}
        // `TargetGoal.stop`：`setTarget(null)`。 / `TargetGoal.stop`: `setTarget(null)`.
        Goal::WitchHealRaiders { found, .. } => {
            super::enderman::set_target(me, mob, None);
            *found = None;
        }
        Goal::SulfurCubeTempt { player, calm_down } => {
            *calm_down = reduced_tick_delay(100);
            *player = None;
            super::sulfur_cube::stop_tempt(mob);
        }
        Goal::HappyGhastTempt {
            player, calm_down, ..
        } => {
            *calm_down = reduced_tick_delay(100);
            *player = None;
            super::happy_ghast::tempt_stop(mob);
        }
        // `DrownedSwimUpGoal.stop` 关掉「正在找陆地」。
        Goal::DrownedSwimUp { .. } => mob.searching_for_land = false,
        // `DrownedGoToBeachGoal.stop` 只调 `super.stop()`，而 `MoveToBlockGoal` 没有覆写
        // `stop`，所以官方这一步什么都不做。
        //
        // `DrownedGoToBeachGoal.stop` only calls `super.stop()`, and `MoveToBlockGoal` does
        // not override `stop`, so vanilla does nothing here.
        Goal::DrownedGoToBeach { .. } => {}
        Goal::WitchRangedAttack {
            target,
            attack_time,
            see_time,
        }
        | Goal::SnowGolemRangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            *target = None;
            *see_time = 0;
            *attack_time = -1;
        }
        Goal::RestrictSun => mob.navigation.avoid_sun = false,
        // `TargetGoal.stop`：`setTarget(null)`，`targetMob = null`。
        Goal::HurtByTarget { .. }
        | Goal::LlamaHurtByTarget { .. }
        | Goal::TraderLlamaDefendWanderingTrader { .. }
        | Goal::DefendVillageTarget { .. } => super::enderman::set_target(me, mob, None),
        // `UseItemGoal.stop`：清主手，播喝完音效（音高 `0.9 + nextFloat * 0.2`）。
        // 饮水状态在 `updatingUsingItem` 完成时已经清空。
        // `UseItemGoal.stop`: clear the main hand and play the finish sound (pitch
        // `0.9 + nextFloat * 0.2`); the drink state was already cleared on completion.
        Goal::UseItem { kind } => {
            super::wandering_trader::use_item_stop(me, mob, ctx, *kind == UseItemKind::Milk);
        }
        Goal::RangedAttack {
            target,
            attack_time,
            see_time,
        }
        | Goal::WitherRangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            *target = None;
            *see_time = 0;
            *attack_time = -1;
        }
        Goal::WitherDoNothing | Goal::WitherRandomFlying { .. } => {}
        // `DrownedTridentAttackGoal.stop`：清目标，`setAggressive(false)` +
        // `stopUsingItem()`。
        // `DrownedTridentAttackGoal.stop`: clear the target, `setAggressive(false)`
        // and `stopUsingItem()`.
        Goal::DrownedTridentAttack {
            target,
            attack_time,
            see_time,
        } => {
            *target = None;
            *see_time = 0;
            *attack_time = -1;
            mob.aggressive = false;
            let was_using = mob.using_item_flags & 1 != 0;
            mob.using_item_flags &= !1;
            if was_using {
                // `useItem` 是开始时那把三叉戟；手里已经空了就按缺省组件算。
                // `useItem` is the trident from the start; with an empty hand use its
                // default components.
                let held = mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand);
                let trident;
                let used = if held.is_empty() {
                    trident =
                        mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::TRIDENT, 1);
                    &trident
                } else {
                    held
                };
                living::cause_use_vibration(
                    me,
                    ctx,
                    used,
                    crate::game_event::GameEvent::ItemInteractFinish,
                );
            }
        }
        Goal::NearestAttackableTarget { found, .. } => {
            super::enderman::set_target(me, mob, None);
            *found = None;
        }
        Goal::MeleeAttack { .. } => {
            // `MeleeAttackGoal.stop()`：目标是创造或旁观模式的玩家才清掉
            // （`NO_CREATIVE_OR_SPECTATOR`），普通玩家目标保留。
            let excluded = mob
                .target
                .and_then(|uid| player_by_uid(ctx.blocks(), uid))
                .is_some_and(|player| player.creative || player.spectator);
            if excluded {
                super::enderman::set_target(me, mob, None);
            }
            // `PolarBearMeleeAttackGoal.stop`：先放下身子。
            // `PolarBearMeleeAttackGoal.stop`: drop down first.
            mob.polar_bear.standing = false;
            mob.aggressive = false;
            mob.navigation.stop();
        }
        Goal::FleeSun { .. } | Goal::SquidRandomMovement | Goal::SquidFlee { .. } => {}
        // `BreakDoorGoal.stop`：清掉裂纹（`lastBreakProgress` 不重置）。
        Goal::BreakDoor => break_door_stop(me, mob, ctx),
        Goal::EatBlock { eat_tick } => *eat_tick = 0,
        Goal::TurtleEgg { .. } => {
            // `RemoveBlockGoal.stop`：落地前的摔落距离按 1 格算。
            me.fall_distance = 1.0;
        }
        Goal::PandaSit => super::panda::sit_stop(me, mob, ctx),
        Goal::PandaLieOnBack => super::panda::lie_stop(me, mob),
        Goal::PandaSneeze | Goal::PandaRoll => {}
        Goal::AvoidEntity { avoid, path, .. } => {
            *avoid = None;
            *path = None;
        }
    }
}

pub(super) fn tick_goal(goal: &mut Goal, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    match goal {
        Goal::SilverfishWakeFriends { look_for_friends } => {
            *look_for_friends -= 1;
            if *look_for_friends <= 0 {
                super::silverfish::wake_tick(me, mob, ctx);
            }
        }
        Goal::SilverfishMergeWithStone { .. } => {}
        Goal::EndermanGaze(goal) => goal.tick(me, mob, ctx),
        Goal::EndermanFreeze => {
            if let Some(player) = mob.target.and_then(|uid| player_by_uid(ctx.blocks(), uid)) {
                let eye = player.eye_position();
                mob.look.set_look_at_default(eye.x, eye.y, eye.z);
            }
        }
        Goal::EndermanBlock { place } => super::enderman::sample_block(me, mob, *place),
        Goal::EatBlock { eat_tick } => eat_block_tick(eat_tick, me, mob, ctx),
        Goal::CubeFloat => {
            if me.random.next_float() < 0.8 {
                mob.jump.jump = true;
            }
            super::slime::set_wanted_movement(mob, 1.2);
        }
        Goal::CubeAttack { .. } => {
            let target = combat_target(me, mob, ctx);
            super::slime::attack_tick(me, mob, target);
        }
        Goal::CubeRandomDirection {
            chosen_degrees,
            next_randomize_time,
        } => {
            *next_randomize_time -= 1;
            if *next_randomize_time <= 0 {
                *next_randomize_time =
                    adjusted_tick_delay(false, 40 + me.random.next_int_bounded(60));
                *chosen_degrees = me.random.next_int_bounded(360) as f32;
            }
            mob.cube.move_y_rot = *chosen_degrees;
            mob.cube.aggressive = false;
        }
        Goal::CubeKeepJumping => super::slime::set_wanted_movement(mob, 1.0),
        Goal::SulfurCubeTempt { player, .. } => {
            let Some(found) = player.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                return;
            };
            mob.look.set_look_at(
                found.position.x,
                found.eye_y(),
                found.position.z,
                (super::control::MAX_HEAD_Y_ROT + 20) as f32,
                max_head_x_rot(mob),
            );
            if me.position.distance_to_sqr(found.position) < 1.0 {
                super::sulfur_cube::stop_tempt(mob);
            } else {
                living::look_at(me, mob, CombatTarget::player(found, false), 10.0);
                mob.cube.move_y_rot = me.y_rot;
                mob.cube.aggressive = true;
            }
        }
        Goal::SulfurCubeSearchForItems { target } => {
            let Some(uid) = *target else { return };
            let mut position = None;
            ctx.with_other(uid, &mut |other| position = Some(other.position));
            let Some(position) = position else { return };
            let dy = position.y - living::eye_y(me, mob);
            let dx = position.x - me.position.x;
            let dz = position.z - me.position.z;
            let horizontal = (dx * dx + dz * dz).sqrt();
            let degrees = |radians: f64| radians * f64::from(180.0_f32 / std::f32::consts::PI);
            let yaw = degrees(mc_bamboo_core::mth::atan2(dz, dx)) as f32 - 90.0;
            let pitch = -degrees(mc_bamboo_core::mth::atan2(dy, horizontal)) as f32;
            mob.x_rot = super::control::rotate_towards(mob.x_rot, pitch, 10.0);
            me.y_rot = super::control::rotate_towards(me.y_rot, yaw, 10.0);
            mob.cube.move_y_rot = me.y_rot;
        }
        // `DrownedSwimUpGoal.tick`：离终点够近或没有路径时，朝海平面方向重新找点。
        Goal::DrownedSwimUp { speed, stuck } => {
            let sea = f64::from(ctx.blocks().sea_level());
            if me.position.y < sea - 1.0
                && (mob.navigation.is_done() || super::drowned::close_to_next_pos(me, mob))
            {
                let towards = Vec3::new(me.position.x, sea - 1.0, me.position.z);
                let Some(next) = pos_towards(
                    me,
                    mob,
                    ctx.blocks(),
                    4,
                    8,
                    towards,
                    std::f64::consts::FRAC_PI_2,
                ) else {
                    *stuck = true;
                    return;
                };
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation.move_to(ctx.blocks(), &nav, next, *speed);
            }
        }
        // `MoveToBlockGoal.tick`：走到目标块上方，够不到就计一次尝试，每 40 次重算路径。
        //
        // `MoveToBlockGoal.tick`: step onto the block above the target; count a try when it
        // is out of reach and recompute the path every forty.
        Goal::DrownedGoToBeach {
            speed,
            try_ticks,
            block_pos,
            reached_target,
            ..
        } => {
            let Some(pos) = *block_pos else {
                return;
            };
            let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
            let dx = f64::from(above.x) + 0.5 - me.position.x;
            let dy = f64::from(above.y) + 0.5 - me.position.y;
            let dz = f64::from(above.z) + 0.5 - me.position.z;
            if dx * dx + dy * dy + dz * dz >= 1.0 {
                *reached_target = false;
                *try_ticks += 1;
                if *try_ticks % 40 == 0 {
                    let nav = living::nav_mob(me, mob, ctx.blocks());
                    mob.navigation.move_to(
                        ctx.blocks(),
                        &nav,
                        Vec3::new(
                            f64::from(above.x) + 0.5,
                            f64::from(above.y),
                            f64::from(above.z) + 0.5,
                        ),
                        *speed,
                    );
                }
            } else {
                *reached_target = true;
                *try_ticks -= 1;
            }
        }
        // `RangedAttackGoal.tick`：视线、距离、导航、注视，再按 60 刻的间隔攻击。
        //
        // `RangedAttackGoal.tick`: line of sight, distance, navigation, look, then attack every 60 ticks.
        Goal::WitchRangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            let Some((target, _)) = target.and_then(|uid| target_view(ctx, uid)) else {
                return;
            };
            let dist_sqr = me.position.distance_to_sqr(target.position);
            let has_los =
                living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position());
            if has_los {
                *see_time += 1;
            } else {
                *see_time = 0;
            }
            let radius = 10.0_f64;
            if dist_sqr <= radius * radius && *see_time >= 5 {
                mob.navigation.stop();
            } else {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_entity(ctx.blocks(), &nav, target.position, 1.0, 1);
            }
            let eye = target.eye_position();
            mob.look
                .set_look_at(target.position.x, eye.y, target.position.z, 30.0, 30.0);
            *attack_time -= 1;
            if *attack_time == 0 {
                if !has_los {
                    return;
                }
                let dist = (dist_sqr.sqrt() / radius) as f32;
                let power = mth::clamp_f32(dist, 0.1, 1.0);
                super::witch::perform_ranged_attack(me, mob, ctx, target, power);
                // `attackIntervalMin == attackIntervalMax == 60`。
                // `attackIntervalMin == attackIntervalMax == 60`.
                *attack_time = 60;
            } else if *attack_time < 0 {
                // `Mth.floor(Mth.lerp(d, 60, 60))` 恒等于 60。
                // `Mth.floor(Mth.lerp(d, 60, 60))` is always 60.
                *attack_time = 60;
            }
        }
        Goal::SnowGolemRangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            let Some((target, _)) = target.and_then(|uid| target_view(ctx, uid)) else {
                return;
            };
            let dist_sqr = me.position.distance_to_sqr(target.position);
            let radius = super::snow_golem::attack_radius();
            let has_los =
                living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position());
            if has_los {
                *see_time += 1;
            } else {
                *see_time = 0;
            }
            if dist_sqr <= radius * radius && *see_time >= 5 {
                mob.navigation.stop();
            } else {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_entity(ctx.blocks(), &nav, target.position, 1.25, 1);
            }
            let eye = target.eye_position();
            mob.look
                .set_look_at(target.position.x, eye.y, target.position.z, 30.0, 30.0);
            *attack_time -= 1;
            if *attack_time == 0 {
                if !has_los {
                    return;
                }
                super::snow_golem::perform_ranged_attack(me, mob, ctx, target);
                *attack_time = 20;
            } else if *attack_time < 0 {
                *attack_time = 20;
            }
        }
        Goal::Swell { target } => swell_tick(*target, me, mob, ctx),
        Goal::SquidRandomMovement => super::squid::random_movement_tick(me, mob),
        Goal::SquidFlee { flee_ticks } => super::squid::flee_tick(flee_ticks, me, mob, ctx),
        Goal::Bow(bow) => {
            if let Some(target) = combat_target(me, mob, ctx) {
                bow.tick(me, mob, ctx, target);
            }
        }
        Goal::Float | Goal::HappyGhastFloat => {
            if me.random.next_float() < 0.8 {
                mob.jump.jump = true;
            }
        }
        Goal::HappyGhastTempt { player, .. } => {
            // `TemptGoal.tick`：看向玩家，然后按 `ForNonPathfinders` 的
            // 插值把目标点交给自己的移动控制。
            // `TemptGoal.tick`: look at the player, then hand the interpolated
            // point to the move control like `ForNonPathfinders` does.
            let Some(found) = player.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                return;
            };
            let eye = found.eye_position();
            mob.look.set_look_at(eye.x, eye.y, eye.z, (super::control::MAX_HEAD_Y_ROT + 20) as f32, max_head_x_rot(mob));
            if me.position.distance_to_sqr(found.position) < 7.0 * 7.0 {
                super::happy_ghast::tempt_stop(mob);
            } else {
                super::happy_ghast::tempt_navigate(me, mob, eye, 1.0);
            }
        }
        Goal::HappyGhastFloatAround { .. } => {}
        // 没有每刻逻辑的目标（`tick()` 是空方法）。
        Goal::DrownedGoToWater { .. }
        | Goal::RandomStroll { .. }
        | Goal::WitchHealRaiders { .. } => {}
        Goal::Breed {
            speed,
            partner,
            love_time,
        } => {
            let Some(other) = partner.and_then(|uid| ctx.other(uid)) else {
                return;
            };
            let KindPublic::Mob(mate) = &other.kind else {
                return;
            };
            let eye = other.position.y + f64::from(mate.eye_height);
            mob.look.set_look_at(
                other.position.x,
                eye,
                other.position.z,
                10.0,
                max_head_x_rot(mob),
            );
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation
                .move_to_entity(ctx.blocks(), nav.with_random(&mut me.random), other.position, *speed, 1);
            *love_time += 1;
            // `BreedGoal.tick`：累计 `adjustedTickDelay(60)` 刻且距离小于 3 格时生小牛。
            // 非每刻目标把 60 折成 30，因为整套目标隔刻才跑一次。
            if *love_time >= reduced_tick_delay(60)
                && me.position.distance_to_sqr(other.position) < 9.0
            {
                // 在本刻目标选择器跑完后处理，见 `Mob::pending_breed`。
                // Process after the goal selector in this same tick, see `Mob::pending_breed`.
                mob.pending_breed = Some(other.uid);
            }
        }
        Goal::Tempt { speed, player, .. } => {
            let Some(player) = player.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                return;
            };
            mob.look.set_look_at(
                player.position.x,
                player.eye_y(),
                player.position.z,
                (super::control::MAX_HEAD_Y_ROT + 20) as f32,
                max_head_x_rot(mob),
            );
            if me.position.distance_to_sqr(player.position) < 2.5 * 2.5 {
                mob.navigation.stop();
            } else {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_entity(ctx.blocks(), nav.with_random(&mut me.random), player.position, *speed, 1);
            }
        }
        Goal::OcelotAttack {
            target,
            attack_time,
        } => super::ocelot::attack_tick(*target, attack_time, me, mob, ctx),
        Goal::FollowParent {
            speed,
            parent,
            time_to_recalc_path,
        } => {
            *time_to_recalc_path -= 1;
            if *time_to_recalc_path > 0 {
                return;
            }
            *time_to_recalc_path = reduced_tick_delay(10);
            if let Some(other) = parent.and_then(|uid| ctx.other(uid)) {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                mob.navigation
                    .move_to_entity(ctx.blocks(), nav.with_random(&mut me.random), other.position, *speed, 1);
            }
        }
        Goal::LookAtPlayer {
            look_at, look_time, ..
        }
        | Goal::LookAtTradingPlayer {
            look_at, look_time, ..
        }
        | Goal::Interact {
            look_at, look_time, ..
        } => {
            let Some(player) = look_at.and_then(|uid| player_by_uid(ctx.blocks(), uid)) else {
                return;
            };
            if !player.alive {
                return;
            }
            // 潜影贝的 `LookAtPlayerGoal(..., onlyHorizontal = true)` 看自己眼睛的高度。
            // The shulker's `LookAtPlayerGoal(..., onlyHorizontal = true)` keeps its own eye height.
            let y = if mob.mob_type == super::MobType::Shulker {
                living::eye_y(me, mob)
            } else {
                player.eye_y()
            };
            mob.look.set_look_at(
                player.position.x,
                y,
                player.position.z,
                super::control::HEAD_ROT_SPEED as f32,
                max_head_x_rot(mob),
            );
            *look_time -= 1;
        }
        Goal::TradeWithPlayer => {}
        Goal::WanderToPosition { speed, .. } => {
            if let Some(target) = mob.wandering_trader.wander_target
                && mob.navigation.is_done()
            {
                let nav = living::nav_mob(me, mob, ctx.blocks());
                let dest = if !closer_to_center_than(target, me.position, 10.0) {
                    let dir = Vec3::new(
                        f64::from(target.x) - me.position.x,
                        f64::from(target.y) - me.position.y,
                        f64::from(target.z) - me.position.z,
                    )
                    .normalize();
                    dir.scale(10.0).add(me.position)
                } else {
                    Vec3::new(
                        f64::from(target.x),
                        f64::from(target.y),
                        f64::from(target.z),
                    )
                };
                mob.navigation.move_to(ctx.blocks(), &nav, dest, *speed);
            }
        }
        Goal::LookAtMob {
            look_at, look_time, ..
        } => {
            let Some((target, alive)) = look_at.and_then(|uid| target_view(ctx, uid)) else {
                return;
            };
            if !alive {
                return;
            }
            let eye = target.eye_position();
            mob.look.set_look_at(
                eye.x,
                eye.y,
                eye.z,
                super::control::HEAD_ROT_SPEED as f32,
                max_head_x_rot(mob),
            );
            *look_time -= 1;
        }
        Goal::GuardianAttack => {
            // `GuardianAttackGoal.tick`。
            let Some(target) = combat_target(me, mob, ctx) else {
                return;
            };
            mob.navigation.stop();
            let eye = target.eye_position();
            mob.look.set_look_at(eye.x, eye.y, eye.z, 90.0, 90.0);
            let uid = target.uid;
            if !super::guardian::laser_line_of_sight(me, mob, ctx.blocks(), uid, eye) {
                mob.set_attack_target(None);
                return;
            }
            mob.guardian.attack_time += 1;
            if mob.guardian.attack_time == 0 {
                // `setActiveAttackTarget(target.getId())`，非静音广播实体事件 21。
                // `setActiveAttackTarget(target.getId())`, broadcast entity event 21
                // unless silent.
                mob.guardian.attack_target = uid;
                if !mob.silent {
                    mob.events.push(super::MobEvent::EntityEvent { event: 21 });
                }
            } else if mob.guardian.attack_time >= guardian_attack_duration(mob) {
                // 伤害基值 1，困难 +2，远古 +2。
                // Base damage 1, +2 on hard, +2 for the elder guardian.
                let damage = super::guardian::laser_damage(
                    mob.mob_type == super::MobType::ElderGuardian,
                    ctx.blocks().difficulty() == 3,
                );
                // 第一次伤害：`damageSources().indirectMagic(guardian, guardian)`。
                // First hit: `damageSources().indirectMagic(guardian, guardian)`.
                let mut source =
                    super::DamageSource::environment(super::DamageKind::IndirectMagic)
                        .with_non_player_cause(true);
                source.attacker = Some(me.id);
                source.direct = Some(me.id);
                source.attacker_uuid = Some(me.uuid);
                source.position = Some(me.position);
                if player_by_uid(ctx.blocks(), uid).is_some() {
                    ctx.emit(
                        Command::HurtPlayer {
                            target: uid,
                            source,
                            amount: damage,
                        },
                        me,
                    );
                } else {
                    ctx.emit(
                        Command::HurtMob {
                            target: uid,
                            source,
                            amount: damage,
                            on_hit: None,
                        },
                        me,
                    );
                }
                // 第二次伤害：`Mob.doHurtTarget`，用近战攻击力。
                // Second hit: `Mob.doHurtTarget`, using the melee attack damage.
                living::do_hurt_target(me, mob, ctx, uid);
                mob.set_attack_target(None);
            }
        }
        Goal::RandomLookAround {
            rel_x,
            rel_z,
            look_time,
        } => {
            *look_time -= 1;
            let eye = me.position.y + f64::from(mob.eye_height);
            mob.look.set_look_at(
                me.position.x + *rel_x,
                eye,
                me.position.z + *rel_z,
                super::control::HEAD_ROT_SPEED as f32,
                max_head_x_rot(mob),
            );
        }
        Goal::Panic { speed, .. } if mob.mob_type == super::MobType::Rabbit => {
            super::rabbit::set_speed_modifier(me, mob, *speed);
        }
        Goal::RabbitRaid(raid) => raid.tick(me, mob, ctx),
        Goal::ClimbOnTopOfPowderSnow => mob.jump.jump = true,
        Goal::Avoid(avoid) => avoid.tick(me, mob, ctx),
        Goal::Fox(goal) => goal.tick(me, mob, ctx),
        Goal::Phantom(goal) => goal.tick(me, mob, ctx),
        Goal::Shulker(goal) => goal.tick(me, mob, ctx),
        Goal::Tame(goal) => goal.tick(me, mob, ctx),
        Goal::Wolf(goal) => goal.tick(me, mob, ctx),
        Goal::Raider(goal) => goal.tick(me, mob, ctx),
        Goal::Evoker(goal) => goal.tick(me, mob, ctx),
        Goal::Vex(goal) => goal.tick(me, mob, ctx),
        Goal::Blaze(goal) => goal.tick(me, mob, ctx),
        Goal::Ghast(goal) => goal.tick(me, mob, ctx),
        Goal::Illusioner(goal) => goal.tick(me, mob, ctx),
        Goal::Dolphin(goal) => goal.tick(me, mob, ctx),
        Goal::Cat(goal) => goal.tick(me, mob, ctx),
        Goal::Strider(goal) => goal.tick(me, mob, ctx),
        Goal::Parrot(goal) => goal.tick(me, mob, ctx),
        Goal::Bee(goal) => goal.tick(me, mob, ctx),
        // `TamableAnimalPanicGoal.tick`：能走向主人且离得远时先瞬移过去。
        // `TamableAnimalPanicGoal.tick` teleports to a distant owner first.
        Goal::Panic { .. } if super::tame::is_tamable(mob.mob_type) => {
            let view = ctx.blocks();
            if !super::tame::unable_to_move_to_owner(me, mob, view)
                && super::tame::should_try_teleport_to_owner(me, mob, view)
            {
                super::tame::try_to_teleport_to_owner(me, mob, view);
            }
        }
        Goal::Panic { .. } | Goal::Stroll { .. } => {}
        Goal::OfferFlower { tick, entity } => {
            super::golem_goals::offer_flower_tick(mob, ctx, tick, *entity)
        }
        Goal::ResetUniversalAnger { .. } => {}
        Goal::SpearUse(g) => g.tick(me, mob, ctx),
        Goal::MoveThroughVillage(_) => {}
        Goal::LlamaCaravan(goal) => goal.tick(me, mob, ctx),
        Goal::RunAroundLikeCrazy { .. } => super::equine::tame::tick(me, mob, ctx),
        Goal::Swim { .. } | Goal::PufferfishPuff => {}
        Goal::FollowFlock { time_to_recalc, .. } => {
            super::fish::flock_tick(time_to_recalc, me, mob, ctx)
        }
        Goal::SkeletonTrap => {
            let command = super::skeleton_horse::trap_tick(me, mob, ctx);
            ctx.emit(crate::entity::ctx::Command::SkeletonTrap(command), me);
        }
        Goal::Unavailable(_)
        | Goal::MoveTowardsRestriction { .. }
        | Goal::GolemStroll { .. }
        | Goal::GolemBackToVillage { .. }
        | Goal::MoveTowardsTarget { .. }
        | Goal::DefendVillageTarget { .. }
        | Goal::HurtByTarget { .. }
        | Goal::LlamaHurtByTarget { .. }
        | Goal::LeapAtTarget { .. }
        | Goal::RestrictSun
        | Goal::RandomStand { .. }
        // `UseItemGoal` 不覆写 `tick`。
        // `UseItemGoal` does not override `tick`.
        | Goal::UseItem { .. }
        // `TargetGoal` 没有 `tick`：`unseenTicks` 只在 `canContinueToUse` 里按视线刷新。
        // `TargetGoal` has no `tick`: `unseenTicks` is only refreshed by line of sight in
        // `canContinueToUse`, so ticking the target goal here is a no-op.
        | Goal::NearestAttackableTarget { .. }
        | Goal::TraderLlamaDefendWanderingTrader { .. } => {}
        Goal::RangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            // 官方隔刻也照样 tick，不再查目标活不活。
            // Vanilla ticks on off ticks too without re-checking that the target lives.
            if let Some((target, _)) = target.and_then(|uid| target_view(ctx, uid)) {
                super::equine::ranged_attack_tick(me, mob, ctx, target, attack_time, see_time);
            }
        }
        // 凋灵的 `RangedAttackGoal.tick`：追目标、盯住、每 40 刻射主头。
        // The wither's `RangedAttackGoal.tick`: chase, look, fire the main head every 40 ticks.
        Goal::WitherRangedAttack {
            target,
            attack_time,
            see_time,
        } => {
            if let Some((target, _)) = target.and_then(|uid| target_view(ctx, uid)) {
                super::wither::ranged_attack_tick(me, mob, ctx, target, attack_time, see_time);
            }
        }
        Goal::WitherDoNothing | Goal::WitherRandomFlying { .. } => {}
        Goal::DrownedTridentAttack {
            target,
            attack_time,
            see_time,
        } => {
            if let Some((target, _)) = target.and_then(|uid| target_view(ctx, uid)) {
                super::drowned::ranged_attack_tick(
                    me,
                    mob,
                    ctx,
                    target,
                    attack_time,
                    see_time,
                );
            }
        }
        Goal::MeleeAttack {
            speed,
            ticks_until_next_attack,
            ticks_until_path_recalc,
            pathed_target,
            raise_arm_ticks,
            track_target,
            ..
        } => {
            let Some(target) = combat_target(me, mob, ctx) else {
                return;
            };
            mob.look.set_look_at(
                target.position.x,
                target.eye_y(),
                target.position.z,
                30.0,
                30.0,
            );
            *ticks_until_path_recalc = (*ticks_until_path_recalc - 1).max(0);
            // 官方 `MeleeAttackGoal.tick`：三个短路串行，
            // `nextFloat` 只在「pathed 非零且目标离它 < 1」时被求值。
            // `followingTargetEvenIfNotSeen` 为假（僵尸、骷髅、苦力怕都是）时，
            // 最前面还有一条「看得见目标」：看不见就不重算路径，也不取随机数。
            // With `followingTargetEvenIfNotSeen` false (zombies, skeletons, creepers) a
            // line-of-sight check comes first: unseen targets cause no repath and no draws.
            let visible = *track_target
                || living::has_line_of_sight(
                    me,
                    mob,
                    ctx.blocks(),
                    target.uid,
                    target.eye_position(),
                );
            if visible
                && *ticks_until_path_recalc == 0
                && (*pathed_target == Vec3::default()
                    || target.position.distance_to_sqr(*pathed_target) >= 1.0
                    || me.random.next_float() < 0.05)
            {
                *pathed_target = target.position;
                *ticks_until_path_recalc = 4 + me.random.next_int_bounded(7);
                let distance = me.position.distance_to_sqr(target.position);
                if distance > 1024.0 {
                    *ticks_until_path_recalc += 10;
                } else if distance > 256.0 {
                    *ticks_until_path_recalc += 5;
                }
                let nav = living::nav_mob(me, mob, ctx.blocks());
                if !mob
                    .navigation
                    .move_to_entity(ctx.blocks(), nav.with_random(&mut me.random), target.position, *speed, 0)
                {
                    *ticks_until_path_recalc += 15;
                }
                *ticks_until_path_recalc = adjusted_tick_delay(true, *ticks_until_path_recalc);
            }
            *ticks_until_next_attack = (*ticks_until_next_attack - 1).max(0);
            if mob.mob_type == super::MobType::PolarBear {
                super::polar_bear::check_and_perform_attack(
                    ticks_until_next_attack,
                    me,
                    mob,
                    ctx,
                    target,
                );
            } else if *ticks_until_next_attack == 0
                && within_melee_range(me, mob, target, ctx)
                && living::has_line_of_sight(
                    me,
                    mob,
                    ctx.blocks(),
                    target.uid,
                    target.eye_position(),
                )
            {
                *ticks_until_next_attack = adjusted_tick_delay(true, 20);
                if mob.mob_type != super::MobType::Fox {
                    super::swing::attack(me.tick_count, mob);
                }
                if mob.mob_type == super::MobType::IronGolem {
                    super::iron_golem::do_hurt_target(me, mob, ctx, target);
                } else {
                    super::living::do_hurt_target(me, mob, ctx, target.uid);
                }
                // `FoxMeleeAttackGoal.checkAndPerformAttack`：不挥手，咬一口出声。
                // `FoxMeleeAttackGoal.checkAndPerformAttack`: no swing, a bite sound.
                if mob.mob_type == super::MobType::Fox {
                    living::play_sound(me, mob, "minecraft:entity.fox.bite", 1.0, 1.0);
                }
            }
            // `ZombieAttackGoal.tick`：`super.tick()` 之后抬手计时加一，按新的
            // `ticksUntilNextAttack` 决定举不举手。
            if matches!(
                mob.mob_type,
                super::MobType::Zombie | super::MobType::ZombieVillager | super::MobType::Husk | super::MobType::Drowned | super::MobType::ZombifiedPiglin
            ) {
                *raise_arm_ticks += 1;
                mob.aggressive = *raise_arm_ticks >= 5
                    && *ticks_until_next_attack < adjusted_tick_delay(true, 20) / 2;
            }
        }
        Goal::FleeSun { .. } => {}
        Goal::BreakDoor => break_door_tick(me, mob, ctx),
        Goal::TurtleEgg { speed } => {
            let Some(egg) = mob.turtle_egg_pos else {
                return;
            };
            // `MoveToBlockGoal.tick`：目标格是蛋的上方，`closerToCenterThan`
            // 按 1.14 的欧氏距离（含 Y）判定；没到时每 40 个尝试刻才重算一次路径。
            let target = egg.above();
            let centre = Vec3::new(
                f64::from(target.x) + 0.5,
                f64::from(target.y) + 0.5,
                f64::from(target.z) + 0.5,
            );
            if me.position.distance_to_sqr(centre) >= 1.14 * 1.14 {
                mob.turtle_egg_reached = false;
                mob.turtle_egg_try_ticks += 1;
                if mob.turtle_egg_try_ticks % 40 == 0 {
                    let nav = living::nav_mob(me, mob, ctx.blocks());
                    mob.navigation.move_to(
                        ctx.blocks(),
                        &nav,
                        Vec3::new(
                            f64::from(target.x) + 0.5,
                            f64::from(target.y),
                            f64::from(target.z) + 0.5,
                        ),
                        *speed,
                    );
                }
            } else {
                mob.turtle_egg_reached = true;
                mob.turtle_egg_try_ticks -= 1;
            }
            // `RemoveBlockGoal.tick`：到达目标且脚边找得到蛋时，先往上一跳、撒蛋壳，
            // 隔刻往下压并每 6 刻响一次啄蛋声，超过 60 刻把蛋移除、冒烟。
            // `RemoveBlockGoal.tick`: once arrived with an egg at its feet, hop up and scatter
            // egg shells, press down every other tick with a sound every 6, and past 60 ticks
            // remove the egg in a puff of smoke.
            let found = turtle_egg_at(ctx.blocks(), me.block_position());
            if !mob.turtle_egg_reached {
                return;
            }
            let Some(pos) = found else {
                return;
            };
            let since = mob.turtle_egg_ticks_since_reached;
            if since > 0 {
                me.delta = Vec3::new(me.delta.x, 0.3, me.delta.z);
                let mut spread = || (f64::from(me.random.next_float()) - 0.5) * 0.08;
                let offset = Vec3::new(spread(), spread(), spread());
                mob.events.push(super::MobEvent::Particles {
                    particle: particle_type::ITEM,
                    item: Some(mc_bamboo_data::items::EGG),
                    position: Vec3::new(
                        f64::from(pos.x) + 0.5,
                        f64::from(pos.y) + 0.7,
                        f64::from(pos.z) + 0.5,
                    ),
                    offset,
                    speed: 0.15,
                    count: 3,
                });
            }
            if since % 2 == 0 {
                me.delta = Vec3::new(me.delta.x, -0.3, me.delta.z);
                if since % 6 == 0 {
                    // `ZombieAttackTurtleEggGoal.playDestroyProgressSound`：放在目标蛋上，
                    // 音高取生物自己的随机数。
                    let pitch = 0.9 + me.random.next_float() * 0.2;
                    ctx.emit(
                        crate::entity::ctx::Command::MobBlockSound {
                            pos: egg,
                            sound: "minecraft:entity.zombie.destroy_egg",
                            source: mc_bamboo_data::sounds::HOSTILE,
                            volume: 0.5,
                            pitch,
                        },
                        me,
                    );
                }
            }
            if since > 60 {
                // `level.removeBlock(pos, false)`：只换成流体或空气，没有 2001 事件。
                ctx.emit(crate::entity::ctx::Command::RemoveMobBlock { pos }, me);
                // 20 团烟雾，每团三个生物随机数的高斯偏移。
                for _ in 0..20 {
                    let mut drift = || me.random.next_gaussian() * 0.02;
                    let offset = Vec3::new(drift(), drift(), drift());
                    mob.events.push(super::MobEvent::Particles {
                        particle: particle_type::POOF,
                        item: None,
                        position: Vec3::new(
                            f64::from(pos.x) + 0.5,
                            f64::from(pos.y),
                            f64::from(pos.z) + 0.5,
                        ),
                        offset,
                        speed: 0.15,
                        count: 1,
                    });
                }
                // `playBreakSound`：音高取世界随机数，落地时取。
                ctx.emit(crate::entity::ctx::Command::TurtleEggBreakSound { pos }, me);
            }
            mob.turtle_egg_ticks_since_reached += 1;
        }
        Goal::PandaSit => super::panda::sit_tick(me, mob),
        Goal::AvoidEntity {
            avoid,
            walk_speed,
            sprint_speed,
            ..
        } => {
            let Some(target) = *avoid else {
                return;
            };
            let close = ctx
                .other(target)
                .is_some_and(|other| me.position.distance_to_sqr(other.position) < 49.0);
            mob.navigation.speed_modifier = if close { *sprint_speed } else { *walk_speed };
        }
        Goal::PandaLieOnBack | Goal::PandaSneeze | Goal::PandaRoll => {}
        Goal::TurtleLayEgg { speed } => super::turtle::lay_egg_tick(me, mob, ctx, *speed),
        Goal::TurtleGoHome { speed } => super::turtle::go_home_tick(me, mob, ctx, *speed),
        Goal::TurtleGoToWater { speed } => super::turtle::go_to_water_tick(me, mob, ctx, *speed),
        Goal::TurtleTravel { speed, stuck } => {
            super::turtle::travel_tick(me, mob, ctx, *speed, stuck);
        }
    }
}

// ---- 目标用到的查询 ----

fn can_climb_powder_snow(me: &Entity, mob: &Mob, view: &dyn BlockView) -> bool {
    if !mob.in_powder_snow && !mob.was_in_powder_snow {
        return false;
    }
    if !mob
        .mob_type
        .in_entity_tag("minecraft:powder_snow_walkable_mobs")
    {
        return false;
    }
    let above = me.block_position().above();
    let state = view.block_state(above);
    state.is(blocks::POWDER_SNOW)
        || crate::shape::block_collision_boxes(
            state,
            above,
            CollisionContext::Empty,
            view.moving_piston_shape(above).as_deref(),
            view.shulker_box_shape(above),
        )
        .is_empty()
}

/// `FloatGoal.canUse`。
pub(super) fn float_can_use(me: &Entity, mob: &Mob) -> bool {
    living::fluid_height(mob, fluid_tags::ENTITY_FLOATABLE) > living::fluid_jump_threshold(mob)
        || living::is_in_lava(me, mob)
}

/// `PanicGoal.shouldPanic`：最近 40 刻的伤害在 `#panic_causes` 里。
fn should_panic(mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    // 成年北极熊只怕环境伤害（`PANIC_ENVIRONMENTAL_CAUSES`），幼崽和别的动物一样；
    // 熊猫和狼也只认环境伤害。
    // Adult polar bears panic from environmental damage only; cubs panic like any animal.
    // Pandas and wolves only react to environmental damage.
    let environmental = (mob.mob_type == super::MobType::PolarBear && !mob.is_baby())
        || matches!(mob.mob_type, super::MobType::Wolf | super::MobType::Panda);
    living::last_damage_source(mob, ctx.blocks().game_time()).is_some_and(|source| {
        if environmental {
            damage_type_tagged("minecraft:panic_environmental_causes", source.kind)
        } else {
            source.kind.panic_causes()
        }
    })
}

/// `TargetGoal.canContinueToUse` 带 `mustSee` 的版本：目标打得了、在跟随距离里；看不见的
/// 满刻数超过 `reducedTickDelay(memory)` 就放弃。
///
/// `TargetGoal.canContinueToUse` with `mustSee`: the target is attackable and within the
/// follow distance; it is dropped once unseen for more than `reducedTickDelay(memory)`
/// full ticks.
pub(crate) fn target_still_seen(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    unseen_ticks: &mut i32,
    follow_scale: f64,
    memory: i32,
) -> bool {
    let Some(target) = combat_target(me, mob, ctx) else {
        return false;
    };
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
        * follow_scale;
    if me.position.distance_to_sqr(target.position) > range * range {
        return false;
    }
    if living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position()) {
        *unseen_ticks = 0;
    } else {
        *unseen_ticks += 1;
    }
    *unseen_ticks <= reduced_tick_delay(memory)
}

/// 一种伤害在不在某个 `minecraft:damage_type` 标签里。
pub(super) fn damage_type_tagged(tag: &str, kind: super::DamageKind) -> bool {
    kind.in_tag(tag)
}

/// `PanicGoal.lookForWater`：脚下没有碰撞时，按曼哈顿距离找最近的水。
pub(super) fn look_for_water(
    view: &dyn BlockView,
    centre: BlockPos,
    range: i32,
) -> Option<BlockPos> {
    let state = view.block_state(centre);
    if !shape::collision_boxes(state, centre, CollisionContext::Empty).is_empty() {
        return None;
    }
    let (rx, ry, rz) = (range, 1, range);
    let max_depth = rx + ry + rz;
    for depth in 0..=max_depth {
        let max_x = rx.min(depth);
        for x in -max_x..=max_x {
            let max_y = ry.min(depth - x.abs());
            for y in -max_y..=max_y {
                let dz = depth - x.abs() - y.abs();
                if dz > rz {
                    continue;
                }
                let candidates = if dz == 0 { vec![dz] } else { vec![dz, -dz] };
                for z in candidates {
                    let pos = centre.offset(x, y, z);
                    if pos.y < view.min_y() || pos.y > view.max_y() {
                        continue;
                    }
                    if view.fluid_state(pos).is_tagged(fluid_tags::WATER) {
                        return Some(pos);
                    }
                }
            }
        }
    }
    None
}

/// `BreakDoorGoal.canUse`：僵尸（任意难度）和袭击里的卫道士（普通 / 困难）共用。
pub(crate) fn break_door_can_use(me: &Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
    door_interact_can_use(me, mob, view)
        && view.block_game_rules().mob_griefing
        && (view.difficulty() == 3
            || (view.difficulty() == 2 && mob.mob_type == super::MobType::Vindicator))
        && !door_is_open(mob, view)
}

/// `BreakDoorGoal.canContinueToUse`：难度谓词对当前难度仍成立。
pub(crate) fn break_door_can_continue(me: &Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
    mob.door_break_time <= DOOR_BREAK_TIME
        && !door_is_open(mob, view)
        && center_distance_sqr(mob.door_pos, me.position) < 4.0
        && (view.difficulty() == 3
            || (view.difficulty() == 2 && mob.mob_type == super::MobType::Vindicator))
}

/// `DoorInteractGoal.start` 记下开门方向，`BreakDoorGoal.start` 清计时。
pub(crate) fn break_door_start(me: &Entity, mob: &mut Mob, _view: &dyn BlockView) {
    mob.door_passed = false;
    mob.door_open_dir = [
        (f64::from(mob.door_pos.x) + 0.5 - me.position.x) as f32,
        (f64::from(mob.door_pos.z) + 0.5 - me.position.z) as f32,
    ];
    mob.door_break_time = 0;
}

/// `BreakDoorGoal.stop`：清掉裂纹（`lastBreakProgress` 不重置）。
pub(crate) fn break_door_stop(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    ctx.emit(
        crate::entity::ctx::Command::DestroyProgress {
            pos: mob.door_pos,
            progress: -1,
        },
        me,
    );
}

/// `BreakDoorGoal.tick`：敲门声、裂纹进度和到点拆门。
pub(crate) fn break_door_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    // `DoorInteractGoal.tick`：走过门中心就记成已通过。
    let to_x = (f64::from(mob.door_pos.x) + 0.5 - me.position.x) as f32;
    let to_z = (f64::from(mob.door_pos.z) + 0.5 - me.position.z) as f32;
    if mob.door_open_dir[0] * to_x + mob.door_open_dir[1] * to_z < 0.0 {
        mob.door_passed = true;
    }
    // `BreakDoorGoal.tick`：1/20 敲门声，同时尝试挥手，
    // 每十分之一进度发一次裂纹，到点在有效难度下拆门。
    if me.random.next_int_bounded(20) == 0 {
        ctx.emit(
            crate::entity::ctx::Command::MobLevelEvent {
                event: 1019,
                pos: mob.door_pos,
                data: 0,
            },
            me,
        );
        super::swing::knock(me.tick_count, mob);
    }
    mob.door_break_time += 1;
    let progress = (mob.door_break_time as f32 / DOOR_BREAK_TIME as f32 * 10.0) as i32;
    if progress != mob.door_break_progress {
        ctx.emit(
            crate::entity::ctx::Command::DestroyProgress {
                pos: mob.door_pos,
                progress,
            },
            me,
        );
        mob.door_break_progress = progress;
    }
    if mob.door_break_time == DOOR_BREAK_TIME
        && (ctx.blocks().difficulty() == 3
            || (ctx.blocks().difficulty() == 2 && mob.mob_type == super::MobType::Vindicator))
    {
        ctx.emit(
            crate::entity::ctx::Command::BreakDoor { pos: mob.door_pos },
            me,
        );
    }
}

/// `BreakDoorGoal.getDoorBreakTime()`：`max(240, doorBreakTime)`，僵尸用的构造函数给 -1。
const DOOR_BREAK_TIME: i32 = 240;

/// `DoorBlock.isWoodenDoor`：是门方块，且门的类型能用手开（铁门不行）。
pub(crate) fn is_wooden_door(view: &dyn BlockView, pos: BlockPos) -> bool {
    let state = view.block_state(pos);
    state.is_a(mc_bamboo_data::BlockAncestor::DoorBlock)
        && crate::behaviour::common::field_bool(state.block(), "type.canOpenByHand")
}

/// `DoorInteractGoal.isOpen`：没有门时假；门已经不是门时顺手清掉 `hasDoor`。
pub(crate) fn door_is_open(mob: &mut Mob, view: &dyn BlockView) -> bool {
    if !mob.has_door {
        return false;
    }
    let state = view.block_state(mob.door_pos);
    if !state.is_a(mc_bamboo_data::BlockAncestor::DoorBlock) {
        mob.has_door = false;
        return false;
    }
    state.get(crate::state::OPEN)
}

/// `DoorInteractGoal.canUse`：撞墙了、路径没走完时，在当前和下一个节点里找离自己
/// 1.5 格内的木门（按节点上方一格、水平距离用节点整数坐标）；都没有就看头顶这一格。
pub(crate) fn door_interact_can_use(me: &Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
    let Some((door, wooden)) = scan_door(me, mob, view) else {
        return false;
    };
    mob.door_pos = door;
    mob.has_door = wooden;
    wooden
}

/// `DoorInteractGoal.canUse` 最后写进 `doorPos` / `hasDoor` 的值；提前返回（没撞墙、
/// 没有路径或路径走完）时是 `None`，两个字段都不动。节点循环里每看一个够近的节点都会
/// 覆盖一次，所以只有最后一次写入有意义。
///
/// The `doorPos` / `hasDoor` that `DoorInteractGoal.canUse` ends up writing; `None` for
/// the early returns that leave both fields alone. Only the last write in the node loop
/// survives, so only that one is returned.
pub(crate) fn scan_door(me: &Entity, mob: &Mob, view: &dyn BlockView) -> Option<(BlockPos, bool)> {
    if !me.horizontal_collision {
        return None;
    }
    let path = mob.navigation.path.as_ref()?;
    if path.is_done() {
        return None;
    }
    let end = (path.next_index() + 2).min(path.node_count());
    for node in &path.nodes[..end] {
        let door = BlockPos::new(node.x, node.y + 1, node.z);
        let dx = f64::from(door.x) - me.position.x;
        let dz = f64::from(door.z) - me.position.z;
        // `distanceToSqr(doorX, getY(), doorZ)`：Y 用自己的，差为 0。
        if dx * dx + dz * dz > 2.25 {
            continue;
        }
        // 够近但不是木门的节点照样写字段，只是接着找；循环结束后头顶那一格会再覆盖。
        // A close non-door node also writes the fields; the head cell overwrites them after.
        if is_wooden_door(view, door) {
            return Some((door, true));
        }
    }
    let door = me.block_position().above();
    Some((door, is_wooden_door(view, door)))
}

/// `Vec3i.distToCenterSqr`：到方块中心的距离平方。
pub(crate) fn center_distance_sqr(pos: BlockPos, at: Vec3) -> f64 {
    let dx = f64::from(pos.x) + 0.5 - at.x;
    let dy = f64::from(pos.y) + 0.5 - at.y;
    let dz = f64::from(pos.z) + 0.5 - at.z;
    dx * dx + dy * dy + dz * dz
}

/// `Entity.isAlliedTo(player)`：生物在队伍里，而且和玩家是同一队。
/// `TamableAnimal.getTeam()` 覆写成：自己没队时，驯服动物返回主人的队
/// （`getRootOwner().getTeam()`），所以这里补这一层回退。
///
/// `Entity.isAlliedTo(player)`: the mob is in a team and it is the player's team.
/// `TamableAnimal.getTeam()` falls back to the root owner's team when the mob
/// has none of its own, so mirror that here.
fn allied(me: &Entity, mob: &Mob, view: &dyn BlockView, player: &PlayerView) -> bool {
    living::mob_team(&me.uuid, mob, view).is_some_and(|team| player.team == Some(team))
}

/// 按 uid 找一个玩家。
pub(crate) fn player_by_uid(view: &dyn BlockView, uid: EntityUid) -> Option<PlayerView> {
    view.player_by_uid(uid)
}

/// `TargetingConditions.test` 里和玩家有关的部分，`range` 为 0 时不看距离。
pub(super) fn targeting_test(
    me: &Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    player: &PlayerView,
    range: f64,
    check_line_of_sight: bool,
    combat: bool,
) -> bool {
    // `TargetingConditions.test` 无条件走 `canBeSeenByAnyone()`（旁观、死亡）。
    // 只有 `isCombat` 分支再走 `canBeSeenAsEnemy()` / `canAttack()`：`Player` 的
    // `!abilities.invulnerable`（创造）和 `Avatar` 的旁观/创造都在这里排除。
    // `forNonCombat()`（LookAtPlayer / Tempt）不排除创造玩家。
    //
    // `TargetingConditions.test` always checks `canBeSeenByAnyone()` (spectator,
    // dead). Only the `isCombat` branch adds `canBeSeenAsEnemy()` / `canAttack()`,
    // where `Player`'s `!abilities.invulnerable` (creative) and `Avatar`'s
    // spectator/creative exclusions live. `forNonCombat()` does not exclude creative.
    if player.spectator || !player.alive || (combat && player.creative) {
        return false;
    }
    if range > 0.0 {
        let visibility = player.visibility_percent(view, mob.mob_type.entity_type());
        let limit = mth::java_max(range * visibility, 2.0);
        if me.position.distance_to_sqr(player.position) > limit * limit {
            return false;
        }
    }
    if check_line_of_sight
        && !living::has_line_of_sight(me, mob, view, player.uid, player.eye_position())
    {
        return false;
    }
    true
}

/// `TargetingConditions.forCombat().range(range)` 对玩家：给铁傀儡的
/// `DefendVillageTargetGoal` 用。
///
/// `TargetingConditions.forCombat().range(range)` against a player, for the iron golem's
/// `DefendVillageTargetGoal`.
pub(super) fn targeting_test_pub(
    me: &Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    player: &PlayerView,
    range: f64,
) -> bool {
    targeting_test(me, mob, view, player, range, true, true)
}

/// `LookAtPlayerGoal.canUse` 里的 `getNearestPlayer(lookAtContext, mob, x, eyeY, z)`。
fn nearest_look_target(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    range: f64,
) -> Option<EntityUid> {
    let view = ctx.blocks();
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let mut players = Vec::new();
    view.for_each_player(&mut |player| players.push(*player));
    let mut best = -1.0_f64;
    let mut found = None;
    for player in players {
        // `notRiding(mob)`：忽略骑在自己身上的玩家。
        // `notRiding(mob)`: ignore players riding this mob.
        if me.passengers.contains(&player.uid)
            || !targeting_test(me, mob, view, &player, range, true, false)
        {
            continue;
        }
        let distance = player.position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(player.uid);
        }
    }
    found
}

/// `LookAtPlayerGoal.canUse` 的非玩家分支：`getEntitiesOfClass(<type>.class,
/// bb.inflate(d, 3, d))` 里过了 `lookAtContext`（`d` 格、看得见）的最近一只，
/// 距离从它的脚量到自己的眼睛。
///
/// The non-player branch of `LookAtPlayerGoal.canUse`: the nearest mob of the
/// given kind in `bb.inflate(d, 3, d)` passing `lookAtContext` (`d` blocks, in
/// sight), measured from its feet to this mob's eyes.
fn nearest_look_mob(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    range: f64,
    kind: Option<super::MobType>,
) -> Option<EntityUid> {
    let eye = Vec3::new(me.position.x, living::eye_y(me, mob), me.position.z);
    let mut candidates: Vec<(EntityUid, Vec3)> = Vec::new();
    ctx.for_each_other_in(me.bounding_box().inflate(range, 3.0, range), &mut |other| {
        if let KindPublic::Mob(public) = &other.kind
            && other.uid != me.id
            && kind.is_none_or(|want| public.mob_type == want)
            && !other.removed
            && public.is_alive()
        {
            candidates.push((other.uid, other.position));
        }
    });
    let limit = mth::java_max(range, 2.0);
    let mut best = -1.0_f64;
    let mut found = None;
    for (uid, position) in candidates {
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let Some((target, _)) = target_view(ctx, uid) else {
            continue;
        };
        if !living::has_line_of_sight(me, mob, ctx.blocks(), uid, target.eye_position()) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// `Guardian.GuardianAttackSelector` + `NearestAttackableTargetGoal.findTarget`：
/// 玩家 / 鱿鱼（含发光鱿鱼）/ 美西螈里，距离平方 > 9 且在跟随距离内、看得见的最近一只。
/// 选择器在 `TargetingConditions.test` 里先于距离和视线检查。
///
/// `Guardian.GuardianAttackSelector` + `NearestAttackableTargetGoal.findTarget`: the
/// nearest player / squid (glow squid included) / axolotl with squared distance > 9,
/// within follow range and in sight. The selector runs before the range and sight
/// checks in `TargetingConditions.test`.
fn nearest_guardian_target(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    nearest_guardian_target_impl(me, mob, ctx, !super::timing::stress_naive())
}

/// 朴素候选扫描（`cfg(test)` 差分用）：全量遍历再逐个过选择器。
///
/// Naive candidate scan for differential tests: a full scan then the selector.
#[cfg(test)]
fn nearest_guardian_target_naive(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
) -> Option<EntityUid> {
    nearest_guardian_target_impl(me, mob, ctx, false)
}

fn nearest_guardian_target_impl(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    typed: bool,
) -> Option<EntityUid> {
    let view = ctx.blocks();
    // `TargetingConditions.test` 的和平难度闸门：不打玩家。
    // The peaceful gate of `TargetingConditions.test`: no player targets.
    if view.difficulty() == 0 {
        return None;
    }
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let mut best = f64::MAX;
    let mut found = None;

    // `instanceof Player` 恒真；`distanceToSqr(guardian) > 9.0`。
    // `instanceof Player` always holds; `distanceToSqr(guardian) > 9.0`.
    view.for_each_player(&mut |player| {
        if player.creative
            || me.position.distance_to_sqr(player.position)
                <= super::guardian::MIN_TARGET_DISTANCE_SQR
        {
            return;
        }
        if !allied(me, mob, view, player)
            && targeting_test(me, mob, view, player, range, true, true)
        {
            // `getNearestEntity` 按目标脚下到生物眼睛的距离排名。
            // `getNearestEntity` ranks the target's feet against the mob's eye point.
            let distance = player.position.distance_to_sqr(eye);
            if distance < best {
                best = distance;
                found = Some(player.uid);
            }
        }
    });

    // `instanceof Squid`（含 GlowSquid）或 `instanceof Axolotl`；`distanceToSqr > 9.0`。
    // `instanceof Squid` (GlowSquid included) or `instanceof Axolotl`; squared distance > 9.
    let area = me.bounding_box().inflate(range, range, range);
    let mut candidates: Vec<(EntityUid, Vec3, f32)> = Vec::new();
    // 官方目标类是 `LivingEntity`，但选择器只认这三型；按类型筛掉塔里成百上千只
    // 其它守卫者，候选的先后顺序（uid 升序）和逐个过选择器完全相同。
    //
    // Vanilla's goal scans `LivingEntity`, but the selector only accepts these
    // three kinds. Filtering by type skips the hundreds of other guardians in a
    // tower while keeping the same candidate order (ascending uid).
    let prey = [
        mc_bamboo_data::registries::entity_type::SQUID,
        mc_bamboo_data::registries::entity_type::GLOW_SQUID,
        mc_bamboo_data::registries::entity_type::AXOLOTL,
    ];
    let collect = &mut |other: &EntityPublic| {
        super::timing::record_target_candidates!(1);
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        if other.uid == me.id
            || other.removed
            || !public.is_alive()
            || (!typed
                && !matches!(
                    public.mob_type,
                    super::MobType::Squid | super::MobType::GlowSquid | super::MobType::Axolotl
                ))
            || me.position.distance_to_sqr(other.position)
                <= super::guardian::MIN_TARGET_DISTANCE_SQR
        {
            return;
        }
        let (_, _, eye_height) = public.mob_type.dimensions(public.baby);
        candidates.push((other.uid, other.position, eye_height));
    };
    if typed {
        ctx.for_each_other_of_types_in(area, &prey, collect);
    } else {
        ctx.for_each_other_in(area, collect);
    }
    let limit = mth::java_max(range, 2.0);
    for (uid, position, target_eye_height) in candidates {
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let target_eye = Vec3::new(
            position.x,
            position.y + f64::from(target_eye_height),
            position.z,
        );
        if !living::has_line_of_sight(me, mob, view, uid, target_eye) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// 诱惑目标忽略视线，也允许创造玩家。
///
/// Temptation ignores line of sight and includes creative players.
fn nearest_player_holding_tag(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    tag: mc_bamboo_data::ItemTag,
) -> Option<EntityUid> {
    let view = ctx.blocks();
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::TEMPT_RANGE);
    let mut best = f64::INFINITY;
    let mut found = None;
    view.for_each_player(&mut |player| {
        if ![player.main_hand, player.off_hand]
            .into_iter()
            .any(|item| crate::state::item_is_tagged(item, tag))
            || !targeting_test(me, mob, view, player, range, false, false)
        {
            return;
        }
        let distance = player.position.distance_to_sqr(me.position);
        if distance < best {
            best = distance;
            found = Some(player.uid);
        }
    });
    found
}

/// `TemptGoal.canUse` 里的 `getNearestPlayer(targetingConditions.range(TEMPT_RANGE), mob)`。
pub(super) fn nearest_tempting_player(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    steering_item: bool,
) -> Option<EntityUid> {
    let view = ctx.blocks();
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::TEMPT_RANGE);
    let kind = mob.mob_type;
    let tempts = |item: i32| {
        if steering_item {
            item == mc_bamboo_data::items::CARROT_ON_A_STICK
        } else if kind == super::MobType::Strider {
            // `Strider.registerGoals` 的诱惑谓词是 `#strider_tempt_items`（诡异菌和
            // 诡异菌钓竿），不是 `isFood`。
            // The strider's tempt predicate is `#strider_tempt_items` (warped fungus
            // and the warped fungus on a stick), not `isFood`.
            crate::state::item_is_tagged(item, mc_bamboo_data::tags::item_tags::STRIDER_TEMPT_ITEMS)
        } else if kind.is_camel() {
            // 骆驼是马科，但 `TemptingSensor` 用 `Camel.isFood`（`#camel_food`），
            // 不是马科的 `TemptGoal` 那张表。
            // The camel is equine, but `TemptingSensor` uses `Camel.isFood`
            // (`#camel_food`), not the equine `TemptGoal` table.
            super::interact::is_food(kind, item)
        } else if kind.is_equine() {
            crate::state::item_is_tagged(item, super::equine::tempt_tag(kind))
        } else {
            super::interact::is_food(kind, item)
        }
    };
    // 每头牲口都要看全体玩家，手里拿着食物的却没几个：先按手持物品筛，筛中的才复制出来。
    // 扎堆的人手里多半是同样的东西（空手），同一件物品接连出现只判一次。
    // Every animal looks at every player while few hold its food: filter by the held items
    // first and copy only the ones that pass. A crowd mostly holds the same thing (nothing),
    // so an item repeated in a row is judged once.
    let mut judged: Option<(i32, bool)> = None;
    let mut follows = |item: i32| match judged {
        Some((last, tempted)) if last == item => tempted,
        _ => {
            let tempted = tempts(item);
            judged = Some((item, tempted));
            tempted
        }
    };
    let mut players = Vec::new();
    view.for_each_player(&mut |player| {
        if !player.spectator
            && player.alive
            && (follows(player.main_hand) || follows(player.off_hand))
        {
            players.push(*player);
        }
    });
    let mut best = -1.0_f64;
    let mut found = None;
    for player in players {
        if !targeting_test(me, mob, view, &player, range, false, false) {
            continue;
        }
        let distance = player.position.distance_to_sqr(me.position);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(player.uid);
        }
    }
    found
}

/// `BreedGoal.getFreePartner`：8 格内同种、在发情、不在恐慌的，取最近的。
/// 马科按 `canMate`：双方都 `canParent`，马和驴可以互配。
///
/// `BreedGoal.getFreePartner`: the nearest in-love, non-panicking partner within
/// 8 blocks. Equines use `canMate`, where both must `canParent` and horses pair
/// with donkeys.
fn free_partner(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    if mob.mob_type.is_equine()
        && (me.vehicle.is_some() || !super::equine::can_parent(mob, me.passengers.is_empty()))
    {
        return None;
    }
    let area = me.bounding_box().inflate(8.0, 8.0, 8.0);
    let mut best = f64::MAX;
    let mut found = None;
    ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        let compatible = if mob.mob_type.is_equine() {
            // 羊驼按自身运行时类搜索，行商羊驼只能主动找到行商羊驼。
            // Llamas search by runtime class, so a trader llama only selects other trader llamas.
            public.can_parent_equine
                && other.vehicle.is_none()
                && (mob.mob_type != super::MobType::TraderLlama
                    || public.mob_type == super::MobType::TraderLlama)
                && super::equine::offspring_kind(mob.mob_type, public.mob_type).is_some()
        } else {
            public.mob_type == mob.mob_type
        };
        if !compatible
            || other.uid == me.id
            || public.in_love <= 0
            || public.panicking
            || !public.is_alive()
            || !super::wolf::can_mate(mob, public)
            || !super::cat::can_mate(mob, public)
        {
            return;
        }
        let distance = me.position.distance_to_sqr(other.position);
        if distance < best {
            best = distance;
            found = Some(other.uid);
        }
    });
    found
}

// ---- `RandomPos` / `DefaultRandomPos` / `LandRandomPos` / `GoalUtils` ----

/// `GoalUtils.mobRestricted`。
fn mob_restricted(me: &Entity, mob: &Mob, distance: f64) -> bool {
    mob.home.is_some_and(|(home, radius)| {
        let centre = Vec3::new(
            f64::from(home.x) + 0.5,
            f64::from(home.y) + 0.5,
            f64::from(home.z) + 0.5,
        );
        let limit = f64::from(radius) + distance + 1.0;
        centre.distance_to_sqr(me.position) < limit * limit
    })
}

/// `Mob.isWithinHome(BlockPos)`。
pub(super) fn within_home(mob: &Mob, pos: BlockPos) -> bool {
    mob.home.is_none_or(|(home, radius)| {
        let dx = f64::from(home.x - pos.x);
        let dy = f64::from(home.y - pos.y);
        let dz = f64::from(home.z - pos.z);
        dx * dx + dy * dy + dz * dz < f64::from(radius * radius)
    })
}

/// `RandomPos.generateRandomDirection`。
fn random_direction(me: &mut Entity, horizontal: i32, vertical: i32) -> BlockPos {
    let x = me.random.next_int_bounded(2 * horizontal + 1) - horizontal;
    let y = me.random.next_int_bounded(2 * vertical + 1) - vertical;
    let z = me.random.next_int_bounded(2 * horizontal + 1) - horizontal;
    BlockPos::new(x, y, z)
}

/// `RandomPos.generateRandomDirectionWithinRadians`。
///
/// `RandomPos.generateRandomDirectionWithinRadians`.
fn random_direction_within_radians(
    me: &mut Entity,
    horizontal: (f64, f64),
    vertical: i32,
    flying_height: i32,
    x_dir: f64,
    z_dir: f64,
    max_radians: f64,
) -> Option<BlockPos> {
    let centre = mth::atan2(z_dir, x_dir) as f64 - f64::from(std::f32::consts::FRAC_PI_2);
    // 扇形的偏移在 f32 里算完再提升成 f64，和官方一致。
    // The fan offset is computed in f32 and then widened to f64, as vanilla does.
    let spread = f64::from(2.0_f32 * me.random.next_float() - 1.0);
    let radians = centre + spread * max_radians;
    let dist = mth::lerp(me.random.next_double().sqrt(), horizontal.0, horizontal.1)
        * f64::from(std::f32::consts::SQRT_2);
    let x = -dist * radians.sin();
    let z = dist * radians.cos();
    if x.abs() > horizontal.1 || z.abs() > horizontal.1 {
        return None;
    }
    let y = me.random.next_int_bounded(2 * vertical + 1) - vertical + flying_height;
    Some(BlockPos::containing(Vec3::new(x, f64::from(y), z)))
}

/// `DefaultRandomPos.getPosAway`。
///
/// `DefaultRandomPos.getPosAway`.
pub(super) fn away_random_pos(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    avoid: Vec3,
) -> Option<Vec3> {
    let dir_away = me.position.subtract(avoid);
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            (0.0, f64::from(horizontal)),
            vertical,
            0,
            dir_away.x,
            dir_away.z,
            std::f64::consts::FRAC_PI_2,
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)`：问的是这只生物自己的导航，
        // 游泳的导航认的是「不是实心方块」。
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)` asks the mob's own navigation;
        // a swimming one accepts anything that is not a solid block.
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
            || has_malus(mob, view, pos)
        {
            return None;
        }
        Some(pos)
    })
}

/// `AvoidEntityGoal.canUse` 里的 `getNearestEntity`。
///
/// The `getNearestEntity` of `AvoidEntityGoal.canUse`.
fn nearest_avoidable(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    target: AvoidTarget,
    max_dist: f32,
) -> Option<(EntityUid, Vec3)> {
    let area = me
        .bounding_box()
        .inflate(f64::from(max_dist), 3.0, f64::from(max_dist));
    let mut best = f64::MAX;
    let mut found = None;
    match target {
        AvoidTarget::Player => {
            let view = ctx.blocks();
            view.for_each_player(&mut |player| {
                if player.spectator
                    || !player.alive
                    || me.position.distance_to_sqr(player.position) > f64::from(max_dist * max_dist)
                {
                    return;
                }
                if !living::has_line_of_sight(me, mob, view, player.uid, player.eye_position()) {
                    return;
                }
                let distance = me.position.distance_to_sqr(player.position);
                if distance < best {
                    best = distance;
                    found = Some((player.uid, player.position));
                }
            });
        }
        AvoidTarget::Monster => {
            ctx.for_each_other_in(area, &mut |other| {
                let KindPublic::Mob(public) = &other.kind else {
                    return;
                };
                if !public.mob_type.is_monster() || !public.is_alive() || other.removed {
                    return;
                }
                let distance = me.position.distance_to_sqr(other.position);
                if distance > f64::from(max_dist * max_dist) || distance >= best {
                    return;
                }
                best = distance;
                found = Some((other.uid, other.position));
            });
        }
    }
    found
}

/// `RandomPos.generateRandomPosTowardDirection`。
fn toward_direction(
    me: &mut Entity,
    mob: &Mob,
    max_distance: f64,
    direction: BlockPos,
) -> BlockPos {
    let mut dx = f64::from(direction.x);
    let mut dz = f64::from(direction.z);
    if let Some((home, _)) = mob.home
        && max_distance > 1.0
    {
        if me.position.x > f64::from(home.x) {
            dx -= me.random.next_double() * max_distance / 2.0;
        } else {
            dx += me.random.next_double() * max_distance / 2.0;
        }
        if me.position.z > f64::from(home.z) {
            dz -= me.random.next_double() * max_distance / 2.0;
        } else {
            dz += me.random.next_double() * max_distance / 2.0;
        }
    }
    BlockPos::containing(Vec3::new(
        dx + me.position.x,
        f64::from(direction.y) + me.position.y,
        dz + me.position.z,
    ))
}

fn outside_limits(view: &dyn BlockView, pos: BlockPos) -> bool {
    pos.y < view.min_y() || pos.y > view.max_y()
}

fn has_malus(mob: &Mob, view: &dyn BlockView, pos: BlockPos) -> bool {
    mob.pathfinding_malus(static_path_type(view, pos)) != 0.0
}

/// `Animal.getWalkTargetValue`：脚下是草方块给 10，否则按亮度；
/// `Monster.getWalkTargetValue` 取负的光照路径代价。
pub(super) fn walk_target_value(mob: &Mob, view: &dyn BlockView, pos: BlockPos) -> f32 {
    if mob.mob_type == super::MobType::HappyGhast {
        return super::happy_ghast::walk_target_value(
            view.block_state(pos).is_air(),
            view.block_state(pos.below()).is_air(),
            !view.block_state(pos.below().below()).is_air(),
        );
    }
    // 史莱姆不是 `PathfinderMob`，`Mob.checkSpawnRules` 恒真。
    // Slimes are not `PathfinderMob`s; `Mob.checkSpawnRules` is always true.
    if matches!(
        mob.mob_type,
        super::MobType::Slime
            | super::MobType::MagmaCube
            | super::MobType::Enderman
            | super::MobType::Bat
            | super::MobType::Phantom
            // 恶魂直接继承 `Mob`，`Mob.checkSpawnRules` 恒真。
            // Ghasts extend `Mob` directly, so `Mob.checkSpawnRules` is always true.
            | super::MobType::Ghast
            | super::MobType::Pillager
            // `AbstractGolem` 不覆写 `getWalkTargetValue`，用 `PathfinderMob` 的缺省 0。
            | super::MobType::IronGolem
            | super::MobType::SnowGolem
    ) {
        return 0.0;
    }
    // `AbstractNautilus.getWalkTargetValue` 恒为 0，`checkSpawnRules` 恒真。
    // `AbstractNautilus.getWalkTargetValue` is always 0, so `checkSpawnRules` passes.
    if super::nautilus::is_nautilus(mob.mob_type) {
        return 0.0;
    }
    if mob.mob_type == super::MobType::Turtle {
        return super::turtle::walk_target_value(mob, view, pos);
    }
    // `Hoglin.getWalkTargetValue`：避开驱避物、偏爱绯红菌岩。
    // `Hoglin.getWalkTargetValue`: shun repellents, prefer crimson nylium.
    if mob.mob_type == super::MobType::Hoglin {
        return super::hoglin::walk_target_value(mob, view, pos);
    }
    // `Silverfish.getWalkTargetValue`：脚下是宿主方块给 10，否则走怪物那一支。
    // `Silverfish.getWalkTargetValue`: ten over a host block, else the monster branch.
    if mob.mob_type == super::MobType::Silverfish
        && super::infested::is_compatible_host_block(view.block_state(pos.below()))
    {
        return 10.0;
    }
    // `Guardian.getWalkTargetValue`：水格给 `10 + 光照代价`，其余走怪物那一支。
    // `Guardian.getWalkTargetValue`: water cells get `10 + light cost`, else the monster
    // branch.
    if super::guardian::is_guardian(mob.mob_type) {
        return super::guardian::walk_target_value(view, pos);
    }
    if mob.mob_type.is_monster() {
        return monster_walk_target_value(view, pos);
    }
    if mob.mob_type == super::MobType::Bee {
        // `Bee.getWalkTargetValue`：空气格 10，否则 0。
        // `Bee.getWalkTargetValue`: 10 for air cells, 0 otherwise.
        return if view.block_state(pos).is_air() {
            10.0
        } else {
            0.0
        };
    }
    if mob.mob_type == super::MobType::Mooshroom {
        return super::mooshroom::walk_target_value(view, pos);
    }
    if mob.mob_type == super::MobType::Strider {
        return super::strider::walk_target_value(mob, view, pos);
    }
    // 不是 `Animal` 的生物、以及把 `getWalkTargetValue` 覆写成 0 的美西螈，用
    // `PathfinderMob.getWalkTargetValue` 的缺省值 0。
    // Mobs that are not `Animal`s, plus the axolotl that overrides
    // `getWalkTargetValue` to 0, keep the `PathfinderMob` default of 0.
    if !mob.mob_type.is_animal() || mob.mob_type == super::MobType::Axolotl {
        return 0.0;
    }
    animal_walk_target_value(view, pos)
}

/// `Animal.getWalkTargetValue`：脚下是草方块给 10，否则按亮度算路径代价。
///
/// `Animal.getWalkTargetValue`: 10 on a grass block, otherwise the light-based path cost.
pub(super) fn animal_walk_target_value(view: &dyn BlockView, pos: BlockPos) -> f32 {
    if view.block_state(pos.below()).is(blocks::GRASS_BLOCK) {
        return 10.0;
    }
    light_level_cost(view, pos)
}

/// `LevelReader.getPathfindingCostFromLightLevels`：按亮度算的路径代价。
///
/// `LevelReader.getPathfindingCostFromLightLevels`: the light-based path cost.
pub(super) fn light_level_cost(view: &dyn BlockView, pos: BlockPos) -> f32 {
    let block = view.brightness(mc_bamboo_core::LightLayer::Block, pos);
    let sky = view.brightness(mc_bamboo_core::LightLayer::Sky, pos) - view.sky_darken();
    let raw = block.max(sky);
    let level = raw as f32 / 15.0;
    let magic = level / (4.0 - 3.0 * level);
    let ambient = 0.0_f32;
    mth::lerp_f32(ambient, magic, 1.0) - 0.5
}

/// `RandomPos.generateRandomPos(mob, supplier)`：取 10 次，严格更大才换。
fn pick_best(
    mob: &Mob,
    view: &dyn BlockView,
    mut supplier: impl FnMut() -> Option<BlockPos>,
) -> Option<Vec3> {
    pick_best_by(&mut supplier, |pos| {
        f64::from(walk_target_value(mob, view, pos))
    })
}

/// `RandomPos.generateRandomPos(Supplier, ToDoubleFunction)`：抽 10 次，取权重最高者。
///
/// `RandomPos.generateRandomPos(Supplier, ToDoubleFunction)`: 10 samples, keeping highest weight.
fn pick_best_by(
    supplier: &mut impl FnMut() -> Option<BlockPos>,
    weight_of: impl Fn(BlockPos) -> f64,
) -> Option<Vec3> {
    let mut best = f64::NEG_INFINITY;
    let mut best_pos = None;
    for _ in 0..10 {
        let Some(pos) = supplier() else {
            continue;
        };
        let weight = weight_of(pos);
        if weight > best {
            best = weight;
            best_pos = Some(pos);
        }
    }
    best_pos.map(|pos| {
        Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        )
    })
}

/// `DefaultRandomPos.getPos`。
pub(crate) fn default_random_pos(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
) -> Option<Vec3> {
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction(me, horizontal, vertical);
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
            || has_malus(mob, view, pos)
        {
            return None;
        }
        Some(pos)
    })
}

/// `DefaultRandomPos.getPosTowards`：和 `getPos` 一样取 10 次，只是方向限制在朝目标
/// `max_radians` 的扇形里。
///
/// `DefaultRandomPos.getPosTowards`: the same ten rolls as `getPos`, with the direction
/// restricted to a fan of `max_radians` around the target.
pub(crate) fn pos_towards(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    towards: Vec3,
    max_radians: f64,
) -> Option<Vec3> {
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    let dir_x = towards.x - me.position.x;
    let dir_z = towards.z - me.position.z;
    pick_best(mob, view, || {
        let direction = random_direction_within_radians_flat(
            me,
            f64::from(horizontal),
            vertical,
            dir_x,
            dir_z,
            max_radians,
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
            || has_malus(mob, view, pos)
        {
            return None;
        }
        Some(pos)
    })
}

/// `DefaultRandomPos.getPosAway`：在背离 `avoid` 的 ±90° 扇形里取点。
///
/// `DefaultRandomPos.getPosAway`: sample within ±90° of the direction away
/// from `avoid`.
pub(crate) fn default_random_pos_away(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    avoid: Vec3,
) -> Option<Vec3> {
    let away_x = me.position.x - avoid.x;
    let away_z = me.position.z - avoid.z;
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            (0.0, f64::from(horizontal)),
            vertical,
            0,
            away_x,
            away_z,
            f64::from(std::f32::consts::FRAC_PI_2),
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)`：问的是这只生物自己的导航，
        // 游泳的导航认的是「不是实心方块」。
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)` asks the mob's own navigation;
        // a swimming one accepts anything that is not a solid block.
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
            || has_malus(mob, view, pos)
        {
            return None;
        }
        Some(pos)
    })
}

/// 导航的 `isStableDestination`；海龟有远行目标时（`TurtlePathNavigation`）只认水格。
///
/// The navigation's `isStableDestination`; a turtle with a travel target
/// (`TurtlePathNavigation`) only accepts water cells.
fn stable_destination(mob: &Mob, view: &dyn BlockView, pos: BlockPos) -> bool {
    if mob.mob_type == super::MobType::Bee {
        // `Bee$1.isStableDestination`：下面一格不是空气即可。
        // `Bee$1.isStableDestination`: the block below is not air.
        return !view.block_state(pos.below()).is_air();
    }
    if super::turtle::is_turtle(mob.mob_type) && mob.turtle.travel_pos.is_some() {
        return view.block_state(pos).is(blocks::WATER);
    }
    mob.navigation.stable_destination(view, pos)
}

/// `DefaultRandomPos.getPosTowards`：在朝向 `towards` 的 ±`angle` 扇形里取点。
///
/// `DefaultRandomPos.getPosTowards`: sample within ±`angle` of the direction towards
/// `towards`.
pub(crate) fn default_random_pos_towards(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    towards: Vec3,
    angle: f32,
) -> Option<Vec3> {
    let dir_x = towards.x - me.position.x;
    let dir_z = towards.z - me.position.z;
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians_flat(
            me,
            f64::from(horizontal),
            vertical,
            dir_x,
            dir_z,
            f64::from(angle),
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
            || has_malus(mob, view, pos)
        {
            return None;
        }
        Some(pos)
    })
}

/// `RandomPos.generateRandomDirectionWithinRadians`，最小水平距离 0、飞行高度 0。
///
/// `RandomPos.generateRandomDirectionWithinRadians` with a minimum horizontal
/// distance of 0 and a flying height of 0.
fn random_direction_within_radians_flat(
    me: &mut Entity,
    max_horizontal: f64,
    vertical: i32,
    dir_x: f64,
    dir_z: f64,
    max_radians: f64,
) -> Option<BlockPos> {
    // 官方在 f32 里算扇形偏移和 π/2，再提升成 f64；SQRT_OF_TWO 是双精度常量。
    // Vanilla computes the fan offset and π/2 in f32, then widens; SQRT_OF_TWO is a double.
    let centre = mth::atan2(dir_z, dir_x) - f64::from(std::f32::consts::FRAC_PI_2);
    let spread = f64::from(2.0_f32 * me.random.next_float() - 1.0);
    let yaw = centre + spread * max_radians;
    let distance = mth::lerp(me.random.next_double().sqrt(), 0.0, max_horizontal)
        * f64::from(std::f32::consts::SQRT_2);
    let x = -distance * yaw.sin();
    let z = distance * yaw.cos();
    if x.abs() > max_horizontal || z.abs() > max_horizontal {
        return None;
    }
    let y = me.random.next_int_bounded(2 * vertical + 1) - vertical;
    Some(BlockPos::containing(Vec3::new(x, f64::from(y), z)))
}

/// `LandRandomPos.getPos`。
pub(crate) fn land_random_pos(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
) -> Option<Vec3> {
    land_random_pos_weighted(me, mob, view, horizontal, vertical, |pos| {
        f64::from(walk_target_value(mob, view, pos))
    })
}

/// `LandRandomPos.getPos(mob, radius, vertical, ToDoubleFunction)`。
///
/// `LandRandomPos.getPos(mob, radius, vertical, ToDoubleFunction)`.
pub(crate) fn land_random_pos_weighted(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    weight_of: impl Fn(BlockPos) -> f64,
) -> Option<Vec3> {
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    let mut supplier = || {
        let direction = random_direction(me, horizontal, vertical);
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos)
            || (restricted && !within_home(mob, pos))
            || !stable_destination(mob, view, pos)
        {
            return None;
        }
        // `movePosUpOutOfSolid`。
        let moved = move_up_out_of_solid(view, pos);
        if view.fluid_state(moved).is_tagged(fluid_tags::WATER) || has_malus(mob, view, moved) {
            return None;
        }
        Some(moved)
    };
    pick_best_by(&mut supplier, weight_of)
}

/// `LandRandomPos.getPosAway(mob, radius, vertical, avoid)`：在背离 `avoid` 的 ±90° 扇形里取陆地落点。
/// 若与 `avoid` 重合，照官方从生物随机源抽两次 `nextDouble() - 0.5` 作为背离向量。
///
/// `LandRandomPos.getPosAway(mob, radius, vertical, avoid)`: samples a land spot within
/// ±90° away from `avoid`, falling back to `(nextDouble()-0.5, 0, nextDouble()-0.5)` when
/// coincident.
pub(crate) fn land_random_pos_away(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    avoid: Vec3,
) -> Option<Vec3> {
    land_random_pos_away_range(me, mob, view, (0.0, f64::from(horizontal)), vertical, avoid)
}

pub(super) fn land_random_pos_away_range(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    range: (f64, f64),
    vertical: i32,
    avoid: Vec3,
) -> Option<Vec3> {
    let mut away = me.position.subtract(avoid);
    if away.length() == 0.0 {
        away = Vec3::new(
            me.random.next_double() - 0.5,
            0.0,
            me.random.next_double() - 0.5,
        );
    }
    let restricted = mob_restricted(me, mob, range.1);
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            range,
            vertical,
            0,
            away.x,
            away.z,
            f64::from(std::f32::consts::FRAC_PI_2),
        )?;
        let pos = land_toward_direction(me, mob, view, range.1, restricted, direction)?;
        let moved = move_up_out_of_solid(view, pos);
        if view.fluid_state(moved).is_tagged(fluid_tags::WATER) || has_malus(mob, view, moved) {
            return None;
        }
        Some(moved)
    })
}

/// `HoverRandomPos.getPos`：朝视线方向找一个能悬停的高度。
///
/// `HoverRandomPos.getPos`: hover a few blocks above the ground towards the facing.
#[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
pub(crate) fn hover_random_pos(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    x_dir: f64,
    z_dir: f64,
    max_radians: f64,
    hover_max_height: i32,
    hover_min_height: i32,
) -> Option<Vec3> {
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            (0.0, f64::from(horizontal)),
            vertical,
            0,
            x_dir,
            z_dir,
            max_radians,
        )?;
        let pos =
            land_toward_direction(me, mob, view, f64::from(horizontal), restricted, direction)?;
        let above = me
            .random
            .next_int_bounded(hover_max_height - hover_min_height + 1)
            + hover_min_height;
        let pos = move_up_to_above_solid(view, pos, above);
        if view.fluid_state(pos).is_tagged(fluid_tags::WATER) || has_malus(mob, view, pos) {
            return None;
        }
        Some(pos)
    })
}

/// `AirRandomPos.getPosTowards`：朝目标点方向找不在水里的空中落点。
///
/// `AirRandomPos.getPosTowards`: an air spot (excluding water) towards `towards`.
#[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
pub(crate) fn air_random_pos_towards(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    flying_height: i32,
    towards: Vec3,
    max_radians: f64,
) -> Option<Vec3> {
    let dir = towards.subtract(me.position);
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            (0.0, f64::from(horizontal)),
            vertical,
            flying_height,
            dir.x,
            dir.z,
            max_radians,
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos) || (restricted && !within_home(mob, pos)) {
            return None;
        }
        let pos = move_up_out_of_solid(view, pos);
        if has_malus(mob, view, pos) || view.fluid_state(pos).is_tagged(fluid_tags::WATER) {
            return None;
        }
        Some(pos)
    })
}

/// `AirAndWaterRandomPos.getPos`：朝视线方向找空中或水里的落点。
///
/// `AirAndWaterRandomPos.getPos`: an air or water spot towards the facing.
#[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
pub(crate) fn air_and_water_random_pos(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    horizontal: i32,
    vertical: i32,
    flying_height: i32,
    x_dir: f64,
    z_dir: f64,
    max_radians: f64,
) -> Option<Vec3> {
    let restricted = mob_restricted(me, mob, f64::from(horizontal));
    pick_best(mob, view, || {
        let direction = random_direction_within_radians(
            me,
            (0.0, f64::from(horizontal)),
            vertical,
            flying_height,
            x_dir,
            z_dir,
            max_radians,
        )?;
        let pos = toward_direction(me, mob, f64::from(horizontal), direction);
        if outside_limits(view, pos) || (restricted && !within_home(mob, pos)) {
            return None;
        }
        let pos = move_up_out_of_solid(view, pos);
        if has_malus(mob, view, pos) {
            return None;
        }
        Some(pos)
    })
}

/// `LandRandomPos.generateRandomPosTowardDirection`。
fn land_toward_direction(
    me: &mut Entity,
    mob: &Mob,
    view: &dyn BlockView,
    max_distance: f64,
    restricted: bool,
    direction: BlockPos,
) -> Option<BlockPos> {
    let pos = toward_direction(me, mob, max_distance, direction);
    if outside_limits(view, pos)
        || (restricted && !within_home(mob, pos))
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)`：官方的第三个判定。
        // `GoalUtils.isNotStable(mob.getNavigation(), pos)`, vanilla's third check.
        || !stable_destination(mob, view, pos)
    {
        return None;
    }
    Some(pos)
}

/// `RandomPos.moveUpOutOfSolid`。
fn move_up_out_of_solid(view: &dyn BlockView, pos: BlockPos) -> BlockPos {
    if !view.block_state(pos).is_solid() {
        return pos;
    }
    let mut moved = pos.above();
    while moved.y <= view.max_y() && view.block_state(moved).is_solid() {
        moved = moved.above();
    }
    moved
}

/// `RandomPos.moveUpToAboveSolid`。
fn move_up_to_above_solid(view: &dyn BlockView, pos: BlockPos, above_solid: i32) -> BlockPos {
    if !view.block_state(pos).is_solid() {
        return pos;
    }
    let mut moved = pos.above();
    while moved.y <= view.max_y() && view.block_state(moved).is_solid() {
        moved = moved.above();
    }
    let first_non_solid = moved.y;
    while moved.y <= view.max_y() && moved.y - first_non_solid < above_solid {
        moved = moved.above();
        if view.block_state(moved).is_solid() {
            moved = moved.below();
            break;
        }
    }
    moved
}

// ---- 敌对目标的查询 ----

/// 当前岛上可攻击的生物快照；跨岛目标读作缺失。
///
/// A local attack target snapshot. Unavailable cross-island targets are absent.
#[derive(Clone, Copy)]
pub struct CombatTarget {
    pub(crate) uid: EntityUid,
    pub(crate) position: Vec3,
    pub(crate) delta: Vec3,
    eye: f32,
    pub(crate) height: f64,
    pub(crate) health: f32,
    pub(crate) effects: crate::entity::ctx::TargetEffects,
    pub(crate) is_raider: bool,
    /// 目标的种类；玩家目标用 `Cow` 占位。
    pub(crate) mob_type: super::MobType,
    /// 目标是玩家（`Mob.doHurtTarget` 的玩家伤害入口）。
    pub(crate) is_player: bool,
    /// `KNOCKBACK_RESISTANCE`，铁傀儡把目标抛起来时用。
    pub(crate) knockback_resistance: f64,
    /// `getBbWidth()`。
    pub(crate) width: f32,
    hitbox: Aabb,
}

impl CombatTarget {
    pub(crate) fn player(view: PlayerView, skeleton: bool) -> Self {
        let feet = view.position;
        let half = if skeleton {
            f64::from(0.6_f32) / 2.0
        } else {
            0.3
        };
        let height = if skeleton {
            f64::from(if view.sneaking { 1.5_f32 } else { 1.8_f32 })
        } else {
            1.8
        };
        Self {
            uid: view.uid,
            position: feet,
            delta: view.delta,
            eye: view.eye_height,
            height,
            health: view.health,
            effects: view.effects,
            is_raider: false,
            mob_type: super::MobType::Cow,
            is_player: true,
            knockback_resistance: 0.0,
            width: 0.6,
            hitbox: Aabb::new(
                feet.x - half,
                feet.y,
                feet.z - half,
                feet.x + half,
                feet.y + height,
                feet.z + half,
            ),
        }
    }

    pub(crate) fn bounds(&self) -> Aabb {
        self.hitbox
    }

    pub(crate) fn eye_y(&self) -> f64 {
        self.position.y + f64::from(self.eye)
    }

    /// `getHitbox()`。
    pub(crate) const fn hitbox(&self) -> Aabb {
        self.hitbox
    }

    pub(crate) fn eye_position(&self) -> Vec3 {
        Vec3::new(self.position.x, self.eye_y(), self.position.z)
    }
}

pub(crate) fn combat_target(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> Option<CombatTarget> {
    target_by_uid(me, mob, ctx, mob.target?)
}

fn target_in_follow_range(me: &Entity, mob: &Mob, target: CombatTarget) -> bool {
    target_in_scaled_follow_range(me, mob, target, 1.0)
}

fn target_in_scaled_follow_range(me: &Entity, mob: &Mob, target: CombatTarget, scale: f64) -> bool {
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
        * scale;
    me.position.distance_to_sqr(target.position) <= range * range
}

/// `TargetGoal.canContinueToUse` 不看视线的部分：目标还能打、在跟随距离内。
///
/// `TargetGoal.canContinueToUse` without the sight memory.
pub(super) fn target_goal_can_continue(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    combat_target(me, mob, ctx).is_some_and(|target| target_in_follow_range(me, mob, target))
}

/// `Mob.getMaxHeadXRot`：坐着的狼是 20，美西螈和海豚 1，史莱姆一支（`AbstractCubeMob`）0，
/// 其余 40。
///
/// `Mob.getMaxHeadXRot`: 20 for a sitting wolf, 1 for axolotls and dolphins, 0 for the
/// `AbstractCubeMob` family, otherwise 40.
pub(crate) fn max_head_x_rot(mob: &Mob) -> f32 {
    if matches!(
        mob.mob_type,
        super::MobType::Axolotl | super::MobType::Dolphin
    ) {
        1.0
    } else if mob.mob_type.is_cube_mob() {
        0.0
    } else if mob.mob_type == super::MobType::Wolf {
        super::wolf::max_head_x_rot(mob)
    } else if super::guardian::is_guardian(mob.mob_type) {
        // `Guardian.getMaxHeadXRot()` = 180。
        // `Guardian.getMaxHeadXRot()` = 180.
        180.0
    } else if mob.mob_type == super::MobType::Shulker {
        // `Shulker.getMaxHeadXRot()` = 180。
        // `Shulker.getMaxHeadXRot()` = 180.
        super::shulker::MAX_HEAD_ROT
    } else {
        super::control::MAX_HEAD_X_ROT as f32
    }
}

fn target_by_uid(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    uid: EntityUid,
) -> Option<CombatTarget> {
    // 骷髅、苦力怕、蜘蛛、末影人、北极熊、狐狸、狼、羊驼、女巫和豹猫会把别的生物当目标；
    // 僵尸一系要打村民 / 铁傀儡 / 海龟，史莱姆要打铁傀儡，也都能以生物为目标。
    // Skeletons, creepers, spiders, endermen, polar bears, foxes, wolves, llamas,
    // witches and ocelots can target other mobs; zombies (villagers, iron golems,
    // turtles) and slimes (iron golems) do too.
    let mobs_allowed = mob.mob_type.full_target_rules()
        || mob.mob_type.is_raider()
        || mob.mob_type.is_zombie()
        || matches!(
            mob.mob_type,
            super::MobType::Slime
                | super::MobType::MagmaCube
                | super::MobType::PolarBear
                | super::MobType::Fox
                | super::MobType::Wolf
                | super::MobType::Llama
                | super::MobType::TraderLlama
                | super::MobType::Ocelot
                | super::MobType::Cat
                | super::MobType::Bee
                | super::MobType::Panda
                | super::MobType::Rabbit
                | super::MobType::IronGolem
                | super::MobType::SnowGolem
        );
    if !mobs_allowed && player_by_uid(ctx.blocks(), uid).is_none() {
        return None;
    }
    attack_candidate(me, mob, ctx, uid)
}

/// `Mob.getTarget` / `TargetingConditions` 共用的「能不能打」：活着、不是旁观或创造玩家、
/// 和平难度不打玩家，可驯服动物不打主人。
///
/// The shared "can attack" test: alive, not a spectator or creative player,
/// no players on peaceful, and tamed animals spare their owner.
pub(super) fn attack_candidate(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    uid: EntityUid,
) -> Option<CombatTarget> {
    // 骷髅、北极熊、羊驼和用完整目标规则的敌对生物按精确的玩家碰撞箱算，其余用一个近似的。
    // Skeletons, polar bears, llamas and the hostile mobs with full target rules use
    // the exact player box; other mobs use an approximation.
    let exact_player_box = mob.mob_type.full_target_rules()
        || matches!(
            mob.mob_type,
            super::MobType::PolarBear | super::MobType::Llama | super::MobType::TraderLlama
        );
    if let Some(player) = player_by_uid(ctx.blocks(), uid) {
        // `IronGolem.canAttack`：玩家造的不打玩家。
        // `IronGolem.canAttack`: a player-created golem never attacks players.
        if mob.mob_type == super::MobType::IronGolem && mob.iron_golem.is_player_created() {
            return None;
        }
        // `LivingEntity.canAttack`：和平难度只排除玩家目标。
        // `LivingEntity.canAttack`: peaceful only rules out player targets.
        return (ctx.blocks().difficulty() != 0
            && player.alive
            && !player.spectator
            && !player.creative
            && !allied(me, mob, ctx.blocks(), &player)
            && !super::tame::refuses_target(mob, player.uuid))
        .then(|| CombatTarget::player(player, exact_player_box));
    }
    let (target, alive) = mob_target_view(ctx, uid)?;
    if !alive {
        return None;
    }
    // 铁傀儡不打苦力怕；雪傀儡的 `Enemy` 选择器包括苦力怕。
    // Only the iron golem refuses creepers; the snow golem's `Enemy` selector includes them.
    if mob.mob_type == super::MobType::IronGolem && target.mob_type == super::MobType::Creeper {
        return None;
    }
    Some(target)
}

/// 别的生物当目标时的样子，和它活没活着（没被移除且血量大于 0）。
///
/// Another mob seen as a target, and whether it is alive (not removed, health above 0).
fn mob_target_view(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<(CombatTarget, bool)> {
    let other = ctx.other(uid)?;
    let KindPublic::Mob(target) = &other.kind else {
        return None;
    };
    let (_, _, eye) = target.mob_type.dimensions(target.baby);
    let view = CombatTarget {
        uid,
        position: other.position,
        delta: other.delta,
        eye,
        height: f64::from(target.dimensions().1),
        health: target.health,
        effects: target.effects,
        is_raider: target.mob_type.is_raider(),
        mob_type: target.mob_type,
        is_player: false,
        knockback_resistance: target
            .attributes
            .value(mc_bamboo_data::registries::attribute::KNOCKBACK_RESISTANCE),
        width: target.dimensions().0,
        hitbox: other.bounding_box(),
    };
    Some((view, !other.removed && target.is_alive()))
}

/// `RangedAttackGoal` 的目标：不看难度、创造模式，只要找得到；第二项是 `isAlive()`。
///
/// The `RangedAttackGoal` target: no difficulty or creative filter, just
/// found; the flag is `isAlive()`.
pub(super) fn target_view(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<(CombatTarget, bool)> {
    if let Some(player) = player_by_uid(ctx.blocks(), uid) {
        return Some((CombatTarget::player(player, true), player.alive));
    }
    mob_target_view(ctx, uid)
}

/// `TargetGoal.canContinueToUse`，`mustSee` 为真：打得了、在跟随距离内、看不见的刻数没超过
/// `limit`。`HurtByTargetGoal.start` 把 `unseenMemoryTicks` 设成 300，所以 `limit` 是它折半。
///
/// `TargetGoal.canContinueToUse` with `mustSee`: attackable, within follow
/// range, and unseen for no more than `limit` ticks (half of the 300 that
/// `HurtByTargetGoal.start` sets).
fn target_can_continue_seen(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    unseen_ticks: &mut i32,
    limit: i32,
) -> bool {
    let Some(target) = combat_target(me, mob, ctx) else {
        return false;
    };
    if !target_in_follow_range(me, mob, target) {
        return false;
    }
    if living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position()) {
        *unseen_ticks = 0;
    } else {
        *unseen_ticks += 1;
        if *unseen_ticks > limit {
            return false;
        }
    }
    true
}

fn alive_target(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<CombatTarget> {
    target_view(ctx, uid).and_then(|(target, alive)| alive.then_some(target))
}

/// `NearestAttackableTargetGoal.findTarget` 的玩家分支：按 `FOLLOW_RANGE`
/// 找最近、看得见、非创造/旁观且在战斗条件下能被打的目标。
/// 当前目标的快照；没有目标或目标不在本岛时为 `None`。
///
/// The current target's snapshot; `None` without a target or when it is on another island.
pub(crate) fn current_combat_target(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
) -> Option<CombatTarget> {
    combat_target(me, mob, ctx)
}

/// 当前目标是不是在水里；没有目标时为假。
///
/// Whether the current target is in water; false without a target.
pub(crate) fn current_target_in_water(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    combat_target(me, mob, ctx).is_some_and(|target| combat_target_in_water(ctx, &target))
}

/// 目标是不是在水里。生物读 `MobPublic.in_water`（上一刻的流体跟踪），玩家没有这个字段，
/// 按脚下那一格是不是水判断。
///
/// Whether the target is in water. Mobs read `MobPublic.in_water` (last tick's fluid
/// tracking); players have no such field, so the block under their feet decides.
fn combat_target_in_water(ctx: &dyn EntityCtx, target: &CombatTarget) -> bool {
    let view = ctx.blocks();
    if let Some(other) = ctx.other(target.uid) {
        return match &other.kind {
            KindPublic::Mob(mob) => mob.in_water,
            _ => view
                .fluid_state(BlockPos::containing(other.position))
                .is_tagged(fluid_tags::WATER),
        };
    }
    let mut found = false;
    view.for_each_player(&mut |player| {
        if player.uid == target.uid {
            found = view
                .fluid_state(BlockPos::containing(player.position))
                .is_tagged(fluid_tags::WATER);
        }
    });
    found
}

/// `Drowned.DrownedGoToWaterGoal.getWaterPos`：10 次随机偏移，找水方块。
///
/// `Drowned.DrownedGoToWaterGoal.getWaterPos`: ten random offsets, looking for water.
fn water_pos(me: &mut Entity, view: &dyn BlockView) -> Option<Vec3> {
    let base = me.block_position();
    for _ in 0..10 {
        let pos = BlockPos::new(
            base.x + me.random.next_int_bounded(20) - 10,
            base.y + 2 - me.random.next_int_bounded(8),
            base.z + me.random.next_int_bounded(20) - 10,
        );
        if view.block_state(pos).is(mc_bamboo_data::blocks::WATER) {
            return Some(Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ));
        }
    }
    None
}

/// `MoveToBlockGoal.findNearestBlock` 的扫描顺序：纵向 0、1、-1、2、-2，再按半径
/// 0..R 和方环。`isWithinHome` 对没有家的生物恒真。
///
/// The `MoveToBlockGoal.findNearestBlock` scan order: vertical 0, 1, -1, 2, -2, then
/// radius 0..R around a square ring. `isWithinHome` is always true without a home.
fn find_beach_target(
    me: &Entity,
    _mob: &Mob,
    ctx: &dyn EntityCtx,
    search_range: i32,
    vertical_range: i32,
) -> Option<BlockPos> {
    let view = ctx.blocks();
    let mob_pos = me.block_position();
    let mut y = 0;
    while y <= vertical_range {
        for r in 0..search_range {
            let mut x = 0;
            while x <= r {
                let mut z = if x < r && x > -r { r } else { 0 };
                while z <= r {
                    let pos = BlockPos::new(mob_pos.x + x, mob_pos.y + y - 1, mob_pos.z + z);
                    if beach_target_valid(view, pos) {
                        return Some(pos);
                    }
                    z = if z > 0 { -z } else { 1 - z };
                }
                x = if x > 0 { -x } else { 1 - x };
            }
        }
        y = if y > 0 { -y } else { 1 - y };
    }
    let _ = view;
    None
}

/// `DrownedGoToBeachGoal.isValidTarget`：上面两格空、脚下这格能站。
///
/// `DrownedGoToBeachGoal.isValidTarget`: two empty blocks above and a standable floor.
fn beach_target_valid(view: &dyn BlockView, pos: BlockPos) -> bool {
    view.block_state(pos.above()).is_air()
        && view.block_state(pos.above().above()).is_air()
        && view.is_face_sturdy(pos, mc_bamboo_core::Direction::Up, SupportType::Full)
}

fn nearest_attackable(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    kind: TargetType,
) -> Option<EntityUid> {
    if ctx.blocks().difficulty() == 0 {
        return None;
    }
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
        * kind.follow_scale();
    let view = ctx.blocks();
    let mut players = Vec::new();
    view.for_each_player(&mut |player| players.push(*player));
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let mut best = f64::MAX;
    let mut found = None;
    for player in players {
        // 战斗用的 `TargetingConditions.test`：`targeter.canAttack(target)` 要求
        // `Player.canBeSeenAsEnemy()`，能力里 `invulnerable` 的玩家（创造模式）在测距离和
        // 视线之前就被排除，目标选择器不会为他启动。
        // Combat `TargetingConditions.test`: `targeter.canAttack(target)` needs
        // `Player.canBeSeenAsEnemy()`, so a player with the `invulnerable` ability
        // (creative) is rejected before the range and sight checks and never starts the goal.
        if player.creative {
            continue;
        }
        // 选择器（`isAngryAt`）在 `TargetingConditions.test` 里先于距离和视线。
        // The selector (`isAngryAt`) runs before range and sight in `TargetingConditions.test`.
        if kind == TargetType::AngerPlayer
            && !super::neutral::is_angry_at_player(mob, &player, view)
        {
            continue;
        }
        // `Slime.addTargetingGoals` / `MagmaCube.addTargetingGoals` 的选择器：高度差不超过 4。
        // The `Slime` / `MagmaCube.addTargetingGoals` selector: at most 4 blocks of height
        // difference.
        if mob.mob_type.is_slime_like()
            && !super::slime::accepts_target_height(me, player.position.y)
        {
            continue;
        }
        // `Ghast.registerGoals` 的选择器同样是高度差不超过 4。
        // The `Ghast.registerGoals` selector is the same 4-block height limit.
        if mob.mob_type == super::MobType::Ghast
            && !super::ghast::accepts_target_height(me, player.position.y)
        {
            continue;
        }
        // `Drowned.okTarget` 是玩家那条目标的子选择器：白天只打在水里的玩家。
        //
        // The drowned's `okTarget` subselector: in daylight it only targets wet players.
        if mob.mob_type == super::MobType::Drowned
            && view.is_bright_outside()
            && !view
                .fluid_state(BlockPos::containing(player.position))
                .is_tagged(fluid_tags::WATER)
        {
            continue;
        }
        if !allied(me, mob, view, &player)
            && targeting_test(me, mob, view, &player, range, true, true)
        {
            // `getNearestEntity`：按玩家脚下的位置到生物 (x, eyeY, z) 的距离排名。
            // `getNearestEntity` ranks the player's feet against the mob's eye point.
            let distance = player.position.distance_to_sqr(eye);
            if distance < best {
                best = distance;
                found = Some(player.uid);
            }
        }
    }
    found
}

/// `LlamaAttackWolfGoal.findTarget`：四分之一跟随距离内、看得见的最近野狼（`!wolf.isTame()`）。
///
/// `LlamaAttackWolfGoal.findTarget`: the nearest untamed wolf in sight within
/// a quarter of `FOLLOW_RANGE`.
fn nearest_wild_wolf_target(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
        * 0.25;
    let area = me.bounding_box().inflate(range, range, range);
    let mut candidates = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        if other.uid == me.id
            || other.removed
            || !public.is_alive()
            || public.mob_type != super::MobType::Wolf
            || public.tame_flags & super::tame::FLAG_TAME != 0
        {
            return;
        }
        let (_, _, eye) = public.mob_type.dimensions(public.baby);
        candidates.push((other.uid, other.position, eye));
    });
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let limit = mth::java_max(range, 2.0);
    let mut best = -1.0_f64;
    let mut found = None;
    for (uid, position, target_eye) in candidates {
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let target_eye = Vec3::new(position.x, position.y + f64::from(target_eye), position.z);
        if !living::has_line_of_sight(me, mob, ctx.blocks(), uid, target_eye) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// 狐狸鱼目标的选择器：官方 `instanceof AbstractSchoolingFish`，不含河豚。
///
/// The fox fish selector: vanilla's `instanceof AbstractSchoolingFish`, excluding
/// pufferfish.
const fn is_schooling_fish(kind: super::MobType) -> bool {
    matches!(
        kind,
        super::MobType::Cod | super::MobType::Salmon | super::MobType::TropicalFish
    )
}

/// `Turtle.BABY_ON_LAND_SELECTOR`：`isBaby() && !isInWater()`。
/// [`TargetType::BabyTurtleOnLand`] 的海龟目标和野狼的 `NonTameRandomTargetGoal`
/// 共用这一个选择器，选目标和重测目标都用它。
///
/// `Turtle.BABY_ON_LAND_SELECTOR`: `isBaby() && !isInWater()`. Both the
/// [`TargetType::BabyTurtleOnLand`] turtle goal and the wild wolf's
/// `NonTameRandomTargetGoal` share this selector, for finding and re-testing a target.
pub(super) fn baby_turtle_on_land(public: &super::MobPublic) -> bool {
    public.mob_type == super::MobType::Turtle && public.baby && !public.in_water
}

/// `NearestAttackableTargetGoal.findTarget` 的生物分支：`FOLLOW_RANGE` 方盒里、
/// 类型符合、看得见、在跟随距离内的最近一个（从眼睛高度量）。
///
/// The mob branch of `NearestAttackableTargetGoal.findTarget`: the nearest
/// matching mob in sight within the follow range, measured from the eyes.
pub(crate) fn nearest_mob_target(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    matches: impl Fn(super::MobType) -> bool,
) -> Option<EntityUid> {
    nearest_mob_target_with(me, mob, ctx, |public| matches(public.mob_type))
}

/// 按完整 [`super::MobPublic`] 谓词找最近的可攻击生物目标。
///
/// Find the nearest attackable mob target matching a full [`super::MobPublic`] predicate.
pub(crate) fn nearest_mob_target_with(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    matches: impl Fn(&super::MobPublic) -> bool,
) -> Option<EntityUid> {
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
    let area = me.bounding_box().inflate(range, range, range);
    let mut candidates = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        if other.uid == me.id || other.removed || !public.is_alive() || !matches(public) {
            return;
        }
        let (_, _, eye) = public.mob_type.dimensions(public.baby);
        let visibility = public.visibility_percent(Some(mob.mob_type.entity_type()));
        candidates.push((other.uid, other.position, eye, visibility));
    });
    let eye = Vec3::new(
        me.position.x,
        me.position.y + f64::from(mob.eye_height),
        me.position.z,
    );
    let mut best = -1.0_f64;
    let mut found = None;
    for (uid, position, target_eye, visibility) in candidates {
        let limit = mth::java_max(range * visibility, 2.0);
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let target_eye = Vec3::new(position.x, position.y + f64::from(target_eye), position.z);
        if !living::has_line_of_sight(me, mob, ctx.blocks(), uid, target_eye) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// `LeapAtTargetGoal.canUse`。
fn leap_can_use(me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    let Some(target) = combat_target(me, mob, ctx) else {
        return false;
    };
    let distance = me.position.distance_to_sqr(target.position);
    if !(4.0..=16.0).contains(&distance) {
        return false;
    }
    me.on_ground && me.random.next_int_bounded(reduced_tick_delay(5)) == 0
}

/// `LeapAtTargetGoal.start`。
fn leap_start(me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx, yd: f32) {
    let Some(target) = combat_target(me, mob, ctx) else {
        return;
    };
    let movement = me.delta;
    let mut delta = Vec3::new(
        target.position.x - me.position.x,
        0.0,
        target.position.z - me.position.z,
    );
    if delta.length_sqr() > 1.0e-7 {
        delta = delta.normalize().scale(0.4).add(movement.scale(0.2));
    }
    me.delta = Vec3::new(delta.x, f64::from(yd), delta.z);
}

/// `PathfinderMob.isWithinMeleeAttackRange`：用实体交互范围算的方形距离。
pub(super) fn within_melee_range(
    me: &Entity,
    mob: &Mob,
    target: CombatTarget,
    ctx: &dyn EntityCtx,
) -> bool {
    // `Mob.DEFAULT_ATTACK_REACH = sqrt(2.04f) - 0.6f`（26.3 字节码）。
    // 官方用 `getAttackBoundingBox(reach).intersects(target.getHitbox())`，
    // 这里按双方 Aabb 膨胀后的相交判定，而不是旧的「交互范围 + 1」方格。
    let reach = 2.039_999_961_853_027_3_f64.sqrt() - f64::from(0.6_f32);
    let (width, height) = mob.dimensions();
    let half = f64::from(width) / 2.0;
    let mut min_x = me.position.x - half;
    let mut max_x = me.position.x + half;
    let mut min_z = me.position.z - half;
    let mut max_z = me.position.z + half;
    // `Mob.getAttackBoundingBox(reach)`：乘客把自己的包围盒与**载具**的水平包围盒
    // 取并集（min/max X、Z），竖直方向仍用自己的 minY/maxY，再水平膨胀 `reach`。
    // 鸡骑士里鸡在骑手前方，合并后攻击盒多伸出一截，近战命中/收手时刻因而早一刻。
    // A passenger's attack box is the X/Z hull of its own and the vehicle's
    // bounding boxes (`Mob.getAttackBoundingBox`); Y stays its own. For a chicken
    // jockey the chicken is ahead of the rider, so the hull reaches one tick earlier.
    if let Some(vehicle_uid) = me.vehicle
        && let Some(vehicle) = ctx.other(vehicle_uid)
    {
        let v = vehicle.bounding_box();
        min_x = min_x.min(v.min_x);
        max_x = max_x.max(v.max_x);
        min_z = min_z.min(v.min_z);
        max_z = max_z.max(v.max_z);
    }
    // `getAttackBoundingBox` 只在水平方向膨胀（`inflate(reach, 0, reach)`）。
    // `getAttackBoundingBox` only grows horizontally (`inflate(reach, 0, reach)`).
    let mut ours = crate::shape::Aabb::new(
        min_x - reach,
        me.position.y,
        min_z - reach,
        max_x + reach,
        me.position.y + f64::from(height),
        max_z + reach,
    );
    // `Ravager.getAttackBoundingBox`：在 `super` 之后水平各收 0.05（`deflate(0.05, 0, 0.05)`）。
    // `Ravager.getAttackBoundingBox`: `deflate(0.05, 0, 0.05)` after `super`.
    if mob.mob_type == super::MobType::Ravager {
        ours = crate::shape::Aabb::new(
            ours.min_x + 0.05,
            ours.min_y,
            ours.min_z + 0.05,
            ours.max_x - 0.05,
            ours.max_y,
            ours.max_z - 0.05,
        );
    }
    ours.intersects(target.hitbox)
}

/// `FleeSunGoal.getHidePos`：10 次随机采样，找看不见天且路径代价小于 0 的格子。
fn flee_sun_target(me: &mut Entity, _mob: &Mob, ctx: &dyn EntityCtx) -> Option<Vec3> {
    let centre = me.block_position();
    for _ in 0..10 {
        let x = me.random.next_int_bounded(20) - 10;
        let y = me.random.next_int_bounded(6) - 3;
        let z = me.random.next_int_bounded(20) - 10;
        let pos = centre.offset(x, y, z);
        if ctx.blocks().can_see_sky(pos) {
            continue;
        }
        let cost = monster_walk_target_value(ctx.blocks(), pos);
        if cost < 0.0 {
            return Some(Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ));
        }
    }
    None
}

/// `Monster.getWalkTargetValue = -LevelReader.getPathfindingCostFromLightLevels`。
pub(crate) fn monster_walk_target_value(view: &dyn BlockView, pos: BlockPos) -> f32 {
    let raw = view.max_local_raw_brightness(pos, view.sky_darken()) as f32 / 15.0;
    let magic = raw / (4.0 - 3.0 * raw);
    -(magic - 0.5)
}

/// `RemoveBlockGoal.isValidTarget`：区块在、蛋在、上面两格是空气。
fn valid_turtle_egg_target(view: &dyn BlockView, pos: BlockPos) -> bool {
    view.is_loaded(pos)
        && view.block_state(pos).is(mc_bamboo_data::blocks::TURTLE_EGG)
        && view.block_state(pos.above()).is_air()
        && view.block_state(pos.above().above()).is_air()
}

/// `RemoveBlockGoal.getPosWithBlock`：实体脚下附近 6 格里第一块海龟蛋。
fn turtle_egg_at(view: &dyn BlockView, pos: BlockPos) -> Option<BlockPos> {
    let egg = mc_bamboo_data::blocks::TURTLE_EGG;
    if view.block_state(pos).is(egg) {
        return Some(pos);
    }
    let below = pos.below();
    [
        below,
        pos.west(),
        pos.east(),
        pos.north(),
        pos.south(),
        below.below(),
    ]
    .into_iter()
    .find(|candidate| view.block_state(*candidate).is(egg))
}

/// `MoveToBlockGoal.findNearestBlock`：以实体脚下一格为基准搜海龟蛋。
///
/// `RemoveBlockGoal` 构造 `MoveToBlockGoal(mob, speed, 24, 3)`。官方的三层循环都按
/// `0, 1, -1, 2, -2, …` 的顺序走：纵向 `y` 从 0 到 3，水平半径 `r` 从 0 到 23，
/// 每圈先 `x` 后 `z`，`|x| < r` 时 `z` 只取 `±r`。第一个 `isValidTarget` 的格子就是目标。
fn nearest_turtle_egg(me: &Entity, ctx: &dyn EntityCtx) -> Option<BlockPos> {
    const SEARCH_RANGE: i32 = 24;
    const VERTICAL_RANGE: i32 = 3;
    let next = |v: i32| if v > 0 { -v } else { 1 - v };
    let centre = me.block_position();
    let view = ctx.blocks();
    let mut y = 0;
    while y <= VERTICAL_RANGE {
        for r in 0..SEARCH_RANGE {
            let mut x = 0;
            while x <= r {
                let mut z = if x < r && x > -r { r } else { 0 };
                while z <= r {
                    let pos = centre.offset(x, y - 1, z);
                    if valid_turtle_egg_target(view, pos) {
                        return Some(pos);
                    }
                    z = next(z);
                }
                x = next(x);
            }
        }
        y = next(y);
    }
    None
}

pub(super) fn can_target_player(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    player: PlayerView,
) -> bool {
    !player.creative
        && ctx.blocks().difficulty() != 0
        && targeting_test(
            me,
            mob,
            ctx.blocks(),
            &player,
            mob.attributes
                .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE),
            true,
            true,
        )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        BlockTicks, World,
        entity::{
            ctx::PreciseCtx,
            mob::{MobType, throttle::test_player},
        },
        testing::TestLevel,
    };

    /// `DrownedTridentAttackGoal`：`start` 的 `startUsingItem(MAIN_HAND)` 对三叉戟发
    /// `ITEM_INTERACT_START`（空手什么也不发、也不进使用状态），`stop` 的 `stopUsingItem` 发
    /// `ITEM_INTERACT_FINISH`。
    ///
    /// `DrownedTridentAttackGoal`: `start`'s `startUsingItem(MAIN_HAND)` emits
    /// `ITEM_INTERACT_START` for the trident (an empty hand emits nothing and does not start
    /// using), and `stop`'s `stopUsingItem` emits `ITEM_INTERACT_FINISH`.
    #[test]
    fn the_drowned_trident_goal_emits_item_interact_start_and_finish() {
        use crate::game_event::GameEvent;
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
        for held in [mc_bamboo_data::items::TRIDENT, mc_bamboo_data::items::AIR] {
            let mut level = TestLevel::new();
            level.enable_game_event_log();
            let mut ticks = BlockTicks::default();
            let mut me = Entity::by_mob_type(MobType::Drowned, Vec3::new(0.5, 64.0, 0.5));
            let mut mob = Mob::new(MobType::Drowned);
            mob.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(held, 1));
            let mut goal = Goal::DrownedTridentAttack {
                target: None,
                attack_time: -1,
                see_time: 0,
            };
            {
                let mut world = World::new(&mut level, &mut ticks);
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                start_goal(&mut goal, &mut me, &mut mob, &mut ctx);
            }
            let started: Vec<_> = level
                .take_game_event_log()
                .into_iter()
                .map(|(event, _, _)| event)
                .collect();
            assert_eq!(mob.using_item_flags & 1, u8::from(held != 0), "{held}");
            {
                let mut world = World::new(&mut level, &mut ticks);
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                stop_goal(&mut goal, &mut me, &mut mob, &mut ctx);
            }
            let stopped: Vec<_> = level
                .take_game_event_log()
                .into_iter()
                .map(|(event, _, _)| event)
                .collect();
            if held == mc_bamboo_data::items::TRIDENT {
                assert_eq!(started, vec![GameEvent::ItemInteractStart]);
                assert_eq!(stopped, vec![GameEvent::ItemInteractFinish]);
            } else {
                assert!(started.is_empty(), "{started:?}");
                assert!(stopped.is_empty(), "{stopped:?}");
            }
        }
    }

    /// 官方 `TargetingConditions.forCombat()` 经 `canBeSeenAsEnemy()` 排除创造玩家；
    /// `forNonCombat()`（LookAtPlayer / Tempt）不排除。
    ///
    /// Vanilla `forCombat()` excludes creative players via `canBeSeenAsEnemy()`,
    /// while `forNonCombat()` does not.
    #[test]
    fn targeting_combat_excludes_creative_players() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let world = World::new(&mut level, &mut ticks);
        let me = Entity::by_mob_type(MobType::Guardian, Vec3::new(0.5, 62.0, 0.5));
        let mut mob = Mob::new(MobType::Guardian);
        let mut player = test_player(1, Vec3::new(8.5, 61.0, 0.5));

        // 生存玩家：战斗目标可过。
        assert!(targeting_test(
            &me, &mut mob, &world, &player, 0.0, false, true
        ));
        player.creative = true;
        // 创造玩家：战斗目标被排除，非战斗目标仍可过。
        assert!(!targeting_test(
            &me, &mut mob, &world, &player, 0.0, false, true
        ));
        assert!(targeting_test(
            &me, &mut mob, &world, &player, 0.0, false, false
        ));
        // 旁观 / 死亡两条路都排除。
        player.creative = false;
        player.spectator = true;
        assert!(!targeting_test(
            &me, &mut mob, &world, &player, 0.0, false, false
        ));
        player.spectator = false;
        player.alive = false;
        assert!(!targeting_test(
            &me, &mut mob, &world, &player, 0.0, false, true
        ));
    }

    /// 玩家被锁定期间切到创造：`Mob.getTarget()` 经 `asValidTarget` 读成 null，
    /// 目标 goal 停止并 `setTarget(null)`；Bamboo 在 `can_continue` 里同步清掉。
    ///
    /// A locked-on player switching to creative: `getTarget()` reads null via
    /// `asValidTarget`, the target goal stops and clears `setTarget(null)`.
    #[test]
    fn target_goal_drops_a_player_that_becomes_creative() {
        let mut level = TestLevel::new();
        let mut player = test_player(1, Vec3::new(8.5, 61.0, 0.5));
        player.creative = true;
        level.players.push(player);
        let mut ticks = BlockTicks::default();
        let mut me = Entity::by_mob_type(MobType::Guardian, Vec3::new(0.5, 62.0, 0.5));
        let mut mob = Mob::new(MobType::Guardian);
        mob.target = Some(1);
        let mut goal = Goal::nearest_target(TargetType::GuardianPrey);
        let mut binding = World::new(&mut level, &mut ticks);
        let mut ctx = PreciseCtx::new(&mut binding, 2);
        assert!(!can_continue(&mut goal, &mut me, &mut mob, &mut ctx));
        assert_eq!(mob.target, None, "切到创造后锁定目标要被放掉");
    }

    /// 蜜蜂目标表第三条 `ResetUniversalAngerTargetGoal(this, true)`：开了 `universalAnger`、
    /// 最近一次被玩家打时启动，重抽自己 400–780 刻的愤怒并提醒跟随距离内（竖直 ±10 格）
    /// 别的蜜蜂；同一次受伤只触发一次。
    ///
    /// The bee's third target goal `ResetUniversalAngerTargetGoal(this, true)`: starts once
    /// per player hit with `universalAnger` on, redraws its own 400–780 tick anger and
    /// alerts other bees within the follow range (±10 vertically).
    #[test]
    fn bee_universal_anger_resets_and_alerts_other_bees() {
        let mut level = TestLevel::new();
        level.rules.universal_anger = true;
        level
            .players
            .push(test_player(1, Vec3::new(3.5, 64.0, 0.5)));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let near = world.spawn_entity(Entity::by_mob_type(MobType::Bee, Vec3::new(2.5, 64.0, 0.5)));
        let high = world.spawn_entity(Entity::by_mob_type(MobType::Bee, Vec3::new(2.5, 80.0, 0.5)));
        let mut selector = super::super::bee_goals::target_goals();
        assert_eq!(selector.goals[2].priority, 3);
        let goal = &mut selector.goals[2].goal;
        assert!(matches!(
            goal,
            Goal::ResetUniversalAnger {
                alert_others: true,
                ..
            }
        ));
        assert_eq!(goal.name(), "ResetUniversalAngerTargetGoal");
        let mut me = Entity::by_mob_type(MobType::Bee, Vec3::new(0.5, 64.0, 0.5));
        me.id = high + 1;
        let now = world.game_time();
        let own = me
            .with_mob(|me, mob| {
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                assert!(!can_use(goal, me, mob, &mut ctx), "never hurt by a player");
                mob.last_hurt_by_mob = Some(near);
                mob.last_hurt_by_mob_timestamp = 7;
                assert!(!can_use(goal, me, mob, &mut ctx), "hurt by a bee");
                mob.last_hurt_by_mob = Some(1);
                assert!(can_use(goal, me, mob, &mut ctx));
                start_goal(goal, me, mob, &mut ctx);
                assert_eq!(mob.last_hurt_by_mob, None);
                assert!(!can_use(goal, me, mob, &mut ctx), "the same hit only once");
                (mob.anger.end_time, mob.bee.anger_end_time)
            })
            .expect("a bee is a mob");
        assert!((now + 400..=now + 780).contains(&own.0), "{own:?}");
        assert_eq!(own.0, own.1);
        let anger = |uid| {
            let entity = world.entity(uid).expect("spawned bee");
            let mob = entity.kind.mob().expect("a bee is a mob");
            (mob.anger.end_time, mob.bee.anger_end_time)
        };
        let alerted = anger(near);
        assert!((now + 400..=now + 780).contains(&alerted.0), "{alerted:?}");
        assert_eq!(alerted.0, alerted.1);
        assert_eq!(anger(high), (-1, -1), "outside the ±10 vertical range");
    }

    /// 一场对每一格都生效的进行中袭击。 / An active raid answered for every cell.
    pub(crate) fn active_raid(id: i32) -> crate::entity::raid::RaidView {
        crate::entity::raid::RaidView {
            id,
            center: BlockPos::new(0, 64, 0),
            has_first_wave_spawned: true,
            is_between_waves: false,
            is_victory: false,
            active: true,
            is_over: false,
            is_loss: false,
            is_stopped: false,
            enchant_odds: 0.0,
            leaders: [0; 8],
            leader_count: 0,
        }
    }

    /// 女巫的 `NearestHealableRaiderTargetGoal`：冷却过了每次检查先抽 `nextBoolean`，
    /// 抽中且自己在进行中的袭击里才找最近的非女巫袭击者（隔壁的女巫被选择器排除）；
    /// 启动时冷却 `reducedTickDelay(200)` 并把袭击者设成目标；冷却期间不再取数。
    ///
    /// The witch's `NearestHealableRaiderTargetGoal`: past the cooldown every check draws
    /// `nextBoolean`, and only a hit inside an active raid searches for the nearest
    /// non-witch raider (the neighbouring witch is filtered out); starting sets the
    /// `reducedTickDelay(200)` cooldown and the target, and no draw happens while it runs.
    #[test]
    fn witch_heals_the_nearest_raider_during_a_raid() {
        let mut level = TestLevel::new();
        level.raid = Some(active_raid(3));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let other_witch = world.spawn_entity(Entity::by_mob_type(
            MobType::Witch,
            Vec3::new(2.5, 64.0, 0.5),
        ));
        let pillager = world.spawn_entity(Entity::by_mob_type(
            MobType::Pillager,
            Vec3::new(5.5, 64.0, 0.5),
        ));
        let mut me = Entity::by_mob_type(MobType::Witch, Vec3::new(0.5, 64.0, 0.5));
        me.id = pillager + 1;
        let selector = super::super::witch::targets();
        let mut goal = selector.goals[1].goal.clone();
        assert_eq!(selector.goals[1].priority, 2);
        assert_eq!(goal.name(), "NearestHealableRaiderTargetGoal");
        me.with_mob(|me, mob| {
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            // 不在袭击里：抽中也找不到。 / Outside the raid nothing is found.
            for _ in 0..16 {
                assert!(!can_use(&mut goal, me, mob, &mut ctx));
            }
            mob.raider.raid_id = Some(3);
            let mut misses = 0;
            while !can_use(&mut goal, me, mob, &mut ctx) {
                misses += 1;
                assert!(misses < 64, "nextBoolean never hit");
            }
            assert!(matches!(
                goal,
                Goal::WitchHealRaiders { found: Some(uid), .. } if uid == pillager
            ));
            start_goal(&mut goal, me, mob, &mut ctx);
            assert_eq!(mob.target, Some(pillager));
            assert!(matches!(
                goal,
                Goal::WitchHealRaiders { cooldown, .. } if cooldown == reduced_tick_delay(200)
            ));
            let before = me.random;
            assert!(!can_use(&mut goal, me, mob, &mut ctx));
            assert_eq!(me.random, before, "no draw while cooling down");
            assert!(can_continue(&mut goal, me, mob, &mut ctx));
            // 远程攻击扔出药水时清目标，目标随即结束。
            // The ranged attack clears the target when it throws, which ends the goal.
            mob.target = None;
            assert!(!can_continue(&mut goal, me, mob, &mut ctx));
        })
        .expect("a witch is a mob");
        let _ = other_witch;
    }

    /// `NearestAttackableWitchTargetGoal.canUse`：治疗冷却没过时短路，不找玩家也不取数。
    ///
    /// `NearestAttackableWitchTargetGoal.canUse` short-circuits during the heal cooldown,
    /// without searching for players or drawing.
    #[test]
    fn witch_player_target_waits_for_the_heal_cooldown() {
        let mut level = TestLevel::new();
        level
            .players
            .push(test_player(1, Vec3::new(3.5, 64.0, 0.5)));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let selector = super::super::witch::targets();
        let mut goal = selector.goals[2].goal.clone();
        let mut me = Entity::by_mob_type(MobType::Witch, Vec3::new(0.5, 64.0, 0.5));
        me.id = crate::entity::FIRST_ENTITY_ID;
        me.with_mob(|me, mob| {
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            mob.witch.players_blocked = true;
            let before = me.random;
            assert!(!can_use(&mut goal, me, mob, &mut ctx));
            assert_eq!(me.random, before);
            mob.witch.players_blocked = false;
            let mut misses = 0;
            while !can_use(&mut goal, me, mob, &mut ctx) {
                misses += 1;
                assert!(misses < 256, "the player is never found");
            }
        })
        .expect("a witch is a mob");
    }

    /// 行商羊驼的 `NearestAttackableTargetGoal(AbstractIllager.class)` 认唤魔者和幻术师，
    /// 不认同是袭击者的女巫和劫掠兽。
    ///
    /// The trader llama's `AbstractIllager` target accepts evokers and illusioners but not
    /// the witch or ravager, which are raiders without being illagers.
    #[test]
    fn trader_llama_targets_every_abstract_illager() {
        for (kind, expected) in [
            (MobType::Evoker, true),
            (MobType::Illusioner, true),
            (MobType::Vindicator, true),
            (MobType::Pillager, true),
            (MobType::Witch, false),
            (MobType::Ravager, false),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let other = world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(5.5, 64.0, 0.5)));
            let mut me = Entity::by_mob_type(MobType::TraderLlama, Vec3::new(0.5, 64.0, 0.5));
            me.id = other + 1;
            let mut goal = Goal::nearest_target(TargetType::Illager);
            let found = me
                .with_mob(|me, mob| {
                    let mut ctx = PreciseCtx::new(&mut world, me.id);
                    (0..64).any(|_| can_use(&mut goal, me, mob, &mut ctx))
                })
                .expect("a trader llama is a mob");
            assert_eq!(found, expected, "{kind:?}");
        }
    }

    /// 僵尸和灾厄村民的 `NearestAttackableTargetGoal(AbstractVillager.class)` 也认流浪商人，
    /// 不认僵尸村民和铁傀儡。
    ///
    /// The zombie and illager `AbstractVillager` target also accepts wandering traders, but
    /// not zombie villagers or iron golems.
    #[test]
    fn villager_targets_include_wandering_traders() {
        for (kind, expected) in [
            (MobType::Villager, true),
            (MobType::WanderingTrader, true),
            (MobType::ZombieVillager, false),
            (MobType::IronGolem, false),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let other = world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(5.5, 64.0, 0.5)));
            let mut me = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
            me.id = other + 1;
            let mut goal = Goal::nearest_target_without_sight(TargetType::Villager);
            let found = me
                .with_mob(|me, mob| {
                    let mut ctx = PreciseCtx::new(&mut world, me.id);
                    (0..64).any(|_| can_use(&mut goal, me, mob, &mut ctx))
                })
                .expect("a zombie is a mob");
            assert_eq!(found, expected, "{kind:?}");
        }
    }

    /// 僵尸的四个目标：`mustSee` 只有村民为假，海龟用 BABY_ON_LAND_SELECTOR。
    ///
    /// The four zombie targets: only the villager goal has `mustSee=false`, and the
    /// turtle goal uses BABY_ON_LAND_SELECTOR.
    #[test]
    fn zombie_targets_match_the_vanilla_constructors() {
        let goals = GoalSelector::zombie_targets().goals;
        let entries: Vec<_> = goals
            .iter()
            .filter_map(|wrapped| match &wrapped.goal {
                Goal::NearestAttackableTarget {
                    kind,
                    must_see,
                    interval,
                    ..
                } => Some((wrapped.priority, *kind, *must_see, *interval)),
                _ => None,
            })
            .collect();
        assert_eq!(
            entries,
            vec![
                (2, TargetType::Player, true, reduced_tick_delay(10)),
                (3, TargetType::Villager, false, reduced_tick_delay(10)),
                (3, TargetType::IronGolem, true, reduced_tick_delay(10)),
                (
                    5,
                    TargetType::BabyTurtleOnLand,
                    true,
                    reduced_tick_delay(10)
                ),
            ]
        );
    }

    /// 按类型筛的守卫者目标搜索和朴素全量扫描逐位相同：塔里几百只守卫者、
    /// 混进鱿鱼 / 发光鱿鱼 / 美西螈 / 河豚，以及并列距离时都选同一个 uid。
    ///
    /// Type-filtered guardian targeting is bit-identical to the naive full scan:
    /// hundreds of guardians mixed with squid / glow squid / axolotl / pufferfish,
    /// including tied distances.
    #[test]
    fn guardian_typed_target_scan_matches_naive() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let _me = world.spawn_entity(Entity::by_mob_type(
            MobType::Guardian,
            Vec3::new(0.5, 62.0, 0.5),
        ));
        let mut kinds = Vec::new();
        for i in 0..300 {
            kinds.push((
                MobType::Guardian,
                Vec3::new(1.5 + f64::from(i % 10), 62.0, 1.5 + f64::from(i / 10)),
            ));
        }
        for (i, kind) in [
            MobType::Squid,
            MobType::Pufferfish,
            MobType::GlowSquid,
            MobType::Axolotl,
            MobType::Squid,
        ]
        .into_iter()
        .enumerate()
        {
            kinds.push((kind, Vec3::new(8.5, 62.0, i as f64 + 2.5)));
        }
        for (kind, position) in kinds {
            world.spawn_entity(Entity::by_mob_type(kind, position));
        }
        let me = Entity::by_mob_type(MobType::Guardian, Vec3::new(0.5, 62.0, 0.5));
        let mut mob = Mob::new(MobType::Guardian);
        let ctx = PreciseCtx::new(&mut world, 1);
        let typed = nearest_guardian_target(&me, &mut mob, &ctx);
        let naive = nearest_guardian_target_naive(&me, &mut mob, &ctx);
        assert_eq!(typed, naive);
        assert!(typed.is_some(), "至少要有一只猎物在跟随距离内");
    }

    /// 狐狸的鱼目标只认三种成群鱼，河豚不是 `AbstractSchoolingFish`。
    ///
    /// The fox fish selector accepts only the three schooling fish; pufferfish is not
    /// an `AbstractSchoolingFish`.
    #[test]
    fn fox_fish_target_excludes_pufferfish() {
        use super::super::MobType;
        for kind in [MobType::Cod, MobType::Salmon, MobType::TropicalFish] {
            assert!(is_schooling_fish(kind));
        }
        for kind in [MobType::Pufferfish, MobType::Squid, MobType::Tadpole] {
            assert!(!is_schooling_fish(kind));
        }
    }

    /// `Turtle.BABY_ON_LAND_SELECTOR`：只有陆地上的幼年海龟命中；水里、成年、
    /// 别的生物都不命中。野狼的 `NonTameRandomTargetGoal` 和海龟目标共用它。
    ///
    /// `Turtle.BABY_ON_LAND_SELECTOR`: only a baby turtle out of water matches; a
    /// turtle in water, an adult, or another mob does not. Shared by the wild
    /// wolf's `NonTameRandomTargetGoal` and the turtle goal.
    #[test]
    fn baby_turtle_on_land_selector_matches_vanilla() {
        use super::super::{Mob, MobPublic, MobType};

        let mut baby = Mob::new(MobType::Turtle);
        baby.age = -24000;
        assert!(super::baby_turtle_on_land(&MobPublic::of(
            &baby,
            false,
            &[]
        )));
        // 水里不选。/ In water: not selected.
        assert!(!super::baby_turtle_on_land(&MobPublic::of(
            &baby,
            true,
            &[]
        )));

        let adult = Mob::new(MobType::Turtle);
        assert!(!super::baby_turtle_on_land(&MobPublic::of(
            &adult,
            false,
            &[]
        )));

        let other = Mob::new(MobType::Cod);
        assert!(!super::baby_turtle_on_land(&MobPublic::of(
            &other,
            false,
            &[]
        )));
    }
}
