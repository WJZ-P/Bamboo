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
    cache::{
        RedstoneCache, ReplayEffect, RuntimeRecord,
        effects::{Action, Effects},
        guard::GuardRead,
        guard::ReadMethod,
    },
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

/// `K_REDSTONE` 的子标签各自按录制时的值形状重算；12、13（唱片机计时表）不重算。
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
        cache.replay_effects(trigger, &mut guard, &section)
    };
    if let Some(effects) = effects {
        apply_effects(world, effects);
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
        cache.note_probe_work(trigger, counted);
    }
}

/// 按记录顺序落地效果。底层写入不触发邻居更新，也不报观察事件。
fn apply_effects(world: &mut World<'_>, effects: &Effects) {
    effects.visit(|action| match action {
        Action::Change(pos, old, new, flags) => {
            world.notify_changed_always(pos);
            world.replay_block(pos, new, flags);
            world.notify_navigation(pos, old, new);
        }
        Action::Other(effect) => match effect {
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
            ReplayEffect::NotifyStorage(pos) => world.notify_changed_always(*pos),
            ReplayEffect::Navigation { pos, old, new } => world.notify_navigation(*pos, *old, *new),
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
            ReplayEffect::GameEvent(effect) => world.replay_game_event(*effect),
        },
    });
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

    // 振动监听者方块自己的触发（感测体、校频感测体、尖啸体的计划刻、方块事件、方块实体
    // tick）不缓存：它们读写振动选择器和到达时刻，没有可重放的表示。别的触发发出的游戏
    // 事件录成 `ReplayEffect::GameEvent`，重放时照样投递，见 docs/redstone-cache-design.md §15。
    let vibration_listener = match trigger {
        Trigger::ScheduledTick { kind, .. }
        | Trigger::BlockEvent { kind, .. }
        | Trigger::BlockEntityTick { kind, .. } => {
            crate::behaviour::misc::sculk_entity::is_vibration_listener_block(kind)
                || crate::behaviour::misc::sculk_shrieker::is_vibration_listener_block(kind)
        }
        Trigger::ScheduledFluidTick { .. } => false,
    };
    !vibration_listener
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

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::blocks;

    use crate::{
        BlockState, BlockTicks, World,
        behaviour::misc::sculk_entity::create_block_entity,
        cache::{CacheConfig, CacheStats, RedstoneCache},
        game_event::{GameEvent, dispatch::EventContext},
        interact::{
            run_block_entity_tick_with_cache, run_block_event_phase_with_cache,
            run_due_ticks_with_cache,
        },
        state::{FACING, POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
        testing::TestLevel,
        world::UPDATE_ALL,
    };

    /// 活塞在 (8, 72, 12) 朝东，下面放红石块就伸出、拿走就收回。
    const PISTON: BlockPos = BlockPos::new(8, 72, 12);
    const POWER_SOURCE: BlockPos = BlockPos::new(8, 71, 12);
    /// 感测体在隔壁区块（z = 16），离活塞 4 格：活塞触发读不到这一段，放上去不会让段哈希失配。
    const SENSOR: BlockPos = BlockPos::new(8, 72, 16);

    type EventLog = Vec<(GameEvent, mc_bamboo_core::Vec3, EventContext)>;

    /// 一台世界：同一串操作，缓存开或关。
    struct Rig {
        level: TestLevel,
        ticks: BlockTicks,
        cache: Option<RedstoneCache>,
        events: EventLog,
    }

    impl Rig {
        fn new(cached: bool) -> Self {
            let mut level = TestLevel::new();
            level.set(
                PISTON,
                BlockState(blocks::PISTON).with(FACING, Direction::East),
            );
            level.enable_game_event_log();
            Self {
                level,
                ticks: BlockTicks::new(),
                cache: cached.then(|| RedstoneCache::new(CacheConfig::immediate())),
                events: Vec::new(),
            }
        }

        /// 世界刻之外改一格并通知邻居，相当于玩家放 / 拆红石块。
        fn set(&mut self, pos: BlockPos, state: BlockState) {
            let mut world = World::new(&mut self.level, &mut self.ticks);
            world.set_block(pos, state, UPDATE_ALL);
        }

        fn place_sensor(&mut self) {
            self.level.set(SENSOR, BlockState(blocks::SCULK_SENSOR));
            let mut world = World::new(&mut self.level, &mut self.ticks);
            world.set_block_entity(create_block_entity(SENSOR, false));
        }

        fn stats(&self) -> CacheStats {
            self.cache
                .as_ref()
                .map_or_else(CacheStats::default, RedstoneCache::stats)
        }

        /// 按游戏循环的顺序跑一刻（计划刻、方块事件、方块实体），返回方块事件段
        /// （活塞伸缩就在这一段）的重放次数和收下的记录数。
        fn tick(&mut self, now: i64) -> (u64, u64) {
            self.ticks.set_time(now);
            let _ = run_due_ticks_with_cache(
                &mut self.level,
                &mut self.ticks,
                now,
                self.cache.as_mut(),
            );
            let before = self.stats();
            let _ = run_block_event_phase_with_cache(
                &mut self.level,
                &mut self.ticks,
                self.cache.as_mut(),
                now,
            );
            let after = self.stats();
            let block_events = (
                after.replays - before.replays,
                after.recorded - before.recorded,
            );
            let _ = run_block_entity_tick_with_cache(
                &mut self.level,
                &mut self.ticks,
                now,
                self.cache.as_mut(),
            );
            self.events.extend(self.level.take_game_event_log());
            block_events
        }

        fn sensor(&self) -> BlockState {
            self.level.get(SENSOR)
        }
    }

    /// 两台世界同步跑 `count` 刻，逐刻比感测体；返回每刻缓存那台方块事件段的
    /// （重放次数，收下的记录数）。
    fn run(plain: &mut Rig, cached: &mut Rig, now: &mut i64, count: usize) -> Vec<(u64, u64)> {
        let mut block_events = Vec::with_capacity(count);
        for _ in 0..count {
            *now += 1;
            block_events.push(cached.tick(*now));
            plain.tick(*now);
            assert_eq!(cached.sensor(), plain.sensor(), "tick {now}");
        }
        block_events
    }

    fn rigs() -> (Rig, Rig) {
        (Rig::new(false), Rig::new(true))
    }

    /// 两台世界都放上或拿走活塞下面的红石块。
    fn power(plain: &mut Rig, cached: &mut Rig, on: bool) {
        let state = if on {
            BlockState(blocks::REDSTONE_BLOCK)
        } else {
            BlockState::AIR
        };
        for rig in [plain, cached] {
            rig.set(POWER_SOURCE, state);
        }
    }

    /// 活塞伸出被缓存重放时，旁边新放的幽匿感测体照样收到 `BLOCK_ACTIVATE`，
    /// 和解释执行逐刻一样：重放要按记录的位置再发一次游戏事件，投递给重放当时的监听者。
    ///
    /// A cached piston extension still reaches a sculk sensor placed nearby after the record
    /// was taken, exactly like interpretation: replay re-emits the game event to the listeners
    /// present at replay time.
    #[test]
    fn a_replayed_piston_still_vibrates_a_nearby_sculk_sensor() {
        let (mut plain, mut cached) = rigs();
        let mut now = 0;
        // 第一轮没有感测体：伸出、收回各录一条。
        power(&mut plain, &mut cached, true);
        let extend = run(&mut plain, &mut cached, &mut now, 5);
        assert_eq!(extend[0].1, 1, "没有监听者时伸出照常录下");
        power(&mut plain, &mut cached, false);
        run(&mut plain, &mut cached, &mut now, 5);
        // 现在才放感测体：它所在的段不在录到的键里，第二次伸出照样命中。
        for rig in [&mut plain, &mut cached] {
            rig.place_sensor();
        }
        power(&mut plain, &mut cached, true);
        let extend = run(&mut plain, &mut cached, &mut now, 10);
        assert!(
            extend[0].0 > 0,
            "第二次伸出必须真的走缓存重放，不是解释执行：{:?}",
            cached.stats()
        );
        assert_eq!(
            plain.sensor().get(SCULK_SENSOR_PHASE),
            SculkSensorPhase::Active,
            "解释执行时感测体收到伸出的振动"
        );
        assert!(plain.sensor().get(POWER) > 0);
        assert!(
            plain
                .events
                .iter()
                .any(|(event, _, _)| *event == GameEvent::BlockActivate)
        );
        assert_eq!(
            cached.events, plain.events,
            "重放发出的游戏事件和解释执行逐个相同"
        );
    }

    /// 录制那一次事件真的投递给了监听者，这条记录就不收：监听者被改的状态没有可重放的
    /// 表示，下一次同样的伸出照常解释执行，感测体和不开缓存时逐刻相同。
    ///
    /// When the recorded event actually reached a listener the record is dropped: the
    /// listener's changed state has no replayable form, so the next identical extension is
    /// interpreted and the sensor matches the uncached run tick for tick.
    #[test]
    fn a_piston_heard_while_recording_is_not_cached() {
        let (mut plain, mut cached) = rigs();
        for rig in [&mut plain, &mut cached] {
            rig.place_sensor();
        }
        let mut now = 0;
        for _ in 0..2 {
            power(&mut plain, &mut cached, true);
            let extend = run(&mut plain, &mut cached, &mut now, 5);
            assert_eq!(extend[0], (0, 0), "感测体听见了伸出，不录也不重放");
            power(&mut plain, &mut cached, false);
            run(&mut plain, &mut cached, &mut now, 50);
        }
        assert!(
            plain
                .events
                .iter()
                .filter(|(event, _, _)| *event == GameEvent::BlockActivate)
                .count()
                == 2
        );
        assert_eq!(cached.events, plain.events);
    }

    #[test]
    fn a_replayed_piston_notifies_paths_started_after_recording() {
        use crate::entity::{Entity, mob::living::nav_mob_own};
        use mc_bamboo_core::Vec3;

        let (mut plain, mut cached) = rigs();
        let mut now = 40;
        power(&mut plain, &mut cached, true);
        let extend = run(&mut plain, &mut cached, &mut now, 5);
        assert_eq!(extend[0].1, 1);
        power(&mut plain, &mut cached, false);
        run(&mut plain, &mut cached, &mut now, 5);
        power(&mut plain, &mut cached, true);

        let follow = |rig: &mut Rig| {
            for x in 1..=15 {
                rig.level
                    .set(BlockPos::new(x, 71, 17), BlockState(blocks::STONE));
            }
            let mut world = World::new(&mut rig.level, &mut rig.ticks);
            let mut cow = Entity::cow(Vec3::new(2.5, 72.0, 17.5));
            cow.on_ground = true;
            cow.with_mob(|me, mob| {
                let nav = nav_mob_own(me, mob, &world);
                assert!(
                    mob.navigation
                        .move_to(&world, &nav, Vec3::new(14.5, 72.0, 17.5), 1.0)
                );
            });
            world.spawn_entity(cow)
        };
        let first = follow(&mut plain);
        let second = follow(&mut cached);
        let extend = run(&mut plain, &mut cached, &mut now, 1);
        assert!(extend[0].0 > 0);
        let a = plain.level.entities().get(first).unwrap();
        let b = cached.level.entities().get(second).unwrap();
        let expected = &a.kind.mob().unwrap().navigation;
        assert_eq!(expected.time_last_recompute, now);
        assert_eq!(expected, &b.kind.mob().unwrap().navigation);
    }
}
