//! 动物花色和叫声变种的启动表（`cat_variant`、`wolf_sound_variant` 等十二张同步表）。
//!
//! 花色表带生成条件（官方 `SpawnPrioritySelectors`），叫声表带一组音效。核心定义照 26.3
//! 数据包手写在这里，`mc-bamboo-game` 的单元测试把它们和导出的核心 JSON 逐条比对；包改了
//! 这些表的世界由加载器交来自己的一份（[`crate::world_registries::WorldRegistries`]）。
//! 读者按当前线程绑定的世界取表：核心世界直接读这里的静态表。
//!
//! Startup tables of the animal coat and sound variants (twelve synced registries such as
//! `cat_variant` and `wolf_sound_variant`). Coat tables carry spawn conditions (official
//! `SpawnPrioritySelectors`), sound tables a set of sound events. The core definitions are
//! written out here after the 26.3 data pack and checked entry by entry against the exported core
//! JSON by a unit test in `mc-bamboo-game`; a world whose packs change these tables gets its own
//! copy from the loader. Readers take the table of the world bound to the current thread, and a
//! core world reads the statics here.

use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

/// 进程里有没有过包改了变种表的世界。没有时读者直接用核心表，不碰线程局部。
/// Whether the process has ever had a world whose packs changed a variant table. Without one
/// readers use the core tables directly and never touch the thread-local.
static PACK_TABLES: AtomicBool = AtomicBool::new(false);

/// 记下进程里出现了包改过的变种表（[`crate::world_registries::WorldRegistries::new`] 调）。
/// Note that a variant table changed by packs exists in the process (called by
/// [`crate::world_registries::WorldRegistries::new`]).
pub(crate) fn note_pack_tables() {
    PACK_TABLES.store(true, Ordering::Release);
}

/// 当前世界的启动表；没有包改过变种表时不读线程局部，直接是 `None`。
/// The bound world's startup tables; `None` without a thread-local read while no pack changed a
/// variant table.
#[inline]
fn world() -> Option<crate::world_data::ActiveRegistries> {
    if PACK_TABLES.load(Ordering::Acquire) {
        crate::world_registries::active()
    } else {
        None
    }
}

/// 一组注册表条目（官方 `HolderSet`）：`#标签` 或一串键。
/// A set of registry entries (official `HolderSet`): a `#tag` or a list of keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolderSet {
    /// 标签名（不带 `#`），按当前世界的标签求值。
    /// A tag name without `#`, evaluated against the bound world's tags.
    Tag(String),
    /// 直接列出的键。
    /// Keys listed directly.
    Direct(Vec<String>),
}

impl HolderSet {
    /// 某个注册表里 ID 为 `id`、键为 `key` 的条目在不在这组里。
    /// Whether the entry with id `id` and key `key` of `registry` is in this set.
    pub fn contains(&self, registry: &str, id: i32, key: &str) -> bool {
        match self {
            Self::Tag(tag) => crate::active_tags().in_tag(registry, tag, id),
            Self::Direct(keys) => keys.iter().any(|candidate| candidate == key),
        }
    }
}

/// 官方 `MinMaxBounds.Doubles`：两端都可缺。
/// Official `MinMaxBounds.Doubles`: either end may be absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Bounds {
    /// 官方 `MinMaxBounds.Doubles.matches`。
    /// Official `MinMaxBounds.Doubles.matches`.
    pub fn matches(self, value: f64) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }
}

/// 官方 `SpawnCondition` 的三种实现。
/// The three implementations of official `SpawnCondition`.
#[derive(Debug, Clone, PartialEq)]
pub enum SpawnCondition {
    /// `minecraft:structure`：所在位置有这些结构的结构件。
    /// `minecraft:structure`: the position is inside a piece of one of these structures.
    Structure(HolderSet),
    /// `minecraft:moon_brightness`：当前月相的亮度落在范围里。
    /// `minecraft:moon_brightness`: the brightness of the current moon phase is in range.
    MoonBrightness(Bounds),
    /// `minecraft:biome`：所在群系在这组里。
    /// `minecraft:biome`: the biome at the position is in this set.
    Biome(HolderSet),
}

/// 官方 `PriorityProvider.Selector`：可选的条件和优先级。
/// Official `PriorityProvider.Selector`: an optional condition and a priority.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    pub condition: Option<SpawnCondition>,
    pub priority: i32,
}

/// 生成时求条件要用的世界状态（官方 `SpawnContext`）。
/// The world state the conditions read while spawning (official `SpawnContext`).
pub trait SpawnContext {
    /// 所在位置的群系 ID。
    /// The biome id at the position.
    fn biome(&self) -> i32;
    /// 当前月相的亮度（`DimensionType.MOON_BRIGHTNESS_PER_PHASE`）。
    /// The brightness of the current moon phase (`DimensionType.MOON_BRIGHTNESS_PER_PHASE`).
    fn moon_brightness(&self) -> f32;
    /// 所在位置是否在这组结构之一的结构件里（`StructureManager.getStructureWithPieceAt`）。
    /// Whether the position is inside a piece of one of these structures
    /// (`StructureManager.getStructureWithPieceAt`).
    fn structure_piece_at(&self, structures: &HolderSet) -> bool;
}

const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";

/// 对当前世界的结构标签逐个测试，找到匹配项就停止。
/// Test members of this world's structure tag until one matches.
pub fn any_structure_in_tag(name: &str, hit: &mut dyn FnMut(&str) -> bool) -> bool {
    if let Some(tags) = &crate::active_tags().structures {
        return tags
            .get(name)
            .is_some_and(|keys| keys.iter().any(|key| hit(key)));
    }
    fn tag(name: &str, depth: u8, hit: &mut dyn FnMut(&str) -> bool) -> bool {
        // 静态表里的嵌套很浅；深度上限只防环。
        // Nesting in the static table is shallow; the depth limit only guards against cycles.
        if depth > 8 {
            return false;
        }
        let Some((_, members)) = crate::structure_map_tags::STRUCTURE_TAGS
            .iter()
            .find(|(candidate, _)| *candidate == name)
        else {
            return false;
        };
        members.iter().any(|member| match member.strip_prefix('#') {
            Some(inner) => tag(inner, depth + 1, hit),
            None => hit(member),
        })
    }
    tag(name, 0, hit)
}

/// 按本世界的绑定匹配结构集合，不分配。
/// Check a structure set using this world's bindings without allocating.
pub fn any_structure(set: &HolderSet, hit: &mut dyn FnMut(&str) -> bool) -> bool {
    match set {
        HolderSet::Tag(name) => any_structure_in_tag(name, hit),
        HolderSet::Direct(keys) => keys.iter().any(|key| hit(key)),
    }
}

impl SpawnCondition {
    /// 官方各条件的 `test`。
    /// Official `test` of each condition.
    pub fn test(&self, context: &dyn SpawnContext) -> bool {
        match self {
            Self::Structure(structures) => context.structure_piece_at(structures),
            Self::MoonBrightness(range) => range.matches(f64::from(context.moon_brightness())),
            Self::Biome(biomes) => {
                let biome = context.biome();
                crate::keyed::with_biome_key(biome, |key| {
                    biomes.contains(BIOME_REGISTRY, biome, key.unwrap_or(""))
                })
            }
        }
    }
}

/// 官方 `VariantUtils.selectVariantToSpawn` → `PriorityProvider.pick`：按注册顺序展开每个条目
/// 的每个选择器，按优先级从高到低稳定排序，留下条件成立的最高优先级的那些（同一条目可以
/// 出现多次），再 `Util.getRandomSafe` 抽一个。没有候选时不取随机数，返回 `None`。
///
/// 不分配：先求最高优先级和候选数，再按同样的顺序数到抽中的那一个。
///
/// Official `VariantUtils.selectVariantToSpawn` → `PriorityProvider.pick`: unpack every selector
/// of every entry in registration order, stable-sort by priority from high to low, keep the
/// passing ones of the highest passing priority (an entry may appear more than once), then
/// `Util.getRandomSafe` one of them. Without candidates nothing is drawn and the result is `None`.
///
/// No allocation: first the best priority and the candidate count, then a second walk in the same
/// order to the drawn candidate.
pub fn select<'a>(
    entries: impl Iterator<Item = &'a [Selector]> + Clone,
    context: &dyn SpawnContext,
    next_int: impl FnOnce(i32) -> i32,
) -> Option<i32> {
    let mut best = i32::MIN;
    let mut count = 0i32;
    for selectors in entries.clone() {
        for selector in selectors {
            if selector.priority < best {
                continue;
            }
            if !selector
                .condition
                .as_ref()
                .is_none_or(|condition| condition.test(context))
            {
                continue;
            }
            if selector.priority > best {
                best = selector.priority;
                count = 0;
            }
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let mut pick = next_int(count);
    for (id, selectors) in entries.enumerate() {
        for selector in selectors {
            if selector.priority != best
                || !selector
                    .condition
                    .as_ref()
                    .is_none_or(|condition| condition.test(context))
            {
                continue;
            }
            if pick == 0 {
                return i32::try_from(id).ok();
            }
            pick -= 1;
        }
    }
    None
}

/// 一种变种的一个音效：注册表里的音效事件，或者内联定义（官方 `SoundEvent.DIRECT_CODEC`）。
/// One sound of a variant: a sound event of the registry, or an inline definition (official
/// `SoundEvent.DIRECT_CODEC`).
#[derive(Debug, Clone, PartialEq)]
pub enum SoundRef {
    /// 注册表里的音效事件名。
    /// The name of a registered sound event.
    Registered(&'static str),
    /// 内联音效：标识符和可选的固定听距。
    /// An inline sound: its identifier and optional fixed range.
    Inline { id: String, range: Option<f32> },
}

impl SoundRef {
    /// 注册表里的音效事件名；内联音效没有。
    /// The registered sound event name; inline sounds have none.
    pub fn registered(&self) -> Option<&'static str> {
        match self {
            Self::Registered(name) => Some(name),
            Self::Inline { .. } => None,
        }
    }
}

/// 一张变种表的服务端定义，下标是本世界的数字 ID。
/// The server-side definitions of one variant table, indexed by this world's numeric id.
#[derive(Debug, Clone, PartialEq)]
pub enum VariantDefs {
    /// 花色表：每条的生成选择器。
    /// A coat table: the spawn selectors of each entry.
    Spawn(Vec<Vec<Selector>>),
    /// 叫声表：每条按 [`sound_slots`] 的顺序排的音效（先成年后幼年）。
    /// A sound table: the sounds of each entry in [`sound_slots`] order (adult, then baby).
    Sounds(Vec<Vec<SoundRef>>),
}

/// 一个世界里的一张变种表。
/// One variant table of a world.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantTable {
    pub registry: &'static str,
    pub keys: Vec<String>,
    pub defs: VariantDefs,
}

impl VariantTable {
    /// 按键找本世界的数字 ID。
    /// This world's numeric id of a key.
    pub fn id_of(&self, key: &str) -> Option<i32> {
        self.keys
            .iter()
            .position(|candidate| candidate == key)
            .and_then(|id| i32::try_from(id).ok())
    }

    /// 数字 ID 对应的键。
    /// The key of a numeric id.
    pub fn key(&self, id: i32) -> Option<&str> {
        usize::try_from(id)
            .ok()
            .and_then(|id| self.keys.get(id))
            .map(String::as_str)
    }

    /// 官方 `VariantUtils.getDefaultOrAny`：缺省键在就用它，否则第一条。表空时是 0。
    /// Official `VariantUtils.getDefaultOrAny`: the default key when present, else the first entry.
    /// 0 for an empty table.
    pub fn default_or_any(&self, key: &str) -> i32 {
        self.id_of(key).unwrap_or(0)
    }

    /// 按生成条件选一个；见 [`select`]。
    /// Select one by the spawn conditions; see [`select`].
    pub fn select(
        &self,
        context: &dyn SpawnContext,
        next_int: impl FnOnce(i32) -> i32,
    ) -> Option<i32> {
        match &self.defs {
            VariantDefs::Spawn(entries) => {
                select(entries.iter().map(Vec::as_slice), context, next_int)
            }
            VariantDefs::Sounds(_) => None,
        }
    }

    /// 某条的第 `slot` 个音效（[`sound_slots`] 的顺序，幼年再加成年槽数）。
    /// The `slot`-th sound of an entry ([`sound_slots`] order; baby slots follow the adult ones).
    pub fn sound(&self, id: i32, slot: usize) -> Option<&SoundRef> {
        match &self.defs {
            VariantDefs::Sounds(entries) => usize::try_from(id)
                .ok()
                .and_then(|id| entries.get(id))
                .and_then(|sounds| sounds.get(slot)),
            VariantDefs::Spawn(_) => None,
        }
    }
}

/// 花色表（带生成条件）。
/// Coat tables, which carry spawn conditions.
pub const SPAWN_TABLES: &[&str] = &[
    "minecraft:cat_variant",
    "minecraft:chicken_variant",
    "minecraft:cow_variant",
    "minecraft:frog_variant",
    "minecraft:pig_variant",
    "minecraft:wolf_variant",
    "minecraft:zombie_nautilus_variant",
];

/// 叫声表。
/// Sound tables.
pub const SOUND_TABLES: &[&str] = &[
    "minecraft:cat_sound_variant",
    "minecraft:chicken_sound_variant",
    "minecraft:cow_sound_variant",
    "minecraft:pig_sound_variant",
    "minecraft:wolf_sound_variant",
];

/// 叫声表一组音效的字段名，官方各 `SoundSet` 记录编解码器的字段顺序；第二项是有没有
/// `adult_sounds` / `baby_sounds` 两组（牛只有一组，字段直接在顶层）。
///
/// The field names of one sound set of a sound table, in the field order of each official
/// `SoundSet` record codec; the second item tells whether there are `adult_sounds` and
/// `baby_sounds` sets (cows have one set with the fields at the top level).
pub fn sound_slots(registry: &str) -> Option<(&'static [&'static str], bool)> {
    Some(match registry {
        "minecraft:cat_sound_variant" => (
            &[
                "ambient_sound",
                "stray_ambient_sound",
                "hiss_sound",
                "hurt_sound",
                "death_sound",
                "eat_sound",
                "beg_for_food_sound",
                "purr_sound",
                "purreow_sound",
            ],
            true,
        ),
        "minecraft:wolf_sound_variant" => (
            &[
                "ambient_sound",
                "death_sound",
                "growl_sound",
                "hurt_sound",
                "pant_sound",
                "whine_sound",
                "step_sound",
            ],
            true,
        ),
        "minecraft:pig_sound_variant" => (
            &[
                "ambient_sound",
                "hurt_sound",
                "death_sound",
                "step_sound",
                "eat_sound",
            ],
            true,
        ),
        "minecraft:chicken_sound_variant" => (
            &["ambient_sound", "hurt_sound", "death_sound", "step_sound"],
            true,
        ),
        "minecraft:cow_sound_variant" => (
            &["ambient_sound", "hurt_sound", "death_sound", "step_sound"],
            false,
        ),
        _ => return None,
    })
}

fn always(priority: i32) -> Selector {
    Selector {
        condition: None,
        priority,
    }
}

fn biome(set: HolderSet) -> Vec<Selector> {
    vec![Selector {
        condition: Some(SpawnCondition::Biome(set)),
        priority: 1,
    }]
}

fn tag(name: &str) -> HolderSet {
    HolderSet::Tag(name.to_owned())
}

fn named(name: &str) -> HolderSet {
    HolderSet::Direct(vec![name.to_owned()])
}

/// 温度三分的花色表（鸡、牛、蛙、猪）：冷、温带、暖，冷暖各认一个群系标签。
/// A three-climate coat table (chicken, cow, frog, pig): cold, temperate and warm, the cold and
/// warm ones each going by a biome tag.
fn climate(cold: &str, warm: &str) -> (Vec<String>, Vec<Vec<Selector>>) {
    (
        ["minecraft:cold", "minecraft:temperate", "minecraft:warm"]
            .map(str::to_owned)
            .to_vec(),
        vec![biome(tag(cold)), vec![always(0)], biome(tag(warm))],
    )
}

fn sounds(prefixes: &[(&str, &[&str])]) -> Vec<SoundRef> {
    prefixes
        .iter()
        .flat_map(|(prefix, names)| {
            names.iter().map(move |name| {
                SoundRef::Registered(static_sound(&format!("minecraft:{prefix}.{name}")))
            })
        })
        .collect()
}

/// 注册表里的音效事件名（静态字符串）；不在注册表里时是 `None`。
/// The static name of a registered sound event, or `None` when it is not registered.
pub fn registered_sound(name: &str) -> Option<&'static str> {
    crate::SOUND_EVENTS
        .iter()
        .find(|sound| sound.name == name)
        .map(|sound| sound.name)
}

fn static_sound(name: &str) -> &'static str {
    registered_sound(name).unwrap_or("minecraft:intentionally_empty")
}

fn build_core() -> Vec<VariantTable> {
    let mut tables = Vec::new();
    let spawn = |registry: &'static str, (keys, selectors): (Vec<String>, Vec<Vec<Selector>>)| {
        VariantTable {
            registry,
            keys,
            defs: VariantDefs::Spawn(selectors),
        }
    };
    let names = |list: &[&str]| -> Vec<String> {
        list.iter()
            .map(|name| format!("minecraft:{name}"))
            .collect()
    };
    let cats = names(&[
        "all_black",
        "black",
        "british_shorthair",
        "calico",
        "jellie",
        "persian",
        "ragdoll",
        "red",
        "siamese",
        "tabby",
        "white",
    ]);
    let mut cat_selectors = vec![vec![
        Selector {
            condition: Some(SpawnCondition::Structure(tag(
                "minecraft:cats_spawn_as_black",
            ))),
            priority: 1,
        },
        Selector {
            condition: Some(SpawnCondition::MoonBrightness(Bounds {
                min: Some(0.9),
                max: None,
            })),
            priority: 0,
        },
    ]];
    cat_selectors.extend((1..cats.len()).map(|_| vec![always(0)]));
    tables.push(spawn("minecraft:cat_variant", (cats, cat_selectors)));
    tables.push(spawn(
        "minecraft:chicken_variant",
        climate(
            "minecraft:spawns_cold_variant_farm_animals",
            "minecraft:spawns_warm_variant_farm_animals",
        ),
    ));
    tables.push(spawn(
        "minecraft:cow_variant",
        climate(
            "minecraft:spawns_cold_variant_farm_animals",
            "minecraft:spawns_warm_variant_farm_animals",
        ),
    ));
    tables.push(spawn(
        "minecraft:frog_variant",
        climate(
            "minecraft:spawns_cold_variant_frogs",
            "minecraft:spawns_warm_variant_frogs",
        ),
    ));
    tables.push(spawn(
        "minecraft:pig_variant",
        climate(
            "minecraft:spawns_cold_variant_farm_animals",
            "minecraft:spawns_warm_variant_farm_animals",
        ),
    ));
    let wolves = names(&[
        "ashen", "black", "chestnut", "pale", "rusty", "snowy", "spotted", "striped", "woods",
    ]);
    let wolf_selectors = vec![
        biome(named("minecraft:snowy_taiga")),
        biome(named("minecraft:old_growth_pine_taiga")),
        biome(named("minecraft:old_growth_spruce_taiga")),
        vec![always(0)],
        biome(tag("minecraft:is_jungle")),
        biome(named("minecraft:grove")),
        biome(tag("minecraft:is_savanna")),
        biome(tag("minecraft:is_badlands")),
        biome(named("minecraft:forest")),
    ];
    tables.push(spawn("minecraft:wolf_variant", (wolves, wolf_selectors)));
    tables.push(spawn(
        "minecraft:zombie_nautilus_variant",
        (
            names(&["temperate", "warm"]),
            vec![
                vec![always(0)],
                biome(tag("minecraft:spawns_coral_variant_zombie_nautilus")),
            ],
        ),
    ));

    let sound = |registry: &'static str, entries: Vec<(&str, Vec<SoundRef>)>| VariantTable {
        registry,
        keys: entries
            .iter()
            .map(|(name, _)| format!("minecraft:{name}"))
            .collect(),
        defs: VariantDefs::Sounds(entries.into_iter().map(|(_, sounds)| sounds).collect()),
    };
    const CAT: &[&str] = &[
        "ambient",
        "stray_ambient",
        "hiss",
        "hurt",
        "death",
        "eat",
        "beg_for_food",
        "purr",
        "purreow",
    ];
    let cat = "minecraft:cat_sound_variant";
    tables.push(sound(
        cat,
        vec![
            (
                "classic",
                sounds(&[("entity.cat", CAT), ("entity.baby_cat", CAT)]),
            ),
            (
                "royal",
                sounds(&[("entity.cat_royal", CAT), ("entity.baby_cat", CAT)]),
            ),
        ],
    ));
    let chicken = "minecraft:chicken_sound_variant";
    const CHICKEN: &[&str] = &["ambient", "hurt", "death", "step"];
    let chicken_set = |adult: &str| -> Vec<SoundRef> {
        let mut out = sounds(&[(adult, &CHICKEN[..3])]);
        out.push(SoundRef::Registered(static_sound(
            "minecraft:entity.chicken.step",
        )));
        out.extend(sounds(&[("entity.baby_chicken", CHICKEN)]));
        out
    };
    tables.push(sound(
        chicken,
        vec![
            ("classic", chicken_set("entity.chicken")),
            ("picky", chicken_set("entity.chicken_picky")),
        ],
    ));
    let cow = "minecraft:cow_sound_variant";
    const COW: &[&str] = &["ambient", "hurt", "death", "step"];
    tables.push(sound(
        cow,
        vec![
            ("classic", sounds(&[("entity.cow", COW)])),
            ("moody", sounds(&[("entity.cow_moody", COW)])),
        ],
    ));
    let pig = "minecraft:pig_sound_variant";
    const PIG: &[&str] = &["ambient", "hurt", "death", "step", "eat"];
    let pig_set = |adult: &str| -> Vec<SoundRef> {
        let mut out = sounds(&[(adult, &PIG[..3])]);
        out.push(SoundRef::Registered(static_sound(
            "minecraft:entity.pig.step",
        )));
        out.extend(sounds(&[(adult, &PIG[4..])]));
        out.extend(sounds(&[("entity.baby_pig", PIG)]));
        out
    };
    tables.push(sound(
        pig,
        vec![
            ("big", pig_set("entity.pig_big")),
            ("classic", pig_set("entity.pig")),
            ("mini", pig_set("entity.pig_mini")),
        ],
    ));
    let wolf = "minecraft:wolf_sound_variant";
    const WOLF: &[&str] = &["ambient", "death", "growl", "hurt", "pant", "whine", "step"];
    let wolf_set = |adult: &str| -> Vec<SoundRef> {
        let mut out = sounds(&[(adult, &WOLF[..6])]);
        out.push(SoundRef::Registered(static_sound(
            "minecraft:entity.wolf.step",
        )));
        out.extend(sounds(&[("entity.baby_wolf", WOLF)]));
        out
    };
    tables.push(sound(
        wolf,
        vec![
            ("angry", wolf_set("entity.wolf_angry")),
            ("big", wolf_set("entity.wolf_big")),
            ("classic", wolf_set("entity.wolf")),
            ("cute", wolf_set("entity.wolf_cute")),
            ("grumpy", wolf_set("entity.wolf_grumpy")),
            ("puglin", wolf_set("entity.wolf_puglin")),
            ("sad", wolf_set("entity.wolf_sad")),
        ],
    ));
    tables
}

static CORE: LazyLock<Vec<VariantTable>> = LazyLock::new(build_core);

/// 核心定义的一张变种表。
/// One variant table of the core definitions.
pub fn core_table(registry: &str) -> Option<&'static VariantTable> {
    CORE.iter().find(|table| table.registry == registry)
}

/// 当前线程绑定的世界的一张变种表，交给 `read`。没有这张表时 `read` 拿到空表。
/// Hand one variant table of the world bound to the current thread to `read`. An unknown table
/// gives `read` an empty one.
pub fn with_table<R>(registry: &str, read: impl FnOnce(&VariantTable) -> R) -> R {
    if let Some(world) = world()
        && let Some(table) = world.variant(registry)
    {
        return read(table);
    }
    match core_table(registry) {
        Some(table) => read(table),
        None => read(&VariantTable {
            registry: "",
            keys: Vec::new(),
            defs: VariantDefs::Spawn(Vec::new()),
        }),
    }
}

/// 当前世界里一张变种表的键对应的数字 ID。
/// The numeric id of a key in a variant table of the bound world.
pub fn id_of(registry: &str, key: &str) -> Option<i32> {
    with_table(registry, |table| table.id_of(key))
}

/// 当前世界里一张变种表的数字 ID 对应的键。
/// The key of a numeric id in a variant table of the bound world.
pub fn key(registry: &str, id: i32) -> Option<std::borrow::Cow<'static, str>> {
    if let Some(world) = world()
        && let Some(table) = world.variant(registry)
    {
        return table.key(id).map(|key| key.to_owned().into());
    }
    let table = core_table(registry)?;
    let index = usize::try_from(id).ok()?;
    crate::registries::SYNCED_REGISTRIES
        .iter()
        .find(|synced| synced.name == table.registry)
        .and_then(|synced| synced.entries.get(index))
        .map(|&key| key.into())
}

/// 当前世界里一张变种表的条目数。
/// The number of entries of a variant table in the bound world.
pub fn count(registry: &str) -> usize {
    with_table(registry, |table| table.keys.len())
}

/// 官方 `VariantUtils.getDefaultOrAny`。
/// Official `VariantUtils.getDefaultOrAny`.
pub fn default_or_any(registry: &str, key: &str) -> i32 {
    with_table(registry, |table| table.default_or_any(key))
}

/// 官方 `VariantUtils.selectVariantToSpawn`；没有候选时不取随机数，返回 `None`。
/// Official `VariantUtils.selectVariantToSpawn`; without candidates nothing is drawn and the
/// result is `None`.
pub fn select_to_spawn(
    registry: &str,
    context: &dyn SpawnContext,
    next_int: impl FnOnce(i32) -> i32,
) -> Option<i32> {
    with_table(registry, |table| table.select(context, next_int))
}

/// 一种叫声变种的一个音效：成年取 `slot`，幼年取成年槽数之后的同名槽。没有这条或者是
/// 内联音效时返回 `None`。
///
/// One sound of a sound variant: `slot` for adults, the same slot after the adult ones for babies.
/// `None` for an unknown entry or an inline sound.
pub fn sound(registry: &str, id: i32, slot: usize, baby: bool) -> Option<&'static str> {
    let (slots, split) = sound_slots(registry)?;
    let index = if baby && split {
        slots.len() + slot
    } else {
        slot
    };
    with_table(registry, |table| {
        table.sound(id, index).and_then(SoundRef::registered)
    })
}

/// 同 [`sound`]，查不到（内联音效）时退回核心表里缺省叫声 `fallback` 的同一个槽。
///
/// Like [`sound`], falling back to the same slot of the core default sound variant `fallback`
/// when there is none (an inline sound).
pub fn sound_or(registry: &str, id: i32, slot: usize, baby: bool, fallback: &str) -> &'static str {
    sound(registry, id, slot, baby)
        .or_else(|| {
            let (slots, split) = sound_slots(registry)?;
            let table = core_table(registry)?;
            let index = if baby && split {
                slots.len() + slot
            } else {
                slot
            };
            table
                .sound(table.id_of(fallback)?, index)
                .and_then(SoundRef::registered)
        })
        .unwrap_or("minecraft:intentionally_empty")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct At {
        biome: i32,
        moon: f32,
        hut: bool,
    }

    impl SpawnContext for At {
        fn biome(&self) -> i32 {
            self.biome
        }
        fn moon_brightness(&self) -> f32 {
            self.moon
        }
        fn structure_piece_at(&self, _: &HolderSet) -> bool {
            self.hut
        }
    }

    #[test]
    fn biome_keys_follow_the_world_for_variants_and_villagers() {
        use crate::{
            keyed::{KeyedData, KeyedTable},
            villager,
            world_registries::{WorldRegistries, WorldTables},
        };
        let tables = WorldTables {
            keyed: vec![KeyedTable::new(
                BIOME_REGISTRY,
                vec!["probe:aaa".into(), "minecraft:badlands".into()],
                KeyedData::Keys,
            )],
            ..Default::default()
        };
        let world = crate::WorldData {
            registries: WorldRegistries::new(&tables).unwrap().map(Into::into),
            ..Default::default()
        };
        let condition = SpawnCondition::Biome(HolderSet::Direct(vec!["probe:aaa".into()]));
        let at = At {
            biome: 0,
            moon: 0.0,
            hut: false,
        };
        assert!(!condition.test(&at));
        {
            let _bound = world.bind();
            assert!(condition.test(&at));
            assert_eq!(
                villager::type_for_biome(0),
                villager::type_id("minecraft:plains").unwrap()
            );
            assert_eq!(
                villager::type_for_biome(1),
                villager::type_id("minecraft:desert").unwrap()
            );
        }
        assert!(!condition.test(&at));
        assert_eq!(
            villager::type_for_biome(0),
            villager::type_id("minecraft:desert").unwrap()
        );
    }

    #[test]
    fn core_keys_follow_the_synced_order_and_sounds_are_registered() {
        for table in CORE.iter() {
            let synced = crate::registries::SYNCED_REGISTRIES
                .iter()
                .find(|synced| synced.name == table.registry)
                .unwrap();
            assert_eq!(table.keys, synced.entries, "{}", table.registry);
            if let VariantDefs::Sounds(entries) = &table.defs {
                let (slots, split) = sound_slots(table.registry).unwrap();
                for sounds in entries {
                    assert_eq!(sounds.len(), slots.len() * if split { 2 } else { 1 });
                    for sound in sounds {
                        assert_ne!(sound.registered(), Some("minecraft:intentionally_empty"));
                    }
                }
            }
        }
        assert_eq!(CORE.len(), SPAWN_TABLES.len() + SOUND_TABLES.len());
    }

    /// 女巫小屋里只有优先级 1 的全黑猫，照样 `nextInt(1)`；满月时十一种都在候选里，
    /// 别的月相全黑猫不在。
    ///
    /// Inside a swamp hut only the priority-1 all-black cat remains and `nextInt(1)` is still
    /// drawn; at full moon all eleven are candidates, otherwise the all-black one is not.
    #[test]
    fn priorities_pick_from_the_best_passing_selectors() {
        let table = core_table("minecraft:cat_variant").unwrap();
        let mut bound = 0;
        let hut = At {
            biome: 0,
            moon: 0.0,
            hut: true,
        };
        assert_eq!(
            table.select(&hut, |n| {
                bound = n;
                0
            }),
            Some(0)
        );
        assert_eq!(bound, 1);
        let full = At {
            biome: 0,
            moon: 1.0,
            hut: false,
        };
        assert_eq!(
            table.select(&full, |n| {
                bound = n;
                0
            }),
            Some(0)
        );
        assert_eq!(bound, 11);
        let new = At {
            biome: 0,
            moon: 0.0,
            hut: false,
        };
        assert_eq!(
            table.select(&new, |n| {
                bound = n;
                n - 1
            }),
            Some(10)
        );
        assert_eq!(bound, 10);
    }
}
