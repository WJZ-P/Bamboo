//! 参数的解析结果。命令执行时从这里取值。

use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{Vec3, mth};
use mc_bamboo_data::Item;
use mc_bamboo_nbt::Tag;
use uuid::Uuid;

use crate::identifier::Identifier;

/// 官方 `GameType`。枚举值就是官方 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

impl GameMode {
    /// 官方 `GameType.values()` 的顺序。
    pub const ALL: [Self; 4] = [
        Self::Survival,
        Self::Creative,
        Self::Adventure,
        Self::Spectator,
    ];

    /// 官方名，也是命令里写的名字。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Survival => "survival",
            Self::Creative => "creative",
            Self::Adventure => "adventure",
            Self::Spectator => "spectator",
        }
    }

    pub const fn id(self) -> i32 {
        self as i32
    }

    /// 官方 `GameType.byName`。只认小写的官方名。
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    /// 官方 `GameType.byId`，越界时回到生存模式。
    pub const fn by_id(id: i32) -> Self {
        match id {
            1 => Self::Creative,
            2 => Self::Adventure,
            3 => Self::Spectator,
            _ => Self::Survival,
        }
    }
}

/// 官方 `MinMaxBounds`，命令里写成 `5`、`5..`、`..5` 或 `5..10`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NumberBounds<T> {
    pub min: Option<T>,
    pub max: Option<T>,
}

impl<T: PartialOrd + Copy> NumberBounds<T> {
    pub fn contains(&self, value: T) -> bool {
        self.min.is_none_or(|min| min <= value) && self.max.is_none_or(|max| value <= max)
    }
}

/// 官方实体选择器的排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Arbitrary,
    Nearest,
    Furthest,
    Random,
}

/// 进度完成状态或逐个判据的要求。Advancement completion or individual criteria.
#[derive(Debug, Clone, PartialEq)]
pub enum AdvancementTest {
    Done(bool),
    Criteria(std::collections::BTreeMap<String, bool>),
}

/// 按选项出现顺序求值的实体条件。Entity conditions in command order.
#[derive(Debug, Clone, PartialEq)]
pub enum SelectorFilter {
    Name(String, bool),
    Type(String, bool),
    TypeTag(String, bool),
    GameMode(GameMode, bool),
    Team(String, bool),
    Tag(String, bool),
    Scores(Vec<(String, NumberBounds<i32>)>),
    Nbt(Tag, bool),
    Advancements(std::collections::BTreeMap<String, AdvancementTest>),
    Predicate(String, bool),
}

/// 解析后的实体选择器。Parsed entity selector.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySelector {
    pub max_results: i32,
    pub includes_entities: bool,
    pub world_limited: bool,
    pub distance: Option<NumberBounds<f64>>,
    pub level: Option<NumberBounds<i32>>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub delta_x: Option<f64>,
    pub delta_y: Option<f64>,
    pub delta_z: Option<f64>,
    pub rotation_x: Option<NumberBounds<f32>>,
    pub rotation_y: Option<NumberBounds<f32>>,
    pub order: SortOrder,
    pub current_entity: bool,
    pub player_name: Option<String>,
    pub uuid: Option<Uuid>,
    /// 选择器类型通过 `limitToType` 记住的实体类型，只影响官方内部的候选范围。
    pub type_name: Option<String>,
    /// 与官方的 contextFreePredicates 顺序一致。In contextFreePredicates order.
    pub filters: Vec<SelectorFilter>,
    pub uses_selectors: bool,
}

impl EntitySelector {
    /// 官方的 `isSelfSelector`。
    pub const fn is_self_selector(&self) -> bool {
        self.current_entity
    }

    /// 选择器里写了 `x`/`y`/`z` 时，官方把基准点换成这些坐标。
    pub fn position(&self, origin: Vec3) -> Vec3 {
        Vec3::new(
            self.x.unwrap_or(origin.x),
            self.y.unwrap_or(origin.y),
            self.z.unwrap_or(origin.z),
        )
    }

    /// 官方 `EntitySelector.getResultLimit`：只有 `sort=arbitrary` 时按 `limit` 截断，
    /// 其余排序要先把候选全部排完才能取前几个。
    pub const fn result_limit(&self) -> i32 {
        if matches!(self.order, SortOrder::Arbitrary) {
            self.max_results
        } else {
            i32::MAX
        }
    }
}

/// 官方 `EntityAnchorArgument.Anchor`：从脚底还是眼睛出发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityAnchor {
    Feet,
    Eyes,
}

impl EntityAnchor {
    pub const ALL: [Self; 2] = [Self::Feet, Self::Eyes];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Feet => "feet",
            Self::Eyes => "eyes",
        }
    }

    /// 官方 `Anchor.getByName`。只认小写。
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|anchor| anchor.name() == name)
    }
}

/// 官方 `WorldCoordinate`：`~` 表示相对，其余是绝对坐标。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldCoordinate {
    pub relative: bool,
    pub value: f64,
}

impl WorldCoordinate {
    pub const fn absolute(value: f64) -> Self {
        Self {
            relative: false,
            value,
        }
    }

    /// 按基准值算出最终坐标。
    pub fn get(self, origin: f64) -> f64 {
        if self.relative {
            origin + self.value
        } else {
            self.value
        }
    }
}

/// 官方 `Coordinates`。`^` 开头的是以执行者朝向为基准的局部坐标。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Coordinates {
    World {
        x: WorldCoordinate,
        y: WorldCoordinate,
        z: WorldCoordinate,
    },
    Local {
        left: f64,
        up: f64,
        forwards: f64,
    },
}

impl Coordinates {
    pub const fn absolute(x: f64, y: f64, z: f64) -> Self {
        Self::World {
            x: WorldCoordinate::absolute(x),
            y: WorldCoordinate::absolute(y),
            z: WorldCoordinate::absolute(z),
        }
    }

    /// 官方 `Coordinates.getPosition`。`source` 是执行者的脚底位置。
    pub fn position(self, source: Vec3, yaw: f32, pitch: f32) -> Vec3 {
        match self {
            Self::World { x, y, z } => Vec3::new(x.get(source.x), y.get(source.y), z.get(source.z)),
            Self::Local { left, up, forwards } => {
                apply_local(source, yaw, pitch, left, up, forwards)
            }
        }
    }

    pub fn is_x_relative(self) -> bool {
        match self {
            Self::World { x, .. } => x.relative,
            Self::Local { .. } => true,
        }
    }

    pub fn is_y_relative(self) -> bool {
        match self {
            Self::World { y, .. } => y.relative,
            Self::Local { .. } => true,
        }
    }

    pub fn is_z_relative(self) -> bool {
        match self {
            Self::World { z, .. } => z.relative,
            Self::Local { .. } => true,
        }
    }
}

/// `LocalCoordinates.apply`。一次性把三个轴算出来，调用方只关心最终位置。
fn apply_local(source: Vec3, yaw: f32, pitch: f32, left: f64, up: f64, forwards: f64) -> Vec3 {
    // 官方的乘法在 float 上做完，再传给 `Mth.cos`（参数是 double）。
    let degrees = (std::f64::consts::PI / 180.0) as f32;
    let y_cos = mth::cos(f64::from((yaw + 90.0) * degrees));
    let y_sin = mth::sin(f64::from((yaw + 90.0) * degrees));
    let x_cos = mth::cos(f64::from(-pitch * degrees));
    let x_sin = mth::sin(f64::from(-pitch * degrees));
    let x_cos_up = mth::cos(f64::from((-pitch + 90.0) * degrees));
    let x_sin_up = mth::sin(f64::from((-pitch + 90.0) * degrees));

    let forward = Vec3::new(
        f64::from(y_cos * x_cos),
        f64::from(x_sin),
        f64::from(y_sin * x_cos),
    );
    let upward = Vec3::new(
        f64::from(y_cos * x_cos_up),
        f64::from(x_sin_up),
        f64::from(y_sin * x_cos_up),
    );
    let leftward = cross(forward, upward).scale(-1.0);

    Vec3::new(
        source.x + forward.x * forwards + upward.x * up + leftward.x * left,
        source.y + forward.y * forwards + upward.y * up + leftward.y * left,
        source.z + forward.z * forwards + upward.z * up + leftward.z * left,
    )
}

fn cross(first: Vec3, second: Vec3) -> Vec3 {
    Vec3::new(
        first.y * second.z - first.z * second.y,
        first.z * second.x - first.x * second.z,
        first.x * second.y - first.y * second.x,
    )
}

/// 官方 `RotationArgument` 的结果：第一个数是水平角，第二个数是俯仰角。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation {
    pub yaw: WorldCoordinate,
    pub pitch: WorldCoordinate,
}

impl Rotation {
    /// 官方 `Coordinates.getRotation`，返回 `(水平角, 俯仰角)`。
    pub fn resolve(self, source_yaw: f32, source_pitch: f32) -> (f32, f32) {
        (
            self.yaw.get(f64::from(source_yaw)) as f32,
            self.pitch.get(f64::from(source_pitch)) as f32,
        )
    }
}

/// 官方 `blocks.BlockStateParser.parseForBlock` 的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct BlockStateInput {
    pub state: BlockState,
    /// 命令里明确写出来的属性，顺序就是解析顺序。谓词只看这些属性。
    pub properties: Vec<(String, String)>,
    /// 可选的方块实体数据。Optional block entity data.
    pub nbt: Option<std::sync::Arc<mc_bamboo_nbt::Tag>>,
}

/// 官方 `BlockPredicateArgument` 的两种结果。
#[derive(Debug, Clone, PartialEq)]
pub enum BlockPredicateInput {
    /// 指定方块和写出来的属性。
    State(BlockStateInput),
    /// 方块标签和模糊属性。
    Tag {
        tag: String,
        block_ids: Vec<i32>,
        properties: Vec<(String, String)>,
        nbt: Option<std::sync::Arc<mc_bamboo_nbt::Tag>>,
    },
}

impl BlockPredicateInput {
    /// 此谓词要求的方块实体数据。Block entity data required by the predicate.
    pub fn nbt(&self) -> Option<&mc_bamboo_nbt::Tag> {
        match self {
            Self::State(input) => input.nbt.as_deref(),
            Self::Tag { nbt, .. } => nbt.as_deref(),
        }
    }

    /// 先比状态和属性，仅在有后缀且状态满足时读取完整方块实体。
    ///
    /// Read the full block entity only when the state matches and a suffix requires it.
    pub fn matches(
        &self,
        state: BlockState,
        read: impl FnOnce() -> Option<mc_bamboo_nbt::Tag>,
    ) -> bool {
        self.matches_state(state)
            && self.nbt().is_none_or(|expected| {
                read().is_some_and(|found| mc_bamboo_loot::compare_nbt(expected, &found))
            })
    }

    /// 比较方块种类与显式属性。Compare the block type and explicit properties.
    pub fn matches_state(&self, state: BlockState) -> bool {
        match self {
            Self::State(input) => {
                if !state.is_same_block(input.state) {
                    return false;
                }
                input
                    .properties
                    .iter()
                    .all(|(name, value)| state.property_text(name) == Some(value.as_str()))
            }
            Self::Tag {
                block_ids,
                properties,
                ..
            } => {
                if !block_ids.contains(&(state.block_id() as i32)) {
                    return false;
                }
                properties
                    .iter()
                    .all(|(name, value)| state.property_text(name) == Some(value.as_str()))
            }
        }
    }
}

/// 物品参数及已按存档格式解码的组件补丁。
///
/// An item argument and its decoded component patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemInput {
    pub item: &'static Item,
    pub(crate) id: i32,
    pub(crate) template: Option<std::sync::Arc<mc_bamboo_protocol::item::ItemStack>>,
}

impl ItemInput {
    /// 用已解析的组件构造指定数量的物品堆。
    ///
    /// Create a stack with the parsed components and requested count.
    pub fn stack(&self, count: i32) -> mc_bamboo_protocol::item::ItemStack {
        match &self.template {
            None => mc_bamboo_protocol::item::ItemStack::new(self.id, count),
            Some(template) => {
                let mut stack = template.as_ref().clone();
                stack.count = count;
                stack
            }
        }
    }
}

/// 官方 `SlotSourceArgument.Result`：展开后的槽位编号（按顺序、保留重复）和名字。字面量
/// 范围的名字是范围名，内联来源没有名字；`/item` 的「没有这个槽」报错用它。
///
/// `filtered` 和 `limit_slots` 记成套在一段编号上的变换（`transforms`），按里层在前的
/// 顺序排：里层的变换先登记，外层的后登记，两段要么嵌套要么不相交。
///
/// Official `SlotSourceArgument.Result`: the expanded slot ids (in order, duplicates kept)
/// and the name. A literal range is named after the range, an inline source has no
/// name; `/item`'s "no such slot" errors use it. `filtered` and `limit_slots` are kept as
/// transforms over a span of ids, inner ones first; two spans are nested or disjoint.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotSourceInput {
    pub ids: Vec<i32>,
    pub name: Option<String>,
    pub(crate) transforms: Vec<SlotTransform>,
    /// 用到 `contents`、或者有 `slot_range` 不读目标自己的槽（`source` 不是 `container`）时
    /// 整棵来源树；其余时候是 `None`，平铺的 `ids` / `transforms` 就够了。有树时 `ids` 只含
    /// 读目标自己的那些范围。
    ///
    /// The whole source tree when `contents` is used or a `slot_range` reads someone other
    /// than the target (`source` other than `container`); `None` otherwise, where the flat
    /// `ids` / `transforms` suffice. With a tree, `ids` only holds the ranges read from the
    /// target itself.
    pub(crate) tree: Option<std::sync::Arc<SlotNode>>,
}

/// 套在 `ids[range]` 上的一层 `TransformedSlotSource`。
///
/// One `TransformedSlotSource` over `ids[range]`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SlotTransform {
    pub range: std::ops::Range<usize>,
    pub kind: SlotTransformKind,
}

#[derive(Debug, Clone)]
pub(crate) enum SlotTransformKind {
    /// `FilteredSlotSource`：只留物品满足 `item_filter` 的格。
    Filter {
        tag: Tag,
        predicate: std::sync::Arc<mc_bamboo_loot::ItemPredicate>,
    },
    /// `LimitSlotSource`：最多这么多格（正数）。
    Limit(i32),
}

impl PartialEq for SlotTransformKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Filter { tag: a, .. }, Self::Filter { tag: b, .. }) => a == b,
            (Self::Limit(a), Self::Limit(b)) => a == b,
            _ => false,
        }
    }
}

impl SlotTransformKind {
    fn passes(&self, stack: &mc_bamboo_protocol::item::ItemStack) -> bool {
        let Self::Filter { predicate, .. } = self else {
            return true;
        };
        let patch = stack.patch();
        let source = mc_bamboo_loot::PatchSource {
            item: stack.item,
            patch: &patch,
        };
        predicate
            .matches_source(stack.item, stack.count, &source)
            .unwrap_or(false)
    }
}

impl SlotSourceInput {
    /// 来源一侧（`SlotCollection.itemCopies`）：`stacks` 里有的编号，依次套上各层变换
    /// （`filtered` 过滤、`limit_slots` 截前几格），保留原始顺序与重复项。没有变换时原样
    /// 返回全部编号，调用方自己跳过不存在的格。
    ///
    /// The source side (`SlotCollection.itemCopies`): the ids present in `stacks`, run
    /// through each transform in turn (`filtered` filters, `limit_slots` keeps the first
    /// ones), in the original order with duplicates. Without transforms every id comes back
    /// as is and the caller skips missing slots.
    pub fn matching_ids(
        &self,
        stacks: &std::collections::BTreeMap<i32, mc_bamboo_protocol::item::ItemStack>,
    ) -> std::borrow::Cow<'_, [i32]> {
        if self.transforms.is_empty() {
            return std::borrow::Cow::Borrowed(&self.ids);
        }
        let mut keep: Vec<bool> = self.ids.iter().map(|id| stacks.contains_key(id)).collect();
        for transform in &self.transforms {
            let Some(span) = keep.get_mut(transform.range.clone()) else {
                continue;
            };
            match &transform.kind {
                SlotTransformKind::Limit(limit) => {
                    let mut left = usize::try_from(*limit).unwrap_or(0);
                    for kept in span.iter_mut().filter(|kept| **kept) {
                        if left == 0 {
                            *kept = false;
                        } else {
                            left -= 1;
                        }
                    }
                }
                filter => {
                    for (offset, kept) in span.iter_mut().enumerate() {
                        let index = transform.range.start + offset;
                        if *kept {
                            *kept = stacks
                                .get(&self.ids[index])
                                .is_some_and(|stack| filter.passes(stack));
                        }
                    }
                }
            }
        }
        std::borrow::Cow::Owned(
            self.ids
                .iter()
                .zip(keep)
                .filter_map(|(&id, kept)| kept.then_some(id))
                .collect(),
        )
    }

    /// 目标一侧（`SlotSelector.trySelectSlot`）：第 `index` 个编号上现在是 `stack`，这条
    /// 命令已经选中了 `selected` 格（官方 `TrackingSelector` 的计数器，所有目标共用一个），
    /// 这一格能不能选。套着它的 `filtered` 都要满足；套着它的 `limit_slots` 取最小的上限，
    /// 计数到了就不选。
    ///
    /// The target side (`SlotSelector.trySelectSlot`): whether id number `index`, now
    /// holding `stack`, is selected when the command has already selected `selected` slots
    /// (vanilla `TrackingSelector`'s counter, one for all targets). Every enclosing
    /// `filtered` must pass, and the counter must stay below the smallest enclosing
    /// `limit_slots`.
    pub fn selects(
        &self,
        index: usize,
        stack: &mc_bamboo_protocol::item::ItemStack,
        selected: i32,
    ) -> bool {
        self.transforms
            .iter()
            .filter(|transform| transform.range.contains(&index))
            .all(|transform| match transform.kind {
                SlotTransformKind::Limit(limit) => selected < limit,
                ref filter => filter.passes(stack),
            })
    }

    /// 槽位计数时是否也要读取物品（有 `filtered`）。`limit_slots` 只看槽在不在。
    ///
    /// Whether counting slots requires reading their items (a `filtered` is present).
    /// `limit_slots` only looks at whether a slot exists.
    pub fn is_filtered(&self) -> bool {
        self.transforms
            .iter()
            .any(|transform| matches!(transform.kind, SlotTransformKind::Filter { .. }))
    }

    /// 有来源树：读写要走 [`Self::item_copies`] / [`Self::replace_slots`] /
    /// [`Self::modify_slots`]。
    ///
    /// There is a source tree: reads and writes go through [`Self::item_copies`] /
    /// [`Self::replace_slots`] / [`Self::modify_slots`].
    pub fn uses_tree(&self) -> bool {
        self.tree.is_some()
    }

    /// 有 `source:"this"` 的范围：执行者的槽也要交进来。
    ///
    /// Some range has `source:"this"`: the executor's slots are needed too.
    pub fn reads_executor(&self) -> bool {
        self.tree.as_ref().is_some_and(|tree| tree.reads_executor())
    }

    /// 来源一侧（官方 `SlotCollection.itemCopies`）：`stacks` 是目标自己各格现在的物品，
    /// `executor` 是执行者各格的物品（没有执行者时是 `None`）。没有来源树时按平铺的编号取。
    /// `size()` 就是结果的长度。
    ///
    /// The source side (vanilla `SlotCollection.itemCopies`); `stacks` holds the target's own
    /// slots, `executor` the executor's (`None` without one). Without a tree the flat ids are
    /// used. `size()` is the length of the result.
    pub fn item_copies(
        &self,
        stacks: &std::collections::BTreeMap<i32, ItemStack>,
        executor: Option<&std::collections::BTreeMap<i32, ItemStack>>,
    ) -> Vec<ItemStack> {
        let Some(tree) = &self.tree else {
            return self
                .matching_ids(stacks)
                .iter()
                .filter_map(|id| stacks.get(id).cloned())
                .collect();
        };
        let mut out = Vec::new();
        tree.copies(stacks, executor, &mut out);
        out
    }

    /// 目标一侧的 `replaceSlotItems`（只给有来源树的用）：`selected` 是整条命令共用的
    /// 计数器（官方 `SlotSelector.tracking(MutableInt)`），返回这一组顶层槽位写成功了几格。
    ///
    /// The target side's `replaceSlotItems` (only for a source with a tree): `selected` is the
    /// command-wide counter (vanilla `SlotSelector.tracking(MutableInt)`); returns how many
    /// slots were written for this set of top-level slots.
    pub fn replace_slots(
        &self,
        backend: &mut dyn SlotBackend,
        supply: &mut dyn ItemSupply,
        selected: &std::rc::Rc<std::cell::Cell<i32>>,
    ) -> i32 {
        let Some(tree) = &self.tree else {
            return 0;
        };
        let selector = Selector::tracking(false, selected.clone());
        tree.replace(backend, supply, &selector)
    }

    /// 目标一侧的 `modifySlots`，配官方 `CountingModifier`（只给有来源树的用）：选中的非空格
    /// 交给 `modify`，写成功的算一格。`modify` 出错时停下，已经改过的格留着。
    ///
    /// The target side's `modifySlots` with vanilla `CountingModifier` (only for a source with
    /// a tree): selected non-empty slots go through `modify`, each successful write counts.
    /// An error from `modify` stops it; slots already changed stay changed.
    pub fn modify_slots<E>(
        &self,
        backend: &mut dyn SlotBackend,
        modify: &mut dyn FnMut(ItemStack) -> Result<ItemStack, E>,
        selected: &std::rc::Rc<std::cell::Cell<i32>>,
    ) -> Result<i32, E> {
        let Some(tree) = &self.tree else {
            return Ok(0);
        };
        let selector = Selector::tracking(true, selected.clone());
        let mut updated = 0;
        let mut failed = None;
        tree.modify(backend, &selector, &mut |access| {
            if failed.is_some() {
                return;
            }
            match modify(access.get()) {
                Ok(stack) => {
                    if access.set(stack) {
                        updated += 1;
                    }
                }
                Err(error) => failed = Some(error),
            }
        });
        match failed {
            Some(error) => Err(error),
            None => Ok(updated),
        }
    }
}

type ItemStack = mc_bamboo_protocol::item::ItemStack;

/// `slot_range` 读谁的槽：官方 `RangeSlotSource.source`。命令里的上下文是
/// `COMMAND_SLOT_SOURCE`：`CONTAINER` 是命令的目标，`THIS_ENTITY` 是执行者（可以没有），
/// 别的参数都不在。
///
/// Whose slots a `slot_range` reads: vanilla `RangeSlotSource.source`. Commands use the
/// `COMMAND_SLOT_SOURCE` context: `CONTAINER` is the command's target, `THIS_ENTITY` the
/// executor (possibly absent), and no other parameter is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotHolder {
    /// `container`：命令的目标。 / `container`: the command's target.
    Container,
    /// `this`：执行者。 / `this`: the executor.
    This,
    /// 命令上下文里没有的参数（`attacker`、`block_entity` 等）：`getOptional` 是 `null`，
    /// 得到 `SlotCollection.EMPTY`。
    ///
    /// A parameter the command context lacks (`attacker`, `block_entity`, ...): `getOptional`
    /// is `null`, giving `SlotCollection.EMPTY`.
    Absent,
}

impl SlotHolder {
    /// 官方 `RangeSlotSource.SOURCE_CODEC` 认的名字：`EntityTarget` 的六个、
    /// `BlockEntityTarget` 的 `block_entity` 和 `container`，区分大小写、不带命名空间
    /// （`LateBoundIdMapper.codec(Codec.STRING)`）。
    ///
    /// The names vanilla `RangeSlotSource.SOURCE_CODEC` accepts: the six `EntityTarget`
    /// names, `BlockEntityTarget`'s `block_entity` and `container`, case-sensitive and without
    /// a namespace (`LateBoundIdMapper.codec(Codec.STRING)`).
    pub fn by_name(name: &str) -> Option<Self> {
        match name {
            "container" => Some(Self::Container),
            "this" => Some(Self::This),
            "attacker" | "direct_attacker" | "attacking_player" | "target_entity"
            | "interacting_entity" | "block_entity" => Some(Self::Absent),
            _ => None,
        }
    }
}

/// 命令那一侧的顶层槽位：目标（一个方块容器或者一个实体）和执行者。
///
/// The command's top-level slots: the target (a block container or one entity) and the
/// executor.
pub trait SlotBackend {
    /// `holder` 这一格现在的物品；没有这一格（或者没有执行者）时是 `None`。`holder` 不会是
    /// [`SlotHolder::Absent`]。
    ///
    /// The current item of `holder`'s slot; `None` when there is no such slot (or no
    /// executor). `holder` is never [`SlotHolder::Absent`].
    fn get(&mut self, holder: SlotHolder, slot: i32) -> Option<ItemStack>;
    /// 官方 `SlotAccess.set`：放得进去时返回 `true`。
    ///
    /// Vanilla `SlotAccess.set`: `true` when the stack was accepted.
    fn set(&mut self, holder: SlotHolder, slot: i32, stack: ItemStack) -> bool;
}

/// 官方 `ItemProvider`。 / Vanilla `ItemProvider`.
pub trait ItemSupply {
    fn has_next(&self) -> bool;
    fn next(&mut self) -> ItemStack;
    fn peek(&mut self) -> ItemStack;
    /// 官方 `findNextNonEmpty`：往后找到第一件非空的，停在它前面。
    ///
    /// Vanilla `findNextNonEmpty`: move up to the next non-empty item.
    fn find_next_non_empty(&mut self) -> bool;
}

/// 槽位来源树，照官方 `SlotSource` 各实现。
///
/// The slot source tree, after the vanilla `SlotSource` implementations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SlotNode {
    /// `slot_range`：`holder` 的这几格（`SlotProvider.getSlotsFromRange`）。
    Slots(Vec<i32>, SlotHolder),
    /// `group` / 列表 / `empty`（空的分组）：依次拼起来。
    Group(Vec<SlotNode>),
    /// `filtered` / `limit_slots`。
    Transform(Box<SlotNode>, SlotTransformKind),
    /// `contents`：里面那串物品各自的容器组件（`SlotCollection.flatMap`）。
    Contents(
        Box<SlotNode>,
        mc_bamboo_protocol::components::contents::ContentsKind,
    ),
}

/// 官方 `SlotAccess`：一格的读写。顶层格是方块 / 实体的槽，嵌套格是物品容器组件里的一格。
///
/// Vanilla `SlotAccess`: reads and writes of one slot. A top-level slot belongs to a block or
/// an entity, a nested one to an item container component.
trait Access {
    fn get(&mut self) -> ItemStack;
    fn set(&mut self, stack: ItemStack) -> bool;
    /// 官方直接改这一格物品对象本身（`ItemStack.set`），不经 `SlotAccess.set`。
    ///
    /// Vanilla mutating the slot's item object itself (`ItemStack.set`), not through
    /// `SlotAccess.set`.
    fn set_in_place(&mut self, stack: ItemStack);
}

struct TopAccess<'b> {
    backend: &'b mut dyn SlotBackend,
    holder: SlotHolder,
    slot: i32,
}

impl Access for TopAccess<'_> {
    fn get(&mut self) -> ItemStack {
        self.backend
            .get(self.holder, self.slot)
            .unwrap_or_else(ItemStack::empty)
    }

    fn set(&mut self, stack: ItemStack) -> bool {
        self.backend.set(self.holder, self.slot, stack)
    }

    fn set_in_place(&mut self, stack: ItemStack) {
        let _ = self.backend.set(self.holder, self.slot, stack);
    }
}

struct NestedAccess<'b> {
    contents: &'b mut mc_bamboo_protocol::components::contents::Contents,
    index: usize,
}

impl Access for NestedAccess<'_> {
    fn get(&mut self) -> ItemStack {
        self.contents.get(self.index)
    }

    fn set(&mut self, stack: ItemStack) -> bool {
        self.contents.set_item(self.index, stack)
    }

    fn set_in_place(&mut self, stack: ItemStack) {
        self.contents.set_in_place(self.index, stack);
    }
}

/// 官方 `SlotSelector`：`FilteringSelector` 的条件，外面最多套一层 `TrackingSelector`
/// （上限和计数器）。
///
/// Vanilla `SlotSelector`: a `FilteringSelector`'s conditions, wrapped in at most one
/// `TrackingSelector` (limit and counter).
#[derive(Clone)]
struct Selector<'a> {
    non_empty: bool,
    filters: Vec<&'a SlotTransformKind>,
    tracking: Option<(i32, std::rc::Rc<std::cell::Cell<i32>>)>,
}

impl<'a> Selector<'a> {
    /// `SlotSelector.ANY_SLOT`。
    fn any() -> Self {
        Self {
            non_empty: false,
            filters: Vec::new(),
            tracking: None,
        }
    }

    /// `SlotSelector.tracking(ANY_SLOT 或 NON_EMPTY_SLOTS, counter)`：上限 `Integer.MAX_VALUE`。
    fn tracking(non_empty: bool, counter: std::rc::Rc<std::cell::Cell<i32>>) -> Self {
        Self {
            non_empty,
            filters: Vec::new(),
            tracking: Some((i32::MAX, counter)),
        }
    }

    /// `trySelectSlot`：先看计数到没到上限，再看条件，选中才加一。
    fn try_select(&self, stack: &ItemStack) -> bool {
        if let Some((limit, counter)) = &self.tracking
            && counter.get() >= *limit
        {
            return false;
        }
        if self.non_empty && stack.is_empty() {
            return false;
        }
        if !self.filters.iter().all(|filter| filter.passes(stack)) {
            return false;
        }
        if let Some((_, counter)) = &self.tracking {
            counter.set(counter.get().saturating_add(1));
        }
        true
    }

    /// `filter` / `limit`：`TrackingSelector.limit` 只收紧上限、共用计数器；
    /// `FilteringSelector.limit` 新开一个计数器。
    fn with(&self, kind: &'a SlotTransformKind) -> Self {
        let mut next = self.clone();
        match kind {
            SlotTransformKind::Limit(limit) => {
                next.tracking = match &self.tracking {
                    Some((current, counter)) if limit < current => Some((*limit, counter.clone())),
                    Some(_) => self.tracking.clone(),
                    None => Some((*limit, std::rc::Rc::new(std::cell::Cell::new(0)))),
                };
            }
            filter => next.filters.push(filter),
        }
        next
    }
}

impl SlotNode {
    /// 平铺的编号表达不了这棵树：有 `contents`，或者有范围不读目标自己的槽。
    ///
    /// Flat ids cannot express this tree: it has `contents`, or a range not read from the
    /// target itself.
    pub(crate) fn needs_tree(&self) -> bool {
        match self {
            Self::Slots(_, holder) => *holder != SlotHolder::Container,
            Self::Group(children) => children.iter().any(Self::needs_tree),
            Self::Transform(inner, _) => inner.needs_tree(),
            Self::Contents(..) => true,
        }
    }

    fn reads_executor(&self) -> bool {
        match self {
            Self::Slots(_, holder) => *holder == SlotHolder::This,
            Self::Group(children) => children.iter().any(Self::reads_executor),
            Self::Transform(inner, _) | Self::Contents(inner, _) => inner.reads_executor(),
        }
    }

    fn copies(
        &self,
        stacks: &std::collections::BTreeMap<i32, ItemStack>,
        executor: Option<&std::collections::BTreeMap<i32, ItemStack>>,
        out: &mut Vec<ItemStack>,
    ) {
        match self {
            Self::Slots(ids, holder) => {
                let from = match holder {
                    SlotHolder::Container => Some(stacks),
                    SlotHolder::This => executor,
                    SlotHolder::Absent => None,
                };
                if let Some(from) = from {
                    out.extend(ids.iter().filter_map(|id| from.get(id).cloned()));
                }
            }
            Self::Group(children) => {
                for child in children {
                    child.copies(stacks, executor, out);
                }
            }
            Self::Transform(inner, kind) => {
                let start = out.len();
                inner.copies(stacks, executor, out);
                match kind {
                    SlotTransformKind::Limit(limit) => {
                        let keep = start.saturating_add(usize::try_from(*limit).unwrap_or(0));
                        out.truncate(keep.max(start));
                    }
                    filter => {
                        let mut index = start;
                        while index < out.len() {
                            if filter.passes(&out[index]) {
                                index += 1;
                            } else {
                                out.remove(index);
                            }
                        }
                    }
                }
            }
            Self::Contents(inner, kind) => {
                let mut outer = Vec::new();
                inner.copies(stacks, executor, &mut outer);
                for stack in &outer {
                    out.extend(mc_bamboo_protocol::components::contents::item_copies(
                        stack, *kind,
                    ));
                }
            }
        }
    }

    /// `replaceSlotItems`。
    fn replace(
        &self,
        backend: &mut dyn SlotBackend,
        supply: &mut dyn ItemSupply,
        selector: &Selector<'_>,
    ) -> i32 {
        match self {
            Self::Slots(_, SlotHolder::Absent) => 0,
            Self::Slots(ids, holder) => {
                let mut written = 0i32;
                for &slot in ids {
                    if !supply.has_next() {
                        break;
                    }
                    let Some(now) = backend.get(*holder, slot) else {
                        continue;
                    };
                    if selector.try_select(&now) && backend.set(*holder, slot, supply.next()) {
                        written = written.wrapping_add(1);
                    }
                }
                written
            }
            Self::Group(children) => children.iter().fold(0i32, |total, child| {
                total.wrapping_add(child.replace(backend, supply, selector))
            }),
            Self::Transform(inner, kind) => inner.replace(backend, supply, &selector.with(kind)),
            Self::Contents(inner, kind) => {
                // `FlatMapped.replaceSlotItems`：外层用 `ANY_SLOT` 逐格走一遍，每格物品的
                // 容器组件按原来的选择器放。
                // `FlatMapped.replaceSlotItems`: the outer slots are walked with `ANY_SLOT`, and
                // each item's container component is filled with the original selector.
                let mut written = 0i32;
                inner.modify(backend, &Selector::any(), &mut |outer| {
                    written =
                        written.wrapping_add(replace_component(outer, *kind, supply, selector));
                });
                written
            }
        }
    }

    /// `modifySlots`。
    fn modify(
        &self,
        backend: &mut dyn SlotBackend,
        selector: &Selector<'_>,
        consumer: &mut dyn FnMut(&mut dyn Access),
    ) {
        match self {
            Self::Slots(_, SlotHolder::Absent) => {}
            Self::Slots(ids, holder) => {
                for &slot in ids {
                    let Some(now) = backend.get(*holder, slot) else {
                        continue;
                    };
                    if selector.try_select(&now) {
                        consumer(&mut TopAccess {
                            backend: &mut *backend,
                            holder: *holder,
                            slot,
                        });
                    }
                }
            }
            Self::Group(children) => {
                for child in children {
                    child.modify(backend, selector, consumer);
                }
            }
            Self::Transform(inner, kind) => inner.modify(backend, &selector.with(kind), consumer),
            Self::Contents(inner, kind) => {
                inner.modify(backend, &Selector::any(), &mut |outer| {
                    with_component(outer, *kind, |contents| {
                        let mut index = 0;
                        while index < contents.len() {
                            if selector.try_select(&contents.get(index)) {
                                consumer(&mut NestedAccess {
                                    contents: &mut *contents,
                                    index,
                                });
                            }
                            index += 1;
                        }
                    });
                });
            }
        }
    }
}

/// 官方 `ComponentSlotCollection`：取 `getOrDefault(组件, 空).asMutable()`，改完写回这件物品。
/// 空物品在官方是全局的 `ItemStack.EMPTY`，往它上面写组件不会让这一格变得不空；这里照样
/// 算数，但不往空格里写。
///
/// Vanilla `ComponentSlotCollection`: `getOrDefault(component, empty).asMutable()`, written
/// back into the item afterwards. An empty item is vanilla's shared `ItemStack.EMPTY`, and
/// writing a component onto it never makes the slot non-empty; counts still happen here, but
/// nothing is written into an empty slot.
fn with_component<R>(
    outer: &mut dyn Access,
    kind: mc_bamboo_protocol::components::contents::ContentsKind,
    body: impl FnOnce(&mut mc_bamboo_protocol::components::contents::Contents) -> R,
) -> R {
    let mut stack = outer.get();
    let mut contents = mc_bamboo_protocol::components::contents::Contents::of(&stack, kind);
    let result = body(&mut contents);
    if !stack.is_empty() {
        contents.write_back(&mut stack);
        outer.set_in_place(stack);
    }
    result
}

/// `ComponentSlotCollection.replaceSlotItems`：已有的格按 `SimpleMutableContainer` 逐格放，
/// 剩下的按 `GrowableMutableContainer` 往后加格。
///
/// `ComponentSlotCollection.replaceSlotItems`: existing slots are filled like
/// `SimpleMutableContainer`, then new slots are appended like `GrowableMutableContainer`.
fn replace_component(
    outer: &mut dyn Access,
    kind: mc_bamboo_protocol::components::contents::ContentsKind,
    supply: &mut dyn ItemSupply,
    selector: &Selector<'_>,
) -> i32 {
    with_component(outer, kind, |contents| {
        let mut written = 0i32;
        let mut index = 0;
        while index < contents.len() && supply.has_next() {
            if selector.try_select(&contents.get(index)) && contents.set_item(index, supply.next())
            {
                written = written.wrapping_add(1);
            }
            index += 1;
        }
        while supply.has_next()
            && contents.can_insert_new_slots()
            && selector.try_select(&ItemStack::empty())
            && add_slot_with_item(contents, supply)
        {
            written = written.wrapping_add(1);
        }
        written
    })
}

/// 官方 `addSlotWithItem`：收纳袋和弹药先 `findNextNonEmpty`，收纳袋还要装得下。
///
/// Vanilla `addSlotWithItem`: bundles and ammunition first `findNextNonEmpty`, and a bundle
/// must have room.
fn add_slot_with_item(
    contents: &mut mc_bamboo_protocol::components::contents::Contents,
    supply: &mut dyn ItemSupply,
) -> bool {
    if contents.adds_only_non_empty() && !supply.find_next_non_empty() {
        return false;
    }
    if !contents.accepts(&supply.peek()) {
        return false;
    }
    contents.push(supply.next());
    true
}

/// 物品种类、标签或通配符，以及可选的组件条件。
///
/// Item type, tag or wildcard with optional component tests.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemPredicateInput {
    Any,
    Item(&'static Item),
    Tag {
        tag: String,
        item_ids: Vec<i32>,
    },
    Components(
        Box<Self>,
        std::sync::Arc<crate::argument::item::ItemConditions>,
    ),
}

impl ItemPredicateInput {
    /// 对槽位里的完整物品堆求值。
    ///
    /// Match the full stack from the slot.
    pub fn test(&self, stack: &mc_bamboo_protocol::item::ItemStack) -> bool {
        match self {
            Self::Any => true,
            Self::Item(expected) => mc_bamboo_loot::item_name(stack.item) == Some(expected.name),
            Self::Tag { item_ids, .. } => item_ids.contains(&stack.item),
            Self::Components(base, conditions) => base.test(stack) && conditions.matches(stack),
        }
    }
}

/// 官方 `ParticleArgument` 的结果：类型 ID、注册名，以及 `ParticleTypes.STREAM_CODEC` 的选项字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParticleInput {
    pub id: i32,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// 官方 `MessageArgument.Message`。`text` 是整段原文，`parts` 是选择器所在的位置。
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub text: String,
    pub parts: Vec<MessagePart>,
}

/// 计分项准则。`hearts` 为真时默认渲染成心。
///
/// An objective criterion. `hearts` means the default render type is hearts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectiveCriteria {
    pub name: String,
    pub read_only: bool,
    pub hearts: bool,
}

/// 官方 `OperationArgument` 的九种运算。
///
/// The nine operations of official `OperationArgument`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreOperation {
    Assign,
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Min,
    Max,
    Swap,
}

/// 计分板显示位置，id 跟官方 `DisplaySlot` 一致。
///
/// A scoreboard display slot. The id matches official `DisplaySlot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySlot(pub u8);

impl DisplaySlot {
    const NAMES: [&'static str; 19] = [
        "list",
        "sidebar",
        "below_name",
        "sidebar.team.black",
        "sidebar.team.dark_blue",
        "sidebar.team.dark_green",
        "sidebar.team.dark_aqua",
        "sidebar.team.dark_red",
        "sidebar.team.dark_purple",
        "sidebar.team.gold",
        "sidebar.team.gray",
        "sidebar.team.dark_gray",
        "sidebar.team.blue",
        "sidebar.team.green",
        "sidebar.team.aqua",
        "sidebar.team.red",
        "sidebar.team.light_purple",
        "sidebar.team.yellow",
        "sidebar.team.white",
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .position(|slot| *slot == name)
            .map(|id| Self(id as u8))
    }

    pub fn name(self) -> &'static str {
        Self::NAMES.get(self.0 as usize).copied().unwrap_or("list")
    }

    pub fn suggestions() -> &'static [&'static str] {
        &Self::NAMES
    }
}

/// 队伍颜色，id 跟官方 `TeamColor` 一致。
///
/// A team color. The id matches official `TeamColor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeamColorId(pub u8);

impl TeamColorId {
    const NAMES: [&'static str; 16] = [
        "black",
        "dark_blue",
        "dark_green",
        "dark_aqua",
        "dark_red",
        "dark_purple",
        "gold",
        "gray",
        "dark_gray",
        "blue",
        "green",
        "aqua",
        "red",
        "light_purple",
        "yellow",
        "white",
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .position(|color| *color == name)
            .map(|id| Self(id as u8))
    }

    pub fn name(self) -> &'static str {
        Self::NAMES.get(self.0 as usize).copied().unwrap_or("white")
    }

    pub fn suggestions() -> &'static [&'static str] {
        &Self::NAMES
    }
}

/// 记分板名字。`*`、一段文字或一个选择器，执行时再决定是玩家还是纯名字。
///
/// A score holder. `*`, a piece of text, or a selector. Execution decides whether
/// it is a player or a name-only holder.
#[derive(Debug, Clone, PartialEq)]
pub enum ScoreHolderSpec {
    Wildcard,
    Text(String),
    Selector(Box<EntitySelector>),
}

/// 消息里的一段实体选择器。位置是字符下标，从消息开头算。
#[derive(Debug, Clone, PartialEq)]
pub struct MessagePart {
    pub start: usize,
    pub end: usize,
    pub selector: EntitySelector,
}

/// 官方 `GameProfileArgument.Result`：一个玩家名，或者一个只选玩家的选择器。
///
/// Official `GameProfileArgument.Result`: a player name, or a players-only selector.
#[derive(Debug, Clone, PartialEq)]
pub enum GameProfileInput {
    Name(String),
    Selector(Box<EntitySelector>),
}

/// 所有参数类型的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Integer(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Entity(Box<EntitySelector>),
    GameProfile(GameProfileInput),
    BlockPos(Coordinates),
    Vec3(Coordinates),
    /// 官方 `Vec2Argument.vec2()` 的两个水平坐标。`y` 是 `z`。
    ///
    /// The two horizontal coordinates of vanilla `Vec2Argument.vec2()`. `y` is `z`.
    Vec2([WorldCoordinate; 2]),
    Rotation(Rotation),
    BlockState(BlockStateInput),
    BlockPredicate(BlockPredicateInput),
    Item(ItemInput),
    ItemPredicate(ItemPredicateInput),
    SlotSource(SlotSourceInput),
    Message(Message),
    /// 官方 `ComponentArgument` 解析出的 SNBT 标签，交给网络层的组件 `Codec` 校验。
    Component(Tag),
    /// 官方 `ParticleArgument` 的结果：注册表 ID、名字和选项的线上字节。
    Particle(ParticleInput),
    GameMode(GameMode),
    EntityAnchor(EntityAnchor),
    Time(i32),
    /// 官方 `MinMaxBounds.Ints`，`/random` 的范围参数。
    IntBounds {
        min: Option<i32>,
        max: Option<i32>,
    },
    /// 官方 `MinMaxBounds.Doubles`，`RangeArgument.floatRange()` 的结果。
    ///
    /// The official `MinMaxBounds.Doubles`, the result of `RangeArgument.floatRange()`.
    DoubleBounds(NumberBounds<f64>),
    Criteria(ObjectiveCriteria),
    Operation(ScoreOperation),
    DisplaySlot(DisplaySlot),
    ScoreHolder(ScoreHolderSpec),
    /// 已经校验过的样式标签。
    ///
    /// A style tag that has already been checked.
    Style(mc_bamboo_nbt::Tag),
    TeamColor(TeamColorId),
    /// 官方 `CompoundTagArgument` 读到的复合标签。
    Nbt(mc_bamboo_nbt::Tag),
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_integer(&self) -> Option<i32> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_long(&self) -> Option<i64> {
        match self {
            Self::Long(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f32> {
        match self {
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_double(&self) -> Option<f64> {
        match self {
            Self::Double(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_entity(&self) -> Option<&EntitySelector> {
        match self {
            Self::Entity(value) => Some(value.as_ref()),
            _ => None,
        }
    }

    pub fn as_game_profile(&self) -> Option<&GameProfileInput> {
        match self {
            Self::GameProfile(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_block_pos(&self) -> Option<Coordinates> {
        match self {
            Self::BlockPos(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_vec3(&self) -> Option<Coordinates> {
        match self {
            Self::Vec3(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_vec2(&self) -> Option<[WorldCoordinate; 2]> {
        match self {
            Self::Vec2(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_rotation(&self) -> Option<Rotation> {
        match self {
            Self::Rotation(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_block_state(&self) -> Option<&BlockStateInput> {
        match self {
            Self::BlockState(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_block_predicate(&self) -> Option<&BlockPredicateInput> {
        match self {
            Self::BlockPredicate(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_item(&self) -> Option<&ItemInput> {
        match self {
            Self::Item(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_item_predicate(&self) -> Option<&ItemPredicateInput> {
        match self {
            Self::ItemPredicate(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_message(&self) -> Option<&Message> {
        match self {
            Self::Message(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_component(&self) -> Option<&Tag> {
        match self {
            Self::Component(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_particle(&self) -> Option<&ParticleInput> {
        match self {
            Self::Particle(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_game_mode(&self) -> Option<GameMode> {
        match self {
            Self::GameMode(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_entity_anchor(&self) -> Option<EntityAnchor> {
        match self {
            Self::EntityAnchor(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_time(&self) -> Option<i32> {
        match self {
            Self::Time(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_int_bounds(&self) -> Option<(Option<i32>, Option<i32>)> {
        match self {
            Self::IntBounds { min, max } => Some((*min, *max)),
            _ => None,
        }
    }

    pub fn as_double_bounds(&self) -> Option<NumberBounds<f64>> {
        match self {
            Self::DoubleBounds(bounds) => Some(*bounds),
            _ => None,
        }
    }

    pub fn as_criteria(&self) -> Option<&ObjectiveCriteria> {
        match self {
            Self::Criteria(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_operation(&self) -> Option<ScoreOperation> {
        match self {
            Self::Operation(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_display_slot(&self) -> Option<DisplaySlot> {
        match self {
            Self::DisplaySlot(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_score_holder(&self) -> Option<&ScoreHolderSpec> {
        match self {
            Self::ScoreHolder(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_component_tag(&self) -> Option<&Tag> {
        self.as_component()
    }

    pub fn as_nbt(&self) -> Option<&mc_bamboo_nbt::Tag> {
        match self {
            Self::Nbt(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_style_tag(&self) -> Option<&mc_bamboo_nbt::Tag> {
        match self {
            Self::Style(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_team_color(&self) -> Option<TeamColorId> {
        match self {
            Self::TeamColor(value) => Some(*value),
            _ => None,
        }
    }
}

/// 官方 `Mth.wrapDegrees(float)`。
pub fn wrap_degrees(angle: f32) -> f32 {
    let mut normalized = angle % 360.0;
    if normalized >= 180.0 {
        normalized -= 360.0;
    }
    if normalized < -180.0 {
        normalized += 360.0;
    }
    normalized
}

/// 从注册名里去掉 `minecraft:`，官方显示物品、方块名时用这个形式。
pub fn short_name(identifier: &Identifier) -> String {
    if identifier.namespace() == "minecraft" {
        identifier.path().to_owned()
    } else {
        identifier.to_registry_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_modes_follow_the_official_names() {
        assert_eq!(GameMode::by_name("creative"), Some(GameMode::Creative));
        assert_eq!(GameMode::by_name("Creative"), None);
        assert_eq!(GameMode::by_id(3), GameMode::Spectator);
        assert_eq!(GameMode::by_id(9), GameMode::Survival);
        assert_eq!(GameMode::Adventure.id(), 2);
    }

    #[test]
    fn bounds_accept_open_ends() {
        let range = NumberBounds {
            min: Some(2.0),
            max: None,
        };
        assert!(range.contains(2.0));
        assert!(!range.contains(1.5));
        let exact = NumberBounds {
            min: Some(4),
            max: Some(4),
        };
        assert!(exact.contains(4));
        assert!(!exact.contains(5));
    }

    #[test]
    fn world_coordinates_are_relative_when_asked() {
        assert_eq!(WorldCoordinate::absolute(3.0).get(10.0), 3.0);
        let relative = WorldCoordinate {
            relative: true,
            value: 0.0,
        };
        assert_eq!(relative.get(10.0), 10.0);
    }

    #[test]
    fn entity_anchors_follow_the_official_names() {
        assert_eq!(EntityAnchor::by_name("feet"), Some(EntityAnchor::Feet));
        assert_eq!(EntityAnchor::by_name("eyes"), Some(EntityAnchor::Eyes));
        assert_eq!(EntityAnchor::by_name("Eyes"), None);
    }

    #[test]
    fn wrap_degrees_matches_mth() {
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert_eq!(wrap_degrees(45.0), 45.0);
    }
}
