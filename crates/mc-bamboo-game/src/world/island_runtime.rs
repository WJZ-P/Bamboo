//! 多岛在运行时的拆合和跨岛（岛的实施计划第 6 节第 10 步、3.2、4.1）。
//!
//! 分区器在主控的 `pump` 里定下合并和拆分（[`TopologyOp`]），宿主先扣住卷进去的岛的信；
//! 这里在全部岛停放的时点（齐步：每次宿主调用之后；分离：岛交回之后）照着做：
//!
//! 1. 按先后照做每一条拆合：合并把被吸收方整个倒进吸收方（时钟差平移），拆分按 section
//!    把区块、信箱里的信、玩家分到新岛（随机源由世界种子和新岛按（x，z）最小的 section
//!    派生，计划 3.3「岛的随机源」第 1 条）。邮筒里还没收的信跟着改投，Director 里的
//!    `Owner::Region` 改记。拆分要等两边的视野和配对都分得开（有人正在跨岛时晚一点拆）。
//! 2. 站到别的岛的区块上的玩家（传送、`/tp`）等原来的岛把他的视野、实体配对、菜单清干净
//!    （通常就是传送之后那一刻），再整个搬到新岛（计划 4.1「离境和到达」）；久等不干净就
//!    强制清掉再搬。
//! 3. 拆掉空了的岛，放出扣着的信（齐步当场收）。
//! 4. 调试构建断言计划 6.2 第 3 条的不变量。
//!
//! Splits and merges at run time and island crossings (island plan, step 10,
//! 3.2, 4.1). The partitioner decides merges and splits inside the master's
//! pump and the host holds the affected islands' mail; here, at a point where
//! every island is parked, the master replays them, moves players standing
//! on another island's chunk once their old island has cleared their view
//! and pairings, drops empty islands, releases the held mail and (in debug
//! builds) asserts the invariants of plan 6.2 item 3.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::director::{HOME_REGION, RegionId};
use tracing::{debug, warn};

use super::{World, island_access};
use crate::{
    inbound::PlayerId,
    island_partition::{SectionPos, TopologyOp},
    profiler::Metric,
};

/// 跨岛的玩家最多等这么多刻，原来的岛还没把他清干净就强制清掉再搬。正常情况下传送
/// 之后那一刻就清干净了。
///
/// How many ticks a crossing player may wait for the old island to clear
/// them before being cleared forcibly. Normally the tick after the teleport
/// is enough.
const TRANSIT_PATIENCE: u64 = 40;

/// 一次照做里最多来回几轮（放信可能让分区器又定下新的合并）。
const SETTLE_ROUNDS: usize = 8;

/// 测试专用：拆合之后故意弄坏一个新生成的实体（改坏确认）。正式构建里不存在。
///
/// Test only: corrupt one freshly spawned entity after a split or merge
/// (break-it check). Absent in production builds.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshEntityBreak {
    /// 拆出来的岛里丢掉一个下落方块实体。
    LoseEntity,
    /// 拆出来的岛里清掉一个新实体的追踪配对。
    LoseTracking,
    /// 整条丢掉一个生物的跟踪状态（同步计数、上次发过的位置和数据、配对），模拟拆合时
    /// 漏搬了它。
    LoseMobTracking,
    /// 新岛的实体种子源掺进原岛种子源当时的状态（拆合以前的做法），派生不再只取决于
    /// （世界种子，起源 section，建岛时刻）。
    MixParentSeeds,
}

impl World {
    /// 照做分区器定下的拆合、搬跨岛的玩家、拆掉空岛、放出扣着的信（见模块说明）。
    /// 只在多岛开着时做。齐步和「每刻等齐」时全部岛都停放着；混合驱动下有的岛可能不在
    /// 主控手里（计划 5.5.4）：卷进这种岛的拆合留着，它卷进去的岛记成「挡住」，后面碰到
    /// 这些岛的拆合也跟着留，同一批岛上的先后不变；别的拆合照常做。
    ///
    /// Replay the partitioner's splits and merges, move crossing players, drop
    /// empty islands and release held mail (see the module docs). Only with
    /// multi-island mode on. Lockstep and the wait-for-all case have every
    /// island parked; under the hybrid drive some may be away (plan 5.5.4): a
    /// change involving such an island stays queued and blocks the islands it
    /// names, so later changes touching them stay too and keep their order,
    /// while unrelated changes go ahead.
    pub(crate) fn settle_islands(&mut self) {
        self.drop_empty_dimension_islands();
        if !self.master.islands_mode {
            return;
        }
        if !self.hybrid() && !self.islands.all_parked() {
            return;
        }
        // 上次因为回执没交回而没搬的实体，先试着搬。
        // Entities left behind last time because acks were out go first.
        for from in std::mem::take(&mut self.master.stray_sources) {
            self.move_stray_entities(from);
        }
        let mut previous = None;
        while let Some(from) = self.islands.next_position_handoff(previous) {
            self.handoff_moved_entities(from);
            self.refresh_rider_origins(from);
            previous = Some(from);
        }
        let mut crossings = 0;
        for _ in 0..SETTLE_ROUNDS {
            let mut changed = false;
            let mut blocked: BTreeSet<RegionId> = BTreeSet::new();
            let mut index = 0;
            while let Some(op) = self.master.host.topology_at(index).cloned() {
                let ids = match &op {
                    TopologyOp::Merge { into, from } => [*into, *from],
                    TopologyOp::Split { from, to, .. } => [*from, *to],
                };
                // 能做：两个岛都没被前面留着的拆合挡住，并且各自要么停放着、回执都交回了，要么
                // 还不存在（不存在的要有停放着的岛可以照抄）。混合驱动下岛在一刻开头收信（信箱
                // 里攒着的盒子不受扣信影响，照样交付），回执要到这一刻收尾交回；这期间收包阶段
                // 挂票触发的照做不能拆合它，留到收尾那一次（第 10 步 d 段压测里碰上的 panic）。
                // Ready: neither island is blocked by an earlier pending
                // change, and each is parked with its acks handed back, or
                // absent (an absent one needs a parked island to copy). Under
                // the hybrid drive an island takes mail at the start of a tick
                // (boxes already in its mailbox are delivered even while its
                // mail is held) and hands the acks back at the end; a replay
                // triggered by tickets in the inbound phase meanwhile must not
                // split or merge it, and waits for the one at the end (a panic
                // the step 10 part d load test ran into).
                let ready = ids.iter().all(|id| {
                    !blocked.contains(id)
                        && (self.islands.acks_handed_back(*id)
                            || (!self.islands.contains(*id) && self.islands.template().is_some()))
                });
                if !ready {
                    blocked.extend(ids);
                    #[cfg(test)]
                    if self.master.hybrid.breaks.forget_blocked_topology {
                        let _ = self.master.host.take_topology(index);
                        continue;
                    }
                    index += 1;
                    continue;
                }
                let started = std::time::Instant::now();
                let (done, metric) = match &op {
                    TopologyOp::Merge { into, from } => {
                        self.apply_merge(*into, *from);
                        (true, Metric::IslandMerge)
                    }
                    TopologyOp::Split { from, to, sections } => {
                        (self.apply_split(*from, *to, sections), Metric::IslandSplit)
                    }
                };
                if !done {
                    // 推迟的拆分只挡它卷进去的两个岛，和上面「还不能做」一样；后面和这两个
                    // 岛无关的拆合照做，它们卷进去的岛不用陪着一直扣信。
                    // A postponed split only blocks the two islands it names, as
                    // "not ready" above does; later changes not involving them
                    // go ahead, so their islands' mail is not held meanwhile.
                    blocked.extend(ids);
                    index += 1;
                    continue;
                }
                let (_, waited) = self.master.host.take_topology(index).expect("刚看过");
                let profiler = self.profiler();
                profiler.record_duration(metric, started.elapsed());
                profiler.record(Metric::IslandTopologyWait, waited);
                changed = true;
            }
            let moved = self.relocate_players();
            crossings += moved;
            #[cfg(test)]
            if changed && let Some(break_kind) = self.master.split_break {
                self.apply_fresh_entity_break(break_kind);
            }
            self.adopt_held_writes_of_empty_islands();
            self.islands.drop_empty();
            if changed && let Some(live) = &mut self.master.live {
                live.islands_changed();
            }
            if !changed && moved == 0 {
                break;
            }
            self.master
                .host
                .release_mail(&mut island_access(self.master.drive, &mut self.islands));
            if !self.master.host.has_topology() {
                break;
            }
        }
        // 合岛、拆掉空岛以后，等着的那些岛可能不在了：排着的写能落的落地。
        // After merges and dropped islands the islands being waited for may be gone: land
        // the held writes that can land now.
        if self.hybrid() {
            self.flush_held_writes(false);
        }
        let count = self.islands.len() as u64;
        let profiler = self.profiler();
        profiler.record(Metric::IslandCount, count);
        profiler.record(Metric::IslandCrossings, crossings as u64);
        // 调试构建每次都查；release 构建在全量对照开着时也查（`BAMBOO_PROFILE_ISLANDS=2`，
        // 长时间压测）。
        // Debug builds always check; release builds too when the full check
        // is on (`BAMBOO_PROFILE_ISLANDS=2`, long load runs).
        if (cfg!(debug_assertions) || self.master.host.islands_verify())
            && self.islands.all_parked()
        {
            self.assert_island_invariants();
        }
    }

    /// 改坏确认：拆合之后丢掉一个新生成的下落方块实体、清掉它的追踪配对，或者整条丢掉
    /// 一个生物的跟踪状态，用来确认「含新实体」和「分开跑 = 一起跑」的对照会抓到。
    /// 正式构建里不存在。
    ///
    /// Break-it check: after a structural change, drop one fresh falling-block
    /// entity, clear its tracking entry, or drop a mob's whole tracking state,
    /// to confirm the comparisons catch it. Absent in production builds.
    #[cfg(test)]
    fn apply_fresh_entity_break(&mut self, kind: FreshEntityBreak) {
        use mc_bamboo_blocks::entity::KindPublic;

        // 掺种子的改坏在派生时做，这里没事可做；丢生物跟踪状态找生物，别的找下落方块。
        // Seed mixing happens at derivation; the mob break targets a mob, the
        // others a falling block.
        if matches!(kind, FreshEntityBreak::MixParentSeeds) {
            return;
        }
        let mob = matches!(kind, FreshEntityBreak::LoseMobTracking);
        let wanted = |kind: &KindPublic| match kind {
            KindPublic::Mob(_) => mob,
            KindPublic::FallingBlock { .. } => !mob,
            _ => false,
        };
        let fresh: Vec<(RegionId, i32)> = self
            .islands
            .parked()
            .flat_map(|island| {
                island
                    .region
                    .entities
                    .iter_public()
                    .filter(|public| wanted(&public.kind))
                    .map(|public| (island.id, public.uid))
                    .collect::<Vec<_>>()
            })
            .collect();
        let Some(&(id, uid)) = fresh.first() else {
            return;
        };
        let island = self.islands.get_mut(id).expect("在表里");
        match kind {
            FreshEntityBreak::LoseEntity => island.region.entities.remove(uid),
            FreshEntityBreak::LoseTracking => {
                // 清掉配对：这一刻它的观察者名单空了，和对照世界的名单对不上。
                // Clear the pairing: its watcher list is now empty and differs
                // from the control world's.
                island.region.entity_tracking.forget_watchers(uid);
            }
            FreshEntityBreak::LoseMobTracking => {
                island.region.entity_tracking.forget_entity(uid);
            }
            FreshEntityBreak::MixParentSeeds => {}
        }
    }

    /// 把岛 `from` 整个倒进 `into`（`into` 不在就先建一个空的）。被吸收方的绝对时刻按
    /// 两岛时钟差平移（计划 5.1），邮筒跟着并，Director 里改记归属。
    ///
    /// Pour island `from` into `into` (creating an empty `into` if missing),
    /// rebasing the absorbed clock (plan 5.1); the postbox and the Director's
    /// owners follow.
    fn apply_merge(&mut self, into: RegionId, from: RegionId) {
        if into == from {
            return;
        }
        assert_ne!(
            from, HOME_REGION,
            "家岛总是吸收方（分区器并进编号最小的岛）"
        );
        // 它排着的写交给 `into`，先后不变（`world/held_writes.rs`）。
        // Its held writes go to `into` in the same order (`world/held_writes.rs`).
        let held = self.take_held_writes(from);
        let Some(mut other) = self.islands.remove(from) else {
            self.master.host.merge_posts(into, from, &[]);
            return;
        };
        // 只有一边还拿着的计划事件批次先在那一边跑掉（另一边已经跑过）。
        // Due batches held by one side only run on that side first (the other already
        // ran them).
        let effects = self.run_unshared_due(into, &mut other.region);
        let moved = other.region.chunks.loaded_positions();
        debug!(
            into,
            from,
            chunks = moved.len(),
            players = other.region.players.len(),
            "merging islands"
        );
        let origin = self
            .master
            .host
            .island_origin(into, moved.first().copied().unwrap_or(ChunkPos::new(0, 0)));
        let target = self.islands.ensure(into, origin);
        let delta = target.region.tick.game_time() - other.region.tick.game_time();
        target.absorb_island_boxed(other, delta);
        self.master.host.merge_posts(into, from, &moved);
        self.give_held_writes(into, held);
        self.land_merge_effects(into, effects);
        self.lag_islands_merged(into, from);
    }

    /// 把岛 `from` 里属于 `sections` 的区块（已加载的和信箱里的）和站在那里的玩家拆成
    /// 新岛 `to`（`to` 已经在、比如空着的家岛，就并进去）。两边的视野、实体配对还没分开
    /// （有人正在跨岛）时返回 `false`，下次再拆。
    ///
    /// Split the chunks of `sections` (loaded and in the mailbox) and the
    /// players standing there off island `from` into `to` (merged into `to`
    /// when it already exists, e.g. an empty home). Returns `false` while the
    /// two sides' views or entity pairings still overlap (someone crossing).
    fn apply_split(
        &mut self,
        from: RegionId,
        to: RegionId,
        sections: &BTreeSet<SectionPos>,
    ) -> bool {
        let inside = |pos: ChunkPos| sections.contains(&SectionPos::of(pos));
        let Some(island) = self.islands.get(from) else {
            self.master.host.split_posts(from, to, sections, &[]);
            return true;
        };
        let (chunks, players) = split_parts(island, sections);
        // 改坏确认：改回按瞬时位置分人（正式构建里没有这个开关）。
        // Break-it check: go back to splitting players by instantaneous
        // position (the switch does not exist in production builds).
        #[cfg(test)]
        let players = if self.master.split_by_position {
            island
                .region
                .players
                .values()
                .filter(|player| inside(player.chunk_pos()))
                .map(|player| player.id)
                .collect()
        } else {
            players
        };
        crate::region::island_split::lap("collect");
        // 改坏确认：`split_by_position` 同时跳过视野检查，模拟修之前的整套口径。
        // Break-it check: `split_by_position` also skips the view checks,
        // modelling the whole pre-fix behaviour.
        #[cfg(test)]
        let check_tracked = !self.master.split_by_position;
        #[cfg(not(test))]
        let check_tracked = true;
        if !split_ready(&island.region, &players, &inside, check_tracked) {
            // 推迟要有数：长压测里看有没有忙岛因此永远拆不开（第 11 步的坑）。
            // Count postponements: the long run must show no busy island is
            // kept unsplittable forever by them (the step 11 pitfall).
            self.profiler().record(Metric::IslandSplitDeferrals, 1);
            return false;
        }
        crate::region::island_split::lap("ready");
        let origin = *sections.first().expect("拆出来的部分不为空");
        let time = island.region.global.time.0;
        let salt = self.islands.derivation_salt(origin, time);
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut random = island
            .region
            .derive_island_random(island.region.global.seed ^ salt, origin);
        #[cfg(test)]
        if self.master.split_break == Some(FreshEntityBreak::MixParentSeeds) {
            random.entity_seeds ^= island.region.entities.entity_seed_state();
        }
        #[cfg(test)]
        let skip = self.master.split_skip;
        #[cfg(not(test))]
        let skip = None;
        let island = self.islands.get_mut(from).expect("拆分的岛仍停放着");
        let Ok(mut child) = island.split_off_island_skipping(to, &chunks, &players, random, skip)
        else {
            return false;
        };
        let moved = child.region.chunks.loaded_positions();
        debug!(
            from,
            to,
            chunks = moved.len(),
            players = child.region.players.len(),
            ?origin,
            "splitting an island"
        );
        self.islands.note_derivation(origin, time);
        // 拆出来的一块并进已有的岛：同合岛，只有一边还拿着的批次先跑掉。
        // A split part joining an existing island: as for a merge, batches held by one
        // side only run first.
        let effects = self.run_unshared_due(to, &mut child.region);
        if let Some(target) = self.islands.get_mut(to) {
            // 空着的岛（一直在的家岛）接手这一块就是新岛：随机源换成按起源派生的那份，
            // 和新建一个岛时一样，不沿用它以前的状态（计划 3.3「岛的随机源」第 1 条）。
            // An empty island (the ever-present home) taking this part over is a
            // new island: give it the sources derived from the origin, as a fresh
            // island would get, instead of its old state (plan 3.3).
            if target.is_empty() {
                let random = target
                    .region
                    .derive_island_random(target.region.global.seed ^ salt, origin);
                target.region.replace_random(random);
            }
            let delta = target.region.tick.game_time() - child.region.tick.game_time();
            target.absorb_island_boxed(child, delta);
        } else {
            // 新岛的时钟照抄原岛，欠的刻也一样（计划 5.5.1）；交回到哪一刻也照抄，排着的写
            // 留在原岛（`world/held_writes.rs`）。
            // The new island copies the clock, and so the ticks owed (plan 5.5.1), and how
            // far it has handed back; held writes stay with the original island
            // (`world/held_writes.rs`).
            let debt = self.islands.debt(from);
            let done = self.islands.slot_mut(from).map_or(0, |slot| slot.done);
            let tick_key = self.islands.get(from).map_or(0, |island| island.tick_key);
            child.tick_key = tick_key;
            self.islands.insert(child);
            if let Some(slot) = self.islands.slot_mut(to) {
                slot.debt = debt;
                slot.done = done;
            }
        }
        crate::region::island_split::lap("seat");
        self.master.host.split_posts(from, to, sections, &moved);
        crate::region::island_split::lap("host");
        self.land_merge_effects(to, effects);
        true
    }

    /// 分区器把玩家脚下的区块 `chunk` 算到岛 `to` 名下，区块却还加载在另一个岛上：一条
    /// 拆分定下了、照做推迟着。这时不能先把人搬过去，要等拆分照做时和区块一起走
    /// （`split_parts` 按视野中心分人）：先搬的话他跟踪的区块都还在原来的岛上，那里的
    /// 方块更新只发给那个岛的玩家，他永久漏包。没有排着的拆合时恒为假，不多花一次查找。
    ///
    /// The partitioner counts the chunk under the player, `chunk`, under island
    /// `to` while it is still loaded on another island: a split is decided and
    /// its replay postponed. The player must not be moved ahead of it but go
    /// with the chunks when the split is applied (`split_parts` assigns players
    /// by view centre): moved first, every chunk they track would still be on
    /// the old island, whose block updates reach only that island's players,
    /// and they would miss them for good. Always false with no structural
    /// change queued, at the cost of no lookup.
    fn waits_for_split(&self, to: RegionId, chunk: ChunkPos) -> bool {
        // 改坏确认：`split_by_position` 连这条也去掉，模拟修之前的整套口径（提前搬人）。
        // Break-it check: `split_by_position` drops this rule too, modelling the
        // whole pre-fix behaviour (moving players early).
        #[cfg(test)]
        if self.master.split_by_position {
            return false;
        }
        self.master.host.has_topology()
            && self
                .islands
                .island_of_chunk_in(crate::island::dim_of(to), chunk)
                .is_some_and(|holder| holder != to)
    }

    /// 站到别的岛的区块上的玩家：原来的岛把他清干净了（或者等太久了）就搬过去。返回
    /// 搬了几个。
    ///
    /// Move players standing on another island's chunk once their old island
    /// has cleared them (or they waited too long). Returns how many moved.
    fn relocate_players(&mut self) -> usize {
        let mut crossing: Vec<(RegionId, PlayerId, ChunkPos)> = Vec::new();
        for island in self.islands.parked() {
            for player in island.region.players.values() {
                crossing.push((island.id, player.id, player.chunk_pos()));
            }
        }
        let mut moved = 0;
        for (from, id, chunk) in crossing {
            // 跨岛只在同一个维度里：按玩家所在岛的维度的宿主找新岛。
            // Crossing stays within a dimension: the host of the player's
            // island's dimension names the new island.
            let Some(to) = self.master.host.of(from).island_of(chunk) else {
                continue;
            };
            if to == from {
                self.master.transit.remove(&id);
                continue;
            }
            if self.waits_for_split(to, chunk) {
                // 留在原来的岛上照常收它的方块更新，不算跨岛途中（不变量照常查他，推迟
                // 多久都不会被强行清走）。
                // Stay on the old island and keep its block updates; not in
                // transit (the invariants keep checking them, and no
                // postponement ends in a forced clear).
                self.master.transit.remove(&id);
                continue;
            }
            // 先记下他在跨岛途中（不变量检查跳过途中的人），再看能不能搬。
            // Record the crossing first (the invariant check skips players
            // in transit), then see whether the move can happen now.
            let now = self.master.director_tick;
            // 同乘的人搬走时把他一起带走了。 / A fellow rider's move already took them along.
            let source = &self.islands.get(from).expect("在表里").region;
            if !source.players.contains_key(&id) {
                continue;
            }
            let riders = crate::riding::riders_with(source, id);
            let since = *self.master.transit.entry(id).or_insert(now);
            // 目的地的岛不在主控手里（混合驱动）：等它停放再搬。两边谁这一刻开头收了信、回执
            // 还没交回，也等交回以后（这一刻收尾那次照做）再搬：搬人要从原来的岛拆出一块，
            // 和拆分一样不能拆回执还在手里的岛（长时间压测里，收包阶段挂票触发的照做撞上过
            // 「交回还没处理完就拆岛」）。
            // The destination island is away (hybrid drive): move once it
            // parks. If either side took mail at the start of this tick and
            // its acks are not handed back, also wait for the hand-back (the
            // settle at the end of the tick): moving a player splits a piece
            // off the old island and, like a split, must not split an island
            // whose acks are out (the long run hit "split before the
            // hand-back" in a settle triggered by tickets in the inbound phase).
            if !self.islands.can_ensure(to)
                || !self.islands.acks_handed_back(from)
                || (self.islands.contains(to) && !self.islands.acks_handed_back(to))
            {
                continue;
            }
            let waited = now.saturating_sub(since);
            let region = &self.islands.get(from).expect("在表里").region;
            let unclear: Vec<PlayerId> = riders
                .iter()
                .copied()
                .filter(|&rider| !player_clear_of(region, rider, &riders))
                .collect();
            if !unclear.is_empty() {
                if waited <= TRANSIT_PATIENCE {
                    continue;
                }
                warn!(
                    player = id.0,
                    from, to, "a crossing player was not cleared in time; clearing forcibly"
                );
                let region = &mut self.islands.get_mut(from).expect("在表里").region;
                for rider in unclear {
                    region.clear_for_crossing(rider);
                }
            }
            self.move_player(from, to, id, &riders, chunk);
            for rider in &riders {
                self.master.transit.remove(rider);
            }
            moved += riders.len();
        }
        moved
    }

    /// 主控在岛 `from` 上替所有玩家执行完一件事之后：落到别的岛已加载区块上的实体（`/give`
    /// 掉在远处玩家脚下的东西、被 `/tp` 送走的实体）整块搬到那个岛（计划 6.5「掉出范围的
    /// 实体」走同一条离境 / 到达）。哪个岛都没加载的位置不管，和以前一样留在原地。
    ///
    /// After the master ran something for every player on island `from`:
    /// entities that landed on another island's loaded chunk (a `/give` drop at
    /// a distant player's feet, an entity sent off by `/tp`) move to that
    /// island (plan 6.5's departure and arrival). Positions no island has
    /// loaded stay as before.
    pub(crate) fn move_stray_entities(&mut self, from: RegionId) {
        if !self.islands.contains(from) {
            return;
        }
        // 不在主控手里（混合驱动）或者回执还没交回的岛拆不了（同 `relocate_players`），记下来，
        // 下一次照做拆合时再搬。
        // An island that is away (hybrid drive) or has acks out cannot be
        // split (as in `relocate_players`); remember it and move at the next
        // settle.
        if !self.islands.acks_handed_back(from) {
            self.master.stray_sources.insert(from);
            return;
        }
        let Some(island) = self.islands.get(from) else {
            return;
        };
        let region = &island.region;
        let mut strays: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for public in region.entities.iter_public() {
            let chunk = public.chunk_position();
            if region.chunks.is_loaded(chunk) {
                continue;
            }
            if let Some(to) = self
                .islands
                .island_of_chunk_in(crate::island::dim_of(from), chunk)
            {
                strays.entry(to).or_default().insert(chunk);
            }
        }
        for (to, chunks) in strays {
            if !self.handoff_stray_chunks(from, to, &chunks) {
                self.master.stray_sources.insert(from);
            }
        }
    }

    /// 两座岛都停放时重读乘客原区块的档位。源岛尚未交回时保留上次交接的事实。
    /// Refresh the passenger's old chunk status when both islands are parked.
    /// Keep the last handoff value while the source island is away.
    fn refresh_rider_origins(&mut self, id: RegionId) {
        let Some(island) = self.islands.get_mut(id) else {
            return;
        };
        if island.region.tick_levels.rider_origins.is_empty() {
            return;
        }
        let dim = island.region.dim;
        let mut origins = std::mem::take(&mut island.region.tick_levels.rider_origins);
        for (chunk, listed) in origins.values_mut() {
            if let Some(owner) = self.islands.island_of_chunk_in(dim, *chunk) {
                *listed = self
                    .islands
                    .get(owner)
                    .expect("停放着")
                    .region
                    .tick_levels
                    .has_entity_ticking_status(*chunk);
            } else if self.islands.all_parked_in(dim) {
                *listed = false;
            }
        }
        self.islands
            .get_mut(id)
            .expect("停放着")
            .region
            .tick_levels
            .rider_origins = origins;
    }

    /// 只看命令放到本岛没加载的区块里的那几个实体（[`crate::region::Region::entity_data_moves`]）。
    /// 哪个岛都没加载的落点留着，等区块在任一岛交付。
    ///
    /// Look only at the entities a command put on a chunk this island lacks
    /// ([`crate::region::Region::entity_data_moves`]). Where no island is loaded they stay noted
    /// until the chunk is delivered to one.
    pub(super) fn handoff_moved_entities(&mut self, from: RegionId) {
        let Some(island) = self.islands.get_mut(from) else {
            return;
        };
        if island.region.entity_data_moves.is_empty() || !island.replies.is_empty() {
            return;
        }
        let region = &mut island.region;
        region.entity_data_moves.retain(|&uid| {
            region
                .entities
                .public_at(uid)
                .is_some_and(|entity| !region.chunks.is_loaded(entity.chunk_position()))
        });
        let region = &self.islands.get(from).expect("源岛在表里").region;
        let mut strays: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for &uid in &region.entity_data_moves {
            if let Some(entity) = region.entities.public_at(uid) {
                let chunk = entity.chunk_position();
                if let Some(to) = self.islands.island_of_chunk_in(region.dim, chunk) {
                    strays.entry(to).or_default().insert(chunk);
                }
            }
        }
        for (to, chunks) in strays {
            self.handoff_stray_chunks(from, to, &chunks);
        }
    }

    pub(super) fn handoff_stray_chunks(
        &mut self,
        from: RegionId,
        to: RegionId,
        chunks: &BTreeSet<ChunkPos>,
    ) -> bool {
        if !self.islands.acks_handed_back(to) {
            return false;
        }
        let Some(first) = chunks.first() else {
            return true;
        };
        let source = self.islands.get_mut(from).expect("源岛在表里");
        let random = source
            .region
            .derive_island_random(0, SectionPos::of(*first));
        let Ok(carrier) = source.split_off_stray_entities(to, chunks, random) else {
            return false;
        };
        let target = self.islands.get_mut(to).expect("目标岛在表里");
        let delta = target.region.tick.game_time() - carrier.region.tick.game_time();
        target.absorb_island_boxed(carrier, delta);
        true
    }

    /// 把一名玩家和同乘的人 `riders`（含他；还有跟着他们走的表）从岛 `from` 搬到岛 `to`（离境
    /// 再到达）。
    ///
    /// Move one player with everyone riding along, `riders` (themselves included; and the tables
    /// that follow players), from island `from` to island `to`: a departure and an arrival.
    pub(super) fn move_player(
        &mut self,
        from: RegionId,
        to: RegionId,
        id: PlayerId,
        riders: &BTreeSet<PlayerId>,
        chunk: ChunkPos,
    ) {
        let origin = self.master.host.of(to).island_origin(to, chunk);
        let source = self.islands.get_mut(from).expect("在表里");
        // 只装这几名玩家的小岛：随机源用不上（合进目标岛时丢掉）。
        // 玩家骑着的整棵树单独搬（直接改实体表，避免把原岛的已加载区块拆开
        // 而违反两部分的间隔前提）。
        // A carrier of just these players; its random sources are dropped on the merge.
        // The riding tree is moved separately through the entity tables so the
        // carrier does not split off chunks that are adjacent to the old island.
        let tree = crate::riding::riding_entities(&source.region, id);
        let random = source.region.derive_island_random(0, SectionPos::of(chunk));
        let mut carrier = source
            .split_off_island_boxed(to, &BTreeSet::new(), riders, random)
            .unwrap_or_else(|_| panic!("tick 边界上搬不走玩家 {id:?}"));
        let data = source
            .region
            .entities
            .take_persistent_data(tree.iter().copied());
        carrier.region.entities.persistent_data_mut().extend(data);
        for &uid in &tree {
            if let Some(row) = source.region.entities.take_row(uid) {
                carrier.region.entities.insert_row_preserving(row);
            }
        }
        if !tree.is_empty() {
            // 追踪条目跟着实体走（官方的 `ServerEntity` 从头到尾是同一个）：留在原岛的观察者
            // 当场收移除包，新岛接着原来的同步基准发。
            // Tracking entries follow their entities (vanilla keeps one `ServerEntity`
            // throughout): viewers staying behind get the removal now, and the new island
            // syncs on from the same baseline.
            let region = &mut source.region;
            let tracking = region.entity_tracking.split_off_after_command(
                &tree.into_iter().collect(),
                riders,
                &region.entities,
                &mut region.links,
            );
            carrier.region.entity_tracking.absorb(tracking);
        }
        let target = self.islands.ensure(to, origin);
        let delta = target.region.tick.game_time() - carrier.region.tick.game_time();
        target.absorb_island_boxed(carrier, delta);
    }

    /// 计划 6.2 第 3 条的不变量（调试构建每次照做完拆合之后；release 构建在全量对照开着时）：不同岛的已交付区块不相邻；
    /// 每个已交付区块恰好在一个岛、Director 记的归属就是那个岛；每名玩家在一个岛上，不在跨岛
    /// 途中时就在他所在区块的岛里；玩家跟踪的区块都在他的岛里；实体网络 ID 全进程唯一；
    /// 停放着的岛没有被派出去。
    ///
    /// The invariants of plan 6.2 item 3 (after each settle in debug builds,
    /// and in release builds with the full check on).
    pub(crate) fn assert_island_invariants(&mut self) {
        // 区块按（维度，位置）记：三个维度的区块平面互不相干。
        // Chunks are keyed by (dimension, position): the three dimensions'
        // chunk planes are independent.
        let mut owner: std::collections::HashMap<(mc_bamboo_core::DimId, ChunkPos), RegionId> =
            std::collections::HashMap::new();
        let mut players: std::collections::HashMap<PlayerId, RegionId> =
            std::collections::HashMap::new();
        let mut entity_ids = std::collections::HashSet::new();
        for island in self.islands.iter() {
            assert_eq!(
                island.state,
                crate::island::IslandState::Parked,
                "停放着的岛 {} 的状态不对",
                island.id
            );
            let dim = crate::island::dim_of(island.id);
            for pos in island.region.chunks.loaded_positions() {
                if let Some(other) = owner.insert((dim, pos), island.id) {
                    panic!("区块 {pos:?} 同时在岛 {other} 和 {} 上", island.id);
                }
            }
            for id in island.region.players.keys() {
                if let Some(other) = players.insert(*id, island.id) {
                    panic!("玩家 {id:?} 同时在岛 {other} 和 {} 上", island.id);
                }
            }
            // 玩家骑手、载具和整棵乘客树必须在同一个岛：每名在线玩家的
            // `Riding.vehicle` 都能在本岛的实体表里找到，且名单双向一致。
            let broken = crate::riding::check_consistency(&island.region);
            assert!(
                broken.is_empty(),
                "岛 {} 的骑乘关系跨岛或不一致：{broken:?}",
                island.id
            );
            for player in island.region.players.values() {
                let Some(vehicle) = player.riding.vehicle else {
                    continue;
                };
                assert!(
                    island.region.entities.public_at(vehicle).is_some()
                        || crate::riding::awaits_dismount(&island.region, player.id, vehicle),
                    "玩家 {:?} 的载具 {vehicle} 不在岛 {} 上",
                    player.id,
                    island.id
                );
            }
            for entity in island.region.entities.ids() {
                assert!(entity_ids.insert(entity), "实体网络 ID {entity} 重复");
            }
            // 「区块 → 观察者」索引和本岛玩家的跟踪范围一一对应：主控借玩家时索引留在原岛
            // 不动（`region/island_split.rs` 的 `LentViews`），借出去期间范围变了的要在还
            // 回来时修好，这里核对没有漏掉的。
            // The chunk-observer index matches the tracked views of this
            // island's players: the master's borrowing leaves the index in
            // place (`LentViews` in `region/island_split.rs`) and repairs it on
            // return when a view changed meanwhile; check nothing was missed.
            if let Some(difference) = island
                .region
                .chunk_observers
                .mismatch_with(&island.region.players)
            {
                panic!(
                    "岛 {} 的区块观察者索引和玩家的跟踪范围对不上：{difference}",
                    island.id
                );
            }
        }
        for (&(dim, pos), &id) in &owner {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let near = ChunkPos::new(pos.x + dx, pos.z + dz);
                    if let Some(&other) = owner.get(&(dim, near)) {
                        assert_eq!(
                            other, id,
                            "岛 {id} 的 {pos:?} 和岛 {other} 的 {near:?} 相邻"
                        );
                    }
                }
            }
        }
        // Director 记成「在岛 x 上」的区块真在岛 x 上；还在等回执的交付 / 收回不算。
        // Chunks the Director records on island x really are there; deliveries
        // and reclaims still waiting for their ack do not count.
        for record in self.master.host.director().owner_records() {
            if let mc_bamboo_world::director::Owner::Region(id) = record.owner {
                assert_eq!(
                    owner.get(&(mc_bamboo_core::DimId::Overworld, record.pos)),
                    Some(&id),
                    "Director 记的 {:?} 在岛 {id} 上，实际不在",
                    record.pos
                );
            }
        }
        for island in self.islands.iter() {
            let dim = crate::island::dim_of(island.id);
            // 按岛的维度的宿主问分区器。 / Ask the partitioner of the island's dimension's host.
            let Some(host) = self.master.host.get(dim) else {
                continue;
            };
            for player in island.region.players.values() {
                if self.master.transit.contains_key(&player.id) {
                    continue;
                }
                let chunk = player.chunk_pos();
                if let Some(expected) = host
                    .islands()
                    .and_then(|partition| partition.island_of_chunk(chunk))
                    && !host.has_topology()
                {
                    assert_eq!(
                        expected, island.id,
                        "玩家 {:?} 站在岛 {expected} 的 {chunk:?} 上，却在岛 {}",
                        player.id, island.id
                    );
                }
                // 只看视野中心周围（跟踪的区块都在视距以内），不扫全部已加载区块。
                // Only around the view centre (tracked chunks are within the
                // view distance), not every loaded chunk.
                let Some((center, reach)) = player.chunks.tracked_bounds() else {
                    continue;
                };
                for dx in -reach..=reach {
                    for dz in -reach..=reach {
                        let pos = ChunkPos::new(center.x + dx, center.z + dz);
                        if let Some(&id) = owner.get(&(dim, pos))
                            && player.chunks.is_chunk_tracked(pos)
                        {
                            let partition = host.islands();
                            assert_eq!(
                                id,
                                island.id,
                                "玩家 {:?} 跟踪着别的岛 {id} 的区块 {pos:?}（玩家在 {chunk:?}、视野中心 \
                                 {center:?}，分区器里玩家的区块在岛 {:?}、这个区块在岛 {:?}，还有没做的拆合：\
                                 {}）",
                                player.id,
                                partition.and_then(|partition| partition.island_of_chunk(chunk)),
                                partition.and_then(|partition| partition.island_of_chunk(pos)),
                                host.has_topology(),
                            );
                        }
                    }
                }
            }
        }
    }
}

/// 拆分要搬走的东西：岛 `island` 上落在 `sections` 里的区块（已加载的和信箱里的），和
/// **正在跟踪这些区块**的玩家（视野中心落在这些 section 里）。按视野中心而不是瞬时位置分人：
/// 直接放人（重生、压测钩子、`/tp`）会先改位置，视野要到岛下一次 tick 才跟上，这中间照做
/// 拆分时若按位置分人，玩家会带着旧岛的跟踪区块被搬到新岛，之后那片区块的方块更新只发给
/// 新岛自己的玩家，他就永久漏包（第 11 步那次没复现的不变量失败）。
///
/// What a split moves off `island`: its chunks in `sections` (loaded and in
/// the mailbox) and the players **tracking those chunks** (whose view centre
/// lies in these sections). Players are split by view centre, not by
/// instantaneous position: placing a player directly (respawn, load-test
/// hooks, `/tp`) moves them first, while their view follows only on the
/// island's next tick; splitting by position in between would carry them to
/// the new island still tracking the old island's chunks, and block updates
/// there would thereafter go only to that island's own players.
pub(crate) fn split_parts(
    island: &crate::island::Island,
    sections: &BTreeSet<SectionPos>,
) -> (BTreeSet<ChunkPos>, BTreeSet<PlayerId>) {
    let inside = |pos: ChunkPos| sections.contains(&SectionPos::of(pos));
    // 只看这些 section 里的区块（每个 section 4 × 4 个），不扫岛上全部已加载的区块。
    // Only the chunks of these sections (4 × 4 each), not every loaded chunk.
    let size = crate::island_partition::SECTION_SIZE;
    let mut chunks: BTreeSet<ChunkPos> = sections
        .iter()
        .flat_map(|section| {
            (0..size).flat_map(move |dx| {
                (0..size).map(move |dz| {
                    ChunkPos::new(
                        section.x.saturating_mul(size).saturating_add(dx),
                        section.z.saturating_mul(size).saturating_add(dz),
                    )
                })
            })
        })
        .filter(|&pos| inside(pos) && island.region.chunks.is_loaded(pos))
        .collect();
    chunks.extend(
        island
            .mailbox
            .positions()
            .into_iter()
            .filter(|&pos| inside(pos)),
    );
    // 还没有视野的玩家（刚进服）按位置分；有视野的按视野中心分。
    // A player with no view yet (just joined) goes by position; everyone
    // else by their view centre.
    let players: BTreeSet<PlayerId> = island
        .region
        .players
        .values()
        .filter(|player| inside(player.chunks.view_center().unwrap_or(player.chunk_pos())))
        .map(|player| player.id)
        .collect();
    (chunks, players)
}

/// 拆分前两边分得开：每名玩家**跟踪的全部区块**、看得见他的人、他看得见的人都在他自己
/// 那一边，没有实体同时被两边的人看着。跟踪范围跨了切口时推迟拆分：直接放人会让位置和
/// 视野中心短暂分在两边，这时照做就会把玩家连同旧岛的跟踪区块一起搬走。
///
/// Before a split the two sides are apart: every chunk a player **tracks**,
/// the players who see them and the players they see are on their own side,
/// and no entity is watched from both sides. A tracked range straddling the
/// cut postpones the split: placing a player directly can briefly put their
/// position and view centre on opposite sides, and replaying then would carry
/// them, with the old island's tracked chunks, to the new island.
pub(crate) fn split_ready(
    region: &crate::region::Region,
    players: &BTreeSet<PlayerId>,
    inside: &impl Fn(ChunkPos) -> bool,
    check_tracked: bool,
) -> bool {
    for player in region.players.values() {
        let side = players.contains(&player.id);
        if check_tracked
            && player
                .chunks
                .view_center()
                .is_some_and(|center| inside(center) != side)
        {
            return false;
        }
        // 跟踪范围里任何一格落在另一边都推迟：这些格子的方块更新只发给它们所在岛
        // 的玩家，跨过去的人会永久漏包。
        // Postpone if any tracked chunk lies on the other side: block updates
        // there go only to that island's players, so the player would miss
        // them permanently.
        if check_tracked && let Some((center, reach)) = player.chunks.tracked_bounds() {
            for dx in -reach..=reach {
                for dz in -reach..=reach {
                    let pos = ChunkPos::new(center.x + dx, center.z + dz);
                    if player.chunks.is_chunk_tracked(pos) && inside(pos) != side {
                        return false;
                    }
                }
            }
        }
        if player
            .sync
            .seen_by()
            .iter()
            .any(|viewer| players.contains(viewer) != side)
        {
            return false;
        }
        // 玩家骑手和整棵骑乘树是不可分的一组：树的每一个区块都必须在玩家
        // 这一边。载具跑到切口对面时推迟拆分，等两边重新对齐（或玩家下车）。
        let tree_chunks = crate::riding::riding_tree_chunks(region, player.id);
        if tree_chunks.iter().any(|&pos| inside(pos) != side) {
            return false;
        }
    }
    !region.entity_tracking.straddles(players)
}

/// 跨岛的玩家在原来的岛上已经清干净：视野跟到了新位置（原来的岛没有那里的区块，什么都
/// 没跟踪），谁也看不见他、他也看不见谁（一起搬的 `along` 之间不算），不看着任何实体，没开着
/// 菜单和讲台。
///
/// A crossing player is clear of the old island: the view followed the new
/// position (the old island has no chunks there, so nothing is tracked),
/// nobody sees them and they see nobody (those moving `along` aside), they
/// watch no entity, and no menu or lectern is open.
fn player_clear_of(
    region: &crate::region::Region,
    id: PlayerId,
    along: &BTreeSet<PlayerId>,
) -> bool {
    let Some(player) = region.players.get(&id) else {
        return true;
    };
    player.chunks.view_center() == Some(player.chunk_pos())
        && player.sync.seen_by().is_subset(along)
        && region
            .players
            .values()
            .all(|other| along.contains(&other.id) || !other.sync.seen_by().contains(&id))
        && !region.entity_tracking.watched_by(id)
        && !region.menus.contains_key(&id)
        && !region.lecterns.has_view(id)
}
