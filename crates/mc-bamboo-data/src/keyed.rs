//! 服务端主要按键使用的启动表：对话框、旗帜图案、陶罐图案、盔甲纹饰的图案和材料、唱片、
//! 乐器。包改了它们的世界会给条目重新编号（官方按 `Identifier` 排序注册），服务端写死的
//! 核心 ID 和默认组件里的核心 ID 都要换成本世界的 ID 才能发给客户端。
//!
//! 唱片和乐器的读者还要条目内容（比较器输出、吹奏时长和音效），其余几张表只要键。
//! 核心世界不碰线程局部：读者直接用核心表。
//!
//! Startup tables the server mostly uses by key: dialogs, banner and pot patterns, armour trim
//! patterns and materials, jukebox songs and instruments. A world whose packs changed one renumbers
//! the entries (official registration sorts by `Identifier`), so core ids written in the server and
//! in default components become this world's ids before they reach a client.
//!
//! Readers of songs and instruments also need the entry content (comparator output, use duration
//! and sound); the other tables only need keys. A core world never touches the thread-local: readers
//! use the core tables directly.

use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{registries::SYNCED_REGISTRIES, variant::SoundRef};

/// 接入的按键表。
///
/// The wired keyed tables.
pub const KEYED_TABLES: &[&str] = &[
    BANNER_PATTERN,
    DAMAGE_TYPE,
    DECORATED_POT_PATTERN,
    DIALOG,
    ENCHANTMENT,
    INSTRUMENT,
    JUKEBOX_SONG,
    TRIM_MATERIAL,
    TRIM_PATTERN,
    WORLD_CLOCK,
];

/// 群系注册表。 / The biome registry.
pub const BIOME: &str = "minecraft:worldgen/biome";

/// 在绑定世界的群系键上执行查询，不复制包里的名字。
/// Read a bound biome key without cloning a pack name.
#[inline]
pub fn with_biome_key<T>(id: i32, read: impl FnOnce(Option<&str>) -> T) -> T {
    if let Some(world) = world()
        && let Some(table) = world.keyed(BIOME)
    {
        return read(table.keys.get(id as usize).map(String::as_str));
    }
    read(crate::registries::biome::name_of(id))
}

/// `minecraft:banner_pattern`。
pub const BANNER_PATTERN: &str = "minecraft:banner_pattern";
/// `minecraft:worldgen/block_state_provider`。
pub const BLOCK_STATE_PROVIDER: &str = "minecraft:worldgen/block_state_provider";
/// `minecraft:block_transformer`。
pub const BLOCK_TRANSFORMER: &str = "minecraft:block_transformer";
/// `minecraft:damage_type`。
pub const DAMAGE_TYPE: &str = "minecraft:damage_type";
/// `minecraft:decorated_pot_pattern`。
pub const DECORATED_POT_PATTERN: &str = "minecraft:decorated_pot_pattern";
/// `minecraft:dialog`。
pub const DIALOG: &str = "minecraft:dialog";
/// `minecraft:enchantment`。
pub const ENCHANTMENT: &str = "minecraft:enchantment";
/// `minecraft:instrument`。
pub const INSTRUMENT: &str = "minecraft:instrument";
/// `minecraft:jukebox_song`。
pub const JUKEBOX_SONG: &str = "minecraft:jukebox_song";
/// `minecraft:trim_material`。
pub const TRIM_MATERIAL: &str = "minecraft:trim_material";
/// `minecraft:trim_pattern`。
pub const TRIM_PATTERN: &str = "minecraft:trim_pattern";
/// `minecraft:sulfur_cube_archetype`。
pub const SULFUR_CUBE: &str = "minecraft:sulfur_cube_archetype";
/// `minecraft:world_clock`。
pub const WORLD_CLOCK: &str = "minecraft:world_clock";
/// `minecraft:trial_spawner`：试炼刷怪笼配置。只在服务端用，不同步给客户端，所以不在
/// [`KEYED_TABLES`] 里。
///
/// `minecraft:trial_spawner`: trial spawner configs. Server only and never synced, so not in
/// [`KEYED_TABLES`].
pub const TRIAL_SPAWNER: &str = "minecraft:trial_spawner";

/// 一张唱片里服务端用的字段（官方 `JukeboxSong`）。
///
/// The fields of one jukebox song the server uses (official `JukeboxSong`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Song {
    pub length_in_seconds: f32,
    pub comparator_output: i32,
}

/// 一种乐器里服务端用的字段（官方 `Instrument`）。
///
/// The fields of one instrument the server uses (official `Instrument`).
#[derive(Debug, Clone, PartialEq)]
pub struct Instrument {
    pub sound: SoundRef,
    pub use_duration: f32,
    pub range: f32,
    pub durability_damage: i32,
}

/// 官方 `DamageScaling`。
/// Official `DamageScaling`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageScaling {
    Never,
    WhenCausedByLivingNonPlayer,
    Always,
}

/// 官方 `DamageEffects`：玩家受伤时播的声音。
/// Official `DamageEffects`: the sound a hurt player makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageEffects {
    Hurt,
    Thorns,
    Drowning,
    Burning,
    Poking,
    Freezing,
}

impl DamageEffects {
    /// 官方 `DamageEffects.sound()`（26.3 里荆棘也是普通受伤声）。
    /// Official `DamageEffects.sound()` (thorns uses the plain hurt sound in 26.3).
    pub const fn sound(self) -> &'static str {
        match self {
            Self::Hurt | Self::Thorns => "minecraft:entity.player.hurt",
            Self::Drowning => "minecraft:entity.player.hurt_drown",
            Self::Burning => "minecraft:entity.player.hurt_on_fire",
            Self::Poking => "minecraft:entity.player.hurt_sweet_berry_bush",
            Self::Freezing => "minecraft:entity.player.hurt_freeze",
        }
    }
}

/// 官方 `DeathMessageType`。
/// Official `DeathMessageType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathMessage {
    Default,
    FallVariants,
    IntentionalGameDesign,
}

/// 一种伤害类型（官方 `DamageType`）。
/// One damage type (official `DamageType`).
#[derive(Debug, Clone, PartialEq)]
pub struct DamageType {
    pub message_id: String,
    pub scaling: DamageScaling,
    pub exhaustion: f32,
    pub effects: DamageEffects,
    pub death_message: DeathMessage,
}

/// 一张按键表在服务端要的内容，下标同键。
///
/// What the server needs from one keyed table, indexed like the keys.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyedData {
    /// 只要键。
    /// Keys only.
    Keys,
    Songs(Vec<Song>),
    Instruments(Vec<Instrument>),
    DamageTypes(Vec<DamageType>),
    /// 试炼刷怪笼配置的 JSON 原文（已按官方 `DIRECT_CODEC` 校验）。
    /// The JSON text of trial spawner configs (checked with the official `DIRECT_CODEC`).
    TrialSpawners(Vec<String>),
    /// 只在启动时校验的平坦生成器展示预设，保留按注册顺序排列的完整定义。
    /// Complete flat generator display presets in registry order, validated at startup.
    FlatPresets(Vec<String>),
    /// 按注册顺序匹配的硫磺方块怪原型。 / Sulfur cube archetypes in registry order.
    SulfurCubes(Vec<crate::sulfur::Archetype>),
    /// 方块转换规则。 / Block transformation rules.
    Transformers(Vec<Vec<crate::transformer::Transform>>),
    /// 解析好的附魔表（已按官方 `DIRECT_CODEC` 校验）。
    /// The parsed enchantment table (checked with the official `DIRECT_CODEC`).
    Enchantments(std::sync::Arc<crate::enchantment::EnchantmentTable>),
}

/// 一张与核心不同的按键表：本世界的键（下标是线上 ID）、核心 ID 到本世界 ID 的映射和内容。
///
/// One keyed table differing from core: this world's keys (indexed by wire id), the map from core
/// ids to this world's ids, and the content.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyedTable {
    pub registry: &'static str,
    pub keys: Vec<String>,
    /// 核心 ID → 本世界 ID；核心条目被过滤器藏掉时是 -1。
    /// Core id → this world's id; -1 when a filter hid the core entry.
    pub from_core: Vec<i32>,
    /// 本世界 ID → 核心 ID；包新加的条目是 -1。
    /// This world's id → core id; -1 for an entry a pack added.
    pub to_core: Vec<i32>,
    pub data: KeyedData,
}

impl KeyedTable {
    /// 用本世界的键建表，核心 ID 的映射按核心键算出来。
    ///
    /// Build a table from this world's keys; the core id map follows from the core keys.
    pub fn new(registry: &'static str, keys: Vec<String>, data: KeyedData) -> Self {
        let from_core = core_keys(registry)
            .iter()
            .map(|core| {
                keys.iter()
                    .position(|key| key == core)
                    .map_or(-1, |id| id as i32)
            })
            .collect();
        let core = core_keys(registry);
        let to_core = keys
            .iter()
            .map(|key| {
                core.iter()
                    .position(|entry| *entry == key)
                    .map_or(-1, |id| id as i32)
            })
            .collect();
        Self {
            registry,
            keys,
            from_core,
            to_core,
            data,
        }
    }
}

/// 进程里有没有过包改了按键表的世界。没有时读者不碰线程局部。
/// Whether any world in the process had packs change a keyed table. Without one readers never touch
/// the thread-local.
static PACK_TABLES: AtomicBool = AtomicBool::new(false);

pub(crate) fn note_pack_tables() {
    PACK_TABLES.store(true, Ordering::Release);
}

/// 进程里有没有过包改了按键表的世界。读者拿它判断没绑定的线程是否可能看漏本世界的表。
/// Whether any world in the process had packs change a keyed table. Readers use it to tell
/// whether an unbound thread may be missing this world's tables.
#[inline]
pub fn pack_tables_seen() -> bool {
    PACK_TABLES.load(Ordering::Acquire)
}

#[inline]
fn world() -> Option<crate::world_data::ActiveRegistries> {
    if PACK_TABLES.load(Ordering::Acquire) {
        crate::world_registries::active()
    } else {
        None
    }
}

/// 核心表的键，下标是核心 ID。
///
/// The core keys, indexed by core id.
pub fn core_keys(registry: &str) -> &'static [&'static str] {
    SYNCED_REGISTRIES
        .iter()
        .find(|table| table.name == registry)
        .map_or(&[], |table| table.entries)
}

/// 当前世界里这个键的 ID。
///
/// The id of this key in the bound world.
pub fn id(registry: &str, key: &str) -> Option<i32> {
    if let Some(world) = world()
        && let Some(table) = world.keyed(registry)
    {
        return table
            .keys
            .iter()
            .position(|entry| entry == key)
            .map(|id| id as i32);
    }
    core_keys(registry)
        .iter()
        .position(|entry| *entry == key)
        .map(|id| id as i32)
}

/// 当前世界里这个 ID 的键。
///
/// The key of this id in the bound world.
pub fn key(registry: &str, id: i32) -> Option<Cow<'static, str>> {
    let index = usize::try_from(id).ok()?;
    if let Some(world) = world()
        && let Some(table) = world.keyed(registry)
    {
        return table.keys.get(index).map(|key| key.clone().into());
    }
    core_keys(registry).get(index).map(|key| (*key).into())
}

/// 当前世界的条目数。
///
/// The number of entries in the bound world.
pub fn count(registry: &str) -> usize {
    if let Some(world) = world()
        && let Some(table) = world.keyed(registry)
    {
        return table.keys.len();
    }
    core_keys(registry).len()
}

/// 把核心 ID（写死在服务端、或者来自默认组件）换成当前世界的 ID；核心条目在本世界被藏掉时
/// 是 `None`。
///
/// Turn a core id (written in the server or taken from a default component) into the bound
/// world's id; `None` when the core entry is hidden in this world.
pub fn from_core(registry: &str, core_id: i32) -> Option<i32> {
    if let Some(world) = world()
        && let Some(table) = world.keyed(registry)
    {
        let index = usize::try_from(core_id).ok()?;
        return table.from_core.get(index).copied().filter(|id| *id >= 0);
    }
    usize::try_from(core_id)
        .is_ok_and(|index| index < core_keys(registry).len())
        .then_some(core_id)
}

/// 把当前世界的 ID 换回核心 ID（写死在服务端的按核心 ID 的表用）；包新加的条目是 `None`。
///
/// Turn a bound world's id back into the core id (for tables in the server keyed by core id);
/// `None` for an entry a pack added.
#[inline]
pub fn to_core(registry: &str, id: i32) -> Option<i32> {
    if let Some(world) = world()
        && let Some(table) = world.keyed(registry)
    {
        let index = usize::try_from(id).ok()?;
        return table.to_core.get(index).copied().filter(|id| *id >= 0);
    }
    usize::try_from(id)
        .is_ok_and(|index| index < core_keys(registry).len())
        .then_some(id)
}

/// 包改过附魔的世界里，用本世界的附魔表读；否则用调用方给的核心表。
///
/// Read with the bound world's enchantment table when its packs changed enchantments, otherwise
/// with the core table the caller passes.
#[inline]
pub fn with_enchantments<R>(
    core: &crate::enchantment::EnchantmentTable,
    read: impl FnOnce(&crate::enchantment::EnchantmentTable) -> R,
) -> R {
    if let Some(world) = world()
        && let Some(table) = world.keyed(ENCHANTMENT)
        && let KeyedData::Enchantments(enchantments) = &table.data
    {
        return read(enchantments);
    }
    read(core)
}

/// 包改过这张表时，当前世界里这个键的 ID（键不在表里是 `Some(None)`）；表沿用核心时是
/// `None`，调用方用自己的核心查法。
///
/// When packs changed this table, the id of this key in the bound world (`Some(None)` for a key
/// not in it); `None` when the table is core and the caller uses its own core lookup.
pub fn world_id(registry: &str, key: &str) -> Option<Option<i32>> {
    let world = world()?;
    let table = world.keyed(registry)?;
    Some(
        table
            .keys
            .iter()
            .position(|entry| entry == key)
            .map(|id| id as i32),
    )
}

/// 包改过伤害类型表时，读当前世界里这种伤害类型的定义；表沿用核心或者没有这个键时是 `None`，
/// 调用方用写死的核心定义。
///
/// When packs changed the damage type table, read this damage type's definition in the bound
/// world; `None` when the table is core or lacks the key, and the caller uses the core definition
/// written in code.
pub fn with_damage_type<R>(key: &str, read: impl FnOnce(&DamageType) -> R) -> Option<R> {
    let world = world()?;
    let table = world.keyed(DAMAGE_TYPE)?;
    let KeyedData::DamageTypes(types) = &table.data else {
        return None;
    };
    let index = table.keys.iter().position(|entry| entry == key)?;
    types.get(index).map(read)
}

/// 按当前世界编号借用伤害定义。 / Borrow a damage definition by world id.
pub fn with_damage_type_id<R>(id: i32, read: impl FnOnce(&DamageType) -> R) -> Option<R> {
    let world = world()?;
    let table = world.keyed(DAMAGE_TYPE)?;
    let KeyedData::DamageTypes(types) = &table.data else {
        return None;
    };
    types.get(id as usize).map(read)
}

/// 当前世界里一份试炼刷怪笼配置的 JSON 原文（官方 `TrialSpawnerConfig.CODEC` 按键解析注册表
/// 引用）；本世界没有这个键时是 `None`。
///
/// The JSON text of one trial spawner config in the bound world (official
/// `TrialSpawnerConfig.CODEC` resolves registry references by key); `None` when this world lacks
/// the key.
pub fn trial_spawner(key: &str) -> Option<Cow<'static, str>> {
    if let Some(world) = world()
        && let Some(table) = world.keyed(TRIAL_SPAWNER)
    {
        let KeyedData::TrialSpawners(texts) = &table.data else {
            return None;
        };
        let index = table.keys.iter().position(|entry| entry == key)?;
        return texts.get(index).map(|text| Cow::Owned(text.clone()));
    }
    let (namespace, path) = key.split_once(':')?;
    let file = format!("{namespace}/trial_spawner/{path}.json");
    crate::world_registries::CORE_FILES
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, text)| Cow::Borrowed(*text))
}

/// 当前世界里这张表是否和核心不同。
///
/// Whether this table differs from core in the bound world.
pub fn changed(registry: &str) -> bool {
    world().is_some_and(|world| world.keyed(registry).is_some())
}

/// 当前世界里一张唱片。
///
/// One jukebox song in the bound world.
pub fn song(id: i32) -> Option<Song> {
    let index = usize::try_from(id).ok()?;
    if let Some(world) = world()
        && let Some(table) = world.keyed(JUKEBOX_SONG)
    {
        return match &table.data {
            KeyedData::Songs(songs) => songs.get(index).copied(),
            _ => None,
        };
    }
    crate::jukebox_songs::get(id).map(|song| Song {
        length_in_seconds: song.length_in_seconds,
        comparator_output: song.comparator_output,
    })
}

/// 当前世界里一种乐器。
///
/// One instrument in the bound world.
pub fn instrument(id: i32) -> Option<Instrument> {
    let index = usize::try_from(id).ok()?;
    if let Some(world) = world()
        && let Some(table) = world.keyed(INSTRUMENT)
    {
        return match &table.data {
            KeyedData::Instruments(instruments) => instruments.get(index).cloned(),
            _ => None,
        };
    }
    let def = crate::instruments::get(id)?;
    Some(Instrument {
        sound: SoundRef::Registered(crate::SOUND_EVENTS.get(usize::from(def.sound))?.name),
        use_duration: def.use_duration,
        range: def.range,
        durability_damage: def.durability_damage,
    })
}

/// 包改了转换表时，在当前世界的 ID 空间查规则。
/// Look up a transformer by world id when packs changed the table.
pub fn with_transformer<R>(
    id: i32,
    read: impl FnOnce(&[crate::transformer::Transform]) -> R,
) -> Option<R> {
    let world = world()?;
    let KeyedData::Transformers(entries) = &world.keyed(BLOCK_TRANSFORMER)?.data else {
        return None;
    };
    Some(read(entries.get(usize::try_from(id).ok()?)?))
}

/// 包改了原型表时读整张表。 / Read the entire archetype table when packs changed it.
pub fn with_sulfur_cubes<R>(read: impl FnOnce(&[crate::sulfur::Archetype]) -> R) -> Option<R> {
    let world = world()?;
    let KeyedData::SulfurCubes(entries) = &world.keyed(SULFUR_CUBE)?.data else {
        return None;
    };
    Some(read(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_tables_map_core_ids_to_themselves() {
        for registry in KEYED_TABLES {
            let keys = core_keys(registry);
            assert!(!keys.is_empty(), "{registry}");
            assert_eq!(count(registry), keys.len());
            for (core, key) in keys.iter().enumerate() {
                assert_eq!(id(registry, key), Some(core as i32));
                assert_eq!(from_core(registry, core as i32), Some(core as i32));
            }
            assert_eq!(from_core(registry, keys.len() as i32), None);
            assert_eq!(from_core(registry, -1), None);
        }
        assert_eq!(song(0).map(|song| song.comparator_output), Some(11));
        let ponder = id(INSTRUMENT, "minecraft:ponder_goat_horn").unwrap();
        assert_eq!(
            instrument(ponder).map(|instrument| instrument.sound),
            Some(SoundRef::Registered("minecraft:item.goat_horn.sound.0"))
        );
    }

    #[test]
    fn a_table_maps_core_ids_through_its_keys() {
        let mut keys: Vec<String> = core_keys(DIALOG)
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        keys.insert(0, "probe:aaa".to_owned());
        keys.remove(2);
        let table = KeyedTable::new(DIALOG, keys, KeyedData::Keys);
        assert_eq!(table.from_core, [1, -1, 2]);
    }
}
