//! 玩家数据 `players/data/<uuid>.dat` 的 gzip NBT 编解码。
//!
//! 字段名和类型照 26.3 的 `Entity.saveWithoutId`、`LivingEntity.addAdditionalSaveData`、
//! `Player.addAdditionalSaveData`、`ServerPlayer.addAdditionalSaveData` 以及
//! `NbtUtils.addCurrentDataVersion`。这一层是纯数据结构和编解码，不读写世界目录，
//! 也不接进进服 / 离服流程。
//!
//! Bamboo 不认识的键（官方新加的字段、其它版本或模组写的数据）按 D9 原样保留：
//! 顶层键和已知的子复合标签（本层目前是 `abilities`）里的多余键在
//! [`PlayerData::encode`] 时都写回去，编解码器自己写的键优先。物品条目不保留多余键，
//! 见 `components::archive::slots`。
//!
//! Persistent player data (`players/data/<uuid>.dat`) as gzip NBT.
//!
//! The field names and types follow `Entity.saveWithoutId` and the `addAdditionalSaveData`
//! chain in 26.3. This module is pure data and codec only: it neither touches the world
//! directory nor participates in the join/leave flow. Unknown keys are preserved verbatim.

use mc_bamboo_data::version;
use mc_bamboo_nbt::{Accounter, Compression, FileError, Tag, read_compressed, write_compressed};
use mc_bamboo_protocol::{
    components::archive::slots::{
        self, DecodedItems, ENDER_CHEST_SLOTS, INVENTORY_SLOTS, SlottedItem,
    },
    item::ItemStack,
};

/// 主世界的维度名，官方 `ServerPlayer.addAdditionalSaveData` 的 `Dimension`。
pub const OVERWORLD: &str = mc_bamboo_core::DimId::Overworld.key();
/// `version` 里游戏模式合法值之外的兜底：官方 `ByIdMap` 的 ZERO 策略折回生存模式。
const DEFAULT_GAME_TYPE: i32 = 0;
/// 官方 `Player.getScore` 的默认值。
const DEFAULT_SCORE: i32 = 0;
/// 官方 `FoodData` 的默认饥饿值。
const DEFAULT_FOOD_LEVEL: i32 = 20;
/// 官方 `Abilities` 的默认速度。
const DEFAULT_FLY_SPEED: f32 = 0.05;
const DEFAULT_WALK_SPEED: f32 = 0.1;
/// 官方玩家血量（`LivingEntity` 的 `Health`）。
const DEFAULT_HEALTH: f32 = 20.0;
/// 官方 `Player.airSupply` 的默认值。
const DEFAULT_AIR: i32 = 300;

/// 编解码失败的原因。输入当成不可信数据，所有分支返回 `Result`，不 panic。
#[derive(Debug, thiserror::Error)]
pub enum PlayerDataError {
    #[error("player NBT file error: {0}")]
    File(#[from] FileError),
    #[error("player data field {name}: {message}")]
    Malformed { name: &'static str, message: String },
    #[error("cannot encode an item: {0}")]
    Item(String),
}

/// 一名玩家跨重启保留的状态。`Default` 是官方新建玩家时的默认值。
///
/// * `uuid` 是 `UUIDUtil.CODEC` 写成的四项 int array；
/// * `dimension` 是完整注册名字符串；
/// * `game_type` 是 `GameType.LEGACY_ID_CODEC` 的 legacy id；
/// * `inventory` / `ender_items` 是带槽位的物品，槽位分别是
///   [`INVENTORY_SLOTS`] / [`ENDER_CHEST_SLOTS`] 容器里的下标；
/// * `inventory_problems` / `ender_problems` 是解码时跳过的条目，交给调用方记日志；
/// * `preserved` 是本层不认识的顶层键，重新编码时原样写回。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerData {
    /// 读档时读不出来（缺键或坏值）、官方按缺省处理的几项。只在 `decode` 里置位，
    /// 编码不看它。
    ///
    /// Fields that did not read (missing or malformed) and that vanilla replaces with a
    /// default. Only `decode` sets them; encoding ignores them.
    pub unread: Unread,
    pub data_version: i32,
    pub uuid: [i32; 4],
    pub position: [f64; 3],
    pub motion: [f64; 3],
    pub rotation: [f32; 2],
    pub fall_distance: f64,
    pub fire: i16,
    pub air: i32,
    /// `Entity.TicksFrozen`，只在大于 0 时写。
    pub ticks_frozen: i32,
    pub on_ground: bool,
    pub invulnerable: bool,
    pub portal_cooldown: i32,
    /// `Entity.tags`：`/tag` 加的标签，按官方 `HashSet` 的遍历顺序。空表时官方不写这个键。
    ///
    /// `Entity.tags`: the `/tag` tags in official `HashSet` iteration order. Vanilla
    /// omits the key when the set is empty.
    pub tags: Vec<String>,
    pub health: f32,
    pub hurt_time: i16,
    pub death_time: i16,
    pub absorption: f32,
    pub fall_flying: bool,
    pub dimension: String,
    pub game_type: i32,
    pub previous_game_type: Option<i32>,
    pub inventory: Vec<SlottedItem>,
    pub ender_items: Vec<SlottedItem>,
    pub selected_item_slot: i32,
    pub sleep_timer: i16,
    /// 正在睡觉时保存的床头坐标。
    /// The head of the bed occupied at save time.
    pub sleeping_pos: Option<[i32; 3]>,
    pub xp_p: f32,
    pub xp_level: i32,
    pub xp_total: i32,
    pub xp_seed: i32,
    pub score: i32,
    /// `LastDeathLocation`（`GlobalPos`）：维度名 + 方块坐标；None 表示不写这个键。
    ///
    /// Vanilla `LastDeathLocation` (`GlobalPos`): dimension plus block position.
    /// `None` means the key is absent.
    pub last_death_location: Option<(String, [i32; 3])>,
    pub food_level: i32,
    pub food_tick_timer: i32,
    pub food_saturation: f32,
    pub food_exhaustion: f32,
    /// `LivingEntity.attributes` 的官方 NBT 列表（`AttributeInstance.Packed.LIST_CODEC`）。
    /// 只存已实例化属性的基础值和永久修饰符；`None` 表示不写这个键。
    ///
    /// Vanilla `LivingEntity.attributes` (`AttributeInstance.Packed.LIST_CODEC`).
    /// Stores base values and permanent modifiers of instantiated attributes;
    /// `None` omits the key.
    pub attributes: Option<Tag>,
    /// `LivingEntity.active_effects` 的官方 NBT 列表。空表时官方不写这个键；
    /// `None` 表示不写，`Some(list)` 按 `MobEffectInstance.CODEC` 原样写回。
    ///
    /// Vanilla `LivingEntity.active_effects`: the list is omitted when empty.
    pub active_effects: Option<Tag>,
    /// 客户端依次应用的后处理效果。 / Post-processing effects in client application order.
    pub post_effects: Vec<String>,
    /// `LivingEntity.equipment`：盔甲和副手，官方存在 `equipment` 复合标签里
    /// （`EntityEquipment.CODEC`），不在 `Inventory` 里。
    ///
    /// `LivingEntity.equipment`: armour and the offhand item. Vanilla keeps them in
    /// the `equipment` compound (`EntityEquipment.CODEC`), not in `Inventory`.
    pub equipment: Equipment,
    /// `ServerPlayer.saveEnderPearls` 的 `ender_pearls` childrenList：每项是
    /// `ThrownEnderpearl.save()` 的整份实体 NBT，外加 `ender_pearl_dimension`。
    /// 空表时官方不写这个键。
    ///
    /// `ServerPlayer.saveEnderPearls`: one full saved entity tag plus
    /// `ender_pearl_dimension` per in-flight pearl. The key is absent when empty.
    pub ender_pearls: Vec<Tag>,
    /// `ServerPlayer.saveParentVehicle` 的 `RootVehicle`：`Attach` 是玩家直接骑着的
    /// 那只实体的 UUID，`Entity` 是根载具的整棵 `Passengers` 存档。没骑东西时不写。
    /// 整条标签由游戏层构造，本层只负责按官方的顶层键原样读写。
    ///
    /// `ServerPlayer.saveParentVehicle`'s `RootVehicle`: `Attach` is the UUID of
    /// the entity the player rides directly, and `Entity` is the root vehicle's
    /// whole `Passengers` tree. Absent when not riding. The game layer builds
    /// the tag; this layer reads and writes the official top-level key verbatim.
    pub root_vehicle: Option<Tag>,
    /// `ServerPlayer` 的 `ShoulderEntityLeft` / `ShoulderEntityRight`：整只鹦鹉的
    /// `saveWithoutId` NBT（含 `id` 键）。空肩时官方不写这个键，这里用 `None`。
    ///
    /// `ServerPlayer`'s `ShoulderEntityLeft` / `ShoulderEntityRight`: the whole
    /// parrot's `saveWithoutId` tag (with `id`). `None` means no shoulder entity,
    /// which vanilla omits from the save.
    pub shoulder_left: Option<Tag>,
    pub shoulder_right: Option<Tag>,
    pub abilities: Abilities,
    pub seen_credits: bool,
    /// `ServerPlayer.enteredNetherPosition`（`entered_nether_pos`，`Vec3.CODEC`）：从主世界进
    /// 下界时的位置。`None` 时官方不写这个键。
    ///
    /// `ServerPlayer.enteredNetherPosition` (`entered_nether_pos`, `Vec3.CODEC`):
    /// where the player entered the nether from the overworld. Absent when `None`.
    pub entered_nether_pos: Option<[f64; 3]>,
    /// `ServerPlayer.respawnConfig`（`respawn`，`RespawnConfig.CODEC`）：玩家自己的重生点。
    /// `None` 时官方不写这个键；解码失败也按没有（官方 `ValueInput.read` 读不出来是空）。
    ///
    /// `ServerPlayer.respawnConfig` (`respawn`, `RespawnConfig.CODEC`): the
    /// player's own respawn point. Absent when `None`; an undecodable value
    /// also reads as absent (vanilla `ValueInput.read` gives empty).
    pub respawn: Option<RespawnConfig>,
    /// `ServerPlayer` 的 `recipeBook`（`ServerRecipeBook.Packed.CODEC`）：整条复合标签由游戏层
    /// 构造和解析，本层原样读写。`None` 表示不写这个键（官方总是写，游戏层每次存盘都给）。
    ///
    /// `ServerPlayer`'s `recipeBook` (`ServerRecipeBook.Packed.CODEC`): the game layer builds
    /// and parses the compound; this layer reads and writes it verbatim. `None` omits the
    /// key (vanilla always writes it, and the game layer supplies it on every save).
    pub recipe_book: Option<Tag>,
    pub spawn_extra_particles_on_fall: bool,
    /// `ServerPlayer` 的 `warden_spawn_tracker`：监守者警告等级，`WardenSpawnTracker.CODEC`
    /// 的三个字段，官方总是写这个键。
    pub warden_spawn_tracker: WardenSpawnTracker,
    /// 解码时跳过的物品条目，按 `Inventory` 然后 `EnderItems` 的顺序。
    pub problems: Vec<slots::ItemProblem>,
    /// 本层不认识的顶层键（`CompoundTag` 的键序不算，按键名排序稳定输出）。
    pub preserved: Vec<(String, Tag)>,
    /// 官方有而 Bamboo 没有建模的子复合标签里多余的键，键名带完整路径。
    ///
    /// 例如 `abilities/bamboo:extra`。重新编码时按键名合并回去。
    pub nested_preserved: Vec<(String, Tag)>,
}

/// 玩家的装备，保留未建模的键。
/// Player equipment, including unmodeled keys for round trips.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Equipment {
    pub head: ItemStack,
    pub chest: ItemStack,
    pub legs: ItemStack,
    pub feet: ItemStack,
    pub offhand: ItemStack,
    pub body: ItemStack,
    pub saddle: ItemStack,
    pub preserved: Vec<(String, Tag)>,
}

/// 旧版 Bamboo 写装备用到的最后一个 `Inventory` 槽位之后的下标。
/// One past the last `Inventory` slot older Bamboo saves used for equipment.
const LEGACY_EQUIPMENT_END: usize = 41;

impl Equipment {
    /// `EquipmentSlot` 的名字和对应的字段，按官方枚举的先后。
    fn slots(&self) -> [(&'static str, &ItemStack); 7] {
        [
            ("offhand", &self.offhand),
            ("feet", &self.feet),
            ("legs", &self.legs),
            ("chest", &self.chest),
            ("head", &self.head),
            ("body", &self.body),
            ("saddle", &self.saddle),
        ]
    }

    fn slot_mut(&mut self, name: &str) -> Option<&mut ItemStack> {
        Some(match name {
            "offhand" => &mut self.offhand,
            "feet" => &mut self.feet,
            "legs" => &mut self.legs,
            "chest" => &mut self.chest,
            "head" => &mut self.head,
            "body" => &mut self.body,
            "saddle" => &mut self.saddle,
            _ => return None,
        })
    }

    /// `EntityEquipment.CODEC` 的写方向：空物品不写；全空时返回 `None`，不写键。
    ///
    /// The write side of `EntityEquipment.CODEC`: empty stacks are skipped, and an
    /// empty map yields `None` so the key is omitted.
    fn tag(&self) -> Option<Tag> {
        let mut entries = Vec::new();
        for (name, stack) in self.slots() {
            if stack.is_empty() {
                continue;
            }
            if let Ok(item) = slots::encode_item(stack) {
                entries.push((name.to_owned(), item));
            }
        }
        for (key, value) in &self.preserved {
            if !entries.iter().any(|(own, _)| own == key) {
                entries.push((key.clone(), value.clone()));
            }
        }
        (!entries.is_empty()).then_some(Tag::Compound(entries))
    }

    /// 读方向：官方 `ValueInput.read` 出错时取 codec 的部分结果，所以一件解不开
    /// 只丢那一件并记问题，其余照常。
    ///
    /// The read side: vanilla `ValueInput.read` keeps the codec's partial result,
    /// so one undecodable piece is dropped and reported while the rest load.
    fn decode(tag: &Tag, problems: &mut Vec<slots::ItemProblem>) -> Self {
        let mut out = Self::default();
        let Tag::Compound(entries) = tag else {
            problems.push(slots::ItemProblem {
                index: 0,
                message: "equipment is not a compound tag, reading it as empty".to_owned(),
            });
            return out;
        };
        for (index, (key, value)) in entries.iter().enumerate() {
            let Some(slot) = out.slot_mut(key) else {
                out.preserved.push((key.clone(), value.clone()));
                continue;
            };
            match slots::decode_item(value) {
                Ok(stack) => *slot = stack,
                Err(error) => problems.push(slots::ItemProblem {
                    index,
                    message: format!("equipment.{key}: {error}"),
                }),
            }
        }
        out
    }

    /// 旧版 Bamboo 的 `Inventory` 槽位 36..40：脚、腿、胸、头、副手。
    ///
    /// Older Bamboo `Inventory` slots 36..40: feet, legs, chest, head, offhand.
    fn from_legacy_inventory(inventory: Option<&Tag>) -> Self {
        let mut out = Self::default();
        let Some(tag) = inventory else {
            return out;
        };
        for item in slots::decode_list(tag, LEGACY_EQUIPMENT_END).items {
            let slot = match item.slot {
                36 => &mut out.feet,
                37 => &mut out.legs,
                38 => &mut out.chest,
                39 => &mut out.head,
                40 => &mut out.offhand,
                _ => continue,
            };
            *slot = item.stack;
        }
        out
    }
}

/// 官方 `Abilities$Packed.CODEC` 的七个字段。
#[derive(Debug, Clone, PartialEq)]
pub struct Abilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl Default for Abilities {
    fn default() -> Self {
        Self {
            invulnerable: false,
            flying: false,
            may_fly: false,
            instabuild: false,
            may_build: true,
            fly_speed: DEFAULT_FLY_SPEED,
            walk_speed: DEFAULT_WALK_SPEED,
        }
    }
}

/// `ServerPlayer.RespawnConfig.CODEC`：`LevelData.RespawnData.MAP_CODEC`（`GlobalPos` 的
/// `dimension` 和 `pos`，`yaw` 在 [-180, 180]、`pitch` 在 [-90, 90]）加上可省的 `forced`
/// （缺省假，假时不写）。
///
/// `ServerPlayer.RespawnConfig.CODEC`: `LevelData.RespawnData.MAP_CODEC`
/// (`GlobalPos`'s `dimension` and `pos`, `yaw` in [-180, 180], `pitch` in
/// [-90, 90]) plus the optional `forced` (false by default, omitted when false).
#[derive(Debug, Clone, PartialEq)]
pub struct RespawnConfig {
    pub dimension: String,
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub forced: bool,
}

impl RespawnConfig {
    /// 编成存档里的复合标签。
    pub fn tag(&self) -> Tag {
        let mut entries = vec![
            ("dimension".to_owned(), Tag::String(self.dimension.clone())),
            ("pos".to_owned(), Tag::IntArray(self.pos.to_vec())),
            ("yaw".to_owned(), Tag::Float(self.yaw)),
            ("pitch".to_owned(), Tag::Float(self.pitch)),
        ];
        if self.forced {
            entries.push(("forced".to_owned(), Tag::Byte(1)));
        }
        Tag::Compound(entries)
    }

    /// 从存档里的复合标签读；照官方 codec，缺字段、类型不对、角度越界都读不出来（`None`）。
    ///
    /// Read from the saved compound; like the vanilla codec, a missing or
    /// mistyped field or an out-of-range angle reads as `None`.
    pub fn from_tag(tag: &Tag) -> Option<Self> {
        let Tag::Compound(entries) = tag else {
            return None;
        };
        let (dimension, pos) = global_pos(tag)?;
        field_of(entries, "dimension")?;
        let angle = |key: &'static str, limit: f32| -> Option<f32> {
            let value = codec_f32(field_of(entries, key)?)?;
            (-limit..=limit).contains(&value).then_some(value)
        };
        let yaw = angle("yaw", 180.0)?;
        let pitch = angle("pitch", 90.0)?;
        let forced = match field_of(entries, "forced") {
            Some(tag) => number(tag)? != 0.0,
            None => false,
        };
        Some(Self {
            dimension,
            pos,
            yaw,
            pitch,
            forced,
        })
    }
}

/// `WardenSpawnTracker.CODEC` 的三个字段：`ticks_since_last_warning`、`warning_level`、
/// `cooldown_ticks`，都是非负整数，官方用 `optionalAlwaysPresentFieldOf` 恒写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WardenSpawnTracker {
    pub ticks_since_last_warning: i32,
    pub warning_level: i32,
    pub cooldown_ticks: i32,
}

impl Abilities {
    /// 官方 `ServerPlayerGameMode` 按游戏模式设置的能力。
    pub fn for_game_type(game_type: i32) -> Self {
        let creative = game_type == 1;
        let spectator = game_type == 3;
        Self {
            invulnerable: creative || spectator,
            may_fly: creative || spectator,
            instabuild: creative,
            may_build: !spectator,
            flying: spectator,
            ..Self::default()
        }
    }
}

/// 玩家文件里读不出来的几项，进服时官方各自取缺省：
/// `PrepareSpawnTask` 的 `ServerPlayer.SavedPosition`（维度、位置、朝向）、
/// `ServerPlayer.readPlayerMode`（游戏模式）和 `Entity.load` 的 `UUID`。
///
/// Player file fields that did not read; on join vanilla defaults each one on its own:
/// the `ServerPlayer.SavedPosition` of `PrepareSpawnTask` (dimension, position, rotation),
/// `ServerPlayer.readPlayerMode` (game mode) and the `UUID` of `Entity.load`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    /// `Dimension`：进世界出生点的维度。 / `Dimension`: join the world spawn's dimension.
    pub dimension: bool,
    /// `Pos`：在世界出生点找落点。 / `Pos`: find a landing at the world spawn.
    pub position: bool,
    /// `Rotation`：用世界出生点的朝向。 / `Rotation`: use the world spawn's angles.
    pub rotation: bool,
    /// `playerGameType`：用服务端默认游戏模式。 / `playerGameType`: the server default mode.
    pub game_type: bool,
    /// `UUID`：官方不改实体的 UUID。 / `UUID`: vanilla keeps the entity's UUID.
    pub uuid: bool,
}

impl Default for PlayerData {
    fn default() -> Self {
        Self {
            unread: Unread::default(),
            data_version: version::DATA_VERSION,
            uuid: [0; 4],
            position: [0.0, 0.0, 0.0],
            motion: [0.0; 3],
            rotation: [0.0; 2],
            fall_distance: 0.0,
            fire: 0,
            air: DEFAULT_AIR,
            ticks_frozen: 0,
            on_ground: false,
            invulnerable: false,
            portal_cooldown: 0,
            tags: Vec::new(),
            health: DEFAULT_HEALTH,
            hurt_time: 0,
            death_time: 0,
            absorption: 0.0,
            fall_flying: false,
            dimension: OVERWORLD.to_owned(),
            game_type: DEFAULT_GAME_TYPE,
            previous_game_type: None,
            inventory: Vec::new(),
            ender_items: Vec::new(),
            selected_item_slot: 0,
            sleep_timer: 0,
            sleeping_pos: None,
            xp_p: 0.0,
            xp_level: 0,
            xp_total: 0,
            xp_seed: 0,
            score: DEFAULT_SCORE,
            last_death_location: None,
            food_level: DEFAULT_FOOD_LEVEL,
            food_tick_timer: 0,
            food_saturation: 5.0,
            food_exhaustion: 0.0,
            attributes: None,
            active_effects: None,
            post_effects: Vec::new(),
            equipment: Equipment::default(),
            ender_pearls: Vec::new(),
            root_vehicle: None,
            shoulder_left: None,
            shoulder_right: None,
            abilities: Abilities::default(),
            seen_credits: false,
            entered_nether_pos: None,
            respawn: None,
            recipe_book: None,
            spawn_extra_particles_on_fall: false,
            warden_spawn_tracker: WardenSpawnTracker::default(),
            problems: Vec::new(),
            preserved: Vec::new(),
            nested_preserved: Vec::new(),
        }
    }
}

/// 本层会自己写的顶层键。其余顶层键一律进 `preserved`。
///
/// `CompoundTag` 里同名键后者覆盖前者；这里按最后一次出现的键取值。
const KNOWN_KEYS: &[&str] = &[
    "DataVersion",
    "Pos",
    "Motion",
    "Rotation",
    "fall_distance",
    "Fire",
    "Air",
    "TicksFrozen",
    "OnGround",
    "Invulnerable",
    "PortalCooldown",
    "UUID",
    "Tags",
    "Health",
    "HurtTime",
    "DeathTime",
    "AbsorptionAmount",
    "FallFlying",
    "Inventory",
    "SelectedItemSlot",
    "SleepTimer",
    "sleeping_pos",
    "XpP",
    "XpLevel",
    "XpTotal",
    "XpSeed",
    "Score",
    "LastDeathLocation",
    "foodLevel",
    "foodTickTimer",
    "foodSaturationLevel",
    "foodExhaustionLevel",
    "attributes",
    "active_effects",
    "post_effects",
    "equipment",
    "ender_pearls",
    "RootVehicle",
    "ShoulderEntityLeft",
    "ShoulderEntityRight",
    "abilities",
    "EnderItems",
    "Dimension",
    "playerGameType",
    "previousPlayerGameType",
    "seenCredits",
    "entered_nether_pos",
    "respawn",
    "recipeBook",
    "spawn_extra_particles_on_fall",
    "warden_spawn_tracker",
];

/// 本层建模的复合标签。这些标签里的多余键进 `nested_preserved`。
const NESTED_COMPOUNDS: &[&str] = &["abilities"];

impl PlayerData {
    /// 编成官方 `NbtIo.writeCompressed` 的 gzip 文件字节，根名字是空字符串。
    pub fn to_gzip(&self) -> Result<Vec<u8>, PlayerDataError> {
        write_compressed("", &self.encode(), Compression::Gzip).map_err(PlayerDataError::File)
    }

    /// 从官方 gzip 文件字节解码。不认识的键原样保留。根名字照官方
    /// `NbtIo.readUnnamedTag`（`StringTag.skipString`）跳过，不检查。
    ///
    /// Decode official gzip file bytes. Unknown keys are kept. The root name is skipped
    /// unchecked, as vanilla `NbtIo.readUnnamedTag` (`StringTag.skipString`) does.
    pub fn from_gzip(bytes: &[u8]) -> Result<Self, PlayerDataError> {
        let (_name, entries) =
            read_compressed(bytes, Compression::Gzip, Accounter::uncompressed_quota())?;
        Self::decode(&Tag::Compound(entries))
    }

    /// 从未压缩的带名字 NBT 字节解码（对拍和单元测试用），根名字同样跳过。
    ///
    /// Decode uncompressed named NBT bytes (oracle and unit tests); the root name is skipped
    /// as well.
    pub fn from_named(bytes: &[u8]) -> Result<Self, PlayerDataError> {
        let (_name, entries) = mc_bamboo_nbt::read_named(bytes, Accounter::uncompressed_quota())?;
        Self::decode(&Tag::Compound(entries))
    }

    /// 编成未压缩的根复合标签。
    pub fn encode(&self) -> Tag {
        let mut root = Vec::new();
        push(&mut root, "DataVersion", Tag::Int(self.data_version));
        push(
            &mut root,
            "Pos",
            Tag::List(
                self.position
                    .iter()
                    .map(|value| zero_double(*value))
                    .collect(),
            ),
        );
        push(
            &mut root,
            "Motion",
            Tag::List(
                self.motion
                    .iter()
                    .map(|value| zero_double(*value))
                    .collect(),
            ),
        );
        push(
            &mut root,
            "Rotation",
            Tag::List(
                self.rotation
                    .iter()
                    .map(|value| zero_float(*value))
                    .collect(),
            ),
        );
        push(&mut root, "fall_distance", zero_double(self.fall_distance));
        push(&mut root, "Fire", Tag::Short(self.fire));
        // `Entity.saveWithoutId`：`putShort("Air", (short) getAirSupply())`，按位截断。
        // `Entity.saveWithoutId`: `putShort("Air", (short) getAirSupply())`, keeping the low bits.
        push(&mut root, "Air", Tag::Short(self.air as i16));
        if self.ticks_frozen > 0 {
            push(&mut root, "TicksFrozen", Tag::Int(self.ticks_frozen));
        }
        push(&mut root, "OnGround", Tag::Byte(i8::from(self.on_ground)));
        push(
            &mut root,
            "Invulnerable",
            Tag::Byte(i8::from(self.invulnerable)),
        );
        push(&mut root, "PortalCooldown", Tag::Int(self.portal_cooldown));
        push(&mut root, "UUID", Tag::IntArray(self.uuid.to_vec()));
        if !self.tags.is_empty() {
            push(
                &mut root,
                "Tags",
                Tag::List(self.tags.iter().cloned().map(Tag::String).collect()),
            );
        }
        push(&mut root, "Health", zero_float(self.health));
        push(&mut root, "HurtTime", Tag::Short(self.hurt_time));
        push(&mut root, "DeathTime", Tag::Short(self.death_time));
        push(&mut root, "AbsorptionAmount", zero_float(self.absorption));
        push(
            &mut root,
            "FallFlying",
            Tag::Byte(i8::from(self.fall_flying)),
        );
        push(&mut root, "Inventory", encode_items(&self.inventory));
        push(
            &mut root,
            "SelectedItemSlot",
            Tag::Int(self.selected_item_slot),
        );
        push(&mut root, "SleepTimer", Tag::Short(self.sleep_timer));
        if let Some(pos) = self.sleeping_pos {
            push(&mut root, "sleeping_pos", Tag::IntArray(pos.to_vec()));
        }
        push(&mut root, "XpP", zero_float(self.xp_p));
        push(&mut root, "XpLevel", Tag::Int(self.xp_level));
        push(&mut root, "XpTotal", Tag::Int(self.xp_total));
        push(&mut root, "XpSeed", Tag::Int(self.xp_seed));
        push(&mut root, "Score", Tag::Int(self.score));
        if let Some((dimension, pos)) = &self.last_death_location {
            push(
                &mut root,
                "LastDeathLocation",
                Tag::Compound(vec![
                    ("dimension".to_owned(), Tag::String(dimension.clone())),
                    (
                        "pos".to_owned(),
                        Tag::IntArray(vec![pos[0], pos[1], pos[2]]),
                    ),
                ]),
            );
        }
        push(&mut root, "foodLevel", Tag::Int(self.food_level));
        push(&mut root, "foodTickTimer", Tag::Int(self.food_tick_timer));
        push(
            &mut root,
            "foodSaturationLevel",
            zero_float(self.food_saturation),
        );
        push(
            &mut root,
            "foodExhaustionLevel",
            zero_float(self.food_exhaustion),
        );
        if let Some(list) = &self.attributes {
            push(&mut root, "attributes", list.clone());
        }
        push(
            &mut root,
            "post_effects",
            Tag::List(self.post_effects.iter().cloned().map(Tag::String).collect()),
        );
        if let Some(list) = &self.active_effects {
            push(&mut root, "active_effects", list.clone());
        }
        // `LivingEntity.addAdditionalSaveData`：`!equipment.isEmpty()` 才写。
        if let Some(tag) = self.equipment.tag() {
            push(&mut root, "equipment", tag);
        }
        // `saveEnderPearls`：空集合不写键；每项都带自己的 `ender_pearl_dimension`。
        if !self.ender_pearls.is_empty() {
            push(
                &mut root,
                "ender_pearls",
                Tag::List(self.ender_pearls.clone()),
            );
        }
        // `saveParentVehicle`：只在骑着东西时写 `RootVehicle`。
        if let Some(tag) = &self.root_vehicle {
            push(&mut root, "RootVehicle", tag.clone());
        }
        // `ServerPlayer.addAdditionalSaveData`：只在肩膀非空时写这两个键。
        if let Some(tag) = &self.shoulder_left {
            push(&mut root, "ShoulderEntityLeft", tag.clone());
        }
        if let Some(tag) = &self.shoulder_right {
            push(&mut root, "ShoulderEntityRight", tag.clone());
        }
        push(&mut root, "abilities", self.abilities_tag());
        push(&mut root, "EnderItems", encode_items(&self.ender_items));
        push(&mut root, "Dimension", Tag::String(self.dimension.clone()));
        push(&mut root, "playerGameType", Tag::Int(self.game_type));
        if let Some(previous) = self.previous_game_type {
            push(&mut root, "previousPlayerGameType", Tag::Int(previous));
        }
        push(
            &mut root,
            "seenCredits",
            Tag::Byte(i8::from(self.seen_credits)),
        );
        // `storeNullable("entered_nether_pos", Vec3.CODEC, …)`：三个 double 的列表。
        if let Some(pos) = self.entered_nether_pos {
            push(
                &mut root,
                "entered_nether_pos",
                Tag::List(pos.iter().map(|&value| Tag::Double(value)).collect()),
            );
        }
        if let Some(respawn) = &self.respawn {
            push(&mut root, "respawn", respawn.tag());
        }
        if let Some(book) = &self.recipe_book {
            push(&mut root, "recipeBook", book.clone());
        }
        push(
            &mut root,
            "spawn_extra_particles_on_fall",
            Tag::Byte(i8::from(self.spawn_extra_particles_on_fall)),
        );
        let warden = self.warden_spawn_tracker;
        push(
            &mut root,
            "warden_spawn_tracker",
            Tag::Compound(vec![
                (
                    "ticks_since_last_warning".to_owned(),
                    Tag::Int(warden.ticks_since_last_warning),
                ),
                ("warning_level".to_owned(), Tag::Int(warden.warning_level)),
                ("cooldown_ticks".to_owned(), Tag::Int(warden.cooldown_ticks)),
            ]),
        );
        // D9：不认识的顶层键原样写回；重名时以本层写出的键为准。
        for (key, value) in &self.preserved {
            if !KNOWN_KEYS.contains(&key.as_str()) && !root.iter().any(|(own, _)| own == key) {
                push(&mut root, key, value.clone());
            }
        }
        Tag::Compound(root)
    }

    /// 从根复合标签解码。缺字段用官方 `ValueInput.get*Or` 的默认值。
    pub fn decode(root: &Tag) -> Result<Self, PlayerDataError> {
        let entries = compound(root, "root")?;
        // `get*Or` 字段照 `TagValueInput`：数值标签走 `NumericTag` 的取值（浮点先
        // `Mth.floor`，短整数 / 字节取低位），不是数值标签按缺省。
        // `get*Or` fields follow `TagValueInput`: a numeric tag goes through the `NumericTag`
        // accessors (floats through `Mth.floor`, shorts and bytes keep the low bits), anything
        // else reads as the default.
        let mut data = Self {
            data_version: get_int_or(entries, "DataVersion", version::DATA_VERSION),
            ..Self::default()
        };
        // 用 codec 读的字段照 `TagValueInput.read`：取 `DataResult` 的部分结果（列表长了截前
        // 几个），连部分结果都没有就当这一项没有，整份文件照样读进来。`Entity.load` 对
        // `Pos` / `Motion` / `Rotation` 用 `orElse(ZERO)`，`UUID` 读不出来不改；进服时
        // `SavedPosition` 的三项另记在 `unread` 里。
        // Codec fields follow `TagValueInput.read`: the `DataResult` partial result is kept (a
        // longer list keeps its leading elements) and without one only that field is absent; the
        // rest of the file still loads. `Entity.load` takes `orElse(ZERO)` for `Pos` / `Motion`
        // / `Rotation` and leaves the UUID alone when `UUID` does not read; the three
        // `SavedPosition` parts used on join are recorded in `unread`.
        match fixed_ints::<4>(field_of(entries, "UUID")) {
            Some(uuid) => data.uuid = uuid,
            None => data.unread.uuid = true,
        }
        match fixed_doubles::<3>(field_of(entries, "Pos")) {
            Some(position) => data.position = position,
            None => data.unread.position = true,
        }
        data.motion = fixed_doubles::<3>(field_of(entries, "Motion")).unwrap_or([0.0; 3]);
        match fixed_floats::<2>(field_of(entries, "Rotation")) {
            Some(rotation) => data.rotation = rotation,
            None => data.unread.rotation = true,
        }
        data.fall_distance = get_double_or(entries, "fall_distance", 0.0);
        data.fire = get_short_or(entries, "Fire", 0);
        // `Entity.load` 用 `getIntOr("Air", getMaxAirSupply())` 读，写的时候才截成 short。
        // `Entity.load` reads `getIntOr("Air", getMaxAirSupply())`; only the save narrows it.
        data.air = get_int_or(entries, "Air", DEFAULT_AIR);
        data.ticks_frozen = get_int_or(entries, "TicksFrozen", 0);
        data.on_ground = get_boolean_or(entries, "OnGround", false);
        data.invulnerable = get_boolean_or(entries, "Invulnerable", false);
        data.portal_cooldown = get_int_or(entries, "PortalCooldown", 0);
        data.tags = decode_tags(field_of(entries, "Tags"));
        data.health = get_float_or(entries, "Health", DEFAULT_HEALTH);
        data.hurt_time = get_short_or(entries, "HurtTime", 0);
        data.death_time = get_short_or(entries, "DeathTime", 0);
        data.absorption = get_float_or(entries, "AbsorptionAmount", 0.0);
        data.fall_flying = get_boolean_or(entries, "FallFlying", false);
        data.selected_item_slot = get_int_or(entries, "SelectedItemSlot", 0);
        data.sleep_timer = get_short_or(entries, "SleepTimer", 0);
        data.sleeping_pos = fixed_ints::<3>(field_of(entries, "sleeping_pos"));
        data.xp_p = get_float_or(entries, "XpP", 0.0);
        data.xp_level = get_int_or(entries, "XpLevel", 0);
        data.xp_total = get_int_or(entries, "XpTotal", 0);
        data.xp_seed = get_int_or(entries, "XpSeed", data.xp_seed);
        data.score = get_int_or(entries, "Score", DEFAULT_SCORE);
        data.last_death_location = field_of(entries, "LastDeathLocation").and_then(global_pos);
        data.food_level = get_int_or(entries, "foodLevel", DEFAULT_FOOD_LEVEL);
        data.food_tick_timer = get_int_or(entries, "foodTickTimer", 0);
        data.food_saturation = get_float_or(entries, "foodSaturationLevel", 5.0);
        data.food_exhaustion = get_float_or(entries, "foodExhaustionLevel", 0.0);
        data.attributes = field_of(entries, "attributes").cloned();
        if let Some(Tag::List(items)) = field_of(entries, "post_effects") {
            data.post_effects = items
                .iter()
                .filter_map(|tag| match tag {
                    Tag::String(s) => {
                        mc_bamboo_protocol::components::cursor::parse_identifier(s).ok()
                    }
                    _ => None,
                })
                .collect();
        }
        data.active_effects = field_of(entries, "active_effects").cloned();
        // `childrenListOrEmpty`：不是复合标签列表时按空表处理。
        data.ender_pearls = match field_of(entries, "ender_pearls") {
            Some(Tag::List(list)) => list.clone(),
            _ => Vec::new(),
        };
        // 官方 `ValueInput.child("RootVehicle")` 只认复合标签；坏数据按没有处理。
        data.root_vehicle = match field_of(entries, "RootVehicle") {
            Some(tag @ Tag::Compound(_)) => Some(tag.clone()),
            _ => None,
        };
        // `ValueInput.read("ShoulderEntityLeft", CompoundTag.CODEC)`：缺键或空复合标签
        // 都按空肩处理，坏数据也不 panic。
        data.shoulder_left = shoulder_tag(entries, "ShoulderEntityLeft");
        data.shoulder_right = shoulder_tag(entries, "ShoulderEntityRight");
        // `Level.RESOURCE_KEY_CODEC`：标识符读得出来才算（`the_nether` 补成
        // `minecraft:the_nether`）。
        // `Level.RESOURCE_KEY_CODEC`: only a valid identifier reads (`the_nether` becomes
        // `minecraft:the_nether`).
        match field_of(entries, "Dimension").and_then(codec_identifier) {
            Some(dimension) => data.dimension = dimension,
            None => data.unread.dimension = true,
        }
        // `ServerPlayer.readPlayerMode`：`GameType.LEGACY_ID_CODEC` 读不出来是 null。
        // `ServerPlayer.readPlayerMode`: null when `GameType.LEGACY_ID_CODEC` does not read.
        match field_of(entries, "playerGameType").and_then(codec_int) {
            Some(id) => data.game_type = legacy_game_type(id),
            None => data.unread.game_type = true,
        }
        data.previous_game_type = field_of(entries, "previousPlayerGameType")
            .and_then(codec_int)
            .map(legacy_game_type);
        data.seen_credits = get_boolean_or(entries, "seenCredits", false);
        data.entered_nether_pos = match field_of(entries, "entered_nether_pos") {
            tag @ Some(_) => fixed_doubles::<3>(tag),
            None => None,
        };
        data.respawn = field_of(entries, "respawn").and_then(RespawnConfig::from_tag);
        // `ValueInput.read("recipeBook", Packed.CODEC)`：不是复合标签按没有处理。
        // `ValueInput.read("recipeBook", Packed.CODEC)`: a non-compound reads as absent.
        data.recipe_book = match field_of(entries, "recipeBook") {
            Some(tag @ Tag::Compound(_)) => Some(tag.clone()),
            _ => None,
        };
        data.spawn_extra_particles_on_fall =
            get_boolean_or(entries, "spawn_extra_particles_on_fall", false);
        data.warden_spawn_tracker =
            decode_warden_spawn_tracker(field_of(entries, "warden_spawn_tracker"));
        // `read("abilities", Abilities.Packed.CODEC).ifPresent(apply)`：不是复合标签和缺键
        // 一样，玩家留着按游戏模式的能力。
        // `read("abilities", Abilities.Packed.CODEC).ifPresent(apply)`: a non-compound is the
        // same as a missing key; the player keeps the game mode's abilities.
        data.abilities = match field_of(entries, "abilities") {
            Some(Tag::Compound(entries)) => decode_abilities(entries),
            _ => Abilities::for_game_type(data.game_type),
        };

        let inventory = field_of(entries, "Inventory").cloned();
        let ender = field_of(entries, "EnderItems").cloned();
        data.inventory = match inventory {
            Some(tag) => decode_items(&tag, INVENTORY_SLOTS, &mut data.problems).items,
            None => Vec::new(),
        };
        data.equipment = match field_of(entries, "equipment") {
            Some(tag) => Equipment::decode(tag, &mut data.problems),
            // 旧版 Bamboo 把装备写在 `Inventory` 的 36..40：没有 `equipment` 键时
            // 从那里接回来，免得已有存档里的盔甲丢掉。官方不会写这几个槽位。
            // Older Bamboo saves put equipment in `Inventory` slots 36..40: without
            // an `equipment` key it is recovered from there so existing saves keep
            // their armour. Vanilla never writes those slots.
            None => Equipment::from_legacy_inventory(field_of(entries, "Inventory")),
        };
        data.ender_items = match ender {
            Some(tag) => decode_items(&tag, ENDER_CHEST_SLOTS, &mut data.problems).items,
            None => Vec::new(),
        };

        // D9：不认识的顶层键和建模不全的复合标签里的键都原样保留。
        data.preserved = entries
            .iter()
            .filter(|(key, _)| !KNOWN_KEYS.contains(&key.as_str()))
            .cloned()
            .collect();
        for name in NESTED_COMPOUNDS {
            if let Some(tag) = field_of(entries, name)
                && let Tag::Compound(nested) = tag
            {
                for (key, value) in nested {
                    if !abilities_known(key) {
                        data.nested_preserved
                            .push((format!("{name}/{key}"), value.clone()));
                    }
                }
            }
        }
        Ok(data)
    }

    fn abilities_tag(&self) -> Tag {
        let a = &self.abilities;
        let mut entries = vec![
            (
                "invulnerable".to_owned(),
                Tag::Byte(i8::from(a.invulnerable)),
            ),
            ("flying".to_owned(), Tag::Byte(i8::from(a.flying))),
            ("mayfly".to_owned(), Tag::Byte(i8::from(a.may_fly))),
            ("instabuild".to_owned(), Tag::Byte(i8::from(a.instabuild))),
            ("mayBuild".to_owned(), Tag::Byte(i8::from(a.may_build))),
            ("flySpeed".to_owned(), zero_float(a.fly_speed)),
            ("walkSpeed".to_owned(), zero_float(a.walk_speed)),
        ];
        for (path, value) in &self.nested_preserved {
            let Some((parent, key)) = path.split_once('/') else {
                continue;
            };
            if parent == "abilities"
                && !abilities_known(key)
                && !entries.iter().any(|(own, _)| own == key)
            {
                entries.push((key.to_owned(), value.clone()));
            }
        }
        Tag::Compound(entries)
    }
}

/// 官方 `Abilities$Packed.CODEC` 的七个键都是 `optionalAlwaysPresentFieldOf`，
/// 读可省、写必写；读的时候缺的项用 `Abilities` 的字段默认值。
fn abilities_known(key: &str) -> bool {
    matches!(
        key,
        "invulnerable" | "flying" | "mayfly" | "instabuild" | "mayBuild" | "flySpeed" | "walkSpeed"
    )
}

/// `CompoundTag.CODEC` 读肩膀：只有非空复合标签算有鹦鹉。
fn shoulder_tag(entries: &[(String, Tag)], key: &str) -> Option<Tag> {
    match field_of(entries, key) {
        Some(tag @ Tag::Compound(inner)) if !inner.is_empty() => Some(tag.clone()),
        _ => None,
    }
}

/// `Entity.load` 的 `Tags`：`Codec.STRING.listOf()` 读出来逐个加进 `HashSet`（按它的遍历顺序
/// 排、去重）；不是列表时按空，列表里不是字符串的元素丢掉（`resultOrPartial`）。
///
/// `Tags` in `Entity.load`: `Codec.STRING.listOf()` added to the `HashSet` one by one (in
/// its iteration order, deduplicated); a non-list reads as empty and non-string elements
/// are dropped (`resultOrPartial`).
fn decode_tags(tag: Option<&Tag>) -> Vec<String> {
    let Some(Tag::List(values)) = tag else {
        return Vec::new();
    };
    let strings = values
        .iter()
        .filter_map(|value| match value {
            Tag::String(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    mc_bamboo_protocol::components::java_hash::hash_set_order(strings)
}

/// `Abilities.Packed.CODEC`：七项都是 `ExtraCodecs.optionalAlwaysPresentFieldOf`，哪一项读坏
/// 那一项取缺省，其余照读。
///
/// `Abilities.Packed.CODEC`: all seven fields are `ExtraCodecs.optionalAlwaysPresentFieldOf`;
/// a malformed field takes its default and the others still read.
fn decode_abilities(entries: &[(String, Tag)]) -> Abilities {
    let default = Abilities::default();
    let flag = |key: &str, default: bool| {
        field_of(entries, key)
            .and_then(codec_bool)
            .unwrap_or(default)
    };
    let speed = |key: &str, default: f32| {
        field_of(entries, key)
            .and_then(codec_f32)
            .unwrap_or(default)
    };
    Abilities {
        invulnerable: flag("invulnerable", default.invulnerable),
        flying: flag("flying", default.flying),
        may_fly: flag("mayfly", default.may_fly),
        instabuild: flag("instabuild", default.instabuild),
        may_build: flag("mayBuild", default.may_build),
        fly_speed: speed("flySpeed", default.fly_speed),
        walk_speed: speed("walkSpeed", default.walk_speed),
    }
}

/// 解 `warden_spawn_tracker`：缺字段回默认 0，坏值回默认值。
fn decode_warden_spawn_tracker(tag: Option<&Tag>) -> WardenSpawnTracker {
    let mut tracker = WardenSpawnTracker::default();
    let Some(Tag::Compound(entries)) = tag else {
        return tracker;
    };
    tracker.ticks_since_last_warning = opt_int(entries, "ticks_since_last_warning", 0)
        .unwrap_or(0)
        .max(0);
    tracker.warning_level = opt_int(entries, "warning_level", 0).unwrap_or(0).max(0);
    tracker.cooldown_ticks = opt_int(entries, "cooldown_ticks", 0).unwrap_or(0).max(0);
    tracker
}

/// 编一个物品列表。官方 `ItemStackWithSlot` 列表逐条写；一条编不出来只丢那一条，
/// 列表本身照写，不能因为一件坏物品让整个键消失（读回来就是空物品栏）。
///
/// Encode an item list entry by entry. One entry that cannot be encoded is
/// skipped and the list is still written: a single bad item must not make the
/// whole key vanish, which would read back as an empty inventory.
fn encode_items(items: &[SlottedItem]) -> Tag {
    Tag::List(
        items
            .iter()
            .filter(|item| !item.stack.is_empty())
            .filter_map(|item| slots::encode_slotted(item).ok())
            .collect(),
    )
}

/// 解一个物品列表，把跳过的条目记进 `problems`。
fn decode_items(tag: &Tag, size: usize, problems: &mut Vec<slots::ItemProblem>) -> DecodedItems {
    let mut decoded = slots::decode_list(tag, size);
    problems.append(&mut decoded.problems);
    decoded
}

/// 一个复合标签里的字段（`CompoundTag` 键序无关，重名按最后一次出现）。
///
/// Looks up a field in a compound tag. Duplicate keys use the last one.
pub fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn field_of<'a>(entries: &'a [(String, Tag)], key: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn push(entries: &mut Vec<(String, Tag)>, key: &str, value: Tag) {
    entries.push((key.to_owned(), value));
}

/// 官方 `FloatTag.valueOf` / `DoubleTag.valueOf` 对 `0.0` 返回共享的 ZERO：
/// `fcmpl` / `dcmpl` 把 `-0.0` 也当成 0，所以写进文件的负零是正零。
/// NaN 和无穷值照原样写。
///
/// Official `FloatTag.valueOf` / `DoubleTag.valueOf` return the shared ZERO
/// for `0.0`: `fcmpl` / `dcmpl` treat `-0.0` as zero, so a written negative
/// zero becomes a positive zero. NaN and infinities keep their bits.
fn zero_float(value: f32) -> Tag {
    Tag::Float(if value == 0.0 { 0.0 } else { value })
}

fn zero_double(value: f64) -> Tag {
    Tag::Double(if value == 0.0 { 0.0 } else { value })
}

fn bad(name: &'static str, message: impl Into<String>) -> PlayerDataError {
    PlayerDataError::Malformed {
        name,
        message: message.into(),
    }
}

/// `GlobalPos.MAP_CODEC`：`dimension`（`Level.RESOURCE_KEY_CODEC`）和 `pos`（`BlockPos.CODEC`）
/// 两项都要读得出来；`pos` 长了取前三个。读不出来是 `None`。
///
/// `GlobalPos.MAP_CODEC`: both `dimension` (`Level.RESOURCE_KEY_CODEC`) and `pos`
/// (`BlockPos.CODEC`) must read; a longer `pos` keeps its first three. `None` otherwise.
fn global_pos(tag: &Tag) -> Option<(String, [i32; 3])> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let dimension = codec_identifier(field_of(entries, "dimension")?)?;
    let pos = fixed_ints::<3>(field_of(entries, "pos"))?;
    Some((dimension, pos))
}

/// `Identifier.CODEC`：字符串而且是合法标识符，没写命名空间补 `minecraft:`。
///
/// `Identifier.CODEC`: a string holding a valid identifier, `minecraft:` added when the
/// namespace is omitted.
fn codec_identifier(tag: &Tag) -> Option<String> {
    match tag {
        Tag::String(raw) => mc_bamboo_protocol::components::cursor::parse_identifier(raw).ok(),
        _ => None,
    }
}

/// `Codec.INT`：数值标签的 `Number.intValue()`（浮点截断、饱和，长整数取低 32 位）。
///
/// `Codec.INT`: `Number.intValue()` of a numeric tag (floats truncate and saturate, a long
/// keeps its low 32 bits).
fn codec_int(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Long(value) => Some(*value as i32),
        _ => number(tag).map(|value| value as i32),
    }
}

/// `GameType.byId`：越界按 `OutOfBoundsStrategy.ZERO` 回到生存（0）。
///
/// `GameType.byId`: out of range falls back to survival (0) by `OutOfBoundsStrategy.ZERO`.
fn legacy_game_type(id: i32) -> i32 {
    if (0..=3).contains(&id) {
        id
    } else {
        DEFAULT_GAME_TYPE
    }
}

fn compound<'a>(tag: &'a Tag, name: &'static str) -> Result<&'a [(String, Tag)], PlayerDataError> {
    match tag {
        Tag::Compound(entries) => Ok(entries),
        _ => Err(bad(name, "expected a compound tag")),
    }
}

/// 官方 `DynamicOps.getNumberValue`：任意数值标签都能解出目标数值。
fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

/// 官方 `Number.intValue()`：长整数截低 32 位（`(int) long`），浮点数饱和截断。
///
/// Official `Number.intValue()`: a long keeps its low 32 bits (`(int) long`), floating
/// point values truncate and saturate.
fn as_int(tag: &Tag, name: &'static str) -> Result<i32, PlayerDataError> {
    match tag {
        Tag::Long(value) => Ok(*value as i32),
        _ => number(tag)
            .map(|value| value as i32)
            .ok_or_else(|| bad(name, "expected a number")),
    }
}

/// codec 读的 int（`Codec.INT` 经 `NbtOps`，装箱后 `Number.intValue()`）：浮点截断，
/// 不是数字报错。
///
/// An int read through a codec (`Codec.INT` via `NbtOps`, the boxed `Number.intValue()`):
/// floating point truncates, anything but a number is an error.
fn opt_int(
    entries: &[(String, Tag)],
    key: &'static str,
    default: i32,
) -> Result<i32, PlayerDataError> {
    match field_of(entries, key) {
        Some(tag) => as_int(tag, key),
        None => Ok(default),
    }
}

/// 官方 `NumericTag.intValue()`：字节、短整数、整数照原值，长整数取低 32 位，
/// 浮点数 `Mth.floor` 后饱和成 int（NaN 得 0）。
///
/// Official `NumericTag.intValue()`: bytes, shorts and ints as they are, a long keeps its low
/// 32 bits, floating point goes through `Mth.floor` and saturates to an int (NaN gives 0).
fn numeric_int(tag: &Tag) -> Option<i32> {
    Some(match tag {
        Tag::Byte(v) => i32::from(*v),
        Tag::Short(v) => i32::from(*v),
        Tag::Int(v) => *v,
        Tag::Long(v) => *v as i32,
        Tag::Float(v) => f64::from(*v).floor() as i32,
        Tag::Double(v) => v.floor() as i32,
        _ => return None,
    })
}

/// 官方 `NumericTag.floatValue()`：长整数直接转 float（不经 double），双精度舍入成 float。
///
/// Official `NumericTag.floatValue()`: a long converts to float directly (not through
/// double), a double rounds to float.
fn numeric_float(tag: &Tag) -> Option<f32> {
    Some(match tag {
        Tag::Byte(v) => f32::from(*v),
        Tag::Short(v) => f32::from(*v),
        Tag::Int(v) => *v as f32,
        Tag::Long(v) => *v as f32,
        Tag::Float(v) => *v,
        Tag::Double(v) => *v as f32,
        _ => return None,
    })
}

/// `TagValueInput.getIntOr`：不是数值标签就用缺省值。
/// `TagValueInput.getIntOr`: anything but a numeric tag reads as the default.
fn get_int_or(entries: &[(String, Tag)], key: &str, default: i32) -> i32 {
    field_of(entries, key)
        .and_then(numeric_int)
        .unwrap_or(default)
}

/// `TagValueInput.getShortOr`：`NumericTag.shortValue()`，即 `intValue()` 的低 16 位。
/// `TagValueInput.getShortOr`: `NumericTag.shortValue()`, the low 16 bits of `intValue()`.
fn get_short_or(entries: &[(String, Tag)], key: &str, default: i16) -> i16 {
    field_of(entries, key)
        .and_then(numeric_int)
        .map_or(default, |value| value as i16)
}

/// `TagValueInput.getBooleanOr`：`NumericTag.byteValue() != 0`，只看 `intValue()` 的低 8 位。
/// `TagValueInput.getBooleanOr`: `NumericTag.byteValue() != 0`, only the low 8 bits of
/// `intValue()` count.
fn get_boolean_or(entries: &[(String, Tag)], key: &str, default: bool) -> bool {
    field_of(entries, key)
        .and_then(numeric_int)
        .map_or(default, |value| value as i8 != 0)
}

/// `TagValueInput.getFloatOr`。 / `TagValueInput.getFloatOr`.
fn get_float_or(entries: &[(String, Tag)], key: &str, default: f32) -> f32 {
    field_of(entries, key)
        .and_then(numeric_float)
        .unwrap_or(default)
}

/// `TagValueInput.getDoubleOr`。 / `TagValueInput.getDoubleOr`.
fn get_double_or(entries: &[(String, Tag)], key: &str, default: f64) -> f64 {
    field_of(entries, key).and_then(number).unwrap_or(default)
}

/// `Codec.FLOAT` 经 `NbtOps.getNumberValue`：装箱后 `Number.floatValue()`，长整数直接转 float。
///
/// `Codec.FLOAT` through `NbtOps.getNumberValue`: the boxed `Number.floatValue()`, a long
/// converting to float directly.
fn codec_f32(tag: &Tag) -> Option<f32> {
    numeric_float(tag)
}

/// codec 读的布尔（`Codec.BOOL` 经 `NbtOps.getBooleanValue`）：数值不等于 0 就是真。
///
/// A boolean read through a codec (`Codec.BOOL` via `NbtOps.getBooleanValue`): any nonzero
/// number is true.
fn codec_bool(tag: &Tag) -> Option<bool> {
    number(tag).map(|value| value != 0.0)
}

/// `NbtOps` 的列表视图（`getList`）：列表原样，三种数字数组逐个展开；别的标签不是列表。
///
/// The `NbtOps` list view (`getList`): a list as is, the three numeric arrays element by
/// element; any other tag is not a list.
fn list_view(tag: &Tag) -> Option<Vec<Tag>> {
    Some(match tag {
        Tag::List(values) => values.clone(),
        Tag::ByteArray(values) => values.iter().map(|v| Tag::Byte(*v)).collect(),
        Tag::IntArray(values) => values.iter().map(|v| Tag::Int(*v)).collect(),
        Tag::LongArray(values) => values.iter().map(|v| Tag::Long(*v)).collect(),
        _ => return None,
    })
}

/// `Util.fixedSize`：长了取前 `N` 个当部分结果，短了读不出来。
///
/// `Util.fixedSize`: a longer list keeps its first `N` as the partial result; a shorter one
/// does not read.
fn fixed_size<T: Copy + Default, const N: usize>(values: &[T]) -> Option<[T; N]> {
    let mut out = [T::default(); N];
    out.copy_from_slice(values.get(..N)?);
    Some(out)
}

/// `Vec3.CODEC`（`Codec.DOUBLE.listOf()` 加 `fixedSize`）：`ListCodec` 跳过读不出来的元素，
/// 剩下的按 `fixedSize` 取。
///
/// `Vec3.CODEC` (`Codec.DOUBLE.listOf()` plus `fixedSize`): `ListCodec` skips elements that
/// do not read and `fixedSize` applies to the rest.
fn fixed_doubles<const N: usize>(tag: Option<&Tag>) -> Option<[f64; N]> {
    let values: Vec<f64> = list_view(tag?)?.iter().filter_map(number).collect();
    fixed_size(&values)
}

/// `Vec2.CODEC`（`Codec.FLOAT.listOf()` 加 `fixedSize`），同 [`fixed_doubles`]。
///
/// `Vec2.CODEC` (`Codec.FLOAT.listOf()` plus `fixedSize`), as [`fixed_doubles`].
fn fixed_floats<const N: usize>(tag: Option<&Tag>) -> Option<[f32; N]> {
    let values: Vec<f32> = list_view(tag?)?.iter().filter_map(codec_f32).collect();
    fixed_size(&values)
}

/// `Codec.INT_STREAM` 加 `fixedSize`（`UUIDUtil.CODEC`、`BlockPos.CODEC`）：`DynamicOps.getIntStream`
/// 要每个元素都是数字，否则整个读不出来。
///
/// `Codec.INT_STREAM` plus `fixedSize` (`UUIDUtil.CODEC`, `BlockPos.CODEC`):
/// `DynamicOps.getIntStream` needs every element to be a number, else nothing reads.
fn fixed_ints<const N: usize>(tag: Option<&Tag>) -> Option<[i32; N]> {
    let values = list_view(tag?)?
        .iter()
        .map(codec_int)
        .collect::<Option<Vec<i32>>>()?;
    fixed_size(&values)
}

/// 从游戏层的公开值造一份玩家存档（只是转换函数，不接进进服 / 离服流程）。
///
/// 这里只接受必要的字段，避免存档层依赖游戏层的私有类型。没有对应运行时状态的字段
/// 用官方默认值：血量恒 20、饥饿 / 能力从游戏模式推。速度（`Motion`）和摔落
/// 距离（`fall_distance`）游戏层也有，但要保存它们的调用方在拿到结果后自己填。
impl PlayerData {
    pub fn from_runtime_parts(parts: &RuntimeParts<'_>) -> Self {
        let mut data = Self {
            uuid: uuid_to_ints(parts.uuid),
            ..Self::default()
        };
        data.position = parts.position;
        data.rotation = parts.rotation;
        data.on_ground = parts.on_ground;
        data.dimension = OVERWORLD.to_owned();
        data.game_type = parts.game_type;
        data.abilities = Abilities::for_game_type(parts.game_type);
        data.selected_item_slot = parts.selected_slot;
        data.xp_p = parts.xp_p;
        data.xp_level = parts.xp_level;
        data.xp_total = parts.xp_total;
        data.xp_seed = parts.xp_seed;
        data.score = parts.score;
        // 菜单槽 5..8 是头、胸、腿、脚，9..35 是背包，36..44 是快捷栏，45 是副手。
        // 官方 `Inventory.items` 只有快捷栏 0..8 和背包 9..35；装备和副手在
        // `LivingEntity.equipment` 里。
        // Menu slots 5..8 are head, chest, legs, feet; 9..35 the main inventory;
        // 36..44 the hotbar; 45 the offhand. Vanilla `Inventory.items` holds only
        // the hotbar and main inventory; equipment lives in `LivingEntity.equipment`.
        const MENU_SLOTS: usize = 46;
        let mut inventory = Vec::new();
        for (menu, stack) in parts.menu_slots.iter().enumerate().take(MENU_SLOTS) {
            if stack.is_empty() {
                continue;
            }
            let worn = match menu {
                5 => Some(&mut data.equipment.head),
                6 => Some(&mut data.equipment.chest),
                7 => Some(&mut data.equipment.legs),
                8 => Some(&mut data.equipment.feet),
                45 => Some(&mut data.equipment.offhand),
                _ => None,
            };
            if let Some(worn) = worn {
                *worn = stack.clone();
                continue;
            }
            let Some(slot) = menu_to_disk(menu) else {
                continue;
            };
            inventory.push(SlottedItem {
                slot,
                stack: stack.clone(),
            });
        }
        data.inventory = inventory;
        data.ender_items = parts
            .ender_slots
            .iter()
            .enumerate()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(slot, stack)| SlottedItem {
                slot: slot as i32,
                stack: stack.clone(),
            })
            .collect();
        data
    }
}

/// [`PlayerData::from_runtime_parts`] 的输入，只含游戏层已经公开的值。
pub struct RuntimeParts<'a> {
    pub uuid: [u8; 16],
    pub position: [f64; 3],
    pub rotation: [f32; 2],
    pub on_ground: bool,
    pub game_type: i32,
    pub selected_slot: i32,
    /// `Inventory::slots` 的 46 个菜单槽。
    pub menu_slots: &'a [ItemStack],
    /// `EnderChest::slots` 的 27 格。
    pub ender_slots: &'a [ItemStack],
    /// 官方 `XpP`：进度条，浮点。
    pub xp_p: f32,
    /// 官方 `XpLevel`。
    pub xp_level: i32,
    /// 官方 `XpTotal`。
    pub xp_total: i32,
    /// 官方 `XpSeed`，也是 `Player.enchantmentSeed`。
    pub xp_seed: i32,
    /// 官方 `Score`。
    pub score: i32,
}

fn menu_to_disk(slot: usize) -> Option<i32> {
    // 官方 `Inventory.items` 的下标：0..8 快捷栏、9..35 背包。
    // Bamboo 的 `InventoryMenu` 槽位：`menu_slot(i)` 把 0..8 挪到 36..44，
    // 9..35 原样；0..4 是合成格不存，5..8 和 45 是装备，走 `equipment`。
    // Vanilla `Inventory.items`: 0..8 hotbar, 9..35 main. Menu slots 0..4 are the
    // crafting grid (not saved); 5..8 and 45 are equipment and go to `equipment`.
    let disk = match slot {
        9..=35 => slot,
        36..=44 => slot - 36,
        _ => return None,
    };
    Some(disk as i32)
}

fn uuid_to_ints(bytes: [u8; 16]) -> [i32; 4] {
    let mut out = [0_i32; 4];
    for (index, chunk) in bytes.chunks(4).enumerate() {
        out[index] = i32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::items::STONE;

    fn sample() -> PlayerData {
        let mut data = PlayerData {
            uuid: [1, 2, 3, 4],
            ..PlayerData::default()
        };
        data.position = [1.5, -62.0, 1e300];
        data.rotation = [-179.5, 89.0];
        data.on_ground = true;
        data.game_type = 1;
        data.abilities = Abilities::for_game_type(1);
        data.inventory = vec![
            SlottedItem {
                slot: 0,
                stack: ItemStack::new(STONE, 1),
            },
            SlottedItem {
                slot: 35,
                stack: ItemStack::new(STONE, 99),
            },
        ];
        data.ender_items = vec![SlottedItem {
            slot: 26,
            stack: ItemStack::new(STONE, 7),
        }];
        data.selected_item_slot = 8;
        data
    }

    /// 一件编不出来的物品不能连累整张物品栏：`Inventory` / `EnderItems` 照常写出
    /// 其余的物品。整个键不写的话，下一次进服物品栏就是空的。
    ///
    /// One item that cannot be encoded must not take the whole list with it:
    /// `Inventory` / `EnderItems` still carry every other item. Omitting the key
    /// would hand the player an empty inventory on the next join.
    #[test]
    fn one_unencodable_item_does_not_drop_the_whole_inventory() {
        let bad = ItemStack::new(STONE, 1000);
        assert!(
            slots::encode_item(&bad).is_err(),
            "the count is outside 1..=99"
        );
        let mut data = sample();
        data.inventory = vec![
            SlottedItem {
                slot: 0,
                stack: bad.clone(),
            },
            SlottedItem {
                slot: 1,
                stack: ItemStack::new(STONE, 5),
            },
        ];
        data.ender_items = vec![
            SlottedItem {
                slot: 3,
                stack: bad,
            },
            SlottedItem {
                slot: 4,
                stack: ItemStack::new(STONE, 6),
            },
        ];
        let back = PlayerData::decode(&data.encode()).unwrap();
        assert_eq!(
            back.inventory,
            vec![SlottedItem {
                slot: 1,
                stack: ItemStack::new(STONE, 5),
            }]
        );
        assert_eq!(
            back.ender_items,
            vec![SlottedItem {
                slot: 4,
                stack: ItemStack::new(STONE, 6),
            }]
        );
    }

    #[test]
    fn gzip_round_trip() {
        let data = sample();
        let bytes = data.to_gzip().unwrap();
        let decoded = PlayerData::from_gzip(&bytes).unwrap();
        // 浮点按位相等：这里的坐标都是能精确表示的数。
        assert_eq!(decoded.position, data.position);
        assert_eq!(decoded.inventory, data.inventory);
        assert_eq!(decoded.ender_items, data.ender_items);
        assert_eq!(decoded.abilities, data.abilities);
        assert_eq!(decoded.to_gzip().unwrap(), bytes);
    }

    /// `ServerPlayer.saveParentVehicle`：非空的 `RootVehicle` 连嵌套的 `Passengers`
    /// 一起原样写回；没骑东西时顶层不能有这个键；坏类型按没有处理。
    #[test]
    fn root_vehicle_round_trips_with_nested_passengers() {
        let mut data = sample();
        let nested = Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:pig".to_owned())),
            (
                "Pos".to_owned(),
                Tag::List(vec![
                    Tag::Double(1.5),
                    Tag::Double(64.0),
                    Tag::Double(-3.25),
                ]),
            ),
        ]);
        let vehicle = Tag::Compound(vec![
            ("Attach".to_owned(), Tag::IntArray(vec![1, 2, 3, 4])),
            ("Entity".to_owned(), nested.clone()),
        ]);
        data.root_vehicle = Some(vehicle.clone());
        let bytes = data.to_gzip().unwrap();
        let decoded = PlayerData::from_gzip(&bytes).unwrap();
        assert_eq!(decoded.root_vehicle, Some(vehicle.clone()));
        assert_eq!(decoded.to_gzip().unwrap(), bytes);
        assert_eq!(field(&data.encode(), "RootVehicle"), Some(&vehicle));
        // 没骑东西时不写键（官方 `storeNullable` 的空分支）。
        assert_eq!(field(&sample().encode(), "RootVehicle"), None);
        // 客户端 / 存档里来的坏值不能 panic，也不能留一份假的 `RootVehicle`。
        let bad = PlayerData::decode(&Tag::Compound(vec![(
            "RootVehicle".to_owned(),
            Tag::String("oops".to_owned()),
        )]))
        .unwrap();
        assert_eq!(bad.root_vehicle, None);
    }

    #[test]
    fn unknown_top_level_and_nested_keys_are_preserved() {
        let mut tag = sample().encode();
        if let Tag::Compound(entries) = &mut tag {
            entries.push(("bamboo:custom".to_owned(), Tag::Long(-9)));
            if let Some((_, Tag::Compound(abilities))) =
                entries.iter_mut().find(|(key, _)| key == "abilities")
            {
                abilities.push(("bamboo:nested".to_owned(), Tag::String("keep".to_owned())));
            }
        }
        let mut plain = Vec::new();
        mc_bamboo_nbt::write_named("", &tag, &mut plain);
        let decoded = PlayerData::from_named(&plain).unwrap();
        assert_eq!(decoded.preserved.len(), 1);
        assert_eq!(decoded.preserved[0].0, "bamboo:custom");
        assert_eq!(decoded.nested_preserved.len(), 1);
        let encoded = decoded.encode();
        assert_eq!(field(&encoded, "bamboo:custom"), Some(&Tag::Long(-9)));
        let abilities = field(&encoded, "abilities").unwrap();
        assert_eq!(
            field(abilities, "bamboo:nested"),
            Some(&Tag::String("keep".to_owned()))
        );
    }

    /// 根名字不是空串也照读（官方 `NbtIo.readUnnamedTag` 跳过根名）。
    ///
    /// A root name other than the empty string still reads (vanilla
    /// `NbtIo.readUnnamedTag` skips the root name).
    #[test]
    fn a_named_root_still_reads() {
        let data = sample();
        let bytes = write_compressed("Player", &data.encode(), Compression::Gzip).unwrap();
        assert_eq!(PlayerData::from_gzip(&bytes).unwrap(), data);
        let mut plain = Vec::new();
        mc_bamboo_nbt::write_named("Player", &data.encode(), &mut plain);
        assert_eq!(PlayerData::from_named(&plain).unwrap(), data);
    }

    /// 用 codec 读的字段读坏只让那一项缺省（`TagValueInput.read` 取部分结果），整份照读。
    ///
    /// A malformed codec field defaults only that field (`TagValueInput.read` keeps the
    /// partial result); the rest of the file still reads.
    #[test]
    fn malformed_codec_fields_default_only_that_field() {
        let compound = |entries: Vec<(&str, Tag)>| {
            Tag::Compound(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        };
        let tag = compound(vec![
            ("UUID", Tag::Int(5)),
            ("Pos", Tag::String("oops".to_owned())),
            (
                "Rotation",
                Tag::List(vec![Tag::Float(45.0), Tag::Float(-10.0), Tag::Float(3.0)]),
            ),
            ("Motion", Tag::List(vec![Tag::Double(0.5)])),
            ("Dimension", Tag::String("the_nether".to_owned())),
            ("playerGameType", Tag::Int(7)),
            ("previousPlayerGameType", Tag::String("1".to_owned())),
            (
                "abilities",
                compound(vec![
                    ("flying", Tag::String("yes".to_owned())),
                    ("mayfly", Tag::Byte(1)),
                    ("flySpeed", Tag::Float(0.2)),
                ]),
            ),
            (
                "LastDeathLocation",
                compound(vec![
                    ("dimension", Tag::String("minecraft:the_end".to_owned())),
                    ("pos", Tag::IntArray(vec![7, 8, 9, 10])),
                ]),
            ),
            ("Health", Tag::String("oops".to_owned())),
            ("XpLevel", Tag::Int(7)),
        ]);
        let data = PlayerData::decode(&tag).unwrap();
        assert_eq!(
            data.unread,
            Unread {
                uuid: true,
                position: true,
                ..Unread::default()
            }
        );
        assert_eq!(data.position, [0.0; 3]);
        assert_eq!(data.rotation, [45.0, -10.0]);
        assert_eq!(data.motion, [0.0; 3]);
        assert_eq!(data.dimension, "minecraft:the_nether");
        assert_eq!(data.game_type, 0);
        assert_eq!(data.previous_game_type, None);
        assert!(!data.abilities.flying);
        assert!(data.abilities.may_fly);
        assert_eq!(data.abilities.fly_speed, 0.2);
        assert_eq!(
            data.last_death_location,
            Some(("minecraft:the_end".to_owned(), [7, 8, 9]))
        );
        assert_eq!(data.health, DEFAULT_HEALTH);
        assert_eq!(data.xp_level, 7);
        let empty = PlayerData::decode(&Tag::Compound(Vec::new())).unwrap();
        assert_eq!(
            empty.unread,
            Unread {
                dimension: true,
                position: true,
                rotation: true,
                game_type: true,
                uuid: true,
            }
        );
    }

    /// `ShoulderEntityLeft` / `Right`：整只鹦鹉的 NBT 存读往返，空肩不写键。
    #[test]
    fn shoulder_entities_round_trip_and_are_omitted_when_empty() {
        let parrot = Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:parrot".to_owned())),
            ("Variant".to_owned(), Tag::Int(2)),
            ("Silent".to_owned(), Tag::Byte(0)),
        ]);
        let mut data = sample();
        data.shoulder_left = Some(parrot.clone());
        let tag = data.encode();
        assert_eq!(field(&tag, "ShoulderEntityLeft"), Some(&parrot));
        assert_eq!(field(&tag, "ShoulderEntityRight"), None);
        let decoded = PlayerData::decode(&tag).unwrap();
        assert_eq!(decoded.shoulder_left, Some(parrot));
        assert_eq!(decoded.shoulder_right, None);
        assert_eq!(decoded.encode(), tag);
        // 空复合标签和坏类型都按空肩处理，不 panic。
        let empty = PlayerData::decode(&Tag::Compound(vec![(
            "ShoulderEntityLeft".to_owned(),
            Tag::Compound(Vec::new()),
        )]))
        .unwrap();
        assert_eq!(empty.shoulder_left, None);
        let broken = PlayerData::decode(&Tag::Compound(vec![(
            "ShoulderEntityRight".to_owned(),
            Tag::Int(7),
        )]))
        .unwrap();
        assert_eq!(broken.shoulder_right, None);
    }

    #[test]
    fn previous_game_type_reads_an_optional_legacy_id() {
        for (tag, expected) in [
            (Tag::String("2".into()), None),
            (Tag::Long(0x100000002), Some(2)),
        ] {
            let root = Tag::Compound(vec![("previousPlayerGameType".into(), tag)]);
            assert_eq!(
                PlayerData::decode(&root).unwrap().previous_game_type,
                expected
            );
        }
    }

    /// `get*Or` 字段照 `NumericTag`：浮点先 `Mth.floor`，short / byte 取低位，`Air` 读成 int、
    /// 写的时候才截成 short；不是数值标签按缺省，不让整份存档读失败。
    ///
    /// `get*Or` fields follow `NumericTag`: floats through `Mth.floor`, shorts and bytes keep
    /// the low bits, `Air` reads as an int and is narrowed only when written; a non-numeric tag
    /// reads as the default instead of failing the whole file.
    #[test]
    fn get_or_fields_follow_numeric_tag_narrowing() {
        let root = Tag::Compound(vec![
            ("Fire".into(), Tag::Int(40_000)),
            ("Air".into(), Tag::Int(70_000)),
            ("HurtTime".into(), Tag::Float(-0.5)),
            ("SleepTimer".into(), Tag::Long(65_537)),
            ("OnGround".into(), Tag::Int(256)),
            ("FallFlying".into(), Tag::Double(-0.25)),
            ("TicksFrozen".into(), Tag::Double(-2.5)),
            ("XpP".into(), Tag::Long((1_i64 << 60) + (1_i64 << 36) + 1)),
            ("Health".into(), Tag::String("5".into())),
        ]);
        let data = PlayerData::decode(&root).unwrap();
        assert_eq!(data.fire, -25_536);
        assert_eq!(data.air, 70_000);
        assert_eq!(data.hurt_time, -1);
        assert_eq!(data.sleep_timer, 1);
        assert!(!data.on_ground);
        assert!(data.fall_flying);
        assert_eq!(data.ticks_frozen, -3);
        assert_eq!(data.xp_p, ((1_i64 << 60) + (1_i64 << 37)) as f32);
        assert_eq!(data.health, DEFAULT_HEALTH);
        let Tag::Compound(written) = data.encode() else {
            panic!("player data encodes to a compound");
        };
        assert!(
            written
                .iter()
                .any(|(key, value)| key == "Air" && *value == Tag::Short(4_464))
        );
    }

    #[test]
    fn missing_fields_have_official_defaults() {
        let tag = Tag::Compound(vec![(
            "Dimension".to_owned(),
            Tag::String("minecraft:the_end".to_owned()),
        )]);
        let data = PlayerData::decode(&tag).unwrap();
        assert_eq!(data.dimension, "minecraft:the_end");
        assert_eq!(data.air, DEFAULT_AIR);
        assert_eq!(data.food_level, DEFAULT_FOOD_LEVEL);
        assert_eq!(data.data_version, version::DATA_VERSION);
        assert_eq!(data.abilities.fly_speed, DEFAULT_FLY_SPEED);
    }

    #[test]
    fn fuzz_truncation_flips_and_bad_tags_do_not_panic() {
        let bytes = sample().to_gzip().unwrap();
        for cut in 0..bytes.len().min(64) {
            let _ = PlayerData::from_gzip(&bytes[..bytes.len() - cut]);
        }
        for index in 0..bytes.len().min(64) {
            let mut flipped = bytes.clone();
            flipped[index] ^= 0x5a;
            let _ = PlayerData::from_gzip(&flipped);
        }
        let mut plain = Vec::new();
        mc_bamboo_nbt::write_named("", &Tag::Compound(Vec::new()), &mut plain);
        for _ in 0..256 {
            let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
            let mut random = Vec::new();
            for _ in 0..128 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                random.push((state >> 24) as u8);
            }
            let _ = PlayerData::from_named(&random);
        }
        // 类型不对、超大列表也不能让解码 panic。
        let huge = Tag::Compound(vec![(
            "Inventory".to_owned(),
            Tag::List(vec![Tag::Int(0); 8192]),
        )]);
        let mut plain = Vec::new();
        mc_bamboo_nbt::write_named("", &huge, &mut plain);
        let decoded = PlayerData::from_named(&plain).unwrap();
        assert_eq!(decoded.problems.len(), 8192);
        assert!(decoded.inventory.is_empty());
    }

    /// `respawn`（`RespawnConfig.CODEC`）和 `entered_nether_pos` 往返；`forced` 为假时不写；
    /// 角度越界或缺 `yaw` / `pitch` / `dimension` 时读不出来（官方 codec 报错，`ValueInput.read`
    /// 给空），也不进 `preserved`。
    ///
    /// `respawn` (`RespawnConfig.CODEC`) and `entered_nether_pos` round-trip;
    /// `forced` is omitted when false; an out-of-range angle or a missing
    /// `yaw` / `pitch` / `dimension` reads as absent (the vanilla codec fails
    /// and `ValueInput.read` is empty) and is not preserved either.
    #[test]
    fn respawn_config_and_entered_nether_pos_round_trip() {
        let mut data = sample();
        data.respawn = Some(RespawnConfig {
            dimension: "minecraft:the_nether".to_owned(),
            pos: [3, 64, -9],
            yaw: -45.0,
            pitch: 10.0,
            forced: false,
        });
        data.entered_nether_pos = Some([10.5, 70.0, -2.25]);
        let tag = data.encode();
        let Tag::Compound(root) = &tag else {
            panic!("根是复合标签");
        };
        let Some(Tag::Compound(entries)) = field_of(root, "respawn") else {
            panic!("写了 respawn");
        };
        assert!(
            entries.iter().all(|(key, _)| key != "forced"),
            "forced 为假时不写"
        );
        let back = PlayerData::decode(&tag).unwrap();
        assert_eq!(back.respawn, data.respawn);
        assert_eq!(back.entered_nether_pos, data.entered_nether_pos);
        assert!(back.preserved.iter().all(|(key, _)| key != "respawn"));

        let forced = RespawnConfig {
            forced: true,
            ..data.respawn.clone().unwrap()
        };
        assert_eq!(RespawnConfig::from_tag(&forced.tag()), Some(forced));
        let bad = |entries: Vec<(&str, Tag)>| {
            RespawnConfig::from_tag(&Tag::Compound(
                entries
                    .into_iter()
                    .map(|(key, tag)| (key.to_owned(), tag))
                    .collect(),
            ))
        };
        let pos = || Tag::IntArray(vec![1, 2, 3]);
        let dim = || Tag::String("minecraft:overworld".to_owned());
        assert_eq!(
            bad(vec![
                ("dimension", dim()),
                ("pos", pos()),
                ("yaw", Tag::Float(0.0))
            ]),
            None,
            "缺 pitch"
        );
        assert_eq!(
            bad(vec![
                ("dimension", dim()),
                ("pos", pos()),
                ("yaw", Tag::Float(181.0)),
                ("pitch", Tag::Float(0.0)),
            ]),
            None,
            "yaw 越界"
        );
        assert_eq!(
            bad(vec![
                ("pos", pos()),
                ("yaw", Tag::Float(0.0)),
                ("pitch", Tag::Float(0.0)),
            ]),
            None,
            "缺 dimension"
        );
    }
}
