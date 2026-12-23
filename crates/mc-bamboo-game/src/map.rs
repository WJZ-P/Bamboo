//! 地图数据、索引与持久化：对应官方 `MapIndex`、`MapItemSavedData`、
//! `MapBanner`、`MapFrame`、`MapDecoration`、`HoldingPlayer` 与 `MapPatch`。
//!
//! 26.3 文件布局（以字节码为准）：
//! - `MapIndex.TYPE`：`minecraft:maps/last_id` → `data/minecraft/maps/last_id.dat`
//! - `MapItemSavedData.type(MapId)`：`minecraft:maps/<id>` → `data/minecraft/maps/<id>.dat`
//!
//! Map data, index, and persistence matching vanilla 26.3 (`MapIndex`,
//! `MapItemSavedData`, `MapBanner`, `MapFrame`, `HoldingPlayer`, `MapPatch`).

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

use mc_bamboo_blocks::{
    BlockState, InteractionResult, SupportType,
    entity::{KindPublic, hanging::ItemFramePublic},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand};
use mc_bamboo_data::{
    block_of_state, blocks,
    component_registries::registry_names::MAP_DECORATION_TYPE,
    items,
    registries::{
        block_entity_type as block_entities, data_component_type as kinds, fluid as fluid_reg,
    },
    sounds, state_fluid, state_map_color,
    tags::block_tags,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry, cursor::Cursor, defaults,
        text::checked_component,
    },
    item::ItemStack,
    packet::play::{GameMode, MapDecoration, MapItemData, MapPatch},
    text::Component,
};
use mc_bamboo_world::store::ChunkStore;

use crate::{
    global::Global,
    global_port::{GlobalEffect, GlobalPort},
    inbound::PlayerId,
    region::Region,
};

#[cfg(test)]
mod reference;

/// 地图宽 / 高（像素数），官方 `MapItemSavedData.MAP_SIZE`。
pub const MAP_SIZE: usize = 128;
/// 地图半宽，官方 `MapItemSavedData.HALF_MAP_SIZE`。
pub const HALF_MAP_SIZE: i32 = 64;
/// 颜色数组字节数（128 × 128）。
pub const COLORS_LEN: usize = MAP_SIZE * MAP_SIZE;
/// 最大缩放等级，官方 `MapItemSavedData.MAX_SCALE`。
pub const MAX_SCALE: i8 = 4;
/// 追踪标记数量上限，官方 `MapItemSavedData.TRACKED_DECORATION_LIMIT`。
pub const TRACKED_DECORATION_LIMIT: i32 = 256;
/// `MapIndex.NO_MAP_ID`。
pub const NO_MAP_ID: i32 = -1;

/// 官方 `MapColor` 常量 ID（只列逻辑里直接引用的）。
pub mod map_color {
    pub const NONE: u8 = 0;
    pub const DIRT: u8 = 10;
    pub const STONE: u8 = 11;
    pub const WATER: u8 = 12;
    pub const COLOR_ORANGE: u8 = 15;
    pub const COLOR_BROWN: u8 = 26;
}

/// 官方 `MapColor$Brightness`，编码在压缩颜色字节的低 2 位。
///
/// Official `MapColor.Brightness`, packed into the low 2 bits of a map pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Brightness {
    Low = 0,
    Normal = 1,
    High = 2,
    Lowest = 3,
}

/// 官方 `MapColor.getPackedId(Brightness)`：`(color_id << 2) | (brightness & 3)`。
///
/// Official `MapColor.getPackedId(Brightness)`.
#[inline]
pub const fn packed_color(color_id: u8, brightness: Brightness) -> u8 {
    (color_id << 2) | (brightness as u8 & 3)
}

/// 官方 `MapItem.renderBiomePreviewMap(ServerLevel, ItemStack)`：按群系的
/// `#minecraft:water_on_map_outlines` 判定给 128×128 像素上色。
///
/// `is_biome_watery` 接到 `(x, y, z)` 的群系查询，返回该群系是否在
/// `water_on_map_outlines` 里；`sea_level` 是官方 `level.getSeaLevel()`。
///
/// `MapItem.renderBiomePreviewMap`: paint the 128×128 pixels from the
/// `#minecraft:water_on_map_outlines` biome tag. `is_biome_watery` is the
/// `(x, y, z)` biome lookup returning tag membership; `sea_level` is
/// `level.getSeaLevel()`.
pub fn render_biome_preview_map(
    data: &mut MapItemSavedData,
    sea_level: i32,
    is_biome_watery: impl Fn(i32, i32, i32) -> bool,
) {
    let scale = 1 << data.scale;
    let center_x = data.center_x;
    let center_z = data.center_z;
    let unscaled_start_x = center_x / scale - 64;
    let unscaled_start_z = center_z / scale - 64;
    let mut watery = [false; COLORS_LEN];
    for row in 0..MAP_SIZE as i32 {
        for column in 0..MAP_SIZE as i32 {
            watery[row as usize * MAP_SIZE + column as usize] = is_biome_watery(
                (unscaled_start_x + column) * scale,
                sea_level,
                (unscaled_start_z + row) * scale,
            );
        }
    }

    for mx in 1..127_i32 {
        for mz in 1..127_i32 {
            let mut water_count = 0;
            for dx in -1..=1_i32 {
                for dz in -1..=1_i32 {
                    if (dx != 0 || dz != 0)
                        && watery[(mz + dz) as usize * MAP_SIZE + (mx + dx) as usize]
                    {
                        water_count += 1;
                    }
                }
            }
            let mut brightness = Brightness::Lowest;
            let mut color = map_color::NONE;
            if watery[mz as usize * MAP_SIZE + mx as usize] {
                color = map_color::COLOR_ORANGE;
                if water_count > 7 && mz % 2 == 0 {
                    // `(mx + (int)(Mth.sin(mz) * 7)) / 8 % 5`，Java 的除法 / 取模向零截断。
                    // `(mx + (int)(Mth.sin(mz) * 7)) / 8 % 5`; Java division and
                    // remainder truncate toward zero, like Rust's integer ops.
                    let wave = (mc_bamboo_core::mth::sin(f64::from(mz)) * 7.0) as i32;
                    match (mx + wave) / 8 % 5 {
                        0 | 4 => brightness = Brightness::Low,
                        1 | 3 => brightness = Brightness::Normal,
                        2 => brightness = Brightness::High,
                        _ => {}
                    }
                } else if water_count > 7 {
                    color = map_color::NONE;
                } else if water_count > 5 {
                    brightness = Brightness::Normal;
                } else if water_count > 1 {
                    // 官方这里 `>3` 和 `>1` 两支都写 LOW，合并后行为相同。
                    // Vanilla has two branches (`>3`, `>1`) both writing LOW.
                    brightness = Brightness::Low;
                }
            } else if water_count > 0 {
                color = map_color::COLOR_BROWN;
                if water_count > 3 {
                    brightness = Brightness::Normal;
                } else {
                    brightness = Brightness::Lowest;
                }
            }
            if color != map_color::NONE {
                data.set_color(mx as usize, mz as usize, packed_color(color, brightness));
            }
        }
    }
}

/// 官方 `BuiltInRegistries.MAP_DECORATION_TYPE` 常用注册表 ID。
pub mod decoration_type {
    pub const PLAYER: i32 = 0;
    pub const FRAME: i32 = 1;
    pub const RED_MARKER: i32 = 2;
    pub const BLUE_MARKER: i32 = 3;
    pub const TARGET_X: i32 = 4;
    pub const TARGET_POINT: i32 = 5;
    pub const PLAYER_OFF_MAP: i32 = 6;
    pub const PLAYER_OFF_LIMITS: i32 = 7;
    pub const BANNER_WHITE: i32 = 10;
}

/// 官方 `MapDecorationType.trackCount()`（按 26.3 `MapDecorationTypes` 字节码）。
///
/// Official `MapDecorationType.trackCount()` from 26.3 `MapDecorationTypes`.
pub const fn decoration_tracks_count(kind: i32) -> bool {
    matches!(kind, 0..=3 | 6..=7 | 10..=25)
}

/// 按注册名（带或不带 `minecraft:`）查 `minecraft:map_decoration_type` ID。
///
/// Look up a `minecraft:map_decoration_type` registry ID by name.
pub fn decoration_id_from_name(name: &str) -> Option<i32> {
    let full = if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    };
    MAP_DECORATION_TYPE
        .iter()
        .position(|&entry| entry == full)
        .map(|idx| idx as i32)
}

const DYE_COLOR_NAMES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// `DyeColor` 序号（0..=15）→ 官方序列化名。
pub fn dye_color_name(color: u8) -> &'static str {
    DYE_COLOR_NAMES
        .get(usize::from(color))
        .copied()
        .unwrap_or("white")
}

/// 官方 `DyeColor.CODEC` 序列化名 → 序号（0..=15）。
pub fn dye_color_from_name(name: &str) -> Option<u8> {
    DYE_COLOR_NAMES
        .iter()
        .position(|&entry| entry == name)
        .map(|idx| idx as u8)
}

/// 从方块状态提取旗帜底色（`DyeColor` 序号 0..=15）；不是旗帜方块返回 `None`。
///
/// Extract the banner base `DyeColor` ordinal (0..=15) from a block state, or
/// `None` if the block is not a standing or wall banner.
pub fn banner_color_from_state(state: u32) -> Option<u8> {
    let block = block_of_state(state)?;
    if block.block_entity_type != Some(block_entities::BANNER) {
        return None;
    }
    let name = block.name.strip_prefix("minecraft:").unwrap_or(block.name);
    let color = name
        .strip_suffix("_wall_banner")
        .or_else(|| name.strip_suffix("_banner"))?;
    dye_color_from_name(color)
}

/// 官方 `MapBanner.fromWorld(BlockGetter, BlockPos)`：读取世界中的旗帜方块底色与自定义名。
///
/// Official `MapBanner.fromWorld`: read the banner block's base color and
/// optional custom name from world chunks and block-entity item components.
pub fn banner_from_world(
    chunks: &ChunkStore,
    block_items: &BTreeMap<BlockPos, ComponentPatch>,
    pos: BlockPos,
) -> Option<MapBanner> {
    let state = chunks.block(pos)?;
    let color = banner_color_from_state(state)?;
    let name = block_items
        .get(&pos)
        .and_then(|patch| match patch.get(kinds::CUSTOM_NAME) {
            Some(ComponentValue::CustomName(name)) => Some(name.clone()),
            _ => None,
        });
    Some(MapBanner { pos, color, name })
}

/// 地图上的旗帜标记，对应官方 `MapBanner`。
///
/// A banner marker stored on a map, corresponding to vanilla `MapBanner`.
#[derive(Debug, Clone, PartialEq)]
pub struct MapBanner {
    pub pos: BlockPos,
    /// `DyeColor` 序号（0 = white ..= 15 = black）。
    pub color: u8,
    pub name: Option<Component>,
}

impl MapBanner {
    /// 官方 `MapBanner.getId()`：`"banner-x,y,z"`。
    pub fn id(&self) -> String {
        format!("banner-{},{},{}", self.pos.x, self.pos.y, self.pos.z)
    }

    /// 官方 `MapBanner.getDecoration()`：`BANNER_WHITE + color`。
    pub fn decoration_kind(&self) -> i32 {
        decoration_type::BANNER_WHITE + i32::from(self.color.min(15))
    }

    /// 编成官方 `MapBanner.CODEC` 的复合标签。
    pub fn to_tag(&self) -> Tag {
        let mut entries = vec![
            (
                "pos".to_owned(),
                Tag::IntArray(vec![self.pos.x, self.pos.y, self.pos.z]),
            ),
            (
                "color".to_owned(),
                Tag::String(dye_color_name(self.color).to_owned()),
            ),
        ];
        if let Some(name) = &self.name {
            entries.push(("name".to_owned(), name.tag().clone()));
        }
        Tag::Compound(entries)
    }

    /// 从官方 `MapBanner.CODEC` 的复合标签解码。
    pub fn from_tag(tag: &Tag) -> Option<Self> {
        let pos = get_block_pos(tag, "pos")?;
        let color = match get(tag, "color") {
            Some(Tag::String(s)) => dye_color_from_name(s).unwrap_or(0),
            _ => 0,
        };
        let name = get(tag, "name").and_then(checked_component);
        Some(Self { pos, color, name })
    }
}

/// 地图上的物品展示框标记，对应官方 `MapFrame`。
///
/// An item frame marker stored on a map, corresponding to vanilla `MapFrame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapFrame {
    pub pos: BlockPos,
    pub rotation: i32,
    pub entity_id: i32,
}

impl MapFrame {
    /// 官方 `MapFrame.frameId(BlockPos)`：`"frame-x,y,z"`。
    pub fn frame_id(pos: BlockPos) -> String {
        format!("frame-{},{},{}", pos.x, pos.y, pos.z)
    }

    /// 官方 `MapFrame.getId()`。
    pub fn id(&self) -> String {
        Self::frame_id(self.pos)
    }

    /// 编成官方 `MapFrame.CODEC` 的复合标签。
    pub fn to_tag(&self) -> Tag {
        Tag::Compound(vec![
            (
                "pos".to_owned(),
                Tag::IntArray(vec![self.pos.x, self.pos.y, self.pos.z]),
            ),
            ("rotation".to_owned(), Tag::Int(self.rotation)),
            ("entity_id".to_owned(), Tag::Int(self.entity_id)),
        ])
    }

    /// 从官方 `MapFrame.CODEC` 的复合标签解码。
    pub fn from_tag(tag: &Tag) -> Option<Self> {
        let pos = get_block_pos(tag, "pos")?;
        let rotation = get_int(tag, "rotation")?;
        let entity_id = get_int(tag, "entity_id")?;
        Some(Self {
            pos,
            rotation,
            entity_id,
        })
    }
}

/// 官方 `MapItemSavedData.getFrameKey(int)`：`"frame-" + entityId`。
pub fn frame_decoration_key(entity_id: i32) -> String {
    format!("frame-{entity_id}")
}

/// 持有所有权的颜色脏区补丁，用于构造 [`MapItemData`]。
///
/// Owned color update patch used to build [`MapItemData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedMapPatch {
    pub start_x: u8,
    pub start_y: u8,
    pub width: u8,
    pub height: u8,
    pub colors: Vec<u8>,
}

/// 持有所有权的一份地图更新包内容，对应官方 `ClientboundMapItemDataPacket`。
///
/// Owned map update payload corresponding to `ClientboundMapItemDataPacket`.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnedMapUpdate {
    pub map_id: i32,
    pub scale: i8,
    pub locked: bool,
    pub decorations: Option<Vec<MapDecoration>>,
    pub color_patch: Option<OwnedMapPatch>,
}

impl OwnedMapUpdate {
    /// 转为可编码的协议包视图。
    ///
    /// Borrow as a protocol [`MapItemData`] packet.
    pub fn as_packet(&self) -> MapItemData<'_> {
        MapItemData {
            map_id: self.map_id,
            scale: self.scale,
            locked: self.locked,
            decorations: self.decorations.as_deref(),
            color_patch: self.color_patch.as_ref().map(|p| MapPatch {
                start_x: p.start_x,
                start_y: p.start_y,
                width: p.width,
                height: p.height,
                colors: &p.colors,
            }),
        }
    }
}

/// 一名正在持有 / 观察这张地图的玩家同步状态，对应官方 `MapItemSavedData$HoldingPlayer`。
///
/// Per-player dirty tracking state, corresponding to vanilla
/// `MapItemSavedData.HoldingPlayer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingPlayer {
    pub player: PlayerId,
    dirty_data: bool,
    min_dirty_x: u8,
    min_dirty_y: u8,
    max_dirty_x: u8,
    max_dirty_y: u8,
    dirty_decorations: bool,
    tick: i32,
    pub step: i32,
}

/// 一名玩家这一次该收到什么：变过的像素范围（最小 x、最小 y、最大 x、最大 y）和要不要带标记。
/// 同一张图上两名玩家的这个值相同、标记也没变过时，发给他们的包逐字节相同。
///
/// What one player gets this time: the changed pixel range and whether the
/// markers go along. Equal values with unchanged markers mean equal packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Due {
    colors: Option<[u8; 4]>,
    decorations: bool,
}

impl HoldingPlayer {
    pub fn new(player: PlayerId) -> Self {
        Self {
            player,
            dirty_data: true,
            min_dirty_x: 0,
            min_dirty_y: 0,
            max_dirty_x: 127,
            max_dirty_y: 127,
            dirty_decorations: true,
            tick: 0,
            step: 0,
        }
    }

    pub fn mark_colors_dirty(&mut self, x: u8, y: u8) {
        if self.dirty_data {
            self.min_dirty_x = self.min_dirty_x.min(x);
            self.min_dirty_y = self.min_dirty_y.min(y);
            self.max_dirty_x = self.max_dirty_x.max(x);
            self.max_dirty_y = self.max_dirty_y.max(y);
        } else {
            self.dirty_data = true;
            self.min_dirty_x = x;
            self.min_dirty_y = y;
            self.max_dirty_x = x;
            self.max_dirty_y = y;
        }
    }

    pub fn mark_decorations_dirty(&mut self) {
        self.dirty_decorations = true;
    }

    fn create_patch(&self, colors: &[u8]) -> OwnedMapPatch {
        let start_x = self.min_dirty_x;
        let start_y = self.min_dirty_y;
        let width = self.max_dirty_x - self.min_dirty_x + 1;
        let height = self.max_dirty_y - self.min_dirty_y + 1;
        let w = usize::from(width);
        let h = usize::from(height);
        let sx = usize::from(start_x);
        let sy = usize::from(start_y);
        let mut buf = vec![0u8; w * h];
        for dx in 0..w {
            for dy in 0..h {
                buf[dx + dy * w] = colors[(sx + dx) + (sy + dy) * MAP_SIZE];
            }
        }
        OwnedMapPatch {
            start_x,
            start_y,
            width,
            height,
            colors: buf,
        }
    }

    fn next_update_packet(
        &mut self,
        map_id: i32,
        scale: i8,
        locked: bool,
        colors: &[u8],
        decorations: &[(String, MapDecoration)],
    ) -> Option<OwnedMapUpdate> {
        let due = self.take_due()?;
        Some(self.update(due, map_id, scale, locked, colors, decorations))
    }

    /// 官方 `HoldingPlayer.nextUpdatePacket` 的判断部分：这一次要发什么。脏标记当场清掉，
    /// 标记还脏着时计一次数，每 5 次才真的发一次标记。什么都不用发时返回 `None`。
    ///
    /// The decision half of `HoldingPlayer.nextUpdatePacket`: what this call
    /// sends, clearing the dirty flags. Dirty markers go out on every fifth call.
    fn take_due(&mut self) -> Option<Due> {
        let colors = std::mem::take(&mut self.dirty_data);
        let mut decorations = false;
        if self.dirty_decorations {
            let current = self.tick;
            self.tick = current.wrapping_add(1);
            if current % 5 == 0 {
                self.dirty_decorations = false;
                decorations = true;
            }
        }
        (colors || decorations).then_some(Due {
            colors: colors.then_some([
                self.min_dirty_x,
                self.min_dirty_y,
                self.max_dirty_x,
                self.max_dirty_y,
            ]),
            decorations,
        })
    }

    /// 按 [`take_due`](Self::take_due) 的结果组包。 / Build the packet [`take_due`](Self::take_due) decided on.
    fn update(
        &self,
        due: Due,
        map_id: i32,
        scale: i8,
        locked: bool,
        colors: &[u8],
        decorations: &[(String, MapDecoration)],
    ) -> OwnedMapUpdate {
        OwnedMapUpdate {
            map_id,
            scale,
            locked,
            decorations: due
                .decorations
                .then(|| decorations.iter().map(|(_, d)| d.clone()).collect()),
            color_patch: due.colors.map(|_| self.create_patch(colors)),
        }
    }
}

/// 一张地图的 128 × 128 个像素，官方 `MapItemSavedData.colors`。
///
/// 岛的快照和主控的权威副本共用同一份像素：标记、持有者每刻都在变，像素很少变，克隆地图时
/// 不复制这 16 KB，改到像素时才复制。
///
/// A map's 128 × 128 pixels. Clones share them until one is written: markers
/// and holders change all the time, the 16 KB of pixels rarely do.
#[derive(Clone, PartialEq, Eq)]
pub struct MapColors(Arc<[u8; COLORS_LEN]>);

impl Default for MapColors {
    fn default() -> Self {
        Self(Arc::new([0; COLORS_LEN]))
    }
}

impl std::ops::Deref for MapColors {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl std::ops::DerefMut for MapColors {
    fn deref_mut(&mut self) -> &mut [u8] {
        Arc::make_mut(&mut self.0).as_mut_slice()
    }
}

impl std::fmt::Debug for MapColors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.as_slice().fmt(f)
    }
}

/// 一张地图的完整服务端数据，对应官方 `MapItemSavedData`。
///
/// Full server-side state for one map, corresponding to vanilla `MapItemSavedData`.
#[derive(Debug, Clone)]
pub struct MapItemSavedData {
    pub center_x: i32,
    pub center_z: i32,
    pub dimension: String,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub scale: i8,
    pub colors: MapColors,
    pub locked: bool,
    pub dirty: bool,
    pub(crate) carried_by: Vec<HoldingPlayer>,
    pub(crate) banner_markers: BTreeMap<String, MapBanner>,
    /// 保持插入顺序，与官方 `LinkedHashMap<String, MapDecoration>` 一致。
    /// Preserves insertion order, matching vanilla's `LinkedHashMap`.
    pub(crate) decorations: Vec<(String, MapDecoration)>,
    pub(crate) frame_markers: BTreeMap<String, MapFrame>,
    pub(crate) tracked_decoration_count: i32,
}

impl MapItemSavedData {
    fn new_raw(
        center_x: i32,
        center_z: i32,
        scale: i8,
        tracking_position: bool,
        unlimited_tracking: bool,
        locked: bool,
        dimension: String,
    ) -> Self {
        Self {
            center_x,
            center_z,
            dimension,
            tracking_position,
            unlimited_tracking,
            scale,
            colors: MapColors::default(),
            locked,
            dirty: true,
            carried_by: Vec::new(),
            banner_markers: BTreeMap::new(),
            decorations: Vec::new(),
            frame_markers: BTreeMap::new(),
            tracked_decoration_count: 0,
        }
    }

    /// 官方 `MapItemSavedData.createFresh(x, z, scale, trackingPosition, unlimitedTracking, dimension)`。
    ///
    /// Official `MapItemSavedData.createFresh`: snaps `(x, z)` onto the scale grid.
    pub fn create_fresh(
        x: f64,
        z: f64,
        scale: i8,
        tracking_position: bool,
        unlimited_tracking: bool,
        dimension: impl Into<String>,
    ) -> Self {
        let scale = scale.clamp(0, MAX_SCALE);
        let size = 128 * (1 << scale);
        let grid_x = ((x + 64.0) / f64::from(size)).floor() as i32;
        let grid_z = ((z + 64.0) / f64::from(size)).floor() as i32;
        let center_x = grid_x * size + size / 2 - 64;
        let center_z = grid_z * size + size / 2 - 64;
        Self::new_raw(
            center_x,
            center_z,
            scale,
            tracking_position,
            unlimited_tracking,
            false,
            dimension.into(),
        )
    }

    /// 官方 `MapItemSavedData.createForClient(scale, locked, dimension)`。
    pub fn create_for_client(scale: i8, locked: bool, dimension: impl Into<String>) -> Self {
        Self::new_raw(
            0,
            0,
            scale.clamp(0, MAX_SCALE),
            false,
            false,
            locked,
            dimension.into(),
        )
    }

    /// 官方 `MapItemSavedData.scaled()`：比例 +1（上限 4），重新对齐网格并清空颜色。
    ///
    /// Official `MapItemSavedData.scaled()`: increment scale (capped at 4) on a fresh grid.
    pub fn scaled(&self) -> Self {
        Self::create_fresh(
            f64::from(self.center_x),
            f64::from(self.center_z),
            (self.scale + 1).clamp(0, MAX_SCALE),
            self.tracking_position,
            self.unlimited_tracking,
            self.dimension.clone(),
        )
    }

    /// 官方 `MapItemSavedData.locked()`：复制像素、旗帜与标记，设 `locked = true`，
    /// 不复制 `frameMarkers` 与 `carriedBy`。
    ///
    /// Official `MapItemSavedData.locked()`: copy colors, banners and decorations
    /// with `locked = true`; `frameMarkers` and `carriedBy` are left empty.
    pub fn locked(&self) -> Self {
        let mut copy = Self::new_raw(
            self.center_x,
            self.center_z,
            self.scale,
            self.tracking_position,
            self.unlimited_tracking,
            true,
            self.dimension.clone(),
        );
        copy.banner_markers = self.banner_markers.clone();
        copy.decorations = self.decorations.clone();
        copy.tracked_decoration_count = self.tracked_decoration_count;
        copy.colors = self.colors.clone();
        copy
    }

    /// 官方 `MapItemSavedData.updateColor(x, y, color)`：值变化时写入并标脏，返回是否改变。
    pub fn update_color(&mut self, x: usize, y: usize, color: u8) -> bool {
        let idx = x + y * MAP_SIZE;
        if self.colors[idx] != color {
            self.set_color(x, y, color);
            true
        } else {
            false
        }
    }

    /// 官方 `MapItemSavedData.setColor(x, y, color)`。
    pub fn set_color(&mut self, x: usize, y: usize, color: u8) {
        self.colors[x + y * MAP_SIZE] = color;
        self.set_colors_dirty(x as u8, y as u8);
    }

    fn set_colors_dirty(&mut self, x: u8, y: u8) {
        self.dirty = true;
        for holder in &mut self.carried_by {
            holder.mark_colors_dirty(x, y);
        }
    }

    fn set_decorations_dirty(&mut self) {
        for holder in &mut self.carried_by {
            holder.mark_decorations_dirty();
        }
    }

    /// 读取玩家当前的采样步数（未登记时为 0）。
    ///
    /// Current sampling step for this player (0 if not yet tracked).
    pub(crate) fn holding_player_step(&self, player: PlayerId) -> i32 {
        self.carried_by
            .iter()
            .find(|h| h.player == player)
            .map_or(0, |h| h.step)
    }

    /// 官方 `MapItemSavedData.getHoldingPlayer(player)`。
    pub fn holding_player_mut(&mut self, player: PlayerId) -> &mut HoldingPlayer {
        if let Some(pos) = self.carried_by.iter().position(|h| h.player == player) {
            return &mut self.carried_by[pos];
        }
        self.carried_by.push(HoldingPlayer::new(player));
        self.carried_by.last_mut().expect("just pushed")
    }

    /// 这名玩家在 `carried_by` 里的位置，没登记时登记在末尾。`hint` 是最可能的位置。
    ///
    /// This player's place in `carried_by`, registering them at the end if
    /// missing. `hint` is the likeliest place.
    fn holder_slot(&mut self, player: PlayerId, hint: usize) -> usize {
        if self
            .carried_by
            .get(hint)
            .is_some_and(|h| h.player == player)
        {
            return hint;
        }
        if let Some(slot) = self.carried_by.iter().position(|h| h.player == player) {
            return slot;
        }
        self.carried_by.push(HoldingPlayer::new(player));
        self.carried_by.len() - 1
    }

    /// 确保玩家已在 `carried_by` 中。
    pub fn ensure_holding_player(&mut self, player: PlayerId) {
        if !self.carried_by.iter().any(|h| h.player == player) {
            self.carried_by.push(HoldingPlayer::new(player));
        }
    }

    /// 官方 `MapItemSavedData.getUpdatePacket(mapId, player)`。
    pub fn get_update_packet(&mut self, map_id: i32, player: PlayerId) -> Option<OwnedMapUpdate> {
        let pos = self.carried_by.iter().position(|h| h.player == player)?;
        let scale = self.scale;
        let locked = self.locked;
        self.carried_by[pos].next_update_packet(
            map_id,
            scale,
            locked,
            &self.colors,
            &self.decorations,
        )
    }

    /// 官方 `MapItemSavedData.isTrackedCountOverLimit(limit)`：`trackedDecorationCount > limit`。
    pub fn is_tracked_count_over_limit(&self, limit: i32) -> bool {
        self.tracked_decoration_count > limit
    }

    /// 官方 `MapItemSavedData.removedFromFrame(pos, entityId)`。
    pub fn removed_from_frame(&mut self, pos: BlockPos, entity_id: i32) {
        self.remove_decoration(&frame_decoration_key(entity_id));
        self.frame_markers.remove(&MapFrame::frame_id(pos));
        self.dirty = true;
    }

    /// 当前所有标记（按插入顺序）。
    pub fn decorations(&self) -> impl Iterator<Item = &MapDecoration> {
        self.decorations.iter().map(|(_, d)| d)
    }

    /// 当前展示框标记列表。
    pub fn frame_markers(&self) -> &BTreeMap<String, MapFrame> {
        &self.frame_markers
    }

    /// 当前旗帜标记列表（官方 `MapItemSavedData.getBanners()`）。
    pub fn banner_markers(&self) -> &BTreeMap<String, MapBanner> {
        &self.banner_markers
    }

    /// 官方 `MapItemSavedData.toggleBanner(LevelAccessor, BlockPos)`：
    /// 在地图范围内对同一位置、颜色、自定义名的旗帜做开关切换。
    ///
    /// 注意照 26.3 字节码：此处以 `(pos.x + 0.5, pos.z + 0.5)` 计算标记坐标（与读档构造不同），
    /// 且不检查 `self.locked`。
    ///
    /// Official `MapItemSavedData.toggleBanner`: add or remove a banner marker
    /// within map bounds. Uses `(pos.x + 0.5, pos.z + 0.5)` and does not check
    /// `self.locked`, matching 26.3 bytecode.
    pub fn toggle_banner(
        &mut self,
        pos: BlockPos,
        banner: Option<MapBanner>,
        game_time: Option<i64>,
    ) -> bool {
        let d_x = f64::from(pos.x) + 0.5;
        let d_z = f64::from(pos.z) + 0.5;
        let scale_factor = 1 << self.scale;
        let rel_x = (d_x - f64::from(self.center_x)) / f64::from(scale_factor);
        let rel_z = (d_z - f64::from(self.center_z)) / f64::from(scale_factor);
        if !(-63.0..=63.0).contains(&rel_x) || !(-63.0..=63.0).contains(&rel_z) {
            return false;
        }
        let Some(banner) = banner else {
            return false;
        };
        let id = banner.id();
        if self.banner_markers.get(&id) == Some(&banner) {
            self.banner_markers.remove(&id);
            self.remove_decoration(&id);
            self.dirty = true;
            return true;
        }
        if !self.is_tracked_count_over_limit(TRACKED_DECORATION_LIMIT) {
            let kind = banner.decoration_kind();
            let name = banner.name.clone();
            self.banner_markers.insert(id.clone(), banner);
            self.add_decoration(kind, game_time, id, d_x, d_z, 180.0, name);
            self.dirty = true;
            return true;
        }
        false
    }

    /// 官方 `MapItemSavedData.checkBanners(BlockGetter, int, int)`：
    /// 核对落在 `(x, z)` 柱上的旗帜标记；若世界里的旗帜已被破坏或颜色/名称改变则移除标记。
    ///
    /// Official `MapItemSavedData.checkBanners`: verify banner markers at column
    /// `(x, z)` and remove any whose block no longer matches.
    pub fn check_banners(
        &mut self,
        x: i32,
        z: i32,
        mut from_world: impl FnMut(BlockPos) -> Option<MapBanner>,
    ) {
        if self.banner_markers.is_empty() {
            return;
        }
        let stale: Vec<String> = self
            .banner_markers
            .iter()
            .filter_map(|(id, banner)| {
                if banner.pos.x == x
                    && banner.pos.z == z
                    && from_world(banner.pos).as_ref() != Some(banner)
                {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        for id in stale {
            self.banner_markers.remove(&id);
            self.remove_decoration(&id);
            self.dirty = true;
        }
    }

    /// 官方 `MapItemSavedData.removeDecoration(id)`。
    pub fn remove_decoration(&mut self, key: &str) {
        self.take_decoration(key);
        self.set_decorations_dirty();
    }

    /// [`remove_decoration`](Self::remove_decoration) 里拿掉标记的那一半，不标脏；返回有没有这个标记。
    ///
    /// The removing half of [`remove_decoration`](Self::remove_decoration),
    /// without marking anyone dirty; returns whether the marker was there.
    fn take_decoration(&mut self, key: &str) -> bool {
        let Some(pos) = self.decorations.iter().position(|(k, _)| k == key) else {
            return false;
        };
        let (_, removed) = self.decorations.remove(pos);
        if decoration_tracks_count(removed.kind) {
            self.tracked_decoration_count -= 1;
        }
        true
    }

    /// 官方 `MapItemSavedData.addDecoration(...)`。
    #[allow(clippy::too_many_arguments)]
    pub fn add_decoration(
        &mut self,
        kind: i32,
        game_time: Option<i64>,
        key: String,
        world_x: f64,
        world_z: f64,
        rot: f64,
        name: Option<Component>,
    ) {
        let Some((resolved_kind, map_x, map_y, map_rot)) =
            self.decoration_placement(kind, game_time, world_x, world_z, rot)
        else {
            self.remove_decoration(&key);
            return;
        };
        let next = MapDecoration {
            kind: resolved_kind,
            x: map_x,
            y: map_y,
            rot: map_rot & 15,
            name,
        };
        let prev = if let Some((_, existing)) = self.decorations.iter_mut().find(|(k, _)| k == &key)
        {
            Some(std::mem::replace(existing, next.clone()))
        } else {
            self.decorations.push((key, next.clone()));
            None
        };
        if prev.as_ref() != Some(&next) {
            if let Some(old) = prev
                && decoration_tracks_count(old.kind)
            {
                self.tracked_decoration_count -= 1;
            }
            if decoration_tracks_count(next.kind) {
                self.tracked_decoration_count += 1;
            }
            self.set_decorations_dirty();
        }
    }

    /// 将 `MapItemSavedData.tickCarriedBy` 中物品组件上尚未显示的标记加进地图。
    /// Add the missing item-component markers as in `MapItemSavedData.tickCarriedBy`.
    pub fn add_stack_decorations(&mut self, decorations: &Tag, game_time: i64) {
        use mc_bamboo_storage::chunk_nbt::field;

        let Tag::Compound(entries) = decorations else {
            return;
        };
        for (key, entry) in entries {
            if self.decorations.iter().any(|(existing, _)| existing == key) {
                continue;
            }
            let (
                Some(Tag::String(kind)),
                Some(Tag::Double(x)),
                Some(Tag::Double(z)),
                Some(Tag::Float(rot)),
            ) = (
                field(entry, "type"),
                field(entry, "x"),
                field(entry, "z"),
                field(entry, "rotation"),
            )
            else {
                continue;
            };
            if let Some(kind) = decoration_id_from_name(kind)
                && x.is_finite()
                && z.is_finite()
                && rot.is_finite()
            {
                self.add_decoration(
                    kind,
                    Some(game_time),
                    key.clone(),
                    *x,
                    *z,
                    f64::from(*rot),
                    None,
                );
            }
        }
    }

    /// 世界坐标上的一个标记画在图上的哪里；画不进去时是 `None`。
    ///
    /// Where a marker at a world position lands on the map, `None` when it does not.
    fn decoration_placement(
        &self,
        kind: i32,
        game_time: Option<i64>,
        world_x: f64,
        world_z: f64,
        rot: f64,
    ) -> Option<(i32, i8, i8, i8)> {
        let scale_factor = 1 << self.scale;
        let dx = (world_x - f64::from(self.center_x)) as f32 / scale_factor as f32;
        let dz = (world_z - f64::from(self.center_z)) as f32 / scale_factor as f32;
        self.calculate_decoration_location_and_type(kind, game_time, rot, dx, dz)
    }

    fn calculate_decoration_location_and_type(
        &self,
        kind: i32,
        game_time: Option<i64>,
        rot: f64,
        dx: f32,
        dz: f32,
    ) -> Option<(i32, i8, i8, i8)> {
        let map_x = clamp_map_coordinate(dx);
        let map_y = clamp_map_coordinate(dz);
        if kind == decoration_type::PLAYER {
            let (player_kind, player_rot) = if is_inside_map(dx, dz) {
                (kind, self.calculate_rotation(game_time, rot))
            } else {
                let outside = self.decoration_type_for_player_outside_map(dx, dz)?;
                (outside, self.calculate_rotation(game_time, rot))
            };
            return Some((player_kind, map_x, map_y, player_rot));
        }
        if is_inside_map(dx, dz) || self.unlimited_tracking {
            Some((kind, map_x, map_y, self.calculate_rotation(game_time, rot)))
        } else {
            None
        }
    }

    fn decoration_type_for_player_outside_map(&self, dx: f32, dz: f32) -> Option<i32> {
        if dx.abs() < 320.0 && dz.abs() < 320.0 {
            Some(decoration_type::PLAYER_OFF_MAP)
        } else if self.unlimited_tracking {
            Some(decoration_type::PLAYER_OFF_LIMITS)
        } else {
            None
        }
    }

    fn calculate_rotation(&self, game_time: Option<i64>, rot: f64) -> i8 {
        if self.dimension == "minecraft:the_nether"
            && let Some(time) = game_time
        {
            let i = (time / 10) as i32;
            let hash = i
                .wrapping_mul(i)
                .wrapping_mul(34_187_121)
                .wrapping_add(i.wrapping_mul(121));
            return ((hash >> 15) & 15) as i8;
        }
        let adjusted = if rot < 0.0 { rot - 8.0 } else { rot + 8.0 };
        ((adjusted * 16.0 / 360.0) as i32) as i8
    }

    /// 编成官方 `MapItemSavedData.CODEC` 的 `data` 复合标签。
    ///
    /// Encode to the official `MapItemSavedData.CODEC` compound tag.
    pub fn to_tag(&self) -> Tag {
        let colors = self.colors.iter().map(|&b| b as i8).collect();
        let banners = self
            .banner_markers
            .values()
            .map(MapBanner::to_tag)
            .collect();
        let frames = self.frame_markers.values().map(MapFrame::to_tag).collect();
        Tag::Compound(vec![
            ("dimension".to_owned(), Tag::String(self.dimension.clone())),
            ("xCenter".to_owned(), Tag::Int(self.center_x)),
            ("zCenter".to_owned(), Tag::Int(self.center_z)),
            ("scale".to_owned(), Tag::Byte(self.scale)),
            ("colors".to_owned(), Tag::ByteArray(colors)),
            (
                "trackingPosition".to_owned(),
                Tag::Byte(i8::from(self.tracking_position)),
            ),
            (
                "unlimitedTracking".to_owned(),
                Tag::Byte(i8::from(self.unlimited_tracking)),
            ),
            ("locked".to_owned(), Tag::Byte(i8::from(self.locked))),
            ("banners".to_owned(), Tag::List(banners)),
            ("frames".to_owned(), Tag::List(frames)),
        ])
    }

    /// 从官方 `MapItemSavedData.CODEC` 的 `data` 复合标签解码。
    ///
    /// Decode from the official `MapItemSavedData.CODEC` compound tag.
    pub fn from_tag(tag: &Tag) -> Option<Self> {
        let dimension = get_string(tag, "dimension")?.to_owned();
        let center_x = get_int(tag, "xCenter")?;
        let center_z = get_int(tag, "zCenter")?;
        let scale = match get(tag, "scale") {
            Some(Tag::Byte(v)) => (*v).clamp(0, MAX_SCALE),
            Some(_) => return None,
            None => 0,
        };
        let colors_slice = match get(tag, "colors") {
            Some(Tag::ByteArray(bytes)) => bytes,
            _ => return None,
        };
        let tracking_position = match get(tag, "trackingPosition") {
            Some(Tag::Byte(v)) => *v != 0,
            Some(_) => return None,
            None => true,
        };
        let unlimited_tracking = match get(tag, "unlimitedTracking") {
            Some(Tag::Byte(v)) => *v != 0,
            Some(_) => return None,
            None => false,
        };
        let locked = match get(tag, "locked") {
            Some(Tag::Byte(v)) => *v != 0,
            Some(_) => return None,
            None => false,
        };
        let banners = match get(tag, "banners") {
            Some(Tag::List(list)) => {
                let mut parsed = Vec::with_capacity(list.len());
                for item in list {
                    parsed.push(MapBanner::from_tag(item)?);
                }
                parsed
            }
            Some(_) => return None,
            None => Vec::new(),
        };
        let frames = match get(tag, "frames") {
            Some(Tag::List(list)) => {
                let mut parsed = Vec::with_capacity(list.len());
                for item in list {
                    parsed.push(MapFrame::from_tag(item)?);
                }
                parsed
            }
            Some(_) => return None,
            None => Vec::new(),
        };

        let mut data = Self::new_raw(
            center_x,
            center_z,
            scale,
            tracking_position,
            unlimited_tracking,
            locked,
            dimension,
        );
        data.dirty = false;
        if colors_slice.len() == COLORS_LEN {
            for (dst, &src) in data.colors.iter_mut().zip(colors_slice.iter()) {
                *dst = src as u8;
            }
        }
        for banner in banners {
            let id = banner.id();
            let kind = banner.decoration_kind();
            let bx = f64::from(banner.pos.x);
            let bz = f64::from(banner.pos.z);
            let name = banner.name.clone();
            data.banner_markers.insert(id.clone(), banner);
            data.add_decoration(kind, None, id, bx, bz, 180.0, name);
        }
        for frame in frames {
            let id = frame.id();
            let key = frame_decoration_key(frame.entity_id);
            let fx = f64::from(frame.pos.x);
            let fz = f64::from(frame.pos.z);
            let rot = f64::from(frame.rotation);
            data.frame_markers.insert(id, frame);
            data.add_decoration(decoration_type::FRAME, None, key, fx, fz, rot, None);
        }
        data.dirty = false;
        Some(data)
    }

    /// 官方 `MapItemSavedData.tickCarriedBy(player, stack, null)` 的服务端等价：
    /// 登记持有者，并在开启位置追踪、同维度时刷新玩家标记。
    ///
    /// Server-side equivalent of `tickCarriedBy(player, stack, null)`: register
    /// the holder and refresh the player marker when position tracking is on.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_carried_by_player(
        &mut self,
        player: PlayerId,
        name: &str,
        x: f64,
        z: f64,
        rot: f64,
        game_time: i64,
        dimension: &str,
    ) {
        self.ensure_holding_player(player);
        if self.tracking_position && dimension == self.dimension {
            self.add_decoration(
                decoration_type::PLAYER,
                Some(game_time),
                name.to_owned(),
                x,
                z,
                rot,
                None,
            );
        }
    }

    /// 官方 `tickCarriedBy` 的物品展示框分支：仅在 `tracking_position` 开启时登记 / 刷新展示框标记。
    ///
    /// Item-frame branch of `tickCarriedBy`: register / refresh the frame marker
    /// when `tracking_position` is enabled.
    pub fn set_frame_marker(
        &mut self,
        pos: BlockPos,
        rotation: i32,
        entity_id: i32,
        game_time: Option<i64>,
    ) {
        if !self.tracking_position {
            return;
        }
        let id = MapFrame::frame_id(pos);
        if let Some(existing) = self.frame_markers.get(&id)
            && existing.entity_id != entity_id
        {
            let old_key = frame_decoration_key(existing.entity_id);
            self.remove_decoration(&old_key);
        }
        let key = frame_decoration_key(entity_id);
        self.add_decoration(
            decoration_type::FRAME,
            game_time,
            key,
            f64::from(pos.x),
            f64::from(pos.z),
            f64::from(rotation),
            None,
        );
        let frame = MapFrame {
            pos,
            rotation,
            entity_id,
        };
        let previous = self.frame_markers.insert(id, frame.clone());
        if previous.as_ref() != Some(&frame) {
            self.dirty = true;
        }
    }
}

impl MapItemSavedData {
    /// 展示框的标记画不进这张图。官方这时每次都走 `removeDecoration`，哪怕本来就没有这个标记，
    /// 所有持有者也照样标脏。
    ///
    /// The frame's marker falls outside the map. Vanilla then goes through
    /// `removeDecoration` every time, which marks every holder dirty even when
    /// there is no marker to remove.
    fn frame_marker_is_outside(&self, frame: &FramedMap, game_time: i64) -> bool {
        self.tracking_position
            && self
                .decoration_placement(
                    decoration_type::FRAME,
                    Some(game_time),
                    f64::from(frame.pos.x),
                    f64::from(frame.pos.z),
                    f64::from(frame.rotation),
                )
                .is_none()
    }
}

fn is_inside_map(dx: f32, dz: f32) -> bool {
    (-63.0..=63.0).contains(&dx) && (-63.0..=63.0).contains(&dz)
}

fn clamp_map_coordinate(value: f32) -> i8 {
    if value <= -63.0 {
        -128
    } else if value >= 63.0 {
        127
    } else {
        ((f64::from(value * 2.0) + 0.5) as i32) as i8
    }
}

/// 官方 `MapIndex`：全局递增的地图 ID 分配器，存在 `data/minecraft/maps/last_id.dat`。
///
/// Official `MapIndex`: monotonically increasing map ID allocator stored in
/// `data/minecraft/maps/last_id.dat`.
#[derive(Debug, Clone)]
pub struct MapIndex(Arc<MapCounter>);

#[derive(Debug)]
struct MapCounter {
    last_map_id: AtomicI32,
    dirty: AtomicBool,
}

impl PartialEq for MapIndex {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.last_map_id(), self.is_dirty()) == (other.last_map_id(), other.is_dirty())
    }
}

impl Eq for MapIndex {}

impl Default for MapIndex {
    fn default() -> Self {
        Self::new(NO_MAP_ID)
    }
}

impl MapIndex {
    /// 从存盘的最后编号继续分配。 / Start allocating after the saved index.
    pub fn new(last_map_id: i32) -> Self {
        Self(Arc::new(MapCounter {
            last_map_id: AtomicI32::new(last_map_id),
            dirty: AtomicBool::new(false),
        }))
    }

    /// 最近一次分配的编号。 / The last allocated map ID.
    pub fn last_map_id(&self) -> i32 {
        self.0.last_map_id.load(Ordering::Relaxed)
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.0.dirty.load(Ordering::Relaxed)
    }

    /// 主控与岛快照共享编号。同刻跨岛取号的先后由调度决定，地图内容经岛交回发布。
    /// The master and island snapshots share this sequence. Scheduling orders simultaneous
    /// allocations across islands; map contents are published separately at hand-back.
    pub fn next_map_id(&self) -> i32 {
        let old = self.0.last_map_id.fetch_add(1, Ordering::Relaxed);
        self.0.dirty.store(true, Ordering::Relaxed);
        old.wrapping_add(1)
    }

    /// 编成官方 `MapIndex.CODEC` 的 `data` 复合标签。
    pub fn to_tag(&self) -> Tag {
        Tag::Compound(vec![("map".to_owned(), Tag::Int(self.last_map_id()))])
    }

    /// 从官方 `MapIndex.CODEC` 的 `data` 复合标签解码（缺字段用 `-1`）。
    pub fn from_tag(tag: &Tag) -> Self {
        let last_map_id = get_int(tag, "map").unwrap_or(NO_MAP_ID);
        Self::new(last_map_id)
    }
}

/// 地图索引与所有已加载地图的集合（全服一份，存在 [`Global`] 上，每张地图按 `Arc` 独立写时复制）。
///
/// Server-wide container holding [`MapIndex`] and all loaded [`MapItemSavedData`]
/// entries (lives on [`Global`], with per-map copy-on-write via `Arc`).
#[derive(Debug, Clone, Default)]
pub struct MapStore {
    pub index: MapIndex,
    pub maps: BTreeMap<i32, Arc<MapItemSavedData>>,
}

impl MapStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    pub fn get(&self, id: i32) -> Option<&MapItemSavedData> {
        self.maps.get(&id).map(Arc::as_ref)
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut MapItemSavedData> {
        self.maps.get_mut(&id).map(Arc::make_mut)
    }

    /// 分配一个新地图 ID（`ServerLevel.getFreeMapId`）。
    pub fn next_map_id(&mut self) -> i32 {
        self.index.next_map_id()
    }

    /// 写入或替换一份地图数据（`ServerLevel.setMapData`）。
    pub fn insert(&mut self, id: i32, mut data: MapItemSavedData) {
        data.dirty = true;
        self.maps.insert(id, Arc::new(data));
    }

    /// 玩家离线时从所有地图的 `carried_by` 与玩家标记中移除，仅在命中的地图上触发写时复制。
    ///
    /// Remove a departing player from `carried_by` and player decorations across
    /// all maps, touching only maps that reference them.
    pub(crate) fn on_player_leave(&mut self, player: PlayerId, name: Option<&str>) {
        let affected: Vec<i32> = self
            .maps
            .iter()
            .filter_map(|(&id, data)| {
                let has_holder = data.carried_by.iter().any(|h| h.player == player);
                let has_dec = name.is_some_and(|n| data.decorations.iter().any(|(k, _)| k == n));
                (has_holder || has_dec).then_some(id)
            })
            .collect();
        for id in affected {
            if let Some(data) = self.get_mut(id) {
                data.carried_by.retain(|h| h.player != player);
                if let Some(name) = name {
                    data.remove_decoration(name);
                }
            }
        }
    }
}

/// 构造一件带 `minecraft:map_id` 组件的已填充地图（数量 1）。
///
/// Build a single `filled_map` stack carrying `minecraft:map_id`.
pub fn make_filled_map(map_id: i32) -> ItemStack {
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::MAP_ID,
        PatchEntry::Set(ComponentValue::MapId(map_id)),
    );
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item: items::FILLED_MAP,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 所有 `MapItem` 的物品 ID，包括不同目的地的探险地图。
/// All `MapItem` IDs, including the different explorer maps.
pub(crate) fn is_map_item(item: i32) -> bool {
    (items::FILLED_MAP..=items::WARM_OCEAN_RUINS_MAP).contains(&item)
}

/// 读取物品堆上的 `minecraft:map_id` 组件值。
///
/// Read the `minecraft:map_id` component from an item stack, if present.
pub fn stack_map_id(stack: &ItemStack) -> Option<i32> {
    // 只带 `map_id` 一个组件（画墙的图都是这样）时直接读，不解整份补丁：每刻要给每个展示框读一次。
    // A stack with `map_id` as its only component, as on a map wall, is read
    // directly; every frame is read every tick.
    if let [(kinds::MAP_ID, bytes)] = stack.added.as_slice()
        && stack.removed.is_empty()
    {
        let mut cursor = Cursor::new(bytes);
        return match ComponentValue::read(&mut cursor, kinds::MAP_ID) {
            Ok(ComponentValue::MapId(id)) if cursor.finish().is_ok() && !stack.is_empty() => {
                Some(id)
            }
            _ => None,
        };
    }
    map_id_from_patch(stack, &ComponentPatch::from_opaque(stack).ok()?)
}

fn map_id_from_patch(stack: &ItemStack, patch: &ComponentPatch) -> Option<i32> {
    match defaults::resolve(stack.item, patch, kinds::MAP_ID) {
        Some(ComponentValue::MapId(id)) if !stack.is_empty() => Some(*id),
        _ => None,
    }
}

fn decorations_from_patch(stack: &ItemStack, patch: &ComponentPatch) -> Option<Tag> {
    match defaults::resolve(stack.item, patch, kinds::MAP_DECORATIONS) {
        Some(ComponentValue::MapDecorations(tag)) if matches!(tag, Tag::Compound(entries) if !entries.is_empty()) => {
            Some(tag.clone())
        }
        _ => None,
    }
}

/// 官方 `MapItem.create(level, x, z, scale, trackingPosition, unlimitedTracking)`：
/// 按比例网格对齐中心、分配新 `map_id`、存入地图表并返回带 `map_id` 的 `filled_map`。
///
/// Official `MapItem.create`: snap center onto the scale grid, allocate a new
/// `map_id`, store the fresh `MapItemSavedData`, and return the `filled_map`.
pub fn create_map(
    maps: &mut MapStore,
    x: i32,
    z: i32,
    scale: i8,
    tracking_position: bool,
    unlimited_tracking: bool,
    dimension: &str,
) -> ItemStack {
    let data = MapItemSavedData::create_fresh(
        f64::from(x),
        f64::from(z),
        scale,
        tracking_position,
        unlimited_tracking,
        dimension,
    );
    let id = maps.next_map_id();
    maps.insert(id, data);
    make_filled_map(id)
}

/// 官方 `EmptyMapItem.use`：手持空地图（`minecraft:map`）右键时创建已填充地图。
///
/// 顺序照 26.3 字节码：`consume(1, player)` → `awardStat(ITEM_USED)` → 播
/// `ui.cartography_table.take_result`（音源 `PLAYERS`）→ `MapItem.create` →
/// 手里变空则就地替换为已填充地图，否则 `Inventory.add`（满则 `drop`）。
///
/// Official `EmptyMapItem.use`: consume one empty map (non-creative), award
/// `ITEM_USED`, play `ui.cartography_table.take_result`, create the filled map,
/// and replace the empty hand or add/drop into inventory.
pub(crate) fn use_empty_map(
    region: &mut Region,
    maps: Option<&mut MapStore>,
    id: PlayerId,
    hand: Hand,
) -> bool {
    let Some((held, creative, pos)) = region.players.get(&id).map(|player| {
        (
            player.inventory.held(hand).clone(),
            player.game_mode == GameMode::Creative,
            player.position(),
        )
    }) else {
        return false;
    };
    if held.item != items::MAP {
        return false;
    }
    if region
        .players
        .get(&id)
        .is_some_and(|p| crate::ender_pearl::on_cooldown(p, &held))
    {
        return false;
    }

    // 1. `stack.consume(1, player)`
    let hand_now_empty = if let Some(player) = region.players.get_mut(&id) {
        let slot = player.inventory.hand_slot(hand);
        if !creative {
            let stack = &mut player.inventory.slots[slot];
            stack.count -= 1;
            if stack.count <= 0 {
                *stack = ItemStack::empty();
            }
        }
        player.inventory.slots[slot].is_empty()
    } else {
        return false;
    };

    // 2. `player.awardStat(Stats.ITEM_USED.get(this))`
    crate::item_use_stats::award(region, id, items::MAP);

    // 3. `serverLevel.playSound(null, player, UI_CARTOGRAPHY_TABLE_TAKE_RESULT, player.getSoundSource(), 1.0F, 1.0F)`
    let sound = mc_bamboo_blocks::level::EntitySound::new(
        id.0,
        pos,
        sounds::sound_event("minecraft:ui.cartography_table.take_result"),
        sounds::PLAYERS,
    );
    crate::interaction::send_effects(
        region,
        None,
        &[mc_bamboo_blocks::Effect::EntitySound(sound)],
    );

    // 4. `MapItem.create(serverLevel, player.getBlockX(), player.getBlockZ(), 0, true, false)`
    let block_x = pos.x.floor() as i32;
    let block_z = pos.z.floor() as i32;
    let store = match maps {
        Some(store) => store,
        None => Arc::make_mut(&mut region.global.maps),
    };
    let filled = create_map(store, block_x, block_z, 0, true, false, region.facts.key);

    // 5. 手里空了就地放进手里，否则进背包 / 丢地上。
    if hand_now_empty {
        if let Some(player) = region.players.get_mut(&id) {
            let slot = player.inventory.hand_slot(hand);
            player.inventory.slots[slot] = filled;
            crate::player_weapon::sync_slots(region, id, [slot]);
        }
    } else {
        // 先同步手里因消耗减少的槽位（生存多于 1 张时）。
        if !creative
            && let Some(slot) = region.players.get(&id).map(|p| p.inventory.hand_slot(hand))
        {
            crate::player_weapon::sync_slots(region, id, [slot]);
        }
        crate::inventory::give_or_drop(region, id, filled);
    }

    crate::ender_pearl::apply_and_send_cooldown(region, id, &held);
    true
}

/// 官方 `MapItem.onCraftedPostProcess`：移除 `MAP_POST_PROCESSING` 组件，
/// 并在服务端地图表里按 `LOCK`（0）/ `SCALE`（1）分配新 `map_id` 与对应的锁定 / 放大数据。
///
/// Official `MapItem.onCraftedPostProcess`: strip `MAP_POST_PROCESSING` and,
/// using the server [`MapStore`], allocate a new `map_id` with `locked()` or
/// `scaled()` data.
pub fn on_crafted_post_process(stack: &mut ItemStack, maps: &mut MapStore) {
    if let Some((id, data)) = prepare_crafted_map(stack, &maps.index, |id| maps.get(id)) {
        maps.insert(id, data);
    }
}

pub(crate) fn prepare_crafted_map<'a>(
    stack: &mut ItemStack,
    index: &MapIndex,
    lookup: impl Fn(i32) -> Option<&'a MapItemSavedData>,
) -> Option<(i32, MapItemSavedData)> {
    if stack.is_empty() || !is_map_item(stack.item) {
        return None;
    }
    let mut patch = ComponentPatch::from_opaque(stack).ok()?;
    let Some(ComponentValue::MapPostProcessing(kind)) =
        defaults::resolve(stack.item, &patch, kinds::MAP_POST_PROCESSING).cloned()
    else {
        return None;
    };
    if defaults::of_item(stack.item)
        .get(kinds::MAP_POST_PROCESSING)
        .is_some()
    {
        patch.put(kinds::MAP_POST_PROCESSING, PatchEntry::Removed);
    } else {
        patch.remove(kinds::MAP_POST_PROCESSING);
    }
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    let old_id = stack_map_id(stack)?;
    let next_data = match kind {
        0 => lookup(old_id).map(MapItemSavedData::locked),
        1 => lookup(old_id).map(MapItemSavedData::scaled),
        _ => None,
    };
    let data = next_data?;
    let new_id = index.next_map_id();
    if defaults::of_item(stack.item).get(kinds::MAP_ID) == Some(&ComponentValue::MapId(new_id)) {
        patch.remove(kinds::MAP_ID);
    } else {
        patch.put(
            kinds::MAP_ID,
            PatchEntry::Set(ComponentValue::MapId(new_id)),
        );
    }
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    Some((new_id, data))
}

/// 官方 `MapItem.useOn(UseOnContext)`：手持已填充地图右键旗帜时切换旗帜标记。
///
/// 若目标方块不是 `#minecraft:banners` 返回 `None`；是旗帜时照 26.3 字节码：
/// 找不到地图数据也返回 `Success`，找到数据时 `toggleBanner` 返回 `false` 才返回 `Fail`。
///
/// Official `MapItem.useOn`: toggle a banner marker when right-clicking a block
/// in `#minecraft:banners` with a `filled_map`. Returns `None` for non-banners.
pub(crate) fn use_map_on_banner(
    region: &mut Region,
    maps: Option<&mut MapStore>,
    pos: BlockPos,
    held: &ItemStack,
) -> Option<InteractionResult> {
    if !is_map_item(held.item) {
        return None;
    }
    let state = region.chunks.block(pos)?;
    if !BlockState(state).is_tagged(block_tags::BANNERS) {
        return None;
    }
    let banner = banner_from_world(&region.chunks, &region.block_items, pos);
    let game_time = region.tick.game_time();
    let store = match maps {
        Some(store) => store,
        None => Arc::make_mut(&mut region.global.maps),
    };
    if let Some(map_id) = stack_map_id(held)
        && let Some(data) = store.get_mut(map_id)
        && !data.toggle_banner(pos, banner, Some(game_time))
    {
        return Some(InteractionResult::Fail);
    }
    Some(InteractionResult::Success)
}

/// 官方 `MapItem.getCorrectStateForFluidBlock`：含流体且顶面不是完整支撑面时改用流体方块本身的颜色。
///
/// Official `MapItem.getCorrectStateForFluidBlock`.
#[inline]
fn correct_state_for_fluid_block(state: u32) -> u32 {
    let fluid = state_fluid(state);
    if fluid.fluid != fluid_reg::EMPTY
        && !BlockState(state).is_face_sturdy(Direction::Up, SupportType::Full)
    {
        fluid.legacy_block
    } else {
        state
    }
}

/// 官方 `MapItem.update(level, entity, data)` 的逐列采样算法（主世界 `hasCeiling = false`）。
///
/// 每次调用使该玩家的 `HoldingPlayer.step` 加 1，只更新 `(x & 15) == (step & 15)` 或
/// 上一列刚发生颜色变化的列；逐列算 `scale × scale` 区域内方块众数（平票取最先出现）
/// 与水深 / 坡度亮度，并写回脏颜色。
///
/// Official `MapItem.update` column-sampling algorithm for non-ceiling dimensions.
pub fn update_colors(
    data: &mut MapItemSavedData,
    player: PlayerId,
    player_x: f64,
    player_z: f64,
    dimension: &str,
    chunks: &ChunkStore,
) {
    update_colors_with_banner_lookup(data, player, player_x, player_z, dimension, chunks, |_| {
        None
    });
}

/// 同 [`update_colors`]，并在官方 `MapItem.update` 对应位置调用 `checkBanners`。
///
/// Like [`update_colors`], also running `checkBanners` at the exact column-scan
/// point from vanilla `MapItem.update`.
pub fn update_colors_with_banner_lookup(
    data: &mut MapItemSavedData,
    player: PlayerId,
    player_x: f64,
    player_z: f64,
    dimension: &str,
    chunks: &ChunkStore,
    mut banner_at: impl FnMut(BlockPos) -> Option<MapBanner>,
) {
    if dimension != data.dimension {
        return;
    }
    let step = {
        let holder = data.holding_player_mut(player);
        holder.step = holder.step.wrapping_add(1);
        holder.step
    };
    let center_x = data.center_x;
    let center_z = data.center_z;
    let scale_shift = data.scale;
    sample_colors_with_step(
        center_x,
        center_z,
        scale_shift,
        step,
        player_x,
        player_z,
        chunks,
        data,
        |data, bx, bz| data.check_banners(bx, bz, &mut banner_at),
        |data, x, z, color| data.update_color(x, z, color),
    );
}

/// 按给定采样步数 `step` 对一块区域的地图颜色逐列采样，变化像素通过 `write_pixel` 写出，
/// 并在每个已采样的 `(bx, bz)` 上调用 `on_column`（对应官方 `MapItem.update` 中的 `checkBanners`）。
///
/// Sample map columns for a given `step`, reporting each pixel to `write_pixel`
/// (which returns whether the pixel color changed) and invoking `on_column` at
/// each sampled `(bx, bz)` (matching vanilla `MapItem.update`'s `checkBanners`).
#[allow(clippy::too_many_arguments)]
fn sample_colors_with_step<S>(
    center_x: i32,
    center_z: i32,
    scale_shift: i8,
    step: i32,
    player_x: f64,
    player_z: f64,
    chunks: &ChunkStore,
    state_ctx: &mut S,
    mut on_column: impl FnMut(&mut S, i32, i32),
    mut write_pixel: impl FnMut(&mut S, usize, usize, u8) -> bool,
) {
    let scale: i32 = 1 << scale_shift;
    let min_y = chunks.height().min_y();
    // Java `Mth.floor(x - centerX) / scale + 64`：整数除法向零截断，与 Rust `/` 一致。
    let px = (player_x - f64::from(center_x)).floor() as i32 / scale + HALF_MAP_SIZE;
    let pz = (player_z - f64::from(center_z)).floor() as i32 / scale + HALF_MAP_SIZE;
    let radius = 128 / scale;

    let mut changed = false;
    let scale_sq = scale * scale;
    let edge_limit = (radius - 2) * (radius - 2);
    let radius_sq = radius * radius;

    for x in (px - radius + 1)..(px + radius) {
        if (x & 15) != (step & 15) && !changed {
            continue;
        }
        changed = false;
        let mut prev_height: f64 = 0.0;

        for z in (pz - radius - 1)..(pz + radius) {
            if !(0..128).contains(&x) || !(-1..128).contains(&z) {
                continue;
            }
            let dx_p = x - px;
            let dz_p = z - pz;
            let dist_sq = dx_p * dx_p + dz_p * dz_p;
            let dither_edge = dist_sq > edge_limit;

            let world_x = (center_x / scale + x - HALF_MAP_SIZE) * scale;
            let world_z = (center_z / scale + z - HALF_MAP_SIZE) * scale;
            let chunk_pos = ChunkPos::new(world_x >> 4, world_z >> 4);
            if !chunks.is_loaded(chunk_pos) {
                continue;
            }

            let mut water_depth: i32 = 0;
            let mut avg_height: f64 = 0.0;
            // 复现 Guava `LinkedHashMultiset` + `Multisets.copyHighestCountFirst`：
            // 记下每种 MapColor（0..=63）的频次和首次出现顺序，平票取最先出现的颜色。
            let mut counts = [0u32; 64];
            let mut order = [0u8; 64];
            let mut order_len = 0usize;

            for ox in 0..scale {
                for oz in 0..scale {
                    let bx = world_x + ox;
                    let bz = world_z + oz;
                    let Some(mut y) = chunks.world_surface_y(BlockPos::new(bx, min_y, bz)) else {
                        continue;
                    };
                    let mut state: u32;
                    if y > min_y {
                        loop {
                            y -= 1;
                            state = chunks
                                .block(BlockPos::new(bx, y, bz))
                                .unwrap_or(blocks::AIR);
                            if state_map_color(state) != map_color::NONE || y <= min_y {
                                break;
                            }
                        }
                        if y > min_y && state_fluid(state).fluid != fluid_reg::EMPTY {
                            let mut y2 = y - 1;
                            loop {
                                let state2 = chunks
                                    .block(BlockPos::new(bx, y2, bz))
                                    .unwrap_or(blocks::AIR);
                                y2 -= 1;
                                water_depth += 1;
                                if y2 <= min_y || state_fluid(state2).fluid == fluid_reg::EMPTY {
                                    break;
                                }
                            }
                            state = correct_state_for_fluid_block(state);
                        }
                    } else {
                        state = blocks::BEDROCK;
                    }

                    on_column(state_ctx, bx, bz);
                    avg_height += f64::from(y) / f64::from(scale_sq);
                    let color_id = state_map_color(state) & 63;
                    let idx = usize::from(color_id);
                    if counts[idx] == 0 {
                        order[order_len] = color_id;
                        order_len += 1;
                    }
                    counts[idx] += 1;
                }
            }

            water_depth /= scale_sq;
            let mut best_color = map_color::NONE;
            let mut best_count = 0u32;
            for &color_id in &order[..order_len] {
                let cnt = counts[usize::from(color_id)];
                if cnt > best_count {
                    best_count = cnt;
                    best_color = color_id;
                }
            }

            let brightness = if best_color == map_color::WATER {
                let d = f64::from(water_depth) * 0.1 + f64::from((x + z) & 1) * 0.2;
                if d < 0.5 {
                    Brightness::High
                } else if d > 0.9 {
                    Brightness::Low
                } else {
                    Brightness::Normal
                }
            } else {
                let d = (avg_height - prev_height) * 4.0 / f64::from(scale + 4)
                    + (f64::from((x + z) & 1) - 0.5) * 0.4;
                if d > 0.6 {
                    Brightness::High
                } else if d < -0.6 {
                    Brightness::Low
                } else {
                    Brightness::Normal
                }
            };
            prev_height = avg_height;

            if z < 0 || dist_sq >= radius_sq || (dither_edge && ((x + z) & 1) == 0) {
                continue;
            }
            changed |= write_pixel(
                state_ctx,
                x as usize,
                z as usize,
                packed_color(best_color, brightness),
            );
        }
    }
}

/// 玩家物品栏里已填充地图的编号（对应官方 `MapItemSavedData.mapMatcher` 看的那些格）。
///
/// The ids of the filled maps in a player's inventory, over the slots vanilla
/// `MapItemSavedData.mapMatcher` looks at.
fn carried_map_ids(player: &crate::player::Player) -> Vec<i32> {
    player
        .inventory
        .slots
        .iter()
        .skip(5)
        .filter(|stack| is_map_item(stack.item))
        .filter_map(stack_map_id)
        .collect()
}

/// 一名玩家在本刻持有的地图快照，作为 [`MapTickEffect`] 的一部分交回主控。
///
/// One player's carried-map snapshot handed to the master inside [`MapTickEffect`].
pub(crate) struct PlayerMapTick {
    pub(crate) id: PlayerId,
    pub(crate) name: String,
    pub(crate) x: f64,
    pub(crate) z: f64,
    pub(crate) yaw: f64,
    pub(crate) maps: Vec<i32>,
    pub(crate) decorations: Vec<(i32, Tag)>,
    /// 插件把他的身体隐掉了，图上不画他。 / A plugin hides his body, so maps leave him out.
    pub(crate) quiet: bool,
}

/// 一张地图在本刻采样出的像素颜色增量。
///
/// Per-map pixel color changes sampled during one island tick.
pub(crate) struct MapColorDelta {
    pub(crate) map_id: i32,
    pub(crate) pixels: Vec<(u8, u8, u8)>,
}

/// 岛在一刻里算好的地图同步增量，经 [`GlobalPort`] 交给主控写权威 [`MapStore`] 并发包。
///
/// Per-tick map sync delta computed on an island and applied to the authoritative
/// [`MapStore`] on the master through [`GlobalPort`].
pub(crate) struct MapTickEffect {
    pub(crate) game_time: i64,
    pub(crate) dimension: &'static str,
    pub(crate) stale_frames: Vec<(i32, BlockPos, i32)>,
    pub(crate) stale_banners: Vec<(i32, MapBanner)>,
    /// 升序。 / Ascending.
    pub(crate) framed_map_ids: Vec<i32>,
    pub(crate) island_players: BTreeMap<PlayerId, String>,
    pub(crate) player_ticks: Vec<PlayerMapTick>,
    pub(crate) step_updates: Vec<(PlayerId, i32, i32)>,
    pub(crate) color_updates: Vec<MapColorDelta>,
}

/// 物品展示框在 `ServerEntity.tickCount % 10 == 0` 时产生的广播请求，经 [`GlobalPort`]
/// 交给主控写展示框标记并给本岛玩家发地图包。攒到交回时才应用的岛把同一刻的全部展示框放进
/// 一条请求，主控一次做完、只发布一次快照。
///
/// Framed-map 10-tick broadcast request sent through [`GlobalPort`] to update
/// the frame marker on [`Global`] and emit map packets to this island's
/// players. An island that hands its changes back puts all frames of one tick
/// into one request, which the master applies with a single publish.
pub(crate) struct FramedMapTickEffect {
    pub(crate) game_time: i64,
    /// 升序。 / Ascending.
    pub(crate) island_players: Vec<PlayerId>,
    pub(crate) frames: Vec<FramedMap>,
}

/// 一个到点广播的展示框，和里面那张图。
///
/// One frame whose broadcast is due, with the map in it.
pub(crate) struct FramedMap {
    pub(crate) map_id: i32,
    pub(crate) entity_id: i32,
    pub(crate) pos: BlockPos,
    pub(crate) rotation: i32,
    decorations: Option<Tag>,
}

impl FramedMap {
    /// 框内不是带 `map_id` 的地图时返回 `None`。
    ///
    /// `None` when the frame does not hold a filled map with a `map_id`.
    pub(crate) fn of(entity_id: i32, frame: &ItemFramePublic) -> Option<Self> {
        if !is_map_item(frame.item.item) {
            return None;
        }
        let patch = ComponentPatch::from_opaque(&frame.item).ok()?;
        Some(Self {
            map_id: map_id_from_patch(&frame.item, &patch)?,
            entity_id,
            pos: frame.pos,
            rotation: frame.direction.data_2d() * 90,
            decorations: decorations_from_patch(&frame.item, &patch),
        })
    }
}

impl FramedMapTickEffect {
    pub(crate) fn new(players: &crate::player::PlayerMap, game_time: i64) -> Self {
        Self {
            game_time,
            island_players: players.keys().copied().collect(),
            frames: Vec::new(),
        }
    }
}

/// 构造一条展示框地图广播效果；岛上无玩家或框内不是带 `map_id` 的地图时返回 `None`。
///
/// Build a [`FramedMapTickEffect`], or `None` when no players are on this island
/// or the frame does not hold a filled map with a `map_id`.
pub(crate) fn build_framed_map_tick(
    players: &crate::player::PlayerMap,
    entity_id: i32,
    frame: &ItemFramePublic,
    game_time: i64,
) -> Option<FramedMapTickEffect> {
    if players.is_empty() {
        return None;
    }
    let framed = FramedMap::of(entity_id, frame)?;
    let mut effect = FramedMapTickEffect::new(players, game_time);
    effect.frames.push(framed);
    Some(effect)
}

/// 主控侧应用展示框 10 刻广播：登记展示框标记、向发起岛上的每名玩家发出脏补丁 / 标记包。
/// 不驱逐别的岛上的在线持有者。
///
/// 对每个展示框，官方 `ServerEntity.sendChanges` 逐名玩家先 `tickCarriedBy` 再
/// `getUpdatePacket`。结果和逐名照做相同，只是重复做也不会再改变什么的步骤（登记持有者、
/// 清掉离线的人、写展示框标记）每个展示框只做一次。没拿着这张图的玩家每次都会把所有持有者的
/// 标记弄脏，这一点照原样保留：它决定标记包每 5 次发一次的节拍。
///
/// Master-side handler for the 10-tick framed-map broadcast: update the frame
/// marker on the authoritative [`MapStore`] and send updates to the island's
/// players without evicting online holders on other islands.
///
/// For every frame vanilla runs `tickCarriedBy` then `getUpdatePacket` player
/// by player. The outcome here is the same, but steps that change nothing when
/// repeated (registering holders, dropping offline ones, writing the frame
/// marker) run once per frame. A player without the map marks every holder's
/// markers dirty each time; that is kept, since it sets the cadence of the
/// marker packets sent on every fifth call.
pub(crate) fn apply_framed_map_tick(
    global: &mut Global,
    region: &mut Region,
    effect: FramedMapTickEffect,
) {
    #[cfg(test)]
    if reference::enabled() {
        return reference::apply_framed_map_tick(global, region, effect);
    }
    if effect.island_players.is_empty()
        || !effect
            .frames
            .iter()
            .any(|frame| global.maps().get(frame.map_id).is_some())
    {
        return;
    }
    debug_assert!(!global.is_shadow(), "地图广播只在权威副本上做");
    // 这个岛的旧快照用不上了，先放掉：没有别的岛拿着它时，下面的修改不用复制。末尾重新发布。
    // This island's old snapshot is spent. Dropping it first avoids the
    // copy-on-write below unless another island still holds it; it is
    // published again at the end.
    region.global.maps = Arc::default();
    let watchers: Vec<Watcher<'_>> = effect
        .island_players
        .iter()
        .filter_map(|id| region.players.get(id))
        .map(|player| Watcher {
            id: player.id,
            name: &player.name,
            maps: carried_map_ids(player),
        })
        .collect();
    let mut slots = Vec::with_capacity(watchers.len());
    let mut unmarked = Vec::new();
    for frame in &effect.frames {
        let Some(data) = global.maps().get(frame.map_id) else {
            continue;
        };
        if watchers.is_empty() {
            continue;
        }
        let gone = offline_holders(global, data, &watchers);
        let data = global
            .maps_mut()
            .get_mut(frame.map_id)
            .expect("刚查到这张地图");
        if !gone.is_empty() {
            data.carried_by.retain(|h| !gone.contains(&h.player));
        }
        // 登记持有者（`tickCarriedBy` 的第一步）。新登记的人本来就全脏，先登记和轮到他再登记一样。
        // Register holders, the first step of `tickCarriedBy`. A new holder starts
        // fully dirty, so registering early equals registering in turn.
        slots.clear();
        for watcher in &watchers {
            let next = slots.last().map_or(0, |&slot: &usize| slot + 1);
            slots.push(data.holder_slot(watcher.id, next));
        }
        broadcast_framed_map(
            data,
            frame,
            effect.game_time,
            (&watchers, &slots),
            &mut unmarked,
            &mut region.links,
        );
    }
    drop(watchers);
    global.publish(region);
}

/// 一名玩家和他身上带着的地图编号。 / A player and the map ids they carry.
struct Watcher<'a> {
    id: PlayerId,
    name: &'a str,
    maps: Vec<i32>,
}

/// 登记着、但既不在这个岛上也不在线的持有者。
///
/// Registered holders neither on this island nor online anywhere.
fn offline_holders(
    global: &Global,
    data: &MapItemSavedData,
    watchers: &[Watcher<'_>],
) -> Vec<PlayerId> {
    // 看墙的人通常和登记的持有者一个不差，这时不用逐个查。
    // The holders are usually exactly the watchers; nothing to look up then.
    if data.carried_by.len() == watchers.len()
        && data
            .carried_by
            .iter()
            .zip(watchers)
            .all(|(holder, watcher)| holder.player == watcher.id)
    {
        return Vec::new();
    }
    data.carried_by
        .iter()
        .map(|holder| holder.player)
        .filter(|id| {
            watchers
                .binary_search_by_key(id, |watcher| watcher.id)
                .is_err()
                && !global.is_online(*id)
        })
        .collect()
}

/// 一个展示框对全部玩家的广播。`slots` 是每名玩家在 `carried_by` 里的位置。
///
/// 内容相同的包只编码一次：一起看墙的人多半同时轮到、收到的字节一样。
///
/// One frame's broadcast to every player; `slots` are their places in
/// `carried_by`. Equal packets are encoded once: people watching a wall
/// together mostly fall due together with the same bytes.
fn broadcast_framed_map(
    data: &mut MapItemSavedData,
    frame: &FramedMap,
    game_time: i64,
    (watchers, slots): (&[Watcher<'_>], &[usize]),
    unmarked: &mut Vec<usize>,
    links: &mut crate::links::Links,
) {
    // 标记可能不脏的持有者。标脏全体只需要动这几个；里面多记了已经脏的也没关系。
    // Holders whose markers may be clean; marking everyone dirty only needs to touch these.
    unmarked.clear();
    unmarked.extend(
        data.carried_by
            .iter()
            .enumerate()
            .filter(|(_, holder)| !holder.dirty_decorations)
            .map(|(slot, _)| slot),
    );
    let marker_is_outside = data.frame_marker_is_outside(frame, game_time);
    let mut marked = false;
    let mut encoded: Option<(Due, Vec<u8>)> = None;
    let mut receivers: Vec<PlayerId> = Vec::new();
    for (watcher, &slot) in watchers.iter().zip(slots) {
        let mut everyone_dirty = marker_is_outside;
        if !watcher.maps.contains(&frame.map_id) {
            everyone_dirty = true;
            if data.take_decoration(watcher.name) {
                marked = false;
            }
        }
        // `frame != null` 时官方 `tickCarriedBy` 只清掉已离开世界的持有者，不踢非持有观察者。
        // 展示框标记写过一次，标记没被拿掉时再写不会有变化；物品自带的标记画不进图时每次都标脏，
        // 照官方每名玩家做一遍。
        // The frame marker, once written, only changes again if a marker was removed.
        // Stack markers that fall outside the map dirty everyone each time, so with
        // any present do all of it per player as vanilla does.
        if !marked || frame.decorations.is_some() {
            data.set_frame_marker(frame.pos, frame.rotation, frame.entity_id, Some(game_time));
            if let Some(decorations) = &frame.decorations {
                data.add_stack_decorations(decorations, game_time);
            }
            marked = true;
            // 标记可能变了，编好的包作废。 / Markers may have changed; drop the encoded packet.
            send_encoded_map(links, &mut encoded, &mut receivers);
        }
        if everyone_dirty {
            for slot in unmarked.drain(..) {
                data.carried_by[slot].dirty_decorations = true;
            }
        }
        let Some(due) = data.carried_by[slot].take_due() else {
            continue;
        };
        if due.decorations {
            unmarked.push(slot);
        }
        if encoded.as_ref().is_none_or(|(last, _)| *last != due) {
            send_encoded_map(links, &mut encoded, &mut receivers);
            let update = data.carried_by[slot].update(
                due,
                frame.map_id,
                data.scale,
                data.locked,
                &data.colors,
                &data.decorations,
            );
            encoded = Some((due, crate::links::encode_frames(&update.as_packet())));
        }
        receivers.push(watcher.id);
    }
    send_encoded_map(links, &mut encoded, &mut receivers);
}

/// 把编好的一个地图包发给攒下的人。 / Send one encoded map packet to its gathered receivers.
fn send_encoded_map(
    links: &mut crate::links::Links,
    encoded: &mut Option<(Due, Vec<u8>)>,
    receivers: &mut Vec<PlayerId>,
) {
    let Some((due, frames)) = encoded.take() else {
        return;
    };
    // 带像素的包大，好几个人收时共用一份字节，也只压缩一次。
    // Packets with pixels are large; several receivers share the bytes and one compression.
    if due.colors.is_some() && receivers.len() > 1 {
        let shared = Arc::new(crate::outgoing::SharedFrames::new(frames));
        for id in receivers.drain(..) {
            links.send_shared(id, Arc::clone(&shared));
        }
    } else {
        for id in receivers.drain(..) {
            links.send_frames(id, &frames);
        }
    }
}

/// 每刻的玩家地图同步（岛侧）：在本地区块上核销失效展示框、逐列采样未锁定地图的颜色增量，
/// 并把结果做成 [`GlobalEffect::MapTick`] 经 [`GlobalPort`] 交给主控写权威 [`MapStore`] 并发包。
/// 单岛齐步（`PortMode::Direct`）下当场应用并发包，与官方逐位一致；多岛分离下交回主控时合并。
///
/// Island-side per-tick map sync: detect stale frame markers in local chunks,
/// sample unlocked held-map color deltas locally, and submit a
/// [`GlobalEffect::MapTick`] through [`GlobalPort`].
pub(crate) fn tick(port: &mut GlobalPort<'_>, region: &mut Region) {
    if region.global.maps.is_empty() {
        return;
    }
    let game_time = region.tick.game_time();
    let dimension = region.facts.key;

    // 1. 收集本岛仍装着地图的展示框，找出本岛已加载区块中已移除/已取出的展示框标记。
    // 只查普通/荧光展示框的类型索引，没有展示框时不扫整张实体表。
    let mut framed_maps: Vec<(i32, i32)> = Vec::new();
    for ty in [
        mc_bamboo_data::registries::entity_type::ITEM_FRAME,
        mc_bamboo_data::registries::entity_type::GLOW_ITEM_FRAME,
    ] {
        for uid in region.entities.uids_of_type(ty) {
            let Some(public) = region.entities.public_at(uid) else {
                continue;
            };
            if public.removed {
                continue;
            }
            let KindPublic::ItemFrame(frame) = &public.kind else {
                continue;
            };
            if !is_map_item(frame.item.item) {
                continue;
            }
            if let Some(map_id) = stack_map_id(&frame.item) {
                framed_maps.push((map_id, public.uid));
            }
        }
    }
    framed_maps.sort_unstable();
    let mut stale_frames: Vec<(i32, BlockPos, i32)> = Vec::new();
    for (&map_id, data) in &region.global.maps.maps {
        for frame in data.frame_markers.values() {
            if framed_maps
                .binary_search(&(map_id, frame.entity_id))
                .is_err()
                && region
                    .chunks
                    .is_loaded(ChunkPos::new(frame.pos.x >> 4, frame.pos.z >> 4))
            {
                stale_frames.push((map_id, frame.pos, frame.entity_id));
            }
        }
    }
    // 只留编号，升序、不重复。 / Keep the ids only, ascending and unique.
    let framed_map_ids = || {
        let mut ids: Vec<i32> = framed_maps.iter().map(|&(map_id, _)| map_id).collect();
        ids.dedup();
        ids
    };

    if region.players.is_empty() {
        if !stale_frames.is_empty() {
            port.submit(
                region,
                GlobalEffect::MapTick(MapTickEffect {
                    game_time,
                    dimension,
                    stale_frames,
                    stale_banners: Vec::new(),
                    framed_map_ids: framed_map_ids(),
                    island_players: BTreeMap::new(),
                    player_ticks: Vec::new(),
                    step_updates: Vec::new(),
                    color_updates: Vec::new(),
                }),
            );
        }
        return;
    }

    let mut island_players: BTreeMap<PlayerId, String> = BTreeMap::new();
    let mut player_ticks: Vec<PlayerMapTick> = Vec::new();
    let mut hand_samples: Vec<(PlayerId, f64, f64, Vec<i32>)> = Vec::new();
    let mut any_carried = false;

    for player in region.players.values() {
        let id = player.id;
        let pos = player.position();
        let main_hand = player.inventory.hand_slot(Hand::Main);
        let off_hand = player.inventory.hand_slot(Hand::Off);
        let mut maps = Vec::new();
        let mut hand_maps = Vec::new();
        let mut decorations = Vec::new();
        // 官方 `Inventory.items`（36 格）+ `EntityEquipment`（盔甲 / 副手）对应菜单槽 5..=45，
        // 不含 2×2 合成格的 0..=4；`inventoryTick` 只挂在 `MapItem`（`filled_map`）上。
        for (slot, stack) in player.inventory.slots.iter().enumerate().skip(5) {
            if is_map_item(stack.item)
                && let Ok(patch) = ComponentPatch::from_opaque(stack)
                && let Some(map_id) = map_id_from_patch(stack, &patch)
            {
                maps.push(map_id);
                if let Some(tag) = decorations_from_patch(stack, &patch) {
                    decorations.push((map_id, tag));
                }
                if slot == main_hand || slot == off_hand {
                    hand_maps.push(map_id);
                }
            }
        }
        maps.sort_unstable();
        maps.dedup();
        if !maps.is_empty() {
            any_carried = true;
        }
        island_players.insert(id, player.name.clone());
        if !hand_maps.is_empty() {
            hand_samples.push((id, pos.x, pos.z, hand_maps));
        }
        player_ticks.push(PlayerMapTick {
            id,
            name: player.name.clone(),
            x: pos.x,
            z: pos.z,
            yaw: f64::from(player.yaw),
            maps,
            decorations,
            quiet: player.quiet(),
        });
    }

    // 快速跳过：没有失效展示框、没人携带地图、且没有地图追踪到本岛玩家时，不产生任何效果。
    if stale_frames.is_empty() && !any_carried {
        let names: HashSet<&str> = island_players.values().map(String::as_str).collect();
        let any_tracked_here = region.global.maps.maps.values().any(|data| {
            data.carried_by
                .iter()
                .any(|h| island_players.contains_key(&h.player))
                || data
                    .decorations
                    .iter()
                    .any(|(k, _)| names.contains(k.as_str()))
        });
        if !any_tracked_here {
            return;
        }
    }

    // 2. 在本岛区块上跑逐列颜色采样与 `checkBanners`，产出增量像素、失效旗帜与步数更新。
    //    同一刻多名玩家或主副手同时拿同一张图时共用本地 colors 缓冲，保证与单岛原地修改逐位一致。
    let mut scratch_colors: BTreeMap<i32, MapColors> = BTreeMap::new();
    let mut steps: BTreeMap<(PlayerId, i32), i32> = BTreeMap::new();
    let mut color_diffs: BTreeMap<i32, Vec<(u8, u8, u8)>> = BTreeMap::new();
    let mut stale_banners: Vec<(i32, MapBanner)> = Vec::new();
    let mut seen_stale_banners: BTreeSet<(i32, String)> = BTreeSet::new();

    for (pid, x, z, hand_maps) in &hand_samples {
        for &map_id in hand_maps {
            let Some(data) = region.global.maps.get(map_id) else {
                continue;
            };
            if data.locked || dimension != data.dimension {
                continue;
            }
            let colors = scratch_colors
                .entry(map_id)
                .or_insert_with(|| data.colors.clone());
            let step_entry = steps
                .entry((*pid, map_id))
                .or_insert_with(|| data.holding_player_step(*pid));
            *step_entry = step_entry.wrapping_add(1);
            let step = *step_entry;
            let diffs = color_diffs.entry(map_id).or_default();
            let has_banners = !data.banner_markers.is_empty();
            sample_colors_with_step(
                data.center_x,
                data.center_z,
                data.scale,
                step,
                *x,
                *z,
                &region.chunks,
                &mut (),
                |_, bx, bz| {
                    if !has_banners {
                        return;
                    }
                    for (id, banner) in &data.banner_markers {
                        if banner.pos.x == bx
                            && banner.pos.z == bz
                            && !seen_stale_banners.contains(&(map_id, id.clone()))
                            && banner_from_world(&region.chunks, &region.block_items, banner.pos)
                                .as_ref()
                                != Some(banner)
                        {
                            seen_stale_banners.insert((map_id, id.clone()));
                            stale_banners.push((map_id, banner.clone()));
                        }
                    }
                },
                |_, px, pz, color| {
                    let idx = px + pz * MAP_SIZE;
                    if colors[idx] != color {
                        colors[idx] = color;
                        diffs.push((px as u8, pz as u8, color));
                        true
                    } else {
                        false
                    }
                },
            );
        }
    }

    let step_updates: Vec<(PlayerId, i32, i32)> = steps
        .into_iter()
        .map(|((player, map_id), step)| (player, map_id, step))
        .collect();
    let color_updates: Vec<MapColorDelta> = color_diffs
        .into_iter()
        .filter(|(_, pixels)| !pixels.is_empty())
        .map(|(map_id, pixels)| MapColorDelta { map_id, pixels })
        .collect();

    port.submit(
        region,
        GlobalEffect::MapTick(MapTickEffect {
            game_time,
            dimension,
            stale_frames,
            stale_banners,
            framed_map_ids: framed_map_ids(),
            island_players,
            player_ticks,
            step_updates,
            color_updates,
        }),
    );
}

/// 主控侧应用一张岛交回的 [`MapTickEffect`]：核销失效展示框、刷新玩家标记、合并颜色增量、
/// 仅在本岛玩家范围内清理不再持有地图的观察者（不动别的岛上的在线玩家），最后向本岛玩家发包。
///
/// Master-side handler for [`MapTickEffect`]: remove stale frame markers, update
/// player markers, merge color deltas, evict non-carriers only among this
/// island's players (leaving online holders on other islands intact), and emit
/// map packets to this island's players.
pub(crate) fn apply_map_tick(global: &mut Global, region: &mut Region, effect: MapTickEffect) {
    #[cfg(test)]
    if reference::enabled() {
        return reference::apply_map_tick(global, region, effect);
    }
    debug_assert!(!global.is_shadow(), "地图同步只在权威副本上做");
    // 同 [`apply_framed_map_tick`]：先放掉这个岛的旧快照，末尾重新发布。
    // As in [`apply_framed_map_tick`]: drop this island's old snapshot, publish at the end.
    region.global.maps = Arc::default();
    let mut carriers: BTreeMap<i32, BTreeSet<PlayerId>> = BTreeMap::new();
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            carriers.entry(map_id).or_default().insert(p.id);
        }
    }

    // 1. 核销该岛已加载区块里消失的展示框标记。
    for &(map_id, pos, entity_id) in &effect.stale_frames {
        if let Some(data) = global.maps_mut().get_mut(map_id) {
            data.removed_from_frame(pos, entity_id);
        }
    }

    // 2. 刷新本岛玩家标记与手持采样步数 / 颜色增量。
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            if let Some(data) = global.maps_mut().get_mut(map_id) {
                if p.quiet {
                    data.ensure_holding_player(p.id);
                    if data.take_decoration(&p.name) {
                        data.set_decorations_dirty();
                    }
                    continue;
                }
                data.tick_carried_by_player(
                    p.id,
                    &p.name,
                    p.x,
                    p.z,
                    p.yaw,
                    effect.game_time,
                    effect.dimension,
                );
            }
        }
        for (map_id, decorations) in &p.decorations {
            if let Some(data) = global.maps_mut().get_mut(*map_id) {
                data.add_stack_decorations(decorations, effect.game_time);
            }
        }
    }
    for &(player, map_id, step) in &effect.step_updates {
        if let Some(data) = global.maps_mut().get_mut(map_id) {
            data.holding_player_mut(player).step = step;
        }
    }
    for delta in &effect.color_updates {
        if let Some(data) = global.maps_mut().get_mut(delta.map_id)
            && !data.locked
        {
            for &(x, y, color) in &delta.pixels {
                data.update_color(usize::from(x), usize::from(y), color);
            }
        }
    }
    for (map_id, expected) in &effect.stale_banners {
        if let Some(data) = global.maps_mut().get_mut(*map_id)
            && !data.locked
        {
            let id = expected.id();
            if data.banner_markers.get(&id) == Some(expected) {
                data.banner_markers.remove(&id);
                data.remove_decoration(&id);
                data.dirty = true;
            }
        }
    }

    // 3. 清理本岛不再持有地图的玩家（以及已离线玩家），绝不碰其他岛上仍在线的玩家。
    //    先只读筛出真的会变的地图，避免对别的地图做写时复制。
    //    Clean up this island's players who no longer carry a map, and offline ones, never
    //    online players of other islands. Pick the maps that really change first, read-only,
    //    so the others are not copied.
    let to_clean = maps_to_clean(global, &effect, &carriers);

    let no_carriers = BTreeSet::new();
    for map_id in to_clean {
        let map_carriers = carriers.get(&map_id).unwrap_or(&no_carriers);
        let framed_here = effect.framed_map_ids.binary_search(&map_id).is_ok();
        let remote_online: BTreeSet<PlayerId> = global
            .maps()
            .get(map_id)
            .map(|data| {
                data.carried_by
                    .iter()
                    .map(|h| h.player)
                    .filter(|&pid| {
                        !effect.island_players.contains_key(&pid) && global.is_online(pid)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(data) = global.maps_mut().get_mut(map_id) else {
            continue;
        };
        if map_carriers.is_empty() && framed_here {
            data.carried_by.retain(|h| {
                effect.island_players.contains_key(&h.player) || remote_online.contains(&h.player)
            });
            for name in effect.island_players.values() {
                data.remove_decoration(name);
            }
        } else {
            let mut removed_local = Vec::new();
            data.carried_by.retain(|h| {
                if effect.island_players.contains_key(&h.player) {
                    if map_carriers.contains(&h.player) {
                        true
                    } else {
                        removed_local.push(h.player);
                        false
                    }
                } else {
                    remote_online.contains(&h.player)
                }
            });
            for pid in removed_local {
                if let Some(name) = effect.island_players.get(&pid) {
                    data.remove_decoration(name);
                }
            }
        }
    }

    // 4. 给本岛每名持有地图的玩家取一份脏补丁 / 标记包并发出（`ServerPlayer.synchronizeSpecialItemUpdates`）。
    let mut targets: BTreeSet<(PlayerId, i32)> = BTreeSet::new();
    for p in &effect.player_ticks {
        for &map_id in &p.maps {
            targets.insert((p.id, map_id));
        }
    }
    let mut outgoing = Vec::new();
    for (player, map_id) in targets {
        if let Some(data) = global.maps_mut().get_mut(map_id)
            && let Some(update) = data.get_update_packet(map_id, player)
        {
            outgoing.push((player, update));
        }
    }
    for (player, update) in &outgoing {
        let packet = update.as_packet();
        region.links.send(*player, &packet);
    }
    global.publish(region);
}

/// [`apply_map_tick`] 第 3 步真的会改动的地图，升序。
///
/// 挂在本岛展示框里、本岛没人拿着的图：看墙的人都留着，要做的只有去掉离线的人和本岛玩家的
/// 标记。后者会把所有持有者的标记弄脏，所以有人的标记还不脏时也要做。每刻都要看一遍全服的
/// 地图，画墙时每张图上登记的又都是同一批人，所以和上一张图的名单相同时不再逐个查。
///
/// The maps step 3 of [`apply_map_tick`] really changes, ascending.
///
/// On maps in this island's frames that nobody here carries the watchers
/// stay; all there is to do is dropping offline holders and this island's
/// player markers. The latter marks every holder's markers dirty, so it is
/// also due while some holder's are clean. All maps are looked at every tick
/// and on a map wall they all list the same people, so a list equal to the
/// previous map's is not looked up again.
fn maps_to_clean(
    global: &Global,
    effect: &MapTickEffect,
    carriers: &BTreeMap<i32, BTreeSet<PlayerId>>,
) -> Vec<i32> {
    let names: HashSet<&str> = effect.island_players.values().map(String::as_str).collect();
    let mut framed = effect.framed_map_ids.iter().copied().peekable();
    // 上一份查过、没有离线的人的名单，和里面有没有本岛玩家。
    // The last list looked up without an offline holder, and whether it has local players.
    let mut known: Option<(&[HoldingPlayer], bool)> = None;
    let mut to_clean = Vec::new();
    for (&map_id, data) in &global.maps().maps {
        while framed.next_if(|&id| id < map_id).is_some() {}
        let framed_here = framed.next_if_eq(&map_id).is_some();
        let map_carriers = carriers.get(&map_id);
        let offline = |h: &HoldingPlayer| {
            !effect.island_players.contains_key(&h.player) && !global.is_online(h.player)
        };
        let changes = if framed_here && map_carriers.is_none() {
            let has_local = match known {
                Some((list, has_local))
                    if list.len() == data.carried_by.len()
                        && list
                            .iter()
                            .zip(&data.carried_by)
                            .all(|(a, b)| a.player == b.player) =>
                {
                    Some(has_local)
                }
                _ if data.carried_by.iter().any(offline) => None,
                _ => {
                    let has_local = data
                        .carried_by
                        .iter()
                        .any(|h| effect.island_players.contains_key(&h.player));
                    known = Some((&data.carried_by, has_local));
                    Some(has_local)
                }
            };
            has_local.is_none_or(|has_local| {
                has_local && data.carried_by.iter().any(|h| !h.dirty_decorations)
            }) || data
                .decorations
                .iter()
                .any(|(key, _)| names.contains(key.as_str()))
        } else {
            data.carried_by.iter().any(|h| {
                if effect.island_players.contains_key(&h.player) {
                    !map_carriers.is_some_and(|c| c.contains(&h.player))
                } else {
                    !global.is_online(h.player)
                }
            })
        };
        if changes {
            to_clean.push(map_id);
        }
    }
    to_clean
}

fn get<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn get_int(tag: &Tag, key: &str) -> Option<i32> {
    match get(tag, key) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

fn get_string<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
    match get(tag, key) {
        Some(Tag::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn get_block_pos(tag: &Tag, key: &str) -> Option<BlockPos> {
    match get(tag, key) {
        Some(Tag::IntArray(coords)) if coords.len() == 3 => {
            Some(BlockPos::new(coords[0], coords[1], coords[2]))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_fresh_snaps_center_to_official_scale_grid() {
        // scale 0: size = 128; x in [-64, 63] -> grid 0 -> center 0
        let d0 = MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld");
        assert_eq!((d0.center_x, d0.center_z), (0, 0));

        let d0_edge =
            MapItemSavedData::create_fresh(63.0, -64.0, 0, true, false, "minecraft:overworld");
        assert_eq!((d0_edge.center_x, d0_edge.center_z), (0, 0));

        let d0_next =
            MapItemSavedData::create_fresh(64.0, -65.0, 0, true, false, "minecraft:overworld");
        assert_eq!((d0_next.center_x, d0_next.center_z), (128, -128));

        // scale 1: size = 256; x = 0 -> grid 0 -> center 64
        let d1 = MapItemSavedData::create_fresh(0.0, 0.0, 1, true, false, "minecraft:overworld");
        assert_eq!((d1.center_x, d1.center_z), (64, 64));

        // scale 4: size = 2048; x = 0 -> grid 0 -> center 960
        let d4 = MapItemSavedData::create_fresh(0.0, 0.0, 4, true, false, "minecraft:overworld");
        assert_eq!((d4.center_x, d4.center_z), (960, 960));
    }

    #[test]
    fn pending_crafter_maps_can_be_scaled_again_before_handback() {
        use mc_bamboo_blocks::Level;
        let mut region = Region::new(2, 20, false);
        let store = Arc::make_mut(&mut region.global.maps);
        let source = store.next_map_id();
        let data =
            MapItemSavedData::create_fresh(-129., 383., 0, true, false, "minecraft:overworld");
        store.insert(source, data.clone());
        let mut stack = make_filled_map(source);
        let (mut level, _) = region.block_level();
        for expected_scale in 1..=2 {
            let mut patch = ComponentPatch::from_opaque(&stack).unwrap();
            patch.put(
                kinds::MAP_POST_PROCESSING,
                PatchEntry::Set(ComponentValue::MapPostProcessing(1)),
            );
            (stack.added, stack.removed) = patch.to_opaque();
            level.process_crafted_map(&mut stack);
            let id = stack_map_id(&stack).unwrap();
            assert_eq!(id, i32::from(expected_scale));
            assert_eq!(level.map_scale(id), Some(expected_scale));
        }
        assert_eq!(
            region.crafted_maps[1].1.to_tag(),
            data.scaled().scaled().to_tag()
        );
        assert_eq!(region.global.maps.index.last_map_id(), 2);
        assert!(region.global.maps.get(2).is_none());
    }

    #[test]
    fn map_index_starts_at_zero_and_round_trips() {
        let idx = MapIndex::default();
        assert_eq!(idx.last_map_id(), -1);
        assert_eq!(idx.next_map_id(), 0);
        assert_eq!(idx.next_map_id(), 1);
        let tag = idx.to_tag();
        let restored = MapIndex::from_tag(&tag);
        assert_eq!(restored.last_map_id(), 1);
    }

    #[test]
    fn map_data_round_trips_colors_banners_and_frames() {
        let mut data =
            MapItemSavedData::create_fresh(100.0, -200.0, 2, true, true, "minecraft:overworld");
        data.set_color(10, 20, packed_color(map_color::WATER, Brightness::High));
        data.set_color(127, 127, packed_color(map_color::STONE, Brightness::Low));
        let banner = MapBanner {
            pos: BlockPos::new(100, 64, -200),
            color: 14, // red
            name: Some(Component::text("Base")),
        };
        data.banner_markers.insert(banner.id(), banner.clone());
        let frame = MapFrame {
            pos: BlockPos::new(110, 65, -190),
            rotation: 90,
            entity_id: 42,
        };
        data.frame_markers.insert(frame.id(), frame.clone());

        let locked = data.locked();
        assert!(locked.locked);
        assert_eq!(locked.colors[10 + 20 * 128], data.colors[10 + 20 * 128]);
        assert!(locked.frame_markers.is_empty());

        let tag = data.to_tag();
        let restored = MapItemSavedData::from_tag(&tag).expect("decode map data");
        assert_eq!(restored.dimension, "minecraft:overworld");
        assert_eq!(restored.center_x, data.center_x);
        assert_eq!(restored.center_z, data.center_z);
        assert_eq!(restored.scale, 2);
        assert!(restored.tracking_position);
        assert!(restored.unlimited_tracking);
        assert!(!restored.locked);
        assert_eq!(restored.colors, data.colors);
        assert_eq!(restored.banner_markers.len(), 1);
        assert_eq!(restored.frame_markers.len(), 1);
        assert_eq!(restored.decorations.len(), 2);
        assert_eq!(restored.tracked_decoration_count, 2);
    }

    #[test]
    fn holding_player_batches_dirty_rect_and_throttles_decorations() {
        let mut data =
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld");
        let p = PlayerId(1);
        data.ensure_holding_player(p);
        // 首次调用发全图 128x128 与初始标记（tick=0, 0 % 5 == 0）。
        let first = data.get_update_packet(0, p).expect("initial packet");
        let patch = first.color_patch.expect("initial patch");
        assert_eq!(
            (patch.start_x, patch.start_y, patch.width, patch.height),
            (0, 0, 128, 128)
        );
        assert!(first.decorations.is_some());
        // 没改动时不再发包。
        assert!(data.get_update_packet(0, p).is_none());
        // 改两个像素，补丁应精确包住这两个像素的最小外接矩形。
        data.update_color(5, 10, 44);
        data.update_color(8, 12, 48);
        let second = data.get_update_packet(0, p).expect("color patch");
        let patch = second.color_patch.expect("dirty rect");
        assert_eq!(
            (patch.start_x, patch.start_y, patch.width, patch.height),
            (5, 10, 4, 3)
        );
        assert!(second.decorations.is_none());
        assert_eq!(patch.colors[0], 44);
        assert_eq!(patch.colors[3 + 2 * 4], 48);
        // 标记脏后 tick=1..=4 节流不发，tick=5 才发。
        data.add_decoration(
            decoration_type::PLAYER,
            None,
            "Alex".into(),
            0.0,
            0.0,
            0.0,
            None,
        );
        for _ in 1..5 {
            assert!(data.get_update_packet(0, p).is_none());
        }
        let dec_pkt = data.get_update_packet(0, p).expect("decorations on tick 5");
        assert!(dec_pkt.color_patch.is_none());
        assert_eq!(dec_pkt.decorations.unwrap().len(), 1);
    }

    #[test]
    fn use_empty_map_survival_single_multi_and_creative() {
        use std::sync::{Arc, Mutex};

        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::{items, packets::play::clientbound};
        use mc_bamboo_protocol::{
            codec::Reader,
            frame::{MAX_FRAME_LEN, find_frame},
            packet::play::ClientInformation,
        };
        use uuid::Uuid;

        use crate::{inbound::PlayerSink, outgoing::Outgoing, player::Player};

        #[derive(Default, Clone)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl PlayerSink for Sink {
            fn send(&mut self, frames: Outgoing) -> bool {
                self.0.lock().unwrap().extend(frames.to_raw_bytes());
                true
            }
            fn close(&mut self) {}
        }

        let mut region = crate::region::Region::new(2, 20, false);
        let p_id = PlayerId(1);
        let player = Player::new(
            p_id,
            Uuid::from_u128(1),
            "Alex".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(10.5, 64.0, -20.5),
        );
        region.insert_player(player);
        let sink = Sink::default();
        region.links.add(p_id, Box::new(sink.clone()));

        // 1. 生存手里只有 1 张空地图 → 原槽位变成 filled_map(id=0)，记录统计并播放音效。
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = ItemStack::new(items::MAP, 1);
        assert!(use_empty_map(&mut region, None, p_id, Hand::Main));
        region.links.flush();
        let held = &region.players[&p_id].inventory.slots[36];
        assert_eq!(held.item, items::FILLED_MAP);
        assert_eq!(held.count, 1);
        assert_eq!(stack_map_id(held), Some(0));
        assert_eq!(region.global.maps.index.last_map_id(), 0);
        let data0 = region.global.maps.get(0).expect("map 0 created");
        assert_eq!((data0.center_x, data0.center_z, data0.scale), (0, 0, 0));
        assert!(data0.tracking_position);
        assert!(!data0.unlimited_tracking);
        let dirty_stats = region
            .players
            .get_mut(&p_id)
            .unwrap()
            .item_use_stats
            .take_dirty();
        assert_eq!(dirty_stats, vec![(items::MAP, 1)]);

        let raw = std::mem::take(&mut *sink.0.lock().unwrap());
        let mut rest = raw.as_slice();
        let mut saw_sound = false;
        while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).unwrap() {
            let end = bounds.header_len + bounds.payload_len;
            let mut r = Reader::new(&rest[bounds.header_len..end]);
            let kind = r.varint().unwrap();
            if kind == clientbound::SOUND_ENTITY {
                assert_eq!(
                    r.varint().unwrap(),
                    1 + i32::from(sounds::sound_event(
                        "minecraft:ui.cartography_table.take_result"
                    ))
                );
                assert_eq!(r.varint().unwrap(), i32::from(sounds::PLAYERS.id()));
                assert_eq!(r.varint().unwrap(), p_id.0);
                assert!(!saw_sound);
                saw_sound = true;
            }
            assert_ne!(kind, clientbound::SOUND);
            rest = &rest[end..];
        }
        assert!(saw_sound, "should play cartography take_result sound");

        // 2. 生存手里有 3 张空地图 → 扣 1 张剩 2 张，新地图（id=1）放进背包空位。
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = ItemStack::new(items::MAP, 3);
        assert!(use_empty_map(&mut region, None, p_id, Hand::Main));
        assert_eq!(region.players[&p_id].inventory.slots[36].item, items::MAP);
        assert_eq!(region.players[&p_id].inventory.slots[36].count, 2);
        let found = region.players[&p_id]
            .inventory
            .slots
            .iter()
            .find(|s| s.item == items::FILLED_MAP && stack_map_id(s) == Some(1));
        assert!(
            found.is_some(),
            "filled map id=1 should be added to inventory"
        );

        // 3. 创造模式 → 不扣空地图，仍创建新地图（id=2）并放入背包。
        region.players.get_mut(&p_id).unwrap().game_mode = GameMode::Creative;
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = ItemStack::new(items::MAP, 1);
        assert!(use_empty_map(&mut region, None, p_id, Hand::Main));
        assert_eq!(region.players[&p_id].inventory.slots[36].item, items::MAP);
        assert_eq!(region.players[&p_id].inventory.slots[36].count, 1);
        let found2 = region.players[&p_id]
            .inventory
            .slots
            .iter()
            .find(|s| s.item == items::FILLED_MAP && stack_map_id(s) == Some(2));
        assert!(
            found2.is_some(),
            "creative should keep empty map and add filled map"
        );
    }

    #[test]
    fn update_colors_samples_terrain_slopes_water_depth_and_fluids() {
        use mc_bamboo_blocks::{
            BlockState,
            state::{SLAB_TYPE, SlabType, WATERLOGGED},
        };

        // 构造平坦草地测试区 + 斜坡 + 浅水/深水 + 含水半砖。
        let mut chunks = ChunkStore::flat();
        // 在 (0..=3, *, -2..=4) 铺平到 y=64 石头。
        for bx in 0..=3 {
            for bz in -2..=4 {
                chunks.set_block(BlockPos::new(bx, 64, bz), blocks::STONE);
            }
        }
        // 上坡：(0, 65..=66, 1) 石头。
        chunks.set_block(BlockPos::new(0, 65, 1), blocks::STONE);
        chunks.set_block(BlockPos::new(0, 66, 1), blocks::STONE);

        // 浅水：(1, 64, 1) 1 格水 → waterDepth = 1 → d = 0.1 + ((x+z)&1)*0.2 < 0.5 → High。
        chunks.set_block(BlockPos::new(1, 64, 1), blocks::WATER);
        // 深水：(2, 54..=64, 1) 11 格水 → waterDepth = 11 → d >= 1.1 > 0.9 → Low。
        for y in 54..=64 {
            chunks.set_block(BlockPos::new(2, y, 1), blocks::WATER);
        }
        // 含水半砖（顶面不完整支撑面）：(3, 64, 1) 用下置含水石半砖，地图应按水着色。
        let waterlogged_slab = BlockState(blocks::STONE_SLAB)
            .with(SLAB_TYPE, SlabType::Bottom)
            .with(WATERLOGGED, true)
            .0;
        chunks.set_block(BlockPos::new(3, 64, 1), waterlogged_slab);

        let mut data =
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld");
        let p = PlayerId(1);
        // 跑 16 次覆盖全部 `(x & 15)` 列。
        for _ in 0..16 {
            update_colors(&mut data, p, 0.5, 0.5, "minecraft:overworld", &chunks);
        }

        // pixel = world + 64
        let px = |wx: i32| (wx + 64) as usize;
        let pz = |wz: i32| (wz + 64) as usize;
        let color_at = |wx: i32, wz: i32| data.colors[px(wx) + pz(wz) * 128];

        // (0, 0): 平坦石头（z=-1 也是 y=64）→ STONE + Normal。
        assert_eq!(
            color_at(0, 0),
            packed_color(map_color::STONE, Brightness::Normal)
        );
        // (0, 1): 上坡 +2 格 → d = 2*4/5 + 0.2 = 1.8 > 0.6 → STONE + High。
        assert_eq!(
            color_at(0, 1),
            packed_color(map_color::STONE, Brightness::High)
        );
        // (0, 2): 下坡 -2 格 → d = -2*4/5 - 0.2 = -1.8 < -0.6 → STONE + Low。
        assert_eq!(
            color_at(0, 2),
            packed_color(map_color::STONE, Brightness::Low)
        );
        // (1, 1): 浅水 → WATER + High。
        assert_eq!(
            color_at(1, 1),
            packed_color(map_color::WATER, Brightness::High)
        );
        // (2, 1): 深水 → WATER + Low。
        assert_eq!(
            color_at(2, 1),
            packed_color(map_color::WATER, Brightness::Low)
        );
        // (3, 1): 含水下置石半砖 → getCorrectStateForFluidBlock 返回水 → WATER + High。
        assert_eq!(
            color_at(3, 1),
            packed_color(map_color::WATER, Brightness::High)
        );
    }

    fn tick_local(region: &mut Region) {
        let mut global = Global::default();
        global.set_maps((*region.global.maps).clone());
        let mut port = GlobalPort::Direct(&mut global);
        tick(&mut port, region);
        region.global.maps = Arc::new(global.maps().clone());
    }

    #[test]
    fn tick_syncs_held_map_full_patch_marker_and_cleans_up_on_drop() {
        use std::sync::{Arc, Mutex};

        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::{items, packets::play::clientbound};
        use mc_bamboo_protocol::{
            codec::Reader,
            frame::{MAX_FRAME_LEN, find_frame},
            packet::play::ClientInformation,
        };
        use uuid::Uuid;

        use crate::{inbound::PlayerSink, outgoing::Outgoing, player::Player};

        #[derive(Default, Clone)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl PlayerSink for Sink {
            fn send(&mut self, frames: Outgoing) -> bool {
                self.0.lock().unwrap().extend(frames.to_raw_bytes());
                true
            }
            fn close(&mut self) {}
        }

        #[derive(Debug, PartialEq, Eq)]
        struct Decoded {
            map_id: i32,
            scale: i8,
            locked: bool,
            decorations: i32,
            patch_width: u8,
        }

        fn decode(raw: &[u8]) -> Vec<Decoded> {
            let mut out = Vec::new();
            let mut rest = raw;
            while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).unwrap() {
                let end = bounds.header_len + bounds.payload_len;
                let mut r = Reader::new(&rest[bounds.header_len..end]);
                if r.varint().unwrap() == clientbound::MAP_ITEM_DATA {
                    let map_id = r.varint().unwrap();
                    let scale = r.i8().unwrap();
                    let locked = r.bool().unwrap();
                    let decorations = if r.bool().unwrap() {
                        let count = r.varint().unwrap();
                        for _ in 0..count {
                            let _kind = r.varint().unwrap();
                            let _x = r.i8().unwrap();
                            let _y = r.i8().unwrap();
                            let _rot = r.i8().unwrap();
                            assert!(!r.bool().unwrap(), "markers have no name component");
                        }
                        count
                    } else {
                        0
                    };
                    let patch_width = r.u8().unwrap();
                    if patch_width > 0 {
                        let _height = r.u8().unwrap();
                        let _start_x = r.u8().unwrap();
                        let _start_y = r.u8().unwrap();
                        let len = r.varint().unwrap();
                        let _ = r.bytes(len.max(0) as usize).unwrap();
                    }
                    out.push(Decoded {
                        map_id,
                        scale,
                        locked,
                        decorations,
                        patch_width,
                    });
                }
                rest = &rest[end..];
            }
            out
        }

        let mut region = crate::region::Region::new(2, 20, false);
        let p_id = PlayerId(1);
        let player = Player::new(
            p_id,
            Uuid::from_u128(1),
            "Alex".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let sink = Sink::default();
        region.links.add(p_id, Box::new(sink.clone()));
        Arc::make_mut(&mut region.global.maps).insert(
            0,
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld"),
        );
        // 主手（选中格 36）放一张带 map_id=0 的已填充地图。
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = make_filled_map(0);

        tick_local(&mut region);
        region.links.flush();
        let first = decode(&std::mem::take(&mut *sink.0.lock().unwrap()));
        assert_eq!(
            first,
            vec![Decoded {
                map_id: 0,
                scale: 0,
                locked: false,
                decorations: 1,
                patch_width: 128,
            }],
            "first tick sends a full 128-wide patch and the player marker"
        );
        // 玩家标记已加入地图数据。
        assert_eq!(region.global.maps.get(0).unwrap().decorations().count(), 1);

        // 地图被拿走：不再发包，玩家标记与持有者都被清掉。
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = ItemStack::empty();
        tick_local(&mut region);
        region.links.flush();
        assert!(decode(&std::mem::take(&mut *sink.0.lock().unwrap())).is_empty());
        assert_eq!(region.global.maps.get(0).unwrap().decorations().count(), 0);
        assert!(region.global.maps.get(0).unwrap().carried_by.is_empty());

        // 空地图（无 map_id）不会触发任何同步。
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = ItemStack::new(items::MAP, 1);
        tick_local(&mut region);
        region.links.flush();
        assert!(decode(&std::mem::take(&mut *sink.0.lock().unwrap())).is_empty());
    }

    #[test]
    fn tick_broadcasts_framed_map_marker_on_the_ten_tick_cadence() {
        use std::sync::{Arc, Mutex};

        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        use mc_bamboo_core::{Direction, Vec3};
        use mc_bamboo_data::packets::play::clientbound;
        use mc_bamboo_protocol::{
            codec::Reader,
            frame::{MAX_FRAME_LEN, find_frame},
            packet::play::ClientInformation,
        };
        use uuid::Uuid;

        use crate::{inbound::PlayerSink, outgoing::Outgoing, player::Player};

        #[derive(Default, Clone)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl PlayerSink for Sink {
            fn send(&mut self, frames: Outgoing) -> bool {
                self.0.lock().unwrap().extend(frames.to_raw_bytes());
                true
            }
            fn close(&mut self) {}
        }

        let mut region = crate::region::Region::new(2, 20, false);
        // 故意选一个不是 10 的倍数的 game_time，验证展示框按自身 `ServerEntity.tickCount`
        // （从 0 开始，每 10 刻一次）而不是 `game_time % 10` 广播。
        region.start_clock(crate::global::GameTime(7));
        let p_id = PlayerId(1);
        let player = Player::new(
            p_id,
            Uuid::from_u128(1),
            "Alex".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let sink = Sink::default();
        region.links.add(p_id, Box::new(sink.clone()));
        Arc::make_mut(&mut region.global.maps).insert(
            0,
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld"),
        );

        // 一个装着带 map_id=0 地图的物品展示框，玩家手里没有地图。
        let mut frame = Entity::item_frame(BlockPos::new(0, 64, 0), Direction::South, false);
        if let EntityKind::ItemFrame(f) = &mut frame.kind {
            f.item = make_filled_map(0);
        }
        region.entities.spawn(frame);

        let drain_map_packets = |sink: &Sink| -> Vec<(usize, u8)> {
            let raw = std::mem::take(&mut *sink.0.lock().unwrap());
            let mut rest = raw.as_slice();
            let mut out = Vec::new();
            while let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).unwrap() {
                let end = bounds.header_len + bounds.payload_len;
                let mut r = Reader::new(&rest[bounds.header_len..end]);
                if r.varint().unwrap() == clientbound::MAP_ITEM_DATA {
                    let _map_id = r.varint().unwrap();
                    let _scale = r.i8().unwrap();
                    let _locked = r.bool().unwrap();
                    let mut frame_markers = 0usize;
                    if r.bool().unwrap() {
                        let count = r.varint().unwrap();
                        for _ in 0..count {
                            let kind = r.varint().unwrap();
                            let _x = r.i8().unwrap();
                            let _y = r.i8().unwrap();
                            let _rot = r.i8().unwrap();
                            assert!(!r.bool().unwrap());
                            if kind == decoration_type::FRAME {
                                frame_markers += 1;
                            }
                        }
                    }
                    let patch_width = r.u8().unwrap();
                    out.push((frame_markers, patch_width));
                }
                rest = &rest[end..];
            }
            out
        };

        // 第 0 刻（ServerEntity.tickCount == 0，即使 game_time == 7）：立刻广播全图 + 展示框标记。
        tick_local(&mut region);
        crate::entity_tracking::sync(&mut region);
        region.links.flush();
        assert_eq!(drain_map_packets(&sink), vec![(1, 128)]);
        assert_eq!(region.global.maps.get(0).unwrap().frame_markers().len(), 1);

        // 第 1..=9 刻（包括 game_time == 10）：即使地图颜色变脏，展示框也还没到第 10 刻，不发包。
        Arc::make_mut(&mut region.global.maps)
            .get_mut(0)
            .unwrap()
            .update_color(1, 1, 44);
        for _ in 1..10 {
            region.tick = region.tick.plus(1);
            tick_local(&mut region);
            crate::entity_tracking::sync(&mut region);
            region.links.flush();
            assert!(
                drain_map_packets(&sink).is_empty(),
                "item frame must wait until its own ServerEntity.tickCount % 10 == 0"
            );
        }

        // 第 10 刻（ServerEntity.tickCount == 10，game_time == 17）：发出 1×1 增量补丁，而非重发 128×128。
        region.tick = region.tick.plus(1);
        tick_local(&mut region);
        crate::entity_tracking::sync(&mut region);
        region.links.flush();
        assert_eq!(drain_map_packets(&sink), vec![(0, 1)]);
    }

    #[test]
    fn locked_map_skips_color_sampling_during_tick() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::ClientInformation;
        use uuid::Uuid;

        use crate::player::Player;

        let mut region = crate::region::Region::new(2, 20, false);
        let p_id = PlayerId(1);
        let player = Player::new(
            p_id,
            Uuid::from_u128(1),
            "Alex".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        let locked =
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld")
                .locked();
        Arc::make_mut(&mut region.global.maps).insert(0, locked);
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = make_filled_map(0);

        for _ in 0..16 {
            tick_local(&mut region);
        }
        assert!(
            region
                .global
                .maps
                .get(0)
                .unwrap()
                .colors
                .iter()
                .all(|&b| b == 0),
            "locked map must not update colors while held"
        );
    }

    #[test]
    fn toggle_banner_use_on_and_check_banners_on_break_or_replace() {
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::packet::play::ClientInformation;
        use uuid::Uuid;

        use crate::{interaction::UseItemOn, player::Player};

        let mut region = crate::region::Region::new(2, 20, false);
        let p_id = PlayerId(1);
        let player = Player::new(
            p_id,
            Uuid::from_u128(1),
            "Alex".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        Arc::make_mut(&mut region.global.maps).insert(
            0,
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld"),
        );
        region.players.get_mut(&p_id).unwrap().inventory.slots[36] = make_filled_map(0);

        // 放一面带自定义名的红色站立旗帜，右键地图加上旗帜标记。
        let banner_pos = BlockPos::new(2, 64, 1);
        region.chunks.set_block(banner_pos, blocks::RED_BANNER);
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::CUSTOM_NAME,
            PatchEntry::Set(ComponentValue::CustomName(Component::text("Outpost"))),
        );
        region.block_items.insert(banner_pos, patch);

        let click_banner = UseItemOn {
            hand: Hand::Main,
            pos: banner_pos,
            face: Direction::Up,
            cursor: (0.5, 0.5, 0.5),
            inside: false,
            sequence: 1,
        };
        crate::interaction::on_use_item_on(&mut region, p_id, click_banner);
        {
            let data = region.global.maps.get(0).unwrap();
            assert_eq!(data.banner_markers().len(), 1);
            let stored = data.banner_markers().values().next().unwrap();
            assert_eq!(stored.pos, banner_pos);
            assert_eq!(stored.color, 14); // red
            assert_eq!(stored.name, Some(Component::text("Outpost")));
            let dec = data.decorations().next().unwrap();
            assert_eq!(dec.kind, decoration_type::BANNER_WHITE + 14);
            // toggleBanner 用 pos + 0.5: (2.5 - 0)*2 + 0.5 = 5.5 -> 5; (1.5 - 0)*2 + 0.5 = 3.5 -> 3
            assert_eq!((dec.x, dec.y, dec.rot), (5, 3, 8));
            assert_eq!(dec.name, Some(Component::text("Outpost")));
        }

        // 再右键同一面旗帜 → 取消标记。
        crate::interaction::on_use_item_on(
            &mut region,
            p_id,
            UseItemOn {
                sequence: 2,
                ..click_banner
            },
        );
        assert!(
            region
                .global
                .maps
                .get(0)
                .unwrap()
                .banner_markers()
                .is_empty()
        );
        assert_eq!(region.global.maps.get(0).unwrap().decorations().count(), 0);

        // 第三次右键重新加上，再换成蓝色墙旗帜 → 跑 16 刻采样后 checkBanners 必须清掉旧红旗标记。
        crate::interaction::on_use_item_on(
            &mut region,
            p_id,
            UseItemOn {
                sequence: 3,
                ..click_banner
            },
        );
        assert_eq!(region.global.maps.get(0).unwrap().banner_markers().len(), 1);
        region
            .chunks
            .set_block(banner_pos, blocks::BLUE_WALL_BANNER);
        for _ in 0..16 {
            tick_local(&mut region);
        }
        assert!(
            region
                .global
                .maps
                .get(0)
                .unwrap()
                .banner_markers()
                .is_empty(),
            "replacing banner color must trigger checkBanners removal"
        );

        // 对蓝色墙旗帜右键可重新登记（验证墙旗帜颜色提取），打掉后 checkBanners 再次移除。
        crate::interaction::on_use_item_on(
            &mut region,
            p_id,
            UseItemOn {
                sequence: 4,
                ..click_banner
            },
        );
        let stored_blue = region
            .global
            .maps
            .get(0)
            .unwrap()
            .banner_markers()
            .values()
            .next()
            .unwrap();
        assert_eq!(stored_blue.color, 11); // blue
        region.chunks.set_block(banner_pos, blocks::AIR);
        region.block_items.remove(&banner_pos);
        for _ in 0..16 {
            tick_local(&mut region);
        }
        assert!(
            region
                .global
                .maps
                .get(0)
                .unwrap()
                .banner_markers()
                .is_empty(),
            "breaking banner must trigger checkBanners removal"
        );
    }

    #[test]
    fn toggle_banner_checks_bounds_tracked_limit_and_allows_locked_maps() {
        let mut data =
            MapItemSavedData::create_fresh(0.0, 0.0, 0, true, false, "minecraft:overworld");
        // 越界位置（rel_x = 63.5 > 63.0）拒绝。
        let outside = BlockPos::new(63, 64, 0);
        assert!(!data.toggle_banner(
            outside,
            Some(MapBanner {
                pos: outside,
                color: 0,
                name: None,
            }),
            None,
        ));
        // 边界内（rel_x = -63.0 和 rel_x = 62.5）接受；空旗帜拒绝。
        let inside = BlockPos::new(62, 64, 0);
        assert!(!data.toggle_banner(inside, None, None));
        assert!(data.toggle_banner(
            inside,
            Some(MapBanner {
                pos: inside,
                color: 0,
                name: None,
            }),
            None,
        ));
        // 锁定地图仍允许切换旗帜（26.3 字节码 toggleBanner 不检查 locked）。
        let mut locked = data.locked();
        assert!(locked.toggle_banner(
            inside,
            Some(MapBanner {
                pos: inside,
                color: 0,
                name: None,
            }),
            None,
        ));
        assert!(locked.banner_markers().is_empty());

        // trackedDecorationCount > 256 时拒绝新增，但仍允许取消已有标记。
        data.tracked_decoration_count = TRACKED_DECORATION_LIMIT + 1;
        let other = BlockPos::new(1, 64, 1);
        assert!(!data.toggle_banner(
            other,
            Some(MapBanner {
                pos: other,
                color: 1,
                name: None,
            }),
            None,
        ));
        assert!(data.toggle_banner(
            inside,
            Some(MapBanner {
                pos: inside,
                color: 0,
                name: None,
            }),
            None,
        ));
    }
}
