//! 官方 `Level` 里和方块有关的部分：`setBlock`、`destroyBlock`、邻居更新、计划刻。
//!
//! `Behaviour` 的方法都通过 [`World`] 读写世界。方法名和官方相同，要对照时直接搜官方的名字。

pub mod block_push;

use crate::entity::hooks::{RideReason, Subject};
use std::{
    borrow::{BorrowMut, Cow},
    collections::VecDeque,
};

use mc_bamboo_core::{
    BlockPos, ChunkPos, Direction, Hand, LightLayer, Vec3, mth, sign::SignContent,
};
use mc_bamboo_data::{Block, BlockAncestor, CollisionShapeKind, blocks, sounds};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;
use tracing::{error, warn};

use crate::{
    InteractionResult,
    behaviour::machines::{PistonMoving, ShulkerBoxEntity, open_support_shape},
    block_entity::{self, BlockEntity, BlockEvent},
    context::BlockHit,
    entity::{Entity, EntityPublic, EntityUid, PrimedTnt, ctx::ThrottlePlan, minecart},
    fluid::Fluid,
    level::{Effect, LecternFacts, Level, Observation, Trigger},
    random::LegacyRandom,
    shape::{self, CollisionContext},
    state::{BlockState, FACING, FluidState, POWER, SupportType, WATERLOGGED},
    ticks::{BlockTicks, TickPriority},
    wire_memo::{WireInputs, WireMemo},
};

/// 缓存重放用的一组 `PistonMoving` 字段，避免重放入口带七八个参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PistonReplayFacts {
    pub pos: BlockPos,
    pub moved_state: BlockState,
    pub direction: u8,
    pub extending: bool,
    pub source: bool,
    pub progress: u32,
    pub progress_o: u32,
}

/// `Block.UPDATE_NEIGHBORS`。
pub const UPDATE_NEIGHBORS: u32 = 1;
/// `Block.UPDATE_CLIENTS`。
pub const UPDATE_CLIENTS: u32 = 2;
/// `Block.UPDATE_INVISIBLE`。
pub const UPDATE_INVISIBLE: u32 = 4;
/// `Block.UPDATE_IMMEDIATE`。
pub const UPDATE_IMMEDIATE: u32 = 8;
/// `Block.UPDATE_KNOWN_SHAPE`。
pub const UPDATE_KNOWN_SHAPE: u32 = 16;
/// `Block.UPDATE_SUPPRESS_DROPS`。
pub const UPDATE_SUPPRESS_DROPS: u32 = 32;
/// `Block.UPDATE_MOVE_BY_PISTON`。
pub const UPDATE_MOVE_BY_PISTON: u32 = 64;
/// `Block.UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE`。
pub const UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE: u32 = 128;
/// `Block.UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`。
pub const UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS: u32 = 256;
/// `Block.UPDATE_SKIP_ON_PLACE`。
pub const UPDATE_SKIP_ON_PLACE: u32 = 512;
/// `Block.UPDATE_NONE`。
pub const UPDATE_NONE: u32 = UPDATE_INVISIBLE | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS;
/// `Block.UPDATE_ALL`。
pub const UPDATE_ALL: u32 = UPDATE_NEIGHBORS | UPDATE_CLIENTS;
/// `Block.UPDATE_ALL_IMMEDIATE`。
pub const UPDATE_ALL_IMMEDIATE: u32 = UPDATE_ALL | UPDATE_IMMEDIATE;
/// `Block.UPDATE_SKIP_ALL_SIDEEFFECTS`。
pub const UPDATE_SKIP_ALL_SIDEEFFECTS: u32 = UPDATE_KNOWN_SHAPE
    | UPDATE_SUPPRESS_DROPS
    | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS
    | UPDATE_SKIP_ON_PLACE;
/// `Block.UPDATE_LIMIT`：形状更新最多连锁这么多层。
pub const UPDATE_LIMIT: u32 = 512;

/// `Level.isRainingAt(pos)` 直接对着 [`Level`]：手里没有 [`World`]（比如正借着玩家表）时用，
/// 判法和 [`World::is_raining_at`] 一样。
///
/// `Level.isRainingAt(pos)` against a [`Level`] directly, for callers without a [`World`]
/// (holding the player table, say); the same test as [`World::is_raining_at`].
pub fn level_is_raining_at(level: &(impl Level + ?Sized), pos: BlockPos) -> bool {
    if !level.block_weather().is_raining() || !level.can_see_sky(pos) {
        return false;
    }
    if level.heightmap_y(pos) > pos.y {
        return false;
    }
    level.precipitation_facts(pos).precipitation == crate::weather::Precipitation::Rain
}

/// `BlockBehaviour.UPDATE_SHAPE_ORDER`。
const UPDATE_SHAPE_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::North,
    Direction::South,
    Direction::Down,
    Direction::Up,
];
/// `NeighborUpdater.UPDATE_ORDER`，和形状更新的顺序不同。
const NEIGHBOR_UPDATE_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
];

/// `server.properties` 的 `max-chained-neighbor-updates` 默认值。
pub const MAX_CHAINED_NEIGHBOR_UPDATES: i32 = 1_000_000;
/// `Level.isInWorldBoundsHorizontal` 的边界。
const WORLD_BOUND: i32 = 30_000_000;
/// `ChunkPos.isValid` 的边界，单位是区块。
const VALID_CHUNK_BOUND: i32 = 2_097_061;

/// `ItemStack.causeUseVibration` 的组件判定：`use_effects` 存在且 `interact_vibrations` 为真。
/// 空栈的 `getComponents` 是空表（空气的原型里也有 `use_effects`，但读不到），所以不发。
///
/// The component check in `ItemStack.causeUseVibration`. An empty stack's `getComponents`
/// is the empty map (air's prototype has `use_effects`, but it is never read), so nothing
/// is emitted.
pub fn use_vibrations(stack: &mc_bamboo_protocol::item::ItemStack) -> bool {
    !stack.is_empty()
        && matches!(
            mc_bamboo_protocol::components::defaults::resolve(
                stack.item,
                &stack.patch(),
                mc_bamboo_data::registries::data_component_type::USE_EFFECTS,
            ),
            Some(mc_bamboo_protocol::components::ComponentValue::UseEffects {
                interact_vibrations: true,
                ..
            })
        )
}

/// 官方 `Level.playSound(null, pos, ...)` 用的坐标：方块的中心。
pub fn block_center_public(pos: BlockPos) -> Vec3 {
    block_center(pos)
}

fn block_center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

/// [`World::hurt_vehicle`] 的直接伤害者是投射物（`getDirectEntity() instanceof Projectile`）时
/// TNT 矿车要读的两件事。
///
/// What a TNT minecart reads from a projectile direct entity in [`World::hurt_vehicle`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VehicleHitProjectile {
    /// `Projectile.isOnFire()`。
    pub(crate) on_fire: bool,
    /// 投射物是 `AbstractArrow`（箭、三叉戟）时的 `getDeltaMovement().lengthSqr()`。
    ///
    /// `getDeltaMovement().lengthSqr()` when the projectile is an `AbstractArrow`.
    pub(crate) arrow_speed_sqr: Option<f64>,
}

/// 载具受到一次伤害后，按顺序写入世界的效果。
/// World effects of one accepted hit on a vehicle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleDamage {
    pub(crate) removed: Option<bool>,
    primed: bool,
    primed_quietly: bool,
    container: bool,
}

impl VehicleDamage {
    pub(crate) fn apply(
        entity: &mut Entity,
        source: &crate::entity::mob::DamageSource,
        amount: f32,
        projectile: Option<VehicleHitProjectile>,
        tnt_explodes: bool,
    ) -> Option<Self> {
        use crate::entity::{EntityKind, minecart::MinecartKind};
        let (is_tnt, invulnerable) = match &entity.kind {
            EntityKind::Boat(boat) => (false, boat.invulnerable),
            EntityKind::Minecart(cart) => (cart.kind() == MinecartKind::Tnt, cart.invulnerable),
            _ => return None,
        };
        let creative = source.creative_player;
        if invulnerable && !source.kind.bypasses_invulnerability() && !creative {
            return None;
        }
        entity.mark_hurt_sync();
        let damage = match &mut entity.kind {
            EntityKind::Boat(boat) => {
                boat.hurt_dir = -boat.hurt_dir;
                boat.hurt_time = 10;
                boat.damage += amount * 10.0;
                boat.damage
            }
            EntityKind::Minecart(cart) => {
                cart.hurt_dir = -cart.hurt_dir;
                cart.hurt_time = 10;
                cart.damage += amount * 10.0;
                cart.damage
            }
            _ => unreachable!("只剩船和矿车"),
        };
        // `MinecartTNT.damageSourceIgnitesTnt`：直接伤害者是投射物时只看它 `isOnFire()`，
        // 否则看 `#is_fire` / `#is_explosion`。
        // `MinecartTNT.damageSourceIgnitesTnt`: a projectile direct entity decides by
        // `isOnFire()` alone; otherwise `#is_fire` or `#is_explosion`.
        let ignites = is_tnt
            && projectile.map_or_else(
                || source.kind.is_fire() || source.kind.is_explosion(),
                |p| p.on_fire,
            );
        let destroy = (!creative && damage > 40.0) || ignites;
        let mut primed = false;
        // `primeFuse`：`isSilent()` 时不放 `TNT_PRIMED`。 / Quiet when the cart is silent.
        let mut primed_quietly = false;
        let removed = if destroy && is_tnt {
            // `MinecartTNT.destroy`：被点燃或水平速度够快时只点引信、不掉物品。
            // `MinecartTNT.destroy`: ignited or fast enough, it only primes the fuse.
            let horizontal = entity.delta.x * entity.delta.x + entity.delta.z * entity.delta.z;
            if ignites || horizontal >= f64::from(0.01_f32) {
                if let EntityKind::Minecart(cart) = &mut entity.kind
                    && cart.fuse < 0
                {
                    // `primeFuse` 受 `TNT_EXPLODES` 门控，之后无条件重抽短引信。
                    // `primeFuse` is gated by `TNT_EXPLODES`; the short fuse is drawn regardless.
                    if tnt_explodes {
                        cart.fuse = 80;
                        primed = true;
                        primed_quietly = cart.silent;
                    }
                    let first = entity.random.next_int_bounded(20);
                    let second = entity.random.next_int_bounded(20);
                    cart.fuse = first + second;
                }
                None
            } else {
                Some(true)
            }
        } else if destroy {
            Some(true)
        } else if creative {
            Some(false)
        } else {
            None
        };
        let container = matches!(&entity.kind, EntityKind::Boat(b) if b.chest.is_some())
            || matches!(&entity.kind, EntityKind::Minecart(c) if c.is_container());
        Some(Self {
            removed,
            primed,
            primed_quietly,
            container,
        })
    }
}

/// `ClipContext.Fluid` 里用得到的两种：射线穿过所有流体，或者停在源头上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipFluid {
    None,
    SourceOnly,
    /// `ClipContext.Fluid.ANY`：任何流体（含流动水）都算命中，船放置用它。
    ///
    /// `ClipContext.Fluid.ANY`: any fluid, including flowing water, counts as a
    /// hit. Boat placement uses it.
    Any,
}

/// `CollectingNeighborUpdater` 的一项更新。
#[derive(Debug, Clone, Copy)]
enum NeighborUpdate {
    /// `ShapeUpdate`。
    Shape {
        direction: Direction,
        neighbor_state: BlockState,
        pos: BlockPos,
        neighbor_pos: BlockPos,
        flags: u32,
        limit: u32,
    },
    /// `SimpleNeighborUpdate`：执行时才读这一格的状态。
    Simple {
        pos: BlockPos,
        block: &'static Block,
    },
    /// `FullNeighborUpdate`：状态在排队时就定了。
    Full {
        state: BlockState,
        pos: BlockPos,
        block: &'static Block,
    },
    /// `MultiNeighborUpdate`：六个邻居按顺序更新，中途可以被更深的一层打断。
    Multi {
        source_pos: BlockPos,
        source_block: &'static Block,
        skip: Option<Direction>,
        next: usize,
    },
}

/// 下一步要执行的一次更新。
#[derive(Debug, Clone, Copy)]
enum UpdateStep {
    Shape {
        direction: Direction,
        neighbor_state: BlockState,
        pos: BlockPos,
        neighbor_pos: BlockPos,
        flags: u32,
        limit: u32,
    },
    /// `state` 是 `None` 时执行的时候才读。
    Neighbor {
        state: Option<BlockState>,
        pos: BlockPos,
        block: &'static Block,
    },
}

impl NeighborUpdate {
    /// `runNext` 里除了执行以外的部分：取出下一步，返回值的第二项是这项更新还有没有下一步。
    fn advance(&mut self) -> (UpdateStep, bool) {
        match *self {
            Self::Shape {
                direction,
                neighbor_state,
                pos,
                neighbor_pos,
                flags,
                limit,
            } => {
                let step = UpdateStep::Shape {
                    direction,
                    neighbor_state,
                    pos,
                    neighbor_pos,
                    flags,
                    limit,
                };
                (step, false)
            }
            Self::Simple { pos, block } => (
                UpdateStep::Neighbor {
                    state: None,
                    pos,
                    block,
                },
                false,
            ),
            Self::Full { state, pos, block } => (
                UpdateStep::Neighbor {
                    state: Some(state),
                    pos,
                    block,
                },
                false,
            ),
            Self::Multi {
                source_pos,
                source_block,
                skip,
                ref mut next,
            } => {
                let direction = NEIGHBOR_UPDATE_ORDER[*next];
                *next = skip_direction(*next + 1, skip);
                let step = UpdateStep::Neighbor {
                    state: None,
                    pos: source_pos.relative(direction),
                    block: source_block,
                };
                (step, *next < NEIGHBOR_UPDATE_ORDER.len())
            }
        }
    }
}

/// 官方 `affectNeighborsAfterRemoval(state, level, pos, movedByPiston)` 里，这几类方块在
/// `movedByPiston` 为真时整个方法什么都不做：铁轨、中继器和比较器、压力板、按钮、拉杆、
/// 红石火把、红石线、绊线和绊线钩。其余的覆写不看这个参数。能被活塞带着走的只有铁轨，
/// 别的几类在推动里是被弹掉的，那条路活塞自己传的是假。
///
/// In vanilla `affectNeighborsAfterRemoval(state, level, pos, movedByPiston)` these classes do
/// nothing at all when `movedByPiston` is set: rails, diodes, pressure plates, buttons, levers,
/// redstone torches, redstone wire, tripwire and tripwire hooks. Every other override ignores
/// the flag. Only rails can actually ride a piston; the others are popped, and that path
/// passes `false` from the piston itself.
fn skips_removal_updates_when_moved(old: BlockState) -> bool {
    [
        BlockAncestor::BaseRailBlock,
        BlockAncestor::DiodeBlock,
        BlockAncestor::BasePressurePlateBlock,
        BlockAncestor::ButtonBlock,
        BlockAncestor::LeverBlock,
        BlockAncestor::RedstoneTorchBlock,
        BlockAncestor::RedstoneWireBlock,
        BlockAncestor::TripWireBlock,
        BlockAncestor::TripWireHookBlock,
    ]
    .into_iter()
    .any(|class| old.is_a(class))
}

/// 跳过官方要跳过的那个方向。
fn skip_direction(index: usize, skip: Option<Direction>) -> usize {
    if NEIGHBOR_UPDATE_ORDER.get(index).copied() == skip && skip.is_some() {
        index + 1
    } else {
        index
    }
}

/// `CollectingNeighborUpdater` 的队列。
///
/// 更新分层执行：一次更新引起的新更新先收集在 `added_this_layer`，这一步做完后倒着压进栈，
/// 所以新更新比同一层后面的更新先执行，新更新之间保持加入的顺序。
#[derive(Debug, Default)]
struct NeighborQueue {
    stack: Vec<NeighborUpdate>,
    added_this_layer: Vec<NeighborUpdate>,
    count: u32,
    /// 这一串更新的链长上限（[`Level::max_chained_neighbor_updates`]），一串开头读一次；
    /// 负数不限。
    ///
    /// This run's chain limit ([`Level::max_chained_neighbor_updates`]), read once when a
    /// run starts; negative means unlimited.
    limit: i32,
}

/// 方块实体不在表里时不能读它。这些检查先排着，放回去之后按请求顺序再跑。
///
/// These checks need a block entity that is out of the map. They run, in request order, after
/// that entity is put back.
#[derive(Clone, Copy)]
pub(crate) enum DeferredRead {
    /// `updateNeighbourForOutputSignal`。源格子的实体被拿着。
    ///
    /// `updateNeighbourForOutputSignal` while the source cell's entity is out of the map.
    OutputSignal {
        pos: BlockPos,
        block: &'static Block,
    },
    /// 比较器 `neighborChanged`。输入要读被拿着的熔炉或酿造台。
    ///
    /// Comparator `neighborChanged`. Its input would read a furnace or brewing stand that is out.
    ComparatorNeighbor {
        pos: BlockPos,
        source: &'static Block,
    },
    /// 比较器 `setPlacedBy`。
    ///
    /// Comparator `setPlacedBy`.
    ComparatorPlaced { pos: BlockPos },
    /// 比较器 `refreshOutputState`。
    ///
    /// Comparator `refreshOutputState`.
    ComparatorRefresh { pos: BlockPos },
    /// 潜影盒 `doNeighborUpdates`。打开时的形状在方块实体上。
    ///
    /// Shulker `doNeighborUpdates`. The open shape lives on the block entity.
    ShulkerNeighbors { pos: BlockPos },
    /// 邻居看见更新后的盖子，再按这次开盖扫过的范围推实体。
    /// Neighbours see the new lid shape before entities in its swept area move.
    ShulkerPush {
        pos: BlockPos,
        facing: Direction,
        old: f32,
        new: f32,
    },
}

impl DeferredRead {
    fn pos(self) -> BlockPos {
        match self {
            Self::OutputSignal { pos, .. }
            | Self::ComparatorNeighbor { pos, .. }
            | Self::ComparatorPlaced { pos }
            | Self::ComparatorRefresh { pos }
            | Self::ShulkerNeighbors { pos }
            | Self::ShulkerPush { pos, .. } => pos,
        }
    }

    fn is_blocked(self, world: &World) -> bool {
        match self {
            Self::OutputSignal { pos, .. }
            | Self::ShulkerNeighbors { pos }
            | Self::ShulkerPush { pos, .. } => world.block_entity_is_taken(pos),
            Self::ComparatorNeighbor { pos, .. }
            | Self::ComparatorPlaced { pos }
            | Self::ComparatorRefresh { pos } => {
                crate::behaviour::machines::comparator_reads_taken_entity(world, pos)
            }
        }
    }

    fn run(self, world: &mut World) {
        match self {
            Self::OutputSignal { pos, block } => {
                world.update_neighbour_for_output_signal(pos, block);
            }
            Self::ComparatorNeighbor { pos, source } => {
                let state = world.block_state(pos);
                if state.is(blocks::COMPARATOR) {
                    state.neighbor_changed(world, pos, source);
                }
            }
            Self::ComparatorPlaced { pos } => {
                crate::behaviour::machines::resume_comparator_placed(world, pos);
            }
            Self::ComparatorRefresh { pos } => {
                crate::behaviour::machines::resume_comparator_refresh(world, pos);
            }
            Self::ShulkerPush {
                pos,
                facing,
                old,
                new,
            } => {
                crate::behaviour::machines::push_shulker_lid(world, pos, facing, old, new);
            }
            Self::ShulkerNeighbors { pos } => {
                crate::behaviour::machines::apply_shulker_neighbor_updates(world, pos);
            }
        }
    }
}

/// 可跨游戏层命令继续的精确实体刻，名单和降频计划只取一次。
/// A precise entity tick with a fixed roster and plans across game-layer commands.
pub struct EntityTicks {
    rows: RootList,
    plans: Vec<crate::entity::ctx::ThrottlePlan>,
    carts: CartPause,
}

type TickList = std::iter::Enumerate<std::vec::IntoIter<EntityUid>>;

/// 根实体名单：uid 和本刻开头的行号提示，8 字节一项。
/// The root roster: uid and the row hint from the start of the tick, eight bytes each.
type RootList = std::iter::Enumerate<std::vec::IntoIter<(EntityUid, u32)>>;

/// 没有行号提示（玩家载具树的根）。 / No row hint (the roots of player vehicle trees).
const NO_ROW_HINT: u32 = u32::MAX;

#[derive(Default)]
struct CartPause {
    // 有插件要方块变化的记录，每个实体开刻时要说是谁。
    // A plugin wants block changes recorded, so every entity is named as its tick begins.
    logs: bool,
    active: Option<(ThrottlePlan, minecart::PausedCart, Option<Seat>)>,
    // 只有作为乘客的命令矿车中断了遍历才保存沿途尚未跑到的同车乘客。
    // Keep unfinished siblings only when a command cart interrupts a passenger tree.
    siblings: Vec<(EntityUid, TickList)>,
}

struct Seat {
    vehicle: EntityUid,
    index: usize,
}

/// 一次操作期间的世界。
pub struct World<'a> {
    push_source: Option<block_push::PushSource>,
    level: &'a mut dyn Level,
    ticks: &'a mut BlockTicks,
    updates: NeighborQueue,
    debug_neighbors: bool,
    effects: Vec<Effect>,
    /// `BlockItem.place` 刚放下的那一格，官方在这里读物品上的组件，见 [`World::placed_at`]。
    placed_at: Option<BlockPos>,
    /// 这次右键要换给玩家的物品。方块逻辑只记账，游戏层再改物品栏。
    ///
    /// The item this click hands back. Block behaviour only records it; the game layer edits
    /// the inventory.
    item_exchange: Option<crate::item_exchange::ItemExchange>,
    /// 这次右键落到了官方的 `Item.use`（能吃的方块物品放不下），玩家要开始使用手里的物品。
    ///
    /// This click fell through to the official `Item.use` (an edible block item that could not
    /// be placed), so the player starts using the held item.
    starts_using_item: bool,
    /// 这次右键要从方块里拿进物品栏的一堆，比如雕纹书架取出的书。
    ///
    /// A stack this click moves from a block into the inventory, such as a book
    /// taken from a chiseled bookshelf.
    gained: Option<mc_bamboo_protocol::item::ItemStack>,
    /// `RedstoneWireBlock.shouldSignal`，见 [`World::wire_block_signal`]。
    wire_should_signal: bool,
    /// 这一串邻居更新里算过的红石线输入，见 [`crate::wire_memo`]。
    ///
    /// Redstone wire inputs already worked out in this run of neighbour updates.
    wire_memo: WireMemo,
    /// `ServerLevel.isHandlingTick`：这次操作在世界刻里。
    handling_tick: bool,
    /// 方块实体被拿出去时排进来的比较器读取和潜影盒邻居更新。一层对应一次拿出。
    ///
    /// Comparator reads and shulker neighbour updates queued while a block entity is out of
    /// the map. One frame per take.
    held_reads: Vec<VecDeque<DeferredRead>>,
    /// 只读容器访问 / 漏斗静默写期间压住「关注者叫醒」，见 [`World::peek_container`]。
    quiet: usize,
    /// 静默写真改了容器内容的次数，见 [`World::has_content_writes`]。
    content_writes: usize,
    /// 越界统计开关；`World::new` 问一次 `Level`，之后每次读写只判这个布尔值。
    partition_enabled: bool,
    /// `finalizeSpawn` 里排队的骑士坐骑/骑手，生成入口在实体进表后落地。
    jockeys: Vec<crate::entity::mob::spawn::JockeyRequest>,
    /// 在父实体的 `finalizeSpawn` 里已经造好、跑完 `finalizeSpawn` 的骑手（炽足兽的
    /// 小炽足兽和僵尸猪灵），父实体进表后再进表并骑上去。
    ///
    /// Riders already built and finalized inside the parent's `finalizeSpawn` (the
    /// strider's baby strider and zombified piglin); they join and mount after the parent.
    ready_riders: Vec<crate::entity::Entity>,
    /// 鸡骑士第一支找到的已有载具。
    existing_jockey_vehicle: Option<EntityUid>,
    /// 点不着的着火：目标不在表里（正在 tick 的那个实体，比如打中坐着的末影龙的箭），由它自己
    /// 在 `hurt` 返回以后取走（[`Self::finish_dragon_ignition`]）。
    ///
    /// Ignitions whose target is not in the table (the entity ticking now,
    /// such as an arrow hitting a sitting dragon); it collects them itself.
    unlanded_ignites: Vec<(EntityUid, i32, EntityUid)>,
    /// `Husk.finalizeSpawn` 排队的「尸壳 + 焦骸骑尸壳骆驼」三人组。
    husk_jockey: bool,
    /// `Creeper.droppedSkulls`：这一次操作里已经掉过头颅的闪电苦力怕。苦力怕炸完就被移除，
    /// 所以只需要活过这一次爆炸。
    ///
    /// `Creeper.droppedSkulls`: the powered creepers that already dropped a head during this
    /// operation. A creeper is removed right after exploding, so this only has to outlive
    /// the explosion.
    dropped_skull_creepers: Vec<EntityUid>,
    /// 本次实体阶段落地复核用的名单（[`TickClaims`]），第一次记录时才分配，
    /// [`World::begin_entity_tick`] 清空。`World::new` 只写一个空指针。
    ///
    /// The lists landing rechecks use in this entity phase ([`TickClaims`]), allocated on the
    /// first record and cleared by [`World::begin_entity_tick`]. `World::new` writes one null
    /// pointer.
    tick_claims: Option<Box<TickClaims>>,
    /// 世界方块事件的监听位，`World::new` 从岛的监听表抄一次（[`crate::block_hooks`]）。
    ///
    /// World block change bits, copied from the island's listeners once in `World::new`.
    block_hooks: crate::block_hooks::Mask,
    /// 骨粉事件期间记下每格第一次写之前的状态（[`crate::block_hooks`]），平时为空。
    ///
    /// First pre-write state of each cell while a bone meal event is captured; `None` otherwise.
    pub(crate) capture: Option<Vec<(BlockPos, BlockState)>>,
    /// 正在施骨粉时是 `Some`，里面是用骨粉的玩家（[`crate::block_hooks`] 的树事件读它）。
    ///
    /// `Some` while bone meal is applied, holding its player; read by the tree event.
    pub(crate) bone_meal: Option<Option<EntityUid>>,
}

/// `CollisionGetter.getBlockCollisions`，方块从 `block_at` 读，移动中活塞的形状从
/// `piston_at` 读（没有方块实体时给 `None`，官方给 `Shapes.empty()`）。
///
/// 玩家移动不能借 `World`：`RegionLevel` 借着玩家表。形状顺序和 [`World::block_collisions`] 相同。
///
/// `CollisionGetter.getBlockCollisions`, reading blocks from `block_at` and moving-piston
/// shapes from `piston_at`. Player movement cannot borrow `World`; shape order matches
/// [`World::block_collisions`].
/// `CollisionGetter.getBlockCollisions` 的方块事实：每格的状态，加上 `dynamicShape`
/// 方块按这一格的方块实体现算的形状。`piston_at` 没有实体时是空形状；
/// `shulker_at` 没有实体时给 `None`，官方这时按整格算。
///
/// The block facts for `CollisionGetter.getBlockCollisions`: the state at each cell,
/// plus per-cell shapes from block entities for dynamic-shape blocks. A missing
/// piston entity is an empty shape; a missing shulker entity is a full cube.
pub struct CollisionBlocks<B, P, S> {
    pub block_at: B,
    pub piston_at: P,
    pub shulker_at: S,
}

pub(crate) fn collect_block_collisions<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
) -> Vec<(BlockPos, Vec<shape::Aabb>)>
where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    collect_block_collisions_impl(
        box_,
        context,
        blocks,
        |_, _, _| true,
        mc_bamboo_data::collision_shape_kind,
    )
}

/// 和 [`collect_block_collisions`] 相同，但多一个「这一整段有没有碰撞形状」的判定。
///
/// 只有在扫描盒覆盖整段 16³ 时才问；`has_collision` 返回 false 就整段跳过。
/// 顺序、截断和形状列表完全不变。
///
/// Same as [`collect_block_collisions`] with an optional whole-section predicate.
/// It is consulted only when the scan box covers a whole 16³ section; `false`
/// skips that section. Order, truncation and shape lists are unchanged.
pub(crate) fn collect_block_collisions_with_sections<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
    has_collision: impl FnMut(i32, i32, i32) -> bool,
) -> Vec<(BlockPos, Vec<shape::Aabb>)>
where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    collect_block_collisions_impl(
        box_,
        context,
        blocks,
        has_collision,
        mc_bamboo_data::collision_shape_kind,
    )
}

/// [`collect_block_collisions_with_sections`] 的回调版：同样跳过没有碰撞形状的整段、
/// 同样的扫描顺序，盒只借用到回调返回，不建列表。
///
/// The visiting form of [`collect_block_collisions_with_sections`]: the same
/// whole-section skipping and scan order, with boxes borrowed for the callback
/// instead of collected.
pub(crate) fn visit_block_collisions_with_sections<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
    has_collision: impl FnMut(i32, i32, i32) -> bool,
    mut visit: impl FnMut(BlockPos, &[shape::Aabb]),
) where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    visit_block_collisions_impl(
        box_,
        context,
        blocks,
        has_collision,
        mc_bamboo_data::collision_shape_kind,
        |_, _| true,
        &mut |pos, boxes| visit(pos, &boxes),
    );
}

/// 快路径的分类表可注入，测试用故意改坏的表确认比较器会报不一致。
fn collect_block_collisions_impl<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
    has_collision: impl FnMut(i32, i32, i32) -> bool,
    kind_of: impl Fn(u32) -> CollisionShapeKind,
) -> Vec<(BlockPos, Vec<shape::Aabb>)>
where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    let mut collisions = Vec::new();
    visit_block_collisions_impl(
        box_,
        context,
        blocks,
        has_collision,
        kind_of,
        |_, _| true,
        &mut |pos, boxes| {
            collisions.push((pos, boxes.into_owned()));
        },
    );
    collisions
}

/// 依次交给调用者，整格盒只借用到回调返回。移动只需要盒，支撑判定只需要位置。
///
/// Visit in scan order, borrowing full cubes for the callback. Movement needs
/// just the boxes and support selection needs just the positions.
pub(crate) fn visit_block_collisions<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
    mut visit: impl FnMut(BlockPos, &[shape::Aabb]),
) where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    visit_block_collisions_impl(
        box_,
        context,
        blocks,
        |_, _, _| true,
        mc_bamboo_data::collision_shape_kind,
        |_, _| true,
        &mut |pos, boxes| visit(pos, &boxes),
    );
}

fn visit_block_collisions_impl<B, P, S>(
    box_: shape::Aabb,
    context: CollisionContext,
    mut blocks: impl BorrowMut<CollisionBlocks<B, P, S>>,
    mut has_collision: impl FnMut(i32, i32, i32) -> bool,
    kind_of: impl Fn(u32) -> CollisionShapeKind,
    needs_margin: impl FnOnce(BlockPos, BlockPos) -> bool,
    visit: &mut dyn FnMut(BlockPos, Cow<'_, [shape::Aabb]>),
) where
    B: FnMut(BlockPos) -> BlockState,
    P: FnMut(BlockPos) -> Option<Vec<shape::Aabb>>,
    S: FnMut(BlockPos) -> Option<shape::Aabb>,
{
    let x_min = mth::floor(box_.min_x - shape::EPSILON).saturating_sub(1);
    let x_max = mth::floor(box_.max_x + shape::EPSILON).saturating_add(1);
    let y_min = mth::floor(box_.min_y - shape::EPSILON).saturating_sub(1);
    let y_max = mth::floor(box_.max_y + shape::EPSILON).saturating_add(1);
    let z_min = mth::floor(box_.min_z - shape::EPSILON).saturating_sub(1);
    let z_max = mth::floor(box_.max_z + shape::EPSILON).saturating_add(1);
    let blocks = blocks.borrow_mut();
    // 能站在岩浆上的实体（炽足兽）：岩浆源在空上下文里没有形状，按实体另算；
    // 整段跳过也要关掉，岩浆段在段表里是「没有碰撞」。
    // An entity that stands on lava (the strider): lava sources have no shape in the
    // empty context, so they are checked per entity, and whole-section skipping is off
    // because a lava-only section has "no collision" in the section table.
    let lava_floor = match context {
        CollisionContext::Entity(entity) if entity.stands_on_lava => Some(entity),
        _ => None,
    };
    // 只有超大形状和移动活塞能从外圈伸进来。保留原边界计算角数和 1e-7 的内圈。
    // Only oversized shapes and moving pistons can reach in from the margin.
    // Keep the original bounds for corner counts and the epsilon-expanded interior.
    let inset = i32::from(!needs_margin(
        BlockPos::new(x_min, y_min, z_min),
        BlockPos::new(x_max, y_max, z_max),
    ));
    let section_x_start = (x_min + inset).div_euclid(16);
    let section_x_end = (x_max - inset).div_euclid(16);
    // 扫描盒很大（被许多颗 TNT 一起推飞的实体，一刻要扫几百格见方）时，每个竖排的段先问一遍，
    // 没有碰撞的段连同盒子边上只盖到一部分的都跳过。
    // A huge box (an entity flung by many TNT sweeps hundreds of blocks in one tick) asks every
    // section up front and skips those without collision, the partly covered ones at its
    // faces included.
    let mut open = (lava_floor.is_none())
        .then(|| OpenSections::new((x_min, x_max), (y_min, y_max), (z_min, z_max)))
        .flatten();
    for z in z_min + inset..=z_max - inset {
        if let Some(open) = &mut open {
            open.enter(z.div_euclid(16), &mut has_collision);
        }
        let mut next_y = i64::from(y_min + inset);
        while next_y <= i64::from(y_max - inset) {
            let y = next_y as i32;
            if let Some(open) = &open
                && !open.any(y.div_euclid(16))
            {
                next_y = (next_y.div_euclid(16) + 1) * 16;
                continue;
            }
            next_y += 1;
            // 扫描盒覆盖一整段 16³ 时，问一次段里有没有可能产生碰撞形状。
            // 只在这个段完全被覆盖时跳过，逐格访问的顺序不变。
            // When the scan box covers a whole 16³ section, ask once whether
            // any state there can produce a collision shape.
            for section_x in section_x_start..=section_x_end {
                // 只在扫描盒把这一整段 16³ 都盖住时问一次段表；省掉逐格读。
                // Only ask once when the scan box covers the whole 16³ section.
                let section_y = y.div_euclid(16);
                let section_z = z.div_euclid(16);
                let from_y = section_y * 16;
                let from_z = section_z * 16;
                let from_x = section_x * 16;
                if let Some(open) = &open {
                    if !open.at(section_x, section_y) {
                        continue;
                    }
                } else if x_min <= from_x
                    && from_x + 15 <= x_max
                    && y_min <= from_y
                    && from_y + 15 <= y_max
                    && z_min <= from_z
                    && from_z + 15 <= z_max
                    && lava_floor.is_none()
                    && !has_collision(section_x, section_y, section_z)
                {
                    continue;
                }
                for x in from_x.max(x_min + inset)..=(from_x + 15).min(x_max - inset) {
                    let corner = u8::from(x == x_min || x == x_max)
                        + u8::from(y == y_min || y == y_max)
                        + u8::from(z == z_min || z == z_max);
                    if corner == 3 {
                        continue;
                    }
                    let pos = BlockPos::new(x, y, z);
                    let state = (blocks.block_at)(pos);
                    let kind = kind_of(state.0);
                    // 空形状在官方的所有上下文里都不产生碰撞，也不会超大或变成移动活塞。
                    // Empty states produce no collision in any official context, are never
                    // oversized and are never moving pistons.
                    // `LiquidBlock.getCollisionShape`：岩浆源对炽足兽是 `column(16, 0, 8)`，
                    // 不伸出本格，所以只有内部格子要看（和普通小形状一样）；别的岩浆格没有形状。
                    // `LiquidBlock.getCollisionShape`: a lava source is `column(16, 0, 8)` for
                    // striders, inside its cell, so only interior cells count; other lava
                    // cells have no shape.
                    if let Some(entity) = lava_floor
                        && state.is(blocks::LAVA)
                    {
                        if corner == 0
                            && entity.lava_floor(state, pos, (blocks.block_at)(pos.above()))
                        {
                            let floor = shape::moved(
                                &[shape::LAVA_FLOOR],
                                f64::from(x),
                                f64::from(y),
                                f64::from(z),
                            );
                            if shape::join_is_not_empty(&floor, &[box_], shape::BooleanOp::And) {
                                visit(pos, Cow::Owned(floor));
                            }
                        }
                        continue;
                    }
                    if kind == CollisionShapeKind::Empty {
                        continue;
                    }
                    // 整格形状不伸出 [0, 1]³，也不会是移动活塞或潜影盒；边界格子直接跳过，
                    // 内部格子按 Aabb 判交，省掉形状查表与动态方块分支。
                    // Full-block states never extend outside [0, 1]³ and are never moving
                    // pistons or shulker boxes; skip boundary cells and intersect interior
                    // cells directly.
                    if kind == CollisionShapeKind::FullBlock {
                        if corner != 0 {
                            continue;
                        }
                        let (x_origin, y_origin, z_origin) =
                            (f64::from(x), f64::from(y), f64::from(z));
                        if box_.intersects_coords(
                            x_origin,
                            y_origin,
                            z_origin,
                            x_origin + 1.0,
                            y_origin + 1.0,
                            z_origin + 1.0,
                        ) {
                            visit(
                                pos,
                                Cow::Borrowed(&[shape::Aabb::new(
                                    x_origin,
                                    y_origin,
                                    z_origin,
                                    x_origin + 1.0,
                                    y_origin + 1.0,
                                    z_origin + 1.0,
                                )]),
                            );
                        }
                        continue;
                    }
                    if corner == 1 && !shape::has_large_collision_shape(state) {
                        continue;
                    }
                    if corner == 2 && !state.is(blocks::MOVING_PISTON) {
                        continue;
                    }
                    let piston = if state.is(blocks::MOVING_PISTON) {
                        (blocks.piston_at)(pos)
                    } else {
                        None
                    };
                    let shulker = if state.is_a(BlockAncestor::ShulkerBoxBlock) {
                        (blocks.shulker_at)(pos)
                    } else {
                        None
                    };
                    let boxes = shape::block_collision_boxes(
                        state,
                        pos,
                        context,
                        piston.as_deref(),
                        shulker,
                    );
                    if boxes.is_empty() {
                        continue;
                    }
                    let (x_origin, y_origin, z_origin) = (f64::from(x), f64::from(y), f64::from(z));
                    // 整格按 Aabb 判交（和 `is_unit_cube` 分支相同）；单盒仍走
                    // `joinIsNotEmpty`，它的 1e-7 坐标合并不能换成裸的 Aabb 判交。
                    // Full cubes use the same Aabb check as `is_unit_cube`;
                    // single boxes keep `joinIsNotEmpty`, whose 1e-7 coordinate
                    // merging cannot be replaced by a bare Aabb intersection.
                    let unit = shape::is_unit_cube(&boxes);
                    let mut moved = boxes.into_owned();
                    for bounds in &mut moved {
                        *bounds = bounds.moved(x_origin, y_origin, z_origin);
                    }
                    let matched = if unit {
                        box_.intersects(moved[0])
                    } else {
                        shape::join_is_not_empty(&moved, &[box_], shape::BooleanOp::And)
                    };
                    if matched {
                        visit(pos, Cow::Owned(moved));
                    }
                }
            }
        }
    }
}

/// [`visit_block_collisions_impl`] 扫很大的盒子时，当前 z 段那一层里哪些段可能有碰撞。
///
/// Which sections of the current z layer may collide while
/// [`visit_block_collisions_impl`] scans a huge box.
struct OpenSections {
    low: (i32, i32),
    wide: usize,
    section_z: Option<i32>,
    /// 按 y、x 排的段。 / Sections ordered by y, then x.
    may_collide: Vec<bool>,
    /// 每个 y 段里有没有要看的。 / Whether anything in each y row is worth a look.
    rows: Vec<bool>,
}

impl OpenSections {
    /// 盒子小于一段那么多格时逐格更快；大得离谱的也不建表，照原来逐段问。
    ///
    /// Boxes with fewer cells than one section are quicker cell by cell; absurdly large
    /// ones get no table and ask section by section as before.
    fn new(x: (i32, i32), y: (i32, i32), z: (i32, i32)) -> Option<Self> {
        let cells = [x, y, z]
            .iter()
            .map(|&(min, max)| f64::from(max) - f64::from(min) + 1.0)
            .product::<f64>();
        let sections = |(min, max): (i32, i32)| {
            (i64::from(max.div_euclid(16)) - i64::from(min.div_euclid(16)) + 1) as usize
        };
        if cells <= 4096.0 || sections(x).saturating_mul(sections(y)) > 1 << 16 {
            return None;
        }
        Some(Self {
            low: (x.0.div_euclid(16), y.0.div_euclid(16)),
            wide: sections(x),
            section_z: None,
            may_collide: vec![false; sections(x) * sections(y)],
            rows: vec![false; sections(y)],
        })
    }

    fn enter(&mut self, section_z: i32, has_collision: &mut impl FnMut(i32, i32, i32) -> bool) {
        if self.section_z == Some(section_z) {
            return;
        }
        self.section_z = Some(section_z);
        for (row, (cells, any)) in self
            .may_collide
            .chunks_exact_mut(self.wide)
            .zip(&mut self.rows)
            .enumerate()
        {
            *any = false;
            for (column, cell) in cells.iter_mut().enumerate() {
                *cell = has_collision(
                    self.low.0 + column as i32,
                    self.low.1 + row as i32,
                    section_z,
                );
                *any |= *cell;
            }
        }
    }

    fn any(&self, section_y: i32) -> bool {
        self.rows[(section_y - self.low.1) as usize]
    }

    fn at(&self, section_x: i32, section_y: i32) -> bool {
        self.may_collide
            [(section_y - self.low.1) as usize * self.wide + (section_x - self.low.0) as usize]
    }
}

/// 容器访问要不要叫醒这一格自己的方块实体。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WakeMode {
    Always,
    /// 只有真解包了战利品表才叫醒：那是一次写。
    OnlyUnpack,
}

/// 本次实体阶段落地复核用的名单。并行驱动按刻初快照算、按 uid 升序落地，后落地的命令靠这些
/// 名单知道同一刻先落地的命令已经做了什么，和精确驱动里后 tick 的实体看到的一致。
///
/// The lists landing rechecks use in one entity phase. The parallel driver computes from the
/// tick-start snapshot and lands by ascending uid; later commands learn from these lists what
/// earlier landings in the same tick did, as later-ticking entities see on the precise driver.
#[derive(Default)]
struct TickClaims {
    /// 已经繁殖过的双亲：一对互为伴侣的动物或村民可能按刻初快照各生一次，先落地的那次算数。
    ///
    /// Parents that already bred: two animals or villagers courting each other may both breed
    /// from the tick-start snapshot, and the first landing counts.
    bred: Vec<EntityUid>,
    /// 被召唤铁傀儡的落地记上 `GOLEM_DETECTED_RECENTLY` 的村民（含召唤者），复核后落地的召唤。
    ///
    /// Villagers a golem summon landing marked `GOLEM_DETECTED_RECENTLY`, summoners included;
    /// later summons are rechecked against it.
    golem_told: Vec<EntityUid>,
    /// 已经有鹦鹉落地上肩的玩家，一只一条。玩家视图到实体阶段之后才刷新肩膀，同一刻的后几只
    /// 靠它复核还剩不剩空肩。
    ///
    /// Players a parrot perched on, one entry per parrot. Player views refresh their shoulders
    /// only after the entity phase, so later parrots in the same tick recheck free shoulders
    /// against it.
    perched: Vec<EntityUid>,
}

impl<'a> World<'a> {
    /// 一次通过 `Level` 读或写这一格。第 2 步的越界统计靠它知道一次触发
    /// 实际碰到了哪些区块；开关关着时只有一次布尔判断，连虚调用都没有。
    ///
    /// Report one positional `Level` read or write. Step-2 out-of-unit statistics
    /// use it to learn which chunks a trigger actually touched.
    #[inline]
    fn note_access(&self, pos: BlockPos, write: bool) {
        if self.partition_enabled {
            self.level.observe(Observation::ChunkAccess { pos, write });
        }
    }

    pub fn new(level: &'a mut dyn Level, ticks: &'a mut BlockTicks) -> Self {
        // 睡着的实体按公式现算数值时要知道现在是哪一刻。
        crate::block_entity::set_block_entity_clock(ticks.now());
        let partition_enabled = level.observe_partition_enabled();
        let debug_neighbors = level
            .game_event_listeners()
            .and_then(|table| table.debug.as_ref())
            .is_some_and(|d| d.neighbors);
        let block_hooks = level.entity_hooks().blocks;
        Self {
            block_hooks,
            capture: None,
            bone_meal: None,
            level,
            ticks,
            updates: NeighborQueue::default(),
            debug_neighbors,
            effects: Vec::new(),
            placed_at: None,
            item_exchange: None,
            starts_using_item: false,
            gained: None,
            wire_should_signal: true,
            wire_memo: WireMemo::default(),
            handling_tick: false,
            held_reads: Vec::new(),
            quiet: 0,
            content_writes: 0,
            partition_enabled,
            jockeys: Vec::new(),
            ready_riders: Vec::new(),
            existing_jockey_vehicle: None,
            unlanded_ignites: Vec::new(),
            husk_jockey: false,
            push_source: None,
            dropped_skull_creepers: Vec::new(),
            tick_claims: None,
        }
    }

    /// 世界刻里的一次操作，`ServerLevel.tick` 把自己的 `handlingTick` 设成真的时候。
    pub fn in_world_tick(level: &'a mut dyn Level, ticks: &'a mut BlockTicks) -> Self {
        Self {
            handling_tick: true,
            ..Self::new(level, ticks)
        }
    }

    /// 岛上有人监听这类世界方块变化（[`crate::block_hooks`] 的位）。
    ///
    /// Whether the island listens for this kind of world block change.
    #[inline]
    pub const fn watches(&self, bit: crate::block_hooks::Mask) -> bool {
        self.block_hooks & bit != 0
    }

    /// 交给岛的监听方裁定，返回真表示拒绝。只在 [`Self::watches`] 之后调用。
    ///
    /// Ask the island's listeners; true vetoes. Call only after [`Self::watches`].
    #[cold]
    #[inline(never)]
    pub(crate) fn vetoes(&self, change: crate::block_hooks::BlockChange<'_>) -> bool {
        self.level.entity_hooks().block_change(self, change)
    }

    /// `ServerLevel.isHandlingTick`。活塞收回时用它判断前方的移动方块要不要直接落下。
    pub const fn is_handling_tick(&self) -> bool {
        self.handling_tick
    }

    /// `ServerLevel.tick` 在方块事件之后、实体和方块实体之前把 `handlingTick` 放回假。
    pub(crate) fn end_handling_tick(&mut self) {
        self.handling_tick = false;
    }

    /// 这次操作收集到的结果。调用方发出去，见 `mc-bamboo-game` 的 `send_effects`。
    pub fn into_effects(self) -> Vec<Effect> {
        self.effects
    }

    /// 和 [`Self::into_effects`] 一样，但世界还要继续用。
    ///
    /// Same collected effects, leaving the world usable afterwards.
    pub fn drain_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// 这次操作放下的那一格方块，官方 `BlockItem.place` 里 `updateBlockEntityComponents`
    /// 看的位置。组件在 `mc-bamboo-protocol`，这一层看不见，所以只报位置，由调用方接着做。
    pub const fn placed_at(&self) -> Option<BlockPos> {
        self.placed_at
    }

    /// `BlockItem.place` 放成功时记下这一格。
    pub(crate) fn set_placed_at(&mut self, pos: BlockPos) {
        self.placed_at = Some(pos);
    }

    /// 记下这次右键要换给玩家的物品。
    ///
    /// Record the item this click hands back to the player.
    pub(crate) fn set_item_exchange(&mut self, exchange: crate::item_exchange::ItemExchange) {
        self.item_exchange = Some(exchange);
    }

    /// 这次右键记下的物品交换。
    ///
    /// The item exchange recorded for this click.
    pub(crate) fn item_exchange(&self) -> Option<&crate::item_exchange::ItemExchange> {
        self.item_exchange.as_ref()
    }

    /// 记下这次右键要开始使用手里的物品，见 [`crate::Outcome::starts_using_item`]。
    pub(crate) fn set_starts_using_item(&mut self) {
        self.starts_using_item = true;
    }

    /// 见 [`Self::set_starts_using_item`]。
    pub(crate) fn starts_using_item(&self) -> bool {
        self.starts_using_item
    }

    /// 这次右键记下的、要放进物品栏的物品。
    ///
    /// The stack recorded for this click, to be added to the inventory.
    pub(crate) fn gained(&self) -> Option<&mc_bamboo_protocol::item::ItemStack> {
        self.gained.as_ref()
    }

    pub(crate) fn ticks_mut(&mut self) -> &mut BlockTicks {
        self.ticks
    }

    /// 取出这一刻到期的流体计划刻，判断从这一层背后的 `Level` 读。
    /// 单独开个入口是为了让 `Level` 的只读借用和计划刻表的可变借用不相交。
    pub(crate) fn collect_due_fluids(&mut self) {
        let level: &dyn Level = self.level;
        let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
        self.ticks.collect_due_fluids(&can_tick);
    }

    /// 记下一个发给玩家的结果，官方的 `levelEvent`。
    /// 生物打玩家：先试 [`Level::hurt_player_now`] 当场落地（玩家死了就在这里生成掉落），
    /// 这一层做不到时记成延后的 [`Effect::HurtPlayer`] 并按打中算。返回 `wasHurt`。
    ///
    /// A mob's hit on a player: applied at once through the level hook when possible,
    /// otherwise deferred as an effect and reported as a hit.
    pub fn hurt_player_from_mob(
        &mut self,
        target: crate::entity::EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        attacker: Option<&crate::entity::EntityPublic>,
    ) -> bool {
        self.hurt_player_blocked(target, source, amount, attacker).0
    }

    /// 同 [`World::hurt_player_from_mob`]，另外交回玩家举盾挡下时要给攻击者
    /// `blockedByItem` 的事实（当场结算玩家伤害时可用）。
    ///
    /// Like [`World::hurt_player_from_mob`], also returning what the attacker's
    /// `blockedByItem` needs when the player's shield stopped a blow resolved on the spot.
    pub fn hurt_player_blocked(
        &mut self,
        target: crate::entity::EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        attacker: Option<&crate::entity::EntityPublic>,
    ) -> (bool, Option<crate::level::ItemBlocked>) {
        let Some(hit) = self.level.hurt_player_now(target, source, amount, attacker) else {
            self.push_effect(Effect::HurtPlayer {
                target,
                source,
                amount,
            });
            return (true, None);
        };
        self.resolve_player_hit(target, hit, |level, accepted, spot| {
            level.finish_waking_hit(target, source, amount, attacker, accepted, spot)
        })
    }

    pub(crate) fn resolve_player_hit(
        &mut self,
        target: crate::entity::EntityUid,
        hit: crate::level::PlayerHit,
        finish_waking: impl FnOnce(
            &mut dyn Level,
            crate::level::AcceptedHit,
            Option<crate::respawn::RespawnSpot>,
        ) -> crate::PlayerHurtNow,
    ) -> (bool, Option<crate::level::ItemBlocked>) {
        let outcome = match hit {
            crate::level::PlayerHit::Resolved(outcome) => outcome,
            crate::level::PlayerHit::Wake {
                bed,
                yaw,
                accepted,
                game_events,
            } => {
                // 离床前就攒下的事件按发生顺序先投递，再离床、续算伤害。
                // Events queued before the bed exit go out first, in order; then the
                // player leaves the bed and the hit resumes.
                for pending in game_events {
                    self.game_event(pending.event, pending.position, pending.context);
                }
                let spot = self.leave_player_bed(bed, yaw);
                let outcome = finish_waking(self.level, accepted, spot);
                self.push_effect(Effect::UpdateSleepingPlayerList);
                outcome.after_bed_exit()
            }
        };
        // `ServerPlayer.die` 先发 `ENTITY_DIE` 再 `dropAllDeathLoot`：催发体消费经验后
        // 会置位 `skip_drop_experience`，此时不再掉经验球。
        // `ServerPlayer.die` emits `ENTITY_DIE` before `dropAllDeathLoot`; if a catalyst
        // consumes the experience it sets `skip_drop_experience` and no orbs drop.
        for pending in outcome.game_events {
            self.game_event(pending.event, pending.position, pending.context);
        }
        if let Some(mut drops) = outcome.death_drops {
            if drops.experience > 0 && self.level.player_catalyst_experience(target).is_none() {
                drops.experience = 0;
            }
            self.spawn_player_death_drops(&drops);
        }
        (outcome.hurt, outcome.blocked)
    }

    /// `LivingEntity.applyItemBlocking` 对玩家：精确驱动当场问盾牌，投递期间攒下的
    /// 游戏事件（破盾的 `ITEM_INTERACT_FINISH`），返回挡下的量；别的驱动按没挡算。
    ///
    /// `LivingEntity.applyItemBlocking` on a player: the precise driver asks the shield
    /// at once and delivers the game events queued meanwhile (a disabled shield's
    /// `ITEM_INTERACT_FINISH`), returning the blocked amount; other drivers count it as
    /// unblocked.
    pub fn apply_item_blocking_player(
        &mut self,
        target: crate::entity::EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
    ) -> f32 {
        let Some((blocked, game_events)) =
            self.level.apply_item_blocking_now(target, source, amount)
        else {
            return 0.0;
        };
        for pending in game_events {
            self.game_event(pending.event, pending.position, pending.context);
        }
        blocked
    }

    /// 山羊冲撞把玩家撞开（`LivingEntity.knockback`）：只有精确驱动能当场做。
    ///
    /// A goat ram knocking a player back (`LivingEntity.knockback`); only the precise
    /// driver can apply it.
    pub fn knock_back_player(
        &mut self,
        target: crate::entity::EntityUid,
        strength: f64,
        direction: (f64, f64),
    ) {
        let _ = self
            .level
            .knock_back_player_now(target, strength, direction);
    }

    /// `Block.pushEntitiesUp(oldState, newState, level, pos)`：方块碰撞形状增高时，
    /// 把落在新增碰撞盒里的非旁观者实体与玩家沿 Y 轴向上推到新顶面。
    ///
    /// `Block.pushEntitiesUp(oldState, newState, level, pos)`: when a block's
    /// collision shape grows, lift non-spectator entities and players intersecting
    /// the newly added shape upward to clear it.
    pub fn push_entities_up(
        &mut self,
        pos: BlockPos,
        old_state: BlockState,
        new_state: BlockState,
    ) {
        self.push_entities_up_with_detached(pos, old_state, new_state, None);
    }

    pub(crate) fn push_entities_up_with_detached(
        &mut self,
        pos: BlockPos,
        old_state: BlockState,
        new_state: BlockState,
        detached: Option<&mut crate::entity::Entity>,
    ) {
        let old_shape = shape::collision_boxes(old_state, pos, CollisionContext::Empty);
        let new_shape = shape::collision_boxes(new_state, pos, CollisionContext::Empty);
        let diff = shape::join_boxes(&old_shape, &new_shape, shape::BooleanOp::OnlySecond);
        if diff.is_empty() {
            return;
        }
        let moved = shape::moved(&diff, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let mut bounds = moved[0];
        for &cell in &moved[1..] {
            bounds = shape::Aabb::new(
                bounds.min_x.min(cell.min_x),
                bounds.min_y.min(cell.min_y),
                bounds.min_z.min(cell.min_z),
                bounds.max_x.max(cell.max_x),
                bounds.max_y.max(cell.max_y),
                bounds.max_z.max(cell.max_z),
            );
        }
        let lift = |bbox: shape::Aabb| {
            1.0 + crate::entity::collide_along(
                mc_bamboo_core::Axis::Y,
                bbox.moved(0.0, 1.0, 0.0),
                &moved,
                -1.0,
            )
        };
        let detached_id = detached.as_ref().map(|entity| entity.id);
        if let Some(entity) = detached
            && entity.bounding_box().intersects(bounds)
        {
            entity.position.y += lift(entity.bounding_box());
            entity.old_position = entity.position;
        }
        let mut entities: Vec<(crate::entity::EntityUid, shape::Aabb)> = Vec::new();
        self.level.for_each_entity_in(bounds, &mut |public| {
            if !public.removed && Some(public.uid) != detached_id {
                entities.push((public.uid, public.bounding_box()));
            }
        });
        for (uid, bbox) in entities {
            let dy = lift(bbox);
            self.with_entity_mut(uid, &mut |entity| {
                entity.position.y += dy;
                entity.old_position = entity.position;
            });
        }
        let mut players: Vec<(crate::entity::EntityUid, shape::Aabb)> = Vec::new();
        self.level.for_each_player(&mut |player| {
            if player.spectator {
                return;
            }
            let half = f64::from(player.width) * 0.5;
            let bbox = shape::Aabb::new(
                player.position.x - half,
                player.position.y,
                player.position.z - half,
                player.position.x + half,
                player.position.y + f64::from(player.height),
                player.position.z + half,
            );
            if bbox.intersects(bounds) {
                players.push((player.uid, bbox));
            }
        });
        for (target, bbox) in players {
            self.push_effect(Effect::PushPlayerUp {
                target,
                distance: lift(bbox),
            });
        }
    }

    pub(crate) fn try_teleport_player(
        &mut self,
        target: EntityUid,
        position: Vec3,
        portal_cooldown: bool,
    ) -> bool {
        let Some(result) = self
            .level
            .teleport_player_now(target, position, portal_cooldown)
        else {
            return false;
        };
        if let Some(at) = result.dismounted_at {
            if result.cushion_sound {
                self.play_sound(
                    at,
                    mc_bamboo_data::sounds::sound_event("minecraft:entity.cushion.get_up"),
                    mc_bamboo_data::sounds::NEUTRAL,
                    1.0,
                    1.0,
                    false,
                );
            }
            self.game_event_with_entity(
                crate::game_event::GameEvent::EntityDismount,
                at,
                Some(target),
                None,
            );
        }
        true
    }

    /// 末影珍珠把主人放到 `position`：能当场做就当场做，否则记成延后的效果。
    ///
    /// An ender pearl putting its owner at `position`: at once when the level can,
    /// otherwise a deferred effect.
    pub fn teleport_player(&mut self, target: crate::entity::EntityUid, position: Vec3) -> bool {
        if self.try_teleport_player(target, position, false) {
            return true;
        }
        self.push_effect(Effect::EnderPearlTeleport { target, position });
        false
    }

    /// 当场从玩家自己的随机源取一次 `nextFloat()`；这一层做不到时 `None`。
    ///
    /// Draw one `nextFloat()` from the player's own random at once; `None` when this level cannot.
    pub fn player_random_float_now(&mut self, target: crate::entity::EntityUid) -> Option<f32> {
        self.level.player_random_float_now(target)
    }

    /// 生物给玩家点火（`Entity.igniteForTicks`）：能当场就当场，否则记成延后的效果。
    pub fn ignite_player_from_mob(&mut self, target: crate::entity::EntityUid, ticks: i32) {
        if !self.level.ignite_player_now(target, ticks) {
            self.push_effect(Effect::IgnitePlayer { target, ticks });
        }
    }

    /// 药水箭命中玩家：`LivingEntity.addEffect`。能当场就当场，否则延后。
    ///
    /// A tipped arrow hitting a player: `LivingEntity.addEffect`. Applied at
    /// once when the level can, otherwise deferred.
    pub fn give_player_effect(
        &mut self,
        target: crate::entity::EntityUid,
        instance: crate::entity::mob::effects::EffectInstance,
    ) {
        self.give_player_effect_from(target, instance, None);
    }

    /// `LivingEntity.addEffect(effect, source)`：同 [`World::give_player_effect`]，带上来源
    /// 实体（玩家的 `EffectsChangedTrigger` 判 `source`）。
    ///
    /// `LivingEntity.addEffect(effect, source)`: as [`World::give_player_effect`], with the
    /// source entity (the player's `EffectsChangedTrigger` tests `source`).
    pub fn give_player_effect_from(
        &mut self,
        target: crate::entity::EntityUid,
        instance: crate::entity::mob::effects::EffectInstance,
        source: Option<crate::entity::mob::effects::EffectSource>,
    ) {
        if !self.level.give_player_effect_now(target, &instance, source) {
            self.push_effect(Effect::PlayerEffect {
                target,
                effect: instance.effect,
                duration: instance.duration,
                amplifier: instance.amplifier,
                ambient: instance.ambient,
                visible: instance.visible,
                show_icon: instance.show_icon,
                source,
            });
        }
    }

    /// 幽匿尖啸体 `tryToWarn`：给这名玩家加一级监守者警告，返回警告后的等级。
    pub fn warn_player(&mut self, pos: BlockPos, target: crate::entity::EntityUid) -> Option<i32> {
        self.level.warn_warden(pos, target)
    }

    /// `Warden.applyDarknessAround`：`MobEffectUtil.addEffectToPlayersAround` 给玩家上
    /// 不显示粒子和图标的黑暗（`MobEffectInstance(DARKNESS, ticks, 0, false, false)`）。
    /// 只挑生存 / 冒险模式、和源实体不同队（`source_team`，尖啸体没有源）、离中心严格小于
    /// `radius` 的玩家；已经有黑暗的，要剩余刻数不超过 199（显示门槛 200 减一）才续。
    /// `source` 是施加效果的监守者，尖啸体没有。
    ///
    /// `Warden.applyDarknessAround`: `MobEffectUtil.addEffectToPlayersAround` gives players
    /// darkness without particles or icon (`MobEffectInstance(DARKNESS, ticks, 0, false,
    /// false)`). Only survival or adventure players not allied with the source
    /// (`source_team`; a shrieker has no source) and strictly closer than `radius` qualify; one
    /// who already has darkness is refreshed only with at most 199 ticks left (the display
    /// threshold 200 minus one). `source` is the warden that applies the effect; a shrieker
    /// has none.
    pub fn darkness_around(
        &mut self,
        center: Vec3,
        radius: i32,
        ticks: i32,
        source: Option<crate::entity::mob::effects::EffectSource>,
        source_team: Option<u32>,
    ) {
        /// `Warden.applyDarknessAround` 给 `addEffectToPlayersAround` 的显示门槛。
        const DISPLAY_THRESHOLD: i32 = 200;
        let targets: Vec<crate::entity::EntityUid> = {
            let mut ids = Vec::new();
            let radius = f64::from(radius);
            self.level.for_each_player(&mut |player| {
                let survival = player.game_mode == 0 || player.game_mode == 2;
                let allied = source_team.is_some() && player.team == source_team;
                // `endsWithin(displayThreshold - 1)`：不是无限、剩余刻数不超过 199。
                // `endsWithin(displayThreshold - 1)`: not infinite and at most 199 ticks left.
                let refresh = player.effects.darkness.is_none_or(|left| {
                    left != crate::entity::mob::effects::INFINITE && left < DISPLAY_THRESHOLD
                });
                if survival
                    && !allied
                    && center.distance_to_sqr(player.position) < radius * radius
                    && refresh
                {
                    ids.push(player.uid);
                }
            });
            ids
        };
        for target in targets {
            self.give_player_effect_from(
                target,
                crate::entity::mob::effects::EffectInstance {
                    visible: false,
                    show_icon: false,
                    ..crate::entity::mob::effects::EffectInstance::new(
                        mc_bamboo_data::registries::mob_effect::DARKNESS,
                        ticks,
                    )
                },
                source,
            );
        }
    }

    /// 给一头生物挂效果（`LivingEntity.addEffect`）。
    ///
    /// Adds an effect to a mob (`LivingEntity.addEffect`).
    pub fn give_mob_effect(
        &mut self,
        target: crate::entity::EntityUid,
        instance: crate::entity::mob::effects::EffectInstance,
    ) {
        let hooks = self.level.entity_hooks();
        if hooks.mask & crate::entity::hooks::POTION != 0 {
            hooks
                .clone()
                .scope(|| self.give_mob_effect_inner(target, instance));
        } else {
            self.give_mob_effect_inner(target, instance);
        }
    }

    fn give_mob_effect_inner(
        &mut self,
        target: crate::entity::EntityUid,
        instance: crate::entity::mob::effects::EffectInstance,
    ) {
        self.with_entity_mut(target, &mut |entity| {
            entity.with_mob(|_, mob| {
                crate::entity::mob::living::add_effect(mob, instance.clone());
            });
        });
    }

    /// 药水箭的瞬间效果（治疗 / 伤害）在玩家身上当场结算。
    ///
    /// A tipped arrow's instantaneous effect (healing or harm) on a player.
    pub fn instant_player_effect(
        &mut self,
        target: crate::entity::EntityUid,
        effect: i32,
        amplifier: i32,
    ) {
        self.give_player_effect(
            target,
            crate::entity::mob::effects::EffectInstance::with_amplifier(effect, 1, amplifier),
        );
    }

    /// 喷溅药水给玩家回血（`LivingEntity.heal`）：能当场就当场，否则延后。
    ///
    /// Heals a player from a splash potion (`LivingEntity.heal`): applied at once
    /// when the level can, otherwise deferred.
    pub fn heal_player(&mut self, target: crate::entity::EntityUid, amount: f32) {
        if !self.level.heal_player_now(target, amount) {
            self.push_effect(Effect::HealPlayer { target, amount });
        }
    }

    /// 药水箭带给生物的瞬间效果：`MobEffect.applyInstantaneousEffect`。
    ///
    /// An arrow's instantaneous effect on a mob: `MobEffect.applyInstantaneousEffect`.
    pub fn apply_mob_instant_effect(&mut self, target: i32, effect: i32, amplifier: i32) {
        use crate::entity::mob::effects::{EffectAction, effect_tick_actions};
        for action in effect_tick_actions(effect, amplifier) {
            match action {
                EffectAction::Heal(amount) | EffectAction::InstantHeal(amount) => {
                    self.with_entity_mut(target, &mut |entity| {
                        let Some(mob) = entity.kind.mob_mut() else {
                            return;
                        };
                        let max = mob.attributes.value(
                            mc_bamboo_data::registries::attribute::MAX_HEALTH,
                        ) as f32;
                        if mob.health < max {
                            mob.health = (mob.health + amount).min(max);
                        }
                    });
                }
                EffectAction::MagicDamage(amount) => {
                    if self
                        .level
                        .entity_public(target)
                        .is_some_and(|public| matches!(&public.kind, crate::entity::KindPublic::Mob(mob) if mob.health > 1.0))
                    {
                        self.hurt_mob(
                            target,
                            crate::entity::mob::DamageSource::environment(
                                crate::entity::mob::DamageKind::Magic,
                            ),
                            amount,
                        );
                    }
                }
                EffectAction::InstantDamage(amount) => {
                    self.hurt_mob(
                        target,
                        crate::entity::mob::DamageSource::environment(
                            crate::entity::mob::DamageKind::Magic,
                        ),
                        amount,
                    );
                }
                EffectAction::WitherDamage(amount) => {
                    self.hurt_mob(
                        target,
                        crate::entity::mob::DamageSource::environment(
                            crate::entity::mob::DamageKind::Wither,
                        ),
                        amount,
                    );
                }
                _ => {}
            }
        }
    }

    /// `Player.dropEquipment` + `LivingEntity.dropExperience` 的世界部分：`Inventory.dropAll` 对
    /// 每一堆 `createItemStackToDrop(stack, true, false)` 再 `addFreshEntity`——物品从眼高往下
    /// 0.3 处生成、拾取延迟 40、初速度是游戏层从玩家实体随机源抽好的那一份（构造函数的缺省
    /// 速度被它盖掉）；然后按经验值拆成经验球。
    ///
    /// The world half of `Player.dropEquipment` + `LivingEntity.dropExperience`:
    /// `Inventory.dropAll` runs `createItemStackToDrop(stack, true, false)` and `addFreshEntity`
    /// per stack, so each item spawns 0.3 below eye height with pickup delay 40 and the launch
    /// velocity the game layer drew from the player's entity random (replacing the
    /// constructor's default); then the experience splits into orbs.
    pub fn spawn_player_death_drops(&mut self, drops: &crate::level::PlayerDeathDrops) {
        let at = Vec3::new(
            drops.position.x,
            drops.position.y + drops.eye_height - 0.300_000_011_920_928_96,
            drops.position.z,
        );
        let mut experience = drops.experience;
        let spawn = |world: &mut Self, stack: ItemStack, delta: Option<Vec3>| {
            if stack.is_empty() {
                return;
            }
            let entity_id = world.spawn_entity(crate::entity::Entity::ground_item(at, stack));
            if let Some(delta) = delta {
                world.with_entity_mut(entity_id, &mut |entity| {
                    crate::entity::set_throw_velocity(entity, delta);
                });
            }
        };
        if let Some((subject, source)) = drops.heard.as_deref() {
            let mut stacks: Vec<_> = drops.items.iter().map(|(s, _)| s.clone()).collect();
            self.level.entity_hooks().block_change(
                self,
                crate::block_hooks::BlockChange::DeathDrops {
                    subject: *subject,
                    source,
                    stacks: &mut stacks,
                    experience: &mut experience,
                },
            );
            // 换过的物品按位置沿用原来的初速度，多出来的用掉落物自己的随机速度。
            // Replaced stacks keep the launch velocity of their position; extra ones use the
            // item entity's own random motion.
            for (index, stack) in stacks.into_iter().enumerate() {
                spawn(self, stack, drops.items.get(index).map(|(_, delta)| *delta));
            }
        } else {
            for (stack, delta) in &drops.items {
                spawn(self, stack.clone(), Some(*delta));
            }
        }
        if experience > 0 {
            crate::entity::award(self, drops.position, experience);
        }
    }

    pub fn push_effect(&mut self, effect: Effect) {
        self.level.observe(Observation::Effect(&effect));
        self.effects.push(effect);
    }

    /// 活塞伸出/收回的「取一个数 → 算音高 → 发音效」动作。
    ///
    /// 官方 `PistonBaseBlock.triggerEvent` 在分支开头取 `level.getRandom()`，
    /// 伸出用 `nextFloat()*0.25F+0.6F`，收回用 `nextFloat()*0.15F+0.6F`。
    /// 录制包装靠 `observe` 把这次取数记成一条可重放的效果，重放时照样从
    /// 世界随机源取，不换成自己的随机源。
    pub fn play_piston_sound(
        &mut self,
        pos: BlockPos,
        sound: u16,
        volume: f32,
        scale: f32,
        base: f32,
    ) {
        let pitch = self.level.next_random_float() * scale + base;
        self.level.observe(Observation::PistonPitch {
            pos,
            sound: i32::from(sound),
            source: sounds::BLOCKS,
            volume,
            scale,
            base,
            except_initiator: false,
        });
        self.push_effect(Effect::Sound {
            sound: i32::from(sound),
            source: sounds::BLOCKS,
            x: block_center(pos).x,
            y: block_center(pos).y,
            z: block_center(pos).z,
            volume,
            pitch,
            except_initiator: false,
            seed: None,
        });
    }

    /// `playSound(null, pos, sound, BLOCKS, volume, pitch)`，坐标是方块中心。
    pub fn play_block_sound(&mut self, pos: BlockPos, sound: u16, volume: f32, pitch: f32) {
        self.play_sound(
            block_center(pos),
            sound,
            sounds::BLOCKS,
            volume,
            pitch,
            false,
        );
    }

    /// 同上，但跳过发起这次操作的玩家，官方传的是 `player` 作 `except`。
    pub fn play_block_sound_except(&mut self, pos: BlockPos, sound: u16, volume: f32, pitch: f32) {
        self.play_sound_except(pos, sound, sounds::BLOCKS, volume, pitch);
    }

    /// `Level.playSound(player, pos, sound, source, volume, pitch)`。
    /// 坐标是方块中心，跳过发起的玩家。
    /// Block centre; the player who started it is skipped.
    pub fn play_sound_except(
        &mut self,
        pos: BlockPos,
        sound: u16,
        source: sounds::SoundSource,
        volume: f32,
        pitch: f32,
    ) {
        self.play_sound(block_center(pos), sound, source, volume, pitch, true);
    }

    /// 附魔 `spawn_particles` 的 `sendParticles(particle, x, y, z, 0, vx, vy, vz, speed)`。
    ///
    /// Enchantment `spawn_particles`' `sendParticles(particle, x, y, z, 0, vx, vy, vz, speed)`.
    pub fn enchantment_particles(
        &mut self,
        particle: &mc_bamboo_data::enchantment::Particle,
        position: Vec3,
        velocity: Vec3,
        speed: f32,
    ) {
        let mut options = Vec::with_capacity(particle.options.len() + 2);
        mc_bamboo_protocol::codec::write_varint(&mut options, particle.kind);
        options.extend_from_slice(&particle.options);
        self.push_effect(Effect::OptionParticles {
            options,
            position,
            offset: velocity,
            speed,
            count: 0,
        });
    }

    /// `playSound(except, x, y, z, sound, source, volume, pitch)`，允许任意坐标和声音来源。
    pub fn play_sound(
        &mut self,
        position: Vec3,
        sound: u16,
        source: sounds::SoundSource,
        volume: f32,
        pitch: f32,
        except_initiator: bool,
    ) {
        self.push_effect(Effect::Sound {
            sound: i32::from(sound),
            source,
            x: position.x,
            y: position.y,
            z: position.z,
            volume,
            pitch,
            except_initiator,
            seed: None,
        });
    }

    /// `playSound(null, x, y, z, holder, source, volume, pitch)`：注册过的音效走 [`Self::play_sound`]，
    /// 内联的发 [`Effect::InlineSound`]。
    ///
    /// `playSound(null, x, y, z, holder, source, volume, pitch)`: a registered sound goes through
    /// [`Self::play_sound`], an inline one becomes [`Effect::InlineSound`].
    pub fn play_sound_ref(
        &mut self,
        position: Vec3,
        sound: &mc_bamboo_data::variant::SoundRef,
        source: sounds::SoundSource,
        volume: f32,
        pitch: f32,
    ) {
        match sound {
            mc_bamboo_data::variant::SoundRef::Registered(name) => self.play_sound(
                position,
                sounds::sound_event(name),
                source,
                volume,
                pitch,
                false,
            ),
            mc_bamboo_data::variant::SoundRef::Inline { id, range } => {
                self.push_effect(Effect::InlineSound {
                    except_initiator: false,
                    id: id.clone(),
                    range: *range,
                    source,
                    position,
                    volume,
                    pitch,
                });
            }
        }
    }

    /// `Level.playSound(null, entity, sound, source, 1, 1)`，位置用于计算听距。
    /// Attach the sound to the entity, retaining its position for the range check.
    pub fn play_entity_sound(
        &mut self,
        entity: EntityUid,
        position: Vec3,
        sound: u16,
        source: sounds::SoundSource,
    ) {
        self.push_effect(Effect::EntitySound(crate::level::EntitySound::new(
            entity, position, sound, source,
        )));
    }

    /// `playSeededSound(null, x, y, z, sound, source, volume, pitch, seed)`，音符盒用。
    pub fn play_seeded_sound(
        &mut self,
        position: Vec3,
        sound: u16,
        source: sounds::SoundSource,
        volume: f32,
        pitch: f32,
        seed: i64,
    ) {
        self.push_effect(Effect::Sound {
            sound: i32::from(sound),
            source,
            x: position.x,
            y: position.y,
            z: position.z,
            volume,
            pitch,
            except_initiator: false,
            seed: Some(seed),
        });
    }

    /// 见 [`Level::dispenser_targets`]。
    pub fn dispenser_targets(&self) -> Vec<crate::level::EquipTarget> {
        self.level.dispenser_targets()
    }

    /// 见 [`Level::set_dispenser_equipment`]。
    pub fn set_dispenser_equipment(
        &mut self,
        entity_id: i32,
        component_slot: i32,
        stack: ItemStack,
    ) -> Option<u16> {
        let menu = self
            .level
            .set_dispenser_equipment(entity_id, component_slot, stack)?;
        if entity_id >= crate::entity::FIRST_ENTITY_ID {
            self.run_on_mob(entity_id, |me, mob, ctx| mob.on_item_slot_set(me, ctx));
        }
        Some(menu)
    }

    /// `levelEvent(null, type, pos, data)`。
    pub fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.push_effect(Effect::LevelEvent {
            event,
            pos,
            data,
            except_initiator: false,
        });
    }

    /// 同上，但跳过发起这次操作的玩家，官方传的是 `player` 作 `source`。
    pub fn level_event_except(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.push_effect(Effect::LevelEvent {
            event,
            pos,
            data,
            except_initiator: true,
        });
    }

    /// `getBlockState`。世界外是 `void_air`。
    pub fn block_state(&self, pos: BlockPos) -> BlockState {
        self.note_access(pos, false);
        self.level.block_state(pos)
    }

    pub(crate) fn with_block_reader(&self, run: &mut dyn FnMut(crate::level::BlockReader<'_>)) {
        if self.partition_enabled {
            // 记录分区访问时仍要逐格经过 note_access。
            // Keep reporting each cell through note_access while tracing partitions.
            run(&|pos| self.block_state(pos));
        } else {
            self.level.with_block_reader(run);
        }
    }

    /// 这一格在合法高度内时的状态；越界 / 未加载时返回 `None`。
    pub fn block_state_if_valid(&self, pos: BlockPos) -> Option<BlockState> {
        self.is_loaded(pos).then(|| self.block_state(pos))
    }

    /// 当前世界是否有任意游戏事件监听者或观测器；无监听者时跳过上下文查表。
    ///
    /// Whether any game-event listener or observer is active; avoids context lookups otherwise.
    #[inline]
    pub fn has_game_event_observers(&self) -> bool {
        #[cfg(any(test, feature = "oracle-samples"))]
        if self.level.records_game_events() {
            return true;
        }
        self.level
            .game_event_listeners()
            .is_some_and(crate::game_event::registry::GameEventListeners::has_observers)
    }

    /// 按来源实体编号构造上下文并发送游戏事件（无监听者时零查表）。
    ///
    /// Build `EventContext` from an optional source entity id and emit a game event
    /// (zero table lookups when no listeners or observers are active).
    pub fn game_event_with_entity(
        &mut self,
        event: crate::game_event::GameEvent,
        position: Vec3,
        source: Option<crate::entity::EntityUid>,
        affected_state: Option<BlockState>,
    ) {
        if !self.has_game_event_observers() {
            // 来源实体的潜行、旁观、减振不查：带实体的上下文本来就不进红石缓存。
            self.note_unheard_game_event(
                event,
                position,
                crate::game_event::dispatch::EventContext {
                    affected_state,
                    source_entity: source,
                    ..Default::default()
                },
            );
            return;
        }
        let context = if let Some(uid) = source {
            if uid < crate::entity::FIRST_ENTITY_ID {
                if let Some(view) = self.level.player_view(uid) {
                    crate::game_event::dispatch::EventContext {
                        affected_state,
                        sneaking: view.sneaking,
                        spectator: view.spectator,
                        source_player: Some(uid),
                        source_entity: Some(uid),
                        ..Default::default()
                    }
                } else {
                    crate::game_event::dispatch::EventContext {
                        affected_state,
                        source_player: Some(uid),
                        source_entity: Some(uid),
                        ..Default::default()
                    }
                }
            } else {
                let dampens =
                    self.level
                        .entity_public(uid)
                        .is_some_and(|public| match &public.kind {
                            crate::entity::KindPublic::Mob(mob) => {
                                mob.mob_type == crate::entity::mob::MobType::Warden
                            }
                            crate::entity::KindPublic::Item { stack, .. } => {
                                crate::state::item_is_tagged(
                                    stack.item,
                                    mc_bamboo_data::tags::item_tags::DAMPENS_VIBRATIONS,
                                )
                            }
                            _ => false,
                        });
                crate::game_event::dispatch::EventContext {
                    affected_state,
                    dampens_vibrations: dampens,
                    source_entity: Some(uid),
                    ..Default::default()
                }
            }
        } else {
            crate::game_event::dispatch::EventContext {
                affected_state,
                ..Default::default()
            }
        };
        self.game_event(event, position, context);
    }

    /// 在方块中心按来源实体编号发送游戏事件。
    ///
    /// Emit a game event at the block center with an optional source entity id.
    #[inline]
    pub fn game_event_at_block(
        &mut self,
        event: crate::game_event::GameEvent,
        pos: BlockPos,
        source: Option<crate::entity::EntityUid>,
        affected_state: Option<BlockState>,
    ) {
        self.game_event_with_entity(event, block_center_public(pos), source, affected_state);
    }

    /// `ItemStack.causeUseVibration(entity, event)`：`use_effects` 组件存在且 `interact_vibrations`
    /// 为真才在 `position` 发事件（`Entity.gameEvent(Holder)`）。物品缺省的 `use_effects` 来自官方
    /// `COMMON_ITEM_COMPONENTS`，被组件补丁移除或改假的不发。
    ///
    /// `ItemStack.causeUseVibration(entity, event)`: emits at `position` only when the
    /// `use_effects` component is present with `interact_vibrations` set.
    pub fn cause_use_vibration(
        &mut self,
        stack: &mc_bamboo_protocol::item::ItemStack,
        event: crate::game_event::GameEvent,
        position: Vec3,
        context: crate::game_event::dispatch::EventContext,
    ) {
        if !self.has_game_event_observers() {
            if use_vibrations(stack) {
                self.note_unheard_game_event(event, position, context);
            }
            return;
        }
        if use_vibrations(stack) {
            self.game_event(event, position, context);
        }
    }

    /// 没有任何监听者、提前返回的游戏事件：不分发，但仍报给录制包装。红石缓存的重放
    /// 发生在以后，那时可能已经有监听者了，所以这次事件也得记成可重放的效果。
    /// 不录制的世界里这只是两次空的观察调用。
    ///
    /// A game event returned early with no listener at all: nothing is dispatched, but the
    /// recording wrapper still hears of it. A redstone cache replay happens later, when a
    /// listener may exist, so the event must become a replayable effect too. Without a
    /// recording this is two empty observation calls.
    fn note_unheard_game_event(
        &self,
        event: crate::game_event::GameEvent,
        source: Vec3,
        context: crate::game_event::dispatch::EventContext,
    ) {
        self.level.observe(Observation::GameEvent {
            event,
            source,
            context,
        });
        self.level
            .observe(Observation::GameEventDispatched { delivered: false });
    }

    /// 游戏事件在 26.3 当场投递，见 [`crate::game_event::dispatch::post`]。
    ///
    /// 精确 / 并行驱动各自保证落地顺序：并行阶段把事件当命令攒起来，
    /// 按 uid 顺序投递；这里不排队、不留到刻末。
    ///
    /// 红石缓存的录制包装把这次事件记成可重放的效果，分发期间暂停记账，见
    /// [`Observation::GameEvent`]；重放走 [`Self::replay_game_event`]。
    pub fn game_event(
        &mut self,
        event: crate::game_event::GameEvent,
        source: Vec3,
        context: crate::game_event::dispatch::EventContext,
    ) {
        self.game_event_for_entity(event, source, context, None);
    }

    /// 带离表源实体的游戏事件投递：实体命令落地期间 `me` 暂不在实体表里，
    /// 催发体监听者通过 `source_entity` 直接读写 `skip_drop_experience` 与实体随机源。
    ///
    /// Game-event dispatch with an optional detached source entity so catalyst listeners
    /// can read and mark `skip_drop_experience` and draw from the entity's RNG in place.
    pub(crate) fn game_event_for_entity(
        &mut self,
        event: crate::game_event::GameEvent,
        source: Vec3,
        context: crate::game_event::dispatch::EventContext,
        mut source_entity: Option<&mut crate::entity::Entity>,
    ) {
        #[cfg(any(test, feature = "oracle-samples"))]
        {
            self.level.record_game_event(event, source, context);
            if let Some(events) = self
                .level
                .game_event_listeners_mut()
                .and_then(|table| table.observed.as_mut())
            {
                events.push((event, source, context));
            }
        }
        self.level.observe(Observation::GameEvent {
            event,
            source,
            context,
        });
        let deliveries = crate::game_event::dispatch::post(self, event, source, context);
        let delivered = !deliveries.is_empty();
        if delivered
            && let Some(debug) = self
                .level
                .game_event_listeners_mut()
                .and_then(|table| table.debug.as_mut())
            && debug.game
        {
            debug
                .pending
                .push(crate::game_event::registry::DebugEvent::Game(event, source));
        }
        let mut consumed_dying = false;
        for mut delivery in deliveries {
            if consumed_dying {
                delivery.context.dying = None;
            }
            let had_dying = delivery.context.dying.is_some();
            if self.deliver_game_event(delivery, source_entity.as_deref_mut())
                && event == crate::game_event::GameEvent::EntityDie
                && had_dying
            {
                consumed_dying = true;
            }
        }
        self.level
            .observe(Observation::GameEventDispatched { delivered });
    }

    /// 缓存重放：在效果序列的同一位置再发一次录下的游戏事件，投递给重放当时的监听者，
    /// 和解释执行一样。没有任何监听者（也不在对拍记录）时只做这一次判断。
    ///
    /// Cache replay: emit the recorded game event again at the same place in the effect
    /// sequence, delivered to the listeners present now, as interpretation would. With no
    /// listener (and no oracle recording) this is a single check.
    pub fn replay_game_event(&mut self, effect: crate::cache::GameEventEffect) {
        if !self.has_game_event_observers() {
            return;
        }
        self.game_event(effect.event(), effect.source(), effect.context());
    }

    /// `getFluidState`。
    pub fn fluid_state(&self, pos: BlockPos) -> FluidState {
        self.block_state(pos).fluid()
    }

    /// `isEmptyBlock`。
    pub fn is_empty_block(&self, pos: BlockPos) -> bool {
        self.block_state(pos).is_air()
    }

    /// `isWaterAt`。
    pub fn is_water_at(&self, pos: BlockPos) -> bool {
        self.fluid_state(pos).is_water()
    }

    /// 这次操作背后的存储。天气查询要问高度图和群系，只有这些只读查询用得到。
    pub fn level(&self) -> &dyn Level {
        self.level
    }

    /// 这次操作背后的可变存储。测试里要把借出去的实体原样放回去。
    #[cfg(test)]
    pub(crate) fn level_mut_for_test(&mut self) -> &mut dyn Level {
        self.level
    }
    /// 这次操作背后的可变存储。登记表这类岛级数据要在触发里改。
    pub fn level_mut(&mut self) -> &mut dyn Level {
        self.level
    }

    /// 实体驱动的入口：写一个 `World` 入口函数给并行/精确两种驱动用。
    pub fn entities_mut(&mut self) -> &mut dyn crate::level::LevelEntities {
        self.level
    }

    /// 这一刻的降频计划（uid 升序）。精确驱动内部每刻调它；测试和并行驱动
    /// 的对拍用同一个入口，保证分档、节奏和唤醒名额逐项一致。关着时返回空表。
    pub fn throttle_plans(&mut self) -> Vec<crate::entity::ctx::ThrottlePlan> {
        let config = crate::entity::mob::throttle::Config::of(&self.level.block_game_rules());
        if !config.enabled() {
            return Vec::new();
        }
        let players = self.level.player_views();
        let time = self.game_time();
        crate::entity::mob::throttle::plans_for_tick(
            self.level.entities_table_mut(),
            time,
            config,
            &players,
        )
    }

    /// 两段式并行驱动的算阶段之前调用：把实体表切进「这一刻正在 tick」的状态。
    pub fn begin_entity_tick(&mut self) {
        self.tick_claims = None;
        self.level.begin_entity_tick();
    }

    /// `parent` 或 `partner` 这一刻已经繁殖过。
    ///
    /// Whether `parent` or `partner` already bred this tick.
    pub(crate) fn bred_this_tick(&self, parent: EntityUid, partner: EntityUid) -> bool {
        self.tick_claims
            .as_ref()
            .is_some_and(|claims| claims.bred.contains(&parent) || claims.bred.contains(&partner))
    }

    /// 记下 `parent` 和 `partner` 这一刻繁殖了。
    ///
    /// Record that `parent` and `partner` bred this tick.
    pub(crate) fn note_breeding(&mut self, parent: EntityUid, partner: EntityUid) {
        self.claims().bred.extend([parent, partner]);
    }

    /// 这一刻已有召唤铁傀儡的落地给 `villager` 记上了 `GOLEM_DETECTED_RECENTLY`。
    ///
    /// A golem summon landing already marked `GOLEM_DETECTED_RECENTLY` on `villager` this tick.
    pub(crate) fn golem_told(&self, villager: EntityUid) -> bool {
        self.tick_claims
            .as_ref()
            .is_some_and(|claims| claims.golem_told.contains(&villager))
    }

    /// `ServerPlayer.setEntityOnShoulder` 的空肩判断：刻初视图里的空肩数减去这一刻已经落地
    /// 的上肩，还有剩就记下一只、返回真；玩家不在或两肩都满返回假。
    ///
    /// The free-shoulder check of `ServerPlayer.setEntityOnShoulder`: free shoulders in the
    /// tick-start view minus the perches already landed this tick. When one is left, record
    /// the perch and return true; false when the player is gone or both shoulders are full.
    pub(crate) fn claim_shoulder(&mut self, player: EntityUid) -> bool {
        let Some(view) = self.level.player_view(player) else {
            return false;
        };
        let free =
            usize::from(view.shoulder_left.is_none()) + usize::from(view.shoulder_right.is_none());
        let taken = self.tick_claims.as_ref().map_or(0, |claims| {
            claims.perched.iter().filter(|&&uid| uid == player).count()
        });
        if taken >= free {
            return false;
        }
        self.claims().perched.push(player);
        true
    }

    /// 记下召唤铁傀儡的落地给 `villager` 记上了 `GOLEM_DETECTED_RECENTLY`。
    ///
    /// Record that a golem summon landing marked `GOLEM_DETECTED_RECENTLY` on `villager`.
    pub(crate) fn tell_golem(&mut self, villager: EntityUid) {
        self.claims().golem_told.push(villager);
    }

    #[cold]
    fn claims(&mut self) -> &mut TickClaims {
        self.tick_claims.get_or_insert_with(Box::default)
    }

    /// `getMinY`。
    pub fn min_y(&self) -> i32 {
        self.level.min_y()
    }

    /// `getMaxY`。
    pub fn max_y(&self) -> i32 {
        self.level.max_y()
    }

    /// `Level.getSeaLevel()`。
    ///
    /// `Level.getSeaLevel()`.
    pub fn sea_level(&self) -> i32 {
        self.level.sea_level()
    }

    /// 所在维度的事实表，见 [`Level::dimension`](crate::level::Level::dimension)。
    ///
    /// The dimension's fact table; see [`Level::dimension`](crate::level::Level::dimension).
    pub fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.level.dimension()
    }

    /// `environmentAttributes().getValue(WATER_EVAPORATES, pos)`：没有群系改它，就是维度层的值
    /// （下界为真）。放水、冰化、湿海绵、滴水石锥读它。
    ///
    /// `WATER_EVAPORATES` at `pos`: no biome changes it, so it is the dimension layer
    /// (true in the Nether). Read by buckets, ice, wet sponges and dripstone.
    pub fn water_evaporates(&self, _pos: BlockPos) -> bool {
        let dim = self.dimension();
        crate::timeline::boolean(
            mc_bamboo_data::timeline::Attribute::WaterEvaporates,
            dim,
            dim.attributes.water_evaporates,
            || self.level().clock_ticks(),
        )
    }

    /// 重生锚使用与重生时共用同一项属性。 / The anchor uses the same rule on click and respawn.
    pub(crate) fn respawn_anchor_works(&self) -> bool {
        let dim = self.dimension();
        crate::timeline::boolean(
            mc_bamboo_data::timeline::Attribute::RespawnAnchorWorks,
            dim,
            dim.attributes.respawn_anchor_works,
            || self.level().clock_ticks(),
        )
    }

    /// 在维度和群系值之上叠加时间线。 / Apply timelines over dimension and biome values.
    pub fn increased_fire_burnout(&self, pos: BlockPos) -> bool {
        crate::timeline::boolean(
            mc_bamboo_data::timeline::Attribute::IncreasedFireBurnout,
            self.dimension(),
            self.level().fire_burnout_base(pos),
            || self.level().clock_ticks(),
        )
    }

    /// `isInsideBuildHeight`。
    pub fn is_inside_build_height(&self, y: i32) -> bool {
        (self.min_y()..=self.max_y()).contains(&y)
    }

    /// `hasChunkAt`：只看区块坐标是否在合法范围内，不看这一格有没有真正加载。
    ///
    /// `hasChunkAt` for the command position check: the chunk coordinate is in range.
    /// This world treats every in-range chunk as present.
    pub fn has_chunk_at(&self, pos: BlockPos) -> bool {
        (pos.x >> 4).abs() <= VALID_CHUNK_BOUND && (pos.z >> 4).abs() <= VALID_CHUNK_BOUND
    }

    /// `isInWorldBounds`。
    pub fn is_in_world_bounds(&self, pos: BlockPos) -> bool {
        self.is_inside_build_height(pos.y)
            && (-WORLD_BOUND..WORLD_BOUND).contains(&pos.x)
            && (-WORLD_BOUND..WORLD_BOUND).contains(&pos.z)
    }

    /// `isInValidBounds`：`setBlock` 用的范围。
    fn is_in_valid_bounds(&self, pos: BlockPos) -> bool {
        self.is_inside_build_height(pos.y)
            && (pos.x >> 4).abs() <= VALID_CHUNK_BOUND
            && (pos.z >> 4).abs() <= VALID_CHUNK_BOUND
    }

    /// `getWorldBorder().isWithinBounds(pos)`：读 `Level` 给的边界快照。
    ///
    /// `getWorldBorder().isWithinBounds(pos)`: read the border snapshot from `Level`.
    pub fn is_within_world_border(&self, pos: BlockPos) -> bool {
        self.world_border().is_within_bounds_pos(pos)
    }

    /// 官方 `ServerLevel.mayInteract(player, pos)`：玩家不受出生点保护、`pos` 也在世界边界
    /// 里面才能动这一格。`player` 是玩家的实体 ID。
    ///
    /// Official `ServerLevel.mayInteract(player, pos)`: a player may touch `pos` only when
    /// not spawn protected there and `pos` is inside the world border. `player` is the
    /// player's entity id.
    pub fn player_may_interact(&self, player: crate::entity::EntityUid, pos: BlockPos) -> bool {
        !self.level.spawn_protected(player, pos) && self.is_within_world_border(pos)
    }

    /// 这一格的方块实体本刻是不是已经 tick 过，见 [`BlockTicks::entity_ticked_this_tick`]。
    pub fn entity_ticked_this_tick(&self, pos: BlockPos) -> bool {
        self.ticks.entity_ticked_this_tick(pos)
    }

    /// `getHeight(MOTION_BLOCKING, x, z)`：这一列挡运动的最高方块上面一格。
    ///
    /// `getHeight(MOTION_BLOCKING, x, z)`: one above the column's top
    /// motion-blocking block.
    pub fn motion_blocking_y(&self, pos: BlockPos) -> i32 {
        self.level.heightmap_y(pos)
    }

    /// `Level.getWorldBorder()`，方块逻辑和实体逻辑读到的同一份快照。
    ///
    /// `Level.getWorldBorder()`: the same snapshot block and entity logic read.
    pub fn world_border(&self) -> crate::WorldBorder {
        self.level.world_border()
    }

    /// `isFaceSturdy`：世界里这一格的这个面能不能支撑东西。
    ///
    /// 大部分方块的结果在 `STATE_FACTS` 里。竹子这类方块的形状跟着渲染偏移走，要按位置算；
    /// `moving_piston` 官方标了 `dynamicShape`，支撑形状来自方块实体的碰撞形状，也跟着动画走。
    pub fn is_face_sturdy(&self, pos: BlockPos, face: Direction, support: SupportType) -> bool {
        self.is_state_face_sturdy(self.block_state(pos), pos, face, support)
    }

    /// `state.isFaceSturdy(level, pos, face, support)`：按传进来的状态算，不重新读这一格。
    ///
    /// 形状更新拿到的邻居状态可能比世界里的新或者旧，官方用的是传进来的那个；但 `moving_piston`
    /// 的形状照样从这一格的方块实体读，所以要带上世界和位置，不能只查状态的表。
    pub fn is_state_face_sturdy(
        &self,
        state: BlockState,
        pos: BlockPos,
        face: Direction,
        support: SupportType,
    ) -> bool {
        if state.is(blocks::MOVING_PISTON) {
            let boxes = state.collision_boxes(self, pos, CollisionContext::Empty);
            return shape::is_supporting(&boxes, face, support);
        }
        // `ShulkerBoxBlock.getBlockSupportShape`：盖子打开时只剩背面那一层薄板。
        if state.is_a(BlockAncestor::ShulkerBoxBlock) {
            let open = self
                .block_entity::<ShulkerBoxEntity>(pos)
                .is_some_and(|entity| !entity.is_closed());
            if open {
                let boxes = [open_support_shape(state.get(FACING))];
                return shape::is_supporting(&boxes, face, support);
            }
            return shape::is_supporting(&shape::support_boxes(state, pos), face, support);
        }
        if state
            .block()
            .offset
            .is_some_and(|offset| offset.moves_shape)
        {
            return shape::is_supporting(&shape::support_boxes(state, pos), face, support);
        }
        state.is_face_sturdy(face, support)
    }

    /// `getBrightness(layer, pos)`：只看天空光或者只看方块光。
    pub fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        self.note_access(pos, false);
        self.level.brightness(layer, pos)
    }

    /// `getBlockEntity(pos) instanceof SignBlockEntity` 之后读到的内容，不是告示牌时是 `None`。
    pub fn sign(&self, pos: BlockPos) -> Option<SignContent> {
        self.note_access(pos, false);
        self.level.sign(pos)
    }

    /// 改写告示牌的内容。不是告示牌方块时什么也不做，返回 `false`。
    pub fn set_sign(&mut self, pos: BlockPos, content: SignContent) -> bool {
        self.note_access(pos, true);
        self.level.set_sign(pos, content)
    }

    /// `getBlockEntity(pos) instanceof SkullBlockEntity` 时的 `getNoteBlockSound`。
    ///
    /// 音符盒的 `getCustomSoundId` 读上面那一格，见 [`crate::behaviour::machines`] 里的音符盒。
    pub fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        self.note_access(pos, false);
        self.level.note_block_sound(pos)
    }

    /// `CopperGolemStatueBlockEntity` 组件表里的自定义名文本标签。
    pub fn statue_custom_name(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        self.note_access(pos, false);
        self.level.statue_custom_name(pos)
    }

    /// 把铜傀儡的自定义名写进雕像方块实体的组件表（`createStatue`）。
    pub fn set_statue_custom_name(&mut self, pos: BlockPos, name: Option<mc_bamboo_nbt::Tag>) {
        self.note_access(pos, true);
        self.level.set_statue_custom_name(pos, name);
    }

    /// `getBlockEntity(pos)` 之后按类型取。
    pub fn block_entity<T: BlockEntity>(&self, pos: BlockPos) -> Option<&T> {
        self.note_access(pos, false);
        self.level.block_entity_dyn(pos)?.as_any().downcast_ref()
    }

    /// 这一格有没有方块实体。
    pub fn has_block_entity(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        self.level.has_block_entity(pos)
    }

    /// 这一格容器里非空的物品。对照漏斗吸物品时用。
    ///
    /// Non-empty stacks in the container at this cell. Used when comparing a hopper pull.
    pub fn container_contents(&mut self, pos: BlockPos) -> Vec<(i32, i32)> {
        let mut found = Vec::new();
        let _ = self.with_container(pos, &mut |container| {
            for slot in 0..container.size() {
                let stack = container.get(slot);
                if !stack.is_empty() {
                    found.push((stack.item, stack.count));
                }
            }
        });
        found
    }

    /// 报告这一格（以及双箱另一半）的方块或容器内容变了，叫醒关注它们的睡眠条目。
    ///
    /// Report a block or container change at this cell to the sleepers watching it.
    pub(crate) fn notify_changed(&mut self, pos: BlockPos) {
        if self.quiet == 0 {
            self.notify_changed_always(pos);
        }
    }

    /// 真改了容器内容的静默写累计次数。漏斗在自己的 tick 前后各读一次，
    /// 差值不为零说明这一刻有部分吸入 / 送出，不能睡。
    pub(crate) fn content_writes(&self) -> usize {
        self.content_writes
    }

    /// 吸取盒里、或者 `entityInside` 会扫到的格子里有没有活着的物品实体。
    /// 判定和两条原路径共用同一份格子范围 / 相交函数；空间索引只查附近的实体。
    ///
    /// Whether a living item sits in the suck box or can trigger `entityInside`.
    /// Uses the exact shared predicates and the entity spatial index.
    pub(crate) fn hopper_has_items(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        let suck = crate::hopper::suck_box(pos);
        let mut found = false;
        self.level.for_each_entity_in(suck, &mut |public| {
            if found || public.removed {
                return;
            }
            if matches!(public.kind, crate::entity::KindPublic::Item { .. })
                && public.bounding_box().intersects(suck)
            {
                found = true;
            }
        });
        if found {
            return true;
        }
        // `entityInside` 扫的格子比吸取盒低两格；这段范围也查一次。
        let (min, max) = crate::hopper::hopper_cells_touched(suck);
        let lower = crate::shape::Aabb::new(
            f64::from(min.x),
            f64::from(min.y),
            f64::from(min.z),
            f64::from(max.x + 1),
            f64::from(max.y + 1),
            f64::from(max.z + 1),
        );
        self.level.for_each_entity_in(lower, &mut |public| {
            if found || public.removed {
                return;
            }
            if matches!(public.kind, crate::entity::KindPublic::Item { .. }) {
                let (cells_min, cells_max) =
                    crate::hopper::hopper_cells_touched(public.bounding_box());
                if cells_min.x <= pos.x
                    && cells_max.x >= pos.x
                    && cells_min.y <= pos.y
                    && cells_max.y >= pos.y
                    && cells_min.z <= pos.z
                    && cells_max.z >= pos.z
                {
                    found = true;
                }
            }
        });
        found
    }

    /// 静默写 / 只读访问里也要发的一次：战利品表解包真的改了容器内容。
    /// 没有任何关注登记时直接返回，写入热路径不额外查容器位置。
    pub(crate) fn notify_changed_always(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.notify_storage_change(pos);
    }

    /// 这一格的物品栏，见 [`Level::with_container`]。
    ///
    /// 堆肥桶没有方块实体，官方 `ComposterBlock.getContainer` 按等级现做一个容器，这里同样处理。
    pub(crate) fn with_container(
        &mut self,
        pos: BlockPos,
        f: &mut dyn FnMut(&mut dyn crate::container::Container),
    ) -> bool {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        self.with_container_inner(pos, f, WakeMode::Always)
    }

    /// 只读地看这一格的容器。漏斗每刻读目标容器时走这里：读不该叫醒旁边睡着的
    /// 漏斗（漏斗链会互相读，否则谁都睡不着）。战利品表解包仍然是写，会通知。
    ///
    /// Read-only container access. A hopper probing its neighbour must not wake
    /// a sleeping hopper watching that cell; unpacking a loot table is a write.
    pub(crate) fn peek_container<R>(
        &mut self,
        pos: BlockPos,
        mut f: impl FnMut(&dyn crate::container::Container) -> R,
    ) -> Option<R> {
        self.note_access(pos, true);
        self.quiet += 1;
        self.level.wake_block_entity(pos);
        let mut result = None;
        let present = self.with_container_inner(
            pos,
            &mut |container| {
                #[cfg(debug_assertions)]
                let before = (0..container.size())
                    .map(|slot| container.get(slot))
                    .collect::<Vec<_>>();
                result = Some(f(&*container));
                #[cfg(debug_assertions)]
                let after = (0..container.size())
                    .map(|slot| container.get(slot))
                    .collect::<Vec<_>>();
                #[cfg(debug_assertions)]
                debug_assert_eq!(before, after, "peek_container 的回调只准读，不准写");
            },
            WakeMode::OnlyUnpack,
        );
        self.quiet -= 1;
        present.then_some(result).flatten()
    }

    /// 漏斗「先取一件，失败再放回」的静默写。没有内容变化时不叫醒关注者；
    /// 调试构建里断言恢复后和原来的槽位表逐位相同（物品、数量、组件都比）。
    ///
    /// A silent hopper write that restores its slot list on failure. Debug builds
    /// assert the restored contents match exactly; a real change must notify.
    pub(crate) fn silent_container<R>(
        &mut self,
        pos: BlockPos,
        f: &mut dyn FnMut(&mut dyn crate::container::Container) -> R,
    ) -> Option<R> {
        self.quiet += 1;
        let mut result = None;
        let mut changed = false;
        let present = self.with_container_inner(
            pos,
            &mut |container| {
                if container.edits_one_slot() {
                    // 普通槽位表只比动过的格子，不用抄一份整张表。
                    // A plain slot list compares only the touched slots instead of a copy.
                    let mut tracked = crate::container::Tracked::new(container);
                    result = Some(f(&mut tracked));
                    changed = tracked.changed();
                    return;
                }
                let before = (0..container.size())
                    .map(|slot| container.get(slot))
                    .collect::<Vec<_>>();
                result = Some(f(container));
                changed = (0..container.size())
                    .map(|slot| container.get(slot))
                    .ne(before);
            },
            WakeMode::OnlyUnpack,
        );
        self.quiet -= 1;
        if !present {
            return None;
        }
        if !changed {
            debug_assert!(result.is_some(), "静默写没改内容时也要把结果带出来");
        }
        if changed {
            self.content_writes += 1;
            self.notify_changed(pos);
        }
        result
    }

    fn with_container_inner(
        &mut self,
        pos: BlockPos,
        f: &mut dyn FnMut(&mut dyn crate::container::Container),
        wake: WakeMode,
    ) -> bool {
        self.note_access(pos, true);
        if wake == WakeMode::Always {
            self.level.wake_block_entity(pos);
        }
        // 静默写 / 只读访问也不叫醒这一格自己的实体：只有真改了内容才叫醒。
        // 官方 `RandomizableContainerBlockEntity.getItem/removeItem/setItem/isEmpty`
        // 都先 `unpackLootTable(null)`；漏斗、投掷器和发射器走这条路。双箱两半
        // 合成一张 `CompoundContainer`，两半都要解包。
        // Vanilla's `getItem/removeItem/setItem/isEmpty` all unpack the loot table first;
        // hoppers, droppers and dispensers use this path. A double chest combines both
        // halves, so both are unpacked.
        // 只有战利品表解包是真写：读路径下它也要叫醒本格和关注者。
        // Unpacking a loot table is a real write, even on a read path.
        if self.level.unpack_loot_table(pos) && wake == WakeMode::OnlyUnpack {
            self.level.wake_block_entity(pos);
            self.notify_changed_always(pos);
        }
        let state = self.block_state(pos);
        for other in self.other_halves(pos, state) {
            self.level.unpack_loot_table(other);
        }
        if state.is_a(BlockAncestor::ComposterBlock) {
            return crate::composter::with_container(self, pos, f);
        }
        if crate::block_container::is_block_container(state) {
            return crate::block_container::with_container(self, pos, f);
        }
        if let Some(found) = crate::machine_container::try_with_container(self, pos, f) {
            return found;
        }
        self.level.with_container(pos, f)
    }

    /// `pos` 这个容器在别的格子上的另一半。只有箱子会成双，别的方块不用问，
    /// 见 [`Level::container_positions`]。
    ///
    /// The cells of the container at `pos` other than `pos`. Only chests pair up, so other
    /// blocks need no lookup.
    fn other_halves(
        &self,
        pos: BlockPos,
        state: BlockState,
    ) -> impl Iterator<Item = BlockPos> + use<> {
        let cells = if state.is_a(BlockAncestor::ChestBlock) {
            self.level.container_positions(pos)
        } else {
            Vec::new()
        };
        cells.into_iter().filter(move |&other| other != pos)
    }

    /// 这四种方块容器的槽位表，见 [`Level::with_slots`]。
    ///
    /// Slot list for those four block containers. See [`Level::with_slots`].
    pub(crate) fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [mc_bamboo_protocol::item::ItemStack]),
    ) -> bool {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        // 陶罐的 `getTheItem/splitTheItem/setTheItem` 和漏斗/比较器读这一格都解包。
        // A decorated pot's `getTheItem/splitTheItem/setTheItem`, hoppers and comparators
        // all unpack the table before touching its single slot.
        self.level.unpack_loot_table(pos);
        self.level.with_slots(pos, len, f)
    }

    /// 几个人开着这一格，见 [`Level::container_open_count`]。
    ///
    /// How many have this cell open. See [`Level::container_open_count`].
    pub(crate) fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.note_access(pos, false);
        self.level.container_open_count(pos)
    }

    /// `ContainerOpenersCounter.incrementOpeners/decrementOpeners` 里的计数。
    pub(crate) fn change_container_open_count(&mut self, pos: BlockPos, delta: i32) {
        self.note_access(pos, true);
        self.level.change_container_open_count(pos, delta);
        self.notify_changed(pos);
    }

    /// 这一格容器现在的槽位，见 [`Level::slots_at`]。
    ///
    /// The container slots at this position. See [`Level::slots_at`].
    pub(crate) fn slots_at(&self, pos: BlockPos) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, false);
        self.level.slots_at(pos)
    }

    /// 比较器从这一格的容器读到的模拟信号，见 [`Level::container_signal`]。
    pub(crate) fn container_signal(&self, pos: BlockPos) -> i32 {
        self.note_access(pos, false);
        self.level.container_signal(pos)
    }

    /// 这一格命令方块实体的红石相关字段，见 [`Level::command_block`]。
    ///
    /// This cell's command block fields, see [`Level::command_block`].
    pub fn command_block(&self, pos: BlockPos) -> Option<crate::level::CommandBlockFlags> {
        self.note_access(pos, false);
        self.level.command_block(pos)
    }

    /// `CommandBlockEntity.setPowered`，见 [`Level::set_command_block_powered`]。
    pub(crate) fn set_command_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.note_access(pos, true);
        self.level.set_command_block_powered(pos, powered);
    }

    /// 写 `conditionMet`，见 [`Level::set_command_block_condition_met`]。
    pub(crate) fn set_command_block_condition_met(&mut self, pos: BlockPos, met: bool) {
        self.note_access(pos, true);
        self.level.set_command_block_condition_met(pos, met);
    }

    /// 这一格容器背后的方块位置，见 [`Level::container_positions`]。
    pub(crate) fn container_positions(&self, pos: BlockPos) -> Vec<BlockPos> {
        self.note_access(pos, false);
        self.level.container_positions(pos)
    }

    /// 带着这一格的漏斗方块实体运行一段代码，见 [`Level::with_hopper`]。
    pub(crate) fn with_hopper(
        &mut self,
        pos: BlockPos,
        f: &mut dyn FnMut(&mut crate::hopper::HopperEntity),
    ) -> bool {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        self.level.with_hopper(pos, f)
    }

    /// 只读地看一个漏斗的时间字段。漏斗从上方漏斗吸物品时只比较时刻，不该把对方叫醒。
    ///
    /// Read a hopper's time fields without waking it.
    pub(crate) fn peek_hopper(
        &mut self,
        pos: BlockPos,
        f: &mut dyn FnMut(&crate::hopper::HopperEntity),
    ) {
        self.note_access(pos, true);
        self.quiet += 1;
        let _ = self.level.with_hopper(pos, &mut |hopper| f(&*hopper));
        self.quiet -= 1;
    }

    /// `Level.setBlockEntity`：放进这一格并登记 ticker。状态不收方块实体时和官方一样什么也不做，
    /// 只打一条警告，说明有地方放错了。
    ///
    /// 游戏事件监听表照 `LevelChunk.addAndRegisterBlockEntity` → `addGameEventListener`：
    /// 只有 `GameEventListener.Provider`（幽匿感测体一族）登进去，漏斗、熔炉、移动中的活塞
    /// 都不进表，没有监听者时分发入口的空表判断才省得下。换下来的旧方块实体在官方是
    /// `setRemoved` 但不注销；Bamboo 的表按坐标找当前的方块实体，留着那一行也只会被跳过，
    /// 所以换成非监听者时顺手注销，表保持干净。
    ///
    /// The game event table follows `LevelChunk.addAndRegisterBlockEntity` →
    /// `addGameEventListener`: only a `GameEventListener.Provider` (the sculk
    /// family) joins it, so hoppers, furnaces and moving pistons stay out and the
    /// empty-table check at the dispatch entry keeps paying off. Vanilla marks a
    /// replaced block entity removed without unregistering it; Bamboo resolves
    /// the row by position to the current block entity, which would just skip it,
    /// so replacing with a non-listener unregisters to keep the table tight.
    pub fn set_block_entity(&mut self, entity: Box<dyn BlockEntity>) {
        let pos = entity.pos();
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        let state = self.block_state(pos);
        if !state.has_block_entity() {
            warn!(
                "Trying to set block entity at {} {} {}, but state {} does not allow it",
                pos.x,
                pos.y,
                pos.z,
                state.block().name
            );
            return;
        }
        if let Some(table) = self.level.game_event_listeners_mut() {
            if crate::game_event::registry::is_listener(&*entity) {
                table.add_block_entity(&*entity);
            } else {
                table.remove_block_entity(pos);
            }
        }
        self.level.insert_block_entity(entity);
    }

    /// `Level.removeBlockEntity`：连同游戏事件监听表里这一格一起注销
    /// （`LevelChunk.removeBlockEntity` → `removeGameEventListener`）。
    ///
    /// `Level.removeBlockEntity`, unregistering this cell from the game event
    /// table as well (`LevelChunk.removeBlockEntity` → `removeGameEventListener`).
    pub fn remove_block_entity(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        let _ = self.level.remove_block_entity(pos);
        if let Some(table) = self.level.game_event_listeners_mut() {
            table.remove_block_entity(pos);
        }
    }

    /// 见 [`Level::take_lectern_book`]。
    ///
    /// See [`Level::take_lectern_book`].
    pub(crate) fn take_lectern_book(
        &mut self,
        pos: BlockPos,
    ) -> Option<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, true);
        self.level.take_lectern_book(pos)
    }

    /// 带着这一格的方块实体运行一段代码。这段时间它不在表里，[`BlockEntities::get`] 是 `None`，
    /// [`BlockEntities::contains`] 仍算它在，除非回调里把它删了。要读它的比较器检查先排进队列，
    /// 放回去之后按请求顺序再跑，然后这个函数才返回。
    ///
    /// Runs code with this cell's block entity. For the call it is out of the map, so
    /// [`BlockEntities::get`] is `None`, while [`BlockEntities::contains`] still counts it unless
    /// the callback removes it. Comparator checks that need it are queued and run, in request
    /// order, after it is put back and before this function returns.
    pub fn with_block_entity<T: BlockEntity, R>(
        &mut self,
        pos: BlockPos,
        f: impl FnOnce(&mut T, &mut World) -> R,
    ) -> Option<R> {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        let (id, mut entity) = self.level.take_block_entity_at(pos)?;
        self.begin_held_reads();
        let result = entity
            .as_any_mut()
            .downcast_mut::<T>()
            .map(|typed| f(typed, self));
        self.level.put_block_entity(pos, id, entity);
        self.end_held_reads();
        result
    }

    /// `HopperBlock.entityInside` 用的那一半：叫醒本格漏斗并跑官方的 `tryMoveItems`，
    /// 但不因为「实体碰到了漏斗」就叫醒关注这一格的所有漏斗。真正改了物品的
    /// 写入会各自通知（容器内容、物品实体的堆变化）。
    ///
    /// Entity-inside writes: wake this hopper, but do not wake every watcher of the cell
    /// just because an item overlapped it. Real content changes notify individually.
    pub(crate) fn with_block_entity_for_entity<T: BlockEntity, R>(
        &mut self,
        pos: BlockPos,
        f: impl FnOnce(&mut T, &mut World) -> R,
    ) -> Option<R> {
        self.quiet += 1;
        let result = self.with_block_entity(pos, f);
        self.quiet -= 1;
        result
    }

    /// `level.blockEvent(pos, block, paramA, paramB)`。`block` 是排进队列的方块。
    pub fn block_event(
        &mut self,
        pos: BlockPos,
        block: &'static Block,
        param_a: i32,
        param_b: i32,
    ) {
        self.note_access(pos, true);
        let block = BlockState(block.default_state).block_id();
        let event = BlockEvent {
            pos,
            block,
            param_a,
            param_b,
        };
        let existed = self.level.block_event_queued(event);
        self.level
            .observe(Observation::BlockEventQueued { event, existed });
        self.level.push_block_event(event);
    }

    /// `ServerLevel.runBlockEvents`：按排队的顺序一直处理到队列空，处理中新排进来的同一轮执行。
    ///
    /// 所在区块不能 tick 的事件收进 `blockEventsToReschedule`，这一轮全部处理完之后
    /// 才按原顺序加回队列，下一刻再看。处理成功的事件记成 [`Effect::BlockEvent`]，
    /// 由调用方发给附近的玩家。
    pub fn run_block_events(&mut self) {
        let mut reschedule = Vec::new();
        while let Some(event) = self.level.pop_block_event() {
            if !self.level.chunk_ticks_blocks(event.pos.chunk()) {
                reschedule.push(event);
                continue;
            }
            let state = self.block_state(event.pos);
            if state.block_id() != event.block {
                continue;
            }
            self.begin_trigger(Trigger::BlockEvent {
                pos: event.pos,
                kind: event.block,
                param_a: event.param_a,
                param_b: event.param_b,
            });
            if state.trigger_event(self, event.pos, event.param_a, event.param_b) {
                self.push_effect(Effect::BlockEvent {
                    pos: event.pos,
                    block: event.block,
                    param_a: event.param_a,
                    param_b: event.param_b,
                });
            }
            self.level.observe(Observation::TriggerEnd);
        }
        self.level.reschedule_block_events(reschedule);
    }

    /// 驱动循环在每次触发开始前报一次边界。
    pub fn begin_trigger(&self, trigger: Trigger) {
        self.level.observe(Observation::TriggerBegin(trigger));
    }

    /// 切换录制包装的记账模式，见 [`Observation::RecordMode`]。
    pub fn set_record_mode(&self, mode: crate::level::RecordMode) {
        self.level.observe(Observation::RecordMode(mode));
    }

    /// 取走 `Count` 模式累计的读写项数，别的 `Level` 实现返回 0。
    pub fn take_counted_reads(&self) -> u64 {
        self.level.take_counted_reads()
    }

    /// 一条到期的方块计划刻的边界。
    pub fn begin_scheduled_trigger(&self, pos: BlockPos, kind: usize) {
        self.begin_trigger(Trigger::ScheduledTick { pos, kind });
    }

    /// 一条到期的流体计划刻的边界。
    pub fn begin_fluid_trigger(&self, pos: BlockPos, kind: i32) {
        self.begin_trigger(Trigger::ScheduledFluidTick { pos, kind });
    }

    /// 一次触发结束。
    pub fn end_trigger(&self) {
        self.level.observe(Observation::TriggerEnd);
    }

    /// `Level.tickBlockEntities`：按 ticker 列表的顺序运行每刻的方块实体。
    ///
    /// 实体在 tick 期间不在表里，`get` 是 `None`。要读它的比较器检查和潜影盒的邻居更新先排进队列，
    /// 放回去之后、下一个 ticker 之前按请求顺序跑完。顺序不改。方块 oracle 会跳过熔炉和酿造台。
    ///
    /// `Level.tickBlockEntities` runs each block entity in ticker order.
    ///
    /// The entity is out of the map while it ticks, so `get` is `None`. Comparator checks that
    /// need it, and a shulker's neighbour updates, are queued and run in request order after it
    /// is put back and before the next ticker. The order does not change. The block oracle skips
    /// furnaces and brewing stands.
    pub fn tick_block_entities(&mut self) {
        let now = self.ticks.now();
        // `LevelChunk.isTicking(pos)` 的第一条是 `getWorldBorder().isWithinBounds(pos)`：
        // 按方块坐标判断，跨边界的区块里一部分 ticker 跑、一部分停。边界在这一刻的
        // "world border" 阶段已经推进过，整段用同一个盒子。要在 `begin` 之前同步：
        // `begin` 会把这一刻到点的睡眠条目直接转醒，数值留给 `tick` 自己推进，
        // 出了边界的不会跑，必须先按公式停在上一刻。
        let border = self.level.world_border().block_box();
        self.level.sync_block_entity_border(border);
        // 关注登记变了就把新的 16³ 段交给实体表；没有登记时这两步都是空操作。
        self.sync_watched_sections();
        self.deliver_entity_wakes();
        self.level.begin_block_entity_tick(now);
        while let Some((pos, id)) = self.level.next_block_entity_ticker() {
            // 前一个 ticker 可能改了物品的堆，事件在这一刻还没跑到它时就要交付。
            self.deliver_entity_wakes();
            // 官方先判 `shouldTickBlocksAt(pos)`，再判 `LevelChunk.isTicking(pos)`
            // （边界内、区块能 tick）；跳过的 ticker 留在列表里，运行顺序不变。
            if !self.level.chunk_ticks_blocks(pos.chunk())
                || !border.contains(pos)
                || !self.level.runs_block_entity_tick(pos)
            {
                continue;
            }
            let Some(entity) = self.level.take_block_entity(pos, id) else {
                continue;
            };
            // 熔炉 / 酿造台自己的 tick 会改物品，那条写不经过容器写入口。
            // 有别的睡眠漏斗关注这一格时，真改了物品就通知它们。
            let watched = self.level.has_block_entity_watchers(pos);
            let before =
                watched.then(|| crate::machine_container::entity_container_items(&*entity));
            self.begin_trigger(Trigger::BlockEntityTick {
                pos,
                kind: self.block_state(pos).block_id(),
            });
            self.ticks.note_block_entity_tick(pos);
            self.run_taken_block_entity(pos, id, entity);
            if let Some(before) = before {
                let after = self
                    .level
                    .block_entity_dyn(pos)
                    .and_then(crate::machine_container::entity_container_items);
                if after.is_some_and(|after| Some(&after) != before.as_ref()) {
                    self.level.notify_block_entity_cell(pos);
                }
            }
            // 一次 tick 跑完后按实体自己的公式算下一次真正需要跑的时刻。
            let wake = self.level.block_entity_sleep_from(pos, now);
            self.level.schedule_block_entity_wake(pos, wake);
            self.level.observe(Observation::TriggerEnd);
        }
        self.deliver_entity_wakes();
        self.sync_watched_sections();
        self.level.end_block_entity_tick();
    }

    /// 把实体表攒下的位置事件按精确盒子交给方块实体表。事件按生成的先后到达，
    /// 叫醒按现有的游标规则决定这一刻跑还是下一刻跑。
    fn deliver_entity_wakes(&mut self) {
        for area in self.level.take_entity_wake_events() {
            self.level.notify_block_entity_box(area);
        }
    }

    /// 这一刻新登记 / 撤掉的关注盒子：把段集合交给实体表。放在方块实体阶段
    /// 结尾，下一刻的实体阶段才不会漏掉移动；阶段开头也同步一次。
    fn sync_watched_sections(&mut self) {
        if let Some(sections) = self.level.take_block_entity_watched_sections() {
            self.level.set_entity_watched_sections(sections);
        }
    }

    /// 缓存驱动：方块实体 tick 阶段的边界和每个 ticker 的一次触发。
    ///
    /// 和 [`Self::tick_block_entities`] 的循环逐行对齐，只是把「取出的实体跑一次 tick」
    /// 交给 `run_trigger`，让缓存能在守卫通过时直接套用效果。
    pub fn tick_block_entities_cached(
        &mut self,
        cache: &mut crate::cache::RedstoneCache,
        now: i64,
    ) {
        // 和 `tick_block_entities` 一样：这一刻的边界盒先交给方块实体表（出界的睡眠条目
        // 停在上一刻），再逐个 ticker 判 `LevelChunk.isTicking(pos)`。边界判断在触发之外：
        // 出界的 ticker 根本不进缓存，进了的那次 tick 自己不读边界，守卫不用管它。
        let border = self.level.world_border().block_box();
        self.level.sync_block_entity_border(border);
        self.level.begin_block_entity_tick(now);
        while let Some((pos, id)) = self.level.next_block_entity_ticker() {
            if !self.level.chunk_ticks_blocks(pos.chunk())
                || !border.contains(pos)
                || !self.level.runs_block_entity_tick(pos)
            {
                continue;
            }
            let trigger = Trigger::BlockEntityTick {
                pos,
                kind: self.block_state(pos).block_id(),
            };
            let taken = self
                .level
                .block_entity_dyn(pos)
                .map(|entity| crate::cache_run::TakenEntityFacts {
                    pos: Some(pos),
                    facts: Some(crate::recording::guard_facts::entity_facts(entity)),
                    time: crate::recording::guard_facts::entity_time_facts(entity, now),
                })
                .unwrap_or_default();
            // 取出实体放在 interpret 里：守卫阶段它还好好地在表里，
            // `block_entity_dyn` 能读到录制时的触发前状态。
            crate::cache_run::run_cached_trigger(self, cache, trigger, now, taken, |world| {
                let Some(entity) = world.take_block_entity_for_cache(pos, id) else {
                    return;
                };
                world.report_note_block_entity_tick(pos);
                world.run_taken_block_entity_for_cache(pos, id, entity);
                let wake = world.block_entity_sleep_from_for_cache(pos, now);
                world.schedule_block_entity_wake_for_cache(pos, wake);
            });
        }
        self.level.end_block_entity_tick();
    }

    /// 缓存驱动用：按 ticker 编号把实体从表里取出来。
    pub fn take_block_entity_for_cache(
        &mut self,
        pos: BlockPos,
        id: u64,
    ) -> Option<Box<dyn BlockEntity>> {
        self.note_access(pos, true);
        self.level.take_block_entity(pos, id)
    }

    /// 缓存驱动：解释执行时记下「这一格本刻 tick 过」并报给录制层。
    pub fn report_note_block_entity_tick(&mut self, pos: BlockPos) {
        self.ticks.note_block_entity_tick(pos);
        self.level.observe(Observation::NoteBlockEntityTick { pos });
    }

    /// 缓存重放：只落地 `BlockTicks` 的那笔记录，不再报观察事件。
    pub fn note_block_entity_tick_for_cache(&mut self, pos: BlockPos) {
        self.ticks.note_block_entity_tick(pos);
    }

    /// 缓存驱动用：拿出的实体跑完 `tick` 再放回去，并报一次最终状态供重放。
    pub fn run_taken_block_entity_for_cache(
        &mut self,
        pos: BlockPos,
        id: u64,
        mut entity: Box<dyn BlockEntity>,
    ) {
        self.note_access(pos, true);
        // 和 `run_taken_block_entity` 逐行对齐，只是多一步「把最终状态报给录制层」。
        for _ in 0..4 {
            self.begin_held_reads();
            entity.tick(self);
            let again = entity.resume_tick();
            self.level.put_block_entity(pos, id, entity);
            self.end_held_reads();
            if !again {
                self.report_piston_tick_state(pos);
                return;
            }
            let Some(next) = self.level.take_block_entity(pos, id) else {
                return;
            };
            entity = next;
        }
        self.level.put_block_entity(pos, id, entity);
        self.report_piston_tick_state(pos);
    }

    /// 把这一格 tick 完的 `PistonMoving` 报给录制层；没有实体时什么都不报。
    fn report_piston_tick_state(&self, pos: BlockPos) {
        let Some(entity) = self.level.block_entity_dyn(pos) else {
            return;
        };
        let Some(piston) = entity
            .as_any()
            .downcast_ref::<crate::behaviour::machines::PistonMoving>()
        else {
            // 不是移动活塞（熔炉、漏斗等）就不报，这种记录会因为别的守卫退回解释。
            return;
        };
        let (moved, direction, extending, source, progress, progress_o) = piston.observed_facts();
        self.level.observe(Observation::PistonTickState {
            pos,
            moved_state: moved,
            direction,
            extending,
            source,
            progress,
            progress_o,
        });
    }

    /// 缓存驱动用：按实体自己的公式算下一次真正需要跑的时刻。
    pub fn block_entity_sleep_from_for_cache(&mut self, pos: BlockPos, now: i64) -> Option<i64> {
        self.note_access(pos, false);
        self.level.block_entity_sleep_from(pos, now)
    }

    /// 缓存驱动用：把下一次要醒来的时刻排回去。
    pub fn schedule_block_entity_wake_for_cache(&mut self, pos: BlockPos, wake: Option<i64>) {
        self.note_access(pos, true);
        self.level.schedule_block_entity_wake(pos, wake);
    }

    /// 拿出的实体跑完 `tick` 再放回去，然后按请求顺序做排队的读取。
    /// 酿造台会在燃料通知之后停一次，读完再继续。
    ///
    /// Runs `tick` for an entity that was taken out, puts it back, then runs queued reads in
    /// request order. A brewing stand pauses after the fuel notification so those reads see the
    /// items from that moment.
    fn run_taken_block_entity(&mut self, pos: BlockPos, id: u64, mut entity: Box<dyn BlockEntity>) {
        self.note_access(pos, true);
        // 燃料和后面的酿造最多两段。多出来的次数只是拦住停不下来的实现。
        // Fuel and the brew after it are at most two segments. The extra iterations only stop
        // an implementation that never clears its resume flag.
        for _ in 0..4 {
            self.begin_held_reads();
            entity.tick(self);
            let again = entity.resume_tick();
            self.level.put_block_entity(pos, id, entity);
            self.end_held_reads();
            if !again {
                return;
            }
            let Some(next) = self.level.take_block_entity(pos, id) else {
                return;
            };
            entity = next;
        }
        self.level.put_block_entity(pos, id, entity);
    }

    /// 这一格的方块实体是不是正被拿在外面。
    ///
    /// Whether this cell's block entity is currently out of the map.
    pub(crate) fn block_entity_is_taken(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        self.level.is_block_entity_taken(pos)
    }

    fn begin_held_reads(&mut self) {
        self.held_reads.push(VecDeque::new());
    }

    /// 放回之后跑这一层里不再被挡住的读取。还要读更外层那份实体的，按原顺序交回去。
    ///
    /// After the put, runs reads in this frame that are no longer blocked. Reads that still
    /// need an outer taken entity are handed back in the same order.
    fn end_held_reads(&mut self) {
        let Some(mut frame) = self.held_reads.pop() else {
            return;
        };
        while let Some(item) = frame.pop_front() {
            if item.is_blocked(self) {
                self.defer_block_entity_read(item);
                for rest in frame.drain(..) {
                    self.defer_block_entity_read(rest);
                }
                return;
            }
            item.run(self);
        }
    }

    /// 现在有拿出的实体时排进当前这一层，否则马上跑。
    ///
    /// Queues onto the current frame while an entity is out. Otherwise runs it now.
    pub(crate) fn defer_block_entity_read(&mut self, item: DeferredRead) {
        if let Some(frame) = self.held_reads.last_mut() {
            frame.push_back(item);
            return;
        }
        if item.is_blocked(self) {
            let pos = item.pos();
            error!(
                "deferred block-entity read at {} {} {} is still blocked",
                pos.x, pos.y, pos.z
            );
            return;
        }
        item.run(self);
    }

    /// `getMaxLocalRawBrightness`：带上天空变暗的原始亮度。
    pub fn max_local_raw_brightness(&self, pos: BlockPos) -> i32 {
        self.brightness(LightLayer::Block, pos)
            .max(self.brightness(LightLayer::Sky, pos) - self.level.sky_darken())
    }

    /// `getMaxLocalRawBrightness(pos, skyDarken)`：雷暴时生物生成规则按 10 算。
    ///
    /// `getMaxLocalRawBrightness(pos, skyDarken)`: the monster spawn rule passes 10
    /// while thundering.
    pub fn max_local_raw_brightness_with(&self, pos: BlockPos, darken: i32) -> i32 {
        self.brightness(LightLayer::Block, pos)
            .max(self.brightness(LightLayer::Sky, pos) - darken)
    }

    /// `getHeight(WORLD_SURFACE, pos)`：最高的非空气方块上面一格。
    ///
    /// `getHeight(WORLD_SURFACE, pos)`: one above the highest non-air block.
    pub fn world_surface_y(&self, pos: BlockPos) -> i32 {
        self.level.world_surface_y(pos)
    }

    /// `getBrightness(LightLayer.BLOCK, pos)`：方块光。
    pub fn block_light(&self, pos: BlockPos) -> i32 {
        self.brightness(LightLayer::Block, pos)
    }

    /// `Level.isRaining()`：雨强超过 0.2 才算下雨。
    pub fn is_raining(&self) -> bool {
        self.level.block_weather().is_raining()
    }

    /// `PoiManager.getInRange(#bee_home, center, radius, ANY)`：转发到 `Level`
    /// 的 POI 查询，返回按官方遍历序排好的蜂巢 / 蜂箱位置。
    pub fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        self.level.beehives_near(center, radius)
    }

    /// `PoiManager.take`：在 `pos` 处扣一张匹配 `type_mask` 的 POI 票。
    ///
    /// `PoiManager.take`: consumes one ticket for a matching POI at `pos`.
    pub fn poi_take(&mut self, pos: BlockPos, type_mask: u32) -> bool {
        self.level.poi_take(pos, type_mask)
    }

    /// `PoiManager.release`：归还 `pos` 处 POI 的一张票。
    ///
    /// `PoiManager.release`: releases one ticket for the POI at `pos`.
    pub fn poi_release(&mut self, pos: BlockPos) -> bool {
        self.level.poi_release(pos)
    }

    /// `EnvironmentAttributeSystem.getValue(BEES_STAY_IN_HIVE, pos)`：主世界时间线，
    /// 再叠上 `RAIN` / `THUNDER` 两张天气层（强度大于 0 就置真）。
    ///
    /// Vanilla `EnvironmentAttributeSystem.getValue(BEES_STAY_IN_HIVE, pos)`: the
    /// overworld timeline, then the rain and thunder weather layers.
    pub fn bees_stay_in_hive(&self, _pos: BlockPos) -> bool {
        self.level.bees_stay_in_hive()
    }

    /// `EnvironmentAttributeSystem.getValue(CREAKING_ACTIVE, pos)`：嘎枝之心按昼夜激活。
    pub fn creaking_active(&self, _pos: BlockPos) -> bool {
        self.level.creaking_active()
    }

    /// `EnvironmentAttributeSystem.getValue(EYEBLOSSOM_OPEN, pos)`：眼眸花该不该张开；
    /// `None` 是 `TriState.DEFAULT`，眼眸花保持原样。
    ///
    /// Whether eyeblossoms should be open; `None` is `TriState.DEFAULT`, which keeps
    /// them as they are.
    pub fn eyeblossom_open(&self, _pos: BlockPos) -> Option<bool> {
        self.level.eyeblossom_open()
    }

    /// `Level.isThundering()`：雷暴强度和雨强的乘积超过 0.9 才算打雷。
    pub fn is_thundering(&self) -> bool {
        self.level.block_weather().is_thundering()
    }

    /// `Level.isRainingAt(pos)`：下雨、看得见天、这一格不低于 MOTION_BLOCKING 高度图，
    /// 而且群系在这一格的降水类型是雨（雪不算）。
    pub fn is_raining_at(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        level_is_raining_at(&*self.level, pos)
    }

    /// `FireBlock.isNearRain(pos)`：这一格和四个水平邻居里有一格在下 RAIN。
    pub fn is_near_rain(&self, pos: BlockPos) -> bool {
        [pos, pos.west(), pos.east(), pos.north(), pos.south()]
            .into_iter()
            .any(|at| self.is_raining_at(at))
    }

    /// `getDifficulty().getId()`，权威副本在全局快照里。
    pub fn difficulty_id(&self) -> i32 {
        self.level.difficulty_id()
    }

    /// 这一刻世界里的玩家快照，按加入顺序。
    ///
    /// This tick's player snapshots, in join order.
    pub fn player_views(&self) -> Vec<crate::entity::ctx::PlayerView> {
        self.level.player_views()
    }

    /// 玩家快捷栏九格，见 [`crate::level::Level::player_hotbar`]。
    pub(crate) fn player_hotbar(&self, uid: crate::entity::EntityUid) -> Option<[ItemStack; 9]> {
        self.level.player_hotbar(uid)
    }

    /// `Entity.isInWaterOrRain()`，见 [`crate::level::Level::player_in_water_or_rain`]。
    pub fn player_in_water_or_rain(&self, player: &crate::entity::ctx::PlayerView) -> bool {
        self.level.player_in_water_or_rain(player)
    }

    /// 这名玩家在不在床上。
    ///
    /// Whether this player is sleeping.
    pub fn player_sleeping(&self, uid: crate::entity::EntityUid) -> bool {
        self.level.player_sleeping(uid)
    }

    /// 只取一个 `next_float()`，见 [`Level::next_random_float`]。
    pub fn next_random_float(&self) -> f32 {
        self.level.next_random_float()
    }

    /// `getRandom()`，也就是 `Level.random`。
    pub fn random(&self) -> &LegacyRandom {
        self.level.random().source()
    }

    /// 把一次 `finalizeSpawn` 里用副本随机源取过的数写回世界随机源。
    /// `LegacyRandom` 内部是 `Cell`，`&self` 就够；副本和真源同种子起步，
    /// 因此写回后的状态与一直用真源逐位相同。
    ///
    /// Write back the draws made on a copied `LegacyRandom` during one
    /// `finalizeSpawn`. Its state is a `Cell`, so `&self` suffices.
    pub fn set_level_random_seed(&self, seed: i64) {
        self.level.random().source().set_seed_raw(seed);
    }

    /// `finalizeSpawn` 里排一个骑士坐骑/骑手：此时新实体还没构造，`World` 拿不到
    /// 生成入口里的 `&mut Entity`，所以只记参数，由 [`Self::finish_jockeys`] 落地。
    ///
    /// Queue a jockey mount/rider from `finalizeSpawn`; [`Self::finish_jockeys`]
    /// creates the entity and links both sides.
    pub fn queue_jockey(&mut self, request: crate::entity::mob::spawn::JockeyRequest) {
        self.jockeys.push(request);
    }

    /// 记下一个已经造好并跑完 `finalizeSpawn` 的骑手，由 [`Self::finish_jockeys`]
    /// 在父实体进表后放进世界并骑上去。
    ///
    /// Record a rider already built and finalized; [`Self::finish_jockeys`] adds it and
    /// mounts it once the parent is in the table.
    pub(crate) fn queue_ready_rider(&mut self, rider: crate::entity::Entity) {
        self.ready_riders.push(rider);
    }

    /// 骑手跑自己的 `finalizeSpawn` 之前的骑士队列位置，交给 [`Self::spawn_detached_jockeys`]。
    ///
    /// The jockey queue position before a rider runs its own `finalizeSpawn`, for
    /// [`Self::spawn_detached_jockeys`].
    pub(crate) fn jockey_mark(&self) -> (usize, Option<EntityUid>) {
        (self.jockeys.len(), self.existing_jockey_vehicle)
    }

    /// 骑手自己的 `finalizeSpawn` 掷中了鸡骑士、随后又 `startRiding` 别的坐骑：官方
    /// `Entity.startRiding` 先 `stopRiding()`，新造的鸡（`finalizeSpawn(JOCKEY)`、
    /// `setChickenJockey(true)`、`addFreshEntity`）空着留在世界里，附近找到的鸡也只是被下了车。
    /// 这里把 `mark` 之后排进来的鸡照样生成、不骑，找到的旧鸡不再算坐骑。
    ///
    /// A rider whose own `finalizeSpawn` rolled a chicken jockey and then `startRiding`s
    /// another mount: vanilla's `Entity.startRiding` calls `stopRiding()` first, so a fresh
    /// chicken (`finalizeSpawn(JOCKEY)`, `setChickenJockey(true)`, `addFreshEntity`) stays in
    /// the world empty and a found one is merely left. Chickens queued after `mark` spawn
    /// unridden, and a found one no longer counts as the mount.
    pub(crate) fn spawn_detached_jockeys(&mut self, mark: (usize, Option<EntityUid>)) {
        let found = std::mem::replace(&mut self.existing_jockey_vehicle, mark.1);
        // 开着生成钩子时，找到的鸡本来要等 `finish_jockeys` 才标成鸡骑士；这里补上。
        // With spawn hooks on, a found chicken is normally marked in `finish_jockeys`.
        if let Some(chicken) = found
            && found != mark.1
            && self.level.entity_hooks().mask & crate::entity::hooks::SPAWN != 0
        {
            self.mark_chicken_jockey(chicken);
        }
        if self.jockeys.len() <= mark.0 {
            return;
        }
        let requests: Vec<_> = self.jockeys.drain(mark.0..).collect();
        for request in requests {
            let mut entity = self.prepare_entity(super::entity::Entity::by_mob_type(
                request.kind,
                request.position,
            ));
            super::entity::mob::spawn::snap_to(&mut entity, request.position, request.yaw, 0.0);
            entity.with_mob(|me, mob| {
                mob.y_head_rot = me.y_rot;
                mob.y_body_rot = me.y_rot;
            });
            let reason = request
                .reason
                .unwrap_or(super::entity::mob::spawn::SpawnReason::Jockey);
            super::entity::mob::spawn::finalize_spawn(self, request.kind, &mut entity, reason);
            if request.kind == super::entity::mob::MobType::Chicken {
                entity.with_mob(|_, mob| mob.chicken_jockey = true);
            }
            self.add_prepared_entity_with_reason(entity, reason.into());
        }
    }

    /// `Leashable.leashableLeashedTo(entity)`：以 `entity` 碰撞盒中心为中心、拴在它身上的
    /// 可拴实体。`entity` 可能正从表里借出，所以按它自己的碰撞盒定中心；每个实体按家段
    /// 只访问一次，跨段的不会重复。
    ///
    /// `Leashable.leashableLeashedTo(entity)` around the centre of `entity`'s box, which
    /// may be borrowed out of the table. Each leashable is visited once, by home
    /// section, so one straddling a section boundary is not repeated.
    pub(crate) fn nearby_leashed_to(&self, entity: &Entity) -> Vec<EntityUid> {
        crate::entity::mob::leash::leashed_in_area(
            self.level(),
            entity.bounding_box().center(),
            entity.id,
        )
    }

    pub(crate) fn shear_for_dispenser(
        &mut self,
        dispenser: BlockPos,
        pos: BlockPos,
        tool: &ItemStack,
    ) -> bool {
        use crate::entity::mob;
        let area = crate::shape::Aabb::new(0., 0., 0., 1., 1., 1.).at(pos);
        let mut ids = Vec::new();
        self.level
            .for_each_entity_in_section_order(area, &mut |row| {
                if !row.removed {
                    ids.push(row.uid);
                }
            });
        for id in ids {
            let Some(mut entity) = self.level.take_entity(id) else {
                continue;
            };
            let snipped = entity
                .with_leashable(|me, leash| mob::interact::shear_off_all(self, me, leash, None))
                .flatten()
                .unwrap_or(false);
            let mut shear = !snipped
                && entity
                    .kind
                    .mob()
                    .is_some_and(mob::interact::ready_for_shearing);
            // 世界方块事件（Paper 的 `BlockShearEntityEvent`）：先算出要掉的东西给监听方改；
            // 拒绝时当成剪不了，接着看下一只。没人听时只测一位。
            //
            // The world block event gets the drops to edit first; a vetoed shear counts as
            // unshearable and the next entity is tried. Unheard it costs one bit test.
            let mut drops = None;
            if shear && self.watches(crate::block_hooks::SHEAR) {
                let mut offered = entity
                    .with_mob(|me, mob| mob::interact::shear_drops(self, me, mob, tool))
                    .unwrap_or_default();
                if self.vetoes_shear(dispenser, id, tool.item, &mut offered) {
                    shear = false;
                } else {
                    drops = Some(offered);
                }
            }
            if shear {
                mob::interact::apply_shear(self, &mut entity, true, tool, drops);
                crate::entity::leash_knot::shear_game_event(
                    self,
                    block_center_public(pos),
                    None,
                    false,
                );
            }
            self.put_or_depart(entity);
            if shear || snipped {
                return true;
            }
        }
        false
    }

    /// `ServerLevelAccessor.getEntitiesOfClass(Chicken.class, box, ENTITY_NOT_BEING_RIDDEN)`
    /// 的只读近似：按 uid 升序返回范围内没人骑的鸡。供鸡骑士的第一支判定用。
    ///
    /// The read-only part of vanilla's nearby-chicken query: unridden chickens in
    /// the area, in ascending uid order, for the chicken-jockey first branch.
    pub fn nearby_unridden_chickens(&self, area: crate::shape::Aabb) -> Vec<EntityUid> {
        let mut found = Vec::new();
        self.level.for_each_entity_in(area, &mut |public| {
            if let super::entity::KindPublic::Mob(mob) = &public.kind
                && mob.mob_type == super::entity::mob::MobType::Chicken
                && public.passengers.is_empty()
                && public.vehicle.is_none()
            {
                found.push(public.uid);
            }
        });
        found
    }

    /// `getEntitiesOfClass(Entity.class, box, e -> !(e instanceof Player))`：表里碰到范围、
    /// 还没移除的实体（按 uid）。玩家不在实体表里。
    ///
    /// `getEntitiesOfClass(Entity.class, box, e -> !(e instanceof Player))`: table entities
    /// touching the box and not yet removed, by uid. Players are not in the table.
    pub fn entity_ids_in(&self, area: crate::shape::Aabb) -> Vec<EntityUid> {
        let mut found = Vec::new();
        self.level.for_each_entity_in(area, &mut |public| {
            if !public.removed {
                found.push(public.uid);
            }
        });
        found
    }

    /// `getEntitiesOfClass(LivingEntity.class, box)` 的位置：表里碰到范围的生物（按 uid），
    /// 再是碰到范围的玩家。龙息弹把云挪到第一个够近的活物脚下用。
    ///
    /// Positions of living entities in the box: mobs by uid, then players.
    pub fn living_positions_in(&self, area: crate::shape::Aabb) -> Vec<Vec3> {
        let mut found = Vec::new();
        self.level.for_each_entity_in(area, &mut |public| {
            if matches!(public.kind, super::entity::KindPublic::Mob(_)) && !public.removed {
                found.push(public.position);
            }
        });
        for player in self.player_views() {
            if crate::entity::arrow::player_box(&player).intersects(area) {
                found.push(player.position);
            }
        }
        found
    }

    /// `getEntitiesOfClass(AreaEffectCloud, box, cloud -> cloud.isAlive() && 粒子是龙息)`
    /// 里的第一朵（按 uid）。
    ///
    /// The first live dragon-breath cloud in the box.
    pub fn dragon_breath_cloud_in(&self, area: crate::shape::Aabb) -> Option<EntityUid> {
        let mut found = None;
        self.level.for_each_entity_in(area, &mut |public| {
            if found.is_some() || public.removed {
                return;
            }
            if let super::entity::KindPublic::AreaEffectCloud(cloud) = &public.kind
                && let crate::entity::area_effect_cloud::CloudParticle::Custom(tag) = &cloud.particle
                && crate::archive::tag::field(tag, "type").is_some_and(|kind| {
                    matches!(kind, mc_bamboo_nbt::Tag::String(name) if name == "minecraft:dragon_breath")
                })
            {
                found = Some(public.uid);
            }
        });
        found
    }

    /// `cloud.setRadius(getRadius() - amount)`（碰撞盒跟着刷新）。
    pub fn shrink_cloud(&mut self, cloud: EntityUid, amount: f32) {
        self.with_entity_mut(cloud, &mut |entity| {
            if let crate::entity::EntityKind::AreaEffectCloud(state) = &mut entity.kind {
                state.set_radius(state.radius - amount);
                entity.dimensions = state.dimensions();
            }
        });
    }

    /// 箭和风弹在自己的命中处理中暂时离表，回到弹射物一侧才有完整身份。
    /// During impact the projectile is detached. Defer the decision until its identity is available.
    pub(crate) fn ignite_by_dragon(&mut self, target: EntityUid, ticks: i32, dragon: EntityUid) {
        use crate::entity::hooks::{self, CombustCause};
        let landed = self.with_entity_mut(target, &mut |entity| {
            if !hooks::rejects_ignition(
                || Subject::of(entity, entity.kind.entity_type()),
                CombustCause::Dragon,
                Some(dragon),
                ticks,
            ) {
                entity.remaining_fire_ticks = entity.remaining_fire_ticks.max(ticks);
            }
        });
        if !landed {
            self.unlanded_ignites.push((target, ticks, dragon));
        }
    }

    pub(crate) fn finish_dragon_ignition(&mut self, entity: &mut Entity) {
        if self.unlanded_ignites.is_empty() {
            return;
        }
        let hooks = self.level.entity_hooks();
        self.unlanded_ignites.retain(|&(target, ticks, dragon)| {
            if target != entity.id {
                return true;
            }
            if !hooks.rejects_combust(
                || Some(Subject::of(entity, entity.kind.entity_type())),
                crate::entity::hooks::CombustCause::Dragon,
                Some(dragon),
                ticks,
            ) {
                entity.remaining_fire_ticks = entity.remaining_fire_ticks.max(ticks);
            }
            false
        });
    }

    /// 给一只已经进表的鸡设上 `Chicken.isChickenJockey`（Bamboo 里用它避免自然消失），
    /// 再返回它的 ID 供骑士关系落地。
    pub fn mark_chicken_jockey(&mut self, uid: EntityUid) -> bool {
        self.level.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|_, mob| {
                if mob.mob_type == super::entity::mob::MobType::Chicken {
                    mob.chicken_jockey = true;
                }
            });
        })
    }

    /// 鸡骑士第一支找到已有的鸡时记下载具 ID：`finish_jockeys` 不再新建鸡，
    /// 只把根实体（幼年僵尸）挂上去。
    ///
    /// The first chicken-jockey branch found an existing chicken: remember its id
    /// so `finish_jockeys` links the root instead of spawning a new one.
    pub fn set_existing_jockey_vehicle(&mut self, uid: EntityUid) {
        self.existing_jockey_vehicle = Some(uid);
    }

    /// `Husk.finalizeSpawn` 的骆驼尸壳分支命中：等根实体进表后由
    /// [`Self::finish_jockeys`] 生成尸壳骆驼和焦骸两名乘客。
    ///
    /// The camel-husk branch of `Husk.finalizeSpawn` fired: `finish_jockeys`
    /// creates the camel husk and the parched rider once the root is in the table.
    pub fn queue_husk_jockey(&mut self) {
        self.husk_jockey = true;
    }

    /// 加入被拒则作废本次备好的骑手，下一次生成从空队列开始。 / Discard riders prepared for a refused root.
    pub(crate) fn cancel_jockeys(&mut self) {
        self.jockeys.clear();
        self.ready_riders.clear();
        self.existing_jockey_vehicle = None;
        self.husk_jockey = false;
    }

    /// 生成入口在 `finalizeSpawn` 之后调用：按官方顺序构造排队的坐骑/骑手，
    /// 跑它们的 `finalizeSpawn`，放进世界，再 `startRiding`。返回这一批新实体的 ID。
    ///
    /// Called by spawn entry points after `finalizeSpawn`: build queued jockeys,
    /// run their `finalizeSpawn`, add them to the world and call `startRiding`.
    /// Returns the new entity ids.
    pub fn finish_jockeys(&mut self, root: EntityUid) -> Vec<EntityUid> {
        let existing = self.existing_jockey_vehicle.take();
        let requests = std::mem::take(&mut self.jockeys);
        let husk_jockey = std::mem::take(&mut self.husk_jockey);
        let mut added = Vec::with_capacity(requests.len());
        // `Mob.startRiding(vehicle, true, false)` 之后由 `addFreshEntityWithPassengers`
        // 跟着父实体进世界。
        // After `Mob.startRiding(vehicle, true, false)`, `addFreshEntityWithPassengers`
        // brings them in with the parent.
        for rider in std::mem::take(&mut self.ready_riders) {
            let uid = self
                .add_prepared_entity_with_reason(rider, crate::entity::hooks::SpawnReason::Summon);
            if uid < 0 {
                continue;
            }
            added.push(uid);
            self.start_riding(uid, root);
        }
        if husk_jockey {
            added.extend(self.finish_husk_jockey(root));
        }
        if let Some(vehicle) = existing {
            if self.level.entity_hooks().mask & crate::entity::hooks::SPAWN != 0 {
                self.mark_chicken_jockey(vehicle);
            }
            self.start_riding(root, vehicle);
        }
        for request in requests {
            let mut entity = self.prepare_entity(super::entity::Entity::by_mob_type(
                request.kind,
                request.position,
            ));
            super::entity::mob::spawn::snap_to(&mut entity, request.position, request.yaw, 0.0);
            entity.with_mob(|me, mob| {
                mob.y_head_rot = me.y_rot;
                mob.y_body_rot = me.y_rot;
            });
            // 官方 `finalizeSpawn(reason, null)`：父实体把原因原样传进来，只有
            // 骷髅/鸡骑士沿用 `JOCKEY`。
            //
            // Vanilla's `finalizeSpawn(reason, null)`: the parent passes its reason
            // through; only skeleton / chicken jockeys keep `JOCKEY`.
            let reason = request
                .reason
                .unwrap_or(super::entity::mob::spawn::SpawnReason::Jockey);
            if request.persistent {
                entity.with_mob(|_, mob| mob.persistence_required = true);
            }
            super::entity::mob::spawn::finalize_spawn(self, request.kind, &mut entity, reason);
            if request.kind == super::entity::mob::MobType::Chicken {
                self.level.with_entity_mut(entity.id, &mut |me| {
                    me.with_mob(|_, mob| mob.chicken_jockey = true);
                });
            }
            let uid = self.add_prepared_entity_with_reason(entity, reason.into());
            if uid < 0 {
                continue;
            }
            added.push(uid);
            let (vehicle, passenger) = if request.rider_is_vehicle {
                (uid, root)
            } else {
                (root, uid)
            };
            self.start_riding(passenger, vehicle);
        }
        added
    }

    /// `Husk.finalizeSpawn` 的三人组：`CamelHusk(NATURAL)` 先构造、跑
    /// `finalizeSpawn`、进表，尸壳用 `startRiding(force=true)` 骑上去；然后
    /// `Parched(NATURAL)` 同样构造、`snapTo` 到尸壳的朝向、跑 `finalizeSpawn`，
    /// 最后 `startRiding` 骑在同一头骆驼上。`addFreshEntityWithPassengers` 把
    /// 焦骸连同它的乘客树一起加进来；这里两层的乘客都在表里，直接逐个加。
    ///
    /// The three-mob group of `Husk.finalizeSpawn`: a `CamelHusk(NATURAL)` is
    /// built, finalized and added, then the husk mounts it with
    /// `startRiding(force=true)`; a `Parched(NATURAL)` is built, snapped to the
    /// husk's yaw, finalized and mounted on the same camel. The official
    /// `addFreshEntityWithPassengers` adds the parched and its passenger tree;
    /// both passengers are already linked here, so they are added one by one.
    fn finish_husk_jockey(&mut self, root: EntityUid) -> Vec<EntityUid> {
        let Some(root_public) = self.level.entity_public(root) else {
            return Vec::new();
        };
        let position = root_public.position;
        let yaw = root_public.yaw;
        let mut added = Vec::with_capacity(2);

        // `EntityTypes.CAMEL_HUSK.create(level, NATURAL)`：构造取实体自己的随机源
        // （UUID 两个 nextLong、朝向一个 nextFloat）和种子源的一个 nextLong。
        let mut camel = self.prepare_entity(super::entity::Entity::by_mob_type(
            super::entity::mob::MobType::CamelHusk,
            Vec3::default(),
        ));
        camel.position = position;
        super::entity::mob::spawn::finalize_spawn(
            self,
            super::entity::mob::MobType::CamelHusk,
            &mut camel,
            super::entity::mob::spawn::SpawnReason::Natural,
        );
        let camel_uid =
            self.add_prepared_entity_with_reason(camel, crate::entity::hooks::SpawnReason::Natural);
        if camel_uid < 0 {
            return added;
        }
        added.push(camel_uid);
        // `Husk.startRiding(camelHusk, true, true)`。
        self.start_riding_camel(root, camel_uid);

        // `EntityTypes.PARCHED.create(level, NATURAL)` + `snapTo(x, y, z, yRot, 0)`。
        let mut parched = self.prepare_entity(super::entity::Entity::by_mob_type(
            super::entity::mob::MobType::Parched,
            Vec3::default(),
        ));
        super::entity::mob::spawn::snap_to(&mut parched, position, yaw, 0.0);
        parched.with_mob(|me, mob| {
            mob.y_head_rot = me.y_rot;
            mob.y_body_rot = me.y_rot;
        });
        super::entity::mob::spawn::finalize_spawn(
            self,
            super::entity::mob::MobType::Parched,
            &mut parched,
            super::entity::mob::spawn::SpawnReason::Natural,
        );
        let parched_uid = self
            .add_prepared_entity_with_reason(parched, crate::entity::hooks::SpawnReason::Natural);
        if parched_uid < 0 {
            return added;
        }
        added.push(parched_uid);
        // `Parched.startRiding(camelHusk, false, false)`：骆驼还能再带一名乘客。
        self.start_riding_with_limit(parched_uid, camel_uid, 2);
        added
    }

    /// 官方 `Entity.startRiding(vehicle, force=false, emitEvent=false)`：两边都在表里
    /// 时按 `canAddPassenger`（一人）、`canRide`（冷却）和防环规则建立关系。
    ///
    /// Vanilla `Entity.startRiding(vehicle, false, false)`: link both sides in the
    /// entity table, following the one-passenger, cooldown and no-cycle rules.
    pub fn start_riding(&mut self, passenger: EntityUid, vehicle: EntityUid) -> bool {
        self.start_riding_with_limit(passenger, vehicle, 1)
    }

    /// `Husk.startRiding(camelHusk, force=true, emitEvent=true)`：`force` 跳过
    /// `canRide` / `canAddPassenger`，只留防环和冷却检查。
    ///
    /// `Husk.startRiding(camelHusk, true, true)`: `force` skips `canRide` and
    /// `canAddPassenger`, leaving only the cycle and cooldown checks.
    fn start_riding_camel(&mut self, passenger: EntityUid, vehicle: EntityUid) -> bool {
        let Some(public) = self.level.entity_public(vehicle) else {
            return false;
        };
        let list = public.passengers.clone();
        let Some(passenger_entity) = self.level.entity_public(passenger) else {
            return false;
        };
        let mut chain = Vec::new();
        let mut at = Some(vehicle);
        while let Some(uid) = at {
            chain.push(uid);
            at = self
                .level
                .entity_public(uid)
                .and_then(|public| public.vehicle);
        }
        if !super::entity::riding::can_start_riding_camel(
            passenger,
            passenger_entity.vehicle,
            &chain,
            &list,
        ) {
            return false;
        }
        if self.level.entity_hooks().rejects_ride(
            || Subject::published(&passenger_entity),
            passenger,
            vehicle,
            true,
            RideReason::Voluntary,
        ) {
            return false;
        }
        self.link_riding(passenger, vehicle);
        true
    }

    /// 同上，但允许载具带 `max_passengers` 名乘客（骆驼覆写 `canAddPassenger` 后是 2）。
    ///
    /// As above, but the vehicle may carry `max_passengers` riders (a camel's
    /// `canAddPassenger` override allows 2).
    pub fn start_riding_with_limit(
        &mut self,
        passenger: EntityUid,
        vehicle: EntityUid,
        max_passengers: usize,
    ) -> bool {
        let list = match self.level.entity_public(vehicle) {
            Some(public) => public.passengers.clone(),
            None => return false,
        };
        let Some(passenger_entity) = self.level.entity_public(passenger) else {
            return false;
        };
        let mut chain = Vec::new();
        let mut at = Some(vehicle);
        while let Some(uid) = at {
            if uid == passenger {
                return false;
            }
            chain.push(uid);
            at = self
                .level
                .entity_public(uid)
                .and_then(|public| public.vehicle);
        }
        // `Camel.canAddPassenger` 允许两名乘客；其余条件仍按 `startRiding` 的
        // 基类走（不潜行、冷却已过、不成环）。
        // `Camel.canAddPassenger` allows two passengers; the other base
        // `startRiding` conditions (no sneak, no cooldown, no cycle) remain.
        let allowed = if max_passengers > 1 {
            super::entity::riding::can_start_riding_camel(
                passenger,
                passenger_entity.vehicle,
                &chain,
                &list,
            ) && self.passenger_cooldown(passenger) <= 0
        } else {
            super::entity::riding::can_start_riding(
                passenger,
                passenger_entity.vehicle,
                self.passenger_cooldown(passenger),
                false,
                vehicle,
                &chain,
                &list,
            )
        };
        if !allowed {
            return false;
        }
        if self.level.entity_hooks().rejects_ride(
            || Subject::published(&passenger_entity),
            passenger,
            vehicle,
            true,
            RideReason::Voluntary,
        ) {
            return false;
        }
        self.link_riding(passenger, vehicle);
        true
    }

    fn link_riding(&mut self, passenger: EntityUid, vehicle: EntityUid) {
        self.level.with_entity_mut(passenger, &mut |entity| {
            entity.vehicle = Some(vehicle);
            super::entity::mob::shulker::on_start_riding(entity);
        });
        let mut view = None;
        self.level.with_entity_mut(vehicle, &mut |entity| {
            super::entity::riding::add_passenger(&mut entity.passengers, passenger, false);
            view = super::entity::riding::horse_mount_view(entity);
        });
        // `AbstractHorse.addPassenger`：乘客转成载具的视角。
        // `AbstractHorse.addPassenger`: the passenger snaps to the vehicle's view.
        if let Some((y_rot, x_rot)) = view {
            self.level.with_entity_mut(passenger, &mut |entity| {
                super::entity::riding::abs_snap_rotation_to(entity, y_rot, x_rot);
            });
        }
    }

    /// 船或矿车已挂好乘客关系：发上车事件，再按 `Mob.startRiding` 解开生物的拴绳。
    /// After a boat or minecart links a passenger, emit the mount effects before
    /// dropping a leashed mob's lead, as in `Mob.startRiding`.
    pub(crate) fn finish_vehicle_pickup(
        &mut self,
        position: Vec3,
        passenger: EntityUid,
        vehicle: EntityUid,
    ) {
        use crate::entity::mob::leash;

        self.game_event(
            crate::game_event::GameEvent::EntityMount,
            position,
            crate::game_event::dispatch::EventContext {
                source_entity: Some(passenger),
                ..Default::default()
            },
        );
        self.effects.push(Effect::StartedRiding { vehicle });
        let mut drop = None;
        self.with_entity_mut(passenger, &mut |entity| {
            drop = entity
                .with_mob(|me, mob| leash::begin_drop_leash(me, mob))
                .flatten();
        });
        if let Some(drop) = drop {
            leash::finish_drop_leash(self, drop);
        }
    }

    /// `LivingEntity.startRiding(vehicle)`（`force = false`）：骑手 `me` 正被驱动拿在手里。
    /// 按 `Entity.startRiding` 的顺序：已经骑着它就算了；载具得能接受乘客；
    /// 不能成环；`canRide`（冷却已过，生物不潜行）；`canAddPassenger`（载具现在没有乘客）。
    /// 成功后挂上关系，在载具位置发 `ENTITY_MOUNT`。
    ///
    /// `LivingEntity.startRiding(vehicle)` with `force = false`, for a rider `me` held by the
    /// driver. In `Entity.startRiding` order: already riding it fails; the vehicle must accept riders; no cycle; `canRide` (cooldown over, mobs never sneak);
    /// `canAddPassenger` (no passengers yet). On success link both sides and post
    /// `ENTITY_MOUNT` at the vehicle.
    pub(crate) fn mob_start_riding(&mut self, me: &mut crate::entity::Entity, vehicle: EntityUid) {
        if me.vehicle == Some(vehicle) {
            return;
        }
        let Some(public) = self.level.entity_public(vehicle) else {
            return;
        };
        if !crate::entity::riding::accepts_passengers(public.kind.entity_type()) {
            return;
        }
        let mut at = public.vehicle;
        while let Some(uid) = at {
            if uid == me.id {
                return;
            }
            at = self
                .level
                .entity_public(uid)
                .and_then(|public| public.vehicle);
        }
        if me.boarding_cooldown > 0 || !public.passengers.is_empty() {
            return;
        }
        if self.level.entity_hooks().rejects_ride(
            || Subject::of(me, me.kind.entity_type()),
            me.id,
            vehicle,
            true,
            RideReason::Voluntary,
        ) {
            return;
        }
        if me.vehicle.is_some() {
            self.mob_stop_riding(me);
            if me.vehicle.is_some() {
                return;
            }
        }
        me.vehicle = Some(vehicle);
        let passenger = me.id;
        let mut view = None;
        self.level.with_entity_mut(vehicle, &mut |entity| {
            super::entity::riding::add_passenger(&mut entity.passengers, passenger, false);
            view = super::entity::riding::horse_mount_view(entity);
        });
        if let Some((y_rot, x_rot)) = view {
            super::entity::riding::abs_snap_rotation_to(me, y_rot, x_rot);
        }
        self.game_event(
            crate::game_event::GameEvent::EntityMount,
            public.position,
            crate::game_event::dispatch::EventContext {
                source_entity: Some(passenger),
                ..Default::default()
            },
        );
        // `START_RIDING_TRIGGER`：载具的间接乘客里的玩家，游戏层按玩家表找。
        // `START_RIDING_TRIGGER`: the players among the vehicle's indirect passengers, found
        // by the game layer in the player table.
        self.effects.push(Effect::StartedRiding { vehicle });
    }

    /// 矛横扫路径中的非生物也会受伤。 / Apply a spear contact to a non-living entity.
    pub(crate) fn hurt_spear_nonliving(
        &mut self,
        uid: EntityUid,
        source: crate::entity::mob::DamageSource,
        amount: f32,
    ) -> bool {
        use crate::entity::KindPublic;
        let Some(public) = self.level.entity_public(uid) else {
            return false;
        };
        match public.kind {
            KindPublic::Painting(_)
            | KindPublic::Cushion(_)
            | KindPublic::ItemFrame(_)
            | KindPublic::LeashKnot { .. } => self.hurt_hanging(
                uid,
                crate::entity::hanging::HangingHurt {
                    creative_player: false,
                    attacker_is_mob: true,
                    ..crate::entity::hanging::HangingHurt::new(&source, amount)
                },
            ),
            KindPublic::EndCrystal(_) => self.hurt_mob(uid, source, amount),
            // 载具走和爆炸、投射物同一个 `VehicleEntity.hurtServer`。
            // Vehicles take the same `VehicleEntity.hurtServer` as explosions and projectiles.
            KindPublic::Boat(_) | KindPublic::Minecart(_) => {
                self.hurt_vehicle(uid, &source, amount, None)
            }
            _ => false,
        }
    }

    /// 挑落骑手时解除乘坐关系。 / Detach a rider struck by a dismounting spear.
    pub(crate) fn spear_dismount(&mut self, target: crate::entity::EntityUid, player: bool) {
        if player {
            self.effects.push(Effect::SpearDismountPlayer { target });
        } else if let Some(mut passenger) = self.level.take_entity(target) {
            self.stop_riding_with_reason(&mut passenger, RideReason::Other);
            self.level.put_entity(passenger);
        }
    }

    /// `LivingEntity.stopRiding()`：骑手 `me` 正被驱动拿在手里。先 `Entity.removeVehicle`
    /// （摘两边关系，载具的 `removePassenger` 给 60 刻冷却），再 `dismountVehicle`：载具还在
    /// 且脚下不是传送门时落到载具的 `getDismountLocationForPassenger`（疣猪兽是
    /// `Animal` 的 `DismountHelper` 版，别的用缺省的包围盒顶）。
    ///
    /// `LivingEntity.stopRiding()` for a rider `me` held by the driver: `Entity.removeVehicle`
    /// (unlink both sides; the vehicle's `removePassenger` sets a 60-tick cooldown), then
    /// `dismountVehicle`: with the vehicle still there and no portal under it, land at its
    /// `getDismountLocationForPassenger` (the `Animal` `DismountHelper` version for hoglins,
    /// the default box top otherwise).
    pub(crate) fn mob_stop_riding(&mut self, me: &mut crate::entity::Entity) {
        self.stop_riding_with_reason(me, RideReason::Voluntary);
    }

    /// [`crate::entity::ctx::Command::LeaveVehicle`]：乘客自己这一侧已经断开，载具名单里还有它
    /// 时摘掉，并照 `Entity.removeVehicle` 在载具位置发 `ENTITY_DISMOUNT`。
    ///
    /// [`crate::entity::ctx::Command::LeaveVehicle`]: the rider already let go; drop it from
    /// the vehicle's list if still there and post `ENTITY_DISMOUNT` at the vehicle as
    /// `Entity.removeVehicle` does.
    pub(crate) fn leave_vehicle(&mut self, me: &crate::entity::Entity, vehicle: EntityUid) {
        let mut listed = false;
        self.level.with_entity_mut(vehicle, &mut |entity| {
            listed = entity.passengers.contains(&me.id);
            entity.passengers.remove_uid(me.id);
        });
        if listed {
            self.rider_dismount_event(me.id, vehicle, dampens_vibrations(me));
        }
    }

    /// 按实际解绑原因执行下车。 / Dismount with the cause of the relationship change.
    pub(crate) fn stop_riding_with_reason(&mut self, me: &mut Entity, reason: RideReason) {
        let Some(vehicle) = me.vehicle else {
            return;
        };
        let public = self.level.entity_public(vehicle);
        let reason = if me.removed {
            RideReason::PassengerRemoved
        } else if public.as_ref().is_none_or(|p| p.removed) {
            RideReason::VehicleRemoved
        } else {
            reason
        };
        if self.level.entity_hooks().rejects_ride(
            || Subject::of(me, me.kind.entity_type()),
            me.id,
            vehicle,
            false,
            reason,
        ) {
            return;
        }
        self.remove_passenger_from(vehicle, me.id);
        let Some(public) = public else {
            super::entity::riding::dismount(me, None);
            return;
        };
        let portal = self
            .block_state(BlockPos::containing(public.position))
            .is_tagged(mc_bamboo_data::tags::block_tags::PORTALS);
        let location = match &public.kind {
            super::entity::KindPublic::Mob(mob)
                if !public.removed
                    && !portal
                    && !me.removed
                    && mob.mob_type.entity_type()
                        == mc_bamboo_data::registries::entity_type::HOGLIN =>
            {
                Some(super::entity::riding::animal_dismount_location(
                    self, &public, me,
                ))
            }
            _ => None,
        };
        if portal || me.removed {
            super::entity::riding::dismount(me, None);
            return;
        }
        super::entity::riding::stop_riding_at(me, &public, None, location);
    }

    fn passenger_cooldown(&self, passenger: EntityUid) -> i32 {
        self.level
            .entity(passenger)
            .map(|entity| entity.boarding_cooldown)
            .unwrap_or(0)
    }

    /// `BlockBehaviour.onExplosionHit` 里的 `getDrops`。假世界默认是空的。
    ///
    /// `getDrops` from `BlockBehaviour.onExplosionHit`. A world without loot returns nothing.
    pub(crate) fn explosion_block_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, true);
        self.level.explosion_block_drops(state, pos, source_type)
    }

    /// `DESTROY_WITH_DECAY` 的爆炸掉落：战利品参数带上爆炸半径。
    ///
    /// Explosion drops under `DESTROY_WITH_DECAY`: the loot parameters carry the radius.
    pub(crate) fn explosion_block_drops_decayed(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        radius: f32,
        source_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, true);
        self.level
            .explosion_block_drops_decayed(state, pos, radius, source_type)
    }

    /// 生物死时的战利品，见 [`Level::mob_loot_drops`]。
    pub(crate) fn mob_loot_drops(
        &mut self,
        loot: crate::entity::mob::MobDeathLoot,
        victim_entity: &crate::entity::Entity,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.level.mob_loot_drops(loot, victim_entity)
    }

    /// 玩家右键收获：`Block.dropFromBlockInteractLootTable` 求表，世界方块事件（Paper 的
    /// `PlayerHarvestBlockEvent`）可以改或清空收获物，再逐个 `popResource`。监听方拒绝时
    /// 返回假，什么都不掉。
    ///
    /// A player's harvest: evaluate the block-interact table, let the world block event edit
    /// or clear the items, then pop each. Returns false when a listener refuses.
    pub(crate) fn harvest(
        &mut self,
        table: &str,
        state: BlockState,
        pos: BlockPos,
        player: crate::entity::EntityUid,
        hand: mc_bamboo_core::Hand,
    ) -> bool {
        self.note_access(pos, true);
        let mut items = self
            .level
            .block_interact_loot(table, state, pos, Some(player));
        if self.vetoes_harvest(player, pos, state, hand, &mut items) {
            return false;
        }
        for stack in items {
            self.pop_resource(pos, stack);
        }
        true
    }

    /// `Block.getDrops`，见 [`Level::block_loot_drops`]。
    pub(crate) fn block_loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, true);
        self.level.block_loot_drops(state, pos, breaker_type)
    }

    /// 官方 `BlockState.spawnAfterBreak(level, pos, tool, dropExperience)`。
    ///
    /// `drop_experience` 为真时，经验方块按官方顺序抽经验：`DropExperienceBlock` /
    /// `RedStoneOreBlock` / 幽匿催化剂 / 感测体 / 尖啸体走 `tryDropExperience`
    /// （`IntProvider.sample(level.random)`，再过 `processBlockExperience`，精准采集清零），
    /// 刷怪笼直接 `popExperience(15 + nextInt(15) + nextInt(15))`、不过附魔。值大于 0 且
    /// `BLOCK_DROPS` 开着时 `ExperienceOrb.award` 在方块中心生成经验球。然后
    /// `InfestedBlock` 刷蠹虫（不看 `drop_experience`，看工具上的精准采集）。
    ///
    /// 官方的调用方：`Block.dropResources` 三个重载都传 `true`，挖掘那一支带玩家扣耐久之前
    /// 的主手拷贝，`Level.destroyBlock` 和别的直接掉落传空手；爆炸传空手，`drop_experience`
    /// 是「间接来源是玩家」。没有经验的方块一次切片索引就跳过，不碰随机源。
    ///
    /// Vanilla `BlockState.spawnAfterBreak(level, pos, tool, dropExperience)`.
    ///
    /// With `drop_experience`, experience blocks sample in vanilla order: `DropExperienceBlock`,
    /// `RedStoneOreBlock` and the sculk catalyst / sensor / shrieker go through
    /// `tryDropExperience` (`IntProvider.sample(level.random)`, then `processBlockExperience`,
    /// which silk touch zeroes), a spawner calls `popExperience(15 + nextInt(15) +
    /// nextInt(15))` without the enchantment step. A positive amount becomes orbs at the block
    /// centre through `ExperienceOrb.award` when `BLOCK_DROPS` is on. Then `InfestedBlock`
    /// spawns its silverfish (regardless of `drop_experience`, but not with silk touch).
    ///
    /// Vanilla callers: all three `Block.dropResources` overloads pass `true`; mining passes
    /// the player's main-hand copy taken before the durability loss, `Level.destroyBlock` and
    /// the other direct drops an empty hand. Explosions pass an empty hand and set
    /// `drop_experience` when the indirect source is a player. Blocks without experience skip
    /// in one slice lookup without touching the random source.
    pub fn spawn_after_break(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        tool: &mc_bamboo_protocol::item::ItemStack,
        drop_experience: bool,
    ) {
        if drop_experience
            && let Some(spec) = crate::block_experience::spec(state.block_id() as u32)
        {
            self.note_access(pos, true);
            let sampled = spec.sample(self.random());
            let mut amount = if spec.uses_tool_enchantments() {
                self.level.process_block_experience(tool, sampled)
            } else {
                sampled
            };
            // 世界方块事件（Paper 的 `BlockExpEvent`）可以改经验值，不能拒绝；改成零就不掉。
            // Listeners may edit the amount (zero drops none); the event cannot be vetoed.
            if amount > 0 {
                self.adjust_experience(pos, state, &mut amount);
            }
            // `tryDropExperience` 只在值大于 0 时调 `popExperience`；刷怪笼的值至少 15。
            // `popExperience` 再看 `BLOCK_DROPS`。
            //
            // `tryDropExperience` calls `popExperience` only for a positive amount; a spawner's
            // is at least 15. `popExperience` then checks `BLOCK_DROPS`.
            if amount > 0 && self.block_game_rules().block_drops {
                crate::entity::award(self, block_center(pos), amount);
            }
        }
        crate::entity::mob::infested::spawn_after_break(self, state, pos, tool);
    }

    /// `getBlockRandomPos`。
    pub(crate) fn block_random_pos(&self, origin: BlockPos, y_mask: i32) -> BlockPos {
        self.level.random().block_random_pos(origin, y_mask)
    }

    /// 这个区块里哪些区块段 `LevelChunkSection.isRandomlyTicking`，第 i 位是从底部数起的第 i 段。
    pub(crate) fn randomly_ticking_sections(&self, chunk: ChunkPos) -> u32 {
        self.level.randomly_ticking_sections(chunk)
    }

    /// `isLoaded`：所有区块都在内存里，只看高度和坐标的范围。
    pub fn is_loaded(&self, pos: BlockPos) -> bool {
        self.is_in_valid_bounds(pos)
    }

    /// 方块逻辑读到的游戏规则。
    ///
    /// The game rules block logic reads.
    pub fn block_game_rules(&self) -> crate::gamerules::BlockGameRules {
        self.level.block_game_rules()
    }

    /// `ServerLevel.canSpreadFireAround`：`fire_spread_radius_around_player` 为 `-1` 时不看玩家，
    /// 否则离所有玩家都不到这个距离火才蔓延。
    ///
    /// `ServerLevel.canSpreadFireAround`: `-1` skips the player check. Otherwise fire spreads
    /// only when some player is within that distance.
    pub fn can_spread_fire_around(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        let radius = self.block_game_rules().fire_spread_radius_around_player;
        // 官方在半径是 -1 时短路，不会调用 `anyPlayerCloseEnoughTo`。
        //
        // Vanilla short-circuits on -1 and does not call `anyPlayerCloseEnoughTo`.
        radius == -1 || self.level.any_player_close_enough_to(pos, radius)
    }

    /// `ServerLevel.anyPlayerCloseEnoughForSpawning(pos)`。
    pub fn any_player_close_enough_for_spawning(&self, pos: BlockPos) -> bool {
        self.level.any_player_close_enough_for_spawning(pos)
    }

    /// `getRawBrightness(pos, 0)`：天空光和方块光里亮的那个，不算天色。
    pub fn raw_brightness(&self, pos: BlockPos) -> i32 {
        self.brightness(LightLayer::Block, pos)
            .max(self.brightness(LightLayer::Sky, pos))
    }

    /// `getEffectiveSkyBrightness`：天空光减去天色变暗的部分。
    pub fn effective_sky_brightness(&self, pos: BlockPos) -> i32 {
        (self.brightness(LightLayer::Sky, pos) - self.level.sky_darken()).max(0)
    }

    /// `Level.getSkyDarken()`：这一刻由世界线程按官方 `updateSkyBrightness` 算好。
    pub fn sky_darken(&self) -> i32 {
        self.level.sky_darken()
    }

    /// `Level.isDarkOutside()`：床的 `when_dark` 规则读它。
    pub fn is_dark_outside(&self) -> bool {
        self.level.is_dark_outside()
    }

    /// `ServerPlayer.startSleepInBed` 的怪物检查，见 [`Level::monster_prevents_rest`]。
    ///
    /// The monster check in `ServerPlayer.startSleepInBed`; see
    /// [`Level::monster_prevents_rest`].
    pub fn monster_prevents_rest(&self, pos: BlockPos, player: [u8; 16]) -> bool {
        self.level.monster_prevents_rest(pos, player)
    }

    /// `getSignal`：`pos` 这一格朝 `direction` 输出多强的信号。
    ///
    /// 导体还要算上强充能它的邻居，这就是红石线能被旁边的方块“穿过”充能的原因。
    pub fn signal(&self, pos: BlockPos, direction: Direction) -> i32 {
        let state = self.block_state(pos);
        let signal = state.signal(self, pos, direction);
        if state.is_redstone_conductor() {
            signal.max(self.direct_signal_to(pos))
        } else {
            signal
        }
    }

    /// `hasSignal`。
    pub fn has_signal(&self, pos: BlockPos, direction: Direction) -> bool {
        self.signal(pos, direction) > 0
    }

    /// `getDirectSignal`。
    pub fn direct_signal(&self, pos: BlockPos, direction: Direction) -> i32 {
        self.block_state(pos).direct_signal(self, pos, direction)
    }

    /// `getDirectSignalTo`：周围六格强充能 `pos` 的最大值。
    pub fn direct_signal_to(&self, pos: BlockPos) -> i32 {
        let mut best = 0;
        for direction in Direction::ALL {
            best = best.max(self.direct_signal(pos.relative(direction), direction));
            if best >= 15 {
                break;
            }
        }
        best
    }

    /// `getControlInputSignal`：中继器和比较器读侧面的输入。
    /// `only_diodes` 为真时只认中继器和比较器，锁定用的是这种。
    pub fn control_input_signal(
        &self,
        pos: BlockPos,
        direction: Direction,
        only_diodes: bool,
    ) -> i32 {
        let state = self.block_state(pos);
        if only_diodes {
            if state.is_a(BlockAncestor::DiodeBlock) {
                self.direct_signal(pos, direction)
            } else {
                0
            }
        } else if state.is(blocks::REDSTONE_BLOCK) {
            15
        } else if state.is(blocks::REDSTONE_WIRE) {
            state.get(POWER)
        } else if state.is_signal_source() {
            self.direct_signal(pos, direction)
        } else {
            0
        }
    }

    /// `hasNeighborSignal`。
    pub fn has_neighbor_signal(&self, pos: BlockPos) -> bool {
        Direction::ALL
            .into_iter()
            .any(|direction| self.has_signal(pos.relative(direction), direction))
    }

    /// `getBestNeighborSignal`：周围六格给 `pos` 的最强信号。
    pub fn best_neighbor_signal(&self, pos: BlockPos) -> i32 {
        let mut best = 0;
        for direction in Direction::ALL {
            let signal = self.signal(pos.relative(direction), direction);
            if signal >= 15 {
                return 15;
            }
            best = best.max(signal);
        }
        best
    }

    /// `getBestOwnOrNeighbourSignal`。
    pub fn best_own_or_neighbour_signal(&self, pos: BlockPos) -> i32 {
        let state = self.block_state(pos);
        let own = if state.is_signal_source() {
            state.own_signal(self, pos)
        } else {
            0
        };
        self.best_neighbor_signal(pos).max(own)
    }

    /// `RedstoneWireBlock.getBlockSignal`：算导线的输入时先把导线的信号关掉，
    /// 不然导线自己的功率会绕回自己身上。官方的 `shouldSignal` 是方块实例上的字段。
    pub fn wire_block_signal(&mut self, pos: BlockPos) -> i32 {
        self.wire_should_signal = false;
        let signal = self.best_neighbor_signal(pos);
        self.wire_should_signal = true;
        signal
    }

    /// `pos` 这根线该有的功率（`calculateTargetStrength`），这一串邻居更新里算过、还作数就直接
    /// 给。没有记过输入时关掉导线的信号，用 `read` 算一次记下来，再用 `strength` 得出功率。
    /// 不能记的格子每次都是 `None`，由调用方照常算。
    ///
    /// The power the wire at `pos` should have (`calculateTargetStrength`), reused within this
    /// run of neighbour updates while it still holds. Unknown inputs are worked out by `read`
    /// with wire signals off, and `strength` turns inputs into power. A cell that cannot be
    /// kept always gives `None` and the caller evaluates it the usual way.
    pub(crate) fn wire_strength(
        &mut self,
        pos: BlockPos,
        read: impl FnOnce(&World, BlockPos) -> Option<WireInputs>,
        strength: impl FnOnce(&World, BlockPos, WireInputs) -> i32,
    ) -> Option<i32> {
        #[cfg(test)]
        if crate::wire_memo::OFF.get() {
            return None;
        }
        if let Some(known) = self.wire_memo.strength(pos) {
            return Some(known);
        }
        let inputs = self.wire_memo.get(pos).unwrap_or_else(|| {
            self.wire_should_signal = false;
            let inputs = read(self, pos);
            self.wire_should_signal = true;
            self.wire_memo.put(pos, inputs);
            inputs
        })?;
        let power = strength(self, pos, inputs);
        self.wire_memo.keep_strength(pos, power);
        Some(power)
    }

    /// 红石线此刻算不算信号源，见 [`World::wire_block_signal`]。
    pub const fn wire_should_signal(&self) -> bool {
        self.wire_should_signal
    }

    /// 红石记忆的每个读写入口，见 [`crate::LevelSideState`] 和 [`crate::RedstoneMemory`]。
    ///
    /// `World` 不把整张表交出去：这样录制实现能看见每次读了哪一格、写了哪一格。
    /// Every redstone-memory read/write goes through here; see [`crate::LevelSideState`].
    pub fn comparator_output(&self, pos: BlockPos) -> i32 {
        self.note_access(pos, false);
        self.level.comparator_output(pos)
    }

    pub fn set_comparator_output(&mut self, pos: BlockPos, signal: i32) {
        self.note_access(pos, true);
        self.level.set_comparator_output(pos, signal);
    }

    pub fn last_bookshelf_slot(&self, pos: BlockPos) -> Option<usize> {
        self.note_access(pos, false);
        self.level.last_bookshelf_slot(pos)
    }

    pub fn set_last_bookshelf_slot(&mut self, pos: BlockPos, slot: usize) {
        self.note_access(pos, true);
        self.level.set_last_bookshelf_slot(pos, slot);
    }

    pub fn is_jukebox_playing(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        self.level.is_jukebox_playing(pos)
    }

    pub fn set_jukebox_playing(&mut self, pos: BlockPos, playing: bool) {
        self.note_access(pos, true);
        self.level.set_jukebox_playing(pos, playing);
    }

    /// 在放的唱片机和各自的 `ticksSinceSongStarted`，按位置排好。
    ///
    /// Playing jukeboxes with their `ticksSinceSongStarted`, sorted by position.
    pub fn playing_jukeboxes(&self) -> Vec<(BlockPos, i64)> {
        self.level.playing_jukeboxes()
    }

    /// 写一台在放的唱片机的 `ticksSinceSongStarted`。
    ///
    /// Write a playing jukebox's `ticksSinceSongStarted`.
    pub fn set_jukebox_ticks(&mut self, pos: BlockPos, ticks: i64) {
        self.note_access(pos, true);
        self.level.set_jukebox_ticks(pos, ticks);
    }

    /// `TestBlockEntity.isPowered`。 / `TestBlockEntity.isPowered`.
    pub fn is_test_block_powered(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        self.level.is_test_block_powered(pos)
    }

    /// `TestBlockEntity.setPowered`。 / `TestBlockEntity.setPowered`.
    pub fn set_test_block_powered(&mut self, pos: BlockPos, powered: bool) {
        self.note_access(pos, true);
        self.level.set_test_block_powered(pos, powered);
    }

    /// `TestBlockEntity.hasTriggered`。 / `TestBlockEntity.hasTriggered`.
    pub fn is_test_block_triggered(&self, pos: BlockPos) -> bool {
        self.note_access(pos, false);
        self.level.is_test_block_triggered(pos)
    }

    /// 设 `TestBlockEntity.triggered`。 / Set `TestBlockEntity.triggered`.
    pub fn set_test_block_triggered(&mut self, pos: BlockPos, triggered: bool) {
        self.note_access(pos, true);
        self.level.set_test_block_triggered(pos, triggered);
    }

    pub fn crafter_disabled(&self, pos: BlockPos) -> u16 {
        self.note_access(pos, false);
        self.level.crafter_disabled(pos)
    }

    pub fn set_crafter_disabled(&mut self, pos: BlockPos, mask: u16) {
        self.note_access(pos, true);
        self.level.set_crafter_disabled(pos, mask);
    }

    pub fn set_crafter_crafting(&mut self, pos: BlockPos, remaining: i32) {
        self.note_access(pos, true);
        self.level.set_crafter_crafting(pos, remaining);
    }

    /// 全部还在倒数的合成器倒计时，见 `LevelSideState::crafter_crafting`。
    pub fn crafter_crafting(&self) -> Vec<(BlockPos, i32)> {
        self.level.crafter_crafting()
    }

    /// 这一格合成器还剩几刻，没有记录是 0。
    pub fn crafter_crafting_at(&self, pos: BlockPos) -> i32 {
        self.note_access(pos, false);
        self.level.crafter_crafting_at(pos)
    }

    pub fn forget_block_entity_memory(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.forget_block_entity_memory(pos);
    }

    pub fn set_pending_lectern(&mut self, facts: LecternFacts) {
        self.level.set_pending_lectern(facts);
    }

    pub fn take_pending_lectern(&mut self) -> Option<LecternFacts> {
        self.level.take_pending_lectern()
    }

    pub fn set_lectern(&mut self, pos: BlockPos, facts: LecternFacts) {
        self.note_access(pos, true);
        self.level.set_lectern(pos, facts);
    }

    pub fn lectern(&self, pos: BlockPos) -> Option<LecternFacts> {
        self.note_access(pos, false);
        self.level.lectern(pos)
    }

    pub fn clear_lectern(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.clear_lectern(pos);
    }

    pub fn forget_torch_toggles_before(&mut self, when: i64) {
        self.level.forget_torch_toggles_before(when);
    }

    pub fn record_torch_toggle(&mut self, pos: BlockPos, when: i64) {
        self.note_access(pos, true);
        self.level.record_torch_toggle(pos, when);
    }

    pub fn torch_toggle_count(&self, pos: BlockPos) -> usize {
        self.note_access(pos, false);
        self.level.torch_toggle_count(pos)
    }

    /// `getGameTime`。
    pub fn game_time(&self) -> i64 {
        self.level.observe(Observation::TimeRead);
        self.ticks.now()
    }

    /// `isUnobstructed(state, pos, context)`：放下这个状态不会卡住实体。
    pub fn is_unobstructed(
        &self,
        state: BlockState,
        pos: BlockPos,
        context: CollisionContext,
    ) -> bool {
        self.note_access(pos, false);
        let boxes = state.collision_boxes(self, pos, context);
        if boxes.is_empty() {
            return true;
        }
        let world_boxes: Vec<_> = boxes.iter().map(|bounds| bounds.at(pos)).collect();
        self.level.is_unobstructed(&world_boxes)
    }

    /// `scheduleTick(pos, block, delay)`。
    pub fn schedule_tick(&mut self, pos: BlockPos, block: &'static Block, delay: i32) {
        self.schedule_tick_with_priority(pos, block, delay, TickPriority::Normal);
    }

    /// `scheduleTick(pos, block, delay, priority)`。
    pub fn schedule_tick_with_priority(
        &mut self,
        pos: BlockPos,
        block: &'static Block,
        delay: i32,
        priority: TickPriority,
    ) {
        self.note_access(pos, true);
        let id = BlockState(block.default_state).block_id();
        self.level.observe(Observation::TickScheduled {
            pos,
            kind: i64::try_from(id).unwrap_or(i64::MAX),
            fluid: false,
            delay,
            priority,
            existed: self.ticks.has_scheduled_tick(pos, id),
        });
        self.ticks.schedule(pos, id, delay, priority);
    }

    /// 缓存守卫用的计划刻队列。
    pub fn ticks_ref(&self) -> &BlockTicks {
        self.ticks
    }

    /// 缓存驱动：取走录制包装刚产出的一条运行时记录。
    pub fn take_runtime_records(&self) -> Vec<crate::cache::RuntimeRecord> {
        self.level.runtime_records()
    }

    /// 缓存驱动：按排队顺序取一个方块事件。
    pub fn pop_block_event(&mut self) -> Option<BlockEvent> {
        self.level.pop_block_event()
    }

    /// 缓存驱动：这一格所在区块现在跑不跑方块逻辑。
    pub fn chunk_ticks_blocks(&self, chunk: ChunkPos) -> bool {
        self.level.chunk_ticks_blocks(chunk)
    }

    /// 缓存驱动：一轮结束后把推迟的事件按原顺序放回。
    pub fn reschedule_block_events(&mut self, events: Vec<BlockEvent>) {
        self.level.reschedule_block_events(events);
    }

    /// 缓存重放：按效果序列写一格方块，不触发邻居更新，也不报观察事件。
    /// `flags` 照旧登记广播和光照，见 [`Level::write_block`]。
    pub fn replay_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) {
        self.note_access(pos, true);
        self.wire_memo.forget();
        let _ = self.level.write_block(pos, state, flags);
        // Wakeups are replayed at their original point, before the write.
    }

    /// 缓存重放：写比较器输出，不报观察事件。
    pub fn replay_comparator(&mut self, pos: BlockPos, signal: i32) {
        self.note_access(pos, true);
        self.level.set_comparator_output(pos, signal);
    }

    /// 缓存重放：排一个方块事件，不报观察事件。
    pub fn replay_block_event(&mut self, event: BlockEvent) {
        self.level.push_block_event(event);
    }

    /// 缓存重放：排一个方块计划刻，不报观察事件。
    pub fn replay_scheduled_tick(
        &mut self,
        pos: BlockPos,
        block: usize,
        delay: i32,
        priority: TickPriority,
    ) {
        self.ticks.schedule(pos, block, delay, priority);
    }

    /// 缓存重放：排一个流体计划刻，不报观察事件。
    pub fn replay_scheduled_fluid_tick(&mut self, pos: BlockPos, fluid: i32, delay: i32) {
        self.ticks
            .schedule_fluid(pos, fluid, delay, TickPriority::Normal);
    }

    /// 缓存重放：按录下的全部字段造回 `PistonMoving` 并走原始 `insert`。移动中的活塞不是
    /// 游戏事件监听者，解释执行的 [`Self::set_block_entity`] 也不登记它，两边一致。
    ///
    /// Cache replay: rebuild `PistonMoving` from every recorded field and use the
    /// raw `insert`. A moving piston is not a game event listener, and the
    /// interpreted [`Self::set_block_entity`] does not register it either.
    pub fn replay_piston_moving(&mut self, f: PistonReplayFacts) {
        let entity = crate::behaviour::machines::PistonMoving::from_facts(
            f.pos,
            f.moved_state,
            f.direction,
            f.extending,
            f.source,
            f.progress,
            f.progress_o,
        );
        self.level.wake_block_entity(f.pos);
        self.level.insert_block_entity(Box::new(entity));
    }

    /// 缓存重放：把 tick 跑完后的 `PistonMoving` 原地写回表里那一个，
    /// 不动 ticker 的编号和顺序。只对 `BlockEntityTick` 的命中路径使用。
    pub fn replay_restore_piston_moving(&mut self, f: PistonReplayFacts) {
        let entity = crate::behaviour::machines::PistonMoving::from_facts(
            f.pos,
            f.moved_state,
            f.direction,
            f.extending,
            f.source,
            f.progress,
            f.progress_o,
        );
        self.level.replace_block_entity_for_cache(Box::new(entity));
    }

    /// 缓存重放：移除这一格的方块实体，走原始 `remove`，监听表照解释执行的
    /// [`Self::remove_block_entity`] 一样注销（表空时只是一次判断）。
    ///
    /// Cache replay: remove this cell's block entity through the raw `remove`,
    /// unregistering it from the listener table like the interpreted
    /// [`Self::remove_block_entity`] (a single check on an empty table).
    pub fn replay_remove_block_entity(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        let _ = self.level.remove_block_entity(pos);
        if let Some(table) = self.level.game_event_listeners_mut() {
            table.remove_block_entity(pos);
        }
    }

    /// 缓存重放：把这一格的槽位表整个换掉，走原始 `with_slots`。
    pub fn replay_container_slots(
        &mut self,
        pos: BlockPos,
        slots: Vec<mc_bamboo_protocol::item::ItemStack>,
    ) {
        self.notify_changed_always(pos);
        let len = slots.len();
        let mut it = slots.into_iter();
        let _ = self.level.with_slots(pos, len, &mut |target| {
            for slot in target.iter_mut() {
                if let Some(stack) = it.next() {
                    *slot = stack;
                }
            }
        });
    }

    /// 缓存重放：清掉这一格的容器。
    pub fn replay_clear_container(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.clear_container(pos);
    }

    /// 缓存重放：清掉比较器输出等红石记忆。
    pub fn replay_forget_block_entity_memory(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.forget_block_entity_memory(pos);
    }

    /// 缓存重放：解包这一格的战利品表。
    pub fn replay_unpack_loot_table(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.unpack_loot_table(pos);
    }

    /// `ContainerEntity.unpackChestVehicleLootTable(null)`：漏斗读实体容器
    /// （运输船）之前填好战利品表，见 [`Level::unpack_entity_container_loot_table`]。
    ///
    /// `ContainerEntity.unpackChestVehicleLootTable(null)`: fill a container
    /// entity's loot table before a hopper reads its slots.
    pub fn unpack_entity_container_loot_table(&mut self, entity: i32) {
        self.level.unpack_entity_container_loot_table(entity);
    }

    /// 缓存重放：活塞音高照样从世界随机源取一个数，再发 `Effect::Sound`。
    pub fn replay_piston_sound(&mut self, effect: crate::cache::PistonSoundEffect) {
        let pitch = self.level.next_random_float() * f32::from_bits(effect.scale)
            + f32::from_bits(effect.base);
        let source = mc_bamboo_data::SoundSource::from_id(effect.source);
        self.push_effect(Effect::Sound {
            sound: effect.sound,
            source,
            x: block_center(effect.pos).x,
            y: block_center(effect.pos).y,
            z: block_center(effect.pos).z,
            volume: f32::from_bits(effect.volume),
            pitch,
            except_initiator: effect.except_initiator,
            seed: None,
        });
    }

    /// `getBlockTicks().hasScheduledTick`。
    pub fn has_scheduled_tick(&self, pos: BlockPos, block: &Block) -> bool {
        self.note_access(pos, false);
        let id = BlockState(block.default_state).block_id();
        let result = self.ticks.has_scheduled_tick(pos, id);
        self.level.observe(Observation::TickQuery {
            pos,
            kind: id,
            will_tick_this_tick: false,
            result,
        });
        result
    }

    /// `getBlockTicks().willTickThisTick`。
    pub fn will_tick_this_tick(&self, pos: BlockPos, block: &Block) -> bool {
        self.note_access(pos, false);
        let id = BlockState(block.default_state).block_id();
        let result = self.ticks.will_tick_this_tick(pos, id);
        self.level.observe(Observation::TickQuery {
            pos,
            kind: id,
            will_tick_this_tick: true,
            result,
        });
        result
    }

    /// `scheduleTick(pos, fluid, fluid.getTickDelay(level))`，`fluid` 是流体的注册表 ID。
    pub fn schedule_fluid_tick(&mut self, pos: BlockPos, fluid: i32) {
        // 空的流体的 `getTickDelay` 是 0，官方也照样排，到期时什么也不做。
        let dimension = self.dimension();
        let delay = Fluid::of_type(fluid).map_or(0, |kind| kind.tick_delay(dimension));
        self.schedule_fluid_tick_with_delay(pos, fluid, delay);
    }

    /// `scheduleTick(pos, fluid, delay)`。
    pub fn schedule_fluid_tick_with_delay(&mut self, pos: BlockPos, fluid: i32, delay: i32) {
        self.note_access(pos, true);
        self.level.observe(Observation::TickScheduled {
            pos,
            kind: i64::from(fluid),
            fluid: true,
            delay,
            priority: TickPriority::Normal,
            existed: self.ticks.has_scheduled_fluid(pos, fluid),
        });
        self.ticks
            .schedule_fluid(pos, fluid, delay, TickPriority::Normal);
    }

    /// `setBlockAndUpdate`：`setBlock(pos, state, UPDATE_ALL)`。
    pub fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) -> bool {
        self.set_block(pos, state, UPDATE_ALL)
    }

    /// `setBlock(pos, state, flags)`。
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        self.set_block_limited(pos, state, flags, UPDATE_LIMIT)
    }

    /// `setBlock(pos, state, flags, updateLimit)`。
    pub fn set_block_limited(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        flags: u32,
        limit: u32,
    ) -> bool {
        if !self.is_in_valid_bounds(pos) {
            return false;
        }
        let Some(old) = self.set_block_state(pos, state, flags) else {
            return false;
        };
        // `onPlace` 可能又改了这一格，这时官方跳过后面所有的连锁。
        if self.block_state(pos) == state {
            self.after_block_changed(pos, old, state, flags, limit);
        }
        true
    }

    /// 导航在放置回调完成、邻居更新之前收到碰撞变化。重放也在这个时点通知。
    /// Notify after placement and before neighbour updates, including during replay.
    pub fn notify_navigation(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if self.level.begin_navigation_update(pos, old, new) {
            crate::entity::mob::navigation::block_changed(self, pos, old, new);
            self.level.end_navigation_update();
        }
    }

    /// `Level.setBlock` 在 `LevelChunk.setBlockState` 之后的部分。
    fn after_block_changed(
        &mut self,
        pos: BlockPos,
        old: BlockState,
        state: BlockState,
        flags: u32,
        limit: u32,
    ) {
        if flags & UPDATE_CLIENTS != 0 {
            self.notify_navigation(pos, old, state);
        }
        if flags & UPDATE_NEIGHBORS != 0 {
            self.update_neighbors_at(pos, old.block());
            if state.has_analog_output_signal() {
                self.update_neighbour_for_output_signal(pos, state.block());
            }
        }
        if flags & UPDATE_KNOWN_SHAPE == 0 && limit > 0 {
            let neighbour_flags = flags & !(UPDATE_NEIGHBORS | UPDATE_SUPPRESS_DROPS);
            old.update_indirect_neighbour_shapes(self, pos, neighbour_flags, limit - 1);
            self.update_neighbour_shapes(state, pos, neighbour_flags, limit - 1);
            state.update_indirect_neighbour_shapes(self, pos, neighbour_flags, limit - 1);
        }
    }

    /// `LevelChunk.setBlockState`：写入这一格。没有写入或者写入后被换掉时返回 `None`。
    ///
    /// 官方在区段全是空气、写入的也是空气时直接返回。那种情况只会把 `cave_air` 换成 `air`，
    /// 这个世界里没有 `cave_air`，所以这里不看区段。
    fn set_block_state(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        flags: u32,
    ) -> Option<BlockState> {
        self.note_access(pos, true);
        self.level.wake_block_entity(pos);
        self.notify_changed(pos);
        let old = self.block_state(pos);
        if old == state {
            return None;
        }
        if let Some(capture) = &mut self.capture
            && !capture.iter().any(|&(at, _)| at == pos)
        {
            capture.push((pos, old));
        }
        let block_changed = !old.is_same_block(state);
        let drops_own_contents = block_changed
            && old.has_block_entity()
            && !block_entity::keeps_block_entity(state, old)
            && flags & UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS == 0;
        // 掉落要取随机数，取的个数取决于每格有几件物品。物品表在写入之后就被换了，
        // 所以先抄一份槽位；双箱这里只算这一半，官方掉的是方块实体自己的槽位表。
        //
        // The draw count depends on how many items each slot holds. The list is replaced after
        // the write, so copy the slots first. A double chest drops only this half.
        // 破坏容器时官方 `BlockEntity.preRemoveSideEffects` 读的是解包后的表。
        // 潜影盒的 `playerWillDestroy` 更早，也走同一个钩子。
        // Vanilla drops the unpacked contents in `preRemoveSideEffects`; a shulker box
        // unpacks even earlier in `playerWillDestroy`.
        if drops_own_contents {
            self.level.unpack_loot_table(pos);
        }
        let dropped_stacks = drops_own_contents.then(|| self.slots_at(pos));
        // 破坏唱片机时 `popOutTheItem` → `setTheItem(EMPTY)`：正在放的歌先 `stop`（通知邻居），
        // 再取两个 `nextFloat`，然后无条件再 `onSongChanged`。物品在第一次通知之前已经是空的。
        //
        // Breaking a jukebox runs `popOutTheItem` → `setTheItem(EMPTY)`: a playing song `stop`s
        // (neighbors are told) before the two `nextFloat`s, then `onSongChanged` runs again.
        // The item is already empty before the first notification.
        let jukebox_count = dropped_stacks
            .as_ref()
            .filter(|_| old.is_a(BlockAncestor::JukeboxBlock))
            .map(|stacks| stacks.first().map(|stack| stack.count).unwrap_or(0))
            .unwrap_or(0);
        let jukebox_playing = jukebox_count > 0 && self.level.is_jukebox_playing(pos);
        if !self.level.write_block(pos, state, flags) {
            return None;
        }
        self.wire_memo.note_write(pos, old, state);

        // 换了方块，官方把方块实体一起删掉：先跑 remove 之前的副作用，再 remove。
        // 新状态自己声明要留下实体时（铜箱子这些）两步都跳过。
        let mut entity_dropped_contents = false;
        if block_changed && old.has_block_entity() && !block_entity::keeps_block_entity(state, old)
        {
            if flags & UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS == 0 && self.has_block_entity(pos) {
                // 活塞的 `finalTick`、熔炉和酿造台的掉落都在实体自己的回调里。
                // Piston `finalTick`, and furnace or brewing drops, run on the entity.
                self.pre_remove_block_entity(pos, old);
                entity_dropped_contents = block_entity::drops_own_contents(old);
            }
            self.remove_block_entity(pos);
        }
        // 比较器存的输出这些也跟着没了。
        if block_changed {
            self.level.forget_block_entity_memory(pos);
        }
        if jukebox_count > 0 {
            self.level.clear_container(pos);
            // `JukeboxSongPlayer.stop`：正在放才报 1011，然后 `onSongChanged`。两个 `nextFloat` 在这之后。
            // `JukeboxSongPlayer.stop`: 1011 only while a song is playing, then `onSongChanged`.
            // The two `nextFloat`s come after that.
            if jukebox_playing {
                // `stop` 先发无源的 `JUKEBOX_STOP_PLAY`，受影响状态是方块实体记的旧状态。
                // `stop` first emits a sourceless `JUKEBOX_STOP_PLAY` with the entity's old state.
                self.game_event_at_block(
                    crate::game_event::GameEvent::JukeboxStopPlay,
                    pos,
                    None,
                    Some(old),
                );
                self.level_event(1011, pos, 0);
                crate::block_container::on_jukebox_song_changed(old, self, pos);
            }
        }
        let moved_by_piston = flags & UPDATE_MOVE_BY_PISTON != 0;
        // 官方的方块实体在 `affectNeighborsAfterRemoval` 之前掉落，顺序影响取数。
        // 熔炉和酿造台有实体时已经在上面掉过，这里再掉一次随机数会翻倍。唱片机不在那一组里，
        // 弹出唱片的两个 `nextFloat` 仍走下面的 `pre_remove_side_effects`。
        //
        // Vanilla drops before `affectNeighborsAfterRemoval`. A furnace or brewing stand
        // that still had an entity already dropped above; dropping again would double the draws.
        // A jukebox is not in that group, so popping the disc still runs below.
        if let Some(stacks) = dropped_stacks
            && !entity_dropped_contents
        {
            block_entity::pre_remove_side_effects(old, self, pos, &stacks);
        }
        if jukebox_count > 0 {
            // `popOutTheItem` 末尾的 `onSongChanged`，在 `setRemoved` 的 1011 之前。
            // The `onSongChanged` at the end of `popOutTheItem`, before `setRemoved`'s 1011.
            crate::block_container::on_jukebox_song_changed(old, self, pos);
        }
        // `removeBlockEntity` 不看跳过副作用的标志：没掉出来的内容跟着没了，`setRemoved` 一定会走。
        // `removeBlockEntity` ignores the skip-side-effects flag: contents that did not drop are
        // gone with it, and `setRemoved` always runs.
        if block_changed && old.has_block_entity() && !block_entity::keeps_block_entity(state, old)
        {
            if block_entity::holds_contents(old) {
                self.level.clear_container(pos);
            }
            block_entity::removed_side_effects(old, self, pos);
        }
        let is_rail = state.is_a(BlockAncestor::BaseRailBlock);
        if (block_changed || is_rail)
            && (flags & UPDATE_NEIGHBORS != 0 || moved_by_piston)
            && !(moved_by_piston && skips_removal_updates_when_moved(old))
        {
            old.affect_neighbors_after_removal(self, pos);
        }
        // 上面的连锁可能已经把这一格换成了别的方块。
        if !self.block_state(pos).is_same_block(state) {
            return None;
        }
        if flags & UPDATE_SKIP_ON_PLACE == 0 {
            state.on_place(self, pos, old);
        }
        Some(old)
    }

    /// `BlockEntity.preRemoveSideEffects`。实体在回调期间不在表里。要读它的比较器检查先排着，
    /// 放回去之后、调用方 `remove` 之前跑完。
    ///
    /// The entity is out of the map for the callback. Comparator checks that need it stay queued
    /// and run after it is put back, before the caller's `remove`.
    fn pre_remove_block_entity(&mut self, pos: BlockPos, state: BlockState) {
        self.note_access(pos, true);
        let Some((id, mut entity)) = self.level.take_block_entity_at(pos) else {
            return;
        };
        self.begin_held_reads();
        entity.pre_remove_side_effects(self, pos, state);
        self.level.put_block_entity(pos, id, entity);
        self.end_held_reads();
    }

    /// `removeBlock(pos, false)`：换成这一格的流体，没有流体时是空气。
    pub fn remove_block(&mut self, pos: BlockPos) -> bool {
        let fluid = self.fluid_state(pos);
        self.set_block(pos, fluid.legacy_block(), UPDATE_ALL)
    }

    /// `Level.destroyBlock(pos, dropResources, null, updateLimit)`。
    ///
    /// 官方顺序是取状态、破碎粒子、`dropResources` 为真的 `Block.dropResources`
    /// （先 `getDrops` 再一组一组 `popResource`，最后 `spawnAfterBreak`），
    /// 然后才换成这一格的流体方块。掉落必须排在改方块之前，否则邻居更新
    /// 和后续计划刻拿到的随机数会和官方错开。方块 oracle 把这些表换成空表。
    ///
    /// `Level.destroyBlock(pos, dropResources, null, updateLimit)`: state, break
    /// particles, then `Block.dropResources` when requested (getDrops, popResource
    /// for each stack, spawnAfterBreak), and only then the fluid's legacy block.
    /// Drops precede the block write so neighbour updates consume the same random draws.
    /// The block oracle empties those loot tables.
    pub fn destroy_block(&mut self, pos: BlockPos, drop: bool, limit: u32) -> bool {
        self.destroy_block_by(pos, drop, limit, None)
    }

    /// `Level.destroyBlock(pos, dropResources, breaker, updateLimit)`：同
    /// [`Self::destroy_block`]，`BLOCK_DESTROY` 的源实体是 `breaker`，掉落的战利品上下文
    /// 也带着它（`THIS_ENTITY`，雪和紫颂花的表要它在场才掉东西）。
    ///
    /// `Level.destroyBlock(pos, dropResources, breaker, updateLimit)`: as
    /// [`Self::destroy_block`], with `breaker` as the `BLOCK_DESTROY` source entity and as
    /// `THIS_ENTITY` in the drops' loot context (the snow and chorus flower tables drop only
    /// when it is present).
    pub fn destroy_block_by(
        &mut self,
        pos: BlockPos,
        drop: bool,
        limit: u32,
        breaker: Option<&crate::entity::Entity>,
    ) -> bool {
        let state = self.block_state(pos);
        if state.is_air() {
            return false;
        }
        state.spawn_destroy_particles(self, pos);
        if drop {
            self.drop_resources_from(
                state,
                pos,
                breaker.map(|entity| (entity.id, entity.kind.entity_type())),
            );
        }
        let fluid = self.fluid_state(pos);
        let removed = self.set_block_limited(pos, fluid.legacy_block(), UPDATE_ALL, limit);
        if removed {
            // `Level.destroyBlock` 只在真的换掉这一格时发 BLOCK_DESTROY。
            self.game_event_at_block(
                crate::game_event::GameEvent::BlockDestroy,
                pos,
                breaker.map(|entity| entity.id),
                Some(state),
            );
        }
        removed
    }

    /// `MovingPistonBlock.getDrops`：移动中的活塞按 `PistonMovingBlockEntity.getMovedState()`
    /// 算掉落；方块实体不在时返回 `None`（空掉落）。其他方块直接返回自身。
    ///
    /// `MovingPistonBlock.getDrops`: a moving piston drops using
    /// `PistonMovingBlockEntity.getMovedState()`, or nothing when its block entity is absent.
    /// Other blocks return themselves directly.
    #[inline]
    pub(crate) fn effective_drop_state(
        &self,
        state: BlockState,
        pos: BlockPos,
    ) -> Option<BlockState> {
        if !state.is(blocks::MOVING_PISTON) {
            return Some(state);
        }
        self.block_entity::<crate::behaviour::machines::PistonMoving>(pos)
            .map(crate::behaviour::machines::PistonMoving::moved_state)
    }

    /// `Block.dropResources(state, level, pos, blockEntity)`：`getDrops` 的每一组走一次
    /// `popResource`，然后 `spawnAfterBreak`。调用时这一格还是原来的方块，方块实体也还在，
    /// 战利品表读得到它（潜影盒的内容）。工具是空手，所以精准采集不会挡住虫蚀方块刷蠹虫。
    ///
    /// 官方除了 `Level.destroyBlock` 还有几处直接调它再自己换方块：活塞弹掉方块、水冲掉方块、
    /// 中继器 / 铁轨 / 红石线失去支撑、树叶腐烂、雪融化、海绵吸掉海带、吃带蜡烛的蛋糕。
    ///
    /// `Block.dropResources(state, level, pos, blockEntity)`: each `getDrops` stack goes through
    /// `popResource`, then `spawnAfterBreak`. The block and its block entity are still in place,
    /// so the loot table can read them. The tool is an empty hand.
    ///
    /// Besides `Level.destroyBlock`, vanilla calls this directly before replacing the block
    /// itself: a piston popping a block, water washing one away, a diode / rail / redstone wire
    /// losing its support, decaying leaves, melting snow, a sponge absorbing kelp and eating a
    /// candle cake.
    pub fn drop_resources(&mut self, state: BlockState, pos: BlockPos) {
        self.drop_resources_by(state, pos, None);
    }

    /// `Block.dropResources(state, level, pos, blockEntity, entity, tool)` 带实体的那个重载：
    /// 同 [`Self::drop_resources`]，`breaker_type` 是 `THIS_ENTITY` 的实体类型。
    ///
    /// The `Block.dropResources(state, level, pos, blockEntity, entity, tool)` overload with
    /// an entity: as [`Self::drop_resources`], with `breaker_type` as the `THIS_ENTITY` type.
    pub fn drop_resources_by(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) {
        self.drop_resources_from(state, pos, breaker_type.map(|kind| (0, kind)));
    }

    /// [`Self::drop_resources_by`] 带上破坏者的编号：掉落物先交给世界方块事件
    /// （[`crate::block_hooks::BlockChange::Drop`]），有破坏者时原因是实体，否则是方块逻辑。
    /// 编号为零表示只知道类型。
    ///
    /// [`Self::drop_resources_by`] with the breaker's id: drops go to the world block event
    /// first, as an entity cause with a breaker and a block cause otherwise. Id zero means
    /// only the type is known.
    fn drop_resources_from(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker: Option<(crate::entity::EntityUid, i32)>,
    ) {
        if let Some(drop_state) = self.effective_drop_state(state, pos) {
            let mut stacks = self.block_loot_drops(drop_state, pos, breaker.map(|(_, kind)| kind));
            if self.watches(crate::block_hooks::DROP) {
                let entity = breaker.map(|(uid, _)| uid).filter(|&uid| uid != 0);
                let cause = if breaker.is_some() {
                    crate::block_hooks::DropCause::Entity
                } else {
                    crate::block_hooks::DropCause::Block
                };
                self.adjust_drops(None, entity, pos, state, cause, &mut stacks);
            }
            for stack in stacks {
                self.pop_resource(pos, stack);
            }
        }
        self.spawn_after_break(
            state,
            pos,
            &mc_bamboo_protocol::item::ItemStack::empty(),
            true,
        );
    }

    /// `Block.updateOrDestroy`。
    pub fn update_or_destroy(
        &mut self,
        old: BlockState,
        new: BlockState,
        pos: BlockPos,
        flags: u32,
        limit: u32,
    ) {
        if new == old {
            return;
        }
        if new.is_air() {
            // 官方 `updateOrDestroy` 的 `flags & 32` 会关掉掉落。
            // Official `updateOrDestroy` disables drops when `flags & 32` is set.
            self.causing(crate::block_hooks::Cause::Drop, |world| {
                world.destroy_block(pos, flags & UPDATE_SUPPRESS_DROPS == 0, limit)
            });
        } else {
            self.set_block_limited(pos, new, flags & !UPDATE_SUPPRESS_DROPS, limit);
        }
    }

    /// 按完工表处理一格。流体可能改写世界，第二步仍分派给先前读出的方块状态。
    /// Process one generation mark, dispatching both ticks on the original state.
    pub fn post_process_generation_at(&mut self, pos: BlockPos) {
        let state = self.block_state(pos);
        let fluid = state.fluid();
        if !fluid.is_empty() {
            crate::fluid::tick(self, pos, fluid.fluid());
        }
        if state.is_a(BlockAncestor::LiquidBlock) {
            state.tick(self, pos);
        } else {
            let updated = self.update_from_neighbour_shapes(state, pos);
            if updated != state {
                self.set_block(pos, updated, UPDATE_NONE | UPDATE_KNOWN_SHAPE);
            }
        }
    }

    /// `Block.updateFromNeighbourShapes`：按六个邻居重新算一遍状态，不写入世界。
    pub fn update_from_neighbour_shapes(&mut self, state: BlockState, pos: BlockPos) -> BlockState {
        let mut updated = state;
        for direction in UPDATE_SHAPE_ORDER {
            let neighbor_pos = pos.relative(direction);
            let neighbor = self.block_state(neighbor_pos);
            updated = updated.update_shape(self, pos, direction, neighbor_pos, neighbor);
        }
        updated
    }

    /// `BlockState.updateNeighbourShapes`：通知六个邻居这一格变了。
    pub fn update_neighbour_shapes(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        flags: u32,
        limit: u32,
    ) {
        for direction in UPDATE_SHAPE_ORDER {
            self.neighbor_shape_changed(
                direction.opposite(),
                pos.relative(direction),
                pos,
                state,
                flags,
                limit,
            );
        }
    }

    /// `neighborShapeChanged`：`pos` 这一格朝 `direction` 的邻居变成了 `neighbor_state`。
    pub fn neighbor_shape_changed(
        &mut self,
        direction: Direction,
        pos: BlockPos,
        neighbor_pos: BlockPos,
        neighbor_state: BlockState,
        flags: u32,
        limit: u32,
    ) {
        self.add_and_run(
            pos,
            NeighborUpdate::Shape {
                direction,
                neighbor_state,
                pos,
                neighbor_pos,
                flags,
                limit,
            },
        );
    }

    /// `updateNeighborsAt(pos, block)`。
    pub fn update_neighbors_at(&mut self, pos: BlockPos, block: &'static Block) {
        self.push_multi_update(pos, block, None);
    }

    /// `updateNeighborsAtExceptFromFacing`。
    pub fn update_neighbors_at_except_from_facing(
        &mut self,
        pos: BlockPos,
        block: &'static Block,
        skip: Direction,
    ) {
        self.push_multi_update(pos, block, Some(skip));
    }

    fn push_multi_update(
        &mut self,
        source_pos: BlockPos,
        source_block: &'static Block,
        skip: Option<Direction>,
    ) {
        self.add_and_run(
            source_pos,
            NeighborUpdate::Multi {
                source_pos,
                source_block,
                skip,
                next: skip_direction(0, skip),
            },
        );
    }

    /// `neighborChanged(pos, block, orientation)`：执行时才读 `pos` 的状态。
    pub fn neighbor_changed(&mut self, pos: BlockPos, block: &'static Block) {
        self.add_and_run(pos, NeighborUpdate::Simple { pos, block });
    }

    /// `neighborChanged(state, pos, block, orientation, movedByPiston)`。
    pub fn neighbor_changed_with_state(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        block: &'static Block,
    ) {
        self.add_and_run(pos, NeighborUpdate::Full { state, pos, block });
    }

    /// `updateNeighbourForOutputSignal`：告诉旁边和隔一格的比较器这里的信号变了。
    ///
    /// 这一格的实体正被拿着时先排进队列。放回去再跑，比较器读到的是放回去之后的那一份。
    ///
    /// While this cell's entity is out of the map the call is queued. It runs after the put, so
    /// the comparator reads that put-back value.
    pub fn update_neighbour_for_output_signal(&mut self, pos: BlockPos, block: &'static Block) {
        self.note_access(pos, true);
        if self.block_entity_is_taken(pos) {
            self.defer_block_entity_read(DeferredRead::OutputSignal { pos, block });
            return;
        }
        // 比较器读容器内容时官方先 `unpackLootTable(null)`，见容器的 `getItem` / `isEmpty`。
        // 通知会触发那次读，解包要排在前面；旁边没有比较器时没有人读，表留着。
        // A comparator reads `getItem` / `isEmpty`, which unpacks the loot table first. The
        // notification triggers that read, so unpack before it. Without a comparator nobody
        // reads and the table stays.
        for direction in Direction::HORIZONTAL {
            let relative = pos.relative(direction);
            let state = self.block_state(relative);
            if state.is(blocks::COMPARATOR) {
                self.level.unpack_loot_table(pos);
                self.neighbor_changed_with_state(state, relative, block);
            } else if state.is_redstone_conductor() {
                let beyond = relative.relative(direction);
                let state = self.block_state(beyond);
                if state.is(blocks::COMPARATOR) {
                    self.level.unpack_loot_table(pos);
                    self.neighbor_changed_with_state(state, beyond, block);
                }
            }
        }
    }

    /// `CollectingNeighborUpdater.addAndRun`。
    fn add_and_run(&mut self, pos: BlockPos, update: NeighborUpdate) {
        let running_already = self.updates.count > 0;
        if !running_already {
            self.wire_memo.forget();
            self.updates.limit = self.level.max_chained_neighbor_updates();
        }
        // 官方 `maxChainedNeighborUpdates >= 0 && count >= maxChainedNeighborUpdates`。
        // Vanilla `maxChainedNeighborUpdates >= 0 && count >= maxChainedNeighborUpdates`.
        let limit = u32::try_from(self.updates.limit).ok();
        let too_many = limit.is_some_and(|limit| self.updates.count >= limit);
        self.updates.count = self.updates.count.saturating_add(1);
        if !too_many {
            if running_already {
                self.updates.added_this_layer.push(update);
            } else {
                self.updates.stack.push(update);
            }
        } else if limit == Some(self.updates.count - 1) {
            error!(
                "Too many chained neighbor updates. Skipping the rest. First skipped position: {} {} {}",
                pos.x, pos.y, pos.z
            );
        }
        if !running_already {
            self.run_updates();
        }
    }

    /// `CollectingNeighborUpdater.runUpdates`。
    fn run_updates(&mut self) {
        while !self.updates.stack.is_empty() || !self.updates.added_this_layer.is_empty() {
            let NeighborQueue {
                stack,
                added_this_layer,
                ..
            } = &mut self.updates;
            stack.extend(added_this_layer.drain(..).rev());
            if self.debug_neighbors
                && let Some(top) = stack.last()
                && let Some(debug) = self
                    .level
                    .game_event_listeners_mut()
                    .and_then(|table| table.debug.as_mut())
            {
                use crate::game_event::registry::DebugEvent::Neighbor;
                // 每次回到栈顶都报告整个多邻居更新，包括已走过的方向。
                // Report all directions on every return to the top of the stack.
                match *top {
                    NeighborUpdate::Shape { pos, .. }
                    | NeighborUpdate::Simple { pos, .. }
                    | NeighborUpdate::Full { pos, .. } => debug.pending.push(Neighbor(pos)),
                    NeighborUpdate::Multi {
                        source_pos, skip, ..
                    } => {
                        for dir in NEIGHBOR_UPDATE_ORDER {
                            if Some(dir) != skip {
                                debug.pending.push(Neighbor(source_pos.relative(dir)));
                            }
                        }
                    }
                }
            }
            self.run_top_update();
        }
        // 两张表这时都是空的，只清计数；容量留给这个 `World` 里的下一批更新。
        // Both lists are empty here; reset the count and keep their capacity.
        self.updates.count = 0;
    }

    /// 执行栈顶的更新，直到它做完，或者它引起了新的更新。
    fn run_top_update(&mut self) {
        while self.updates.added_this_layer.is_empty() {
            let top = self
                .updates
                .stack
                .last_mut()
                .expect("外层循环保证了栈不为空");
            let (step, more) = top.advance();
            self.run_step(step);
            if !more {
                self.updates.stack.pop();
                break;
            }
        }
    }

    fn run_step(&mut self, step: UpdateStep) {
        match step {
            UpdateStep::Shape {
                direction,
                neighbor_state,
                pos,
                neighbor_pos,
                flags,
                limit,
            } => self.execute_shape_update(
                direction,
                pos,
                neighbor_pos,
                neighbor_state,
                flags,
                limit,
            ),
            UpdateStep::Neighbor { state, pos, block } => {
                let state = state.unwrap_or_else(|| self.block_state(pos));
                state.neighbor_changed(self, pos, block);
            }
        }
    }

    /// `NeighborUpdater.executeShapeUpdate`。
    fn execute_shape_update(
        &mut self,
        direction: Direction,
        pos: BlockPos,
        neighbor_pos: BlockPos,
        neighbor_state: BlockState,
        flags: u32,
        limit: u32,
    ) {
        let current = self.block_state(pos);
        if flags & UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE != 0 && current.is(blocks::REDSTONE_WIRE) {
            return;
        }
        let updated = current.update_shape(self, pos, direction, neighbor_pos, neighbor_state);
        self.update_or_destroy(current, updated, pos, flags, limit);
    }

    /// 官方 `RandomizableContainer.unpackLootTable`：破坏容器前把表填进内容。
    ///
    /// Vanilla `RandomizableContainer.unpackLootTable`: fill the table before a
    /// container's contents are dropped.
    pub(crate) fn unpack_container_loot(&mut self, pos: BlockPos) {
        self.note_access(pos, true);
        self.level.unpack_loot_table(pos);
    }

    /// 官方 `ShulkerBoxBlock.playerWillDestroy` 的创造模式分支：生成带组件的内容。
    ///
    /// The creative branch of vanilla `ShulkerBoxBlock.playerWillDestroy`.
    pub(crate) fn creative_container_drop(
        &mut self,
        pos: BlockPos,
        item: i32,
    ) -> Option<mc_bamboo_protocol::item::ItemStack> {
        self.note_access(pos, true);
        self.level.creative_container_drop(pos, item)
    }

    /// `addFreshEntity`：放进世界，返回实体 ID。tick 的时候生成的实体下一 tick 才开始动。
    pub fn spawn_entity(&mut self, entity: Entity) -> i32 {
        self.spawn_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }

    /// 创建并登记带来源的实体。 / Create and admit an entity with its cause.
    pub fn spawn_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> i32 {
        let section = crate::game_event::dispatch::entity_listener_section(&entity);
        let uid = self.level.spawn_entity_with_reason(entity, reason);
        if let Some(at) = section
            && uid >= 0
            && let Some(table) = self.level.game_event_listeners_mut()
        {
            table.sync_entity(uid, at);
        }
        uid
    }

    /// 生成一支射出的箭：先分配 ID 和随机种子（官方构造函数里的 UUID 取数），
    /// 再按 `Projectile.shoot` 取散布。顺序和官方一致。
    ///
    /// Spawns one fired arrow: the id and random seed first (the UUID draw of the
    /// official constructor), then the spread of `Projectile.shoot`.
    pub fn spawn_arrow_shot(&mut self, shot: crate::entity::arrow::ArrowShot) -> i32 {
        let configured = Entity::configured_arrow(&shot, self.random());
        let mut entity = self.prepare_entity(configured);
        if entity.remaining_fire_ticks > 0
            && self.level.entity_hooks().rejects_combust(
                || Some(Subject::of(&entity, entity.kind.entity_type())),
                crate::entity::hooks::CombustCause::Enchantment,
                shot.owner,
                entity.remaining_fire_ticks,
            )
        {
            entity.remaining_fire_ticks = 0;
        }
        entity.shoot_arrow_with_movement(
            shot.direction,
            shot.power,
            shot.uncertainty,
            shot.source_movement,
        );
        self.add_prepared_entity(entity)
    }

    /// `Projectile.spawnProjectileFromRotation(ThrownTrident::new, ...)`：和箭一样
    /// 走 `prepare`（种子 / UUID），再按视角射出。
    ///
    /// `Projectile.spawnProjectileFromRotation(ThrownTrident::new, ...)`: like an
    /// arrow it goes through `prepare` (seed / UUID), then shoots by rotation.
    pub fn spawn_trident_shot(&mut self, shot: crate::entity::arrow::TridentShot) -> i32 {
        let configured = Entity::configured_trident(&shot, self.random());
        let mut entity = self.prepare_entity(configured);
        entity.shoot_arrow_with_movement(
            shot.direction,
            shot.power,
            shot.uncertainty,
            shot.source_movement,
        );
        self.add_prepared_entity(entity)
    }

    /// 构造一个实体但先不放进世界，见 [`crate::EntityStore::prepare`]。
    pub fn prepare_entity(&mut self, entity: Entity) -> Entity {
        self.level.prepare_entity(entity)
    }

    /// 入表前恢复仇恨目标。本岛优先，再按维度登记解析远端活物。
    /// Resolve anger before admission, checking local views before remote living identities.
    pub fn restore_loaded_anger(&self, entity: &mut Entity) {
        if !entity
            .kind
            .mob()
            .is_some_and(|mob| mob.anger_read.is_some())
        {
            return;
        }
        entity.with_mob(|me, mob| {
            let found = mob.angry_at_to_resolve().and_then(|uuid| {
                self.player_views()
                    .into_iter()
                    .find(|player| player.uuid == Some(uuid))
                    .map(crate::entity::mob::neutral::LoadedTarget::player)
                    .or_else(|| self.level.loaded_anger_target(&uuid))
                    .or_else(|| self.level.entities_table().spawn_anger_target(&uuid))
            });
            mob.prepare_loaded_anger(self.game_time(), self.difficulty_id(), found);
            crate::entity::mob::neutral::finish_read(me, mob);
        });
    }

    /// 放进一个 [`Self::prepare_entity`] 过的实体。
    /// 按已知的来源加入；未安装监听时保留 Level 自身的写入路径。 / Admit with an explicit origin.
    pub fn add_prepared_entity_with_reason(
        &mut self,
        entity: Entity,
        reason: crate::entity::hooks::SpawnReason,
    ) -> i32 {
        let section = crate::game_event::dispatch::entity_listener_section(&entity);
        let uid = self.level.add_prepared_entity_with_reason(entity, reason);
        if uid < 0 {
            self.cancel_jockeys();
            return uid;
        }
        if let Some(at) = section
            && self.level.entities_table().spawn_was_accepted(uid)
            && let Some(table) = self.level.game_event_listeners_mut()
        {
            table.sync_entity(uid, at);
        }
        uid
    }

    /// 加入准备好的实体。 / Admit a prepared entity.
    pub fn add_prepared_entity(&mut self, entity: Entity) -> i32 {
        self.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    }

    /// 世界里有没有这个 UUID 的生物。
    pub fn has_mob_uuid(&self, uuid: &[u8; 16]) -> bool {
        self.level.has_mob_uuid(uuid)
    }

    // 试炼刷怪笼的副作用，转发给 [`Level`] 的钩子；游戏层覆盖成真实现。

    /// 见 [`Level::trial_spawner_players`]。
    pub fn trial_spawner_players(
        &self,
        pos: BlockPos,
        range: f64,
    ) -> Vec<crate::level::TrialSpawnerPlayer> {
        let mut players = self.level.trial_spawner_players(pos, range);
        // 游戏层在这批方块实体跑完后才落地效果。后一个笼子要看到前一个笼子已转换的试炼之兆。
        // Effects are applied after this batch. A later spawner must see an earlier conversion.
        for player in &mut players {
            if player.bad_omen_amplifier.is_some()
                && self.effects.iter().rev().any(|effect| {
                    matches!(effect, Effect::TrialSpawnerTransformBadOmen { player: uuid, .. } if *uuid == player.uuid)
                })
            {
                player.bad_omen_amplifier = None;
                player.trial_omen = true;
            }
        }
        players
    }

    /// `SpawnData.entityToSpawn` 一步到位的路径（试炼刷怪笼用）：按 `entity_tag`
    /// 构造实体、`snapTo(position, yaw, pitch)`，再走 [`Self::commit_spawn_data_entity`]
    /// 提交，返回 UUID。
    ///
    /// The one-shot `SpawnData.entityToSpawn` path (used by the trial spawner):
    /// build the entity from `entity_tag`, `snapTo`, then commit via
    /// [`Self::commit_spawn_data_entity`] and return its UUID.
    ///
    /// `spawner` 是刷出它的试炼刷怪笼格，世界方块事件（Paper 的
    /// `TrialSpawnerSpawnEvent`）拒绝时不刷、返回 `None`。
    ///
    /// `spawner` is the trial spawner's cell; a vetoed world block event (Paper's
    /// `TrialSpawnerSpawnEvent`) spawns nothing and returns `None`.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_from_spawn_data(
        &mut self,
        entity_tag: &Tag,
        position: Vec3,
        yaw: f32,
        pitch: f32,
        reason: crate::entity::mob::spawn::SpawnReason,
        equipment: Option<&Tag>,
        spawner: BlockPos,
    ) -> Option<[u8; 16]> {
        use crate::entity::mob::{MobType, nbt::load_into, spawn::snap_to};
        let id = crate::archive::tag::field(entity_tag, "id").and_then(|value| match value {
            Tag::String(text) if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })?;
        let Some(kind) = MobType::by_name(id) else {
            let mut entity =
                crate::archive::entity::prepare_nonmob(self, entity_tag, position).ok()??;
            snap_to(&mut entity, position, yaw, pitch);
            if self.vetoes_spawner_spawn(spawner, &entity, true) {
                return None;
            }
            let uuid = entity.uuid;
            let uid =
                crate::entity::mob::spawn::add_spawner_entity(self, entity, entity_tag, reason);
            return (uid >= 0).then_some(uuid);
        };
        let mut entity = self.prepare_entity(Entity::by_mob_type(kind, Vec3::default()));
        if load_into(&mut entity, entity_tag).is_err() {
            return None;
        }
        snap_to(&mut entity, position, yaw, pitch);
        if self.vetoes_spawner_spawn(spawner, &entity, true) {
            return None;
        }
        let (uuid, uid) =
            self.commit_spawn_data_entity(entity, kind, entity_tag, reason, true, equipment);
        (uid >= 0).then_some(uuid)
    }

    /// `SpawnData.entityToSpawn` 的提交阶段：只有 `id` 时跑 `finalizeSpawn`、可选的
    /// 持久化标记和装备表、放进世界、收尾骑士。普通刷怪笼和试炼刷怪笼共用这一份，
    /// 让 `finalizeSpawn` / `add_prepared_entity` / `finish_jockeys` 只有一处实现；
    /// 两者构造实体和随机朝向的时机不同（各自照官方字节码），所以构造仍分开。
    /// 返回 `(UUID, 实体 ID)`。
    ///
    /// The commit stage of `SpawnData.entityToSpawn`: `finalizeSpawn` (id-only),
    /// optional persistence / equipment, add to world, finish jockeys. Shared by
    /// the vanilla and trial spawners so the finalize/add code exists once; the
    /// two build their entity and roll facing at different times (per their own
    /// vanilla bytecode), so construction stays separate. Returns `(UUID, id)`.
    pub(crate) fn commit_spawn_data_entity(
        &mut self,
        mut entity: Entity,
        kind: crate::entity::mob::MobType,
        entity_tag: &Tag,
        reason: crate::entity::mob::spawn::SpawnReason,
        persistent: bool,
        equipment: Option<&Tag>,
    ) -> ([u8; 16], crate::entity::EntityUid) {
        use crate::entity::mob::spawn;
        let mob = kind.is_mob_class();
        if mob
            && matches!(entity_tag, Tag::Compound(entries) if entries.len() == 1 && entries[0].0 == "id")
        {
            spawn::finalize_spawn(self, kind, &mut entity, reason);
        }
        if mob && persistent {
            entity.with_mob(|_, mob| mob.persistence_required = true);
        }
        if mob && let Some(equipment) = equipment {
            let dropped = self.level.equip_mob(&mut entity, equipment);
            // `equipItemIfPossible` 里被换掉的旧装备按掉落几率掉出来。
            for stack in dropped {
                self.drop_from_entity(&entity, entity.position, stack);
            }
        }
        let uuid = entity.uuid;
        let uid = spawn::add_spawner_entity(self, entity, entity_tag, reason);
        if uid >= 0 {
            self.finish_jockeys(uid);
        }
        (uuid, uid)
    }

    /// 见 [`Level::trial_spawner_eject_reward`]。
    ///
    /// 世界方块事件（Paper 的 `BlockDispenseLootEvent`）有人听时先只算物品，交给监听方改、
    /// 清空或拒绝，再由这里照官方的取数生成实体；拒绝或清空时返回假，和官方奖励为空一样。
    ///
    /// With a world block listener (Paper's `BlockDispenseLootEvent`) the items are resolved
    /// first and offered for editing, clearing or vetoing, then spawned here with vanilla's
    /// draws; a veto or empty list returns false, like vanilla's empty reward.
    pub fn trial_spawner_eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool {
        if !self.watches(crate::block_hooks::LOOT) {
            return self.level.trial_spawner_eject_reward(pos, loot_table);
        }
        let Some(mut items) = self.level.trial_spawner_reward_items(pos, loot_table) else {
            return false;
        };
        if items.is_empty() || self.vetoes_loot(None, pos, true, &mut items) || items.is_empty() {
            return false;
        }
        let position = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 1.2 - 0.125,
            f64::from(pos.z) + 0.5,
        );
        for stack in items {
            let velocity = crate::behaviour::trial_spawner::reward_velocity(self.random());
            let uid = self.spawn_entity(Entity::ground_item(position, stack));
            self.with_entity_mut(uid, &mut |entity| entity.delta = velocity);
        }
        true
    }

    /// 见 [`Level::trial_spawner_dispensing`]。
    pub fn trial_spawner_dispensing(
        &mut self,
        pos: BlockPos,
        loot_table: &str,
    ) -> Vec<(ItemStack, i32)> {
        self.level.trial_spawner_dispensing(pos, loot_table)
    }

    /// 见 [`Level::trial_spawner_discard_mobs`]。
    pub fn trial_spawner_discard_mobs(&mut self, mobs: &[[u8; 16]]) {
        self.level.trial_spawner_discard_mobs(mobs);
    }

    /// 见 [`Level::trial_spawner_mob_untracked`]。
    pub fn trial_spawner_mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool {
        self.level.trial_spawner_mob_untracked(uuid, pos)
    }

    /// 见 [`Level::trial_spawner_has_display_entity`]。
    pub fn trial_spawner_has_display_entity(&self) -> bool {
        self.level.trial_spawner_has_display_entity()
    }

    // 宝库的世界副作用，转发给 [`Level`] 的钩子；游戏层覆盖成真实现。

    /// 见 [`Level::vault_players`]。
    pub fn vault_players(&self, pos: BlockPos, range: f64) -> Vec<[u8; 16]> {
        self.level.vault_players(pos, range)
    }

    /// 见 [`Level::vault_resolve_reward`]。
    pub fn vault_resolve_reward(
        &mut self,
        pos: BlockPos,
        player: [u8; 16],
        key: &mc_bamboo_protocol::item::ItemStack,
        loot_table: &str,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.level
            .vault_resolve_reward(pos, player, key, loot_table)
    }

    /// 见 [`Level::vault_random_display_item`]。
    pub fn vault_random_display_item(
        &mut self,
        loot_table: &str,
        pos: BlockPos,
    ) -> mc_bamboo_protocol::item::ItemStack {
        self.level.vault_random_display_item(loot_table, pos)
    }

    /// 见 [`Level::vault_consume_key`]。
    pub fn vault_consume_key(&mut self, player: [u8; 16], count: i32) {
        self.level.vault_consume_key(player, count);
    }

    /// `level.getBiome(pos)` 的注册表 ID。
    pub fn biome_id(&self, pos: BlockPos) -> i32 {
        self.level.biome_id(pos)
    }

    /// `FallingBlockEntity.fall`：这一格只剩流体，方块本身变成实体从这一格的中心开始掉。
    ///
    /// 生成时 `WATERLOGGED` 要清掉，落地时再按那一格的水重新设。
    pub fn spawn_falling_block(&mut self, pos: BlockPos, state: BlockState) -> i32 {
        let falling = if state.has(WATERLOGGED) {
            state.with(WATERLOGGED, false)
        } else {
            state
        };
        let entity = Entity::falling_block(pos, falling);
        // 世界方块事件（Paper 在 `FallingBlockEntity.fall` 里问 `EntityChangeBlockEvent`）：
        // 有人听时先构造好实体（分到编号）再问，拒绝时方块不动、实体不进世界，返回 -1。
        //
        // With a listener the entity is constructed first (taking its id) and Paper's
        // `EntityChangeBlockEvent` asked; a veto leaves the block and returns -1.
        if self.watches(crate::block_hooks::ENTITY_CHANGE) {
            let entity = self.prepare_entity(entity);
            let fluid = state.fluid().legacy_block();
            if self.vetoes_entity_change(entity.id, pos, fluid) {
                return -1;
            }
            self.set_block_and_update(pos, fluid);
            return self.add_prepared_entity(entity);
        }
        self.set_block_and_update(pos, state.fluid().legacy_block());
        self.spawn_entity(entity)
    }

    /// `TntBlock.prime`：在这一格生成一个默认引信的 TNT。方块本身的移除由调用方负责。
    /// `owner` 是点燃它的活体（打火石点着的玩家），红石 / 发射器 / 火焰传 `None`。
    ///
    /// 朝向取自 `level.getRandom()`，和方块逻辑共用同一个随机源。
    ///
    /// `TntBlock.prime`: spawns a primed TNT with the default fuse. The caller removes the block.
    /// `owner` is the living entity that lit it (a player with flint and steel);
    /// redstone, dispensers and fire pass `None`.
    /// The yaw comes from `level.getRandom()`, the same source block logic uses.
    pub fn spawn_tnt(&mut self, pos: BlockPos, owner: Option<EntityUid>) -> i32 {
        self.spawn_tnt_with_event(pos, owner, crate::game_event::GameEvent::PrimeFuse)
    }

    /// `DispenseItemBehavior` 的 TNT 发射分支：与 [`Self::spawn_tnt`] 相同，但发
    /// `GameEvent.ENTITY_PLACE`（无源）而非 `PRIME_FUSE`。
    ///
    /// Dispenser TNT branch: same as [`Self::spawn_tnt`], but emits sourceless
    /// `GameEvent.ENTITY_PLACE` instead of `PRIME_FUSE`.
    pub(crate) fn spawn_dispensed_tnt(&mut self, pos: BlockPos) -> i32 {
        self.spawn_tnt_with_event(pos, None, crate::game_event::GameEvent::EntityPlace)
    }

    fn spawn_tnt_with_event(
        &mut self,
        pos: BlockPos,
        owner: Option<EntityUid>,
        event: crate::game_event::GameEvent,
    ) -> i32 {
        // `TntBlock.prime` 在规则为假时直接返回，不取朝向的随机数。
        //
        // `TntBlock.prime` returns before drawing the yaw when the rule is false.
        if !self.block_game_rules().tnt_explodes {
            return -1;
        }
        let position = block_center_bottom(pos);
        let angle = self.random().next_double();
        let mut entity = Entity::primed_tnt(position, angle);
        if let Some(owner) = owner {
            let uuid = if owner < crate::entity::FIRST_ENTITY_ID {
                self.level.player_view(owner).and_then(|player| player.uuid)
            } else {
                self.level.entity_public(owner).map(|entity| entity.uuid)
            };
            entity.set_tnt_owner(owner, uuid);
        }
        let id = self.spawn_entity(entity);
        // `TntBlock.prime` 在 `addFreshEntity` 之后，于实体脚底播放。被爆炸点燃的短引信不走这里。
        // `TntBlock.prime` plays this at the entity's feet after `addFreshEntity`.
        // Short-fuse TNT lit by an explosion does not.
        self.play_sound(
            position,
            sounds::sound_event("minecraft:entity.tnt.primed"),
            sounds::BLOCKS,
            1.0,
            1.0,
            false,
        );
        self.game_event_at_block(event, pos, owner, None);
        id
    }

    /// `TntBlock.wasExploded`：连锁点燃的短引信 TNT 以 `explosion.getIndirectSourceEntity()`
    /// 为点燃者。这里只接玩家：生物来源（苦力怕、凋灵、火球的主人）照旧不记。
    ///
    /// `TntBlock.wasExploded`: a chained short-fuse TNT takes
    /// `explosion.getIndirectSourceEntity()` as its igniter. Only players are passed here;
    /// mob sources (creepers, withers, fireball owners) stay unrecorded as before.
    pub(crate) fn spawn_short_fuse_tnt_with_owner(
        &mut self,
        pos: BlockPos,
        owner: Option<(crate::entity::EntityUid, Option<[u8; 16]>)>,
    ) -> i32 {
        // `TntBlock.wasExploded` 先看 `TNT_EXPLODES`，关着时不取短引信的随机数。
        //
        // `TntBlock.wasExploded` checks `TNT_EXPLODES` first and draws no short-fuse random when it is off.
        if !self.block_game_rules().tnt_explodes {
            return -1;
        }
        let angle = self.random().next_double();
        let mut entity = Entity::primed_tnt(block_center_bottom(pos), angle);
        let fuse = short_fuse(PrimedTnt::DEFAULT_FUSE, self.random());
        entity.set_fuse(fuse);
        if let Some((owner_uid, owner_uuid)) = owner
            && let crate::entity::EntityKind::Tnt(data) = &mut entity.kind
        {
            data.owner = Some(owner_uid);
            data.owner_uuid = owner_uuid;
        }
        self.spawn_entity(entity)
    }

    /// 玩家造成的伤害来源补上这名玩家的 UUID、抢夺等级和建造权限；别的来源原样返回。
    ///
    /// Fills a player-caused damage source with the player's UUID, looting level and
    /// build permission; other sources come back unchanged.
    pub(crate) fn resolve_player_attacker(
        &self,
        source: crate::entity::mob::DamageSource,
        victim: Option<&crate::enchantment::attack::Struck>,
    ) -> crate::entity::mob::DamageSource {
        if source.attacker_is_player
            && let Some(uid) = source.attacker
            && let Some(player) = self.level.player_mob_attack(uid, &source, victim)
        {
            return source.with_player_mob_attack(player);
        }
        source
    }

    /// 官方 `DamageSource.getWeaponItem`：直接实体拿着的或射出它的物品。
    /// Official `DamageSource.getWeaponItem`: what the direct entity holds or was fired from.
    pub(crate) fn attacking_item(
        &self,
        source: &crate::entity::mob::DamageSource,
    ) -> Option<mc_bamboo_protocol::item::ItemStack> {
        let uid = source.direct?;
        crate::entity::hooks::lent_weapon(uid).or_else(|| {
            if uid < crate::entity::FIRST_ENTITY_ID {
                return self.level.player_weapon(uid);
            }
            let table = self.level.entities_table();
            crate::entity::row_weapon(table.row_at(table.row_of(uid)?)?)
        })
    }

    /// `hurtServer`：从外面打一个生物（玩家攻击、命令、对拍）。不是生物或者找不到时返回假。
    ///
    /// `hurtServer` from outside (player attacks, commands, oracles). False when the id is
    /// not a mob or is missing.
    pub fn hurt_mob(
        &mut self,
        id: i32,
        source: crate::entity::mob::DamageSource,
        amount: f32,
    ) -> bool {
        self.hurt_mob_with_actor(id, source, amount, None)
    }

    // 近战落地期间攻击者还没放回实体表，临时借用它的视线，不扩大每个伤害源。
    // During melee commit the attacker is out of the store. Borrow its aim for this call only.
    pub(crate) fn hurt_mob_with_actor(
        &mut self,
        id: i32,
        source: crate::entity::mob::DamageSource,
        amount: f32,
        actor: Option<(&Entity, &crate::entity::mob::Mob)>,
    ) -> bool {
        if self.level.entity_hooks().mask & crate::entity::hooks::DAMAGE_EVENTS != 0 {
            return self
                .level
                .entity_hooks()
                .clone()
                .scope(|| self.hurt_mob_inner(id, source, amount, actor));
        }
        self.hurt_mob_inner(id, source, amount, actor)
    }

    fn hurt_mob_inner(
        &mut self,
        id: i32,
        mut source: crate::entity::mob::DamageSource,
        amount: f32,
        actor: Option<(&Entity, &crate::entity::mob::Mob)>,
    ) -> bool {
        let Some(mut entity) = self.level.take_entity(id) else {
            return self.hurt_dragon_part(id, source, amount);
        };
        use crate::entity::hooks;
        if hooks::active(hooks::HURT)
            && !matches!(
                entity.kind,
                crate::entity::EntityKind::Mob(_)
                    | crate::entity::EntityKind::Item(_)
                    | crate::entity::EntityKind::ExperienceOrb(_)
            )
            && hooks::detached_attack(
                hooks::Subject::of(&entity, entity.kind.entity_type()),
                hooks::EntityEvent::Hurt(&source, amount),
                &|| self.attacking_item(&source),
            )
        {
            self.level.put_entity(entity);
            return false;
        }
        // 末影水晶不是生物：`EndCrystal.hurtServer` 不看伤害多少，挨打就炸（见 `end_crystal`）。
        // An end crystal is no mob: `EndCrystal.hurtServer` ignores the amount.
        if matches!(entity.kind, crate::entity::EntityKind::EndCrystal(_)) {
            self.level.put_entity(entity);
            return crate::entity::end_crystal::hurt(self, id, &source);
        }
        if matches!(entity.kind, crate::entity::EntityKind::ShulkerBullet(_)) {
            self.level.put_entity(entity);
            return crate::entity::shulker_bullet::hurt(self, id);
        }
        source = self.resolve_player_attacker(
            source,
            Some(&crate::enchantment::attack::Struck::at(
                entity.kind.entity_type(),
                entity.position,
            )),
        );
        if matches!(entity.kind, crate::entity::EntityKind::Item(_)) {
            self.level.put_entity(entity);
            let griefing_blocked = !self.block_game_rules().mob_griefing
                && source
                    .attacker
                    .is_some_and(|uid| crate::entity::explosion::is_mob(self, uid, None));
            return crate::entity::item::hurt_and_push(
                self,
                id,
                Some(amount),
                source,
                griefing_blocked,
                None,
            );
        }
        if matches!(entity.kind, crate::entity::EntityKind::ExperienceOrb(_)) {
            let hurt = crate::entity::orb::hurt(
                &mut entity,
                amount,
                source.creative_player || source.kind.bypasses_invulnerability(),
                &source,
            );
            self.put_or_depart(entity);
            return hurt;
        }
        // `FallingBlockEntity.hurtServer`：`isInvulnerableToBase` 不成立就 `markHurt`，总是返回假。
        // 下落方块不防火、不在 `#fall_damage_immune` 里，只剩已移除和 `Invulnerable` 两条。
        // `FallingBlockEntity.hurtServer`: `markHurt` unless `isInvulnerableToBase`, always false.
        // A falling block is neither fire immune nor `#fall_damage_immune`, which leaves removal
        // and `Invulnerable`.
        if let crate::entity::EntityKind::FallingBlock(falling) = &entity.kind {
            if !entity.removed
                && (!falling.invulnerable
                    || source.kind.bypasses_invulnerability()
                    || source.creative_player)
            {
                entity.mark_hurt_sync();
            }
            self.level.put_entity(entity);
            return false;
        }
        let hurt = {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(self, id);
            entity
                .with_mob(|me, mob| {
                    crate::entity::mob::living::hurt_server_with_actor(
                        me, mob, &mut ctx, source, amount, actor,
                    )
                })
                .unwrap_or(false)
        };
        self.put_or_depart(entity);
        hurt
    }

    /// `VehicleEntity.hurtServer`：爆炸、投射物伤害船、运输船、矿车或 TNT 矿车。
    ///
    /// 顺序照官方：`MinecartTNT.hurtServer` 先处理燃烧的箭（当场爆炸并 `discard`）；
    /// 已移除返回真、`isInvulnerableToBase` 返回假；翻转 `hurtDir`、`hurtTime = 10`、
    /// 累计 `amount * 10`、发 `ENTITY_DAMAGE`；`(!creative && damage > 40) ||
    /// shouldSourceDestroy` 时 `destroy`，否则创造模式 `discard`。
    /// `destroy` 对 TNT 矿车是点燃引信，其余载具是 `kill`：`remove` 里先倒出容器、解开拴绳，
    /// 再发 `ENTITY_DIE`、掉载具物品，容器载具最后再走一次 `chestVehicleDestroyed`。
    ///
    /// `VehicleEntity.hurtServer` for explosions and projectiles hitting boats or minecarts, in
    /// vanilla order: `MinecartTNT.hurtServer` explodes on a burning arrow first; removed returns
    /// true, `isInvulnerableToBase` false; then flip `hurtDir`, `hurtTime = 10`, add
    /// `amount * 10`, post `ENTITY_DAMAGE`, and `destroy` or (creative) `discard`.
    pub(crate) fn hurt_vehicle(
        &mut self,
        id: EntityUid,
        source: &crate::entity::mob::DamageSource,
        amount: f32,
        projectile: Option<VehicleHitProjectile>,
    ) -> bool {
        use crate::entity::{EntityKind, minecart::MinecartKind};

        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        if entity.removed {
            self.level.put_entity(entity);
            return true;
        }
        let hooks = self.level.entity_hooks();
        if hooks.mask & crate::entity::hooks::HURT != 0
            && hooks.notify_attack(
                crate::entity::hooks::Subject::of(&entity, entity.kind.entity_type()),
                crate::entity::hooks::EntityEvent::Hurt(source, amount),
                &|| self.attacking_item(source),
            )
        {
            self.level.put_entity(entity);
            return false;
        }
        let is_tnt = match &entity.kind {
            EntityKind::Boat(_) => false,
            EntityKind::Minecart(cart) => cart.kind() == MinecartKind::Tnt,
            _ => {
                self.level.put_entity(entity);
                return false;
            }
        };
        let pos = entity.position;
        let tnt_explodes = self.block_game_rules().tnt_explodes;
        // `MinecartTNT.hurtServer`：直接伤害者是燃烧的 `AbstractArrow` 时先
        // `explode(explosion(this, source.getEntity()), arrow.getDeltaMovement().lengthSqr())`，
        // 之后的 `super.hurtServer` 见到已移除直接返回真。
        // `MinecartTNT.hurtServer`: a burning `AbstractArrow` explodes the cart first; the
        // following `super.hurtServer` sees it removed and returns true.
        if is_tnt
            && let Some(VehicleHitProjectile {
                on_fire: true,
                arrow_speed_sqr: Some(speed_sqr),
            }) = projectile
            && let EntityKind::Minecart(cart) = &entity.kind
        {
            let radius = tnt_explodes.then(|| {
                (f64::from(cart.explosion_power)
                    + f64::from(cart.explosion_speed_factor)
                        * entity.random.next_double()
                        * 1.5
                        * speed_sqr.sqrt().min(5.0)) as f32
            });
            // 插件事件（Paper 的 `ExplosionPrimeEvent`）：拒绝时照 Paper 熄掉引信（-1），接着按
            // 普通伤害走 `super.hurtServer`。
            // The plugin event: refused, the fuse goes out (-1) as in Paper and the ordinary
            // `super.hurtServer` damage follows.
            let refused = radius.is_some_and(|radius| {
                self.watches(crate::block_hooks::EXPLOSION_PRIME)
                    && self.vetoes_explosion_prime(
                        &entity.clone().split().public,
                        pos,
                        radius,
                        false,
                    )
            });
            if refused {
                if let EntityKind::Minecart(cart) = &mut entity.kind {
                    cart.fuse = -1;
                }
            } else if let Some(radius) = radius {
                entity.discard();
                self.depart_taken_entity(&entity);
                // 爆炸引用移除前的来源状态；此时整行已离表，可直接消耗。
                // The blast sees the pre-removal source. Consume the departed row for that snapshot.
                let mut exploding = entity.split().public;
                exploding.removed = false;
                self.explode_minecart(pos, radius, Box::new(exploding), source.attacker);
                return true;
            } else if cart.fuse >= 0 {
                entity.discard();
                self.depart_taken_entity(&entity);
                return true;
            }
        }
        let hit = VehicleDamage::apply(&mut entity, source, amount, projectile, tnt_explodes);
        self.level.put_entity(entity);
        if let Some(hit) = hit {
            self.finish_vehicle_damage(id, pos, source, hit, None);
        }
        hit.is_some()
    }

    pub(crate) fn finish_vehicle_damage(
        &mut self,
        id: EntityUid,
        pos: Vec3,
        source: &crate::entity::mob::DamageSource,
        hit: VehicleDamage,
        mut ticking: Option<&mut Entity>,
    ) {
        use crate::entity::EntityKind;
        use crate::game_event::{GameEvent, dispatch::EventContext};
        let damage_ctx = match source.attacker {
            Some(attacker) => self.level.player_view(attacker).map_or(
                EventContext {
                    source_entity: Some(attacker),
                    ..Default::default()
                },
                |p| EventContext {
                    sneaking: p.sneaking,
                    spectator: p.spectator,
                    source_player: Some(attacker),
                    source_entity: Some(attacker),
                    ..Default::default()
                },
            ),
            None => EventContext::default(),
        };
        self.game_event(GameEvent::EntityDamage, pos, damage_ctx);
        if hit.primed {
            self.push_effect(Effect::EntityEvent {
                entity: id,
                event: 70,
            });
            if !hit.primed_quietly {
                self.play_sound(
                    pos,
                    mc_bamboo_data::sounds::sound_event("minecraft:entity.tnt.primed"),
                    mc_bamboo_data::sounds::BLOCKS,
                    1.0,
                    1.0,
                    false,
                );
            }
        }
        let Some(killed) = hit.removed else {
            return;
        };
        // `remove(KILLED / DISCARDED)`：容器载具先倒出内容（先解包战利品表），船再解开拴绳，
        // 然后 `setRemoved` 让乘客下车、离表。
        // `remove(KILLED / DISCARDED)`: container vehicles spill first (after unpacking the
        // loot table), boats then drop their leash, and `setRemoved` dismounts the
        // passengers and takes the vehicle out.
        // 销毁时才把正在 tick 的实体移回表中，供容器解包和下车读取。
        // Only destruction needs the ticking row in the table for loot and dismounts.
        if let Some(me) = ticking.as_deref_mut() {
            let placeholder = Entity::experience_orb(pos, 0);
            self.level.put_entity(std::mem::replace(me, placeholder));
        }
        let slots = if hit.container {
            self.drop_vehicle_contents(id, pos)
        } else {
            0
        };
        let mut leash = None;
        let watched = self.level.entity_hooks().mask & crate::entity::hooks::DROP_ITEM != 0;
        let mut drop_source = None;
        let mut drop_stack = None;
        let mut passengers = None;
        self.with_entity_mut(id, &mut |entity| {
            leash = entity
                .with_leashable(|me, data| crate::entity::mob::leash::begin_drop_leash(me, data))
                .flatten();
            drop_source = watched.then(|| crate::entity::hooks::drop_subject(entity));
            drop_stack = match &entity.kind {
                EntityKind::Boat(boat) => Some(boat.drop_stack()),
                EntityKind::Minecart(cart) => Some(cart.drop_stack()),
                _ => None,
            };
            passengers = entity_passengers(entity);
        });
        if let Some(drop) = leash {
            crate::entity::mob::leash::finish_drop_leash(self, drop);
        }
        if let Some(list) = passengers {
            self.eject_passenger_ids(&list, RideReason::VehicleRemoved);
            self.dismount_events(&list, pos, true);
        }
        if let Some(me) = ticking {
            if let Some(mut vehicle) = self.level.take_entity(id) {
                vehicle.discard();
                vehicle.passengers = Default::default();
                *me = vehicle;
            } else {
                me.discard();
            }
        } else {
            self.with_entity_mut(id, &mut |entity| entity.discard());
        }
        if !killed {
            return;
        }
        self.game_event(
            GameEvent::EntityDie,
            pos,
            EventContext {
                source_entity: Some(id),
                ..Default::default()
            },
        );
        if self.block_game_rules().entity_drops {
            if let Some(stack) = drop_stack {
                self.drop_from_snapshot(drop_source, pos, stack);
            }
            // `ContainerEntity.chestVehicleDestroyed`：再倒一次（已经空了，每格仍取三个数），
            // 直接伤害者是玩家时再 `PiglinAi.angerNearbyPiglins(level, player, true)`。
            // `ContainerEntity.chestVehicleDestroyed` spills again (all empty, three draws a
            // slot), then angers nearby piglins when the direct entity is a player.
            if hit.container {
                for _ in 0..slots {
                    self.drop_container_stack(pos.x, pos.y, pos.z, ItemStack::empty());
                }
                if let Some(player) = source
                    .direct
                    .filter(|&uid| self.level.player_view(uid).is_some())
                {
                    crate::entity::mob::piglin_ai::anger_nearby_piglins(self, player, true);
                }
            }
        }
    }

    /// 没有投射物的 `VehicleEntity.hurtServer`：玩家攻击、矛这类直接伤害走这里，和爆炸、投射物
    /// 共用 [`World::hurt_vehicle`]。返回 `hurtServer` 的结果。
    ///
    /// `VehicleEntity.hurtServer` without a projectile: player attacks and spears land here and
    /// share [`World::hurt_vehicle`] with explosions and projectiles.
    pub fn hurt_vehicle_directly(
        &mut self,
        id: EntityUid,
        source: &crate::entity::mob::DamageSource,
        amount: f32,
    ) -> bool {
        self.hurt_vehicle(id, source, amount, None)
    }

    /// `Containers.dropContents(level, entity, container)`：解包战利品表后，从第 0 格到最后
    /// 一格（空格也算）在载具坐标调 `dropItemStack`。返回格数。载具这时还得在表里。
    ///
    /// `Containers.dropContents(level, entity, container)`: unpack the loot table, then call
    /// `dropItemStack` at the vehicle's position for every slot, empty ones included. Returns
    /// the slot count. The vehicle must still be in the table.
    fn drop_vehicle_contents(&mut self, id: EntityUid, pos: Vec3) -> usize {
        use crate::entity::EntityKind;
        self.unpack_entity_container_loot_table(id);
        let mut stacks = Vec::new();
        self.with_entity_mut(id, &mut |entity| {
            let items = match &mut entity.kind {
                EntityKind::Boat(boat) => boat.chest.as_mut().map(|chest| &mut chest.items),
                EntityKind::Minecart(cart) => Some(&mut cart.items),
                _ => None,
            };
            if let Some(items) = items {
                stacks = items.iter_mut().map(std::mem::take).collect();
            }
        });
        let slots = stacks.len();
        for stack in stacks {
            self.drop_container_stack(pos.x, pos.y, pos.z, stack);
        }
        slots
    }

    /// 让乘客执行自身的摔落规则，玩家效果由岛按命令顺序分发。
    /// Applies the passenger's fall rules, leaving player effects to the island in command order.
    pub fn cause_passenger_fall(
        &mut self,
        target: EntityUid,
        distance: f64,
        multiplier: f32,
        kind: crate::entity::mob::DamageKind,
    ) {
        if self.level.player_view(target).is_some() {
            self.push_effect(Effect::PassengerFall {
                target,
                distance,
                multiplier,
                kind,
            });
        } else {
            self.run_on_mob(target, |me, mob, ctx| {
                crate::entity::mob::motion::cause_fall_damage(
                    me, mob, ctx, distance, multiplier, kind,
                )
            });
        }
    }

    /// 对表里一头生物跑一段带实体上下文的逻辑（龙战回调这类从外面来的调用）：取出来、
    /// 用精确上下文跑、放回去。不是生物或者找不到时返回 `None`。
    ///
    /// Runs logic on one mob with a precise entity context, for outside calls
    /// such as the dragon fight's callbacks.
    pub fn run_on_mob<R>(
        &mut self,
        id: i32,
        f: impl FnOnce(
            &mut Entity,
            &mut crate::entity::mob::Mob,
            &mut dyn crate::entity::ctx::EntityCtx,
        ) -> R,
    ) -> Option<R> {
        self.run_on_entity(id, |entity, ctx| entity.with_mob(|me, mob| f(me, mob, ctx)))
            .flatten()
    }

    /// 暂取一行实体，在同一世界上应用带上下文的移动或命中。
    /// Borrows an entity and its world together for a movement or hit.
    pub fn run_on_entity<R>(
        &mut self,
        id: EntityUid,
        f: impl FnOnce(&mut Entity, &mut dyn crate::entity::ctx::EntityCtx) -> R,
    ) -> Option<R> {
        let mut entity = self.level.take_entity(id)?;
        let result = f(
            &mut entity,
            &mut crate::entity::ctx::PreciseCtx::new(self, id),
        );
        self.put_or_depart(entity);
        Some(result)
    }

    /// 这个编号是不是某条末影龙的分体（不在表里，往下找到的第一个实体是龙）。
    ///
    /// Whether the id is a dragon part.
    pub fn is_dragon_part(&self, id: i32) -> bool {
        use crate::entity::mob::ender_dragon;
        self.level.entity_public(id).is_none()
            && ender_dragon::part_owner(id, |owner| {
                self.level
                    .entity_public(owner)
                    .map(|public| public.is_ender_dragon())
            })
            .is_some()
    }

    /// `EnderDragonPart.hurtServer`：编号不在表里时看是不是某条龙的分体（龙连占 9 个号，
    /// 往下找到的第一个实体就是它的主人或者说明不是分体）。
    ///
    /// `EnderDragonPart.hurtServer`: an id missing from the table may be a
    /// dragon part; the first entity below it decides.
    fn hurt_dragon_part(
        &mut self,
        id: i32,
        mut source: crate::entity::mob::DamageSource,
        amount: f32,
    ) -> bool {
        use crate::entity::mob::ender_dragon;
        let Some((owner, part)) = ender_dragon::part_owner(id, |owner| {
            self.level
                .entity(owner)
                .map(|entity| ender_dragon::is_dragon(&entity))
        }) else {
            return false;
        };
        let Some(mut entity) = self.level.take_entity(owner) else {
            return false;
        };
        source = self.resolve_player_attacker(
            source,
            Some(&crate::enchantment::attack::Struck::at(
                entity.kind.entity_type(),
                entity.position,
            )),
        );
        if crate::entity::hooks::rejects_damage(&entity, &source, amount) {
            self.level.put_entity(entity);
            return false;
        }
        let hurt = {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(self, owner);
            entity
                .with_mob(|me, mob| {
                    ender_dragon::hurt_part(me, mob, &mut ctx, part, source, amount)
                })
                .unwrap_or(false)
        };
        self.put_or_depart(entity);
        hurt
    }

    /// `Player.interactOn` 里的 `Entity.interact`：对一头生物跑右键交互。
    /// 不是生物、找不到、或者已经没了时返回 `PASS`。
    ///
    /// The `Entity.interact` step of `Player.interactOn`. Returns `PASS` when
    /// there is no such living mob.
    pub fn interact_mob(
        &mut self,
        id: i32,
        request: &crate::entity::mob::interact::MobInteractRequest,
    ) -> crate::entity::mob::interact::MobInteraction {
        if self.level.entity_hooks().mask
            & (crate::entity::hooks::TAME
                | crate::entity::hooks::TARGET
                | crate::entity::hooks::POTION
                | crate::entity::hooks::DYE
                | crate::entity::hooks::LOVE)
            != 0
        {
            return self
                .level
                .entity_hooks()
                .clone()
                .scope(|| self.interact_mob_inner(id, request));
        }
        self.interact_mob_inner(id, request)
    }

    fn interact_mob_inner(
        &mut self,
        id: i32,
        request: &crate::entity::mob::interact::MobInteractRequest,
    ) -> crate::entity::mob::interact::MobInteraction {
        let Some(mut entity) = self.level.take_entity(id) else {
            return crate::entity::mob::interact::MobInteraction::pass();
        };
        let thundering = self.is_thundering();
        let now = self.game_time();
        // 玩家剪毛事件给的掉落，剪的时候用。 / The player shear event's drops, used by the cut.
        let mut player_drops: Option<Vec<ItemStack>> = None;
        let outcome = entity
            .with_leashable(|me, mob| {
                // 尸壳骆驼、僵尸马和鹦鹉螺类的 `interact` 先标持久，再交给父类。
                // Camel husks, zombie horses and nautiluses mark persistence before the parent interaction.
                if let Some(mob) = mob.mob_mut()
                    && matches!(
                        mob.mob_type,
                        crate::entity::mob::MobType::CamelHusk
                            | crate::entity::mob::MobType::ZombieHorse
                            | crate::entity::mob::MobType::Nautilus
                            | crate::entity::mob::MobType::ZombieNautilus
                    )
                {
                    mob.persistence_required = true;
                }
                // 命名牌和刷怪蛋先于拴绳处理。
                // Mob.checkAndHandleImportantInteractions runs before leash interactions.
                let naming = request.held.item == mc_bamboo_data::items::NAME_TAG;
                if (naming || crate::dispense::is_spawn_egg(request.held.item))
                    && let Some(mob) = mob.mob_mut()
                    && crate::entity::mob::living::is_alive(me, mob)
                    && let Some(outcome) = if naming {
                        use crate::block_hooks::{BlockChange, NAME};
                        crate::entity::mob::interact::name_tag(mob, request, |name| {
                            self.watches(NAME)
                                && self.vetoes(BlockChange::Name {
                                    player: request.player_uid,
                                    entity: me.id,
                                    at: me.position,
                                    name,
                                })
                        })
                    } else {
                        crate::entity::mob::spawn::spawn_from_egg(self, me, mob, request)
                    }
                {
                    self.game_event(
                        crate::game_event::GameEvent::EntityInteract,
                        me.position,
                        crate::game_event::dispatch::EventContext {
                            sneaking: request.sneaking,
                            spectator: request.spectator,
                            source_player: Some(request.player_uid),
                            source_entity: Some(request.player_uid),
                            ..Default::default()
                        },
                    );
                    return outcome;
                }
                if let Some(outcome) =
                    crate::entity::mob::interact::leash_interact(self, me, mob, request)
                {
                    return outcome;
                }
                let Some(mob) = mob.mob_mut() else {
                    return crate::entity::mob::interact::MobInteraction::pass();
                };
                // 盔甲架和假人不是 `Mob`：它们自己的 `interact` 吃掉动作也不发
                // `ENTITY_INTERACT`。
                // Armour stands and mannequins are not `Mob`s: their own `interact`
                // consuming the action posts no `ENTITY_INTERACT`.
                let is_mob = !matches!(
                    mob.mob_type,
                    crate::entity::mob::MobType::ArmorStand
                        | crate::entity::mob::MobType::Mannequin
                );
                // 世界方块事件（Paper 的 `PlayerShearEntityEvent`）：拿剪刀对着能剪的生物时，
                // 先算出要掉的东西给监听方改；拒绝时什么都不发生，返回 `PASS`。没人听时只测一位。
                //
                // The world block event: shears on a shearable mob first offer the drops for
                // editing; a refusal does nothing and passes. Unheard it costs one bit test.
                if request.held.item == mc_bamboo_data::items::SHEARS
                    && self.watches(crate::block_hooks::PLAYER_SHEAR)
                    && mob.mob_type != crate::entity::mob::MobType::Armadillo
                    && crate::entity::mob::interact::ready_for_shearing(mob)
                {
                    let mut drops =
                        crate::entity::mob::interact::shear_drops(self, me, mob, &request.held);
                    if self.vetoes_player_shear(
                        request.player_uid,
                        me.id,
                        me.position,
                        request.held.item,
                        request.hand,
                        &mut drops,
                    ) {
                        return crate::entity::mob::interact::MobInteraction::pass();
                    }
                    player_drops = Some(drops);
                }
                let outcome = crate::entity::mob::interact::interact(
                    me,
                    mob,
                    request,
                    now,
                    thundering,
                    &mut || self.random().next_float(),
                );
                for &(event, source_is_player) in &outcome.game_events {
                    let context = if source_is_player {
                        crate::game_event::dispatch::EventContext {
                            sneaking: request.sneaking,
                            spectator: request.spectator,
                            source_player: Some(request.player_uid),
                            source_entity: Some(request.player_uid),
                            ..Default::default()
                        }
                    } else {
                        crate::game_event::dispatch::EventContext {
                            source_entity: Some(me.id),
                            ..Default::default()
                        }
                    };
                    self.game_event(event, me.position, context);
                }
                // `Mob.interact`：`mobInteract` 吃掉动作时 `gameEvent(ENTITY_INTERACT, player)`，
                // 在自己的位置（物品自己的 `interactLivingEntity` 由 `Player.interactOn` 发同样的事件）。
                // 要骑上去的那几支（`outcome.ride`）例外：`startRiding` 在 `mobInteract` 里面，
                // 它的 `ENTITY_MOUNT` 排在这条前面，所以留给调用方上完再发。
                // `Mob.interact`: `gameEvent(ENTITY_INTERACT, player)` at this mob when
                // `mobInteract` consumes the action (`Player.interactOn` emits the same event
                // for an item's own `interactLivingEntity`). The riding branches
                // (`outcome.ride`) are the exception: `startRiding` runs inside `mobInteract`
                // and its `ENTITY_MOUNT` comes first, so the caller emits this after mounting.
                if is_mob && outcome.result.consumes_action() && !outcome.ride {
                    self.game_event(
                        crate::game_event::GameEvent::EntityInteract,
                        me.position,
                        crate::game_event::dispatch::EventContext {
                            sneaking: request.sneaking,
                            spectator: request.spectator,
                            source_player: Some(request.player_uid),
                            source_entity: Some(request.player_uid),
                            ..Default::default()
                        },
                    );
                }
                outcome
            })
            .unwrap_or_else(crate::entity::mob::interact::MobInteraction::pass);
        let armadillo = entity
            .kind
            .mob()
            .is_some_and(|mob| mob.mob_type == crate::entity::mob::MobType::Armadillo);
        if outcome.shear && armadillo {
            crate::entity::mob::armadillo::apply_brush(
                self,
                &mut entity,
                request.hand,
                &request.held,
            );
        } else if outcome.shear {
            crate::entity::mob::interact::apply_shear(
                self,
                &mut entity,
                false,
                &request.held,
                player_drops.take(),
            );
            if !outcome.damage_held {
                crate::durability::hurt_hand(self, request.hand, 1);
            }
        }
        if let Some(drops) = player_drops.take() {
            // 硫磺方块怪：玩家剪毛事件给的掉落代替原来吐出的身体装备。
            // A sulfur cube: the player shear event's drops replace the spat-out body item.
            for stack in drops {
                self.drop_from_entity(&entity, entity.position.add(outcome.drop_offset), stack);
            }
        } else if let Some(stack) = outcome.drop_stack.clone() {
            // `Entity.spawnAtLocation(stack, offset)`：按偏移生成一件掉落物。
            // `Entity.spawnAtLocation(stack, offset)`: drop at the mob plus offset.
            self.drop_from_entity(&entity, entity.position.add(outcome.drop_offset), stack);
        }
        // `Allay.mobInteract` 空手取回物品：背包里的东西按 `BehaviorUtils.throwItem` 扔出。
        for stack in &outcome.thrown_stacks {
            self.drop_from_entity(&entity, entity.position, stack.clone());
        }
        if outcome.duplicate_allay {
            // `Allay.duplicateAllay()`：同一位置、持久、两只都是 6000 刻冷却。
            let position = entity.position;
            let mut copy =
                crate::entity::Entity::by_mob_type(crate::entity::mob::MobType::Allay, position);
            copy.with_mob(|_, mob| {
                mob.persistence_required = true;
                crate::entity::mob::allay::set_duplication_cooldown(
                    mob,
                    crate::entity::mob::allay::DUPLICATION_COOLDOWN,
                );
            });
            self.spawn_entity(copy);
        }
        if let Some(event) = outcome.entity_event {
            entity.with_mob(|_, mob| {
                mob.events
                    .push(crate::entity::mob::MobEvent::EntityEvent { event });
            });
        }
        // 山羊的 `playEatingSound` 音高取世界随机源，一次喂食放一到两遍。
        // A goat's `playEatingSound` is pitched with the level random, once or twice per
        // feeding.
        for _ in 0..crate::entity::mob::goat::eating_sounds(&entity, request, &outcome) {
            let roll = self.random().next_float();
            entity.with_mob(|me, mob| crate::entity::mob::goat::play_eating_sound(me, mob, roll));
        }
        if outcome.damage_held {
            crate::durability::hurt_hand(self, request.hand, 1);
        }
        if outcome.discard {
            entity.discard_with_reason(crate::entity::hooks::RemoveReason::Bucket);
        }
        // 剪哞菇时转换过程已经丢弃了原实体。
        // Shearing a mooshroom already discarded the original during conversion.
        self.put_or_depart(entity);
        if let Some(amount) = outcome.self_hurt {
            // 鹦鹉吃曲奇：`hurtServer(playerAttack, Float.MAX_VALUE)`。
            // A parrot eating a cookie: `hurtServer(playerAttack, Float.MAX_VALUE)`.
            self.hurt_mob(
                id,
                crate::entity::mob::DamageSource::player(
                    request.player_uid,
                    request.position,
                    request.creative,
                ),
                amount,
            );
        }
        // `level.levelEvent(this, event, blockPosition(), data)`：客户端靠这个包播
        // 打蜡 / 去蜡 / 刮锈的粒子，世界里没有方块状态变化。
        for (event, pos, data) in &outcome.level_events {
            self.level_event(*event, *pos, *data);
        }
        outcome
    }

    /// `LeashFenceKnotEntity.interact`：剪刀剪断结上所有绳子，或把玩家牵着的生物拴到
    /// 结上 / 把结上的生物解回玩家。
    ///
    /// `LeashFenceKnotEntity.interact`: shear every rope off the knot, or transfer the
    /// player's mobs to the knot / the knot's mobs back to the player.
    pub fn interact_knot(
        &mut self,
        id: i32,
        player_uid: i32,
        player_uuid: [u8; 16],
        held: &ItemStack,
        hand: Hand,
        sneaking: bool,
    ) -> InteractionResult {
        let Some(entity) = self.level.take_entity(id) else {
            return InteractionResult::Pass;
        };
        let crate::entity::EntityKind::LeashKnot(knot) = entity.kind else {
            self.level.put_entity(entity);
            return InteractionResult::Pass;
        };
        let pos = knot.pos;
        self.level.put_entity(entity);

        if held.item == mc_bamboo_data::items::SHEARS {
            let at = crate::entity::leash_knot::knot_position(pos);
            match self.shear_leads_held_by(id, at, player_uid, hand, sneaking) {
                None => return InteractionResult::Pass,
                Some(false) => {}
                Some(true) => return InteractionResult::Success,
            }
        }
        crate::entity::leash_knot::interact(self, id, pos, player_uid, player_uuid, sneaking)
    }

    /// `Entity.interact` 对一名玩家：玩家不能被拴、也不是 `Mob`，只剩剪刀那一支，剪断他牵着的
    /// 所有拴绳。`target_position` 是被点的玩家的位置。
    ///
    /// `Entity.interact` on a player, who is neither leashable nor a `Mob`: only the shears
    /// branch is left, cutting every lead they hold. `target_position` is where the clicked
    /// player is.
    pub fn interact_player(
        &mut self,
        target: i32,
        target_position: Vec3,
        player_uid: i32,
        held: &ItemStack,
        hand: Hand,
        sneaking: bool,
    ) -> InteractionResult {
        if held.item == mc_bamboo_data::items::SHEARS
            && self.shear_leads_held_by(target, target_position, player_uid, hand, sneaking)
                == Some(true)
        {
            return InteractionResult::Success;
        }
        InteractionResult::Pass
    }

    /// `shearOffAllLeashConnections(player)`：剪断 `holder` 牵着的所有拴绳，在它的位置发
    /// `SHEAR`、在它那一格放剪刀声，再扣一点耐久。`None` 表示插件全拒绝了。
    ///
    /// `shearOffAllLeashConnections(player)`: cut every lead `holder` holds, emit `SHEAR` at
    /// its position and the snip in its block, then cost one durability. `None` when plugins
    /// refused all of them.
    fn shear_leads_held_by(
        &mut self,
        holder: i32,
        position: Vec3,
        player_uid: i32,
        hand: Hand,
        sneaking: bool,
    ) -> Option<bool> {
        use crate::entity::leash_knot;
        let cut = leash_knot::cut_leads(self, holder, Some((player_uid, position)))?;
        if cut {
            leash_knot::shear_game_event(self, position, Some(player_uid), sneaking);
            self.play_shears_snip(position, sounds::PLAYERS);
            crate::durability::hurt_hand(self, hand, 1);
        }
        Some(cut)
    }

    /// `level.playSound(null, blockPosition(), SHEARS_SNIP, source, 1, 1)`。
    ///
    /// `level.playSound(null, blockPosition(), SHEARS_SNIP, source, 1, 1)`.
    pub(crate) fn play_shears_snip(&mut self, position: Vec3, source: sounds::SoundSource) {
        self.play_sound(
            block_center(BlockPos::containing(position)),
            sounds::sound_event("minecraft:item.shears.snip"),
            source,
            1.0,
            1.0,
            false,
        );
    }

    /// 供悬挂实体交互 / 伤害逻辑从表里借出和放回一行。
    pub(crate) fn take_entity_for_hanging(&mut self, id: i32) -> Option<crate::entity::Entity> {
        self.level.take_entity(id)
    }

    /// 放回 [`Self::take_entity_for_hanging`] 借出的实体。
    pub(crate) fn put_entity_for_hanging(&mut self, entity: crate::entity::Entity) {
        self.level.put_entity(entity);
    }

    /// `ItemFrame.interact`：往展示框放物品或旋转已有物品。
    ///
    /// `ItemFrame.interact`: place an item into an empty frame or rotate an existing item.
    pub fn interact_item_frame(
        &mut self,
        id: i32,
        held: &ItemStack,
        creative: bool,
    ) -> crate::entity::hanging::ItemFrameInteractOutcome {
        crate::entity::hanging::interact_item_frame(self, id, held, creative)
    }

    /// 带玩家来源的 `ItemFrame.interact`，让 `BLOCK_CHANGE` 携带操作玩家。
    ///
    /// `ItemFrame.interact` with the interacting player id for `BLOCK_CHANGE`.
    pub fn interact_item_frame_by(
        &mut self,
        id: i32,
        held: &ItemStack,
        creative: bool,
        player: Option<crate::entity::EntityUid>,
    ) -> crate::entity::hanging::ItemFrameInteractOutcome {
        crate::entity::hanging::interact_item_frame_by(self, id, held, creative, player)
    }

    /// `BlockAttachedEntity.push` 的一次非零推动，见 [`crate::entity::hanging::push`]。
    ///
    /// One nonzero `BlockAttachedEntity.push`; see [`crate::entity::hanging::push`].
    pub fn push_attached(&mut self, id: i32, by: &crate::entity::mob::DamageSource) {
        crate::entity::hanging::push(self, id, by);
    }

    /// 对悬挂实体（画 / 物品展示框）施加一次伤害（玩家左键、爆炸、命令等）。
    ///
    /// Apply damage to a hanging entity (painting or item frame).
    pub fn hurt_hanging(&mut self, id: i32, source: crate::entity::hanging::HangingHurt) -> bool {
        crate::entity::hanging::hurt(self, id, source)
    }

    /// 剪毛 / 下蛋这类实体战利品表的掉落，见 [`Level::entity_loot_drops`].
    ///
    /// Shearing or egg-laying loot drops; see [`Level::entity_loot_drops`].
    pub(crate) fn entity_loot_drops(
        &mut self,
        request: crate::entity::mob::EntityLootRequest,
    ) -> Vec<mc_bamboo_protocol::item::ItemStack> {
        self.level.entity_loot_drops(request)
    }

    /// 商人交易表的懒生成，见 [`Level::merchant_offers`]。
    ///
    /// Lazy merchant offer generation; see [`Level::merchant_offers`].
    pub(crate) fn merchant_offers(
        &mut self,
        request: &crate::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        self.level.merchant_offers(request)
    }

    /// `Creeper.killedEntity`：`shouldDropLoot`（`doMobLoot`）、还没掉过头颅时，受害者
    /// `dropFromLootTable(CHARGED_CREEPER)`；尝试生成后就标记，取消掉物也会用掉机会。
    ///
    /// `Creeper.killedEntity`: with `shouldDropLoot` (`doMobLoot`) and no head dropped yet,
    /// the victim rolls `dropFromLootTable(CHARGED_CREEPER)`; `droppedSkulls` is set only
    /// after the spawn attempt, even if the drop is vetoed.
    pub(crate) fn drop_charged_creeper_skull(
        &mut self,
        victim: &Entity,
        creeper: EntityUid,
        request: crate::entity::mob::EntityLootRequest,
    ) {
        if !self.block_game_rules().mob_drops || self.dropped_skull_creepers.contains(&creeper) {
            return;
        }
        let origin = request.origin;
        let stacks = self.level.entity_loot_drops(request);
        for stack in stacks {
            self.drop_from_entity(victim, origin, stack);
            if !self.dropped_skull_creepers.contains(&creeper) {
                self.dropped_skull_creepers.push(creeper);
            }
        }
    }

    /// `LivingEntity.addEffect`：给一头生物挂一个效果并刷新属性。
    /// 返回是否找到目标；效果本身是否变化由 `add_effect` 判定。
    ///
    /// `LivingEntity.addEffect` for a non-player mob, with attribute refresh.
    pub fn add_mob_effect(
        &mut self,
        id: i32,
        instance: crate::entity::mob::effects::EffectInstance,
    ) -> bool {
        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        let apply = || {
            entity
                .with_mob(|_, mob| crate::entity::mob::living::add_effect(mob, instance))
                .unwrap_or(false)
        };
        let hooks = self.level.entity_hooks();
        let found = if hooks.mask & crate::entity::hooks::POTION != 0 {
            hooks.scope(apply)
        } else {
            apply()
        };
        self.level.put_entity(entity);
        found
    }

    /// 在目标实体自己的随机源上做一次取数：官方 `LivingEntity.getRandom()`。
    /// 返回 `None` 表示实体已不存在。
    ///
    /// Draw from the target entity's own random source, vanilla
    /// `LivingEntity.getRandom()`. Returns `None` when the entity is gone.
    pub fn with_mob_random<R>(
        &mut self,
        id: i32,
        f: impl FnOnce(&mut crate::entity::JavaRandom) -> R,
    ) -> Option<R> {
        let mut entity = self.level.take_entity(id)?;
        let result = f(&mut entity.random);
        self.level.put_entity(entity);
        Some(result)
    }

    /// `Entity.push(dx, dy, dz)`：把一组有限向量加到实体的速度上。装饰实体（交互实体等）
    /// 没有速度同步的周期，`needsSync` 记成一次推动，让追踪补发速度。
    ///
    /// `Entity.push(dx, dy, dz)`: add a finite vector to an entity's velocity. Decor entities
    /// (interactions and the like) have no velocity sync period, so `needsSync` becomes one
    /// push for the tracker to send the velocity.
    pub fn push_mob(&mut self, id: i32, push: Vec3) {
        if !(push.x.is_finite() && push.y.is_finite() && push.z.is_finite()) {
            return;
        }
        let Some(mut entity) = self.level.take_entity(id) else {
            return;
        };
        entity.delta = entity.delta.add(push);
        if let Some(decor) = entity.decor_mut() {
            decor.push_generation = decor.push_generation.wrapping_add(1);
        }
        self.level.put_entity(entity);
    }

    /// 玩家的 `KNOCKBACK_RESISTANCE`；这一层读不到时按 0。
    ///
    /// The player's `KNOCKBACK_RESISTANCE`; 0 when this level cannot tell.
    pub fn player_knockback_resistance(&self, target: crate::entity::EntityUid) -> f64 {
        self.level
            .player_knockback_resistance_now(target)
            .unwrap_or(0.0)
    }

    /// `Entity.push(dx, dy, dz)` 对玩家：精确驱动当场改速度并发包，否则延后。
    pub fn push_player(&mut self, target: crate::entity::EntityUid, push: Vec3) {
        if !(push.x.is_finite() && push.y.is_finite() && push.z.is_finite()) {
            return;
        }
        let _ = self.level.push_player_now(target, push);
    }

    /// `Player.causeExtraKnockback` 对生物目标调的 `LivingEntity.knockback`。
    /// 方向和力道由攻击者给；这是受伤默认击退之外的第二下击退。
    ///
    /// The `LivingEntity.knockback` that `Player.causeExtraKnockback` applies to a
    /// mob target, with the attacker's direction and strength. This is the second
    /// knockback, on top of the default one inside `hurtServer`.
    pub fn knockback_mob(&mut self, id: i32, strength: f64, dx: f64, dz: f64) -> bool {
        self.knockback_mob_from(id, strength, (dx, dz), None, 0.0, false)
    }

    /// 保留攻击者视线和伤害，供带方块的硫磺立方体计算受击方向和力度。
    /// Retain the attacker's aim and damage for the impulse on a loaded sulfur cube.
    pub fn knockback_mob_from(
        &mut self,
        id: i32,
        strength: f64,
        direction: (f64, f64),
        attacker: Option<i32>,
        damage: f32,
        extra: bool,
    ) -> bool {
        self.knockback_mob_with(id, strength, direction, damage, extra, |world| {
            crate::entity::mob::sulfur_cube::Hitter::of(
                &crate::entity::ctx::PreciseCtx::new(world, id),
                attacker?,
            )
        })
    }

    pub(crate) fn knockback_mob_with(
        &mut self,
        id: i32,
        strength: f64,
        direction: (f64, f64),
        damage: f32,
        extra: bool,
        aim: impl FnOnce(&mut Self) -> Option<crate::entity::mob::sulfur_cube::Hitter>,
    ) -> bool {
        use crate::entity::mob::{MobType, sulfur_cube};
        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        let found = entity
            .with_mob(|me, mob| {
                let view = (mob.mob_type == MobType::SulfurCube && sulfur_cube::has_body_item(mob))
                    .then(|| aim(self))
                    .flatten();
                let hooks = self.level.entity_hooks();
                let mut apply = || match view {
                    Some(view) => sulfur_cube::knockback(
                        me,
                        mob,
                        view,
                        direction,
                        damage,
                        extra.then_some(strength),
                    ),
                    None => crate::entity::mob::living::knockback(
                        me,
                        mob,
                        strength,
                        direction.0,
                        direction.1,
                    ),
                };
                if hooks.mask & crate::entity::hooks::KNOCKBACK != 0 {
                    hooks.scope(apply);
                } else {
                    apply();
                }
            })
            .is_some();
        self.level.put_entity(entity);
        found
    }

    pub(crate) fn rejects_combust_from(
        &self,
        target: EntityUid,
        cause: crate::entity::hooks::CombustCause,
        source: Option<EntityUid>,
        ticks: i32,
    ) -> bool {
        self.level
            .entity_hooks()
            .rejects_combust(|| self.subject_of(target), cause, source, ticks)
    }

    /// 编号对应的事件主体，玩家和实体都认。 / The event subject of an ID, player or entity.
    pub fn subject_of(&self, id: EntityUid) -> Option<Subject> {
        if id < crate::entity::FIRST_ENTITY_ID {
            self.level.player_view(id).map(|player| Subject {
                uid: id,
                uuid: player.uuid.unwrap_or_default(),
                kind: mc_bamboo_data::registries::entity_type::PLAYER,
                position: player.position,
            })
        } else {
            self.level
                .entities_table()
                .public_at(id)
                .map(Subject::published)
        }
    }

    /// 攻击附带的点火，可单独拒绝。 / Ignition accompanying a hit can be refused separately.
    pub(crate) fn ignite_after_hit(
        &mut self,
        id: EntityUid,
        player: bool,
        ticks: i32,
        cause: crate::entity::hooks::CombustCause,
        attacker: Option<EntityUid>,
    ) {
        if self.rejects_combust_from(id, cause, attacker, ticks) {
            return;
        }
        if player {
            self.ignite_player_from_mob(id, ticks);
        } else {
            self.ignite_mob(id, ticks);
        }
    }

    /// 非玩家目标被攻击者点燃。 / Ignite a non-player target after an attack.
    pub fn ignite_mob(&mut self, id: i32, ticks: i32) -> bool {
        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        if ticks > entity.remaining_fire_ticks {
            entity.remaining_fire_ticks = ticks;
        }
        self.level.put_entity(entity);
        true
    }

    /// `LivingEntity.removeEffect` / `removeAllEffects`：`None` 表示清全部。
    ///
    /// `LivingEntity.removeEffect` / `removeAllEffects`; `None` clears all.
    pub fn clear_mob_effects(&mut self, id: i32, effect: Option<i32>) -> bool {
        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        let mut apply = || {
            entity
                .with_mob(|_, mob| match effect {
                    Some(effect) => crate::entity::mob::living::remove_effect(mob, effect),
                    None => crate::entity::mob::living::clear_effects(mob),
                })
                .unwrap_or(false)
        };
        let hooks = self.level.entity_hooks();
        let found = if hooks.mask & crate::entity::hooks::POTION != 0 {
            hooks.scope(apply)
        } else {
            apply()
        };
        self.level.put_entity(entity);
        found
    }

    /// 按 ID 改表里的一个实体（这一刻刚生成的也在表里）。回调把它标成 removed 时它当场
    /// 离表；它若还骑着载具，照 `Entity.setRemoved` → `stopRiding` 从它发 `ENTITY_DISMOUNT`
    /// （[`Self::removed_rider_dismount`]）。
    ///
    /// Edit one entity in the table by id (one spawned this tick is in it too). When
    /// the callback marks it removed it leaves the table at once; one still riding posts
    /// `ENTITY_DISMOUNT` from itself like `Entity.setRemoved` → `stopRiding`
    /// ([`Self::removed_rider_dismount`]).
    pub fn with_entity_mut(&mut self, id: i32, f: &mut dyn FnMut(&mut Entity)) -> bool {
        let mut departed = None;
        let found = self.level.with_entity_mut(id, &mut |entity| {
            let was_removed = entity.removed;
            f(entity);
            if entity.removed && !was_removed {
                departed = Some(
                    entity
                        .vehicle
                        .map(|vehicle| (vehicle, dampens_vibrations(entity))),
                );
            }
        });
        if let Some(rider) = departed {
            if let Some((vehicle, dampens)) = rider {
                self.rider_dismount_event(id, vehicle, dampens);
            }
            self.end_tracking(id);
        }
        found
    }

    /// `Entity.setRemoved` → `stopRiding` → `removeVehicle`：被移除（`shouldDestroy`）时还骑着
    /// 载具的实体从自己发 `ENTITY_DISMOUNT`，坐标是载具这一刻的 `position`。它已经离表，
    /// 减振按它自己的类型算。载具既不在表里也不是在线玩家时不发。
    ///
    /// `Entity.setRemoved` → `stopRiding` → `removeVehicle`: an entity removed
    /// (`shouldDestroy`) while riding posts `ENTITY_DISMOUNT` from itself at the vehicle's
    /// current `position`. It has already left the table, so dampening comes from its own
    /// kind. Nothing is posted when the vehicle is neither in the table nor an online player.
    pub(crate) fn removed_rider_dismount(&mut self, entity: &Entity) {
        if entity.removed
            && let Some(vehicle) = entity.vehicle
        {
            self.level.entity_hooks().rejects_ride(
                || Subject::of(entity, entity.kind.entity_type()),
                entity.id,
                vehicle,
                false,
                RideReason::PassengerRemoved,
            );
            self.rider_dismount_event(entity.id, vehicle, dampens_vibrations(entity));
        }
    }

    fn rider_dismount_event(
        &mut self,
        rider: crate::entity::EntityUid,
        vehicle: crate::entity::EntityUid,
        dampens: bool,
    ) {
        let mut at = None;
        self.level
            .with_entity_public(vehicle, &mut |public| at = Some(public.position));
        let Some(at) = at.or_else(|| self.level.player_view(vehicle).map(|view| view.position))
        else {
            return;
        };
        let event = crate::game_event::GameEvent::EntityDismount;
        let context = crate::game_event::dispatch::EventContext {
            source_entity: Some(rider),
            ..Default::default()
        };
        if !self.has_game_event_observers() {
            self.note_unheard_game_event(event, at, context);
            return;
        }
        self.game_event(
            event,
            at,
            crate::game_event::dispatch::EventContext {
                dampens_vibrations: dampens,
                ..context
            },
        );
    }

    /// 把实体从表里取出来，交给 oracle / 命令做一次 `finalizeSpawn` 之类的整行操作，
    /// 再由 [`Self::put_taken_entity`] 放回去。
    ///
    /// Takes an entity out of the table so an oracle or command can run a whole-row
    /// operation such as `finalizeSpawn`; [`Self::put_taken_entity`] puts it back.
    #[cfg(feature = "oracle-samples")]
    pub fn take_entity_for_oracle(&mut self, id: i32) -> Option<crate::entity::Entity> {
        self.level.take_entity(id)
    }

    /// [`Self::take_entity_for_oracle`] 的放回。
    ///
    /// Puts an entity taken by [`Self::take_entity_for_oracle`] back.
    #[cfg(feature = "oracle-samples")]
    pub fn put_entity_for_oracle(&mut self, entity: crate::entity::Entity) {
        self.level.put_entity(entity);
    }

    /// 就地改一个已经在 tick 列表里的实体（正在 tick 的那一个不在里面）。
    ///
    /// Mutates an entity already in the tick list in place (not the one ticking now).
    ///
    /// 回调把它标成 removed 时当场离表（官方 `Entity.setRemoved`），不再放回去。
    ///
    /// When the callback marks it removed it leaves the table at once (vanilla
    /// `Entity.setRemoved`) instead of going back in.
    pub fn with_listed_entity_mut(&mut self, id: i32, f: &mut dyn FnMut(&mut Entity)) -> bool {
        let Some(mut entity) = self.level.take_entity(id) else {
            return false;
        };
        f(&mut entity);
        self.put_or_depart(entity);
        true
    }

    /// 取出来的实体没放回去就离场了：官方 `Entity.setRemoved` 当场做的那些。从载具的
    /// 乘客表里摘掉、离场事件和计分板记录留给同步层、甩下自己的乘客，再当场还掉
    /// 槽位和 UUID（不等这一刻的 `end_tick`）。
    ///
    /// A taken entity left without being put back: what vanilla `Entity.setRemoved`
    /// does at once. Off its vehicle's passenger list, departing events and the
    /// scoreboard record kept for the sync layer, its own passengers ejected, then
    /// its slot and UUID released right away rather than at this tick's `end_tick`.
    pub(crate) fn depart_taken_entity(&mut self, entity: &Entity) {
        if let Some(vehicle) = entity.vehicle {
            self.remove_passenger_from(vehicle, entity.id);
            self.removed_rider_dismount(entity);
        }
        self.level.keep_departed_mob_events(entity);
        self.eject_passengers_of(entity);
        self.level.entities_table_mut().depart_taken(entity);
        self.end_tracking(entity.id);
    }

    /// 命中等回调可能直接丢弃借出的实体。死亡倒计时中的生物仍然放回表里。
    /// A hit can discard the borrowed target outright. Dying mobs still return to the table.
    #[inline]
    pub(crate) fn put_or_depart(&mut self, entity: Entity) {
        if entity.removed {
            self.depart_taken_entity(&entity);
        } else {
            self.level.put_entity(entity);
        }
    }

    pub(crate) fn end_tracking(&mut self, uid: EntityUid) {
        self.level.on_tracking_end(uid, &mut self.effects);
    }

    /// 已经在 tick 列表里的实体。正在 tick 的那一个不在里面。
    ///
    /// An entity already in the tick list. The one currently ticking is not in it.
    pub fn entity(&self, id: i32) -> Option<Entity> {
        self.level.entity(id)
    }

    /// 这一拍会 tick 的实体 ID，按 ID 升序。
    ///
    /// Entity ids that tick this step, in ascending id order.
    pub fn entity_ids(&self) -> Vec<i32> {
        self.level.entity_uids()
    }

    /// 每刻把实体监听者同步到所在区段：按 uid 升序，`sync_entity` 在第一次见到或脚下的
    /// 实体区段变了时按眼睛搬家，实体没了就注销。官方是 `onTrackingStart` /
    /// `onSectionChange` / `onTrackingEnd` 三个回调，在实体移动的当下做；这里在一刻末尾
    /// 统一做，精确与并行驱动都按同样的 uid 顺序落地，逐位一致。分发不要求眼睛还在登记的
    /// 区段，所以一刻之内晚到的搬家只在事件刚好够得着新旧区段之一时才有差别。
    ///
    /// Sync entity listeners to their section each tick in ascending uid order:
    /// `sync_entity` moves them to the eye's section on first sight or when the entity
    /// section under the feet changed, and departed ones are removed. Vanilla uses the
    /// `onTrackingStart` / `onSectionChange` / `onTrackingEnd` callbacks at the moment the
    /// entity moves; doing it once at the end of the tick in the same uid order keeps
    /// precise and parallel drives bit-identical. Dispatch does not require the eye to
    /// still be in the registered section, so the late move within a tick only matters
    /// when an event reaches exactly one of the old and new sections.
    pub(crate) fn sync_entity_listeners(&mut self) {
        self.sync_entity_listeners_for(None);
    }

    fn sync_entity_listeners_for(&mut self, only: Option<crate::entity::EntityUid>) {
        if self.level.game_event_listeners().is_none() {
            return;
        }
        if let Some(uid) = only {
            let section = self.level.entities_table().entity_listener_section(uid);
            if let Some(table) = self.level.game_event_listeners_mut() {
                match section {
                    Some(at) => table.sync_entity(uid, at),
                    None => table.remove_entity(uid),
                }
            }
            return;
        }
        let mut active = Vec::new();
        self.level
            .entities_table()
            .collect_entity_listener_sections(&mut active);
        let registered: Vec<crate::entity::EntityUid> = self
            .level
            .game_event_listeners()
            .map(|table| table.entity_listener_uids())
            .unwrap_or_default();
        if active.is_empty() && registered.is_empty() {
            return;
        }
        let mut uids: std::collections::BTreeSet<crate::entity::EntityUid> =
            registered.into_iter().collect();
        for &(uid, _) in &active {
            uids.insert(uid);
        }
        let Some(table) = self.level.game_event_listeners_mut() else {
            return;
        };
        let mut cursor = 0;
        for uid in uids {
            while cursor < active.len() && active[cursor].0 < uid {
                cursor += 1;
            }
            if cursor < active.len() && active[cursor].0 == uid {
                table.sync_entity(uid, active[cursor].1);
            } else {
                table.remove_entity(uid);
            }
        }
    }

    /// 从 tick 列表里拿掉。正在 tick 的实体只标记 `discard`，由 tick 循环丢掉。
    ///
    /// 离表前照 `Entity.setRemoved` 先 `stopRiding`：自己还骑着载具时从自己发 `ENTITY_DISMOUNT`，
    /// 坐标是载具的；再让每个直接乘客 `stopRiding`，各自从自己发，坐标是这个实体的。
    ///
    /// Removes an entity from the tick list. The entity currently ticking is only marked `discard`.
    /// Before it leaves, `Entity.setRemoved` runs `stopRiding`: while it rides a vehicle it posts
    /// `ENTITY_DISMOUNT` from itself at the vehicle's position; then each direct passenger
    /// `stopRiding`s and posts from itself at this entity's position.
    pub fn remove_entity(&mut self, id: i32) {
        self.remove_entity_with_reason(id, crate::entity::hooks::RemoveReason::Other);
    }
    /// 解除乘骑并以指定原因销毁实体。 / Break riding links and remove an entity with its cause.
    pub fn remove_entity_with_reason(
        &mut self,
        id: i32,
        reason: crate::entity::hooks::RemoveReason,
    ) {
        let Some(public) = self.level.entities_table().public_at(id) else {
            // 借出的实体由持有者在离表时解除配对。
            // The owner of a borrowed row ends tracking on departure.
            return;
        };
        if public.vehicle.is_some() || !public.passengers.is_empty() {
            let passengers = public.passengers.to_vec();
            self.removal_dismount_events(id, public.vehicle, &passengers, public.position);
        }
        self.level.remove_entity_with_reason(id, reason);
        self.end_tracking(id);
    }

    /// [`Self::remove_entity`] 的冷路径：离表前的两次 `stopRiding` 发的 `ENTITY_DISMOUNT`。
    ///
    /// The cold half of [`Self::remove_entity`]: the `ENTITY_DISMOUNT`s of the two
    /// `stopRiding` calls before the entity leaves.
    #[cold]
    #[inline(never)]
    fn removal_dismount_events(
        &mut self,
        id: EntityUid,
        vehicle: Option<EntityUid>,
        passengers: &[EntityUid],
        position: Vec3,
    ) {
        if let Some(vehicle) = vehicle {
            let at = self
                .level
                .entity_public(vehicle)
                .map(|public| public.position)
                .or_else(|| self.level.player_view(vehicle).map(|view| view.position));
            if let Some(at) = at {
                self.game_event_with_entity(
                    crate::game_event::GameEvent::EntityDismount,
                    at,
                    Some(id),
                    None,
                );
            }
        }
        self.dismount_events(passengers, position, true);
    }

    /// 借出表外、刚标成移除的实体走 `Entity.setRemoved` 的两次 `stopRiding`：自己从载具下来
    /// （从自己发 `ENTITY_DISMOUNT`，坐标是载具的），直接乘客各自下车（各自发，坐标是它的）。
    /// 关系当场断开，放回表里以后 [`Self::remove_entity`] 不会再发一遍。
    ///
    /// `Entity.setRemoved`'s two `stopRiding` calls for an entity taken out of the table and
    /// just marked removed: it gets off its vehicle (posting `ENTITY_DISMOUNT` from itself at
    /// the vehicle's position) and each direct passenger gets off (posting from itself at this
    /// entity's position). The links are cut here, so [`Self::remove_entity`] does not post
    /// them again once it is back in the table.
    pub(crate) fn stop_riding_removed(&mut self, entity: &mut Entity) {
        if let Some(vehicle) = entity.vehicle {
            self.remove_passenger_from(vehicle, entity.id);
            self.removed_rider_dismount(entity);
            entity.vehicle = None;
        }
        if !entity.passengers.is_empty() {
            self.eject_passengers_of(entity);
            entity.passengers.clear();
        }
    }

    /// `EntityTickList.forEach` + `ServerLevel.tickNonPassenger`：一个 tick 里所有
    /// **根实体**按 ID 顺序各 tick 一次，载具 tick 完再按乘客名单递归
    /// `commonTick + rideTick + positionRider` 跑它的乘客树。玩家乘客不在实体表里，
    /// 仍由游戏层自己的一刻跑。
    pub(crate) fn run_pathfinding_phase(&mut self) {
        let config = crate::entity::mob::pathfinding::Config::of(
            &crate::entity::ctx::BlockView::block_game_rules(self),
        );
        if !config.enabled {
            return;
        }
        let now = self.game_time();
        let requests = self.level.take_path_requests(now);
        let mut phase = self.level.take_pathfinding();
        let mut players = Vec::new();
        crate::entity::ctx::BlockView::for_each_player(self, &mut |player| players.push(*player));
        {
            let blocks: &dyn crate::entity::ctx::BlockView = self;
            phase.run(now, config, &players, requests, &|request| {
                crate::entity::mob::path::find_path_with_nodes(blocks, request)
            });
        }
        self.level.put_pathfinding(phase);
    }

    /// 没进 tick 名单的静止装饰实体：所在区块照样记成「实体变了」，和 tick 过的实体一样。
    ///
    /// Idle decor entities left off the tick list still mark their chunks as
    /// having changed entities, like ticked entities do.
    pub(crate) fn mark_idle_decor_chunks(&mut self) {
        for chunk in self.level.entities_table().idle_decor_chunks() {
            self.level.mark_entity_chunk_dirty(chunk);
        }
    }

    /// 按本刻开始时的名单推进所有根实体和它们的乘客。
    /// Tick roots and their passengers from the roster at the start of this phase.
    pub fn tick_entities(&mut self) {
        let mut ticks = self.begin_entity_ticks();
        self.tick_entity_rows::<false>(&mut ticks);
    }

    /// 开始实体阶段，调用 `tick_until_cart_command` 直到它返回空。
    /// Start the phase and call `tick_until_cart_command` until it returns None.
    pub fn begin_entity_ticks(&mut self) -> EntityTicks {
        // 一刻开头清空寻路去重集合（测试构建的压测探针；正式构建是空操作）。
        #[cfg(test)]
        crate::entity::mob::timing::new_tick!();
        self.begin_entity_tick();
        // 独立寻路阶段：上一刻算好的结果先挂回各生物的导航，`tick_mob` 开头统一处理。
        self.level.begin_path_tick();
        // 降频开着时按 uid 升序算好这一刻的计划。两种驱动共用 `plans_for_tick`，
        // 所以精确和并行的分档、节奏、唤醒名额逐位一致。乘客跟根实体用同一档。
        let plans = self.throttle_plans();
        // 名单在本刻开头取一次：递归时按乘客表找人，新生成的实体这一刻不 tick。
        // 和并行驱动、降频计划用同一份名单（静止的装饰实体不在里面）。
        // The same list the parallel driver and the throttle plans use (idle decor
        // entities are not on it).
        let (entries, chunks) = self.level.entities_table().exact_tick_list();
        for chunk in chunks {
            self.level.mark_entity_chunk_dirty(chunk);
        }
        EntityTicks {
            rows: entries.into_iter().enumerate(),
            plans,
            carts: CartPause {
                logs: self.level.logs_writes(),
                ..CartPause::default()
            },
        }
    }

    /// 冻结时玩家骑着的根载具，以及随其递归 tick 的乘客。
    /// Root vehicles carrying players during a freeze, including their passenger trees.
    pub(crate) fn tick_player_vehicles(&mut self, roots: Vec<EntityUid>) {
        let mut ticks = self.begin_player_vehicle_ticks(roots);
        self.tick_entity_rows::<false>(&mut ticks);
    }

    /// 冻结时只遍历玩家所乘的载具树。
    /// During a freeze only visit vehicle trees carrying players.
    pub fn begin_player_vehicle_ticks(&mut self, roots: Vec<EntityUid>) -> EntityTicks {
        self.begin_entity_tick();
        self.level.begin_path_tick();
        let rows: Vec<(EntityUid, u32)> = roots.into_iter().map(|uid| (uid, NO_ROW_HINT)).collect();
        EntityTicks {
            rows: rows.into_iter().enumerate(),
            plans: Vec::new(),
            carts: CartPause {
                logs: self.level.logs_writes(),
                ..CartPause::default()
            },
        }
    }

    /// 返回前把矿车放回实体表，让命令可以读取、修改或移除它。下次从转向之前继续。
    /// Publish the cart for command reads, edits or removal. Resume before rotation.
    pub fn tick_until_cart_command(
        &mut self,
        ticks: &mut EntityTicks,
    ) -> Option<minecart::CommandActivation> {
        let carts = &mut ticks.carts;
        if let Some((plan, cart, seat)) = carts.active.take() {
            let id = cart.activation.entity;
            if let Some(mut entity) = self.level.take_entity(id) {
                if !entity.removed {
                    if carts.logs {
                        self.blame_entity(&entity);
                    }
                    let mut ctx = crate::entity::ctx::PreciseCtx::with_plan(self, id, plan);
                    cart.resume(&mut entity, &mut ctx);
                }
                if let Some(seat) = seat {
                    entity.fall_distance = 0.0;
                    self.finish_passenger::<true>(entity, seat, None, plan, carts);
                } else {
                    self.finish_entity_row::<true>(entity, plan, carts);
                }
            }
            while carts.active.is_none() {
                let Some((vehicle, siblings)) = carts.siblings.pop() else {
                    break;
                };
                self.ride_tick_passengers::<true>(vehicle, siblings, plan, carts);
            }
            if let Some((_, cart, _)) = &carts.active {
                return Some(cart.activation);
            }
        }
        self.tick_entity_rows::<true>(ticks)
    }

    fn tick_entity_rows<const STOP: bool>(
        &mut self,
        ticks: &mut EntityTicks,
    ) -> Option<minecart::CommandActivation> {
        let plans = &ticks.plans;
        for (index, (id, hint)) in ticks.rows.by_ref() {
            // 行号只是提示，读之前按 uid 核对；玩家载具树没有提示。
            // The row is only a hint checked against the uid; player vehicle trees carry none.
            let row = (hint != NO_ROW_HINT).then_some(hint as usize);
            // 先只看公开数据，决定这一刻要不要把它取出来。
            // Peek at the public data first to decide whether to take it out.
            let mut peek = None;
            self.level.with_tick_entity_public(id, row, &mut |public| {
                peek = Some((
                    public.vehicle.is_some(),
                    public.removed,
                    public.position,
                    matches!(public.kind, crate::entity::KindPublic::Mob(_)),
                    matches!(public.kind, crate::entity::KindPublic::ItemFrame(_)),
                ));
            });
            let Some((riding, removed, position, mob, frame)) = peek else {
                continue;
            };
            let chunk = ChunkPos::containing(position.x, position.z);
            // 官方 `ServerLevel.tick` 对名单里的每个实体先跑 `checkDespawn`，再看在不在实体
            // tick 范围里。这一刻不会被 tick 的生物（自己不在范围里，或者是乘客而根载具
            // 不在范围里）只在这里补这一次；会被 tick 的，`tick_mob` 开头和
            // `ride_tick_passengers` 已经各检查一次。
            //
            // Vanilla's `ServerLevel.tick` runs `checkDespawn` on every listed entity
            // before the range check. A mob that will not tick this time (outside the
            // range, or a passenger whose root is) gets that one check here; ticking
            // ones are checked at the start of `tick_mob` or in `ride_tick_passengers`.
            let listed_mob = |world: &Self| {
                mob && !removed && world.level.chunk_has_entity_ticking_status(chunk)
            };
            // 乘客由根实体递归 tick，不再出现在 uid 升序的独立循环里。
            // Passengers tick from their root, not in the uid loop.
            if riding {
                if mob && !self.riding_path_ticks(id) && listed_mob(self) {
                    self.check_despawn_without_tick(id, plan_at(plans, index, id));
                } else {
                    self.level
                        .mark_entity_chunk_dirty(BlockPos::containing(position).chunk());
                }
                continue;
            }
            // 所在区块不在实体 tick 范围时，官方跳过这一刻（`ServerLevel.tick` 里
            // `inEntityTickingRange` 为假就不进 `tickNonPassenger`），乘客也就跟着不动。
            // 实体仍留在世界里，别的实体照常查得到它；这里连取出放回都不做。
            //
            // Outside the entity-ticking range vanilla skips the entity
            // (`ServerLevel.tick` never reaches `tickNonPassenger` when
            // `inEntityTickingRange` is false), so its passengers stay put too.
            // It stays in the table, visible to others, and is not even taken out.
            let active = !removed && self.level.chunk_ticks_entities(chunk);
            if !active && !removed {
                if listed_mob(self) {
                    self.check_despawn_without_tick(id, plan_at(plans, index, id));
                } else {
                    self.level
                        .mark_entity_chunk_dirty(BlockPos::containing(position).chunk());
                }
                continue;
            }
            let plan = plans
                .get(index)
                .copied()
                .unwrap_or(crate::entity::ctx::ThrottlePlan::FULL);
            if active
                && frame
                && !plan.tier.is_sleep()
                && let Some(row) = row
                && crate::entity::hanging::tick_frame_between_checks(self, row, id)
            {
                self.level
                    .mark_entity_chunk_dirty(BlockPos::containing(position).chunk());
                continue;
            }
            let Some(mut entity) = self.level.take_entity(id) else {
                continue;
            };
            // 这一拍已经被别的实体丢掉的，官方不再 tick，名单里也不再留下。
            // An entity another one discarded earlier this tick is not ticked. Vanilla drops it from the list.
            if active {
                if ticks.carts.logs {
                    self.blame_entity(&entity);
                }
                let mut ctx = crate::entity::ctx::PreciseCtx::with_plan(self, id, plan);
                if let Some(cart) = entity.tick_until_command::<STOP>(&mut ctx) {
                    let activation = cart.activation;
                    self.level.put_entity(entity);
                    ticks.carts.active = Some((plan, cart, None));
                    return Some(activation);
                }
                // `LivingEntity.updateDataBeforeSync`：`updateDirtyEffects` 把流浪商人
                // 的 `isInvisible()` 共享标志位跟着效果表刷新。官方在 `tick()` 之后、
                // 同步实体之前跑，所以这一刻目标表看到的还是旧值。
                // `LivingEntity.updateDataBeforeSync`: `updateDirtyEffects` refreshes the
                // wandering trader's `isInvisible()` flag from the effect map. Vanilla runs
                // it after `tick()` and before syncing, so the goals still see the old value.
                if !entity.removed {
                    entity.with_mob(|_, mob| {
                        if mob.mob_type == crate::entity::mob::MobType::WanderingTrader {
                            crate::entity::mob::wandering_trader::update_invisibility(mob);
                        }
                    });
                }
            }
            self.finish_entity_row::<STOP>(entity, plan_at(plans, index, id), &mut ticks.carts);
            if STOP && let Some((_, cart, _)) = &ticks.carts.active {
                return Some(cart.activation);
            }
        }
        self.level.end_entity_tick();
        self.sync_entity_listeners();
        self.run_pathfinding_phase();
        // 精确驱动只有一个线程；把分段计数并进全局汇总（正式构建是空操作）。
        #[cfg(test)]
        crate::entity::mob::timing::imp::flush_counters();
        None
    }

    fn finish_entity_row<const STOP: bool>(
        &mut self,
        entity: Entity,
        plan: ThrottlePlan,
        carts: &mut CartPause,
    ) {
        let id = entity.id;
        if entity.removed {
            // 行离表之后事件就没了：先把这一刻攒下的生物事件交给实体表，
            // 同步层 `take_mob_events` 才会把它们发出去。
            // The row leaves the table; hand its pending events to the store
            // first so the sync layer can send them.
            self.level.keep_departed_mob_events(&entity);
            self.eject_passengers_of(&entity);
            self.end_tracking(id);
        } else {
            let has_passengers = has_entity_passengers(&entity);
            self.level.put_entity(entity);
            if has_passengers
                && let Some(vehicle_public) = self.level.entity_public(id)
                && let Some(list) = vehicle_passengers(&vehicle_public)
            {
                self.ride_tick_passengers::<STOP>(id, list.into_iter().enumerate(), plan, carts);
            }
        }
    }

    /// 根载具要在模拟距离内，沿路的每个实体乘客还要在 tick 名单中。
    /// The root must be simulated and every rider along the path must be listed.
    fn riding_path_ticks(&self, id: EntityUid) -> bool {
        let mut uid = id;
        for _ in 0..64 {
            let mut step = None;
            self.level.with_entity_public(uid, &mut |public| {
                step = Some((public.vehicle, public.removed, public.position));
            });
            let Some((vehicle, removed, position)) = step else {
                return true;
            };
            let chunk = ChunkPos::containing(position.x, position.z);
            let Some(parent) = vehicle else {
                return !removed && self.level.chunk_ticks_entities(chunk);
            };
            if uid != id && (removed || !self.passenger_listed(chunk)) {
                return false;
            }
            uid = parent;
        }
        true
    }

    /// 名单里、这一刻却不 tick 的生物只跑 `Mob.checkDespawn`（`ServerLevel.tick` 在
    /// `inEntityTickingRange` 之前调它）。被丢弃的实体当场离表：从载具的乘客表里摘掉、
    /// 留下生物事件、甩下自己的乘客，和 tick 里丢掉自己的实体走同一条路。
    ///
    /// A listed mob that does not tick this time only runs `Mob.checkDespawn`
    /// (`ServerLevel.tick` calls it before `inEntityTickingRange`). A discarded
    /// one leaves the table at once: off its vehicle's passenger list, its mob
    /// events kept, its own passengers ejected, the same way as an entity that
    /// discards itself during its tick.
    fn check_despawn_without_tick(
        &mut self,
        id: EntityUid,
        plan: crate::entity::ctx::ThrottlePlan,
    ) {
        let Some(mut entity) = self.level.take_entity(id) else {
            return;
        };
        {
            let mut ctx = crate::entity::ctx::PreciseCtx::with_plan(self, id, plan);
            crate::entity::mob::living::check_despawn_entity(&mut entity, &mut ctx);
        }
        if !entity.removed {
            self.level.put_entity(entity);
            return;
        }
        if let Some(vehicle) = entity.vehicle {
            self.remove_passenger_from(vehicle, id);
            self.removed_rider_dismount(&entity);
        }
        self.level.keep_departed_mob_events(&entity);
        self.eject_passengers_of(&entity);
        self.end_tracking(id);
    }

    // 能模拟的区块一定已入表，只有模拟距离外才需要再查加载档。
    // Simulated chunks are always listed. Only check loading status outside that set.
    fn passenger_listed(&self, chunk: ChunkPos) -> bool {
        self.level.chunk_ticks_entities(chunk) || self.level.chunk_has_entity_ticking_status(chunk)
    }

    /// `ServerLevel.tickPassenger`：载具这一刻的位置定了以后，按乘客表顺序递归。
    /// 玩家 ID（小于 `FIRST_ENTITY_ID`）不在实体表里，跳过；实体乘客走
    /// `commonTick + rideTick`（清速度、跑自己的 tick、复位落距）再按附着点定位。
    /// 官方在载具被移除或关系已断时当场 `stopRiding`，这里照做。
    ///
    /// `ServerLevel.tickPassenger`: recurse over the passenger list after the
    /// vehicle's position is settled. Player ids are not in the table and are
    /// skipped; entity passengers run `commonTick + rideTick` and then get
    /// positioned at the attachment point.
    fn ride_tick_passengers<const STOP: bool>(
        &mut self,
        vehicle: EntityUid,
        mut list: TickList,
        plan: ThrottlePlan,
        carts: &mut CartPause,
    ) {
        while let Some((index, passenger_id)) = list.next() {
            if passenger_id < crate::entity::FIRST_ENTITY_ID {
                continue;
            }
            let Some(mut passenger) = self.level.take_entity(passenger_id) else {
                continue;
            };
            if passenger.vehicle != Some(vehicle) || passenger.removed {
                // 关系已经断了：官方 `tickPassenger` 在这里调 `stopRiding`，两边的关系
                // 一起摘掉。生物乘客不挪位置。已经离场的乘客不放回表。
                // The link is gone: vanilla `tickPassenger` calls `stopRiding` here and
                // both sides drop it. A removed passenger does not go back in the table.
                let reason = if passenger.removed {
                    RideReason::PassengerRemoved
                } else {
                    RideReason::Other
                };
                self.remove_passenger_from(vehicle, passenger_id);
                self.force_dismount(&mut passenger, reason);
                if passenger.removed {
                    self.depart_taken_entity(&passenger);
                } else {
                    self.level.put_entity(passenger);
                }
                continue;
            }
            // `tickPassenger` 在复位速度和递归之前检查名单。
            // `tickPassenger` checks membership before clearing motion or recursing.
            if !self.passenger_listed(passenger.block_position().chunk()) {
                self.level.put_entity(passenger);
                continue;
            }
            // `Mob.getNavigation` / `getMoveControl` 在骑手控制载具时转给载具：
            // tick 之前把载具的导航/移动控制与按载具尺寸算的快照换进骑手字段。
            // Vanilla `Mob.getNavigation` / `getMoveControl` delegate to the vehicle
            // for a controlling rider: swap the vehicle's state in before the tick.
            let vehicle_snapshot = self.entity(vehicle);
            let borrowing = vehicle_snapshot.as_ref().is_some_and(|snapshot| {
                crate::entity::riding::begin_nav_borrow(&mut passenger, snapshot, self)
            });
            // `Entity.commonTick` 由 `Entity::tick` 内部跑，这里 `rideTick` 只补
            // 「清零速度 + 乘客自己的 tick + 复位落距 + positionRider」。
            passenger.delta = mc_bamboo_core::Vec3::default();
            if carts.logs {
                self.blame_entity(&passenger);
            }
            let mut ctx = crate::entity::ctx::PreciseCtx::with_plan(self, passenger_id, plan);
            let depth = carts.siblings.len();
            if let Some(cart) = passenger.tick_until_command::<STOP>(&mut ctx) {
                self.level.put_entity(passenger);
                carts.active = Some((plan, cart, Some(Seat { vehicle, index })));
            } else {
                passenger.fall_distance = 0.0;
                let world = ctx.into_world();
                // tick 之后把改过的共享导航/移动控制写回载具，恢复骑手自己的两份。
                // After the tick, write the mutated shared state back to the vehicle and
                // restore the rider's own navigation / move control.
                if borrowing
                    && let Some((navigation, mover)) =
                        crate::entity::riding::end_nav_borrow(&mut passenger)
                {
                    let mut shared = Some((navigation, mover));
                    let mut vehicle_look = crate::entity::riding::take_vehicle_look(&mut passenger);
                    world.with_entity_mut(vehicle, &mut |entity| {
                        if let Some((navigation, mover)) = shared.take() {
                            crate::entity::riding::put_borrowed_nav(entity, navigation, mover);
                        }
                        // `RangedBowAttackGoal.tick()` 的 `vehicle.lookAt`：把这一刻转向
                        // 目标的请求落到载具的 `yRot` / `xRot`。
                        if let Some(target_eye) = vehicle_look.take() {
                            crate::entity::riding::apply_vehicle_look(entity, target_eye);
                        }
                    });
                }
                // 乘客自己的 tick 里可能已经 `stopRiding`（受伤死亡等）：官方这时不再
                // 定位，直接结束这一支。在自己的 tick 里离场的乘客（`setRemoved` 当场
                // `stopRiding`）离表，不放回去。
                // The passenger may have stopped riding in its own tick: vanilla does not
                // position it then. One that removed itself (`setRemoved` stops riding at
                // once) leaves the table instead of going back.
                world.finish_passenger::<STOP>(
                    passenger,
                    Seat { vehicle, index },
                    vehicle_snapshot.as_ref(),
                    plan,
                    carts,
                );
            }
            if STOP && carts.active.is_some() {
                if list.len() != 0 {
                    carts.siblings.insert(depth, (vehicle, list));
                }
                return;
            }
        }
    }

    fn finish_passenger<const STOP: bool>(
        &mut self,
        mut passenger: Entity,
        seat: Seat,
        vehicle_snapshot: Option<&Entity>,
        plan: ThrottlePlan,
        carts: &mut CartPause,
    ) {
        if passenger.removed {
            self.depart_taken_entity(&passenger);
            return;
        }
        if passenger.vehicle != Some(seat.vehicle) {
            self.level.put_entity(passenger);
            return;
        }
        // 载具此刻的公开快照：它自己的 tick 已经落地，位置是这一刻末的值。
        let Some(current) = self.level.entity_public(seat.vehicle) else {
            // 载具这一刻被移除了：乘客停在原地，只摘关系。
            self.force_dismount(&mut passenger, RideReason::VehicleRemoved);
            self.level.put_entity(passenger);
            return;
        };
        let passenger_public = passenger.clone().split().public;
        let at = crate::entity::riding::rider_position(
            &current,
            &passenger_public,
            seat.index,
            self.game_time(),
        );
        passenger.position = at;
        // `AbstractBoat.positionRider` 末尾的 `clampRotation`。
        if matches!(current.kind, crate::entity::KindPublic::Boat(_)) {
            crate::entity::boat::clamp_passenger_rotation(&mut passenger, &current);
        }
        // `AbstractSkeleton.rideTick` / `Drowned.rideTick` 结尾：控制载具的骷髅/溺尸
        // 把载具的 `yBodyRot` 抄成自己的，让蜘蛛骑士朝向一致。
        if let Some(vehicle) = vehicle_snapshot {
            crate::entity::riding::sync_rider_body_rotation(&mut passenger, vehicle);
        }
        // 官方的 `checkDespawn` 在 uid 顺序里对每个实体各来一次：乘客的那次排在
        // 它的 `rideTick` 之后，由这里补上（`tick_mob` 对乘客已经跳过）。
        // Vanilla checks despawn once per entity in uid order; a passenger's
        // check comes after its `rideTick`, so it happens here.
        if !passenger.removed {
            let mut check = crate::entity::ctx::PreciseCtx::with_plan(self, passenger.id, plan);
            crate::entity::mob::living::check_despawn_entity(&mut passenger, &mut check);
        }
        // 消失检查当场丢掉的乘客离表，不放回去。
        // A passenger the despawn check discarded leaves the table.
        if passenger.removed {
            self.depart_taken_entity(&passenger);
            return;
        }
        self.finish_entity_row::<STOP>(passenger, plan, carts);
    }

    /// 把乘客从载具的名单里摘掉（官方 `removePassenger` 的一半；另一半是乘客自己的
    /// `vehicle`，由 [`crate::entity::riding::dismount`] 清）。
    ///
    /// Drops a passenger from its vehicle's list; the passenger's own `vehicle`
    /// link is cleared by [`crate::entity::riding::dismount`].
    pub(crate) fn remove_passenger_from(&mut self, vehicle: EntityUid, passenger: EntityUid) {
        self.level.with_entity_mut(vehicle, &mut |entity| {
            entity.passengers.remove_uid(passenger)
        });
    }

    /// `setRemoved` / `ejectPassengers`：载具离场时把仍在表里的实体乘客摘掉，
    /// 各给 60 刻冷却；生物乘客停在原地（官方只有玩家会重新落位）。
    ///
    /// `setRemoved` / `ejectPassengers`: drop entity passengers when their vehicle
    /// leaves and give each a 60-tick cooldown; mob passengers stay put (only
    /// players get a dismount location in vanilla).
    pub(crate) fn eject_passengers_of(&mut self, vehicle: &crate::entity::Entity) {
        let Some(list) = entity_passengers(vehicle) else {
            return;
        };
        // 自己 tick 里死掉 / 被丢弃的载具：效果在 `LivingEntity.remove` 里已经清空。
        // A vehicle that died or was discarded in its own tick: `LivingEntity.remove` already
        // cleared its effects.
        if vehicle.removed && list.iter().any(|&uid| uid < crate::entity::FIRST_ENTITY_ID) {
            self.level.entities_table_mut().note_departed_vehicle(
                vehicle.id,
                crate::entity::DepartedVehicle {
                    y: vehicle.position.y,
                    effects: Vec::new(),
                    passengers: list.clone(),
                },
            );
        }
        self.eject_passenger_ids(
            &list,
            if vehicle.removed {
                RideReason::VehicleRemoved
            } else {
                RideReason::Other
            },
        );
        self.dismount_events(&list, vehicle.position, vehicle.removed);
    }

    /// `Entity.removeVehicle`：每个下车的乘客按乘客表顺序从自己发 `ENTITY_DISMOUNT`，坐标是
    /// 载具的。玩家乘客由游戏层稍后 `stop_riding`，载具还在时那边自己发；载具已经被移除
    /// （`vehicle_gone`）时那边找不到载具坐标，在这里发。
    ///
    /// `Entity.removeVehicle`: each passenger getting off posts `ENTITY_DISMOUNT` from itself
    /// at the vehicle's position, in passenger order. Player passengers are stopped later by
    /// the game layer, which posts the event itself while the vehicle exists; once the vehicle
    /// is removed (`vehicle_gone`) it has no position left there, so the event is posted here.
    pub(crate) fn dismount_events(
        &mut self,
        passengers: &[EntityUid],
        vehicle_position: Vec3,
        vehicle_gone: bool,
    ) {
        for &passenger in passengers {
            if passenger < crate::entity::FIRST_ENTITY_ID && !vehicle_gone {
                continue;
            }
            self.game_event_with_entity(
                crate::game_event::GameEvent::EntityDismount,
                vehicle_position,
                Some(passenger),
                None,
            );
        }
    }

    fn force_dismount(&self, passenger: &mut Entity, reason: RideReason) {
        if let Some(vehicle) = passenger.vehicle {
            self.level.entity_hooks().rejects_ride(
                || Subject::of(passenger, passenger.kind.entity_type()),
                passenger.id,
                vehicle,
                false,
                reason,
            );
        }
        crate::entity::riding::dismount(passenger, None);
    }

    /// `Entity.ejectPassengers` / `setRemoved` 的 `stopRiding` 那一半：名单上的直接乘客各自
    /// 下车（60 刻冷却）；它们自己身上的乘客不动。玩家乘客交给游戏层。
    ///
    /// The `stopRiding` half of `Entity.ejectPassengers` / `setRemoved`: each direct
    /// passenger on the list gets off (60-tick cooldown); their own passengers stay on them.
    /// Player passengers are left to the game layer.
    pub(crate) fn eject_passenger_ids(&mut self, list: &[EntityUid], reason: RideReason) {
        for &passenger_id in list {
            if passenger_id < crate::entity::FIRST_ENTITY_ID {
                // 玩家乘客由游戏层按官方 `getDismountLocationForPassenger` 落位；
                // 这一刻只在方块层记下关系已断，不碰玩家表。
                self.level
                    .entities_table_mut()
                    .enqueue_ejected_player(passenger_id);
                continue;
            }
            let Some(mut passenger) = self.level.take_entity(passenger_id) else {
                continue;
            };
            self.force_dismount(&mut passenger, reason);
            if passenger.removed {
                self.depart_taken_entity(&passenger);
            } else {
                // `Entity.ejectPassengers` / `setRemoved` 只让直接乘客 `stopRiding`：乘客自己
                // 身上的乘客还骑着它，不连带下车。
                // `Entity.ejectPassengers` / `setRemoved` only stop the direct passengers;
                // whoever rides a passenger stays on it.
                self.level.put_entity(passenger);
            }
        }
    }

    /// 和 [`World::tick_entities`] 同一套顺序，但把这一拍 tick 过的实体留下。
    ///
    /// 已经 `discard` 的也在里面，后面是这一拍新生成、还没 tick 的。实体物理对照要拿落地后的位置。
    ///
    /// Same order as [`World::tick_entities`], but the entities ticked this step are kept.
    /// Discarded ones stay in the list; entities spawned this step and not yet ticked follow them.
    /// The physics comparison needs the position after landing.
    pub fn tick_entities_kept(&mut self) -> Vec<crate::entity::Entity> {
        self.level.begin_entity_tick();
        self.level.begin_path_tick();
        // 开关打开时和 `tick_entities` 用同一份降频计划；缺省关时是空表。
        let plans = self.throttle_plans();
        let mut after = Vec::new();
        // 被别的实体当场丢掉的实体已经离表，从离场日志里按离场那一刻的样子拿回来。
        // Entities another one discarded have left the table; the departure log
        // gives them back as they were when they left.
        self.level.entities_table_mut().log_departures(true);
        for (index, id) in self.level.entity_uids().into_iter().enumerate() {
            let Some(mut entity) = self.level.take_entity(id) else {
                // 合并把对方丢掉之后，对方这一拍还在快照里，但是不再 tick。
                // After a merge discards the other item, it stays in this tick's
                // snapshot and does not tick.
                if let Some(departed) = self.level.entities_table_mut().take_logged_departure(id) {
                    after.push(departed);
                }
                continue;
            };
            // 和 `tick_entities` 一样跳过不在实体 tick 范围的区块。
            let ticks = !entity.removed
                && self.level.chunk_ticks_entities(ChunkPos::containing(
                    entity.position.x,
                    entity.position.z,
                ));
            if ticks {
                let plan = plans
                    .get(index)
                    .copied()
                    .unwrap_or(crate::entity::ctx::ThrottlePlan::FULL);
                let mut ctx = crate::entity::ctx::PreciseCtx::with_plan(self, id, plan);
                entity.tick(&mut ctx);
            }
            after.push(entity.clone());
            if !entity.removed {
                self.level.put_entity(entity);
            }
        }
        self.level.end_entity_tick();
        self.run_pathfinding_phase();
        let mut departed = self.level.entities_table_mut().log_departures(false);
        // 轮到之后才被别的实体丢掉的（uid 更小、先 tick 过的被后面的并掉），快照里换成
        // 它离场那一刻的样子，和官方这一拍结束时看到的一样。
        // One discarded by another entity after its own turn (a smaller uid merged away
        // by a later one) shows as it was when it left, as vanilla sees it at the end
        // of the tick.
        if !departed.is_empty() {
            for entry in &mut after {
                if let Some(at) = departed.iter().position(|gone| gone.id == entry.id) {
                    *entry = departed.swap_remove(at);
                }
            }
        }
        // 轮到之后又被后面的实体改过的（爆炸推开、伤到），还在表里的换成刻末的样子：
        // 官方快照存的是实体本身，写出来的是这一拍结束时的状态。
        // One changed by a later entity after its own turn (pushed or hurt by a blast) and
        // still listed shows its end-of-tick state: vanilla's snapshot holds the entity
        // itself and writes it as it is when the tick ends.
        for entry in &mut after {
            if !entry.removed
                && let Some(now) = self.level.entities_table().get(entry.id)
            {
                *entry = now;
            }
        }
        // 表里还在、这一拍没 tick 过的（新生成的）按 uid 升序接在后面：只克隆这几行，
        // 不再把整张表克隆一遍再逐个和 `after` 比。这一拍生成、又在这一拍离场的也在里面。
        // The rows still in the table that did not tick this step (new spawns) follow in
        // uid order: clone just those rows instead of the whole table, and look the
        // ticked ids up in a set instead of scanning `after` for each row. Entities
        // spawned and gone within this step are among them.
        let ticked: std::collections::HashSet<EntityUid> =
            after.iter().map(|entity| entity.id).collect();
        let table = self.level.entities_table();
        let mut spawned: Vec<_> = table
            .iter_public()
            .filter(|public| !ticked.contains(&public.uid))
            .filter_map(|public| table.get(public.uid))
            .chain(
                departed
                    .into_iter()
                    .filter(|entity| !ticked.contains(&entity.id)),
            )
            .collect();
        spawned.sort_by_key(|entity| entity.id);
        after.extend(spawned);
        after
    }

    /// 只 tick 一个实体并把它的最后状态交给调用方（连已消失的也一样）。
    /// oracle 的假世界用它对齐「只 tick 目标实体」的场景；实体消失后不再放回表。
    ///
    /// Ticks one entity and hands its final state (including a removed one) back
    /// to the caller. Oracle fake worlds use it for scenes that tick only the
    /// subject entity.
    pub fn tick_one_entity_kept(&mut self, id: i32) -> Option<crate::entity::Entity> {
        let mut entity = self.level.take_entity(id)?;
        if !entity.removed {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(self, id);
            entity.tick(&mut ctx);
        }
        if !entity.removed {
            self.level.put_entity(entity.clone());
        }
        Some(entity)
    }

    /// 还在世界里的实体。已经 `discard` 的不在里面。
    ///
    /// 整张实体表逐行克隆，只给测试和对拍用。游戏逻辑按范围、类型或 UUID 去查
    /// （[`crate::entity::EntityStore::for_each_row_by_home_section`]、
    /// [`crate::level::LevelEntities::for_each_entity_of_types_in`]、
    /// [`crate::entity::EntityStore::uid_by_uuid`]），只借读用得到的那几行。
    ///
    /// Entities still in the world. Discarded ones are absent.
    ///
    /// Clones the whole entity table row by row; for tests and oracles only. Game logic
    /// queries by area, type or UUID and borrows just the rows it needs.
    pub fn live_entities(&self) -> Vec<crate::entity::Entity> {
        self.level.live_entities()
    }

    /// `CollisionGetter.getBlockCollisions`：和 `box_` 碰上的方块的碰撞形状，按 `Cursor3D` 的顺序。
    ///
    /// 返回的形状已经是世界坐标。顺序有影响：官方在运动被完全挡住后就不再往后看。
    ///
    /// `CollisionGetter.getBlockCollisions`: collision shapes that meet `box_`, in `Cursor3D` order.
    ///
    /// The shapes are in world coordinates. Order matters: vanilla stops looking once movement is fully blocked.
    pub(crate) fn block_collisions(
        &self,
        box_: shape::Aabb,
        context: CollisionContext,
    ) -> Vec<(BlockPos, Vec<shape::Aabb>)> {
        let mut collisions = Vec::new();
        self.visit_collisions(box_, context, &mut |pos, boxes| {
            collisions.push((pos, boxes.into_owned()));
        });
        collisions
    }

    pub(crate) fn visit_collisions(
        &self,
        bounds: shape::Aabb,
        context: CollisionContext,
        visit: &mut dyn FnMut(BlockPos, Cow<'_, [shape::Aabb]>),
    ) {
        self.with_block_reader(&mut |block_at| {
            visit_block_collisions_impl(
                bounds,
                context,
                CollisionBlocks {
                    block_at,
                    piston_at: |pos| self.moving_piston_shape(pos),
                    shulker_at: |pos| self.shulker_box_shape(pos),
                },
                |_, _, _| true,
                mc_bamboo_data::collision_shape_kind,
                |min, max| self.partition_enabled || self.level.needs_collision_margin(min, max),
                visit,
            );
        });
    }

    /// `MovingPistonBlock.getCollisionShape`：这一格有移动中的活塞方块实体时用它算出的
    /// 形状。正在推动实体时，用取出前的底座和这次推动的方向。
    pub(crate) fn moving_piston_shape(&self, pos: BlockPos) -> Option<Vec<shape::Aabb>> {
        let piston = self.block_entity::<PistonMoving>(pos);
        match self.push_source {
            Some(source) => source.piston_shape(pos, piston),
            None => piston.map(PistonMoving::collision_shape),
        }
    }

    /// `ShulkerBoxBlock.getShape`：有潜影盒实体时按它的开盖进度算，没有时是整格。
    pub(crate) fn shulker_box_shape(&self, pos: BlockPos) -> Option<shape::Aabb> {
        let state = self.block_state(pos);
        self.block_entity::<ShulkerBoxEntity>(pos)
            .map(|entity| entity.bounding_box(state))
    }

    /// `CollisionGetter.findSupportingBlock`：脚下这一片里离实体中心最近的方块。
    ///
    /// 距离一样时取坐标大的那个，`Vec3i.compareTo` 先比 y 再比 z 最后比 x。
    pub fn find_supporting_block(
        &self,
        position: Vec3,
        box_: shape::Aabb,
        context: CollisionContext,
    ) -> Option<BlockPos> {
        select_support(position, |visit| {
            self.visit_collisions(box_, context, &mut |pos, _| visit(pos));
        })
    }

    /// `ClipContext.Block.FALLDAMAGE_RESETTING` 加 `ClipContext.Fluid.WATER` 的射线。
    ///
    /// 只用它判断碰没碰到，落到哪一格不要。
    pub(crate) fn clip_fall_damage_resetting(&self, from: Vec3, to: Vec3) -> bool {
        const FULL: [shape::Aabb; 1] = [shape::Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)];
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let block_hit =
                if state.is_tagged(mc_bamboo_data::tags::block_tags::FALL_DAMAGE_RESETTING) {
                    shape::clip(&FULL, from, to, pos)
                } else {
                    None
                };
            let fluid = state.fluid();
            let fluid_hit = if fluid.is_water() && !fluid.is_empty() {
                let bounds =
                    shape::Aabb::new(0.0, 0.0, 0.0, 1.0, f64::from(fluid.own_height()), 1.0);
                shape::clip(&[bounds], from, to, pos)
            } else {
                None
            };
            let distance = |hit: Option<BlockHit>| {
                hit.map_or(f64::MAX, |hit| from.distance_to_sqr(hit.location))
            };
            if distance(block_hit) <= distance(fluid_hit) {
                block_hit.map(|_| ())
            } else {
                fluid_hit.map(|_| ())
            }
        })
        .is_some()
    }

    /// `BlockGetter.clip`：从 `from` 到 `to` 的视线碰到的第一个方块或者流体，什么也没碰到时是 `None`。
    ///
    /// 方块的上下文是 `ClipContext.Block.OUTLINE`，选中框要看玩家主手拿着什么，所以要传 `main_hand`。
    pub(crate) fn clip(
        &self,
        from: Vec3,
        to: Vec3,
        fluid: ClipFluid,
        main_hand: i32,
    ) -> Option<BlockHit> {
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let outline = outline_seen_holding(state, pos, main_hand);
            self.clip_one_block(pos, from, to, &outline, state, fluid)
        })
    }

    /// 插件的射线：碰撞形状或选中框，要不要算流体。
    /// A plugin's ray over collision or outline shapes, optionally counting fluids.
    pub fn clip_ray(&self, from: Vec3, to: Vec3, outline: bool, fluids: bool) -> Option<BlockHit> {
        let fluid = if fluids {
            ClipFluid::Any
        } else {
            ClipFluid::None
        };
        if outline {
            return self.clip(from, to, fluid, mc_bamboo_data::items::AIR);
        }
        let context = CollisionContext::Empty;
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let boxes = shape::block_collision_boxes(
                state,
                pos,
                context,
                self.moving_piston_shape(pos).as_deref(),
                self.shulker_box_shape(pos),
            );
            self.clip_one_block(pos, from, to, &boxes, state, fluid)
        })
    }

    /// 这个盒子碰不到方块。 / Whether the box touches no block.
    pub fn is_free_of_blocks(&self, bounds: shape::Aabb) -> bool {
        self.block_collisions(bounds, CollisionContext::Empty)
            .is_empty()
    }

    /// `Item.getPlayerPOVHitResult(..., ClipContext.Fluid.NONE)`：`OUTLINE` 轮廓射线，忽略流体。
    ///
    /// `Item.getPlayerPOVHitResult(..., ClipContext.Fluid.NONE)`: outline raycast ignoring fluids.
    pub fn clip_outline(&self, from: Vec3, to: Vec3, main_hand: i32) -> Option<BlockHit> {
        self.clip(from, to, ClipFluid::None, main_hand)
    }

    /// `ClipContext.Block.COLLIDER` 加 `Fluid.NONE`。爆炸的遮挡采样用它。
    ///
    /// `ClipContext.Block.COLLIDER` with `Fluid.NONE`. Explosion exposure samples use it.
    pub(crate) fn clip_collider(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        let mut hit = None;
        self.with_block_reader(&mut |read| {
            hit = traverse_blocks(from, to, |pos| {
                self.clip_collider_at(pos, read(pos), from, to, context)
            });
        });
        hit
    }

    /// [`Self::clip_collider`] 的一格，`state` 是这一格的方块。
    ///
    /// One cell of [`Self::clip_collider`] whose block is `state`.
    pub(crate) fn clip_collider_at(
        &self,
        pos: BlockPos,
        state: BlockState,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        clip_collider_cell(
            (pos, state),
            from,
            to,
            context,
            || self.moving_piston_shape(pos),
            || self.shulker_box_shape(pos),
        )
    }

    /// `ClipContext.Block.COLLIDER` 加 `Fluid.SOURCE_ONLY` 的射线，混凝土粉末掉进水里时用。
    pub(crate) fn clip_collider_source_water(
        &self,
        from: Vec3,
        to: Vec3,
        context: CollisionContext,
    ) -> Option<BlockHit> {
        traverse_blocks(from, to, |pos| {
            let state = self.block_state(pos);
            let piston = state
                .is(blocks::MOVING_PISTON)
                .then(|| self.moving_piston_shape(pos))
                .flatten();
            let collider = shape::block_collision_boxes(
                state,
                pos,
                context,
                piston.as_deref(),
                self.shulker_box_shape(pos),
            );
            self.clip_one_block(pos, from, to, &collider, state, ClipFluid::SourceOnly)
        })
    }

    fn clip_one_block(
        &self,
        pos: BlockPos,
        from: Vec3,
        to: Vec3,
        boxes: &[shape::Aabb],
        state: BlockState,
        fluid: ClipFluid,
    ) -> Option<BlockHit> {
        let block_hit = clip_with_interaction_override(boxes, state, from, to, pos);
        let fluid_hit = match fluid {
            ClipFluid::SourceOnly => clip_source(state.fluid(), pos, from, to),
            ClipFluid::Any => clip_any(state.fluid(), pos, from, to),
            ClipFluid::None => None,
        };
        let distance =
            |hit: &Option<BlockHit>| hit.map_or(f64::MAX, |hit| from.distance_to_sqr(hit.location));
        if distance(&block_hit) <= distance(&fluid_hit) {
            block_hit
        } else {
            fluid_hit
        }
    }
}

/// `CollisionGetter.findSupportingBlock` 的挑选：碰撞到的方块里离实体位置最近的那个，
/// 距离一样时取 `Vec3i.compareTo` 更大的。
///
/// The choice in `CollisionGetter.findSupportingBlock`: the colliding block nearest the
/// entity position; on a tie the larger one by `Vec3i.compareTo`.
pub(crate) fn nearest_supporting(
    position: Vec3,
    collisions: Vec<(BlockPos, Vec<shape::Aabb>)>,
) -> Option<BlockPos> {
    select_support(position, |visit| {
        for (pos, _) in collisions {
            visit(pos);
        }
    })
}

/// 支撑方块按距离和坐标选取，和碰撞盒是否已收集无关。
///
/// Pick by distance and position for both collected and streamed contacts.
pub(crate) fn select_support(
    position: Vec3,
    scan: impl FnOnce(&mut dyn FnMut(BlockPos)),
) -> Option<BlockPos> {
    let mut main = None;
    let mut main_distance = f64::MAX;
    scan(&mut |pos| {
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let distance = position.distance_to_sqr(center);
        let larger = main.is_none_or(|main: BlockPos| compare_positions(main, pos).is_lt());
        if distance < main_distance || distance == main_distance && larger {
            main = Some(pos);
            main_distance = distance;
        }
    });
    main
}

/// `Vec3i.compareTo`：先比 y，再比 z，最后比 x。
fn compare_positions(first: BlockPos, second: BlockPos) -> std::cmp::Ordering {
    (first.y, first.z, first.x).cmp(&(second.y, second.z, second.x))
}

/// 方块的底心，官方生成实体的位置：`pos.getX() + 0.5, pos.getY(), pos.getZ() + 0.5`。
fn block_center_bottom(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    )
}

/// `PrimedTnt.getRandomShortFuse`。
///
/// `PrimedTnt.getRandomShortFuse`.
fn short_fuse(fuse: i32, random: &crate::random::LegacyRandom) -> i32 {
    random.next_int((fuse / 4).max(1)) + fuse / 8
}

/// `EntityCollisionContext` 下的选中框：主手拿着光源方块或者脚手架时，它们的选中框是整格。
fn outline_seen_holding(state: BlockState, pos: BlockPos, main_hand: i32) -> shape::Boxes {
    let held_is_own_item =
        main_hand != mc_bamboo_data::items::AIR && main_hand == state.block().item;
    if held_is_own_item && (state.is(blocks::LIGHT) || state.is(blocks::SCAFFOLDING)) {
        let full = shape::Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        return std::borrow::Cow::Owned(vec![full]);
    }
    shape::outline_boxes(state, pos)
}

/// `ClipContext.Block.COLLIDER` 的射线经过的一格。
///
/// 空形状和整格形状在哪种上下文里都一样，也不看方块实体，当场就有答案；射线走过的格子
/// 绝大多数是这两种。`piston` 和 `shulker` 只在这一格真是移动活塞、潜影盒时才调用。
///
/// One cell of a `ClipContext.Block.COLLIDER` ray. Empty and full-cube shapes
/// are the same in every context and need no block entity, and they are nearly
/// every cell a ray meets. `piston` and `shulker` are only called for an
/// actual moving piston or shulker box.
pub(crate) fn clip_collider_cell(
    (pos, state): (BlockPos, BlockState),
    from: Vec3,
    to: Vec3,
    context: CollisionContext,
    piston: impl FnOnce() -> Option<Vec<shape::Aabb>>,
    shulker: impl FnOnce() -> Option<shape::Aabb>,
) -> Option<BlockHit> {
    match mc_bamboo_data::collision_shape_kind(state.0) {
        CollisionShapeKind::Empty => return None,
        CollisionShapeKind::FullBlock => {
            const FULL: [shape::Aabb; 1] = [shape::Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)];
            return clip_with_interaction_override(&FULL, state, from, to, pos);
        }
        CollisionShapeKind::SingleBox | CollisionShapeKind::Other => {}
    }
    let piston = state.is(blocks::MOVING_PISTON).then(piston).flatten();
    let shulker = state
        .is_a(BlockAncestor::ShulkerBoxBlock)
        .then(shulker)
        .flatten();
    let collider = shape::block_collision_boxes(state, pos, context, piston.as_deref(), shulker);
    clip_with_interaction_override(&collider, state, from, to, pos)
}

/// `BlockGetter.clipWithInteractionOverride`：交互形状碰得更早时，用它的面。
fn clip_with_interaction_override(
    outline: &[shape::Aabb],
    state: BlockState,
    from: Vec3,
    to: Vec3,
    pos: BlockPos,
) -> Option<BlockHit> {
    let hit = shape::clip(outline, from, to, pos)?;
    let interaction = shape::clip(&shape::interaction_boxes(state), from, to, pos);
    match interaction {
        Some(closer)
            if from.distance_to_sqr(closer.location) < from.distance_to_sqr(hit.location) =>
        {
            Some(BlockHit {
                face: closer.face,
                ..hit
            })
        }
        _ => Some(hit),
    }
}

/// `ClipContext.Fluid.SOURCE_ONLY` 的流体形状。
///
/// 官方 `FlowingFluid.getShape` 按流体状态缓存，高度是进程里第一次调用时那个位置算出来的，
/// 和后来的位置无关。这里固定用流体自己的高度，也就是上面没有同种流体时的高度，oracle 用同样的位置预热了缓存。
fn clip_source(fluid: FluidState, pos: BlockPos, from: Vec3, to: Vec3) -> Option<BlockHit> {
    if !fluid.is_source() {
        return None;
    }
    let bounds = shape::Aabb::new(0.0, 0.0, 0.0, 1.0, f64::from(fluid.own_height()), 1.0);
    shape::clip(&[bounds], from, to, pos)
}

/// `ClipContext.Fluid.ANY`：任何非空流体都算命中，高度用流体自己的 `own_height`。
///
/// `ClipContext.Fluid.ANY`: any non-empty fluid hits, at the fluid's own height.
pub(crate) fn clip_any(fluid: FluidState, pos: BlockPos, from: Vec3, to: Vec3) -> Option<BlockHit> {
    if fluid.is_empty() {
        return None;
    }
    let bounds = shape::Aabb::new(0.0, 0.0, 0.0, 1.0, f64::from(fluid.own_height()), 1.0);
    shape::clip(&[bounds], from, to, pos)
}

/// `BlockGetter.traverseBlocks` 的未命中结果，类型是 `MISS` 的 `BlockHitResult`。
pub(crate) fn miss(from: Vec3, to: Vec3) -> BlockHit {
    let delta = from.subtract(to);
    BlockHit {
        pos: BlockPos::containing(to),
        face: Direction::nearest_to(delta.x, delta.y, delta.z),
        location: to,
        inside: false,
    }
}

/// `BlockGetter.traverseBlocks`：沿着线段依次访问经过的方块，`visit` 返回结果时停下。
pub fn traverse_blocks<T>(
    from: Vec3,
    to: Vec3,
    mut visit: impl FnMut(BlockPos) -> Option<T>,
) -> Option<T> {
    use mc_bamboo_core::mth::{floor, frac, lerp, sign};

    if from == to {
        return None;
    }
    // 把线段两头各拉长一点点，线段刚好停在方块表面时也能算穿过。
    const EXTEND: f64 = -1.0e-7;
    let end = Vec3::new(
        lerp(EXTEND, to.x, from.x),
        lerp(EXTEND, to.y, from.y),
        lerp(EXTEND, to.z, from.z),
    );
    let start = Vec3::new(
        lerp(EXTEND, from.x, to.x),
        lerp(EXTEND, from.y, to.y),
        lerp(EXTEND, from.z, to.z),
    );
    let mut pos = BlockPos::new(floor(start.x), floor(start.y), floor(start.z));
    if let Some(result) = visit(pos) {
        return Some(result);
    }

    let delta = end.subtract(start);
    let (sign_x, sign_y, sign_z) = (sign(delta.x), sign(delta.y), sign(delta.z));
    let step_of = |axis_sign: i32, axis_delta: f64| {
        if axis_sign == 0 {
            f64::MAX
        } else {
            f64::from(axis_sign) / axis_delta
        }
    };
    let (t_delta_x, t_delta_y, t_delta_z) = (
        step_of(sign_x, delta.x),
        step_of(sign_y, delta.y),
        step_of(sign_z, delta.z),
    );
    let first_t = |axis_sign: i32, t_delta: f64, value: f64| {
        t_delta
            * if axis_sign > 0 {
                1.0 - frac(value)
            } else {
                frac(value)
            }
    };
    let mut t_x = first_t(sign_x, t_delta_x, start.x);
    let mut t_y = first_t(sign_y, t_delta_y, start.y);
    let mut t_z = first_t(sign_z, t_delta_z, start.z);

    while t_x <= 1.0 || t_y <= 1.0 || t_z <= 1.0 {
        if t_x < t_y {
            if t_x < t_z {
                pos.x += sign_x;
                t_x += t_delta_x;
            } else {
                pos.z += sign_z;
                t_z += t_delta_z;
            }
        } else if t_y < t_z {
            pos.y += sign_y;
            t_y += t_delta_y;
        } else {
            pos.z += sign_z;
            t_z += t_delta_z;
        }
        if let Some(result) = visit(pos) {
            return Some(result);
        }
    }
    None
}

/// 公开快照里的乘客名单（只有生物载具会有人骑）。
///
/// The passenger list in a public snapshot (only mob vehicles can be ridden).
fn vehicle_passengers(vehicle: &EntityPublic) -> Option<Vec<EntityUid>> {
    (!vehicle.passengers.is_empty()).then(|| vehicle.passengers.to_vec())
}

/// 实体是否载着乘客（零分配检查，用于跳过 `ride_tick_passengers`）。
///
/// Whether the entity currently carries any passengers (zero-allocation check
/// to skip `ride_tick_passengers`).
fn has_entity_passengers(vehicle: &Entity) -> bool {
    !vehicle.passengers.is_empty()
}

/// `Entity.dampensVibrations`，按完整实体算（来源已经离表、查不到公开数据时用）：监守者，
/// 或者物品是 `dampens_vibrations` 标签里的掉落物。和 [`World::game_event_with_entity`]
/// 查表时的判断一样。
///
/// `Entity.dampensVibrations` from a full entity, for a source that has already left the
/// table: a warden, or an item entity whose stack is tagged `dampens_vibrations`. The same
/// test [`World::game_event_with_entity`] makes from the table.
fn dampens_vibrations(entity: &Entity) -> bool {
    match &entity.kind {
        crate::entity::EntityKind::Mob(mob) => mob.mob_type == crate::entity::mob::MobType::Warden,
        crate::entity::EntityKind::Item(item) => crate::state::item_is_tagged(
            item.stack.item,
            mc_bamboo_data::tags::item_tags::DAMPENS_VIBRATIONS,
        ),
        _ => false,
    }
}

/// 完整实体里的乘客名单，给载具离场时摘人用。
///
/// The passenger list in a full entity, used when a vehicle leaves.
fn entity_passengers(vehicle: &Entity) -> Option<Vec<EntityUid>> {
    (!vehicle.passengers.is_empty()).then(|| vehicle.passengers.to_vec())
}

/// 按 uid 升序的降频计划里取根实体的那一份；乘客跟根实体用同一档。
///
/// The root's plan from the uid-ordered throttle plans; passengers reuse it.
fn plan_at(
    plans: &[crate::entity::ctx::ThrottlePlan],
    index: usize,
    _uid: EntityUid,
) -> crate::entity::ctx::ThrottlePlan {
    plans
        .get(index)
        .copied()
        .unwrap_or(crate::entity::ctx::ThrottlePlan::FULL)
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use mc_bamboo_core::Aabb;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::{
        block_entity::BlockEntity,
        state::HORIZONTAL_FACING,
        testing::{TestLevel, break_block},
    };

    /// 打醒睡着的玩家：离床前就攒下的事件先投递，续算伤害的事件排在后面。
    ///
    /// Waking a sleeper: events queued before the bed exit are delivered first, the
    /// resumed hit's events after them.
    #[test]
    fn a_waking_hit_delivers_the_events_queued_before_the_bed_exit_first() {
        use crate::{
            game_event::{GameEvent, dispatch::EventContext},
            level::{AcceptedHit, PendingGameEvent, PlayerHit},
        };
        let mut level = TestLevel::new();
        level.enable_game_event_log();
        let mut ticks = BlockTicks::new();
        let before = PendingGameEvent {
            event: GameEvent::ItemInteractFinish,
            position: Vec3::new(0.5, 64.0, 0.5),
            context: EventContext::default(),
        };
        let after = PendingGameEvent {
            event: GameEvent::EntityDamage,
            ..before
        };
        {
            let mut world = World::new(&mut level, &mut ticks);
            let hit = PlayerHit::Wake {
                bed: BlockPos::new(0, 64, 0),
                yaw: 0.0,
                accepted: AcceptedHit {
                    raw: 3.0,
                    dealt: 3.0,
                    previous_fire: None,
                },
                game_events: vec![before],
            };
            let (hurt, _) = world.resolve_player_hit(1, hit, |_, _, _| crate::PlayerHurtNow {
                hurt: true,
                game_events: vec![after],
                ..crate::PlayerHurtNow::default()
            });
            assert!(hurt);
        }
        let events: Vec<_> = level
            .take_game_event_log()
            .into_iter()
            .map(|(event, _, _)| event)
            .collect();
        assert_eq!(
            events,
            [GameEvent::ItemInteractFinish, GameEvent::EntityDamage]
        );
    }

    /// `CollectingNeighborUpdater.addAndRun` 的链长上限：放红石块点亮旁边的红石灯要一次邻居
    /// 更新。上限 0 时第一条就被跳过，灯不亮；负数不限，和默认一样亮。
    ///
    /// The chain limit of `CollectingNeighborUpdater.addAndRun`: placing a redstone block
    /// lights the lamp beside it through one neighbor update. A limit of 0 skips the very
    /// first one and the lamp stays off; a negative limit is unlimited and lights it like the
    /// default.
    #[test]
    fn the_neighbor_update_limit_comes_from_the_level() {
        for (limit, lit) in [(MAX_CHAINED_NEIGHBOR_UPDATES, true), (0, false), (-1, true)] {
            let mut level = TestLevel::new();
            level.max_chained_neighbor_updates = limit;
            let lamp = BlockPos::new(1, 64, 0);
            level.set(lamp, BlockState(blocks::REDSTONE_LAMP));
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block_and_update(
                    BlockPos::new(0, 64, 0),
                    BlockState(blocks::REDSTONE_BLOCK),
                );
            }
            assert_eq!(
                level.block_state(lamp).get(crate::state::LIT),
                lit,
                "limit {limit}"
            );
        }
    }

    /// 数自己被 tick 了几次的测试方块实体，用来验证冻结时留在表里、顺序不变。
    struct Counter {
        pos: BlockPos,
        ticks: i32,
    }

    impl Counter {
        fn boxed(pos: BlockPos) -> Box<dyn BlockEntity> {
            Box::new(Self { pos, ticks: 0 })
        }
    }

    impl BlockEntity for Counter {
        fn pos(&self) -> BlockPos {
            self.pos
        }

        fn tick(&mut self, _world: &mut World) {
            self.ticks += 1;
        }

        fn as_any(&self) -> &dyn Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }

        // 测试用的计数器没有要存盘的内容。
        fn write_additional(
            &self,
        ) -> Result<Vec<(String, mc_bamboo_nbt::Tag)>, crate::archive::Error> {
            Ok(Vec::new())
        }
    }

    const CENTER: BlockPos = BlockPos::new(0, 64, 0);

    fn wall_torch_on(side: Direction) -> BlockState {
        BlockState(blocks::WALL_TORCH).with(HORIZONTAL_FACING, side)
    }

    fn with_world<T>(level: &mut TestLevel, run: impl FnOnce(&mut World) -> T) -> T {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        run(&mut world)
    }

    #[test]
    fn a_spear_forces_the_mob_off_its_vehicle() {
        use crate::entity::hooks::{BlockHooks, EntityEvent, EntityHooks, RIDE};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct Listener(AtomicUsize);
        impl BlockHooks for Listener {
            fn entity_event(&self, _: Subject, event: EntityEvent<'_>) -> bool {
                assert!(matches!(
                    event,
                    EntityEvent::Ride(_, _, false, RideReason::Other)
                ));
                self.0.fetch_add(1, Ordering::Relaxed);
                true
            }
        }

        let mut level = TestLevel::new();
        let listener = Arc::new(Listener(AtomicUsize::new(0)));
        with_world(&mut level, |world| {
            let vehicle = world.spawn_entity(Entity::cow(Vec3::default()));
            let mut rider = Entity::cow(Vec3::default());
            rider.vehicle = Some(vehicle);
            let rider = world.spawn_entity(rider);
            world.with_entity_mut(vehicle, &mut |v| {
                crate::entity::riding::add_passenger(&mut v.passengers, rider, false);
            });
            world.level.entities_table_mut().hooks = EntityHooks::new(RIDE, listener.clone());
            world.spear_dismount(rider, false);
            assert_eq!(world.level.entity_public(rider).unwrap().vehicle, None);
            assert!(
                world
                    .level
                    .entity_public(vehicle)
                    .unwrap()
                    .passengers
                    .is_empty()
            );
            assert_eq!(listener.0.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn spear_contact_damages_and_breaks_vehicles() {
        use crate::entity::{
            EntityKind,
            minecart::MinecartKind,
            mob::{DamageKind, DamageSource},
        };
        let mut level = TestLevel::new();
        with_world(&mut level, |world| {
            let at = Vec3::new(0.5, 64.0, 0.5);
            let source = DamageSource::environment(DamageKind::Spear).with_non_player_cause(true);
            for vehicle in [
                Entity::boat(mc_bamboo_data::registries::entity_type::OAK_BOAT, at),
                Entity::minecart(MinecartKind::Rideable, at),
            ] {
                let uid = world.spawn_entity(vehicle);
                assert!(world.hurt_spear_nonliving(uid, source, 4.0));
                let hit = world.entity(uid).expect("载具仍在");
                let (damage, time) = match hit.kind {
                    EntityKind::Boat(boat) => (boat.damage, boat.hurt_time),
                    EntityKind::Minecart(cart) => (cart.damage, cart.hurt_time),
                    _ => unreachable!(),
                };
                assert_eq!((damage, time), (40.0, 10));
                assert!(world.hurt_spear_nonliving(uid, source, 1.0));
                assert!(world.entity(uid).is_none_or(|entity| entity.removed));
            }
        });
    }

    #[test]
    fn tick_row_hint_reads_live_state_and_rejects_a_reused_slot() {
        use crate::LevelEntities;

        let mut level = TestLevel::new();
        let at = Vec3::new(-0.5, 64.0, 0.5);
        let uid = level.entities_table_mut().spawn(Entity::cow(at));
        let entry = level.entities_table().exact_tick_list().0[0];
        let hint = Some(entry.1 as usize);
        assert_eq!(entry.0, uid);
        let current = |level: &TestLevel| {
            let mut value = None;
            let found = level.with_tick_entity_public(uid, hint, &mut |public| {
                value = Some((public.uid, public.position));
            });
            assert_eq!(found, value.is_some());
            value
        };
        let moved = Vec3::new(17.5, 64.0, 0.5);
        level
            .entities_table_mut()
            .with_mut(uid, |entity| entity.position = moved);
        assert_eq!(current(&level), Some((uid, moved)));
        let taken = level.entities_table_mut().take_row(uid).unwrap();
        let other = level.entities_table_mut().spawn(Entity::cow(at));
        assert_eq!(level.entities_table().row_of(other), hint);
        assert_eq!(current(&level), None);
        level.entities_table_mut().insert_row_preserving(taken);
        assert_ne!(level.entities_table().row_of(uid), hint);
        assert_eq!(current(&level), Some((uid, moved)));
    }

    /// 骑乘边界照官方 `ServerLevel.tickPassenger`：tick 名单拍好以后才生成、挂到这一刻还没
    /// tick 的载具上的乘客，载具 tick 时它跟着 `rideTick`（官方 `entityTickList.contains`
    /// 为真）；它不在开头那份名单里，不会再单独 tick 一次。
    ///
    /// The riding boundary follows vanilla `ServerLevel.tickPassenger`: a passenger
    /// spawned after the tick list was taken and mounted on a vehicle that has not
    /// ticked yet rides along when the vehicle ticks (`entityTickList.contains` is
    /// true); it is not on the list taken at the start, so it does not tick twice.
    #[test]
    fn a_passenger_spawned_mid_tick_rides_along_with_a_vehicle_yet_to_tick() {
        use crate::entity::minecart::MinecartKind;
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let at = Vec3::new(0.5, 64.0, 0.5);
        let cart = world.spawn_entity(Entity::minecart(MinecartKind::Rideable, at));
        let mut phase = world.begin_entity_ticks();
        let hint = world.level().entities_table().row_of(cart).unwrap() as u32;
        assert!(phase.rows.clone().eq([(0, (cart, hint))]));
        // 名单拍好之后生成，相当于前面某个实体 tick 时生成的，当场挂上去。
        // Spawned after the list was taken, as if by an earlier entity's tick.
        let rider = world.spawn_entity(Entity::cow(at));
        assert!(world.entity(rider).is_some(), "生成当场入表");
        world.with_entity_mut(rider, &mut |entity| entity.vehicle = Some(cart));
        world.with_entity_mut(cart, &mut |entity| entity.passengers.push(rider));
        assert!(world.tick_until_cart_command(&mut phase).is_none());
        assert_eq!(world.entity(cart).unwrap().tick_count, 1);
        assert_eq!(
            world.entity(rider).unwrap().tick_count,
            1,
            "跟着还没 tick 的载具 rideTick 一次"
        );
    }

    #[test]
    fn post_process_generation_ticks_waterlogged_blocks_before_updating_the_shape() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(15, 64, 0);
        let fence = BlockState(blocks::OAK_FENCE).default_state();
        level.set(pos, fence.with(WATERLOGGED, true));
        level.set(pos.east(), fence);
        let mut ticks = BlockTicks::new();
        World::new(&mut level, &mut ticks).post_process_generation_at(pos);
        assert!(level.get(pos.below()).fluid().is_water());
        assert!(level.get(pos).get(crate::state::EAST));
        assert!(!level.get(pos.east()).get(crate::state::WEST));
        assert!(ticks.has_scheduled_fluid(pos, BlockState::WATER.fluid().fluid()));
    }

    #[test]
    fn post_process_generation_ticks_liquid_blocks_above_soul_sand() {
        let mut level = TestLevel::new();
        level.set(CENTER.below(), BlockState(blocks::SOUL_SAND));
        level.set(CENTER, BlockState::WATER);
        level.set(CENTER.above(), BlockState::WATER);
        with_world(&mut level, |world| world.post_process_generation_at(CENTER));
        assert!(level.get(CENTER).is(blocks::BUBBLE_COLUMN));
        assert!(level.get(CENTER.above()).is(blocks::BUBBLE_COLUMN));
    }

    /// 冻结区块里的方块实体不 tick，留在表里、运行顺序不变；解冻后照常接着跑。
    #[test]
    fn frozen_chunks_skip_block_entity_tickers_without_changing_order() {
        let mut level = TestLevel::new();
        let a = BlockPos::new(1, 64, 0);
        let b = BlockPos::new(2, 64, 0);
        let c = BlockPos::new(20, 64, 0);
        for pos in [a, b, c] {
            level.set(pos, BlockState(blocks::CHEST).default_state());
            with_world(&mut level, |world| {
                world.set_block_entity(Counter::boxed(pos));
            });
        }
        level.set_frozen(ChunkPos::new(0, 0), true);

        // 冻结时只有 c 跑；冻结的两个一次都没动，状态不变。
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.tick_block_entities();
        assert_eq!(world.block_entity::<Counter>(a).unwrap().ticks, 0);
        assert_eq!(world.block_entity::<Counter>(b).unwrap().ticks, 0);
        assert_eq!(world.block_entity::<Counter>(c).unwrap().ticks, 1);
        assert!(world.has_block_entity(a) && world.has_block_entity(b));
        drop(world);

        level.set_frozen(ChunkPos::new(0, 0), false);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.tick_block_entities();
        // 三个 ticker 都还在原来的表里，按原顺序各跑一次。
        assert_eq!(world.block_entity::<Counter>(a).unwrap().ticks, 1);
        assert_eq!(world.block_entity::<Counter>(b).unwrap().ticks, 1);
        assert_eq!(world.block_entity::<Counter>(c).unwrap().ticks, 2);
    }

    /// 红石缓存打开时方块实体也要按世界边界跳过，和解释执行逐刻一致。
    /// 边界中心在 x = 10，来回在 2 和 30 格之间渐变，依次切过一排计数器。
    #[test]
    fn cached_block_entity_ticks_skip_tickers_outside_the_border() {
        use crate::cache::{CacheConfig, RedstoneCache};
        let row: Vec<BlockPos> = (0..20).map(|x| BlockPos::new(x, 64, 0)).collect();
        let build = || {
            let mut level = TestLevel::new();
            for &pos in &row {
                level.set(pos, BlockState(blocks::CHEST).default_state());
                with_world(&mut level, |world| {
                    world.set_block_entity(Counter::boxed(pos));
                });
            }
            level.border.set_center(10.0, 0.5);
            level
        };
        let mut plain = build();
        let mut cached = build();
        let mut plain_ticks = BlockTicks::new();
        let mut cached_ticks = BlockTicks::new();
        let mut cache = RedstoneCache::new(CacheConfig::immediate());
        let mut skipped = false;
        for now in 1..=240_i64 {
            for level in [&mut plain, &mut cached] {
                level.border.tick();
                if now % 60 == 1 {
                    let (from, to) = if (now / 60) % 2 == 0 {
                        (30.0, 2.0)
                    } else {
                        (2.0, 30.0)
                    };
                    level.border.lerp_size_between(from, to, 40, now);
                }
            }
            plain_ticks.set_time(now);
            cached_ticks.set_time(now);
            let _ = crate::interact::run_block_entity_tick(&mut plain, &mut plain_ticks);
            let _ = crate::interact::run_block_entity_tick_with_cache(
                &mut cached,
                &mut cached_ticks,
                now,
                Some(&mut cache),
            );
            let counts = |level: &TestLevel| -> Vec<i32> {
                row.iter()
                    .map(|&pos| level.block_entity::<Counter>(pos).unwrap().ticks)
                    .collect()
            };
            let expected = counts(&plain);
            skipped |= expected.iter().any(|&ticks| ticks != expected[10]);
            assert_eq!(counts(&cached), expected, "tick {now}");
        }
        assert!(skipped, "边界必须真的切过这排计数器");
    }

    fn destroyed_positions(effects: &[Effect]) -> Vec<BlockPos> {
        effects
            .iter()
            .filter_map(|effect| match *effect {
                Effect::Destroyed { pos, .. } => Some(pos),
                Effect::BoneMealUsed { .. }
                | Effect::OptionParticles { .. }
                | Effect::InlineSound { .. }
                | Effect::TorchBurnout { .. }
                | Effect::FilledBucket { .. }
                | Effect::EmptiedBucket { .. }
                | Effect::SignChanged { .. }
                | Effect::SignWaxed { .. }
                | Effect::OpenSignEditor { .. }
                | Effect::SignClickCommands { .. }
                | Effect::Sound { .. }
                | Effect::EntitySound(_)
                | Effect::LevelEvent { .. }
                | Effect::GlobalLevelEvent { .. }
                | Effect::NoteBlockPlayed { .. }
                | Effect::BlockEvent { .. }
                | Effect::ComposterFill { .. }
                | Effect::PageTurned { .. }
                | Effect::DispenserEquipped { .. }
                | Effect::CampfireChanged { .. }
                | Effect::ConduitChanged { .. }
                | Effect::ShelfChanged { .. }
                | Effect::SpawnerDisabled
                | Effect::Overlay { .. }
                | Effect::OverlayText(_)
                | Effect::OpenCommandBlock { .. }
                | Effect::RidingEvents(_)
                | Effect::TransferPlayerRide { .. }
                | Effect::StartedRiding { .. }
                | Effect::PassengerFall { .. }
                | Effect::StructureBlockPlaced { .. }
                | Effect::StructureBlockSignal { .. }
                | Effect::TestBlockLog { .. }
                | Effect::HurtPlayer { .. }
                | Effect::HurtPlayerBetween { .. }
                | Effect::UpdateSleepingPlayerList
                | Effect::IgnitePlayer { .. }
                | Effect::LightningFirePlayer { .. }
                | Effect::DestroyProgress { .. }
                | Effect::PlayerEffect { .. }
                | Effect::AxolotlSupport { .. }
                | Effect::HealPlayer { .. }
                | Effect::AwardCustomStat { .. }
                | Effect::ExtinguishPlayer { .. }
                | Effect::TargetBlockHit { .. }
                | Effect::SleepInBed { .. }
                | Effect::RespawnAnchorSetSpawn { .. }
                | Effect::BredAnimals { .. }
                | Effect::SummonedEntity { .. }
                | Effect::CrafterCrafted { .. }
                | Effect::ConstructBeacon { .. }
                | Effect::KilledByArrow { .. }
                | Effect::EnderPearlTeleport { .. }
                | Effect::PushPlayerUp { .. }
                | Effect::GuardianElderEffect { .. }
                | Effect::LocateDolphinTreasure { .. }
                | Effect::TrialSpawnerTransformBadOmen { .. }
                | Effect::RaiderDied { .. }
                | Effect::KillScore { .. }
                | Effect::RaidSetLeader { .. }
                | Effect::Explode { .. }
                | Effect::PlayerShoulder { .. }
                | Effect::Particles { .. }
                | Effect::Snowflake(_)
                | Effect::BlockParticles { .. }
                | Effect::VibrationParticle { .. }
                | Effect::TrailParticle { .. }
                | Effect::Firework { .. }
                | Effect::RunMinecartCommand(_)
                | Effect::EndCrystalDestroyed { .. }
                | Effect::EnderDragonKilled { .. }
                | Effect::EnderDragonUpdated { .. }
                | Effect::DragonRespawnTry
                | Effect::NetherPortalTransit { .. }
                | Effect::EndPortalTransit { .. }
                | Effect::EndGatewayTransit { .. }
                | Effect::FallingBlockLanded { .. }
                | Effect::FallingBlockData { .. }
                | Effect::EntityEvent { .. }
                | Effect::SpearDismountPlayer { .. }
                | Effect::EndTracking(_)
                | Effect::TakeItemEntity { .. }
                | Effect::BoatBubbleEvent { .. }
                | Effect::ResolveThrownPickup { .. }
                | Effect::Advancement { .. } => None,
            })
            .collect()
    }

    /// 六个邻居按 `UPDATE_SHAPE_ORDER` 收到形状更新，破坏的先后就是这个顺序。
    #[test]
    fn shape_updates_follow_the_official_order() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        for side in Direction::HORIZONTAL {
            level.set(CENTER.relative(side), wall_torch_on(side));
        }
        level.set(CENTER.above(), BlockState(blocks::TORCH));

        let outcome = break_block(&mut level, CENTER);
        assert_eq!(
            destroyed_positions(&outcome.effects),
            [
                CENTER,
                CENTER.west(),
                CENTER.east(),
                CENTER.north(),
                CENTER.south(),
                CENTER.above(),
            ]
        );
    }

    #[test]
    fn multi_update_visits_neighbours_in_the_official_order() {
        let block = BlockState(blocks::STONE).block();
        let mut update = NeighborUpdate::Multi {
            source_pos: CENTER,
            source_block: block,
            skip: None,
            next: skip_direction(0, None),
        };
        let mut visited = Vec::new();
        loop {
            let (step, more) = update.advance();
            let UpdateStep::Neighbor { pos, .. } = step else {
                panic!("这种更新只有邻居更新");
            };
            visited.push(pos);
            if !more {
                break;
            }
        }
        assert_eq!(
            visited,
            [
                CENTER.west(),
                CENTER.east(),
                CENTER.below(),
                CENTER.above(),
                CENTER.north(),
                CENTER.south(),
            ]
        );
    }

    #[test]
    fn multi_update_skips_the_given_side() {
        for skip in NEIGHBOR_UPDATE_ORDER {
            let mut update = NeighborUpdate::Multi {
                source_pos: CENTER,
                source_block: BlockState(blocks::STONE).block(),
                skip: Some(skip),
                next: skip_direction(0, Some(skip)),
            };
            let mut count = 0;
            loop {
                let (step, more) = update.advance();
                let UpdateStep::Neighbor { pos, .. } = step else {
                    panic!("这种更新只有邻居更新");
                };
                assert_ne!(pos, CENTER.relative(skip));
                count += 1;
                if !more {
                    break;
                }
            }
            assert_eq!(count, 5);
        }
    }

    #[test]
    fn setting_the_same_state_changes_nothing() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        let changed = with_world(&mut level, |world| {
            world.set_block_and_update(CENTER, BlockState(blocks::STONE))
        });
        assert!(!changed);
        assert!(level.writes.is_empty());
    }

    #[test]
    fn writes_outside_the_world_are_refused() {
        let mut level = TestLevel::new();
        let outside = BlockPos::new(0, 400, 0);
        let changed = with_world(&mut level, |world| {
            world.set_block_and_update(outside, BlockState(blocks::STONE))
        });
        assert!(!changed);
        assert!(level.writes.is_empty());
    }

    #[test]
    fn known_shape_skips_the_neighbour_shapes() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        level.set(CENTER.above(), BlockState(blocks::TORCH));
        with_world(&mut level, |world| {
            world.set_block(CENTER, BlockState::AIR, UPDATE_ALL | UPDATE_KNOWN_SHAPE);
        });
        assert!(level.get(CENTER.above()).is(blocks::TORCH));

        level.set(CENTER, BlockState(blocks::STONE));
        with_world(&mut level, |world| {
            world.set_block(CENTER, BlockState::AIR, UPDATE_ALL);
        });
        assert!(level.get(CENTER.above()).is_air());
    }

    #[test]
    fn limit_zero_stops_the_shape_chain() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        level.set(CENTER.above(), BlockState(blocks::TORCH));
        with_world(&mut level, |world| {
            world.set_block_limited(CENTER, BlockState::AIR, UPDATE_ALL, 0);
        });
        assert!(level.get(CENTER.above()).is(blocks::TORCH));
    }

    #[test]
    fn update_or_destroy_keeps_or_breaks_the_block() {
        let mut level = TestLevel::new();
        let stone = BlockState(blocks::STONE);
        level.set(CENTER, stone);
        with_world(&mut level, |world| {
            world.update_or_destroy(stone, stone, CENTER, UPDATE_ALL, UPDATE_LIMIT);
        });
        assert!(level.writes.is_empty());

        let effects = {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.update_or_destroy(stone, BlockState::AIR, CENTER, UPDATE_ALL, UPDATE_LIMIT);
            world.into_effects()
        };
        assert!(level.get(CENTER).is_air());
        assert_eq!(
            effects,
            [Effect::Destroyed {
                pos: CENTER,
                state: stone,
                except_initiator: false,
            }]
        );
    }

    /// 官方 `Level.destroyBlock` 的掉落和 `spawnAfterBreak` 都在写方块之前；空手的
    /// `Level.destroyBlock` 照样给钻石矿的经验。
    ///
    /// Vanilla `Level.destroyBlock` drops and runs `spawnAfterBreak` before the write; the
    /// bare-handed `Level.destroyBlock` still awards a diamond ore's experience.
    #[test]
    fn drops_precede_the_block_write() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::DIAMOND_ORE));
        level.loot = vec![ItemStack::new(items::DIAMOND, 1)];
        let dropped = with_world(&mut level, |world| {
            world.destroy_block(CENTER, true, UPDATE_LIMIT)
        });
        assert!(dropped);
        // "drops" 和 "block_experience" 都看到 0 次写入，最后的 "write" 才看到 1 次。
        // "drops" and "block_experience" see no write; the final "write" sees one.
        assert_eq!(level.drop_order.len(), 3);
        assert_eq!(level.drop_order[0].0, "drops");
        assert_eq!(level.drop_order[1].0, "block_experience");
        assert_eq!(level.drop_order[2].0, "write");
        assert!(level.drop_order[..2].iter().all(|(_, writes)| *writes == 0));
        assert_eq!(level.drop_order[2].1, 1);
        // 掉落堆变成一个物品实体，三个位置 double 照取；经验 3..7 至少一颗球。
        // The stack becomes one item entity; 3..7 experience is at least one orb.
        let items: Vec<_> = level
            .entities()
            .iter()
            .filter_map(|entity| entity.ground().map(|item| item.stack.clone()))
            .collect();
        assert_eq!(items, [ItemStack::new(items::DIAMOND, 1)]);
        let xp = orb_total(&level);
        assert!((3..=7).contains(&xp), "diamond ore experience {xp}");
    }

    /// 世界里所有经验球的值乘个数之和。
    ///
    /// The value times count of every experience orb in the level.
    fn orb_total(level: &TestLevel) -> i32 {
        level
            .entities()
            .iter()
            .filter_map(|entity| match &entity.kind {
                crate::entity::EntityKind::ExperienceOrb(orb) if !entity.removed => {
                    Some(orb.value * orb.count)
                }
                _ => None,
            })
            .sum()
    }

    /// 没有经验的方块、`dropExperience` 为假的爆炸都不碰随机源，也不问附魔。
    ///
    /// A block without experience, or a blast with `dropExperience` false, neither touches
    /// the random source nor asks for the enchantments.
    #[test]
    fn spawn_after_break_without_experience_draws_nothing() {
        for (state, drop_experience) in [
            (blocks::STONE, true),
            (blocks::GLASS, true),
            (blocks::DIAMOND_ORE, false),
            (blocks::SPAWNER, false),
        ] {
            let mut level = TestLevel::new();
            let seed = level.random().source().seed();
            with_world(&mut level, |world| {
                world.spawn_after_break(
                    BlockState(state),
                    CENTER,
                    &ItemStack::empty(),
                    drop_experience,
                );
            });
            assert_eq!(level.random().source().seed(), seed, "{state}");
            assert!(level.drop_order.is_empty(), "{state}");
            assert!(level.entities().is_empty(), "{state}");
        }
    }

    /// 刷怪笼直接 `popExperience`，不过 `processBlockExperience`；矿石和幽匿方块过。
    /// `BLOCK_DROPS` 关着时照样抽数，只是不生成球。
    ///
    /// A spawner calls `popExperience` directly, skipping `processBlockExperience`; ores and
    /// sculk blocks go through it. With `BLOCK_DROPS` off the amount is still sampled, but no
    /// orb appears.
    #[test]
    fn spawner_experience_skips_the_enchantment_step() {
        let mut level = TestLevel::new();
        with_world(&mut level, |world| {
            world.spawn_after_break(
                BlockState(blocks::SPAWNER),
                CENTER,
                &ItemStack::empty(),
                true,
            );
        });
        assert!(level.drop_order.is_empty());
        let xp = orb_total(&level);
        assert!((15..=43).contains(&xp), "spawner experience {xp}");

        let mut level = TestLevel::new();
        with_world(&mut level, |world| {
            world.spawn_after_break(
                BlockState(blocks::SCULK_CATALYST),
                CENTER,
                &ItemStack::empty(),
                true,
            );
        });
        assert_eq!(level.drop_order, [("block_experience", 0)]);
        assert_eq!(orb_total(&level), 5);

        let mut level = TestLevel::new();
        level.rules.block_drops = false;
        let seed = level.random().source().seed();
        with_world(&mut level, |world| {
            world.spawn_after_break(
                BlockState(blocks::SPAWNER),
                CENTER,
                &ItemStack::empty(),
                true,
            );
        });
        assert_ne!(
            level.random().source().seed(),
            seed,
            "the two nextInt(15) are drawn"
        );
        assert!(level.entities().is_empty());
    }

    /// `dropResources` 为假时既不算掉落也不调 `spawnAfterBreak`，但仍写方块。
    #[test]
    fn destroy_without_drops_skips_the_loot_hooks() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        level.loot = vec![ItemStack::new(items::STONE, 2)];
        assert!(with_world(&mut level, |world| {
            world.destroy_block(CENTER, false, UPDATE_LIMIT)
        }));
        assert_eq!(level.drop_order, [("write", 1)]);
        assert!(level.entities().is_empty());
    }

    /// `Block.updateOrDestroy` 的 `UPDATE_SUPPRESS_DROPS` 关掉掉落。
    #[test]
    fn suppress_drops_flag_skips_the_loot_hooks() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::STONE));
        with_world(&mut level, |world| {
            world.update_or_destroy(
                BlockState(blocks::STONE),
                BlockState::AIR,
                CENTER,
                UPDATE_ALL | UPDATE_SUPPRESS_DROPS,
                UPDATE_LIMIT,
            );
        });
        assert_eq!(level.drop_order, [("write", 1)]);
        assert!(level.entities().is_empty());
    }

    #[test]
    fn destroying_air_does_nothing() {
        let mut level = TestLevel::new();
        let destroyed = with_world(&mut level, |world| {
            world.destroy_block(CENTER, true, UPDATE_LIMIT)
        });
        assert!(!destroyed);
    }

    #[test]
    fn neighbour_shapes_can_be_recomputed_without_writing() {
        let mut level = TestLevel::new();
        let torch = BlockState(blocks::TORCH);
        let updated = with_world(&mut level, |world| {
            world.update_from_neighbour_shapes(torch, CENTER)
        });
        // 下面没有东西，火把算出来是空气，世界不变。
        assert!(updated.is_air());
        assert!(level.writes.is_empty());
    }

    #[test]
    fn world_helpers_follow_the_level() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState::WATER);
        with_world(&mut level, |world| {
            assert!(world.is_water_at(CENTER));
            assert!(world.is_empty_block(CENTER.above()));
            assert!(world.is_inside_build_height(CENTER.y));
            assert!(!world.is_inside_build_height(world.max_y() + 1));
            assert!(world.is_in_world_bounds(CENTER));
            assert!(!world.is_in_world_bounds(BlockPos::new(30_000_000, 64, 0)));
            assert!(world.is_within_world_border(CENTER));
            assert!(!world.is_within_world_border(BlockPos::new(29_999_984, 64, 0)));
            assert_eq!(world.raw_brightness(CENTER), 15);
            assert!(!world.has_neighbor_signal(CENTER));
            assert_eq!(world.signal(CENTER, Direction::Up), 0);
        });
    }

    #[test]
    fn scheduled_ticks_land_in_the_shared_queue() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let stone = BlockState(blocks::STONE).block();
        let mut world = World::new(&mut level, &mut ticks);
        world.schedule_tick(CENTER, stone, 3);
        assert!(world.has_scheduled_tick(CENTER, stone));
        drop(world);
        let queued: Vec<_> = ticks.pending().collect();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].trigger_tick, 3);
    }

    fn clip_empty_handed(
        world: &World,
        from: Vec3,
        to: Vec3,
        fluid: ClipFluid,
    ) -> Option<BlockHit> {
        world.clip(from, to, fluid, items::AIR)
    }

    #[test]
    fn clip_stops_at_the_first_block() {
        let mut level = TestLevel::new();
        let wall = BlockPos::new(3, 64, 0);
        level.set(wall, BlockState(blocks::STONE));
        level.set(wall.east(), BlockState(blocks::STONE));
        with_world(&mut level, |world| {
            let from = Vec3::new(0.5, 64.5, 0.5);
            let hit = clip_empty_handed(world, from, Vec3::new(9.5, 64.5, 0.5), ClipFluid::None)
                .expect("视线碰到墙");
            assert_eq!(hit.pos, wall);
            assert_eq!(hit.face, Direction::West);
        });
    }

    #[test]
    fn clip_sees_water_sources_but_not_flowing_water() {
        let mut level = TestLevel::new();
        let flowing = BlockPos::new(0, 62, 0);
        let source = BlockPos::new(0, 60, 0);
        level.set(flowing, BlockState::WATER.with(crate::state::LEVEL, 2));
        level.set(source, BlockState::WATER);
        let (from, to) = (Vec3::new(0.5, 64.5, 0.5), Vec3::new(0.5, 55.5, 0.5));
        with_world(&mut level, |world| {
            let hit = clip_empty_handed(world, from, to, ClipFluid::SourceOnly).expect("看到水源");
            assert_eq!(hit.pos, source);
            assert_eq!(hit.face, Direction::Up);
            // 水面的高度是流体自己的高度，不看上面。
            assert_eq!(hit.location.y, 60.0 + f64::from(8.0_f32 / 9.0));
            assert_eq!(clip_empty_handed(world, from, to, ClipFluid::None), None);
        });
    }

    #[test]
    fn clip_misses_when_nothing_is_in_the_way() {
        let mut level = TestLevel::new();
        with_world(&mut level, |world| {
            let from = Vec3::new(0.5, 64.5, 0.5);
            let to = Vec3::new(0.5, 60.5, 0.5);
            assert_eq!(
                clip_empty_handed(world, from, to, ClipFluid::SourceOnly),
                None
            );
            let hit = miss(from, to);
            assert_eq!(hit.pos, BlockPos::new(0, 60, 0));
            assert_eq!(hit.face, Direction::Up);
            assert_eq!(hit.location, to);
        });
    }

    #[test]
    fn the_inside_of_a_cauldron_reports_its_top_face() {
        let mut level = TestLevel::new();
        let cauldron = BlockPos::new(0, 64, 0);
        level.set(cauldron, BlockState(blocks::CAULDRON));
        // 斜着看进锅里，射线落在里面的北墙上，交互形状的顶面更近，报告的面换成顶面。
        let from = Vec3::new(0.5, 66.0, 1.5);
        let to = Vec3::new(0.5, 64.3, 0.05);
        with_world(&mut level, |world| {
            let hit = clip_empty_handed(world, from, to, ClipFluid::None).expect("看到锅");
            assert_eq!(hit.pos, cauldron);
            assert_eq!(hit.face, Direction::Up);
            assert!(hit.location.y < 65.0);
        });
    }

    #[test]
    fn holding_scaffolding_makes_its_outline_a_full_block() {
        let mut level = TestLevel::new();
        let scaffolding = BlockPos::new(0, 64, 0);
        level.set(scaffolding, BlockState(blocks::SCAFFOLDING));
        // 从四条腿中间横穿过去。
        let (from, to) = (Vec3::new(-1.0, 64.5, 0.5), Vec3::new(3.0, 64.5, 0.5));
        with_world(&mut level, |world| {
            assert_eq!(clip_empty_handed(world, from, to, ClipFluid::None), None);
            let held = world
                .clip(from, to, ClipFluid::None, items::SCAFFOLDING)
                .expect("拿着脚手架时它是整格");
            assert_eq!(held.face, Direction::West);
            assert_eq!(held.location.x, 0.0);
        });
    }

    #[test]
    fn lily_pad_item_exists_for_the_clip_path() {
        // `PlaceOnWaterBlockItem` 只有这两种，新版本多了要回来看一眼 `use_in_air`。
        let kinds = items::ITEMS
            .iter()
            .filter(|item| item.kind == mc_bamboo_data::ItemKind::PlaceOnWater)
            .count();
        assert_eq!(kinds, 2);
    }

    /// 容器被换掉时，官方 `preRemoveSideEffects` 按每格的数量取随机数：每一格三个
    /// double 的掉落点，非空的堆再按 `split(nextInt(21) + 10)` 一块一块取六个 double。
    /// 同时生成物品实体。随机数一个都不能少，否则后面的随机刻会错开。
    ///
    /// Breaking a container draws those numbers and spawns the item entities.
    #[test]
    fn destroying_a_container_consumes_the_drop_random_numbers() {
        let mut level = TestLevel::new();
        level.set(CENTER, BlockState(blocks::CHEST));
        let mut slots = vec![ItemStack::empty(); 27];
        // 第一格一件，第二格三件，其余 25 格是空的。
        slots[0] = ItemStack::new(items::STONE, 1);
        slots[1] = ItemStack::new(items::DIRT, 3);
        level.set_container(CENTER, slots);
        with_world(&mut level, |world| {
            world.set_block(CENTER, BlockState::AIR, UPDATE_ALL);
            // 一件和三件各成一堆，空槽不生成实体。
            // One item and three items each become one entity. Empty slots do not.
            assert_eq!(world.entity_ids().len(), 2);
        });

        let expected = LegacyRandom::new(0);
        for _ in [1, 3] {
            for _ in 0..3 {
                expected.next_double();
            }
            expected.next_int(21);
            for _ in 0..6 {
                expected.next_double();
            }
        }
        for _ in 2..27 {
            for _ in 0..3 {
                expected.next_double();
            }
        }
        assert_eq!(
            expected.next_double().to_bits(),
            level.random.source().next_double().to_bits()
        );
    }
    #[test]
    fn collision_scan_returns_every_box_in_world_coordinates() {
        use mc_bamboo_data::blocks;
        let pos = BlockPos::new(-5, 71, 8);
        for state in [blocks::OAK_SLAB, blocks::HOPPER, blocks::OAK_FENCE] {
            let context = CollisionContext::Empty;
            let boxes = shape::collision_boxes(BlockState(state), pos, context);
            let expected = shape::moved(&boxes, -5.0, 71.0, 8.0);
            let actual = collect_block_collisions(
                shape::Aabb::new(-5.0, 71.0, 8.0, -4.0, 72.0, 9.0),
                context,
                CollisionBlocks {
                    block_at: |at| BlockState(if at == pos { state } else { blocks::AIR }),
                    piston_at: |_| None,
                    shulker_at: |_| None,
                },
            );
            assert_eq!(actual, [(pos, expected)]);
        }
    }

    /// 很大的扫描盒跳过没有碰撞的段以后，碰到的方块和先后跟逐格看的一样，负坐标、只盖到一角的段
    /// 都在内；没碰撞的段一格也不读。
    ///
    /// Scanning a huge box while skipping sections without collision meets the
    /// same blocks in the same order as looking at every cell, negative
    /// coordinates and corner-clipped sections included, and reads nothing in
    /// a skipped section.
    #[test]
    fn huge_scans_skip_empty_sections_without_changing_the_contacts() {
        let dice = crate::LegacyRandom::new(4242);
        let mut met = 0;
        for round in 0..40 {
            let salt = dice.next_int(1 << 20);
            let solid = move |x: i32, y: i32, z: i32| {
                (x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ z.wrapping_mul(7) ^ salt)
                    .rem_euclid(if round % 4 == 0 { 1 << 20 } else { 5 })
                    == 0
            };
            let state = move |x: i32, y: i32, z: i32| {
                if !solid(x.div_euclid(16), y.div_euclid(16), z.div_euclid(16)) {
                    return blocks::AIR;
                }
                match (x ^ (y * 3) ^ (z * 5)).rem_euclid(23) {
                    0 => blocks::STONE,
                    1 => blocks::OAK_SLAB,
                    2 => blocks::WATER,
                    _ => blocks::AIR,
                }
            };
            let edge = |least: f64| {
                let from = dice.next_double() * 80.0 - 40.0;
                (from, from + least + dice.next_double() * 60.0)
            };
            let (x, y, z) = (edge(20.0), edge(12.0), edge(18.0));
            let bounds = shape::Aabb::new(x.0, y.0, z.0, x.1, y.1, z.1);
            let mut expected = Vec::new();
            for cz in mth::floor(z.0) - 1..=mth::floor(z.1) + 1 {
                for cy in mth::floor(y.0) - 1..=mth::floor(y.1) + 1 {
                    for cx in mth::floor(x.0) - 1..=mth::floor(x.1) + 1 {
                        let pos = BlockPos::new(cx, cy, cz);
                        let boxes = shape::collision_boxes(
                            BlockState(state(cx, cy, cz)),
                            pos,
                            CollisionContext::Empty,
                        );
                        let boxes =
                            shape::moved(&boxes, f64::from(cx), f64::from(cy), f64::from(cz));
                        if boxes.iter().any(|found| found.intersects(bounds)) {
                            expected.push((pos, boxes));
                        }
                    }
                }
            }
            let actual = collect_block_collisions_impl(
                bounds,
                CollisionContext::Empty,
                CollisionBlocks {
                    block_at: |at: BlockPos| {
                        assert!(solid(at.x >> 4, at.y >> 4, at.z >> 4), "read {at:?}");
                        BlockState(state(at.x, at.y, at.z))
                    },
                    piston_at: |_| None,
                    shulker_at: |_| None,
                },
                solid,
                mc_bamboo_data::collision_shape_kind,
            );
            assert_eq!(actual, expected, "round {round}");
            met += actual.len();
        }
        assert!(met > 10_000, "{met}");
    }

    /// 每一种方块状态、每一种上下文下，射线的一格都和照形状表逐个算的一样，包括贴着格线和
    /// 沿着格面走的射线。
    ///
    /// For every block state and context, one ray cell equals clipping the
    /// shape table directly, rays along and just inside the cell faces included.
    #[test]
    fn a_ray_cell_matches_clipping_its_shape_for_every_state() {
        let pos = BlockPos::new(-3, 70, 5);
        let entity = shape::EntityContext {
            fall_distance: 0.0,
            bottom: 71.0,
            falling_block: false,
            descending: false,
            placement: false,
            powder_snow_walkable: true,
            stands_on_lava: true,
        };
        let contexts = [
            CollisionContext::Empty,
            CollisionContext::Placement,
            CollisionContext::Entity(entity),
            CollisionContext::Entity(shape::EntityContext {
                fall_distance: 3.0,
                bottom: 60.0,
                falling_block: true,
                ..entity
            }),
            CollisionContext::Entity(shape::EntityContext {
                descending: true,
                placement: true,
                ..entity
            }),
        ];
        let corner = pos.corner();
        let rays = [
            ((0.5, 3.0, 0.5), (0.5, -2.0, 0.5)),
            ((0.5, 0.5, 0.5), (4.0, 1.5, 2.0)),
            ((-1.0, 1.0, 0.25), (2.0, 1.0, 0.75)),
            ((-1.0, 0.99999995, 0.25), (2.0, 1.00000005, 0.75)),
            ((0.0, 0.1, -2.0), (0.0, 0.9, 3.0)),
            ((2.5, 0.3, -1.5), (-1.5, 0.8, 2.5)),
            ((0.7, -2.0, 0.6), (0.2, 3.0, 0.1)),
        ]
        .map(|(a, b): ((f64, f64, f64), (f64, f64, f64))| {
            (
                corner.add(Vec3::new(a.0, a.1, a.2)),
                corner.add(Vec3::new(b.0, b.1, b.2)),
            )
        });
        let lid = shape::Aabb::new(0.0, 0.0, 0.0, 1.0, 1.4, 1.0);
        let head = shape::Aabb::new(0.0, 0.25, 0.0, 1.0, 1.0, 1.0);
        let mut hits = 0;
        for state in (0..blocks::TOTAL_STATES).map(BlockState) {
            // 形状跟上下文或方块实体有关的逐种都试，其余的轮着配一种。
            // Shapes depending on the context or a block entity try every combination; the
            // rest take turns.
            let every = state.is(blocks::MOVING_PISTON)
                || state.is_a(BlockAncestor::ShulkerBoxBlock)
                || state.is_a(BlockAncestor::PowderSnowBlock)
                || state.is_a(BlockAncestor::ScaffoldingBlock)
                || state.is(blocks::WATER)
                || state.is(blocks::LAVA);
            for (turn, context) in contexts.into_iter().enumerate() {
                if !every && state.0 as usize % contexts.len() != turn {
                    continue;
                }
                for present in [false, true] {
                    let piston = present.then(|| vec![head]);
                    let shulker = present.then_some(lid);
                    let boxes = shape::block_collision_boxes(
                        state,
                        pos,
                        context,
                        piston.as_deref(),
                        shulker,
                    );
                    for (from, to) in rays {
                        let expected = clip_with_interaction_override(&boxes, state, from, to, pos);
                        let found = clip_collider_cell(
                            (pos, state),
                            from,
                            to,
                            context,
                            || piston.clone(),
                            || shulker,
                        );
                        assert_eq!(found, expected, "{state:?} {context:?} {from:?}");
                        hits += usize::from(found.is_some());
                    }
                }
            }
        }
        assert!(hits > 30_000, "{hits}");
    }

    /// 快路径和逐格通用路径逐位相同；故意改坏分类表会产生差异。
    #[test]
    fn collision_shape_fast_paths_match_the_generic_scan() {
        use mc_bamboo_core::Aabb;
        use mc_bamboo_data::{CollisionShapeKind, blocks as states};

        // 空 / 整格 / 单盒 / 通用路径各挑一个状态，边界按 1e-7 截断附近取。
        let states_under_test = [
            states::AIR,
            states::STONE,
            states::OAK_SLAB,
            states::OAK_FENCE,
            states::SCAFFOLDING,
            states::POWDER_SNOW,
            states::SHULKER_BOX,
            states::MOVING_PISTON,
            states::WATER,
        ];
        let areas = [
            Aabb::new(0.5, 0.5, 0.5, 1.5, 1.5, 1.5),
            Aabb::new(-0.0000001, 0.9999999, 0.25, 1.0000001, 1.0000001, 0.75),
            Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0),
            Aabb::new(0.9999999, 0.125, -0.125, 1.125, 0.875, 1.125),
            Aabb::new(15.0, 15.0, 15.0, 17.0, 17.0, 17.0),
        ];
        for context in [
            CollisionContext::Empty,
            CollisionContext::Placement,
            CollisionContext::Entity(crate::shape::EntityContext {
                fall_distance: 0.0,
                bottom: 0.5,
                placement: false,
                falling_block: false,
                powder_snow_walkable: false,
                stands_on_lava: false,
                descending: false,
            }),
        ] {
            for &state in &states_under_test {
                for area in areas {
                    let generic = collect_block_collisions_impl(
                        area,
                        context,
                        CollisionBlocks {
                            block_at: |_| BlockState(state),
                            piston_at: |_| None,
                            shulker_at: |_| None,
                        },
                        |_, _, _| true,
                        |_| CollisionShapeKind::Other,
                    );
                    let fast = collect_block_collisions_impl(
                        area,
                        context,
                        CollisionBlocks {
                            block_at: |_| BlockState(state),
                            piston_at: |_| None,
                            shulker_at: |_| None,
                        },
                        |_, _, _| true,
                        mc_bamboo_data::collision_shape_kind,
                    );
                    assert_eq!(fast, generic, "状态 {state} 的快路径改变了碰撞列表");
                }
            }
        }
        // 改坏确认：把石头的整格形状说成空形状，比较器必须报不一致。
        let broken = |state| {
            if state == states::STONE {
                CollisionShapeKind::Empty
            } else {
                mc_bamboo_data::collision_shape_kind(state)
            }
        };
        let area = Aabb::new(0.5, 0.5, 0.5, 1.5, 1.5, 1.5);
        let generic = collect_block_collisions_impl(
            area,
            CollisionContext::Empty,
            CollisionBlocks {
                block_at: |_| BlockState(states::STONE),
                piston_at: |_| None,
                shulker_at: |_| None,
            },
            |_, _, _| true,
            broken,
        );
        assert!(
            generic.is_empty(),
            "改坏的分类表让整格方块消失了，比较器能发现"
        );
    }

    /// 整段跳过只在真的全空时结果不变；改坏段表必须报差异。
    #[test]
    fn all_air_section_skip_matches_the_full_scan() {
        let area = Aabb::new(0.0, 0.0, 0.0, 16.0, 16.0, 16.0);
        let blocks = || CollisionBlocks {
            block_at: |_| BlockState::AIR,
            piston_at: |_| None,
            shulker_at: |_| None,
        };
        let full = collect_block_collisions_impl(
            area,
            CollisionContext::Empty,
            blocks(),
            |_, _, _| true,
            mc_bamboo_data::collision_shape_kind,
        );
        let skipped = collect_block_collisions_impl(
            area,
            CollisionContext::Empty,
            blocks(),
            |_, _, _| false,
            mc_bamboo_data::collision_shape_kind,
        );
        assert_eq!(skipped, full);
        // 段里有石头时错误地跳过会丢掉碰撞体。
        let stone = collect_block_collisions_impl(
            Aabb::new(0.0, 0.0, 0.0, 2.0, 2.0, 2.0),
            CollisionContext::Empty,
            CollisionBlocks {
                block_at: |pos| {
                    if pos == BlockPos::new(1, 1, 1) {
                        BlockState(mc_bamboo_data::blocks::STONE)
                    } else {
                        BlockState::AIR
                    }
                },
                piston_at: |_| None,
                shulker_at: |_| None,
            },
            |_, _, _| true,
            mc_bamboo_data::collision_shape_kind,
        );
        assert!(!stone.is_empty());
    }
}
