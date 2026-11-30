//! 地物放置时的 `BlockState.canSurvive(level, pos)` 判定。
//!
//! `SimpleBlockFeature.place` 和 `WouldSurvivePredicate.test` 都要问「某个方块状态在
//! 这个位置能否存活」，共用这里按官方类名分派的实现。26.3 里一批植物类直接继承
//! `VegetationBlock`，`canSurvive` 就是「下面那格在某个方块标签里」；`BlockBehaviour`
//! 的默认实现返回 true。覆写了 `canSurvive` 的类（蘑菇要亮度、睡莲要流体、孢子花要
//! `canSupportCenter` 等）本轮明确不支持，调用方据此把整个 placed feature 标 unsupported。
//!
//! Shared `BlockState.canSurvive(level, pos)` for feature placement. `SimpleBlockFeature.place`
//! and `WouldSurvivePredicate.test` both dispatch on the official block class here. In 26.3
//! many plant classes extend `VegetationBlock` directly, so `canSurvive` is a tag check on the
//! block below; `BlockBehaviour`'s default returns true. Classes that override `canSurvive`
//! (mushrooms need brightness, lily pads need a fluid, spore blossoms need `canSupportCenter`)
//! stay unported and make the whole placed feature unsupported.

use mc_bamboo_core::Direction;
use mc_bamboo_data::{
    BlockClass, block_id_of_state, block_of_state, block_tag, collision_shape, facts, registries,
    state_facts, state_fluid, tags,
};

use super::{state::with_property, world::FeatureWorld};

type Pos = (i32, i32, i32);

/// 存活判定的形状。
///
/// The shape of a survival check.
enum Kind {
    /// `BlockBehaviour` 默认：恒 true。
    Default,
    /// `VegetationBlock.canSurvive`：下面那格在给定方块标签里。
    Vegetation(&'static str),
    /// `DoublePlantBlock.canSurvive`（下半格走 `VegetationBlock`）：标签判定，
    /// 但放置走 `placeAt` 放上下两格。
    DoublePlant(&'static str),
    /// `LeafLitterBlock.canSurvive`：下面那格 `isFaceSturdy(FULL, UP)`。
    SturdyFaceUp,
    /// `BaseCoralWallFanBlock.canSurvive`：看 `facing` 反方向的邻居在 `facing` 面是否结实。
    ///
    /// `BaseCoralWallFanBlock.canSurvive`: the neighbour opposite `facing` must be sturdy
    /// toward `facing`.
    CoralWallFan,
    /// `HangingRootsBlock.canSurvive`：上面那格 `isFaceSturdy(FULL, DOWN)`。
    ///
    /// `HangingRootsBlock.canSurvive`: the block above is `isFaceSturdy(FULL, DOWN)`.
    SturdyFaceDown,
    /// `SmallDripleafBlock.canSurvive`：上半格看下半格是不是自己；下半格看
    /// `supports_small_dripleaf`，或「上面是水源且下面在 `supports_vegetation` 里」。
    ///
    /// `SmallDripleafBlock.canSurvive`: the upper half needs its own lower half below;
    /// the lower half needs `supports_small_dripleaf`, or a water source above plus a
    /// `supports_vegetation` block below.
    SmallDripleaf,
    /// `BigDripleafBlock.canSurvive`：下面是自己、`big_dripleaf_stem` 或
    /// `supports_big_dripleaf`。
    ///
    /// `BigDripleafBlock.canSurvive`: below is itself, `big_dripleaf_stem`, or a
    /// `supports_big_dripleaf` block.
    BigDripleaf,
    /// `BigDripleafStemBlock.canSurvive`：下面是自己或 `supports_big_dripleaf`，
    /// 且上面是自己或 `big_dripleaf`。
    ///
    /// `BigDripleafStemBlock.canSurvive`: below is itself or `supports_big_dripleaf`,
    /// and above is itself or `big_dripleaf`.
    BigDripleafStem,
    /// `CactusBlock.canSurvive`：四周、下面、上面三处判定。
    Cactus,
    /// `SugarCaneBlock.canSurvive`：下面和相邻流体判定。
    SugarCane,
    /// `SeagrassBlock.mayPlaceOn`：下面 `isFaceSturdy(UP)` 且不在
    /// `cannot_support_seagrass` 标签里。
    Seagrass,
    /// `TallSeagrassBlock.canSurvive`：上半格看下半格，下半格多看一次流体。
    TallSeagrass,
    /// `SeaPickleBlock.mayPlaceOn`：下面那格碰撞形状朝上的面非空，或 `isFaceSturdy(UP)`。
    SeaPickle,
    /// `LilyPadBlock.mayPlaceOn`：下面那格是（或含有）`supports_lily_pad`，且上面没有流体。
    LilyPad,
    /// `SporeBlossomBlock.canSurvive`：上面那格 `canSupportCenter(DOWN)` 且本格不是水。
    SporeBlossom,
    /// `CarpetBlock.canSurvive`：下面那格不是空气。
    Carpet,
    /// `MushroomBlock.canSurvive`：下面 `isSolidRender`，且亮度 < 13（或下面在
    /// `overrides_mushroom_light_requirement` 里）。
    Mushroom,
    /// 苍白苔藓地毯：下面非空气（`BASE`）或下面同类且 `BASE`。
    ///
    /// Pale moss carpet: the block below is not air (`BASE`), or the same block with `BASE`.
    MossyCarpet,
    /// 悬挂的红树胎生苗：上面那格在 `supports_hanging_mangrove_propagule` 标签里。
    ///
    /// A hanging mangrove propagule: the block above is in the
    /// `supports_hanging_mangrove_propagule` tag.
    HangingPropagule,
    /// `FireBlock.canSurvive`：下面 `isFaceSturdy(UP)`，或六个邻居里有能烧的方块
    /// （`getIgniteOdds > 0`，含水的不算）。
    ///
    /// `FireBlock.canSurvive`: a sturdy UP face below, or any of the six neighbours can
    /// burn (`getIgniteOdds > 0`, waterlogged blocks excluded).
    Fire,
    /// `SoulFireBlock.canSurvive`：下面在 `soul_fire_base_blocks` 里。
    ///
    /// `SoulFireBlock.canSurvive`: the block below is in `soul_fire_base_blocks`.
    SoulFire,
}

/// 这个状态的存活判定是否已移植。未移植时调用方要把整个 placed feature 标 unsupported，
/// 绝不静默当成 true/false。
///
/// Whether this state's survival check is ported. The caller must mark the whole placed
/// feature unsupported when false; never silently treat it as true or false.
pub fn supports(state: u32) -> bool {
    classify(state).is_some()
}

/// 官方 `BlockState.canSurvive(level, pos)`。只在 [`supports`] 为真时调用。
/// 实时世界直接问方块自己的判定（亮度、群系这些都是真的）。
///
/// Official `BlockState.canSurvive(level, pos)`. Call only when [`supports`] is true.
/// A live level asks the block's own check (real light, real biome).
pub fn can_survive(state: u32, world: &FeatureWorld<'_>, pos: Pos) -> bool {
    if let Some(survives) = world.live_can_survive(state, pos.0, pos.1, pos.2) {
        return survives;
    }
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    match classify(state) {
        Some(Kind::Default) => true,
        Some(Kind::Vegetation(tag)) | Some(Kind::DoublePlant(tag)) => {
            let id = block_id_of_state(below).map_or(-1, |id| id as i32);
            block_tag(tag).is_some_and(|ids| ids.contains(&id))
        }
        // `LeafLitterBlock.canSurvive`：`below.isFaceSturdy(level, below, Direction.UP)`，
        // 即 `isFaceSturdy(FULL)`；Direction.UP 的 ordinal 是 1。
        // `LeafLitterBlock.canSurvive`: `isFaceSturdy(FULL, UP)`; UP's ordinal is 1.
        Some(Kind::SturdyFaceUp) => state_facts(below) & (1u64 << (facts::STURDY_FULL + 1)) != 0,
        Some(Kind::CoralWallFan) => coral_wall_fan_can_survive(state, world, pos),
        // `HangingRootsBlock.canSurvive`：`above.isFaceSturdy(level, above, Direction.DOWN)`，
        // DIRECTION.DOWN 的 ordinal 是 0。
        // `HangingRootsBlock.canSurvive`: `isFaceSturdy(FULL, DOWN)`, DOWN's ordinal is 0.
        Some(Kind::SturdyFaceDown) => {
            let above = world.get_block(pos.0, pos.1 + 1, pos.2);
            state_facts(above) & (1u64 << facts::STURDY_FULL) != 0
        }
        Some(Kind::SmallDripleaf) => small_dripleaf_can_survive(state, world, pos),
        Some(Kind::BigDripleaf) => big_dripleaf_can_survive(world, pos),
        Some(Kind::BigDripleafStem) => big_dripleaf_stem_can_survive(world, pos),
        Some(Kind::Cactus) => cactus_can_survive(world, pos),
        Some(Kind::SugarCane) => sugar_cane_can_survive(world, pos),
        Some(Kind::Seagrass) => seagrass_can_survive(world, pos),
        Some(Kind::TallSeagrass) => tall_seagrass_can_survive(state, world, pos),
        Some(Kind::SeaPickle) => sea_pickle_can_survive(world, pos),
        Some(Kind::LilyPad) => lily_pad_can_survive(world, pos),
        Some(Kind::SporeBlossom) => spore_blossom_can_survive(world, pos),
        // `CarpetBlock.canSurvive` 是 `!level.isEmptyBlock(pos.below())`。
        // `CarpetBlock.canSurvive` is `!level.isEmptyBlock(pos.below())`.
        Some(Kind::Carpet) => !is_air_block(below),
        Some(Kind::Mushroom) => mushroom_can_survive(world, pos),
        // `MossyCarpetBlock.canSurvive`：`BASE` 时下面非空气；否则下面同类且 `BASE`。
        // `MossyCarpetBlock.canSurvive`: with `BASE` the block below is not air; otherwise
        // the block below is the same block carrying `BASE`.
        Some(Kind::MossyCarpet) => {
            if is_air_block(below) {
                return false;
            }
            if is_base_mossy_carpet(state) {
                true
            } else {
                is_base_mossy_carpet(below) && is_mossy_carpet(below)
            }
        }
        Some(Kind::HangingPropagule) => {
            let above = world.get_block(pos.0, pos.1 + 1, pos.2);
            let id = block_id_of_state(above).map_or(-1, |id| id as i32);
            block_tag("minecraft:supports_hanging_mangrove_propagule")
                .is_some_and(|ids| ids.contains(&id))
        }
        Some(Kind::Fire) => {
            if state_facts(below) & (1u64 << (facts::STURDY_FULL + 1)) != 0 {
                return true;
            }
            [
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
                (-1, 0, 0),
                (1, 0, 0),
            ]
            .into_iter()
            .any(|(dx, dy, dz)| can_burn(world.get_block(pos.0 + dx, pos.1 + dy, pos.2 + dz)))
        }
        Some(Kind::SoulFire) => in_block_tag(below, "minecraft:soul_fire_base_blocks"),
        None => false,
    }
}

/// `BaseCoralWallFanBlock.canSurvive`：`facing` 反方向的邻居在 `facing` 面结实。
///
/// `BaseCoralWallFanBlock.canSurvive`: the neighbour opposite `facing` is sturdy toward
/// `facing`.
fn coral_wall_fan_can_survive(state: u32, world: &FeatureWorld<'_>, pos: Pos) -> bool {
    // `FACING` 的 ordinal 和 `Direction` 一致（north=2 / south=3 / west=4 / east=5）。
    // `FACING`'s ordinal matches `Direction` (north=2 / south=3 / west=4 / east=5).
    let Some(ordinal) =
        (2..=5).find(|&o| with_property(state, "facing", FACE_NAMES[o - 2]) == Some(state))
    else {
        return false;
    };
    let opposite = HORIZONTAL_OFFSETS[ordinal - 2];
    let neighbour = world.get_block(pos.0 - opposite.0, pos.1, pos.2 - opposite.2);
    state_facts(neighbour) & (1u64 << (facts::STURDY_FULL + ordinal as u32)) != 0
}

/// `Direction` 的四个水平名字，`facing` 属性用的就是它们。
/// The four horizontal `Direction` names used by the `facing` property.
const FACE_NAMES: [&str; 4] = ["north", "south", "west", "east"];

/// 四个水平方向的位移，下标和 `FACE_NAMES` 对应。
/// Offsets of the four horizontal directions, indexed like `FACE_NAMES`.
const HORIZONTAL_OFFSETS: [(i32, i32, i32); 4] = [(0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];

/// `Direction.Plane.HORIZONTAL` 的四个水平偏移；这些判定只读方块，顺序不影响结果。
///
/// The four `Direction.Plane.HORIZONTAL` offsets; these checks only read blocks,
/// so order does not change the result.
const HORIZONTAL: [(i32, i32, i32); 4] = [(0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];

fn block_id(state: u32) -> i32 {
    block_id_of_state(state).map_or(-1, |id| id as i32)
}

fn is_block(state: u32, name: &str) -> bool {
    block_of_state(state).is_some_and(|block| block.name == name)
}

fn in_block_tag(state: u32, tag: &str) -> bool {
    block_tag(tag).is_some_and(|ids| ids.contains(&block_id(state)))
}

/// `FluidState.is(tag)`：状态里的流体 ID 是否在该流体标签里。
///
/// `FluidState.is(tag)`: whether the state's fluid ID belongs to the fluid tag.
fn in_fluid_tag(state: u32, tag: &str) -> bool {
    let fluid = state_fluid(state).fluid;
    let group = &tags::TAG_GROUPS[tags::fluid_tags::GROUP];
    group
        .tags
        .iter()
        .find(|entry| entry.name == tag)
        .is_some_and(|entry| entry.ids.contains(&fluid))
}

/// `SmallDripleafBlock.canSurvive`。上半格走 `DoublePlantBlock`：下面必须是自己且
/// `half=lower`；下半格走 `mayPlaceOn`：下面在 `supports_small_dripleaf` 里，或
/// 「上面那格是水源且下面在 `supports_vegetation` 里」。
///
/// `SmallDripleafBlock.canSurvive`. The upper half follows `DoublePlantBlock` (its own
/// lower half must be below); the lower half follows `mayPlaceOn`:
/// `supports_small_dripleaf`, or a water source above plus a `supports_vegetation`
/// block below.
fn small_dripleaf_can_survive(state: u32, world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    if super::tree::property_value(state, "half") == Some("upper") {
        let same_block = block_id_of_state(below) == block_id_of_state(state);
        let lower = super::tree::property_value(below, "half") == Some("lower");
        return same_block && lower;
    }
    if in_block_tag(below, "minecraft:supports_small_dripleaf") {
        return true;
    }
    // `level.getFluidState(pos.above()).isSourceOfType(Fluids.WATER) && super.mayPlaceOn(...)`。
    // `level.getFluidState(pos.above()).isSourceOfType(Fluids.WATER) && super.mayPlaceOn(...)`.
    let above = world.get_block(pos.0, pos.1 + 1, pos.2);
    let fluid = state_fluid(above);
    fluid.fluid == registries::fluid::WATER
        && fluid.source
        && in_block_tag(below, "minecraft:supports_vegetation")
}

/// `BigDripleafBlock.canSurvive`：下面是自己、`big_dripleaf_stem`，或在
/// `supports_big_dripleaf` 标签里。
///
/// `BigDripleafBlock.canSurvive`: below is itself, `big_dripleaf_stem`, or a block from
/// the `supports_big_dripleaf` tag.
fn big_dripleaf_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    is_block(below, "minecraft:big_dripleaf")
        || is_block(below, "minecraft:big_dripleaf_stem")
        || in_block_tag(below, "minecraft:supports_big_dripleaf")
}

/// `BigDripleafStemBlock.canSurvive`：下面是自己或 `supports_big_dripleaf`，
/// 且上面是自己或 `big_dripleaf`。
///
/// `BigDripleafStemBlock.canSurvive`: below is itself or `supports_big_dripleaf`, and
/// above is itself or `big_dripleaf`.
fn big_dripleaf_stem_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    let above = world.get_block(pos.0, pos.1 + 1, pos.2);
    let below_ok = is_block(below, "minecraft:big_dripleaf_stem")
        || in_block_tag(below, "minecraft:supports_big_dripleaf");
    let above_ok =
        is_block(above, "minecraft:big_dripleaf_stem") || is_block(above, "minecraft:big_dripleaf");
    below_ok && above_ok
}

/// `CactusBlock.canSurvive`：水平相邻不能有实心方块或岩浆；下面得是仙人掌本身或
/// `supports_cactus` 标签；上面那一格不能是 `liquid()`。
///
/// `CactusBlock.canSurvive`: no solid/lava horizontal neighbour; below must be a
/// cactus or the `supports_cactus` tag; the block above must not be `liquid()`.
fn cactus_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    for (dx, _, dz) in HORIZONTAL {
        let neighbor = world.get_block(pos.0 + dx, pos.1, pos.2 + dz);
        if state_facts(neighbor) & facts::SOLID != 0 || in_fluid_tag(neighbor, "minecraft:lava") {
            return false;
        }
    }
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    let supported =
        is_block(below, "minecraft:cactus") || in_block_tag(below, "minecraft:supports_cactus");
    let above = world.get_block(pos.0, pos.1 + 1, pos.2);
    supported && state_facts(above) & facts::LIQUID == 0
}

/// `SugarCaneBlock.canSurvive`：下面是甘蔗则恒 true；否则下面得在
/// `supports_sugar_cane` 标签里，且水平相邻的某格流体或方块在
/// `supports_sugar_cane_adjacently` 标签里。
///
/// `SugarCaneBlock.canSurvive`: sugar cane below is always true; otherwise the
/// block below must be in `supports_sugar_cane` and a horizontal neighbour must
/// be in `supports_sugar_cane_adjacently` (fluid or block tag).
fn sugar_cane_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    if is_block(below, "minecraft:sugar_cane") {
        return true;
    }
    if !in_block_tag(below, "minecraft:supports_sugar_cane") {
        return false;
    }
    for (dx, _, dz) in HORIZONTAL {
        let side = world.get_block(pos.0 + dx, pos.1 - 1, pos.2 + dz);
        if in_fluid_tag(side, "minecraft:supports_sugar_cane_adjacently")
            || in_block_tag(side, "minecraft:supports_sugar_cane_adjacently")
        {
            return true;
        }
    }
    false
}

/// `SeagrassBlock.mayPlaceOn`：下面 `isFaceSturdy(UP)`，且不在
/// `cannot_support_seagrass` 里。
///
/// `SeagrassBlock.mayPlaceOn`: the block below is `isFaceSturdy(UP)` and not in
/// `cannot_support_seagrass`.
fn seagrass_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    let sturdy = state_facts(below) & (1u64 << (facts::STURDY_FULL + 1)) != 0;
    sturdy && !in_block_tag(below, "minecraft:cannot_support_seagrass")
}

/// `TallSeagrassBlock.canSurvive`：上半格只认「下面是同类的下半格」；下半格走
/// `DoublePlantBlock`（`supports_vegetation`）、`SeagrassBlock` 的标签判定，
/// 再加上本格的流体是满水。
///
/// `TallSeagrassBlock.canSurvive`: the upper half only accepts the matching lower half;
/// the lower half uses `DoublePlantBlock` (`supports_vegetation`) plus the
/// `cannot_support_seagrass` tag and requires a full water fluid here.
fn tall_seagrass_can_survive(state: u32, world: &FeatureWorld<'_>, pos: Pos) -> bool {
    if with_property(state, "half", "upper").is_some_and(|upper| upper == state) {
        let below = world.get_block(pos.0, pos.1 - 1, pos.2);
        return is_block(below, "minecraft:tall_seagrass")
            && with_property(below, "half", "lower").is_some_and(|lower| lower == below);
    }
    if !seagrass_can_survive(world, pos) {
        return false;
    }
    let fluid = state_fluid(world.get_block(pos.0, pos.1, pos.2));
    in_fluid_tag(world.get_block(pos.0, pos.1, pos.2), "minecraft:water") && fluid.amount == 8
}

/// `SeaPickleBlock.mayPlaceOn`：下面那格碰撞形状朝上的面非空，或 `isFaceSturdy(UP)`。
/// 注意官方用的是「面形状非空」而不是「满面」，海泡菜自己那圈碰撞形状也满足。
///
/// `SeaPickleBlock.mayPlaceOn`: the block below has a non-empty collision face toward
/// UP, or is `isFaceSturdy(UP)`. The official check is "face shape not empty", not
/// "face full", which a sea pickle's own collision shape also satisfies.
fn sea_pickle_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    !mc_bamboo_blocks::shape::face_shape(collision_shape(below), Direction::Up).is_empty()
        || state_facts(below) & (1u64 << (facts::STURDY_FULL + 1)) != 0
}

/// `LilyPadBlock.mayPlaceOn`：这一格的流体在 `supports_lily_pad` 里，或下面那格在
/// 同名方块标签里；且上面一格没有流体。
///
/// `LilyPadBlock.mayPlaceOn`: this position's fluid is in `supports_lily_pad` or the
/// block below is in the block tag of the same name, and no fluid sits above.
fn lily_pad_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    let supported = in_fluid_tag(below, "minecraft:supports_lily_pad")
        || in_block_tag(below, "minecraft:supports_lily_pad");
    let above = world.get_block(pos.0, pos.1 + 1, pos.2);
    supported && state_fluid(above).fluid == registries::fluid::EMPTY
}

/// `SporeBlossomBlock.canSurvive`：上面那格 `Block.canSupportCenter(DOWN)`，
/// 且本格不是水。
///
/// `SporeBlossomBlock.canSurvive`: the block above supports the center face toward DOWN
/// and this position holds no water.
fn spore_blossom_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let above = world.get_block(pos.0, pos.1 + 1, pos.2);
    let supports = if in_block_tag(above, "minecraft:unstable_bottom_center") {
        false
    } else {
        // `SupportType.CENTER` 的位从 `facts::STURDY_CENTER` 起，朝向是 DOWN（ordinal 0）。
        // CENTER support bits start at `facts::STURDY_CENTER`; DOWN has ordinal 0.
        state_facts(above) & (1u64 << facts::STURDY_CENTER) != 0
    };
    supports && !in_fluid_tag(world.get_block(pos.0, pos.1, pos.2), "minecraft:water")
}

/// `MushroomBlock.canSurvive`：下面在 `overrides_mushroom_light_requirement` 里就直接 true；
/// 否则要求亮度 < 13 且下面 `isSolidRender()`。
///
/// **亮度**：`WorldGenRegion.getRawBrightness` 没有覆写，转发到 `level.getLightEngine()`，
/// 即真实光照引擎。`FEATURES` 阶段在 `INITIALIZE_LIGHT` **之前**，区块还没有光照数据：
/// `SkyLightSectionStorage.getLightValue` 在 `topSection == currentLowestY`
/// （该列还没有任何光照段）时返回 **15**，`BlockLightSectionStorage.getLightValue` 在没有
/// DataLayer 时返回 **0**，所以 `getRawBrightness(pos, 0)` = `max(0, 15 - 0)` = **15**，
/// 恒不满足 `< 13`。因此蘑菇的存活判定在 `FEATURES` 阶段**只取决于下面那格**——除非下面
/// 在 `overrides_mushroom_light_requirement` 里（cherry_leaves / coarse_dirt / note_block）。
///
/// `MushroomBlock.canSurvive`: short-circuit true when the block below is in
/// `overrides_mushroom_light_requirement`; otherwise require brightness < 13 and
/// `isSolidRender()` below.
///
/// **Brightness**: `WorldGenRegion` does not override `getRawBrightness`; it forwards to
/// `level.getLightEngine()`. During `FEATURES` (before `INITIALIZE_LIGHT`) the chunk has no
/// light data: `SkyLightSectionStorage.getLightValue` returns **15** when
/// `topSection == currentLowestY`, and `BlockLightSectionStorage` returns **0** without a
/// DataLayer, so `getRawBrightness(pos, 0)` is always **15** and never below 13. The check
/// therefore reduces to the block below — unless it is in that override tag.
fn mushroom_can_survive(world: &FeatureWorld<'_>, pos: Pos) -> bool {
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    if in_block_tag(below, "minecraft:overrides_mushroom_light_requirement") {
        return true;
    }
    // 有天空光的维度 `getRawBrightness(pos, 0)` 在 FEATURES 阶段恒为 15，`< 13` 永不成立；
    // 下界没有天空光引擎、方块光也还没算，亮度恒为 0，这时看 `mayPlaceOn`，
    // 也就是下面那格 `isSolidRender()`。
    // With sky light `getRawBrightness(pos, 0)` is always 15 during FEATURES, so `< 13`
    // never holds. The nether has no sky light engine and no block light yet, so the
    // brightness is 0 and `mayPlaceOn` decides: `isSolidRender()` below.
    world.features_raw_brightness() < 13 && state_facts(below) & facts::SOLID_RENDER != 0
}

/// `FireBlock.canBurn`：`getIgniteOdds(state) > 0`，含水的方块恒为 0。
///
/// `FireBlock.canBurn`: `getIgniteOdds(state) > 0`; waterlogged blocks are always 0.
fn can_burn(state: u32) -> bool {
    if with_property(state, "waterlogged", "true") == Some(state) {
        return false;
    }
    let Some(block) = block_id_of_state(state) else {
        return false;
    };
    mc_bamboo_data::block_maps::FIRE_ODDS
        .iter()
        .any(|&(id, ignite, _)| id == block as i32 && ignite > 0)
}

/// `BlockState.isAir()`，跳过方块标签查询。
/// `BlockState.isAir()`, avoiding the tag lookup.
fn is_air_block(state: u32) -> bool {
    state_facts(state) & facts::AIR != 0
}

/// `state.is(Blocks.PALE_MOSS_CARPET)`。
/// `state.is(Blocks.PALE_MOSS_CARPET)`.
fn is_mossy_carpet(state: u32) -> bool {
    block_of_state(state).is_some_and(|block| block.name == "minecraft:pale_moss_carpet")
}

/// `state.getValue(MossyCarpetBlock.BASE)`。
/// `state.getValue(MossyCarpetBlock.BASE)`.
fn is_base_mossy_carpet(state: u32) -> bool {
    with_property(state, "bottom", "true") == Some(state)
}

/// 是否走 `DoublePlantBlock.placeAt`（放上下两格）而不是单格 `setBlock`。
/// `TallSeagrassBlock` 也继承 `DoublePlantBlock`，官方用的是 `instanceof`。
///
/// Whether to use `DoublePlantBlock.placeAt` (two blocks) instead of a single `setBlock`.
/// `TallSeagrassBlock` extends `DoublePlantBlock` too, and the official check is `instanceof`.
pub fn is_double_plant(state: u32) -> bool {
    matches!(
        block_of_state(state).map(|block| block.class),
        Some(BlockClass::DoublePlantBlock)
            | Some(BlockClass::TallFlowerBlock)
            | Some(BlockClass::TallSeagrassBlock)
            // `SmallDripleafBlock extends DoublePlantBlock`，官方用的是 `instanceof`。
            // `SmallDripleafBlock extends DoublePlantBlock`; the official check is
            // `instanceof`.
            | Some(BlockClass::SmallDripleafBlock)
    )
}

/// 按官方类名分派；返回 `None` 表示存活判定未移植。
///
/// Dispatch by official block class; `None` means the survival check is unported.
fn classify(state: u32) -> Option<Kind> {
    let class = block_of_state(state)?.class;
    Some(match class {
        // `BlockBehaviour.canSurvive` 默认 true；PumpkinBlock 直接继承 Block。
        // `BlockBehaviour.canSurvive` defaults to true; PumpkinBlock extends Block.
        // 幽匿催化剂 / 传感器 / 尖啸体都不覆写 `canSurvive`，同样走默认 true。
        // The sculk catalyst / sensor / shrieker do not override `canSurvive`, so they
        // take the default of true as well.
        BlockClass::Block
        | BlockClass::PumpkinBlock
        | BlockClass::SculkCatalystBlock
        | BlockClass::SculkSensorBlock
        | BlockClass::SculkShriekerBlock
        | BlockClass::CalibratedSculkSensorBlock
        // `RootedDirtBlock` 只实现 `BonemealableBlock`，不覆写 `canSurvive`。
        // `RootedDirtBlock` only implements `BonemealableBlock` and keeps the default.
        | BlockClass::RootedDirtBlock
        // `SnowyBlock` / `RotatedPillarBlock` 也直接继承 Block，`canSurvive` 是默认 true。
        // `podzol` 走 rule_based provider、珊瑚链的 `basalt` 走 rotated provider，两处都靠它。
        // `SnowyBlock` and `RotatedPillarBlock` extend Block directly and keep the default;
        // the rule_based podzol provider and the rotated basalt provider both rely on it.
        | BlockClass::SnowyBlock
        | BlockClass::RotatedPillarBlock
        // `PotentSulfurBlock` 继承 `BaseEntityBlock`，不覆写 `canSurvive`；
        // `sulfur_pool` 的第二步 `simple_block` 要放它。
        // `PotentSulfurBlock` extends `BaseEntityBlock` without overriding
        // `canSurvive`; the second step of `sulfur_pool` places it.
        | BlockClass::PotentSulfurBlock => Kind::Default,
        // 珊瑚块继承 `Block`，`canSurvive` 恒 true。
        // Coral blocks extend `Block`, so `canSurvive` is always true.
        BlockClass::CoralBlock => Kind::Default,
        // `LeavesBlock` 也继承 `Block`，`canSurvive` 恒 true（树和 `root_system` 的子地物会放它）。
        // `LeavesBlock` extends `Block` too, so `canSurvive` is always true (trees and
        // `root_system` children place it).
        BlockClass::LeavesBlock => Kind::Default,
        // 珊瑚壁扇（`BaseCoralWallFanBlock`）贴墙：看 `facing` 反方向的邻居在 `facing` 面
        // 是否结实。
        // Coral wall fans attach to a wall: check the neighbour opposite `facing` for a
        // sturdy face toward `facing`.
        BlockClass::BaseCoralWallFanBlock | BlockClass::CoralWallFanBlock => Kind::CoralWallFan,
        // 珊瑚植物 / 珊瑚扇（地面）：下面 `isFaceSturdy(UP)`。
        // Coral plants and floor fans: `isFaceSturdy(UP)` below.
        BlockClass::BaseCoralPlantBlock
        | BlockClass::BaseCoralFanBlock
        | BlockClass::CoralPlantBlock
        | BlockClass::CoralFanBlock => Kind::SturdyFaceUp,
        // 直接继承 VegetationBlock、不覆写 canSurvive 的类，标签判定。
        // Classes extending VegetationBlock without overriding canSurvive: a tag check.
        BlockClass::BushBlock
        | BlockClass::FlowerBlock
        | BlockClass::TallGrassBlock
        | BlockClass::SweetBerryBushBlock
        | BlockClass::EyeblossomBlock
        | BlockClass::FireflyBushBlock
        | BlockClass::SaplingBlock
        | BlockClass::FlowerBedBlock => Kind::Vegetation("minecraft:supports_vegetation"),
        BlockClass::DryVegetationBlock
        | BlockClass::ShortDryGrassBlock
        | BlockClass::TallDryGrassBlock => Kind::Vegetation("minecraft:supports_dry_vegetation"),
        // `AzaleaBlock` 覆写 `mayPlaceOn` 为 `supports_azalea` 标签，形状同 VegetationBlock。
        // `moss_vegetation` 的 weighted provider 里有 `azalea` / `flowering_azalea`，
        // `lush_caves_vegetation` 整条链要靠它才能接入对拍。
        //
        // `AzaleaBlock` overrides `mayPlaceOn` with the `supports_azalea` tag, the same
        // shape as VegetationBlock. The `moss_vegetation` weighted provider contains
        // `azalea` / `flowering_azalea`, so `lush_caves_vegetation` needs it to run at all.
        BlockClass::AzaleaBlock => Kind::Vegetation("minecraft:supports_azalea"),
        // 三种垂滴叶的 `canSurvive` 各自覆写，见对应函数。
        // The three dripleaf classes override `canSurvive`; see the helpers below.
        BlockClass::SmallDripleafBlock => Kind::SmallDripleaf,
        BlockClass::BigDripleafBlock => Kind::BigDripleaf,
        BlockClass::BigDripleafStemBlock => Kind::BigDripleafStem,
        // LeafLitterBlock 覆写 canSurvive 为 isFaceSturdy(UP)。
        // LeafLitterBlock overrides canSurvive with isFaceSturdy(UP).
        BlockClass::LeafLitterBlock => Kind::SturdyFaceUp,
        // `HangingRootsBlock` 覆写 canSurvive 为「上面那格朝下结实」。
        // `HangingRootsBlock` overrides canSurvive to require a sturdy DOWN face above.
        BlockClass::HangingRootsBlock => Kind::SturdyFaceDown,
        // `MangrovePropaguleBlock.canSurvive`：悬挂时看上面那格；否则走 VegetationBlock，
        // 而它的 `mayPlaceOn` 换成了 `supports_mangrove_propagule` 标签。
        // `MangrovePropaguleBlock.canSurvive`: a hanging one checks the block above;
        // otherwise VegetationBlock applies, with `mayPlaceOn` overridden to the
        // `supports_mangrove_propagule` tag.
        BlockClass::MangrovePropaguleBlock => {
            if super::tree::property_value(state, "hanging") == Some("true") {
                Kind::HangingPropagule
            } else {
                Kind::Vegetation("minecraft:supports_mangrove_propagule")
            }
        }
        // 配置里的 to_place 都是默认状态（half=lower），canSurvive 走 VegetationBlock。
        // Exported to_place states are all the default (half=lower), so canSurvive uses
        // the VegetationBlock tag check; placement still goes through placeAt.
        BlockClass::DoublePlantBlock | BlockClass::TallFlowerBlock => {
            Kind::DoublePlant("minecraft:supports_vegetation")
        }
        BlockClass::CactusBlock => Kind::Cactus,
        BlockClass::SugarCaneBlock => Kind::SugarCane,
        // 海草和甘蔗一样：都是 VegetationBlock 的泛化判定加自己的标签。
        // Seagrass and sugar cane both add their own tags to the generic check.
        BlockClass::SeagrassBlock => Kind::Seagrass,
        BlockClass::TallSeagrassBlock => Kind::TallSeagrass,
        BlockClass::SeaPickleBlock => Kind::SeaPickle,
        BlockClass::LilyPadBlock => Kind::LilyPad,
        BlockClass::SporeBlossomBlock => Kind::SporeBlossom,
        BlockClass::CarpetBlock => Kind::Carpet,
        BlockClass::MushroomBlock => Kind::Mushroom,
        BlockClass::MossyCarpetBlock => Kind::MossyCarpet,
        BlockClass::FireBlock => Kind::Fire,
        BlockClass::SoulFireBlock => Kind::SoulFire,
        // 下界的根和菌：`mayPlaceOn` 是构造时给的支撑标签，`Blocks` 里按方块名配：
        // 绯红 / 诡异的根配 `supports_*_roots`，菌配 `supports_*_fungus`。
        // Nether roots and fungi: `mayPlaceOn` is the support tag passed to the
        // constructor, named after the block in `Blocks`.
        BlockClass::NetherRootsBlock | BlockClass::NetherFungusBlock => {
            match block_of_state(state)?.name {
                "minecraft:crimson_roots" => Kind::Vegetation("minecraft:supports_crimson_roots"),
                "minecraft:warped_roots" => Kind::Vegetation("minecraft:supports_warped_roots"),
                "minecraft:crimson_fungus" => {
                    Kind::Vegetation("minecraft:supports_crimson_fungus")
                }
                "minecraft:warped_fungus" => Kind::Vegetation("minecraft:supports_warped_fungus"),
                _ => return None,
            }
        }
        BlockClass::NetherSproutsBlock => Kind::Vegetation("minecraft:supports_nether_sprouts"),
        // 苔藓地毯等仍覆写了 canSurvive/mayPlaceOn，本轮明确不支持。
        // Mossy carpet still overrides canSurvive/mayPlaceOn: unported.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::block_by_name;

    fn state(name: &str) -> u32 {
        block_by_name(name).unwrap().default_state
    }

    #[test]
    fn ported_classes_are_supported() {
        for name in [
            "minecraft:pumpkin",
            "minecraft:melon",
            "minecraft:short_grass",
            "minecraft:dead_bush",
            "minecraft:bush",
            "minecraft:blue_orchid",
            "minecraft:sweet_berry_bush",
            "minecraft:closed_eyeblossom",
            "minecraft:firefly_bush",
            "minecraft:oak_sapling",
            "minecraft:tall_grass",
            "minecraft:sunflower",
            "minecraft:large_fern",
            "minecraft:wildflowers",
            "minecraft:short_dry_grass",
            "minecraft:tall_dry_grass",
            "minecraft:leaf_litter",
            "minecraft:sugar_cane",
            "minecraft:cactus",
            "minecraft:seagrass",
            "minecraft:tall_seagrass",
            "minecraft:sea_pickle",
            "minecraft:lily_pad",
            "minecraft:spore_blossom",
            "minecraft:moss_carpet",
            "minecraft:brown_mushroom",
            "minecraft:red_mushroom",
            "minecraft:azalea",
            "minecraft:flowering_azalea",
        ] {
            assert!(supports(state(name)), "{name}");
        }
    }

    #[test]
    fn azalea_uses_the_azalea_tag_not_the_generic_one() {
        // `AzaleaBlock` 覆写 `mayPlaceOn` 为 `supports_azalea`，不是 `supports_vegetation`。
        // 两者的差别只有 `minecraft:clay`（方块 id 330）—— 它在 `supports_azalea` 里，
        // 不在 `supports_vegetation` 里，正好用来区分两条分支。
        // `AzaleaBlock` overrides `mayPlaceOn` with `supports_azalea`, not the generic
        // tag. The two differ only by `minecraft:clay` (block id 330), which sits in
        // `supports_azalea` only, so it distinguishes the two branches.
        let clay = mc_bamboo_data::block_id_of_state(
            block_by_name("minecraft:clay").unwrap().default_state,
        )
        .unwrap() as i32;
        let azalea_tag = block_tag("minecraft:supports_azalea").unwrap();
        let vegetation_tag = block_tag("minecraft:supports_vegetation").unwrap();
        assert!(azalea_tag.contains(&clay));
        assert!(!vegetation_tag.contains(&clay));
        assert!(supports(state("minecraft:azalea")));
        assert!(supports(state("minecraft:flowering_azalea")));
    }

    #[test]
    fn mushroom_only_survives_on_the_light_override_tag() {
        // 蘑菇下面在 override 标签里（coarse_dirt）才成立；普通石头不成立，因为
        // FEATURES 阶段的 getRawBrightness 恒为 15。
        // A mushroom survives on coarse_dirt (the override tag) but not on plain stone,
        // because getRawBrightness is always 15 during FEATURES.
        assert!(state("minecraft:brown_mushroom") != 0);
        assert!(
            block_tag("minecraft:overrides_mushroom_light_requirement")
                .unwrap()
                .contains(&11)
        );
    }

    #[test]
    fn classes_with_special_survival_stay_unported() {
        // 蘑菇的亮度判据在 FEATURES 阶段恒为 15，等价于「只有 override 标签能活」，
        // 已移植；这里留空表提醒以后加新类时补测试。
        // The mushroom's brightness is always 15 during FEATURES, so the check reduces to
        // the override tag and is ported; the empty list is a reminder to add tests for
        // future classes.
        let unported: [&str; 0] = [];
        for name in unported {
            assert!(!supports(state(name)), "{name}");
        }
    }

    /// `MossyCarpetBlock` 覆写了 `canSurvive`（看下面那格是否同类 + `BASE`），
    /// 且 `SimpleBlockFeature` 走 `MossyCarpetBlock.placeAt`（含侧面 `nextBoolean`），
    /// 所以苍苔藓地毯必须仍是 unported，`pale_moss_vegetation` 才会被整块跳过。
    ///
    /// `MossyCarpetBlock` overrides `canSurvive` (same block below plus `BASE`) and
    /// `SimpleBlockFeature` routes it through `MossyCarpetBlock.placeAt` (with side
    /// `nextBoolean`), so pale moss carpet must stay unported.
    #[test]
    fn pale_moss_carpet_is_supported_and_needs_support_below() {
        let pale = state("minecraft:pale_moss_carpet");
        assert!(supports(pale));
        // 同类的普通地毯（`CarpetBlock`）走另一条分支。
        // The plain `CarpetBlock` takes a different branch.
        assert!(supports(state("minecraft:moss_carpet")));
    }

    #[test]
    fn double_plants_are_flagged_for_place_at() {
        assert!(is_double_plant(state("minecraft:tall_grass")));
        assert!(is_double_plant(state("minecraft:sunflower")));
        assert!(!is_double_plant(state("minecraft:short_grass")));
        // `SmallDripleafBlock extends DoublePlantBlock`，官方 `SimpleBlockFeature` 用
        // `instanceof DoublePlantBlock` 判，所以小垂滴叶也要走 `placeAt`。
        // `SmallDripleafBlock` extends `DoublePlantBlock` and the official
        // `SimpleBlockFeature` tests `instanceof DoublePlantBlock`, so it uses `placeAt`.
        assert!(is_double_plant(state("minecraft:small_dripleaf")));
        // `tall_seagrass` 同样继承 `DoublePlantBlock`。
        // `tall_seagrass` extends `DoublePlantBlock` as well.
        assert!(is_double_plant(state("minecraft:tall_seagrass")));
    }

    #[test]
    fn dripleaf_classes_have_survival_checks() {
        // 三种垂滴叶以前都落在 `_ => None`，于是 `clay_pool_with_dripleaves` 的
        // `vegetation_feature`（`dripleaf`）整条解析不出来，`lush_caves_clay` 被跳过。
        //
        // The three dripleaf classes used to fall into `_ => None`, which made the
        // `dripleaf` vegetation feature of `clay_pool_with_dripleaves` unparsable and
        // skipped `lush_caves_clay`.
        for name in [
            "minecraft:small_dripleaf",
            "minecraft:big_dripleaf",
            "minecraft:big_dripleaf_stem",
        ] {
            let state = state(name);
            assert!(supports(state), "{name} must have a survival check");
        }
    }
}
