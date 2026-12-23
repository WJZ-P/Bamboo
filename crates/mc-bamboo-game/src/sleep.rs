//! 官方 `ServerPlayer.startSleepInBed` / `ServerLevel` 的睡眠统计。
//!
//! 方块侧（`AbstractBedBlock.useWithoutItem`）已经把床的 `occupied` 置位或者给出
//! 失败原因；这里管玩家睡姿、重生点、快捷栏提示、每刻的 `SleepStatus` 统计，
//! 以及人数够了之后跳到早上、清除天气、叫醒所有人。
//!
//! Official `ServerPlayer.startSleepInBed` / `ServerLevel` sleep bookkeeping.
//! Block logic (`AbstractBedBlock.useWithoutItem`) sets the bed's `occupied`
//! flag or reports the failure; this module owns the player's sleeping pose,
//! spawn point, action-bar messages, the per-tick `SleepStatus` and the
//! morning skip (clock marker, weather reset and waking everyone).

use mc_bamboo_blocks::BedProblem;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{gamerules, registries::custom_stat};
use mc_bamboo_protocol::{
    packet::play::{EntityData, Pose as EntityPose, SetEntityData},
    text::Component,
};

use crate::{inbound::PlayerId, links::encode_frames, region::Region, world_state::RespawnData};

/// 官方 `Player.sleepCounter` 到 100 才算「睡够」。
const DEEP_SLEEP_TICKS: i32 = 100;
/// 官方 `Player.tick`：醒着的 `sleepCounter` 到 110 归零。
///
/// Vanilla `Player.tick`: the awake `sleepCounter` drops to 0 at 110.
const AWAKE_SLEEP_COUNTER_RESET: i32 = 110;
/// 官方 `minecraft:wake_up_from_sleep` 时间标记：0 刻，周期 24000。
const DAY_PERIOD: i64 = 24_000;
/// `ServerPlayer.isReachableBedBlock` 里 `Vec3.atBottomCenterOf` 的高度偏移
/// （床 VoxelShape 的上表面，`AbstractBedBlock.getSleepHeight`）。
///
/// The bed's shape top, used by `LivingEntity.setPosToBed`.
const BED_SLEEP_HEIGHT: f64 = 0.5625;

/// 一名玩家的睡眠状态，官方 `Player.sleepCounter` / `SLEEPING_POS_ID`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sleeping {
    pub(crate) pos: BlockPos,
    pub(crate) counter: i32,
}

/// 官方 `SleepStatus`：`activePlayers`（不算旁观者）和 `sleepingPlayers`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SleepStatus {
    active: i32,
    sleeping: i32,
    previous_active: i32,
    previous_sleeping: i32,
}

impl SleepStatus {
    /// 对拍用：直接按官方计数构造一份 `SleepStatus`。
    ///
    /// For the oracle: build a `SleepStatus` with the official counters.
    pub(crate) fn of_counts(active: i32, sleeping: i32) -> Self {
        Self {
            active,
            sleeping,
            previous_active: active,
            previous_sleeping: sleeping,
        }
    }

    /// `SleepStatus.sleepersNeeded(percentage)`：
    /// `max(1, ceil(activePlayers * percentage / 100))`。
    pub(crate) fn sleepers_needed(&self, percentage: i32) -> i32 {
        let scaled = (self.active as f32 * percentage as f32 / 100.0).ceil() as i32;
        scaled.max(1)
    }

    pub(crate) fn enough_sleeping(&self, percentage: i32) -> bool {
        self.sleeping >= self.sleepers_needed(percentage)
    }

    /// `announceSleepStatus` 的文字：睡够了是「正在跳过夜晚」，否则是「N/M 人在睡觉」。
    ///
    /// The text of `announceSleepStatus`: the night being skipped once enough sleep, otherwise
    /// how many of how many are sleeping.
    pub(crate) fn notice(&self, percentage: i32) -> Component {
        if self.enough_sleeping(percentage) {
            Component::translate("sleep.skipping_night", [])
        } else {
            Component::translate(
                "sleep.players_sleeping",
                [
                    self.sleeping.into(),
                    self.sleepers_needed(percentage).into(),
                ],
            )
        }
    }

    /// `SleepStatus.update(players)`：重数活跃 / 睡觉的人数，返回名单有没有变。
    /// 单独传玩家表，免得和 `Region.sleep` 的可变借用撞上。
    ///
    /// Takes the player table separately so it does not clash with the
    /// mutable borrow of `Region.sleep`.
    pub(crate) fn update(&mut self, players: &crate::player::PlayerMap) -> bool {
        self.previous_active = self.active;
        self.previous_sleeping = self.sleeping;
        self.active = 0;
        self.sleeping = 0;
        for player in players.values() {
            if player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator {
                continue;
            }
            self.active += 1;
            if player.sleep.is_some() {
                self.sleeping += 1;
            }
        }
        (self.previous_sleeping > 0 || self.sleeping > 0)
            && (self.previous_active != self.active || self.previous_sleeping != self.sleeping)
    }

    pub(crate) fn active(&self) -> i32 {
        self.active
    }

    pub(crate) fn sleeping(&self) -> i32 {
        self.sleeping
    }

    /// `wakeUpAllPlayers` 开头把计数器清零。
    pub(crate) fn clear(&mut self) {
        self.sleeping = 0;
        self.previous_sleeping = 0;
    }
}

/// 一个岛在上一刻末尾交给主控的睡眠计数（官方 `SleepStatus` 的
/// `activePlayers` / `sleepingPlayers` 加上 `isSleepingLongEnough` 的人数）。
/// 主控把它们加起来，在下一刻开头、天气推进之后决定要不要跳早。
///
/// One island's sleep counts handed to the master at the end of the previous
/// tick (`SleepStatus.activePlayers` / `sleepingPlayers` plus the number of
/// `isSleepingLongEnough` players). The master sums them at the start of the
/// next tick, right after the weather step, to decide the morning skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SleepCounts {
    pub(crate) active: i32,
    pub(crate) sleeping: i32,
    pub(crate) deep: i32,
}

impl SleepCounts {
    /// 官方 `ServerLevel.tick`：`areEnoughSleeping(percentage)` 和
    /// `areEnoughDeepSleeping(percentage, players)` 都成立才跳早。
    ///
    /// Official `ServerLevel.tick`: skip only when both
    /// `areEnoughSleeping` and `areEnoughDeepSleeping` hold.
    pub(crate) fn should_skip(self, percentage: i32) -> bool {
        let status = SleepStatus::of_counts(self.active, self.sleeping);
        status.enough_sleeping(percentage) && self.deep >= status.sleepers_needed(percentage)
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.active += other.active;
        self.sleeping += other.sleeping;
        self.deep += other.deep;
    }
}

pub(crate) fn bed_message(bytes: &[u8]) -> Option<Component> {
    let tag = mc_bamboo_protocol::components::cursor::Cursor::new(bytes)
        .nbt_tag()
        .ok()?;
    mc_bamboo_protocol::components::text::checked_component(&tag)
}

/// `Effect::SleepInBed`：方块逻辑把结果交给游戏层。
///
/// `Effect::SleepInBed`: block logic hands its result to the game layer.
pub(crate) fn on_sleep_in_bed(
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    set_spawn: bool,
    problem: Option<BedProblem>,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.sleep.is_some() {
        return;
    }
    let percentage = region
        .global
        .rules
        .int(gamerules::PLAYERS_SLEEPING_PERCENTAGE);
    // (消息, 是不是快捷栏提示)。`BedSleepingProblem` / `sleep.not_possible`
    // 走 `sendOverlayMessage`，`set_spawn` 是普通系统消息。
    let mut messages: Vec<(Component, bool)> = Vec::new();
    // 先检查距离和遮挡，再设重生点，最后判能否睡觉和附近的怪物。
    // Range and obstructions precede setting spawn. Time and monster checks follow it.
    if set_spawn
        && matches!(
            problem,
            None | Some(BedProblem::NotPossibleNow | BedProblem::NotSafe)
        )
    {
        let spawn = RespawnData::of(region.dim, pos, player.yaw, player.pitch);
        let changed = player.respawn != Some(spawn);
        let refused = region
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::PLAYER_SET_SPAWN)
            && crate::plugin::refuses_spawn(
                &mut region.plugins,
                region.global.time.0,
                player,
                spawn,
                mc_bamboo_plugin::abi::SET_SPAWN_BED,
            );
        if !refused {
            if changed {
                messages.push((Component::translate("block.minecraft.set_spawn", []), false));
            }
            let player = region.players.get_mut(&id).expect("玩家还在");
            player.respawn = Some(spawn);
            player.respawn_forced = false;
        }
    }
    if let Some(problem) = problem {
        let custom = if problem == BedProblem::NotPossibleNow {
            let straw = region.chunks.block(pos).is_some_and(|state| {
                mc_bamboo_blocks::BlockState(state).class()
                    == mc_bamboo_data::BlockClass::StrawBedBlock
            });
            mc_bamboo_blocks::timeline::bed_frame(
                region.facts,
                straw,
                || region.global.clock.total_ticks,
                |frame| frame.message.as_deref().and_then(bed_message),
            )
        } else {
            None
        };
        if let Some(text) =
            custom.unwrap_or_else(|| Some(Component::translate(problem.message(), [])))
        {
            messages.push((text, true));
        }
    } else {
        // `LivingEntity.startSleeping`：把玩家挪到床上、换成睡姿。
        let height = {
            let (mut level, ticks) = region.block_level();
            mc_bamboo_blocks::behaviour::building::sleep_height(
                &mc_bamboo_blocks::World::new(&mut level, ticks),
                pos,
            )
            .unwrap_or(BED_SLEEP_HEIGHT)
        };
        let sleep_pos = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + height + 0.125,
            f64::from(pos.z) + 0.5,
        );
        // `ServerPlayer.startSleeping` 的连接层 `teleport`：走正式的
        // `movement::teleport`，它会递增 teleport id 并记下等待客户端确认的位置。
        // 官方把玩家位置先交给 `LivingEntity.setPosToBed`，再在这里发传送包。
        let bed_stat = slept_in_bed_stat(region.chunks.block(pos));
        let player = region.players.get_mut(&id).expect("玩家还在");
        player.sync.sleeping = true;
        player.sleep = Some(Sleeping { pos, counter: 0 });
        player.awake_sleep_counter = 0;
        // `ServerPlayer.startSleeping`：`resetStat(TIME_SINCE_REST)` 清零。
        // `ServerPlayer.startSleeping`: `resetStat(TIME_SINCE_REST)` clears it.
        player
            .item_use_stats
            .reset_custom(custom_stat::TIME_SINCE_REST);
        // `ServerPlayer.startSleepInBed` 成功躺下时 `awardStat(bedBlock.getSleptInBedStatType())`。
        // `ServerPlayer.startSleepInBed` awards `bedBlock.getSleptInBedStatType()` on success.
        player.item_use_stats.award_custom(bed_stat, 1);
        let now = region.tick;
        crate::movement::teleport(
            player,
            &mut region.links,
            &mut region.player_grid,
            now,
            sleep_pos,
        );
        // 睡姿同时发给所有看得到他的人。
        let frames = encode_frames(&SetEntityData {
            entity_id: id.0,
            items: &[
                EntityData::Pose(EntityPose::Sleeping),
                EntityData::SleepingPos(Some(pos)),
            ],
        });
        player.sync.send_to_viewers(&mut region.links, &frames);
        region.links.send_frames(id, &frames);
    }
    if problem.is_none() && percentage > 100 {
        messages.push((Component::translate("sleep.not_possible", []), true));
    }
    for (message, overlay) in &messages {
        crate::chat::send_system_message(region, id, message, *overlay);
    }
    if problem.is_some() {
        return;
    }
    update_sleeping_player_list(region);
    // 成功睡下总会计入统计，只有允许设重生点的床才触发进度。
    // Successful sleep always awards the stat. The criterion also requires canSetSpawn.
    if !set_spawn {
        return;
    }
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:slept_in_bed",
        serde_json::json!({"x": pos.x, "y": pos.y, "z": pos.z}),
    );
}

/// `Effect::RespawnAnchorSetSpawn`：`RespawnAnchorBlock.useWithoutItem` 在重生锚能用的维度里
/// `setRespawnPosition(new RespawnConfig(RespawnData.of(当前维度, pos, 0, 0), false), true)`。
/// 方块侧只在位置变了时发它，所以总要发 `block.minecraft.set_spawn`（普通系统消息）。
/// 在锚上重生、扣充能由玩家重生那边处理。
///
/// `Effect::RespawnAnchorSetSpawn`: the anchor branch of `setRespawnPosition`. Block logic
/// only sends it when the spawn changes, so `block.minecraft.set_spawn` always follows.
pub(crate) fn on_respawn_anchor_set_spawn(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let dim = region.dim;
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let spawn = RespawnData::of(dim, pos, 0.0, 0.0);
    if region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::PLAYER_SET_SPAWN)
        && crate::plugin::refuses_spawn(
            &mut region.plugins,
            region.global.time.0,
            player,
            spawn,
            mc_bamboo_plugin::abi::SET_SPAWN_ANCHOR,
        )
    {
        return;
    }
    player.respawn = Some(spawn);
    player.respawn_forced = false;
    let message = Component::translate("block.minecraft.set_spawn", []);
    crate::chat::send_system_message(region, id, &message, false);
}

/// `ServerLevel.updateSleepingPlayerList`：人数变了才发 `sleep.players_sleeping`。
pub(crate) fn update_sleeping_player_list(region: &mut Region) {
    if region.players.is_empty() {
        return;
    }
    let changed = {
        let status = &mut region.sleep;
        status.update(&region.players)
    };
    if !changed {
        return;
    }
    announce_sleep_status(region);
}

/// `ServerLevel.announceSleepStatus`：多人服（非单人）广播 [`SleepStatus::notice`]。
fn announce_sleep_status(region: &mut Region) {
    let percentage = region
        .global
        .rules
        .int(gamerules::PLAYERS_SLEEPING_PERCENTAGE);
    if percentage > 100 {
        return;
    }
    let content = region.sleep.notice(percentage);
    let ids: Vec<_> = region.players.keys().copied().collect();
    for id in ids {
        crate::chat::send_system_message(region, id, &content, true);
    }
}

/// 官方 `ServerPlayer.doTick` 每刻把 `sleepCounter` 加到 100，并刷新
/// `SleepStatus`。岛在这一刻末尾把计数交给主控；跳早的判断在下一刻开头
/// （`World::advance_world_clock` 的天气之后、时间推进之前）用这份计数做，
/// 和官方 `ServerLevel.tick` 同一刻。
///
/// Official `ServerPlayer.doTick` increments `sleepCounter` and refreshes
/// `SleepStatus` each tick. The island hands the counts to the master at the
/// end of the tick; the master decides the skip at the start of the next tick
/// (after weather, before time), the same point as `ServerLevel.tick`.
pub(crate) fn tick_sleep_counters(region: &mut Region) {
    // `SleepStatus.update` 由 `updateSleepingPlayerList` 在每次名单变化时调用，
    // 这里每刻也重算一次，人数变了才广播。
    update_sleeping_player_list(region);
    let mut sleepers = Vec::new();
    for (&id, player) in &mut region.players {
        if let Some(sleep) = player.sleep.as_mut() {
            sleep.counter = (sleep.counter + 1).min(DEEP_SLEEP_TICKS);
            let bed = sleep.pos;
            sleepers.push((
                id,
                bed,
                BlockPos::containing(player.position()),
                player.health.is_dead_or_dying()
                    || player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator,
            ));
        } else if player.awake_sleep_counter > 0 {
            // `Player.tick`：醒着时计数接着涨，到 110 归零。
            // `Player.tick`: awake, the counter keeps rising and drops to 0 at 110.
            player.awake_sleep_counter += 1;
            if player.awake_sleep_counter >= AWAKE_SLEEP_COUNTER_RESET {
                player.awake_sleep_counter = 0;
            }
        }
    }
    if !sleepers.is_empty() {
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let wakes: Vec<_> = sleepers
            .into_iter()
            .filter_map(|(id, bed, feet, inactive)| {
                if world.bed_denies_sleep(feet) {
                    Some((id, false))
                } else if inactive
                    || mc_bamboo_blocks::behaviour::building::sleep_height(&world, bed).is_none()
                {
                    Some((id, true))
                } else {
                    None
                }
            })
            .collect();
        for (id, forced) in wakes {
            wake(region, id, forced);
            update_sleeping_player_list(region);
        }
    }
}

/// 主控在岛交回、停放之后读它上一刻的睡眠计数（不改状态）。
///
/// The master reads an island's sleep counts after hand-back, without
/// modifying any state.
pub(crate) fn counts_of(region: &Region) -> SleepCounts {
    SleepCounts {
        active: region.sleep.active(),
        sleeping: region.sleep.sleeping(),
        deep: region
            .players
            .values()
            .filter(|player| player.sleep.is_some_and(|s| s.counter >= DEEP_SLEEP_TICKS))
            .count() as i32,
    }
}

/// 岛在这一刻开头看到主控发布的跳早标志后叫醒自己的玩家。
///
/// An island wakes its players at the start of its tick when the master has
/// published the morning-skip flag.
pub(crate) fn wake_from_skip(region: &mut Region) {
    if region.global.sleep_skip {
        wake_all(region);
        update_sleeping_player_list(region);
    }
}

/// `ServerLevel.wakeUpAllPlayers`：清掉 `occupied`、改回站姿、补发位置包。
pub(crate) fn wake_all(region: &mut Region) {
    region.sleep.clear();
    let sleeping: Vec<_> = region
        .players
        .iter()
        .filter_map(|(&id, p)| p.sleep.map(|_| id))
        .collect();
    for id in sleeping {
        wake(region, id, false);
    }
}

/// 单人结束睡眠，只有强制叫醒把睡眠计时清零。
/// End one player's sleep, clearing the sleep timer on a forced wake.
pub(crate) fn wake(region: &mut Region, id: PlayerId, forced: bool) -> bool {
    let Some(bed) = region
        .players
        .get_mut(&id)
        .and_then(|p| begin_wake(p, &mut region.links, forced))
    else {
        return false;
    };
    finish_wake_as(region, id, bed, forced);
    true
}

/// 受伤入口可能只借到了玩家表。立即结束睡姿，再由世界执行床方块和位移。
/// End the sleeping pose during damage resolution, then finish the block and position updates with the world.
pub(crate) fn begin_wake(
    player: &mut crate::player::Player,
    links: &mut crate::links::Links,
    forced: bool,
) -> Option<BlockPos> {
    let bed = player.sleep.take()?.pos;
    let id = player.id;
    let frames = encode_frames(&mc_bamboo_protocol::packet::play::Animate {
        entity_id: id.0,
        action: 0,
    });
    player.sync.send_to_viewers(links, &frames);
    links.send_frames(id, &frames);
    player.awake_sleep_counter = if forced { 0 } else { DEEP_SLEEP_TICKS };
    player.sync.sleeping = false;
    let frames = encode_frames(&SetEntityData {
        entity_id: id.0,
        items: &[
            EntityData::Pose(EntityPose::Standing),
            EntityData::SleepingPos(None),
        ],
    });
    player.sync.send_to_viewers(links, &frames);
    links.send_frames(id, &frames);
    Some(bed)
}

/// 解除床的占用，并同步下床后的站位。
/// Vacate the bed and synchronize the standing position.
pub(crate) fn finish_wake(region: &mut Region, id: PlayerId, bed: BlockPos) {
    finish_wake_as(region, id, bed, true);
}

/// 同 [`finish_wake`]，`forced` 只给下床事件用。
/// Like [`finish_wake`]; `forced` only feeds the bed leave event.
pub(crate) fn finish_wake_as(region: &mut Region, id: PlayerId, bed: BlockPos, forced: bool) {
    let Some(yaw) = region.players.get(&id).map(|p| p.yaw) else {
        return;
    };
    // 世界方块事件（Paper 的 `PlayerBedLeaveEvent`），只通知；没人听时只测一位。
    // The world block event, a notice only; unheard it costs one bit test.
    if region
        .entities
        .hooks
        .watches_block(mc_bamboo_blocks::block_hooks::BED_LEAVE)
    {
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.bed_leave(id.0, bed, forced);
    }
    let spot = leave_bed(region, bed, yaw);
    let player = region.players.get_mut(&id).expect("玩家还在");
    dismount(
        player,
        &mut region.links,
        &mut region.player_grid,
        region.tick,
        spot,
    );
}

/// 把下床站位同步到玩家、连接和空间索引。
/// Apply the bed exit to the player, connection and spatial index.
pub(crate) fn dismount(
    player: &mut crate::player::Player,
    links: &mut crate::links::Links,
    grid: &mut crate::player_grid::PlayerGrid,
    tick: crate::region::RegionTick,
    spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
) {
    let position = spot.map_or(player.position(), |spot| {
        player.yaw = spot.yaw;
        player.pitch = spot.pitch;
        spot.position
    });
    crate::movement::teleport(player, links, grid, tick, position);
}

/// 执行官方离床时的方块更新并查找站位，读档和在线叫醒共用。
/// Apply the bed's leave action and find the standing position on load or while online.
pub(crate) fn leave_bed(
    region: &mut Region,
    bed: BlockPos,
    yaw: f32,
) -> Option<mc_bamboo_blocks::respawn::RespawnSpot> {
    let (spot, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let spot = world.leave_player_bed(bed, yaw);
        (spot, world.into_effects())
    };
    crate::interaction::send_effects(region, None, &effects);
    spot
}

/// 客户端请求离床。
/// A client requests to leave its bed.
pub(crate) fn stop_sleeping(region: &mut Region, id: PlayerId) {
    if wake(region, id, false) {
        update_sleeping_player_list(region);
    }
}

/// 受伤、床消失或传送导致的强制起床。
/// Force a sleeper awake on damage, bed loss or teleportation.
pub(crate) fn force_wake(region: &mut Region, id: PlayerId) {
    if wake(region, id, true) {
        update_sleeping_player_list(region);
    }
}

/// 官方 `ClockTimeMarker.resolveTimeToMoveTo`：`wake_up_from_sleep` 在 0 刻、
/// 周期 24000。字节码是 `total + durationToNext(period, total % period, 0)`，
/// 其中 Java 的 `%` 是截断取余，`durationToNext` 在差 ≤ 0 时加一整个周期，
/// 所以已经在标记上也会跳到下一个周期。
///
/// Official `ClockTimeMarker.resolveTimeToMoveTo` for `wake_up_from_sleep`
/// (tick 0, period 24000). The bytecode is
/// `total + durationToNext(period, total % period, 0)`; Java truncates `%`,
/// and `durationToNext` adds a whole period when the difference is ≤ 0, so
/// being exactly on the marker still advances to the next one.
pub(crate) fn wake_up_ticks(total: i64) -> i64 {
    let rem = total % DAY_PERIOD;
    let duration = -rem;
    let step = if duration > 0 {
        duration
    } else {
        DAY_PERIOD + duration
    };
    total.wrapping_add(step)
}

/// 主控在 `World::advance_world_clock` 里调用：跳到早上、清天气，并打上
/// 这一刻的 `sleep_skip` 标志让每个岛叫醒自己的玩家。
///
/// Called by the master in `World::advance_world_clock`: advance the clock,
/// clear the weather and publish this tick's `sleep_skip` flag so every island
/// wakes its players.
pub(crate) fn skip_night(
    global: &mut crate::global::Global,
    advance_time: bool,
    advance_weather: bool,
) -> bool {
    // `wakeUpAllPlayers` 无条件发生：主控发布这一刻的 `sleep_skip` 标志，
    // 每个岛在自己一刻开头叫醒玩家（见 `wake_from_skip`）。
    global.sleep_skip[mc_bamboo_core::DimId::Overworld] = true;
    // `ServerLevel.resetWeatherCycle`：`advance_weather` 为真且 `isRaining()`，
    // 和 `advance_time` 无关（字节码里是两个独立的条件）。
    if advance_weather && global.state().weather.is_raining() {
        let previous = global.state().weather;
        let weather = &mut global.state_mut().weather;
        weather.rain_time = 0;
        weather.raining = false;
        weather.thunder_time = 0;
        weather.thundering = false;
        crate::plugin::world_events::weather(global, previous);
    }
    // `ServerClockManager.moveToTimeMarker` 只在 `advance_time` 为真时执行；
    // 官方 `ServerLevel.tick` 在同一步之后才 `tickTime`（游戏时间 +1）。
    if !advance_time {
        return false;
    }
    let previous = global.clock().total_ticks;
    // 标记缺失或已经到达时只同步时钟，不清掉小数刻。
    // Missing or current markers still sync the clock but keep its fraction.
    let next = if let Some(set) = global
        .packs
        .data
        .bound
        .registries
        .as_ref()
        .and_then(|world| world.timelines.as_deref())
    {
        let Some((ticks, period)) =
            set.marker("minecraft:overworld", "minecraft:wake_up_from_sleep")
        else {
            return true;
        };
        if mc_bamboo_data::timeline::occurs_at(previous, ticks, period) {
            return true;
        }
        mc_bamboo_data::timeline::resolve_marker(previous, ticks, period)
    } else if previous % DAY_PERIOD == 0 {
        return true;
    } else {
        wake_up_ticks(previous)
    };
    global
        .clock_named_mut("minecraft:overworld")
        .expect("overworld clock")
        .set_total_ticks(next);
    crate::plugin::world_events::time(global, mc_bamboo_core::DimId::Overworld, previous, next);
    true
}

/// `AbstractBedBlock.getSleptInBedStatType` 是 `SLEEP_IN_BED`，`StrawBedBlock` 覆盖成
/// `SLEEP_IN_STRAW_BED`。
///
/// `AbstractBedBlock.getSleptInBedStatType` is `SLEEP_IN_BED`; `StrawBedBlock` overrides it
/// with `SLEEP_IN_STRAW_BED`.
fn slept_in_bed_stat(state: Option<u32>) -> i32 {
    let straw = state.is_some_and(|state| {
        mc_bamboo_blocks::BlockState(state).is_a(mc_bamboo_data::BlockAncestor::StrawBedBlock)
    });
    if straw {
        custom_stat::SLEEP_IN_STRAW_BED
    } else {
        custom_stat::SLEEP_IN_BED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use crate::{inbound::PlayerId, player::Player, region::Region};

    const ID: PlayerId = PlayerId(1);

    fn region_with_player() -> Region {
        let mut region = Region::new(10, 20, false);
        region.global.sky_darken = 11;
        region
            .chunks
            .set_block(BlockPos::new(8, 64, 8), mc_bamboo_data::blocks::RED_BED);
        region.insert_player(Player::new(
            ID,
            Uuid::from_u128(1),
            "Tester".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(8.5, 64.0, 8.5),
        ));
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        region.players.get_mut(&ID).unwrap().motion.mark_loaded();
        region
    }

    #[test]
    fn time_since_rest_counts_awake_ticks_and_stops_while_sleeping() {
        let mut region = region_with_player();
        for _ in 0..5 {
            crate::stats::tick_timers(&mut region);
            tick_sleep_counters(&mut region);
        }
        assert_eq!(region.players[&ID].time_since_rest(), 5);

        // 睡觉的每一刻不再 +1；`startSleeping` 的清零见下一条。
        // Sleeping ticks do not add; the `startSleeping` reset is checked next.
        region.players.get_mut(&ID).unwrap().sleep = Some(Sleeping {
            pos: BlockPos::new(8, 64, 8),
            counter: 0,
        });
        for _ in 0..3 {
            crate::stats::tick_timers(&mut region);
            tick_sleep_counters(&mut region);
        }
        assert_eq!(region.players[&ID].time_since_rest(), 5);
    }

    #[test]
    fn the_sleep_timer_runs_on_from_100_after_waking_and_drops_at_110() {
        let mut region = region_with_player();
        region.players.get_mut(&ID).unwrap().sleep = Some(Sleeping {
            pos: BlockPos::new(8, 64, 8),
            counter: 0,
        });
        for _ in 0..150 {
            tick_sleep_counters(&mut region);
        }
        assert_eq!(region.players[&ID].sleep_timer(), 100);
        // `stopSleepInBed(false, ..)`：点离床和跳夜叫醒都把计数设成 100。
        // `stopSleepInBed(false, ..)`: leaving the bed and the night skip both set 100.
        wake_all(&mut region);
        assert_eq!(region.players[&ID].sleep_timer(), 100);
        for _ in 0..9 {
            tick_sleep_counters(&mut region);
        }
        assert_eq!(region.players[&ID].sleep_timer(), 109);
        tick_sleep_counters(&mut region);
        assert_eq!(region.players[&ID].sleep_timer(), 0);
        tick_sleep_counters(&mut region);
        assert_eq!(region.players[&ID].sleep_timer(), 0);
    }

    #[test]
    fn leaving_one_bed_preserves_other_sleepers_and_the_skip_threshold() {
        let mut region = region_with_player();
        let other = PlayerId(2);
        let first = BlockPos::new(8, 64, 8);
        let second = BlockPos::new(12, 64, 8);
        region
            .chunks
            .set_block(second, mc_bamboo_data::blocks::RED_BED);
        region.insert_player(Player::new(
            other,
            Uuid::from_u128(2),
            "Other".into(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(12.5, 64.0, 8.5),
        ));
        for (id, pos) in [(ID, first), (other, second)] {
            on_sleep_in_bed(&mut region, id, pos, false, None);
            region
                .players
                .get_mut(&id)
                .unwrap()
                .sleep
                .as_mut()
                .unwrap()
                .counter = 100;
        }
        assert!(counts_of(&region).should_skip(100));
        stop_sleeping(&mut region, ID);
        assert_eq!(region.players[&ID].sleep_timer(), 100);
        assert!(region.players[&other].sleep.is_some());
        assert!(!counts_of(&region).should_skip(100));
        assert!(counts_of(&region).should_skip(50));
        region.global.sleep_skip = true;
        wake_from_skip(&mut region);
        assert!(region.players[&other].sleep.is_none());
        assert_eq!(region.players[&other].sleep_timer(), 100);
    }

    #[test]
    fn bed_loss_and_damage_force_waking_but_sunrise_keeps_the_timer() {
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
        let bed = BlockPos::new(8, 64, 8);
        for cause in ["broken", "hurt", "sunrise"] {
            let mut region = region_with_player();
            on_sleep_in_bed(&mut region, ID, bed, false, None);
            match cause {
                "hurt" => {
                    let hit = DamageSource::environment(DamageKind::Generic);
                    assert!(!crate::player_hurt::hurt_player(
                        &mut region,
                        ID,
                        hit,
                        0.0,
                        &mut None
                    ));
                    assert!(region.players[&ID].sleep.is_some());
                    assert!(crate::player_hurt::hurt_player(
                        &mut region,
                        ID,
                        hit,
                        1.0,
                        &mut None
                    ));
                }
                "broken" => {
                    region.chunks.set_block(bed, mc_bamboo_data::blocks::STONE);
                    tick_sleep_counters(&mut region);
                }
                _ => {
                    region.global.sky_darken = 0;
                    tick_sleep_counters(&mut region);
                }
            }
            assert!(region.players[&ID].sleep.is_none(), "{cause}");
            assert_eq!(
                region.players[&ID].sleep_timer(),
                if cause == "sunrise" { 100 } else { 0 }
            );
        }
    }

    #[test]
    fn only_hits_that_enter_living_damage_wake_the_player() {
        use crate::{gamerules::Stored, world_state::Difficulty};
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};

        let mut region = region_with_player();
        let bed = BlockPos::new(8, 64, 8);
        on_sleep_in_bed(&mut region, ID, bed, false, None);
        let sleeping = region.players[&ID].position();
        region.global.difficulty = Difficulty::Peaceful;
        let rules = std::sync::Arc::make_mut(&mut region.global.rules);
        rules.set_saved(gamerules::PVP, Stored::Bool(false));
        rules.set_saved(gamerules::FIRE_DAMAGE, Stored::Bool(false));
        for source in [
            DamageSource::environment(DamageKind::InFire),
            DamageSource::environment(DamageKind::Explosion),
            DamageSource::player(ID.0, sleeping, false),
        ] {
            assert!(!crate::player_hurt::hurt_player(
                &mut region,
                ID,
                source,
                1.0,
                &mut None
            ));
            assert!(region.players[&ID].sleep.is_some());
            assert_eq!(region.players[&ID].position(), sleeping);
        }

        // 受伤冷却在 stopSleeping 之后判，这一下不扣血也会下床。
        // Hurt cooldown is checked after stopSleeping, so this hit wakes without taking health.
        let player = region.players.get_mut(&ID).unwrap();
        player.health.damage_cooldown = 20;
        player.health.last_hurt = 2.0;
        let source = DamageSource::environment(DamageKind::Generic);
        assert!(!crate::player_hurt::hurt_player(
            &mut region,
            ID,
            source,
            1.0,
            &mut None
        ));
        assert!(region.players[&ID].sleep.is_none());
        assert_eq!(region.players[&ID].health.health, 20.0);
    }

    #[test]
    fn lethal_hit_drops_inventory_and_experience_at_the_bed_exit() {
        use mc_bamboo_blocks::{
            BlockState, Effect, World,
            entity::{
                KindPublic,
                mob::{DamageKind, DamageSource},
            },
            state::{BED_PART, BedPart, OCCUPIED},
        };
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        let bed = BlockPos::new(63, 64, 8);
        let exit = Vec3::new(64.5, 64.0, 8.5);
        for driver in ["direct", "precise", "parallel"] {
            let mut region = region_with_player();
            for x in 61..=65 {
                for z in 6..=10 {
                    region
                        .chunks
                        .set_block(BlockPos::new(x, 63, z), blocks::STONE);
                }
            }
            let state = BlockState(blocks::RED_BED).with(OCCUPIED, true);
            region
                .chunks
                .set_block(bed, state.with(BED_PART, BedPart::Head).0);
            region.chunks.set_block(
                BlockPos::new(63, 64, 9),
                state.with(BED_PART, BedPart::Foot).0,
            );
            on_sleep_in_bed(&mut region, ID, bed, false, None);
            let player = region.players.get_mut(&ID).unwrap();
            assert_eq!(player.position(), Vec3::new(63.5, 64.6875, 8.5));
            player.inventory.slots[36] = ItemStack::new(items::STONE, 1);
            player.experience.level = 1;
            let source = DamageSource::environment(DamageKind::Generic);
            match driver {
                "direct" => assert!(crate::player_hurt::hurt_player(
                    &mut region,
                    ID,
                    source,
                    200.0,
                    &mut None
                )),
                "precise" => {
                    let (mut level, ticks) = region.entity_level();
                    assert!(
                        World::new(&mut level, ticks)
                            .hurt_player_from_mob(ID.0, source, 200.0, None)
                    );
                }
                _ => crate::interaction::send_effects(
                    &mut region,
                    None,
                    &[Effect::HurtPlayer {
                        target: ID.0,
                        source,
                        amount: 200.0,
                    }],
                ),
            }
            let player = &region.players[&ID];
            assert!(player.dead && player.sleep.is_none(), "{driver}");
            assert_eq!(
                player.last_death_location,
                Some((region.dim, BlockPos::new(64, 64, 8))),
                "{driver}"
            );
            assert_eq!(player.position(), exit, "{driver}");
            assert_eq!(
                region
                    .player_grid
                    .near(exit.x, exit.z, 0.0)
                    .collect::<Vec<_>>(),
                [ID],
                "{driver}"
            );
            assert!(
                !BlockState(region.chunks.block(bed).unwrap()).get(OCCUPIED),
                "{driver}"
            );
            let mut stacks = Vec::new();
            let mut experience = 0;
            for entity in region.entities.iter_public() {
                match &entity.kind {
                    KindPublic::Item { stack, .. } => stacks.push((stack.clone(), entity.position)),
                    KindPublic::ExperienceOrb { value } => {
                        assert_eq!(entity.position, exit, "{driver}");
                        experience += value;
                    }
                    _ => {}
                }
            }
            // `getEyeY` 将站姿眼高从 float 扩成 double，再减去 0.3F。
            // The standing eye height is widened before subtracting 0.3F.
            assert_eq!(
                stacks,
                [(
                    ItemStack::new(items::STONE, 1),
                    Vec3::new(64.5, 65.31999999284744, 8.5)
                )],
                "{driver}"
            );
            assert_eq!(experience, 7, "{driver}");
        }
    }

    #[test]
    fn starting_to_sleep_clears_time_since_rest() {
        let mut region = region_with_player();
        for _ in 0..7 {
            crate::stats::tick_timers(&mut region);
            tick_sleep_counters(&mut region);
        }
        assert_eq!(region.players[&ID].time_since_rest(), 7);
        on_sleep_in_bed(&mut region, ID, BlockPos::new(8, 64, 8), false, None);
        assert!(region.players[&ID].sleep.is_some());
        assert_eq!(region.players[&ID].time_since_rest(), 0);
        // `startSleepInBed` 成功同时 `awardStat(getSleptInBedStatType())`。
        // A successful `startSleepInBed` also awards `getSleptInBedStatType()`.
        assert_eq!(
            region.players[&ID]
                .item_use_stats
                .custom(custom_stat::SLEEP_IN_BED),
            1
        );
    }

    #[test]
    fn straw_beds_award_their_own_sleep_stat() {
        assert_eq!(
            slept_in_bed_stat(Some(mc_bamboo_data::blocks::STRAW_BED)),
            custom_stat::SLEEP_IN_STRAW_BED
        );
        assert_eq!(
            slept_in_bed_stat(Some(mc_bamboo_data::blocks::RED_BED)),
            custom_stat::SLEEP_IN_BED
        );
    }
}
