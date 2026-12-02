//! 带红石缓存的触发执行。
//!
//! 现有驱动循环原样不变；带缓存的循环在每条触发边界调 [`run_cached_trigger`]：
//! 先问一次缓存，不划算的点直接解释执行，连录制包装都不开；划算的点先守卫，
//! 命中就按记录顺序套用效果，未命中就打开录制包装解释执行并收成 [`RuntimeRecord`]。
//! 守卫阶段零副作用，命中不了不留半套效果。
//!
//! 守卫在 `World` 层做，因为它同时借着 `Level` 和 `BlockTicks`
//! （`has_scheduled_tick` / `will_tick_this_tick` 不属于 `Level`）。

use mc_bamboo_core::BlockPos;

use crate::{
    Level,
    cache::{RedstoneCache, ReplayEffect, RuntimeRecord, guard::GuardRead, guard::ReadMethod},
    level::{RecordMode, Trigger},
    recording::ChunkSection,
    state::BlockState,
    ticks::BlockTicks,
    world::World,
};

/// 方块实体 tick 阶段：驱动在取出实体之前抄下的可观察状态。
/// 守卫阶段实体还在表里，但 `take` 之后调用的记录读的是「拿出来的那个」；
/// 用这份值重算，避免把「果」当成「因」。
#[derive(Debug, Clone, Copy, Default)]
pub struct TakenEntityFacts {
    pub pos: Option<BlockPos>,
    pub facts: Option<u64>,
    pub time: u64,
}

/// 守卫重算：计划刻查询由 `BlockTicks` 给，其余读项由 `Level` 给。
fn guard_value(
    read: &GuardRead,
    level: &dyn Level,
    ticks: &BlockTicks,
    trigger_state: BlockState,
    trigger_pos: BlockPos,
    taken: TakenEntityFacts,
) -> Option<u64> {
    let hash = match read.method {
        ReadMethod::Block | ReadMethod::Trigger => crate::recording::stable_hash(&trigger_state.0),
        ReadMethod::MinY => crate::recording::stable_hash(&level.min_y()),
        ReadMethod::MaxY => crate::recording::stable_hash(&level.max_y()),
        ReadMethod::Comparator(pos) => crate::recording::stable_hash(&level.comparator_output(pos)),
        ReadMethod::ItemFrameSignal(pos, facing) => {
            crate::recording::stable_hash(&level.comparator_item_frame_signal(facing, pos))
        }
        ReadMethod::TickQuery(pos, kind, will_tick_this_tick) => {
            let result = if will_tick_this_tick {
                ticks.will_tick_this_tick(pos, kind)
            } else {
                ticks.has_scheduled_tick(pos, kind)
            };
            crate::recording::stable_hash(&(kind, will_tick_this_tick, result))
        }
        ReadMethod::Dedup(kind, fluid) => {
            // 守卫不能只看 hash：这一格这一种刻现在是不是已经排着，要重查队列。
            let pos = read.pos?;
            let existed = if fluid {
                ticks.has_scheduled_fluid(pos, i32::try_from(kind).ok()?)
            } else {
                ticks.has_scheduled_tick(pos, usize::try_from(kind).ok()?)
            };
            return (read.value == crate::recording::stable_hash(&existed)).then_some(read.value);
        }
        ReadMethod::BlockEventDedup(event) => {
            let existed = level.block_event_queued(event);
            return (read.value == crate::recording::stable_hash(&existed)).then_some(read.value);
        }
        ReadMethod::BlockEntity(pos, tag, sub) => {
            // `read_entity` 记的是 `(tag, entity_facts)`；sub=0/1 是 has_block_entity /
            // is_taken 这类不带实体的读，按各自的值形状重算。
            if sub == 0 {
                crate::recording::stable_hash(&(tag, level.has_block_entity(pos)))
            } else if sub == 1 {
                crate::recording::stable_hash(&(tag, level.is_block_entity_taken(pos)))
            } else {
                let facts = if taken.pos == Some(pos) {
                    taken.facts
                } else {
                    level
                        .block_entity_dyn(pos)
                        .map(crate::recording::guard_facts::entity_facts)
                };
                crate::recording::stable_hash(&(tag, facts))
            }
        }
        ReadMethod::EntityTime(pos) => {
            let time = if taken.pos == Some(pos) {
                taken.time
            } else {
                let entity = level.block_entity_dyn(pos);
                entity.map_or(0, |entity| {
                    crate::recording::guard_facts::entity_time_facts(entity, ticks.now())
                })
            };
            crate::recording::stable_hash(&time)
        }
        ReadMethod::Slots(pos, sub, len, applied) => {
            // 按录制时完全相同的三元组重算：长度取录制时请求的长度，
            // 命中标记取录制时的结果，只有槽位内容从当前世界重读。
            let slots = level.slots_at(pos);
            if sub == 0 {
                crate::recording::stable_hash(&(
                    0_u8,
                    crate::recording::guard_facts::hash_slots(&slots),
                ))
            } else {
                crate::recording::stable_hash(&(
                    len,
                    crate::recording::guard_facts::hash_slots(&slots),
                    applied,
                ))
            }
        }
        ReadMethod::LootUnpack(pos) => {
            // 解包是写但只记了一笔读；守卫确认这一格现在仍没有待解包的表。
            crate::recording::stable_hash(&level.loot_table_pending(pos))
        }
        ReadMethod::Ticker(sub, pos) => {
            // sub=0 是 `next_block_entity_ticker`：它会推进队列，守卫阶段绝不重查；
            // 但这次触发本身就是刚取出的那个 ticker，触发的 pos 已经进键，
            // 所以只需确认录下的位置和触发位置一致。
            if sub == 0 {
                return (trigger_pos == pos).then_some(read.value);
            }
            crate::recording::stable_hash(&(2_u8, level.runs_block_entity_tick(pos)))
        }
        ReadMethod::WorldBorder => {
            let value = level.world_border();
            crate::recording::stable_hash(&(
                value.min_x().to_bits(),
                value.max_x().to_bits(),
                value.min_z().to_bits(),
                value.max_z().to_bits(),
                value.size().to_bits(),
                value.lerp_time(),
                value.lerp_target().to_bits(),
                value.safe_zone().to_bits(),
                value.damage_per_block().to_bits(),
                value.warning_time(),
                value.warning_blocks(),
                value.absolute_max_size(),
            ))
        }
        ReadMethod::Redstone(pos, sub) => {
            let hash = redstone_guard_value(level, pos, sub);
            return hash;
        }
        ReadMethod::Unsupported(_) => return None,
    };
    Some(hash)
}

/// `K_REDSTONE` 的 12 个子标签各自按录制时的值形状重算。
fn redstone_guard_value(level: &dyn Level, pos: Option<BlockPos>, sub: u8) -> Option<u64> {
    use crate::recording::stable_hash;
    let pos = pos?;
    let hash = match sub {
        0 => stable_hash(&(0_u8, level.comparator_output(pos))),
        1 => stable_hash(&(1_u8, level.last_bookshelf_slot(pos))),
        2 => stable_hash(&(2_u8, level.is_jukebox_playing(pos))),
        3 => stable_hash(&(3_u8, level.crafter_disabled(pos))),
        4 | 5 | 7 | 8 | 9 | 10 | 11 => {
            // 这些子标签的读会顺带改变状态（take/clear/torch），或带绝对时刻；
            // 守卫阶段一律不重算，让这种记录退回解释执行。
            return None;
        }
        6 => stable_hash(&(6_u8, level.comparator_output(pos))),
        _ => return None,
    };
    Some(hash)
}

/// 在**同一个 `World`** 里跑一条触发：命中就套用效果，否则解释并按需录制。
///
/// `world` 的 `level` 常驻一层 [`crate::recording::Recording`]，但记账模式默认 `Off`：
/// 不划算的触发点只付一次查表 + 一次虚调用。试探中的点开 `Count`（只累加一个
/// 计数器），确认划算的点才开 `Full`，产出一条运行时记录。
pub fn run_cached_trigger(
    world: &mut World<'_>,
    cache: &mut RedstoneCache,
    trigger: Trigger,
    now: i64,
    taken: TakenEntityFacts,
    interpret: impl FnOnce(&mut World<'_>),
) {
    if !cacheable_trigger(trigger) {
        interpret(world);
        return;
    }
    cache.set_time(now);
    if !cache.admits(trigger) {
        // 常驻开销：一次查表，连 RecordMode 都不用切（驱动循环已经设成 Off）。
        interpret(world);
        return;
    }

    // 守卫和重放都不记账；解释执行前再按试探结果打开。
    world.set_record_mode(RecordMode::Off);
    let effects = {
        let level = world.level();
        let ticks = world.ticks_ref();
        // 触发点这一格的状态只在守卫真的要逐项复核时才读：绝大多数触发点没有
        // 记录可查，不该为它们付这一次读。
        let pos = trigger_position(trigger);
        let mut state = None;
        let mut guard = |read: &GuardRead| {
            let state = *state.get_or_insert_with(|| level.block_state(pos));
            guard_value(read, level, ticks, state, pos, taken)
        };
        let section = |s: ChunkSection| level.section_hash(s.chunk, s.section_y);
        cache.try_replay(trigger, &mut guard, &section)
    };
    if let Some(effects) = effects {
        apply_effects(world, &effects);
        return;
    }

    // 试探阶段：用上一次 `Count` 得到的读写项数问缓存要不要开录。
    // 活跃的点每次都开 Full；试探的点按累计工作量决定。
    let mode = if cache.begin_probe() {
        RecordMode::Full
    } else {
        RecordMode::Count
    };
    world.set_record_mode(mode);
    if mode == RecordMode::Full {
        world.begin_trigger(trigger);
    }
    interpret(world);
    if mode == RecordMode::Full {
        world.end_trigger();
        if let Some(record) = world.take_runtime_records().into_iter().next() {
            cache.record(&record);
        }
        // 下一条触发可能是「不划算、直接解释」的点，记账必须已经关掉。
        world.set_record_mode(RecordMode::Off);
    } else {
        let counted = world.take_counted_reads();
        world.set_record_mode(RecordMode::Off);
        cache.note_probe_work(counted);
    }
}

/// 按记录顺序落地效果。底层写入不触发邻居更新，也不报观察事件。
fn apply_effects(world: &mut World<'_>, effects: &[ReplayEffect]) {
    for effect in effects {
        match effect {
            ReplayEffect::Block {
                pos,
                state,
                flags,
                applied,
            } => {
                if *applied {
                    world.replay_block(*pos, *state, *flags);
                }
            }
            ReplayEffect::Comparator { pos, signal } => world.replay_comparator(*pos, *signal),
            ReplayEffect::BlockEvent(event) => world.replay_block_event(*event),
            ReplayEffect::BlockEventPacket {
                pos,
                block,
                param_a,
                param_b,
            } => world.push_effect(crate::level::Effect::BlockEvent {
                pos: *pos,
                block: *block,
                param_a: *param_a,
                param_b: *param_b,
            }),
            ReplayEffect::ScheduledTick {
                pos,
                block,
                delay,
                priority,
            } => world.replay_scheduled_tick(*pos, *block, *delay, *priority),
            ReplayEffect::ScheduledFluidTick { pos, fluid, delay } => {
                world.replay_scheduled_fluid_tick(*pos, *fluid, *delay);
            }
            ReplayEffect::PistonMoving {
                pos,
                moved_state,
                direction,
                extending,
                source,
                progress,
                progress_o,
            } => world.replay_piston_moving(crate::world::PistonReplayFacts {
                pos: *pos,
                moved_state: *moved_state,
                direction: *direction,
                extending: *extending,
                source: *source,
                progress: *progress,
                progress_o: *progress_o,
            }),
            ReplayEffect::RestorePistonMoving {
                pos,
                moved_state,
                direction,
                extending,
                source,
                progress,
                progress_o,
            } => world.replay_restore_piston_moving(crate::world::PistonReplayFacts {
                pos: *pos,
                moved_state: *moved_state,
                direction: *direction,
                extending: *extending,
                source: *source,
                progress: *progress,
                progress_o: *progress_o,
            }),
            ReplayEffect::RemoveBlockEntity { pos } => world.replay_remove_block_entity(*pos),
            ReplayEffect::ContainerSlots { pos, slots } => {
                world.replay_container_slots(*pos, slots.clone());
            }
            ReplayEffect::ClearContainer { pos } => world.replay_clear_container(*pos),
            ReplayEffect::ForgetBlockEntityMemory { pos } => {
                world.replay_forget_block_entity_memory(*pos);
            }
            ReplayEffect::UnpackLootTable { pos } => world.replay_unpack_loot_table(*pos),
            ReplayEffect::NoteBlockEntityTick { pos } => {
                world.note_block_entity_tick_for_cache(*pos)
            }
            ReplayEffect::PistonSound {
                pos,
                sound,
                source,
                volume,
                scale,
                base,
                except_initiator,
            } => world.replay_piston_sound(crate::cache::PistonSoundEffect {
                pos: *pos,
                sound: *sound,
                source: *source,
                volume: *volume,
                scale: *scale,
                base: *base,
                except_initiator: *except_initiator,
            }),
        }
    }
}

/// `Trigger` 的位置。
pub const fn trigger_position(trigger: Trigger) -> BlockPos {
    match trigger {
        Trigger::ScheduledTick { pos, .. }
        | Trigger::ScheduledFluidTick { pos, .. }
        | Trigger::BlockEvent { pos, .. }
        | Trigger::BlockEntityTick { pos, .. } => pos,
    }
}

pub const fn cacheable_trigger(trigger: Trigger) -> bool {
    // 折跃门的年龄和冷却没有重放表示。
    // Gateway age and cooldown have no replay representation.
    if let Trigger::BlockEvent { kind, .. } | Trigger::BlockEntityTick { kind, .. } = trigger
        && let Some(gateway) =
            mc_bamboo_data::block_id_of_state(mc_bamboo_data::blocks::END_GATEWAY)
        && kind == gateway
    {
        return false;
    }

    // 发出游戏事件的触发器先标成不可缓存：事件会当场投递给别的方块实体，
    // 缓存重放目前只记账方块读写和已有 Effect，见 docs/redstone-cache-design.md。
    let emits_game_events = match trigger {
        Trigger::ScheduledTick { kind, .. }
        | Trigger::BlockEvent { kind, .. }
        | Trigger::BlockEntityTick { kind, .. } => {
            crate::behaviour::misc::sculk_entity::is_vibration_listener_block(kind)
                || crate::behaviour::misc::sculk_shrieker::is_vibration_listener_block(kind)
        }
        Trigger::ScheduledFluidTick { .. } => false,
    };
    !emits_game_events
        && matches!(
            trigger,
            Trigger::ScheduledTick { .. }
                | Trigger::BlockEvent { .. }
                | Trigger::BlockEntityTick { .. }
        )
}

/// 守卫用的探针记录，供缓存的 `try_replay` 之外做诊断。
pub fn probe_record(trigger: Trigger) -> RuntimeRecord {
    RuntimeRecord {
        trigger,
        tick: 0,
        nanos: 0,
        interpreted_items: 0,
        written_items: 0,
        reads: Vec::new(),
        effects: Vec::new(),
        sections: Vec::new(),
        uncacheable: Vec::new(),
        boundary_writes: false,
        rejected: false,
    }
}
