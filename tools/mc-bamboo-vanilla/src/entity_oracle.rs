//! 用官方实体 tick 对照 Bamboo 的下落方块、点燃的 TNT 和地上的物品。
//!
//! `EntityOracle.java` 在假世界里跑官方实体，每 tick 记下位置、速度、是否落地、方块状态和世界里的方块。
//! 物品还记下堆叠、年龄、拾取延迟和生命。这里用同一个种子重放，浮点按原始位比较。
//!
//! Compares Bamboo with official falling-block, primed-TNT and ground-item ticks.
//! `EntityOracle.java` records position, velocity, grounding, block state and the world blocks
//! every tick. Items also record the stack, age, pickup delay and health. This replays the same
//! seeds and compares the floats by their raw bits.

use std::{
    collections::{BTreeSet, HashMap},
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockEvents, BlockState, BlockTicks, Container, EntityStore, EntityTables,
    HopperEntity, Level, LevelRandom, LevelTables, ShulkerBoxEntity, Slots, World,
    archive::create_block_entity,
    entity::{
        Entities, Entity, EntityKind, FIRST_ENTITY_ID as FIRST_ITEM_ID, JavaRandom, can_pick_up,
        take_stack,
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_data::{BlockAncestor, version};
use mc_bamboo_game::receive_like_player;
use mc_bamboo_loot::{BlockDropParams, LevelView, LootStack, RandomSequences, block_drops};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentPatch, cursor::write_list, stack::ItemStackTemplate},
    item::ItemStack,
};
use serde::Deserialize;

use crate::oracle::collect_log;

mod block_push;
mod contact;
mod decor;
mod removal;

const MIN_Y: i32 = -64;
const MAX_Y: i32 = 319;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Line {
    Header(Header),
    Contact(contact::Case),
    Case(Box<Case>),
    End(End),
    BoatFacts(Box<BoatFacts>),
    CommandMinecart(CommandMinecart),
    SpawnerMinecart(Box<SpawnerMinecart>),
    NamedVehicle(Box<NamedVehicle>),
    DispenserBoat(DispenserBoat),
    FallingBlockData(Box<FallingBlockData>),
    SaveRoundTrip(Box<SaveRoundTrip>),
    Decor(Box<decor::DecorCase>),
    PearlLogout {
        name: String,
        operations: Vec<i32>,
        saved: Vec<i32>,
        steps: Vec<Vec<String>>,
    },
    RemovalKinds {
        kinds: Vec<(String, bool, bool)>,
    },
    Removal {
        name: String,
        reason: String,
        steps: Vec<Vec<String>>,
    },
    TrackingStream {
        name: String,
        steps: Vec<Vec<String>>,
    },
    PistonTracking {
        reentered: bool,
        packets: Vec<String>,
    },
    NetherSand {
        name: String,
        state: u32,
        copies: usize,
        drops: usize,
        body: Vec<i64>,
        packets: Vec<String>,
    },
    FallingPortal {
        state: u32,
        copies: usize,
        packets: Vec<String>,
    },
    FallingBlockTracking {
        packets: Vec<String>,
    },
    TickBoundary {
        name: String,
        steps: Vec<BoundaryStep>,
    },
    MergeTracking {
        orb: bool,
        steps: Vec<MergeStep>,
    },
    CushionScene(Box<decor::CushionScene>),
    BlockPush(Box<block_push::PushCase>),
    SwingTiming {
        input: [i32; 4],
        started: [bool; 11],
    },
    ItemTickOrder {
        reentered: bool,
        before: [i32; 2],
        order: Vec<i32>,
        stacks: [i32; 2],
    },
    PassengerTicks {
        missing: i32,
        ticks: [i32; 3],
        chunks: [i32; 3],
    },
    PushOrder {
        #[serde(default)]
        reentered: bool,
        feet: Vec<[f64; 3]>,
        order: Vec<usize>,
    },
}

#[derive(Debug, Deserialize)]
struct BoundaryStep {
    y: i64,
    reach: bool,
    packets: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MergeStep {
    counts: [i32; 2],
    immediate: Vec<String>,
    sync: Vec<String>,
}

/// 官方实体 `save` 的 NBT 和 `load` 再 `save` 的 NBT；Bamboo 读第一份再写，逐键比较。
///
/// A vanilla entity's `save` NBT and its `load`-then-`save` NBT; Bamboo reads the first and
/// writes it back, compared key by key.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveRoundTrip {
    name: String,
    nbt: String,
    reloaded: String,
}

/// 带 `TileEntityData` 的下落方块（照 `/summon` 读出来）落地以后：放下的方块状态、
/// 新方块实体 `saveWithFullMetadata` 的 SNBT，以及下落方块有没有消失。
///
/// A falling block with `TileEntityData` (loaded the way `/summon` does) after landing:
/// the placed state, the SNBT of the new block entity's `saveWithFullMetadata`, and
/// whether the falling block is gone.
#[derive(Debug, Deserialize)]
struct FallingBlockData {
    name: String,
    summon: String,
    land: [i32; 3],
    state: u32,
    removed: bool,
    nbt: Option<String>,
    blocks: Vec<[i32; 4]>,
}

/// 官方 `BoatDispenseItemBehavior` 生成的一艘船：类型、精确位置、朝向、名字和存档 NBT。
///
/// The boat spawned by vanilla `BoatDispenseItemBehavior`: type, exact position,
/// facing, name and full save NBT.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DispenserBoat {
    entity_type: i32,
    x: u64,
    y: u64,
    z: u64,
    yaw: u32,
    left: i32,
    name: String,
    nbt: String,
}

#[derive(Debug, Deserialize)]
struct CommandMinecart {
    track: bool,
    command: String,
    steps: Vec<CommandMinecartStep>,
}

#[derive(Debug, Deserialize)]
struct CommandMinecartStep {
    follower: i64,
    nbt: String,
    signal: i32,
    chat: Vec<[String; 2]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnerMinecart {
    before: String,
    after: String,
    mobs: Vec<[i64; 4]>,
    blocks: Vec<[i32; 4]>,
    seed: i64,
    level_events: Vec<[i32; 5]>,
    cart_events: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamedVehicle {
    item: i32,
    name: String,
    title: String,
    placed: String,
    visible: String,
    reloaded: String,
    metadata_name: String,
    metadata_visible: bool,
    drops: Vec<(i32, Option<String>)>,
}

/// 船第二期的静态事实：菜单标题、重叠容器随机抽、生物乘客落位、运输船整棵
/// NBT 的官方 `saveWithoutId` → `load` → 再保存。
///
/// Boat facts: the menu title, the random overlap pick, a mob passenger's
/// landing and the chest boat's official save/load/save NBT.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoatFacts {
    title: String,
    entity_type: i32,
    seed_before: i64,
    seed_after: i64,
    selected_item: i32,
    land_x: i64,
    land_y: i64,
    land_z: i64,
    nbt: String,
    reloaded: String,
}

#[derive(Debug, Deserialize)]
struct Header {
    version: String,
    protocol: i32,
}

#[derive(Debug, Deserialize)]
struct MinecartAnimal {
    #[serde(rename = "type")]
    entity_type: i32,
    x: f64,
    z: f64,
}

/// 下落方块题里被砸的那头生物。`head` 是头上物品的注册表 ID，-1 表示空着。
///
/// The mob a falling-block case drops onto. `head` is the registry id of the head
/// item, -1 when empty.
#[derive(Debug, Deserialize)]
struct FallingTarget {
    #[serde(rename = "type")]
    entity_type: i32,
    x: f64,
    y: f64,
    z: f64,
    head: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    kind: String,
    state: i32,
    x: i32,
    y: i32,
    z: i32,
    level_seed: i64,
    entity_seed: i64,
    hurts: Option<[f32; 2]>,
    fuse: Option<i32>,
    /// `entity_drops` 规则。旧的题不写这一项，按官方默认的真。
    ///
    /// The `entity_drops` rule. Older cases omit it and use the vanilla default of true.
    #[serde(default = "enabled_rule")]
    entity_drops: bool,
    /// 新题才写这一项：要不要把下落方块掉出来的物品也纳入比较。
    ///
    /// Only newer cases set this: whether items dropped by falling blocks are compared.
    #[serde(default)]
    compare_drops: bool,
    /// `FallingBlockEntity.time` 的初值，只有跑 600 刻超时的题才写。
    ///
    /// Initial `FallingBlockEntity.time`; only the timeout cases set it.
    #[serde(default)]
    start_time: i32,
    /// 官方掉出物品时用的第一个实体 ID。旧题不写这一项，用默认的非玩家起点。
    ///
    /// First entity id vanilla used for the dropped item. Older cases use the default.
    #[serde(default = "first_entity_id")]
    first_entity_id: i32,
    blocks: Vec<[i32; 4]>,
    #[serde(default)]
    steps: Vec<Step>,
    /// `ExperienceOrb.playerTouch` 的题目；普通实体题不写这些字段。
    ///
    /// `ExperienceOrb.playerTouch` cases; regular entity cases omit them.
    #[serde(default)]
    orb_value: i32,
    #[serde(default)]
    orb_count: i32,
    #[serde(default)]
    orb_delay: i32,
    #[serde(default)]
    orb_damage: i32,
    #[serde(default)]
    orb_mending: bool,
    #[serde(default)]
    orb_level: i32,
    #[serde(default)]
    orb_progress: i32,
    #[serde(default)]
    orb_total: i32,
    #[serde(default)]
    orb_seed: i64,
    #[serde(default)]
    orb_spectator: bool,
    #[serde(default)]
    orb_steps: Vec<[i32; 9]>,
    /// 收纳袋被毁题里的 `[物品, 数量, ...]`，用来造初始 `bundle_contents`。
    #[serde(default)]
    bundle_contents: Vec<i32>,
    /// 物品场景才有。下落方块和 TNT 的题不写这些字段。
    ///
    /// Present on item scenes. Falling-block and TNT cases omit them.
    #[serde(default)]
    item: i32,
    #[serde(default)]
    count: i32,
    #[serde(default)]
    px: f64,
    #[serde(default)]
    py: f64,
    #[serde(default)]
    pz: f64,
    #[serde(default)]
    pickup_delay: Option<i32>,
    /// 主物品生成后点着的刻数（0 是没点）。
    /// The main item's fire ticks right after it spawns (0 when not burning).
    #[serde(default)]
    fire: i32,
    #[serde(default)]
    extras: Vec<ExtraItem>,
    /// 跟在主实体后面生成的一颗点燃 TNT：方块坐标和引信，随机种子同主实体。
    ///
    /// A primed TNT spawned right after the main entity: block position and fuse, with
    /// the main entity's random seed.
    #[serde(default)]
    second: Option<[i32; 4]>,
    minecart_animal: Option<MinecartAnimal>,
    minecart_hopper_source: Option<[i32; 5]>,
    /// 下落方块砸生物的题：一头不动（`NoAI`）的生物和它头上的物品。
    ///
    /// Falling-on-mob cases: one still (`NoAI`) mob and what it wears on the head.
    #[serde(default)]
    mob: Option<FallingTarget>,
    #[serde(default)]
    hopper: bool,
    /// 这一题里固定的移动活塞方块实体。官方场景不 tick 它们，形状每刻一样。
    #[serde(default)]
    pistons: Vec<Piston>,
    /// 这一题里固定进度的潜影盒方块实体。官方场景不 tick 它们。
    #[serde(default)]
    shulkers: Vec<Shulker>,
    /// 官方 `PistonMovingBlockEntity.getCollisionShape` 逐盒子的结果，按原始位比较。
    #[serde(default)]
    shapes: Vec<[f64; 6]>,
    /// 玩家捡起才有。脚的位置固定在 (0.5, 64, 0.5)。
    ///
    /// Present when a player picks the item up. The feet stay at (0.5, 64, 0.5).
    #[serde(default)]
    player: Option<PlayerSetup>,
    /// 矿车 / 船场景：注册表实体类型、初速度、初始朝向、初始伤害 / 火刻数、
    /// 在第几步做存档往返、箱内物品 `[槽位, 物品, 数量]`、动物 `[x, y, z]`。
    ///
    /// Minecart / boat scenes: registry entity type, initial velocity / yaw /
    /// damage / fire, the step that performs an archive round trip, chest items
    /// and animals.
    #[serde(default = "unknown_item")]
    entity_type: i32,
    #[serde(default)]
    vx: f64,
    #[serde(default)]
    vy: f64,
    #[serde(default)]
    vz: f64,
    #[serde(default)]
    yaw: f32,
    #[serde(default)]
    initial_damage: f32,
    #[serde(default)]
    initial_fire: i32,
    /// 存档往返发生在第几步之前；-1 表示不做。
    ///
    /// The step before which an archive round trip runs; -1 disables it.
    #[serde(default = "no_save")]
    save_at: i32,
    #[serde(default)]
    chest: Vec<[i32; 3]>,
    #[serde(default)]
    animals: Vec<[f64; 3]>,
    /// 动力矿车场景的燃料与推力。
    ///
    /// Furnace-cart fuel and push.
    #[serde(default)]
    fuel: i32,
    #[serde(default)]
    push_x: f64,
    #[serde(default)]
    push_z: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayerSetup {
    creative: bool,
    spectator: bool,
    /// 小于 0 时 36 格都装满 `fill_item`。大于 0 时只填快捷栏第 0 格。
    ///
    /// Below zero fills all 36 slots with `fill_item`. Above zero fills hotbar slot 0 only.
    prefill: i32,
    #[serde(default)]
    fill_item: i32,
    #[serde(default)]
    fill_count: i32,
}

#[derive(Debug, Deserialize)]
struct ExtraItem {
    item: i32,
    count: i32,
    x: f64,
    y: f64,
    z: f64,
    /// 晚生成的刻数：在第这么多刻的 tick 之前生成。不写就和第一堆一起生成。
    ///
    /// Spawn delay in ticks: the stack spawns before that tick runs. Absent means it
    /// spawns with the first stack.
    #[serde(default)]
    delay: Option<usize>,
}

/// 一题里一台进度固定的 `PistonMovingBlockEntity`，和官方场景的字段同名。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Piston {
    x: i32,
    y: i32,
    z: i32,
    /// `blockState`：活塞头或被推方块的状态 ID。
    state: u32,
    /// `Direction.get3DDataValue()`。
    facing: i32,
    extending: bool,
    source: bool,
    progress: f32,
}

#[derive(Debug, Deserialize)]
struct Shulker {
    x: i32,
    y: i32,
    z: i32,
    progress: f32,
}

#[derive(Debug, Deserialize, Clone)]
struct Step {
    entities: Vec<OfficialEntity>,
    blocks: Vec<[i32; 4]>,
    /// 漏斗槽里非空的物品。没有漏斗时是空表。
    ///
    /// Non-empty hopper slots. Empty when the scene has no hopper.
    #[serde(default)]
    containers: Vec<[i32; 5]>,
    /// 物品栏里非空的格子，`[物品栏下标, 物品, 数量]`。
    ///
    /// Non-empty inventory slots: `[inventory index, item, count]`.
    #[serde(default)]
    inventory: Vec<[i32; 3]>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OfficialEntity {
    kind: String,
    removed: bool,
    on_ground: bool,
    x: i64,
    y: i64,
    z: i64,
    dx: i64,
    dy: i64,
    dz: i64,
    block: i32,
    fuse: i32,
    /// 物品 id。不是物品时是 -1。
    ///
    /// Item id. `-1` when this entity is not an item.
    #[serde(default = "unknown_item")]
    item: i32,
    #[serde(default)]
    count: i32,
    #[serde(default = "unknown_item")]
    age: i32,
    #[serde(default = "unknown_item")]
    pickup: i32,
    #[serde(default = "unknown_item")]
    health: i32,
    /// 活体才有：血量的 `float` 原始位和死亡计时；受伤计时和船共用 `hurtTime`。
    ///
    /// Living entities only: raw `float` bits of the health and the death timer; the
    /// hurt timer shares `hurtTime` with boats.
    #[serde(default = "unknown_item")]
    mob_health: i32,
    #[serde(default = "unknown_item")]
    death_time: i32,
    /// 船场景才有：状态、伤害、朝向、流体字段、乘客和 27 格物品栏。
    #[serde(default = "unknown_item")]
    entity_type: i32,
    #[serde(default = "unknown_item")]
    status: i32,
    #[serde(default = "unknown_item")]
    hurt_time: i32,
    #[serde(default = "unknown_item")]
    hurt_dir: i32,
    #[serde(default = "unknown_item")]
    damage: i32,
    #[serde(default = "unknown_item")]
    yaw: i32,
    #[serde(default)]
    eye_in_water: bool,
    #[serde(default = "unknown_bits")]
    water_level: i64,
    #[serde(default = "unknown_bits")]
    last_yd: i64,
    #[serde(default = "unknown_item")]
    land_friction: i32,
    #[serde(default = "unknown_item")]
    out_of_control: i32,
    #[serde(default = "unknown_item")]
    paddle0: i32,
    #[serde(default = "unknown_item")]
    paddle1: i32,
    #[serde(default)]
    passengers: Vec<i32>,
    #[serde(default)]
    chest: Vec<[i32; 3]>,
}

fn unknown_item() -> i32 {
    -1
}

fn unknown_bits() -> i64 {
    -1
}

fn no_save() -> i32 {
    -1
}

fn enabled_rule() -> bool {
    true
}

fn first_entity_id() -> i32 {
    1 << 24
}

#[derive(Debug, Deserialize)]
struct End {
    cases: u32,
}

struct Report {
    cases: u32,
    steps: usize,
    mismatches: Vec<String>,
    /// 全部差异条数；`mismatches` 只留前 12 条原文。
    ///
    /// Every mismatch counted; `mismatches` keeps only the first 12 messages.
    mismatch_total: usize,
    ended: bool,
    /// 改坏自检要改坏的那一处；`None` 是正常对拍。
    ///
    /// The named deliberate break for the self-test; `None` is a normal run.
    break_name: Option<String>,
    /// 当前这题是不是船场景：只比船和掉出的物品，乘客落位在别处同步。
    boat_only: bool,
    /// 官方静态船事实行必须恰好出现一次。
    boat_facts: bool,
}

#[derive(Clone, Copy, Default)]
struct TickChunks {
    outside: Option<i32>,
    missing: Option<i32>,
}

impl mc_bamboo_blocks::entity::view::BlockSource for TickChunks {
    fn block_state(&self, _pos: BlockPos) -> BlockState {
        BlockState::AIR
    }

    fn facts(&self) -> mc_bamboo_blocks::entity::view::ViewFacts {
        Default::default()
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        Some(chunk.x) != self.outside && Some(chunk.x) != self.missing
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        Some(chunk.x) != self.missing
    }
}

struct PhysicsLevel {
    tick_chunks: TickChunks,
    blocks: HashMap<BlockPos, BlockState>,
    random: LevelRandom,
    rules: mc_bamboo_blocks::BlockGameRules,
    redstone: mc_bamboo_blocks::RedstoneMemory,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    entities: Entities,
    containers: HashMap<BlockPos, Vec<ItemStack>>,
    players: Vec<mc_bamboo_blocks::entity::ctx::PlayerView>,
}

impl PhysicsLevel {
    fn new(seed: i64) -> Self {
        Self {
            blocks: HashMap::new(),
            tick_chunks: TickChunks::default(),
            random: LevelRandom::new(seed),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            entities: Entities::new(),
            containers: HashMap::new(),
            players: Vec::new(),
        }
    }

    fn place(&mut self, blocks: &[[i32; 4]]) {
        for &[x, y, z, state] in blocks {
            self.blocks
                .insert(BlockPos::new(x, y, z), BlockState(state as u32));
        }
    }
}

impl LevelTables for PhysicsLevel {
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
}

impl EntityTables for PhysicsLevel {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for PhysicsLevel {
    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        use mc_bamboo_blocks::entity::view::BlockSource;
        self.tick_chunks.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        use mc_bamboo_blocks::entity::view::BlockSource;
        self.tick_chunks.chunk_has_entity_ticking_status(chunk)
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
        if state.is_air() {
            self.blocks.remove(&pos);
        } else {
            self.blocks.insert(pos, state);
        }
        true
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

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    /// 官方假世界处处是平原。
    ///
    /// The vanilla fake world is plains everywhere.
    fn biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::PLAINS
    }

    fn noise_biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::PLAINS
    }

    fn block_game_rules(&self) -> mc_bamboo_blocks::BlockGameRules {
        self.rules
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&mc_bamboo_blocks::entity::ctx::PlayerView)) {
        self.players.iter().for_each(visit);
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        true
    }

    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        match layer {
            LightLayer::Sky => 15,
            LightLayer::Block => 0,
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

    fn process_block_experience(&mut self, tool: &ItemStack, amount: i32) -> i32 {
        mc_bamboo_loot::process_block_experience(tool, amount)
    }

    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        if !self.block_state(pos).is_a(BlockAncestor::HopperBlock) {
            return false;
        }
        let slots = self
            .containers
            .entry(pos)
            .or_insert_with(|| vec![ItemStack::empty(); 5]);
        let mut view = Slots::new(slots);
        f(&mut view);
        true
    }
}

/// 启动官方进程，逐题重放。`break_name` 是改坏自检要改坏的那一处。
///
/// Start the official process and replay each case. `break_name` names the
/// deliberate break for the self-test.
pub fn run(mut command: Command, break_name: Option<&str>) -> Result<(), String> {
    // 官方编译器在中文 Windows 上用系统代码页写错误。固定成 UTF-8，失败日志才读得出来。
    // The official compiler writes errors in the system code page on Chinese Windows.
    // Pin UTF-8 so a failure log can be read.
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
        mismatches: Vec::new(),
        mismatch_total: 0,
        ended: false,
        break_name: break_name.map(str::to_owned),
        boat_only: false,
        boat_facts: false,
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
        return Err(format!("EntityOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

impl Report {
    fn read(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        let mut coverage = removal::Coverage::default();
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if line.is_empty() {
                continue;
            }
            let parsed: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad entity oracle line: {error}: {line}"))?;
            match parsed {
                Line::Header(header) => self.check_header(&header)?,
                Line::Contact(case) => self.replay_contact(&case)?,
                Line::Case(case) => self.replay(&case),
                Line::SwingTiming { input, started } => self.replay_swing_timing(input, started),
                Line::ItemTickOrder {
                    reentered,
                    before,
                    order,
                    stacks,
                } => self.replay_item_tick_order(reentered, before, order, stacks),
                Line::PassengerTicks {
                    missing,
                    ticks,
                    chunks,
                } => self.replay_passenger_ticks(missing, ticks, chunks),
                Line::PushOrder {
                    feet,
                    order,
                    reentered,
                } => self.replay_push_order(&feet, &order, reentered),
                Line::BlockPush(case) => self.replay_block_push(&case)?,
                Line::SaveRoundTrip(case) => {
                    self.cases += 1;
                    self.replay_save_round_trip(&case);
                }
                Line::PearlLogout {
                    name,
                    operations,
                    saved,
                    steps,
                } => {
                    coverage.record("UNLOADED_WITH_PLAYER", &name);
                    self.cases += 1;
                    for threads in [0, 2] {
                        let (tags, packets) =
                            mc_bamboo_game::entity_tracking::merge::replay_pearl_logout(
                                &operations,
                                threads,
                            );
                        let label = format!("removal {name} threads={threads}");
                        self.field(&label, "saved", &saved, &tags);
                        self.field(&label, "steps", steps.len(), packets.len());
                        for (i, (expected, actual)) in steps.iter().zip(packets).enumerate() {
                            self.compare_packets(
                                &format!("{label} step {}", i + 1),
                                expected,
                                &actual,
                            );
                        }
                    }
                    println!(
                        "removal {name} UNLOADED_WITH_PLAYER: {} packets, saved {saved:?}",
                        steps.iter().map(Vec::len).sum::<usize>()
                    );
                }
                Line::RemovalKinds { kinds } => {
                    self.cases += 1;
                    coverage.kinds = kinds;
                }
                Line::Removal {
                    name,
                    reason,
                    steps,
                } => {
                    coverage.record(&reason, &name);
                    self.removal(&name, &reason, &steps);
                }
                Line::TrackingStream { name, steps } => {
                    self.cases += 1;
                    let ours =
                        mc_bamboo_game::entity_tracking::merge::replay_tracking_stream(&name);
                    self.field(&name, "stream length", steps.len(), ours.len());
                    for (i, (expected, actual)) in steps.iter().zip(ours).enumerate() {
                        self.compare_packets(
                            &format!("tracking {name} step {}", i + 1),
                            expected,
                            &actual,
                        );
                    }
                    println!(
                        "tracking {name}: {} steps, {} packets",
                        steps.len(),
                        steps.iter().map(Vec::len).sum::<usize>()
                    );
                }
                Line::PistonTracking { reentered, packets } => {
                    self.cases += 1;
                    for threads in [0, 2] {
                        let stream = mc_bamboo_game::entity_tracking::merge::replay_piston_removals(
                            threads, reentered,
                        );
                        self.compare_packets(
                            &format!("piston_tracking reentered={reentered} threads={threads}"),
                            &packets,
                            &stream,
                        );
                    }
                }
                Line::NetherSand {
                    name,
                    state,
                    copies,
                    drops,
                    body,
                    packets,
                } => {
                    if name == "enter" {
                        coverage.record("CHANGED_DIMENSION", "nether_sand_enter");
                    }
                    self.cases += 1;
                    for threads in [0, 2] {
                        let got = mc_bamboo_game::entity_tracking::merge::replay_nether_sand(
                            &name, threads,
                        );
                        let label = format!("nether_sand_{name} threads={threads}");
                        self.field(&label, "source block", state, got.state);
                        self.field(&label, "copies", copies, got.copies);
                        self.field(&label, "source drops", drops, got.drops);
                        self.field(&label, "survivor", &body, &got.body);
                        self.compare_packets(&label, &packets, &got.packets);
                    }
                }
                Line::FallingPortal {
                    state,
                    copies,
                    packets,
                } => {
                    self.cases += 1;
                    for threads in [0, 2] {
                        let (landed, sent, stream) =
                            mc_bamboo_game::entity_tracking::merge::replay_falling_portal(threads);
                        let label = format!("falling_portal threads={threads}");
                        self.field(&label, "landing", state, landed);
                        self.field(&label, "end copies", copies, sent);
                        self.compare_packets(&label, &packets, &stream);
                    }
                }
                Line::FallingBlockTracking { packets } => {
                    self.cases += 1;
                    for threads in [0, 2] {
                        let ours = mc_bamboo_game::entity_tracking::merge::replay_landing(threads);
                        self.compare_packets(
                            &format!("falling_block_tracking threads={threads}"),
                            &packets,
                            &ours,
                        );
                    }
                    println!(
                        "falling_block_tracking: {} packets, both drivers compared",
                        packets.len()
                    );
                }
                Line::TickBoundary { name, steps } => {
                    self.cases += 1;
                    self.replay_boundaries(&name, &steps);
                }
                Line::MergeTracking { orb, steps } => {
                    self.cases += 1;
                    let label = if orb {
                        "orb_merge_tracking"
                    } else {
                        "item_merge_tracking"
                    };
                    coverage.record("DISCARDED", label);
                    self.replay_merge_tracking(label, orb, &steps);
                }
                Line::Decor(case) => {
                    self.cases += 1;
                    self.replay_decor(&case);
                }
                Line::CushionScene(scene) => {
                    self.cases += 1;
                    self.replay_cushion_scene(&scene);
                }
                Line::BoatFacts(facts) => {
                    self.boat_facts = true;
                    self.cases += 1;
                    self.replay_boat_facts(&facts);
                }
                Line::CommandMinecart(scene) => {
                    self.cases += 1;
                    self.replay_command_minecart(&scene)?;
                }
                Line::SpawnerMinecart(scene) => {
                    self.cases += 1;
                    self.replay_spawner_minecart(&scene)?;
                }
                Line::NamedVehicle(scene) => {
                    self.cases += 1;
                    self.replay_named_vehicle(&scene)?;
                }
                Line::DispenserBoat(scene) => {
                    self.cases += 1;
                    self.replay_dispenser_boat(&scene)?;
                }
                Line::FallingBlockData(scene) => {
                    self.cases += 1;
                    self.replay_falling_block_data(&scene)?;
                }
                Line::End(end) => {
                    coverage.check(removal::DOC)?;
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

    fn check_header(&self, header: &Header) -> Result<(), String> {
        if header.version != version::GAME_VERSION || header.protocol != version::PROTOCOL_VERSION {
            return Err(format!(
                "the generated data is for {} (protocol {}), the official jar is {} (protocol {})",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION,
                header.version,
                header.protocol,
            ));
        }
        Ok(())
    }

    fn replay_swing_timing(&mut self, input: [i32; 4], started: [bool; 11]) {
        use mc_bamboo_blocks::entity::mob::effects::{EffectInstance, EffectMap};
        use mc_bamboo_data::registries::mob_effect::{CONDUIT_POWER, HASTE, MINING_FATIGUE};

        self.cases += 1;
        let mut cow = Entity::cow(Vec3::default());
        let mob = cow.kind.mob_mut().expect("牛是活体");
        for (kind, &amplifier) in [HASTE, CONDUIT_POWER, MINING_FATIGUE]
            .into_iter()
            .zip(&input[1..])
        {
            if amplifier >= 0 {
                mob.effects
                    .add(EffectInstance::with_amplifier(kind, 100, amplifier));
            }
        }
        let mut actual = [false; 11];
        actual[0] = mob.swing.start_if_able(0, 6, &mob.effects);
        actual[1] = mob.swing.start_if_able(0, input[0], &mob.effects);
        mob.effects = EffectMap::new();
        for (tick, result) in (1..).zip(&mut actual[2..]) {
            *result = mob.swing.start_if_able(tick, 6, &mob.effects);
            self.steps += 1;
        }
        if self.break_name.as_deref() == Some("swing-timing") {
            actual[1] = false;
        }
        self.field(&format!("swing {input:?}"), "started", started, actual);
    }

    fn replay_item_tick_order(
        &mut self,
        reentered: bool,
        before: [i32; 2],
        order: Vec<i32>,
        stacks: [i32; 2],
    ) {
        use mc_bamboo_blocks::entity::{
            parallel::{InlineExecutor, tick_entities_parallel},
            view::SourceView,
        };

        self.cases += 1;
        self.steps += 2;
        for parallel in [false, true] {
            let mut level = PhysicsLevel::new(1);
            let mut ticks = BlockTicks::new();
            let ids = [0, 1].map(|i| {
                let mut item = Entity::ground_item_with_delta(
                    Vec3::new(15.75 + f64::from(i) * 0.5, 64.9, 0.5),
                    ItemStack::new(mc_bamboo_data::items::STONE, 1),
                    Vec3::default(),
                );
                item.tick_count = 39 - i;
                level.entities.spawn(item)
            });
            let mut step = |level: &mut PhysicsLevel| {
                let chunks = level.tick_chunks;
                let mut world = World::new(level, &mut ticks);
                if parallel {
                    tick_entities_parallel(&SourceView::new(chunks), &mut world, &InlineExecutor);
                } else {
                    world.tick_entities();
                }
            };
            let place = format!("item order reentered={reentered} parallel={parallel}");
            level.tick_chunks = TickChunks {
                outside: Some(0),
                missing: reentered.then_some(0),
            };
            step(&mut level);
            self.field(
                &place,
                "before",
                before,
                ids.map(|id| level.entities.get(id).map_or(-1, |e| e.tick_count)),
            );
            level.tick_chunks = TickChunks::default();
            let mut actual: Vec<_> = level
                .entities
                .tick_rows()
                .0
                .into_iter()
                .map(|uid| uid - ids[0])
                .collect();
            if self.break_name.as_deref() == Some("item-tick-order") {
                actual.reverse();
            }
            self.field(&place, "order", &order, &actual);
            step(&mut level);
            let counts = ids.map(|id| {
                level
                    .entities
                    .get(id)
                    .filter(|e| !e.removed)
                    .map_or(0, |e| e.ground().unwrap().stack.count)
            });
            self.field(&place, "stacks", stacks, counts);
        }
    }

    fn replay_passenger_ticks(&mut self, missing: i32, ticks: [i32; 3], chunks: [i32; 3]) {
        use mc_bamboo_blocks::entity::{
            parallel::{InlineExecutor, tick_entities_parallel},
            view::SourceView,
        };

        self.cases += 1;
        for parallel in [false, true] {
            let mut level = PhysicsLevel::new(1);
            let gate = TickChunks {
                outside: Some(1),
                missing: (missing >= 0).then_some(missing),
            };
            level.tick_chunks = gate;
            let mut queue = BlockTicks::new();
            let mut world = World::new(&mut level, &mut queue);
            let mut ids = [0; 3];
            for (i, id) in ids.iter_mut().enumerate() {
                let mut item = world.prepare_entity(Entity::ground_item(
                    Vec3::new(i as f64 * 16.0 + 0.5, 64.0, 0.5),
                    ItemStack::new(mc_bamboo_data::items::STONE, 1),
                ));
                *id = item.id;
                item.delta = Vec3::default();
                if i != 0 {
                    item.vehicle = Some(item.id - 1);
                }
                if i != 2 {
                    item.passengers.push(item.id + 1);
                }
                world.add_prepared_entity(item);
            }
            if parallel {
                tick_entities_parallel(&SourceView::new(gate), &mut world, &InlineExecutor);
            } else {
                world.tick_entities();
            }
            let place = format!("riding missing={missing} parallel={parallel}");
            let tree = ids.map(|id| world.entity(id).expect("riding item"));
            self.field(
                &place,
                "ticks",
                ticks,
                tree.each_ref().map(|e| e.tick_count),
            );
            self.field(
                &place,
                "chunks",
                chunks,
                tree.map(|e| e.block_position().chunk().x),
            );
        }
        self.steps += 1;
    }

    fn replay_boundaries(&mut self, name: &str, steps: &[BoundaryStep]) {
        for threads in [0, 2] {
            let ours = mc_bamboo_game::entity_tracking::merge::replay_boundaries(
                name,
                threads,
                steps.len(),
            );
            let mut different = 0;
            let mut in_range = None;
            let mut positions = 0;
            let mut reach = 0;
            for (index, (want, got)) in steps.iter().zip(&ours).enumerate() {
                if want.reach && in_range.is_none() {
                    in_range = Some(index + 1);
                }
                let label = format!("boundary {name} threads={threads} tick {}", index + 1);
                let packets: Vec<_> = want.packets.iter().map(|s| decor::decode(s)).collect();
                if !packets.is_empty()
                    || !got.packets.is_empty()
                    || want.reach != got.reach
                    || want.y != got.y
                {
                    let show = |frames: &[Vec<u8>]| {
                        frames.iter().map(|p| decor::hex(p)).collect::<Vec<_>>()
                    };
                    println!(
                        "{label} y={}/{} reach={}/{} packets={:?}/{:?}",
                        f64::from_bits(want.y as u64),
                        f64::from_bits(got.y as u64),
                        want.reach,
                        got.reach,
                        show(&packets),
                        show(&got.packets)
                    );
                }
                different += usize::from(packets != got.packets);
                positions += usize::from(want.y != got.y);
                reach += usize::from(want.reach != got.reach);
                self.compare_packets(&label, &want.packets, &got.packets);
                self.field(&label, "y", want.y, got.y);
                self.field(&label, "reach", want.reach, got.reach);
            }
            println!(
                "boundary {name} threads={threads} ticks={} differing ticks: packets={different} y={positions} reach={reach} first official reach={in_range:?}",
                steps.len()
            );
        }
    }

    fn replay_merge_tracking(&mut self, name: &str, orb: bool, steps: &[MergeStep]) {
        for threads in [0, 2] {
            let ours = mc_bamboo_game::entity_tracking::merge::replay(orb, threads);
            if ours.len() != steps.len() {
                self.mismatch(format!(
                    "{name} threads={threads}: official {} steps, bamboo {}",
                    steps.len(),
                    ours.len()
                ));
            }
            for (index, (want, got)) in steps.iter().zip(ours).enumerate() {
                let label = format!("{name} threads={threads} tick {}", index + 1);
                if want.counts != got.counts {
                    self.mismatch(format!(
                        "{label}: official {:?}, bamboo {:?}",
                        want.counts, got.counts
                    ));
                }
                self.compare_packets(
                    &format!("{label} immediate"),
                    &want.immediate,
                    &got.immediate,
                );
                self.compare_packets(&format!("{label} sync"), &want.sync, &got.sync);
            }
        }
        println!("{name}: {} ticks, both drivers compared", steps.len());
    }

    fn replay(&mut self, case: &Case) {
        self.cases += 1;
        self.boat_only = false;
        if case.kind == "orb_pickup" {
            self.replay_orb(case);
            return;
        }
        if case.kind == "minecart" {
            self.replay_minecart(case);
            return;
        }
        if case.kind == "boat" {
            self.replay_boat(case);
            return;
        }
        let mut level = PhysicsLevel::new(case.level_seed);
        level.rules.entity_drops = case.entity_drops;
        level.entities = Entities::with_next_id(case.first_entity_id);
        level.place(&case.blocks);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for piston in &case.pistons {
            place_moving_piston(&mut world, piston);
        }
        for shulker in &case.shulkers {
            let pos = BlockPos::new(shulker.x, shulker.y, shulker.z);
            let mut entity = ShulkerBoxEntity::new(pos);
            entity.set_progress(shulker.progress);
            world.set_block_entity(Box::new(entity));
        }
        let id = match case.kind.as_str() {
            "falling" => world.spawn_falling_block(
                BlockPos::new(case.x, case.y, case.z),
                BlockState(case.state as u32),
            ),
            "tnt" => world.spawn_tnt(BlockPos::new(case.x, case.y, case.z), None),
            "crystal" => {
                world.spawn_entity(mc_bamboo_blocks::entity::end_crystal::entity(Vec3::new(
                    f64::from(case.x) + 0.5,
                    f64::from(case.y),
                    f64::from(case.z) + 0.5,
                )))
            }
            "item" => {
                if !case.bundle_contents.is_empty() {
                    let templates: Vec<ItemStackTemplate> = case
                        .bundle_contents
                        .chunks(2)
                        .filter(|pair| pair.len() == 2)
                        .map(|pair| ItemStackTemplate {
                            item: pair[0],
                            count: pair[1],
                            components: ComponentPatch::new(),
                        })
                        .collect();
                    let mut bytes = Vec::new();
                    write_list(&mut bytes, &templates, ItemStackTemplate::write);
                    let mut stack = ItemStack {
                        item: case.item,
                        count: case.count,
                        added: vec![(kinds::BUNDLE_CONTENTS, bytes)],
                        removed: Vec::new(),
                        bundle_selected: None,
                    };
                    // 夹具在生成前先按官方 `ItemStack.onDestroyed` 掉出内容物，
                    // 这样两边的实体种子源和生成时刻一致。
                    let dropped =
                        mc_bamboo_blocks::entity::item::container_destroyed_contents(&mut stack);
                    for piece in dropped {
                        world.spawn_entity(Entity::ground_item(
                            Vec3::new(case.px, case.py, case.pz),
                            piece,
                        ));
                    }
                } else {
                    let main = spawn_ground_item(
                        &mut world,
                        case.px,
                        case.py,
                        case.pz,
                        case.item,
                        case.count,
                        case.pickup_delay.unwrap_or(10),
                    );
                    if case.fire != 0
                        && let Some(main) = main
                    {
                        world.with_entity_mut(main, &mut |entity| {
                            entity.remaining_fire_ticks = case.fire;
                        });
                    }
                }
                for extra in case.extras.iter().filter(|extra| extra.delay.is_none()) {
                    spawn_ground_item(
                        &mut world,
                        extra.x,
                        extra.y,
                        extra.z,
                        extra.item,
                        extra.count,
                        case.pickup_delay.unwrap_or(10),
                    );
                }
                for &[x, y, z, state] in &case.blocks {
                    let pos = BlockPos::new(x, y, z);
                    if BlockState(state as u32).is_a(BlockAncestor::HopperBlock) {
                        world.set_block_entity(Box::new(HopperEntity::new(pos)));
                    }
                }
                0
            }
            other => {
                self.mismatch(format!("{}: unknown kind {other}", case.name));
                return;
            }
        };
        if case.kind != "item" {
            world.with_entity_mut(id, &mut |entity| {
                if let Some([per_distance, max]) = case.hurts {
                    entity.set_hurts_entities(per_distance, max as i32);
                }
                if let Some(fuse) = case.fuse {
                    entity.set_fuse(fuse);
                }
                entity.random = JavaRandom::new(case.entity_seed);
                if case.start_time != 0
                    && let EntityKind::FallingBlock(data) = &mut entity.kind
                {
                    data.time = case.start_time;
                }
            });
            if let Some([x, y, z, fuse]) = case.second {
                let second = world.spawn_tnt(BlockPos::new(x, y, z), None);
                world.with_entity_mut(second, &mut |entity| {
                    entity.set_fuse(fuse);
                    entity.random = JavaRandom::new(case.entity_seed);
                });
            }
        }
        if let Some(target) = &case.mob
            && !self.spawn_falling_target(&mut world, case, target)
        {
            return;
        }
        if case.steps.is_empty() {
            self.mismatch(format!("{}: no steps", case.name));
            return;
        }
        let hoppers = hopper_cells(case);
        let mut slots = case.player.as_ref().map(player_slots);
        self.compare_step(&case.name, 0, &mut world, None, &case.steps[0], &hoppers);
        self.compare_piston_shape(&case.name, &world, case);
        if case.kind == "crystal" {
            // 第一刻之前挨一下没有来源实体的伤害（官方 `damageSources().generic()`）。
            // Hurt before the first tick by a source without an entity.
            mc_bamboo_blocks::entity::end_crystal::hurt(
                &mut world,
                id,
                &mc_bamboo_blocks::entity::mob::DamageSource::environment(
                    mc_bamboo_blocks::entity::mob::DamageKind::Generic,
                ),
            );
        }
        if let Some(slots) = slots.as_deref() {
            self.compare_inventory(&case.name, 0, slots, &case.steps[0].inventory);
        }
        for (index, step) in case.steps.iter().enumerate().skip(1) {
            for extra in &case.extras {
                if extra.delay == Some(index - 1) {
                    spawn_ground_item(
                        &mut world,
                        extra.x,
                        extra.y,
                        extra.z,
                        extra.item,
                        extra.count,
                        case.pickup_delay.unwrap_or(10),
                    );
                }
            }
            let mut picked_up = Vec::new();
            if let Some(player) = &case.player
                && !player.spectator
                && let Some(slots) = slots.as_mut()
            {
                world.level_mut().entities_table_mut().log_departures(true);
                touch_player(&mut world, slots, player.creative);
                picked_up = world.level_mut().entities_table_mut().log_departures(false);
            }
            let mut ticked = world.tick_entities_kept();
            // 捡走的物品当场离表，官方这一拍的快照里还有它（已移除），按 uid 插回原位。
            // A picked-up item leaves the table at once; vanilla still lists it, removed,
            // in this tick's snapshot, so put it back in uid order.
            for gone in picked_up {
                let at = ticked.partition_point(|entity| entity.id < gone.id);
                ticked.insert(at, gone);
            }
            // 改坏确认：只改 Bamboo 一侧的掉落物数量，比较器不变。
            if self.break_name.as_deref() == Some("bundle-drops")
                && case.name == "bundle_destroyed"
                && let Some(entity) = ticked
                    .iter_mut()
                    .find(|entity| matches!(entity.kind, EntityKind::Item(_)))
                && let Some(item) = entity.ground_mut()
            {
                item.stack.count = item.stack.count.saturating_add(1);
            }
            // 砸死的牛按官方战利品表掉东西、给经验；那些不在这批题的比较范围里。
            // A killed cow drops loot and experience; those are outside these cases.
            if case.mob.is_some() {
                ticked.retain(|entity| {
                    matches!(
                        entity.kind,
                        EntityKind::FallingBlock(_) | EntityKind::Mob(_)
                    )
                });
            }
            // 旧的下落方块和 TNT 题只比那两种实体；新的掉落物题带 `compareDrops`。
            // Older falling-block and TNT cases compared only those two kinds; the new
            // drop cases opt into comparing the spawned item entities.
            if case.kind != "item" && !case.compare_drops {
                ticked.retain(|entity| !matches!(entity.kind, EntityKind::Item(_)));
            }
            if case.hopper {
                // 官方先 tick 实体，再 tick 漏斗。漏斗吸走的物品这一拍也要留在快照里。
                // Vanilla ticks entities, then hoppers. An item pulled this tick stays in the snapshot.
                world.tick_block_entities();
                refresh_after_hopper(&mut world, &mut ticked);
            }
            self.steps += 1;
            self.compare_step(&case.name, index, &mut world, Some(&ticked), step, &hoppers);
            if let Some(slots) = slots.as_deref() {
                self.compare_inventory(&case.name, index, slots, &step.inventory);
            }
            if self.mismatches.len() >= 12 {
                return;
            }
        }
    }

    /// 下落方块题里那头不动的生物：照官方场景关掉 AI，戴上头上的物品。
    ///
    /// The still mob of a falling-block case: AI off as in the official scene, with its
    /// head item.
    fn spawn_falling_target(
        &mut self,
        world: &mut World,
        case: &Case,
        target: &FallingTarget,
    ) -> bool {
        use mc_bamboo_blocks::entity::mob::MobType;
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let Some(kind) = MobType::by_entity_type(target.entity_type) else {
            self.mismatch(format!("{}: unknown mob type", case.name));
            return false;
        };
        let mut mob = Entity::by_mob_type(kind, Vec3::new(target.x, target.y, target.z));
        mob.with_mob(|_, mob| {
            mob.no_ai = true;
            if target.head >= 0 {
                mob.equipment
                    .set(EquipmentSlot::Head, ItemStack::new(target.head, 1));
            }
        });
        world.spawn_entity(mob);
        true
    }

    fn compare_step(
        &mut self,
        name: &str,
        index: usize,
        world: &mut World,
        ticked: Option<&[Entity]>,
        official: &Step,
        hoppers: &[BlockPos],
    ) {
        let mut ours = ours_entities(world, ticked);
        let mut expected = official.entities.clone();
        if self.boat_only {
            // 动物（mob）的乘客落位在 Bamboo 的游戏层，方块层只同步名单；
            // 船场景比船和掉出的物品，乘客名单在船实体上比。
            ours.retain(|entity| entity.kind == "boat" || entity.kind == "item");
            expected.retain(|entity| entity.kind == "boat" || entity.kind == "item");
        }
        ours.sort_by_key(entity_key);
        expected.sort_by_key(entity_key);
        if ours.len() != expected.len() {
            self.mismatch(format!(
                "{name} step {index}: entity count: official {}, bamboo {}",
                expected.len(),
                ours.len()
            ));
        }
        for (ours, expected) in ours.iter().zip(expected.iter()) {
            self.compare_entity(name, index, ours, expected);
        }
        self.compare_blocks(name, index, world, &official.blocks);
        self.compare_containers(name, index, world, hoppers, &official.containers);
    }

    /// 官方直接打出的移动活塞碰撞形状，和 Bamboo 方块实体算出的那份比较。
    /// 官方 `Shapes.or` 会把重叠的盒子拆成不重叠的格子，盒子清单不一定逐项相同，
    /// 所以按几何并集比（官方的 `Shapes.joinIsNotEmpty` 对称差为空）。
    /// 形状每一刻都一样（场景不 tick 方块实体），只在第 0 步比一次。
    fn compare_piston_shape(&mut self, name: &str, world: &World, case: &Case) {
        let Some(piston) = case.pistons.first() else {
            return;
        };
        let pos = BlockPos::new(piston.x, piston.y, piston.z);
        let ours = mc_bamboo_blocks::entity::ctx::BlockView::moving_piston_shape(world, pos)
            .unwrap_or_default();
        let expected: Vec<Aabb> = case
            .shapes
            .iter()
            .map(|&[min_x, min_y, min_z, max_x, max_y, max_z]| {
                Aabb::new(min_x, min_y, min_z, max_x, max_y, max_z)
            })
            .collect();
        let op = mc_bamboo_blocks::shape::BooleanOp::NotSame;
        if mc_bamboo_blocks::shape::join_is_not_empty(&ours, &expected, op) {
            self.mismatch(format!(
                "{name}: moving piston shape: official {expected:?}, bamboo {ours:?}"
            ));
        }
    }

    fn compare_inventory(
        &mut self,
        name: &str,
        index: usize,
        slots: &[ItemStack],
        official: &[[i32; 3]],
    ) {
        let mut ours = inventory_slots(slots);
        let mut expected = official.to_vec();
        ours.sort();
        expected.sort();
        if ours != expected {
            self.mismatch(format!(
                "{name} step {index}: inventory: official {expected:?}, bamboo {ours:?}"
            ));
        }
    }

    fn compare_containers(
        &mut self,
        name: &str,
        index: usize,
        world: &mut World,
        hoppers: &[BlockPos],
        official: &[[i32; 5]],
    ) {
        let mut ours = Vec::new();
        for pos in hoppers {
            for (item, count) in world.container_contents(*pos) {
                ours.push([pos.x, pos.y, pos.z, item, count]);
            }
        }
        let mut expected = official.to_vec();
        ours.sort();
        expected.sort();
        if ours != expected {
            self.mismatch(format!(
                "{name} step {index}: containers: official {expected:?}, bamboo {ours:?}"
            ));
        }
    }

    fn compare_entity(
        &mut self,
        name: &str,
        index: usize,
        ours: &OfficialEntity,
        official: &OfficialEntity,
    ) {
        let place = format!("{name} step {index} {}", official.kind);
        if ours.kind != official.kind {
            self.mismatch(format!(
                "{place}: kind: official {}, bamboo {}",
                official.kind, ours.kind
            ));
        }
        if ours.removed != official.removed {
            self.mismatch(format!(
                "{place}: removed: official {}, bamboo {}",
                official.removed, ours.removed
            ));
        }
        if ours.on_ground != official.on_ground {
            self.mismatch(format!(
                "{place}: onGround: official {}, bamboo {}",
                official.on_ground, ours.on_ground
            ));
        }
        self.bits(&place, "x", official.x, ours.x);
        self.bits(&place, "y", official.y, ours.y);
        self.bits(&place, "z", official.z, ours.z);
        self.bits(&place, "dx", official.dx, ours.dx);
        self.bits(&place, "dy", official.dy, ours.dy);
        self.bits(&place, "dz", official.dz, ours.dz);
        if ours.block != official.block {
            self.mismatch(format!(
                "{place}: block: official {}, bamboo {}",
                official.block, ours.block
            ));
        }
        if ours.fuse != official.fuse {
            self.mismatch(format!(
                "{place}: fuse: official {}, bamboo {}",
                official.fuse, ours.fuse
            ));
        }
        if ours.item != official.item {
            self.mismatch(format!(
                "{place}: item: official {}, bamboo {}",
                official.item, ours.item
            ));
        }
        if ours.count != official.count {
            self.mismatch(format!(
                "{place}: count: official {}, bamboo {}",
                official.count, ours.count
            ));
        }
        if ours.age != official.age {
            self.mismatch(format!(
                "{place}: age: official {}, bamboo {}",
                official.age, ours.age
            ));
        }
        if ours.pickup != official.pickup {
            self.mismatch(format!(
                "{place}: pickup: official {}, bamboo {}",
                official.pickup, ours.pickup
            ));
        }
        if ours.health != official.health {
            self.mismatch(format!(
                "{place}: health: official {}, bamboo {}",
                official.health, ours.health
            ));
        }
        self.field(&place, "mobHealth", official.mob_health, ours.mob_health);
        self.field(&place, "deathTime", official.death_time, ours.death_time);
        self.field(&place, "entityType", official.entity_type, ours.entity_type);
        self.field(&place, "status", official.status, ours.status);
        self.field(&place, "hurtTime", official.hurt_time, ours.hurt_time);
        self.field(&place, "hurtDir", official.hurt_dir, ours.hurt_dir);
        self.field(&place, "damage", official.damage, ours.damage);
        self.field(&place, "yaw", official.yaw, ours.yaw);
        self.field(
            &place,
            "eyeInWater",
            official.eye_in_water,
            ours.eye_in_water,
        );
        self.field(&place, "waterLevel", official.water_level, ours.water_level);
        self.field(&place, "lastYd", official.last_yd, ours.last_yd);
        self.field(
            &place,
            "landFriction",
            official.land_friction,
            ours.land_friction,
        );
        self.field(
            &place,
            "outOfControl",
            official.out_of_control,
            ours.out_of_control,
        );
        self.field(&place, "paddle0", official.paddle0, ours.paddle0);
        self.field(&place, "paddle1", official.paddle1, ours.paddle1);
        self.field(&place, "passengers", &official.passengers, &ours.passengers);
        self.field(&place, "chest", &official.chest, &ours.chest);
    }

    fn field<T: std::fmt::Debug + PartialEq>(
        &mut self,
        place: &str,
        name: &str,
        official: T,
        ours: T,
    ) {
        if official != ours {
            self.mismatch(format!(
                "{place}: {name}: official {official:?}, bamboo {ours:?}"
            ));
        }
    }

    fn bits(&mut self, place: &str, field: &str, official: i64, ours: i64) {
        if official != ours {
            self.mismatch(format!(
                "{place}: {field}: official {official:#x} ({}), bamboo {ours:#x} ({})",
                f64::from_bits(official as u64),
                f64::from_bits(ours as u64)
            ));
        }
    }

    fn compare_blocks(&mut self, name: &str, index: usize, world: &World, official: &[[i32; 4]]) {
        let expected: BTreeSet<[i32; 4]> = official.iter().copied().collect();
        for block in &expected {
            let state = world.block_state(BlockPos::new(block[0], block[1], block[2]));
            if state.0 as i32 != block[3] {
                self.mismatch(format!(
                    "{name} step {index}: block {},{},{}: official {}, bamboo {}",
                    block[0], block[1], block[2], block[3], state.0
                ));
            }
        }
        let (min, max) = scan_box(official);
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                for x in min[0]..=max[0] {
                    let state = world.block_state(BlockPos::new(x, y, z));
                    if state.is_air() {
                        continue;
                    }
                    if !expected
                        .iter()
                        .any(|block| block[0] == x && block[1] == y && block[2] == z)
                    {
                        self.mismatch(format!(
                            "{name} step {index}: extra block {x},{y},{z} state {}",
                            state.0
                        ));
                    }
                }
            }
        }
    }

    /// 矿车场景：用方块层实体 tick 重放官方 `OldMinecartBehavior`，逐刻比较
    /// 位置、速度和落地标记。
    ///
    /// Minecart scenes: replay official `OldMinecartBehavior` with the block-layer
    /// entity tick and compare position, velocity and grounding each tick.
    fn replay_minecart(&mut self, case: &Case) {
        let Some(kind) =
            mc_bamboo_blocks::entity::minecart::MinecartKind::from_entity_type(case.entity_type)
        else {
            self.mismatch(format!("{}: unknown minecart type", case.name));
            return;
        };
        let mut level = PhysicsLevel::new(case.level_seed);
        level.entities = Entities::with_next_id(case.first_entity_id);
        let blocks = &case.blocks[..case.blocks.len().saturating_sub(usize::from(
            self.break_name.as_deref() == Some("minecart-blocks"),
        ))];
        level.place(blocks);
        if let Some([x, y, z, item, count]) = case.minecart_hopper_source {
            let pos = BlockPos::new(x, y, z);
            level.with_container(pos, &mut |container| {
                container.set(0, ItemStack::new(item, count));
            });
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let broken_kind = if self.break_name.as_deref() == Some("minecart-type") {
            mc_bamboo_blocks::entity::minecart::MinecartKind::Chest
        } else {
            kind
        };
        let pos_x = case.px
            + if self.break_name.as_deref() == Some("minecart-pos") {
                0.5
            } else {
                0.0
            };
        let vz = case.vz
            * if self.break_name.as_deref() == Some("minecart-velocity") {
                1.5
            } else {
                1.0
            };
        let id = world.spawn_entity(Entity::minecart(
            broken_kind,
            Vec3::new(pos_x, case.py, case.pz),
        ));
        world.with_entity_mut(id, &mut |entity| {
            entity.delta = Vec3::new(case.vx, case.vy, vz);
            entity.random = JavaRandom::new(case.entity_seed);
            if let EntityKind::Minecart(cart) = &mut entity.kind {
                cart.fuel = case.fuel;
                cart.push = Vec3::new(case.push_x, 0.0, case.push_z);
                if cart.is_container() {
                    for &[slot, item, count] in &case.chest {
                        if let Some(stack) = cart.items.get_mut(slot as usize) {
                            *stack = ItemStack::new(item, count);
                        }
                    }
                }
                if self.break_name.as_deref() == Some("minecart-hopper-suck")
                    && cart.kind() == mc_bamboo_blocks::entity::minecart::MinecartKind::Hopper
                {
                    cart.enabled = false;
                }
            }
            if self.break_name.as_deref() == Some("minecart-onground") {
                entity.on_ground = true;
            }
        });
        for extra in &case.extras {
            spawn_ground_item(
                &mut world,
                extra.x,
                extra.y,
                extra.z,
                extra.item,
                extra.count,
                case.pickup_delay.unwrap_or(10),
            );
        }
        if let Some(animal) = &case.minecart_animal {
            use mc_bamboo_blocks::entity::mob::MobType;
            use mc_bamboo_data::registries::entity_type::{COW, PIG};
            let kind = match animal.entity_type {
                COW => MobType::Cow,
                PIG => MobType::Pig,
                _ => {
                    self.mismatch(format!("{}: unknown minecart animal", case.name));
                    return;
                }
            };
            let uid = world.spawn_entity(Entity::by_mob_type(
                kind,
                Vec3::new(animal.x, 64.0, animal.z),
            ));
            world.with_entity_mut(uid, &mut |entity| {
                entity.with_mob(|_, mob| mob.no_ai = true);
            });
        }
        if case.steps.is_empty() {
            self.mismatch(format!("{}: no steps", case.name));
            return;
        }
        let mut hoppers = Vec::new();
        if let Some([x, y, z, _, _]) = case.minecart_hopper_source {
            let pos = BlockPos::new(x, y, z);
            world.set_block_entity(Box::new(HopperEntity::new(pos)));
            hoppers.push(pos);
        }
        self.compare_step(&case.name, 0, &mut world, None, &case.steps[0], &hoppers);
        for (index, step) in case.steps.iter().enumerate().skip(1) {
            if case.save_at >= 0 && index - 1 == case.save_at as usize {
                minecart_archive_roundtrip(&mut world, id);
            }
            let mut ticked = if case.minecart_animal.is_some() {
                world.tick_entities();
                world.live_entities()
            } else {
                world.tick_entities_kept()
            };
            if !hoppers.is_empty() {
                world.tick_block_entities();
                refresh_after_hopper(&mut world, &mut ticked);
            }
            self.steps += 1;
            self.compare_step(&case.name, index, &mut world, Some(&ticked), step, &hoppers);
            if self.mismatches.len() >= 12 {
                return;
            }
        }
    }

    /// 船场景：用方块层实体 tick 重放官方 `AbstractBoat.tick`，逐刻比较位置、
    /// 速度、状态、伤害、乘客和箱内物品。`saveAt` 那一步把船走一遍
    /// `archive::write_entity` → `read_entity`，验证存档往返不丢状态。
    ///
    /// Boat scene: replay `AbstractBoat.tick` with the block-layer entity tick and
    /// compare position, velocity, status, damage, passengers and chest contents.
    /// At `saveAt` the boat goes through an archive write/read round trip.
    fn replay_boat(&mut self, case: &Case) {
        self.boat_only = true;
        let mut level = PhysicsLevel::new(case.level_seed);
        level.entities = Entities::with_next_id(case.first_entity_id);
        level.place(&case.blocks);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(
            case.entity_type,
            Vec3::new(case.px, case.py, case.pz),
        ));
        world.with_entity_mut(boat, &mut |entity| {
            entity.delta = Vec3::new(case.vx, case.vy, case.vz);
            entity.y_rot = case.yaw;
            entity.remaining_fire_ticks = case.initial_fire;
            entity.random = JavaRandom::new(case.entity_seed);
            if let EntityKind::Boat(data) = &mut entity.kind {
                data.damage = case.initial_damage;
                if let Some(chest) = &mut data.chest {
                    for &[slot, item, count] in &case.chest {
                        if let Some(stack) = chest.items.get_mut(slot as usize) {
                            *stack = ItemStack::new(item, count);
                        }
                    }
                }
            }
        });
        for &[x, y, z] in &case.animals {
            world.spawn_entity(Entity::cow(Vec3::new(x, y, z)));
        }
        if case.steps.is_empty() {
            self.mismatch(format!("{}: no steps", case.name));
            return;
        }
        let hoppers: Vec<BlockPos> = Vec::new();
        self.compare_step(&case.name, 0, &mut world, None, &case.steps[0], &hoppers);
        for (index, step) in case.steps.iter().enumerate().skip(1) {
            if case.save_at >= 0 && index - 1 == case.save_at as usize {
                boat_archive_roundtrip(&mut world, boat);
            }
            let ticked = world.tick_entities_kept();
            self.steps += 1;
            self.compare_step(&case.name, index, &mut world, Some(&ticked), step, &hoppers);
            if self.mismatches.len() >= 12 {
                return;
            }
        }
    }

    /// 官方 `ExperienceOrb.playerTouch` 与游戏层拾取逻辑逐刻逐字段比较。
    ///
    /// Compares official `ExperienceOrb.playerTouch` with the game-layer pickup
    /// logic field by field, tick by tick.
    fn replay_orb(&mut self, case: &Case) {
        let ticks = case.orb_steps.len().saturating_sub(1) as i32;
        let ours = mc_bamboo_game::replay_orb_pickup(
            case.orb_value,
            case.orb_count,
            case.orb_delay,
            case.orb_damage,
            case.orb_mending,
            case.orb_level,
            case.orb_progress as u32,
            case.orb_total,
            case.orb_seed,
            ticks,
            case.orb_spectator,
        );
        if ours.len() != case.orb_steps.len() {
            self.mismatch(format!(
                "{}: official {} steps, bamboo {}",
                case.name,
                case.orb_steps.len(),
                ours.len()
            ));
            return;
        }
        for (index, (want, got)) in case.orb_steps.iter().zip(&ours).enumerate() {
            self.steps += 1;
            if want != got {
                self.mismatch(format!(
                    "{} step {index}: official {want:?}, bamboo {got:?}",
                    case.name
                ));
            }
        }
    }

    /// 船第二期的四个静态事实逐项和官方比：标题翻译键、重叠容器的随机抽取、
    /// 生物落位按原始位、运输船整棵 NBT 的键和值。
    ///
    /// Compare all four boat facts: translation key, random overlap pick and
    /// landing doubles by raw bits, and the full chest-boat NBT tree.
    fn replay_save_round_trip(&mut self, case: &SaveRoundTrip) {
        let (official, reloaded) = match (
            mc_bamboo_nbt::parse_snbt(&case.nbt),
            mc_bamboo_nbt::parse_snbt(&case.reloaded),
        ) {
            (Ok(official), Ok(reloaded)) => (official, reloaded),
            other => {
                self.mismatch(format!("{}: SNBT does not parse: {other:?}", case.name));
                return;
            }
        };
        let ours = mc_bamboo_blocks::archive::read_entity(&official, 1)
            .map_err(|error| format!("{error:?}"))
            .and_then(|row| row.ok_or_else(|| "unknown id".to_owned()))
            .and_then(|row| {
                mc_bamboo_blocks::archive::write_entity(&row).map_err(|error| format!("{error:?}"))
            });
        let ours = match ours {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{}: bamboo round trip failed: {error}", case.name));
                return;
            }
        };
        let expected = canonical_tag(&reloaded);
        let actual = canonical_tag(&ours);
        let Tag::Compound(entries) = &expected else {
            self.mismatch(format!("{}: official save is not a compound", case.name));
            return;
        };
        for (key, _) in entries {
            self.steps += 1;
            let mut want = save_field(&expected, key).cloned();
            let mut got = save_field(&actual, key).cloned();
            if key == "attributes" {
                // 官方 `AttributeMap` 是按 `Holder` 身份哈希排的 `Object2ObjectOpenHashMap`，
                // 列表顺序每个 JVM 都可能不同；按 `id` 排好再比内容。
                // Vanilla's `AttributeMap` is an `Object2ObjectOpenHashMap` keyed by identity
                // hashes, so the list order varies per JVM; sort by `id` and compare contents.
                want = want.map(|tag| sort_attribute_list(&tag));
                got = got.map(|tag| sort_attribute_list(&tag));
            }
            if want != got {
                self.mismatch(format!(
                    "{} NBT {key}: official {want:?}, bamboo {got:?}",
                    case.name
                ));
            }
        }
        if let Tag::Compound(ours) = &actual {
            for (key, _) in ours {
                if save_field(&expected, key).is_none() {
                    self.mismatch(format!(
                        "{} NBT {key}: bamboo writes an extra key",
                        case.name
                    ));
                }
            }
        }
        println!("{}: save round trip compared", case.name);
    }

    fn replay_boat_facts(&mut self, facts: &BoatFacts) {
        let official = match mc_bamboo_nbt::parse_snbt(&facts.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!(
                    "boat facts: official NBT does not parse: {error:?}"
                ));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&facts.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!(
                    "boat facts: reloaded NBT does not parse: {error:?}"
                ));
                return;
            }
        };
        if canonical_tag(&official) != canonical_tag(&reloaded) {
            self.mismatch(format!(
                "boat facts: official save/load changed the NBT: {} vs {}",
                official.to_snbt(),
                reloaded.to_snbt()
            ));
        }
        let ours = match mc_bamboo_game::boat_facts::replay_boat_facts(&facts.nbt, 7) {
            Ok(sample) => sample,
            Err(error) => {
                self.mismatch(format!("boat facts: bamboo replay failed: {error}"));
                return;
            }
        };
        let ours_reloaded = match mc_bamboo_nbt::parse_snbt(&ours.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("boat facts: bamboo NBT does not parse: {error:?}"));
                return;
            }
        };
        let checks = [
            ("title", facts.title.clone(), ours.title.clone()),
            (
                "entity type",
                facts.entity_type.to_string(),
                mc_bamboo_data::registries::entity_type::OAK_CHEST_BOAT.to_string(),
            ),
            (
                "selected item",
                facts.selected_item.to_string(),
                ours.selected_item.to_string(),
            ),
            (
                "random draw",
                format!("{} -> {}", facts.seed_before, facts.seed_after),
                format!("{} -> {}", ours.seed_before, ours.seed_after),
            ),
            ("land x", facts.land_x.to_string(), ours.land_x.to_string()),
            ("land y", facts.land_y.to_string(), ours.land_y.to_string()),
            ("land z", facts.land_z.to_string(), ours.land_z.to_string()),
        ];
        for (name, expected, actual) in checks {
            self.steps += 1;
            if expected != actual {
                self.mismatch(format!(
                    "boat facts {name}: official {expected}, bamboo {actual}"
                ));
            }
        }
        let expected = canonical_tag(&official);
        let actual = canonical_tag(&ours_reloaded);
        for key in [
            "Air",
            "Fire",
            "Invulnerable",
            "Items",
            "Motion",
            "OnGround",
            "PortalCooldown",
            "Pos",
            "Rotation",
            "UUID",
            "fall_distance",
        ] {
            self.steps += 1;
            let want = save_field(&expected, key);
            let got = save_field(&actual, key);
            if want != got {
                self.mismatch(format!(
                    "boat facts NBT {key}: official {want:?}, bamboo {got:?}"
                ));
            }
        }
        let want_keys = nbt_keys(&expected);
        let got_keys = nbt_keys(&actual);
        self.steps += 1;
        if want_keys != got_keys {
            self.mismatch(format!(
                "boat facts NBT keys: official {want_keys:?}, bamboo {got_keys:?}"
            ));
        }
    }

    fn replay_command_minecart(&mut self, scene: &CommandMinecart) -> Result<(), String> {
        let steps = mc_bamboo_game::replay_command_minecart(&scene.command, scene.track)?;
        self.field("command minecart", "steps", scene.steps.len(), steps.len());
        for (tick, (want, got)) in scene.steps.iter().zip(steps).enumerate() {
            self.steps += 1;
            let at = format!("command minecart step {tick}");
            let nbt = mc_bamboo_nbt::parse_snbt(&want.nbt).map_err(|error| format!("{error:?}"))?;
            for key in [
                "Rotation",
                "Command",
                "SuccessCount",
                "TrackOutput",
                "LastOutput",
                "UpdateLastExecution",
                "LastExecution",
            ] {
                self.field(&at, key, save_field(&nbt, key), save_field(&got.nbt, key));
            }
            self.field(&at, "detector signal", want.signal, got.signal);
            self.field(&at, "following cart Y", want.follower, got.follower);
            let chat = want
                .chat
                .iter()
                .map(|[message, name]| {
                    let message =
                        mc_bamboo_nbt::parse_snbt(message).map_err(|error| format!("{error:?}"))?;
                    let name =
                        mc_bamboo_nbt::parse_snbt(name).map_err(|error| format!("{error:?}"))?;
                    Ok::<_, String>((canonical_tag(&message), canonical_tag(&name)))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let got_chat: Vec<_> = got
                .chat
                .iter()
                .map(|(message, name)| (canonical_tag(message), canonical_tag(name)))
                .collect();
            self.field(&at, "chat", chat, got_chat);
        }
        Ok(())
    }

    /// 用游戏层的 `/summon`、实体阶段和方块实体编解码重放，整棵树按排好键序的
    /// NBT 字节逐字节比较。
    ///
    /// Replays through the game layer's `/summon`, entity phase and block-entity codec,
    /// and compares the whole tree as NBT bytes with sorted keys.
    fn replay_falling_block_data(&mut self, scene: &FallingBlockData) -> Result<(), String> {
        self.steps += 1;
        let (state, nbt, removed) =
            mc_bamboo_game::replay_falling_block_data(&scene.summon, &scene.blocks, scene.land);
        let at = format!("falling block data {}", scene.name);
        self.field(&at, "state", scene.state, state);
        self.field(&at, "removed", scene.removed, removed);
        let want = scene
            .nbt
            .as_deref()
            .map(mc_bamboo_nbt::parse_snbt)
            .transpose()
            .map_err(|error| format!("{at}: {error:?}"))?;
        let bytes = |tag: &Option<Tag>| {
            tag.as_ref().map(|tag| {
                let mut out = Vec::new();
                canonical_tag(tag).write_named("", &mut out);
                out
            })
        };
        if bytes(&want) != bytes(&nbt) {
            self.mismatch(format!(
                "{at}: block entity: official {:?}, bamboo {:?}",
                want.as_ref().map(canonical_tag),
                nbt.as_ref().map(canonical_tag)
            ));
        }
        Ok(())
    }

    fn replay_spawner_minecart(&mut self, scene: &SpawnerMinecart) -> Result<(), String> {
        use mc_bamboo_blocks::Effect;
        use mc_bamboo_blocks::archive::{read_entity, write_entity};
        use mc_bamboo_game::{ReplayPlayerSetup, ReplayPlayers};

        let mut level = PhysicsLevel::new(1);
        level.place(&scene.blocks);
        level.players = ReplayPlayers::new(
            2,
            &[ReplayPlayerSetup {
                id: 1,
                uuid: 1,
                name: "Witness".to_owned(),
                position: Vec3::new(8.5, 64.0, 8.5),
                health: 20.0,
                seed: 1,
                creative: false,
            }],
        )
        .views();
        let before =
            mc_bamboo_nbt::parse_snbt(&scene.before).map_err(|error| format!("{error:?}"))?;
        let after =
            mc_bamboo_nbt::parse_snbt(&scene.after).map_err(|error| format!("{error:?}"))?;
        let row = read_entity(&before, 0)
            .map_err(|error| error.to_string())?
            .ok_or("spawner cart did not load")?;
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let uid = world.spawn_entity(row.into_entity());
        world.tick_entities();
        self.steps += 1;
        let saved = write_entity(&world.entity(uid).ok_or("spawner cart disappeared")?.split())
            .map_err(|error| error.to_string())?;
        let key_fields = |tag: &Tag, key| save_field(tag, key).map(canonical_tag);
        for key in [
            "Delay",
            "SpawnCount",
            "SpawnData",
            "SpawnPotentials",
            "MinSpawnDelay",
            "MaxSpawnDelay",
            "MaxNearbyEntities",
            "RequiredPlayerRange",
            "SpawnRange",
        ] {
            self.field(
                "spawner minecart",
                key,
                key_fields(&after, key),
                key_fields(&saved, key),
            );
        }
        let mobs: Vec<_> = world
            .live_entities()
            .into_iter()
            .filter_map(|entity| {
                let mob = entity.kind.mob()?;
                Some([
                    i64::from(mob.mob_type.entity_type()),
                    entity.position.x.to_bits() as i64,
                    entity.position.y.to_bits() as i64,
                    entity.position.z.to_bits() as i64,
                ])
            })
            .collect();
        self.field("spawner minecart", "spawned mobs", &scene.mobs, &mobs);
        self.field(
            "spawner minecart",
            "world random",
            scene.seed,
            world.random().seed(),
        );
        let mut level_events = Vec::new();
        let mut cart_events = Vec::new();
        for effect in world.drain_effects() {
            match effect {
                Effect::LevelEvent {
                    event, pos, data, ..
                } => level_events.push([event, pos.x, pos.y, pos.z, data]),
                Effect::EntityEvent { entity, event } if entity == uid => cart_events.push(event),
                _ => {}
            }
        }
        self.field(
            "spawner minecart",
            "level events",
            &scene.level_events,
            &level_events,
        );
        self.field(
            "spawner minecart",
            "cart events",
            &scene.cart_events,
            &cart_events,
        );
        Ok(())
    }

    /// 用生产代码的 `dispatch` 重放一次发射器放船，逐项比官方生成的实体。
    ///
    /// Replay one boat dispense through the production `dispatch` and compare
    /// every reported field with the official entity.
    fn replay_dispenser_boat(&mut self, scene: &DispenserBoat) -> Result<(), String> {
        let parse = |raw: &str| {
            mc_bamboo_nbt::parse_snbt(raw)
                .map(|tag| canonical_tag(&tag))
                .map_err(|error| format!("{error:?}"))
        };
        let mut level = PhysicsLevel::new(1);
        level.entities = Entities::with_next_id(FIRST_ITEM_ID);
        level.entities.set_entity_seed_source(JavaRandom::new(
            mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED,
        ));
        level.place(&[[1, 64, 0, mc_bamboo_data::blocks::WATER as i32]]);
        let mut stack = ItemStack::new(mc_bamboo_data::items::OAK_CHEST_BOAT, 2);
        let mut patch = ComponentPatch::new();
        let name = mc_bamboo_protocol::components::text::checked_component(&parse(&scene.name)?)
            .ok_or("官方船名字不是文本组件")?;
        patch.put(
            kinds::CUSTOM_NAME,
            mc_bamboo_protocol::components::PatchEntry::Set(
                mc_bamboo_protocol::components::ComponentValue::CustomName(name),
            ),
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
        let mut ticks = BlockTicks::default();
        let left = {
            let mut world = World::new(&mut level, &mut ticks);
            mc_bamboo_blocks::dispense::execute_at(
                &mut world,
                BlockPos::new(0, 64, 0),
                mc_bamboo_core::Direction::East,
                stack,
            )
        };
        let boats: Vec<_> = level
            .entities
            .iter()
            .filter(|entity| matches!(entity.kind, EntityKind::Boat(_)))
            .collect();
        if boats.len() != 1 {
            return Err(format!("发射器放船生成了 {} 艘", boats.len()));
        }
        let boat = boats[0].clone();
        let EntityKind::Boat(data) = &boat.kind else {
            unreachable!()
        };
        self.steps += 8;
        let at = "dispenser boat";
        let saved_x = if self.break_name.as_deref() == Some("dispenser-boat-position") {
            (boat.position.x + 0.25).to_bits()
        } else {
            boat.position.x.to_bits()
        };
        let boat_type = if self.break_name.as_deref() == Some("dispenser-boat-type") {
            mc_bamboo_data::registries::entity_type::OAK_BOAT
        } else {
            data.entity_type
        };
        self.field(at, "entity type", scene.entity_type, boat_type);
        self.field(at, "x", scene.x, saved_x);
        self.field(at, "y", scene.y, boat.position.y.to_bits());
        self.field(at, "z", scene.z, boat.position.z.to_bits());
        self.field(at, "yaw", scene.yaw, boat.y_rot.to_bits());
        self.field(at, "left", scene.left, left.count);
        self.field(
            at,
            "name",
            parse(&scene.name)?,
            data.custom_name
                .as_ref()
                .map(canonical_tag)
                .unwrap_or(mc_bamboo_nbt::Tag::String(String::new())),
        );
        let saved = mc_bamboo_blocks::archive::write_entity(&boat.clone().split())
            .map_err(|error| error.to_string())?;
        self.field(at, "save", parse(&scene.nbt)?, canonical_tag(&saved));
        Ok(())
    }

    fn replay_named_vehicle(&mut self, scene: &NamedVehicle) -> Result<(), String> {
        fn parse(raw: &str) -> Result<Tag, String> {
            mc_bamboo_nbt::parse_snbt(raw)
                .map(|tag| canonical_tag(&tag))
                .map_err(|error| format!("{error:?}"))
        }
        let at = format!("named vehicle item {}", scene.item);
        let got =
            mc_bamboo_game::boat_facts::replay_named_vehicle(scene.item, &parse(&scene.name)?)?;
        self.steps += 1;
        self.field(
            &at,
            "menu title",
            parse(&scene.title)?,
            canonical_tag(&got.title),
        );
        self.field(
            &at,
            "placed save",
            parse(&scene.placed)?,
            canonical_tag(&got.placed),
        );
        self.field(
            &at,
            "visible save",
            parse(&scene.visible)?,
            canonical_tag(&got.visible),
        );
        self.field(
            &at,
            "reloaded save",
            parse(&scene.reloaded)?,
            canonical_tag(&got.reloaded),
        );
        self.field(
            &at,
            "metadata name",
            parse(&scene.metadata_name)?,
            canonical_tag(&got.metadata_name),
        );
        self.field(
            &at,
            "metadata visible",
            scene.metadata_visible,
            got.metadata_visible,
        );
        let drops = scene
            .drops
            .iter()
            .map(|(item, name)| Ok::<_, String>((*item, name.as_deref().map(parse).transpose()?)))
            .collect::<Result<Vec<_>, _>>()?;
        let got_drops: Vec<_> = got
            .drops
            .iter()
            .map(|(item, name)| (*item, name.as_ref().map(canonical_tag)))
            .collect();
        self.field(&at, "drops", drops, got_drops);
        Ok(())
    }

    fn mismatch(&mut self, message: String) {
        self.mismatch_total += 1;
        if self.mismatches.len() < 12 {
            self.mismatches.push(message);
        }
    }

    fn finish(self) -> Result<(), String> {
        if !self.ended {
            return Err("entity oracle stopped before the end line".to_owned());
        }
        if !self.boat_facts {
            return Err("entity oracle did not report the boat facts".to_owned());
        }
        if let Some(name) = &self.break_name {
            if self.mismatches.is_empty() {
                return Err(format!(
                    "entity oracle self-test ({name}) detected no deliberate break"
                ));
            }
            println!(
                "entity oracle self-test ({name}): detector works ({} mismatches)",
                self.mismatch_total
            );
            return Ok(());
        }
        if !self.mismatches.is_empty() {
            return Err(format!(
                "entity oracle: {} mismatches\n{}",
                self.mismatch_total,
                self.mismatches.join("\n")
            ));
        }
        println!(
            "ENTITY ORACLE: {} cases, {} steps, 0 mismatches",
            self.cases, self.steps
        );
        Ok(())
    }
}

/// 矿车存档往返：写出 NBT、读回实体、放回实体表，再继续逐刻比较。
///
/// Minecart archive round trip: write NBT, read the row back, replace the entity
/// and keep comparing tick by tick.
fn minecart_archive_roundtrip(world: &mut World, id: i32) {
    let Some(entity) = world.entity(id) else {
        return;
    };
    let row = entity.split();
    let Ok(tag) = mc_bamboo_blocks::archive::write_entity(&row) else {
        return;
    };
    let Ok(Some(restored)) = mc_bamboo_blocks::archive::read_entity(&tag, id) else {
        return;
    };
    let mut restored = Some(restored.into_entity());
    world.with_listed_entity_mut(id, &mut |entity| {
        if let Some(value) = restored.take() {
            *entity = value;
        }
    });
}

/// 运输船存档往返：和运输矿车走同一段读回逻辑。
fn boat_archive_roundtrip(world: &mut World, boat: i32) {
    minecart_archive_roundtrip(world, boat);
}

/// 复合标签按键名排序，列表顺序保留；官方 `CompoundTag.toString()` 也按键排序。
fn canonical_tag(tag: &Tag) -> Tag {
    match tag {
        Tag::Compound(entries) => {
            let mut sorted: Vec<_> = entries
                .iter()
                .map(|(name, value)| (name.clone(), canonical_tag(value)))
                .collect();
            sorted.sort_by(|left, right| left.0.cmp(&right.0));
            Tag::Compound(sorted)
        }
        Tag::List(items) => Tag::List(items.iter().map(canonical_tag).collect()),
        other => other.clone(),
    }
}

/// 生物存档的 `attributes` 列表按每项的 `id` 排序。
///
/// Sorts a mob save's `attributes` list by each entry's `id`.
fn sort_attribute_list(tag: &Tag) -> Tag {
    let Tag::List(items) = tag else {
        return tag.clone();
    };
    let mut items = items.clone();
    items.sort_by(|left, right| {
        let id = |item: &Tag| match save_field(item, "id") {
            Some(Tag::String(id)) => id.clone(),
            _ => String::new(),
        };
        id(left).cmp(&id(right))
    });
    Tag::List(items)
}

fn save_field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn nbt_keys(tag: &Tag) -> Vec<&str> {
    match tag {
        Tag::Compound(entries) => {
            let mut keys: Vec<_> = entries.iter().map(|(name, _)| name.as_str()).collect();
            keys.sort_unstable();
            keys
        }
        _ => Vec::new(),
    }
}

fn entity_key(entity: &OfficialEntity) -> (String, i64, i64, i64, bool) {
    (
        entity.kind.clone(),
        entity.x,
        entity.y,
        entity.z,
        entity.removed,
    )
}

fn ours_entities(world: &World, ticked: Option<&[Entity]>) -> Vec<OfficialEntity> {
    // `None` 表示还没 tick，用世界上活着的实体。tick 之后的列表里有刚被丢掉的，空列表就是真的没有。
    // `None` means nothing has ticked yet, so use the live entities.
    // After a tick the list also contains the ones just discarded. An empty list means none.
    let listed = match ticked {
        None => world.live_entities(),
        Some(ticked) => ticked.to_vec(),
    };
    listed.into_iter().map(snap_of).collect()
}

/// 船实体的逐刻状态；非船实体全用默认值（和 Java 侧没有输出这些字段一致）。
#[derive(Clone)]
struct BoatSnapshot {
    entity_type: i32,
    status: i32,
    hurt_time: i32,
    hurt_dir: i32,
    damage: i32,
    yaw: i32,
    eye_in_water: bool,
    water_level: i64,
    last_yd: i64,
    land_friction: i32,
    out_of_control: i32,
    paddle0: i32,
    paddle1: i32,
    passengers: Vec<i32>,
    chest: Vec<[i32; 3]>,
}

fn boat_snapshot(entity: &Entity) -> BoatSnapshot {
    let mut result = BoatSnapshot {
        entity_type: -1,
        status: -1,
        hurt_time: -1,
        hurt_dir: -1,
        damage: -1,
        yaw: -1,
        eye_in_water: false,
        water_level: -1,
        last_yd: -1,
        land_friction: -1,
        out_of_control: -1,
        paddle0: -1,
        paddle1: -1,
        passengers: Vec::new(),
        chest: Vec::new(),
    };
    match &entity.kind {
        EntityKind::Boat(boat) => {
            use mc_bamboo_blocks::entity::boat::Status;
            result.entity_type = boat.entity_type;
            result.status = match boat.status {
                Status::InWater => 0,
                Status::UnderWater => 1,
                Status::UnderFlowingWater => 2,
                Status::OnLand => 3,
                Status::InAir => 4,
            };
            if let Some(data) = &boat.chest {
                for (slot, stack) in data.items.iter().enumerate() {
                    if !stack.is_empty() {
                        result.chest.push([slot as i32, stack.item, stack.count]);
                    }
                }
            }
            result.hurt_time = boat.hurt_time;
            result.hurt_dir = boat.hurt_dir;
            result.damage = boat.damage.to_bits() as i32;
            result.yaw = entity.y_rot.to_bits() as i32;
            result.eye_in_water = boat.eye_in_water;
            result.water_level = boat.water_level.to_bits() as i64;
            result.last_yd = boat.last_yd.to_bits() as i64;
            result.land_friction = boat.land_friction.to_bits() as i32;
            result.out_of_control = boat.out_of_control_ticks.to_bits() as i32;
            result.paddle0 = boat.paddle_positions[0].to_bits() as i32;
            result.paddle1 = boat.paddle_positions[1].to_bits() as i32;
            result.passengers = entity.passengers.to_vec();
        }
        EntityKind::Mob(mob) => {
            result.hurt_time = mob.hurt_time;
        }
        EntityKind::Minecart(cart) => {
            result.entity_type = cart.entity_type;
            result.passengers = entity.passengers.to_vec();
            if cart.is_container() {
                for (slot, stack) in cart.items.iter().enumerate() {
                    if !stack.is_empty() {
                        result.chest.push([slot as i32, stack.item, stack.count]);
                    }
                }
            }
        }
        _ => {}
    }
    result
}

fn snap_of(entity: Entity) -> OfficialEntity {
    let boat = boat_snapshot(&entity);
    let (mob_health, death_time) = match &entity.kind {
        EntityKind::Mob(mob) => (mob.health.to_bits() as i32, mob.death_time),
        _ => (-1, -1),
    };
    let (kind, block, fuse, item, count, age, pickup, health) = match entity.kind {
        EntityKind::FallingBlock(data) => (
            "falling".to_owned(),
            data.state.0 as i32,
            -1,
            -1,
            0,
            -1,
            -1,
            -1,
        ),
        EntityKind::Tnt(data) => ("tnt".to_owned(), -1, data.fuse, -1, 0, -1, -1, -1),
        EntityKind::Item(data) => (
            "item".to_owned(),
            -1,
            -1,
            data.stack.item,
            data.stack.count,
            data.age,
            data.pickup_delay,
            data.health,
        ),
        EntityKind::Arrow(_) => ("arrow".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::LlamaSpit(_) => ("llama_spit".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Egg(_) => ("egg".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::SplashPotion(potion) => (
            match potion.variant {
                mc_bamboo_blocks::entity::splash_potion::PotionVariant::Splash => "splash_potion",
                mc_bamboo_blocks::entity::splash_potion::PotionVariant::Lingering => {
                    "lingering_potion"
                }
            }
            .to_owned(),
            -1,
            -1,
            -1,
            0,
            -1,
            -1,
            -1,
        ),
        EntityKind::SmallFireball(_) => ("small_fireball".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::LargeFireball(_) => ("fireball".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::AreaEffectCloud(_) => {
            ("area_effect_cloud".to_owned(), -1, -1, -1, 0, -1, -1, -1)
        }
        EntityKind::Mob(_) => ("mob".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::LightningBolt(_) => ("lightning_bolt".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::OminousItemSpawner(_) => {
            ("ominous_item_spawner".to_owned(), -1, -1, -1, 0, -1, -1, -1)
        }
        EntityKind::WindCharge(_) => ("wind_charge".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::WitherSkull(_) => ("wither_skull".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::DragonFireball(_) => ("dragon_fireball".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::ShulkerBullet(_) => ("shulker_bullet".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::FireworkRocket(_) => ("firework_rocket".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::LeashKnot(_) => ("leash_knot".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Boat(_) => ("boat".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::EvokerFangs(_) => ("evoker_fangs".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Painting(_) => ("painting".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::ItemFrame(frame) => (
            if frame.glowing {
                "glow_item_frame".to_owned()
            } else {
                "item_frame".to_owned()
            },
            -1,
            -1,
            -1,
            0,
            -1,
            -1,
            -1,
        ),
        EntityKind::ExperienceOrb(data) => (
            "experience_orb".to_owned(),
            -1,
            -1,
            -1,
            data.count,
            data.age,
            -1,
            data.health,
        ),
        EntityKind::FishingHook(_) => ("fishing_bobber".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Minecart(cart) => (
            mc_bamboo_data::registries::entity_type::name_of(cart.entity_type)
                .unwrap_or("minecraft:minecart")
                .strip_prefix("minecraft:")
                .unwrap_or("minecart")
                .to_owned(),
            -1,
            -1,
            -1,
            0,
            -1,
            -1,
            -1,
        ),
        EntityKind::EyeOfEnder(_) => ("eye_of_ender".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::EndCrystal(_) => ("end_crystal".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Decor(_) => ("decor".to_owned(), -1, -1, -1, 0, -1, -1, -1),
        EntityKind::Cushion(_) => ("cushion".to_owned(), -1, -1, -1, 0, -1, -1, -1),
    };
    OfficialEntity {
        kind,
        removed: entity.removed,
        on_ground: entity.on_ground,
        x: entity.position.x.to_bits() as i64,
        y: entity.position.y.to_bits() as i64,
        z: entity.position.z.to_bits() as i64,
        dx: entity.delta.x.to_bits() as i64,
        dy: entity.delta.y.to_bits() as i64,
        dz: entity.delta.z.to_bits() as i64,
        block,
        fuse,
        item,
        count,
        age,
        pickup,
        health,
        mob_health,
        death_time,
        entity_type: boat.entity_type,
        status: boat.status,
        hurt_time: boat.hurt_time,
        hurt_dir: boat.hurt_dir,
        damage: boat.damage,
        yaw: boat.yaw,
        eye_in_water: boat.eye_in_water,
        water_level: boat.water_level,
        last_yd: boat.last_yd,
        land_friction: boat.land_friction,
        out_of_control: boat.out_of_control,
        paddle0: boat.paddle0,
        paddle1: boat.paddle1,
        passengers: boat.passengers,
        chest: boat.chest,
    }
}

/// `spawnAtLocation`：实体随机源在分配 ID 之后取朝向和初速度，拾取延迟 10。
///
/// `spawnAtLocation`: facing and velocity are drawn after the id is assigned. Pickup delay is 10.
fn spawn_ground_item(
    world: &mut World,
    x: f64,
    y: f64,
    z: f64,
    item: i32,
    count: i32,
    delay: i32,
) -> Option<i32> {
    let id = world.spawn_at_location(Vec3::new(x, y, z), ItemStack::new(item, count))?;
    if delay != 10 {
        world.with_entity_mut(id, &mut |entity| {
            if let Some(ground) = entity.ground_mut() {
                ground.set_pickup_delay(delay);
            }
        });
    }
    Some(id)
}

/// 玩家脚在 (0.5, 64, 0.5)，身体宽 0.6、高 1.8，再按 `Player.aiStep` 膨胀 (1, 0.5, 1)。
///
/// Feet at (0.5, 64, 0.5), body 0.6 by 1.8, then the `Player.aiStep` inflate of (1, 0.5, 1).
fn player_reach() -> Aabb {
    Aabb::new(0.2, 64.0, 0.2, 0.8, 65.8, 0.8).inflate(1.0, 0.5, 1.0)
}

fn player_slots(player: &PlayerSetup) -> Vec<ItemStack> {
    let mut slots = vec![ItemStack::empty(); 46];
    if player.prefill < 0 {
        let fill = ItemStack::new(player.fill_item, player.fill_count);
        for index in 0..36 {
            slots[menu_index(index)] = fill.clone();
        }
    } else if player.prefill > 0 {
        slots[menu_index(0)] = ItemStack::new(player.fill_item, player.fill_count);
    }
    slots
}

/// 官方 `Inventory.items` 的下标换成菜单槽位。
///
/// An `Inventory.items` index as a menu slot.
fn menu_index(index: usize) -> usize {
    if index < 9 { 36 + index } else { index }
}

fn inventory_slots(slots: &[ItemStack]) -> Vec<[i32; 3]> {
    let mut listed = Vec::new();
    for index in 0..36 {
        let stack = &slots[menu_index(index)];
        if !stack.is_empty() {
            listed.push([index as i32, stack.item, stack.count]);
        }
    }
    let off_hand = &slots[45];
    if !off_hand.is_empty() {
        listed.push([40, off_hand.item, off_hand.count]);
    }
    listed
}

/// `ItemEntity.playerTouch`，发生在这一拍的实体 tick 之前。
///
/// `ItemEntity.playerTouch`, before this tick's entity ticks.
fn touch_player(world: &mut World, slots: &mut [ItemStack], creative: bool) {
    let reach = player_reach();
    let owner = [0_u8; 16];
    for id in world.entity_ids() {
        let Some(entity) = world.entity(id) else {
            continue;
        };
        if !entity.bounding_box().intersects(reach) || !can_pick_up(&entity, &owner) {
            continue;
        }
        let stack = entity
            .ground()
            .map(|item| item.stack.clone())
            .unwrap_or_else(ItemStack::empty);
        let original = stack.count;
        let left = receive_like_player(slots, 0, stack, creative);
        let picked = left.count < original || (creative && left.is_empty() && original > 0);
        if !picked {
            continue;
        }
        world.with_entity_mut(id, &mut |entity| {
            take_stack(entity, left.clone());
        });
    }
}

/// 生存挖掘的对照结果：掉落、经验球的值（按生成顺序，并进去的球按个数展开）、之后的
/// `level.random` 种子、生成的实体类型。
///
/// The mining comparison result: drops, orb values (in spawn order, merged orbs expanded by
/// count), the resulting `level.random` seed and the spawned entity types.
pub(crate) type MinedOutcome = (Vec<(i32, i32)>, Vec<i32>, i64, Vec<String>);

/// 生存挖掘：工具对了才 `getDrops` 再 `popResource`，然后走正式的
/// [`World::spawn_after_break`]（工具是同一件，`dropExperience` 为真）：经验方块抽经验、
/// 过工具附魔、`ExperienceOrb.award` 生成经验球，虫蚀方块刷蠹虫。
///
/// Survival mining: `getDrops` then `popResource` only with the right tool, then the real
/// [`World::spawn_after_break`] (same tool, `dropExperience` true): experience blocks sample,
/// apply the tool enchantments and spawn orbs through `ExperienceOrb.award`, infested blocks
/// spawn silverfish.
pub(crate) fn mined_outcome(
    seed: i64,
    state: u32,
    tool: i32,
    tool_enchantments: &[(String, i32)],
) -> Result<MinedOutcome, String> {
    let pos = BlockPos::new(0, 64, 0);
    let mut level = PhysicsLevel::new(seed);
    level.blocks.insert(pos, BlockState(state));
    // `ServerPlayerGameMode.destroyBlock`：工具不对时整个 `playerDestroy` 都不调，
    // 既没有掉落也没有 `spawnAfterBreak`。
    // `ServerPlayerGameMode.destroyBlock` skips the whole `playerDestroy` with the wrong tool:
    // no drops and no `spawnAfterBreak`.
    let correct = mc_bamboo_blocks::mining::is_correct_for_drops(state, tool);
    let stacks = if correct {
        let view = OneBlock {
            state: BlockState(state),
            pos,
        };
        let tool_stack = if tool == 0 {
            None
        } else {
            let mut stack = LootStack::new(tool, 1);
            if !tool_enchantments.is_empty() {
                let levels = tool_enchantments
                    .iter()
                    .map(|(name, level)| (name.clone(), *level))
                    .collect();
                stack.set_enchantment_levels("minecraft:enchantments", levels);
            }
            Some(stack)
        };
        let params = BlockDropParams {
            state: BlockState(state),
            pos: (pos.x, pos.y, pos.z),
            level: &view,
            block_entity: None,
            breaker: None,
            tool: tool_stack,
            explosion_radius: None,
            luck: 0.0,
        };
        let sequences = RandomSequences::new(seed);
        block_drops(&params, Some(&sequences), level.random.source())
            .map_err(|error| error.to_string())?
    } else {
        Vec::new()
    };
    let (drops, xp_orbs) = {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for stack in stacks {
            let item = if stack.is_empty() {
                ItemStack::empty()
            } else {
                ItemStack::new(stack.item, stack.count)
            };
            world.pop_resource(pos, item);
        }
        // `Block.dropResources` 在掉落之后调 `spawnAfterBreak(level, pos, tool, true)`。
        // `Block.dropResources` calls `spawnAfterBreak(level, pos, tool, true)` after the drops.
        let mut held = ItemStack::new(tool, 1);
        if !tool_enchantments.is_empty() {
            let levels = tool_enchantments
                .iter()
                .filter_map(|(name, level)| {
                    mc_bamboo_loot::enchantment_id(name).map(|id| (id, *level))
                })
                .collect();
            let mut patch = mc_bamboo_protocol::components::ComponentPatch::new();
            patch.put(
                mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
                mc_bamboo_protocol::components::PatchEntry::Set(
                    mc_bamboo_protocol::components::ComponentValue::Enchantments(levels),
                ),
            );
            let (added, removed) = patch.to_opaque();
            held.added = added;
            held.removed = removed;
        }
        if correct {
            world.spawn_after_break(BlockState(state), pos, &held, true);
        }
        let mut drops = Vec::new();
        let mut orbs = Vec::new();
        for id in world.entity_ids() {
            let Some(entity) = world.entity(id) else {
                continue;
            };
            if let Some(ground) = entity.ground()
                && !ground.stack.is_empty()
            {
                drops.push((ground.stack.item, ground.stack.count));
            }
            if let mc_bamboo_blocks::entity::EntityKind::ExperienceOrb(orb) = &entity.kind
                && !entity.removed
            {
                for _ in 0..orb.count.max(0) {
                    orbs.push(orb.value);
                }
            }
        }
        drops.sort();
        (drops, orbs)
    };
    let spawned = level
        .entities
        .take_spawn_snapshots()
        .iter()
        .filter_map(|entity| {
            mc_bamboo_data::registries::entity_type::name_of(entity.kind.entity_type())
                .map(str::to_owned)
        })
        .collect();
    Ok((drops, xp_orbs, level.random.source().seed(), spawned))
}

/// 战利品条件只看这一格。
///
/// Loot conditions only see this one block.
struct OneBlock {
    state: BlockState,
    pos: BlockPos,
}

impl LevelView for OneBlock {
    fn is_loaded(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        Some(true)
    }

    fn block_state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        if x == self.pos.x && y == self.pos.y && z == self.pos.z {
            Some(self.state)
        } else {
            Some(BlockState::AIR)
        }
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> Option<i32> {
        None
    }

    fn can_see_sky(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        None
    }

    fn is_raining(&self) -> Option<bool> {
        None
    }

    fn is_thundering(&self) -> Option<bool> {
        None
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

/// 按官方场景里的方块实体字段造一台进度固定、不参与 tick 的移动活塞。
/// `progress` 和 `progressO` 相等，等价于存档读回来之后的那一刻。
fn place_moving_piston(world: &mut World, piston: &Piston) {
    let pos = BlockPos::new(piston.x, piston.y, piston.z);
    let state = world.block_state(pos);
    let tag = Tag::Compound(vec![
        (
            "blockState".to_owned(),
            mc_bamboo_blocks::archive::tag::encode_block_state(BlockState(piston.state)),
        ),
        ("facing".to_owned(), Tag::Byte(piston.facing as i8)),
        ("progress".to_owned(), Tag::Float(piston.progress)),
        (
            "extending".to_owned(),
            Tag::Byte(i8::from(piston.extending)),
        ),
        ("source".to_owned(), Tag::Byte(i8::from(piston.source))),
    ]);
    let entity = create_block_entity("minecraft:piston", pos, state, &tag)
        .expect("活塞方块实体")
        .expect("类型已知");
    world.set_block_entity(entity);
    // `World::set_block_entity` 会登记 ticker；官方场景刻意不跑方块实体 tick，
    // 这里也不跑 `tick_block_entities`，所以形状保持固定。
}

fn hopper_cells(case: &Case) -> Vec<BlockPos> {
    case.blocks
        .iter()
        .filter(|block| BlockState(block[3] as u32).is_a(BlockAncestor::HopperBlock))
        .map(|block| BlockPos::new(block[0], block[1], block[2]))
        .collect()
}

/// 漏斗 tick 在实体 tick 之后。被吸走的物品从世界上拿掉，快照里记成丢掉、堆叠清空。
///
/// The hopper ticks after the entities. A pulled item leaves the world; the snapshot keeps it
/// removed, with an empty stack.
fn refresh_after_hopper(world: &mut World, ticked: &mut [Entity]) {
    for entity in ticked {
        if let Some(current) = world.entity(entity.id) {
            *entity = current;
        } else {
            entity.removed = true;
            if let EntityKind::Item(item) = &mut entity.kind {
                item.stack = ItemStack::empty();
            }
        }
    }
}

fn scan_box(blocks: &[[i32; 4]]) -> ([i32; 3], [i32; 3]) {
    let mut min = [i32::MAX, i32::MAX, i32::MAX];
    let mut max = [i32::MIN, i32::MIN, i32::MIN];
    if blocks.is_empty() {
        return ([-8, 48, -8], [8, 96, 8]);
    }
    for block in blocks {
        min[0] = min[0].min(block[0]);
        min[1] = min[1].min(block[1]);
        min[2] = min[2].min(block[2]);
        max[0] = max[0].max(block[0]);
        max[1] = max[1].max(block[1]);
        max[2] = max[2].max(block[2]);
    }
    min[0] -= 2;
    min[1] -= 2;
    min[2] -= 2;
    max[0] += 2;
    max[1] += 2;
    max[2] += 2;
    (min, max)
}
