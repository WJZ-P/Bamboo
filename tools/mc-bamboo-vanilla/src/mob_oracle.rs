//! `mob-oracle`：官方牛和 Bamboo 的牛逐刻对拍。
//!
//! `MobOracle.java` 在假的 `ServerLevel` 里跑官方的牛，每个场景一行：场景本身（方块、
//! 牛的起点和随机源种子、玩家、中途的伤害）加上每一刻每头牛的位置、速度、四个朝向、
//! 生命、是否着地、路径节点、正在跑的目标、随机源状态等。这里用同一个场景重放，
//! 浮点按原始位比较，不留容差。
//!
//! Compares official cows with Bamboo's, tick by tick, bit for bit.
//!
//! 鱿鱼和发光鱿鱼有自己的场景（`--only squid_` / `--only glow`，见 `mob_oracle/squid.rs`）。
//!
//! 结尾打印实际重放了几行、几个场景；给了 `--only` 时再列出场景名，一个都没匹配到就报错。
//! 头部 `Mth` 数表的不一致单独计数，不占 `--show` 的名额。
//!
//! Squid and glow squid have their own scenes (`--only squid_` / `--only glow`, see
//! `mob_oracle/squid.rs`).
//!
//! The run ends by printing how many lines and scenes were replayed, listing the scene
//! names under `--only` and failing when nothing matched. Header `Mth` table mismatches
//! are counted apart and do not use up the `--show` slots.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, Container, EntityStore, EntityTables,
    Level, LevelRandom, LevelTables, World,
    entity::{
        Entities, Entity, EntityKind, EntityUid, JavaRandom, KindPublic,
        ctx::PlayerView,
        mob::{DamageSource, Mob, spawn},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_data::version;
use mc_bamboo_game::entity_tracking::{EntityTracking, Snapshot, event_packets};
use mc_bamboo_protocol::item::ItemStack;
use serde::Deserialize;

use crate::oracle::collect_log;

mod allay;
mod armor_stand;
mod arrow_deflect;
mod arrow_left_owner;
mod attached_followups;
mod attack_target;
mod axolotl_brain;
mod bat;
mod bee;
mod bee_ai;
mod bee_full;
mod bee_locate;
mod bee_release;
mod beehive_blast;
mod boat_bubble;
mod boat_collide;
mod boat_environment;
mod brain;
mod breeze;
mod catalyst_followups;
mod combat;
#[cfg(test)]
mod combat_items;
mod copper_golem;
mod creaking;
mod death_loot;
mod dispenser_bottle;
mod dripleaf;
mod egg;
mod ender_eye;
mod ender_pearl;
mod entity_splash;
mod equine;
mod explosion_followups;
mod firework;
mod fish;
mod fishing;
mod gen_spawn;
mod golem;
mod grazing;
mod guardian_scene;
mod hanging;
mod happy_ghast;
mod happy_ghast_ai;
mod honey;
mod husk_jockey;
mod interact_event;
mod leash;
mod lightning;
mod llama_spit;
mod minecart_activate;
mod minecart_water;
mod mob_visibility;
mod movement_emission;
mod natural_spawn;
mod nautilus;
pub(crate) mod navigation;
mod nether_mob;
mod ominous_item_spawner;
mod patrol_spawn;
mod phantom;
mod pig_ride;
mod piglin;
mod pillager;
mod player_armor;
mod player_events;
mod pressure_plate;
mod projectile;
mod projectile_attached;
mod projectile_contact;
mod projectile_shoot;
mod projectile_vehicle;
mod push_override;
mod raid;
mod sculk_catalyst;
mod sculk_sensor;
mod shield;
mod shot;
mod shulker;
mod shulker_lid_push;
mod skeleton_death;
mod skeleton_spawn;
mod small_mob;
mod spawner;
mod squid;
mod strider_spawn;
mod structure_spawn;
mod sulfur_cube;
mod thrown_scene;
mod thunder;
mod thunder_entity;
mod trial_spawner;
mod undead_horse;
mod vault;
mod vehicle_combat;
mod vehicle_container;
mod vehicle_dismount;
mod vehicle_melee;
mod vehicle_player_hurt;
mod village_spawn;
mod villager;
mod villager_life;
mod wandering_trader;
mod warden;
mod water_mob;
mod wind_charge;
mod wind_charge_last_hurt;
mod wind_charge_trigger;
mod witch_throw;
mod wither;
mod zombie_villager;

const MIN_Y: i32 = -64;
const MAX_Y: i32 = 319;
const USAGE: &str = "usage: mob-oracle <java> [--only PREFIX] [--show N]";

/// 自带的 base64 解码，避免为这个开发工具再引入一个依赖。
mod base64_stub {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn decode(input: &str) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut buffer = 0_u32;
        let mut bits = 0;
        for byte in input.bytes() {
            if byte == b'=' {
                break;
            }
            let value = ALPHABET
                .iter()
                .position(|&candidate| candidate == byte)
                .ok_or_else(|| format!("bad base64 byte {byte}"))? as u32;
            buffer = buffer << 6 | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buffer >> bits) as u8);
            }
        }
        Ok(out)
    }
}

/// `parrotShoulder`：官方假世界每刻输出左右肩品种、还在世界的鹦鹉及其位置。
///
/// `parrotShoulder`: vanilla emits both shoulder variants, the parrots still in
/// the world and their positions each tick.
#[derive(Debug, Deserialize)]
struct ParrotShoulderCase {
    name: String,
    removal: String,
    #[serde(rename = "playerX")]
    player_x: i64,
    #[serde(rename = "playerY")]
    player_y: i64,
    #[serde(rename = "playerZ")]
    player_z: i64,
    steps: Vec<ShoulderStep>,
}

#[derive(Debug, Deserialize)]
struct ShoulderStep {
    left: i32,
    right: i32,
    /// 每只在世界里的鹦鹉的 `[x, y, z]`（f64 原始位）。
    parrots: Vec<[i64; 3]>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Line {
    Header(Header),
    /// 官方 `ThrownTrident.ID_LOYALTY` / `ID_FOIL` 的元数据索引对照。
    ///
    /// Cross-check of the official `ThrownTrident.ID_LOYALTY` / `ID_FOIL` indices.
    TridentMetadata {
        loyalty: u8,
        foil: u8,
    },
    /// 官方 `ZombieVillager` 的三个元数据 index。
    ///
    /// Official `ZombieVillager` metadata indices.
    ZombieVillagerMetadata {
        converting: u8,
        data: u8,
        finalized: u8,
    },
    Case(Box<Case>),
    Projectile(Box<projectile::ProjectileCase>),
    Shot(shot::ShotCase),
    ArrowPickup(projectile::ArrowPickupCase),
    SkeletonDeath(skeleton_death::DeathCase),
    SkeletonSpawn(skeleton_spawn::SkeletonSpawnCase),
    EquineSpawn(equine::SpawnCase),
    EquineGroup(equine::GroupCase),
    EquineBreed(equine::BreedCase),
    EquineInteract(equine::InteractCase),
    EquineDeath(equine::DeathCase),
    EquineSave(equine::SaveCase),
    ParrotShoulder(ParrotShoulderCase),
    PigMount(pig_ride::MountCase),
    PigBoost(pig_ride::BoostCase),
    PigDismount(pig_ride::DismountCase),
    StriderMount(pig_ride::MountCase),
    StriderBoost(pig_ride::BoostCase),
    StriderDismount(pig_ride::DismountCase),
    LlamaSpit(Box<llama_spit::LlamaSpitCase>),
    Leash(Box<leash::LeashCase>),
    LeashEvent(leash::LeashEventCase),
    AttachedDestroy(leash::AttachedDestroyCase),
    HappyGhast(Box<happy_ghast::HappyGhastCase>),
    HappyGhastSave(happy_ghast::HappyGhastSaveCase),
    HappyGhastAi(Box<happy_ghast_ai::HappyGhastAiCase>),
    WitchThrow(Box<witch_throw::WitchThrowCase>),
    NaturalSpawn(natural_spawn::Case),
    PatrolSpawn(patrol_spawn::Case),
    VillageSpawner(Box<village_spawn::Case>),
    RaidScene(raid::Case),
    WanderingTraderSpawner(wandering_trader::SpawnerCase),
    WanderingTraderSave(wandering_trader::SaveCase),
    WanderingTraderScene(wandering_trader::SceneCase),
    StructureSpawn(structure_spawn::Case),
    GenSpawn(gen_spawn::Case),
    PandaGenes(PandaGenesCase),
    Frogspawn(egg::FrogspawnCase),
    Egg(Box<egg::EggCase>),
    EggThrow(egg::EggThrowCase),
    EggDispense(egg::EggDispenseCase),
    DispenserSpawnEgg(egg::DispenserSpawnEggCase),
    SpawnEggData(egg::SpawnEggDataCase),
    SquidEgg(egg::SquidEggCase),
    InteractEvent(interact_event::Case),
    DispenserMob {
        name: String,
        result: Vec<i32>,
    },
    DispenserBottle(dispenser_bottle::Case),
    EnderPearl(Box<ender_pearl::PearlCase>),
    PearlThrow(ender_pearl::PearlThrowCase),
    Squid(Box<squid::SquidCase>),
    Bat(Box<bat::BatCase>),
    Lightning(Box<lightning::LightningCase>),
    LightningCandidates(lightning::LightningCandidatesCase),
    SkeletonTrap(Box<lightning::TrapCase>),
    ThunderTarget(Box<thunder::ThunderTargetCase>),
    ThunderHit(Box<thunder::ThunderHitCase>),
    TrapGear(Box<lightning::TrapGearCase>),
    UndeadHorse(Box<undead_horse::UndeadHorseCase>),
    UndeadHorseSave(undead_horse::UndeadHorseSaveCase),
    UndeadHorseDeath(undead_horse::UndeadHorseDeathCase),
    Bee(Box<bee::BeeCase>),
    BeeAi(Box<bee_ai::BeeAiCase>),
    BeeDecor(bee::DecorCase),
    BeeFull(Box<bee_full::BeeFullCase>),
    BeeLocate(Box<bee_locate::BeeLocateCase>),
    BeeRelease(Box<bee_release::BeeReleaseCase>),
    BeehiveBlast(Box<beehive_blast::BeehiveBlastCase>),
    CreakingHeartBlast(Box<explosion_followups::CreakingHeartBlastCase>),
    MovingPistonDrop(Box<explosion_followups::MovingPistonDropCase>),
    BlastSpawnAfterBreak(Box<explosion_followups::BlastSpawnAfterBreakCase>),
    BlastMixed(Box<explosion_followups::BlastMixedCase>),
    AttachedProjectile(Box<attached_followups::AttachedProjectileCase>),
    VehicleDie(Box<attached_followups::VehicleDieCase>),
    CatalystAttached(Box<attached_followups::CatalystAttachedCase>),
    CreakingHeartTick(Box<attached_followups::CreakingHeartTickCase>),
    CatalystMobXp(Box<catalyst_followups::CatalystMobXpCase>),
    WoolOcclusion(Box<catalyst_followups::WoolOcclusionCase>),
    SculkSensorStepOn(Box<catalyst_followups::SculkSensorStepOnCase>),
    SculkShriekerStepOn(Box<catalyst_followups::SculkShriekerStepOnCase>),
    VehicleCombat(Box<vehicle_combat::VehicleCombatCase>),
    ProjectileAttached(Box<projectile_attached::ProjectileAttachedCase>),
    WindChargeLastHurt(Box<wind_charge_last_hurt::WindChargeLastHurtCase>),
    BoatBubble(Box<boat_bubble::BoatBubbleCase>),
    VehiclePlayerHurt(Box<vehicle_player_hurt::VehiclePlayerHurtCase>),
    ProjectileShoot(Box<projectile_shoot::ProjectileShootCase>),
    VehicleContainer(Box<vehicle_container::VehicleContainerCase>),
    PlayerEvents(Box<player_events::PlayerEventsCase>),
    VehicleDismount(Box<vehicle_dismount::VehicleDismountCase>),
    MinecartActivate(Box<minecart_activate::MinecartActivateCase>),
    MovementEmission(Box<movement_emission::MovementEmissionCase>),
    ShulkerLidPush(Box<shulker_lid_push::ShulkerLidPushCase>),
    MinecartWater(Box<minecart_water::MinecartWaterCase>),
    BoatCollide(Box<boat_collide::BoatCollideCase>),
    EntitySplash(Box<entity_splash::EntitySplashCase>),
    ArrowLeftOwner(Box<arrow_left_owner::ArrowLeftOwnerCase>),
    ProjectileLeftOwner(Box<arrow_left_owner::ProjectileLeftOwnerCase>),
    MobVisibility(mob_visibility::MobVisibilityCase),
    BoatEnvironment(Box<boat_environment::BoatEnvironmentCase>),
    ItemEnvironment(Box<boat_environment::ItemEnvironmentCase>),
    ProjectileVehicle(Box<projectile_vehicle::ProjectileVehicleCase>),
    VehicleMelee(Box<vehicle_melee::VehicleMeleeCase>),
    DeathLoot(Box<death_loot::DeathLootCase>),
    Golem(Box<golem::GolemCase>),
    GolemPattern(Box<golem::GolemPattern>),
    CopperGolem(Box<copper_golem::CopperGolemCase>),
    GolemAttackRoll(golem::GolemAttackRollCase),
    GolemSave(Box<golem::GolemSaveCase>),
    SmallMob(Box<small_mob::SmallMobCase>),
    SmallMobSave(small_mob::SmallMobSaveCase),
    Spawner(Box<spawner::SpawnerCase>),
    SulfurCube(Box<sulfur_cube::SulfurCubeCase>),
    SulfurCubeSave(sulfur_cube::SulfurCubeSaveCase),
    Combat(Box<combat::CombatCase>),
    SmallMobDeath(small_mob::SmallMobDeathCase),
    Creaking(Box<creaking::CreakingCase>),
    VillagerSpawn(villager::VillagerSpawnCase),
    VillagerSave(villager::VillagerSaveCase),
    VillagerDeath(villager::VillagerDeathCase),
    ZombieVillager(zombie_villager::Case),
    ZombieVillagerSave(zombie_villager::SaveCase),
    HuskJockey(husk_jockey::Case),
    StriderSpawn(strider_spawn::Case),
    VillagerBrain(Box<villager::VillagerBrainCase>),
    VillagerPoi(Box<villager::VillagerPoiCase>),
    VillagerPhase4(Box<villager::VillagerPhase4Case>),
    VillagerTrade(Box<villager::VillagerTradeCase>),
    VillagerLife(Box<villager_life::VillagerLifeCase>),
    AttackTarget(Box<attack_target::AttackTargetCase>),
    Guardian(Box<guardian_scene::GuardianCase>),
    Fish(Box<fish::FishCase>),
    PhantomSpawn(Box<phantom::PhantomSpawnCase>),
    Phantom(Box<phantom::PhantomCase>),
    AxolotlBrain(Box<axolotl_brain::Case>),
    WaterMob(Box<water_mob::WaterMobCase>),
    DolphinGrace(Box<water_mob::DolphinGraceCase>),
    /// 传送山羊时头部朝向相对身体的夹角：身体、目标朝向、官方夹出来的头部朝向（原始位）。
    ///
    /// The goat's head yaw clamp on teleport: body, target yaw and vanilla's clamped head
    /// yaw (raw bits).
    GoatHead {
        rows: Vec<[i32; 3]>,
    },
    Nautilus(Box<nautilus::NautilusCase>),
    AxolotlBreed(water_mob::AxolotlBreedCase),
    WindCharge(Box<wind_charge::WindChargeCase>),
    WindChargeTrigger(Box<wind_charge_trigger::WindChargeTriggerCase>),
    PressurePlate(Box<pressure_plate::PressurePlateCase>),
    Dripleaf(Box<dripleaf::DripleafCase>),
    Honey(Box<honey::HoneyCase>),
    FluidEntity(Box<honey::HoneyCase>),
    ThunderEntity(Box<thunder_entity::ThunderEntityCase>),
    ConversionLink(Box<thunder_entity::ConversionLinkCase>),
    ThunderVillager(Box<thunder_entity::ThunderVillagerCase>),
    PushOverride(Box<push_override::PushOverrideCase>),
    ThrownScene(Box<thrown_scene::ThrownSceneCase>),
    PotionThrow(Box<thrown_scene::PotionThrowCase>),
    PotionDispense(Box<thrown_scene::PotionDispenseCase>),
    Firework(Box<firework::FireworkCase>),
    FireworkSave(firework::FireworkSaveCase),
    Fishing(Box<fishing::FishingCase>),
    EnderEyeFlight(Box<ender_eye::EnderEyeFlightCase>),
    EnderEyeFramePush(Box<ender_eye::EnderEyeFramePushCase>),
    EnderEyeSave(ender_eye::EnderEyeSaveCase),
    BoneMeal(ender_eye::BoneMealCase),
    Harvest(ender_eye::HarvestCase),
    FireworkElytra(Box<firework::FireworkElytraCase>),
    ArrowDeflect(Box<arrow_deflect::ArrowDeflectCase>),
    ProjectileContact(Box<projectile_contact::Case>),
    BulletContact(Box<projectile_contact::BulletCase>),
    MeleeDeflect(Box<projectile_contact::MeleeCase>),
    OminousItemSpawner(Box<ominous_item_spawner::OminousItemSpawnerCase>),
    Hanging(Box<hanging::HangingCase>),
    TrialSpawner(Box<trial_spawner::TrialSpawnerCase>),
    Vault(Box<vault::VaultCase>),
    SculkSensor(sculk_sensor::SculkSensorCase),
    SculkSensorOrder(sculk_sensor::SculkSensorOrderCase),
    SculkShrieker(sculk_sensor::SculkShriekerCase),
    SculkCatalyst(sculk_catalyst::SculkCatalystCase),
    SculkCatalystSave(sculk_catalyst::SculkCatalystSaveCase),
    Warden(Box<warden::WardenCase>),
    WardenSave(warden::WardenSaveCase),
    WitherSave(wither::WitherSaveCase),
    WitherInvul(Box<wither::WitherInvulCase>),
    WitherExplode(Box<wither::WitherExplodeCase>),
    WitherSkull(Box<wither::WitherSkullCase>),
    WitherArrow(Box<wither::WitherArrowCase>),
    WitherDestroy(Box<wither::WitherDestroyCase>),
    Breeze(Box<breeze::BreezeCase>),
    NetherMob(Box<nether_mob::NetherMobCase>),
    ShulkerScene(Box<shulker::ShulkerCase>),
    Allay(Box<allay::AllayCase>),
    AllaySave(allay::AllaySaveCase),
    ArmorStandSave(armor_stand::ArmorStandSaveCase),
    ArmorStandScene(Box<armor_stand::ArmorStandCase>),
    DragonBehavior {
        name: String,
        frames: Vec<serde_json::Value>,
    },
    SpellcasterSave(SpellcasterSaveCase),
    End(End),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpellcasterSaveCase {
    kind: i32,
    filled: bool,
    nbt: String,
    reloaded: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PandaGenesCase {
    father_main: u8,
    father_hidden: u8,
    mother_main: u8,
    mother_hidden: u8,
    father_seed: i64,
    mother_seed: i64,
    baby_seed: i64,
    father_after: i64,
    mother_after: i64,
    baby_after: i64,
    baby_main: u8,
    baby_hidden: u8,
}

#[derive(Debug, Deserialize)]
struct Header {
    version: String,
    protocol: i32,
    tables: [i64; 2],
    asin: Vec<i64>,
    cos: Vec<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    first_id: i32,
    start_time: i64,
    blocks: Vec<[i32; 4]>,
    /// 0 号生物靴子槽的附魔（注册名、等级）；空串表示没有。
    ///
    /// Enchantment on mob 0's boots (registry name, level); empty means none.
    #[serde(default)]
    boot_enchantment: String,
    #[serde(default)]
    boot_enchantment_level: i32,
    cows: Vec<CowSetup>,
    players: Vec<PlayerSetup>,
    /// 马科场景：让这名玩家骑上 0 号生物，-1 表示没人骑。
    ///
    /// Equine scenes: this player rides mob 0; -1 means nobody rides.
    #[serde(default = "minus_one")]
    rider: i32,
    /// 骑乘场景：这名下标上的生物骑上另一名下标的生物，-1 表示没有生物骑乘。
    ///
    /// Riding scenes: this mob rides another; -1 means no mob-on-mob riding.
    #[serde(default = "minus_one")]
    ride_passenger: i32,
    #[serde(default = "minus_one")]
    ride_vehicle: i32,
    /// 第二位生物乘客（尸壳骆驼上的焦骸）。
    #[serde(default = "minus_one")]
    ride_passenger2: i32,
    /// 骑乘场景：所有生物都持久化，避开 `checkDespawn` 取数顺序的差异。
    ///
    /// Riding scenes: every mob is persistent, avoiding `checkDespawn` draw order.
    #[serde(default)]
    persisted: bool,
    /// 骑乘场景：所有生物都 `setNoAi(true)`。
    ///
    /// Riding scenes: every mob has `setNoAi(true)`.
    #[serde(default)]
    no_ai: bool,
    /// 骑乘场景：给这名下标的生物主手一把弓（骷髅骑士射箭），-1 表示不装备。
    #[serde(default = "minus_one")]
    bow_rider: i32,
    /// 骑乘场景：这一刻让指定乘客下车，之后两边各自寻路；-1 表示不下车。
    #[serde(default = "minus_one")]
    ride_dismount_tick: i32,
    #[serde(default = "minus_one")]
    ride_dismount_rider: i32,
    hurts: Vec<[i32; 4]>,
    #[serde(default)]
    summons: Vec<SummonSetup>,
    /// 刷怪蛋：（刻、生成格 x、y、z、`shouldOffsetYMore`）。
    #[serde(default)]
    eggs: Vec<[i32; 5]>,
    steps: Vec<Vec<CowStep>>,
    /// 每刻每头牛的全部出站包字节（base64，ID + 包体，不含帧长）。
    ///
    /// Per-tick outbound packet bytes for each cow, base64 of "id + body".
    #[serde(default)]
    packets: Option<Vec<Vec<String>>>,
    /// 每刻每头牛的同步标志位：`needsSync`、`syncPosition`、`syncVelocity`、
    /// `requiresPrecisePosition`、`isFallFlying`。
    #[serde(default)]
    sync_flags: Option<Vec<Vec<String>>>,
    /// 每刻新生成的掉落物和经验球。
    #[serde(default)]
    spawns: Option<Vec<Vec<Spawn>>>,
    /// 吃草场景：每刻 `blocks` 里每一格此刻的状态号，顺序相同。
    ///
    /// Grazing scenes: the current state id of every `blocks` cell per tick, same order.
    #[serde(default)]
    block_steps: Option<Vec<Vec<u32>>>,
    /// 蛙卵放下的刻和坐标。 / Tick and position of the frogspawn placement.
    #[serde(default)]
    laid_spawn: Option<[i32; 4]>,
    /// 整个场景刻循环里发出的游戏事件（`名字@x,y,z|来源|状态`，见 [`game_event_line`]），
    /// 只有打开比对的场景才有。
    ///
    /// Game events emitted by the whole tick loop (`name@x,y,z|source|state`, see
    /// [`game_event_line`]), present only for scenes that opt in.
    #[serde(default)]
    game_events: Option<Vec<String>>,
    /// 致死伤害的种类：0 玩家攻击，1 摔落，2 着火。
    #[serde(default)]
    death_kind: i32,
    /// 场景开始时给每头牛设的着火刻数。
    #[serde(default)]
    fire_ticks: i32,
    /// 场景开始时给每头牛设的 `OXYGEN_BONUS` 基础值；0 不动。
    ///
    /// The `OXYGEN_BONUS` base each cow starts with; 0 leaves it alone.
    #[serde(default)]
    oxygen_bonus: f64,
    /// 逐刻右键交互的结果（JSON 对象数组，直接序列化成 [`Interaction`]）。
    #[serde(default)]
    interactions: Option<Vec<Vec<Interaction>>>,
    /// 每项是（刻、牛下标、玩家下标、物品 ID、创造模式）。
    #[serde(default)]
    interact_actions: Vec<[i32; 5]>,
    /// 牛的效果动作：（刻、牛下标、0=add/1=clear-all、效果 ID、时长、等级）。
    #[serde(default)]
    cow_effect_actions: Vec<[i32; 6]>,
    /// 玩家受伤场景：难度、起始血量 / 吸收 / 消耗、装备和动作。
    #[serde(default)]
    difficulty: i32,
    /// 袭击行为场景：{centerX, centerY, centerZ, status(0 ongoing/1 victory/2 loss/3 stopped), started, active, groupsSpawned, omenLevel}。
    #[serde(default)]
    raid: Option<[i32; 8]>,
    /// 把 `blocks` 里的 POI 方块（床/钟/工作站）登记进 `poi` 表，袭击者穿村/村民认领会用到。
    #[serde(default)]
    poi: bool,
    /// 开局就占用的 POI 方块（床/钟/工作站），袭击者穿村的 `isVillage` 按占用计。
    #[serde(default)]
    poi_take: Vec<[i32; 3]>,
    /// 队长捡旗场景：开局放一件灾厄旗帜掉落物的位置（f64 位模式）。
    #[serde(default)]
    banner: Option<[i64; 3]>,
    /// 猪灵场景：开局一堆金锭掉落物（x、y、z 的 f64 位模式和数量）。
    #[serde(default)]
    gold_drop: Option<[i64; 4]>,
    /// 捡东西场景：所有生物 `setCanPickUpLoot(true)`，逐刻比装备列。
    ///
    /// Pickup scenes: every mob gets `setCanPickUpLoot(true)` and the equipment column is
    /// compared each tick.
    #[serde(default)]
    pickup_loot: bool,
    /// 开局放在地上的掉落物 {x, y, z 原始位, 物品 ID, 数量}：零速度、立刻可捡。
    ///
    /// Items on the ground at the start {x, y, z raw bits, item id, count}: motionless,
    /// pickable at once.
    #[serde(default)]
    ground_items: Vec<[i64; 5]>,
    /// 0 号玩家的睡觉脚本 {入睡刻, 醒来刻, 床头 x, y, z}，见 Java 一侧 `scriptSleep`。
    ///
    /// Player 0's sleep script {start tick, wake tick, bed head x, y, z}; see the Java
    /// `scriptSleep`.
    #[serde(default)]
    sleep_script: Option<[i32; 5]>,
    /// 猪灵场景：（刻、玩家下标、要不要视线）这一刻 `angerNearbyPiglins`。
    #[serde(default)]
    piglin_anger: Option<[i32; 3]>,
    /// 开局把生物放在地面上，躲开首刻寻路的 onGround 门槛。
    #[serde(default)]
    on_ground: bool,
    #[serde(default)]
    player_health: i32,
    #[serde(default)]
    player_absorption: i32,
    #[serde(default)]
    player_exhaustion: i32,
    #[serde(default)]
    player_actions: Vec<PlayerActionSetup>,
    #[serde(default)]
    player_equipment: Vec<[i32; 5]>,
    #[serde(default)]
    player_protection: Vec<[i32; 4]>,
    /// `player_protection` 四个等级用的附魔，缺省是保护。
    ///
    /// The enchantment of the four `player_protection` levels; protection by default.
    #[serde(default)]
    player_enchantment: Option<String>,
    #[serde(default)]
    player_steps: Option<Vec<Vec<String>>>,
    #[serde(default)]
    player_packets: Option<Vec<Vec<String>>>,
    /// 攻击场景的爆炸包旁观玩家位置，和它们逐刻收到的爆炸包（按旁观玩家、再按刻）。
    ///
    /// Attack scenes: explode watcher positions and the explode packets each received,
    /// per watcher, then per tick.
    #[serde(default)]
    explode_watchers: Vec<[f64; 3]>,
    #[serde(default)]
    watcher_packets: Vec<Vec<Vec<String>>>,
    /// 攻击场景：玩家 `attackStrengthTicker` 初值、疾跑 / 下落 / 着地状态、
    /// 主手附魔，以及横扫用的额外牛位置。
    ///
    /// Attack scenes: initial `attackStrengthTicker`, sprint / fall / ground,
    /// main-hand enchantments and extra cows for sweeping.
    #[serde(default)]
    attack_charge: i32,
    #[serde(default)]
    attack_sprint: bool,
    #[serde(default)]
    attack_fall: i64,
    #[serde(default)]
    attack_ground: bool,
    #[serde(default)]
    attack_enchants: Vec<(String, i32)>,
    /// 长矛场景：这一刻触发 `PiercingWeapon.attack`，-1 表示不触发。
    #[serde(default = "minus_one")]
    stab_tick: i32,
    /// 长矛场景：主手武器先用掉的耐久，0 不改。
    ///
    /// Spear scenes: durability already used on the main-hand weapon, 0 to leave it.
    #[serde(default)]
    attack_weapon_damage: i32,
    /// 长矛蓄力场景：这一刻 `startUsingItem` 开始蓄力，-1 不蓄力；前向速度是
    /// `setKnownMovement` 的 x 分量（方块 / tick）。
    #[serde(default = "minus_one")]
    kinetic_start: i32,
    #[serde(default)]
    kinetic_speed: i64,
    /// 1b 玩家生命场景的规则与动作。
    #[serde(default)]
    life: Option<LifeSetup>,
    /// 1b：重生序列里逐字节对照的关键包。
    #[serde(default)]
    key_packets: Option<Vec<Vec<String>>>,
    /// 1c：官方 `PlayerSpawnFinder.findSpawn` 的落位结果。
    #[serde(default)]
    spawn_result: Option<SpawnResult>,
    #[serde(default)]
    reinforcement: Option<[i64; 8]>,
    /// 僵尸场景注入的世界事实。
    #[serde(default)]
    sky_darken: i32,
    #[serde(default)]
    raining: bool,
    #[serde(default)]
    bright_outside: bool,
    #[serde(default)]
    monsters_burn: bool,
    /// 假世界的海平面，缺省是超平坦的 -63；溺尸的上浮和上岸目标读它。
    ///
    /// The fake world's sea level, -63 for superflat unless a scene overrides it;
    /// the drowned's swim-up and go-to-beach goals read it.
    #[serde(default = "minus_63")]
    sea_level: i32,
    /// 狐狸场景：像刷出来的狐狸一样带上捕猎目标（`Fox.setTargetGoals`）。
    ///
    /// Fox scenes: add the hunting goals like a spawned fox.
    #[serde(default)]
    fox_hunts: bool,
    /// 僵尸场景：玩家走游戏层真实的受伤链路（[`mc_bamboo_game::ReplayPlayers`]）。
    #[serde(default)]
    real_players: bool,
    /// 僵尸场景：主世界时钟的起始刻，`>= 0` 时天色、`MONSTERS_BURN` 和月相按真实时间线逐刻算。
    #[serde(default = "minus_one_i64")]
    clock_start: i64,
    /// 真实时间模式的雨强（f32 位）。
    #[serde(default)]
    rain: i32,
    /// 每只生物头上戴的物品 ID（0 是空）和初始耐久损耗。
    #[serde(default)]
    helmet: i32,
    #[serde(default)]
    helmet_damage: i32,
    /// 每刻生物发出的 `entity_event`、`set_equipment` 和 `swing_animation`（base64，按发生顺序）。
    #[serde(default)]
    mob_event_packets: Option<Vec<Vec<String>>>,
    #[serde(default)]
    pet_chat: Option<Vec<Vec<Vec<String>>>>,
    /// 每刻生物捡东西发的 `take_item_entity`：[掉落物, 捡的生物, 个数]。
    ///
    /// Per tick, the `take_item_entity` packets of mob pickups: [item, taker, count].
    #[serde(default)]
    takes: Option<Vec<Vec<[i32; 3]>>>,
    /// 僵尸场景：（刻、x、y、z、状态 ID），那一刻实体 tick 之前直接写进方块表。
    #[serde(default)]
    place_at: Vec<[i32; 5]>,
    /// 僵尸场景：第 `sleep_tick` 刻开头 0 号玩家右键床头 `bed`，官方结果是 `sleep_result`。
    #[serde(default = "minus_one")]
    sleep_tick: i32,
    #[serde(default)]
    bed: Option<[i32; 3]>,
    #[serde(default)]
    sleep_result: String,
    /// 0 号玩家是创造模式。
    #[serde(default)]
    player_creative: bool,
    /// 史莱姆场景：每刻分裂出来的小史莱姆（x、y、z、朝向的位，大小，血量的位）。
    ///
    /// Slime scenes: the children split off each tick (x, y, z and yaw bits, size, health bits).
    #[serde(default)]
    cube_splits: Option<Vec<Vec<[i64; 6]>>>,
    /// 僵尸场景每刻的 `levelEvent`（`[0, 事件, x, y, z, 数据]`）和
    /// `destroyBlockProgress`（`[1, 实体, x, y, z, 阶段]`），按发生顺序。
    #[serde(default)]
    level_events: Option<Vec<Vec<[i32; 6]>>>,
    /// 每刻 0 号玩家的状态：血量位、受伤冷却、受伤动画、死亡、着火刻数。
    #[serde(default)]
    zombie_player_states: Option<Vec<[i64; 5]>>,
    /// 每刻 0 号玩家自己收到的那几种包（受伤动画、战斗进出、死亡界面、血量）。
    #[serde(default)]
    zombie_player_packets: Option<Vec<Vec<String>>>,
    /// 盾牌 / 图腾场景：0 号玩家副手物品、开场已举刻数（-1 不举，更小的负数是那一刻才举）、
    /// 0 号生物主手物品。
    ///
    /// Shield / totem scenes: player 0's off-hand item, ticks already raised at the start
    /// (-1 not raised, a lower negative raises at that tick), mob 0's main-hand item.
    #[serde(default)]
    shield_setup: Option<[i32; 3]>,
    /// 盾牌 / 图腾场景逐刻的 `[[玩家], [0 号生物], ...]`，见 `ShieldScenes.state`。
    ///
    /// Per-tick `[[player], [mob 0], ...]` of the shield / totem scenes.
    #[serde(default)]
    shield_states: Option<Vec<Vec<Vec<i64>>>>,
    /// 盔甲场景：0 号玩家身上的盔甲（槽 0 脚 1 腿 2 胸 3 头、物品、耐久损耗、耐久附魔、
    /// 保护附魔、荆棘附魔），见 [`player_armor`]。
    ///
    /// Armour scenes: player 0's armour (slot 0 feet / 1 legs / 2 chest / 3 head, item,
    /// damage, unbreaking, protection, thorns); see [`player_armor`].
    #[serde(default)]
    player_armor: Vec<[i32; 6]>,
    /// 荆棘场景：生物身上的盔甲（生物下标、槽、物品、荆棘附魔等级），见 Java `ThornsScenes`。
    ///
    /// Thorns scenes: armour on mobs (mob index, slot, item, Thorns level); see Java
    /// `ThornsScenes`.
    #[serde(default)]
    mob_armor: Vec<[i32; 4]>,
    /// 荆棘场景：逐刻的受伤音、死亡音和荆棘音，见 [`hurt_sounds`]。
    ///
    /// Thorns scenes: per-tick hurt, death and thorns sounds; see [`hurt_sounds`].
    #[serde(default)]
    hurt_sounds: Option<Vec<Vec<[i64; 7]>>>,
    /// `hurt_sounds` 记的是全部音效，没有筛选。 / `hurt_sounds` holds every sound, unfiltered.
    #[serde(default)]
    all_sounds: bool,
    /// 僵尸类场景：逐刻的 `sendParticles`，见 [`sent_particles`]。
    ///
    /// Zombie-style scenes: the `sendParticles` calls per tick, see [`sent_particles`].
    #[serde(default)]
    sent_particles: Option<Vec<Vec<[i64; 10]>>>,
    /// 盔甲场景：每刻 0 号玩家四个盔甲槽的 (物品, 耐久损耗, 数量) 和护甲属性值的位。
    ///
    /// Armour scenes: player 0's four armour slots (item, damage, count) and the armour
    /// attribute bits, per tick.
    #[serde(default)]
    zombie_player_armor: Option<Vec<[i64; 13]>>,
    /// 盔甲场景：开局下落的铁砧所在格和它的实体随机种子。
    ///
    /// Armour scenes: the cell of the falling anvil and its entity random seed.
    #[serde(default)]
    anvil: Option<[i32; 3]>,
    #[serde(default)]
    anvil_seed: i64,
    /// TNT 场景：{x, y, z} 方块坐标，TNT 生成在方块底心。
    #[serde(default)]
    tnt: Option<[i32; 3]>,
    /// TNT 场景：逐刻 [x,y,z 的 f64 位, fuse]；爆炸后那刻起是 null。
    #[serde(default)]
    tnt_steps: Option<Vec<Option<[i64; 4]>>>,
    /// S2 玩家效果场景的规则与动作。
    #[serde(default)]
    effect_scene: Option<EffectScene>,
    /// S3 环境伤害场景的方块与起始状态。
    #[serde(default)]
    env_scene: Option<EnvScene>,
    /// S4 吃东西场景。
    #[serde(default)]
    consume_scene: Option<ConsumeScene>,
    /// S5 收纳袋长按逐件倒出场景。
    ///
    /// S5 fixture for pouring items out of a held bundle.
    #[serde(default)]
    bundle_use_scene: Option<BundleUseScene>,
    /// S6 山羊角场景。
    ///
    /// S6 goat horn fixture.
    #[serde(default)]
    horn_use_scene: Option<HornUseScene>,
    /// 大脑场景：玩家 0 疾跑的 [起, 止) 刻。
    ///
    /// Brain scenes: the [start, end) ticks in which player 0 sprints.
    #[serde(default)]
    sprint: Option<[i32; 2]>,
}

/// 1c 落脚点对拍的官方答案：坐标按 f64 原始位传，随机源末态逐位比。
/// Official answer of one landing case: positions as raw f64 bits and the
/// final random state.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnResult {
    x: i64,
    y: i64,
    z: i64,
    radius: i32,
    seed: i64,
    #[serde(default)]
    offset: i32,
    random_state: i64,
    game_type: i32,
    personal: Option<[i32; 3]>,
    missing: bool,
    spawn_at: [i32; 3],
}

/// Java 一侧 `playLife` 的场景描述。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifeSetup {
    keep_inventory: bool,
    immediate_respawn: bool,
    show_death_messages: bool,
    natural_regeneration: bool,
    xp_level: i32,
    inventory_items: Vec<i32>,
    vanishing_slots: Vec<i32>,
    death_tick: i32,
    respawn_tick: i32,
    death_kind: String,
    death_amount: i32,
    #[serde(default)]
    death_attacker: i32,
    #[allow(dead_code, reason = "start health also arrives as playerHealth bits")]
    #[serde(default)]
    start_health: f32,
    #[serde(default)]
    start_food: i32,
    #[serde(default)]
    start_saturation: i32,
    #[allow(
        dead_code,
        reason = "start exhaustion also arrives as playerExhaustion bits"
    )]
    #[serde(default)]
    start_exhaustion: f32,
    #[serde(default)]
    start_food_timer: i32,
    #[serde(default)]
    credit_hurt_tick: i32,
    #[serde(default)]
    death_fall_distance: i32,
    /// 假世界 `Level.random` 的种子；旧输出没有这一项，按 `FakeLevel.create` 的 1。
    #[serde(default)]
    level_random_seed: Option<i64>,
    #[allow(dead_code, reason = "noDeath is represented by a negative deathTick")]
    #[serde(default)]
    no_death: bool,
}

/// Java 一侧 `lifeStepJson`。
#[derive(Debug, Deserialize)]
struct PlayerLifeStepJson {
    hp: i32,
    abs: i32,
    ht: i32,
    hd: i32,
    cd: i32,
    lh: i32,
    food: i32,
    sat: i32,
    exh: i32,
    timer: i32,
    #[serde(rename = "xpLevel")]
    xp_level: i32,
    #[serde(rename = "xpTotal")]
    xp_total: i32,
    score: i32,
    dead: bool,
    #[serde(rename = "deathTime")]
    death_time: i32,
    #[serde(rename = "lastDeath")]
    last_death: Option<[i32; 3]>,
    #[allow(dead_code, reason = "entity random draws differ for death drops")]
    seed: i64,
}

impl PlayerLifeStepJson {
    fn matches(&self, ours: &mc_bamboo_game::PlayerLifeStep) -> bool {
        self.hp == ours.hp
            && self.abs == ours.abs
            && self.ht == ours.ht
            && self.hd == ours.hd
            && self.cd == ours.cd
            && self.lh == ours.lh
            && self.food == ours.food
            && self.sat == ours.sat
            && self.exh == ours.exh
            && self.timer == ours.timer
            && self.xp_level == ours.xp_level
            && self.xp_total == ours.xp_total
            && self.score == ours.score
            && self.dead == ours.dead
            && self.death_time == ours.death_time
            && self.last_death == ours.last_death
        // `random` 的种子在死亡时消耗的次数两边不完全一样
        // （官方 `Entity.spawnAtLocation` 用实体自己的随机源），
        // 逐刻状态里不比它；掉落物位置由 `spawns` 单独比。
    }
}

/// Java `PlayerAction` 的线上格式。`amount` / `at` 用原始位。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayerActionSetup {
    tick: usize,
    action: i32,
    kind: Option<String>,
    amount: i32,
    at: Option<[i64; 3]>,
    #[serde(default)]
    #[allow(
        dead_code,
        reason = "the Java action also names the cow for attack scenes"
    )]
    cow: i32,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Interaction {
    result: String,
    item: i32,
    count: i32,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Spawn {
    id: i32,
    x: i64,
    y: i64,
    z: i64,
    kind: String,
    #[serde(default)]
    item: i32,
    #[serde(default)]
    count: i32,
    #[serde(default)]
    value: i32,
    /// 幼崽的构造随机数、头部朝向和 UUID，作为场景起点原样交给 Bamboo。
    #[serde(default)]
    seed: Option<i64>,
    /// 大脑幼崽在洗牌种子和传感器起始延迟取数之前的随机源状态。
    ///
    /// A brain calf's random state before the shuffle seeds and sensor start delays.
    #[serde(default, rename = "brainSeed")]
    brain_seed: Option<i64>,
    #[serde(default)]
    hr: Option<i32>,
    /// 身体朝向：幼崽是 0，哞菇剪成的牛抄哞菇的。
    ///
    /// Body yaw: 0 for a calf, copied from the mooshroom for a converted cow.
    #[serde(default)]
    yr: Option<i32>,
    #[serde(default)]
    uuid: Option<String>,
    /// 幼鸡构造时抽的 `eggTime`，同样是场景起点。
    ///
    /// A chick's constructor `eggTime`, also a scene starting point.
    #[serde(default)]
    egg: Option<i32>,
    /// 新生熊猫在 `getBreedOffspring` 用没播种的随机源抽出的双基因，作为场景起点。
    ///
    /// A newborn panda's genes rolled on its unseeded random in `getBreedOffspring`,
    /// passed as a scene starting point.
    #[serde(default)]
    genes: Option<[u8; 2]>,
    #[serde(default)]
    trusted: Option<Vec<String>>,
    #[serde(default)]
    sleep: Option<i32>,
    /// 掉落物的耐久（只有 `drowned_reload_death_` 场景比，0 不写）。
    ///
    /// A dropped item's damage (compared only in `drowned_reload_death_` scenes; 0 is
    /// omitted).
    #[serde(default)]
    damage: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct SummonSetup {
    tick: usize,
    x: i64,
    y: i64,
    z: i64,
    nbt: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CowSetup {
    x: i64,
    y: i64,
    z: i64,
    yaw: i32,
    seed: i64,
    #[serde(default)]
    age: i32,
    /// 0 牛 / 1 僵尸 / 2 尸壳 / 3 猪 / 4 羊 / 5 鸡 / 6 兔 / 7 狐 / 8 狼；缺省按牛（旧场景）。
    ///
    /// 0 cow / 1 zombie / 2 husk / 3 pig / 4 sheep / 5 chicken / 6 rabbit / 7 fox / 8 wolf;
    /// cow when absent.
    #[serde(default)]
    kind: i32,
    /// 攻击场景里这头狼的主人是第几名玩家，-1 表示不是驯服狼。
    ///
    /// For attack scenes, the player index that owns this tamed wolf; -1 otherwise.
    #[serde(default = "minus_one")]
    owner: i32,
    /// 攻击场景目标牛（0 号）胸口穿的盔甲物品 ID，0 是空（破甲对拍用）。
    ///
    /// The chest armor item id of the target cow (index 0), 0 for none (breach oracle).
    #[serde(default)]
    chest: i32,
    /// 那件胸甲上的荆棘附魔等级，0 是没有（荆棘对拍用）。
    ///
    /// The Thorns level on that chestplate, 0 for none (thorns oracle).
    #[serde(default, rename = "chestThorns")]
    chest_thorns: i32,
    /// 僵尸场景的队伍编号，-1 不在队伍里。
    #[serde(default = "minus_one")]
    team: i32,
    /// 狐狸 `SleepGoal` 构造时取的倒计时，官方那一边报过来。
    ///
    /// The fox `SleepGoal` countdown drawn at construction, from the official side.
    #[serde(default)]
    sleep: i32,
    /// 羊的 `DATA_WOOL_ID` 起点。
    ///
    /// The sheep's starting `DATA_WOOL_ID`.
    #[serde(default)]
    wool: u8,
    /// 苦力怕的起始标志：第 0 位带电，第 1 位已点燃。
    ///
    /// Creeper start flags: bit 0 powered, bit 1 ignited.
    #[serde(default)]
    creeper: i32,
    /// 鸡的 `eggTime` 起点（官方在构造函数里用重设种子之前的随机源抽）。
    ///
    /// The chicken's starting `eggTime` (vanilla rolls it before the scene reseed).
    #[serde(default)]
    egg: i32,
    /// 鱿鱼构造时取的触手速度（`float` 原始位），0 表示不是鱿鱼。
    ///
    /// The squid's constructor-drawn tentacle speed (raw `float` bits); 0 for non-squids.
    #[serde(default)]
    tentacle: u32,
    /// 大脑传感器构造时取的起始延迟和犰狳的掉鳞甲计时（官方报过来）。
    ///
    /// The brain sensor start delays and armadillo scute timer drawn at construction.
    #[serde(default)]
    sensors: Vec<i64>,
    #[serde(default)]
    scute: i32,
    /// 马科的初始脾气，-1 表示用构造时的值。
    ///
    /// The equine's starting temper; -1 keeps the constructed value.
    #[serde(default = "minus_one")]
    temper: i32,
    /// 熊猫的显性 / 隐性基因 id。
    ///
    /// The panda's main and hidden gene ids.
    #[serde(default)]
    genes: Vec<u8>,
    /// 熊猫主手一开始拿的物品。
    ///
    /// The item a panda holds at the start.
    #[serde(default)]
    held: i32,
    /// 末影人搬着的方块状态 ID，0 表示空手。
    ///
    /// The block state an enderman carries; 0 means empty-handed.
    #[serde(default)]
    carried: i32,
    /// 海龟场景：开局带蛋标志。
    ///
    /// Turtle scenes: the starting has-egg flag.
    #[serde(default, rename = "turtleEgg")]
    turtle_egg: bool,
    /// 海龟场景：家方块（x, y, z）。
    ///
    /// Turtle scenes: the home block (x, y, z).
    #[serde(default, rename = "turtleHome")]
    turtle_home: [i32; 3],
}

#[derive(Debug, Deserialize)]
struct PlayerSetup {
    id: i32,
    x: i64,
    y: i64,
    z: i64,
    eye: i32,
    #[serde(default)]
    yaw: i32,
    #[serde(default)]
    pitch: i32,
    item: i32,
    #[serde(default)]
    looting: i32,
    /// 僵尸场景的队伍编号，-1 不在队伍里。
    #[serde(default = "minus_one")]
    team: i32,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct CowStep {
    #[serde(default)]
    species: i32,
    inheritance: Option<[i64; 6]>,
    #[serde(default)]
    chest_slots: usize,
    x: i64,
    y: i64,
    z: i64,
    dx: i64,
    dy: i64,
    dz: i64,
    yr: i32,
    xr: i32,
    hr: i32,
    br: i32,
    hp: i32,
    g: bool,
    rm: bool,
    w: bool,
    #[serde(default)]
    swimming: bool,
    fd: i64,
    nat: i32,
    ht: i32,
    dt: i32,
    fire: i32,
    air: i32,
    seed: i64,
    /// 穿胸甲的牛（破甲 / 荆棘对拍）胸甲的耐久损耗；没穿时官方不写，缺省 0。
    ///
    /// The chestplate damage of a cow in a chestplate (breach / thorns oracle); absent and
    /// 0 when bare.
    #[serde(default)]
    cd: i32,
    age: i32,
    love: i32,
    lh: bool,
    fr: i64,
    var: String,
    snd: String,
    uuid: String,
    lr: i64,
    goals: String,
    path: Option<Vec<i32>>,
    /// 僵尸场景专属；旧牛场景缺省 -1/false/0，比较时按类型跳过。
    #[serde(default = "minus_one")]
    target: i32,
    #[serde(default)]
    baby: bool,
    #[serde(default)]
    aggr: bool,
    #[serde(default, rename = "caravanHead")]
    caravan_head: Option<i32>,
    #[serde(default)]
    doors: bool,
    #[serde(default)]
    ph: i32,
    #[serde(default)]
    pht: i32,
    #[serde(default)]
    pcd: i32,
    /// 僵尸场景：整张方块表的散列，见 [`block_hash`]。
    #[serde(default)]
    bh: i64,
    /// 僵尸场景：头盔的耐久损耗（空是 -1）、数量和 `ARMOR` 属性值（f64 位）。
    #[serde(default)]
    hd: i32,
    #[serde(default)]
    hc: i32,
    #[serde(default)]
    armor: i64,
    #[serde(default, rename = "rabbitCarrotTicks")]
    rabbit_carrot_ticks: i32,
    #[serde(default, rename = "foxFlags")]
    fox_flags: i32,
    #[serde(default, rename = "foxMouth")]
    fox_mouth: i32,
    /// 山羊：尖叫、左角、右角、长跳姿势各一位；其余生物是 0。
    ///
    /// Goats: screaming, left horn, right horn and the long-jump pose, one bit each; 0
    /// for other mobs.
    #[serde(default)]
    goat: i32,
    /// 嗅探兽：`DATA_STATE` 的网络 ID；其余生物是 0。
    ///
    /// Sniffers: the `DATA_STATE` network id; 0 for other mobs.
    #[serde(default)]
    sniffer: i32,
    /// 狼：驯服标志、坐下命令、有没有主人、仇恨结束时刻、讨食、项圈、最大生命（位）。
    ///
    /// Wolves: tame flags, sit order, owner, anger end, begging, collar, max health bits.
    #[serde(default, rename = "wolfTame")]
    wolf_tame: i32,
    #[serde(default, rename = "wolfSit")]
    wolf_sit: bool,
    #[serde(default, rename = "wolfOwned")]
    wolf_owned: bool,
    #[serde(default, rename = "wolfAnger")]
    wolf_anger: i64,
    #[serde(default, rename = "wolfBeg")]
    wolf_beg: bool,
    #[serde(default, rename = "wolfCollar")]
    wolf_collar: i32,
    #[serde(default, rename = "wolfMaxHp")]
    wolf_max_hp: i64,
    /// 狼铠：BODY 槽的物品 id、耐久损耗、数量；没穿时全是 0。
    ///
    /// Wolf armour: BODY slot item id, damage and count; all 0 when unarmoured.
    #[serde(default, rename = "wolfBodyItem")]
    wolf_body_item: i32,
    #[serde(default, rename = "wolfBodyDamage")]
    wolf_body_damage: i32,
    #[serde(default, rename = "wolfBodyCount")]
    wolf_body_count: i32,
    /// 马科场景：`DATA_ID_FLAGS` 字节和脾气值，其余生物是 0。
    ///
    /// Equine scenes: the `DATA_ID_FLAGS` byte and the temper; 0 for other mobs.
    #[serde(default)]
    eq: i32,
    #[serde(default)]
    tmp: i32,
    /// 大脑快照：`活动|正在跑的行为|记忆`，不跑大脑的生物是空串。
    ///
    /// The brain dump `activities|running|memories`; empty for goal-driven mobs.
    #[serde(default)]
    brain: String,
    #[serde(default)]
    rider_count: usize,
    #[serde(default)]
    owner: Option<String>,
    /// 海龟逐刻状态；别的生物官方那侧不写这几个键，缺省全是 0 / false。
    ///
    /// Turtle per-tick state; the official side omits these keys for other mobs,
    /// so they default to 0 / false.
    #[serde(default, rename = "turtleEgg")]
    turtle_egg: i32,
    #[serde(default, rename = "turtleLaying")]
    turtle_laying: i32,
    #[serde(default, rename = "turtleLayCount")]
    turtle_lay_count: i32,
    /// `getCurrentDifficultyAt(pos).getEffectiveDifficulty()` 的 f32 位；
    /// `InhabitedTime` 场景逐刻比区域难度。
    #[serde(default)]
    ed: i32,
    #[serde(default, rename = "turtleGoingHome")]
    turtle_going_home: bool,
    #[serde(default, rename = "turtleHomeX")]
    turtle_home_x: i32,
    #[serde(default, rename = "turtleHomeY")]
    turtle_home_y: i32,
    #[serde(default, rename = "turtleHomeZ")]
    turtle_home_z: i32,
    /// 捡东西场景的装备列，见 [`equip_state`]；别的场景官方不写。
    ///
    /// The equipment column of pickup scenes, see [`equip_state`]; absent elsewhere.
    #[serde(default)]
    equip: Option<String>,
}

/// 走 Java 一侧 `playZombie` 的场景：僵尸，兔子、狐狸、狼，犰狳、山羊、青蛙、蝌蚪、
/// 骆驼，以及苦力怕、蜘蛛、洞穴蜘蛛、末影人、史莱姆、女巫和溺尸。
///
/// Scenes played by the Java `playZombie` driver: zombies, the wild animals,
/// armadillos, goats, frogs, tadpoles and camels, plus creepers, spiders, cave spiders,
/// endermen, slimes, witches and drowned.
fn zombie_style(name: &str) -> bool {
    [
        "activity_",
        "zombie_",
        "parched_",
        "rabbit_",
        "fox_",
        "wolf_",
        "armadillo_",
        "goat_",
        "frog_",
        "tadpole_",
        "camel_",
        "sniffer_",
        "polar_bear_fight_",
        "creeper_",
        "spider_",
        "cave_spider_",
        "enderman_",
        "tnt_blast_",
        "slime_",
        "magma_cube_",
        "wither_skeleton_",
        "zombified_piglin_",
        "piglin_",
        "witch_drink_",
        "pillager_",
        "drowned_",
        "skeleton_horse_",
        "shield_",
        "totem_",
        "strider_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

const fn minus_one_i64() -> i64 {
    -1
}

const fn minus_one() -> i32 {
    -1
}

const fn minus_63() -> i32 {
    -63
}

#[derive(Debug, Deserialize)]
struct End {
    cases: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct ZombieFacts {
    nether: bool,
    locates_structures: bool,
    halloween: bool,
    single_chunk: bool,
    cat_hut_left: Option<i32>,
    cat_hut_origin: bool,
    empty_egg_gift: bool,
    non_ticking_chunk: Option<mc_bamboo_core::ChunkPos>,
    /// 主世界时钟（真实时间模式逐刻推进，否则 0）。
    clock: i64,
    /// `WorldGenLevel.getSeed()`，史莱姆区块读它。
    ///
    /// `WorldGenLevel.getSeed()`, read for slime chunks.
    world_seed: i64,
    inhabited_time: i64,
    /// `InhabitedTime` 场景：逐刻按候选区块集合累加，并输出区域难度 `ed`。
    accumulates_inhabited: bool,
    can_see_sky: bool,
    /// 引雷对拍：只有这个坐标看不到天，用来钉死 `can_see_sky` 的采样点。
    /// 缺省时全部坐标都按 `can_see_sky` 返回。
    ///
    /// Channeling parity: only this position cannot see the sky, pinning down
    /// the `can_see_sky` sample position. When unset every position uses the
    /// global `can_see_sky` value.
    covered_sky_pos: Option<BlockPos>,
    exposed_sky_y: Option<i32>,
    sky_darken: i32,
    difficulty: i32,
    bright_outside: bool,
    monsters_burn: bool,
    sea_level: i32,
    raining: bool,
    /// 引雷场景：雷雨但不一定靠 `natural_spawn` 注入雷级别。
    ///
    /// Channeling scenes: a thunderstorm whose thunder level is injected
    /// directly rather than through `natural_spawn`.
    thundering: bool,
    /// 蜂巢对拍直接注入官方的 `BEES_STAY_IN_HIVE` 常量层。
    bees_stay: Option<bool>,
    /// 热群系 / 下界场景注入的 `SNOW_GOLEM_MELTS`。
    snow_golem_melts: bool,
    /// 村民日程活动（主世界时钟求值；`None` 时按 `clock` 现场算）。
    villager_activity: Option<mc_bamboo_blocks::entity::mob::brain::Activity>,
    baby_villager_activity: Option<mc_bamboo_blocks::entity::mob::brain::Activity>,
    /// 刷怪笼对拍：注入 (天空光, 方块光)，缺省用 MobLevel 的 `brightness` 默认值。
    ///
    /// Spawner parity: injected (sky, block) light; the default keeps the
    /// `MobLevel::brightness` defaults.
    spawner_light: Option<(i32, i32)>,
    /// 捡东西场景：快照多填一列装备。
    ///
    /// Pickup scenes: snapshots fill the equipment column.
    compare_equipment: bool,
    /// 睡觉脚本给 0 号玩家的状态（uid, 睡着没有, `sleepCounter`）。
    ///
    /// Player 0's state under the sleep script (uid, asleep, `sleepCounter`).
    player_sleep: Option<(i32, bool, i32)>,
    /// 试炼刷怪笼对拍给玩家挂的不祥效果：`(trial_omen, bad_omen_amplifier)`。
    ///
    /// Ominous effects on the trial spawner oracle player: `(trial_omen, bad_omen_amplifier)`.
    trial_spawner_omen: (bool, Option<i32>),
}

/// 给生物穿上带指定附魔的靴子，和官方场景的 `ItemStack.enchant` 一致。
fn set_enchanted_boots(
    mob: &mut mc_bamboo_blocks::entity::mob::Mob,
    enchantment: &str,
    level: i32,
) {
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    let id = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| {
            registry
                .entries
                .iter()
                .position(|entry| *entry == enchantment)
        })
        .expect("scene enchantment exists") as i32;
    let mut stack = ItemStack::new(mc_bamboo_data::items::DIAMOND_BOOTS, 1);
    let mut patch = ComponentPatch::from_opaque(&stack).unwrap_or_default();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(id, level)])),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    mob.equipment
        .set(mc_bamboo_protocol::packet::play::EquipmentSlot::Feet, stack);
}

/// 假世界：方块表、玩家表、世界随机源。和 `entity-oracle` 的那个同一个做法。
struct MobLevel {
    blocks: HashMap<BlockPos, BlockState>,
    random: LevelRandom,
    /// 战利品表的随机序列，世界种子为 0，和官方一侧一样。
    loot_sequences: mc_bamboo_loot::RandomSequences,
    /// 死亡时攻击者的主手抢夺等级，按玩家下标。
    looting: Vec<i32>,
    rules: mc_bamboo_blocks::BlockGameRules,
    /// 僵尸场景注入的天色 / 天气 / 环境属性；旧场景恒为缺省。
    facts: ZombieFacts,
    natural_spawn: Option<natural_spawn::SceneFacts>,
    /// 场景显式指定的群系；`None` 时退回 `natural_spawn` 的群系或平原。
    ///
    /// An explicit biome for the scene; falls back to `natural_spawn` or plains.
    biome: Option<i32>,
    redstone: mc_bamboo_blocks::RedstoneMemory,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    /// 游戏事件监听者登记表；只有幽匿感测体这类场景会用到。
    game_event_listeners: mc_bamboo_blocks::game_event::registry::GameEventListeners,
    /// 尖啸体场景的玩家监守者警告等级，按玩家 uid。
    warden_warnings: HashMap<
        mc_bamboo_blocks::entity::EntityUid,
        mc_bamboo_blocks::behaviour::misc::warden::WardenSpawnTracker,
    >,
    /// 尖啸体场景玩家身上黑暗效果剩下的刻数（`tryRespond` 给 260 刻）。
    darkness_ticks: i32,
    /// 常驻 POI 索引表；未登记的场景保持为空，查询返回空。
    ///
    /// Persistent POI store; stays empty for scenes that do not register POIs.
    poi: mc_bamboo_world::poi::PoiStore,
    entities: Entities,
    players: Vec<PlayerView>,
    /// 走真实受伤链路的玩家；有它时 `for_each_player` 和生物打玩家都交给它。
    game: Option<mc_bamboo_game::ReplayPlayers>,
    /// 逐刻累加的 `InhabitedTime`，和 Java 一侧同规则；区域难度读它。
    inhabited: HashMap<ChunkPos, i64>,
    /// 僵尸场景里生物的队伍，按 UUID。
    mob_teams: HashMap<[u8; 16], u32>,
    /// 改坏确认：`wasHurt` 一律当真。
    wrong_was_hurt: bool,
    /// 改坏确认 `zombie_hunger`：尸壳给的饥饿少一刻。
    short_hunger: bool,
    /// 改坏确认 `zombie_bed`：床的怪物检查一律放行。
    ignore_bed_monsters: bool,
    /// 改坏确认爆炸：位 0 跳过 `hurtEntities`，位 1 丢掉爆炸中心的 0.0625 抬升。
    explosion_break: u8,
    /// 铜傀儡搬运场景的容器槽位表（位置 → 槽位），Java 假世界里的铜箱子 / 箱子。
    /// 其余场景为空。`World::with_container` 与只读查询都走这一份。
    ///
    /// Container slots for copper golem transport scenes (mirrors the chests in the
    /// Java fake level). Empty for other scenes.
    containers: HashMap<BlockPos, Vec<ItemStack>>,
    /// `ContainerOpenersCounter.openCount`，铜傀儡排队判定用。
    container_open_counts: HashMap<BlockPos, i32>,
    /// 0 号玩家左右肩上的鹦鹉（选 A）：逐刻由 Bamboo 自己的目标 / 命令落地写这份状态。
    ///
    /// The fake world's player 0 shoulder parrots (option A), written step by step
    /// through Bamboo's own goal and command pipeline.
    shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState,
    /// 袭击行为场景注入的袭击快照；`raid_at` 就近返回它。
    raid: Option<mc_bamboo_blocks::entity::raid::RaidView>,
}

impl MobLevel {
    /// 真的方块战利品表：世界种子 0 的随机序列，表没有序列时取世界随机源。爆炸掉落带衰减时
    /// 多一个 `EXPLOSION_RADIUS`。
    ///
    /// The real block loot table with world-seed-0 random sequences (the level random when a
    /// table has none); decayed explosion drops add `EXPLOSION_RADIUS`.
    fn loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        explosion_radius: Option<f32>,
        source_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        let view = LootBlocks(&self.blocks);
        let params = mc_bamboo_loot::BlockDropParams {
            state,
            pos: (pos.x, pos.y, pos.z),
            level: &view,
            block_entity: None,
            breaker: source_type.map(mc_bamboo_loot::EntityView::new),
            tool: None,
            explosion_radius,
            luck: 0.0,
        };
        match mc_bamboo_loot::block_drops(&params, Some(&self.loot_sequences), self.random.source())
        {
            Ok(stacks) => stacks
                .iter()
                .map(|stack| mc_bamboo_protocol::item::ItemStack::new(stack.item, stack.count))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 按 `(x, y, z)` 规范序把当前 `blocks` 里的全部 POI 方块登记到常驻 `poi` 表中，
    /// 与 Java 侧 `FakeLevel.registerPoiFromBlocks()` 保持同一桶内插入序。
    ///
    /// Registers every POI block in `blocks` into the persistent `poi` store in
    /// canonical `(x, y, z)` order, matching Java `FakeLevel.registerPoiFromBlocks()`.
    pub(self) fn register_poi_from_blocks(&mut self) {
        let mut entries: Vec<(BlockPos, u32)> = self
            .blocks
            .iter()
            .map(|(&pos, &state)| (pos, state.0))
            .collect();
        entries.sort_by_key(|(pos, _)| (pos.x, pos.y, pos.z));
        for (pos, state) in entries {
            if let Some(kind) = mc_bamboo_data::poi::for_state(state) {
                self.poi.add(pos, kind);
            }
        }
    }
}

fn poi_occupancy(code: u8) -> Option<mc_bamboo_world::poi::Occupancy> {
    use mc_bamboo_world::poi::Occupancy;
    match code {
        0 => Some(Occupancy::HasSpace),
        1 => Some(Occupancy::IsOccupied),
        2 => Some(Occupancy::Any),
        _ => None,
    }
}

/// 把 `Case.raid` 的 `[i32; 8]` 配置转成 `RaidView`，供袭击行为场景的 `raid_at` 返回。
fn raid_view_from(raid: [i32; 8]) -> mc_bamboo_blocks::entity::raid::RaidView {
    let [cx, cy, cz, status, _started, active, groups_spawned, omen] = raid;
    let enchant_odds = match omen {
        2 => 0.1,
        3 => 0.25,
        4 => 0.5,
        5 => 0.75,
        _ => 0.0,
    };
    mc_bamboo_blocks::entity::raid::RaidView {
        id: 1,
        center: BlockPos::new(cx, cy, cz),
        has_first_wave_spawned: groups_spawned > 0,
        // Java 夹具把 `raidCooldownTicks` 清零，官方 `isBetweenWaves()` 恒为 false。
        is_between_waves: false,
        is_victory: status == 1,
        active: active != 0,
        is_over: status == 1 || status == 2,
        is_loss: status == 2,
        is_stopped: status == 3,
        enchant_odds,
        leaders: [0; 8],
        leader_count: 0,
    }
}

impl LevelTables for MobLevel {
    fn block_entities_table(&self) -> &BlockEntities {
        &self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        &mut self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        &self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }

    fn redstone_table(&self) -> &mc_bamboo_blocks::RedstoneMemory {
        &self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut mc_bamboo_blocks::RedstoneMemory {
        &mut self.redstone
    }

    fn game_event_listeners(
        &self,
    ) -> Option<&mc_bamboo_blocks::game_event::registry::GameEventListeners> {
        Some(&self.game_event_listeners)
    }

    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut mc_bamboo_blocks::game_event::registry::GameEventListeners> {
        Some(&mut self.game_event_listeners)
    }
}

impl EntityTables for MobLevel {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for MobLevel {
    fn cats_spawn_as_black(&self, pos: BlockPos) -> bool {
        self.facts.cat_hut_left.is_some_and(|left| {
            (left..=left + 6).contains(&pos.x)
                && (-63..=-57).contains(&pos.y)
                && (16..=24).contains(&pos.z)
        }) || (self.facts.cat_hut_origin
            && (0..=6).contains(&pos.x)
            && (0..=6).contains(&pos.y)
            && (0..=8).contains(&pos.z))
    }

    fn locates_structures(&self) -> bool {
        self.facts.locates_structures
    }

    fn chunk_is_loaded(&self, chunk: mc_bamboo_core::ChunkPos) -> bool {
        !self.facts.single_chunk || chunk == mc_bamboo_core::ChunkPos::new(0, 0)
    }

    fn chunk_ticks_entities(&self, chunk: mc_bamboo_core::ChunkPos) -> bool {
        self.facts.non_ticking_chunk != Some(chunk)
    }

    fn player_sleeping(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> bool {
        self.facts
            .player_sleep
            .is_some_and(|(who, asleep, _)| who == uid && asleep)
    }

    fn player_sleep_timer(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> i32 {
        self.facts
            .player_sleep
            .filter(|(who, _, _)| *who == uid)
            .map_or(0, |(_, _, timer)| timer)
    }

    fn raid_at(&self, pos: BlockPos) -> Option<mc_bamboo_blocks::entity::raid::RaidView> {
        self.raid.filter(|raid| {
            let dx = f64::from(raid.center.x - pos.x);
            let dy = f64::from(raid.center.y - pos.y);
            let dz = f64::from(raid.center.z - pos.z);
            dx * dx + dy * dy + dz * dz < 9216.0
        })
    }

    fn explosion_break(&self) -> u8 {
        self.explosion_break
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return BlockState(mc_bamboo_data::blocks::VOID_AIR);
        }
        self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, _flags: u32) -> bool {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return false;
        }
        let old = self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR);
        if state.is_air() {
            self.blocks.remove(&pos);
        } else {
            self.blocks.insert(pos, state);
        }
        let _ = self.poi.on_block_state_change(pos, old.0, state.0);
        true
    }

    /// 官方 `PoiManager.getInRange(#bee_home, center, radius, ANY)`，直接读常驻 `PoiStore`。
    /// 没登记 POI 的场景表为空，返回空表。
    ///
    /// Vanilla `PoiManager.getInRange(#bee_home, center, radius, ANY)` backed by the
    /// persistent `PoiStore`; empty when the scene registered no POIs.
    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        mc_bamboo_game::poi_query::bee_homes_in_range(&self.poi, center, radius)
            .into_iter()
            .map(|(_, pos)| pos)
            .collect()
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.poi.get_type(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        let Some(occupancy) = poi_occupancy(occupancy) else {
            return 0;
        };
        self.poi
            .get_count_in_range(|found| found == kind, center, radius, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        let occupancy = poi_occupancy(occupancy)?;
        self.poi.find_closest(
            |found| found == kind,
            position_filter,
            center,
            radius,
            occupancy,
        )
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        let Some(occupancy) = poi_occupancy(occupancy) else {
            return Vec::new();
        };
        self.poi
            .get_in_range(
                |found| (type_mask & (1_u32 << found)) != 0,
                center,
                radius,
                occupancy,
            )
            .into_iter()
            .map(|r| (r.kind, r.pos))
            .collect()
    }

    fn poi_take(&mut self, pos: BlockPos, type_mask: u32) -> bool {
        self.poi
            .take(
                |found| (type_mask & (1_u32 << found)) != 0,
                |_, p| p == pos,
                pos,
                1,
            )
            .is_some()
    }

    fn poi_release(&mut self, pos: BlockPos) -> bool {
        self.poi.release(pos)
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.poi
            .sections_to_village(mc_bamboo_world::light::SectionPos::of(pos))
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.poi.is_close_to_village(pos, sections)
    }

    fn is_unobstructed(&self, _boxes: &[mc_bamboo_blocks::Aabb]) -> bool {
        true
    }

    fn min_y(&self) -> i32 {
        MIN_Y
    }

    fn max_y(&self) -> i32 {
        MAX_Y
    }

    /// 官方夹具的 `FakeLevel.getSeaLevel()`：缺省超平坦 -63，场景可以覆盖。
    ///
    /// The Java fixture's `FakeLevel.getSeaLevel()`: superflat's -63 unless the scene
    /// overrides it.
    fn sea_level(&self) -> i32 {
        self.facts.sea_level
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        if self.facts.nether {
            &mc_bamboo_data::dimension::NETHER
        } else {
            &mc_bamboo_data::dimension::OVERWORLD
        }
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    fn block_game_rules(&self) -> mc_bamboo_blocks::BlockGameRules {
        self.rules
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        true
    }

    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        if let Some((sky, block)) = self.facts.spawner_light {
            return match layer {
                LightLayer::Sky => sky,
                LightLayer::Block => block,
            };
        }
        match layer {
            LightLayer::Sky => self.natural_spawn.as_ref().map_or(15, |scene| scene.sky),
            LightLayer::Block => self.natural_spawn.as_ref().map_or(0, |scene| scene.block),
        }
    }

    fn biome_id(&self, pos: BlockPos) -> i32 {
        if let Some(biome) = self.biome {
            return biome;
        }
        self.natural_spawn
            .as_ref()
            .map_or(mc_bamboo_data::registries::biome::PLAINS, |scene| {
                if scene.river_bank && pos.x >= 16 {
                    mc_bamboo_data::registries::biome::RIVER
                } else {
                    scene.biome
                }
            })
    }

    /// 混合群系在区块边界切换，夹具的两种查询取同一侧。
    ///
    /// Both queries switch biomes on the same chunk boundary in mixed scenes.
    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        self.biome_id(pos)
    }

    fn natural_spawn_table(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> &[mc_bamboo_data::spawning::MobSpawnerDef] {
        match &self.natural_spawn {
            Some(scene) if scene.full_table && category == scene.category => {
                mc_bamboo_data::spawning::for_biome_id(self.biome_id(pos)).mobs_to_spawn(category)
            }
            Some(scene) if category == scene.category => std::slice::from_ref(scene.entry),
            Some(_) => &[],
            None => {
                mc_bamboo_data::spawning::for_biome_id(self.biome_id(pos)).mobs_to_spawn(category)
            }
        }
    }

    fn sign(&self, _pos: BlockPos) -> Option<SignContent> {
        None
    }

    fn set_sign(&mut self, _pos: BlockPos, _content: SignContent) -> bool {
        false
    }

    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }

    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        let Some(slots) = self.containers.get_mut(&pos) else {
            return false;
        };
        let mut container = mc_bamboo_blocks::Slots::new(slots);
        f(&mut container);
        true
    }

    fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [ItemStack]),
    ) -> bool {
        let Some(slots) = self.containers.get_mut(&pos) else {
            return false;
        };
        if slots.len() != len {
            return false;
        }
        f(slots);
        true
    }

    fn slots_at(&self, pos: BlockPos) -> Vec<ItemStack> {
        self.containers.get(&pos).cloned().unwrap_or_default()
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.container_open_counts.get(&pos).copied().unwrap_or(0)
    }

    fn change_container_open_count(&mut self, pos: BlockPos, delta: i32) {
        let count = self.container_open_counts.entry(pos).or_default();
        *count = (*count + delta).max(0);
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        let mut out: Vec<_> = self
            .blocks
            .iter()
            .filter(|(pos, state)| {
                state.is_a(mc_bamboo_data::BlockAncestor::ChestBlock)
                    && (pos.x - center.x).abs() <= horizontal
                    && (pos.y - center.y).abs() <= vertical
                    && (pos.z - center.z).abs() <= horizontal
            })
            .map(|(pos, _)| *pos)
            .collect();
        out.sort_unstable();
        out
    }

    fn statue_custom_name(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        let _ = pos;
        None
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&PlayerView)) {
        if let Some(game) = &self.game {
            for player in game.views() {
                visit(&player);
            }
            return;
        }
        for player in &self.players {
            visit(player);
        }
    }

    fn player_visibility_equipment(
        &self,
        uid: mc_bamboo_blocks::entity::EntityUid,
    ) -> [Option<&ItemStack>; 8] {
        self.game
            .as_ref()
            .map_or([None; 8], |game| game.visibility_equipment(uid))
    }

    fn hurt_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: DamageSource,
        amount: f32,
        attacker: Option<&mc_bamboo_blocks::entity::EntityPublic>,
    ) -> Option<mc_bamboo_blocks::level::PlayerHit> {
        let game = self.game.as_mut()?;
        // 官方假世界里生物和玩家共用同一个 `level.random`：盔甲、盾牌从它取数。
        // The official fake level shares one `level.random` for armour and shields.
        let mut outcome = game
            .damage_level(&self.random)
            .hurt_player_now(target, source, amount, attacker)?;
        if self.wrong_was_hurt
            && let mc_bamboo_blocks::level::PlayerHit::Resolved(hit) = &mut outcome
        {
            hit.hurt = true;
        }
        Some(outcome)
    }

    fn finish_waking_hit(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: DamageSource,
        amount: f32,
        attacker: Option<&mc_bamboo_blocks::entity::EntityPublic>,
        accepted: mc_bamboo_blocks::level::AcceptedHit,
        spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    ) -> mc_bamboo_blocks::PlayerHurtNow {
        self.game
            .as_mut()
            .map(|game| {
                game.damage_level(&self.random)
                    .finish_waking_hit(target, source, amount, attacker, accepted, spot)
            })
            .unwrap_or_default()
    }

    fn apply_item_blocking_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: DamageSource,
        amount: f32,
    ) -> Option<(f32, Vec<mc_bamboo_blocks::level::PendingGameEvent>)> {
        let game = self.game.as_mut()?;
        Some(game.apply_item_blocking(target, source, amount, &self.random))
    }

    fn player_knockback_resistance_now(
        &self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<f64> {
        self.game.as_ref()?.knockback_resistance(target)
    }

    fn player_victim_effects_now(
        &self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<Vec<mc_bamboo_blocks::entity::post_attack::VictimEffect>> {
        self.game.as_ref()?.victim_effects(target)
    }

    fn damage_player_item_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        amount: i32,
    ) -> bool {
        // 耐久附魔和受伤一样从共用的 `level.random` 取数。
        // Unbreaking draws from the shared `level.random`, like the hurt path.
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        game.damage_level(&self.random)
            .damage_player_item_now(target, slot, amount)
    }

    fn player_random_float_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<f32> {
        let game = self.game.as_mut()?;
        game.damage_level(&self.random)
            .player_random_float_now(target)
    }

    fn push_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        push: mc_bamboo_core::Vec3,
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        game.push(target, push);
        true
    }

    /// 附着烟花加速：把速度写回夹具里那名玩家的 `PlayerView.delta`，让下一刻
    /// `ctx.player` 读到和官方 `setDeltaMovement` 一样的新速度。
    fn set_player_delta_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        delta: mc_bamboo_core::Vec3,
    ) -> bool {
        for player in &mut self.players {
            if player.uid == target {
                player.delta = delta;
                return true;
            }
        }
        false
    }

    fn knock_back_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        strength: f64,
        (dx, dz): (f64, f64),
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        game.knock_back(target, strength, dx, dz);
        true
    }

    fn ignite_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        ticks: i32,
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        game.ignite(target, ticks);
        true
    }

    fn lightning_fire_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        bolt: mc_bamboo_blocks::entity::EntityUid,
    ) -> bool {
        self.game.as_mut().is_some_and(|game| {
            game.damage_level(&self.random)
                .lightning_fire_player_now(target, bolt)
        })
    }

    fn give_player_effect_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        instance: &mc_bamboo_blocks::entity::mob::effects::EffectInstance,
        _source: Option<mc_bamboo_blocks::entity::mob::effects::EffectSource>,
    ) -> bool {
        // 尖啸体的黑暗：没有真实玩家时在这里记下剩余刻数。
        if instance.effect == mc_bamboo_data::registries::mob_effect::DARKNESS {
            self.darkness_ticks = self.darkness_ticks.max(instance.duration);
            return true;
        }
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        if mc_bamboo_blocks::entity::mob::effects::is_instantaneous(instance.effect) {
            return false;
        }
        let mut instance = instance.clone();
        if self.short_hunger {
            // 改坏确认：尸壳的饥饿少给一刻。
            instance.duration -= 1;
        }
        game.give_effect(target, instance);
        true
    }

    fn heal_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        amount: f32,
    ) -> bool {
        let Some(game) = self.game.as_mut() else {
            return false;
        };
        game.heal(target, amount);
        true
    }

    fn warn_warden(
        &mut self,
        _pos: BlockPos,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<i32> {
        self.warden_warnings.entry(target).or_default().try_warn()
    }

    fn teleport_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        position: Vec3,
        _portal_cooldown: bool,
    ) -> Option<mc_bamboo_blocks::entity::thrown_egg::PearlTeleport> {
        self.game.as_mut()?.teleport(target, position);
        Some(Default::default())
    }

    fn sky_darken(&self) -> i32 {
        self.facts.sky_darken
    }

    fn difficulty_id(&self) -> i32 {
        self.facts.difficulty
    }

    fn is_bright_outside(&self) -> bool {
        self.facts.bright_outside
    }

    fn monsters_burn(&self) -> bool {
        self.facts.monsters_burn
    }

    fn villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        self.facts
            .villager_activity
            .unwrap_or_else(|| mc_bamboo_blocks::sky::villager_activity(self.facts.clock))
    }

    fn baby_villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        self.facts
            .baby_villager_activity
            .unwrap_or_else(|| mc_bamboo_blocks::sky::baby_villager_activity(self.facts.clock))
    }

    fn block_weather(&self) -> mc_bamboo_blocks::BlockWeather {
        mc_bamboo_blocks::BlockWeather {
            rain_level: if self.facts.raining { 1.0 } else { 0.0 },
            thunder_level: if self.facts.thundering
                || self
                    .natural_spawn
                    .as_ref()
                    .is_some_and(|scene| scene.thunder)
            {
                1.0
            } else {
                0.0
            },
        }
    }
    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.facts.can_see_sky
            && self.facts.covered_sky_pos != Some(pos)
            && self.facts.exposed_sky_y.is_none_or(|y| pos.y == y)
    }

    fn is_raining_at(&self, _pos: BlockPos) -> bool {
        self.facts.raining
    }

    fn snow_golem_melts(&self, _pos: BlockPos) -> bool {
        self.facts.snow_golem_melts
    }

    fn clock_ticks(&self) -> i64 {
        self.facts.clock
    }

    fn world_seed(&self) -> i64 {
        self.facts.world_seed
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.mob_teams.get(uuid).copied()
    }

    fn inhabited_time(&self, chunk: ChunkPos) -> i64 {
        self.inhabited
            .get(&chunk)
            .copied()
            .unwrap_or(self.facts.inhabited_time)
    }

    fn monster_prevents_rest(&self, pos: BlockPos, player: [u8; 16]) -> bool {
        if self.ignore_bed_monsters {
            return false;
        }
        mc_bamboo_blocks::monster_prevents_rest_in(self, pos, player)
    }

    fn bees_stay_in_hive(&self) -> bool {
        self.facts.bees_stay.unwrap_or_else(|| {
            self.facts.raining || mc_bamboo_blocks::sky::bees_stay_in_hive(self.facts.clock)
        })
    }

    fn enchant_mob_spawn_equipment(&self, stack: &mut ItemStack, special: f32) {
        skeleton_spawn::enchant_equipment(stack, special, self.random.source());
    }

    fn enchant_mob_spawn_equipment_from(
        &self,
        stack: &mut ItemStack,
        special: f32,
        random: &dyn mc_bamboo_blocks::random::RandomSource,
    ) {
        skeleton_spawn::enchant_equipment(stack, special, random);
    }

    fn is_halloween(&self) -> bool {
        self.facts.halloween
    }

    /// `Block.dropFromBlockInteractLootTable`：收获表不读交互实体，这里不给。
    /// The harvest tables never read the interacting entity, so none is given.
    fn block_interact_loot(
        &mut self,
        table: &str,
        state: BlockState,
        pos: BlockPos,
        _interacting: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        let Ok(table) = mc_bamboo_loot::LootData::built_in().table(table) else {
            return Vec::new();
        };
        let view = LootBlocks(&self.blocks);
        let params = mc_bamboo_loot::LootParams {
            level: Some(&view),
            origin: Some(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            )),
            block_state: Some(state),
            ..Default::default()
        };
        table
            .get_random_items_with_seed(
                &params,
                0,
                Some(&self.loot_sequences),
                self.random.source(),
            )
            .map(|stacks| {
                stacks
                    .iter()
                    .map(|stack| mc_bamboo_protocol::item::ItemStack::new(stack.item, stack.count))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `Block.getDrops`：破门时门的下半被形状更新拆掉，掉一扇门（官方 `dropResources`）；
    /// 凋灵破方块时凋灵是 `THIS_ENTITY`。
    fn block_loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.loot_drops(state, pos, None, breaker_type)
    }

    /// `BlockBehaviour.onExplosionHit` 的 `getDrops`（`DESTROY`，不带 `EXPLOSION_RADIUS`）。
    fn explosion_block_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.loot_drops(state, pos, None, source_type)
    }

    /// 同上，`DESTROY_WITH_DECAY` 带 `EXPLOSION_RADIUS`。 / As above with `EXPLOSION_RADIUS`.
    fn explosion_block_drops_decayed(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        radius: f32,
        source_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.loot_drops(state, pos, Some(radius), source_type)
    }

    /// `AbstractVillager.getOffers()` 的懒生成：和游戏层同一个求值，随机序列是世界种子 0 的
    /// 那一套（官方假服务器的 `getRandomSequence` 也是种子 0）。
    ///
    /// The lazy `AbstractVillager.getOffers()`: the game layer's evaluation on the
    /// world-seed-0 sequences (the official fake server's `getRandomSequence` uses seed 0).
    fn merchant_offers(
        &mut self,
        request: &mc_bamboo_blocks::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        Some(mc_bamboo_game::merchant::generate_offers(
            request,
            mc_bamboo_loot::LootData::built_in(),
            &self.loot_sequences,
        ))
    }

    /// `LivingEntity.dropFromLootTable`：官方一侧用真的 `minecraft:entities/cow` 表，
    /// 世界种子 0 的随机序列，攻击者的主手带抢夺等级。
    ///
    /// Matches `LivingEntity.dropFromLootTable` on the official side: the real
    /// cow table, a world-seed-0 random sequence and the killer's looting level.
    fn mob_loot_drops(
        &mut self,
        loot: mc_bamboo_blocks::entity::mob::MobDeathLoot,
        victim_entity: &mc_bamboo_blocks::entity::Entity,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        let origin = victim_entity.position;
        use mc_bamboo_data::registries::entity_type;
        use mc_bamboo_loot::{
            DamageSourceView, EntityDeathParams, EntityView, LootStack, Position,
            entity_death_drops,
        };
        let mut victim = EntityView::new(loot.victim.entity_type());
        victim.is_living = true;
        victim.is_on_fire = loot.on_fire;
        victim.position = Some(Position::new(origin.x, origin.y, origin.z));
        describe_farm_animal(&mut victim, loot.victim, loot.wool, None);
        let player = |uid| {
            let index = self.players.iter().position(|p| p.uid == uid)?;
            let mut view = EntityView::new(mc_bamboo_data::registries::entity_type::PLAYER);
            view.is_living = true;
            if let Some(&level) = self.looting.get(index)
                && level > 0
            {
                let mut held = LootStack::new(mc_bamboo_data::items::DIAMOND_SWORD, 1);
                let mut enchants = std::collections::BTreeMap::new();
                enchants.insert("minecraft:looting".to_owned(), level);
                held.set_enchantment_levels(mc_bamboo_loot::ENCHANTMENTS_COMPONENT, enchants);
                view.equipment[mc_bamboo_loot::EquipmentSlot::Mainhand.index()] = Some(held);
            }
            Some(view)
        };
        let source = loot.source;
        if loot.victim.is_slime_like() {
            victim.cube_mob_size = Some(loot.cube_size);
        }
        // `type_specific/raider`：没有袭击，`has_raid` 恒假；队长由生物一侧算好带过来。
        // `type_specific/raider`: no raids, so `has_raid` stays false; the mob side
        // supplies the captain flag.
        victim.is_raider = loot.victim.is_raider();
        victim.is_captain = loot.captain;
        // 生物打死生物：攻击者按伤害来源带的类型建。
        // A mob killing a mob: the attacker comes from the type carried by the source.
        let typed = source.attacker_type.map(|kind| {
            let mut view = EntityView::new(kind);
            view.is_living = true;
            // 和游戏层一样，青蛙攻击者带上 `frog/variant` 组件（岩浆怪的蛙明灯按它选）。
            // Like the game layer, a frog attacker carries its `frog/variant` component
            // (the magma cube's froglight depends on it).
            if let Some(variant) = source.attacker_frog_variant() {
                view.components.insert(
                    "minecraft:frog/variant".to_owned(),
                    serde_json::Value::String(
                        mc_bamboo_blocks::entity::mob::frog::variant_key(variant).into_owned(),
                    ),
                );
            }
            view
        });
        let attacker = source.attacker.and_then(player).or(typed);
        // 直接实体是正在落地的投射物时按伤害来源带的类型建（大火球打死恶魂掉唱片要它）。
        // A projectile landing its hit is built from the type the source carries (the
        // ghast's disc needs the large fireball).
        let direct = source.direct.and_then(player).or_else(|| {
            source.direct_type().map(EntityView::new).or_else(|| {
                source
                    .projectile_motion
                    .map(|_| EntityView::new(entity_type::ARROW))
            })
        });
        let last_damage_player = match loot.recent_player {
            Some(uuid) => self
                .players
                .iter()
                .find(|p| p.uuid == Some(uuid))
                .map(|p| p.uid),
            None => loot.recent_player_id,
        }
        .and_then(player);
        let params = EntityDeathParams {
            entity: victim,
            origin: Position::new(origin.x, origin.y, origin.z),
            damage_source: DamageSourceView {
                damage_type: source.kind.registry_id().unwrap_or_default(),
                direct_entity: direct.clone().map(Box::new),
                source_entity: attacker.clone().map(Box::new),
                is_direct: source.direct == source.attacker,
            },
            attacking_entity: attacker,
            direct_attacking_entity: direct,
            last_damage_player,
            luck: 0.0,
            level: None,
        };
        let table = loot
            .loot_table
            .as_deref()
            .unwrap_or_else(|| loot.victim.loot_table());
        let mut stacks: Vec<_> = match entity_death_drops(
            table,
            &params,
            loot.loot_table_seed,
            Some(&self.loot_sequences),
            self.random.source(),
        ) {
            Ok(stacks) => stacks
                .iter()
                .map(|stack| mc_bamboo_protocol::item::ItemStack::new(stack.item, stack.count))
                .collect(),
            Err(_) => Vec::new(),
        };
        if let Some(carried) = loot.carried {
            let drops = params
                .carried_block_drops(
                    carried,
                    None,
                    Some(&self.loot_sequences),
                    self.random.source(),
                )
                .expect("carried block table");
            stacks.extend(
                drops
                    .into_iter()
                    .map(|s| mc_bamboo_protocol::item::ItemStack::new(s.item, s.count)),
            );
        }
        stacks
    }

    fn entity_loot_drops(
        &mut self,
        request: mc_bamboo_blocks::entity::mob::EntityLootRequest,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        use mc_bamboo_loot::{EntityLootParams, EntityView, LootStack, Position};
        if self.facts.empty_egg_gift && request.table == "minecraft:gameplay/chicken_lay" {
            return Vec::new();
        }
        let mut entity = EntityView::new(request.kind.entity_type());
        entity.is_living = true;
        let origin = Position::new(request.origin.x, request.origin.y, request.origin.z);
        entity.position = Some(origin);
        describe_farm_animal(
            &mut entity,
            request.kind,
            request.wool,
            Some(request.variant),
        );
        let params = EntityLootParams {
            entity,
            origin,
            tool: request
                .tool
                .as_ref()
                .map(|stack| LootStack::new(stack.item, stack.count)),
            level: None,
        };
        match mc_bamboo_loot::entity_loot_drops(
            request.table,
            &params,
            Some(&self.loot_sequences),
            self.random.source(),
        ) {
            Ok(stacks) => stacks
                .iter()
                .map(|stack| mc_bamboo_protocol::item::ItemStack::new(stack.item, stack.count))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn trial_spawner_players(
        &self,
        pos: BlockPos,
        range: f64,
    ) -> Vec<mc_bamboo_blocks::level::TrialSpawnerPlayer> {
        let views: Vec<PlayerView> = if let Some(game) = &self.game {
            game.views()
        } else {
            self.players.clone()
        };
        let mut out = Vec::new();
        for player in &views {
            // 和游戏层同一个筛选，对拍比的就是真实服务端的条件。
            // The game layer's own filter, so the oracle checks the real condition.
            if !mc_bamboo_blocks::level::trial_spawner_detects(
                pos,
                range,
                player.position,
                player.creative,
                player.spectator,
            ) {
                continue;
            }
            let eye = Vec3::new(
                player.position.x,
                player.position.y + f64::from(player.eye_height),
                player.position.z,
            );
            out.push(mc_bamboo_blocks::level::TrialSpawnerPlayer {
                uuid: player.uuid.unwrap_or_default(),
                trial_omen: self.facts.trial_spawner_omen.0,
                bad_omen_amplifier: self.facts.trial_spawner_omen.1,
                eye_position: eye,
            });
        }
        out
    }

    fn trial_spawner_mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool {
        let Some(public) = self
            .entities
            .uid_by_uuid(&uuid)
            .and_then(|uid| self.entities.public_at(uid))
        else {
            return true;
        };
        let alive = !public.removed
            && match &public.kind {
                KindPublic::Mob(mob) => mob.health > 0.0,
                _ => true,
            };
        if !alive {
            return true;
        }
        let block = BlockPos::containing(public.position);
        let dx = i64::from(block.x - pos.x);
        let dy = i64::from(block.y - pos.y);
        let dz = i64::from(block.z - pos.z);
        dx * dx + dy * dy + dz * dz > 2_209
    }

    fn trial_spawner_discard_mobs(&mut self, mobs: &[[u8; 16]]) {
        let doomed: std::collections::BTreeSet<EntityUid> = mobs
            .iter()
            .filter_map(|uuid| self.entities.uid_by_uuid(uuid))
            .filter(|&uid| {
                self.entities
                    .public_at(uid)
                    .is_some_and(|public| matches!(public.kind, KindPublic::Mob(_)))
            })
            .collect();
        for uid in doomed {
            let _ = mc_bamboo_blocks::level::LevelEntities::discard_entity(self, uid);
        }
    }

    fn trial_spawner_dispensing(
        &mut self,
        pos: BlockPos,
        loot_table: &str,
    ) -> Vec<(mc_bamboo_protocol::item::ItemStack, i32)> {
        let Ok(table) = mc_bamboo_loot::LootTable::from_name(loot_table) else {
            return Vec::new();
        };
        let low = BlockPos::new(
            (pos.x as f32 / 30.0).floor() as i32,
            (pos.y as f32 / 20.0).floor() as i32,
            (pos.z as f32 / 30.0).floor() as i32,
        );
        let seed = self.facts.world_seed.wrapping_add(low.pack());
        let params = mc_bamboo_loot::LootParams::new(0.0);
        let Ok(stacks) = table.get_random_items_with_seed(
            &params,
            seed,
            Some(&self.loot_sequences),
            self.random.source(),
        ) else {
            return Vec::new();
        };
        stacks
            .into_iter()
            .map(|mut stack| {
                let weight = stack.count.max(0);
                stack.count = 1;
                (mc_bamboo_game::loot_stack(&stack), weight)
            })
            .collect()
    }

    fn trial_spawner_eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool {
        let Ok(table) = mc_bamboo_loot::LootTable::from_name(loot_table) else {
            return false;
        };
        let params = mc_bamboo_loot::LootParams::new(0.0);
        let Ok(stacks) = table.get_random_items_with_seed(
            &params,
            0,
            Some(&self.loot_sequences),
            self.random.source(),
        ) else {
            return false;
        };
        if stacks.is_empty() {
            return false;
        }
        for stack in stacks {
            let stack = mc_bamboo_game::loot_stack(&stack);
            // `DefaultDispenseItemBehavior.spawnItem(level, stack, 2, UP,
            // atBottomCenterOf(pos).relative(UP, 1.2))`。
            let position = Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 1.2 - 0.125,
                f64::from(pos.z) + 0.5,
            );
            let random = self.random.source();
            let _g = random.next_double() * 0.1 + 0.2;
            let spread = 0.017_227_5 * 2.0;
            let velocity = Vec3::new(
                random.triangle(0.0, spread),
                random.triangle(0.2, spread),
                random.triangle(0.0, spread),
            );
            let uid = mc_bamboo_blocks::level::LevelEntities::spawn_entity(
                self,
                Entity::ground_item(position, stack),
            );
            mc_bamboo_blocks::level::LevelEntities::with_entity_mut(self, uid, &mut |entity| {
                entity.delta = velocity;
            });
        }
        true
    }

    fn vault_players(&self, pos: BlockPos, range: f64) -> Vec<[u8; 16]> {
        // `INCLUDING_CREATIVE_PLAYERS`：整块坐标平方距离、只排旁观者（创造也算）。
        let squared = range * range;
        self.players
            .iter()
            .filter(|player| !player.spectator)
            .filter(|player| {
                let block = BlockPos::containing(player.position);
                let dx = i64::from(block.x - pos.x);
                let dy = i64::from(block.y - pos.y);
                let dz = i64::from(block.z - pos.z);
                ((dx * dx + dy * dy + dz * dz) as f64) < squared
            })
            .filter_map(|player| player.uuid)
            .collect()
    }

    fn vault_resolve_reward(
        &mut self,
        pos: BlockPos,
        player: [u8; 16],
        key: &ItemStack,
        loot_table: &str,
    ) -> Vec<ItemStack> {
        let Ok(table) = mc_bamboo_loot::LootTable::from_name(loot_table) else {
            return Vec::new();
        };
        // `resolveItemsToEject`：VAULT 参数集走表的 `random_sequence`（世界种子 0）。
        let mut params =
            mc_bamboo_loot::LootParams::new(0.0).with_origin(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ));
        params.tool = Some(mc_bamboo_loot::LootStack::new(key.item, key.count));
        params.this_entity = Some(
            self.players
                .iter()
                .find(|p| p.uuid == Some(player))
                .map(|p| {
                    let mut view = mc_bamboo_loot::EntityView::new(
                        mc_bamboo_data::registries::entity_type::PLAYER,
                    );
                    view.is_living = true;
                    view.position = Some(mc_bamboo_loot::Position::new(
                        p.position.x,
                        p.position.y,
                        p.position.z,
                    ));
                    view
                })
                .unwrap_or_else(|| {
                    mc_bamboo_loot::EntityView::new(mc_bamboo_data::registries::entity_type::PLAYER)
                }),
        );
        let Ok(stacks) = table.get_random_items_with_seed(
            &params,
            0,
            Some(&self.loot_sequences),
            self.random.source(),
        ) else {
            return Vec::new();
        };
        stacks.iter().map(mc_bamboo_game::loot_stack).collect()
    }

    fn vault_random_display_item(&mut self, loot_table: &str, pos: BlockPos) -> ItemStack {
        let Ok(table) = mc_bamboo_loot::LootTable::from_name(loot_table) else {
            return ItemStack::empty();
        };
        // `getRandomDisplayItemFromLootTable`：世界随机源滚表，再 `nextInt` 取一件。
        let params =
            mc_bamboo_loot::LootParams::new(0.0).with_origin(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ));
        let Ok(stacks) = table.get_random_items(&params, self.random.source()) else {
            return ItemStack::empty();
        };
        if stacks.is_empty() {
            return ItemStack::empty();
        }
        let index = self.random.source().next_int(stacks.len() as i32) as usize;
        mc_bamboo_game::loot_stack(&stacks[index])
    }

    fn set_player_last_hurt_mob(&mut self, uid: i32, target: Option<i32>) {
        if let Some(game) = self.game.as_mut() {
            game.damage_level(&self.random)
                .set_player_last_hurt_mob(uid, target);
        } else if let Some(player) = self.players.iter_mut().find(|player| player.uid == uid) {
            player.combat.last_hurt_mob = target;
            player.combat.last_hurt_mob_timestamp = player.combat.tick_count;
        }
    }

    fn player_mob_attack(
        &self,
        uid: i32,
        source: &mc_bamboo_blocks::entity::mob::DamageSource,
        _victim: Option<&mc_bamboo_blocks::enchantment::attack::Struck>,
    ) -> Option<mc_bamboo_blocks::entity::mob::PlayerMobAttack> {
        use mc_bamboo_blocks::enchantment::{
            attack::{Hit, Struck},
            killer::{ValueProgram, equipment_drop_program},
        };
        let index = self.players.iter().position(|player| player.uid == uid)?;
        // 场景给的抢夺等级挂在一把剑上，按定义求掉落几率的效果。
        // The scene's Looting level sits on a sword; the drop chance effects follow the
        // definition.
        let looting = self.looting.get(index).copied().unwrap_or(0);
        let drop_chance = match mc_bamboo_blocks::enchantment::id("minecraft:looting") {
            Some(id) if looting > 0 => {
                let mut patch = mc_bamboo_protocol::components::ComponentPatch::new();
                patch.put(
                    mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
                    mc_bamboo_protocol::components::PatchEntry::Set(
                        mc_bamboo_protocol::components::ComponentValue::Enchantments(vec![(
                            id, looting,
                        )]),
                    ),
                );
                let (added, removed) = patch.to_opaque();
                let sword = mc_bamboo_protocol::item::ItemStack {
                    item: mc_bamboo_data::items::DIAMOND_SWORD,
                    count: 1,
                    bundle_selected: None,
                    added,
                    removed,
                };
                let attacker = Struck::of_type(mc_bamboo_data::registries::entity_type::PLAYER);
                let hit = Hit {
                    struck: Some(attacker),
                    kind: source.kind,
                    direct: None,
                    attacker: Some(attacker),
                };
                equipment_drop_program(
                    [(
                        mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                        &sword,
                    )],
                    &hit,
                    &mut || 0.0,
                )
            }
            _ => ValueProgram::EMPTY,
        };
        Some(mc_bamboo_blocks::entity::mob::PlayerMobAttack {
            uuid: self.players[index].uuid?,
            drop_chance,
            mob_experience: ValueProgram::EMPTY,
            may_build: true,
        })
    }
}

/// 方块掉落的战利品表能读到的那点世界：假世界的方块表，晴天，主世界。
struct LootBlocks<'a>(&'a HashMap<BlockPos, BlockState>);

impl mc_bamboo_loot::LevelView for LootBlocks<'_> {
    fn is_loaded(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        Some(true)
    }
    fn block_state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        Some(
            self.0
                .get(&BlockPos::new(x, y, z))
                .copied()
                .unwrap_or(BlockState(mc_bamboo_data::blocks::AIR)),
        )
    }
    fn biome(&self, _: i32, _: i32, _: i32) -> Option<i32> {
        None
    }
    fn can_see_sky(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        None
    }
    fn is_raining(&self) -> Option<bool> {
        Some(false)
    }
    fn is_thundering(&self) -> Option<bool> {
        Some(false)
    }
    fn day_time(&self) -> Option<i64> {
        None
    }
    fn game_time(&self) -> Option<i64> {
        None
    }
    fn dimension(&self) -> Option<&'static str> {
        Some("minecraft:overworld")
    }
}

struct Report {
    cases: u32,
    steps: usize,
    skeleton_spawns: skeleton_spawn::Coverage,
    natural_spawns: natural_spawn::Coverage,
    patrol_spawns: patrol_spawn::Coverage,
    structure_spawns: structure_spawn::Coverage,
    gen_spawns: gen_spawn::Coverage,
    mismatches: Vec<String>,
    /// 头部数表（`Mth` 的正弦 / 反正切表）的不一致，单独记，不占 `--show` 的名额：
    /// 有的平台上这几条末位差总会出现，挤占名额会把场景里的不一致藏起来。
    ///
    /// Header table (`Mth` sine / arctangent) mismatches, kept apart so they do not use up
    /// the `--show` slots: some platforms always show these last-digit differences.
    table_mismatches: Vec<String>,
    ended: bool,
    show: usize,
    /// 故意改坏一处，确认对拍真的抓得到。
    break_test: Option<String>,
    /// `--only` 的前缀；给了而一个场景都没跑到时报错。
    ///
    /// The `--only` prefix; an error when it is given but no scene ran.
    only: Option<String>,
    /// 实际重放过的场景名（没有名字的行用行类型），按到达顺序、相邻去重。
    ///
    /// Names of the replayed scenes (the line type when a line has no name), in arrival
    /// order with adjacent duplicates removed.
    ran: Vec<String>,
    /// 重放过的场景行数。
    ///
    /// The number of replayed scene lines.
    ran_lines: usize,
}

/// 一行输出里只为记名读的两项：行类型和场景名。
///
/// The two fields read from each line just to label it: the line type and scene name.
#[derive(Deserialize)]
struct LineLabel {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    name: Option<serde_json::Value>,
}

/// 启动官方进程，逐个场景重放。
///
/// 玩家场景的重放函数在 debug 构建里一帧就有几十 KB，主线程默认的 1 MB 栈不够，
/// 所以挪到一条大栈线程上跑。
///
/// Runs the official process and replays every scene. The player replays use frames
/// dozens of KB deep in debug builds, which overflows the main thread's default 1 MB
/// stack, so they run on a thread with a larger one.
pub fn run(command: Command, options: &[&str]) -> Result<(), String> {
    let options: Vec<String> = options.iter().map(|option| (*option).to_owned()).collect();
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            // 对拍线程不替哪个世界干活：绑内置表。
            // The oracle thread works for no world: bind the built-in tables.
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            let options: Vec<&str> = options.iter().map(String::as_str).collect();
            run_with_options(command, &options)
        })
        .map_err(|error| format!("cannot start the oracle thread: {error}"))?
        .join()
        .map_err(|_| "the oracle thread panicked".to_owned())?
}

fn run_with_options(mut command: Command, options: &[&str]) -> Result<(), String> {
    let mut show = 12;
    let mut break_test: Option<String> = None;
    let mut only: Option<String> = None;
    let mut index = 0;
    while index < options.len() {
        match options[index] {
            "--only" if index + 1 < options.len() => {
                command.arg("--only").arg(options[index + 1]);
                only = Some(options[index + 1].to_owned());
                index += 2;
            }
            "--show" if index + 1 < options.len() => {
                show = options[index + 1].parse().map_err(|_| USAGE.to_owned())?;
                index += 2;
            }
            "--break-self-test" if index + 1 < options.len() => {
                break_test = Some(options[index + 1].to_owned());
                index += 2;
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    command.env(
        "JAVA_TOOL_OPTIONS",
        "-Dstdout.encoding=UTF-8 -Dstderr.encoding=UTF-8",
    );
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut report = Report {
        cases: 0,
        steps: 0,
        skeleton_spawns: skeleton_spawn::Coverage::default(),
        natural_spawns: natural_spawn::Coverage::default(),
        patrol_spawns: patrol_spawn::Coverage::default(),
        structure_spawns: structure_spawn::Coverage::default(),
        gen_spawns: gen_spawn::Coverage::default(),
        mismatches: Vec::new(),
        table_mismatches: Vec::new(),
        ended: false,
        show,
        break_test,
        only,
        ran: Vec::new(),
        ran_lines: 0,
    };
    let read = report.read(BufReader::new(stdout));
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("MobOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

impl Report {
    fn replay_spellcaster_save(&mut self, case: &SpellcasterSaveCase) {
        use mc_bamboo_blocks::entity::mob::{MobType, nbt};
        self.cases += 1;
        let (mob_type, name, keys): (MobType, &str, &[&str]) = match case.kind {
            63 => (
                MobType::Evoker,
                "evoker",
                &[
                    "Health",
                    "SpellTicks",
                    "CanJoinRaid",
                    "PatrolLeader",
                    "Patrolling",
                    "Wave",
                ],
            ),
            64 => (
                MobType::Vex,
                "vex",
                &["Health", "bound_pos", "life_ticks", "owner", "equipment"],
            ),
            _ => (
                MobType::Illusioner,
                "illusioner",
                &[
                    "Health",
                    "SpellTicks",
                    "CanJoinRaid",
                    "PatrolLeader",
                    "Patrolling",
                    "Wave",
                    "equipment",
                ],
            ),
        };
        let label = format!("{name} save filled {}", case.filled);
        let official = match mc_bamboo_nbt::parse_snbt(&case.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: SNBT does not parse: {error:?}"));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&case.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: reloaded SNBT does not parse: {error:?}"));
                return;
            }
        };
        let mut entity = Entity::by_mob_type(mob_type, Vec3::default());
        if let Err(error) = nbt::load_into(&mut entity, &official) {
            self.mismatch(format!("{label}: load failed: {error:?}"));
            return;
        }
        let ours = match nbt::write_mob(&entity.split()) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: save failed: {error:?}"));
                return;
            }
        };
        for key in keys {
            let expected = small_mob::save_field(&reloaded, key).map(small_mob::canonical_tag);
            let actual = small_mob::save_field(&ours, key).map(small_mob::canonical_tag);
            if expected != actual {
                self.mismatch(format!(
                    "{label} {key}: official {expected:?}, bamboo {actual:?}"
                ));
            }
        }
    }

    fn read(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if line.is_empty() {
                continue;
            }
            let parsed: Line = serde_json::from_str(&line).map_err(|error| {
                format!(
                    "bad mob oracle line: {error}: {}",
                    &line[..line.len().min(200)]
                )
            })?;
            if !matches!(
                parsed,
                Line::Header(_)
                    | Line::TridentMetadata { .. }
                    | Line::ZombieVillagerMetadata { .. }
                    | Line::End(_)
            ) {
                self.record_scene(&line);
            }
            match parsed {
                Line::Header(header) => self.check_header(&header)?,
                Line::TridentMetadata { loyalty, foil } => {
                    self.replay_trident_metadata(loyalty, foil);
                }
                Line::ZombieVillagerMetadata {
                    converting,
                    data,
                    finalized,
                } => self.replay_zombie_villager_metadata(converting, data, finalized),
                Line::Case(case) => self.replay_labelled(&case),
                Line::Projectile(case) => self.replay_projectile(&case),
                Line::Shot(case) => self.replay_shot(&case),
                Line::PigMount(case) => self.replay_pig_mount(&case),
                Line::PigBoost(case) => self.replay_pig_boost(&case),
                Line::PigDismount(case) => self.replay_pig_dismount(&case),
                Line::StriderMount(case) => self.replay_strider_mount(&case),
                Line::StriderBoost(case) => self.replay_strider_boost(&case),
                Line::StriderDismount(case) => self.replay_strider_dismount(&case),
                Line::Frogspawn(case) => case.replay(self),
                Line::Egg(case) => self.replay_egg(&case),
                Line::EggThrow(case) => self.replay_egg_throw(&case),
                Line::EggDispense(case) => self.replay_egg_dispense(&case),
                Line::DispenserMob { name, result } => {
                    self.cases += 1;
                    self.steps += 1;
                    let actual = mc_bamboo_game::replay_dispenser_mob(&name);
                    if actual != result {
                        self.mismatch(format!("{name}: official {result:?}, bamboo {actual:?}"));
                    }
                }
                Line::DispenserSpawnEgg(case) => self.replay_dispenser_spawn_egg(&case),
                Line::DispenserBottle(case) => case.replay(self),
                Line::SpawnEggData(case) => {
                    let break_test = self.break_test.clone();
                    let before = self.mismatches.len();
                    case.replay(self, break_test.as_deref());
                    if let Some(break_test) = break_test.as_deref()
                        && self.mismatches.len() > before
                    {
                        for message in &mut self.mismatches[before..] {
                            *message = format!("{break_test}: {message}");
                        }
                    }
                }
                Line::SquidEgg(case) => case.replay(self),
                Line::InteractEvent(case) => case.replay(self),
                Line::EnderPearl(case) => self.replay_ender_pearl(&case),
                Line::PearlThrow(case) => self.replay_pearl_throw(&case),
                Line::Squid(case) => self.replay_squid(&case),
                Line::Bat(case) => self.replay_bat(&case),
                Line::Lightning(case) => self.replay_lightning(&case),
                Line::LightningCandidates(case) => self.replay_lightning_candidates(&case),
                Line::SkeletonTrap(case) => self.replay_trap(&case),
                Line::ThunderTarget(case) => self.replay_thunder_target(&case),
                Line::ThunderHit(case) => self.replay_thunder_hit(&case),
                Line::TrapGear(case) => self.replay_trap_gear(&case),
                Line::UndeadHorse(case) => self.replay_undead_horse(&case),
                Line::UndeadHorseSave(case) => self.replay_undead_horse_save(&case),
                Line::UndeadHorseDeath(case) => self.replay_undead_horse_death(&case),
                Line::Bee(case) => self.replay_bee(&case),
                Line::BeeAi(case) => self.replay_bee_ai(&case),
                Line::BeeDecor(case) => self.replay_bee_decor(&case)?,
                Line::BeeFull(case) => self.replay_bee_full(&case),
                Line::BeeLocate(case) => self.replay_bee_locate(&case),
                Line::BeeRelease(case) => self.replay_bee_release(&case),
                Line::BeehiveBlast(case) => self.replay_beehive_blast(&case),
                Line::CreakingHeartBlast(case) => self.replay_creaking_heart_blast(&case),
                Line::MovingPistonDrop(case) => self.replay_moving_piston_drop(&case),
                Line::BlastSpawnAfterBreak(case) => self.replay_blast_spawn_after_break(&case),
                Line::DeathLoot(case) => self.replay_death_loot(&case),
                Line::Golem(case) => self.replay_golem(&case),
                Line::GolemPattern(case) => self.replay_golem_pattern(&case),
                Line::CopperGolem(case) => self.replay_copper_golem(&case),
                Line::GolemAttackRoll(case) => self.replay_golem_attack_roll(&case),
                Line::GolemSave(case) => self.replay_golem_save(&case),
                Line::SmallMob(case) => self.replay_small_mob(&case),
                Line::SmallMobSave(case) => self.replay_small_mob_save(&case),
                Line::Spawner(case) => self.replay_spawner(&case),
                Line::SulfurCube(case) => self.replay_sulfur_cube(&case),
                Line::SulfurCubeSave(case) => self.replay_sulfur_cube_save(&case),
                Line::Combat(case) => self.replay_combat(&case),
                Line::SmallMobDeath(case) => self.replay_small_mob_death(&case),
                Line::Creaking(case) => creaking::replay_creaking(self, &case),
                Line::VillagerSpawn(case) => self.replay_villager_spawn(&case),
                Line::VillagerSave(case) => self.replay_villager_save(&case),
                Line::VillagerDeath(case) => self.replay_villager_death(&case),
                Line::ZombieVillager(case) => self.replay_zombie_villager(&case),
                Line::ZombieVillagerSave(case) => self.replay_zombie_villager_save(&case),
                Line::HuskJockey(case) => self.replay_husk_jockey(&case),
                Line::StriderSpawn(case) => self.replay_strider_spawn(&case),
                Line::VillagerBrain(case) => self.replay_villager_brain(&case),
                Line::VillagerPoi(case) => self.replay_villager_poi(&case),
                Line::VillagerPhase4(case) => self.replay_villager_phase4(&case),
                Line::VillagerTrade(case) => self.replay_villager_trade(&case),
                Line::VillagerLife(case) => self.replay_villager_life(&case),
                Line::AttackTarget(case) => self.replay_attack_target(&case),
                Line::Guardian(case) => self.replay_guardian(&case),
                Line::Fish(case) => self.replay_fish(&case),
                Line::PhantomSpawn(case) => self.replay_phantom_spawn(&case),
                Line::Phantom(case) => {
                    let before = self.mismatches.len();
                    self.replay_phantom(&case);
                    self.label_break(before, &[("phantom_cat", "phantom_cat")], case.name());
                }
                Line::AxolotlBrain(case) => self.replay_axolotl_brain(&case),
                Line::WaterMob(case) => self.replay_water_mob(&case),
                Line::DolphinGrace(case) => self.replay_dolphin_grace(&case),
                Line::GoatHead { rows } => {
                    self.cases += 1;
                    for [body, yaw, head] in rows {
                        self.steps += 1;
                        let (body, yaw) = (f32::from_bits(body as u32), f32::from_bits(yaw as u32));
                        let ours = mc_bamboo_blocks::entity::mob::goat::clamped_head_rot(body, yaw);
                        if ours.to_bits() as i32 != head {
                            self.mismatch(format!(
                                "goat_teleport_head body {body} yaw {yaw}: official {}, bamboo {ours}",
                                f32::from_bits(head as u32)
                            ));
                        }
                    }
                }
                Line::Nautilus(case) => self.replay_nautilus(&case),
                Line::AxolotlBreed(case) => self.replay_axolotl_breed(&case),
                Line::WindCharge(case) => self.replay_wind_charge(&case),
                Line::WindChargeTrigger(case) => self.replay_wind_charge_trigger(&case),
                Line::PressurePlate(case) => self.replay_pressure_plate(&case),
                Line::Dripleaf(case) => self.replay_dripleaf(&case),
                Line::Honey(case) => self.replay_honey(&case),
                Line::FluidEntity(case) => self.replay_honey(&case),
                Line::ThunderEntity(case) => self.replay_thunder_entity(&case),
                Line::ConversionLink(case) => self.replay_conversion_link(&case),
                Line::ThunderVillager(case) => self.replay_thunder_villager(&case),
                Line::PushOverride(case) => self.replay_push_override(&case),
                Line::ThrownScene(case) => self.replay_thrown_scene(&case),
                Line::PotionThrow(case) => self.replay_potion_throw(&case),
                Line::PotionDispense(case) => self.replay_potion_dispense(&case),
                Line::Firework(case) => self.replay_firework(&case),
                Line::FireworkSave(case) => self.replay_firework_save(&case),
                Line::Fishing(case) => self.replay_fishing(&case),
                Line::EnderEyeFlight(case) => self.replay_ender_eye_flight(&case),
                Line::EnderEyeFramePush(case) => self.replay_ender_eye_frame_push(&case),
                Line::EnderEyeSave(case) => self.replay_ender_eye_save(&case),
                Line::BoneMeal(case) => self.replay_bone_meal(&case),
                Line::Harvest(case) => self.replay_harvest(&case),
                Line::FireworkElytra(case) => self.replay_firework_elytra(&case),
                Line::BulletContact(case) => self.bullet_contact(&case),
                Line::MeleeDeflect(case) => self.melee_deflect(&case),
                Line::ProjectileContact(case) => self.projectile_contact(&case),
                Line::ArrowDeflect(case) => self.replay_arrow_deflect(&case),
                Line::OminousItemSpawner(case) => self.replay_ominous_item_spawner(&case),
                Line::Hanging(case) => self.replay_hanging(&case),
                Line::TrialSpawner(case) => self.replay_trial_spawner(&case),
                Line::Vault(case) => self.replay_vault(&case),
                Line::SculkSensor(case) => self.replay_sculk_sensor(&case),
                Line::SculkSensorOrder(case) => self.replay_sculk_sensor_order(&case),
                Line::SculkShrieker(case) => self.replay_sculk_shrieker(&case),
                Line::SculkCatalyst(case) => self.replay_sculk_catalyst(&case),
                Line::SculkCatalystSave(case) => self.replay_sculk_catalyst_save(&case),
                Line::Warden(case) => self.replay_warden(&case),
                Line::WardenSave(case) => self.replay_warden_save(&case),
                Line::WitherSave(case) => self.replay_wither_save(&case),
                Line::WitherInvul(case) => self.replay_wither_invul(&case),
                Line::WitherExplode(case) => self.replay_wither_explode(&case),
                Line::WitherSkull(case) => self.replay_wither_skull(&case),
                Line::WitherArrow(case) => self.replay_wither_arrow(&case),
                Line::WitherDestroy(case) => self.replay_wither_destroy(&case),
                Line::Breeze(case) => self.replay_breeze(&case),
                Line::NetherMob(case) => self.replay_nether_mob(&case),
                Line::ShulkerScene(case) => self.replay_shulker(&case),
                Line::Allay(case) => self.replay_allay(&case),
                Line::AllaySave(case) => self.replay_allay_save(&case),
                Line::ArmorStandSave(case) => self.replay_armor_stand_save(&case),
                Line::ArmorStandScene(case) => self.replay_armor_stand_scene(&case),
                Line::DragonBehavior { name, frames } => {
                    self.cases += 1;
                    match crate::dragon_oracle::compare_behavior(&frames, self.show) {
                        Ok(ticks) => self.steps += ticks,
                        Err(error) => self.mismatch(format!("{name} {error}")),
                    }
                }
                Line::SpellcasterSave(case) => self.replay_spellcaster_save(&case),
                Line::ArrowPickup(case) => self.replay_arrow_pickup(&case),
                Line::SkeletonDeath(case) => self.replay_skeleton_death(&case),
                Line::SkeletonSpawn(case) => self.replay_skeleton_spawn(&case),
                Line::EquineSpawn(case) => self.replay_equine_spawn(case),
                Line::EquineGroup(case) => self.replay_equine_group(case),
                Line::EquineBreed(case) => self.replay_equine_breed(case),
                Line::EquineInteract(case) => self.replay_equine_interact(case),
                Line::EquineDeath(case) => self.replay_equine_death(case),
                Line::EquineSave(case) => self.replay_equine_save(case),
                Line::ParrotShoulder(case) => {
                    let before = self.mismatches.len();
                    self.replay_parrot_shoulder(&case);
                    self.label_break(
                        before,
                        &[("parrot_ignore_owner", "parrot_shoulder_block_")],
                        &case.name,
                    );
                }
                Line::LlamaSpit(case) => self.replay_llama_spit(&case),
                Line::Leash(case) => self.replay_leash(&case),
                Line::LeashEvent(case) => self.replay_leash_event(&case),
                Line::AttachedDestroy(case) => self.replay_attached_destroy(&case),
                Line::AttachedProjectile(case) => self.replay_attached_projectile(&case),
                Line::VehicleDie(case) => self.replay_vehicle_die(&case),
                Line::BlastMixed(case) => self.replay_blast_mixed(&case),
                Line::CatalystAttached(case) => self.replay_catalyst_attached(&case),
                Line::CreakingHeartTick(case) => self.replay_creaking_heart_tick(&case),
                Line::CatalystMobXp(case) => self.replay_catalyst_mob_xp(&case),
                Line::WoolOcclusion(case) => self.replay_wool_occlusion(&case),
                Line::SculkSensorStepOn(case) => self.replay_sculk_sensor_step_on(&case),
                Line::SculkShriekerStepOn(case) => self.replay_sculk_shrieker_step_on(&case),
                Line::VehicleCombat(case) => self.replay_vehicle_combat(&case),
                Line::ProjectileAttached(case) => self.replay_projectile_attached(&case),
                Line::WindChargeLastHurt(case) => self.replay_wind_charge_last_hurt(&case),
                Line::BoatBubble(case) => self.replay_boat_bubble(&case),
                Line::VehiclePlayerHurt(case) => self.replay_vehicle_player_hurt(&case),
                Line::ProjectileShoot(case) => self.replay_projectile_shoot(&case),
                Line::VehicleContainer(case) => self.replay_vehicle_container(&case),
                Line::PlayerEvents(case) => self.replay_player_events(&case),
                Line::VehicleDismount(case) => self.replay_vehicle_dismount(&case),
                Line::MinecartActivate(case) => self.replay_minecart_activate(&case),
                Line::MovementEmission(case) => self.replay_movement_emission(&case),
                Line::ShulkerLidPush(case) => self.replay_shulker_lid_push(&case),
                Line::MinecartWater(case) => self.replay_minecart_water(&case),
                Line::BoatCollide(case) => self.replay_boat_collide(&case),
                Line::EntitySplash(case) => self.replay_entity_splash(&case),
                Line::ArrowLeftOwner(case) => self.replay_arrow_left_owner(&case),
                Line::ProjectileLeftOwner(case) => self.replay_projectile_left_owner(&case),
                Line::MobVisibility(case) => self.replay_mob_visibility(&case),
                Line::BoatEnvironment(case) => self.replay_boat_environment(&case),
                Line::ItemEnvironment(case) => self.replay_item_environment(&case),
                Line::ProjectileVehicle(case) => self.replay_projectile_vehicle(&case),
                Line::VehicleMelee(case) => self.replay_vehicle_melee(&case),
                Line::HappyGhast(case) => self.replay_happy_ghast(&case),
                Line::HappyGhastSave(case) => self.replay_happy_ghast_save(&case),
                Line::HappyGhastAi(case) => self.replay_happy_ghast_ai(&case),
                Line::WitchThrow(case) => self.replay_witch_throw(&case),
                Line::NaturalSpawn(case) => self.replay_natural_spawn(&case)?,
                Line::PatrolSpawn(case) => self.replay_patrol_spawn(&case)?,
                Line::VillageSpawner(case) => {
                    let before = self.mismatches.len();
                    self.replay_village_spawner(&case);
                    self.label_break(
                        before,
                        &[
                            ("cat_spawner_timer", "cat_spawner_village"),
                            ("cat_hut", "cat_spawner_hut"),
                            ("village_siege_clock", "village_siege_night"),
                        ],
                        case.name(),
                    );
                }
                Line::RaidScene(case) => self.replay_raid(&case),
                Line::WanderingTraderSpawner(case) => self.replay_wandering_trader_spawner(&case),
                Line::WanderingTraderSave(case) => self.replay_wandering_trader_save(&case),
                Line::WanderingTraderScene(case) => self.replay_wandering_trader_scene(&case),
                Line::StructureSpawn(case) => self.replay_structure_spawn(&case)?,
                Line::GenSpawn(case) => self.replay_gen_spawn(&case),
                Line::PandaGenes(case) => self.replay_panda_genes(&case),
                Line::End(end) => {
                    self.ended = true;
                    if end.cases != self.cases {
                        return Err(format!(
                            "java wrote {} cases, {} arrived",
                            end.cases, self.cases
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// 把 `MobLevel` 肩膀状态同步到玩家视图（客户端元数据 / 目标的空位判断）。
    fn sync_shoulder_view(level: &mut MobLevel) {
        level.players[0].shoulder_left = level.shoulder.left_variant();
        level.players[0].shoulder_right = level.shoulder.right_variant();
    }

    /// `parrotShoulder`：在 `MobLevel` 假世界里真跑 Bamboo 的鹦鹉目标
    /// （`LandOnOwnersShoulderGoal` → `Command::SetEntityOnShoulder` → 游戏层落地）、
    /// 肩膀共享状态与离肩 / respawn 生产代码，每刻和官方逐项比左右肩、鹦鹉是否在
    /// 世界里、重新出现的位置。
    ///
    /// `parrotShoulder`: run Bamboo's real parrot goal, command and shoulder
    /// production code in the `MobLevel` fake world, then compare both shoulder
    /// variants, world presence and respawn positions with vanilla each tick.
    fn replay_parrot_shoulder(&mut self, case: &ParrotShoulderCase) {
        use mc_bamboo_blocks::entity::{
            ctx::PlayerView,
            mob::{
                MobType,
                goals::{Goal, WrappedGoal},
                parrot::ParrotGoal,
            },
            shoulder,
        };

        self.cases += 1;
        let break_test = self.break_test.as_deref();
        shoulder::set_oracle_tamper(break_test.unwrap_or(""));
        let ignore_owner = break_test == Some("parrot_ignore_owner");

        let player_pos = Vec3::new(
            f64::from_bits(case.player_x as u64),
            f64::from_bits(case.player_y as u64),
            f64::from_bits(case.player_z as u64),
        );
        let player_uuid = (1_u128 << 64) | 2;
        let mut level = MobLevel {
            blocks: HashMap::new(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                bright_outside: true,
                monsters_burn: true,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(1),
            // 官方夹具里只有 0 号玩家；肩膀状态挂在 MobLevel 上（选 A）。
            players: vec![PlayerView {
                main_arm_right: true,
                fall_flying: false,
                uid: 1024,
                uuid: Some(player_uuid.to_be_bytes()),
                position: player_pos,
                delta: Vec3::default(),
                width: 0.6,
                height: 1.8,
                eye_height: 1.62,
                health: 20.0,
                look_direction: Vec3::view_vector(0.0, 0.0),
                gaze_disguise: false,
                piglin_safe_armor: false,
                alive: true,
                spectator: false,
                creative: false,
                game_mode: 0,
                mining_fatigue: None,
                sneaking: false,
                sprinting: false,
                swimming: false,
                flying: false,
                invisible: false,
                explosion_knockback_resistance: 0.0,
                armor_cover: 0.0,
                main_hand: 0,
                off_hand: 0,
                team: None,
                yaw: 0.0,
                pitch: 0.0,
                combat: Default::default(),
                effects: Default::default(),
                shoulder_left: None,
                shoulder_right: None,
            }],
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            wrong_was_hurt: false,
            short_hunger: false,
            ignore_bed_monsters: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: shoulder::ShoulderState::empty(),
            raid: None,
        };
        // 和 Java 夹具一样铺一格草地，鹦鹉站着不动才能一直和玩家包围盒相交。
        for x in -1..=1 {
            for z in -1..=1 {
                level.blocks.insert(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::GRASS_BLOCK),
                );
            }
        }
        let mut ticks = BlockTicks::new();
        ticks.set_time(0);
        let mut ids = Vec::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for (index, variant) in [2, 4].into_iter().enumerate() {
                let mut entity = Entity::by_mob_type(MobType::Parrot, player_pos);
                entity.random = JavaRandom::new(77001 + index as i64);
                entity.y_rot = 0.0;
                entity.old_position = player_pos;
                entity.set_uuid((100_u128 + index as u128).to_be_bytes());
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.parrot.variant = variant;
                    mob.tame.owner = Some(player_uuid.to_be_bytes());
                    mob.tame.flags |= mc_bamboo_blocks::entity::mob::tame::FLAG_TAME;
                    mob.no_gravity = true;
                    // 和 Java 夹具一样只留 `LandOnOwnersShoulderGoal`；其余目标会挪动
                    // 鹦鹉、取随机数，假世界没有寻路 / 地形，逐刻位置会发散。
                    mob.goals.goals = vec![WrappedGoal {
                        priority: 3,
                        running: false,
                        goal: Goal::Parrot(ParrotGoal::LandOnShoulder {
                            sitting_on_shoulder: false,
                        }),
                    }];
                }
                let id = world.spawn_entity(entity);
                ids.push(id);
            }
        }
        for (index, expected) in case.steps.iter().enumerate() {
            let tick = index as i32 + 1;
            let blocked = tick < 116 && !ignore_owner;
            let owner = &mut level.players[0];
            owner.combat.in_water = blocked && case.removal == "block_water";
            owner.combat.in_powder_snow = blocked && case.removal == "block_snow";
            owner.flying = blocked && case.removal == "block_flying";
            // 官方 `Player.hurtServer` 在 tick 130 直接清肩；Bamboo 走共享生产函数。
            let mut facts = shoulder::RemovalFacts::default();
            if tick == 130 {
                match case.removal.as_str() {
                    "jump" => facts.fall_distance = 1.0,
                    "water" => facts.in_water = true,
                    "sleep" => facts.sleeping = true,
                    "snow" => facts.in_powder_snow = true,
                    "flying" => facts.flying = true,
                    _ => {}
                }
            }
            // 实体 tick：`ShoulderRidingEntity.tick` 加冷却，目标飞上肩后走
            // `Command::SetEntityOnShoulder`；命令落地把鹦鹉 discard 并留下 Effect。
            let effects;
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                effects = world.into_effects();
            }
            // 游戏层 `send_effects`：Effect::PlayerShoulder 写进 MobLevel 的肩膀状态。
            for effect in &effects {
                if let mc_bamboo_blocks::Effect::PlayerShoulder { tag, .. } = effect {
                    // 生产函数写 MobLevel 的肩膀槽，再同步给玩家视图（元数据）。
                    shoulder::set_entity_on_shoulder(&mut level.shoulder, tag.clone());
                    Self::sync_shoulder_view(&mut level);
                }
            }
            // 受伤是 `Player.hurtServer` 的独立入口：不看 20 刻锁。
            if case.removal == "hurt" && tick == 130 {
                level.shoulder.since = i32::MAX;
                facts.hurt = true;
            }
            let removed = shoulder::step(&mut level.shoulder, facts, player_pos);
            if let Some(removed) = removed {
                // `ServerPlayer.respawnEntityOnShoulder` 从 NBT 造回鹦鹉放回世界。
                let mut world = World::new(&mut level, &mut ticks);
                for tag in &removed.tags {
                    if let Some(entity) =
                        shoulder::respawn(tag, removed.position, Some(player_uuid.to_be_bytes()))
                    {
                        world.spawn_entity(entity);
                    }
                }
            }
            Self::sync_shoulder_view(&mut level);
            let left = level.shoulder.left_variant().unwrap_or(-1);
            let right = level.shoulder.right_variant().unwrap_or(-1);
            let mut parrots: Vec<[i64; 3]> = level
                .entities
                .iter_public()
                .filter(|public| {
                    !public.removed
                        && matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_))
                        && matches!(
                            public.kind,
                            mc_bamboo_blocks::entity::KindPublic::Mob(ref mob)
                                if mob.mob_type == MobType::Parrot
                        )
                })
                .map(|public| {
                    [
                        public.position.x.to_bits() as i64,
                        public.position.y.to_bits() as i64,
                        public.position.z.to_bits() as i64,
                    ]
                })
                .collect();
            parrots.sort();
            if left != expected.left || right != expected.right || parrots != expected.parrots {
                self.mismatch(format!(
                    "{} tick {}: shoulders official [{}, {}] bamboo [{}, {}], parrots official {:?} bamboo {:?}",
                    case.name,
                    tick,
                    expected.left,
                    expected.right,
                    left,
                    right,
                    expected
                        .parrots
                        .iter()
                        .map(|p| {
                            p.map(|v| f64::from_bits(v as u64))
                        })
                        .collect::<Vec<_>>(),
                    parrots
                        .iter()
                        .map(|p| p.map(|v| f64::from_bits(v as u64)))
                        .collect::<Vec<_>>(),
                ));
            }
            self.steps += 1;
        }
        shoulder::set_oracle_tamper("");
    }

    fn check_header(&mut self, header: &Header) -> Result<(), String> {
        if header.version != version::GAME_VERSION || header.protocol != version::PROTOCOL_VERSION {
            return Err(format!(
                "the generated data is for {} (protocol {}), the official jar is {} (protocol {})",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION,
                header.version,
                header.protocol,
            ));
        }
        let [sin, atan] = table_hashes();
        if sin != header.tables[0] {
            self.table_mismatches.push(format!(
                "Mth.SIN table hash: official {}, bamboo {sin}",
                header.tables[0]
            ));
        }
        if std::env::var_os("MOB_ORACLE_DUMP").is_some() {
            eprintln!(
                "ASIN {:?}",
                header.asin.iter().map(|v| *v as u64).collect::<Vec<_>>()
            );
            eprintln!(
                "COS {:?}",
                header.cos.iter().map(|v| *v as u64).collect::<Vec<_>>()
            );
        }
        let (asin, cos) = mc_bamboo_core::mth::atan_tables();
        for (index, (&ours, &official)) in asin.iter().zip(&header.asin).enumerate() {
            if ours.to_bits() as i64 != official {
                self.table_mismatches.push(format!(
                    "Mth.ASIN_TAB[{index}]: official {}, bamboo {ours}",
                    f64::from_bits(official as u64)
                ));
            }
        }
        for (index, (&ours, &official)) in cos.iter().zip(&header.cos).enumerate() {
            if ours.to_bits() as i64 != official {
                self.table_mismatches.push(format!(
                    "Mth.COS_TAB[{index}]: official {}, bamboo {ours}",
                    f64::from_bits(official as u64)
                ));
            }
        }
        if atan != header.tables[1] {
            self.table_mismatches.push(format!(
                "Mth.ASIN_TAB/COS_TAB hash: official {}, bamboo {atan}",
                header.tables[1]
            ));
        }
        Ok(())
    }

    /// 实测核对 `TRIDENT_LOYALTY` / `TRIDENT_FOIL` 两个元数据索引，不靠类层级推导。
    ///
    /// Verify the two metadata indices against the official jar, not by hierarchy.
    fn replay_trident_metadata(&mut self, loyalty: u8, foil: u8) {
        let ours = (
            mc_bamboo_data::entity_types::TRIDENT_LOYALTY,
            mc_bamboo_data::entity_types::TRIDENT_FOIL,
        );
        if ours != (loyalty, foil) {
            self.mismatch(format!(
                "trident metadata indices: official loyalty {} foil {}, bamboo loyalty {} foil {}",
                loyalty, foil, ours.0, ours.1
            ));
        }
    }

    /// 实测核对僵尸村民的三个元数据 index。
    ///
    /// Verify the three zombie-villager metadata indices against the official jar.
    fn replay_zombie_villager_metadata(&mut self, converting: u8, data: u8, finalized: u8) {
        use mc_bamboo_data::villager;
        let ours = (
            villager::ZOMBIE_VILLAGER_CONVERTING_INDEX,
            villager::ZOMBIE_VILLAGER_DATA_INDEX,
            villager::ZOMBIE_VILLAGER_DATA_FINALIZED_INDEX,
        );
        if ours != (converting, data, finalized) {
            self.mismatch(format!(
                "zombie villager metadata indices: official {converting}/{data}/{finalized}, bamboo {}/{}/{}",
                ours.0, ours.1, ours.2
            ));
        }
    }

    /// [`Self::replay`] 加上这几个改坏确认的标记：改坏时这个场景报了不一致，就补一条
    /// 以改坏名开头的消息，让自检认得出来。
    ///
    /// [`Self::replay`] plus a label for these breakage checks: when the scene reports a
    /// mismatch under the break, add a message starting with the break name so the
    /// self-test recognises it.
    fn replay_labelled(&mut self, case: &Case) {
        let before = self.mismatches.len();
        self.replay(case);
        self.label_break(
            before,
            &[
                ("creeper_avoid_cat", "creeper_avoid_"),
                ("nautilus_breed_owner", "nautilus_breed"),
                ("fox_freeze", "fox_prey_"),
                ("frog_drop", "frog_tongue_"),
                ("loaded_columns", "enderman_day_unloaded"),
                ("loaded_columns", "zombie_turtle_ai_unloaded"),
                ("drowned_shell", "drowned_reload_"),
                ("drowned_night", "drowned_day_"),
                ("chicken_empty", "chicken_lay_empty"),
                ("panda_dry", "panda_watch_thunder"),
                ("panda_ignore", "panda_watch_player"),
                ("wolf_legacy", "wolf_owner_legacy_"),
                ("parrot_view", "parrot_hover"),
                ("tempt_hold", "tempt_last_"),
                ("enderman_drop", "enderman_carried_death"),
                ("slime_drop", "slime_loot"),
                ("camel_voice", "camel_husk_sound_"),
                ("camel_voice", "camel_sound_"),
                ("slime_splash", "slime_resize_"),
                ("sent_particles", "zombie_turtle_eggs_"),
                ("brain_sensors", ""),
                ("brain_shuffle", ""),
                ("sniffer_drop", "sniffer_"),
                ("cat_gift_timer", "cat_relax_"),
                ("zombie_pickup_off", "zombie_pickup_"),
                // 命中后附魔（荆棘）的改坏确认：僵尸打穿荆棘甲的玩家、山羊撞穿荆棘甲的牛。
                // The post-attack (Thorns) break checks: a zombie hitting a player in Thorns
                // armour, and a goat ramming a cow in Thorns armour.
                ("thorns_chance", "zombie_armor_thorns"),
                ("thorns_chance", "goat_ram_cow_thorns"),
                ("thorns_damage", "zombie_armor_thorns"),
                ("thorns_damage", "goat_ram_cow_thorns"),
                ("thorns_item_damage", "zombie_armor_thorns"),
                ("thorns_item_damage", "goat_ram_cow_thorns"),
                ("thorns_sound", "zombie_armor_thorns"),
                ("thorns_sound", "goat_ram_cow_thorns"),
            ],
            &case.name,
        );
    }

    /// 改坏 `test` 时，名字以 `prefix` 开头的场景从 `before` 起报了不一致，就补一条以
    /// `test:` 开头的消息。
    ///
    /// Under break `test`, when a scene named with `prefix` reported mismatches since
    /// `before`, add one message starting with `test:`.
    fn label_break(&mut self, before: usize, tests: &[(&str, &str)], scene: &str) {
        if let Some(name) = self.break_test.clone()
            && tests
                .iter()
                .any(|(test, prefix)| *test == name && scene.starts_with(prefix))
            && self.mismatches.len() > before
        {
            self.mismatches.push(format!("{name}: caught in {scene}"));
        }
    }

    fn replay(&mut self, case: &Case) {
        self.cases += 1;
        // 改坏确认 `thorns_*`：荆棘的几率、伤害、耐久、音高各改一处。
        // Break self-tests `thorns_*`: one change each to the thorns chance, damage, item
        // damage and sound pitch.
        mc_bamboo_blocks::entity::post_attack::set_oracle_break(
            self.break_test.as_deref().unwrap_or(""),
        );
        if case.spawn_result.is_some() {
            self.replay_spawn_landing(case);
            return;
        }
        if case.life.is_some() {
            self.replay_player_life(case);
            return;
        }
        if case.effect_scene.is_some() {
            let before = self.mismatches.len();
            self.replay_player_effects(case);
            self.label_break(
                before,
                &[
                    ("effect_duration", "effect_"),
                    ("effect_flags", "effect_"),
                    ("effect_clear", "effect_"),
                ],
                &case.name,
            );
            return;
        }
        if case.env_scene.is_some() {
            self.replay_player_env(case);
            return;
        }
        if case.bundle_use_scene.is_some() {
            self.replay_player_bundle_use(case);
            return;
        }
        if case.horn_use_scene.is_some() {
            self.replay_player_horn_use(case);
            return;
        }
        if case.consume_scene.is_some() {
            self.replay_player_consume(case);
            return;
        }
        if case.player_steps.is_some() {
            let before = self.mismatches.len();
            self.replay_player_hurt(case);
            // 改坏确认时报错行冠上改坏名，自检按它认。
            // Under a break check, prefix the mismatch lines with its name for the self-test.
            if let Some(name) = self.break_test.clone() {
                for message in &mut self.mismatches[before..] {
                    *message = format!("{name}: {message}");
                }
            }
            return;
        }
        // 吃草场景先确认官方那一侧真的发生了场景想测的事。
        // Grazing scenes first confirm the official side did what the scene is for.
        if let Some(steps) = &case.block_steps
            && let Some(error) = grazing::coverage_error(&case.name, &case.blocks, steps)
        {
            self.mismatch(error);
        }
        // 改坏确认：故意改一处生产参数，对拍必须报不一致。
        let break_test = self.break_test.as_deref();
        mc_bamboo_blocks::entity::mob::spellcaster::set_oracle_tamper(break_test.unwrap_or(""));
        let mut level = MobLevel {
            blocks: HashMap::new(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: case.players.iter().map(|player| player.looting).collect(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                locates_structures: false,
                halloween: false,
                empty_egg_gift: case.name == "chicken_lay_empty"
                    && self.break_test.as_deref() != Some("chicken_empty"),
                cat_hut_left: None,
                cat_hut_origin: false,
                single_chunk: matches!(
                    case.name.as_str(),
                    "enderman_day_unloaded" | "zombie_turtle_ai_unloaded"
                ) && self.break_test.as_deref() != Some("loaded_columns"),
                non_ticking_chunk: None,
                clock: 0,
                world_seed: 0,
                inhabited_time: 0,
                accumulates_inhabited: case.name.starts_with("zombie_inhabited_"),
                can_see_sky: case.monsters_burn,
                covered_sky_pos: None,
                nether: false,
                exposed_sky_y: None,
                snow_golem_melts: false,
                villager_activity: None,
                baby_villager_activity: None,
                sky_darken: case.sky_darken,
                difficulty: case.difficulty,
                bright_outside: (case.bright_outside || !zombie_style(&case.name))
                    && !(case.name.starts_with("drowned_day_")
                        && self.break_test.as_deref() == Some("drowned_night")),
                monsters_burn: if zombie_style(&case.name) {
                    case.monsters_burn
                } else {
                    true
                },
                sea_level: case.sea_level,
                raining: case.raining,
                thundering: false,
                bees_stay: None,
                spawner_light: None,
                compare_equipment: case.pickup_loot
                    || case.name.starts_with("drowned_reload_")
                    || case.name.starts_with("fox_stew_")
                    || case.name.starts_with("fox_prey_")
                    || case.name.starts_with("activity_other_hoglin_breed"),
                player_sleep: None,
                trial_spawner_omen: (false, None),
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(case.first_id),
            players: case
                .players
                .iter()
                .enumerate()
                .map(|(index, player)| PlayerView {
                    main_arm_right: true,
                    fall_flying: false,
                    shoulder_left: None,
                    shoulder_right: None,
                    // 官方一侧的玩家 UUID 是 (1, 2 + 下标)；狼认主人要用它。
                    // The official players use UUID (1, 2 + index); wolves match owners by it.
                    uuid: Some(((1_u128 << 64) | (2 + index as u128)).to_be_bytes()),
                    uid: player.id,
                    yaw: 0.0,
                    pitch: 0.0,
                    position: Vec3::new(
                        f64::from_bits(player.x as u64),
                        f64::from_bits(player.y as u64),
                        f64::from_bits(player.z as u64),
                    ),
                    delta: Vec3::default(),
                    width: 0.6,
                    height: 1.8,
                    eye_height: f32::from_bits(player.eye as u32),
                    health: 20.0,
                    look_direction: Vec3::view_vector(
                        f32::from_bits(player.yaw as u32),
                        f32::from_bits(player.pitch as u32),
                    ),
                    gaze_disguise: false,
                    piglin_safe_armor: false,
                    alive: true,
                    spectator: false,
                    game_mode: 0,
                    mining_fatigue: None,
                    creative: false,
                    flying: false,
                    explosion_knockback_resistance: 0.0,
                    sneaking: false,
                    sprinting: false,
                    swimming: false,
                    invisible: false,
                    armor_cover: 0.0,
                    main_hand: player.item,
                    off_hand: 0,
                    team: u32::try_from(player.team).ok(),
                    combat: mc_bamboo_blocks::entity::ctx::PlayerCombat {
                        vehicle: (case.name == "armadillo_rider").then_some(case.first_id + 1),
                        ..Default::default()
                    },
                    effects: Default::default(),
                })
                .collect(),
            game: (case.real_players || case.pet_chat.is_some()).then(|| {
                let health = f32::from_bits(case.player_health as u32);
                let setups: Vec<_> = case
                    .players
                    .iter()
                    .enumerate()
                    .map(|(index, player)| mc_bamboo_game::ReplayPlayerSetup {
                        id: player.id,
                        uuid: (1_u128 << 64) | (2 + index as u128),
                        name: format!("ZombieOracle{index}"),
                        position: Vec3::new(
                            f64::from_bits(player.x as u64),
                            f64::from_bits(player.y as u64),
                            f64::from_bits(player.z as u64),
                        ),
                        health,
                        seed: 0x0DDB_1A5E_5BAD_5EED_i64.wrapping_add(index as i64),
                        creative: index == 0 && case.player_creative,
                    })
                    .collect();
                let mut players = mc_bamboo_game::ReplayPlayers::new(case.difficulty, &setups);
                if matches!(
                    case.name.as_str(),
                    "piglin_extra_loved" | "activity_other_hoglin_breed_survival"
                ) {
                    for player in &case.players {
                        players.equip(
                            player.id,
                            mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                            ItemStack::new(player.item, 1),
                        );
                    }
                }
                players
            }),
            inhabited: Default::default(),
            mob_teams: if matches!(break_test, Some("zombie_team")) {
                // 改坏确认：生物不进队伍，同队的玩家也会被当成目标。
                HashMap::new()
            } else {
                case.cows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, cow)| {
                        let team = u32::try_from(cow.team).ok()?;
                        Some(((index as u128 + 1).to_be_bytes(), team))
                    })
                    .collect()
            },
            ignore_bed_monsters: matches!(break_test, Some("zombie_bed")),
            short_hunger: matches!(break_test, Some("zombie_hunger")),
            wrong_was_hurt: matches!(break_test, Some("zombie_was_hurt")),
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: match break_test {
                Some("explode_tnt_hurt") => 1,
                Some("explode_tnt_center") => 2,
                _ => 0,
            },
            shoulder: Default::default(),
            raid: case.raid.map(raid_view_from),
        };
        player_armor::equip(case, &mut level);
        for &[x, y, z, state] in &case.blocks {
            level
                .blocks
                .insert(BlockPos::new(x, y, z), BlockState(state as u32));
        }
        if case.poi {
            level.register_poi_from_blocks();
            for at in &case.poi_take {
                let pos = BlockPos::new(at[0], at[1], at[2]);
                // 和 Java 侧 `PoiManager.take` 一样占一张票，让 `isVillage` 按占用计。
                level.poi_take(pos, u32::MAX);
            }
        }
        level.rules.spawn_monsters = case.name != "zombie_reinforce_disabled";
        level.rules.universal_anger = case.name.ends_with("_universal_on");
        if case.name.ends_with("_no_grief") {
            // 和 `MobOracle.play` 一样按场景名关掉 `mobGriefing`。
            // Turn `mobGriefing` off by scene name, like `MobOracle.play`.
            level.rules.mob_griefing = false;
        }
        if let (Some(game), Some(player)) = (level.game.as_mut(), case.players.first()) {
            shield::setup_player(case.shield_setup, game, player.id);
        }
        if matches!(break_test, Some("zombie_egg")) {
            // 改坏确认：关掉 `mobGriefing`，海龟蛋既不会被踩坏也不会被啄碎。
            level.rules.mob_griefing = false;
        }
        let mut ticks = BlockTicks::new();
        ticks.set_time(case.start_time);
        let mut ids = Vec::new();
        // TNT 场景：额外实体的 ID，排在所有牛之后（和官方 setId(FIRST_ID + mobs.size()) 一致）。
        let mut tnt_id: Option<i32> = None;
        let mut tracking = EntityTracking::default();
        let sound_source = mc_bamboo_blocks::LegacyRandom::new(12345);
        {
            let mut world = World::new(&mut level, &mut ticks);
            for (index, cow) in case.cows.iter().enumerate() {
                let position = Vec3::new(
                    f64::from_bits(cow.x as u64),
                    f64::from_bits(cow.y as u64),
                    f64::from_bits(cow.z as u64),
                );
                let yaw = f32::from_bits(cow.yaw as u32);
                // 场景编号（两侧同一套，别撞号）：1 僵尸、2 尸壳、3 猪、4 羊、5 鸡、
                // 6 兔子、7 狐狸、8 狼、9..=12 马科、13 犰狳、14 山羊、15 熊猫、
                // 16 北极熊、17 哞菇、18 青蛙、19 蝌蚪、20 骆驼、24 嗅探兽、25 骷髅马、
                // 40..=43 敌对生物、60 海龟，其余是牛。
                // Scene kind ids (one shared set, no collisions): 1 zombie, 2 husk,
                // 3 pig, 4 sheep, 5 chicken, 6 rabbit, 7 fox, 8 wolf, 9..=12 equines,
                // 13 armadillo, 14 goat, 15 panda, 16 polar bear, 17 mooshroom,
                // 18 frog, 19 tadpole, 20 camel, 24 sniffer, 25 skeleton horse,
                // 40..=43 hostiles, 60 turtle; anything else is a cow.
                let kind = match cow.kind {
                    1 => mc_bamboo_blocks::entity::mob::MobType::Zombie,
                    2 => mc_bamboo_blocks::entity::mob::MobType::Husk,
                    3 => mc_bamboo_blocks::entity::mob::MobType::Pig,
                    4 => mc_bamboo_blocks::entity::mob::MobType::Sheep,
                    5 => mc_bamboo_blocks::entity::mob::MobType::Chicken,
                    6 => mc_bamboo_blocks::entity::mob::MobType::Rabbit,
                    7 => mc_bamboo_blocks::entity::mob::MobType::Fox,
                    8 => mc_bamboo_blocks::entity::mob::MobType::Wolf,
                    9..=12 => equine::scene_kind(cow.kind),
                    95 => mc_bamboo_blocks::entity::mob::MobType::TraderLlama,
                    13 => mc_bamboo_blocks::entity::mob::MobType::Armadillo,
                    14 => mc_bamboo_blocks::entity::mob::MobType::Goat,
                    18 => mc_bamboo_blocks::entity::mob::MobType::Frog,
                    19 => mc_bamboo_blocks::entity::mob::MobType::Tadpole,
                    20 => mc_bamboo_blocks::entity::mob::MobType::Camel,
                    24 => mc_bamboo_blocks::entity::mob::MobType::Sniffer,
                    // 26 美西螈、27 鱿鱼：美西螈大脑场景。
                    // 26 axolotl, 27 squid: the axolotl brain scenes.
                    26 => mc_bamboo_blocks::entity::mob::MobType::Axolotl,
                    27 => mc_bamboo_blocks::entity::mob::MobType::Squid,
                    // 28 鹦鹉螺：繁殖场景。 / 28 nautilus: the breeding scene.
                    28 => mc_bamboo_blocks::entity::mob::MobType::Nautilus,
                    155 => mc_bamboo_blocks::entity::mob::MobType::ZombieHorse,
                    154 => mc_bamboo_blocks::entity::mob::MobType::Zoglin,
                    153 => mc_bamboo_blocks::entity::mob::MobType::Hoglin,
                    152 => mc_bamboo_blocks::entity::mob::MobType::ZombieVillager,
                    151 => mc_bamboo_blocks::entity::mob::MobType::Endermite,
                    150 => mc_bamboo_blocks::entity::mob::MobType::Giant,
                    149 => mc_bamboo_blocks::entity::mob::MobType::ElderGuardian,
                    148 => mc_bamboo_blocks::entity::mob::MobType::Breeze,
                    146 => mc_bamboo_blocks::entity::mob::MobType::Allay,
                    147 => mc_bamboo_blocks::entity::mob::MobType::HappyGhast,
                    140 => mc_bamboo_blocks::entity::mob::MobType::Cod,
                    141 => mc_bamboo_blocks::entity::mob::MobType::Salmon,
                    142 => mc_bamboo_blocks::entity::mob::MobType::TropicalFish,
                    143 => mc_bamboo_blocks::entity::mob::MobType::Pufferfish,
                    144 => mc_bamboo_blocks::entity::mob::MobType::Dolphin,
                    145 => mc_bamboo_blocks::entity::mob::MobType::ZombieNautilus,
                    29 => mc_bamboo_blocks::entity::mob::MobType::Bee,
                    25 => mc_bamboo_blocks::entity::mob::MobType::SkeletonHorse,
                    15 => mc_bamboo_blocks::entity::mob::MobType::Panda,
                    16 => mc_bamboo_blocks::entity::mob::MobType::PolarBear,
                    17 => mc_bamboo_blocks::entity::mob::MobType::Mooshroom,
                    21 => mc_bamboo_blocks::entity::mob::MobType::Ocelot,
                    22 => mc_bamboo_blocks::entity::mob::MobType::Cat,
                    23 => mc_bamboo_blocks::entity::mob::MobType::Parrot,
                    44 => mc_bamboo_blocks::entity::mob::MobType::Skeleton,
                    45 => mc_bamboo_blocks::entity::mob::MobType::Stray,
                    46 => mc_bamboo_blocks::entity::mob::MobType::Bogged,
                    40 => mc_bamboo_blocks::entity::mob::MobType::Creeper,
                    41 => mc_bamboo_blocks::entity::mob::MobType::Spider,
                    42 => mc_bamboo_blocks::entity::mob::MobType::CaveSpider,
                    43 => mc_bamboo_blocks::entity::mob::MobType::Enderman,
                    50 => mc_bamboo_blocks::entity::mob::MobType::Slime,
                    90 => mc_bamboo_blocks::entity::mob::MobType::MagmaCube,
                    91 => mc_bamboo_blocks::entity::mob::MobType::WitherSkeleton,
                    92 => mc_bamboo_blocks::entity::mob::MobType::ZombifiedPiglin,
                    93 => mc_bamboo_blocks::entity::mob::MobType::Piglin,
                    94 => mc_bamboo_blocks::entity::mob::MobType::PiglinBrute,
                    51 => mc_bamboo_blocks::entity::mob::MobType::Witch,
                    52 => mc_bamboo_blocks::entity::mob::MobType::Drowned,
                    53 => mc_bamboo_blocks::entity::mob::MobType::Pillager,
                    54 => mc_bamboo_blocks::entity::mob::MobType::Vindicator,
                    55 => mc_bamboo_blocks::entity::mob::MobType::Ravager,
                    56 => mc_bamboo_blocks::entity::mob::MobType::Villager,
                    63 => mc_bamboo_blocks::entity::mob::MobType::Evoker,
                    64 => mc_bamboo_blocks::entity::mob::MobType::Vex,
                    65 => mc_bamboo_blocks::entity::mob::MobType::Illusioner,
                    60 => mc_bamboo_blocks::entity::mob::MobType::Turtle,
                    61 => mc_bamboo_blocks::entity::mob::MobType::Parched,
                    62 => mc_bamboo_blocks::entity::mob::MobType::CamelHusk,
                    // 130 炽足兽（下界生物各占一段编号，避开 90 段）。
                    // 130 strider (each nether batch has its own range, clear of the 90s).
                    130 => mc_bamboo_blocks::entity::mob::MobType::Strider,
                    // 131 潜影贝：山羊长跳场景里的硬碰撞实体。
                    // 131 shulker: the hard collider in the goat long-jump scene.
                    131 => mc_bamboo_blocks::entity::mob::MobType::Shulker,
                    // 96 铁傀儡、97 铜傀儡：铁傀儡送花场景。
                    // 96 iron golem, 97 copper golem: the iron golem flower scenes.
                    96 => mc_bamboo_blocks::entity::mob::MobType::IronGolem,
                    97 => mc_bamboo_blocks::entity::mob::MobType::CopperGolem,
                    _ => mc_bamboo_blocks::entity::mob::MobType::Cow,
                };
                // 幼年标志和破门是僵尸一系专属的起始状态。
                // The baby flag and door breaking are zombie-only start state.
                let zombie_kind = matches!(
                    kind,
                    mc_bamboo_blocks::entity::mob::MobType::Zombie
                        | mc_bamboo_blocks::entity::mob::MobType::Husk
                        | mc_bamboo_blocks::entity::mob::MobType::ZombifiedPiglin
                );
                let mut mob = Entity::by_mob_type(kind, position);
                if case.name.starts_with("wolf_owner_legacy_") && cow.owner >= 0 {
                    use mc_bamboo_nbt::Tag;
                    let owner = uuid::Uuid::from_u64_pair(1, 2);
                    let raw = if case.name.ends_with("_uuid") {
                        owner.to_string()
                    } else if case.name.ends_with("_cache") {
                        "keeper".to_owned()
                    } else {
                        "Notch".to_owned()
                    };
                    let tag = Tag::Compound(vec![("Owner".to_owned(), Tag::String(raw))]);
                    mc_bamboo_blocks::entity::mob::nbt::load_into(&mut mob, &tag).unwrap();
                    mob.position = position;
                    if break_test != Some("wolf_legacy") {
                        mc_bamboo_game::region::chunk_content::resolve_legacy_owner(
                            mob.kind.mob_mut().unwrap(),
                            false,
                            |name| name.eq_ignore_ascii_case("Keeper").then_some(owner),
                        );
                    }
                }
                mob.set_uuid((index as u128 + 1).to_be_bytes());
                let id = world.spawn_entity(mob);
                world.with_entity_mut(id, &mut |entity| {
                    entity.random = JavaRandom::new(cow.seed);
                    if cow.kind == 141 || cow.kind == 142 {
                        entity.with_mob(|me, mob| {
                            let i = index as i32;
                            mob.fish.variant = if cow.kind == 141 {
                                i
                            } else {
                                (i << 8) | (i << 16) | ((14 - i) << 24)
                            };
                            mc_bamboo_blocks::entity::mob::fish::refresh_dimensions(me, mob);
                        });
                    }
                    entity.y_rot = yaw;
                    entity.old_position = position;
                    if case.on_ground {
                        entity.on_ground = true;
                    }
                    // 改坏确认 `frost_radius`：不给 0 号生物穿靴子，结冰格子必须全对不上。
                    // Break check `frost_radius`: no boots means no frozen cells.
                    if !case.boot_enchantment.is_empty()
                        && index == 0
                        && break_test != Some("frost_radius")
                    {
                        // 官方场景给 0 号生物穿附魔靴子并设 onGround；同种子、
                        // 同装备才能让 location_changed 效果逐刻对齐。
                        entity.on_ground = true;
                        if let Some(mob) = entity.kind.mob_mut() {
                            // 改坏确认 `frost_level`：等级一律按 1 算，2 级场景的
                            // 外圈格子必须报不一致。
                            let level = if break_test == Some("frost_level") {
                                1
                            } else {
                                case.boot_enchantment_level
                            };
                            set_enchanted_boots(mob, &case.boot_enchantment, level);
                        }
                    }
                    if let Some(mob) = entity.kind.mob_mut() {
                        mob.x_rot = 0.0;
                        mob.y_rot_o = yaw;
                        mob.x_rot_o = 0.0;
                        // 场景在 setYBodyRot 之前调 setYHeadRot，山羊按旧身体朝向夹角。
                        // The scene calls setYHeadRot first, so goats clamp against the old body yaw.
                        mob.y_head_rot = if kind == mc_bamboo_blocks::entity::mob::MobType::Goat {
                            mc_bamboo_blocks::entity::mob::goat::clamped_head_rot(mob.y_body_rot, yaw)
                        } else {
                            yaw
                        };
                        mob.y_body_rot = yaw;
                        if case.name.starts_with("camel_seated_") {
                            mc_bamboo_blocks::entity::mob::camel::read_pose(mob, -1);
                            entity.dimensions = mob.dimensions();
                        }
                        if kind == mc_bamboo_blocks::entity::mob::MobType::Mooshroom {
                            // 哞菇场景借 wool 字段选品种。
                            // Mooshroom scenes reuse the wool field for the type.
                            mob.mooshroom.brown = cow.wool != 0;
                        } else {
                            mob.wool = cow.wool;
                        }
                        brain::setup(
                            entity.random.state(),
                            mob,
                            &cow.sensors,
                            cow.scute,
                            break_test,
                        );
                        // 鸡的蛋计时由 Java 一侧报过来（构造时抽的值）；缺省保留 Bamboo 的。
                        // The chicken's egg timer comes from Java (drawn in its constructor).
                        if cow.egg > 0 {
                            mob.egg_time = cow.egg;
                        }
                        if cow.tentacle != 0 {
                            mob.squid.tentacle_speed = f32::from_bits(cow.tentacle);
                        }
                        if cow.temper >= 0
                            && let Some(state) = mob.equine.as_mut()
                        {
                            state.temper = cow.temper;
                        }
                        if kind == mc_bamboo_blocks::entity::mob::MobType::Panda {
                            use mc_bamboo_blocks::entity::mob::panda::Gene;
                            let main = cow.genes.first().copied().unwrap_or(0);
                            let hidden = cow.genes.get(1).copied().unwrap_or(0);
                            mob.panda.main_gene = Gene::from_id(i32::from(main));
                            mob.panda.hidden_gene = Gene::from_id(i32::from(hidden));
                            if cow.held != 0 {
                                mob.equipment.set(
                                    mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                    ItemStack::new(cow.held, 1),
                                );
                            }
                        }
                        if case.pet_chat.is_some() {
                            mob.custom_name = Some(mc_bamboo_nbt::Tag::String("Ash".into()));
                        }
                        if case.name.starts_with("fox_defend_") {
                            mob.fox.add_trusted(((1u128 << 64) | 2).to_be_bytes());
                        }
                        if case.name.starts_with("wolf_owner_") {
                            if index == 0 {
                                mob.no_ai = true;
                            } else {
                                mob.goals
                                    .goals
                                    .retain(|entry| entry.goal.name() == "FollowOwnerGoal");
                            }
                        }
                        if case.name.starts_with("wolf_body_") {
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::Body,
                                ItemStack::new(mc_bamboo_data::items::IRON_CHESTPLATE, 1),
                            );
                        }
                            // 和官方一侧一样，铜傀儡的搬运冷却定成 65。
                            // Pin the copper golem's transport cooldown to 65, as vanilla does.
                            if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::CopperGolem
                                && let Some(brain) = mob.brain.as_mut()
                            {
                                use mc_bamboo_blocks::entity::mob::brain::memory::{
                                    MemoryType, MemoryValue,
                                };
                                brain.memories.set(
                                    MemoryType::TransportItemsCooldownTicks,
                                    MemoryValue::Int(65),
                                );
                            }
                        // 送花场景：收花的一方不跑 AI。
                        // Flower scenes: the receiver runs no AI.
                        if case.name.starts_with("golem_offer_") && index == 1 {
                            mob.no_ai = true;
                            // 隐身场景：和官方一样一开始就挂上隐身效果。
                            // Invisible scenes: invisibility from the start, as vanilla does.
                            if case.name.starts_with("golem_offer_flower_invisible_") {
                                mob.effects.add(
                                    mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                                        mc_bamboo_data::registries::mob_effect::INVISIBILITY,
                                        1_000_000,
                                        0,
                                    ),
                                );
                            }
                        }
                        if case.name.starts_with("fox_alert_") && index == 1 {
                            mob.no_ai = true;
                            mob.shift_key_down = case.name.ends_with("_discrete");
                        }
                        if matches!(case.name.as_str(), "activity_other_zombie_horse_armor" | "activity_other_zombie_nautilus_armor") {
                            let armor = if kind == mc_bamboo_blocks::entity::mob::MobType::ZombieHorse {
                                mc_bamboo_data::items::IRON_HORSE_ARMOR
                            } else {
                                mc_bamboo_data::items::IRON_NAUTILUS_ARMOR
                            };
                            mob.equipment.set(mc_bamboo_protocol::packet::play::EquipmentSlot::Body, ItemStack::new(armor, 1));
                        }
                        if case.name == "rabbit_killer_hunts" {
                            use mc_bamboo_blocks::entity::mob::rabbit::{self, Variant};
                            rabbit::set_variant(mob, Variant::Evil);
                        }
                        if case.name.starts_with("fox_stew_") {
                            let count = if case.name.ends_with("_single") { 1 } else { 2 };
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                ItemStack::new(mc_bamboo_data::items::MUSHROOM_STEW, count),
                            );
                            mob.fox.ticks_since_eaten = 600;
                        }
                        pillager::setup(&case.name, index, mob);
                        shield::setup_mob(case.shield_setup, index, mob);
                        // 改坏确认 `zombie_pickup_off`：不打开捡物，装备列和掉落都对不上。
                        // Break check `zombie_pickup_off`: pickup stays off.
                        if case.pickup_loot && break_test != Some("zombie_pickup_off") {
                            mob.can_pick_up_loot = true;
                        }
                        // 改坏确认 `creeper_avoid_cat`：苦力怕不怕猫和豹猫。
                        // Break check `creeper_avoid_cat`: the creeper fears no cats.
                        if break_test == Some("creeper_avoid_cat")
                            && kind == mc_bamboo_blocks::entity::mob::MobType::Creeper
                        {
                            mob.goals.remove_avoid_goals_for_oracle();
                        }
                        if cow.owner >= 0 && let Some(state) = mob.equine.as_mut() {
                            state.tame = true;
                            if kind.is_llama() {
                                state.strength = if index == 0 { 2 } else { 4 };
                            }
                            state.owner = Some(((1_u128 << 64) | (2 + cow.owner as u128)).to_be_bytes());
                        }
                        if cow.owner >= 0 && mc_bamboo_blocks::entity::mob::tame::is_tamable(kind)
                            && !case.name.starts_with("wolf_owner_legacy_") {
                            // 和官方 `setTame(true, false)` + `setOwner(player)` 一样：只设驯服位
                            // （猫顺带重排目标）和主人 UUID (1, 2 + 下标)。
                            // Like vanilla `setTame(true, false)` + `setOwner(player)`: the flag
                            // (cats also reassess their goals) and the owner UUID (1, 2 + index).
                            mc_bamboo_blocks::entity::mob::tame::set_tame(mob, true, false);
                            mob.tame.owner =
                                Some(((1_u128 << 64) | (2 + cow.owner as u128)).to_be_bytes());
                        }
                        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::WitherSkeleton {
                            // `WitherSkeleton.finalizeSpawn` 给的石剑和攻击力 4，两边都手动装上。
                            // The stone sword and attack 4 from `WitherSkeleton.finalizeSpawn`,
                            // set by hand on both sides.
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                ItemStack::new(mc_bamboo_data::items::STONE_SWORD, 1),
                            );
                            mob.attributes.set_base(
                                mc_bamboo_data::registries::attribute::ATTACK_DAMAGE,
                                4.0,
                            );
                        }
                        piglin::setup(cow.age, BlockPos::containing(position), mob);
                        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::ZombifiedPiglin {
                            // `ZombifiedPiglin.populateDefaultEquipmentSlots` 常见的那把金剑。
                            // The usual golden sword of
                            // `ZombifiedPiglin.populateDefaultEquipmentSlots`.
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                ItemStack::new(mc_bamboo_data::items::GOLDEN_SWORD, 1),
                            );
                        }
                        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Illusioner {
                            // `IllusionerScenes.setup`：幻术师主手要一把弓，`RangedBowAttackGoal`
                            // 才射得出去（`finalizeSpawn` 不跑，两边都手动装备）。
                            // `IllusionerScenes.setup`: the illusioner needs a bow in hand for
                            // `RangedBowAttackGoal`; `finalizeSpawn` is skipped, so equip it.
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                ItemStack::new(mc_bamboo_data::items::BOW, 1),
                            );
                        }
                        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Vex
                            && case.name.starts_with("vex_life")
                        {
                            // `SpellScenes.setup`：恼鬼有限生命场景给 20 刻的倒计时。
                            // `SpellScenes.setup`: the limited-life scenes start at 20 ticks.
                            mob.vex.has_limited_life = true;
                            mob.vex.limited_life_ticks = 20;
                        }
                        if case.raid.is_some() && mob.mob_type.is_raider() {
                            // 袭击行为场景：生物已经加入袭击（和 Java 侧 `setCurrentRaid` 对齐）。
                            mob.raider.raid_id = Some(1);
                            mob.raider.wave = 1;
                            mob.raider.can_join_raid = true;
                            // 改坏确认：把波次改错，状态串从第一刻起就不一致。
                            if matches!(break_test, Some("raid_mob_wave")) {
                                mob.raider.wave = 2;
                            }
                            // 改坏确认：不加入袭击，破门 / 穿村等袭击目标永远不启动。
                            if matches!(break_test, Some("raid_mob_join")) {
                                mob.raider.raid_id = None;
                            }
                            // 改坏确认：把队长标志置位，状态串里 `is_captain` 直接不一致。
                            if matches!(break_test, Some("raid_mob_captain")) {
                                mob.raider.patrol_leader = true;
                            }
                            // 改坏确认：把劫掠兽的咆哮计时改错，状态串的计时列不一致。
                            if matches!(break_test, Some("raid_mob_stun")) {
                                mob.ravager.roar_tick = 3;
                            }
                        }
                        mob.creeper.powered = cow.creeper & 1 != 0;
                        mob.creeper.ignited = cow.creeper & 2 != 0;
                        if cow.carried != 0 {
                            mob.set_carried_block(Some(BlockState(cow.carried as u32)));
                        }
                        // 海龟场景：把开局带蛋和家方块写进状态，和官方那一侧一致。
                        // Turtle scenes: seed the starting has-egg flag and home position,
                        // matching the official side.
                        if kind == mc_bamboo_blocks::entity::mob::MobType::Turtle {
                            mob.turtle.home_pos = BlockPos::new(
                                cow.turtle_home[0],
                                cow.turtle_home[1],
                                cow.turtle_home[2],
                            );
                            mob.turtle.has_egg = cow.turtle_egg;
                            // 改坏确认：把带蛋标志取反，产卵场景从第一刻起状态就不一致。
                            // Break-self-test: flip the has-egg flag so the lay scenes mismatch.
                            if matches!(break_test, Some("turtle_egg")) {
                                mob.turtle.has_egg = !mob.turtle.has_egg;
                            }
                        }
                    }
                    entity.remaining_fire_ticks = case.fire_ticks;
                    if case.oxygen_bonus > 0.0
                        && let Some(mob) = entity.kind.mob_mut()
                    {
                        mob.attributes.set_base_for_oracle(
                            mc_bamboo_data::registries::attribute::OXYGEN_BONUS,
                            case.oxygen_bonus,
                        );
                    }
                    if let Some(mob) = entity.kind.mob_mut()
                        && kind == mc_bamboo_blocks::entity::mob::MobType::Fox
                    {
                        mc_bamboo_blocks::entity::mob::fox::set_sleep_countdown(mob, cow.sleep);
                        if case.fox_hunts {
                            mc_bamboo_blocks::entity::mob::fox::set_target_goals(mob);
                        }
                    }
                    let slime = kind.is_slime_like();
                    if slime {
                        // 史莱姆场景用「年龄」那一列带大小；移动控制的目标角度对齐成场景的朝向。
                        // Slime scenes carry the size in the age column; the move control's
                        // target angle is aligned with the scene yaw.
                        entity.with_mob(|me, mob| {
                            mc_bamboo_blocks::entity::mob::slime::set_size(me, mob, cow.age, true);
                            mob.cube.move_y_rot = yaw;
                        });
                        entity.y_rot = yaw;
                        if let Some(mob) = entity.kind.mob_mut() {
                            mob.y_body_rot = yaw;
                        }
                    }
                    let tadpole = kind == mc_bamboo_blocks::entity::mob::MobType::Tadpole;
                    if tadpole {
                        // 蝌蚪的「年龄」那一列是它自己的 `Tadpole.age`。
                        // For tadpoles the age column is their own `Tadpole.age`.
                        entity.with_mob(|_, mob| mob.tadpole_age = cow.age);
                    }
                    // 猪灵的「年龄」那一列是装备位，`piglin::setup` 已经处理过。
                    // A piglin's age column holds equipment bits, handled in `piglin::setup`.
                    let piglin_bits = matches!(
                        kind,
                        mc_bamboo_blocks::entity::mob::MobType::Piglin
                            | mc_bamboo_blocks::entity::mob::MobType::PiglinBrute
                    );
                    if cow.age != 0 && !slime && !tadpole && !piglin_bits {
                        // 牛按 `AgeableMob` 的负年龄判幼年；僵尸场景沿用
                        // Java 一侧的 `setBaby(age != 0)`，正数也表示幼年。
                        let baby = zombie_kind || cow.age < 0;
                        let (width, height, eye) = kind.dimensions(baby);
                        entity.dimensions = (width, height);
                        if let Some(mob) = entity.kind.mob_mut() {
                            if zombie_kind {
                                mob.set_zombie_baby(true);
                                mob.can_break_doors =
                                    case.difficulty == 3 && !self.no_break_doors();
                                if mob.can_break_doors {
                                    mob.navigation.flags.can_open_doors = true;
                                    mob.goals.insert_break_door();
                                }
                            } else {
                                mob.age = cow.age;
                            }
                            if kind == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
                                mc_bamboo_blocks::entity::mob::happy_ghast::age_boundary_reached(mob);
                            }
                            if kind == mc_bamboo_blocks::entity::mob::MobType::Goat {
                                // `setAge` 跨过 0 时 `Goat.ageBoundaryReached` 换攻击力。
                                // Crossing zero in `setAge` runs `Goat.ageBoundaryReached`.
                                mc_bamboo_blocks::entity::mob::goat::age_boundary_reached(mob);
                            }
                            mob.eye_height = eye;
                        }
                    } else if zombie_kind
                        && case.difficulty == 3
                        && !self.no_break_doors()
                        && let Some(mob) = entity.kind.mob_mut()
                    {
                        mob.can_break_doors = true;
                        mob.navigation.flags.can_open_doors = true;
                        mob.goals.insert_break_door();
                    }
                });
                if case.name.starts_with("zombie_") {
                    world.with_entity_mut(id, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            if matches!(break_test, Some("zombie_goal_order")) {
                                // 改坏确认：按优先级排序会打乱官方注册顺序。
                                mob.goals.sort_by_priority_for_oracle();
                            }
                            match break_test {
                                Some("zombie_speed") => {
                                    mob.attributes.set_base_for_oracle(
                                        mc_bamboo_data::registries::attribute::MOVEMENT_SPEED,
                                        0.2,
                                    );
                                }
                                Some("zombie_attack") => {
                                    mob.attributes.set_base_for_oracle(
                                        mc_bamboo_data::registries::attribute::ATTACK_DAMAGE,
                                        2.0,
                                    );
                                }
                                Some("zombie_burn") => {
                                    // 燃烧阈值改成永不触发。
                                    mob.ticks_frozen = 140;
                                }
                                Some("zombie_xp") => {
                                    mob.health = 1.0;
                                }
                                Some("zombie_baby") => {
                                    mob.set_zombie_baby(!mob.zombie_baby);
                                }
                                // 改坏确认：鸡骑士的乘客换成成年，VEHICLE 附着点从
                                // BABY_DIMENSIONS 的 0.1875 变回 0.7，骑手 y 立刻错。
                                Some("ride_baby") if index as i32 == case.ride_passenger => {
                                    mob.set_zombie_baby(!mob.zombie_baby);
                                }
                                _ => {}
                            }
                            if case.helmet != 0 {
                                let mut helmet =
                                    mc_bamboo_protocol::item::ItemStack::new(case.helmet, 1);
                                // 改坏确认：头盔多掉一点耐久，烧坏的时刻和装备包都会提前。
                                let damage = case.helmet_damage
                                    + i32::from(matches!(break_test, Some("zombie_helmet")));
                                if damage != 0 {
                                    mc_bamboo_blocks::durability::set_damage_value(
                                        &mut helmet,
                                        damage,
                                    );
                                }
                                mob.equipment.set(
                                    mc_bamboo_protocol::packet::play::EquipmentSlot::Head,
                                    helmet,
                                );
                            }
                        }
                    });
                }
                // 荆棘场景：生物身上的盔甲，相当于用命令给的装备（Java `ThornsScenes.equip`）。
                // Thorns scenes: armour on the mob, like equipment given by a command (Java
                // `ThornsScenes.equip`).
                for &[mob, slot, item, thorns] in &case.mob_armor {
                    if mob as usize != index {
                        continue;
                    }
                    let stack = player_armor::armor_piece([slot, item, 0, 0, 0, thorns]);
                    world.with_entity_mut(id, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            mob.equipment
                                .set(player_armor::SLOTS[slot as usize], stack.clone());
                        }
                    });
                }
                if case.persisted || case.no_ai {
                    // 骑乘场景：和官方 `setPersistenceRequired` / `setNoAi` 一样设置。
                    world.with_entity_mut(id, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            if case.persisted {
                                mob.persistence_required = true;
                            }
                            if case.no_ai {
                                mob.no_ai = true;
                            }
                        }
                    });
                }
                // 改坏确认：不给骷髅骑士装备弓，`reassessWeaponGoal` 会退回近战目标，
                // 射箭 / SetEquipment 包 / vehicle.lookAt / reach 0 的路径全都不再对拍。
                if index as i32 == case.bow_rider && !matches!(break_test, Some("ride_bow")) {
                    // 骷髅骑士的 `reassessWeaponGoal` 要主手是弓才会启用射箭目标。
                    world.with_entity_mut(id, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            mob.equipment.set(
                                mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                                mc_bamboo_protocol::item::ItemStack::new(
                                    mc_bamboo_data::items::BOW,
                                    1,
                                ),
                            );
                        }
                    });
                }
                world.with_entity_mut(id, &mut piglin::fix_baby_dimensions);
                ids.push(id);
            }
            if case.name.starts_with("zombie_spear_") {
                let item = if case.name.ends_with("_armed") {
                    mc_bamboo_data::items::IRON_SPEAR
                } else {
                    mc_bamboo_data::items::IRON_SWORD
                };
                world.with_entity_mut(ids[0], &mut |e| {
                    e.kind.mob_mut().unwrap().equipment.set(
                        mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
                        mc_bamboo_protocol::item::ItemStack::new(item, 1),
                    );
                });
            }
            if case.name == "panda_watch_player"
                && self.break_test.as_deref() == Some("panda_ignore")
            {
                world.with_entity_mut(ids[0], &mut |e| {
                    let mob = e.kind.mob_mut().unwrap();
                    mob.goals.goals.retain(|g| {
                        !matches!(
                            g.goal,
                            mc_bamboo_blocks::entity::mob::goals::Goal::LookAtPlayer { .. }
                        )
                    });
                });
            }
            if case.name.starts_with("panda_sneeze_target_") {
                world.with_entity_mut(ids[1], &mut |e| {
                    let panda = &mut e.kind.mob_mut().unwrap().panda;
                    panda.sneeze(true);
                    panda.sneeze_counter = 19;
                });
            }
            if case.name == "sniffer_leashed" || case.name == "zombie_caravan_leashed" {
                use mc_bamboo_blocks::entity::mob::leash::{LeashDelayed, set_leashed_to};
                let holder = if case.name == "sniffer_leashed" {
                    world.with_entity_mut(ids[1], &mut |e| e.kind.mob_mut().unwrap().no_ai = true);
                    ids[1]
                } else {
                    ids[3]
                };
                let uuid = world.entity(holder).unwrap().uuid;
                world.with_entity_mut(ids[0], &mut |e| {
                    set_leashed_to(
                        e.kind.mob_mut().unwrap(),
                        holder,
                        LeashDelayed::Entity(uuid),
                    );
                });
            }
            // 骑乘场景：官方 `startRiding` 之后，0 号生物身上坐着这名玩家。
            //
            // Riding scene: after vanilla's `startRiding` this player sits on mob 0.
            if case.rider >= 0
                && let Some(&ridden) = ids.first()
                && let Some(player) = case.players.get(case.rider as usize)
            {
                let rider = player.id;
                world.with_entity_mut(ridden, &mut |entity| {
                    entity.passengers.push(rider);
                });
            }
            // 骑乘场景：官方 `startRiding(vehicle, false, false)`。
            // Riding scenes: vanilla `startRiding(vehicle, false, false)`.
            if case.ride_passenger >= 0
                && case.ride_vehicle >= 0
                && let (Some(&passenger), Some(&vehicle)) = (
                    ids.get(case.ride_passenger as usize),
                    ids.get(case.ride_vehicle as usize),
                )
            {
                world.start_riding(passenger, vehicle);
            }
            // 尸壳骆驼的第二名乘客用放宽到两人的 `canAddPassenger`。
            if case.ride_passenger2 >= 0
                && case.ride_vehicle >= 0
                && let (Some(&passenger), Some(&vehicle)) = (
                    ids.get(case.ride_passenger2 as usize),
                    ids.get(case.ride_vehicle as usize),
                )
            {
                world.start_riding_with_limit(passenger, vehicle, 2);
            }
            // TNT 场景：照官方 `PrimedTnt(level, x+0.5, y, z+0.5, null)` 构造函数起一个
            // 点燃的 TNT。构造时从 `level.random` 取一次 `next_double` 算朝向，位次和官方
            // 一致，后面射线/洗牌的世界随机源仍对齐。
            if let Some([x, y, z]) = case.tnt {
                let position = Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
                let angle = world.random().next_double();
                tnt_id = Some(world.spawn_entity(Entity::primed_tnt(position, angle)));
            }
            player_armor::spawn_anvil(case, &mut world);
            // 队长捡旗场景：一件灾厄旗帜掉落物，零速度、立即可捡，和 Java 侧
            // `new ItemEntity(..., banner, 0, 0, 0)` + `setNoPickUpDelay()` 对齐。
            if let Some(bits) = case.banner {
                let position = Vec3::new(
                    f64::from_bits(bits[0] as u64),
                    f64::from_bits(bits[1] as u64),
                    f64::from_bits(bits[2] as u64),
                );
                let stack = mc_bamboo_blocks::entity::mob::raider::ominous_banner();
                let item = Entity::ground_item_with_delta(position, stack, Vec3::default());
                world.spawn_entity(item);
            }
            piglin::spawn_gold(case.gold_drop, &mut world);
            for &[x, y, z, item, count] in &case.ground_items {
                let position = Vec3::new(
                    f64::from_bits(x as u64),
                    f64::from_bits(y as u64),
                    f64::from_bits(z as u64),
                );
                let stack = ItemStack::new(item as i32, count as i32);
                world.spawn_entity(Entity::ground_item_with_delta(
                    position,
                    stack,
                    Vec3::default(),
                ));
            }
        }
        // 官方一侧每个玩家构造都从实体表取一个号（之后 `setId` 覆盖成 `FIRST_ID + 1024`），
        // Bamboo 的玩家不进实体表，所以跳过同样数量的号，让后面生成的实体（恼鬼、尖牙、
        // 箭）ID 对齐。
        // Vanilla's player constructor draws one id from the entity table (then `setId`
        // overrides it to `FIRST_ID + 1024`); Bamboo players are not in the table, so skip
        // the same number of ids to align later spawned entities (vexes, fangs, arrows).
        // 只有会再生成实体的法术场景需要对齐，其它场景的实体种子和 ID 顺序不动。
        // Only the spell scenes that spawn entities later need the alignment; every
        // other scene keeps its entity seeds and id order untouched.
        if case.name.starts_with("evoker_")
            || case.name.starts_with("vex_")
            || case.name.starts_with("illusioner_")
        {
            for _ in 0..case.players.len() {
                level.entities.ids_handle().allocate();
            }
        }
        if case.pet_chat.is_some() {
            use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
            let mut patch = ComponentPatch::new();
            patch.put(
                mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
                PatchEntry::Set(ComponentValue::CustomName(
                    mc_bamboo_protocol::text::Component::text("Fang"),
                )),
            );
            let (added, removed) = patch.to_opaque();
            let sword = ItemStack {
                added,
                removed,
                ..ItemStack::new(mc_bamboo_data::items::IRON_SWORD, 1)
            };
            level.game.as_mut().unwrap().setup_pet_death(
                case.players[1].id,
                sword,
                !case.name.ends_with("_hidden"),
            );
        }
        if case.name.starts_with("fox_defend_") {
            let victim = level.players[0].uid;
            let attacker = level.players[1].uid;
            level.players[0].combat.tick_count = 7;
            level.players[0].combat.last_hurt_by_mob = Some(attacker);
            level.players[0].combat.last_hurt_by_mob_timestamp = 7;
            if case.name.ends_with("_attacker") {
                level.players[1].combat.last_hurt_mob = Some(victim);
            }
        }
        let Some(first) = case.steps.first() else {
            self.mismatch(format!("{}: no steps", case.name));
            return;
        };
        set_zombie_clock(&mut level, case, 0, break_test);
        accumulate_inhabited(&mut level, 0, self.break_test.as_deref());
        let mut ours = snapshot(&level, &ids);
        // 改坏确认：把第二名乘客的 z 挪一格，静止骑乘场景必须报不一致。
        // Breakage check: shift the second rider's z; the static riding scene
        // must report a mismatch.
        if self.break_test.as_deref() == Some("camel_husk_ride")
            && case.ride_passenger2 >= 0
            && let Some(Some(row)) = ours.get_mut(case.ride_passenger2 as usize)
        {
            row.z = (f64::from_bits(row.z as u64) + 1.0).to_bits() as i64;
        }
        self.compare(&case.name, 0, &ours, first);
        self.compare_zombie_player(case, &mut level, 0);
        self.compare_player_armor(case, &level, 0);
        self.compare_tnt(case, &level, 0, tnt_id);
        // 场景开始时的牛也算「刚生成」，但它们在 tick 0 已经建过同步状态，
        // 不该出现在后面逐刻的新实体比对里。
        let _ = level.entities.take_spawn_snapshots();
        // 已经发过 `remove_entities` 的牛，按 `ids` 下标。
        let mut removed_ids = std::collections::HashSet::new();
        // 出站包逐刻比字节：官方一侧每头牛一个 `ServerEntity`，这里用游戏层
        // 同一份 `TrackedEntity` 逻辑，绝不在对拍里另写一份发包。
        if let Some(packets) = &case.packets {
            let flags = case.sync_flags.as_ref().expect("有包就有标志位");
            let tick0 = flags.first().expect("第 0 刻的标志位");
            let mut ours_packets = Vec::new();
            for (cow, &id) in ids.iter().enumerate() {
                let Some(public) = level.entities.public_at(id) else {
                    continue;
                };
                let mut snapshot = Snapshot::of(public);
                apply_flags(
                    &mut snapshot,
                    tick0.get(cow).map(String::as_str).unwrap_or("00000"),
                );
                let tracked = tracking.tracked_for_oracle(&snapshot);
                ours_packets.extend(tracked.pairing_packets(&snapshot));
            }
            compare_packet_list(
                &mut self.mismatches,
                &self.show,
                &case.name,
                0,
                &ours_packets,
                &packets[0],
            );
        }
        if case.game_events.is_some() {
            level.game_event_listeners.observed = Some(Vec::new());
        }
        // 场景里新掉出来的物品：官方只 tick 场景里的生物，掉落物原地不动，
        // 它们落地的 `HIT_GROUND` 在官方一侧不存在，比游戏事件时不算。
        // Items dropped during the scene: vanilla ticks only the scene mobs, so drops never
        // move there and their landing `HIT_GROUND` has no counterpart in the comparison.
        let mut born_items = std::collections::HashSet::new();
        for (index, expected) in case.steps.iter().enumerate().skip(1) {
            ticks.set_time(case.start_time + index as i64);
            if case.name == "panda_watch_thunder" {
                level.facts.raining = (20..160).contains(&index);
                level.facts.thundering =
                    level.facts.raining && self.break_test.as_deref() != Some("panda_dry");
            }
            set_zombie_clock(&mut level, case, index as i64, self.break_test.as_deref());
            accumulate_inhabited(&mut level, index as i64, self.break_test.as_deref());
            script_sleep(&mut level, case, index as i32, self.break_test.as_deref());
            for &[tick, x, y, z, state] in &case.place_at {
                if tick as usize == index {
                    level
                        .blocks
                        .insert(BlockPos::new(x, y, z), BlockState(state as u32));
                }
            }
            if case.sleep_tick >= 0
                && case.sleep_tick as usize == index
                && let Some([x, y, z]) = case.bed
            {
                let result = try_sleep(&mut level, &mut ticks, case, BlockPos::new(x, y, z));
                if result != case.sleep_result {
                    self.mismatches.push(format!(
                        "{} tick {index} sleep: official {:?} bamboo {result:?}",
                        case.name, case.sleep_result
                    ));
                }
            }
            if matches!(self.break_test.as_deref(), Some("zombie_sight")) {
                // 改坏确认：视线记忆永不过期，僵尸隔着墙也不放弃目标。
                let mut world = World::new(&mut level, &mut ticks);
                for &id in &ids {
                    world.with_entity_mut(id, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            for wrapped in &mut mob.target_goals.goals {
                                if let mc_bamboo_blocks::entity::mob::goals::Goal::NearestAttackableTarget {
                                    unseen_ticks,
                                    ..
                                } = &mut wrapped.goal
                                {
                                    *unseen_ticks = 0;
                                }
                            }
                        }
                    });
                }
            }
            if case.name.starts_with("tempt_last_")
                && self.break_test.as_deref() != Some("tempt_hold")
            {
                for &[tick, _, player, _, _] in &case.interact_actions {
                    if tick == index as i32 {
                        level.players[player as usize].main_hand = mc_bamboo_data::items::AIR;
                    }
                }
            }
            if index == 3 && case.name.starts_with("wolf_forgive_") {
                for (i, &uid) in ids.iter().enumerate() {
                    let uuid = level.players[usize::from(i == 2)].uuid;
                    level.entities.with_mut(uid, |entity| {
                        entity.with_mob(|_, mob| {
                            mob.wolf.anger_end_time = 800;
                            mob.wolf.angry_at = uuid;
                        });
                    });
                }
                let game = level.game.as_mut().unwrap();
                game.kill_with_entities(
                    case.players[0].id,
                    &mut level.entities,
                    case.name.ends_with("_on"),
                );
                level.players = game.views();
                // 和官方那边的断言同一条：只有盒内、记着死者、规则开着的第一只狼消气。
                // The same check as the reference side: only the first wolf, inside the
                // box, remembering the deceased, with the rule on, forgets.
                for (i, &uid) in ids.iter().enumerate() {
                    let remembers = level
                        .entities
                        .row_of(uid)
                        .and_then(|row| level.entities.row_at(row))
                        .and_then(|row| match &row.state.kind {
                            mc_bamboo_blocks::entity::KindState::Mob(mob) => {
                                Some(mob.wolf.angry_at.is_some())
                            }
                            _ => None,
                        });
                    let forgiven = i == 0 && case.name.ends_with("_on");
                    if remembers != Some(!forgiven) {
                        self.mismatches.push(format!(
                            "{} wolf {i} still remembers after the death: {remembers:?}",
                            case.name
                        ));
                    }
                }
            }
            if let Some(game) = level.game.as_mut() {
                game.tick_cooldowns();
                if let Some(player) = case.players.first() {
                    shield::tick_player(case.shield_setup, game, player.id, index);
                }
            }
            brain::set_sprint(&mut level.players, case.sprint, index as i32);
            let mut ours_interactions = Vec::new();
            let mut seeded_early = Vec::new();
            let tick_effects;
            {
                let mut world = World::new(&mut level, &mut ticks);
                if index == 2 && case.name.contains("_read_anger_") {
                    use mc_bamboo_blocks::entity::mob::nbt;
                    let mut entity = world.take_entity_for_oracle(ids[0]).unwrap();
                    let mut tag = nbt::write_mob(&entity.clone().split()).unwrap();
                    let found = case.name.ends_with("_found");
                    let uuid = if found {
                        world.player_views()[0].uuid.unwrap()
                    } else {
                        77u128.to_be_bytes()
                    };
                    if let mc_bamboo_nbt::Tag::Compound(entries) = &mut tag {
                        entries.retain(|(key, _)| key != "anger_end_time" && key != "angry_at");
                        entries.push(("AngerTime".into(), mc_bamboo_nbt::Tag::Int(145)));
                        let words = uuid
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .copied()
                            .map(i32::from_be_bytes)
                            .collect();
                        entries.push(("angry_at".into(), mc_bamboo_nbt::Tag::IntArray(words)));
                    }
                    nbt::load_into(&mut entity, &tag).unwrap();
                    world.restore_loaded_anger(&mut entity);
                    let target = entity.kind.mob().unwrap().target;
                    if target != found.then_some(case.players[0].id) {
                        self.mismatches
                            .push(format!("{} at load target {:?}", case.name, target));
                    }
                    world.put_entity_for_oracle(entity);
                }
                if case.pet_chat.is_some() && matches!(index, 2 | 5) {
                    let fall = index == 5 && case.name.ends_with("_fall");
                    let source = if fall {
                        world.with_entity_mut(ids[0], &mut |pet| pet.fall_distance = 12.0);
                        DamageSource::environment(mc_bamboo_blocks::entity::mob::DamageKind::Fall)
                    } else {
                        DamageSource::player(case.players[1].id, Vec3::new(7.5, 64.0, 0.5), false)
                    };
                    world.hurt_mob(ids[0], source, if index == 2 { 2.0 } else { 1000.0 });
                }
                for &[tick, cow, kind, effect, duration, amplifier] in &case.cow_effect_actions {
                    if tick != index as i32 || cow as usize >= ids.len() {
                        continue;
                    }
                    let uid = ids[cow as usize];
                    // 改坏确认：故意改掉效果的时长 / 等级 / 种类，逐刻位置和速度会不同。
                    let (effect, duration, amplifier) = match self.break_test.as_deref() {
                        Some("cow_effect_duration") => {
                            (effect, duration.saturating_add(20), amplifier)
                        }
                        Some("cow_effect_amplifier") => {
                            (effect, duration, amplifier.saturating_add(1))
                        }
                        Some("cow_effect_kind") => (0, duration, amplifier),
                        _ => (effect, duration, amplifier),
                    };
                    if kind == 0 {
                        world.add_mob_effect(
                            uid,
                            mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                                effect, duration, amplifier,
                            ),
                        );
                    } else {
                        world.clear_mob_effects(uid, None);
                    }
                }
                for &[tick, cow, player_index, item, creative] in &case.interact_actions {
                    if tick != index as i32 {
                        continue;
                    }
                    let player = &case.players[player_index as usize];
                    let mut uuid = [0u8; 16];
                    uuid[..8].copy_from_slice(&1_u64.to_be_bytes());
                    uuid[8..].copy_from_slice(&(2_u64 + player_index as u64).to_be_bytes());
                    let held = if item == 0 {
                        mc_bamboo_protocol::item::ItemStack::empty()
                    } else {
                        mc_bamboo_protocol::item::ItemStack::new(item, 1)
                    };
                    let request = mc_bamboo_blocks::entity::mob::interact::MobInteractRequest {
                        player_uid: player.id,
                        player_uuid: uuid,
                        hand: mc_bamboo_core::Hand::Main,
                        held: held.clone(),
                        other_item: mc_bamboo_data::items::AIR,
                        creative: creative != 0,
                        position: Vec3::new(
                            f64::from_bits(player.x as u64),
                            f64::from_bits(player.y as u64),
                            f64::from_bits(player.z as u64),
                        ),
                        player_height: 1.8,
                        sneaking: false,
                        difficulty: 2,
                        hit_pos: None,
                        spectator: false,
                    };
                    let outcome = world.interact_mob(ids[cow as usize], &request);
                    let result = if outcome.result.consumes_action() {
                        "Success"
                    } else {
                        "Pass"
                    };
                    // 官方 `usePlayerItem` / `ItemUtils.createFilledResult` 之后手里剩什么。
                    let after = if let Some(replacement) = &outcome.replacement {
                        if creative != 0 {
                            held.clone()
                        } else {
                            replacement.clone()
                        }
                    } else if outcome.shrink_held {
                        mc_bamboo_protocol::item::ItemStack::empty()
                    } else {
                        held.clone()
                    };
                    if case.name.starts_with("tempt_last_") && !after.is_empty() {
                        self.mismatch(format!(
                            "{} tick {index}: final food was not consumed",
                            case.name
                        ));
                    }
                    ours_interactions.push(Interaction {
                        result: result.to_owned(),
                        item: if after.is_empty() { 0 } else { after.item },
                        count: after.count,
                    });
                }
                // 猪灵场景：这一刻玩家开箱子 / 挖金块（`PiglinAi.angerNearbyPiglins`）。
                // Piglin scenes: the player opens a chest or mines gold on this tick.
                if let Some([tick, player, sight]) = case.piglin_anger
                    && tick as usize == index
                {
                    piglin::anger(&mut world, case.players[player as usize].id, sight != 0);
                }
                if case.name.starts_with("slime_") || case.name.starts_with("magma_cube_") {
                    touch_slimes(&mut world, &ids, &case.players);
                }
                for &[tick, cow, amount, attacker] in &case.hurts {
                    if tick as usize != index {
                        continue;
                    }
                    // 负数攻击者编号是场景注入的环境 / 投掷物伤害：-1 箭，-2 溺水。
                    // A negative attacker index injects environment or projectile damage:
                    // -1 an arrow, -2 drowning.
                    let source = if attacker < 0 {
                        let kind = if attacker == -1 {
                            mc_bamboo_blocks::entity::mob::DamageKind::Arrow
                        } else {
                            mc_bamboo_blocks::entity::mob::DamageKind::Drown
                        };
                        DamageSource::environment(kind)
                    } else {
                        let player = &case.players[attacker as usize];
                        let position = Vec3::new(
                            f64::from_bits(player.x as u64),
                            f64::from_bits(player.y as u64),
                            f64::from_bits(player.z as u64),
                        );
                        match case.death_kind {
                            1 => DamageSource::environment(
                                mc_bamboo_blocks::entity::mob::DamageKind::Fall,
                            ),
                            2 => DamageSource::environment(
                                mc_bamboo_blocks::entity::mob::DamageKind::OnFire,
                            ),
                            _ => DamageSource::player(player.id, position, false),
                        }
                    };
                    if case.reinforcement.is_some() {
                        world.with_entity_mut(ids[0], &mut |e| {
                            e.with_mob(|_, m| {
                                m.attributes.set_base(
                                    mc_bamboo_data::registries::attribute::SPAWN_REINFORCEMENTS,
                                    if case.name.ends_with("_zero") { 0. } else { 1. },
                                )
                            });
                        });
                    }
                    world.hurt_mob(ids[cow as usize], source, f32::from_bits(amount as u32));
                    if let Some(expected) = case.reinforcement {
                        let caller = world.entity(ids[0]).unwrap();
                        let called = world.live_entities().into_iter().find(|e| {
                            e.id != ids[0] && e.kind.mob().is_some_and(|m| m.mob_type.is_zombie())
                        });
                        let charge = |e: &Entity, name: &str| {
                            let mut m = e.kind.mob().unwrap().clone();
                            m.attributes
                                .instance(
                                    mc_bamboo_data::registries::attribute::SPAWN_REINFORCEMENTS,
                                )
                                .and_then(|a| a.modifier(name))
                                .map_or(0, |m| m.amount.to_bits() as i64)
                        };
                        let pos = called.as_ref().map_or(Vec3::default(), |e| e.position);
                        let actual = [
                            i64::from(called.is_some()),
                            pos.x as i64,
                            pos.y as i64,
                            pos.z as i64,
                            i64::from(
                                called
                                    .as_ref()
                                    .and_then(|e| e.kind.mob()?.target)
                                    .unwrap_or(-1),
                            ),
                            charge(&caller, "minecraft:reinforcement_caller_charge"),
                            called
                                .as_ref()
                                .map_or(0, |e| charge(e, "minecraft:reinforcement_callee_charge")),
                            world.random().seed(),
                        ];
                        if actual != expected {
                            self.mismatches.push(format!("{} tick {index} reinforcement official {expected:?}, bamboo {actual:?}",case.name));
                        }
                    }
                }
                for summon in &case.summons {
                    if summon.tick != index {
                        continue;
                    }
                    let position = Vec3::new(
                        f64::from_bits(summon.x as u64),
                        f64::from_bits(summon.y as u64),
                        f64::from_bits(summon.z as u64),
                    );
                    let nbt = summon
                        .nbt
                        .as_deref()
                        .map(|text| mc_bamboo_nbt::parse_snbt(text).expect("scene SNBT parses"));
                    if let Ok(id) = spawn::summon_cow(&mut world, position, nbt.as_ref()) {
                        ids.push(id);
                    }
                }
                // 官方 `ChunkMap.addEntity` 在实体刚进世界时建 `ServerEntity`：
                // 配对包的速度取生成那一刻的速度，不是这一刻 tick 之后的速度。
                // Vanilla's `ChunkMap.addEntity` creates `ServerEntity` as the
                // entity joins the world, before this tick's entity logic.
                for &[tick, x, y, z, more] in &case.eggs {
                    if tick as usize != index {
                        continue;
                    }
                    let id = spawn::spawn_cow_from_egg(
                        &mut world,
                        BlockPos::new(x, y, z),
                        more != 0,
                        None,
                    );
                    ids.push(id);
                }
                // 交互里换出来的生物（哞菇剪成的牛）这一刻就会 tick：先写进官方给的场景起点。
                // A mob created by an interaction (the cow a mooshroom turns into) ticks this
                // very tick, so give it the official starting point first.
                if let Some(step) = case.spawns.as_ref().and_then(|spawns| spawns.get(index)) {
                    for setup in step.iter().filter(|spawn| spawn.kind == "cow") {
                        if apply_born_setup(&mut world, setup.id, setup) {
                            seeded_early.push(setup.id);
                        }
                    }
                }
                if case.ride_dismount_tick == index as i32
                    && case.ride_dismount_rider >= 0
                    && case.ride_vehicle >= 0
                    && let Some(&rider) = ids.get(case.ride_dismount_rider as usize)
                    && let Some(&vehicle) = ids.get(case.ride_vehicle as usize)
                {
                    // 官方 `LivingEntity.stopRiding()`：当场断两边关系，载具还活着时
                    // 按 `getDismountLocationForPassenger` 重新落位。
                    let vehicle_public = world.entity(vehicle).expect("vehicle").split().public;
                    world.with_entity_mut(vehicle, &mut |entity| {
                        entity.passengers.remove_uid(rider);
                    });
                    world.with_entity_mut(rider, &mut |entity| {
                        mc_bamboo_blocks::entity::riding::stop_riding(
                            entity,
                            &vehicle_public,
                            None,
                        );
                    });
                }
                if index == 15
                    && matches!(
                        case.name.as_str(),
                        "camel_husk_sound_dash" | "camel_sound_dash"
                    )
                {
                    world.with_entity_mut(ids[0], &mut |entity| {
                        entity.with_mob(|me, mob| {
                            mc_bamboo_blocks::entity::mob::start_riding_jump(
                                me,
                                mob,
                                90,
                                1000 + index as i64,
                            );
                        });
                    });
                }
                if index == 2 && case.name.starts_with("drowned_reload_") {
                    use mc_bamboo_blocks::archive::{read_entity, write_entity};
                    use mc_bamboo_data::items;
                    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
                    // 场景里每只溺尸都装上、存一遍再读回（死亡掉装场景有十二只）。
                    // Equip, save and reload every drowned in the scene (twelve in the
                    // death-drop scenes).
                    for (number, &uid) in ids.iter().enumerate() {
                        let mut live = world.entity(uid).unwrap();
                        let mob = live.kind.mob_mut().unwrap();
                        let main = if case.name.ends_with("_rod") {
                            items::FISHING_ROD
                        } else {
                            items::TRIDENT
                        };
                        mob.equipment
                            .set(EquipmentSlot::MainHand, ItemStack::new(main, 1));
                        mob.equipment.set(
                            EquipmentSlot::OffHand,
                            ItemStack::new(items::NAUTILUS_SHELL, 1),
                        );
                        mob.equipment.set_drop_chance(EquipmentSlot::OffHand, 2.0);
                        // 死亡场景单号溺尸的主手掉落率 0.5，和官方一侧一致。
                        // Odd-numbered drowned in the death scenes drop the main hand at 0.5,
                        // like the official side.
                        if case.name.starts_with("drowned_reload_death_") && number % 2 == 1 {
                            mob.equipment.set_drop_chance(EquipmentSlot::MainHand, 0.5);
                        }
                        mob.persistence_required = true;
                        let saved = write_entity(&live.split()).unwrap();
                        let mut rebuilt = read_entity(&saved, uid).unwrap().unwrap().into_entity();
                        let loaded = rebuilt.kind.mob_mut().unwrap();
                        if self.break_test.as_deref() == Some("drowned_shell") {
                            loaded
                                .equipment
                                .set_drop_chance(EquipmentSlot::OffHand, 0.085);
                        }
                        // 同一只生物只替换存档里的装备和持久化标志，保留本刻的随机源和计数。
                        // Load the inventory and persistence on the same live mob, keeping its tick and random state.
                        world.with_entity_mut(uid, &mut |entity| {
                            let mob = entity.kind.mob_mut().unwrap();
                            mob.equipment = loaded.equipment.clone();
                            mob.persistence_required = loaded.persistence_required;
                        });
                    }
                }
                if index == 2 && case.name.starts_with("slime_resize_") {
                    use mc_bamboo_blocks::archive::{read_entity, write_entity};
                    use mc_bamboo_nbt::Tag;
                    let uid = ids[0];
                    let mut live = world.entity(uid).unwrap();
                    live.random = mc_bamboo_blocks::entity::JavaRandom::new(i64::from(
                        case.name.ends_with("_miss"),
                    ));
                    let mut tag = write_entity(&live.clone().split()).unwrap();
                    if let Tag::Compound(fields) = &mut tag {
                        fields.retain(|(key, _)| key != "Size");
                        fields.push((
                            "Size".into(),
                            Tag::Int(if case.name.ends_with("_same") { 1 } else { 3 }),
                        ));
                    }
                    let mut rebuilt = read_entity(&tag, uid).unwrap().unwrap().into_entity();
                    let splash = mc_bamboo_blocks::entity::mob::slime::restore_live_resize(
                        &live,
                        &mut rebuilt,
                    );
                    let at = rebuilt.position;
                    world.with_entity_mut(uid, &mut |e| *e = rebuilt.clone());
                    if splash && self.break_test.as_deref() != Some("slime_splash") {
                        world.game_event_with_entity(
                            mc_bamboo_blocks::game_event::GameEvent::Splash,
                            at,
                            Some(uid),
                            None,
                        );
                    }
                }
                if self.break_test.as_deref() == Some("parrot_view")
                    && case.name == "parrot_hover"
                    && index == 297
                {
                    world.with_entity_mut(ids[0], &mut |entity| {
                        entity.with_mob(|me, mob| mob.y_head_rot = me.y_rot);
                    });
                }
                world.tick_entities();
                // 改坏确认：把骑手这一刻借来、写回载具的路径丢掉，马不再跟着骑手的
                // 导航走；逐刻的 path / 位置 / 速度都会和官方不一致。
                // Breakage check: drop the path the rider borrowed and wrote back to the
                // vehicle this tick, so the horse no longer follows the rider's
                // navigation; the per-tick path, position and velocity all diverge.
                if self.break_test.as_deref() == Some("ride_nav")
                    && case.ride_vehicle >= 0
                    && let Some(&vehicle) = ids.get(case.ride_vehicle as usize)
                {
                    world.with_entity_mut(vehicle, &mut |entity| {
                        if let Some(mob) = entity.kind.mob_mut() {
                            mob.navigation.path = None;
                        }
                    });
                }
                tick_effects = world.into_effects();
            }
            // 爆炸包走游戏层正式入口：把 `Effect::Explode` 发给区域里的玩家，
            // `compare_zombie_player` 再和官方逐字节比（含击退向量）。
            if let Some(game) = level.game.as_mut() {
                for effect in &tick_effects {
                    send_explode_effect(game, effect, self.break_test.as_deref());
                }
            }
            // 这一刻新生成的实体：快照是在 `addFreshEntity` 时记下的，官方
            // `ChunkMap.addEntity` 也在同一时刻建 `ServerEntity`。
            // Newly spawned entities: the snapshot is taken at `addFreshEntity`,
            // exactly when vanilla's `ChunkMap.addEntity` builds `ServerEntity`.
            let mut spawn_public = level.entities.take_spawn_snapshots();
            // 繁殖生成的幼崽也是牛：加进 `ids`，并把官方给的构造随机数、朝向和
            // UUID 作为场景起点写进实体，后面每刻比对它自己的行为。
            for public in &mut spawn_public {
                if !matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_)) {
                    continue;
                }
                if !ids.contains(&public.uid) {
                    ids.push(public.uid);
                }
                let setup = case
                    .spawns
                    .as_ref()
                    .and_then(|spawns| spawns.get(index))
                    .and_then(|step| step.iter().find(|spawn| spawn.id == public.uid))
                    .or_else(|| {
                        // 旧场景的幼崽只按 `cow` 种类找（单个幼崽）；没有 id 匹配时回退。
                        case.spawns
                            .as_ref()
                            .and_then(|spawns| spawns.get(index))
                            .and_then(|step| step.iter().find(|spawn| spawn.kind == "cow"))
                    });
                let Some(setup) = setup else {
                    continue;
                };
                let (hr, yr) = born_rotation(setup);
                let uid = public.uid;
                if !seeded_early.contains(&uid) {
                    let mut world = World::new(&mut level, &mut ticks);
                    apply_born_setup(&mut world, uid, setup);
                    if self.break_test.as_deref() == Some("nautilus_breed_owner")
                        && case.name == "nautilus_breed"
                    {
                        world.with_entity_mut(uid, &mut |entity| {
                            if let Some(baby) = entity.kind.mob_mut() {
                                baby.tame.owner = None;
                            }
                        });
                    }
                }
                // 配对快照在 `addFreshEntity` 时记下，这里同样换成场景起点的朝向。
                // The pairing snapshot predates the override; give it the same start rotation.
                public.yaw = yr;
                if let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &mut public.kind {
                    mob.y_head_rot = hr;
                    if let Some([main, hidden]) = setup.genes {
                        mob.panda.main_gene = main;
                        mob.panda.hidden_gene = hidden;
                    }
                }
            }
            if !case.name.starts_with("fox_prey_")
                || self.break_test.as_deref() == Some("fox_freeze")
            {
                freeze_born_items(&mut level, &mut ticks, &spawn_public);
            }
            // 新生成的掉落物和经验球在假世界里不 tick，忽略它们自己发的游戏事件。
            // New drops and orbs do not tick in the fixture, so omit events they emit themselves.
            born_items.extend(
                spawn_public
                    .iter()
                    .filter(|public| {
                        matches!(
                            public.kind,
                            mc_bamboo_blocks::entity::KindPublic::Item { .. }
                                | mc_bamboo_blocks::entity::KindPublic::ExperienceOrb { .. }
                        )
                    })
                    .map(|public| public.uid),
            );
            // 场景开始时就存在的牛在 tick 0 已经建过同步状态，这里只处理
            // 这一刻真正新生成的实体。
            // Cows present at scene start already got their tracking state at
            // tick 0; only genuinely new entities belong here.
            spawn_public.retain(|public| !tracking.has_tracked_for_oracle(public.uid));
            let mut spawn_pairings = Vec::new();
            for public in &spawn_public {
                let snapshot = Snapshot::of(public);
                let tracked = tracking.tracked_for_oracle(&snapshot);
                spawn_pairings.extend(tracked.pairing_packets(&snapshot));
            }
            if let Some(expected_interactions) = &case.interactions {
                compare_interactions(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    index,
                    &ours_interactions,
                    &expected_interactions[index],
                );
            }
            // 死亡场景：逐刻比新生成的掉落物和经验球（种类、数量、位置）。
            if let Some(expected_spawns) = &case.spawns {
                let mut ours_spawns = spawn_snapshot(&level, &spawn_public);
                // 耐久只在读档后死亡掉装的场景里比，和官方一侧的开关一致。
                // Damage is compared only in the reload-then-death scenes, like the
                // official side's switch.
                if !case.name.starts_with("drowned_reload_death_") {
                    for spawn in &mut ours_spawns {
                        spawn.damage = None;
                    }
                }
                // 改坏掉落物数量。 / Corrupt the item count.
                if (self.break_test.as_deref() == Some("sniffer_drop")
                    && case.name.starts_with("sniffer_"))
                    || (self.break_test.as_deref() == Some("enderman_drop")
                        && case.name.starts_with("enderman_carried_death"))
                    || (self.break_test.as_deref() == Some("slime_drop")
                        && case.name == "slime_loot")
                    || (self.break_test.as_deref() == Some("frog_drop")
                        && case.name.starts_with("frog_tongue_"))
                {
                    for spawn in &mut ours_spawns {
                        if spawn.kind == "item" {
                            spawn.count = spawn.count.wrapping_add(1);
                        }
                    }
                }
                compare_spawns(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    index,
                    &ours_spawns,
                    &expected_spawns[index],
                );
            }
            // 猪灵场景：官方假世界的 `addFreshEntity` 不把新实体放进实体表，猪灵的
            // `NearestItemSensor` 看不见扔出来的东西和玩家死亡掉落，僵尸化变成的僵尸猪灵
            // 也从不 tick；这边记完生成就丢掉。
            // Piglin scenes: vanilla's fake level keeps new entities out of its entity
            // list, so the piglin's `NearestItemSensor` never sees thrown items or player
            // death drops and the zombified piglins from zombification never tick; discard
            // them here once the spawn is recorded.
            if case.name.starts_with("piglin_") {
                piglin::discard_born(&mut level, &mut ticks, &spawn_public);
            }
            // 劫掠兽踩作物：官方假世界不 tick 作物掉落，这边掉在耕地上的物品会多抽
            // `FarmlandBlock.fallOn` 的世界随机数；记完生成就丢掉。
            // Ravager crop scenes: vanilla's fake level never ticks the crop drops, while ours
            // would draw the `FarmlandBlock.fallOn` level roll when they land on farmland;
            // discard them once the spawn is recorded.
            if case.name.starts_with("raid_mob_ravager_crops") {
                discard_born_items(&mut level, &mut ticks, &spawn_public);
            }
            if let Some(expected) = &case.cube_splits
                && let Some(expected) = expected.get(index)
            {
                let ours = take_cube_splits(&mut level, &mut ticks, &spawn_public);
                if &ours != expected && self.mismatches.len() < self.show {
                    self.mismatches.push(format!(
                        "{} tick {index} splits: official {expected:?} bamboo {ours:?}",
                        case.name
                    ));
                }
                spawn_public.clear();
            }
            self.steps += 1;
            let mut ours = snapshot(&level, &ids);
            // 官方一侧输出的是 `Mob.getTarget()`：打不了的目标（死了的玩家）读成 null。
            if let Some(game) = &level.game {
                for step in ours.iter_mut().flatten() {
                    if step.target >= 0 && game.state(step.target)[3] != 0 {
                        step.target = -1;
                    }
                }
            }
            self.compare(&case.name, index, &ours, expected);
            self.compare_blocks(case, &level, index);
            self.compare_zombie_player(case, &mut level, index);
            self.compare_player_armor(case, &level, index);
            self.compare_tnt(case, &level, index, tnt_id);
            if let Some(expected) = case.level_events.as_ref().and_then(|all| all.get(index)) {
                let ours: Vec<[i32; 6]> = tick_effects
                    .iter()
                    .filter_map(|effect| match *effect {
                        mc_bamboo_blocks::Effect::LevelEvent {
                            event, pos, data, ..
                        } => Some([0, event, pos.x, pos.y, pos.z, data]),
                        mc_bamboo_blocks::Effect::Destroyed { pos, state, .. } => {
                            Some([0, 2001, pos.x, pos.y, pos.z, state.0 as i32])
                        }
                        mc_bamboo_blocks::Effect::DestroyProgress {
                            breaker,
                            pos,
                            progress,
                        } => Some([1, breaker, pos.x, pos.y, pos.z, progress]),
                        _ => None,
                    })
                    .collect();
                if &ours != expected && self.mismatches.len() < self.show {
                    self.mismatches.push(format!(
                        "{} tick {index} level events: official {expected:?} bamboo {ours:?}",
                        case.name
                    ));
                }
            }
            if let Some(expected) = case.takes.as_ref().and_then(|all| all.get(index)) {
                let mut ours: Vec<[i32; 3]> = tick_effects
                    .iter()
                    .filter_map(|effect| match *effect {
                        mc_bamboo_blocks::Effect::TakeItemEntity {
                            item,
                            taker,
                            amount,
                        } => Some([item, taker, amount]),
                        _ => None,
                    })
                    .collect();
                let break_take = self.break_test.as_deref() == Some("take_packets")
                    && !ours.is_empty()
                    && &ours == expected;
                if break_take {
                    ours.clear();
                }
                if &ours != expected && (break_take || self.mismatches.len() < self.show) {
                    let label = if break_take { "take_packets: " } else { "" };
                    self.mismatches.push(format!(
                        "{label}{} tick {index} take_item_entity: official {expected:?} bamboo {ours:?}",
                        case.name
                    ));
                }
            }
            if let Some(expected) = &case.mob_event_packets
                && let Some(expected) = expected.get(index)
            {
                // 比 `entity_event`（34）、`set_equipment`（104）和 `swing_animation`（123）；音效不取种子。
                let events = level.entities.take_mob_events();
                if let Some(packets) = &case.pet_chat {
                    let game = level.game.as_mut().unwrap();
                    game.send_mob_events(&mut level.entities, &events);
                    for (i, expected) in packets[index].iter().enumerate() {
                        let ours: Vec<_> = game
                            .take_packets(case.players[i].id)
                            .into_iter()
                            .filter(|packet| packet.first() == Some(&124))
                            .collect();
                        compare_packet_list(
                            &mut self.mismatches,
                            &self.show,
                            &case.name,
                            index,
                            &ours,
                            expected,
                        );
                    }
                }
                if let Some(expected) = case.hurt_sounds.as_ref().and_then(|all| all.get(index)) {
                    let camel = case.name.starts_with("camel_husk_sound_")
                        || case.name.starts_with("camel_sound_");
                    let mut ours = hurt_sounds(&events, &tick_effects, case.all_sounds);
                    if camel && self.break_test.as_deref() == Some("camel_voice") {
                        ours.clear();
                    }
                    let mut expected = expected.clone();
                    // 官方按发生先后，Bamboo 的生物事件按生物分组：排序后按多重集比。
                    // Vanilla logs in call order while Bamboo groups mob events per mob, so
                    // compare as sorted multisets.
                    ours.sort_unstable();
                    expected.sort_unstable();
                    if ours != expected && self.mismatches.len() < self.show {
                        self.mismatches.push(format!(
                            "{} tick {index} hurt sounds: official {expected:?} bamboo {ours:?}",
                            case.name
                        ));
                    }
                }
                if let Some(expected) = case.sent_particles.as_ref().and_then(|all| all.get(index))
                {
                    let mut ours = sent_particles(&events, &tick_effects);
                    let mut expected = expected.clone();
                    if self.break_test.as_deref() == Some("sent_particles") {
                        ours.clear();
                    }
                    ours.sort_unstable();
                    expected.sort_unstable();
                    if ours != expected && self.mismatches.len() < self.show {
                        self.mismatches.push(format!(
                            "{} tick {index} particles: official {expected:?} bamboo {ours:?}",
                            case.name
                        ));
                    }
                }
                let ours: Vec<Vec<u8>> = event_packets(&events, || 0)
                    .into_iter()
                    .filter(|body| matches!(body.first(), Some(34 | 104 | 123)))
                    .collect();
                compare_packet_list(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    index,
                    &ours,
                    expected,
                );
            }
            // 官方 `ChunkMap.removeEntity` 在被丢弃的那一刻发移除包。
            let mut gone = Vec::new();
            for &id in &ids {
                if level.entities.public_at(id).is_none() && removed_ids.insert(id) {
                    gone.push(id);
                }
            }
            if let Some(packets) = &case.packets {
                let flags = case.sync_flags.as_ref().expect("有包就有标志位");
                let tick = &flags[index];
                // 官方的顺序：中途生成的配对包 → 实体 tick 里的事件（音效等）→
                // 每头牛按 uid 顺序的同步包。
                // Official order: mid-tick pairings, events from entity ticks,
                // then each cow's sync packets in id order.
                let mut ours_packets = spawn_pairings;
                let mut sync_packets = Vec::new();
                for (cow, &id) in ids.iter().enumerate() {
                    let Some(public) = level.entities.public_at(id) else {
                        continue;
                    };
                    let mut snapshot = Snapshot::of(public);
                    let bits = tick.get(cow).map(String::as_str).unwrap_or("00000");
                    let (needs_sync, _sync_position, sync_velocity) =
                        apply_flags(&mut snapshot, bits);
                    let tracked = tracking.tracked_for_oracle(&snapshot);
                    sync_packets.extend(tracked.step(&snapshot, needs_sync, sync_velocity));
                }
                let events = level.entities.take_mob_events();
                ours_packets.extend(event_packets(&events, || sound_source.next_long()));
                if !gone.is_empty() {
                    ours_packets.push(mc_bamboo_protocol::frame::packet_body(
                        &mc_bamboo_protocol::packet::play::RemoveEntities { entity_ids: &gone },
                    ));
                }
                ours_packets.extend(sync_packets);
                compare_packet_list(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    index,
                    &ours_packets,
                    &packets[index],
                );
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
        if let Some(expected) = &case.game_events {
            let ours: Vec<String> = level
                .game_event_listeners
                .observed
                .take()
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, _, context)| {
                    !context
                        .source_entity
                        .is_some_and(|uid| born_items.contains(&uid))
                })
                // 和 Java 一侧的 `skipPlayerHurtEvents` 一样，不比玩家自己的受伤 / 死亡事件：
                // 场景里的玩家只按效果扣血，不走玩家受伤链路。
                // Like `skipPlayerHurtEvents` on the Java side, skip the players' own hurt and
                // death events: scene players only take health from effects.
                .filter(|(event, _, context)| {
                    !(matches!(
                        event,
                        mc_bamboo_blocks::game_event::GameEvent::EntityDamage
                            | mc_bamboo_blocks::game_event::GameEvent::EntityDie
                    ) && context
                        .source_entity
                        .is_some_and(|uid| case.players.iter().any(|player| player.id == uid)))
                })
                .map(|(event, at, context)| game_event_line(event, at, &context))
                .collect();
            if &ours != expected {
                self.mismatch(format!(
                    "{} game events: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
        }
    }

    /// 吃草场景：这一刻场景里每一格的方块状态和官方逐格相同。
    ///
    /// Grazing scenes: every scene cell holds the official block state this tick.
    fn compare_blocks(&mut self, case: &Case, level: &MobLevel, index: usize) {
        if let Some([tick, x, y, z]) = case.laid_spawn {
            let pos = BlockPos::new(x, y, z);
            let expected = index >= tick as usize;
            let mut spawn = level
                .blocks
                .iter()
                .filter(|(_, state)| state.0 == mc_bamboo_data::blocks::FROGSPAWN)
                .map(|(pos, _)| *pos);
            if spawn.next() != expected.then_some(pos) || spawn.next().is_some() {
                self.mismatch(format!(
                    "{} tick {index}: expected frogspawn at {pos:?} from tick {tick}",
                    case.name
                ));
            }
        }
        let Some(expected) = case.block_steps.as_ref().and_then(|all| all.get(index)) else {
            return;
        };
        for (&[x, y, z, _], &official) in case.blocks.iter().zip(expected) {
            let ours = level.block_state(BlockPos::new(x, y, z)).0;
            if ours != official {
                self.mismatch(format!(
                    "{} tick {index} block {x},{y},{z}: official {official} bamboo {ours}",
                    case.name
                ));
            }
        }
    }

    /// TNT 场景：逐刻比 TNT 的位置（f64 位）和引信；爆炸那刻实体离表，官方记 null。
    fn compare_tnt(&mut self, case: &Case, level: &MobLevel, index: usize, tnt_id: Option<i32>) {
        let Some(expected) = case.tnt_steps.as_ref().and_then(|all| all.get(index)) else {
            return;
        };
        let ours: Option<[i64; 4]> =
            tnt_id
                .and_then(|id| level.entities.get(id))
                .and_then(|entity| match &entity.kind {
                    EntityKind::Tnt(data) => Some([
                        entity.position.x.to_bits() as i64,
                        entity.position.y.to_bits() as i64,
                        entity.position.z.to_bits() as i64,
                        i64::from(data.fuse),
                    ]),
                    _ => None,
                });
        if &ours != expected && self.mismatches.len() < self.show {
            self.mismatches.push(format!(
                "{} tick {index} tnt: official {expected:?} bamboo {ours:?}",
                case.name
            ));
        }
    }

    /// 真实玩家的僵尸场景：比 0 号玩家的状态和它自己收到的那几种包。
    fn compare_zombie_player(&mut self, case: &Case, level: &mut MobLevel, index: usize) {
        const SELF_PACKETS: [u8; 7] = [36, 43, 67, 68, 69, 106, 135];
        // 盾牌 / 图腾场景另外比冷却包和玩家自己的实体事件。
        // Shield / totem scenes also compare cooldown packets and the player's own events.
        const SHIELD_PACKETS: [u8; 2] = [22, 34];
        let shield_scene = case.shield_setup.is_some();
        self.compare_shield(case, level, index);
        let (Some(game), Some(player)) = (level.game.as_mut(), case.players.first()) else {
            return;
        };
        // 第 0 刻是场景起点，官方还没跑玩家阶段的 `doTick`。
        if index > 0 {
            game.sync_health();
        }
        let ours: Vec<Vec<u8>> = game
            .take_packets(player.id)
            .into_iter()
            .filter(|body| {
                body.first().is_some_and(|id| {
                    SELF_PACKETS.contains(id) || (shield_scene && SHIELD_PACKETS.contains(id))
                })
            })
            .collect();
        if let Some(states) = &case.zombie_player_states
            && let Some(expected) = states.get(index)
        {
            let state = game.state(player.id);
            if &state != expected && self.mismatches.len() < self.show {
                self.mismatches.push(format!(
                    "{} tick {index} player: official {expected:?} bamboo {state:?}",
                    case.name
                ));
            }
        }
        if let Some(packets) = &case.zombie_player_packets
            && let Some(expected) = packets.get(index)
        {
            compare_packet_list(
                &mut self.mismatches,
                &self.show,
                &case.name,
                index,
                &ours,
                expected,
            );
        }
    }

    /// 盾牌 / 图腾场景：比 0 号玩家和每只生物的盾牌状态（见 `ShieldScenes.state`）。
    ///
    /// Shield / totem scenes: compare player 0's and every mob's shield state.
    fn compare_shield(&mut self, case: &Case, level: &MobLevel, index: usize) {
        let (Some(states), Some(player)) = (&case.shield_states, case.players.first()) else {
            return;
        };
        let Some(expected) = states.get(index) else {
            return;
        };
        let mut ours = vec![
            level
                .game
                .as_ref()
                .map_or_else(Vec::new, |game| game.shield_state(player.id)),
        ];
        for mob in 0..expected.len().saturating_sub(1) {
            let uid = case.first_id + mob as i32;
            ours.push(level.entities.get(uid).map_or_else(Vec::new, |entity| {
                entity.kind.mob().map_or_else(Vec::new, shield::mob_state)
            }));
        }
        if &ours != expected && self.mismatches.len() < self.show {
            self.mismatches.push(format!(
                "{} tick {index} shield: official {expected:?} bamboo {ours:?}",
                case.name
            ));
        }
    }

    fn compare(
        &mut self,
        name: &str,
        index: usize,
        ours: &[Option<CowStep>],
        official: &[CowStep],
    ) {
        // 改坏确认：把 Bamboo 逐刻的 state / brain 记忆故意改错，证明比较没放松。
        // Deliberate breakage: corrupt the per-tick state / brain memory to prove
        // the comparison is not relaxed.
        let tampered = match self.break_test.as_deref() {
            Some("sniffer_state") if name.starts_with("sniffer_") => {
                let mut steps = ours.to_vec();
                for step in steps.iter_mut().flatten() {
                    step.sniffer = step.sniffer.wrapping_add(1);
                }
                Some(steps)
            }
            Some("sniffer_brain") if name.starts_with("sniffer_") => {
                let mut steps = ours.to_vec();
                for step in steps.iter_mut().flatten() {
                    step.brain.push('!');
                }
                Some(steps)
            }
            Some("wolf_armor_damage") if name.starts_with("wolf_armor_") => {
                let mut steps = ours.to_vec();
                for step in steps.iter_mut().flatten() {
                    step.wolf_body_damage = step.wolf_body_damage.wrapping_add(1);
                }
                Some(steps)
            }
            Some("wolf_armor_item") if name.starts_with("wolf_armor_") => {
                let mut steps = ours.to_vec();
                for step in steps.iter_mut().flatten() {
                    step.wolf_body_item = 0;
                }
                Some(steps)
            }
            _ => None,
        };
        let ours: &[Option<CowStep>] = tampered.as_deref().unwrap_or(ours);
        for (cow, expected) in official.iter().enumerate() {
            let place = format!("{name} tick {index} cow {cow}");
            if std::env::var_os("MOB_ORACLE_BRAIN").is_some() && !expected.brain.is_empty() {
                eprintln!("{place} official brain: {}", expected.brain);
            }
            let Some(Some(ours)) = ours.get(cow) else {
                if !expected.rm {
                    self.mismatch(format!("{place}: missing in bamboo"));
                }
                continue;
            };
            if ours == expected {
                continue;
            }
            let mut diffs = Vec::new();
            macro_rules! bits64 {
                ($field:ident) => {
                    if ours.$field != expected.$field {
                        diffs.push(format!(
                            "{}: official {} bamboo {}",
                            stringify!($field),
                            f64::from_bits(expected.$field as u64),
                            f64::from_bits(ours.$field as u64)
                        ));
                    }
                };
            }
            macro_rules! bits32 {
                ($field:ident) => {
                    if ours.$field != expected.$field {
                        diffs.push(format!(
                            "{}: official {} bamboo {}",
                            stringify!($field),
                            f32::from_bits(expected.$field as u32),
                            f32::from_bits(ours.$field as u32)
                        ));
                    }
                };
            }
            macro_rules! plain {
                ($field:ident) => {
                    if ours.$field != expected.$field {
                        diffs.push(format!(
                            "{}: official {:?} bamboo {:?}",
                            stringify!($field),
                            expected.$field,
                            ours.$field
                        ));
                    }
                };
            }
            bits64!(x);
            bits64!(y);
            bits64!(z);
            bits64!(dx);
            bits64!(dy);
            bits64!(dz);
            bits32!(yr);
            bits32!(xr);
            bits32!(hr);
            bits32!(br);
            bits32!(hp);
            plain!(g);
            plain!(rm);
            plain!(w);
            if name.starts_with("drowned_") || name.starts_with("activity_hostile_drowned_") {
                plain!(swimming);
            }
            bits64!(fd);
            plain!(nat);
            plain!(ht);
            plain!(dt);
            plain!(fire);
            plain!(air);
            plain!(seed);
            plain!(age);
            plain!(love);
            plain!(lh);
            bits64!(fr);
            plain!(uuid);
            plain!(lr);
            plain!(path);
            plain!(var);
            plain!(snd);
            plain!(goals);
            plain!(equip);
            plain!(brain);
            if zombie_style(name) {
                plain!(rabbit_carrot_ticks);
                plain!(fox_flags);
                plain!(fox_mouth);
                plain!(goat);
                plain!(sniffer);
                plain!(wolf_tame);
                plain!(wolf_sit);
                plain!(wolf_owned);
                plain!(wolf_anger);
                plain!(wolf_beg);
                plain!(wolf_collar);
                plain!(wolf_max_hp);
                plain!(wolf_body_item);
                plain!(wolf_body_damage);
                plain!(wolf_body_count);
            }
            if name.starts_with("activity_") {
                plain!(species);
                plain!(inheritance);
                plain!(chest_slots);
            }
            if name.starts_with("activity_")
                || name.starts_with("zombie_")
                || name.starts_with("drowned_")
                || name.starts_with("skeleton_horse_")
            {
                if name.starts_with("zombie_inhabited_") {
                    plain!(ed);
                }
                plain!(target);
                plain!(baby);
                plain!(aggr);
                plain!(doors);
                plain!(ph);
                plain!(pht);
                plain!(pcd);
                plain!(bh);
                plain!(hd);
                plain!(hc);
                bits64!(armor);
                plain!(eq);
                plain!(tmp);
                plain!(caravan_head);
                plain!(rider_count);
                plain!(owner);
                plain!(turtle_egg);
                plain!(turtle_laying);
                plain!(turtle_lay_count);
                plain!(turtle_going_home);
                plain!(turtle_home_x);
                plain!(turtle_home_y);
                plain!(turtle_home_z);
            }
            if diffs.is_empty() {
                continue;
            }
            self.mismatch(format!("{place}: {}", diffs.join("; ")));
        }
    }

    /// 1c：用生产代码的落脚点搜索重放官方场景，逐位比坐标、半径和随机源末态。
    fn replay_spawn_landing(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplaySpawnLanding, spawn_landing_sample};

        let Some(expected) = &case.spawn_result else {
            return;
        };
        let scene = ReplaySpawnLanding {
            blocks: case.blocks.clone(),
            spawn: expected.spawn_at,
            radius: expected.radius,
            thread_seed: expected.seed,
            game_type: expected.game_type,
            personal: expected.personal,
            break_radius: matches!(self.break_test.as_deref(), Some("spawn_radius")),
            break_safety: matches!(self.break_test.as_deref(), Some("spawn_safety")),
            break_fallback: matches!(self.break_test.as_deref(), Some("spawn_fallback")),
        };
        let ours = spawn_landing_sample(&scene);
        self.steps += 1;
        let bit = |value: f64| value.to_bits() as i64;
        if bit(ours.x) != expected.x || bit(ours.y) != expected.y || bit(ours.z) != expected.z {
            self.mismatch(format!(
                "{} landing: official {:?}, bamboo {:?}",
                case.name,
                (
                    f64::from_bits(expected.x as u64),
                    f64::from_bits(expected.y as u64),
                    f64::from_bits(expected.z as u64),
                ),
                (ours.x, ours.y, ours.z)
            ));
        }
        if ours.offset != expected.offset {
            self.mismatch(format!(
                "{} candidate offset: official {}, bamboo {}",
                case.name, expected.offset, ours.offset
            ));
        }
        if ours.radius != expected.radius {
            self.mismatch(format!(
                "{} radius: official {}, bamboo {}",
                case.name, expected.radius, ours.radius
            ));
        }
        if ours.random_state != expected.random_state && expected.personal.is_none() {
            self.mismatch(format!(
                "{} random state: official {}, bamboo {}",
                case.name, expected.random_state, ours.random_state
            ));
        }
        if ours.missing != expected.missing {
            self.mismatch(format!(
                "{} personal missing: official {}, bamboo {}",
                case.name, expected.missing, ours.missing
            ));
        }
    }

    fn replay_dispenser_spawn_egg(&mut self, case: &egg::DispenserSpawnEggCase) {
        let break_test = self.break_test.clone();
        let before = self.mismatches.len();
        case.replay(self, break_test.as_deref());
        if let Some(break_test) = break_test.as_deref()
            && self.mismatches.len() > before
        {
            for message in &mut self.mismatches[before..] {
                *message = format!("{break_test}: {message}");
            }
        }
    }

    /// 记下这一行重放的场景名。
    ///
    /// Record the scene name of one replayed line.
    fn record_scene(&mut self, line: &str) {
        self.ran_lines += 1;
        let label = match serde_json::from_str::<LineLabel>(line) {
            Ok(LineLabel {
                name: Some(serde_json::Value::String(name)),
                ..
            }) => name,
            Ok(LineLabel { kind, .. }) => kind,
            Err(_) => "?".to_owned(),
        };
        if self.ran.last() != Some(&label) {
            self.ran.push(label);
        }
    }

    fn mismatch(&mut self, message: String) {
        if self.mismatches.len() < self.show.max(1) {
            self.mismatches.push(message);
        }
    }

    /// 玩家受伤场景：走正式的 `Region` / `Player` / `player_hurt` 重放，
    /// 逐刻比状态原始位和包字节。
    fn replay_player_hurt(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayPlayerAction, ReplayPlayerHurt, replay_player_hurt};

        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let seed = case
            .player_steps
            .as_ref()
            .and_then(|steps| steps.first())
            .and_then(|step| step.first())
            .and_then(|text| serde_json::from_str::<PlayerStepJson>(text).ok())
            .map(|step| step.seed)
            .unwrap_or(0);
        let mut equipment = [0_i32; 6];
        if let Some(items) = case.player_equipment.first() {
            equipment[..5].copy_from_slice(items);
        }
        let protection = case.player_protection.first().copied().unwrap_or([0; 4]);
        let protection_enchantment = {
            let name = case
                .player_enchantment
                .as_deref()
                .unwrap_or("minecraft:protection");
            mc_bamboo_data::registries::SYNCED_REGISTRIES
                .iter()
                .find(|registry| registry.name == "minecraft:enchantment")
                .and_then(|registry| registry.entries.iter().position(|entry| *entry == name))
                .map_or(-1, |id| id as i32)
        };
        let actions: Vec<ReplayPlayerAction> = case
            .player_actions
            .iter()
            .map(|action| ReplayPlayerAction {
                tick: action.tick,
                kind: action
                    .kind
                    .as_deref()
                    .and_then(|name| name.strip_prefix("minecraft:"))
                    .unwrap_or("generic")
                    .to_owned(),
                amount: action.amount,
                at: action.at,
                attack_cow: action.action == 1,
            })
            .collect();
        let mut scene = ReplayPlayerHurt {
            ticks: expected_steps.len() - 1,
            difficulty: case.difficulty,
            health: f32::from_bits(case.player_health as u32),
            absorption: f32::from_bits(case.player_absorption as u32),
            exhaustion: f32::from_bits(case.player_exhaustion as u32),
            seed,
            equipment,
            protection,
            protection_enchantment,
            attack_cow: actions.iter().any(|action| action.attack_cow)
                || case.kinetic_start >= 0
                || case.stab_tick >= 0,
            actions,
            no_cooldown: false,
            no_knockback: false,
            attack_charge: case.attack_charge,
            attack_sprint: case.attack_sprint,
            attack_fall: f64::from_bits(case.attack_fall as u64),
            attack_ground: case.attack_ground,
            attack_enchants: case.attack_enchants.clone(),
            stab_tick: case.stab_tick,
            attack_weapon_damage: case.attack_weapon_damage,
            kinetic_start: case.kinetic_start,
            kinetic_speed: f64::from_bits(case.kinetic_speed as u64),
            main_cow_position: case
                .cows
                .first()
                .map(|cow| {
                    (
                        f64::from_bits(cow.x as u64),
                        f64::from_bits(cow.y as u64),
                        f64::from_bits(cow.z as u64),
                    )
                })
                .unwrap_or((2.5, 64.0, 0.5)),
            extra_cow_positions: case
                .cows
                .iter()
                .skip(1)
                .map(|cow| {
                    (
                        f64::from_bits(cow.x as u64),
                        f64::from_bits(cow.y as u64),
                        f64::from_bits(cow.z as u64),
                    )
                })
                .collect(),
            cow_seeds: case.cows.iter().map(|cow| cow.seed).collect(),
            mob_kinds: case.cows.iter().map(|cow| cow.kind).collect(),
            mob_owners: case.cows.iter().map(|cow| cow.owner).collect(),
            cow_chests: case.cows.iter().map(|cow| cow.chest).collect(),
            cow_chest_thorns: case.cows.iter().map(|cow| cow.chest_thorns).collect(),
            player_teams: case.players.iter().map(|player| player.team).collect(),
            explode_watchers: case
                .explode_watchers
                .iter()
                .map(|&[x, y, z]| (x, y, z))
                .collect(),
        };
        // 故意改坏：难度缩放、护甲公式（用空装备）、保护附魔等级、
        // 无敌帧（每次伤害前清冷却）、击退（去掉来源位置）、攻击充能值
        // 少算一刻，以及去掉武器上的火焰附加（模拟漏掉攻击后附魔效果，
        // 横扫目标的 fire 即刻不一致）。每一项都让逐刻状态或包字节失败，
        // 证明比较没有放松。
        //
        // Deliberate breakage: difficulty, armor, protection, invulnerability,
        // knockback, an attack charge off by one tick, and dropping Fire Aspect
        // from the weapon (a stand-in for missing post-attack effects, so the
        // swept target's fire ticks diverge).
        match self.break_test.as_deref() {
            Some("difficulty") => scene.difficulty = 2,
            Some("armor") => scene.equipment = [0; 6],
            Some("protection") => scene.protection = [0; 4],
            // 专项保护改坏：把盔甲上的专项附魔当成普通保护。
            // Specialised protection break: treat the armour's enchantment as plain protection.
            Some("special_protection") => {
                scene.protection_enchantment = mc_bamboo_data::registries::SYNCED_REGISTRIES
                    .iter()
                    .find(|registry| registry.name == "minecraft:enchantment")
                    .and_then(|registry| {
                        registry
                            .entries
                            .iter()
                            .position(|entry| *entry == "minecraft:protection")
                    })
                    .map_or(-1, |id| id as i32);
            }
            Some("cooldown") => scene.no_cooldown = true,
            Some("knockback") => {
                for action in &mut scene.actions {
                    action.at = None;
                }
                scene.no_knockback = true;
            }
            Some("attack_charge") => scene.attack_charge = scene.attack_charge.saturating_sub(1),
            Some("sweep_effects") => scene
                .attack_enchants
                .retain(|(name, _)| name != "minecraft:fire_aspect"),
            // 重锤三处改坏：下砸阈值（摔落降到 1.0 不再下砸）、致密（从武器上
            // 剥掉）和范围击退（候选牛挪出 3.5 格）。
            Some("mace_smash") => scene.attack_fall = 1.0,
            Some("mace_density") => scene
                .attack_enchants
                .retain(|(name, _)| name != "minecraft:density"),
            Some("mace_aoe") => scene.extra_cow_positions.clear(),
            // 重锤宠物改坏：把驯服狼的主人剥掉，让它重新被范围击退（和官方分叉）。
            Some("mace_pet") => scene.mob_owners.fill(-1),
            // 长矛改坏：取消刺击，两头牛都不受伤（和官方分叉）。
            Some("spear_stab") => scene.stab_tick = -1,
            // 破甲改坏：从武器上剥掉破甲，穿甲的牛伤害和官方分叉。
            Some("mace_breach") => scene
                .attack_enchants
                .retain(|(name, _)| name != "minecraft:breach"),
            // 风爆改坏：从武器上剥掉 wind_burst，攻击者不再被弹起（和官方分叉）。
            Some("mace_wind_burst") => scene
                .attack_enchants
                .retain(|(name, _)| name != "minecraft:wind_burst"),
            // 长矛蓄力改坏：取消蓄力，牛不受伤（和官方分叉）。
            Some("spear_charge") => scene.kinetic_start = -1,
            // 风爆旁观改坏：旁观玩家挪开 0.25 格，被推开那位的击退向量和官方分叉。
            // Wind burst watcher break: shift the watchers by 0.25, so the pushed one's
            // knockback diverges from vanilla.
            Some("mace_wind_burst_watchers") => {
                for watcher in &mut scene.explode_watchers {
                    watcher.0 += 0.25;
                }
            }
            _ => {}
        }
        let output = replay_player_hurt(&scene);
        // 爆炸包旁观玩家：逐刻只比各自收到的爆炸包字节（含被推开那位的击退向量）。
        // Explode watchers: per tick, compare only the explode packet bytes each received
        // (including the pushed one's knockback).
        for (watcher, expected_ticks) in case.watcher_packets.iter().enumerate() {
            // 覆盖检查：官方一侧每名旁观玩家都真的收到过爆炸包，并报出谁带了击退。
            // Coverage: every watcher really got an explode packet on the official side.
            let knockbacks: Vec<bool> = expected_ticks
                .iter()
                .flatten()
                .filter_map(|text| base64_stub::decode(text).ok())
                .filter_map(|bytes| explode_has_knockback(&bytes))
                .collect();
            if knockbacks.is_empty() {
                self.mismatch(format!(
                    "{} watcher {watcher}: the official side sent no explode packet",
                    case.name
                ));
            } else {
                println!(
                    "{} watcher {watcher}: {} explode packets, knockback {:?}",
                    case.name,
                    knockbacks.len(),
                    knockbacks
                );
            }
            for (tick, expected) in expected_ticks.iter().enumerate() {
                let ours: Vec<Vec<u8>> = output
                    .watcher_packets
                    .get(tick)
                    .and_then(|watchers| watchers.get(watcher))
                    .map(|packets| {
                        packets
                            .iter()
                            .filter(|body| {
                                packet_id(body)
                                    == Some(mc_bamboo_data::packets::play::clientbound::EXPLODE)
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                compare_packet_list(
                    &mut self.mismatches,
                    &self.show,
                    &format!("{} watcher {watcher}", case.name),
                    tick,
                    &ours,
                    expected,
                );
            }
        }
        let (steps, packets, observer_packets, attacker_packets, cow_states) = (
            output.steps,
            output.packets,
            output.observer_packets,
            output.attacker_packets,
            output.cow_states,
        );
        // 攻击场景逐刻比牛的血量、击退速度、着火刻数、受伤时间和是否被移除。
        //
        // Attack scenes compare each cow's health, knockback velocity, fire
        // ticks, hurt time and removal per tick.
        if scene.attack_cow {
            for (tick, expected) in case.steps.iter().enumerate() {
                let Some(ours) = cow_states.get(tick) else {
                    self.mismatch(format!("{} tick {tick}: no Bamboo cow state", case.name));
                    continue;
                };
                if ours.len() != expected.len() {
                    self.mismatch(format!(
                        "{} tick {tick} cows: official {} Bamboo {}",
                        case.name,
                        expected.len(),
                        ours.len()
                    ));
                    continue;
                }
                for (index, (ours, official)) in ours.iter().zip(expected).enumerate() {
                    let fields: [(&str, i64, i64); 8] = [
                        ("hp", i64::from(ours.hp), i64::from(official.hp)),
                        ("dx", ours.dx, official.dx),
                        ("dy", ours.dy, official.dy),
                        ("dz", ours.dz, official.dz),
                        ("fire", i64::from(ours.fire), i64::from(official.fire)),
                        ("ht", i64::from(ours.hurt_time), i64::from(official.ht)),
                        ("seed", ours.seed, official.seed),
                        (
                            "chest damage",
                            i64::from(ours.chest_damage),
                            i64::from(official.cd),
                        ),
                    ];
                    for (field, a, b) in fields {
                        if a != b {
                            self.mismatch(format!(
                                "{} tick {tick} cow {index} {field}: official {b} Bamboo {a}",
                                case.name
                            ));
                        }
                    }
                    if ours.removed != official.rm {
                        self.mismatch(format!(
                            "{} tick {tick} cow {index} removed: official {} Bamboo {}",
                            case.name, official.rm, ours.removed
                        ));
                    }
                }
            }
        }
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo player step", case.name));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!(
                    "{} tick {tick}: no official player step",
                    case.name
                ));
                continue;
            };
            let Ok(official) = serde_json::from_str::<PlayerStepJson>(text) else {
                self.mismatch(format!(
                    "{} tick {tick}: bad official player JSON",
                    case.name
                ));
                continue;
            };
            if !official.matches(ours) {
                self.mismatch(format!(
                    "{} tick {tick} player state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            // 官方的两组包：自己收到的 + 跟踪者收到的，合起来按发生顺序比。
            // `playerPackets` 是 `connection.send`，`packets` 是 Chunks/events。
            // 生产代码把两类包都写进同一条链路，按 ID 分类后再和官方逐项比。
            let official_self = case
                .player_packets
                .as_ref()
                .and_then(|steps| steps.get(tick))
                .cloned()
                .unwrap_or_default();
            let official_tracking = case
                .packets
                .as_ref()
                .and_then(|steps| steps.get(tick))
                .cloned()
                .unwrap_or_default();
            let mut ours_self = Vec::new();
            let mut ours_tracking = Vec::new();
            // 官方收集器是整个服务端一份流，每个广播包只记一次；Bamboo 每个收件人
            // 一份。攻击场景取两名收件人里的最大份数：等于「至少一个客户端收到、
            // 且没有多发」。自己收到的包另见下面。
            //
            // The official collector is one server-wide stream that records each
            // broadcast once; Bamboo records one per recipient. Attack scenes take
            // the maximum count across the two recipients: "at least one client got
            // it, and there are no extras". Self packets are picked below.
            let attack = is_attack_scene(&case.name);
            // 攻击场景的自己包只取攻击者那条链路：观察者是 Bamboo 一侧补的收件人，官方假世界
            // 没有这名玩家（风爆的爆炸包也会发给它）。
            // Attack scenes take self packets from the attacker's stream only: the observer is
            // a Bamboo-side extra recipient the official fake level lacks (the wind burst's
            // explode packet reaches it too).
            let own = if attack {
                attacker_packets.get(tick)
            } else {
                packets.get(tick)
            };
            for body in own.cloned().unwrap_or_default() {
                if is_self_packet(&body) {
                    ours_self.push(body);
                }
            }
            if attack {
                let attacker = attacker_packets.get(tick).cloned().unwrap_or_default();
                let observer = observer_packets.get(tick).cloned().unwrap_or_default();
                ours_tracking = merge_max(&attacker, &observer)
                    .into_iter()
                    .filter(|body| !is_self_packet(body))
                    .collect();
            } else {
                for body in packets.get(tick).cloned().unwrap_or_default() {
                    if !is_self_packet(&body) {
                        ours_tracking.push(body);
                    }
                }
            }
            compare_player_packets(
                &mut self.mismatches,
                &self.show,
                &case.name,
                tick,
                "self",
                &ours_self,
                &official_self,
            );
            // 牛的同步包留在 `packets` 里，这一期只比玩家受伤产生的包。
            // 攻击场景里牛自己也会发出带种子的环境音/受伤音；官方假世界也不捕获
            // crit 动画 / 粒子 / 挥手 / 耐久槽这些包，所以跟踪包只比 `damage_event`。
            // 牛的血量 / 击退速度 / 着火 / 受伤时间由上面的 `cow_states` 逐刻比。
            //
            // Attack scenes also emit seeded cow sounds, and the official fake
            // world does not capture crit animations / particles / swing /
            // durability-slot packets, so tracking comparison keeps only
            // `damage_event`. Cow health / knockback / fire / hurt time are
            // compared above via `cow_states`.
            if attack {
                // 攻击场景比音效 / 粒子 / 动画 / 伤害事件。Bamboo 把这些效果
                // 攒到一拍末尾统一发，官方当场逐个发，所以按包排序后做多重集
                // 比较：数量、字节（含音效和粒子的种子）仍逐个对上。
                //
                // Attack scenes compare sounds / particles / animations / damage
                // events. Bamboo batches them to the end of the tick while vanilla
                // sends each immediately, so compare as a multiset after sorting:
                // counts and bytes (including the sound and particle seeds) still
                // match one by one.
                let mut ours: Vec<Vec<u8>> = ours_tracking
                    .iter()
                    .filter(|bytes| packet_id(bytes).is_some_and(is_attack_effect_packet))
                    .map(|bytes| normalize_attack_effect(bytes))
                    .collect();
                let mut official: Vec<Vec<u8>> = official_tracking
                    .iter()
                    .filter_map(|text| base64_stub::decode(text).ok())
                    .filter(|bytes| packet_id(bytes).is_some_and(is_attack_effect_packet))
                    .map(|bytes| normalize_attack_effect(&bytes))
                    .collect();
                ours.sort();
                official.sort();
                compare_attack_packets(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    tick,
                    &ours,
                    &official,
                );
                continue;
            }
            let tracking: Vec<String> = official_tracking
                .iter()
                .filter(|text| {
                    base64_stub::decode(text)
                        .ok()
                        .is_some_and(|bytes| is_tracking_hurt_packet(&bytes))
                })
                .cloned()
                .collect();
            let ours_tracking: Vec<Vec<u8>> = ours_tracking
                .into_iter()
                .filter(|bytes| is_tracking_hurt_packet(bytes))
                .collect();
            let ours_tracking = &ours_tracking;
            compare_player_packets(
                &mut self.mismatches,
                &self.show,
                &case.name,
                tick,
                "tracking",
                ours_tracking,
                &tracking,
            );
        }
    }

    /// S5：收纳袋长按场景逐刻比倒计时、内容、掉落物状态、音效和槽位包。
    ///
    /// S5: bundle long-press, comparing use countdown, contents, dropped item
    /// state, and sound and slot packet bytes per tick.
    /// S6 山羊角：逐刻比使用状态、冷却、统计、耐久，以及使用者和旁观者各自收到的包。
    ///
    /// S6 goat horn: compare the use state, cooldown, stat and damage per tick, and the
    /// packets of the user and the observer.
    fn replay_player_horn_use(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayHornUse, replay_horn_use};

        let Some(setup) = &case.horn_use_scene else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayHornUse {
            ticks: expected_steps.len() - 1,
            instrument: setup.instrument,
            inline: setup.inline,
            actions: setup.actions.clone(),
        };
        let (steps, packets) = replay_horn_use(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo horn step", case.name));
                continue;
            };
            let Some(official) = expected
                .first()
                .and_then(|text| serde_json::from_str::<HornUseStepJson>(text).ok())
            else {
                self.mismatch(format!("{} tick {tick}: bad official horn step", case.name));
                continue;
            };
            if official != *ours {
                self.mismatch(format!(
                    "{} tick {tick} horn state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if tick > 0 {
                for (index, (recipient, expected_packets)) in [
                    ("player", &case.player_packets),
                    ("observer", &case.packets),
                ]
                .into_iter()
                .enumerate()
                {
                    let name = format!("{} {recipient}", case.name);
                    let Some(expected_packets) =
                        expected_packets.as_ref().and_then(|p| p.get(tick))
                    else {
                        self.mismatch(format!("{name} tick {tick}: no official packets"));
                        continue;
                    };
                    compare_packet_list(
                        &mut self.mismatches,
                        &self.show,
                        &name,
                        tick,
                        &packets[tick][index],
                        expected_packets,
                    );
                }
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    fn replay_player_bundle_use(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayBundleUse, replay_bundle_use};

        let Some(setup) = &case.bundle_use_scene else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayBundleUse {
            ticks: expected_steps.len() - 1,
            contents: setup.contents.clone(),
            selected: setup.selected,
        };
        let (steps, packets) = replay_bundle_use(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!(
                    "{} tick {tick}: no Bamboo bundle-use step",
                    case.name
                ));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!(
                    "{} tick {tick}: no official bundle-use step",
                    case.name
                ));
                continue;
            };
            let Ok(official) = serde_json::from_str::<BundleUseStepJson>(text) else {
                self.mismatch(format!(
                    "{} tick {tick}: bad official bundle-use JSON: {text}",
                    case.name
                ));
                continue;
            };
            if official != *ours {
                self.mismatch(format!(
                    "{} tick {tick} bundle-use state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if tick > 0 {
                for (index, (recipient, expected_packets)) in [
                    ("player", &case.player_packets),
                    ("observer", &case.packets),
                ]
                .into_iter()
                .enumerate()
                {
                    let name = format!("{} {recipient}", case.name);
                    let Some(expected_packets) =
                        expected_packets.as_ref().and_then(|p| p.get(tick))
                    else {
                        self.mismatch(format!("{name} tick {tick}: no official packets"));
                        continue;
                    };
                    compare_packet_list(
                        &mut self.mismatches,
                        &self.show,
                        &name,
                        tick,
                        &packets[tick][index],
                        expected_packets,
                    );
                }
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    /// 1b 场景：正式 `Region` 重放，逐刻比状态和筛选后的包字节。
    /// S4：吃东西场景逐刻比状态原始位和出站包字节。
    fn replay_player_consume(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayPlayerConsume, replay_player_consume};

        let Some(setup) = &case.consume_scene else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayPlayerConsume {
            ticks: expected_steps.len() - 1,
            item: setup.item,
            start_food: setup.food,
            break_duration: matches!(self.break_test.as_deref(), Some("consume_duration")),
            break_food: matches!(self.break_test.as_deref(), Some("consume_food")),
            break_remainder: matches!(self.break_test.as_deref(), Some("consume_remainder")),
        };
        let (steps, packets) = replay_player_consume(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo consume step", case.name));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!(
                    "{} tick {tick}: no official consume step",
                    case.name
                ));
                continue;
            };
            let Ok(official) = serde_json::from_str::<PlayerConsumeStepJson>(text) else {
                self.mismatch(format!(
                    "{} tick {tick}: bad official consume JSON: {text}",
                    case.name
                ));
                continue;
            };
            if official != *ours {
                self.mismatch(format!(
                    "{} tick {tick} consume state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if tick > 0 {
                for (index, (recipient, expected_packets)) in [
                    ("player", &case.player_packets),
                    ("observer", &case.packets),
                ]
                .into_iter()
                .enumerate()
                {
                    let name = format!("{} {recipient}", case.name);
                    let Some(expected_packets) =
                        expected_packets.as_ref().and_then(|p| p.get(tick))
                    else {
                        self.mismatch(format!("{name} tick {tick}: no official packets"));
                        continue;
                    };
                    compare_packet_list(
                        &mut self.mismatches,
                        &self.show,
                        &name,
                        tick,
                        &packets[tick][index],
                        expected_packets,
                    );
                }
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    /// S3：环境伤害场景逐刻比状态原始位和出站包字节。
    fn replay_player_env(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayPlayerEnv, replay_player_env};

        let Some(setup) = &case.env_scene else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayPlayerEnv {
            ticks: expected_steps.len() - 1,
            start_health: f32::from_bits(setup.start_health as u32),
            start_absorption: f32::from_bits(case.player_absorption as u32),
            block: setup.block,
            fire: setup.fire,
            air: setup.air,
            frozen: setup.frozen,
            fall: setup.fall,
            y: f64::from_bits(setup.y as u64),
            difficulty: setup.difficulty,
            border: setup.border,
            break_fire: matches!(self.break_test.as_deref(), Some("env_fire")),
            break_air: matches!(self.break_test.as_deref(), Some("env_air")),
            break_fall: matches!(self.break_test.as_deref(), Some("env_fall")),
        };
        let (steps, packets) = replay_player_env(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo env step", case.name));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!("{} tick {tick}: no official env step", case.name));
                continue;
            };
            let Ok(official) = serde_json::from_str::<PlayerEnvStepJson>(text) else {
                self.mismatch(format!("{} tick {tick}: bad official env JSON", case.name));
                continue;
            };
            if official != *ours {
                self.mismatch(format!(
                    "{} tick {tick} env state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if tick > 0 {
                let expected_packets = case.packets.as_ref().and_then(|p| p.get(tick));
                let Some(expected_packets) = expected_packets else {
                    self.mismatch(format!("{} tick {tick}: no official packets", case.name));
                    continue;
                };
                compare_packet_list(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    tick,
                    &packets[tick],
                    expected_packets,
                );
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    /// S2：玩家效果场景逐刻比状态原始位和出站包字节。
    fn replay_player_effects(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayPlayerEffects, replay_player_effects};

        let Some(setup) = &case.effect_scene else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayPlayerEffects {
            ticks: expected_steps.len() - 1,
            start_health: f32::from_bits(setup.start_health as u32),
            start_absorption: f32::from_bits(case.player_absorption as u32),
            actions: setup.actions.clone(),
            break_duration: matches!(self.break_test.as_deref(), Some("effect_duration")),
            break_flags: matches!(self.break_test.as_deref(), Some("effect_flags")),
            break_clear: matches!(self.break_test.as_deref(), Some("effect_clear")),
        };
        let (steps, packets) = replay_player_effects(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo effect step", case.name));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!(
                    "{} tick {tick}: no official effect step",
                    case.name
                ));
                continue;
            };
            let Ok(official) = serde_json::from_str::<PlayerEffectStepJson>(text) else {
                self.mismatch(format!(
                    "{} tick {tick}: bad official effect JSON",
                    case.name
                ));
                continue;
            };
            if official != *ours {
                self.mismatch(format!(
                    "{} tick {tick} effect state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            if tick > 0 {
                let expected_packets = case.packets.as_ref().and_then(|packets| packets.get(tick));
                let Some(expected_packets) = expected_packets else {
                    self.mismatch(format!("{} tick {tick}: no official packets", case.name));
                    continue;
                };
                compare_packet_list(
                    &mut self.mismatches,
                    &self.show,
                    &case.name,
                    tick,
                    &packets[tick],
                    expected_packets,
                );
            }
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    fn replay_player_life(&mut self, case: &Case) {
        use mc_bamboo_game::{ReplayPlayerLife, replay_player_life};

        let Some(life) = &case.life else {
            return;
        };
        let Some(expected_steps) = &case.player_steps else {
            return;
        };
        let scene = ReplayPlayerLife {
            ticks: expected_steps.len() - 1,
            difficulty: case.difficulty,
            keep_inventory: life.keep_inventory,
            immediate_respawn: life.immediate_respawn,
            show_death_messages: life.show_death_messages,
            natural_regeneration: life.natural_regeneration,
            xp_level: life.xp_level,
            inventory_items: life.inventory_items.clone(),
            vanishing_slots: life.vanishing_slots.clone(),
            death_tick: life.death_tick,
            respawn_tick: life.respawn_tick,
            death_kind: life.death_kind.clone(),
            death_amount: life.death_amount,
            death_attacker: life.death_attacker >= 0,
            start_health: f32::from_bits(case.player_health as u32),
            start_food: life.start_food,
            start_saturation: f32::from_bits(life.start_saturation as u32),
            start_exhaustion: f32::from_bits(case.player_exhaustion as u32),
            start_food_timer: life.start_food_timer,
            credit_hurt_tick: life.credit_hurt_tick,
            death_fall_distance: f32::from_bits(life.death_fall_distance as u32),
            level_random_seed: life.level_random_seed.unwrap_or(1),
            break_credit_expiry: matches!(self.break_test.as_deref(), Some("credit")),
            break_xp: matches!(self.break_test.as_deref(), Some("xp")),
            break_keep: matches!(self.break_test.as_deref(), Some("keep")),
            break_vanishing: matches!(self.break_test.as_deref(), Some("vanishing")),
            break_respawn_order: matches!(self.break_test.as_deref(), Some("respawn")),
            break_regen: matches!(self.break_test.as_deref(), Some("regen")),
        };
        let (steps, packets, life_spawns) = replay_player_life(&scene);
        for (tick, expected) in expected_steps.iter().enumerate() {
            self.steps += 1;
            let Some(ours) = steps.get(tick) else {
                self.mismatch(format!("{} tick {tick}: no Bamboo life step", case.name));
                continue;
            };
            let Some(text) = expected.first() else {
                self.mismatch(format!("{} tick {tick}: no official life step", case.name));
                continue;
            };
            let Ok(official) = serde_json::from_str::<PlayerLifeStepJson>(text) else {
                self.mismatch(format!("{} tick {tick}: bad official life JSON", case.name));
                continue;
            };
            if !official.matches(ours) {
                self.mismatch(format!(
                    "{} tick {tick} life state: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            // 比关键包：`player_combat_kill`(69)、`system_chat`(124)、
            // `entity_event`(34)、`respawn` 之后那整套。Bamboo 的广播包和
            // 自发包都写在同一条链路上，按 ID 分类再比。
            let official_all = case
                .packets
                .as_ref()
                .and_then(|steps| steps.get(tick))
                .cloned()
                .unwrap_or_default();
            let official_key = case
                .key_packets
                .as_ref()
                .and_then(|steps| steps.get(tick))
                .cloned()
                .unwrap_or_default();
            let ours_packets = packets.get(tick).cloned().unwrap_or_default();
            // 假世界的命令树 / 配对包由桩构造，逐位比包 ID 序列；
            // 关键包（死亡界面、系统消息、重生、传送、出生点、难度、
            // 经验、能力、血量、死亡动画）再逐字节比。
            // 命令树（16）由各自的命令图生成：假世界没有命令派发器，
            // 这一包不进 ID 序列比较，其余逐包比顺序。
            let not_comparable =
                |id: i32| id == mc_bamboo_data::packets::play::clientbound::COMMANDS;
            let official_ids: Vec<i32> = official_all
                .iter()
                .filter_map(|text| base64_stub::decode(text).ok().and_then(|b| packet_id(&b)))
                .filter(|id| !not_comparable(*id))
                .collect();
            let ours_ids: Vec<i32> = ours_packets
                .iter()
                .filter_map(|b| packet_id(b))
                .filter(|id| !not_comparable(*id))
                .collect();
            if official_ids != ours_ids {
                self.mismatch(format!(
                    "{} tick {tick} life packet ids: official {official_ids:?}, bamboo {ours_ids:?}",
                    case.name
                ));
            }
            let ours_key: Vec<Vec<u8>> = ours_packets
                .into_iter()
                .filter(|body| is_life_key_packet(body))
                .collect();
            compare_player_packets(
                &mut self.mismatches,
                &self.show,
                &case.name,
                tick,
                "life key",
                &ours_key,
                &official_key,
            );
        }
        // 掉落物与经验球：逐刻比条数 / 种类 / 物品 / 值。
        if let Some(spawns) = &case.spawns {
            for (tick, official) in spawns.iter().enumerate() {
                self.steps += 1;
                let expected = official;
                let ours: Vec<Spawn> = life_spawns
                    .get(tick)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(kind, item, count, value)| Spawn {
                        id: 0,
                        x: 0,
                        y: 0,
                        z: 0,
                        kind,
                        item,
                        count,
                        value,
                        seed: None,
                        brain_seed: None,
                        hr: None,
                        yr: None,
                        uuid: None,
                        egg: None,
                        genes: None,
                        trusted: None,
                        sleep: None,
                        damage: None,
                    })
                    .collect();
                // 只比数量 / 种类 / 物品 / 经验值，不比实体 ID 和速度随机源。
                let shape = |list: &[Spawn]| -> Vec<(String, i32, i32, i32)> {
                    let mut rows: Vec<_> = list
                        .iter()
                        .map(|spawn| (spawn.kind.clone(), spawn.item, spawn.count, spawn.value))
                        .collect();
                    rows.sort();
                    rows
                };
                if shape(expected) != shape(&ours) {
                    self.mismatch(format!(
                        "{} tick {tick} spawns: official {:?}, bamboo {:?}",
                        case.name,
                        shape(expected),
                        shape(&ours)
                    ));
                }
            }
        }
    }

    fn finish(self) -> Result<(), String> {
        if !self.ended {
            return Err("mob oracle stopped before the end line".to_owned());
        }
        self.skeleton_spawns.print();
        self.natural_spawns.print();
        self.patrol_spawns.print();
        self.structure_spawns.print();
        self.gen_spawns.print();
        if self.break_test.as_deref() == Some("gen_spawn") && self.gen_spawns.cases == 0 {
            return Err("gen spawn break-self-test ran no cases".to_owned());
        }
        if self.break_test.as_deref() == Some("natural_spawn") && self.natural_spawns.ticks == 0 {
            return Err("natural spawn break-self-test ran no natural spawn ticks".to_owned());
        }
        if self.break_test.as_deref() == Some("patrol_spawn") && self.patrol_spawns.ticks == 0 {
            return Err("patrol spawn break-self-test ran no patrol ticks".to_owned());
        }
        let break_test = self.break_test.clone();
        if let Some(name) = break_test.as_deref() {
            // 刷怪三组的改坏点散在各个场景里，报错行以场景名开头，所以有任何不一致就算抓到。
            // The three spawning suites break inside their scenes and label mismatches
            // with the scene name, so any mismatch counts as caught.
            let suite = matches!(name, "gen_spawn" | "natural_spawn" | "patrol_spawn");
            let deliberate = (suite && !self.mismatches.is_empty())
                || self
                    .mismatches
                    .iter()
                    .any(|message| message.starts_with(&format!("{name}:")));
            if !deliberate {
                return Err(format!(
                    "mob oracle self-test ({name}) detected no deliberate break"
                ));
            }
            println!(
                "mob oracle self-test ({name}): detector works ({} mismatches)",
                self.mismatches.len()
            );
            return Ok(());
        }
        let mut names = self.ran.clone();
        names.sort_unstable();
        names.dedup();
        println!(
            "mob oracle ran {} scene lines, {} distinct scenes",
            self.ran_lines,
            names.len()
        );
        if self.only.is_some() {
            println!("scenes: {}", names.join(", "));
        }
        if let Some(only) = &self.only
            && self.ran_lines == 0
        {
            return Err(format!("mob oracle: --only {only} matched no scene"));
        }
        if !self.mismatches.is_empty() || !self.table_mismatches.is_empty() {
            let capped = if self.mismatches.len() >= self.show {
                format!(" (capped at --show {}; more may be hidden)", self.show)
            } else {
                String::new()
            };
            let mut lines = self.mismatches.clone();
            lines.extend(self.table_mismatches.iter().cloned());
            return Err(format!(
                "mob oracle: {} scene mismatches{capped}, {} header table mismatches\n{}",
                self.mismatches.len(),
                self.table_mismatches.len(),
                lines.join("\n")
            ));
        }
        self.natural_spawns.check()?;
        self.patrol_spawns.check()?;
        self.structure_spawns.check()?;
        self.gen_spawns.check()?;
        println!(
            "MOB ORACLE: {} cases, {} ticks, 0 mismatches",
            self.cases, self.steps
        );
        Ok(())
    }
}

/// S4 吃东西场景。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConsumeScene {
    item: i32,
    food: i32,
}

/// S5 收纳袋长按场景：`bundleUseScene` 的初始内容与选中下标。
///
/// Initial bundle contents and selected index for `bundleUseScene`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleUseScene {
    contents: Vec<i32>,
    selected: i32,
}

/// Java 一侧 `bundleUseStepJson` 的逐刻状态。
///
/// Vanilla per-tick state from `bundleUseStepJson`.
#[derive(Debug, Deserialize, PartialEq)]
struct BundleUseStepJson {
    #[serde(rename = "use")]
    using: i32,
    selected: i32,
    contents: Vec<[i64; 2]>,
    drops: Vec<[i64; 11]>,
}

impl PartialEq<mc_bamboo_game::BundleUseStep> for BundleUseStepJson {
    fn eq(&self, other: &mc_bamboo_game::BundleUseStep) -> bool {
        self.using == other.using
            && self.selected == other.selected
            && self.contents == other.contents
            && self.drops == other.drops
    }
}

/// S6 山羊角场景：乐器、内联乐器和动作脚本，见 [`mc_bamboo_game::ReplayHornUse`]。
///
/// The S6 goat horn setup, see [`mc_bamboo_game::ReplayHornUse`].
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HornUseScene {
    instrument: i32,
    #[serde(default)]
    inline: Option<[i32; 4]>,
    actions: Vec<[i32; 2]>,
}

/// Java 一侧 `hornUseStepJson` 的逐刻状态。
///
/// Vanilla per-tick state from `hornUseStepJson`.
#[derive(Debug, Deserialize, PartialEq)]
struct HornUseStepJson {
    #[serde(rename = "use")]
    using: i32,
    active: bool,
    cooldown: bool,
    used: i32,
    damage: i32,
}

impl PartialEq<mc_bamboo_game::HornUseStep> for HornUseStepJson {
    fn eq(&self, other: &mc_bamboo_game::HornUseStep) -> bool {
        self.using == other.using
            && self.active == other.active
            && self.cooldown == other.cooldown
            && self.used == other.used
            && self.damage == other.damage
    }
}

/// Java 一侧 `consumeStepJson` 的逐刻状态。
#[derive(Debug, Deserialize, PartialEq)]
struct PlayerConsumeStepJson {
    hp: i32,
    food: i32,
    sat: i32,
    exh: i32,
    item: i32,
    count: i32,
    #[serde(rename = "use")]
    using: i32,
    effects: Vec<[i32; 3]>,
}

impl PartialEq<mc_bamboo_game::PlayerConsumeStep> for PlayerConsumeStepJson {
    fn eq(&self, other: &mc_bamboo_game::PlayerConsumeStep) -> bool {
        self.hp == other.hp
            && self.food == other.food
            && self.sat == other.sat
            && self.exh == other.exh
            && self.item == other.item
            && self.count == other.count
            && self.using == other.using
            && self.effects == other.effects
    }
}

/// S3 环境场景的方块与起始状态。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnvScene {
    start_health: i32,
    block: i32,
    fire: i32,
    air: i32,
    frozen: i32,
    fall: i32,
    difficulty: i32,
    y: i64,
    /// 边界场景的 `[centerX, centerZ, size, damagePerBlock, safeZone]`，别的场景没有。
    ///
    /// `[centerX, centerZ, size, damagePerBlock, safeZone]` of a border scene; absent otherwise.
    #[serde(default)]
    border: Option<[f64; 5]>,
}

/// Java 一侧 `envStepJson` 的逐刻状态。
#[derive(Debug, Deserialize, PartialEq)]
struct PlayerEnvStepJson {
    hp: i32,
    abs: i32,
    ht: i32,
    hd: i32,
    cd: i32,
    lh: i32,
    food: i32,
    sat: i32,
    exh: i32,
    fire: i32,
    air: i32,
    frozen: i32,
    fall: i64,
    seed: i64,
}

impl PartialEq<mc_bamboo_game::PlayerEnvStep> for PlayerEnvStepJson {
    fn eq(&self, other: &mc_bamboo_game::PlayerEnvStep) -> bool {
        self.hp == other.hp
            && self.abs == other.abs
            && self.ht == other.ht
            && self.hd == other.hd
            && self.cd == other.cd
            && self.lh == other.lh
            && self.food == other.food
            && self.sat == other.sat
            && self.exh == other.exh
            && self.fire == other.fire
            && self.air == other.air
            && self.frozen == other.frozen
            && self.fall == other.fall
            && self.seed == other.seed
    }
}

/// S2 效果场景的动作与起始血量。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EffectScene {
    start_health: i32,
    #[serde(default)]
    actions: Vec<[i32; 5]>,
}

/// Java 一侧 `effectStepJson` 的逐刻状态。
#[derive(Debug, Deserialize, PartialEq)]
struct PlayerEffectStepJson {
    hp: i32,
    max_hp: i32,
    luck: i64,
    abs: i32,
    ht: i32,
    hd: i32,
    cd: i32,
    lh: i32,
    food: i32,
    sat: i32,
    exh: i32,
    timer: i32,
    seed: i64,
    effects: Vec<[i32; 6]>,
}

impl PartialEq<mc_bamboo_game::PlayerEffectStep> for PlayerEffectStepJson {
    fn eq(&self, other: &mc_bamboo_game::PlayerEffectStep) -> bool {
        self.hp == other.hp
            && self.max_hp == other.max_hp
            && self.luck == other.luck
            && self.abs == other.abs
            && self.ht == other.ht
            && self.hd == other.hd
            && self.cd == other.cd
            && self.lh == other.lh
            && self.food == other.food
            && self.sat == other.sat
            && self.exh == other.exh
            && self.timer == other.timer
            && self.seed == other.seed
            && self.effects == other.effects
    }
}

/// Java 一侧的 `playerStepJson`，整数都是原始位。
#[derive(Debug, Deserialize)]
struct PlayerStepJson {
    hp: i32,
    abs: i32,
    ht: i32,
    hd: i32,
    cd: i32,
    lh: i32,
    food: i32,
    sat: i32,
    exh: i32,
    dx: i64,
    dy: i64,
    dz: i64,
    seed: i64,
}

impl PlayerStepJson {
    fn matches(&self, ours: &mc_bamboo_game::PlayerHurtStep) -> bool {
        self.hp == ours.hp
            && self.abs == ours.abs
            && self.ht == ours.ht
            && self.hd == ours.hd
            && self.cd == ours.cd
            && self.lh == ours.lh
            && self.food == ours.food
            && self.sat == ours.sat
            && self.exh == ours.exh
            && self.dx == ours.dx
            && self.dy == ours.dy
            && self.dz == ours.dz
            && self.seed == ours.seed
    }
}

/// 包 ID + 包体（不含帧长头）的 ID。
/// 把一条 `Effect::Explode` 交给游戏层的正式发包入口（不是爆炸就什么也不做）。改坏确认：
/// 粒子大小、方块数、击退向量和样式（粒子 / 音效）各有一处故意改错。
///
/// Hands an `Effect::Explode` to the game layer's production packet path (anything else is
/// ignored). Break checks flip the particle size, the block count, the knockback and the
/// style (particles / sound).
pub(super) fn send_explode_effect(
    game: &mut mc_bamboo_game::ReplayPlayers,
    effect: &mc_bamboo_blocks::Effect,
    break_test: Option<&str>,
) {
    use mc_bamboo_blocks::ExplosionStyle;
    let mc_bamboo_blocks::Effect::Explode {
        center,
        radius,
        block_count,
        hit_players,
        is_small,
        play_sound,
        style,
        ..
    } = effect
    else {
        return;
    };
    let style = match (break_test, style) {
        (Some("explode_style"), ExplosionStyle::Default) => ExplosionStyle::WindCharge,
        (Some("explode_style"), _) => ExplosionStyle::Default,
        _ => *style,
    };
    let is_small = *is_small ^ (break_test == Some("explode_particle"));
    let block_count = *block_count + i32::from(break_test == Some("explode_block_count"));
    let knock: &[(i32, mc_bamboo_core::Vec3)] = if break_test == Some("explode_knockback") {
        &[]
    } else {
        hit_players
    };
    game.send_explode(
        *center,
        *radius,
        block_count,
        knock,
        is_small,
        *play_sound,
        style,
    );
}

/// 爆炸包（包 ID + 包体）里有没有给收件人的击退向量：中心三个 double、半径 float、
/// 方块数 int 之后是 `Optional<Vec3>` 的布尔前缀。不是爆炸包时返回 `None`。
///
/// Whether an explode packet (id + body) carries knockback for its recipient: the
/// `Optional<Vec3>` flag after the centre, radius and block count. `None` for other packets.
fn explode_has_knockback(bytes: &[u8]) -> Option<bool> {
    if packet_id(bytes) != Some(mc_bamboo_data::packets::play::clientbound::EXPLODE) {
        return None;
    }
    let id_len = bytes.iter().position(|byte| byte & 0x80 == 0)? + 1;
    Some(*bytes.get(id_len + 3 * 8 + 4 + 4)? != 0)
}

/// 这名玩家这一刻收到的爆炸包（包 ID + 包体）。 / This tick's explode packets for the player.
pub(super) fn take_explode_packets(
    game: &mut mc_bamboo_game::ReplayPlayers,
    player: i32,
) -> Vec<Vec<u8>> {
    game.take_packets(player)
        .into_iter()
        .filter(|body| packet_id(body) == Some(mc_bamboo_data::packets::play::clientbound::EXPLODE))
        .collect()
}

fn packet_id(bytes: &[u8]) -> Option<i32> {
    let mut value = 0_i32;
    let mut shift = 0;
    for (index, byte) in bytes.iter().enumerate() {
        value |= i32::from(byte & 0x7f).checked_shl(shift).unwrap_or(0);
        if byte & 0x80 == 0 {
            return (index < 5).then_some(value);
        }
        shift += 7;
    }
    None
}

/// 玩家近战攻击场景：跟踪包只比 `damage_event`，牛的状态另由 `cow_states` 比。
///
/// Player melee-attack scenes: tracking comparison keeps only `damage_event`;
/// cow state is compared separately via `cow_states`.
/// 玩家近战攻击场景：跟踪包只比这几类效果包，牛的状态另由 `cow_states` 比。
///
/// Player melee-attack scenes: tracking comparison keeps these effect packets;
/// cow state is compared separately via `cow_states`.
fn is_attack_effect_packet(id: i32) -> bool {
    use mc_bamboo_data::packets::play::clientbound as ids;
    matches!(
        id,
        ids::DAMAGE_EVENT | ids::SOUND | ids::LEVEL_PARTICLES | ids::ANIMATE | ids::ENTITY_EVENT
    )
}

/// 两名收件人的流按包取最大份数：同一个包两人都收到算一份，只有一人收到也算一份，
/// 一人收到两份才算两份。
///
/// Take the maximum count per packet across two recipient streams: a packet both
/// received counts once, one only one received counts once, and two copies to one
/// recipient counts twice.
fn merge_max(first: &[Vec<u8>], second: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut counts: std::collections::BTreeMap<&[u8], (usize, usize)> =
        std::collections::BTreeMap::new();
    for bytes in first {
        counts.entry(bytes.as_slice()).or_default().0 += 1;
    }
    for bytes in second {
        counts.entry(bytes.as_slice()).or_default().1 += 1;
    }
    let mut out = Vec::new();
    for (bytes, (a, b)) in counts {
        for _ in 0..a.max(b) {
            out.push(bytes.to_vec());
        }
    }
    out
}

/// 攻击场景比较前去掉音效包末尾 8 字节的随机种子。
///
/// 官方每发一个音效就当场从世界随机源取一个种子，Bamboo 把一拍的效果攒到
/// 末尾统一发，取种子的顺序因此不同。客户端只用这个种子给音高加一点随机
/// 扰动，不改变服务端状态；其余字段仍逐字节比。
///
/// Drop the trailing 8-byte random seed of sound packets before comparing
/// attack scenes. Vanilla draws one seed from the level random as each sound is
/// played, while Bamboo batches a tick's effects and sends them at the end, so
/// the draw order differs. The client only uses the seed to add a little pitch
/// variation; every other field is still compared byte for byte.
fn normalize_attack_effect(bytes: &[u8]) -> Vec<u8> {
    if packet_id(bytes) == Some(mc_bamboo_data::packets::play::clientbound::SOUND)
        && bytes.len() >= 8
    {
        bytes[..bytes.len() - 8].to_vec()
    } else {
        bytes.to_vec()
    }
}

/// 攻击场景的跟踪包比较：两侧都已按包排序，逐项比字节。
///
/// Tracking comparison for attack scenes: both sides are sorted by packet, then
/// compared byte for byte.
fn compare_attack_packets(
    mismatches: &mut Vec<String>,
    show: &usize,
    name: &str,
    tick: usize,
    ours: &[Vec<u8>],
    official: &[Vec<u8>],
) {
    if mismatches.len() >= *show {
        return;
    }
    let place = format!("{name} tick {tick} effect packets");
    if ours.len() != official.len() {
        mismatches.push(format!(
            "{place}: official {} packets {:?}, bamboo {} packets {:?}",
            official.len(),
            official.iter().map(|b| hex(b)).collect::<Vec<_>>(),
            ours.len(),
            ours.iter().map(|b| hex(b)).collect::<Vec<_>>(),
        ));
        return;
    }
    for (index, (ours, expected)) in ours.iter().zip(official).enumerate() {
        if ours != expected {
            mismatches.push(format!(
                "{place}[{index}]: official {}, bamboo {}",
                hex(expected),
                hex(ours)
            ));
            return;
        }
    }
}

fn is_attack_scene(name: &str) -> bool {
    name.ends_with("attack_cow") || name.starts_with("player_attack_")
}

/// 只发给玩家自己的包：`player_combat_enter` / `hurt_animation` / `set_health` /
/// `set_entity_motion` / 爆炸包（`ServerLevel.explode` 走 `connection.send`）。
fn is_self_packet(bytes: &[u8]) -> bool {
    matches!(
        packet_id(bytes),
        Some(
            mc_bamboo_data::packets::play::clientbound::PLAYER_COMBAT_ENTER
                | mc_bamboo_data::packets::play::clientbound::HURT_ANIMATION
                | mc_bamboo_data::packets::play::clientbound::SET_HEALTH
                | mc_bamboo_data::packets::play::clientbound::SET_ENTITY_MOTION
                | mc_bamboo_data::packets::play::clientbound::EXPLODE
        )
    )
}

/// 1b 重生序列里逐字节对照的关键包 ID。
fn is_life_key_packet(bytes: &[u8]) -> bool {
    use mc_bamboo_data::packets::play::clientbound as ids;
    matches!(
        packet_id(bytes),
        Some(
            ids::PLAYER_COMBAT_KILL
                | ids::SYSTEM_CHAT
                | ids::RESPAWN
                | ids::PLAYER_POSITION
                | ids::SET_DEFAULT_SPAWN_POSITION
                | ids::CHANGE_DIFFICULTY
                | ids::SET_EXPERIENCE
                | ids::PLAYER_ABILITIES
                | ids::SET_HEALTH
                | ids::ENTITY_EVENT
                | ids::DAMAGE_EVENT
                | ids::SOUND
        )
    )
}

/// 玩家受伤产生的、发给跟踪者的包：`damage_event` 和带种子的 hurt 音效。
fn is_tracking_hurt_packet(bytes: &[u8]) -> bool {
    matches!(
        packet_id(bytes),
        Some(
            mc_bamboo_data::packets::play::clientbound::DAMAGE_EVENT
                | mc_bamboo_data::packets::play::clientbound::SOUND
        )
    )
}

/// 逐刻比两组包字节。`official_b64` 是官方编码后的 base64 串。
fn compare_player_packets(
    mismatches: &mut Vec<String>,
    show: &usize,
    name: &str,
    tick: usize,
    group: &str,
    ours: &[Vec<u8>],
    official_b64: &[String],
) {
    if mismatches.len() >= *show {
        return;
    }
    let place = format!("{name} tick {tick} {group} packets");
    if ours.len() != official_b64.len() {
        mismatches.push(format!(
            "{place}: official {} packets {:?}, bamboo {} packets {:?}",
            official_b64.len(),
            official_b64
                .iter()
                .map(|s| hex(&base64_stub::decode(s).unwrap_or_default()))
                .collect::<Vec<_>>(),
            ours.len(),
            ours.iter().map(|b| hex(b)).collect::<Vec<_>>(),
        ));
        return;
    }
    for (index, (ours, text)) in ours.iter().zip(official_b64).enumerate() {
        let Ok(expected) = base64_stub::decode(text) else {
            mismatches.push(format!(
                "{place}[{index}]: bad base64 from the official side"
            ));
            return;
        };
        if ours != &expected {
            mismatches.push(format!(
                "{place}[{index}]: official {}, bamboo {}",
                hex(&expected),
                hex(ours)
            ));
            return;
        }
    }
}

/// 把官方一侧的五个标志位填进快照，返回 `step` 要用的三个布尔。
fn apply_flags(snapshot: &mut Snapshot, bits: &str) -> (bool, bool, bool) {
    let bytes = bits.as_bytes();
    let flag = |index: usize| bytes.get(index) == Some(&b'1');
    snapshot.sync_position = flag(1);
    snapshot.fall_flying = flag(4);
    if flag(3) {
        // `getRequiresPrecisePosition()` 为真时官方发全量同步。
        snapshot.precise = true;
    }
    (flag(0), flag(1), flag(2))
}

/// 把新生成的掉落物和经验球转成可比的一条记录。
/// 官方假世界（`MobOracle.play`）里实体 tick 中生成的掉落物只记进 `spawned`：
/// 不进 `tracked`，生物的 `getEntitiesOfClass` 查不到它，也从不 tick。Bamboo 的世界里
/// 它照常存在、拾取延迟照常倒数，生物就会把它捡起来（`panda_bamboo` 第 214 刻熊猫捡回
/// `PandaSitGoal.stop` 丢下的竹子），官方那边却永远不会。把这类物品的拾取延迟设成
/// `INFINITE_PICKUP_DELAY`（不倒数、谁也不能捡、不合并），和假世界看不见它的结果一致；
/// 生成那一刻的快照和配对包不受影响。
///
/// The official fake level (`MobOracle.play`) only records items spawned during entity
/// ticks in `spawned`: they never enter `tracked`, so `getEntitiesOfClass` cannot see
/// them, and they never tick. In Bamboo's world they exist and their pickup delay counts
/// down, so a mob picks them up (the panda in `panda_bamboo` takes back the bamboo
/// `PandaSitGoal.stop` dropped, at tick 214) where vanilla's fake level never can. Give
/// such items `INFINITE_PICKUP_DELAY` (no countdown, no pickup, no merging), matching the
/// fake level not seeing them; the spawn-time snapshot and pairing packets are unchanged.
fn freeze_born_items(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) {
    const INFINITE_PICKUP_DELAY: i32 = 32767;
    let items: Vec<_> = spawned
        .iter()
        .filter(|public| {
            matches!(
                public.kind,
                mc_bamboo_blocks::entity::KindPublic::Item { .. }
            )
        })
        .map(|public| public.uid)
        .collect();
    if items.is_empty() {
        return;
    }
    let mut world = World::new(level, ticks);
    for uid in items {
        world.with_entity_mut(uid, &mut |entity| {
            if let mc_bamboo_blocks::entity::EntityKind::Item(ground) = &mut entity.kind {
                ground.set_pickup_delay(INFINITE_PICKUP_DELAY);
            }
        });
    }
}

/// 丢掉这一刻新生成的掉落物（官方假世界不 tick 它们）。
/// Discard the items born this tick (vanilla's fake level never ticks them).
fn discard_born_items(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) {
    let mut world = World::new(level, ticks);
    for public in spawned {
        if matches!(
            public.kind,
            mc_bamboo_blocks::entity::KindPublic::Item { .. }
        ) {
            world.with_entity_mut(public.uid, &mut |entity| entity.discard());
        }
    }
}

fn spawn_snapshot(
    _level: &MobLevel,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) -> Vec<Spawn> {
    use mc_bamboo_blocks::entity::KindPublic;
    spawned
        .iter()
        .filter_map(|public| {
            let (kind, item, count, value) = match &public.kind {
                KindPublic::Item { stack, .. } => ("item".to_owned(), stack.item, stack.count, 0),
                KindPublic::ExperienceOrb { value } => ("orb".to_owned(), 0, 0, *value),
                KindPublic::Mob(mob) => ("cow".to_owned(), 0, 0, mob.age),
                // 尖牙只比生成位置；暖机延迟在 `KindPublic` 里没有同步字段。
                // Fangs compare position only; the warmup delay has no synced field.
                KindPublic::EvokerFangs => ("fangs".to_owned(), 0, 0, 0),
                KindPublic::Arrow(_) => ("other".to_owned(), 0, 0, 0),
                _ => return None,
            };
            Some(Spawn {
                id: public.uid,
                x: public.position.x.to_bits() as i64,
                y: public.position.y.to_bits() as i64,
                z: public.position.z.to_bits() as i64,
                kind,
                item,
                count,
                value,
                seed: None,
                brain_seed: None,
                hr: None,
                yr: None,
                uuid: None,
                egg: None,
                genes: None,
                trusted: match &public.kind {
                    KindPublic::Mob(mob)
                        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Fox =>
                    {
                        Some(mob.fox_trusted.iter().flatten().map(uuid_text).collect())
                    }
                    _ => None,
                },
                sleep: None,
                damage: match &public.kind {
                    KindPublic::Item { stack, .. } => item_damage(stack),
                    _ => None,
                },
            })
        })
        .collect()
}

/// 物品的 `minecraft:damage`，0 或不可损坏时是 `None`（和官方 `getDamageValue() != 0` 对齐）。
///
/// An item's `minecraft:damage`; `None` for 0 or an undamageable item (matching vanilla's
/// `getDamageValue() != 0`).
fn item_damage(stack: &ItemStack) -> Option<i32> {
    use mc_bamboo_protocol::components::{ComponentValue, defaults};
    match defaults::resolve(
        stack.item,
        &stack.patch(),
        mc_bamboo_data::registries::data_component_type::DAMAGE,
    ) {
        Some(ComponentValue::Damage(damage)) if *damage != 0 => Some(*damage),
        _ => None,
    }
}

/// 右键交互逐刻比对：结果类别和交回玩家手里的物品。
fn compare_interactions(
    mismatches: &mut Vec<String>,
    show: &usize,
    name: &str,
    tick: usize,
    ours: &[Interaction],
    official: &[Interaction],
) {
    if mismatches.len() >= *show {
        return;
    }
    let place = format!("{name} tick {tick} interactions");
    if ours.len() != official.len() {
        mismatches.push(format!(
            "{place}: official {} results, bamboo {} results",
            official.len(),
            ours.len()
        ));
        return;
    }
    for (index, (ours, expected)) in ours.iter().zip(official).enumerate() {
        if ours != expected {
            mismatches.push(format!(
                "{place}[{index}]: official {expected:?}, bamboo {ours:?}"
            ));
            return;
        }
    }
}

/// 新生生物的场景起点朝向：（头，身体）。
///
/// A born mob's starting rotation: (head, body).
fn born_rotation(setup: &Spawn) -> (f32, f32) {
    let angle = |bits: Option<i32>| bits.map_or(0.0, |bits| f32::from_bits(bits as u32));
    (angle(setup.hr), angle(setup.yr))
}

/// 把官方给的构造随机数、朝向和 UUID 写进一头新生的生物；实体不在世界里时返回假。
///
/// Writes the official constructor random, rotation and UUID into a born mob; false when
/// the entity is not in the world.
fn apply_born_setup(world: &mut World, uid: i32, setup: &Spawn) -> bool {
    let seed = setup.seed.unwrap_or(0);
    let (hr, yr) = born_rotation(setup);
    let uuid = setup
        .uuid
        .as_deref()
        .and_then(parse_uuid)
        .unwrap_or([0; 16]);
    let egg = setup.egg;
    let mut found = false;
    world.with_entity_mut(uid, &mut |entity| {
        if entity.kind.mob().is_none() {
            return;
        }
        found = true;
        entity.set_uuid(uuid);
        let Some(mob) = entity.kind.mob_mut() else {
            return;
        };
        if let Some(sleep) = setup.sleep {
            mc_bamboo_blocks::entity::mob::fox::set_sleep_countdown(mob, sleep);
        }
        if let Some(egg) = egg {
            mob.egg_time = egg;
        }
        if let Some([main, hidden]) = setup.genes {
            use mc_bamboo_blocks::entity::mob::panda;
            mob.panda.main_gene = panda::Gene::from_id(i32::from(main));
            mob.panda.hidden_gene = panda::Gene::from_id(i32::from(hidden));
            panda::set_attributes(mob);
        }
        // 大脑幼崽：照 `prepare_entity` 的顺序用官方的状态重新播洗牌种子、抽传感器延迟。
        // Brain calf: reseed the shuffles and redraw the sensor delays from the official
        // state, in `prepare_entity` order.
        if let (Some(base), Some(brain)) = (setup.brain_seed, mob.brain.as_mut()) {
            let mut random = JavaRandom::from_state(base);
            brain.seed_shuffles(base);
            brain.randomly_delay_start(&mut random);
        }
        mob.y_head_rot = hr;
        mob.y_head_rot_o = hr;
        mob.y_rot_o = yr;
        entity.random = JavaRandom::from_state(seed);
        entity.y_rot = yr;
    });
    found
}

/// 死亡掉落逐刻比对：顺序、种类、物品数量、经验值和位置都按位比。
fn compare_spawns(
    mismatches: &mut Vec<String>,
    show: &usize,
    name: &str,
    tick: usize,
    ours: &[Spawn],
    official: &[Spawn],
) {
    if mismatches.len() >= *show {
        return;
    }
    let place = format!("{name} tick {tick} spawns");
    if ours.len() != official.len() {
        mismatches.push(format!(
            "{place}: official {} entities {:?}, bamboo {} entities {:?}",
            official.len(),
            official,
            ours.len(),
            ours
        ));
        return;
    }
    for (index, (ours, expected)) in ours.iter().zip(official).enumerate() {
        // 幼崽的构造随机数 / 朝向 / UUID 是场景起点，不作为行为结果比对。
        let same = if expected.kind == "cow" {
            ours.id == expected.id
                && ours.kind == expected.kind
                && ours.trusted == expected.trusted
                && ours.value == expected.value
                && ours.x == expected.x
                && ours.y == expected.y
                && ours.z == expected.z
        } else {
            // 掉落物 / 经验球的实体 id 是实体表内部编号：假世界里玩家也占一个号，
            // Bamboo 的玩家不进实体表，两边基数差一。它不是行为结果，只比种类、
            // 物品、数量、数值和位置；生成数量与顺序仍由上面的长度和逐项 zip 保证。
            // A dropped item's/orb's entity id is an internal table number: the fake
            // world's player consumes one, while Bamboo's player is not in the entity
            // table, so the bases differ by one. It is not a behaviour result; compare
            // kind, item, count, value and position only. Spawn count and order are
            // still checked by the length and the per-index zip above.
            ours.kind == expected.kind
                && ours.item == expected.item
                && ours.count == expected.count
                && ours.damage == expected.damage
                && ours.value == expected.value
                && ours.x == expected.x
                && ours.y == expected.y
                && ours.z == expected.z
        };
        if same {
            continue;
        }
        mismatches.push(format!(
            "{place}[{index}]: official {expected:?}, bamboo {ours:?}"
        ));
        return;
    }
}

/// 这一刻的 `sendParticles`，格式和 Java `FakeLevel.particleLog` 一样：[类型, 物品或
/// 方块状态（没有是 -1）,
/// 数量, x, y, z 的原始位, 三个偏移的原始位, 速度的原始位]。
///
/// This tick's `sendParticles` calls in the format of Java `FakeLevel.particleLog`: [type, item or
/// block state (-1 for none), count, raw x, y, z bits, raw bits of the three offsets, raw speed bits].
fn sent_particles(
    events: &[(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>)],
    effects: &[mc_bamboo_blocks::Effect],
) -> Vec<[i64; 10]> {
    let row = |particle: i32, item: Option<i32>, at: Vec3, offset: Vec3, speed: f32, count: i32| {
        let float = |value: f64| i64::from((value as f32).to_bits() as i32);
        [
            i64::from(particle),
            i64::from(item.unwrap_or(-1)),
            i64::from(count),
            at.x.to_bits() as i64,
            at.y.to_bits() as i64,
            at.z.to_bits() as i64,
            float(offset.x),
            float(offset.y),
            float(offset.z),
            i64::from(speed.to_bits() as i32),
        ]
    };
    let from_mobs = events
        .iter()
        .flat_map(|(_, events)| events)
        .filter_map(|event| {
            let mc_bamboo_blocks::entity::mob::MobEvent::Particles {
                particle,
                item,
                position,
                offset,
                speed,
                count,
            } = event
            else {
                return None;
            };
            Some(row(*particle, *item, *position, *offset, *speed, *count))
        });
    let from_world = effects.iter().filter_map(|effect| {
        let mc_bamboo_blocks::Effect::Particles {
            particle,
            position,
            offset,
            speed,
            count,
        } = effect
        else {
            return None;
        };
        Some(row(*particle, None, *position, *offset, *speed, *count))
    });
    from_mobs.chain(from_world).collect()
}

/// 荆棘场景比的音效，和 Java `FakeLevel.hurtSoundFilter` 同一个筛选：非玩家声源的受伤音、
/// 死亡音和 `enchant.thorns.hit`，每项是 [音效 ID, 声源序号, x, y, z 的原始位, 音量位,
/// 音高位]。生物自己的声音是生物事件，别的走世界效果。
///
/// The sounds a thorns scene compares, with the same filter as Java
/// `FakeLevel.hurtSoundFilter`: non-player hurt, death and `enchant.thorns.hit` sounds, each
/// [sound id, source ordinal, raw x, y, z bits, volume bits, pitch bits]. A mob's own sounds
/// are mob events; the rest are world effects.
fn hurt_sounds(
    events: &[(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>)],
    effects: &[mc_bamboo_blocks::Effect],
    all: bool,
) -> Vec<[i64; 7]> {
    fn wanted(sound: i32, source: u8) -> bool {
        let name = mc_bamboo_data::sounds::SOUND_EVENTS
            .get(sound as usize)
            .map_or("", |def| def.name);
        // 海龟和青蛙的产卵声也比较声源和位置。
        // Compare the source and position of both laying sounds.
        source != mc_bamboo_data::sounds::PLAYERS.id()
            && (name == "minecraft:enchant.thorns.hit"
                || name.ends_with(".hurt")
                || name.ends_with(".death")
                || name == "minecraft:entity.turtle.lay_egg"
                || name == "minecraft:entity.frog.lay_spawn")
    }
    let row = |sound: i32, source: u8, at: Vec3, volume: f32, pitch: f32| {
        [
            i64::from(sound),
            i64::from(source),
            at.x.to_bits() as i64,
            at.y.to_bits() as i64,
            at.z.to_bits() as i64,
            i64::from(volume.to_bits()),
            i64::from(pitch.to_bits()),
        ]
    };
    let mut out = Vec::new();
    for (_, mob_events) in events {
        for event in mob_events {
            if let Some((sound, source, position, volume, pitch)) = event.heard() {
                let id = i32::from(mc_bamboo_data::sounds::sound_event(sound));
                let source = source.id();
                if all || wanted(id, source) {
                    out.push(row(id, source, position, volume, pitch));
                }
            }
        }
    }
    for effect in effects {
        if let mc_bamboo_blocks::Effect::Sound {
            sound,
            source,
            x,
            y,
            z,
            volume,
            pitch,
            ..
        } = effect
            && (all || wanted(*sound, source.id()))
        {
            out.push(row(
                *sound,
                source.id(),
                Vec3::new(*x, *y, *z),
                *volume,
                *pitch,
            ));
        }
    }
    out
}

/// 逐刻比字节：每个包单独比，长度不同或任意字节不同都记一条不一致。
fn compare_packet_list(
    mismatches: &mut Vec<String>,
    show: &usize,
    name: &str,
    tick: usize,
    ours: &[Vec<u8>],
    official_b64: &[String],
) {
    if mismatches.len() >= *show {
        return;
    }
    let place = format!("{name} tick {tick} packets");
    if ours.len() != official_b64.len() {
        mismatches.push(format!(
            "{place}: official {} packets, bamboo {} packets",
            official_b64.len(),
            ours.len()
        ));
        if std::env::var_os("MOB_ORACLE_PACKET_DUMP").is_some() {
            for (i, body) in ours.iter().enumerate() {
                eprintln!("{place} bamboo[{i}] {}", hex(body));
            }
            for (i, text) in official_b64.iter().enumerate() {
                eprintln!(
                    "{place} official[{i}] {}",
                    hex(&base64_stub::decode(text).unwrap_or_default())
                );
            }
        }
        return;
    }
    for (index, (ours, text)) in ours.iter().zip(official_b64).enumerate() {
        let Ok(expected) = base64_stub::decode(text) else {
            mismatches.push(format!(
                "{place}[{index}]: bad base64 from the official side"
            ));
            return;
        };
        if ours != &expected {
            let first = ours
                .iter()
                .zip(&expected)
                .position(|(a, b)| a != b)
                .unwrap_or(ours.len().min(expected.len()));
            mismatches.push(format!(
                "{place}[{index}]: official {} bytes, bamboo {} bytes, first difference at {}: official {}, bamboo {}",
                expected.len(),
                ours.len(),
                first,
                hex(&expected[first..expected.len().min(first + 12)]),
                hex(&ours[first..ours.len().min(first + 12)]),
            ));
            if std::env::var_os("MOB_ORACLE_PACKET_DUMP").is_some() {
                eprintln!("{place} official {}", hex(&expected));
                eprintln!("{place} bamboo   {}", hex(ours));
            }
            return;
        }
    }
}

fn take_swings(level: &mut MobLevel) -> Vec<String> {
    swings_in(&level.entities.take_mob_events())
}

/// 一批生物事件里的挥手包，和 [`take_swings`] 一样，但不取走事件，同一批还要比别的。
///
/// The swing packets among a batch of mob events, for callers that compare the same
/// batch for something else too.
fn swings_in(
    events: &[(
        mc_bamboo_blocks::entity::EntityUid,
        Vec<mc_bamboo_blocks::entity::mob::MobEvent>,
    )],
) -> Vec<String> {
    event_packets(events, || 0)
        .into_iter()
        .filter(|packet| packet.first() == Some(&123))
        .map(|packet| hex(&packet))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 两张查表的 FNV-1a 哈希，和 `MobOracle.tableHashes` 同一个算法。
fn table_hashes() -> [i64; 2] {
    let mut sin = 0xcbf2_9ce4_8422_2325_u64;
    for value in mc_bamboo_core::mth::sin_table() {
        sin = (sin ^ u64::from(value.to_bits())).wrapping_mul(0x0100_0000_01b3);
    }
    let (asin, cos) = mc_bamboo_core::mth::atan_tables();
    let mut atan = 0xcbf2_9ce4_8422_2325_u64;
    for (first, second) in asin.iter().zip(cos) {
        atan = (atan ^ first.to_bits()).wrapping_mul(0x0100_0000_01b3);
        atan = (atan ^ second.to_bits()).wrapping_mul(0x0100_0000_01b3);
    }
    [sin as i64, atan as i64]
}

/// 真实时间模式：这一刻的主世界时钟和由它算出的天色、白天、`MONSTERS_BURN`。
/// 和官方一侧一样，在实体 tick 之前更新。
impl Report {
    fn no_break_doors(&self) -> bool {
        self.break_test.as_deref() == Some("zombie_door")
    }
}

/// `ServerChunkCache.tickSpawningChunk` 第一句：候选区块的 `InhabitedTime` 加一。
/// 官方一刻只加一次，在实体 tick 之前；和游戏层共用候选区块的纯计算。
/// 改坏确认 `zombie_inhabited`：跳过一刻（第 3 刻不加）。
fn accumulate_inhabited(level: &mut MobLevel, tick: i64, break_test: Option<&str>) {
    if !level.facts.accumulates_inhabited || (break_test == Some("zombie_inhabited") && tick == 3) {
        return;
    }
    let players = level
        .players
        .iter()
        .map(|player| (player.position, player.spectator));
    for chunk in mc_bamboo_game::spawning_chunk_candidates(players, |_| true) {
        *level.inhabited.entry(chunk).or_default() += 1;
    }
}

/// 0 号玩家右键床头：走正式的 `use_item_on`，从 `Effect::SleepInBed` 读结果，
/// 名字和官方 `BedSleepingProblem` 一样，成功是 `OK`。
fn try_sleep(level: &mut MobLevel, ticks: &mut BlockTicks, case: &Case, head: BlockPos) -> String {
    use mc_bamboo_blocks::{
        BedProblem, Effect,
        context::{Actor, BlockHit},
    };

    let Some(player) = case.players.first() else {
        return String::new();
    };
    let position = Vec3::new(
        f64::from_bits(player.x as u64),
        f64::from_bits(player.y as u64),
        f64::from_bits(player.z as u64),
    );
    let creative = case.player_creative;
    let actor = Actor {
        uid: 0,
        uuid: ((1_u128 << 64) | 2).to_be_bytes(),
        position,
        yaw: 0.0,
        head_yaw: 0.0,
        pitch: 0.0,
        secondary_use: false,
        main_hand: mc_bamboo_data::items::AIR,
        off_hand: mc_bamboo_data::items::AIR,
        eye_height: f64::from(f32::from_bits(player.eye as u32)),
        block_interaction_range: if creative { 5.0 } else { 4.5 },
        may_build: true,
        prevents_block_drops: creative,
        can_use_game_master_blocks: false,
        text_filtering: false,
        respawn: None,
    };
    let hit = BlockHit {
        pos: head,
        face: mc_bamboo_core::Direction::Up,
        location: Vec3::new(
            f64::from(head.x) + 0.5,
            f64::from(head.y) + 0.5625,
            f64::from(head.z) + 0.5,
        ),
        inside: false,
    };
    let outcome = mc_bamboo_blocks::interact::use_item_on(
        level,
        ticks,
        &actor,
        mc_bamboo_core::Hand::Main,
        &hit,
    );
    for effect in &outcome.effects {
        if let Effect::SleepInBed { problem, .. } = effect {
            return match problem {
                None => "OK",
                Some(BedProblem::NotPossibleNow) => "NOT_POSSIBLE_NOW",
                Some(BedProblem::NotSafe) => "NOT_SAFE",
                Some(BedProblem::TooFarAway) => "TOO_FAR_AWAY",
                Some(BedProblem::Obstructed) => "OBSTRUCTED",
                Some(BedProblem::OtherProblem) => "OTHER_PROBLEM",
            }
            .to_owned();
        }
    }
    "NO_SLEEP".to_owned()
}

fn set_zombie_clock(level: &mut MobLevel, case: &Case, tick: i64, break_test: Option<&str>) {
    if case.clock_start < 0 {
        return;
    }
    let mut clock = case.clock_start + tick;
    if break_test == Some("zombie_clock") {
        // 改坏确认：时钟慢半天，白天的场景变成夜里。
        clock += 12_000;
    }
    let rain = f32::from_bits(case.rain as u32);
    level.facts.clock = clock;
    level.facts.raining = rain > 0.2;
    level.facts.sky_darken = mc_bamboo_blocks::sky::sky_darken(clock, rain, 0.0);
    level.facts.bright_outside = level.facts.sky_darken < 4;
    level.facts.monsters_burn = mc_bamboo_blocks::sky::monsters_burn(clock);
}

/// 官方 `zombieStepJson` 取的是 `mob.getNavigation().getPath()`，控制载具的骑手
/// 这个 getter 会转到载具的导航；Bamboo 的 `step_of` 默认用自己那份。这里照 getter
/// 的语义改写，才不会把「载具的路径」误报成「骑手没有路径」。
///
/// Official `zombieStepJson` reads `mob.getNavigation().getPath()`, which delegates
/// to the vehicle for a controlling rider; Bamboo's `step_of` uses its own field.
fn shown_path(level: &MobLevel, entity: &Entity, mob: &Mob) -> Option<Vec<i32>> {
    let path = |m: &Mob| {
        m.navigation.path.as_ref().map(|path| {
            let mut values = vec![path.next_node_index as i32];
            for node in &path.nodes {
                values.extend([node.x, node.y, node.z]);
            }
            values
        })
    };
    // `Entity.getControlledVehicle()`：载具的 `getControllingPassenger()` 必须是自己。
    let Some(vehicle_uid) = entity.vehicle else {
        return path(mob);
    };
    let Some(vehicle) = level.entities.get(vehicle_uid) else {
        return path(mob);
    };
    let Some(vm) = vehicle.kind.mob() else {
        return path(mob);
    };
    // `#non_controlling_rider`（建模范围内是史莱姆和硫磺方块怪）不借载具导航，
    // path 也就不能转交到载具；和 `riding::controls_vehicle` 保持同一判据。
    // A #non_controlling_rider (slime and sulfur cube among modelled mobs) does
    // not borrow the vehicle navigation, so its path must not delegate either;
    // keep this in step with riding::controls_vehicle.
    if vm.no_ai
        || vehicle.passengers.first().copied() != Some(entity.id)
        || matches!(
            mob.mob_type,
            mc_bamboo_blocks::entity::mob::MobType::Slime
                | mc_bamboo_blocks::entity::mob::MobType::MagmaCube
                | mc_bamboo_blocks::entity::mob::MobType::SulfurCube
        )
    {
        return path(mob);
    }
    path(vm)
}

fn snapshot(level: &MobLevel, ids: &[i32]) -> Vec<Option<CowStep>> {
    let lr = level.random.source().seed();
    let bh = block_hash(level);
    ids.iter()
        .map(|&id| {
            level.entities.get(id).and_then(|entity| {
                step_of(&entity, lr).map(|mut step| {
                    if let Some(mob) = entity.kind.mob() {
                        step.path = shown_path(level, &entity, mob);
                    }
                    step.bh = bh;
                    // 官方 `ServerLevel.getCurrentDifficultyAt(mob.blockPosition())`：
                    // 时钟、该区块的 `InhabitedTime`、月相。只在 `InhabitedTime`
                    // 场景逐刻比；其余场景官方不写 `ed`，Bamboo 也填 0。
                    step.ed = if level.facts.accumulates_inhabited {
                        let chunk = ChunkPos::containing(entity.position.x, entity.position.z);
                        mc_bamboo_blocks::sky::effective_difficulty(
                            level.facts.difficulty,
                            level.facts.clock,
                            level.inhabited_time(chunk),
                            mc_bamboo_blocks::sky::moon_brightness(level.facts.clock),
                        )
                        .to_bits() as i32
                    } else {
                        0
                    };
                    // `Frog.getTongueTarget()`：目标已经不在世界里时是空的。
                    // `Frog.getTongueTarget()` is empty once the target has left the world.
                    let frog = entity.kind.mob().is_some_and(|mob| {
                        mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Frog
                    });
                    if frog
                        && step.goat >> 4 != 0
                        && level.entities.get((step.goat >> 4) - 1).is_none()
                    {
                        step.goat &= 15;
                    }
                    step.brain = brain::dump(level, &entity);
                    if level.facts.compare_equipment
                        && let Some(mob) = entity.kind.mob()
                    {
                        step.equip = Some(equip_state(mob));
                    }
                    step
                })
            })
        })
        .collect()
}

/// 和 Java 一侧 `equipState` 同一个格式：主手、副手、脚、腿、胸、头各一段
/// `物品ID x 数量 : 掉落几率位`，最后是 `persistenceRequired`。
///
/// The format of the Java `equipState`: main hand, off hand, feet, legs, chest and head
/// as `item x count : drop-chance bits`, then `persistenceRequired`.
fn equip_state(mob: &Mob) -> String {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    let mut out = String::new();
    for slot in [
        EquipmentSlot::MainHand,
        EquipmentSlot::OffHand,
        EquipmentSlot::Feet,
        EquipmentSlot::Legs,
        EquipmentSlot::Chest,
        EquipmentSlot::Head,
    ] {
        let stack = mob.equipment.get(slot);
        let (item, count) = if stack.is_empty() {
            (0, 0)
        } else {
            (stack.item, stack.count)
        };
        out.push_str(&format!(
            "{item}x{count}:{}|",
            mob.equipment.drop_chance(slot).to_bits() as i32
        ));
    }
    out.push(if mob.persistence_required { 'p' } else { '-' });
    out
}

/// 睡觉脚本：入睡那一刻起 0 号玩家睡着、计数 0（玩家不 tick），醒来那一刻起醒着、计数 100。
///
/// The sleep script: from the start tick player 0 is asleep with a zero counter (players
/// do not tick); from the wake tick on, awake with a counter of 100.
fn script_sleep(level: &mut MobLevel, case: &Case, tick: i32, break_test: Option<&str>) {
    let (Some([start, wake, ..]), Some(player)) = (case.sleep_script, case.players.first()) else {
        return;
    };
    // 改坏确认 `cat_gift_timer`：醒来的计数少一，清晨礼物永远不抽。
    // Break check `cat_gift_timer`: one short on the wake counter, so no gift is rolled.
    let woken = if break_test == Some("cat_gift_timer") {
        99
    } else {
        100
    };
    level.facts.player_sleep = if tick >= wake {
        Some((player.id, false, woken))
    } else if tick >= start {
        Some((player.id, true, 0))
    } else {
        None
    };
}

/// 和 Java 一侧 `blockHash` 同一个算法：非空气格子按 (x, y, z) 排序后做 FNV-1a。
fn block_hash(level: &MobLevel) -> i64 {
    let mut cells: Vec<[i64; 4]> = level
        .blocks
        .iter()
        .filter(|(_, state)| !state.is_air())
        .map(|(pos, state)| {
            [
                i64::from(pos.x),
                i64::from(pos.y),
                i64::from(pos.z),
                i64::from(state.0),
            ]
        })
        .collect();
    cells.sort_unstable();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64 as i64;
    for cell in cells {
        for value in cell {
            hash = (hash ^ value).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// 史莱姆场景里 `Player.aiStep` 的 `touch(entity)`：玩家活着时，包围盒外扩 (1, 0.5, 1) 碰到的
/// 史莱姆各调一次 `playerTouch`。玩家的包围盒是站立的 0.6 × 1.8。
///
/// `touch(entity)` from `Player.aiStep` for slime scenes: a living player calls `playerTouch`
/// on each slime within its box inflated by (1, 0.5, 1). The player box is the standing
/// 0.6 × 1.8.
fn touch_slimes(world: &mut World, ids: &[i32], players: &[PlayerSetup]) {
    for player in players {
        let feet = Vec3::new(
            f64::from_bits(player.x as u64),
            f64::from_bits(player.y as u64),
            f64::from_bits(player.z as u64),
        );
        let half = f64::from(0.6_f32) / 2.0;
        let reach = mc_bamboo_core::Aabb::new(
            feet.x - half,
            feet.y,
            feet.z - half,
            feet.x + half,
            feet.y + f64::from(1.8_f32),
            feet.z + half,
        )
        .inflate(1.0, 0.5, 1.0);
        for &id in ids {
            let touching = world
                .entity(id)
                .is_some_and(|entity| !entity.removed && entity.bounding_box().intersects(reach));
            if touching {
                mc_bamboo_blocks::entity::mob::slime::player_touch(world, id, player.id);
            }
        }
    }
}

/// 这一刻新生成的小史莱姆：记下和官方一侧同样的六个数，然后丢掉，不让它们继续 tick。
///
/// The slimes spawned this tick: record the same six numbers as the vanilla side, then
/// discard them so they never tick.
fn take_cube_splits(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) -> Vec<[i64; 6]> {
    let mut out = Vec::new();
    let mut world = World::new(level, ticks);
    for public in spawned {
        let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
            continue;
        };
        if !mob.mob_type.is_slime_like() {
            continue;
        }
        out.push([
            public.position.x.to_bits() as i64,
            public.position.y.to_bits() as i64,
            public.position.z.to_bits() as i64,
            i64::from(public.yaw.to_bits() as i32),
            i64::from(mob.cube_size),
            i64::from(mob.health.to_bits() as i32),
        ]);
        world.with_entity_mut(public.uid, &mut |entity| entity.discard());
    }
    out
}

fn step_of(entity: &Entity, lr: i64) -> Option<CowStep> {
    let EntityKind::Mob(mob) = &entity.kind else {
        return None;
    };
    Some(step_of_mob(entity, mob, lr))
}

/// 解析 Java `UUID.toString()` 的 8-4-4-4-12 位十六进制。
fn parse_uuid(text: &str) -> Option<[u8; 16]> {
    let mut hex = String::with_capacity(32);
    for part in text.split('-') {
        hex.push_str(part);
    }
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Java `UUID.toString()`：8-4-4-4-12 位小写十六进制。
fn uuid_text(bytes: &[u8; 16]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn is_wolf(mob: &Mob) -> bool {
    mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Wolf
}

fn step_of_mob(entity: &Entity, mob: &Mob, lr: i64) -> CowStep {
    let path = mob.navigation.path.as_ref().map(|path| {
        let mut values = vec![path.next_node_index as i32];
        for node in &path.nodes {
            values.extend([node.x, node.y, node.z]);
        }
        values
    });
    CowStep {
        species: mob.mob_type.entity_type(),
        inheritance: mob.mob_type.is_equine().then(|| equine::state(entity)),
        chest_slots: mob
            .equine
            .as_ref()
            .filter(|state| state.chested)
            .map_or(0, |state| state.chest_items.len()),
        x: entity.position.x.to_bits() as i64,
        y: entity.position.y.to_bits() as i64,
        z: entity.position.z.to_bits() as i64,
        dx: entity.delta.x.to_bits() as i64,
        dy: entity.delta.y.to_bits() as i64,
        dz: entity.delta.z.to_bits() as i64,
        yr: entity.y_rot.to_bits() as i32,
        xr: mob.x_rot.to_bits() as i32,
        hr: mob.y_head_rot.to_bits() as i32,
        br: mob.y_body_rot.to_bits() as i32,
        hp: mob.health.to_bits() as i32,
        g: entity.on_ground,
        rm: entity.removed,
        w: entity.in_water,
        swimming: mob.swimming,
        fd: entity.fall_distance.to_bits() as i64,
        nat: mob.no_action_time,
        ht: mob.hurt_time,
        dt: mob.death_time,
        fire: entity.remaining_fire_ticks,
        air: mob.air_supply,
        seed: entity.random.state(),
        cd: mc_bamboo_blocks::durability::damage_of(
            mob.equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Chest),
        )
        .unwrap_or(0),
        age: if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Tadpole {
            // 蝌蚪：自己的年龄，锁住时再加 `1 << 20`。
            // Tadpoles: their own age, plus `1 << 20` while locked.
            mob.tadpole_age + if mob.age_locked { 1 << 20 } else { 0 }
        } else {
            mob.age
        },
        love: mob.in_love,
        lh: mob.left_handed,
        fr: mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
            .to_bits() as i64,
        var: farm_variant(mob),
        snd: farm_sound(mob),
        uuid: uuid_text(&entity.uuid),
        lr,
        goals: mob.goals.running_names_of(mob).join(" "),
        path,
        target: if matches!(
            mob.mob_type,
            mc_bamboo_blocks::entity::mob::MobType::Breeze
                | mc_bamboo_blocks::entity::mob::MobType::Zoglin
                | mc_bamboo_blocks::entity::mob::MobType::Hoglin
        ) {
            mob.brain.as_ref().and_then(|brain| {
                brain
                    .memories
                    .entity(mc_bamboo_blocks::entity::mob::brain::memory::MemoryType::AttackTarget)
            })
        } else {
            mob.target
        }
        .unwrap_or(-1),
        // 僵尸式场景额外比较僵尸和马科的幼年标志；其他动物比较 age。
        // Zombie-style scenes compare the baby flag for zombies and equines; other animals use age.
        baby: (mob.mob_type.uses_baby_metadata() || mob.mob_type.is_equine()) && mob.is_baby(),
        aggr: if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Panda {
            mob.panda.is_aggressive()
        } else {
            mob.aggressive
        },
        caravan_head: mob.equine.as_ref().and_then(|e| e.caravan.head),
        doors: mob.can_break_doors,
        ph: 0,
        pht: 0,
        pcd: 0,
        bh: 0,
        rabbit_carrot_ticks: mob.rabbit.more_carrot_ticks,
        fox_flags: if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Fox {
            i32::from(mob.fox.flags)
        } else {
            0
        },
        fox_mouth: if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Fox {
            mob.equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
                .item
        } else {
            0
        },
        goat: goat_flags(mob),
        sniffer: if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Sniffer {
            mob.sniffer.state.id()
        } else {
            0
        },
        wolf_tame: if is_wolf(mob) {
            i32::from(mob.tame.flags)
        } else {
            0
        },
        wolf_sit: is_wolf(mob) && mob.tame.ordered_to_sit,
        wolf_owned: is_wolf(mob) && mob.tame.owner.is_some(),
        wolf_anger: if is_wolf(mob) {
            mob.wolf.anger_end_time
        } else {
            0
        },
        wolf_beg: is_wolf(mob) && mob.wolf.interested,
        wolf_collar: if is_wolf(mob) { mob.wolf.collar } else { 0 },
        wolf_max_hp: if is_wolf(mob) {
            let max = mob
                .attributes
                .value(mc_bamboo_data::registries::attribute::MAX_HEALTH);
            i64::from((max as f32).to_bits())
        } else {
            0
        },
        wolf_body_item: if is_wolf(mob) {
            mob.equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Body)
                .item
        } else {
            0
        },
        wolf_body_damage: if is_wolf(mob) {
            mc_bamboo_blocks::durability::damage_of(
                mob.equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Body),
            )
            .unwrap_or(0)
        } else {
            0
        },
        wolf_body_count: if is_wolf(mob) {
            mob.equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Body)
                .count
        } else {
            0
        },
        hd: {
            let head = mob
                .equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head);
            if head.is_empty() {
                -1
            } else {
                mc_bamboo_blocks::durability::damage_of(head).unwrap_or(0)
            }
        },
        hc: mob
            .equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
            .count
            .max(0),
        armor: mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::ARMOR)
            .to_bits() as i64,
        eq: mob
            .equine
            .as_ref()
            .map_or(0, |state| i32::from(state.flags())),
        tmp: mob.equine.as_ref().map_or(0, |state| state.temper),
        brain: String::new(),
        // 官方只对马科打印 `rider_count`，其它生物缺省是 0。
        // Vanilla prints `rider_count` only for equines; other mobs default to 0.
        rider_count: if mob.mob_type.is_equine() {
            entity.passengers.len()
        } else {
            0
        },
        owner: mob
            .equine
            .as_ref()
            .and_then(|state| state.owner.as_ref())
            .map(uuid_text),
        turtle_egg: i32::from(mob.turtle.has_egg),
        turtle_laying: i32::from(mob.turtle.laying_egg),
        turtle_lay_count: mob.turtle.lay_egg_counter,
        turtle_going_home: mob.turtle.going_home,
        turtle_home_x: mob.turtle.home_pos.x,
        turtle_home_y: mob.turtle.home_pos.y,
        turtle_home_z: mob.turtle.home_pos.z,
        equip: None,
        ed: 0,
    }
}

/// 山羊的四个标志位，和 Java 一侧 `zombieStepJson` 的 `goat` 一致。
///
/// The goat's four flag bits, matching `goat` in the Java `zombieStepJson`.
fn goat_flags(mob: &mc_bamboo_blocks::entity::mob::Mob) -> i32 {
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Frog {
        // 青蛙借这一列：姿势占低 4 位，舌头目标的实体 ID 加一放在高位。
        // Frogs borrow this column: the pose in the low four bits and the tongue
        // target's entity id plus one above them.
        use mc_bamboo_blocks::entity::mob::frog::Pose;
        let pose = match mob.frog.pose {
            Pose::Standing => 0,
            Pose::Croaking => 1,
            Pose::LongJumping => 2,
            Pose::UsingTongue => 3,
        };
        return pose | mob.frog.tongue_target.map_or(0, |uid| uid + 1) << 4;
    }
    if mob.mob_type != mc_bamboo_blocks::entity::mob::MobType::Goat {
        return 0;
    }
    let goat = mob.goat;
    i32::from(goat.screaming)
        | i32::from(goat.left_horn) << 1
        | i32::from(goat.right_horn) << 2
        | i32::from(goat.long_jumping) << 3
}

/// 对拍里的花纹列：羊是颜色加剪毛标记，鸡还带下蛋计时。
///
/// The oracle's variant column: colour and shear mark for sheep, plus the egg timer for chickens.
fn farm_variant(mob: &mc_bamboo_blocks::entity::mob::Mob) -> String {
    use mc_bamboo_blocks::entity::mob::{MobType, sheep};
    match mob.mob_type {
        // 史莱姆把自己的状态塞进这一列：大小、跳跃延迟、移动控制的目标角度、上一刻是否在地上。
        // Slimes pack their own state here: size, jump delay, the move control's target angle
        // and whether they were on the ground.
        MobType::Slime | MobType::MagmaCube => format!(
            "slime:{}:{}:{}:{}",
            mob.cube.size,
            mob.cube.jump_delay,
            mob.cube.move_y_rot.to_bits() as i32,
            mob.cube.was_on_ground
        ),
        MobType::Witch => {
            use mc_bamboo_data::registries::mob_effect;
            let duration = |effect| mob.effects.get(effect).map_or(0, |entry| entry.duration);
            format!(
                "witch:{}:{}:{}:{}:{}:{}",
                mob.witch_drinking,
                mob.witch.using_time,
                duration(mob_effect::FIRE_RESISTANCE),
                duration(mob_effect::INSTANT_HEALTH),
                duration(mob_effect::WATER_BREATHING),
                duration(mob_effect::SPEED)
            )
        }
        MobType::Pillager => pillager::state(mob),
        MobType::Evoker => format!(
            "evoker:{}:{}:{}",
            mob.spellcaster.spell_casting_tick_count,
            mob.spellcaster.current_spell.id(),
            mob.evoker
                .wololo_target
                .map_or_else(|| "-".to_owned(), |uid| uid.to_string()),
        ),
        MobType::Vex => format!(
            "vex:{}:{}:{}",
            mob.vex.charging, mob.vex.has_limited_life, mob.vex.limited_life_ticks,
        ),
        MobType::Illusioner => format!(
            "illusioner:{}:{}",
            mob.spellcaster.spell_casting_tick_count,
            mob.spellcaster.current_spell.id(),
        ),
        MobType::Ravager => format!(
            "ravager:{}:{}:{}:{}:{}:{}",
            mob.raider.wave,
            mc_bamboo_blocks::entity::mob::raider::is_captain(mob),
            mob.ravager.attack_tick,
            mob.ravager.stunned_tick,
            mob.ravager.roar_tick,
            // 移速实例：建了就是基础值的位，没建是 `-`。
            // The speed instance: the base bits once created, `-` before.
            mob.attributes
                .get(mc_bamboo_data::registries::attribute::MOVEMENT_SPEED)
                .filter(|speed| speed.instantiated)
                .map_or_else(
                    || "-".to_owned(),
                    |speed| format!("{:x}", speed.base.to_bits())
                )
        ),
        MobType::Vindicator => format!(
            "raider:{}:{}",
            mob.raider.wave,
            mc_bamboo_blocks::entity::mob::raider::is_captain(mob)
        ),
        MobType::Sheep => format!(
            "{}{}",
            sheep::color(mob).name(),
            if sheep::is_sheared(mob) {
                "|sheared"
            } else {
                ""
            }
        ),
        MobType::Chicken => format!(
            "{}|egg{}",
            mc_bamboo_blocks::entity::mob::farm_variant::coat_name(mob.mob_type, mob.variant),
            mob.egg_time
        ),
        MobType::Piglin | MobType::PiglinBrute => piglin::state(mob),
        // 僵尸猪灵：持久愤怒结束时刻、愤怒对象、第一声叫声倒数、叫同伴间隔、是否带生气加速。
        // Zombified piglins: anger end time, anger target, first angry sound countdown, alert
        // interval and the attack speed boost.
        MobType::ZombifiedPiglin => format!(
            "zp:{}|{}|{}|{}|{}",
            mob.anger.end_time,
            mob.anger
                .target
                .map_or_else(|| "-".to_owned(), |uuid| uuid_text(&uuid)),
            mob.zombified_piglin.play_first_anger_sound_in,
            mob.zombified_piglin.ticks_until_next_alert,
            u8::from(
                mob.attributes
                    .get(mc_bamboo_data::registries::attribute::MOVEMENT_SPEED)
                    .is_some_and(|speed| speed.modifier("minecraft:attacking").is_some())
            ),
        ),
        MobType::PolarBear => format!(
            "s{}|w{}|e{}|t{}",
            u8::from(mob.polar_bear.standing),
            mob.polar_bear.warning_sound_ticks,
            mob.anger.end_time,
            mob.anger
                .target
                .map_or_else(|| "-".to_owned(), |uuid| uuid_text(&uuid)),
        ),
        MobType::Mooshroom => format!(
            "{}{}",
            mob.mooshroom.type_name(),
            if mob.mooshroom.stew_effects.is_some() {
                "|stew"
            } else {
                ""
            }
        ),
        MobType::Panda => format!(
            "g{}/{}|u{}|n{}|e{}|f{}|look{}",
            mob.panda.main_gene.id(),
            mob.panda.hidden_gene.id(),
            mob.panda.unhappy_counter,
            mob.panda.sneeze_counter,
            mob.panda.eat_counter,
            mob.panda.flags,
            mob.goals
                .goals
                .iter()
                .find_map(|g| match g.goal {
                    mc_bamboo_blocks::entity::mob::goals::Goal::LookAtPlayer {
                        look_time, ..
                    } if g.running => Some(look_time),
                    _ => None,
                })
                .unwrap_or(-1),
        ),
        MobType::Ocelot => format!(
            "t{}|c{}|s{}",
            u8::from(mob.ocelot.trusting),
            u8::from(mob.ocelot.crouching),
            u8::from(mob.sprinting),
        ),
        MobType::Cat => format!(
            "t{}|o{}|p{}|l{}|r{}|c{}|v{}|cr{}|s{}|u{}",
            u8::from(mob.tame.is_tame()),
            u8::from(mob.tame.ordered_to_sit),
            u8::from(mob.tame.in_sitting_pose()),
            u8::from(mob.cat.lying),
            u8::from(mob.cat.relax_state_one),
            mob.cat.collar,
            mob.cat.variant_name(),
            u8::from(mob.cat.crouching),
            u8::from(mob.sprinting),
            mob.tame
                .owner
                .map_or_else(|| "-".to_owned(), |uuid| uuid_text(&uuid)),
        ),
        // 美西螈：花色、装死、桶装。
        // Axolotls: variant, playing dead and from-bucket.
        MobType::Axolotl => format!(
            "axolotl:{}|{}|{}",
            mob.axolotl.variant,
            u8::from(mob.axolotl.playing_dead),
            u8::from(mob.axolotl.from_bucket),
        ),
        MobType::Armadillo => format!(
            "armadillo:{}|{}|{}",
            mob.armadillo.state.name(),
            mob.armadillo.in_state_ticks,
            mob.armadillo.scute_time,
        ),
        MobType::Camel | MobType::CamelHusk => format!(
            "camel:{}|{}",
            mob.camel.pose == mc_bamboo_blocks::entity::mob::camel::Pose::Sitting,
            mob.camel.last_pose_change_tick,
        ),
        // 鹦鹉螺：驯服。 / Nautiluses: tamed.
        MobType::Cod | MobType::Salmon | MobType::TropicalFish => format!(
            "school:{}|{}|{}",
            mob.fish.variant,
            mob.fish.school_size,
            mob.fish.leader.unwrap_or(-1)
        ),
        MobType::Pufferfish => format!("puff:{}", mob.fish.puff_state),
        MobType::Nautilus | MobType::ZombieNautilus => format!(
            "nautilus:{}|{}",
            u8::from(mob.tame.is_tame()),
            mob.tame.owner.as_ref().map(uuid_text).unwrap_or_default()
        ),
        MobType::Parrot => format!(
            "t{}|o{}|s{}|v{}|r{}",
            u8::from(mob.tame.is_tame()),
            u8::from(mob.tame.ordered_to_sit),
            u8::from(mob.tame.in_sitting_pose()),
            mob.parrot.variant,
            mob.parrot.ride_cooldown,
        ),
        MobType::Creeper => mc_bamboo_blocks::entity::mob::creeper::describe(mob),
        MobType::Enderman => mob.describe_enderman(),
        MobType::Spider | MobType::CaveSpider => {
            mc_bamboo_blocks::entity::mob::spider::describe(mob)
        }
        // 炽足兽：发抖、加速总时长、有没有上鞍、移速（带发抖修饰符）的原始位。
        // Striders: shivering, the boost duration, saddled, and the speed (with the
        // shivering modifier) as raw bits.
        MobType::Strider => format!(
            "strider:{}|{}|{}|{}",
            u8::from(mob.strider_suffocating),
            mob.pig_steering.boost_time_total,
            u8::from(mc_bamboo_blocks::entity::mob::strider::is_saddled(mob)),
            mob.attributes
                .value(mc_bamboo_data::registries::attribute::MOVEMENT_SPEED)
                .to_bits() as i64,
        ),
        _ => mc_bamboo_blocks::entity::mob::farm_variant::coat_name(mob.mob_type, mob.variant)
            .into_owned(),
    }
}

/// 刷怪对拍的花色 / 羊毛颜色和叫声；鸡不带下蛋计时（官方取自没播种的实体随机源），
/// 不是农场动物时为 `None`。和 `MobOracle.spawnVariants` 对应。
///
/// The spawn oracles' variant or wool colour and sound; chickens omit the egg timer
/// (vanilla draws it from an unseeded entity random), and other mobs give `None`.
/// Mirrors `MobOracle.spawnVariants`.
fn spawn_variants(mob: &mc_bamboo_blocks::entity::mob::Mob) -> Option<[String; 2]> {
    use mc_bamboo_blocks::entity::mob::MobType;
    if mob.mob_type == MobType::Frog {
        // 青蛙：品种和 `FrogAi.initMemories` 抽的长跳冷却。
        // Frogs: the variant and the long-jump cooldown `FrogAi.initMemories` drew.
        let cooldown = mob
            .brain
            .as_deref()
            .and_then(|brain| {
                brain.memories.int(
                    mc_bamboo_blocks::entity::mob::brain::memory::MemoryType::LongJumpCooldownTicks,
                )
            })
            .unwrap_or(-1);
        return Some([
            mc_bamboo_blocks::entity::mob::frog::variant_key(mob.frog.variant).into_owned(),
            cooldown.to_string(),
        ]);
    }
    let variant = match mob.mob_type {
        MobType::Chicken => {
            mc_bamboo_blocks::entity::mob::farm_variant::coat_name(mob.mob_type, mob.variant)
                .into_owned()
        }
        MobType::Cow | MobType::Pig | MobType::Sheep => farm_variant(mob),
        _ => return None,
    };
    Some([variant, farm_sound(mob)])
}

/// 对拍里的叫声列。
///
/// The oracle's sound variant column.
fn farm_sound(mob: &mc_bamboo_blocks::entity::mob::Mob) -> String {
    use mc_bamboo_blocks::entity::mob::MobType;
    match mob.mob_type {
        MobType::Pig | MobType::Chicken => {
            let id = mc_bamboo_blocks::entity::mob::farm_variant::sound_of(mob);
            mc_bamboo_blocks::entity::mob::farm_variant::sound_name(mob.mob_type, id).into_owned()
        }
        MobType::Cat => mob.cat.sound_variant_name().into_owned(),
        MobType::Parrot | MobType::Strider | MobType::Nautilus | MobType::ZombieNautilus => {
            String::new()
        }
        MobType::Sheep
        | MobType::Mooshroom
        | MobType::PolarBear
        | MobType::Panda
        | MobType::Ocelot => String::new(),
        _ => mc_bamboo_blocks::entity::mob::farm_variant::sound_name(
            mc_bamboo_blocks::entity::mob::MobType::Cow,
            mob.sound_variant,
        )
        .into_owned(),
    }
}

/// 和游戏层一样给羊 / 鸡的实体谓词补组件（`interaction/level/farm_loot.rs`）。
///
/// Adds the sheep and chicken predicate fields, as the game layer does.
fn describe_farm_animal(
    view: &mut mc_bamboo_loot::EntityView,
    kind: mc_bamboo_blocks::entity::mob::MobType,
    wool: u8,
    variant: Option<i32>,
) {
    use mc_bamboo_blocks::entity::mob::MobType;
    match (kind, variant) {
        (MobType::Sheep, _) => {
            let color = mc_bamboo_core::sign::DyeColor::from_id(i32::from(wool & 15));
            view.is_sheep = true;
            view.sheep_sheared = wool & 16 != 0;
            view.components.insert(
                "minecraft:sheep/color".to_owned(),
                serde_json::Value::String(color.name().to_owned()),
            );
        }
        (MobType::Mooshroom, _) => {
            let name = if wool == 0 { "red" } else { "brown" };
            view.components.insert(
                "minecraft:mooshroom/variant".to_owned(),
                serde_json::Value::String(name.to_owned()),
            );
        }
        (MobType::Chicken, Some(variant)) => {
            view.components.insert(
                "minecraft:chicken/variant".to_owned(),
                serde_json::Value::String(
                    mc_bamboo_blocks::entity::mob::farm_variant::coat_name(kind, variant)
                        .into_owned(),
                ),
            );
        }
        _ => {}
    }
}

impl Report {
    /// 熊猫基因遗传：三方随机源的取数顺序和结果。
    ///
    /// Panda gene inheritance: the draw order over the three random sources and the result.
    fn replay_panda_genes(&mut self, case: &PandaGenesCase) {
        use mc_bamboo_blocks::entity::mob::{MobType, panda};
        self.cases += 1;
        let mut father = JavaRandom::new(case.father_seed);
        let mut mother = JavaRandom::new(case.mother_seed);
        let mut baby = Entity::by_mob_type(MobType::Panda, Vec3::default());
        baby.random = JavaRandom::new(case.baby_seed);
        let genes = panda::offspring_genes(
            &mut baby,
            &mut father,
            (
                panda::Gene::from_id(i32::from(case.father_main)),
                panda::Gene::from_id(i32::from(case.father_hidden)),
            ),
            &mut mother,
            (
                panda::Gene::from_id(i32::from(case.mother_main)),
                panda::Gene::from_id(i32::from(case.mother_hidden)),
            ),
        );
        let actual = (
            genes.0.id() as u8,
            genes.1.id() as u8,
            father.state(),
            mother.state(),
            baby.random.state(),
        );
        let expected = (
            case.baby_main,
            case.baby_hidden,
            case.father_after,
            case.mother_after,
            case.baby_after,
        );
        if actual != expected {
            self.mismatch(format!(
                "panda genes father {}/{} mother {}/{}: official {expected:?}, bamboo {actual:?}",
                case.father_main, case.father_hidden, case.mother_main, case.mother_hidden
            ));
        }
    }
}

/// 游戏事件对拍的一行：`名字@x,y,z|来源实体 ID|受影响状态 ID`，没有的写 -1，和 Java 一侧
/// `FakeLevel.gameEventSources` 的写法一样。
///
/// One game event oracle line: `name@x,y,z|source entity id|affected state id`, -1 when
/// absent, written like `FakeLevel.gameEventSources` on the Java side.
pub(super) fn game_event_line(
    event: mc_bamboo_blocks::game_event::GameEvent,
    at: Vec3,
    context: &mc_bamboo_blocks::game_event::dispatch::EventContext,
) -> String {
    format!(
        "{}@{},{},{}|{}|{}",
        event.full_name(),
        egg::SpawnEggDataCase::java_double(at.x),
        egg::SpawnEggDataCase::java_double(at.y),
        egg::SpawnEggDataCase::java_double(at.z),
        context.source_entity.unwrap_or(-1),
        context
            .affected_state
            .map_or(-1, |state| i64::from(state.0))
    )
}

#[test]
fn behavior_matrix_covers_every_mob_once() {
    use mc_bamboo_blocks::entity::mob::MobType;
    use std::collections::BTreeSet;

    let mut missing: BTreeSet<_> = MobType::ALL
        .iter()
        .map(|kind| kind.name().trim_start_matches("minecraft:"))
        .collect();
    for row in include_str!("../../../docs/mob-behavior-coverage.md")
        .lines()
        .filter(|row| row.starts_with("| `"))
    {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        let name = cells[0].trim_matches('`');
        assert!(missing.remove(name), "duplicate or unknown {name}");
        assert_eq!(cells.len(), 11, "{name}");
        for cell in &cells[1..] {
            let sample = cell.strip_prefix("单 ").unwrap_or(cell);
            assert!(
                matches!(*cell, "缺" | "—")
                    || (sample.starts_with('`') && sample.ends_with('`') && sample.len() > 2),
                "{name}: {cell}"
            );
        }
    }
    assert!(missing.is_empty(), "missing {missing:?}");
}

#[test]
fn behavior_matrix_statistics_match_cells() {
    let doc = include_str!("../../../docs/mob-behavior-coverage.md");
    let header = doc
        .lines()
        .find(|line| line.starts_with("| 类型 |"))
        .unwrap();
    let mut total = [0; 4];
    let labels = header.trim_matches('|').split('|').skip(1).map(str::trim);
    for (index, label) in labels.enumerate() {
        let mut counts = [0; 4];
        for row in doc.lines().filter(|line| line.starts_with("| `")) {
            let cell = row.split('|').nth(index + 2).unwrap().trim();
            let column = match cell {
                "—" => 3,
                "缺" => 2,
                _ if cell.starts_with("单 ") => 1,
                _ => 0,
            };
            counts[column] += 1;
            total[column] += 1;
        }
        let [full, single, missing, absent] = counts;
        let expected = format!("| {label} | {full} | {single} | {missing} | {absent} |");
        assert!(doc.lines().any(|line| line == expected), "{expected}");
    }
    let [full, single, missing, absent] = total;
    let expected = format!("| 合计 | {full} | {single} | {missing} | {absent} |");
    assert!(doc.lines().any(|line| line == expected), "{expected}");
}

#[test]
fn behavior_matrix_names_match_registered_scenes() {
    use std::collections::BTreeSet;

    let output = crate::official_program("java", crate::MOB_ORACLE_SOURCE)
        .expect("prepare scene list")
        .arg("--list-behaviors")
        .output()
        .expect("list behavior scenes");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let names = String::from_utf8(output.stdout).expect("UTF-8 scene names");
    let registered: BTreeSet<_> = names.lines().collect();
    let mut missing = BTreeSet::new();
    // 矩阵跳过实体名，边界说明表只取第二列。
    // Skip the type column and use only the scene column in the examples table.
    for row in include_str!("../../../docs/mob-behavior-coverage.md")
        .lines()
        .filter(|row| row.starts_with("| "))
    {
        let columns = if row.starts_with("| `") { 10 } else { 1 };
        for cell in row.split('|').skip(2).take(columns) {
            for prefix in cell.split('`').skip(1).step_by(2) {
                if !registered
                    .range(prefix..)
                    .next()
                    .is_some_and(|name| name.starts_with(prefix))
                {
                    missing.insert(prefix);
                }
            }
        }
    }
    let village = include_str!("../../../docs/village-world-coverage.md");
    let (mut ticks, mut events) = (0, 0);
    for row in village.lines().filter(|row| row.starts_with("| ")).skip(1) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 7, "{row}");
        match cells[3] {
            "逐刻" => ticks += 1,
            "逐事件" => events += 1,
            _ => panic!("missing village coverage: {row}"),
        }
        for entry in cells[4].split('、') {
            let name = entry
                .strip_prefix('`')
                .and_then(|s| s.strip_suffix('`'))
                .expect("quoted scene");
            if !matches!(name, crate::TRADE_COMMAND | crate::POI_COMMAND)
                && !registered.contains(name)
            {
                missing.insert(name);
            }
        }
    }
    assert!(village.contains(&format!(
        "共 {} 项，逐刻 {ticks} 项，逐事件 {events} 项。",
        ticks + events
    )));
    assert!(
        missing.is_empty(),
        "unregistered scene prefixes: {missing:?}"
    );
}
