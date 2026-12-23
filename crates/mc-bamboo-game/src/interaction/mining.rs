//! 生存模式挖方块的进度，官方 `ServerPlayerGameMode` 里破坏方块的那一半。
//!
//! 一个玩家一份状态 [`Mining`]，`tick_mining` 每 tick 推进一次。开始挖、换方向、停下和放弃
//! 这四种动作都走 [`handle_block_break_action`]，和官方同名。
//!
//! 生存和冒险模式挖掉方块后走 [`crate::block_drops`]（`Block.dropResources`）。
//! 挖掘和工具右键的耐久在 [`durability`] 里扣，经验、统计还没有。
//!
//! Survival and adventure breaks call [`crate::block_drops`] (`Block.dropResources`).
//! Mining and tool durability live in [`durability`]; experience and statistics are absent.
use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{
    Actor, BlockState, InteractionResult, Level,
    mining::{self as block_mining, Miner},
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::{
    BlockDestruction, BlockUpdate, GameMode, LevelEvent, PlayerActionKind,
};
use tracing::{debug, warn};

use super::{
    REACH_BUFFER, actor_of, adventure, rules, send_current_block, send_effects, send_level_event,
    within_block_interaction_range,
};
use crate::{
    durability, inbound::PlayerId, links::encode_frames, player_attributes::MiningInputs,
    region::Region,
};

/// `LevelEvent.PARTICLES_DESTROY_PROGRESS`：挖到一半的裂纹和声音。
const DESTROY_PROGRESS_EVENT: i32 = 2019;
/// `LevelEvent.PARTICLES_AND_SOUND_DESTROY_PROGRESS`：每四刻响一次。
const DESTROY_PROGRESS_SOUND_EVENT: i32 = 2020;
/// `ServerLevel.destroyBlockProgress` 发包的距离，比较的是平方。
const DESTROY_PROGRESS_RADIUS_SQR: f64 = 1024.0;

/// 官方 `ServerPlayerGameMode` 里和挖掘有关的字段，默认值和官方一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mining {
    /// `isDestroyingBlock`。
    is_destroying: bool,
    /// `destroyProgressStart`：开始挖那一刻的 `gameTicks`。
    progress_start: i64,
    /// `destroyPos = BlockPos.ZERO`。
    pos: BlockPos,
    /// `destroyDirection = Direction.DOWN`。
    direction: Direction,
    /// `hasDelayedDestroy`。
    has_delayed: bool,
    /// `delayedDestroyPos = BlockPos.ZERO`。
    delayed_pos: BlockPos,
    /// `delayedTickStart`。停下但没挖穿时记的是 `destroyProgressStart`，不是当前刻。
    delayed_start: i64,
    /// `lastSentState = -1`。
    last_sent: i32,
    /// `gameTicks`：这个玩家自己的刻数，从进服开始数。
    ticks: i64,
}

impl Default for Mining {
    fn default() -> Self {
        Self {
            is_destroying: false,
            progress_start: 0,
            pos: BlockPos::new(0, 0, 0),
            direction: Direction::Down,
            has_delayed: false,
            delayed_pos: BlockPos::new(0, 0, 0),
            delayed_start: 0,
            last_sent: -1,
            ticks: 0,
        }
    }
}

impl Mining {
    /// 有一格停手时还没挖够，要过几刻才碎（`hasDelayedDestroy`）。
    ///
    /// A block let go too early breaks some ticks later (`hasDelayedDestroy`).
    pub(crate) fn breaks_later(&self) -> bool {
        self.has_delayed
    }
}

/// 处理动作时要用到的玩家状态，先拷一份，好让世界的可变借用不受玩家表限制。
#[derive(Debug, Clone, Copy)]
struct Snapshot {
    id: PlayerId,
    /// `player.getId()`：裂纹包里的实体 ID。
    entity_id: i32,
    game_mode: GameMode,
    actor: Actor,
    eye_height: f64,
    on_ground: bool,
    mining: Mining,
    /// `getDestroySpeed` 的属性值 / 状态效果输入，从玩家属性表和效果表读出。
    mining_inputs: MiningInputs,
}

fn snapshot(region: &Region, id: PlayerId) -> Option<Snapshot> {
    let player = region.players.get(&id)?;
    Some(Snapshot {
        id,
        entity_id: player.id.0,
        game_mode: player.game_mode,
        actor: actor_of(player, id),
        eye_height: player.eye_height(),
        on_ground: player.on_ground,
        mining: player.mining,
        mining_inputs: crate::player_attributes::mining_inputs(player),
    })
}

fn store(region: &mut Region, snapshot: Snapshot) {
    if let Some(player) = region.players.get_mut(&snapshot.id) {
        player.mining = snapshot.mining;
    }
}

/// 这一格现在的方块，世界外是 `void_air`。
fn block_state(region: &Region, pos: BlockPos) -> BlockState {
    BlockState(region.chunks.block(pos).unwrap_or(blocks::VOID_AIR))
}

/// `player.getDestroySpeed(state)` 要读的几样东西：工具 / 物理位置，加上快照里
/// 已经从玩家属性表 / 效果表算好的属性值和状态效果。
fn miner_of(level: &dyn Level, snapshot: &Snapshot) -> Miner {
    let inputs = snapshot.mining_inputs;
    Miner {
        main_hand: snapshot.actor.main_hand,
        on_ground: snapshot.on_ground,
        eye_in_water: block_mining::is_eye_in_water(level, snapshot.actor.eye_position()),
        mining_efficiency: inputs.mining_efficiency,
        block_break_speed: inputs.block_break_speed,
        submerged_mining_speed: inputs.submerged_mining_speed,
        has_dig_speed: inputs.has_dig_speed,
        dig_speed_amplification: inputs.dig_speed_amplification,
        mining_fatigue: inputs.mining_fatigue,
    }
}

/// 逐刻读取正式挖掘路径的工具、落地、浸水和效果输入。
/// Sample the mining path's tool, grounding, submersion and effect inputs each tick.
#[cfg(feature = "oracle-samples")]
pub(crate) fn speed_for_oracle(region: &mut Region, id: PlayerId, pos: BlockPos) -> Option<f32> {
    let snapshot = snapshot(region, id)?;
    let state = block_state(region, pos);
    let (level, _) = region.block_level();
    Some(block_mining::destroy_speed(
        state.0,
        miner_of(&level, &snapshot),
    ))
}

/// 官方在 `incrementDestroyProgress` 里把进度换成裂纹阶段：`(int)(progress * 10.0F)`。
fn crack_state(progress: f32) -> i32 {
    (progress * 10.0) as i32
}

/// `Player.blockActionRestricted`。
///
/// 只有冒险和旁观两种模式受限（`GameType.isBlockPlacingRestricted`）：旁观一律拦，
/// 冒险看主手的 `can_break` 组件，空手或者没有能匹配这一格的谓词就拦。
/// 没有权限系统，官方的 `mayBuild()` 就是 `actor.may_build`。
fn block_action_restricted(region: &Region, snapshot: &Snapshot, pos: BlockPos) -> bool {
    if !matches!(
        snapshot.game_mode,
        GameMode::Adventure | GameMode::Spectator
    ) {
        return false;
    }
    if snapshot.game_mode == GameMode::Spectator {
        return true;
    }
    if snapshot.actor.may_build {
        return false;
    }
    let Some(player) = region.players.get(&snapshot.id) else {
        return true;
    };
    let held = player.inventory.held(Hand::Main);
    held.is_empty() || !adventure::can_break(region, pos, held)
}

/// `ServerPlayerGameMode.handleBlockBreakAction`。四个破坏动作都从这里过。
pub(crate) fn handle_block_break_action(
    region: &mut Region,
    id: PlayerId,
    action: PlayerActionKind,
    pos: BlockPos,
    face: Direction,
) {
    let Some(mut snapshot) = snapshot(region, id) else {
        return;
    };
    if !within_block_interaction_range(
        snapshot.actor.position,
        snapshot.eye_height,
        snapshot.actor.block_interaction_range,
        pos,
        REACH_BUFFER,
    ) {
        if action == PlayerActionKind::AbortDestroyBlock && snapshot.mining.is_destroying {
            abort_destroy_block(region, &mut snapshot, pos);
        }
        debug!(player = id.0, ?pos, "too far to break the block");
        store(region, snapshot);
        return;
    }
    if pos.y > region.chunks.height().max_y() {
        // 官方直接发 `new ClientboundBlockUpdatePacket(pos, getBlockState(pos))`，
        // 世界外读出来是 `void_air`；世界外的格子 `send_current_block` 会跳过，所以这里直接发。
        region.links.send(
            id,
            &BlockUpdate {
                pos,
                state: blocks::VOID_AIR as i32,
            },
        );
        debug!(player = id.0, ?pos, "too high to break the block");
        return;
    }

    if action != PlayerActionKind::AbortDestroyBlock
        && region
            .players
            .get(&id)
            .is_some_and(|player| crate::plugin::ghosts::covers(player, region.dim, pos))
    {
        send_current_block(region, id, pos);
    }
    match action {
        PlayerActionKind::StartDestroyBlock => {
            start_destroy_block(region, &mut snapshot, pos, face)
        }
        PlayerActionKind::ChangeDestroyDirection => snapshot.mining.direction = face,
        PlayerActionKind::StopDestroyBlock => stop_destroy_block(region, &mut snapshot, pos),
        PlayerActionKind::AbortDestroyBlock => abort_destroy_block(region, &mut snapshot, pos),
        _ => {}
    }
    store(region, snapshot);
}

/// `START_DESTROY_BLOCK`。创造模式一下挖穿，别的模式从此开始攒进度。
fn start_destroy_block(
    region: &mut Region,
    snapshot: &mut Snapshot,
    pos: BlockPos,
    face: Direction,
) {
    // 官方 `handleBlockBreakAction`：先查出生点保护（只发提示，不回发方块），
    // 再查 `level.mayInteract(player, pos)`，后者这时只剩世界边界一项。
    //
    // Official `handleBlockBreakAction`: spawn protection first (a message and no
    // block update), then `level.mayInteract(player, pos)`, where only the world
    // border is left to check.
    if crate::spawn_protection::protects(region, snapshot.id, pos) {
        crate::spawn_protection::send_message(region, snapshot.id, pos);
        debug!(player = snapshot.id.0, ?pos, "spawn protection");
        return;
    }
    if !region.global.world_border.is_within_bounds_pos(pos) {
        send_current_block(region, snapshot.id, pos);
        debug!(player = snapshot.id.0, ?pos, "outside the world border");
        return;
    }
    // `abilities.instabuild`：只有创造模式。
    if snapshot.game_mode == GameMode::Creative {
        destroy_and_ack(region, snapshot, pos);
        return;
    }
    if block_action_restricted(region, snapshot, pos) {
        send_current_block(region, snapshot.id, pos);
        debug!(player = snapshot.id.0, ?pos, "block action restricted");
        return;
    }

    snapshot.mining.progress_start = snapshot.mining.ticks;
    // 官方先去 `attack`，再按攻击前的状态算这一下的进度；龙蛋会当场传送走，但这里用的还是旧状态。
    let (state, mut progress) = attack_and_progress(region, snapshot, pos);
    // 世界方块事件（Paper 的 `BlockDamageEvent`）：拒绝时不开始挖，把这一格发回去；
    // 监听方可以改成当场挖掉或不挖掉。没人听时只测一位。
    //
    // The world block event: a veto starts nothing and resends the cell; listeners may force
    // or suppress the instant break. Unheard it costs one bit test.
    if !state.is_air()
        && region
            .entities
            .hooks
            .watches_block(mc_bamboo_blocks::block_hooks::DAMAGE)
    {
        let mut insta_break = i32::from(progress >= 1.0);
        let item = region
            .players
            .get(&snapshot.id)
            .map_or(0, |player| player.inventory.held(Hand::Main).item);
        let current = block_state(region, pos);
        let refused = {
            let (mut level, ticks) = region.block_level();
            let world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.vetoes_damage(snapshot.id.0, pos, current, face, item, &mut insta_break)
        };
        if refused {
            send_current_block(region, snapshot.id, pos);
            return;
        }
        // Paper 把 `instaBreak` 写成进度 2；改成不当场挖掉时压到 1 以下。
        // Paper writes `instaBreak` as progress 2; turning it off keeps progress below 1.
        progress = if insta_break != 0 {
            2.0
        } else {
            progress.min(0.999_999_9)
        };
    }
    if !state.is_air() && progress >= 1.0 {
        destroy_and_ack(region, snapshot, pos);
        return;
    }
    if snapshot.mining.is_destroying {
        // 上一格还没挖完，客户端以为一下就挖穿了：把上一格发回去。
        send_current_block(region, snapshot.id, snapshot.mining.pos);
    }
    snapshot.mining.is_destroying = true;
    snapshot.mining.pos = pos;
    snapshot.mining.direction = face;
    let crack = crack_state(progress);
    send_destroy_progress(region, snapshot.entity_id, pos, crack);
    snapshot.mining.last_sent = crack;
}

/// `START_DESTROY_BLOCK` 里对方块的那一下：`EnchantmentHelper.onHitBlock`（没有附魔，跳过）、
/// `state.attack`，再算这一下的进度。返回攻击前的状态和进度。
fn attack_and_progress(
    region: &mut Region,
    snapshot: &Snapshot,
    pos: BlockPos,
) -> (BlockState, f32) {
    let mut attacked = None;
    let (state, progress) = {
        let (mut level, ticks) = region.block_level();
        let state = level.block_state(pos);
        if state.is_air() {
            (state, 1.0)
        } else {
            attacked = Some(mc_bamboo_blocks::attack(
                &mut level,
                ticks,
                &snapshot.actor,
                pos,
            ));
            (
                state,
                block_mining::destroy_progress(state.0, miner_of(&level, snapshot)),
            )
        }
    };
    if let Some(outcome) = attacked {
        send_effects(region, Some(snapshot.id), &outcome.effects);
        // `NoteBlock.attack`：服务端 `playNote` 之后 `awardStat(Stats.PLAY_NOTEBLOCK)`。
        // `NoteBlock.attack`: `awardStat(Stats.PLAY_NOTEBLOCK)` after the server `playNote`.
        if state.is_a(mc_bamboo_data::BlockAncestor::NoteBlock) {
            crate::item_use_stats::award_custom(
                region,
                snapshot.id,
                mc_bamboo_data::registries::custom_stat::PLAY_NOTEBLOCK,
                1,
            );
        }
    }
    (state, progress)
}

/// `STOP_DESTROY_BLOCK`。挖够了就真挖掉，不够就转成延迟破坏。
fn stop_destroy_block(region: &mut Region, snapshot: &mut Snapshot, pos: BlockPos) {
    if pos != snapshot.mining.pos {
        return;
    }
    let ticks_spent = snapshot.mining.ticks - snapshot.mining.progress_start;
    let progress = {
        let (level, _) = region.block_level();
        let state = level.block_state(pos);
        if state.is_air() {
            return;
        }
        block_mining::destroy_progress(state.0, miner_of(&level, snapshot))
            * (ticks_spent + 1) as f32
    };
    if progress >= 0.7 {
        snapshot.mining.is_destroying = false;
        send_destroy_progress(region, snapshot.entity_id, pos, -1);
        destroy_and_ack(region, snapshot, pos);
        return;
    }
    if !snapshot.mining.has_delayed {
        snapshot.mining.is_destroying = false;
        snapshot.mining.has_delayed = true;
        snapshot.mining.delayed_pos = pos;
        // 官方记的是开始挖的那一刻，不是现在。
        // Vanilla records the tick digging began, not the current one.
        snapshot.mining.delayed_start = snapshot.mining.progress_start;
    }
}

/// `abortDestroyBlock`。挖到一半放弃了，把两格的裂纹都清掉。
fn abort_destroy_block(region: &mut Region, snapshot: &mut Snapshot, pos: BlockPos) {
    snapshot.mining.is_destroying = false;
    if snapshot.mining.pos != pos {
        warn!(
            player = snapshot.id.0,
            destroying = ?snapshot.mining.pos,
            ?pos,
            "mismatch in destroy block pos"
        );
        send_destroy_progress(region, snapshot.entity_id, snapshot.mining.pos, -1);
    }
    send_destroy_progress(region, snapshot.entity_id, pos, -1);
    // 世界方块事件（Paper 的 `BlockDamageAbortEvent`），只通知。没人听时只测一位。
    // The world block event, a notice only. Unheard it costs one bit test.
    if region
        .entities
        .hooks
        .watches_block(mc_bamboo_blocks::block_hooks::DAMAGE_ABORT)
    {
        let item = region
            .players
            .get(&snapshot.id)
            .map_or(0, |player| player.inventory.held(Hand::Main).item);
        let state = block_state(region, pos);
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.note_damage_abort(snapshot.id.0, pos, state, item);
    }
}

/// `destroyAndAck`：挖掉；没挖掉就把这一格现在的状态发回去，客户端的预测靠它回滚。
fn destroy_and_ack(region: &mut Region, snapshot: &Snapshot, pos: BlockPos) {
    if !destroy_block(region, snapshot, pos) {
        send_current_block(region, snapshot.id, pos);
    }
}

/// `ServerPlayerGameMode.destroyBlock` 的后半段。返回官方那个 `boolean`。
///
/// 挖成功时方块逻辑会留下破坏粒子；挖不动时什么也没发生，调用方负责回包。
fn destroy_block(region: &mut Region, snapshot: &Snapshot, pos: BlockPos) -> bool {
    // `ServerPlayerGameMode.destroyBlock` 最先调用 `ItemStack.canDestroyBlock`。
    // 调试棒在这里改属性，并且恒返回 false，空气也一样。
    //
    // `ServerPlayerGameMode.destroyBlock` calls `ItemStack.canDestroyBlock` first.
    // A debug stick changes a property here and always returns false, including on air.
    if crate::debug_stick::on_left_click(region, snapshot.id, &snapshot.actor, pos) {
        return false;
    }
    // `ItemStack.canDestroyBlock`：只有带 `tool` 组件又明确不许在创造模式挖的物品才拦，
    // 而且只拦创造模式。
    if snapshot.game_mode == GameMode::Creative
        && let Some(player) = region.players.get(&snapshot.id)
        && !rules::can_destroy(player.inventory.held(Hand::Main))
    {
        return false;
    }
    // 官方在 `destroyBlock` 里又查一遍，中途切到冒险模式时 STOP 也会被拒。
    if block_action_restricted(region, snapshot, pos) {
        return false;
    }
    // 世界下面读到的是 `void_air`。破坏空气世界不变；官方还会发一个客户端不看的 2001，
    // 这里和原来的创造模式路径一样省掉。
    let broken = block_state(region, pos);
    if broken.is_air() {
        return true;
    }
    // 官方 `destroyBlock` 在 `removeBlock` 之前先取方块实体，掉落求值时还在。
    // Vanilla `destroyBlock` takes the block entity before `removeBlock`; the
    // loot table still sees it.
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::BLOCK_BREAK) != 0
        && crate::plugin::breaking(region, snapshot.id, pos, broken)
    {
        return false;
    }
    let block_entity = crate::block_drops::collect_from_region(region, pos);
    // 主手物品：`playerWillDestroy`（饰纹陶罐）、掉落和 `spawnAfterBreak`
    // （`processBlockExperience`、虫蚀方块）都读它上面的附魔。
    // The main-hand item: `playerWillDestroy` (decorated pot), the drops and
    // `spawnAfterBreak` (`processBlockExperience`, infested blocks) read its enchantments.
    let tool = region
        .players
        .get(&snapshot.id)
        .map(|player| player.inventory.held(Hand::Main).clone())
        .unwrap_or_else(mc_bamboo_protocol::item::ItemStack::empty);
    let tool_used = has_tool_component(&tool);
    let tool_item = tool.item;
    // `destroyBlock` 在 `mineBlock` 扣耐久之前拷一份主手物品交给 `playerDestroy`：掉落和
    // `spawnAfterBreak` 看的是这一份，最后一下把工具用坏了也还带着附魔。
    // `destroyBlock` copies the main-hand item before `mineBlock` damages it and hands the
    // copy to `playerDestroy`: the drops and `spawnAfterBreak` see that copy, enchantments
    // included even when the last use breaks the tool.
    let drop_tool = tool.clone();
    // `BeehiveBlock.playerDestroy` 的 `BEE_NEST_DESTROYED` 拿的是扣耐久之前的工具拷贝。
    // `BEE_NEST_DESTROYED` in `BeehiveBlock.playerDestroy` gets the tool copied before damage.
    let hive_tool = (broken.is(mc_bamboo_data::blocks::BEEHIVE)
        || broken.is(mc_bamboo_data::blocks::BEE_NEST))
    .then(|| tool.clone());
    // 官方 `playerDestroy` 拿到的是被拆下来的那个方块实体：破坏之后世界里已经没有它，先留一份。
    // Vanilla `playerDestroy` gets the block entity that was just removed; it is gone from
    // the world after the destroy, so keep a copy.
    let removed_hive = region
        .block_entities
        .get::<mc_bamboo_blocks::behaviour::machines::beehive_entity::BeehiveEntity>(pos)
        .cloned();
    // `ShulkerBoxBlock.playerWillDestroy`：不是创造模式（`preventsBlockDrops`）时
    // `unpackLootTable(player)`，还带着表就给这名玩家报 `PLAYER_GENERATES_CONTAINER_LOOT`。
    // 方块层挖的时候就解包了，表名先在这里记下，挖成功了再报。
    // `ShulkerBoxBlock.playerWillDestroy`: outside creative (`preventsBlockDrops`) it calls
    // `unpackLootTable(player)`, which credits `PLAYER_GENERATES_CONTAINER_LOOT` while a
    // table is pending. The block layer unpacks during the destroy, so note the table here
    // and report it once the destroy succeeds.
    let shulker_loot = (!snapshot.actor.prevents_block_drops
        && broken.is_a(mc_bamboo_data::BlockAncestor::ShulkerBoxBlock))
    .then(|| {
        region
            .containers
            .get(&pos)
            .and_then(|entry| entry.loot_table.clone())
    })
    .flatten();
    // `GameMasterBlock` 的权限检查在这里面。没有 `canUseGameMasterBlocks` 时挖不动。
    let outcome = durability::run(region, snapshot.id, Hand::Main, |region| {
        let (mut level, ticks) = region.block_level();
        level.set_break_tool(tool);
        mc_bamboo_blocks::destroy_block(&mut level, ticks, &snapshot.actor, pos)
    });
    send_effects(region, Some(snapshot.id), &outcome.effects);
    if outcome.result != InteractionResult::Success {
        return false;
    }
    if let Some(table) = shulker_loot {
        crate::container_loot::record_generated(region, snapshot.id, table);
    }
    // `ItemStack.mineBlock`：`Item.mineBlock` 对带 `TOOL` 组件的物品返回 `true`，于是记
    // `ITEM_USED`；它在 `preventsBlockDrops` 之后、`playerDestroy` 之前。
    // `ItemStack.mineBlock`: `Item.mineBlock` returns `true` for a stack with the `TOOL`
    // component, which awards `ITEM_USED`; it runs after `preventsBlockDrops` and before
    // `playerDestroy`.
    if tool_used && !matches!(snapshot.game_mode, GameMode::Creative | GameMode::Spectator) {
        crate::item_use_stats::award(region, snapshot.id, tool_item);
    }
    // `preventsBlockDrops` 只挡创造和旁观。工具不对时 `playerDestroy` 不调用，战利品也不取数。
    // `preventsBlockDrops` covers creative and spectator. The wrong tool skips `playerDestroy`
    // and does not draw loot.
    if !matches!(snapshot.game_mode, GameMode::Creative | GameMode::Spectator)
        && block_mining::is_correct_for_drops(broken.0, snapshot.actor.main_hand)
    {
        // `Block.playerDestroy`：先 `awardStat(Stats.BLOCK_MINED.get(this))`，再
        // `causeFoodExhaustion(0.005f)`，最后掉落。覆盖它的蜂巢、高草、冰和海龟蛋都先调 super。
        //
        // `Block.playerDestroy`: `awardStat(Stats.BLOCK_MINED.get(this))`, then
        // `causeFoodExhaustion(0.005f)`, then the drops. The hive, tall plant, ice and turtle
        // egg overrides all call super first.
        if let Some(block) = mc_bamboo_data::block_id_of_state(broken.0) {
            crate::item_use_stats::award_stat(
                region,
                snapshot.id,
                crate::stats::Stat::new(crate::stats::StatKind::Mined, block as i32),
                1,
            );
        }
        crate::player_exhaustion::add_in(region, snapshot.id, crate::player_exhaustion::MINE);
        // 掉落用 `playerWillDestroy` 返回的状态：被打碎的饰纹陶罐这时已经是裂开的。
        // The drops use the state `playerWillDestroy` returned: a shattered decorated pot is
        // cracked by now.
        crate::block_drops::drop_broken_block(
            region,
            crate::block_drops::will_destroy_state(broken, &drop_tool),
            pos,
            snapshot.id,
            &drop_tool,
            block_entity,
        );
        // `Block.playerDestroy` 里方块自己的那一步，官方在战利品之后调。
        // 海龟蛋靠这一步放回少一枚的方块，并留下碎蛋声和 2001 事件。
        // The block's own step of `Block.playerDestroy`; vanilla runs it after the loot.
        // Turtle eggs use it to put one egg fewer back, leaving a break sound and a 2001 event.
        let silk = crate::block_drops::prevents_bee_spawns_when_mining(region, snapshot.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        mc_bamboo_blocks::player_destroy(&mut world, pos, broken);
        // `BeehiveBlock.playerDestroy`: 主手工具没有 `prevents_bee_spawns_when_mining`
        // 时放出巢里的蜂并激怒附近的蜂。战利品表已经处理了精准采集的掉落。
        let is_hive = broken.is(mc_bamboo_data::blocks::BEEHIVE)
            || broken.is(mc_bamboo_data::blocks::BEE_NEST);
        let mut removed_hive = removed_hive;
        if is_hive && !silk {
            // 官方 `playerDestroy`：先 `emptyAllLivingFromHive(挖巢玩家, ...)`，
            // 再 `angerNearbyBees`（后者只对无目标的蜂按世界随机源另抽玩家）。
            let player = {
                let mut found = None;
                world.level().for_each_player(&mut |view| {
                    if view.uuid == Some(snapshot.actor.uuid) {
                        found = Some(*view);
                    }
                });
                found
            };
            if let Some(hive) = removed_hive.as_mut() {
                hive.release_all(
                    &mut world,
                    broken,
                    mc_bamboo_blocks::behaviour::machines::beehive_entity::ReleaseStatus::Emergency,
                    player,
                );
            }
            mc_bamboo_blocks::behaviour::machines::beehive_entity::anger_nearby_bees(
                &mut world, pos,
            );
        }
        let effects = world.into_effects();
        send_effects(region, Some(snapshot.id), &effects);
        // 然后 `BEE_NEST_DESTROYED.trigger(player, state, 工具, getOccupantCount())`。
        // Then `BEE_NEST_DESTROYED.trigger(player, state, tool, getOccupantCount())`.
        if let Some(tool) = hive_tool {
            let block = mc_bamboo_data::block_of_state(broken.0).map_or("", |block| block.name);
            crate::advancement_triggers::record(
                region,
                snapshot.id,
                "minecraft:bee_nest_destroyed",
                serde_json::json!({
                    "block": block,
                    "item": crate::advancement_triggers::item_stack_json(&tool),
                    "num_bees_inside": removed_hive.as_ref().map_or(0, |hive| hive.occupant_count()),
                }),
            );
        }
    }
    true
}

/// `ServerPlayerGameMode.tick` 的第一部分，每个玩家每 tick 一次。
pub(crate) fn tick_mining(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        let Some(mut snapshot) = snapshot(region, id) else {
            continue;
        };
        region.links.act_for(id);
        snapshot.mining.ticks += 1;
        region.blamed(Cause::Player, Some(id), |region| {
            // 延迟破坏优先：官方在 `hasDelayedDestroy` 为真时不再跑普通的挖掘。
            if snapshot.mining.has_delayed {
                tick_delayed_destroy(region, &mut snapshot);
            } else if snapshot.mining.is_destroying {
                tick_destroying(region, &mut snapshot);
            }
        });
        store(region, snapshot);
        region.links.act_openly();
    }
}

/// 延迟破坏，官方 `ServerPlayerGameMode.tick` 的 `hasDelayedDestroy` 分支。先发裂纹，再判断满没满。
///
/// 官方这里调的是 `incrementDestroyProgress(state, delayedDestroyPos, delayedTickStart)`：
/// 第三个参数本该是「已挖刻数」，传进去的却是开始挖那一刻的 `gameTicks`。所以进度是
/// 「每刻进度 ×（开始刻 + 1）」，每一刻都一样，不随时间涨：开始刻够大就下一刻挖穿，
/// 不够大就一直挂着，直到那一格变成空气。照原样做，`gameTicks` 是 Java 的 `int`。
///
/// The delayed destroy, the `hasDelayedDestroy` branch of official
/// `ServerPlayerGameMode.tick`. The crack is sent first, then the progress is checked.
///
/// Vanilla calls `incrementDestroyProgress(state, delayedDestroyPos, delayedTickStart)`
/// here: the third argument should be the ticks spent, but it is the `gameTicks` at
/// which digging began. The progress is therefore "per tick × (start + 1)", the same
/// every tick: with a large enough start tick the block breaks on the next tick,
/// otherwise the delayed destroy stays pending until the block turns to air. This
/// follows it as is; `gameTicks` is a Java `int`.
fn tick_delayed_destroy(region: &mut Region, snapshot: &mut Snapshot) {
    let pos = snapshot.mining.delayed_pos;
    let state = block_state(region, pos);
    if state.is_air() {
        snapshot.mining.has_delayed = false;
        return;
    }
    let ticks_spent = snapshot.mining.delayed_start as i32;
    let progress = {
        let (level, _) = region.block_level();
        block_mining::destroy_progress(state.0, miner_of(&level, snapshot))
            * ticks_spent.wrapping_add(1) as f32
    };
    increment_destroy_progress(region, snapshot, pos, progress);
    if progress >= 1.0 {
        snapshot.mining.has_delayed = false;
        // 官方的 `destroyBlock(delayedDestroyPos)` 没有 sequence，被判失败也不回包。
        destroy_block(region, snapshot, pos);
    }
}

/// 正在挖：每 tick 加一次进度，发裂纹和声音；方块没了就清掉裂纹。
fn tick_destroying(region: &mut Region, snapshot: &mut Snapshot) {
    let pos = snapshot.mining.pos;
    let state = block_state(region, pos);
    if state.is_air() {
        send_destroy_progress(region, snapshot.entity_id, pos, -1);
        snapshot.mining.last_sent = -1;
        snapshot.mining.is_destroying = false;
        return;
    }
    let ticks_spent = snapshot.mining.ticks - snapshot.mining.progress_start;
    let event = if ticks_spent % 4 == 0 {
        DESTROY_PROGRESS_SOUND_EVENT
    } else {
        DESTROY_PROGRESS_EVENT
    };
    let progress = {
        let (level, _) = region.block_level();
        block_mining::destroy_progress(state.0, miner_of(&level, snapshot))
            * (ticks_spent + 1) as f32
    };
    increment_destroy_progress(region, snapshot, pos, progress);
    send_level_event(
        region,
        None,
        pos,
        &LevelEvent {
            event,
            pos,
            data: snapshot.mining.direction.id(),
            global: false,
        },
    );
}

/// `incrementDestroyProgress` 里发裂纹的部分：阶段变了才发。
fn increment_destroy_progress(
    region: &mut Region,
    snapshot: &mut Snapshot,
    pos: BlockPos,
    progress: f32,
) {
    let crack = crack_state(progress);
    if crack != snapshot.mining.last_sent {
        send_destroy_progress(region, snapshot.entity_id, pos, crack);
        snapshot.mining.last_sent = crack;
    }
}

/// `ServerLevel.destroyBlockProgress`：给附近的、不是自己的玩家发裂纹。
pub(crate) fn send_destroy_progress(
    region: &mut Region,
    breaker: i32,
    pos: BlockPos,
    progress: i32,
) {
    let packet = BlockDestruction {
        id: breaker,
        pos,
        progress: progress as i8,
    };
    let frames = encode_frames(&packet);
    let few = region
        .links
        .few(&region.players, Some(PlayerId(breaker)), None);
    for player in region.players.values() {
        if player.id.0 == breaker || few.as_ref().is_some_and(|few| !few.contains(&player.id)) {
            continue;
        }
        let Vec3 { x, y, z } = player.position();
        let dx = f64::from(pos.x) - x;
        let dy = f64::from(pos.y) - y;
        let dz = f64::from(pos.z) - z;
        if dx * dx + dy * dy + dz * dz < DESTROY_PROGRESS_RADIUS_SQR {
            region.links.send_frames(player.id, &frames);
        }
    }
}

/// `itemStack.get(DataComponents.TOOL) != null`：`Item.mineBlock` 的返回值。
///
/// `itemStack.get(DataComponents.TOOL) != null`: what `Item.mineBlock` returns.
fn has_tool_component(stack: &mc_bamboo_protocol::item::ItemStack) -> bool {
    !stack.is_empty()
        && mc_bamboo_protocol::components::defaults::resolve(
            stack.item,
            &stack.patch(),
            mc_bamboo_data::registries::data_component_type::TOOL,
        )
        .is_some()
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{
        block_id_of_state, blocks, items, packets::play::clientbound,
        registries::data_component_type as kinds,
    };
    use mc_bamboo_protocol::{
        components::{
            ComponentPatch, ComponentValue, PatchEntry, cursor::HolderSet,
            predicate::BlockPredicate,
        },
        item::ItemStack,
        packet::{
            ClientboundPacket,
            play::{
                BlockDestruction, ContainerSetSlot, EquipmentSlot, GameMode, LevelEvent,
                PlayRequest, PlayerActionKind, SetEquipment,
            },
        },
    };

    use crate::{
        links::encode_frames,
        player::Player,
        world::tests::{Client, Frame, Harness, body_of, frames_with_id},
    };

    use super::*;

    /// 出生点东边一格，站在出生点够得着。
    const GROUND: BlockPos = BlockPos::new(11, -61, 8);
    const ABOVE: BlockPos = BlockPos::new(11, -60, 8);

    fn settled() -> (Harness, Client) {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        server.finish_inventory_criteria(&client);
        client.take_frames();
        (server, client)
    }

    fn two_players() -> (Harness, Client, Client) {
        let mut server = Harness::new(8);
        let miner = server.join_and_settle("Alice");
        let watcher = server.join_and_settle("Bob");
        miner.take_frames();
        watcher.take_frames();
        (server, miner, watcher)
    }

    fn player_mut<'a>(server: &'a mut Harness, client: &Client) -> &'a mut Player {
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家应该在世界里")
    }

    /// 让这名玩家用生存模式、站在地上、主手拿着 `item`，并把这一改动的属性同步冲干净。
    fn survive(server: &mut Harness, client: &Client, item: i32) {
        let player = player_mut(server, client);
        player.game_mode = GameMode::Survival;
        player.on_ground = true;
        player.inventory.slots[36] = ItemStack::new(item, 1);
        server.tick();
        client.take_frames();
    }

    fn set_block(server: &mut Harness, pos: BlockPos, state: u32) {
        server.region().chunks.set_block(pos, state);
    }

    fn block_at(server: &mut Harness, pos: BlockPos) -> Option<u32> {
        server.region().chunks.block(pos)
    }

    fn request(
        server: &Harness,
        client: &Client,
        action: PlayerActionKind,
        pos: BlockPos,
        face: Direction,
        sequence: i32,
    ) {
        server.request(
            client,
            PlayRequest::PlayerAction {
                action,
                pos,
                face,
                sequence,
            },
        );
    }

    fn start(server: &Harness, client: &Client, pos: BlockPos, face: Direction, sequence: i32) {
        request(
            server,
            client,
            PlayerActionKind::StartDestroyBlock,
            pos,
            face,
            sequence,
        );
    }

    fn stop(server: &Harness, client: &Client, pos: BlockPos, face: Direction, sequence: i32) {
        request(
            server,
            client,
            PlayerActionKind::StopDestroyBlock,
            pos,
            face,
            sequence,
        );
    }

    fn abort(server: &Harness, client: &Client, pos: BlockPos, sequence: i32) {
        request(
            server,
            client,
            PlayerActionKind::AbortDestroyBlock,
            pos,
            Direction::Up,
            sequence,
        );
    }

    fn frame_of<P: ClientboundPacket>(packet: &P) -> Frame {
        Frame {
            id: P::ID,
            body: body_of(encode_frames(packet)),
        }
    }

    /// 方块变化在掉落物之前，确认包在最后。掉落物坐标含随机数，中间只要求有 `add_entity`。
    ///
    /// The block update comes before the drop and the ack stays last. The drop's position
    /// is random, so the middle only has to include `add_entity`.
    fn assert_break_frames(frames: &[Frame], leading: &[Frame], trailing: &[Frame]) {
        assert!(
            frames.starts_with(leading),
            "expected {leading:?} at the start, got {frames:?}"
        );
        assert!(
            frames.ends_with(trailing),
            "expected {trailing:?} at the end, got {frames:?}"
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::ADD_ENTITY),
            "breaking the block should spawn an item entity: {frames:?}"
        );
    }

    fn crack(breaker: i32, pos: BlockPos, progress: i8) -> Frame {
        frame_of(&BlockDestruction {
            id: breaker,
            pos,
            progress,
        })
    }

    fn level_event(event: i32, pos: BlockPos, data: i32) -> Frame {
        frame_of(&LevelEvent {
            event,
            pos,
            data,
            global: false,
        })
    }

    fn ack(sequence: i32) -> Frame {
        frame_of(&mc_bamboo_protocol::packet::play::BlockChangedAck { sequence })
    }

    /// 钻石镐挖掉一块石头后耐久变成 1。`damage` 组件的值是一个 varint。
    ///
    /// A diamond pickaxe has damage 1 after breaking one stone. The `damage` value is a varint.
    fn worn_pickaxe() -> ItemStack {
        ItemStack {
            item: items::DIAMOND_PICKAXE,
            count: 1,
            added: vec![(kinds::DAMAGE, vec![1])],
            removed: Vec::new(),
            bundle_selected: None,
        }
    }

    fn worn_pickaxe_slot() -> Frame {
        let stack = worn_pickaxe();
        frame_of(&ContainerSetSlot {
            container_id: 0,
            state_id: 1,
            slot: 36,
            stack: &stack,
        })
    }

    fn worn_pickaxe_equipment(entity_id: i32) -> Frame {
        let stack = worn_pickaxe();
        let slots = [(EquipmentSlot::MainHand, &stack)];
        let packet = SetEquipment::new(entity_id, &slots).expect("one slot");
        frame_of(&packet)
    }

    fn update(pos: BlockPos, state: u32) -> Frame {
        frame_of(&mc_bamboo_protocol::packet::play::BlockUpdate {
            pos,
            state: state as i32,
        })
    }

    fn cracks(client: &Client) -> Vec<Frame> {
        let frames = client.take_frames();
        frames_with_id(&frames, clientbound::BLOCK_DESTRUCTION)
            .into_iter()
            .cloned()
            .collect()
    }

    fn events(client: &Client) -> Vec<Frame> {
        let frames = client.take_frames();
        frames_with_id(&frames, clientbound::LEVEL_EVENT)
            .into_iter()
            .cloned()
            .collect()
    }

    /// 钻石镐挖石头每刻 8 / 1.5 / 30，四舍五入前是 0.1777778。
    #[test]
    fn survival_needs_ticks_and_then_the_stop_breaks_the_block() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        // 第 1 刻：0.1778 * 2 = 0.3556，裂纹阶段 3，只有自己不需要裂纹包。
        assert_eq!(
            client.take_frames(),
            [level_event(2019, GROUND, Direction::Up.id()), ack(1)]
        );
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));

        // 再攒两刻到 0.7111，超过 0.7，但普通挖掘不会自己挖穿。
        server.tick();
        server.tick();
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
        client.take_frames();

        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
        // 挖穿时镐子扣 1 点耐久，先同步那一格；中间的掉落物坐标含随机数，
        // 只要求有 `add_entity`，确认包在最后。
        //
        // Breaking spends one durability point first. The drop position is random, so the
        // middle only needs an `add_entity`, and the ack stays last.
        assert_break_frames(&client.take_frames(), &[worn_pickaxe_slot()], &[ack(2)]);
    }

    #[test]
    fn stopping_early_turns_into_a_delayed_destroy_that_breaks_without_an_ack_of_its_own() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);

        // 让 `gameTicks` 走到 10 以上：延迟破坏的进度是「每刻进度 ×（开始刻 + 1）」。
        // Let `gameTicks` pass 10: a delayed destroy's progress is "per tick × (start + 1)".
        for _ in 0..10 {
            server.tick();
        }
        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        server.tick();
        client.take_frames();

        // 两刻只有 0.5333，停止时转成延迟破坏；这一刻的 `tick` 就按开始刻算满、挖穿。
        // Two ticks give 0.5333, so the stop becomes a delayed destroy, and this
        // tick's `tick` already finds it complete by the start tick and breaks it.
        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
        // 延迟破坏没有 sequence，只广播方块变化，不发 ack。镐子同样扣 1 点，掉落物跟在后面。
        //
        // A delayed break has no sequence, so there is no ack. The pickaxe still loses one
        // point and the drop follows the update.
        assert_break_frames(
            &client.take_frames(),
            &[worn_pickaxe_slot(), update(GROUND, blocks::AIR)],
            &[],
        );
    }

    /// 官方 `ServerPlayerGameMode.tick` 的延迟破坏把 `delayedTickStart`（开始挖那一刻的
    /// `gameTicks`）直接当「已挖刻数」传给 `incrementDestroyProgress`，不是从那一刻数到现在。
    /// 所以进度是「每刻进度 ×（开始刻 + 1）」，每刻都一样：进服够久的玩家下一刻就挖穿。
    ///
    /// Official `ServerPlayerGameMode.tick` passes `delayedTickStart` (the
    /// `gameTicks` when digging began) to `incrementDestroyProgress` as the ticks
    /// spent, not the time since then. The progress is "per tick × (start + 1)",
    /// the same every tick: for a player who joined long enough ago the block
    /// breaks on the next tick.
    #[test]
    fn a_delayed_destroy_uses_the_start_tick_as_the_ticks_spent() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        for _ in 0..10 {
            server.tick();
        }

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        // 一刻只有 0.3556，不到 0.7，转成延迟破坏。
        // One tick gives 0.3556, under 0.7, so this becomes a delayed destroy.
        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();
        // 开始刻至少是 10：0.1778 × 11 已经过 1，延迟破坏的第一刻就挖穿。
        // The start tick is at least 10: 0.1778 × 11 is past 1, so the first
        // delayed tick breaks the block.
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
    }

    /// 反过来，刚进服的玩家开始刻很小，进度永远到不了 1：方块留着，延迟破坏一直挂着，
    /// 直到那一格变成空气。官方就是这样。
    ///
    /// Conversely a player who has just joined has a small start tick and the
    /// progress never reaches 1: the block stays and the delayed destroy stays
    /// pending until that block turns to air. Vanilla does exactly this.
    #[test]
    fn a_delayed_destroy_right_after_joining_never_finishes_by_itself() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        player_mut(&mut server, &client).mining = Mining::default();

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        stop(&server, &client, GROUND, Direction::Up, 2);
        for _ in 0..40 {
            server.tick();
        }
        // 开始刻是 0：每刻都是 0.1778 × 1。
        // The start tick is 0: every tick is 0.1778 × 1.
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
        assert!(player_mut(&mut server, &client).mining.has_delayed);
    }

    #[test]
    fn cracking_sends_every_change_and_abort_clears_it() {
        let (mut server, miner, watcher) = two_players();
        survive(&mut server, &miner, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);

        start(&server, &miner, GROUND, Direction::Up, 1);
        server.tick();

        // 开始挖时发的是每刻的基础进度 0.1778 的裂纹阶段 1，然后每刻才乘上刻数。
        let breaker = miner.id.0;
        assert_eq!(
            cracks(&watcher),
            [crack(breaker, GROUND, 1), crack(breaker, GROUND, 3)]
        );

        abort(&server, &miner, GROUND, 2);
        server.tick();

        assert_eq!(cracks(&watcher), [crack(breaker, GROUND, -1)]);
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
    }

    /// 旁边的人看到裂纹，方块挖掉时收到 -1 和方块变化。
    #[test]
    fn another_player_sees_the_crack_and_the_block_disappears() {
        let (mut server, miner, watcher) = two_players();
        survive(&mut server, &miner, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        let breaker = miner.id.0;

        start(&server, &miner, GROUND, Direction::Up, 1);
        server.tick();
        assert_eq!(
            cracks(&watcher),
            [crack(breaker, GROUND, 1), crack(breaker, GROUND, 3)]
        );

        // 攒到 0.7 以上再松手，方块当场挖掉。
        server.tick();
        server.tick();
        watcher.take_frames();
        miner.take_frames();
        stop(&server, &miner, GROUND, Direction::Up, 2);
        server.tick();

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
        assert_break_frames(
            &watcher.take_frames(),
            &[
                crack(breaker, GROUND, -1),
                level_event(2001, GROUND, blocks::STONE as i32),
                update(GROUND, blocks::AIR),
            ],
            // 主手物品变了，刻末的装备同步把扣过耐久的镐子发给旁边的人。
            //
            // The main hand changed, so the end-of-tick equipment sync shows the worn pickaxe.
            &[worn_pickaxe_equipment(breaker)],
        );
    }

    #[test]
    fn cracks_do_not_reach_players_further_than_32_blocks() {
        let (mut server, miner, far) = two_players();
        survive(&mut server, &miner, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        server.move_to(&far, 2000.0, 2000.0);
        server.tick();
        far.take_frames();
        miner.take_frames();

        start(&server, &miner, GROUND, Direction::Up, 1);
        server.tick();

        assert!(cracks(&far).is_empty());
    }

    #[test]
    fn every_destroying_tick_is_a_2019_and_every_fourth_a_2020() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);

        start(&server, &client, GROUND, Direction::Up, 1);
        for _ in 0..4 {
            server.tick();
        }

        let up = Direction::Up.id();
        assert_eq!(
            events(&client),
            [
                level_event(2019, GROUND, up),
                level_event(2019, GROUND, up),
                level_event(2019, GROUND, up),
                level_event(2020, GROUND, up),
            ]
        );

        // 换方向只改事件里的方向，不影响进度。
        request(
            &server,
            &client,
            PlayerActionKind::ChangeDestroyDirection,
            GROUND,
            Direction::East,
            2,
        );
        server.tick();
        assert_eq!(
            events(&client),
            [level_event(2019, GROUND, Direction::East.id())]
        );
    }

    #[test]
    fn survival_reach_is_half_a_block_shorter_than_creative() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        // 眼睛 (8.25, -58.38, 8.5)，到这一格立方体的距离是 5.75：
        // 生存的 4.5 + 1 格缓冲不够，创造再加 0.5 就够了。
        server.request(
            &client,
            PlayRequest::MovePlayer {
                position: Some(Vec3::new(8.25, -60.0, 8.5)),
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            },
        );
        let pos = BlockPos::new(14, -59, 8);
        set_block(&mut server, pos, blocks::STONE);
        server.tick();
        client.take_frames();

        start(&server, &client, pos, Direction::Up, 1);
        server.tick();
        assert_eq!(block_at(&mut server, pos), Some(blocks::STONE));
        assert_eq!(client.take_frames(), [ack(1)]);

        player_mut(&mut server, &client).game_mode = GameMode::Creative;
        server.tick();
        client.take_frames();
        start(&server, &client, pos, Direction::Up, 2);
        server.tick();
        assert_eq!(block_at(&mut server, pos), Some(blocks::AIR));
    }

    #[test]
    fn adventure_and_spectator_modes_cannot_start_breaking() {
        for game_mode in [GameMode::Adventure, GameMode::Spectator] {
            let (mut server, client) = settled();
            survive(&mut server, &client, items::DIAMOND_PICKAXE);
            player_mut(&mut server, &client).game_mode = game_mode;
            set_block(&mut server, GROUND, blocks::STONE);

            start(&server, &client, GROUND, Direction::Up, 1);
            server.tick();

            assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
            assert_eq!(
                client.take_frames(),
                [update(GROUND, blocks::STONE), ack(1)]
            );
        }
    }

    /// 只允许挖 `block` 这一种方块的 `can_break` 组件，挂在木棍上。
    fn can_break_stack(block: u32) -> ItemStack {
        let predicate = BlockPredicate {
            blocks: Some(HolderSet::Ids(vec![
                block_id_of_state(block).unwrap() as i32
            ])),
            properties: None,
            nbt: None,
            components: Default::default(),
        };
        let mut value = Vec::new();
        ComponentValue::CanBreak(vec![predicate]).write(&mut value);
        ItemStack {
            item: items::STICK,
            count: 1,
            added: vec![(kinds::CAN_BREAK, value)],
            removed: Vec::new(),
            bundle_selected: None,
        }
    }

    #[test]
    fn adventure_mode_breaks_only_what_the_can_break_component_allows() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::AIR);
        player_mut(&mut server, &client).game_mode = GameMode::Adventure;
        player_mut(&mut server, &client).inventory.slots[36] = can_break_stack(blocks::STONE);
        set_block(&mut server, GROUND, blocks::STONE);
        set_block(&mut server, ABOVE, blocks::DIRT);

        // 泥土不在谓词里：开始失败，把这一格发回去。
        start(&server, &client, ABOVE, Direction::Up, 1);
        server.tick();
        assert_eq!(client.take_frames(), [update(ABOVE, blocks::DIRT), ack(1)]);
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::DIRT));

        // 石头在谓词里：开始被接受，下一刻开始攒进度。
        start(&server, &client, GROUND, Direction::Up, 2);
        server.tick();
        assert_eq!(
            client.take_frames(),
            [level_event(2019, GROUND, Direction::Up.id()), ack(2)]
        );
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
    }

    #[test]
    fn spectator_mode_ignores_the_can_break_component() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::AIR);
        player_mut(&mut server, &client).game_mode = GameMode::Spectator;
        player_mut(&mut server, &client).inventory.slots[36] = can_break_stack(blocks::STONE);
        set_block(&mut server, GROUND, blocks::STONE);

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
        assert_eq!(
            client.take_frames(),
            [update(GROUND, blocks::STONE), ack(1)]
        );
    }

    #[test]
    fn unbreakable_blocks_never_finish() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::BEDROCK);

        start(&server, &client, GROUND, Direction::Up, 1);
        for _ in 0..10 {
            server.tick();
        }
        stop(&server, &client, GROUND, Direction::Up, 2);
        for _ in 0..10 {
            server.tick();
        }

        assert_eq!(block_at(&mut server, GROUND), Some(blocks::BEDROCK));
        let frames = client.take_frames();
        assert!(
            frames_with_id(&frames, clientbound::BLOCK_UPDATE)
                .iter()
                .all(|frame| frame.body != update(GROUND, blocks::BEDROCK).body),
            "方块一直没变，不该发方块更新"
        );
    }

    #[test]
    fn starting_a_second_block_sends_the_first_one_back() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        set_block(&mut server, ABOVE, blocks::STONE);

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        client.take_frames();

        start(&server, &client, ABOVE, Direction::Up, 2);
        server.tick();

        let frames = client.take_frames();
        assert_eq!(frames[0], update(GROUND, blocks::STONE));
    }

    #[test]
    fn stopping_on_another_block_is_ignored() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        server.tick();
        client.take_frames();

        stop(&server, &client, ABOVE, Direction::Up, 2);
        server.tick();
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));

        // 进度还在，原地停下照样能挖掉。
        stop(&server, &client, GROUND, Direction::Up, 3);
        server.tick();
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
    }

    /// `TurtleEggBlock.playerDestroy`：挖掉一摞 4 枚蛋后放回 3 枚，碎蛋声和
    /// 带减之前状态的 2001 事件都要发给旁边的人。
    ///
    /// `TurtleEggBlock.playerDestroy`: breaking a clutch of four leaves three eggs
    /// behind; the watcher also gets the break sound and the 2001 event carrying
    /// the state before the decrement.
    #[test]
    fn breaking_a_clutch_leaves_one_egg_fewer_and_sends_its_effects() {
        let (mut server, miner, watcher) = two_players();
        survive(&mut server, &miner, items::AIR);
        let egg = mc_bamboo_blocks::state::BlockState(blocks::TURTLE_EGG)
            .with(mc_bamboo_blocks::state::EGGS, 4);
        set_block(&mut server, GROUND, egg.0);

        start(&server, &miner, GROUND, Direction::Up, 1);
        // 空手挖硬度 0.5 的蛋每刻 1 / 0.5 / 30；攒过 0.7 再松手才会当场挖掉。
        // Bare-handed progress on a 0.5-hardness egg is 1 / 0.5 / 30 per tick;
        // only a stop past 0.7 breaks it immediately.
        for _ in 0..12 {
            server.tick();
        }
        watcher.take_frames();
        miner.take_frames();
        stop(&server, &miner, GROUND, Direction::Up, 2);
        server.tick();

        let remaining = egg.with(mc_bamboo_blocks::state::EGGS, 3);
        assert_eq!(block_at(&mut server, GROUND), Some(remaining.0));
        let frames = watcher.take_frames();
        assert!(!frames_with_id(&frames, clientbound::SOUND).is_empty());
        assert!(
            frames_with_id(&frames, clientbound::LEVEL_EVENT)
                .iter()
                .any(|frame| frame.body == level_event(2001, GROUND, egg.0 as i32).body),
            "the 2001 event must carry the state before the decrement: {frames:?}"
        );
    }

    #[test]
    fn starting_on_air_shows_a_full_crack_and_clears_it_next_tick() {
        let (mut server, miner, watcher) = two_players();
        survive(&mut server, &miner, items::DIAMOND_PICKAXE);
        set_block(&mut server, ABOVE, blocks::AIR);

        start(&server, &miner, ABOVE, Direction::Up, 1);
        server.tick();
        assert_eq!(
            cracks(&watcher),
            [crack(miner.id.0, ABOVE, 10), crack(miner.id.0, ABOVE, -1)]
        );
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    }

    /// 一把挂了效率 `level` 的钻石镐（附魔 `minecraft:attributes` 给 MINING_EFFICIENCY）。
    fn efficiency_pickaxe(level: i32) -> ItemStack {
        enchanted_pickaxe(&[("minecraft:efficiency", level)])
    }

    fn enchanted_pickaxe(levels: &[(&str, i32)]) -> ItemStack {
        let enchantments = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:enchantment")
            .expect("the enchantment registry is synced");
        let levels = levels
            .iter()
            .map(|&(name, level)| {
                let id = enchantments
                    .entries
                    .iter()
                    .position(|entry| *entry == name)
                    .expect("the enchantment is registered") as i32;
                (id, level)
            })
            .collect();
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        let (added, removed) = patch.to_opaque();
        let mut stack = ItemStack::new(items::DIAMOND_PICKAXE, 1);
        stack.added = added;
        stack.removed = removed;
        stack
    }

    /// 效率 V 钻石镐：工具速度 8 加 MINING_EFFICIENCY=26 得 34，每刻进度
    /// 34 / 1.5 / 30 ≈ 0.7556，STOP_DESTROY_BLOCK 当场（≥ 0.7）把石头挖掉。
    /// 这是挖掘速度闭环的端到端对拍：Miner 读的是真实玩家属性表 / 附魔修饰符。
    ///
    /// Efficiency V diamond pickaxe: (8 + 26) / 1.5 / 30 ≈ 0.7556 per tick, so a
    /// STOP_DESTROY_BLOCK breaks the stone immediately. End-to-end check that
    /// Miner reads the real player attribute table / enchantment modifier.
    #[test]
    fn efficiency_v_pickaxe_breaks_stone_on_the_first_stop() {
        let (mut server, client) = settled();
        player_mut(&mut server, &client).game_mode = GameMode::Survival;
        player_mut(&mut server, &client).on_ground = true;
        player_mut(&mut server, &client).inventory.slots[36] = efficiency_pickaxe(5);
        set_block(&mut server, GROUND, blocks::STONE);
        // 跑一刻让属性表按装备重算（效率 V → MINING_EFFICIENCY=26）。
        server.tick();
        client.take_frames();

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        // 普通挖掘不会自己挖穿，方块还在。
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
        client.take_frames();

        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();
        // 效率 V 当场达到 0.7，石头被挖掉。
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
    }

    /// 改坏确认：不带效率的普通钻石镐，第一次 STOP 只有 8/1.5/30*2 ≈ 0.3556，
    /// 不到 0.7，方块不会被挖掉（转延迟破坏）。若把效率加成错误套到普通镐上，
    /// 这条就会红。
    ///
    /// Break-check: a plain pickaxe reaches only ≈ 0.3556 on the first STOP and
    /// must NOT break. This goes red if the efficiency bonus were applied to a
    /// non-enchanted tool.
    #[test]
    fn a_plain_pickaxe_does_not_break_on_the_first_stop() {
        let (mut server, client) = settled();
        survive(&mut server, &client, items::DIAMOND_PICKAXE);
        set_block(&mut server, GROUND, blocks::STONE);
        server.tick();
        client.take_frames();
        // 从 gameTicks 0 起算：不然没挖穿的 STOP 转成延迟破坏，按开始刻算当刻就挖穿，
        // 看不出 STOP 自己有没有挖穿。
        // Count from gameTicks 0: otherwise the failed STOP turns into a delayed destroy
        // that breaks the block at once by its start tick, hiding what STOP itself did.
        player_mut(&mut server, &client).mining = Mining::default();

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        client.take_frames();

        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::STONE));
    }

    /// 官方 `destroyBlock` 在 `mineBlock` 扣耐久之前拷一份主手物品交给 `playerDestroy`，掉落
    /// 表的 `TOOL` 就是这一份（整堆，带附魔）：精准采集的镐子挖石头掉石头，最后一下把镐子
    /// 用坏了也一样。
    ///
    /// Vanilla `destroyBlock` copies the main-hand item before `mineBlock` damages it and
    /// hands the copy to `playerDestroy`; the loot table's `TOOL` is that copy, the whole
    /// stack with its enchantments. A silk touch pickaxe mining stone drops stone, even
    /// when the last use breaks it.
    #[test]
    fn silk_touch_drops_the_block_even_when_the_last_use_breaks_the_tool() {
        let (mut server, client) = settled();
        let mut tool =
            enchanted_pickaxe(&[("minecraft:efficiency", 5), ("minecraft:silk_touch", 1)]);
        let mut patch = tool.patch();
        patch.put(kinds::DAMAGE, PatchEntry::Set(ComponentValue::Damage(1560)));
        (tool.added, tool.removed) = patch.to_opaque();
        player_mut(&mut server, &client).game_mode = GameMode::Survival;
        player_mut(&mut server, &client).on_ground = true;
        player_mut(&mut server, &client).inventory.slots[36] = tool;
        set_block(&mut server, GROUND, blocks::STONE);
        server.tick();
        client.take_frames();

        start(&server, &client, GROUND, Direction::Up, 1);
        server.tick();
        stop(&server, &client, GROUND, Direction::Up, 2);
        server.tick();
        assert_eq!(block_at(&mut server, GROUND), Some(blocks::AIR));
        assert!(
            player_mut(&mut server, &client).inventory.slots[36].is_empty(),
            "the last use breaks the pickaxe"
        );
        let drops: Vec<i32> = server
            .region()
            .entities
            .iter()
            .filter_map(|entity| entity.ground().map(|ground| ground.stack.item))
            .collect();
        assert_eq!(drops, [items::STONE]);
    }
}
