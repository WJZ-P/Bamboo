//! 生物：官方 `LivingEntity` → `Mob`，再分出 `Animal` → `Cow` 和 `Monster` → `Zombie`。
//!
//! 所有种类共用一个 [`Mob`] 状态，按官方的类分组；每种生物的事实集中在
//! [`MobType`] 的一张表里，牛专属的字段只在 `Cow` 分支读写。一刻的流程在 [`living`]，
//! 移动和方块效果在 [`motion`]，目标在 [`goals`]，寻路在 [`path`] 和 [`navigation`]。
//!
//! tick 期间 [`Mob`] 被从 `Entity.kind` 里暂时取出来，和 `Entity` 本身分开借用；
//! 实体的尺寸因此存在 [`Entity::dimensions`] 上，不从 `kind` 推。
//!
//! Mobs: vanilla `LivingEntity` through `Cow` and `Zombie`. All types share one
//! [`Mob`] state with a [`MobType`] fact table. During a tick the [`Mob`] is moved
//! out of `Entity.kind` so it can be borrowed apart from the entity; sizes
//! therefore live on [`Entity::dimensions`].

pub mod allay;
mod allay_ai;
pub mod armadillo;
pub mod armor_stand;
pub mod attributes;
pub mod avoid;
pub mod axolotl;
pub mod bat;
pub mod bee;
pub mod bee_goals;
pub mod blaze;
pub mod bogged;
pub mod brain;
pub mod breeze;
pub mod bucketable;
pub mod camel;
pub mod cat;
pub mod chicken;
pub mod control;
pub mod conversion;
pub mod copper_golem;
pub mod creaking;
mod creaking_ai;
pub mod creeper;
pub mod crossbow;
pub mod damage;
pub mod dolphin;
pub mod dolphin_goals;
pub mod drowned;
pub mod effects;
pub mod enchantment_wiring;
pub mod ender_dragon;
pub(crate) mod enderman;
pub mod endermite;
pub mod equine;
pub mod equipment;
pub mod evoker;
pub mod farm_variant;
pub mod fish;
pub mod fox;
pub mod fox_goals;
pub mod frog;
pub mod ghast;
pub mod goals;
pub mod goat;
pub(crate) mod golem_goals;
pub mod gossip;
pub mod guardian;
pub mod happy_ghast;
pub mod hoglin;
pub mod hoglin_ai;
pub mod illusioner;
pub mod infested;
pub mod interact;
pub mod iron_golem;
pub mod leash;
pub mod living;
pub mod mannequin;
pub mod melee_weapon;
pub mod mooshroom;
pub mod motion;
pub mod move_through_village;
pub mod natural;
pub mod natural_gen;
pub mod nautilus;
pub mod nautilus_ai;
pub mod navigation;
pub mod nbt;
pub mod nether_spawn;
pub mod neutral;
pub mod ocelot;
pub mod panda;
pub mod parched;
pub mod parrot;
#[cfg(test)]
mod particle_tests;
pub mod path;
pub mod pathfinding;
pub mod patrol;
pub mod phantom;
pub mod phantom_spawner;
pub mod pickup;
pub mod pig;
pub mod piglin;
pub mod piglin_ai;
pub mod pillager;
pub mod plugin_control;
pub mod polar_bear;
pub mod rabbit;
pub mod raider;
pub mod random_teleport;
pub mod ravager;
pub mod sheep;
pub mod shulker;
pub mod silverfish;
pub mod skeleton;
mod skeleton_drops;
pub mod skeleton_horse;
pub mod slime;
pub mod smooth_swim;
pub mod sniffer;
pub mod snow_golem;
pub mod spawn;
#[cfg(test)]
mod spawn_sound_tests;
pub mod spear;
pub mod spellcaster;
pub mod spider;
pub mod squid;
pub mod stray;
pub mod strider;
pub mod sulfur_cube;
pub mod swing;
pub mod tadpole;
pub mod tame;
pub mod throttle;
pub mod thunder;
pub(crate) mod timing;
pub mod trader_llama;
pub mod trial_effects;
pub mod turtle;
pub mod vex;
pub mod village_spawners;
pub mod villager;
pub mod villager_ai;
pub mod vindicator;
pub mod wandering_trader;
pub mod wandering_trader_spawner;
pub mod warden;
pub mod warden_ai;
pub mod warden_spawn;
mod water;
pub mod wild_spawn;
pub mod witch;
pub mod wither;
pub mod wolf;
pub mod wolf_goals;
pub(crate) mod zombie_spawn;
pub mod zombie_villager;
pub mod zombified_piglin;

use mc_bamboo_core::{BlockPos, Vec3};

use self::{
    attributes::Attributes,
    control::{BodyRotationControl, JumpControl, LookControl, MoveControl},
    effects::EffectMap,
    goals::GoalSelector,
    navigation::{NavMob, Navigation},
    path::Malus,
};
use super::{EntityUid, JavaRandom};

/// 载具收到 `START_RIDING_JUMP` 的结果。
///
/// What a vehicle did with `START_RIDING_JUMP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RidingJump {
    /// `canJump()` 为假或刻度不是正数：什么都没做。
    ///
    /// `canJump()` is false or the scale is not positive: nothing happened.
    Refused,
    /// 马科 `handleStartJump`：扬蹄、跳跃声，不发游戏事件。
    ///
    /// The equine `handleStartJump`: rear and the jump sound, no game event.
    Jumped,
    /// 骆驼 / 鹦鹉螺 `handleStartJump`：冲刺声、置 DASH；调用方随后在载具位置发
    /// `ENTITY_ACTION`（来源是载具，官方在声音和置位之间发，次序对外不可见）。
    ///
    /// The camel / nautilus `handleStartJump`: the dash sound and DASH; the caller then
    /// emits `ENTITY_ACTION` from the vehicle at its position (vanilla emits it between the
    /// sound and the flag, which is not observable).
    Dashed,
}

/// 载具收到 `START_RIDING_JUMP`：官方 `ServerGamePacketListenerImpl.handlePlayerCommand` 里
/// 那一支。`canJump()` 是「上了鞍」，骆驼另要 `!refuseToMove()`（没坐着、不在换姿势）。
/// `time` 是游戏刻，骆驼换姿势的判定读它。
///
/// The vehicle got `START_RIDING_JUMP`: the branch of vanilla
/// `ServerGamePacketListenerImpl.handlePlayerCommand`. `canJump()` means "saddled", and a
/// camel also needs `!refuseToMove()` (not sitting and not changing pose). `time` is the
/// game time the camel pose check reads.
pub fn start_riding_jump(
    entity: &mut super::Entity,
    mob: &mut Mob,
    scale: i32,
    time: i64,
) -> RidingJump {
    if scale <= 0
        || mob
            .equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Saddle)
            .is_empty()
        || (mob.mob_type.is_camel() && camel::refuse_to_move(mob, time))
    {
        return RidingJump::Refused;
    }
    // `Camel.handleStartJump` / `AbstractNautilus.handleStartJump`：
    // `makeSound(getDashingSound())`、`gameEvent(ENTITY_ACTION)`、`setDashing(true)`。
    if mob.mob_type.is_camel() {
        // `CamelHusk` 覆写 `getDashingSound`。 / `CamelHusk` overrides `getDashingSound`.
        let sound = if mob.mob_type == MobType::CamelHusk {
            "minecraft:entity.camel_husk.dash"
        } else {
            "minecraft:entity.camel.dash"
        };
        living::make_sound(entity, mob, sound);
        camel::set_dashing(entity, mob, true);
        return RidingJump::Dashed;
    }
    if nautilus::is_nautilus(mob.mob_type) {
        // `getDashSound` 读 `isUnderWater()`：眼睛在水里且身体在水里。
        // `getDashSound` reads `isUnderWater()`: eyes and body in water.
        let under_water = mob.was_eye_in_water && entity.in_water;
        let sound = nautilus::dash_sound(mob.mob_type, under_water);
        living::make_sound(entity, mob, sound);
        mob.nautilus.dashing = true;
        return RidingJump::Dashed;
    }
    if mob.mob_type.is_equine() {
        self::equine::handle_start_jump(entity, mob);
    }
    RidingJump::Jumped
}

/// 生物种类。牛走 `Animal` 一支，僵尸和尸壳走 `Monster` → `Zombie` 一支。
///
/// Mob kinds. Cows use the `Animal` branch; zombies and husks the
/// `Monster` → `Zombie` branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum MobType {
    #[default]
    Cow,
    Mooshroom,
    Rabbit,
    Fox,
    Wolf,
    Pig,
    Sheep,
    Chicken,
    PolarBear,
    Panda,
    Ocelot,
    Cat,
    Parrot,
    Zombie,
    Husk,
    Skeleton,
    Stray,
    Bogged,
    /// 焦骸：`AbstractSkeleton` 一支，箭带 600 刻虚弱。
    ///
    /// Parched: an `AbstractSkeleton` shooting 600-tick weakness arrows.
    Parched,
    Slime,
    Drowned,
    Witch,
    Pillager,
    Creeper,
    Spider,
    CaveSpider,
    Enderman,
    Squid,
    GlowSquid,
    Cod,
    Salmon,
    TropicalFish,
    Pufferfish,
    Turtle,
    Dolphin,
    Axolotl,
    Horse,
    Donkey,
    Mule,
    Llama,
    Armadillo,
    Goat,
    Frog,
    Tadpole,
    Bat,
    Phantom,
    Camel,
    /// 尸壳骆驼：`Camel` 的敌对变体，只在尸壳生成骑士时骑着出现。
    ///
    /// Camel husk: the hostile camel variant, spawned as a husk jockey mount.
    CamelHusk,
    /// 骷髅马，`SkeletonHorse`。
    SkeletonHorse,
    /// 僵尸马，`ZombieHorse`。
    ZombieHorse,
    Bee,
    IronGolem,
    SnowGolem,
    Silverfish,
    Endermite,
    /// 村民。期 2 只有骨架：能生成、存档、受伤死亡，没有大脑 / 职业行为 / 交易。
    ///
    /// Villagers. Phase 2 is the skeleton only: spawning, saving, damage and death;
    /// no brain, profession behaviour or trading.
    Villager,
    /// 僵尸村民：`Zombie` 加 `VillagerData`，可被金苹果 + 虚弱治疗。
    ///
    /// Zombie villagers: a `Zombie` plus `VillagerData`, curable with a golden apple.
    ZombieVillager,
    Guardian,
    ElderGuardian,
    /// 硫磺方块怪，`SulfurCube`。
    SulfurCube,
    /// 嘎枝，`Creaking`。
    Creaking,
    /// 鹦鹉螺，`Nautilus`。
    ///
    /// The `Nautilus`.
    Nautilus,
    /// 僵尸鹦鹉螺，`ZombieNautilus`。
    ///
    /// The `ZombieNautilus`.
    ZombieNautilus,
    /// 铜傀儡，`CopperGolem`。
    ///
    /// The `CopperGolem`.
    CopperGolem,
    /// 监守者，`Warden`。`Monster` → `Warden`，脑驱动，自己是振动监听者。
    ///
    /// The `Warden`. A `Monster` → `Warden`, brain-driven, itself a vibration listener.
    Warden,
    /// 嗅探兽，`Sniffer`。
    /// The `Sniffer`.
    Sniffer,
    /// 旋风人，`Breeze`。试炼密室的敌对生物，射风弹、长跳和滑动。
    ///
    /// The breeze: a trial-chambers hostile that shoots wind charges, long-jumps
    /// and slides.
    Breeze,
    /// 快乐恶魂，`HappyGhast`。可养大的可骑乘飞行生物；幼年用大脑，成年用目标，
    /// 套挽具后最多载四名玩家。
    /// The `HappyGhast`: a growable rideable flying mob. Babies use a brain, adults use
    /// goals, and a harnessed adult carries up to four players.
    HappyGhast,
    /// 卫道士，`Vindicator`（`AbstractIllager` 一支，主手铁斧）。
    ///
    /// Vindicator, an `AbstractIllager` with an iron axe.
    Vindicator,
    /// 劫掠兽，`Ravager`。
    ///
    /// Ravager.
    Ravager,
    /// 唤魔者，`Evoker`（`SpellcasterIllager` 一支）。
    ///
    /// Evoker, a `SpellcasterIllager`.
    Evoker,
    /// 恼鬼，`Vex`（穿墙飞行的怪物，唤魔者召唤）。
    ///
    /// Vex, a wall-phasing flying monster summoned by evokers.
    Vex,
    /// 幻术师，`Illusioner`（`SpellcasterIllager` 加弓箭，只能 `/summon`）。
    ///
    /// Illusioner, a `SpellcasterIllager` with a bow, only available via `/summon`.
    Illusioner,
    /// 悦灵，`Allay`：脑驱动的飞行生物，自己是振动监听者。
    ///
    /// The `Allay`: a brain-driven flying mob that listens for vibrations.
    Allay,
    /// 流浪商人，`WanderingTrader`，与村民共用 `AbstractVillager` 交易层。
    ///
    /// Wandering trader: shares the `AbstractVillager` trading layer with villagers.
    WanderingTrader,
    /// 行商羊驼，`TraderLlama`，继承羊驼、生成时拴在流浪商人身上。
    ///
    /// Trader llama: a llama variant leashed to a wandering trader on spawn.
    TraderLlama,
    /// 盔甲架，`ArmorStand`：`LivingEntity` 一支，没有 AI，靠两段式受伤破坏。
    ///
    /// The armour stand: a `LivingEntity` with no AI, broken by a two-hit hurt.
    ArmorStand,
    /// 巨人。 / Giant.
    Giant,
    /// 人偶。 / Mannequin.
    Mannequin,
    /// 凋灵，`WitherBoss`。三头飞行 Boss：无敌期、Boss 血条、射凋灵之首、半血护甲。
    ///
    /// The `WitherBoss`: a three-headed flying boss with an invulnerability phase,
    /// a boss bar, wither-skull shots and half-health armour.
    Wither,
    /// 末影龙，`EnderDragon`。龙战第 1 期只是不动的占位（飞行、阶段、分体碰撞箱是第 2 期）：
    /// 活着时不跑 AI、物理和计时，存档带 `DragonPhase`，`/kill` 结束龙战。
    ///
    /// The `EnderDragon`. A still placeholder in dragon fight phase 1 (flight,
    /// phases and part hitboxes are phase 2): no AI, physics or timers while
    /// alive; saves `DragonPhase`; `/kill` ends the fight.
    EnderDragon,
    /// 疣猪兽，`Hoglin`：`Animal` 加 `Enemy`，大脑驱动，顶飞攻击、怕诡异菌、
    /// 在主世界僵尸化。
    ///
    /// The `Hoglin`: an `Animal` and `Enemy` driven by a brain, with the throwing
    /// attack, repellent avoidance and overworld zombification.
    Hoglin,
    /// 僵尸疣猪兽，`Zoglin`：`Monster`，大脑驱动，打一切非僵尸疣猪兽 / 苦力怕的活体。
    ///
    /// The `Zoglin`: a brain-driven `Monster` that attacks everything but zoglins and
    /// creepers.
    Zoglin,
    /// 烈焰人，`Blaze`：悬浮、三连小火球、怕水、防火。
    ///
    /// The `Blaze`: hovering, three-shot small fireballs, hurt by water, fire-immune.
    Blaze,
    /// 恶魂，`Ghast`：`Mob` 加 `Enemy`，漂浮、蓄力射大火球、防火。
    ///
    /// The `Ghast`: a `Mob` and `Enemy` that floats, charges and fires large fireballs.
    Ghast,
    /// 岩浆怪，`MagmaCube`：`AbstractCubeMob` 一支，和史莱姆共用大小、分裂和跳跃；
    /// 不怕火，在岩浆里往上跳，小号也打人。
    ///
    /// The `MagmaCube`: an `AbstractCubeMob` sharing size, splitting and hopping with
    /// slimes; fire immune, jumps up through lava and hurts even when tiny.
    MagmaCube,
    /// 凋灵骷髅，`WitherSkeleton`：`AbstractSkeleton` 一支，拿石剑、打中加凋零、不怕火，
    /// 掉凋灵骷髅头颅。
    ///
    /// The `WitherSkeleton`: an `AbstractSkeleton` with a stone sword whose hits wither,
    /// fire immune, dropping wither skeleton skulls.
    WitherSkeleton,
    /// 僵尸猪灵，`ZombifiedPiglin`：`Zombie` 一支，同时是中立生物（`NeutralMob`）——挨打才
    /// 生气、叫上附近的同类，拿金剑、不怕火。
    ///
    /// The `ZombifiedPiglin`: a `Zombie` that is also a `NeutralMob` — angered by hits, it
    /// alerts nearby kin; it holds a golden sword and is fire immune.
    ZombifiedPiglin,
    /// 猪灵，`Piglin`（`AbstractPiglin` 一支）：脑驱动，看金子、以物易物、弩或金剑、
    /// 在主世界僵尸化。
    ///
    /// The `Piglin` (an `AbstractPiglin`): brain-driven, admires gold, barters, carries a
    /// crossbow or a golden sword and zombifies outside the nether.
    Piglin,
    /// 猪灵蛮兵，`PiglinBrute`：金斧、只敌对、守着出生点。
    ///
    /// The `PiglinBrute`: a golden axe, always hostile, guarding its home.
    PiglinBrute,
    /// 炽足兽，`Strider`。下界的 `Animal`：在岩浆面上走，离开岩浆发抖变慢，
    /// 上鞍后由拿诡异菌钓竿的玩家骑。
    ///
    /// The `Strider`: a nether `Animal` that walks on lava, shivers and slows down
    /// off it, and is ridden by a player holding a warped fungus on a stick once saddled.
    Strider,
    /// 潜影贝，`Shulker`（`AbstractGolem` + `Enemy`）：贴在方块面上、开合、瞬移、
    /// 射追踪的潜影弹，被自己的弹打中时可能复制。
    ///
    /// The `Shulker` (an `AbstractGolem` + `Enemy`): attached to a block face, peeks
    /// open and shut, teleports, fires homing bullets and may duplicate when hit by one.
    Shulker,
}

impl MobType {
    /// 全部已建模的种类，也是注册表 ID 索引的来源。
    ///
    /// Every modelled kind, also used to build the registry id index.
    pub const ALL: [Self; 92] = [
        Self::Cow,
        Self::Mooshroom,
        Self::Rabbit,
        Self::Fox,
        Self::Wolf,
        Self::Pig,
        Self::Sheep,
        Self::Chicken,
        Self::PolarBear,
        Self::Panda,
        Self::Ocelot,
        Self::Cat,
        Self::Parrot,
        Self::Horse,
        Self::Donkey,
        Self::Mule,
        Self::Llama,
        Self::Camel,
        Self::CamelHusk,
        Self::Zombie,
        Self::Husk,
        Self::Skeleton,
        Self::Stray,
        Self::Bogged,
        Self::Parched,
        Self::Slime,
        Self::Drowned,
        Self::Witch,
        Self::Pillager,
        Self::Creeper,
        Self::Spider,
        Self::CaveSpider,
        Self::Enderman,
        Self::Squid,
        Self::GlowSquid,
        Self::Cod,
        Self::Salmon,
        Self::TropicalFish,
        Self::Pufferfish,
        Self::Turtle,
        Self::Dolphin,
        Self::Axolotl,
        Self::Armadillo,
        Self::Goat,
        Self::Frog,
        Self::Tadpole,
        Self::Bat,
        Self::Phantom,
        Self::SkeletonHorse,
        Self::ZombieHorse,
        Self::Bee,
        Self::IronGolem,
        Self::SnowGolem,
        Self::Silverfish,
        Self::Endermite,
        Self::Villager,
        Self::ZombieVillager,
        Self::Guardian,
        Self::ElderGuardian,
        Self::SulfurCube,
        Self::Nautilus,
        Self::ZombieNautilus,
        Self::CopperGolem,
        Self::Creaking,
        Self::Warden,
        Self::Sniffer,
        Self::Breeze,
        Self::HappyGhast,
        Self::Vindicator,
        Self::Ravager,
        Self::Evoker,
        Self::Vex,
        Self::Illusioner,
        Self::Allay,
        Self::WanderingTrader,
        Self::TraderLlama,
        Self::ArmorStand,
        Self::Giant,
        Self::Mannequin,
        Self::Wither,
        Self::EnderDragon,
        Self::Hoglin,
        Self::Zoglin,
        Self::Blaze,
        Self::Ghast,
        Self::MagmaCube,
        Self::WitherSkeleton,
        Self::ZombifiedPiglin,
        Self::Piglin,
        Self::PiglinBrute,
        Self::Strider,
        Self::Shulker,
    ];

    /// 注册表 ID。
    pub const fn entity_type(self) -> i32 {
        use mc_bamboo_data::registries::entity_type as ids;
        match self {
            Self::Cow => ids::COW,
            Self::Mooshroom => ids::MOOSHROOM,
            Self::Rabbit => ids::RABBIT,
            Self::Fox => ids::FOX,
            Self::Wolf => ids::WOLF,
            Self::Pig => ids::PIG,
            Self::Sheep => ids::SHEEP,
            Self::Chicken => ids::CHICKEN,
            Self::PolarBear => ids::POLAR_BEAR,
            Self::Panda => ids::PANDA,
            Self::Ocelot => ids::OCELOT,
            Self::Cat => ids::CAT,
            Self::Parrot => ids::PARROT,
            Self::Zombie => ids::ZOMBIE,
            Self::Husk => ids::HUSK,
            Self::Skeleton => ids::SKELETON,
            Self::Stray => ids::STRAY,
            Self::Bogged => ids::BOGGED,
            Self::Parched => ids::PARCHED,
            Self::Slime => ids::SLIME,
            Self::Drowned => ids::DROWNED,
            Self::Witch => ids::WITCH,
            Self::Pillager => ids::PILLAGER,
            Self::Creeper => ids::CREEPER,
            Self::Spider => ids::SPIDER,
            Self::CaveSpider => ids::CAVE_SPIDER,
            Self::Enderman => ids::ENDERMAN,
            Self::Squid => ids::SQUID,
            Self::GlowSquid => ids::GLOW_SQUID,
            Self::Cod => ids::COD,
            Self::Salmon => ids::SALMON,
            Self::TropicalFish => ids::TROPICAL_FISH,
            Self::Pufferfish => ids::PUFFERFISH,
            Self::Turtle => ids::TURTLE,
            Self::Dolphin => ids::DOLPHIN,
            Self::Axolotl => ids::AXOLOTL,
            Self::Horse => ids::HORSE,
            Self::Donkey => ids::DONKEY,
            Self::Mule => ids::MULE,
            Self::Llama => ids::LLAMA,
            Self::Armadillo => ids::ARMADILLO,
            Self::Goat => ids::GOAT,
            Self::Frog => ids::FROG,
            Self::Tadpole => ids::TADPOLE,
            Self::Bat => ids::BAT,
            Self::Phantom => ids::PHANTOM,
            Self::Camel => ids::CAMEL,
            Self::CamelHusk => ids::CAMEL_HUSK,
            Self::SkeletonHorse => ids::SKELETON_HORSE,
            Self::ZombieHorse => ids::ZOMBIE_HORSE,
            Self::Bee => ids::BEE,
            Self::IronGolem => ids::IRON_GOLEM,
            Self::SnowGolem => ids::SNOW_GOLEM,
            Self::Silverfish => ids::SILVERFISH,
            Self::Endermite => ids::ENDERMITE,
            Self::Villager => ids::VILLAGER,
            Self::ZombieVillager => ids::ZOMBIE_VILLAGER,
            Self::Guardian => ids::GUARDIAN,
            Self::ElderGuardian => ids::ELDER_GUARDIAN,
            Self::SulfurCube => ids::SULFUR_CUBE,
            Self::Creaking => ids::CREAKING,
            Self::Nautilus => ids::NAUTILUS,
            Self::ZombieNautilus => ids::ZOMBIE_NAUTILUS,
            Self::CopperGolem => ids::COPPER_GOLEM,
            Self::Warden => ids::WARDEN,

            Self::Sniffer => ids::SNIFFER,
            Self::Breeze => ids::BREEZE,
            Self::HappyGhast => ids::HAPPY_GHAST,
            Self::Vindicator => ids::VINDICATOR,
            Self::Ravager => ids::RAVAGER,
            Self::Evoker => ids::EVOKER,
            Self::Vex => ids::VEX,
            Self::Illusioner => ids::ILLUSIONER,
            Self::Allay => ids::ALLAY,
            Self::WanderingTrader => ids::WANDERING_TRADER,
            Self::TraderLlama => ids::TRADER_LLAMA,
            Self::ArmorStand => ids::ARMOR_STAND,
            Self::Giant => ids::GIANT,
            Self::Mannequin => ids::MANNEQUIN,
            Self::Wither => ids::WITHER,
            Self::EnderDragon => ids::ENDER_DRAGON,
            Self::Hoglin => ids::HOGLIN,
            Self::Zoglin => ids::ZOGLIN,
            Self::Blaze => ids::BLAZE,
            Self::Ghast => ids::GHAST,
            Self::MagmaCube => ids::MAGMA_CUBE,
            Self::WitherSkeleton => ids::WITHER_SKELETON,
            Self::ZombifiedPiglin => ids::ZOMBIFIED_PIGLIN,
            Self::Piglin => ids::PIGLIN,
            Self::PiglinBrute => ids::PIGLIN_BRUTE,
            Self::Strider => ids::STRIDER,
            Self::Shulker => ids::SHULKER,
        }
    }

    /// 存档 / 命令里的官方名字。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cow => "minecraft:cow",
            Self::Mooshroom => "minecraft:mooshroom",
            Self::Rabbit => "minecraft:rabbit",
            Self::Fox => "minecraft:fox",
            Self::Wolf => "minecraft:wolf",
            Self::Pig => "minecraft:pig",
            Self::Sheep => "minecraft:sheep",
            Self::Chicken => "minecraft:chicken",
            Self::PolarBear => "minecraft:polar_bear",
            Self::Panda => "minecraft:panda",
            Self::Ocelot => "minecraft:ocelot",
            Self::Cat => "minecraft:cat",
            Self::Parrot => "minecraft:parrot",
            Self::Zombie => "minecraft:zombie",
            Self::Husk => "minecraft:husk",
            Self::Skeleton => "minecraft:skeleton",
            Self::Stray => "minecraft:stray",
            Self::Bogged => "minecraft:bogged",
            Self::Parched => "minecraft:parched",
            Self::Slime => "minecraft:slime",
            Self::Drowned => "minecraft:drowned",
            Self::Witch => "minecraft:witch",
            Self::Pillager => "minecraft:pillager",
            Self::Creeper => "minecraft:creeper",
            Self::Spider => "minecraft:spider",
            Self::CaveSpider => "minecraft:cave_spider",
            Self::Enderman => "minecraft:enderman",
            Self::Squid => "minecraft:squid",
            Self::GlowSquid => "minecraft:glow_squid",
            Self::Cod => "minecraft:cod",
            Self::Salmon => "minecraft:salmon",
            Self::TropicalFish => "minecraft:tropical_fish",
            Self::Pufferfish => "minecraft:pufferfish",
            Self::Turtle => "minecraft:turtle",
            Self::Dolphin => "minecraft:dolphin",
            Self::Axolotl => "minecraft:axolotl",
            Self::Horse => "minecraft:horse",
            Self::Donkey => "minecraft:donkey",
            Self::Mule => "minecraft:mule",
            Self::Llama => "minecraft:llama",
            Self::Armadillo => "minecraft:armadillo",
            Self::Goat => "minecraft:goat",
            Self::Frog => "minecraft:frog",
            Self::Tadpole => "minecraft:tadpole",
            Self::Bat => "minecraft:bat",
            Self::Phantom => "minecraft:phantom",
            Self::Camel => "minecraft:camel",
            Self::CamelHusk => "minecraft:camel_husk",
            Self::SkeletonHorse => "minecraft:skeleton_horse",
            Self::ZombieHorse => "minecraft:zombie_horse",
            Self::Bee => "minecraft:bee",
            Self::IronGolem => "minecraft:iron_golem",
            Self::SnowGolem => "minecraft:snow_golem",
            Self::Silverfish => "minecraft:silverfish",
            Self::Endermite => "minecraft:endermite",
            Self::Villager => "minecraft:villager",
            Self::ZombieVillager => "minecraft:zombie_villager",
            Self::Guardian => "minecraft:guardian",
            Self::ElderGuardian => "minecraft:elder_guardian",
            Self::SulfurCube => "minecraft:sulfur_cube",
            Self::Creaking => "minecraft:creaking",
            Self::Nautilus => "minecraft:nautilus",
            Self::ZombieNautilus => "minecraft:zombie_nautilus",
            Self::CopperGolem => "minecraft:copper_golem",
            Self::Warden => "minecraft:warden",

            Self::Sniffer => "minecraft:sniffer",
            Self::Breeze => "minecraft:breeze",
            Self::HappyGhast => "minecraft:happy_ghast",
            Self::Vindicator => "minecraft:vindicator",
            Self::Ravager => "minecraft:ravager",
            Self::Evoker => "minecraft:evoker",
            Self::Vex => "minecraft:vex",
            Self::Illusioner => "minecraft:illusioner",
            Self::Allay => "minecraft:allay",
            Self::WanderingTrader => "minecraft:wandering_trader",
            Self::TraderLlama => "minecraft:trader_llama",
            Self::ArmorStand => "minecraft:armor_stand",
            Self::Giant => "minecraft:giant",
            Self::Mannequin => "minecraft:mannequin",
            Self::Wither => "minecraft:wither",
            Self::EnderDragon => "minecraft:ender_dragon",
            Self::Hoglin => "minecraft:hoglin",
            Self::Zoglin => "minecraft:zoglin",
            Self::Blaze => "minecraft:blaze",
            Self::Ghast => "minecraft:ghast",
            Self::MagmaCube => "minecraft:magma_cube",
            Self::WitherSkeleton => "minecraft:wither_skeleton",
            Self::ZombifiedPiglin => "minecraft:zombified_piglin",
            Self::Piglin => "minecraft:piglin",
            Self::PiglinBrute => "minecraft:piglin_brute",
            Self::Strider => "minecraft:strider",
            Self::Shulker => "minecraft:shulker",
        }
    }

    pub const fn food_tag(self) -> Option<mc_bamboo_data::ItemTag> {
        use mc_bamboo_data::tags::item_tags;
        match self {
            Self::Cow => Some(item_tags::COW_FOOD),
            Self::Rabbit => Some(item_tags::RABBIT_FOOD),
            Self::Fox => Some(item_tags::FOX_FOOD),
            Self::Wolf => Some(item_tags::WOLF_FOOD),
            Self::Armadillo => Some(item_tags::ARMADILLO_FOOD),
            Self::Goat => Some(item_tags::GOAT_FOOD),
            Self::Frog | Self::Tadpole => Some(item_tags::FROG_FOOD),
            Self::Camel => Some(item_tags::CAMEL_FOOD),
            // `CamelHusk.isFood` 用 `#camel_husk_food`（兔脚）。
            // `CamelHusk.isFood` uses `#camel_husk_food` (rabbit feet).
            Self::CamelHusk => Some(item_tags::CAMEL_HUSK_FOOD),
            Self::Bee => Some(item_tags::BEE_FOOD),
            Self::Turtle => Some(item_tags::TURTLE_FOOD),
            Self::Axolotl => Some(item_tags::AXOLOTL_FOOD),
            Self::Nautilus | Self::ZombieNautilus => Some(item_tags::NAUTILUS_FOOD),
            Self::Sniffer => Some(item_tags::SNIFFER_FOOD),
            // `HappyGhast.isFood` 用 `#happy_ghast_food`（雪球），喂食加速幼年成长。
            // `HappyGhast.isFood` uses `#happy_ghast_food` (snowballs) to speed up growth.
            Self::HappyGhast => Some(item_tags::HAPPY_GHAST_FOOD),
            Self::Ocelot => Some(item_tags::OCELOT_FOOD),
            Self::Cat => Some(item_tags::CAT_FOOD),
            Self::Hoglin => Some(item_tags::HOGLIN_FOOD),
            Self::Strider => Some(item_tags::STRIDER_FOOD),
            _ => None,
        }
    }

    /// 这个实体类型在不在某个 `minecraft:entity_type` 标签里。
    ///
    /// Whether this entity type is in a `minecraft:entity_type` tag.
    pub fn in_entity_tag(self, name: &str) -> bool {
        mc_bamboo_data::in_tag("minecraft:entity_type", name, self.entity_type())
    }

    /// `Entity.dismountsUnderwater`：在 `#dismounts_underwater` 里的载具，乘客眼睛进水
    /// （不是气泡柱）时乘客自己下来。
    ///
    /// `Entity.dismountsUnderwater`: a vehicle in `#dismounts_underwater` loses a passenger
    /// whose eyes are under water (outside a bubble column).
    pub fn dismounts_underwater(self) -> bool {
        self.in_entity_tag("minecraft:dismounts_underwater")
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// 是不是官方 `Camel` 一支（普通骆驼和尸壳骆驼共用姿势、大脑、冲刺和存档）。
    ///
    /// Whether this is on vanilla's `Camel` branch (both kinds share the pose,
    /// brain, dash and save logic).
    pub const fn is_camel(self) -> bool {
        matches!(self, Self::Camel | Self::CamelHusk)
    }

    /// 是否属于羊驼系（`Llama` 或继承它的 `TraderLlama`）。
    ///
    /// Whether this is on vanilla's `Llama` branch (`Llama` or its subclass `TraderLlama`).
    pub const fn is_llama(self) -> bool {
        matches!(self, Self::Llama | Self::TraderLlama)
    }

    pub const fn is_equine(self) -> bool {
        matches!(
            self,
            Self::Horse
                | Self::Donkey
                | Self::Mule
                | Self::Llama
                | Self::TraderLlama
                | Self::Camel
                | Self::CamelHusk
                | Self::SkeletonHorse
                | Self::ZombieHorse
        )
    }

    /// 成年和幼年的（宽，高，眼高）。
    #[inline]
    pub fn dimensions(self, baby: bool) -> (f32, f32, f32) {
        // ALL 按查找顺序列举，和枚举值顺序不同。只缓存种类的基础尺寸，姿态和大小仍由实体处理。
        // ALL is in lookup order, not discriminant order. Pose and size overrides stay on the entity.
        static BASE: [[(f32, f32, f32); 2]; MobType::ALL.len()] = {
            let mut table = [[(0.0, 0.0, 0.0); 2]; MobType::ALL.len()];
            let mut i = 0;
            while i < MobType::ALL.len() {
                let kind = MobType::ALL[i];
                table[kind as usize] = [kind.base_dimensions(false), kind.base_dimensions(true)];
                i += 1;
            }
            table
        };
        BASE[self as usize][usize::from(baby)]
    }

    const fn base_dimensions(self, baby: bool) -> (f32, f32, f32) {
        match (self, baby) {
            // 三种骷髅的 `EntityType` 都是 `sized(0.6F, 1.99F).eyeHeight(1.74F)`。
            // All three skeletons are `sized(0.6F, 1.99F).eyeHeight(1.74F)`.
            (Self::Skeleton | Self::Stray | Self::Bogged | Self::Parched, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (
                    facts.width,
                    facts.height,
                    mc_bamboo_data::entity_types::SKELETON_EYE_HEIGHT,
                )
            }
            // `EntityTypes.WITHER_SKELETON`：`sized(0.7F, 2.4F).eyeHeight(2.1F)`。
            // `EntityTypes.WITHER_SKELETON`: `sized(0.7F, 2.4F).eyeHeight(2.1F)`.
            (Self::WitherSkeleton, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (facts.width, facts.height, facts.eye_height)
            }
            (Self::Creeper, _) => creeper::dimensions(),
            (Self::Enderman, _) => enderman::dimensions(),
            (Self::Spider, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (
                    facts.width,
                    facts.height,
                    mc_bamboo_data::entity_types::SPIDER_EYE_HEIGHT,
                )
            }
            (Self::CaveSpider, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (
                    facts.width,
                    facts.height,
                    mc_bamboo_data::entity_types::CAVE_SPIDER_EYE_HEIGHT,
                )
            }
            (Self::Rabbit, baby) => rabbit::dimensions(baby),
            (Self::Fox, baby) => fox::dimensions(baby),
            (Self::Wolf, baby) => wolf::dimensions(baby),
            // 大小 1 的尺寸；别的大小看 [`Mob::dimensions`]。
            // Size 1; other sizes go through [`Mob::dimensions`].
            (Self::Slime | Self::MagmaCube, _) => slime::dimensions(self, 1),
            (Self::SulfurCube, _) => sulfur_cube::dimensions(2),
            (Self::Creaking, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (
                    facts.width,
                    facts.height,
                    mc_bamboo_data::entity_types::CREAKING_EYE_HEIGHT,
                )
            }
            (
                Self::Horse
                | Self::Donkey
                | Self::Mule
                | Self::Llama
                | Self::TraderLlama
                | Self::SkeletonHorse
                | Self::ZombieHorse,
                _,
            ) => equine::dimensions(self, baby),
            (Self::Pig, baby) => pig::dimensions(baby),
            (Self::Armadillo, baby) => armadillo::dimensions(baby),
            (Self::Goat, baby) => goat::dimensions(baby),
            (Self::Frog, baby) => frog::dimensions(baby),
            (Self::Tadpole, _) => tadpole::dimensions(),
            // 大小 0 的尺寸；别的大小看 [`Mob::dimensions`]。
            // Size 0; other sizes go through [`Mob::dimensions`].
            (Self::Phantom, _) => phantom::dimensions(0),
            // `EntityTypes.BAT`：`sized(0.5F, 0.9F).eyeHeight(0.45F)`。
            // `EntityTypes.BAT`: `sized(0.5F, 0.9F).eyeHeight(0.45F)`.
            (Self::Bat, _) => {
                let facts = &mc_bamboo_data::entity_types::FACTS[self.entity_type() as usize];
                (facts.width, facts.height, 0.45)
            }
            // 坐姿尺寸在 `Mob::dimensions` 里按 `camel.pose` 覆盖。
            // Sitting dimensions are overridden by `Mob::dimensions` from `camel.pose`.
            (Self::Camel | Self::CamelHusk, baby) => camel::dimensions(baby, false),
            (Self::Bee, baby) => bee::dimensions(baby),
            (Self::IronGolem, _) => iron_golem::dimensions(),
            (Self::SnowGolem, _) => snow_golem::dimensions(),
            (Self::Sheep, baby) => sheep::dimensions(baby),
            (Self::Chicken, baby) => chicken::dimensions(baby),
            (Self::Mooshroom, baby) => mooshroom::dimensions(baby),
            (Self::PolarBear, baby) => polar_bear::dimensions(baby),
            (Self::Panda, baby) => panda::dimensions(baby),
            (Self::Ocelot, baby) => ocelot::dimensions(baby),
            (Self::Cat, baby) => cat::dimensions(baby),
            (Self::Parrot, _) => parrot::dimensions(),
            (Self::Squid | Self::GlowSquid, baby) => squid::dimensions(self, baby),
            (Self::Cod | Self::Salmon | Self::TropicalFish | Self::Pufferfish, _) => {
                fish::dimensions(self, 1, 0)
            }
            (Self::Turtle, baby) => turtle::dimensions(self, baby),
            (Self::Dolphin, baby) => dolphin::dimensions(baby),
            (Self::Axolotl, baby) => axolotl::dimensions(baby),
            (Self::Silverfish | Self::Endermite, _) => infested::dimensions(self),
            // 守卫者 / 远古守卫者：官方 `EntityTypes.GUARDIAN` / `ELDER_GUARDIAN` 的尺寸与眼高。
            // Guardian / elder guardian: official `EntityTypes` dimensions and eye heights.
            (Self::Guardian, _) => (0.85, 0.85, 0.425),
            (Self::ElderGuardian, _) => (1.9975, 1.9975, 0.99875),
            (Self::Nautilus | Self::ZombieNautilus, baby) => nautilus::dimensions(baby),
            (Self::CopperGolem, baby) => copper_golem::dimensions(baby),
            (Self::Sniffer, baby) => sniffer::dimensions(baby),
            // `EntityTypes.BREEZE`：`sized(0.6F, 1.77F).eyeHeight(1.3452F)`。
            (Self::Breeze, _) => (0.6, 1.77, 1.3452),
            // `EntityTypes.VINDICATOR` / `RAVAGER`：眼高用官方缺省的 height*0.85。
            (Self::Vindicator, _) => (0.6, 1.95, 1.95 * 0.85),
            (Self::Ravager, _) => (1.95, 2.2, 2.2 * 0.85),
            // `EntityTypes.EVOKER` / `ILLUSIONER`：`sized(0.6F, 1.95F)`，眼高取缺省的
            // `height * 0.85F`；`EntityTypes.VEX`：`sized(0.4F, 0.8F).eyeHeight(0.51875F)`。
            (Self::Evoker | Self::Illusioner, _) => (0.6, 1.95, 1.95 * 0.85),
            (Self::Vex, _) => (0.4, 0.8, 0.518_75),
            // `EntityTypes.ALLAY`：`sized(0.35, 0.6).eyeHeight(0.36)`。
            (Self::Allay, _) => (0.35, 0.6, 0.36),
            (Self::Cow, false) => (0.9, 1.4, 1.3),
            // `Cow.BABY_DIMENSIONS`：`scalable(0.45F, 0.7F).withEyeHeight(0.69F)`。
            (Self::Cow, true) => (0.45, 0.7, 0.69),
            // 成年僵尸村民沿用 `Zombie` 的尺寸，幼年用 `ZombieVillager.BABY_DIMENSIONS`。
            // Adult zombie villagers keep the `Zombie` dimensions; babies use
            // `ZombieVillager.BABY_DIMENSIONS`.
            (Self::Zombie | Self::Husk | Self::Drowned | Self::ZombieVillager, false) => {
                (0.6, 1.95, 1.74)
            }
            (Self::ZombieVillager, true) => (0.49, 0.98, 0.67),
            // `EntityTypes.ZOMBIFIED_PIGLIN`：`sized(0.6F, 1.95F).eyeHeight(1.79F)`；幼年用
            // `ZombifiedPiglin.BABY_DIMENSIONS`：`scalable(0.49F, 0.98F).withEyeHeight(0.78F)`。
            // `EntityTypes.ZOMBIFIED_PIGLIN` and `ZombifiedPiglin.BABY_DIMENSIONS`.
            (Self::ZombifiedPiglin, false) => (0.6, 1.95, 1.79),
            (Self::ZombifiedPiglin, true) => (0.49, 0.98, 0.78),
            // `Zombie.BABY_DIMENSIONS`：`scalable(0.49F, 0.98F).withEyeHeight(0.775F)`。
            (Self::Zombie | Self::Husk | Self::Drowned, true) => (0.49, 0.98, 0.775),
            // `EntityTypes.WITCH`：`sized(0.6F, 1.95F).eyeHeight(1.62F)`。
            //
            // `EntityTypes.WITCH`: `sized(0.6F, 1.95F).eyeHeight(1.62F)`.
            (Self::Witch, _) => (0.6, 1.95, 1.62),
            // `EntityTypes.PILLAGER`：`sized(0.6F, 1.95F)`，眼高取缺省的 `height * 0.85F`。
            //
            // `EntityTypes.PILLAGER`: `sized(0.6F, 1.95F)` with the default eye height
            // `height * 0.85F`.
            (Self::Pillager, _) => (0.6, 1.95, 1.95 * 0.85),
            // `Villager.getDefaultDimensions`：成年 `0.6 × 1.95` 眼高 1.62，幼年
            // `0.49 × 0.98` 眼高 0.63。
            //
            // `Villager.getDefaultDimensions`: 0.6 x 1.95 with eye height 1.62 as an
            // adult, 0.49 x 0.98 with eye height 0.63 as a baby.
            // 流浪商人沿用 `AbstractVillager` 的尺寸（成年 0.6 × 1.95 眼高 1.62）。
            // Wandering traders keep the `AbstractVillager` dimensions.
            (Self::Villager | Self::WanderingTrader, false) => (
                mc_bamboo_data::villager::VILLAGER_WIDTH,
                mc_bamboo_data::villager::VILLAGER_HEIGHT,
                mc_bamboo_data::villager::VILLAGER_EYE_HEIGHT,
            ),
            (Self::Villager | Self::WanderingTrader, true) => (
                mc_bamboo_data::villager::BABY_VILLAGER_WIDTH,
                mc_bamboo_data::villager::BABY_VILLAGER_HEIGHT,
                mc_bamboo_data::villager::BABY_VILLAGER_EYE_HEIGHT,
            ),
            (Self::HappyGhast, baby) => happy_ghast::dimensions(baby),
            // 盔甲架的普通 / 小型两种；标记尺寸在 [`Mob::dimensions`] 里按标志位覆盖。
            // The armour stand's normal / small sizes; the marker size is handled
            // by [`Mob::dimensions`] from the flag bit.
            (Self::Mannequin, _) => (0.6, 1.8, 1.62),
            (Self::Giant, _) => (3.6, 12.0, 10.44),
            (Self::ArmorStand, baby) => {
                if baby {
                    armor_stand::BABY_DIMENSIONS
                } else {
                    armor_stand::NORMAL_DIMENSIONS
                }
            }
            // `EntityTypes.WARDEN`：`sized(0.9F, 2.9F)`，未显式给眼高，取缺省 `height * 0.85F`。
            // `EntityTypes.WARDEN`: `sized(0.9F, 2.9F)` with the default eye height.
            (Self::Warden, _) => (0.9, 2.9, 2.9 * 0.85),
            // `EntityTypes.WITHER`：`sized(0.9F, 3.5F)`，未显式给眼高，取缺省 `height * 0.85F`。
            (Self::Wither, _) => (0.9, 3.5, 3.5 * 0.85),
            // `EntityTypes.ENDER_DRAGON`：`sized(16.0F, 8.0F)`，眼高缺省 height*0.85。
            // `EntityTypes.ENDER_DRAGON`: `sized(16.0F, 8.0F)`, default eye height.
            (Self::EnderDragon, _) => (16.0, 8.0, 8.0 * 0.85),
            (Self::Hoglin | Self::Zoglin, baby) => hoglin::dimensions(baby),
            // `EntityTypes.BLAZE`：`sized(0.6F, 1.8F)`，眼高取缺省的 `height * 0.85F`。
            // `EntityTypes.BLAZE`: `sized(0.6F, 1.8F)` with the default eye height.
            (Self::Blaze, _) => (0.6, 1.8, 1.8 * 0.85),
            // `EntityTypes.GHAST`：`sized(4.0F, 4.0F).eyeHeight(2.6F)`。
            // `EntityTypes.GHAST`: `sized(4.0F, 4.0F).eyeHeight(2.6F)`.
            (Self::Ghast, _) => (4.0, 4.0, 2.6),
            (Self::Piglin | Self::PiglinBrute, baby) => piglin::dimensions(baby),
            (Self::Strider, baby) => strider::dimensions(baby),
            // `EntityTypes.SHULKER`：`sized(1.0F, 1.0F).eyeHeight(0.5F)`；张开时由
            // `shulker::dimensions` 按贴面和张开量重算。
            // `EntityTypes.SHULKER`: `sized(1.0F, 1.0F).eyeHeight(0.5F)`; while peeking
            // `shulker::dimensions` rescales it from the face and the peek amount.
            (Self::Shulker, _) => (1.0, 1.0, 0.5),
        }
    }

    /// 是不是 `Monster` 一支（决定消失规则、经验和战利品规则）。
    /// 是不是 `Monster` 一支。尸壳骆驼虽是 `EntityType` 的 `MONSTER` 类别，Java 类却
    /// 继承 `Camel`（`Animal`），所以不在这张表里：消失规则由
    /// [`Self::is_enemy`] / [`Self::removes_when_far_away`] 单独按类别处理。
    ///
    /// Whether this is on the `Monster` branch. A camel husk has the `MONSTER`
    /// category but its Java class extends `Camel` (`Animal`), so it is absent
    /// here; despawning follows [`Self::is_enemy`] instead.
    pub const fn is_monster(self) -> bool {
        matches!(
            self,
            Self::Giant
                | Self::Zombie
                | Self::Husk
                | Self::Drowned
                | Self::ZombieVillager
                | Self::ZombifiedPiglin
                | Self::Witch
                | Self::Pillager
                | Self::Vindicator
                | Self::Ravager
                | Self::Evoker
                | Self::Vex
                | Self::Illusioner
                | Self::Creeper
                | Self::Spider
                | Self::CaveSpider
                | Self::Enderman
                | Self::Silverfish
                | Self::Endermite
                | Self::Guardian
                | Self::ElderGuardian
                | Self::ZombieNautilus
                | Self::Breeze
                | Self::Warden
                | Self::Wither
                | Self::Zoglin
                | Self::Blaze
                | Self::Piglin
                | Self::PiglinBrute
        ) || self.is_skeleton()
    }

    /// 兔子和狐狸的选择器按 Monster 类继承判断；通用 is_monster 分类包含僵尸鹦鹉螺、漏掉嘎枝。
    /// Rabbit and fox selectors test Monster ancestry. The shared gameplay classification
    /// includes the zombie nautilus and excludes the creaking.
    pub(super) const fn is_monster_class(self) -> bool {
        match self {
            Self::Creaking => true,
            Self::ZombieNautilus => false,
            _ => self.is_monster(),
        }
    }

    /// 是不是官方 `Raider` 一支（`PatrollingMonster` 的全部子类）：女巫和掠夺者。它们共用
    /// 巡逻、`noActionTime` 每刻加 2、巡逻中不按距离消失这几条规则。
    ///
    /// Whether this is a vanilla `Raider` (every `PatrollingMonster` subclass): witches and
    /// pillagers. They share patrols, the unconditional `noActionTime += 2`, and the
    /// no-distance-despawn rule while patrolling.
    pub const fn is_raider(self) -> bool {
        matches!(
            self,
            Self::Witch
                | Self::Pillager
                | Self::Vindicator
                | Self::Ravager
                | Self::Evoker
                | Self::Illusioner
        )
    }

    /// 是不是 `Zombie` 一支：僵尸、尸壳、溺尸共用近战、破门、增援和转化逻辑。
    ///
    /// Whether this is a `Zombie`: zombies, husks and drowned share the melee, door
    /// breaking, reinforcement and conversion logic.
    pub const fn is_zombie(self) -> bool {
        matches!(
            self,
            Self::Zombie
                | Self::Husk
                | Self::Drowned
                | Self::ZombieVillager
                | Self::ZombifiedPiglin
        )
    }

    /// 是不是 `AbstractSkeleton` 一支：骷髅、流浪者、沼骸共用弓 / 近战目标和装备逻辑。
    ///
    /// Whether this is an `AbstractSkeleton`: skeletons, strays and bogged share the
    /// bow / melee goals and the equipment logic.
    pub const fn is_skeleton(self) -> bool {
        matches!(
            self,
            Self::Skeleton | Self::Stray | Self::Bogged | Self::Parched | Self::WitherSkeleton
        )
    }

    /// 是不是 `AbstractCubeMob` 一支：史莱姆、岩浆怪、硫磺方块怪共用大小、跳跃、落地和分裂。
    ///
    /// Whether this is an `AbstractCubeMob`: slimes, magma cubes and sulfur cubes share the
    /// size, hopping, landing and splitting.
    pub const fn is_cube_mob(self) -> bool {
        matches!(self, Self::Slime | Self::MagmaCube | Self::SulfurCube)
    }

    /// 史莱姆和岩浆怪：用 [`slime`] 里的移动控制、目标和碰撞伤害（硫磺方块怪另有一套）。
    ///
    /// Slimes and magma cubes: the move control, goals and touch damage in [`slime`]
    /// (sulfur cubes have their own).
    pub const fn is_slime_like(self) -> bool {
        matches!(self, Self::Slime | Self::MagmaCube)
    }

    /// `LivingEntity.isInvertedHealAndHarm()`：`#inverted_healing_and_harm` 标签。
    ///
    /// `LivingEntity.isInvertedHealAndHarm()`: the `#inverted_healing_and_harm` tag.
    pub fn is_inverted_heal_and_harm(self) -> bool {
        self.in_entity_tag("minecraft:inverted_healing_and_harm")
    }

    /// `Entity.canFreeze()` 的类型部分：`Skeleton.canFreeze()` 覆写成恒假，其余看
    /// `#freeze_immune_entity_types`（流浪者、北极熊、雪傀儡、凋灵）标签。
    ///
    /// The type part of `Entity.canFreeze()`: `Skeleton.canFreeze()` is overridden to
    /// always be false; every other kind follows the `#freeze_immune_entity_types` tag
    /// (strays, polar bears, snow golems, withers).
    pub fn can_freeze(self) -> bool {
        !matches!(self, Self::Skeleton)
            && !self.in_entity_tag("minecraft:freeze_immune_entity_types")
    }

    /// 目标选择按官方 `TargetGoal` 的完整规则走（`mustSee` 的视线记忆、生物也能当目标、
    /// 按真实碰撞箱判近战距离）。
    ///
    /// Whether targeting follows the full vanilla `TargetGoal` rules (`mustSee` memory,
    /// mob targets, real hitboxes for melee reach).
    pub const fn full_target_rules(self) -> bool {
        matches!(
            self,
            Self::Creeper
                | Self::Spider
                | Self::CaveSpider
                | Self::Enderman
                | Self::Pillager
                | Self::Endermite
                | Self::Guardian
                | Self::ElderGuardian
                | Self::Creaking
                | Self::Blaze
                | Self::Ghast
                | Self::Shulker
        ) || self.is_skeleton()
    }

    /// `TargetGoal.mustSee` 的视线记忆：僵尸一系和完整规则的敌对生物都要按看不见的
    /// 刻数放弃目标；其余目标只看能不能打、在不在跟随距离内。
    ///
    /// Whether `TargetGoal.canContinueToUse` tracks how long the target has been unseen.
    /// Zombies join the hostile mobs that use the full `mustSee` memory.
    pub const fn uses_target_memory(self) -> bool {
        self.full_target_rules()
            || matches!(self, Self::Slime | Self::MagmaCube | Self::Vex)
            || self.is_zombie()
    }

    /// `Mob.getAmbientSound()` 返回 null 的种类：`makeSound(null)` 不出声，也不取音高的随机数。
    ///
    /// Kinds whose `Mob.getAmbientSound()` is null: `makeSound(null)` plays nothing and
    /// draws no pitch.
    pub const fn has_no_ambient_sound(self) -> bool {
        matches!(
            self,
            Self::Mannequin
                | Self::Giant
                | Self::Creeper
                | Self::Pufferfish
                | Self::Slime
                | Self::MagmaCube
                | Self::Tadpole
                | Self::Bee
                | Self::IronGolem
                | Self::CopperGolem
                | Self::SulfurCube
        )
    }

    /// 走路声用脚下方块的 `SoundType`（`Entity.playStepSound` 的缺省实现），不是生物自己的音效。
    ///
    /// Footsteps use the `SoundType` of the block below (the default `Entity.playStepSound`).
    pub const fn uses_block_step_sound(self) -> bool {
        matches!(
            self,
            Self::Mannequin
                | Self::Giant
                | Self::Creeper
                | Self::Enderman
                | Self::Witch
                | Self::Slime
                | Self::MagmaCube
                | Self::Phantom
                | Self::Pillager
                | Self::SulfurCube
                | Self::Ocelot
                | Self::Cat
                | Self::Blaze
                | Self::Ghast
        )
    }

    /// `Spider.onClimbable()` 读 `DATA_FLAGS_ID` 的第 0 位，攀爬物理因此改走实体标志。
    ///
    /// `Spider.onClimbable()` reads bit 0 of `DATA_FLAGS_ID`, so climbing physics
    /// reads the entity flag instead of the block below.
    pub const fn climbs_walls(self) -> bool {
        matches!(self, Self::Spider | Self::CaveSpider)
    }

    /// `EntityType.isAllowedInPeaceful()`：`Builder` 缺省真，只有显式调过
    /// `notInPeaceful()` 的类型为假。硫磺方块怪的 `EntityTypes.SULFUR_CUBE`
    /// 没调它，所以和平难度照样刷（字节码里那一支紧挨着 `clientTrackingRange(10)`）。
    ///
    /// `EntityType.isAllowedInPeaceful()`: true by builder default; only types that
    /// explicitly call `notInPeaceful()` are false. `SULFUR_CUBE` does not, so it
    /// spawns even on peaceful.
    pub const fn allowed_in_peaceful(self) -> bool {
        // `EntityTypes.SHULKER` 也没调 `notInPeaceful()`：和平难度不丢弃，靠目标里的
        // 难度判断停手。
        // `EntityTypes.SHULKER` does not call `notInPeaceful()` either: it stays on
        // peaceful and its goals check the difficulty instead.
        // `EntityTypes.ENDER_DRAGON` 同样没调（`/summon` 在和平难度照样成功）。
        // `EntityTypes.ENDER_DRAGON` does not either (`/summon` works on peaceful).
        matches!(self, Self::SulfurCube | Self::Shulker | Self::EnderDragon) || !self.is_enemy()
    }

    /// `MobCategory.MONSTER` 的类型：`Monster` 一支加史莱姆（它是 `AgeableMob`，只实现
    /// `Enemy`）。消失规则、和平难度、音源类别都按这个分。
    ///
    /// The `MobCategory.MONSTER` types: the `Monster` branch plus slimes (an `AgeableMob`
    /// that only implements `Enemy`). Despawning, peaceful removal and the sound category
    /// follow it.
    pub const fn is_enemy(self) -> bool {
        self.is_monster()
            || matches!(
                self,
                Self::Slime
                    | Self::MagmaCube
                    | Self::Phantom
                    | Self::SulfurCube
                    | Self::CamelHusk
                    | Self::Creaking
                    | Self::Hoglin
                    | Self::Ghast
                    | Self::Shulker
                    | Self::EnderDragon
            )
    }

    /// `getSoundSource()` 是不是 HOSTILE：`Monster` 一支和史莱姆、岩浆怪、幻翼是，其余缺省
    /// NEUTRAL。尸壳骆驼（`Camel` 的子类）和僵尸鹦鹉螺（`AbstractNautilus`）虽然算敌对，叫声
    /// 来源仍是 NEUTRAL；硫磺方块怪把 `AbstractCubeMob` 的 HOSTILE 覆写回 NEUTRAL。
    ///
    /// Whether `getSoundSource()` is HOSTILE: `Monster` subclasses plus slimes, magma cubes and
    /// phantoms; everything else keeps NEUTRAL. Camel husks (a `Camel`) and zombie nautili (an
    /// `AbstractNautilus`) count as enemies but still sound NEUTRAL, and sulfur cubes override
    /// `AbstractCubeMob`'s HOSTILE back to NEUTRAL.
    pub const fn sound_is_hostile(self) -> bool {
        self.is_enemy()
            && !matches!(
                self,
                Self::CamelHusk | Self::ZombieNautilus | Self::SulfurCube
            )
    }

    /// `EntityType.getCategory()` 的消失距离。牛是 `CREATURE`（32），
    /// 僵尸是 `MONSTER`（128 / 32）。
    pub fn despawn_distance(self) -> i32 {
        self.mob_category().facts().despawn_distance
    }

    /// `Mob.removeWhenFarAway`：牛为假，`Monster` 为真；鱿鱼不是 `Animal`，沿用缺省值真。
    ///
    /// `Mob.removeWhenFarAway`: false for cows, true for monsters; squid are not
    /// `Animal`s and keep the default of true.
    pub const fn removes_when_far_away(self) -> bool {
        // `AbstractGolem.removeWhenFarAway` 恒假。
        // `AbstractGolem.removeWhenFarAway` is always false.
        // `Warden.removeWhenFarAway()`、`WanderingTrader.removeWhenFarAway()` 和
        // `Allay.removeWhenFarAway()` 恒假。
        // `Warden.removeWhenFarAway()`, `WanderingTrader.removeWhenFarAway()` and
        // `Allay.removeWhenFarAway()` are always false.
        if matches!(
            self,
            Self::IronGolem
                | Self::SnowGolem
                | Self::Shulker
                | Self::Warden
                | Self::WanderingTrader
                | Self::Allay
        ) {
            return false;
        }
        // 鱿鱼、海豚（`AgeableWaterCreature`）、鱼（`WaterAnimal`）和蝙蝠不是 `Animal`，沿用
        // `Mob.removeWhenFarAway` 的缺省值真；美西螈由 `Mob::removes_when_far_away` 单判
        // （装过桶或起了名就不消失）；敌对生物按 `is_enemy` 判定。
        // Squid, dolphins (AgeableWaterCreature), fish (WaterAnimal) and bats keep the
        // `Mob.removeWhenFarAway` default of true; the axolotl is handled in
        // `Mob::removes_when_far_away` (never once bucketed or named); enemies follow
        // `is_enemy`.
        self.is_enemy()
            || squid::is_squid(self)
            || matches!(self, Self::Bat | Self::Dolphin | Self::Axolotl)
    }
    /// `LivingEntity.canBreatheUnderwater()`：`#can_breathe_under_water` 标签。标签收进
    /// 了 `#undead`，所以僵尸、骷髅一支都不溺水。
    ///
    /// `LivingEntity.canBreatheUnderwater()`: the `#can_breathe_under_water` tag. The
    /// tag includes `#undead`, so zombies, skeletons and their kin never drown.
    pub fn can_breathe_under_water(self) -> bool {
        self.in_entity_tag("minecraft:can_breathe_under_water")
    }

    /// 是不是官方 `WaterAnimal`（鱼）：有氧气处理、不吃水流、生成时不查液体，
    /// 但不是 `AgeableMob`，没有年龄。
    ///
    /// Whether this is a vanilla `WaterAnimal` (fish): air supply, no fluid pushing,
    /// no liquid check when spawning, and no age because it is not an `AgeableMob`.
    pub const fn is_water_animal(self) -> bool {
        fish::is_fish(self)
    }

    /// 是不是 `AgeableMob`（牛、猪、羊、鸡、鱿鱼）：写 `Age` 三个键、会随年龄长大。
    ///
    /// Whether this is an `AgeableMob` (cow, pig, sheep, chicken, squid): saves the three
    /// `Age` keys and grows up.
    pub const fn is_ageable(self) -> bool {
        !self.is_monster()
            && !fish::is_fish(self)
            && !matches!(
                self,
                Self::Bat
                    | Self::Allay
                    | Self::Phantom
                    | Self::IronGolem
                    | Self::SnowGolem
                    | Self::Ghast
                    | Self::Shulker
                    // `EnderDragon` 直接继承 `Mob`。 / `EnderDragon` extends `Mob` directly.
                    | Self::EnderDragon
            )
    }

    /// `AgeableMob.canBeABaby()`：青蛙覆盖成假。它的年龄照样能被设成负数（组里后来的
    /// 成员按概率 `setAge(-24000)`），但不算幼年、不长大，`Age` 三个键也不存。
    ///
    /// `AgeableMob.canBeABaby()`, overridden to false by frogs. Their age can still go
    /// negative (later group members roll `setAge(-24000)`), but they are not babies, never
    /// grow up and do not save the three `Age` keys.
    pub const fn can_be_a_baby(self) -> bool {
        // `CamelHusk.canBeABaby()` 恒假（也不能求爱、繁殖）。`Slime.canBeABaby()` 和
        // `MagmaCube.canBeABaby()` 也恒假：存档不写 `Age` 三个键。
        // `CamelHusk.canBeABaby()` is always false (no love or breeding either), and so are
        // `Slime.canBeABaby()` and `MagmaCube.canBeABaby()`: no `Age` keys in the save.
        // `ZombieNautilus.canBeABaby()` 也恒假：存档里年龄是负的也不算幼年。
        // `ZombieNautilus.canBeABaby()` is always false too: a negative saved age is no baby.
        !matches!(
            self,
            Self::Frog
                | Self::Parrot
                | Self::CamelHusk
                | Self::Slime
                | Self::MagmaCube
                | Self::ZombieNautilus
        )
    }

    /// 是不是官方 `AgeableWaterCreature` 一支（鱿鱼、发光鱿鱼、海豚）：不吃水流，
    /// 生成时不查液体。海豚把 `handleAirSupply` 覆写为空实现，氧气单独处理。
    ///
    /// Whether this is on vanilla's `AgeableWaterCreature` branch (squid, glow squid and
    /// dolphins): currents do not push it and spawning skips the liquid check. A dolphin
    /// overrides `handleAirSupply` to a no-op, so its air is handled separately.
    pub const fn is_ageable_water_creature(self) -> bool {
        squid::is_squid(self) || matches!(self, Self::Dolphin)
    }

    /// 这个种类是不是 `TamableAnimal`。
    ///
    /// Whether this kind is a `TamableAnimal`.
    pub const fn is_tamable(self) -> bool {
        tame::is_tamable(self)
    }

    /// `Entity.isPushedByFluid()`：`AgeableWaterCreature` 覆盖成假。
    ///
    /// `Entity.isPushedByFluid()`, overridden to false by `AgeableWaterCreature`.
    pub const fn is_pushed_by_fluid(self) -> bool {
        !(self.is_ageable_water_creature()
            || self.is_water_animal()
            || turtle::is_turtle(self)
            || matches!(self, Self::Frog)
            || nautilus::is_nautilus(self))
    }

    /// 是不是官方 `Animal`（有求爱和喂食）：非怪物里除掉 `AgeableWaterCreature` 一支。
    ///
    /// Whether this is a vanilla `Animal` (love and feeding): every non-monster except the
    /// `AgeableWaterCreature` branch.
    pub const fn is_animal(self) -> bool {
        !self.is_monster()
            && !self.is_ageable_water_creature()
            && !self.is_water_animal()
            && !matches!(
                self,
                Self::Bat
                | Self::Phantom
                | Self::Ghast
                | Self::IronGolem
                | Self::SnowGolem
                | Self::Shulker
                | Self::EnderDragon
                | Self::Villager
                | Self::Allay
                // `AbstractCubeMob` 一支是 `AgeableMob` 但不是 `Animal`：
                // 没有 `InLove` / `LoveCause` 存档键，也没有求爱目标。
                // The cube-mob branch is `AgeableMob` but not `Animal`.
                | Self::Slime
                | Self::MagmaCube
                | Self::SulfurCube
            )
    }

    /// `Entity.getSwimSound`：鱼、海龟、海豚、美西螈、溺尸各有自己的，`Monster` 和疣猪兽是
    /// `entity.hostile.swim`，其余是 `entity.generic.swim`。鹦鹉螺和骷髅马要看状态，在调用处另选。
    ///
    /// `Entity.getSwimSound`: fish, turtles, dolphins, axolotls and drowned have their own,
    /// `Monster`s and hoglins use `entity.hostile.swim`, the rest `entity.generic.swim`. Nautiluses
    /// and skeleton horses depend on their state and are picked at the call site.
    pub const fn swim_sound(self) -> &'static str {
        if self.is_water_animal() {
            fish::SWIM_SOUND
        } else if turtle::is_turtle(self) {
            "minecraft:entity.turtle.swim"
        } else if matches!(self, Self::Dolphin) {
            "minecraft:entity.dolphin.swim"
        } else if matches!(self, Self::Axolotl) {
            "minecraft:entity.axolotl.swim"
        } else if matches!(self, Self::Drowned) {
            "minecraft:entity.drowned.swim"
        } else if self.is_monster_class() || matches!(self, Self::Hoglin) {
            "minecraft:entity.hostile.swim"
        } else {
            "minecraft:entity.generic.swim"
        }
    }

    /// `Entity.getMovementEmission().emitsSounds()`：鱿鱼覆盖成 `EVENTS`，移动不出声。
    ///
    /// `Entity.getMovementEmission().emitsSounds()`: squid override it to `EVENTS` and
    /// move silently.
    pub const fn emits_movement_sounds(self) -> bool {
        !squid::is_squid(self)
            && !matches!(
                self,
                Self::Bat
                    | Self::Silverfish
                    | Self::Endermite
                    // `HappyGhast.playStepSound` 空实现，飞着走也不出移动声。
                    // `HappyGhast.playStepSound` is empty, so flying makes no step sound.
                    | Self::HappyGhast
                    // `Guardian.getMovementEmission()` = `EVENTS`。
                    // `Guardian.getMovementEmission()` = `EVENTS`.
                    | Self::Guardian
                    | Self::ElderGuardian
            )
    }

    /// 官方类继承自 `Mob`。盔甲架和假人直接继承 `LivingEntity`：没有 `finalizeSpawn`，
    /// 生成时也不叫。
    ///
    /// Whether the vanilla class extends `Mob`. Armour stands and mannequins extend
    /// `LivingEntity` directly: no `finalizeSpawn` and no ambient sound on spawn.
    pub const fn is_mob_class(self) -> bool {
        !matches!(self, Self::ArmorStand | Self::Mannequin)
    }

    /// 这一种生物的 `isPushable()`，照 26.3 的全部覆写：
    /// - `LivingEntity`：活着、不是旁观者（生物不会是）、不在爬梯子，所在区块跑实体 tick——后两条要
    ///   查方块，由 `living` 给出，热路径上不查的调用方传 `|| true`；
    /// - 蝙蝠、盔甲架恒假；鹦鹉恒真（死了、爬梯子照样被推）；
    /// - `AbstractHorse`（马、驴、骡、羊驼、骆驼、骷髅马、僵尸马）整个换成 `!isVehicle()`，
    ///   不看死活；
    /// - 嘎枝在父类之上再要 `canMove()`，监守者在父类之上再要不在钻出 / 钻入。
    ///
    /// 人偶没有覆写，和别的活体一样能推能被推。`vehicle` 是有没有乘客。
    ///
    /// `isPushable()` for this kind with every 26.3 override:
    /// - `LivingEntity`: alive, not a spectator (mobs never are), not on a climbable block and
    ///   standing in an entity-ticking chunk. The last two read blocks and come from `living`;
    ///   hot-path callers that skip them pass `|| true`;
    /// - bats and armour stands: always false; parrots: always true (pushed even dead or
    ///   climbing);
    /// - `AbstractHorse` (horses, donkeys, mules, llamas, camels, skeleton and zombie horses)
    ///   replaces it with `!isVehicle()`, alive or not;
    /// - the creaking also needs `canMove()`, and the warden needs to be neither digging nor
    ///   emerging, on top of the parent.
    ///
    /// Mannequins override nothing and push and get pushed like any living entity. `vehicle` says
    /// whether it carries passengers.
    pub fn pushable(
        self,
        alive: bool,
        vehicle: bool,
        can_move: bool,
        digging: bool,
        living: impl FnOnce() -> bool,
    ) -> bool {
        match self {
            Self::Parrot => true,
            Self::Bat | Self::ArmorStand => false,
            kind if kind.is_equine() => !vehicle,
            Self::Creaking => alive && living() && can_move,
            Self::Warden => !digging && alive && living(),
            _ => alive && living(),
        }
    }

    /// 把 `checkFallDamage` 覆写成空方法的已建模类型。
    ///
    /// Modelled types that override `checkFallDamage` with an empty body.
    pub const fn ignores_fall_damage_check(self) -> bool {
        matches!(
            self,
            Self::Parrot
                | Self::Bat
                | Self::Phantom
                | Self::Bee
                | Self::HappyGhast
                | Self::Allay
                | Self::Ghast
        )
    }

    /// `EntityTypeTags.FALL_DAMAGE_IMMUNE`：`LivingEntity.calculateFallDamage` 恒 0，
    /// 摔落不再掉血（但仍会累计、清零摔落距离，旋风人还会放 `BREEZE_LAND` 音）。
    ///
    /// `EntityTypeTags.FALL_DAMAGE_IMMUNE`: `LivingEntity.calculateFallDamage` always
    /// returns 0, so a fall deals no damage (the fall distance still accumulates and
    /// resets, and a breeze still plays its `BREEZE_LAND` sound).
    pub fn fall_damage_immune(self) -> bool {
        self.in_entity_tag("minecraft:fall_damage_immune")
    }

    /// `Entity.canControlVehicle()`：不在 `#non_controlling_rider` 里的生物作为载具首位
    /// 乘客时能接管载具导航并关闭载具自身的移动控制标志。
    ///
    /// `Entity.canControlVehicle()`: a mob outside `#non_controlling_rider` takes over
    /// the vehicle's navigation and suppresses its control flags when riding first.
    pub fn can_control_vehicle(self) -> bool {
        !self.in_entity_tag("minecraft:non_controlling_rider")
    }

    /// `SpawnPlacements` 里登记成 `IN_WATER` 的类型。
    ///
    /// Types registered as `IN_WATER` in `SpawnPlacements`.
    pub const fn spawns_in_water(self) -> bool {
        // `SpawnPlacements` 里 GUARDIAN / ELDER_GUARDIAN 都登记成 `IN_WATER`。
        // `SpawnPlacements` registers GUARDIAN / ELDER_GUARDIAN as `IN_WATER`.
        squid::is_squid(self)
            || fish::is_fish(self)
            || matches!(
                self,
                Self::Dolphin | Self::Axolotl | Self::Guardian | Self::ElderGuardian
            )
            || nautilus::is_nautilus(self)
    }

    /// `Mob.xpReward`：牛由 `Animal.getBaseExperienceReward` 抽，僵尸固定 5。
    pub const fn xp_reward(self) -> i32 {
        if matches!(self, Self::Endermite) {
            return mc_bamboo_data::entity_types::ENDERMITE_XP_REWARD;
        }
        // 守卫者构造函数里 `xpReward = 10`，覆盖 `Monster` 的 5。
        // The guardian constructor sets `xpReward = 10`, overriding the monster's 5.
        // `Blaze` 构造函数里也是 `xpReward = 10`。
        // The `Blaze` constructor sets `xpReward = 10` as well.
        if matches!(
            self,
            Self::Guardian | Self::ElderGuardian | Self::Evoker | Self::Breeze | Self::Blaze
        ) {
            return 10;
        }
        // `Vex` 构造函数里 `xpReward = 3`，覆盖 `Monster` 的 5。
        // The `Vex` constructor sets `xpReward = 3`, overriding the monster's 5.
        if matches!(self, Self::Vex) {
            return 3;
        }
        // 硫磺方块怪成年是 1 + rand(2)，幼年 0，见 `living::drop_loot`。
        // Adult sulfur cubes give 1 + rand(2); babies give none.
        if matches!(self, Self::SulfurCube) {
            return 1;
        }
        if matches!(self, Self::Creaking) {
            return 0;
        }
        // `Hoglin` 构造函数里 `xpReward = 5`（幼年由 `ageBoundaryReached` 改成 3）。
        // The `Hoglin` constructor sets `xpReward = 5` (3 for babies via
        // `ageBoundaryReached`).
        if matches!(self, Self::Hoglin) {
            return 5;
        }
        // `WitherBoss` 构造函数里 `xpReward = 50`。
        // The `WitherBoss` constructor sets `xpReward = 50`.
        if matches!(self, Self::Wither) {
            return 50;
        }
        // `PiglinBrute` 构造函数里 `xpReward = 20`。
        // The `PiglinBrute` constructor sets `xpReward = 20`.
        if matches!(self, Self::PiglinBrute) {
            return 20;
        }
        // `Phantom`、`Ghast` 和 `Shulker` 的构造函数里也是 `xpReward = 5`。
        // The `Phantom`, `Ghast` and `Shulker` constructors set `xpReward = 5` as well.
        if self.is_monster() || matches!(self, Self::Phantom | Self::Ghast | Self::Shulker) {
            5
        } else {
            0
        }
    }

    /// `LivingEntity.dropAllDeathLoot` 用的战利品表。
    pub const fn loot_table(self) -> &'static str {
        match self {
            Self::Cow => "minecraft:entities/cow",
            Self::Mooshroom => "minecraft:entities/mooshroom",
            Self::Rabbit => "minecraft:entities/rabbit",
            Self::Fox => "minecraft:entities/fox",
            Self::Wolf => "minecraft:entities/wolf",
            Self::Pig => "minecraft:entities/pig",
            Self::Sheep => "minecraft:entities/sheep",
            Self::Chicken => "minecraft:entities/chicken",
            Self::PolarBear => "minecraft:entities/polar_bear",
            Self::Panda => "minecraft:entities/panda",
            Self::Ocelot => "minecraft:entities/ocelot",
            Self::Cat => "minecraft:entities/cat",
            Self::Parrot => "minecraft:entities/parrot",
            Self::Zombie => "minecraft:entities/zombie",
            Self::Husk => "minecraft:entities/husk",
            Self::Skeleton => "minecraft:entities/skeleton",
            Self::Stray => "minecraft:entities/stray",
            Self::Bogged => "minecraft:entities/bogged",
            Self::Parched => "minecraft:entities/parched",
            Self::Slime => "minecraft:entities/slime",
            Self::Drowned => "minecraft:entities/drowned",
            Self::Witch => "minecraft:entities/witch",
            Self::Pillager => "minecraft:entities/pillager",
            Self::Creeper => "minecraft:entities/creeper",
            Self::Spider => "minecraft:entities/spider",
            Self::CaveSpider => "minecraft:entities/cave_spider",
            Self::Enderman => "minecraft:entities/enderman",
            Self::Squid => "minecraft:entities/squid",
            Self::GlowSquid => "minecraft:entities/glow_squid",
            Self::Cod => "minecraft:entities/cod",
            Self::Salmon => "minecraft:entities/salmon",
            Self::TropicalFish => "minecraft:entities/tropical_fish",
            Self::Pufferfish => "minecraft:entities/pufferfish",
            Self::Turtle => "minecraft:entities/turtle",
            Self::Dolphin => "minecraft:entities/dolphin",
            Self::Axolotl => "minecraft:entities/axolotl",
            Self::Horse => "minecraft:entities/horse",
            Self::Donkey => "minecraft:entities/donkey",
            Self::Mule => "minecraft:entities/mule",
            Self::Llama => "minecraft:entities/llama",
            Self::Armadillo => "minecraft:entities/armadillo",
            Self::Goat => "minecraft:entities/goat",
            Self::Frog => "minecraft:entities/frog",
            Self::Tadpole => "minecraft:entities/tadpole",
            Self::Bat => "minecraft:entities/bat",
            Self::Phantom => "minecraft:entities/phantom",
            Self::Camel => "minecraft:entities/camel",
            Self::CamelHusk => "minecraft:entities/camel_husk",
            Self::SkeletonHorse => "minecraft:entities/skeleton_horse",
            Self::ZombieHorse => "minecraft:entities/zombie_horse",
            Self::Bee => "minecraft:entities/bee",
            Self::IronGolem => "minecraft:entities/iron_golem",
            Self::SnowGolem => "minecraft:entities/snow_golem",
            Self::Silverfish => "minecraft:entities/silverfish",
            Self::Endermite => "minecraft:entities/endermite",
            Self::Villager => "minecraft:entities/villager",
            Self::ZombieVillager => "minecraft:entities/zombie_villager",
            Self::Guardian => "minecraft:entities/guardian",
            Self::ElderGuardian => "minecraft:entities/elder_guardian",
            Self::SulfurCube => "minecraft:entities/sulfur_cube",
            Self::Creaking => "minecraft:entities/creaking",
            Self::Nautilus => "minecraft:entities/nautilus",
            Self::ZombieNautilus => "minecraft:entities/zombie_nautilus",
            Self::CopperGolem => "minecraft:entities/copper_golem",
            Self::Warden => "minecraft:entities/warden",

            Self::Sniffer => "minecraft:entities/sniffer",
            Self::Breeze => "minecraft:entities/breeze",
            Self::HappyGhast => "minecraft:entities/happy_ghast",
            Self::Vindicator => "minecraft:entities/vindicator",
            Self::Ravager => "minecraft:entities/ravager",
            Self::Evoker => "minecraft:entities/evoker",
            Self::Vex => "minecraft:entities/vex",
            Self::Illusioner => "minecraft:entities/illusioner",
            Self::Allay => "minecraft:entities/allay",
            Self::WanderingTrader => "minecraft:entities/wandering_trader",
            Self::TraderLlama => "minecraft:entities/trader_llama",
            // 盔甲架破坏时掉固定物品，不走死亡战利品表。
            // A broken armour stand drops fixed items, not a death loot table.
            Self::ArmorStand => "minecraft:entities/armor_stand",
            Self::Giant => "minecraft:entities/giant",
            Self::Mannequin => "minecraft:entities/mannequin",
            Self::Wither => "minecraft:entities/wither",
            Self::EnderDragon => "minecraft:entities/ender_dragon",
            Self::Hoglin => "minecraft:entities/hoglin",
            Self::Zoglin => "minecraft:entities/zoglin",
            Self::Blaze => "minecraft:entities/blaze",
            Self::Ghast => "minecraft:entities/ghast",
            Self::MagmaCube => "minecraft:entities/magma_cube",
            Self::WitherSkeleton => "minecraft:entities/wither_skeleton",
            Self::ZombifiedPiglin => "minecraft:entities/zombified_piglin",
            Self::Piglin => "minecraft:entities/piglin",
            Self::PiglinBrute => "minecraft:entities/piglin_brute",
            Self::Strider => "minecraft:entities/strider",
            Self::Shulker => "minecraft:entities/shulker",
        }
    }

    /// `EntityTypeTags.BURN_IN_DAYLIGHT`：白天晒到太阳会着火。
    pub fn burns_in_daylight(self) -> bool {
        self.in_entity_tag("minecraft:burn_in_daylight")
    }

    /// `EntityTypeTags.DEFLECTS_PROJECTILES`：把射来的投射物弹回（现在只有旋风人）。
    pub fn deflects_projectiles(self) -> bool {
        self.in_entity_tag("minecraft:deflects_projectiles")
    }

    /// `Mob.getAmbientSoundInterval()`：牛覆写成 120，僵尸用缺省 80。
    pub const fn ambient_sound_interval(self) -> i32 {
        // `Guardian.getAmbientSoundInterval()` = 160。
        // `Guardian.getAmbientSoundInterval()` = 160.
        if matches!(self, Self::Guardian | Self::ElderGuardian) {
            160
        } else if matches!(self, Self::Allay) {
            80
        } else if matches!(self, Self::Hoglin | Self::Nautilus | Self::ZombieNautilus) {
            // 这些物种继承 Animal 的叫声间隔，包括敌对的僵尸鹦鹉螺。
            // These species inherit the Animal interval, including hostile zombie nautiluses.
            120
        } else if matches!(self, Self::Ocelot) {
            900
        } else if matches!(self, Self::Shulker) {
            // `AbstractGolem.getAmbientSoundInterval()` = 120（潜影贝虽算敌对，也吃这个）。
            // `AbstractGolem.getAmbientSoundInterval()` = 120, which the shulker inherits.
            120
        } else if self.is_equine() {
            400
        } else if self.is_enemy()
            || matches!(self, Self::Bat | Self::Villager | Self::WanderingTrader)
        {
            // `Mob.getAmbientSoundInterval()` 的缺省值；蝙蝠没有覆写。
            // The `Mob.getAmbientSoundInterval()` default, which bats keep.
            80
        } else if turtle::is_turtle(self) {
            200
        } else {
            120
        }
    }

    /// `Mob.getSoundVolume()`。牛 0.4，僵尸 1.0（`Monster` 用 `getSoundVolume` 缺省）。
    pub const fn sound_volume(self) -> f32 {
        // `Warden.getSoundVolume()` 覆写成 4.0。
        // `Warden.getSoundVolume()` overrides it to 4.0.
        if matches!(self, Self::Warden) {
            return 4.0;
        }
        // `Ghast.getSoundVolume()` 覆写成 5.0。
        // `Ghast.getSoundVolume()` overrides it to 5.0.
        if matches!(self, Self::Ghast) {
            return ghast::SOUND_VOLUME;
        }
        // `EnderDragon.getSoundVolume()` 也是 5.0。
        // `EnderDragon.getSoundVolume()` is 5.0 as well.
        if matches!(self, Self::EnderDragon) {
            return 5.0;
        }
        if self.is_equine() {
            0.8
        } else if matches!(self, Self::Bat) {
            // `Bat.getSoundVolume()`。
            0.1
        } else if matches!(
            self,
            Self::Cow
                | Self::Mooshroom
                | Self::Squid
                | Self::GlowSquid
                | Self::Wolf
                | Self::Bee
                | Self::Allay
        ) {
            0.4
        } else {
            1.0
        }
    }

    /// 四种音效按官方类分派，僵尸和尸壳各有自己的事件名。幼崽叫声不同的
    /// （猪、鸡、北极熊）返回 `None`，由 `living::ambient_sound` 按年龄分派。
    ///
    /// The four sounds are dispatched by class; zombies and husks have their own events.
    /// Kinds whose cubs sound different (pigs, chickens, polar bears) return `None` and let
    /// `living::ambient_sound` pick by age.
    pub const fn ambient_sound(self) -> Option<&'static str> {
        match self {
            // `Warden.getAmbientSound()` 按愤怒等级选，且在咆哮 / 钻地时返回 null，
            // 由 `warden::ambient_sound` 按状态分派；静态表里不写死。
            //
            // `Warden.getAmbientSound()` depends on the anger level and is null while
            // roaring or digging; `warden::ambient_sound` dispatches by state.
            Self::Warden => None,
            Self::Rabbit => Some("minecraft:entity.rabbit.ambient"),
            Self::Fox => Some("minecraft:entity.fox.ambient"),
            // 狼的叫声按叫声品种和幼年换，见 [`wolf::sound`]。
            // Wolf sounds depend on the sound variant and age; see [`wolf::sound`].
            Self::Wolf => Some("minecraft:entity.wolf.ambient"),
            Self::Cow
            | Self::Mooshroom
            | Self::Pig
            | Self::Chicken
            | Self::Slime
            | Self::Creeper
            | Self::PolarBear
            | Self::Panda => None,
            Self::Sheep => Some("minecraft:entity.sheep.ambient"),
            Self::Zombie => Some("minecraft:entity.zombie.ambient"),
            Self::Giant | Self::Mannequin => None,
            Self::Husk => Some("minecraft:entity.husk.ambient"),
            Self::Skeleton => Some("minecraft:entity.skeleton.ambient"),
            Self::Stray => Some("minecraft:entity.stray.ambient"),
            Self::Bogged => Some("minecraft:entity.bogged.ambient"),
            Self::Parched => Some("minecraft:entity.parched.ambient"),
            // 溺尸的叫声分水上、水下两种，由 [`drowned::sound`] 按 `isInWater` 选。
            //
            // Drowned pick a water or land variant in [`drowned::sound`] by `isInWater`.
            Self::Drowned => None,
            Self::Witch => Some("minecraft:entity.witch.ambient"),
            Self::Pillager => Some("minecraft:entity.pillager.ambient"),
            Self::Enderman => Some("minecraft:entity.enderman.ambient"),
            Self::Spider | Self::CaveSpider => Some("minecraft:entity.spider.ambient"),
            Self::Squid | Self::GlowSquid => Some(squid::ambient_sound(self)),
            Self::Cod | Self::Salmon | Self::TropicalFish => Some(fish::ambient_sound(self)),
            Self::Pufferfish => None,
            Self::Turtle => None,
            // 海豚和水陆两栖的美西螈叫声看环境，见 `living::ambient_voice`。
            // Dolphin and amphibious-axolotl ambience depend on the environment; see
            // `living::ambient_voice`.
            Self::Dolphin => Some("minecraft:entity.dolphin.ambient"),
            Self::Axolotl => Some("minecraft:entity.axolotl.idle_air"),
            Self::Horse => Some("minecraft:entity.horse.ambient"),
            Self::Donkey => Some("minecraft:entity.donkey.ambient"),
            Self::Mule => Some("minecraft:entity.mule.ambient"),
            Self::Llama => Some("minecraft:entity.llama.ambient"),
            Self::Armadillo => Some("minecraft:entity.armadillo.ambient"),
            Self::Goat => Some("minecraft:entity.goat.ambient"),
            Self::Frog => Some("minecraft:entity.frog.ambient"),
            Self::Tadpole => None,
            Self::Bat => Some("minecraft:entity.bat.ambient"),
            Self::Phantom => Some("minecraft:entity.phantom.ambient"),
            Self::Ocelot => Some("minecraft:entity.ocelot.ambient"),
            Self::Cat => Some("minecraft:entity.cat.stray_ambient"),
            // 鹦鹉的叫声有模仿分支，由 [`living::play_ambient_sound`] 拦截。
            // Parrot ambient sounds have an imitation branch handled in
            // [`living::play_ambient_sound`].
            Self::Parrot => Some("minecraft:entity.parrot.ambient"),
            Self::Camel => Some("minecraft:entity.camel.ambient"),
            Self::CamelHusk => Some("minecraft:entity.camel_husk.ambient"),
            Self::SkeletonHorse => Some("minecraft:entity.skeleton_horse.ambient"),
            Self::ZombieHorse => Some("minecraft:entity.zombie_horse.ambient"),
            // `Bee.getAmbientSound()` 返回 null：不出环境音也不抽音高的随机数。
            Self::Bee => None,
            Self::IronGolem => None,
            Self::SnowGolem => Some("minecraft:entity.snow_golem.ambient"),
            Self::Silverfish => Some("minecraft:entity.silverfish.ambient"),
            Self::Endermite => Some("minecraft:entity.endermite.ambient"),
            // 睡着和交易中的叫声属于期 3 / 期 5，骨架先出普通环境音。
            //
            // Sleeping and trading sounds arrive in phases 3 and 5; the skeleton
            // plays the plain ambient sound.
            Self::Villager => Some("minecraft:entity.villager.ambient"),
            Self::ZombieVillager => Some("minecraft:entity.zombie_villager.ambient"),
            // 守卫者的环境音分水中 / 岸上两套，由 `guardian::ambient_sound` 按 `isInWater` 选。
            // Guardian ambience has water / land variants picked by `guardian::ambient_sound`.
            Self::Guardian
            | Self::ElderGuardian
            | Self::SulfurCube
            | Self::Nautilus
            | Self::ZombieNautilus
            | Self::CopperGolem => None,
            // `Creaking.getAmbientSound`：激活时是 null，由 `living::ambient_voice` 拦掉。
            // `Creaking.getAmbientSound` is null while active; `living::ambient_voice` filters it.
            Self::Creaking => Some("minecraft:entity.creaking.ambient"),

            // `Sniffer.getAmbientSound`：挖掘 / 搜寻时不叫，见 `sniffer::ambient_voice`。
            // `Sniffer.getAmbientSound`: silent while digging or searching; see
            // `sniffer::ambient_voice`.
            Self::Sniffer => Some("minecraft:entity.sniffer.idle"),
            // `Breeze.playAmbientSound` 覆写走 `playLocalSound`（服务端空操作），不经过这张表。
            // `Breeze.playAmbientSound` is overridden to `playLocalSound` (a server-side
            // no-op), so it never reaches this table.
            Self::Breeze => None,
            // `HappyGhast.getAmbientSound`：幼年 / 成年两套，成年值在此，幼年由
            // `living::voice_of` 换成 `entity.ghastling.ambient`。
            // `HappyGhast.getAmbientSound`: baby/adult variants; adult here, baby is
            // swapped to `entity.ghastling.ambient` in `living::voice_of`.
            Self::HappyGhast => Some("minecraft:entity.happy_ghast.ambient"),
            Self::Vindicator => Some("minecraft:entity.vindicator.ambient"),
            // `Allay.getAmbientSound()` 按主手有没有物品分派，见 `allay::ambient_sound`。
            Self::Allay => None,
            Self::Ravager => Some("minecraft:entity.ravager.ambient"),
            Self::Evoker => Some("minecraft:entity.evoker.ambient"),
            Self::Vex => Some("minecraft:entity.vex.ambient"),
            Self::Illusioner => Some("minecraft:entity.illusioner.ambient"),
            // 交易中的叫声由 `living::ambient_voice` 按交易状态换成 `...trade`。
            // Trading ambience is switched by `living::ambient_voice` while trading.
            Self::WanderingTrader => Some("minecraft:entity.wandering_trader.ambient"),
            Self::TraderLlama => Some("minecraft:entity.llama.ambient"),
            Self::ArmorStand => None,
            Self::Wither => Some("minecraft:entity.wither.ambient"),
            Self::EnderDragon => Some("minecraft:entity.ender_dragon.ambient"),
            // 疣猪兽按当前活动、僵尸疣猪兽按有没有攻击目标换叫声，见 `hoglin::ambient_sound`。
            // Hoglins pick by activity and zoglins by attack target, see
            // `hoglin::ambient_sound`.
            Self::Hoglin => Some("minecraft:entity.hoglin.ambient"),
            Self::Zoglin => Some("minecraft:entity.zoglin.ambient"),
            Self::Blaze => Some("minecraft:entity.blaze.ambient"),
            Self::Ghast => Some("minecraft:entity.ghast.ambient"),
            // `AbstractCubeMob` 不覆写 `getAmbientSound`，`Mob` 的缺省是 null。
            // `AbstractCubeMob` keeps the null `Mob.getAmbientSound`.
            Self::MagmaCube => None,
            Self::WitherSkeleton => Some("minecraft:entity.wither_skeleton.ambient"),
            // `ZombifiedPiglin.getAmbientSound()`：生气时是 `angry`，由 `living::ambient_voice`
            // 按愤怒分派。
            // `ZombifiedPiglin.getAmbientSound()`: `angry` while angry, picked by
            // `living::ambient_voice`.
            Self::ZombifiedPiglin => Some("minecraft:entity.zombified_piglin.ambient"),
            // `Piglin.getAmbientSound()` 按当前活动选，见 `piglin::ambient_sound`。
            // `Piglin.getAmbientSound()` picks by the current activity, see `piglin::ambient_sound`.
            Self::Piglin => None,
            Self::PiglinBrute => Some("minecraft:entity.piglin_brute.ambient"),
            // `Strider.getAmbientSound`：惊慌或被诱惑时是 null，由 `living::ambient_voice` 拦掉。
            // `Strider.getAmbientSound` is null while panicking or tempted; `living::ambient_voice`
            // filters it.
            Self::Strider => Some("minecraft:entity.strider.ambient"),
            Self::Shulker => Some("minecraft:entity.shulker.ambient"),
        }
    }

    pub const fn hurt_sound(self) -> Option<&'static str> {
        match self {
            Self::Warden => Some("minecraft:entity.warden.hurt"),
            Self::Rabbit => Some("minecraft:entity.rabbit.hurt"),
            Self::Fox => Some("minecraft:entity.fox.hurt"),
            Self::Wolf => Some("minecraft:entity.wolf.hurt"),
            Self::Cow | Self::Mooshroom | Self::Pig | Self::Chicken | Self::Slime => None,
            Self::Sheep => Some("minecraft:entity.sheep.hurt"),
            Self::PolarBear => Some("minecraft:entity.polar_bear.hurt"),
            Self::Panda => Some("minecraft:entity.panda.hurt"),
            Self::Ocelot => Some("minecraft:entity.ocelot.hurt"),
            Self::Cat => None,
            Self::Parrot => Some("minecraft:entity.parrot.hurt"),
            Self::Zombie => Some("minecraft:entity.zombie.hurt"),
            Self::Giant => Some("minecraft:entity.hostile.hurt"),
            Self::Mannequin => Some("minecraft:entity.generic.hurt"),
            Self::Husk => Some("minecraft:entity.husk.hurt"),
            Self::Skeleton => Some("minecraft:entity.skeleton.hurt"),
            Self::Stray => Some("minecraft:entity.stray.hurt"),
            Self::Bogged => Some("minecraft:entity.bogged.hurt"),
            Self::Parched => Some("minecraft:entity.parched.hurt"),
            Self::Drowned => None,
            Self::Witch => Some("minecraft:entity.witch.hurt"),
            Self::Pillager => Some("minecraft:entity.pillager.hurt"),
            Self::Creeper => Some("minecraft:entity.creeper.hurt"),
            Self::Enderman => Some("minecraft:entity.enderman.hurt"),
            Self::Spider | Self::CaveSpider => Some("minecraft:entity.spider.hurt"),
            Self::Squid | Self::GlowSquid => Some(squid::hurt_sound(self)),
            Self::Cod | Self::Salmon | Self::TropicalFish | Self::Pufferfish => {
                Some(fish::hurt_sound(self))
            }
            Self::Turtle => Some("minecraft:entity.turtle.hurt"),
            Self::Dolphin => Some("minecraft:entity.dolphin.hurt"),
            Self::Axolotl => Some("minecraft:entity.axolotl.hurt"),
            Self::Horse => Some("minecraft:entity.horse.hurt"),
            Self::Donkey => Some("minecraft:entity.donkey.hurt"),
            Self::Mule => Some("minecraft:entity.mule.hurt"),
            Self::Llama => Some("minecraft:entity.llama.hurt"),
            Self::Armadillo => Some("minecraft:entity.armadillo.hurt"),
            Self::Goat => Some("minecraft:entity.goat.hurt"),
            Self::Frog => Some("minecraft:entity.frog.hurt"),
            Self::Tadpole => Some("minecraft:entity.tadpole.hurt"),
            Self::Bat => Some("minecraft:entity.bat.hurt"),
            Self::Phantom => Some("minecraft:entity.phantom.hurt"),
            Self::Camel => Some("minecraft:entity.camel.hurt"),
            Self::CamelHusk => Some("minecraft:entity.camel_husk.hurt"),
            Self::SkeletonHorse => Some("minecraft:entity.skeleton_horse.hurt"),
            Self::ZombieHorse => Some("minecraft:entity.zombie_horse.hurt"),
            Self::Bee => Some("minecraft:entity.bee.hurt"),
            Self::IronGolem => Some("minecraft:entity.iron_golem.hurt"),
            Self::SnowGolem => Some("minecraft:entity.snow_golem.hurt"),
            Self::Silverfish => Some("minecraft:entity.silverfish.hurt"),
            Self::Endermite => Some("minecraft:entity.endermite.hurt"),
            Self::Villager => Some("minecraft:entity.villager.hurt"),
            Self::ZombieVillager => Some("minecraft:entity.zombie_villager.hurt"),
            // 守卫者的受伤音分水中 / 岸上两套，由 `guardian::hurt_sound` 按 `isInWater` 选。
            // Guardian hurt sounds have water / land variants picked by `guardian::hurt_sound`.
            Self::Guardian
            | Self::ElderGuardian
            | Self::SulfurCube
            | Self::Nautilus
            | Self::ZombieNautilus
            | Self::CopperGolem => None,
            Self::Creaking => None,

            Self::Sniffer => Some("minecraft:entity.sniffer.hurt"),
            Self::Breeze => Some("minecraft:entity.breeze.hurt"),
            Self::HappyGhast => Some("minecraft:entity.happy_ghast.hurt"),
            Self::Vindicator => Some("minecraft:entity.vindicator.hurt"),
            Self::Allay => Some("minecraft:entity.allay.hurt"),
            Self::Ravager => Some("minecraft:entity.ravager.hurt"),
            Self::Evoker => Some("minecraft:entity.evoker.hurt"),
            Self::Vex => Some("minecraft:entity.vex.hurt"),
            Self::Illusioner => Some("minecraft:entity.illusioner.hurt"),
            Self::WanderingTrader => Some("minecraft:entity.wandering_trader.hurt"),
            Self::TraderLlama => Some("minecraft:entity.llama.hurt"),
            Self::ArmorStand => None,
            Self::Wither => Some("minecraft:entity.wither.hurt"),
            Self::EnderDragon => Some("minecraft:entity.ender_dragon.hurt"),
            Self::Hoglin => Some("minecraft:entity.hoglin.hurt"),
            Self::Zoglin => Some("minecraft:entity.zoglin.hurt"),
            Self::Blaze => Some("minecraft:entity.blaze.hurt"),
            Self::Ghast => Some("minecraft:entity.ghast.hurt"),
            // 岩浆怪按大小分两种，见 [`slime::hurt_sound`]。
            // Magma cubes pick by size; see [`slime::hurt_sound`].
            Self::MagmaCube => None,
            Self::WitherSkeleton => Some("minecraft:entity.wither_skeleton.hurt"),
            Self::ZombifiedPiglin => Some("minecraft:entity.zombified_piglin.hurt"),
            Self::Piglin => Some("minecraft:entity.piglin.hurt"),
            Self::PiglinBrute => Some("minecraft:entity.piglin_brute.hurt"),
            Self::Strider => Some("minecraft:entity.strider.hurt"),
            // 关着时是 `SHULKER_HURT_CLOSED`，由 `living::voice_of` 按开合选。
            // `SHULKER_HURT_CLOSED` while shut; `living::voice_of` picks by the lid.
            Self::Shulker => Some("minecraft:entity.shulker.hurt"),
        }
    }

    pub const fn death_sound(self) -> Option<&'static str> {
        match self {
            Self::Warden => Some("minecraft:entity.warden.death"),
            Self::Rabbit => Some("minecraft:entity.rabbit.death"),
            Self::Fox => Some("minecraft:entity.fox.death"),
            Self::Wolf => Some("minecraft:entity.wolf.death"),
            Self::Cow | Self::Mooshroom | Self::Pig | Self::Chicken | Self::Slime => None,
            Self::Sheep => Some("minecraft:entity.sheep.death"),
            Self::PolarBear => Some("minecraft:entity.polar_bear.death"),
            Self::Panda => Some("minecraft:entity.panda.death"),
            Self::Ocelot => Some("minecraft:entity.ocelot.death"),
            Self::Cat => None,
            Self::Parrot => Some("minecraft:entity.parrot.death"),
            Self::Zombie => Some("minecraft:entity.zombie.death"),
            Self::Giant => Some("minecraft:entity.hostile.death"),
            Self::Mannequin => Some("minecraft:entity.generic.death"),
            Self::Husk => Some("minecraft:entity.husk.death"),
            Self::Skeleton => Some("minecraft:entity.skeleton.death"),
            Self::Stray => Some("minecraft:entity.stray.death"),
            Self::Bogged => Some("minecraft:entity.bogged.death"),
            Self::Parched => Some("minecraft:entity.parched.death"),
            Self::Drowned => None,
            Self::Witch => Some("minecraft:entity.witch.death"),
            Self::Pillager => Some("minecraft:entity.pillager.death"),
            Self::Creeper => Some("minecraft:entity.creeper.death"),
            Self::Enderman => Some("minecraft:entity.enderman.death"),
            Self::Spider | Self::CaveSpider => Some("minecraft:entity.spider.death"),
            Self::Squid | Self::GlowSquid => Some(squid::death_sound(self)),
            Self::Cod | Self::Salmon | Self::TropicalFish | Self::Pufferfish => {
                Some(fish::death_sound(self))
            }
            Self::Turtle => Some("minecraft:entity.turtle.death"),
            Self::Dolphin => Some("minecraft:entity.dolphin.death"),
            Self::Axolotl => Some("minecraft:entity.axolotl.death"),
            Self::Horse => Some("minecraft:entity.horse.death"),
            Self::Donkey => Some("minecraft:entity.donkey.death"),
            Self::Mule => Some("minecraft:entity.mule.death"),
            Self::Llama => Some("minecraft:entity.llama.death"),
            Self::Armadillo => Some("minecraft:entity.armadillo.death"),
            Self::Goat => Some("minecraft:entity.goat.death"),
            Self::Frog => Some("minecraft:entity.frog.death"),
            Self::Tadpole => Some("minecraft:entity.tadpole.death"),
            Self::Bat => Some("minecraft:entity.bat.death"),
            Self::Phantom => Some("minecraft:entity.phantom.death"),
            Self::Camel => Some("minecraft:entity.camel.death"),
            Self::CamelHusk => Some("minecraft:entity.camel_husk.death"),
            Self::SkeletonHorse => Some("minecraft:entity.skeleton_horse.death"),
            Self::ZombieHorse => Some("minecraft:entity.zombie_horse.death"),
            Self::Bee => Some("minecraft:entity.bee.death"),
            Self::IronGolem => Some("minecraft:entity.iron_golem.death"),
            Self::SnowGolem => Some("minecraft:entity.snow_golem.death"),
            Self::Silverfish => Some("minecraft:entity.silverfish.death"),
            Self::Endermite => Some("minecraft:entity.endermite.death"),
            Self::Villager => Some("minecraft:entity.villager.death"),
            Self::ZombieVillager => Some("minecraft:entity.zombie_villager.death"),
            // 守卫者的死亡音分水中 / 岸上两套，由 `guardian::death_sound` 按 `isInWater` 选。
            // Guardian death sounds have water / land variants picked by `guardian::death_sound`.
            Self::Creaking => Some("minecraft:entity.creaking.death"),
            Self::Guardian
            | Self::ElderGuardian
            | Self::SulfurCube
            | Self::Nautilus
            | Self::ZombieNautilus
            | Self::CopperGolem => None,
            Self::Sniffer => Some("minecraft:entity.sniffer.death"),
            Self::Breeze => Some("minecraft:entity.breeze.death"),
            Self::HappyGhast => Some("minecraft:entity.happy_ghast.death"),
            Self::Vindicator => Some("minecraft:entity.vindicator.death"),
            Self::Allay => Some("minecraft:entity.allay.death"),
            Self::Ravager => Some("minecraft:entity.ravager.death"),
            Self::Evoker => Some("minecraft:entity.evoker.death"),
            Self::Vex => Some("minecraft:entity.vex.death"),
            Self::Illusioner => Some("minecraft:entity.illusioner.death"),
            Self::WanderingTrader => Some("minecraft:entity.wandering_trader.death"),
            Self::TraderLlama => Some("minecraft:entity.llama.death"),
            Self::ArmorStand => None,
            Self::Wither => Some("minecraft:entity.wither.death"),
            Self::EnderDragon => Some("minecraft:entity.ender_dragon.death"),
            Self::Hoglin => Some("minecraft:entity.hoglin.death"),
            Self::Zoglin => Some("minecraft:entity.zoglin.death"),
            Self::Blaze => Some("minecraft:entity.blaze.death"),
            Self::Ghast => Some("minecraft:entity.ghast.death"),
            Self::MagmaCube => None,
            Self::WitherSkeleton => Some("minecraft:entity.wither_skeleton.death"),
            Self::ZombifiedPiglin => Some("minecraft:entity.zombified_piglin.death"),
            Self::Piglin => Some("minecraft:entity.piglin.death"),
            Self::PiglinBrute => Some("minecraft:entity.piglin_brute.death"),
            Self::Strider => Some("minecraft:entity.strider.death"),
            Self::Shulker => Some("minecraft:entity.shulker.death"),
        }
    }

    pub const fn step_sound(self) -> Option<&'static str> {
        match self {
            Self::Warden => Some("minecraft:entity.warden.step"),
            Self::Rabbit | Self::Fox | Self::Wolf | Self::Slime => None,
            Self::Cow
            | Self::Mooshroom
            | Self::Pig
            | Self::Chicken
            | Self::Creeper
            | Self::Enderman => None,
            Self::Sheep => Some("minecraft:entity.sheep.step"),
            Self::PolarBear => Some("minecraft:entity.polar_bear.step"),
            Self::Panda => Some("minecraft:entity.panda.step"),
            Self::Zombie => Some("minecraft:entity.zombie.step"),
            Self::Giant | Self::Mannequin => None,
            Self::Husk => Some("minecraft:entity.husk.step"),
            Self::Skeleton => Some("minecraft:entity.skeleton.step"),
            Self::Stray => Some("minecraft:entity.stray.step"),
            Self::Bogged => Some("minecraft:entity.bogged.step"),
            Self::Parched => Some("minecraft:entity.parched.step"),
            Self::Drowned => Some("minecraft:entity.drowned.step"),
            // 女巫没覆写 `getStepSound`，走方块自己的脚步声（和史莱姆一样）。
            // 唤魔者、幻术师和恼鬼也没覆写，同样没有自己的脚步声。
            //
            // A witch does not override `getStepSound`; the block's own step sound plays.
            // Evokers, illusioners and vexes do not override it either.
            Self::Witch | Self::Pillager | Self::Evoker | Self::Vex | Self::Illusioner => None,
            Self::Spider | Self::CaveSpider => Some("minecraft:entity.spider.step"),
            // `MovementEmission.EVENTS`：没有脚步声。
            // `MovementEmission.EVENTS`: no step sound.
            Self::Squid | Self::GlowSquid => None,
            // `AbstractFish.playStepSound` 是空实现。
            // `AbstractFish.playStepSound` is empty.
            Self::Cod | Self::Salmon | Self::TropicalFish | Self::Pufferfish => None,
            Self::Turtle => Some("minecraft:entity.turtle.shamble"),
            // 海豚和美西螈游泳时不发脚步声（`playStepSound` 不走一般路径）。
            // Neither emits a ground step sound while swimming.
            Self::Dolphin | Self::Axolotl => None,
            Self::Horse => Some("minecraft:entity.horse.step"),
            Self::Donkey => Some("minecraft:entity.horse.step"),
            Self::Mule => Some("minecraft:entity.horse.step"),
            Self::Llama => Some("minecraft:entity.llama.step"),
            Self::Armadillo => Some("minecraft:entity.armadillo.step"),
            Self::Goat => Some("minecraft:entity.goat.step"),
            Self::Frog => Some("minecraft:entity.frog.step"),
            // `MovementEmission.EVENTS`：没有脚步声。
            // `MovementEmission.EVENTS`: no step sound.
            Self::Tadpole | Self::Bat | Self::Ocelot | Self::Cat => None,
            Self::Parrot => Some("minecraft:entity.parrot.step"),
            // 幻翼没覆写 `playStepSound`，用方块自己的脚步声。
            // Phantoms keep the default `playStepSound`: the block's own step sound.
            Self::Phantom => None,
            Self::Camel => Some("minecraft:entity.camel.step"),
            Self::CamelHusk => Some("minecraft:entity.camel_husk.step"),
            Self::SkeletonHorse => Some("minecraft:entity.skeleton_horse.step_water"),
            Self::ZombieHorse => Some("minecraft:entity.horse.step"),
            // `Bee.playStepSound` 是空实现。
            Self::Bee => None,
            Self::IronGolem => Some("minecraft:entity.iron_golem.step"),
            Self::SnowGolem => None,
            Self::Silverfish => Some("minecraft:entity.silverfish.step"),
            Self::Endermite => Some("minecraft:entity.endermite.step"),
            // 村民没覆写 `playStepSound`，走脚下方块自己的声音。
            //
            // Villagers do not override `playStepSound`; the block's sound plays.
            Self::Villager => None,
            Self::ZombieVillager => Some("minecraft:entity.zombie_villager.step"),
            // `Guardian.getMovementEmission()` = `EVENTS`：没有脚步声。
            // `Guardian.getMovementEmission()` = `EVENTS`: no step sound.
            Self::Creaking => Some("minecraft:entity.creaking.step"),
            Self::Guardian
            | Self::ElderGuardian
            | Self::SulfurCube
            | Self::Nautilus
            | Self::ZombieNautilus
            | Self::CopperGolem => None,
            Self::Sniffer => Some("minecraft:entity.sniffer.step"),
            Self::Breeze => None,
            // `HappyGhast.playStepSound` 空实现，没有脚步声。
            // `HappyGhast.playStepSound` is empty, so there is no step sound.
            Self::HappyGhast => None,
            // `AbstractIllager` / `Vindicator` 没有覆写脚步声；劫掠兽有自己的。
            Self::Vindicator => None,
            Self::Ravager => Some("minecraft:entity.ravager.step"),
            // `Allay.playStepSound()` 覆写成空方法。
            // `Allay.playStepSound()` is overridden to a no-op.
            Self::Allay => None,
            // 流浪商人和村民一样用脚下方块的脚步声。
            // Wandering traders, like villagers, use the block's step sound.
            Self::WanderingTrader => None,
            Self::TraderLlama => Some("minecraft:entity.llama.step"),
            Self::ArmorStand => None,
            // 凋灵飞行，没有专属脚步声，也不在 `uses_block_step_sound` 列表里。
            // The wither flies: no dedicated step sound and no block step sound.
            Self::Wither => None,
            // 末影龙也不走路。 / The ender dragon does not walk either.
            Self::EnderDragon => None,
            // `playStepSound`：音量 0.15、音高 1。
            // `playStepSound`: volume 0.15, pitch 1.
            Self::Hoglin => Some("minecraft:entity.hoglin.step"),
            Self::Zoglin => Some("minecraft:entity.zoglin.step"),
            // `Blaze` 没有覆写 `playStepSound`，走脚下方块的 `SoundType`。
            // `Blaze` keeps the default `playStepSound` with the block's `SoundType`.
            Self::Blaze => None,
            // `Ghast` 同样没有覆写 `playStepSound`。
            // `Ghast` keeps the default `playStepSound` as well.
            Self::Ghast => None,
            // `AbstractCubeMob` 不覆写 `playStepSound`，走脚下方块的声音。
            // `AbstractCubeMob` keeps the block step sound.
            Self::MagmaCube => None,
            Self::WitherSkeleton => Some("minecraft:entity.wither_skeleton.step"),
            // `ZombifiedPiglin` 不覆写 `getStepSound`，用 `Zombie` 的。
            // `ZombifiedPiglin` keeps `Zombie.getStepSound`.
            Self::ZombifiedPiglin => Some("minecraft:entity.zombie.step"),
            Self::Piglin => Some("minecraft:entity.piglin.step"),
            Self::PiglinBrute => Some("minecraft:entity.piglin_brute.step"),
            // `Strider.playStepSound` 按在不在岩浆里换声音，见 `strider::step_sound`。
            // `Strider.playStepSound` picks by `isInLava`; see `strider::step_sound`.
            Self::Strider => Some("minecraft:entity.strider.step"),
            // `Shulker.getMovementEmission()` 是 `NONE`，不出脚步声。
            // `Shulker.getMovementEmission()` is `NONE`: no step sounds.
            Self::Shulker => None,
        }
    }

    /// `SpawnEggItem` 的物品 ID；牛刷怪蛋已有，僵尸/尸壳的 ID 也在数据表里。
    pub const fn spawn_egg(self) -> i32 {
        use mc_bamboo_data::items;
        match self {
            Self::Warden => items::WARDEN_SPAWN_EGG,
            Self::Cow => items::COW_SPAWN_EGG,
            Self::Mooshroom => items::MOOSHROOM_SPAWN_EGG,
            Self::Rabbit => items::RABBIT_SPAWN_EGG,
            Self::Fox => items::FOX_SPAWN_EGG,
            Self::Wolf => items::WOLF_SPAWN_EGG,
            Self::Pig => items::PIG_SPAWN_EGG,
            Self::Sheep => items::SHEEP_SPAWN_EGG,
            Self::Chicken => items::CHICKEN_SPAWN_EGG,
            Self::PolarBear => items::POLAR_BEAR_SPAWN_EGG,
            Self::Panda => items::PANDA_SPAWN_EGG,
            Self::Ocelot => items::OCELOT_SPAWN_EGG,
            Self::Cat => items::CAT_SPAWN_EGG,
            Self::Parrot => items::PARROT_SPAWN_EGG,
            Self::Zombie => items::ZOMBIE_SPAWN_EGG,
            Self::Husk => items::HUSK_SPAWN_EGG,
            Self::Skeleton => items::SKELETON_SPAWN_EGG,
            Self::Stray => items::STRAY_SPAWN_EGG,
            Self::Bogged => items::BOGGED_SPAWN_EGG,
            Self::Parched => items::PARCHED_SPAWN_EGG,
            Self::Slime => items::SLIME_SPAWN_EGG,
            Self::Drowned => items::DROWNED_SPAWN_EGG,
            Self::Witch => items::WITCH_SPAWN_EGG,
            Self::Pillager => items::PILLAGER_SPAWN_EGG,
            Self::Creeper => items::CREEPER_SPAWN_EGG,
            Self::Spider => items::SPIDER_SPAWN_EGG,
            Self::CaveSpider => items::CAVE_SPIDER_SPAWN_EGG,
            Self::Enderman => items::ENDERMAN_SPAWN_EGG,
            Self::Squid => items::SQUID_SPAWN_EGG,
            Self::GlowSquid => items::GLOW_SQUID_SPAWN_EGG,
            Self::Cod => items::COD_SPAWN_EGG,
            Self::Salmon => items::SALMON_SPAWN_EGG,
            Self::TropicalFish => items::TROPICAL_FISH_SPAWN_EGG,
            Self::Pufferfish => items::PUFFERFISH_SPAWN_EGG,
            Self::Turtle => items::TURTLE_SPAWN_EGG,
            Self::Dolphin => items::DOLPHIN_SPAWN_EGG,
            Self::Axolotl => items::AXOLOTL_SPAWN_EGG,
            Self::Horse => items::HORSE_SPAWN_EGG,
            Self::Donkey => items::DONKEY_SPAWN_EGG,
            Self::Mule => items::MULE_SPAWN_EGG,
            Self::Llama => items::LLAMA_SPAWN_EGG,
            Self::Armadillo => items::ARMADILLO_SPAWN_EGG,
            Self::Goat => items::GOAT_SPAWN_EGG,
            Self::Frog => items::FROG_SPAWN_EGG,
            Self::Tadpole => items::TADPOLE_SPAWN_EGG,
            Self::Bat => items::BAT_SPAWN_EGG,
            Self::Phantom => items::PHANTOM_SPAWN_EGG,
            Self::Camel => items::CAMEL_SPAWN_EGG,
            Self::CamelHusk => items::CAMEL_HUSK_SPAWN_EGG,
            Self::SkeletonHorse => items::SKELETON_HORSE_SPAWN_EGG,
            Self::ZombieHorse => items::ZOMBIE_HORSE_SPAWN_EGG,
            Self::Bee => items::BEE_SPAWN_EGG,
            Self::IronGolem => items::IRON_GOLEM_SPAWN_EGG,
            Self::SnowGolem => items::SNOW_GOLEM_SPAWN_EGG,
            Self::Silverfish => items::SILVERFISH_SPAWN_EGG,
            Self::Endermite => items::ENDERMITE_SPAWN_EGG,
            Self::Villager => items::VILLAGER_SPAWN_EGG,
            Self::ZombieVillager => items::ZOMBIE_VILLAGER_SPAWN_EGG,
            Self::Guardian => items::GUARDIAN_SPAWN_EGG,
            Self::ElderGuardian => items::ELDER_GUARDIAN_SPAWN_EGG,
            Self::SulfurCube => items::SULFUR_CUBE_SPAWN_EGG,
            Self::Creaking => items::CREAKING_SPAWN_EGG,
            Self::Nautilus => items::NAUTILUS_SPAWN_EGG,
            Self::ZombieNautilus => items::ZOMBIE_NAUTILUS_SPAWN_EGG,
            Self::CopperGolem => items::COPPER_GOLEM_SPAWN_EGG,
            Self::Sniffer => items::SNIFFER_SPAWN_EGG,
            Self::Breeze => items::BREEZE_SPAWN_EGG,
            Self::HappyGhast => items::HAPPY_GHAST_SPAWN_EGG,
            Self::Vindicator => items::VINDICATOR_SPAWN_EGG,
            Self::Ravager => items::RAVAGER_SPAWN_EGG,
            Self::Evoker => items::EVOKER_SPAWN_EGG,
            Self::Vex => items::VEX_SPAWN_EGG,
            // 幻术师没有刷怪蛋（`EntityTypes.ILLUSIONER` 注册时 `noSummon` 之外也没有蛋）。
            // The illusioner has no spawn egg.
            Self::Illusioner => 0,
            Self::Allay => items::ALLAY_SPAWN_EGG,
            Self::WanderingTrader => items::WANDERING_TRADER_SPAWN_EGG,
            Self::TraderLlama => items::TRADER_LLAMA_SPAWN_EGG,
            // 盔甲架没有刷怪蛋，占位成空气。
            // The armour stand has no spawn egg; air stands in for it.
            Self::ArmorStand | Self::Giant | Self::Mannequin => items::AIR,
            Self::Wither => items::WITHER_SPAWN_EGG,
            Self::EnderDragon => items::ENDER_DRAGON_SPAWN_EGG,
            Self::Hoglin => items::HOGLIN_SPAWN_EGG,
            Self::Zoglin => items::ZOGLIN_SPAWN_EGG,
            Self::Blaze => items::BLAZE_SPAWN_EGG,
            Self::Ghast => items::GHAST_SPAWN_EGG,
            Self::MagmaCube => items::MAGMA_CUBE_SPAWN_EGG,
            Self::WitherSkeleton => items::WITHER_SKELETON_SPAWN_EGG,
            Self::ZombifiedPiglin => items::ZOMBIFIED_PIGLIN_SPAWN_EGG,
            Self::Piglin => items::PIGLIN_SPAWN_EGG,
            Self::PiglinBrute => items::PIGLIN_BRUTE_SPAWN_EGG,
            Self::Strider => items::STRIDER_SPAWN_EGG,
            Self::Shulker => items::SHULKER_SPAWN_EGG,
        }
    }

    /// `/summon` 成功反馈里的翻译键。
    pub const fn translation_key(self) -> &'static str {
        match self {
            Self::Warden => "entity.minecraft.warden",
            Self::Cow => "entity.minecraft.cow",
            Self::Mooshroom => "entity.minecraft.mooshroom",
            Self::Rabbit => "entity.minecraft.rabbit",
            Self::Fox => "entity.minecraft.fox",
            Self::Wolf => "entity.minecraft.wolf",
            Self::Pig => "entity.minecraft.pig",
            Self::Sheep => "entity.minecraft.sheep",
            Self::Chicken => "entity.minecraft.chicken",
            Self::PolarBear => "entity.minecraft.polar_bear",
            Self::Panda => "entity.minecraft.panda",
            Self::Ocelot => "entity.minecraft.ocelot",
            Self::Cat => "entity.minecraft.cat",
            Self::Parrot => "entity.minecraft.parrot",
            Self::Zombie => "entity.minecraft.zombie",
            Self::Husk => "entity.minecraft.husk",
            Self::Skeleton => "entity.minecraft.skeleton",
            Self::Stray => "entity.minecraft.stray",
            Self::Bogged => "entity.minecraft.bogged",
            Self::Parched => "entity.minecraft.parched",
            Self::Slime => "entity.minecraft.slime",
            Self::Drowned => "entity.minecraft.drowned",
            Self::Witch => "entity.minecraft.witch",
            Self::Pillager => "entity.minecraft.pillager",
            Self::Creeper => "entity.minecraft.creeper",
            Self::Spider => "entity.minecraft.spider",
            Self::CaveSpider => "entity.minecraft.cave_spider",
            Self::Enderman => "entity.minecraft.enderman",
            Self::Squid => "entity.minecraft.squid",
            Self::GlowSquid => "entity.minecraft.glow_squid",
            Self::Cod => "entity.minecraft.cod",
            Self::Salmon => "entity.minecraft.salmon",
            Self::TropicalFish => "entity.minecraft.tropical_fish",
            Self::Pufferfish => "entity.minecraft.pufferfish",
            Self::Turtle => "entity.minecraft.turtle",
            Self::Dolphin => "entity.minecraft.dolphin",
            Self::Axolotl => "entity.minecraft.axolotl",
            Self::Horse => "entity.minecraft.horse",
            Self::Donkey => "entity.minecraft.donkey",
            Self::Mule => "entity.minecraft.mule",
            Self::Llama => "entity.minecraft.llama",
            Self::Armadillo => "entity.minecraft.armadillo",
            Self::Goat => "entity.minecraft.goat",
            Self::Frog => "entity.minecraft.frog",
            Self::Tadpole => "entity.minecraft.tadpole",
            Self::Bat => "entity.minecraft.bat",
            Self::Phantom => "entity.minecraft.phantom",
            Self::Camel => "entity.minecraft.camel",
            Self::CamelHusk => "entity.minecraft.camel_husk",
            Self::SkeletonHorse => "entity.minecraft.skeleton_horse",
            Self::ZombieHorse => "entity.minecraft.zombie_horse",
            Self::Bee => "entity.minecraft.bee",
            Self::IronGolem => "entity.minecraft.iron_golem",
            Self::SnowGolem => "entity.minecraft.snow_golem",
            Self::Silverfish => "entity.minecraft.silverfish",
            Self::Endermite => "entity.minecraft.endermite",
            Self::Villager => "entity.minecraft.villager",
            Self::ZombieVillager => "entity.minecraft.zombie_villager",
            Self::Guardian => "entity.minecraft.guardian",
            Self::ElderGuardian => "entity.minecraft.elder_guardian",
            Self::SulfurCube => "entity.minecraft.sulfur_cube",
            Self::Creaking => "entity.minecraft.creaking",
            Self::Nautilus => "entity.minecraft.nautilus",
            Self::ZombieNautilus => "entity.minecraft.zombie_nautilus",
            Self::CopperGolem => "entity.minecraft.copper_golem",
            Self::Sniffer => "entity.minecraft.sniffer",
            Self::Breeze => "entity.minecraft.breeze",
            Self::HappyGhast => "entity.minecraft.happy_ghast",
            Self::Vindicator => "entity.minecraft.vindicator",
            Self::Ravager => "entity.minecraft.ravager",
            Self::Evoker => "entity.minecraft.evoker",
            Self::Vex => "entity.minecraft.vex",
            Self::Illusioner => "entity.minecraft.illusioner",
            Self::Allay => "entity.minecraft.allay",
            Self::WanderingTrader => "entity.minecraft.wandering_trader",
            Self::TraderLlama => "entity.minecraft.trader_llama",
            Self::ArmorStand => "entity.minecraft.armor_stand",
            Self::Giant => "entity.minecraft.giant",
            Self::Mannequin => "entity.minecraft.mannequin",
            Self::Wither => "entity.minecraft.wither",
            Self::EnderDragon => "entity.minecraft.ender_dragon",
            Self::Hoglin => "entity.minecraft.hoglin",
            Self::Zoglin => "entity.minecraft.zoglin",
            Self::Blaze => "entity.minecraft.blaze",
            Self::Ghast => "entity.minecraft.ghast",
            Self::MagmaCube => "entity.minecraft.magma_cube",
            Self::WitherSkeleton => "entity.minecraft.wither_skeleton",
            Self::ZombifiedPiglin => "entity.minecraft.zombified_piglin",
            Self::Piglin => "entity.minecraft.piglin",
            Self::PiglinBrute => "entity.minecraft.piglin_brute",
            Self::Strider => "entity.minecraft.strider",
            Self::Shulker => "entity.minecraft.shulker",
        }
    }

    /// 幼年是不是用 `Zombie.DATA_BABY_ID`（布尔元数据），而不是牛的 `age < 0`。
    pub const fn uses_baby_metadata(self) -> bool {
        // `Zoglin.DATA_BABY_ID` 也是 `Monster` 之后的第一项（index 16），存档键同为 `IsBaby`。
        // `Zoglin.DATA_BABY_ID` is likewise the first item after `Monster` (index 16),
        // saved as `IsBaby` too.
        self.is_zombie() || matches!(self, Self::Zoglin)
    }

    /// 按 `minecraft:entity_type` 注册表 ID 找种类，Bamboo 没建模的返回 `None`。
    ///
    /// Looks a kind up by `minecraft:entity_type` registry id; `None` for types
    /// Bamboo does not model.
    pub fn by_entity_type(entity_type: i32) -> Option<Self> {
        const TYPES: usize = mc_bamboo_data::registries::entity_type::NAMES.len();
        static BY_ID: [Option<MobType>; TYPES] = {
            let mut kinds = [None; TYPES];
            let mut i = 0;
            while i < MobType::ALL.len() {
                let kind = MobType::ALL[i];
                kinds[kind.entity_type() as usize] = Some(kind);
                i += 1;
            }
            kinds
        };
        BY_ID.get(entity_type as usize).copied().flatten()
    }

    /// `EntityType.getCategory()`。
    ///
    /// The vanilla `EntityType.getCategory()` of this kind.
    pub const fn mob_category(self) -> mc_bamboo_data::spawning::MobCategory {
        use mc_bamboo_data::spawning::MobCategory;
        match self {
            Self::Squid => MobCategory::WaterCreature,
            Self::Dolphin | Self::Nautilus => MobCategory::WaterCreature,
            Self::Axolotl => MobCategory::Axolotls,
            Self::GlowSquid => MobCategory::UndergroundWaterCreature,
            Self::Cod | Self::Salmon | Self::TropicalFish | Self::Pufferfish => {
                MobCategory::WaterAmbient
            }
            Self::Bat => MobCategory::Ambient,
            // `EntityTypes.VILLAGER` 是 `MobCategory.MISC`；26.3 的 `WANDERING_TRADER` 是
            // `MobCategory.CREATURE`（村民的 `SetEntityLookTarget(CREATURE)` 会看流浪商人）。
            //
            // `EntityTypes.VILLAGER` is `MobCategory.MISC`; in 26.3 `WANDERING_TRADER` is
            // `MobCategory.CREATURE` (villagers' `SetEntityLookTarget(CREATURE)` sees traders).
            Self::Mannequin | Self::Villager => MobCategory::Misc,
            Self::WanderingTrader => MobCategory::Creature,
            // `EntityTypes.IRON_GOLEM` / `SNOW_GOLEM` / `COPPER_GOLEM` 也是 `MobCategory.MISC`：
            // 村民的 `SetEntityLookTarget(CREATURE)` 不看它们，也不占动物的生成名额。
            //
            // `EntityTypes.IRON_GOLEM` / `SNOW_GOLEM` / `COPPER_GOLEM` are `MobCategory.MISC`
            // too: villagers' `SetEntityLookTarget(CREATURE)` ignores them and they do not
            // count toward the creature cap.
            Self::IronGolem | Self::SnowGolem | Self::CopperGolem => MobCategory::Misc,
            // `EntityTypes.ZOMBIE_HORSE` 是 `MobCategory.MONSTER`，虽然僵尸马不是 `Enemy`。
            //
            // `EntityTypes.ZOMBIE_HORSE` is `MobCategory.MONSTER` though it is no `Enemy`.
            Self::ZombieHorse => MobCategory::Monster,
            _ if self.is_enemy() => MobCategory::Monster,
            _ => MobCategory::Creature,
        }
    }

    /// `EntityType.canSpawnFarFromPlayer()`：`EntityType.Builder` 的缺省是
    /// `CREATURE | MISC`，牛为真、怪物和水生生物为假。
    ///
    /// `EntityType.canSpawnFarFromPlayer()`: the builder default is `CREATURE | MISC`,
    /// so cows may spawn far from players and monsters and aquatic mobs may not.
    pub const fn can_spawn_far_from_player(self) -> bool {
        use mc_bamboo_data::spawning::MobCategory;
        // 马科也是 `CREATURE`。
        // Equines are `CREATURE` as well.
        // 掠夺者在 `EntityType.Builder` 上显式调了 `canSpawnFarFromPlayer()`。
        // Pillagers call `canSpawnFarFromPlayer()` on their `EntityType.Builder`.
        matches!(
            self.mob_category(),
            MobCategory::Creature | MobCategory::Misc
        ) || matches!(self, Self::Pillager | Self::Shulker)
    }

    /// `EntityType.fireImmune()`：`EntityTypes` 里调了 `Builder.fireImmune()` 的已建模种类。
    /// 不着火（`baseTick` 当场 `clearFire`）、不吃岩浆伤害、对 `#is_fire` 伤害无敌。
    ///
    /// `EntityType.fireImmune()`: the modelled kinds whose `EntityTypes` builder calls
    /// `fireImmune()`. They never keep burning (`baseTick` clears the fire at once), take no
    /// lava damage and are invulnerable to `#is_fire` damage.
    pub const fn fire_immune(self) -> bool {
        // `EntityTypes.ZOGLIN`、`STRIDER` 和 `SHULKER` 的 `Builder` 也调了 `fireImmune()`。
        // `EntityTypes.ZOGLIN`, `STRIDER` and `SHULKER` builders call `fireImmune()` as well.
        matches!(
            self,
            Self::Warden
                | Self::Vex
                | Self::Wither
                | Self::EnderDragon
                | Self::MagmaCube
                | Self::WitherSkeleton
                | Self::ZombifiedPiglin
                | Self::Blaze
                | Self::Ghast
                | Self::Zoglin
                | Self::Strider
                | Self::Shulker
        )
    }

    /// `LivingEntity.isSensitiveToWater()`：末影人、烈焰人、炽足兽和雪傀儡覆写成真。
    ///
    /// `LivingEntity.isSensitiveToWater()`: true for endermen, blazes, striders and snow
    /// golems.
    pub fn is_sensitive_to_water(self) -> bool {
        use mc_bamboo_data::registries::entity_type as ids;
        matches!(
            self.entity_type(),
            ids::ENDERMAN | ids::BLAZE | ids::STRIDER | ids::SNOW_GOLEM
        )
    }

    /// `LivingEntity.getMaxAirSupply()`：海豚 4800、美西螈 6000，其余 300。
    ///
    /// `LivingEntity.getMaxAirSupply()`: 4800 for dolphins, 6000 for axolotls, 300 otherwise.
    pub const fn max_air_supply(self) -> i32 {
        match self {
            Self::Dolphin => 4800,
            Self::Axolotl => 6000,
            _ => 300,
        }
    }

    /// `LivingEntity.increaseAirSupply(current)`：海豚整支覆写成直接回满，
    /// 其余是 `min(current + 4, max)`。
    ///
    /// `LivingEntity.increaseAirSupply(current)`: dolphins override it to return the
    /// maximum outright; everyone else uses `min(current + 4, max)`.
    pub const fn increase_air_supply(self, current: i32) -> i32 {
        if matches!(self, Self::Dolphin) {
            self.max_air_supply()
        } else {
            let filled = current + 4;
            if filled < self.max_air_supply() {
                filled
            } else {
                self.max_air_supply()
            }
        }
    }

    /// `EntityType.Builder.immuneTo(tag)`：`isBlockDangerous` 对这个标签里的方块恒假。
    /// 流浪者是 `#stray_immune_to`（细雪），所以能在细雪里生成。
    ///
    /// `EntityType.Builder.immuneTo(tag)`: `isBlockDangerous` is false for blocks in the
    /// tag. Strays use `#stray_immune_to` (powder snow) and may spawn inside it.
    pub const fn immune_to(self) -> Option<mc_bamboo_data::BlockTag> {
        match self {
            Self::Stray => Some(mc_bamboo_data::tags::block_tags::STRAY_IMMUNE_TO),
            // `EntityTypes.WITHER_SKELETON` 的 `immuneTo(#wither_skeleton_immune_to)`（凋灵玫瑰）。
            // `EntityTypes.WITHER_SKELETON` calls `immuneTo(#wither_skeleton_immune_to)`.
            Self::WitherSkeleton => {
                Some(mc_bamboo_data::tags::block_tags::WITHER_SKELETON_IMMUNE_TO)
            }
            _ => None,
        }
    }

    /// `LivingEntity.getWaterSlowDown()`：缺省 0.8，北极熊覆写成 0.98。
    ///
    /// `LivingEntity.getWaterSlowDown()`: 0.8 by default, 0.98 for polar bears.
    pub const fn water_slow_down(self) -> f32 {
        if matches!(self, Self::PolarBear) {
            0.98
        } else if matches!(self, Self::SkeletonHorse) {
            // `SkeletonHorse.getWaterSlowDown()`。
            0.96
        } else {
            0.8
        }
    }
}

/// 一种流体的跟踪器，`EntityFluidInteraction.Tracker`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FluidTracker {
    /// 流体注册表 ID（静止和流动的水是两种）。
    pub fluid: i32,
    pub height: f64,
    pub eyes_inside: bool,
}

/// 伤害的种类，`minecraft:damage_type` 注册表里的一项。
///
/// A kind of damage: one entry of the `minecraft:damage_type` registry.
/// 官方 `DeathMessageType`，决定 `CombatTracker.getDeathMessage` 走哪条分支。
///
/// Vanilla `DeathMessageType`: which branch `CombatTracker.getDeathMessage` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathMessageType {
    Default,
    FallVariants,
    IntentionalGameDesign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DamageKind {
    #[default]
    Generic,
    GenericKill,
    InWall,
    Cramming,
    Drown,
    OnFire,
    InFire,
    Lava,
    HotFloor,
    Cactus,
    SweetBerryBush,
    Fall,
    /// 朝上的滴水石尖端造成的摔落伤害。 / Fall damage from an upward dripstone tip.
    Stalagmite,
    /// 鞘翅滑翔时撞墙产生的伤害。
    /// Wall impact damage while gliding.
    FlyIntoWall,
    Freeze,
    OutOfWorld,
    PlayerAttack,
    MobAttack,
    MobAttackNoAggro,
    Arrow,
    /// 三叉戟投掷物，`minecraft:trident`。
    ///
    /// A thrown trident, `minecraft:trident`.
    Trident,
    /// 羊驼口水，`minecraft:spit`。
    ///
    /// Llama spit, `minecraft:spit`.
    Spit,
    /// 蜜蜂蜇刺，`minecraft:sting`。
    Sting,
    Thrown,
    Starve,
    Thorns,
    Magic,
    /// 间接魔法（药水 / 唤魔者尖牙等），`minecraft:indirect_magic`。
    ///
    /// Indirect magic (potions, evoker fangs, etc.), `minecraft:indirect_magic`.
    IndirectMagic,
    Wither,
    Explosion,
    /// 海豚 / 美西螈 / 鱼离水干死，`minecraft:dry_out`。
    ///
    /// Dolphins, axolotls and fish drying out: `minecraft:dry_out`.
    DryOut,
    /// `minecraft:player_explosion`：有直接和间接来源实体的爆炸（苦力怕炸人就是这种）。
    ///
    /// `minecraft:player_explosion`: an explosion with a direct and a causing entity,
    /// which is what a creeper blast is.
    PlayerExplosion,
    /// `minecraft:ender_pearl`：珍珠落地时主人受的 5 点摔落类伤害。
    /// 26.3 的数据文件里是 `FALL_VARIANTS`、`is_fall`、`no_knockback`、
    /// `bypasses_armor`，`message_id` 是 `fall`，`exhaustion` 为 0。
    ///
    /// `minecraft:ender_pearl`: the 5-point fall-like damage an owner takes on
    /// pearl landing. In 26.3 it is `FALL_VARIANTS`, `is_fall`,
    /// `no_knockback` and `bypasses_armor`, with `message_id` `fall` and
    /// zero exhaustion.
    EnderPearl,
    /// 雷击，`minecraft:lightning_bolt`。
    ///
    /// A lightning strike, `minecraft:lightning_bolt`.
    LightningBolt,
    /// HOT 原型硫磺方块怪的接触伤害，`minecraft:sulfur_cube_hot`。
    /// 数据文件里是 burning、exhaustion 0.1、scaling
    /// `when_caused_by_living_non_player`、message_id `sulfurCubeHot`。
    ///
    /// Contact damage of the HOT sulfur-cube archetype.
    SulfurCubeHot,
    /// `minecraft:bad_respawn_point`：主世界用重生锚重生失败时的爆炸伤害。
    /// 数据文件里是 `INTENTIONAL_GAME_DESIGN`、exhaustion 0.1、scaling
    /// `always`、message_id `badRespawnPoint`。
    ///
    /// `minecraft:bad_respawn_point`: the blast from using a respawn anchor in
    /// the overworld. `INTENTIONAL_GAME_DESIGN`, exhaustion 0.1, `always`
    /// scaling, `message_id` `badRespawnPoint`.
    BadRespawnPoint,
    /// 风弹命中实体，`minecraft:wind_charge`。
    WindCharge,
    /// 有主人的火球命中实体，`minecraft:fireball`：exhaustion 0.1、message_id `fireball`、
    /// effects `burning`、scaling `when_caused_by_living_non_player`。
    ///
    /// An owned fireball hit, `minecraft:fireball`: exhaustion 0.1, message_id `fireball`,
    /// effects `burning`, scaling `when_caused_by_living_non_player`.
    Fireball,
    /// 没有主人的火球（发射器射出的），`minecraft:unattributed_fireball`：message_id
    /// `onFire`，其余同上。
    ///
    /// An unowned fireball (from a dispenser), `minecraft:unattributed_fireball`: message_id
    /// `onFire`, otherwise as above.
    UnattributedFireball,
    /// 凋灵之首命中实体，`minecraft:wither_skull`。数据文件里 exhaustion 0.1、
    /// message_id `witherSkull`、scaling `when_caused_by_living_non_player`。
    ///
    /// A wither skull hit, `minecraft:wither_skull`: exhaustion 0.1,
    /// message_id `witherSkull`, scaling `when_caused_by_living_non_player`.
    WitherSkull,
    /// 潜影弹命中实体，`minecraft:mob_projectile`（`DamageSources.mobProjectile`）。
    /// 数据文件里 exhaustion 0.1、message_id `mob`、scaling
    /// `when_caused_by_living_non_player`，在 `#is_projectile` 里。
    ///
    /// A shulker bullet hit, `minecraft:mob_projectile` (`DamageSources.mobProjectile`):
    /// exhaustion 0.1, message_id `mob`, scaling `when_caused_by_living_non_player`,
    /// tagged `#is_projectile`.
    MobProjectile,
    /// 监守者的音波，`minecraft:sonic_boom`：穿墙、绕过护甲。
    ///
    /// The warden's `minecraft:sonic_boom`: passes through walls and armor.
    SonicBoom,
    /// 重锤下砸，`minecraft:mace_smash`：`MaceItem.getItemDamageSource` 在下砸时
    /// 用这种伤害源。数据文件里 exhaustion 0.1、message_id `mace_smash`、
    /// scaling `when_caused_by_living_non_player`（玩家攻击不随难度缩放）。
    ///
    /// A mace smash, `minecraft:mace_smash`, chosen by
    /// `MaceItem.getItemDamageSource` during a smash. exhaustion 0.1,
    /// message_id `mace_smash`, scaling `when_caused_by_living_non_player`
    /// (a player attack does not scale with difficulty).
    Mace,
    /// 长矛刺击，`minecraft:spear`：带 `damage_type` 组件的长矛走
    /// `PiercingWeapon.attack` / `KineticWeapon.damageEntities`。数据文件里
    /// exhaustion 0.1、message_id `spear`、scaling
    /// `when_caused_by_living_non_player`，且在 `#no_knockback` 里（击退由
    /// `stabAttack` 的 `causeExtraKnockback` 显式给，不走受伤默认击退）。
    ///
    /// A spear stab, `minecraft:spear`, used by the spear's `damage_type`
    /// component through `PiercingWeapon.attack` / `KineticWeapon.damageEntities`.
    /// exhaustion 0.1, message_id `spear`, scaling
    /// `when_caused_by_living_non_player`, and in `#no_knockback` (knockback is
    /// the explicit `causeExtraKnockback` in `stabAttack`, not the default hurt knockback).
    Spear,
    /// 烟花火箭爆炸，`minecraft:fireworks`。数据文件里 exhaustion 0.1、
    /// message_id `fireworks`、scaling `when_caused_by_living_non_player`。
    ///
    /// A firework rocket blast, `minecraft:fireworks`. exhaustion 0.1,
    /// message_id `fireworks`, scaling `when_caused_by_living_non_player`.
    Fireworks,
    /// 下落的铁砧砸中，`minecraft:falling_anvil`（`DamageSources.anvil`）。数据文件里
    /// exhaustion 0.1、message_id `anvil`，在 `#damages_helmet` 和 `#bypasses_shield` 里。
    ///
    /// A falling anvil hit, `minecraft:falling_anvil` (`DamageSources.anvil`).
    /// exhaustion 0.1, message_id `anvil`, in `#damages_helmet` and `#bypasses_shield`.
    FallingAnvil,
    /// 别的下落方块砸中，`minecraft:falling_block`。exhaustion 0.1、message_id
    /// `fallingBlock`，在 `#damages_helmet` 里。
    ///
    /// Any other falling block, `minecraft:falling_block`. exhaustion 0.1,
    /// message_id `fallingBlock`, in `#damages_helmet`.
    FallingBlock,
    /// 下落的钟乳石（滴水石锥、硫磺尖刺）砸中，`minecraft:falling_stalactite`。
    /// exhaustion 0.1、message_id `fallingStalactite`，在 `#damages_helmet` 和
    /// `#bypasses_shield` 里。
    ///
    /// A falling stalactite (pointed dripstone, sulfur spike),
    /// `minecraft:falling_stalactite`. exhaustion 0.1, message_id
    /// `fallingStalactite`, in `#damages_helmet` and `#bypasses_shield`.
    FallingStalactite,
    /// 站在世界边界外，`minecraft:outside_border`（`DamageSources.outOfBorder`）。
    /// exhaustion 0、message_id `outsideBorder`，绕过护甲、没有击退。
    ///
    /// Standing outside the world border, `minecraft:outside_border`
    /// (`DamageSources.outOfBorder`). exhaustion 0, message_id `outsideBorder`,
    /// bypasses armour and has no knockback.
    OutsideBorder,
    /// 点燃的营火，`minecraft:campfire`（`CampfireBlock.entityInside`）。
    ///
    /// A lit campfire, `minecraft:campfire` (`CampfireBlock.entityInside`).
    Campfire,
    /// 龙息，`minecraft:dragon_breath`。26.3 的服务端没有调用方，只有 `/damage` 和数据包用得到。
    ///
    /// Dragon breath, `minecraft:dragon_breath`. Nothing in the 26.3 server deals it; only `/damage`
    /// and data packs refer to it.
    DragonBreath,
    /// 包新增的伤害类型，编号只在绑定的世界中有效。
    /// A pack-added damage type whose id belongs to the bound world.
    Pack(i32),
}

impl DamageKind {
    /// `damage_type` 注册表里的全部 51 种，按注册名排序（下标就是核心 ID）。
    ///
    /// All 51 kinds of the `damage_type` registry, sorted by registry name (the index is the core
    /// id).
    pub const ALL: [Self; 51] = [
        Self::Arrow,
        Self::BadRespawnPoint,
        Self::Cactus,
        Self::Campfire,
        Self::Cramming,
        Self::DragonBreath,
        Self::Drown,
        Self::DryOut,
        Self::EnderPearl,
        Self::Explosion,
        Self::Fall,
        Self::FallingAnvil,
        Self::FallingBlock,
        Self::FallingStalactite,
        Self::Fireball,
        Self::Fireworks,
        Self::FlyIntoWall,
        Self::Freeze,
        Self::Generic,
        Self::GenericKill,
        Self::HotFloor,
        Self::InFire,
        Self::InWall,
        Self::IndirectMagic,
        Self::Lava,
        Self::LightningBolt,
        Self::Mace,
        Self::Magic,
        Self::MobAttack,
        Self::MobAttackNoAggro,
        Self::MobProjectile,
        Self::OnFire,
        Self::OutOfWorld,
        Self::OutsideBorder,
        Self::PlayerAttack,
        Self::PlayerExplosion,
        Self::SonicBoom,
        Self::Spear,
        Self::Spit,
        Self::Stalagmite,
        Self::Starve,
        Self::Sting,
        Self::SulfurCubeHot,
        Self::SweetBerryBush,
        Self::Thorns,
        Self::Thrown,
        Self::Trident,
        Self::UnattributedFireball,
        Self::WindCharge,
        Self::Wither,
        Self::WitherSkull,
    ];

    /// 读取当前世界里的注册名，核心类型直接借用静态键。
    /// Read the bound registry name, borrowing static keys for core types.
    pub fn name(self) -> std::borrow::Cow<'static, str> {
        if let Self::Pack(id) = self {
            return mc_bamboo_data::keyed::key(mc_bamboo_data::keyed::DAMAGE_TYPE, id)
                .unwrap_or_default();
        }
        std::borrow::Cow::Borrowed(self.core_key())
    }

    /// 当前世界的网络和标签编号。 / Network and tag id in the current world.
    pub fn registry_id(self) -> Option<i32> {
        match self {
            Self::Pack(id) => Some(id),
            _ => mc_bamboo_data::damage_type_id(self.core_key()),
        }
    }

    /// 按当前世界的编号解析物品组件。 / Resolve an item component by world id.
    pub fn from_id(id: i32) -> Option<Self> {
        use mc_bamboo_data::keyed;
        if let Some(core) = keyed::to_core(keyed::DAMAGE_TYPE, id) {
            Self::ALL.get(core as usize).copied()
        } else {
            ((id as usize) < keyed::count(keyed::DAMAGE_TYPE)).then_some(Self::Pack(id))
        }
    }

    /// 按完整注册名或省略默认命名空间的路径查找。
    /// Resolve a full key or a path in the default namespace.
    pub fn from_key(key: &str) -> Option<Self> {
        if let Some(core) = Self::by_name(key.strip_prefix("minecraft:").unwrap_or(key)) {
            return Some(core);
        }
        let id = mc_bamboo_data::damage_type_id(key)?;
        Self::from_id(id)
    }

    fn with_definition<T>(
        self,
        read: impl FnOnce(&mc_bamboo_data::keyed::DamageType) -> T,
    ) -> Option<T> {
        use mc_bamboo_data::keyed;
        match self {
            Self::Pack(id) => keyed::with_damage_type_id(id, read),
            _ => keyed::with_damage_type(self.core_key(), read),
        }
    }

    const fn core_key(self) -> &'static str {
        match self {
            Self::Pack(_) => "",
            Self::Generic => "minecraft:generic",
            Self::GenericKill => "minecraft:generic_kill",
            Self::InWall => "minecraft:in_wall",
            Self::Cramming => "minecraft:cramming",
            Self::Drown => "minecraft:drown",
            Self::OnFire => "minecraft:on_fire",
            Self::InFire => "minecraft:in_fire",
            Self::Lava => "minecraft:lava",
            Self::HotFloor => "minecraft:hot_floor",
            Self::Cactus => "minecraft:cactus",
            Self::SweetBerryBush => "minecraft:sweet_berry_bush",
            Self::Fall => "minecraft:fall",
            Self::Stalagmite => "minecraft:stalagmite",
            Self::FlyIntoWall => "minecraft:fly_into_wall",
            Self::Freeze => "minecraft:freeze",
            Self::OutOfWorld => "minecraft:out_of_world",
            Self::PlayerAttack => "minecraft:player_attack",
            Self::MobAttack => "minecraft:mob_attack",
            Self::MobAttackNoAggro => "minecraft:mob_attack_no_aggro",
            Self::Arrow => "minecraft:arrow",
            Self::Trident => "minecraft:trident",
            Self::Spit => "minecraft:spit",
            Self::Sting => "minecraft:sting",
            Self::Thrown => "minecraft:thrown",
            Self::Starve => "minecraft:starve",
            Self::Thorns => "minecraft:thorns",
            Self::Magic => "minecraft:magic",
            Self::IndirectMagic => "minecraft:indirect_magic",
            Self::Wither => "minecraft:wither",
            Self::Fireball => "minecraft:fireball",
            Self::UnattributedFireball => "minecraft:unattributed_fireball",
            Self::WitherSkull => "minecraft:wither_skull",
            Self::MobProjectile => "minecraft:mob_projectile",
            Self::Explosion => "minecraft:explosion",
            Self::DryOut => "minecraft:dry_out",
            Self::PlayerExplosion => "minecraft:player_explosion",
            Self::EnderPearl => "minecraft:ender_pearl",
            Self::LightningBolt => "minecraft:lightning_bolt",
            Self::SulfurCubeHot => "minecraft:sulfur_cube_hot",
            Self::BadRespawnPoint => "minecraft:bad_respawn_point",
            Self::WindCharge => "minecraft:wind_charge",
            Self::SonicBoom => "minecraft:sonic_boom",
            Self::Mace => "minecraft:mace_smash",
            Self::Spear => "minecraft:spear",
            Self::Fireworks => "minecraft:fireworks",
            Self::FallingAnvil => "minecraft:falling_anvil",
            Self::FallingBlock => "minecraft:falling_block",
            Self::FallingStalactite => "minecraft:falling_stalactite",
            Self::OutsideBorder => "minecraft:outside_border",
            Self::Campfire => "minecraft:campfire",
            Self::DragonBreath => "minecraft:dragon_breath",
        }
    }

    /// 官方 `DamageType.deathMessageType()`：26.3 的数据文件里
    /// `minecraft:fall` / `minecraft:ender_pearl` 是 `FALL_VARIANTS`，
    /// `minecraft:bad_respawn_point` 是 `INTENTIONAL_GAME_DESIGN`。
    ///
    /// Vanilla `DamageType.deathMessageType()`: fall damage and ender pearl
    /// use `FALL_VARIANTS`; bad respawn point uses the linked variant.
    pub const fn death_message_type(self) -> DeathMessageType {
        match self {
            Self::Fall | Self::EnderPearl => DeathMessageType::FallVariants,
            Self::BadRespawnPoint => DeathMessageType::IntentionalGameDesign,
            _ => DeathMessageType::Default,
        }
    }

    /// 官方数据包里这种伤害的 `effects`（玩家受伤时的声音）。
    ///
    /// The `effects` of this damage in the official data pack (the sound of a hurt player).
    pub const fn core_effects(self) -> mc_bamboo_data::keyed::DamageEffects {
        use mc_bamboo_data::keyed::DamageEffects;
        match self {
            Self::Drown => DamageEffects::Drowning,
            Self::Freeze => DamageEffects::Freezing,
            Self::OnFire
            | Self::InFire
            | Self::Campfire
            | Self::Lava
            | Self::HotFloor
            | Self::Fireball
            | Self::UnattributedFireball
            | Self::SulfurCubeHot => DamageEffects::Burning,
            Self::SweetBerryBush => DamageEffects::Poking,
            Self::Thorns => DamageEffects::Thorns,
            _ => DamageEffects::Hurt,
        }
    }

    /// 写死在代码里的核心定义，和官方数据包的 `damage_type/*.json` 相同。
    ///
    /// The core definition written in code, equal to `damage_type/*.json` of the official pack.
    pub fn core_definition(self) -> mc_bamboo_data::keyed::DamageType {
        use mc_bamboo_data::keyed::{DamageScaling, DamageType, DeathMessage};
        DamageType {
            message_id: self.message_id().to_owned(),
            scaling: if self.scales_with_difficulty() {
                DamageScaling::Always
            } else {
                DamageScaling::WhenCausedByLivingNonPlayer
            },
            exhaustion: self.exhaustion(),
            effects: self.core_effects(),
            death_message: match self.death_message_type() {
                DeathMessageType::Default => DeathMessage::Default,
                DeathMessageType::FallVariants => DeathMessage::FallVariants,
                DeathMessageType::IntentionalGameDesign => DeathMessage::IntentionalGameDesign,
            },
        }
    }

    /// 当前世界里这种伤害的 `effects`：包改过伤害类型表时读包的定义。
    ///
    /// This damage's `effects` in the bound world: the pack definition when packs changed the
    /// damage type table.
    pub fn effects(self) -> mc_bamboo_data::keyed::DamageEffects {
        self.with_definition(|def| def.effects)
            .unwrap_or(self.core_effects())
    }

    /// 当前世界里的 `message_id`。
    ///
    /// The `message_id` in the bound world.
    pub fn world_message_id(self) -> std::borrow::Cow<'static, str> {
        self.with_definition(|def| def.message_id.clone())
            .map_or(std::borrow::Cow::Borrowed(self.message_id()), Into::into)
    }

    /// 当前世界里的 `death_message_type`。
    ///
    /// The `death_message_type` in the bound world.
    pub fn world_death_message_type(self) -> DeathMessageType {
        use mc_bamboo_data::keyed::DeathMessage;
        self.with_definition(|def| match def.death_message {
            DeathMessage::Default => DeathMessageType::Default,
            DeathMessage::FallVariants => DeathMessageType::FallVariants,
            DeathMessage::IntentionalGameDesign => DeathMessageType::IntentionalGameDesign,
        })
        .unwrap_or(self.death_message_type())
    }

    /// 当前世界里的 `exhaustion`。
    ///
    /// The `exhaustion` in the bound world.
    pub fn world_exhaustion(self) -> f32 {
        self.with_definition(|def| def.exhaustion)
            .unwrap_or(self.exhaustion())
    }

    /// 当前世界里的 `scaling`；没改时按写死的核心定义。
    ///
    /// The `scaling` in the bound world; the core definition written in code when unchanged.
    pub fn world_scaling(self) -> Option<mc_bamboo_data::keyed::DamageScaling> {
        self.with_definition(|def| def.scaling)
    }

    /// `DamageTypeTags.IS_FALL`：摔落伤害（`minecraft:fall` 和 `minecraft:ender_pearl`）。
    pub fn is_fall(self) -> bool {
        self.in_tag("minecraft:is_fall")
    }

    /// 官方 `DamageType.msgId()`，数据文件里的 `message_id`：死亡消息
    /// `death.attack.<msgId>` 的后缀，和注册名不是一回事。
    ///
    /// Official `DamageType.msgId()` from the data file: the suffix of
    /// `death.attack.<msgId>`, which is not the registry name.
    pub const fn message_id(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::GenericKill => "genericKill",
            Self::InWall => "inWall",
            Self::Cramming => "cramming",
            Self::Drown => "drown",
            Self::OnFire => "onFire",
            Self::InFire => "inFire",
            Self::Lava => "lava",
            Self::HotFloor => "hotFloor",
            Self::Cactus => "cactus",
            Self::SweetBerryBush => "sweetBerryBush",
            Self::Fall => "fall",
            Self::Stalagmite => "stalagmite",
            Self::FlyIntoWall => "flyIntoWall",
            Self::Freeze => "freeze",
            Self::OutOfWorld => "outOfWorld",
            Self::PlayerAttack => "player",
            Self::MobAttack | Self::MobAttackNoAggro | Self::Spit => "mob",
            Self::Sting => "sting",
            Self::Arrow => "arrow",
            Self::Trident => "trident",
            Self::Thrown => "thrown",
            Self::Starve => "starve",
            Self::Thorns => "thorns",
            Self::Magic => "magic",
            Self::IndirectMagic => "indirectMagic",
            Self::Wither => "wither",
            Self::Fireball => "fireball",
            Self::UnattributedFireball => "onFire",
            Self::WitherSkull => "witherSkull",
            Self::MobProjectile => "mob",
            Self::Explosion => "explosion",
            Self::DryOut => "dryout",
            Self::PlayerExplosion => "explosion.player",
            Self::EnderPearl => "fall",
            Self::LightningBolt => "lightningBolt",
            Self::SulfurCubeHot => "sulfurCubeHot",
            Self::BadRespawnPoint => "badRespawnPoint",
            Self::WindCharge => "mob",
            Self::SonicBoom => "sonic_boom",
            Self::Mace => "mace_smash",
            Self::Spear => "spear",
            Self::Fireworks => "fireworks",
            Self::FallingAnvil => "anvil",
            Self::FallingBlock => "fallingBlock",
            Self::FallingStalactite => "fallingStalactite",
            Self::OutsideBorder => "outsideBorder",
            Self::Campfire => "inFire",
            Self::DragonBreath => "dragonBreath",
            Self::Pack(_) => "generic",
        }
    }

    /// 按官方短名找一种伤害。未知名字返回 `None`，调用方按解析失败处理。
    ///
    /// Finds a kind by its short official name. Unknown names return `None`.
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.core_key().strip_prefix("minecraft:") == Some(name))
    }

    /// `#no_knockback`。
    pub fn no_knockback(self) -> bool {
        self.in_tag("minecraft:no_knockback")
    }

    /// `#bypasses_armor`。
    pub fn bypasses_armor(self) -> bool {
        self.in_tag("minecraft:bypasses_armor")
    }

    /// `#damages_helmet`：`LivingEntity.hurtServer` 在头上有东西时 `hurtHelmet` 并把伤害乘 0.75。
    ///
    /// `#damages_helmet`: with anything on the head, `LivingEntity.hurtServer` calls
    /// `hurtHelmet` and scales the damage by 0.75.
    pub fn damages_helmet(self) -> bool {
        self.in_tag("minecraft:damages_helmet")
    }

    /// `#bypasses_effects`：抗性效果和保护附魔都不生效。
    pub fn bypasses_effects(self) -> bool {
        self.in_tag("minecraft:bypasses_effects")
    }

    /// `#bypasses_enchantments`：保护附魔不生效。
    pub fn bypasses_enchantments(self) -> bool {
        self.in_tag("minecraft:bypasses_enchantments")
    }

    /// `#is_fire`。
    pub fn is_fire(self) -> bool {
        self.in_tag("minecraft:is_fire")
    }

    /// `#no_impact`。
    pub fn no_impact(self) -> bool {
        self.in_tag("minecraft:no_impact")
    }

    /// `#bypasses_resistance`。
    pub fn bypasses_resistance(self) -> bool {
        self.in_tag("minecraft:bypasses_resistance")
    }

    /// `#bypasses_invulnerability`。
    pub fn bypasses_invulnerability(self) -> bool {
        self.in_tag("minecraft:bypasses_invulnerability")
    }

    /// `#is_explosion`。
    pub fn is_explosion(self) -> bool {
        self.in_tag("minecraft:is_explosion")
    }

    /// `#is_projectile`。
    pub fn is_projectile(self) -> bool {
        self.in_tag("minecraft:is_projectile")
    }

    /// `#witch_resistant_to`：女巫对这个标签里的伤害只吃 15%。
    ///
    /// `#witch_resistant_to`: witches take only 15% of damage in this tag.
    pub fn witch_resistant_to(self) -> bool {
        self.in_tag("minecraft:witch_resistant_to")
    }

    /// `#bypasses_cooldown`：26.3 的数据包里这个标签是空的。
    pub fn bypasses_cooldown(self) -> bool {
        self.in_tag("minecraft:bypasses_cooldown")
    }

    /// 按名字查 `minecraft:damage_type` 标签，受伤路径上的共有入口。
    ///
    /// The shared hot-path entry that reads a `minecraft:damage_type` tag by name.
    pub fn in_tag(self, tag: &str) -> bool {
        let Some(id) = self.registry_id() else {
            return false;
        };
        mc_bamboo_data::in_tag("minecraft:damage_type", tag, id)
    }

    /// `DamageSource.scalesWithDifficulty()`：只有 `always` 缩放，以及
    /// `when_caused_by_living_non_player` 且造成者是非玩家生物时缩放。
    /// 玩家的 `causing_entity` 类型由 [`DamageSource::scale_when_non_player`] 给出。
    ///
    /// `DamageSource.scalesWithDifficulty()`: only `always`, or
    /// `when_caused_by_living_non_player` with a non-player living cause.
    pub const fn scales_with_difficulty(self) -> bool {
        matches!(
            self,
            Self::Explosion | Self::PlayerExplosion | Self::BadRespawnPoint | Self::SonicBoom
        )
    }

    /// `DamageType.exhaustion`：受伤后累加的饥饿消耗。
    pub const fn exhaustion(self) -> f32 {
        const TENTH: f32 = 0.1;
        match self {
            Self::PlayerAttack
            | Self::MobAttack
            | Self::MobAttackNoAggro
            | Self::Arrow
            | Self::Trident
            | Self::Spit
            | Self::Sting
            | Self::Thrown
            | Self::Thorns
            | Self::Fireball
            | Self::UnattributedFireball
            | Self::WindCharge
            | Self::Explosion
            | Self::PlayerExplosion
            | Self::Cactus
            | Self::InFire
            | Self::Campfire
            | Self::Lava
            | Self::HotFloor
            | Self::SweetBerryBush
            | Self::DryOut
            | Self::LightningBolt
            | Self::SulfurCubeHot
            | Self::BadRespawnPoint
            | Self::WitherSkull
            | Self::MobProjectile
            | Self::Mace
            | Self::Spear
            | Self::Fireworks
            | Self::FallingAnvil
            | Self::FallingBlock
            | Self::FallingStalactite => TENTH,
            _ => 0.0,
        }
    }

    /// `#no_anger`：挨打的不记 `lastHurtByMob`。
    ///
    /// `#no_anger`: the victim does not record `lastHurtByMob`.
    pub fn no_anger(self) -> bool {
        self.in_tag("minecraft:no_anger")
    }

    /// `#panic_causes`。
    ///
    /// `#panic_causes`.
    pub fn panic_causes(self) -> bool {
        self.in_tag("minecraft:panic_causes")
    }
}

/// 一次伤害的来源，`DamageSource`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageSource<Program = crate::enchantment::killer::ValueProgram> {
    pub kind: DamageKind,
    /// `getEntity()`：造成伤害的实体，也是 `DamageEvent` 的 `source_cause`。
    pub attacker: Option<EntityUid>,
    /// `getDirectEntity()`：直接打到目标的实体，是 `DamageEvent` 的 `source_direct`。
    pub direct: Option<EntityUid>,
    /// 攻击者是不是玩家；玩家的伤害会让牛记住它，死时掉经验。
    pub attacker_is_player: bool,
    /// 攻击者是不是创造模式的玩家（`isCreativePlayer`）。
    pub creative_player: bool,
    /// `getSourcePosition()`：显式位置，或者回退到攻击者位置。击退方向读它。
    pub position: Option<Vec3>,
    pub projectile_motion: Option<Vec3>,
    /// `sourcePositionRaw()`：只有 `at <location>` 才有值，`DamageEvent` 读它。
    pub raw_position: Option<Vec3>,
    /// 冲刺攻击时玩家的朝向，`causeExtraKnockback` 的方向用它。
    pub sprint_yaw: Option<f32>,
    /// 攻击者的 UUID，存进 `last_hurt_by_*`。
    pub attacker_uuid: Option<[u8; 16]>,
    /// 造成伤害的是非玩家生物：`when_caused_by_living_non_player` 缩放要读它。
    /// `Player.getAbilities().mayBuild`：冒险 / 旁观模式为假，`ArmorStand.hurtServer` 要读。
    ///
    /// `Player.getAbilities().mayBuild`: false in adventure / spectator, read by
    /// `ArmorStand.hurtServer`.
    pub attacker_may_build: bool,
    pub scale_when_non_player: bool,
    /// 主手武器带来的附魔（这一期只读破甲之外的效果，见 `damage::protection`）。
    /// 空表示没有武器。
    pub weapon: Option<u16>,
    /// 破甲附魔的护甲削弱量：`EnchantmentHelper.modifyArmorEffectiveness` 加到
    /// 护甲减伤比例上的偏移（`breach` 每级 -0.15）。受击路径把
    /// `effective/25` 加上这个偏移再夹到 [0,1]。默认 0。
    ///
    /// The `breach` armor-effectiveness offset (per level -0.15) added to the
    /// armour-reduction fraction by `modifyArmorEffectiveness`. The hurt path
    /// adds it to `effective/25` and clamps to [0,1]. Defaults to 0.
    pub armor_effectiveness: f32,
    /// 火矢或小火球命中玩家时，在受伤判定前尝试点燃目标的刻数。
    ///
    /// Ignition before damage from a flaming arrow or a small fireball hitting a player.
    pub arrow_ignite_ticks: i32,
    /// 箭命中后 `AbstractArrow.doKnockback` 用的附魔强度。
    ///
    /// Enchantment strength for the post-hit `AbstractArrow.doKnockback`.
    pub arrow_punch: f32,
    /// 攻击者是驯服的狼时它主人的 UUID：`resolvePlayerResponsibleForDamage` 记到主人头上。
    ///
    /// The owner of a tamed wolf attacker, credited as the responsible player.
    pub owner_credit: Option<[u8; 16]>,
    /// 攻击者装备上的 `equipment_drops` 效果（原版抢夺），命中时求好条件。
    /// The attacker's `equipment_drops` effects (vanilla Looting), conditions fixed at the hit.
    pub drop_chance: Program,
    /// 攻击者装备上的 `mob_experience` 效果，命中时求好条件。
    /// The attacker's `mob_experience` effects, conditions fixed at the hit.
    pub mob_experience: Program,
    /// 攻击者的实体类型（注册表 ID）。打人的生物自己正在 tick、不在实体表里，战利品表的
    /// `source_entity` 条件（青蛙吃史莱姆）查不到它，就靠这个。
    ///
    /// The attacker's entity type (registry id). A mob that attacks while ticking is not
    /// in the entity table, so loot `source_entity` conditions (a frog eating a slime)
    /// fall back to this.
    pub attacker_type: Option<i32>,
    /// 攻击者是青蛙时它的品种：和 [`Self::attacker_type`] 一样，正在 tick 的青蛙不在实体表
    /// 里，岩浆怪战利品表的 `source_entity` 组件条件（`frog/variant` 选蛙明灯）靠它。
    ///
    /// The frog variant when the attacker is a frog: like [`Self::attacker_type`], a ticking
    /// frog is absent from the entity table, so the magma-cube loot table's `source_entity`
    /// component condition (`frog/variant` picks the froglight) relies on it.
    ///
    /// 存的是品种 ID 加一，占两个字节，伤害源不变大（大脑记忆内联它）；读写走
    /// [`Self::attacker_frog_variant`] / [`Self::set_attacker_frog_variant`]。
    /// Holds the variant id plus one in two bytes so the damage source does not grow (brain
    /// memories inline it); use [`Self::attacker_frog_variant`] / [`Self::set_attacker_frog_variant`].
    pub attacker_frog_variant_plus_one: Option<std::num::NonZeroU16>,
    /// 来源是闪电苦力怕的爆炸（`DamageSources.explosion(creeper, creeper)` 且
    /// `isPowered()`）：受害者死时先走 `Creeper.killedEntity` 掉头颅。
    ///
    /// The source is a powered creeper's explosion: the victim's death first runs
    /// `Creeper.killedEntity` for the skull drop.
    pub charged_creeper: bool,
    /// `Zombie.killedEntity` 的普通难度抽签结果：真表示这一口不转化。
    /// `None` 表示没有抽过（困难 / 简单 / 别的攻击者），或伤害来自旧存档。
    ///
    /// The `Zombie.killedEntity` normal-difficulty roll: true means this kill does
    /// not convert. Set only for a zombie attacker and a dying villager.
    pub villager_conversion_roll: Option<bool>,
    /// `Zombie.killedEntity` 的攻击者是不是僵尸；伤害源来自别的实体（箭、玩家、
    /// 外部命令）时由调用方填。
    ///
    /// Whether the attacker of `Zombie.killedEntity` is a zombie. Callers fill it
    /// for external damage sources (arrows, players, commands).
    pub attacker_is_zombie: bool,
    /// 僵尸感染村民时，事件 1026 看攻击者的静音标志。
    /// The attacking zombie's silence controls infection event 1026.
    pub zombie_silent: bool,
    /// `getEntity()` 是不是 `LivingEntity`。几乎所有带造成者的伤害都是；下落方块
    /// 是例外：它自己既是直接实体又是造成者（`DamageSources.source(type, entity)`），
    /// 受害者不能把它记成 `lastHurtByMob`。
    ///
    /// Whether `getEntity()` is a `LivingEntity`. Almost every caused damage is; a
    /// falling block is the exception, being both direct and causing entity
    /// (`DamageSources.source(type, entity)`), and must not become `lastHurtByMob`.
    pub causing_living: bool,
    /// 攻击者 `getSecondsToDisableBlocking()`：主手武器的 `weapon` 组件
    /// `disable_blocking_for_seconds`（主手就是 `getActiveItem()` 时才算）。
    /// 打中举盾的玩家时 `Player.blockUsingItem` 读它让盾牌进冷却；伤害可能延后落地，
    /// 所以在出手时就算好随伤害带着。
    ///
    /// The attacker's `getSecondsToDisableBlocking()`: the main-hand `weapon`
    /// component's `disable_blocking_for_seconds`, counted only when the main hand is
    /// the active item. `Player.blockUsingItem` reads it to put a raised shield on
    /// cooldown; damage may land later, so it is computed when the blow is struck.
    pub disable_blocking_seconds: f32,
    /// 直接实体是穿透等级大于 0 的箭：`applyItemBlocking` 对它直接返回 0，盾牌挡不住。
    ///
    /// The direct entity is an arrow with a positive pierce level: `applyItemBlocking`
    /// returns 0 for it, so a shield cannot stop it.
    pub direct_piercing: bool,
    /// 直接实体是 `AbstractThrownPotion` 时，药水在不在 `hurts_water_sensitive_entities`
    /// 标签里；不是投掷药水时为 `None`。末影人按它走 `hurtWithCleanWater`。
    ///
    /// When the direct entity is an `AbstractThrownPotion`, whether its potion is in
    /// `hurts_water_sensitive_entities`; `None` otherwise. Endermen route it through
    /// `hurtWithCleanWater`.
    pub thrown_potion: Option<bool>,
    /// 直接实体的类型（注册表 ID）。打中目标的投射物正在落地命令里、不在实体表中时，
    /// 战利品表的 `direct_entity` 条件（恶魂掉唱片）和恶魂认反弹火球都靠它。
    ///
    /// The direct entity's type (registry id). The projectile is inside its impact
    /// command and absent from the entity table, so loot `direct_entity` conditions (the
    /// ghast's disc) and the ghast's reflected-fireball check read this.
    pub direct_type_plus_one: Option<std::num::NonZeroI32>,
    /// 官方在这一下之后会不会接着跑 `EnchantmentHelper.doPostAttackEffects`（近战、投射物
    /// 命中）。打玩家的伤害延后到效果阶段落地时，落地那一方看它补跑被打者一侧的附魔效果
    /// （荆棘）和攻击者武器的效果；当场落地的路径自己跑，不看它。
    ///
    /// Whether vanilla runs `EnchantmentHelper.doPostAttackEffects` after this hit (melee,
    /// projectile hits). When a hit on a player is deferred to the effect phase, whoever lands
    /// it reads this to run the victim-side enchantments (Thorns) and the attacker's weapon
    /// effects; paths that land on the spot run it themselves.
    pub post_attack: PostAttack,
}

/// 伤害之后要不要跑 `EnchantmentHelper.doPostAttackEffects`。
///
/// Whether `EnchantmentHelper.doPostAttackEffects` follows a hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PostAttack {
    /// 不跑（环境伤害、命令、荆棘自己的反伤）。
    ///
    /// Never (environment damage, commands, Thorns' own retaliation).
    #[default]
    No,
    /// `hurtServer` 返回真才跑：绝大多数攻击。
    ///
    /// Only when `hurtServer` returns true: almost every attack.
    OnHurt,
    /// 不看 `hurtServer` 的结果：末影龙的 `knockBack` / `hurt(List)` 把返回值丢掉，接着就跑。
    ///
    /// Regardless of `hurtServer`: the ender dragon's `knockBack` / `hurt(List)` discard the
    /// result and run it anyway.
    Always,
}

impl PostAttack {
    /// 伤害结果是 `hurt` 时跑不跑。
    ///
    /// Whether it runs given the hurt result `hurt`.
    pub const fn runs(self, hurt: bool) -> bool {
        match self {
            Self::No => false,
            Self::OnHurt => hurt,
            Self::Always => true,
        }
    }
}

impl<Program> DamageSource<Program> {
    /// 直接实体的类型。加一编码给受伤记忆里的伤害类型编号留位置。
    /// The direct entity type, offset by one to leave room for the damage id in hurt memories.
    pub fn direct_type(&self) -> Option<i32> {
        self.direct_type_plus_one
            .and_then(|id| id.get().checked_sub(1))
    }

    /// 记录直接实体的类型。 / Remember the direct entity type.
    pub fn set_direct_type(&mut self, id: i32) {
        self.direct_type_plus_one = id.checked_add(1).and_then(std::num::NonZeroI32::new);
    }
}

impl DamageSource {
    /// 受伤记忆不参与死亡结算，省去攻击者的两段值效果。
    /// Hurt memories never settle a death, so omit both killer programs.
    fn remembered(self) -> DamageSource<()> {
        DamageSource {
            drop_chance: (),
            mob_experience: (),
            kind: self.kind,
            attacker: self.attacker,
            direct: self.direct,
            attacker_is_player: self.attacker_is_player,
            creative_player: self.creative_player,
            position: self.position,
            projectile_motion: self.projectile_motion,
            raw_position: self.raw_position,
            sprint_yaw: self.sprint_yaw,
            attacker_uuid: self.attacker_uuid,
            attacker_may_build: self.attacker_may_build,
            scale_when_non_player: self.scale_when_non_player,
            weapon: self.weapon,
            armor_effectiveness: self.armor_effectiveness,
            arrow_ignite_ticks: self.arrow_ignite_ticks,
            arrow_punch: self.arrow_punch,
            owner_credit: self.owner_credit,
            attacker_type: self.attacker_type,
            attacker_frog_variant_plus_one: self.attacker_frog_variant_plus_one,
            charged_creeper: self.charged_creeper,
            villager_conversion_roll: self.villager_conversion_roll,
            attacker_is_zombie: self.attacker_is_zombie,
            zombie_silent: self.zombie_silent,
            causing_living: self.causing_living,
            disable_blocking_seconds: self.disable_blocking_seconds,
            direct_piercing: self.direct_piercing,
            thrown_potion: self.thrown_potion,
            direct_type_plus_one: self.direct_type_plus_one,
            post_attack: self.post_attack,
        }
    }

    /// 攻击者青蛙的品种 ID（`frog_variant` 表）。
    ///
    /// The attacking frog's variant id (`frog_variant` table).
    pub fn attacker_frog_variant(&self) -> Option<i32> {
        self.attacker_frog_variant_plus_one
            .map(|id| i32::from(id.get()) - 1)
    }

    /// 记下攻击者青蛙的品种 ID；装不进两个字节的 ID 当作没有。
    ///
    /// Record the attacking frog's variant id; an id that does not fit two bytes counts as absent.
    pub fn set_attacker_frog_variant(&mut self, id: i32) {
        self.attacker_frog_variant_plus_one = id
            .checked_add(1)
            .and_then(|id| u16::try_from(id).ok())
            .and_then(std::num::NonZeroU16::new);
    }

    /// 没有攻击者的环境伤害。 / Environmental damage with no attacker.
    pub const fn environment(kind: DamageKind) -> Self {
        Self {
            kind,
            attacker: None,
            direct: None,
            attacker_is_player: false,
            creative_player: false,
            position: None,
            projectile_motion: None,
            raw_position: None,
            sprint_yaw: None,
            attacker_uuid: None,
            attacker_may_build: true,
            scale_when_non_player: false,
            weapon: None,
            armor_effectiveness: 0.0,
            arrow_ignite_ticks: 0,
            arrow_punch: 0.0,
            owner_credit: None,
            drop_chance: crate::enchantment::killer::ValueProgram::EMPTY,
            mob_experience: crate::enchantment::killer::ValueProgram::EMPTY,
            attacker_type: None,
            attacker_frog_variant_plus_one: None,
            charged_creeper: false,
            villager_conversion_roll: None,
            attacker_is_zombie: false,
            zombie_silent: false,
            causing_living: true,
            disable_blocking_seconds: 0.0,
            direct_piercing: false,
            thrown_potion: None,
            direct_type_plus_one: None,
            post_attack: PostAttack::No,
        }
    }

    /// `DamageSources.anvil` / `fallingBlock` / `fallingStalactite`：下落方块自己既是
    /// 直接实体又是造成者，来源位置是它这一刻的位置。造成者不是活体，所以不缩放难度。
    ///
    /// `DamageSources.anvil` / `fallingBlock` / `fallingStalactite`: the falling block is
    /// both direct and causing entity, and the source position is where it is now. The
    /// cause is not living, so difficulty does not scale it.
    pub const fn falling_block(kind: DamageKind, uid: EntityUid, position: Vec3) -> Self {
        let mut source = Self::environment(kind);
        source.attacker = Some(uid);
        source.direct = Some(uid);
        source.position = Some(position);
        source.attacker_type = Some(mc_bamboo_data::registries::entity_type::FALLING_BLOCK);
        source.causing_living = false;
        source
    }

    /// `getEntity()`，但只在它是 `LivingEntity` 时给出（`resolveMobResponsibleForDamage`
    /// 这类 `instanceof LivingEntity` 的地方用）。
    ///
    /// `getEntity()`, but only when it is a `LivingEntity` (for the
    /// `instanceof LivingEntity` checks such as `resolveMobResponsibleForDamage`).
    pub const fn living_attacker(&self) -> Option<EntityUid> {
        if self.causing_living {
            self.attacker
        } else {
            None
        }
    }

    /// LivingEntity.dealDefaultKnockback：弹射物取速度反向，其余取攻击点。
    ///
    /// LivingEntity.dealDefaultKnockback uses reversed projectile motion or the source position.
    pub fn knockback_direction(&self, target: Vec3) -> Option<(f64, f64)> {
        if let Some(delta) = self.projectile_motion {
            Some((-delta.x, -delta.z))
        } else {
            self.position.map(|at| (at.x - target.x, at.z - target.z))
        }
    }

    /// 不替代受伤击退：`AbstractArrow.doKnockback` 在成功命中后另加速度。
    ///
    /// Adds to the ordinary damage knockback; this is the separate post-hit arrow push.
    pub fn arrow_push(&self, resistance: f64) -> Option<Vec3> {
        if self.arrow_punch <= 0.0 {
            return None;
        }
        let movement = self
            .projectile_motion?
            .multiply(1.0, 0.0, 1.0)
            .normalize()
            .scale(f64::from(self.arrow_punch) * 0.6 * (1.0 - resistance).max(0.0));
        (movement.length_sqr() > 0.0).then_some(Vec3::new(movement.x, 0.1, movement.z))
    }

    /// 带上攻击者的 UUID。
    /// 标记攻击者是僵尸一系（`Zombie.killedEntity` 的分支）。
    pub const fn with_zombie_attacker(mut self) -> Self {
        self.attacker_is_zombie = true;
        self
    }

    /// 带上 `Zombie.killedEntity` 的抽签结果。
    pub const fn with_villager_conversion_roll(mut self, roll: bool) -> Self {
        self.villager_conversion_roll = Some(roll);
        self
    }

    pub const fn with_attacker_uuid(mut self, uuid: [u8; 16]) -> Self {
        self.attacker_uuid = Some(uuid);
        self
    }

    /// 覆盖来源位置（`/damage ... at <location>`）。
    pub const fn with_position(mut self, position: Vec3) -> Self {
        self.position = Some(position);
        self.raw_position = Some(position);
        self
    }

    /// 记录造成伤害的实体种类，供难度缩放判断。
    pub const fn with_non_player_cause(mut self, non_player: bool) -> Self {
        self.scale_when_non_player = non_player;
        self
    }

    /// 记录主手武器的物品 ID（没有武器时是 `None`）。
    pub const fn with_weapon(mut self, item: u16) -> Self {
        self.weapon = Some(item);
        self
    }

    /// 记录破甲附魔的护甲削弱偏移（`breach` 每级 -0.15）。
    ///
    /// Set the `breach` armor-effectiveness offset (per level -0.15).
    pub const fn with_armor_effectiveness(mut self, offset: f32) -> Self {
        self.armor_effectiveness = offset;
        self
    }

    /// 记录致因玩家的 UUID 和命中时的主手抢夺。
    ///
    /// Capture the causing player's UUID and their main-hand Looting at impact.
    pub(crate) fn with_player_mob_attack(mut self, player: PlayerMobAttack) -> Self {
        self.attacker_uuid = Some(player.uuid);
        self.drop_chance = player.drop_chance;
        self.mob_experience = player.mob_experience;
        self.attacker_may_build = player.may_build;
        self
    }

    /// `damageSources().playerAttack(player)`。
    pub const fn player(uid: EntityUid, position: Vec3, creative: bool) -> Self {
        Self {
            kind: DamageKind::PlayerAttack,
            attacker: Some(uid),
            direct: Some(uid),
            attacker_is_player: true,
            creative_player: creative,
            position: Some(position),
            projectile_motion: None,
            raw_position: None,
            sprint_yaw: None,
            attacker_uuid: None,
            attacker_may_build: true,
            scale_when_non_player: false,
            weapon: None,
            armor_effectiveness: 0.0,
            arrow_ignite_ticks: 0,
            arrow_punch: 0.0,
            owner_credit: None,
            drop_chance: crate::enchantment::killer::ValueProgram::EMPTY,
            mob_experience: crate::enchantment::killer::ValueProgram::EMPTY,
            attacker_type: None,
            attacker_frog_variant_plus_one: None,
            charged_creeper: false,
            villager_conversion_roll: None,
            attacker_is_zombie: false,
            zombie_silent: false,
            causing_living: true,
            disable_blocking_seconds: 0.0,
            direct_piercing: false,
            thrown_potion: None,
            direct_type_plus_one: None,
            post_attack: PostAttack::No,
        }
    }

    /// `DamageSource.scalesWithDifficulty()`：`always` 恒缩放，
    /// `when_caused_by_living_non_player` 只在造成者是非玩家生物时缩放，`never` 不缩放。
    /// 包改过伤害类型表时按本世界的 `scaling`。
    ///
    /// `DamageSource.scalesWithDifficulty()`: `always` always scales,
    /// `when_caused_by_living_non_player` only with a living non-player cause, `never` never. A
    /// world whose packs changed the damage type table uses its own `scaling`.
    pub fn scales_with_difficulty(self) -> bool {
        use mc_bamboo_data::keyed::DamageScaling;
        match self.kind.world_scaling() {
            Some(DamageScaling::Always) => true,
            Some(DamageScaling::Never) => false,
            Some(DamageScaling::WhenCausedByLivingNonPlayer) => self.scale_when_non_player,
            None => self.kind.scales_with_difficulty() || self.scale_when_non_player,
        }
    }
}

/// 命中生物时取的玩家信息；弹射物也按致因玩家当前持有物计算抢夺。
///
/// Player data at a mob hit; projectiles also use their owner's current main hand.
#[derive(Debug, Clone, Copy)]
pub struct PlayerMobAttack {
    pub uuid: [u8; 16],
    /// 装备上的 `equipment_drops` 效果。 / The equipment's `equipment_drops` effects.
    pub drop_chance: crate::enchantment::killer::ValueProgram,
    /// 装备上的 `mob_experience` 效果。 / The equipment's `mob_experience` effects.
    pub mob_experience: crate::enchantment::killer::ValueProgram,
    /// `Player.getAbilities().mayBuild`。
    pub may_build: bool,
}

/// 掉落表区分致死来源和最近伤害过它的玩家。
///
/// Death loot distinguishes the fatal source from the last player who hurt the mob.
#[derive(Debug, Clone, PartialEq)]
pub struct MobDeathLoot {
    pub victim: MobType,
    /// `Mob.lootTable`（`DeathLootTable`），死亡时取走并清空；`None` 时走类型默认表。
    ///
    /// `Mob.lootTable` (`DeathLootTable`), taken and cleared on death; `None` falls back
    /// to the entity type's default table.
    pub loot_table: Option<Box<str>>,
    /// `Mob.lootTableSeed`（`DeathLootTableSeed`），非零时用旧版随机源替代随机序列。
    ///
    /// `Mob.lootTableSeed` (`DeathLootTableSeed`); non-zero seeds a legacy random source
    /// instead of the table's random sequence.
    pub loot_table_seed: i64,
    pub on_fire: bool,
    /// 羊的 `DATA_WOOL_ID`，战利品表按颜色和是否剪过选子表。
    ///
    /// The sheep `DATA_WOOL_ID`; the loot table picks a sub-table by colour and shear state.
    pub wool: u8,
    /// 史莱姆的大小，战利品表的 `type_specific/cube_mob` 谓词读它。
    ///
    /// The slime size, read by the `type_specific/cube_mob` loot predicate.
    pub cube_size: i32,
    pub source: DamageSource,
    pub recent_player: Option<[u8; 16]>,
    pub recent_player_id: Option<EntityUid>,
    /// 末影人搬着的方块：`dropCustomDeathLoot` 用带精准采集的假工具掉它。
    ///
    /// The block an enderman carries: `dropCustomDeathLoot` drops it with a fake
    /// silk-touch tool.
    pub carried: Option<crate::state::BlockState>,
    /// 包改了末影人掉落的工具附魔时才有。 / The tool when packs changed enderman drops.
    pub carried_tool: Option<Box<mc_bamboo_protocol::item::ItemStack>>,
    /// `Raider.isCaptain()`：是巡逻队长并且头上戴着灾厄旗帜。掠夺者的战利品表按它掉不祥之瓶。
    ///
    /// `Raider.isCaptain()`: a patrol leader wearing the ominous banner. The pillager loot
    /// table drops the ominous bottle on it.
    pub captain: bool,
}

/// 剪毛（`SHEARING`）或下蛋（`GIFT`）的一次战利品表求值：表名、原点、实体本身和可选的工具。
///
/// One shearing (`SHEARING`) or egg-laying (`GIFT`) loot roll: table, origin, the entity itself
/// and the optional tool.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityLootRequest {
    pub table: &'static str,
    pub kind: MobType,
    pub origin: Vec3,
    pub wool: u8,
    /// 花色在这种动物花色表里的 ID（[`farm_variant`]）。
    ///
    /// The coat id in this animal's coat table ([`farm_variant`]).
    pub variant: i32,
    pub tool: Option<mc_bamboo_protocol::item::ItemStack>,
}

impl EntityLootRequest {
    pub(super) fn new(
        table: &'static str,
        me: &super::Entity,
        mob: &Mob,
        tool: Option<mc_bamboo_protocol::item::ItemStack>,
    ) -> Self {
        Self {
            table,
            kind: mob.mob_type,
            origin: me.position,
            // 哞菇借这个字节传品种（0 红 1 棕），羊是羊毛字节。
            // Mooshrooms pass their type here (0 red, 1 brown); sheep pass the wool byte.
            wool: if mob.mob_type == MobType::Mooshroom {
                mob.mooshroom.brown as u8
            } else {
                mob.wool
            },
            variant: mob.variant,
            tool,
        }
    }
}

impl MobDeathLoot {
    pub(super) fn new(me: &super::Entity, mob: &mut Mob, source: DamageSource) -> Self {
        let credited = mob.last_hurt_by_player_memory_time > 0;
        Self {
            victim: mob.mob_type,
            // `Mob.dropFromLootTable`：掷完表把 `this.lootTable` 置空，种子不动。
            // `Mob.dropFromLootTable` clears `this.lootTable` after rolling; seed stays.
            loot_table: mob.loot_table.take(),
            loot_table_seed: mob.loot_table_seed,
            on_fire: living::is_on_fire(me.remaining_fire_ticks, mob),
            wool: mob.wool,
            cube_size: mob.cube.size,
            source,
            recent_player: mob.last_hurt_by_player_ref.filter(|_| credited),
            recent_player_id: mob.last_hurt_by_player.filter(|_| credited),
            carried: mob.enderman.carried,
            carried_tool: None,
            captain: mob.mob_type.is_raider() && raider::is_captain(mob),
        }
    }
}

/// 一个生物的全部状态。
#[derive(Debug, Clone, PartialEq)]
pub struct Mob {
    pub mob_type: MobType,
    // ---- Entity 里普通实体没有的部分 ----
    pub x_rot: f32,
    pub y_rot_o: f32,
    pub x_rot_o: f32,
    pub eye_height: f32,
    /// `Entity.invulnerableTime`：临时无敌，不是受伤冷却。
    pub invulnerable_time: i32,
    pub minor_horizontal_collision: bool,
    pub fluid_trackers: Vec<FluidTracker>,
    pub was_eye_in_water: bool,
    pub in_powder_snow: bool,
    pub was_in_powder_snow: bool,
    pub ticks_frozen: i32,
    pub air_supply: i32,
    pub move_dist: f32,
    pub fly_dist: f32,
    pub next_step: f32,
    /// `Chicken.flapSpeed`：在空中时涨、落地时降，夹在 0..1，只拿来算 `nextFlap`。鹦鹉用
    /// 自己的那一份（[`parrot::Parrot`]）。
    ///
    /// `Chicken.flapSpeed`: rises in the air and falls on the ground, clamped to 0..1, only
    /// used for `nextFlap`. Parrots keep their own ([`parrot::Parrot`]).
    pub chicken_flap_speed: f32,
    /// `Chicken.nextFlap`：`flyDist` 超过它就扑腾一下（`FLAP`），初值 1。
    ///
    /// `Chicken.nextFlap`: once `flyDist` passes it the chicken flaps (`FLAP`); starts at 1.
    pub chicken_next_flap: f32,
    pub crystal_sound_intensity: f32,
    pub last_crystal_sound_tick: i32,
    pub silent: bool,
    pub no_gravity: bool,
    /// `Entity.noPhysics`：穿墙移动（恼鬼）。`move_living` 为真时跳过方块碰撞。
    ///
    /// `Entity.noPhysics`: move through blocks (the vex). `move_living` skips block
    /// collision while set.
    pub no_physics: bool,
    pub invulnerable: bool,
    /// `CustomName`：文本组件的 NBT 形式（字符串或复合标签），同步时原样转成组件。
    ///
    /// `CustomName` in its NBT form (a string or a compound), sent as is.
    pub custom_name: Option<mc_bamboo_nbt::Tag>,
    pub custom_name_visible: bool,
    pub glowing: bool,
    pub portal_cooldown: i32,
    pub tags: Vec<String>,
    /// 存档里官方有、这里不建模的键（效果、装备、`data` 等），读进来原样写回。
    ///
    /// Vanilla keys that are not modelled here (effects, equipment, `data`),
    /// kept verbatim from disk and written back.
    pub passthrough: Vec<(String, mc_bamboo_nbt::Tag)>,
    /// 拴绳的牵引数据，官方 `Mob.leashData`。`None` 表示没拴。
    ///
    /// The leash data, vanilla `Mob.leashData`. `None` means unleashes.
    pub leash: Option<leash::LeashData>,
    // ---- LivingEntity ----
    /// `activeEffects`。只存相对剩余刻数，整行随实体搬，不需要时钟平移。
    ///
    /// `activeEffects`. Relative countdowns only; moved with the entity row.
    pub effects: EffectMap,
    /// 当前挥手的重启限制。 / Restart window of the current swing.
    pub swing: swing::SwingState,
    pub attributes: Attributes,
    /// 身上插着的箭（`DATA_ARROW_COUNT_ID`）及其移除计时，和蜂针同一套计时。
    ///
    /// Arrows stuck in the body (`DATA_ARROW_COUNT_ID`) and their removal timer, timed like
    /// the stingers.
    pub arrows: bee::Stingers,
    /// 活体蜂针及其移除计时。 / Embedded stingers and their removal timer.
    pub stingers: bee::Stingers,
    pub health: f32,
    pub dead: bool,
    pub hurt_time: i32,
    pub hurt_duration: i32,
    pub death_time: i32,
    /// `damageCooldownTime`：受伤后 20 刻内的减伤冷却。
    pub damage_cooldown: i32,
    /// 实体共享潜行标志，和蹲姿独立。 The shift-key flag, independent of pose.
    pub shift_key_down: bool,
    pub last_hurt: f32,
    /// 实际扣血前的伤害原始位。 / Raw damage bits just before health subtraction.
    #[cfg(feature = "oracle-samples")]
    pub combat_damage_bits: u32,
    pub last_damage_source: Option<DamageSource>,
    /// 绝对时刻（岛的时钟），合并时要平移。
    pub last_damage_stamp: i64,
    /// `LivingEntity.skipDropExperience`：幽匿催发体消耗过一次经验后置 `true`，不再重复触发。
    ///
    /// `LivingEntity.skipDropExperience`: set once a sculk catalyst consumes experience.
    pub skip_drop_experience: bool,
    pub last_hurt_by_mob: Option<EntityUid>,
    /// `lastHurtByMob` 的 UUID（`EntityReference`），存档用。读盘后只有 UUID、没有 uid。
    ///
    /// The UUID of `lastHurtByMob`, for saving. After a load only the UUID is known.
    pub last_hurt_by_mob_ref: Option<[u8; 16]>,
    pub last_hurt_by_mob_timestamp: i32,
    pub last_hurt_by_player: Option<EntityUid>,
    /// `lastHurtByPlayer` 的 UUID，存档用。
    pub last_hurt_by_player_ref: Option<[u8; 16]>,
    pub last_hurt_by_player_memory_time: i32,
    /// `currentImpulseContextResetGraceTime`。牛不会被风弹推，只为存档往返。
    pub impulse_grace_time: i32,
    /// 冲击发生的位置，用于截断摔落伤害。 / Impulse impact position limiting fall damage.
    pub impulse_impact: Option<Vec3>,
    pub no_action_time: i32,
    pub speed: f32,
    pub xxa: f32,
    pub yya: f32,
    pub zza: f32,
    pub jumping: bool,
    pub no_jump_delay: i32,
    pub absorption: f32,
    pub y_head_rot: f32,
    pub y_head_rot_o: f32,
    pub y_body_rot: f32,
    pub y_body_rot_o: f32,
    pub last_pos: Option<BlockPos>,
    /// `activeLocationDependentEnchantments`：每个 `location_changed` 效果的激活状态。
    ///
    /// `activeLocationDependentEnchantments`: active state of each location effect.
    pub active_location_effects: crate::enchantment::location::ActiveLocationEffects,
    pub last_climbable_pos: Option<BlockPos>,
    pub(crate) in_block_state: Option<(BlockPos, crate::BlockState)>,
    pub fall_flying: bool,
    /// `Entity.setSharedFlagOnFire` 写进共享标志位的那一位。每刻 `baseTick` 末尾按
    /// `remainingFireTicks > 0` 重算，所以点燃后晚一刻才显示、熄灭当刻就消失。
    ///
    /// The shared-flag bit written by `Entity.setSharedFlagOnFire`. Recomputed at the end
    /// of every `baseTick` from `remainingFireTicks > 0`, so a fresh fire shows one tick
    /// late and an extinguished one clears at once.
    pub visible_fire: bool,
    // ---- Mob ----
    pub ambient_sound_time: i32,
    pub look: LookControl,
    pub mover: MoveControl,
    pub jump: JumpControl,
    pub body: BodyRotationControl,
    pub navigation: Navigation,
    pub plugin_control: Option<Box<plugin_control::Control>>,
    /// 骑手借载具导航时的临时状态：自己的导航暂存，`navigation` 字段是载具的。
    /// 只在乘客 tick 期间非空，tick 边界上总是 `None`。
    ///
    /// While a rider borrows its vehicle's navigation, the rider's own navigation
    /// is parked here and `navigation` holds the vehicle's. Always `None` at a
    /// tick boundary.
    pub borrowed_own_navigation: Option<Navigation>,
    /// 借用期间 [`nav_mob`] 返回载具的寻路快照（尺寸、位置、惩罚都用载具的）。
    ///
    /// The vehicle's pathfinding snapshot while the navigation is borrowed.
    pub borrowed_nav_mob: Option<NavMob>,
    /// 骑手自己的导航 tick 里 `getMoveControl()` 会转到载具的移动控制；把载具那份
    /// 暂存这里，tick 完写回载具。骑手自己的 `mover` 仍照官方 tick 自己的字段。
    ///
    /// The vehicle's move control, which the rider's own navigation tick addresses
    /// through `getMoveControl()`; written back to the vehicle after the tick. The
    /// rider's own `mover` still ticks its own field, as vanilla does.
    pub borrowed_move_control: Option<MoveControl>,
    /// `RangedBowAttackGoal.tick()` strafe branch: `getControlledVehicle()` is a
    /// `Mob`, so vanilla calls `vehicle.lookAt(target, 30, 30)` in addition to the
    /// rider's own `lookAt`, rotating the vehicle's `yRot`/`xRot` from its own eye.
    /// The rider's goal records the target eye position here while borrowing; the
    /// driver applies it to the vehicle row at the borrow writeback. Always `None`
    /// at a tick boundary.
    pub borrowed_vehicle_look: Option<Vec3>,
    pub goals: GoalSelector,
    /// `Sensing` 的视线缓存，每刻清空。
    pub seen: Vec<(EntityUid, bool)>,
    pub malus: Malus,
    pub persistence_required: bool,
    pub left_handed: bool,
    pub no_ai: bool,
    pub can_pick_up_loot: bool,
    pub home: Option<(BlockPos, i32)>,
    /// `Mob.lootTable`（`DeathLootTable`），已按 `Identifier.CODEC` 规范化。
    ///
    /// `Mob.lootTable` (`DeathLootTable`), normalized via `Identifier.CODEC`.
    pub loot_table: Option<Box<str>>,
    pub loot_table_seed: i64,
    // ---- Monster（牛恒为缺省值，不参与它的 tick）----
    /// `Mob.target`：当前攻击目标的 uid。玩家不在实体表里，按 uid 在玩家表找。
    pub target: Option<EntityUid>,
    /// `Mob.setAggressive`：`ZombieAttackGoal` 抬手时置真，同步进 `MobFlags` 的第 4 位。
    pub aggressive: bool,
    pub using_item_flags: u8,
    /// 动能武器使用时间和已接触实体。 / Active kinetic weapon use and contact history.
    pub spear_charge: Option<Box<spear::Charge>>,
    /// `Zombie.canBreakDoors`；`finalizeSpawn` 按 0.1 概率置真。
    pub can_break_doors: bool,
    /// `BreakDoorGoal.breakTime`：240 刻破门计时，随实体行搬岛。
    pub door_break_time: i32,
    /// `BreakDoorGoal.lastBreakProgress`：上次发出去的裂纹阶段，构造时 -1，之后不重置。
    pub door_break_progress: i32,
    /// `DoorInteractGoal.doorPos` / `hasDoor` / `passed` / `doorOpenDirX`、`doorOpenDirZ`。
    pub door_pos: BlockPos,
    pub has_door: bool,
    pub door_passed: bool,
    pub door_open_dir: [f32; 2],
    /// 目标选择器。牛是空的，僵尸/尸壳按官方优先级注册。
    pub target_goals: GoalSelector,
    /// `Zombie.DATA_BABY_ID`：僵尸用布尔元数据，不用 `age < 0`。
    pub zombie_baby: bool,
    /// `Zombie.DATA_SPECIAL_TYPE_ID`（僵尸村民类型，本期恒 0）。
    pub zombie_special_type: i32,
    /// 六个人形装备槽、掉落几率和上次同步出去的装备（通用生物层，牛的全空）。
    pub equipment: equipment::MobEquipment,
    /// `Zombie.DATA_DROWNED_CONVERSION_ID`（转化后放，元数据恒 false）。
    pub drowned_converting: bool,
    /// `MoveToBlockGoal.nextStartTick`：海龟蛋目标的倒计时。
    pub turtle_egg_next_start_tick: i32,
    /// `MoveToBlockGoal.tryTicks` / `RemoveBlockGoal.ticksSinceReachedGoal`。
    pub turtle_egg_try_ticks: i32,
    pub turtle_egg_ticks_since_reached: i32,
    pub turtle_egg_pos: Option<BlockPos>,
    /// `MoveToBlockGoal.maxStayTicks` / `reachedTarget`。
    pub turtle_egg_max_stay: i32,
    pub turtle_egg_reached: bool,
    // ---- AgeableMob / Animal / Cow ----
    pub age: i32,
    pub forced_age: i32,
    pub forced_age_timer: i32,
    pub age_lock_particle_timer: i32,
    pub age_locked: bool,
    pub in_love: i32,
    pub love_cause: Option<[u8; 16]>,
    /// 牛、猪、鸡的花色：各自花色表里当前世界的 ID（[`farm_variant`]）。
    ///
    /// The coat of cows, pigs and chickens: the bound world's id in each coat table
    /// ([`farm_variant`]).
    pub variant: i32,
    /// 牛（和哞菇）的叫声：`cow_sound_variant` 里的 ID。
    ///
    /// The voice of cows (and mooshrooms): an id in `cow_sound_variant`.
    pub sound_variant: i32,
    pub rabbit: rabbit::Rabbit,
    pub fox: fox::Fox,
    /// `TamableAnimal` 的驯服状态（只有可驯服的种类用）。
    ///
    /// The `TamableAnimal` state, used by tamable kinds only.
    pub tame: tame::Tamable,
    pub(crate) owned_combat: Option<Box<tame::combat::History>>,
    pub wolf: wolf::Wolf,
    /// 猪的叫声：`pig_sound_variant` 里的 ID。
    ///
    /// The pig's voice: an id in `pig_sound_variant`.
    pub pig_sound_variant: i32,
    /// 猪和炽足兽的 `ItemBasedSteering`（两者同一个类，同步给客户端的都是 `DATA_BOOST_TIME`）。
    ///
    /// The pig's and strider's `ItemBasedSteering` (the same class; both sync
    /// `DATA_BOOST_TIME`).
    pub pig_steering: pig::Steering,
    /// 炽足兽的 `DATA_SUFFOCATING`：离开岩浆发抖，移速带 `minecraft:suffocating` 修饰符。
    ///
    /// The strider's `DATA_SUFFOCATING`: shivering off lava, with the
    /// `minecraft:suffocating` speed modifier.
    pub strider_suffocating: bool,
    /// 羊的 `DATA_WOOL_ID`：低 4 位颜色，第 5 位已剪毛。
    ///
    /// The sheep `DATA_WOOL_ID`: colour in the low four bits, bit 4 when sheared.
    pub wool: u8,
    /// 鸡的叫声变种和下蛋倒计时 `eggTime`。
    ///
    /// The chicken sound variant and `eggTime` countdown.
    pub chicken_sound_variant: i32,
    pub egg_time: i32,
    /// `Chicken.isChickenJockey`：鸡骑士的坐骑不会自然消失，存档写 `IsChickenJockey`。
    ///
    /// `Chicken.isChickenJockey`: a jockey's chicken does not despawn; saved as
    /// `IsChickenJockey`.
    pub chicken_jockey: bool,
    /// `Skeleton.freezingTracker`：细雪里转化成流浪者的计时。只有相对计数，随实体行搬岛。
    ///
    /// `Skeleton.freezingTracker`: the powder-snow conversion into a stray. Relative
    /// counters only, so it moves with the entity row.
    pub freeze_conversion: conversion::ConversionTracker,
    /// `Bogged.DATA_SHEARED`：蘑菇已经被剪掉。
    ///
    /// `Bogged.DATA_SHEARED`: the mushrooms have been sheared off.
    pub bogged_sheared: bool,
    /// `Zombie.drowningTracker`：眼睛在水里的刻数和转化倒计时。只有相对计数。
    ///
    /// `Zombie.drowningTracker`: the submerged ticks and the conversion countdown, all
    /// relative.
    pub drown_conversion: conversion::ConversionTracker,
    /// `Entity.isSwimming()`：共享标志第 4 位，水里游泳时不穿水流。
    ///
    /// `Entity.isSwimming()`: shared flag 4; a swimming mob is not pushed by currents.
    pub swimming: bool,
    /// `Drowned.searchingForLand`：`DrownedSwimUpGoal` 期间为真。
    ///
    /// `Drowned.searchingForLand`, set while `DrownedSwimUpGoal` runs.
    pub searching_for_land: bool,
    /// 女巫的喝药状态，见 [`witch::WitchState`]。
    ///
    /// The witch's drinking state, see [`witch::WitchState`].
    pub witch: witch::WitchState,
    /// `Witch.DATA_USING_ITEM`：喝药时为真，单独的同步布尔。
    ///
    /// `Witch.DATA_USING_ITEM`: true while drinking, a separate synced boolean.
    pub witch_drinking: bool,
    /// 卫道士的 Johnny 彩蛋与劫掠兽的三个计时器（都在这一个袭击者状态里）。
    pub vindicator: vindicator::VindicatorState,
    /// 劫掠兽的三个同步计时字段。
    pub ravager: ravager::RavagerState,
    /// 唤魔者的施法状态与 wololo 目标，见 [`evoker::EvokerState`]。
    ///
    /// The evoker's casting state and wololo target, see [`evoker::EvokerState`].
    pub evoker: evoker::EvokerState,
    /// 施法灾厄村民（唤魔者 / 幻术师）的施法计时与当前法术，见
    /// [`spellcaster::SpellcasterState`]。
    ///
    /// The spellcaster's casting timer and current spell, see
    /// [`spellcaster::SpellcasterState`].
    pub spellcaster: spellcaster::SpellcasterState,
    /// 恼鬼的飞行、有限生命与主人，见 [`vex::VexState`]。
    ///
    /// The vex's flight, limited life and owner, see [`vex::VexState`].
    pub vex: vex::VexState,
    /// 幻术师的施法状态（复用 `spellcaster`），另见 [`illusioner::IllusionerState`]。
    ///
    /// The illusioner's casting state (shared with `spellcaster`), see
    /// [`illusioner::IllusionerState`].
    pub illusioner: illusioner::IllusionerState,
    /// `PatrollingMonster` / `Raider` 的字段，女巫和掠夺者共用，见 [`raider::Raider`]。
    ///
    /// The `PatrollingMonster` / `Raider` fields shared by witches and pillagers, see
    /// [`raider::Raider`].
    pub raider: raider::Raider,
    /// 弩的使用状态和 `Pillager.IS_CHARGING_CROSSBOW`，见 [`crossbow::CrossbowUse`]。
    ///
    /// The crossbow use state and `Pillager.IS_CHARGING_CROSSBOW`, see
    /// [`crossbow::CrossbowUse`].
    pub crossbow: crossbow::CrossbowUse,
    /// 掠夺者的背包，见 [`pillager::Pillager`]。
    ///
    /// The pillager's inventory, see [`pillager::Pillager`].
    pub pillager: pillager::Pillager,
    /// 史莱姆的大小和移动控制，见 [`slime::CubeState`]。
    ///
    /// The slime size and move control, see [`slime::CubeState`].
    pub cube: slime::CubeState,
    /// 哞菇的品种、存着的迷之炖菜效果和上一道闪电。
    ///
    /// The mooshroom type, its stored stew effects and the last lightning bolt.
    pub mooshroom: mooshroom::Mooshroom,
    /// 北极熊的站立标志和吼叫冷却。
    ///
    /// The polar bear standing flag and growl cooldown.
    pub polar_bear: polar_bear::PolarBear,
    /// 熊猫的基因、旗帜位和计数器。
    ///
    /// The panda's genes, flags and counters.
    pub panda: panda::Panda,
    /// `Entity.isSprinting()`：共享标志第 3 位，同时在 `MOVEMENT_SPEED` 上挂 0.3F 临时加成。
    ///
    /// `Entity.isSprinting()`: shared flag 3, paired with the 0.3F transient speed modifier.
    pub sprinting: bool,
    /// 豹猫的信任标志和潜行姿势。
    ///
    /// The ocelot's trusting flag and crouching pose.
    pub ocelot: ocelot::Ocelot,
    /// 猫的花色、叫声变体、项圈颜色、躺卧和潜行状态。
    ///
    /// The cat's coat/sound variants, collar colour, lying and crouching state.
    pub cat: cat::Cat,
    /// 鹦鹉的品种和扇翅状态。
    ///
    /// The parrot's variant and flapping state.
    pub parrot: parrot::Parrot,
    /// 中立生物的持久愤怒（`NeutralMob`），北极熊在用。
    ///
    /// Persistent anger of neutral mobs (`NeutralMob`); polar bears use it.
    pub anger: neutral::Anger,
    pub(crate) anger_read: Option<Box<neutral::AngerRead>>,
    /// 僵尸猪灵的两个计时：第一声生气叫声和下一次叫同伴。相对刻数，不存档。
    ///
    /// The zombified piglin's two countdowns: the first angry sound and the next alert.
    /// Relative ticks, not saved.
    pub zombified_piglin: zombified_piglin::ZombifiedPiglinState,
    /// 苦力怕的膨胀、引信、带电和点燃状态；别的生物恒为缺省值。全是相对计数，随实体行搬岛。
    ///
    /// Creeper swell, fuse, powered and ignited state; default for other mobs. Relative
    /// counters only, so it moves with the entity row between islands.
    pub creeper: creeper::CreeperState,
    /// 蜘蛛的 `DATA_FLAGS_ID` 第 0 位（`isClimbing`）；别的生物恒为缺省值。
    ///
    /// Bit 0 of the spider's `DATA_FLAGS_ID` (`isClimbing`); default for other mobs.
    pub spider: spider::SpiderState,
    pub(crate) enderman: enderman::EndermanState,
    /// 鱿鱼 / 发光鱿鱼的专属状态，别的生物恒为缺省值。
    ///
    /// Squid and glow squid state; default for every other mob.
    pub squid: squid::SquidState,
    /// 铁傀儡的 `playerCreated` 标志和挥手动画计时。
    pub iron_golem: iron_golem::IronGolem,
    /// 雪傀儡的南瓜标志。
    pub snow_golem: snow_golem::SnowGolem,
    /// 村民的品种 / 职业 / 等级、补货时刻和原样的交易 / 背包数据。
    ///
    /// The villager's kind / profession / level, restock times and the verbatim
    /// offers / inventory data.
    pub villager: villager::Villager,
    /// 僵尸村民的治疗倒计时和转化发起者。
    ///
    /// The zombie villager cure timer and the player who started it.
    pub zombie_villager: zombie_villager::ZombieVillagerState,
    /// 铜傀儡的氧化等级、状态、氧化计时和开箱位置；别的生物恒为缺省值。
    ///
    /// The copper golem's oxidation stage, state, weathering clock and opened chest;
    /// defaults for other mobs.
    pub copper_golem: copper_golem::CopperGolem,
    /// 蝙蝠的标志字节和飞行目标；别的生物是缺省值。
    ///
    /// The bat flag byte and flight target; default for every other mob.
    pub bat: bat::BatState,
    /// 幻翼的大小、目标点、锚点、攻击阶段和移动控制的速度；别的生物是缺省值。
    ///
    /// The phantom size, target point, anchor, attack phase and move-control speed;
    /// default for every other mob.
    pub phantom: phantom::PhantomState,
    /// 末影螨的 `Lifetime`；别的生物恒为 0。
    ///
    /// The endermite's `Lifetime`; zero for every other mob.
    pub endermite: endermite::EndermiteState,
    /// 海龟的专属状态，别的生物恒为缺省值。
    ///
    /// Turtle state; default for every other mob.
    pub turtle: turtle::TurtleState,
    /// 鱼的专属状态，别的生物恒为缺省值。
    ///
    /// Fish state; default for every other mob.
    pub fish: fish::FishState,
    /// 海豚的专属状态，别的生物恒为缺省值。
    ///
    /// Dolphin state; default for every other mob.
    pub dolphin: dolphin::DolphinState,
    /// 美西螈的专属状态，别的生物恒为缺省值。
    ///
    /// Axolotl state; default for every other mob.
    pub axolotl: axolotl::AxolotlState,
    /// 守卫者 / 远古守卫者的专属状态，别的生物恒为缺省值。
    ///
    /// Guardian / elder guardian state; default for every other mob.
    pub guardian: guardian::GuardianState,
    /// 硫磺方块怪的原型派生值、吞下的方块和导火索；别的生物是缺省值。
    ///
    /// Sulfur-cube archetype values, swallowed block and fuse; default elsewhere.
    pub sulfur_cube: sulfur_cube::SulfurCubeState,
    /// 嘎枝的四个同步元数据；别的生物是缺省值。
    pub creaking: creaking::CreakingState,
    /// 鹦鹉螺的冲刺状态与僵尸鹦鹉螺的变种；别的生物恒为缺省值。
    ///
    /// Nautilus dash state and zombie-nautilus variant; default for other mobs.
    pub nautilus: nautilus::NautilusState,
    /// 这一刻要广播的实体事件（受伤、死亡），游戏层同步时取走。
    pub events: Vec<MobEvent>,
    /// `Entity.needsSync`：这一刻 `jumpFromGround` 跳过，移动包要带上速度。
    ///
    /// `Entity.needsSync`: `jumpFromGround` fired this tick, so the move packets carry velocity.
    pub needs_sync: bool,
    /// 上一次同步之后被击退过（`LivingEntity.knockback` 里的 `needsSync = true`）。受伤常常
    /// 发生在生物自己的一刻之外，由接下来的生物刻或跟踪同步先到者消费。不存档。
    ///
    /// Knocked back since the last sync (`needsSync = true` in `LivingEntity.knockback`).
    /// Consumed by the next mob tick or tracking pass, whichever comes first. Not saved.
    pub knockback_sync: bool,
    /// `hurtMarked`：速度要强制同步一次。
    pub hurt_marked: bool,
    /// 目标选择器跑完后在同一刻处理的繁殖对象。
    /// Breeding partner to process after the goal selector in this tick.
    pub pending_breed: Option<EntityUid>,
    /// 这一刻刚被 `ejectPassengers` 甩下来的乘客，供同一刻的 `push_entities` 跳过
    /// （官方甩人时同步把骑手挪到载具旁边，Bamboo 的 `riding::tick` 在实体阶段后才挪）。
    ///
    /// A passenger ejected this tick, skipped by `push_entities` in the same tick
    /// (vanilla moves the rider off the mount synchronously; Bamboo does it in `riding::tick`).
    pub(super) ejected_passenger: Option<EntityUid>,
    /// 这一刻已经处理过几次推挤，以及计数属于哪一刻。`max_entity_collisions`
    /// 打开时才有用；刻号不同就把计数当作 0，不用每刻扫表清零。
    /// 不存档、不同步。
    ///
    /// Pushes handled this tick and the tick the count belongs to. A count
    /// from an older tick reads as zero, so no per-tick store scan is needed.
    /// Not saved or synced.
    pub(super) push_count: (i64, usize),
    /// 三档降频的「上次运行时刻」和唤醒有效期。开关关着时不参与任何判断，
    /// 不存档、不同步；绝对刻号是岛时钟，拆岛平移跟着实体走。
    pub throttle: throttle::MobThrottle,
    pub equine: Option<Box<equine::EquineState>>,
    /// 骷髅马自己的陷阱状态。
    pub skeleton_horse: Option<Box<skeleton_horse::SkeletonHorseState>>,
    /// 跑大脑的生物（犰狳）的 `Brain`；用目标选择器的生物是 `None`。
    ///
    /// The `Brain` of brain-driven mobs (armadillos); `None` for goal-driven mobs.
    pub brain: Option<Box<brain::Brain>>,
    /// 犰狳的状态机和掉鳞甲计时。
    ///
    /// The armadillo state machine and scute timer.
    pub armadillo: armadillo::Armadillo,
    /// 山羊的同步数据和长跳姿势。
    ///
    /// The goat synced data and long-jump pose.
    pub goat: goat::Goat,
    /// 青蛙的品种、姿势和伸舌头的目标。
    ///
    /// The frog's variant, pose and tongue target.
    pub frog: frog::Frog,
    /// 嗅探兽的状态机和掉种子时刻；别的生物是缺省值。
    ///
    /// The sniffer's state machine and drop-seed tick; default for other mobs.
    pub sniffer: sniffer::Sniffer,
    /// 旋风人的姿态；别的生物是缺省值。
    ///
    /// The breeze's pose; default for other mobs.
    pub breeze: breeze::Breeze,
    /// 快乐恶魂的悬停超时、牵引者计时和两项同步布尔；别的生物是缺省值。
    /// The happy ghast's hover timeout, holder timer and two synced booleans;
    /// default for other mobs.
    pub happy_ghast: happy_ghast::HappyGhastState,
    /// 流浪商人的专属状态（交易层共用 [`Self::villager`]）。
    /// Wandering-trader-specific state (the trading layer is shared with `villager`).
    pub wandering_trader: wandering_trader::WanderingTrader,
    /// 行商羊驼的专属状态。
    /// Trader-llama-specific state.
    pub trader_llama: trader_llama::TraderLlama,
    /// 凋灵的专属状态：三个头的朝向、更新计时和 Boss 血条运行时状态。
    /// Wither-only state: the three heads' rotations, update timers and the boss-bar
    /// runtime state.
    pub wither: wither::Wither,
    /// 末影龙的阶段编号和两个存档字段（龙战第 1 期的占位）。别的生物不用。
    ///
    /// The ender dragon's phase id and two saved fields (the dragon fight phase 1
    /// placeholder). Unused by other mobs.
    pub dragon: ender_dragon::DragonState,
    /// 疣猪兽 / 僵尸疣猪兽的专属状态（攻击动画、在主世界的刻数、免疫僵尸化、不可猎杀）。
    ///
    /// Hoglin / zoglin state (attack animation, time in the overworld, zombification
    /// immunity, cannot-be-hunted).
    pub hoglin: hoglin::Hoglin,
    /// 烈焰人的悬浮高度差和蓄力位，见 [`blaze::BlazeState`]；别的生物是缺省值。
    ///
    /// The blaze's hover offset and charged bit, see [`blaze::BlazeState`]; default for
    /// other mobs.
    pub blaze: blaze::BlazeState,
    /// 恶魂的蓄力、爆炸威力和移动控制计数，见 [`ghast::GhastState`]；别的生物是缺省值。
    ///
    /// The ghast's charge, explosion power and move-control counter, see
    /// [`ghast::GhastState`]; default for other mobs.
    pub ghast: ghast::GhastState,
    /// 潜影贝的专属状态：贴面、开合、颜色和开合插值。
    ///
    /// Shulker-only state: attached face, lid, colour and the lid interpolation.
    pub shulker: shulker::Shulker,
    /// 骆驼的姿势状态机同步值和冲刺计时。
    ///
    /// The camel's pose state machine synced values and dash timer.
    pub camel: camel::Camel,
    /// 蜜蜂的元数据字节、巢 / 花位置和授粉状态；别的生物是缺省值。
    pub bee: bee::Bee,
    /// `Tadpole.age`：到 24000 变成青蛙。蝌蚪不是 `AgeableMob`，和 `age` 是两回事。
    ///
    /// `Tadpole.age`: a frog at 24000. Tadpoles are not `AgeableMob`s, so this is
    /// separate from `age`.
    pub tadpole_age: i32,
    /// 监守者的愤怒管理、振动监听者、姿态和客户端愤怒等级；别的生物是缺省值。
    ///
    /// The warden's anger management, vibration listener, pose and client anger
    /// level; default for every other mob.
    pub warden: warden::Warden,
    /// 悦灵自己的状态：背包、跳舞 / 复制冷却、唱片机位置；别的生物是缺省值。
    pub allay: allay::Allay,
    /// 猪灵一系的状态：转化计时、跳舞、背包；别的生物是缺省值。
    ///
    /// The piglin family's state: conversion timer, dancing and inventory; default
    /// for every other mob.
    pub piglin: piglin::PiglinState,
    /// 实体自带的游戏事件监听者（监守者、悦灵）；别的生物是 `None`。
    ///
    /// The mob's own game-event listener (wardens and allays); `None` otherwise.
    pub entity_listener: Option<crate::game_event::dispatch::EntityListener>,
    /// `LivingEntity.discardFriction`：长跳途中 `travelInAir` 不乘摩擦。
    ///
    /// `LivingEntity.discardFriction`: `travelInAir` skips friction during a long jump.
    pub discard_friction: bool,
    /// 盔甲架的专属状态；别的生物恒为缺省值。
    ///
    /// The armour stand's own state; default for every other mob.
    pub armor_stand: armor_stand::ArmorStand,
    /// 人偶共享的外观快照。 / Shared mannequin appearance snapshot.
    pub mannequin: Option<std::sync::Arc<mannequin::Mannequin>>,
}

/// 要发给客户端的一次生物事件。
#[derive(Debug, Clone, PartialEq)]
pub enum MobEvent {
    /// 已通过动画间隔检查的挥手，包内保留组件的原时长。
    /// An accepted swing, with the original component duration on the wire.
    Swing {
        hand: mc_bamboo_core::Hand,
        animation: mc_bamboo_protocol::packet::play::SwingAnimationType,
        duration: i32,
    },
    /// 有主人的可驯服动物死亡，交给游戏层生成死亡消息。
    /// An owned tame animal died; the game layer renders its death message.
    OwnerDeathMessage(Box<tame::combat::Death>),
    /// `LivingEntity.handleEquipmentChanges`：`sendToTrackingPlayers` 一个 `set_equipment`，
    /// 变了的槽按 ordinal。
    Equipment(
        Vec<(
            mc_bamboo_protocol::packet::play::EquipmentSlot,
            mc_bamboo_protocol::item::ItemStack,
        )>,
    ),
    /// 拴绳关系变了：`sendToTrackingPlayers` 一个 `set_entity_link`。`holder` 为空表示解开。
    ///
    /// The leash link changed: broadcast one `set_entity_link`; `None` detaches.
    LeashLink { holder: Option<EntityUid> },
    /// 别的 `broadcastEntityEvent`：装备坏掉（47–52）、主副手互换（55）。
    EntityEvent { event: u8 },
    /// `broadcastDamageEvent`：受了一次完整的伤害。
    Damage {
        kind: DamageKind,
        attacker: Option<EntityUid>,
        direct: Option<EntityUid>,
    },
    /// `broadcastEntityEvent(this, 3)`：死亡。
    Death,
    /// `broadcastEntityEvent(this, 60)`：死亡动画结束，冒烟。
    Poof,
    /// `broadcastEntityEvent(this, 18)`：开始求爱 / 繁殖时的爱心。
    Hearts,
    /// `TamableAnimal.tame` / `AbstractHorse.tameWithName`：这次驯服归这名玩家。
    /// 不是网络包，游戏层用它触发 `TAME_ANIMAL` 进度。
    ///
    /// `TamableAnimal.tame` / `AbstractHorse.tameWithName` credited this player.
    /// Not a packet; the game layer turns it into a `TAME_ANIMAL` trigger.
    Tamed { player: [u8; 16] },
    /// `ZombieVillager.finishConversion`：治疗者 UUID 给 `CURED_ZOMBIE_VILLAGER`
    /// 进度触发器（声望在转化落地时已经记进新村民的八卦）。不是网络包。
    ///
    /// `ZombieVillager.finishConversion`: the healer's UUID feeds the
    /// `CURED_ZOMBIE_VILLAGER` trigger (the reputation was already written into the new
    /// villager's gossip when the conversion landed). Not a packet.
    CuredZombieVillager { player: [u8; 16] },
    /// `Villager.updateSpecialPrices` 在交易中改了价格：游戏层给这名玩家的交易界面
    /// `updateSellItem` 并重发 `merchant_offers`。不是网络包。
    ///
    /// `Villager.updateSpecialPrices` repriced while trading: the game layer runs
    /// `updateSellItem` on this player's merchant screen and resends `merchant_offers`.
    /// Not a packet.
    MerchantOffersChanged { player: i32 },
    /// `Player.playSound(COW_MILK, 1, 1)`：音源是玩家，不是中立生物。
    MilkSound { position: Vec3 },
    /// `ServerLevel.sendParticles`：一个粒子包，发给 32 格内的玩家（按玩家所在方块的中心算）。
    ///
    /// `ServerLevel.sendParticles`: one particle packet for players within 32 blocks,
    /// measured from the centre of the player's block.
    Particles {
        particle: i32,
        /// 粒子参数：`ItemParticleOption` 是物品注册表 ID，`BlockParticleOption` 是
        /// 方块状态 ID；简单粒子是 `None`。物品粒子按 `ItemStackTemplate.STREAM_CODEC`
        /// 追加数量 1 和空组件补丁，方块粒子只写这一个状态 ID。
        ///
        /// Particle argument: the item registry id for `ItemParticleOption`, the
        /// block-state id for `BlockParticleOption`; `None` for simple particles.
        /// Item particles append count 1 and an empty patch; block particles write
        /// only this state id.
        item: Option<i32>,
        position: Vec3,
        offset: Vec3,
        speed: f32,
        count: i32,
    },
    /// 三个轴各带速度、`ALTERNATIVE_WITH_SPEED` 随机化的粒子：
    /// `sendParticles(particle, x, y, z, count, dx, dy, dz, xSpeed, ySpeed, zSpeed,
    /// ALTERNATIVE_WITH_SPEED)`。`spell` 是 `SpellParticleOption` 的颜色和强度，简单粒子为
    /// `None`。
    ///
    /// A particle with per-axis speeds and `ALTERNATIVE_WITH_SPEED` randomization. `spell` is
    /// the colour and power of a `SpellParticleOption`; `None` for simple particles.
    AlternativeParticles {
        particle: i32,
        spell: Option<(i32, f32)>,
        position: Vec3,
        offset: Vec3,
        speed: [f32; 3],
        count: i32,
    },
    /// 细雪里的雪花粒子（`PowderSnowBlock.entityInside`），发给所在方块中心离粒子不到 32 格的
    /// 玩家。
    ///
    /// A snowflake in powder snow (`PowderSnowBlock.entityInside`), for players whose block
    /// centre is within 32 blocks.
    Snowflake(crate::entity::powder_snow::Snowflake),
    /// `Level.playSound(except, entity, ...)`：由世界播放、跟随实体的声音，不受实体静音标志
    /// 影响。位置只决定听距，客户端按实体编号播放。
    /// A world sound attached to an entity, independent of the silent flag. The position
    /// determines the audience. Clients follow the entity by id.
    EntitySound(crate::level::EntitySound),
    /// 玩家音源（`SoundSource.PLAYERS`）的坐标音效。
    ///
    /// A positional sound in the player category.
    PlayerSound { sound: &'static str, position: Vec3 },
    /// 同上，但带音量：弩的装填音效是 `SoundSource.PLAYERS`、音量 0.5。
    ///
    /// As above with a volume: crossbow loading sounds use `SoundSource.PLAYERS` at 0.5.
    PlayerSoundAt {
        sound: &'static str,
        position: Vec3,
        volume: f32,
    },
    /// `Entity.playSound`：在实体当时的位置放一个音效（已经排除了静音的情况）。
    ///
    /// `Entity.playSound` at the entity's position at the time (silent mobs excluded).
    Sound {
        sound: &'static str,
        volume: f32,
        pitch: f32,
        position: Vec3,
        /// `Monster.getSoundSource()` 是 HOSTILE，牛是 NEUTRAL。
        hostile: bool,
        seed: Option<i64>,
    },
    /// 不在注册表里的内联音效（`SoundEvent.createVariableRangeEvent` /
    /// `createFixedRangeEvent`），比如自定义可消耗物品的吃喝声和 `play_sound`。
    ///
    /// An inline sound event outside the registry (`SoundEvent.createVariableRangeEvent` /
    /// `createFixedRangeEvent`), such as a custom consumable's eating sound and `play_sound`.
    InlineSound {
        location: String,
        /// `fixed_range`：有值时只有这个距离内听得见。 / Audible only within it when set.
        fixed_range: Option<f32>,
        volume: f32,
        pitch: f32,
        position: Vec3,
        hostile: bool,
    },
}

impl MobEvent {
    /// 当成「某处的一个音效」看时的内容：位置音效和挂在实体上的音效都算，供只看声音本身的
    /// 对拍和重放用。
    ///
    /// The event seen as "a sound somewhere": both positioned and entity-attached sounds,
    /// for oracles and replays that only look at the sound itself.
    pub fn heard(
        &self,
    ) -> Option<(
        &'static str,
        mc_bamboo_data::sounds::SoundSource,
        Vec3,
        f32,
        f32,
    )> {
        use mc_bamboo_data::sounds;
        match *self {
            Self::Sound {
                sound,
                volume,
                pitch,
                position,
                hostile,
                ..
            } => Some((
                sound,
                if hostile {
                    sounds::HOSTILE
                } else {
                    sounds::NEUTRAL
                },
                position,
                volume,
                pitch,
            )),
            Self::EntitySound(event) => Some((
                sounds::SOUND_EVENTS.get(event.sound as usize)?.name,
                event.source,
                event.origin,
                event.volume,
                event.pitch,
            )),
            _ => None,
        }
    }
}

impl Mob {
    /// Change the goal selector's target. External callers must use EntityStore::with_mut
    /// on the owning island so the acting entity and veto hooks are bound for this call.
    pub fn set_attack_target(&mut self, proposed: Option<EntityUid>) -> bool {
        if !crate::entity::hooks::active(crate::entity::hooks::TARGET)
            || !crate::entity::hooks::rejects_target(self.target, proposed)
        {
            self.target = proposed;
            return true;
        }
        false
    }

    /// `EntityType.create`：构造函数链。随机数（UUID 两个 `nextLong`、`yRot` 一个
    /// `nextFloat`）由调用方在实体拿到 ID 之后取，见 [`super::Entity::cow`]。
    pub fn cow() -> Self {
        Self::new(MobType::Cow)
    }

    /// 这种生物的 `AttributeSupplier`（`EntityType` 注册时的 `createAttributes()`）：新建实体的
    /// 属性表，也是 `/attribute ... base reset` 回到的缺省基础值。
    ///
    /// This mob type's `AttributeSupplier` (`createAttributes()` registered with the
    /// `EntityType`): the attribute table of a new entity, and the default bases
    /// `/attribute ... base reset` returns to.
    pub fn default_attributes(mob_type: MobType) -> Attributes {
        match mob_type {
            MobType::Cow | MobType::Mooshroom => Attributes::cow(),
            MobType::Rabbit => rabbit::attributes(),
            MobType::Fox => fox::attributes(),
            MobType::Wolf => wolf::attributes(),
            MobType::Pig => pig::attributes(),
            MobType::Sheep => sheep::attributes(),
            MobType::Chicken => chicken::attributes(),
            MobType::Skeleton | MobType::Stray | MobType::WitherSkeleton => Attributes::skeleton(),
            MobType::Bogged => bogged::attributes(),
            MobType::Parched => parched::attributes(),
            MobType::Slime => slime::attributes(),
            MobType::MagmaCube => slime::magma_attributes(),
            MobType::PolarBear => polar_bear::attributes(),
            MobType::Panda => panda::attributes(),
            MobType::Ocelot => ocelot::attributes(),
            MobType::Cat => cat::attributes(),
            MobType::Parrot => parrot::attributes(),
            MobType::Squid | MobType::GlowSquid => squid::attributes(),
            MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish => {
                fish::attributes()
            }
            MobType::Turtle => turtle::attributes(),
            MobType::Dolphin => dolphin::attributes(),
            MobType::Axolotl => axolotl::attributes(),
            MobType::Creeper => creeper::attributes(),
            MobType::Enderman => enderman::attributes(),
            MobType::Spider => spider::attributes(MobType::Spider),
            MobType::CaveSpider => spider::attributes(MobType::CaveSpider),
            MobType::Zombie | MobType::Husk | MobType::ZombieVillager => Attributes::zombie(),
            MobType::ZombifiedPiglin => zombified_piglin::attributes(),
            MobType::Drowned => drowned::attributes(),
            MobType::Witch => witch::attributes(),
            MobType::Pillager => pillager::attributes(),
            MobType::Armadillo => armadillo::attributes(),
            MobType::Goat => goat::attributes(),
            MobType::Frog => frog::attributes(),
            MobType::Tadpole => tadpole::attributes(),
            MobType::Bat => bat::attributes(),
            MobType::Phantom => phantom::attributes(),
            MobType::Camel | MobType::CamelHusk => camel::attributes(),
            MobType::SkeletonHorse => skeleton_horse::skeleton_attributes(),
            MobType::ZombieHorse => skeleton_horse::zombie_attributes(),
            MobType::Bee => bee::attributes(),
            MobType::IronGolem => iron_golem::attributes(),
            MobType::SnowGolem => snow_golem::attributes(),
            MobType::Silverfish => silverfish::attributes(),
            MobType::Endermite => endermite::attributes(),
            MobType::Villager => Attributes::villager(),
            // `DefaultAttributes` 里 `WANDERING_TRADER` 注册的是 `Mob.createMobAttributes()`
            // （移动速度 0.7、跟随距离 16），不是 `Villager.createAttributes()`（0.5 / 48）。
            // `DefaultAttributes` maps `WANDERING_TRADER` to `Mob.createMobAttributes()`
            // (movement speed 0.7, follow range 16), not `Villager.createAttributes()`.
            MobType::WanderingTrader => Attributes::mob(),
            MobType::Guardian => guardian::attributes(false),
            MobType::ElderGuardian => guardian::attributes(true),
            MobType::SulfurCube => sulfur_cube::attributes(),
            MobType::Creaking => creaking::attributes(),
            MobType::Nautilus | MobType::ZombieNautilus => nautilus::attributes(mob_type),
            MobType::CopperGolem => copper_golem::attributes(),
            MobType::Warden => warden::attributes(),

            MobType::Sniffer => sniffer::attributes(),
            MobType::Breeze => breeze::attributes(),
            MobType::HappyGhast => happy_ghast::attributes(),
            MobType::Vindicator => vindicator::attributes(),
            MobType::Ravager => ravager::attributes(),
            MobType::Evoker => evoker::attributes(),
            MobType::Vex => vex::attributes(),
            MobType::Illusioner => illusioner::attributes(),
            MobType::Allay => allay::attributes(),
            MobType::Piglin | MobType::PiglinBrute => piglin::attributes(mob_type),
            MobType::ArmorStand => Attributes::armor_stand(),
            MobType::Mannequin => Attributes::living(),
            MobType::Giant => {
                use mc_bamboo_data::registries::attribute;
                let mut table = Attributes::monster();
                table.set_base(attribute::MAX_HEALTH, 100.0);
                table.set_base(attribute::MOVEMENT_SPEED, 0.5);
                table.set_base(attribute::ATTACK_DAMAGE, 50.0);
                table.set_base(attribute::CAMERA_DISTANCE, 16.0);
                table
            }
            MobType::Wither => wither::attributes(),
            MobType::EnderDragon => ender_dragon::attributes(),
            MobType::Hoglin | MobType::Zoglin => hoglin::attributes(),
            MobType::Blaze => blaze::attributes(),
            MobType::Ghast => ghast::attributes(),
            MobType::Strider => strider::attributes(),
            MobType::Shulker => shulker::attributes(),
            kind => equine::attributes(kind),
        }
    }

    /// 按类型构造。牛的属性/目标/导航一条不改，其它类型只换这三张表。
    pub fn new(mob_type: MobType) -> Self {
        let attributes = Self::default_attributes(mob_type);
        let follow_range = attributes.base(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
        let mut navigation = Navigation::new(follow_range);
        if mob_type == MobType::Drowned {
            // `Drowned.createNavigation` 给的是 `AmphibiousPathNavigation`：恒可重算路径、
            // 水里也走、水里贴墙算水边，陆地和水边更贵（代价在 `Mob::malus`）。
            //
            // `Drowned.createNavigation` builds an `AmphibiousPathNavigation`: paths may
            // always be recomputed, it walks in water, water against a wall is a water
            // border, and land costs more (the maluses live in `Mob::malus`).
            navigation.flags.amphibious = true;
        }
        // `Llama` / `TraderLlama` 构造函数：`setRequiredPathLength(40.0F)`。
        // The `Llama` / `TraderLlama` constructor sets the required path length to 40.
        if matches!(mob_type, MobType::Llama | MobType::TraderLlama) {
            navigation.required_path_length = 40.0;
            navigation.update_max_visited_nodes(follow_range);
        }
        if mob_type.climbs_walls() {
            // `Spider.createNavigation` 用 `WallClimberNavigation`。
            // `Spider.createNavigation` builds a `WallClimberNavigation`.
            navigation.wall_climber = true;
        }
        if mob_type == MobType::Villager {
            // `Villager` 构造函数：能开门、能浮水、要求路径长度 48，并能捡东西。
            //
            // The `Villager` constructor: doors, floating, required path length 48
            // and loot pickup.
            navigation.flags.can_open_doors = true;
            navigation.flags.can_float = true;
            navigation.required_path_length = 48.0;
            navigation.update_max_visited_nodes(follow_range);
        }
        if mob_type == MobType::HappyGhast {
            // `HappyGhast` 构造时是成年 `GhastMoveControl`；`setBaby(true)` 之后
            // `ageBoundaryReached` 会换成 `BabyFlyingPathNavigation`。这里只放
            // 成年那份（普通地面寻路，不开门也不浮水）。
            // Vanilla constructs an adult with the ghast control; `setBaby(true)`
            // switches to `BabyFlyingPathNavigation` on the age boundary.
            navigation.flags.can_open_doors = false;
            navigation.flags.can_float = false;
            navigation.required_path_length = 16.0;
        }
        if mob_type == MobType::CopperGolem {
            // `CopperGolem` 构造函数：能开门、要求路径长度 48。
            // The `CopperGolem` constructor: doors and required path length 48.
            navigation.flags.can_open_doors = true;
            navigation.required_path_length = 48.0;
            navigation.update_max_visited_nodes(follow_range);
        }
        if mob_type == MobType::Wither {
            // `WitherBoss.createNavigation`：`FlyingPathNavigation`，不开门但能浮水。
            // `WitherBoss.createNavigation`: a `FlyingPathNavigation` that floats
            // but does not open doors.
            navigation.flags.can_open_doors = false;
            navigation.flags.can_float = true;
            navigation.flags.fly = true;
        }
        let goals = match mob_type {
            MobType::Cow | MobType::Mooshroom => GoalSelector::cow(&mut navigation),
            MobType::Rabbit => rabbit::goals(&mut navigation),
            MobType::Fox => fox::goals(&mut navigation, 0),
            MobType::Wolf => wolf::goals(&mut navigation),
            MobType::Pig => pig::goals(&mut navigation),
            MobType::Sheep => sheep::goals(&mut navigation),
            MobType::Chicken => chicken::goals(&mut navigation),
            MobType::Skeleton
            | MobType::Stray
            | MobType::Bogged
            | MobType::Parched
            | MobType::WitherSkeleton => GoalSelector::skeleton(),
            MobType::Slime | MobType::MagmaCube => slime::goals(&mut navigation),
            MobType::SulfurCube => sulfur_cube::goals(&mut navigation),
            MobType::PolarBear => polar_bear::goals(&mut navigation),
            MobType::Panda => panda::goals(&mut navigation),
            MobType::Ocelot => ocelot::goals(&mut navigation),
            MobType::Cat => cat::goals(&mut navigation),
            MobType::Parrot => parrot::goals(&mut navigation),
            MobType::Squid | MobType::GlowSquid => squid::goals(),
            MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish => {
                fish::goals(mob_type)
            }
            MobType::Turtle => turtle::goals(&mut navigation),
            MobType::Dolphin => dolphin::goals(),
            MobType::Axolotl => axolotl::goals(),
            MobType::Creeper => creeper::goals(&mut navigation),
            MobType::Enderman => enderman::goals(&mut navigation),
            MobType::Spider | MobType::CaveSpider => spider::goals(&mut navigation),
            MobType::Zombie | MobType::Husk | MobType::ZombieVillager => {
                GoalSelector::zombie(&mut navigation)
            }
            MobType::ZombifiedPiglin => zombified_piglin::goals(),
            MobType::Drowned => drowned::goals(&mut navigation),
            MobType::Witch => witch::goals(&mut navigation),
            MobType::Pillager => pillager::goals(&mut navigation),
            MobType::Vindicator => vindicator::goals(&mut navigation),
            MobType::Ravager => ravager::goals(&mut navigation),
            MobType::Evoker => evoker::goals(&mut navigation),
            MobType::Vex => vex::goals(&mut navigation),
            MobType::Illusioner => illusioner::goals(&mut navigation),
            // 蝙蝠和骆驼没有覆写 `registerGoals`：两个选择器都是空的（骆驼不要 `equine::goals`）。
            // Bats and camels do not override `registerGoals`: both selectors stay empty
            // (no `equine::goals` for camels).
            MobType::Armadillo
            | MobType::Goat
            | MobType::Frog
            | MobType::Bat
            | MobType::Camel
            | MobType::CamelHusk
            | MobType::Villager
            | MobType::Nautilus
            | MobType::ZombieNautilus
            | MobType::Creaking
            | MobType::Sniffer
            | MobType::Breeze => GoalSelector::default(),
            // 成年快乐恶魂的 `registerGoals` 只在 `adultGhastSetup` 里跑；
            // 构造出来后 `setBaby(true)` 会走 `babyGhastSetup` 把目标全清掉，
            // 所以这里（等价构造后尚未跨年龄边界）保持空表。
            // An adult's `registerGoals` only runs from `adultGhastSetup`;
            // `setBaby(true)` runs `babyGhastSetup` and clears them, so the
            // constructor-equivalent table here stays empty.
            MobType::HappyGhast | MobType::CopperGolem => GoalSelector::default(),
            // 蝌蚪没有覆盖 `AbstractFish.registerGoals`，鱼的目标和大脑一起跑。
            // Tadpoles do not override `AbstractFish.registerGoals`: the fish goals run
            // alongside the brain.
            MobType::Tadpole => fish::goals(mob_type),
            MobType::Phantom => phantom::goals(),
            MobType::ZombieHorse => equine::goals(mob_type, &mut navigation),
            MobType::SkeletonHorse => {
                // `AbstractHorse.registerGoals` 的公共表 + `SkeletonHorse.addBehaviourGoals` 空覆写；
                // `setTrap` 再把 `SkeletonTrapGoal` 挂上。
                let mut goals = equine::goals(MobType::SkeletonHorse, &mut navigation);
                goals.goals.push(goals::WrappedGoal {
                    priority: 1,
                    running: false,
                    goal: goals::Goal::SkeletonTrap,
                });
                goals
            }
            MobType::Bee => bee_goals::goals(&mut navigation),
            MobType::IronGolem => iron_golem::goals(&mut navigation),
            MobType::SnowGolem => snow_golem::goals(&mut navigation),
            MobType::Silverfish => silverfish::goals(&mut navigation),
            MobType::Endermite => endermite::goals(&mut navigation),
            MobType::Guardian | MobType::ElderGuardian => guardian::goals(mob_type),
            // 监守者是脑驱动，没有 `registerGoals` 覆盖。
            // The warden is brain-driven and has no `registerGoals` override.
            MobType::Warden | MobType::Allay => GoalSelector::default(),
            MobType::Piglin | MobType::PiglinBrute => GoalSelector::default(),
            MobType::WanderingTrader => wandering_trader::goals(&mut navigation),
            MobType::TraderLlama => trader_llama::goals(&mut navigation),
            MobType::Wither => wither::goals(),
            MobType::Giant | MobType::EnderDragon | MobType::Mannequin => GoalSelector::default(),
            // 两种都跑大脑，没有覆写 `registerGoals`。
            // Both run a brain and do not override `registerGoals`.
            MobType::Hoglin | MobType::Zoglin => GoalSelector::default(),
            MobType::Blaze => blaze::goals(&mut navigation),
            MobType::Ghast => ghast::goals(&mut navigation),
            MobType::Strider => strider::goals(&mut navigation),
            MobType::Shulker => shulker::goals(),
            kind => equine::goals(kind, &mut navigation),
        };
        if fish::is_fish(mob_type) {
            // `WaterBoundPathNavigation.createPathFinder`：只有海豚允许跃出水面。
            // `WaterBoundPathNavigation.createPathFinder`: only dolphins may breach.
            navigation.flags.swim = Some(false);
        }
        if mob_type == MobType::Dolphin {
            // `WaterBoundPathNavigation(this, level)`，`allowBreaching = true`。
            // `WaterBoundPathNavigation(this, level)` with allowBreaching = true.
            navigation.flags.swim = Some(true);
        }
        if mob_type == MobType::Axolotl {
            // `AmphibiousPathNavigation(this, level)`。
            navigation.flags.amphibious = true;
        }
        if nautilus::is_nautilus(mob_type) {
            // `AbstractNautilus.createNavigation` = `WaterBoundPathNavigation`，
            // 两参数构造（`allowBreaching = false`）。
            //
            // `AbstractNautilus.createNavigation` builds a two-argument
            // `WaterBoundPathNavigation` with allowBreaching false.
            navigation.flags.swim = Some(false);
        }
        if guardian::is_guardian(mob_type) {
            // `Guardian.createNavigation` = `WaterBoundPathNavigation(this, level)`，
            // 两参数构造，`allowBreaching` 缺省为 false。
            // `Guardian.createNavigation` = `WaterBoundPathNavigation(this, level)`,
            // the two-argument constructor, so `allowBreaching` defaults to false.
            navigation.flags.swim = Some(false);
        }
        let target_goals = match mob_type {
            MobType::Cow
            | MobType::Mooshroom
            | MobType::Pig
            | MobType::Sheep
            | MobType::Chicken
            | MobType::Armadillo
            | MobType::Goat
            | MobType::Frog
            | MobType::Tadpole
            | MobType::Bat
            | MobType::Camel
            | MobType::CamelHusk
            | MobType::Nautilus
            | MobType::ZombieNautilus
            | MobType::Sniffer
            | MobType::Breeze => GoalSelector::default(),
            MobType::HappyGhast | MobType::CopperGolem => GoalSelector::default(),
            MobType::PolarBear => polar_bear::target_goals(),
            MobType::Panda => panda::target_goals(),
            MobType::Ocelot => ocelot::target_goals(),
            MobType::Cat => cat::target_goals(),
            MobType::Parrot => GoalSelector::default(),
            MobType::Fox => fox::target_goals(),
            MobType::Wolf => wolf::target_goals(),
            MobType::Rabbit
            | MobType::Squid
            | MobType::GlowSquid
            | MobType::Cod
            | MobType::Salmon
            | MobType::TropicalFish
            | MobType::Pufferfish
            | MobType::Axolotl => GoalSelector::default(),
            MobType::Dolphin => dolphin::target_goals(),
            MobType::Skeleton | MobType::Stray | MobType::Bogged | MobType::Parched => {
                GoalSelector::skeleton_targets()
            }
            // `WitherSkeleton.registerGoals` 先加 `(3, AbstractPiglin)` 再走 `super`。
            // `WitherSkeleton.registerGoals` adds `(3, AbstractPiglin)` before `super`.
            MobType::WitherSkeleton => {
                let mut targets = GoalSelector::skeleton_targets();
                targets.goals.insert(
                    0,
                    goals::WrappedGoal {
                        priority: 3,
                        running: false,
                        goal: goals::Goal::nearest_target(goals::TargetType::AbstractPiglin),
                    },
                );
                targets
            }
            MobType::Creeper => creeper::target_goals(),
            MobType::Enderman => enderman::target_goals(),
            MobType::Spider | MobType::CaveSpider => spider::target_goals(&mut navigation),
            MobType::Zombie | MobType::Husk | MobType::ZombieVillager => {
                GoalSelector::zombie_targets()
            }
            MobType::ZombifiedPiglin => zombified_piglin::targets(),
            MobType::Slime | MobType::MagmaCube => slime::targets(),
            MobType::SulfurCube | MobType::Creaking => GoalSelector::default(),
            MobType::Drowned => drowned::targets(),
            MobType::Witch => witch::targets(),
            MobType::Phantom => phantom::target_goals(),
            MobType::Bee => bee_goals::target_goals(),
            MobType::Pillager => pillager::targets(),
            MobType::Vindicator => vindicator::targets(),
            MobType::Ravager => ravager::targets(),
            MobType::Evoker => evoker::targets(),
            MobType::Vex => vex::targets(),
            MobType::Illusioner => illusioner::targets(),
            MobType::SkeletonHorse | MobType::ZombieHorse => GoalSelector::default(),
            MobType::IronGolem => iron_golem::target_goals(),
            MobType::SnowGolem => snow_golem::target_goals(),
            MobType::Silverfish => silverfish::targets(),
            MobType::Endermite => endermite::targets(),
            MobType::Guardian | MobType::ElderGuardian => guardian::target_goals(),
            MobType::Warden | MobType::Allay => GoalSelector::default(),
            MobType::Piglin | MobType::PiglinBrute => GoalSelector::default(),
            MobType::WanderingTrader => GoalSelector::default(),
            MobType::TraderLlama => trader_llama::targets(),
            MobType::Wither => wither::target_goals(),
            MobType::Giant | MobType::EnderDragon | MobType::Mannequin => GoalSelector::default(),
            MobType::Hoglin | MobType::Zoglin => GoalSelector::default(),
            MobType::Blaze => blaze::targets(),
            MobType::Ghast => ghast::targets(),
            MobType::Strider => GoalSelector::default(),
            MobType::Shulker => shulker::target_goals(),
            kind => equine::targets(kind),
        };
        let health = attributes.value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32;
        let mut mob = Self {
            mob_type,
            x_rot: 0.0,
            y_rot_o: 0.0,
            x_rot_o: 0.0,
            eye_height: mob_type.dimensions(false).2,
            invulnerable_time: 0,
            minor_horizontal_collision: false,
            fluid_trackers: Vec::new(),
            was_eye_in_water: false,
            in_powder_snow: false,
            was_in_powder_snow: false,
            ticks_frozen: 0,
            air_supply: mob_type.max_air_supply(),
            move_dist: 0.0,
            fly_dist: 0.0,
            next_step: 1.0,
            chicken_flap_speed: 0.0,
            chicken_next_flap: 1.0,
            crystal_sound_intensity: 0.0,
            last_crystal_sound_tick: 0,
            silent: false,
            no_gravity: false,
            no_physics: false,
            invulnerable: false,
            custom_name: None,
            custom_name_visible: false,
            glowing: false,
            portal_cooldown: 0,
            tags: Vec::new(),
            passthrough: Vec::new(),
            effects: EffectMap::new(),
            swing: swing::SwingState::default(),
            attributes,
            arrows: bee::Stingers::default(),
            stingers: bee::Stingers::default(),
            health,
            dead: false,
            hurt_time: 0,
            hurt_duration: 0,
            death_time: 0,
            damage_cooldown: 0,
            shift_key_down: false,
            last_hurt: 0.0,
            #[cfg(feature = "oracle-samples")]
            combat_damage_bits: 0,
            last_damage_source: None,
            last_damage_stamp: 0,
            skip_drop_experience: false,
            last_hurt_by_mob: None,
            last_hurt_by_mob_ref: None,
            last_hurt_by_mob_timestamp: 0,
            last_hurt_by_player: None,
            last_hurt_by_player_ref: None,
            last_hurt_by_player_memory_time: 0,
            impulse_grace_time: 0,
            impulse_impact: None,
            no_action_time: 0,
            speed: 0.0,
            xxa: 0.0,
            yya: 0.0,
            zza: 0.0,
            jumping: false,
            no_jump_delay: 0,
            absorption: 0.0,
            y_head_rot: 0.0,
            y_head_rot_o: 0.0,
            y_body_rot: 0.0,
            y_body_rot_o: 0.0,
            last_pos: None,
            active_location_effects: Default::default(),
            last_climbable_pos: None,
            in_block_state: None,
            fall_flying: false,
            visible_fire: false,
            ambient_sound_time: 0,
            look: LookControl::default(),
            mover: if mob_type == MobType::Rabbit {
                rabbit::initial_move_control()
            } else {
                MoveControl::default()
            },
            jump: JumpControl::default(),
            body: BodyRotationControl::default(),
            navigation,
            plugin_control: None,
            borrowed_own_navigation: None,
            borrowed_nav_mob: None,
            borrowed_move_control: None,
            borrowed_vehicle_look: None,
            goals,
            seen: Vec::new(),
            malus: match mob_type {
                MobType::Drowned => {
                    // 官方 `Drowned` 构造函数只把水的代价设成 0；陆地和浅水边缘的
                    // 6 / 4 是 `AmphibiousNodeEvaluator.start()` 在搜索期间临时改的，
                    // 搜索结束就还原，不能常驻在生物身上（`GoalUtils.hasMalus` 会读它）。
                    //
                    // Vanilla `Drowned` only zeroes the water cost. The 6 / 4 land and
                    // water-border costs are set temporarily by
                    // `AmphibiousNodeEvaluator.start()` for a search and restored on done.
                    let mut malus = Malus::monster();
                    malus.set(mc_bamboo_data::PathType::Water, 0.0);
                    malus
                }
                // 守卫者必须在 `is_monster` 分支之前单列，否则水的代价不是 0。
                // Guardians must precede the `is_monster` arm or water costs are not zero.
                MobType::Guardian | MobType::ElderGuardian => guardian::malus(),
                MobType::Nautilus | MobType::ZombieNautilus => nautilus::malus(),
                MobType::Warden => warden::malus(),
                // 劫掠兽必须在 `is_monster` 分支之前单列，否则树叶代价是 -1。
                // Ravagers must precede the `is_monster` arm or the leaf malus stays -1.
                MobType::Ravager => ravager::malus(),
                // 烈焰人构造函数改了四项代价，必须在 `is_monster` 分支之前。
                // The blaze constructor sets four maluses and must precede `is_monster`.
                MobType::Blaze => blaze::malus(),
                // `WitherSkeleton` / `ZombifiedPiglin` 构造函数：`setPathfindingMalus(LAVA, 8.0F)`。
                // The `WitherSkeleton` / `ZombifiedPiglin` constructors:
                // `setPathfindingMalus(LAVA, 8.0F)`.
                MobType::WitherSkeleton | MobType::ZombifiedPiglin => {
                    let mut malus = Malus::monster();
                    malus.set(mc_bamboo_data::PathType::Lava, 8.0);
                    malus
                }
                _ if mob_type.is_monster() => Malus::monster(),
                MobType::Chicken => chicken::malus(),
                MobType::Enderman => enderman::malus(),
                // `AgeableWaterCreature` 构造函数：`setPathfindingMalus(WATER, 0)`。
                // The `AgeableWaterCreature` constructor zeroes the water malus.
                MobType::Squid | MobType::GlowSquid => squid::malus(),
                MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish => {
                    fish::malus()
                }
                MobType::Turtle => turtle::malus(),
                MobType::Dolphin => dolphin::malus(),
                MobType::Axolotl => axolotl::malus(),
                MobType::Tadpole => fish::malus(),
                // 蝙蝠直接继承 `Mob`，没有 `Animal` 的两项覆盖。
                // Bats extend `Mob` directly, without the two `Animal` overrides.
                MobType::Bat | MobType::Phantom | MobType::Ghast | MobType::Creaking => {
                    Malus::monster()
                }
                MobType::CopperGolem => {
                    // `CopperGolem` 构造函数的三项寻路代价。
                    // The three pathfinding maluses from the `CopperGolem` constructor.
                    let mut malus = Malus::animal();
                    malus.set(mc_bamboo_data::PathType::FireInNeighbor, 16.0);
                    malus.set(mc_bamboo_data::PathType::DamagingInNeighbor, 16.0);
                    malus.set(mc_bamboo_data::PathType::Fire, -1.0);
                    malus
                }
                MobType::Strider => strider::malus(),
                MobType::WanderingTrader => {
                    // `AbstractVillager` 构造函数：`FIRE_IN_NEIGHBOR = 16.0`，`FIRE = -1.0`。
                    // `AbstractVillager` constructor: `FIRE_IN_NEIGHBOR = 16.0`, `FIRE = -1.0`.
                    let mut malus = Malus::animal();
                    malus.set(mc_bamboo_data::PathType::FireInNeighbor, 16.0);
                    malus.set(mc_bamboo_data::PathType::Fire, -1.0);
                    malus
                }
                _ => Malus::animal(),
            },
            persistence_required: false,
            left_handed: false,
            // 盔甲架不是 `Mob`，`noAi` 恒为真。
            // The armour stand is not a `Mob`, so `noAi` is always true.
            no_ai: matches!(mob_type, MobType::ArmorStand | MobType::Mannequin),
            can_pick_up_loot: mob_type == MobType::Dolphin,
            home: None,
            loot_table: None,
            loot_table_seed: 0,
            target: None,
            aggressive: false,
            using_item_flags: 0,
            spear_charge: None,
            can_break_doors: false,
            door_break_time: 0,
            door_break_progress: -1,
            door_pos: BlockPos::new(0, 0, 0),
            has_door: false,
            door_passed: false,
            door_open_dir: [0.0; 2],
            target_goals,
            zombie_baby: false,
            zombie_special_type: 0,
            equipment: equipment::MobEquipment::default(),
            drowned_converting: false,
            turtle_egg_next_start_tick: 0,
            turtle_egg_try_ticks: 0,
            turtle_egg_ticks_since_reached: 0,
            turtle_egg_pos: None,
            turtle_egg_max_stay: 0,
            turtle_egg_reached: false,
            age: 0,
            forced_age: 0,
            forced_age_timer: 0,
            age_lock_particle_timer: 0,
            age_locked: false,
            in_love: 0,
            love_cause: None,
            variant: farm_variant::default_coat(mob_type),
            sound_variant: farm_variant::default_sound(MobType::Cow),
            rabbit: rabbit::Rabbit::default(),
            fox: fox::Fox::default(),
            tame: tame::Tamable::default(),
            owned_combat: None,
            wolf: wolf::Wolf::default(),
            pig_sound_variant: if mob_type == MobType::Pig {
                farm_variant::default_sound(MobType::Pig)
            } else {
                0
            },
            pig_steering: pig::Steering::default(),
            strider_suffocating: false,
            wool: 0,
            chicken_sound_variant: if mob_type == MobType::Chicken {
                farm_variant::default_sound(MobType::Chicken)
            } else {
                0
            },
            egg_time: 0,
            chicken_jockey: false,
            freeze_conversion: conversion::ConversionTracker::default(),
            bogged_sheared: false,
            drown_conversion: conversion::ConversionTracker::default(),
            swimming: false,
            searching_for_land: false,
            witch: witch::WitchState::default(),
            witch_drinking: false,
            vindicator: vindicator::VindicatorState::default(),
            ravager: ravager::RavagerState::default(),
            evoker: evoker::EvokerState::default(),
            spellcaster: spellcaster::SpellcasterState::default(),
            vex: vex::VexState::default(),
            illusioner: illusioner::IllusionerState::default(),
            raider: raider::Raider::default(),
            crossbow: crossbow::CrossbowUse::default(),
            pillager: pillager::Pillager::default(),
            cube: slime::CubeState::default(),
            mooshroom: mooshroom::Mooshroom::default(),
            polar_bear: polar_bear::PolarBear::default(),
            panda: panda::Panda::default(),
            sprinting: false,
            ocelot: ocelot::Ocelot::default(),
            cat: cat::Cat::default(),
            parrot: parrot::Parrot::default(),
            anger: neutral::Anger::default(),
            anger_read: None,
            zombified_piglin: zombified_piglin::ZombifiedPiglinState::default(),
            creeper: creeper::CreeperState::default(),
            spider: spider::SpiderState::default(),
            enderman: enderman::EndermanState::default(),
            squid: squid::SquidState::default(),
            // `Bat` 构造函数：服务端一出生就倒挂。
            // The `Bat` constructor: a server-side bat starts out resting.
            bat: bat::BatState {
                flags: u8::from(mob_type == MobType::Bat),
                target: None,
            },
            phantom: phantom::PhantomState::default(),
            endermite: endermite::EndermiteState::default(),
            turtle: turtle::TurtleState::default(),
            fish: fish::FishState::new(),
            dolphin: dolphin::DolphinState::new(),
            axolotl: axolotl::AxolotlState::new(),
            guardian: guardian::GuardianState::default(),
            sulfur_cube: sulfur_cube::SulfurCubeState::default(),
            creaking: creaking::CreakingState::new(),
            nautilus: nautilus::NautilusState {
                variant: if mob_type == MobType::ZombieNautilus {
                    nautilus::default_variant()
                } else {
                    0
                },
                ..nautilus::NautilusState::default()
            },
            sniffer: sniffer::Sniffer::default(),
            breeze: breeze::Breeze::default(),
            happy_ghast: happy_ghast::initial_state(),
            wandering_trader: wandering_trader::WanderingTrader::default(),
            trader_llama: trader_llama::TraderLlama::default(),
            wither: wither::Wither::default(),
            dragon: ender_dragon::DragonState::default(),
            hoglin: hoglin::Hoglin::default(),
            blaze: blaze::BlazeState::default(),
            ghast: ghast::GhastState::default(),
            shulker: shulker::Shulker::default(),
            events: Vec::new(),
            needs_sync: false,
            knockback_sync: false,
            hurt_marked: false,
            pending_breed: None,
            brain: new_brain(mob_type),
            armadillo: armadillo::Armadillo::default(),
            goat: goat::Goat::default(),
            frog: frog::Frog::default(),
            camel: camel::Camel::default(),
            bee: bee::Bee::default(),
            iron_golem: iron_golem::IronGolem::default(),
            snow_golem: snow_golem::SnowGolem::default(),
            villager: villager::Villager::default(),
            zombie_villager: zombie_villager::ZombieVillagerState::default(),
            copper_golem: copper_golem::CopperGolem::default(),
            tadpole_age: 0,
            warden: warden::Warden::default(),
            allay: allay::Allay::default(),
            piglin: piglin::PiglinState::default(),
            entity_listener: None,
            discard_friction: false,
            leash: None,
            ejected_passenger: None,
            push_count: (i64::MIN, 0),
            throttle: throttle::MobThrottle::NEW,
            equine: mob_type
                .is_equine()
                .then(|| Box::new(equine::EquineState::default())),
            skeleton_horse: (mob_type == MobType::SkeletonHorse)
                .then(|| Box::new(skeleton_horse::SkeletonHorseState::default())),
            armor_stand: armor_stand::ArmorStand::default(),
            mannequin: (mob_type == MobType::Mannequin).then(Default::default),
        };
        if mob_type == MobType::Villager {
            // `Villager` 构造函数末尾的 `setCanPickUpLoot(true)`。
            //
            // The trailing `setCanPickUpLoot(true)` in the `Villager` constructor.
            mob.can_pick_up_loot = true;
        }
        if matches!(mob_type, MobType::ElderGuardian | MobType::CopperGolem) {
            // `ElderGuardian` 和 `CopperGolem` 的构造函数：`setPersistenceRequired()`。
            // The `ElderGuardian` and `CopperGolem` constructors: `setPersistenceRequired()`.
            mob.persistence_required = true;
        }
        if mob_type == MobType::Salmon {
            // `Salmon` 的 `DATA_TYPE` 缺省是 `Variant.MEDIUM`。
            // The `Salmon` `DATA_TYPE` default is `Variant.MEDIUM`.
            mob.fish.variant = 1;
        }
        if mob_type == MobType::Fox {
            fox::configure(&mut mob);
        }
        if mob_type == MobType::Goat {
            // `Goat` 构造函数：能浮水，细雪和细雪上方都不走。
            // The `Goat` constructor: floats, and powder snow is off limits.
            mob.navigation.flags.can_float = true;
            mob.malus.set(mc_bamboo_data::PathType::PowderSnow, -1.0);
            mob.malus
                .set(mc_bamboo_data::PathType::OnTopOfPowderSnow, -1.0);
        }
        if mob_type == MobType::Frog {
            frog::configure(&mut mob);
        }
        if mob_type == MobType::EnderDragon {
            ender_dragon::init(&mut mob);
        }
        if mob_type == MobType::Tadpole {
            // `Tadpole.fromBucket()` 恒真（`setFromBucket` 是空的）：永远不会自然消失。
            // `Tadpole.fromBucket()` is always true (`setFromBucket` does nothing), so
            // tadpoles never despawn.
            mob.fish.from_bucket = true;
        }
        if mob_type == MobType::Warden {
            // `Warden` 构造函数里的 `getNavigation().setCanFloat(true)` 和
            // `VibrationSystem.Listener`（半径 16、眼睛位置、`BY_DISTANCE`）。
            // The `Warden` constructor's `getNavigation().setCanFloat(true)` and its
            // `VibrationSystem.Listener` (radius 16, eye position, `BY_DISTANCE`).
            mob.navigation.flags.can_float = true;
            mob.entity_listener = Some(crate::game_event::dispatch::EntityListener {
                radius: 16,
                delivery_mode: crate::game_event::dispatch::DeliveryMode::ByDistance,
                vibration: Default::default(),
            });
        }
        if mob_type == MobType::Armadillo {
            // `Armadillo` 构造函数里的 `getNavigation().setCanFloat(true)`。
            // The `Armadillo` constructor's `getNavigation().setCanFloat(true)`.
            mob.navigation.flags.can_float = true;
        }
        if mob_type == MobType::CopperGolem {
            // `CopperGolem` 构造函数里的 `setPersistenceRequired()`。
            // The `CopperGolem` constructor's `setPersistenceRequired()`.
            mob.persistence_required = true;
        }
        if mob_type == MobType::Sniffer {
            sniffer::configure(&mut mob);
        }
        if mob_type.is_camel() {
            camel::configure(&mut mob);
        }
        if mob_type == MobType::Parrot {
            parrot::configure(&mut mob);
        }
        if mob_type == MobType::Bee {
            bee::configure(&mut mob);
        }
        if piglin::is_piglin(mob_type) {
            piglin::configure(&mut mob);
        }
        if mob_type == MobType::Allay {
            allay::configure(&mut mob);
        }
        if mob_type == MobType::Wolf {
            wolf::configure(&mut mob);
        }
        mob
    }

    /// `PowderSnowBlock.canEntityWalkOnPowderSnow`：类型在 `powder_snow_walkable_mobs`
    /// 里，或者脚上穿着皮革靴。
    ///
    /// `PowderSnowBlock.canEntityWalkOnPowderSnow`: the type is in
    /// `powder_snow_walkable_mobs` or the feet slot holds leather boots.
    pub fn walks_on_powder_snow(&self) -> bool {
        self.mob_type
            .in_entity_tag("minecraft:powder_snow_walkable_mobs")
            || self
                .equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Feet)
                .item
                == mc_bamboo_data::items::LEATHER_BOOTS
    }

    /// `Mob.getPathfindingMalus`。两栖寻路跑过一次以后水的代价是 0：
    /// `AmphibiousNodeEvaluator.prepare` 改了它，`done` 没有改回来。
    ///
    /// `Mob.getPathfindingMalus`. Water costs 0 once an amphibious search has run:
    /// `AmphibiousNodeEvaluator.prepare` changes it and `done` never restores it.
    pub fn pathfinding_malus(&self, path_type: mc_bamboo_data::PathType) -> f32 {
        // 控制的载具 `shouldPassengersInheritMalus()` 时读载具的代价：只有炽足兽是真，
        // 借来的炽足兽导航带着 `lava_stable`（骑在炽足兽上的僵尸猪灵按岩浆 0 挑落点）。
        // When the controlled vehicle's `shouldPassengersInheritMalus()` holds, read the
        // vehicle's malus: only striders do, and a borrowed strider navigation carries
        // `lava_stable` (a zombified piglin on a strider picks lava spots at cost 0).
        if let Some(vehicle) = &self.borrowed_nav_mob
            && self.navigation.lava_stable
        {
            return vehicle.path.malus.get(path_type);
        }
        if path_type == mc_bamboo_data::PathType::Water && self.navigation.cleared_water_malus {
            0.0
        } else {
            self.malus.get(path_type)
        }
    }

    pub fn is_baby(&self) -> bool {
        // `Piglin.DATA_BABY_ID` 和僵尸的一样是一个同步布尔，借用同一个字段。
        // `Piglin.DATA_BABY_ID` is a synced boolean like the zombie's and shares its field.
        if self.mob_type.uses_baby_metadata() || self.mob_type == MobType::Piglin {
            self.zombie_baby
        } else {
            // `AgeableMob.isBaby`：`canBeABaby() && getAge() < 0`。
            self.mob_type.can_be_a_baby() && self.age < 0
        }
    }

    /// `AgeableMob.canAgeUp()`：幼年且没锁年龄。骷髅马和僵尸马覆写成恒假，幼年在
    /// `AgeableMob.aiStep` 里一直长不大（马科自己的 `handleEating` 不看它）。
    ///
    /// `AgeableMob.canAgeUp()`: a baby whose age is not locked. Skeleton and zombie horses
    /// override it to false, so `AgeableMob.aiStep` never grows their babies up (the equine
    /// `handleEating` does not consult it).
    pub fn can_age_up(&self) -> bool {
        self.is_baby()
            && !self.age_locked
            && !matches!(self.mob_type, MobType::SkeletonHorse | MobType::ZombieHorse)
    }

    /// `AgeableMob.getBabyStartAge()`：嗅探兽覆写成 -48000，别的都是 -24000。
    ///
    /// `AgeableMob.getBabyStartAge()`: -48000 for sniffers, -24000 for everything else.
    pub const fn baby_start_age(&self) -> i32 {
        if matches!(self.mob_type, MobType::Sniffer) {
            -48000
        } else {
            spawn::BABY_START_AGE
        }
    }

    /// `Zombie.setBaby`：换元数据、尺寸和 `+0.5` 速度修饰符。
    pub fn set_zombie_baby(&mut self, baby: bool) {
        self.zombie_baby = baby;
        // `Zombie.onSyncedDataUpdated` 会 `refreshDimensions()`，眼高随
        // `Zombie.BABY_DIMENSIONS` 变成 0.775（成年是 1.74）。
        self.eye_height = self.mob_type.dimensions(baby).2;
        if self.mob_type == MobType::Zoglin {
            // `Zoglin.setBaby`：没有速度修饰符，变幼年时攻击力基础值改成 0.5（变回成年不还原）。
            // `Zoglin.setBaby`: no speed modifier; turning baby sets the attack damage base
            // to 0.5 (turning adult does not restore it).
            hoglin::zoglin_set_baby(self, baby);
            return;
        }
        if let Some(speed) = self
            .attributes
            .instance(mc_bamboo_data::registries::attribute::MOVEMENT_SPEED)
        {
            speed.remove_modifier("minecraft:baby");
            if baby {
                speed.modifiers.push(attributes::Modifier {
                    id: "minecraft:baby".to_owned(),
                    amount: 0.5,
                    operation: attributes::Operation::AddMultipliedBase,
                    permanent: false,
                });
            }
        }
    }

    /// （宽，高）。
    pub fn dimensions(&self) -> (f32, f32) {
        if let Some(mannequin) = &self.mannequin {
            let (w, h, _) = mannequin.dimensions();
            return (w, h);
        }
        if self.mob_type.is_slime_like() {
            let (width, height, _) = slime::dimensions(self.mob_type, self.cube.size);
            return (width, height);
        }
        if self.mob_type == MobType::SulfurCube {
            let (width, height, _) = sulfur_cube::dimensions(self.cube.size);
            return (width, height);
        }
        if self.mob_type == MobType::Phantom {
            let (width, height, _) = phantom::dimensions(self.phantom.size);
            return (width, height);
        }
        if self.mob_type == MobType::Goat {
            let (width, height, _) = goat::pose_dimensions(self.is_baby(), self.goat.long_jumping);
            return (width, height);
        }
        if self.mob_type.is_camel() {
            let sitting = self.camel.pose == camel::Pose::Sitting;
            let (width, height, _) = camel::dimensions(self.is_baby(), sitting);
            return (width, height);
        }
        if self.mob_type == MobType::Sniffer {
            let (width, height, _) = sniffer::pose_dimensions(self.is_baby(), self.sniffer.state);
            return (width, height);
        }
        if fish::is_fish(self.mob_type) {
            let (width, height, _) =
                fish::dimensions(self.mob_type, self.fish.variant, self.fish.puff_state);
            return (width, height);
        }
        if self.mob_type == MobType::Villager && self.villager.sleeping_pos.is_some() {
            return (0.2, 0.2);
        }
        if self.mob_type == MobType::Warden && self.warden.pose.is_digging_or_emerging() {
            // `Warden.getDefaultDimensions`：钻出 / 钻入时 `fixed(width, 1.0F)`。
            // `Warden.getDefaultDimensions`: `fixed(width, 1.0F)` while emerging or digging.
            let (width, _, _) = self.mob_type.dimensions(false);
            return (width, 1.0);
        }
        if self.mob_type == MobType::Shulker {
            let (width, height, _) = shulker::dimensions(self.shulker.height_scale);
            return (width, height);
        }
        if self.mob_type == MobType::ArmorStand {
            // 普通 / 小型 / 标记三种尺寸由 `DATA_CLIENT_FLAGS` 决定。
            // Normal / small / marker sizes come from `DATA_CLIENT_FLAGS`.
            let (width, height, _) = self.armor_stand.dimensions();
            return (width, height);
        }
        let (width, height, _) = self.mob_type.dimensions(self.is_baby());
        (width, height)
    }

    /// `Mob.removeWhenFarAway`。鱼覆盖成 `!fromBucket && !hasCustomName`；
    /// 豹猫覆盖成 `!isTrusting && tickCount > 2400`。
    ///
    /// `Mob.removeWhenFarAway`; fish override it with `!fromBucket && !hasCustomName`,
    /// and ocelots with `!isTrusting && tickCount > 2400`.
    pub fn removes_when_far_away(&self, tick_count: i32) -> bool {
        self.removes_when_far_away_at(f64::INFINITY, tick_count)
    }

    /// `Mob.removeWhenFarAway(distSqr)`：`PatrollingMonster` 的覆写要看距离——巡逻中的
    /// 只有离最近玩家超过 128 格才会消失。
    ///
    /// `Mob.removeWhenFarAway(distSqr)`: the `PatrollingMonster` override reads the
    /// distance — a patrolling mob only despawns beyond 128 blocks from the nearest player.
    pub fn removes_when_far_away_at(&self, distance_sqr: f64, tick_count: i32) -> bool {
        if self.mob_type.is_raider() {
            return raider::removes_when_far_away(self, distance_sqr);
        }
        if fish::is_fish(self.mob_type) {
            return !self.fish.from_bucket && self.custom_name.is_none();
        }
        if self.mob_type == MobType::Axolotl {
            // `Axolotl.removeWhenFarAway`：装过桶或起了名就不消失。
            // `Axolotl.removeWhenFarAway`: never once bucketed or named.
            return !self.axolotl.from_bucket && self.custom_name.is_none();
        }
        if self.mob_type == MobType::Ocelot {
            return ocelot::removes_when_far_away(self, tick_count);
        }
        if self.mob_type == MobType::Cat {
            return cat::removes_when_far_away(self, tick_count);
        }
        if self.mob_type == MobType::ZombieVillager {
            // `ZombieVillager.removeWhenFarAway`：转化中或有交易经验时不消失。
            // `ZombieVillager.removeWhenFarAway`: no despawn while converting or with XP.
            return self.zombie_villager.removes_when_far_away(self.villager.xp);
        }
        if self.mob_type == MobType::Chicken {
            // `Chicken.removeWhenFarAway` 直接返回 `isChickenJockey`。
            return self.chicken_jockey;
        }
        self.mob_type.removes_when_far_away()
    }

    /// `isPersistenceRequired() || requiresCustomPersistence()`：从桶里放出来的鱼
    /// （`AbstractFish`）、装过桶的美西螈和搬着方块的末影人（`Enderman`）不会自然消失。
    ///
    /// `isPersistenceRequired() || requiresCustomPersistence()`: fish released from a
    /// bucket (`AbstractFish`), bucketed axolotls and endermen carrying a block
    /// (`Enderman`) never despawn.
    pub fn requires_custom_persistence(&self) -> bool {
        self.persistence_required
            || (fish::is_fish(self.mob_type) && self.fish.from_bucket)
            || (self.mob_type == MobType::Axolotl && self.axolotl.from_bucket)
            || (self.mob_type == MobType::SulfurCube
                && (self.sulfur_cube.from_bucket || sulfur_cube::has_body_item(self)))
            || self.enderman.carried.is_some()
            || leash::is_leashed(self)
    }

    /// `isDeadOrDying`。
    pub fn is_dead_or_dying(&self) -> bool {
        self.health <= 0.0 || self.dead
    }

    // ---- 借载具导航（官方 `Mob.getNavigation` / `getMoveControl` 的转交）----

    /// 骑手控制载具时，在它 tick AI 之前把载具的 `Navigation` / `MoveControl` /
    /// 寻路快照换进字段（目标与大脑用字段访问，等价于官方的 getter），自己的两份
    /// 暂存起来。只在乘客 tick 期间调用。
    ///
    /// Before a controlling rider ticks its AI, install the vehicle's navigation,
    /// move control and pathfinding snapshot into the fields that goal/brain code
    /// reads (equivalent to vanilla's getters), parking the rider's own state.
    pub(crate) fn begin_nav_borrow(
        &mut self,
        navigation: Navigation,
        mover: MoveControl,
        snapshot: NavMob,
    ) {
        self.borrowed_own_navigation = Some(std::mem::replace(&mut self.navigation, navigation));
        self.borrowed_move_control = Some(std::mem::replace(&mut self.mover, mover));
        self.borrowed_nav_mob = Some(snapshot);
        self.borrowed_vehicle_look = None;
    }

    /// tick 之后取回共享状态（写回载具），恢复骑手自己的导航与移动控制。
    ///
    /// After the tick, recover the shared state (to write back to the vehicle)
    /// and restore the rider's own navigation and move control.
    pub(crate) fn end_nav_borrow(&mut self) -> Option<(Navigation, MoveControl)> {
        let own_navigation = self.borrowed_own_navigation.take()?;
        let own_mover = self.borrowed_move_control.take()?;
        let shared_navigation = std::mem::replace(&mut self.navigation, own_navigation);
        let shared_mover = std::mem::replace(&mut self.mover, own_mover);
        self.borrowed_nav_mob = None;
        Some((shared_navigation, shared_mover))
    }

    /// 取走骑手目标记下的「载具也要看向目标」请求（[`Self::borrowed_vehicle_look`]）。
    ///
    /// Take the deferred `vehicle.lookAt` request recorded by the rider's bow goal.
    pub(crate) fn take_vehicle_look(&mut self) -> Option<Vec3> {
        self.borrowed_vehicle_look.take()
    }

    /// 官方 `Mob.serverAiStep` 的 `navigation.tick()` 用的是字段，不是 getter：
    /// 临时换回骑手自己那份（闲置）导航 tick 一次。返回是否处于借导航状态。
    ///
    /// Vanilla `Mob.serverAiStep` ticks `this.navigation` (a field), not the
    /// getter: swap back the rider's own idle navigation for that one tick.
    pub(crate) fn swap_to_own_navigation(&mut self) -> bool {
        let Some(own) = self.borrowed_own_navigation.as_mut() else {
            return false;
        };
        std::mem::swap(&mut self.navigation, own);
        true
    }

    /// 把 `navigation` 换回载具那份（目标/大脑随后还要看）。
    ///
    /// Swap `navigation` back to the vehicle's (goals/brain still read it).
    pub(crate) fn restore_borrowed_navigation(&mut self) {
        if let Some(own) = self.borrowed_own_navigation.as_mut() {
            std::mem::swap(&mut self.navigation, own);
        }
    }

    /// 官方 `moveControl.tick()` 同样用字段：临时换回骑手自己的移动控制。
    ///
    /// Vanilla ticks `this.moveControl` (a field): swap back the rider's own.
    pub(crate) fn swap_to_own_mover(&mut self) {
        if let Some(own) = self.borrowed_move_control.as_mut() {
            std::mem::swap(&mut self.mover, own);
        }
    }

    /// 把 `mover` 换回载具那份，让驱动写回载具。
    ///
    /// Swap `mover` back to the vehicle's for the driver to write back.
    pub(crate) fn restore_borrowed_mover(&mut self) {
        if let Some(own) = self.borrowed_move_control.as_mut() {
            std::mem::swap(&mut self.mover, own);
        }
    }

    /// 只按坐骑状态筛选第一位乘客，猪和炽足兽还须检查玩家手里的钓竿。
    /// Filter the first passenger by mount state. Pigs and striders also require
    /// the steering item in one of the player's hands.
    pub fn controlling_passenger(&self, first: Option<EntityUid>) -> Option<EntityUid> {
        if self.mob_type == MobType::HappyGhast {
            // `HappyGhast.getControllingPassenger`：穿了挽具、不在悬停超时、
            // 第一位乘客是玩家；否则走 `Animal` 的空实现。
            // `HappyGhast.getControllingPassenger`: harnessed, out of the hover
            // timeout and with a player as first passenger; otherwise `Animal`'s
            // empty implementation.
            let first = first?;
            return happy_ghast::controls(self, Some(first)).then_some(first);
        }
        if self
            .equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Saddle)
            .is_empty()
        {
            return None;
        }
        first
    }

    fn invulnerable_to_piercing(&self) -> bool {
        self.invulnerable
            && !(self.mob_type == MobType::SulfurCube && sulfur_cube::is_primed(&self.sulfur_cube))
    }

    /// `PathfinderMob.isPanicking`：大脑里有 `IS_PANICKING` 记忆，或者正在跑的目标里有恐慌。
    ///
    /// `PathfinderMob.isPanicking`: an `IS_PANICKING` memory in the brain, or a running
    /// panic goal.
    pub fn is_panicking(&self) -> bool {
        if let Some(brain) = &self.brain
            && brain.memories.has(brain::memory::MemoryType::IsPanicking)
        {
            return true;
        }
        self.goals.is_panicking()
    }

    /// 岛合并时把绝对时刻平移 `delta`。
    ///
    /// Shift the absolute timestamps by `delta` when islands merge.
    pub fn rebase(&mut self, delta: i64) {
        self.last_damage_stamp = self.last_damage_stamp.saturating_add(delta);
        self.navigation.rebase(delta);
        // `MeleeAttackGoal.lastCanUseCheck` 也是 `gameTime`，牛没有这个目标，平移到它身上是空操作。
        // `MeleeAttackGoal.lastCanUseCheck` is `gameTime` as well; cows have no such goal,
        // so rebasing it is a no-op for them.
        self.goals.rebase_clock(delta);
        self.anger.rebase(delta);
        self.wolf.rebase(delta);
        self.throttle.rebase(delta);
    }
}

/// [`MobPublic`] 最近一次生成或刷新后，是不是持有工作站的活村民（[`MobPublic::holds_job_site`]），
/// 并且之前不是（新生成的一律算之前不是），或者工作站、职业变了。实体表把这份公开数据
/// 放进表里时读它，决定换不换工作站戳。只是这一次刷新的结论：不参与相等比较，调试输出不带值。
///
/// Whether a [`MobPublic`] was, after it was last built or refreshed, a live villager
/// holding a job site ([`MobPublic::holds_job_site`]) that was not one before (a fresh
/// one never was) or whose job site or profession changed. The entity table reads it
/// when the data enters the table to decide on renewing the job-site stamp. It is the
/// verdict of that one refresh only: ignored by equality and blank in debug output.
#[derive(Clone, Copy, Default)]
pub(crate) struct JobHolderChanged(pub(crate) bool);

impl PartialEq for JobHolderChanged {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for JobHolderChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JobHolderChanged")
    }
}

/// 别的实体和追踪同步能读到的生物数据。
#[derive(Debug, Clone, PartialEq)]
pub struct MobPublic {
    /// 只在这一行的脚部坐标首次用于碰撞时读方块，移动已读过的状态随行发布。
    /// Read the feet block once on first contact, seeded by the mob's movement.
    pub(crate) in_block_state: std::sync::OnceLock<crate::BlockState>,
    fall_flying: bool,
    /// 视线控制器的目标坐标。 / The position requested by the look control.
    pub look_wanted: Vec3,
    /// 当前姿势的眼高。 / Eye height in the current pose.
    pub eye_height: f32,
    /// `Allay.DATA_DANCING` / `DATA_CAN_DUPLICATE`。
    pub allay_dancing: bool,
    /// 猪灵一系别人读得到的状态。
    ///
    /// The piglin family's publicly readable state.
    pub piglin: piglin::PiglinPublic,
    pub allay_can_duplicate: bool,
    /// `Bee.DATA_FLAGS_ID` 和 `DATA_ANGER_END_TIME`。
    pub bee_flags: u8,
    pub bee_flags_dirty: bool,
    pub bee_anger_end_time: i64,
    pub mob_type: MobType,
    /// 同步 `update_attributes` 用的属性表（只含已经实例化的条目）。
    ///
    /// The attribute table for `update_attributes` (instantiated entries only).
    pub attributes: Attributes,
    /// 身上插着的箭数元数据。 / Stuck arrow count for metadata.
    pub arrow_count: i32,
    /// 活体蜂针元数据。 / Embedded stinger count for metadata.
    pub stinger_count: i32,
    pub health: f32,
    /// 当前挂着的状态效果，同步 `DATA_EFFECT_PARTICLES` / `DATA_EFFECT_AMBIENCE_ID` 用。
    ///
    /// The active status effects, synced through `DATA_EFFECT_PARTICLES` /
    /// `DATA_EFFECT_AMBIENCE_ID`.
    pub status_effects: effects::EffectMap,
    pub baby: bool,
    /// `AgeableMob.AGE_LOCKED` 元数据。
    pub age_locked: bool,
    /// `Warden.CLIENT_ANGER_LEVEL` 元数据（`getActiveAnger()`）。
    ///
    /// `Warden.CLIENT_ANGER_LEVEL` metadata (`getActiveAnger()`).
    pub client_anger_level: i32,
    pub x_rot: f32,
    pub y_head_rot: f32,
    pub y_body_rot: f32,
    pub in_love: i32,
    pub can_parent_equine: bool,
    /// 马科要同步的元数据；其余生物是 None。
    ///
    /// The synced equine metadata; None for other mobs.
    pub equine: Option<equine::EquinePublic>,
    pub age: i32,
    pub panicking: bool,
    pub no_ai: bool,
    pub silent: bool,
    pub no_gravity: bool,
    /// 穿墙的目标不会被潜影弹击中。
    /// A shulker bullet ignores a target while it has no physics.
    pub no_physics: bool,
    /// `LivingEntity.isInvulnerable()`：NBT 的 `Invulnerable` 标志。
    ///
    /// `LivingEntity.isInvulnerable()`: the NBT `Invulnerable` flag.
    pub invulnerable: bool,
    pub variant: i32,
    pub sound_variant: i32,
    pub rabbit_variant: i32,
    /// `Fox.DATA_TYPE_ID` / `DATA_FLAGS_ID` / 两个信任格。
    ///
    /// The fox variant, flags and two trusted slots.
    pub fox_variant: i32,
    pub fox_flags: u8,
    pub fox_trusted: [Option<[u8; 16]>; 2],
    /// `TamableAnimal.DATA_FLAGS_ID` 和主人。
    ///
    /// The tamable flags and owner.
    pub tame_flags: u8,
    pub owner: Option<[u8; 16]>,
    /// 原始的 `target` 字段有没有值（`HurtByTargetGoal.alertOthers` 看它）。
    ///
    /// Whether the raw target is set; read when alerting others.
    pub has_target: bool,
    /// 原始的 `target` uid；恼鬼的 `VexCopyOwnerTargetGoal` 复制主人目标时读它。
    ///
    /// The raw target uid; read by the vex's `VexCopyOwnerTargetGoal`.
    pub target: Option<EntityUid>,
    /// 中立生物的持久愤怒对象（`NeutralMob.getPersistentAngerTarget()` 的 UUID）。
    ///
    /// A neutral mob's persistent anger target (the UUID of
    /// `NeutralMob.getPersistentAngerTarget()`).
    pub anger_target: Option<[u8; 16]>,
    /// 狼的元数据：讨食、项圈、仇恨结束时刻、品种、叫声。
    ///
    /// The wolf metadata: interested, collar, anger end, variant, sound variant.
    pub wolf_interested: bool,
    pub wolf_collar: i32,
    pub wolf_anger_end_time: i64,
    pub wolf_variant: i32,
    pub wolf_sound_variant: i32,
    pub needs_sync: bool,
    pub pig_sound_variant: i32,
    /// 猪和炽足兽的 `DATA_BOOST_TIME`。
    ///
    /// The pig's and strider's `DATA_BOOST_TIME`.
    pub pig_boost_time: i32,
    /// 炽足兽的 `DATA_SUFFOCATING`。
    ///
    /// The strider's `DATA_SUFFOCATING`.
    pub strider_suffocating: bool,
    /// `isEyeInFluid(LAVA)`：`Strider.canAddPassenger` 要眼睛不在岩浆里。
    ///
    /// `isEyeInFluid(LAVA)`: `Strider.canAddPassenger` needs the eyes out of lava.
    pub eye_in_lava: bool,
    /// `isInLava()`：岩浆高度大于 0（第一刻恒假，由拆分处补上）。玩家骑着它时
    /// `ride_entity_in_lava` 读它。
    ///
    /// `isInLava()`: lava height above 0 (always false on the first tick, applied where the
    /// entity is split). `ride_entity_in_lava` reads it for the vehicle a player rides.
    pub in_lava: bool,
    pub wool: u8,
    pub chicken_sound_variant: i32,
    /// `Armadillo.ARMADILLO_STATE` 的网络 ID。
    ///
    /// The network id of `Armadillo.ARMADILLO_STATE`.
    pub armadillo_state: i32,
    /// 山羊的三个同步布尔值和长跳姿势。
    ///
    /// The goat synced booleans and its long-jump pose.
    pub goat: goat::Goat,
    /// `MushroomCow.DATA_TYPE`：棕色为真。
    ///
    /// `MushroomCow.DATA_TYPE`: true for brown.
    pub mooshroom_brown: bool,
    /// `PolarBear.DATA_STANDING_ID`。
    ///
    /// `PolarBear.DATA_STANDING_ID`.
    pub polar_bear_standing: bool,
    /// 熊猫的同步字段。
    ///
    /// The synced panda fields.
    pub panda: panda::PandaPublic,
    /// `Entity.isSprinting()`：共享标志第 3 位。
    ///
    /// `Entity.isSprinting()`: shared flag 3.
    pub sprinting: bool,
    /// `Ocelot.DATA_TRUSTING` 与潜行姿势。
    ///
    /// `Ocelot.DATA_TRUSTING` and the crouching pose.
    pub ocelot_trusting: bool,
    pub ocelot_crouching: bool,
    /// 猫的同步状态。
    ///
    /// Synced state of a cat.
    pub cat: cat::Cat,
    /// 鹦鹉的同步状态。
    ///
    /// Synced state of a parrot.
    pub parrot: parrot::Parrot,
    /// 苦力怕的三项同步元数据：`DATA_SWELL_DIR`、`DATA_IS_POWERED`、`DATA_IS_IGNITED`。
    ///
    /// The three synced creeper items: swell direction, powered and ignited.
    pub creeper_swell_dir: i32,
    pub creeper_powered: bool,
    pub creeper_ignited: bool,
    /// 蜘蛛的 `DATA_FLAGS_ID`，攀爬位。
    ///
    /// The spider `DATA_FLAGS_ID`, with the climbing bit.
    pub spider_flags: u8,
    pub enderman_carried: Option<crate::state::BlockState>,
    pub enderman_creepy: bool,
    pub enderman_stared_at: bool,
    /// `GlowSquid.DATA_DARK_TICKS_REMAINING`。
    pub dark_ticks: i32,
    /// `Guardian.DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET`。
    ///
    /// `Guardian.DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET`.
    pub guardian_moving: bool,
    pub guardian_attack_target: i32,
    /// 鹦鹉螺的 `DASH` 布尔与僵尸鹦鹉螺的变种 ID。
    ///
    /// The nautilus `DASH` boolean and zombie-nautilus variant id.
    pub nautilus_dashing: bool,
    pub nautilus_variant: i32,
    /// 嗅探兽的状态（挖掘时尺寸变小）。
    ///
    /// The sniffer's state (smaller dimensions while digging).
    pub sniffer_state: sniffer::State,
    /// 嗅探兽掉种子的时刻（`DATA_DROP_SEED_AT_TICK`）。
    ///
    /// The sniffer's drop-seed tick (`DATA_DROP_SEED_AT_TICK`).
    pub sniffer_drop_seed_at_tick: i32,
    /// `IronGolem.DATA_FLAGS_ID` / `SnowGolem.DATA_PUMPKIN_ID`，都是 BYTE。
    pub golem_flags: u8,
    /// 村民的 `VillagerData` 三项、`VillagerDataFinalized` 和 `DATA_UNHAPPY_COUNTER`。
    ///
    /// The villager's three `VillagerData` items, `VillagerDataFinalized` and the
    /// unhappy counter.
    pub villager_kind: i32,
    pub villager_profession: i32,
    pub villager_level: i32,
    pub villager_finalized: bool,
    pub villager_unhappy: i32,
    /// `LivingEntity.SLEEPING_POS_ID`：睡在床上时的床头坐标。
    ///
    /// `LivingEntity.SLEEPING_POS_ID`: the bed head position while sleeping.
    pub sleeping_pos: Option<BlockPos>,
    /// 共享实体标志的第 1 位。 Bit 1 of the shared entity flags.
    pub shift_key_down: bool,
    /// 村民的紧凑公开状态，只在 `MobType::Villager` 时有值，其余生物只占一个空指针。
    ///
    /// Compact public villager state; `Some` only for `MobType::Villager`, null for other mobs.
    pub villager: Option<Box<villager::VillagerPublic>>,
    /// `InteractWithDoor.isMobComingThroughDoor` 要的：有 `PATH` 记忆、路径没走完时的
    /// `(getPreviousNode, getNextNode)`。只给会开门的村民、猪灵、猪灵蛮兵和铜傀儡算。
    ///
    /// What `InteractWithDoor.isMobComingThroughDoor` reads: `(getPreviousNode,
    /// getNextNode)` while a `PATH` memory exists and the path is not done. Only computed
    /// for the door users: villagers, piglins, piglin brutes and copper golems.
    pub door_path: Option<(BlockPos, BlockPos)>,
    /// `ZombieVillager.DATA_CONVERTING_ID`。
    pub zombie_villager_converting: bool,
    /// `Bat.DATA_ID_FLAGS`。
    pub bat_flags: u8,
    /// 仅倒挂时保留旧盒底。 / Previous bottom while hanging.
    pub(crate) bat_box_y: Option<f64>,
    /// `Phantom.ID_SIZE`。
    pub phantom_size: i32,
    /// 鱼的桶标记、花纹和河豚的膨胀程度。
    ///
    /// The fish bucket flag, variant and the pufferfish puff state.
    pub fish_from_bucket: bool,
    pub fish_variant: i32,
    pub puff_state: i32,
    /// `AbstractSchoolingFish.leader` 的 uid。
    ///
    /// The uid of `AbstractSchoolingFish.leader`.
    pub fish_leader: Option<EntityUid>,
    /// `AbstractSchoolingFish.schoolSize`。
    ///
    /// `AbstractSchoolingFish.schoolSize`.
    pub school_size: i32,
    /// 青蛙的品种、姿势和舌头目标。
    ///
    /// The frog's variant, pose and tongue target.
    pub frog: frog::Frog,
    /// 骆驼的 `DASH` / `LAST_POSE_CHANGE_TICK` / 姿势。
    ///
    /// The camel's `DASH` / `LAST_POSE_CHANGE_TICK` / pose.
    pub camel: camel::Camel,
    /// `Turtle.HAS_EGG` / `LAYING_EGG`。
    ///
    /// `Turtle.HAS_EGG` / `LAYING_EGG`.
    pub turtle_has_egg: bool,
    pub turtle_laying_egg: bool,
    /// `Dolphin.GOT_FISH` / `MOISTNESS_LEVEL`。
    ///
    /// `Dolphin.GOT_FISH` / `MOISTNESS_LEVEL`.
    pub dolphin_got_fish: bool,
    pub dolphin_moistness: i32,
    /// `Axolotl.DATA_VARIANT` / `DATA_PLAYING_DEAD` / `FROM_BUCKET`。
    ///
    /// `Axolotl.DATA_VARIANT` / `DATA_PLAYING_DEAD` / `FROM_BUCKET`.
    pub axolotl_variant: i32,
    pub axolotl_playing_dead: bool,
    pub axolotl_from_bucket: bool,
    pub on_fire: bool,
    pub ticks_frozen: i32,
    pub air_supply: i32,
    pub custom_name: Option<mc_bamboo_nbt::Tag>,
    pub custom_name_visible: bool,
    pub glowing: bool,
    /// 隐身效果与盔甲架的隐身标志。 / Invisibility from effects or the armour stand flag.
    pub invisible: bool,
    pub left_handed: bool,
    pub dying: bool,
    /// `HappyGhast.IS_LEASH_HOLDER` / `STAYS_STILL`（index 18、19 的布尔）。
    ///
    /// `HappyGhast.IS_LEASH_HOLDER` / `STAYS_STILL` (index 18 and 19 booleans).
    pub happy_ghast_is_leash_holder: bool,
    pub happy_ghast_stays_still: bool,
    /// `Mob.DATA_MOB_FLAGS_ID` 的攻击性位；牛恒为假。
    pub aggressive: bool,
    pub using_item_flags: u8,
    /// `Zombie.DATA_BABY_ID`（布尔元数据），牛不用。
    pub zombie_baby: bool,
    /// `Zombie.DATA_SPECIAL_TYPE_ID`。
    pub zombie_special_type: i32,
    /// `Zombie.DATA_DROWNED_CONVERSION_ID`。
    pub drowned_converting: bool,
    /// `Witch.DATA_USING_ITEM`。
    ///
    /// `Witch.DATA_USING_ITEM`.
    pub witch_using_item: bool,
    /// `Pillager.IS_CHARGING_CROSSBOW`。
    pub pillager_charging: bool,
    /// 目标药水效果标志（缓慢 / 中毒 / 虚弱），女巫选药时读它。
    ///
    /// Target potion effect flags (slowness, poison, weakness), read by witches.
    pub effects: super::ctx::TargetEffects,
    /// `Entity.isSwimming()`：共享标志第 4 位。
    ///
    /// `Entity.isSwimming()`: shared flag 4.
    pub swimming: bool,
    /// `Entity.isInWater()`：上一刻的流体跟踪结果，别的生物判断目标是否在水里要用。
    ///
    /// `Entity.isInWater()` from the last fluid update; other mobs read it to decide
    /// whether a target is in water.
    pub in_water: bool,
    /// 骷髅一支在 `Mob` 之后的第一个布尔元数据：骷髅是 `DATA_STRAY_CONVERSION_ID`，
    /// 沼骸是 `DATA_SHEARED`，流浪者没有。
    ///
    /// The first boolean after `Mob` for the skeleton family: `DATA_STRAY_CONVERSION_ID`
    /// on skeletons, `DATA_SHEARED` on bogged, absent on strays.
    pub skeleton_flag: bool,
    /// `AbstractCubeMob.ID_SIZE`；不是史莱姆时恒为 1。
    ///
    /// `AbstractCubeMob.ID_SIZE`; always 1 for other mobs.
    pub cube_size: i32,
    /// 硫磺方块怪的 `MAX_FUSE` / `FROM_BUCKET` 元数据。
    pub sulfur_cube_max_fuse: i32,
    pub sulfur_cube_from_bucket: bool,
    /// 无敌生物免疫穿刺，已点燃的硫磺方块怪除外。 / Primed sulfur cubes can be pierced even when invulnerable.
    pub invulnerable_to_piercing: bool,
    /// `CopperGolem.DATA_WEATHER_STATE` / `COPPER_GOLEM_STATE` 的网络 ID。
    ///
    /// The network ids of `CopperGolem.DATA_WEATHER_STATE` / `COPPER_GOLEM_STATE`.
    pub copper_golem_weather_state: i32,
    pub copper_golem_state: i32,
    /// 嘎枝的四项元数据。
    pub creaking: creaking::CreakingState,
    /// 监守者正在钻出 / 钻入（`isDiggingOrEmerging()`）；别的生物恒假。
    ///
    /// Whether the warden is digging or emerging (`isDiggingOrEmerging()`); false elsewhere.
    pub warden_digging: bool,

    /// `Mob.isPersistenceRequired()`：持久化的生物不参与自然刷怪的计数。
    ///
    /// `Mob.isPersistenceRequired()`: persistent mobs are left out of the spawn counts.
    pub persistence_required: bool,
    /// `Mob.canPickUpLoot()`：发射器能不能把装备塞进普通生物的槽位
    /// （`Mob.canDispenserEquipIntoSlot`）。
    ///
    /// `Mob.canPickUpLoot()`: whether a dispenser may put equipment into an ordinary mob's
    /// slots (`Mob.canDispenserEquipIntoSlot`).
    pub can_pick_up_loot: bool,
    /// 非空的装备槽，按 ordinal；配对时的 `set_equipment` 用它。
    pub equipment: Vec<(
        mc_bamboo_protocol::packet::play::EquipmentSlot,
        mc_bamboo_protocol::item::ItemStack,
    )>,
    /// 首位乘客能否控制坐骑。 / Whether the first passenger controls this mount.
    pub first_passenger_controls: bool,
    /// 拴绳牵引者；配对时发 `set_entity_link`。
    ///
    /// The leash holder, sent as `set_entity_link` on pairing.
    pub leash_holder: Option<EntityUid>,
    /// `WanderingTrader.despawnDelay`：被拴在商人身上的行商羊驼按官方
    /// `maybeDespawn()` 读牵引者的倒计时。其它生物恒 0。
    ///
    /// `WanderingTrader.despawnDelay`: trader llamas read the holder's countdown
    /// in `maybeDespawn()`; zero for other mobs.
    pub trader_despawn_delay: i32,
    /// 盔甲架的同步状态（客户端标志与六个姿势）；别的生物是缺省值。
    ///
    /// The armour stand's synced state (client flags and six poses); default elsewhere.
    pub armor_stand: armor_stand::ArmorStand,
    /// 人偶共享的外观快照。 / Shared mannequin appearance snapshot.
    pub mannequin: Option<std::sync::Arc<mannequin::Mannequin>>,
    /// `WitherBoss.DATA_TARGET_A/B/C`：三个头各自的目标实体 ID（0 表示没有）。
    ///
    /// `WitherBoss.DATA_TARGET_A/B/C`: each head's target entity id (0 means none).
    pub wither_targets: [i32; 3],
    /// `WitherBoss.DATA_ID_INV`：剩余无敌刻数。
    ///
    /// `WitherBoss.DATA_ID_INV`: the remaining invulnerability ticks.
    pub wither_invulnerable_ticks: i32,
    /// `WitherBoss` 的 `ServerBossEvent` 当前进度（无敌期是 `1 - invul/220`，
    /// 之后是 `getHealth()/getMaxHealth()`）。
    ///
    /// Current `ServerBossEvent` progress of `WitherBoss` (`1 - invul/220` during
    /// the invulnerability phase, then `getHealth()/getMaxHealth()`).
    pub wither_boss_progress: f32,
    /// `WitherBoss.bossEvent` 的 UUID（`Mth.createInsecureUUID(random)`）。
    ///
    /// UUID of `WitherBoss.bossEvent` (`Mth.createInsecureUUID(random)`).
    pub wither_boss_uuid: [u8; 16],
    /// `EnderDragon.DATA_PHASE`：末影龙的阶段编号（别的生物不用）。
    ///
    /// `EnderDragon.DATA_PHASE`: the dragon's phase id (unused by other mobs).
    pub dragon_phase: i32,
    /// 末影龙八个分体的碰撞盒（`subEntities` 的顺序，编号是龙的编号 + 1 + 下标）。别的生物是
    /// `None`。射弹、爆炸、玩家攻击按它找分体。
    ///
    /// The dragon's eight part boxes; `None` for other mobs.
    pub dragon_parts: Option<Box<[mc_bamboo_core::Aabb; 8]>>,
    /// `Entity.tickCount`（龙翅膀的「刚挨过生物打」判断读它）。
    ///
    /// `Entity.tickCount`.
    pub tick_count: i32,
    /// 攻击者最近打过的活体目标及命中刻。
    /// Last living victim and hit tick on the attacker's clock.
    pub last_hurt_mob: Option<(EntityUid, i32)>,
    /// 潜影贝的贴面、开合、颜色（别的生物缺省）。
    ///
    /// The shulker's face, lid and colour (defaults for other mobs).
    pub shulker: shulker::ShulkerPublic,
    /// `Mob.getLastHurtByMob()`：行商羊驼的 `TraderLlamaDefendWanderingTraderGoal`
    /// 从牵引者身上读这个值。其它生物也能读，只是没目标会看。
    ///
    /// `Mob.getLastHurtByMob()`, read by the trader llama's defend goal from its
    /// holder. Other mobs may read it too, but no goal consults it.
    pub last_hurt_by_mob: Option<EntityUid>,
    /// `Mob.getLastHurtByMobTimestamp()`，同上。
    ///
    /// `Mob.getLastHurtByMobTimestamp()`, likewise.
    pub last_hurt_by_mob_timestamp: i32,
    /// `lastDamageSource.getEntity()` 是玩家时，那名玩家和 `lastDamageStamp`。
    /// `getLastDamageSource()` 只认 40 刻内的；美西螈的 `onStopAttacking` 读它。
    ///
    /// The player behind `lastDamageSource.getEntity()`, with `lastDamageStamp`.
    /// `getLastDamageSource()` only honours the last 40 ticks; read by the axolotl's
    /// `onStopAttacking`.
    pub last_damage_player: Option<(EntityUid, i64)>,
    /// `Hoglin.canBeHunted()`：成年且没有 `CannotBeHunted`。猪灵的
    /// `PiglinSpecificSensor` / `StartHuntingHoglin` 读它；别的生物恒假。
    ///
    /// `Hoglin.canBeHunted()`: adult and not `CannotBeHunted`. Read by the piglin's
    /// `PiglinSpecificSensor` / `StartHuntingHoglin`; false for every other mob.
    pub hoglin_can_be_hunted: bool,
    /// `Hoglin.DATA_IMMUNE_TO_ZOMBIFICATION`（元数据 index 18）。
    ///
    /// `Hoglin.DATA_IMMUNE_TO_ZOMBIFICATION` (metadata index 18).
    pub hoglin_immune_to_zombification: bool,
    /// `Blaze.DATA_FLAGS_ID`（第 0 位是蓄力）。
    ///
    /// `Blaze.DATA_FLAGS_ID` (bit 0 is the charge).
    pub blaze_flags: u8,
    /// `Ghast.DATA_IS_CHARGING`。
    pub ghast_charging: bool,
    /// 以下三项为就地刷新用的缓存代数，不参与相等比较。
    ///
    /// Cache generations for in-place refresh; excluded from equality.
    pub(crate) attributes_gen: attributes::CacheGen,
    pub(crate) effects_gen: attributes::CacheGen,
    pub(crate) equipment_gen: attributes::CacheGen,
    /// 最近一次 [`Self::of`] 或 [`Self::refresh_from`] 的结论，见 [`JobHolderChanged`]。
    ///
    /// The verdict of the latest [`Self::of`] or [`Self::refresh_from`], see
    /// [`JobHolderChanged`].
    pub(crate) job_holder_changed: JobHolderChanged,
}

/// 会开门的生物（村民、猪灵、猪灵蛮兵、铜傀儡）当前路径的上一个 / 下一个节点，
/// 见 [`MobPublic::door_path`]。
///
/// The previous / next path node of a door-using mob (villager, piglin, piglin brute,
/// copper golem); see [`MobPublic::door_path`].
fn door_path(mob: &Mob) -> Option<(BlockPos, BlockPos)> {
    if !matches!(
        mob.mob_type,
        MobType::Villager | MobType::Piglin | MobType::PiglinBrute | MobType::CopperGolem
    ) {
        return None;
    }
    if !mob
        .brain
        .as_ref()
        .is_some_and(|brain| brain.memories.has(brain::memory::MemoryType::Path))
    {
        return None;
    }
    let path = mob.navigation.path.as_ref()?;
    (!path.nodes.is_empty() && !path.is_done() && path.next_node_index > 0).then(|| {
        (
            path.nodes[path.next_index() - 1].pos(),
            path.next_node_pos(),
        )
    })
}

/// [`MobPublic::last_damage_player`] 的取值。 / The value of [`MobPublic::last_damage_player`].
fn last_damage_player(mob: &Mob) -> Option<(EntityUid, i64)> {
    let source = mob.last_damage_source.as_ref()?;
    if !source.attacker_is_player {
        return None;
    }
    Some((source.attacker?, mob.last_damage_stamp))
}

impl MobPublic {
    pub fn of(mob: &Mob, in_water: bool, passengers: &[EntityUid]) -> Self {
        let mut public = Self {
            in_block_state: Default::default(),
            fall_flying: mob.fall_flying,
            look_wanted: Vec3::new(mob.look.wanted_x, mob.look.wanted_y, mob.look.wanted_z),
            eye_height: mob.eye_height,
            allay_dancing: mob.allay.dancing,
            piglin: piglin::PiglinPublic::of(mob),
            allay_can_duplicate: mob.allay.can_duplicate,
            bee_flags: mob.bee.flags,
            bee_flags_dirty: mob.bee.flags_dirty,
            bee_anger_end_time: mob.bee.anger_end_time,
            mob_type: mob.mob_type,
            attributes: mob.attributes.clone(),
            arrow_count: mob.arrows.count,
            stinger_count: mob.stingers.count,
            health: mob.health,
            status_effects: mob.effects.clone(),
            baby: mob.is_baby(),
            age_locked: mob.age_locked,
            client_anger_level: mob.warden.client_anger_level,
            x_rot: mob.x_rot,
            y_head_rot: mob.y_head_rot,
            y_body_rot: mob.y_body_rot,
            in_love: mob.in_love,
            can_parent_equine: equine::can_parent(mob, passengers.is_empty()),
            equine: mob.equine.as_deref().map(equine::EquinePublic::of),
            age: mob.age,
            panicking: mob.is_panicking(),
            no_ai: mob.no_ai,
            silent: mob.silent,
            no_gravity: mob.no_gravity,
            no_physics: mob.no_physics,
            invulnerable: mob.invulnerable,
            variant: mob.variant,
            sound_variant: mob.sound_variant,
            rabbit_variant: mob.rabbit.variant.id(),
            fox_variant: mob.fox.variant.id(),
            fox_flags: mob.fox.flags,
            fox_trusted: mob.fox.trusted,
            tame_flags: mob.tame.flags,
            owner: mob.tame.owner,
            has_target: mob.target.is_some(),
            target: mob.target,
            anger_target: mob.anger.target,
            wolf_interested: mob.wolf.interested,
            wolf_collar: mob.wolf.collar,
            wolf_anger_end_time: mob.wolf.anger_end_time,
            wolf_variant: mob.wolf.variant,
            wolf_sound_variant: mob.wolf.sound_variant,
            needs_sync: mob.needs_sync,
            pig_sound_variant: mob.pig_sound_variant,
            pig_boost_time: mob.pig_steering.boost_time_total,
            strider_suffocating: mob.strider_suffocating,
            eye_in_lava: living::eye_in_fluid(mob, mc_bamboo_data::tags::fluid_tags::LAVA),
            in_lava: living::fluid_height(mob, mc_bamboo_data::tags::fluid_tags::LAVA) > 0.0,
            wool: mob.wool,
            chicken_sound_variant: mob.chicken_sound_variant,
            armadillo_state: mob.armadillo.state.id(),
            goat: mob.goat,
            mooshroom_brown: mob.mooshroom.brown,
            polar_bear_standing: mob.polar_bear.standing,
            panda: panda::PandaPublic::of(&mob.panda),
            sprinting: mob.sprinting,
            ocelot_trusting: mob.ocelot.trusting,
            ocelot_crouching: mob.ocelot.crouching,
            cat: mob.cat,
            parrot: mob.parrot.clone(),
            creeper_swell_dir: mob.creeper.swell_dir,
            creeper_powered: mob.creeper.powered,
            creeper_ignited: mob.creeper.ignited,
            spider_flags: if mob.spider.climbing { 1 } else { 0 },
            enderman_carried: mob.enderman.carried,
            enderman_creepy: mob.enderman.creepy,
            enderman_stared_at: mob.enderman.stared_at,
            dark_ticks: mob.squid.dark_ticks,
            guardian_moving: mob.guardian.moving,
            guardian_attack_target: mob.guardian.attack_target,
            nautilus_dashing: mob.nautilus.dashing,
            nautilus_variant: mob.nautilus.variant,
            sniffer_state: mob.sniffer.state,
            sniffer_drop_seed_at_tick: mob.sniffer.drop_seed_at_tick,
            bat_flags: mob.bat.flags,
            bat_box_y: None,
            golem_flags: if mob.mob_type == MobType::IronGolem {
                mob.iron_golem.flags
            } else {
                mob.snow_golem.flags
            },
            villager_kind: mob.villager.kind,
            villager_profession: mob.villager.profession,
            villager_level: mob.villager.level,
            villager_finalized: mob.villager.finalized,
            villager_unhappy: mob.villager.unhappy,
            sleeping_pos: mob.villager.sleeping_pos,
            shift_key_down: mob.shift_key_down,
            villager: (mob.mob_type == MobType::Villager)
                .then(|| Box::new(villager::VillagerPublic::of(mob))),
            door_path: door_path(mob),
            zombie_villager_converting: mob.zombie_villager.converting,
            phantom_size: mob.phantom.size,
            frog: mob.frog,
            camel: mob.camel,
            // 蝌蚪的 `FROM_BUCKET` 同步数据从来不写，一直是假。
            // A tadpole never writes its synced `FROM_BUCKET`, which stays false.
            fish_from_bucket: mob.fish.from_bucket && mob.mob_type != MobType::Tadpole,
            fish_variant: mob.fish.variant,
            puff_state: mob.fish.puff_state,
            fish_leader: mob.fish.leader,
            school_size: mob.fish.school_size,
            turtle_has_egg: mob.turtle.has_egg,
            turtle_laying_egg: mob.turtle.laying_egg,
            dolphin_got_fish: mob.dolphin.got_fish,
            dolphin_moistness: mob.dolphin.moistness,
            axolotl_variant: mob.axolotl.variant,
            axolotl_playing_dead: mob.axolotl.playing_dead,
            axolotl_from_bucket: mob.axolotl.from_bucket,
            on_fire: mob.visible_fire,
            persistence_required: mob.persistence_required,
            can_pick_up_loot: mob.can_pick_up_loot,
            ticks_frozen: mob.ticks_frozen,
            air_supply: mob.air_supply,
            custom_name: mob.custom_name.clone(),
            custom_name_visible: mob.custom_name_visible,
            glowing: mob.glowing,
            invisible: (mob.mob_type == MobType::ArmorStand && mob.armor_stand.invisible)
                || mob
                    .effects
                    .has(mc_bamboo_data::registries::mob_effect::INVISIBILITY),
            left_handed: mob.left_handed,
            dying: mob.is_dead_or_dying() || mob.dragon.pose_dying,
            happy_ghast_is_leash_holder: mob.happy_ghast.is_leash_holder,
            happy_ghast_stays_still: mob.happy_ghast.stays_still,
            aggressive: mob.aggressive,
            using_item_flags: mob.using_item_flags,
            zombie_baby: mob.zombie_baby,
            zombie_special_type: mob.zombie_special_type,
            drowned_converting: mob.drowned_converting,
            witch_using_item: mob.witch_drinking,
            pillager_charging: mob.crossbow.charging,
            effects: super::ctx::TargetEffects::from_map(&mob.effects),
            swimming: mob.swimming,
            in_water,
            skeleton_flag: match mob.mob_type {
                MobType::Skeleton => mob.freeze_conversion.converting,
                MobType::Bogged => mob.bogged_sheared,
                _ => false,
            },
            cube_size: mob.cube.size,
            sulfur_cube_max_fuse: mob.sulfur_cube.max_fuse,
            sulfur_cube_from_bucket: mob.sulfur_cube.from_bucket,
            invulnerable_to_piercing: mob.invulnerable_to_piercing(),
            copper_golem_weather_state: mob.copper_golem.weather_state.id(),
            copper_golem_state: mob.copper_golem.state.id(),
            creaking: mob.creaking,
            warden_digging: mob.warden.pose.is_digging_or_emerging(),

            equipment: mob
                .equipment
                .iter()
                .filter(|(_, stack)| !stack.is_empty())
                .map(|(slot, stack)| (slot, stack.clone()))
                .collect(),
            first_passenger_controls: mob
                .controlling_passenger(passengers.first().copied())
                .is_some(),
            leash_holder: leash::leash_holder(mob),
            trader_despawn_delay: mob.wandering_trader.despawn_delay,
            armor_stand: mob.armor_stand,
            mannequin: mob.mannequin.clone(),
            wither_targets: mob.wither.targets,
            wither_invulnerable_ticks: mob.wither.invulnerable_ticks,
            dragon_phase: mob.dragon.phase,
            dragon_parts: (mob.mob_type == MobType::EnderDragon)
                .then(|| Box::new(mob.dragon.part_boxes())),
            tick_count: 0,
            last_hurt_mob: None,
            wither_boss_progress: mob.wither.boss_progress,
            wither_boss_uuid: mob.wither.boss_uuid,
            shulker: mob.shulker.public(),
            last_hurt_by_mob: mob.last_hurt_by_mob,
            last_hurt_by_mob_timestamp: mob.last_hurt_by_mob_timestamp,
            last_damage_player: last_damage_player(mob),
            hoglin_can_be_hunted: hoglin::can_be_hunted(mob),
            hoglin_immune_to_zombification: mob.hoglin.immune_to_zombification,
            blaze_flags: mob.blaze.flags(),
            ghast_charging: mob.ghast.charging,
            attributes_gen: attributes::CacheGen(mob.attributes.generation()),
            effects_gen: attributes::CacheGen(mob.effects.generation()),
            equipment_gen: attributes::CacheGen(mob.equipment.generation()),
            job_holder_changed: JobHolderChanged(false),
        };
        public.job_holder_changed.0 = public.holds_job_site();
        public
    }

    /// 原地刷新公开数据：标量直接赋值，带堆的字段复用已有缓冲，
    /// 属性表、效果表、装备表代数未变时跳过复制。
    ///
    /// Refresh public data in place: assign scalars directly, reuse heap buffers
    /// on owned fields, and skip attributes, status effects and equipment when
    /// their generation counters have not changed.
    ///
    /// 顺带记下 [`Self::job_holder_changed`]，实体表据此换工作站戳。
    ///
    /// Also records [`Self::job_holder_changed`], on which the entity table renews its
    /// job-site stamp.
    pub fn refresh_from(&mut self, mob: &Mob, in_water: bool, passengers: &[EntityUid]) {
        let held_job_site = self.holds_job_site();
        let mut job_changed = false;
        self.look_wanted = Vec3::new(mob.look.wanted_x, mob.look.wanted_y, mob.look.wanted_z);
        self.eye_height = mob.eye_height;
        self.allay_dancing = mob.allay.dancing;
        self.piglin = piglin::PiglinPublic::of(mob);
        self.allay_can_duplicate = mob.allay.can_duplicate;
        self.bee_flags = mob.bee.flags;
        self.bee_flags_dirty = mob.bee.flags_dirty;
        self.bee_anger_end_time = mob.bee.anger_end_time;
        self.in_block_state.take();
        self.fall_flying = mob.fall_flying;
        self.mob_type = mob.mob_type;
        let attributes_gen = mob.attributes.generation();
        if self.attributes_gen.0 != attributes_gen {
            self.attributes.copy_from(&mob.attributes);
            self.attributes_gen.0 = attributes_gen;
        } else {
            debug_assert_eq!(
                self.attributes.entries, mob.attributes.entries,
                "attributes mutated without bumping generation"
            );
        }
        self.arrow_count = mob.arrows.count;
        self.stinger_count = mob.stingers.count;
        self.health = mob.health;
        let effects_gen = mob.effects.generation();
        if self.effects_gen.0 != effects_gen {
            self.status_effects.copy_from(&mob.effects);
            self.effects = super::ctx::TargetEffects::from_map(&mob.effects);
            self.effects_gen.0 = effects_gen;
        } else {
            debug_assert_eq!(
                self.status_effects, mob.effects,
                "status effects mutated without bumping generation"
            );
        }
        self.baby = mob.is_baby();
        self.age_locked = mob.age_locked;
        self.client_anger_level = mob.warden.client_anger_level;
        self.x_rot = mob.x_rot;
        self.y_head_rot = mob.y_head_rot;
        self.y_body_rot = mob.y_body_rot;
        self.in_love = mob.in_love;
        self.can_parent_equine = equine::can_parent(mob, passengers.is_empty());
        self.equine = mob.equine.as_deref().map(equine::EquinePublic::of);
        self.age = mob.age;
        self.panicking = mob.is_panicking();
        self.no_ai = mob.no_ai;
        self.silent = mob.silent;
        self.no_gravity = mob.no_gravity;
        self.no_physics = mob.no_physics;
        self.invulnerable = mob.invulnerable;
        self.variant = mob.variant;
        self.sound_variant = mob.sound_variant;
        self.rabbit_variant = mob.rabbit.variant.id();
        self.fox_variant = mob.fox.variant.id();
        self.fox_flags = mob.fox.flags;
        self.fox_trusted = mob.fox.trusted;
        self.tame_flags = mob.tame.flags;
        self.owner = mob.tame.owner;
        self.has_target = mob.target.is_some();
        self.target = mob.target;
        self.anger_target = mob.anger.target;
        self.wolf_interested = mob.wolf.interested;
        self.wolf_collar = mob.wolf.collar;
        self.wolf_anger_end_time = mob.wolf.anger_end_time;
        self.wolf_variant = mob.wolf.variant;
        self.wolf_sound_variant = mob.wolf.sound_variant;
        self.needs_sync = mob.needs_sync;
        self.pig_sound_variant = mob.pig_sound_variant;
        self.pig_boost_time = mob.pig_steering.boost_time_total;
        self.strider_suffocating = mob.strider_suffocating;
        self.eye_in_lava = living::eye_in_fluid(mob, mc_bamboo_data::tags::fluid_tags::LAVA);
        self.in_lava = living::fluid_height(mob, mc_bamboo_data::tags::fluid_tags::LAVA) > 0.0;
        self.wool = mob.wool;
        self.chicken_sound_variant = mob.chicken_sound_variant;
        self.armadillo_state = mob.armadillo.state.id();
        self.goat = mob.goat;
        self.mooshroom_brown = mob.mooshroom.brown;
        self.polar_bear_standing = mob.polar_bear.standing;
        self.panda = panda::PandaPublic::of(&mob.panda);
        self.sprinting = mob.sprinting;
        self.ocelot_trusting = mob.ocelot.trusting;
        self.ocelot_crouching = mob.ocelot.crouching;
        self.cat = mob.cat;
        self.parrot.clone_from(&mob.parrot);
        self.creeper_swell_dir = mob.creeper.swell_dir;
        self.creeper_powered = mob.creeper.powered;
        self.creeper_ignited = mob.creeper.ignited;
        self.spider_flags = if mob.spider.climbing { 1 } else { 0 };
        self.enderman_carried = mob.enderman.carried;
        self.enderman_creepy = mob.enderman.creepy;
        self.enderman_stared_at = mob.enderman.stared_at;
        self.dark_ticks = mob.squid.dark_ticks;
        self.guardian_moving = mob.guardian.moving;
        self.guardian_attack_target = mob.guardian.attack_target;
        self.nautilus_dashing = mob.nautilus.dashing;
        self.nautilus_variant = mob.nautilus.variant;
        self.sniffer_state = mob.sniffer.state;
        self.sniffer_drop_seed_at_tick = mob.sniffer.drop_seed_at_tick;
        self.bat_flags = mob.bat.flags;
        self.golem_flags = if mob.mob_type == MobType::IronGolem {
            mob.iron_golem.flags
        } else {
            mob.snow_golem.flags
        };
        self.villager_kind = mob.villager.kind;
        self.villager_profession = mob.villager.profession;
        self.villager_level = mob.villager.level;
        self.villager_finalized = mob.villager.finalized;
        self.villager_unhappy = mob.villager.unhappy;
        self.sleeping_pos = mob.villager.sleeping_pos;
        self.shift_key_down = mob.shift_key_down;
        if mob.mob_type == MobType::Villager {
            if let Some(existing) = self.villager.as_deref_mut() {
                job_changed = existing.refresh_from(mob);
            } else {
                self.villager = Some(Box::new(villager::VillagerPublic::of(mob)));
            }
        } else {
            self.villager = None;
        }
        self.door_path = door_path(mob);
        self.zombie_villager_converting = mob.zombie_villager.converting;
        self.phantom_size = mob.phantom.size;
        self.frog = mob.frog;
        self.camel = mob.camel;
        self.fish_from_bucket = mob.fish.from_bucket && mob.mob_type != MobType::Tadpole;
        self.fish_variant = mob.fish.variant;
        self.puff_state = mob.fish.puff_state;
        self.fish_leader = mob.fish.leader;
        self.school_size = mob.fish.school_size;
        self.turtle_has_egg = mob.turtle.has_egg;
        self.turtle_laying_egg = mob.turtle.laying_egg;
        self.dolphin_got_fish = mob.dolphin.got_fish;
        self.dolphin_moistness = mob.dolphin.moistness;
        self.axolotl_variant = mob.axolotl.variant;
        self.axolotl_playing_dead = mob.axolotl.playing_dead;
        self.axolotl_from_bucket = mob.axolotl.from_bucket;
        self.on_fire = mob.visible_fire;
        self.persistence_required = mob.persistence_required;
        self.can_pick_up_loot = mob.can_pick_up_loot;
        self.ticks_frozen = mob.ticks_frozen;
        self.air_supply = mob.air_supply;
        match (&mut self.custom_name, &mob.custom_name) {
            (None, None) => {}
            (dst, src) => dst.clone_from(src),
        }
        self.custom_name_visible = mob.custom_name_visible;
        self.glowing = mob.glowing;
        self.invisible = (mob.mob_type == MobType::ArmorStand && mob.armor_stand.invisible)
            || mob
                .effects
                .has(mc_bamboo_data::registries::mob_effect::INVISIBILITY);
        self.left_handed = mob.left_handed;
        self.dying = mob.is_dead_or_dying() || mob.dragon.pose_dying;
        self.happy_ghast_is_leash_holder = mob.happy_ghast.is_leash_holder;
        self.happy_ghast_stays_still = mob.happy_ghast.stays_still;
        self.aggressive = mob.aggressive;
        self.using_item_flags = mob.using_item_flags;
        self.zombie_baby = mob.zombie_baby;
        self.zombie_special_type = mob.zombie_special_type;
        self.drowned_converting = mob.drowned_converting;
        self.witch_using_item = mob.witch_drinking;
        self.pillager_charging = mob.crossbow.charging;
        self.swimming = mob.swimming;
        self.in_water = in_water;
        self.skeleton_flag = match mob.mob_type {
            MobType::Skeleton => mob.freeze_conversion.converting,
            MobType::Bogged => mob.bogged_sheared,
            _ => false,
        };
        self.cube_size = mob.cube.size;
        self.sulfur_cube_max_fuse = mob.sulfur_cube.max_fuse;
        self.sulfur_cube_from_bucket = mob.sulfur_cube.from_bucket;
        self.invulnerable_to_piercing = mob.invulnerable_to_piercing();
        self.copper_golem_weather_state = mob.copper_golem.weather_state.id();
        self.copper_golem_state = mob.copper_golem.state.id();
        self.creaking = mob.creaking;
        self.warden_digging = mob.warden.pose.is_digging_or_emerging();
        let equipment_gen = mob.equipment.generation();
        if self.equipment_gen.0 != equipment_gen {
            self.equipment.clear();
            for (slot, stack) in mob.equipment.iter() {
                if !stack.is_empty() {
                    self.equipment.push((slot, stack.clone()));
                }
            }
            self.equipment_gen.0 = equipment_gen;
        } else {
            debug_assert!(
                self.equipment
                    .iter()
                    .map(|(s, st)| (*s, st))
                    .eq(mob.equipment.iter().filter(|(_, st)| !st.is_empty())),
                "equipment mutated without bumping generation"
            );
        }
        self.first_passenger_controls = mob
            .controlling_passenger(passengers.first().copied())
            .is_some();
        self.leash_holder = leash::leash_holder(mob);
        self.trader_despawn_delay = mob.wandering_trader.despawn_delay;
        self.armor_stand = mob.armor_stand;
        self.mannequin.clone_from(&mob.mannequin);
        self.wither_targets = mob.wither.targets;
        self.wither_invulnerable_ticks = mob.wither.invulnerable_ticks;
        self.dragon_phase = mob.dragon.phase;
        if mob.mob_type == MobType::EnderDragon {
            let parts = mob.dragon.part_boxes();
            if let Some(existing) = self.dragon_parts.as_deref_mut() {
                *existing = parts;
            } else {
                self.dragon_parts = Some(Box::new(parts));
            }
        } else {
            self.dragon_parts = None;
        }
        self.tick_count = 0;
        self.wither_boss_progress = mob.wither.boss_progress;
        self.wither_boss_uuid = mob.wither.boss_uuid;
        self.shulker = mob.shulker.public();
        self.last_hurt_by_mob = mob.last_hurt_by_mob;
        self.last_hurt_by_mob_timestamp = mob.last_hurt_by_mob_timestamp;
        self.last_damage_player = last_damage_player(mob);
        self.hoglin_can_be_hunted = hoglin::can_be_hunted(mob);
        self.hoglin_immune_to_zombification = mob.hoglin.immune_to_zombification;
        self.blaze_flags = mob.blaze.flags();
        self.ghast_charging = mob.ghast.charging;
        self.job_holder_changed.0 = self.holds_job_site() && (job_changed || !held_job_site);
    }

    pub fn dimensions(&self) -> (f32, f32) {
        if let Some(mannequin) = &self.mannequin {
            let (w, h, _) = mannequin.dimensions();
            return (w, h);
        }
        if self.mob_type.is_slime_like() {
            let (width, height, _) = slime::dimensions(self.mob_type, self.cube_size);
            return (width, height);
        }
        if self.mob_type == MobType::SulfurCube {
            let (width, height, _) = sulfur_cube::dimensions(self.cube_size);
            return (width, height);
        }
        if self.mob_type == MobType::Phantom {
            let (width, height, _) = phantom::dimensions(self.phantom_size);
            return (width, height);
        }
        if self.mob_type == MobType::Goat {
            let (width, height, _) = goat::pose_dimensions(self.baby, self.goat.long_jumping);
            return (width, height);
        }
        if self.mob_type.is_camel() {
            let sitting = self.camel.pose == camel::Pose::Sitting;
            let (width, height, _) = camel::dimensions(self.baby, sitting);
            return (width, height);
        }
        if self.mob_type == MobType::Sniffer {
            let (width, height, _) = sniffer::pose_dimensions(self.baby, self.sniffer_state);
            return (width, height);
        }
        if fish::is_fish(self.mob_type) {
            let (width, height, _) =
                fish::dimensions(self.mob_type, self.fish_variant, self.puff_state);
            return (width, height);
        }
        if self.mob_type == MobType::Villager && self.sleeping_pos.is_some() {
            return (0.2, 0.2);
        }
        if self.mob_type == MobType::Shulker {
            let (width, height, _) = shulker::dimensions(self.shulker.height_scale);
            return (width, height);
        }
        if self.mob_type == MobType::ArmorStand {
            let (width, height, _) = self.armor_stand.dimensions();
            return (width, height);
        }
        let (width, height, _) = self.mob_type.dimensions(self.baby);
        (width, height)
    }

    /// `Mob.isPersistenceRequired() || requiresCustomPersistence()`。
    ///
    /// `Mob.isPersistenceRequired() || requiresCustomPersistence()`.
    pub fn requires_custom_persistence(&self) -> bool {
        self.persistence_required
            || (fish::is_fish(self.mob_type) && self.fish_from_bucket)
            || (self.mob_type == MobType::SulfurCube
                && (self.sulfur_cube_from_bucket
                    || self.equipment.iter().any(|(slot, _)| {
                        *slot == mc_bamboo_protocol::packet::play::EquipmentSlot::Body
                    })))
            || self.enderman_carried.is_some()
            || self.leash_holder.is_some()
    }

    pub fn is_alive(&self) -> bool {
        self.health > 0.0
    }

    /// 活着、记着工作站的村民：`PoiCompetitorScan` 只可能把这样的实体当成竞争者。
    ///
    /// A live villager remembering a job site, the only kind of entity that
    /// `PoiCompetitorScan` can count as a competitor.
    pub fn holds_job_site(&self) -> bool {
        self.mob_type == MobType::Villager
            && self.is_alive()
            && self
                .villager
                .as_deref()
                .is_some_and(|villager| villager.job_site.is_some())
    }

    /// `LivingEntity.getArmorCoverPercentage()`：头、胸、腿、脚四个人形盔甲槽里非空的比例。
    ///
    /// `LivingEntity.getArmorCoverPercentage()`: the share of the four humanoid armour slots
    /// (head, chest, legs, feet) that hold something.
    pub fn armor_cover(&self) -> f32 {
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let worn = self
            .equipment
            .iter()
            .filter(|(slot, _)| {
                matches!(
                    slot,
                    EquipmentSlot::Head
                        | EquipmentSlot::Chest
                        | EquipmentSlot::Legs
                        | EquipmentSlot::Feet
                )
            })
            .count();
        worn as f32 / 4.0
    }

    /// `LivingEntity.getVisibilityPercent`：先算潜行和隐身，再乘适用于观察者的装备倍率。
    ///
    /// `LivingEntity.getVisibilityPercent`: apply sneaking and invisibility before equipment
    /// modifiers for the observer's entity type.
    pub fn visibility_percent(&self, observer: Option<i32>) -> f64 {
        let mut visibility = if self.shift_key_down { 0.8 } else { 1.0 };
        if self.invisible {
            visibility *=
                0.7 * f64::from(mc_bamboo_core::mth::java_max_f32(self.armor_cover(), 0.1));
        }
        equipment::visibility_with_equipment(
            visibility,
            observer,
            self.equipment.iter().map(|(slot, stack)| (*slot, stack)),
        )
    }

    /// 查询所在区块的实体刻状态和脚下方块，物种覆写决定是否需要这两个条件。
    /// Check chunk ticking and the feet block only when the species override needs them.
    pub fn pushable_at(
        &self,
        pos: BlockPos,
        vehicle: bool,
        ticking: impl FnOnce() -> bool,
        block: impl Fn(BlockPos) -> crate::BlockState,
    ) -> bool {
        self.is_pushable(vehicle, || {
            ticking()
                && !living::is_climbing(self.mob_type, self.spider_flags != 0, || {
                    let feet = *self.in_block_state.get_or_init(|| block(pos));
                    living::climbable_block(feet, self.fall_flying, || block(pos.below()))
                })
        })
    }

    /// 别人眼里这只生物的 `isPushable()`（[`MobType::pushable`]），不查方块：爬梯子和区块
    /// tick 两条由 `living` 给出。`vehicle` 是它有没有乘客。
    ///
    /// This mob's `isPushable()` as others see it ([`MobType::pushable`]) without reading blocks:
    /// the climbing and chunk-ticking checks come from `living`. `vehicle` says whether it carries
    /// passengers.
    pub fn is_pushable(&self, vehicle: bool, living: impl FnOnce() -> bool) -> bool {
        self.mob_type.pushable(
            self.is_alive(),
            vehicle,
            self.creaking.can_move,
            self.warden_digging,
            living,
        )
    }
}

/// `makeBrain(Brain.Packed.EMPTY)`：跑大脑的种类建一个新大脑（传感器延迟还没取），
/// 用目标选择器的种类是 `None`。
///
/// `makeBrain(Brain.Packed.EMPTY)`: a fresh brain for brain-driven kinds (sensor delays
/// not drawn yet), `None` for goal-driven kinds.
pub(crate) fn new_brain(kind: MobType) -> Option<Box<brain::Brain>> {
    match kind {
        MobType::Armadillo => Some(Box::new(armadillo::brain())),
        MobType::Goat => Some(Box::new(goat::brain())),
        MobType::Frog => Some(Box::new(frog::brain())),
        MobType::Tadpole => Some(Box::new(tadpole::brain())),
        kind if kind.is_camel() => Some(Box::new(camel::brain())),
        MobType::Axolotl => Some(Box::new(axolotl::brain())),
        MobType::Villager => Some(Box::new(villager_ai::brain(false, 0))),
        MobType::Nautilus | MobType::ZombieNautilus => Some(Box::new(nautilus_ai::brain(kind))),
        MobType::CopperGolem => Some(Box::new(copper_golem::brain())),
        MobType::Creaking => Some(Box::new(creaking_ai::brain())),
        MobType::Warden => Some(Box::new(warden_ai::brain())),

        MobType::Sniffer => Some(Box::new(sniffer::brain())),
        MobType::Breeze => Some(Box::new(breeze::brain())),
        MobType::HappyGhast => Some(Box::new(happy_ghast::brain())),
        MobType::Allay => Some(Box::new(allay_ai::brain())),
        MobType::Hoglin => Some(Box::new(hoglin_ai::hoglin_brain())),
        MobType::Zoglin => Some(Box::new(hoglin_ai::zoglin_brain())),
        MobType::Piglin => Some(Box::new(piglin_ai::brain())),
        MobType::PiglinBrute => Some(Box::new(piglin_ai::brute_brain())),
        _ => None,
    }
}

/// `Mth.createInsecureUUID(random)`：两个 `nextLong`，按版本 4 打标。
pub fn insecure_uuid(random: &mut JavaRandom) -> [u8; 16] {
    let most = (random.next_long() & -61441) | 16384;
    let least = (random.next_long() & 4_611_686_018_427_387_903) | i64::MIN;
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&most.to_be_bytes());
    bytes[8..].copy_from_slice(&least.to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Entity;
    use mc_bamboo_data::registries::attribute;

    #[test]
    fn mob_lookup_matches_the_registry_including_unmodelled_types() {
        let count = mc_bamboo_data::registries::entity_type::NAMES.len() as i32;
        for id in (0..=count).chain([i32::MIN, -1, i32::MAX]) {
            let expected = MobType::ALL
                .into_iter()
                .find(|kind| kind.entity_type() == id);
            assert_eq!(MobType::by_entity_type(id), expected, "id={id}");
        }
    }

    /// `DamageKind` 的每个 `#xxx` 判断都读生成的官方标签：各挑几个在 / 不在标签里的例子。
    ///
    /// Every `#xxx` check on `DamageKind` reads the generated vanilla tag; this
    /// samples members and non-members of each.
    #[test]
    fn damage_kind_tags_follow_the_vanilla_tags() {
        use DamageKind as D;
        assert!(D::Explosion.no_knockback());
        assert!(!D::PlayerAttack.no_knockback());
        assert!(!D::Sting.no_knockback());

        assert!(D::Generic.bypasses_armor());
        assert!(D::Starve.bypasses_armor());
        assert!(!D::MobAttack.bypasses_armor());

        assert!(D::Starve.bypasses_effects());
        assert!(!D::OutOfWorld.bypasses_effects());
        assert!(!D::Generic.bypasses_effects());

        assert!(D::SonicBoom.bypasses_enchantments());
        assert!(!D::OutOfWorld.bypasses_enchantments());
        assert!(!D::Generic.bypasses_enchantments());

        assert!(D::InFire.is_fire());
        assert!(D::SulfurCubeHot.is_fire());
        assert!(!D::Arrow.is_fire());

        assert!(D::Drown.no_impact());
        assert!(!D::Fall.no_impact());

        assert!(D::OutOfWorld.bypasses_resistance());
        assert!(D::GenericKill.bypasses_resistance());
        assert!(!D::MobAttack.bypasses_resistance());

        assert!(D::OutOfWorld.bypasses_invulnerability());
        assert!(D::GenericKill.bypasses_invulnerability());
        assert!(!D::MobAttack.bypasses_invulnerability());

        assert!(!D::MobAttack.bypasses_cooldown());

        assert!(D::MobAttackNoAggro.no_anger());
        assert!(!D::MobAttack.no_anger());

        assert!(D::Trident.panic_causes());
        assert!(D::MobAttack.panic_causes());
        assert!(!D::MobAttackNoAggro.panic_causes());
        assert!(!D::Thorns.panic_causes());

        assert!(D::Fall.is_fall());
        assert!(D::EnderPearl.is_fall());
        assert!(!D::MobAttack.is_fall());

        assert!(D::Explosion.is_explosion());
        assert!(D::PlayerExplosion.is_explosion());
        assert!(D::BadRespawnPoint.is_explosion());
        assert!(!D::MobAttack.is_explosion());

        assert!(D::Arrow.is_projectile());
        assert!(D::Thrown.is_projectile());
        assert!(D::WindCharge.is_projectile());
        assert!(!D::MobAttack.is_projectile());

        assert!(D::Magic.witch_resistant_to());
        assert!(D::IndirectMagic.witch_resistant_to());
        assert!(D::SonicBoom.witch_resistant_to());
        assert!(D::Thorns.witch_resistant_to());
        assert!(!D::MobAttack.witch_resistant_to());
    }

    /// `MobType` 的实体类型标签判断读官方标签：各挑几个在 / 不在标签里的例子。
    ///
    /// The `MobType` entity-type tag checks read the vanilla tags; this samples
    /// members and non-members of each.
    #[test]
    fn mob_type_tags_follow_the_vanilla_tags() {
        use MobType as M;
        assert!(!M::Stray.can_freeze());
        assert!(!M::PolarBear.can_freeze());
        assert!(!M::SnowGolem.can_freeze());
        assert!(!M::Skeleton.can_freeze());
        assert!(M::Bogged.can_freeze());
        assert!(M::Cow.can_freeze());

        assert!(M::Squid.can_breathe_under_water());
        assert!(M::Drowned.can_breathe_under_water());
        assert!(M::Zombie.can_breathe_under_water());
        assert!(!M::Cow.can_breathe_under_water());
        assert!(!M::Dolphin.can_breathe_under_water());

        assert!(M::Zombie.burns_in_daylight());
        assert!(M::Phantom.burns_in_daylight());
        assert!(M::ZombieHorse.burns_in_daylight());
        // 官方 `EntityTypes.ZOMBIE_HORSE` 的类别是 `MobCategory.MONSTER`，虽然它不是 `Enemy`。
        // Vanilla `EntityTypes.ZOMBIE_HORSE` is `MobCategory.MONSTER` though it is no `Enemy`.
        assert_eq!(
            M::ZombieHorse.mob_category(),
            mc_bamboo_data::spawning::MobCategory::Monster
        );
        assert!(!M::ZombieHorse.is_enemy());
        assert_eq!(
            M::SkeletonHorse.mob_category(),
            mc_bamboo_data::spawning::MobCategory::Creature
        );
        assert!(!M::Husk.burns_in_daylight());
        assert!(!M::Parched.burns_in_daylight());

        assert!(M::Breeze.deflects_projectiles());
        assert!(!M::Cow.deflects_projectiles());

        assert!(!M::Slime.can_control_vehicle());
        assert!(!M::SulfurCube.can_control_vehicle());
        assert!(M::Zombie.can_control_vehicle());
        assert!(M::Pillager.can_control_vehicle());

        assert!(M::Pillager.in_entity_tag("minecraft:raiders"));
        assert!(M::Witch.in_entity_tag("minecraft:raiders"));
        assert!(!M::Zombie.in_entity_tag("minecraft:raiders"));

        assert!(M::Pufferfish.in_entity_tag("minecraft:nautilus_hostiles"));
        assert!(!M::Cod.in_entity_tag("minecraft:nautilus_hostiles"));
    }

    /// 官方 `Zombie.createAttributes` 的四个覆盖值和元数据 index 都从字节码导出。
    #[test]
    fn zombie_attributes_and_metadata_match_the_official_values() {
        let zombie = Mob::new(MobType::Zombie);
        let cow = Mob::new(MobType::Cow);
        assert_eq!(zombie.attributes.value(attribute::MAX_HEALTH), 20.0);
        assert_eq!(zombie.attributes.value(attribute::FOLLOW_RANGE), 35.0);
        assert_eq!(
            zombie.attributes.value(attribute::MOVEMENT_SPEED),
            f64::from(0.23_f32)
        );
        assert_eq!(zombie.attributes.value(attribute::ATTACK_DAMAGE), 3.0);
        assert_eq!(zombie.attributes.value(attribute::ARMOR), 2.0);
        assert_eq!(cow.attributes.value(attribute::MAX_HEALTH), 10.0);
        assert_eq!(MobType::Zombie.dimensions(false), (0.6, 1.95, 1.74));
        assert_eq!(MobType::Zombie.dimensions(true), (0.49, 0.98, 0.775));
        assert_eq!(zombie.target_goals.goals.len(), 5);
        assert_eq!(zombie.goals.goals.len(), 7);
        assert_eq!(cow.target_goals.goals.len(), 0);
        assert!(!MobType::Husk.burns_in_daylight());
        assert!(MobType::Zombie.burns_in_daylight());
    }

    /// 幼年僵尸用布尔元数据并换速度修饰符；牛仍按 `age < 0`。
    #[test]
    fn baby_metadata_is_type_specific() {
        let mut zombie = Mob::new(MobType::Zombie);
        assert!(!zombie.is_baby());
        zombie.set_zombie_baby(true);
        assert!(zombie.is_baby());
        assert_eq!(
            zombie.attributes.value(attribute::MOVEMENT_SPEED),
            f64::from(0.23_f32) * 1.5
        );
        let mut cow = Mob::new(MobType::Cow);
        assert!(!cow.is_baby());
        cow.age = -24000;
        assert!(cow.is_baby());
        assert!(MobPublic::of(&cow, false, &[]).baby);
    }

    /// 存档往返保留僵尸的 `IsBaby` / `CanBreakDoors`，牛的键不串类型。
    #[test]
    fn zombie_nbt_round_trip_keeps_monster_fields() {
        let mut entity = Entity::zombie(Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.set_zombie_baby(true);
            mob.can_break_doors = true;
        });
        let row = entity.split();
        let tag = nbt::write_mob(&row).expect("write zombie");
        let mc_bamboo_nbt::Tag::Compound(entries) = &tag else {
            panic!("mob NBT is a compound");
        };
        let has = |key: &str| entries.iter().any(|(name, _)| name == key);
        assert!(has("IsBaby"));
        assert!(has("CanBreakDoors"));
        assert!(!has("Age"));
        assert!(!has("variant"));
        let loaded = nbt::read_mob(&tag, "minecraft:zombie", 7)
            .expect("read zombie")
            .expect("modelled");
        let mut rebuilt = loaded.into_entity();
        rebuilt.with_mob(|_, mob| {
            assert!(mob.is_baby());
            assert!(mob.can_break_doors);
            assert_eq!(mob.mob_type, MobType::Zombie);
        });
    }

    /// 嘎枝的注册事实、属性、尺寸、元数据缺省和 `home_pos` 存档。
    #[test]
    fn creaking_registry_facts() {
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::{entity_types, registries::entity_type as ids};

        let kind = MobType::Creaking;
        assert_eq!(MobType::by_name("minecraft:creaking"), Some(kind));
        assert_eq!(kind.entity_type(), ids::CREAKING);
        assert_eq!(kind.dimensions(false), (0.9, 2.7, 2.3));
        assert_eq!(kind.loot_table(), "minecraft:entities/creaking");
        assert_eq!(kind.xp_reward(), 0);
        assert_eq!(kind.spawn_egg(), mc_bamboo_data::items::CREAKING_SPAWN_EGG);
        let mob = Mob::new(kind);
        assert_eq!(
            mob.attributes
                .base(mc_bamboo_data::registries::attribute::MAX_HEALTH),
            entity_types::CREAKING_MAX_HEALTH
        );
        assert!(mob.creaking.can_move);
        assert!(!mob.creaking.active);
        assert_eq!(mob.creaking.home_pos, None);
        let home = BlockPos::new(1, 2, 3);
        assert_eq!(
            super::creaking::home_from_tag(&super::creaking::home_tag(home)),
            Some(home)
        );
    }

    /// 每种 `MobType` 的注册表 ID 必须两两不同，且能从 `by_entity_type` 反查回自己。
    /// 新增生物时若漏进 `ALL` 或撞了已有 ID，官方刷怪表条目会被映射错（或漏映射），
    /// `natural-spawn` 关键路径随即分叉。
    ///
    /// Every `MobType` must have a distinct registry id that resolves back to
    /// itself via `by_entity_type`. When a kind is added, omitting it from `ALL`
    /// or reusing an existing id mismaps (or drops) a vanilla spawn-table entry
    /// and diverges the `natural-spawn` critical path.
    #[test]
    fn mob_type_registry_ids_round_trip() {
        let mut seen = std::collections::BTreeSet::new();
        for kind in MobType::ALL {
            let id = kind.entity_type();
            assert!(
                seen.insert(id),
                "duplicate entity_type id {id} for {kind:?}"
            );
            assert_eq!(
                MobType::by_entity_type(id),
                Some(kind),
                "by_entity_type({id}) does not resolve to {kind:?}"
            );
        }
        assert_eq!(seen.len(), MobType::ALL.len());
    }

    #[test]
    fn dimension_table_matches_each_kind_and_age_bit_for_bit() {
        let bits = |(w, h, eye): (f32, f32, f32)| [w.to_bits(), h.to_bits(), eye.to_bits()];
        for kind in MobType::ALL {
            for baby in [false, true] {
                assert_eq!(
                    bits(kind.dimensions(baby)),
                    bits(kind.base_dimensions(baby)),
                    "{kind:?} baby={baby}"
                );
            }
        }
    }

    /// 守卫者 / 远古守卫者的注册事实：新增种类时别把名字、ID、掉落表和经验填错。
    ///
    /// Guardian / elder guardian registry facts: adding the kinds must not mistype
    /// their names, ids, loot tables or experience.
    #[test]
    fn guardian_registry_facts() {
        use mc_bamboo_data::registries::entity_type as ids;
        assert_eq!(
            MobType::by_name("minecraft:guardian"),
            Some(MobType::Guardian)
        );
        assert_eq!(
            MobType::by_name("minecraft:elder_guardian"),
            Some(MobType::ElderGuardian)
        );
        assert_eq!(MobType::Guardian.entity_type(), ids::GUARDIAN);
        assert_eq!(MobType::ElderGuardian.entity_type(), ids::ELDER_GUARDIAN);
        assert_eq!(
            MobType::Guardian.loot_table(),
            "minecraft:entities/guardian"
        );
        assert_eq!(
            MobType::ElderGuardian.loot_table(),
            "minecraft:entities/elder_guardian"
        );
        assert_eq!(MobType::Guardian.xp_reward(), 10);
        assert_eq!(MobType::ElderGuardian.xp_reward(), 10);
        assert!(MobType::Guardian.is_monster());
        assert!(MobType::Guardian.can_breathe_under_water());
        assert!(!MobType::Guardian.emits_movement_sounds());
    }

    /// 方案 13：`MobPublic::refresh_from` 与 `MobPublic::of` 逐字段一致，且未改动时
    /// 复用属性表 / 装备 / 乘客 / 村民缓冲。
    ///
    /// Plan 13: `MobPublic::refresh_from` matches `MobPublic::of` field for field,
    /// and reuses attribute / equipment / passenger / villager buffers when unchanged.
    #[test]
    fn mob_public_refresh_from_matches_of_and_reuses_buffers() {
        use mc_bamboo_data::registries::{attribute, mob_effect};
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        let mut zombie = Mob::new(MobType::Zombie);
        let mut vehicle = crate::entity::Entity::cow(mc_bamboo_core::Vec3::default());
        let mut public = MobPublic::of(&zombie, false, &vehicle.passengers);
        let attr_ptr = public.attributes.entries.as_ptr();

        // 标量变化：不触发属性表重建，保留原有缓冲指针。
        zombie.look.set_look_at(4.0, 1.0, 3.0, 30.0, 30.0);
        zombie.eye_height = 1.0;
        zombie.health = 12.5;
        zombie.x_rot = 15.0;
        zombie.y_head_rot = 45.0;
        zombie.visible_fire = true;
        zombie.aggressive = true;
        zombie
            .attributes
            .remove_modifier(attribute::MOVEMENT_SPEED, "minecraft:nonexistent");
        public.refresh_from(&zombie, true, &vehicle.passengers);
        assert_eq!(public, MobPublic::of(&zombie, true, &vehicle.passengers));
        assert_eq!(public.attributes.entries.as_ptr(), attr_ptr);

        // 改属性、效果、装备、名字、乘客：代数推进并刷新到位。
        zombie.attributes.set_base(attribute::MAX_HEALTH, 30.0);
        zombie.attributes.set_sprinting_modifier(true);
        let _ = zombie
            .effects
            .add(effects::EffectInstance::new(mob_effect::SPEED, 200));
        zombie
            .equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(1, 1));
        zombie.custom_name = Some(mc_bamboo_nbt::Tag::String("TestZombie".to_owned()));
        vehicle.passengers.push(99);
        public.refresh_from(&zombie, false, &vehicle.passengers);
        assert_eq!(public, MobPublic::of(&zombie, false, &vehicle.passengers));
        assert_eq!(public.attributes.entries.as_ptr(), attr_ptr);

        let equip_ptr = public.equipment.as_ptr();
        let pass_ptr = vehicle.passengers.as_ptr();
        let (entity, cached) = vehicle.split().into_entity_reusing();
        let row = entity.split_reusing(cached);
        assert_eq!(row.public.passengers.as_ptr(), pass_ptr);
        let vehicle = row.into_entity();
        // 再次只改标量：装备与乘客缓冲不重新分配。
        zombie.health = 5.0;
        public.refresh_from(&zombie, false, &vehicle.passengers);
        assert_eq!(public, MobPublic::of(&zombie, false, &vehicle.passengers));
        assert_eq!(public.equipment.as_ptr(), equip_ptr);
        assert_eq!(vehicle.passengers.as_ptr(), pass_ptr);

        // 村民 Box 复用。
        let mut villager = Mob::new(MobType::Villager);
        let mut vpublic = MobPublic::of(&villager, false, &[]);
        let vptr = vpublic.villager.as_deref().unwrap() as *const villager::VillagerPublic;
        villager.villager.xp = 42;
        villager.villager.sleeping = true;
        vpublic.refresh_from(&villager, false, &[]);
        assert_eq!(vpublic, MobPublic::of(&villager, false, &[]));
        assert_eq!(
            vpublic.villager.as_deref().unwrap() as *const villager::VillagerPublic,
            vptr
        );
    }

    /// `getVisibilityPercent`：隐身时按四个盔甲槽里穿了几件折算（不到 0.1 按 0.1），
    /// 手上的东西和马铠槽不算；潜行再乘 0.8。
    ///
    /// `getVisibilityPercent`: invisibility scales by how many of the four armour slots are
    /// worn (floored at 0.1), ignoring hands and the body slot; sneaking adds 0.8.
    #[test]
    fn visibility_counts_the_worn_armour_of_an_invisible_mob() {
        use mc_bamboo_data::{items, registries::mob_effect};
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        let mut villager = Mob::new(MobType::Villager);
        villager.equipment.set(
            EquipmentSlot::MainHand,
            ItemStack::new(items::IRON_HELMET, 1),
        );
        villager
            .equipment
            .set(EquipmentSlot::Body, ItemStack::new(items::IRON_HELMET, 1));
        assert_eq!(
            MobPublic::of(&villager, false, &[]).visibility_percent(None),
            1.0
        );
        villager
            .effects
            .add(effects::EffectInstance::with_amplifier(
                mob_effect::INVISIBILITY,
                600,
                0,
            ));
        let bare = MobPublic::of(&villager, false, &[]);
        assert_eq!(bare.armor_cover(), 0.0);
        assert_eq!(bare.visibility_percent(None), 0.7 * f64::from(0.1_f32));
        let mut worn = Vec::new();
        for (slot, item) in [
            (EquipmentSlot::Head, items::IRON_HELMET),
            (EquipmentSlot::Chest, items::IRON_CHESTPLATE),
            (EquipmentSlot::Legs, items::IRON_LEGGINGS),
            (EquipmentSlot::Feet, items::IRON_BOOTS),
        ] {
            villager.equipment.set(slot, ItemStack::new(item, 1));
            let public = MobPublic::of(&villager, false, &[]);
            worn.push((public.armor_cover(), public.visibility_percent(None)));
        }
        assert_eq!(
            worn,
            [
                (0.25, 0.7 * f64::from(0.25_f32)),
                (0.5, 0.35),
                (0.75, 0.7 * 0.75),
                (1.0, 0.7)
            ]
        );
        villager.shift_key_down = true;
        assert_eq!(
            MobPublic::of(&villager, false, &[]).visibility_percent(None),
            0.8 * 0.7
        );
    }

    /// `LivingEntity.resolveMobResponsibleForDamage`：`#no_anger_from_wind_charge` 里的生物挨了风弹
    /// 不记仇（玩家归属照记），挨别的照记；名单外的生物挨风弹也照记。
    ///
    /// `LivingEntity.resolveMobResponsibleForDamage`: a `#no_anger_from_wind_charge` mob keeps no
    /// grudge for a wind charge (the player credit stays) but does for anything else, and mobs
    /// outside the tag keep it for wind charges too.
    #[test]
    fn a_wind_charge_leaves_no_grudge_on_tagged_mobs() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        for (kind, damage, grudge) in [
            (MobType::Zombie, DamageKind::WindCharge, None),
            (MobType::Breeze, DamageKind::WindCharge, None),
            (MobType::CaveSpider, DamageKind::WindCharge, None),
            (MobType::Zombie, DamageKind::PlayerAttack, Some(7)),
            (MobType::Drowned, DamageKind::WindCharge, Some(7)),
            (MobType::Wolf, DamageKind::WindCharge, Some(7)),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut victim = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            let source = DamageSource {
                attacker: Some(7),
                attacker_is_player: true,
                attacker_uuid: Some([7; 16]),
                ..DamageSource::environment(damage)
            };
            let kept = victim.with_mob(|me, mob| {
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                living::blame_source_for_damage(me, mob, &mut ctx, &source);
                (mob.last_hurt_by_mob, mob.last_hurt_by_player)
            });
            assert_eq!(kept, Some((grudge, Some(7))), "{kind:?}");
        }
    }
}
