//! 方块交互的网络一侧：够距、点击点、序列号和确认、高度提示、把当前的方块发回去。
//!
//! 方块的逻辑都在 `mc_bamboo_blocks` 里，这里只把玩家的动作交给它，再把结果发给客户端。
//! 创造模式破坏一步完成，也不扣物品数量。生存模式按挖掘进度破坏，工具会掉耐久。
//! 客户端在本地预测这些操作，结果靠 `block_update` 和 `block_changed_ack` 收敛到服务端。

pub(crate) mod adventure;
pub(crate) mod level;
pub(crate) mod mining;
pub(crate) mod rules;

pub(crate) use mining::tick_mining;

use std::{collections::BTreeSet, mem};

use mc_bamboo_blocks::block_hooks::{Blame, Cause, Who};
use mc_bamboo_blocks::{
    Actor, BlockHit, BlockState, Effect, ExplosionStyle, InteractionResult, LevelSideState,
    Observation, Trigger,
};
use mc_bamboo_command::permission;
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{SOUND_EVENTS, items, registries::attribute, sounds};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{
        BlockChangedAck, BlockEvent, BlockUpdate, DEFAULT_EXPLOSION_BLOCK_PARTICLES, Explode,
        GameMode, LevelEvent, OpenSignEditor, PlayerActionKind, Sound, SystemChat,
    },
    text::{Color, Component},
};
use mc_bamboo_world::LevelHeight;
use tracing::debug;

use crate::{
    block_items, book, container, durability, entity_sync,
    inbound::PlayerId,
    inventory, lectern,
    links::{Links, encode_frames},
    menu, movement,
    player::Player,
    region::Region,
};

/// `LevelEvent.PARTICLES_AND_SOUND_PLANT_GROWTH`：骨粉的粒子。
const BONE_MEAL_EVENT: i32 = 1505;
/// 讲台翻页，`LecternBlock.signalPageChange` 的 `levelEvent(1043, pos, 0)`。
///
/// Page turn, `levelEvent(1043, pos, 0)` from `LecternBlock.signalPageChange`.
const LECTERN_PAGE_TURN_EVENT: i32 = 1043;
/// `LevelEvent.COMPOSTER_FILL`：堆肥桶收物品的粒子和声音。
const COMPOSTER_FILL_EVENT: i32 = 1500;
/// 骨粉事件的数据：粒子的数量。
const BONE_MEAL_PARTICLES: i32 = 15;
/// 官方判定时多给的一格，服务端记录的位置可能比客户端晚一点。
const REACH_BUFFER: f64 = 1.0;
/// 点击点离方块中心的最大偏差，官方的比较是严格小于。
const CURSOR_LIMIT: f64 = 1.000_000_1;
/// `level_event` 能传多远，比较的是方块的整数坐标和玩家的位置。
const LEVEL_EVENT_RADIUS: f64 = 64.0;
/// 音量不超过 1 的音效的听距。人多时按小格找这个范围里的人，再远就要翻太多小格。
///
/// The range of a sound no louder than 1. In a crowd its hearers are found through the small
/// grid cells; a longer range would cover too many of them.
const CLOSE_SOUND_RADIUS: f64 = 16.0;

const NO_SEQUENCE: i32 = -1;

const TOO_HIGH: &str = "build.tooHigh";
const TOO_LOW: &str = "build.tooLow";
/// 客户端语言文件里的“网络协议错误”。`multiplayer.disconnect.invalid_packet` 写的是服务端发错了包。
const PACKET_ERROR: &str = "disconnect.packetError";

/// 一名玩家等着确认的预测。`blocks-inventory.md` 4.3。
#[derive(Debug)]
pub(crate) struct BlockPrediction {
    /// 这一 tick 见过的最大 sequence，-1 表示没有。
    pub(crate) pending_ack: i32,
}

impl Default for BlockPrediction {
    fn default() -> Self {
        Self {
            pending_ack: NO_SEQUENCE,
        }
    }
}

/// 这一 tick 改过的方块，第 5 阶段广播后清空。`blocks-inventory.md` 第 11 章。
#[derive(Debug, Default)]
pub(crate) struct BlockChanges {
    pub(crate) changed: Vec<BlockPos>,
    pub(crate) exploration_trades: Vec<crate::exploration_map::trade::OpenTrade>,
    pub(crate) exploration_chests: Vec<crate::exploration_map::chest::OpenChest>,
    pub(crate) lodestones: std::collections::BTreeMap<BlockPos, bool>,
    /// 群系改过、刻末要重发的区块。 / Chunks whose biomes changed and go out again this tick.
    pub(crate) biomes: std::collections::BTreeSet<ChunkPos>,
    /// 插件要的变化记录，没人要就没有。 / The record plugins asked for, absent when nobody did.
    pub(crate) log: Option<Box<crate::plugin::block_log::Log>>,
    /// 装东西的方块实体被换掉的格子，开着它们的菜单还没关，见 [`crate::menu::close_replaced`]。
    ///
    /// Cells whose content-holding block entity was replaced and whose menus are still to be
    /// closed, see [`crate::menu::close_replaced`].
    pub(crate) replaced: Vec<BlockPos>,
}

/// `use_item_on` 的内容，字段的含义见 [`PlayRequest::UseItemOn`](mc_bamboo_protocol::packet::play::PlayRequest::UseItemOn)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct UseItemOn {
    pub(crate) hand: Hand,
    pub(crate) pos: BlockPos,
    pub(crate) face: Direction,
    pub(crate) cursor: (f32, f32, f32),
    pub(crate) inside: bool,
    pub(crate) sequence: i32,
}

/// tick 第 2 阶段之后：到期的计划刻。官方 `ServerLevel.tick` 在时间加一之后、区块广播之前跑它们。
///
/// 计划刻队列的时钟由岛的时钟驱动（岛的实施计划第 6 节第 3 步），不再读世界时间；
/// 岛建立时两者相同、每刻同步加一，所以精确模式下取到的数和原来逐位相同。
///
/// 命令方块的计划刻（`CommandBlock.tick`）要跑整条命令，方块层碰不到命令框架：方块层跑到它
/// 就停下交回，这里当场执行（[`crate::command_block::tick`]），再接着跑剩下的。所以命令和官方
/// 在同一时刻执行，同一刻排在后面的计划刻看得到它的改动。到期列表里没有命令方块时方块层
/// 一次跑完，和原来一样。
///
/// The scheduled-tick clock is driven by the island clock, not the world time;
/// they start equal and advance together, so exact mode sees the same values.
///
/// A command block's scheduled tick (`CommandBlock.tick`) runs a whole command the block layer
/// cannot reach: the block layer stops there and hands it back, it runs here on the spot
/// ([`crate::command_block::tick`]), then the rest continues. The command thus runs at the
/// official moment and later scheduled ticks of the same game tick see its changes. With no
/// command block due the block layer runs everything in one pass, as before.
pub(crate) fn run_block_ticks(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    let now = region.tick.game_time();
    let cached = cache_usable(region);
    let mut first = true;
    loop {
        let prior = region.crafted_maps.len();
        let (outcome, stop) = {
            let (mut level, ticks, cache) = region.block_level_with_cache();
            let cache = cached.then_some(cache);
            if std::mem::take(&mut first) {
                mc_bamboo_blocks::run_due_ticks_until_command(&mut level, ticks, now, cache)
            } else {
                mc_bamboo_blocks::resume_due_ticks(&mut level, ticks, now, cache)
            }
        };
        if region.crafted_maps.len() > prior {
            let maps = region.crafted_maps[prior..].to_vec();
            port.submit(region, crate::global_port::GlobalEffect::InsertMaps(maps));
        }
        send_effects(region, None, &outcome.effects);
        let Some(due) = stop else {
            return;
        };
        // 命令方块的一次执行在方块层之外，这里补上触发的边界，细看这一刻时才算得到它。
        // A command block runs outside the block layer: mark its trigger here so a survey
        // tick can time it.
        let timed = region.profiler.chunk_timing_enabled();
        if timed {
            region
                .profiler
                .observe_trigger(Observation::TriggerBegin(Trigger::ScheduledTick {
                    pos: due.pos,
                    kind: due.state.block_id(),
                }));
        }
        crate::command_block::tick(port, region, due.pos, due.state);
        if timed {
            region.profiler.observe_trigger(Observation::TriggerEnd);
        }
    }
}

/// 红石缓存开着，而且岛上没人监听方块逻辑里的世界方块事件：命中的触发直接重放结果，
/// 不会经过事件点。只由玩家动作分发的位不影响缓存。
///
/// The redstone cache is on and nobody on the island listens for world block events raised
/// inside block logic; a cache hit replays its writes without reaching the event points.
/// Bits raised only by player actions leave the cache alone.
fn cache_usable(region: &Region) -> bool {
    region.redstone_cache.config().enabled && region.entities.hooks.allows_redstone_cache()
}

/// `ServerLevel.runBlockEvents`：随机刻之后、实体之前。
///
/// `ServerLevel.runBlockEvents`: after random ticks, before entities.
pub(crate) fn run_block_events(region: &mut Region) {
    if cache_usable(region) {
        let now = region.tick.game_time();
        let (mut level, ticks, cache) = region.block_level_with_cache();
        let outcome =
            mc_bamboo_blocks::run_block_event_phase_with_cache(&mut level, ticks, Some(cache), now);
        send_effects(region, None, &outcome.effects);
        return;
    }
    let (mut level, ticks) = region.block_level();
    let outcome = mc_bamboo_blocks::run_block_event_phase(&mut level, ticks);
    send_effects(region, None, &outcome.effects);
}

/// `Level.tickBlockEntities`：实体之后。
///
/// `Level.tickBlockEntities`: after entities.
pub(crate) fn run_block_entity_ticks(region: &mut Region) {
    // 区块能不能跑方块逻辑变了：睡着的熔炉按公式推进到这一刻并结束睡眠，
    // 下一刻从原进度重新算日程。官方在不能 tick 的刻根本不跑，所以这是暂停，
    // 不是把冻结期间的事件攒起来补跑。
    let changes = region.tick_levels.take_block_tick_changes();
    if !changes.is_empty() {
        let (mut level, _) = region.block_level();
        for (chunk, ticks) in changes {
            level.set_chunk_block_entity_ticking(chunk, ticks);
        }
    }
    let now = region.tick.game_time();
    let cached = cache_usable(region);
    let (mut level, ticks, cache) = region.split_level(true);
    let cache = cached.then_some(cache);
    let outcome = mc_bamboo_blocks::run_block_entity_tick_with_cache(&mut level, ticks, now, cache);
    send_effects(region, None, &outcome.effects);
}

fn prepare_entity_ticks(region: &mut Region) {
    if !region.tick_levels.rider_origins.is_empty() {
        region.tick_levels.rider_origins.retain(|&uid, (chunk, _)| {
            !region.chunks.is_loaded(*chunk)
                && region.entities.public_at(uid).is_some_and(|rider| {
                    rider.vehicle.is_some() && rider.chunk_position() == *chunk
                })
        });
    }
    // 把骑在矿车里的第一玩家乘客的方向按键同步进矿车，供 `OldMinecartBehavior.moveAlongTrack` 读。
    // Sync each riding player's `getLastClientMoveIntent` onto its minecart before entity ticks.
    sync_minecart_rider_intents(region);
}

/// 只有带命令矿车的岛需要在激活点交还世界。返回实际使用的计时分类。
/// Only islands with command carts need to yield at activation. Return the actual timing mode.
pub(crate) fn run_island_entities(
    port: &mut crate::global_port::GlobalPort<'_>,
    entity_threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> bool {
    use crate::global_port::GlobalPort;
    use mc_bamboo_data::registries::entity_type;
    if region
        .entities
        .uids_of_type(entity_type::COMMAND_BLOCK_MINECART)
        .next()
        .is_some()
    {
        if region.hook_mask & mc_bamboo_plugin::abi::PRECISE_ENTITY_EVENTS != 0 {
            region
                .entities
                .hooks
                .clone()
                .scope(|| tick_with_command_carts(port, region));
        } else {
            tick_with_command_carts(port, region);
        }
        return true;
    }
    let tick = |region: &mut Region| run_entity_ticks_with_mode(entity_threads, region, pool);
    let (activations, precise) = match port {
        GlobalPort::Direct(global) => {
            crate::advancement_rewards::with_authority(global, region, tick)
        }
        GlobalPort::Queued(_) => tick(region),
    };
    for activation in activations {
        crate::minecart_command::perform(port, region, activation);
    }
    precise
}

fn player_vehicle_roots(region: &Region) -> Vec<i32> {
    let mut roots: Vec<_> = region
        .players
        .values()
        .filter_map(|p| p.riding.vehicle)
        .map(|v| crate::riding::root_vehicle(region, v))
        .collect();

    roots.sort_unstable();
    roots.dedup();
    roots
}

fn tick_with_command_carts(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    use crate::global_port::GlobalPort;
    let mut cursor = None;
    loop {
        let mut step = |region: &mut Region| {
            let mut roots = None;
            if cursor.is_none() {
                prepare_entity_ticks(region);
                if !region.global.ticking.runs_normally {
                    let vehicles = player_vehicle_roots(region);
                    if vehicles.is_empty() {
                        crate::drops::pickup_nearby(region);
                        return (Vec::new(), None);
                    }
                    roots = Some(vehicles);
                }
            }
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let rows = cursor.get_or_insert_with(|| match roots {
                Some(vehicles) => world.begin_player_vehicle_ticks(vehicles),
                None => world.begin_entity_ticks(),
            });
            let activation = world.tick_until_cart_command(rows);
            let effects = world.into_effects();
            let nested = send_entity_effects(region, &effects);
            // 矿车指令只暂停实体遍历，拾取要等最后一段结束才执行一次。
            // A cart command only suspends the traversal. Pick up once after its final segment.
            if activation.is_none() {
                crate::drops::pickup_nearby(region);
            }
            (nested, activation)
        };
        // 执行命令前结束本段的进度奖励借用，命令本身需要同一份权威状态。
        // Release the reward loan before the command needs the same authority.
        let (nested, activation) = match port {
            GlobalPort::Direct(global) => {
                crate::advancement_rewards::with_authority(global, region, step)
            }
            GlobalPort::Queued(_) => step(region),
        };
        for activation in nested {
            crate::minecart_command::perform(port, region, activation);
        }
        let Some(activation) = activation else { return };
        crate::minecart_command::perform(port, region, activation);
    }
}

/// `EntityTickList.forEach`。计划刻里生成的实体这一步才第一次 tick。
///
/// 精确驱动（默认）整个阶段算完立刻落地，剖析器记为一段；并行驱动（`bamboo.toml` 里 `entity_threads ≥ 1`）
/// 拆成只读算阶段和落地阶段，剖析器分别记两段。开关存在 `World` 上，创建时读一次。
/// `pool` 是启动时建好、按刻派活的常驻线程池，所有岛共用一份。
///
/// `EntityTickList.forEach`. Entities spawned by scheduled ticks tick here for the first time.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn run_entity_ticks(
    entity_threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> Vec<mc_bamboo_blocks::entity::minecart::CommandActivation> {
    run_entity_ticks_with_mode(entity_threads, region, pool).0
}

/// 同时交回实际使用的计时分类。 / Return the actual timing category with the tick result.
pub(crate) fn run_entity_ticks_with_mode(
    entity_threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> (
    Vec<mc_bamboo_blocks::entity::minecart::CommandActivation>,
    bool,
) {
    use mc_bamboo_plugin::abi::{
        ENTITY_TABLE_EVENTS, ORDERED_ENTITY_EVENTS, PRECISE_ENTITY_EVENTS,
    };
    if region.hook_mask & (PRECISE_ENTITY_EVENTS | ORDERED_ENTITY_EVENTS | ENTITY_TABLE_EVENTS) != 0
        || region.extended_hooks.requires_entity_scope()
    {
        return run_listened_entity_ticks(entity_threads, region, pool);
    }
    (
        run_owned_entity_ticks::<false>(entity_threads, region, pool),
        entity_threads == 0,
    )
}

#[cold]
#[inline(never)]
fn run_listened_entity_ticks(
    entity_threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> (
    Vec<mc_bamboo_blocks::entity::minecart::CommandActivation>,
    bool,
) {
    use mc_bamboo_blocks::entity::hooks::{ORDERED_COMMIT, ORDERED_COMPUTE};
    if entity_threads == 0
        || region.hook_mask & mc_bamboo_plugin::abi::PRECISE_ENTITY_EVENTS != 0
        || region.extended_hooks.requires_precise()
    {
        let hooks = region.entities.hooks.clone();
        return (
            hooks.scope(|| run_owned_entity_ticks::<false>(0, region, pool)),
            true,
        );
    }
    // 27、28 从实体表分发。算阶段的转化须照常排队，不能在私有行上接纳替身。
    // Admission and removal use the live table. Compute must still queue conversions.
    let mask = region.entities.hooks.mask & (ORDERED_COMPUTE | ORDERED_COMMIT);
    if mask == 0 {
        return (
            run_owned_entity_ticks::<false>(entity_threads, region, pool),
            false,
        );
    }
    let mut hooks = region.entities.hooks.clone();
    hooks.mask = mask;
    let effects = hooks.scope(|| {
        if mask & ORDERED_COMPUTE == 0 {
            run_owned_entity_ticks::<false>(entity_threads, region, pool)
        } else {
            run_owned_entity_ticks::<true>(entity_threads, region, pool)
        }
    });
    (effects, false)
}

fn run_owned_entity_ticks<const ORDERED: bool>(
    entity_threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> Vec<mc_bamboo_blocks::entity::minecart::CommandActivation> {
    prepare_entity_ticks(region);
    let activations = if !region.global.ticking.runs_normally {
        let roots = player_vehicle_roots(region);
        if roots.is_empty() {
            Vec::new()
        } else {
            let (mut level, ticks) = region.entity_level();
            let outcome = mc_bamboo_blocks::run_player_vehicle_ticks(&mut level, ticks, roots);
            send_entity_effects(region, &outcome.effects)
        }
    } else if entity_threads == 0 {
        let (mut level, ticks) = region.entity_level();
        let outcome = mc_bamboo_blocks::run_entity_tick(&mut level, ticks);
        send_entity_effects(region, &outcome.effects)
    } else {
        parallel_entity_ticks_inner::<ORDERED>(entity_threads, region, pool)
    };
    // 拾取在连接刻的 ServerPlayer.doTick，晚于 ServerLevel.tick 中全部实体的移动。
    // The connection calls ServerPlayer.doTick after every entity has moved in ServerLevel.tick.
    crate::drops::pickup_nearby(region);
    activations
}

/// 把在线骑着矿车且是第一位乘客的玩家的 `getLastClientMoveIntent()` 写到矿车的
/// `rider_intent` 里。矿车自己没有玩家控制者，由服务端 `OldMinecartBehavior` 驱动。
///
/// Push each online first-passenger player's `getLastClientMoveIntent()` onto
/// their minecart so server-side `OldMinecartBehavior` can apply it.
fn sync_minecart_rider_intents(region: &mut Region) {
    let riders: Vec<(i32, mc_bamboo_blocks::entity::EntityUid, Vec3)> = region
        .players
        .iter()
        .filter_map(|(&id, player)| {
            let vehicle = player.riding.vehicle?;
            let intent = crate::entity_sync::last_client_move_intent(
                player.sync.last_input_flags,
                player.yaw,
            );
            Some((id.0, vehicle, intent))
        })
        .collect();
    for (player_uid, vehicle, intent) in riders {
        region.entities.with_mut(vehicle, |entity| {
            if let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind {
                cart.rider_intent = if entity.passengers.first() == Some(&player_uid) {
                    intent
                } else {
                    Vec3::default()
                };
            }
        });
    }
}

#[cfg(test)]
thread_local! {
    /// 测试专用：这条线程上建过几次自己的实体工作池。
    ///
    /// Test only: how many entity worker pools this thread has built for itself.
    static LOCAL_POOLS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 测试专用：这条线程上建过几次自己的实体工作池。
///
/// Test only: how many entity worker pools this thread has built for itself.
#[cfg(test)]
pub(crate) fn local_entity_pools_built() -> usize {
    LOCAL_POOLS_BUILT.with(std::cell::Cell::get)
}

/// 这条线程自己的实体工作池。
///
/// A thread's own entity worker pool.
type LocalPool = std::rc::Rc<mc_bamboo_blocks::entity::parallel::WorkerPool>;

thread_local! {
    /// 这条线程自己的实体工作池和它的线程数（见 [`local_entity_pool`]）。包一层
    /// `ManuallyDrop`：线程本地的析构里不能收工作池（收的时候要等它的线程退出，Windows 上
    /// 线程本地析构是拿着加载器锁跑的，等别的线程退出会死锁）。要收的线程在自己结束之前
    /// 调 [`release_local_entity_pool`]；没调的，那几条空等着的线程留到进程结束。
    ///
    /// This thread's own entity worker pool and its thread count (see
    /// [`local_entity_pool`]), in a `ManuallyDrop`: a thread-local destructor
    /// must not tear the pool down (that joins its threads, and on Windows
    /// thread-local destructors run under the loader lock, where waiting for
    /// another thread to exit deadlocks). A thread that wants it torn down
    /// calls [`release_local_entity_pool`] before it ends; otherwise the idle
    /// workers stay until the process exits.
    static LOCAL_POOL: std::cell::RefCell<Option<(usize, std::mem::ManuallyDrop<LocalPool>)>> =
        const { std::cell::RefCell::new(None) };
}

/// 没有常驻池可用的线程自己的实体工作池：第一次用到时建好，之后每一刻复用，线程数变了
/// 才重建。分离驱动下岛的一刻在 tick 线程上跑，拿不到主控那份常驻池；每条 tick 线程各留
/// 一份，岛之间不共用（共用的话工作池里那把派活的锁会让一个卡死的岛堵住所有岛）。
///
/// The entity worker pool of a thread that has no shared pool at hand: built
/// on first use and reused every tick, rebuilt only when the thread count
/// changes. Under the detached drive an island's tick runs on a tick thread
/// and cannot reach the master's pool; every tick thread keeps its own, never
/// shared between islands (the pool's dispatch lock would let one stuck
/// island block all the others).
fn local_entity_pool(threads: usize) -> LocalPool {
    LOCAL_POOL.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((built_for, pool)) = slot.as_ref()
            && *built_for == threads
        {
            return LocalPool::clone(pool);
        }
        // 线程数变了：旧的那份在这里正常收掉。
        // The thread count changed: the old pool is torn down here, normally.
        if let Some((_, old)) = slot.take() {
            drop(std::mem::ManuallyDrop::into_inner(old));
        }
        #[cfg(test)]
        LOCAL_POOLS_BUILT.with(|built| built.set(built.get() + 1));
        let pool = LocalPool::new(
            mc_bamboo_blocks::entity::parallel::WorkerPool::new("bamboo-entity", threads)
                .unwrap_or_else(|error| panic!("could not start the entity worker pool: {error}")),
        );
        *slot = Some((
            threads,
            std::mem::ManuallyDrop::new(LocalPool::clone(&pool)),
        ));
        pool
    })
}

/// 借用当前线程常驻的实体工作池运行纯只读并行任务（如批量区块编码）。
/// 与实体算阶段共用同一份线程本地池，不额外起线程。
///
/// Borrow this thread's resident entity worker pool for pure read-only parallel
/// work (such as batch chunk encoding), sharing the same thread-local pool with
/// the entity compute phase without spawning extra threads.
pub(crate) fn with_local_entity_pool<R>(
    threads: usize,
    f: impl FnOnce(&mc_bamboo_blocks::entity::parallel::WorkerPool) -> R,
) -> R {
    let pool = local_entity_pool(threads);
    f(&pool)
}

/// 收掉这条线程自己的实体工作池，等它的线程退出。岛的 tick 线程在结束之前调它。
///
/// Tear down this thread's own entity worker pool and wait for its threads.
/// An island tick thread calls it before it ends.
pub(crate) fn release_local_entity_pool() {
    let old = LOCAL_POOL.with(|slot| slot.borrow_mut().take());
    if let Some((_, pool)) = old {
        drop(std::mem::ManuallyDrop::into_inner(pool));
    }
}

/// 并行驱动的两段：算阶段只读区块表和实体表，落地阶段重新构造 `RegionLevel` 和 `World`。
///
/// 齐步驱动传启动时建好的常驻池；分离驱动下岛的 tick 线程和直接调这段的测试没有池，
/// 用这条线程自己留的那一份（[`local_entity_pool`]；`threads = 1` 时池里一条后台线程也
/// 不起）。
///
/// Lockstep passes the pool built at start-up; an island tick thread under
/// the detached drive, and tests calling this directly, have none and use the
/// calling thread's own ([`local_entity_pool`]; with `threads = 1` it has no
/// background thread at all).
#[cfg(test)]
pub(crate) fn parallel_entity_ticks(
    threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> Vec<mc_bamboo_blocks::entity::minecart::CommandActivation> {
    parallel_entity_ticks_inner::<false>(threads, region, pool)
}

fn parallel_entity_ticks_inner<const ORDERED: bool>(
    threads: usize,
    region: &mut Region,
    pool: Option<&mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> Vec<mc_bamboo_blocks::entity::minecart::CommandActivation> {
    use mc_bamboo_blocks::entity::parallel::{
        commit_before_pathfinding, compute, finish_replayed_paths,
    };

    let owned_pool = match pool {
        Some(_) => None,
        None => Some(local_entity_pool(threads)),
    };
    let executor = pool
        .or(owned_pool.as_deref())
        .expect("上面二选一必有执行器");

    region.entities.begin_tick();
    sample_cube_signals(region);
    let (computed, _melee) = with_entity_view(region, |view, entities| {
        if ORDERED {
            let (result, _candidates, _replays) =
                mc_bamboo_blocks::entity::parallel::compute_with_decisions(
                    view, entities, executor,
                );
            (result, (_candidates, _replays))
        } else {
            (compute(view, entities, executor), (0, 0))
        }
    });
    #[cfg(test)]
    if ORDERED {
        region.profiler.melee_preflight = _melee;
    }
    region.profiler.lap(crate::profiler::Phase::EntityCompute);
    let (effects, deferred_paths) = {
        let (mut level, ticks) = region.entity_level();
        level.melee_player_side = level.player_side.take();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let deferred = commit_before_pathfinding(computed, &mut world, executor);
        (world.drain_effects(), deferred)
    };
    if deferred_paths {
        with_entity_view(region, |view, entities| {
            finish_replayed_paths(view, entities, executor)
        });
    }
    let activations = send_entity_effects(region, &effects);
    region.profiler.lap(crate::profiler::Phase::EntityCommit);
    activations
}

// `SulfurCube.tick` 在移动前读一次信号。只给能点燃的个体采样，复用完整的红石查询。
// `SulfurCube.tick` reads power before movement. Sample only eligible cubes with the full signal query.
fn sample_cube_signals(region: &mut Region) {
    use mc_bamboo_blocks::entity::{KindState, mob::sulfur_cube};
    use mc_bamboo_data::registries::entity_type;

    let signals = &mut region.cube_signals;
    signals.clear();
    let entities = &region.entities;
    for uid in entities.uids_of_type(entity_type::SULFUR_CUBE) {
        if let Some(row) = entities.row_of(uid).and_then(|i| entities.row_at(i))
            && let KindState::Mob(mob) = &row.state.kind
            && sulfur_cube::can_explode(mob)
        {
            signals.push((BlockPos::containing(row.public.position), 0));
        }
    }
    if signals.is_empty() {
        return;
    }
    let mut signals = mem::take(signals);
    signals.sort_unstable_by_key(|&(pos, _)| pos);
    signals.dedup_by_key(|(pos, _)| *pos);
    let (mut level, ticks) = region.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    for (pos, signal) in &mut signals {
        *signal = world.best_own_or_neighbour_signal(*pos);
    }
    region.cube_signals = signals;
}

pub(crate) fn with_entity_view<R>(
    region: &mut Region,
    run: impl FnOnce(
        &crate::entity_view::EntityBlockView<'_, '_>,
        &mut mc_bamboo_blocks::entity::Entities,
    ) -> R,
) -> R {
    use mc_bamboo_blocks::entity::view::ViewFacts;
    let game_time = region.tick.game_time();
    let entity_rules = region.entity_game_rules();
    let Region {
        chunks,
        poi,
        entities,
        block_entities,
        cube_signals,
        containers,
        block_items,
        global,
        tick_levels,
        players,
        block_change_stamp,
        raids,
        facts: dimension,
        game_event_listeners,
        dragon_fight,
        ..
    } = &mut *region;
    let player_views = crate::player::player_views(&*players, &global.scoreboard);
    let player_blocks = crate::player_move::PlayerBlocks::new(chunks, block_entities);
    let climbing_players = players
        .values()
        .filter(|player| crate::player_glide::on_climbable_for_push(player, &player_blocks))
        .map(|player| player.id.0)
        .collect();
    let player_sleeps = crate::player::player_sleeps(players);
    let block_entity_shapes = crate::entity_view::block_entity_shapes(chunks, block_entities);
    // `getRaidAt` 的快照：队长还在不在按算阶段开头的实体表判断，和精确驱动
    // `RegionLevel::raid_at` 同一套字段。
    // The `getRaidAt` snapshot: whether a leader is still there follows the entity
    // table at the start of the compute phase, with the same fields as the precise
    // driver's `RegionLevel::raid_at`.
    let raid_views = raids.views(|uid| {
        entities
            .public_at(uid)
            .is_some_and(|public| !public.removed)
    });
    let facts = ViewFacts {
        debug_paths: game_event_listeners.debug.as_ref().is_some_and(|d| d.paths),
        debug_intersections: game_event_listeners
            .debug
            .as_ref()
            .is_some_and(|d| d.intersections),
        min_y: chunks.height().min_y(),
        max_y: chunks.height().max_y(),
        rules: entity_rules,
        difficulty: global.difficulty as i32,
        sky_darken: global.sky_darken,
        villager_activity: global.villager_activity,
        baby_villager_activity: global.baby_villager_activity,
        game_time,
        weather: global.block_weather,
        clock_ticks: global.clock.total_ticks,
        timelines: global.timelines,
        monsters_burn: global
            .timelines
            .monsters_burn_in(dimension, global.clock.total_ticks),
        sea_level: crate::natural_spawn::sea_level_of(global),
        ..ViewFacts::default()
    };
    let read_only = crate::entity_view::ReadOnlyWorld {
        chunks,
        global,
        biomes: crate::biome_lookup::LevelBiomes::new(chunks, &global.world_gen),
        poi,
        tick_levels,
        facts,
        dimension,
        block_entities: block_entities.lookup(),
        cube_signals,
        open_shulker_boxes: block_entity_shapes.open_shulker_boxes,
        moving_piston_shapes: block_entity_shapes.moving_piston_shapes,
        shulker_box_shapes: block_entity_shapes.shulker_box_shapes,
        containers,
        block_items,
        block_change_stamp: block_change_stamp.get(),
        world_border: global.world_border.clone(),
        players: player_views,
        climbing_players,
        player_inventories: players
            .iter()
            .map(|(id, player)| (id.0, &player.inventory))
            .collect(),
        player_sleeps,
        scoreboard: &global.scoreboard,
        pvp: global.rules.bool(mc_bamboo_data::gamerules::PVP),
        raids: raid_views,
        dragon_fight: dragon_fight
            .as_deref()
            .map(crate::dragon_fight::DragonFight::view),
    };
    // 几条工作线程共享这一份；每批任务另在自己的线程上开一份记住上一个区块的视图
    // （`BlockSource::with_batch_source`），都只活在算阶段里。
    // The workers share this view; every batch of jobs opens its own
    // last-chunk view on its thread. Both live only for the compute phase.
    let view = crate::entity_view::EntityBlockView::new(crate::entity_view::WorldReads::shared(
        &read_only,
    ));
    run(&view, entities)
}

fn send_entity_effects(
    region: &mut Region,
    effects: &[Effect],
) -> Vec<mc_bamboo_blocks::entity::minecart::CommandActivation> {
    send_effects(region, None, effects);
    // 过门的实体按实体阶段的顺序离开。
    // Entities passing through portals depart in entity-phase order.
    for effect in effects {
        match *effect {
            Effect::NetherPortalTransit { entity, entry } => {
                crate::nether_portal::send_entity_through(region, entity, entry);
            }
            Effect::EndPortalTransit { entity } => {
                crate::end_portal::send_entity_through(region, entity);
            }
            Effect::EndGatewayTransit { entity, entry } => {
                crate::end_gateway::send_entity_through(region, entity, entry);
            }
            _ => {}
        }
    }
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::RunMinecartCommand(activation) => Some(*activation),
            _ => None,
        })
        .collect()
}

/// 计划刻之后：先对全部区块跑官方的 `tickThunder`，再对全部区块跑 `tickChunk`。
///
/// 官方 `ServerChunkCache.tickChunks` 的 `tickSpawningChunk`（里面是 `ServerLevel.tickThunder`）
/// 和 `forEachBlockTickingChunk`（里面是 `tickChunk`）是两个独立的循环。Bamboo 按坐标顺序
/// 遍历，官方按哈希顺序并打乱前者，这是已有的差异。
///
/// `spawning` 是同一刻自然刷怪阶段收集的刷怪区块（[`crate::natural_spawn::tick`] 的返回值），
/// 有就直接拿来累加居住时间，没有才在这里收集。
///
/// `spawning` is the spawning-chunk list the natural-spawn stage collected this tick
/// (what [`crate::natural_spawn::tick`] returns); the inhabited time is incremented
/// from it when present and collected here otherwise.
pub(crate) fn run_random_ticks(region: &mut Region, spawning: Option<Vec<ChunkPos>>) {
    // `tickSpawningChunk` 第一句是 `incrementInhabitedTime`，在 `tickThunder` 之前。
    // 官方只在 `TickRateManager.runsNormally()` 时走到这里。
    // 累加只写 ChunkStore 的单独一张表，不换区块版本、不进存盘集合。
    let inhabited = match spawning {
        Some(chunks) => {
            // 复用的前提是刷怪没改加载、等级、玩家和规则：debug 构建逐刻核对。
            // Reuse assumes spawning changed no loading, levels, players or rules;
            // debug builds check it every tick.
            #[cfg(debug_assertions)]
            {
                let mut sorted = chunks.clone();
                sorted.sort_unstable();
                assert_eq!(
                    sorted,
                    crate::natural_spawn::inhabited_time_chunks(region),
                    "刷怪阶段交来的列表和重新收集的不同"
                );
            }
            chunks
        }
        None => crate::natural_spawn::inhabited_time_chunks(region),
    };
    for chunk in inhabited {
        region.chunks.increment_inhabited_time(chunk);
    }
    let chunks = random_ticking_chunks(region);
    // 从这里到末尾写的方块、排的刻都算自然生长，等自动保存那一刻再存；在此之前排的刻先记成
    // 平常的改动。官方的计划刻增删本来不标脏。
    // Blocks written and ticks scheduled from here to the end are growth, saved at the autosave
    // tick; ticks scheduled earlier are first recorded as ordinary changes.
    note_tick_changes(region);
    region.dirty.set_growing(true);
    let outer = region.block_changes.blame(Blame {
        cause: Cause::Growth,
        actor: Who::Nobody,
    });
    // 整个阶段只建一个方块世界，效果攒到阶段末尾一起发（计划刻阶段同样如此）：
    // 每个区块各建一次 `RegionLevel` / `World` 是这一段的大头固定开销。取数顺序不变。
    // One block world for the whole phase, effects sent once at its end (like
    // the scheduled-tick phase): building a `RegionLevel` / `World` per chunk
    // was the main fixed cost here. The random draws are unchanged.
    //
    // 官方 `tickSpawningChunk` 只在下雨且打雷时调 `tickThunder`；晴天一个随机数都不取。
    // 这里先按天气快照短路，晴天连方块世界都不建。
    if region.global.block_weather.is_raining() && region.global.block_weather.is_thundering() {
        let (mut level, ticks) = region.block_level();
        let outcome = mc_bamboo_blocks::tick_thunder_chunks(&mut level, ticks, &chunks);
        send_effects(region, None, &outcome.effects);
    }
    // `ServerChunkCache.tickChunks` 把 `GameRules.RANDOM_TICK_SPEED` 传给 `tickChunk`。
    //
    // `ServerChunkCache.tickChunks` passes `GameRules.RANDOM_TICK_SPEED` to `tickChunk`.
    let speed = region.global.block_rules.random_tick_speed;
    let (mut level, ticks) = region.block_level();
    let outcome = mc_bamboo_blocks::tick_chunks(&mut level, ticks, &chunks, speed);
    send_effects(region, None, &outcome.effects);
    region.block_changes.blame(outer);
    note_tick_changes(region);
    region.dirty.set_growing(false);
}

/// 把计划刻增删过的区块记进改动标记。 / Record chunks whose scheduled ticks changed.
fn note_tick_changes(region: &mut Region) {
    for pos in region.block_ticks.take_dirty() {
        region.dirty.mark(pos);
    }
}

/// 已加载模式跑逐区块 tick 的区块：能跑方块逻辑、且模拟等级 ≤31（`random` 集合）。
/// 无限超平坦模式仍按每名玩家视距内的方形（每个位置都隐式存在，没有等级可用）。
///
/// 官方按 `Long2ByteOpenHashMap` 的哈希顺序遍历，这里按坐标排序。所有区块共用一个随机源，
/// 所以和官方逐位相同的只有单个区块，几个区块一起跑时每个区块拿到的随机数不一样，概率相同。
fn random_ticking_chunks(region: &Region) -> Vec<ChunkPos> {
    if region.tick_levels.enabled() {
        // 拷一份坐标：`block_level()` 后面要可变借用整个 region。
        return region.tick_levels.random_chunks().iter().copied().collect();
    }
    let radius = region.simulation_radius();
    let mut chunks = BTreeSet::new();
    for player in region.players.values() {
        let center = player.chunk_pos();
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                chunks.insert(ChunkPos::new(center.x + dx, center.z + dz));
            }
        }
    }
    chunks.into_iter().collect()
}

/// tick 第 8 阶段：每名玩家发 `block_changed_ack`。必须晚于第 5 阶段，`blocks-inventory.md` 4.3。
///
/// 一个包确认到最大的 sequence 为止的所有预测，所以每 tick 最多发一个。
pub(crate) fn send_block_changed_acks(region: &mut Region) {
    for player in region.players.values_mut() {
        let sequence = mem::replace(&mut player.prediction.pending_ack, NO_SEQUENCE);
        if sequence != NO_SEQUENCE {
            region.links.send(player.id, &BlockChangedAck { sequence });
        }
    }
}

/// 刻间一轮做完以后提前给 `players` 发确认，方块变化要已经发过。有一格转成延迟破坏、还没碎的
/// 玩家不发，留给下一刻：早确认只会让客户端把那格多闪回来一会儿。
///
/// After a round between ticks, acknowledge `players` early; the block
/// changes must have been sent already. A player with a delayed destroy still
/// pending is left to the next tick: an early acknowledgement would only flash
/// that block back for longer.
pub(crate) fn send_early_block_changed_acks(region: &mut Region, players: &[PlayerId]) {
    for id in players {
        let Some(player) = region.players.get_mut(id) else {
            continue;
        };
        if player.mining.breaks_later() {
            continue;
        }
        let sequence = mem::replace(&mut player.prediction.pending_ack, NO_SEQUENCE);
        if sequence != NO_SEQUENCE {
            region.links.send(*id, &BlockChangedAck { sequence });
        }
    }
}

/// 记下要确认的 sequence。拒绝操作时也要记，客户端的预测靠它结束。
///
/// 负数是畸形包，客户端不会发：踢掉发送者并返回 `false`，调用方要丢弃这个包。
fn record_sequence(region: &mut Region, id: PlayerId, sequence: i32) -> bool {
    if sequence < 0 {
        region
            .links
            .kick(id, &Component::translate(PACKET_ERROR, []));
        return false;
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.prediction.pending_ack = player.prediction.pending_ack.max(sequence);
    }
    true
}

/// 方块逻辑看到的这名玩家。
pub(crate) fn actor_of(player: &Player, id: PlayerId) -> Actor {
    let held = |hand| {
        let stack = player.inventory.held(hand);
        if stack.is_empty() {
            items::AIR
        } else {
            stack.item
        }
    };
    Actor {
        uid: id.0,
        uuid: *player.uuid.as_bytes(),
        position: player.position(),
        yaw: player.yaw,
        head_yaw: player.head_yaw,
        pitch: player.pitch,
        // 官方看的是按键，不是姿势，所以飞行时按着潜行键也算。
        secondary_use: player.sync.shift_key_down,
        main_hand: held(Hand::Main),
        off_hand: held(Hand::Off),
        eye_height: player.eye_height(),
        block_interaction_range: player.attributes.value(attribute::BLOCK_INTERACTION_RANGE),
        // `GameType.applyAbilities`：冒险模式和旁观模式不能建造。
        may_build: !matches!(player.game_mode, GameMode::Adventure | GameMode::Spectator),
        // `Player.preventsBlockDrops()` 看的是 `instabuild`，只有创造模式有。
        prevents_block_drops: matches!(player.game_mode, GameMode::Creative),
        // `ServerPlayer.canUseGameMasterBlocks`：`instabuild` 并且至少是游戏管理员。
        // 旁观模式的 `instant_build` 是假，所以旁观的 OP 也不能用调试棒和命令方块。
        //
        // `ServerPlayer.canUseGameMasterBlocks`: `instabuild` and at least gamemaster.
        // Spectator `instant_build` is false, so a spectator op cannot use the debug stick
        // or command blocks either.
        can_use_game_master_blocks: matches!(player.game_mode, GameMode::Creative)
            && player.permission_level >= permission::GAMEMASTERS,
        text_filtering: player.client.text_filtering_enabled,
        respawn: player.respawn.map(|spawn| (spawn.dim, spawn.pos)),
    }
}

/// 玩家能不能够到这个方块。`blocks-inventory.md` 6.1。
pub(crate) fn within_reach(player: &Player, pos: BlockPos) -> bool {
    within_block_interaction_range(
        player.position(),
        player.eye_height(),
        player.attributes.value(attribute::BLOCK_INTERACTION_RANGE),
        pos,
        REACH_BUFFER,
    )
}

/// `Player.isWithinBlockInteractionRange(pos, buffer)`：眼睛到方块单位立方体的距离。
pub(crate) fn within_block_interaction_range(
    position: Vec3,
    eye_height: f64,
    range: f64,
    pos: BlockPos,
    buffer: f64,
) -> bool {
    let Vec3 { x, y, z } = position;
    let axis = |low: i32, eye: f64| {
        let low = f64::from(low);
        (low - eye).max(eye - (low + 1.0)).max(0.0)
    };
    let dx = axis(pos.x, x);
    let dy = axis(pos.y, y + eye_height);
    let dz = axis(pos.z, z);
    let range = range + buffer;
    dx * dx + dy * dy + dz * dz < range * range
}

/// `player_action`：破坏方块、丢物品、交换主副手。`blocks-inventory.md` 3.1、第 5 章、8.3。
///
/// 只有四个破坏动作带真实的 sequence，其余动作不记 ack。
pub(crate) fn on_player_action(
    region: &mut Region,
    id: PlayerId,
    action: PlayerActionKind,
    pos: BlockPos,
    face: Direction,
    sequence: i32,
) {
    match action {
        PlayerActionKind::StartDestroyBlock
        | PlayerActionKind::ChangeDestroyDirection
        | PlayerActionKind::AbortDestroyBlock
        | PlayerActionKind::StopDestroyBlock => {
            if record_sequence(region, id, sequence) {
                mining::handle_block_break_action(region, id, action, pos, face);
            }
        }
        PlayerActionKind::DropAllItems => crate::drops::drop_held(region, id, true),
        PlayerActionKind::DropItem => crate::drops::drop_held(region, id, false),
        PlayerActionKind::SwapItemWithOffhand => inventory::swap_hands(region, id),
        PlayerActionKind::ReleaseUseItem => {
            // A lethal hit and release can arrive before the next use tick. Cancel a
            // retained bow or trident without firing it or spending ammunition.
            if region.players.get(&id).is_some_and(|player| player.dead) {
                crate::player_consume::stop_using_item(region, id);
                return;
            }
            crate::player_consume::release(region, id);
            crate::player_weapon::release(region, id);
        }
        PlayerActionKind::Stab => crate::player_attack::on_stab(region, id),
    }
}

fn send_pending_events(
    region: &mut Region,
    events: &(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>),
) {
    let mut pending = std::mem::take(&mut region.riding_global_effects);
    crate::entity_tracking::send_mob_events(
        &mut crate::global_port::GlobalPort::Queued(&mut pending),
        region,
        std::slice::from_ref(events),
    );
    region.riding_global_effects = pending;
}

fn send_departed_events(region: &mut Region, uid: i32) {
    if let Some(events) = region.entities.take_departed_events(uid) {
        send_pending_events(region, &(uid, events));
    }
}

fn end_tracking(region: &mut Region, uid: i32) {
    send_departed_events(region, uid);
    crate::entity_tracking::remove_tracked(region, uid);
}

/// 把方块逻辑留下的结果发出去。`initiator` 是发起动作的玩家，计划刻和容器开合没有发起者。
pub(crate) fn send_effects(region: &mut Region, initiator: Option<PlayerId>, effects: &[Effect]) {
    // 实体刻、方块刻里生物或方块打死玩家时图腾排下的随机传送，借用交回后在这里落地。
    // Totem random teleports queued when a mob or block killed a player inside an entity or
    // block tick land here, once the borrow is back.
    crate::player_totem::land_teleports(region, None);
    crate::menu::close_replaced(region);
    for effect in effects {
        match *effect {
            Effect::RunMinecartCommand(_)
            | Effect::NetherPortalTransit { .. }
            | Effect::EndPortalTransit { .. }
            | Effect::EndGatewayTransit { .. } => {}
            Effect::EndCrystalDestroyed {
                uid,
                uuid,
                pos,
                position,
                attacker,
            } => {
                crate::dragon_fight::crystal_destroyed(
                    region,
                    &crate::dragon_fight::CrystalDeath {
                        uuid,
                        uid,
                        pos,
                        position,
                        attacker,
                    },
                );
            }
            Effect::EnderDragonKilled {
                uuid,
                progress,
                ref name,
            } => {
                crate::dragon_fight::dragon_killed(region, uuid, progress, name.as_ref());
            }
            Effect::EnderDragonUpdated {
                uuid,
                progress,
                ref name,
            } => {
                crate::dragon_fight::dragon_updated(region, uuid, progress, name.as_ref());
            }
            Effect::DragonRespawnTry => crate::dragon_fight::try_respawn(region),
            Effect::EntityEvent { entity, event } => {
                let packet = mc_bamboo_protocol::packet::play::EntityEvent {
                    entity_id: entity,
                    event,
                };
                if let Some(player) = region.players.get(&PlayerId(entity)) {
                    region
                        .links
                        .send_entity_event(player.sync.seen_by(), Some(player.id), &packet);
                } else {
                    region.links.send_entity_event(
                        region.entity_tracking.viewers(entity),
                        None,
                        &packet,
                    );
                }
            }
            Effect::SpearDismountPlayer { target } => {
                crate::riding::stop_riding(region, PlayerId(target))
            }
            Effect::TakeItemEntity {
                item,
                taker,
                amount,
            } => {
                crate::entity_tracking::broadcast_take(region, item, PlayerId(taker), amount);
            }
            Effect::BoatBubbleEvent {
                entity,
                event,
                ref ejected,
            } => {
                // `Level.broadcastEntityEvent(boat, 71/72)`：只发给跟踪这艘船的
                // 玩家，再把 down 气泡柱甩下来的乘客按完整 `stopRiding` 落位。
                let packet = mc_bamboo_protocol::packet::play::EntityEvent {
                    entity_id: entity,
                    event,
                };
                region.links.send_entity_event(
                    region.entity_tracking.viewers(entity),
                    None,
                    &packet,
                );
                // `ejectPassengers()` 从后往前对每个乘客调 `stopRiding()`；载具名单
                // 由方块层清空，这里补乘客一侧的完整落位（摘关系、冷却、下船位置）。
                let vehicle_public = region.entities.public_at(entity).cloned();
                for &uid in ejected {
                    if uid < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
                        region.entities.enqueue_ejected_player(uid);
                    } else if let Some(vehicle) = &vehicle_public {
                        // 船载具：`AbstractBoat.getDismountLocationForPassenger` 用
                        // `getCollisionHorizontalEscapeVector` + `DismountHelper`，
                        // 生物乘客也走这一套，不能用 blocks 层的缺省落位。
                        //
                        // A boat uses `AbstractBoat.getDismountLocationForPassenger`
                        // (escape vector + DismountHelper) for mob passengers too,
                        // not the default block-layer dismount location.
                        crate::riding::rejects_ride(
                            region,
                            uid,
                            entity,
                            false,
                            mc_bamboo_blocks::entity::hooks::RideReason::Other,
                        );
                        let location = if matches!(
                            &vehicle.kind,
                            mc_bamboo_blocks::entity::KindPublic::Boat(_)
                        ) {
                            let mut params = None;
                            region.entities.with_mut(uid, |rider| {
                                params = Some((
                                    rider.dimensions,
                                    rider.y_rot,
                                    rider.fall_distance,
                                    rider.position.y,
                                ));
                            });
                            params.and_then(|(dimensions, yaw, fall_distance, bottom)| {
                                crate::riding::dismount::boat_dismount_location_for_mob(
                                    &region.chunks,
                                    &region.global.world_border,
                                    f64::from(dimensions.0),
                                    f64::from(dimensions.1),
                                    yaw,
                                    fall_distance,
                                    bottom,
                                    vehicle.position,
                                    1.375,
                                    vehicle.bounding_box().max_y,
                                )
                            })
                        } else {
                            None
                        };
                        region.entities.with_mut(uid, |rider| {
                            mc_bamboo_blocks::entity::riding::stop_riding_at(
                                rider, vehicle, None, location,
                            );
                        });
                    }
                }
            }
            Effect::PlayerShoulder { player, ref tag } => {
                // `ShoulderRidingEntity.setEntityOnShoulder`：把鹦鹉 NBT 存进玩家肩膀。
                let id = crate::inbound::PlayerId(player);
                if let Some(shouldered) = region.players.get_mut(&id) {
                    crate::player_shoulder::set_entity_on_shoulder(shouldered, tag.clone());
                }
            }
            Effect::Destroyed {
                pos,
                state,
                except_initiator,
            } => {
                // 方块实体已经按 `dropContents` 掉过物品，这里只收掉打开着的菜单留下的记录。
                container::on_block_destroyed(region, pos);
                let except = initiator.filter(|_| except_initiator);
                let event = LevelEvent::destroy_block(pos, state.0 as i32);
                send_level_event(region, except, pos, &event);
            }
            Effect::TorchBurnout { pos } => {
                let event = LevelEvent::redstone_torch_burnout(pos);
                send_level_event(region, None, pos, &event);
            }
            Effect::FilledBucket { item, hand } => {
                if let Some(id) = initiator {
                    inventory::give_filled_result(region, id, hand, ItemStack::new(item, 1), true);
                    // `BucketItem.use` 拿到满桶之后，服务端触发 FILLED_BUCKET。
                    crate::advancement_triggers::record(
                        region,
                        id,
                        "minecraft:filled_bucket",
                        serde_json::json!({"item": item_name_of(item)}),
                    );
                }
            }
            Effect::EmptiedBucket { hand } => {
                let Some(id) = initiator else {
                    continue;
                };
                // 创造模式交还手里原来的那一堆，`contains` 为真，什么也不加。
                // Creative mode hands back the stack already held. `contains` is true, so nothing is added.
                let replacement = {
                    let Some(player) = region.players.get(&id) else {
                        continue;
                    };
                    if player.game_mode == GameMode::Creative {
                        player.inventory.held(hand).clone()
                    } else {
                        ItemStack::new(items::BUCKET, 1)
                    }
                };
                inventory::give_filled_result(region, id, hand, replacement, true);
            }
            Effect::BoneMealUsed { pos } => {
                let event = LevelEvent {
                    event: BONE_MEAL_EVENT,
                    pos,
                    data: BONE_MEAL_PARTICLES,
                    global: false,
                };
                send_level_event(region, None, pos, &event);
            }
            // `markUpdated` 的 `sendBlockUpdated`：方块没变，广播阶段照样重发这一格。
            Effect::SignChanged { pos } => region.block_changes.changed.push(pos),
            Effect::FallingBlockLanded { entity, pos, state } => {
                region.entity_tracking.remove_with_landing(
                    entity,
                    &mut region.links,
                    Some(block_update(pos, state.0)),
                );
            }
            Effect::FallingBlockData { pos, ref data } => {
                crate::region::block_entity_cell::merge_falling_block_data(region, pos, data);
            }
            Effect::SignWaxed { pos } => {
                let event = LevelEvent::wax_on_sign(pos);
                send_level_event(region, None, pos, &event);
            }
            // 活塞伸出、收回的动画。官方广播给 64 格内的所有玩家，发起者也要。
            Effect::BlockEvent {
                pos,
                block,
                param_a,
                param_b,
            } => {
                let block = i32::try_from(block).expect("方块注册表 ID 放得进 i32");
                send_level_event(
                    region,
                    None,
                    pos,
                    &BlockEvent {
                        pos,
                        block,
                        param_a,
                        param_b,
                    },
                );
            }
            // `openTextEdit` 只给登记的编辑者发，它一定就是发起者。
            Effect::OpenSignEditor { pos, slot } => {
                if let Some(id) = initiator {
                    region.links.send(id, &OpenSignEditor { pos, slot });
                }
            }
            Effect::EntitySound(event) => {
                #[cfg(any(test, feature = "oracle-samples"))]
                region.sound_effects.push(effect.clone());
                let seed = region.sound_seed_generator.source().next_long();
                send_entity_sound(region, event, seed);
            }
            Effect::SignClickCommands {
                pos,
                slot,
                filtering,
            } => {
                if let Some(id) = initiator {
                    crate::sign::run_click_commands(region, id, pos, slot, filtering);
                }
            }
            Effect::Sound {
                sound,
                source,
                x,
                y,
                z,
                volume,
                pitch,
                except_initiator,
                seed,
            } => {
                // 只有单测和对拍回放会取走这份记录；正式构建不收，免得每个音效都克隆一份、
                // 越攒越多。
                // Only unit tests and the oracle replays drain this record; production builds
                // skip it so every sound is not cloned into an ever-growing list.
                #[cfg(any(test, feature = "oracle-samples"))]
                region.sound_effects.push(effect.clone());
                let except = initiator.filter(|_| except_initiator);
                let packet = Sound {
                    sound,
                    inline: None,
                    source,
                    x,
                    y,
                    z,
                    volume,
                    pitch,
                    seed: seed.unwrap_or_else(|| region.sound_seed_generator.source().next_long()),
                };
                send_sound(region, except, &packet);
            }
            Effect::InlineSound {
                except_initiator,
                ref id,
                range,
                source,
                position,
                volume,
                pitch,
            } => {
                let packet = Sound {
                    sound: 0,
                    inline: Some(id.clone()),
                    source,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    volume,
                    pitch,
                    seed: region.sound_seed_generator.source().next_long(),
                };
                send_ranged_sound(
                    &region.players,
                    &mut region.links,
                    initiator.filter(|_| except_initiator),
                    &packet,
                    range,
                );
            }
            Effect::Explode {
                center,
                radius,
                block_count,
                ref hit_players,
                is_small,
                play_sound,
                source_type,
                style,
            } => {
                apply_explosion_hits(region, hit_players, source_type);
                send_explode(
                    region,
                    center,
                    radius,
                    block_count,
                    hit_players,
                    is_small,
                    play_sound,
                    style,
                );
            }
            Effect::ResolveThrownPickup {
                thrower,
                ref stack,
                entity: (uid, kind),
            } => {
                let payload = serde_json::json!({
                    "item": crate::advancement_triggers::item_stack_json(stack),
                    "entity": crate::advancement_triggers::descriptor_of(region, uid, kind),
                });
                region
                    .remote_advancements
                    .push(crate::advancement_rewards::Remote::Pickup(
                        uuid::Uuid::from_bytes(thrower),
                        payload,
                    ));
            }
            Effect::Advancement { player, ref event } => {
                crate::advancement_triggers::record_block_event(region, player, event);
            }
            Effect::LevelEvent {
                event,
                pos,
                data,
                except_initiator,
            } => {
                let except = initiator.filter(|_| except_initiator);
                let packet = LevelEvent {
                    event,
                    pos,
                    data,
                    global: false,
                };
                send_level_event(region, except, pos, &packet);
            }
            Effect::GlobalLevelEvent { event, pos, data } => {
                send_global_level_event(region, event, pos, data);
            }
            Effect::BlockParticles {
                particle,
                state,
                position,
                offset,
                speed,
                count,
            } => {
                // `BlockParticleOption`：粒子类型后面跟方块状态 ID。
                // `BlockParticleOption`: the particle type, then the block state id.
                let mut options = Vec::new();
                mc_bamboo_protocol::codec::write_varint(&mut options, particle);
                mc_bamboo_protocol::codec::write_varint(&mut options, state.0 as i32);
                let packet = mc_bamboo_protocol::packet::play::LevelParticles {
                    options: &options,
                    override_limiter: false,
                    always_show: false,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: offset.x as f32,
                    y_dist: offset.y as f32,
                    z_dist: offset.z as f32,
                    max_speed: [speed; 3],
                    count,
                    randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                };
                crate::entity_tracking::send_particle_frames(
                    region,
                    &encode_frames(&packet),
                    position,
                );
            }
            Effect::OptionParticles {
                ref options,
                position,
                offset,
                speed,
                count,
            } => {
                let packet = mc_bamboo_protocol::packet::play::LevelParticles {
                    options,
                    override_limiter: false,
                    always_show: false,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: offset.x as f32,
                    y_dist: offset.y as f32,
                    z_dist: offset.z as f32,
                    max_speed: [speed; 3],
                    count,
                    randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                };
                crate::entity_tracking::send_particle_frames(
                    region,
                    &encode_frames(&packet),
                    position,
                );
            }
            Effect::Particles {
                particle,
                position,
                offset,
                speed,
                count,
            } => {
                let mut options = Vec::new();
                mc_bamboo_protocol::codec::write_varint(&mut options, particle);
                let packet = mc_bamboo_protocol::packet::play::LevelParticles {
                    options: &options,
                    override_limiter: false,
                    always_show: false,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: offset.x as f32,
                    y_dist: offset.y as f32,
                    z_dist: offset.z as f32,
                    max_speed: [speed; 3],
                    count,
                    randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                };
                crate::entity_tracking::send_particle_frames(
                    region,
                    &encode_frames(&packet),
                    position,
                );
            }
            Effect::TrailParticle {
                position,
                forced,
                target,
                color,
                duration,
            } => {
                // TrailParticleOption.STREAM_CODEC：目标点三个 double、颜色 int、时长 VarInt。
                // TrailParticleOption.STREAM_CODEC: target as three doubles, color int, duration VarInt.
                let mut options = Vec::new();
                mc_bamboo_protocol::codec::write_varint(
                    &mut options,
                    mc_bamboo_data::registries::particle_type::TRAIL,
                );
                for value in [target.x, target.y, target.z] {
                    mc_bamboo_protocol::codec::write_f64(&mut options, value);
                }
                mc_bamboo_protocol::codec::write_i32(&mut options, color);
                mc_bamboo_protocol::codec::write_varint(&mut options, duration);
                let packet = mc_bamboo_protocol::packet::play::LevelParticles {
                    options: &options,
                    override_limiter: forced,
                    always_show: forced,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: 0.0,
                    y_dist: 0.0,
                    z_dist: 0.0,
                    max_speed: [0.0; 3],
                    count: 1,
                    randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                };
                crate::entity_tracking::send_particle_frames_in_range(
                    region,
                    &encode_frames(&packet),
                    position,
                    if forced { 512.0 } else { 32.0 },
                );
            }
            // 音符盒的声音在方块事件里算好了，这里换成音效包。粒子仍靠方块事件。
            Effect::NoteBlockPlayed {
                pos,
                instrument,
                pitch,
                seed,
                custom,
                ..
            } => {
                let inline = custom.map(mc_bamboo_blocks::custom_sound_name);
                let packet = Sound {
                    sound: if inline.is_some() {
                        0
                    } else {
                        i32::from(instrument.sound())
                    },
                    inline,
                    source: sounds::RECORDS,
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 0.5,
                    z: f64::from(pos.z) + 0.5,
                    volume: 3.0,
                    pitch,
                    seed,
                };
                send_sound(region, None, &packet);
            }
            // `levelEvent(1500)`：客户端播堆肥的粒子和声音。升级了数据是 1，没升级是 0。
            Effect::ComposterFill { pos, success } => {
                let event = LevelEvent {
                    event: COMPOSTER_FILL_EVENT,
                    pos,
                    data: i32::from(success),
                    global: false,
                };
                send_level_event(region, None, pos, &event);
            }
            // 翻页的声音发给附近所有人，包括翻页的那名玩家。
            // The page-turn sound goes to everyone nearby, including the player who turned it.
            Effect::PageTurned { pos } => {
                let event = LevelEvent {
                    event: LECTERN_PAGE_TURN_EVENT,
                    pos,
                    data: 0,
                    global: false,
                };
                send_level_event(region, None, pos, &event);
            }
            // 穿上的格子已经写进物品栏。本人收 `container_set_slot`，附近的人靠之后的装备同步。
            //
            // The slot is already written. This player gets `container_set_slot`. Nearby viewers
            // see it on the later equipment sync.
            Effect::DispenserEquipped {
                entity_id,
                menu_slot,
            } => {
                let players = &mut region.players;
                let links = &mut region.links;
                if let Some(player) = players.get_mut(&PlayerId(entity_id))
                    && usize::from(menu_slot) < player.inventory.slots.len()
                {
                    inventory::send_slot(player, links, usize::from(menu_slot));
                }
            }
            Effect::CampfireChanged { pos } => crate::campfire::write_update_tag(region, pos),
            Effect::ConduitChanged { pos } | Effect::ShelfChanged { pos } => {
                crate::block_items::refresh_update_tag(region, pos);
                // `sendBlockUpdated`：方块状态没变也要重发这一格和它的方块实体数据。
                region.block_changes.changed.push(pos);
            }
            Effect::SpawnerDisabled => {
                if let Some(id) = initiator {
                    let content = Component::translate("advMode.notEnabled.spawner", []);
                    crate::chat::send_system_message(region, id, &content, false);
                }
            }
            // `ServerPlayer.sendOverlayMessage` → `sendSystemMessage(message, true)`，
            // overlay 恒发（隐藏聊天也收）。只发给发起动作的那名玩家。
            //
            // `ServerPlayer.sendOverlayMessage` → `sendSystemMessage(message, true)`;
            // overlay messages always arrive, even for hidden chat. Only the acting player.
            Effect::OverlayText(ref bytes) => {
                if let Some(id) = initiator
                    && let Some(content) = crate::sleep::bed_message(bytes)
                {
                    crate::chat::send_system_message(region, id, &content, true);
                }
            }
            Effect::Overlay { key, first, second } => {
                let Some(id) = initiator else {
                    continue;
                };
                let mut args = Vec::new();
                if let Some(first) = first {
                    args.push(first.into());
                }
                if let Some(second) = second {
                    args.push(second.into());
                }
                let content = Component::translate(key, args);
                crate::chat::send_system_message(region, id, &content, true);
            }
            Effect::StructureBlockPlaced { pos } => {
                crate::structure_editor::placed(region, pos, initiator)
            }
            Effect::StructureBlockSignal { pos, powered } => {
                crate::structure_editor::signal(region, pos, powered)
            }
            Effect::TestBlockLog { pos } => crate::test_block_editor::log(region, pos),
            Effect::OpenCommandBlock { pos } => {
                if let Some(id) = initiator {
                    crate::command_block::open(region, id, pos);
                }
            }
            Effect::PushPlayerUp { target, distance } => {
                crate::movement::push_player_up(region, PlayerId(target), distance);
            }
            Effect::EnderPearlTeleport { target, position } => {
                crate::ender_pearl::teleport(region, target, position);
            }
            Effect::TransferPlayerRide { player, from, to } => {
                let id = PlayerId(player);
                if region
                    .players
                    .get(&id)
                    .is_some_and(|p| p.riding.vehicle == Some(from))
                {
                    crate::riding::dismount_with_reason(
                        region,
                        id,
                        mc_bamboo_blocks::entity::hooks::RideReason::VehicleRemoved,
                    );
                    crate::riding::reattach_passenger(region, id, to);
                }
            }
            Effect::StartedRiding { vehicle } => {
                crate::riding::started_riding_triggers(region, vehicle);
            }
            Effect::RidingEvents(ref events) => send_pending_events(region, events),
            Effect::EndTracking(uid) => end_tracking(region, uid),
            Effect::PassengerFall {
                target,
                distance,
                multiplier,
                kind,
            } => {
                crate::player_environment::cause_fall_damage(
                    region,
                    PlayerId(target),
                    distance,
                    multiplier,
                    kind,
                );
            }
            Effect::UpdateSleepingPlayerList => crate::sleep::update_sleeping_player_list(region),
            Effect::HurtPlayer {
                target,
                source,
                amount,
            } => {
                // 延后落地的攻击：落地之后在这里补跑命中后的附魔效果（荆棘、生物武器的火焰附加）。
                // A deferred attack: once it lands, run the post-attack enchantment effects here
                // (Thorns, a mob weapon's Fire Aspect).
                let hurt =
                    crate::player_hurt::land_mob_hit(region, PlayerId(target), source, amount);
                if source.post_attack.runs(hurt) {
                    crate::post_attack::after_deferred_player_hit(
                        region,
                        PlayerId(target),
                        &source,
                    );
                }
            }
            Effect::HurtPlayerBetween {
                target,
                source,
                min,
                max,
            } => {
                crate::post_attack::hurt_player_between(region, PlayerId(target), source, min, max);
            }
            Effect::DestroyProgress {
                breaker,
                pos,
                progress,
            } => mining::send_destroy_progress(region, breaker, pos, progress),
            Effect::LightningFirePlayer { target, bolt } => {
                if let Some(player) = region.players.get_mut(&PlayerId(target)) {
                    crate::player_environment::lightning_fire(player, &region.entities.hooks, bolt);
                }
            }
            Effect::IgnitePlayer { target, ticks } => {
                crate::player_environment::ignite_for_ticks(
                    region,
                    crate::inbound::PlayerId(target),
                    ticks,
                );
            }
            Effect::PlayerEffect {
                target,
                effect,
                duration,
                amplifier,
                ambient,
                visible,
                show_icon,
                source,
            } => {
                let id = crate::inbound::PlayerId(target);
                if mc_bamboo_blocks::entity::mob::effects::is_instantaneous(effect) {
                    crate::player_effects::apply_instantaneous(region, id, effect, amplifier);
                } else {
                    let mut instance =
                        mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
                            effect, duration, amplifier, ambient, visible,
                        );
                    instance.show_icon = show_icon;
                    crate::player_effects::give_from(region, id, instance, source);
                }
            }
            Effect::AxolotlSupport { player, axolotl } => {
                crate::player_effects::axolotl_support(
                    region,
                    crate::inbound::PlayerId(player),
                    axolotl,
                );
            }
            Effect::TrialSpawnerTransformBadOmen { player, duration } => {
                use mc_bamboo_data::registries::mob_effect;
                let Some(id) = region
                    .players
                    .iter()
                    .find(|(_, p)| p.uuid.as_bytes() == &player)
                    .map(|(id, _)| *id)
                else {
                    return;
                };
                crate::player_effects::clear(region, id, Some(mob_effect::BAD_OMEN));
                let instance = mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
                    mob_effect::TRIAL_OMEN,
                    duration,
                    0,
                    false,
                    true,
                );
                crate::player_effects::give(region, id, instance);
            }
            Effect::HealPlayer { target, amount } => {
                let id = crate::inbound::PlayerId(target);
                if let Some(player) = region.players.get_mut(&id)
                    && player.health.health > 0.0
                {
                    let max = crate::player_effects::max_health(player);
                    player.health.health = (player.health.health + amount).min(max);
                }
            }
            Effect::TargetBlockHit {
                player,
                projectile,
                position,
                signal,
            } => {
                let id = crate::inbound::PlayerId(player);
                if let Some(origin) = region.players.get(&id).map(|player| player.position()) {
                    let name = mc_bamboo_data::registries::entity_type::NAMES
                        .get(projectile as usize)
                        .copied()
                        .unwrap_or("");
                    crate::advancement_triggers::record(
                        region,
                        id,
                        "minecraft:target_hit",
                        serde_json::json!({
                            "signal_strength": signal,
                            "projectile": {
                                "type": name,
                                "distance": crate::advancement_triggers::entity_distance(origin, position),
                            },
                        }),
                    );
                }
            }
            Effect::ExtinguishPlayer { target } => {
                crate::player_environment::extinguish_fire(
                    region,
                    crate::inbound::PlayerId(target),
                );
            }
            Effect::AwardCustomStat {
                player,
                stat,
                amount,
            } => {
                crate::item_use_stats::award_custom(
                    region,
                    crate::inbound::PlayerId(player),
                    stat,
                    amount,
                );
            }
            Effect::LocateDolphinTreasure { dolphin, origin } => {
                crate::dolphin_treasure::request(region, dolphin, origin);
            }
            Effect::GuardianElderEffect { target, silent } => {
                use mc_bamboo_protocol::packet::play::GameEvent;
                let packet = GameEvent {
                    event: GameEvent::GUARDIAN_ELDER_EFFECT,
                    param: if silent { 0.0 } else { 1.0 },
                };
                region.links.send(crate::inbound::PlayerId(target), &packet);
            }
            Effect::SleepInBed {
                pos,
                set_spawn,
                problem,
            } => {
                if let Some(id) = initiator {
                    crate::sleep::on_sleep_in_bed(region, id, pos, set_spawn, problem);
                }
            }
            Effect::RespawnAnchorSetSpawn { pos } => {
                if let Some(id) = initiator {
                    crate::sleep::on_respawn_anchor_set_spawn(region, id, pos);
                }
            }
            Effect::RaiderDied { uid, killer, .. } => {
                crate::raid::raider_died(region, uid, killer);
            }
            Effect::RaidSetLeader { id, wave, leader } => {
                crate::raid::set_leader(region, id, wave, leader);
            }
            Effect::KillScore {
                victim_position,
                credit,
                blow,
                victim,
                victim_uuid,
                killing_blow,
                ref victim_head,
            } => {
                crate::player_death::award_mob_kill(
                    region,
                    credit,
                    blow,
                    victim,
                    victim_uuid,
                    Some((killing_blow, victim_position)),
                    victim_head.clone(),
                );
            }
            Effect::BredAnimals {
                father,
                mother,
                child,
                lover,
                ..
            } => {
                // `Animal.finalizeSpawnChildFromBreeding`：官方把判据发给求爱者。
                if let Some(uuid) = lover {
                    let ids: Vec<PlayerId> = region
                        .players
                        .iter()
                        .filter(|(_, player)| *player.uuid.as_bytes() == uuid)
                        .map(|(id, _)| *id)
                        .collect();
                    for id in ids {
                        // 官方先 `cause.awardStat(Stats.ANIMALS_BRED)`，再触发判据。
                        // Official awards `Stats.ANIMALS_BRED` first, then the trigger.
                        crate::item_use_stats::award_custom(
                            region,
                            id,
                            mc_bamboo_data::registries::custom_stat::ANIMALS_BRED,
                            1,
                        );
                        let mut payload = serde_json::json!({
                            "parent": {"type": father},
                            "partner": {"type": mother},
                        });
                        if let Some(child) = child {
                            payload["child"] = serde_json::json!({"type": child});
                        }
                        crate::advancement_triggers::record(
                            region,
                            id,
                            "minecraft:bred_animals",
                            payload,
                        );
                    }
                }
            }
            Effect::SummonedEntity {
                entity,
                position,
                radius,
            } => {
                // 官方按召唤实体的包围盒膨胀后的 AABB 找附近的 ServerPlayer。
                let ids: Vec<PlayerId> = region
                    .players
                    .iter()
                    .filter(|(_, player)| {
                        let p = player.position();
                        (p.x - position.x).abs() <= radius
                            && (p.y - position.y).abs() <= radius
                            && (p.z - position.z).abs() <= radius
                    })
                    .map(|(id, _)| *id)
                    .collect();
                for id in ids {
                    crate::advancement_triggers::record(
                        region,
                        id,
                        "minecraft:summoned_entity",
                        serde_json::json!({"entity": {"type": entity}}),
                    );
                }
            }
            Effect::KilledByArrow {
                shooter,
                victims,
                weapon,
            } => {
                let victims: Vec<&str> =
                    victims.iter().copied().filter(|v| !v.is_empty()).collect();
                let unique = victims
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                // `AbstractArrow.onHitEntity`：射手是玩家时给这名玩家触发。
                if let Some(uuid) = shooter {
                    let ids: Vec<PlayerId> = region
                        .players
                        .iter()
                        .filter(|(_, player)| *player.uuid.as_bytes() == uuid)
                        .map(|(id, _)| *id)
                        .collect();
                    for id in ids {
                        crate::advancement_triggers::record(
                            region,
                            id,
                            "minecraft:killed_by_arrow",
                            serde_json::json!({
                                "victims": victims.iter().map(|v| serde_json::json!({"type": v})).collect::<Vec<_>>(),
                                "unique_entity_types": unique,
                                "fired_from_weapon": weapon,
                            }),
                        );
                    }
                }
            }
            Effect::VibrationParticle {
                pos,
                x,
                y,
                z,
                travel,
            } => {
                // VibrationParticleOption.STREAM_CODEC:
                // particle type id, position-source type id 0 (minecraft:block),
                // BlockPos(long), arrivalInTicks(VarInt).
                let mut options = Vec::new();
                mc_bamboo_protocol::codec::write_varint(
                    &mut options,
                    mc_bamboo_data::registries::particle_type::VIBRATION,
                );
                mc_bamboo_protocol::codec::write_varint(&mut options, 0);
                mc_bamboo_protocol::codec::write_block_pos(&mut options, pos);
                mc_bamboo_protocol::codec::write_varint(&mut options, travel);
                let body = mc_bamboo_protocol::frame::packet_body(
                    &mc_bamboo_protocol::packet::play::LevelParticles {
                        options: &options,
                        override_limiter: false,
                        always_show: false,
                        x,
                        y,
                        z,
                        x_dist: 0.0,
                        y_dist: 0.0,
                        z_dist: 0.0,
                        max_speed: [0.0; 3],
                        count: 1,
                        randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                    },
                );
                crate::entity_tracking::send_vibration_particle(
                    region,
                    &body,
                    mc_bamboo_core::Vec3::new(x, y, z),
                );
            }
            Effect::CrafterCrafted {
                ref recipe,
                ref ingredients,
                position,
            } => {
                // `CrafterBlock.dispenseFrom`：17x17x17 的盒子里每名玩家。
                let trigger = "minecraft:crafter_recipe_crafted";
                let ids: Vec<PlayerId> = region
                    .players
                    .iter()
                    .filter(|(_, player)| {
                        let p = player.position();
                        (p.x - position.x).abs() <= 8.5
                            && (p.y - position.y).abs() <= 8.5
                            && (p.z - position.z).abs() <= 8.5
                            && crate::advancement_triggers::listens(player, trigger)
                    })
                    .map(|(id, _)| *id)
                    .collect();
                if !ids.is_empty() {
                    let items: Vec<_> = ingredients
                        .iter()
                        .map(crate::advancement_triggers::item_stack_json)
                        .collect();
                    let event = serde_json::json!({"recipes": recipe, "ingredients": items});
                    for id in ids {
                        crate::advancement_triggers::fire(region, id, trigger, &event);
                    }
                }
            }
            Effect::ConstructBeacon { target, levels } => {
                crate::advancement_triggers::record(
                    region,
                    PlayerId(target),
                    "minecraft:construct_beacon",
                    serde_json::json!({"level": levels}),
                );
            }
            // 烟花火箭只记录、不落地实体（烟花火箭实体另开任务），游戏层不处理。
            // A firework rocket is only recorded, not spawned (the entity is a separate
            // task), so the game layer ignores it.
            Effect::Firework { .. } => {}
            Effect::Snowflake(flake) => crate::entity_tracking::send_snowflake(region, &flake),
        }
    }
}

/// `ServerLevel.globalLevelEvent`：`global_sound_events` 关着时退成普通的
/// `levelEvent(null, ...)`（64 格内、`global=false`）；开着时不看距离、不排除发起者，每名玩家
/// 收到一个 `global=true` 的包，位置在 32 格以内就是方块中心，否则是从玩家朝声源方向 32 格处
/// （`BlockPos.containing`）。别的维度以玩家自己的位置为声源。
///
/// `ServerLevel.globalLevelEvent`: with `global_sound_events` off it falls back to a plain
/// `levelEvent(null, ...)` (within 64 blocks, `global=false`); with it on there is no distance
/// check or initiator exclusion, and each player gets a `global=true` packet placed at the
/// block centre within 32 blocks, otherwise 32 blocks from the player towards the source
/// (`BlockPos.containing`). In other dimensions the sound originates at the player.
fn send_global_level_event(region: &mut Region, event: i32, pos: BlockPos, data: i32) {
    if !region
        .global
        .rules
        .bool(mc_bamboo_data::gamerules::GLOBAL_SOUND_EVENTS)
    {
        let packet = LevelEvent {
            event,
            pos,
            data,
            global: false,
        };
        send_level_event(region, None, pos, &packet);
        return;
    }
    let dim = region.dim;
    let send = move |region: &mut Region, skip: &std::collections::BTreeSet<PlayerId>| {
        let center = mc_bamboo_core::Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let Region { players, links, .. } = region;
        for (id, player) in players.iter() {
            if skip.contains(id) {
                continue;
            }
            let position = player.position();
            let at = if player.dim != dim {
                position
            } else if position.distance_to_sqr(center) < f64::from(32 * 32) {
                center
            } else {
                position.add(center.subtract(position).normalize().scale(32.0))
            };
            let packet = LevelEvent {
                event,
                pos: BlockPos::containing(at),
                data,
                global: true,
            };
            links.send(*id, &packet);
        }
    };
    send(region, &Default::default());
    // 拆岛、并岛或传送可能改变接收者所在的岛，同一名玩家只发一次。
    // Splits, merges and travel may move recipients before hand-back.
    let sent = region.players.keys().copied().collect();
    region
        .pending_global_sounds
        .push(std::sync::Arc::new(move |other| send(other, &sent)));
}

/// 世界事件和方块事件的粒子和动画发给附近的人。`except` 是不用发的玩家，它自己已经在本地预测过了。
fn send_level_event(
    region: &mut Region,
    except: Option<PlayerId>,
    pos: BlockPos,
    event: &impl mc_bamboo_protocol::packet::ClientboundPacket,
) {
    if let Some(few) = region.links.few(&region.players, except, None) {
        let frames = encode_frames(event);
        for id in few {
            let player = region.players.get(&id);
            if Some(id) != except && player.is_some_and(|player| hears_level_event(player, pos)) {
                region.links.send_frames(id, &frames);
            }
        }
        return;
    }
    let frames = encode_frames(event);
    // 先从网格挑出附近的候选，再做和官方一样的距离判断。
    // Pick nearby candidates from the grid, then apply the same distance check as vanilla.
    let Region {
        players,
        player_grid,
        links,
        ..
    } = region;
    let x = f64::from(pos.x);
    let z = f64::from(pos.z);
    let mut sent = 0;
    for id in player_grid.near(x, z, LEVEL_EVENT_RADIUS) {
        if Some(id) != except
            && players
                .get(&id)
                .is_some_and(|player| hears_level_event(player, pos))
        {
            links.send_frames(id, &frames);
            sent += 1;
        }
    }
    // 网格漏记了谁，这名玩家就会悄悄收不到包。测试构建里每次都和全量扫描对一遍。
    // A player missing from the grid would silently miss packets, so debug builds compare against a full scan.
    debug_assert_eq!(
        sent,
        players
            .values()
            .filter(|player| Some(player.id) != except && hears_level_event(player, pos))
            .count(),
        "player grid is out of sync with player positions"
    );
}

/// `playSeededSound` 的广播。范围是音效的固定范围，没有就是音量大于 1 时的 16 × 音量，否则 16。
/// 内联的音效是 `createVariableRangeEvent`，没有固定范围。
pub(crate) fn send_sound(region: &mut Region, except: Option<PlayerId>, sound: &Sound) {
    send_sound_in_range(region, except, sound, None);
}

/// 同 [`send_sound`]，内联音效可以带着自己的固定范围。
///
/// Like [`send_sound`]; an inline sound may carry its own fixed range.
pub(crate) fn send_sound_in_range(
    region: &mut Region,
    except: Option<PlayerId>,
    sound: &Sound,
    inline_range: Option<f32>,
) {
    let origin = Vec3::new(sound.x, sound.y, sound.z);
    send_nearby(
        region,
        except,
        except,
        voice(sound),
        origin,
        sound_range(sound, inline_range),
        &sound.at_range(inline_range),
    );
}

pub(crate) fn entity_sound_packet(
    event: mc_bamboo_blocks::level::EntitySound,
    seed: i64,
) -> mc_bamboo_protocol::packet::play::SoundEntity {
    mc_bamboo_protocol::packet::play::SoundEntity {
        sound: event.sound,
        inline: None,
        source: event.source,
        entity_id: event.entity,
        volume: event.volume,
        pitch: event.pitch,
        seed,
    }
}

/// 发给听距内的玩家。新投出的三叉戟、刚孵化的幼年快乐恶魂要在声音之前进入客户端。
/// Clients need a newly thrown trident or hatched ghastling before its sound arrives.
pub(crate) fn send_entity_sound(
    region: &mut Region,
    event: mc_bamboo_blocks::level::EntitySound,
    seed: i64,
) {
    crate::entity_tracking::pair_sound_source(region, event.entity);
    let range = registered_sound_range(event.sound, event.volume);
    send_nearby(
        region,
        event.except.map(PlayerId),
        Some(PlayerId(event.entity)),
        None,
        event.origin,
        range,
        &entity_sound_packet(event, seed),
    );
}

/// 人发出的声音。 / A sound a person makes.
fn voice(sound: &Sound) -> crate::plugin::hiding::Voice {
    (sound.source == sounds::PLAYERS).then(|| Vec3::new(sound.x, sound.y, sound.z))
}

/// `by` 是弄出动静的人。 / `by` is who caused it.
fn send_nearby(
    region: &mut Region,
    except: Option<PlayerId>,
    by: Option<PlayerId>,
    voice: crate::plugin::hiding::Voice,
    origin: Vec3,
    range: f64,
    packet: &impl mc_bamboo_protocol::packet::ClientboundPacket,
) {
    if let Some(few) = region.links.few(&region.players, by, voice) {
        let few = few
            .iter()
            .filter_map(|id| region.players.get(id).map(Box::as_ref));
        send_audible(few, &mut region.links, except, origin, range, packet);
        return;
    }
    if range <= CLOSE_SOUND_RADIUS && region.player_grid.crowded(origin.x, origin.z, range) {
        let mut listeners = Vec::new();
        region.player_grid.within(origin, range, |id| {
            debug_assert!(
                region.players.get(&id).is_some_and(|player| {
                    player.position().distance_to_sqr(origin) < range * range
                }),
                "player grid is out of sync with player positions"
            );
            if Some(id) != except {
                listeners.push(id);
            }
        });
        if !listeners.is_empty() {
            listeners.sort_unstable();
            region
                .links
                .multicast_to(&listeners, &encode_frames(packet));
        }
    } else if range <= LEVEL_EVENT_RADIUS {
        let nearby = region
            .player_grid
            .near(origin.x, origin.z, range)
            .filter_map(|id| region.players.get(&id).map(Box::as_ref));
        send_audible(nearby, &mut region.links, except, origin, range, packet);
    } else {
        send_audible(
            region.players.values().map(Box::as_ref),
            &mut region.links,
            except,
            origin,
            range,
            packet,
        );
    }
}

/// [`send_sound`] 只用玩家表和连接的那一半。
pub(crate) fn send_sound_to(
    players: &crate::player::PlayerMap,
    links: &mut crate::links::Links,
    except: Option<PlayerId>,
    sound: &Sound,
) {
    send_ranged_sound(players, links, except, sound, None);
}

pub(crate) fn send_ranged_sound(
    players: &crate::player::PlayerMap,
    links: &mut crate::links::Links,
    except: Option<PlayerId>,
    sound: &Sound,
    inline_range: Option<f32>,
) {
    let few = links.few(players, except, voice(sound));
    let kept = |player: &&Player| few.as_ref().is_none_or(|few| few.contains(&player.id));
    send_audible(
        players.values().map(Box::as_ref).filter(kept),
        links,
        except,
        Vec3::new(sound.x, sound.y, sound.z),
        sound_range(sound, inline_range),
        &sound.at_range(inline_range),
    );
}

fn sound_range(sound: &Sound, inline_range: Option<f32>) -> f64 {
    if sound.inline.is_some() {
        f64::from(inline_range.unwrap_or(16.0 * sound.volume.max(1.0)))
    } else {
        registered_sound_range(sound.sound, sound.volume)
    }
}

fn registered_sound_range(sound: i32, volume: f32) -> f64 {
    f64::from(
        SOUND_EVENTS
            .get(sound as usize)
            .and_then(|event| event.fixed_range)
            .unwrap_or(16.0 * volume.max(1.0)),
    )
}

fn send_audible<'a>(
    players: impl Iterator<Item = &'a Player>,
    links: &mut crate::links::Links,
    except: Option<PlayerId>,
    origin: Vec3,
    range: f64,
    packet: &impl mc_bamboo_protocol::packet::ClientboundPacket,
) {
    let mut frames = None;
    for player in players {
        if Some(player.id) != except && player.position().distance_to_sqr(origin) < range * range {
            links.send_frames(
                player.id,
                frames.get_or_insert_with(|| encode_frames(packet)),
            );
        }
    }
}

pub(crate) fn hears_level_event(player: &Player, pos: BlockPos) -> bool {
    let Vec3 { x, y, z } = player.position();
    let dx = f64::from(pos.x) - x;
    let dy = f64::from(pos.y) - y;
    let dz = f64::from(pos.z) - z;
    dx * dx + dy * dy + dz * dz < LEVEL_EVENT_RADIUS * LEVEL_EVENT_RADIUS
}

/// 爆炸对命中玩家的服务端冲量及后续效果。 / Apply the server impulse and effects to players hit by an explosion.
pub(crate) fn apply_explosion_hits(
    region: &mut Region,
    hit_players: &[(i32, Vec3)],
    source_type: Option<i32>,
) {
    // `ServerExplosion.hurtEntities` 对被炸到的玩家调 `onExplosionHit(source)`。
    // `ServerExplosion.hurtEntities` calls `onExplosionHit(source)` on hit players.
    for &(uid, impulse) in hit_players {
        // 爆炸包携带本次增量，追踪器读的是叠加之后的速度。
        // The explosion packet carries the impulse. Tracking reads the resulting velocity.
        if let Some(player) = region.players.get_mut(&PlayerId(uid)) {
            let (velocity, grounded) = crate::player_move::melee_motion(&region.chunks, player);
            player.motion.delta = velocity.add(impulse);
            player.on_ground = grounded;
            player.motion.travel_active = true;
            player.sync.needs_sync = true;
            if source_type == Some(mc_bamboo_data::registries::entity_type::WIND_CHARGE) {
                player.carried_save.start_impulse(player.position(), false);
            } else {
                player.carried_save.impulse_grace = 0;
            }
        }
        crate::advancement_triggers::note_explosion_hit(region, uid, source_type);
    }
}

/// `ServerLevel.explode` 把 `ClientboundExplodePacket` 发给 64 格内的每名玩家，
/// 各带 `getHitPlayers` 里自己那份击退向量。粒子（`isSmall` 选小 / 大）、音效和
/// 方块粒子表取 `explode` 调用方传的那一套（`style`）。
///
/// `ServerLevel.explode` sends `ClientboundExplodePacket` to every player within
/// 64 blocks, each carrying their own `getHitPlayers` knockback. The particle
/// (small or large by `isSmall`), sound and block particle list are the set the
/// `explode` caller passed (`style`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn send_explode(
    region: &mut Region,
    center: Vec3,
    radius: f32,
    block_count: i32,
    hit_players: &[(i32, Vec3)],
    is_small: bool,
    play_sound: bool,
    style: ExplosionStyle,
) {
    let particle = if is_small {
        style.small_particle()
    } else {
        style.large_particle()
    };
    let sound = i32::from(sounds::sound_event(style.sound()));
    let block_particles = if style.default_block_particles() {
        DEFAULT_EXPLOSION_BLOCK_PARTICLES
    } else {
        &[]
    };
    for player in region.players.values() {
        let Vec3 { x, y, z } = player.position();
        let dx = center.x - x;
        let dy = center.y - y;
        let dz = center.z - z;
        if dx * dx + dy * dy + dz * dz >= 64.0 * 64.0 {
            continue;
        }
        let knockback = hit_players
            .iter()
            .find(|(uid, _)| *uid == player.id.0)
            .map(|(_, knock)| *knock);
        let packet = Explode {
            center,
            radius,
            block_count,
            player_knockback: knockback,
            explosion_particle: particle,
            explosion_particle_options: &[],
            explosion_sound: sound,
            inline_sound: None,
            block_particles,
            play_sound,
        };
        region.links.send(player.id, &packet);
    }
}

/// 粒子和音效由数据给出的一次爆炸（附魔 `explode`）：粒子可带选项，音效可以是内联的。
///
/// An explosion whose particles and sound come from data (enchantment `explode`): particles may
/// carry options and the sound may be inline.
pub(crate) struct CustomExplode<'a> {
    pub(crate) center: Vec3,
    pub(crate) radius: f32,
    pub(crate) block_count: i32,
    pub(crate) hit_players: &'a [(i32, Vec3)],
    /// 已按 `isSmall()` 挑好的爆炸粒子。 / The explosion particle already picked by `isSmall()`.
    pub(crate) particle: i32,
    pub(crate) particle_options: &'a [u8],
    pub(crate) sound: &'a mc_bamboo_data::variant::SoundRef,
    pub(crate) block_particles: &'a [mc_bamboo_protocol::packet::play::BlockParticle<'a>],
    pub(crate) play_sound: bool,
}

/// 和 [`send_explode`] 一样发给 64 格内每名玩家，粒子和音效照 [`CustomExplode`]。
///
/// Like [`send_explode`], to every player within 64 blocks, with [`CustomExplode`]'s particles and
/// sound.
pub(crate) fn send_custom_explode(region: &mut Region, blast: &CustomExplode<'_>) {
    use mc_bamboo_data::variant::SoundRef;
    let (sound, inline_sound) = match blast.sound {
        SoundRef::Registered(name) => (i32::from(sounds::sound_event(name)), None),
        SoundRef::Inline { id, range } => (0, Some((id.as_str(), *range))),
    };
    let center = blast.center;
    for player in region.players.values() {
        if player.position().distance_to_sqr(center) >= 64.0 * 64.0 {
            continue;
        }
        let knockback = blast
            .hit_players
            .iter()
            .find(|(uid, _)| *uid == player.id.0)
            .map(|(_, knock)| *knock);
        let packet = Explode {
            center,
            radius: blast.radius,
            block_count: blast.block_count,
            player_knockback: knockback,
            explosion_particle: blast.particle,
            explosion_particle_options: blast.particle_options,
            explosion_sound: sound,
            inline_sound,
            block_particles: blast.block_particles,
            play_sound: blast.play_sound,
        };
        region.links.send(player.id, &packet);
    }
}

fn block_update(pos: BlockPos, state: u32) -> BlockUpdate {
    BlockUpdate {
        pos,
        state: state as i32,
    }
}

/// `use_item_on`，官方 `handleUseItemOn` 的顺序。`blocks-inventory.md` 3.1、第 6 章。
/// 物品注册表 ID 的完整名字，方块层只给出 ID。
pub(crate) fn item_name_of(item: i32) -> String {
    mc_bamboo_data::items::ITEMS
        .get(item as usize)
        .map(|item| item.name.to_owned())
        .unwrap_or_default()
}

pub(crate) fn on_use_item_on(region: &mut Region, id: PlayerId, packet: UseItemOn) {
    on_use_item_on_with_maps(region, None, id, packet);
}

/// 同 [`on_use_item_on`]，由主控传入权威 [`MapStore`](crate::map::MapStore) 以支持多岛旗帜标记同步。
///
/// Like [`on_use_item_on`], passing the master's authoritative `MapStore` so
/// banner markers toggle directly on the global map store.
pub(crate) fn on_use_item_on_with_maps(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    packet: UseItemOn,
) {
    if !record_sequence(region, id, packet.sequence) {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let UseItemOn {
        pos, face, cursor, ..
    } = packet;
    if !within_reach(player, pos) {
        return;
    }
    if !cursor_is_valid(cursor) {
        debug!(
            player = id.0,
            ?pos,
            ?cursor,
            "the click is too far from the block"
        );
        return;
    }
    let height = region.chunks.height();
    if pos.y > height.max_y() {
        send_build_limit(&mut region.links, id, TOO_HIGH, height.max_y());
        return;
    }
    if pos.y < height.min_y() {
        send_build_limit(&mut region.links, id, TOO_LOW, height.min_y());
        return;
    }

    // 官方 `handleUseItemOn`：出生点保护内只发提示，然后照常把两格方块发回去。
    //
    // Official `handleUseItemOn`: under spawn protection only the message is sent,
    // and both block updates still follow.
    if crate::spawn_protection::protects(region, id, pos) {
        crate::spawn_protection::send_message(region, id, pos);
        send_current_block(region, id, pos);
        send_current_block(region, id, pos.relative(face));
        return;
    }

    // 官方 `handleUseItemOn` 的 `level.mayInteract(player, pos)`：边界外不能交互，
    // 走 `sendBuildLimitMessage(true, maxY)` 那条路，但仍把两格方块发回去。
    //
    // Official `handleUseItemOn`'s `level.mayInteract(player, pos)`: outside the
    // border the click is refused with `sendBuildLimitMessage(true, maxY)`, yet both
    // block updates are still sent.
    if !region.global.world_border.is_within_bounds_pos(pos) {
        send_build_limit(&mut region.links, id, TOO_HIGH, height.max_y());
        send_current_block(region, id, pos);
        send_current_block(region, id, pos.relative(face));
        return;
    }

    // 客户端可能还没收到传送（上下载具、`/tp` 之后），这时的点击不能信：官方
    // `awaitingPositionFromClient != null` 和边界外走同一条 `sendBuildLimitMessage(true, maxY)`。
    //
    // The client may not have seen a teleport yet (after mounting, dismounting or `/tp`), so
    // the click is not trusted: vanilla's `awaitingPositionFromClient != null` takes the same
    // `sendBuildLimitMessage(true, maxY)` branch as a position outside the border.
    if player.teleport.is_awaiting() {
        send_build_limit(&mut region.links, id, TOO_HIGH, height.max_y());
    } else if !player.dead
        && (region.hook_mask & (1 << mc_bamboo_plugin::abi::USE_BLOCK) == 0
            || !crate::plugin::use_block(region, id, &packet))
    {
        use_held_item(region, maps, id, &packet);
    }

    // 无论结果如何都把这两格发回去，放置失败时客户端靠它们和 ack 回滚。
    send_current_block(region, id, pos);
    send_current_block(region, id, pos.relative(face));
}

/// 三个轴的偏差都在范围内才算。写成“全部小于”，所以 NaN 也不通过。
fn cursor_is_valid((x, y, z): (f32, f32, f32)) -> bool {
    [x, y, z]
        .into_iter()
        .all(|value| (f64::from(value) - 0.5).abs() < CURSOR_LIMIT)
}

/// 世界外的位置不用发：官方发的是 `void_air`，客户端也写不进去。
fn send_current_block(region: &mut Region, id: PlayerId, pos: BlockPos) {
    if let Some(state) = region.chunks.block(pos) {
        region.links.send(id, &block_update(pos, state));
        if let Some(player) = region.players.get_mut(&id) {
            crate::plugin::ghosts::reveal(player, region.dim, pos);
        }
    }
}

/// 快捷栏上方的红字提示。`blocks-inventory.md` 6.6。
fn send_build_limit(links: &mut Links, id: PlayerId, key: &str, limit: i32) {
    let content = Component::translate(key, [limit.into()]).color(Color::Red);
    // 官方 `sendBuildLimitMessage` → `sendOverlayMessage` → `sendSystemMessage(message, true)`，
    // overlay 恒发（隐藏聊天也收），所以直接 `links.send` 与走
    // `send_system_message(..., true)` 等价。这是只拿 `Links` 的网络层小助手，
    // 保持直接发，不去改动交互里的高度判断。
    //
    // Official `sendBuildLimitMessage` → `sendOverlayMessage` → `sendSystemMessage(message, true)`;
    // overlay always arrives (even for hidden chat), so a direct `links.send` is equivalent to
    // `send_system_message(..., true)`. This network-layer helper only holds `Links`; it stays a
    // direct send to avoid touching the interaction height checks.
    let packet = SystemChat {
        content: &content,
        overlay: true,
    };
    links.send(id, &packet);
}

/// 一次成功的右键方块要触发的进度事件（字节码 `ServerPlayerGameMode.useItemOn` 和
/// `ServerGamePacketListenerImpl.handleUseItemOn`），位置都是点中的那一格：
/// - `useWithoutItem`（主手）：`DEFAULT_BLOCK_USE`，状态是用过之后的；
/// - 方块的 `useItemOn` 或物品的 `useOn`：`ITEM_USED_ON_BLOCK`，物品是用之前的副本，状态是
///   用过之后的。涂蜡（`HoneycombItem`）、方块变换组件（斧、锹、锄）和剪刀在改方块之前已经
///   先触发过一次，那一次的状态是改之前的；
/// - 最后 `ANY_BLOCK_USE`。
///
/// The advancement events of a successful block use (bytecode
/// `ServerPlayerGameMode.useItemOn` and `ServerGamePacketListenerImpl.handleUseItemOn`), all
/// at the clicked block:
/// - `useWithoutItem` (main hand): `DEFAULT_BLOCK_USE` with the state after the use;
/// - the block's `useItemOn` or the item's `useOn`: `ITEM_USED_ON_BLOCK` with a copy of the
///   item from before the use and the state after it. Waxing (`HoneycombItem`), the block
///   transformer component (axes, shovels, hoes) and shears have already fired once before
///   changing the block, with the state from before;
/// - finally `ANY_BLOCK_USE`.
fn record_block_use_triggers(
    region: &mut Region,
    id: PlayerId,
    packet: &UseItemOn,
    outcome: &mc_bamboo_blocks::interact::Outcome,
    held: &ItemStack,
    state_before: Option<u32>,
) {
    use crate::advancement_triggers::record_block_use;
    let Some(after) = region.chunks.block(packet.pos) else {
        return;
    };
    if outcome.used_without_item {
        if packet.hand == Hand::Main {
            record_block_use(
                region,
                id,
                "minecraft:default_block_use",
                packet.pos,
                after,
                None,
            );
        }
    } else {
        let fires_before_change = held.item == items::HONEYCOMB
            || held.item == items::SHEARS
            || mc_bamboo_data::items::ITEMS
                .get(held.item as usize)
                .is_some_and(|item| item.block_transformer.is_some());
        if outcome.awards_item_used
            && fires_before_change
            && let Some(before) = state_before.filter(|&before| before != after)
        {
            record_block_use(
                region,
                id,
                "minecraft:item_used_on_block",
                packet.pos,
                before,
                Some(held),
            );
        }
        record_block_use(
            region,
            id,
            "minecraft:item_used_on_block",
            packet.pos,
            after,
            Some(held),
        );
    }
    record_block_use(
        region,
        id,
        "minecraft:any_block_use",
        packet.pos,
        after,
        Some(held),
    );
}

/// 把右键交给方块逻辑，再按结果提示和挥手。
fn use_held_item(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    packet: &UseItemOn,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    // The block-use callback may itself have killed the player.
    if player.dead {
        return;
    }
    // 官方 `ServerPlayerGameMode.useItemOn` 在功能开关之后、物品 `useOn` 之前单独处理旁观者。
    // 能打开的容器打开，传送门走目的地（这里没有别的维度和折跃出口，一律提示），其余直接放过，
    // 不会因为 `can_place_on` 走到放置。
    if player.game_mode == GameMode::Spectator {
        spectator_use_item_on(region, id, packet);
        return;
    }
    let actor = actor_of(player, id);
    // `can_place_on` 要在借出 `level` 之前从物品栏读出来。
    let held = player.inventory.held(packet.hand).clone();
    // 只限制物品自己的 useOn。方块先试 useItemOn / useWithoutItem，手持物冷却时
    // 照样可以开箱、按按钮或给炼药锅倒水。滑翔中烟花的 PASS 也只属于物品阶段。
    //
    // Only gate the item's useOn, after the clicked block has had its turn.
    // The gliding firework's PASS also belongs to that item stage.
    let gliding_rocket = player.sync.is_fall_flying() && held.item == items::FIREWORK_ROCKET;
    let may_use = !gliding_rocket
        && !crate::ender_pearl::on_cooldown(player, &held)
        && (actor.may_build || adventure::can_place_on(region, packet.pos, &held));
    let is_placement_attempt = rules::is_placement_attempt(&held);
    let armed_book = lectern::arm_book(region, id, packet.pos, packet.hand);
    let state_before = region.chunks.block(packet.pos);

    let mut outcome = durability::run(region, id, packet.hand, |region| {
        let hit = block_hit(packet);
        if region.hook_mask & crate::plugin::USE_CHECKS != 0 {
            return crate::plugin::placing(
                region,
                id,
                &actor,
                packet.hand,
                Some((&hit, may_use)),
                &held,
            );
        }
        let (mut level, ticks) = region.block_level();
        mc_bamboo_blocks::use_item_on_checked_with_stack(
            &mut level,
            ticks,
            &actor,
            packet.hand,
            &hit,
            Some(&held),
            |_| may_use,
        )
    });
    // `BlockItem.useOn` 放不下时的 `Item.use`：能吃的方块物品在这次右键里开始吃
    // （`startUsingItem` 和它的 `ITEM_INTERACT_START`）。
    //
    // The `Item.use` behind a failed `BlockItem.useOn`: an edible block item starts being eaten
    // within this click (`startUsingItem` and its `ITEM_INTERACT_START`).
    if outcome.starts_using_item {
        crate::player_consume::start(region, id, packet.hand);
    }
    if held.item == items::BRUSH && outcome.awards_item_used && outcome.result.consumes_action() {
        crate::player_consume::start_brush(region, id, packet.hand, &actor);
    }
    // `ItemStack.useOn`：物品自己的 `useOn` 成功后 `awardStat(Stats.ITEM_USED.get(usedItem))`。
    // `ItemStack.useOn`: a successful item `useOn` awards
    // `awardStat(Stats.ITEM_USED.get(usedItem))`.
    if outcome.result == InteractionResult::Pass
        && outcome.awards_item_used
        && held.item == items::COMPASS
        && state_before == Some(mc_bamboo_data::blocks::LODESTONE)
        && crate::lodestone::bind(region, id, packet.hand, packet.pos, &held)
    {
        outcome.result = InteractionResult::Success;
        crate::ender_pearl::apply_and_send_cooldown(region, id, &held);
    }
    award_item_used(region, id, &outcome, held.item);

    // 官方 `MapItem.useOn`：在方块交互放行且未冷却、允许交互（`mayBuild || canPlaceOn`）时，
    // 手持已填充地图右键旗帜切换旗帜标记。
    //
    // Official `MapItem.useOn`: when block interaction passes, item is not on
    // cooldown, and `mayBuild || canPlaceOn` holds, right-clicking a banner with
    // a `filled_map` toggles the banner marker.
    if outcome.result == InteractionResult::Pass
        && outcome.awards_item_used
        && crate::map::is_map_item(held.item)
        && region.chunks.block(packet.pos).is_some()
        && let Some(map_result) = crate::map::use_map_on_banner(region, maps, packet.pos, &held)
    {
        outcome.result = map_result;
        if map_result == InteractionResult::Success {
            crate::item_use_stats::award(region, id, held.item);
            crate::ender_pearl::apply_and_send_cooldown(region, id, &held);
        }
    }

    // `BlockItem.place` 里的 `updateBlockEntityComponents`：放下去的物品把组件留给方块实体。
    if let Some(placed) = outcome.placed_at {
        let stack = region
            .players
            .get(&id)
            .map(|player| player.inventory.held(packet.hand).clone());
        let has_block_entity_data = stack
            .as_ref()
            .is_some_and(crate::command_block::has_block_entity_data);
        if let Some(stack) = stack {
            block_items::apply(region, placed, id, &stack);
        }
        // `CommandBlock.setPlacedBy`。`/setblock` 不走这里。
        //
        // `CommandBlock.setPlacedBy`. `/setblock` does not come through here.
        crate::command_block::on_placed(region, placed, has_block_entity_data);
        // 官方 `BlockItem.place` 放下以后 `PLACED_BLOCK.trigger(player, 放下的位置, 物品)`。
        // Vanilla `BlockItem.place` fires `PLACED_BLOCK.trigger(player, placed pos, item)`
        // once the block is down.
        if let Some(state) = region.chunks.block(placed) {
            crate::advancement_triggers::record_block_use(
                region,
                id,
                "minecraft:placed_block",
                placed,
                state,
                Some(&held),
            );
        }
    }
    if outcome.result.consumes_action() {
        record_block_use_triggers(region, id, packet, &outcome, &held, state_before);
    }
    send_effects(region, Some(id), &outcome.effects);
    // 炼药锅的 `createFilledResult` 和洗染料。方块逻辑只记账，物品栏在这里改。
    // A cauldron's `createFilledResult` or dye wash. Block behaviour records it; the inventory changes here.
    if let Some(exchange) = &outcome.item_exchange {
        inventory::apply_item_exchange(region, id, packet.hand, exchange);
    }
    // 官方 `CauldronInteractions` 的 custom 统计和伴随的 ITEM_USED。
    // Vanilla `CauldronInteractions`' custom stats and the accompanying ITEM_USED.
    let clicked_state = region.chunks.block(packet.pos);
    crate::stats::cauldron_awards::award(region, id, &outcome, held.item, clicked_state);
    crate::stats::use_on_awards::award(
        region,
        id,
        &outcome,
        held.item,
        state_before,
        clicked_state,
    );
    // 雕纹书架取出的书。整本进背包，生存模式放不下的按 `Player.drop` 丢在地上，
    // 创造模式放不下的那一份官方直接清掉。
    //
    // A book taken from a chiseled bookshelf. The whole stack goes into the inventory;
    // survival drops what does not fit and creative discards it as vanilla does.
    if let Some(gained) = outcome.gained.clone() {
        inventory::give_or_drop(region, id, gained);
    }
    // 官方在 `useWithoutItem` 里给这次方块交互记对应的 `custom` 统计。
    // Vanilla awards the matching `custom` stat inside `useWithoutItem` for this use.
    if outcome.used_without_item
        && outcome.result.consumes_action()
        && let Some(state) = region.chunks.block(packet.pos)
    {
        crate::stats::block_awards::award(region, id, state);
    }
    // 官方在 `useWithoutItem` 里直接调 `player.openMenu`，菜单包先于挥手。
    if outcome.used_without_item
        && !menu::open_block(region, id, packet.pos)
        && lectern::open(region, id, packet.pos)
    {
        // `LecternBlock.openScreen`：`openMenu` 之后 `awardStat(INTERACT_WITH_LECTERN)`。
        // 旁观者走 `getMenuProvider` 那条路，不记。
        // `LecternBlock.openScreen`: `awardStat(INTERACT_WITH_LECTERN)` after `openMenu`.
        // Spectators take the `getMenuProvider` path and award nothing.
        crate::item_use_stats::award_custom(
            region,
            id,
            mc_bamboo_data::registries::custom_stat::INTERACT_WITH_LECTERN,
            1,
        );
    }
    lectern::complete_use(region, id, packet.pos, packet.hand, armed_book);
    if is_placement_attempt && !outcome.result.consumes_action() {
        let height = region.chunks.height();
        send_limit_hint(&mut region.links, id, packet, height);
    }
    swing(region, id, packet.hand, outcome.result);
}

/// 旁观者右键方块。`getMenuProvider` 非空就打开并 `CONSUME`；传送门无论找不找得到出口都 `CONSUME`
/// （找不到时发 `spectator.cannot_teleport`）；其余 `PASS`，不调用物品的 `useOn`。
fn spectator_use_item_on(region: &mut Region, id: PlayerId, packet: &UseItemOn) {
    if menu::open_block(region, id, packet.pos) || lectern::open(region, id, packet.pos) {
        swing(region, id, packet.hand, InteractionResult::Consume);
        return;
    }
    use mc_bamboo_blocks::portal_travel::PortalKind;
    let kind = region
        .chunks
        .block(packet.pos)
        .and_then(|state| PortalKind::of(BlockState(state)));
    match kind {
        Some(PortalKind::Nether) => {
            crate::nether_portal::send_player_through(region, id, packet.pos, true)
        }
        Some(PortalKind::End) => {
            let (to, target) = crate::end_portal::destination(region);
            crate::dimension_change::request_portal(region, id, to, target, true);
        }
        Some(PortalKind::EndGateway) => {
            if crate::end_gateway::can_resolve(region, packet.pos) {
                crate::dimension_change::request_portal(
                    region,
                    id,
                    region.dim,
                    crate::dimension_change::TransitTarget::EndGateway { entry: packet.pos },
                    true,
                );
            } else {
                spectator_portal_failed(region, id);
            }
        }
        None => {
            swing(region, id, packet.hand, InteractionResult::Pass);
            return;
        }
    }
    swing(region, id, packet.hand, InteractionResult::Consume);
}

/// 旁观者点到没有出口的传送门。 / A spectator used a portal without a destination.
pub(crate) fn spectator_portal_failed(region: &mut Region, id: PlayerId) {
    let content = Component::translate("spectator.cannot_teleport", []).color(Color::Red);
    crate::chat::send_system_message(region, id, &content, true);
}

/// `BlockHitResult`。点击点和官方解码时一样，是整数坐标加上 `f32` 的偏移。
fn block_hit(packet: &UseItemOn) -> BlockHit {
    let UseItemOn {
        pos,
        face,
        cursor: (x, y, z),
        inside,
        ..
    } = *packet;
    let location = Vec3::new(
        f64::from(pos.x) + f64::from(x),
        f64::from(pos.y) + f64::from(y),
        f64::from(pos.z) + f64::from(z),
    );
    BlockHit {
        pos,
        face,
        location,
        inside,
    }
}

/// 放置尝试没有成功，又正好点在世界的边界上。`blocks-inventory.md` 6.6。
fn send_limit_hint(links: &mut Links, id: PlayerId, packet: &UseItemOn, height: LevelHeight) {
    let (min_y, max_y) = (height.min_y(), height.max_y());
    match packet.face {
        Direction::Up if packet.pos.y >= max_y => send_build_limit(links, id, TOO_HIGH, max_y),
        Direction::Down if packet.pos.y <= min_y => send_build_limit(links, id, TOO_LOW, min_y),
        _ => {}
    }
}

/// 官方看结果的 `swingSource`：`SUCCESS` 客户端已经挥过了，`SUCCESS_SERVER` 没有，`CONSUME` 不挥手。
/// 官方在两个分支里各调用一次，客户端的动画不分一次两次，这里只发一次。
fn swing(region: &mut Region, id: PlayerId, hand: Hand, result: InteractionResult) {
    match result {
        InteractionResult::Success => entity_sync::broadcast_swing(region, id, hand),
        InteractionResult::SuccessServer => {
            entity_sync::broadcast_swing_with_self(region, id, hand);
        }
        _ => {}
    }
}

/// `use_item`：对着空气或者水用手里的物品，官方 `handleUseItem` 的顺序。
pub(crate) fn on_use_item(
    region: &mut Region,
    id: PlayerId,
    hand: Hand,
    sequence: i32,
    rotation: (f32, f32),
) {
    on_use_item_with_maps(region, None, id, hand, sequence, rotation);
}

/// 同 [`on_use_item`]，由主控传入权威 [`MapStore`](crate::map::MapStore) 以避免多岛地图 ID 撞号。
///
/// Like [`on_use_item`], passing the master's authoritative `MapStore` so map
/// ID allocation is globally unique across islands.
pub(crate) fn on_use_item_with_maps(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    hand: Hand,
    sequence: i32,
    (yaw, pitch): (f32, f32),
) {
    if !record_sequence(region, id, sequence) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.dead || player.inventory.held(hand).is_empty() {
        return;
    }
    // 视线找水面用的是包里的朝向，不是上一次移动包的。
    movement::snap_rotation(player, yaw, pitch);
    // 官方 `useItem` 对旁观者直接 `PASS`，对着空气也不会把睡莲、桶这类放出去。
    if player.game_mode == GameMode::Spectator {
        return;
    }
    let player = if region.hook_mask & (1 << mc_bamboo_plugin::abi::USE_AIR) != 0 {
        if crate::plugin::use_air(region, id, hand) {
            return;
        }
        let player = region.players.get_mut(&id).unwrap();
        if player.dead
            || player.game_mode == GameMode::Spectator
            || player.inventory.held(hand).is_empty()
        {
            return;
        }
        player
    } else {
        player
    };
    // ServerPlayerGameMode.useItem checks the actual stack after the interaction hook.
    // Keep rotation and sequence acknowledgement, but never begin a use while cooling down.
    if crate::ender_pearl::on_cooldown(player, player.inventory.held(hand)) {
        return;
    }
    // 鱼桶要从这一堆上的组件还原鱼，先抄下来。
    // A fish bucket restores its fish from this stack's components, so copy it first.
    let held = player.inventory.held(hand).clone();
    // `Item.use` → `Consumable.startConsuming`：可消耗物品先进入「正在使用」，
    // 不往下走放置 / 方块交互链。先把 `actor` 抄出来，`start` 要独占借 `region`。
    let actor = actor_of(player, id);
    // `BundleItem.use`：只 `startUsingItem`，逐件倒出在 `player_consume::tick`。
    if mc_bamboo_protocol::components::bundle::is_bundle_item(held.item) {
        let was_using = player.use_item.is_some() || player.weapon_use.is_some();
        if crate::player_consume::start_bundle(player, hand, held.item) {
            if !was_using {
                crate::player_consume::announce_start(region, id, hand, &held);
            }
            return;
        }
    }
    // `BoatItem.use`：`getPlayerPOVHitResult` 之前先查 5 格内 `CAN_BE_PICKED`
    // 实体；玩家眼睛落在某个实体的盒子里就 `PASS`，不放船。
    if mc_bamboo_blocks::entity::boat::entity_type_for_item(held.item).is_some() {
        let view = mc_bamboo_core::Vec3::view_vector(yaw, pitch).scale(5.0);
        let bb = player.bounding_box();
        let area = mc_bamboo_core::Aabb::new(
            bb.min_x + view.x.min(0.0),
            bb.min_y + view.y.min(0.0),
            bb.min_z + view.z.min(0.0),
            bb.max_x + view.x.max(0.0),
            bb.max_y + view.y.max(0.0),
            bb.max_z + view.z.max(0.0),
        )
        .inflate(1.0, 1.0, 1.0);
        let eye = mc_bamboo_core::Vec3::new(
            player.position().x,
            player.position().y + player.eye_height(),
            player.position().z,
        );
        let mut blocked = false;
        region.entities.for_each_in(area, &mut |public| {
            // `EntitySelector.CAN_BE_PICKED` 就是 `Entity.isPickable()`，不是所有活实体。
            if !public.is_pickable() {
                return;
            }
            // `getPickRadius()` 对船 / 生物 / 矿车都是 0，直接用实体盒子判眼睛是否在内。
            if public.bounding_box().contains(eye.x, eye.y, eye.z) {
                blocked = true;
            }
        });
        if blocked {
            return;
        }
    }
    // `InstrumentItem.use`：吹山羊角，结果是 `CONSUME`（不挥手）。它整个覆盖了 `Item.use`，
    // 所以排在可消耗物品前面。
    // `InstrumentItem.use`: toot a goat horn, `CONSUME` without a swing. It overrides
    // `Item.use` entirely, so it comes before consumables.
    if crate::player_horn::use_horn(region, id, hand) {
        return;
    }
    // `SpyglassItem.use`：举起望远镜，结果是 `CONSUME`（不挥手）。
    // `SpyglassItem.use`: raise the spyglass, `CONSUME` without a swing.
    if crate::player_spyglass::start(region, id, hand) {
        return;
    }
    // `KnowledgeBookItem.use` 也整个覆盖了 `Item.use`。
    // `KnowledgeBookItem.use` overrides `Item.use` entirely as well.
    if let Some(result) = crate::player_knowledge_book::use_book(region, id, hand) {
        swing(region, id, hand, result);
        return;
    }
    if crate::player_consume::start(region, id, hand) {
        return;
    }
    // `Item.use` 的 `EQUIPPABLE` 一支：手持可右键穿戴的装备（盔甲、鞘翅等）穿戴 / 互换。
    // `Item.use` `EQUIPPABLE` branch: wear or swap a swappable equippable item on right-click.
    if let Some(result) = crate::player_equip::try_swap(region, id, hand) {
        swing(region, id, hand, result);
        return;
    }
    // `Item.use` 的 `BLOCKS_ATTACKS` 一支：举盾（冷却中什么也不做）。
    // The `BLOCKS_ATTACKS` branch of `Item.use`: raise the shield (nothing while on cooldown).
    if crate::player_shield::start(region, id, hand) {
        return;
    }
    // `BowItem.use` / `CrossbowItem.use`：拉弓、装填，或者射出手里已经装好的弩。
    //
    // `BowItem.use` / `CrossbowItem.use`: draw, load, or fire a charged crossbow.
    if crate::player_weapon::start(region, id, hand) {
        return;
    }
    // `EggItem.use`：扔出鸡蛋，返回 `SUCCESS`。
    // `EggItem.use`: throw the egg and return `SUCCESS`.
    if crate::player_egg::throw(region, id, hand) {
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `ThrowablePotionItem.use` / `ExperienceBottleItem.use`：扔出喷溅 / 滞留药水或附魔之瓶，
    // 返回 `SUCCESS`。
    // `ThrowablePotionItem.use` / `ExperienceBottleItem.use`: throw a splash / lingering potion
    // or a bottle o' enchanting and return `SUCCESS`.
    if crate::player_potion::throw(region, id, hand) {
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `WindChargeItem.use`：扔出一枚风弹，返回 `SUCCESS`。
    if crate::player_wind_charge::throw(region, id, hand) {
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `FishingRodItem.use`：抛竿或收竿，返回 `SUCCESS`。
    // `FishingRodItem.use`: cast or retrieve the fishing bobber, returning `SUCCESS`.
    if crate::player_fishing::use_rod(region, id, hand) {
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `EnderEyeItem.use`：瞄着框架返回 `PASS`，否则找要塞扔出 `EyeOfEnder`（`SUCCESS_SERVER`）或 `CONSUME`。
    // `EnderEyeItem.use`: `PASS` on a frame, otherwise throw an `EyeOfEnder` (`SUCCESS_SERVER`) or `CONSUME`.
    if let Some(result) = crate::player_ender_eye::use_eye(region, id, hand, &actor) {
        swing(region, id, hand, result);
        return;
    }
    // `EmptyMapItem.use`：空地图右键创建已填充地图，返回 `SUCCESS`。
    // `EmptyMapItem.use`: create a filled map from an empty map, returning `SUCCESS`.
    if crate::map::use_empty_map(region, maps, id, hand) {
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `FireworkRocketItem.use`：仅在玩家 `isFallFlying()`（鞘翅滑翔）时生成附着烟花加速。
    // 滑翔时生成附着在玩家身上的烟花、扣物品（创造模式不扣）、记使用统计并返回 `SUCCESS`；
    // 不滑翔官方返回 `PASS`，什么都不做。
    //
    // `FireworkRocketItem.use`: only spawns an attached boost rocket while fall flying.
    // While gliding it spawns a rocket attached to the player, consumes one (not in
    // creative), awards the use stat and returns `SUCCESS`; vanilla returns `PASS`
    // and does nothing otherwise.
    if held.item == items::FIREWORK_ROCKET {
        let Some((position, owner_uuid, fall_flying)) = region.players.get(&id).map(|player| {
            (
                player.position(),
                *player.uuid.as_bytes(),
                player.sync.is_fall_flying(),
            )
        }) else {
            return;
        };
        if !fall_flying {
            return;
        }
        if region
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::PLAYER_ELYTRA_BOOST)
            && crate::plugin::refuses_boost(region, id, hand, held.count)
        {
            return;
        }
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            // 官方顺序：`dropAllLeashConnections` → SHEAR 游戏事件 → 播 `LEAD_BREAK`
            // → 生成烟花 → `consume` → `awardStat`。剪刀剪结 / 剪生物复用同一套解绳。
            //
            // Official order: `dropAllLeashConnections` → SHEAR game event →
            // `LEAD_BREAK` sound → spawn the rocket → `consume` → `awardStat`.
            // The shears paths reuse the same leash-drop helper.
            //
            // 字节码里 `dropAllLeashConnections(null)` 仍发 SHEAR（`Context(null, null)`），
            // 和任务书「传 null 就不发」不同；按字节码，这里发一条空源的 SHEAR。
            // `LEAD_BREAK` 挂在玩家身上（`playSound(null, player, ..)` → `sound_entity`），
            // 世界借出结束后再发。
            // `LEAD_BREAK` is attached to the player (`playSound(null, player, ..)` →
            // `sound_entity`) and goes out once the world borrow ends.
            if mc_bamboo_blocks::entity::leash_knot::drop_all_leashed_to(&mut world, id.0) {
                mc_bamboo_blocks::entity::leash_knot::shear_game_event(
                    &mut world, position, None, false,
                );
                world.push_effect(Effect::EntitySound(
                    mc_bamboo_blocks::level::EntitySound::new(
                        id.0,
                        position,
                        mc_bamboo_data::sound_event("minecraft:item.lead.break"),
                        sounds::NEUTRAL,
                    ),
                ));
            }
            world.spawn_firework(&mc_bamboo_blocks::entity::firework_rocket::FireworkShot {
                position,
                owner: Some(id.0),
                owner_uuid: Some(owner_uuid),
                item: held.clone(),
                shot_at_angle: false,
                attached_to_target: Some(id.0),
                shoot: None,
            });
            world.drain_effects()
        };
        send_effects(region, Some(id), &effects);
        crate::item_use_stats::award(region, id, held.item);
        crate::inventory::shrink_held(region, id, hand);
        swing(region, id, hand, InteractionResult::Success);
        return;
    }
    // `FoodOnAStickItem.use`：拿着胡萝卜钓竿骑着由自己控制的猪、或拿着诡异菌钓竿骑着
    // 由自己控制的炽足兽时，右键让它加速并扣耐久（7 / 1 点）；没加速成则只记一次使用统计。
    //
    // `FoodOnAStickItem.use`: with a carrot on a stick on a player-controlled pig, or a
    // warped fungus on a stick on a player-controlled strider, right-click boosts it and
    // spends durability (7 / 1 points); a failed use only awards the item-use stat.
    let steering = match held.item {
        items::CARROT_ON_A_STICK => Some((mc_bamboo_blocks::entity::mob::MobType::Pig, 7)),
        items::WARPED_FUNGUS_ON_A_STICK => {
            Some((mc_bamboo_blocks::entity::mob::MobType::Strider, 1))
        }
        _ => None,
    };
    if let Some((steered, damage)) = steering {
        let vehicle = region
            .players
            .get(&id)
            .and_then(|player| player.riding.vehicle);
        let boosted = vehicle.is_some_and(|vehicle| {
            region
                .entities
                .with_mut(vehicle, |entity| {
                    entity.with_mob(|me, mob| {
                        if mob.mob_type != steered
                            || mob.controlling_passenger(me.passengers.first().copied())
                                != Some(id.0)
                        {
                            return false;
                        }
                        let random = mc_bamboo_blocks::entity::EntityRandom(
                            std::cell::RefCell::new(me.random),
                        );
                        let boosted = mob.pig_steering.boost(&random);
                        me.random = random.0.into_inner();
                        if boosted {
                            mob.needs_sync = true;
                        }
                        boosted
                    })
                })
                .flatten()
                .unwrap_or(false)
        });
        if boosted {
            durability::hurt_and_convert_on_break(region, id, hand, damage);
            swing(region, id, hand, InteractionResult::SuccessServer);
        } else {
            crate::item_use_stats::award(region, id, held.item);
        }
        return;
    }

    let outcome = if region.hook_mask & crate::plugin::USE_CHECKS != 0 {
        crate::plugin::placing(region, id, &actor, hand, None, &held)
    } else {
        let (mut level, ticks) = region.block_level();
        mc_bamboo_blocks::use_item_with_stack(&mut level, ticks, &actor, hand, &held)
    };
    // `BucketItem.use` / `BoatItem.use` 成功时记 `ITEM_USED`。
    // `BucketItem.use` / `BoatItem.use` award `ITEM_USED` on success.
    award_item_used(region, id, &outcome, held.item);

    // 睡莲这类 `PlaceOnWaterBlockItem` 的放置走这条路，一样要把组件留给方块实体。
    if let Some(placed) = outcome.placed_at {
        let stack = region
            .players
            .get(&id)
            .map(|player| player.inventory.held(hand).clone());
        let has_block_entity_data = stack
            .as_ref()
            .is_some_and(crate::command_block::has_block_entity_data);
        if let Some(stack) = stack {
            block_items::apply(region, placed, id, &stack);
        }
        crate::command_block::on_placed(region, placed, has_block_entity_data);
    }
    send_effects(region, Some(id), &outcome.effects);
    // 方块层 `Item.use` 路径记下的换物品：船和刷怪蛋成功时 `consume(1, player)`（生存模式
    // 减一个），玻璃瓶装水是 `ItemUtils.createFilledResult`。
    //
    // The hand change recorded on the block layer's `Item.use` paths: a successful boat
    // or spawn egg `consume(1, player)` (one fewer in survival), and a filled glass bottle
    // `ItemUtils.createFilledResult`.
    if let Some(exchange) = &outcome.item_exchange {
        crate::inventory::apply_item_exchange(region, id, hand, exchange);
    }
    let mut result = outcome.result;
    if !result.consumes_action() && book::use_in_hand(region, id, hand) {
        result = InteractionResult::Success;
    }
    swing(region, id, hand, result);
}

/// 结果成功、并且官方在这条路径上记 `ITEM_USED` 时给手里的物品记一次。
///
/// Award `ITEM_USED` once for the held item when the result is a success on a path where
/// official awards it.
fn award_item_used(
    region: &mut Region,
    id: PlayerId,
    outcome: &mc_bamboo_blocks::Outcome,
    item: i32,
) {
    if outcome.awards_item_used && outcome.result.consumes_action() {
        crate::item_use_stats::award(region, id, item);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod random_tick_bench;

#[cfg(test)]
mod parallel_prep_bench;

#[cfg(test)]
mod loot_view_bench;

#[cfg(test)]
mod consume_tests;

#[cfg(test)]
mod exhaustion_tests;

#[cfg(test)]
mod experience_tests;

#[cfg(test)]
mod replaced_tests;

#[cfg(test)]
mod rule_effect_tests;

/// `ServerGamePacketListenerImpl.handleInteract`：官方先校验实体存在、世界边界和够距，
/// 再用包里那只手走 `Player.interactOn`；另一只手要客户端另发一个包。
///
/// Vanilla's `handleInteract`: validate the entity and the reach, then run
/// `Player.interactOn` with the packet's hand; the other hand takes another packet from the
/// client.
#[cfg(test)]
pub(crate) fn on_interact_entity(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    hand: Hand,
    using_secondary_action: bool,
) {
    // 菜单 / 测试路径没有点击位置，按官方 `INTERACT`（非 `INTERACT_AT`）给零向量。
    // Menu / test paths carry no hit point; use the zero vector of a plain `INTERACT`.
    on_interact_entity_at(
        region,
        id,
        entity_id,
        hand,
        using_secondary_action,
        Vec3::default(),
    );
}

fn record_interacted_with_entity(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    item: serde_json::Value,
) {
    let payload = serde_json::json!({
        "item": item,
        "entity": if region.players.contains_key(&PlayerId(entity_id)) {
            crate::advancement_triggers::player_descriptor(region, PlayerId(entity_id))
        } else {
            crate::advancement_triggers::entity_descriptor(region, entity_id)
        },
        "player": crate::advancement_triggers::player_descriptor(region, id),
    });
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:player_interacted_with_entity",
        payload,
    );
}

/// 右键点一名玩家：`Entity.interact` 对玩家只剩剪刀剪断他牵着的拴绳
/// （[`mc_bamboo_blocks::World::interact_player`]）。
///
/// A right click on a player: what is left of `Entity.interact` for one is shears cutting the
/// leads they hold ([`mc_bamboo_blocks::World::interact_player`]).
fn interact_player(region: &mut Region, id: PlayerId, target_id: PlayerId, hand: Hand) {
    let (Some(player), Some(target)) = (region.players.get(&id), region.players.get(&target_id))
    else {
        return;
    };
    let position = player.position();
    let eye = Vec3::new(position.x, position.y + player.eye_height(), position.z);
    let range = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE) + 3.0;
    let target_position = target.position();
    if player.game_mode == GameMode::Spectator
        || !region
            .global
            .world_border
            .is_within_bounds_pos(BlockPos::containing(target_position))
        || crate::player_attack::player_bounds(target)
            .1
            .distance_to_sqr(eye)
            >= range * range
    {
        return;
    }
    if id != target_id
        && region.hook_mask & (1 << mc_bamboo_plugin::abi::USE_ENTITY) != 0
        && (crate::plugin::use_entity(region, id, target_id.0, target_position, hand)
            || !region.players.contains_key(&target_id))
    {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let held = player.inventory.held(hand).clone();
    if held.item != items::SHEARS {
        return;
    }
    let sneaking = player.sync.shift_key_down;
    let (result, effects) = crate::durability::run(region, id, hand, |region| {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let result =
            world.interact_player(target_id.0, target_position, id.0, &held, hand, sneaking);
        (result, world.into_effects())
    });
    send_effects(region, Some(id), &effects);
    if result.consumes_action() {
        let item = crate::advancement_triggers::item_stack_json(&held);
        record_interacted_with_entity(region, id, target_id.0, item);
        swing(region, id, hand, result);
    }
}

/// `ServerGamePacketListenerImpl.handleInteract`：带 `INTERACT_AT` 的点击位置。
///
/// `ServerGamePacketListenerImpl.handleInteract`: with the `INTERACT_AT` hit point.
pub(crate) fn on_interact_entity_at(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    hand: Hand,
    using_secondary_action: bool,
    location: Vec3,
) {
    // 官方 `handleInteract` 一上来就 `player.setShiftKeyDown(packet.usingSecondaryAction())`，
    // 目标在不在都设：马科用它判断开物品栏，`canRide` 用它拦住上载具。
    // Vanilla `handleInteract` starts with
    // `player.setShiftKeyDown(packet.usingSecondaryAction())`, target or not: equines read
    // it to open their inventory and `canRide` reads it to refuse a mount.
    if let Some(player) = region.players.get_mut(&id) {
        crate::entity_sync::set_shift_key_down(player, using_secondary_action);
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let spectator = player.game_mode == GameMode::Spectator;
    let position = player.position();
    let eye_height = player.eye_height();
    let entity_reach = player.attributes.value(attribute::ENTITY_INTERACTION_RANGE);
    if region.players.contains_key(&PlayerId(entity_id)) {
        interact_player(region, id, PlayerId(entity_id), hand);
        return;
    }
    let eye = Vec3::new(position.x, position.y + eye_height, position.z);
    let range = entity_reach + 3.0;
    // 大实体的碰撞箱会伸出所在方块，按眼睛到碰撞箱的最短距离判断。
    // Large entities extend past their block, so measure from the eye to the nearest point on the box.
    let within_reach = |block: BlockPos, bounds: Aabb| {
        region.global.world_border.is_within_bounds_pos(block)
            && bounds.distance_to_sqr(eye) < range * range
    };
    let Some(target) = region.entities.public_at(entity_id) else {
        return;
    };
    if target.removed || !within_reach(target.block_position(), target.bounding_box()) {
        return;
    }
    // 官方 `Player.interactOn` 的旁观者分支：只有 `MenuProvider` 实体（运输船、运输矿车、漏斗矿车）
    // 有反应，打开它的菜单；其余 `PASS`。
    // The spectator branch of vanilla `Player.interactOn`: only `MenuProvider` entities (chest
    // boats, chest and hopper minecarts) react, by opening their menu; anything else is `PASS`.
    if spectator {
        crate::menu::open_entity_container_as_spectator(region, id, entity_id);
        return;
    }
    let (player, target) = if region.hook_mask & (1 << mc_bamboo_plugin::abi::USE_ENTITY) != 0 {
        let pos = target.position;
        if crate::plugin::use_entity(region, id, entity_id, pos, hand) {
            return;
        }
        let Some(player) = region.players.get(&id) else {
            return;
        };
        let Some(target) = region.entities.public_at(entity_id) else {
            return;
        };
        if target.removed || player.game_mode == GameMode::Spectator {
            return;
        }
        (player, target)
    } else {
        (player, target)
    };
    let game_mode = player.game_mode;
    let player_uuid = *player.uuid.as_bytes();
    let main_held = player.inventory.held(Hand::Main).clone();
    let off_held = player.inventory.held(Hand::Off).clone();
    let player_height = player.height();
    let is_knot = matches!(
        target.kind,
        mc_bamboo_blocks::entity::KindPublic::LeashKnot { .. }
    );
    let is_boat = matches!(target.kind, mc_bamboo_blocks::entity::KindPublic::Boat(_));
    let is_item_frame = matches!(
        target.kind,
        mc_bamboo_blocks::entity::KindPublic::ItemFrame(_)
    );
    // `ItemFrame.interact` 只在空框放物品时查地图追踪上限，先记下框是否为空。
    // `ItemFrame.interact` checks the tracked-decoration limit only when inserting
    // into an empty frame; remember whether the frame is empty now.
    let frame_empty = matches!(
        &target.kind,
        mc_bamboo_blocks::entity::KindPublic::ItemFrame(frame) if frame.item.is_empty()
    );
    let is_minecart = matches!(
        target.kind,
        mc_bamboo_blocks::entity::KindPublic::Minecart(_)
    );
    let minecart_kind = match &target.kind {
        mc_bamboo_blocks::entity::KindPublic::Minecart(cart) => {
            mc_bamboo_blocks::entity::minecart::MinecartKind::from_entity_type(cart.entity_type)
        }
        _ => None,
    };
    let target_position = target.position;
    let target_is_mob = matches!(target.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_));
    let boat_is_chest = matches!(
        &target.kind,
        mc_bamboo_blocks::entity::KindPublic::Boat(boat)
            if mc_bamboo_blocks::entity::boat::is_chest(boat.entity_type)
    );
    let is_decor_target = matches!(
        &target.kind,
        mc_bamboo_blocks::entity::KindPublic::Cushion(_)
    ) || matches!(
        &target.kind,
        mc_bamboo_blocks::entity::KindPublic::Decor(data) if data.interaction().is_some()
    );
    if is_decor_target {
        let held = match hand {
            Hand::Main => &main_held,
            Hand::Off => &off_held,
        };
        let held_name = item_name_of(held.item);
        let _ = crate::decor::interact(
            region,
            id,
            entity_id,
            hand,
            using_secondary_action,
            &held_name,
        );
        return;
    }
    if !(target_is_mob || is_knot || is_boat || is_item_frame || is_minecart) {
        return;
    }
    let creative = game_mode == GameMode::Creative;
    // 官方 `handleInteract` 只用包里那只手（`player.interactOn(target, packet.hand(), ...)`）。
    // 原版客户端一只手没消耗动作才为另一只手再发一个包，所以这里不替它试另一只手：试了，
    // 主手空着、副手拿小麦喂小牛就会喂两次。另一只手的物品只给 `isHolding` 那种两手都看的
    // 判断（`other_item`）。
    // Vanilla `handleInteract` uses only the packet's hand (`player.interactOn(target,
    // packet.hand(), ...)`). The vanilla client sends another packet for the other hand only
    // when one hand consumed nothing, so the other hand is never tried here: trying it would
    // feed a calf twice with an empty main hand and wheat in the off hand. The other hand's
    // item only serves checks that look at both hands such as `isHolding` (`other_item`).
    if let Some(kind) = minecart_kind {
        use mc_bamboo_blocks::entity::minecart::MinecartKind;
        match kind {
            // `MinecartFurnace.interact`：手上那一件是燃料就 `addFuel`，成功扣一个；
            // 不管成没成，官方都返回 SUCCESS（挥手）。
            // `MinecartFurnace.interact`: add fuel from the held hand, shrink on
            // success, and always report SUCCESS (the swing).
            MinecartKind::Furnace => {
                let held = match hand {
                    Hand::Main => main_held.clone(),
                    Hand::Off => off_held.clone(),
                };
                let fuel_item = mc_bamboo_blocks::state::item_is_tagged(
                    held.item,
                    mc_bamboo_data::tags::item_tags::FURNACE_MINECART_FUEL,
                );
                let cart_position = target_position;
                let mut added = false;
                region.entities.with_mut(entity_id, |entity| {
                    if let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind {
                        added = cart.add_fuel(position, cart_position, fuel_item);
                    }
                });
                if added {
                    inventory::apply_item_exchange(
                        region,
                        id,
                        hand,
                        &mc_bamboo_blocks::ItemExchange::Shrink,
                    );
                }
                swing(region, id, hand, InteractionResult::Success);
                return;
            }
            // `Minecart.interact`：非潜行且车里没人时 `player.startRiding(this)`。
            MinecartKind::Rideable => {
                if !using_secondary_action {
                    crate::riding::mount(region, id, entity_id);
                    if crate::riding::passengers(region, entity_id).contains(&id.0) {
                        swing(region, id, hand, InteractionResult::Success);
                    }
                }
                return;
            }
            // `MinecartChest` / `MinecartHopper.interact`：潜行或没上成车时
            // `interactWithContainerVehicle` 打开实体容器菜单（和船共用一套）。
            // `MinecartChest` / `MinecartHopper.interact`: opening the entity
            // container menu shares the chest-boat path.
            MinecartKind::Chest | MinecartKind::Hopper => {
                crate::menu::open_entity_container(region, id, entity_id);
                return;
            }
            MinecartKind::CommandBlock
                if region
                    .players
                    .get(&id)
                    .is_some_and(|player| crate::command_block::player_can_use(player)) =>
            {
                swing(region, id, hand, InteractionResult::Success);
            }
            _ => {}
        }
        return;
    }
    if is_item_frame {
        // 物品展示框：空框放手上物品，已有物品则顺时针旋转 45 度。
        // Item frame: place held item when empty, otherwise rotate by 45 degrees.
        let held = match hand {
            Hand::Main => main_held.clone(),
            Hand::Off => off_held.clone(),
        };
        // `ItemFrame.interact`：空框放带 `map_id` 的地图前，若地图数据
        // `isTrackedCountOverLimit(256)` 则返 `FAIL`，不放入。
        // `ItemFrame.interact`: inserting a map into an empty frame fails when
        // the saved data is over the tracked-decoration limit (256).
        if frame_empty
            && let Some(map_id) = crate::map::stack_map_id(&held)
            && region
                .global
                .maps
                .get(map_id)
                .is_some_and(|data| data.is_tracked_count_over_limit(256))
        {
            swing(region, id, hand, InteractionResult::Fail);
            return;
        }
        let (outcome, effects) = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let out = world.interact_item_frame_by(entity_id, &held, creative, Some(id.0));
            (out, world.into_effects())
        };
        send_effects(region, Some(id), &effects);
        if outcome.consume_held {
            inventory::apply_item_exchange(
                region,
                id,
                hand,
                &mc_bamboo_blocks::ItemExchange::Shrink,
            );
        }
        if outcome.result.consumes_action() {
            swing(region, id, hand, outcome.result);
        }
        return;
    }
    if is_knot {
        // 拴绳结：剪刀剪断绳子，或把玩家 / 结之间的生物转来转去。
        let held = match hand {
            Hand::Main => main_held.clone(),
            Hand::Off => off_held.clone(),
        };
        let (result, effects) = crate::durability::run(region, id, hand, |region| {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let result = world.interact_knot(
                entity_id,
                id.0,
                player_uuid,
                &held,
                hand,
                using_secondary_action,
            );
            (result, world.into_effects())
        });
        send_effects(region, Some(id), &effects);
        if result.consumes_action() {
            swing(region, id, hand, result);
        }
        return;
    }
    let held = match hand {
        Hand::Main => main_held.clone(),
        Hand::Off => off_held.clone(),
    };
    let held_name = item_name_of(held.item);
    let request = mc_bamboo_blocks::entity::mob::interact::MobInteractRequest {
        player_uid: id.0,
        player_uuid,
        hand,
        held,
        other_item: match hand {
            Hand::Main => off_held.item,
            Hand::Off => main_held.item,
        },
        creative,
        position,
        player_height,
        sneaking: using_secondary_action,
        difficulty: region.global.difficulty as i32,
        hit_pos: Some(location),
        spectator: game_mode == GameMode::Spectator,
    };
    // `SulfurCube.mobInteract`：走到点燃那一支时 `tntExplodes` 关着就提示
    // `block.minecraft.tnt.disabled` 并返回 `PASS`（不点燃、不扣物品）。生物交互读不到
    // 游戏规则，所以在这里先拦。旁观者到不了 `mobInteract`。
    // `SulfurCube.mobInteract`: the priming branch shows `block.minecraft.tnt.disabled`
    // and passes while `tntExplodes` is off. Mob interaction cannot read game rules, so
    // it is intercepted here. Spectators never reach `mobInteract`.
    if game_mode != GameMode::Spectator
        && (request.held.item == items::FLINT_AND_STEEL || request.held.item == items::FIRE_CHARGE)
        && !region
            .global
            .rules
            .bool(mc_bamboo_data::gamerules::TNT_EXPLODES)
        && let Some(target) = region.entities.get(entity_id)
        && let mc_bamboo_blocks::entity::EntityKind::Mob(mob) = &target.kind
        && mc_bamboo_blocks::entity::mob::sulfur_cube::primes_on_use(mob, request.held.item)
    {
        let content = Component::translate("block.minecraft.tnt.disabled", Vec::new());
        crate::chat::send_system_message(region, id, &content, true);
        return;
    }
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::BUCKET_FILL) != 0
        && crate::plugin::refuses_bucket_capture(region, id, entity_id, &request)
    {
        if let Some(p) = region.players.get_mut(&id) {
            let slot = p.inventory.hand_slot(hand);
            inventory::send_slot(p, &mut region.links, slot);
        }
        return;
    }
    // 剪刀在交互里扣耐久，所以交互期间把玩家的手交给方块逻辑。
    // Shears lose durability inside the interaction, so lend the hands to block logic.
    let outcome = crate::durability::run(region, id, hand, |region| {
        let (result, effects) = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let result = world.interact_mob(entity_id, &request);
            (result, world.into_effects())
        };
        // 哞菇的剪毛声挂在原实体上，先发声音，再按世界队列发转换粒子和移除。
        // The shear sound belongs to the old mooshroom. Flush it before the
        // conversion particles and let the queued EndTracking remove it once.
        if !effects.is_empty() {
            if result.shear {
                send_departed_events(region, entity_id);
            }
            send_effects(region, Some(id), &effects);
        }
        result
    });
    if is_boat && !outcome.result.consumes_action() {
        let is_chest = boat_is_chest;
        // `AbstractBoat.interact`：`super.interact` 放行后，非潜行且
        // `outOfControlTicks < 60` 时 `player.startRiding(this)`。
        if !using_secondary_action {
            crate::riding::mount(region, id, entity_id);
            if crate::riding::passengers(region, entity_id).contains(&id.0) {
                swing(region, id, hand, InteractionResult::Success);
                return;
            }
        }
        // `AbstractChestBoat.interact`：super 返回 PASS（没上成船或潜行）时
        // `interactWithContainerVehicle(player)` 打开 27 格菜单。
        if is_chest {
            crate::menu::open_entity_container(region, id, entity_id);
        }
        return;
    }
    // 村民不由 `mobInteract` 处理：右键按 `Villager.mobInteract` 分支走
    // （幼年摇头、`NONE` 职业摇头 + 消耗、有职业进交易菜单）。
    // Bamboo's mobInteract does not implement villagers; handle `Villager.mobInteract`
    // here before the generic "pass" filter.
    if !outcome.result.consumes_action()
        && request.held.item != items::VILLAGER_SPAWN_EGG
        && let Some(result) = crate::merchant::interact(region, id, entity_id, hand == Hand::Main)
    {
        // `Mob.interact`：`mobInteract` 消耗了动作就 `gameEvent(ENTITY_INTERACT, player)`，
        // 幼年摇头、交易都算。
        // `Mob.interact`: a consumed `mobInteract` emits `gameEvent(ENTITY_INTERACT,
        // player)`, for a baby's head shake and for trading alike.
        if result.consumes_action() {
            crate::riding::interacted_event(region, id, entity_id, using_secondary_action);
            // 村民的 SUCCESS / CONSUME 保留交互前本手的物品，空手就是空堆。
            // Villager SUCCESS / CONSUME keep the stack from the packet's hand before interaction.
            let item = crate::advancement_triggers::item_stack_json(&request.held);
            record_interacted_with_entity(region, id, entity_id, item);
        }
        swing(region, id, hand, result);
        return;
    }
    if !outcome.result.consumes_action() {
        return;
    }
    // `Mob.shearItem` 在 `interact` 里面就触发 `PLAYER_SHEARED_EQUIPMENT(player, 剪下的那件,
    // 生物)`，早于下面的 `PLAYER_INTERACTED_WITH_ENTITY`。
    // `Mob.shearItem` fires `PLAYER_SHEARED_EQUIPMENT(player, the item sheared off, mob)`
    // inside `interact`, before `PLAYER_INTERACTED_WITH_ENTITY` below.
    if outcome.sheared_equipment
        && let Some(sheared) = &outcome.drop_stack
    {
        let payload = serde_json::json!({
            "item": item_name_of(sheared.item),
            "entity": crate::advancement_triggers::entity_descriptor(region, entity_id),
        });
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:player_sheared_equipment",
            payload,
        );
    }
    // `handleInteract` 的 `PLAYER_INTERACTED_WITH_ENTITY.trigger(player, 交互前手里那件的
    // 拷贝, entity)`：交互成功就报。
    // `handleInteract`'s `PLAYER_INTERACTED_WITH_ENTITY.trigger(player, a copy of the
    // stack held before, entity)` once the interaction succeeds.
    record_interacted_with_entity(region, id, entity_id, held_name.into());
    // `TamableAnimal.tame` / `AbstractHorse.tameWithName`：交互里当场驯服成功。
    // 实体描述带上品种组件：「恋猫狂」「狼群」按 `minecraft:components` 判品种。
    // The description carries the variant components: A Complete Catalogue and The
    // Whole Pack judge the variant through `minecraft:components`.
    if outcome.tamed {
        let entity = crate::advancement_triggers::entity_descriptor(region, entity_id);
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:tame_animal",
            serde_json::json!({ "entity": entity }),
        );
    }
    // `Bucketable.bucketMobPickup`：鱼桶 / 美西螈桶 / 蝌蚪桶也是 FILLED_BUCKET。
    if outcome.filled_bucket {
        let item = outcome
            .replacement
            .as_ref()
            .map(|stack| item_name_of(stack.item))
            .unwrap_or_default();
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:filled_bucket",
            serde_json::json!({"item": item}),
        );
    }
    // `createFilledResult` 自己会消耗手里的一个，有交回物品时不再另扣。
    // `createFilledResult` consumes the held item itself, so no extra shrink then.
    if outcome.shrink_held && outcome.replacement.is_none() {
        // 狼铠修复走官方 `ItemStack.shrink`：创造模式也扣一个鳞甲。
        if outcome.shrink_even_creative {
            inventory::shrink_held_force(region, id, hand);
        } else {
            inventory::shrink_held(region, id, hand);
        }
    }
    if let Some(replacement) = outcome.replacement {
        inventory::give_filled_result(region, id, hand, replacement, outcome.limit_creative);
    }
    // 马科 `openCustomInventoryScreen` 在 `mobInteract` 里当场开菜单，先于挥手。
    // Equine `openCustomInventoryScreen` opens the menu inside `mobInteract`, before the swing.
    if outcome.open_inventory {
        crate::menu::station::open_mount(region, id, entity_id);
    }
    // `doPlayerRide` 的 `startRiding`：骑手和载具两边一起改，排在开菜单之后、挥手之前。
    //
    // `startRiding` from `doPlayerRide` touches both sides; it goes after the
    // menu and before the swing.
    if outcome.ride {
        crate::riding::mount(region, id, entity_id);
        // `Mob.interact` 在 `mobInteract` 返回之后才 `gameEvent(ENTITY_INTERACT, player)`，
        // 所以排在 `startRiding` 的 `ENTITY_MOUNT` 后面；上没上成都发。
        // `Mob.interact` emits `gameEvent(ENTITY_INTERACT, player)` once `mobInteract`
        // has returned, hence after `startRiding`'s `ENTITY_MOUNT`, mounted or not.
        crate::riding::interacted_event(region, id, entity_id, using_secondary_action);
    }
    // 生物事件（爱心、挤奶音效）留在实体表里，同步阶段按官方收件人发出去。
    swing(region, id, hand, outcome.result);
}

#[cfg(test)]
mod boat_dismount_tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, registries::entity_type as ids};
    use mc_bamboo_world::flat;

    use super::*;
    use mc_bamboo_blocks::entity::{Entity, FIRST_ENTITY_ID, mob::MobType};

    /// 气泡柱甩下来的生物乘客用船专用 `getDismountLocationForPassenger`
    /// （`getCollisionHorizontalEscapeVector` + `DismountHelper`），不是 blocks 层
    /// 缺省的 `(x, bb.maxY, z)`。
    #[test]
    fn an_ejected_mob_passenger_uses_the_boat_dismount_location() {
        let mut region = Region::new(2, 20, false);
        let position = Vec3::new(0.5, f64::from(flat::surface_y()) + 1.0, 0.5);
        let boat = region.entities.spawn(Entity::boat(ids::OAK_BOAT, position));

        let mut rider = Entity::by_mob_type(MobType::Pig, position);
        rider.vehicle = Some(boat);
        let rider_id = region.entities.spawn(rider);
        assert!(rider_id >= FIRST_ENTITY_ID);

        // 缺省落位：改回 `stop_riding` 时 mob 就会落在这里。
        let vehicle = region.entities.public_at(boat).unwrap().clone();
        let default = mc_bamboo_blocks::entity::riding::dismount_location(&vehicle);

        send_effects(
            &mut region,
            None,
            &[Effect::BoatBubbleEvent {
                entity: boat,
                event: 71,
                ejected: vec![rider_id],
            }],
        );

        let landed = region.entities.public_at(rider_id).unwrap().position;
        assert_ne!(landed, default, "生物乘客不该用缺省 (x, bb.maxY, z) 落位");
        assert!(
            (landed.x - position.x).abs() > 0.1 || (landed.z - position.z).abs() > 0.1,
            "船专用落位应沿 escape vector 水平偏移: {landed:?}"
        );
        let _ = blocks::STONE;
    }
}
