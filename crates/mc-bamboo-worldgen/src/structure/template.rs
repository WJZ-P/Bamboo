//! 从导出的 gzip NBT 解析 `StructureTemplate`：尺寸、调色板、方块、方块实体和拼图方块。
//!
//! 字段照官方 `StructureTemplate.load` / `JigsawBlockInfo.parse`：`size` 是三个 int 的
//! 列表，`palette`（或 `palettes` 的第一个）是方块状态表，`blocks` 每项含
//! `pos`/`state`/可选 `nbt`，`entities` 每项含 `pos`/`blockPos`/`nbt`。拼图方块是调色板
//! 名为 `minecraft:jigsaw` 的 block，`orientation` 在方块状态属性里，其余字段在 `nbt` 里。
//! 字节来自 `mc-bamboo-data::structures`，只解析、不改字节。
//!
//! Parse `StructureTemplate` from the exported gzip NBT: size, palettes, blocks, block
//! entities and jigsaw blocks. Fields follow vanilla `StructureTemplate.load` /
//! `JigsawBlockInfo.parse`: `size` is a list of three ints, `palette` (or the first of
//! `palettes`) is the block-state table, each `blocks` entry holds `pos`/`state` and
//! optional `nbt`, each `entities` entry holds `pos`/`blockPos`/`nbt`. A jigsaw block is
//! one whose palette name is `minecraft:jigsaw`; `orientation` is a block-state property
//! and the rest live in `nbt`. Bytes come from `mc-bamboo-data::structures` and are
//! parsed, never rewritten.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use mc_bamboo_blocks::LegacyRandom;
use mc_bamboo_data::structures as blob;
use mc_bamboo_nbt::{Accounter, Compression, Tag, read_compressed};

/// 已解析模板的缓存，对应官方 `StructureTemplateManager.getOrCreate` 的
/// `structureRepository`。模板不可变，全进程共用一份：每条计算线程各留一份的话，
/// 核多的机器上光这些重复的模板就有一两百 MB。
///
/// 和官方不同的是这里有上限：只有真正要摆方块的模板才进来，攒到
/// [`CACHE_BLOCK_BUDGET`] 个方块项就整个清空。模板可以随时重新解析，清空不影响结果。
///
/// Cache of parsed templates, the counterpart of vanilla
/// `StructureTemplateManager.getOrCreate`'s `structureRepository`. Templates are
/// immutable, so the process shares one copy: with one cache per compute thread,
/// the duplicates alone took one to two hundred MB on a machine with many cores.
///
/// Unlike vanilla this cache is bounded: only templates whose blocks are
/// actually placed land here, and it is emptied once it holds
/// [`CACHE_BLOCK_BUDGET`] block entries. Templates can be re-parsed at any
/// time, so emptying never changes results.
static CACHE: LazyLock<Mutex<TemplateCache>> = LazyLock::new(Mutex::default);

/// 模板缓存最多留多少个方块项（每项 24 字节，见 [`BlockEntry`]）。
///
/// Block entries the template cache may hold (24 bytes each, see [`BlockEntry`]).
const CACHE_BLOCK_BUDGET: usize = 1_000_000;

/// 全进程共用的模板「外形」：尺寸和拼图方块。拼装阶段只看这些，全部 1500 多个模板的
/// 外形加起来只有几 MB，所以一直留着；整份模板（每格一项）则按需解析。
///
/// Process-wide template shapes: size and jigsaw blocks. Assembly looks at
/// nothing else, and the shapes of all 1500-odd templates take a few MB, so
/// they are kept for good while full templates are parsed on demand.
static SHAPES: LazyLock<Mutex<HashMap<String, Arc<TemplateShape>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct TemplateCache {
    templates: HashMap<String, Arc<StructureTemplate>>,
    blocks: usize,
}

impl TemplateCache {
    fn insert(&mut self, name: &str, template: Arc<StructureTemplate>) {
        // 两条线程可能同时解析了同一个模板，后到的不再计数。
        // Two threads may have parsed the same template; count it once.
        if self.templates.contains_key(name) {
            return;
        }
        if self.blocks + template.blocks.len() > CACHE_BLOCK_BUDGET {
            self.templates.clear();
            self.blocks = 0;
        }
        self.blocks += template.blocks.len();
        self.templates.insert(name.to_owned(), template);
    }
}

type Compound = [(String, Tag)];

/// 官方 `net.minecraft.core.Direction` 的六个值，序号就是 `get3DDataValue()`。
///
/// The six values of vanilla `net.minecraft.core.Direction`, in `get3DDataValue()` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Direction {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "down" => Self::Down,
            "up" => Self::Up,
            "north" => Self::North,
            "south" => Self::South,
            "west" => Self::West,
            "east" => Self::East,
            _ => return None,
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
        }
    }

    /// `Direction.getOpposite()`。
    pub const fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Up => Self::Down,
            Self::North => Self::South,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::East => Self::West,
        }
    }

    /// `Direction.getStepY()`。
    pub const fn step_y(self) -> i32 {
        match self {
            Self::Down => -1,
            Self::Up => 1,
            _ => 0,
        }
    }

    /// `Direction.getAxis().isHorizontal()`。
    pub const fn axis_is_horizontal(self) -> bool {
        matches!(self, Self::North | Self::South | Self::West | Self::East)
    }

    /// `Direction.getClockWise()`（绕 Y 轴）。
    pub const fn clock_wise(self) -> Self {
        match self {
            Self::North => Self::East,
            Self::East => Self::South,
            Self::South => Self::West,
            Self::West => Self::North,
            _ => self,
        }
    }

    /// `Direction.getCounterClockWise()`（绕 Y 轴）。
    pub const fn counter_clock_wise(self) -> Self {
        match self {
            Self::North => Self::West,
            Self::West => Self::South,
            Self::South => Self::East,
            Self::East => Self::North,
            _ => self,
        }
    }

    /// `Direction.getNormal()` 的 X/Y/Z 步长。
    pub const fn step(self) -> (i32, i32, i32) {
        match self {
            Self::Down => (0, -1, 0),
            Self::Up => (0, 1, 0),
            Self::North => (0, 0, -1),
            Self::South => (0, 0, 1),
            Self::West => (-1, 0, 0),
            Self::East => (1, 0, 0),
        }
    }
}

/// `JigsawBlockEntity.JointType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointType {
    Rollable,
    Aligned,
}

/// 调色板的一项：`Name` 和可选的 `Properties`。
///
/// One palette entry: `Name` plus optional `Properties`.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteEntry {
    pub name: String,
    pub properties: Vec<(String, String)>,
}

impl PaletteEntry {
    pub fn property(&self, key: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

/// `blocks` 里的一项。模板动辄几千项，绝大多数没有 nbt，所以把它装箱。
///
/// One entry of `blocks`. A template easily has thousands of them and almost
/// none carries nbt, hence the box.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockEntry {
    pub pos: (i32, i32, i32),
    /// 调色板下标。 / Palette index.
    pub state: u32,
    pub nbt: Option<Box<Tag>>,
}

impl BlockEntry {
    /// 这一格在 `palette` 里的条目。
    ///
    /// This block's entry in `palette`.
    pub fn entry<'a>(&self, palette: &'a [PaletteEntry]) -> Option<&'a PaletteEntry> {
        palette.get(self.state as usize)
    }
}

/// `entities` 里的一项。
///
/// One entry of `entities`.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityEntry {
    pub pos: (f64, f64, f64),
    pub block_pos: (i32, i32, i32),
    pub nbt: Tag,
}

/// 一个拼图方块，照 `JigsawBlockInfo.parse`。
///
/// One jigsaw block, following `JigsawBlockInfo.parse`.
#[derive(Debug, Clone, PartialEq)]
pub struct JigsawEntry {
    pub pos: (i32, i32, i32),
    pub orientation: String,
    pub name: String,
    pub target: String,
    pub pool: String,
    pub final_state: String,
    pub joint: JointType,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

impl JigsawEntry {
    /// `FrontAndTop.front()`：orientation 名字的第一段。
    pub fn front(&self) -> Option<Direction> {
        self.orientation
            .split('_')
            .next()
            .and_then(Direction::from_name)
    }

    /// `FrontAndTop.top()`：orientation 名字的第二段。
    pub fn top(&self) -> Option<Direction> {
        self.orientation
            .split('_')
            .nth(1)
            .and_then(Direction::from_name)
    }

    /// `JointType.getSerializedName()`。
    ///
    /// `JointType.getSerializedName()`.
    pub const fn joint_name(&self) -> &'static str {
        match self.joint {
            JointType::Rollable => "rollable",
            JointType::Aligned => "aligned",
        }
    }
}

/// 模板里拼装阶段（`getSize` / `getBoundingBox` / `getJigsaws`）用得到的部分。
///
/// The part of a template that assembly (`getSize` / `getBoundingBox` /
/// `getJigsaws`) needs.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateShape {
    pub size: (i32, i32, i32),
    pub palette_count: usize,
    /// 同 [`StructureTemplate::palette_jigsaws`]。
    ///
    /// Same as [`StructureTemplate::palette_jigsaws`].
    pub palette_jigsaws: Vec<Vec<JigsawEntry>>,
}

impl TemplateShape {
    /// 按注册名取外形；第一次要解析整份模板，但只留下外形。找不到的模板和官方一样
    /// 当成空模板。
    ///
    /// Shape by id. The first lookup parses the whole template but keeps only
    /// the shape. A missing id is the empty template, as in vanilla.
    pub fn load(name: &str) -> Result<Arc<Self>, String> {
        let mut shapes = SHAPES
            .lock()
            .map_err(|_| "template shape lock is poisoned")?;
        if let Some(shape) = shapes.get(name) {
            return Ok(shape.clone());
        }
        let shape = Arc::new(StructureTemplate::parse_named(name)?.into_shape());
        shapes.insert(name.to_owned(), shape.clone());
        Ok(shape)
    }

    /// 同 [`StructureTemplate::jigsaws_at`]。
    ///
    /// Same as [`StructureTemplate::jigsaws_at`].
    pub fn jigsaws_at(&self, position: (i32, i32, i32)) -> &[JigsawEntry] {
        match pick_palette(self.palette_count, position) {
            Some(index) => self.palette_jigsaws.get(index).map_or(&[], Vec::as_slice),
            None => &[],
        }
    }
}

/// `StructurePlaceSettings.getRandomPalette(palettes, pos)` 选中的 palette 序号。
///
/// 官方 `getRandom(pos)` 是 `RandomSource.create(Mth.getSeed(pos))`，只由位置决定，
/// **不消耗**世界生成随机源。
///
/// Index of the palette `StructurePlaceSettings.getRandomPalette(palettes, pos)`
/// picks. Vanilla `getRandom(pos)` is `RandomSource.create(Mth.getSeed(pos))`: the
/// choice depends only on the position and draws nothing from the worldgen random.
fn pick_palette(palette_count: usize, position: (i32, i32, i32)) -> Option<usize> {
    if palette_count == 0 {
        return None;
    }
    let seed = crate::random::positional_seed(position.0, position.1, position.2);
    let random = crate::random::Random::Legacy(LegacyRandom::new(seed));
    Some(random.next_int(palette_count as i32) as usize)
}

/// 一块结构模板。
///
/// One parsed structure template.
#[derive(Debug, Clone, PartialEq)]
pub struct StructureTemplate {
    pub size: (i32, i32, i32),
    pub palettes: Vec<Vec<PaletteEntry>>,
    pub blocks: Vec<BlockEntry>,
    pub entities: Vec<EntityEntry>,
    /// 每个 palette 各自的拼图方块，顺序照 `Palette.jigsaws()`：`blockEntities` 组按
    /// `(y, x, z)` 稳定排序。
    ///
    /// The jigsaw blocks of each palette, in `Palette.jigsaws()` order: the
    /// `blockEntities` group stably sorted by `(y, x, z)`.
    pub palette_jigsaws: Vec<Vec<JigsawEntry>>,
}

impl StructureTemplate {
    /// 按注册名（`minecraft:...`）取模板，解析过的直接给共享句柄。
    ///
    /// 官方 `StructureTemplateManager.getOrCreate(id)` 对数据包里找不到的模板返回一个
    /// 空 `StructureTemplate`（size 0、无 palette），不是错误；这里照做。
    ///
    /// Look a template up by its id (`minecraft:...`), returning the shared handle
    /// of an already parsed one. Vanilla `getOrCreate(id)` returns an empty
    /// `StructureTemplate` for a missing id instead of an error.
    pub fn load(name: &str) -> Result<Arc<Self>, String> {
        let cache = || CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(template) = cache().templates.get(name) {
            return Ok(Arc::clone(template));
        }
        // 解析在锁外做，别的线程照样能取已经解析好的模板。
        // Parse outside the lock so other threads can still fetch parsed templates.
        let template = Arc::new(Self::parse_named(name)?);
        cache().insert(name, Arc::clone(&template));
        Ok(template)
    }

    /// 不经过任何缓存，解析一份模板。
    ///
    /// Parses one template, bypassing every cache.
    fn parse_named(name: &str) -> Result<Self, String> {
        match blob::get(name) {
            Some(bytes) => Self::parse(bytes),
            // 官方 `getOrCreate` 对缺失的模板返回空模板，不是错误。
            // Vanilla `getOrCreate` returns an empty template for a missing id.
            None => Ok(Self::empty()),
        }
    }

    fn into_shape(self) -> TemplateShape {
        TemplateShape {
            size: self.size,
            palette_count: self.palettes.len(),
            palette_jigsaws: self.palette_jigsaws,
        }
    }

    /// `new StructureTemplate()`：size 0、无 palette、无方块、无实体、无拼图方块。
    ///
    /// `new StructureTemplate()`: size 0, no palettes, blocks, entities or jigsaws.
    pub fn empty() -> Self {
        Self {
            size: (0, 0, 0),
            palettes: Vec::new(),
            blocks: Vec::new(),
            entities: Vec::new(),
            palette_jigsaws: Vec::new(),
        }
    }

    /// `StructurePlaceSettings.getRandomPalette(palettes, pos)` 选中的 palette 序号。
    ///
    /// 官方 `getRandom(pos)` 是 `RandomSource.create(Mth.getSeed(pos))`，只由位置决定，
    /// **不消耗**世界生成随机源。
    ///
    /// Index of the palette `StructurePlaceSettings.getRandomPalette(palettes, pos)`
    /// picks. Vanilla `getRandom(pos)` is `RandomSource.create(Mth.getSeed(pos))`: the
    /// choice depends only on the position and draws nothing from the worldgen random.
    pub fn palette_index(&self, position: (i32, i32, i32)) -> Option<usize> {
        pick_palette(self.palettes.len(), position)
    }

    /// `getJigsaws(position, rotation)` 取到的那个 palette 的拼图方块（未旋转）。
    ///
    /// The jigsaw blocks of the palette `getJigsaws(position, rotation)` would pick,
    /// before rotation.
    pub fn jigsaws_at(&self, position: (i32, i32, i32)) -> &[JigsawEntry] {
        match self.palette_index(position) {
            Some(index) => self.palette_jigsaws.get(index).map_or(&[], Vec::as_slice),
            None => &[],
        }
    }

    /// 从官方 `NbtIo.writeCompressed` 的 gzip 字节解析。
    ///
    /// Parse the gzip bytes produced by vanilla `NbtIo.writeCompressed`.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let (_, root) = read_compressed(bytes, Compression::Gzip, Accounter::unlimited())
            .map_err(|error| format!("cannot read structure template NBT: {error}"))?;
        let root: &Compound = &root;
        let size = int_triple(field(root, "size").ok_or("structure template has no size")?)?;
        Self::from_parts(
            size,
            parse_palettes(root)?,
            parse_blocks(root)?,
            parse_entities(root)?,
        )
    }

    /// 用捕获或解码出的条目建立模板及其拼图索引。
    /// Build a template and its jigsaw index from captured or decoded entries.
    pub fn from_parts(
        size: (i32, i32, i32),
        palettes: Vec<Vec<PaletteEntry>>,
        blocks: Vec<BlockEntry>,
        entities: Vec<EntityEntry>,
    ) -> Result<Self, String> {
        let palette_jigsaws = parse_jigsaws(&palettes, &blocks)?;
        Ok(Self {
            size,
            palettes,
            blocks,
            entities,
            palette_jigsaws,
        })
    }
}

fn parse_palettes(root: &Compound) -> Result<Vec<Vec<PaletteEntry>>, String> {
    if let Some(palettes) = field(root, "palettes") {
        let lists = as_list(palettes).ok_or("palettes is not a list")?;
        lists.iter().map(parse_palette).collect()
    } else {
        let palette = field(root, "palette").ok_or("structure template has no palette")?;
        Ok(vec![parse_palette(palette)?])
    }
}

fn parse_palette(tag: &Tag) -> Result<Vec<PaletteEntry>, String> {
    as_list(tag)
        .ok_or("palette is not a list")?
        .iter()
        .map(|entry| {
            let compound = as_compound(entry).ok_or("palette entry is not a compound")?;
            // 26.3 的 `NbtUtils.writeBlockState` 写 `id` / `properties`；旧版写
            // `Name` / `Properties`，两种都认，导出的数据里都是新格式。
            // 26.3 `NbtUtils.writeBlockState` writes `id` / `properties`; older
            // versions wrote `Name` / `Properties`. Accept both; exports are all new.
            let name = field(compound, "id")
                .and_then(as_string)
                .or_else(|| field(compound, "Name").and_then(as_string))
                .ok_or("palette entry has no id/Name")?;
            let properties = field(compound, "properties")
                .or_else(|| field(compound, "Properties"))
                .map(parse_properties)
                .unwrap_or_default();
            Ok(PaletteEntry {
                name: name.to_owned(),
                properties,
            })
        })
        .collect()
}

fn parse_properties(tag: &Tag) -> Vec<(String, String)> {
    as_compound(tag).map_or_else(Vec::new, |compound| {
        compound
            .iter()
            .filter_map(|(key, value)| as_string(value).map(|text| (key.clone(), text.to_owned())))
            .collect()
    })
}

fn parse_blocks(root: &Compound) -> Result<Vec<BlockEntry>, String> {
    as_list(field(root, "blocks").ok_or("structure template has no blocks")?)
        .ok_or("blocks is not a list")?
        .iter()
        .map(|tag| {
            let compound = as_compound(tag).ok_or("block entry is not a compound")?;
            let pos = int_triple(field(compound, "pos").ok_or("block has no pos")?)?;
            let state = field(compound, "state").and_then(as_int).unwrap_or(0);
            Ok(BlockEntry {
                pos,
                state: u32::try_from(state).unwrap_or(0),
                nbt: field(compound, "nbt").cloned().map(Box::new),
            })
        })
        .collect()
}

fn parse_entities(root: &Compound) -> Result<Vec<EntityEntry>, String> {
    let Some(list) = field(root, "entities").and_then(as_list) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for tag in list {
        let compound = as_compound(tag).ok_or("entity entry is not a compound")?;
        // 官方 `getCompound("nbt").ifPresent(...)`：没有 nbt 的实体直接跳过。
        // Vanilla `getCompound("nbt").ifPresent(...)`: entities without nbt are skipped.
        let Some(nbt) = field(compound, "nbt") else {
            continue;
        };
        let pos = double_triple(field(compound, "pos").ok_or("entity has no pos")?)?;
        let block_pos = int_triple(field(compound, "blockPos").ok_or("entity has no blockPos")?)?;
        out.push(EntityEntry {
            pos,
            block_pos,
            nbt: nbt.clone(),
        });
    }
    Ok(out)
}

fn parse_jigsaws(
    palettes: &[Vec<PaletteEntry>],
    blocks: &[BlockEntry],
) -> Result<Vec<Vec<JigsawEntry>>, String> {
    let mut out = Vec::with_capacity(palettes.len());
    for palette in palettes {
        let mut jigsaws = Vec::new();
        for block in blocks {
            let state = block
                .entry(palette)
                .ok_or("block state index out of palette")?;
            if state.name != "minecraft:jigsaw" {
                continue;
            }
            // `JigsawBlockInfo.parse` 对拼图方块强制要求 nbt。
            // `JigsawBlockInfo.parse` requires the jigsaw block to have nbt.
            let nbt = block
                .nbt
                .as_deref()
                .and_then(as_compound)
                .ok_or("jigsaw block has no nbt")?;
            let orientation = state.property("orientation").unwrap_or("north_up");
            let front = orientation.split('_').next().and_then(Direction::from_name);
            let joint = match field(nbt, "joint").and_then(as_string) {
                Some("aligned") => JointType::Aligned,
                Some("rollable") => JointType::Rollable,
                // `getDefaultJointType`：front 水平是 ALIGNED，否则 ROLLABLE。
                // `getDefaultJointType`: horizontal front is ALIGNED, otherwise ROLLABLE.
                _ if front.is_some_and(Direction::axis_is_horizontal) => JointType::Aligned,
                _ => JointType::Rollable,
            };
            jigsaws.push(JigsawEntry {
                pos: block.pos,
                orientation: orientation.to_owned(),
                name: string_or(nbt, "name", "minecraft:empty"),
                target: string_or(nbt, "target", "minecraft:empty"),
                pool: string_or(nbt, "pool", "minecraft:empty"),
                final_state: string_or(nbt, "final_state", "minecraft:air"),
                joint,
                placement_priority: int_or(nbt, "placement_priority", 0),
                selection_priority: int_or(nbt, "selection_priority", 0),
            });
        }
        // `buildInfoList` 把带 nbt 的方块（拼图方块都在其中）按 (y, x, z) 稳定排序后
        // 放在最后，`Palette.jigsaws()` 直接取这个顺序。
        // `buildInfoList` stably sorts the nbt-carrying blocks (all jigsaws) by (y, x, z)
        // and appends them last; `Palette.jigsaws()` keeps that order.
        jigsaws.sort_by_key(|jigsaw| (jigsaw.pos.1, jigsaw.pos.0, jigsaw.pos.2));
        out.push(jigsaws);
    }
    Ok(out)
}

fn field<'a>(compound: &'a Compound, key: &str) -> Option<&'a Tag> {
    compound
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn as_compound(tag: &Tag) -> Option<&Compound> {
    match tag {
        Tag::Compound(entries) => Some(entries),
        _ => None,
    }
}

fn as_list(tag: &Tag) -> Option<&[Tag]> {
    match tag {
        Tag::List(entries) => Some(entries),
        _ => None,
    }
}

fn as_string(tag: &Tag) -> Option<&str> {
    match tag {
        Tag::String(text) => Some(text),
        _ => None,
    }
}

fn as_int(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Byte(value) => Some(i32::from(*value)),
        Tag::Short(value) => Some(i32::from(*value)),
        Tag::Int(value) => Some(*value),
        _ => None,
    }
}

fn string_or(compound: &Compound, key: &str, default: &str) -> String {
    field(compound, key)
        .and_then(as_string)
        .unwrap_or(default)
        .to_owned()
}

fn int_or(compound: &Compound, key: &str, default: i32) -> i32 {
    field(compound, key).and_then(as_int).unwrap_or(default)
}

fn int_triple(tag: &Tag) -> Result<(i32, i32, i32), String> {
    let values: Vec<i32> = match tag {
        Tag::List(entries) => entries
            .iter()
            .map(as_int)
            .collect::<Option<Vec<_>>>()
            .ok_or("expected a list of three ints")?,
        Tag::IntArray(values) => values.clone(),
        _ => return Err("expected a list of three ints".to_owned()),
    };
    Ok((
        values.first().copied().unwrap_or(0),
        values.get(1).copied().unwrap_or(0),
        values.get(2).copied().unwrap_or(0),
    ))
}

fn double_triple(tag: &Tag) -> Result<(f64, f64, f64), String> {
    fn as_double(value: &Tag) -> Option<f64> {
        match value {
            Tag::Double(v) => Some(*v),
            Tag::Float(v) => Some(f64::from(*v)),
            _ => None,
        }
    }
    let values = as_list(tag).ok_or("expected a list of three doubles")?;
    let parsed: Vec<f64> = values
        .iter()
        .map(as_double)
        .collect::<Option<Vec<_>>>()
        .ok_or("expected a list of three doubles")?;
    Ok((
        parsed.first().copied().unwrap_or(0.0),
        parsed.get(1).copied().unwrap_or(0.0),
        parsed.get(2).copied().unwrap_or(0.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全部导出的模板都要能被 NBT 解析，调色板索引和拼图方块字段都要合法。
    ///
    /// Every exported template must parse, with valid palette indices and jigsaw fields.
    #[test]
    fn every_exported_template_parses() {
        let mut with_jigsaws = 0;
        let mut with_block_entities = 0;
        let mut multi_palette = 0;
        let mut jigsaw_blocks = 0;
        for &(name, _, _) in blob::ENTRIES {
            let template =
                StructureTemplate::load(name).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(!template.palettes.is_empty(), "{name}");
            if template.palettes.len() > 1 {
                multi_palette += 1;
            }
            jigsaw_blocks += template.palette_jigsaws.iter().map(Vec::len).sum::<usize>();
            for block in &template.blocks {
                assert!(
                    block.entry(&template.palettes[0]).is_some(),
                    "{name}: state {} out of palette",
                    block.state
                );
            }
            for jigsaw in template.palette_jigsaws.iter().flatten() {
                assert!(jigsaw.front().is_some(), "{name}: bad jigsaw front");
                assert!(jigsaw.top().is_some(), "{name}: bad jigsaw top");
            }
            if template.palette_jigsaws.iter().any(|list| !list.is_empty()) {
                with_jigsaws += 1;
            }
            if template.blocks.iter().any(|block| block.nbt.is_some()) {
                with_block_entities += 1;
            }
        }
        assert!(
            with_jigsaws > 100,
            "only {with_jigsaws} templates have jigsaw blocks"
        );
        assert!(
            with_block_entities > 10,
            "only {with_block_entities} templates have block entities"
        );
        eprintln!(
            "templates={} with_jigsaws={with_jigsaws} jigsaw_blocks={jigsaw_blocks} \
             with_block_entities={with_block_entities} multi_palette={multi_palette}",
            blob::ENTRIES.len()
        );
    }

    /// `jigsaw jigsaws` 对拍用的四个位置要让**每个**多 palette 模板至少命中一次非 0
    /// palette，否则「按位置选 palette」那条在官方对拍里只是间接推断。
    ///
    /// The four positions used by the `jigsaw jigsaws` oracle must hit a non-zero palette
    /// for **every** multi-palette template; otherwise the position-based palette choice
    /// is only indirectly covered by the vanilla comparison.
    #[test]
    fn oracle_positions_exercise_every_multi_palette_template() {
        const POSITIONS: [(i32, i32, i32); 4] =
            [(0, 0, 0), (1, 2, 3), (-7, 64, 11), (100, -20, -33)];
        let mut multi = 0usize;
        for &(name, _, _) in blob::ENTRIES {
            let template = StructureTemplate::load(name).unwrap();
            if template.palettes.len() <= 1 {
                continue;
            }
            multi += 1;
            assert!(
                POSITIONS
                    .iter()
                    .any(|&pos| template.palette_index(pos).is_some_and(|index| index != 0)),
                "{name}: none of the oracle positions selects a non-zero palette"
            );
        }
        assert!(multi > 0, "no multi-palette template found");
    }

    /// `empty.nbt` 是最小的模板，能读出来且尺寸非负。
    ///
    /// `empty.nbt` is the smallest template; it loads with a non-negative size.
    #[test]
    fn empty_template_loads() {
        let template = StructureTemplate::load("minecraft:empty").unwrap();
        assert!(template.size.0 >= 0 && template.size.1 >= 0 && template.size.2 >= 0);
    }
}
